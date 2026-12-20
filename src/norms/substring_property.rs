use super::nodes::{accessed_member, bare, code_slice, generic_shadows, node_range, node_text};
use super::strings;
use super::types::{Types, ungroup};
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{Bound, Context, Decl, NodeKind, SourceFile};

const SUBSTRING_METHODS: &[&str] = &["split", "prefix", "suffix", "dropFirst", "dropLast", "drop", "trimmingPrefix"];
const MAX_EXPR_DEPTH: usize = 8;

pub(super) struct StoredSubstringProperty;

impl Norm for StoredSubstringProperty {
    norm_meta! {
        id: "stored-substring-property",
        group: Safety,
        description: "Store `String` instead of `Substring` on types; a `Substring` keeps the entire original `String` buffer alive",
        known_problems: &[
            "Types that partition an entire original `String` into multiple `Substring` properties without keeping a sibling `String` property cannot be distinguished statically from partial slices.",
        ],
        references: &["https://developer.apple.com/documentation/swift/substring"],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        let has_candidate = file.text.contains("Substring")
            || file.text.contains("split")
            || file.text.contains("prefix")
            || file.text.contains("suffix")
            || file.text.contains("drop")
            || file.text.contains("trimmingPrefix")
            || (file.syntax.of_kind(NodeKind::SubscriptCallExpr).next().is_some()
                && (file.text.contains("..") || file.text.contains("Range")));
        if !has_candidate {
            return Ok(());
        }
        for (index, decl) in file.decls.iter().enumerate() {
            if !decl.kind.is_type() {
                continue;
            }
            let stored: Vec<&Decl> = decl
                .children
                .iter()
                .map(|&child| &file.decls[child])
                .filter(|member| {
                    member.context == Context::TypeBody
                        && member.is_stored_instance_property()
                        && !member.has_modifier("class")
                })
                .collect();
            if stored.is_empty() {
                continue;
            }
            let mut backed = None;
            for &member in &stored {
                for bound in file.bound_of(member) {
                    let Some(found) = check_bound(file, index, bound) else { continue };
                    if *backed.get_or_insert_with(|| holds_backing_string(file, &stored)) {
                        break;
                    }
                    let token = &file.tokens[bound.token];
                    reporter.report(token.start(), token.end(), found.message);
                    reporter.unless(Query::Global(found.root.to_string()));
                }
                if backed == Some(true) {
                    break;
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct Holder {\n  let value: String\n}",
                "struct Holder {\n  let source: String\n  let slice: Substring\n}",
                "struct Holder {\n  static let shared: Substring = \"abc\".prefix(1)\n  var computed: Substring { \"abc\".prefix(1) }\n}",
                "struct Holder {\n  let copied = String(\"hello\".prefix(2))\n  let parts = \"a,b\".split(separator: \",\").map(String.init)\n}",
                "struct Holder {\n  let callback: (Substring) -> Int\n}",
                "struct Substring {}\nstruct Holder {\n  let value: Substring\n}",
            ]),
            invalid: strings(&[
                "struct Holder {\n  let value: Substring\n}",
                "struct Holder {\n  var value: Substring?\n}",
                "struct Holder {\n  let parts: [Substring]\n}",
                "struct Holder {\n  let value: Swift.Substring\n}",
                "struct Holder {\n  let parts = \"a,b\".split(separator: \",\")\n}",
                "struct Holder {\n  let head = \"hello\".prefix(2)\n}",
            ]),
            ..Examples::default()
        }
    }
}

struct SubstringFinding {
    root: &'static str,
    message: &'static str,
}

fn check_bound(file: &SourceFile, owner: usize, bound: &Bound) -> Option<SubstringFinding> {
    let at = file.tokens[bound.token].start();
    if let Some(annotation) = bound.annotation {
        let (root, message) = find_substring_in_type(file, annotation)?;
        if is_shadowed(file, annotation, owner, root, at) {
            return None;
        }
        return Some(SubstringFinding { root, message });
    }
    let value = bound.value?;
    let (root, message) = substring_expr(file, value, MAX_EXPR_DEPTH)?;
    if is_shadowed(file, value, owner, root, at) {
        return None;
    }
    Some(SubstringFinding { root, message })
}

fn is_shadowed(file: &SourceFile, node: usize, owner: usize, root: &str, at: usize) -> bool {
    if file.bindings().hides(root, at) || generic_shadows(file, node, root) {
        return true;
    }
    let owner_decl = &file.decls[owner];
    if let Some(name) = owner_decl.name.as_deref()
        && bare(name) == root
    {
        return true;
    }
    false
}

fn holds_backing_string(file: &SourceFile, stored: &[&Decl]) -> bool {
    stored.iter().any(|member| {
        file.bound_of(member).iter().any(|bound| {
            let at = file.tokens[bound.token].start();
            if let Some(annotation) = bound.annotation {
                return is_string_type(file, annotation) && !file.bindings().hides("String", at);
            }
            bound.value.is_some_and(|value| is_string_literal_or_init(file, value))
        })
    })
}

fn is_string_type(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::FunctionType | NodeKind::MetatypeType => false,
        NodeKind::TypeAnnotation
        | NodeKind::OptionalType
        | NodeKind::ImplicitlyUnwrappedOptionalType
        | NodeKind::AttributedType => syntax.children(node).into_iter().any(|child| is_string_type(file, child)),
        NodeKind::IdentifierType => {
            let texts = type_head_tokens(file, node);
            match texts.as_slice() {
                ["String"] => true,
                ["Optional"] => syntax
                    .children(node)
                    .into_iter()
                    .find(|&child| syntax.kind(child) == NodeKind::GenericArgumentClause)
                    .is_some_and(|args| {
                        let inner = syntax.children(args);
                        inner.len() == 1 && inner.first().is_some_and(|first| is_string_type(file, first))
                    }),
                _ => false,
            }
        }
        NodeKind::MemberType => {
            matches!(type_head_tokens(file, node).as_slice(), ["Swift", ".", "String"] | ["String"])
        }
        _ => false,
    }
}

fn is_string_literal_or_init(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    let node = unwrap_expr(file, node);
    match syntax.kind(node) {
        NodeKind::StringLiteralExpr => true,
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(node).first() else { return false };
            matches!(type_head_tokens(file, callee).as_slice(), ["String"] | ["Swift", ".", "String"])
        }
        _ => Types::of(file).nominal(node) == Some("String"),
    }
}

fn find_substring_in_type(file: &SourceFile, node: usize) -> Option<(&'static str, &'static str)> {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::FunctionType | NodeKind::MetatypeType => None,
        NodeKind::IdentifierType => {
            let texts = type_head_tokens(file, node);
            if texts.as_slice() == ["Substring"] {
                return Some((
                    "Substring",
                    "Avoid storing `Substring` on a type; it keeps the entire original `String` buffer alive. Convert it with `String(...)`.",
                ));
            }
            for child in syntax.children(node) {
                if syntax.kind(child) == NodeKind::GenericArgumentClause
                    && let Some(found) = find_substring_in_type(file, child)
                {
                    return Some(found);
                }
            }
            None
        }
        NodeKind::MemberType => {
            let texts = type_head_tokens(file, node);
            match texts.as_slice() {
                ["Swift", ".", "Substring"] => Some((
                    "Swift",
                    "Avoid storing `Swift.Substring` on a type; it keeps the entire original `String` buffer alive. Convert it with `String(...)`.",
                )),
                ["Substring"] => Some((
                    "Substring",
                    "Avoid storing `Substring` on a type; it keeps the entire original `String` buffer alive. Convert it with `String(...)`.",
                )),
                _ => {
                    for child in syntax.children(node) {
                        if syntax.kind(child) == NodeKind::GenericArgumentClause
                            && let Some(found) = find_substring_in_type(file, child)
                        {
                            return Some(found);
                        }
                    }
                    None
                }
            }
        }
        NodeKind::TypeAnnotation
        | NodeKind::OptionalType
        | NodeKind::ImplicitlyUnwrappedOptionalType
        | NodeKind::AttributedType
        | NodeKind::ArrayType
        | NodeKind::DictionaryType
        | NodeKind::TupleType
        | NodeKind::TupleTypeElement
        | NodeKind::GenericArgumentClause => {
            syntax.children(node).into_iter().find_map(|child| find_substring_in_type(file, child))
        }
        _ => None,
    }
}

fn type_head_tokens(file: &SourceFile, node: usize) -> Vec<&str> {
    code_slice(file, node)
        .iter()
        .map(|&token| file.code_text(token))
        .take_while(|&text| text != "<")
        .map(bare)
        .collect()
}

fn unwrap_expr(file: &SourceFile, mut node: usize) -> usize {
    let syntax = &file.syntax;
    loop {
        node = ungroup(file, node);
        match syntax.kind(node) {
            NodeKind::TryExpr
            | NodeKind::AwaitExpr
            | NodeKind::ForceUnwrapExpr
            | NodeKind::UnsafeExpr
            | NodeKind::ConsumeExpr
            | NodeKind::CopyExpr
            | NodeKind::BorrowExpr => {
                let Some(inner) = syntax.children(node).last() else { return node };
                node = inner;
            }
            _ => return node,
        }
    }
}

fn substring_expr(file: &SourceFile, expr: usize, depth: usize) -> Option<(&'static str, &'static str)> {
    if depth == 0 {
        return None;
    }
    let syntax = &file.syntax;
    let node = unwrap_expr(file, expr);
    match syntax.kind(node) {
        NodeKind::FunctionCallExpr => {
            let parts = syntax.children(node);
            let callee = parts.first()?;
            match syntax.kind(callee) {
                NodeKind::DeclReferenceExpr => match type_head_tokens(file, callee).as_slice() {
                    ["String"] | ["Swift", ".", "String"] => None,
                    ["Substring"] => Some((
                        "Substring",
                        "This stored property holds a `Substring`, which keeps the entire original `String` buffer alive. Store a `String` instead.",
                    )),
                    _ => None,
                },
                NodeKind::MemberAccessExpr => {
                    let head = type_head_tokens(file, callee);
                    match head.as_slice() {
                        ["Swift", ".", "String"] => return None,
                        ["Swift", ".", "Substring"] => {
                            return Some((
                                "Swift",
                                "This stored property holds a `Swift.Substring`, which keeps the entire original `String` buffer alive. Store a `String` instead.",
                            ));
                        }
                        _ => {}
                    }
                    let method = accessed_member(file, callee)?;
                    if !SUBSTRING_METHODS.contains(&method) {
                        return None;
                    }
                    let receiver = syntax.children(callee).first()?;
                    if !is_string_or_substring(file, receiver, depth - 1) {
                        return None;
                    }
                    let message = if method == "split" {
                        "`String.split(separator:)` returns `[Substring]`, keeping the entire original `String` buffer alive. Convert elements with `.map(String.init)`."
                    } else {
                        "This expression returns a `Substring`, which keeps the entire original `String` buffer alive. Wrap it in `String(...)` before storing."
                    };
                    Some(("Substring", message))
                }
                _ => None,
            }
        }
        NodeKind::SubscriptCallExpr => {
            let parts = syntax.children(node);
            let receiver = parts.first()?;
            if !is_string_or_substring(file, receiver, depth - 1) {
                return None;
            }
            let list = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
            let args: Vec<usize> =
                syntax.children(list).into_iter().filter(|&part| syntax.kind(part) == NodeKind::LabeledExpr).collect();
            let [arg] = args.as_slice() else { return None };
            let value = syntax.children(*arg).last()?;
            is_range_expr(file, value).then_some((
                "Substring",
                "Subscripting a `String` by a range returns a `Substring`, keeping the entire original `String` buffer alive. Wrap it in `String(...)` before storing.",
            ))
        }
        _ => None,
    }
}

fn is_string_or_substring(file: &SourceFile, expr: usize, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    let syntax = &file.syntax;
    let node = unwrap_expr(file, expr);
    match syntax.kind(node) {
        NodeKind::StringLiteralExpr => true,
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(node).first() else { return false };
            if matches!(type_head_tokens(file, callee).as_slice(), ["String"] | ["Swift", ".", "String"]) {
                return true;
            }
            substring_expr(file, node, depth).is_some()
        }
        NodeKind::SubscriptCallExpr => substring_expr(file, node, depth).is_some(),
        _ => {
            if let Some(nominal) = Types::of(file).nominal(node) {
                return matches!(nominal, "String" | "Substring");
            }
            // Fallback for file-scope `let source = "hello"` referenced inside a type body.
            if syntax.kind(node) == NodeKind::DeclReferenceExpr {
                let name = bare(node_text(file, node).trim());
                let at = node_range(file, node).0;
                if let Some(decl_index) = file.bindings().declared_by(name, at) {
                    let decl = &file.decls[decl_index];
                    return file.bound_of(decl).iter().any(|bound| {
                        bare(file.token_text(bound.token)) == name
                            && (bound.annotation.is_some_and(|ann| is_string_type(file, ann))
                                || bound.value.is_some_and(|val| {
                                    matches!(syntax.kind(unwrap_expr(file, val)), NodeKind::StringLiteralExpr)
                                }))
                    });
                }
            }
            false
        }
    }
}

fn is_range_expr(file: &SourceFile, expr: usize) -> bool {
    let syntax = &file.syntax;
    let node = unwrap_expr(file, expr);
    match syntax.kind(node) {
        NodeKind::SequenceExpr => syntax.children(node).iter().any(|part| {
            syntax.kind(part) == NodeKind::BinaryOperatorExpr && matches!(node_text(file, part).trim(), "..<" | "...")
        }),
        NodeKind::PrefixOperatorExpr | NodeKind::PostfixOperatorExpr => {
            code_slice(file, node).iter().any(|&token| matches!(file.code_text(token), "..<" | "..."))
        }
        _ => Types::of(file).nominal(node).is_some_and(|name| {
            matches!(name, "Range" | "ClosedRange" | "PartialRangeFrom" | "PartialRangeUpTo" | "PartialRangeThrough")
        }),
    }
}
