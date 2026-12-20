use super::nodes::{accessed_member, bare, code_slice, generic_shadows, has_modifier_child, node_range, node_text};
use super::safety::{is_iterated_sequence, self_member};
use super::strings;
use super::types::{Types, ungroup};
use crate::module::Query;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};

const DEFAULT_MIN_ITERATIONS: usize = 4;
const MAX_DEPTH: usize = 6;

pub(super) struct DispatchGlobalAsyncInLoop;

impl Norm for DispatchGlobalAsyncInLoop {
    norm_meta! {
        id: "dispatch-global-async-in-loop",
        group: Concurrency,
        description: "Avoid calling `.async` on `DispatchQueue.global(...)` or a concurrent `DispatchQueue` inside a loop; submitting unbounded work that may block can cause thread explosion with excessive threads, memory, and context-switch overhead. Use `DispatchQueue.concurrentPerform(iterations:)` or a Swift concurrency `TaskGroup` instead (option: min_iterations)",
        references: &[
            "https://developer.apple.com/videos/play/wwdc2021/10254/",
            "https://developer.apple.com/documentation/dispatch/dispatchqueue/2016088-concurrentperform",
        ],
        source: Community,
        options: &[OptionSpec::integer("min_iterations", DEFAULT_MIN_ITERATIONS)],
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let min_iterations = options.integer("min_iterations", DEFAULT_MIN_ITERATIONS);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("DispatchQueue") || !file.text.contains("async") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(callee) = syntax.children(call).first() else { continue };
            if syntax.kind(callee) != NodeKind::MemberAccessExpr || accessed_member(file, callee) != Some("async") {
                continue;
            }
            let Some(receiver) = syntax.children(callee).first() else { continue };
            let loops = enclosing_loops(file, call);
            if loops.is_empty() {
                continue;
            }
            if is_below_min_iterations(file, &loops, min_iterations) {
                continue;
            }
            let Some(root) = resolve_global_or_concurrent_queue(file, receiver, MAX_DEPTH) else {
                continue;
            };
            let (start, end) = node_range(file, call);
            reporter.report(
                start,
                end,
                "Submitting async work to a global or concurrent queue inside a loop can cause thread explosion (excessive threads, memory, and context switches). Use `DispatchQueue.concurrentPerform(iterations:)` or a Swift concurrency `TaskGroup` instead.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Dispatch\nfunc f() { DispatchQueue.global().async { } }",
                "import Dispatch\nfunc f(_ items: [Int]) {\n  for _ in items { DispatchQueue.main.async { } }\n}",
                "import Dispatch\nfunc f(_ items: [Int]) {\n  let serial = DispatchQueue(label: \"serial\")\n  for _ in items { serial.async { } }\n}",
                "import Dispatch\nfunc f(_ items: [Int]) {\n  for _ in items { DispatchQueue.global().asyncAfter(deadline: .now() + 1) { } }\n}",
                "import Dispatch\nfunc f() {\n  for _ in 0..<3 { DispatchQueue.global().async { } }\n}",
                "import Dispatch\nfunc f(_ opt: Int?) {\n  _ = opt.map { _ in DispatchQueue.global().async { } }\n}",
                "struct DispatchQueue {\n  static func global() -> DispatchQueue { DispatchQueue() }\n  func async(_ block: () -> Void) {}\n}\nfunc f(_ items: [Int]) {\n  for _ in items { DispatchQueue.global().async { } }\n}",
            ]),
            invalid: strings(&[
                "import Dispatch\nfunc f(_ items: [Int]) {\n  for _ in items { DispatchQueue.global().async { } }\n}",
                "import Dispatch\nfunc f(_ items: [Int]) {\n  for _ in items { DispatchQueue.global(qos: .utility).async { } }\n}",
                "import Dispatch\nfunc f(_ items: [Int]) {\n  let q = DispatchQueue(label: \"work\", attributes: .concurrent)\n  for _ in items { q.async { } }\n}",
                "import Dispatch\nfunc f(_ cond: Bool) {\n  while cond { DispatchQueue.global().async { } }\n}",
                "import Dispatch\nfunc f(_ items: [Int]) {\n  items.forEach { _ in DispatchQueue.global().async { } }\n}",
                "import Dispatch\nfunc f() {\n  for _ in 0..<4 { DispatchQueue.global().async { } }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn resolve_global_or_concurrent_queue(file: &SourceFile, node: usize, depth: usize) -> Option<&'static str> {
    let depth = depth.checked_sub(1)?;
    let syntax = &file.syntax;
    let mut expr = ungroup(file, node);
    while matches!(syntax.kind(expr), NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr) {
        expr = ungroup(file, syntax.children(expr).first()?);
    }
    let at = node_range(file, expr).0;
    match syntax.kind(expr) {
        NodeKind::FunctionCallExpr => {
            let callee = syntax.children(expr).first()?;
            let tokens = code_slice(file, callee);
            let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
            let trimmed = match texts.as_slice() {
                [head @ .., ".", "init"] => head,
                all => all,
            };
            match trimmed {
                ["DispatchQueue", ".", "global"] => not_shadowed(file, expr, at, "DispatchQueue"),
                ["Dispatch", ".", "DispatchQueue", ".", "global"] => not_shadowed(file, expr, at, "Dispatch"),
                ["DispatchQueue"] if has_concurrent_attribute(file, expr) => {
                    not_shadowed(file, expr, at, "DispatchQueue")
                }
                ["Dispatch", ".", "DispatchQueue"] if has_concurrent_attribute(file, expr) => {
                    not_shadowed(file, expr, at, "Dispatch")
                }
                _ => None,
            }
        }
        NodeKind::MemberAccessExpr => {
            let member = accessed_member(file, expr)?;
            let base = syntax.children(expr).first().map(|base| ungroup(file, base))?;
            if syntax.kind(base) == NodeKind::DeclReferenceExpr && node_text(file, base).trim() == "self" {
                let declared = self_member(file, node_range(file, base).0, member)?;
                let bound = Types::bound_named(file, declared, member)?;
                return resolve_global_or_concurrent_queue(file, bound.value?, depth);
            }
            None
        }
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, expr).trim());
            let declared = file.bindings().declared_by(name, at)?;
            let bound = Types::bound_named(file, declared, name)?;
            resolve_global_or_concurrent_queue(file, bound.value?, depth)
        }
        _ => None,
    }
}

fn not_shadowed(file: &SourceFile, node: usize, at: usize, root: &'static str) -> Option<&'static str> {
    if file.bindings().hides(root, at) || generic_shadows(file, node, root) {
        return None;
    }
    Some(root)
}

fn has_concurrent_attribute(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let Some(list) = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    for arg in syntax.children(list) {
        if syntax.kind(arg) != NodeKind::LabeledExpr {
            continue;
        }
        let Some((label, colon)) = code_slice(file, arg).split_first().and_then(|(l, rest)| Some((l, rest.first()?)))
        else {
            continue;
        };
        if file.code_text(*colon) != ":" || bare(file.code_text(*label)) != "attributes" {
            continue;
        }
        let Some(value) = syntax.children(arg).last() else { continue };
        return expr_contains_concurrent(file, value);
    }
    false
}

fn expr_contains_concurrent(file: &SourceFile, expr: usize) -> bool {
    let syntax = &file.syntax;
    let expr = ungroup(file, expr);
    match syntax.kind(expr) {
        NodeKind::MemberAccessExpr => accessed_member(file, expr) == Some("concurrent"),
        NodeKind::CollectionExpr => syntax.children(expr).into_iter().any(|item| expr_contains_concurrent(file, item)),
        _ => {
            let tokens = code_slice(file, expr);
            tokens.windows(2).any(|w| file.code_text(w[0]) == "." && bare(file.code_text(w[1])) == "concurrent")
        }
    }
}

fn enclosing_loops(file: &SourceFile, node: usize) -> Vec<usize> {
    let syntax = &file.syntax;
    let mut loops = Vec::new();
    let mut below = node;
    for ancestor in syntax.ancestors(node) {
        let kind = syntax.kind(ancestor);
        match kind {
            NodeKind::Decl(PortKind::Var | PortKind::Let)
                if (has_modifier_child(file, ancestor, "lazy")
                    || has_modifier_child(file, ancestor, "static")
                    || has_modifier_child(file, ancestor, "class"))
                    && syntax.kind(below) == NodeKind::PatternBinding =>
            {
                return Vec::new();
            }
            NodeKind::Decl(
                PortKind::Func
                | PortKind::Init
                | PortKind::Deinit
                | PortKind::Subscript
                | PortKind::Class
                | PortKind::Struct
                | PortKind::Enum
                | PortKind::Actor
                | PortKind::Protocol
                | PortKind::Extension,
            ) => break,
            NodeKind::WhileStmt | NodeKind::RepeatStmt => loops.push(ancestor),
            NodeKind::ForStmt => {
                if !is_iterated_sequence(file, ancestor, below) {
                    loops.push(ancestor);
                }
            }
            NodeKind::ClosureExpr => {
                if iterates_closure(file, ancestor) {
                    loops.push(ancestor);
                } else {
                    break;
                }
            }
            _ => {}
        }
        below = ancestor;
    }
    loops
}

fn iterates_closure(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let mut call = syntax.parent(closure);
    while let Some(node) = call.filter(|&node| {
        matches!(syntax.kind(node), NodeKind::LabeledExpr | NodeKind::ArgumentList | NodeKind::TrailingClosure)
    }) {
        call = syntax.parent(node);
    }
    let Some(call) = call.filter(|&node| syntax.kind(node) == NodeKind::FunctionCallExpr) else {
        return false;
    };
    let Some(callee) = syntax.children(call).first() else { return false };
    if syntax.kind(callee) != NodeKind::MemberAccessExpr {
        return false;
    }
    let Some(method) = accessed_member(file, callee) else { return false };
    match method {
        "forEach" | "filter" | "allSatisfy" | "removeAll" | "drop" | "prefix" | "firstIndex" | "lastIndex"
        | "sorted" | "sort" | "min" | "max" | "split" | "reduce" | "first" | "last" | "contains" => true,
        "map" | "compactMap" | "flatMap" => {
            let Some(base) = syntax.children(callee).first() else { return false };
            is_sequence_receiver(file, base)
        }
        _ => false,
    }
}

fn is_sequence_receiver(file: &SourceFile, base: usize) -> bool {
    let syntax = &file.syntax;
    let base = ungroup(file, base);
    match syntax.kind(base) {
        NodeKind::OptionalChainingExpr => false,
        NodeKind::CollectionExpr => true,
        NodeKind::SequenceExpr => syntax.children(base).iter().any(|part| {
            syntax.kind(part) == NodeKind::BinaryOperatorExpr && matches!(node_text(file, part).trim(), "..<" | "...")
        }),
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(base).first() else { return false };
            matches!(
                accessed_member(file, callee),
                Some(
                    "filter"
                        | "map"
                        | "compactMap"
                        | "flatMap"
                        | "enumerated"
                        | "reversed"
                        | "sorted"
                        | "prefix"
                        | "dropFirst"
                        | "dropLast"
                        | "split"
                )
            ) || matches!(node_text(file, callee).trim(), "Array" | "Set" | "ContiguousArray" | "zip")
        }
        _ => Types::of(file).nominal(base).is_some_and(|name| {
            matches!(
                name,
                "Array"
                    | "ArraySlice"
                    | "ContiguousArray"
                    | "Set"
                    | "Dictionary"
                    | "String"
                    | "Substring"
                    | "Range"
                    | "ClosedRange"
            )
        }),
    }
}

fn is_below_min_iterations(file: &SourceFile, loops: &[usize], min_iterations: usize) -> bool {
    if min_iterations == 0 {
        return false;
    }
    let mut total: usize = 1;
    for &loop_node in loops {
        if file.syntax.kind(loop_node) != NodeKind::ForStmt {
            return false;
        }
        let Some(count) = constant_for_range_count(file, loop_node) else {
            return false;
        };
        total = total.saturating_mul(count);
        if total >= min_iterations {
            return false;
        }
    }
    total < min_iterations
}

fn constant_for_range_count(file: &SourceFile, stmt: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let &in_tok = file.code_of(stmt).iter().find(|&&tok| file.code_text(tok) == "in")?;
    let after_in = file.code_token(in_tok).end();
    let seq = syntax.children(stmt).into_iter().find(|&part| syntax.nodes[part].start as usize >= after_in)?;
    let seq = ungroup(file, seq);
    let parts = syntax.children(seq);
    if syntax.kind(seq) != NodeKind::SequenceExpr {
        return None;
    }
    let [left, op, right] = parts.exact::<3>()?;
    if syntax.kind(op) != NodeKind::BinaryOperatorExpr {
        return None;
    }
    let op_text = node_text(file, op).trim();
    let start = parse_int_literal(node_text(file, left).trim())?;
    let end = parse_int_literal(node_text(file, right).trim())?;
    let count = match op_text {
        "..<" => end.checked_sub(start)?.max(0),
        "..." => end.checked_sub(start)?.checked_add(1)?.max(0),
        _ => return None,
    };
    usize::try_from(count).ok()
}

fn parse_int_literal(text: &str) -> Option<i128> {
    let cleaned: String = text.chars().filter(|&c| c != '_').collect();
    cleaned.parse::<i128>().ok()
}
