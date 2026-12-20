use super::nodes::{
    accessed_member, bare, code_slice, function_name_token, generic_shadows, has_modifier_child, node_range, node_text,
};
use super::safety::is_iterated_sequence;
use super::strings;
use super::types::{Types, ungroup};
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};

const ARRAY_MEMBERS: &[&str] = &["count", "first", "last"];

pub(super) struct ArrayCopyInLoop;

impl Norm for ArrayCopyInLoop {
    norm_meta! {
        id: "array-copy-in-loop",
        group: Safety,
        description: "Avoid copying a collection with `Array(...)` on every loop iteration or recursive call; hoist invariant conversions out of loops and pass `ArraySlice` in recursion",
        references: &[
            "https://developer.apple.com/documentation/swift/array/init(_:)-890d5",
            "https://developer.apple.com/documentation/swift/arrayslice",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("Array") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut mutations: Option<Vec<(usize, &str)>> = None;

        // (1a) Array(<expr>)[...] inside a loop
        for subscript in syntax.of_kind(NodeKind::SubscriptCallExpr) {
            let Some(base) = syntax.children(subscript).first() else { continue };
            let Some((root, inner_expr)) = array_conversion(file, ungroup(file, base)) else { continue };
            let loops = enclosing_loops(file, subscript);
            if loops.is_empty() {
                continue;
            }
            let mutated = mutations.get_or_insert_with(|| collect_mutations(file));
            if depends_on_loops(file, inner_expr, &loops, mutated) {
                continue;
            }
            let (start, end) = node_range(file, subscript);
            reporter.report(
                start,
                end,
                "Hoist `Array(...)` out of the loop; copying the collection on every iteration is O(n) per pass.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }

        // (1b) Array(<expr>).count / .first / .last inside a loop
        for access in syntax.of_kind(NodeKind::MemberAccessExpr) {
            let Some(member) = accessed_member(file, access) else { continue };
            if !ARRAY_MEMBERS.contains(&member) {
                continue;
            }
            if syntax.parent(access).is_some_and(|parent| {
                syntax.kind(parent) == NodeKind::FunctionCallExpr && syntax.children(parent).first() == Some(access)
            }) {
                continue;
            }
            let Some(receiver) = syntax.children(access).first() else { continue };
            let Some((root, inner_expr)) = array_conversion(file, ungroup(file, receiver)) else { continue };
            let loops = enclosing_loops(file, access);
            if loops.is_empty() {
                continue;
            }
            let mutated = mutations.get_or_insert_with(|| collect_mutations(file));
            if depends_on_loops(file, inner_expr, &loops, mutated) {
                continue;
            }
            let (start, end) = node_range(file, access);
            reporter.report(
                start,
                end,
                format!(
                    "Hoist `Array(...)` out of the loop; copying the collection just to read `.{member}` on every iteration is O(n) per pass."
                ),
            );
            reporter.unless(Query::Global(root.to_string()));
        }

        // (1c) Array(<expr>).contains(...) inside a loop
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(callee) = syntax.children(call).first() else { continue };
            if accessed_member(file, callee) != Some("contains") {
                continue;
            }
            let Some(receiver) = syntax.children(callee).first() else { continue };
            let Some((root, inner_expr)) = array_conversion(file, ungroup(file, receiver)) else { continue };
            let loops = enclosing_loops(file, call);
            if loops.is_empty() {
                continue;
            }
            let mutated = mutations.get_or_insert_with(|| collect_mutations(file));
            if depends_on_loops(file, inner_expr, &loops, mutated) {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(
                start,
                end,
                "Hoist `Array(...)` out of the loop (or convert to a `Set`); copying the collection to call `contains` on every iteration is O(n) per pass.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }

        // (2) Recursive calls passing Array(<param>.dropFirst()/dropLast()/[...])
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(func_node) = enclosing_function(file, call) else { continue };
            let Some(fn_name_tok) = function_name_token(file, func_node) else { continue };
            let fn_name = bare(file.token_text(fn_name_tok));
            if !is_self_call(file, call, fn_name) {
                continue;
            }
            let array_params = array_parameters(file, func_node);
            if array_params.is_empty() {
                continue;
            }
            let Some(list) = syntax.children(call).into_iter().find(|&p| syntax.kind(p) == NodeKind::ArgumentList)
            else {
                continue;
            };
            for arg in syntax.children(list) {
                if syntax.kind(arg) != NodeKind::LabeledExpr {
                    continue;
                }
                let Some(value) = syntax.children(arg).last() else { continue };
                let value = ungroup(file, value);
                let Some((root, slice_expr)) = array_conversion(file, value) else { continue };
                if !is_param_slice(file, slice_expr, &array_params) {
                    continue;
                }
                let (start, end) = node_range(file, value);
                reporter.report(
                    start,
                    end,
                    "Avoid wrapping a sliced array parameter in `Array(...)` on every recursive call; accept `ArraySlice` instead to avoid O(n) copies per step.",
                );
                reporter.unless(Query::Global(root.to_string()));
            }
        }

        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(_ text: String, _ xs: [Int]) {\n  let chars = Array(text)\n  for i in 0..<xs.count {\n    _ = chars[i]\n  }\n}",
                "func f(_ texts: [String]) {\n  for text in texts {\n    _ = Array(text)[0]\n  }\n}",
                "func f(_ xs: [Int]) {\n  for _ in xs {\n    _ = Array(repeating: 0, count: 3).count\n    _ = Array<Int>().first\n  }\n}",
                "func sum(_ slice: ArraySlice<Int>) -> Int {\n  guard let first = slice.first else { return 0 }\n  return first + sum(slice.dropFirst())\n}",
                "func f(_ text: String) -> Int {\n  guard !text.isEmpty else { return 0 }\n  return 1 + f(String(text.dropFirst()))\n}",
            ]),
            invalid: strings(&[
                "func f(_ text: String, _ xs: [Int]) {\n  for i in 0..<xs.count {\n    _ = Array(text)[i]\n  }\n}",
                "func f(_ text: String, _ xs: [Int]) {\n  for _ in xs {\n    _ = Array(text).count\n  }\n}",
                "func f(_ set: Set<Int>, _ xs: [Int]) {\n  for _ in xs {\n    _ = Array(set).first\n  }\n}",
                "func sum(_ values: [Int]) -> Int {\n  guard let first = values.first else { return 0 }\n  return first + sum(Array(values.dropFirst()))\n}",
                "func sum(_ values: [Int]) -> Int {\n  guard let first = values.first else { return 0 }\n  return first + sum(Array(values[1...]))\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn array_conversion(file: &SourceFile, call: usize) -> Option<(&'static str, usize)> {
    let syntax = &file.syntax;
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let parts = syntax.children(call);
    if parts.iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr) {
        return None;
    }
    let callee = parts.first()?;
    let at = node_range(file, callee).0;
    let tokens: Vec<&str> =
        code_slice(file, callee).iter().map(|&t| file.code_text(t)).take_while(|&t| t != "<").map(bare).collect();
    let root = match tokens.as_slice() {
        ["Array"] => "Array",
        ["Swift", ".", "Array"] => "Swift",
        ["ContiguousArray"] => "ContiguousArray",
        ["Swift", ".", "ContiguousArray"] => "Swift",
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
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
    Some((root, value))
}

fn enclosing_function(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        match syntax.kind(ancestor) {
            NodeKind::Decl(PortKind::Func) => return Some(ancestor),
            NodeKind::Decl(
                PortKind::Init
                | PortKind::Deinit
                | PortKind::Subscript
                | PortKind::Class
                | PortKind::Struct
                | PortKind::Enum
                | PortKind::Actor
                | PortKind::Protocol
                | PortKind::Extension,
            ) => return None,
            _ => {}
        }
    }
    None
}

fn is_self_call(file: &SourceFile, call: usize, fn_name: &str) -> bool {
    let syntax = &file.syntax;
    let Some(callee) = syntax.children(call).first() else { return false };
    let at = node_range(file, callee).0;
    match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => {
            bare(node_text(file, callee).trim()) == fn_name && file.bindings().parameter_of(fn_name, at).is_none()
        }
        NodeKind::MemberAccessExpr => {
            let Some(base) = syntax.children(callee).first() else { return false };
            node_text(file, base).trim() == "self" && accessed_member(file, callee) == Some(fn_name)
        }
        _ => false,
    }
}

fn array_parameters(file: &SourceFile, func_node: usize) -> Vec<(&str, usize)> {
    let syntax = &file.syntax;
    let header = syntax
        .children(func_node)
        .into_iter()
        .find(|&c| syntax.kind(c) == NodeKind::FunctionSignature)
        .unwrap_or(func_node);
    let Some(clause) = syntax.children(header).into_iter().find(|&c| syntax.kind(c) == NodeKind::ParameterClause)
    else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for param in syntax.children(clause) {
        if syntax.kind(param) != NodeKind::Parameter {
            continue;
        }
        let code = code_slice(file, param);
        let Some(colon) = code.iter().position(|&token| file.code_text(token) == ":") else { continue };
        let colon_end = file.code_token(code[colon]).end();
        let Some(type_node) =
            syntax.children(param).into_iter().find(|&part| syntax.nodes[part].start as usize >= colon_end)
        else {
            continue;
        };
        if !is_array_type(file, type_node) {
            continue;
        }
        let Some(name_tok) = code[..colon].iter().map(|&t| file.code_text(t)).filter(|&t| t != "_").last() else {
            continue;
        };
        result.push((bare(name_tok), node_range(file, param).0));
    }
    result
}

fn is_array_type(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::TypeAnnotation => syntax.children(node).into_iter().any(|c| is_array_type(file, c)),
        NodeKind::ArrayType => true,
        NodeKind::IdentifierType | NodeKind::MemberType => {
            let head: Vec<&str> =
                code_slice(file, node).iter().map(|&t| file.code_text(t)).take_while(|&t| t != "<").map(bare).collect();
            matches!(
                head.as_slice(),
                ["Array"]
                    | ["Swift", ".", "Array"]
                    | ["ContiguousArray"]
                    | ["Swift", ".", "ContiguousArray"]
                    | ["ArraySlice"]
                    | ["Swift", ".", "ArraySlice"]
            )
        }
        _ => false,
    }
}

fn is_param_slice(file: &SourceFile, expr: usize, params: &[(&str, usize)]) -> bool {
    let syntax = &file.syntax;
    let node = ungroup(file, expr);
    let base = match syntax.kind(node) {
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(node).first() else { return false };
            if !matches!(accessed_member(file, callee), Some("dropFirst" | "dropLast")) {
                return false;
            }
            let Some(receiver) = syntax.children(callee).first() else { return false };
            ungroup(file, receiver)
        }
        NodeKind::SubscriptCallExpr => {
            let Some(receiver) = syntax.children(node).first() else { return false };
            ungroup(file, receiver)
        }
        _ => return false,
    };
    if syntax.kind(base) != NodeKind::DeclReferenceExpr {
        return false;
    }
    let name = bare(node_text(file, base).trim());
    let at = node_range(file, base).0;
    params.iter().any(|&(param_name, param_start)| {
        if param_name != name {
            return false;
        }
        match file.bindings().innermost_span(name, at) {
            Some((span_start, _)) => span_start <= param_start,
            None => true,
        }
    })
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
