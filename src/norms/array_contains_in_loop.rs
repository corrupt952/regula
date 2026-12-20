use super::nodes::{accessed_member, bare, code_slice, has_modifier_child, node_range, node_text};
use super::references::{Resolved, declared_elsewhere, declared_elsewhere_any, resolve};
use super::safety::is_iterated_sequence;
use super::strings;
use super::types::{Types, ungroup};
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};

const ARRAYS: &[&str] = &["Array", "ContiguousArray"];

pub(super) struct ArrayContainsInLoop;

impl Norm for ArrayContainsInLoop {
    norm_meta! {
        id: "array-contains-in-loop",
        group: Safety,
        description: "Avoid calling `contains(_:)` on an `Array` inside a loop; convert to a `Set` outside the loop for O(1) lookups (for very small arrays, linear scan may still be faster)",
        references: &[
            "https://developer.apple.com/documentation/swift/sequence/contains(_:)",
            "https://developer.apple.com/documentation/swift/set/contains(_:)",
        ],
        source: Community,
        on_by_default: false,
        scan_needs: crate::module::ScanNeeds::NOMINALS,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("contains") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut mutations: Option<Vec<(usize, &str)>> = None;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(callee) = parts.first() else { continue };
            if accessed_member(file, callee) != Some("contains") {
                continue;
            }
            let Some(arg_expr) = single_unlabeled_argument(file, call) else { continue };
            let Some(raw_receiver) = syntax.children(callee).first() else { continue };
            let receiver = ungroup(file, raw_receiver);
            if syntax.kind(receiver) == NodeKind::CollectionExpr {
                continue;
            }
            let loops = enclosing_loops(file, call);
            if loops.is_empty() {
                continue;
            }
            let (declared_at, nominal, lookup) = match resolve(file, receiver, ARRAYS) {
                Some(Resolved::Here(nominal, declared_at)) => (declared_at, Some(nominal), None),
                Some(Resolved::Elsewhere(declared_at, lookup)) => (declared_at, None, Some(lookup)),
                None => continue,
            };
            let mutated = mutations.get_or_insert_with(|| collect_mutations(file));
            let has_loop_dependent_lookup = loops.iter().enumerate().any(|(idx, &loop_node)| {
                let (loop_start, loop_end) = node_range(file, loop_node);
                let declared_inside = declared_at >= loop_start && declared_at < loop_end;
                !declared_inside && depends_on_loops(file, arg_expr, &loops[..=idx], mutated)
            });
            if !has_loop_dependent_lookup {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(
                start,
                end,
                "Calling `contains(_:)` on an `Array` inside a loop is O(n) per iteration. Convert it to a `Set` outside the loop for O(1) lookups (for very small arrays, linear scan may still be faster).",
            );
            match (nominal, lookup) {
                (Some(nominal), _) => reporter.unless(declared_elsewhere(nominal)),
                (None, Some(lookup)) => {
                    reporter.unless(lookup.unless_other_than(ARRAYS));
                    reporter.unless(declared_elsewhere_any(ARRAYS));
                }
                (None, None) => {}
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(_ set: Set<Int>, _ xs: [Int]) {\n  for x in xs {\n    _ = set.contains(x)\n  }\n}",
                "func f(_ arr: [Int], _ xs: [Int]) {\n  for x in xs {\n    _ = arr.contains(where: { $0 == x })\n  }\n}",
                "func f(_ xs: [Int]) {\n  for x in xs {\n    _ = [1, 2, 3].contains(x)\n  }\n}",
                "func f(_ xs: [Int]) {\n  for x in xs {\n    let local = [1, 2, 3]\n    _ = local.contains(x)\n  }\n}",
                "func f(_ arr: [Int], _ xs: [Int], _ target: Int) {\n  for _ in xs {\n    _ = arr.contains(target)\n  }\n}",
                "func f(_ dict: [Int: String], _ xs: [Int]) {\n  for x in xs {\n    _ = dict.keys.contains(x)\n  }\n}",
                "func f(_ arr: [Int], _ maybe: Int?) {\n  _ = maybe.map { arr.contains($0) }\n}",
            ]),
            invalid: strings(&[
                "func f(_ arr: [Int], _ xs: [Int]) {\n  for x in xs {\n    _ = arr.contains(x)\n  }\n}",
                "func f(_ arr: Array<Int>, _ xs: [Int]) {\n  for x in xs {\n    _ = arr.contains(x)\n  }\n}",
                "func f(_ arr: ContiguousArray<Int>, _ xs: [Int]) {\n  for x in xs {\n    _ = arr.contains(x)\n  }\n}",
                "func f(_ arr: [Int], _ xs: [Int]) {\n  xs.forEach { x in\n    _ = arr.contains(x)\n  }\n}",
                "func f(_ arr: [Int], _ xs: [Int]) -> [Bool] {\n  xs.map { arr.contains($0) }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn single_unlabeled_argument(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    if parts.iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr) {
        return None;
    }
    let list = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    let args: Vec<usize> =
        syntax.children(list).into_iter().filter(|&part| syntax.kind(part) == NodeKind::LabeledExpr).collect();
    let [arg] = args.as_slice() else { return None };
    let value = syntax.children(*arg).last()?;
    let (arg_start, value_start) = (node_range(file, *arg).0, node_range(file, value).0);
    if arg_start != value_start && !file.text[arg_start..value_start].trim().is_empty() {
        return None;
    }
    Some(value)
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

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's grammar an operator ending in `=` other than comparisons is an assignment operator"
)]
fn collect_mutations(file: &SourceFile) -> Vec<(usize, &str)> {
    let syntax = &file.syntax;
    let mut mutations = Vec::new();
    for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
        let parts = syntax.children(sequence);
        let Some([target, operator]) = parts.first_chunk() else { continue };
        let op = node_text(file, operator).trim();
        let assigns = syntax.kind(operator) == NodeKind::AssignmentExpr
            || (syntax.kind(operator) == NodeKind::BinaryOperatorExpr
                && op.ends_with('=')
                && !matches!(op, "==" | "!=" | "<=" | ">=" | "===" | "!=="));
        if assigns {
            let pos = node_range(file, target).0;
            for &token in code_slice(file, target) {
                mutations.push((pos, bare(file.code_text(token))));
            }
        }
    }
    for inout in syntax.of_kind(NodeKind::InOutExpr) {
        let pos = node_range(file, inout).0;
        for &token in code_slice(file, inout) {
            mutations.push((pos, bare(file.code_text(token))));
        }
    }
    mutations.sort_unstable_by_key(|&(pos, _)| pos);
    mutations
}

fn mutated_within(mutations: &[(usize, &str)], start: usize, end: usize, name: &str) -> bool {
    let first = mutations.partition_point(|&(pos, _)| pos < start);
    mutations[first..].iter().take_while(|&&(pos, _)| pos < end).any(|&(_, target)| target == name)
}

#[expect(clippy::disallowed_methods, reason = "`$0`, `$1`, ... are Swift's shorthand closure parameters")]
fn depends_on_loops(file: &SourceFile, expr: usize, loops: &[usize], mutations: &[(usize, &str)]) -> bool {
    let syntax = &file.syntax;
    let Some(&outermost) = loops.last() else { return false };
    let (outer_start, outer_end) = node_range(file, outermost);
    let bindings = file.bindings();
    let references = std::iter::once(expr)
        .filter(|&node| syntax.kind(node) == NodeKind::DeclReferenceExpr)
        .chain(syntax.of_kind_within(NodeKind::DeclReferenceExpr, expr));
    for reference in references {
        let written = node_text(file, reference).trim();
        let at = node_range(file, reference).0;
        if let Some(digits) = written.strip_prefix('$')
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && let Some(owner) = syntax.ancestors(reference).find(|&a| syntax.kind(a) == NodeKind::ClosureExpr)
            && loops.contains(&owner)
        {
            return true;
        }
        let name = bare(written);
        if let Some((start, _)) = bindings.innermost_span(name, at)
            && start >= outer_start
            && start < outer_end
        {
            return true;
        }
        if mutated_within(mutations, outer_start, outer_end, name) {
            return true;
        }
    }
    false
}
