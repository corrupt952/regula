use super::nodes::{accessed_member, bare, code_slice};
use super::strings;
use super::types::ungroup;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter, StyleExamples};
use crate::syntax::{NodeKind, SourceFile};

const DEFAULT_ALLOWED_CALLS: &[&str] = &["close"];

pub(super) struct NoSilentTry;

impl Norm for NoSilentTry {
    norm_meta! {
        id: "no-silent-try",
        group: Safety,
        description: "Handle or propagate errors instead of silently discarding them with `try?` (option: allowed_calls)",
        source: Community,
        on_by_default: false,
        options: &[OptionSpec::strings("allowed_calls", DEFAULT_ALLOWED_CALLS)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let allowed_calls = options.strings("allowed_calls", DEFAULT_ALLOWED_CALLS);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("try?") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for try_node in syntax.of_kind(NodeKind::TryExpr) {
            let Some((start, end)) = optional_try_span(file, try_node) else {
                continue;
            };
            if is_allowed_cleanup(file, try_node, &allowed_calls) {
                continue;
            }
            reporter.report(
                start,
                end,
                "Handle the error with `do`/`catch` or propagate it with `try` instead of discarding it with `try?`.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func load() throws -> Int { 1 }\nfunc run() throws { _ = try load() }",
                "func load() throws -> Int { 1 }\nfunc run() { _ = try! load() }",
                "let text = \"try? load()\"",
                "struct Stream { func close() throws {} }\nfunc run(_ s: Stream) { try? s.close() }",
                "struct Stream { func close() throws {} }\nfunc run(_ s: Stream) { try?\n  s.close() }",
                "struct Stream { func close() throws {} }\nfunc run(_ s: Stream) { try? /* cleanup */ s.close() }",
                "struct Stream { func close() async throws {} }\nfunc run(_ s: Stream) async { try? await s.close() }",
                "struct Stream { func close() throws {} }\nfunc run(_ s: Stream) { let _ = (try? s.close()) ?? () }",
            ]),
            invalid: strings(&[
                "struct Stream { func open() throws {} }\nfunc run(_ s: Stream) { try? s.open() }",
                "struct Stream { func close(force: Bool) throws {} }\nfunc run(_ s: Stream) { try? s.close(force: true) }",
                "func a() throws -> Int { 1 }\nfunc b() throws -> Int { 2 }\nfunc run() { _ = try? a() + b() }",
                "struct Stream { func close() throws {} }\nfunc run(_ s: Stream) { _ = try? s.close() ?? () }",
                "let text = \"\\(try? load())\"",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("allowed_calls".to_string(), toml::Value::Array(Vec::new()))],
            Examples {
                valid: strings(&["func run() throws { _ = try load() }"]),
                invalid: strings(&[
                    "struct Stream { func close() throws {} }\nfunc run(_ s: Stream) { try? s.close() }",
                ]),
                ..Examples::default()
            },
        )]
    }
}

fn optional_try_span(file: &SourceFile, try_node: usize) -> Option<(usize, usize)> {
    let start = file.syntax.nodes[try_node].start as usize;
    let end = start + "try?".len();
    (file.text.get(start..end) == Some("try?")).then_some((start, end))
}

fn is_allowed_cleanup(file: &SourceFile, try_node: usize, allowed_calls: &[&str]) -> bool {
    if allowed_calls.is_empty() || continues_in_sequence(file, try_node) {
        return false;
    }
    let syntax = &file.syntax;
    let Some([operand]) = syntax.children(try_node).exact::<1>() else {
        return false;
    };
    let mut expr = operand;
    loop {
        let next = ungroup(file, expr);
        if next != expr {
            expr = next;
            continue;
        }
        if syntax.kind(expr) == NodeKind::AwaitExpr
            && let Some([inner]) = syntax.children(expr).exact::<1>()
        {
            expr = inner;
            continue;
        }
        break;
    }
    if syntax.kind(expr) != NodeKind::FunctionCallExpr {
        return false;
    }
    if !has_no_arguments(file, expr) {
        return false;
    }
    let Some(callee) = syntax.children(expr).first() else {
        return false;
    };
    let Some(name) = call_target_name(file, callee) else {
        return false;
    };
    allowed_calls.contains(&name)
}

fn continues_in_sequence(file: &SourceFile, try_node: usize) -> bool {
    let syntax = &file.syntax;
    let Some(parent) = syntax.parent(try_node) else {
        return false;
    };
    if syntax.kind(parent) != NodeKind::SequenceExpr {
        return false;
    }
    let parts = syntax.children(parent);
    parts.iter().position(|part| part == try_node).is_some_and(|pos| pos + 1 < parts.len())
}

fn has_no_arguments(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    if parts.iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr) {
        return false;
    }
    let Some(list) = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    !syntax.children(list).iter().any(|part| syntax.kind(part) == NodeKind::LabeledExpr)
}

fn call_target_name(file: &SourceFile, callee: usize) -> Option<&str> {
    let syntax = &file.syntax;
    match syntax.kind(callee) {
        NodeKind::MemberAccessExpr => accessed_member(file, callee),
        NodeKind::DeclReferenceExpr => {
            let [tok] = code_slice(file, callee) else { return None };
            Some(bare(file.code_text(*tok)))
        }
        _ => None,
    }
}
