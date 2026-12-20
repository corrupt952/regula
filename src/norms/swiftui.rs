use super::control_flow::has_comment_between;
use super::nodes::{closure_parameters, code_slice, generic_shadows, last_code_token, node_text, owner, unquoted};
use super::{removal_of, strings};
use crate::module::{Query, type_path};
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::project::{Family, Introduced, Version};
use crate::swiftparse::parser::DeclKind;
use crate::syntax::{Context, DeclKind as SourceDeclKind, LanguageMode, NodeKind, SourceFile};
use std::collections::{HashMap, HashSet};

fn swiftui_name(file: &SourceFile, node: usize, name: &'static str) -> Option<(usize, &'static str)> {
    let (token, root) = match *file.code_of(node) {
        [token] => (token, name),
        [module, dot, token] if unquoted(file.code_text(module)) == "SwiftUI" && file.code_text(dot) == "." => {
            (token, "SwiftUI")
        }
        _ => return None,
    };
    (unquoted(file.code_text(token)) == name && !file.bindings().hides(root, file.syntax.nodes[node].start as usize))
        .then_some((token as usize, root))
}

fn framework_type_name(
    file: &SourceFile,
    node: usize,
    name: &'static str,
    module: &'static str,
) -> Option<(usize, &'static str)> {
    let (token, root) = match *file.code_of(node) {
        [token] => (token, name),
        [qualified_module, dot, token]
            if unquoted(file.code_text(qualified_module)) == module && file.code_text(dot) == "." =>
        {
            (token, module)
        }
        _ => return None,
    };
    (unquoted(file.code_text(token)) == name && !file.bindings().hides(root, file.syntax.nodes[node].start as usize))
        .then_some((token as usize, root))
}

fn constructor(file: &SourceFile, call: usize) -> Option<(usize, usize)> {
    let syntax = &file.syntax;
    let [mut callee, arguments] = syntax.children(call).first_chunk()?;
    if syntax.kind(arguments) != NodeKind::ArgumentList {
        return None;
    }
    if syntax.kind(callee) == NodeKind::MemberAccessExpr
        && last_code_token(file, callee).is_some_and(|token| file.token_text(token) == "init")
    {
        callee = syntax.children(callee).first()?;
    }
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        callee = syntax.children(callee).first()?;
    }
    matches!(syntax.kind(callee), NodeKind::DeclReferenceExpr | NodeKind::MemberAccessExpr)
        .then_some((callee, arguments))
}

pub(super) struct AnyView;

impl Norm for AnyView {
    norm_meta! {
        id: "anyview",
        group: Idioms,
        description: "Keep the concrete view type when possible. SwiftUI rebuilds the hierarchy when the type wrapped by `AnyView` changes",
        references: &["https://developer.apple.com/documentation/swiftui/anyview"],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("AnyView") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let types = syntax.of_kind(NodeKind::IdentifierType).chain(syntax.of_kind(NodeKind::MemberType));
        let callees = syntax
            .of_kind(NodeKind::FunctionCallExpr)
            .filter_map(|call| constructor(file, call).map(|(callee, _)| callee));
        for node in types.chain(callees) {
            let Some((name, root)) = swiftui_name(file, node, "AnyView") else { continue };
            let token = &file.tokens[name];
            reporter.report(
                token.start(),
                token.end(),
                "Keep the concrete view type when possible. SwiftUI rebuilds this hierarchy when the type wrapped by `AnyView` changes.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["import SwiftUI\n\nfunc row() -> some View {\n  Text(\"Row\")\n}"]),
            invalid: strings(&[
                "import SwiftUI\n\nfunc row() -> AnyView {\n              ^^^^^^^\n  SwiftUI.AnyView(Text(\"Row\"))\n          ^^^^^^^\n}",
                "import SwiftUI\n\nlet rows: [AnyView] = []\n           ^^^^^^^",
            ]),
            ..Examples::default()
        }
    }
}

fn integer_literal(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    syntax.kind(node) == NodeKind::IntegerLiteralExpr
        || syntax.kind(node) == NodeKind::PrefixOperatorExpr
            && matches!(syntax.children(node).exact(), Some([operand]) if syntax.kind(operand) == NodeKind::IntegerLiteralExpr)
            && file.code_of(node).first().is_some_and(|&token| file.code_text(token) == "-")
}

fn fixed_range(file: &SourceFile, argument: usize) -> bool {
    let syntax = &file.syntax;
    let Some([range]) = syntax.children(argument).exact() else { return false };
    let Some([lower, operator, upper]) = syntax.children(range).exact() else { return false };
    syntax.kind(range) == NodeKind::SequenceExpr
        && syntax.kind(operator) == NodeKind::BinaryOperatorExpr
        && node_text(file, operator) == "..<"
        && integer_literal(file, lower)
        && integer_literal(file, upper)
}

pub(super) struct ForEachIdSelf;

impl Norm for ForEachIdSelf {
    norm_meta! {
        id: "foreach-id-self",
        group: Safety,
        description: r"Give `ForEach` a stable, unique ID. With `id: \.self`, duplicate elements share an ID and a value change can reset the row's state. Half-open integer range literals are allowed",
        references: &["https://developer.apple.com/documentation/swiftui/foreach/init(_:id:content:)"],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("ForEach") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((callee, arguments)) = constructor(file, call) else { continue };
            let Some([data, id]) = syntax.children(arguments).first_chunk() else { continue };
            let &[label, colon, slash, dot, member] = code_slice(file, id) else { continue };
            if unquoted(file.code_text(label)) != "id"
                || ![colon, slash, dot, member]
                    .into_iter()
                    .map(|token| file.code_text(token))
                    .eq([":", "\\", ".", "self"])
                || fixed_range(file, data)
            {
                continue;
            }
            let Some((_, root)) = swiftui_name(file, callee, "ForEach") else { continue };
            reporter.report(
                file.code_token(label).start(),
                file.code_token(member).end(),
                r"Use a stable, unique ID for each element. With `id: \.self`, duplicate values share an ID and changes to a value can reset its row's state.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Item {\n  let id: Int\n  let title: String\n}\n\nfunc rows(_ items: [Item]) -> some View {\n  ForEach(items, id: \\.id) { Text($0.title) }\n}",
                "import SwiftUI\n\nfunc rows() -> some View {\n  ForEach(0..<10) { Text(String($0)) }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nfunc rows(_ items: [String]) -> some View {\n  ForEach(items, id: \\.self) { Text($0) }\n                 ^^^^^^^^^^\n}",
                "import SwiftUI\n\nfunc rows(_ items: [String]) -> some View {\n  SwiftUI.ForEach(items, id: \\.self, content: { Text($0) })\n                         ^^^^^^^^^^\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn written_callee(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let mut callee = syntax.children(call).first()?;
    if syntax.kind(callee) == NodeKind::MemberAccessExpr
        && last_code_token(file, callee).is_some_and(|token| unquoted(file.token_text(token)) == "init")
    {
        callee = syntax.children(callee).first()?;
    }
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        callee = syntax.children(callee).first()?;
    }
    Some(callee)
}

fn view_call(file: &SourceFile, call: usize, name: &'static str) -> Option<(usize, &'static str)> {
    if file.syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let callee = written_callee(file, call)?;
    let raw = file.code_of(callee);
    let len = raw.iter().position(|&token| file.code_text(token) == "<").unwrap_or(raw.len());
    let tokens = &raw[..len];
    let (token, root) = match *tokens {
        [token] => (token, name),
        [module, dot, token] if unquoted(file.code_text(module)) == "SwiftUI" && file.code_text(dot) == "." => {
            (token, "SwiftUI")
        }
        _ => return None,
    };
    (unquoted(file.code_text(token)) == name && !file.bindings().hides(root, file.syntax.nodes[callee].start as usize))
        .then_some((token as usize, root))
}

fn view_call_among(file: &SourceFile, call: usize, names: &[&'static str]) -> Option<(&'static str, &'static str)> {
    names.iter().find_map(|&name| view_call(file, call, name).map(|(_, root)| (name, root)))
}

fn closure_owner_call(file: &SourceFile, closure: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let mut node = syntax.parent(closure)?;
    while matches!(syntax.kind(node), NodeKind::LabeledExpr | NodeKind::ArgumentList | NodeKind::TrailingClosure) {
        node = syntax.parent(node)?;
    }
    (syntax.kind(node) == NodeKind::FunctionCallExpr && syntax.children(node).first() != Some(closure)).then_some(node)
}

const LAZY_CONTAINERS: [&str; 4] = ["List", "LazyVStack", "LazyHStack", "Table"];
const TRANSPARENT_CONTAINERS: [&str; 3] = ["Section", "Group", "ForEach"];

enum RowsIn {
    Container(&'static str, &'static str),
    Helper(String, String),
}

fn decl_index_of(file: &SourceFile, node: usize) -> Option<usize> {
    decl_at_node(file, node)
}

fn view_returned(file: &SourceFile, decl: &crate::syntax::Decl) -> bool {
    if decl.has_attribute("@ViewBuilder") {
        return true;
    }
    let written =
        |text: &str| matches!(text.split_whitespace().collect::<String>().as_str(), "someView" | "someSwiftUI.View");
    if decl.kind == SourceDeclKind::Var {
        return decl.type_annotation.as_deref().is_some_and(written);
    }
    let end = decl.body.map_or(decl.last + 1, |(open, _)| open);
    let mut after_arrow = false;
    let mut returned = String::new();
    for token in file.code_between(decl.first, end.saturating_sub(1)) {
        let text = file.token_text(token);
        if after_arrow {
            returned.push_str(text);
        } else {
            after_arrow = text == "->";
        }
    }
    written(&returned)
}

fn rows_helper(file: &SourceFile, declaration: usize) -> Option<RowsIn> {
    let index = decl_index_of(file, declaration)?;
    let decl = &file.decls[index];
    if !matches!(decl.kind, SourceDeclKind::Func | SourceDeclKind::Var)
        || decl.context != Context::TypeBody
        || (decl.kind == SourceDeclKind::Var && !decl.computed)
        || !view_returned(file, decl)
    {
        return None;
    }
    let member = decl.name.clone()?;
    let mut path = Vec::new();
    let mut parent = decl.parent;
    while let Some(owner) = parent {
        path.push(file.decls[owner].name.as_deref()?);
        parent = file.decls[owner].parent;
    }
    path.reverse();
    Some(RowsIn::Helper(path.join("."), member))
}

pub(crate) fn lazy_row_names(file: &SourceFile) -> Vec<(usize, &str)> {
    #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
    if !LAZY_CONTAINERS.iter().any(|name| file.text.contains(name)) {
        return Vec::new();
    }
    let syntax = &file.syntax;
    let mut names = Vec::new();
    for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
        if view_call_among(file, call, &LAZY_CONTAINERS).is_none() {
            continue;
        }
        let Some(owner) = syntax.ancestors(call).find(|&ancestor| {
            matches!(
                syntax.kind(ancestor),
                NodeKind::Decl(
                    DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
                )
            )
        }) else {
            continue;
        };
        let Some(index) = decl_index_of(file, owner) else { continue };
        for (node, name) in named_views(file, call) {
            if matches!(reach(file, node), Some((Reach::Container(shown_by, ..), _)) if shown_by == call) {
                names.push((index, name));
            }
        }
    }
    names
}

fn named_views(file: &SourceFile, within: usize) -> Vec<(usize, &str)> {
    let syntax = &file.syntax;
    let mut named: Vec<(usize, &str)> = syntax
        .of_kind_within(NodeKind::DeclReferenceExpr, within)
        .map(|node| (node, unquoted(node_text(file, node).trim())))
        .filter(|&(_, name)| name != "self")
        .collect();
    for node in syntax.of_kind_within(NodeKind::MemberAccessExpr, within) {
        let [base] = syntax.children(node).exact().unwrap_or([node]);
        if base != node
            && syntax.kind(base) == NodeKind::DeclReferenceExpr
            && node_text(file, base).trim() == "self"
            && let Some(&member) = file.code_of(node).last()
        {
            named.push((node, unquoted(file.code_text(member))));
        }
    }
    named
}

pub(crate) fn helper_reference_names(file: &SourceFile) -> Vec<(usize, &str)> {
    #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
    if !file.text.contains("View") {
        return Vec::new();
    }
    let mut names = Vec::new();
    for (index, decl) in file.decls.iter().enumerate() {
        if decl.body.is_none()
            || !matches!(decl.kind, SourceDeclKind::Func | SourceDeclKind::Var)
            || decl.context != Context::TypeBody
            || decl.parent.is_none()
            || !view_returned(file, decl)
        {
            continue;
        }
        let kind = if decl.kind == SourceDeclKind::Func { DeclKind::Func } else { DeclKind::Var };
        let start = file.decl_start(decl);
        let Some(helper) =
            file.syntax.of_kind(NodeKind::Decl(kind)).find(|&node| file.syntax.nodes[node].start as usize == start)
        else {
            continue;
        };
        for (node, name) in named_views(file, helper) {
            if matches!(reach(file, node), Some((Reach::Decl(shown_by), _)) if shown_by == helper) {
                names.push((index, name));
            }
        }
    }
    names
}

enum Reach {
    Container(usize, &'static str, &'static str),
    Decl(usize),
}

fn lazy_container(file: &SourceFile, call: usize) -> Option<(RowsIn, Vec<&'static str>)> {
    match reach(file, call)? {
        (Reach::Decl(parent), passed) => Some((rows_helper(file, parent)?, passed)),
        (Reach::Container(_, name, root), passed) => Some((RowsIn::Container(name, root), passed)),
    }
}

fn reach(file: &SourceFile, start: usize) -> Option<(Reach, Vec<&'static str>)> {
    let syntax = &file.syntax;
    let mut node = start;
    let mut passed = Vec::new();
    loop {
        let parent = syntax.parent(node)?;
        match syntax.kind(parent) {
            NodeKind::MemberAccessExpr | NodeKind::FunctionCallExpr
                if syntax.children(parent).first() == Some(node) =>
            {
                node = parent;
            }
            NodeKind::Decl(DeclKind::Func | DeclKind::Var) => return Some((Reach::Decl(parent), passed)),
            NodeKind::FunctionCallExpr | NodeKind::Decl(_) | NodeKind::SourceFile => return None,
            NodeKind::ClosureExpr => {
                let owner = closure_owner_call(file, parent)?;
                if let Some((name, root)) = view_call_among(file, owner, &LAZY_CONTAINERS) {
                    return Some((Reach::Container(owner, name, root), passed));
                }
                let (name, root) = view_call_among(file, owner, &TRANSPARENT_CONTAINERS)?;
                if name == "Section" && matches!(closure_label(file, parent), Some("header" | "footer")) {
                    return None;
                }
                passed.push(root);
                node = owner;
            }
            _ => node = parent,
        }
    }
}

fn closure_label(file: &SourceFile, closure: usize) -> Option<&str> {
    let parent = file.syntax.parent(closure)?;
    matches!(file.syntax.kind(parent), NodeKind::TrailingClosure | NodeKind::LabeledExpr)
        .then(|| argument_label(file, parent))
        .flatten()
}

fn modified_view(file: &SourceFile, mut node: usize) -> usize {
    let syntax = &file.syntax;
    while syntax.kind(node) == NodeKind::FunctionCallExpr
        && let Some(callee) = syntax.children(node).first()
        && syntax.kind(callee) == NodeKind::MemberAccessExpr
        && let Some(base) = syntax.children(callee).first()
        && syntax.kind(base) == NodeKind::FunctionCallExpr
    {
        node = base;
    }
    node
}

#[derive(Clone, Copy)]
enum ConditionKind {
    MissingElse,
    EmptyIfBranch,
    EmptySwitchCase,
    Available,
}

#[derive(Default)]
struct Rows {
    conditions: Vec<(usize, ConditionKind, Vec<&'static str>)>,
    erased: Vec<(usize, &'static str, Vec<&'static str>)>,
}

fn block_statements(file: &SourceFile, block: usize) -> impl Iterator<Item = usize> + '_ {
    file.syntax.children(block).into_iter().filter(|&part| {
        !matches!(
            file.syntax.kind(part),
            NodeKind::ClosureSignature | NodeKind::ConditionElement | NodeKind::SwitchCaseLabel
        )
    })
}

fn branch_rows(file: &SourceFile, statement: usize, passed: &[&'static str], rows: &mut Rows) {
    let syntax = &file.syntax;
    for part in syntax.children(statement) {
        match syntax.kind(part) {
            NodeKind::CodeBlock | NodeKind::SwitchCase => {
                for inner in block_statements(file, part) {
                    row_views(file, inner, passed, rows);
                }
            }
            NodeKind::IfExpr | NodeKind::ElseClause => branch_rows(file, part, passed, rows),
            _ => {}
        }
    }
}

fn empty_view_roots(file: &SourceFile, block: usize, allow_empty_block: bool, roots: &mut Vec<&'static str>) -> bool {
    let statements: Vec<usize> = block_statements(file, block).collect();
    if statements.is_empty() {
        return allow_empty_block;
    }
    let [statement] = statements[..] else { return false };
    let view = modified_view(file, statement);
    if let Some((_, root)) = view_call(file, view, "EmptyView") {
        roots.push(root);
        return true;
    }
    if let Some((_, group_root)) = view_call(file, view, "Group")
        && let Some(content) = foreach_content(file, view)
    {
        let before = roots.len();
        roots.push(group_root);
        if empty_view_roots(file, content, true, roots) {
            return true;
        }
        roots.truncate(before);
    }
    false
}

fn collect_if_branches(file: &SourceFile, statement: usize, branches: &mut Vec<usize>) {
    let syntax = &file.syntax;
    for part in syntax.children(statement) {
        match syntax.kind(part) {
            NodeKind::CodeBlock => branches.push(part),
            NodeKind::IfExpr | NodeKind::ElseClause => collect_if_branches(file, part, branches),
            _ => {}
        }
    }
}

fn empty_if_branch_roots(file: &SourceFile, statement: usize) -> Option<Vec<&'static str>> {
    let mut branches = Vec::new();
    collect_if_branches(file, statement, &mut branches);
    if branches.len() < 2 {
        return None;
    }
    let mut roots = Vec::new();
    let mut any_empty = false;
    let mut any_non_empty = false;
    for branch in branches {
        if empty_view_roots(file, branch, true, &mut roots) {
            any_empty = true;
        } else {
            any_non_empty = true;
        }
    }
    (any_empty && any_non_empty).then_some(roots)
}

fn empty_switch_case_roots(file: &SourceFile, statement: usize) -> Option<Vec<&'static str>> {
    let syntax = &file.syntax;
    let mut roots = Vec::new();
    let mut any_empty = false;
    let mut any_non_empty = false;
    for case in syntax.children(statement).into_iter().filter(|&part| syntax.kind(part) == NodeKind::SwitchCase) {
        if empty_view_roots(file, case, false, &mut roots) {
            any_empty = true;
        } else {
            any_non_empty = true;
        }
    }
    (any_empty && any_non_empty).then_some(roots)
}

fn row_views(file: &SourceFile, statement: usize, passed: &[&'static str], rows: &mut Rows) {
    let syntax = &file.syntax;
    match syntax.kind(statement) {
        NodeKind::IfExpr => {
            if has_available_condition(file, statement) {
                rows.conditions.push((statement, ConditionKind::Available, passed.to_vec()));
            } else if !only_unavailability(file, statement) {
                if lacks_else(file, statement) {
                    rows.conditions.push((statement, ConditionKind::MissingElse, passed.to_vec()));
                } else if let Some(extra) = empty_if_branch_roots(file, statement) {
                    let mut through = passed.to_vec();
                    through.extend(extra);
                    rows.conditions.push((statement, ConditionKind::EmptyIfBranch, through));
                }
            }
            branch_rows(file, statement, passed, rows);
        }
        NodeKind::SwitchExpr => {
            if let Some(extra) = empty_switch_case_roots(file, statement) {
                let mut through = passed.to_vec();
                through.extend(extra);
                rows.conditions.push((statement, ConditionKind::EmptySwitchCase, through));
            }
            branch_rows(file, statement, passed, rows);
        }
        NodeKind::ReturnStmt => {
            if let Some(value) = syntax.children(statement).first() {
                row_views(file, value, passed, rows);
            }
        }
        NodeKind::FunctionCallExpr => {
            let view = modified_view(file, statement);
            if let Some((token, root)) = view_call(file, view, "AnyView") {
                rows.erased.push((token, root, passed.to_vec()));
            } else if let Some((_, root)) = view_call(file, view, "Group")
                && let Some(content) = foreach_content(file, view)
            {
                let mut through = passed.to_vec();
                through.push(root);
                for inner in block_statements(file, content) {
                    row_views(file, inner, &through, rows);
                }
            }
        }
        _ => {}
    }
}

fn foreach_content(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    labeled_closure(file, call, "content", &[])
        .or_else(|| syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureExpr))
}

fn lacks_else(file: &SourceFile, statement: usize) -> bool {
    let syntax = &file.syntax;
    let mut branches = syntax
        .children(statement)
        .into_iter()
        .filter(|&part| matches!(syntax.kind(part), NodeKind::CodeBlock | NodeKind::IfExpr));
    let (Some(_), otherwise) = (branches.next(), branches.next()) else { return false };
    match otherwise {
        None => true,
        Some(branch) if syntax.kind(branch) == NodeKind::IfExpr => lacks_else(file, branch),
        Some(branch) => syntax.children(branch).is_empty(),
    }
}

#[expect(clippy::disallowed_methods, reason = "`#available` and `#unavailable` are Swift's availability conditions")]
fn availability_conditions(file: &SourceFile, statement: usize) -> Option<Vec<bool>> {
    let syntax = &file.syntax;
    let conditions: Vec<bool> = syntax
        .children(statement)
        .into_iter()
        .filter(|&part| syntax.kind(part) == NodeKind::ConditionElement)
        .map(|condition| {
            let text = node_text(file, condition);
            if text.starts_with("#available") {
                Some(true)
            } else if text.starts_with("#unavailable") {
                Some(false)
            } else {
                None
            }
        })
        .collect::<Option<_>>()?;
    (!conditions.is_empty()).then_some(conditions)
}

#[expect(clippy::disallowed_methods, reason = "`#available` is Swift's availability condition")]
fn has_available_condition(file: &SourceFile, statement: usize) -> bool {
    let syntax = &file.syntax;
    syntax
        .children(statement)
        .into_iter()
        .filter(|&part| syntax.kind(part) == NodeKind::ConditionElement)
        .any(|condition| node_text(file, condition).starts_with("#available"))
}

fn only_unavailability(file: &SourceFile, statement: usize) -> bool {
    availability_conditions(file, statement).is_some_and(|conditions| !conditions.contains(&true))
}

pub(super) struct ForEachConstantViews;

impl Norm for ForEachConstantViews {
    norm_meta! {
        id: "foreach-constant-views",
        group: Idioms,
        description: "Make each `ForEach` element in a `List`, `LazyVStack`, `LazyHStack` or `Table` produce a constant number of views: do not put an `if` without `else`, a branch returning `EmptyView()`, a `#available` check, or an `AnyView`, with or without modifiers, among the views its content makes, alone or beside other views or inside a `Group`; wrap the condition in a `VStack`, `HStack` or `ZStack`",
        scan_needs: crate::module::ScanNeeds::LAZY_ROWS,
        references: &[
            "https://developer.apple.com/documentation/swiftui/foreach",
            "https://developer.apple.com/videos/play/wwdc2023/10160/",
        ],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("ForEach") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((_, foreach_root)) = view_call(file, call, "ForEach") else { continue };
            let Some(content) = foreach_content(file, call) else { continue };
            let Some((origin, passed)) = lazy_container(file, call) else { continue };
            let (place, container_unless) = match origin {
                RowsIn::Container(name, root) => (format!("`{name}`"), Query::Global(root.to_string())),
                RowsIn::Helper(owner, member) => (
                    format!("the lazy container that shows `{member}`"),
                    Query::Not(Box::new(Query::LazyRows(owner, member))),
                ),
            };
            let mut rows = Rows::default();
            for statement in block_statements(file, content) {
                row_views(file, statement, &passed, &mut rows);
            }
            let mut returns = syntax
                .of_kind_within(NodeKind::ReturnStmt, content)
                .filter(|&statement| owner(file, statement) == Some(content))
                .peekable();
            if returns.peek().is_some() {
                rows.conditions.clear();
            }
            for statement in returns {
                row_views(file, statement, &passed, &mut rows);
            }
            rows.conditions.retain(|&(statement, ..)| {
                syntax.of_kind_within(NodeKind::ReturnStmt, statement).all(|exit| owner(file, exit) != Some(content))
            });
            rows.conditions.sort_unstable_by_key(|&(statement, ..)| statement);
            rows.conditions.dedup_by_key(|&mut (statement, ..)| statement);
            for (statement, kind, through) in rows.conditions {
                let Some(&keyword) = file.code_of(statement).first() else { continue };
                let token = file.code_token(keyword);
                let message = match kind {
                    ConditionKind::Available => format!(
                        "Give each `ForEach` element in {place} a constant number of views: SwiftUI erases a `#available` branch to `AnyView` and cannot tell how many views a row makes. Wrap the condition in a `VStack`, `HStack` or `ZStack`."
                    ),
                    ConditionKind::MissingElse => format!(
                        "Give each `ForEach` element in {place} a constant number of views: this `if` has no `else`, so a row can be empty. Wrap the condition in a `VStack`, `HStack` or `ZStack`, or filter the collection first."
                    ),
                    ConditionKind::EmptyIfBranch => format!(
                        "Give each `ForEach` element in {place} a constant number of views: a branch of this `if` returns `EmptyView()`, so a row can be empty. Wrap the condition in a `VStack`, `HStack` or `ZStack`, or filter the collection first."
                    ),
                    ConditionKind::EmptySwitchCase => format!(
                        "Give each `ForEach` element in {place} a constant number of views: a case of this `switch` returns `EmptyView()`, so a row can be empty. Wrap the `switch` in a `VStack`, `HStack` or `ZStack`, or filter the collection first."
                    ),
                };
                reporter.report(token.start(), token.end(), message);
                reporter.unless(Query::Global(foreach_root.to_string()));
                reporter.unless(container_unless.clone());
                for root in &through {
                    reporter.unless(Query::Global((*root).to_string()));
                }
            }
            rows.erased.sort_unstable_by_key(|&(token, ..)| token);
            rows.erased.dedup_by_key(|&mut (token, ..)| token);
            for (token, any_root, through) in rows.erased {
                let span = &file.tokens[token];
                reporter.report(
                    span.start(),
                    span.end(),
                    format!(
                        "Return a concrete view instead of `AnyView` from this `ForEach` in {place}; SwiftUI cannot tell how many views each element makes and has to build the rows to find out."
                    ),
                );
                reporter.unless(Query::Global(foreach_root.to_string()));
                reporter.unless(container_unless.clone());
                reporter.unless(Query::Global(any_root.to_string()));
                for root in &through {
                    reporter.unless(Query::Global((*root).to_string()));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    List {\n      ForEach(items) { item in\n        VStack {\n          if item.isVisible { Text(item.name) }\n        }\n      }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    List {\n      ForEach(items) { item in\n        if item.isVisible { Text(item.name) } else { Text(\"Hidden\") }\n      }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    VStack {\n      ForEach(items) { item in\n        if item.isVisible { Text(item.name) }\n      }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    LazyVStack {\n      ForEach(items) { item in\n        Text(item.name)\n      }\n    }\n  }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    List {\n      ForEach(items) { item in\n        if item.isVisible { Text(item.name) }\n        ^^\n      }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    List {\n      ForEach(items) { item in\n        if item.isVisible { Text(item.name) } else { EmptyView() }\n        ^^\n      }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    LazyVStack {\n      ForEach(items) { item in\n        AnyView(Text(item.name))\n        ^^^^^^^\n      }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    List {\n      ForEach(items) { item in\n        Text(item.name)\n        if item.isNew { Text(\"New\") }\n        ^^\n      }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    List {\n      ForEach(items) { item in\n        AnyView(Text(item.name)).padding()\n        ^^^^^^^\n      }\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn view_conformance(file: &SourceFile, declaration: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let clause =
        syntax.children(declaration).into_iter().find(|&part| syntax.kind(part) == NodeKind::InheritanceClause)?;
    let view = |ty| {
        let (_, root) = swiftui_name(file, ty, "View")?;
        (!generic_shadows(file, declaration, root)).then_some(root)
    };
    syntax.children(clause).into_iter().find_map(|entry| {
        let [ty] = syntax.children(entry).exact()?;
        if syntax.kind(ty) == NodeKind::CompositionType {
            syntax.children(ty).into_iter().find_map(view)
        } else {
            view(ty)
        }
    })
}

fn decl_at_node(file: &SourceFile, node: usize) -> Option<usize> {
    let span = file.syntax.nodes[node];
    let first = file.decls.partition_point(|decl| file.tokens[decl.keyword].start() < span.start as usize);
    file.decls.get(first).is_some_and(|decl| file.tokens[decl.keyword].start() < span.end as usize).then_some(first)
}

fn decl_kind_matches(source: SourceDeclKind, syntax: DeclKind) -> bool {
    matches!(
        (source, syntax),
        (SourceDeclKind::Class, DeclKind::Class)
            | (SourceDeclKind::Struct, DeclKind::Struct)
            | (SourceDeclKind::Enum, DeclKind::Enum)
            | (SourceDeclKind::Actor, DeclKind::Actor)
            | (SourceDeclKind::Extension, DeclKind::Extension)
            | (SourceDeclKind::Func, DeclKind::Func)
            | (SourceDeclKind::Init, DeclKind::Init)
            | (SourceDeclKind::Deinit, DeclKind::Deinit)
            | (SourceDeclKind::Subscript, DeclKind::Subscript)
            | (SourceDeclKind::Var, DeclKind::Var)
            | (SourceDeclKind::Let, DeclKind::Let)
    )
}

#[derive(Clone, Copy)]
enum MemberBase<'a> {
    Off,
    Main(Option<&'static str>),
    MainWhenActor(&'a str),
    Helper { owner: &'a str, member: usize, method: &'a str, elsewhere: Option<&'a str> },
}

struct DeclIndex<'a> {
    decl_to_node: Vec<Option<usize>>,
    type_decls_by_name: HashMap<&'a str, Vec<usize>>,
    reactive_decl_names: HashSet<&'a str>,
    owner_view_roots: Vec<Option<Option<&'static str>>>,
    member_bases: Vec<Option<MemberBase<'a>>>,
}

impl<'a> DeclIndex<'a> {
    fn new(file: &'a SourceFile) -> Self {
        let count = file.decls.len();
        let mut decl_to_node: Vec<Option<usize>> = vec![None; count];
        let syntax = &file.syntax;
        for kind in [
            DeclKind::Class,
            DeclKind::Struct,
            DeclKind::Enum,
            DeclKind::Actor,
            DeclKind::Extension,
            DeclKind::Func,
            DeclKind::Init,
            DeclKind::Deinit,
            DeclKind::Subscript,
            DeclKind::Var,
            DeclKind::Let,
        ] {
            for node in syntax.of_kind(NodeKind::Decl(kind)) {
                let Some(first) = decl_at_node(file, node) else { continue };
                let keyword = file.decls[first].keyword;
                let span = syntax.nodes[node];
                let width = span.end - span.start;
                let mut idx = first;
                while let Some(decl) = file.decls.get(idx) {
                    if decl.keyword != keyword {
                        break;
                    }
                    if decl_kind_matches(decl.kind, kind) {
                        let replace = decl_to_node[idx].is_none_or(|existing| {
                            let existing_span = syntax.nodes[existing];
                            width < existing_span.end - existing_span.start
                        });
                        if replace {
                            decl_to_node[idx] = Some(node);
                        }
                    }
                    idx += 1;
                }
            }
        }
        let mut type_decls_by_name: HashMap<&'a str, Vec<usize>> = HashMap::new();
        let mut reactive_decl_names: HashSet<&'a str> = HashSet::new();
        for (index, decl) in file.decls.iter().enumerate() {
            if let Some(name) = decl.name.as_deref() {
                if matches!(
                    decl.kind,
                    SourceDeclKind::Class | SourceDeclKind::Struct | SourceDeclKind::Enum | SourceDeclKind::Actor
                ) {
                    type_decls_by_name.entry(name).or_default().push(index);
                }
                if decl.type_annotation.as_deref().is_some_and(reactive_type) {
                    reactive_decl_names.insert(name);
                }
            }
        }
        Self {
            decl_to_node,
            type_decls_by_name,
            reactive_decl_names,
            owner_view_roots: vec![None; count],
            member_bases: vec![None; count],
        }
    }

    fn syntax_node(&self, declaration: usize) -> Option<usize> {
        self.decl_to_node.get(declaration).copied().flatten()
    }

    fn owner_view_root(&mut self, file: &SourceFile, owner: usize) -> Option<&'static str> {
        if let Some(cached) = self.owner_view_roots[owner] {
            return cached;
        }
        let found = if let Some(node) = self.syntax_node(owner)
            && let Some(root) = view_conformance(file, node)
        {
            Some(root)
        } else if file.decls[owner].kind == SourceDeclKind::Extension
            && let Some(name) = file.decls[owner].name.as_deref()
            && let Some(candidates) = self.type_decls_by_name.get(name)
        {
            candidates
                .iter()
                .copied()
                .find_map(|index| self.syntax_node(index).and_then(|node| view_conformance(file, node)))
        } else {
            None
        };
        self.owner_view_roots[owner] = Some(found);
        found
    }

    fn main_actor_isolated(&self, file: &SourceFile, member: usize) -> bool {
        let mut current = Some(member);
        while let Some(index) = current {
            let decl = &file.decls[index];
            if decl.kind == SourceDeclKind::Actor
                || decl.has_modifier("nonisolated")
                || decl.has_attribute("@concurrent")
            {
                return false;
            }
            if decl.has_attribute("@MainActor") {
                return true;
            }
            if decl.kind == SourceDeclKind::Extension
                && let Some(name) = decl.name.as_deref()
                && let Some(candidates) = self.type_decls_by_name.get(name)
                && candidates.iter().any(|&index| {
                    let extended = &file.decls[index];
                    extended.kind != SourceDeclKind::Actor
                        && extended.has_attribute("@MainActor")
                        && !extended.has_modifier("nonisolated")
                })
            {
                return true;
            }
            if matches!(decl.kind, SourceDeclKind::Class | SourceDeclKind::Struct | SourceDeclKind::Enum) {
                return false;
            }
            current = decl.parent;
        }
        false
    }

    fn extended_type_declared_elsewhere(&self, file: &'a SourceFile, member: usize) -> Option<&'a str> {
        let mut current = Some(member);
        while let Some(index) = current {
            let decl = &file.decls[index];
            if decl.kind == SourceDeclKind::Actor
                || decl.has_modifier("nonisolated")
                || decl.has_attribute("@concurrent")
            {
                return None;
            }
            if decl.kind == SourceDeclKind::Extension {
                let declared_here =
                    decl.name.as_deref().and_then(|name| self.type_decls_by_name.get(name)).is_some_and(|candidates| {
                        candidates.iter().any(|&index| file.decls[index].kind != SourceDeclKind::Actor)
                    });
                return if declared_here { None } else { decl.name.as_deref() };
            }
            if matches!(decl.kind, SourceDeclKind::Class | SourceDeclKind::Struct | SourceDeclKind::Enum) {
                return None;
            }
            current = decl.parent;
        }
        None
    }

    fn parameter_labels<'b>(&self, file: &'b SourceFile, member: usize) -> Vec<&'b str> {
        self.syntax_node(member)
            .filter(|&node| file.syntax.kind(node) == NodeKind::Decl(DeclKind::Func))
            .map_or_else(Vec::new, |function| parameter_labels_of_function(file, function))
    }

    fn main_thread_lifecycle(&self, file: &SourceFile, member: usize) -> bool {
        let decl = &file.decls[member];
        if decl.kind != SourceDeclKind::Func || decl.context != Context::TypeBody {
            return false;
        }
        match decl.name.as_deref() {
            Some("viewDidLoad" | "viewWillAppear") => decl.has_modifier("override"),
            Some("tableView") => self.parameter_labels(file, member) == ["_", "cellForRowAt"],
            Some("collectionView") => self.parameter_labels(file, member) == ["_", "cellForItemAt"],
            _ => false,
        }
    }

    fn member_base(&mut self, file: &'a SourceFile, member: usize) -> MemberBase<'a> {
        if let Some(cached) = self.member_bases[member] {
            return cached;
        }
        let decl = &file.decls[member];
        let base = if decl.kind == SourceDeclKind::Deinit {
            MemberBase::Off
        } else if self.main_actor_isolated(file, member) || self.main_thread_lifecycle(file, member) {
            MemberBase::Main(None)
        } else {
            let elsewhere = self.extended_type_declared_elsewhere(file, member);
            match decl.parent {
                None => MemberBase::Off,
                Some(owner) => {
                    let in_view_body = decl.kind == SourceDeclKind::Var
                        && decl.name.as_deref() == Some("body")
                        && decl.computed
                        && !decl.is_static();
                    let initial_value = decl.is_stored_instance_property() && !decl.has_modifier("nonisolated");
                    if decl.context == Context::TypeBody
                        && (in_view_body || decl.kind == SourceDeclKind::Init || initial_value)
                    {
                        match self.owner_view_root(file, owner) {
                            Some(root) => MemberBase::Main(Some(root)),
                            None => elsewhere.map_or(MemberBase::Off, MemberBase::MainWhenActor),
                        }
                    } else {
                        match (decl.name.as_deref(), file.decls[owner].name.as_deref()) {
                            (Some(method), Some(owner))
                                if decl.kind == SourceDeclKind::Func
                                    && decl.context == Context::TypeBody
                                    && !decl.has_modifier("nonisolated")
                                    && !decl.has_attribute("@concurrent") =>
                            {
                                MemberBase::Helper { owner, member, method, elsewhere }
                            }
                            _ => elsewhere.map_or(MemberBase::Off, MemberBase::MainWhenActor),
                        }
                    }
                }
            }
        };
        self.member_bases[member] = Some(base);
        base
    }
}

fn in_closure(file: &SourceFile, node: usize) -> bool {
    file.syntax.ancestors(node).any(|ancestor| file.syntax.kind(ancestor) == NodeKind::ClosureExpr)
}

fn function_calls_within<'a>(
    syntax: &'a crate::syntax::Syntax,
    calls: &'a [usize],
    start: usize,
    end: usize,
) -> impl Iterator<Item = usize> + 'a {
    let first = calls.partition_point(|&call| (syntax.nodes[call].start as usize) < start);
    calls[first..].iter().copied().take_while(move |&call| (syntax.nodes[call].start as usize) < end)
}

pub(super) struct PreferPreviewMacro;

impl Norm for PreferPreviewMacro {
    norm_meta! {
        id: "prefer-preview-macro",
        group: Idioms,
        description: "Prefer SwiftUI's `#Preview` macro to a `PreviewProvider` declaration when the Swift language mode is known. Regula tracks major language modes, so Swift 5 minor versions aren't distinguishable",
        references: &[
            "https://developer.apple.com/documentation/swiftui/preview(_:body:)",
            "https://developer.apple.com/documentation/swiftui/previews-deprecated",
            "https://developer.apple.com/documentation/xcode-release-notes/xcode-15-release-notes",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        // Swift5 and Swift6 are the only known modes that can be used by this
        // norm. SourceFile doesn't retain a Swift 5 minor version, so a 5.9
        // minimum can't be checked more precisely here.
        if !matches!(file.read_in(), LanguageMode::Swift5 | LanguageMode::Swift5BareSlashRegex | LanguageMode::Swift6) {
            return Ok(());
        }
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("PreviewProvider") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for declaration in syntax.of_kinds(&[
            NodeKind::Decl(DeclKind::Class),
            NodeKind::Decl(DeclKind::Struct),
            NodeKind::Decl(DeclKind::Enum),
            NodeKind::Decl(DeclKind::Actor),
        ]) {
            let Some(clause) =
                syntax.children(declaration).into_iter().find(|&part| syntax.kind(part) == NodeKind::InheritanceClause)
            else {
                continue;
            };
            for inherited in syntax.children(clause) {
                let Some([ty]) = syntax.children(inherited).exact() else { continue };
                let Some((token, root)) = framework_type_name(file, ty, "PreviewProvider", "SwiftUI") else {
                    continue;
                };
                if generic_shadows(file, declaration, root) {
                    continue;
                }
                let span = &file.tokens[token];
                reporter.report(
                    span.start(),
                    span.end(),
                    "Replace this `PreviewProvider` with SwiftUI's `#Preview` macro.",
                );
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            path: Some("Package.swift".to_string()),
            valid: strings(&[
                "// swift-tools-version: 5.9\nimport SwiftUI\n\n#Preview {\n  Text(\"Hello\")\n}",
                "// swift-tools-version: 5.9\nstruct PreviewProvider {}\nstruct LocalPreview: PreviewProvider {}",
            ]),
            invalid: strings(&[
                "// swift-tools-version: 5.9\nimport SwiftUI\n\nstruct Legacy_Previews: PreviewProvider {\n                        ^^^^^^^^^^^^^^^\n  static var previews: some View { Text(\"Hello\") }\n}",
                "// swift-tools-version: 5.9\nstruct Legacy_Previews: SwiftUI.PreviewProvider {\n                                ^^^^^^^^^^^^^^^\n  static var previews: some View { Text(\"Hello\") }\n}",
            ]),
            ..Examples::default()
        }
    }
}

use super::formatter_in_computed::FOUNDATION_FORMATTERS;

pub(super) struct ExpensiveInitInBody;

impl Norm for ExpensiveInitInBody {
    norm_meta! {
        id: "expensive-init-in-body",
        group: Lint,
        description: "Reuse a `DateFormatter`, `NumberFormatter`, `ISO8601DateFormatter`, `MeasurementFormatter`, `DateComponentsFormatter`, `DateIntervalFormatter`, `ByteCountFormatter`, `RelativeDateTimeFormatter`, `ListFormatter` or `PersonNameComponentsFormatter` instead of creating one directly in a SwiftUI `View.body`; nested closures are ignored because they may run later",
        references: &[
            "https://developer.apple.com/documentation/xcode/understanding-and-improving-swiftui-performance",
            "https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/DataFormatting/Articles/dfDateFormatting10_4.html",
            "https://developer.apple.com/videos/play/wwdc2025/306/",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("Formatter") || !file.text.contains("View") || !file.text.contains("body") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut index = DeclIndex::new(file);
        let mut calls: Option<Vec<usize>> = None;
        for property in &file.decls {
            if property.kind != SourceDeclKind::Var
                || property.name.as_deref() != Some("body")
                || !property.computed
                || property.is_static()
            {
                continue;
            }
            let Some(owner) = property.parent else { continue };
            let Some(view_root) = index.owner_view_root(file, owner) else { continue };
            let Some((open, close)) = property.body else { continue };
            let calls = calls.get_or_insert_with(|| {
                let mut collected: Vec<_> = syntax.of_kind(NodeKind::FunctionCallExpr).collect();
                collected.sort_unstable_by_key(|&call| syntax.nodes[call].start);
                collected
            });
            let start = file.tokens[open].end();
            let end = file.tokens[close].start();
            for call in function_calls_within(syntax, calls, start, end) {
                let node = &syntax.nodes[call];
                if (node.end as usize) > end || in_closure(file, call) {
                    continue;
                }
                if syntax.ancestors(call).any(|ancestor| syntax.kind(ancestor) == NodeKind::Decl(DeclKind::Func)) {
                    continue;
                }
                let Some((callee, arguments)) = constructor(file, call) else { continue };
                if !syntax.children(arguments).is_empty() {
                    continue;
                }
                let (token, qualified_foundation) = match *file.code_of(callee) {
                    [token] => (token, false),
                    [module, dot, token]
                        if unquoted(file.code_text(module)) == "Foundation" && file.code_text(dot) == "." =>
                    {
                        (token, true)
                    }
                    _ => continue,
                };
                let candidate = unquoted(file.code_text(token));
                let Some(&name) = FOUNDATION_FORMATTERS.iter().find(|&&formatter| formatter == candidate) else {
                    continue;
                };
                let root = if qualified_foundation { "Foundation" } else { name };
                if file.bindings().hides(root, syntax.nodes[callee].start as usize) {
                    continue;
                }
                let token = token as usize;
                if root == name && generic_shadows(file, call, name) {
                    continue;
                }
                let span = &file.tokens[token];
                reporter.report(
                    span.start(),
                    span.end(),
                    format!(
                        "Reuse a `{name}` from a stored property or helper instead of creating one while evaluating `View.body`."
                    ),
                );
                reporter.unless(Query::Global(view_root.to_string()));
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  static let formatter = DateFormatter()\n  var body: some View { Text(Self.formatter.string(from: Date())) }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Button(\"Format\") { _ = DateFormatter() }\n  }\n}",
                "import Foundation\n\nlet formatter = DateFormatter()\n\nfunc format(_ date: Date) -> String {\n  formatter.string(from: date)\n}",
                "import SwiftUI\n\nstruct Row: View {\n  static let formatter = NumberFormatter()\n  var body: some View { Text(Self.formatter.string(from: 1) ?? \"\") }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Button(\"Format\") { _ = MeasurementFormatter() }\n  }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(DateFormatter().string(from: Date()))\n         ^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(Foundation.DateFormatter().string(from: Date()))\n                    ^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(NumberFormatter().string(from: 1) ?? \"\")\n         ^^^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(MeasurementFormatter().string(from: Measurement(value: 1, unit: UnitLength.meters)))\n         ^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(ISO8601DateFormatter().string(from: Date()))\n         ^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(ByteCountFormatter().string(fromByteCount: 1024))\n         ^^^^^^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(ListFormatter().string(from: [\"a\", \"b\"]) ?? \"\")\n         ^^^^^^^^^^^^^\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

const READ_FROM_URL: &str = "contentsOf";
const READ_FROM_PATH: &str = "contentsOfFile";
const SYNCHRONOUS_READS: [(&str, &str, &[&str]); 12] = [
    ("Data", "Foundation.Data", &[READ_FROM_URL]),
    ("NSData", "Foundation.NSData", &[READ_FROM_URL, READ_FROM_PATH]),
    ("NSMutableData", "Foundation.NSMutableData", &[READ_FROM_URL, READ_FROM_PATH]),
    ("String", "Swift.String", &[READ_FROM_URL, READ_FROM_PATH]),
    ("NSString", "Foundation.NSString", &[READ_FROM_URL, READ_FROM_PATH]),
    ("NSMutableString", "Foundation.NSMutableString", &[READ_FROM_URL, READ_FROM_PATH]),
    ("NSArray", "Foundation.NSArray", &[READ_FROM_URL, READ_FROM_PATH]),
    ("NSMutableArray", "Foundation.NSMutableArray", &[READ_FROM_URL, READ_FROM_PATH]),
    ("NSDictionary", "Foundation.NSDictionary", &[READ_FROM_URL, READ_FROM_PATH]),
    ("NSMutableDictionary", "Foundation.NSMutableDictionary", &[READ_FROM_URL, READ_FROM_PATH]),
    ("UIImage", "UIKit.UIImage", &[READ_FROM_PATH]),
    ("NSImage", "AppKit.NSImage", &[READ_FROM_URL, READ_FROM_PATH]),
];
const MAIN_CALLBACKS: [&str; 8] =
    ["onAppear", "onChange", "onChanged", "onEnded", "onDisappear", "onTapGesture", "onLongPressGesture", "onSubmit"];
const MAIN_QUEUE_DISPATCHES: [&str; 4] = ["async", "sync", "asyncAfter", "asyncAndWait"];
const SYNCHRONOUS_ITERATORS: [&str; 22] = [
    "map",
    "compactMap",
    "flatMap",
    "filter",
    "forEach",
    "reduce",
    "contains",
    "allSatisfy",
    "first",
    "sorted",
    "sort",
    "min",
    "max",
    "firstIndex",
    "lastIndex",
    "last",
    "removeAll",
    "mapValues",
    "compactMapValues",
    "drop",
    "prefix",
    "withLock",
];

fn annotated_initializer_type(file: &SourceFile, call: usize) -> Option<String> {
    let syntax = &file.syntax;
    let mut node = call;
    loop {
        let parent = syntax.parent(node)?;
        match syntax.kind(parent) {
            NodeKind::TryExpr | NodeKind::AwaitExpr | NodeKind::TupleExpr => node = parent,
            NodeKind::InitializerClause => break,
            _ => return None,
        }
    }
    let binding = syntax.parent(syntax.parent(node)?)?;
    if syntax.kind(binding) != NodeKind::PatternBinding {
        return None;
    }
    let annotation =
        syntax.children(binding).into_iter().find(|&part| syntax.kind(part) == NodeKind::TypeAnnotation)?;
    let written: String = node_text(file, annotation).chars().filter(|c| !c.is_whitespace() && *c != ':').collect();
    Some(written.trim_end_matches(['?', '!']).to_string())
}

struct SynchronousRead {
    name: String,
    label: &'static str,
    root: Option<&'static str>,
    aliased_types: Vec<&'static str>,
}

fn read_label(file: &SourceFile, call: usize) -> Option<&'static str> {
    let first = file.syntax.children(call_arguments(file, call)?).first()?;
    let (label, _) = node_text(file, first).split_once(':')?;
    match label.trim() {
        READ_FROM_URL => Some(READ_FROM_URL),
        READ_FROM_PATH => Some(READ_FROM_PATH),
        _ => None,
    }
}

fn synchronous_read(file: &SourceFile, call: usize) -> Option<SynchronousRead> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    if !matches!(syntax.kind(callee), NodeKind::DeclReferenceExpr | NodeKind::MemberAccessExpr) {
        return None;
    }
    let label = read_label(file, call)?;
    let text: String = node_text(file, callee).chars().filter(|c| !c.is_whitespace()).collect();
    let path = match text.rsplit_once('.') {
        Some((head, "init")) => head.to_string(),
        _ => text,
    };
    let written = if path.is_empty() { annotated_initializer_type(file, call)? } else { path };
    let known = SYNCHRONOUS_READS.into_iter().find_map(|(name, qualified, labels)| {
        if !labels.contains(&label) {
            None
        } else if written == name {
            Some((name, name))
        } else if written == qualified {
            qualified.split_once('.').map(|(module, _)| (name, module))
        } else {
            None
        }
    });
    if let Some((name, root)) = known {
        return Some(SynchronousRead { name: name.to_string(), label, root: Some(root), aliased_types: Vec::new() });
    }
    let aliased_types: Vec<&'static str> = SYNCHRONOUS_READS
        .into_iter()
        .filter(|(_, _, labels)| labels.contains(&label))
        .flat_map(|(name, qualified, _)| [name, qualified])
        .collect();
    let plain = !written.is_empty() && written.chars().all(|c| c.is_alphanumeric() || c == '_');
    (plain && syntax.kind(callee) == NodeKind::DeclReferenceExpr).then_some(SynchronousRead {
        name: written,
        label,
        root: None,
        aliased_types,
    })
}

fn alias_of_read_type(read: &SynchronousRead) -> Query {
    let aliases = read.aliased_types.iter().map(|&target| Query::AliasOf(read.name.clone(), target.to_string()));
    let any = aliases
        .reduce(|earlier, query| Query::Either(Box::new(earlier), Box::new(query)))
        .unwrap_or(Query::AliasOf(read.name.clone(), "Data".to_string()));
    Query::Not(Box::new(any))
}

fn written_url_type(written: &str) -> bool {
    let written: String = written.chars().filter(|c| !c.is_whitespace() && *c != '?' && *c != '!').collect();
    matches!(written.as_str(), "URL" | "Foundation.URL")
}

fn written_url_argument(file: &SourceFile, argument: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(argument) {
        NodeKind::ForceUnwrapExpr | NodeKind::TryExpr | NodeKind::AwaitExpr | NodeKind::TupleExpr => {
            syntax.children(argument).exact().is_some_and(|[inner]| written_url_argument(file, inner))
        }
        NodeKind::FunctionCallExpr => syntax.children(argument).first().is_some_and(|callee| {
            let named: String = node_text(file, callee).chars().filter(|c| !c.is_whitespace()).collect();
            matches!(named.as_str(), "URL" | "Foundation.URL")
        }),
        NodeKind::DeclReferenceExpr => {
            let name = unquoted(node_text(file, argument).trim());
            let at = syntax.nodes[argument].start as usize;
            if let Some(parameter) = file.bindings().parameter_of(name, at) {
                return node_text(file, parameter)
                    .split_once(':')
                    .is_some_and(|(_, written)| written_url_type(written));
            }
            file.decls.iter().any(|decl| {
                decl.name.as_deref() == Some(name) && decl.type_annotation.as_deref().is_some_and(written_url_type)
            })
        }
        _ => false,
    }
}

fn constant_text(file: &SourceFile, at: usize, written: &str) -> Option<String> {
    let declared = match written.split_once('.') {
        Some((qualifier, name)) => member_decl(file, at, Some(qualifier), name, false)?,
        None => file.bindings().declared_by(written, at)?,
    };
    let decl = &file.decls[declared];
    if decl.kind != SourceDeclKind::Let {
        return None;
    }
    let name = decl.name.as_deref()?;
    let value = file
        .bound_of(decl)
        .iter()
        .find_map(|bound| if unquoted(file.token_text(bound.token)) == name { bound.value } else { None })?;
    if file.syntax.kind(value) != NodeKind::StringLiteralExpr {
        return None;
    }
    let text = node_text(file, value).trim_matches(['#', '"']);
    text.match_indices("\\(").next().is_none().then(|| text.to_string())
}

fn leading_interpolation(text: &str) -> Option<(&str, &str)> {
    if text.get(..2) != Some("\\(") {
        return None;
    }
    let close = text.find(')')?;
    Some((text.get(2..close)?.trim(), text.get(close + 1..)?))
}

fn http_literal(file: &SourceFile, node: usize) -> bool {
    let written = node_text(file, node).trim_start_matches(['#', '"']);
    let resolved;
    let text = match leading_interpolation(written) {
        Some((name, rest)) => {
            let Some(head) = constant_text(file, file.syntax.nodes[node].start as usize, name) else { return false };
            resolved = format!("{head}{rest}");
            resolved.as_str()
        }
        None => written,
    };
    text.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
        || text.get(..8).is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

fn url_source(
    file: &SourceFile,
    expression: usize,
    through_names: bool,
    source: fn(&SourceFile, usize) -> Option<&'static str>,
) -> Option<&'static str> {
    let syntax = &file.syntax;
    match syntax.kind(expression) {
        NodeKind::ForceUnwrapExpr
        | NodeKind::TryExpr
        | NodeKind::AwaitExpr
        | NodeKind::TupleExpr
        | NodeKind::LabeledExpr => {
            syntax.children(expression).exact().and_then(|[inner]| url_source(file, inner, through_names, source))
        }
        NodeKind::FunctionCallExpr => source(file, expression)
            .or_else(|| if through_names { url_function_result(file, expression, source) } else { None }),
        NodeKind::DeclReferenceExpr if through_names => {
            let name = unquoted(node_text(file, expression).trim());
            let declared = file.bindings().declared_by(name, syntax.nodes[expression].start as usize)?;
            url_property(file, declared, source)
        }
        NodeKind::MemberAccessExpr if through_names => {
            let [base, dot, name] = file.code_of(expression) else { return None };
            if file.code_text(*dot) != "." {
                return None;
            }
            let at = syntax.nodes[expression].start as usize;
            let declared = member_decl(file, at, Some(file.code_text(*base)), unquoted(file.code_text(*name)), false)?;
            url_property(file, declared, source)
        }
        _ => None,
    }
}

fn url_property(
    file: &SourceFile,
    declared: usize,
    source: fn(&SourceFile, usize) -> Option<&'static str>,
) -> Option<&'static str> {
    url_property_with_node(file, declared, None, source)
}

fn url_property_with_node(
    file: &SourceFile,
    declared: usize,
    node: Option<usize>,
    source: fn(&SourceFile, usize) -> Option<&'static str>,
) -> Option<&'static str> {
    let decl = &file.decls[declared];
    let name = decl.name.as_deref()?;
    let constant = decl.kind == SourceDeclKind::Let
        || decl.kind == SourceDeclKind::Var
            && decl.context == Context::CodeBody
            && !super::nodes::reassigned(file, declared, name);
    if constant {
        return file.bound_of(decl).iter().find_map(|bound| {
            if unquoted(file.token_text(bound.token)) != name {
                return None;
            }
            bound.value.and_then(|value| url_source(file, value, false, source))
        });
    }
    if decl.kind == SourceDeclKind::Var && decl.computed {
        let result = result_expression(file, node.or_else(|| declaration_node(file, declared))?)?;
        return url_source(file, result, false, source);
    }
    None
}

fn url_function_result(
    file: &SourceFile,
    call: usize,
    source: fn(&SourceFile, usize) -> Option<&'static str>,
) -> Option<&'static str> {
    let syntax = &file.syntax;
    if call_arguments(file, call).is_some_and(|arguments| !syntax.children(arguments).is_empty())
        || syntax
            .children(call)
            .into_iter()
            .skip(1)
            .any(|part| matches!(syntax.kind(part), NodeKind::TrailingClosure | NodeKind::ClosureExpr))
    {
        return None;
    }
    let callee = syntax.children(call).first()?;
    let at = syntax.nodes[call].start as usize;
    let declared = match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => member_decl(file, at, None, unquoted(node_text(file, callee).trim()), true)?,
        NodeKind::MemberAccessExpr => {
            let [base, dot, name] = file.code_of(callee) else { return None };
            if file.code_text(*dot) != "." {
                return None;
            }
            member_decl(file, at, Some(file.code_text(*base)), unquoted(file.code_text(*name)), true)?
        }
        _ => return None,
    };
    if !parameter_labels(file, declared).is_empty() {
        return None;
    }
    let result = result_expression(file, declaration_node(file, declared)?)?;
    url_source(file, result, false, source)
}

pub(crate) fn http_url_members(file: &SourceFile, mut found: impl FnMut(&str, &str)) {
    #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
    if !file.text.contains("URL") {
        return;
    }
    let index = DeclIndex::new(file);
    for (decl_index, decl) in file.decls.iter().enumerate() {
        let owner = match decl.context {
            Context::TypeBody => decl.parent.and_then(|parent| file.decls[parent].name.as_deref()),
            Context::File => Some(""),
            Context::CodeBody => None,
        };
        let (Some(owner), Some(name)) = (owner, decl.name.as_deref()) else { continue };
        let owner = owner.split('<').next().unwrap_or(owner).rsplit('.').next().unwrap_or(owner).trim();
        if decl.kind == SourceDeclKind::Func {
            let yields_http = index.parameter_labels(file, decl_index).is_empty()
                && index
                    .syntax_node(decl_index)
                    .and_then(|node| result_expression(file, node))
                    .is_some_and(|result| url_source(file, result, false, http_url_call).is_some());
            if yields_http {
                found(owner, &format!("{name}()"));
            }
        } else if decl.kind.is_property()
            && url_property_with_node(file, decl_index, index.syntax_node(decl_index), http_url_call).is_some()
        {
            found(owner, name);
        }
    }
}

fn http_member_query(
    file: &SourceFile,
    at: usize,
    qualifier: Option<&str>,
    name: &str,
    function: bool,
) -> Option<Query> {
    if member_decl(file, at, qualifier, name, function).is_some() {
        return None;
    }
    let member = if function { format!("{name}()") } else { name.to_string() };
    let owners: Vec<String> = match qualifier {
        None | Some("self" | "Self") => enclosing_type(file, at)
            .and_then(|owner| file.decls[owner].name.clone())
            .into_iter()
            .chain([String::new()].into_iter().filter(|_| qualifier.is_none()))
            .collect(),
        Some(written) => vec![written.to_string()],
    };
    owners
        .into_iter()
        .map(|owner| Query::HttpMember(owner, member.clone()))
        .reduce(|first, second| Query::Either(Box::new(first), Box::new(second)))
}

fn http_url_elsewhere(file: &SourceFile, expression: usize) -> Option<Query> {
    let syntax = &file.syntax;
    let at = syntax.nodes[expression].start as usize;
    match syntax.kind(expression) {
        NodeKind::ForceUnwrapExpr
        | NodeKind::TryExpr
        | NodeKind::AwaitExpr
        | NodeKind::TupleExpr
        | NodeKind::LabeledExpr => {
            syntax.children(expression).exact().and_then(|[inner]| http_url_elsewhere(file, inner))
        }
        NodeKind::DeclReferenceExpr => {
            let name = unquoted(node_text(file, expression).trim());
            if file.bindings().declared_by(name, at).is_some() {
                return None;
            }
            http_member_query(file, at, None, name, false)
        }
        NodeKind::MemberAccessExpr => {
            let [base, dot, name] = file.code_of(expression) else { return None };
            if file.code_text(*dot) != "." {
                return None;
            }
            http_member_query(file, at, Some(file.code_text(*base)), unquoted(file.code_text(*name)), false)
        }
        NodeKind::FunctionCallExpr => {
            if call_arguments(file, expression).is_some_and(|arguments| !syntax.children(arguments).is_empty())
                || syntax
                    .children(expression)
                    .into_iter()
                    .skip(1)
                    .any(|part| matches!(syntax.kind(part), NodeKind::TrailingClosure | NodeKind::ClosureExpr))
            {
                return None;
            }
            let callee = syntax.children(expression).first()?;
            match syntax.kind(callee) {
                NodeKind::DeclReferenceExpr => {
                    let name = unquoted(node_text(file, callee).trim());
                    if file.bindings().declared_by(name, at).is_some() {
                        return None;
                    }
                    http_member_query(file, at, None, name, true)
                }
                NodeKind::MemberAccessExpr => {
                    let [base, dot, name] = file.code_of(callee) else { return None };
                    if file.code_text(*dot) != "." {
                        return None;
                    }
                    http_member_query(file, at, Some(file.code_text(*base)), unquoted(file.code_text(*name)), true)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn member_decl(file: &SourceFile, at: usize, qualifier: Option<&str>, name: &str, function: bool) -> Option<usize> {
    let type_name = match qualifier {
        None | Some("self" | "Self") => enclosing_type(file, at).and_then(|owner| file.decls[owner].name.as_deref()),
        Some(written) => Some(written),
    };
    file.decls.iter().position(|decl| {
        let kind_fits = if function { decl.kind == SourceDeclKind::Func } else { decl.kind.is_property() };
        decl.name.as_deref() == Some(name)
            && kind_fits
            && match decl.context {
                Context::TypeBody => type_name.is_some_and(|written| {
                    decl.parent.is_some_and(|parent| file.decls[parent].name.as_deref() == Some(written))
                }),
                Context::File => qualifier.is_none() && function,
                Context::CodeBody => false,
            }
    })
}

fn declaration_node(file: &SourceFile, declared: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let keyword = file.tokens[file.decls[declared].keyword].start();
    [DeclKind::Func, DeclKind::Var, DeclKind::Let]
        .into_iter()
        .flat_map(|kind| syntax.of_kind(NodeKind::Decl(kind)))
        .filter(|&node| {
            let span = syntax.nodes[node];
            span.start as usize <= keyword && keyword < span.end as usize
        })
        .min_by_key(|&node| syntax.nodes[node].end - syntax.nodes[node].start)
}

fn result_expression(file: &SourceFile, declaration: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let body = [NodeKind::CodeBlock, NodeKind::AccessorBlock]
        .into_iter()
        .filter_map(|kind| syntax.of_kind_within(kind, declaration).next())
        .min_by_key(|&block| syntax.nodes[block].start)?;
    let [statement] = syntax.children(body).exact()?;
    if syntax.kind(statement) == NodeKind::ReturnStmt {
        return syntax.children(statement).exact().map(|[inner]| inner);
    }
    Some(statement)
}

fn first_argument_label(file: &SourceFile, call: usize) -> Option<&str> {
    let first = file.syntax.children(call_arguments(file, call)?).first()?;
    argument_label(file, first)
}

fn url_constructor(file: &SourceFile, call: usize, label: &str) -> Option<&'static str> {
    let callee = file.syntax.children(call).first()?;
    let named: String = node_text(file, callee).chars().filter(|c| !c.is_whitespace()).collect();
    let root = match named.as_str() {
        "URL" => "URL",
        "Foundation.URL" => "Foundation",
        _ => return None,
    };
    (!file.bindings().hides(root, file.syntax.nodes[callee].start as usize)
        && first_argument_label(file, call) == Some(label))
    .then_some(root)
}

fn http_url_call(file: &SourceFile, call: usize) -> Option<&'static str> {
    let root = url_constructor(file, call, "string")?;
    call_arguments(file, call)
        .and_then(|arguments| file.syntax.children(arguments).first())
        .and_then(|argument| argument_value(file, argument))
        .is_some_and(|value| file.syntax.kind(value) == NodeKind::StringLiteralExpr && http_literal(file, value))
        .then_some(root)
}

fn bundle_path_call(file: &SourceFile, call: usize) -> Option<&'static str> {
    (file.syntax.children(call).first().and_then(|callee| super::nodes::accessed_member(file, callee)) == Some("path")
        && first_argument_label(file, call) == Some("forResource"))
    .then_some("Bundle")
}

fn bundle_url_call(file: &SourceFile, call: usize) -> Option<&'static str> {
    if file.syntax.children(call).first().and_then(|callee| super::nodes::accessed_member(file, callee)) == Some("url")
        && first_argument_label(file, call) == Some("forResource")
    {
        return Some("Bundle");
    }
    url_constructor(file, call, "fileURLWithPath")?;
    call_arguments(file, call)
        .and_then(|arguments| file.syntax.children(arguments).first())
        .and_then(|argument| argument_value(file, argument))
        .and_then(|value| url_source(file, value, false, bundle_path_call))
}

fn enclosing_member(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax.ancestors(node).find_map(|ancestor| {
        let NodeKind::Decl(kind) = syntax.kind(ancestor) else { return None };
        if !matches!(
            kind,
            DeclKind::Func | DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript | DeclKind::Var | DeclKind::Let
        ) {
            return None;
        }
        let index = decl_at_node(file, ancestor)?;
        let decl = &file.decls[index];
        (!(decl.kind.is_property() && decl.context == Context::CodeBody)).then_some(index)
    })
}

fn parameter_labels_of_function(file: &SourceFile, function: usize) -> Vec<&str> {
    let syntax = &file.syntax;
    syntax
        .of_kind_within(NodeKind::Parameter, function)
        .filter(|&parameter| {
            syntax.ancestors(parameter).find(|&ancestor| syntax.kind(ancestor) == NodeKind::Decl(DeclKind::Func))
                == Some(function)
        })
        .filter_map(|parameter| file.code_of(parameter).first().map(|&token| unquoted(file.code_text(token))))
        .collect()
}

fn parameter_labels(file: &SourceFile, member: usize) -> Vec<&str> {
    let syntax = &file.syntax;
    let keyword = file.tokens[file.decls[member].keyword].start();
    let Some(function) = syntax
        .of_kind(NodeKind::Decl(DeclKind::Func))
        .filter(|&node| {
            let span = syntax.nodes[node];
            span.start as usize <= keyword && keyword < span.end as usize
        })
        .min_by_key(|&node| syntax.nodes[node].end - syntax.nodes[node].start)
    else {
        return Vec::new();
    };
    parameter_labels_of_function(file, function)
}

const REACTIVE_MEMBERS: [&str; 7] =
    ["receive", "publisher", "eraseToAnyPublisher", "debounce", "throttle", "subscribe", "observe"];
const REACTIVE_SOURCES: [&str; 8] = [
    "Just",
    "Future",
    "Deferred",
    "PassthroughSubject",
    "CurrentValueSubject",
    "AsyncStream",
    "AsyncThrowingStream",
    "Observable",
];
const REACTIVE_TYPES: [&str; 12] = [
    "Publisher",
    "AnyPublisher",
    "Subject",
    "PassthroughSubject",
    "CurrentValueSubject",
    "Observable",
    "AsyncSequence",
    "AsyncStream",
    "AsyncThrowingStream",
    "Future",
    "Just",
    "Deferred",
];

fn reactive_type(written: &str) -> bool {
    let mut depth = 0usize;
    let mut word = String::new();
    let mut outermost = String::new();
    for character in written.chars() {
        match character {
            '<' | '[' | '(' => depth += 1,
            '>' | ']' | ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && (character.is_alphanumeric() || character == '_') => {
                word.push(character);
                continue;
            }
            _ => {}
        }
        if !word.is_empty() {
            outermost = std::mem::take(&mut word);
        }
    }
    if !word.is_empty() {
        outermost = word;
    }
    REACTIVE_TYPES.contains(&outermost.as_str())
}

fn reactive_name(file: &SourceFile, index: &DeclIndex<'_>, name: &str, at: usize) -> bool {
    REACTIVE_MEMBERS.contains(&name)
        || REACTIVE_SOURCES.contains(&name)
        || index.reactive_decl_names.contains(name)
        || file.bindings().parameter_of(name, at).is_some_and(|parameter| reactive_type(node_text(file, parameter)))
}

fn reactive_receiver(file: &SourceFile, index: &DeclIndex<'_>, callee: usize) -> bool {
    let syntax = &file.syntax;
    let mut node = callee;
    while let Some(base) = syntax.children(node).first() {
        let named = match syntax.kind(base) {
            NodeKind::MemberAccessExpr => file.code_of(base).last().map(|&token| unquoted(file.code_text(token))),
            NodeKind::DeclReferenceExpr => Some(unquoted(node_text(file, base).trim())),
            NodeKind::FunctionCallExpr => None,
            _ => return false,
        };
        if named.is_some_and(|name| reactive_name(file, index, name, syntax.nodes[base].start as usize)) {
            return true;
        }
        node = base;
    }
    false
}

fn lazy_receiver(file: &SourceFile, callee: usize) -> bool {
    let syntax = &file.syntax;
    let mut node = callee;
    while let Some(base) = syntax.children(node).first() {
        if syntax.kind(base) == NodeKind::MemberAccessExpr
            && file.code_of(base).last().is_some_and(|&token| file.code_text(token) == "lazy")
        {
            return true;
        }
        if !matches!(syntax.kind(base), NodeKind::MemberAccessExpr | NodeKind::FunctionCallExpr) {
            return false;
        }
        node = base;
    }
    false
}

fn button_action(file: &SourceFile, button: usize, closure: usize) -> bool {
    match closure_label(file, closure) {
        Some(label) => label == "action",
        None => !has_argument_label(file, button, "action"),
    }
}

fn main_queue_root(file: &SourceFile, callee: usize) -> Option<&'static str> {
    let (root, method) = match *file.code_of(callee) {
        [queue, dot1, main, dot2, method]
            if unquoted(file.code_text(queue)) == "DispatchQueue"
                && file.code_text(dot1) == "."
                && unquoted(file.code_text(main)) == "main"
                && file.code_text(dot2) == "." =>
        {
            ("DispatchQueue", unquoted(file.code_text(method)))
        }
        [module, dot0, queue, dot1, main, dot2, method]
            if unquoted(file.code_text(module)) == "Dispatch"
                && file.code_text(dot0) == "."
                && unquoted(file.code_text(queue)) == "DispatchQueue"
                && file.code_text(dot1) == "."
                && unquoted(file.code_text(main)) == "main"
                && file.code_text(dot2) == "." =>
        {
            ("Dispatch", unquoted(file.code_text(method)))
        }
        _ => return None,
    };
    (MAIN_QUEUE_DISPATCHES.contains(&method) && !file.bindings().hides(root, file.syntax.nodes[callee].start as usize))
        .then_some(root)
}

fn main_actor_call_root(file: &SourceFile, callee: usize, closure: usize) -> Option<&'static str> {
    let (root, method) = match *file.code_of(callee) {
        [actor, dot, method] if unquoted(file.code_text(actor)) == "MainActor" && file.code_text(dot) == "." => {
            ("MainActor", unquoted(file.code_text(method)))
        }
        [module, dot0, actor, dot1, method]
            if matches!(unquoted(file.code_text(module)), "Swift" | "_Concurrency")
                && file.code_text(dot0) == "."
                && unquoted(file.code_text(actor)) == "MainActor"
                && file.code_text(dot1) == "." =>
        {
            let root = if unquoted(file.code_text(module)) == "Swift" { "Swift" } else { "_Concurrency" };
            (root, unquoted(file.code_text(method)))
        }
        _ => return None,
    };
    let label_matches = match method {
        "run" => matches!(closure_label(file, closure), None | Some("body")),
        "assumeIsolated" => closure_label(file, closure).is_none(),
        _ => false,
    };
    (label_matches && !file.bindings().hides(root, file.syntax.nodes[callee].start as usize)).then_some(root)
}

fn property_declaration_index(file: &SourceFile, closure: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let declaration = syntax
        .ancestors(closure)
        .find(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::Decl(DeclKind::Var | DeclKind::Let)))?;
    let index = decl_at_node(file, declaration)?;
    (file.decls[index].context == Context::TypeBody).then_some(index)
}

#[derive(Default)]
struct ClosureAttrs {
    main_actor: bool,
    concurrent: bool,
    sendable: bool,
}

fn attribute_is(file: &SourceFile, attribute: usize, name: &str) -> bool {
    match file.code_of(attribute) {
        [first, ..] if file.code_text(*first) == name => true,
        [module, dot, member, ..]
            if name == "@MainActor"
                && matches!(file.code_text(*module), "@Swift" | "@_Concurrency")
                && file.code_text(*dot) == "."
                && unquoted(file.code_text(*member)) == "MainActor" =>
        {
            true
        }
        _ => false,
    }
}

fn closure_signature_attrs(file: &SourceFile, closure: usize) -> ClosureAttrs {
    let syntax = &file.syntax;
    let Some(signature) =
        syntax.children(closure).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureSignature)
    else {
        return ClosureAttrs::default();
    };
    let mut attrs = ClosureAttrs::default();
    for part in syntax.children(signature) {
        if syntax.kind(part) == NodeKind::Attribute {
            attrs.main_actor |= attribute_is(file, part, "@MainActor");
            attrs.concurrent |= attribute_is(file, part, "@concurrent");
            attrs.sendable |= attribute_is(file, part, "@Sendable");
        }
    }
    attrs
}

fn closure_type_annotation_attrs(file: &SourceFile, closure: usize) -> ClosureAttrs {
    let syntax = &file.syntax;
    let Some(initializer) = syntax.parent(closure).filter(|&node| syntax.kind(node) == NodeKind::InitializerClause)
    else {
        return ClosureAttrs::default();
    };
    let Some(binding) = syntax.parent(initializer).filter(|&node| syntax.kind(node) == NodeKind::PatternBinding) else {
        return ClosureAttrs::default();
    };
    let Some(annotation) =
        syntax.children(binding).into_iter().find(|&part| syntax.kind(part) == NodeKind::TypeAnnotation)
    else {
        return ClosureAttrs::default();
    };
    let Some(mut node) = syntax.children(annotation).first() else {
        return ClosureAttrs::default();
    };
    let mut attrs = ClosureAttrs::default();
    loop {
        match syntax.kind(node) {
            NodeKind::AttributedType => {
                let parts = syntax.children(node);
                for part in parts {
                    if syntax.kind(part) == NodeKind::Attribute {
                        attrs.main_actor |= attribute_is(file, part, "@MainActor");
                        attrs.concurrent |= attribute_is(file, part, "@concurrent");
                        attrs.sendable |= attribute_is(file, part, "@Sendable");
                    }
                }
                let Some(inner) = parts.last() else { break };
                node = inner;
            }
            NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => {
                let Some(inner) = syntax.children(node).first() else { break };
                node = inner;
            }
            NodeKind::TupleType if syntax.children(node).len() == 1 => {
                let Some(element) = syntax.children(node).first() else { break };
                let Some(inner) = syntax.children(element).last() else { break };
                node = inner;
            }
            _ => break,
        }
    }
    attrs
}

fn called_member_name(file: &SourceFile, call: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => Some(unquoted(node_text(file, callee).trim())),
        NodeKind::MemberAccessExpr => {
            let [base, dot, name] = file.code_of(callee) else { return None };
            let receiver = file.code_text(*base);
            (file.code_text(*dot) == "." && matches!(receiver, "self" | "Self"))
                .then(|| unquoted(file.code_text(*name)))
        }
        _ => None,
    }
}

fn receiver_owner(file: &SourceFile, call: usize) -> Option<String> {
    if let Some(written) = super::safety::receiver_type(file, call) {
        return Some(written);
    }
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let base = syntax.children(callee).first()?;
    matches!(syntax.kind(base), NodeKind::FunctionCallExpr).then(|| "View".to_string())
}

fn asks_builder(queries: &[Query]) -> bool {
    queries.iter().any(|query| match query {
        Query::Not(inner) => match &**inner {
            Query::ViewBuilderClosure(..) => true,
            Query::Either(first, _) => matches!(**first, Query::ViewBuilderClosure(..)),
            _ => false,
        },
        _ => false,
    })
}

fn project_closure_query(name: &str, label: Option<&str>) -> Query {
    let label = label.map(str::to_string);
    Query::Not(Box::new(Query::Either(
        Box::new(Query::ViewBuilderClosure(name.to_string(), label.clone())),
        Box::new(Query::SynchronousClosure(name.to_string(), label)),
    )))
}

const SYNCHRONOUS_FUNCTIONS: [&str; 3] = ["withAnimation", "withTransaction", "autoreleasepool"];

enum Isolation<'a> {
    Main(Vec<Query>),
    Helper { owner: &'a str, member: usize, method: &'a str, elsewhere: Option<&'a str> },
    Off,
}

struct ParameterShape<'a> {
    label: &'a str,
    defaulted: bool,
    closure: bool,
}

fn parameter_shapes<'a>(file: &'a SourceFile, index: &DeclIndex<'a>, member: usize) -> Vec<ParameterShape<'a>> {
    let syntax = &file.syntax;
    let Some(function) = index.syntax_node(member).filter(|&node| syntax.kind(node) == NodeKind::Decl(DeclKind::Func))
    else {
        return Vec::new();
    };
    syntax
        .of_kind_within(NodeKind::Parameter, function)
        .filter(|&parameter| {
            syntax.ancestors(parameter).find(|&ancestor| syntax.kind(ancestor) == NodeKind::Decl(DeclKind::Func))
                == Some(function)
        })
        .filter_map(|parameter| {
            let label = unquoted(file.code_text(*file.code_of(parameter).first()?));
            let text = node_text(file, parameter);
            let defaulted = text.match_indices('=').next().is_some();
            let closure = text.split('=').next().is_some_and(|head| head.match_indices("->").next().is_some());
            Some(ParameterShape { label, defaulted, closure })
        })
        .collect()
}

const DEFAULTED_PARAMETER_LIMIT: usize = 5;

fn write_signature(out: &mut String, name: &str, labels: &[&str]) {
    out.clear();
    out.push_str(name);
    out.push('(');
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        out.push_str(label);
    }
    out.push(')');
}

fn signature(name: &str, labels: &[&str]) -> String {
    let mut out = String::new();
    write_signature(&mut out, name, labels);
    out
}

fn method_signatures<'a>(file: &'a SourceFile, index: &DeclIndex<'a>, member: usize, name: &str) -> Vec<String> {
    let shapes = parameter_shapes(file, index, member);
    let defaulted: Vec<usize> =
        shapes.iter().enumerate().filter(|(_, shape)| shape.defaulted).map(|(index, _)| index).collect();
    let choices: usize = if defaulted.len() > DEFAULTED_PARAMETER_LIMIT { 2 } else { 1 << defaulted.len() };
    let mut signatures = Vec::new();
    for choice in 0..choices {
        let dropped = |index: usize| {
            defaulted.iter().position(|&candidate| candidate == index).is_some_and(|position| {
                if defaulted.len() > DEFAULTED_PARAMETER_LIMIT { choice == 1 } else { choice >> position & 1 == 1 }
            })
        };
        let kept: Vec<&ParameterShape<'a>> =
            shapes.iter().enumerate().filter(|&(index, _)| !dropped(index)).map(|(_, shape)| shape).collect();
        let labels: Vec<&str> = kept.iter().map(|shape| shape.label).collect();
        signatures.push(signature(name, &labels));
        if kept.last().is_some_and(|shape| shape.closure) {
            let mut trailing = labels;
            if let Some(last) = trailing.last_mut() {
                *last = "_";
            }
            signatures.push(signature(name, &trailing));
        }
    }
    signatures.sort();
    signatures.dedup();
    signatures
}

fn call_signature_into<'a>(file: &'a SourceFile, call: usize, name: &str, labels: &mut Vec<&'a str>, out: &mut String) {
    let syntax = &file.syntax;
    labels.clear();
    if let Some(arguments) = call_arguments(file, call) {
        labels.extend(
            syntax.children(arguments).into_iter().map(|argument| argument_label(file, argument).unwrap_or("_")),
        );
    }
    for child in syntax.children(call).into_iter().skip(1) {
        match syntax.kind(child) {
            NodeKind::TrailingClosure => labels.push(argument_label(file, child).unwrap_or("_")),
            NodeKind::ClosureExpr => labels.push("_"),
            _ => {}
        }
    }
    write_signature(out, name, labels);
}

pub(crate) fn main_helper_calls(
    file: &SourceFile,
    mut direct: impl FnMut(&str, &str),
    mut edge: impl FnMut(&str, &str, &str),
) {
    if file.decls.is_empty() || file.syntax.of_kind(NodeKind::FunctionCallExpr).next().is_none() {
        return;
    }
    let mut index: Option<DeclIndex<'_>> = None;
    let mut signatures: HashMap<usize, Vec<String>> = HashMap::new();
    let mut labels = Vec::new();
    let mut called_buf = String::new();
    for call in file.syntax.of_kind(NodeKind::FunctionCallExpr) {
        let Some(called) = called_member_name(file, call) else { continue };
        let Some(member) = enclosing_member(file, call) else { continue };
        let Some(owner) = file.decls[member].parent.and_then(|parent| file.decls[parent].name.as_deref()) else {
            continue;
        };
        let index = index.get_or_insert_with(|| DeclIndex::new(file));
        match isolation_of_with_member(file, call, Some(member), index) {
            Isolation::Main(queries)
                if !asks_builder(&queries)
                    && !queries.iter().any(
                        |query| matches!(query, Query::Not(inner) if matches!(**inner, Query::MainActorType(_))),
                    ) =>
            {
                call_signature_into(file, call, called, &mut labels, &mut called_buf);
                direct(owner, &called_buf);
            }
            Isolation::Main(_) => {}
            Isolation::Helper { member, method, .. } => {
                call_signature_into(file, call, called, &mut labels, &mut called_buf);
                let callers =
                    signatures.entry(member).or_insert_with(|| method_signatures(file, index, member, method));
                for caller in callers.iter() {
                    edge(owner, caller, &called_buf);
                }
            }
            Isolation::Off => {}
        }
    }
}

fn isolation_of_with_member<'a>(
    file: &'a SourceFile,
    call: usize,
    member: Option<usize>,
    index: &mut DeclIndex<'a>,
) -> Isolation<'a> {
    let syntax = &file.syntax;
    let mut shadows: Vec<Query> = Vec::new();
    for ancestor in syntax.ancestors(call) {
        match syntax.kind(ancestor) {
            NodeKind::ClosureExpr => {
                let sig_attrs = closure_signature_attrs(file, ancestor);
                if sig_attrs.concurrent {
                    return Isolation::Off;
                }
                if sig_attrs.main_actor && !file.bindings().hides("MainActor", syntax.nodes[ancestor].start as usize) {
                    shadows.push(Query::Global("MainActor".to_string()));
                    return Isolation::Main(shadows);
                }
                if syntax.parent(ancestor).is_some_and(|parent| syntax.kind(parent) == NodeKind::InitializerClause) {
                    let Some(decl_idx) = property_declaration_index(file, ancestor) else { return Isolation::Off };
                    let type_attrs = closure_type_annotation_attrs(file, ancestor);
                    if type_attrs.concurrent {
                        return Isolation::Off;
                    }
                    if type_attrs.main_actor
                        && !file.bindings().hides("MainActor", syntax.nodes[ancestor].start as usize)
                    {
                        shadows.push(Query::Global("MainActor".to_string()));
                        return Isolation::Main(shadows);
                    }
                    if file.decls[decl_idx].has_modifier("nonisolated") || sig_attrs.sendable || type_attrs.sendable {
                        return Isolation::Off;
                    }
                    continue;
                }
                if syntax.parent(ancestor).is_some_and(|parent| {
                    syntax.kind(parent) == NodeKind::FunctionCallExpr
                        && syntax.children(parent).first() == Some(ancestor)
                }) {
                    continue;
                }
                let Some(owner) = closure_owner_call(file, ancestor) else { return Isolation::Off };
                let Some(callee) = syntax.children(owner).first() else { return Isolation::Off };
                if let Some((_, root)) = view_call(file, owner, "Button")
                    && button_action(file, owner, ancestor)
                {
                    shadows.push(Query::Global(root.to_string()));
                    return Isolation::Main(shadows);
                }
                if let Some(root) = main_queue_root(file, callee) {
                    shadows.push(Query::Global(root.to_string()));
                    return Isolation::Main(shadows);
                }
                if let Some(root) = main_actor_call_root(file, callee, ancestor) {
                    shadows.push(Query::Global(root.to_string()));
                    return Isolation::Main(shadows);
                }
                if inherits_actor_task(file, callee) {
                    shadows.push(Query::Global("Task".to_string()));
                    continue;
                }
                if syntax.kind(callee) == NodeKind::DeclReferenceExpr {
                    let Some(&last) = file.code_of(callee).last() else { return Isolation::Off };
                    let name = unquoted(file.code_text(last));
                    if let Some(view) = MAIN_ACTION_VIEWS.into_iter().find(|&view| view == name)
                        && deferred_label(closure_label(file, ancestor))
                        && !stored_in_local_binding(file, owner)
                    {
                        shadows.push(Query::Global(view.to_string()));
                        return Isolation::Main(shadows);
                    }
                    if !builder_call(file, owner, ancestor, name) {
                        return Isolation::Off;
                    }
                    if SYNCHRONOUS_FUNCTIONS.contains(&name)
                        && !file.bindings().hides(name, syntax.nodes[callee].start as usize)
                    {
                        continue;
                    }
                    shadows.push(if SWIFTUI_BUILDER_VIEWS.contains(&name) {
                        Query::Global(name.to_string())
                    } else {
                        project_closure_query(name, closure_label(file, ancestor))
                    });
                    continue;
                }
                if syntax.kind(callee) != NodeKind::MemberAccessExpr {
                    return Isolation::Off;
                }
                let Some(&last) = file.code_of(callee).last() else { return Isolation::Off };
                let name = unquoted(file.code_text(last));
                if let Some(callback) = MAIN_CALLBACKS.into_iter().find(|&callback| callback == name) {
                    shadows.push(Query::DeclaresMember(callback));
                    return Isolation::Main(shadows);
                }
                if let Some(modifier) = INHERITING_MODIFIERS.into_iter().find(|&modifier| modifier == name) {
                    shadows.push(Query::DeclaresMember(modifier));
                    continue;
                }
                if let [base, dot, _] = file.code_of(callee)
                    && file.code_text(*base) == "self"
                    && file.code_text(*dot) == "."
                    && !SYNCHRONOUS_ITERATORS.contains(&name)
                    && !BUILDER_MODIFIERS.contains(&name)
                {
                    shadows.push(project_closure_query(name, closure_label(file, ancestor)));
                    continue;
                }
                if let Some(modifier) = BUILDER_MODIFIERS.into_iter().find(|&modifier| modifier == name) {
                    shadows.push(match receiver_owner(file, owner) {
                        Some(receiver) => Query::HasMember(receiver, modifier.to_string()),
                        None => Query::DeclaresMember(modifier),
                    });
                    if deferred_label(closure_label(file, ancestor)) {
                        return Isolation::Main(shadows);
                    }
                    continue;
                }
                if !SYNCHRONOUS_ITERATORS.contains(&name)
                    && let Some(receiver) = super::safety::receiver_type(file, owner)
                {
                    shadows.push(Query::Not(Box::new(Query::SynchronousMember(
                        receiver,
                        name.to_string(),
                        closure_label(file, ancestor).map(str::to_string),
                    ))));
                    continue;
                }
                if !SYNCHRONOUS_ITERATORS.contains(&name)
                    || lazy_receiver(file, callee)
                    || reactive_receiver(file, index, callee)
                {
                    return Isolation::Off;
                }
            }
            NodeKind::Decl(DeclKind::Var | DeclKind::Let) => {}
            NodeKind::Decl(_) => break,
            _ => {}
        }
    }
    let Some(member) = member.or_else(|| enclosing_member(file, call)) else { return Isolation::Off };
    match index.member_base(file, member) {
        MemberBase::Off => Isolation::Off,
        MemberBase::Main(root) => {
            if let Some(root) = root {
                shadows.push(Query::Global(root.to_string()));
            }
            Isolation::Main(shadows)
        }
        MemberBase::MainWhenActor(extended) => main_when_actor_type(Some(extended), shadows),
        MemberBase::Helper { owner, member, method, elsewhere } => {
            if asks_builder(&shadows) {
                main_when_actor_type(elsewhere, shadows)
            } else {
                Isolation::Helper { owner, member, method, elsewhere }
            }
        }
    }
}

fn main_when_actor_type<'a>(extended: Option<&'a str>, mut shadows: Vec<Query>) -> Isolation<'a> {
    match extended {
        Some(extended) => {
            shadows.push(Query::Not(Box::new(Query::MainActorType(extended.to_string()))));
            Isolation::Main(shadows)
        }
        None => Isolation::Off,
    }
}

const SWIFTUI_BUILDER_VIEWS: [&str; 24] = [
    "VStack",
    "HStack",
    "ZStack",
    "LazyVStack",
    "LazyHStack",
    "LazyVGrid",
    "LazyHGrid",
    "Grid",
    "GridRow",
    "List",
    "Form",
    "ScrollView",
    "NavigationStack",
    "NavigationSplitView",
    "NavigationLink",
    "TabView",
    "Group",
    "Section",
    "ForEach",
    "GeometryReader",
    "ViewThatFits",
    "Menu",
    "Toggle",
    "Button",
];
pub(crate) const BUILDER_MODIFIERS: [&str; 17] = [
    "sheet",
    "fullScreenCover",
    "popover",
    "navigationDestination",
    "overlayPreferenceValue",
    "backgroundPreferenceValue",
    "overlay",
    "background",
    "safeAreaInset",
    "mask",
    "toolbar",
    "contextMenu",
    "inspector",
    "alert",
    "confirmationDialog",
    "swipeActions",
    "searchSuggestions",
];
pub(crate) const INHERITING_MODIFIERS: [&str; 2] = ["task", "refreshable"];
const MAIN_ACTION_VIEWS: [&str; 6] = ["Button", "Menu", "Slider", "Stepper", "TextField", "SecureField"];

fn inherits_actor_task(file: &SourceFile, callee: usize) -> bool {
    let is_task = match *file.code_of(callee) {
        [name] => file.code_text(name) == "Task",
        [name, dot, init] => {
            file.code_text(name) == "Task" && file.code_text(dot) == "." && file.code_text(init) == "init"
        }
        _ => false,
    };
    is_task && !file.bindings().hides("Task", file.syntax.nodes[callee].start as usize)
}

const ACTION_LABELS: [&str; 7] =
    ["action", "primaryAction", "perform", "onDismiss", "onEditingChanged", "onPresentationChanged", "onCommit"];

fn deferred_label(label: Option<&str>) -> bool {
    label.is_some_and(|label| ACTION_LABELS.contains(&label))
}

fn stored_in_local_binding(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let Some(binding) = syntax
        .ancestors(call)
        .find(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::Decl(_) | NodeKind::ClosureExpr))
        .filter(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::Decl(DeclKind::Var | DeclKind::Let)))
    else {
        return false;
    };
    let span = syntax.nodes[binding];
    let first = file.decls.partition_point(|decl| file.tokens[decl.keyword].start() < span.start as usize);
    file.decls
        .get(first)
        .filter(|decl| file.tokens[decl.keyword].start() < span.end as usize)
        .is_some_and(|decl| decl.context == Context::CodeBody)
}

fn builder_call(file: &SourceFile, owner: usize, closure: usize, name: &str) -> bool {
    if deferred_label(closure_label(file, closure)) || stored_in_local_binding(file, owner) {
        return false;
    }
    name != "Button" || closure_label(file, closure) == Some("label") || has_argument_label(file, owner, "action")
}

pub(super) struct SyncReadOnMain;

impl Norm for SyncReadOnMain {
    norm_meta! {
        id: "sync-read-on-main",
        scan_needs: crate::module::ScanNeeds::CLOSURES.with(crate::module::ScanNeeds::MAIN_HELPERS),
        group: Concurrency,
        description: "Do not read with `Data(contentsOf:)`, `String(contentsOf:)`, `String(contentsOfFile:)`, `NSData(contentsOf:)` or the `contentsOf` and `contentsOfFile` initializers of `NSString`, `NSArray`, `NSDictionary`, `UIImage` and `NSImage` (also through a type alias) where the main thread runs it: a `View`'s `init`, stored property (`lazy` too) or closure-valued property initializer, or `body`, a `Button` action, an `.onAppear`, `.onChange`, `.onChanged`, `.onEnded`, `.onDisappear`, `.onTapGesture`, `.onLongPressGesture` or `.onSubmit` closure, a `DispatchQueue.main` closure, a `@MainActor` type or function, a helper method of the same type that such code calls, `viewDidLoad`, `viewWillAppear`, `tableView(_:cellForRowAt:)` or `collectionView(_:cellForItemAt:)`; the call blocks until the read finishes, and the interface hangs. A read of a URL written as an `http` or `https` literal is reported everywhere. Test files are left out by default",
        known_problems: &[
            "A closure of a type declared in another package is not followed: the run has no declaration for it.",
            "A helper method is matched to its callers by the name of its type, the method name and the argument labels, not by argument types.",
        ],
        references: &[
            "https://developer.apple.com/documentation/foundation/nsdata/init(contentsof:)",
            "https://developer.apple.com/documentation/xcode/improving-performance-and-stability-when-accessing-the-file-system",
        ],
        source: Community,
    }
    fn default_exclude(&self) -> Vec<String> {
        strings(&["**/*Tests.swift", "**/Tests/**", "**/*Tests/**"])
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("contentsOf") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut index: Option<DeclIndex<'_>> = None;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(read) = synchronous_read(file, call) else { continue };
            let Some(callee) = syntax.children(call).first() else { continue };
            if let Some(root) = read.root
                && file.bindings().hides(root, syntax.nodes[callee].start as usize)
            {
                continue;
            }
            let (name, label) = (&read.name, read.label);
            let value = call_arguments(file, call)
                .and_then(|arguments| syntax.children(arguments).first())
                .and_then(|argument| argument_value(file, argument));
            let remote_root = value.and_then(|value| url_source(file, value, true, http_url_call));
            let remote = remote_root.is_some();
            if !remote && value.is_some_and(|value| url_source(file, value, true, bundle_url_call).is_some()) {
                continue;
            }
            let (start, end) = (syntax.nodes[call].start as usize, syntax.nodes[call].end as usize);
            let elsewhere = if remote { None } else { value.and_then(|value| http_url_elsewhere(file, value)) };
            if let Some(query) = &elsewhere {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not read an `http` or `https` URL with `{name}({label}:)`; the call blocks its thread on the network. Fetch it with `URLSession` and await the data."
                    ),
                );
                reporter.unless(Query::Not(Box::new(query.clone())));
                reporter.unless(Query::Global("URL".to_string()));
                if let Some(root) = read.root {
                    reporter.unless(Query::Global(root.to_string()));
                }
            }
            if remote {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not read an `http` or `https` URL with `{name}({label}:)`; the call blocks its thread on the network. Fetch it with `URLSession` and await the data."
                    ),
                );
                reporter.unless(Query::Global(remote_root.unwrap_or("URL").to_string()));
            } else {
                let index = index.get_or_insert_with(|| DeclIndex::new(file));
                let (queries, helper) = match isolation_of_with_member(file, call, None, index) {
                    Isolation::Main(queries) => (queries, None),
                    Isolation::Helper { owner, member, method, elsewhere } => {
                        let called = method_signatures(file, index, member, method)
                            .into_iter()
                            .map(|signature| Query::MainThreadHelper(owner.to_string(), signature))
                            .chain(elsewhere.map(|name| Query::MainActorType(name.to_string())))
                            .reduce(|first, second| Query::Either(Box::new(first), Box::new(second)));
                        (Vec::new(), called.map(|called| Query::Not(Box::new(called))))
                    }
                    Isolation::Off => continue,
                };
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not call `{name}({label}:)` where the main thread runs it; the call blocks until the read finishes and the interface hangs. Read in `Task.detached`, a `nonisolated` async function or on a background queue and hand the result back."
                    ),
                );
                for query in queries.into_iter().chain(helper).chain(elsewhere) {
                    reporter.unless(query);
                }
            }
            if read.root.is_some() && !remote && !value.is_some_and(|value| written_url_argument(file, value)) {
                reporter.unless(Query::InitializerLabelled(name.clone(), label.to_string()));
            }
            match read.root {
                Some(root) => reporter.unless(Query::Global(root.to_string())),
                None => reporter.unless(alias_of_read_type(&read)),
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").onAppear {\n      Task.detached { let data = try? Data(contentsOf: fileURL) }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").onAppear {\n      DispatchQueue.global().async { let data = try? Data(contentsOf: fileURL) }\n    }\n  }\n}",
                "func load(_ fileURL: URL) -> Data? {\n  try? Data(contentsOf: fileURL)\n}",
                "@MainActor\nfinal class Loader {\n  nonisolated func load(_ fileURL: URL) -> Data? {\n    try? Data(contentsOf: fileURL)\n  }\n}",
                "actor Loader {\n  func load(_ fileURL: URL) -> Data? {\n    try? Data(contentsOf: fileURL)\n  }\n}",
                "struct Data {\n  init(contentsOf location: String) {}\n}\n\n@MainActor\nfunc load() {\n  _ = Data(contentsOf: \"a\")\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    let data = try? Data(contentsOf: fileURL)\n                    ^^^^^^^^^^^^^^^^^^^^^^^^^\n    return Text(\"Row\")\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").onAppear {\n      let text = try? String(contentsOf: fileURL, encoding: .utf8)\n                      ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n    }\n  }\n}",
                "@MainActor\nfinal class Loader {\n  func load(_ fileURL: URL) -> Data? {\n    NSData(contentsOf: fileURL)\n    ^^^^^^^^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").task {\n      let data = try? Data(contentsOf: fileURL)\n                      ^^^^^^^^^^^^^^^^^^^^^^^^^\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").onAppear {\n      Task { let data = try? Data(contentsOf: fileURL) }\n                             ^^^^^^^^^^^^^^^^^^^^^^^^^\n    }\n  }\n}",
                "final class Controller: UIViewController {\n  override func viewDidLoad() {\n    super.viewDidLoad()\n    let data = try? Data(contentsOf: fileURL)\n                    ^^^^^^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Button(\"Load\") { _ = try? Data(contentsOf: fileURL) }\n                              ^^^^^^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "func load() -> Data? {\n  try? Data(contentsOf: URL(string: \"https://example.com/a.json\")!)\n       ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n}",
            ]),
            ..Examples::default()
        }
    }
}

const LAYOUT_CALLBACK: &str = "onGeometryChange";
const COMPARISONS: [&str; 6] = ["==", "!=", "<", ">", "<=", ">="];
const COMPARISON_METHODS: [&str; 6] =
    ["isLess", "isLessThanOrEqualTo", "isEqual", "isTotallyOrdered", "equalTo", "isApproximatelyEqual"];
const LAYOUT_WRAPPERS: [&str; 3] = ["DispatchQueue.main.async", "withAnimation", "SwiftUI.withAnimation"];

const CONTINUOUS_TRANSFORMS: [&str; 7] = ["CGFloat", "Double", "Float", "Int", "CGSize", "CGRect", "CGPoint"];

fn is_continuous_transform(file: &SourceFile, base: usize) -> bool {
    match *file.code_of(base) {
        [ty] => CONTINUOUS_TRANSFORMS.contains(&unquoted(file.code_text(ty))),
        [module, dot, ty] if file.code_text(dot) == "." => {
            let module = unquoted(file.code_text(module));
            let ty = unquoted(file.code_text(ty));
            match module {
                "Swift" => matches!(ty, "Double" | "Float" | "Int"),
                "CoreGraphics" | "CoreFoundation" | "Foundation" | "SwiftUI" => {
                    matches!(ty, "CGFloat" | "CGSize" | "CGRect" | "CGPoint")
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn layout_callback(file: &SourceFile, call: usize) -> Option<usize> {
    let callee = file.syntax.children(call).first()?;
    if super::nodes::accessed_member(file, callee)? != LAYOUT_CALLBACK {
        return None;
    }
    let arguments = call_arguments(file, call)?;
    let transformed = file.syntax.children(arguments).into_iter().find_map(|argument| {
        (argument_label(file, argument) == Some("for")).then(|| argument_value(file, argument)).flatten()
    })?;
    let syntax = &file.syntax;
    let [base] = syntax.children(transformed).exact()?;
    let is_metatype = syntax.kind(transformed) == NodeKind::MemberAccessExpr
        && file.code_of(transformed).last().is_some_and(|&last| file.code_text(last) == "self");
    if !is_metatype || !is_continuous_transform(file, base) {
        return None;
    }
    labeled_closure(file, call, "action", &["of"])
}

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's grammar an operator that ends in `=` and is not a comparison is an assignment operator"
)]
fn is_assignment(file: &SourceFile, operator: usize) -> bool {
    let syntax = &file.syntax;
    syntax.kind(operator) == NodeKind::AssignmentExpr
        || syntax.kind(operator) == NodeKind::BinaryOperatorExpr
            && node_text(file, operator).trim().ends_with('=')
            && !matches!(node_text(file, operator).trim(), "==" | "!=" | "<=" | ">=" | "===" | "!==")
}

struct RelevantLayoutNames {
    values: HashSet<String>,
    member_targets: Vec<(String, String)>,
}

impl RelevantLayoutNames {
    fn for_scope(file: &SourceFile, scope: usize, target_path: &[String]) -> Self {
        let syntax = &file.syntax;
        let mut values = HashSet::new();
        let mut member_targets = Vec::new();
        match syntax.kind(scope) {
            NodeKind::ClosureExpr => {
                let explicit: Vec<String> = syntax
                    .children(scope)
                    .into_iter()
                    .find(|&part| syntax.kind(part) == NodeKind::ClosureSignature)
                    .and_then(|sig| {
                        syntax
                            .children(sig)
                            .into_iter()
                            .find(|&part| syntax.kind(part) == NodeKind::ClosureParameterClause)
                    })
                    .map(|clause| {
                        closure_parameters(file, clause)
                            .into_iter()
                            .map(|tok| unquoted(file.token_text(tok)).to_string())
                            .filter(|name| name != "_")
                            .collect()
                    })
                    .unwrap_or_default();
                if explicit.is_empty() {
                    values.insert("$0".to_string());
                    values.insert("$1".to_string());
                } else {
                    values.extend(explicit);
                }
            }
            NodeKind::CodeBlock => {
                if let Some(function) =
                    syntax.parent(scope).filter(|&p| syntax.kind(p) == NodeKind::Decl(DeclKind::Func))
                {
                    for param in syntax.of_kind_within(NodeKind::Parameter, function) {
                        if syntax
                            .ancestors(param)
                            .find(|&ancestor| syntax.kind(ancestor) == NodeKind::Decl(DeclKind::Func))
                            != Some(function)
                        {
                            continue;
                        }
                        let tokens = file.code_of(param);
                        if let Some(colon) = tokens.iter().position(|&t| file.code_text(t) == ":")
                            && colon > 0
                        {
                            let name = unquoted(file.code_text(tokens[colon - 1]));
                            if name != "_" {
                                values.insert(name.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        let cleaned: Vec<&str> = target_path
            .iter()
            .map(String::as_str)
            .skip_while(|&part| part == "self")
            .filter(|&part| part != "[]")
            .collect();
        match cleaned[..] {
            [single] => {
                values.insert(single.to_string());
            }
            [root, .., leaf] => {
                member_targets.push((root.to_string(), leaf.to_string()));
            }
            [] => {}
        }
        let mut relevant = Self { values, member_targets };
        let span = syntax.nodes[scope];
        let first = file.decls.partition_point(|decl| file.tokens[decl.keyword].start() < span.start as usize);
        for decl in &file.decls[first..] {
            if file.tokens[decl.keyword].start() >= span.end as usize {
                break;
            }
            if decl.kind != SourceDeclKind::Let || decl.context != Context::CodeBody {
                continue;
            }
            for bound in file.bound_of(decl) {
                let Some(value) = bound.value else { continue };
                if node_mentions_relevant(file, value, &relevant) {
                    let name = unquoted(file.token_text(bound.token));
                    if name != "_" {
                        relevant.values.insert(name.to_string());
                    }
                }
            }
        }
        relevant
    }
}

fn member_access_matches_target(file: &SourceFile, node: usize, relevant: &RelevantLayoutNames) -> bool {
    let Some((names, _)) = written_path(file, node) else { return false };
    let cleaned: Vec<&str> =
        names.iter().map(String::as_str).skip_while(|&part| part == "self").filter(|&part| part != "[]").collect();
    match cleaned[..] {
        [single] => relevant.values.contains(single),
        [root, .., leaf] => relevant.member_targets.iter().any(|(r, l)| r == root && l == leaf),
        [] => false,
    }
}

fn node_mentions_relevant(file: &SourceFile, node: usize, relevant: &RelevantLayoutNames) -> bool {
    let syntax = &file.syntax;
    let range = syntax.descendants(node);
    for idx in range.start..=node {
        match syntax.kind(idx) {
            NodeKind::DeclReferenceExpr => {
                let name = unquoted(node_text(file, idx).trim());
                if relevant.values.contains(name) {
                    return true;
                }
                if relevant.member_targets.iter().any(|(root, _)| root == name)
                    && !syntax.parent(idx).is_some_and(|parent| syntax.kind(parent) == NodeKind::MemberAccessExpr)
                {
                    return true;
                }
            }
            NodeKind::MemberAccessExpr if member_access_matches_target(file, idx, relevant) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn compares(file: &SourceFile, node: usize, relevant: &RelevantLayoutNames) -> bool {
    let syntax = &file.syntax;
    let sequences = std::iter::once(node)
        .filter(|&n| syntax.kind(n) == NodeKind::SequenceExpr)
        .chain(syntax.of_kind_within(NodeKind::SequenceExpr, node));
    for sequence in sequences {
        let children: Vec<usize> = syntax.children(sequence).into_iter().collect();
        for clause in children.split(|&child| {
            syntax.kind(child) == NodeKind::BinaryOperatorExpr && matches!(node_text(file, child).trim(), "&&" | "||")
        }) {
            let has_comparison = clause.iter().any(|&child| {
                syntax.kind(child) == NodeKind::BinaryOperatorExpr
                    && COMPARISONS.contains(&node_text(file, child).trim())
            });
            if has_comparison && clause.iter().any(|&child| node_mentions_relevant(file, child, relevant)) {
                return true;
            }
        }
    }
    let calls = std::iter::once(node)
        .filter(|&n| syntax.kind(n) == NodeKind::FunctionCallExpr)
        .chain(syntax.of_kind_within(NodeKind::FunctionCallExpr, node));
    for call in calls {
        if let Some(callee) = syntax.children(call).first()
            && let Some(method) = super::nodes::accessed_member(file, callee)
            && COMPARISON_METHODS.contains(&method)
            && node_mentions_relevant(file, call, relevant)
        {
            return true;
        }
    }
    false
}

fn flag_of_comparison(file: &SourceFile, condition: usize, action: usize, relevant: &RelevantLayoutNames) -> bool {
    let syntax = &file.syntax;
    let name = match file.code_of(condition) {
        [name] => *name,
        [negation, name] if file.code_text(*negation) == "!" => *name,
        _ => return false,
    };
    if file.code_token(name).kind != crate::syntax::TokenKind::Ident {
        return false;
    }
    let name = file.code_text(name);
    let Some(declared) = file.bindings().declared_by(name, syntax.nodes[condition].start as usize) else {
        return false;
    };
    let decl = &file.decls[declared];
    if decl.kind != SourceDeclKind::Let || decl.context != Context::CodeBody {
        return false;
    }
    let Some((first, _)) = decl.value else { return false };
    if file.tokens[first].start() < syntax.nodes[action].start as usize {
        return false;
    }
    file.bound_of(decl).iter().any(|bound| {
        unquoted(file.token_text(bound.token)) == name
            && bound.value.is_some_and(|value| compares(file, value, relevant))
    })
}

fn compares_or_flags(file: &SourceFile, condition: usize, action: usize, relevant: &RelevantLayoutNames) -> bool {
    compares(file, condition, relevant) || flag_of_comparison(file, condition, action, relevant)
}

fn exits_early(file: &SourceFile, statement: usize) -> bool {
    let syntax = &file.syntax;
    let scope = owner(file, statement);
    syntax
        .of_kind_within(NodeKind::ReturnStmt, statement)
        .chain(syntax.of_kind_within(NodeKind::ThrowStmt, statement))
        .any(|exit| owner(file, exit) == scope)
}

fn guards_by_comparison(file: &SourceFile, statement: usize, action: usize, relevant: &RelevantLayoutNames) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(statement) {
        NodeKind::GuardStmt => syntax
            .children(statement)
            .into_iter()
            .filter(|&part| syntax.kind(part) == NodeKind::ConditionElement)
            .any(|condition| compares_or_flags(file, condition, action, relevant)),
        NodeKind::IfExpr => {
            let conditions =
                syntax.children(statement).into_iter().filter(|&part| syntax.kind(part) == NodeKind::ConditionElement);
            let compared = conditions.into_iter().any(|condition| compares_or_flags(file, condition, action, relevant));
            let branches: Vec<usize> = syntax
                .children(statement)
                .into_iter()
                .filter(|&part| matches!(syntax.kind(part), NodeKind::CodeBlock | NodeKind::IfExpr))
                .collect();
            compared && branches.len() == 1 && exits_early(file, branches[0])
        }
        _ => false,
    }
}

fn guarded_by_comparison(file: &SourceFile, assignment: usize, action: usize, relevant: &RelevantLayoutNames) -> bool {
    let syntax = &file.syntax;
    let mut below = assignment;
    for ancestor in syntax.ancestors(assignment) {
        match syntax.kind(ancestor) {
            NodeKind::IfExpr | NodeKind::GuardStmt => {
                let conditions = syntax
                    .children(ancestor)
                    .into_iter()
                    .filter(|&part| syntax.kind(part) == NodeKind::ConditionElement);
                if conditions.into_iter().any(|condition| compares_or_flags(file, condition, action, relevant)) {
                    return true;
                }
            }
            NodeKind::CodeBlock | NodeKind::ClosureExpr => {
                let before = syntax
                    .children(ancestor)
                    .into_iter()
                    .take_while(|&statement| statement != below)
                    .any(|statement| guards_by_comparison(file, statement, action, relevant));
                if before {
                    return true;
                }
            }
            _ => {}
        }
        if ancestor == action {
            break;
        }
        below = ancestor;
    }
    false
}

fn within_action(file: &SourceFile, assignment: usize, action: usize) -> bool {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(assignment).take_while(|&ancestor| ancestor != action) {
        match syntax.kind(ancestor) {
            NodeKind::ClosureExpr => {
                let Some(owner) = closure_owner_call(file, ancestor) else { return false };
                let Some(callee) = syntax.children(owner).first() else { return false };
                let named: String = node_text(file, callee).chars().filter(|c| !c.is_whitespace()).collect();
                if !LAYOUT_WRAPPERS.contains(&named.as_str()) {
                    return false;
                }
            }
            NodeKind::Decl(_) => return false,
            _ => {}
        }
    }
    true
}

fn key_path_member(file: &SourceFile, subscript: usize) -> Option<String> {
    let syntax = &file.syntax;
    let arguments = call_arguments(file, subscript)?;
    let [argument] = syntax.children(arguments).exact()?;
    let path = argument_value(file, argument)?;
    if argument_label(file, argument) != Some("keyPath") || syntax.kind(path) != NodeKind::KeyPathExpr {
        return None;
    }
    let last = *file.code_of(path).last()?;
    (file.code_token(last).kind == crate::syntax::TokenKind::Ident).then(|| unquoted(file.code_text(last)).to_string())
}

fn written_path(file: &SourceFile, target: usize) -> Option<(Vec<String>, usize)> {
    let syntax = &file.syntax;
    let mut names = Vec::new();
    let mut node = target;
    loop {
        match syntax.kind(node) {
            NodeKind::MemberAccessExpr => {
                names.push(unquoted(file.code_text(*file.code_of(node).last()?)).to_string());
            }
            NodeKind::SubscriptCallExpr => names.push(key_path_member(file, node).unwrap_or_else(|| "[]".to_string())),
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {}
            _ => break,
        }
        node = syntax.children(node).first()?;
    }
    if syntax.kind(node) != NodeKind::DeclReferenceExpr {
        return None;
    }
    names.push(unquoted(node_text(file, node).trim()).to_string());
    names.reverse();
    Some((names, node))
}

enum WrittenProperty {
    Here(usize),
    Member(String),
    Unknown,
}

fn enclosing_type(file: &SourceFile, at: usize) -> Option<usize> {
    let mut owner =
        super::lint::enclosing_decl(file, at).and_then(|decl| file.decls.iter().position(|d| std::ptr::eq(d, decl)));
    while let Some(index) = owner {
        if matches!(
            file.decls[index].kind,
            SourceDeclKind::Struct | SourceDeclKind::Class | SourceDeclKind::Actor | SourceDeclKind::Extension
        ) {
            return Some(index);
        }
        owner = file.decls[index].parent;
    }
    None
}

fn type_path_of(file: &SourceFile, owner: usize) -> Option<String> {
    let mut parts = vec![file.decls[owner].name.as_deref()?];
    let mut current = file.decls[owner].parent;
    while let Some(index) = current {
        let decl = &file.decls[index];
        if !decl.kind.is_type() && decl.kind != SourceDeclKind::Extension {
            return None;
        }
        parts.push(decl.name.as_deref()?);
        current = decl.parent;
    }
    parts.reverse();
    Some(parts.join("."))
}

fn written_property(file: &SourceFile, at: usize, name: &str, through_self: bool) -> WrittenProperty {
    if !through_self && let Some(declared) = file.bindings().declared_by(name, at) {
        let decl = &file.decls[declared];
        return if decl.kind.is_property() && decl.context == Context::TypeBody {
            WrittenProperty::Here(declared)
        } else {
            WrittenProperty::Unknown
        };
    }
    if !through_self && file.bindings().hides(name, at) {
        return WrittenProperty::Unknown;
    }
    let Some(owner) = enclosing_type(file, at) else { return WrittenProperty::Unknown };
    let type_name = file.decls[owner].name.as_deref();
    let found = file.decls.iter().position(|decl| {
        decl.name.as_deref() == Some(name)
            && decl.context == Context::TypeBody
            && decl.kind.is_property()
            && decl.parent.is_some_and(|parent| {
                parent == owner || type_name.is_some() && file.decls[parent].name.as_deref() == type_name
            })
    });
    match found {
        Some(property) => WrittenProperty::Here(property),
        None => type_path_of(file, owner).map_or(WrittenProperty::Unknown, WrittenProperty::Member),
    }
}

pub(crate) fn holds_view_state(property: &crate::syntax::Decl) -> bool {
    property.has_attribute("@State") || property.has_attribute("@Binding")
}

pub(crate) fn held_type(file: &SourceFile, property: &crate::syntax::Decl) -> Option<String> {
    if let Some(annotation) = &property.type_annotation {
        return Some(annotation.trim_end_matches(['?', '!']).to_string());
    }
    if let Some(attribute) = property.attributes.iter().find(|attribute| attribute.name == "@Environment")
        && let Some(held) = environment_attribute_type(file, attribute)
    {
        return Some(held);
    }
    let (first, last) = property.value?;
    let tokens: Vec<&str> = file.code_between(first, last).map(|token| file.token_text(token)).collect();
    match tokens[..] {
        [name, "(", ..] if name.chars().next().is_some_and(char::is_uppercase) => Some(name.to_string()),
        _ => None,
    }
}

fn layout_state_write(file: &SourceFile, target: usize) -> Option<Vec<Query>> {
    let (names, root) = written_path(file, target)?;
    let (head, rest) = names.split_first()?;
    let (head, through_self, rest) = if head == "self" {
        let (head, rest) = rest.split_first()?;
        (head, true, rest)
    } else {
        (head, false, rest)
    };
    let nested = !rest.is_empty();
    let at = file.syntax.nodes[root].start as usize;
    let property = match written_property(file, at, head, through_self) {
        WrittenProperty::Here(property) => &file.decls[property],
        WrittenProperty::Member(owner) => {
            return Some(vec![Query::Not(Box::new(Query::ViewStateWrite(owner, head.clone(), nested)))]);
        }
        WrittenProperty::Unknown => return None,
    };
    let state = holds_view_state(property);
    match (nested, held_type(file, property)) {
        (false, _) | (true, None) => state.then(Vec::new),
        (true, Some(held)) if state => Some(vec![Query::PlainClass(held)]),
        (true, Some(held)) => Some(vec![Query::Not(Box::new(Query::ObservableType(held)))]),
    }
}

fn called_member(file: &SourceFile, call: usize) -> Option<(&str, bool, usize)> {
    let callee = file.syntax.children(call).first()?;
    match file.code_of(callee) {
        [name] => Some((file.code_text(*name), false, callee)),
        [receiver, dot, name] if file.code_text(*receiver) == "self" && file.code_text(*dot) == "." => {
            Some((file.code_text(*name), true, callee))
        }
        _ => None,
    }
}

fn function_state_write(file: &SourceFile, call: usize) -> Option<(String, String, Vec<String>, Vec<Query>)> {
    let syntax = &file.syntax;
    let (name, through_self, callee) = called_member(file, call)?;
    let at = syntax.nodes[callee].start as usize;
    let owner = enclosing_type(file, at)?;
    let type_name = file.decls[owner].name.as_deref();
    let mut declared = file.decls.iter().enumerate().filter(|(_, decl)| {
        decl.kind == SourceDeclKind::Func
            && decl.name.as_deref() == Some(name)
            && decl.context == Context::TypeBody
            && decl.parent.is_some_and(|parent| {
                parent == owner || type_name.is_some() && file.decls[parent].name.as_deref() == type_name
            })
    });
    let (function, _) = declared.next()?;
    if declared.next().is_some() {
        return None;
    }
    if !through_self {
        let shadowed = file.bindings().parameter_of(name, at).is_some()
            || file.bindings().declared_by(name, at).is_some_and(|found| found != function);
        if shadowed {
            return None;
        }
    }
    let start = file.decl_start(&file.decls[function]);
    let node =
        syntax.of_kind(NodeKind::Decl(DeclKind::Func)).find(|&node| syntax.nodes[node].start as usize == start)?;
    let body = syntax.children(node).into_iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock)?;
    syntax.of_kind_within(NodeKind::SequenceExpr, body).find_map(|sequence| {
        let [target, operator] = syntax.children(sequence).first_chunk()?;
        if !is_assignment(file, operator) || !within_action(file, sequence, body) {
            return None;
        }
        let queries = layout_state_write(file, target)?;
        let (path, _) = written_path(file, target)?;
        let relevant = RelevantLayoutNames::for_scope(file, body, &path);
        if guarded_by_comparison(file, sequence, body, &relevant) {
            return None;
        }
        let written: String = node_text(file, target).chars().filter(|c| !c.is_whitespace()).collect();
        Some((name.to_string(), written, path, queries))
    })
}

pub(super) struct GuardedLayoutWrite;

impl Norm for GuardedLayoutWrite {
    norm_meta! {
        id: "guarded-layout-write",
        group: Lint,
        scan_needs: crate::module::ScanNeeds::LAYOUT_WRITES,
        description: "In the action of `onGeometryChange(for:of:action:)`, test whether the change is bigger than a threshold before writing a `@State`, `@Binding` or observable property; a view's geometry can change often, and Apple advises this test to reduce how often the write updates the views that depend on it",
        known_problems: &[
            "A write is reported when the action assigns to a `@State` or `@Binding` property, or to a property of an observable object held in a property, directly, through a key path, or in a function of the same type that the action calls; a function, closure or mutating method of a type the run has no declaration for is not followed.",
        ],
        references: &[
            "https://developer.apple.com/documentation/xcode/understanding-and-improving-swiftui-performance",
            "https://developer.apple.com/documentation/swiftui/view/ongeometrychange(for:of:action:)",
        ],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains(LAYOUT_CALLBACK) {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(action) = layout_callback(file, call) else { continue };
            for sequence in syntax.of_kind_within(NodeKind::SequenceExpr, action) {
                let parts = syntax.children(sequence);
                let Some([target, operator]) = parts.first_chunk() else { continue };
                if !is_assignment(file, operator) || !within_action(file, sequence, action) {
                    continue;
                }
                let Some(queries) = layout_state_write(file, target) else { continue };
                let path = written_path(file, target).map_or_else(Vec::new, |(names, _)| names);
                let relevant = RelevantLayoutNames::for_scope(file, action, &path);
                if guarded_by_comparison(file, sequence, action, &relevant) {
                    continue;
                }
                let written: String = node_text(file, target).chars().filter(|c| !c.is_whitespace()).collect();
                let (start, end) = (syntax.nodes[sequence].start as usize, syntax.nodes[sequence].end as usize);
                reporter.report(
                    start,
                    end,
                    format!(
                        "Test whether the change is bigger than a threshold before writing `{written}` from `onGeometryChange`; a view's geometry can change often, and each write updates the views that depend on it."
                    ),
                );
                reporter.unless(Query::DeclaresMember(LAYOUT_CALLBACK));
                for query in queries {
                    reporter.unless(query);
                }
            }
            for called in syntax.of_kind_within(NodeKind::FunctionCallExpr, action) {
                if !within_action(file, called, action) {
                    continue;
                }
                let Some((name, written, path, queries)) = function_state_write(file, called) else { continue };
                let relevant = RelevantLayoutNames::for_scope(file, action, &path);
                if guarded_by_comparison(file, called, action, &relevant) {
                    continue;
                }
                let (start, end) = (syntax.nodes[called].start as usize, syntax.nodes[called].end as usize);
                reporter.report(
                    start,
                    end,
                    format!(
                        "Test whether the change is bigger than a threshold before calling `{name}` from `onGeometryChange`, which writes `{written}`; a view's geometry can change often, and each write updates the views that depend on it."
                    ),
                );
                reporter.unless(Query::DeclaresMember(LAYOUT_CALLBACK));
                for query in queries {
                    reporter.unless(query);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      if abs(newWidth - width) > 1 { width = newWidth }\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      guard newWidth != width else { return }\n      width = newWidth\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      update(newWidth)\n    }\n  }\n  func update(_ value: CGFloat) {}\n}",
                "import SwiftUI\n\nstruct Panel: View {\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      var latest: CGFloat = 0\n      latest = newWidth\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onTapGesture { width = 1 }\n  }\n}",
                "import SwiftUI\n\nstruct Panel: View {\n  @Binding var size: CGSize\n  var body: some View {\n    Color.clear.onPreferenceChange(SizeKey.self) { value in\n      size = value\n    }\n  }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      width = newWidth\n      ^^^^^^^^^^^^^^^^\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Panel: View {\n  @Binding var size: CGSize\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGSize.self) { $0.size } action: { value in\n      self.size = value\n      ^^^^^^^^^^^^^^^^^\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      DispatchQueue.main.async { width = newWidth }\n                                 ^^^^^^^^^^^^^^^^\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

const VOLATILE_ID_NEEDLES: [&str; 7] =
    ["UUID", "Date", "random", "arc4random", "CFAbsoluteTimeGetCurrent", "CACurrentMediaTime", "globallyUniqueString"];

const RANDOM_INT_AND_FLOAT_TYPES: [(&str, &str); 15] = [
    ("Int", "Swift"),
    ("UInt", "Swift"),
    ("Int8", "Swift"),
    ("Int16", "Swift"),
    ("Int32", "Swift"),
    ("Int64", "Swift"),
    ("UInt8", "Swift"),
    ("UInt16", "Swift"),
    ("UInt32", "Swift"),
    ("UInt64", "Swift"),
    ("Double", "Swift"),
    ("Float", "Swift"),
    ("Float16", "Swift"),
    ("Float80", "Swift"),
    ("TimeInterval", "Foundation"),
];

const VOLATILE_ZERO_ARG_FUNCTIONS: [(&str, &str); 3] =
    [("arc4random", "Darwin"), ("CFAbsoluteTimeGetCurrent", "CoreFoundation"), ("CACurrentMediaTime", "QuartzCore")];

#[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
fn has_volatile_id_needle(text: &str) -> bool {
    VOLATILE_ID_NEEDLES.iter().any(|needle| text.contains(needle))
}

#[derive(Clone, Copy)]
enum VolatileKind {
    Uuid(&'static str),
    Date(&'static str),
    Other(&'static str),
}

impl VolatileKind {
    fn root(self) -> &'static str {
        match self {
            Self::Uuid(root) | Self::Date(root) | Self::Other(root) => root,
        }
    }
}

fn unwrap_parens(file: &SourceFile, mut node: usize) -> usize {
    let syntax = &file.syntax;
    while syntax.kind(node) == NodeKind::TupleExpr {
        let children: Vec<usize> = syntax.children(node).into_iter().collect();
        let [only] = children[..] else { break };
        if syntax.kind(only) == NodeKind::LabeledExpr {
            if argument_label(file, only).is_some() {
                break;
            }
            let Some(inner) = argument_value(file, only) else { break };
            node = inner;
        } else {
            node = only;
        }
    }
    node
}

fn unshadowed_framework_name(
    file: &SourceFile,
    node: usize,
    name: &'static str,
    module: &'static str,
) -> Option<&'static str> {
    let (_, root) = framework_type_name(file, node, name, module)?;
    (!generic_shadows(file, node, root)).then_some(root)
}

fn volatile_random_call(file: &SourceFile, callee: usize, arguments: usize) -> Option<VolatileKind> {
    let syntax = &file.syntax;
    if syntax.kind(callee) != NodeKind::MemberAccessExpr
        || super::nodes::accessed_member(file, callee) != Some("random")
    {
        return None;
    }
    let base = syntax.children(callee).first()?;
    let args: Vec<usize> =
        syntax.children(arguments).into_iter().filter(|&c| syntax.kind(c) == NodeKind::LabeledExpr).collect();
    let labels: Vec<Option<&str>> = args.iter().map(|&arg| argument_label(file, arg)).collect();
    if matches!(labels[..], [] | [Some("using")]) {
        return unshadowed_framework_name(file, base, "Bool", "Swift").map(VolatileKind::Other);
    }
    if matches!(labels[..], [Some("in")] | [Some("in"), Some("using")]) {
        if let Some(root) = unshadowed_framework_name(file, base, "CGFloat", "CoreGraphics")
            .or_else(|| unshadowed_framework_name(file, base, "CGFloat", "Foundation"))
        {
            return Some(VolatileKind::Other(root));
        }
        return RANDOM_INT_AND_FLOAT_TYPES
            .iter()
            .find_map(|&(name, module)| unshadowed_framework_name(file, base, name, module))
            .map(VolatileKind::Other);
    }
    None
}

fn volatile_value_kind(file: &SourceFile, node: usize) -> Option<VolatileKind> {
    let syntax = &file.syntax;
    let node = unwrap_parens(file, node);
    match syntax.kind(node) {
        NodeKind::FunctionCallExpr => {
            let [raw_callee, raw_args] = syntax.children(node).first_chunk()?;
            if syntax.kind(raw_args) != NodeKind::ArgumentList {
                return None;
            }
            let arg_count = syntax.children(raw_args).len();
            if arg_count == 0
                && let Some(root) = VOLATILE_ZERO_ARG_FUNCTIONS
                    .iter()
                    .find_map(|&(name, module)| unshadowed_framework_name(file, raw_callee, name, module))
            {
                return Some(VolatileKind::Other(root));
            }
            if arg_count == 1
                && let Some(root) = unshadowed_framework_name(file, raw_callee, "arc4random_uniform", "Darwin")
            {
                return Some(VolatileKind::Other(root));
            }
            if let Some(kind) = volatile_random_call(file, raw_callee, raw_args) {
                return Some(kind);
            }
            let (callee, arguments) = constructor(file, node)?;
            if !syntax.children(arguments).is_empty() {
                return None;
            }
            if let Some(root) = unshadowed_framework_name(file, callee, "UUID", "Foundation")
                .or_else(|| unshadowed_framework_name(file, callee, "NSUUID", "Foundation"))
            {
                return Some(VolatileKind::Uuid(root));
            }
            if let Some(root) = unshadowed_framework_name(file, callee, "Date", "Foundation") {
                return Some(VolatileKind::Date(root));
            }
            None
        }
        NodeKind::MemberAccessExpr => {
            let member = super::nodes::accessed_member(file, node)?;
            let base = syntax.children(node).first()?;
            match member {
                "now" => unshadowed_framework_name(file, base, "Date", "Foundation").map(VolatileKind::Date),
                "globallyUniqueString" => {
                    if syntax.kind(base) == NodeKind::MemberAccessExpr
                        && super::nodes::accessed_member(file, base) == Some("processInfo")
                        && let Some(process_info) = syntax.children(base).first()
                    {
                        unshadowed_framework_name(file, process_info, "ProcessInfo", "Foundation")
                            .map(VolatileKind::Other)
                    } else {
                        None
                    }
                }
                "uuidString" => match volatile_value_kind(file, base) {
                    Some(VolatileKind::Uuid(root)) => Some(VolatileKind::Other(root)),
                    _ => None,
                },
                "timeIntervalSince1970" | "timeIntervalSinceReferenceDate" => match volatile_value_kind(file, base) {
                    Some(VolatileKind::Date(root)) => Some(VolatileKind::Other(root)),
                    _ => None,
                },
                _ => None,
            }
        }
        _ => None,
    }
}

pub(super) struct SwiftUiIdUuid;

impl Norm for SwiftUiIdUuid {
    norm_meta! {
        id: "swiftui-id-uuid",
        group: Safety,
        description: "Avoid passing a value that changes on every evaluation (such as `UUID()`, `Date()`, `Date.now`, `*.random(in:)`, `arc4random()`, `CFAbsoluteTimeGetCurrent()`, or `CACurrentMediaTime()`) to `.id(_:)` inside a SwiftUI `View.body`; generating a fresh ID on every body evaluation destroys and recreates the subtree and resets its `@State`",
        references: &["https://developer.apple.com/documentation/swiftui/view/id(_:)"],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains(".id") || !has_volatile_id_needle(&file.text) {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut index = DeclIndex::new(file);
        let mut calls: Option<Vec<usize>> = None;
        for property in &file.decls {
            if property.kind != SourceDeclKind::Var
                || property.name.as_deref() != Some("body")
                || !property.computed
                || property.is_static()
            {
                continue;
            }
            let Some(owner) = property.parent else { continue };
            let Some(view_root) = index.owner_view_root(file, owner) else { continue };
            let Some((open, close)) = property.body else { continue };
            let calls = calls.get_or_insert_with(|| {
                let mut collected: Vec<_> = syntax.of_kind(NodeKind::FunctionCallExpr).collect();
                collected.sort_unstable_by_key(|&call| syntax.nodes[call].start);
                collected
            });
            let start = file.tokens[open].end();
            let end = file.tokens[close].start();
            for call in function_calls_within(syntax, calls, start, end) {
                let node = &syntax.nodes[call];
                if (node.end as usize) > end {
                    continue;
                }
                if syntax.ancestors(call).any(|ancestor| syntax.kind(ancestor) == NodeKind::Decl(DeclKind::Func)) {
                    continue;
                }
                let parts = syntax.children(call);
                let Some(callee) = parts.first() else { continue };
                if super::nodes::accessed_member(file, callee) != Some("id") {
                    continue;
                }
                let Some(list) = parts.iter().find(|&c| syntax.kind(c) == NodeKind::ArgumentList) else { continue };
                let args: Vec<usize> =
                    syntax.children(list).into_iter().filter(|&c| syntax.kind(c) == NodeKind::LabeledExpr).collect();
                let [arg] = args[..] else { continue };
                if argument_label(file, arg).is_some() {
                    continue;
                }
                let Some(arg_val) = argument_value(file, arg) else { continue };
                let Some(kind) = volatile_value_kind(file, arg_val) else { continue };
                let value_root = kind.root();
                let val_node = syntax.nodes[arg_val];
                reporter.report(
                    val_node.start as usize,
                    val_node.end as usize,
                    "Do not pass a value that changes on every evaluation to `.id(_:)` in `View.body`; use a stable identifier so SwiftUI does not destroy and recreate the view on every update.",
                );
                reporter.unless(Query::Global(view_root.to_string()));
                if value_root != view_root {
                    reporter.unless(Query::Global(value_root.to_string()));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  let itemID: UUID\n  var body: some View {\n    Text(\"Row\").id(itemID)\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  @State private var token = UUID()\n  var body: some View {\n    VStack { Text(\"Row\").id(token) }\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").id(Date.distantPast)\n  }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").id(UUID())\n                   ^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    VStack {\n      Text(\"Row\").id(UUID().uuidString)\n                     ^^^^^^^^^^^^^^^^^\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").id(Date.now)\n                   ^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").id(Int.random(in: 0..<100))\n                   ^^^^^^^^^^^^^^^^^^^^^^^\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn identifiable_type_root(file: &SourceFile, ty: usize) -> Option<&'static str> {
    let mut tokens = file.code_of(ty);
    while let Some((&first, rest)) = tokens.split_first() {
        let text = file.code_text(first);
        if matches!(text, "nonisolated" | "@retroactive" | "@preconcurrency" | "@unchecked") {
            tokens = rest;
        } else if text == "@" {
            tokens = rest.get(1..)?;
        } else {
            break;
        }
    }
    let (token, root) = match *tokens {
        [token] => (token, "Identifiable"),
        [module, dot, token] if unquoted(file.code_text(module)) == "Swift" && file.code_text(dot) == "." => {
            (token, "Swift")
        }
        _ => return None,
    };
    let start = file.code_token(token).start();
    (unquoted(file.code_text(token)) == "Identifiable"
        && !file.bindings().hides(root, start)
        && !generic_shadows(file, ty, root))
    .then_some(root)
}

fn inherited_type_identifiable_root(file: &SourceFile, entry: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    for child in syntax.children(entry) {
        match syntax.kind(child) {
            NodeKind::IdentifierType | NodeKind::MemberType => {
                if let Some(root) = identifiable_type_root(file, child) {
                    return Some(root);
                }
            }
            NodeKind::AttributedType | NodeKind::CompositionType => {
                if let Some(root) = inherited_type_identifiable_root(file, child) {
                    return Some(root);
                }
            }
            _ => {}
        }
    }
    None
}

fn identifiable_types(file: &SourceFile, decl_index: &DeclIndex<'_>) -> HashMap<String, &'static str> {
    let syntax = &file.syntax;
    let declared: HashSet<String> = (0..file.decls.len())
        .filter(|&index| {
            file.decls[index].name.is_some()
                && matches!(
                    file.decls[index].kind,
                    SourceDeclKind::Struct
                        | SourceDeclKind::Enum
                        | SourceDeclKind::Class
                        | SourceDeclKind::Actor
                        | SourceDeclKind::Protocol
                )
        })
        .map(|index| super::qualified_name(file, index))
        .collect();
    let resolve = |scope: &str, written: &str| {
        let mut prefix = scope;
        loop {
            if prefix.is_empty() {
                return written.to_string();
            }
            let candidate = format!("{prefix}.{written}");
            if declared.contains(&candidate) {
                return candidate;
            }
            prefix = prefix.rsplit_once('.').map_or("", |(outer, _)| outer);
        }
    };
    let mut protocol_nodes: HashMap<usize, usize> = HashMap::new();
    for node in syntax.of_kind(NodeKind::Decl(DeclKind::Protocol)) {
        if let Some(first) = decl_at_node(file, node)
            && file.decls[first].kind == SourceDeclKind::Protocol
        {
            protocol_nodes.insert(first, node);
        }
    }
    let mut direct: HashMap<String, &'static str> = HashMap::new();
    let mut inheritors: HashMap<String, Vec<String>> = HashMap::new();
    let mut pending: Vec<(String, &'static str)> = Vec::new();
    for (index, decl) in file.decls.iter().enumerate() {
        if !matches!(
            decl.kind,
            SourceDeclKind::Struct
                | SourceDeclKind::Enum
                | SourceDeclKind::Class
                | SourceDeclKind::Actor
                | SourceDeclKind::Protocol
                | SourceDeclKind::Extension
        ) || decl.name.is_none()
        {
            continue;
        }
        let Some(inherits) = decl.inherits.as_deref() else { continue };
        let name = super::qualified_name(file, index);
        let node = decl_index.syntax_node(index).or_else(|| protocol_nodes.get(&index).copied());
        if let Some(node) = node
            && let Some(clause) =
                syntax.children(node).into_iter().find(|&part| syntax.kind(part) == NodeKind::InheritanceClause)
            && let Some(root) =
                syntax.children(clause).into_iter().find_map(|entry| inherited_type_identifiable_root(file, entry))
        {
            if direct.insert(name.clone(), root).is_none() {
                pending.push((name.clone(), root));
            }
            continue;
        }
        for inherited in super::bugs::inherited_names(inherits) {
            if matches!(inherited, "Identifiable") {
                continue;
            }
            inheritors.entry(resolve(&name, inherited)).or_default().push(name.clone());
        }
    }
    let mut resolved_map = direct;
    while let Some((name, root)) = pending.pop() {
        if let Some(children) = inheritors.get(name.as_str()) {
            for child in children {
                if resolved_map.insert(child.clone(), root).is_none() {
                    pending.push((child.clone(), root));
                }
            }
        }
    }
    resolved_map
}

fn accessor_is_getter(file: &SourceFile, accessor: usize) -> bool {
    let tokens = file.code_of(accessor);
    let mut i = 0;
    while i < tokens.len() {
        let token = file.code_token(tokens[i]);
        let text = token.text(&file.text);
        if token.kind == crate::syntax::TokenKind::Attribute {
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

fn getter_block(file: &SourceFile, var_node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let find_block = |parent: usize| {
        syntax
            .children(parent)
            .into_iter()
            .find(|&child| matches!(syntax.kind(child), NodeKind::AccessorBlock | NodeKind::CodeBlock))
    };
    let block = find_block(var_node).or_else(|| {
        syntax
            .children(var_node)
            .into_iter()
            .filter(|&child| syntax.kind(child) == NodeKind::PatternBinding)
            .find_map(find_block)
    })?;
    let mut accessors =
        syntax.children(block).into_iter().filter(|&child| syntax.kind(child) == NodeKind::Accessor).peekable();
    if accessors.peek().is_none() {
        return syntax
            .children(block)
            .into_iter()
            .find(|&child| syntax.kind(child) == NodeKind::CodeBlock)
            .or(Some(block));
    }
    for accessor in accessors {
        if accessor_is_getter(file, accessor) {
            return syntax.children(accessor).into_iter().find(|&child| syntax.kind(child) == NodeKind::CodeBlock);
        }
    }
    None
}

fn collect_returns_in_stmt(file: &SourceFile, stmt: usize, out: &mut Vec<usize>) {
    let syntax = &file.syntax;
    match syntax.kind(stmt) {
        NodeKind::ReturnStmt => {
            if let Some(expr) = syntax.children(stmt).first() {
                out.push(expr);
            }
        }
        NodeKind::IfExpr | NodeKind::ElseClause => {
            for child in syntax.children(stmt) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock => {
                        for inner in block_statements(file, child) {
                            collect_returns_in_stmt(file, inner, out);
                        }
                    }
                    NodeKind::IfExpr | NodeKind::ElseClause => collect_returns_in_stmt(file, child, out),
                    _ => {}
                }
            }
        }
        NodeKind::SwitchExpr => {
            for child in syntax.children(stmt) {
                if syntax.kind(child) == NodeKind::SwitchCase {
                    for inner in block_statements(file, child) {
                        collect_returns_in_stmt(file, inner, out);
                    }
                }
            }
        }
        NodeKind::GuardStmt | NodeKind::DoStmt | NodeKind::ForStmt | NodeKind::WhileStmt | NodeKind::RepeatStmt => {
            for child in syntax.children(stmt) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock | NodeKind::CatchClause => {
                        for inner in block_statements(file, child) {
                            collect_returns_in_stmt(file, inner, out);
                        }
                    }
                    NodeKind::ElseClause => collect_returns_in_stmt(file, child, out),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn collect_block_outcomes(file: &SourceFile, block: usize, out: &mut Vec<usize>) {
    let syntax = &file.syntax;
    let statements: Vec<usize> = block_statements(file, block).collect();
    let Some((&last, rest)) = statements.split_last() else { return };
    for &stmt in rest {
        collect_returns_in_stmt(file, stmt, out);
    }
    match syntax.kind(last) {
        NodeKind::ReturnStmt => {
            if let Some(expr) = syntax.children(last).first() {
                out.push(expr);
            }
        }
        NodeKind::IfExpr => {
            for child in syntax.children(last) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock => collect_block_outcomes(file, child, out),
                    NodeKind::IfExpr | NodeKind::ElseClause => collect_else_outcomes(file, child, out),
                    _ => {}
                }
            }
        }
        NodeKind::SwitchExpr => {
            for child in syntax.children(last) {
                if syntax.kind(child) == NodeKind::SwitchCase {
                    collect_block_outcomes(file, child, out);
                }
            }
        }
        NodeKind::GuardStmt | NodeKind::DoStmt | NodeKind::ForStmt | NodeKind::WhileStmt | NodeKind::RepeatStmt => {
            collect_returns_in_stmt(file, last, out);
        }
        _ => out.push(last),
    }
}

fn collect_else_outcomes(file: &SourceFile, node: usize, out: &mut Vec<usize>) {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::ElseClause => {
            for child in syntax.children(node) {
                collect_else_outcomes(file, child, out);
            }
        }
        NodeKind::CodeBlock => collect_block_outcomes(file, node, out),
        NodeKind::IfExpr => {
            for child in syntax.children(node) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock => collect_block_outcomes(file, child, out),
                    NodeKind::IfExpr | NodeKind::ElseClause => collect_else_outcomes(file, child, out),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

pub(super) struct UnstableIdentifiableId;

impl Norm for UnstableIdentifiableId {
    norm_meta! {
        id: "unstable-identifiable-id",
        group: Safety,
        description: "Avoid returning a fresh value (such as `UUID()`, `Date()`, `Date.now`, `*.random(in:)`, `arc4random()`, `CFAbsoluteTimeGetCurrent()`, or `CACurrentMediaTime()`) from a computed `id` property on an `Identifiable` type; SwiftUI reads `id` repeatedly to track identity, so a changing value breaks animations, diffing, and view state",
        references: &[
            "https://developer.apple.com/documentation/swift/identifiable/id-swift.property",
            "https://developer.apple.com/videos/play/wwdc2021/10022/",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("Identifiable") || !file.text.contains("id") || !has_volatile_id_needle(&file.text) {
            return Ok(());
        }
        let decl_index = DeclIndex::new(file);
        let conforming = identifiable_types(file, &decl_index);
        if conforming.is_empty() {
            return Ok(());
        }
        for (index, property) in file.decls.iter().enumerate() {
            if property.kind != SourceDeclKind::Var
                || property.name.as_deref() != Some("id")
                || !property.computed
                || property.is_static()
                || property.has_modifier("lazy")
                || property.context != Context::TypeBody
            {
                continue;
            }
            let Some(owner) = property.parent else { continue };
            if !matches!(
                file.decls[owner].kind,
                SourceDeclKind::Struct
                    | SourceDeclKind::Class
                    | SourceDeclKind::Enum
                    | SourceDeclKind::Actor
                    | SourceDeclKind::Extension
            ) {
                continue;
            }
            let owner_name = super::qualified_name(file, owner);
            let Some(&identifiable_root) = conforming.get(owner_name.as_str()) else { continue };
            let Some(var_node) = decl_index.syntax_node(index) else { continue };
            let Some(block) = getter_block(file, var_node) else { continue };
            let mut outcomes = Vec::new();
            collect_block_outcomes(file, block, &mut outcomes);
            if outcomes.is_empty() {
                continue;
            }
            let mut roots: Vec<&'static str> = Vec::new();
            let mut all_unstable = true;
            for &expr in &outcomes {
                if let Some(kind) = volatile_value_kind(file, expr) {
                    let root = kind.root();
                    if !roots.contains(&root) {
                        roots.push(root);
                    }
                } else {
                    all_unstable = false;
                    break;
                }
            }
            if !all_unstable {
                continue;
            }
            let span = file.syntax.nodes[outcomes[0]];
            reporter.report(
                span.start as usize,
                span.end as usize,
                "Store a stable identifier instead of generating a fresh value in a computed `Identifiable.id`; reading `id` repeatedly will return different values and break SwiftUI identity.",
            );
            reporter.unless(Query::Global(identifiable_root.to_string()));
            for root in roots {
                if root != identifiable_root {
                    reporter.unless(Query::Global(root.to_string()));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct Item: Identifiable {\n  let id = UUID()\n  let name: String\n}",
                "struct Item: Identifiable {\n  let name: String\n  var id: String { name }\n}",
            ]),
            invalid: strings(&[
                "struct Item: Identifiable {\n  var id: UUID { UUID() }\n                 ^^^^^^\n}",
                "struct Item: Identifiable {\n  var id: Date { Date.now }\n                 ^^^^^^^^\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct RedundantMainActorOnView;

impl Norm for RedundantMainActorOnView {
    norm_meta! {
        id: "redundant-main-actor-on-view",
        group: Concurrency,
        known_problems: &[
            "The `View` protocol isolates its conformers to the main actor in the SDKs of Xcode 16 and later (iOS 18, macOS 15); with an older SDK only `body` is isolated, so removing `@MainActor` there changes the isolation of the type's other members. regula does not read which SDK the project builds with, so the fix is unsafe.",
        ],
        description: "Omit `@MainActor` when a type declares its SwiftUI `View` conformance in its own inheritance clause. That conformance already isolates the type to the main actor",
        references: &["https://developer.apple.com/documentation/swiftui/view"],
        source: Community,
        on_by_default: true,
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("@MainActor") || !file.text.contains("View") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for attribute in syntax.of_kind(NodeKind::Attribute) {
            let [token] = *file.code_of(attribute) else { continue };
            if file.code_text(token) != "@MainActor" {
                continue;
            }
            let Some(declaration) = syntax.parent(attribute) else { continue };
            if !matches!(
                syntax.kind(declaration),
                NodeKind::Decl(DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor)
            ) {
                continue;
            }
            let span = file.code_token(token);
            if file.bindings().hides("MainActor", span.start()) || generic_shadows(file, declaration, "MainActor") {
                continue;
            }
            let Some(root) = view_conformance(file, declaration) else { continue };
            let edit = removal_of(file, token as usize);
            let fix = if has_comment_between(file, edit.start, edit.end) { Vec::new() } else { vec![edit] };
            reporter.report_with_fix(
                span.start(),
                span.end(),
                "Remove `@MainActor`; the SwiftUI `View` conformance already isolates this type to the main actor.",
                fix,
            );
            reporter.unless(Query::Global(root.to_string()));
            reporter.unless(Query::Global("MainActor".to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}",
                "import SwiftUI\n\n@MainActor struct Row {}\n\nextension Row: View {\n  var body: some View { Text(\"Row\") }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\n@MainActor\n^^^^^^^^^^\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}",
                "import SwiftUI\n\n@MainActor struct Row: SwiftUI.View {\n^^^^^^^^^^\n  var body: some View { Text(\"Row\") }\n}",
            ]),
            fixed: vec![
                (
                    "import SwiftUI\n\n@MainActor\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                    "import SwiftUI\n\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                ),
                (
                    "import SwiftUI\n\n@MainActor struct Row: SwiftUI.View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                    "import SwiftUI\n\nstruct Row: SwiftUI.View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

fn modifier_call(file: &SourceFile, call: usize) -> Option<(usize, usize)> {
    let syntax = &file.syntax;
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let member = syntax.children(call).first()?;
    if syntax.kind(member) != NodeKind::MemberAccessExpr {
        return None;
    }
    let [receiver] = syntax.children(member).exact()?;
    let [.., dot, name] = *file.code_of(member) else { return None };
    (file.code_text(dot) == ".").then_some((receiver, name as usize))
}

fn call_name(file: &SourceFile, call: usize, name: &'static str) -> Option<(usize, &'static str)> {
    let syntax = &file.syntax;
    let mut callee = syntax.children(call).first()?;
    if syntax.kind(callee) == NodeKind::MemberAccessExpr
        && last_code_token(file, callee).is_some_and(|token| unquoted(file.token_text(token)) == "init")
    {
        callee = syntax.children(callee).first()?;
    }
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        callee = syntax.children(callee).first()?;
    }
    swiftui_name(file, callee, name)
}

fn argument_label(file: &SourceFile, argument: usize) -> Option<&str> {
    let [label, colon, ..] = code_slice(file, argument) else { return None };
    (file.code_text(*colon) == ":").then(|| unquoted(file.code_text(*label)))
}

fn argument_value(file: &SourceFile, argument: usize) -> Option<usize> {
    file.syntax.children(argument).last()
}

fn closure_argument(file: &SourceFile, argument: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax.children(argument).into_iter().find_map(|child| {
        let unwrapped = unwrap_grouped_expr(file, child);
        (syntax.kind(unwrapped) == NodeKind::ClosureExpr).then_some(unwrapped)
    })
}

fn call_arguments(file: &SourceFile, call: usize) -> Option<usize> {
    file.syntax.children(call).into_iter().find(|&child| file.syntax.kind(child) == NodeKind::ArgumentList)
}

fn has_argument_label(file: &SourceFile, call: usize, label: &str) -> bool {
    call_arguments(file, call).is_some_and(|arguments| {
        file.syntax.children(arguments).into_iter().any(|argument| argument_label(file, argument) == Some(label))
    })
}

fn labeled_closure(file: &SourceFile, call: usize, label: &str, legacy_arguments: &[&str]) -> Option<usize> {
    let syntax = &file.syntax;
    if let Some(arguments) = call_arguments(file, call)
        && let Some(closure) = syntax.children(arguments).into_iter().find_map(|argument| {
            (argument_label(file, argument) == Some(label)).then(|| closure_argument(file, argument)).flatten()
        })
    {
        return Some(closure);
    }
    let children = syntax.children(call);
    if let Some(closure) = children.into_iter().find_map(|child| {
        (syntax.kind(child) == NodeKind::TrailingClosure && argument_label(file, child) == Some(label))
            .then(|| closure_argument(file, child))
            .flatten()
    }) {
        return Some(closure);
    }
    if legacy_arguments.iter().any(|&required| has_argument_label(file, call, required)) {
        return children.into_iter().find(|&child| syntax.kind(child) == NodeKind::ClosureExpr);
    }
    None
}

fn unlabeled_string(file: &SourceFile, argument: usize) -> Option<usize> {
    let value = unwrap_grouped_expr(file, argument_value(file, argument)?);
    (argument_label(file, argument).is_none() && file.syntax.kind(value) == NodeKind::StringLiteralExpr)
        .then_some(value)
}

fn grouped_expression(file: &SourceFile, tuple: usize) -> Option<usize> {
    let syntax = &file.syntax;
    if syntax.kind(tuple) != NodeKind::TupleExpr {
        return None;
    }
    let [item] = syntax.children(tuple).exact()?;
    let [value] = syntax.children(item).exact()?;
    let [_, inner @ .., _] = file.code_of(tuple) else { return None };
    (inner == file.code_of(value)).then_some(value)
}

const DEPRECATED_SWIFTUI_APIS: [&str; 4] = ["foregroundColor", "cornerRadius", "NavigationView", "onChange"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeprecatedSwiftUiApi {
    ForegroundColor,
    CornerRadius,
    NavigationView,
    OnChange,
}

impl DeprecatedSwiftUiApi {
    fn named(name: &str) -> Option<Self> {
        match name {
            "foregroundColor" => Some(Self::ForegroundColor),
            "cornerRadius" => Some(Self::CornerRadius),
            "NavigationView" => Some(Self::NavigationView),
            "onChange" => Some(Self::OnChange),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::ForegroundColor => "foregroundColor",
            Self::CornerRadius => "cornerRadius",
            Self::NavigationView => "NavigationView",
            Self::OnChange => "onChange",
        }
    }

    const fn introduced(self) -> Introduced {
        match self {
            Self::ForegroundColor => {
                Introduced::new(Version::new(12, 0), Version::new(15, 0), Version::new(15, 0), Version::new(8, 0))
                    .with_platform(Family::Catalyst, Version::new(15, 0))
            }
            Self::CornerRadius => {
                Introduced::new(Version::new(10, 15), Version::new(13, 0), Version::new(13, 0), Version::new(6, 0))
                    .with_platform(Family::Catalyst, Version::new(13, 0))
            }
            Self::NavigationView => {
                Introduced::new(Version::new(13, 0), Version::new(16, 0), Version::new(16, 0), Version::new(9, 0))
                    .with_platform(Family::Catalyst, Version::new(16, 0))
            }
            Self::OnChange => {
                Introduced::new(Version::new(14, 0), Version::new(17, 0), Version::new(17, 0), Version::new(10, 0))
                    .with_platform(Family::Catalyst, Version::new(17, 0))
            }
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::ForegroundColor => "Use `foregroundStyle(_:)` instead of `foregroundColor(_:)`.",
            Self::CornerRadius => "Use `clipShape(RoundedRectangle(cornerRadius: ...))` instead of `cornerRadius(_:)`.",
            Self::NavigationView => {
                "Use `NavigationStack` for stack navigation or `NavigationSplitView` for column navigation instead of `NavigationView`."
            }
            Self::OnChange => {
                "Use the zero- or two-parameter `onChange(of:initial:_:)` closure instead of the deprecated one-parameter form."
            }
        }
    }
}

fn imports_swiftui(file: &SourceFile) -> bool {
    file.decls.iter().any(|decl| {
        decl.kind == SourceDeclKind::Import
            && decl.name.as_deref().is_some_and(|name| name.split('.').next() == Some("SwiftUI"))
    })
}

fn qualified_swiftui(file: &SourceFile, node: usize) -> bool {
    let [module, dot, ..] = code_slice(file, node) else { return false };
    unquoted(file.code_text(*module)) == "SwiftUI" && file.code_text(*dot) == "."
}

fn swiftui_root(file: &SourceFile, root: &str) -> bool {
    root == "SwiftUI" || imports_swiftui(file)
}

fn closure_parameter_count(file: &SourceFile, closure: usize) -> usize {
    let syntax = &file.syntax;
    syntax
        .children(closure)
        .into_iter()
        .find(|&part| syntax.kind(part) == NodeKind::ClosureSignature)
        .and_then(|signature| {
            syntax.children(signature).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureParameterClause)
        })
        .map_or(0, |parameters| closure_parameters(file, parameters).len())
}

fn deprecated_on_change(file: &SourceFile, call: usize) -> bool {
    if has_argument_label(file, call, "initial") {
        return false;
    }
    if has_argument_label(file, call, "perform") {
        return true;
    }
    let syntax = &file.syntax;
    let Some(closure) = syntax.children(call).into_iter().find_map(|child| match syntax.kind(child) {
        NodeKind::ClosureExpr => Some(child),
        NodeKind::TrailingClosure => closure_argument(file, child),
        _ => None,
    }) else {
        return false;
    };
    let has_parameter_list =
        syntax.children(closure).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureSignature).is_some_and(
            |signature| {
                syntax.children(signature).into_iter().any(|part| syntax.kind(part) == NodeKind::ClosureParameterClause)
            },
        );
    if has_parameter_list {
        return closure_parameter_count(file, closure) == 1;
    }
    let uses_shorthand = |name| {
        syntax.of_kind_within(NodeKind::DeclReferenceExpr, closure).any(|reference| {
            !syntax
                .ancestors(reference)
                .take_while(|&ancestor| ancestor != closure)
                .any(|ancestor| syntax.kind(ancestor) == NodeKind::ClosureExpr)
                && node_text(file, reference) == name
        })
    };
    uses_shorthand("$0") && !uses_shorthand("$1")
}

fn shadows_member(file: &SourceFile, name: &str, at: usize) -> bool {
    file.bindings().declared_by(name, at).is_some_and(|index| file.decls[index].context == Context::TypeBody)
}

fn report_deprecated_swiftui_api(reporter: &mut Reporter, file: &SourceFile, token: usize, api: DeprecatedSwiftUiApi) {
    let token = &file.tokens[token];
    reporter.report(token.start(), token.end(), api.message());
    reporter.unless(Query::NotDeployedFrom(api.introduced()));
}

pub(super) struct DeprecatedSwiftUiApiNorm;

impl Norm for DeprecatedSwiftUiApiNorm {
    norm_meta! {
        id: "deprecated-swiftui-api",
        example_target: crate::norm::ExampleTarget { deployed: true, ..crate::norm::ExampleTarget::PLAIN },
        group: Idioms,
        description: "Use supported SwiftUI replacements for deprecated APIs when the replacement is available on every deployment target in the file (option: apis)",
        references: &[
            "https://developer.apple.com/documentation/swiftui/view/foregroundcolor(_:)",
            "https://developer.apple.com/documentation/swiftui/view/cornerradius(_:antialiased:)",
            "https://developer.apple.com/documentation/swiftui/navigationview",
            "https://developer.apple.com/documentation/swiftui/view/onchange(of:perform:)",
            "https://developer.apple.com/documentation/swiftui/migrating-to-new-navigation-types",
        ],
        source: Community,
        on_by_default: true,
        options: &[crate::norm::OptionSpec::strings("apis", &DEPRECATED_SWIFTUI_APIS)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let selected = options.strings("apis", &DEPRECATED_SWIFTUI_APIS);
        if selected.is_empty() {
            return Ok(());
        }
        let imports_swiftui = imports_swiftui(file);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if (!imports_swiftui && !file.text.contains("SwiftUI")) || !selected.iter().any(|name| file.text.contains(name))
        {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut reported = HashSet::new();
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            if let Some((receiver, token)) = modifier_call(file, call) {
                let name = unquoted(file.token_text(token));
                let Some(
                    api @ (DeprecatedSwiftUiApi::ForegroundColor
                    | DeprecatedSwiftUiApi::CornerRadius
                    | DeprecatedSwiftUiApi::OnChange),
                ) = DeprecatedSwiftUiApi::named(name)
                else {
                    continue;
                };
                if !selected.contains(&api.name())
                    || !(imports_swiftui || qualified_swiftui(file, receiver))
                    || shadows_member(file, name, file.tokens[token].start())
                    || api == DeprecatedSwiftUiApi::OnChange && !deprecated_on_change(file, call)
                    || !reported.insert(token)
                {
                    continue;
                }
                report_deprecated_swiftui_api(reporter, file, token, api);
                continue;
            }
            let Some((token, root)) = [
                DeprecatedSwiftUiApi::ForegroundColor,
                DeprecatedSwiftUiApi::CornerRadius,
                DeprecatedSwiftUiApi::OnChange,
            ]
            .into_iter()
            .filter(|api| selected.contains(&api.name()))
            .find_map(|api| call_name(file, call, api.name())) else {
                continue;
            };
            let Some(api) = DeprecatedSwiftUiApi::named(unquoted(file.token_text(token))) else { continue };
            if !swiftui_root(file, root)
                || api == DeprecatedSwiftUiApi::OnChange && !deprecated_on_change(file, call)
                || !reported.insert(token)
            {
                continue;
            }
            report_deprecated_swiftui_api(reporter, file, token, api);
            reporter.unless(Query::Global(root.to_string()));
        }

        if !selected.contains(&DeprecatedSwiftUiApi::NavigationView.name()) {
            return Ok(());
        }
        let types = syntax.of_kind(NodeKind::IdentifierType).chain(syntax.of_kind(NodeKind::MemberType));
        for node in types {
            let Some((token, root)) = swiftui_name(file, node, "NavigationView") else { continue };
            if !swiftui_root(file, root) || !reported.insert(token) {
                continue;
            }
            report_deprecated_swiftui_api(reporter, file, token, DeprecatedSwiftUiApi::NavigationView);
            reporter.unless(Query::Global(root.to_string()));
        }
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((token, root)) = call_name(file, call, "NavigationView") else { continue };
            if !swiftui_root(file, root) || !reported.insert(token) {
                continue;
            }
            report_deprecated_swiftui_api(reporter, file, token, DeprecatedSwiftUiApi::NavigationView);
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nlet colored = Text(\"Hello\").foregroundStyle(.red)\nlet rounded = Text(\"Card\").clipShape(RoundedRectangle(cornerRadius: 12))\nlet navigation = NavigationStack { Text(\"Home\") }",
                "import SwiftUI\n\nview.onChange(of: value) { oldValue, newValue in print(oldValue, newValue) }\nview.onChange(of: value, initial: true) { print(value) }",
                "let view = SwiftUI.Text(\"Hello\").foregroundStyle(.red)\nlet navigation = SwiftUI.NavigationStack { SwiftUI.Text(\"Home\") }",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nlet colored = Text(\"Hello\").foregroundColor(.red)",
                "import SwiftUI\n\nlet navigation = NavigationView { Text(\"Home\") }",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct SwiftUiTextBundle;

impl Norm for SwiftUiTextBundle {
    norm_meta! {
        id: "swiftui-text-bundle",
        example_target: crate::norm::ExampleTarget { localized_package: true, ..crate::norm::ExampleTarget::PLAIN },
        group: Safety,
        description: "Load SwiftUI titles from the target’s resource bundle in Swift packages that declare a default localization. Title literals in `Text`, `Label`, and `Button` otherwise look up translations in the main bundle; a title with no letter, such as `\"•\"` or `\"42\"`, has nothing to translate and is left alone",
        references: &[
            "https://developer.apple.com/documentation/swiftui/text/init(_:tablename:bundle:comment:)",
            "https://developer.apple.com/documentation/swiftui/label/init(title:icon:)",
            "https://developer.apple.com/documentation/swiftui/button/init(action:label:)",
        ],
        source: Community,
        on_by_default: true,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let imports_swiftui = imports_swiftui(file);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !imports_swiftui && !file.text.contains("SwiftUI") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((callee, arguments)) = constructor(file, call) else { continue };
            let Some(token) = last_code_token(file, callee) else { continue };
            let (name, message) = match unquoted(file.token_text(token)) {
                "Text" => ("Text", "Pass `bundle: .module` to `Text` to load translations from this package."),
                "Label" => (
                    "Label",
                    "Use `Text(..., bundle: .module)` in the `Label` title closure to load translations from this package.",
                ),
                "Button" => (
                    "Button",
                    "Use `Text(..., bundle: .module)` in the `Button` label closure to load translations from this package.",
                ),
                _ => continue,
            };
            let Some((token, root)) = swiftui_name(file, callee, name) else { continue };
            if !imports_swiftui && root != "SwiftUI" {
                continue;
            }
            let arguments = syntax.children(arguments);
            let Some(title) = arguments.first().and_then(|argument| unlabeled_string(file, argument)) else {
                continue;
            };
            let wording = node_text(file, title).trim_matches('#');
            if !wording.chars().any(char::is_alphabetic)
                || arguments.iter().any(|argument| argument_label(file, argument) == Some("bundle"))
            {
                continue;
            }
            let token = &file.tokens[token];
            reporter.report(token.start(), token.end(), message);
            reporter.unless(Query::NotLocalizedPackageTarget);
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nlet title = Text(\"Welcome\", bundle: .module)",
                "import SwiftUI\n\nlet label = Label { Text(\"Favorites\", bundle: .module) } icon: { Image(systemName: \"star\") }",
                "import SwiftUI\n\nlet button = Button { save() } label: { Text(\"Save\", bundle: .module) }",
                "import SwiftUI\n\nlet button = Button(String(localized: \"Save\", bundle: .module)) { save() }",
                "import SwiftUI\n\nlet bullet = Text(\"•\")\nlet count = Text(\"42\")",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nlet title = Text(\"Welcome\")",
                "import SwiftUI\n\nlet button = Button(\"Save\") { save() }",
            ]),
            ..Examples::default()
        }
    }
}

const OBSERVATION_INTRODUCED: Introduced =
    Introduced::new(Version::new(14, 0), Version::new(17, 0), Version::new(17, 0), Version::new(10, 0))
        .with_platform(Family::Catalyst, Version::new(17, 0));

fn attribute_path(file: &SourceFile, attribute: &crate::syntax::Attribute) -> Option<String> {
    let start = file.tokens.get(attribute.first)?.start();
    let end = file.tokens.get(attribute.last)?.end();
    file.text.get(start..end)?.split_whitespace().next()?.split('(').next().map(str::to_string)
}

fn attribute_root(path: &str, name: &str, module: Option<&str>) -> Option<String> {
    let path = path.trim_start_matches('@');
    let mut parts = path.split('.');
    let first = parts.next()?;
    let second = parts.next();
    match (first, second, parts.next(), module) {
        (found, None, None, None) if found == name => Some(name.to_string()),
        (found_module, Some(found), None, Some(module)) if found_module == module && found == name => {
            Some(module.to_string())
        }
        _ => None,
    }
}

pub(crate) fn observable_macro(file: &SourceFile, declaration: &crate::syntax::Decl) -> bool {
    declaration.attributes.iter().any(|attribute| {
        let Some(path) = attribute_path(file, attribute) else { return false };
        let Some(root) = attribute_root(&path, "Observable", None)
            .or_else(|| attribute_root(&path, "Observable", Some("Observation")))
        else {
            return false;
        };
        !file.bindings().hides(&root, file.tokens[attribute.first].start())
    })
}

fn environment_type_name(written: &str) -> Option<String> {
    let path = type_path(written)?;
    let mut components = path.split('.');
    let name = components.next()?.trim_matches('`');
    if components.next().is_some() {
        return None;
    }
    (!name.is_empty()).then(|| name.to_string())
}

fn environment_attribute_root(
    file: &SourceFile,
    attribute: &crate::syntax::Attribute,
    name: &'static str,
) -> Option<&'static str> {
    let path = attribute_path(file, attribute)?;
    let start = file.tokens[attribute.first].start();
    if attribute_root(&path, name, None).is_some() {
        return (imports_swiftui(file) && !file.bindings().hides(name, start)).then_some(name);
    }
    if attribute_root(&path, name, Some("SwiftUI")).is_some() {
        return (!file.bindings().hides("SwiftUI", start)).then_some("SwiftUI");
    }
    None
}

fn environment_attribute_type(file: &SourceFile, attribute: &crate::syntax::Attribute) -> Option<String> {
    let tokens: Vec<&str> =
        file.code_between(attribute.first, attribute.last).map(|token| file.token_text(token)).collect();
    let open = tokens.iter().position(|&token| token == "(")?;
    let close = tokens.iter().rposition(|&token| token == ")")?;
    if open + 1 > close {
        return None;
    }
    let object_type = &tokens[open + 1..close];
    if object_type.len() < 3 || object_type[object_type.len() - 2..] != [".", "self"] {
        return None;
    }
    let written = object_type[..object_type.len() - 2].concat();
    environment_type_name(&written)
}

fn optional_environment_property(property: &crate::syntax::Decl) -> bool {
    property.type_annotation.as_deref().is_some_and(|annotation| {
        let annotation: String = annotation.chars().filter(|character| !character.is_whitespace()).collect();
        if annotation.chars().last().is_some_and(|character| matches!(character, '?' | '!')) {
            return true;
        }
        let annotation = match annotation.split_once('.') {
            Some(("Swift", rest)) => rest,
            _ => &annotation,
        };
        annotation
            .split_once('<')
            .is_some_and(|(name, arguments)| name == "Optional" && arguments.as_bytes().last() == Some(&b'>'))
    })
}

pub(super) struct EnvironmentObjectNeverProvided;

impl Norm for EnvironmentObjectNeverProvided {
    norm_meta! {
        id: "environment-object-never-provided",
        example_target: crate::norm::ExampleTarget { executable: true, ..crate::norm::ExampleTarget::PLAIN },
        scan_needs: crate::module::ScanNeeds::ENVIRONMENT,
        group: Safety,
        description: "Provide each required SwiftUI environment object in an ancestor view hierarchy",
        references: &[
            "https://developer.apple.com/documentation/swiftui/environmentobject",
            "https://developer.apple.com/documentation/swiftui/environment/init%28_%3A%29",
            "https://developer.apple.com/documentation/swiftui/view/environment%28_%3A%29",
        ],
        source: Community,
        on_by_default: true,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the token check below decides")]
        if !file.text.contains("Environment") {
            return Ok(());
        }
        if !file.code.iter().any(|&token| {
            matches!(file.code_text(token), "@EnvironmentObject" | "@Environment" | "EnvironmentObject" | "Environment")
        }) {
            return Ok(());
        }
        for property in file.decls.iter().filter(|decl| decl.kind == SourceDeclKind::Var) {
            for attribute in &property.attributes {
                let start = file.tokens[attribute.first].start();
                let (object_type, root) =
                    if let Some(root) = environment_attribute_root(file, attribute, "EnvironmentObject") {
                        (property.type_annotation.as_deref().and_then(environment_type_name), root)
                    } else if let Some(root) = environment_attribute_root(file, attribute, "Environment") {
                        if optional_environment_property(property) {
                            continue;
                        }
                        (environment_attribute_type(file, attribute), root)
                    } else {
                        continue;
                    };
                let Some(object_type) = object_type else { continue };
                let end = file.tokens[attribute.last].end();
                reporter.report(
                    start,
                    end,
                    format!("Provide `{object_type}` with `.environmentObject(_:)` or `.environment(_:)` in this app's view hierarchy."),
                );
                reporter.unless(Query::Global(root.to_string()));
                reporter.unless(Query::NotExecutableTarget);
                reporter.unless(Query::Not(Box::new(Query::DeclaresType(object_type.clone()))));
                reporter.unless(Query::EnvironmentObjectProvided(object_type));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen { @EnvironmentObject var store: Store }\nWindowGroup { Screen() }.environmentObject(Store())",
                "import SwiftUI\n\n@Observable final class Store {}\nstruct Screen { @Environment(Store.self) private var store: Store? }",
                "import SwiftUI\n\nstruct Screen { @Environment(\\.dismiss) private var dismiss }",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen { @EnvironmentObject var store: Store }",
                "import SwiftUI\n\n@Observable final class Store {}\nstruct Screen { @Environment(Store.self) private var store }",
            ]),
            ..Examples::default()
        }
    }
}

fn owner_type(file: &SourceFile, property: &crate::syntax::Decl) -> Option<(String, String)> {
    let owner = property.parent?;
    let declaration = &file.decls[owner];
    let name = match declaration.kind {
        SourceDeclKind::Class | SourceDeclKind::Struct | SourceDeclKind::Enum | SourceDeclKind::Actor => {
            super::qualified_name(file, owner)
        }
        SourceDeclKind::Extension => declaration.name.clone()?,
        _ => return None,
    };
    let simple = name.rsplit('.').next()?.trim_matches('`').to_string();
    (!simple.is_empty()).then_some((name, simple))
}

fn annotated_type_name(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let text = match trimmed.split_once(' ') {
        Some(("any" | "some", rest)) => rest.trim_start(),
        _ => trimmed,
    };
    let path: String = text
        .chars()
        .take_while(|character| character.is_alphanumeric() || matches!(character, '_' | '.' | '`'))
        .collect();
    if path.chars().any(|character| character == '.') {
        return None;
    }
    let name = path.rsplit('.').next()?.trim_matches('`');
    (!name.is_empty() && name.chars().next()?.is_alphabetic()).then(|| name.to_string())
}

fn property_type_name(file: &SourceFile, property: &crate::syntax::Decl) -> Option<String> {
    if let Some(annotation) = &property.type_annotation {
        return annotated_type_name(annotation);
    }
    let (first, last) = property.value?;
    let tokens: Vec<_> = file.code_between(first, last).map(|token| file.token_text(token)).collect();
    let call = tokens.iter().position(|&token| token == "(")?;
    let path = &tokens[..call];
    if path.is_empty()
        || path.iter().enumerate().any(|(index, token)| {
            if index % 2 == 0 {
                !token.chars().all(|character| character.is_alphanumeric() || character == '_')
            } else {
                *token != "."
            }
        })
    {
        return None;
    }
    annotated_type_name(&path.concat())
}

fn observation_wrapper(path: &str) -> Option<(&'static str, String)> {
    ["StateObject", "ObservedObject", "EnvironmentObject"].into_iter().find_map(|name| {
        let root = attribute_root(path, name, None).or_else(|| attribute_root(path, name, Some("SwiftUI")))?;
        Some((name, root))
    })
}

pub(super) struct PreferObservableMacro;

impl Norm for PreferObservableMacro {
    norm_meta! {
        id: "prefer-observable-macro",
        example_target: crate::norm::ExampleTarget { deployed: true, ..crate::norm::ExampleTarget::PLAIN },
        group: Idioms,
        description: "Prefer Observation’s `@Observable` model and `@State`, `@Bindable`, and `@Environment` data flow when every deployment target supports it; model types must be declared in this run for wrapper findings",
        references: &[
            "https://developer.apple.com/documentation/swiftui/migrating-from-the-observable-object-protocol-to-the-observable-macro",
            "https://developer.apple.com/documentation/observation/observable()",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !["ObservableObject", "Published", "StateObject", "ObservedObject", "EnvironmentObject"]
            .iter()
            .any(|name| file.text.contains(name))
        {
            return Ok(());
        }

        for (index, declaration) in file.decls.iter().enumerate() {
            if declaration.kind != SourceDeclKind::Class
                || declaration.context == Context::CodeBody
                || observable_macro(file, declaration)
            {
                continue;
            }
            let reference = file.tokens[declaration.first].start();
            let combine_qualified = declaration.inherits.as_deref().is_some_and(|inherits| {
                super::bugs::inherited_names(inherits).any(|name| name == "Combine.ObservableObject")
            });
            if file.bindings().hides("ObservableObject", reference) && !combine_qualified
                || combine_qualified && file.bindings().hides("Combine", reference)
            {
                continue;
            }
            let Some(name) = declaration.name.as_deref() else { continue };
            let qualified = super::qualified_name(file, index);
            let token = declaration.name_token.unwrap_or(declaration.keyword);
            let span = &file.tokens[token];
            reporter.report(
                span.start(),
                span.end(),
                format!("Replace `{name}: ObservableObject` with the `@Observable` macro when migrating this model."),
            );
            reporter.unless(Query::Not(Box::new(Query::DeclaresType(name.to_string()))));
            reporter.unless(Query::Not(Box::new(Query::Conforms(qualified, "ObservableObject".to_string()))));
            if combine_qualified {
                reporter.unless(Query::Global("Combine".to_string()));
            } else {
                reporter.unless(Query::Global("ObservableObject".to_string()));
            }
            reporter.unless(Query::NotDeployedFrom(OBSERVATION_INTRODUCED));
        }

        for property in file.decls.iter().filter(|decl| decl.kind == SourceDeclKind::Var) {
            if property.parent.is_some_and(|owner| file.decls[owner].kind == SourceDeclKind::Actor) {
                continue;
            }
            for attribute in &property.attributes {
                let Some(path) = attribute_path(file, attribute) else { continue };
                let Some(root) = attribute_root(&path, "Published", None)
                    .or_else(|| attribute_root(&path, "Published", Some("Combine")))
                else {
                    continue;
                };
                let start = file.tokens[attribute.first].start();
                if file.bindings().hides(&root, start) {
                    continue;
                }
                let Some((owner, simple)) = owner_type(file, property) else { continue };
                let end = file.tokens[attribute.last].end();
                reporter.report(
                    start,
                    end,
                    "Remove `@Published` when migrating its owning `ObservableObject` type to `@Observable`.",
                );
                reporter.unless(Query::Not(Box::new(Query::DeclaresType(simple))));
                reporter.unless(Query::Not(Box::new(Query::Conforms(owner, "ObservableObject".to_string()))));
                reporter.unless(Query::Global("ObservableObject".to_string()));
                reporter.unless(Query::Global(root.to_string()));
                if root == "Combine" {
                    reporter.unless(Query::Global("Combine".to_string()));
                }
                reporter.unless(Query::NotDeployedFrom(OBSERVATION_INTRODUCED));
            }

            for attribute in &property.attributes {
                let Some(path) = attribute_path(file, attribute) else { continue };
                let Some((name, root)) = observation_wrapper(&path) else { continue };
                let start = file.tokens[attribute.first].start();
                if file.bindings().hides(&root, start)
                    || file.bindings().hides("ObservableObject", start)
                    || root != "SwiftUI" && !imports_swiftui(file)
                {
                    continue;
                }
                let Some(model) = property_type_name(file, property) else { continue };
                let end = file.tokens[attribute.last].end();
                let guidance = match name {
                    "StateObject" => "Use `@State` for a view-owned model after migrating its type to `@Observable`.",
                    "ObservedObject" => {
                        "Use a plain property for reads or `@Bindable` when the view needs bindings to an `@Observable` model."
                    }
                    _ => "Use `@Environment(Type.self)` with an `@Observable` model.",
                };
                reporter.report(start, end, guidance);
                reporter.unless(Query::Not(Box::new(Query::DeclaresType(model))));
                reporter.unless(Query::Global("ObservableObject".to_string()));
                reporter.unless(Query::Global(root.to_string()));
                reporter.unless(Query::NotDeployedFrom(OBSERVATION_INTRODUCED));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen: View { @State private var store = Store(); var body: some View { Text(String(store.value)) } }",
                "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen: View { @Bindable var store: Store; var body: some View { Text(String(store.value)) } }",
                "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen: View { @Environment(Store.self) private var store; var body: some View { Text(String(store.value)) } }",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nfinal class Store: ObservableObject {\n  @Published var value = 0\n}",
                "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen: View { @StateObject private var store = Store(); var body: some View { Text(\"\") } }",
            ]),
            ..Examples::default()
        }
    }
}

const FOREACH_EXPENSIVE_METHODS: [&str; 9] =
    ["filter", "map", "compactMap", "flatMap", "sorted", "reduce", "shuffled", "split", "components"];

fn unwrap_grouped_expr(file: &SourceFile, mut node: usize) -> usize {
    while let Some(inner) = grouped_expression(file, node) {
        node = inner;
    }
    node
}

fn is_lazy_map_receiver(file: &SourceFile, node: usize) -> bool {
    let node = unwrap_grouped_expr(file, node);
    let syntax = &file.syntax;
    if syntax.kind(node) == NodeKind::MemberAccessExpr {
        return super::nodes::accessed_member(file, node) == Some("lazy");
    }
    if syntax.kind(node) == NodeKind::FunctionCallExpr
        && let Some((receiver, name)) = modifier_call(file, node)
        && unquoted(file.token_text(name)) == "map"
    {
        return is_lazy_map_receiver(file, receiver);
    }
    false
}

fn array_arg_rebuilds_collection(file: &SourceFile, arg_expr: usize) -> bool {
    let arg_expr = unwrap_grouped_expr(file, arg_expr);
    let syntax = &file.syntax;
    if syntax.kind(arg_expr) == NodeKind::MemberAccessExpr
        && matches!(super::nodes::accessed_member(file, arg_expr), Some("values" | "keys"))
    {
        return true;
    }
    if syntax.kind(arg_expr) == NodeKind::FunctionCallExpr
        && let Some((_, name)) = modifier_call(file, arg_expr)
        && unquoted(file.token_text(name)) == "reversed"
    {
        return true;
    }
    expr_rebuilds_collection(file, arg_expr)
}

fn is_expensive_collection_call(file: &SourceFile, call: usize) -> bool {
    if let Some((receiver, name_tok)) = modifier_call(file, call) {
        let name = unquoted(file.token_text(name_tok));
        if FOREACH_EXPENSIVE_METHODS.contains(&name) {
            return !(name == "map" && is_lazy_map_receiver(file, receiver));
        }
    }
    let Some((callee, arguments)) = constructor(file, call) else { return false };
    if framework_type_name(file, callee, "Dictionary", "Swift").is_some() && has_argument_label(file, call, "grouping")
    {
        return true;
    }
    if framework_type_name(file, callee, "Array", "Swift").is_some()
        && let Some([arg]) = file.syntax.children(arguments).exact()
        && argument_label(file, arg).is_none()
        && let Some(arg_expr) = argument_value(file, arg)
    {
        return array_arg_rebuilds_collection(file, arg_expr);
    }
    false
}

fn direct_within(file: &SourceFile, root: usize, node: usize) -> bool {
    if node == root {
        return true;
    }
    let syntax = &file.syntax;
    !syntax
        .ancestors(node)
        .take_while(|&ancestor| ancestor != root)
        .any(|ancestor| matches!(syntax.kind(ancestor), NodeKind::ClosureExpr | NodeKind::Decl(_)))
}

fn expr_rebuilds_collection(file: &SourceFile, root: usize) -> bool {
    let syntax = &file.syntax;
    std::iter::once(root)
        .filter(|&node| syntax.kind(node) == NodeKind::FunctionCallExpr)
        .chain(syntax.of_kind_within(NodeKind::FunctionCallExpr, root))
        .any(|call| direct_within(file, root, call) && is_expensive_collection_call(file, call))
}

fn computed_property_rebuilds_collection(file: &SourceFile, block: usize) -> bool {
    let syntax = &file.syntax;
    let has_loop = [NodeKind::ForStmt, NodeKind::WhileStmt, NodeKind::RepeatStmt]
        .into_iter()
        .any(|kind| syntax.of_kind_within(kind, block).any(|stmt| direct_within(file, block, stmt)));
    if has_loop {
        return true;
    }
    syntax
        .of_kind_within(NodeKind::FunctionCallExpr, block)
        .any(|call| direct_within(file, block, call) && is_expensive_collection_call(file, call))
}

fn simple_property_reference(file: &SourceFile, node: usize) -> Option<(&str, bool)> {
    let syntax = &file.syntax;
    let node = unwrap_grouped_expr(file, node);
    match syntax.kind(node) {
        NodeKind::DeclReferenceExpr => {
            let name = unquoted(node_text(file, node).trim());
            (name != "self").then_some((name, false))
        }
        NodeKind::MemberAccessExpr => {
            let [base] = syntax.children(node).exact()?;
            if syntax.kind(base) == NodeKind::DeclReferenceExpr
                && node_text(file, base).trim() == "self"
                && let Some(member) = super::nodes::accessed_member(file, node)
            {
                return Some((member, true));
            }
            None
        }
        _ => None,
    }
}

pub(super) struct ForEachComputedData;

impl Norm for ForEachComputedData {
    norm_meta! {
        id: "foreach-computed-data",
        group: Lint,
        description: "Precompute derived collections before passing them to `ForEach`. Inline collection transformations (such as `filter`, `map`, `compactMap`, `flatMap`, `sorted`, or `reduce`) and computed properties on the same type that rebuild a collection run on every SwiftUI body evaluation",
        references: &[
            "https://developer.apple.com/videos/play/wwdc2023/10160/",
            "https://developer.apple.com/documentation/swiftui/foreach",
            "https://developer.apple.com/documentation/xcode/understanding-and-improving-swiftui-performance",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("ForEach") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut decl_index: Option<DeclIndex<'_>> = None;
        let mut computed_props: Option<HashMap<(String, &str), Vec<usize>>> = None;
        let mut expensive_cache: HashMap<usize, bool> = HashMap::new();

        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((_, foreach_root)) = view_call(file, call, "ForEach") else { continue };
            let Some(arguments) = call_arguments(file, call) else { continue };
            let Some(first_arg) = syntax.children(arguments).first() else { continue };
            if argument_label(file, first_arg).is_some() {
                continue;
            }
            let Some(data_expr) = argument_value(file, first_arg) else { continue };

            if expr_rebuilds_collection(file, data_expr) {
                let (start, end) = super::nodes::node_range(file, data_expr);
                reporter.report(
                    start,
                    end,
                    "Avoid transforming collections inline in `ForEach`; precompute the derived collection outside `body` so SwiftUI does not rebuild it on every update.",
                );
                reporter.unless(Query::Global(foreach_root.to_string()));
                continue;
            }

            let Some((prop_name, via_self)) = simple_property_reference(file, data_expr) else { continue };
            let (start, end) = super::nodes::node_range(file, data_expr);
            if !via_self
                && file
                    .bindings()
                    .declared_by(prop_name, start)
                    .is_some_and(|decl_idx| file.decls[decl_idx].context == Context::CodeBody)
            {
                continue;
            }
            let Some(owner_node) = syntax.ancestors(call).find(|&ancestor| {
                matches!(
                    syntax.kind(ancestor),
                    NodeKind::Decl(
                        DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
                    )
                )
            }) else {
                continue;
            };
            let Some(owner_decl) = decl_at_node(file, owner_node) else { continue };
            let owner_name = super::qualified_name(file, owner_decl);
            if owner_name.is_empty() {
                continue;
            }

            let index = decl_index.get_or_insert_with(|| DeclIndex::new(file));
            let props = computed_props.get_or_insert_with(|| {
                let mut map: HashMap<(String, &str), Vec<usize>> = HashMap::new();
                for (decl_idx, decl) in file.decls.iter().enumerate() {
                    if decl.kind != SourceDeclKind::Var
                        || !decl.computed
                        || decl.is_static()
                        || decl.context != Context::TypeBody
                    {
                        continue;
                    }
                    let (Some(parent), Some(name)) = (decl.parent, decl.name.as_deref()) else { continue };
                    if !matches!(
                        file.decls[parent].kind,
                        SourceDeclKind::Struct
                            | SourceDeclKind::Class
                            | SourceDeclKind::Enum
                            | SourceDeclKind::Actor
                            | SourceDeclKind::Extension
                    ) {
                        continue;
                    }
                    map.entry((super::qualified_name(file, parent), name)).or_default().push(decl_idx);
                }
                map
            });

            let Some(candidates) = props.get(&(owner_name, prop_name)) else { continue };
            let is_expensive = candidates.iter().copied().any(|prop_idx| {
                *expensive_cache.entry(prop_idx).or_insert_with(|| {
                    index
                        .syntax_node(prop_idx)
                        .and_then(|var_node| getter_block(file, var_node))
                        .is_some_and(|block| computed_property_rebuilds_collection(file, block))
                })
            });
            if is_expensive {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Avoid passing computed property `{prop_name}` that rebuilds a collection to `ForEach`; precompute and cache the derived collection outside `body`."
                    ),
                );
                reporter.unless(Query::Global(foreach_root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Rows: View {\n  let visibleItems: [Item]\n  var body: some View {\n    ForEach(visibleItems) { item in\n      Text(item.name)\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let model: Model\n  var items: [Item] { model.items }\n  var body: some View {\n    ForEach(items) { item in\n      Text(item.name)\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    ForEach(items.reversed()) { item in\n      Text(item.name)\n    }\n  }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    ForEach(items.filter { $0.isActive }) { item in\n            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n      Text(item.name)\n    }\n  }\n}",
                "import SwiftUI\n\nstruct Rows: View {\n  let items: [Item]\n  var filteredItems: [Item] { items.filter { $0.isActive } }\n  var body: some View {\n    ForEach(filteredItems) { item in\n            ^^^^^^^^^^^^^\n      Text(item.name)\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn extension_view_root(file: &SourceFile, extension: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let extended_type = syntax
        .children(extension)
        .into_iter()
        .find(|&child| matches!(syntax.kind(child), NodeKind::IdentifierType | NodeKind::MemberType))?;
    let (_, root) = swiftui_name(file, extended_type, "View")?;
    (!generic_shadows(file, extension, root)).then_some(root)
}

fn view_or_erased_returned(file: &SourceFile, decl: &crate::syntax::Decl, func_node: usize) -> bool {
    if decl.has_attribute("@ViewBuilder") {
        return true;
    }
    let syntax = &file.syntax;
    let Some(signature) =
        syntax.children(func_node).into_iter().find(|&part| syntax.kind(part) == NodeKind::FunctionSignature)
    else {
        return false;
    };
    let Some(clause) = syntax.children(signature).into_iter().find(|&part| syntax.kind(part) == NodeKind::ReturnClause)
    else {
        return false;
    };
    let Some(ret_ty) = syntax.children(clause).last() else { return false };
    let tokens: Vec<&str> = file.code_of(ret_ty).iter().copied().map(|token| unquoted(file.code_text(token))).collect();
    matches!(
        tokens[..],
        ["some", "View"]
            | ["some", "SwiftUI", ".", "View"]
            | ["any", "View"]
            | ["any", "SwiftUI", ".", "View"]
            | ["AnyView"]
            | ["SwiftUI", ".", "AnyView"]
    )
}

fn unwrap_any_view_expr(file: &SourceFile, mut expr: usize) -> usize {
    let syntax = &file.syntax;
    loop {
        expr = unwrap_grouped_expr(file, expr);
        if syntax.kind(expr) == NodeKind::FunctionCallExpr {
            if view_call(file, expr, "AnyView").is_some()
                && let Some(arguments) = call_arguments(file, expr)
                && let Some([arg]) = syntax.children(arguments).exact()
                && let Some(inner) = argument_value(file, arg)
            {
                expr = inner;
                continue;
            }
            if let Some((receiver, name)) = modifier_call(file, expr)
                && unquoted(file.token_text(name)) == "eraseToAnyView"
            {
                expr = receiver;
                continue;
            }
        }
        return expr;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModifierOutcome {
    PlainSelf,
    TransformedSelf,
    Other,
}

fn classify_modifier_outcome(file: &SourceFile, expr: usize) -> ModifierOutcome {
    let inner = unwrap_any_view_expr(file, expr);
    let syntax = &file.syntax;
    if syntax.kind(inner) == NodeKind::DeclReferenceExpr && node_text(file, inner).trim() == "self" {
        return ModifierOutcome::PlainSelf;
    }
    let mentions_self =
        syntax.of_kind_within(NodeKind::DeclReferenceExpr, inner).any(|node| node_text(file, node).trim() == "self");
    if mentions_self { ModifierOutcome::TransformedSelf } else { ModifierOutcome::Other }
}

fn collect_expr_conditional_outcomes(
    file: &SourceFile,
    expr: usize,
    out: &mut Vec<usize>,
    has_runtime_branch: &mut bool,
    group_roots: &mut Vec<&'static str>,
) {
    let expr = unwrap_grouped_expr(file, expr);
    let syntax = &file.syntax;
    match syntax.kind(expr) {
        NodeKind::FunctionCallExpr => {
            if let Some((_, group_root)) = view_call(file, expr, "Group")
                && let Some(content) = foreach_content(file, expr)
            {
                let before_branch = *has_runtime_branch;
                let before_out = out.len();
                collect_modifier_block_outcomes(file, content, out, has_runtime_branch, group_roots);
                if (*has_runtime_branch && !before_branch) || out.len() > before_out {
                    if !group_roots.contains(&group_root) {
                        group_roots.push(group_root);
                    }
                    return;
                }
            }
            out.push(expr);
        }
        NodeKind::IfExpr => {
            if availability_conditions(file, expr).is_some() {
                for child in syntax.children(expr) {
                    match syntax.kind(child) {
                        NodeKind::CodeBlock => {
                            collect_modifier_block_outcomes(file, child, out, has_runtime_branch, group_roots);
                        }
                        NodeKind::IfExpr | NodeKind::ElseClause => {
                            collect_modifier_else_outcomes(file, child, out, has_runtime_branch, group_roots);
                        }
                        _ => {}
                    }
                }
                return;
            }
            *has_runtime_branch = true;
            for child in syntax.children(expr) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock => {
                        collect_modifier_block_outcomes(file, child, out, has_runtime_branch, group_roots);
                    }
                    NodeKind::IfExpr | NodeKind::ElseClause => {
                        collect_modifier_else_outcomes(file, child, out, has_runtime_branch, group_roots);
                    }
                    _ => {}
                }
            }
        }
        NodeKind::SwitchExpr => {
            *has_runtime_branch = true;
            for child in syntax.children(expr) {
                if syntax.kind(child) == NodeKind::SwitchCase {
                    collect_modifier_block_outcomes(file, child, out, has_runtime_branch, group_roots);
                }
            }
        }
        NodeKind::SequenceExpr => {
            let parts: Vec<usize> = syntax.children(expr).into_iter().collect();
            if let Some(pos) = parts.iter().position(|&part| syntax.kind(part) == NodeKind::TernaryExpr)
                && let Some(then_expr) = syntax.children(parts[pos]).first()
                && let Some(&else_expr) = parts.get(pos + 1)
            {
                *has_runtime_branch = true;
                collect_expr_conditional_outcomes(file, then_expr, out, has_runtime_branch, group_roots);
                collect_expr_conditional_outcomes(file, else_expr, out, has_runtime_branch, group_roots);
                return;
            }
            out.push(expr);
        }
        _ => out.push(expr),
    }
}

fn collect_modifier_returns(
    file: &SourceFile,
    stmt: usize,
    out: &mut Vec<usize>,
    has_runtime_branch: &mut bool,
    group_roots: &mut Vec<&'static str>,
) {
    let syntax = &file.syntax;
    match syntax.kind(stmt) {
        NodeKind::ReturnStmt => {
            if let Some(expr) = syntax.children(stmt).first() {
                collect_expr_conditional_outcomes(file, expr, out, has_runtime_branch, group_roots);
            }
        }
        NodeKind::IfExpr => {
            let runtime = availability_conditions(file, stmt).is_none();
            let before = out.len();
            for child in syntax.children(stmt) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock => {
                        for inner in block_statements(file, child) {
                            collect_modifier_returns(file, inner, out, has_runtime_branch, group_roots);
                        }
                    }
                    NodeKind::IfExpr | NodeKind::ElseClause => {
                        collect_modifier_returns(file, child, out, has_runtime_branch, group_roots);
                    }
                    _ => {}
                }
            }
            if runtime && out.len() > before {
                *has_runtime_branch = true;
            }
        }
        NodeKind::ElseClause => {
            for child in syntax.children(stmt) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock => {
                        for inner in block_statements(file, child) {
                            collect_modifier_returns(file, inner, out, has_runtime_branch, group_roots);
                        }
                    }
                    NodeKind::IfExpr | NodeKind::ElseClause => {
                        collect_modifier_returns(file, child, out, has_runtime_branch, group_roots);
                    }
                    _ => {}
                }
            }
        }
        NodeKind::GuardStmt => {
            let runtime = availability_conditions(file, stmt).is_none();
            let before = out.len();
            for child in syntax.children(stmt) {
                match syntax.kind(child) {
                    NodeKind::CodeBlock => {
                        for inner in block_statements(file, child) {
                            collect_modifier_returns(file, inner, out, has_runtime_branch, group_roots);
                        }
                    }
                    NodeKind::ElseClause => {
                        collect_modifier_returns(file, child, out, has_runtime_branch, group_roots);
                    }
                    _ => {}
                }
            }
            if runtime && out.len() > before {
                *has_runtime_branch = true;
            }
        }
        NodeKind::SwitchExpr => {
            let before = out.len();
            for child in syntax.children(stmt) {
                if syntax.kind(child) == NodeKind::SwitchCase {
                    for inner in block_statements(file, child) {
                        collect_modifier_returns(file, inner, out, has_runtime_branch, group_roots);
                    }
                }
            }
            if out.len() > before {
                *has_runtime_branch = true;
            }
        }
        _ => {}
    }
}

fn collect_modifier_else_outcomes(
    file: &SourceFile,
    node: usize,
    out: &mut Vec<usize>,
    has_runtime_branch: &mut bool,
    group_roots: &mut Vec<&'static str>,
) {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::ElseClause => {
            for child in syntax.children(node) {
                collect_modifier_else_outcomes(file, child, out, has_runtime_branch, group_roots);
            }
        }
        NodeKind::CodeBlock => collect_modifier_block_outcomes(file, node, out, has_runtime_branch, group_roots),
        NodeKind::IfExpr => collect_expr_conditional_outcomes(file, node, out, has_runtime_branch, group_roots),
        _ => {}
    }
}

fn collect_modifier_block_outcomes(
    file: &SourceFile,
    block: usize,
    out: &mut Vec<usize>,
    has_runtime_branch: &mut bool,
    group_roots: &mut Vec<&'static str>,
) {
    let syntax = &file.syntax;
    let statements: Vec<usize> = block_statements(file, block).collect();
    let Some((&last, rest)) = statements.split_last() else { return };
    for &stmt in rest {
        collect_modifier_returns(file, stmt, out, has_runtime_branch, group_roots);
    }
    match syntax.kind(last) {
        NodeKind::ReturnStmt => {
            if let Some(expr) = syntax.children(last).first() {
                collect_expr_conditional_outcomes(file, expr, out, has_runtime_branch, group_roots);
            }
        }
        NodeKind::FunctionCallExpr | NodeKind::IfExpr | NodeKind::SwitchExpr | NodeKind::SequenceExpr => {
            collect_expr_conditional_outcomes(file, last, out, has_runtime_branch, group_roots);
        }
        NodeKind::GuardStmt => {
            collect_modifier_returns(file, last, out, has_runtime_branch, group_roots);
        }
        _ => out.push(last),
    }
}

pub(super) struct SwiftUiConditionalModifierExtension;

impl Norm for SwiftUiConditionalModifierExtension {
    norm_meta! {
        id: "swiftui-conditional-modifier-extension",
        group: Safety,
        description: "Avoid `extension View` methods that branch with `if` between `self` and a transformed view. Switching branches changes SwiftUI's structural view identity and resets child `@State` and animations",
        references: &[
            "https://developer.apple.com/videos/play/wwdc2021/10022/",
            "https://developer.apple.com/documentation/swiftui/view",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("extension") || !file.text.contains("View") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut decl_index: Option<DeclIndex<'_>> = None;
        for ext_node in syntax.of_kind(NodeKind::Decl(DeclKind::Extension)) {
            let Some(view_root) = extension_view_root(file, ext_node) else { continue };
            let Some(ext_decl) = decl_at_node(file, ext_node) else { continue };
            let index = decl_index.get_or_insert_with(|| DeclIndex::new(file));
            for &child_decl in &file.decls[ext_decl].children {
                let decl = &file.decls[child_decl];
                if decl.kind != SourceDeclKind::Func || decl.context != Context::TypeBody || decl.is_static() {
                    continue;
                }
                let Some(func_node) = index.syntax_node(child_decl) else { continue };
                if !view_or_erased_returned(file, decl, func_node) {
                    continue;
                }
                let Some(body) =
                    syntax.children(func_node).into_iter().rev().find(|&part| syntax.kind(part) == NodeKind::CodeBlock)
                else {
                    continue;
                };
                let mut outcomes = Vec::new();
                let mut has_runtime_branch = false;
                let mut group_roots = Vec::new();
                collect_modifier_block_outcomes(file, body, &mut outcomes, &mut has_runtime_branch, &mut group_roots);
                if !has_runtime_branch || outcomes.len() < 2 {
                    continue;
                }
                let mut plain_self = 0usize;
                let mut transformed_self = 0usize;
                for outcome in outcomes {
                    match classify_modifier_outcome(file, outcome) {
                        ModifierOutcome::PlainSelf => plain_self += 1,
                        ModifierOutcome::TransformedSelf => transformed_self += 1,
                        ModifierOutcome::Other => {}
                    }
                }
                if transformed_self >= 1 && (plain_self >= 1 || transformed_self >= 2) {
                    let token = &file.tokens[decl.name_token.unwrap_or(decl.keyword)];
                    reporter.report(
                        token.start(),
                        token.end(),
                        "Avoid conditionally applying modifiers in a `View` extension; branching between `self` and a modified view changes structural identity and resets child `@State` and animations. Prefer passing the condition to an inert modifier parameter instead.",
                    );
                    reporter.unless(Query::Global(view_root.to_string()));
                    for group_root in group_roots {
                        if group_root != view_root {
                            reporter.unless(Query::Global(group_root.to_string()));
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nextension View {\n  func dimmed(_ isDimmed: Bool) -> some View {\n    self.opacity(isDimmed ? 0.5 : 1)\n  }\n}",
                "import SwiftUI\n\nextension View {\n  @ViewBuilder\n  func adaptedPadding() -> some View {\n    if #available(iOS 17, *) {\n      self.padding()\n    } else {\n      self\n    }\n  }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nextension View {\n  @ViewBuilder\n  func `if`<Content: View>(_ condition: Bool, transform: (Self) -> Content) -> some View {\n       ^^^^\n    if condition {\n      transform(self)\n    } else {\n      self\n    }\n  }\n}",
                "import SwiftUI\n\nextension View {\n  func applyIf<Content: View>(_ condition: Bool, transform: (Self) -> Content) -> AnyView {\n       ^^^^^^^\n    if condition {\n      return AnyView(transform(self))\n    } else {\n      return AnyView(self)\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

enum StoredViewClosureReturn {
    Confirmed(Option<&'static str>),
    Nominal(String),
}

struct EnclosingGenerics<'a> {
    all: HashSet<&'a str>,
    view_constrained: HashMap<&'a str, &'static str>,
}

fn type_attribute_view_builder_root(file: &SourceFile, attr: usize) -> Option<&'static str> {
    let tokens: Vec<&str> = file
        .code_of(attr)
        .iter()
        .copied()
        .take_while(|&token| file.code_text(token) != "(")
        .map(|token| unquoted(file.code_text(token)))
        .collect();
    match tokens[..] {
        ["@ViewBuilder"] => Some("ViewBuilder"),
        ["@SwiftUI", ".", "ViewBuilder"] => Some("SwiftUI"),
        _ => None,
    }
}

fn decl_view_builder_root(file: &SourceFile, decl: &crate::syntax::Decl) -> Option<&'static str> {
    decl.attributes.iter().find_map(|attr| {
        let path = attribute_path(file, attr)?;
        if attribute_root(&path, "ViewBuilder", None).is_some() {
            Some("ViewBuilder")
        } else if attribute_root(&path, "ViewBuilder", Some("SwiftUI")).is_some() {
            Some("SwiftUI")
        } else {
            None
        }
    })
}

fn unwrap_optional_or_grouped_type(file: &SourceFile, mut ty: usize) -> Option<(usize, Option<&'static str>)> {
    let syntax = &file.syntax;
    let mut vb_root = None;
    loop {
        match syntax.kind(ty) {
            NodeKind::FunctionType => return Some((ty, vb_root)),
            NodeKind::AttributedType => {
                for child in syntax.children(ty) {
                    if syntax.kind(child) == NodeKind::Attribute && vb_root.is_none() {
                        vb_root = type_attribute_view_builder_root(file, child);
                    }
                }
                ty = syntax.children(ty).into_iter().rev().find(|&child| syntax.kind(child) != NodeKind::Attribute)?;
            }
            NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => {
                ty = syntax.children(ty).first()?;
            }
            NodeKind::TupleType => {
                let [element] = syntax.children(ty).exact()?;
                if syntax.kind(element) != NodeKind::TupleTypeElement {
                    return None;
                }
                let [inner] = syntax.children(element).exact()?;
                ty = inner;
            }
            NodeKind::IdentifierType | NodeKind::MemberType => {
                let mut generic_clause = None;
                for child in syntax.children(ty) {
                    if syntax.kind(child) == NodeKind::GenericArgumentClause {
                        generic_clause = Some(child);
                    }
                }
                let clause = generic_clause?;
                let prefix_tokens: Vec<&str> = file
                    .code_of(ty)
                    .iter()
                    .copied()
                    .take_while(|&token| file.code_text(token) != "<")
                    .map(|token| unquoted(file.code_text(token)))
                    .collect();
                if !matches!(prefix_tokens[..], ["Optional"] | ["Swift", ".", "Optional"]) {
                    return None;
                }
                let [inner] = syntax.children(clause).exact()?;
                ty = inner;
            }
            _ => return None,
        }
    }
}

fn unwrap_return_type(file: &SourceFile, mut ty: usize) -> usize {
    let syntax = &file.syntax;
    loop {
        match syntax.kind(ty) {
            NodeKind::AttributedType => {
                let Some(inner) =
                    syntax.children(ty).into_iter().rev().find(|&child| syntax.kind(child) != NodeKind::Attribute)
                else {
                    return ty;
                };
                ty = inner;
            }
            NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => {
                let Some(inner) = syntax.children(ty).first() else { return ty };
                ty = inner;
            }
            NodeKind::TupleType => {
                let Some([element]) = syntax.children(ty).exact() else { return ty };
                if syntax.kind(element) != NodeKind::TupleTypeElement {
                    return ty;
                }
                let Some([inner]) = syntax.children(element).exact() else { return ty };
                ty = inner;
            }
            NodeKind::IdentifierType | NodeKind::MemberType => {
                let mut generic_clause = None;
                for child in syntax.children(ty) {
                    if syntax.kind(child) == NodeKind::GenericArgumentClause {
                        generic_clause = Some(child);
                    }
                }
                let Some(clause) = generic_clause else { return ty };
                let prefix_tokens: Vec<&str> = file
                    .code_of(ty)
                    .iter()
                    .copied()
                    .take_while(|&token| file.code_text(token) != "<")
                    .map(|token| unquoted(file.code_text(token)))
                    .collect();
                if !matches!(prefix_tokens[..], ["Optional"] | ["Swift", ".", "Optional"]) {
                    return ty;
                }
                let Some([inner]) = syntax.children(clause).exact() else { return ty };
                ty = inner;
            }
            _ => return ty,
        }
    }
}

fn view_protocol_root(file: &SourceFile, ty: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    match syntax.kind(ty) {
        NodeKind::SomeOrAnyType => {
            let [inner] = syntax.children(ty).exact()?;
            view_protocol_root(file, inner)
        }
        NodeKind::CompositionType => {
            syntax.children(ty).into_iter().find_map(|member| view_protocol_root(file, member))
        }
        NodeKind::IdentifierType | NodeKind::MemberType => swiftui_name(file, ty, "View").map(|(_, root)| root),
        _ => None,
    }
}

fn generic_param_name(file: &SourceFile, param: usize) -> Option<&str> {
    for &token in file.code_of(param) {
        let tok = file.code_token(token);
        let raw = tok.text(&file.text);
        if raw == ":" {
            break;
        }
        if tok.kind == crate::syntax::TokenKind::Attribute || matches!(raw, "each" | "let") {
            continue;
        }
        return Some(unquoted(raw));
    }
    None
}

fn single_identifier_type(file: &SourceFile, ty: usize) -> Option<&str> {
    if file.syntax.kind(ty) != NodeKind::IdentifierType {
        return None;
    }
    if file.syntax.children(ty).into_iter().any(|child| file.syntax.kind(child) == NodeKind::GenericArgumentClause) {
        return None;
    }
    let [token] = *file.code_of(ty) else { return None };
    Some(unquoted(file.code_text(token)))
}

fn collect_where_view_constraints<'a>(
    file: &'a SourceFile,
    where_clause: usize,
    seen_params: &HashSet<&'a str>,
    view_constrained: &mut HashMap<&'a str, &'static str>,
) {
    let syntax = &file.syntax;
    for req in syntax.children(where_clause) {
        if syntax.kind(req) != NodeKind::Requirement {
            continue;
        }
        let children = syntax.children(req);
        let (Some(subject), Some(constraint)) = (children.first(), children.last()) else { continue };
        if subject == constraint {
            continue;
        }
        let between_start = syntax.nodes[subject].end as usize;
        let between_end = syntax.nodes[constraint].start as usize;
        let is_conformance =
            super::nodes::code_in(file, between_start, between_end).into_iter().any(|tok| file.token_text(tok) == ":");
        if !is_conformance {
            continue;
        }
        let Some(name) = single_identifier_type(file, subject) else { continue };
        if seen_params.contains(name) {
            continue;
        }
        if let Some(root) = view_protocol_root(file, constraint) {
            view_constrained.entry(name).or_insert(root);
        }
    }
}

fn collect_enclosing_generics<'a>(
    file: &'a SourceFile,
    index: &mut DeclIndex<'a>,
    mut owner: usize,
) -> EnclosingGenerics<'a> {
    let syntax = &file.syntax;
    let mut all = HashSet::new();
    let mut view_constrained = HashMap::new();
    let mut seen_params = HashSet::new();
    loop {
        if matches!(
            file.decls[owner].kind,
            SourceDeclKind::Struct | SourceDeclKind::Class | SourceDeclKind::Enum | SourceDeclKind::Actor
        ) && let Some(node) = index.syntax_node(owner)
        {
            let mut local_params = HashSet::new();
            for child in syntax.children(node) {
                match syntax.kind(child) {
                    NodeKind::GenericParameterClause => {
                        for item in syntax.children(child) {
                            match syntax.kind(item) {
                                NodeKind::GenericParameter => {
                                    let Some(name) = generic_param_name(file, item) else { continue };
                                    local_params.insert(name);
                                    if seen_params.contains(name) {
                                        continue;
                                    }
                                    all.insert(name);
                                    if let Some(constraint) = syntax
                                        .children(item)
                                        .into_iter()
                                        .rev()
                                        .find(|&part| syntax.kind(part) != NodeKind::Attribute)
                                        && let Some(root) = view_protocol_root(file, constraint)
                                    {
                                        view_constrained.entry(name).or_insert(root);
                                    }
                                }
                                NodeKind::GenericWhereClause => {
                                    collect_where_view_constraints(file, item, &seen_params, &mut view_constrained);
                                }
                                _ => {}
                            }
                        }
                    }
                    NodeKind::GenericWhereClause => {
                        collect_where_view_constraints(file, child, &seen_params, &mut view_constrained);
                    }
                    _ => {}
                }
            }
            seen_params.extend(local_params);
        }
        let Some(parent) = file.decls[owner].parent else { break };
        owner = parent;
    }
    EnclosingGenerics { all, view_constrained }
}

fn nominal_type_name(file: &SourceFile, ty: usize) -> Option<String> {
    if !matches!(file.syntax.kind(ty), NodeKind::IdentifierType | NodeKind::MemberType) {
        return None;
    }
    let parts: Vec<&str> = file
        .code_of(ty)
        .iter()
        .copied()
        .take_while(|&token| file.code_text(token) != "<")
        .map(|token| unquoted(file.code_text(token)))
        .filter(|&text| text != ".")
        .collect();
    (!parts.is_empty()).then(|| parts.join("."))
}

fn is_void_or_never_type(file: &SourceFile, mut ty: usize) -> bool {
    let syntax = &file.syntax;
    loop {
        match syntax.kind(ty) {
            NodeKind::AttributedType => {
                let Some(inner) =
                    syntax.children(ty).into_iter().rev().find(|&child| syntax.kind(child) != NodeKind::Attribute)
                else {
                    return false;
                };
                ty = inner;
            }
            NodeKind::TupleType => {
                let children = syntax.children(ty);
                if children.is_empty() {
                    return true;
                }
                if let Some([element]) = children.exact()
                    && syntax.kind(element) == NodeKind::TupleTypeElement
                    && let Some([inner]) = syntax.children(element).exact()
                {
                    ty = inner;
                    continue;
                }
                return false;
            }
            NodeKind::IdentifierType | NodeKind::MemberType => {
                let tokens: Vec<&str> =
                    file.code_of(ty).iter().copied().map(|token| unquoted(file.code_text(token))).collect();
                return matches!(tokens[..], ["Void"] | ["Swift", ".", "Void"] | ["Never"] | ["Swift", ".", "Never"]);
            }
            _ => return false,
        }
    }
}

fn is_known_non_view_type(name: &str) -> bool {
    let bare = match name.split_once('.') {
        Some(("Swift" | "Foundation" | "CoreFoundation", rest)) => rest,
        _ => name,
    };
    matches!(
        bare,
        "String"
            | "Substring"
            | "StaticString"
            | "Int"
            | "Int8"
            | "Int16"
            | "Int32"
            | "Int64"
            | "UInt"
            | "UInt8"
            | "UInt16"
            | "UInt32"
            | "UInt64"
            | "Bool"
            | "Double"
            | "Float"
            | "Character"
            | "Data"
            | "Date"
            | "URL"
            | "UUID"
            | "Decimal"
            | "CGFloat"
            | "CGPoint"
            | "CGSize"
            | "CGRect"
            | "CGVector"
            | "TimeInterval"
            | "Error"
            | "Never"
            | "Void"
            | "Any"
            | "AnyObject"
    )
}

fn zero_arg_sync_function_type(file: &SourceFile, ty: usize) -> Option<(usize, Option<&'static str>)> {
    let (fn_ty, type_vb_root) = unwrap_optional_or_grouped_type(file, ty)?;
    let syntax = &file.syntax;
    let children = syntax.children(fn_ty);
    let (Some(params), Some(ret)) = (children.first(), children.last()) else { return None };
    if params == ret || syntax.kind(params) != NodeKind::TupleType || !syntax.children(params).is_empty() {
        return None;
    }
    if children.iter().any(|child| matches!(syntax.kind(child), NodeKind::EffectSpecifiers | NodeKind::ThrowsClause)) {
        return None;
    }
    let between_start = syntax.nodes[params].end as usize;
    let between_end = syntax.nodes[ret].start as usize;
    if super::nodes::code_in(file, between_start, between_end)
        .into_iter()
        .any(|token| matches!(file.token_text(token), "async" | "throws" | "rethrows"))
    {
        return None;
    }
    Some((ret, type_vb_root))
}

fn classify_zero_arg_view_closure_return(
    file: &SourceFile,
    decl: &crate::syntax::Decl,
    ret: usize,
    type_vb_root: Option<&'static str>,
    generics: &EnclosingGenerics<'_>,
) -> Option<StoredViewClosureReturn> {
    if is_void_or_never_type(file, ret) {
        return None;
    }
    let unwrapped_ret = unwrap_return_type(file, ret);
    if is_void_or_never_type(file, unwrapped_ret) {
        return None;
    }
    if let Some(proto_root) = view_protocol_root(file, unwrapped_ret) {
        return Some(StoredViewClosureReturn::Confirmed(Some(proto_root)));
    }
    let ret_ident = single_identifier_type(file, unwrapped_ret);
    if ret_ident == Some("Self") {
        return Some(StoredViewClosureReturn::Confirmed(None));
    }
    if let Some(ident) = ret_ident
        && let Some(&constraint_root) = generics.view_constrained.get(ident)
    {
        return Some(StoredViewClosureReturn::Confirmed(Some(constraint_root)));
    }
    if let Some(vb_root) = decl_view_builder_root(file, decl).or(type_vb_root) {
        return Some(StoredViewClosureReturn::Confirmed(Some(vb_root)));
    }
    if let Some(ident) = ret_ident
        && generics.all.contains(ident)
    {
        return None;
    }
    let ret_name = nominal_type_name(file, unwrapped_ret)?;
    (!is_known_non_view_type(&ret_name)).then_some(StoredViewClosureReturn::Nominal(ret_name))
}

pub(super) struct SwiftUiStoredViewClosure;

impl Norm for SwiftUiStoredViewClosure {
    norm_meta! {
        id: "swiftui-stored-view-closure",
        group: Lint,
        description: "Evaluate zero-argument view-building closures in the initializer and store the resulting view instead of storing the closure on a SwiftUI `View`",
        references: &[
            "https://developer.apple.com/documentation/xcode/understanding-and-improving-swiftui-performance",
            "https://developer.apple.com/documentation/swiftui/viewbuilder",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("->") || !file.text.contains("View") {
            return Ok(());
        }
        let mut index = DeclIndex::new(file);
        let mut ext_view_roots: HashMap<String, &'static str> = HashMap::new();
        for (decl_idx, decl) in file.decls.iter().enumerate() {
            if decl.kind != SourceDeclKind::Extension {
                continue;
            }
            if let Some(ext_node) = index.syntax_node(decl_idx)
                && let Some(root) = view_conformance(file, ext_node)
            {
                let name = super::qualified_name(file, decl_idx);
                if !name.is_empty() {
                    ext_view_roots.entry(name).or_insert(root);
                }
            }
        }
        let mut generics_cache: HashMap<usize, EnclosingGenerics<'_>> = HashMap::new();
        for decl in &file.decls {
            if decl.context != Context::TypeBody || !decl.is_stored_instance_property() {
                continue;
            }
            let Some(owner) = decl.parent else { continue };
            if !matches!(
                file.decls[owner].kind,
                SourceDeclKind::Struct | SourceDeclKind::Class | SourceDeclKind::Enum | SourceDeclKind::Actor
            ) {
                continue;
            }
            let view_root = index.owner_view_root(file, owner).or_else(|| {
                if ext_view_roots.is_empty() {
                    return None;
                }
                let owner_name = super::qualified_name(file, owner);
                ext_view_roots.get(owner_name.as_str()).copied()
            });
            let Some(view_root) = view_root else { continue };
            for bound in file.bound_of(decl) {
                let Some(annotation) = bound.annotation else { continue };
                let Some((ret, type_vb_root)) = zero_arg_sync_function_type(file, annotation) else {
                    continue;
                };
                let generics =
                    generics_cache.entry(owner).or_insert_with(|| collect_enclosing_generics(file, &mut index, owner));
                let Some(classified) = classify_zero_arg_view_closure_return(file, decl, ret, type_vb_root, generics)
                else {
                    continue;
                };
                let token = &file.tokens[bound.token];
                reporter.report(
                    token.start(),
                    token.end(),
                    "Evaluate this view-building closure in the initializer and store the resulting view instead of storing the closure on a `View`.",
                );
                reporter.unless(Query::Global(view_root.to_string()));
                match classified {
                    StoredViewClosureReturn::Confirmed(Some(extra_root)) if extra_root != view_root => {
                        reporter.unless(Query::Global(extra_root.to_string()));
                    }
                    StoredViewClosureReturn::Confirmed(_) => {}
                    StoredViewClosureReturn::Nominal(ret_name) => {
                        reporter.unless(Query::Not(Box::new(Query::Conforms(ret_name, "View".to_string()))));
                    }
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Card<Content: View>: View {\n  let content: Content\n  init(@ViewBuilder content: () -> Content) {\n    self.content = content()\n  }\n  var body: some View { content }\n}",
                "import SwiftUI\n\nstruct ActionRow<Row: View>: View {\n  let onTap: () -> Void\n  let makeLabel: () -> String\n  let row: (Item) -> Row\n  var body: some View { EmptyView() }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Card<Content: View>: View {\n  @ViewBuilder let content: () -> Content\n                   ^^^^^^^\n  var body: some View { content() }\n}",
                "import SwiftUI\n\nstruct HeaderCard<Header: View>: View {\n  let header: (() -> Header)?\n      ^^^^^^\n  var body: some View { header?() }\n}",
                "import SwiftUI\n\nstruct DynamicCard: View {\n  let content: () -> some View\n      ^^^^^^^\n  var body: some View { content() }\n}",
            ]),
            ..Examples::default()
        }
    }
}

const EMPTY_LABEL_CONTROLS: [&str; 6] = ["Text", "Toggle", "Picker", "Label", "Button", "TextField"];

fn is_empty_string_literal(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    if syntax.kind(node) != NodeKind::StringLiteralExpr {
        return false;
    }
    if syntax.children(node).into_iter().any(|child| syntax.kind(child) == NodeKind::StringInterpolation) {
        return false;
    }
    let trimmed = node_text(file, node).trim_matches('#');
    if trimmed == "\"\"" || trimmed == "\"\"\"\"\"\"" {
        return true;
    }
    if trimmed.len() >= 6 && trimmed.get(..3) == Some("\"\"\"") && trimmed.get(trimmed.len() - 3..) == Some("\"\"\"") {
        let inner = &trimmed[3..trimmed.len() - 3];
        return inner.split_once('\n').is_some_and(|(first, rest)| {
            (first.is_empty() || first == "\r") && rest.bytes().all(|byte| byte == b' ' || byte == b'\t')
        });
    }
    false
}

pub(super) struct EmptySwiftUiLocalizedLabel;

impl Norm for EmptySwiftUiLocalizedLabel {
    norm_meta! {
        id: "empty-swiftui-localized-label",
        group: Safety,
        description: "Avoid passing an empty string literal to SwiftUI controls such as `Text`, `Toggle`, `Picker`, `Label`, `Button`, or `TextField` because it registers an empty key in String Catalogs; use `EmptyView()` or `Text(verbatim: \"\")` instead",
        known_problems: &[
            "`TextField(\"\", text: ..., prompt: ...)` is intentionally excluded to avoid false positives on prompt-only text fields.",
        ],
        references: &["https://developer.apple.com/documentation/xcode/localizing-and-varying-text-with-a-string-catalog"],
        source: Community,
        on_by_default: true,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the syntax tree decides")]
        if !file.text.contains("\"\"") || !file.text.contains("SwiftUI") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let has_swiftui_import = imports_swiftui(file);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the syntax tree decides")]
        if !has_swiftui_import && !file.text.contains("SwiftUI.") {
            return Ok(());
        }
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((callee, arguments)) = constructor(file, call) else { continue };
            let (token, qualified_swiftui) = match *file.code_of(callee) {
                [token] => (token, false),
                [module, dot, token] if unquoted(file.code_text(module)) == "SwiftUI" && file.code_text(dot) == "." => {
                    (token, true)
                }
                _ => continue,
            };
            if !qualified_swiftui && !has_swiftui_import {
                continue;
            }
            let candidate = unquoted(file.code_text(token));
            let Some(&name) = EMPTY_LABEL_CONTROLS.iter().find(|&&control| control == candidate) else {
                continue;
            };
            let root = if qualified_swiftui { "SwiftUI" } else { name };
            if file.bindings().hides(root, syntax.nodes[callee].start as usize) {
                continue;
            }
            let args = syntax.children(arguments);
            let Some(first) = args.first() else { continue };
            let Some(literal) = unlabeled_string(file, first) else { continue };
            if !is_empty_string_literal(file, literal) {
                continue;
            }
            if name == "TextField"
                && args.iter().any(|arg| {
                    argument_label(file, arg) == Some("prompt")
                        && argument_value(file, arg).is_some_and(|value| {
                            syntax.kind(unwrap_grouped_expr(file, value)) != NodeKind::NilLiteralExpr
                        })
                })
            {
                continue;
            }
            let span = syntax.nodes[literal];
            reporter.report(
                span.start as usize,
                span.end as usize,
                format!(
                    "Avoid passing an empty string literal to `{name}`; it registers an empty key in String Catalogs—use `EmptyView()` or `Text(verbatim: \"\")` instead."
                ),
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nlet a = Text(verbatim: \"\")",
                "import SwiftUI\n\nlet b = Text(\"Hello\")",
                "import SwiftUI\n\nfunc field(_ query: Binding<String>) -> some View {\n  TextField(\"\", text: query, prompt: Text(\"Search\"))\n}",
                "import SwiftUI\n\nfunc toggle(_ isOn: Binding<Bool>) -> some View {\n  Toggle(isOn: isOn) { EmptyView() }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nlet a = Text(\"\")\n             ^^",
                "import SwiftUI\n\nfunc toggle(_ isOn: Binding<Bool>) -> some View {\n  Toggle(\"\", isOn: isOn)\n         ^^\n}",
                "import SwiftUI\n\nfunc field(_ query: Binding<String>) -> some View {\n  TextField(\"\", text: query)\n            ^^\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn inside_preview_macro(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    syntax.ancestors(node).any(|ancestor| {
        matches!(syntax.kind(ancestor), NodeKind::Decl(DeclKind::MacroExpansion) | NodeKind::MacroExpansionExpr)
            && file.code_of(ancestor).first().is_some_and(|&token| file.code_text(token) == "#Preview")
    })
}

fn next_modifier(file: &SourceFile, mut receiver: usize) -> Option<usize> {
    let syntax = &file.syntax;
    loop {
        let parent = syntax.parent(receiver)?;
        if syntax.children(parent).first() != Some(receiver) {
            return None;
        }
        receiver = match syntax.kind(parent) {
            NodeKind::MemberAccessExpr => {
                let call = syntax.parent(parent)?;
                return (syntax.children(call).first() == Some(parent) && modifier_call(file, call).is_some())
                    .then_some(call);
            }
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => parent,
            NodeKind::LabeledExpr => {
                let tuple = syntax.parent(parent)?;
                if grouped_expression(file, tuple) != Some(receiver) {
                    return None;
                }
                tuple
            }
            _ => return None,
        };
    }
}

fn has_disabled_true_modifier(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let mut current = call;
    while let Some(modifier) = next_modifier(file, current) {
        if let Some((_, name)) = modifier_call(file, modifier)
            && unquoted(file.token_text(name)) == "disabled"
            && let Some(arguments) = call_arguments(file, modifier)
            && let Some([arg]) = syntax.children(arguments).exact()
            && argument_label(file, arg).is_none()
            && let Some(value) = argument_value(file, arg)
        {
            let value = unwrap_grouped_expr(file, value);
            if syntax.kind(value) == NodeKind::BooleanLiteralExpr && node_text(file, value).trim() == "true" {
                return true;
            }
        }
        current = modifier;
    }
    false
}

fn is_cancel_role(file: &SourceFile, call: usize) -> bool {
    let Some(arguments) = call_arguments(file, call) else { return false };
    file.syntax.children(arguments).into_iter().any(|arg| {
        if argument_label(file, arg) != Some("role") {
            return false;
        }
        let Some(value) = argument_value(file, arg) else { return false };
        let value = unwrap_grouped_expr(file, value);
        file.syntax.kind(value) == NodeKind::MemberAccessExpr
            && last_code_token(file, value).is_some_and(|token| unquoted(file.token_text(token)) == "cancel")
    })
}

fn closure_argument_labeled(file: &SourceFile, call: usize, label: &str) -> (bool, Option<usize>) {
    let syntax = &file.syntax;
    if let Some(arguments) = call_arguments(file, call)
        && let Some(arg) = syntax.children(arguments).into_iter().find(|&arg| argument_label(file, arg) == Some(label))
    {
        return (true, closure_argument(file, arg));
    }
    let children = syntax.children(call);
    if let Some(trailing) = children
        .into_iter()
        .find(|&child| syntax.kind(child) == NodeKind::TrailingClosure && argument_label(file, child) == Some(label))
    {
        return (true, closure_argument(file, trailing));
    }
    (false, None)
}

fn button_action_closure(file: &SourceFile, call: usize) -> Option<usize> {
    let (has_action_arg, closure) = closure_argument_labeled(file, call, "action");
    if has_action_arg {
        return closure;
    }
    if has_argument_label(file, call, "intent") || has_argument_label(file, call, "configuration") {
        return None;
    }
    file.syntax.children(call).into_iter().find(|&child| file.syntax.kind(child) == NodeKind::ClosureExpr)
}

fn tap_gesture_closure(file: &SourceFile, call: usize) -> Option<usize> {
    let (has_perform_arg, closure) = closure_argument_labeled(file, call, "perform");
    if has_perform_arg {
        return closure;
    }
    file.syntax.children(call).into_iter().find(|&child| file.syntax.kind(child) == NodeKind::ClosureExpr)
}

fn is_empty_closure_without_comment(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    if syntax.kind(closure) != NodeKind::ClosureExpr {
        return false;
    }
    if syntax.children(closure).into_iter().any(|child| syntax.kind(child) != NodeKind::ClosureSignature) {
        return false;
    }
    let code = file.code_of(closure);
    let (Some(&open), Some(&close)) = (code.first(), code.last()) else {
        return false;
    };
    !has_comment_between(file, file.code_token(open).end(), file.code_token(close).start())
}

pub(super) struct EmptyButtonAction;

impl Norm for EmptyButtonAction {
    norm_meta! {
        id: "empty-button-action",
        group: Lint,
        description: "Implement the action closure of a SwiftUI `Button` or `.onTapGesture`, or explain with a comment why it is intentionally empty",
        references: &["https://developer.apple.com/documentation/swiftui/button"],
        source: Community,
        on_by_default: true,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the syntax tree decides")]
        if (!file.text.contains("Button") && !file.text.contains("onTapGesture")) || !file.text.contains("SwiftUI") {
            return Ok(());
        }
        let has_swiftui_import = imports_swiftui(file);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the syntax tree decides")]
        if !has_swiftui_import && !file.text.contains("SwiftUI.") {
            return Ok(());
        }
        for call in file.syntax.of_kind(NodeKind::FunctionCallExpr) {
            if let Some((_, root)) = view_call(file, call, "Button") {
                if (root != "SwiftUI" && !has_swiftui_import)
                    || inside_preview_macro(file, call)
                    || is_cancel_role(file, call)
                    || has_disabled_true_modifier(file, call)
                {
                    continue;
                }
                let Some(closure) = button_action_closure(file, call) else { continue };
                if is_empty_closure_without_comment(file, closure) {
                    let span = file.syntax.nodes[closure];
                    reporter.report(
                        span.start as usize,
                        span.end as usize,
                        "Implement this button's action or explain why it is intentionally empty with a comment.",
                    );
                    reporter.unless(Query::Global(root.to_string()));
                }
                continue;
            }
            if let Some((_, name)) = modifier_call(file, call)
                && unquoted(file.token_text(name)) == "onTapGesture"
            {
                if !has_swiftui_import || inside_preview_macro(file, call) || has_disabled_true_modifier(file, call) {
                    continue;
                }
                let Some(closure) = tap_gesture_closure(file, call) else { continue };
                if is_empty_closure_without_comment(file, closure) {
                    let span = file.syntax.nodes[closure];
                    reporter.report(
                        span.start as usize,
                        span.end as usize,
                        "Implement this tap gesture's action or explain why it is intentionally empty with a comment.",
                    );
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nfunc view(go: @escaping () -> Void) -> some View {\n  Button(action: go) { Text(\"Go\") }\n}",
                "import SwiftUI\n\nfunc view() -> some View {\n  Button(\"Cancel\", role: .cancel) {}\n}",
                "import SwiftUI\n\nfunc view() -> some View {\n  Button(\"No history\") {}\n    .disabled(true)\n}",
                "import SwiftUI\n\nfunc view() -> some View {\n  Button(action: { /* intentionally empty */ }) { Text(\"Go\") }\n}",
                "import SwiftUI\n\n#Preview {\n  Button(\"Demo\") {}\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nfunc view() -> some View {\n  Button(action: {}) { Text(\"Go\") }\n                 ^^\n}",
                "import SwiftUI\n\nfunc view() -> some View {\n  Button(\"Go\") {}\n               ^^\n}",
                "import SwiftUI\n\nfunc view() -> some View {\n  Text(\"Tap\").onTapGesture {}\n                           ^^\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests assert on the text of messages and sources")]
mod tests {
    use super::*;
    use crate::module::{Declared, Index, settled};
    use crate::project::{FileTargets, Layout, Package};

    const TEXT_BUNDLE_MANIFEST: &str = r#"
        let package = Package(name: "Demo", defaultLocalization: "en", targets: [
            .target(name: "App", resources: [.process("Resources")]),
            .target(name: "Other")
        ])
    "#;

    fn text_bundle_layout(manifest: &str) -> Layout {
        let mut layout = Layout::default();
        layout.add_package("", Package::read(&SourceFile::parse("Package.swift", manifest.to_string())));
        layout
    }

    fn text_bundle_findings(
        layout: Layout,
        path: &str,
        source: &str,
        other_files: &[(&str, &str)],
    ) -> Vec<crate::norm::Finding> {
        let files: Vec<_> = std::iter::once((path, source))
            .chain(other_files.iter().copied())
            .map(|(path, text)| SourceFile::parse(path, text.to_string()))
            .collect();
        let paths: Vec<_> = std::iter::once(path).chain(other_files.iter().map(|&(path, _)| path)).collect();
        let mut index = Index::build(files.iter().map(Declared::of));
        let (targets, assigned) = layout.file_targets(&paths);
        index.place_files(targets, assigned);
        let mut reporter = Reporter::new(SwiftUiTextBundle.id(), SwiftUiTextBundle.default_severity());
        assert_eq!(SwiftUiTextBundle.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn environment_findings(layout: Layout, sources: &[(&str, &str)]) -> Vec<crate::norm::Finding> {
        let files: Vec<_> = sources.iter().map(|(path, text)| SourceFile::parse(path, (*text).to_string())).collect();
        let paths: Vec<_> = sources.iter().map(|(path, _)| *path).collect();
        let mut index = Index::build(files.iter().map(Declared::of));
        let (targets, assigned) = layout.file_targets(&paths);
        index.place_files(targets, assigned);
        let norm = EnvironmentObjectNeverProvided;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn package_layout(target: &str) -> Layout {
        let manifest = format!("let package = Package(name: \"Demo\", targets: [{target}])");
        let package = Package::read(&SourceFile::parse("Package.swift", manifest));
        let mut layout = Layout::default();
        layout.add_package("", package);
        layout
    }

    fn xcode_app_layout() -> Layout {
        let project = r#"{
            objects = {
                F1 = {isa = PBXFileReference; path = App.swift; sourceTree = "<group>"; };
                B1 = {isa = PBXBuildFile; fileRef = F1; };
                G1 = {isa = PBXGroup; children = (F1, ); path = App; sourceTree = "<group>"; };
                S1 = {isa = PBXSourcesBuildPhase; files = (B1, ); };
                T1 = {isa = PBXNativeTarget; buildPhases = (S1, ); name = App; productType = com.apple.product-type.application; };
                P0 = {isa = PBXProject; mainGroup = G1; targets = (T1, ); };
            };
            rootObject = P0;
        }"#;
        let mut layout = Layout::default();
        layout.add_xcode("", project).expect("the app project is valid");
        layout
    }

    #[test]
    fn environmentObjectNeverProvided_ReportsRequiredObjectsInExecutableSwiftPackageTargets() {
        let view = "import SwiftUI\n\nstruct Screen { @EnvironmentObject var store: Store; @Environment(Store.self) var modern }";
        let model = "final class Store {}";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", view), ("Sources/App/Store.swift", model)],
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].norm, "environment-object-never-provided");
    }

    #[test]
    fn environmentObjectNeverProvided_ReportsRequiredObjectsInXcodeApplicationTargets() {
        let source = "import SwiftUI\n\nfinal class Store {}\nstruct Screen { @SwiftUI.EnvironmentObject var store: Store; @SwiftUI.Environment(Store.self) var modern }";
        let found = environment_findings(xcode_app_layout(), &[("App/App.swift", source)]);
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn environmentObjectNeverProvided_SkipsProvidedObjectsAndOptionalEnvironmentReads() {
        let view = "import SwiftUI\n\nstruct Screen { @EnvironmentObject var store: Store; @Environment(Store.self) var modern; @Environment(Store.self) var optional: Store?; @Environment(Store.self) var wrapped: Optional<Store>; @Environment(Store.self) var qualifiedWrapped: Swift.Optional<Store> }";
        let providers = "import SwiftUI\n\nlet typed: Store = Store()\nlet a = Screen().environmentObject(Store())\nlet b = Screen().environmentObject(typed)\nlet c = Screen().environment(Store())\n#Preview { Screen().environmentObject(Store()) }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[
                ("Sources/App/View.swift", view),
                ("Sources/App/App.swift", providers),
                ("Sources/App/Store.swift", "final class Store {}"),
            ],
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn environmentObjectNeverProvided_SkipsLibrariesTestsMissingManifestsAndExternalTypes() {
        let source = "import SwiftUI\n\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }";
        for (layout, path) in [
            (package_layout(".target(name: \"Kit\")"), "Sources/Kit/View.swift"),
            (package_layout(".testTarget(name: \"KitTests\")"), "Tests/KitTests/View.swift"),
            (Layout::default(), "View.swift"),
        ] {
            let found = environment_findings(layout, &[(path, source)]);
            assert!(found.is_empty(), "{path}: {found:?}");
        }

        let external = "import SwiftUI\nstruct Screen { @EnvironmentObject var settings: UserDefaults }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", external)],
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn environmentObjectNeverProvided_UnknownProvidersAndShadowedAttributesStaySilent() {
        let source = "import SwiftUI\n\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }";
        let unknown = "let app = Screen().environmentObject(unknownFactory())";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", source), ("Sources/App/App.swift", unknown)],
        );
        assert!(found.is_empty(), "{found:?}");

        let shadowed = "import SwiftUI\nstruct EnvironmentObject<T> {}\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", shadowed)],
        );
        assert!(found.is_empty(), "{found:?}");

        for shadowed in [
            "import SwiftUI\nstruct Environment<T> {}\nfinal class Store {}\nstruct Screen { @Environment(Store.self) var store }",
            "import SwiftUI\nstruct SwiftUI {}\nfinal class Store {}\nstruct Screen { @SwiftUI.EnvironmentObject var store: Store }",
            "final class Store {}\nstruct Screen { @EnvironmentObject var store: Store }",
        ] {
            let found = environment_findings(
                package_layout(".executableTarget(name: \"App\")"),
                &[("Sources/App/View.swift", shadowed)],
            );
            assert!(found.is_empty(), "{shadowed}: {found:?}");
        }

        for (view, shadow) in [
            (
                "import SwiftUI\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }",
                "struct EnvironmentObject<T> {}",
            ),
            (
                "import SwiftUI\nfinal class Store {}\nstruct Screen { @Environment(Store.self) var store }",
                "struct Environment<T> {}",
            ),
            (
                "import SwiftUI\nfinal class Store {}\nstruct Screen { @SwiftUI.EnvironmentObject var store: Store }",
                "struct SwiftUI {}",
            ),
        ] {
            let found = environment_findings(
                package_layout(".executableTarget(name: \"App\")"),
                &[("Sources/App/View.swift", view), ("Sources/App/Shadow.swift", shadow)],
            );
            assert!(found.is_empty(), "{shadow}: {found:?}");
        }

        let qualified_external =
            "import SwiftUI\nstruct Store {}\nstruct Screen { @EnvironmentObject var store: SDK.Store }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", qualified_external)],
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn environmentAttributeType_WithMisorderedParenthesesReturnsNone() {
        let file = SourceFile::parse("Malformed.swift", ") (".to_string());
        let close =
            file.code.iter().copied().find(|&token| file.code_text(token) == ")").expect("closing token exists");
        let open = file.code.iter().copied().find(|&token| file.code_text(token) == "(").expect("opening token exists");
        let attribute =
            crate::syntax::Attribute { name: "Environment".to_string(), first: close as usize, last: open as usize };

        assert!(environment_attribute_type(&file, &attribute).is_none());
    }

    #[test]
    fn swiftUiTextBundle_WithTitlesInALocalizedPackage_ReportsTheBundleFixForEachView() {
        let source = r#"
            import SwiftUI
            let text = Text("Hello", tableName: "Greetings", comment: "Welcome title")
            let label = Label("Title", systemImage: "star")
            let button = Button("Save") {}
            let interpolated = Text("Hello, \(name)")
        "#;
        let found =
            text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/App/View.swift", source, &[]);
        assert_eq!(
            found.iter().map(|finding| &source[finding.start..finding.end]).collect::<Vec<_>>(),
            ["Text", "Label", "Button", "Text"]
        );
        assert_eq!(found[0].message, "Pass `bundle: .module` to `Text` to load translations from this package.");
        assert_eq!(
            found[1].message,
            "Use `Text(..., bundle: .module)` in the `Label` title closure to load translations from this package."
        );
        assert_eq!(
            found[2].message,
            "Use `Text(..., bundle: .module)` in the `Button` label closure to load translations from this package."
        );

        let qualified = r##"let title = SwiftUI.Text.init(#"Hello"#)"##;
        let found =
            text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/App/View.swift", qualified, &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(&qualified[found[0].start..found[0].end], "Text");
    }

    #[test]
    fn swiftUiTextBundle_WithExplicitBundlesOrNonliteralTitles_ReportsNothing() {
        let source = r##"
            import SwiftUI
            let a = Text("Hello", bundle: .module)
            let b = Text("Hello", bundle: nil)
            let c = Text(verbatim: "Hello")
            let d = Text(variable)
            let e = Text("")
            let f = Text(#""#)
            let g = Text("One" + "Two")
            let label = Label { Text("Title", bundle: .module) } icon: { Image(systemName: "star") }
            let button = Button(String(localized: "Save", bundle: .module)) {}
            let translated = Label(String(localized: "Title", bundle: .module), systemImage: "star")
            let icon = Label(variable, systemImage: "star")
            let empty = Button("") {}
        "##;
        let found =
            text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/App/View.swift", source, &[]);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn swiftUiTextBundle_WithoutALocalizedPackageTarget_ReportsNothing() {
        let source = "import SwiftUI\nlet a = Text(\"Hello\")\nlet b = Label(\"Title\", systemImage: \"star\")\nlet c = Button(\"Save\") {}";
        let path = "Sources/App/View.swift";
        let mut xcode = Layout::default();
        xcode
            .add_xcode(
                "",
                r#"{
            rootObject = P;
            objects = {
                P = {isa = PBXProject; targets = (A,);};
                A = {isa = PBXNativeTarget; name = App; productType = com.apple.product-type.application;
                    fileSystemSynchronizedGroups = (S,);};
                S = {isa = PBXFileSystemSynchronizedRootGroup; path = Sources/App; sourceTree = SOURCE_ROOT;};
            };
        }"#,
            )
            .unwrap();
        assert_eq!(xcode.membership(path), Some(false));

        for (layout, path) in [
            (Layout::default(), path),
            (xcode, path),
            (text_bundle_layout(&TEXT_BUNDLE_MANIFEST.replace("defaultLocalization: \"en\",", "")), path),
            (text_bundle_layout(&TEXT_BUNDLE_MANIFEST.replace("[.process(\"Resources\")]", "[]")), path),
            (text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/Other/View.swift"),
            (text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/Implicit/View.swift"),
        ] {
            let found = text_bundle_findings(layout, path, source, &[]);
            assert!(found.is_empty(), "{path}: {found:?}");
        }
    }

    #[test]
    fn swiftUiTextBundle_WithoutASwiftUiInitializer_ReportsNothing() {
        let calls =
            "let a = Text(\"Hello\")\nlet b = Label(\"Title\", systemImage: \"star\")\nlet c = Button(\"Save\") {}";
        let path = "Sources/App/View.swift";
        let declared = "struct Text {}\nstruct Label {}\nstruct Button {}\nstruct SwiftUI {}";
        let shadowed = format!("import SwiftUI\n{declared}\n{calls}\nlet d = SwiftUI.Text(\"Hello\")");
        let locally_shadowed = "import SwiftUI\nfunc build(Text: (String) -> Int) { _ = Text(\"Hello\") }";
        for source in [calls, &shadowed, locally_shadowed, "import SwiftUI\nlet title = Other.Text(\"Hello\")"] {
            let found = text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), path, source, &[]);
            assert!(found.is_empty(), "{source}: {found:?}");
        }
        let cross_file = format!("import SwiftUI\n{calls}\nlet d = SwiftUI.Text(\"Hello\")");
        let found = text_bundle_findings(
            text_bundle_layout(TEXT_BUNDLE_MANIFEST),
            path,
            &cross_file,
            &[("Sources/App/Other.swift", declared)],
        );
        assert!(found.is_empty(), "{found:?}");
        let found = text_bundle_findings(
            text_bundle_layout(TEXT_BUNDLE_MANIFEST),
            path,
            &cross_file,
            &[("Sources/Other/Other.swift", declared)],
        );
        assert_eq!(found.len(), 4);
    }

    fn findings_at_deployment(source: &str, platform: Option<&str>, options: &Options) -> Vec<crate::norm::Finding> {
        let file = SourceFile::parse("Sources/App/View.swift", source.to_string());
        let mut index = Index::alone(&file);
        if let Some(platform) = platform {
            let manifest = format!(
                "let package = Package(name: \"App\", platforms: [{platform}], targets: [.target(name: \"App\")])"
            );
            let package = Package::read(&SourceFile::parse("Package.swift", manifest));
            let mut layout = Layout::default();
            layout.add_package("", package);
            let (targets, _) = layout.file_targets(&[]);
            let mut assigned = FileTargets::with_capacity(1);
            assigned.push([1]);
            index.place_files(targets, assigned);
        }
        let mut reporter = Reporter::new("deprecated-swiftui-api", DeprecatedSwiftUiApiNorm.default_severity());
        assert_eq!(DeprecatedSwiftUiApiNorm.check(&file, options, &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn deprecated_findings_with_global_shadow(source: &str, shadow: &str, platform: &str) -> Vec<crate::norm::Finding> {
        let sources = [source, shadow];
        let files: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(number, source)| {
                SourceFile::parse(&format!("Sources/App/File{number}.swift"), (*source).to_string())
            })
            .collect();
        let paths = ["Sources/App/File0.swift", "Sources/App/File1.swift"];
        let mut index = Index::build(files.iter().map(Declared::of));
        let manifest = format!(
            "let package = Package(name: \"App\", platforms: [{platform}], targets: [.executableTarget(name: \"App\")])"
        );
        let mut layout = Layout::default();
        layout.add_package("", Package::read(&SourceFile::parse("Package.swift", manifest)));
        let (targets, assigned) = layout.file_targets(&paths);
        index.place_files(targets, assigned);
        let norm = DeprecatedSwiftUiApiNorm;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn apis_option(apis: &[&str]) -> Options {
        let values = [(
            "apis".to_string(),
            toml::Value::Array(apis.iter().map(|api| toml::Value::String((*api).to_string())).collect()),
        )]
        .into_iter()
        .collect();
        Options { values, ..Options::default() }
    }

    fn has_deployment_guard(query: Option<&Query>) -> bool {
        match query {
            Some(Query::NotDeployedFrom(_)) => true,
            Some(Query::Either(first, second)) => {
                has_deployment_guard(Some(first)) || has_deployment_guard(Some(second))
            }
            _ => false,
        }
    }

    fn has_global_guard(query: Option<&Query>, name: &str) -> bool {
        match query {
            Some(Query::Global(root)) => root == name,
            Some(Query::Either(first, second)) => {
                has_global_guard(Some(first), name) || has_global_guard(Some(second), name)
            }
            _ => false,
        }
    }

    fn observable_findings(
        source: &str,
        other_sources: &[&str],
        platforms: Option<&[&str]>,
    ) -> Vec<crate::norm::Finding> {
        let sources: Vec<_> = std::iter::once(source).chain(other_sources.iter().copied()).collect();
        let files: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(number, source)| {
                SourceFile::parse(&format!("Sources/App/File{number}.swift"), (*source).to_string())
            })
            .collect();
        let mut index = Index::build(files.iter().map(Declared::of));
        if let Some(platforms) = platforms {
            let manifest = format!(
                "let package = Package(name: \"App\", platforms: [{}], targets: [.target(name: \"App\")])",
                platforms.join(", ")
            );
            let package = Package::read(&SourceFile::parse("Package.swift", manifest));
            let mut layout = Layout::default();
            layout.add_package("", package);
            let (targets, _) = layout.file_targets(&[]);
            let mut assigned = FileTargets::with_capacity(files.len());
            for _ in &files {
                assigned.push([1]);
            }
            index.place_files(targets, assigned);
        } else {
            index.place(Vec::new(), |_| 0);
        }
        let norm = PreferObservableMacro;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    const OBSERVATION_USAGE: &str = "import SwiftUI\n\nfinal class Store: ObservableObject {\n  @Published var value = 0\n}\n\nstruct Screen: View {\n  @StateObject private var owned = Store()\n  @ObservedObject var observed: Store\n  @EnvironmentObject var environment: Store\n  var body: some View { Text(String(owned.value)) }\n}";

    const OBSERVATION_PLATFORMS: [&str; 6] =
        [".iOS(.v17)", ".macOS(\"14.0\")", ".tvOS(.v17)", ".watchOS(.v10)", ".visionOS(.v1)", ".macCatalyst(.v17)"];

    #[test]
    fn preferObservableMacro_ReportsModelsPublishedPropertiesAndWrappersOnEverySupportedFamily() {
        for platform in OBSERVATION_PLATFORMS {
            let found = observable_findings(OBSERVATION_USAGE, &[], Some(&[platform]));
            assert_eq!(found.len(), 5, "{platform}: {found:?}");
            assert!(found.iter().all(|finding| has_deployment_guard(finding.unless.as_ref())));
        }

        let found = observable_findings(OBSERVATION_USAGE, &[], Some(&OBSERVATION_PLATFORMS));
        assert_eq!(found.len(), 5, "{found:?}");
    }

    #[test]
    fn preferObservableMacro_DoesNotRecommendTheMacroOrFlagPublishedInsideActors() {
        let actor = "actor Store: ObservableObject { @Published var value = 0 }";
        let file = SourceFile::parse("A.swift", actor.to_string());
        let norm = PreferObservableMacro;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());

        assert_eq!(norm.check(&file, &Options::default(), &mut reporter), Ok(()));
        assert!(reporter.findings.is_empty(), "{:?}", reporter.findings);
    }

    #[test]
    fn preferObservableMacro_ReportsObservableObjectWrappersWhenTheModelIsDeclaredInAnotherFile() {
        let view = "import SwiftUI\n\nstruct Screen: View {\n  @SwiftUI.StateObject private var owned: Store\n  @SwiftUI.ObservedObject var observed: Store\n  @SwiftUI.EnvironmentObject var environment: Store\n  var body: some View { EmptyView() }\n}";
        let model = "final class Store: Combine.ObservableObject { @Combine.Published var value = 0 }";

        let found = observable_findings(view, &[model], Some(&[".iOS(.v17)"]));

        assert_eq!(found.len(), 3, "{found:?}");
    }

    #[test]
    fn preferObservableMacro_ReportsPublishedInAnExtensionOfACrossFileModel() {
        let extension = "extension Store { @Published var value: Int { get { 0 } set {} } }";
        let model = "final class Store: ObservableObject {}";

        let found = observable_findings(extension, &[model], Some(&[".iOS(.v17)"]));

        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn preferObservableMacro_StaysSilentBelowTheIntroductionOrWhenDeploymentIsUnknown() {
        for platform in [
            ".iOS(.v16)",
            ".macOS(\"13.0\")",
            ".tvOS(.v16)",
            ".watchOS(.v9)",
            ".visionOS(\"0.9\")",
            ".macCatalyst(.v16)",
        ] {
            assert!(observable_findings(OBSERVATION_USAGE, &[], Some(&[platform])).is_empty(), "{platform}");
        }
        assert!(observable_findings(OBSERVATION_USAGE, &[], None).is_empty());
        assert!(observable_findings(OBSERVATION_USAGE, &[], Some(&[".iOS(.v17)", ".macOS(\"13.0\")"])).is_empty());
    }

    #[test]
    fn preferObservableMacro_SkipsShadowedProtocolAttributesAndWrappers() {
        let shadowed_protocol =
            "protocol ObservableObject {}\nclass Store: ObservableObject { @Published var value = 0 }";
        assert!(observable_findings(shadowed_protocol, &[], Some(&[".iOS(.v17)"])).is_empty());

        let source = "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen { @StateObject var store: Store; @ObservedObject var observed: Store; @EnvironmentObject var environment: Store; @Published var value = 0 }";
        let shadows =
            "struct StateObject {}\nstruct ObservedObject {}\nstruct EnvironmentObject {}\nstruct Published {}";
        let found = observable_findings(source, &[shadows], Some(&[".iOS(.v17)"]));
        assert_eq!(found.len(), 1, "only the project ObservableObject model remains: {found:?}");
        assert!(observable_findings(source, &["struct ObservableObject {}"], Some(&[".iOS(.v17)"])).is_empty());
    }

    #[test]
    fn preferObservableMacro_SkipsExternalModelsAndModernObservationSyntax() {
        let external = "import SwiftUI\n\nstruct Screen { @StateObject var store: ExternalStore; @ObservedObject var observed: ExternalStore; @EnvironmentObject var environment: ExternalStore }";
        assert!(observable_findings(external, &[], Some(&[".iOS(.v17)"])).is_empty());
        let qualified_external = "import SwiftUI\n\nstruct Screen { @StateObject var store: External.Store }";
        assert!(
            observable_findings(qualified_external, &["final class Store: ObservableObject {}"], Some(&[".iOS(.v17)"]))
                .is_empty()
        );

        let modern = "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen { @State private var store = Store(); @Bindable var editor: Store; @Environment(Store.self) private var environment }";
        assert!(observable_findings(modern, &[], Some(&[".iOS(.v17)"])).is_empty());
    }

    #[test]
    fn preferObservableMacro_ReportsLegacyWrappersForAProjectObservableModel() {
        let view = "import SwiftUI\n\nstruct Screen { @StateObject var store: Store }";
        let model = "@Observable final class Store {}";

        let found = observable_findings(view, &[model], Some(&[".iOS(.v17)"]));

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].message, "Use `@State` for a view-owned model after migrating its type to `@Observable`.");
    }

    #[test]
    fn deprecatedSwiftUiApi_ReportsEachApiWhenItsReplacementIsAvailable() {
        for (api, platforms, source) in [
            (
                "foregroundColor",
                [
                    ".iOS(.v15)",
                    ".macOS(\"12.0\")",
                    ".tvOS(.v15)",
                    ".watchOS(.v8)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v15)",
                ],
                "import SwiftUI\nText(\"A\").foregroundColor(.red)",
            ),
            (
                "cornerRadius",
                [
                    ".iOS(.v13)",
                    ".macOS(\"10.15\")",
                    ".tvOS(.v13)",
                    ".watchOS(.v6)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v13)",
                ],
                "import SwiftUI\nText(\"A\").cornerRadius(8)",
            ),
            (
                "NavigationView",
                [
                    ".iOS(.v16)",
                    ".macOS(\"13.0\")",
                    ".tvOS(.v16)",
                    ".watchOS(.v9)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v16)",
                ],
                "import SwiftUI\nNavigationView { Text(\"A\") }",
            ),
            (
                "onChange",
                [
                    ".iOS(.v17)",
                    ".macOS(\"14.0\")",
                    ".tvOS(.v17)",
                    ".watchOS(.v10)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v17)",
                ],
                "import SwiftUI\nview.onChange(of: value) { newValue in print(newValue) }",
            ),
        ] {
            for platform in platforms {
                let found = findings_at_deployment(source, Some(platform), &Options::default());
                assert_eq!(found.len(), 1, "{api} at {platform}: {found:?}");
                assert!(has_deployment_guard(found[0].unless.as_ref()), "{api}: {found:?}");
            }
        }
    }

    #[test]
    fn deprecatedSwiftUiApi_RecognizesShorthandOnChangeClosuresAndTheirModernTwoParameterForm() {
        let source =
            "import SwiftUI\nview.onChange(of: value) { print($0) }\nview.onChange(of: value) { print($0, $1) }";

        let found = findings_at_deployment(source, Some(".iOS(.v17)"), &Options::default());

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(Some(found[0].start), source.find("onChange"));
    }

    #[test]
    fn deprecatedSwiftUiApi_DirectCallSkipsACrossFileShadow() {
        let source = "import SwiftUI\nlet color = foregroundColor(.red)";
        let shadow = "func foregroundColor(_ color: Int) {}";

        assert!(deprecated_findings_with_global_shadow(source, shadow, ".iOS(.v17)").is_empty());
    }

    #[test]
    fn deprecatedSwiftUiApi_StaysSilentBelowEachReplacementIntroduction() {
        for (api, platforms, source) in [
            (
                "foregroundColor",
                [
                    ".iOS(.v14)",
                    ".macOS(\"11.0\")",
                    ".tvOS(.v14)",
                    ".watchOS(.v7)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v14)",
                ],
                "import SwiftUI\nText(\"A\").foregroundColor(.red)",
            ),
            (
                "cornerRadius",
                [
                    ".iOS(.v12)",
                    ".macOS(\"10.14\")",
                    ".tvOS(.v12)",
                    ".watchOS(.v5)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v12)",
                ],
                "import SwiftUI\nText(\"A\").cornerRadius(8)",
            ),
            (
                "NavigationView",
                [
                    ".iOS(.v15)",
                    ".macOS(\"12.0\")",
                    ".tvOS(.v15)",
                    ".watchOS(.v8)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v15)",
                ],
                "import SwiftUI\nNavigationView { Text(\"A\") }",
            ),
            (
                "onChange",
                [
                    ".iOS(.v16)",
                    ".macOS(\"13.0\")",
                    ".tvOS(.v16)",
                    ".watchOS(.v9)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v16)",
                ],
                "import SwiftUI\nview.onChange(of: value) { newValue in print(newValue) }",
            ),
        ] {
            for platform in platforms {
                assert!(
                    findings_at_deployment(source, Some(platform), &Options::default()).is_empty(),
                    "{api} at {platform}"
                );
            }
        }
    }

    #[test]
    fn deprecatedSwiftUiApi_RequiresEveryFileTargetToSupportTheReplacement() {
        let source = "import SwiftUI\nview.onChange(of: value) { newValue in print(newValue) }";

        assert!(findings_at_deployment(source, Some(".iOS(.v17), .macOS(\"13.0\")"), &Options::default()).is_empty());
        assert_eq!(findings_at_deployment(source, Some(".iOS(.v17), .macOS(\"14.0\")"), &Options::default()).len(), 1);
    }

    #[test]
    fn deprecatedSwiftUiApi_StaysSilentWhenDeploymentIsUnknown() {
        let source = "import SwiftUI\nText(\"A\").foregroundColor(.red)\nText(\"B\").cornerRadius(8)\nNavigationView { Text(\"C\") }\nview.onChange(of: value) { newValue in print(newValue) }";

        assert!(findings_at_deployment(source, None, &Options::default()).is_empty());
    }

    #[test]
    fn deprecatedSwiftUiApi_FiltersTheApisOptionAndIgnoresEmptyOrUnknownNames() {
        let source = "import SwiftUI\nText(\"A\").foregroundColor(.red)\nText(\"B\").cornerRadius(8)\nNavigationView { Text(\"C\") }";

        let found = findings_at_deployment(source, Some(".iOS(.v17)"), &apis_option(&["cornerRadius"]));
        assert_eq!(found.len(), 1);
        assert_eq!(&source[found[0].start..found[0].end], "cornerRadius");
        assert!(findings_at_deployment(source, Some(".iOS(.v17)"), &apis_option(&[])).is_empty());
        assert!(findings_at_deployment(source, Some(".iOS(.v17)"), &apis_option(&["unknown"])).is_empty());
    }

    #[test]
    fn deprecatedSwiftUiApi_RequiresSwiftUiAndSkipsShadowedOrModernForms() {
        let non_swiftui = "view.foregroundColor(.red)\nview.cornerRadius(8)\nNavigationView { Text(\"A\") }\nview.onChange(of: value) { newValue in print(newValue) }";
        assert!(findings_at_deployment(non_swiftui, Some(".iOS(.v17)"), &Options::default()).is_empty());

        let qualified = "let view = SwiftUI.Text(\"A\").foregroundColor(.red)\nlet navigation = SwiftUI.NavigationView { SwiftUI.Text(\"B\") }";
        let found = findings_at_deployment(qualified, Some(".iOS(.v17)"), &Options::default());
        assert_eq!(found.len(), 2);

        let shadowed = "import SwiftUI\nstruct NavigationView {}\nfunc foregroundColor(_ value: Int) {}\nstruct Custom {\n  func cornerRadius(_ value: Int) {}\n  func onChange(of value: Int, perform: (Int) -> Void) {}\n  func make() {\n    foregroundColor(1)\n    self.cornerRadius(8)\n    self.onChange(of: 1, perform: { _ in })\n  }\n}\nNavigationView()";
        assert!(findings_at_deployment(shadowed, Some(".iOS(.v17)"), &Options::default()).is_empty());

        let modern_on_change = "import SwiftUI\nview.onChange(of: value) { oldValue, newValue in print(oldValue, newValue) }\nview.onChange(of: value, initial: true) { print(value) }\nview.onChange(of: value) { print(value) }";
        assert!(findings_at_deployment(modern_on_change, Some(".iOS(.v17)"), &Options::default()).is_empty());
    }

    fn findings_in_mode<N: Norm>(norm: &N, source: &str, mode: LanguageMode) -> Vec<crate::norm::Finding> {
        let file = SourceFile::parse_in("A.swift", source.to_string(), mode);
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&file, &Options::default(), &mut reporter), Ok(()));
        reporter.findings
    }

    #[test]
    fn anyView_WithTypeAnnotationsAndConstructors_ReportsEachUse() {
        let source = "struct V: View {\n  var body: AnyView { AnyView(Text(\"Row\")) }\n  let rows: [SwiftUI.AnyView]\n}\nfunc row() -> SwiftUI /* module */ .AnyView { SwiftUI.AnyView.init(Text(\"Row\")) }";

        let found = settled(AnyView, &[source]);

        assert_eq!(found[0].len(), 5);
        assert!(found[0].iter().all(|finding| &source[finding.start..finding.end] == "AnyView"));
    }

    #[test]
    fn anyView_WithCommentsStringsAndUnrelatedMembers_ReportsNothing() {
        let source = "// AnyView(Text(\"Row\"))\nlet name = \"AnyView\"\nstruct Other { struct AnyView {} }\nlet row: Other.AnyView = Other.AnyView()";

        assert!(settled(AnyView, &[source])[0].is_empty());
    }

    #[test]
    fn anyView_WithCustomTypesInTheFileOrModule_ReportsOnlyTheSwiftUiType() {
        let source = "let local: AnyView = AnyView()\nlet erased: SwiftUI.AnyView\n";
        let declaration = "struct AnyView {}\n";
        let declared_here = format!("{declaration}{source}");

        for (source, found) in [
            (declared_here.as_str(), settled(AnyView, &[&declared_here])),
            (source, settled(AnyView, &[source, declaration])),
        ] {
            assert_eq!(found[0].len(), 1);
            assert_eq!(found[0][0].start, source.find("SwiftUI.").unwrap() + "SwiftUI.".len());
        }
    }

    #[test]
    fn forEachIdSelf_WithDifferentCallForms_ReportsEachSelfArgument() {
        let source = "ForEach(items, id: \\.self) { Text($0) }\nSwiftUI.ForEach(items, id: /* key */ \\.self, content: { Text($0) })\nForEach(0..<limit, id: \\.self) { Text(String($0)) }\nSwiftUI.ForEach<[String], String, Text>(items, id: \\.self) { Text($0) }";

        let found = settled(ForEachIdSelf, &[source]);

        let arguments: Vec<_> = found[0].iter().map(|finding| &source[finding.start..finding.end]).collect();
        assert_eq!(arguments, [r"id: \.self", r"id: /* key */ \.self", r"id: \.self", r"id: \.self"]);
    }

    #[test]
    fn forEachIdSelf_WithOtherIDsOrFixedRanges_ReportsNothing() {
        let source = "ForEach(items, id: \\.id) { Text($0.title) }\nForEach(items) { Text($0.title) }\nForEach(0..<10) { Text(String($0)) }\nForEach(0..<10, id: \\.self) { Text(String($0)) }\nSwiftUI.ForEach(-2 ..< 2, id: \\.self) { Text(String($0)) }\nOther.ForEach(items, id: \\.self) { Text($0) }\nForEach(items, content: makeRow(id: \\.self))";

        assert!(settled(ForEachIdSelf, &[source])[0].is_empty());
    }

    #[test]
    fn forEachIdSelf_WithACustomTypeInAnotherFile_ReportsOnlyTheSwiftUiCall() {
        let source = "ForEach(items, id: \\.self) { Text($0) }\nSwiftUI.ForEach(items, id: \\.self) { Text($0) }";

        let found = settled(ForEachIdSelf, &[source, "struct ForEach {}"]);

        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].start > source.find('\n').unwrap());
    }

    #[test]
    fn redundantMainActorOnView_WithDirectConformances_RemovesTheAttribute() {
        let source = concat!(
            "@MainActor\r\nstruct Row: View {}\r\n",
            "@MainActor final class Panel: Base, SwiftUI /* module */ .View {}\n",
            "@MainActor enum State: Equatable & View {}\n",
            "@MainActor actor Controller: View {}\n",
        );
        let expected = concat!(
            "struct Row: View {}\r\n",
            "final class Panel: Base, SwiftUI /* module */ .View {}\n",
            "enum State: Equatable & View {}\n",
            "actor Controller: View {}\n",
        );

        let found = settled(RedundantMainActorOnView, &[source]);

        assert_eq!(found[0].len(), 4);
        assert!(found[0].iter().all(|finding| &source[finding.start..finding.end] == "@MainActor"));
        let edits: Vec<_> = found[0].iter().flat_map(|finding| &finding.fix).collect();
        assert_eq!(crate::engine::apply(source, &edits), expected);
    }

    #[test]
    fn redundantMainActorOnView_WithInlineAndAdjacentComments_PreservesTheComments() {
        let source = r"struct Container {
  // Row
  @MainActor /* keep */ struct Row: View {}
  @MainActor // Panel
  struct Panel: View {}
  @available(*, deprecated) @MainActor struct State: View {}
}
";
        let expected = r"struct Container {
  // Row
  /* keep */ struct Row: View {}
  // Panel
  struct Panel: View {}
  @available(*, deprecated) struct State: View {}
}
";

        let found = settled(RedundantMainActorOnView, &[source]);

        assert_eq!(found[0].len(), 3);
        let edits: Vec<_> = found[0].iter().flat_map(|finding| &finding.fix).collect();
        assert_eq!(crate::engine::apply(source, &edits), expected);
    }

    #[test]
    fn redundantMainActorOnView_WithoutDirectConformance_ReportsNothing() {
        let source = r"@MainActor struct Row {}
@MainActor extension Row: View {}
@MainActor struct Indirect: CustomView {}
@MainActor struct Generic<T: View> {}
@MainActor struct Foreign: Other.View {}
@MainActor struct Explicit: nonisolated View {}
@MainActor protocol Refined: View {}
@MainActor func makeRow() -> some View {}
";

        assert!(settled(RedundantMainActorOnView, &[source])[0].is_empty());
    }

    #[test]
    fn redundantMainActorOnView_WithShadowedNames_SkipsOnlyTheShadowedConformance() {
        let source = "@MainActor struct Bare: View {}\n@MainActor struct Qualified: SwiftUI.View {}\n";
        for (shadow, expected) in
            [("protocol View {}", "@MainActor struct Qualified"), ("enum SwiftUI {}", "@MainActor struct Bare")]
        {
            let found = settled(RedundantMainActorOnView, &[source, shadow]);

            assert_eq!(found[0].len(), 1, "{shadow}");
            assert_eq!(Some(found[0][0].start), source.find(expected));
        }
        assert!(settled(RedundantMainActorOnView, &[source, "@globalActor actor MainActor {}"])[0].is_empty());

        let source = r"struct Outer {
  protocol View {}
  @MainActor struct Nested: View {}
}
struct Generic<SwiftUI> {
  @MainActor struct Nested: SwiftUI.View {}
}
@MainActor struct GenericRow<View>: View {}
";
        assert!(settled(RedundantMainActorOnView, &[source])[0].is_empty());
    }

    #[test]
    fn preferPreviewMacro_WithKnownSwiftModes_ReportsTheProtocolName() {
        let source = "import SwiftUI\nstruct Legacy_Previews: PreviewProvider {}";
        for mode in [LanguageMode::Swift5, LanguageMode::Swift5BareSlashRegex, LanguageMode::Swift6] {
            let found = findings_in_mode(&PreferPreviewMacro, source, mode);
            assert_eq!(found.len(), 1, "{mode:?}");
            assert_eq!(&source[found[0].start..found[0].end], "PreviewProvider");
            assert!(matches!(&found[0].unless, Some(Query::Global(root)) if root == "PreviewProvider"));
        }
    }

    #[test]
    fn preferPreviewMacro_WithUnknownModeOrShadowedNames_ReportsNothing() {
        let source = "import SwiftUI\nstruct Legacy_Previews: PreviewProvider {}";
        assert!(findings_in_mode(&PreferPreviewMacro, source, LanguageMode::Unknown).is_empty());
        assert!(
            settled(PreferPreviewMacro, &["struct PreviewProvider {}\nstruct Local: PreviewProvider {}"])[0].is_empty()
        );
        assert!(
            settled(
                PreferPreviewMacro,
                &["struct SwiftUI { struct PreviewProvider {} }\nstruct Local: SwiftUI.PreviewProvider {}"]
            )[0]
            .is_empty()
        );
    }

    #[test]
    fn expensiveInitInBody_ReportsOnlyDirectFormatterCreationInAViewBody() {
        let source = r#"let global = DateFormatter()
struct Row: View {
  let stored = DateFormatter()
  static let cached = Foundation.DateFormatter()
  func makeFormatter() -> DateFormatter { DateFormatter() }
  var body: some View {
    Button("Run") { _ = DateFormatter() }
    Text(DateFormatter().string(from: Date()))
  }
}
struct Other {
  var body: String { DateFormatter().string(from: Date()) }
}
"#;

        let found = settled(ExpensiveInitInBody, &[source]);

        assert_eq!(found[0].len(), 1);
        assert_eq!(&source[found[0][0].start..found[0][0].end], "DateFormatter");
    }

    #[test]
    fn expensiveInitInBody_RangesCallsToEachBodyAndSkipsCrossFileViewShadows() {
        let source = "let before = make()\nlet inside = Wrap(make())\nlet after = finish()";
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut calls: Vec<_> = file.syntax.of_kind(NodeKind::FunctionCallExpr).collect();
        calls.sort_unstable_by_key(|&call| file.syntax.nodes[call].start);
        let start = source.find("inside").expect("body start exists");
        let end = source.find("after").expect("body end exists");
        let found: Vec<_> =
            function_calls_within(&file.syntax, &calls, start, end).map(|call| node_text(&file, call)).collect();
        assert_eq!(found, ["Wrap(make())", "make()"]);

        for (view, shadow) in [
            ("import SwiftUI\nstruct Row: View { var body: some View { DateFormatter() } }", "protocol View {}"),
            (
                "import SwiftUI\nstruct Row: SwiftUI.View { var body: some View { Foundation.DateFormatter() } }",
                "struct SwiftUI {}",
            ),
        ] {
            assert!(settled(ExpensiveInitInBody, &[view, shadow])[0].is_empty(), "{shadow}");
        }
    }

    #[test]
    fn expensiveInitInBody_WithQualifiedFormatterAndViewExtension_ReportsTheBodyUse() {
        let source = r"struct Row: View {}
extension Row {
  var body: some View { Text(Foundation.DateFormatter().string(from: Date())) }
}
";

        let found = settled(ExpensiveInitInBody, &[source]);

        assert_eq!(found[0].len(), 1);
        assert_eq!(&source[found[0][0].start..found[0][0].end], "DateFormatter");
        assert!(has_global_guard(found[0][0].unless.as_ref(), "Foundation"));
        assert!(has_global_guard(found[0][0].unless.as_ref(), "View"));
    }

    #[test]
    fn expensiveInitInBody_WithNumberAndMeasurementFormatters_ReportsEachBodyUse() {
        for name in ["NumberFormatter", "MeasurementFormatter", "DateFormatter"] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  var body: some View {{\n    let formatter = {name}()\n    return Text(formatter.string(from: 1))\n  }}\n}}\n"
            );
            let qualified = source.replace(&format!("{name}()"), &format!("Foundation.{name}()"));

            assert_eq!(ranges(ExpensiveInitInBody, &[&source]), [name], "{name}");
            assert_eq!(ranges(ExpensiveInitInBody, &[&qualified]), [name], "{name}");
            let found = settled(ExpensiveInitInBody, &[&source]);
            assert_eq!(
                found[0][0].message,
                format!(
                    "Reuse a `{name}` from a stored property or helper instead of creating one while evaluating `View.body`."
                )
            );
        }
    }

    #[test]
    fn expensiveInitInBody_WithTheNewFormattersOutsideTheBodyEvaluation_ReportsNothing() {
        for name in ["NumberFormatter", "MeasurementFormatter"] {
            for body in [
                format!("static let formatter = {name}()\n  var body: some View {{ Text(\"a\") }}"),
                format!("let formatter = {name}()\n  var body: some View {{ Text(\"a\") }}"),
                format!("var body: some View {{ Button(\"a\") {{ _ = {name}() }} }}"),
                format!("var body: some View {{ Text(\"a\").onAppear {{ _ = {name}() }} }}"),
                format!("func make() -> {name} {{ {name}() }}\n  var body: some View {{ Text(\"a\") }}"),
                format!("var body: some View {{ Text(\"{name}()\") }}"),
                format!("var body: some View {{ Text(\"a\") }} // {name}()"),
                format!("var body: some View {{ Text(Other.{name}().format()) }}"),
                format!("var body: some View {{ Text(format.{name}().text) }}"),
                format!("var body: some View {{ Text({name}.shared.text) }}"),
                format!("var body: some View {{ Text({name}Style().text) }}"),
                format!("var body: some View {{ Text({name}(locale: locale).text) }}"),
            ] {
                let source = format!("import SwiftUI\nstruct Row: View {{\n  {body}\n}}\n");
                assert!(ranges(ExpensiveInitInBody, &[&source]).is_empty(), "{body}");
            }
            let outside =
                format!("import SwiftUI\nstruct Row {{\n  var body: String {{ {name}().string(from: 1) }}\n}}\n");
            assert!(ranges(ExpensiveInitInBody, &[&outside]).is_empty(), "{name}");
        }
    }

    #[test]
    fn expensiveInitInBody_WithAFormatterTypeOfTheSameNameInAnotherFile_ReportsNothing() {
        for name in ["NumberFormatter", "MeasurementFormatter"] {
            let view =
                format!("import SwiftUI\nstruct Row: View {{\n  var body: some View {{ Text({name}().text) }}\n}}\n");
            for shadow in [
                format!("struct {name} {{}}"),
                format!("final class {name} {{}}"),
                format!("typealias {name} = Custom"),
            ] {
                assert!(settled(ExpensiveInitInBody, &[&view, &shadow])[0].is_empty(), "{shadow}");
            }
            assert_eq!(settled(ExpensiveInitInBody, &[&view, "struct Unrelated {}"])[0].len(), 1);
            let local = format!(
                "import SwiftUI\nstruct {name} {{ var text: String {{ \"\" }} }}\nstruct Row: View {{\n  var body: some View {{ Text({name}().text) }}\n}}\n"
            );
            assert!(settled(ExpensiveInitInBody, &[&local])[0].is_empty(), "{name}");
        }
    }

    #[test]
    fn expensiveInitInBody_WithAllAlignedFoundationFormatters_ReportsEachBodyUseAndRespectsShadowing() {
        for name in [
            "ISO8601DateFormatter",
            "ByteCountFormatter",
            "ListFormatter",
            "DateComponentsFormatter",
            "DateIntervalFormatter",
            "RelativeDateTimeFormatter",
            "PersonNameComponentsFormatter",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  var body: some View {{\n    Text({name}().description)\n  }}\n}}\n"
            );
            let qualified = source.replace(&format!("{name}()"), &format!("Foundation.{name}()"));

            assert_eq!(ranges(ExpensiveInitInBody, &[&source]), [name], "{name}");
            assert_eq!(ranges(ExpensiveInitInBody, &[&qualified]), [name], "{name}");
            let shadow = format!("struct {name} {{}}");
            assert!(settled(ExpensiveInitInBody, &[&source, &shadow])[0].is_empty(), "{name}");
            assert_eq!(settled(ExpensiveInitInBody, &[&source, "struct Unrelated {}"])[0].len(), 1, "{name}");
        }
    }

    fn ranges<N: Norm>(norm: N, sources: &[&str]) -> Vec<String> {
        settled(norm, sources)[0].iter().map(|finding| sources[0][finding.start..finding.end].to_string()).collect()
    }

    fn rows_in(container: &str, content: &str) -> String {
        format!(
            "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    {container} {{\n      ForEach(items) {{ item in\n        {content}\n      }}\n    }}\n  }}\n}}\n"
        )
    }

    #[test]
    fn foreachConstantViews_AndSiblingSwiftUiNorms_HaveExpectedPendingState() {
        assert!(!ForEachConstantViews.pending());
        assert!(ForEachConstantViews.on_by_default());
        assert!(!SyncReadOnMain.pending());
        assert!(SyncReadOnMain.on_by_default());
        assert!(!GuardedLayoutWrite.pending());
        assert!(GuardedLayoutWrite.on_by_default());
        assert!(UnstableIdentifiableId.pending());
        assert!(!ForEachComputedData.pending());
        assert!(!ForEachComputedData.on_by_default());
        assert!(SwiftUiConditionalModifierExtension.pending());
    }

    #[test]
    fn foreachConstantViews_WithALoneIfInEachLazyContainer_ReportsTheIfKeywordWithTheContainer() {
        for (container, name) in [
            ("List", "List"),
            ("LazyVStack", "LazyVStack"),
            ("LazyHStack", "LazyHStack"),
            ("SwiftUI.List", "List"),
            ("LazyVStack(spacing: 8)", "LazyVStack"),
            ("List(selection: $picked)", "List"),
        ] {
            let source = rows_in(container, "if item.isVisible { Text(item.name) }");

            let found = settled(ForEachConstantViews, &[&source]);

            assert_eq!(found[0].len(), 1, "{container}");
            assert_eq!(&source[found[0][0].start..found[0][0].end], "if", "{container}");
            assert_eq!(
                found[0][0].message,
                format!(
                    "Give each `ForEach` element in `{name}` a constant number of views: this `if` has no `else`, so a row can be empty. Wrap the condition in a `VStack`, `HStack` or `ZStack`, or filter the collection first."
                ),
                "{container}"
            );
        }
    }

    #[test]
    fn foreachConstantViews_WithAnAvailabilityConditionOnly_ReportsOnlyTheAvailableForm() {
        let unavailable = rows_in("List", "if #unavailable(iOS 17, *) { Text(item.name) }");
        assert!(ranges(ForEachConstantViews, &[&unavailable]).is_empty());
        for content in [
            "if #available(iOS 17, *) { Text(item.name) }",
            "if #available(iOS 17, *), #available(macOS 14, *) { Text(item.name) }",
        ] {
            let source = rows_in("List", content);

            let found = settled(ForEachConstantViews, &[&source]);

            assert_eq!(found[0].len(), 1, "{content}");
            assert_eq!(&source[found[0][0].start..found[0][0].end], "if", "{content}");
            assert!(found[0][0].message.contains("`#available`"), "{content}");
            assert!(found[0][0].message.contains("`AnyView`"), "{content}");
        }
        for content in [
            "if #available(iOS 17, *), item.isVisible { Text(item.name) }",
            "if item.isVisible, #available(iOS 17, *) { Text(item.name) }",
        ] {
            let source = rows_in("List", content);

            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["if"], "{content}");
        }
    }

    #[test]
    fn foreachConstantViews_WithATableRowsClosure_ReportsTheIf() {
        let source = "import SwiftUI\nstruct Grid: View {\n  var body: some View {\n    Table(items) {\n      TableColumn(\"a\") { Text($0.a) }\n    } rows: {\n      ForEach(items) { item in\n        if item.isVisible { TableRow(item) }\n      }\n    }\n  }\n}\n";

        assert_eq!(ranges(ForEachConstantViews, &[source]), ["if"]);
        assert!(settled(ForEachConstantViews, &[source])[0][0].message.contains("in `Table`"));
    }

    #[test]
    fn foreachConstantViews_WithAnOpenIfChain_ReportsOnlyAConditionThatCanMakeNoRow() {
        for content in [
            "if a { A() }",
            "if a { A() } else { }",
            "if a { A() } else { /* nothing */ }",
            "if a { A() } else if b { B() }",
            "if a { A() } else if b { B() } else { }",
            "if let value = item.value { A(value) }",
            "if a,\n          b { A() }",
            "if\n          a\n        {\n          A()\n        }",
        ] {
            let source = rows_in("List", content);
            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["if"], "{content}");
        }
        for content in [
            "if a { A() } else { B() }",
            "if a { A() } else if b { B() } else { C() }",
            "if a { A() } else if b { B() } else if c { C() } else { D() }",
        ] {
            let source = rows_in("List", content);
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{content}");
        }
    }

    #[test]
    fn foreachConstantViews_WithAnyViewContent_ReportsTheAnyViewName() {
        for content in [
            "AnyView(Text(\"a\"))",
            "return AnyView(Text(\"a\"))",
            "SwiftUI.AnyView(Text(\"a\"))",
            "AnyView.init(Text(\"a\"))",
            "AnyView(\n          Text(\"a\")\n        )",
        ] {
            let source = rows_in("LazyVStack", content);
            let found = settled(ForEachConstantViews, &[&source]);
            assert_eq!(found[0].len(), 1, "{content}");
            assert_eq!(&source[found[0][0].start..found[0][0].end], "AnyView", "{content}");
            assert_eq!(
                found[0][0].message,
                "Return a concrete view instead of `AnyView` from this `ForEach` in `LazyVStack`; SwiftUI cannot tell how many views each element makes and has to build the rows to find out.",
                "{content}"
            );
        }
        let two_returns = rows_in("List", "if a { return AnyView(A()) }\n        return AnyView(B())");
        assert_eq!(ranges(ForEachConstantViews, &[&two_returns]), ["AnyView", "AnyView"]);
        let both = rows_in("List", "if a { return AnyView(A()) }");
        assert_eq!(ranges(ForEachConstantViews, &[&both]), ["AnyView"]);
    }

    #[test]
    fn foreachConstantViews_WithAConditionOrAnyViewBesideOtherViews_ReportsIt() {
        for (content, found) in [
            ("Text(item.name)\n        if item.ok { Badge() }", vec!["if"]),
            ("let name = item.name\n        if name.isEmpty { Text(\"a\") }", vec!["if"]),
            ("if item.ok { Badge() }\n        Text(item.name)", vec!["if"]),
            ("Text(item.name)\n        AnyView(Badge())", vec!["AnyView"]),
            ("AnyView(Text(\"a\")).id(1)", vec!["AnyView"]),
            ("AnyView(Text(\"a\"))\n          .padding()\n          .background(Color.red)", vec!["AnyView"]),
            ("SwiftUI.AnyView(Text(\"a\")).padding()", vec!["AnyView"]),
            ("Group { if item.ok { Text(\"a\") } }", vec!["if"]),
            ("Group {\n          Text(\"a\")\n          AnyView(Badge())\n        }", vec!["AnyView"]),
            (
                "if item.a {\n          Text(\"x\")\n          AnyView(A())\n        } else {\n          Text(\"y\")\n        }",
                vec!["AnyView"],
            ),
            ("Text(\"a\")\n        if item.a { A() }\n        if item.b { B() }", vec!["if", "if"]),
        ] {
            let source = rows_in("List", content);
            assert_eq!(ranges(ForEachConstantViews, &[&source]), found, "{content}");
        }
        for content in [
            "Text(item.name)\n        if #unavailable(iOS 17, *) { Badge() }",
            "Text(item.name)\n        VStack { AnyView(Badge()) }",
            "Text(item.name)\n        Row(item: item) { if item.ok { Text(\"a\") } }",
            "Text(item.name)\n        if item.ok { A() } else { B() }",
        ] {
            let source = rows_in("List", content);
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{content}");
        }
        let group = rows_in("List", "Group { if item.ok { Text(\"a\") } }");
        assert!(settled(ForEachConstantViews, &[&group, "struct Group {}"])[0].is_empty());
    }

    #[test]
    fn foreachConstantViews_WithContentThatMakesAConstantNumberOfViews_ReportsNothing() {
        for content in [
            "VStack { if item.ok { Text(\"a\") } }",
            "HStack { if item.ok { Text(\"a\") } }",
            "ZStack { if item.ok { Text(\"a\") } }",
            "VStack { AnyView(Text(\"a\")) }",
            "Text(item.name)",
            "switch item.kind {\n        case .a: Text(\"a\")\n        default: Text(\"b\")\n        }",
            "if item.ok { Text(\"a\") }.padding()",
            "let erased = AnyView(Text(\"a\"))\n        Text(\"b\")",
            "Text(\"a\").onTapGesture { _ = items.map { return AnyView(Text(\"b\")) } }",
            "Row(item: item) { if item.ok { Text(\"a\") } }",
        ] {
            let source = rows_in("List", content);
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{content}");
        }
    }

    #[test]
    fn foreachConstantViews_OutsideALazyContainer_ReportsNothing() {
        let content = "if item.isVisible { Text(item.name) }";
        for container in [
            "VStack",
            "HStack",
            "ZStack",
            "ScrollView",
            "Group",
            "Form",
            "TabView",
            "NavigationStack",
            "Picker(\"p\", selection: $picked)",
            "Menu(\"m\")",
            "ScrollView { VStack",
        ] {
            let closing = if container.starts_with("ScrollView {") { "}" } else { "" };
            let source = format!("{}{closing}", rows_in(container, content));
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{container}");
        }
        for source in [
            "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }\n  }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    List {\n      VStack {\n        ForEach(items) { item in\n          if item.ok { Text(\"a\") }\n        }\n      }\n    }\n  }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    LazyVStack {\n      HStack {\n        ForEach(items) { item in\n          AnyView(Text(\"a\"))\n        }\n      }\n    }\n  }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    List(items) { item in\n      Text(item.name).background(ForEach(item.tags) { tag in if tag.ok { Text(\"a\") } })\n    }\n  }\n}\n",
        ] {
            assert!(ranges(ForEachConstantViews, &[source]).is_empty(), "{source}");
        }
    }

    #[test]
    fn foreachConstantViews_ThroughSectionsGroupsNestedForEachAndModifiers_FindsTheContainer() {
        let content = "if item.isVisible { Text(item.name) }";
        for source in [
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      Section(\"Items\") {{\n        ForEach(items) {{ item in\n          {content}\n        }}\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      Section {{\n        ForEach(items) {{ item in\n          {content}\n        }}\n      }} header: {{\n        Text(\"h\")\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      Group {{\n        ForEach(items) {{ item in\n          {content}\n        }}\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      ForEach(groups) {{ group in\n        ForEach(group.items) {{ item in\n          {content}\n        }}\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      ForEach(items) {{ item in\n        {content}\n      }}\n      .onDelete {{ _ in }}\n      .listRowSeparator(.hidden)\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      if showAll {{\n        ForEach(items) {{ item in\n          {content}\n        }}\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      switch mode {{\n      case .all:\n        ForEach(items) {{ item in\n          {content}\n        }}\n      default:\n        EmptyView()\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    ScrollView {{\n      LazyVStack(spacing: 8) {{\n        ForEach(items) {{ item in\n          {content}\n        }}\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\n@MainActor\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      ForEach(items) {{ item in\n        {content}\n      }}\n    }}\n  }}\n}}\n"
            ),
            format!(
                "import SwiftUI\n#Preview {{\n  List {{\n    ForEach(items) {{ item in\n      {content}\n    }}\n  }}\n}}\n"
            ),
        ] {
            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["if"], "{source}");
        }
    }

    #[test]
    fn foreachConstantViews_WithEachForEachForm_ReportsTheContentClosure() {
        for call in [
            "ForEach(items, id: \\.id) { item in\n        if item.ok { A() }\n      }",
            "ForEach(items, content: { item in\n        if item.ok { A() }\n      })",
            "ForEach(items, id: \\.id, content: { item in\n        if item.ok { A() }\n      })",
            "ForEach($items) { $item in\n        if item.ok { A() }\n      }",
            "ForEach(0..<3) { index in\n        if index > 0 { A() }\n      }",
            "SwiftUI.ForEach(items) { item in\n        if item.ok { A() }\n      }",
            "ForEach<[Item], Int, Text>(items, id: \\.id) { item in\n        if item.ok { A() }\n      }",
            "ForEach(\n        items,\n        id: \\.id\n      ) { item in\n        if item.ok { A() }\n      }",
            "ForEach(items) {\n        if $0.ok { A() }\n      }",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      {call}\n    }}\n  }}\n}}\n"
            );
            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["if"], "{call}");
        }
        for call in [
            "ForEach(items, content: makeRow)",
            "ForEach(items) { item in\n        #if DEBUG\n        if item.ok { A() }\n        #endif\n      }",
            "ForEach(items) { _ in }",
            "ForEach(items)",
            "Other.ForEach(items) { item in\n        if item.ok { A() }\n      }",
            "forEach(items) { item in\n        if item.ok { A() }\n      }",
            "ForEachRows(items) { item in\n        if item.ok { A() }\n      }",
            "items.ForEach { item in\n        if item.ok { A() }\n      }",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Rows: View {{\n  var body: some View {{\n    List {{\n      {call}\n    }}\n  }}\n}}\n"
            );
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{call}");
        }
    }

    fn helper_rows(helper: &str, shown: &str) -> String {
        format!(
            "import SwiftUI\nstruct Rows: View {{\n  {helper}\n  var body: some View {{\n    List {{ {shown} }}\n  }}\n}}\n"
        )
    }

    #[test]
    fn foreachConstantViews_WithAForEachInAHelperTheLazyContainerShows_ReportsItsRows() {
        let condition = "ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }";
        for (helper, shown, name) in [
            (format!("@ViewBuilder func rows() -> some View {{\n    {condition}\n  }}"), "rows()", "if"),
            (format!("@ViewBuilder func rows() -> some View {{\n    {condition}\n  }}"), "self.rows()", "if"),
            (format!("func rows() -> some View {{\n    {condition}\n  }}"), "rows()", "if"),
        ] {
            let source = helper_rows(&helper, shown);

            let found = settled(ForEachConstantViews, &[&source]);

            assert_eq!(ranges(ForEachConstantViews, &[&source]), [name], "{helper}");
            assert!(found[0][0].message.contains("lazy container"), "{helper}");
        }
    }

    #[test]
    fn foreachConstantViews_WithAForEachInAComputedPropertyTheLazyContainerShows_ReportsItsRows() {
        let condition = "ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }";
        let erased = "ForEach(items) { item in\n      AnyView(Text(\"a\"))\n    }";
        for (helper, name) in [
            (format!("var rows: some View {{\n    {erased}\n  }}"), "AnyView"),
            (format!("@ViewBuilder var rows: some SwiftUI.View {{\n    {erased}\n  }}"), "AnyView"),
            (format!("var rows: some View {{\n    Section {{ {condition} }}\n  }}"), "if"),
        ] {
            let source = helper_rows(&helper, "rows");

            assert_eq!(ranges(ForEachConstantViews, &[&source]), [name], "{helper}");
        }
    }

    #[test]
    fn foreachConstantViews_WithAHelperThatOnlyAnotherHelperNames_ReportsItsRows() {
        let rows = "var rows: some View {\n    ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }\n  }";
        for outer in [
            "var shown: some View { rows }",
            "func shown() -> some View { rows }",
            "var shown: some View { Section { self.middle() } }\n  func middle() -> some View { rows }",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Rows: View {{\n  {rows}\n  {outer}\n  var body: some View {{\n    List {{ shown{} }}\n  }}\n}}\n",
                if outer.starts_with("func") { "()" } else { "" }
            );

            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["if"], "{outer}");
        }
    }

    #[test]
    fn foreachConstantViews_WithTheHelpersInDifferentFiles_ReportsItsRows() {
        let owner = "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    List { shown }\n  }\n  var shown: some View { rows }\n}\n";
        let helper = "import SwiftUI\nextension Rows {\n  var rows: some View {\n    ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }\n  }\n}\n";

        let found = settled(ForEachConstantViews, &[owner, helper]);

        assert!(found[0].is_empty());
        assert_eq!(found[1].len(), 1);
        let hidden = "import SwiftUI\nextension Rows {\n  var shown: some View { rows }\n}\n";
        let list = "import SwiftUI\nstruct Rows: View {\n  var body: some View { List { shown } }\n}\n";
        assert_eq!(settled(ForEachConstantViews, &[helper, hidden, list])[0].len(), 1);
    }

    #[test]
    fn foreachConstantViews_WithAHelperNamedOnlyInsideAnotherViewOrAsAMember_ReportsNothing() {
        let rows = "var rows: some View {\n    ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }\n  }";
        let shown = |shown: &str, other: &str| {
            format!(
                "import SwiftUI\nstruct Rows: View {{\n  {rows}\n  {other}\n  var body: some View {{ List {{ {shown} }} }}\n}}\n"
            )
        };
        for source in [
            shown("VStack { rows }", ""),
            shown("Text(title).overlay { rows }", ""),
            shown("ForEach(items) { Text($0.rows) }", ""),
            shown("Text(model.rows)", ""),
            shown("Row(rows: items)", ""),
            shown("sheetRows", "var sheetRows: some View { VStack { rows } }"),
        ] {
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{source}");
        }
        for source in [
            shown("rows", ""),
            shown("self.rows", ""),
            shown("rows.padding()", ""),
            shown("Group { rows }", ""),
            shown("sheetRows", "var sheetRows: some View { Group { rows } }"),
        ] {
            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["if"], "{source}");
        }
    }

    #[test]
    fn foreachConstantViews_WithHelpersThatNameEachOther_EndsWithoutAFindingWhenNoContainerShowsThem() {
        let rows = "var rows: some View {\n    ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }\n    other\n  }";
        let other = "var other: some View { rows }";
        let unshown = format!(
            "import SwiftUI\nstruct Rows: View {{\n  {rows}\n  {other}\n  var body: some View {{ VStack {{ rows }} }}\n}}\n"
        );
        let shown = format!(
            "import SwiftUI\nstruct Rows: View {{\n  {rows}\n  {other}\n  var body: some View {{ List {{ other }} }}\n}}\n"
        );

        assert!(ranges(ForEachConstantViews, &[&unshown]).is_empty());
        assert_eq!(ranges(ForEachConstantViews, &[&shown]), ["if"]);
    }

    #[test]
    fn foreachConstantViews_WithAHelperInAnExtensionInAnotherFile_ReportsItInThatFile() {
        let owner = "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    LazyVStack { rows }\n  }\n}\n";
        let helper = "import SwiftUI\nextension Rows {\n  var rows: some View {\n    ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }\n  }\n}\n";

        let found = settled(ForEachConstantViews, &[owner, helper]);

        assert!(found[0].is_empty());
        assert_eq!(found[1].len(), 1);
        assert_eq!(&helper[found[1][0].start..found[1][0].end], "if");
        let other = "import SwiftUI\nstruct Other: View {\n  var body: some View {\n    LazyVStack { rows }\n  }\n}\n";
        assert!(settled(ForEachConstantViews, &[other, helper])[1].is_empty());
    }

    #[test]
    fn foreachConstantViews_WithAHelperTheLazyContainerDoesNotShow_ReportsNothing() {
        let condition = "ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }";
        let constant = "ForEach(items) { item in\n      VStack { if item.ok { Text(\"a\") } }\n    }";
        for (helper, shown) in [
            (format!("var rows: some View {{\n    {constant}\n  }}"), "rows"),
            (format!("var rows: some View {{\n    {condition}\n  }}"), "Text(\"rows\")"),
            (format!("func rows() -> [Item] {{\n    {condition}\n  }}"), "rows()"),
            (format!("var rows: Int {{\n    {condition}\n  }}"), "rows"),
            (format!("var rows: some View {{\n    VStack {{ {condition} }}\n  }}"), "rows"),
            (format!("var rows: some View {{\n    {condition}\n  }}"), "other"),
        ] {
            let source = helper_rows(&helper, shown);
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{helper} {shown}");
        }
        let in_stack = "import SwiftUI\nstruct Rows: View {\n  var rows: some View {\n    ForEach(items) { item in\n      if item.ok { Text(\"a\") }\n    }\n  }\n  var body: some View { VStack { rows } }\n}\n";
        assert!(ranges(ForEachConstantViews, &[in_stack]).is_empty());
    }

    #[test]
    fn foreachConstantViews_WithCommentsStringsAndNames_ReportsNothing() {
        let source = "import SwiftUI\n// List { ForEach(items) { item in if item.ok { A() } } }\nlet text = \"List { ForEach(items) { item in AnyView(A()) } }\"\nstruct Rows: View {\n  var body: some View {\n    List {\n      Text(\"ForEach(items) { item in if item.ok { A() } }\")\n    }\n  }\n}\n";

        assert!(ranges(ForEachConstantViews, &[source]).is_empty());
    }

    #[test]
    fn foreachConstantViews_WithTypesOfTheSameNameInTheFileOrAnotherFile_ReportsOnlyTheSwiftUiOnes() {
        let source = rows_in("List", "if item.ok { A() }");
        let any_view = rows_in("List", "AnyView(A())");

        for shadow in ["struct ForEach<T> {}", "struct List {}", "struct Section {}"] {
            let declared_here = format!("{shadow}\n{source}");
            let found_here = settled(ForEachConstantViews, &[&declared_here]);
            let found_elsewhere = settled(ForEachConstantViews, &[&source, shadow]);
            let group = shadow.contains("Section");
            assert_eq!(found_here[0].len(), usize::from(group), "{shadow}");
            assert_eq!(found_elsewhere[0].len(), usize::from(group), "{shadow}");
        }
        let found = settled(ForEachConstantViews, &[&any_view, "struct AnyView {}"]);
        assert!(found[0].is_empty());
        let found = settled(ForEachConstantViews, &[&any_view, "struct Other {}"]);
        assert_eq!(found[0].len(), 1);
        let declared_here = format!("struct AnyView {{}}\n{any_view}");
        assert!(settled(ForEachConstantViews, &[&declared_here])[0].is_empty());
        let qualified = rows_in("List", "SwiftUI.AnyView(A())");
        assert!(settled(ForEachConstantViews, &[&qualified, "struct SwiftUI {}"])[0].is_empty());
        let local = "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    let ForEach = Other.self\n    List {\n      ForEach(items) { item in\n        if item.ok { A() }\n      }\n    }\n  }\n}\n";
        assert!(settled(ForEachConstantViews, &[local])[0].is_empty());
    }

    #[test]
    fn foreachConstantViews_WhenEnabledOnlyForItsOwnQueries_AsksAboutTheNamesItReads() {
        let source = rows_in("SwiftUI.List", "SwiftUI.AnyView(A())");

        let found = settled_findings_unresolved(&source);

        assert_eq!(found.len(), 1);
        assert!(has_global_guard(found[0].unless.as_ref(), "SwiftUI"));
        let plain = rows_in("List", "AnyView(A())");
        let found = settled_findings_unresolved(&plain);
        for name in ["ForEach", "List", "AnyView"] {
            assert!(has_global_guard(found[0].unless.as_ref(), name), "{name}");
        }
    }

    fn settled_findings_unresolved(source: &str) -> Vec<crate::norm::Finding> {
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(ForEachConstantViews.id(), ForEachConstantViews.default_severity());
        assert_eq!(ForEachConstantViews.check(&file, &Options::default(), &mut reporter), Ok(()));
        reporter.findings
    }

    fn view_with(body: &str) -> String {
        format!("import SwiftUI\nstruct Row: View {{\n  var body: some View {{\n    {body}\n  }}\n}}\n")
    }

    fn read_ranges(source: &str) -> Vec<String> {
        ranges(SyncReadOnMain, &[source])
    }

    const MAIN_READ_MESSAGE: &str = "Do not call `Data(contentsOf:)` where the main thread runs it; the call blocks until the read finishes and the interface hangs. Read in `Task.detached`, a `nonisolated` async function or on a background queue and hand the result back.";

    #[test]
    fn syncReadOnMain_WithEachReadFormInAViewBody_ReportsTheWholeCall() {
        for call in [
            "Data(contentsOf: fileURL)",
            "Data(contentsOf: fileURL, options: .mappedIfSafe)",
            "String(contentsOf: fileURL)",
            "String(contentsOf: fileURL, encoding: .utf8)",
            "String(contentsOf: fileURL, usedEncoding: &encoding)",
            "NSData(contentsOf: fileURL)",
            "NSData(contentsOf: fileURL, options: [])",
            "Foundation.Data(contentsOf: fileURL)",
            "Swift.String(contentsOf: fileURL)",
            "Foundation.NSData(contentsOf: fileURL)",
            "Data.init(contentsOf: fileURL)",
            "Foundation.Data.init(contentsOf: fileURL)",
            "Data ( contentsOf : fileURL )",
            "Data(\n      contentsOf: fileURL,\n      options: .mappedIfSafe\n    )",
        ] {
            for wrapper in ["{}", "try? {}", "try! {}", "try {}"] {
                let source =
                    view_with(&format!("let value = {}\n    return Text(\"Row\")", wrapper.replace("{}", call)));
                assert_eq!(read_ranges(&source), [call], "{wrapper} {call}");
            }
        }
    }

    #[test]
    fn syncReadOnMain_WithTheKindOfReadItReports_NamesTheReadInTheMessage() {
        for (call, name) in [
            ("Data(contentsOf: fileURL)", "Data"),
            ("String(contentsOf: fileURL)", "String"),
            ("NSData(contentsOf: fileURL)", "NSData"),
            ("Foundation.Data(contentsOf: fileURL)", "Data"),
            ("Swift.String(contentsOf: fileURL)", "String"),
        ] {
            let source = view_with(&format!("_ = try? {call}\n    return Text(\"Row\")"));

            let found = settled(SyncReadOnMain, &[&source]);

            assert_eq!(found[0].len(), 1, "{call}");
            assert_eq!(
                found[0][0].message,
                MAIN_READ_MESSAGE.replace("`Data(contentsOf:)`", &format!("`{name}(contentsOf:)`")),
                "{call}"
            );
        }
    }

    #[test]
    fn syncReadOnMain_WithAnImplicitInitializerAndAnAnnotation_ReportsOnlyAReadType() {
        for (declaration, found) in [
            ("let value: Data = try! .init(contentsOf: fileURL)", Some(".init(contentsOf: fileURL)")),
            ("let value: Data? = try? .init(contentsOf: fileURL)", Some(".init(contentsOf: fileURL)")),
            ("let value: Foundation.Data = try! .init(contentsOf: fileURL)", Some(".init(contentsOf: fileURL)")),
            ("let value: NSData = .init(contentsOf: fileURL)!", None),
            ("let value: NSData? = .init(contentsOf: fileURL)", Some(".init(contentsOf: fileURL)")),
            (
                "let value: String = try! .init(contentsOf: fileURL, encoding: .utf8)",
                Some(".init(contentsOf: fileURL, encoding: .utf8)"),
            ),
            ("let value = try? .init(contentsOf: fileURL)", None),
            ("let value: Reader = .init(contentsOf: fileURL)", None),
            ("let value: [String] = .init(contentsOf: fileURL)", None),
            ("let value: Data = .init(fileURL)", None),
        ] {
            let source = view_with(&format!("{declaration}\n    return Text(\"Row\")"));
            let expected: Vec<&str> = found.into_iter().collect();
            assert_eq!(read_ranges(&source), expected, "{declaration}");
        }
    }

    #[test]
    fn syncReadOnMain_WithOtherArgumentsOrCallees_ReportsNothing() {
        for call in [
            "Data(contentsOfFile: path)",
            "Data(fileURL)",
            "Data(url: fileURL)",
            "Data(repeating: 0, count: 4)",
            "String(contentsOf: fileURL, encoding: .utf8).count",
            "Other.Data(contentsOf: fileURL)",
            "reader.Data(contentsOf: fileURL)",
            "data(contentsOf: fileURL)",
            "Database(contentsOf: fileURL)",
            "Data<Bytes>(contentsOf: fileURL)",
            "Array(contentsOf: fileURL)",
            "URLSession.shared.data(from: fileURL)",
            "reader.read(contentsOf: fileURL)",
        ] {
            let source = view_with(&format!("_ = {call}\n    return Text(\"Row\")"));
            let expected: Vec<String> = if call == "String(contentsOf: fileURL, encoding: .utf8).count" {
                vec!["String(contentsOf: fileURL, encoding: .utf8)".to_string()]
            } else {
                Vec::new()
            };
            assert_eq!(read_ranges(&source), expected, "{call}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAViewInitializerBodyOrExtension_Reports() {
        let init = "import SwiftUI\nstruct Row: View {\n  let data: Data?\n  init(fileURL: URL) {\n    data = try? Data(contentsOf: fileURL)\n  }\n  var body: some View { Text(\"Row\") }\n}\n";
        let extension_body = "import SwiftUI\nstruct Row: View {}\nextension Row {\n  var body: some View {\n    let data = try? Data(contentsOf: fileURL)\n    return Text(\"Row\")\n  }\n}\n";
        let qualified = "import SwiftUI\nstruct Row: SwiftUI.View {\n  var body: some View {\n    let data = try? Data(contentsOf: fileURL)\n    return Text(\"Row\")\n  }\n}\n";
        let nested_control = view_with(
            "if ready {\n      let data = try? Data(contentsOf: fileURL)\n    }\n    switch mode {\n    case .a: _ = try? Data(contentsOf: fileURL)\n    default: break\n    }\n    return Text(\"Row\")",
        );
        for source in [init, extension_body, qualified] {
            assert_eq!(read_ranges(source), ["Data(contentsOf: fileURL)"], "{source}");
        }
        assert_eq!(read_ranges(&nested_control).len(), 2);
        let found = settled(SyncReadOnMain, &[init]);
        assert_eq!(found[0][0].message, MAIN_READ_MESSAGE);
        assert!(has_global_guard(found[0][0].unless.as_ref(), "View"));
        assert!(has_global_guard(found[0][0].unless.as_ref(), "Data"));
    }

    #[test]
    fn syncReadOnMain_WithAViewPropertyHelperOrStaticMember_ReportsNothing() {
        for source in [
            "import SwiftUI\nstruct Row: View {\n  static let data = try? Data(contentsOf: fileURL)\n  var body: some View { Text(\"Row\") }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\") }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  static var body: Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\") }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View {\n    func read() -> Data? { try? Data(contentsOf: fileURL) }\n    return Text(\"Row\")\n  }\n}\n",
            "import SwiftUI\nstruct Row {\n  var body: Data? { try? Data(contentsOf: fileURL) }\n  init() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "import SwiftUI\nstruct Row: Equatable {\n  var body: Data? { try? Data(contentsOf: fileURL) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View {\n    let load = { try? Data(contentsOf: fileURL) }\n    return Text(\"Row\")\n  }\n}\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithTheMainThreadCallbacks_ReportsTheReadInsideThem() {
        for modifier in [
            ".onAppear { _ = try? Data(contentsOf: fileURL) }",
            ".onAppear(perform: { _ = try? Data(contentsOf: fileURL) })",
            ".onChange(of: value) { _ = try? Data(contentsOf: fileURL) }",
            ".onChange(of: value) { old, new in _ = try? Data(contentsOf: fileURL) }",
            ".onChange(of: value, initial: true) { _ = try? Data(contentsOf: fileURL) }",
            ".onChange(of: value, perform: { _ in _ = try? Data(contentsOf: fileURL) })",
            ".onChanged { _ in _ = try? Data(contentsOf: fileURL) }",
            ".onEnded { _ in _ = try? Data(contentsOf: fileURL) }",
            ".onDisappear { _ = try? Data(contentsOf: fileURL) }",
            ".onTapGesture { _ = try? Data(contentsOf: fileURL) }",
            ".onTapGesture(count: 2) { _ = try? Data(contentsOf: fileURL) }",
            ".onLongPressGesture { _ = try? Data(contentsOf: fileURL) }",
            ".onLongPressGesture(minimumDuration: 1, perform: { _ = try? Data(contentsOf: fileURL) })",
            ".onSubmit { _ = try? Data(contentsOf: fileURL) }",
            ".onSubmit(of: .search) { _ = try? Data(contentsOf: fileURL) }",
            ".onAppear { items.forEach { _ in _ = try? Data(contentsOf: fileURL) } }",
            ".onAppear { _ = items.map { try? Data(contentsOf: $0) } }",
            ".onAppear { _ = items.compactMap { try? String(contentsOf: $0) } }",
            ".onAppear {\n      if ready { _ = try? Data(contentsOf: fileURL) }\n    }",
            ".onAppear {\n      do { _ = try Data(contentsOf: fileURL) } catch {}\n    }",
        ] {
            let source = view_with(&format!("Text(\"Row\")\n      {modifier}"));
            assert_eq!(read_ranges(&source).len(), 1, "{modifier}");
        }
        let found = settled(SyncReadOnMain, &[&view_with(".onAppear { _ = try? Data(contentsOf: fileURL) }")]);
        assert_eq!(found[0].len(), 1);
        assert!(matches!(found[0][0].unless, Some(Query::Either(..))));
    }

    #[test]
    fn syncReadOnMain_WithWorkThatLeavesTheMainThread_ReportsNothing() {
        for modifier in [
            ".onAppear { Task.detached { _ = try? Data(contentsOf: fileURL) } }",
            ".onAppear { Task.detached(priority: .background) { _ = try? Data(contentsOf: fileURL) } }",
            ".onAppear { DispatchQueue.global().async { _ = try? Data(contentsOf: fileURL) } }",
            ".onAppear { DispatchQueue.global(qos: .utility).async { _ = try? Data(contentsOf: fileURL) } }",
            ".onAppear { DispatchQueue(label: \"io\").async { _ = try? Data(contentsOf: fileURL) } }",
            ".onAppear { queue.async { _ = try? Data(contentsOf: fileURL) } }",
            ".onReceive(publisher) { _ in _ = try? Data(contentsOf: fileURL) }",
            ".onAppear { let load = { try? Data(contentsOf: fileURL) } }",
            ".onAppear { Task { await load() }; _ = try? other() }",
        ] {
            let source = view_with(&format!("Text(\"Row\")\n      {modifier}"));
            assert!(read_ranges(&source).is_empty(), "{modifier}");
        }
    }

    #[test]
    fn syncReadOnMain_WithMainQueueDispatch_ReportsTheReadInsideIt() {
        for dispatch in [
            "DispatchQueue.main.async { _ = try? Data(contentsOf: fileURL) }",
            "DispatchQueue.main.sync { _ = try? Data(contentsOf: fileURL) }",
            "DispatchQueue.main.async(execute: { _ = try? Data(contentsOf: fileURL) })",
            "DispatchQueue.main.asyncAfter(deadline: .now() + 1) { _ = try? Data(contentsOf: fileURL) }",
            "Dispatch.DispatchQueue.main.async { _ = try? Data(contentsOf: fileURL) }",
        ] {
            for source in [
                format!("func load() {{\n  {dispatch}\n}}\n"),
                view_with(&format!("Text(\"Row\").onAppear {{ {dispatch} }}")),
                format!("final class Loader {{\n  func load() {{ {dispatch} }}\n}}\n"),
            ] {
                assert_eq!(read_ranges(&source), ["Data(contentsOf: fileURL)"], "{source}");
            }
        }
        for source in [
            "func load() { DispatchQueue.global().async { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { DispatchQueue.main.async { DispatchQueue.global().async { _ = try? Data(contentsOf: fileURL) } } }\n",
            "func load() { DispatchQueue.main.async { Task.detached { _ = try? Data(contentsOf: fileURL) } } }\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
        let source = "func load() { DispatchQueue.main.async { _ = try? Data(contentsOf: fileURL) } }\n";
        assert!(settled(SyncReadOnMain, &[source, "struct DispatchQueue {}"])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAButtonAction_ReportsTheReadInsideIt() {
        for button in [
            "Button(\"Load\") { _ = try? Data(contentsOf: fileURL) }",
            "Button { _ = try? Data(contentsOf: fileURL) } label: { Text(\"Load\") }",
            "Button(action: { _ = try? Data(contentsOf: fileURL) }) { Text(\"Load\") }",
            "Button(\"Load\", action: { _ = try? Data(contentsOf: fileURL) })",
            "Button(role: .destructive) { _ = try? Data(contentsOf: fileURL) } label: { Text(\"Load\") }",
            "SwiftUI.Button(\"Load\") { _ = try? Data(contentsOf: fileURL) }",
        ] {
            for source in [view_with(button), format!("func make() -> some View {{\n  {button}\n}}\n")] {
                assert_eq!(read_ranges(&source), ["Data(contentsOf: fileURL)"], "{source}");
            }
        }
        for source in [
            "func make() { Button(action: load) { Text(\"Load\") } }\n",
            "func make() { Button(\"Load\") { Task.detached { _ = try? Data(contentsOf: fileURL) } } }\n",
            "func make() { Button(\"Load\") { DispatchQueue.global().async { _ = try? Data(contentsOf: fileURL) } } }\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
        let source = "func make() { Button(\"Load\") { _ = try? Data(contentsOf: fileURL) } }\n";
        assert!(settled(SyncReadOnMain, &[source, "struct Button {}"])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithTheContentsOfFileAndObjectiveCReads_ReportsTheCall() {
        for call in [
            "String(contentsOfFile: path)",
            "String(contentsOfFile: path, encoding: .utf8)",
            "NSString(contentsOfFile: path, encoding: 4)",
            "NSString(contentsOf: fileURL, encoding: 4)",
            "NSMutableString(contentsOfFile: path, encoding: 4)",
            "NSData(contentsOfFile: path)",
            "NSMutableData(contentsOf: fileURL)",
            "NSArray(contentsOf: fileURL)",
            "NSArray(contentsOfFile: path)",
            "NSMutableArray(contentsOf: fileURL)",
            "NSDictionary(contentsOf: fileURL)",
            "NSDictionary(contentsOfFile: path)",
            "NSMutableDictionary(contentsOfFile: path)",
            "UIImage(contentsOfFile: path)",
            "NSImage(contentsOfFile: path)",
            "NSImage(contentsOf: fileURL)",
            "Foundation.NSArray(contentsOf: fileURL)",
        ] {
            let source = view_with(&format!("_ = {call}\n    return Text(\"Row\")"));
            assert_eq!(read_ranges(&source), [call], "{call}");
        }
        for call in [
            "Data(contentsOfFile: path)",
            "UIImage(contentsOf: fileURL)",
            "NSArray(contentsOfURL: fileURL)",
            "NSArray(url: fileURL)",
            "String(contentsOfSomething: path)",
        ] {
            let source = view_with(&format!("_ = {call}\n    return Text(\"Row\")"));
            assert!(read_ranges(&source).is_empty(), "{call}");
        }
        let message =
            settled(SyncReadOnMain, &[&view_with("_ = NSArray(contentsOfFile: path)\n    return Text(\"Row\")")]);
        assert_eq!(
            message[0][0].message,
            MAIN_READ_MESSAGE.replace("`Data(contentsOf:)`", "`NSArray(contentsOfFile:)`")
        );
    }

    #[test]
    fn syncReadOnMain_WithATypeAliasOfAReadType_ReportsTheCall() {
        let view = view_with("_ = Bytes(contentsOf: fileURL)\n    return Text(\"Row\")");
        for alias in [
            "typealias Bytes = Data",
            "typealias Bytes = Foundation.Data",
            "typealias Mid = Data\ntypealias Bytes = Mid",
        ] {
            assert_eq!(settled(SyncReadOnMain, &[&view, alias])[0].len(), 1, "{alias}");
        }
        let file_view = view_with("_ = Table(contentsOfFile: path)\n    return Text(\"Row\")");
        assert_eq!(settled(SyncReadOnMain, &[&file_view, "typealias Table = NSDictionary"])[0].len(), 1);
        for other in ["typealias Bytes = Blob", "struct Bytes { init(contentsOf: URL) {} }", "struct Other {}"] {
            assert!(settled(SyncReadOnMain, &[&view, other])[0].is_empty(), "{other}");
        }
        assert!(settled(SyncReadOnMain, &[&file_view, "typealias Table = NSData\nstruct Other {}"])[0].len() == 1);
        assert!(settled(SyncReadOnMain, &[&file_view, "typealias Table = UIImage"])[0].len() == 1);
    }

    #[test]
    fn syncReadOnMain_WithAViewStoredPropertyInitializer_ReportsTheRead() {
        for member in [
            "let data = try? Data(contentsOf: fileURL)",
            "var data = try? Data(contentsOf: fileURL)",
            "@State private var data = try? Data(contentsOf: fileURL)",
            "let data: Data? = try? Data(contentsOf: fileURL)",
            "private let text = try? String(contentsOfFile: path)",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  {member}\n  var body: some View {{ Text(\"Row\") }}\n}}\n"
            );
            assert_eq!(read_ranges(&source).len(), 1, "{member}");
        }
        for member in [
            "lazy var data = try? Data(contentsOf: fileURL)",
            "lazy var data: Data? = { try? Data(contentsOf: fileURL) }()",
            "let load = { try? Data(contentsOf: fileURL) }",
            "let load: () -> Data? = { try? Data(contentsOf: fileURL) }",
            "var load = { (url: URL) in try? Data(contentsOf: url) }",
            "let sizes = items.map { try? Data(contentsOf: $0) }",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  {member}\n  var body: some View {{ Text(\"Row\") }}\n}}\n"
            );
            assert_eq!(read_ranges(&source).len(), 1, "{member}");
        }
        for member in [
            "static let data = try? Data(contentsOf: fileURL)",
            "static let load = { try? Data(contentsOf: fileURL) }",
            "static lazy var data = try? Data(contentsOf: fileURL)",
            "var data: Data? { try? Data(contentsOf: fileURL) }",
            "let load: @Sendable () -> Data? = { try? Data(contentsOf: fileURL) }",
            "let load = { @Sendable in try? Data(contentsOf: fileURL) }",
            "nonisolated let load = { try? Data(contentsOf: fileURL) }",
            "nonisolated let data = try? Data(contentsOf: fileURL)",
            "let load = { Task.detached { try? Data(contentsOf: fileURL) } }",
            "lazy var data = Task.detached { try? Data(contentsOf: fileURL) }",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  {member}\n  var body: some View {{ Text(\"Row\") }}\n}}\n"
            );
            assert!(read_ranges(&source).is_empty(), "{member}");
        }
        let plain = "struct Row {\n  let data = try? Data(contentsOf: fileURL)\n}\n";
        assert!(read_ranges(plain).is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAReadInAStringInterpolation_ReportsTheRead() {
        for text in [
            "Text(\"\\(String(describing: try? Data(contentsOf: fileURL)))\")",
            "Text(\"size \\((try? Data(contentsOf: fileURL))?.count ?? 0)\")",
            "Text(\"\"\"\n      \\(String(describing: try? Data(contentsOf: fileURL)))\n      \"\"\")",
        ] {
            let source = view_with(text);
            assert_eq!(read_ranges(&source).len(), 1, "{text}");
        }
        let source = view_with(
            "ForEach(items) { _ in\n      Text(\"\\(String(describing: try? Data(contentsOf: fileURL)))\")\n    }",
        );
        assert_eq!(read_ranges(&source).len(), 1);
        let task = view_with("Text(\"Row\").task { print(\"\\(try? Data(contentsOf: fileURL))\") }");
        assert_eq!(read_ranges(&task).len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithAHelperMethodTheMainThreadCalls_ReportsTheReadInTheHelper() {
        for source in [
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View {\n    let data = load()\n    return Text(\"Row\")\n  }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\").task { _ = load() } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\").onAppear { Task { _ = load() } } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\").onAppear { _ = self.load() } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n  var body: some View { Text(\"Row\").onAppear { _ = load(fileURL) } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load(from url: URL) -> Data? { try? Data(contentsOf: url) }\n  var body: some View { Button(\"Go\") { _ = load(from: fileURL) } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  func load() -> Data? { read() }\n  var body: some View { Text(\"Row\").onAppear { _ = load() } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  static func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\").onAppear { _ = Self.load() } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"Row\").onAppear { _ = load() } }\n}\nextension Row {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Model {\n  nonisolated func raw() {}\n}\nfinal class Loader {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  @MainActor func load() { _ = read() }\n}\n",
            "final class Controller: UIViewController {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  override func viewDidLoad() { _ = read() }\n}\n",
        ] {
            assert_eq!(read_ranges(source).len(), 1, "{source}");
        }
        for source in [
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\").onAppear { Task.detached { _ = load() } } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\") }\n}\nstruct Other {\n  func go() { _ = load() }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\").onAppear { _ = other.load() } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  func load() -> Data? { load() }\n  var body: some View { Text(\"Row\") }\n}\n",
            "final class Loader {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  func load() { _ = read() }\n}\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAHelperMethodCalledFromAnotherFile_ReportsTheReadInTheHelper() {
        let helper = "extension Row {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n}\n";
        let body =
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"Row\").onAppear { _ = load() } }\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[helper, body])[0].len(), 1);
        let chained = "extension Row {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n}\n";
        let middle = "extension Row {\n  func load() -> Data? { read() }\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[chained, middle, body])[0].len(), 1);
        let loop_a =
            "extension Row {\n  func read() -> Data? { _ = load(); return try? Data(contentsOf: fileURL) }\n}\n";
        let loop_b = "extension Row {\n  func load() -> Data? { read() }\n}\n";
        assert!(settled(SyncReadOnMain, &[loop_a, loop_b])[0].is_empty());
        assert_eq!(settled(SyncReadOnMain, &[loop_a, loop_b, body])[0].len(), 1);
        let other_type = "struct Other {\n  func go() { _ = load() }\n}\n";
        assert!(settled(SyncReadOnMain, &[helper, other_type])[0].is_empty());
        let background =
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"Row\").task { _ = load() } }\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[helper, background])[0].len(), 1);
        let detached = "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"Row\").onAppear { Task.detached { _ = load() } } }\n}\n";
        assert!(settled(SyncReadOnMain, &[helper, detached])[0].is_empty());
        let main_class = "@MainActor\nfinal class Model {\n  func go() { _ = load() }\n}\nextension Model {\n  func load() -> Data? { nil }\n}\n";
        assert!(settled(SyncReadOnMain, &[helper, main_class])[0].is_empty());
        let model_helper = "extension Model {\n  func load() -> Data? { try? Data(contentsOf: fileURL) }\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[model_helper, main_class])[0].len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithOverloadsDifferingByLabels_ReportsOnlyTheOneCalled() {
        let overloads = "func load(from url: URL) -> Data? { try? Data(contentsOf: url) }\n  func load(at url: URL) -> Data? { try? String(contentsOf: url) }\n";
        let same_file = format!(
            "import SwiftUI\nstruct Row: View {{\n  {overloads}  var body: some View {{ Text(\"Row\").onAppear {{ _ = load(from: fileURL) }} }}\n}}\n"
        );
        assert_eq!(read_ranges(&same_file), ["Data(contentsOf: url)"]);
        let helpers = format!("extension Row {{\n  {overloads}}}\n");
        let body = "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"Row\").onAppear { _ = load(at: fileURL) } }\n}\n";
        assert_eq!(ranges(SyncReadOnMain, &[&helpers, body]), ["String(contentsOf: url)"]);
        let unlabeled = "extension Row {\n  func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n  func load(from url: URL) -> Data? { try? String(contentsOf: url) }\n}\n";
        let positional = "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"Row\").onAppear { _ = load(fileURL) } }\n}\n";
        assert_eq!(ranges(SyncReadOnMain, &[unlabeled, positional]), ["Data(contentsOf: url)"]);
        let chain = "extension Row {\n  func read(from url: URL) -> Data? { try? Data(contentsOf: url) }\n  func read(at url: URL) -> Data? { try? String(contentsOf: url) }\n  func load(from url: URL) -> Data? { read(from: url) }\n}\n";
        let loader = "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"Row\").onAppear { _ = load(from: fileURL) } }\n}\n";
        assert_eq!(ranges(SyncReadOnMain, &[chain, loader]), ["Data(contentsOf: url)"]);
    }

    #[test]
    fn syncReadOnMain_WithDefaultedParametersAndTrailingClosures_MatchesTheCall() {
        for (helper, call) in [
            ("func load(_ url: URL, retries: Int = 3) -> Data? { try? Data(contentsOf: url) }", "load(fileURL)"),
            (
                "func load(_ url: URL, retries: Int = 3) -> Data? { try? Data(contentsOf: url) }",
                "load(fileURL, retries: 2)",
            ),
            ("func load(then done: () -> Void) { _ = try? Data(contentsOf: fileURL) }", "load { }"),
            ("func load(_ url: URL, then done: () -> Void) { _ = try? Data(contentsOf: url) }", "load(fileURL) { }"),
        ] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  {helper}\n  var body: some View {{ Text(\"Row\").onAppear {{ _ = {call} }} }}\n}}\n"
            );
            assert_eq!(read_ranges(&source).len(), 1, "{call}");
        }
        let wrong = "import SwiftUI\nstruct Row: View {\n  func load(_ url: URL, retries: Int = 3) -> Data? { try? Data(contentsOf: url) }\n  var body: some View { Text(\"Row\").onAppear { _ = load(fileURL, delay: 1) } }\n}\n";
        assert!(read_ranges(wrong).is_empty());
    }

    #[test]
    fn syncReadOnMain_WithMainActorIsolation_ReportsTheReadInTheIsolatedCode() {
        for source in [
            "@MainActor\nfinal class Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Loader {\n  func load() { Task { _ = try? Data(contentsOf: fileURL) } }\n}\n",
            "@MainActor\nfinal class Loader {\n  func load() async { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Loader {\n  static func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Loader {\n  var data: Data? { try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Loader {\n  let data = try? Data(contentsOf: fileURL)\n}\n",
            "@MainActor\nfinal class Loader {\n  init() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nstruct Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nenum Loader {\n  static func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "final class Loader {\n  @MainActor func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "final class Loader {\n  @MainActor\n  func load() {\n    func inner() { _ = try? Data(contentsOf: fileURL) }\n    inner()\n  }\n}\n",
            "@MainActor\nfunc load() { _ = try? Data(contentsOf: fileURL) }\n",
            "@MainActor\nfinal class Loader {}\nextension Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nextension Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\n@Observable\nfinal class Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@preconcurrency @MainActor\nfinal class Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
        ] {
            assert_eq!(read_ranges(source), ["Data(contentsOf: fileURL)"], "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithCodeOffTheMainActor_ReportsNothing() {
        for source in [
            "final class Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "func load() { _ = try? Data(contentsOf: fileURL) }\n",
            "func load() async { _ = try? Data(contentsOf: fileURL) }\n",
            "@MainActor\nfinal class Loader {\n  nonisolated func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Loader {\n  nonisolated func load() { func inner() { _ = try? Data(contentsOf: fileURL) } }\n}\n",
            "@MainActor\nfinal class Loader {\n  @concurrent func load() async { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Loader {\n  deinit { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nfinal class Loader {\n  func load() {\n    Task.detached { _ = try? Data(contentsOf: fileURL) }\n    DispatchQueue.global().async { _ = try? Data(contentsOf: fileURL) }\n  }\n}\n",
            "@MainActor\nfinal class Loader {\n  func load() {\n    let read = { try? Data(contentsOf: fileURL) }\n    _ = read\n  }\n}\n",
            "actor Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@MainActor\nactor Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "nonisolated final class Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "@CustomActor\nfinal class Loader {\n  func load() { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "final class Loader {\n  func load(@MainActor handler: () -> Void) { _ = try? Data(contentsOf: fileURL) }\n}\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithUiKitLifecycleAndDataSourceMethods_ReportsTheReadInThem() {
        for method in [
            "override func viewDidLoad() {\n    super.viewDidLoad()\n    _ = try? Data(contentsOf: fileURL)\n  }",
            "override func viewWillAppear(_ animated: Bool) {\n    _ = try? Data(contentsOf: fileURL)\n  }",
            "func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {\n    _ = try? Data(contentsOf: fileURL)\n    return UITableViewCell()\n  }",
            "func collectionView(_ collectionView: UICollectionView, cellForItemAt indexPath: IndexPath) -> UICollectionViewCell {\n    _ = try? Data(contentsOf: fileURL)\n    return UICollectionViewCell()\n  }",
            "override func viewDidLoad() {\n    items.forEach { _ = try? Data(contentsOf: $0) }\n  }",
            "override func viewDidLoad() {\n    Task { _ = try? Data(contentsOf: fileURL) }\n  }",
        ] {
            let source = format!("final class Controller: UIViewController {{\n  {method}\n}}\n");
            assert_eq!(read_ranges(&source).len(), 1, "{method}");
        }
    }

    #[test]
    fn syncReadOnMain_WithOtherControllerMethods_ReportsNothing() {
        for method in [
            "override func viewDidAppear(_ animated: Bool) { _ = try? Data(contentsOf: fileURL) }",
            "override func viewWillDisappear(_ animated: Bool) { _ = try? Data(contentsOf: fileURL) }",
            "func viewDidLoad() { _ = try? Data(contentsOf: fileURL) }",
            "func viewWillAppear(_ animated: Bool) { _ = try? Data(contentsOf: fileURL) }",
            "func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) { _ = try? Data(contentsOf: fileURL) }",
            "func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { _ = try? Data(contentsOf: fileURL); return 0 }",
            "func collectionView(_ collectionView: UICollectionView, didSelectItemAt indexPath: IndexPath) { _ = try? Data(contentsOf: fileURL) }",
            "func tableView(cellForRowAt indexPath: IndexPath) { _ = try? Data(contentsOf: fileURL) }",
            "func load() { _ = try? Data(contentsOf: fileURL) }",
            "override func viewDidLoad() {\n    super.viewDidLoad()\n    Task.detached { _ = try? Data(contentsOf: fileURL) }\n    DispatchQueue.global().async { _ = try? Data(contentsOf: fileURL) }\n  }",
        ] {
            let source = format!("final class Controller: UIViewController {{\n  {method}\n}}\n");
            assert!(read_ranges(&source).is_empty(), "{method}");
        }
        let free = "func viewDidLoad() { _ = try? Data(contentsOf: fileURL) }\n";
        assert!(read_ranges(free).is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAnHttpUrlLiteral_ReportsInEveryContext() {
        let literal = "URL(string: \"https://example.com/a.json\")!";
        for source in [
            format!("func load() {{ _ = try? Data(contentsOf: {literal}) }}\n"),
            "func load() { _ = try? Data(contentsOf: URL(string: \"http://example.com/a.json\")!) }\n".to_string(),
            "func load() { _ = try? Data(contentsOf: URL(string: \"HTTPS://example.com/a.json\")!) }\n".to_string(),
            "func load() { _ = try? Data(contentsOf: URL(string: \"https://\\(host)/a.json\")!) }\n".to_string(),
            "func load() { _ = try? Data(contentsOf: Foundation.URL(string: \"https://example.com\")!) }\n".to_string(),
            "func load() { _ = try? Data(contentsOf: (URL(string: \"https://example.com\"))!) }\n".to_string(),
            "func load() { _ = try? Data(contentsOf: URL(string: \"https://example.com\", relativeTo: base)!) }\n"
                .to_string(),
            format!("func load() {{\n  let remote = {literal}\n  _ = try? Data(contentsOf: remote)\n}}\n"),
            format!("func load() {{\n  var remote = {literal}\n  _ = try? Data(contentsOf: remote)\n}}\n"),
            format!("let remote = {literal}\nfunc load() {{ _ = try? Data(contentsOf: remote) }}\n"),
            format!(
                "enum Source {{\n  static let remote = {literal}\n  static func load() {{ _ = try? Data(contentsOf: remote) }}\n}}\n"
            ),
            format!("func load() {{ Task {{ _ = try? Data(contentsOf: {literal}) }} }}\n"),
            format!("func load() {{ DispatchQueue.global().async {{ _ = try? Data(contentsOf: {literal}) }} }}\n"),
            format!("actor Loader {{\n  func load() {{ _ = try? Data(contentsOf: {literal}) }}\n}}\n"),
            format!("func load() {{ _ = try? String(contentsOf: {literal}) }}\n"),
            format!("func load() {{ _ = NSData(contentsOf: {literal}) }}\n"),
            format!("func load() {{ let data: Data = try! .init(contentsOf: {literal}) }}\n"),
        ] {
            let found = settled(SyncReadOnMain, &[&source]);
            assert_eq!(found[0].len(), 1, "{source}");
            assert!(found[0][0].message.starts_with("Do not read an `http` or `https` URL with `"), "{source}");
            assert!(found[0][0].message.ends_with("(contentsOf:)`; the call blocks its thread on the network. Fetch it with `URLSession` and await the data."), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAnHttpUrlThroughAPropertyFunctionOrInterpolation_ReportsTheNetworkMessage() {
        let literal = "URL(string: \"https://example.com/a.json\")!";
        for source in [
            format!("struct Loader {{\n  static let remote = {literal}\n  func load() {{ _ = try? Data(contentsOf: Self.remote) }}\n}}\n"),
            format!("struct Loader {{\n  static let remote = {literal}\n  func load() {{ _ = try? Data(contentsOf: Loader.remote) }}\n}}\n"),
            format!("struct Loader {{\n  let remote = {literal}\n  func load() {{ _ = try? Data(contentsOf: self.remote) }}\n}}\n"),
            format!("struct Loader {{\n  let remote = {literal}\n  func load() {{ _ = try? Data(contentsOf: remote) }}\n}}\n"),
            format!("struct Loader {{\n  var remote: URL {{ {literal} }}\n  func load() {{ _ = try? Data(contentsOf: remote) }}\n}}\n"),
            format!("struct Loader {{\n  var remote: URL {{\n    return {literal}\n  }}\n  func load() {{ _ = try? Data(contentsOf: self.remote) }}\n}}\n"),
            format!("struct Loader {{\n  func remote() -> URL {{ {literal} }}\n  func load() {{ _ = try? Data(contentsOf: remote()) }}\n}}\n"),
            format!("struct Loader {{\n  func remote() -> URL {{\n    return {literal}\n  }}\n  func load() {{ _ = try? Data(contentsOf: self.remote()) }}\n}}\n"),
            format!("func remote() -> URL {{ {literal} }}\nfunc load() {{ _ = try? Data(contentsOf: remote()) }}\n"),
            "func load() {\n  let scheme = \"https\"\n  _ = try? Data(contentsOf: URL(string: \"\\(scheme)://example.com/a\")!)\n}\n".to_string(),
            "struct Loader {\n  static let base = \"http://example.com\"\n  func load() { _ = try? Data(contentsOf: URL(string: \"\\(Self.base)/a\")!) }\n}\n".to_string(),
        ] {
            let found = settled(SyncReadOnMain, &[&source]);
            assert_eq!(found[0].len(), 1, "{source}");
            assert!(found[0][0].message.starts_with("Do not read an `http` or `https` URL with `"), "{source}");
        }
        for source in [
            format!("struct Loader {{\n  func remote(_ name: String) -> URL {{ {literal} }}\n  func load() {{ _ = try? Data(contentsOf: remote(\"a\")) }}\n}}\n"),
            format!("struct Loader {{\n  static var remote = {literal}\n  func load() {{ Self.remote = other; _ = try? Data(contentsOf: Self.remote) }}\n}}\n"),
            "func load() {\n  let scheme = \"ftp\"\n  _ = try? Data(contentsOf: URL(string: \"\\(scheme)://example.com/a\")!)\n}\n".to_string(),
            "func load(scheme: String) {\n  _ = try? Data(contentsOf: URL(string: \"\\(scheme)://example.com/a\")!)\n}\n".to_string(),
            format!("struct Other {{ static let remote = {literal} }}\nstruct Loader {{\n  func load() {{ _ = try? Data(contentsOf: Self.remote) }}\n}}\n"),
        ] {
            assert!(read_ranges(&source).is_empty(), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAnHttpUrlFromAnotherSource_ReportsNothingOffTheMainThread() {
        for source in [
            "func load() { _ = try? Data(contentsOf: URL(string: \"file:///tmp/a.json\")!) }\n",
            "func load() { _ = try? Data(contentsOf: URL(string: \"ftp://example.com/a.json\")!) }\n",
            "func load() { _ = try? Data(contentsOf: URL(string: \"ahttps://example.com\")!) }\n",
            "func load() { _ = try? Data(contentsOf: URL(string: address)!) }\n",
            "func load() { _ = try? Data(contentsOf: URL(string: \"\\(scheme)://example.com\")!) }\n",
            "func load() { _ = try? Data(contentsOf: URL(fileURLWithPath: \"https://example.com\")) }\n",
            "func load(remote: URL) { _ = try? Data(contentsOf: remote) }\n",
            "func load() {\n  var remote = URL(string: \"https://example.com\")!\n  remote = other\n  _ = try? Data(contentsOf: remote)\n}\n",
            "func load() {\n  let remote = URL(string: \"https://example.com\")!\n  func inner(remote: URL) { _ = try? Data(contentsOf: remote) }\n}\n",
            "func load() {\n  let remote = make(URL(string: \"https://example.com\")!)\n  _ = try? Data(contentsOf: remote)\n}\n",
            "func load() { _ = try? Data(contentsOf: cache.file(for: URL(string: \"https://example.com\")!)) }\n",
            "struct URL { init?(string: String) {} }\nfunc load() { _ = try? Data(contentsOf: URL(string: \"https://example.com\")!) }\n",
            "func load() { let text = \"Data(contentsOf: URL(string: \\\"https://example.com\\\")!)\" }\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAnHttpUrlOnTheMainThread_ReportsTheNetworkMessageOnce() {
        let source = view_with(
            "_ = try? Data(contentsOf: URL(string: \"https://example.com/a.json\")!)\n    return Text(\"Row\")",
        );

        let found = settled(SyncReadOnMain, &[&source]);

        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].message.starts_with("Do not read an `http` or `https` URL"));
    }

    #[test]
    fn syncReadOnMain_WithABundleResource_LeavesTheReadAlone() {
        for argument in [
            "Bundle.main.url(forResource: \"a\", withExtension: \"json\")!",
            "Bundle.module.url(forResource: \"a\", withExtension: \"json\")!",
            "bundle.url(forResource: \"a\", withExtension: \"json\")!",
            "Bundle(for: Row.self).url(forResource: \"a\", withExtension: nil)!",
            "(Bundle.main.url(forResource: \"a\", withExtension: \"json\"))!",
            "URL(fileURLWithPath: Bundle.main.path(forResource: \"a\", ofType: \"json\")!)",
            "resource",
        ] {
            let source = view_with(&format!(
                "let resource = Bundle.main.url(forResource: \"a\", withExtension: \"json\")!\n    _ = try? Data(contentsOf: {argument})\n    return Text(\"Row\")"
            ));
            assert!(read_ranges(&source).is_empty(), "{argument}");
        }
        let other = view_with("_ = try? Data(contentsOf: Bundle.main.bundleURL)\n    return Text(\"Row\")");
        assert_eq!(read_ranges(&other).len(), 1);
        let documents =
            view_with("_ = try? Data(contentsOf: directory.appendingPathComponent(\"a\"))\n    return Text(\"Row\")");
        assert_eq!(read_ranges(&documents).len(), 1);
    }

    #[test]
    fn syncReadOnMain_InPreviews_ReportsNothing() {
        for source in [
            "import SwiftUI\n#Preview {\n  let data = try? Data(contentsOf: fileURL)\n  Text(\"Row\")\n}\n",
            "import SwiftUI\n#Preview(\"Row\") {\n  Text(\"Row\").onAppear { _ = try? Data(contentsOf: fileURL) }\n}\n",
            "import SwiftUI\nstruct Row_Previews: PreviewProvider {\n  static var previews: some View {\n    let data = try? Data(contentsOf: fileURL)\n    return Text(\"Row\")\n  }\n}\n",
        ] {
            let expected = usize::from(source.contains("onAppear"));
            assert_eq!(read_ranges(source).len(), expected, "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithTheNamesInTheFileOrAnotherFile_ReportsOnlyTheFoundationReads() {
        let view = view_with("_ = try? Data(contentsOf: fileURL)\n    return Text(\"Row\")");
        let own = format!("struct Data {{\n  init(contentsOf location: String) {{}}\n}}\n{view}");
        assert!(settled(SyncReadOnMain, &[&own])[0].is_empty());
        for shadow in ["struct Data {}", "class Data {}", "typealias Data = Blob", "enum Data {}"] {
            assert!(settled(SyncReadOnMain, &[&view, shadow])[0].is_empty(), "{shadow}");
        }
        assert_eq!(settled(SyncReadOnMain, &[&view, "struct Other {}"])[0].len(), 1);
        assert!(settled(SyncReadOnMain, &[&view, "protocol View {}"])[0].is_empty());
        let qualified = "import SwiftUI\nstruct Row: SwiftUI.View {\n  var body: some View {\n    let data = try? Data(contentsOf: fileURL)\n    return Text(\"Row\")\n  }\n}\n";
        assert!(settled(SyncReadOnMain, &[qualified, "struct SwiftUI {}"])[0].is_empty());
        let qualified_read = "@MainActor\nfunc load() { _ = try? Foundation.Data(contentsOf: fileURL) }\n";
        assert!(settled(SyncReadOnMain, &[qualified_read, "struct Foundation {}"])[0].is_empty());
        let parameter = "@MainActor\nfunc load(Data: Reader) { _ = Data(contentsOf: fileURL) }\n";
        assert!(read_ranges(parameter).is_empty());
        let local = "@MainActor\nfunc load() {\n  struct String { init(contentsOf: URL) {} }\n  _ = String(contentsOf: fileURL)\n}\n";
        assert!(read_ranges(local).is_empty());
        let string_class = "@MainActor\nfunc load() { _ = try? String(contentsOf: fileURL) }\n";
        assert!(settled(SyncReadOnMain, &[string_class, "struct String {}"])[0].is_empty());
        let nsdata = "@MainActor\nfunc load() { _ = NSData(contentsOf: fileURL) }\n";
        assert!(settled(SyncReadOnMain, &[nsdata, "class NSData {}"])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithACallbackNameTheRunDeclaresItself_ReportsNothingInsideIt() {
        let source = view_with("Text(\"Row\").onAppear { _ = try? Data(contentsOf: fileURL) }");
        let custom = "extension View {\n  func onAppear(_ action: () -> Void) -> some View { self }\n}\n";
        let unrelated = "extension View {\n  func onDisappear(_ action: () -> Void) -> some View { self }\n}\n";

        assert!(settled(SyncReadOnMain, &[&source, custom])[0].is_empty());
        assert_eq!(settled(SyncReadOnMain, &[&source, unrelated])[0].len(), 1);
        let body = view_with("let data = try? Data(contentsOf: fileURL)\n    return Text(\"Row\")");
        assert_eq!(settled(SyncReadOnMain, &[&body, custom])[0].len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithEveryCallbackNameTheRunDeclaresItself_ReportsNothingInsideIt() {
        for callback in MAIN_CALLBACKS {
            let source = format!(
                "func run(_ job: Job, _ fileURL: URL) {{\n  job.{callback} {{ _ = try? Data(contentsOf: fileURL) }}\n}}\n"
            );
            let own = format!("struct Job {{\n  func {callback}(_ handler: () -> Void) {{}}\n}}\n");
            assert_eq!(settled(SyncReadOnMain, &[&source])[0].len(), 1, "{callback}");
            assert!(settled(SyncReadOnMain, &[&source, &own])[0].is_empty(), "{callback}");
        }
    }

    #[test]
    fn syncReadOnMain_WithCommentsStringsAndInterpolation_ReportsOnlyTheCall() {
        let source = view_with(
            "// Data(contentsOf: fileURL)\n    /* String(contentsOf: fileURL) */\n    let a = \"Data(contentsOf: fileURL)\"\n    let b = \"\"\"\n    NSData(contentsOf: fileURL)\n    \"\"\"\n    let c = \"read \\(name) with Data(contentsOf: \\(name))\"\n    let d = #\"Data(contentsOf: fileURL)\"#\n    return Text(a + b + c + d)",
        );
        assert!(read_ranges(&source).is_empty());
        let interpolated = view_with("Text(\"size \\((try? Data(contentsOf: fileURL))?.count ?? 0)\")");
        assert_eq!(read_ranges(&interpolated), ["Data(contentsOf: fileURL)"]);
        let outside =
            view_with("let size = (try? Data(contentsOf: fileURL))?.count ?? 0\n    return Text(\"size \\(size)\")");
        assert_eq!(read_ranges(&outside), ["Data(contentsOf: fileURL)"]);
    }

    #[test]
    fn syncReadOnMain_WithACollectionClosureInAMainActorFunction_ReportsTheRead() {
        let source = "@MainActor\nfunc load() { items.forEach { _ = try? Data(contentsOf: $0) } }\n";

        assert_eq!(read_ranges(source), ["Data(contentsOf: $0)"]);
    }

    #[test]
    fn syncReadOnMain_WithSeveralReadsAndMultiLineCalls_ReportsEachCallRange() {
        let source = view_with(
            "let a = try? Data(contentsOf: fileURL)\n    let b = try? String(\n      contentsOf: fileURL,\n      encoding: .utf8\n    )\n    let c = try? NSData(contentsOf: fileURL)\n    return Text(\"Row\")",
        );

        assert_eq!(
            read_ranges(&source),
            [
                "Data(contentsOf: fileURL)",
                "String(\n      contentsOf: fileURL,\n      encoding: .utf8\n    )",
                "NSData(contentsOf: fileURL)",
            ]
        );
    }

    #[test]
    fn syncReadOnMain_WithConditionalCompilationAndOptionalChaining_ReportsEveryClause() {
        let source = view_with(
            "#if os(iOS)\n    let a = try? Data(contentsOf: fileURL)\n    #else\n    let a = try? Data(contentsOf: macURL)\n    #endif\n    let size = (try? Data(contentsOf: fileURL))?.count\n    return Text(\"Row\")",
        );
        assert_eq!(read_ranges(&source).len(), 3);
    }

    #[test]
    fn syncReadOnMain_WithGenericsAndWrappers_ReportsNothing() {
        for source in [
            "@MainActor\nfunc load<Data>(_ value: Data) { _ = Wrapper<Data>(contentsOf: fileURL) }\n",
            "@MainActor\nfunc load() { _ = Result { try Data(contentsOf: fileURL) } }\n",
            "@MainActor\nfunc load() { _ = items.lazy.map { $0 }.first { _ in true } }\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_LeavesTestFilesOutByDefault() {
        let excluded = SyncReadOnMain.default_exclude();
        assert_eq!(excluded, ["**/*Tests.swift", "**/Tests/**", "**/*Tests/**"]);
        assert!(SyncReadOnMain.on_by_default());
        assert!(!SyncReadOnMain.pending());
    }

    fn panel(properties: &str, modifier: &str) -> String {
        format!(
            "import SwiftUI\nstruct Panel: View {{\n  {properties}\n  var body: some View {{\n    Color.clear\n      {modifier}\n  }}\n}}\n"
        )
    }

    fn geometry(action: &str) -> String {
        format!(".onGeometryChange(for: CGFloat.self, of: {{ $0.size.width }}) {{ newWidth in\n{action}\n      }}")
    }

    fn preference(action: &str) -> String {
        format!(".onPreferenceChange(SizeKey.self) {{ value in\n{action}\n      }}")
    }

    fn layout_ranges(source: &str) -> Vec<String> {
        ranges(GuardedLayoutWrite, &[source])
    }

    #[test]
    fn guardedLayoutWrite_WithAnUnguardedWriteToState_ReportsTheAssignment() {
        let state = "@State private var width: CGFloat = 0";
        for (modifier, written) in [
            (geometry("        width = newWidth"), "width = newWidth"),
            (geometry("        self.width = newWidth"), "self.width = newWidth"),
            (geometry("        width += newWidth"), "width += newWidth"),
            (geometry("        width = max(width, newWidth)"), "width = max(width, newWidth)"),
            (geometry("        width = newWidth * 2"), "width = newWidth * 2"),
            (
                ".onGeometryChange(for: CGFloat.self, of: { $0.size.width }, action: { width = $0 })".to_string(),
                "width = $0",
            ),
            (geometry("        width\n          =\n          newWidth"), "width\n          =\n          newWidth"),
        ] {
            assert_eq!(layout_ranges(&panel(state, &modifier)), [written], "{modifier}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithAWriteInAPreferenceChange_ReportsNothing() {
        let state = "@State private var width: CGFloat = 0";
        for modifier in [
            preference("        width = value"),
            preference("        self.width = value"),
            ".onPreferenceChange(SizeKey.self, perform: { width = $0 })".to_string(),
            ".onPreferenceChange(SizeKey.self, perform: { value in width = value })".to_string(),
        ] {
            assert!(layout_ranges(&panel(state, &modifier)).is_empty(), "{modifier}");
        }
        let binding = panel("@Binding var size: CGSize", ".onPreferenceChange(SizeKey.self) { size = $0 }");
        assert!(layout_ranges(&binding).is_empty());
    }

    #[test]
    fn guardedLayoutWrite_CitesOnlyApplesPages() {
        assert_eq!(
            GuardedLayoutWrite.references(),
            [
                "https://developer.apple.com/documentation/xcode/understanding-and-improving-swiftui-performance",
                "https://developer.apple.com/documentation/swiftui/view/ongeometrychange(for:of:action:)",
            ]
        );
        assert!(!GuardedLayoutWrite.description().contains("onPreferenceChange"));
        assert!(GuardedLayoutWrite.description().contains("threshold"));
    }

    #[test]
    fn guardedLayoutWrite_WithABindingOrAStateProperty_ReportsEachKind() {
        for properties in [
            "@Binding var width: CGFloat",
            "@State var width: CGFloat = 0",
            "@State private var width = CGFloat(0)",
            "@State\n  private var width: CGFloat = 0",
        ] {
            let source = panel(properties, &geometry("        width = newWidth"));
            assert_eq!(layout_ranges(&source), ["width = newWidth"], "{properties}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithTheMessage_NamesTheWriteAndTheCallback() {
        let source = panel("@State private var width: CGFloat = 0", &geometry("        self.width = newWidth"));

        let found = settled(GuardedLayoutWrite, &[&source]);

        assert_eq!(
            found[0][0].message,
            "Test whether the change is bigger than a threshold before writing `self.width` from `onGeometryChange`; a view's geometry can change often, and each write updates the views that depend on it."
        );
    }

    #[test]
    fn guardedLayoutWrite_WithAComparisonThatGuardsTheWrite_ReportsNothing() {
        let state = "@State private var width: CGFloat = 0";
        for action in [
            "        if abs(newWidth - width) > 1 { width = newWidth }",
            "        if newWidth != width { width = newWidth }",
            "        if width != newWidth {\n          width = newWidth\n        } else {\n          print(width)\n        }",
            "        if newWidth > 100 { width = newWidth }",
            "        if newWidth < 100 { width = newWidth }",
            "        if newWidth >= 100 { width = newWidth }",
            "        if newWidth <= 100 { width = newWidth }",
            "        if width == 0 { width = newWidth }",
            "        guard newWidth != width else { return }\n        width = newWidth",
            "        guard abs(newWidth - width) > 1 else { return }\n        width = newWidth",
            "        if newWidth == width { return }\n        width = newWidth",
            "        if newWidth == width {\n          return\n        }\n        width = newWidth",
            "        if ready && newWidth != width { width = newWidth }",
            "        if ready {\n          if newWidth != width { width = newWidth }\n        }",
            "        if newWidth != width {\n          withAnimation { width = newWidth }\n        }",
            "        if newWidth != width {\n          DispatchQueue.main.async { width = newWidth }\n        }",
            "        guard newWidth != width else { return }\n        withAnimation { width = newWidth }",
            "        guard newWidth != width else { return }\n        DispatchQueue.main.async { width = newWidth }",
        ] {
            for modifier in [geometry(action), preference(action)] {
                assert!(layout_ranges(&panel(state, &modifier)).is_empty(), "{modifier}");
            }
        }
    }

    #[test]
    fn guardedLayoutWrite_WithAFlagBoundToAComparison_ReportsNothing() {
        let state = "@State private var width: CGFloat = 0";
        for action in [
            "        let changed = abs(newWidth - width) > 1\n        if changed {\n          width = newWidth\n        }",
            "        let changed = newWidth != width\n        guard changed else { return }\n        width = newWidth",
            "        let unchanged = newWidth == width\n        if unchanged { return }\n        width = newWidth",
            "        let unchanged = newWidth == width\n        if !unchanged { width = newWidth }",
        ] {
            assert!(layout_ranges(&panel(state, &geometry(action))).is_empty(), "{action}");
        }
        for action in [
            "        let ready = isReady\n        if ready { width = newWidth }",
            "        var changed = newWidth != width\n        changed = true\n        if changed { width = newWidth }",
            "        if changed { width = newWidth }",
        ] {
            assert_eq!(layout_ranges(&panel(state, &geometry(action))).len(), 1, "{action}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithATransformThatIsNotANumberOrAGeometry_ReportsNothing() {
        let state = "@State private var isWide = false";
        for transform in ["Bool.self", "String.self", "Edge.Set.self"] {
            let modifier = format!(
                ".onGeometryChange(for: {transform}) {{ proxy in\n        proxy.size.width > 400\n      }} action: {{ wide in\n        isWide = wide\n      }}"
            );
            assert!(layout_ranges(&panel(state, &modifier)).is_empty(), "{transform}");
        }
        for transform in ["CGFloat", "Double", "Int", "CGSize", "CGRect", "CGPoint"] {
            let modifier = format!(
                ".onGeometryChange(for: {transform}.self) {{ proxy in\n        proxy.size\n      }} action: {{ value in\n        isWide = value\n      }}"
            );
            assert_eq!(layout_ranges(&panel(state, &modifier)), ["isWide = value"], "{transform}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithAFlagOrAGuardThatDoesNotCompare_StillReports() {
        let state = "@State private var width: CGFloat = 0";
        for action in [
            "        if ready { width = newWidth }",
            "        if let known { width = known }",
            "        guard ready else { return }\n        width = newWidth",
            "        if ready { return }\n        width = newWidth",
            "        if newWidth != width { print(width) }\n        width = newWidth",
            "        if newWidth != width {\n          print(width)\n        } else {\n          return\n        }\n        width = newWidth",
            "        if newWidth != width { _ = 1 }\n        width = newWidth",
        ] {
            assert_eq!(layout_ranges(&panel(state, &geometry(action))).len(), 1, "{action}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithAWriteThroughAKeyPath_ReportsTheWrite() {
        let state = "@State private var width: CGFloat = 0\n  var plain: CGFloat = 0";
        for (action, written) in [
            ("        self[keyPath: \\.width] = newWidth", "self[keyPath: \\.width] = newWidth"),
            ("        self[keyPath: \\Panel.width] = newWidth", "self[keyPath: \\Panel.width] = newWidth"),
        ] {
            assert_eq!(layout_ranges(&panel(state, &geometry(action))), [written], "{action}");
        }
        for action in [
            "        self[keyPath: \\.plain] = newWidth",
            "        other[keyPath: \\.width] = newWidth",
            "        if newWidth != width { self[keyPath: \\.width] = newWidth }",
        ] {
            assert!(layout_ranges(&panel(state, &geometry(action))).is_empty(), "{action}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithACallOfAFunctionThatWritesState_ReportsTheCall() {
        let function = "func apply(_ value: CGFloat) {\n    width = value\n  }";
        let properties = format!("@State private var width: CGFloat = 0\n  {function}");
        for (action, called) in [
            ("        apply(newWidth)", "apply(newWidth)"),
            ("        self.apply(newWidth)", "self.apply(newWidth)"),
            ("        withAnimation { apply(newWidth) }", "apply(newWidth)"),
        ] {
            assert_eq!(layout_ranges(&panel(&properties, &geometry(action))), [called], "{action}");
        }
        let found = settled(GuardedLayoutWrite, &[&panel(&properties, &geometry("        apply(newWidth)"))]);
        assert_eq!(
            found[0][0].message,
            "Test whether the change is bigger than a threshold before calling `apply` from `onGeometryChange`, which writes `width`; a view's geometry can change often, and each write updates the views that depend on it."
        );
        for action in [
            "        if newWidth != width { apply(newWidth) }",
            "        guard newWidth != width else { return }\n        apply(newWidth)",
            "        let changed = newWidth != width\n        if changed { apply(newWidth) }",
        ] {
            assert!(layout_ranges(&panel(&properties, &geometry(action))).is_empty(), "{action}");
        }
        let guarded = "@State private var width: CGFloat = 0\n  func apply(_ value: CGFloat) {\n    guard value != width else { return }\n    width = value\n  }";
        let local = "@State private var width: CGFloat = 0\n  func apply(_ value: CGFloat) {\n    var width = 0.0\n    width = value\n  }";
        let overloaded = format!("{properties}\n  func apply(_ value: Int) {{}}");
        let unrelated =
            "@State private var width: CGFloat = 0\n  func apply(_ value: CGFloat) {\n    print(value)\n  }";
        for properties in [guarded, local, unrelated, overloaded.as_str()] {
            let source = panel(properties, &geometry("        apply(newWidth)"));
            assert!(layout_ranges(&source).is_empty(), "{properties}");
        }
        let other = "struct Other {\n  func apply(_ value: CGFloat) {}\n}";
        let source = panel(&properties, &geometry("        other.apply(newWidth)"));
        assert!(layout_ranges(&source).is_empty());
        assert_eq!(layout_count(&[&panel(&properties, &geometry("        apply(newWidth)")), other]), 1);
    }

    #[test]
    fn guardedLayoutWrite_WithAnUnguardedWriteInAWrapper_ReportsTheWrite() {
        let state = "@State private var width: CGFloat = 0";
        for action in [
            "        DispatchQueue.main.async { width = newWidth }",
            "        withAnimation { width = newWidth }",
            "        SwiftUI.withAnimation { width = newWidth }",
            "        withAnimation(.easeOut) { width = newWidth }",
            "        DispatchQueue.main.async {\n          withAnimation { width = newWidth }\n        }",
        ] {
            assert_eq!(layout_ranges(&panel(state, &geometry(action))), ["width = newWidth"], "{action}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithAWriteInOtherNestedScopes_ReportsNothing() {
        let state = "@State private var width: CGFloat = 0";
        for action in [
            "        Task { width = newWidth }",
            "        items.forEach { _ in width = newWidth }",
            "        func apply() { width = newWidth }\n        apply()",
            "        let apply = { width = newWidth }\n        apply()",
            "        DispatchQueue.global().async { width = newWidth }",
            "        queue.async { width = newWidth }",
        ] {
            assert!(layout_ranges(&panel(state, &geometry(action))).is_empty(), "{action}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithMethodOnlyOrNonStateWrites_ReportsNothing() {
        let state = "@State private var width: CGFloat = 0\n  var plain: CGFloat = 0\n  let flag = false\n  @State private var model = Model()";
        for action in [
            "        update(newWidth)",
            "        self.update(newWidth)",
            "        width.formRound()",
            "        flags.toggle()",
            "        var latest: CGFloat = 0\n        latest = newWidth",
            "        plain = newWidth",
            "        self.plain = newWidth",
            "        unknown = newWidth",
            "        other.width = newWidth",
            "        values[0] = newWidth",
            "        optional?.width = newWidth",
            "        width == newWidth",
            "        _ = newWidth",
            "        print(\"width = newWidth\")",
            "        // width = newWidth",
            "        let text = \"width = newWidth\"",
            "        let local = Local()\n        local.width = newWidth",
        ] {
            assert!(layout_ranges(&panel(state, &geometry(action))).is_empty(), "{action}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithWritesOutsideTheActionClosure_ReportsNothing() {
        let state = "@State private var width: CGFloat = 0";
        for modifier in [
            ".onGeometryChange(for: CGFloat.self, of: { value in width = value.size.width }) { _ in }".to_string(),
            ".onTapGesture { width = 1 }".to_string(),
            ".onAppear { width = 1 }".to_string(),
            ".onChange(of: width) { width = 2 }".to_string(),
            ".onReceive(publisher) { width = $0 }".to_string(),
            ".onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { _ in }".to_string(),
        ] {
            assert!(layout_ranges(&panel(state, &modifier)).is_empty(), "{modifier}");
        }
        let outside = "import SwiftUI\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    width = 1\n    return Color.clear\n  }\n}\n";
        assert!(layout_ranges(outside).is_empty());
    }

    #[test]
    fn guardedLayoutWrite_WithObservableReceivers_ReportsOnlyKnownObservableTypes() {
        let layout = geometry("        model.width = newWidth");
        let own = "@Observable\nfinal class Model {\n  var width: CGFloat = 0\n}\n";
        let state = "@State private var model = Model()";
        let source = format!("{}{own}", panel(state, &layout));
        assert_eq!(layout_ranges(&source), ["model.width = newWidth"]);
        let annotated = format!("{}{own}", panel("@State private var model: Model = Model()", &layout));
        assert_eq!(layout_ranges(&annotated), ["model.width = newWidth"]);
        let object = panel("@StateObject private var model = Model()", &layout);
        assert_eq!(settled(GuardedLayoutWrite, &[&object]).len(), 1);

        let observable_object = "final class Model: ObservableObject {\n  @Published var width: CGFloat = 0\n}\n";
        assert_eq!(settled(GuardedLayoutWrite, &[&object, observable_object])[0].len(), 1);
        assert!(settled(GuardedLayoutWrite, &[&object, "final class Model {}"])[0].is_empty());
        assert!(settled(GuardedLayoutWrite, &[&object])[0].is_empty());
        let plain_head = panel("var model = Model()", &layout);
        assert_eq!(settled(GuardedLayoutWrite, &[&plain_head, observable_object])[0].len(), 1);
        assert!(settled(GuardedLayoutWrite, &[&plain_head, "final class Model {}"])[0].is_empty());
        assert!(settled(GuardedLayoutWrite, &[&plain_head, "struct Model {}"])[0].is_empty());
        let unknown_type = panel("var model = make()", &layout);
        assert!(settled(GuardedLayoutWrite, &[&unknown_type, observable_object])[0].is_empty());
        let unknown_property = panel("", &layout);
        assert!(settled(GuardedLayoutWrite, &[&unknown_property, observable_object])[0].is_empty());
        let guarded = geometry("        if model.width != newWidth { model.width = newWidth }");
        let guarded_source = format!("{}{own}", panel(state, &guarded));
        assert!(layout_ranges(&guarded_source).is_empty());
    }

    #[test]
    fn guardedLayoutWrite_WhenTheRunDeclaresTheCallback_ReportsNothing() {
        let source = panel("@State private var width: CGFloat = 0", &geometry("        width = newWidth"));
        let custom = "extension View {\n  func onGeometryChange(for type: CGFloat.Type, action: () -> Void) -> some View { self }\n}\n";
        let other = "extension View {\n  func onPreferenceChange(_ key: Int) -> some View { self }\n}\n";

        assert!(settled(GuardedLayoutWrite, &[&source, custom])[0].is_empty());
        assert_eq!(settled(GuardedLayoutWrite, &[&source, other])[0].len(), 1);
        assert!(has_global_guard_for_member(&settled(GuardedLayoutWrite, &[&source])[0][0], "onGeometryChange"));
    }

    fn has_global_guard_for_member(finding: &crate::norm::Finding, member: &str) -> bool {
        fn contains(query: &Query, member: &str) -> bool {
            match query {
                Query::DeclaresMember(name) => *name == member,
                Query::Either(first, second) => contains(first, member) || contains(second, member),
                _ => false,
            }
        }
        finding.unless.as_ref().is_some_and(|query| contains(query, member))
    }

    #[test]
    fn guardedLayoutWrite_WithTheCallbackNamesInOtherPlaces_ReportsNothing() {
        for modifier in [
            ".onGeometryChangeX(for: CGFloat.self, of: { $0 }) { width = $0 }",
            ".onPreferenceChanges(SizeKey.self) { width = $0 }",
            ".onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { width = $0 }.padding()",
        ] {
            let found = layout_ranges(&panel("@State private var width: CGFloat = 0", modifier));
            assert_eq!(found.len(), usize::from(modifier.ends_with(".padding()")), "{modifier}");
        }
        let text = "import SwiftUI\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  // .onGeometryChange(for: CGFloat.self, of: { $0 }) { width = $0 }\n  let note = \".onPreferenceChange(Key.self) { width = $0 }\"\n  var body: some View { Color.clear }\n}\n";
        assert!(layout_ranges(text).is_empty());
    }

    #[test]
    fn guardedLayoutWrite_WithSeveralWritesAndCallbacks_ReportsEachWrite() {
        let source = panel(
            "@State private var width: CGFloat = 0\n  @State private var height: CGFloat = 0",
            &format!(
                "{}\n      {}",
                geometry("        width = newWidth\n        height = newWidth"),
                ".onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { value in width = value }"
            ),
        );

        assert_eq!(layout_ranges(&source), ["width = newWidth", "height = newWidth", "width = value"]);
    }

    #[test]
    fn guardedLayoutWrite_WithATypeInAnExtensionOrAnotherView_ResolvesTheWrittenProperty() {
        let other_view = "import SwiftUI\nstruct Other: View {\n  @State private var width: CGFloat = 0\n  var body: some View { Color.clear }\n}\nstruct Panel: View {\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      width = newWidth\n    }\n  }\n}\n";
        assert!(layout_ranges(other_view).is_empty());
        let shadowed = "import SwiftUI\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { width in\n      width = 1\n    }\n  }\n}\n";
        assert!(layout_ranges(shadowed).is_empty());
    }

    fn panel_with(state: &str, action: &str) -> String {
        format!(
            "import SwiftUI\nfinal class Tracker {{ var width: CGFloat = 0 }}\n@Observable final class Model {{ var width: CGFloat = 0 }}\nstruct Panel: View {{\n  {state}\n  @State private var width: CGFloat = 0\n  var body: some View {{\n    Color.clear.onGeometryChange(for: CGFloat.self) {{ $0.size.width }} action: {{ {action} }}\n  }}\n}}\n"
        )
    }

    #[test]
    fn guardedLayoutWrite_WithAPropertyOfAPlainClassHeldInState_ReportsNothing() {
        let state = "@State private var tracker = Tracker()";
        assert!(layout_ranges(&panel_with(state, "tracker.width = $0")).is_empty());
        assert!(
            layout_ranges(&panel_with("@State private var tracker: Tracker = Tracker()", "tracker.width = $0"))
                .is_empty()
        );
        assert_eq!(layout_ranges(&panel_with(state, "width = $0")), ["width = $0"]);
        assert_eq!(
            layout_ranges(&panel_with("@State private var model = Model()", "model.width = $0")),
            ["model.width = $0"]
        );
        assert_eq!(
            layout_ranges(&panel_with("@State private var box = CGSize.zero", "box.width = $0")),
            ["box.width = $0"]
        );
    }

    #[test]
    fn guardedLayoutWrite_WithTheMultipleTrailingClosureForm_ReportsTheWrite() {
        let source = panel_with("", "width = $0");
        assert_eq!(layout_ranges(&source), ["width = $0"]);
    }

    #[test]
    fn guardedLayoutWrite_WithAReturnInANestedClosure_StillReportsTheWrite() {
        let nested = "import SwiftUI\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      if newWidth > 0 {\n        items.forEach { if $0 == 0 { return } }\n      }\n      width = newWidth\n    }\n  }\n}\n";
        assert_eq!(layout_ranges(nested), ["width = newWidth"]);
        let direct = "import SwiftUI\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in\n      if newWidth == width { return }\n      width = newWidth\n    }\n  }\n}\n";
        assert!(layout_ranges(direct).is_empty());
    }

    fn geometry_panel(properties: &str, action: &str) -> String {
        format!(
            "import SwiftUI\nstruct Panel: View {{\n  {properties}\n  var body: some View {{\n    Color.clear.onGeometryChange(for: CGFloat.self) {{ $0.size.width }} action: {{ {action} }}\n  }}\n}}\n"
        )
    }

    fn layout_count(sources: &[&str]) -> usize {
        settled(GuardedLayoutWrite, sources)[0].len()
    }

    #[test]
    fn guardedLayoutWrite_WithASubscriptOrOptionalChainingTarget_ReportsTheWrite() {
        for (properties, write) in [
            ("@State private var sizes: [CGFloat] = []", "sizes[0] = $0"),
            ("@State private var sizes: [CGFloat] = []", "self.sizes[0] = $0"),
            ("@Binding var sizes: [CGFloat]", "sizes[index] = $0"),
            ("@State private var sizes: [String: CGFloat] = [:]", "sizes[\"a\"] = $0"),
            ("@State private var size: CGSize? = nil", "size?.width = $0"),
            ("@State private var size: CGSize? = nil", "self.size?.width = $0"),
            ("@State private var size: CGSize? = nil", "size!.width = $0"),
            ("@State private var frames: [CGRect] = []", "frames[0].size.width = $0"),
        ] {
            let source = geometry_panel(properties, write);
            assert_eq!(layout_ranges(&source), [write], "{write}");
        }
        for (properties, write) in [
            ("var sizes: [CGFloat] = []", "sizes[0] = $0"),
            ("@State private var sizes: [CGFloat] = []", "if sizes[0] != $0 { sizes[0] = $0 }"),
            ("@State private var sizes: [CGFloat] = []", "others[0] = $0"),
            ("@State private var size: CGSize? = nil", "other?.width = $0"),
        ] {
            let source = geometry_panel(properties, write);
            assert!(layout_ranges(&source).is_empty(), "{write}");
        }
        let held = geometry_panel("@State private var tracker: Tracker? = nil", "tracker?.width = $0");
        assert_eq!(layout_count(&[&held, "final class Tracker { var width: CGFloat = 0 }"]), 0);
        assert_eq!(layout_count(&[&held, "struct Tracker { var width: CGFloat = 0 }"]), 1);
    }

    #[test]
    fn guardedLayoutWrite_WithAClassHeldInStateDeclaredInAnotherFile_ReportsOnlyAnObservableOne() {
        for state in ["@State private var tracker = Tracker()", "@State private var tracker: Tracker = Tracker()"] {
            let source = geometry_panel(state, "tracker.width = $0");
            assert_eq!(layout_count(&[&source, "final class Tracker { var width: CGFloat = 0 }"]), 0, "{state}");
            assert_eq!(layout_count(&[&source, "class Tracker { var width: CGFloat = 0 }"]), 0, "{state}");
            for reported in [
                "@Observable final class Tracker { var width: CGFloat = 0 }",
                "@Observation.Observable final class Tracker { var width: CGFloat = 0 }",
                "final class Tracker: ObservableObject { @Published var width: CGFloat = 0 }",
                "struct Tracker { var width: CGFloat = 0 }",
                "struct Unrelated {}",
            ] {
                assert_eq!(layout_count(&[&source, reported]), 1, "{state} {reported}");
            }
        }
        let bound = geometry_panel("@Binding var tracker: Tracker", "tracker.width = $0");
        assert_eq!(layout_count(&[&bound, "final class Tracker { var width: CGFloat = 0 }"]), 0);
        assert_eq!(layout_count(&[&bound, "struct Tracker { var width: CGFloat = 0 }"]), 1);
        let inherited = geometry_panel("@State private var tracker = Tracker()", "tracker.width = $0");
        let base = "class Base: ObservableObject {}\nfinal class Tracker: Base { @Published var width: CGFloat = 0 }";
        assert_eq!(layout_count(&[&inherited, base]), 1);
    }

    #[test]
    fn guardedLayoutWrite_WithAnObservableClassDeclaredInAnotherFile_ReportsTheWrite() {
        for holder in [
            "var model: Model",
            "let model: Model",
            "@Bindable var model: Model",
            "@Environment(Model.self) private var model",
            "var model = Model()",
        ] {
            let source = geometry_panel(holder, "model.width = $0");
            let observable = "@Observable final class Model { var width: CGFloat = 0 }";
            assert_eq!(layout_count(&[&source, observable]), 1, "{holder}");
            assert_eq!(layout_count(&[&source, "final class Model { var width: CGFloat = 0 }"]), 0, "{holder}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithAWriteFromAnExtension_ResolvesTheProperty() {
        let content = "extension Panel {\n  var content: some View {\n    Color.clear.onGeometryChange(for: CGFloat.self) { $0.size.width } action: { WRITE }\n  }\n}\n";
        let view = |properties: &str| {
            format!("import SwiftUI\nstruct Panel: View {{\n  {properties}\n  var body: some View {{ content }}\n}}\n")
        };
        for write in ["width = $0", "self.width = $0", "width += $0"] {
            let extension = content.replace("WRITE", write);
            for wrapper in ["@State private var width: CGFloat = 0", "@Binding var width: CGFloat"] {
                let together = format!("{}{extension}", view(wrapper));
                assert_eq!(layout_count(&[&together]), 1, "{write} {wrapper}");
                assert_eq!(layout_count(&[&extension, &view(wrapper)]), 1, "{write} {wrapper}");
            }
            let plain = view("var width: CGFloat = 0");
            assert_eq!(layout_count(&[&format!("{plain}{extension}")]), 0, "{write}");
            assert_eq!(layout_count(&[&extension, &plain]), 0, "{write}");
            assert_eq!(layout_count(&[&extension, "struct Unrelated {}"]), 0, "{write}");
            let other_type = "import SwiftUI\nstruct Other: View {\n  @State private var width: CGFloat = 0\n  var body: some View { Color.clear }\n}\n";
            assert_eq!(layout_count(&[&extension, other_type]), 0, "{write}");
        }
        let shadowed = content.replace("action: { WRITE }", "action: { width in width = 1 }");
        assert_eq!(layout_count(&[&shadowed, &view("@State private var width: CGFloat = 0")]), 0);
        let nested = content.replace("WRITE", "tracker.width = $0");
        let held = view("@State private var tracker = Tracker()");
        assert_eq!(layout_count(&[&nested, &held, "final class Tracker { var width: CGFloat = 0 }"]), 0);
        assert_eq!(layout_count(&[&nested, &held, "struct Tracker { var width: CGFloat = 0 }"]), 1);
        let model = content.replace("WRITE", "model.width = $0");
        let observed = view("let model: Model");
        assert_eq!(layout_count(&[&model, &observed, "@Observable final class Model { var width: CGFloat = 0 }"]), 1);
        assert_eq!(layout_count(&[&model, &observed, "final class Model { var width: CGFloat = 0 }"]), 0);
    }

    #[test]
    fn syncReadOnMain_WithAReadInAContainerClosureOfABody_ReportsTheCall() {
        for container in
            ["VStack", "HStack", "ZStack", "LazyVStack", "List", "Form", "ScrollView", "Group", "ForEach(items)"]
        {
            let source = view_with(&format!(
                "{container} {{\n      let data = try? Data(contentsOf: fileURL)\n      Text(\"x\")\n    }}"
            ));
            assert_eq!(read_ranges(&source), ["Data(contentsOf: fileURL)"], "{container}");
        }
        let nested =
            view_with("VStack {\n      HStack {\n        let data = try? Data(contentsOf: fileURL)\n      }\n    }");
        assert_eq!(read_ranges(&nested).len(), 1);
        let task = view_with("VStack {\n      Task { let data = try? Data(contentsOf: fileURL) }\n    }");
        assert_eq!(read_ranges(&task).len(), 1);
        let outside =
            "import SwiftUI\nfunc load() {\n  VStack {\n    let data = try? Data(contentsOf: fileURL)\n  }\n}\n";
        assert!(read_ranges(outside).is_empty());
        let shadowed = format!(
            "struct VStack {{ init(_ body: () -> Void) {{}} }}\n{}",
            view_with("VStack {\n      let data = try? Data(contentsOf: fileURL)\n    }")
        );
        assert_eq!(settled(SyncReadOnMain, &[&shadowed, "struct Unrelated {}"])[0].len(), 0);
    }

    #[test]
    fn syncReadOnMain_WithAReadInAnyViewBuilderClosureOfABody_ReportsTheCall() {
        let read = "let data = try? Data(contentsOf: fileURL)";
        for construction in [
            format!("NavigationSplitView {{\n      {read}\n    }} detail: {{\n      Text(\"x\")\n    }}"),
            format!("TabView {{\n      {read}\n    }}"),
            format!("LazyVGrid(columns: columns) {{\n      {read}\n    }}"),
            format!("Grid {{\n      GridRow {{\n        {read}\n      }}\n    }}"),
            format!("GeometryReader {{ proxy in\n      {read}\n    }}"),
            format!("ForEach(items) {{ item in\n      {read}\n    }}"),
            format!("List(items) {{ item in\n      {read}\n    }}"),
            format!("Text(\"a\").sheet(isPresented: $shown) {{\n      {read}\n    }}"),
            format!("Text(\"a\").fullScreenCover(isPresented: $shown) {{\n      {read}\n    }}"),
            format!("Text(\"a\").popover(isPresented: $shown) {{\n      {read}\n    }}"),
            format!("Text(\"a\").navigationDestination(for: Int.self) {{ _ in\n      {read}\n    }}"),
            format!("ViewThatFits {{\n      {read}\n    }}"),
            format!("Menu {{\n      {read}\n    }} label: {{\n      Text(\"m\")\n    }}"),
            format!("Section {{\n      Text(\"a\")\n    }} header: {{\n      {read}\n    }}"),
            format!("Toggle(isOn: $on) {{\n      {read}\n    }}"),
            format!("NavigationLink {{\n      {read}\n    }} label: {{\n      Text(\"l\")\n    }}"),
            format!("Button(action: save) {{\n      {read}\n    }}"),
            format!("Text(\"a\").overlay {{\n      {read}\n    }}"),
            format!("Text(\"a\").background(alignment: .leading) {{\n      {read}\n    }}"),
            format!("Text(\"a\").toolbar {{\n      {read}\n    }}"),
            format!("Text(\"a\").contextMenu {{\n      {read}\n    }}"),
            format!("Text(\"a\").safeAreaInset(edge: .top, content: {{\n      {read}\n    }})"),
            format!("Text(\"a\").task {{\n      {read}\n    }}"),
            format!("Text(\"a\").refreshable {{\n      {read}\n    }}"),
            format!(
                "Text(\"a\").sheet(isPresented: $shown, onDismiss: {{\n      {read}\n    }}) {{\n      Text(\"s\")\n    }}"
            ),
            format!("Slider(value: $value, onEditingChanged: {{ _ in\n      {read}\n    }})"),
            format!("VStack {{\n      Task {{\n        {read}\n      }}\n    }}"),
            format!(
                "VStack {{\n      Text(\"a\").overlay {{\n        HStack {{\n          {read}\n        }}\n      }}\n    }}"
            ),
        ] {
            let source = view_with(&construction);
            assert_eq!(read_ranges(&source), ["Data(contentsOf: fileURL)"], "{construction}");
        }
        for construction in [
            format!("Text(\"a\").onReceive(publisher) {{ _ in\n      {read}\n    }}"),
            format!("Canvas(rendersAsynchronously: true) {{ context, size in\n      {read}\n    }}"),
            format!("VStack {{\n      let make = Row {{\n        {read}\n      }}\n    }}"),
            format!("Text(\"a\").onDrag {{\n      {read}\n      return NSItemProvider()\n    }}"),
        ] {
            let source = view_with(&construction);
            assert!(read_ranges(&source).is_empty(), "{construction}");
        }
        let outside = format!("import SwiftUI\nfunc build() {{\n  Text(\"a\").overlay {{\n    {read}\n  }}\n}}\n");
        assert!(read_ranges(&outside).is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAProjectTypeTakingAViewBuilderClosure_ReportsTheCall() {
        let read = "let data = try? Data(contentsOf: fileURL)";
        let declaration =
            "import SwiftUI\nextension Row {\n  init(item: Int, @ViewBuilder content: () -> Text) {}\n}\n";
        let positional = view_with(&format!("Row(item: 1) {{\n      {read}\n    }}"));
        assert_eq!(settled(SyncReadOnMain, &[&positional, declaration])[0].len(), 1);
        let escaping =
            "import SwiftUI\nextension Row {\n  init(item: Int, @ViewBuilder content: @escaping () -> Text) {}\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[&positional, escaping])[0].len(), 1);
        let labeled = view_with(&format!("Row(item: 1, content: {{\n      {read}\n    }})"));
        assert_eq!(settled(SyncReadOnMain, &[&labeled, declaration])[0].len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithAProjectTypeTakingAClosureThatIsNotAViewBuilder_ReportsOnlyANonEscapingOne() {
        let read = "let data = try? Data(contentsOf: fileURL)";
        let view = view_with(&format!("Row(item: 1) {{\n      {read}\n    }}"));
        for (parameter, expected) in [("content: () -> Text", 1), ("content: @escaping () -> Text", 0)] {
            let declaration = format!("import SwiftUI\nextension Row {{\n  init(item: Int, {parameter}) {{}}\n}}\n");
            assert_eq!(settled(SyncReadOnMain, &[&view, &declaration])[0].len(), expected, "{parameter}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAViewBuilderStoredPropertyOfAProjectType_ReportsTheCall() {
        let read = "let data = try? Data(contentsOf: fileURL)";
        for property in ["@ViewBuilder let content: Content", "@ViewBuilder let content: () -> Content"] {
            let declaration = format!(
                "import SwiftUI\nstruct Card<Content: View>: View {{\n  {property}\n  var body: some View {{ EmptyView() }}\n}}\n"
            );
            let trailing = view_with(&format!("Card {{\n      {read}\n    }}"));
            assert_eq!(settled(SyncReadOnMain, &[&trailing, &declaration])[0].len(), 1, "{property}");
            let labeled = view_with(&format!("Card(content: {{\n      {read}\n    }})"));
            assert_eq!(settled(SyncReadOnMain, &[&labeled, &declaration])[0].len(), 1, "{property}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAPlainStoredPropertyOrAnExplicitInitializer_ReportsNothing() {
        let read = "let data = try? Data(contentsOf: fileURL)";
        let trailing = view_with(&format!("Card {{\n      {read}\n    }}"));
        let labeled = view_with(&format!("Card(content: {{\n      {read}\n    }})"));
        for body in [
            "let content: () -> Content",
            "@ViewBuilder let content: () -> Content\n  init(_ content: @escaping () -> Content) { self.content = content }",
            "@ViewBuilder let content: Content\n  init(content: @escaping () -> Content) { self.content = content() }",
        ] {
            let declaration = format!(
                "import SwiftUI\nstruct Card<Content: View>: View {{\n  {body}\n  var body: some View {{ EmptyView() }}\n}}\n"
            );
            for view in [&trailing, &labeled] {
                assert_eq!(settled(SyncReadOnMain, &[view, &declaration])[0].len(), 0, "{body}");
            }
        }
    }

    #[test]
    fn syncReadOnMain_WithATypeNoFileDeclares_ReportsNothing() {
        let read = "let data = try? Data(contentsOf: fileURL)";
        let view = view_with(&format!("Card(item: 1) {{\n      {read}\n    }}"));
        assert_eq!(settled(SyncReadOnMain, &[&view, "struct Unrelated {}"])[0].len(), 0);
    }

    #[test]
    fn syncReadOnMain_WithAContainerNamedByAnotherFile_ReportsNothing() {
        let view = view_with("VStack {\n      let data = try? Data(contentsOf: fileURL)\n    }");
        assert_eq!(settled(SyncReadOnMain, &[&view])[0].len(), 1);
        assert_eq!(settled(SyncReadOnMain, &[&view, "struct VStack {}"])[0].len(), 0);
    }

    #[test]
    fn syncReadOnMain_WithANestedTypeOfAMainActorType_ReportsOnlyTheTypesOwnMembers() {
        let source = "@MainActor\nfinal class Outer {\n  struct Worker {\n    func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n  }\n  final class Helper {\n    func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n  }\n  func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n}\n";
        assert_eq!(read_ranges(source), ["Data(contentsOf: url)"]);
        let own = "final class Outer {\n  @MainActor struct Worker {\n    func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n  }\n}\n";
        assert_eq!(read_ranges(own).len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithAUrlTypeInAnotherFile_ReportsNothingForAnHttpLiteral() {
        let source = "func load() {\n  _ = try? Data(contentsOf: URL(string: \"https://example.com\")!)\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[source])[0].len(), 1);
        assert_eq!(settled(SyncReadOnMain, &[source, "struct URL { init?(string: String) {} }"])[0].len(), 0);
        assert_eq!(settled(SyncReadOnMain, &[source, "struct Unrelated {}"])[0].len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithASynchronousClosureOfAProjectFunction_ReportsTheRead() {
        let read = "_ = try? Data(contentsOf: fileURL)";
        let body = |call: &str| view_with(&format!("{call}\n    return Text(\"Row\")"));
        let direct = body(&format!("run {{ {read} }}"));
        let labelled = body(&format!("run(work: {{ {read} }})"));
        let on_self = body(&format!("self.run {{ {read} }}"));
        let function = "func run(_ work: () -> Void) { work() }";
        let labelled_function = "func run(work: () -> Void) { work() }";
        for source in [&direct, &on_self] {
            assert_eq!(settled(SyncReadOnMain, &[source, function])[0].len(), 1, "{source}");
            assert!(settled(SyncReadOnMain, &[source, "func run(_ work: @escaping () -> Void) {}"])[0].is_empty());
            assert!(settled(SyncReadOnMain, &[source, "func run(_ work: (() -> Void)?) {}"])[0].is_empty());
            assert!(settled(SyncReadOnMain, &[source, "func run(_ count: Int) {}"])[0].is_empty());
            assert!(settled(SyncReadOnMain, &[source, "struct Unrelated {}"])[0].is_empty());
        }
        assert_eq!(settled(SyncReadOnMain, &[&labelled, labelled_function])[0].len(), 1);
        assert!(settled(SyncReadOnMain, &[&labelled, function])[0].is_empty());
        for call in [
            format!("withAnimation {{ {read} }}"),
            format!("autoreleasepool {{ {read} }}"),
            format!("items.sort {{ _, _ in {read}; return true }}"),
        ] {
            assert_eq!(read_ranges(&body(&call)).len(), 1, "{call}");
        }
    }

    #[test]
    fn syncReadOnMain_WithASynchronousClosureOfAnotherTypesMethod_ReportsTheRead() {
        let loader = |call: &str| {
            format!(
                "@MainActor\nfinal class Loader {{\n  let runner = Runner()\n  func load(_ fileURL: URL) {{\n    {call}\n  }}\n}}\n"
            )
        };
        let read = "_ = try? Data(contentsOf: fileURL)";
        let trailing = loader(&format!("runner.perform {{ {read} }}"));
        let labelled = loader(&format!("runner.perform(work: {{ {read} }})"));
        let inline = "struct Runner {\n  func perform(_ work: () -> Void) { work() }\n}\n";
        let escaping = "struct Runner {\n  func perform(_ work: @escaping () -> Void) {}\n}\n";
        let other = "struct Runner {}\nstruct Other {\n  func perform(_ work: () -> Void) { work() }\n}\n";
        let labelled_inline = "struct Runner {\n  func perform(work: () -> Void) { work() }\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[&trailing, inline])[0].len(), 1);
        assert!(settled(SyncReadOnMain, &[&trailing, escaping])[0].is_empty());
        assert!(settled(SyncReadOnMain, &[&trailing, other])[0].is_empty());
        assert!(settled(SyncReadOnMain, &[&trailing, "struct Unrelated {}"])[0].is_empty());
        assert_eq!(settled(SyncReadOnMain, &[&labelled, labelled_inline])[0].len(), 1);
        assert!(settled(SyncReadOnMain, &[&labelled, inline])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAUrlDeclaredInAnotherFile_ReportsTheHttpRead() {
        let caller = |value: &str| {
            format!("struct Loader {{\n  func load() {{\n    _ = try? Data(contentsOf: {value})\n  }}\n}}\n")
        };
        let property = "enum Endpoints {\n  static let feed = URL(string: \"https://example.com/feed\")!\n}\n";
        let function =
            "enum Endpoints {\n  static func feed() -> URL { URL(string: \"https://example.com/feed\")! }\n}\n";
        let global = "let feedURL = URL(string: \"https://example.com/feed\")!\n";
        let file_url = "enum Endpoints {\n  static let feed = URL(fileURLWithPath: \"/tmp/feed\")\n}\n";
        let other =
            "enum Endpoints {\n  static let feed = URL(string: \"https://example.com/feed\")!\n}\nenum Paths {}\n";
        assert_eq!(settled(SyncReadOnMain, &[&caller("Endpoints.feed"), property])[0].len(), 1);
        assert_eq!(settled(SyncReadOnMain, &[&caller("Endpoints.feed()"), function])[0].len(), 1);
        assert_eq!(settled(SyncReadOnMain, &[&caller("feedURL"), global])[0].len(), 1);
        assert!(settled(SyncReadOnMain, &[&caller("Endpoints.feed"), file_url])[0].is_empty());
        assert!(settled(SyncReadOnMain, &[&caller("Paths.feed"), other])[0].is_empty());
        assert!(settled(SyncReadOnMain, &[&caller("Endpoints.feed")])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAHelperCalledOnlyFromAnExtensionOfAMainActorTypeInAnotherFile_ReportsTheRead() {
        let helper = "extension Model {\n  func helper() -> Data? { try? Data(contentsOf: fileURL) }\n}\n";
        let caller = "extension Model {\n  func load() { _ = helper() }\n}\n";
        let main = "@MainActor\nfinal class Model {}\n";
        let plain = "final class Model {}\n";
        assert_eq!(settled(SyncReadOnMain, &[helper, caller, main])[0].len(), 1);
        assert!(settled(SyncReadOnMain, &[helper, caller, plain])[0].is_empty());
        let detached = "extension Model {\n  func load() { Task.detached { _ = helper() } }\n}\n";
        assert!(settled(SyncReadOnMain, &[helper, detached, plain])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAnExtensionOfAMainActorTypeInAnotherFile_ReportsTheRead() {
        let extension = "extension Model {\n  func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n}\n";
        let main = "@MainActor\nfinal class Model {}\n";
        assert_eq!(settled(SyncReadOnMain, &[extension, main])[0].len(), 1);
        assert_eq!(settled(SyncReadOnMain, &[main, extension])[1].len(), 1);
        assert!(settled(SyncReadOnMain, &[extension, "final class Model {}"])[0].is_empty());
        assert!(settled(SyncReadOnMain, &[extension, "struct Unrelated {}"])[0].is_empty());
        assert!(settled(SyncReadOnMain, &[extension])[0].is_empty());
        let nonisolated =
            "extension Model {\n  nonisolated func load(_ url: URL) -> Data? { try? Data(contentsOf: url) }\n}\n";
        assert!(settled(SyncReadOnMain, &[nonisolated, main])[0].is_empty());
        let property = "extension Model {\n  var data: Data? { try? Data(contentsOf: fileURL) }\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[property, main])[0].len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithAMainActorClosure_ReportsTheReadInIt() {
        let read = "_ = try? Data(contentsOf: fileURL)";
        let reported = [
            format!("Text(\"Row\").task {{ {read} }}"),
            format!("Text(\"Row\").task(id: id) {{ {read} }}"),
            format!("Text(\"Row\").onAppear {{ Task {{ {read} }} }}"),
            format!("Text(\"Row\").onAppear {{ Task(priority: .high) {{ {read} }} }}"),
            format!("Text(\"Row\").onAppear {{ Task.init {{ {read} }} }}"),
            format!("Text(\"Row\").refreshable {{ {read} }}"),
            format!("Text(\"Row\").sheet(isPresented: $shown, onDismiss: {{ {read} }}) {{ Text(\"a\") }}"),
            format!("Text(\"Row\").onLongPressGesture(perform: {{ {read} }})"),
            format!("Slider(value: $value, onEditingChanged: {{ _ in {read} }})"),
            format!("Menu(\"More\", primaryAction: {{ {read} }}) {{ Text(\"a\") }}"),
        ];
        for body in reported {
            let source = view_with(&format!("{body}\n    return Text(\"Row\")"));
            assert_eq!(read_ranges(&source).len(), 1, "{body}");
        }
        let silent = [
            format!("Text(\"Row\").onAppear {{ Task.detached {{ {read} }} }}"),
            format!("Text(\"Row\").onAppear {{ DispatchQueue.global().async {{ {read} }} }}"),
            "Text(\"Row\").onAppear { Task { await loader.load() } }".to_string(),
        ];
        for body in silent {
            let source = view_with(&format!("{body}\n    return Text(\"Row\")"));
            assert!(read_ranges(&source).is_empty(), "{body}");
        }
        let nonisolated =
            "final class Loader {\n  func load() {\n    Task { _ = try? Data(contentsOf: fileURL) }\n  }\n}\n";
        assert!(read_ranges(nonisolated).is_empty());
        let main = format!("@MainActor\n{nonisolated}");
        assert_eq!(read_ranges(&main).len(), 1);
        let own = "struct Task {\n  init(_ work: () -> Void) {}\n}";
        assert!(settled(SyncReadOnMain, &[&main, own])[0].is_empty());
        let task_message = settled(SyncReadOnMain, &[&main])[0][0].message.clone();
        assert!(task_message.ends_with(
            "Read in `Task.detached`, a `nonisolated` async function or on a background queue and hand the result back."
        ));
    }

    #[test]
    fn syncReadOnMain_WithAProjectInitializerOfAnotherLabel_StillReportsTheRead() {
        let view = |read: &str| {
            format!(
                "import SwiftUI\nstruct Row: View {{\n  let path: String\n  let names: [String]\n  let location = URL(fileURLWithPath: \"/tmp/a\")\n  var body: some View {{\n    Text(\"\\({read})\")\n  }}\n}}\n"
            )
        };
        let lines = "extension String {\n  init(contentsOf lines: [String]) {\n    self = lines.joined(separator: \"\\n\")\n  }\n}\n";
        let hex = "extension Data {\n  init(hex value: String) {\n    self.init()\n  }\n}\n";
        let by_path = view("try? String(contentsOfFile: path)");
        assert_eq!(settled(SyncReadOnMain, &[&by_path, lines])[0].len(), 1);
        assert_eq!(settled(SyncReadOnMain, &[&format!("{lines}{by_path}")])[0].len(), 1);
        let by_location = view("try? Data(contentsOf: location)");
        assert_eq!(settled(SyncReadOnMain, &[&by_location, hex])[0].len(), 1);
        let own = "extension String {\n  init(contentsOfFile names: [String]) {\n    self = names.joined()\n  }\n}\n";
        assert!(settled(SyncReadOnMain, &[&view("String(contentsOfFile: names)"), own])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithAProjectInitializerOfTheSameLabel_ReportsOnlyAUrlArgument() {
        let view = |read: &str| {
            format!(
                "import SwiftUI\nstruct Row: View {{\n  let lines: [String]\n  let fileURL: URL\n  var body: some View {{\n    Text({read})\n  }}\n}}\n"
            )
        };
        let own = "extension String {\n  init(contentsOf lines: [String]) {\n    self = lines.joined(separator: \"\\n\")\n  }\n}\n";
        let lines = view("String(contentsOf: lines)");
        assert_eq!(settled(SyncReadOnMain, &[&lines])[0].len(), 1);
        assert!(settled(SyncReadOnMain, &[&lines, own])[0].is_empty());
        assert!(settled(SyncReadOnMain, &[&format!("{own}{lines}")])[0].is_empty());
        for url in ["String(contentsOf: fileURL)", "String(contentsOf: URL(fileURLWithPath: path))"] {
            assert_eq!(settled(SyncReadOnMain, &[&view(url), own])[0].len(), 1, "{url}");
        }
        let other = "extension Array {\n  init(contentsOf lines: [String]) { self.init() }\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[&lines, other])[0].len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithABuilderModifierNameTheRunDeclaresItself_ReportsNothingInsideIt() {
        for modifier in BUILDER_MODIFIERS {
            let loader = format!(
                "@MainActor\nfinal class Loader {{\n  let runner = Runner()\n  func load(_ fileURL: URL) {{\n    runner.{modifier} {{\n      _ = try? Data(contentsOf: fileURL)\n    }}\n  }}\n}}\n"
            );
            let own = format!("struct Runner {{\n  func {modifier}(_ work: @escaping () -> Void) {{}}\n}}\n");
            let other = format!("struct Other {{\n  func {modifier}(_ work: @escaping () -> Void) {{}}\n}}\n");
            assert_eq!(settled(SyncReadOnMain, &[&loader, "struct Unrelated {}"])[0].len(), 1, "{modifier}");
            assert!(settled(SyncReadOnMain, &[&loader, &own])[0].is_empty(), "{modifier}");
            assert_eq!(settled(SyncReadOnMain, &[&loader, &other])[0].len(), 1, "{modifier}");
            let view = view_with(&format!(
                "Text(\"Row\").{modifier} {{ _ = try? Data(contentsOf: fileURL) }}\n    return Text(\"Row\")"
            ));
            let on_view = format!(
                "extension View {{\n  func {modifier}(_ work: @escaping () -> Void) -> some View {{ self }}\n}}\n"
            );
            assert_eq!(settled(SyncReadOnMain, &[&view, &own])[0].len(), 1, "{modifier}");
            assert!(settled(SyncReadOnMain, &[&view, &on_view])[0].is_empty(), "{modifier}");
        }
    }

    #[test]
    fn syncReadOnMain_WithASynchronousCollectionNamedLikeAStream_ReportsTheRead() {
        let loader = |body: &str| {
            format!(
                "import Combine\nstruct ObservableItem {{\n  let url: URL\n}}\n@MainActor\nfinal class Loader {{\n  var files: [String: URL] = [:]\n  var items: [ObservableItem] = []\n  var feeds: [AnyPublisher<URL, Never>] = []\n  func load() {{\n    {body}\n  }}\n}}\n"
            )
        };
        for body in [
            "_ = files.values.map { url in try? Data(contentsOf: url) }",
            "_ = items.map { item in try? Data(contentsOf: item.url) }",
            "_ = feeds.map { _ in try? Data(contentsOf: fileURL) }",
        ] {
            assert_eq!(read_ranges(&loader(body)).len(), 1, "{body}");
        }
    }

    #[test]
    fn syncReadOnMain_WithAnAsynchronousReceiver_ReportsNothingInTheIteratorClosure() {
        let loader = |body: &str| {
            format!(
                "import Combine\n@MainActor\nfinal class Loader {{\n  var events: AnyPublisher<URL, Never>\n  func subscribe(_ feed: AnyPublisher<URL, Never>, _ stream: AsyncStream<URL>) {{\n    {body}\n  }}\n}}\n"
            )
        };
        for body in [
            "_ = urls.receive(on: DispatchQueue.global()).map { url in try? Data(contentsOf: url) }",
            "_ = feed.map { url in try? Data(contentsOf: url) }",
            "_ = events.map { url in try? Data(contentsOf: url) }",
            "_ = self.events.flatMap { url in try? Data(contentsOf: url) }",
            "_ = stream.map { url in try? Data(contentsOf: url) }",
            "_ = Just(url).map { url in try? Data(contentsOf: url) }",
            "_ = feed.values.map { url in try? Data(contentsOf: url) }",
        ] {
            assert!(read_ranges(&loader(body)).is_empty(), "{body}");
        }
        for body in [
            "_ = urls.map { url in try? Data(contentsOf: url) }",
            "_ = urls.filter { $0.isFileURL }.map { url in try? Data(contentsOf: url) }",
        ] {
            assert_eq!(read_ranges(&loader(body)).len(), 1, "{body}");
        }
    }

    #[test]
    fn syncReadOnMain_WithASendableClosureSignatureEndingTheLine_ReportsNothing() {
        let property = |header: &str| {
            format!(
                "import SwiftUI\nstruct Row: View {{\n  let load = {header}\n    try? Data(contentsOf: fileURL)\n  }}\n  var body: some View {{ Text(\"Row\") }}\n}}\n"
            )
        };
        for header in ["{ @Sendable in", "{ @Sendable (url: URL) in", "{ @Sendable [weak self] in", "{ @concurrent in"]
        {
            assert!(read_ranges(&property(header)).is_empty(), "{header}");
        }
        assert_eq!(read_ranges(&property("{")).len(), 1);
        assert_eq!(read_ranges(&property("{ (url: URL) in")).len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithAQualifiedFoundationUrl_ChecksTheFoundationNameNotUrl() {
        let qualified =
            "func load() {\n  _ = try? Data(contentsOf: Foundation.URL(string: \"https://example.com\")!)\n}\n";
        assert_eq!(settled(SyncReadOnMain, &[qualified])[0].len(), 1);
        let module = "struct Foundation {\n  struct URL { init?(string: String) {} }\n}";
        assert_eq!(settled(SyncReadOnMain, &[qualified, module])[0].len(), 0);
        assert_eq!(settled(SyncReadOnMain, &[qualified, "struct URL { init?(string: String) {} }"])[0].len(), 1);
        let own = format!("struct Foundation {{}}\n{qualified}");
        assert_eq!(settled(SyncReadOnMain, &[&own])[0].len(), 0);
        let local = format!("struct URL {{ init?(string: String) {{}} }}\n{qualified}");
        assert_eq!(settled(SyncReadOnMain, &[&local])[0].len(), 1);
    }

    #[test]
    fn syncReadOnMain_WithALazySequence_ReportsNothingUntilItIsEager() {
        let lazy = view_with("let rows = urls.lazy.map { try? Data(contentsOf: $0) }\n    return Text(\"x\")");
        assert!(read_ranges(&lazy).is_empty());
        let eager = view_with("let rows = urls.map { try? Data(contentsOf: $0) }\n    return Text(\"x\")");
        assert_eq!(read_ranges(&eager).len(), 1);
        let filtered = view_with(
            "let rows = urls.lazy.filter { _ in true }.map { try? Data(contentsOf: $0) }\n    return Text(\"x\")",
        );
        assert!(read_ranges(&filtered).is_empty());
    }

    #[test]
    fn syncReadOnMain_WithATableViewDelegateInsideAFunction_ReportsTheRead() {
        let source = "func make() {\n  class Source: NSObject, UITableViewDataSource {\n    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {\n      _ = try? Data(contentsOf: fileURL)\n      return UITableViewCell()\n    }\n  }\n}\n";
        assert_eq!(read_ranges(source), ["Data(contentsOf: fileURL)"]);
        let other = "func make() {\n  class Source: NSObject {\n    func tableView(_ tableView: UITableView, willDisplay cell: UITableViewCell) {\n      _ = try? Data(contentsOf: fileURL)\n    }\n  }\n}\n";
        assert!(read_ranges(other).is_empty());
    }

    #[test]
    fn foreachConstantViews_WithAHeaderOrFooterClosure_ReportsNothing() {
        let header = "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    List {\n      Section {\n        Text(\"Body\")\n      } header: {\n        ForEach(badges) { badge in\n          if badge.isVisible { Text(badge.name) }\n        }\n      } footer: {\n        ForEach(badges) { badge in\n          if badge.isVisible { Text(badge.name) }\n        }\n      }\n    }\n  }\n}\n";
        assert!(ranges(ForEachConstantViews, &[header]).is_empty());
        let content = "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    List {\n      Section {\n        ForEach(badges) { badge in\n          if badge.isVisible { Text(badge.name) }\n        }\n      } header: {\n        Text(\"Header\")\n      }\n    }\n  }\n}\n";
        assert_eq!(ranges(ForEachConstantViews, &[content]), ["if"]);
    }

    #[test]
    fn foreachConstantViews_WithATransparentContainerNamedByAnotherFile_ReportsNothing() {
        let source = "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    List {\n      Section {\n        ForEach(items) { item in\n          if item.isVisible { Text(item.name) }\n        }\n      }\n    }\n  }\n}\n";
        assert_eq!(settled(ForEachConstantViews, &[source])[0].len(), 1);
        assert_eq!(settled(ForEachConstantViews, &[source, "struct Section<Content: View>: View {}"])[0].len(), 0);
        let group = source.replace("Section", "Group");
        assert_eq!(settled(ForEachConstantViews, &[&group])[0].len(), 1);
        assert_eq!(settled(ForEachConstantViews, &[&group, "struct Group {}"])[0].len(), 0);
        let any = "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    List {\n      Section {\n        ForEach(items) { item in\n          AnyView(Row(item))\n        }\n      }\n    }\n  }\n}\n";
        assert_eq!(settled(ForEachConstantViews, &[any])[0].len(), 1);
        assert_eq!(settled(ForEachConstantViews, &[any, "struct Section {}"])[0].len(), 0);
    }

    #[test]
    fn foreachConstantViews_WithAnyViewInEachBranch_ReportsEachBranch() {
        let branches = rows_in(
            "List",
            "if item.isSpecial {\n          AnyView(SpecialRow(item))\n        } else {\n          AnyView(RegularRow(item))\n        }",
        );
        assert_eq!(ranges(ForEachConstantViews, &[&branches]), ["AnyView", "AnyView"]);
        let chain = rows_in(
            "List",
            "if item.a {\n          AnyView(A())\n        } else if item.b {\n          AnyView(B())\n        } else {\n          Text(\"x\")\n        }",
        );
        assert_eq!(ranges(ForEachConstantViews, &[&chain]), ["AnyView", "AnyView"]);
        let switch = rows_in(
            "List",
            "switch item.kind {\n        case .a: AnyView(A())\n        default: Text(\"x\")\n        }",
        );
        assert_eq!(ranges(ForEachConstantViews, &[&switch]), ["AnyView"]);
        let plain = rows_in("List", "if item.a { Text(\"a\") } else { Text(\"b\") }");
        assert!(ranges(ForEachConstantViews, &[&plain]).is_empty());
    }

    #[test]
    fn foreachConstantViews_WithEmptyViewBranchOrAvailableElse_ReportsVariableOrErasedViews() {
        for content in [
            "if item.isVisible { Text(item.name) } else { EmptyView() }",
            "if item.isVisible { Text(item.name) } else { SwiftUI.EmptyView() }",
            "if item.isVisible { Text(item.name) } else { EmptyView.init() }",
            "if item.isVisible { Text(item.name) } else { Group { EmptyView() } }",
            "if item.isVisible { EmptyView() } else { Text(item.name) }",
            "if item.a { Text(\"a\") } else if item.b { EmptyView() } else { Text(\"c\") }",
            "if #available(iOS 17, *) { Text(item.name) } else { Text(\"old\") }",
        ] {
            let source = rows_in("List", content);
            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["if"], "{content}");
        }
        let avail_else = rows_in("List", "if #available(iOS 17, *) { Text(item.name) } else { Text(\"old\") }");
        let avail_found = settled(ForEachConstantViews, &[&avail_else]);
        assert!(avail_found[0][0].message.contains("`#available`"));
        assert!(avail_found[0][0].message.contains("`AnyView`"));
        assert!(!avail_found[0][0].message.contains("give it an `else`"));

        for content in [
            "switch item.kind {\n        case .a: Text(\"a\")\n        default: EmptyView()\n        }",
            "switch item.kind {\n        case .a: Text(\"a\")\n        case .b: SwiftUI.EmptyView()\n        }",
        ] {
            let source = rows_in("List", content);
            assert_eq!(ranges(ForEachConstantViews, &[&source]), ["switch"], "{content}");
        }

        for content in [
            "if item.isVisible { Text(item.name) } else { Text(\"Hidden\") }",
            "VStack { if item.isVisible { Text(item.name) } else { EmptyView() } }",
            "if item.isVisible { EmptyView() } else { EmptyView() }",
            "switch item.kind {\n        case .a: Text(\"a\")\n        default: Text(\"b\")\n        }",
        ] {
            let source = rows_in("List", content);
            assert!(ranges(ForEachConstantViews, &[&source]).is_empty(), "{content}");
        }

        let else_empty = rows_in("List", "if item.isVisible { Text(item.name) } else { EmptyView() }");
        assert!(settled(ForEachConstantViews, &[&else_empty, "struct EmptyView {}"])[0].is_empty());
        let qualified_empty = rows_in("List", "if item.isVisible { Text(item.name) } else { SwiftUI.EmptyView() }");
        assert!(settled(ForEachConstantViews, &[&qualified_empty, "struct SwiftUI {}"])[0].is_empty());
        let grouped_empty = rows_in("List", "if item.isVisible { Text(item.name) } else { Group { EmptyView() } }");
        assert!(settled(ForEachConstantViews, &[&grouped_empty, "struct Group {}"])[0].is_empty());
        let switch_empty = rows_in(
            "List",
            "switch item.kind {\n        case .a: Text(\"a\")\n        default: EmptyView()\n        }",
        );
        assert!(settled(ForEachConstantViews, &[&switch_empty, "struct EmptyView {}"])[0].is_empty());
    }

    #[test]
    fn syncReadOnMain_WithExplicitMainActorAndMainQueueClosures_ReportsTheRead() {
        for source in [
            "func load() { Task.detached { @MainActor in _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { Task.detached(priority: .userInitiated) { @MainActor in _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { Task.detached { @MainActor [fileURL] in _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { Task { @MainActor in _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() async { await MainActor.run { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() async { await MainActor.run(body: { _ = try? Data(contentsOf: fileURL) }) }\n",
            "func load() async { _ = await MainActor.run(resultType: Data?.self) { try? Data(contentsOf: fileURL) } }\n",
            "func load() async { await _Concurrency.MainActor.run { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() async { await Swift.MainActor.run { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { MainActor.assumeIsolated { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { MainActor.assumeIsolated({ _ = try? Data(contentsOf: fileURL) }) }\n",
            "func load() { _Concurrency.MainActor.assumeIsolated { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { Swift.MainActor.assumeIsolated { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { DispatchQueue.main.asyncAndWait { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { DispatchQueue.main.asyncAndWait(execute: { _ = try? Data(contentsOf: fileURL) }) }\n",
            "func load() { DispatchQueue.main.asyncAndWait(flags: .barrier) { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { Dispatch.DispatchQueue.main.asyncAndWait { _ = try? Data(contentsOf: fileURL) } }\n",
            "func load() { Task.detached { @MainActor in Task { _ = try? Data(contentsOf: fileURL) } } }\n",
            "func load() async { await MainActor.run { Task { _ = try? Data(contentsOf: fileURL) } } }\n",
        ] {
            assert_eq!(read_ranges(source), ["Data(contentsOf: fileURL)"], "{source}");
        }

        for source in [
            "func load() async { await MainActor.run { Task.detached { _ = try? Data(contentsOf: fileURL) } } }\n",
            "func load() { Task.detached { @MainActor in Task.detached { _ = try? Data(contentsOf: fileURL) } } }\n",
            "func load() { Task.detached { @MainActor in DispatchQueue.global().async { _ = try? Data(contentsOf: fileURL) } } }\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }

        let main_actor_run = "func load() async { await MainActor.run { _ = try? Data(contentsOf: fileURL) } }\n";
        assert!(settled(SyncReadOnMain, &[main_actor_run, "struct MainActor {}"])[0].is_empty());
        let assume = "func load() { MainActor.assumeIsolated { _ = try? Data(contentsOf: fileURL) } }\n";
        assert!(settled(SyncReadOnMain, &[assume, "struct MainActor {}"])[0].is_empty());
        let async_and_wait = "func load() { DispatchQueue.main.asyncAndWait { _ = try? Data(contentsOf: fileURL) } }\n";
        assert!(settled(SyncReadOnMain, &[async_and_wait, "struct DispatchQueue {}"])[0].is_empty());

        for helper_caller in [
            "struct Loader {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  func go() { Task.detached { @MainActor in _ = read() } }\n}\n",
            "struct Loader {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  func go() async { await MainActor.run { _ = read() } }\n}\n",
            "struct Loader {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  func go() { MainActor.assumeIsolated { _ = read() } }\n}\n",
            "struct Loader {\n  func read() -> Data? { try? Data(contentsOf: fileURL) }\n  func go() { DispatchQueue.main.asyncAndWait { _ = read() } }\n}\n",
        ] {
            assert_eq!(read_ranges(helper_caller), ["Data(contentsOf: fileURL)"], "{helper_caller}");
        }
    }

    #[test]
    fn syncReadOnMain_WithConcurrentClosuresAndFunctions_ReportsNothing() {
        for source in [
            "@MainActor\nfunc load() { Task { @concurrent in _ = try? Data(contentsOf: fileURL) } }\n",
            "@MainActor\nfunc load() { Task { @concurrent [fileURL] in _ = try? Data(contentsOf: fileURL) } }\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").onAppear {\n      Task { @concurrent in _ = try? Data(contentsOf: fileURL) }\n    }\n  }\n}\n",
            "func load() async { await MainActor.run { Task { @concurrent in _ = try? Data(contentsOf: fileURL) } } }\n",
            "func load() { Task.detached { @MainActor in Task { @concurrent in _ = try? Data(contentsOf: fileURL) } } }\n",
            "import SwiftUI\nstruct Row: View {\n  @concurrent func load() async { _ = try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\").task { await load() } }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  let load: @concurrent () async -> Data? = { try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\") }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  let load = { @concurrent () async in try? Data(contentsOf: fileURL) }\n  var body: some View { Text(\"Row\") }\n}\n",
        ] {
            assert!(read_ranges(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn syncReadOnMain_WithSendableLikeNamesCommentsOrForInInsidePropertyClosure_StillReports() {
        for member in [
            "let loadSendable = { try? Data(contentsOf: fileURL) }",
            "let nonisolatedLoader = { try? Data(contentsOf: fileURL) }",
            "let load /* @Sendable */ = { try? Data(contentsOf: fileURL) }",
            "let load = { for x in items { _ = try? Data(contentsOf: x) } }",
            "let load = { /* @Sendable */ for x in items { _ = try? Data(contentsOf: x) } }",
            "let load = { let isSendable = true; for x in items { _ = try? Data(contentsOf: x) } }",
            "let load: @MainActor @Sendable () -> Data? = { try? Data(contentsOf: fileURL) }",
            "let load = { @MainActor @Sendable in try? Data(contentsOf: fileURL) }",
            "let load: (@Sendable () -> Void) -> Data? = { _ in try? Data(contentsOf: fileURL) }",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  {member}\n  var body: some View {{ Text(\"Row\") }}\n}}\n"
            );
            assert_eq!(read_ranges(&source).len(), 1, "{member}");
        }
        for member in [
            "let load: (@Sendable () -> Data?)? = { try? Data(contentsOf: fileURL) }",
            "let load = { @Sendable [weak self] in try? Data(contentsOf: fileURL) }",
        ] {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  {member}\n  var body: some View {{ Text(\"Row\") }}\n}}\n"
            );
            assert!(read_ranges(&source).is_empty(), "{member}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithFloatAndModuleQualifiedTransforms_ReportsTheWrite() {
        let state = "@State private var value: CGFloat = 0";
        for transform in [
            "Float",
            "Swift.Float",
            "Swift.Double",
            "Swift.Int",
            "CoreGraphics.CGFloat",
            "CoreFoundation.CGFloat",
            "Foundation.CGFloat",
            "SwiftUI.CGFloat",
            "CoreGraphics.CGSize",
            "CoreFoundation.CGSize",
            "Foundation.CGSize",
            "CoreGraphics.CGRect",
            "CoreGraphics.CGPoint",
        ] {
            let modifier = format!(
                ".onGeometryChange(for: {transform}.self) {{ proxy in\n        proxy.size.width\n      }} action: {{ next in\n        value = next\n      }}"
            );
            assert_eq!(layout_ranges(&panel(state, &modifier)), ["value = next"], "{transform}");
        }
        for transform in ["Other.CGFloat", "Other.Float", "Swift.Bool", "Swift.String"] {
            let modifier = format!(
                ".onGeometryChange(for: {transform}.self) {{ proxy in\n        proxy.size.width\n      }} action: {{ next in\n        value = next\n      }}"
            );
            assert!(layout_ranges(&panel(state, &modifier)).is_empty(), "{transform}");
        }
    }

    #[test]
    fn guardedLayoutWrite_WithUnrelatedComparison_StillReportsTheWrite() {
        let state = "@State private var width: CGFloat = 0";
        for action in [
            "        if isEnabled == true { width = newWidth }",
            "        if mode == .compact { width = newWidth }",
            "        guard count > 0 else { return }\n        width = newWidth",
            "        if isReady != false { width = newWidth }",
            "        let ok = isEnabled == true\n        if ok { width = newWidth }",
            "        if otherValue.isLess(than: limit) { width = newWidth }",
        ] {
            assert_eq!(layout_ranges(&panel(state, &geometry(action))), ["width = newWidth"], "{action}");
        }
        let model_source = format!(
            "{}@Observable final class Model {{ var width: CGFloat = 0; var isEnabled = true }}\n",
            panel(
                "@State private var model = Model()",
                &geometry("        if model.isEnabled == true { model.width = newWidth }")
            )
        );
        assert_eq!(layout_ranges(&model_source), ["model.width = newWidth"]);
    }

    #[test]
    fn guardedLayoutWrite_WithMethodComparisonsAndDerivedValues_ReportsNothing() {
        let state = "@State private var width: CGFloat = 0";
        for action in [
            "        if newWidth.isLess(than: width) { width = newWidth }",
            "        if !newWidth.isEqual(to: width) { width = newWidth }",
            "        if newWidth.isLessThanOrEqualTo(100) { width = newWidth }",
            "        guard !newWidth.isEqual(to: width) else { return }\n        width = newWidth",
            "        let delta = abs(newWidth - width)\n        if delta > 1 { width = newWidth }",
            "        let changed = !newWidth.isEqual(to: width)\n        if changed { width = newWidth }",
            "        if newWidth.distance(to: width) > 1 { width = newWidth }",
        ] {
            assert!(layout_ranges(&panel(state, &geometry(action))).is_empty(), "{action}");
        }
        let two_arg = panel(
            state,
            ".onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { oldWidth, newWidth in\n        if abs(newWidth - oldWidth) > 1 { width = newWidth }\n      }",
        );
        assert!(layout_ranges(&two_arg).is_empty());
        let size_equal = panel(
            "@State private var size: CGSize = .zero",
            ".onGeometryChange(for: CGSize.self, of: { $0.size }) { newSize in\n        if !newSize.equalTo(size) { size = newSize }\n      }",
        );
        assert!(layout_ranges(&size_equal).is_empty());
    }

    #[test]
    fn mainHelperCalls_WithManyTypesAndCalls_FindsHelpersAndEdgesAccurately() {
        use std::fmt::Write as _;

        let mut source = String::from("import SwiftUI\n");
        for i in 0..300 {
            let _ = writeln!(source, "struct Dummy{i} {{ func f{i}() {{}} }}");
        }
        source.push_str(
            "struct Rows: View {\n  func leaf() {}\n  func mid() { leaf() }\n  var body: some View {\n    VStack {\n",
        );
        for _ in 0..200 {
            source.push_str("      let _ = mid()\n");
        }
        source.push_str("      Text(\"ok\")\n    }\n  }\n}\n");
        source.push_str("extension Rows {\n  func extHelper() { leaf() }\n}\n");
        let file = SourceFile::parse("Large.swift", source);
        let mut directs = Vec::new();
        let mut edges = Vec::new();
        main_helper_calls(
            &file,
            |owner, called| directs.push((owner.to_string(), called.to_string())),
            |owner, caller, called| edges.push((owner.to_string(), caller.to_string(), called.to_string())),
        );
        assert!(directs.iter().any(|(o, c)| o == "Rows" && c == "mid()"));
        assert!(edges.iter().any(|(o, c, t)| o == "Rows" && c == "mid()" && t == "leaf()"));
        assert!(edges.iter().any(|(o, c, t)| o == "Rows" && c == "extHelper()" && t == "leaf()"));
    }

    #[test]
    fn expensiveInitInBody_WithAGenericParameterNamedLikeTheFormatter_ReportsNothing() {
        let generic = "import SwiftUI\nprotocol Maker { init() }\nstruct Row<NumberFormatter: Maker>: View {\n  var body: some View {\n    let _ = NumberFormatter()\n    return Text(\"a\")\n  }\n}\n";
        assert!(ranges(ExpensiveInitInBody, &[generic]).is_empty());
        let plain = "import SwiftUI\nstruct Row: View {\n  var body: some View {\n    let _ = NumberFormatter()\n    return Text(\"a\")\n  }\n}\n";
        assert_eq!(ranges(ExpensiveInitInBody, &[plain]), ["NumberFormatter"]);
        let other = "import SwiftUI\nstruct Row<Item>: View {\n  var body: some View {\n    let _ = NumberFormatter()\n    return Text(\"a\")\n  }\n}\n";
        assert_eq!(ranges(ExpensiveInitInBody, &[other]), ["NumberFormatter"]);
    }

    #[test]
    fn swiftUiIdUuid_WithVolatileExpressions_ReportsEachFreshValue() {
        let cases = [
            ("UUID()", "UUID()"),
            ("UUID.init()", "UUID.init()"),
            ("Foundation.UUID()", "Foundation.UUID()"),
            ("Foundation.UUID.init()", "Foundation.UUID.init()"),
            ("UUID().uuidString", "UUID().uuidString"),
            ("UUID.init().uuidString", "UUID.init().uuidString"),
            ("Foundation.UUID().uuidString", "Foundation.UUID().uuidString"),
            ("NSUUID()", "NSUUID()"),
            ("NSUUID().uuidString", "NSUUID().uuidString"),
            ("Date()", "Date()"),
            ("Date.init()", "Date.init()"),
            ("Foundation.Date()", "Foundation.Date()"),
            ("Foundation.Date.init()", "Foundation.Date.init()"),
            ("Date.now", "Date.now"),
            ("Foundation.Date.now", "Foundation.Date.now"),
            ("Date().timeIntervalSince1970", "Date().timeIntervalSince1970"),
            ("Date.now.timeIntervalSince1970", "Date.now.timeIntervalSince1970"),
            ("Date().timeIntervalSinceReferenceDate", "Date().timeIntervalSinceReferenceDate"),
            ("Int.random(in: 0..<100)", "Int.random(in: 0..<100)"),
            ("Swift.Int.random(in: 0...100)", "Swift.Int.random(in: 0...100)"),
            ("UInt.random(in: 1...10)", "UInt.random(in: 1...10)"),
            ("Int64.random(in: 1...10)", "Int64.random(in: 1...10)"),
            ("UInt32.random(in: 1...10)", "UInt32.random(in: 1...10)"),
            ("Double.random(in: 0..<1)", "Double.random(in: 0..<1)"),
            ("Float.random(in: 0..<1)", "Float.random(in: 0..<1)"),
            ("Float16.random(in: 0..<1)", "Float16.random(in: 0..<1)"),
            ("CGFloat.random(in: 0..<1)", "CGFloat.random(in: 0..<1)"),
            ("CoreGraphics.CGFloat.random(in: 0..<1)", "CoreGraphics.CGFloat.random(in: 0..<1)"),
            ("TimeInterval.random(in: 0..<1)", "TimeInterval.random(in: 0..<1)"),
            ("Bool.random()", "Bool.random()"),
            ("arc4random()", "arc4random()"),
            ("Darwin.arc4random()", "Darwin.arc4random()"),
            ("arc4random_uniform(100)", "arc4random_uniform(100)"),
            ("Darwin.arc4random_uniform(100)", "Darwin.arc4random_uniform(100)"),
            ("CFAbsoluteTimeGetCurrent()", "CFAbsoluteTimeGetCurrent()"),
            ("CoreFoundation.CFAbsoluteTimeGetCurrent()", "CoreFoundation.CFAbsoluteTimeGetCurrent()"),
            ("CACurrentMediaTime()", "CACurrentMediaTime()"),
            ("QuartzCore.CACurrentMediaTime()", "QuartzCore.CACurrentMediaTime()"),
            ("ProcessInfo.processInfo.globallyUniqueString", "ProcessInfo.processInfo.globallyUniqueString"),
            ("(UUID())", "(UUID())"),
            ("(Date.now)", "(Date.now)"),
        ];
        for (expr, expected) in cases {
            let source = format!(
                "import SwiftUI\nstruct Row: View {{\n  var body: some View {{\n    Text(\"Row\").id({expr})\n  }}\n}}\n"
            );
            assert_eq!(ranges(SwiftUiIdUuid, &[&source]), [expected], "{expr}");
        }
        let chained = "import SwiftUI\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").id(UUID()).id(Date.now)\n  }\n}\n";
        assert_eq!(ranges(SwiftUiIdUuid, &[chained]), ["UUID()", "Date.now"]);
        let nested = "import SwiftUI\nstruct Row: View {\n  var body: some View {\n    VStack {\n      Text(\"Row\").id(Date.now)\n    }\n  }\n}\n";
        assert_eq!(ranges(SwiftUiIdUuid, &[nested]), ["Date.now"]);
    }

    #[test]
    fn swiftUiIdUuid_WithStableValuesAndShadowing_ReportsNothing() {
        let valid_cases = [
            "import SwiftUI\nstruct Row: View {\n  @State private var token = UUID()\n  var body: some View { Text(\"a\").id(token) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  let itemID = UUID()\n  var body: some View { Text(\"a\").id(itemID) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  let stamp = Date()\n  var body: some View { Text(\"a\").id(stamp) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(Date(timeIntervalSince1970: 0)) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(Date(timeIntervalSinceReferenceDate: 0)) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(Date.distantPast) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(Date.distantFuture) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(UUID(uuidString: \"00000000-0000-0000-0000-000000000000\")) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(\"static\") }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(42) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  struct Date: Hashable { static let now = Date() }\n  var body: some View { Text(\"a\").id(Date()).id(Date.now) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  struct UUID: Hashable {}\n  var body: some View { Text(\"a\").id(UUID()) }\n}\n",
            "import SwiftUI\nstruct Row: View {\n  struct Int { static func random(in r: Range<Swift.Int>) -> Swift.Int { 0 } }\n  var body: some View { Text(\"a\").id(Int.random(in: 0..<10)) }\n}\n",
            "import SwiftUI\nstruct Row<Date: Hashable>: View {\n  var body: some View { Text(\"a\").id(Date()) }\n}\n",
            "import SwiftUI\nstruct NotAView {\n  var body: some View { Text(\"a\").id(UUID()) }\n}\n",
        ];
        for source in valid_cases {
            assert!(ranges(SwiftUiIdUuid, &[source]).is_empty(), "{source}");
        }
        let date_use = "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(Date.now) }\n}\n";
        let uuid_use = "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"a\").id(UUID()) }\n}\n";
        assert!(ranges(SwiftUiIdUuid, &[date_use, "struct Date {}\n"]).is_empty());
        assert!(ranges(SwiftUiIdUuid, &[uuid_use, "struct UUID {}\n"]).is_empty());
        assert_eq!(ranges(SwiftUiIdUuid, &[date_use, "struct Unrelated {}\n"]), ["Date.now"]);
    }

    #[test]
    fn unstableIdentifiableId_WithUnstableComputedId_ReportsEachCase() {
        let cases = [
            ("struct S: Identifiable {\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            ("struct S: Identifiable {\n  var id: UUID { return UUID() }\n}\n", vec!["UUID()"]),
            (
                "struct S: Identifiable {\n  var id: String { get { UUID().uuidString } }\n}\n",
                vec!["UUID().uuidString"],
            ),
            ("struct S: Identifiable {\n  var id: UUID { get { UUID() } set {} }\n}\n", vec!["UUID()"]),
            (
                "struct S: Identifiable {\n  var id: String {\n    get {\n      let tag = \"x\"\n      _ = tag\n      return UUID().uuidString\n    }\n  }\n}\n",
                vec!["UUID().uuidString"],
            ),
            (
                "struct S: Identifiable {\n  var id: UUID {\n    set {}\n    @inline(__always) get { UUID() }\n  }\n}\n",
                vec!["UUID()"],
            ),
            ("struct S: Identifiable {\n  var id: Date { Date . now }\n}\n", vec!["Date . now"]),
            ("struct S: Identifiable {\n  typealias ID = UUID\n  var id: ID { UUID() }\n}\n", vec!["UUID()"]),
            (
                "struct S: Identifiable {\n  var id: Int {\n    let prefix = 0\n    _ = prefix\n    return Int.random(in: 0..<1000)\n  }\n}\n",
                vec!["Int.random(in: 0..<1000)"],
            ),
            ("struct S: Identifiable {\n  var id: Date { Date() }\n}\n", vec!["Date()"]),
            ("struct S: Identifiable {\n  var id: Date { Date.now }\n}\n", vec!["Date.now"]),
            ("struct S: Identifiable {\n  var id: Date { Date.init() }\n}\n", vec!["Date.init()"]),
            (
                "struct S: Identifiable {\n  var id: TimeInterval { Date().timeIntervalSince1970 }\n}\n",
                vec!["Date().timeIntervalSince1970"],
            ),
            (
                "struct S: Identifiable {\n  var id: Double { Double.random(in: 0..<1) }\n}\n",
                vec!["Double.random(in: 0..<1)"],
            ),
            (
                "struct S: Identifiable {\n  var id: Float { Float.random(in: 0..<1) }\n}\n",
                vec!["Float.random(in: 0..<1)"],
            ),
            (
                "struct S: Identifiable {\n  var id: CGFloat { CGFloat.random(in: 0..<1) }\n}\n",
                vec!["CGFloat.random(in: 0..<1)"],
            ),
            ("struct S: Identifiable {\n  var id: Bool { Bool.random() }\n}\n", vec!["Bool.random()"]),
            ("struct S: Identifiable {\n  var id: UInt32 { arc4random() }\n}\n", vec!["arc4random()"]),
            (
                "struct S: Identifiable {\n  var id: UInt32 { arc4random_uniform(100) }\n}\n",
                vec!["arc4random_uniform(100)"],
            ),
            (
                "struct S: Identifiable {\n  var id: CFAbsoluteTime { CFAbsoluteTimeGetCurrent() }\n}\n",
                vec!["CFAbsoluteTimeGetCurrent()"],
            ),
            (
                "struct S: Identifiable {\n  var id: CFTimeInterval { CACurrentMediaTime() }\n}\n",
                vec!["CACurrentMediaTime()"],
            ),
            ("struct S: Identifiable {\n  var id: String { NSUUID().uuidString }\n}\n", vec!["NSUUID().uuidString"]),
            (
                "struct S: Identifiable {\n  var id: String { ProcessInfo.processInfo.globallyUniqueString }\n}\n",
                vec!["ProcessInfo.processInfo.globallyUniqueString"],
            ),
            ("class C: Identifiable {\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            ("enum E: Identifiable {\n  case a\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            ("actor A: Identifiable {\n  nonisolated var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            ("struct Foo {}\nextension Foo: Identifiable {\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            ("struct Foo: Identifiable {}\nextension Foo {\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            (
                "struct Outer {\n  struct Inner {}\n}\nextension Outer.Inner: Identifiable {\n  var id: UUID { UUID() }\n}\n",
                vec!["UUID()"],
            ),
            (
                "struct Outer {\n  struct Inner: Identifiable {}\n}\nextension Outer.Inner {\n  var id: UUID { UUID() }\n}\n",
                vec!["UUID()"],
            ),
            ("struct S: Swift.Identifiable {\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            ("struct S: nonisolated Identifiable {\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            (
                "struct S: Hashable, Identifiable {\n  var id: Int { Int.random(in: 0...100) }\n}\n",
                vec!["Int.random(in: 0...100)"],
            ),
            ("protocol MyId: Identifiable {}\nstruct S: MyId {\n  var id: UUID { UUID() }\n}\n", vec!["UUID()"]),
            (
                "class Base: Identifiable {\n  var id: String { \"a\" }\n}\nclass Sub: Base {\n  override var id: String { UUID().uuidString }\n}\n",
                vec!["UUID().uuidString"],
            ),
            (
                "struct S: Identifiable {\n  let flag: Bool\n  var id: UUID {\n    if flag { return UUID() } else { return UUID() }\n  }\n}\n",
                vec!["UUID()"],
            ),
            (
                "struct S: Identifiable {\n  let flag: Bool\n  var id: Int {\n    if flag { Int.random(in: 1...10) } else { Int.random(in: 11...20) }\n  }\n}\n",
                vec!["Int.random(in: 1...10)"],
            ),
            (
                "struct S: Identifiable {\n  let kind: Int\n  var id: Int {\n    switch kind {\n    case 0: Int.random(in: 1...10)\n    default: Int.random(in: 11...20)\n    }\n  }\n}\n",
                vec!["Int.random(in: 1...10)"],
            ),
            ("struct S: Identifiable {\n  var id: UUID { (UUID()) }\n}\n", vec!["(UUID())"]),
        ];
        for (source, expected) in cases {
            assert_eq!(ranges(UnstableIdentifiableId, &[source]), expected, "{source}");
        }
    }

    #[test]
    fn unstableIdentifiableId_WithStableOrExcludedDeclarations_ReportsNothing() {
        let valid_cases = [
            "struct S: Identifiable {\n  let id = UUID()\n}\n",
            "struct S: Identifiable {\n  var id = UUID()\n}\n",
            "class S: Identifiable {\n  lazy var id = UUID()\n}\n",
            "struct S: Identifiable {\n  var id: UUID = UUID() { didSet {} }\n}\n",
            "struct S {\n  static var id: UUID { UUID() }\n}\n",
            "class S {\n  class var id: UUID { UUID() }\n}\n",
            "struct S: Identifiable {\n  let realID: String\n  var id: String { realID }\n  static var fallback: UUID { UUID() }\n}\n",
            "struct S: Identifiable {\n  let name: String\n  var id: String { name }\n}\n",
            "struct S: Identifiable {\n  var id: String { \"fixed\" }\n}\n",
            "struct S: Identifiable {\n  var id: Date { Date.distantPast }\n}\n",
            "struct S: Identifiable {\n  var id: Date { Date(timeIntervalSince1970: 0) }\n}\n",
            "struct S: Identifiable {\n  let flag: Bool\n  let stored = UUID()\n  var id: UUID {\n    if flag { return stored } else { return UUID() }\n  }\n}\n",
            "struct S: Identifiable {\n  let rawID: UUID?\n  var id: UUID {\n    guard let saved = rawID else { return UUID() }\n    return saved\n  }\n}\n",
            "struct S: Identifiable {\n  let flag: Bool\n  let stored = UUID()\n  var id: UUID {\n    guard flag else { return stored }\n    return UUID()\n  }\n}\n",
            "struct S: Identifiable {\n  let rawID: UUID?\n  var id: UUID { rawID ?? UUID() }\n}\n",
            "struct S: Identifiable {\n  let flag: Bool\n  let saved: Int\n  var id: Int {\n    if flag { saved } else { Int.random(in: 1...10) }\n  }\n}\n",
            "struct S: Identifiable {\n  let kind: Int\n  let saved: Int\n  var id: Int {\n    switch kind {\n    case 0: saved\n    default: Int.random(in: 1...10)\n    }\n  }\n}\n",
            "struct S: Identifiable {\n  let flag: Bool\n  let stored = UUID()\n  var id: UUID {\n    if flag { return UUID() }\n    return stored\n  }\n}\n",
            "struct NotId {\n  var id: UUID { UUID() }\n}\n",
            "struct S: Identifiable {\n  let id = UUID()\n  var fresh: UUID { UUID() }\n}\n",
            "struct Identifiable {}\nstruct S: Identifiable {\n  var id: UUID { UUID() }\n}\n",
            "struct S: Identifiable {\n  struct UUID {}\n  var id: UUID { UUID() }\n}\n",
            "struct S: Identifiable {\n  struct Date { static let now = Date() }\n  var id: Date { Date.now }\n}\n",
        ];
        for source in valid_cases {
            assert!(ranges(UnstableIdentifiableId, &[source]).is_empty(), "{source}");
        }
        let item = "struct S: Identifiable {\n  var id: UUID { UUID() }\n}\n";
        assert!(ranges(UnstableIdentifiableId, &[item, "protocol Identifiable {}\n"]).is_empty());
        assert!(ranges(UnstableIdentifiableId, &[item, "struct UUID {}\n"]).is_empty());
        assert_eq!(ranges(UnstableIdentifiableId, &[item, "struct Unrelated {}\n"]), ["UUID()"]);
    }

    #[test]
    fn forEachComputedData_WithInlineTransformations_ReportsDataArgument() {
        let cases = [
            ("items.filter { $0.isActive }", "items.filter { $0.isActive }"),
            ("items.sorted { $0.name < $1.name }", "items.sorted { $0.name < $1.name }"),
            ("items.sorted(by: { $0.name < $1.name })", "items.sorted(by: { $0.name < $1.name })"),
            ("items.sorted(using: KeyPathComparator(\\.name))", "items.sorted(using: KeyPathComparator(\\.name))"),
            ("items.map { $0.name }", "items.map { $0.name }"),
            ("items.compactMap { $0.isActive ? $0 : nil }", "items.compactMap { $0.isActive ? $0 : nil }"),
            ("items.flatMap { $0.children }", "items.flatMap { $0.children }"),
            ("items.reduce(into: []) { $0.append($1) }", "items.reduce(into: []) { $0.append($1) }"),
            ("items.shuffled()", "items.shuffled()"),
            ("items.lazy.filter { $0.isActive }", "items.lazy.filter { $0.isActive }"),
            ("Array(items.filter { $0.isActive }.enumerated())", "Array(items.filter { $0.isActive }.enumerated())"),
            ("Array(items.reversed())", "Array(items.reversed())"),
            ("Array(dict.values)", "Array(dict.values)"),
            ("Array(dict.keys)", "Array(dict.keys)"),
            (
                "Array(Dictionary(grouping: items, by: \\.group).keys)",
                "Array(Dictionary(grouping: items, by: \\.group).keys)",
            ),
            ("items.filter(\\.isActive).sorted(by: <)", "items.filter(\\.isActive).sorted(by: <)"),
            ("(items.filter { $0.isActive })", "(items.filter { $0.isActive })"),
        ];
        for (expr, expected) in cases {
            let source = format!(
                "import SwiftUI\nstruct Rows: View {{\n  let items: [Item]\n  var body: some View {{\n    ForEach({expr}, id: \\.id) {{ item in Text(item.name) }}\n  }}\n}}\n"
            );
            assert_eq!(ranges(ForEachComputedData, &[&source]), [expected], "{expr}");
        }
        let qualified = "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    SwiftUI.ForEach(items.filter { $0.ok }) { Text($0.name) }\n  }\n}\n";
        assert_eq!(ranges(ForEachComputedData, &[qualified]), ["items.filter { $0.ok }"]);
    }

    #[test]
    fn forEachComputedData_WithExpensiveComputedProperty_ReportsPropertyReference() {
        let cases = [
            ("var filteredItems: [Item] { items.filter { $0.isActive } }", "filteredItems", "filteredItems"),
            (
                "var sortedItems: [Item] { get { items.sorted { $0.name < $1.name } } }",
                "self.sortedItems",
                "self.sortedItems",
            ),
            ("var mappedItems: [String] { items.map(\\.name) }", "mappedItems", "mappedItems"),
            (
                "var loopedItems: [Item] {\n    var out: [Item] = []\n    for item in items where item.isActive { out.append(item) }\n    return out\n  }",
                "loopedItems",
                "loopedItems",
            ),
            (
                "var groupedKeys: [String] { Array(Dictionary(grouping: items, by: \\.group).keys) }",
                "groupedKeys",
                "groupedKeys",
            ),
            (
                "var filteredEnumerated: [(Int, Item)] { Array(items.filter { $0.isActive }.enumerated()) }",
                "filteredEnumerated",
                "filteredEnumerated",
            ),
        ];
        for (prop, arg, expected) in cases {
            let source = format!(
                "import SwiftUI\nstruct Rows: View {{\n  let items: [Item]\n  {prop}\n  var body: some View {{\n    ForEach({arg}, id: \\.id) {{ Text($0.name) }}\n  }}\n}}\n"
            );
            assert_eq!(ranges(ForEachComputedData, &[&source]), [expected], "{prop}");
        }
        let in_extension = "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View {\n    ForEach(activeItems) { Text($0.name) }\n  }\n}\nextension Rows {\n  var activeItems: [Item] { items.filter { $0.isActive } }\n}\n";
        assert_eq!(ranges(ForEachComputedData, &[in_extension]), ["activeItems"]);
    }

    #[test]
    fn forEachComputedData_WithLightweightOrSafeSources_ReportsNothing() {
        let valid_cases = [
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View { ForEach(items) { Text($0.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  @Binding var items: [Item]\n  var body: some View { ForEach($items) { $item in Text(item.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let model: Model\n  var items: [Item] { model.items }\n  var body: some View { ForEach(items) { Text($0.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let _items: [Item]\n  var items: [Item] { _items }\n  var body: some View { ForEach(items) { Text($0.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let a: [Item]\n  let b: [Item]\n  let flag: Bool\n  var items: [Item] { flag ? a : b }\n  var body: some View { ForEach(items) { Text($0.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View { ForEach(items.reversed()) { Text($0.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View { ForEach(Array(items.enumerated()), id: \\.offset) { _, item in Text(item.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var enumeratedItems: [(Int, Item)] { Array(items.enumerated()) }\n  var body: some View { ForEach(enumeratedItems, id: \\.offset) { _, item in Text(item.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View { ForEach(items.lazy.map { $0 }) { Text($0.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View { ForEach(items.indices, id: \\.self) { Text(items[$0].name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View { ForEach(items.prefix(5)) { Text($0.name) } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  var body: some View { ForEach(0..<10, id: \\.self) { Text(\"\\($0)\") } }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var filteredItems: [Item] { items.filter { $0.isActive } }\n  var body: some View {\n    let filteredItems = items\n    return ForEach(filteredItems) { Text($0.name) }\n  }\n}\n",
            "import SwiftUI\nstruct Rows: View {\n  var body: some View {\n    ForEach(subviews: content) { subview in subview }\n  }\n}\n",
        ];
        for source in valid_cases {
            assert!(ranges(ForEachComputedData, &[source]).is_empty(), "{source}");
        }
        let inline = "import SwiftUI\nstruct Rows: View {\n  let items: [Item]\n  var body: some View { ForEach(items.filter { $0.ok }) { Text($0.name) } }\n}\n";
        assert!(settled(ForEachComputedData, &[inline, "struct ForEach<T> {}\n"])[0].is_empty());
        assert_eq!(settled(ForEachComputedData, &[inline, "struct Unrelated {}\n"])[0].len(), 1);
    }

    #[test]
    fn swiftUiConditionalModifierExtension_WithBranchingModifiers_ReportsMethodName() {
        let cases = [
            (
                "import SwiftUI\nextension View {\n  @ViewBuilder\n  func `if`<Content: View>(_ condition: Bool, transform: (Self) -> Content) -> some View {\n    if condition {\n      transform(self)\n    } else {\n      self\n    }\n  }\n}\n",
                "`if`",
            ),
            (
                "import SwiftUI\nextension View {\n  @ViewBuilder\n  func ifLet<T, Content: View>(_ value: T?, transform: (Self, T) -> Content) -> some View {\n    if let value {\n      transform(self, value)\n    } else {\n      self\n    }\n  }\n}\n",
                "ifLet",
            ),
            (
                "import SwiftUI\nextension View {\n  @ViewBuilder\n  func ifElse<T: View, F: View>(_ cond: Bool, if t: (Self) -> T, else f: (Self) -> F) -> some View {\n    if cond { t(self) } else { f(self) }\n  }\n}\n",
                "ifElse",
            ),
            (
                "import SwiftUI\nextension View {\n  func applyIf<Content: View>(_ cond: Bool, transform: (Self) -> Content) -> AnyView {\n    if cond {\n      return AnyView(transform(self))\n    } else {\n      return AnyView(self)\n    }\n  }\n}\n",
                "applyIf",
            ),
            (
                "import SwiftUI\nextension View {\n  func earlyReturn<Content: View>(_ cond: Bool, transform: (Self) -> Content) -> AnyView {\n    if cond { return AnyView(transform(self)) }\n    return AnyView(self)\n  }\n}\n",
                "earlyReturn",
            ),
            (
                "import SwiftUI\nextension View {\n  func guardReturn<Content: View>(_ cond: Bool, transform: (Self) -> Content) -> AnyView {\n    guard cond else { return AnyView(self) }\n    return AnyView(transform(self))\n  }\n}\n",
                "guardReturn",
            ),
            (
                "import SwiftUI\nextension View {\n  @ViewBuilder\n  func highlighted(_ isHighlighted: Bool) -> some View {\n    if isHighlighted {\n      self.bold()\n    } else {\n      self\n    }\n  }\n}\n",
                "highlighted",
            ),
            (
                "import SwiftUI\nextension SwiftUI.View {\n  func ternaryIf<Content: View>(_ cond: Bool, transform: (Self) -> Content) -> AnyView {\n    cond ? AnyView(transform(self)) : AnyView(self)\n  }\n}\n",
                "ternaryIf",
            ),
            (
                "import SwiftUI\nextension View where Self: Equatable {\n  @ViewBuilder\n  func when(_ cond: Bool, transform: (Self) -> some View) -> some View {\n    if cond { transform(self) } else { self }\n  }\n}\n",
                "when",
            ),
            (
                "import SwiftUI\nextension View {\n  @ViewBuilder\n  func mixedAvail(_ cond: Bool) -> some View {\n    if #available(iOS 17, *), cond {\n      self.padding()\n    } else {\n      self\n    }\n  }\n}\n",
                "mixedAvail",
            ),
            (
                "import SwiftUI\nextension View {\n  func groupedIf<Content: View>(_ cond: Bool, transform: (Self) -> Content) -> some View {\n    Group {\n      if cond { transform(self) } else { self }\n    }\n  }\n}\n",
                "groupedIf",
            ),
            (
                "import SwiftUI\nextension View {\n  @ViewBuilder\n  func switched(_ style: Int) -> some View {\n    switch style {\n    case 1: self.bold()\n    default: self\n    }\n  }\n}\n",
                "switched",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(ranges(SwiftUiConditionalModifierExtension, &[source]), [expected], "{source}");
        }
    }

    #[test]
    fn swiftUiConditionalModifierExtension_WithExcludedPatterns_ReportsNothing() {
        let valid_cases = [
            "import SwiftUI\nextension View {\n  @ViewBuilder\n  func adapted() -> some View {\n    if #available(iOS 17, *) { self.padding() } else { self }\n  }\n}\n",
            "import SwiftUI\nextension View {\n  @ViewBuilder\n  func legacyAdapted() -> some View {\n    if #unavailable(iOS 17) { self.padding() } else { self }\n  }\n}\n",
            "import SwiftUI\nextension View {\n  @ViewBuilder\n  func compileTime() -> some View {\n    #if DEBUG\n    self.border(.red)\n    #else\n    self\n    #endif\n  }\n}\n",
            "import SwiftUI\nextension View {\n  func dimmed(_ flag: Bool) -> some View {\n    self.opacity(flag ? 0.5 : 1.0)\n  }\n}\n",
            "import SwiftUI\nextension View {\n  @ViewBuilder\n  func showOnlyIf(_ flag: Bool) -> some View {\n    if flag { self } else { EmptyView() }\n  }\n}\n",
            "import SwiftUI\nstruct Card: View {\n  let flag: Bool\n  var body: some View {\n    if flag { Text(\"A\") } else { Text(\"B\") }\n  }\n}\n",
            "import SwiftUI\nextension MyType {\n  func `if`(_ cond: Bool, transform: (Self) -> Self) -> Self {\n    if cond { transform(self) } else { self }\n  }\n}\n",
            "import SwiftUI\nextension Other.View {\n  @ViewBuilder\n  func `if`<T: View>(_ cond: Bool, transform: (Self) -> T) -> some View {\n    if cond { transform(self) } else { self }\n  }\n}\n",
            "import SwiftUI\nextension View {\n  func check(_ cond: Bool) -> Bool {\n    if cond { return true } else { return false }\n  }\n}\n",
        ];
        for source in valid_cases {
            assert!(ranges(SwiftUiConditionalModifierExtension, &[source]).is_empty(), "{source}");
        }
        let ext = "import SwiftUI\nextension View {\n  @ViewBuilder\n  func `if`<T: View>(_ cond: Bool, transform: (Self) -> T) -> some View {\n    if cond { transform(self) } else { self }\n  }\n}\n";
        assert!(settled(SwiftUiConditionalModifierExtension, &[ext, "protocol View {}\n"])[0].is_empty());
        assert_eq!(settled(SwiftUiConditionalModifierExtension, &[ext, "struct Unrelated {}\n"])[0].len(), 1);
    }

    #[test]
    fn swiftUiStoredViewClosure_IsOffByDefaultAndNotPending() {
        assert!(!SwiftUiStoredViewClosure.on_by_default());
        assert!(!SwiftUiStoredViewClosure.pending());
    }

    #[test]
    fn swiftUiStoredViewClosure_WithZeroArgReturningClosuresOnView_ReportsPropertyName() {
        let cases = [
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: () -> Content\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  @ViewBuilder let content: () -> Content\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: @ViewBuilder () -> Content\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: (() -> Content)?\n  var body: some View { content?() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: (() -> Content)!\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: Optional<() -> Content>\n  var body: some View { content?() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: Swift.Optional<() -> Content>\n  var body: some View { content?() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: @MainActor () -> Content\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card: SwiftUI.View {\n  var content: () -> any View\n  var body: some View { EmptyView() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let header, footer: () -> Content\n  var body: some View { VStack { header(); footer() } }\n}\n",
                vec!["header", "footer"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View> {\n  let content: () -> Content\n}\nextension Card: View {\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: (@ViewBuilder () -> Content)?\n  var body: some View { content?() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content>: View where Content: View {\n  let content: () -> Content\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content>: View where Content: SwiftUI.View & Sendable {\n  let content: () -> Content\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<Content where Content: View>: View {\n  let content: () -> Content\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card: View {\n  let content: () -> some View\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card: View {\n  let content: () -> some SwiftUI.View & Sendable\n  var body: some View { content() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Badge: View { var body: some View { EmptyView() } }\nstruct Card: View {\n  let makeBadge: () -> Badge\n  let makeOptionalBadge: () -> Badge?\n  var body: some View { makeBadge() }\n}\n",
                vec!["makeBadge", "makeOptionalBadge"],
            ),
            (
                "import SwiftUI\nstruct Card: View {\n  let copy: () -> Self\n  var body: some View { copy() }\n}\n",
                vec!["copy"],
            ),
            (
                "import SwiftUI\nstruct Outer<Content: View> {\n  struct Inner: View {\n    let content: () -> Content\n    var body: some View { content() }\n  }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<T>: View {\n  @ViewBuilder let content: () -> T\n  var body: some View { EmptyView() }\n}\n",
                vec!["content"],
            ),
            (
                "import SwiftUI\nstruct Card<T>: View {\n  let content: @SwiftUI.ViewBuilder () -> T\n  var body: some View { EmptyView() }\n}\n",
                vec!["content"],
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(ranges(SwiftUiStoredViewClosure, &[source]), expected, "{source}");
        }
    }

    #[test]
    fn swiftUiStoredViewClosure_WithExcludedClosuresAndTypes_ReportsNothing() {
        let valid_cases = [
            "import SwiftUI\nstruct Card: View {\n  let onTap: () -> Void\n  let action: () -> ()\n  let swiftVoid: () -> Swift.Void\n  let optionalAction: (() -> Void)?\n  let optionalVoidReturn: () -> Void?\n  let fatal: () -> Never\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\n@Observable final class ListNavigationController {}\nstruct ListScreen: View {\n  let makeController: () -> ListNavigationController\n  let makeOptionalController: () -> ListNavigationController?\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\nstruct Card: View {\n  let makeLabel: () -> String\n  let makeCount: () -> Int\n  let makeOptionalLabel: () -> String?\n  let makeItems: () -> [String]\n  let makePair: () -> (Int, String)\n  var body: some View { Text(makeLabel()) }\n}\n",
            "import SwiftUI\nstruct Card<T>: View {\n  let makeValue: () -> T\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\nstruct Card<T: Hashable>: View {\n  let makeKey: () -> T\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\nstruct Card<T: Observable>: View {\n  let makeModel: () -> T\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\nstruct Card: View {\n  let makeAny: () -> any CustomProtocol\n  let makeSome: () -> some Equatable\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\nstruct Outer<Content: View> {\n  struct Inner<Content>: View {\n    let makeValue: () -> Content\n    var body: some View { EmptyView() }\n  }\n}\n",
            "import SwiftUI\nstruct Card<Row: View>: View {\n  let row: (Item) -> Row\n  let keyed: (Int, String) -> Row\n  let unitParam: (()) -> Row\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\nstruct Card: View {\n  let fetch: () async -> String\n  let parse: () throws -> Int\n  var body: some View { EmptyView() }\n}\n",
            "import SwiftUI\nstruct Card: View {\n  var computed: () -> Text { { Text(\"hi\") } }\n  static let staticBuilder: () -> Text = { Text(\"hi\") }\n  var body: some View { computed() }\n}\n",
            "import SwiftUI\nstruct NotAView<Content> {\n  let content: () -> Content\n}\n",
            "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: Content\n  init(@ViewBuilder content: () -> Content) { self.content = content() }\n  var body: some View { content }\n}\n",
        ];
        for source in valid_cases {
            assert!(ranges(SwiftUiStoredViewClosure, &[source]).is_empty(), "{source}");
        }
        let card = "import SwiftUI\nstruct Card<Content: View>: View {\n  let content: () -> Content\n  var body: some View { content() }\n}\n";
        assert!(settled(SwiftUiStoredViewClosure, &[card, "protocol View {}\n"])[0].is_empty());
        assert_eq!(settled(SwiftUiStoredViewClosure, &[card, "struct Unrelated {}\n"])[0].len(), 1);
    }

    #[test]
    fn swiftUiStoredViewClosure_WithSdkTypes_ReportsViewsAndSkipsNonViews() {
        let (facts, directory) = crate::sdk::member_facts(&[(
            "SwiftUI",
            "public protocol View {}\npublic struct Text : View {}\npublic struct EmptyView : View {}\n",
        )]);
        let source = "import SwiftUI\nstruct Card: View {\n  let makeText: () -> Text\n  let makeQualifiedText: () -> SwiftUI.Text\n  let makeEmpty: () -> EmptyView\n  let makeString: () -> String\n  var body: some View { makeText() }\n}\n";
        let found = crate::module::settled_with_sdk(SwiftUiStoredViewClosure, &[source], facts);
        std::fs::remove_dir_all(directory).unwrap();
        let names: Vec<_> = found[0].iter().map(|f| &source[f.start..f.end]).collect();
        assert_eq!(names, ["makeText", "makeQualifiedText", "makeEmpty"]);
    }

    #[test]
    fn swiftUiStoredViewClosure_WithShadowedViewBuilder_OnlySuppressesUnconstrainedCase() {
        let unconstrained = "import SwiftUI\nstruct Card<T>: View {\n  @ViewBuilder let content: () -> T\n  var body: some View { EmptyView() }\n}\n";
        let constrained = "import SwiftUI\nstruct Card<Content: View>: View {\n  @ViewBuilder let content: () -> Content\n  var body: some View { content() }\n}\n";
        assert!(settled(SwiftUiStoredViewClosure, &[unconstrained, "struct ViewBuilder {}\n"])[0].is_empty());
        assert_eq!(settled(SwiftUiStoredViewClosure, &[constrained, "struct ViewBuilder {}\n"])[0].len(), 1);
    }

    #[test]
    fn emptySwiftUiLocalizedLabel_IsPendingDefaultOn() {
        assert!(EmptySwiftUiLocalizedLabel.pending());
        assert!(EmptySwiftUiLocalizedLabel.on_by_default());
    }

    #[test]
    fn emptySwiftUiLocalizedLabel_FlagsEmptyStringLiterals() {
        let cases = [
            ("import SwiftUI\nlet v = Text(\"\")\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = Text(#\"\"#)\n", vec!["#\"\"#"]),
            ("import SwiftUI\nlet v = Text(\"\"\"\n  \"\"\")\n", vec!["\"\"\"\n  \"\"\""]),
            ("import SwiftUI\nlet v = Toggle(\"\", isOn: $on)\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = Toggle(\"\", isOn: $on).labelsHidden()\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = Picker(\"\", selection: $sel) {}\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = Button(\"\") {}\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = Label(\"\", systemImage: \"star\")\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = TextField(\"\", text: $q)\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = TextField(\"\", text: $q, prompt: nil)\n", vec!["\"\""]),
            ("import SwiftUI\nlet v = Text((\"\"))\n", vec!["\"\""]),
            ("let v = SwiftUI.Text(\"\")\n", vec!["\"\""]),
        ];
        for (source, expected) in cases {
            assert_eq!(ranges(EmptySwiftUiLocalizedLabel, &[source]), expected, "{source}");
        }
    }

    #[test]
    fn emptySwiftUiLocalizedLabel_AllowsNonEmptyVerbatimPromptAndShadowing() {
        let valid_cases = [
            "import SwiftUI\nlet v = Text(verbatim: \"\")\n",
            "import SwiftUI\nlet v = Text(\"Hello\")\n",
            "import SwiftUI\nlet v = Text(\"\\(name)\")\n",
            "import SwiftUI\nlet v = Toggle(isOn: $on) { EmptyView() }\n",
            "import SwiftUI\nlet v = TextField(\"\", text: $q, prompt: Text(\"Search\"))\n",
            "import SwiftUI\nlet v = TextField(text: $q) { EmptyView() }\n",
            "import SwiftUI\nlet v = Button(action: {}) { EmptyView() }\n",
            "import SwiftUI\nlet v = Label(title: { EmptyView() }, icon: { Image(systemName: \"star\") })\n",
            "import SwiftUI\nstruct Text { init(_ value: String) {} }\nlet v = Text(\"\")\n",
        ];
        for source in valid_cases {
            assert!(ranges(EmptySwiftUiLocalizedLabel, &[source]).is_empty(), "{source}");
        }
    }

    #[test]
    fn emptyButtonAction_IsPendingDefaultOn() {
        assert!(EmptyButtonAction.pending());
        assert!(EmptyButtonAction.on_by_default());
    }

    #[test]
    fn emptyButtonAction_FlagsEmptyButtonAndTapGestureActions() {
        let cases = [
            ("import SwiftUI\nlet v = Button(action: {}) { Text(\"Go\") }\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Button(action: ({})) { Text(\"Go\") }\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Button(\"Go\") {}\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Button {} label: { Text(\"Go\") }\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Button(\"Go\", systemImage: \"star\") {}\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Button(\"Go\") {}.disabled(false)\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Button(\"Go\") {}.disabled(isLoading)\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Text(\"Tap\").onTapGesture {}\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Text(\"x\").onTapGesture {}.disabled(false)\n", vec!["{}"]),
            ("import SwiftUI\nlet v = Text(\"Tap\").onTapGesture { _ in }\n", vec!["{ _ in }"]),
            ("import SwiftUI\nlet v = Text(\"Tap\").onTapGesture(perform: {})\n", vec!["{}"]),
        ];
        for (source, expected) in cases {
            assert_eq!(ranges(EmptyButtonAction, &[source]), expected, "{source}");
        }
    }

    #[test]
    fn emptyButtonAction_AllowsCancelCommentedPreviewAndShadowing() {
        let valid_cases = [
            "import SwiftUI\nlet v = Button(\"Cancel\", role: .cancel) {}\n",
            "import SwiftUI\nlet v = Button(\"Cancel\", role: ButtonRole.cancel) {}\n",
            "import SwiftUI\nlet v = Button(\"No history\") {}.disabled(true)\n",
            "import SwiftUI\nlet v = Button(\"No history\") {}.font(.caption).disabled(true)\n",
            "import SwiftUI\nlet v = Text(\"x\").onTapGesture {}.disabled(true)\n",
            "import SwiftUI\nlet v = Button(action: { /* intentionally empty */ }) { Text(\"Go\") }\n",
            "import SwiftUI\nlet v = Button(\"Go\") {\n  // TODO: implement\n}\n",
            "import SwiftUI\nlet v = Button(action: go) { Text(\"Go\") }\n",
            "import SwiftUI\nlet v = Button(action: go) {}\n",
            "import SwiftUI\n#Preview { Button(\"Demo\") {} }\n",
            "import SwiftUI\n#Preview(\"Demo\") { Text(\"Tap\").onTapGesture {} }\n",
            "import SwiftUI\nlet v = Text(\"Tap\").onTapGesture { handle() }\n",
            "import SwiftUI\nlet v = Text(\"Tap\").onTapGesture { /* handled elsewhere */ }\n",
            "import SwiftUI\nlet v = Button(intent: RefreshIntent()) {}\n",
            "import SwiftUI\nlet v = Button(configuration: config) {}\n",
            "let v = c.onTapGesture {}\n",
            "import SwiftUI\nstruct Button { init(_ title: String, action: () -> Void) {} }\nlet v = Button(\"Go\") {}\n",
        ];
        for source in valid_cases {
            assert!(ranges(EmptyButtonAction, &[source]).is_empty(), "{source}");
        }
    }

    #[test]
    fn swiftUiStoredViewClosure_WithNonViewStdlibReturns_EmitsNoFindingsAndNoQueries() {
        let source = "\
import SwiftUI
struct Card: View {
  let s: () -> String
  let i: () -> Int
  let b: () -> Bool
  let d: () -> Date
  let u: () -> URL
  let id: () -> UUID
  let qs: () -> Swift.String
  let qd: () -> Foundation.Data
  var body: some View { EmptyView() }
}
";
        let file = SourceFile::parse("Card.swift", source.to_string());
        let mut reporter = Reporter::new(SwiftUiStoredViewClosure.id(), SwiftUiStoredViewClosure.default_severity());
        assert_eq!(SwiftUiStoredViewClosure.check(&file, &Options::default(), &mut reporter), Ok(()));
        assert!(reporter.findings.is_empty(), "unexpected findings: {:?}", reporter.findings);
    }

    #[test]
    fn emptySwiftUiLocalizedLabel_OnLargeNonSwiftUiFileWithEmptyStrings_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("import Foundation\nlet empty = \"\"\nfunc make() {\n");
        for idx in 0..2000 {
            let _ = writeln!(source, "  let l{idx} = Label(\"x\", value: {idx})");
            let _ = writeln!(source, "  let b{idx} = Button(\"y\", tag: {idx})");
        }
        source.push_str("}\n");
        let file = SourceFile::parse("Large.swift", source);
        let mut reporter =
            Reporter::new(EmptySwiftUiLocalizedLabel.id(), EmptySwiftUiLocalizedLabel.default_severity());
        let started = std::time::Instant::now();
        assert_eq!(EmptySwiftUiLocalizedLabel.check(&file, &Options::default(), &mut reporter), Ok(()));
        let elapsed = started.elapsed();
        assert!(reporter.findings.is_empty());
        assert!(elapsed < std::time::Duration::from_secs(2), "took {elapsed:?}");
    }

    #[test]
    fn emptyButtonAction_OnLargeUiKitFileWithButtons_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("import UIKit\nfunc make() {\n  let base = UIButton()\n");
        for idx in 0..4000 {
            let _ = writeln!(source, "  let b{idx} = UIButton(type: .system)");
        }
        source.push_str("  _ = base\n}\n");
        let file = SourceFile::parse("LargeUIKit.swift", source);
        let mut reporter = Reporter::new(EmptyButtonAction.id(), EmptyButtonAction.default_severity());
        let started = std::time::Instant::now();
        assert_eq!(EmptyButtonAction.check(&file, &Options::default(), &mut reporter), Ok(()));
        let elapsed = started.elapsed();
        assert!(reporter.findings.is_empty());
        assert!(elapsed < std::time::Duration::from_secs(2), "took {elapsed:?}");
    }

    #[test]
    fn swiftUiStoredViewClosure_OnLargeViewWithManyStoredProperties_StaysFast() {
        use std::fmt::Write;
        let mut source =
            String::from("import SwiftUI\nstruct Outer<A> {\n  struct Mid<B> {\n    struct Card<C: View>: View {\n");
        for idx in 0..500 {
            let _ = writeln!(source, "      let p{idx}: Int = {idx}");
        }
        source.push_str("      let content: () -> C\n      var body: some View { content() }\n    }\n  }\n}\n");
        let file = SourceFile::parse("LargeCard.swift", source.clone());
        let mut reporter = Reporter::new(SwiftUiStoredViewClosure.id(), SwiftUiStoredViewClosure.default_severity());
        let started = std::time::Instant::now();
        assert_eq!(SwiftUiStoredViewClosure.check(&file, &Options::default(), &mut reporter), Ok(()));
        let elapsed = started.elapsed();
        let names: Vec<_> = reporter.findings.iter().map(|f| &source[f.start..f.end]).collect();
        assert_eq!(names, ["content"]);
        assert!(elapsed < std::time::Duration::from_secs(3), "took {elapsed:?}");
    }
}
