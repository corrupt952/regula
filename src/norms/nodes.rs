use crate::module::Query;
use crate::norm::Reporter;
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};

pub(super) fn node_text(file: &SourceFile, index: usize) -> &str {
    let node = &file.syntax.nodes[index];
    &file.text[node.start as usize..node.end as usize]
}

pub(super) fn node_range(file: &SourceFile, index: usize) -> (usize, usize) {
    let node = &file.syntax.nodes[index];
    (node.start as usize, node.end as usize)
}

pub(super) fn code_in(file: &SourceFile, start: usize, end: usize) -> Vec<usize> {
    let first = file.code.partition_point(|&index| file.code_token(index).start() < start);
    file.code[first..]
        .iter()
        .take_while(|&&index| file.code_token(index).end() <= end)
        .map(|&index| index as usize)
        .collect()
}

pub(super) fn node_code(file: &SourceFile, index: usize) -> Vec<usize> {
    code_slice(file, index).iter().map(|&token| token as usize).collect()
}

pub(super) fn code_slice(file: &SourceFile, index: usize) -> &[u32] {
    let tokens = file.code_of(index);
    match tokens.split_last() {
        Some((&last, rest)) if file.code_text(last) == "," => rest,
        _ => tokens,
    }
}

pub(super) fn accessed_member(file: &SourceFile, access: usize) -> Option<&str> {
    if file.syntax.kind(access) != NodeKind::MemberAccessExpr {
        return None;
    }
    let [.., dot, member] = code_slice(file, access) else { return None };
    (file.code_text(*dot) == ".").then(|| bare(file.code_text(*member)))
}

pub(super) fn normalized(file: &SourceFile, index: usize) -> String {
    node_code(file, index).iter().map(|&token| file.token_text(token)).collect::<Vec<_>>().join(" ")
}

pub(super) const NAME_LOOKUP_PROBLEMS: &[&str] = &[
    "A call through a value stored first in a `public` or `open` member `var`, such as `public var queue = DispatchQueue.main`, or in a `var` with a property wrapper or another attribute that is not inert, goes unreported: code outside the run can assign the first, and the wrapper's declaration decides what reading the second returns, so the run cannot tell what the name holds. Declare it `let` or `public private(set) var` to have its uses found.",
];

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's grammar an operator that ends in `=` and is not a comparison is an assignment operator"
)]
pub(super) fn reassigned(file: &SourceFile, decl: usize, alias: &str) -> bool {
    let syntax = &file.syntax;
    syntax.of_kind(NodeKind::DeclReferenceExpr).any(|node| {
        let start = syntax.nodes[node].start as usize;
        if bare(node_text(file, node).trim()) != alias || file.bindings().declared_by(alias, start) != Some(decl) {
            return false;
        }
        let Some(parent) = syntax.parent(node) else { return false };
        match syntax.kind(parent) {
            NodeKind::InOutExpr => true,
            NodeKind::SequenceExpr => {
                let parts = syntax.children(parent);
                parts.first() == Some(node)
                    && parts.get(1).is_some_and(|operator| {
                        syntax.kind(operator) == NodeKind::AssignmentExpr
                            || (syntax.kind(operator) == NodeKind::BinaryOperatorExpr
                                && node_text(file, operator).trim().ends_with('=')
                                && !matches!(node_text(file, operator).trim(), "==" | "!=" | "<=" | ">=" | "==="))
                    })
            }
            _ => false,
        }
    })
}

pub(super) fn report_use(reporter: &mut Reporter, path: &str, found: Use, message: impl Into<String>) {
    reporter.report(found.start, found.end, message);
    reporter.unless(Query::Global(path.split('.').next().unwrap_or(path).to_string()));
    for query in found.unless {
        reporter.unless(query);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "a `.` in the looked-for path is member access, and the search of the text is a quick rejection before the tree decides"
)]
pub(super) fn uses_of<'a>(file: &'a SourceFile, path: &'a str, needs_call: bool) -> impl Iterator<Item = Use> + 'a {
    let syntax = &file.syntax;
    let kind = if path.contains('.') { NodeKind::MemberAccessExpr } else { NodeKind::DeclReferenceExpr };
    let root = path.split('.').next().unwrap_or(path);
    let present = file.text.contains(root);
    let aliased = if present { aliases(file, path, root, needs_call) } else { Vec::new() };
    syntax
        .of_kind(kind)
        .take_while(move |_| present)
        .filter_map(move |node| {
            if !node_text(file, node).chars().filter(|c| !c.is_whitespace()).eq(path.chars()) {
                return None;
            }
            if !called(file, node) && needs_call {
                return None;
            }
            let range = node_range(file, node);
            (!file.bindings().hides(root, range.0)).then(|| Use::plain(range))
        })
        .chain(aliased)
}

fn called(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    syntax.parent(node).is_some_and(|call| {
        let parts = syntax.children(call);
        syntax.kind(call) == NodeKind::FunctionCallExpr
            && parts.first() == Some(node)
            && parts.iter().any(|part| syntax.kind(part) == NodeKind::ArgumentList)
    })
}

pub(super) fn binding(file: &SourceFile, index: usize, alias: &str) -> Option<Vec<Query>> {
    let decl = &file.decls[index];
    match (decl.kind, decl.context) {
        (DeclKind::Let, _) => Some(Vec::new()),
        (DeclKind::Var, Context::CodeBody) => (!reassigned(file, index, alias)).then(Vec::new),
        (DeclKind::Var, Context::TypeBody) => member_binding(file, index, alias),
        _ => None,
    }
}

const SETTLED_ATTRIBUTES: &[&str] = &["@available", "@MainActor", "@nonobjc", "@preconcurrency"];

fn member_binding(file: &SourceFile, index: usize, alias: &str) -> Option<Vec<Query>> {
    member_binding_with(file, index, alias, written_here(file, alias))
}

pub(super) fn member_binding_with(
    file: &SourceFile,
    index: usize,
    alias: &str,
    written_in_file: bool,
) -> Option<Vec<Query>> {
    let decl = &file.decls[index];
    let owner = &file.decls[decl.parent?];
    let file_setter = decl.is_private()
        || decl.modifiers.iter().any(|modifier| matches!(modifier.as_str(), "private(set)" | "fileprivate(set)"));
    if decl.has_modifier("open")
        || decl.has_modifier("public") && !file_setter
        || decl.has_modifier("dynamic")
        || decl.attributes.iter().any(|attribute| !SETTLED_ATTRIBUTES.contains(&attribute.name.as_str()))
        || owner.kind == DeclKind::Struct
            && !decl.is_static()
            && !owner.children.iter().any(|&child| file.decls[child].kind == DeclKind::Init)
        || written_in_file
    {
        return None;
    }
    let mut unless = Vec::new();
    if !file_setter {
        unless.push(Query::Written(alias.to_string()));
    }
    if owner.kind == DeclKind::Class
        && !decl.is_static()
        && !decl.has_modifier("final")
        && !owner.has_modifier("final")
        && !decl.is_private()
        && let Some(class) = &owner.name
    {
        unless.push(Query::OverriddenBelow(class.clone(), alias.to_string()));
    }
    Some(unless)
}

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's grammar an operator that ends in `=` and is not a comparison is an assignment operator"
)]
fn written_here(file: &SourceFile, alias: &str) -> bool {
    let syntax = &file.syntax;
    let names = |node: usize| code_slice(file, node).iter().any(|&token| bare(file.code_text(token)) == alias);
    syntax.of_kind(NodeKind::SequenceExpr).any(|sequence| {
        let parts = syntax.children(sequence);
        let Some([target, operator]) = parts.first_chunk() else { return false };
        let assigns = syntax.kind(operator) == NodeKind::AssignmentExpr
            || syntax.kind(operator) == NodeKind::BinaryOperatorExpr
                && node_text(file, operator).trim().ends_with('=')
                && !matches!(node_text(file, operator).trim(), "==" | "!=" | "<=" | ">=" | "===" | "!==");
        assigns && names(target)
    }) || syntax.of_kind(NodeKind::InOutExpr).chain(syntax.of_kind(NodeKind::KeyPathExpr)).any(names)
}

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's grammar an operator that ends in `=` and is not a comparison is an assignment operator"
)]
pub(super) fn written_names(file: &SourceFile) -> std::collections::HashSet<&str> {
    let syntax = &file.syntax;
    let mut written = std::collections::HashSet::new();
    let mut add = |node: usize| written.extend(code_slice(file, node).iter().map(|&token| bare(file.code_text(token))));
    for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
        let parts = syntax.children(sequence);
        let Some([target, operator]) = parts.first_chunk() else { continue };
        let assigns = syntax.kind(operator) == NodeKind::AssignmentExpr
            || syntax.kind(operator) == NodeKind::BinaryOperatorExpr
                && node_text(file, operator).trim().ends_with('=')
                && !matches!(node_text(file, operator).trim(), "==" | "!=" | "<=" | ">=" | "===" | "!==");
        if assigns {
            add(target);
        }
    }
    syntax.of_kind(NodeKind::InOutExpr).chain(syntax.of_kind(NodeKind::KeyPathExpr)).for_each(add);
    written
}

pub(super) struct Use {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) unless: Vec<Query>,
}

impl Use {
    fn plain((start, end): (usize, usize)) -> Self {
        Self { start, end, unless: Vec::new() }
    }

    pub(super) fn range(&self) -> (usize, usize) {
        (self.start, self.end)
    }
}

fn initial_values<'a>(file: &'a SourceFile, index: usize, mut each: impl FnMut(&'a str, usize, usize)) {
    for bound in file.bound_of(&file.decls[index]) {
        let Some(value) = bound.value else { continue };
        if let (Some(&first), Some(&last)) = (code_slice(file, value).first(), code_slice(file, value).last()) {
            each(file.token_text(bound.token), first as usize, last as usize);
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "compares a member access with the looked-for path, directly or through `self.`, Swift's member access on self"
)]
fn aliases(file: &SourceFile, path: &str, root: &str, needs_call: bool) -> Vec<Use> {
    if !path.as_bytes().contains(&b'.') {
        return Vec::new();
    }
    let mut sources: Vec<(usize, &str, &str, Vec<Query>)> = Vec::new();
    for index in 0..file.decls.len() {
        initial_values(file, index, |name, first, last| {
            let Some(rest) = spelled_prefix(file, first, last, path) else { return };
            if file.bindings().hides(root, file.tokens[first].start()) {
                return;
            }
            let alias = bare(name);
            if let Some(unless) = binding(file, index, alias) {
                sources.push((index, alias, rest, unless));
            }
        });
    }
    let mut at = 0;
    while at < sources.len() {
        let (source, alias, rest) = (sources[at].0, sources[at].1, sources[at].2);
        let inherited = sources[at].3.clone();
        at += 1;
        for index in 0..file.decls.len() {
            initial_values(file, index, |name, first, last| {
                let chained = bare(name);
                if first != last
                    || bare(file.token_text(first)) != alias
                    || file.bindings().declared_by(alias, file.tokens[first].start()) != Some(source)
                    || sources.iter().any(|&(known, known_alias, ..)| known == index && known_alias == chained)
                {
                    return;
                }
                if let Some(mut unless) = binding(file, index, chained) {
                    unless.extend(inherited.iter().cloned());
                    sources.push((index, chained, rest, unless));
                }
            });
        }
    }
    let mut found = Vec::new();
    for (index, alias, rest, unless) in sources {
        let member = file.decls[index].context == Context::TypeBody;
        for node in file.syntax.of_kind(NodeKind::MemberAccessExpr) {
            let text: String = node_text(file, node).chars().filter(|c| !c.is_whitespace()).collect();
            let through_self =
                member && text.strip_prefix("self.").is_some_and(|tail| tail.strip_prefix(alias) == Some(rest));
            if !through_self && text.strip_prefix(alias) != Some(rest) {
                continue;
            }
            if !called(file, node) && needs_call {
                continue;
            }
            let (start, end) = node_range(file, node);
            if file.bindings().declared_by(alias, start) == Some(index) {
                found.push(Use { start, end, unless: unless.clone() });
            }
        }
    }
    found
}

#[expect(
    clippy::disallowed_methods,
    reason = "compares the tokens with the looked-for path, whose `.` is member access"
)]
fn spelled_prefix<'a>(file: &SourceFile, first: usize, last: usize, path: &'a str) -> Option<&'a str> {
    let mut at = 0;
    for token in file.tokens.get(first..=last)? {
        if token.is_comment() {
            continue;
        }
        let text = token.text(&file.text);
        if !path[at..].starts_with(text) {
            return None;
        }
        at += text.len();
    }
    (at > 0 && path[at..].starts_with('.')).then(|| &path[at..])
}

pub(super) fn closure_parameters(file: &SourceFile, clause: usize) -> Vec<usize> {
    let tokens = node_code(file, clause);
    let mut names = Vec::new();
    let parenthesized = tokens.first().is_some_and(|&first| file.token_text(first) == "(");
    let mut depth = 0i32;
    let mut expect_name = !parenthesized;
    for &token in &tokens {
        match file.token_text(token) {
            "(" | "[" | "<" => {
                depth += 1;
                if depth == 1 {
                    expect_name = true;
                }
                continue;
            }
            ")" | "]" | ">" => {
                depth -= 1;
                continue;
            }
            "," if depth == i32::from(parenthesized) => {
                expect_name = true;
                continue;
            }
            _ => {}
        }
        if expect_name && depth == i32::from(parenthesized) {
            names.push(token);
            expect_name = false;
        }
    }
    names
}

pub(super) fn generic_shadows(file: &SourceFile, node: usize, name: &str) -> bool {
    let syntax = &file.syntax;
    std::iter::once(node)
        .chain(syntax.ancestors(node))
        .filter_map(|owner| {
            syntax.children(owner).into_iter().find(|&part| syntax.kind(part) == NodeKind::GenericParameterClause)
        })
        .flat_map(|clause| syntax.children(clause))
        .filter(|&parameter| syntax.kind(parameter) == NodeKind::GenericParameter)
        .any(|parameter| {
            code_slice(file, parameter)
                .iter()
                .map(|&token| file.code_text(token))
                .take_while(|&text| text != ":")
                .last()
                .is_some_and(|text| unquoted(text) == name)
        })
}

pub(super) fn unquoted(name: &str) -> &str {
    name.trim_matches('`')
}

pub(crate) fn bare(name: &str) -> &str {
    unquoted(name).trim_start_matches('$')
}

#[expect(clippy::disallowed_methods, reason = "an attribute's name ends where Swift's identifier characters end")]
pub(super) fn has_attribute_child(file: &SourceFile, index: usize, name: &str) -> bool {
    file.syntax.children(index).into_iter().any(|child| {
        file.syntax.kind(child) == NodeKind::Attribute && {
            let text = node_text(file, child);
            text.strip_prefix(name).is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        }
    })
}

pub(super) fn has_modifier_child(file: &SourceFile, index: usize, name: &str) -> bool {
    file.syntax
        .children(index)
        .into_iter()
        .any(|child| file.syntax.kind(child) == NodeKind::Modifier && node_text(file, child) == name)
}

pub(super) fn owner(file: &SourceFile, index: usize) -> Option<usize> {
    file.syntax.ancestors(index).find(|&ancestor| match file.syntax.kind(ancestor) {
        NodeKind::ClosureExpr | NodeKind::Accessor => true,
        NodeKind::Decl(kind) => !matches!(kind, PortKind::Var | PortKind::Let),
        _ => false,
    })
}

pub(super) fn is_test_function(file: &SourceFile, index: usize) -> bool {
    file.syntax.kind(index) == NodeKind::Decl(PortKind::Func) && has_attribute_child(file, index, "@Test")
}

pub(super) fn function_name_token(file: &SourceFile, declaration: usize) -> Option<usize> {
    let tokens = file.code_of(declaration);
    let keyword = tokens.iter().position(|&token| file.code_text(token) == "func")?;
    tokens.get(keyword + 1).map(|&token| token as usize)
}

pub(super) fn in_test_body(file: &SourceFile, index: usize) -> bool {
    owner(file, index).is_some_and(|owner| is_test_function(file, owner))
}

pub(super) fn last_code_token(file: &SourceFile, index: usize) -> Option<usize> {
    let mut tokens = file.code_of(index).iter().copied();
    let last = tokens.next_back()?;
    let last = if file.code_text(last) == "," { tokens.next_back()? } else { last };
    Some(last as usize)
}

pub(super) const FORCE_STYLES: &[&str] = &["never", "allow_with_comment"];

pub(super) fn force_message(style: &str, message: &str) -> String {
    if style == "never" {
        return message.to_string();
    }
    let message = message.trim_end_matches('.');
    format!("{message}; to keep it, say why it cannot fail in a comment on this line or the line above.")
}

#[expect(
    clippy::disallowed_methods,
    reason = "`regula:` opens regula's own suppression comment, whose grammar regula defines"
)]
pub(super) fn explained_by_comment(file: &SourceFile, offset: usize) -> bool {
    let line = file.line_start(offset);
    let previous = if line == 0 { 0 } else { file.line_start(line - 1) };
    let end = file.line_end(offset);
    let first = file.tokens.partition_point(|token| token.start() < previous);
    file.tokens[first..].iter().take_while(|token| token.start() < end).any(|token| {
        let words = token.text(&file.text).trim_start_matches(['/', '*']).trim_end_matches(['*', '/']).trim();
        token.is_comment()
            && (token.start() >= line || token.first_on_line)
            && !words.is_empty()
            && !words.starts_with("regula:")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn codeIn_WithARange_ReturnsOnlyTheTokensInside() {
        let file = SourceFile::parse("a.swift", "let a = b + c".to_string());

        let tokens = code_in(&file, 8, 13);

        let texts: Vec<&str> = tokens.iter().map(|&token| file.token_text(token)).collect();
        assert_eq!(texts, ["b", "+", "c"]);
    }

    fn uses(source: &str, path: &str, needs_call: bool) -> Vec<String> {
        let file = SourceFile::parse("A.swift", source.to_string());
        uses_of(&file, path, needs_call)
            .filter(|found| found.unless.is_empty())
            .map(|found| source[found.start..found.end].to_string())
            .collect()
    }

    fn conditions(source: &str, path: &str) -> Vec<Vec<Query>> {
        let file = SourceFile::parse("A.swift", source.to_string());
        uses_of(&file, path, false).filter(|found| !found.unless.is_empty()).map(|found| found.unless).collect()
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_ThroughAMemberVarOtherFilesCanReach_AsksWhetherTheRunWritesIt() {
        let path = "DispatchQueue.main.async";
        let written = |name: &str| Query::Written(name.to_string());
        let overridden = |class: &str| Query::OverriddenBelow(class.to_string(), "queue".to_string());
        let final_class = "final class A {\n  var queue = DispatchQueue.main\n  func f() { queue.async {} }\n}\n";
        let main_actor = "final class A {\n  @MainActor var queue = DispatchQueue.main\n  @MainActor func f() { queue.async {} }\n}\n";
        let open_class = "class A {\n  var queue = DispatchQueue.main\n  func f() { self.queue.async {} }\n}\n";
        let initialized =
            "struct A {\n  var queue = DispatchQueue.main\n  init() {}\n  func f() { queue.async {} }\n}\n";
        let chained = "final class A {\n  var queue = DispatchQueue.main\n  func f() {\n    let main = queue\n    main.async {}\n  }\n}\n";
        let memberwise = "struct A {\n  var queue = DispatchQueue.main\n  func f() { queue.async {} }\n}\n";
        let public = "final class A {\n  public var queue = DispatchQueue.main\n  func f() { queue.async {} }\n}\n";
        let wrapped =
            "final class A {\n  @Published var queue = DispatchQueue.main\n  func f() { queue.async {} }\n}\n";
        let elsewhere = "final class A {\n  var queue = DispatchQueue.main\n  func f(b: A) { b.queue = .global(); queue.async {} }\n}\n";
        let key_path = "final class A {\n  private var queue = DispatchQueue.main\n  func f() { _ = \\A.queue; queue.async {} }\n}\n";

        assert_eq!(conditions(final_class, path), [vec![written("queue")]]);
        assert_eq!(conditions(main_actor, path), [vec![written("queue")]]);
        assert_eq!(conditions(open_class, path), [vec![written("queue"), overridden("A")]]);
        assert_eq!(conditions(initialized, path), [vec![written("queue")]]);
        assert_eq!(conditions(chained, path), [vec![written("queue")]]);
        for source in [memberwise, public, wrapped, elsewhere, key_path] {
            assert!(conditions(source, path).is_empty(), "{source}");
            assert!(uses(source, path, false).is_empty(), "{source}");
        }
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_WhereAnOwnDeclarationHidesTheName_SkipsOnlyTheUsesInItsScope() {
        let member = "struct Logger {\n  func print(_ s: String) {}\n  func run() { print(\"a\") }\n}\nextension Logger {\n  func more() { print(\"b\") }\n}\nfunc other() { print(\"c\") }\n";
        let local = "func f() {\n  print(\"a\")\n  let print = { (s: String) in }\n  print(\"b\")\n}\nfunc g() { print(\"c\") }\n";
        let parameter = "func f(Task: Job.Type) { Task.detached {} }\nfunc g() { Task.detached {} }\n";
        let closure =
            "let f = { (print: (String) -> Void) in print(\"a\") }\nlet g = { print in print(\"b\") }\nprint(\"c\")\n";
        let file_level = "func print(_ s: String) {}\nfunc f() { print(\"a\") }\n";
        let extended = "extension FileManager {\n  static func make() { FileManager.default.removeItem() }\n}\n";

        assert_eq!(uses(member, "print", true).len(), 1);
        assert_eq!(uses(local, "print", true).len(), 2);
        assert_eq!(uses(parameter, "Task.detached", false).len(), 1);
        assert_eq!(uses(closure, "print", true).len(), 1);
        assert!(uses(file_level, "print", true).is_empty());
        assert_eq!(uses(extended, "FileManager.default", false).len(), 1);
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_WhereABindingHidesTheName_SkipsOnlyTheUsesInItsScope() {
        let if_let = "if let print = logger { print(\"a\") } else { print(\"b\") }\nprint(\"c\")\n";
        let guard_let =
            "func f() {\n  guard let print = logger else { print(\"a\"); return }\n  print(\"b\")\n}\nprint(\"c\")\n";
        let while_let = "while let print = next() { print(\"a\") }\nprint(\"b\")\n";
        let for_in = "for print in printers { print(\"a\") }\nprint(\"b\")\n";
        let for_sequence = "for print in print(\"a\") where print(\"b\") { print(\"c\") }\n";
        let for_case = "for case let .some(print) in printers { print(\"a\") }\nprint(\"b\")\n";
        let switch_case = "switch value {\ncase let .some(print): print(\"a\")\ndefault: print(\"b\")\n}\n";
        let if_case = "if case .some(let print) = value { print(\"a\") }\nprint(\"b\")\n";
        let catch_let = "do { try run() } catch let print { print(\"a\") }\nprint(\"b\")\n";
        let member = "switch value {\ncase let Kind.print(x): print(x)\ndefault: break\n}\n";
        let dotted = "for Task in jobs { Task.detached {} }\nTask.detached {}\n";

        assert_eq!(uses(if_let, "print", true).len(), 2);
        assert_eq!(uses(guard_let, "print", true).len(), 2);
        assert_eq!(uses(while_let, "print", true).len(), 1);
        assert_eq!(uses(for_in, "print", true).len(), 1);
        assert_eq!(uses(for_sequence, "print", true).len(), 1);
        assert_eq!(uses(for_case, "print", true).len(), 1);
        assert_eq!(uses(switch_case, "print", true).len(), 1);
        assert_eq!(uses(if_case, "print", true).len(), 1);
        assert_eq!(uses(catch_let, "print", true).len(), 1);
        assert_eq!(uses(member, "print", true).len(), 1);
        assert_eq!(uses(dotted, "Task.detached", false).len(), 1);
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_ThroughALetHoldingTheStartOfThePath_FindsTheUse() {
        let path = "DispatchQueue.main.async";
        let local = "func f() {\n  let queue = DispatchQueue.main\n  queue.async {}\n}\n";
        let member = "final class A {\n  let queue = DispatchQueue.main\n  func f() { queue.async {} }\n}\n";
        let spaced = "let queue = DispatchQueue . main\nqueue . async {}\n";
        let variable = "func f() {\n  var queue = DispatchQueue.main\n  queue.async {}\n}\n";
        let assigned = "func f() {\n  var queue = DispatchQueue.main\n  queue = other\n  queue.async {}\n}\n";
        let compound = "func f() {\n  var queue = DispatchQueue.main\n  queue ??= other\n  queue.async {}\n}\n";
        let inout_use = "func f() {\n  var queue = DispatchQueue.main\n  swap(&queue, &other)\n  queue.async {}\n}\n";
        let stored = "final class A {\n  var queue = DispatchQueue.main\n  func f() { queue.async {} }\n}\n";
        let parameter = "let queue = DispatchQueue.main\nfunc f(queue: Q) { queue.async {} }\n";
        let before = "func f() {\n  queue.async {}\n  let queue = DispatchQueue.main\n}\n";
        let hidden_root =
            "struct DispatchQueue { static let main = Q() }\nlet queue = DispatchQueue.main\nqueue.async {}\n";
        let other_value = "let queue = DispatchQueue.global()\nqueue.async {}\n";
        let longer_name = "let queue = DispatchQueue.mainQueue\nqueue.async {}\n";

        assert_eq!(uses(local, path, false), ["queue.async"]);
        assert_eq!(uses(member, path, false), ["queue.async"]);
        assert_eq!(uses(spaced, path, false), ["queue . async"]);
        assert_eq!(uses(variable, path, false), ["queue.async"]);
        assert!(uses(assigned, path, false).is_empty());
        assert!(uses(compound, path, false).is_empty());
        assert!(uses(inout_use, path, false).is_empty());
        assert!(uses(stored, path, false).is_empty());
        assert!(uses(parameter, path, false).is_empty());
        assert!(uses(before, path, false).is_empty());
        assert!(uses(hidden_root, path, false).is_empty());
        assert!(uses(other_value, path, false).is_empty());
        assert!(uses(longer_name, path, false).is_empty());
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_ThroughATuplePattern_FindsOnlyTheElementHoldingTheStartOfThePath() {
        let path = "DispatchQueue.main.async";
        let first =
            "func f() {\n  let (queue, other) = (DispatchQueue.main, 1)\n  queue.async {}\n  other.async {}\n}\n";
        let second =
            "func f() {\n  let (other, queue) = (1, DispatchQueue.main)\n  queue.async {}\n  other.async {}\n}\n";
        let labeled = "func f() {\n  let (a: queue, b: other) = (a: DispatchQueue.main, b: 1)\n  queue.async {}\n}\n";
        let nested = "func f() {\n  let (count, (_, queue)) = (1, (2, DispatchQueue.main))\n  queue.async {}\n}\n";
        let chained =
            "func f() {\n  let (queue, other) = (DispatchQueue.main, 1)\n  let main = queue\n  main.async {}\n}\n";
        let assigned =
            "func f() {\n  var (queue, other) = (DispatchQueue.main, 1)\n  queue = other\n  queue.async {}\n}\n";
        let called = "func f() {\n  let (queue, other) = pair()\n  queue.async {}\n}\n";
        let uneven = "func f() {\n  let (queue, other) = (DispatchQueue.main, 1, 2)\n  queue.async {}\n}\n";

        assert_eq!(uses(first, path, false), ["queue.async"]);
        assert_eq!(uses(second, path, false), ["queue.async"]);
        assert_eq!(uses(labeled, path, false), ["queue.async"]);
        assert_eq!(uses(nested, path, false), ["queue.async"]);
        assert_eq!(uses(chained, path, false), ["main.async"]);
        assert!(uses(assigned, path, false).is_empty());
        assert!(uses(called, path, false).is_empty());
        assert!(uses(uneven, path, false).is_empty());
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_WithADottedPath_FindsOnlyTheWholePathFromItsRoot() {
        let source = "let t = Timer.scheduledTimer(withTimeInterval: 1) { _ in }\nTimer . scheduledTimer ()\nFoundation.Timer.scheduledTimer()\nx.Timer.scheduledTimer()\nTimerX.scheduledTimer()\nlet f = Timer.scheduledTimer\n";

        assert_eq!(
            uses(source, "Timer.scheduledTimer", false),
            ["Timer.scheduledTimer", "Timer . scheduledTimer", "Timer.scheduledTimer"]
        );
        assert_eq!(uses(source, "Timer.scheduledTimer", true), ["Timer.scheduledTimer", "Timer . scheduledTimer"]);
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_WithAPlainName_FindsCallsButNotDeclarationsOrMembers() {
        let source =
            "func dump(depth: Int) {}\nprint(\"a\")\ndocument.print(sender)\nitems.forEach(print)\nSwift.print(1)\n";

        assert_eq!(uses(source, "print", true), ["print"]);
        assert_eq!(uses(source, "print", false), ["print", "print"]);
        assert!(uses(source, "dump", true).is_empty());
    }

    #[test]
    #[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
    fn usesOf_WhenThePathIsOnlyInACommentOrString_FindsNothing() {
        let source = "// Task.detached\nlet s = \"Task.detached\"\nlet t = Task { }\n";

        assert!(uses(source, "Task.detached", false).is_empty());
        assert!(uses("", "Task.detached", false).is_empty());
    }
}
