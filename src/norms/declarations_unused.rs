use super::control_flow::{has_comment_between, statements};
use super::nodes::{bare, code_slice, last_code_token, node_text};
use super::numbers::member_expression;
use super::types::{Ty, Types, binary_precedence, standard_name, ungroup};
use super::{strings, with_empty_heading};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{Decl, DeclKind, NodeKind, SourceFile, TokenKind};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

fn part(file: &SourceFile, node: usize, kind: NodeKind) -> Option<usize> {
    let syntax = &file.syntax;
    syntax.children(node).into_iter().find(|&child| syntax.kind(child) == kind)
}

fn modifiers<'a>(file: &'a SourceFile, node: usize) -> impl Iterator<Item = &'a str> + 'a {
    let syntax = &file.syntax;
    syntax
        .children(node)
        .into_iter()
        .filter(move |&child| syntax.kind(child) == NodeKind::Modifier)
        .map(move |child| node_text(file, child))
}

fn has_attribute(file: &SourceFile, node: usize) -> bool {
    part(file, node, NodeKind::Attribute).is_some()
}

fn token_before(file: &SourceFile, offset: usize) -> Option<usize> {
    let index = file.code.partition_point(|&token| file.code_token(token).start() < offset);
    index.checked_sub(1).map(|index| file.code[index] as usize)
}

#[expect(
    clippy::disallowed_methods,
    reason = "reads the braces and blank lines around the removed lines to shape the edit"
)]
fn lines_removal(file: &SourceFile, start: usize, end: usize) -> Vec<Edit> {
    let text = &file.text;
    let line_start = file.line_start(start);
    let line_end = file.line_end(end);
    if !text[line_start..start].trim().is_empty()
        || !text[end..line_end].trim().is_empty()
        || has_comment_between(file, line_start, line_end)
    {
        return Vec::new();
    }
    let before = file.tokens.partition_point(|token| token.end() <= start);
    if let Some(previous) = before.checked_sub(1).map(|index| &file.tokens[index])
        && previous.is_comment()
        && file.line_of(previous.end()) + 1 >= file.line_of(start)
    {
        return Vec::new();
    }
    let (mut from, mut cut) = (line_start, line_end);
    let next = text[cut..file.line_end(cut)].trim();
    let previous_start = if line_start == 0 { 0 } else { file.line_start(line_start - 1) };
    let previous = text[previous_start..line_start].trim();
    if next.is_empty() && cut < text.len() && (line_start == 0 || previous.is_empty() || previous.ends_with('{')) {
        cut = file.line_end(cut);
    } else if line_start > 0 && previous.is_empty() && next.starts_with('}') {
        from = previous_start;
    }
    vec![Edit { start: from, end: cut, text: String::new() }]
}

fn declaration_removal(file: &SourceFile, start: usize, end: usize) -> Vec<Edit> {
    with_empty_heading(file, start, end, lines_removal(file, start, end))
}

#[expect(clippy::disallowed_methods, reason = "`try?` and `try!` are Swift keyword spellings")]
fn called_expression(file: &SourceFile, statement: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let mut node = statement;
    loop {
        match syntax.kind(node) {
            NodeKind::FunctionCallExpr => return Some(node),
            NodeKind::ReturnStmt | NodeKind::AwaitExpr => {}
            NodeKind::TryExpr
                if !node_text(file, node).strip_prefix("try").is_some_and(|rest| rest.starts_with(['?', '!'])) => {}
            _ => return None,
        }
        let [inner] = syntax.children(node).exact()?;
        node = inner;
    }
}

fn parameter_names(file: &SourceFile, parameter: usize) -> Option<(Option<&str>, &str)> {
    if part(file, parameter, NodeKind::InitializerClause).is_some() {
        return None;
    }
    let tokens = code_slice(file, parameter);
    let colon = tokens.iter().position(|&token| file.code_text(token) == ":")?;
    match tokens[..colon] {
        [name] if file.code_text(name) != "_" => {
            let name = bare(file.code_text(name));
            Some((Some(name), name))
        }
        [label, name] => {
            let label = file.code_text(label);
            Some(((label != "_").then(|| bare(label)), bare(file.code_text(name))))
        }
        _ => None,
    }
}

fn parameter_is_inout(file: &SourceFile, parameter: usize) -> bool {
    let tokens = code_slice(file, parameter);
    tokens
        .iter()
        .position(|&token| file.code_text(token) == ":")
        .and_then(|colon| tokens.get(colon + 1))
        .is_some_and(|&first| file.code_text(first) == "inout")
}

fn argument_names(file: &SourceFile, argument: usize) -> Option<((Option<&str>, &str), bool)> {
    let syntax = &file.syntax;
    if syntax.kind(argument) != NodeKind::LabeledExpr {
        return None;
    }
    let [mut value] = syntax.children(argument).exact()?;
    let inout = syntax.kind(value) == NodeKind::InOutExpr;
    if inout {
        let [inner] = syntax.children(value).exact()?;
        value = inner;
    }
    if syntax.kind(value) != NodeKind::DeclReferenceExpr || !syntax.children(value).is_empty() {
        return None;
    }
    let [name] = code_slice(file, value)[..] else { return None };
    let name = bare(file.code_text(name));
    let sigil = usize::from(inout);
    match code_slice(file, argument)[..] {
        [.., _] if code_slice(file, argument).len() == 1 + sigil => Some(((None, name), inout)),
        [label, colon, ..] if file.code_text(colon) == ":" && code_slice(file, argument).len() == 3 + sigil => {
            Some(((Some(bare(file.code_text(label))), name), inout))
        }
        _ => None,
    }
}

fn super_forward(file: &SourceFile, function: usize, signature: usize, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let [callee, arguments] = syntax.children(call).exact()?;
    if syntax.kind(callee) != NodeKind::MemberAccessExpr || syntax.kind(arguments) != NodeKind::ArgumentList {
        return None;
    }
    let [base] = syntax.children(callee).exact()?;
    if syntax.kind(base) != NodeKind::SuperExpr {
        return None;
    }
    let boundary = part(file, function, NodeKind::GenericParameterClause).unwrap_or(signature);
    let name = token_before(file, syntax.nodes[boundary].start as usize)?;
    let member = last_code_token(file, callee)?;
    if bare(file.token_text(name)) != bare(file.token_text(member)) {
        return None;
    }
    let clause = part(file, signature, NodeKind::ParameterClause)?;
    let parameters = syntax.children(clause);
    let passed = syntax.children(arguments);
    let forwarded = parameters.len() == passed.len()
        && parameters.iter().zip(passed.iter()).all(|(parameter, argument)| {
            let expected = parameter_names(file, parameter);
            expected.is_some()
                && argument_names(file, argument).is_some_and(|(names, inout)| {
                    Some(names) == expected && inout == parameter_is_inout(file, parameter)
                })
        });
    forwarded.then_some(name)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Access {
    Private,
    Fileprivate,
    Internal,
}

enum Initial {
    Written(usize),
    Nil,
    Required,
}

struct Member<'a> {
    name: &'a str,
    written_type: Option<&'a [u32]>,
    initial: Initial,
    spells_optional: bool,
    wrappers: Vec<&'a str>,
}

fn after_first(file: &SourceFile, node: usize) -> &[u32] {
    code_slice(file, node).get(1..).unwrap_or(&[])
}

fn same_tokens(file: &SourceFile, left: &[u32], right: &[u32]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(&a, &b)| file.code_text(a) == file.code_text(b))
}

fn is_observer_block(file: &SourceFile, block: usize) -> bool {
    let syntax = &file.syntax;
    let accessors = syntax.children(block);
    !accessors.is_empty()
        && accessors.iter().all(|accessor| {
            syntax.kind(accessor) == NodeKind::Accessor
                && matches!(node_text(file, accessor).split(['{', ' ', '(']).next(), Some("willSet" | "didSet"))
        })
}

fn memberwise_members(file: &SourceFile, block: usize) -> Option<(Vec<Member<'_>>, Access)> {
    let syntax = &file.syntax;
    let mut members = Vec::new();
    let mut access = Access::Internal;
    for member in syntax.children(block) {
        let kind = syntax.kind(member);
        if matches!(kind, NodeKind::IfConfigDecl | NodeKind::Decl(PortKind::MacroExpansion)) {
            return None;
        }
        if !matches!(kind, NodeKind::Decl(PortKind::Var | PortKind::Let)) {
            continue;
        }
        let mut level = Access::Internal;
        let mut instance = true;
        for modifier in modifiers(file, member) {
            match modifier {
                "static" | "class" => instance = false,
                "private" => level = Access::Private,
                "fileprivate" => level = Access::Fileprivate,
                _ => {}
            }
        }
        if !instance {
            continue;
        }
        let wrappers: Vec<&str> =
            attribute_names(file, member).filter(|attribute| !INERT_ATTRIBUTES.contains(attribute)).collect();
        let wrapper = !wrappers.is_empty();
        let mut bindings =
            syntax.children(member).into_iter().filter(|&child| syntax.kind(child) == NodeKind::PatternBinding);
        let (Some(binding), None) = (bindings.next(), bindings.next()) else { return None };
        if part(file, binding, NodeKind::AccessorBlock).is_some_and(|accessors| !is_observer_block(file, accessors)) {
            continue;
        }
        let pattern = part(file, binding, NodeKind::IdentifierPattern)?;
        let [name] = code_slice(file, pattern)[..] else { return None };
        let value = part(file, binding, NodeKind::InitializerClause);
        let variable = kind == NodeKind::Decl(PortKind::Var);
        if !variable && value.is_some() {
            continue;
        }
        let written_type =
            part(file, binding, NodeKind::TypeAnnotation).map(|annotation| after_first(file, annotation));
        let spells_optional = written_type.is_some_and(|tokens| {
            matches!(tokens, [first, open, ..] if file.code_text(*first) == "Optional" && file.code_text(*open) == "<")
        });
        let optional = spells_optional
            || written_type
                .is_some_and(|tokens| tokens.last().is_some_and(|&last| matches!(file.code_text(last), "?" | "!")));
        if wrapper && (!variable || written_type.is_none()) {
            return None;
        }
        let initial = match value {
            Some(value) => Initial::Written(value),
            None if variable && optional && !wrapper => Initial::Nil,
            None => Initial::Required,
        };
        access = access.min(level);
        members.push(Member { name: bare(file.code_text(name)), written_type, initial, spells_optional, wrappers });
    }
    Some((members, access))
}

fn takes_member(
    file: &SourceFile,
    types: &Types,
    parameter: usize,
    member: &Member,
    elsewhere: &mut Vec<Query>,
) -> bool {
    let syntax = &file.syntax;
    let tokens = code_slice(file, parameter);
    let [name, colon, rest @ ..] = tokens else { return false };
    if file.code_text(*colon) != ":" || bare(file.code_text(*name)) != member.name {
        return false;
    }
    let value = part(file, parameter, NodeKind::InitializerClause);
    let type_end = value.map_or(rest.len(), |value| {
        let start = syntax.nodes[value].start as usize;
        rest.partition_point(|&token| file.code_token(token).start() < start)
    });
    let mut written_type = &rest[..type_end];
    if written_type.first().is_some_and(|&first| file.code_text(first) == "@escaping") {
        written_type = &written_type[1..];
    }
    let typed = match (member.written_type, &member.initial) {
        (Some(expected), _) => same_tokens(file, written_type, expected),
        (None, Initial::Written(initial)) => {
            let Some([expression]) = syntax.children(*initial).exact() else { return false };
            if let Some(inferred) = types.expression_type(expression) {
                let Some(annotation) = syntax.children(parameter).into_iter().find(|&child| {
                    syntax.kind(child) != NodeKind::Attribute && syntax.kind(child) != NodeKind::InitializerClause
                }) else {
                    return false;
                };
                if types.written_type(annotation) != Some(inferred.resolved()) {
                    return false;
                }
                inferred_type_guards(file, expression, annotation, elsewhere);
                true
            } else {
                deferred_parameter_type(file, types, expression, written_type, elsewhere)
            }
        }
        _ => false,
    };
    if !typed {
        return false;
    }
    match (&member.initial, value) {
        (Initial::Required, None) => true,
        (Initial::Written(expected), Some(value)) => {
            same_tokens(file, after_first(file, value), after_first(file, *expected))
        }
        (Initial::Nil, Some(value)) => {
            matches!(after_first(file, value), [only] if file.code_text(*only) == "nil")
        }
        _ => false,
    }
}

fn inferred_type_guards(file: &SourceFile, expression: usize, annotation: usize, elsewhere: &mut Vec<Query>) {
    let syntax = &file.syntax;
    for node in std::iter::once(annotation).chain(syntax.descendants(annotation)) {
        if syntax.kind(node) == NodeKind::IdentifierType
            && let Some(&token) = code_slice(file, node).first()
            && standard_name(file.code_text(token))
        {
            elsewhere.push(Query::Global(file.code_text(token).to_string()));
        }
    }
    for node in std::iter::once(expression).chain(syntax.descendants(expression)) {
        let dependency = match syntax.kind(node) {
            NodeKind::BooleanLiteralExpr => Some(Ty::Bool.literal_type_name()),
            NodeKind::IntegerLiteralExpr => Some(Ty::Int.literal_type_name()),
            NodeKind::FloatLiteralExpr => Some(Ty::Double.literal_type_name()),
            NodeKind::StringLiteralExpr => Some(Ty::String.literal_type_name()),
            NodeKind::BinaryOperatorExpr => {
                let operator = node_text(file, node);
                binary_precedence(operator).map(|_| operator)
            }
            NodeKind::PrefixOperatorExpr => code_slice(file, node).first().map(|&token| file.code_text(token)),
            _ => None,
        };
        if let Some(name) = dependency {
            elsewhere.push(Query::Global(name.to_string()));
        }
    }
}

fn deferred_parameter_type(
    file: &SourceFile,
    types: &Types,
    expression: usize,
    written: &[u32],
    elsewhere: &mut Vec<Query>,
) -> bool {
    let [written] = written else { return false };
    let written = file.code_text(*written);
    let tokens = code_slice(file, expression);
    let typed = if let [callee, open, .., last] = tokens
        && file.syntax.kind(expression) == NodeKind::FunctionCallExpr
        && file.code_token(*callee).kind == TokenKind::Ident
        && file.code_text(*open) == "("
        && file.code_closing(*open) == Some(*last)
    {
        let callee = file.code_text(*callee);
        if standard_name(callee) || file.bindings().hides(bare(callee), file.code_token(tokens[0]).start()) {
            return false;
        }
        if written == callee {
            Query::KnownType(callee.to_string())
        } else {
            Query::ReturnsType(callee.to_string(), vec![written.to_string()])
        }
    } else if let Some((owner, member)) = member_expression(file, types, expression) {
        Query::StoredOfType { owner, member: member.to_string(), written: vec![written.to_string()], if_unknown: None }
    } else {
        return false;
    };
    elsewhere.push(Query::Not(Box::new(typed)));
    true
}

fn assigned_member(file: &SourceFile, statement: usize) -> Option<&str> {
    let syntax = &file.syntax;
    if syntax.kind(statement) != NodeKind::SequenceExpr {
        return None;
    }
    let [target, assignment, value] = syntax.children(statement).exact()?;
    if syntax.kind(target) != NodeKind::MemberAccessExpr
        || syntax.kind(assignment) != NodeKind::AssignmentExpr
        || syntax.kind(value) != NodeKind::DeclReferenceExpr
        || !syntax.children(value).is_empty()
    {
        return None;
    }
    let [base] = syntax.children(target).exact()?;
    let [this, _, member] = code_slice(file, target)[..] else { return None };
    let [source] = code_slice(file, value)[..] else { return None };
    let member = bare(file.code_text(member));
    (syntax.kind(base) == NodeKind::DeclReferenceExpr
        && file.code_text(this) == "self"
        && bare(file.code_text(source)) == member)
        .then_some(member)
}

fn initializer_access(file: &SourceFile, initializer: usize) -> Option<Access> {
    let mut access = Access::Internal;
    for modifier in modifiers(file, initializer) {
        access = match modifier {
            "private" => Access::Private,
            "fileprivate" => Access::Fileprivate,
            "internal" => Access::Internal,
            _ => return None,
        };
    }
    Some(access)
}

fn synthesized_kind(
    file: &SourceFile,
    types: &Types,
    initializer: usize,
    members: &[Member],
    access: Access,
    elsewhere: &mut Vec<Query>,
) -> Option<&'static str> {
    let syntax = &file.syntax;
    if has_attribute(file, initializer) {
        return None;
    }
    let written = initializer_access(file, initializer)?;
    let signature = part(file, initializer, NodeKind::FunctionSignature)?;
    let body = part(file, initializer, NodeKind::CodeBlock)?;
    let [clause] = syntax.children(signature).exact()?;
    if syntax.kind(clause) != NodeKind::ParameterClause
        || token_before(file, syntax.nodes[signature].start as usize)
            .is_none_or(|token| file.token_text(token) != "init")
    {
        return None;
    }
    let parameters = syntax.children(clause);
    let statements = statements(file, body);
    if parameters.is_empty() && statements.is_empty() {
        let defaulted = members.iter().all(|member| !matches!(member.initial, Initial::Required));
        return (defaulted && written == Access::Internal).then_some("default");
    }
    if written != access || parameters.len() != members.len() || statements.len() != members.len() {
        return None;
    }
    if !parameters
        .iter()
        .zip(members)
        .all(|(parameter, member)| takes_member(file, types, parameter, member, elsewhere))
    {
        return None;
    }
    let mut assigned = vec![false; members.len()];
    for &statement in &statements {
        let name = assigned_member(file, statement)?;
        let index = members.iter().position(|member| member.name == name)?;
        if std::mem::replace(&mut assigned[index], true) {
            return None;
        }
    }
    Some("memberwise")
}

pub(super) struct UnneededSynthesizedInitializer;

impl Norm for UnneededSynthesizedInitializer {
    norm_meta! {
        id: "unneeded-synthesized-initializer",
        group: Idioms,
        description: "Remove a struct's only `init` when Swift would synthesize the same one: its parameters are the stored properties in order, with their names, written types and defaults, its body only assigns `self.name = name`, and its access is the synthesized one's",
        known_problems: &[
            "A struct with a stored property whose property wrapper is declared in a binary framework or a package not fetched is left alone: the synthesized parameter takes the wrapped type only when every wrapper has an `init(wrappedValue:)`, and that declaration is not read. Wrappers of the run and of the SDK's Swift interfaces are read. Fetch the package, or remove the initializer by hand where the wrapper takes the same type.",
            "A struct with an attribute declared in a binary framework or a package not fetched gets the finding without a fix: a macro there may add an initializer that stops the synthesis. Macros and global actors of the run and of the SDK's Swift interfaces are read, and a macro with an `@attached(member)` role that names `init` or `arbitrary`, or with `@attached(memberAttribute)`, keeps the struct unreported. Fetch the package, or remove the initializer by hand where the macro adds none.",
            "Memberwise initializers go unchecked when an unannotated property has a default whose type cannot be established. Member types can be read from project declarations and available Swift SDK interfaces. Types may still be unresolved for members declared only in C or Objective-C headers, contextual or overloaded expressions the run cannot resolve, and closures whose parameter or return types are inferred or whose signature uses unsupported effects or attributes. Write the type of the property to have the struct checked.",
        ],
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let types = file.types();
        let first_finding = reporter.findings.len();
        for structure in syntax.of_kind(NodeKind::Decl(PortKind::Struct)) {
            let Some(block) = part(file, structure, NodeKind::MemberBlock) else { continue };
            let mut initializers = syntax
                .children(block)
                .into_iter()
                .filter(|&member| syntax.kind(member) == NodeKind::Decl(PortKind::Init));
            let (Some(initializer), None) = (initializers.next(), initializers.next()) else { continue };
            let Some((members, access)) = memberwise_members(file, block) else { continue };
            // Once private-swiftui-state makes the state private, the synthesized init is private too.
            if members.iter().any(|member| member.wrappers.iter().any(|&name| matches!(name, "State" | "StateObject")))
            {
                continue;
            }
            let mut elsewhere = Vec::new();
            let Some(kind) = synthesized_kind(file, &types, initializer, &members, access, &mut elsewhere) else {
                continue;
            };
            let Some(signature) = part(file, initializer, NodeKind::FunctionSignature) else { continue };
            let Some(keyword) = token_before(file, syntax.nodes[signature].start as usize) else { continue };
            let token = &file.tokens[keyword];
            let (start, end) = (syntax.nodes[initializer].start as usize, syntax.nodes[initializer].end as usize);
            let message = format!("Remove this initializer; Swift synthesizes the same {kind} initializer.");
            let custom: Vec<&str> =
                attribute_names(file, structure).filter(|&name| !is_inert_attribute(name)).collect();
            let emit = |reporter: &mut Reporter, fix: Vec<Edit>, queries: Vec<Query>| {
                reporter.report_with_fix(token.start(), token.end(), message.clone(), fix);
                for query in &elsewhere {
                    reporter.unless(query.clone());
                }
                if members.iter().any(|member| member.spells_optional) {
                    reporter.unless(Query::DeclaresType("Optional".to_string()));
                }
                for wrapper in members.iter().flat_map(|member| &member.wrappers) {
                    reporter.unless(Query::Not(Box::new(Query::WrapperTakesWrappedValue(wrapper.to_string()))));
                }
                for query in queries {
                    reporter.unless(query);
                }
            };
            let adds: Vec<Query> = custom.iter().map(|name| Query::MacroAddsMembers(name.to_string())).collect();
            if custom.is_empty() {
                emit(reporter, declaration_removal(file, start, end), adds);
                continue;
            }
            let unknown = custom
                .iter()
                .map(|name| Query::Not(Box::new(Query::KnownAttribute(name.to_string()))))
                .reduce(|first, second| Query::Either(Box::new(first), Box::new(second)));
            let (fixed, unfixed) = match unknown {
                Some(unknown) => (unknown.clone(), Query::Not(Box::new(unknown))),
                None => continue,
            };
            let mut fixed_queries = adds.clone();
            fixed_queries.push(fixed);
            emit(reporter, declaration_removal(file, start, end), fixed_queries);
            let mut unfixed_queries = adds;
            unfixed_queries.push(unfixed);
            emit(reporter, Vec::new(), unfixed_queries);
        }
        Query::batch_member_types(&mut reporter.findings[first_finding..]);
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct S {\n  let a: Int\n  public init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  private let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  let a: Int\n  init(_ a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  let a: Int\n  init(a: Int?) {\n    self.a = a ?? 0\n  }\n}",
                "struct S {\n  let a: Int\n  init(a: Int) {\n    self.a = a\n    load()\n  }\n}",
                "struct S {\n  let a: Int\n  let b: Int\n  init(b: Int, a: Int) {\n    self.a = a\n    self.b = b\n  }\n}",
                "struct S {\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n  init() {\n    a = 0\n  }\n}",
                "struct S {\n  var a: Int = 0\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  var a = 0\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  var grid = Grid()\n  init(grid: Grid = Grid()) {\n    self.grid = grid\n  }\n}",
                "struct Grid {}\nstruct S {\n  var grid = Grid()\n  init(grid: Other = Grid()) {\n    self.grid = grid\n  }\n}",
                "struct S {\n  var a = 0\n  init(a: Double = 0) {\n    self.a = a\n  }\n}",
                "struct S {\n  var a = -1\n  init(a: Double = -1) {\n    self.a = a\n  }\n}",
                "struct S {\n  @Wrapped var a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  #if DEBUG\n  let a: Int\n  #endif\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  @Binding var a: Int\n  init(a: Binding<Int>) {\n    _a = a\n  }\n}",
                "struct S {\n  @State var a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  let a: Int\n  @inlinable init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  let a: Int\n  init?(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  let a: Int\n  init(a: Int) throws {\n    self.a = a\n  }\n}",
                "struct S {\n  let a: Int\n  let b: Int\n  init(a: Int, b: Int) {\n    self.a = b\n    self.b = a\n  }\n}",
                "struct S {\n  var a: Optional<Int>\n  init(a: Optional<Int>) {\n    self.a = a\n  }\n}",
                "struct S {\n  var a: Int?\n  init(a: Int?) {\n    self.a = a\n  }\n}",
                "struct S {\n  var a: Int = 0\n  private init() {}\n}",
                "class C {\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
            ]),
            invalid: strings(&[
                "struct S {\n  let a: Int\n  var b: String\n  init(a: Int, b: String) {\n    self.a = a\n    self.b = b\n  }\n}",
                "struct S {\n  let a: Int\n  var b: String = \"\"\n  init(a: Int, b: String = \"\") {\n    self.a = a\n    self.b = b\n  }\n}",
                "struct S {\n  var a: Int?\n  init(a: Int? = nil) {\n    self.a = a\n  }\n}",
                "struct S {\n  private let a: Int\n  private init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  let id = 1\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  var a = 0\n  init() {}\n}",
                "struct S {\n  var a = 0\n  var b = \"\"\n  init(a: Int = 0, b: String = \"\") {\n    self.a = a\n    self.b = b\n  }\n}",
                "struct S {\n  var a = -1\n  var b = -0.5\n  init(a: Int = -1, b: Double = -0.5) {\n    self.a = a\n    self.b = b\n  }\n}",
                "struct S {\n  @MainActor var a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  let run: () -> Void\n  init(run: @escaping () -> Void) {\n    self.run = run\n  }\n}",
                "struct S {\n  let a: Int\n  let b: Int\n  init(a: Int, b: Int) {\n    self.b = b\n    self.a = a\n  }\n}",
                "struct S {\n  static let shared = S(a: 1)\n  let a: Int\n  var double: Int { a * 2 }\n  var c: Int = 0 {\n    didSet { print(c) }\n  }\n  init(a: Int, c: Int = 0) {\n    self.a = a\n    self.c = c\n  }\n}",
                "@MainActor struct S {\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct Grid {}\nstruct S {\n  var grid = Grid()\n  init(grid: Grid = Grid()) {\n    self.grid = grid\n  }\n}",
                "struct S {\n  private(set) var a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  nonisolated(unsafe) var a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  private let id = 1\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}",
                "struct S {\n  lazy var a: Int = 0\n  init(a: Int = 0) {\n    self.a = a\n  }\n}",
                "struct S {\n  var a: Optional<Int>\n  init(a: Optional<Int> = nil) {\n    self.a = a\n  }\n}",
                "struct S {\n  private var a = 0\n  init() {}\n}",
            ]),
            fixed: vec![
                (
                    "struct S {\n  let a: Int\n\n  init(a: Int) {\n    self.a = a\n  }\n}\n".to_string(),
                    "struct S {\n  let a: Int\n}\n".to_string(),
                ),
                (
                    "struct S {\n\n  // MARK: - Properties\n\n  let a: Int\n\n  // MARK: - Initialization\n\n  init(a: Int) {\n    self.a = a\n  }\n}\n".to_string(),
                    "struct S {\n\n  // MARK: - Properties\n\n  let a: Int\n}\n".to_string(),
                ),
                (
                    "struct S {\n\n  // MARK: - Properties\n\n  var a = 0\n\n  // MARK: - Initialization\n\n  init() {}\n\n  // MARK: - Methods\n\n  func f() {}\n}\n".to_string(),
                    "struct S {\n\n  // MARK: - Properties\n\n  var a = 0\n\n  // MARK: - Methods\n\n  func f() {}\n}\n".to_string(),
                ),
                (
                    "struct S {\n  var a = 0\n\n  // MARK: - Initialization\n\n  init() {}\n\n  func f() {}\n}\n".to_string(),
                    "struct S {\n  var a = 0\n\n  // MARK: - Initialization\n\n  func f() {}\n}\n".to_string(),
                ),
                (
                    "struct S {\n  var a = 0\n\n  // MARK: - Initialization\n\n  init() {}\n\n  // Kept for later.\n}\n".to_string(),
                    "struct S {\n  var a = 0\n\n  // MARK: - Initialization\n\n  // Kept for later.\n}\n".to_string(),
                ),
                (
                    "struct S {\n  var a = 0\n  // MARK: - Initialization\n  init() {}\n}\n".to_string(),
                    "struct S {\n  var a = 0\n  // MARK: - Initialization\n  init() {}\n}\n".to_string(),
                ),
                (
                    "struct S {\n  var a = 0\n  init() {} // keeps S() explicit\n}\n".to_string(),
                    "struct S {\n  var a = 0\n  init() {} // keeps S() explicit\n}\n".to_string(),
                ),
                (
                    "@MainActor struct S {\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}\n".to_string(),
                    "@MainActor struct S {\n  let a: Int\n}\n".to_string(),
                ),
                (
                    "@Model struct S {\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}\n".to_string(),
                    "@Model struct S {\n  let a: Int\n  init(a: Int) {\n    self.a = a\n  }\n}\n".to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

const ACCESS_LEVELS: &[&str] = &["open", "public", "package", "internal", "fileprivate", "private"];

fn written_access(file: &SourceFile, node: usize) -> Option<&str> {
    modifiers(file, node).find(|modifier| ACCESS_LEVELS.contains(modifier))
}

fn is_type(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Decl(PortKind::Struct | PortKind::Class | PortKind::Enum | PortKind::Actor))
}

fn member_context(kind: NodeKind) -> bool {
    is_type(kind) || matches!(kind, NodeKind::Decl(PortKind::Protocol | PortKind::Extension))
}

enum Scope {
    Local,
    File,
    Member(usize),
}

fn scope_of(file: &SourceFile, declaration: usize) -> Scope {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(declaration) {
        match syntax.kind(ancestor) {
            NodeKind::CodeBlock | NodeKind::ClosureExpr | NodeKind::AccessorBlock | NodeKind::Accessor => {
                return Scope::Local;
            }
            NodeKind::Decl(_) => return Scope::Member(ancestor),
            _ => {}
        }
    }
    Scope::File
}

pub(super) fn differs_from_extension(file: &SourceFile, declaration: usize) -> bool {
    let Scope::Member(enclosing) = scope_of(file, declaration) else { return false };
    file.syntax.kind(enclosing) == NodeKind::Decl(PortKind::Extension)
        && matches!(written_access(file, enclosing), Some("public" | "package" | "open" | "fileprivate" | "private"))
}

fn declarations_out_from(file: &SourceFile, enclosing: usize) -> impl Iterator<Item = usize> + '_ {
    let syntax = &file.syntax;
    std::iter::once(enclosing)
        .chain(syntax.ancestors(enclosing))
        .filter(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::Decl(_)))
}

fn is_narrow(file: &SourceFile, declaration: usize) -> bool {
    matches!(written_access(file, declaration), Some("private" | "fileprivate"))
}

fn implicit_access(file: &SourceFile, declaration: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let enclosing = match scope_of(file, declaration) {
        Scope::Local => return None,
        Scope::File => return Some("internal"),
        Scope::Member(enclosing) => enclosing,
    };
    let narrowed = declarations_out_from(file, enclosing)
        .any(|ancestor| is_type(syntax.kind(ancestor)) && is_narrow(file, ancestor));
    let access = match syntax.kind(enclosing) {
        NodeKind::Decl(PortKind::Extension) => match written_access(file, enclosing) {
            Some("private") => "fileprivate",
            Some(access) => access,
            None => "internal",
        },
        NodeKind::Decl(PortKind::Protocol) => return None,
        _ => "internal",
    };
    Some(if narrowed && access != "private" { "fileprivate" } else { access })
}

pub(super) struct RedundantSetAccessControl;

impl Norm for RedundantSetAccessControl {
    norm_meta! {
        id: "redundant-set-access-control",
        group: Style,
        description: "Leave out a setter access level such as `private(set)` when it equals the access the property already has, written or implied by the declaration around it",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for modifier in syntax.of_kind(NodeKind::Modifier) {
            let [level, open, set, close] = code_slice(file, modifier)[..] else { continue };
            if file.code_text(open) != "(" || file.code_text(set) != "set" || file.code_text(close) != ")" {
                continue;
            }
            let Some(declaration) = syntax.parent(modifier) else { continue };
            if !matches!(syntax.kind(declaration), NodeKind::Decl(PortKind::Var | PortKind::Subscript)) {
                continue;
            }
            let level = file.code_text(level);
            let Some(access) = written_access(file, declaration).or_else(|| implicit_access(file, declaration)) else {
                continue;
            };
            if level != access {
                continue;
            }
            let (start, end) = (syntax.nodes[modifier].start as usize, syntax.nodes[modifier].end as usize);
            let mut fix = lines_removal(file, start, end);
            if fix.is_empty() {
                let spaces = file.text[end..].len() - file.text[end..].trim_start_matches([' ', '\t']).len();
                fix.push(Edit { start, end: end + spaces, text: String::new() });
            }
            reporter.report_with_fix(
                start,
                end,
                format!("Remove `{level}(set)`; the setter already has the property's `{access}` access."),
                fix,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct S {\n  private(set) public var a = 0\n}",
                "struct S {\n  public private(set) var a = 0\n}",
                "public let a = 0",
                "var a = 0",
                "private final class A {\n  private(set) var value = 0\n}",
                "fileprivate class A {\n  public fileprivate(set) var value = 0\n}",
                "extension Color {\n  public internal(set) static var some = 0\n}",
                "public extension A {\n  internal(set) var e = 0\n}",
                "private extension A {\n  private(set) var e = 0\n}",
                "struct S {\n  fileprivate(set) var a = 0\n}",
            ]),
            invalid: strings(&[
                "struct S {\n  private(set) private var a = 0\n}",
                "fileprivate(set) fileprivate var a = 0",
                "internal(set) internal var a = 0",
                "class A {\n  internal(set) var value = 0\n}",
                "fileprivate class A {\n  fileprivate(set) var value = 0\n}",
                "private extension A {\n  fileprivate(set) static var value = 0\n}",
                "public extension A {\n  public(set) var e = 0\n}",
                "private struct A {\n  struct B {\n    fileprivate(set) var value = 0\n  }\n}",
                "struct S {\n  internal(set) subscript(i: Int) -> Int {\n    get { 0 }\n    set {}\n  }\n}",
                "internal(set) var a = 0",
            ]),
            fixed: vec![
                (
                    "struct S {\n  private private(set) var a = 0\n}\n".to_string(),
                    "struct S {\n  private var a = 0\n}\n".to_string(),
                ),
                (
                    "class A {\n  internal(set) var value = 0\n}\n".to_string(),
                    "class A {\n  var value = 0\n}\n".to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

fn leading_name(text: &str) -> &str {
    let text = text.trim_start().trim_start_matches(['$', '`']);
    let end = text.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(text.len());
    &text[..end]
}

fn function_name(file: &SourceFile, function: usize) -> Option<usize> {
    let boundary = part(file, function, NodeKind::GenericParameterClause)
        .or_else(|| part(file, function, NodeKind::FunctionSignature))?;
    token_before(file, file.syntax.nodes[boundary].start as usize)
}

fn type_name(file: &SourceFile, declaration: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let boundary = syntax.children(declaration).into_iter().find(|&child| {
        matches!(
            syntax.kind(child),
            NodeKind::GenericParameterClause
                | NodeKind::InheritanceClause
                | NodeKind::GenericWhereClause
                | NodeKind::MemberBlock
        )
    })?;
    token_before(file, syntax.nodes[boundary].start as usize).map(|token| bare(file.token_text(token)))
}

fn extended_name(file: &SourceFile, extension: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let extended = syntax
        .children(extension)
        .into_iter()
        .find(|&child| matches!(syntax.kind(child), NodeKind::IdentifierType | NodeKind::MemberType))?;
    last_code_token(file, extended).map(|token| bare(file.token_text(token)))
}

fn is_stored(file: &SourceFile, binding: usize) -> bool {
    part(file, binding, NodeKind::AccessorBlock).is_none_or(|accessors| is_observer_block(file, accessors))
}

const INERT_ATTRIBUTES: &[&str] = &[
    "available",
    "backDeployed",
    "concurrent",
    "discardableResult",
    "frozen",
    "inlinable",
    "inline",
    "MainActor",
    "nonobjc",
    "preconcurrency",
    "Sendable",
    "warn_unqualified_access",
    "_alwaysEmitIntoClient",
    "_disfavoredOverload",
    "_effects",
    "_optimize",
    "_semantics",
    "_spi",
    "_transparent",
];

fn attribute_names(file: &SourceFile, declaration: usize) -> impl Iterator<Item = &str> + '_ {
    let syntax = &file.syntax;
    syntax
        .children(declaration)
        .into_iter()
        .filter(move |&child| syntax.kind(child) == NodeKind::Attribute)
        .map(move |attribute| leading_name(node_text(file, attribute).trim_start_matches('@')))
}

const SPECIAL_ATTRIBUTES: &[&str] =
    &["objcMembers", "dynamicMemberLookup", "resultBuilder", "dynamicCallable", "main", "propertyWrapper"];

pub(crate) fn is_inert_attribute(attribute: &str) -> bool {
    INERT_ATTRIBUTES.contains(&attribute)
}

fn custom_attribute(attribute: &str, actors: &[&str]) -> bool {
    !SPECIAL_ATTRIBUTES.contains(&attribute) && !INERT_ATTRIBUTES.contains(&attribute) && !actors.contains(&attribute)
}

pub(crate) fn keeps_member(attribute: &str, member: &str) -> bool {
    implicit_use(attribute, member, &[])
}

fn implicit_use(attribute: &str, member: &str, actors: &[&str]) -> bool {
    match attribute {
        "objcMembers" | "dynamicMemberLookup" => false,
        "resultBuilder" => matches!(
            member,
            "buildBlock"
                | "buildPartialBlock"
                | "buildOptional"
                | "buildEither"
                | "buildArray"
                | "buildExpression"
                | "buildFinalResult"
                | "buildLimitedAvailability"
        ),
        "dynamicCallable" => member == "dynamicallyCall",
        "main" => member == "main",
        "propertyWrapper" => matches!(member, "wrappedValue" | "projectedValue"),
        attribute => custom_attribute(attribute, actors),
    }
}

fn global_actors(file: &SourceFile) -> Vec<&str> {
    file.decls
        .iter()
        .filter(|decl| decl.has_attribute("@globalActor"))
        .filter_map(|decl| decl.name.as_deref().map(bare))
        .collect()
}

struct Candidate<'a> {
    name: usize,
    enclosing: usize,
    stored: bool,
    fileprivate: bool,
    custom: Vec<&'a str>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's lexical grammar an identifier starts with a letter, `_` or a backtick, so any other name is an operator function's"
)]
fn private_member_names<'a>(file: &'a SourceFile, declaration: usize, actors: &[&str], names: &mut Vec<Candidate<'a>>) {
    let syntax = &file.syntax;
    let Some(access @ ("private" | "fileprivate")) = written_access(file, declaration) else { return };
    let Scope::Member(enclosing) = scope_of(file, declaration) else { return };
    let enclosing_kind = syntax.kind(enclosing);
    if !(is_type(enclosing_kind) || enclosing_kind == NodeKind::Decl(PortKind::Extension))
        || modifiers(file, declaration).any(|modifier| matches!(modifier, "override" | "dynamic" | "optional"))
    {
        return;
    }
    let mut custom = Vec::new();
    for attribute in attribute_names(file, declaration) {
        if is_inert_attribute(attribute) || actors.contains(&attribute) {
            continue;
        }
        if !custom_attribute(attribute, actors) {
            return;
        }
        custom.push(attribute);
    }
    let fileprivate = access == "fileprivate";
    let instance = !modifiers(file, declaration).any(|modifier| matches!(modifier, "static" | "class"));
    if syntax.kind(declaration) == NodeKind::Decl(PortKind::Func) {
        if let Some(name) = function_name(file, declaration)
            && file.token_text(name).starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '`')
            && bare(file.token_text(name)) != "callAsFunction"
        {
            names.push(Candidate { name, enclosing, stored: false, fileprivate, custom });
        }
        return;
    }
    for binding in syntax.children(declaration) {
        if syntax.kind(binding) != NodeKind::PatternBinding || !is_stored(file, binding) {
            continue;
        }
        if let Some(pattern) = part(file, binding, NodeKind::IdentifierPattern)
            && let [name] = code_slice(file, pattern)[..]
        {
            names.push(Candidate {
                name: name as usize,
                enclosing,
                stored: instance,
                fileprivate,
                custom: custom.clone(),
            });
        }
    }
}

#[derive(Default)]
struct TypeFacts<'a> {
    narrow: bool,
    conforms: bool,
    synthesizes: bool,
    attributes: Vec<&'a str>,
    declarations: Vec<usize>,
    inherited: Vec<usize>,
}

const SYNTHESIZED_CONFORMANCES: &[&str] = &["Equatable", "Hashable", "Codable", "Encodable", "Decodable"];

struct Unreferenced<'a> {
    owners: HashMap<&'a str, HashSet<Option<&'a str>>>,
    visited: HashSet<(&'a str, &'a str)>,
    literal_defaults: HashMap<&'a str, HashSet<&'static str>>,
}

impl<'a> Unreferenced<'a> {
    fn new(file: &'a SourceFile, candidates: &[Candidate<'_>], types: &MemberTypes<'a>) -> Self {
        let mut owners: HashMap<_, HashSet<_>> = HashMap::new();
        for candidate in candidates {
            owners
                .entry(bare(file.token_text(candidate.name)))
                .or_default()
                .insert(types.candidate_owner(candidate.enclosing));
        }
        Self { owners, visited: HashSet::new(), literal_defaults: HashMap::new() }
    }

    fn mark_any(&mut self, name: &str) -> bool {
        self.owners.remove(name);
        self.owners.is_empty()
    }

    fn mark(&mut self, name: &'a str, owner: &'a str, types: &MemberTypes<'a>) -> bool {
        let Some(owners) = self.owners.get_mut(name) else { return self.owners.is_empty() };
        if self.visited.contains(&(name, owner)) {
            return false;
        }
        owners.remove(&None);
        let mut next = vec![owner];
        while let Some(owner) = next.pop() {
            if !self.visited.insert((name, owner)) {
                continue;
            }
            owners.remove(&Some(owner));
            if let Some(parents) = types.parents.get(owner) {
                let Some(parents) = parents else { return self.mark_any(name) };
                next.extend(parents);
            }
        }
        if owners.is_empty() {
            return self.mark_any(name);
        }
        false
    }
}

fn access_parts(file: &SourceFile, node: usize) -> Option<(Option<usize>, &str)> {
    let syntax = &file.syntax;
    let tokens = code_slice(file, node);
    let arguments = part(file, node, NodeKind::DeclNameArguments);
    let end = arguments.map_or(tokens.len(), |arguments| {
        tokens.partition_point(|&token| file.code_token(token).start() < syntax.nodes[arguments].start as usize)
    });
    let [.., dot, member] = tokens[..end] else {
        // The file's token index omits tokens inside string interpolation.
        let end = arguments.map_or(syntax.nodes[node].end, |args| syntax.nodes[args].start);
        let text = &file.text[syntax.nodes[node].start as usize..end as usize];
        let (_, member) = text.rsplit_once('.')?;
        return Some((None, member.trim()));
    };
    if file.code_text(dot) != "." {
        return None;
    }
    let base =
        syntax.children(node).first().filter(|&base| syntax.nodes[base].end as usize <= file.code_token(dot).start());
    Some((base, file.code_text(member)))
}

fn mark_references<'a>(file: &'a SourceFile, types: &MemberTypes<'a>, pending: &mut Unreferenced<'a>) {
    let syntax = &file.syntax;
    for node in syntax.of_kind(NodeKind::DeclReferenceExpr) {
        let name = code_slice(file, node)
            .first()
            .map_or_else(|| leading_name(node_text(file, node)), |&token| bare(file.code_text(token)));
        if !pending.owners.contains_key(name) {
            continue;
        }
        let context = syntax.ancestors(node).find(|&node| {
            matches!(syntax.kind(node), NodeKind::SelectorExpr | NodeKind::KeyPathExpr)
                || member_context(syntax.kind(node))
        });
        if let Some(concrete) = context.and_then(|node| types.constrained_self.get(&node).copied())
            && pending.mark(name, concrete, types)
        {
            return;
        }
        if let Some(owner) = context.and_then(|node| types.owner(node)) {
            // An extension of a nested type has no lexical type ancestors in the tree.
            for outer in std::iter::successors(Some(owner), |path| path.rsplit_once('.').map(|(outer, _)| outer)) {
                if pending.mark(name, outer, types) {
                    return;
                }
            }
        } else if pending.mark_any(name) {
            return;
        }
    }
    for node in syntax.of_kind(NodeKind::MemberAccessExpr) {
        let Some((base, member)) = access_parts(file, node) else { continue };
        let name = bare(member);
        if !pending.owners.contains_key(name) {
            continue;
        }
        let mut defaults = Vec::new();
        let owner = if let Some(path) = syntax.ancestors(node).find(|&node| syntax.kind(node) == NodeKind::KeyPathExpr)
        {
            types.key_path_root(path).filter(|&(access, _)| access == node).map(|(_, owner)| owner)
        } else {
            if let Some(base) = base.map(|base| ungroup(file, base))
                && syntax.kind(base) == NodeKind::DeclReferenceExpr
                && matches!(node_text(file, base), "self" | "Self")
                && let Some(context) = types.enclosing(base).next()
                && let Some(&concrete) = types.constrained_self.get(&context)
                && pending.mark(name, concrete, types)
            {
                return;
            }
            base.and_then(|base| types.receiver(base, 8, &mut defaults))
        };
        let done = match owner {
            Some(owner) => {
                if !defaults.is_empty() {
                    pending.literal_defaults.entry(name).or_default().extend(defaults);
                }
                pending.mark(name, owner, types)
            }
            None => pending.mark_any(name),
        };
        if done {
            return;
        }
    }
    for node in syntax.of_kind(NodeKind::LabeledExpr) {
        if let [label, colon, ..] = code_slice(file, node)[..]
            && file.code_text(colon) == ":"
            && pending.mark_any(bare(file.code_text(label)))
        {
            return;
        }
    }
    for node in syntax
        .of_kind(NodeKind::ClosureCaptureClause)
        .chain(syntax.of_kind(NodeKind::Attribute))
        .chain(syntax.of_kind(NodeKind::SelectorExpr))
        .chain(syntax.of_kind(NodeKind::KeyPathExpr).filter(|&node| types.key_path_root(node).is_none()))
    {
        for &token in code_slice(file, node) {
            if pending.mark_any(bare(file.code_text(token))) {
                return;
            }
        }
    }
    if syntax.of_kind(NodeKind::Decl(PortKind::Protocol)).next().is_none() {
        return;
    }
    for requirement in
        syntax.of_kind(NodeKind::Decl(PortKind::Func)).chain(syntax.of_kind(NodeKind::Decl(PortKind::Var)))
    {
        let Scope::Member(owner) = scope_of(file, requirement) else { continue };
        if syntax.kind(owner) != NodeKind::Decl(PortKind::Protocol) {
            continue;
        }
        if syntax.kind(requirement) == NodeKind::Decl(PortKind::Func) {
            if let Some(name) = function_name(file, requirement)
                && pending.mark_any(bare(file.token_text(name)))
            {
                return;
            }
            continue;
        }
        for binding in syntax.children(requirement) {
            if let Some(pattern) = part(file, binding, NodeKind::IdentifierPattern)
                && let [name] = code_slice(file, pattern)[..]
                && pending.mark_any(bare(file.code_text(name)))
            {
                return;
            }
        }
    }
}

fn enclosing_name(file: &SourceFile, enclosing: usize) -> Option<&str> {
    if file.syntax.kind(enclosing) == NodeKind::Decl(PortKind::Extension) {
        extended_name(file, enclosing)
    } else {
        type_name(file, enclosing)
    }
}

fn extended_path(file: &SourceFile, extension: usize) -> Option<String> {
    let syntax = &file.syntax;
    let extended = syntax
        .children(extension)
        .into_iter()
        .find(|&child| matches!(syntax.kind(child), NodeKind::IdentifierType | NodeKind::MemberType))?;
    nominal_path(file, extended)
}

fn constrained_self_type(file: &SourceFile, extension: usize) -> Option<String> {
    let syntax = &file.syntax;
    let clause = part(file, extension, NodeKind::GenericWhereClause)?;
    syntax.children(clause).into_iter().filter(|&node| syntax.kind(node) == NodeKind::Requirement).find_map(|node| {
        let [left, right] = syntax.children(node).exact()?;
        let other = match (node_text(file, left), node_text(file, right)) {
            ("Self", _) => right,
            (_, "Self") => left,
            _ => return None,
        };
        let tokens = code_slice(file, node);
        let operator =
            tokens.partition_point(|&token| file.code_token(token).start() < syntax.nodes[left].end as usize);
        (file.code_text(*tokens.get(operator)?) == "==").then_some(())?;
        nominal_path(file, other)
    })
}

fn nominal_path(file: &SourceFile, node: usize) -> Option<String> {
    if !matches!(
        file.syntax.kind(node),
        NodeKind::IdentifierType
            | NodeKind::MemberType
            | NodeKind::DeclReferenceExpr
            | NodeKind::MemberAccessExpr
            | NodeKind::GenericSpecializationExpr
    ) {
        return None;
    }
    let mut path = String::new();
    let mut depth = 0usize;
    for &token in code_slice(file, node) {
        match file.code_text(token) {
            "<" => depth += 1,
            ">" => depth = depth.saturating_sub(1),
            _ if depth != 0 => {}
            "." => path.push('.'),
            text if matches!(file.code_token(token).kind, TokenKind::Ident | TokenKind::RawIdent)
                || matches!(text, "Self" | "self") =>
            {
                path.push_str(bare(text));
            }
            _ => return None,
        }
    }
    (!path.is_empty() && depth == 0).then_some(path)
}

fn qualified_enclosing(file: &SourceFile, enclosing: usize) -> Option<String> {
    let syntax = &file.syntax;
    let mut parts = Vec::new();
    for ancestor in declarations_out_from(file, enclosing) {
        match syntax.kind(ancestor) {
            NodeKind::Decl(PortKind::Extension) => {
                parts.push(extended_path(file, ancestor)?);
                break;
            }
            kind if member_context(kind) => parts.push(type_name(file, ancestor)?.to_string()),
            _ => return None,
        }
    }
    parts.reverse();
    Some(parts.join("."))
}

type Facts<'a> = HashMap<String, TypeFacts<'a>>;

fn kept_by_enclosing<'a>(
    file: &'a SourceFile,
    types: &Facts<'a>,
    actors: &[&str],
    candidate: &Candidate,
    member: &str,
    custom: &mut Vec<&'a str>,
) -> bool {
    let mut keeps = |attribute: &'a str| {
        if custom_attribute(attribute, actors) {
            custom.push(attribute);
            false
        } else {
            implicit_use(attribute, member, actors)
        }
    };
    if declarations_out_from(file, candidate.enclosing).any(|ancestor| attribute_names(file, ancestor).any(&mut keeps))
    {
        return true;
    }
    let facts = qualified_enclosing(file, candidate.enclosing).and_then(|name| types.get(&name));
    if facts.is_some_and(|facts| facts.attributes.iter().copied().any(&mut keeps)) {
        return true;
    }
    candidate.stored && facts.is_some_and(|facts| facts.synthesizes)
}

fn may_witness(file: &SourceFile, types: &Facts, candidate: &Candidate) -> bool {
    let syntax = &file.syntax;
    let facts = qualified_enclosing(file, candidate.enclosing).and_then(|name| types.get(&name));
    let narrow = facts.is_some_and(|facts| facts.narrow)
        || declarations_out_from(file, candidate.enclosing)
            .any(|ancestor| is_type(syntax.kind(ancestor)) && is_narrow(file, ancestor));
    candidate.fileprivate && narrow && facts.is_some_and(|facts| facts.conforms)
}

fn type_facts(file: &SourceFile) -> Facts<'_> {
    let syntax = &file.syntax;
    let mut types = Facts::new();
    for declaration in syntax.of_kinds(&[
        NodeKind::Decl(PortKind::Struct),
        NodeKind::Decl(PortKind::Class),
        NodeKind::Decl(PortKind::Enum),
        NodeKind::Decl(PortKind::Actor),
        NodeKind::Decl(PortKind::Protocol),
        NodeKind::Decl(PortKind::Extension),
    ]) {
        let Some(name) = qualified_enclosing(file, declaration) else { continue };
        let facts = types.entry(name).or_default();
        facts.declarations.push(declaration);
        if is_type(syntax.kind(declaration)) {
            if is_narrow(file, declaration) {
                facts.narrow = true;
            }
            facts.attributes.extend(attribute_names(file, declaration));
        }
        let Some(clause) = part(file, declaration, NodeKind::InheritanceClause) else { continue };
        for inherited in syntax.children(clause) {
            facts.inherited.push(inherited);
            facts.conforms = true;
            if last_code_token(file, inherited)
                .is_some_and(|token| SYNTHESIZED_CONFORMANCES.contains(&file.token_text(token)))
            {
                facts.synthesizes = true;
            }
        }
    }
    types
}

const STANDARD_RECEIVERS: &[&str] = &["Bool", "Int", "Double", "String", "Array", "Dictionary"];

struct MemberTypes<'a> {
    file: &'a SourceFile,
    owners: HashMap<usize, &'a str>,
    constrained_self: HashMap<usize, &'a str>,
    paths: HashMap<&'a str, Option<&'a str>>,
    scopes: HashMap<&'a str, usize>,
    aliases: HashSet<&'a str>,
    parents: HashMap<&'a str, Option<Vec<&'a str>>>,
    uncertain_owners: HashSet<&'a str>,
    bindings: OnceCell<ReceiverIndex<'a>>,
    has_self_binding: OnceCell<bool>,
    literals: Types<'a>,
}

impl<'a> MemberTypes<'a> {
    fn new(file: &'a SourceFile, facts: &'a Facts<'a>) -> Self {
        let syntax = &file.syntax;
        let mut owners = HashMap::new();
        let mut paths = HashMap::new();
        let mut scopes = HashMap::new();
        let mut aliases: HashSet<_> = file
            .decls
            .iter()
            .filter(|decl| {
                matches!(decl.kind, DeclKind::Typealias | DeclKind::AssociatedType)
                    || decl.kind.is_type()
                        && std::iter::successors(Some(*decl), |decl| decl.parent.map(|parent| &file.decls[parent]))
                            .any(|decl| decl.context == crate::syntax::Context::CodeBody)
            })
            .filter_map(|decl| decl.name.as_deref().map(bare))
            .collect();
        aliases.extend(syntax.of_kind(NodeKind::GenericParameter).filter_map(|node| {
            code_slice(file, node)
                .iter()
                .map(|&token| bare(file.code_text(token)))
                .find(|&name| name != "each" && name != "let")
        }));
        for (path, facts) in facts {
            let path = path.as_str();
            for &declaration in &facts.declarations {
                if syntax.kind(declaration) != NodeKind::Decl(PortKind::Extension)
                    || !path.split('.').any(|part| aliases.contains(part))
                {
                    owners.insert(declaration, path);
                }
            }
            if let Some(&declaration) = facts.declarations.first() {
                scopes.insert(path, declaration);
            }
            for suffix in std::iter::successors(Some(path), |path| path.split_once('.').map(|(_, suffix)| suffix)) {
                paths.entry(suffix).and_modify(|entry| *entry = None).or_insert(Some(path));
            }
        }
        let mut types = Self {
            file,
            owners,
            constrained_self: HashMap::new(),
            paths,
            scopes,
            aliases,
            parents: HashMap::new(),
            uncertain_owners: HashSet::new(),
            bindings: OnceCell::new(),
            has_self_binding: OnceCell::new(),
            literals: file.types(),
        };
        for extension in syntax.of_kind(NodeKind::Decl(PortKind::Extension)) {
            if let Some(owner) = constrained_self_type(file, extension).and_then(|path| types.named(&path)) {
                types.constrained_self.insert(extension, owner);
            }
        }
        for (path, facts) in facts {
            let external =
                facts.declarations.iter().all(|&node| syntax.kind(node) == NodeKind::Decl(PortKind::Extension));
            if external && !STANDARD_RECEIVERS.contains(&path.as_str())
                || facts
                    .declarations
                    .iter()
                    .any(|&node| syntax.kind(node) == NodeKind::Decl(PortKind::Protocol) && !is_narrow(file, node))
            {
                // An external extension target can be an alias, and another file
                // can add a conformance to a protocol declared with wider access.
                types.uncertain_owners.insert(path);
            }
            let parents = if external && !STANDARD_RECEIVERS.contains(&path.as_str()) {
                None
            } else {
                facts
                    .inherited
                    .iter()
                    .filter(|&&node| {
                        part(file, node, NodeKind::SuppressedType).is_none()
                            && !code_slice(file, node).iter().map(|&token| file.code_text(token)).eq(["class"])
                    })
                    .map(|&node| {
                        let ty = syntax.children(node).first()?;
                        nominal_path(file, ty).and_then(|path| types.named(&path))
                    })
                    .collect()
            };
            types.parents.insert(path, parents);
        }
        types
    }

    fn enclosing(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        self.file.syntax.ancestors(node).filter(|&node| member_context(self.file.syntax.kind(node)))
    }

    fn owner(&self, declaration: usize) -> Option<&'a str> {
        self.owners.get(&declaration).copied()
    }

    fn candidate_owner(&self, declaration: usize) -> Option<&'a str> {
        self.owner(declaration).filter(|owner| !self.uncertain_owners.contains(owner))
    }

    fn named(&self, path: &str) -> Option<&'a str> {
        (!path.split('.').any(|part| self.aliases.contains(part))).then_some(())?;
        self.paths.get(path).copied().flatten()
    }

    fn key_path_root(&self, node: usize) -> Option<(usize, &'a str)> {
        let syntax = &self.file.syntax;
        let [access] = syntax.children(node).exact()?;
        if syntax.kind(access) != NodeKind::MemberAccessExpr {
            return None;
        }
        let (base, _) = access_parts(self.file, access)?;
        let base = base?;
        if syntax.kind(base) != NodeKind::DeclReferenceExpr {
            return None;
        }
        // Swift parses a root type and its components as a single access chain.
        // A lone component on an explicit nominal root is unambiguous.
        self.named(&nominal_path(self.file, base)?).map(|owner| (access, owner))
    }

    fn has_self_binding(&self) -> bool {
        *self.has_self_binding.get_or_init(|| {
            let code = &self.file.code;
            for (at, &token) in code.iter().enumerate() {
                let text = self.file.code_text(token);
                if text == "`self`" {
                    return true;
                }
                if text == "self" && at > 0 {
                    let prev = self.file.code_text(code[at - 1]);
                    if matches!(prev, "let" | "var" | "weak" | "unowned" | "[" | "," | "case" | "for") {
                        return true;
                    }
                    // `[unowned(safe) self = ...]` / `[unowned(unsafe) self = ...]`
                    if prev == ")" && at >= 4 && self.file.code_text(code[at - 4]) == "unowned" {
                        return true;
                    }
                    // `let (self, x)`, `let (a, (self, b))`, `if case let .some(self) = ...`
                    if prev == "(" {
                        let mut back = at - 1;
                        while back > 0 && self.file.code_text(code[back]) == "(" {
                            back -= 1;
                        }
                        let before = self.file.code_text(code[back]);
                        if matches!(before, "let" | "var" | "case")
                            || (back > 0 && self.file.code_text(code[back - 1]) == ".")
                        {
                            return true;
                        }
                    }
                }
            }
            false
        })
    }

    fn receiver(&self, node: usize, depth: usize, defaults: &mut Vec<&'static str>) -> Option<&'a str> {
        let depth = depth.checked_sub(1)?;
        let file = self.file;
        let syntax = &file.syntax;
        match syntax.kind(node) {
            NodeKind::SuperExpr => self.enclosing(node).next().and_then(|declaration| self.owner(declaration)),
            NodeKind::DeclReferenceExpr => {
                let [token, ..] = code_slice(file, node)[..] else { return None };
                let text = file.code_text(token);
                if text.as_bytes().first() == Some(&b'$') {
                    return None;
                }
                if text == "Self" || (text == "self" && !self.has_self_binding()) {
                    return self.owner(self.enclosing(node).next()?);
                }
                match self.binding(node, bare(text)) {
                    Some(binding) => self.binding_type(binding?, depth, defaults),
                    None if text == "self" => self.owner(self.enclosing(node).next()?),
                    None => self.named(&nominal_path(file, node)?),
                }
            }
            NodeKind::MemberAccessExpr => {
                let (base, member) = access_parts(file, node)?;
                if member.as_bytes().first() == Some(&b'$') {
                    return None;
                }
                let base = self.receiver(base?, depth, defaults)?;
                if member == "self" {
                    return Some(base);
                }
                if self.has_parents(base) {
                    return None;
                }
                let scope = self.scopes.get(base).copied()?;
                match self.bindings().get(Some(scope), bare(member)) {
                    Some(binding) => self.binding_type(binding?.source?, depth, defaults),
                    None => self.type_expression(node),
                }
            }
            NodeKind::FunctionCallExpr => self.type_expression(syntax.children(node).first()?),
            NodeKind::GenericSpecializationExpr => self.type_expression(node),
            NodeKind::TupleExpr => {
                let [element] = syntax.children(node).exact()?;
                let [inner] = syntax.children(element).exact()?;
                (syntax.nodes[element].start == syntax.nodes[inner].start).then_some(())?;
                self.receiver(inner, depth, defaults)
            }
            NodeKind::CollectionExpr
            | NodeKind::BooleanLiteralExpr
            | NodeKind::IntegerLiteralExpr
            | NodeKind::FloatLiteralExpr
            | NodeKind::StringLiteralExpr => {
                let name = if syntax.kind(node) == NodeKind::CollectionExpr {
                    self.literals.nominal(node)?
                } else {
                    let ty = self.literals.node_type(node)?;
                    self.literals.annotated(ty.name())?;
                    defaults.push(ty.literal_type_name());
                    ty.name()
                };
                match self.paths.get(name) {
                    Some(_) => self.named(name),
                    None if !self.aliases.contains(name) => Some(name),
                    None => None,
                }
            }
            _ => None,
        }
    }

    fn type_expression(&self, node: usize) -> Option<&'a str> {
        let path = nominal_path(self.file, node)?;
        let root = path.split('.').next()?;
        if self.file.code_text(*code_slice(self.file, node).first()?).as_bytes().first() == Some(&b'$')
            || self.binding(node, root).is_some()
        {
            return None;
        }
        // A dotted type expression must traverse nested types. A property or an
        // inherited member on any qualifier can make the same spelling a value.
        for (dot, _) in path.match_indices('.') {
            let qualifier = self.named(&path[..dot])?;
            let member = path[dot + 1..].split('.').next()?;
            let scope = self.scopes.get(qualifier).copied();
            if self.bindings().get(scope, member).is_some() || self.has_parents(qualifier) {
                return None;
            }
        }
        self.named(&path)
    }

    fn has_parents(&self, owner: &str) -> bool {
        self.parents.get(owner).is_some_and(|parents| parents.as_ref().is_none_or(|parents| !parents.is_empty()))
    }

    fn binding_type(&self, source: ReceiverSource, depth: usize, defaults: &mut Vec<&'static str>) -> Option<&'a str> {
        match source {
            ReceiverSource::Written(node) => nominal_path(self.file, node).and_then(|path| {
                if path == "Self" { self.owner(self.enclosing(node).next()?) } else { self.named(&path) }
            }),
            ReceiverSource::Value(node) => self.receiver(node, depth, defaults),
        }
    }

    fn bindings(&self) -> &ReceiverIndex<'a> {
        self.bindings.get_or_init(|| ReceiverIndex::new(self))
    }

    fn binding(&self, node: usize, name: &str) -> Option<Option<ReceiverSource>> {
        let syntax = &self.file.syntax;
        for ancestor in syntax.ancestors(node).map(Some).chain(std::iter::once(None)) {
            let mut scope = ancestor;
            let mut inherits = false;
            if let Some(ancestor) = ancestor {
                let kind = syntax.kind(ancestor);
                if member_context(kind) {
                    let Some(owner) = self.owner(ancestor) else { return Some(None) };
                    scope = self.scopes.get(owner).copied();
                    inherits = self.has_parents(owner);
                } else if matches!(kind, NodeKind::Accessor | NodeKind::CatchClause) {
                    return Some(None);
                }
            }
            if inherits && name != "self" {
                return Some(None);
            }
            if let Some(binding) = self.bindings().get(scope, name) {
                return Some(binding.and_then(|binding| {
                    (syntax.nodes[node].start >= binding.visible_from).then_some(binding.source).flatten()
                }));
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
enum ReceiverSource {
    Written(usize),
    Value(usize),
}

#[derive(Clone, Copy)]
struct ReceiverBinding {
    source: Option<ReceiverSource>,
    visible_from: u32,
}

struct ReceiverIndex<'a> {
    // Index by scope so repeated names do not need a file-wide search. An
    // unresolved binding still shadows bindings in enclosing scopes.
    scopes: HashMap<Option<usize>, HashMap<&'a str, Option<ReceiverBinding>>>,
}

impl<'a> ReceiverIndex<'a> {
    fn insert(&mut self, scope: Option<usize>, name: &'a str, binding: Option<ReceiverBinding>) {
        self.scopes.entry(scope).or_default().entry(name).and_modify(|entry| *entry = None).or_insert(binding);
    }

    fn new(types: &MemberTypes<'a>) -> Self {
        let file = types.file;
        let syntax = &file.syntax;
        let mut index = Self { scopes: HashMap::new() };
        let scope_of = |node| {
            syntax.ancestors(node).find(|&node| {
                member_context(syntax.kind(node))
                    || matches!(syntax.kind(node), NodeKind::CodeBlock | NodeKind::ClosureExpr)
            })
        };
        for declaration in syntax.of_kinds(&[
            NodeKind::Decl(PortKind::Var),
            NodeKind::Decl(PortKind::Let),
            NodeKind::Decl(PortKind::Func),
        ]) {
            let scope = scope_of(declaration);
            let conditional = syntax
                .ancestors(declaration)
                .take_while(|&node| Some(node) != scope)
                .any(|node| syntax.kind(node) == NodeKind::IfConfigClause);
            let member = scope.is_some_and(|node| member_context(syntax.kind(node)));
            let scope = if member {
                let Some(owner) = scope.and_then(|node| types.owner(node)) else { continue };
                types.scopes.get(owner).copied()
            } else {
                scope
            };
            if syntax.kind(declaration) == NodeKind::Decl(PortKind::Func) {
                if let Some(token) = function_name(file, declaration) {
                    index.insert(scope, bare(file.token_text(token)), None);
                }
                continue;
            }
            for binding in
                syntax.children(declaration).into_iter().filter(|&node| syntax.kind(node) == NodeKind::PatternBinding)
            {
                let visible_from = if member { 0 } else { syntax.nodes[binding].end };
                let source = part(file, binding, NodeKind::TypeAnnotation)
                    .and_then(|annotation| syntax.children(annotation).first())
                    .map(ReceiverSource::Written)
                    .or_else(|| {
                        part(file, binding, NodeKind::InitializerClause)
                            .and_then(|initializer| syntax.children(initializer).first())
                            .map(ReceiverSource::Value)
                    });
                if let Some(pattern) = part(file, binding, NodeKind::IdentifierPattern)
                    && let [token] = code_slice(file, pattern)[..]
                {
                    index.insert(
                        scope,
                        bare(file.code_text(token)),
                        (!conditional).then_some(ReceiverBinding { source, visible_from }),
                    );
                } else if let Some(pattern) = part(file, binding, NodeKind::TuplePattern) {
                    for pattern in syntax.of_kind_within(NodeKind::IdentifierPattern, pattern) {
                        if let [token] = code_slice(file, pattern)[..] {
                            index.insert(scope, bare(file.code_text(token)), None);
                        }
                    }
                }
            }
        }
        for element in syntax.of_kind(NodeKind::EnumCaseElement) {
            if let Some(owner) = types.enclosing(element).next().and_then(|node| types.owner(node))
                && let Some(&token) = code_slice(file, element).first()
            {
                index.insert(types.scopes.get(owner).copied(), bare(file.code_text(token)), None);
            }
        }
        for parameter in syntax.of_kind(NodeKind::Parameter) {
            let Some(scope) = syntax.ancestors(parameter).find(|&node| matches!(syntax.kind(node), NodeKind::Decl(_)))
            else {
                continue;
            };
            let ty = syntax
                .children(parameter)
                .into_iter()
                .find(|&node| !matches!(syntax.kind(node), NodeKind::Attribute | NodeKind::InitializerClause));
            let tokens = code_slice(file, parameter);
            let Some(ty) = ty else { continue };
            let start =
                tokens.partition_point(|&token| file.code_token(token).start() < syntax.nodes[ty].start as usize);
            let [.., name, colon] = tokens[..start] else { continue };
            if file.code_text(colon) != ":" {
                continue;
            }
            let end = tokens.partition_point(|&token| file.code_token(token).start() < syntax.nodes[ty].end as usize);
            let source = (!tokens.get(end).is_some_and(|&token| file.code_text(token) == "..."))
                .then_some(ReceiverSource::Written(ty));
            index.insert(
                Some(scope),
                bare(file.code_text(name)),
                Some(ReceiverBinding { source, visible_from: syntax.nodes[parameter].end }),
            );
        }
        for clause in
            syntax.of_kind(NodeKind::ClosureCaptureClause).chain(syntax.of_kind(NodeKind::ClosureParameterClause))
        {
            let scope = syntax.ancestors(clause).find(|&node| syntax.kind(node) == NodeKind::ClosureExpr);
            for &token in code_slice(file, clause) {
                if matches!(file.code_token(token).kind, TokenKind::Ident | TokenKind::RawIdent) {
                    index.insert(scope, bare(file.code_text(token)), None);
                }
            }
        }
        super::bindings::binding_patterns(file, |holder, pattern| {
            for reference in super::bindings::bound_references(file, pattern) {
                index.insert(scope_of(holder), bare(node_text(file, reference)), None);
            }
        });
        index
    }

    fn get(&self, scope: Option<usize>, name: &str) -> Option<Option<ReceiverBinding>> {
        self.scopes.get(&scope)?.get(name).copied()
    }
}

pub(super) struct UnusedPrivateMember;

impl Norm for UnusedPrivateMember {
    norm_meta! {
        id: "unused-private-member",
        group: Lint,
        description: "Remove a `private` or `fileprivate` stored property or method that nothing in the file refers to by name, through `self.name`, a key path, `#selector` or an argument label such as the memberwise initializer's",
        known_problems: &[
            "A stored property that only keeps an object alive, such as an observation token assigned once, is reported: nothing reads it, which is what dead code looks like, and the code does not say what its lifetime holds. Say it with a suppression comment.",
            "A stored property read only by reflection, such as through `Mirror` or key-value coding, is reported: such a read names the property by a string or not at all, so no reference in the file shows it. Suppress the finding with a comment.",
            "A custom attribute declared in a binary framework or a package not fetched, on the member, around it or on the type an extension extends, keeps the member, so a dead member under it goes unreported: a property wrapper reads its storage, a macro may, and a global actor does not, and the attribute's declaration is not read. Those of the run and of the SDK's Swift interfaces are read. Fetch the package, or remove the member by hand where the attribute does not read it.",
            "A `fileprivate` member of a `private` or `fileprivate` type is kept when the type, a class it inherits from or a protocol it refines is declared nowhere the run reads, such as a class of a binary framework or of a package not fetched: that declaration may have a requirement of the member's name. Fetch the package so that its sources are read.",
            "A name used anywhere in the file keeps every private member of that name when the reference cannot be assigned to a type. This can happen with an unresolved receiver, inheritance clause or key path, an implicit member reference, a selector, or an argument label.",
        ],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let mut candidates = Vec::new();
        let actors = global_actors(file);
        for modifier in syntax.of_kind(NodeKind::Modifier) {
            if !matches!(node_text(file, modifier), "private" | "fileprivate") {
                continue;
            }
            if let Some(declaration) = syntax.parent(modifier)
                && matches!(syntax.kind(declaration), NodeKind::Decl(PortKind::Func | PortKind::Var | PortKind::Let))
            {
                private_member_names(file, declaration, &actors, &mut candidates);
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        let types = type_facts(file);
        let members = MemberTypes::new(file, &types);
        let mut pending = Unreferenced::new(file, &candidates, &members);
        mark_references(file, &members, &mut pending);
        if pending.owners.is_empty() {
            return Ok(());
        }
        for candidate in &candidates {
            let text = bare(file.token_text(candidate.name));
            if !pending
                .owners
                .get(text)
                .is_some_and(|owners| owners.contains(&members.candidate_owner(candidate.enclosing)))
            {
                continue;
            }
            let mut custom = candidate.custom.clone();
            if kept_by_enclosing(file, &types, &actors, candidate, text, &mut custom) {
                continue;
            }
            let token = &file.tokens[candidate.name];
            reporter.report(
                token.start(),
                token.end(),
                format!("Remove `{text}` or use it; it is private and nothing in this file refers to it."),
            );
            for attribute in custom {
                reporter.unless(Query::Not(Box::new(Query::GlobalActor(attribute.to_string()))));
            }
            if let Some(defaults) = pending.literal_defaults.get(text) {
                for &alias in defaults {
                    reporter.unless(Query::Global(alias.to_string()));
                }
            }
            let kind = syntax.kind(candidate.enclosing);
            if kind == NodeKind::Decl(PortKind::Extension)
                && let Some(path) = qualified_enclosing(file, candidate.enclosing)
            {
                reporter.unless(Query::TypeKeepsMember(path, text.to_string()));
            }
            if matches!(scope_of(file, candidate.enclosing), Scope::File)
                && may_witness(file, &types, candidate)
                && let Some(name) = enclosing_name(file, candidate.enclosing)
            {
                reporter.unless(Query::WitnessesRequirement(name.to_string(), text.to_string()));
            }
            if !matches!(scope_of(file, candidate.enclosing), Scope::File)
                && may_witness(file, &types, candidate)
                && let Some(path) = qualified_enclosing(file, candidate.enclosing)
            {
                reporter.unless(Query::WitnessesRequirementOf(path, text.to_string()));
            }
            if candidate.stored
                && matches!(scope_of(file, candidate.enclosing), Scope::File)
                && let Some(name) = enclosing_name(file, candidate.enclosing)
            {
                let conforms = |protocol: &str| match kind {
                    NodeKind::Decl(PortKind::Class) => Query::ConformsOwn(name.to_string(), protocol.to_string()),
                    _ => Query::Conforms(name.to_string(), protocol.to_string()),
                };
                let synthesizing: &[&str] = match kind {
                    NodeKind::Decl(PortKind::Struct | PortKind::Enum) => SYNTHESIZED_CONFORMANCES,
                    NodeKind::Decl(PortKind::Class) => &["Codable", "Encodable", "Decodable"],
                    _ => &[],
                };
                if let Some(synthesized) = synthesizing
                    .iter()
                    .map(|protocol| conforms(protocol))
                    .reduce(|first, second| Query::Either(Box::new(first), Box::new(second)))
                {
                    reporter.unless(synthesized);
                }
            }
            if candidate.stored
                && !matches!(scope_of(file, candidate.enclosing), Scope::File)
                && matches!(kind, NodeKind::Decl(PortKind::Struct | PortKind::Enum))
                && let Some(path) = qualified_enclosing(file, candidate.enclosing)
                && let Some(synthesized) = SYNTHESIZED_CONFORMANCES
                    .iter()
                    .map(|protocol| Query::ConformsQualified(path.clone(), (*protocol).to_string()))
                    .reduce(|first, second| Query::Either(Box::new(first), Box::new(second)))
            {
                reporter.unless(synthesized);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct S {\n  private let a = 1\n  func f() -> Int { a }\n}",
                "struct S {\n  private let a = 1\n  func f() -> Int { self.a }\n}",
                "struct S {\n  private var a = 1\n  let path = \\S.a\n}",
                "class C {\n  private func tap() {}\n  func bind() { button.addTarget(self, action: #selector(tap)) }\n}",
                "class C {\n  @objc private func tap() {}\n}",
                "class C {\n  @IBOutlet private var label: UILabel!\n}",
                "struct V {\n  @State private var count = 0\n}",
                "class C {\n  private var a = 1\n  func f() -> String { \"\\(a)\" }\n}",
                "class C {\n  private let a = 1\n  lazy var f = { [a] in a }\n}",
                "class C {\n  private var a: Int { 1 }\n}",
                "private struct S: Hashable {\n  fileprivate let id: Int\n}",
                "private struct S {}\nextension S: Hashable {\n  fileprivate func hash(into hasher: inout Hasher) {}\n}",
                "fileprivate protocol P {\n  func run()\n}\nstruct S: P {\n  fileprivate func run() {}\n}",
                "class C {\n  private override func f() {}\n}",
                "struct S {\n  private static let key = \"k\"\n  @AppStorage(Self.key) var value = 0\n}",
                "struct S {\n  private func callAsFunction() {}\n}",
                "func f() {\n  var a = 0\n}",
                "struct S {\n  private let a = 1\n  func f() -> Int { other.a }\n}",
                "struct E: Error {\n  private var base: Int\n  static let one = E(base: 1)\n}",
                "struct S: Codable {\n  private let a: Int\n}",
                "class C {\n  private var a = 0\n}\nextension C: Codable {}",
                "@Model\nfinal class C {}\nextension C {\n  private func helper() {}\n}",
                "struct S {\n  private let a: Int\n}\nextension S: Equatable {}",
                "@Model final class C {\n  private var a = 0\n}",
                "@resultBuilder enum Builder {\n  private static func buildBlock(_ parts: Int...) -> Int { 0 }\n}",
                "struct Tests {\n  @Test private func loads() {}\n}",
                "private struct S: Identifiable {\n  fileprivate let id: Int\n}",
                "private protocol P {\n  func run()\n}\nprivate struct S: P {\n  fileprivate func run() {}\n}",
                "private protocol Q {\n  var name: String { get }\n}\nprivate protocol P: Q {}\nprivate struct S: P {\n  fileprivate var name: String { \"s\" }\n}",
                "enum Outer {\n  struct Inner {\n    private let a: Int\n  }\n}\nextension Outer.Inner: Equatable {}",
                "final class C {\n  @Worker private var count = 0\n}",
                "protocol Keyed: Hashable {}\nenum Outer {\n  struct Inner: Keyed {\n    private let a: Int\n    let id: Int\n  }\n}",
            ]),
            invalid: strings(&[
                "struct S {\n  private let a = 1\n}",
                "enum Outer {\n  struct Inner {\n    private let a: Int\n  }\n}\nextension Outer.Inner: Equatable {}\nenum Other {\n  struct Inner {\n    private let b: Int\n  }\n}",
                "@globalActor actor Worker {\n  static let shared = Worker()\n}\nfinal class C {\n  @Worker private var count = 0\n}",
                "@globalActor actor Worker {\n  static let shared = Worker()\n}\n@Worker final class C {\n  private var count = 0\n}",
                "class C {\n  private func load() {}\n  func run() {}\n}",
                "class C {\n  fileprivate var cache: [Int] = []\n}",
                "extension C {\n  private static func make() -> C { C() }\n}",
                "struct S {\n  private let a = 1, b = 2\n  func f() -> Int { b }\n}",
                "class C {\n  private var a = 0 {\n    didSet { print(\"changed\") }\n  }\n}",
                "struct S {\n  struct Inner {\n    private func helper() {}\n  }\n}",
                "class C {\n  @MainActor private func unused() {}\n}",
                "class C {\n  @discardableResult private func unused() -> Int { 0 }\n}",
                "private struct S {\n  fileprivate let id: Int\n}",
                "private struct S: Identifiable {\n  private let a: Int\n  let id: Int\n}",
                "@MainActor final class C {\n  private var a = 0\n}",
                "class C: Equatable {\n  private func unused() {}\n}",
                "@objcMembers class C: NSObject {\n  private func tap() {}\n}",
                "struct S: Codable {\n  let a: Int\n  private static let unused = 1\n}",
                "struct S {\n  private let a: Int\n}\nstruct T: Hashable {\n  let a: Int\n}",
                "private protocol P {\n  func run()\n}\nprivate struct S: P {\n  fileprivate func run() {}\n  fileprivate func helper() {}\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn designated_initializers<'a>(file: &'a SourceFile, owner: &'a Decl) -> impl Iterator<Item = &'a Decl> + 'a {
    owner
        .children
        .iter()
        .map(|&child| &file.decls[child])
        .filter(|child| child.kind == DeclKind::Init && !child.has_modifier("convenience"))
}

fn inherited_alike(file: &SourceFile, initializer: usize) -> Option<Option<Query>> {
    let start = file.syntax.nodes[initializer].start as usize;
    let index = file.decls.iter().position(|decl| decl.kind == DeclKind::Init && file.decl_start(decl) == start)?;
    let class = file.decls[index].parent.map(|parent| &file.decls[parent])?;
    if class.kind != DeclKind::Class || class.parent.is_some() || designated_initializers(file, class).count() != 1 {
        return None;
    }
    let path = class.inherits.as_deref().and_then(|clause| crate::module::inherited_paths(clause).next())?;
    let superclass = path.rsplit('.').next()?.trim_matches('`');
    let mut named = file.decls.iter().filter(|decl| decl.name.as_deref() == Some(superclass));
    let base = match (named.next(), named.next()) {
        (Some(base), None) => base,
        (None, _) => {
            // Inheriting a public SDK initializer can expose it where an internal override was inaccessible.
            let allow_sdk =
                !class.modifiers.iter().any(|modifier| matches!(modifier.as_str(), "open" | "public" | "package"));
            let query = Query::OneDesignatedInitializer { class: path.to_string(), allow_sdk };
            return Some(Some(Query::Not(Box::new(query))));
        }
        _ => return None,
    };
    if base.kind != DeclKind::Class || base.parent.is_some() {
        return None;
    }
    let mut designated = designated_initializers(file, base);
    let alike = match (designated.next(), designated.next()) {
        (Some(only), None) => only.modifiers.is_empty() && only.attributes.is_empty(),
        (None, _) => base.inherits.is_none(),
        _ => false,
    };
    alike.then_some(None)
}

pub(super) struct UnneededOverride;

impl Norm for UnneededOverride {
    norm_meta! {
        id: "unneeded-override",
        group: Lint,
        description: "Remove an `override` method whose body only calls the `super` method of the same name with its own parameters, in order, and returns what that returns; an `override init` of that shape goes too when the class would inherit the same initializer without it: it is the class's only designated initializer and the superclass's only one, so removing it widens nothing",
        known_problems: &[
            "An `override init` goes unreported when the superclass's designated initializers are unknown. The rule reads project declarations, SDK Swift interfaces, and `NS_DESIGNATED_INITIALIZER` annotations in SDK Objective-C headers. Binary-only frameworks and unannotated Objective-C classes leave the override in place.",
            "For a superclass declared in the project, the rule requires one unmodified, unattributed designated initializer, or a root class with an implicit initializer. For an SDK superclass, the rule keeps an override if inheritance may widen access to the initializer or introduce a default argument written in the Swift interface.",
        ],
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for function in syntax.of_kinds(&[NodeKind::Decl(PortKind::Func), NodeKind::Decl(PortKind::Init)]) {
            let initializer = syntax.kind(function) == NodeKind::Decl(PortKind::Init);
            let mut overrides = false;
            if has_attribute(file, function)
                || !modifiers(file, function).all(|modifier| match modifier {
                    "override" => {
                        overrides = true;
                        true
                    }
                    modifier => !initializer && matches!(modifier, "class" | "internal" | "fileprivate" | "private"),
                })
                || !overrides
            {
                continue;
            }
            let (Some(signature), Some(body)) =
                (part(file, function, NodeKind::FunctionSignature), part(file, function, NodeKind::CodeBlock))
            else {
                continue;
            };
            let [statement] = statements(file, body)[..] else { continue };
            let Some(call) = called_expression(file, statement) else { continue };
            let Some(name) = super_forward(file, function, signature, call) else { continue };
            let unless = if initializer {
                let Some(unless) = inherited_alike(file, function) else { continue };
                unless
            } else {
                None
            };
            let (start, end) = (syntax.nodes[function].start as usize, syntax.nodes[function].end as usize);
            let token = &file.tokens[name];
            reporter.report_with_fix(
                token.start(),
                token.end(),
                format!(
                    "Remove this override; it only calls `super.{}` with its own parameters.",
                    token.text(&file.text)
                ),
                declaration_removal(file, start, end),
            );
            if let Some(unless) = unless {
                reporter.unless(unless);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "class A: B {\n  override func viewDidLoad() {\n    super.viewDidLoad()\n    load()\n  }\n}",
                "class A: B {\n  override func f(_ x: Int) {\n    super.f(x + 1)\n  }\n}",
                "class A: B {\n  override func f(x: Int = 1) {\n    super.f(x: x)\n  }\n}",
                "class A: B {\n  @IBAction override func tap(_ sender: Any) {\n    super.tap(sender)\n  }\n}",
                "class A: B {\n  @MainActor override func f() {\n    super.f()\n  }\n}",
                "class A: B {\n  public override func f() {\n    super.f()\n  }\n}",
                "class A: B {\n  final override func f() {\n    super.f()\n  }\n}",
                "class A: B {\n  override func f() {\n    super.g()\n  }\n}",
                "class A: B {\n  override func f() {\n    try? super.f()\n  }\n}",
                "class A: B {\n  override func f(_ x: Int, _ y: Int) {\n    super.f(y, x)\n  }\n}",
                "class A: B {\n  override func f(_ body: () -> Void) {\n    super.f { body() }\n  }\n}",
                "class A: B {\n  override func f(x: Int) {\n    super.f(y: x)\n  }\n}",
                "class A: B {\n  override func f() {}\n}",
                "class A: B {\n  override func f() -> Int {\n    other.f()\n  }\n}",
                "class A: B {\n  override func f<T>(_ value: T) {\n    super.f(value as Any)\n  }\n}",
                "class A: B {\n  override func f(_ value: Int) {\n    super.f(&value)\n  }\n}",
                "class A: B {\n  override func f(_ value: inout Int) {\n    super.f(value)\n  }\n}",
                "final class View: UIView {\n  override init(frame: CGRect) {\n    super.init(frame: frame)\n  }\n}",
                "class Wide {\n  init(value: Int) {}\n  init(name: String) {}\n}\nfinal class Narrow: Wide {\n  override init(value: Int) {\n    super.init(value: value)\n  }\n}",
                "class Base {\n  init(value: Int) {}\n}\nfinal class Sub: Base {\n  private override init(value: Int) {\n    super.init(value: value)\n  }\n}",
                "public class Base {\n  public init(value: Int) {}\n}\npublic final class Sub: Base {\n  override init(value: Int) {\n    super.init(value: value)\n  }\n}",
                "class Base {\n  init() {}\n}\nfinal class Sub: Base {\n  override init() {\n    super.init()\n  }\n  init(value: Int) {\n    super.init()\n  }\n}",
                "class Empty: NSObject {}\nfinal class Sub: Empty {\n  override init() {\n    super.init()\n  }\n}",
            ]),
            invalid: strings(&[
                "class A: B {\n  override func viewDidLoad() {\n    super.viewDidLoad()\n  }\n}",
                "class A: B {\n  override func f(_ x: Int, y z: Int) -> Int {\n    return super.f(x, y: z)\n  }\n}",
                "class A: B {\n  override func load(from url: URL) async throws -> Data {\n    try await super.load(from: url)\n  }\n}",
                "class A: B {\n  override class func make() -> B {\n    super.make()\n  }\n}",
                "class A: B {\n  private override func f<T>(_ value: T) {\n    super.f(value)\n  }\n}",
                "class A: B {\n  override func f(_ value: inout Int) {\n    super.f(&value)\n  }\n}",
                "class A: B {\n  override func f(into stream: inout Stream, _ n: Int) {\n    super.f(into: &stream, n)\n  }\n}",
                "class Base {\n  init(value: Int) {}\n  convenience init() {\n    self.init(value: 0)\n  }\n}\nfinal class Sub: Base {\n  override init(value: Int) {\n    super.init(value: value)\n  }\n}",
                "class Empty {}\nfinal class Sub: Empty {\n  override init() {\n    super.init()\n  }\n}",
            ]),
            fixed: vec![
                (
                    "class A: B {\n  override func viewDidLoad() {\n    super.viewDidLoad()\n  }\n\n  func load() {}\n}\n"
                        .to_string(),
                    "class A: B {\n  func load() {}\n}\n".to_string(),
                ),
                (
                    "class A: B {\n\n  // MARK: - Lifecycle\n\n  override func viewDidLoad() {\n    super.viewDidLoad()\n  }\n\n  // MARK: - Methods\n\n  func load() {}\n}\n"
                        .to_string(),
                    "class A: B {\n\n  // MARK: - Methods\n\n  func load() {}\n}\n".to_string(),
                ),
                (
                    "class Base {\n  init(value: Int) {}\n}\n\nfinal class Sub: Base {\n  override init(value: Int) {\n    super.init(value: value)\n  }\n\n  func load() {}\n}\n"
                        .to_string(),
                    "class Base {\n  init(value: Int) {}\n}\n\nfinal class Sub: Base {\n  func load() {}\n}\n".to_string(),
                ),
                (
                    "class A: B {\n  func load() {}\n\n  override func f(_ x: Int) { super.f(x) }\n\n  func save() {}\n}\n"
                        .to_string(),
                    "class A: B {\n  func load() {}\n\n  func save() {}\n}\n".to_string(),
                ),
                (
                    "class A: B {\n  /// Kept for the docs.\n  override func f() { super.f() }\n}\n".to_string(),
                    "class A: B {\n  /// Kept for the docs.\n  override func f() { super.f() }\n}\n".to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn unneededSynthesizedInitializer_WithAnInitialValueOfATypeFromAnotherFile_ReportsOnlyAProjectType() {
        let source = "struct S {\n  var grid = Grid()\n  init(grid: Grid = Grid()) {\n    self.grid = grid\n  }\n}\n";
        let grid = "struct Grid {}\n";
        let function = "func Grid() -> Int { 0 }\n";

        let typed = crate::module::settled(UnneededSynthesizedInitializer, &[source, grid]);
        let called = crate::module::settled(UnneededSynthesizedInitializer, &[source, function]);

        assert_eq!(typed[0].len(), 1);
        assert!(called[0].is_empty());
    }

    #[test]
    fn unneededSynthesizedInitializer_WithAPropertyWrapper_ReadsWhetherItTakesTheWrappedValue() {
        let source = "struct S {\n  @Clamped var level: Int\n  init(level: Int) {\n    self.level = level\n  }\n}\n";
        let taking = "@propertyWrapper\nstruct Clamped {\n  var wrappedValue: Int\n  init(wrappedValue: Int) {\n    self.wrappedValue = wrappedValue\n  }\n}\n";
        let storing = "@propertyWrapper\nstruct Clamped {\n  var wrappedValue: Int\n  init(limit: Int) {\n    wrappedValue = limit\n  }\n}\n";

        assert_eq!(crate::module::settled(UnneededSynthesizedInitializer, &[source, taking])[0].len(), 1);
        assert!(crate::module::settled(UnneededSynthesizedInitializer, &[source, storing])[0].is_empty());

        let sdk = "struct S {\n  @Published var level: Int\n  init(level: Int) {\n    self.level = level\n  }\n}\n";
        let file = SourceFile::parse("S.swift", sdk.to_string());
        let mut reporter = Reporter::new(UnneededSynthesizedInitializer.id(), crate::norm::Severity::Warning);
        UnneededSynthesizedInitializer.check(&file, &Options::default(), &mut reporter).unwrap();
        let shown = |kinds: &[(&str, u64)]| {
            let mut index = crate::module::Index::alone(&file);
            index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::with_attributes(kinds))));
            reporter
                .findings
                .iter()
                .filter(|finding| finding.unless.as_ref().is_none_or(|q| !index.answers(q, 0)))
                .count()
        };
        assert_eq!(shown(&[("Published", crate::sdk::WRAPPER), ("Published", crate::sdk::WRAPPED_INIT)]), 1);
        assert_eq!(shown(&[("Published", crate::sdk::WRAPPER)]), 0);
    }

    #[test]
    fn unneededSynthesizedInitializer_WithACollectionLiteral_ReadsItsElementTypes() {
        let found = |initial: &str, written: &str| {
            let source = format!(
                "struct S {{\n  var items = {initial}\n  init(items: {written} = {initial}) {{\n    self.items = items\n  }}\n}}\n"
            );
            crate::module::settled(UnneededSynthesizedInitializer, &[&source])[0].len()
        };

        assert_eq!(found("[1, 2]", "[Int]"), 1);
        assert_eq!(found("[1, 2.5]", "[Double]"), 1);
        assert_eq!(found("[1, -2]", "[Int]"), 1);
        assert_eq!(found("[\"a\": 1]", "[String: Int]"), 1);
        assert_eq!(found("[1, 2]", "[Double]"), 0);
        assert_eq!(found("[1, \"a\"]", "[Any]"), 0);
        assert_eq!(found("[[1], [2]]", "[[Int]]"), 1);
    }

    fn inferred_default(declarations: &str, initial: &str, written: &str) -> usize {
        let source = format!(
            "{declarations}\nstruct S {{\n  var item = {initial}\n  init(item: {written} = {initial}) {{\n    self.item = item\n  }}\n}}\n"
        );
        crate::module::settled(UnneededSynthesizedInitializer, &[&source])[0].len()
    }

    #[test]
    fn unneededSynthesizedInitializer_WithOperatorDefaults_UsesTheirResultType() {
        let declarations = r#"
let int = 2
let truth = true
let fallback: Double? = 1
let optional: Int? = 1
let value: Any = 1
"#;
        for (initial, written) in [
            ("1 + 2 * 3 - 4 / 2 % 2", "Int"),
            ("-(int + +int)", "Int"),
            ("(1.0 + 2) * 3", "Double"),
            (r#""a" + "b""#, "String"),
            ("1 + 2 == 3", "Bool"),
            ("1 != 2", "Bool"),
            ("1 < 2", "Bool"),
            ("1 <= 2", "Bool"),
            ("1 > 2", "Bool"),
            ("1 >= 2", "Bool"),
            ("!truth || truth && (int == 2)", "Bool"),
            ("truth ? 1 : 2", "Int"),
            ("1 == 2 ? 10 : truth ? 20 : 30", "Int"),
            ("optional ?? 0", "Int"),
            ("optional ?? optional", "Int?"),
            ("fallback ?? 0", "Double"),
            ("optional!", "Int"),
            ("1 as Double", "Double"),
            ("value as! Int", "Int"),
            ("value as? Int", "Int?"),
            ("(value as? Int)!", "Int"),
            ("value as? Int ?? 0", "Int"),
            ("value is Double", "Bool"),
            ("0..<int + 2", "Range<Int>"),
            ("0...10", "ClosedRange<Int>"),
            ("Double(int)", "Double"),
            ("Float(exactly: int)", "Float?"),
            (r#"Double("1")"#, "Double?"),
        ] {
            assert_eq!(inferred_default(declarations, initial, written), 1, "{initial}: {written}");
        }
    }

    #[test]
    fn unneededSynthesizedInitializer_WithNestedCollectionsOrClosures_ReadsTheirTypes() {
        let declarations = r#"
struct Foo: Hashable {}
let flag = true
let callback: () -> [String] = { [] }
let numbers: [[Int]] = [[1]]
let items: [String: Int] = ["a": 1]
"#;
        for (initial, written) in [
            ("[[1, 2], [3, 4]]", "Array<[Int]>"),
            (r#"["a": [1, 2], "b": [3]]"#, "[String: [Int]]"),
            (r#"[[1], [2.5]]"#, "[[Double]]"),
            ("[Foo(), Foo()]", "[Foo]"),
            ("Set([1, 2])", "Set<Int>"),
            ("Set([Foo()])", "Set<Foo>"),
            ("String()", "String"),
            (r#"["k": Foo()]"#, "[String: Foo]"),
            ("[1 + 2, -3, (4)]", "[Int]"),
            ("flag ? [Foo()] : [Foo()]", "[Foo]"),
            ("numbers[0][0]", "Int"),
            (r#"items["a"]"#, "Int?"),
            (r#"items["a", default: 0]"#, "Int"),
            ("{ () -> Int in 1 }()", "Int"),
            ("{ () -> [String] in [] }()", "[String]"),
            ("({ () -> [String] in [] })()", "[String]"),
            ("{ (x: Int) -> Bool in x > 0 }", "@escaping (Int) -> Bool"),
            ("{ (x: [Int], y: Int) -> Bool in x.count > y }", "@escaping ([Int], Int) -> Bool"),
            ("callback()", "[String]"),
        ] {
            assert_eq!(inferred_default(declarations, initial, written), 1, "{initial}: {written}");
        }
    }

    #[test]
    fn unneededSynthesizedInitializer_WithAmbiguousExpressionsOrMismatchedTypes_PreservesTheInitializer() {
        let declarations = r#"
struct Foo {}
struct Bar {}
struct Failable { init?() { return nil } }
struct Extended {}
extension Extended { init?(_ value: Int) { return nil } }
let flag = true
let int = 2
let double = 2.0
let value: Any = 1
let optional: Int? = 1
let truth: Bool? = true
"#;
        for (initial, written) in [
            ("[[]]", "[[Int]]"),
            (r#"[[1], ["a"]]"#, "[[Any]]"),
            ("[Foo(), Bar()]", "[Any]"),
            ("[Foo()]", "Set<Foo>"),
            ("[Failable()]", "[Failable]"),
            ("Failable()", "Failable"),
            ("Extended(1)", "Extended"),
            ("[1, 2]", "Set<Int>"),
            ("[int, double]", "[Double]"),
            ("[1 + 2, 3]", "[Double]"),
            ("int + double", "Double"),
            ("int <+> int", "Int"),
            ("int < unknown()", "Bool"),
            ("int && int", "Bool"),
            ("true ? int : double", "Double"),
            ("optional ?? truth", "Int"),
            ("optional ?? 0", "Int?"),
            ("value as? Int", "Int"),
            ("Double(unknown())", "Double"),
            (r#"Double("1")"#, "Double"),
            ("0..<10", "ClosedRange<Int>"),
            ("{ 1 }()", "Int"),
            ("{ (x: Int) in x > 0 }", "@escaping (Int) -> Bool"),
            ("{ (x: Int) -> Bool in x > 0 }", "@escaping (Int) -> Int"),
            ("{ (x: Int) -> Bool in x > 0 }", "@escaping @Sendable (Int) -> Bool"),
            ("{ () async -> Int in 1 }", "@escaping () async -> Int"),
            ("{ () -> [String] in [] }()", "[Int]"),
        ] {
            assert_eq!(inferred_default(declarations, initial, written), 0, "{initial}: {written}");
        }
        assert_eq!(inferred_default("func + (a: Int, b: Int) -> String { \"x\" }", "1 + 2", "Int"), 0);
        assert_eq!(inferred_default("struct Int {}", "1 + 2", "Int"), 0);
        assert_eq!(
            inferred_default("extension Double { init(_ text: String) { self = 0 } }", r#"Double("text")"#, "Double?",),
            0,
        );
    }

    #[test]
    fn unneededSynthesizedInitializer_WithTypesOrOperatorsShadowedAcrossFiles_PreservesTheInitializer() {
        let source = "struct S { var item = 1 + 2; init(item: Int = 1 + 2) { self.item = item } }";
        for shadow in
            ["struct Int {}", "typealias IntegerLiteralType = UInt", "func + (a: Int, b: Int) -> String { \"x\" }"]
        {
            assert!(
                crate::module::settled(UnneededSynthesizedInitializer, &[source, shadow])[0].is_empty(),
                "{shadow}"
            );
        }
    }

    #[test]
    fn unneededSynthesizedInitializer_WithAnInitialValueOfAnSdkType_ReportsIt() {
        let source = "struct S {\n  var day = Date()\n  init(day: Date = Date()) {\n    self.day = day\n  }\n}\n";
        let file = SourceFile::parse("S.swift", source.to_string());
        let mut reporter = Reporter::new(UnneededSynthesizedInitializer.id(), crate::norm::Severity::Warning);
        UnneededSynthesizedInitializer.check(&file, &Options::default(), &mut reporter).unwrap();
        let held = |types: &[&str]| {
            let mut index = crate::module::Index::alone(&file);
            index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(&[], &[], types, &[]))));
            reporter
                .findings
                .iter()
                .filter(|finding| finding.unless.as_ref().is_some_and(|q| index.answers(q, 0)))
                .count()
        };

        assert_eq!(reporter.findings.len(), 1);
        assert_eq!(held(&["Date"]), 0);
        assert_eq!(held(&[]), 1);
    }

    #[test]
    fn unneededSynthesizedInitializer_WithAnUnresolvedNumericConversion_RequiresMoreThanTheSdkTypeName() {
        let source =
            "struct S { var value = Double(load()); init(value: Double = Double(load())) { self.value = value } }";
        let file = SourceFile::parse("S.swift", source.to_string());
        let mut reporter = Reporter::new(UnneededSynthesizedInitializer.id(), crate::norm::Severity::Warning);
        UnneededSynthesizedInitializer.check(&file, &Options::default(), &mut reporter).unwrap();
        assert!(reporter.findings.is_empty());
    }

    #[test]
    fn unneededSynthesizedInitializer_WithAnInitialValueThatCallsAFunction_ReadsItsReturnType() {
        let source = "struct S {\n  var day = today()\n  init(day: Day = today()) {\n    self.day = day\n  }\n}\n";
        let found =
            |function: &str| crate::module::settled(UnneededSynthesizedInitializer, &[source, function])[0].len();

        assert_eq!(found("struct Day {}\nfunc today() -> Day { Day() }\n"), 1);
        assert_eq!(found("struct Day {}\nstruct Week {}\nfunc today() -> Week { Week() }\n"), 0);
        assert_eq!(found("struct Day {}\n"), 0);

        let member = |initial: &str, declared: &str| {
            let source = format!(
                "struct S {{\n  var day = {initial}\n  init(day: Day = {initial}) {{\n    self.day = day\n  }}\n}}\n"
            );
            crate::module::settled(UnneededSynthesizedInitializer, &[&source, declared])[0].len()
        };
        assert_eq!(member("Day.today", "struct Day {\n  static let today = Day()\n}\n"), 0);
        assert_eq!(member("Day.today", "struct Day {\n  static let today: Day = Day()\n}\n"), 1);
        assert_eq!(member("Clock.now()", "struct Day {}\nenum Clock {\n  static func now() -> Day { Day() }\n}\n"), 1);
        assert_eq!(member("Clock.now()", "struct Day {}\nenum Clock {\n  static func now() -> Int { 0 }\n}\n"), 0);
    }

    #[test]
    fn unneededSynthesizedInitializer_WithSdkMemberDefaults_RequiresMatchingParameterTypes() {
        let (facts, directory) = crate::sdk::member_facts(&[(
            "Foundation",
            r#"public struct UUID {
  public var uuidString: Swift.String { get }
}
public struct Date {
  public var timeIntervalSince1970: Foundation::TimeInterval { get }
}
public struct URL {
  public var absoluteString: Swift.String { get }
}
"#,
        )]);
        let sources = [
            "import Foundation\nstruct S { var id = UUID().uuidString; init(id: String = UUID().uuidString) { self.id = id } }",
            "struct S { var id = UUID().uuidString; init(id: Int = UUID().uuidString) { self.id = id } }",
            "struct S { var time = Date().timeIntervalSince1970; init(time: Double = Date().timeIntervalSince1970) { self.time = time } }",
            "let url = URL(fileURLWithPath: \"/\")\nstruct S { var text = url.absoluteString; init(text: String = url.absoluteString) { self.text = text } }",
            "struct S { let id = UUID().uuidString; init(id: String = UUID().uuidString) { self.id = id } }",
        ];
        let found = crate::module::settled_with_sdk(UnneededSynthesizedInitializer, &sources, facts);
        std::fs::remove_dir_all(directory).unwrap();
        assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [1, 0, 1, 1, 0]);
    }

    #[test]
    fn unneededSynthesizedInitializer_WithAnOptionalTypeTheRunDeclares_ReportsOnlyTheStandardOptional() {
        let source = "struct S {\n  var x: Optional<Int>\n  init(x: Optional<Int> = nil) {\n    self.x = x\n  }\n}\n";
        let own = "enum Optional<Wrapped> {\n  case some(Wrapped)\n  case none\n}\n";

        assert_eq!(crate::module::settled(UnneededSynthesizedInitializer, &[source])[0].len(), 1);
        assert_eq!(crate::module::settled(UnneededSynthesizedInitializer, &[source, own])[0].len(), 0);
    }

    #[test]
    fn unneededOverride_WithTheSuperclassInAnotherFile_ReportsOnlyASoleDesignatedInitializer() {
        let source = "final class Sub: Base {\n  override init(value: Int) {\n    super.init(value: value)\n  }\n}\n";
        let sole = "class Base {\n  init(value: Int) {}\n  convenience init() { self.init(value: 0) }\n}\n";
        let two = "class Base {\n  init(value: Int) {}\n  init(name: String) {}\n}\n";
        let public = "public class Base {\n  public init(value: Int) {}\n}\n";

        let reported = crate::module::settled(UnneededOverride, &[source, sole]);
        let wider = crate::module::settled(UnneededOverride, &[source, two]);
        let modified = crate::module::settled(UnneededOverride, &[source, public]);
        let unknown = crate::module::settled(UnneededOverride, &[source]);

        assert_eq!(reported[0].len(), 1);
        assert!(wider[0].is_empty());
        assert!(modified[0].is_empty());
        assert!(unknown[0].is_empty());
    }

    fn sdk_override_findings(source: &str, facts: crate::sdk::Facts) -> usize {
        let file = SourceFile::parse("Sub.swift", source.to_string());
        let mut index = crate::module::Index::alone(&file);
        index.read_sdk(Some(std::sync::Arc::new(facts)));
        let mut reporter = Reporter::new(UnneededOverride.id(), crate::norm::Severity::Warning);
        UnneededOverride.check(&file, &Options::default(), &mut reporter).unwrap();
        assert_eq!(reporter.findings.len(), 1);
        reporter.findings.iter().filter(|finding| finding.unless.as_ref().is_none_or(|q| !index.answers(q, 0))).count()
    }

    #[test]
    fn unneededOverride_WithASwiftSdkSuperclass_ReportsOnlyASoleDesignatedInitializer() {
        let source = "final class Sub: Base {\n  override init() { super.init() }\n}\n";
        for (members, expected) in [
            ("  public init()\n", 1),
            ("  public init()\n  override public init(value: Swift::Int)\n", 0),
            ("  public init()\n  convenience public init(value: Swift::Int)\n", 1),
        ] {
            let interface = format!("open class Base {{\n{members}}}\n");
            let facts = crate::sdk::Facts::known(&[]).with_swift("Kit", &interface);
            assert_eq!(sdk_override_findings(source, facts), expected, "{interface}");
        }
    }

    #[test]
    fn unneededOverride_WithAnObjcSdkSuperclass_RequiresASoleAnnotatedInitializer() {
        let source = "final class Sub: Base {\n  override init() { super.init() }\n}\n";
        for (members, expected) in [
            ("- (instancetype)init NS_DESIGNATED_INITIALIZER;\n- (instancetype)initWithValue:(int)value;\n", 1),
            (
                "- (instancetype)init NS_DESIGNATED_INITIALIZER;\n- (instancetype)initWithValue:(int)value NS_DESIGNATED_INITIALIZER;\n",
                0,
            ),
            ("- (instancetype)init;\n", 0),
        ] {
            let header = format!("@interface Base : NSObject\n{members}@end\n");
            let facts = crate::sdk::Facts::known(&[]).with_objc(&header);
            assert_eq!(sdk_override_findings(source, facts), expected, "{header}");
        }
    }

    #[test]
    fn unneededOverride_WithAPublicSubclassOfAnSdkClass_KeepsItsInternalInitializer() {
        let source = "public final class Sub: Base {\n  override init() { super.init() }\n}\n";
        let facts = crate::sdk::Facts::known(&[]).with_swift("Kit", "open class Base {\n  public init()\n}\n");

        assert_eq!(sdk_override_findings(source, facts), 0);
    }

    #[test]
    fn unneededOverride_WithADefaultInTheSdkSwiftInitializer_KeepsTheOverride() {
        let source = "final class Sub: Kit.Base {\n  override init(value: Int) { super.init(value: value) }\n}\n";
        for (default, expected) in [("", 1), (" = 0", 0)] {
            let interface = format!("open class Base {{\n  public init(value: Swift::Int{default})\n}}\n");
            let facts = crate::sdk::Facts::known(&[]).with_swift("Kit", &interface);
            assert_eq!(sdk_override_findings(source, facts), expected, "{interface}");
        }
    }

    #[test]
    fn unusedPrivateMember_InANestedTypeThatConforms_KeepsOnlyTheMembersItsOwnProtocolsName() {
        let found = crate::module::settled(
            UnusedPrivateMember,
            &[
                "protocol Named {\n  func label() -> String\n}\n",
                "struct Outer {\n  private struct Inner: Named {\n    fileprivate func label() -> String { \"\" }\n    fileprivate func unused() {}\n  }\n}\n",
                "protocol Extra {\n  func unused()\n}\nstruct Other {\n  struct Inner: Extra {\n    func unused() {}\n  }\n}\n",
            ],
        );

        let names: Vec<&str> = found[1].iter().map(|finding| finding.message.split('`').nth(1).unwrap_or("")).collect();
        assert_eq!(names, ["unused"]);
    }

    fn unused_member_offsets(source: &str) -> Vec<usize> {
        let file = SourceFile::parse("Members.swift", source.to_string());
        assert!(file.errors.is_empty(), "{:?}\n{source}", file.errors);
        let mut reporter = Reporter::new(UnusedPrivateMember.id(), crate::norm::Severity::Warning);
        UnusedPrivateMember.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.iter().map(|finding| finding.start).collect()
    }

    fn only_last_helper_is_unused(source: &str) {
        let unused = source.rfind("func helper").unwrap() + "func ".len();
        assert_eq!(unused_member_offsets(source), [unused], "{source}");
    }

    #[test]
    fn unusedPrivateMember_WithScopedReferences_ReportsOnlyTheOtherTypesMember() {
        for (modifier, use_site) in [
            ("", "func use() { helper() }"),
            ("", "func use() { self.helper() }"),
            ("", "func use(_ a: A) { a.helper() }"),
            ("", "func use() { let a: A = A(); a.helper() }"),
            ("", "func use() { let a = A(); a.helper() }"),
            ("", "func use() { A().helper() }"),
            ("", "var value: A { A() }\n  func use() { value.helper() }"),
            ("", "var value: A { A() }\n  func use() { self.value.helper() }"),
            ("static ", "func use() { Self.helper() }"),
            ("static ", "func use() { A.helper() }"),
        ] {
            let source = format!(
                "struct A {{\n  private {modifier}func helper() {{}}\n  {use_site}\n}}\nstruct B {{\n  private func helper() {{}}\n}}\n"
            );
            only_last_helper_is_unused(&source);
        }
    }

    #[test]
    fn unusedPrivateMember_InAnExtension_UsesTheExtendedType() {
        for access in ["private", "fileprivate"] {
            for call in ["helper()", "self.helper()"] {
                let source = format!(
                    "struct A {{\n  {access} func helper() {{}}\n}}\nextension A {{\n  func use() {{ {call} }}\n}}\nstruct B {{\n  private func helper() {{}}\n}}\n"
                );
                only_last_helper_is_unused(&source);
            }
        }
        only_last_helper_is_unused(
            "struct A {}\nextension A { private func helper() {} }\nextension A { func use() { helper() } }\nstruct B { private func helper() {} }\n",
        );
    }

    #[test]
    fn unusedPrivateMember_WithConcreteSelfInAProtocolExtension_UsesTheTypeAndItsParents() {
        for call in ["helper()", "self.helper()"] {
            for (declarations, constraint) in [
                ("struct A: P { fileprivate func helper() {} }", "Self == A"),
                ("class Base { fileprivate func helper() {} }\nfinal class A: Base, P {}", "A == Self"),
                ("enum Outer { struct A: P { fileprivate func helper() {} } }", "Self == Outer.A"),
            ] {
                let source = format!(
                    "protocol P {{}}\n{declarations}\nextension P where {constraint} {{ func use() {{ {call} }} }}\nstruct B {{ fileprivate func helper() {{}} }}\n"
                );
                only_last_helper_is_unused(&source);
            }
        }
    }

    #[test]
    fn unusedPrivateMember_WithAFileprivateSuperclassMember_FollowsTransitiveInheritance() {
        for call in ["helper()", "self.helper()", "super.helper()", "value.helper()"] {
            let source = format!(
                "class Base {{ fileprivate func helper() {{}} }}\nclass Middle: Base {{}}\nclass Leaf: Middle {{\n  func use(_ value: Leaf) {{ {call} }}\n}}\nstruct B {{ private func helper() {{}} }}\n"
            );
            only_last_helper_is_unused(&source);
        }
    }

    #[test]
    fn unusedPrivateMember_WithAProtocolExtensionMember_FollowsRefinement() {
        only_last_helper_is_unused(
            "fileprivate protocol Parent {}\nfileprivate protocol Child: Parent {}\nextension Parent { fileprivate func helper() {} }\nstruct A: Child { func use() { helper() } }\nstruct B { private func helper() {} }\n",
        );
    }

    #[test]
    fn unusedPrivateMember_InANestedType_KeepsTheOuterMember() {
        for call in ["helper()", "Outer.helper()"] {
            let source = format!(
                "struct Outer {{\n  private static func helper() {{}}\n  struct Inner {{ func use() {{ {call} }} }}\n}}\nstruct Other {{ private static func helper() {{}} }}\n"
            );
            only_last_helper_is_unused(&source);
        }
        only_last_helper_is_unused(
            "struct Outer {\n  private static func helper() {}\n  struct Inner {}\n}\nextension Outer.Inner { func use() { helper() } }\nstruct Other { private static func helper() {} }\n",
        );
    }

    #[test]
    fn unusedPrivateMember_WithQualifiedNestedTypes_DistinguishesTheirOwners() {
        only_last_helper_is_unused(
            "struct A { struct Nested { fileprivate static func helper() {} } }\nstruct B { struct Nested { fileprivate static func helper() {} } }\nfunc use() { A.Nested.helper() }\n",
        );
    }

    #[test]
    fn unusedPrivateMember_WithALiteralReceiver_UsesTheStandardType() {
        for (ty, literal) in [("Int", "1"), ("String", "\"a\""), ("Array", "[1, 2]")] {
            let source = format!(
                "extension {ty} {{ fileprivate func helper() {{}} }}\nfunc use() {{ {literal}.helper() }}\nstruct B {{ private func helper() {{}} }}\n"
            );
            only_last_helper_is_unused(&source);
        }
    }

    #[test]
    fn unusedPrivateMember_WithALiteralTypeAliasInAnotherFile_KeepsTheAliasedTypesMember() {
        let found = crate::module::settled(
            UnusedPrivateMember,
            &[
                "typealias IntegerLiteralType = LocalInteger\n",
                "struct LocalInteger: ExpressibleByIntegerLiteral {\n  init(integerLiteral value: Int) {}\n  fileprivate func helper() {}\n}\nfunc use() { 1.helper() }\n",
            ],
        );
        assert!(found[1].is_empty());
    }

    #[test]
    fn unusedPrivateMember_WithAShadowedTypeName_UsesTheValuesType() {
        only_last_helper_is_unused(
            "struct A { fileprivate func helper() {} }\nstruct B { fileprivate static func helper() {} }\nfunc use(_ B: A) { B.helper() }\n",
        );
    }

    #[test]
    fn unusedPrivateMember_WithAConditionalBinding_KeepsAnOuterBindingsMember() {
        let source = "struct A { fileprivate func helper() {} }\nstruct B { fileprivate func helper() {} }\nlet value = B()\nfunc use() {\n  #if FLAG\n  let value = A()\n  #endif\n  value.helper()\n}\n";
        assert!(unused_member_offsets(source).is_empty());
    }

    #[test]
    fn unusedPrivateMember_WithAnInterpolatedReference_KeepsTheEnclosingMembersProperty() {
        let source = "struct A {\n  private let value = 1\n  func use() -> String { \"\\(value)\" }\n}\nstruct B { private let value = 1 }\n";
        assert_eq!(unused_member_offsets(source), [source.rfind("value").unwrap()]);
        let source = "struct A {\n  private let value = 1\n  func use() -> String { \"\\(self.value)\" }\n}\n";
        assert!(unused_member_offsets(source).is_empty());
    }

    #[test]
    fn unusedPrivateMember_WithARootedKeyPath_KeepsTheRootsProperty() {
        let source =
            "struct A {\n  private var value = 1\n  let path = \\A.value\n}\nstruct B { private var value = 1 }\n";
        assert_eq!(unused_member_offsets(source), [source.rfind("value").unwrap()]);
    }

    #[test]
    fn unusedPrivateMember_WithAnUnknownReceiver_KeepsEveryMatchingName() {
        for use_site in [
            "func use() { unknown().helper() }",
            "func use() { let value = unknown(); value.helper() }",
            "func use(_ a: A?) { a?.helper() }",
            "func use() { take(.helper) }",
            "func use() { take(\\.helper) }",
            "func use() { take(#selector(helper)) }",
            "typealias Alias = A\nfunc use(_ value: Alias) { value.helper() }",
            "class Child: Unknown { func use() { helper() } }",
            "func use() { let a: A = A(); take { [a = unknown()] in a.helper() } }",
            "func use() { struct A {}\n A().helper() }",
        ] {
            let source = format!(
                "struct A {{ private func helper() {{}} }}\nstruct B {{ private func helper() {{}} }}\n{use_site}\n"
            );
            assert_eq!(unused_member_offsets(&source), [0usize; 0], "{source}");
        }
    }

    #[test]
    fn unusedPrivateMember_WithSelfShadowingForms_StillResolvesReceiverBindings() {
        let shadowed = "class B { fileprivate func helper() {} }\nclass A {\n  private func helper() {}\n  func run(_ b: B) { let `self` = b; `self`.helper() }\n}\n";
        let a_helper = shadowed.rfind("private func helper").unwrap() + "private func ".len();
        assert_eq!(unused_member_offsets(shadowed), [a_helper]);

        for body in [
            "if let self = opt { self.helper() }",
            "guard let self = opt else { return }; self.helper()",
            "take { [unowned(safe) self = b] in self.helper() }",
            "take { [unowned(unsafe) self = b] in self.helper() }",
            "if case let .some(`self`) = opt { `self`.helper() }",
            "let (_, (`self`, _)) = (1, (b, 2)); `self`.helper()",
        ] {
            let source = format!(
                "class B {{ fileprivate func helper() {{}} }}\nclass A {{\n  private func helper() {{}}\n  func run(_ b: B, _ opt: B?) {{ {body} }}\n}}\n"
            );
            let file = SourceFile::parse("A.swift", source.clone());
            let facts = type_facts(&file);
            let types = MemberTypes::new(&file, &facts);
            assert!(types.has_self_binding(), "{source}");
        }

        let plain = "class A { private func helper() {}\n func run() { self.helper(); take(self) } }\n";
        let file = SourceFile::parse("A.swift", plain.to_string());
        let facts = type_facts(&file);
        let types = MemberTypes::new(&file, &facts);
        assert!(!types.has_self_binding());
    }
}
