use super::nodes::{accessed_member, bare, code_slice, generic_shadows, node_range};
use super::strings;
use super::types::ungroup;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

pub(super) struct NoPeriodicTimer;

impl Norm for NoPeriodicTimer {
    norm_meta! {
        id: "no-periodic-timer",
        group: Safety,
        description: "Avoid scheduling periodic or repeating timers (`Timer`, `NSTimer`, `Timer.publish`, `DispatchSourceTimer`); prefer event-driven updates or one-shot timers (`repeats: false` / `repeating: .never`)",
        references: &[
            "https://developer.apple.com/documentation/foundation/timer",
            "https://developer.apple.com/documentation/dispatch/dispatchsourcetimer",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("Timer") && !file.text.contains("schedule") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(matched) = match_periodic_timer(file, call) else {
                continue;
            };
            let (start, end) = node_range(file, call);
            reporter.report(start, end, matched.message);
            if let Some(root) = matched.unless_global {
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nfunc once() {\n  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: false) { _ in }\n}",
                "import Foundation\nfunc once() {\n  _ = Timer(timeInterval: 1.0, repeats: false) { _ in }\n}",
                "import Foundation\nfunc once(_ date: Date) {\n  _ = Timer(fire: date, interval: 0, repeats: false) { _ in }\n}",
                "import Dispatch\nfunc once(_ q: DispatchQueue) {\n  let t = DispatchSource.makeTimerSource(queue: q)\n  t.schedule(deadline: .now() + 1.0)\n}",
                "import Dispatch\nfunc once(_ q: DispatchQueue) {\n  let t = DispatchSource.makeTimerSource(queue: q)\n  t.schedule(deadline: .now(), repeating: .never)\n}",
                "import Dispatch\nfunc once(_ q: DispatchQueue) {\n  let t = DispatchSource.makeTimerSource(queue: q)\n  t.schedule(deadline: .now(), repeating: Double.infinity)\n}",
                "import Dispatch\nfunc makeDeadline(repeating: Bool) -> DispatchTime { .now() }\nfunc once(_ q: DispatchQueue) {\n  let t = DispatchSource.makeTimerSource(queue: q)\n  t.schedule(deadline: makeDeadline(repeating: true))\n}",
                "struct Timer {\n  static func scheduledTimer(withTimeInterval: Double, repeats: Bool, block: () -> Void) {}\n}\nfunc run() {\n  Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) {}\n}",
            ]),
            invalid: strings(&[
                "import Foundation\nfunc poll() {\n  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in }\n}",
                "import Foundation\nfunc poll(_ repeats: Bool) {\n  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: repeats) { _ in }\n}",
                "import Foundation\nfunc poll() {\n  _ = Foundation.Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in }\n}",
                "import Foundation\nfunc poll() {\n  _ = Timer(timeInterval: 1.0, repeats: true) { _ in }\n}",
                "import Foundation\nfunc poll(_ date: Date) {\n  _ = Timer(fire: date, interval: 1.0, repeats: true) { _ in }\n}",
                "import Foundation\nimport Combine\nfunc poll() {\n  _ = Timer.publish(every: 1.0, on: .main, in: .common)\n}",
                "import Dispatch\nfunc poll(_ q: DispatchQueue) {\n  let t = DispatchSource.makeTimerSource(queue: q)\n  t.schedule(deadline: .now(), repeating: .seconds(1))\n}",
                "import Dispatch\nfunc poll(_ q: DispatchQueue) {\n  let t = DispatchSource.makeTimerSource(queue: q)\n  t.schedule(wallDeadline: .now(), repeating: 1.0)\n}",
            ]),
            ..Examples::default()
        }
    }
}

struct TimerMatch {
    message: &'static str,
    unless_global: Option<&'static str>,
}

fn match_periodic_timer(file: &SourceFile, call: usize) -> Option<TimerMatch> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let at = node_range(file, callee).0;
    let args = direct_args(file, call);
    let has_trailing_closure = syntax.children(call).iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr);

    if let Some((root, kind)) = classify_timer_callee(file, callee) {
        if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
            return None;
        }
        return match kind {
            TimerCallKind::ScheduledTimer => {
                if !is_scheduled_timer_signature(&args, has_trailing_closure) {
                    return None;
                }
                let repeats_val = arg_value(&args, "repeats")?;
                if is_false_literal(file, repeats_val) {
                    return None;
                }
                Some(TimerMatch {
                    message: "Avoid scheduling a repeating `Timer`; prefer event-driven updates or a one-shot timer (`repeats: false`).",
                    unless_global: Some(root),
                })
            }
            TimerCallKind::Init => {
                if !is_timer_init_signature(&args, has_trailing_closure) {
                    return None;
                }
                let repeats_val = arg_value(&args, "repeats")?;
                if is_false_literal(file, repeats_val) {
                    return None;
                }
                Some(TimerMatch {
                    message: "Avoid creating a repeating `Timer`; prefer event-driven updates or a one-shot timer (`repeats: false`).",
                    unless_global: Some(root),
                })
            }
            TimerCallKind::Publish => {
                arg_value(&args, "every")?;
                Some(TimerMatch {
                    message: "Avoid `Timer.publish(every:)`; periodic polling wastes power; prefer event-driven updates.",
                    unless_global: Some(root),
                })
            }
        };
    }

    if accessed_member(file, callee) == Some("schedule")
        && (arg_value(&args, "deadline").is_some() || arg_value(&args, "wallDeadline").is_some())
        && let Some(repeating_val) = arg_value(&args, "repeating")
        && !is_non_repeating_interval(file, repeating_val)
    {
        return Some(TimerMatch {
            message: "Avoid scheduling a repeating timer; prefer event-driven updates or a one-shot schedule (`repeating: .never` or omit `repeating:`).",
            unless_global: None,
        });
    }

    None
}

#[derive(Clone, Copy)]
enum TimerCallKind {
    ScheduledTimer,
    Init,
    Publish,
}

fn classify_timer_callee(file: &SourceFile, callee: usize) -> Option<(&'static str, TimerCallKind)> {
    let tokens = code_slice(file, callee);
    let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
    match texts.as_slice() {
        ["Timer", ".", "scheduledTimer"] => Some(("Timer", TimerCallKind::ScheduledTimer)),
        ["NSTimer", ".", "scheduledTimer"] => Some(("NSTimer", TimerCallKind::ScheduledTimer)),
        ["Foundation", ".", "Timer" | "NSTimer", ".", "scheduledTimer"] => {
            Some(("Foundation", TimerCallKind::ScheduledTimer))
        }
        ["Timer", ".", "publish"] => Some(("Timer", TimerCallKind::Publish)),
        ["NSTimer", ".", "publish"] => Some(("NSTimer", TimerCallKind::Publish)),
        ["Foundation", ".", "Timer" | "NSTimer", ".", "publish"] => Some(("Foundation", TimerCallKind::Publish)),
        ["Timer"] | ["Timer", ".", "init"] => Some(("Timer", TimerCallKind::Init)),
        ["NSTimer"] | ["NSTimer", ".", "init"] => Some(("NSTimer", TimerCallKind::Init)),
        ["Foundation", ".", "Timer" | "NSTimer"] | ["Foundation", ".", "Timer" | "NSTimer", ".", "init"] => {
            Some(("Foundation", TimerCallKind::Init))
        }
        _ => None,
    }
}

fn direct_args(file: &SourceFile, call: usize) -> Vec<(Option<&str>, usize)> {
    let syntax = &file.syntax;
    let Some(list) = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return Vec::new();
    };
    syntax
        .children(list)
        .into_iter()
        .filter(|&part| syntax.kind(part) == NodeKind::LabeledExpr)
        .filter_map(|part| {
            let value = syntax.children(part).last()?;
            let label = match code_slice(file, part) {
                [label, colon, ..] if file.code_text(*colon) == ":" => Some(bare(file.code_text(*label))),
                _ => None,
            };
            Some((label, value))
        })
        .collect()
}

fn arg_value(args: &[(Option<&str>, usize)], wanted: &str) -> Option<usize> {
    args.iter().find_map(|&(label, value)| (label == Some(wanted)).then_some(value))
}

fn arg_labels<'a>(args: &[(Option<&'a str>, usize)]) -> Vec<Option<&'a str>> {
    args.iter().map(|&(label, _)| label).collect()
}

fn is_scheduled_timer_signature(args: &[(Option<&str>, usize)], has_trailing_closure: bool) -> bool {
    match arg_labels(args).as_slice() {
        [Some("withTimeInterval"), Some("repeats"), Some("block")] => !has_trailing_closure,
        [Some("withTimeInterval"), Some("repeats")] => has_trailing_closure,
        [Some("timeInterval"), Some("target"), Some("selector"), Some("userInfo"), Some("repeats")] => true,
        [Some("timeInterval"), Some("invocation"), Some("repeats")] => true,
        _ => false,
    }
}

fn is_timer_init_signature(args: &[(Option<&str>, usize)], has_trailing_closure: bool) -> bool {
    match arg_labels(args).as_slice() {
        [Some("timeInterval"), Some("repeats"), Some("block")] => !has_trailing_closure,
        [Some("timeInterval"), Some("repeats")] => has_trailing_closure,
        [Some("timeInterval"), Some("target"), Some("selector"), Some("userInfo"), Some("repeats")] => true,
        [Some("fire"), Some("interval"), Some("repeats"), Some("block")] => !has_trailing_closure,
        [Some("fire"), Some("interval"), Some("repeats")] => has_trailing_closure,
        [Some("fireAt"), Some("interval"), Some("target"), Some("selector"), Some("userInfo"), Some("repeats")] => true,
        _ => false,
    }
}

fn is_false_literal(file: &SourceFile, value: usize) -> bool {
    let expr = ungroup(file, value);
    if file.syntax.kind(expr) != NodeKind::BooleanLiteralExpr {
        return false;
    }
    matches!(code_slice(file, expr).iter().map(|&t| file.code_text(t)).collect::<Vec<_>>().as_slice(), ["false"])
}

fn is_non_repeating_interval(file: &SourceFile, value: usize) -> bool {
    let expr = ungroup(file, value);
    let tokens: Vec<&str> = code_slice(file, expr).iter().map(|&t| file.code_text(t)).collect();
    matches!(
        tokens.as_slice(),
        [".", "never"]
            | ["DispatchTimeInterval", ".", "never"]
            | ["Dispatch", ".", "DispatchTimeInterval", ".", "never"]
            | [".", "infinity"]
            | ["Double", ".", "infinity"]
            | ["Swift", ".", "Double", ".", "infinity"]
            | ["TimeInterval", ".", "infinity"]
            | ["Foundation", ".", "TimeInterval", ".", "infinity"]
    )
}
