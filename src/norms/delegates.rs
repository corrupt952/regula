use super::nodes::{accessed_member, bare, closure_parameters, code_slice, node_text, unquoted};
use super::qualified_name;
use crate::module::{
    DelegateUse, DelegateUses, FlowBody, FlowSource, Index, KeyMap, name_key, qualified_key, type_path,
};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile, TokenKind};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::hash::{Hash, Hasher};

pub(crate) struct Held<'a> {
    pub(crate) name: &'a str,
    pub(crate) owner: usize,
    pub(crate) protocol: Cow<'a, str>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "reads Swift type syntax: `?`, `!` and `Optional<...>` spell an optional, parentheses group, `any` is a keyword, and an identifier starts as the lexical grammar says"
)]
fn held_path(annotation: &str) -> Option<&str> {
    let mut held = annotation.trim();
    held = held.strip_suffix(['?', '!']).unwrap_or(held).trim_end();
    if let Some(inner) = held.strip_prefix("Optional<").and_then(|rest| rest.strip_suffix('>')) {
        held = inner.trim();
    }
    if let Some(inner) = held.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')) {
        held = inner.trim();
    }
    held = held.strip_prefix("any ").map_or(held, str::trim_start);
    let named = held.split('.').all(|part| {
        part.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && part.chars().all(|c| c.is_alphanumeric() || c == '_')
    });
    named.then_some(held)
}

pub(super) fn generic_parameters(file: &SourceFile, decl: usize) -> Vec<&str> {
    let decl = &file.decls[decl];
    let Some(name) = decl.name_token else { return Vec::new() };
    let mut tokens = file.code_between(name + 1, decl.last).map(|token| file.token_text(token));
    if tokens.next() != Some("<") {
        return Vec::new();
    }
    let mut depth = 1usize;
    let mut expect = true;
    let mut names = Vec::new();
    for text in tokens {
        match text {
            "<" | "(" | "[" => depth += 1,
            ">" | ")" | "]" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            "," if depth == 1 => {
                expect = true;
                continue;
            }
            _ if expect && depth == 1 => names.push(text),
            _ => {}
        }
        expect = false;
    }
    names
}

#[expect(clippy::disallowed_methods, reason = "a `.` in a type name is Swift's qualified-name syntax")]
fn resolve<'a>(file: &SourceFile, owner: usize, held: &'a str) -> Option<Cow<'a, str>> {
    if held.contains('.') {
        return Some(Cow::Borrowed(held));
    }
    let mut current = Some(owner);
    while let Some(index) = current {
        if generic_parameters(file, index).contains(&held) {
            return None;
        }
        let nested = file.decls[index].children.iter().copied().find(|&child| {
            let child = &file.decls[child];
            child.name.as_deref() == Some(held)
                && matches!(
                    child.kind,
                    DeclKind::Protocol
                        | DeclKind::Struct
                        | DeclKind::Class
                        | DeclKind::Enum
                        | DeclKind::Actor
                        | DeclKind::Typealias
                )
        });
        if let Some(nested) = nested {
            return Some(Cow::Owned(qualified_name(file, nested)));
        }
        current = file.decls[index].parent;
    }
    Some(Cow::Borrowed(held))
}

pub(crate) fn held_at(file: &SourceFile, index: usize) -> Option<Held<'_>> {
    let decl = &file.decls[index];
    if decl.context != Context::TypeBody || !decl.is_stored_instance_property() {
        return None;
    }
    let (Some(owner), Some(name), Some(annotation)) = (decl.parent, &decl.name, &decl.type_annotation) else {
        return None;
    };
    if !matches!(file.decls[owner].kind, DeclKind::Class | DeclKind::Struct | DeclKind::Actor) {
        return None;
    }
    let protocol = resolve(file, owner, held_path(annotation)?)?;
    Some(Held { name: bare(name), owner, protocol })
}

#[expect(clippy::disallowed_methods, reason = "`@` opens an attribute in Swift's grammar")]
pub(crate) fn parameter_types<'a>(file: &'a SourceFile, index: usize, mut each: impl FnMut(&'a str, bool)) {
    let decl = &file.decls[index];
    let Some(name) = decl.name_token else { return };
    let mut depth = 0usize;
    let mut typed = false;
    let mut defaulted = false;
    let mut written: Option<&str> = None;
    let mut existential = false;
    let mut dotted = false;
    let mut plain = true;
    let mut generic = 0usize;
    for token in file.code_between(name + 1, decl.last) {
        let text = file.token_text(token);
        if depth == 0 {
            match text {
                "<" => generic += 1,
                ">" => generic = generic.saturating_sub(1),
                "(" if generic == 0 => depth = 1,
                _ => {}
            }
            continue;
        }
        match text {
            "(" | "[" | "<" => {
                depth += 1;
                if depth > 1 {
                    plain = false;
                }
                continue;
            }
            ")" | "]" | ">" => {
                if depth == 1 {
                    if let (true, true, Some(written)) = (typed, plain, written) {
                        each(bare(written), existential);
                    }
                    return;
                }
                depth = depth.saturating_sub(1);
                continue;
            }
            "," if depth == 1 => {
                if let (true, true, Some(written)) = (typed, plain, written) {
                    each(bare(written), existential);
                }
                typed = false;
                defaulted = false;
                written = None;
                existential = false;
                plain = true;
                continue;
            }
            ":" if depth == 1 && !typed => {
                typed = true;
                continue;
            }
            _ => {}
        }
        if depth != 1 || !typed || defaulted {
            continue;
        }
        let qualified = dotted;
        dotted = text == ".";
        match text {
            "any" | "some" => existential = true,
            "inout" | "borrowing" | "consuming" | "?" | "!" | "." => {}
            "=" => defaulted = true,
            "Type" | "Protocol" if qualified => plain = false,
            _ if text.starts_with('@') => {}
            _ if file.tokens[token].kind == TokenKind::Ident => written = Some(text),
            _ => plain = false,
        }
    }
}

fn innermost_type(file: &SourceFile, offset: usize) -> Option<usize> {
    let before = file.decls.partition_point(|decl| file.decl_start(decl) <= offset);
    (0..before).rev().find(|&index| {
        let decl = &file.decls[index];
        matches!(decl.kind, DeclKind::Class | DeclKind::Struct | DeclKind::Actor | DeclKind::Enum | DeclKind::Extension)
            && offset < file.decl_end(decl)
    })
}

fn read_of<'a>(file: &'a SourceFile, code: &[u32]) -> Option<(bool, &'a str)> {
    let text = |at: usize| file.code_text(code[at]);
    match code.len() {
        1 => Some((false, bare(text(0)))),
        3 if text(0) == "self" && text(1) == "." => Some((true, bare(text(2)))),
        _ => None,
    }
}

fn unwrapped<'a>(file: &SourceFile, code: &'a [u32]) -> &'a [u32] {
    match code.last().map(|&token| file.code_text(token)) {
        Some("?" | "!") => &code[..code.len() - 1],
        _ => code,
    }
}

fn receiver(file: &SourceFile, callee: usize) -> Option<(Option<&str>, &str)> {
    let code = code_slice(file, callee);
    let length = code.len();
    if length < 3 || file.code_text(code[length - 2]) != "." {
        return None;
    }
    let base = unwrapped(file, &code[..length - 2]);
    match base.len() {
        1 => Some((None, bare(file.code_text(base[0])))),
        _ if base.len() >= 3 && file.code_text(base[base.len() - 2]) == "." => {
            let head = unwrapped(file, &base[..base.len() - 2]);
            (head.len() == 1).then(|| (Some(file.code_text(head[0])), bare(file.code_text(base[base.len() - 1]))))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Local {
    Free,
    Bound,
    ReadAt(usize),
    Binding { value: Option<usize>, annotation: Option<usize> },
    Parameter(usize),
    Element(usize),
    Function(usize),
}

fn names(file: &SourceFile, code: &[u32], name: &str) -> bool {
    code.iter().any(|&token| bare(file.code_text(token)) == name)
}

fn child(file: &SourceFile, node: usize, kind: NodeKind) -> Option<usize> {
    file.syntax.children(node).into_iter().find(|&part| file.syntax.kind(part) == kind)
}

fn condition(file: &SourceFile, element: usize, name: &str) -> Option<Local> {
    let code = code_slice(file, element);
    let first = file.code_text(*code.first()?);
    if !matches!(first, "let" | "var" | "case") {
        return None;
    }
    let parts = file.syntax.children(element);
    let pattern = parts.first()?;
    let bound = code_slice(file, pattern);
    if !names(file, bound, name) {
        return None;
    }
    if first != "let" || bound.len() != 1 {
        return Some(Local::Bound);
    }
    if code.iter().any(|&token| file.code_text(token) == "=") {
        Some(Local::Binding { value: parts.last().filter(|&part| part != pattern), annotation: None })
    } else {
        Some(Local::ReadAt(element))
    }
}

fn conditions(file: &SourceFile, statement: usize, name: &str, before: usize) -> Option<Local> {
    let syntax = &file.syntax;
    syntax
        .children(statement)
        .into_iter()
        .take_while(|&part| (syntax.nodes[part].start as usize) < before)
        .filter(|&element| syntax.kind(element) == NodeKind::ConditionElement)
        .filter_map(|element| condition(file, element, name))
        .last()
}

fn declared(file: &SourceFile, statement: usize, name: &str) -> Option<Local> {
    let syntax = &file.syntax;
    match syntax.kind(statement) {
        NodeKind::Decl(kind @ (PortKind::Var | PortKind::Let)) => syntax
            .children(statement)
            .into_iter()
            .filter(|&part| syntax.kind(part) == NodeKind::PatternBinding)
            .find_map(|binding| {
                let pattern = syntax.children(binding).first()?;
                let code = code_slice(file, pattern);
                if !names(file, code, name) {
                    return None;
                }
                if code.len() != 1 {
                    return Some(Local::Bound);
                }
                let value = (kind == PortKind::Let)
                    .then(|| child(file, binding, NodeKind::InitializerClause))
                    .flatten()
                    .and_then(|clause| syntax.children(clause).first());
                let annotation = child(file, binding, NodeKind::TypeAnnotation);
                Some(Local::Binding { value, annotation })
            }),
        NodeKind::Decl(kind) => {
            let code = code_slice(file, statement);
            let keyword = code.iter().position(|&token| file.code_text(token) == kind.keyword())?;
            let token = *code.get(keyword + 1)?;
            (bare(file.code_text(token)) == name).then_some(if kind == PortKind::Func {
                Local::Function(statement)
            } else {
                Local::Bound
            })
        }
        NodeKind::GuardStmt => conditions(file, statement, name, usize::MAX),
        _ => None,
    }
}

fn parameter_clause(file: &SourceFile, function: usize) -> Option<usize> {
    let header = child(file, function, NodeKind::FunctionSignature).unwrap_or(function);
    child(file, header, NodeKind::ParameterClause)
}

#[derive(Clone, Copy)]
struct Parameter<'a> {
    node: usize,
    label: &'a str,
    name: &'a str,
    ty: &'a str,
    defaulted: bool,
}

fn parameters(file: &SourceFile, function: usize) -> impl Iterator<Item = Parameter<'_>> {
    parameter_clause(file, function)
        .into_iter()
        .flat_map(|clause| file.syntax.children(clause))
        .filter(|&node| file.syntax.kind(node) == NodeKind::Parameter)
        .filter_map(|node| {
            let code = code_slice(file, node);
            let colon = code.iter().position(|&token| file.code_text(token) == ":")?;
            let (label, name) = match code[..colon] {
                [only] => (only, only),
                [label, name] => (label, name),
                _ => return None,
            };
            let ty = node_text(
                file,
                file.syntax
                    .children(node)
                    .into_iter()
                    .find(|&part| file.syntax.nodes[part].start as usize >= file.code_token(code[colon]).end())?,
            );
            Some(Parameter {
                node,
                label: bare(file.code_text(label)),
                name: bare(file.code_text(name)),
                ty,
                defaulted: child(file, node, NodeKind::InitializerClause).is_some(),
            })
        })
}

fn for_each_receiver(file: &SourceFile, closure: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let parent = syntax.parent(closure)?;
    let call =
        if syntax.kind(parent) == NodeKind::LabeledExpr { syntax.parent(syntax.parent(parent)?)? } else { parent };
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let callee = syntax.children(call).first()?;
    (accessed_member(file, callee) == Some("forEach")).then(|| member_base(file, callee)).flatten()
}

fn captured(file: &SourceFile, closure: usize, name: &str) -> Option<Local> {
    let signature = child(file, closure, NodeKind::ClosureSignature);
    if let Some(clause) = signature.and_then(|node| child(file, node, NodeKind::ClosureParameterClause)) {
        let parameters = closure_parameters(file, clause);
        if let Some(index) = parameters.iter().position(|&token| bare(file.token_text(token)) == name) {
            return Some(if index == 0 {
                for_each_receiver(file, closure).map_or(Local::Bound, Local::Element)
            } else {
                Local::Bound
            });
        }
    } else if name == "$0" {
        return Some(for_each_receiver(file, closure).map_or(Local::Bound, Local::Element));
    }
    let captures = child(file, signature?, NodeKind::ClosureCaptureClause)?;
    let code = code_slice(file, captures);
    let inside = code.get(1..code.len().saturating_sub(1))?;
    // Children of this clause are the expressions of the explicit captures.
    for entry in inside.split(|&token| file.code_text(token) == ",") {
        let mut entry = entry;
        if let Some(&first) = entry.first()
            && matches!(file.code_text(first), "weak" | "unowned")
        {
            entry = &entry[1..];
            if entry.first().is_some_and(|&token| file.code_text(token) == "(") {
                entry = entry.get(3..).unwrap_or_default();
            }
        }
        let Some(&token) = entry.first() else { continue };
        if bare(file.code_text(token)) != name {
            continue;
        }
        return Some(match entry {
            [_] => Local::ReadAt(closure),
            [_, equals, value, ..] if file.code_text(*equals) == "=" => Local::Binding {
                value: file
                    .syntax
                    .children(captures)
                    .into_iter()
                    .find(|&part| file.syntax.nodes[part].start as usize == file.code_token(*value).start()),
                annotation: None,
            },
            _ => Local::Bound,
        });
    }
    None
}

fn local(file: &SourceFile, node: usize, name: &str) -> Local {
    let syntax = &file.syntax;
    let start = syntax.nodes[node].start as usize;
    let mut inner = node;
    for ancestor in syntax.ancestors(node) {
        let preceding = |holder: usize| {
            syntax
                .children(holder)
                .into_iter()
                .take_while(|&statement| statement != inner && (syntax.nodes[statement].start as usize) < start)
                .filter_map(|statement| declared(file, statement, name))
                .last()
        };
        let found = match syntax.kind(ancestor) {
            NodeKind::Decl(
                PortKind::Class
                | PortKind::Struct
                | PortKind::Enum
                | PortKind::Actor
                | PortKind::Extension
                | PortKind::Protocol,
            ) => return Local::Free,
            NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Subscript) => parameters(file, ancestor)
                .find(|parameter| parameter.name == name)
                .map(|parameter| Local::Parameter(parameter.node)),
            NodeKind::Accessor => matches!(name, "newValue" | "oldValue").then_some(Local::Bound),
            NodeKind::ClosureExpr => preceding(ancestor).or_else(|| captured(file, ancestor, name)),
            NodeKind::IfExpr | NodeKind::WhileStmt
                if syntax.kind(inner) == NodeKind::CodeBlock
                    && Some(inner) == child(file, ancestor, NodeKind::CodeBlock) =>
            {
                conditions(file, ancestor, name, start)
            }
            NodeKind::IfExpr | NodeKind::WhileStmt | NodeKind::GuardStmt
                if syntax.kind(inner) == NodeKind::ConditionElement =>
            {
                conditions(file, ancestor, name, syntax.nodes[inner].start as usize)
            }
            NodeKind::ForStmt if syntax.kind(inner) == NodeKind::CodeBlock => {
                let parts = syntax.children(ancestor);
                parts.first().filter(|&pattern| names(file, code_slice(file, pattern), name)).map(|pattern| {
                    if matches!(code_slice(file, pattern), [_]) {
                        // The sequence expression starts just after the pattern's `in` keyword.
                        let after_pattern = syntax.nodes[pattern].end as usize;
                        let after_in = code_slice(file, ancestor).iter().copied().find(|&token| {
                            file.code_token(token).start() >= after_pattern && file.code_text(token) == "in"
                        });
                        if let Some(after_in) = after_in
                            && let Some(sequence) = parts.into_iter().find(|&part| {
                                syntax.nodes[part].start as usize >= file.code_token(after_in).end() && part != inner
                            })
                        {
                            return Local::Element(sequence);
                        }
                    }
                    Local::Bound
                })
            }
            NodeKind::CatchClause => {
                (name == "error" || names(file, code_slice(file, ancestor), name)).then_some(Local::Bound)
            }
            NodeKind::SwitchCase => preceding(ancestor).or_else(|| {
                child(file, ancestor, NodeKind::SwitchCaseLabel)
                    .filter(|&label| names(file, code_slice(file, label), name))
                    .map(|_| Local::Bound)
            }),
            NodeKind::CodeBlock | NodeKind::IfConfigClause => preceding(ancestor),
            _ => None,
        };
        if let Some(found) = found {
            return found;
        }
        inner = ancestor;
    }
    Local::Free
}

fn member_of_self<'a>(
    file: &'a SourceFile,
    through_self: bool,
    name: &'a str,
    node: usize,
) -> Option<(String, &'a str)> {
    if matches!(name, "self" | "super") {
        return None;
    }
    if !through_self {
        match local(file, node, name) {
            Local::Free => {}
            Local::ReadAt(site) => return member_of_self(file, false, name, site),
            Local::Binding { value: Some(value), .. } => {
                let (explicit, read) = read_of(file, code_slice(file, value))?;
                return member_of_self(file, explicit, read, value);
            }
            _ => return None,
        }
    }
    let start = file.syntax.nodes[node].start as usize;
    Some((qualified_name(file, innermost_type(file, start)?), name))
}

fn assigned(file: &SourceFile, call: usize) -> Option<(bool, &str)> {
    let syntax = &file.syntax;
    let mut value = call;
    while let Some(parent) = syntax.parent(value)
        && matches!(syntax.kind(parent), NodeKind::TryExpr | NodeKind::AwaitExpr | NodeKind::ForceUnwrapExpr)
    {
        value = parent;
    }
    let holder = syntax.parent(value)?;
    let target = match syntax.kind(holder) {
        NodeKind::SequenceExpr => match syntax.children(holder).exact() {
            Some([target, operator, last]) if last == value && syntax.kind(operator) == NodeKind::AssignmentExpr => {
                target
            }
            _ => return None,
        },
        NodeKind::InitializerClause => {
            let binding = syntax.parent(holder).filter(|&binding| syntax.kind(binding) == NodeKind::PatternBinding)?;
            let member = syntax
                .parent(binding)
                .and_then(|decl| syntax.parent(decl))
                .is_some_and(|block| syntax.kind(block) == NodeKind::MemberBlock);
            if !member {
                return None;
            }
            syntax.children(binding).first()?
        }
        _ => return None,
    };
    read_of(file, code_slice(file, target))
}

pub(crate) fn delegate_assignment<'a>(
    file: &'a SourceFile,
    sequence: usize,
    parts: &[usize],
) -> Option<(String, &'a str)> {
    let syntax = &file.syntax;
    if syntax.kind(sequence) == NodeKind::FunctionCallExpr {
        let (through_self, name) = assigned(file, sequence)?;
        return member_of_self(file, through_self, name, sequence);
    }
    let &[target, operator, value] = parts else { return None };
    if syntax.kind(operator) != NodeKind::AssignmentExpr
        || syntax.kind(target) != NodeKind::MemberAccessExpr
        || !matches!(code_slice(file, value), [only] if file.code_text(*only) == "self")
    {
        return None;
    }
    let (head, name) = receiver(file, target)?;
    let through_self = match head {
        None => false,
        Some("self") => true,
        Some(_) => return None,
    };
    member_of_self(file, through_self, name, sequence)
}

fn member_base(file: &SourceFile, access: usize) -> Option<usize> {
    let base = file.syntax.children(access).first()?;
    (file.syntax.nodes[base].start == file.syntax.nodes[access].start).then_some(base)
}

fn label_key(label: &str) -> u64 {
    if label == "_" { 0 } else { name_key(label) }
}

fn written_type(written: &str) -> Option<u64> {
    let written = written.trim().trim_start_matches(':').trim();
    let written = match written.split_once(' ') {
        Some(("any" | "some", ty)) => ty,
        _ => written,
    };
    type_path(written).map(|path| qualified_key(&path))
}

fn signature(name: u64, parameters: &[Parameter<'_>]) -> u64 {
    let mut key = std::hash::DefaultHasher::new();
    name.hash(&mut key);
    for parameter in parameters {
        label_key(parameter.label).hash(&mut key);
        for character in parameter.ty.chars().filter(|c| !c.is_whitespace()) {
            character.hash(&mut key);
        }
        0u32.hash(&mut key);
    }
    key.finish()
}

pub(super) fn method_signature(file: &SourceFile, function: usize, name: &str) -> u64 {
    signature(name_key(name), &parameters(file, function).collect::<Vec<_>>())
}

// A first trailing closure has no written label.
const TRAILING_CLOSURE: u64 = u64::MAX;

struct Argument {
    label: u64,
    node: usize,
}

struct Call<'a> {
    name: &'a str,
    receiver: Option<usize>,
    callee: usize,
    arguments: Vec<Argument>,
}

impl Call<'_> {
    fn labels(&self) -> impl Iterator<Item = u64> {
        self.arguments.iter().map(|argument| argument.label)
    }
}

fn call(file: &SourceFile, node: usize) -> Option<Call<'_>> {
    let syntax = &file.syntax;
    let mut callee = syntax.children(node).first()?;
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        callee = syntax.children(callee).first()?;
    }
    let (name, receiver) = match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => (bare(node_text(file, callee).trim()), None),
        NodeKind::MemberAccessExpr => (accessed_member(file, callee)?, Some(member_base(file, callee)?)),
        _ => return None,
    };
    let mut arguments = Vec::new();
    for part in syntax.children(node).into_iter().skip(1) {
        match syntax.kind(part) {
            NodeKind::ArgumentList => arguments.extend(syntax.children(part).into_iter().filter_map(|argument| {
                let node = syntax.children(argument).last()?;
                Some(Argument { label: argument_label(file, argument, node)?, node })
            })),
            NodeKind::ClosureExpr => arguments.push(Argument { label: TRAILING_CLOSURE, node: part }),
            NodeKind::TrailingClosure => {
                let node = syntax.children(part).first()?;
                arguments.push(Argument { label: argument_label(file, part, node)?, node });
            }
            _ => {}
        }
    }
    Some(Call { name, receiver, callee, arguments })
}

fn is_local_function(file: &SourceFile, call: &Call<'_>) -> bool {
    call.receiver.is_none() && matches!(local(file, call.callee, call.name), Local::Function(_))
}

fn argument_label(file: &SourceFile, argument: usize, value: usize) -> Option<u64> {
    if file.syntax.nodes[value].start == file.syntax.nodes[argument].start {
        return Some(0);
    }
    let token = *code_slice(file, argument).first()?;
    Some(label_key(bare(file.code_text(token))))
}

pub(super) fn call_fits(file: &SourceFile, call_node: usize, function: usize) -> bool {
    let Some(call) = call(file, call_node) else { return false };
    let parameters: Vec<Parameter<'_>> = parameters(file, function).collect();
    argument_slots(&parameters, call.labels()).is_some()
}

fn argument_slots(parameters: &[Parameter<'_>], labels: impl Iterator<Item = u64>) -> Option<Vec<usize>> {
    let mut remaining = 0..parameters.len();
    let mut slots = Vec::new();
    for label in labels {
        loop {
            let slot = remaining.next()?;
            let parameter = &parameters[slot];
            if label_key(parameter.label) == label || (label == TRAILING_CLOSURE && parameter.ty.find("->").is_some()) {
                slots.push(slot);
                break;
            }
            if !parameter.defaulted {
                return None;
            }
        }
    }
    remaining.all(|slot| parameters[slot].defaulted).then_some(slots)
}

// Three independent origins, with successive groups of bits for collection elements.
// In particular a collection containing a delegate cannot itself receive its callback.
type Value = u32;
const SELF: Value = 1;
const DELEGATE: Value = 2;
const ARGUMENT: Value = 4;
const ELEMENT: u32 = 3;
const MAX_FLOW_DEPTH: u32 = 24;

struct Body<'a> {
    source: &'a FlowSource,
    location: &'a FlowBody,
    parsed: OnceCell<Box<ParsedBody>>,
}

struct ParsedBody {
    file: SourceFile,
    root: usize,
}

impl Body<'_> {
    fn text(&self) -> &str {
        self.source.text.as_str().get(self.location.start as usize..self.location.end as usize).unwrap_or("")
    }

    fn mentions(&self, name: &str) -> bool {
        let text = self.text();
        let offset = (self.location.code.saturating_sub(self.location.start)) as usize;
        let body = text.get(offset..).unwrap_or("");
        body.match_indices(name).any(|(at, _)| {
            let before = body[..at].chars().next_back();
            let after = &body[at + name.len()..];
            let identifier = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
            !before.is_some_and(identifier)
                && !after.chars().next().is_some_and(identifier)
                && !matches!(after.trim_start_matches('`').trim_start().as_bytes(), [b'=' | b':', ..])
        })
    }

    fn parsed(&self) -> &ParsedBody {
        self.parsed.get_or_init(|| {
            let text = self.text();
            let source = if self.location.requirement {
                format!("protocol FlowScope {{\n{text}\n}}")
            } else if self.location.owner != 0 {
                format!("struct FlowScope {{\n{text}\n}}")
            } else {
                text.to_owned()
            };
            let file = SourceFile::parse("", source);
            let root = file.syntax.nodes.len().saturating_sub(1);
            let root = file.syntax.children(root).first().unwrap_or(root);
            let root = if self.location.owner == 0 {
                root
            } else {
                child(&file, root, NodeKind::MemberBlock)
                    .and_then(|block| file.syntax.children(block).first())
                    .unwrap_or(root)
            };
            Box::new(ParsedBody { file, root })
        })
    }

    fn frame(&self) -> Frame<'_> {
        let ParsedBody { file, root } = self.parsed();
        Frame { file, root: *root, owner: self.location.owner, self_value: 0, inputs: Vec::new() }
    }
}

struct Frame<'a> {
    file: &'a SourceFile,
    root: usize,
    owner: u64,
    self_value: Value,
    inputs: Vec<(usize, Value)>,
}

impl Frame<'_> {
    fn in_body(&self, node: usize) -> bool {
        // A local function is scanned if reached by a call. A nested type has its own self.
        self.file.syntax.ancestors(node).take_while(|&part| part != self.root).all(|part| {
            !matches!(
                self.file.syntax.kind(part),
                NodeKind::Decl(
                    PortKind::Func
                        | PortKind::Init
                        | PortKind::Subscript
                        | PortKind::Class
                        | PortKind::Struct
                        | PortKind::Enum
                        | PortKind::Actor
                        | PortKind::Extension
                        | PortKind::Protocol,
                )
            )
        })
    }
}

#[derive(Default)]
struct Walk {
    active: Vec<(*const SourceFile, usize)>,
}

impl Walk {
    fn enter(&mut self, frame: &Frame<'_>) -> bool {
        let id = (std::ptr::from_ref(frame.file), frame.root);
        if self.active.len() >= MAX_FLOW_DEPTH as usize || self.active.contains(&id) {
            return false;
        }
        self.active.push(id);
        true
    }
}

struct Flow<'a> {
    index: &'a Index,
    owners: KeyMap<Vec<Body<'a>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Retention {
    Unused,
    Stored,
    Unknown,
}

struct Use {
    name: u64,
    labels: Vec<u64>,
    slots: Vec<usize>,
}

struct Trace<'a, 'run> {
    flow: &'a Flow<'run>,
    property: Option<&'a str>,
}

impl<'a> Flow<'a> {
    fn new(index: &'a Index, sources: &'a [FlowSource]) -> Self {
        let mut owners: KeyMap<Vec<Body<'a>>> = KeyMap::default();
        for source in sources {
            for body in &source.bodies {
                owners.entry(body.owner).or_default().push(Body { source, location: body, parsed: OnceCell::new() });
            }
        }
        Self { index, owners }
    }

    fn bodies(&self, owner: u64) -> impl Iterator<Item = &Body<'a>> {
        self.owners.get(&owner).into_iter().flatten()
    }

    fn delegate_uses(
        &self,
        candidate: &DelegateUse<'_>,
        registrations: &mut std::collections::HashMap<(u64, u64, usize), bool>,
    ) -> DelegateUses {
        let trace = Trace { flow: self, property: Some(candidate.property) };
        let mut calls = Vec::new();
        let mut walk = Walk::default();
        for &owner in &candidate.owners {
            for body in self.bodies(owner).filter(|body| {
                body.location.instance && !body.location.requirement && body.mentions(candidate.property)
            }) {
                let mut frame = body.frame();
                frame.self_value = SELF;
                trace.notifications(&frame, &mut walk, &mut calls);
            }
        }
        let mut result = DelegateUses::default();
        for call in calls {
            for &(protocol, ty) in &candidate.taking {
                let owner = if protocol == candidate.protocol { candidate.qualified } else { protocol };
                for requirement in
                    self.bodies(owner).filter(|body| body.location.requirement && body.location.name == call.name)
                {
                    let frame = requirement.frame();
                    let params: Vec<_> = parameters(frame.file, frame.root).collect();
                    let method = signature(call.name, &params);
                    let Some(slots) = argument_slots(&params, call.labels.iter().copied())
                        .or_else(|| self.defaulted_slots(owner, method, &call))
                    else {
                        continue;
                    };
                    for &arg in &call.slots {
                        let slot = slots[arg];
                        if !held_path(params[slot].ty).is_some_and(|written| name_key(written) == ty) {
                            continue;
                        }
                        let registering = *registrations
                            .entry((owner, method, slot))
                            .or_insert_with(|| self.registers(protocol, owner, call.name, method, slot));
                        if registering {
                            result.registrations.push((protocol, method));
                        } else {
                            result.notifications.push((protocol, method));
                        }
                    }
                }
            }
        }
        result
    }

    fn defaulted_slots(&self, owner: u64, method: u64, call: &Use) -> Option<Vec<usize>> {
        // A protocol extension can provide defaults even though the requirement cannot.
        let mut slots = self
            .bodies(owner)
            .filter(|body| !body.location.requirement && body.location.name == call.name)
            .filter_map(|body| {
                let frame = body.frame();
                let params: Vec<_> = parameters(frame.file, frame.root).collect();
                (signature(call.name, &params) == method)
                    .then(|| argument_slots(&params, call.labels.iter().copied()))
                    .flatten()
            });
        let first = slots.next()?;
        slots.all(|other| other == first).then_some(first)
    }

    fn registers(&self, protocol: u64, owner: u64, name: u64, method: u64, slot: usize) -> bool {
        let trace = Trace { flow: self, property: None };
        let mut found = false;
        let mut has_witness = false;
        let mut walk = Walk::default();
        for implementer in self.index.flow_implementers(protocol) {
            for body in self
                .bodies(implementer)
                .filter(|body| body.location.instance && !body.location.requirement && body.location.name == name)
            {
                let mut frame = body.frame();
                let params: Vec<_> = parameters(frame.file, frame.root).collect();
                if signature(name, &params) != method {
                    continue;
                }
                has_witness = true;
                frame.inputs.push((params[slot].node, ARGUMENT));
                match trace.retention(&frame, &mut walk) {
                    Retention::Stored => found = true,
                    Retention::Unknown => return false,
                    Retention::Unused => {}
                }
            }
        }
        if has_witness {
            return found;
        }
        self.bodies(owner)
            .filter(|body| body.location.instance && !body.location.requirement && body.location.name == name)
            .filter_map(|body| {
                let mut frame = body.frame();
                let params: Vec<_> = parameters(frame.file, frame.root).collect();
                if signature(name, &params) != method {
                    return None;
                }
                frame.inputs.push((params[slot].node, ARGUMENT));
                Some(trace.retention(&frame, &mut walk))
            })
            .reduce(|first, second| if first == second { first } else { Retention::Unknown })
            == Some(Retention::Stored)
    }
}

impl Trace<'_, '_> {
    fn notifications(&self, frame: &Frame<'_>, walk: &mut Walk, found: &mut Vec<Use>) {
        if !walk.enter(frame) {
            return;
        }
        let file = frame.file;
        for node in file.syntax.of_kind_within(NodeKind::FunctionCallExpr, frame.root) {
            if !frame.in_body(node) {
                continue;
            }
            let Some(call) = call(file, node) else { continue };
            let receiver = call.receiver.map_or(frame.self_value, |base| self.value(frame, base, walk, 0));
            let values: Vec<_> = call.arguments.iter().map(|arg| self.value(frame, arg.node, walk, 0)).collect();
            if receiver & DELEGATE != 0 {
                let slots: Vec<_> =
                    values.iter().enumerate().filter_map(|(slot, value)| (value & SELF != 0).then_some(slot)).collect();
                if !slots.is_empty() {
                    found.push(Use { name: name_key(call.name), labels: call.labels().collect(), slots });
                }
            } else if (values.iter().any(|&value| value != 0) || is_local_function(file, &call))
                && let Some(callee) = self.callee(frame, &call, &values, receiver)
            {
                self.notifications(&callee, walk, found);
            }
        }
        walk.active.pop();
    }

    fn retention(&self, frame: &Frame<'_>, walk: &mut Walk) -> Retention {
        if !walk.enter(frame) {
            return Retention::Unknown;
        }
        let result = self.retention_in(frame, walk);
        walk.active.pop();
        result
    }

    fn retention_in(&self, frame: &Frame<'_>, walk: &mut Walk) -> Retention {
        let file = frame.file;
        let syntax = &file.syntax;
        let mut stored = syntax.of_kind_within(NodeKind::SequenceExpr, frame.root).any(|node| {
            let Some([target, operator, value]) = syntax.children(node).exact() else { return false };
            syntax.kind(operator) == NodeKind::AssignmentExpr
                && frame.in_body(node)
                && retained_target(frame, target)
                && self.value(frame, value, walk, 0) != 0
        });
        let mut unknown = false;
        for node in syntax.of_kind_within(NodeKind::FunctionCallExpr, frame.root) {
            if !frame.in_body(node) {
                continue;
            }
            let Some(call) = call(file, node) else { continue };
            if call.receiver.is_some_and(|base| self.value(frame, base, walk, 0) != 0) {
                return Retention::Unknown;
            }
            let values: Vec<_> = call.arguments.iter().map(|arg| self.value(frame, arg.node, walk, 0)).collect();
            if (values.iter().all(|&value| value == 0) && !is_local_function(file, &call))
                || self.constructor(frame, &call).is_some()
            {
                continue;
            }
            let retention = self.callee(frame, &call, &values, 0).map(|callee| self.retention(&callee, walk));
            match retention {
                Some(Retention::Stored) => stored = true,
                Some(Retention::Unused) => {}
                None if matches!(call.name, "append" | "insert")
                    && values.first().is_some_and(|&value| value != 0)
                    && call.receiver.is_some_and(|base| retained_target(frame, base)) =>
                {
                    stored = true;
                }
                Some(Retention::Unknown) | None => unknown = true,
            }
        }
        if stored && !unknown {
            Retention::Stored
        } else if unknown
            || syntax
                .of_kind_within(NodeKind::DeclReferenceExpr, frame.root)
                .any(|node| frame.in_body(node) && self.value(frame, node, walk, 0) != 0)
        {
            Retention::Unknown
        } else {
            Retention::Unused
        }
    }

    fn value(&self, frame: &Frame<'_>, node: usize, walk: &mut Walk, depth: u32) -> Value {
        if depth >= MAX_FLOW_DEPTH {
            return 0;
        }
        let file = frame.file;
        let syntax = &file.syntax;
        let parts = syntax.children(node);
        let read = |part, walk: &mut Walk| self.value(frame, part, walk, depth + 1);
        match syntax.kind(node) {
            NodeKind::DeclReferenceExpr => {
                self.read(frame, unquoted(node_text(file, node).trim()), node, walk, depth + 1)
            }
            NodeKind::MemberAccessExpr => {
                if self.property.is_some()
                    && code_slice(file, node).last().map(|&token| unquoted(file.code_text(token))) == self.property
                    && member_base(file, node).is_some_and(|base| read(base, walk) & SELF != 0)
                {
                    DELEGATE
                } else {
                    0
                }
            }
            NodeKind::OptionalChainingExpr
            | NodeKind::ForceUnwrapExpr
            | NodeKind::AwaitExpr
            | NodeKind::TryExpr
            | NodeKind::LabeledExpr => parts.last().map_or(0, |part| read(part, walk)),
            NodeKind::TupleExpr if parts.len() == 1 => read(parts.at(0), walk),
            NodeKind::CollectionExpr => parts.into_iter().fold(0, |values, part| values | read(part, walk)) << ELEMENT,
            NodeKind::DictionaryElement => parts.last().map_or(0, |part| read(part, walk)),
            NodeKind::SubscriptCallExpr => parts.first().map_or(0, |part| read(part, walk) >> ELEMENT),
            NodeKind::SequenceExpr if matches!(parts.exact(), Some([_, cast, _]) if syntax.kind(cast) == NodeKind::AsExpr) => {
                read(parts.at(0), walk)
            }
            NodeKind::FunctionCallExpr if self.property.is_none() => {
                let Some(call) = call(file, node) else { return 0 };
                let Some(ty) = self.constructor(frame, &call) else { return 0 };
                let values: Vec<_> = call.arguments.iter().map(|arg| read(arg.node, walk)).collect();
                if values.iter().all(|&value| value == 0) {
                    return 0;
                }
                let init = name_key("init");
                let stores = if let Some(callee) = self.resolve(ty, init, &call, &values, 0) {
                    self.retention(&callee, walk) == Retention::Stored
                } else {
                    !self.flow.bodies(ty).any(|body| body.location.name == init)
                        && self.flow.index.flow_memberwise(ty, call.labels())
                };
                if stores { ARGUMENT } else { 0 }
            }
            _ => 0,
        }
    }

    fn read(&self, frame: &Frame<'_>, name: &str, at: usize, walk: &mut Walk, depth: u32) -> Value {
        if depth >= MAX_FLOW_DEPTH {
            return 0;
        }
        match local(frame.file, at, name) {
            Local::Free if name == "self" => frame.self_value,
            Local::Free if self.property == Some(name) && frame.self_value & SELF != 0 => DELEGATE,
            Local::ReadAt(site) => self.read(frame, name, site, walk, depth + 1),
            Local::Binding { value: Some(value), .. } => self.value(frame, value, walk, depth + 1),
            Local::Parameter(node) => frame.inputs.iter().find(|&&(key, _)| key == node).map_or(0, |&(_, value)| value),
            Local::Element(sequence) => self.value(frame, sequence, walk, depth + 1) >> ELEMENT,
            _ => 0,
        }
    }

    fn constructor(&self, frame: &Frame<'_>, call: &Call<'_>) -> Option<u64> {
        if call.receiver.is_none() && !matches!(local(frame.file, call.callee, call.name), Local::Free) {
            return None;
        }
        written_type(node_text(frame.file, call.callee)).filter(|&ty| self.flow.index.flow_type(ty))
    }

    fn receiver_type(&self, frame: &Frame<'_>, node: usize, depth: u32) -> Option<u64> {
        if depth >= MAX_FLOW_DEPTH {
            return None;
        }
        let file = frame.file;
        match file.syntax.kind(node) {
            NodeKind::DeclReferenceExpr => {
                let name = bare(node_text(file, node).trim());
                match local(file, node, name) {
                    Local::Free if matches!(name, "self" | "Self") => Some(frame.owner),
                    Local::Free => self.flow.index.flow_member_type(frame.owner, name).or_else(|| {
                        let key = qualified_key(name);
                        self.flow.index.flow_type(key).then_some(key)
                    }),
                    Local::Binding { annotation, value } => annotation
                        .and_then(|ty| written_type(node_text(file, ty)))
                        .or_else(|| self.receiver_type(frame, value?, depth + 1)),
                    Local::Parameter(parameter) => parameters(file, frame.root)
                        .find(|param| param.node == parameter)
                        .and_then(|param| written_type(param.ty)),
                    Local::ReadAt(_) if name == "self" => Some(frame.owner),
                    _ => None,
                }
            }
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
                self.receiver_type(frame, file.syntax.children(node).first()?, depth + 1)
            }
            NodeKind::FunctionCallExpr => self.constructor(frame, &call(file, node)?),
            NodeKind::MemberAccessExpr => {
                let owner = self.receiver_type(frame, member_base(file, node)?, depth + 1)?;
                self.flow.index.flow_member_type(owner, accessed_member(file, node)?)
            }
            _ => None,
        }
    }

    fn callee<'a>(
        &'a self,
        frame: &Frame<'a>,
        call: &Call<'_>,
        values: &[Value],
        receiver: Value,
    ) -> Option<Frame<'a>> {
        let name = name_key(call.name);
        if let Some(base) = call.receiver {
            let owner = self.receiver_type(frame, base, 0)?;
            return self.resolve(owner, name, call, values, receiver);
        }
        match local(frame.file, call.callee, call.name) {
            Local::Function(root) => {
                let params: Vec<_> = parameters(frame.file, root).collect();
                let slots = argument_slots(&params, call.labels())?;
                let mut inputs = frame.inputs.clone();
                inputs.extend(slots.into_iter().zip(values).map(|(slot, &value)| (params[slot].node, value)));
                Some(Frame { file: frame.file, root, owner: frame.owner, self_value: frame.self_value, inputs })
            }
            Local::Free => {
                if let Some(ty) = self.constructor(frame, call) {
                    self.resolve(ty, name_key("init"), call, values, 0)
                } else {
                    self.resolve(frame.owner, name, call, values, receiver)
                        .or_else(|| self.resolve(0, name, call, values, 0))
                }
            }
            _ => None,
        }
    }

    fn resolve(&self, owner: u64, name: u64, call: &Call<'_>, values: &[Value], receiver: Value) -> Option<Frame<'_>> {
        let mut matches =
            self.flow.bodies(owner).filter(|body| body.location.name == name && !body.location.requirement).filter_map(
                |body| {
                    let mut frame = body.frame();
                    let params: Vec<_> = parameters(frame.file, frame.root).collect();
                    let slots = argument_slots(&params, call.labels())?;
                    frame.self_value = if body.location.instance { receiver } else { 0 };
                    frame.inputs.extend(slots.into_iter().zip(values).map(|(slot, &value)| (params[slot].node, value)));
                    Some(frame)
                },
            );
        let frame = matches.next()?;
        matches.next().is_none().then_some(frame)
    }
}

fn retained_target(frame: &Frame<'_>, node: usize) -> bool {
    let file = frame.file;
    match file.syntax.kind(node) {
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, node).trim());
            frame.owner != 0 && !matches!(name, "self" | "super") && matches!(local(file, node, name), Local::Free)
        }
        NodeKind::MemberAccessExpr => member_base(file, node).is_some(),
        NodeKind::SubscriptCallExpr | NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
            file.syntax.children(node).first().is_some_and(|base| retained_target(frame, base))
        }
        _ => false,
    }
}

pub(crate) fn delegate_call<'a>(
    index: &Index,
    sources: &[FlowSource],
    candidates: impl ExactSizeIterator<Item = &'a DelegateUse<'a>>,
) -> Vec<DelegateUses> {
    if candidates.len() == 0 {
        return Vec::new();
    }
    // Root bodies are selected by owner and property spelling. Cache parsed bodies
    // and the retention decision for each requirement parameter reached from a root.
    let flow = Flow::new(index, sources);
    let mut registrations = std::collections::HashMap::new();
    candidates.map(|candidate| flow.delegate_uses(candidate, &mut registrations)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_slots_account_for_defaults_and_trailing_closures() {
        let file = SourceFile::parse(
            "Example.swift",
            "func register(_ owner: Owner, retries: Int = 0, completion: () -> Void) {}
             register(self) {}
             register(self, retries: 2) {}"
                .to_owned(),
        );
        let function = file.syntax.of_kind(NodeKind::Decl(PortKind::Func)).next().unwrap();
        let parameters: Vec<_> = parameters(&file, function).collect();
        let slots: Vec<_> = file
            .syntax
            .of_kind(NodeKind::FunctionCallExpr)
            .filter_map(|node| call(&file, node))
            .map(|call| argument_slots(&parameters, call.labels()).unwrap())
            .collect();
        assert_eq!(slots, [vec![0, 2], vec![0, 1, 2]]);
    }
}
