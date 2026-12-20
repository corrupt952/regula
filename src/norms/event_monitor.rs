use super::nodes::{accessed_member, bare, code_slice, generic_shadows, node_range};
use super::safety::code_block_discards_value;
use super::strings;
use super::types::ungroup;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

const MONITOR_METHODS: &[&str] = &["addLocalMonitorForEvents", "addGlobalMonitorForEvents"];

pub(super) struct EventMonitorTokenLeak;

impl Norm for EventMonitorTokenLeak {
    norm_meta! {
        id: "event-monitor-token-leak",
        group: Lint,
        description: "Keep the token returned by `NSEvent.addLocalMonitorForEvents(matching:handler:)` and `NSEvent.addGlobalMonitorForEvents(matching:handler:)` so the monitor can be removed with `NSEvent.removeMonitor(_:)`",
        references: &[
            "https://developer.apple.com/documentation/appkit/nsevent/addlocalmonitorforevents(matching:handler:)",
            "https://developer.apple.com/documentation/appkit/nsevent/addglobalmonitorforevents(matching:handler:)",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the calls decide")]
        if !file.text.contains("addLocalMonitorForEvents") && !file.text.contains("addGlobalMonitorForEvents") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let children = syntax.children(index);
            let Some(callee) = children.first() else { continue };
            let Some((root, method)) = monitor_callee(file, callee) else { continue };
            let at = node_range(file, callee).0;
            if file.bindings().hides(root, at) || generic_shadows(file, index, root) {
                continue;
            }
            let Some(list) = children.get(1).filter(|&list| syntax.kind(list) == NodeKind::ArgumentList) else {
                continue;
            };
            let Some(first) = syntax.children(list).first() else { continue };
            if !matches!(code_slice(file, first), [label, colon, ..]
                if bare(file.code_text(*label)) == "matching" && file.code_text(*colon) == ":"
            ) {
                continue;
            }
            if is_discarded(file, index) {
                let (start, end) = node_range(file, index);
                reporter.report(
                    start,
                    end,
                    format!(
                        "Store the token that `NSEvent.{method}(matching:handler:)` returns so the monitor can be removed later with `NSEvent.removeMonitor(_:)`."
                    ),
                );
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import AppKit\nfinal class KeyWatcher {\n  var monitor: Any?\n  func start() {\n    monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  }\n}",
                "import AppKit\nfinal class KeyWatcher {\n  var monitors: [Any] = []\n  func start() {\n    if let token = NSEvent.addGlobalMonitorForEvents(matching: .keyDown, handler: { _ in }) {\n      monitors.append(token)\n    }\n  }\n}",
                "import AppKit\nfunc makeMonitor() -> Any? {\n  return NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}",
                "struct NSEvent {\n  static func addLocalMonitorForEvents(matching: Int, handler: (Int) -> Int?) {}\n}\nfunc start() {\n  NSEvent.addLocalMonitorForEvents(matching: 1) { $0 }\n}",
            ]),
            invalid: strings(&[
                "import AppKit\nfunc start() {\n  NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}",
                "import AppKit\nfunc start() {\n  NSEvent.addGlobalMonitorForEvents(matching: .flagsChanged) { _ in }\n  print(1)\n}",
                "import AppKit\nfunc start() {\n  _ = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}",
                "import AppKit\nfunc start() {\n  _ = AppKit.NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { _ in }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn is_discarded(file: &SourceFile, expr: usize) -> bool {
    let syntax = &file.syntax;
    let mut current = expr;
    while let Some(element) = syntax.parent(current) {
        if syntax.kind(element) == NodeKind::LabeledExpr
            && syntax.children(element).exact::<1>() == Some([current])
            && syntax.nodes[element].start == syntax.nodes[current].start
            && let Some(tuple) = syntax.parent(element)
            && syntax.kind(tuple) == NodeKind::TupleExpr
            && syntax.children(tuple).exact::<1>() == Some([element])
        {
            current = tuple;
        } else {
            break;
        }
    }
    let Some(parent) = syntax.parent(current) else { return false };
    match syntax.kind(parent) {
        NodeKind::SourceFile => true,
        NodeKind::CodeBlock => code_block_discards_value(file, parent),
        NodeKind::ClosureExpr => {
            let statements = syntax
                .children(parent)
                .into_iter()
                .filter(|&child| !matches!(syntax.kind(child), NodeKind::ClosureSignature))
                .count();
            statements > 1 || is_discarded_void_launch_closure(file, parent)
        }
        NodeKind::SequenceExpr => {
            let siblings = syntax.children(parent);
            siblings.len() == 3
                && syntax.kind(siblings.at(0)) == NodeKind::DiscardAssignmentExpr
                && siblings.at(2) == current
        }
        NodeKind::InitializerClause => syntax.parent(parent).is_some_and(|binding| {
            syntax.kind(binding) == NodeKind::PatternBinding
                && syntax
                    .children(binding)
                    .first()
                    .is_some_and(|pattern| syntax.kind(pattern) == NodeKind::WildcardPattern)
        }),
        NodeKind::SwitchCase => {
            let alone =
                syntax.children(parent).iter().filter(|&part| syntax.kind(part) != NodeKind::SwitchCaseLabel).count()
                    == 1;
            match syntax.parent(parent) {
                Some(switch) if alone && syntax.kind(switch) == NodeKind::SwitchExpr => is_discarded(file, switch),
                _ => true,
            }
        }
        _ => false,
    }
}

fn is_discarded_void_launch_closure(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let Some(parent) = syntax.parent(closure) else { return false };
    let outer_call = match syntax.kind(parent) {
        NodeKind::FunctionCallExpr => Some(parent),
        NodeKind::TrailingClosure => syntax.parent(parent),
        NodeKind::LabeledExpr => syntax
            .parent(parent)
            .filter(|&list| syntax.kind(list) == NodeKind::ArgumentList)
            .and_then(|list| syntax.parent(list)),
        _ => None,
    };
    let Some(call) = outer_call.filter(|&call| syntax.kind(call) == NodeKind::FunctionCallExpr) else {
        return false;
    };
    let Some(callee) = syntax.children(call).first() else { return false };
    let callee = ungroup(file, callee);
    let is_void_launch = match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => {
            matches!(code_slice(file, callee), [tok] if bare(file.code_text(*tok)) == "Task")
        }
        NodeKind::MemberAccessExpr => {
            matches!(
                accessed_member(file, callee),
                Some("async" | "asyncAfter" | "detached" | "onAppear" | "onDisappear")
            ) || matches!(
                code_slice(file, callee),
                [base, dot, init]
                    if bare(file.code_text(*base)) == "Task"
                        && file.code_text(*dot) == "."
                        && bare(file.code_text(*init)) == "init"
            )
        }
        _ => false,
    };
    is_void_launch && is_discarded(file, call)
}

fn monitor_callee(file: &SourceFile, callee: usize) -> Option<(&'static str, &'static str)> {
    match code_slice(file, callee) {
        [receiver, dot, method] if bare(file.code_text(*receiver)) == "NSEvent" && file.code_text(*dot) == "." => {
            let name = bare(file.code_text(*method));
            let matched = MONITOR_METHODS.iter().copied().find(|&m| m == name)?;
            Some(("NSEvent", matched))
        }
        [module, dot1, receiver, dot2, method]
            if bare(file.code_text(*module)) == "AppKit"
                && file.code_text(*dot1) == "."
                && bare(file.code_text(*receiver)) == "NSEvent"
                && file.code_text(*dot2) == "." =>
        {
            let name = bare(file.code_text(*method));
            let matched = MONITOR_METHODS.iter().copied().find(|&m| m == name)?;
            Some(("AppKit", matched))
        }
        _ => None,
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn found(sources: &[&str]) -> Vec<usize> {
        crate::module::settled(EventMonitorTokenLeak, sources).into_iter().map(|items| items.len()).collect()
    }

    #[test]
    fn eventMonitorTokenLeak_DiscardedLocalAndGlobal_Reports() {
        let local = "import AppKit\nfunc start() {\n  NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}";
        let global = "import AppKit\nfunc start() {\n  NSEvent.addGlobalMonitorForEvents(matching: .flagsChanged) { _ in }\n  print(1)\n}";
        let underscore_local =
            "import AppKit\nfunc start() {\n  _ = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}";
        let underscore_global =
            "import AppKit\nfunc start() {\n  _ = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { _ in }\n}";
        let qualified =
            "import AppKit\nfunc start() {\n  AppKit.NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}";
        let qualified_underscore = "import AppKit\nfunc start() {\n  _ = AppKit.NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { _ in }\n}";
        let let_wildcard =
            "import AppKit\nfunc start() {\n  let _ = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}";
        let switch_case_discard = "import AppKit\nfunc start(_ flag: Bool) {\n  switch flag {\n  case true:\n    NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  case false:\n    break\n  }\n}";
        let top_level_discard = "import AppKit\nNSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n";
        for source in [
            local,
            global,
            underscore_local,
            underscore_global,
            qualified,
            qualified_underscore,
            let_wildcard,
            switch_case_discard,
            top_level_discard,
        ] {
            assert_eq!(found(&[source]), vec![1], "{source}");
        }
    }

    #[test]
    fn eventMonitorTokenLeak_RetainedOrReturned_Allows() {
        let let_binding = "import AppKit\nfunc start() {\n  let token = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  _ = token\n}";
        let var_binding = "import AppKit\nfunc start() {\n  var token = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { _ in }\n  token = nil\n}";
        let property = "import AppKit\nfinal class A {\n  var monitor: Any?\n  func start() {\n    monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  }\n}";
        let returned = "import AppKit\nfunc make() -> Any? {\n  return NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}";
        let implicit_return =
            "import AppKit\nfunc make() -> Any? {\n  NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n}";
        let appended = "import AppKit\nfinal class A {\n  var monitors: [Any] = []\n  func start() {\n    if let t = NSEvent.addGlobalMonitorForEvents(matching: .keyDown, handler: { _ in }) {\n      monitors.append(t)\n    }\n  }\n}";
        let array_literal = "import AppKit\nfinal class A {\n  var monitors: [Any?] = []\n  func start() {\n    monitors = [NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }]\n  }\n}";
        let direct_append = "import AppKit\nfinal class A {\n  var monitors: [Any?] = []\n  func start() {\n    monitors.append(NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 })\n  }\n}";
        let switch_expr_return = "import AppKit\nfunc make(_ flag: Bool) -> Any? {\n  switch flag {\n  case true:\n    NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  case false:\n    nil\n  }\n}";
        for source in [
            let_binding,
            var_binding,
            property,
            returned,
            implicit_return,
            appended,
            array_literal,
            direct_append,
            switch_expr_return,
        ] {
            assert_eq!(found(&[source]), vec![0], "{source}");
        }
    }

    #[test]
    fn eventMonitorTokenLeak_SingleStatementVoidBodies_Reports() {
        let call = "NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }";
        for body in [
            "func start() { CALL }",
            "func start() -> Void { CALL }",
            "class Watcher { init() { CALL } }",
            "func start() { if ready { CALL } else { stop() } }",
            "func start() { for _ in items { CALL } }",
            "func start() { do { CALL } }",
        ] {
            let source = body.replace("CALL", call);
            assert_eq!(found(&[&source]), vec![1], "{source}");
        }
    }

    #[test]
    fn eventMonitorTokenLeak_ShadowedNSEvent_Allows() {
        let same_file = "struct NSEvent {\n  static func addLocalMonitorForEvents(matching: Int, handler: (Int) -> Int?) {}\n}\nfunc start() {\n  NSEvent.addLocalMonitorForEvents(matching: 1) { $0 }\n}";
        assert_eq!(found(&[same_file]), vec![0]);

        let other_file_def =
            "struct NSEvent {\n  static func addGlobalMonitorForEvents(matching: Int, handler: (Int) -> Void) {}\n}";
        let other_file_use = "func start() {\n  NSEvent.addGlobalMonitorForEvents(matching: 1) { _ in }\n}";
        assert_eq!(found(&[other_file_def, other_file_use]), vec![0, 0]);
    }

    #[test]
    fn eventMonitorTokenLeak_ParenthesizedDiscardedCall_Reports() {
        let bare = "import AppKit\nfunc start() {\n  (NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 })\n}";
        let underscore =
            "import AppKit\nfunc start() {\n  _ = (NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 })\n}";
        let nested = "import AppKit\nfunc start() {\n  _ = ((NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { _ in }))\n}";
        for source in [bare, underscore, nested] {
            assert_eq!(found(&[source]), vec![1], "{source}");
        }
    }

    #[test]
    fn eventMonitorTokenLeak_SingleStatementVoidClosureInDiscardedDispatchOrTask_Reports() {
        let dispatch_async = "import AppKit\nfunc start() {\n  DispatchQueue.main.async {\n    NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  }\n}";
        let dispatch_async_after = "import AppKit\nfunc start() {\n  DispatchQueue.main.asyncAfter(deadline: .now()) {\n    NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  }\n}";
        let task = "import AppKit\nfunc start() {\n  Task {\n    NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n  }\n}";
        let task_detached = "import AppKit\nfunc start() {\n  Task.detached {\n    NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { _ in }\n  }\n}";
        for source in [dispatch_async, dispatch_async_after, task, task_detached] {
            assert_eq!(found(&[source]), vec![1], "{source}");
        }
    }

    #[test]
    fn eventMonitorTokenLeak_SingleStatementReturningClosure_Allows() {
        let returning_closure = "import AppKit\nfunc start() {\n  let make: () -> Any? = { NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 } }\n  _ = make\n}";
        let stored_task = "import AppKit\nfunc start() {\n  let task = Task { NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 } }\n  _ = task\n}";
        for source in [returning_closure, stored_task] {
            assert_eq!(found(&[source]), vec![0], "{source}");
        }
    }

    #[test]
    fn eventMonitorTokenLeak_WithManyUnrelatedCallsInMonitorFile_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from(
            "import AppKit\nfunc start() {\n  NSEvent.addLocalMonitorForEvents(matching: .keyDown) { $0 }\n",
        );
        for i in 0..4000 {
            let _ = writeln!(source, "  helper{i}()");
        }
        source.push_str("}\n");
        let start = std::time::Instant::now();
        assert_eq!(found(&[&source]), vec![1]);
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "took {:?}", start.elapsed());
    }
}
