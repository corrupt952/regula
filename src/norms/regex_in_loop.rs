use super::nodes::{accessed_member, bare, code_slice, generic_shadows, has_modifier_child, node_range, node_text};
use super::safety::is_iterated_sequence;
use super::strings;
use super::types::{Types, ungroup};
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};

pub(super) struct RegexInLoop;

impl Norm for RegexInLoop {
    norm_meta! {
        id: "regex-in-loop",
        group: Safety,
        description: "Hoist `NSRegularExpression(pattern:)`, `Regex(...)`, and regex literals (`/…/`, `#/…/#`) out of loops; compiling or constructing a regular expression on every iteration is expensive",
        references: &[
            "https://developer.apple.com/documentation/foundation/nsregularexpression",
            "https://developer.apple.com/documentation/swift/regex",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("NSRegularExpression") && !file.text.contains("Regex") && !file.text.contains('/') {
            return Ok(());
        }
        let syntax = &file.syntax;
        for literal in syntax.of_kind(NodeKind::RegexLiteralExpr) {
            if enclosing_loops(file, literal).is_empty() {
                continue;
            }
            let (start, end) = node_range(file, literal);
            reporter.report(
                start,
                end,
                "Hoist this regex literal out of the loop into a constant so it is not reconstructed on every iteration.",
            );
        }
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(matched) = regex_construction(file, call) else { continue };
            let loops = enclosing_loops(file, call);
            if loops.is_empty() {
                continue;
            }
            if let Some(pattern) = matched.pattern_expr
                && depends_on_loop_binding(file, pattern, &loops)
            {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(start, end, matched.message);
            reporter.unless(Query::Global(matched.root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nfunc scan(_ items: [String]) throws {\n  let regex = try NSRegularExpression(pattern: \"abc\")\n  for item in items {\n    let range = NSRange(location: 0, length: item.utf16.count)\n    _ = regex.numberOfMatches(in: item, range: range)\n  }\n}",
                "func scan(_ items: [String]) throws {\n  let regex = try Regex(\"abc\")\n  for item in items {\n    _ = item.contains(regex)\n  }\n}",
                "func scan(_ items: [String]) {\n  let regex = #/abc/#\n  for item in items {\n    _ = item.contains(regex)\n  }\n}",
                "func scan(_ items: [String]) {\n  for item in items {\n    _ = item.range(of: \"abc\", options: .regularExpression)\n  }\n}",
                "func scan(_ patterns: [String]) {\n  for pattern in patterns {\n    _ = try? Regex(pattern)\n  }\n}",
                "func divide(_ items: [Int], _ a: Int, _ b: Int, _ c: Int) {\n  for _ in items {\n    _ = a / b / c\n  }\n}",
                "func lazyInLoop(_ items: [String]) {\n  for _ in items {\n    lazy var regex = try? Regex(\"abc\")\n    _ = regex\n  }\n}",
                "func nested(_ items: [String]) {\n  for _ in items {\n    struct Holder {\n      static let compiled = try? NSRegularExpression(pattern: \"abc\")\n    }\n    _ = Holder.compiled\n  }\n}",
                "func optionalMap(_ value: String?) {\n  _ = value.map { $0.contains(#/abc/#) }\n}",
                "struct Regex { init(_ pattern: String) {} }\nfunc shadowed(_ items: [String]) {\n  for _ in items {\n    _ = Regex(\"abc\")\n  }\n}",
            ]),
            invalid: strings(&[
                "import Foundation\nfunc scan(_ items: [String]) {\n  for _ in items {\n    _ = try? NSRegularExpression(pattern: \"abc\")\n  }\n}",
                "import Foundation\nfunc scan(_ items: [String]) {\n  for _ in items {\n    let _: NSRegularExpression? = try? .init(pattern: \"abc\")\n  }\n}",
                "func scan(_ items: [String], _ running: Bool) {\n  while running {\n    _ = try? Regex(\"abc\")\n  }\n}",
                "func scan(_ items: [String]) {\n  items.forEach { item in\n    _ = item.contains(#/abc/#)\n  }\n}",
                "func scan(_ items: [String]) -> [Bool] {\n  items.map { $0.contains(#/abc/#) }\n}",
                "func scan(_ items: [String]) -> String? {\n  items.first(where: { $0.contains(#/abc/#) })\n}",
            ]),
            ..Examples::default()
        }
    }
}

struct RegexMatch {
    root: &'static str,
    pattern_expr: Option<usize>,
    message: &'static str,
}

fn regex_construction(file: &SourceFile, call: usize) -> Option<RegexMatch> {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    let callee = parts.first()?;
    let at = node_range(file, callee).0;
    let kind = syntax.kind(callee);
    if kind == NodeKind::MemberAccessExpr && syntax.children(callee).is_empty() {
        return implicit_member_regex(file, call, callee, at);
    }
    let tokens = code_slice(file, callee);
    let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
    let trimmed = match texts.as_slice() {
        [head @ .., ".", "init"] => head,
        all => all,
    };
    let (root, is_ns) = match trimmed {
        ["NSRegularExpression"] => ("NSRegularExpression", true),
        ["Foundation", ".", "NSRegularExpression"] => ("Foundation", true),
        ["Regex"] => ("Regex", false),
        ["_StringProcessing", ".", "Regex"] => ("_StringProcessing", false),
        ["Swift", ".", "Regex"] => ("Swift", false),
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    if is_ns {
        let pattern = first_labeled_argument(file, call, "pattern")?;
        return Some(RegexMatch {
            root,
            pattern_expr: Some(pattern),
            message: "Hoist `NSRegularExpression(pattern:)` out of the loop; compiling it on every iteration is expensive.",
        });
    }
    if let Some(pattern) = first_argument(file, call) {
        return Some(RegexMatch {
            root,
            pattern_expr: Some(pattern),
            message: "Hoist `Regex(...)` out of the loop; compiling it on every iteration is expensive.",
        });
    }
    if parts.iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr) {
        let closure = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ClosureExpr)?;
        return Some(RegexMatch {
            root,
            pattern_expr: Some(closure),
            message: "Hoist `Regex { ... }` out of the loop; building it on every iteration is expensive.",
        });
    }
    None
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells module qualification with `.` and generic/optional types with `<...>`/`?`/`!`"
)]
fn implicit_member_regex(file: &SourceFile, call: usize, callee: usize, at: usize) -> Option<RegexMatch> {
    if code_slice(file, callee).iter().map(|&t| file.code_text(t)).collect::<Vec<_>>() != [".", "init"] {
        return None;
    }
    let syntax = &file.syntax;
    let mut node = call;
    if let Some(parent) = syntax.parent(node).filter(|&p| syntax.kind(p) == NodeKind::TryExpr) {
        node = parent;
    }
    let init = syntax.parent(node).filter(|&p| syntax.kind(p) == NodeKind::InitializerClause)?;
    let binding = syntax.parent(init).filter(|&p| syntax.kind(p) == NodeKind::PatternBinding)?;
    let annotation = syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::TypeAnnotation)?;
    let mut written = node_text(file, annotation).trim();
    written = written.strip_prefix(':').unwrap_or(written).trim();
    while let Some(rest) = written.strip_suffix('?').or_else(|| written.strip_suffix('!')) {
        written = rest.trim();
    }
    let base = written.split('<').next()?.trim();
    let (root, is_ns) = match base {
        "NSRegularExpression" => ("NSRegularExpression", true),
        "Foundation.NSRegularExpression" => ("Foundation", true),
        "Regex" => ("Regex", false),
        "_StringProcessing.Regex" => ("_StringProcessing", false),
        "Swift.Regex" => ("Swift", false),
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    if is_ns {
        let pattern = first_labeled_argument(file, call, "pattern")?;
        Some(RegexMatch {
            root,
            pattern_expr: Some(pattern),
            message: "Hoist `NSRegularExpression(pattern:)` out of the loop; compiling it on every iteration is expensive.",
        })
    } else {
        let pattern = first_argument(file, call)?;
        Some(RegexMatch {
            root,
            pattern_expr: Some(pattern),
            message: "Hoist `Regex(...)` out of the loop; compiling it on every iteration is expensive.",
        })
    }
}

fn first_labeled_argument(file: &SourceFile, call: usize, wanted: &str) -> Option<usize> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    let first = syntax.children(list).into_iter().find(|&part| syntax.kind(part) == NodeKind::LabeledExpr)?;
    let value = syntax.children(first).last()?;
    let [label, colon, ..] = code_slice(file, first) else { return None };
    (file.code_text(*colon) == ":" && bare(file.code_text(*label)) == wanted).then_some(value)
}

fn first_argument(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    let first = syntax.children(list).into_iter().find(|&part| syntax.kind(part) == NodeKind::LabeledExpr)?;
    syntax.children(first).last()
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

#[expect(clippy::disallowed_methods, reason = "`$0`, `$1`, ... are Swift's shorthand closure parameters")]
fn depends_on_loop_binding(file: &SourceFile, pattern: usize, loops: &[usize]) -> bool {
    let syntax = &file.syntax;
    let Some(&outermost) = loops.last() else { return false };
    let (outer_start, outer_end) = node_range(file, outermost);
    let bindings = file.bindings();
    let references = std::iter::once(pattern)
        .filter(|&node| syntax.kind(node) == NodeKind::DeclReferenceExpr)
        .chain(syntax.of_kind_within(NodeKind::DeclReferenceExpr, pattern));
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
    }
    false
}
