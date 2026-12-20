use super::control_flow::has_comment_between;
use super::nodes::{accessed_member, bare, node_range, node_text, reassigned, unquoted};
use super::{qualified_name, report_name, stored_members, strings};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{Children, Context, Decl, DeclKind, NodeKind, SourceFile};
use std::collections::{HashMap, HashSet};

fn code_texts(file: &SourceFile, start: usize, end: usize) -> impl Iterator<Item = &str> {
    let first = file.code.partition_point(|&index| file.code_token(index).start() < start);
    file.code[first..]
        .iter()
        .take_while(move |&&index| file.code_token(index).end() <= end)
        .map(move |&index| file.code_text(index))
}

fn same_code(file: &SourceFile, left: (usize, usize), right: (usize, usize)) -> bool {
    let mut left = code_texts(file, left.0, left.1);
    let Some(first) = left.next() else { return false };
    let mut right = code_texts(file, right.0, right.1);
    right.next() == Some(first) && left.eq(right)
}

#[expect(
    clippy::disallowed_methods,
    reason = "`Swift.` qualifies a name with the standard library's module, which names the same type"
)]
pub(super) fn inherited_names(inherits: &str) -> impl Iterator<Item = &str> {
    inherits
        .split([',', '&'])
        .filter_map(|item| {
            crate::module::without_isolation(item.trim().trim_start_matches("@retroactive").trim_start())
                .split_whitespace()
                .next()
        })
        .map(|name| name.strip_prefix("Swift.").unwrap_or(name))
}

fn describing_types(file: &SourceFile) -> HashSet<String> {
    let declared: HashSet<String> = (0..file.decls.len())
        .filter(|&index| file.decls[index].name.is_some() && file.decls[index].kind != DeclKind::Extension)
        .map(|index| qualified_name(file, index))
        .collect();
    let resolved = |scope: &str, written: &str| {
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
    let mut inheritors: HashMap<String, Vec<String>> = HashMap::new();
    let mut pending = Vec::new();
    for (index, decl) in file.decls.iter().enumerate() {
        let Some(inherits) = decl.inherits.as_deref() else { continue };
        if !matches!(
            decl.kind,
            DeclKind::Struct
                | DeclKind::Enum
                | DeclKind::Class
                | DeclKind::Actor
                | DeclKind::Extension
                | DeclKind::Protocol
        ) || decl.name.is_none()
        {
            continue;
        }
        let name = qualified_name(file, index);
        for inherited in inherited_names(inherits) {
            if matches!(
                inherited,
                "CustomStringConvertible" | "CustomDebugStringConvertible" | "LosslessStringConvertible"
            ) {
                pending.push(name.clone());
            } else {
                inheritors.entry(resolved(&name, inherited)).or_default().push(name.clone());
            }
        }
    }
    let mut described = HashSet::new();
    while let Some(name) = pending.pop() {
        if let Some(children) = inheritors.get(name.as_str()) {
            pending.extend(children.iter().filter(|child| !described.contains(*child)).cloned());
        }
        described.insert(name);
    }
    described
}

const DESCRIBING: [&str; 3] = ["CustomStringConvertible", "CustomDebugStringConvertible", "LosslessStringConvertible"];

fn describing_owner(
    file: &SourceFile,
    offset: usize,
    described: &mut Option<HashSet<String>>,
) -> Option<(bool, String)> {
    let owner = super::lint::enclosing_decl(file, offset).and_then(|decl| decl.parent)?;
    if !matches!(
        file.decls[owner].kind,
        DeclKind::Struct | DeclKind::Enum | DeclKind::Class | DeclKind::Actor | DeclKind::Extension
    ) {
        return None;
    }
    let name = qualified_name(file, owner);
    Some((described.get_or_insert_with(|| describing_types(file)).contains(&name), name))
}

fn report_describing(reporter: &mut Reporter, start: usize, end: usize, message: String, owner: (bool, String)) {
    reporter.report(start, end, message);
    let (in_file, name) = owner;
    if !in_file {
        let conforms = DESCRIBING
            .iter()
            .map(|protocol| Query::Conforms(name.clone(), (*protocol).to_string()))
            .reduce(|first, second| Query::Either(Box::new(first), Box::new(second)));
        if let Some(conforms) = conforms {
            reporter.unless(Query::Not(Box::new(conforms)));
        }
    }
}

fn is_equality(file: &SourceFile, index: usize) -> bool {
    let decl = &file.decls[index];
    decl.kind == DeclKind::Func && decl.is_static() && decl.name.as_deref() == Some("==")
}

fn defines_hash(file: &SourceFile, index: usize) -> bool {
    file.decls[index].children.iter().map(|&child| &file.decls[child]).any(|member| {
        (member.kind == DeclKind::Func && member.name.as_deref() == Some("hash"))
            || (member.kind == DeclKind::Var && member.name.as_deref() == Some("hashValue"))
    })
}

struct TypeDecls {
    named: HashMap<String, Vec<usize>>,
    aliased: HashMap<String, Vec<usize>>,
}

impl TypeDecls {
    fn of(file: &SourceFile) -> Self {
        let mut named: HashMap<String, Vec<usize>> = HashMap::new();
        let mut targets: HashMap<&str, Vec<&str>> = HashMap::new();
        for (index, decl) in file.decls.iter().enumerate() {
            match decl.kind {
                DeclKind::Struct | DeclKind::Enum | DeclKind::Extension | DeclKind::Class | DeclKind::Actor => {
                    named.entry(qualified_name(file, index)).or_default().push(index);
                }
                DeclKind::Typealias => {
                    let Some(alias) = decl.name.as_deref() else { continue };
                    let mut value = file
                        .code_between(decl.first, decl.last)
                        .skip_while(|&token| file.token_text(token) != "=")
                        .skip(1)
                        .map(|token| file.token_text(token));
                    if let (Some(target), None) = (value.next(), value.next()) {
                        targets.entry(alias).or_default().push(target);
                    }
                }
                _ => {}
            }
        }
        let mut aliased: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, decl) in file.decls.iter().enumerate() {
            if decl.kind != DeclKind::Extension {
                continue;
            }
            let Some(aliases) = decl.name.as_deref().and_then(|name| targets.get(name)) else { continue };
            for &target in aliases {
                aliased.entry(target.to_string()).or_default().push(index);
            }
        }
        Self { named, aliased }
    }
}

fn lacks_hash(file: &SourceFile, types: &TypeDecls, name: &str) -> Option<Option<usize>> {
    let mut candidates: Vec<usize> =
        [types.named.get(name), types.aliased.get(name)].into_iter().flatten().flatten().copied().collect();
    candidates.sort_unstable();
    candidates.dedup();
    let mut declared = None;
    for index in candidates {
        let candidate = &file.decls[index];
        match candidate.kind {
            DeclKind::Struct | DeclKind::Enum => declared = Some(index),
            DeclKind::Class | DeclKind::Actor => return None,
            _ => {}
        }
        if defines_hash(file, index) {
            return None;
        }
    }
    Some(declared)
}

pub(crate) struct TypeShape<'a> {
    pub(crate) stored: Vec<&'a str>,
    pub(crate) types: Vec<Option<&'a str>>,
    pub(crate) forwards: Vec<(&'a str, &'a str)>,
    pub(crate) cases: Vec<(&'a str, bool)>,
}

pub(crate) fn type_shape(file: &SourceFile, index: usize) -> Option<TypeShape<'_>> {
    let decl = &file.decls[index];
    match decl.kind {
        DeclKind::Struct => {
            let named: Vec<&Decl> =
                stored_members(file, decl).into_iter().filter(|member| member.name.is_some()).collect();
            let stored = named.iter().filter_map(|member| member.name.as_deref()).collect();
            let types = named.iter().map(|member| member.type_annotation.as_deref().and_then(compared_type)).collect();
            let forwards = decl
                .children
                .iter()
                .map(|&child| &file.decls[child])
                .filter(|member| member.computed && member.kind == DeclKind::Var)
                .filter_map(|member| {
                    let name = member.name.as_deref()?;
                    Some((name, forwarded_member(file, decl, name)?))
                })
                .collect();
            Some(TypeShape { stored, types, forwards, cases: Vec::new() })
        }
        DeclKind::Enum => {
            let node = decl_node(file, decl, PortKind::Enum)?;
            let syntax = &file.syntax;
            let cases = syntax
                .of_kind_within(NodeKind::EnumCaseElement, node)
                .filter_map(|element| {
                    let head = node_text(file, element)
                        .split(|c: char| matches!(c, '(' | '=' | ',') || c.is_whitespace())
                        .next()?;
                    let payload =
                        syntax.children(element).into_iter().any(|part| syntax.kind(part) == NodeKind::ParameterClause);
                    Some((unquoted(head), payload))
                })
                .collect();
            Some(TypeShape { stored: Vec::new(), types: Vec::new(), forwards: Vec::new(), cases })
        }
        _ => None,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "`?`, `!` and `Optional<...>` are the Swift spellings of an optional type"
)]
fn compared_type(written: &str) -> Option<&str> {
    let mut written = written.trim();
    loop {
        if let Some(inner) = written.strip_suffix('?').or_else(|| written.strip_suffix('!')) {
            written = inner.trim_end();
        } else if let Some(inner) = ["Optional<", "Swift.Optional<"]
            .iter()
            .find_map(|wrapper| written.strip_prefix(wrapper))
            .and_then(|rest| rest.strip_suffix('>'))
        {
            written = inner.trim();
        } else {
            break;
        }
    }
    let base = written.split('<').next()?.trim();
    (!base.is_empty() && base.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')).then_some(base)
}

fn compared_names<'a>(file: &'a SourceFile, equality: &Decl) -> (Vec<&'a str>, Vec<&'a str>) {
    let Some(function) = decl_node(file, equality, PortKind::Func) else { return (Vec::new(), Vec::new()) };
    let syntax = &file.syntax;
    let mut compared = Vec::new();
    let mut by_is_equal = Vec::new();
    for sequence in syntax.of_kind_within(NodeKind::SequenceExpr, function) {
        let parts = syntax.children(sequence);
        for conjunct in
            parts.split(|part| syntax.kind(part) == NodeKind::BinaryOperatorExpr && node_text(file, part) == "&&")
        {
            if let Some([left, operator, right]) = conjunct.exact()
                && matches!(node_text(file, operator), "==" | "===")
            {
                note_compared(file, left, right, &mut compared);
            } else if let Some([call]) = conjunct.exact()
                && let Some((left, right)) = is_equal_operands(file, call)
            {
                note_compared(file, left, right, &mut by_is_equal);
            }
        }
    }
    (compared, by_is_equal)
}

fn tuple_element(file: &SourceFile, element: usize) -> Option<usize> {
    let syntax = &file.syntax;
    if syntax.kind(element) != NodeKind::LabeledExpr {
        return Some(element);
    }
    let [value] = syntax.children(element).exact()?;
    Some(value)
}

fn member_of_reference(file: &SourceFile, node: usize) -> Option<&str> {
    let syntax = &file.syntax;
    if syntax.kind(node) != NodeKind::MemberAccessExpr {
        return None;
    }
    let base = syntax.children(node).first()?;
    if syntax.kind(base) != NodeKind::DeclReferenceExpr {
        return None;
    }
    node_text(file, node).rsplit('.').next().map(|member| unquoted(member.trim()))
}

fn note_compared<'a>(file: &'a SourceFile, left: usize, right: usize, compared: &mut Vec<&'a str>) {
    let syntax = &file.syntax;
    if let (Some(a), Some(b)) = (member_of_reference(file, left), member_of_reference(file, right)) {
        if a == b {
            compared.push(a);
        }
        return;
    }
    if syntax.kind(left) == NodeKind::TupleExpr && syntax.kind(right) == NodeKind::TupleExpr {
        let (lefts, rights) = (syntax.children(left), syntax.children(right));
        if lefts.len() == rights.len() {
            for (a, b) in lefts.iter().zip(rights.iter()) {
                if let (Some(a), Some(b)) = (tuple_element(file, a), tuple_element(file, b)) {
                    note_compared(file, a, b, compared);
                }
            }
        }
    }
}

fn compares_every_stored_property(file: &SourceFile, owner: usize, equality: &Decl) -> bool {
    let members = stored_members(file, &file.decls[owner]);
    if file.decls[owner].kind != DeclKind::Struct || members.is_empty() {
        return false;
    }
    if decl_node(file, equality, PortKind::Func).is_none() {
        return false;
    }
    let (compared, _) = compared_names(file, equality);
    let mut covered = compared.clone();
    covered.extend(compared.iter().filter_map(|&name| forwarded_member(file, &file.decls[owner], name)));
    members.iter().all(|member| member.name.as_deref().is_some_and(|name| covered.contains(&name)))
}

fn is_equal_operands(file: &SourceFile, call: usize) -> Option<(usize, usize)> {
    let syntax = &file.syntax;
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let [callee, arguments] = syntax.children(call).exact()?;
    if syntax.kind(callee) != NodeKind::MemberAccessExpr || syntax.kind(arguments) != NodeKind::ArgumentList {
        return None;
    }
    let [receiver] = syntax.children(callee).exact()?;
    let [argument] = syntax.children(arguments).exact()?;
    (node_text(file, callee).rsplit('.').next()?.trim() == "isEqual").then_some(())?;
    Some((receiver, tuple_element(file, argument)?))
}

fn forwarded_member<'a>(file: &'a SourceFile, owner: &Decl, computed: &str) -> Option<&'a str> {
    let property =
        owner.children.iter().map(|&child| &file.decls[child]).find(|member| {
            member.computed && member.kind == DeclKind::Var && member.name.as_deref() == Some(computed)
        })?;
    let (open, close) = property.body?;
    let mut tokens = (open + 1..close).filter(|&index| !file.tokens[index].is_comment());
    let first = tokens.next()?;
    let first = if file.token_text(first) == "return" { tokens.next()? } else { first };
    let name = if file.token_text(first) == "self" {
        (file.token_text(tokens.next()?) == ".").then_some(())?;
        tokens.next()?
    } else {
        first
    };
    tokens.next().is_none().then(|| bare(file.token_text(name)))
}

fn only_statement(file: &SourceFile, statements: Children<'_>) -> Option<usize> {
    let syntax = &file.syntax;
    let [statement] = statements.exact()?;
    if syntax.kind(statement) == NodeKind::ReturnStmt {
        let [value] = syntax.children(statement).exact()?;
        return Some(value);
    }
    Some(statement)
}

fn is_boolean(file: &SourceFile, node: usize, value: &str) -> bool {
    file.syntax.kind(node) == NodeKind::BooleanLiteralExpr && node_text(file, node) == value
}

fn has_payload(file: &SourceFile, owner: usize, member: &str) -> Option<bool> {
    let syntax = &file.syntax;
    let name = member.rsplit('.').next()?.trim();
    syntax.of_kind_within(NodeKind::EnumCaseElement, owner).find_map(|element| {
        let head =
            node_text(file, element).split(|c: char| matches!(c, '(' | '=' | ',') || c.is_whitespace()).next()?;
        (unquoted(head) == name)
            .then(|| syntax.children(element).into_iter().any(|part| syntax.kind(part) == NodeKind::ParameterClause))
    })
}

fn case_side<'a>(
    file: &'a SourceFile,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
    element: usize,
    bindings: &mut Vec<&'a str>,
) -> Option<&'a str> {
    let syntax = &file.syntax;
    let [inner] = syntax.children(element).exact()?;
    match syntax.kind(inner) {
        NodeKind::MemberAccessExpr => {
            let member = node_text(file, inner);
            (payload(member) == Some(false)).then_some(member)
        }
        NodeKind::FunctionCallExpr => {
            let [callee, arguments] = syntax.children(inner).exact()?;
            if syntax.kind(callee) != NodeKind::MemberAccessExpr || syntax.kind(arguments) != NodeKind::ArgumentList {
                return None;
            }
            for argument in syntax.children(arguments) {
                let name = syntax
                    .of_kind_within(NodeKind::DeclReferenceExpr, argument)
                    .last()
                    .map(|reference| node_text(file, reference))?;
                bindings.push(name);
            }
            Some(node_text(file, callee))
        }
        _ => None,
    }
}

fn compared_bindings(file: &SourceFile, value: usize, left: &[&str], right: &[&str]) -> Option<u64> {
    let syntax = &file.syntax;
    if syntax.kind(value) != NodeKind::SequenceExpr || left.len() > 64 {
        return None;
    }
    let parts = syntax.children(value);
    let mut compared = 0u64;
    for comparison in
        parts.split(|part| syntax.kind(part) == NodeKind::BinaryOperatorExpr && node_text(file, part) == "&&")
    {
        let [a, operator, b] = comparison.exact()?;
        if node_text(file, operator) != "=="
            || syntax.kind(a) != NodeKind::DeclReferenceExpr
            || syntax.kind(b) != NodeKind::DeclReferenceExpr
        {
            return None;
        }
        let (a, b) = (node_text(file, a), node_text(file, b));
        let position = left.iter().zip(right).position(|(&l, &r)| (a, b) == (l, r) || (b, a) == (l, r))?;
        compared |= 1 << position;
    }
    Some(compared)
}

fn compares_bindings(file: &SourceFile, value: usize, left: &[&str], right: &[&str]) -> bool {
    if left.is_empty() {
        return is_boolean(file, value, "true");
    }
    compared_bindings(file, value, left, right).is_some_and(|compared| compared.count_ones() as usize == left.len())
}

fn compares_in_conditions(
    file: &SourceFile,
    conditions: &[usize],
    value: usize,
    left: &[&str],
    right: &[&str],
) -> bool {
    let syntax = &file.syntax;
    if left.is_empty() || !is_boolean(file, value, "true") {
        return false;
    }
    let mut compared = 0u64;
    for &condition in conditions {
        let Some([expression]) = syntax.children(condition).exact() else { return false };
        let Some(bits) = compared_bindings(file, expression, left, right) else { return false };
        compared |= bits;
    }
    compared.count_ones() as usize == left.len()
}

fn decl_node(file: &SourceFile, decl: &Decl, kind: PortKind) -> Option<usize> {
    let start = file.decl_start(decl);
    file.syntax.of_kind(NodeKind::Decl(kind)).find(|&node| file.syntax.nodes[node].start as usize == start)
}

fn compares_like_synthesized(file: &SourceFile, owner: &Decl, equality: &Decl) -> bool {
    let Some(owner) = decl_node(file, owner, PortKind::Enum) else { return false };
    compares_cases(file, equality, &mut |member| has_payload(file, owner, member))
}

fn compares_cases<'a>(file: &'a SourceFile, equality: &Decl, payload: &mut dyn FnMut(&'a str) -> Option<bool>) -> bool {
    let syntax = &file.syntax;
    let Some(function) = decl_node(file, equality, PortKind::Func) else { return false };
    let Some(body) = syntax.children(function).into_iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock)
    else {
        return false;
    };
    let statements = syntax.children(body);
    let Some(switch) = only_statement(file, statements).filter(|&node| syntax.kind(node) == NodeKind::SwitchExpr)
    else {
        return compares_chain(file, function, statements, &Side::Both, payload);
    };
    compares_switch(file, switch, payload) || compares_subject_switch(file, function, switch, payload)
}

enum Side<'a> {
    Both,
    Against { parameter: usize, case: &'a str, bindings: Vec<&'a str> },
}

fn compares_subject_switch<'a>(
    file: &'a SourceFile,
    function: usize,
    switch: usize,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(switch);
    let Some((subject, cases)) = parts.split_first() else { return false };
    let Some(parameter) = parameter_subject(file, function, subject) else { return false };
    let mut paired = false;
    for case in cases {
        let items = syntax.children(case);
        let Some((label, statements)) = items.split_first() else { return false };
        if syntax.kind(case) != NodeKind::SwitchCase || syntax.kind(label) != NodeKind::SwitchCaseLabel {
            return false;
        }
        let patterns = syntax.children(label);
        let Some([pattern]) = patterns.exact() else {
            if patterns.is_empty()
                && only_statement(file, statements).is_some_and(|value| is_boolean(file, value, "false"))
            {
                continue;
            }
            return false;
        };
        if !matches!(syntax.kind(pattern), NodeKind::ExpressionPattern | NodeKind::ValueBindingPattern) {
            return false;
        }
        let mut bindings = Vec::new();
        let Some(case) = pattern_side(file, payload, pattern, &mut bindings) else { return false };
        if !compares_chain(file, function, statements, &Side::Against { parameter, case, bindings }, payload) {
            return false;
        }
        paired = true;
    }
    paired
}

fn pattern_side<'a>(
    file: &'a SourceFile,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
    pattern: usize,
    bindings: &mut Vec<&'a str>,
) -> Option<&'a str> {
    let syntax = &file.syntax;
    let pattern =
        if syntax.kind(pattern) == NodeKind::ValueBindingPattern { syntax.children(pattern).first()? } else { pattern };
    (syntax.kind(pattern) == NodeKind::ExpressionPattern).then_some(())?;
    case_side(file, payload, pattern, bindings)
}

fn parameter_subject(file: &SourceFile, function: usize, subject: usize) -> Option<usize> {
    let syntax = &file.syntax;
    if syntax.kind(subject) != NodeKind::DeclReferenceExpr {
        return None;
    }
    let parameter = file.bindings().parameter_of(node_text(file, subject), syntax.nodes[subject].start as usize)?;
    syntax.ancestors(parameter).any(|ancestor| ancestor == function).then_some(parameter)
}

fn matched_case<'a>(
    file: &'a SourceFile,
    function: usize,
    condition: usize,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
    bindings: &mut Vec<&'a str>,
) -> Option<(&'a str, usize)> {
    let syntax = &file.syntax;
    if syntax.kind(condition) != NodeKind::ConditionElement {
        return None;
    }
    let [pattern, subject] = syntax.children(condition).exact()?;
    let case = pattern_side(file, payload, pattern, bindings)?;
    Some((case, parameter_subject(file, function, subject)?))
}

fn matched_pair<'a>(
    file: &'a SourceFile,
    function: usize,
    conditions: &[usize],
    side: &Side<'a>,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
) -> Option<(Vec<&'a str>, Vec<&'a str>, usize)> {
    match side {
        Side::Both => {
            let [first, second, ..] = conditions[..] else { return None };
            let (mut left, mut right) = (Vec::new(), Vec::new());
            let (a, first) = matched_case(file, function, first, payload, &mut left)?;
            let (b, second) = matched_case(file, function, second, payload, &mut right)?;
            (a == b && first != second && left.len() == right.len()).then_some((left, right, 2))
        }
        Side::Against { parameter, case, bindings } => {
            let &first = conditions.first()?;
            let mut right = Vec::new();
            let (other, subject) = matched_case(file, function, first, payload, &mut right)?;
            (other == *case && subject != *parameter && bindings.len() == right.len())
                .then(|| (bindings.clone(), right, 1))
        }
    }
}

fn compares_branch<'a>(
    file: &'a SourceFile,
    function: usize,
    conditions: &[usize],
    value: usize,
    side: &Side<'a>,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
) -> bool {
    matched_pair(file, function, conditions, side, payload).is_some_and(|(left, right, matched)| {
        match &conditions[matched..] {
            [] => compares_bindings(file, value, &left, &right),
            rest => compares_in_conditions(file, rest, value, &left, &right),
        }
    })
}

fn then_value(file: &SourceFile, block: usize) -> Option<usize> {
    let syntax = &file.syntax;
    (syntax.kind(block) == NodeKind::CodeBlock).then_some(())?;
    only_statement(file, syntax.children(block))
}

fn returns_false(file: &SourceFile, block: usize) -> bool {
    then_value(file, block).is_some_and(|value| is_boolean(file, value, "false"))
}

fn compares_if_chain<'a>(
    file: &'a SourceFile,
    function: usize,
    node: usize,
    side: &Side<'a>,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
    paired: &mut bool,
) -> Option<bool> {
    let syntax = &file.syntax;
    let parts = syntax.children(node);
    let conditions: Vec<usize> =
        parts.iter().take_while(|&part| syntax.kind(part) == NodeKind::ConditionElement).collect();
    let (body, rest) = parts.slice(conditions.len()..).split_first()?;
    let value = then_value(file, body)?;
    compares_branch(file, function, &conditions, value, side, payload).then_some(())?;
    *paired = true;
    match rest.exact() {
        None if rest.is_empty() => Some(false),
        Some([other]) if syntax.kind(other) == NodeKind::IfExpr => {
            compares_if_chain(file, function, other, side, payload, paired)
        }
        Some([other]) => returns_false(file, other).then_some(true),
        _ => None,
    }
}

fn compares_chain<'a>(
    file: &'a SourceFile,
    function: usize,
    statements: Children<'_>,
    side: &Side<'a>,
    payload: &mut dyn FnMut(&'a str) -> Option<bool>,
) -> bool {
    let syntax = &file.syntax;
    let mut paired = false;
    for (position, statement) in statements.iter().enumerate() {
        let last = position + 1 == statements.len();
        match syntax.kind(statement) {
            NodeKind::IfExpr => match compares_if_chain(file, function, statement, side, payload, &mut paired) {
                Some(true) => return last,
                Some(false) => {}
                None => return false,
            },
            NodeKind::GuardStmt => {
                let parts = syntax.children(statement);
                let conditions: Vec<usize> =
                    parts.iter().take_while(|&part| syntax.kind(part) == NodeKind::ConditionElement).collect();
                let Some([fallback]) = parts.slice(conditions.len()..).exact() else { return false };
                let Some(value) = only_statement(file, statements.slice(position + 1..)) else { return false };
                return returns_false(file, fallback)
                    && compares_branch(file, function, &conditions, value, side, payload);
            }
            NodeKind::ReturnStmt => {
                let Some([value]) = syntax.children(statement).exact() else { return false };
                return last && is_boolean(file, value, "false") && paired;
            }
            _ => return false,
        }
    }
    false
}

fn compares_switch<'a>(file: &'a SourceFile, switch: usize, payload: &mut dyn FnMut(&'a str) -> Option<bool>) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(switch);
    let Some((subject, cases)) = parts.split_first() else { return false };
    if syntax.kind(subject) != NodeKind::TupleExpr || syntax.children(subject).len() != 2 {
        return false;
    }
    let mut paired = false;
    let (mut left_bindings, mut right_bindings) = (Vec::new(), Vec::new());
    for case in cases {
        let items = syntax.children(case);
        let Some((label, statements)) = items.split_first() else { return false };
        if syntax.kind(case) != NodeKind::SwitchCase || syntax.kind(label) != NodeKind::SwitchCaseLabel {
            return false;
        }
        let Some(value) = only_statement(file, statements) else { return false };
        let patterns = syntax.children(label);
        if patterns.is_empty() {
            if !is_boolean(file, value, "false") {
                return false;
            }
            continue;
        }
        for pattern in patterns {
            let Some(tuple) = syntax.of_kind_within(NodeKind::TupleExpr, pattern).last() else { return false };
            let Some([left, right]) = syntax.children(tuple).exact() else { return false };
            left_bindings.clear();
            right_bindings.clear();
            let same_case = case_side(file, payload, left, &mut left_bindings)
                .zip(case_side(file, payload, right, &mut right_bindings))
                .is_some_and(|(a, b)| a == b);
            if !same_case
                || left_bindings.len() != right_bindings.len()
                || !compares_bindings(file, value, &left_bindings, &right_bindings)
            {
                return false;
            }
        }
        paired = true;
    }
    paired
}

pub(super) struct HashableRequiresHash;

impl Norm for HashableRequiresHash {
    norm_meta! {
        id: "hashable-requires-hash",
        scan_needs: crate::module::ScanNeeds::TYPE_SHAPES,
        known_problems: &[
            "An `==` that compares a property through a computed property that is not a plain read of one stored property, such as a `key` computed from two, is reported, which is wrong when the computation is one-to-one: equal keys then make the stored properties equal, and whether a computation is one-to-one cannot be told from its syntax. Suppress the finding with a comment, or compare the stored properties.",
        ],
        group: Lint,
        description: "Write `hash(into:)` next to a hand-written `==` on a `Hashable` struct or enum, so equal values hash alike; an `==` that compares every stored property, or every case with all its values, stays",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let mut types = None;
        for (index, decl) in file.decls.iter().enumerate() {
            if !is_equality(file, index) {
                continue;
            }
            let Some(owner) = decl.parent else { continue };
            if !matches!(file.decls[owner].kind, DeclKind::Struct | DeclKind::Enum | DeclKind::Extension) {
                continue;
            }
            let name = qualified_name(file, owner);
            let types = types.get_or_insert_with(|| TypeDecls::of(file));
            let Some(declared) = lacks_hash(file, types, &name) else { continue };
            let mut elsewhere = Vec::new();
            match declared {
                Some(declared) => {
                    if compares_every_stored_property(file, declared, decl)
                        || file.decls[declared].kind == DeclKind::Enum
                            && compares_like_synthesized(file, &file.decls[declared], decl)
                    {
                        continue;
                    }
                    let (compared, by_is_equal) = compared_names(file, decl);
                    if !by_is_equal.is_empty() {
                        let owned = |names: Vec<&str>| names.into_iter().map(str::to_string).collect();
                        elsewhere.push(Query::ComparesStored(name.clone(), owned(compared), owned(by_is_equal)));
                    }
                }
                None => {
                    let simple = name.rsplit('.').next().unwrap_or(&name).to_string();
                    elsewhere.push(Query::Not(Box::new(Query::ValueType(simple))));
                    let (compared, by_is_equal) = compared_names(file, decl);
                    let owned = |names: Vec<&str>| names.into_iter().map(str::to_string).collect();
                    elsewhere.push(Query::ComparesStored(name.clone(), owned(compared), owned(by_is_equal)));
                    let mut cases = Vec::new();
                    let paired = compares_cases(file, decl, &mut |member| {
                        cases.push(unquoted(member.rsplit('.').next().unwrap_or(member).trim()).to_string());
                        Some(false)
                    });
                    if paired {
                        elsewhere.push(Query::CasesWithoutPayload(name.clone(), cases));
                    }
                }
            }
            report_name(
                reporter,
                file,
                decl,
                format!(
                    "Add `hash(into:)` to `{name}`; without it the hash covers every stored property, so values that are equal by this `==` can hash differently."
                ),
            );
            #[expect(clippy::disallowed_methods, reason = "a `.` in a type name is Swift's qualified-name syntax")]
            let hashable = if name.contains('.') {
                Query::ConformsQualified(name.clone(), "Hashable".to_string())
            } else {
                Query::Conforms(name.clone(), "Hashable".to_string())
            };
            reporter.unless(Query::Not(Box::new(hashable)));
            reporter.unless(Query::HasMember(name.clone(), "hash".to_string()));
            reporter.unless(Query::ConformedMember(name.clone(), "hash".to_string()));
            reporter.unless(Query::AliasMember(name.clone(), "hash".to_string()));
            reporter.unless(Query::HasMember(name, "hashValue".to_string()));
            for query in elsewhere {
                reporter.unless(query);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "protocol Keyed: Hashable { var id: Int { get } }\nextension Keyed { func hash(into hasher: inout Hasher) { hasher.combine(id) } }\nstruct P: Keyed {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}",
                "struct P: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}\ntypealias Alias = P\nextension Alias {\n  func hash(into hasher: inout Hasher) { hasher.combine(id) }\n}",
                "protocol NSObjectProtocol {}\nfinal class Token: NSObjectProtocol {}\nstruct P: Hashable {\n  var id: Token\n  var n: Int\n  static func == (l: P, r: P) -> Bool { l.id.isEqual(r.id) && l.n == r.n }\n}",
                "struct P: Hashable {\n  var id: Int\n  var n: Int\n  var key: Int { id }\n  static func == (l: P, r: P) -> Bool { l.key == r.key && l.n == r.n }\n}",
                "struct P: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n  func hash(into hasher: inout Hasher) { hasher.combine(id) }\n}",
                "struct P: Hashable {\n  var id: Int\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n  var hashValue: Int { id }\n}",
                "struct P: Equatable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}",
                "struct P: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id && l.name == r.name }\n}",
                "struct P: Hashable {\n  var id: Int\n  var name: String\n  var owner: Ref\n  static func == (l: P, r: P) -> Bool {\n    guard l.id == r.id else { return false }\n    return (l.name, l.owner) == (r.name, r.owner)\n  }\n}",
                "struct P: Hashable {\n  var owner: Ref\n  static func == (l: P, r: P) -> Bool { l.owner === r.owner }\n}",
                "struct P: Hashable {\n  var id: Int\n}",
                "struct P: Hashable {\n  var id: Int\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}\nextension P {\n  func hash(into hasher: inout Hasher) { hasher.combine(id) }\n}",
                "final class C: Hashable {\n  static func == (l: C, r: C) -> Bool { l === r }\n}",
                "extension P: Hashable {\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}",
                "enum Mode: Hashable {\n  case once\n  case repeating(Float)\n  static func == (lhs: Mode, rhs: Mode) -> Bool {\n    switch (lhs, rhs) {\n    case (.repeating(let a), .repeating(let b)): a == b\n    case (.once, .once): true\n    default: false\n    }\n  }\n}",
                "enum Pair: Hashable {\n  case none, pair(Int, Int)\n  static func == (l: Pair, r: Pair) -> Bool {\n    switch (l, r) {\n    case let (.pair(a, b), .pair(c, d)): return a == c && d == b\n    case (.none, .none): return true\n    default: return false\n    }\n  }\n}",
                "enum Mode: Hashable {\n  case once\n  case repeating(Float)\n  static func == (l: Mode, r: Mode) -> Bool {\n    if case .repeating(let a) = l, case .repeating(let b) = r { return a == b }\n    if case .once = l, case .once = r { return true }\n    return false\n  }\n}",
                "enum Mode: Hashable {\n  case once\n  case repeating(Float)\n  static func == (l: Mode, r: Mode) -> Bool {\n    if case let .repeating(a) = l, case let .repeating(b) = r {\n      return a == b\n    } else if case .once = l, case .once = r {\n      return true\n    } else {\n      return false\n    }\n  }\n}",
                "enum Single: Hashable {\n  case value(Int, Int)\n  static func == (l: Single, r: Single) -> Bool {\n    guard case .value(let a, let b) = l, case .value(let c, let d) = r else { return false }\n    return a == c && b == d\n  }\n}",
                "enum Mode: Hashable {\n  case once\n  case repeating(Float)\n  static func == (l: Mode, r: Mode) -> Bool {\n    if case .repeating(let a) = l, case .repeating(let b) = r, a == b { return true }\n    if case .once = l, case .once = r { return true }\n    return false\n  }\n}",
                "enum Single: Hashable {\n  case value(Int, Int)\n  static func == (l: Single, r: Single) -> Bool {\n    guard case .value(let a, let b) = l, case .value(let c, let d) = r, a == c, b == d else { return false }\n    return true\n  }\n}",
                "enum Mode: Hashable {\n  case once\n  case repeating(Float)\n  static func == (lhs: Mode, rhs: Mode) -> Bool {\n    switch lhs {\n    case .repeating(let a):\n      if case .repeating(let b) = rhs { return a == b }\n      return false\n    case .once:\n      guard case .once = rhs else { return false }\n      return true\n    }\n  }\n}",
                "enum Mode: Hashable {\n  case once\n  case repeating(Float)\n  static func == (lhs: Mode, rhs: Mode) -> Bool {\n    switch lhs {\n    case let .repeating(a):\n      guard case let .repeating(b) = rhs else { return false }\n      return a == b\n    case .once:\n      if case .once = rhs { return true } else { return false }\n    }\n  }\n}",
            ]),
            invalid: strings(&[
                "struct P: Hashable {\n  var id: Int\n  var n: Int\n  var key: Int { id + n }\n  static func == (l: P, r: P) -> Bool { l.key == r.key && l.n == r.n }\n}",
                "struct P: Hashable {\n  var id: NSObject\n  var n: Int\n  static func == (l: P, r: P) -> Bool { l.id.isEqual(r.id) }\n}",
                "struct P: Equatable {\n  static func == (l: P, r: P) -> Bool { true }\n}\nextension P: Hashable {}",
                "protocol Identified: Hashable {}\nstruct P: Identified {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}",
                "struct P: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}",
                "enum E: Hashable {\n  case a(Int)\n  static func == (l: E, r: E) -> Bool { true }\n}",
                "struct P {\n  var id: Int\n  var name: String\n}\nextension P: Hashable {\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}",
                "struct P: Swift.Hashable, Sendable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}",
                "struct Index: Hashable {\n  var range: Range<Int>\n  static func == (l: Index, r: Index) -> Bool { l.range.lowerBound == r.range.lowerBound }\n}",
                "struct P: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id || l.name == r.name }\n}",
                "struct P: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id && !l.name.isEmpty }\n}",
                "enum Mode: Hashable {\n  case once\n  case repeating(Float)\n  static func == (lhs: Mode, rhs: Mode) -> Bool {\n    switch (lhs, rhs) {\n    case (.repeating, .repeating): true\n    case (.once, .once): true\n    default: false\n    }\n  }\n}",
                "enum Pair: Hashable {\n  case none, pair(Int, Int)\n  static func == (l: Pair, r: Pair) -> Bool {\n    switch (l, r) {\n    case let (.pair(a, _), .pair(c, _)): a == c\n    case (.none, .none): true\n    default: false\n    }\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int), b(Int)\n  static func == (l: Mode, r: Mode) -> Bool {\n    switch (l, r) {\n    case (.a(let x), .b(let y)): x == y\n    default: false\n    }\n  }\n}",
                "enum Pair: Hashable {\n  case pair(Int, Int)\n  static func == (l: Pair, r: Pair) -> Bool {\n    if case .pair(let a, _) = l, case .pair(let c, _) = r { return a == c }\n    return false\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int), b(Int)\n  static func == (l: Mode, r: Mode) -> Bool {\n    if case .a(let x) = l, case .b(let y) = r { return x == y }\n    return false\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int)\n  static func == (l: Mode, r: Mode) -> Bool {\n    if case .a(let x) = l, case .a(let y) = r { return x == y }\n    return true\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int)\n  static func == (l: Mode, r: Mode) -> Bool {\n    if case .a(let x) = l, case .a(let y) = l { return x == y }\n    return false\n  }\n}",
                "enum Pair: Hashable {\n  case pair(Int, Int)\n  static func == (l: Pair, r: Pair) -> Bool {\n    if case .pair(let a, let b) = l, case .pair(let c, let d) = r, a == c { return true }\n    return false\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int)\n  static func == (l: Mode, r: Mode) -> Bool {\n    if case .a(let x) = l, case .a(let y) = r, x == y { return false }\n    return false\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int), b(Int)\n  static func == (lhs: Mode, rhs: Mode) -> Bool {\n    switch lhs {\n    case .a(let x):\n      if case .b(let y) = rhs { return x == y }\n      return false\n    case .b:\n      return false\n    }\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int)\n  static func == (lhs: Mode, rhs: Mode) -> Bool {\n    switch lhs {\n    case .a(let x):\n      if case .a(let y) = lhs { return x == y }\n      return false\n    }\n  }\n}",
                "enum Mode: Hashable {\n  case a(Int)\n  static func == (lhs: Mode, rhs: Mode) -> Bool {\n    switch lhs {\n    case .a(let x):\n      if case .a(let y) = rhs { return x == y }\n      return true\n    }\n  }\n}",
            ]),
            fixed: Vec::new(),
            path: None,
        }
    }
}

fn counted<'a>(file: &'a SourceFile, types: &super::types::Types<'a>, operand: usize) -> Option<&'a str> {
    let syntax = &file.syntax;
    if accessed_member(file, operand) == Some("count") {
        return types.nominal(syntax.children(operand).first()?);
    }
    if syntax.kind(operand) != NodeKind::DeclReferenceExpr {
        return None;
    }
    let start = syntax.nodes[operand].start as usize;
    let name = node_text(file, operand).trim();
    let index = file.bindings().declared_by(name, start)?;
    let decl = &file.decls[index];
    let fixed = match decl.kind {
        DeclKind::Let => true,
        DeclKind::Var => decl.context == Context::CodeBody && !reassigned(file, index, bare(name)),
        _ => false,
    };
    fixed.then_some(())?;
    let (first, last) = decl.value?;
    let (start, end) = (file.tokens[first].start(), file.tokens[last].end());
    let access = syntax.of_kind(NodeKind::MemberAccessExpr).find(|&access| {
        let node = &syntax.nodes[access];
        node.start as usize == start && node.end as usize == end && accessed_member(file, access) == Some("count")
    })?;
    types.nominal(syntax.children(access).first()?)
}

pub(super) struct NoCountMinusOneRange;

impl Norm for NoCountMinusOneRange {
    norm_meta! {
        id: "no-count-minus-one-range",
        group: Lint,
        description: "Do not write `0...(x.count - 1)` on a collection or `stride(..., by: 0)`; both stop the program when the input is empty or zero. The range is reported when the type layer knows the type of `x` and the declarations or the SDK say it conforms to `Collection`",
        example_conformances: &[("Array", "Collection"), ("Dictionary", "Collection"), ("String", "Collection"), ("Set", "Collection")],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let types = super::types::Types::of(file);
        for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
            let parts = syntax.children(sequence);
            if parts.len() < 3
                || syntax.kind(parts.at(0)) != NodeKind::IntegerLiteralExpr
                || syntax.kind(parts.at(1)) != NodeKind::BinaryOperatorExpr
                || node_text(file, parts.at(1)) != "..."
            {
                continue;
            }
            let suffix = parts.slice(2..);
            let (end, receiver) = if let Some([group]) = suffix.exact() {
                if syntax.kind(group) != NodeKind::TupleExpr {
                    continue;
                }
                let inner = syntax.children(group);
                let Some(labeled) = inner.first().filter(|_| inner.len() == 1) else { continue };
                let Some(body) = syntax.children(labeled).first() else { continue };
                let steps = syntax.children(body);
                let Some([operand, operator, one]) = steps.exact() else { continue };
                if syntax.kind(body) != NodeKind::SequenceExpr {
                    continue;
                }
                let Some(receiver) = subtracts_one_from_count(file, &types, [operand, operator, one]) else {
                    continue;
                };
                (node_range(file, group).1, receiver)
            } else if let Some([operand, operator, one]) = suffix.exact() {
                let Some(receiver) = subtracts_one_from_count(file, &types, [operand, operator, one]) else {
                    continue;
                };
                (node_range(file, one).1, receiver)
            } else {
                continue;
            };
            reporter.report(
                node_range(file, parts.at(1)).0,
                end,
                "Iterate `indices` or the elements instead; `0...(count - 1)` stops the program when the collection is empty.",
            );
            reporter.unless(Query::Not(Box::new(Query::Conforms(receiver.to_string(), "Collection".to_string()))));
        }
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some([callee, list]) = parts.exact() else { continue };
            if node_text(file, callee) != "stride" {
                continue;
            }
            for argument in syntax.children(list) {
                let (start, end) = node_range(file, argument);
                if syntax.kind(argument) == NodeKind::LabeledExpr && code_texts(file, start, end).eq(["by", ":", "0"]) {
                    reporter.report(start, end, "Use a step other than zero; `stride` with `by: 0` stops the program.");
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "for i in items.indices {}",
                "for i in 0..<items.count {}",
                "for i in 0...(items.count - 2) {}",
                "for i in 0...(n - 1) {}",
                "let r = 0...items.count",
                "for i in stride(from: 0, to: 10, by: 2) {}",
                "for i in stride(from: 10, to: 0, by: -1) {}",
                "let step = 0\nfor i in stride(from: 0, to: 10, by: step) {}",
                "let r = 0...(items.count - 1 + n)",
                "let ok = a...(b.count - 1)",
                "var n = items.count\nfor i in 0...(n - 1) {}",
                "func f() {\n  var n = items.count\n  n = 3\n  for i in 0...(n - 1) {}\n}",
                "let n = items.first\nfor i in 0...(n - 1) {}",
                "for i in 0...(items.count - 1) { use(items[i]) }",
                "let r = 0...(count - 1)",
                "let range = 1..<4\nfor i in 0...(range.count - 1) {}",
                "struct Tally { var count = 0 }\nlet tally = Tally()\nlet r = 0...(tally.count - 1)",
                "func f(xs: [Int]?) { let r = 0...(xs!.count - 1) }",
            ]),
            invalid: strings(&[
                "let items = [1, 2]\nlet n = items.count\nfor i in 0...(n - 1) {}",
                "func f() {\n  let items: [String] = load()\n  var n = items.count\n  for i in 0...(n - 1) {}\n}",
                "let items: [Int] = load()\nfor i in 0...(items.count - 1) { use(items[i]) }",
                "let table = [\"a\": 1]\nfor i in 0...table.count - 1 {}",
                "for i in 0...([1, 2].count - 1) {}",
                "let r = 0...(\"ab\".count - 1)",
                "func f(xs: [Int]) {\n  for i in 0...(xs.count - 1) {}\n}",
                "let xs: Array<Int> = load()\nlet r = 0...(xs.count - 1)",
                "let tags = Set([1, 2])\nlet r = 0...(tags.count - 1)",
                "struct Ring: Collection {\n  var startIndex: Int { 0 }\n  var endIndex: Int { 0 }\n  subscript(i: Int) -> Int { i }\n  func index(after i: Int) -> Int { i + 1 }\n}\nlet ring = Ring()\nlet r = 0...(ring.count - 1)",
                "for i in stride(from: 0, to: 10, by: 0) {}",
            ]),
            fixed: Vec::new(),
            path: None,
        }
    }
}

fn subtracts_one_from_count<'a>(
    file: &'a SourceFile,
    types: &super::types::Types<'a>,
    [operand, operator, one]: [usize; 3],
) -> Option<&'a str> {
    let syntax = &file.syntax;
    (syntax.kind(operator) == NodeKind::BinaryOperatorExpr
        && node_text(file, operator) == "-"
        && syntax.kind(one) == NodeKind::IntegerLiteralExpr
        && node_text(file, one) == "1")
        .then_some(())?;
    counted(file, types, operand)
}

pub(super) struct RecursiveDescription;

#[expect(clippy::disallowed_methods, reason = "`/*` and `//` open Swift's comments")]
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('/') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(inner) = tail.strip_prefix("/*") {
            rest = inner.find("*/").map_or("", |close| &inner[close + 2..]);
        } else if let Some(inner) = tail.strip_prefix("//") {
            rest = inner.find('\n').map_or("", |close| &inner[close..]);
        } else {
            out.push('/');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out.retain(|c| !c.is_whitespace());
    out
}

fn description_owner(file: &SourceFile, node: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let owner = syntax.ancestors(node).find(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::Decl(_)))?;
    if syntax.kind(owner) != NodeKind::Decl(PortKind::Var) {
        return None;
    }
    let binding = syntax.children(owner).first()?;
    let name = node_text(file, syntax.children(binding).first()?);
    matches!(name, "description" | "debugDescription").then_some(name)
}

impl Norm for RecursiveDescription {
    norm_meta! {
        id: "recursive-description",
        group: Lint,
        description: "Do not print `self` inside the `description` or `debugDescription` of a type the run makes `CustomStringConvertible` or `CustomDebugStringConvertible`, in its own declaration, an extension in any file, a protocol that refines one, or a superclass; it calls the property again without end",
        source: Community,
        severity: Error,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let description_vars: Vec<(usize, &str)> = syntax
            .of_kind(NodeKind::Decl(PortKind::Var))
            .filter_map(|owner| {
                let binding = syntax.children(owner).first()?;
                let name = node_text(file, syntax.children(binding).first()?);
                matches!(name, "description" | "debugDescription").then_some((owner, name))
            })
            .collect();
        if description_vars.is_empty() {
            return Ok(());
        }
        let mut described = None;
        for &(var_decl, name) in &description_vars {
            for interpolation in syntax.of_kind_within(NodeKind::StringInterpolation, var_decl) {
                let (start, end) = node_range(file, interpolation);
                let Some(list) = syntax.children(interpolation).first() else { continue };
                let Some([argument]) = syntax.children(list).exact() else { continue };
                let text = node_text(file, argument).trim();
                #[expect(clippy::disallowed_methods, reason = "`self` is a Swift keyword")]
                if !text.starts_with("self") {
                    continue;
                }
                if description_owner(file, interpolation) != Some(name) {
                    continue;
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "`self` is a Swift keyword and `self.` is member access on it"
                )]
                let recursive = text == "self" || text.strip_prefix("self.").is_some_and(|member| member == name);
                if recursive && let Some(owner) = describing_owner(file, start, &mut described) {
                    let type_name = owner.1.clone();
                    report_describing(
                        reporter,
                        start,
                        end,
                        format!(
                            "Write out the properties instead of printing `self`; this interpolation calls `{name}` again without end."
                        ),
                        owner,
                    );
                    if name == "debugDescription" && text == "self" {
                        reporter.unless(Query::HasMember(type_name, "description".to_string()));
                    }
                }
            }
        }
        for &(var_decl, name) in &description_vars {
            for call in syntax.of_kind_within(NodeKind::FunctionCallExpr, var_decl) {
                let parts = syntax.children(call);
                let Some(callee) = parts.first() else { continue };
                let spelled = |node: usize| without_comments(node_text(file, node));
                let callee_name = spelled(callee);
                #[expect(
                    clippy::disallowed_methods,
                    reason = "`Swift.` qualifies a name with the standard library's module"
                )]
                let base = callee_name.strip_prefix("Swift.").unwrap_or(&callee_name).to_string();
                if !matches!(base.as_str(), "String" | "print" | "debugPrint") {
                    continue;
                }
                let Some(list) = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
                    continue;
                };
                let Some(first) =
                    syntax.children(list).into_iter().find(|&child| syntax.kind(child) == NodeKind::LabeledExpr)
                else {
                    continue;
                };
                let argument = spelled(first);
                let (start, end) = node_range(file, call);
                if description_owner(file, call) != Some(name) {
                    continue;
                }
                let recursive = match (base.as_str(), argument.as_str()) {
                    ("String", "describing:self") => true,
                    ("String", "reflecting:self") | ("debugPrint", "self") => name == "debugDescription",
                    ("print", "self") => name == "description",
                    _ => false,
                };
                let overloadable = callee_name == base && base != "String";
                if recursive
                    && overloadable
                    && file
                        .decls
                        .iter()
                        .any(|decl| decl.kind == DeclKind::Func && decl.name.as_deref() == Some(base.as_str()))
                {
                    continue;
                }
                if recursive && let Some(owner) = describing_owner(file, start, &mut described) {
                    report_describing(
                        reporter,
                        start,
                        end,
                        format!(
                            "Write out the properties instead of printing `self`; this call reaches `{name}` again without end."
                        ),
                        owner,
                    );
                    if overloadable {
                        reporter.unless(Query::Global(base.clone()));
                    }
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct P: CustomStringConvertible {\n  var id: Int\n  var description: String { \"P(\\(id))\" }\n}",
                "struct P: CustomStringConvertible {\n  var id: Int\n  var description: String { \"P(\\(self.id))\" }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { String(describing: type(of: self)) }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { \"\\(type(of: self))\" }\n}",
                "struct P: CustomDebugStringConvertible {\n  var debugDescription: String { \"\\(self.description)\" }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { String(reflecting: self) }\n}",
                "struct P {\n  func render() -> String { \"\\(self)\" }\n}",
                "struct P {\n  var label: String { \"\\(self)\" }\n}",
                "struct P: CustomStringConvertible {\n  var description: String {\n    func inner() -> String { \"\\(self)\" }\n    return \"P\"\n  }\n}",
                "protocol Action {\n  var description: String { get }\n}\nextension Action {\n  var description: String { \"\\(type(of: self)).\\(self)\" }\n}",
                "struct P {\n  var description: String { \"\\(self)\" }\n}",
                "func print(_ value: P) {}\nstruct P: CustomStringConvertible {\n  var description: String {\n    print(self)\n    return \"P\"\n  }\n}",
                "struct P: CustomStringConvertible, CustomDebugStringConvertible {\n  var description: String { \"P\" }\n  var debugDescription: String { \"<\\(self)>\" }\n}",
            ]),
            invalid: strings(&[
                "enum Outer {\n  protocol Shown: CustomStringConvertible {}\n  struct P: Shown {\n    var description: String { \"\\(self)\" }\n  }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { String(describing: /* here */ self) }\n}",
                "struct P: CustomStringConvertible {\n  var description: String {\n    Swift.print(self, terminator: \"\")\n    return \"P\"\n  }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { \"\\(self)\" }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { \"P(\\(self))\" }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { String(describing: self) }\n}",
                "struct P: CustomDebugStringConvertible {\n  var debugDescription: String { String(reflecting: self) }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { \"\\(self.description)\" }\n}",
                "extension P: CustomStringConvertible {\n  var description: String {\n    get { \"<\\(self)>\" }\n  }\n}",
                "struct S {}\nextension S: CustomDebugStringConvertible {\n  var debugDescription: String { \"\\(self)\" }\n}",
                "protocol Action: CustomStringConvertible {}\nextension Action {\n  var description: String { \"\\(self)\" }\n}",
                "protocol Named: CustomStringConvertible {}\nstruct P: Named {\n  var description: String { String(describing: self) }\n}",
                "enum O {\n  struct I {}\n}\nextension O.I: CustomStringConvertible {}\nextension O.I {\n  var description: String { \"\\(self)\" }\n}",
                "struct P: CustomStringConvertible {\n  var description: String { \"<\\(String(describing: self))>\" }\n}",
                "struct P: CustomStringConvertible {\n  var description: String {\n    print(self)\n    return \"P\"\n  }\n}",
            ]),
            fixed: Vec::new(),
            path: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Operand,
    Known(u8),
    Unknown,
}

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's grammar an operator that ends in `=` and is not a comparison is an assignment operator"
)]
fn operator_level(text: &str) -> Option<u8> {
    match text {
        "||" => Some(3),
        "&&" => Some(4),
        "==" | "!=" | "<" | "<=" | ">" | ">=" | "===" | "!==" | "~=" => Some(5),
        "??" => Some(6),
        "..." | "..<" => Some(8),
        "+" | "-" | "&+" | "&-" | "|" | "^" => Some(9),
        "*" | "/" | "%" | "&*" | "&" => Some(10),
        "<<" | ">>" | "&<<" | "&>>" => Some(11),
        _ if text.len() >= 2 && text.ends_with('=') && !text.starts_with(['=', '!', '<', '>']) => Some(1),
        _ => None,
    }
}

fn element_level(file: &SourceFile, element: usize) -> Level {
    match file.syntax.kind(element) {
        NodeKind::BinaryOperatorExpr => operator_level(node_text(file, element)).map_or(Level::Unknown, Level::Known),
        NodeKind::AssignmentExpr => Level::Known(1),
        NodeKind::TernaryExpr => Level::Known(2),
        NodeKind::IsExpr | NodeKind::AsExpr => Level::Known(7),
        NodeKind::ArrowExpr => Level::Unknown,
        _ => Level::Operand,
    }
}

pub(super) fn has_effect(file: &SourceFile, element: usize) -> bool {
    let syntax = &file.syntax;
    let effectful = |kind: NodeKind| {
        matches!(
            kind,
            NodeKind::FunctionCallExpr
                | NodeKind::ClosureExpr
                | NodeKind::AwaitExpr
                | NodeKind::TryExpr
                | NodeKind::MacroExpansionExpr
                | NodeKind::MagicLiteralExpr
                | NodeKind::RegexLiteralExpr
        )
    };
    effectful(syntax.kind(element)) || syntax.descendants(element).any(|node| effectful(syntax.kind(node)))
}

const FLOATING_POINT: &[(&str, &str)] = &[
    ("Double", "Swift.Double"),
    ("Float", "Swift.Float"),
    ("Float16", "Swift.Float16"),
    ("Float80", "Swift.Float80"),
    ("Float32", "Swift.Float32"),
    ("Float64", "Swift.Float64"),
    ("CGFloat", "CoreFoundation.CGFloat"),
];

pub(super) fn floating_point(file: &SourceFile, types: &super::types::Types<'_>, operand: usize) -> Option<bool> {
    if let Some(ty) = types.node_type(operand) {
        return Some(ty == super::types::Ty::Double);
    }
    let name = types.nominal(operand)?;
    if let Some(ty) = types.annotated(name) {
        return Some(ty == super::types::Ty::Double);
    }
    let (simple, _) = FLOATING_POINT.iter().find(|&&(simple, qualified)| name == simple || name == qualified)?;
    file.decls.iter().all(|decl| decl.name.as_deref() != Some(simple)).then_some(true)
}

fn identical_message(operator: &str, operand: &str, floating: Option<bool>) -> String {
    let nan = |test: &str| format!("`{operand} {operator} {operand}` on a floating-point value is the {test}");
    match (operator, floating) {
        ("!=", Some(true)) => format!("{}; write `{operand}.isNaN`, which says so.", nan("NaN test")),
        ("==", Some(true)) => format!("{}; write `!{operand}.isNaN`, which says so.", nan("test for not NaN")),
        ("!=" | "==", None) => format!(
            "Both sides of `{operator}` are the same, so the result is fixed unless they are floating-point; one of them is probably a slip, or write `{}{operand}.isNaN` for the NaN test.",
            if operator == "==" { "!" } else { "" }
        ),
        ("<=" | ">=", Some(true) | None) => format!(
            "Both sides of `{operator}` are the same, so the result is fixed, except that it is false when a floating-point operand is NaN; one of them is probably a slip, or write `!{operand}.isNaN` for the NaN test."
        ),
        ("<" | ">", _) => format!(
            "Both sides of `{operator}` are the same, so the result is always false, NaN or not; one of them is probably a slip."
        ),
        ("&&" | "||", _) => format!(
            "Both sides of `{operator}` are the same, so it says no more than `{operand}`; one of them is probably a slip."
        ),
        _ => {
            format!("Both sides of `{operator}` are the same, so the result is fixed; one of them is probably a slip.")
        }
    }
}

pub(super) struct IdenticalOperands;

impl Norm for IdenticalOperands {
    norm_meta! {
        id: "identical-operands",
        group: Lint,
        description: "Give a comparison or `&&`/`||` two different operands; the same text on both sides is a slip, and an operand that calls something is left alone",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let mut types = None;
        for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
            let parts = syntax.children(sequence);
            if parts.len() < 3 {
                continue;
            }
            for (position, part) in parts.iter().enumerate() {
                if position == 0 || syntax.kind(part) != NodeKind::BinaryOperatorExpr {
                    continue;
                }
                let operator = node_text(file, part);
                let level = match operator_level(operator) {
                    Some(level @ 3..=5) => level,
                    _ => continue,
                };
                let mut low = position;
                while low > 0 {
                    match element_level(file, parts.at(low - 1)) {
                        Level::Known(other) if other < level => break,
                        Level::Unknown => {
                            low = position;
                            break;
                        }
                        _ => low -= 1,
                    }
                }
                let mut high = position + 1;
                let mut known = true;
                while high < parts.len() {
                    match element_level(file, parts.at(high)) {
                        Level::Known(other) if other <= level => break,
                        Level::Unknown => {
                            known = false;
                            break;
                        }
                        _ => high += 1,
                    }
                }
                if low == position || high == position + 1 || !known {
                    continue;
                }
                let left = (node_range(file, parts.at(low)).0, node_range(file, parts.at(position - 1)).1);
                let right = (node_range(file, parts.at(position + 1)).0, node_range(file, parts.at(high - 1)).1);
                if !same_code(file, left, right)
                    || parts
                        .slice(low..position)
                        .iter()
                        .chain(parts.slice(position + 1..high))
                        .any(|element| has_effect(file, element))
                {
                    continue;
                }
                let (start, end) = node_range(file, part);
                let floating = if matches!(operator.trim(), "==" | "!=" | "<=" | ">=") {
                    let types = types.get_or_insert_with(|| super::types::Types::of(file));
                    if position - low == 1 { floating_point(file, types, parts.at(low)) } else { None }
                } else {
                    Some(false)
                };
                let operand = file.text[left.0..left.1].trim();
                reporter.report(start, end, identical_message(operator.trim(), operand, floating));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if a == b {}",
                "if a.count == b.count {}",
                "if x == y && y == x {}",
                "if next() == next() {}",
                "if a == b ? a == c : d {}",
                "if a || a && b {}",
                "if a && b || a {}",
                "if x ?? y == x ?? z {}",
                "if lhs.id == rhs.id && lhs.name != rhs.name {}",
                "if array[i] < array[j] {}",
                "if i + 1 < i + 2 {}",
                "if a < b, b < c {}",
                "let isSame = (a, b) == (b, a)",
                "if a ~> b == a ~> b {}",
                "let n = a + a",
                "if random() < random() {}",
                "if try load() == load() {}",
                "if x is Int == y is Int {}",
                "let s = \"\\(count == 1 ? \"entry\" : \"entries\")\"",
            ]),
            invalid: strings(&[
                "checker.assertTrue(x <= x)",
                "@Test func reflexive() {\n  #expect(a == a)\n}",
                "final class OrderTests: XCTestCase {\n  func testReflexive() {\n    XCTAssertTrue(a == a)\n  }\n}",
                "let sorted = items.sorted { $0.name < $0.name }",
                "func f() {\n  XCTAssertTrue(ready)\n  if lhs.count == lhs.count { g() }\n}",
                "if a == a {}",
                "if a != a {}",
                "if user.id < user.id {}",
                "if a == b && a == b {}",
                "if flag || flag {}",
                "let same = x === x",
                "if a + 1 == a + 1 {}",
                "if a && b == c || a && b == c {}",
                "let ok = a ?? b == a ?? b",
                "if a == b ? x : y == y {}",
                "if x == /* the same */ x {}",
            ]),
            fixed: Vec::new(),
            path: None,
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "`try?` is Swift's optional-try keyword")]
fn is_flattened_try(file: &SourceFile, operand: usize) -> bool {
    let syntax = &file.syntax;
    if syntax.kind(operand) != NodeKind::TupleExpr {
        return false;
    }
    let Some([labeled]) = syntax.children(operand).exact() else { return false };
    let Some(inner) = syntax.children(labeled).first() else { return false };
    syntax.kind(inner) == NodeKind::TryExpr && node_text(file, inner).starts_with("try?")
}

fn stands_alone(file: &SourceFile, sequence: usize, position: usize) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(sequence);
    let whole = match position {
        1 => parts.len() == 3,
        3 => parts.len() == 5 && syntax.kind(parts.at(1)) == NodeKind::AssignmentExpr,
        _ => false,
    };
    whole
        && syntax.parent(sequence).is_none_or(|parent| {
            matches!(
                syntax.kind(parent),
                NodeKind::LabeledExpr
                    | NodeKind::CodeBlock
                    | NodeKind::ClosureExpr
                    | NodeKind::AccessorBlock
                    | NodeKind::Accessor
                    | NodeKind::SwitchCase
                    | NodeKind::SourceFile
                    | NodeKind::InitializerClause
                    | NodeKind::ConditionElement
                    | NodeKind::ReturnStmt
            )
        })
}

fn without_parentheses(file: &SourceFile, operand: usize, end: usize) -> Option<Vec<Edit>> {
    let syntax = &file.syntax;
    let labeled = syntax.children(operand).first()?;
    let inner = node_range(file, syntax.children(labeled).first()?);
    let (start, close) = node_range(file, operand);
    if has_comment_between(file, start, inner.0) || has_comment_between(file, inner.1, close) {
        return None;
    }
    Some(vec![Edit { start, end: inner.0, text: String::new() }, Edit { start: inner.1, end, text: String::new() }])
}

pub(super) struct RedundantNilCoalescing;

impl Norm for RedundantNilCoalescing {
    norm_meta! {
        id: "redundant-nil-coalescing",
        file_local: true,
        group: Lint,
        description: "Drop `?? nil` after `try?`, which already flattens its result; any other `?? nil` may flatten a double optional and is left alone",
        known_problems: &[
            "`try?` flattens one level only, so after a call that returns a double optional such as `Int??` the `?? nil` does change the type; the fix is unsafe for that reason, and regula cannot tell such a call apart.",
        ],
        source: Community,
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
            let parts = syntax.children(sequence);
            for position in 1..parts.len().saturating_sub(1) {
                let operator = parts.at(position);
                if syntax.kind(operator) != NodeKind::BinaryOperatorExpr
                    || node_text(file, operator) != "??"
                    || syntax.kind(parts.at(position + 1)) != NodeKind::NilLiteralExpr
                {
                    continue;
                }
                let operand = parts.at(position - 1);
                if element_level(file, operand) != Level::Operand {
                    continue;
                }
                if position >= 2 && node_text(file, parts.at(position - 2)) == "??" {
                    continue;
                }
                let closes = match parts.get(position + 2) {
                    None => true,
                    Some(next) => matches!(element_level(file, next), Level::Known(level) if level <= 5),
                };
                if !closes {
                    continue;
                }
                if !is_flattened_try(file, operand) {
                    continue;
                }
                let nil = node_range(file, parts.at(position + 1));
                let operand_end = node_range(file, operand).1;
                let fix = if has_comment_between(file, operand_end, nil.1) {
                    Vec::new()
                } else if stands_alone(file, sequence, position)
                    && let Some(edits) = without_parentheses(file, operand, nil.1)
                {
                    edits
                } else {
                    vec![Edit { start: operand_end, end: nil.1, text: String::new() }]
                };
                reporter.report_with_fix(
                    node_range(file, operator).0,
                    nil.1,
                    "Remove `?? nil`; coalescing an optional with `nil` gives the same optional.",
                    fix,
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let v = a ?? 0",
                "let v = a ?? b",
                "let v = a ?? b ?? nil",
                "let v = a ?? nil ?? b",
                "let v = dict[key] ?? nil",
                "let v = items.first ?? nil",
                "let v = items.last(where: { $0 > 1 }) ?? nil",
                "let v = a ?? nil",
                "let v = try await group.next() ?? nil",
                "let v = options.onFailureImage ?? nil",
                "let v = (try? load()) ?? 0",
                "let v = try? load() ?? nil",
                "let text = \"x ?? nil\"",
                "// let v = a ?? nil\nlet v = a",
                "let v = a ?? nilValue",
                "let v = a ?? .none",
            ]),
            invalid: strings(&[
                "let v = (try? load()) ?? nil",
                "if (try? load()) ?? nil == y {}",
                "let v = (try? await store.read(key)) ?? nil",
                "let v = (try? load()) /* why */ ?? nil",
                "var ok: Bool { ((try? store.read(key)) ?? nil) != nil }",
                "func next() -> Line? {\n  reader.withLock { (try? $0.readLine()) ?? nil }\n}",
                "v = (try? load()) ?? nil",
            ]),
            fixed: vec![
                ("let v = (try? load()) ?? nil\n".to_string(), "let v = try? load()\n".to_string()),
                ("if (try? load()) ?? nil == y {}\n".to_string(), "if (try? load()) == y {}\n".to_string()),
                ("let v = (try? load()) ?? nil == y\n".to_string(), "let v = (try? load()) == y\n".to_string()),
                (
                    "let v = (try? await store.read(key)) ?? nil\n".to_string(),
                    "let v = try? await store.read(key)\n".to_string(),
                ),
                (
                    "var ok: Bool { ((try? store.read(key)) ?? nil) != nil }\n".to_string(),
                    "var ok: Bool { (try? store.read(key)) != nil }\n".to_string(),
                ),
                (
                    "func next() -> Line? {\n  reader.withLock { (try? $0.readLine()) ?? nil }\n}\n".to_string(),
                    "func next() -> Line? {\n  reader.withLock { try? $0.readLine() }\n}\n".to_string(),
                ),
                (
                    "func execute() async -> Item? {\n  (try? await repository.item()) ?? nil\n}\n".to_string(),
                    "func execute() async -> Item? {\n  try? await repository.item()\n}\n".to_string(),
                ),
                (
                    "var item: Item? {\n  get { (try? load()) ?? nil }\n}\n".to_string(),
                    "var item: Item? {\n  get { try? load() }\n}\n".to_string(),
                ),
                ("v = (try? load()) ?? nil\n".to_string(), "v = try? load()\n".to_string()),
                ("v += (try? load()) ?? nil\n".to_string(), "v += (try? load())\n".to_string()),
                ("f(x: (try? load()) ?? nil)\n".to_string(), "f(x: try? load())\n".to_string()),
                ("return (try? load()) ?? nil\n".to_string(), "return try? load()\n".to_string()),
                ("if let v = (try? load()) ?? nil {}\n".to_string(), "if let v = try? load() {}\n".to_string()),
                (
                    "let v = (/* why */ try? load()) ?? nil\n".to_string(),
                    "let v = (/* why */ try? load())\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

fn else_blocks_match(file: &SourceFile, branch: usize) -> bool {
    let syntax = &file.syntax;
    let mut first: Option<(usize, usize)> = None;
    let mut current = branch;
    loop {
        let parts = syntax.children(current);
        let mut blocks = parts.iter().filter(|&part| syntax.kind(part) == NodeKind::CodeBlock);
        let (Some(then), otherwise) = (blocks.next(), blocks.next()) else { return false };
        let nested = parts.iter().find(|&part| syntax.kind(part) == NodeKind::IfExpr);
        let mut agree = |block: usize| {
            let range = node_range(file, block);
            match first {
                Some(known) => same_code(file, known, range),
                None => {
                    first = Some(range);
                    code_texts(file, range.0, range.1).nth(2).is_some()
                }
            }
        };
        if !agree(then) {
            return false;
        }
        match (otherwise, nested) {
            (Some(block), None) => return agree(block),
            (None, Some(next)) => current = next,
            _ => return false,
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "`#available` and `#unavailable` are Swift's availability conditions")]
fn checks_availability(file: &SourceFile, branch: usize) -> bool {
    let syntax = &file.syntax;
    syntax.children(branch).iter().any(|part| {
        syntax.kind(part) == NodeKind::ConditionElement
            && (node_text(file, part).starts_with("#available") || node_text(file, part).starts_with("#unavailable"))
    })
}

fn binds_names(file: &SourceFile, branch: usize) -> bool {
    let syntax = &file.syntax;
    let mut current = Some(branch);
    while let Some(node) = current {
        let children = syntax.children(node);
        let binds =
            children.iter().filter(|&child| syntax.kind(child) == NodeKind::ConditionElement).any(|condition| {
                file.code_of(condition)
                    .first()
                    .is_some_and(|&token| matches!(file.code_text(token), "let" | "var" | "case"))
            });
        if binds {
            return true;
        }
        current = children.iter().find(|&child| syntax.kind(child) == NodeKind::IfExpr);
    }
    false
}

pub(super) struct IdenticalBranches;

impl Norm for IdenticalBranches {
    norm_meta! {
        id: "identical-branches",
        file_local: true,
        group: Lint,
        description: "Give the branches of an `if` or the arms of `?:` different bodies; when every branch of an `if`/`else if`/`else` chain does the same, or both arms of `?:` are the same, the test is pointless",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for branch in syntax.of_kind(NodeKind::IfExpr) {
            if syntax.parent(branch).is_some_and(|parent| syntax.kind(parent) == NodeKind::IfExpr) {
                continue;
            }
            if !else_blocks_match(file, branch) || checks_availability(file, branch) || binds_names(file, branch) {
                continue;
            }
            let (start, _) = node_range(file, branch);
            reporter.report(
                start,
                start + 2,
                "Every branch of this `if` does the same thing; drop the condition, or fix the branch that was copied by mistake.",
            );
        }
        if syntax.of_kind(NodeKind::TernaryExpr).next().is_some() {
            let texts = |node: usize| file.code_of(node).iter().map(|&token| file.code_text(token)).collect::<Vec<_>>();
            for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
                let parts = syntax.children(sequence);
                if !parts.iter().any(|part| syntax.kind(part) == NodeKind::TernaryExpr) {
                    continue;
                }
                let mut after = vec![0usize; parts.len() + 1];
                for position in (0..parts.len()).rev() {
                    after[position] = after[position + 1] + file.code_of(parts.at(position)).len();
                }
                for position in 0..parts.len() {
                    let ternary = parts.at(position);
                    if syntax.kind(ternary) != NodeKind::TernaryExpr {
                        continue;
                    }
                    let Some([then]) = syntax.children(ternary).exact() else { continue };
                    if file.code_of(then).len() != after[position + 1] {
                        continue;
                    }
                    let left = texts(then);
                    let right: Vec<&str> = parts.slice(position + 1..).iter().flat_map(texts).collect();
                    if left.is_empty() || left != right {
                        continue;
                    }
                    let (start, end) = node_range(file, ternary);
                    reporter.report(
                        start,
                        end,
                        "Both arms of this `?:` are the same; drop the condition, or fix the arm that was copied by mistake.",
                    );
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if a { f() } else { g() }",
                "if a { f() }",
                "if a { f() } else if b { f() }",
                "if a { f() } else if b { f() } else { g() }",
                "if a { f() } else if b { g() } else { f() }",
                "if a {} else {}",
                "if #available(iOS 17, *) { f() } else { f() }",
                "if a { f(1) } else { f(2) }",
                "if a { f() } else { f(); g() }",
                "let v = if a { 1 } else { 2 }",
                "let v = flag ? 1 : 2",
                "let v = a ? b : c ? b : d",
                "switch x {\ncase 1: f()\ncase 2: f()\ndefault: f()\n}",
                "if a { if b { f() } else { g() } } else { if b { g() } else { f() } }",
                "let value = 0\nif let value = input { use(value) } else { use(value) }",
                "if case .some(let value) = input { use(value) } else { use(value) }",
            ]),
            invalid: strings(&[
                "if a { f() } else { f() }",
                "if a { return 1 } else if b { return 1 } else { return 1 }",
                "if a { f() } else {\n  // same on purpose\n  f()\n}",
                "let v = if a { 1 } else { 1 }",
                "if a { if b { f() } else { f() } } else { g() }",
                "let v = flag ? 1 : 1",
                "let v = flag ? x + 1 : x + 1",
                "let v = a ? 1 : b ? 2 : 2",
                "if a { if let x = y { f(x) } } else { if let x = y { f(x) } }",
            ]),
            fixed: Vec::new(),
            path: None,
        }
    }
}

fn binding_name(file: &SourceFile, pattern: usize) -> Option<&str> {
    if file.syntax.kind(pattern) != NodeKind::ValueBindingPattern {
        return None;
    }
    let mut words = node_text(file, pattern).split_whitespace();
    let (Some("let" | "var"), Some(name), None) = (words.next(), words.next(), words.next()) else { return None };
    Some(name)
}

pub(super) struct EmptyCatch;

impl Norm for EmptyCatch {
    norm_meta! {
        id: "empty-catch",
        file_local: true,
        group: Lint,
        description: "Handle the error in a `catch` that takes every error, or say in a comment why it is dropped; a `catch` that only rethrows can go",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for clause in syntax.of_kind(NodeKind::CatchClause) {
            let parts = syntax.children(clause);
            let Some((block, patterns)) = parts.split_last() else { continue };
            if syntax.kind(block) != NodeKind::CodeBlock {
                continue;
            }
            let bound = match patterns.exact() {
                None if patterns.is_empty() => "error",
                Some([pattern]) => match binding_name(file, pattern) {
                    Some(name) => name,
                    None => continue,
                },
                _ => continue,
            };
            let (start, end) = node_range(file, block);
            if has_comment_between(file, start, end) {
                continue;
            }
            let statements = syntax.children(block);
            let message = match statements.exact() {
                None if statements.is_empty() => {
                    "Handle the error here, or say in a comment why dropping it is fine; this `catch` swallows every error."
                }
                Some([only])
                    if syntax.kind(only) == NodeKind::ThrowStmt
                        && syntax.children(only).first().is_some_and(|thrown| node_text(file, thrown) == bound)
                        && syntax.parent(clause).and_then(|parent| syntax.children(parent).last()) == Some(clause) =>
                {
                    "Remove this `catch`; it only throws the error it caught."
                }
                _ => continue,
            };
            let (keyword, _) = node_range(file, clause);
            reporter.report(keyword, keyword + 5, message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "do { try f() } catch { log(error) }",
                "do { try f() } catch {\n  // best effort, the cache refills itself\n}",
                "do { try f() } catch is CancellationError {} catch { log(error) }",
                "do { try f() } catch let e as FooError { throw e } catch { log(error) }",
                "do { try f() } catch { throw Wrapped(error) }",
                "do { try f() } catch { cleanup(); throw error }",
                "do { try f() } catch let e { throw other }",
                "do { try f() } catch where retry { }",
                "do { try f() } catch {\n  // why\n  throw error\n}",
                "let value = try? f()",
                "do {\n  try f()\n  XCTFail(\"should throw\")\n} catch {\n  // the error is the expected outcome\n}",
            ]),
            invalid: strings(&[
                "do { try f() } catch { }",
                "do {\n  try f()\n  XCTFail(\"should throw\")\n} catch {}",
                "do { try f() } catch let e { }",
                "do { try f() } catch { throw error }",
                "do { try f() } catch let e { throw e }",
                "do { try f() } catch is FooError { log() } catch { throw error }",
            ]),
            fixed: Vec::new(),
            path: None,
        }
    }
}

pub(super) struct EmptyConditionalBody;

impl Norm for EmptyConditionalBody {
    norm_meta! {
        id: "empty-conditional-body",
        file_local: true,
        group: Lint,
        description: "Fill in an empty `if`, `else`, `for`, `while`, `repeat` or `do` body, or say in a comment why it is empty; a half-written branch or a leftover from an edit does nothing",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for statement in syntax.of_kinds(&[
            NodeKind::IfExpr,
            NodeKind::ForStmt,
            NodeKind::WhileStmt,
            NodeKind::RepeatStmt,
            NodeKind::DoStmt,
        ]) {
            let kind = syntax.kind(statement);
            let parts = syntax.children(statement);
            let has_else = kind == NodeKind::IfExpr
                && (parts.iter().filter(|&part| syntax.kind(part) == NodeKind::CodeBlock).count() > 1
                    || parts.iter().any(|part| syntax.kind(part) == NodeKind::IfExpr));
            let negates_pattern = has_else
                && parts.iter().any(|part| {
                    syntax.kind(part) == NodeKind::ConditionElement
                        && (file
                            .code_of(part)
                            .first()
                            .is_some_and(|&first| matches!(file.code_text(first), "let" | "var" | "case"))
                            || syntax
                                .children(part)
                                .iter()
                                .any(|inner| syntax.kind(inner) == NodeKind::AvailabilityCondition))
                });
            let blocks = parts.iter().filter(|&part| syntax.kind(part) == NodeKind::CodeBlock);
            for (position, block) in blocks.enumerate() {
                if !syntax.children(block).is_empty() {
                    continue;
                }
                let (start, end) = node_range(file, block);
                if has_comment_between(file, start, end) {
                    continue;
                }
                let message = match (kind, position) {
                    (NodeKind::IfExpr, 0) if negates_pattern => continue,
                    (NodeKind::IfExpr, 0) => {
                        "This `if` body is empty; fill it in, remove the `if`, or say in a comment why it is empty."
                    }
                    (NodeKind::IfExpr, _) => {
                        "This `else` body is empty; remove the `else`, or say in a comment why it is empty."
                    }
                    (NodeKind::ForStmt, _) => {
                        "This `for` body is empty; fill it in, or say in a comment why it is empty."
                    }
                    (NodeKind::WhileStmt, _) => {
                        "This `while` body is empty; fill it in, or say in a comment that the condition does the work."
                    }
                    (NodeKind::RepeatStmt, _) => {
                        "This `repeat` body is empty; fill it in, or say in a comment that the condition does the work."
                    }
                    _ => "This `do` body is empty; fill it in, or remove the `do`.",
                };
                reporter.report(start, end, message);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if a { f() }",
                "if a { f() } else { g() }",
                "if a {\n  // handled by the caller\n}",
                "if a { f() } else {\n  /* nothing to undo */\n}",
                "for x in xs { f(x) }",
                "for x in xs {\n  // the iterator does the work\n}",
                "while a { f() }",
                "repeat { f() } while a",
                "do { try f() } catch { log(error) }",
                "func f() {}",
                "struct S {\n  init() {}\n}",
                "let g = { }",
                "var h: () -> Void = {}",
                "protocol P {\n  func f()\n}\nextension P {\n  func f() {}\n}",
                "if #available(macOS 15, *) {\n} else {\n  legacy()\n}",
                "if case .a = x {} else { f() }",
                "if let y = x {} else { f() }",
                "if case .a = x {} else if b { f() }",
                "if b, case .a = x {} else { f() }",
                "if a { f() } else if b { g() }",
            ]),
            invalid: strings(&[
                "if a { }",
                "if a { f() } else { }",
                "if a {} else if b { f() }",
                "if a { f() } else if b {}",
                "for x in xs {}",
                "while a {}",
                "repeat {} while a",
                "do {}",
                "do {} catch { log(error) }",
                "if #available(macOS 15, *) {}",
                "if let y = x {}",
                "if a {} else {}",
            ]),
            fixed: Vec::new(),
            path: None,
        }
    }
}

const BOOLEAN_OPERATORS: [&str; 11] = ["==", "!=", "<", ">", "<=", ">=", "===", "!==", "~=", "&&", "||"];

fn boolean_literal(file: &SourceFile, node: usize) -> Option<bool> {
    if file.syntax.kind(node) != NodeKind::BooleanLiteralExpr {
        return None;
    }
    match node_text(file, node).trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn condition_or_negation(file: &SourceFile, only: Option<usize>, text: &str, negated: bool) -> String {
    if !negated {
        return text.to_string();
    }
    if let Some(only) = only {
        if let Some(&bang) = file.code_of(only).first()
            && file.code_text(bang) == "!"
        {
            return text[file.code_token(bang).end() - file.code_token(bang).start()..].trim().to_string();
        }
        if !matches!(
            file.syntax.kind(only),
            NodeKind::TryExpr | NodeKind::AwaitExpr | NodeKind::UnsafeExpr | NodeKind::TernaryExpr
        ) {
            return format!("!{text}");
        }
    }
    format!("!({text})")
}

fn returned_literal(file: &SourceFile, block: usize) -> Option<(bool, bool)> {
    let syntax = &file.syntax;
    let [statement] = syntax.children(block).exact()?;
    if syntax.kind(statement) == NodeKind::ReturnStmt {
        let [value] = syntax.children(statement).exact()?;
        return boolean_literal(file, value).map(|literal| (literal, true));
    }
    boolean_literal(file, statement).map(|literal| (literal, false))
}

pub(super) struct NeedlessBool;

impl Norm for NeedlessBool {
    norm_meta! {
        id: "needless-bool",
        file_local: true,
        group: Lint,
        description: "Write the condition itself instead of `c ? true : false` or `if c { return true } else { return false }`, and `!c` for the reverse; the fix is unsafe because the literals may stand for another `ExpressibleByBooleanLiteral` type",
        source: Community,
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
            let parts = syntax.children(sequence);
            let Some(position) = parts.len().checked_sub(2) else { continue };
            let ternary = parts.at(position);
            if syntax.kind(ternary) != NodeKind::TernaryExpr {
                continue;
            }
            let Some([middle]) = syntax.children(ternary).exact() else { continue };
            let (Some(then), Some(otherwise)) =
                (boolean_literal(file, middle), boolean_literal(file, parts.at(position + 1)))
            else {
                continue;
            };
            if then == otherwise {
                continue;
            }
            let first = parts
                .slice(..position)
                .iter()
                .rposition(|part| matches!(syntax.kind(part), NodeKind::AssignmentExpr | NodeKind::TernaryExpr))
                .map_or(0, |at| at + 1);
            let condition = parts.slice(first..position);
            let Some(last) = condition.last() else { continue };
            let (start, condition_end) = (node_range(file, condition.at(0)).0, node_range(file, last).1);
            let end = node_range(file, parts.at(position + 1)).1;
            let message = if then {
                "Write the condition itself; `c ? true : false` is `c`."
            } else {
                "Write `!` before the condition; `c ? false : true` is `!c`."
            };
            let fix = if !has_comment_between(file, start, end) {
                let only = condition.exact().map(|[only]| only);
                let text = condition_or_negation(file, only, &file.text[start..condition_end], !then);
                vec![Edit { start, end, text }]
            } else {
                Vec::new()
            };
            reporter.report_with_fix(start, end, message, fix);
        }
        for branch in syntax.of_kind(NodeKind::IfExpr) {
            let parts = syntax.children(branch);
            let Some([element, then_block, else_block]) = parts.exact() else { continue };
            if syntax.kind(element) != NodeKind::ConditionElement
                || syntax.kind(then_block) != NodeKind::CodeBlock
                || syntax.kind(else_block) != NodeKind::CodeBlock
            {
                continue;
            }
            let Some([expression]) = syntax.children(element).exact() else { continue };
            if file
                .code_of(element)
                .first()
                .is_some_and(|&first| matches!(file.code_text(first), "let" | "var" | "case"))
                || matches!(syntax.kind(expression), NodeKind::AvailabilityCondition | NodeKind::MacroExpansionExpr)
            {
                continue;
            }
            let (Some((then, returned)), Some((otherwise, otherwise_returned))) =
                (returned_literal(file, then_block), returned_literal(file, else_block))
            else {
                continue;
            };
            if then == otherwise || returned != otherwise_returned {
                continue;
            }
            let condition = if syntax.kind(expression) == NodeKind::SequenceExpr {
                syntax.children(expression).exact().map(|[only]| only)
            } else {
                Some(expression)
            };
            let (start, end) = node_range(file, branch);
            let message = if then {
                "Write the condition itself; this `if` only chooses between `true` and `false`."
            } else {
                "Write `!` before the condition; this `if` only chooses between `false` and `true`."
            };
            let fix = match file.code_of(element).last() {
                Some(&last) if !has_comment_between(file, start, end) => {
                    let condition_start = node_range(file, element).0;
                    let text = condition_or_negation(
                        file,
                        condition,
                        &file.text[condition_start..file.code_token(last).end()],
                        !then,
                    );
                    let nested = syntax.parent(branch).is_some_and(|parent| syntax.kind(parent) == NodeKind::IfExpr);
                    let text = match (returned, nested) {
                        (true, true) => format!("{{ return {text} }}"),
                        (true, false) => format!("return {text}"),
                        (false, true) => format!("{{ {text} }}"),
                        (false, false) => text,
                    };
                    vec![Edit { start, end, text }]
                }
                _ => Vec::new(),
            };
            reporter.report_with_fix(start, end, message, fix);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let v = c ? 1 : 0",
                "let v = c ? true : true",
                "let v = c ? yes : false",
                "let v = c ? true : other",
                "let v = c ? true : false || d",
                "func f() -> Bool {\n  if c { return true } else { return true }\n}",
                "func f() -> Bool {\n  if c { return true }\n  return false\n}",
                "func f() -> Bool {\n  if c { return true } else if d { return false } else { return false }\n}",
                "func f() -> Bool {\n  if c { log(); return true } else { return false }\n}",
                "func f() -> Bool {\n  if let x = c { return true } else { return false }\n}",
                "func f() -> Bool {\n  if #available(macOS 15, *) { return true } else { return false }\n}",
                "func f() -> Bool {\n  if c, d { return true } else { return false }\n}",
                "func f() -> Bool {\n  if case .a = c { return true } else { return false }\n}",
                "let v = if c { 1 } else { 2 }",
            ]),
            invalid: strings(&[
                "let v = c ? true : false",
                "let v = c ? false : true",
                "let v = a == b ? true : false",
                "x = flag ? false : true",
                "let v = p ? q : r ? true : false",
                "func f() -> Bool {\n  if c { return true } else { return false }\n}",
                "func f() -> Bool {\n  if a < b { return false } else { return true }\n}",
                "let v = if c { true } else { false }",
                "func f() -> Bool {\n  if x { return 1 > 0 } else if c { return true } else { return false }\n}",
            ]),
            fixed: vec![
                ("let v = a == b ? true : false\n".to_string(), "let v = a == b\n".to_string()),
                ("let v = a == b ? false : true\n".to_string(), "let v = !(a == b)\n".to_string()),
                ("let v = a && b ? true : false\n".to_string(), "let v = a && b\n".to_string()),
                ("let v = a || b ? false : true\n".to_string(), "let v = !(a || b)\n".to_string()),
                ("let v = !a ? true : false\n".to_string(), "let v = !a\n".to_string()),
                ("let v = flag ? true : false\n".to_string(), "let v = flag\n".to_string()),
                ("let v = flag ? false : true\n".to_string(), "let v = !flag\n".to_string()),
                ("let v = !a ? false : true\n".to_string(), "let v = a\n".to_string()),
                ("x = a > b ? true : false\n".to_string(), "x = a > b\n".to_string()),
                ("let v = p ? q : a != b ? true : false\n".to_string(), "let v = p ? q : a != b\n".to_string()),
                (
                    "func f() -> Bool {\n  if a == b { return true } else { return false }\n}\n".to_string(),
                    "func f() -> Bool {\n  return a == b\n}\n".to_string(),
                ),
                (
                    "func f() -> Bool {\n  if a == b { return false } else { return true }\n}\n".to_string(),
                    "func f() -> Bool {\n  return !(a == b)\n}\n".to_string(),
                ),
                (
                    "func f() -> Bool {\n  if x { return a } else if a < b { return true } else { return false }\n}\n"
                        .to_string(),
                    "func f() -> Bool {\n  if x { return a } else { return a < b }\n}\n".to_string(),
                ),
                ("let v = if a && b { true } else { false }\n".to_string(), "let v = a && b\n".to_string()),
                (
                    "let v = if x { a } else if c { true } else { false }\n".to_string(),
                    "let v = if x { a } else { c }\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

fn binds_looser_than_nil_comparison(file: &SourceFile, value: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(value) {
        NodeKind::TryExpr | NodeKind::AwaitExpr | NodeKind::UnsafeExpr => true,
        NodeKind::SequenceExpr => syntax.children(value).iter().any(|part| {
            matches!(syntax.kind(part), NodeKind::TernaryExpr | NodeKind::AssignmentExpr)
                || (syntax.kind(part) == NodeKind::BinaryOperatorExpr
                    && BOOLEAN_OPERATORS.contains(&node_text(file, part).trim()))
        }),
        _ => false,
    }
}

pub(super) struct UnusedOptionalBinding;

impl Norm for UnusedOptionalBinding {
    norm_meta! {
        id: "unused-optional-binding",
        group: Idioms,
        description: "Compare with `nil` instead of binding an optional to `_` in `if let _ = x`, `guard let _ = x` or `while let _ = x`",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for element in syntax.of_kind(NodeKind::ConditionElement) {
            let Some([pattern, value]) = syntax.children(element).exact() else { continue };
            let Some(&introducer) = file.code_of(element).first() else { continue };
            if !matches!(file.code_text(introducer), "let" | "var") || node_text(file, pattern).trim() != "_" {
                continue;
            }
            let start = file.code_token(introducer).start();
            let end = node_range(file, value).1;
            let text = node_text(file, value).trim();
            let compared = if binds_looser_than_nil_comparison(file, value) {
                format!("({text}) != nil")
            } else {
                format!("{text} != nil")
            };
            let fix = if has_comment_between(file, start, end) {
                Vec::new()
            } else {
                vec![Edit { start, end, text: compared }]
            };
            reporter.report_with_fix(
                start,
                end,
                "Compare with `nil` instead; `let _ = x` binds a value that is never used.",
                fix,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if x != nil { f() }",
                "if let y = x { f(y) }",
                "if let x { f(x) }",
                "guard let y = x else { return }",
                "if case let _ = x { f() }",
                "if let _: Int = x { f() }",
                "if let (_, y) = x { f(y) }",
                "if let y = z, x != nil { f(y) }",
                "let _ = f()",
                "if case .a = x { f() }",
            ]),
            invalid: strings(&[
                "if let _ = x { f() }",
                "if var _ = x { f() }",
                "guard let _ = x else { return }",
                "while let _ = it.next() { f() }",
                "if let y = z, let _ = x { f(y) }",
                "if let _ = try? g() { f() }",
                "if let _ = x as? Int { f() }",
            ]),
            fixed: vec![
                ("if let _ = x {\n  f()\n}\n".to_string(), "if x != nil {\n  f()\n}\n".to_string()),
                ("if var _ = x {\n  f()\n}\n".to_string(), "if x != nil {\n  f()\n}\n".to_string()),
                ("guard let _ = x else { return }\n".to_string(), "guard x != nil else { return }\n".to_string()),
                (
                    "while let _ = it.next() {\n  f()\n}\n".to_string(),
                    "while it.next() != nil {\n  f()\n}\n".to_string(),
                ),
                (
                    "if let y = z, let _ = x {\n  f(y)\n}\n".to_string(),
                    "if let y = z, x != nil {\n  f(y)\n}\n".to_string(),
                ),
                ("if let _ = try? g() {\n  f()\n}\n".to_string(), "if (try? g()) != nil {\n  f()\n}\n".to_string()),
                ("if let _ = c ? a : b {\n  f()\n}\n".to_string(), "if (c ? a : b) != nil {\n  f()\n}\n".to_string()),
                ("if let _ = a ?? b {\n  f()\n}\n".to_string(), "if a ?? b != nil {\n  f()\n}\n".to_string()),
                ("if let _ = x as? Int {\n  f()\n}\n".to_string(), "if x as? Int != nil {\n  f()\n}\n".to_string()),
                ("if let _ = dict[key] {\n  f()\n}\n".to_string(), "if dict[key] != nil {\n  f()\n}\n".to_string()),
            ],
            path: None,
        }
    }
}

fn wrapped_closure_breaks_without_parentheses(file: &SourceFile, tuple: usize) -> bool {
    let syntax = &file.syntax;
    syntax.descendants(tuple).any(|node| {
        matches!(syntax.kind(node), NodeKind::TrailingClosure | NodeKind::ClosureExpr)
            && !syntax.ancestors(node).take_while(|&ancestor| ancestor != tuple).any(|ancestor| {
                matches!(syntax.kind(ancestor), NodeKind::ArgumentList | NodeKind::TupleExpr | NodeKind::CollectionExpr)
            })
    })
}

fn parenthesized_condition(file: &SourceFile, tuple: usize) -> Option<(usize, usize, usize, usize)> {
    let syntax = &file.syntax;
    if syntax.kind(tuple) != NodeKind::TupleExpr || syntax.children(tuple).len() != 1 {
        return None;
    }
    let code = file.code_of(tuple);
    let (&open, &close) = (code.first()?, code.last()?);
    if code.len() < 3 || file.code_text(open) != "(" || file.code_text(close) != ")" {
        return None;
    }
    if file.code_text(code[2]) == ":" || file.code_text(code[code.len() - 2]) == "," {
        return None;
    }
    if wrapped_closure_breaks_without_parentheses(file, tuple) {
        return None;
    }
    Some([open, close, code[1], code[code.len() - 2]].map(|token| token as usize).into())
}

pub(super) struct ControlStatementParens;

impl Norm for ControlStatementParens {
    norm_meta! {
        id: "control-statement-parens",
        file_local: true,
        group: Idioms,
        description: "Leave out the parentheses around the whole condition of `if`, `while`, `guard` and `switch`; a list of conditions, a tuple, a labeled value and a condition with a trailing closure outside any other brackets keep theirs",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for statement in
            syntax.of_kinds(&[NodeKind::IfExpr, NodeKind::WhileStmt, NodeKind::GuardStmt, NodeKind::SwitchExpr])
        {
            let keyword = match syntax.kind(statement) {
                NodeKind::IfExpr => "if",
                NodeKind::WhileStmt => "while",
                NodeKind::GuardStmt => "guard",
                _ => "switch",
            };
            let parts = syntax.children(statement);
            let conditions: Vec<usize> = if syntax.kind(statement) == NodeKind::SwitchExpr {
                parts.iter().take(1).collect()
            } else {
                parts
                    .iter()
                    .filter(|&part| syntax.kind(part) == NodeKind::ConditionElement)
                    .filter_map(|element| syntax.children(element).first())
                    .collect()
            };
            let condition_count = parts.iter().filter(|&part| syntax.kind(part) == NodeKind::ConditionElement).count();
            if syntax.kind(statement) != NodeKind::SwitchExpr && condition_count != 1 {
                continue;
            }
            for tuple in conditions {
                let Some((open, close, first, last)) = parenthesized_condition(file, tuple) else { continue };
                let (open_at, close_at) = (file.tokens[open].start(), file.tokens[close].end());
                let message =
                    format!("Remove the parentheses around the condition of `{keyword}`; it does not need them.");
                if has_comment_between(file, open_at, close_at) {
                    reporter.report(open_at, close_at, message);
                    continue;
                }
                let before = file.text[..open_at].chars().next_back();
                let after = file.text[close_at..].chars().next();
                let lead = if before.is_some_and(|c| !c.is_whitespace()) { " " } else { "" };
                let trail = if after.is_some_and(|c| c.is_alphanumeric() || c == '_') { " " } else { "" };
                let fix = vec![
                    Edit { start: open_at, end: file.tokens[first].start(), text: lead.to_string() },
                    Edit { start: file.tokens[last].end(), end: close_at, text: trail.to_string() },
                ];
                reporter.report_with_fix(open_at, close_at, message, fix);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if x { f() }",
                "if (a, b) == c { f() }",
                "if (a) == (b) { f() }",
                "if (a) && (b) { f() }",
                "if (a), (b) { f() }",
                "guard x, (a || b) else { return }",
                "if (a).isEmpty { f() }",
                "while x { f() }",
                "guard x else { return }",
                "switch x {\ncase 1: f()\ndefault: g()\n}",
                "switch (a, b) {\ncase (1, 2): f()\ndefault: g()\n}",
                "if (x: 1) == c { f() }",
                "if (items.contains { $0 > 1 }) { f() }",
                "if case (let a, let b) = pair { f(a, b) }",
                "let v = (x)",
                "f((x))",
            ]),
            invalid: strings(&[
                "if (x) { f() }",
                "if (a == b) { f() }",
                "if (a && b) { f() } else if (c) { g() }",
                "while (x) { f() }",
                "guard (x) else { return }",
                "switch (x) {\ncase 1: f()\ndefault: g()\n}",
                "if (items.contains(where: { $0 > 1 })) { f() }",
                "if(x){ f() }",
                "if ( x ) { f() }",
            ]),
            fixed: vec![
                ("if (x) {\n  f()\n}\n".to_string(), "if x {\n  f()\n}\n".to_string()),
                ("if (a == b) {\n  f()\n}\n".to_string(), "if a == b {\n  f()\n}\n".to_string()),
                (
                    "if a {\n  f()\n} else if (b && c) {\n  g()\n}\n".to_string(),
                    "if a {\n  f()\n} else if b && c {\n  g()\n}\n".to_string(),
                ),
                ("while (x) {\n  f()\n}\n".to_string(), "while x {\n  f()\n}\n".to_string()),
                ("guard (x) else { return }\n".to_string(), "guard x else { return }\n".to_string()),
                (
                    "switch (x) {\ncase 1: f()\ndefault: g()\n}\n".to_string(),
                    "switch x {\ncase 1: f()\ndefault: g()\n}\n".to_string(),
                ),
                ("if(x){\n  f()\n}\n".to_string(), "if x{\n  f()\n}\n".to_string()),
                ("guard(x)else { return }\n".to_string(), "guard x else { return }\n".to_string()),
                ("if ( x ) {\n  f()\n}\n".to_string(), "if x {\n  f()\n}\n".to_string()),
                (
                    "if (items.contains(where: { $0 > 1 })) {\n  f()\n}\n".to_string(),
                    "if items.contains(where: { $0 > 1 }) {\n  f()\n}\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests read the text of the messages the norms write")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    fn count(norm: &dyn Norm, source: &str) -> usize {
        let file = SourceFile::parse("App/Value.swift", source.to_string());
        let mut reporter = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.len()
    }

    #[test]
    fn hashableRequiresHash_WithAnIsEqualCallOnAPropertyOfANonObjectType_StillReports() {
        let equality = "static func == (l: P, r: P) -> Bool { l.id.isEqual(r.id) && l.n == r.n }";
        let object = "protocol NSObjectProtocol {}\nclass Box: NSObjectProtocol {}\nstruct Plain {}\n";
        let owner =
            |member: &str| format!("struct P: Hashable {{\n  var id: {member}\n  var n: Int\n  {equality}\n}}\n");
        let found = |sources: &[&str]| crate::module::settled(HashableRequiresHash, sources)[0].len();

        assert_eq!(found(&[&owner("Box"), object]), 0);
        assert_eq!(found(&[&owner("Plain"), object]), 1);
        for written in ["Box?", "Box!", "Optional<Box>", "Swift.Optional<Box>", "Foundation.Box", "Foundation.Box?"] {
            assert_eq!(found(&[&owner(written), object]), 0, "{written}");
        }
        for written in ["Plain?", "Optional<Plain>", "Foundation.Plain", "(Box, Int)", "[Box]"] {
            assert_eq!(found(&[&owner(written), object]), 1, "{written}");
        }
    }

    #[test]
    fn hashableRequiresHash_WithAnIsEqualCallOnAPropertyDeclaredInAnotherFile_ReadsItsType() {
        let object = "protocol NSObjectProtocol {}\nclass Box: NSObjectProtocol {}\nstruct Plain {}\n";
        let equality = "extension P {\n  static func == (l: P, r: P) -> Bool { l.id.isEqual(r.id) && l.n == r.n }\n}\n";
        let owner = |member: &str| format!("struct P: Hashable {{\n  var id: {member}\n  var n: Int\n}}\n");
        let found = |sources: &[&str]| crate::module::settled(HashableRequiresHash, sources)[0].len();

        assert_eq!(found(&[equality, &owner("Box"), object]), 0);
        assert_eq!(found(&[equality, &owner("Plain"), object]), 1);
    }

    fn messages(norm: &dyn Norm, source: &str) -> Vec<String> {
        let file = SourceFile::parse("App/Value.swift", source.to_string());
        let mut reporter = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.into_iter().map(|finding| finding.message).collect()
    }

    #[test]
    fn identicalOperands_WithTheOperandsType_NamesTheNanTestOnlyWhereItCanBeOne() {
        let float = messages(&IdenticalOperands, "func f(x: Double) -> Bool { x != x }\n");
        let float_equal = messages(&IdenticalOperands, "func f(x: CGFloat) -> Bool { x == x }\n");
        let integer = messages(&IdenticalOperands, "func f(x: Int) -> Bool { x != x }\n");
        let unknown = messages(&IdenticalOperands, "func f(x: Meters) -> Bool { x != x }\n");
        let logical = messages(&IdenticalOperands, "func f(ready: Bool) -> Bool { ready && ready }\n");
        let float_order = messages(&IdenticalOperands, "func f(x: Double) -> Bool { x <= x }\n");
        let integer_order = messages(&IdenticalOperands, "func f(x: Int) -> Bool { x >= x }\n");
        let strict = messages(&IdenticalOperands, "func f(x: Double) -> Bool { x < x }\n");

        assert_eq!(float, ["`x != x` on a floating-point value is the NaN test; write `x.isNaN`, which says so."]);
        assert_eq!(
            float_equal,
            ["`x == x` on a floating-point value is the test for not NaN; write `!x.isNaN`, which says so."]
        );
        assert_eq!(
            integer,
            ["Both sides of `!=` are the same, so the result is fixed; one of them is probably a slip."]
        );
        assert_eq!(
            unknown,
            [
                "Both sides of `!=` are the same, so the result is fixed unless they are floating-point; one of them is probably a slip, or write `x.isNaN` for the NaN test."
            ]
        );
        assert_eq!(
            logical,
            ["Both sides of `&&` are the same, so it says no more than `ready`; one of them is probably a slip."]
        );
        assert_eq!(
            float_order,
            [
                "Both sides of `<=` are the same, so the result is fixed, except that it is false when a floating-point operand is NaN; one of them is probably a slip, or write `!x.isNaN` for the NaN test."
            ]
        );
        assert_eq!(
            integer_order,
            ["Both sides of `>=` are the same, so the result is fixed; one of them is probably a slip."]
        );
        assert_eq!(
            strict,
            [
                "Both sides of `<` are the same, so the result is always false, NaN or not; one of them is probably a slip."
            ]
        );
    }

    #[test]
    fn identicalOperands_WithAnOperandOfHigherPrecedence_ComparesTheWholeOperand() {
        assert_eq!(count(&IdenticalOperands, "let v = a + b * c == a + b * c\n"), 1);
        assert_eq!(count(&IdenticalOperands, "let v = a + b * c == a + c * b\n"), 0);
    }

    #[test]
    fn identicalOperands_WithAnOperandOfLowerPrecedenceBeside_ComparesOnlyTheNearOperand() {
        assert_eq!(count(&IdenticalOperands, "let v = x == a && x == a\n"), 1);
        assert_eq!(count(&IdenticalOperands, "let v = x == a && y == a\n"), 0);
        assert_eq!(count(&IdenticalOperands, "let v = c ? a : b == b\n"), 1);
    }

    #[test]
    fn identicalOperands_DeepInsideATestFunction_ReportsEachComparison() {
        let source = "final class DBTests: XCTestCase {\n  func testRead() {\n    XCTAssertEqual(f(a == a), \"x\")\n    XCTAssertEqual(sql(q.filter { !($0.a == $0.a) }), \"x\")\n    XCTAssertEqual(try db.read { _ in try f(g(10 > 10)) }, 1)\n  }\n}\n@Test func reads() {\n  #expect(f(g(a == a)))\n}\n";
        assert_eq!(count(&IdenticalOperands, source), 4);
    }

    #[test]
    fn identicalOperands_InAStatementAfterAnAssertion_StillReports() {
        let source = "func t() {\n  XCTAssertTrue(ok)\n  let sorted = items.sorted { $0 < $0 }\n}\n";
        assert_eq!(count(&IdenticalOperands, source), 1);
    }

    #[test]
    fn hashableRequiresHash_WithAnEnumComparedCaseByCase_ReportsOnlyWhenAValueIsSkipped() {
        let compared = "enum M: Hashable {\n  case once, repeating(Float)\n  static func == (l: M, r: M) -> Bool {\n    switch (l, r) {\n    case (.repeating(let a), .repeating(let b)): a == b\n    case (.once, .once): true\n    default: false\n    }\n  }\n}\n";
        let skipped =
            compared.replace("(.repeating(let a), .repeating(let b)): a == b", "(.repeating, .repeating): true");
        let twice = "enum M: Hashable {\n  case p(Int, Int)\n  static func == (l: M, r: M) -> Bool {\n    switch (l, r) {\n    case let (.p(a, b), .p(c, d)): a == c && c == a\n    }\n  }\n}\n";
        assert_eq!(count(&HashableRequiresHash, compared), 0);
        assert_eq!(count(&HashableRequiresHash, &skipped), 1);
        assert_eq!(count(&HashableRequiresHash, twice), 1);
    }

    #[test]
    fn identicalOperands_WithACustomOperator_ReportsNothing() {
        assert_eq!(count(&IdenticalOperands, "let v = a <+> b == a <+> b\n"), 0);
    }

    #[test]
    fn identicalOperands_WithTheSameCallOnBothSides_ReportsNothing() {
        assert_eq!(count(&IdenticalOperands, "let v = next() == next()\n"), 0);
        assert_eq!(count(&IdenticalOperands, "let v = items.map { $0 } == items.map { $0 }\n"), 0);
    }

    #[test]
    fn identicalOperands_WithOperandsInsideStringInterpolation_ReportsNothing() {
        assert_eq!(count(&IdenticalOperands, "let s = \"\\(n == 1 ? \"a\" : \"b\")\"\n"), 0);
    }

    #[test]
    fn identicalBranches_WithAnElseIfChain_NeedsEveryBranchToMatch() {
        assert_eq!(count(&IdenticalBranches, "if a { f() } else if b { f() } else { f() }\n"), 1);
        assert_eq!(count(&IdenticalBranches, "if a { f() } else if b { f() } else { g() }\n"), 0);
        assert_eq!(count(&IdenticalBranches, "if a { f() } else if b { f() }\n"), 0);
    }

    #[test]
    fn identicalBranches_WithNestedIfs_ReportsEachChainOnce() {
        assert_eq!(count(&IdenticalBranches, "if a { if b { f() } else { f() } } else { g() }\n"), 1);
        assert_eq!(
            count(&IdenticalBranches, "if a { if b { f() } else { f() } } else { if b { f() } else { f() } }\n"),
            3
        );
    }

    #[test]
    fn emptyCatch_WithOnlyAComment_ReportsNothing() {
        assert_eq!(count(&EmptyCatch, "do { try f() } catch { /* ignored */ }\n"), 0);
        assert_eq!(count(&EmptyCatch, "do { try f() } catch { }\n"), 1);
    }

    #[test]
    fn emptyCatch_WithARethrowAfterASpecificCatch_ReportsOnlyTheLastClause() {
        assert_eq!(count(&EmptyCatch, "do { try f() } catch is A { throw error } catch { throw error }\n"), 1);
    }

    #[test]
    fn emptyConditionalBody_WithAnEmptyIfBody_Reports() {
        assert_eq!(count(&EmptyConditionalBody, "if a { }\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "if a { f() }\n"), 0);
    }

    #[test]
    fn emptyConditionalBody_WithAnEmptyElseBody_ReportsOnlyTheElse() {
        assert_eq!(count(&EmptyConditionalBody, "if a { f() } else { }\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "if a { } else { f() }\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "if a { } else { }\n"), 2);
    }

    #[test]
    fn emptyConditionalBody_WithAnElseIfChain_ReportsEachEmptyBody() {
        assert_eq!(count(&EmptyConditionalBody, "if a { f() } else if b { } else { }\n"), 2);
    }

    #[test]
    fn emptyConditionalBody_WithOnlyAComment_ReportsNothing() {
        assert_eq!(count(&EmptyConditionalBody, "if a {\n  // later\n}\n"), 0);
        assert_eq!(count(&EmptyConditionalBody, "for x in xs { /* skip */ }\n"), 0);
    }

    #[test]
    fn emptyConditionalBody_WithEveryLoopKind_Reports() {
        assert_eq!(count(&EmptyConditionalBody, "for x in xs {}\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "while a {}\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "repeat {} while a\n"), 1);
    }

    #[test]
    fn emptyConditionalBody_WithAnEmptyDoBody_ReportsOnlyTheDoBlock() {
        assert_eq!(count(&EmptyConditionalBody, "do {}\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "do {} catch { log(error) }\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "do { try f() } catch {}\n"), 0);
    }

    #[test]
    fn emptyConditionalBody_WithEmptyFunctionsInitializersAndClosures_ReportsNothing() {
        assert_eq!(count(&EmptyConditionalBody, "func f() {}\ninit() {}\nlet g = {}\nlet h: () -> Void = { }\n"), 0);
    }

    #[test]
    fn emptyConditionalBody_WithAnEmptyAvailabilityBranchBesideAnElse_ReportsNothing() {
        assert_eq!(count(&EmptyConditionalBody, "if #available(macOS 15, *) {} else { legacy() }\n"), 0);
        assert_eq!(count(&EmptyConditionalBody, "if #available(macOS 15, *) {}\n"), 1);
    }

    #[test]
    fn emptyConditionalBody_WithAnEmptyPatternBranchBesideAnElse_ReportsNothing() {
        assert_eq!(count(&EmptyConditionalBody, "if case .a = x {} else { f() }\n"), 0);
        assert_eq!(count(&EmptyConditionalBody, "if let y = x {} else if b { f() }\n"), 0);
        assert_eq!(count(&EmptyConditionalBody, "if case .a = x {}\n"), 1);
        assert_eq!(count(&EmptyConditionalBody, "if a {} else { f() }\n"), 1);
    }

    fn fixes(norm: &dyn Norm, source: &str) -> Vec<String> {
        let file = SourceFile::parse("App/Value.swift", source.to_string());
        let mut reporter = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter
            .findings
            .iter()
            .map(|finding| {
                let mut fixed = source.to_string();
                for edit in finding.fix.iter().rev() {
                    fixed.replace_range(edit.start..edit.end, &edit.text);
                }
                fixed
            })
            .collect()
    }

    #[test]
    fn needlessBool_WithATernaryOfLiterals_ReportsBothOrders() {
        assert_eq!(count(&NeedlessBool, "let v = c ? true : false\n"), 1);
        assert_eq!(count(&NeedlessBool, "let v = c ? false : true\n"), 1);
        assert_eq!(count(&NeedlessBool, "let v = c ? true : true\n"), 0);
    }

    #[test]
    fn needlessBool_WithAPlainNameCondition_FixesIt() {
        assert_eq!(fixes(&NeedlessBool, "let v = flag ? true : false\n"), ["let v = flag\n"]);
        assert_eq!(fixes(&NeedlessBool, "let v = flag ? false : true\n"), ["let v = !flag\n"]);
        assert_eq!(fixes(&NeedlessBool, "let v = a.b() ? false : true\n"), ["let v = !a.b()\n"]);
        assert_eq!(fixes(&NeedlessBool, "let v = try f() ? false : true\n"), ["let v = !(try f())\n"]);
    }

    #[test]
    fn needlessBool_WithAComparisonCondition_FixesTheTernary() {
        assert_eq!(fixes(&NeedlessBool, "let v = a == b ? true : false\n"), ["let v = a == b\n"]);
        assert_eq!(fixes(&NeedlessBool, "let v = a == b ? false : true\n"), ["let v = !(a == b)\n"]);
    }

    #[test]
    fn needlessBool_WithANegatedCondition_DropsTheBangInsteadOfDoublingIt() {
        assert_eq!(fixes(&NeedlessBool, "let v = !a ? false : true\n"), ["let v = a\n"]);
    }

    #[test]
    fn needlessBool_WithATernaryInAnAssignment_KeepsTheTarget() {
        assert_eq!(fixes(&NeedlessBool, "x = a > b ? true : false\n"), ["x = a > b\n"]);
    }

    #[test]
    fn needlessBool_WithANestedTernary_ReadsOnlyTheInnerCondition() {
        assert_eq!(fixes(&NeedlessBool, "let v = p ? q : a != b ? true : false\n"), ["let v = p ? q : a != b\n"]);
        assert_eq!(count(&NeedlessBool, "let v = p ? true : false ? x : y\n"), 0);
    }

    #[test]
    fn needlessBool_WithALiteralFollowedByMoreOperators_ReportsNothing() {
        assert_eq!(count(&NeedlessBool, "let v = c ? true : false || d\n"), 0);
    }

    #[test]
    fn needlessBool_WithAnIfThatReturnsLiterals_FixesTheStatement() {
        assert_eq!(
            fixes(&NeedlessBool, "func f() -> Bool {\n  if a == b { return true } else { return false }\n}\n"),
            ["func f() -> Bool {\n  return a == b\n}\n"]
        );
    }

    #[test]
    fn needlessBool_WithAnIfInsideAnElse_FixesTheBlockNotTheKeyword() {
        let source = "func f() -> Bool {\n  if x { return a } else if a < b { return true } else { return false }\n}\n";
        assert_eq!(
            fixes(&NeedlessBool, source),
            ["func f() -> Bool {\n  if x { return a } else { return a < b }\n}\n"]
        );
    }

    #[test]
    fn needlessBool_WithAnIfExpressionOfLiterals_FixesTheExpression() {
        assert_eq!(fixes(&NeedlessBool, "let v = if a && b { true } else { false }\n"), ["let v = a && b\n"]);
    }

    #[test]
    fn needlessBool_WithBindingOrAvailabilityConditions_ReportsNothing() {
        assert_eq!(
            count(&NeedlessBool, "func f() -> Bool {\n  if let x = c { return true } else { return false }\n}\n"),
            0
        );
        assert_eq!(
            count(&NeedlessBool, "func f() -> Bool {\n  if case .a = c { return true } else { return false }\n}\n"),
            0
        );
        assert_eq!(
            count(
                &NeedlessBool,
                "func f() -> Bool {\n  if #available(macOS 15, *) { return true } else { return false }\n}\n"
            ),
            0
        );
        assert_eq!(count(&NeedlessBool, "func f() -> Bool {\n  if a, b { return true } else { return false }\n}\n"), 0);
    }

    #[test]
    fn needlessBool_WithAnIfThatDoesMoreThanReturn_ReportsNothing() {
        assert_eq!(
            count(&NeedlessBool, "func f() -> Bool {\n  if c { log(); return true } else { return false }\n}\n"),
            0
        );
    }

    #[test]
    fn controlStatementParens_WithEachStatement_RemovesTheParentheses() {
        assert_eq!(fixes(&ControlStatementParens, "if (x) {}\n"), ["if x {}\n"]);
        assert_eq!(fixes(&ControlStatementParens, "while (x) {}\n"), ["while x {}\n"]);
        assert_eq!(fixes(&ControlStatementParens, "guard (x) else { return }\n"), ["guard x else { return }\n"]);
        assert_eq!(
            fixes(&ControlStatementParens, "switch (x) { default: break }\n"),
            ["switch x { default: break }\n"]
        );
    }

    #[test]
    fn controlStatementParens_WithAnElseIf_RemovesTheParenthesesOfThatCondition() {
        assert_eq!(fixes(&ControlStatementParens, "if a {} else if (b) {}\n"), ["if a {} else if b {}\n"]);
    }

    #[test]
    fn controlStatementParens_WithNoSpaceAroundThem_KeepsTheKeywordApart() {
        assert_eq!(fixes(&ControlStatementParens, "if(x){}\n"), ["if x{}\n"]);
        assert_eq!(fixes(&ControlStatementParens, "guard(x)else { return }\n"), ["guard x else { return }\n"]);
        assert_eq!(fixes(&ControlStatementParens, "if ( x ) {}\n"), ["if x {}\n"]);
    }

    #[test]
    fn controlStatementParens_WithAListOfConditions_ReportsNothing() {
        assert_eq!(
            count(&ControlStatementParens, "if (a), (b) {}\nif (a), b {}\nguard x, (a || b) else { return }\n"),
            0
        );
    }

    #[test]
    fn controlStatementParens_WithATupleOrALabeledValue_ReportsNothing() {
        assert_eq!(count(&ControlStatementParens, "if (a, b) == c {}\nswitch (a, b) { default: break }\n"), 0);
        assert_eq!(count(&ControlStatementParens, "if (x: 1) == c {}\n"), 0);
    }

    #[test]
    fn controlStatementParens_WithParenthesesAroundOnlyPartOfTheCondition_ReportsNothing() {
        assert_eq!(count(&ControlStatementParens, "if (a) == (b) {}\nif (a) && (b) {}\nif (a).isEmpty {}\n"), 0);
    }

    #[test]
    fn controlStatementParens_WithATrailingClosureOutsideAnyBracket_ReportsNothing() {
        assert_eq!(count(&ControlStatementParens, "if (items.contains { $0 > 1 }) {}\n"), 0);
        assert_eq!(count(&ControlStatementParens, "if (items.contains(where: { $0 > 1 })) {}\n"), 1);
    }

    #[test]
    fn controlStatementParens_WithAPatternCondition_ReportsNothing() {
        assert_eq!(count(&ControlStatementParens, "if case (let a, let b) = pair {}\nlet v = (x)\n"), 0);
    }

    #[test]
    fn controlStatementParens_WithACommentInside_KeepsTheCode() {
        let source = "if (/* why */ x) {}\n";
        assert_eq!(count(&ControlStatementParens, source), 1);
        assert_eq!(fixes(&ControlStatementParens, source), [source]);
    }

    #[test]
    fn needlessBool_WithAComment_KeepsTheCodeAsItIs() {
        let source = "let v = a == b /* why */ ? true : false\n";
        assert_eq!(count(&NeedlessBool, source), 1);
        assert_eq!(fixes(&NeedlessBool, source), [source]);
    }

    #[test]
    fn unusedOptionalBinding_WithAnIf_ReplacesTheBindingWithANilComparison() {
        assert_eq!(fixes(&UnusedOptionalBinding, "if let _ = x {}\n"), ["if x != nil {}\n"]);
        assert_eq!(fixes(&UnusedOptionalBinding, "if var _ = x {}\n"), ["if x != nil {}\n"]);
    }

    #[test]
    fn unusedOptionalBinding_WithAGuardOrWhile_ReplacesTheBinding() {
        assert_eq!(
            fixes(&UnusedOptionalBinding, "guard let _ = x else { return }\n"),
            ["guard x != nil else { return }\n"]
        );
        assert_eq!(fixes(&UnusedOptionalBinding, "while let _ = it.next() {}\n"), ["while it.next() != nil {}\n"]);
    }

    #[test]
    fn unusedOptionalBinding_WithAValueLooserThanComparison_KeepsItInParentheses() {
        assert_eq!(fixes(&UnusedOptionalBinding, "if let _ = try? g() {}\n"), ["if (try? g()) != nil {}\n"]);
        assert_eq!(fixes(&UnusedOptionalBinding, "if let _ = c ? a : b {}\n"), ["if (c ? a : b) != nil {}\n"]);
        assert_eq!(
            fixes(&UnusedOptionalBinding, "if let _ = a == b ? c : d {}\n"),
            ["if (a == b ? c : d) != nil {}\n"]
        );
    }

    #[test]
    fn unusedOptionalBinding_WithAValueTighterThanComparison_NeedsNoParentheses() {
        assert_eq!(fixes(&UnusedOptionalBinding, "if let _ = a ?? b {}\n"), ["if a ?? b != nil {}\n"]);
        assert_eq!(fixes(&UnusedOptionalBinding, "if let _ = x as? Int {}\n"), ["if x as? Int != nil {}\n"]);
    }

    #[test]
    fn unusedOptionalBinding_NextToOtherConditions_OnlyTouchesTheUnusedBinding() {
        assert_eq!(
            fixes(&UnusedOptionalBinding, "if let y = z, let _ = x, y > 1 {}\n"),
            ["if let y = z, x != nil, y > 1 {}\n"]
        );
    }

    #[test]
    fn unusedOptionalBinding_WithANameATypeOrATuple_ReportsNothing() {
        assert_eq!(count(&UnusedOptionalBinding, "if let y = x {}\nif let _: Int = x {}\nif let (_, y) = x {}\n"), 0);
        assert_eq!(count(&UnusedOptionalBinding, "if case let _ = x {}\nlet _ = f()\n"), 0);
    }

    #[test]
    fn unusedOptionalBinding_WithACommentInside_KeepsTheCode() {
        let source = "if let _ = /* why */ x {}\n";
        assert_eq!(count(&UnusedOptionalBinding, source), 1);
        assert_eq!(fixes(&UnusedOptionalBinding, source), [source]);
    }

    #[test]
    fn hashableRequiresHash_WithEveryStoredPropertyInEquals_ReportsNothing() {
        let source = "struct P: Hashable {\n  var a: Int\n  var b: Int\n  static func == (l: P, r: P) -> Bool { l.a == r.a && l.b == r.b }\n}\n";
        assert_eq!(count(&HashableRequiresHash, source), 0);
    }

    #[test]
    fn hashableRequiresHash_WithTheHashInAnExtensionOfNestedType_ReportsNothing() {
        let source = "struct O {\n  struct I: Equatable {\n    var a: Int\n    var b: Int\n    static func == (l: I, r: I) -> Bool { l.a == r.a }\n  }\n}\nextension O.I: Hashable {\n  func hash(into hasher: inout Hasher) { hasher.combine(a) }\n}\n";
        assert_eq!(count(&HashableRequiresHash, source), 0);
    }

    #[test]
    fn recursiveDescription_WithTheDescriptionOfAnotherValue_ReportsNothing() {
        let other = "struct P: CustomStringConvertible {\n  var description: String { \"\\(other)\" }\n}\n";
        let own = "struct P: CustomStringConvertible {\n  var description: String { \"\\(self)\" }\n}\n";
        assert_eq!(count(&RecursiveDescription, other), 0);
        assert_eq!(count(&RecursiveDescription, own), 1);
    }

    #[test]
    fn hashableRequiresHash_WithANonisolatedConformance_SeesHashable() {
        let source = "struct P: nonisolated Hashable {\n  var a: Int\n  var b: Int\n  static func == (l: P, r: P) -> Bool { l.a == r.a }\n}\n";
        assert_eq!(count(&HashableRequiresHash, source), 1);
    }

    #[test]
    fn hashableRequiresHash_WithANestedTypeHashableInAnotherFile_ReportsOnlyThatType() {
        let source = "enum Outer {\n  struct R {\n    var a: Int\n    var b: Int\n    static func == (l: R, r: R) -> Bool { l.a == r.a }\n  }\n}\nenum Other {\n  struct R {\n    var a: Int\n    var b: Int\n    static func == (l: R, r: R) -> Bool { l.a == r.a }\n  }\n}\n";
        let conformance = "extension Outer.R: Hashable {}\n";

        let findings = crate::module::settled(HashableRequiresHash, &[source, conformance]);

        assert_eq!(findings[0].len(), 1);
        assert!(findings[0][0].message.contains("`Outer.R`"), "{}", findings[0][0].message);
    }

    #[test]
    fn hashableRequiresHash_WithTheHashInAnExtensionInAnotherFile_ReportsNothing() {
        let source = "struct P: Hashable {\n  var a: Int\n  var b: Int\n  static func == (l: P, r: P) -> Bool { l.a == r.a }\n}\n";
        let hash = "extension P {\n  func hash(into hasher: inout Hasher) { hasher.combine(a) }\n}\n";
        let other = "extension Q {\n  func hash(into hasher: inout Hasher) {}\n}\n";

        let findings = crate::module::settled(HashableRequiresHash, &[source, hash]);
        let unrelated = crate::module::settled(HashableRequiresHash, &[source, other]);

        assert!(findings[0].is_empty());
        assert_eq!(unrelated[0].len(), 1);
    }

    #[test]
    fn recursiveDescription_WithANonisolatedConformance_SeesTheDescribingType() {
        let source = "struct P: nonisolated CustomStringConvertible {\n  var description: String { \"\\(self)\" }\n}\n";
        assert_eq!(count(&RecursiveDescription, source), 1);
    }

    #[test]
    fn recursiveDescription_WithoutAConformanceInTheRun_ReportsNothing() {
        let source =
            "struct P {\n  var description: String { \"\\(self)\" }\n}\nstruct Q: CustomStringConvertible {}\n";
        assert!(crate::module::settled(RecursiveDescription, &[source])[0].is_empty());
    }

    #[test]
    fn recursiveDescription_WithTheConformanceInAnotherFile_Reports() {
        let source = "struct P {\n  var description: String { \"\\(self)\" }\n}\n";
        let refined = "protocol Labelled: CustomStringConvertible {}\nclass Q {\n  var description: String { String(describing: self) }\n}\nfinal class R: Q {}\n";

        let extended =
            crate::module::settled(RecursiveDescription, &[source, "extension P: CustomStringConvertible {}\n"]);
        let through_protocol =
            crate::module::settled(RecursiveDescription, &[source, "extension P: Labelled {}\n", refined]);
        let unrelated =
            crate::module::settled(RecursiveDescription, &[source, "extension Other: CustomStringConvertible {}\n"]);
        let subclass_only = crate::module::settled(RecursiveDescription, &[refined, "extension R: Labelled {}\n"]);

        assert_eq!(extended[0].len(), 1);
        assert_eq!(through_protocol[0].len(), 1);
        assert!(unrelated[0].is_empty());
        assert!(subclass_only[0].is_empty());
    }

    #[test]
    fn noCountMinusOneRange_WithAClosedRangeEndingBeforeTheCount_ReportsNothing() {
        assert_eq!(
            count(&NoCountMinusOneRange, "let xs = [1]\nlet r = 0..<(xs.count - 1)\nlet s = 0...(xs.count - 2)\n"),
            0
        );
        assert_eq!(count(&NoCountMinusOneRange, "let xs = [1]\nlet r = 0...(xs.count - 1)\n"), 1);
    }

    #[test]
    fn noCountMinusOneRange_WithACountWhoseReceiverIsNotKnownToBeACollection_ReportsNothing() {
        assert_eq!(count(&NoCountMinusOneRange, "let r = 0...(xs.count - 1)\n"), 0);
        assert_eq!(count(&NoCountMinusOneRange, "let xs: [Int]? = nil\nlet r = 0...(xs!.count - 1)\n"), 0);
    }

    #[test]
    fn redundantNilCoalescing_WithoutTryOptional_ReportsNothing() {
        assert_eq!(count(&RedundantNilCoalescing, "let v = group.next() ?? nil\n"), 0);
        assert_eq!(count(&RedundantNilCoalescing, "let v = (try? load()) ?? nil\n"), 1);
    }
}
