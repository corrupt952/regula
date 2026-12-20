use super::nodes::{bare, code_slice, function_name_token, generic_shadows, has_modifier_child, node_range, node_text};
use super::safety::inside_loop_in_same_scope;
use super::strings;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile, TokenKind};

pub(super) const FOUNDATION_FORMATTERS: [&str; 10] = [
    "DateFormatter",
    "NumberFormatter",
    "ISO8601DateFormatter",
    "MeasurementFormatter",
    "DateComponentsFormatter",
    "DateIntervalFormatter",
    "ByteCountFormatter",
    "RelativeDateTimeFormatter",
    "ListFormatter",
    "PersonNameComponentsFormatter",
];

const LOCALIZED_STRING_FORMATTERS: [(&str, &[&str]); 2] =
    [("DateFormatter", &["from", "dateStyle", "timeStyle"]), ("NumberFormatter", &["from", "number"])];

const VALUE_EXTENSIONS: [&str; 7] = ["Date", "Int", "Double", "Float", "Decimal", "TimeInterval", "Measurement"];

pub(super) struct FormatterInComputedProperty;

impl Norm for FormatterInComputedProperty {
    norm_meta! {
        id: "formatter-in-computed-property",
        group: Safety,
        description: "Avoid allocating Foundation formatters (`DateFormatter`, `NumberFormatter`, `ISO8601DateFormatter`, `MeasurementFormatter`, `DateComponentsFormatter`, `DateIntervalFormatter`, `ByteCountFormatter`, `RelativeDateTimeFormatter`, `ListFormatter`, `PersonNameComponentsFormatter`) inside instance computed properties, value-type extensions, or UIKit/AppKit cell-preparation and drawing methods; reuse a shared `static let` formatter or prefer `Date.formatted(...)`",
        references: &[
            "https://developer.apple.com/videos/play/wwdc2025/306/",
            "https://developer.apple.com/documentation/foundation/date/formatted(date:time:)",
            "https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/Foundation/DateFormatter.swift",
            "https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/Foundation/NumberFormatter.swift",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("Formatter") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(matched) = formatter_allocation(file, call) else { continue };
            // Defer loops and iterating closures to `formatter-in-loop` to avoid duplicate reports.
            if inside_loop_in_same_scope(file, call) {
                continue;
            }
            let Some(context) = enclosing_hot_context(file, call) else { continue };
            let (start, end) = node_range(file, call);
            let message = format_message(matched.formatter, matched.localized_string, context);
            reporter.report(start, end, message);
            reporter.unless(Query::Global(matched.root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nstruct Event {\n  static let formatter = DateFormatter()\n  let date: Date\n  var label: String { Self.formatter.string(from: date) }\n}",
                "import Foundation\nstruct Event {\n  var dateFormatter: DateFormatter { DateFormatter() }\n}",
                "import Foundation\nstruct Event {\n  lazy var formatter: NumberFormatter = { NumberFormatter() }()\n}",
                "import Foundation\nstruct Event {\n  let date: Date\n  var labels: [String] { [date].map { DateFormatter().string(from: $0) } }\n}",
                "import Foundation\nextension Date {\n  static let iso = ISO8601DateFormatter()\n  func makeFormatter() -> DateFormatter { DateFormatter() }\n}",
                "struct DateFormatter { func string(from: Int) -> String { \"\" } }\nstruct Event {\n  var label: String { DateFormatter().string(from: 1) }\n}",
                "import Foundation\nfunc format(_ date: Date) -> String {\n  DateFormatter().string(from: date)\n}",
            ]),
            invalid: strings(&[
                "import Foundation\nstruct Event {\n  let date: Date\n  var label: String {\n    DateFormatter().string(from: date)\n  }\n}",
                "import Foundation\nextension Date {\n  func display() -> String {\n    ISO8601DateFormatter().string(from: self)\n  }\n}",
                "import Foundation\nclass Controller {\n  func draw(_ rect: CGRect) {\n    _ = NumberFormatter()\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

struct FormatterMatch {
    formatter: &'static str,
    root: &'static str,
    localized_string: bool,
}

enum HotContext {
    ComputedProperty,
    Extension(&'static str),
    UiMethod(&'static str),
}

fn format_message(formatter: &'static str, localized_string: bool, context: HotContext) -> String {
    let where_clause = match context {
        HotContext::ComputedProperty => "a computed property".to_string(),
        HotContext::Extension(ext) => format!("an extension on `{ext}`"),
        HotContext::UiMethod(method) => format!("`{method}`"),
    };
    let action = if localized_string {
        format!("`{formatter}.localizedString(...)` allocates a new formatter on every call")
    } else {
        format!("allocating `{formatter}()` on every access is expensive")
    };
    if formatter == "DateFormatter" {
        format!(
            "Reuse a shared `static let` `{formatter}` or prefer `Date.formatted(...)` in {where_clause}; {action}."
        )
    } else {
        format!("Reuse a shared `static let` `{formatter}` in {where_clause}; {action}.")
    }
}

fn formatter_allocation(file: &SourceFile, call: usize) -> Option<FormatterMatch> {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    let callee = parts.first()?;
    let at = node_range(file, callee).0;

    if syntax.kind(callee) == NodeKind::MemberAccessExpr && syntax.children(callee).is_empty() {
        if !has_empty_args_and_no_closure(file, call) {
            return None;
        }
        let (formatter, root) = implicit_member_formatter(file, call, callee, at)?;
        return Some(FormatterMatch { formatter, root, localized_string: false });
    }

    let spelled: String = node_text(file, callee).chars().filter(|c| !c.is_whitespace()).collect();
    let written = without_init(&spelled);
    let (module, path) = split_foundation_prefix(written);

    if let Some(formatter) = FOUNDATION_FORMATTERS.into_iter().find(|&name| name == path) {
        if !has_empty_args_and_no_closure(file, call) {
            return None;
        }
        let root = module.unwrap_or(formatter);
        if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
            return None;
        }
        return Some(FormatterMatch { formatter, root, localized_string: false });
    }

    let (formatter, labels) = LOCALIZED_STRING_FORMATTERS
        .into_iter()
        .find(|&(name, _)| path.split_once('.') == Some((name, "localizedString")))?;
    if argument_labels(file, call)? != labels {
        return None;
    }
    let root = module.unwrap_or(formatter);
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some(FormatterMatch { formatter, root, localized_string: true })
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells module qualification with `Foundation.` and explicit initializer calls with `.init`"
)]
fn without_init(written: &str) -> &str {
    written.strip_suffix("init").and_then(|head| head.trim_end().strip_suffix('.')).unwrap_or(written)
}

fn split_foundation_prefix(written: &str) -> (Option<&'static str>, &str) {
    match written.split_once('.') {
        Some(("Foundation", rest)) => (Some("Foundation"), rest),
        _ => (None, written),
    }
}

fn has_empty_args_and_no_closure(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    if parts.iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr) {
        return false;
    }
    match parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) {
        Some(list) => syntax.children(list).into_iter().all(|part| syntax.kind(part) != NodeKind::LabeledExpr),
        None => true,
    }
}

fn argument_labels(file: &SourceFile, call: usize) -> Option<Vec<&str>> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    syntax
        .children(list)
        .into_iter()
        .map(|argument| {
            let [label, colon, ..] = code_slice(file, argument) else { return None };
            (file.code_text(*colon) == ":").then(|| bare(file.code_text(*label)))
        })
        .collect()
}

fn implicit_member_formatter(
    file: &SourceFile,
    call: usize,
    callee: usize,
    at: usize,
) -> Option<(&'static str, &'static str)> {
    if code_slice(file, callee).iter().map(|&t| file.code_text(t)).collect::<Vec<_>>() != [".", "init"] {
        return None;
    }
    let syntax = &file.syntax;
    let mut node = call;
    while let Some(parent) = syntax.parent(node) {
        if matches!(syntax.kind(parent), NodeKind::TupleExpr) && syntax.children(parent).len() == 1 {
            node = parent;
        } else {
            break;
        }
    }
    let init = syntax.parent(node).filter(|&p| syntax.kind(p) == NodeKind::InitializerClause)?;
    let binding = syntax.parent(init).filter(|&p| syntax.kind(p) == NodeKind::PatternBinding)?;
    let annotation = syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::TypeAnnotation)?;
    let (formatter, root) = formatter_from_type_text(node_text(file, annotation))?;
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some((formatter, root))
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells type annotations with leading `:`, optional suffixes `?`/`!`, and module qualification `.`"
)]
fn formatter_from_type_text(raw: &str) -> Option<(&'static str, &'static str)> {
    let mut written = raw.trim();
    written = written.strip_prefix(':').unwrap_or(written).trim();
    while let Some(rest) = written.strip_suffix('?').or_else(|| written.strip_suffix('!')) {
        written = rest.trim();
    }
    let compact: String = written.chars().filter(|c| !c.is_whitespace()).collect();
    let (module, path) = split_foundation_prefix(&compact);
    let formatter = FOUNDATION_FORMATTERS.into_iter().find(|&name| name == path)?;
    Some((formatter, module.unwrap_or(formatter)))
}

fn enclosing_hot_context(file: &SourceFile, node: usize) -> Option<HotContext> {
    let syntax = &file.syntax;
    let mut below = node;
    let mut saw_accessor_block = false;
    let mut seen_accessor: Option<usize> = None;

    for ancestor in syntax.ancestors(node) {
        match syntax.kind(ancestor) {
            NodeKind::ClosureExpr => return None,
            NodeKind::Accessor => {
                seen_accessor = Some(ancestor);
            }
            NodeKind::AccessorBlock => {
                saw_accessor_block = true;
            }
            NodeKind::Decl(PortKind::Var | PortKind::Let) => {
                if !saw_accessor_block {
                    if has_modifier_child(file, ancestor, "static")
                        || has_modifier_child(file, ancestor, "class")
                        || has_modifier_child(file, ancestor, "lazy")
                    {
                        return None;
                    }
                    // Local bindings inside a computed property, extension method, or UI hook
                    // (e.g. `let nf: NumberFormatter = .init()`) belong to their enclosing body.
                    if is_type_member_or_top_level(file, ancestor) {
                        return None;
                    }
                    below = ancestor;
                    continue;
                }
                if let Some(acc) = seen_accessor
                    && !accessor_is_getter(file, acc)
                {
                    return None;
                }
                if has_modifier_child(file, ancestor, "static")
                    || has_modifier_child(file, ancestor, "class")
                    || has_modifier_child(file, ancestor, "lazy")
                {
                    return None;
                }
                if var_returns_formatter(file, ancestor) {
                    return None;
                }
                if is_swiftui_view_body(file, ancestor) {
                    return None;
                }
                if let Some(ext) = direct_value_extension(file, ancestor) {
                    return Some(HotContext::Extension(ext));
                }
                return Some(HotContext::ComputedProperty);
            }
            NodeKind::Decl(PortKind::Func) => {
                if syntax.kind(below) != NodeKind::CodeBlock {
                    return None;
                }
                if func_returns_formatter(file, ancestor) {
                    return None;
                }
                if let Some(method) = ui_cell_or_draw_method(file, ancestor) {
                    return Some(HotContext::UiMethod(method));
                }
                if let Some(ext) = direct_value_extension(file, ancestor) {
                    return Some(HotContext::Extension(ext));
                }
                return None;
            }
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
        below = ancestor;
    }
    None
}

fn is_type_member_or_top_level(file: &SourceFile, decl: usize) -> bool {
    let syntax = &file.syntax;
    let Some(parent) = syntax.parent(decl) else {
        return true;
    };
    matches!(
        syntax.kind(parent),
        NodeKind::MemberBlock
            | NodeKind::SourceFile
            | NodeKind::Decl(
                PortKind::Struct
                    | PortKind::Class
                    | PortKind::Enum
                    | PortKind::Actor
                    | PortKind::Protocol
                    | PortKind::Extension
            )
    )
}

fn accessor_is_getter(file: &SourceFile, accessor: usize) -> bool {
    let tokens = file.code_of(accessor);
    let mut i = 0;
    while i < tokens.len() {
        let token = file.code_token(tokens[i]);
        let text = token.text(&file.text);
        if token.kind == TokenKind::Attribute {
            i += 1;
            if text == "@" {
                i += 1;
            }
            if i < tokens.len() && file.code_text(tokens[i]) == "(" {
                let mut depth = 1usize;
                i += 1;
                while i < tokens.len() && depth > 0 {
                    match file.code_text(tokens[i]) {
                        "(" => depth += 1,
                        ")" => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            continue;
        }
        if matches!(text, "nonisolated" | "mutating" | "nonmutating") {
            i += 1;
            continue;
        }
        return text == "get";
    }
    false
}

fn var_returns_formatter(file: &SourceFile, var_node: usize) -> bool {
    let syntax = &file.syntax;
    syntax
        .children(var_node)
        .into_iter()
        .filter(|&c| syntax.kind(c) == NodeKind::PatternBinding)
        .flat_map(|b| syntax.children(b))
        .filter(|&c| syntax.kind(c) == NodeKind::TypeAnnotation)
        .any(|ann| formatter_from_type_text(node_text(file, ann)).is_some())
}

fn func_returns_formatter(file: &SourceFile, func_node: usize) -> bool {
    let syntax = &file.syntax;
    let header = syntax
        .children(func_node)
        .into_iter()
        .find(|&c| syntax.kind(c) == NodeKind::FunctionSignature)
        .unwrap_or(func_node);
    let tokens = code_slice(file, header);
    let Some(arrow_pos) = tokens.iter().position(|&t| file.code_text(t) == "->") else {
        return false;
    };
    let start = file.code_token(tokens[arrow_pos]).end();
    let end = syntax
        .children(func_node)
        .into_iter()
        .find(|&c| syntax.kind(c) == NodeKind::CodeBlock)
        .map_or_else(|| node_range(file, func_node).1, |block| node_range(file, block).0);
    let ret_text = file.text.get(start..end).unwrap_or("");
    formatter_from_type_text(ret_text).is_some()
}

fn is_swiftui_view_body(file: &SourceFile, var_node: usize) -> bool {
    let syntax = &file.syntax;
    let binding = syntax.children(var_node).into_iter().find(|&c| syntax.kind(c) == NodeKind::PatternBinding);
    let Some(binding) = binding else { return false };
    let is_body_name = syntax
        .children(binding)
        .into_iter()
        .find(|&c| syntax.kind(c) == NodeKind::IdentifierPattern)
        .is_some_and(|pat| bare(node_text(file, pat).trim()) == "body");
    if !is_body_name {
        return false;
    }
    let returns_some_view =
        syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::TypeAnnotation).is_some_and(|ann| {
            let compact: String = node_text(file, ann).chars().filter(|c| !c.is_whitespace()).collect();
            matches!(compact.as_str(), ":someView" | ":someSwiftUI.View" | ":View" | ":SwiftUI.View")
        });
    if returns_some_view {
        return true;
    }
    enclosing_type_conforms_to_view(file, var_node)
}

fn enclosing_type_conforms_to_view(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    let Some(owner) = syntax.ancestors(node).find(|&a| {
        matches!(
            syntax.kind(a),
            NodeKind::Decl(PortKind::Struct | PortKind::Class | PortKind::Enum | PortKind::Actor | PortKind::Extension)
        )
    }) else {
        return false;
    };
    if node_inherits_view(file, owner) {
        return true;
    }
    if syntax.kind(owner) == NodeKind::Decl(PortKind::Extension)
        && let Some(ext_name) = extended_type_base_name(file, owner)
    {
        return syntax
            .of_kind(NodeKind::Decl(PortKind::Struct))
            .chain(syntax.of_kind(NodeKind::Decl(PortKind::Class)))
            .any(|ty| type_decl_name(file, ty) == Some(ext_name) && node_inherits_view(file, ty));
    }
    false
}

fn node_inherits_view(file: &SourceFile, decl: usize) -> bool {
    let syntax = &file.syntax;
    let Some(clause) = syntax.children(decl).into_iter().find(|&c| syntax.kind(c) == NodeKind::InheritanceClause)
    else {
        return false;
    };
    code_slice(file, clause).iter().any(|&tok| matches!(bare(file.code_text(tok)), "View"))
}

fn direct_value_extension(file: &SourceFile, member: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let parent = syntax.parent(member)?;
    let owner = if syntax.kind(parent) == NodeKind::MemberBlock { syntax.parent(parent)? } else { parent };
    if syntax.kind(owner) != NodeKind::Decl(PortKind::Extension) {
        return None;
    }
    let name = extended_type_base_name(file, owner)?;
    VALUE_EXTENSIONS.into_iter().find(|&ext| ext == name)
}

fn extended_type_base_name(file: &SourceFile, ext_node: usize) -> Option<&str> {
    let tokens = code_slice(file, ext_node);
    let kw = tokens.iter().position(|&t| file.code_text(t) == "extension")?;
    let mut parts = Vec::new();
    for &tok in &tokens[kw + 1..] {
        let text = file.code_text(tok);
        if matches!(text, ":" | "{" | "where" | "<") {
            break;
        }
        if text != "." {
            parts.push(bare(text));
        }
    }
    match parts.as_slice() {
        [single] => Some(single),
        ["Foundation", name] | ["Swift", name] => Some(name),
        _ => None,
    }
}

fn type_decl_name(file: &SourceFile, decl: usize) -> Option<&str> {
    let tokens = code_slice(file, decl);
    let kw = tokens.iter().position(|&t| matches!(file.code_text(t), "struct" | "class" | "enum" | "actor"))?;
    tokens.get(kw + 1).map(|&t| bare(file.code_text(t)))
}

fn ui_cell_or_draw_method(file: &SourceFile, func_node: usize) -> Option<&'static str> {
    let name_tok = function_name_token(file, func_node)?;
    let name = bare(file.token_text(name_tok));
    let labels = param_external_labels(file, func_node);
    match name {
        "cellForRowAt" => Some("cellForRowAt"),
        "cellForItemAt" => Some("cellForItemAt"),
        "viewForHeaderInSection" => Some("viewForHeaderInSection"),
        "viewForFooterInSection" => Some("viewForFooterInSection"),
        "drawRect" => Some("drawRect"),
        "layoutSubviews" => Some("layoutSubviews"),
        "layout" if labels.is_empty() => Some("layout"),
        "draw" if labels.len() == 1 && matches!(labels[0], "_" | "in" | "to") => Some("draw"),
        "tableView" => {
            if labels.contains(&"cellForRowAt") {
                Some("tableView(_:cellForRowAt:)")
            } else if labels.contains(&"viewForHeaderInSection") {
                Some("tableView(_:viewForHeaderInSection:)")
            } else if labels.contains(&"viewForFooterInSection") {
                Some("tableView(_:viewForFooterInSection:)")
            } else if labels.contains(&"willDisplay") {
                Some("tableView(_:willDisplay:forRowAt:)")
            } else if labels.contains(&"willDisplayHeaderView") {
                Some("tableView(_:willDisplayHeaderView:forSection:)")
            } else if labels.contains(&"willDisplayFooterView") {
                Some("tableView(_:willDisplayFooterView:forSection:)")
            } else if labels.contains(&"viewFor") && labels.contains(&"row") {
                Some("tableView(_:viewFor:row:)")
            } else {
                None
            }
        }
        "collectionView" => {
            if labels.contains(&"cellForItemAt") {
                Some("collectionView(_:cellForItemAt:)")
            } else if labels.contains(&"viewForSupplementaryElementOfKind") {
                Some("collectionView(_:viewForSupplementaryElementOfKind:at:)")
            } else if labels.contains(&"willDisplay") {
                Some("collectionView(_:willDisplay:forItemAt:)")
            } else if labels.contains(&"willDisplaySupplementaryView") {
                Some("collectionView(_:willDisplaySupplementaryView:forElementKind:at:)")
            } else {
                None
            }
        }
        _ => None,
    }
}

fn param_external_labels(file: &SourceFile, func_node: usize) -> Vec<&str> {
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
    syntax
        .children(clause)
        .into_iter()
        .filter(|&p| syntax.kind(p) == NodeKind::Parameter)
        .filter_map(|p| {
            let code = code_slice(file, p);
            let colon = code.iter().position(|&t| file.code_text(t) == ":")?;
            code.get(..colon).and_then(|head| head.first()).map(|&t| bare(file.code_text(t)))
        })
        .collect()
}
