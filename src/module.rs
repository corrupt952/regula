use crate::project::{FileTargets, Introduced, Package, Target, TargetKind};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile, TokenKind};
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;

mod query;
pub(crate) use query::{
    ArgumentType, Check, ClosureArgument, ClosureEffect, ClosureOf, ClosureOwner, MemberTypeBatch, Query,
};

#[derive(Default)]
pub(crate) struct Keyed(u64);

impl std::hash::Hasher for Keyed {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn write_u64(&mut self, key: u64) {
        self.0 = key;
    }
}

pub(crate) type KeyMap<V> = HashMap<u64, V, BuildHasherDefault<Keyed>>;
pub(crate) type KeySet<K = u64> = HashSet<K, BuildHasherDefault<Keyed>>;

pub(crate) const UNPLACED: usize = usize::MAX;

const STANDARD_COLLECTIONS: &[&str] = &[
    "Array",
    "ArraySlice",
    "ContiguousArray",
    "Dictionary",
    "Set",
    "String",
    "Substring",
    "UnsafeBufferPointer",
    "UnsafeMutableBufferPointer",
    "UnsafeRawBufferPointer",
    "UnsafeMutableRawBufferPointer",
];

struct UiRoots(Vec<u64>, Box<[u64]>);

#[derive(Default)]
struct Dotted(Vec<u64>);

#[derive(Default)]
pub(crate) struct Declared {
    superclasses: Vec<(u64, u64)>,
    references: Vec<u64>,
    tested_references: u32,
    outside_tests: bool,
    shapes: Option<Box<Shapes>>,
    attributes: Option<Box<AttributeFacts>>,
    types: Vec<TypeFact>,
    type_members: Vec<u64>,
    names: Vec<u64>,
    dotted: Option<Box<Dotted>>,
    keys: Vec<u64>,
    cuts: [u32; 4],
    ui_roots: Option<Box<UiRoots>>,
    pub(crate) package: Option<Box<Package>>,
    environment: Option<Box<EnvironmentFacts>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ScanNeeds(u16);

impl ScanNeeds {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const TEST_REFERENCES: Self = Self(1 << 0);
    pub(crate) const DELEGATES: Self = Self(1 << 1);
    pub(crate) const ENVIRONMENT: Self = Self(1 << 2);
    pub(crate) const CLOSURES: Self = Self(1 << 3);
    pub(crate) const ORDERED: Self = Self(1 << 4);
    pub(crate) const TYPE_SHAPES: Self = Self(1 << 5);
    pub(crate) const CLOSURE_EFFECTS: Self = Self(1 << 6);
    pub(crate) const CHANGES: Self = Self(1 << 7);
    pub(crate) const NOMINALS: Self = Self(1 << 8);
    pub(crate) const LAZY_ROWS: Self = Self(1 << 9);
    pub(crate) const MAIN_HELPERS: Self = Self(1 << 10);
    pub(crate) const LAYOUT_WRITES: Self = Self(1 << 11);
    pub(crate) const PLUS_OPERANDS: Self = Self(1 << 12);
    pub(crate) const EACH: [Self; 13] = [
        Self::TEST_REFERENCES,
        Self::DELEGATES,
        Self::ENVIRONMENT,
        Self::CLOSURES,
        Self::ORDERED,
        Self::TYPE_SHAPES,
        Self::CLOSURE_EFFECTS,
        Self::CHANGES,
        Self::NOMINALS,
        Self::LAZY_ROWS,
        Self::MAIN_HELPERS,
        Self::LAYOUT_WRITES,
        Self::PLUS_OPERANDS,
    ];
    pub(crate) const ALL: Self = {
        let mut union = 0;
        let mut at = 0;
        while at < Self::EACH.len() {
            union |= Self::EACH[at].0;
            at += 1;
        }
        Self(union)
    };

    pub(crate) const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub(crate) const fn has(self, flag: Self) -> bool {
        self.0 & flag.0 != 0
    }
}

pub(crate) enum FlowText {
    Owned(Box<str>),
    File(std::path::PathBuf, std::sync::OnceLock<String>),
}

impl FlowText {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Owned(text) => text,
            Self::File(path, loaded) => loaded.get_or_init(|| std::fs::read_to_string(path).unwrap_or_default()),
        }
    }
}

pub(crate) struct FlowSource {
    pub(crate) text: FlowText,
    pub(crate) bodies: Vec<FlowBody>,
}

pub(crate) struct FlowBody {
    pub(crate) owner: u64,
    pub(crate) name: u64,
    pub(crate) start: u32,
    pub(crate) code: u32,
    pub(crate) end: u32,
    pub(crate) requirement: bool,
    pub(crate) instance: bool,
}

pub(crate) struct DelegateUse<'a> {
    pub(crate) owners: Vec<u64>,
    pub(crate) property: &'a str,
    pub(crate) protocol: u64,
    pub(crate) qualified: u64,
    pub(crate) taking: Vec<(u64, u64)>,
}

#[derive(Default)]
pub(crate) struct DelegateUses {
    pub(crate) registrations: Vec<(u64, u64)>,
    pub(crate) notifications: Vec<(u64, u64)>,
}

struct HeaderTypeFact {
    name: u64,
    swift: u64,
    suffix: u64,
    protocol: bool,
    renamed: bool,
}

#[derive(Default)]
struct EnvironmentFacts {
    providers: Vec<u64>,
    unknown_provider: bool,
}

fn task_caller(file: &SourceFile, start: usize, out: &mut Vec<Box<str>>) {
    let code = &file.code;
    let at = code.partition_point(|&token| file.code_token(token).start() < start);
    if at < 2 || code.get(at).is_none_or(|&token| file.code_text(token) != "Task") {
        return;
    }
    let mut open = at - 1;
    if file.code_text(code[open]) == "in" {
        let Some(back) = (at.saturating_sub(24)..open).rev().find(|&back| file.code_text(code[back]) == "{") else {
            return;
        };
        open = back;
    }
    if file.code_text(code[open]) != "{" || open == 0 {
        return;
    }
    let is_name = |at: usize| matches!(file.code_token(code[at]).kind, TokenKind::Ident | TokenKind::RawIdent);
    let text = |at: usize| file.code_text(code[at]);
    let matching_open = |close: usize| {
        let (opener, closer) = if text(close) == "}" { ("{", "}") } else { ("(", ")") };
        let mut depth = 0usize;
        (close.saturating_sub(400)..=close).rev().find(|&back| {
            if text(back) == closer {
                depth += 1;
            } else if text(back) == opener {
                depth -= 1;
            }
            depth == 0
        })
    };
    let called = |brace: usize| {
        let mut before = brace.checked_sub(1)?;
        if text(before) == ")" {
            before = matching_open(before)?.checked_sub(1)?;
        }
        is_name(before).then(|| text(before).trim_matches('`'))
    };
    if open >= 3 && text(open - 1) == ":" && is_name(open - 2) {
        let label = text(open - 2).trim_matches('`');
        let mut previous = open - 3;
        let mut name = None;
        while text(previous) == "}" {
            let Some(brace) = matching_open(previous) else { break };
            if brace >= 3 && text(brace - 1) == ":" && is_name(brace - 2) && text(brace - 3) == "}" {
                previous = brace - 3;
                continue;
            }
            name = called(brace);
            break;
        }
        if name.is_none() {
            let mut depth = 0usize;
            for back in (open.saturating_sub(400)..open - 2).rev() {
                match text(back) {
                    ")" | "]" | "}" => depth += 1,
                    opener @ ("(" | "[" | "{") => {
                        if depth == 0 {
                            if opener == "(" && back > 0 && is_name(back - 1) {
                                name = Some(text(back - 1).trim_matches('`'));
                            }
                            break;
                        }
                        depth -= 1;
                    }
                    _ => {}
                }
            }
        }
        if let Some(name) = name {
            out.push(format!("{name}:{label}").into());
        }
        return;
    }
    let mut before = open - 1;
    if file.code_text(code[before]) == ")" {
        let mut depth = 0usize;
        let Some(back) = (0..=before).rev().find(|&back| {
            match file.code_text(code[back]) {
                ")" => depth += 1,
                "(" => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0
        }) else {
            return;
        };
        if back == 0 {
            return;
        }
        before = back - 1;
    }
    if matches!(file.code_token(code[before]).kind, TokenKind::Ident | TokenKind::RawIdent) {
        let name = file.code_text(code[before]).trim_matches('`');
        out.push(name.into());
        out.push(format!("{name}\u{1}").into());
    }
}

pub(crate) const VOID_CLOSURE: u64 = 16;
pub(crate) const VALUE_CLOSURE: u64 = 32;
pub(crate) const SHAPE_FLAGS: u64 = 63;

pub(crate) fn labeled_key(name: &str, label: &str) -> u64 {
    labeled_from(name_key(name), label)
}

pub(crate) fn labeled_from(key: u64, label: &str) -> u64 {
    fold(fold(key, "\u{0}"), label)
}

#[cfg(test)]
pub(crate) fn closure_shape(tokens: &[&str]) -> Option<u64> {
    let mut last = None;
    each_parameter(tokens, |parameter, _| last = Some(parameter_shape(parameter)));
    last?
}

fn each_parameter<'a>(tokens: &[&'a str], mut each: impl FnMut(&[&'a str], Option<&'a str>)) {
    let Some(open) = tokens.iter().position(|&token| token == "(") else { return };
    let mut depth = 0usize;
    let mut start = open + 1;
    for (at, &token) in tokens.iter().enumerate().skip(open) {
        let end = match token {
            "(" | "[" | "<" => {
                depth += 1;
                false
            }
            ")" | "]" | ">" => {
                depth = depth.saturating_sub(1);
                depth == 0
            }
            "," => depth == 1,
            _ => false,
        };
        if end {
            if let Some(parameter) = tokens.get(start..at).filter(|parameter| !parameter.is_empty()) {
                each(parameter, parameter_label(parameter));
            }
            start = at + 1;
            if depth == 0 {
                return;
            }
        }
    }
}

pub(crate) fn parameter_facts<'a>(
    tokens: &[&'a str],
    signature: &mut String,
    mut found: impl FnMut(&'a str, u64),
) -> bool {
    signature.clear();
    let mut closures = false;
    each_parameter(tokens, |parameter, label| {
        let shape = parameter_shape(parameter);
        if let (Some(label), Some(shape)) = (label, shape) {
            found(label, shape);
        }
        if !signature.is_empty() {
            signature.push(',');
        }
        signature.push_str(label.unwrap_or("_"));
        signature.push(':');
        signature.push(match shape {
            Some(VOID_CLOSURE) => 'V',
            Some(_) => 'C',
            None => '0',
        });
        closures |= shape.is_some();
    });
    closures
}

fn first_closure_returns_void(signature: &str, unlabeled: usize, labels: &[String]) -> Option<bool> {
    let parameters: Vec<(&str, char)> = signature
        .split(',')
        .filter_map(|parameter| parameter.split_once(':'))
        .map(|(label, kind)| (label, kind.chars().next().unwrap_or('0')))
        .collect();
    let mut filled = vec![false; parameters.len()];
    for label in labels {
        let at = parameters.iter().enumerate().position(|(at, &(known, _))| known == label && !filled[at])?;
        filled[at] = true;
    }
    for _ in 0..unlabeled {
        let at = parameters.iter().enumerate().position(|(at, &(known, _))| known == "_" && !filled[at])?;
        filled[at] = true;
    }
    let target = parameters.iter().enumerate().find(|&(at, &(_, kind))| kind != '0' && !filled[at])?;
    Some(target.1.1 == 'V')
}

fn parameter_label<'a>(parameter: &[&'a str]) -> Option<&'a str> {
    label_before_colon(parameter, |token| *token)
}

fn label_before_colon<'a, T>(parameter: &[T], text: impl Fn(&T) -> &'a str) -> Option<&'a str> {
    let colon = parameter.iter().map(&text).position(|token| token == ":")?;
    let mut tokens = parameter[..colon].iter().map(text);
    let first = loop {
        match tokens.next()? {
            "@" => {
                tokens.next();
            }
            token if token.starts_with('@') => {}
            token => break token,
        }
    };
    (first != "_").then_some(first.trim_matches('`'))
}

fn parameter_shape(parameter: &[&str]) -> Option<u64> {
    parameter_result(parameter).map(result_shape)
}

fn parameter_result<'a, 'b>(parameter: &'a [&'b str]) -> Option<&'a [&'b str]> {
    result_tokens(parameter, |token| *token)
}

fn result_tokens<'a, 'b, T>(parameter: &'a [T], text: impl Fn(&T) -> &'b str) -> Option<&'a [T]> {
    let mut nested = 0usize;
    let mut ty = &parameter[..0];
    for (at, token) in parameter.iter().map(&text).enumerate() {
        match token {
            "(" | "[" | "<" => nested += 1,
            ")" | "]" | ">" => nested = nested.saturating_sub(1),
            ":" if nested == 0 => {
                ty = &parameter[at + 1..];
                break;
            }
            _ => {}
        }
    }
    let mut nested = 0usize;
    let end = ty
        .iter()
        .map(&text)
        .position(|token| {
            match token {
                "(" | "[" | "<" => nested += 1,
                ")" | "]" | ">" => nested = nested.saturating_sub(1),
                _ => {}
            }
            token == "=" && nested == 0
        })
        .unwrap_or(ty.len());
    let mut ty = &ty[..end];
    while let Some(attribute) = ty.first().map(&text)
        && (attribute.starts_with('@') || attribute == "inout" || attribute == "borrowing" || attribute == "consuming")
    {
        ty = &ty[1..];
        if attribute.starts_with('@') && ty.first().map(&text) == Some("(") {
            let mut group = 0usize;
            let skipped = ty
                .iter()
                .map(&text)
                .position(|token| {
                    match token {
                        "(" => group += 1,
                        ")" => group = group.saturating_sub(1),
                        _ => {}
                    }
                    group == 0
                })
                .map_or(ty.len(), |at| at + 1);
            ty = &ty[skipped..];
        }
    }
    while ty.first().map(&text) == Some("(") {
        let mut group = 0usize;
        let close = ty.iter().map(&text).position(|token| {
            match token {
                "(" => group += 1,
                ")" => group = group.saturating_sub(1),
                _ => {}
            }
            group == 0
        })?;
        if close == ty.len() - 1 || (close + 2 == ty.len() && text(&ty[close + 1]) == "?") {
            ty = &ty[1..close];
        } else {
            break;
        }
    }
    let mut nested = 0usize;
    let arrow = ty.iter().map(&text).position(|token| {
        match token {
            "(" | "[" | "<" => nested += 1,
            ")" | "]" | ">" => nested = nested.saturating_sub(1),
            _ => {}
        }
        token == "->" && nested == 0
    })?;
    Some(&ty[arrow + 1..])
}

fn result_shape(returned: &[&str]) -> u64 {
    shape_of_result(returned, |token| *token)
}

fn shape_of_result<'a, T>(returned: &[T], text: impl Fn(&T) -> &'a str) -> u64 {
    let void = match returned {
        [one] => matches!(text(one), "Void" | "Swift.Void" | "Swift::Void"),
        [left, right] => text(left) == "(" && text(right) == ")",
        [module, dot, name] => text(module) == "Swift" && text(dot) == "." && text(name) == "Void",
        _ => false,
    };
    if void { VOID_CLOSURE } else { VALUE_CLOSURE }
}

struct ClosureParameter {
    text: [usize; 3],
    shape: u64,
    effects: u64,
    unqualified_void: bool,
    defaulted: bool,
    variadic: bool,
    view_builder: bool,
    synchronous: bool,
}

const INLINE_CLOSURE: u64 = 1;
const ESCAPING_CLOSURE: u64 = 2;
const ASYNC_CLOSURE: u64 = 4;
const SYNC_CLOSURE: u64 = 8;

fn optional_generic_inner(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let clause =
        syntax.children(node).into_iter().find(|&part| syntax.kind(part) == NodeKind::GenericArgumentClause)?;
    let clause_start = syntax.nodes[clause].start as usize;
    let head: Vec<&str> = file
        .code_of(node)
        .iter()
        .take_while(|&&token| file.code_token(token).start() < clause_start)
        .map(|&token| file.code_text(token).trim_matches('`'))
        .collect();
    let is_optional = matches!(head.as_slice(), ["Optional"] | ["Swift", ".", "Optional"]);
    if !is_optional {
        return None;
    }
    let args = syntax.children(clause);
    (args.len() == 1).then(|| args.first()).flatten()
}

fn typealias_rhs(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax.of_kind(NodeKind::Decl(PortKind::Typealias)).next()?;
    let name = file.code_of(node).first().map(|&token| file.code_text(token).trim_matches('`'))?;
    if !file.decls.iter().any(|decl| {
        decl.kind == DeclKind::Typealias && decl.name.as_deref().is_some_and(|n| n.trim_matches('`') == name)
    }) {
        return None;
    }
    let declared = file.bindings().declared_by(name, syntax.nodes[node].start as usize)?;
    if file.decls[declared].kind != DeclKind::Typealias {
        return None;
    }
    let start = file.decl_start(&file.decls[declared]);
    let decl_node = syntax
        .of_kind(NodeKind::Decl(PortKind::Typealias))
        .find(|&candidate| syntax.nodes[candidate].start as usize == start)?;
    syntax.children(decl_node).into_iter().find(|&part| {
        !matches!(
            syntax.kind(part),
            NodeKind::Attribute | NodeKind::GenericParameterClause | NodeKind::GenericWhereClause
        )
    })
}

fn closure_effects(file: &SourceFile, parameter: usize) -> u64 {
    let syntax = &file.syntax;
    let written = syntax
        .children(parameter)
        .into_iter()
        .find(|&part| !matches!(syntax.kind(part), NodeKind::Attribute | NodeKind::InitializerClause));
    let Some(mut node) = written else { return 0 };
    let mut escaping = false;
    let mut alias_depth = 8usize;
    loop {
        let parts = syntax.children(node);
        node = match syntax.kind(node) {
            NodeKind::AttributedType => {
                escaping |= parts.iter().any(|part| {
                    syntax.kind(part) == NodeKind::Attribute
                        && file.text[syntax.nodes[part].start as usize..syntax.nodes[part].end as usize].trim()
                            == "@escaping"
                });
                let Some(inner) = parts.last() else { return 0 };
                let inner_start = syntax.nodes[inner].start as usize;
                escaping |= file
                    .code_of(node)
                    .iter()
                    .take_while(|&&token| file.code_token(token).start() < inner_start)
                    .any(|&token| file.code_text(token) == "inout");
                inner
            }
            NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => {
                escaping = true;
                let Some(inner) = parts.first() else { return 0 };
                inner
            }
            NodeKind::IdentifierType | NodeKind::MemberType => {
                if let Some(inner) = optional_generic_inner(file, node) {
                    escaping = true;
                    inner
                } else if syntax.kind(node) == NodeKind::IdentifierType
                    && let Some(next_depth) = alias_depth.checked_sub(1)
                    && let Some(rhs) = typealias_rhs(file, node)
                {
                    alias_depth = next_depth;
                    rhs
                } else {
                    return 0;
                }
            }
            NodeKind::TupleType if parts.len() == 1 => {
                let Some(inner) = parts.first().and_then(|element| syntax.children(element).last()) else { return 0 };
                inner
            }
            NodeKind::FunctionType => {
                let covered: Vec<(u32, u32)> =
                    parts.iter().map(|part| (syntax.nodes[part].start, syntax.nodes[part].end)).collect();
                let asynchronous = file
                    .code_of(node)
                    .iter()
                    .filter(|&&token| {
                        let start = file.code_token(token).start() as u32;
                        !covered.iter().any(|&(from, to)| from <= start && start < to)
                    })
                    .map(|&token| file.code_text(token))
                    .take_while(|&text| text != "->")
                    .any(|text| text == "async");
                return (if escaping { ESCAPING_CLOSURE } else { INLINE_CLOSURE })
                    | if asynchronous { ASYNC_CLOSURE } else { SYNC_CLOSURE };
            }
            _ => return 0,
        };
    }
}

impl ClosureParameter {
    fn label<'a>(&self, names: &'a str) -> &'a str {
        &names[self.text[0]..self.text[1]]
    }

    fn written<'a>(&self, names: &'a str) -> Option<&'a str> {
        (self.text[1] < self.text[2]).then(|| &names[self.text[1]..self.text[2]])
    }
}

struct ClosureSignature {
    name: u64,
    owner: u64,
    initializer: bool,
    parameters: std::ops::Range<usize>,
}

#[derive(Clone, Copy)]
struct SignatureSite {
    name: u64,
    owner: u64,
    initializer: bool,
    effects: bool,
}

#[derive(Default)]
struct Signatures {
    entries: Vec<ClosureSignature>,
    parameters: Vec<ClosureParameter>,
    names: String,
}

impl Signatures {
    fn push(&mut self, file: &SourceFile, clause: usize, site: SignatureSite) {
        let SignatureSite { name, owner, initializer, effects } = site;
        let syntax = &file.syntax;
        let children = syntax.children(clause);
        let first = self.parameters.len();
        if children.is_empty() {
            self.entries.push(ClosureSignature { name, owner, initializer, parameters: first..first });
            return;
        }
        let mut protocol = false;
        let scopes = syntax
            .ancestors(clause)
            .inspect(|&scope| protocol |= syntax.kind(scope) == NodeKind::Decl(PortKind::Protocol));
        let generic: Vec<_> = generic_parameter_names(file, scopes).collect();
        let dependent = |name: &str| protocol || generic.contains(&name);
        let names = &mut self.names;
        for node in children.into_iter().filter(|&node| syntax.kind(node) == NodeKind::Parameter) {
            let parts = syntax.children(node);
            let mut after_attributes = 0;
            let mut ty = None;
            let mut defaulted = false;
            let mut view_builder = false;
            for part in parts {
                match syntax.kind(part) {
                    NodeKind::Attribute => {
                        after_attributes = after_attributes.max(syntax.nodes[part].end as usize);
                        view_builder |= matches!(
                            file.text[syntax.nodes[part].start as usize..syntax.nodes[part].end as usize].trim(),
                            "@ViewBuilder" | "@SwiftUI.ViewBuilder"
                        );
                    }
                    NodeKind::IdentifierType | NodeKind::MemberType | NodeKind::OptionalType if ty.is_none() => {
                        ty = Some(part);
                    }
                    NodeKind::InitializerClause => defaulted = true,
                    _ => {}
                }
            }
            let tokens = file.code_of(node);
            let tokens = &tokens[tokens.partition_point(|&token| file.code_token(token).start() < after_attributes)..];
            let text = |token: &u32| file.code_text(*token);
            let written = ty.and_then(|ty| {
                let ty = if syntax.kind(ty) == NodeKind::OptionalType { syntax.children(ty).first()? } else { ty };
                argument_type(file, ty, dependent)
            });
            let result = result_tokens(tokens, text);
            let unqualified_void = matches!(result, Some([token]) if text(token) == "Void");
            let shape = if unqualified_void && generic.contains(&"Void") {
                VALUE_CLOSURE
            } else {
                result.map_or(0, |result| shape_of_result(result, text))
            };
            let written_type: Vec<&str> = tokens.iter().map(text).take_while(|&token| token != "=").collect();
            let synchronous = written_type.contains(&"->")
                && !written_type.iter().any(|&token| matches!(token, "@escaping" | "escaping" | "?" | "!"));
            let start = names.len();
            names.push_str(label_before_colon(tokens, text).unwrap_or("_"));
            let label_end = names.len();
            if let Some((name, swift)) = written {
                if swift {
                    names.push_str("Swift.");
                }
                names.push_str(name);
            }
            self.parameters.push(ClosureParameter {
                text: [start, label_end, names.len()],
                shape,
                effects: if effects { closure_effects(file, node) } else { 0 },
                unqualified_void,
                defaulted,
                variadic: tokens
                    .iter()
                    .map(text)
                    .take_while(|&token| token != "=")
                    .any(|token| matches!(token, "..." | "repeat")),
                view_builder,
                synchronous,
            });
        }
        self.entries.push(ClosureSignature { name, owner, initializer, parameters: first..self.parameters.len() });
    }

    fn push_memberwise<'a>(&mut self, name: u64, properties: impl Iterator<Item = (&'a str, bool)>) {
        let first = self.parameters.len();
        for (label, view_builder) in properties {
            let start = self.names.len();
            self.names.push_str(label);
            let end = self.names.len();
            self.parameters.push(ClosureParameter {
                text: [start, end, end],
                shape: 0,
                effects: 0,
                unqualified_void: false,
                defaulted: false,
                variadic: false,
                view_builder,
                synchronous: false,
            });
        }
        self.entries.push(ClosureSignature {
            name,
            owner: 0,
            initializer: true,
            parameters: first..self.parameters.len(),
        });
    }

    fn extend(&mut self, other: Self) {
        let text_start = self.names.len();
        let parameter_start = self.parameters.len();
        self.names.push_str(&other.names);
        self.parameters.extend(other.parameters.into_iter().map(|mut parameter| {
            parameter.text = parameter.text.map(|offset| offset + text_start);
            parameter
        }));
        self.entries.extend(other.entries.into_iter().map(|mut entry| {
            entry.parameters = entry.parameters.start + parameter_start..entry.parameters.end + parameter_start;
            entry
        }));
    }

    fn named(&self, name: u64) -> impl Iterator<Item = &ClosureSignature> {
        let start = self.entries.partition_point(|entry| entry.name < name);
        self.entries[start..].iter().take_while(move |entry| entry.name == name)
    }
}

/// An unqualified name may refer to a generic parameter or a protocol's associated type.
pub(crate) fn closure_argument_type(file: &SourceFile, node: usize) -> Option<String> {
    let syntax = &file.syntax;
    let (name, swift) = argument_type(file, node, |name| {
        generic_parameter_names(file, syntax.ancestors(node)).any(|parameter| parameter == name)
            || syntax.ancestors(node).any(|scope| syntax.kind(scope) == NodeKind::Decl(PortKind::Protocol))
    })?;
    Some(if swift { format!("Swift.{name}") } else { name.to_string() })
}

fn argument_type(file: &SourceFile, node: usize, dependent: impl Fn(&str) -> bool) -> Option<(&str, bool)> {
    let tokens = file.code_of(node);
    let word = |token| {
        let name: &str = file.code_text(token).trim_matches('`');
        let mut chars = name.chars();
        (chars.next().is_some_and(|first| first.is_alphabetic() || first == '_')
            && chars.all(|c| c.is_alphanumeric() || c == '_'))
        .then_some(name)
    };
    match tokens {
        [module, dot, name] if file.code_text(*module) == "Swift" && file.code_text(*dot) == "." => {
            (!dependent("Swift")).then_some((word(*name)?, true))
        }
        [token] => {
            let name = word(*token)?;
            (!dependent(name)).then_some((name, false))
        }
        _ => None,
    }
}

fn generic_parameter_names(file: &SourceFile, scopes: impl Iterator<Item = usize>) -> impl Iterator<Item = &str> {
    let syntax = &file.syntax;
    scopes
        .filter(move |&scope| matches!(syntax.kind(scope), NodeKind::Decl(_)))
        .flat_map(move |scope| syntax.children(scope))
        .filter(move |&part| syntax.kind(part) == NodeKind::GenericParameterClause)
        .flat_map(move |clause| syntax.children(clause))
        .flat_map(move |parameter| {
            file.code_of(parameter)
                .iter()
                .map(|&token| file.code_text(token))
                .take_while(|&token| token != ":")
                .map(|token| token.trim_matches('`'))
        })
}

fn optional_target(tokens: &[&str]) -> Option<String> {
    let wrapped = match tokens {
        ["Optional", "<", inner @ .., ">"] | [inner @ .., "?" | "!"] => inner,
        _ => return None,
    };
    let wrapped = match wrapped {
        ["(", inner @ .., ")"] => inner,
        whole => whole,
    };
    let wrapped = match wrapped {
        ["any", inner @ ..] => inner,
        whole => whole,
    };
    let target = wrapped.concat();
    let named = target.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_'));
    named.then_some(target)
}

#[derive(Default)]
struct Scratch {
    owners: Vec<Option<u64>>,
    globals: Vec<u64>,
    members: Vec<u64>,
    imports: Vec<u64>,
    functions: Vec<u64>,
    held: Vec<Held>,
    obtained: Vec<(u64, u64)>,
    accepts: Vec<(u64, u64)>,
    ordered: Vec<u64>,
    ordered_calls: Vec<u64>,
    main_calls: Vec<u64>,
    helper_calls: Vec<(u64, u64)>,
    http_members: Vec<u64>,
    returns: Vec<(u64, u64)>,
    stored_types: Vec<(u64, u64)>,
    plus_operands: Vec<u64>,
    changed: Vec<(u64, u64)>,
    called: Vec<(u64, u64)>,
    calls: Vec<(usize, u64)>,
    refs: Vec<ShapeRef>,
    shape_words: Vec<u64>,
    aliases: Vec<(u64, u64, u64, u64)>,
    optional_aliases: Vec<(u64, u64, u64)>,
    clauses: Vec<(u32, usize)>,
    tested: Vec<u64>,
    untested: Vec<u64>,
}

type Held = [u64; 6];

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::default();
}

const TAG: u64 = 3;
const BOOL_FUNCTION: u64 = 1;
const WRITTEN: u64 = 2;
const INTEGER_CONSTANT: u64 = 3;

fn written(file: &SourceFile, node: usize, keys: &mut Vec<u64>) {
    for &token in file.code_of(node) {
        if matches!(file.code_token(token).kind, TokenKind::Ident | TokenKind::RawIdent) {
            keys.push(name_key(file.code_text(token).trim_matches('`')) & !TAG | WRITTEN);
        }
    }
}

fn assigns(file: &SourceFile, operator: usize) -> bool {
    let node = &file.syntax.nodes[operator];
    match node.kind {
        NodeKind::AssignmentExpr => true,
        NodeKind::BinaryOperatorExpr => {
            let operator = file.text[node.start as usize..node.end as usize].trim();
            operator.ends_with('=') && !matches!(operator, "==" | "!=" | "<=" | ">=" | "===" | "!==")
        }
        _ => false,
    }
}

fn is_plain(name: &str) -> bool {
    let word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    matches!(name.as_bytes(), [first, .., last] if word(first) && word(last))
}

fn obtained_from_call(file: &SourceFile, value: usize, obtained: &mut Vec<(u64, u64)>) {
    let syntax = &file.syntax;
    let mut call = value;
    loop {
        match syntax.kind(call) {
            NodeKind::FunctionCallExpr => {
                if let Some((owner, name)) = crate::norms::delegate_assignment(file, call, &[]) {
                    obtained.push((qualified_key(&owner), name_key(name)));
                }
                return;
            }
            NodeKind::TryExpr | NodeKind::AwaitExpr | NodeKind::ForceUnwrapExpr => {
                let children = syntax.children(call);
                if let Some([operand]) = children.exact() {
                    call = operand;
                } else {
                    for operand in children {
                        obtained_from_call(file, operand, obtained);
                    }
                    return;
                }
            }
            _ => return,
        }
    }
}

fn read_uses(file: &SourceFile, needs: ScanNeeds, delegate_owners: bool, scratch: &mut Scratch) -> Vec<Box<str>> {
    let syntax = &file.syntax;
    let references = needs.has(ScanNeeds::TEST_REFERENCES);
    let closures = needs.has(ScanNeeds::CLOSURES);
    let delegates = needs.has(ScanNeeds::DELEGATES) && delegate_owners;
    let ordered = needs.has(ScanNeeds::ORDERED);
    let tests = references.then(|| crate::norms::TestReferences::of(file));
    let mut callers = Vec::new();
    // The parser already indexes the relevant kinds. Each loop reads its slice
    // without visiting the nodes between its entries.
    if references || closures && file.text.match_indices("Task").next().is_some() {
        for index in syntax.of_kind(NodeKind::DeclReferenceExpr) {
            let node = &syntax.nodes[index];
            let (start, end) = (node.start as usize, node.end as usize);
            let text = &file.text[start..end];
            let plain = node.token_to == node.token_from + 1 && is_plain(text);
            let text = if plain { text } else { text.trim() };
            if closures && text == "Task" {
                task_caller(file, start, &mut callers);
            }
            if let Some(tests) = &tests
                && let name = if plain { text } else { crate::norms::bare(text) }
                && let Some((key, tested)) = tests.read(file, name, start, end)
            {
                let simple = if plain { name } else { simple_name(name) };
                let key = if simple.len() == name.len() { key } else { qualified_key(simple) };
                if tested { &mut scratch.tested } else { &mut scratch.untested }.push(key);
            }
        }
    }
    for index in syntax.of_kind(NodeKind::SequenceExpr) {
        let parts = syntax.children(index);
        if let Some([target, operator]) = parts.first_chunk()
            && assigns(file, operator)
        {
            written(file, target, &mut scratch.functions);
        }
        if let Some([target, operator, value]) = parts.exact()
            && syntax.kind(operator) == NodeKind::AssignmentExpr
        {
            if delegates {
                if let Some((owner, name)) = crate::norms::delegate_assignment(file, index, &[target, operator, value])
                {
                    scratch.obtained.push((qualified_key(&owner), name_key(name)));
                }
                obtained_from_call(file, value, &mut scratch.obtained);
            }
            if syntax.kind(target) != NodeKind::BinaryOperatorExpr && syntax.kind(value) != NodeKind::BinaryOperatorExpr
            {
                continue;
            }
        }
        if ordered {
            crate::norms::ordered_operands(
                file,
                parts,
                |owner, member| {
                    if let Some(path) = type_path(&owner) {
                        scratch.ordered.push(member_key(qualified_key(&path), member));
                    }
                },
                |function| scratch.ordered_calls.push(name_key(function)),
            );
        }
    }
    if needs.has(ScanNeeds::MAIN_HELPERS) {
        let (main_calls, helper_calls) = (&mut scratch.main_calls, &mut scratch.helper_calls);
        crate::norms::main_helper_calls(
            file,
            |owner, called| main_calls.push(member_key(qualified_key(owner), called)),
            |owner, caller, called| {
                helper_calls.push((member_key(qualified_key(owner), called), member_key(qualified_key(owner), caller)));
            },
        );
        let http_members = &mut scratch.http_members;
        crate::norms::http_url_members(file, |owner, member| {
            http_members.push(member_key(qualified_key(owner), member))
        });
    }
    for index in syntax.of_kind(NodeKind::InOutExpr).chain(syntax.of_kind(NodeKind::KeyPathExpr)) {
        written(file, index, &mut scratch.functions);
    }
    if delegates {
        // Other calls can only obtain a delegate on an assignment RHS.
        for index in syntax.of_kind(NodeKind::InitializerClause) {
            if let Some(binding) = syntax.parent(index)
                && syntax.kind(binding) == NodeKind::PatternBinding
                && syntax
                    .parent(binding)
                    .and_then(|decl| syntax.parent(decl))
                    .is_some_and(|block| syntax.kind(block) == NodeKind::MemberBlock)
            {
                for value in syntax.children(index) {
                    obtained_from_call(file, value, &mut scratch.obtained);
                }
            }
        }
    }
    callers
}

fn high_bits(key: u64) -> u32 {
    (key >> 32) as u32
}

fn macro_adds_members(file: &SourceFile, first: usize, last: usize) -> bool {
    let mut arguments = file.code_between(first, last).map(|token| file.token_text(token)).skip(2);
    match arguments.next() {
        Some("member") => arguments.any(|text| matches!(text, "init" | "arbitrary")),
        Some("memberAttribute") => true,
        _ => false,
    }
}

fn macro_conformances(file: &SourceFile, first: usize, last: usize) -> Vec<String> {
    let tokens: Vec<&str> = file.code_between(first, last).map(|token| file.token_text(token)).collect();
    let Some(start) = tokens.windows(2).position(|pair| pair == ["conformances", ":"]) else { return Vec::new() };
    let mut found = Vec::new();
    let mut current = String::new();
    let mut at = start + 2;
    while let Some(&text) = tokens.get(at) {
        let labels_next = tokens.get(at + 1) == Some(&":");
        if text == ")" || text == "," || labels_next {
            if !current.is_empty() {
                found.push(std::mem::take(&mut current));
            }
            if text == ")" || labels_next {
                break;
            }
        } else {
            current.push_str(text);
        }
        at += 1;
    }
    found
}

fn written_as(pairs: &[(u64, u64)], key: u64, written: &[String]) -> Option<bool> {
    let first = pairs.partition_point(|&(other, _)| other < key);
    pairs.get(first).is_some_and(|&(other, _)| other == key).then(|| {
        pairs[first..]
            .iter()
            .take_while(|&&(other, _)| other == key)
            .all(|&(_, ty)| written.iter().any(|name| name_key(name) == ty))
    })
}

#[cfg(test)]
fn return_type<'a>(file: &'a SourceFile, decl: &crate::syntax::Decl, buffer: &'a mut String) -> Option<&'a str> {
    type_name(return_written(file, decl, buffer))
}

fn return_written<'a>(file: &'a SourceFile, decl: &crate::syntax::Decl, buffer: &'a mut String) -> &'a str {
    let end = decl.body.map_or(decl.last + 1, |(open, _)| open);
    let mut depth = 0usize;
    let mut returning = false;
    let mut span = 0..0;
    buffer.clear();
    for token in file.code_between(decl.first, end.saturating_sub(1)) {
        let token = &file.tokens[token];
        match (token.text(&file.text), returning) {
            ("(" | "[" | "<", _) => depth += 1,
            (")" | "]" | ">", _) => depth = depth.saturating_sub(1),
            ("->", false) if depth == 0 => {
                returning = true;
                continue;
            }
            ("where", true) if depth == 0 => break,
            _ => {}
        }
        if returning {
            // Keep the concatenated token spelling when comments or whitespace split the span.
            if span.end != token.start() {
                buffer.push_str(&file.text[span.clone()]);
                span.start = token.start();
            }
            span.end = token.end();
        }
    }
    let last = &file.text[span];
    if buffer.is_empty() {
        last
    } else {
        buffer.push_str(last);
        buffer
    }
}

fn returns_bool(file: &SourceFile, decl: &crate::syntax::Decl) -> bool {
    let end = decl.body.map_or(decl.last + 1, |(open, _)| open);
    let Some(tokens) = file.tokens.get(decl.first..end) else { return false };
    let mut tail = tokens.iter().rev().filter(|token| !token.is_comment()).map(|token| token.text(&file.text));
    let Some(last) = tail.next() else { return false };
    if last == ")" {
        return false;
    }
    if last != "Bool" {
        let mut depth = 0usize;
        let boundary = std::iter::once(last).chain(tail.by_ref()).find(|&token| {
            match token {
                ")" | "]" => depth += 1,
                "(" | "[" => depth = depth.saturating_sub(1),
                "where" | "->" if depth == 0 => return true,
                _ => {}
            }
            false
        });
        if boundary != Some("where") || tail.next() != Some("Bool") {
            return false;
        }
    }
    match tail.next() {
        Some("->") => true,
        Some(".") => tail.next() == Some("Swift") && tail.next() == Some("->"),
        _ => false,
    }
}

const SOLE_PLAIN_INITIALIZER: u8 = 1;
const NO_INITIALIZER: u8 = 2;
const INHERITS: u8 = 4;
const HAS_INITIALIZER_SHAPE: u8 = 8;

fn designated_initializers(file: &SourceFile, decl: &crate::syntax::Decl) -> u8 {
    let mut designated = decl
        .children
        .iter()
        .map(|&child| &file.decls[child])
        .filter(|child| child.kind == DeclKind::Init && !child.has_modifier("convenience"));
    let shape = match (designated.next(), designated.next()) {
        (Some(only), None) if only.modifiers.is_empty() && only.attributes.is_empty() => SOLE_PLAIN_INITIALIZER,
        (None, _) => NO_INITIALIZER,
        _ => 0,
    };
    if decl.inherits.is_some() { shape | INHERITS } else { shape }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeKind {
    Extension,
    Struct,
    Enum,
    Class,
    Actor,
    Protocol,
}

struct Shapes {
    words: Box<[u64]>,
    cuts: [u32; 16],
    texts: Option<Box<Texts>>,
    flow: Option<FlowSource>,
}

#[derive(Default)]
struct Texts {
    signatures: Signatures,
    ambiguous_types: Vec<u64>,
    callers: Vec<Box<str>>,
    synchronous_members: Vec<u64>,
}

impl Shapes {
    fn of(scratch: &Scratch, texts: Option<Box<Texts>>, flow: Option<FlowSource>) -> Option<Box<Self>> {
        let sections = [
            scratch.refs.len() * 3,
            scratch.shape_words.len(),
            scratch.aliases.len() * 4,
            scratch.held.len() * 6,
            scratch.obtained.len() * 2,
            scratch.accepts.len() * 2,
            scratch.optional_aliases.len() * 3,
            scratch.ordered.len(),
            scratch.ordered_calls.len(),
            scratch.returns.len() * 2,
            scratch.stored_types.len() * 2,
            scratch.plus_operands.len(),
            scratch.changed.len() * 2,
            scratch.called.len() * 2,
            scratch.main_calls.len(),
            scratch.helper_calls.len() * 2,
            scratch.http_members.len(),
        ];
        let total = sections.iter().sum::<usize>();
        if total == 0 && texts.is_none() && flow.is_none() {
            return None;
        }
        let mut words = Vec::with_capacity(total);
        let mut cuts = [0u32; 16];
        let mut cut = |words: &Vec<u64>, at: usize| cuts[at] = u32::try_from(words.len()).unwrap_or(u32::MAX);
        for shape in &scratch.refs {
            words.extend([
                shape.owner,
                u64::from(shape.start) << 32 | u64::from(shape.stored),
                u64::from(shape.forwards) << 32 | u64::from(shape.cases),
            ]);
        }
        cut(&words, 0);
        words.extend_from_slice(&scratch.shape_words);
        cut(&words, 1);
        words.extend(
            scratch
                .aliases
                .iter()
                .flat_map(|&(alias, target, target_simple, simple)| [alias, target, target_simple, simple]),
        );
        cut(&words, 2);
        words.extend(scratch.held.iter().flatten());
        cut(&words, 3);
        words.extend(scratch.obtained.iter().flat_map(|&(class, name)| [class, name]));
        cut(&words, 4);
        words.extend(scratch.accepts.iter().flat_map(|&(protocol, taken)| [protocol, taken]));
        cut(&words, 5);
        words.extend(scratch.optional_aliases.iter().flat_map(|&(simple, target, alias)| [simple, target, alias]));
        cut(&words, 6);
        words.extend_from_slice(&scratch.ordered);
        cut(&words, 7);
        words.extend_from_slice(&scratch.ordered_calls);
        cut(&words, 8);
        words.extend(scratch.returns.iter().flat_map(|&(function, written)| [function, written]));
        cut(&words, 9);
        words.extend(scratch.stored_types.iter().flat_map(|&(member, written)| [member, written]));
        cut(&words, 10);
        words.extend_from_slice(&scratch.plus_operands);
        cut(&words, 11);
        words.extend(scratch.changed.iter().flat_map(|&(callable, word)| [callable, word]));
        cut(&words, 12);
        words.extend(scratch.called.iter().flat_map(|&(caller, callee)| [caller, callee]));
        cut(&words, 13);
        words.extend_from_slice(&scratch.main_calls);
        cut(&words, 14);
        words.extend(scratch.helper_calls.iter().flat_map(|&(called, caller)| [called, caller]));
        cut(&words, 15);
        words.extend_from_slice(&scratch.http_members);
        Some(Box::new(Self { words: words.into_boxed_slice(), cuts, texts, flow }))
    }

    fn section(&self, at: usize) -> &[u64] {
        let start = if at == 0 { 0 } else { self.cuts[at - 1] as usize };
        let end = self.cuts.get(at).map_or(self.words.len(), |&cut| cut as usize);
        &self.words[start..end]
    }
}

#[derive(Clone, Copy)]
struct ShapeRef {
    owner: u64,
    start: u32,
    stored: u32,
    forwards: u32,
    cases: u32,
}

struct Shape<'a> {
    stored: &'a [u64],
    forwards: &'a [u64],
    cases: &'a [u64],
    types: &'a [u64],
}

impl ShapeRef {
    fn read<'a>(&self, words: &'a [u64]) -> Shape<'a> {
        let start = self.start as usize;
        let forwards = start + self.stored as usize;
        let cases = forwards + 2 * self.forwards as usize;
        let types = cases + self.cases as usize;
        Shape {
            stored: &words[start..forwards],
            forwards: &words[forwards..cases],
            cases: &words[cases..types],
            types: &words[types..types + self.stored as usize],
        }
    }
}

#[derive(Default)]
struct AttributeFacts {
    global_actors: Vec<u64>,
    macros: Vec<(u64, bool)>,
    macro_conformances: Vec<(u64, u64)>,
    wrapped: Vec<u64>,
    types: Vec<(u64, Box<str>)>,
    view_members: Vec<(u64, bool, u64)>,
    observable_types: Vec<u64>,
    main_actor_types: Vec<u64>,
    lazy_rows: Vec<u64>,
    helper_refs: Vec<(u64, u64)>,
}

fn takes_wrapped_value(file: &SourceFile, decl: &crate::syntax::Decl) -> bool {
    if decl.kind != DeclKind::Init || decl.has_modifier("private") || decl.has_modifier("fileprivate") {
        return false;
    }
    let mut tokens = file.code_between(decl.keyword, decl.last).map(|token| file.token_text(token)).skip(1);
    let mut depth = 0usize;
    for text in tokens.by_ref() {
        match text {
            "<" => depth += 1,
            ">" => depth = depth.saturating_sub(1),
            "(" if depth == 0 => break,
            "?" | "!" if depth == 0 => {}
            _ if depth > 0 => {}
            _ => return false,
        }
    }
    tokens.next() == Some("wrappedValue")
}

struct TypeFact {
    name: u64,
    path: u64,
    start: u32,
    members_end: u32,
    count: u16,
    modifiers: u8,
    kind: TypeKind,
    initializer: u8,
    superclass: bool,
}

const HEADER_TYPE_START: u32 = u32::MAX;

const RECORDED_MODIFIERS: [&str; 2] = ["final", "nonisolated"];

const WATCHED_MEMBERS: [&str; 15] = [
    "addObserver",
    "removeObserver",
    "nan",
    "aspectRatio",
    "enumerated",
    "!",
    "onAppear",
    "onChange",
    "onChanged",
    "onEnded",
    "onDisappear",
    "onTapGesture",
    "onLongPressGesture",
    "onSubmit",
    "onGeometryChange",
];

const WATCHED_FUNCTIONS: [&str; 14] = [
    "addObserver",
    "removeObserver",
    "aspectRatio",
    "enumerated",
    "!",
    "onAppear",
    "onChange",
    "onChanged",
    "onEnded",
    "onDisappear",
    "onTapGesture",
    "onLongPressGesture",
    "onSubmit",
    "onGeometryChange",
];

fn watched_function(name: &str) -> bool {
    WATCHED_FUNCTIONS.contains(&name)
        || crate::norms::BUILDER_MODIFIERS.contains(&name)
        || crate::norms::INHERITING_MODIFIERS.contains(&name)
}

fn watched_member(name: &str) -> bool {
    WATCHED_MEMBERS.contains(&name)
        || crate::norms::BUILDER_MODIFIERS.contains(&name)
        || crate::norms::INHERITING_MODIFIERS.contains(&name)
}

const ANY_OWNER: u64 = 0;

const ANY_OPERAND: u64 = 0;

#[cfg(debug_assertions)]
static SEEN_KEYS: std::sync::LazyLock<std::sync::Mutex<KeyMap<String>>> = std::sync::LazyLock::new(Default::default);

#[cfg(debug_assertions)]
fn text_of(key: u64) -> String {
    SEEN_KEYS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        .cloned()
        .unwrap_or_else(|| format!("{key:016x}"))
}

#[cfg(not(debug_assertions))]
fn text_of(_key: u64) -> String {
    String::new()
}

#[cfg(debug_assertions)]
fn record(key: u64, text: impl FnOnce() -> String) -> u64 {
    let text = text();
    let mut seen = SEEN_KEYS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let first = seen.entry(key).or_insert_with(|| text.clone());
    assert_eq!(*first, text, "key {key:016x} is shared by two names");
    key
}

#[cfg(not(debug_assertions))]
#[inline(always)]
fn record(key: u64, _text: impl FnOnce() -> String) -> u64 {
    key
}

pub(crate) fn qualified_key(name: &str) -> u64 {
    record(fold(FNV_OFFSET, name), || name.to_string())
}

fn modifier_key(modifier: &str) -> u64 {
    let name = modifier.split('(').next().unwrap_or(modifier);
    record(fold(FNV_OFFSET, name), || name.to_string())
}

const VALUE: u8 = 1;
const REFERENCE: u8 = 2;
pub(crate) const STRUCT: u8 = 4;
pub(crate) const ENUM: u8 = 8;
pub(crate) const CLASS: u8 = 16;
pub(crate) const ACTOR: u8 = 32;
pub(crate) const PROTOCOL: u8 = 64;
pub(crate) const UNKNOWN: u8 = 128;
pub(crate) const TYPE_KINDS: [&str; 5] = ["struct", "enum", "class", "actor", "protocol"];
const SORT: u8 = VALUE | REFERENCE;
const KINDS: u8 = STRUCT | ENUM | CLASS | ACTOR;

pub(crate) fn name_key(name: &str) -> u64 {
    qualified_key(simple_name(name))
}

const CLASS_BOUNDS: [&str; 3] = ["AnyObject", "class", "NSObjectProtocol"];

const UNBOUND_STANDARD_PROTOCOLS: [&str; 16] = [
    "Equatable",
    "Hashable",
    "Comparable",
    "Identifiable",
    "Codable",
    "Encodable",
    "Decodable",
    "CustomStringConvertible",
    "CustomDebugStringConvertible",
    "Error",
    "Sendable",
    "SendableMetatype",
    "Copyable",
    "Escapable",
    "BitwiseCopyable",
    "CaseIterable",
];

pub(crate) static EMPTY_KEYS: std::sync::LazyLock<[u64; 6]> =
    std::sync::LazyLock::new(|| EMPTY_PROTOCOLS.map(name_key));

pub(crate) const EMPTY_PROTOCOLS: [&str; 6] =
    ["AnyObject", "Sendable", "SendableMetatype", "Copyable", "Escapable", "BitwiseCopyable"];

const RAW_TYPES: &[&str] = &[
    "String",
    "Character",
    "Int",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "UInt",
    "UInt8",
    "UInt16",
    "UInt32",
    "UInt64",
    "Float",
    "Float16",
    "Float80",
    "Double",
    "CGFloat",
];

pub(crate) fn type_path(written: &str) -> Option<String> {
    let mut path = String::new();
    type_components(written, |name| {
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(name);
    })?;
    Some(path)
}

fn type_name(written: &str) -> Option<&str> {
    type_components(written, |_| {})
}

fn type_components<'a>(written: &'a str, mut each: impl FnMut(&'a str)) -> Option<&'a str> {
    let mut text = written.trim();
    while let Some(inner) = text.strip_suffix(['?', '!']) {
        text = inner;
    }
    if let Some(inner) = text.strip_prefix('(')
        && balanced_end(text.as_bytes(), b'(', b')') == Some(text.len())
    {
        return type_components(&inner[..inner.len() - 1], each);
    }
    let mut first = true;
    let mut rest = text;
    loop {
        let (name, after) = match rest.strip_prefix('`') {
            Some(quoted) => {
                let end = quoted.find('`')?;
                (&quoted[..end], &quoted[end + 1..])
            }
            None => {
                let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
                let name = &rest[..end];
                if matches!(name, "Type" | "Protocol") && !first {
                    return None;
                }
                (name, &rest[end..])
            }
        };
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        each(name);
        let after = after.trim_start();
        let after = match after.strip_prefix('<') {
            Some(_) => &after[balanced_end(after.as_bytes(), b'<', b'>')?..],
            None => after,
        };
        let after = after.trim_start();
        match after.strip_prefix('.') {
            Some(next) => {
                rest = next.trim_start();
                first = false;
            }
            None if after.is_empty() => return Some(name),
            None => return None,
        }
    }
}

fn balanced_end(text: &[u8], open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    for (at, &byte) in text.iter().enumerate() {
        if byte == open {
            depth += 1;
        } else if byte == close && !(close == b'>' && at > 0 && text[at - 1] == b'-') {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(at + 1);
            }
        }
    }
    None
}

fn header_kinds(types: &[HeaderTypeFact]) -> KeyMap<u8> {
    let classes: KeySet = types.iter().filter(|kind| !kind.protocol).map(|kind| kind.name).collect();
    let mut kinds: KeyMap<u8> = KeyMap::default();
    for kind in types {
        let key = match (kind.renamed, kind.protocol) {
            (true, _) => kind.swift,
            (false, true) if classes.contains(&kind.name) => kind.suffix,
            _ => kind.swift,
        };
        *kinds.entry(key).or_default() |= if kind.protocol { PROTOCOL } else { CLASS };
    }
    kinds
}

fn simple_name(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(_, name)| name).trim_matches('`')
}

pub(crate) const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

pub(crate) fn fold(hash: u64, text: &str) -> u64 {
    text.bytes().fold(hash, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

pub(crate) fn member_name(decl: &crate::syntax::Decl) -> Option<&str> {
    match decl.kind {
        DeclKind::Init => Some("init"),
        _ => decl.name.as_deref().map(|name| name.trim_matches('`')),
    }
}

fn member_key(owner: u64, member: &str) -> u64 {
    record(fold(fold(owner, "\0"), member), || format!("{}\0{member}", text_of(owner)))
}

fn nominal_member_key_parts(owner: u64, member: &str, suffix: &str) -> u64 {
    record(fold(fold(fold(fold(owner, "\0"), member), suffix), ":nominal"), || {
        format!("{}\0{member}{suffix}:nominal", text_of(owner))
    })
}

fn nominal_member_key(owner: u64, member: &str) -> u64 {
    nominal_member_key_parts(owner, member, "")
}

const PARENT: &str = "super";

const ACCESSED: &str = ":accessed";

const MUTATING: &str = ":mutating";

const STRING_PROTOCOLS: &[&str] = &[
    "StringProtocol",
    "RangeReplaceableCollection",
    "BidirectionalCollection",
    "Collection",
    "Sequence",
    "TextOutputStream",
    "TextOutputStreamable",
    "Hashable",
    "Equatable",
    "Comparable",
    "CustomStringConvertible",
    "CustomDebugStringConvertible",
    "LosslessStringConvertible",
    "CustomReflectable",
    "ExpressibleByStringLiteral",
    "ExpressibleByExtendedGraphemeClusterLiteral",
    "ExpressibleByUnicodeScalarLiteral",
    "ExpressibleByStringInterpolation",
    "Encodable",
    "Decodable",
    "CodingKeyRepresentable",
    "MirrorPath",
    "Sendable",
];

fn mutating_method_key(method: &str) -> u64 {
    nominal_member_key_parts(0, method, MUTATING)
}

fn nominal_returns_key_parts(function: &str, suffix: &str) -> u64 {
    record(fold(fold(fold(FNV_OFFSET, function), suffix), "():nominal"), || format!("{function}{suffix}():nominal"))
}

fn nominal_returns_key(function: &str) -> u64 {
    nominal_returns_key_parts(function, "")
}

pub(crate) fn static_member_key(owner: &str, member: &str) -> u64 {
    member_key(qualified_key(owner), member)
}

pub(crate) fn without_isolation(entry: &str) -> &str {
    entry
        .strip_prefix("nonisolated")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(entry, str::trim_start)
}

pub(crate) fn inherited(clause: &str) -> impl Iterator<Item = &str> {
    inherited_paths(clause).filter_map(|path| {
        let name = path.rsplit('.').next()?.trim_matches('`');
        (!name.is_empty()).then_some(name)
    })
}

pub(crate) fn inherited_paths(clause: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    clause
        .split(move |c: char| {
            match c {
                '<' | '(' | '[' => depth += 1,
                '>' | ')' | ']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && matches!(c, ',' | '&')
        })
        .filter_map(|entry| {
            let mut entry = entry.trim();
            while let Some(rest) = entry.strip_prefix('@') {
                entry = rest.split_once(char::is_whitespace).map_or("", |(_, after)| after).trim_start();
            }
            let entry = without_isolation(entry);
            if entry.starts_with('~') {
                return None;
            }
            let entry = entry.strip_prefix("any ").unwrap_or(entry).trim_start();
            let path = entry.split(['<', ' ', '\n', '\t']).next()?;
            (!path.is_empty()).then_some(path)
        })
}

pub(crate) fn named_in(file: &SourceFile) -> Vec<u64> {
    names_with_prefix(file, "XCUI", "")
}

pub(crate) fn metric_names_in(file: &SourceFile) -> Vec<u64> {
    names_with_prefix(file, "XCT", "Metric")
}

#[expect(
    clippy::disallowed_methods,
    reason = "XCUIAutomation prefixes every name it declares with `XCUI`, and XCTest names every metric `XCT…Metric`"
)]
fn names_with_prefix(file: &SourceFile, prefix: &str, suffix: &str) -> Vec<u64> {
    let imports: Vec<(usize, usize)> = file
        .decls
        .iter()
        .filter(|decl| decl.kind == DeclKind::Import)
        .map(|decl| (file.tokens[decl.first].start(), file.tokens[decl.last].end()))
        .collect();
    let text = file.text.as_bytes();
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut names: Vec<u64> = file
        .text
        .match_indices(prefix)
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || !word(text[at - 1]))
        .filter(|&at| !imports.iter().any(|&(start, end)| (start..end).contains(&at)))
        .map(|at| {
            let end = text[at..].iter().position(|&byte| !word(byte)).map_or(text.len(), |length| at + length);
            &file.text[at..end]
        })
        .filter(|name| name.ends_with(suffix))
        .map(name_key)
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn simple_environment_type(written: &str) -> Option<String> {
    let path = type_path(written)?;
    let mut components = path.split('.');
    let name = components.next()?.trim_matches('`');
    if components.next().is_some() {
        return None;
    }
    (!name.is_empty()).then(|| name.to_string())
}

fn environment_owner(file: &SourceFile, token: usize) -> Option<(usize, String)> {
    file.decls
        .iter()
        .enumerate()
        .filter(|(_, decl)| {
            matches!(
                decl.kind,
                DeclKind::Class | DeclKind::Struct | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
            ) && decl.first <= token
                && token <= decl.last
        })
        .min_by_key(|(_, decl)| decl.last.saturating_sub(decl.first))
        .and_then(|(index, decl)| {
            let name = decl.name.as_ref()?;
            Some((index, name.rsplit('.').next()?.to_string()))
        })
}

fn expression_call_type(tokens: &[&str]) -> Option<String> {
    let open = tokens.iter().position(|&token| token == "(")?;
    let path = &tokens[..open];
    if path.is_empty()
        || path.iter().enumerate().any(|(index, token)| {
            if index % 2 == 0 {
                !token.chars().all(|character| character.is_alphanumeric() || character == '_' || character == '`')
            } else {
                *token != "."
            }
        })
    {
        return None;
    }
    simple_environment_type(&path.concat())
}

fn environment_declared_value_type(file: &SourceFile, name: &str, expected_owner: Option<&str>) -> Option<String> {
    let mut found: Option<String> = None;
    let mut any = false;
    for decl in &file.decls {
        if !matches!(decl.kind, DeclKind::Var | DeclKind::Let)
            || decl.name.as_deref() != Some(name) && !decl.names.iter().any(|candidate| candidate == name)
        {
            continue;
        }
        if let Some(expected_owner) = expected_owner {
            let owner = decl.parent.and_then(|parent| file.decls.get(parent)).and_then(|owner| owner.name.as_deref());
            if owner.map(|owner| owner.rsplit('.').next().unwrap_or(owner)) != Some(expected_owner) {
                continue;
            }
        }
        any = true;
        let ty = decl.type_annotation.as_deref().and_then(simple_environment_type).or_else(|| {
            let (first, last) = decl.value?;
            let tokens: Vec<&str> = file.code_between(first, last).map(|token| file.token_text(token)).collect();
            expression_call_type(&tokens)
        });
        let ty = ty?;
        if found.as_ref().is_some_and(|known| known != &ty) {
            return None;
        }
        found = Some(ty);
    }
    any.then_some(found?)
}

fn environment_expression_type(file: &SourceFile, expression: &[u32]) -> Option<String> {
    let mut tokens: Vec<&str> = expression.iter().map(|&token| file.code_text(token)).collect();
    while matches!(tokens.first(), Some(&"try" | &"await" | &"consume" | &"copy")) {
        tokens.remove(0);
    }
    while tokens.len() >= 2 && tokens.first() == Some(&"(") && tokens.last() == Some(&")") {
        tokens.remove(0);
        tokens.pop();
    }
    let location = *expression.first()? as usize;
    let owner = environment_owner(file, location).map(|(_, owner)| owner);
    match tokens.as_slice() {
        ["Self"] | ["self"] => owner,
        [name] if name.chars().all(|character| character.is_alphanumeric() || character == '_' || character == '`') => {
            environment_declared_value_type(file, name.trim_matches('`'), None)
        }
        [receiver, ".", member] => {
            let expected_owner = if matches!(*receiver, "Self" | "self") { owner.as_deref() } else { Some(*receiver) };
            environment_declared_value_type(file, member.trim_matches('`'), expected_owner)
        }
        _ => expression_call_type(&tokens),
    }
}

fn collect_environment_providers(file: &SourceFile, declared: &mut Declared) {
    // Both method spellings share this word. Check actual code tokens only at
    // matching offsets to preserve the gate for comments and escaped names.
    if !file.text.match_indices("environment").any(|(start, _)| {
        let at = file.code.partition_point(|&token| file.code_token(token).start() < start);
        file.code.get(at).is_some_and(|&token| {
            file.code_token(token).start() == start
                && matches!(file.code_text(token), "environmentObject" | "environment")
        })
    }) {
        return;
    }
    let syntax = &file.syntax;
    for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
        let Some([mut callee, arguments]) = syntax.children(call).first_chunk() else { continue };
        if syntax.kind(callee) == NodeKind::GenericSpecializationExpr
            && let Some(inner) = syntax.children(callee).first()
        {
            callee = inner;
        }
        if syntax.kind(callee) != NodeKind::MemberAccessExpr {
            continue;
        }
        let callee_tokens = file.code_of(callee);
        let Some((&member, preceding)) = callee_tokens.split_last() else { continue };
        if preceding.last().is_none_or(|&dot| file.code_text(dot) != ".") {
            continue;
        }
        let method = file.code_text(member).trim_matches('`');
        if !matches!(method, "environmentObject" | "environment") || syntax.kind(arguments) != NodeKind::ArgumentList {
            continue;
        }
        let Some([argument]) = syntax.children(arguments).exact() else { continue };
        match environment_expression_type(file, file.code_of(argument)) {
            Some(ty) => declared.environment.get_or_insert_default().providers.push(name_key(&ty)),
            None => declared.environment.get_or_insert_default().unknown_provider = true,
        }
    }
}

impl Declared {
    pub(crate) fn of_header(
        text: &[u8],
        cleaned: &mut Vec<u8>,
        found: &mut Vec<crate::headers::Header>,
    ) -> Option<Self> {
        if !crate::headers::declares_types(text) {
            return None;
        }
        found.clear();
        crate::headers::parse_header_into(text, cleaned, found);
        let mut declared = Self::default();
        let renamed = crate::cdecl::objc_swift_names(cleaned);
        for header in found.iter() {
            if header.superclass
                && !header.parsed.protocol
                && let Some(first) = header.parsed.parents.first()
            {
                declared.superclasses.push((name_key(first), name_key(&header.parsed.name)));
            }
            let protocol = match header.parsed.imported {
                crate::headers::Imported::Protocol => true,
                crate::headers::Imported::Class if header.parsed.initializers.is_some() => false,
                _ => continue,
            };
            let swift = renamed.iter().find(|(name, _)| *name == header.parsed.name).map(|(_, swift)| swift.as_str());
            if swift.is_some_and(str::is_empty) {
                continue;
            }
            let name = qualified_key(&header.parsed.name);
            let mapped = qualified_key(swift.unwrap_or(&header.parsed.name));
            let suffix = u32::try_from(declared.names.len()).unwrap_or(u32::MAX);
            declared.names.push(qualified_key(&format!("{}Protocol", header.parsed.name)));
            declared.types.push(TypeFact {
                name,
                path: mapped,
                members_end: suffix,
                start: HEADER_TYPE_START,
                count: u16::from(swift.is_some()),
                modifiers: 0,
                kind: if protocol { TypeKind::Protocol } else { TypeKind::Class },
                initializer: 0,
                superclass: false,
            });
        }
        Some(declared)
    }

    fn globals(&self) -> &[u64] {
        &self.keys[..self.cuts[0] as usize]
    }

    fn members(&self) -> &[u64] {
        &self.keys[self.cuts[0] as usize..self.cuts[1] as usize]
    }

    pub(crate) fn imports(&self) -> &[u64] {
        &self.keys[self.cuts[1] as usize..self.cuts[2] as usize]
    }

    fn functions(&self) -> &[u64] {
        &self.keys[self.cuts[2] as usize..self.cuts[3] as usize]
    }

    pub(crate) fn without_imports(mut self) -> Self {
        let [globals, members, imports, functions] = self.cuts.map(|cut| cut as usize);
        self.keys.drain(members..imports);
        self.cuts = [globals, members, members, functions - (imports - members)]
            .map(|cut| u32::try_from(cut).unwrap_or(u32::MAX));
        self.keys.shrink_to_fit();
        if let Some(texts) = self.shapes.as_mut().and_then(|shapes| shapes.texts.as_mut()) {
            texts.callers = Vec::new();
        }
        self
    }

    pub(crate) fn of(file: &SourceFile) -> Self {
        Self::scan(file, true)
    }

    pub(crate) fn scan(file: &SourceFile, reads_package: bool) -> Self {
        Self::scan_with(file, reads_package, ScanNeeds::ALL)
    }

    #[cfg(test)]
    pub(crate) fn scan_references(file: &SourceFile, reads_package: bool, references: bool) -> Self {
        let needs = if references { ScanNeeds::ALL } else { ScanNeeds::ALL.without(ScanNeeds::TEST_REFERENCES) };
        Self::scan_with(file, reads_package, needs)
    }

    pub(crate) fn scan_with(file: &SourceFile, reads_package: bool, needs: ScanNeeds) -> Self {
        let mut declared = Self::default();
        let delegates = needs.has(ScanNeeds::DELEGATES);
        let closures = needs.has(ScanNeeds::CLOSURES);
        let closure_effects = needs.has(ScanNeeds::CLOSURE_EFFECTS);
        let type_shapes = needs.has(ScanNeeds::TYPE_SHAPES);
        let nominals = needs.has(ScanNeeds::NOMINALS);
        let plus_operands = needs.has(ScanNeeds::PLUS_OPERANDS);
        let references = needs.has(ScanNeeds::TEST_REFERENCES);
        if needs.has(ScanNeeds::ENVIRONMENT) {
            collect_environment_providers(file, &mut declared);
        }
        let mut scratch = SCRATCH.take();
        scratch.globals.clear();
        scratch.members.clear();
        scratch.imports.clear();
        scratch.functions.clear();
        scratch.held.clear();
        scratch.obtained.clear();
        scratch.accepts.clear();
        scratch.ordered.clear();
        scratch.ordered_calls.clear();
        scratch.main_calls.clear();
        scratch.helper_calls.clear();
        scratch.http_members.clear();
        scratch.returns.clear();
        scratch.stored_types.clear();
        scratch.plus_operands.clear();
        scratch.changed.clear();
        scratch.called.clear();
        scratch.calls.clear();
        scratch.refs.clear();
        scratch.shape_words.clear();
        scratch.aliases.clear();
        scratch.optional_aliases.clear();
        scratch.tested.clear();
        scratch.untested.clear();
        let mut texts: Option<Box<Texts>> = None;
        let mut imports_xctest = false;
        let mut delegate_owners = false;
        let syntax = &file.syntax;
        scratch.clauses.clear();
        if closures {
            scratch.clauses.extend(syntax.of_kind(NodeKind::ParameterClause).filter_map(|clause| {
                let declaration = syntax.parent(syntax.parent(clause)?)?;
                matches!(syntax.kind(declaration), NodeKind::Decl(PortKind::Func | PortKind::Init))
                    .then_some((syntax.nodes[declaration].start, clause))
            }));
            scratch.clauses.sort_unstable();
        }
        let changes = needs.has(ScanNeeds::CHANGES);
        if changes {
            scratch.calls.extend(syntax.of_kind(NodeKind::FunctionCallExpr).filter_map(|call| {
                let callee = crate::norms::callee_name(file, syntax.children(call).first()?, true)?;
                Some((syntax.nodes[call].start as usize, name_key(callee)))
            }));
            scratch.calls.sort_unstable();
        }
        let clauses = scratch.clauses.as_slice();
        let mut return_buffer = String::new();
        let mut flow_bodies = Vec::new();
        let owner_keys = &mut scratch.owners;
        owner_keys.clear();
        owner_keys.reserve(file.decls.len());
        for (index, decl) in file.decls.iter().enumerate() {
            let outer = decl.parent.and_then(|parent| owner_keys[parent]);
            let key = if !decl.children.is_empty()
                || decl.kind.is_type()
                || matches!(decl.kind, DeclKind::Extension | DeclKind::Typealias)
            {
                match (outer, decl.name.as_deref()) {
                    (Some(outer), Some(name)) => {
                        Some(record(fold(fold(outer, "."), name), || format!("{}.{name}", text_of(outer))))
                    }
                    (None, Some(name)) => Some(qualified_key(name)),
                    (outer, None) => outer,
                }
            } else {
                None
            };
            owner_keys.push(key);
            imports_xctest |= decl.kind == DeclKind::Import && decl.name.as_deref() == Some("XCTest");
            let function = if decl.kind == DeclKind::Func {
                decl.name.as_deref().map(|name| (name, name_key(name)))
            } else {
                None
            };
            if delegates {
                delegate_owners |= matches!(
                    decl.kind,
                    DeclKind::Class | DeclKind::Struct | DeclKind::Actor | DeclKind::Enum | DeclKind::Extension
                );
                if let Some(held) = crate::norms::held_at(file, index)
                    && let (Some(owner), Some(simple), Some(token)) =
                        (owner_keys[held.owner], &file.decls[held.owner].name, decl.name_token)
                {
                    let start = file.tokens[token].start() as u64;
                    let end = file.tokens[token].end() as u64;
                    scratch.held.push([
                        owner,
                        name_key(simple),
                        name_key(held.name),
                        name_key(&held.protocol),
                        qualified_key(&held.protocol),
                        (start << 32) | end,
                    ]);
                }
                let requirement = decl.kind == DeclKind::Func
                    && decl.parent.is_some_and(|parent| file.decls[parent].kind == DeclKind::Protocol);
                let flow_name = match decl.kind {
                    DeclKind::Init => Some("init"),
                    DeclKind::Subscript => Some("subscript"),
                    _ => decl.name.as_deref(),
                };
                if let Some(name) = flow_name
                    && (requirement
                        || (decl.body.is_some()
                            && matches!(decl.kind, DeclKind::Func | DeclKind::Init | DeclKind::Subscript))
                        || (decl.context == Context::TypeBody
                            && decl.kind.is_property()
                            && (decl.body.is_some() || decl.value.is_some())))
                    && matches!(decl.context, Context::File | Context::TypeBody)
                {
                    flow_bodies.push(FlowBody {
                        owner: outer.unwrap_or(0),
                        name: function.map_or_else(|| name_key(name), |(_, key)| key),
                        start: u32::try_from(file.decl_start(decl)).unwrap_or(u32::MAX),
                        code: u32::try_from(
                            decl.body
                                .or(decl.value)
                                .map_or(file.decl_start(decl), |(body, _)| file.tokens[body].start()),
                        )
                        .unwrap_or(u32::MAX),
                        end: u32::try_from(file.decl_end(decl)).unwrap_or(u32::MAX),
                        requirement,
                        instance: decl.context == Context::TypeBody && !decl.is_static(),
                    });
                }
                if requirement && let Some(protocol) = decl.parent.and_then(|parent| file.decls[parent].name.as_deref())
                {
                    let protocol = name_key(protocol);
                    crate::norms::parameter_types(file, index, |written, _| {
                        if !matches!(written, "Any" | "AnyObject") {
                            scratch.accepts.push((protocol, name_key(written)));
                        }
                    });
                }
            }
            if closures {
                let shaped = match decl.kind {
                    DeclKind::Func => decl.name.as_deref(),
                    DeclKind::Init => decl
                        .parent
                        .and_then(|parent| file.decls[parent].name.as_deref())
                        .map(|name| name.split('<').next().unwrap_or(name).rsplit('.').next().unwrap_or(name).trim()),
                    _ => None,
                };
                if let Some(name) = shaped {
                    let start = file.decl_start(decl);
                    let after = clauses.partition_point(|&(at, _)| at as usize <= start);
                    if let Some(&(at, clause)) = clauses[..after].last()
                        && at as usize == start
                    {
                        let site = SignatureSite {
                            name: function.map_or_else(|| name_key(name), |(_, key)| key) & !SHAPE_FLAGS,
                            owner: if closure_effects && decl.kind == DeclKind::Func { outer.unwrap_or(0) } else { 0 },
                            initializer: decl.kind == DeclKind::Init,
                            effects: closure_effects,
                        };
                        texts.get_or_insert_default().signatures.push(file, clause, site);
                        if decl.kind == DeclKind::Func
                            && let Some(owner) = decl.parent.and_then(|parent| file.decls[parent].name.as_deref())
                            && let Some(texts) = texts.as_mut()
                            && let Some(entry) = texts.signatures.entries.last()
                        {
                            let owner = qualified_key(
                                owner.split('<').next().unwrap_or(owner).rsplit('.').next().unwrap_or(owner).trim(),
                            );
                            let parameters = &texts.signatures.parameters[entry.parameters.clone()];
                            let method = member_key(owner, name);
                            if parameters.last().is_some_and(|parameter| parameter.synchronous) {
                                texts.synchronous_members.push(member_key(method, "\0last"));
                            }
                            for parameter in parameters.iter().filter(|parameter| parameter.synchronous) {
                                texts
                                    .synchronous_members
                                    .push(member_key(method, parameter.label(&texts.signatures.names)));
                            }
                        }
                    }
                }
                if decl.kind == DeclKind::Struct
                    && let Some(name) = decl.name.as_deref()
                    && !decl.children.iter().any(|&child| file.decls[child].kind == DeclKind::Init)
                {
                    let properties: Vec<_> = decl
                        .children
                        .iter()
                        .map(|&child| &file.decls[child])
                        .filter(|child| {
                            child.is_stored_instance_property()
                                && (child.kind != DeclKind::Let || child.value.is_none())
                        })
                        .collect();
                    if properties.iter().any(|property| property.has_attribute("@ViewBuilder")) {
                        let name = name.split('<').next().unwrap_or(name).rsplit('.').next().unwrap_or(name).trim();
                        texts.get_or_insert_default().signatures.push_memberwise(
                            name_key(name) & !SHAPE_FLAGS,
                            properties.iter().map(|property| {
                                (property.name.as_deref().unwrap_or("_"), property.has_attribute("@ViewBuilder"))
                            }),
                        );
                    }
                }
                if (matches!(decl.kind, DeclKind::Typealias | DeclKind::AssociatedType)
                    || decl.kind.is_type() && decl.parent.is_some())
                    && let Some(name) = &decl.name
                {
                    texts.get_or_insert_default().ambiguous_types.push(name_key(name));
                }
            }
            if decl.kind == DeclKind::Import
                && let Some(name) = decl.name.as_deref()
            {
                let module = qualified_key(name.split('.').next().unwrap_or(name));
                if !scratch.imports.contains(&module) {
                    scratch.imports.push(module);
                }
            }
            if matches!(
                decl.kind,
                DeclKind::Struct
                    | DeclKind::Enum
                    | DeclKind::Class
                    | DeclKind::Actor
                    | DeclKind::Extension
                    | DeclKind::Protocol
            ) && !decl.children.is_empty()
                && decl.name.is_some()
                && let Some(owner) = owner_keys[index]
            {
                declared.type_members.extend(
                    decl.children
                        .iter()
                        .filter_map(|&child| member_name(&file.decls[child]))
                        .map(|name| member_key(owner, name)),
                );
                if decl.kind != DeclKind::Protocol {
                    scratch.members.extend(
                        decl.children
                            .iter()
                            .flat_map(|&child| {
                                let child = &file.decls[child];
                                child
                                    .name
                                    .as_deref()
                                    .into_iter()
                                    .chain(child.names.iter().map(String::as_str))
                                    .filter(|name| child.kind == DeclKind::Func || !watched_function(name))
                            })
                            .filter(|name| watched_member(name))
                            .map(|name| member_key(ANY_OWNER, name)),
                    );
                }
            }
            if let Some((name, key)) = function {
                let is_file = decl.context == Context::File;
                let is_member = decl.kind == DeclKind::Func && decl.context == Context::TypeBody && outer.is_some();
                if is_file || is_member {
                    let written = return_written(file, decl, &mut return_buffer);
                    if let Some(ty) = type_name(written) {
                        let ty_key = name_key(ty);
                        if is_file {
                            scratch.returns.push((key, ty_key));
                        }
                        if is_member && let Some(owner) = outer {
                            scratch.stored_types.push((member_key(owner, name), ty_key));
                        }
                    }
                    if nominals && decl.kind == DeclKind::Func {
                        for (suffix, nominal) in crate::norms::shapes(written) {
                            let ty = name_key(nominal);
                            if is_member && let Some(owner) = outer {
                                let key = if suffix.is_empty() {
                                    nominal_member_key_parts(owner, name, "()")
                                } else {
                                    record(
                                        fold(fold(fold(fold(fold(owner, "\0"), name), "()"), suffix), ":nominal"),
                                        || format!("{}\0{name}(){suffix}:nominal", text_of(owner)),
                                    )
                                };
                                scratch.stored_types.push((key, ty));
                            } else if is_file {
                                scratch.returns.push((nominal_returns_key_parts(name, suffix), ty));
                            }
                        }
                    }
                }
            }
            if plus_operands && let Some(operand) = crate::norms::plus_operand(file, index) {
                scratch.plus_operands.push(match operand {
                    crate::norms::Operand::Any => ANY_OPERAND,
                    crate::norms::Operand::Named(name) => name_key(name),
                });
            }
            if changes
                && matches!(decl.context, Context::File | Context::TypeBody)
                && let Some(name) = decl.name.as_deref()
                && let Some((open, close)) = match decl.kind {
                    DeclKind::Func => decl.body,
                    DeclKind::Var | DeclKind::Let => decl.value,
                    _ => None,
                }
            {
                let key = name_key(name);
                let (start, end) = (file.tokens[open].start(), file.tokens[close].end());
                let first = scratch.calls.partition_point(|&(at, _)| at < start);
                scratch.called.extend(
                    scratch.calls[first..].iter().take_while(|&&(at, _)| at < end).map(|&(_, callee)| (key, callee)),
                );
                crate::norms::changed_words(file, (start, end), |word, _| {
                    scratch.changed.push((key, name_key(word)));
                    false
                });
            }
            if decl.kind.is_property()
                && decl.context == Context::TypeBody
                && let Some(owner) = outer
                && let Some(written) = decl.type_annotation.as_deref().and_then(type_name)
            {
                let ty = name_key(written);
                for name in decl.names.iter().chain(decl.name.as_ref()) {
                    scratch.stored_types.push((member_key(owner, name), ty));
                }
            }
            if nominals
                && (decl.kind.is_type() || decl.kind == DeclKind::Extension)
                && let Some(owner) = owner_keys[index]
                && let Some(clause) = decl.inherits.as_deref()
            {
                for parent in inherited(clause) {
                    scratch.stored_types.push((nominal_member_key(owner, PARENT), name_key(parent)));
                }
            }
            if nominals
                && decl.kind.is_property()
                && decl.context == Context::TypeBody
                && let Some(owner) = outer
            {
                let plain = crate::norms::plain_storage(file, index);
                for name in decl.names.iter().chain(decl.name.as_ref()) {
                    if !plain {
                        scratch
                            .stored_types
                            .push((nominal_member_key_parts(owner, name, ACCESSED), name_key("accessed")));
                    }
                    if let Some(nominal) = crate::norms::property_nominal(file, index, name) {
                        scratch.stored_types.push((nominal_member_key(owner, name), name_key(nominal)));
                    }
                    if let Some(written) = crate::norms::property_written(file, index, name) {
                        for (suffix, nominal) in crate::norms::shapes(written).filter(|(suffix, _)| !suffix.is_empty())
                        {
                            scratch
                                .stored_types
                                .push((nominal_member_key_parts(owner, name, suffix), name_key(nominal)));
                        }
                    }
                }
            }
            if nominals
                && decl.kind == DeclKind::Func
                && decl.context == Context::TypeBody
                && decl.has_modifier("mutating")
                && !decl.is_static()
                && let Some(name) = decl.name.as_deref()
                && let Some(declared_in) = decl.parent.and_then(|parent| file.decls[parent].name.as_deref())
            {
                scratch.stored_types.push((mutating_method_key(name), name_key(declared_in)));
            }
            if needs.has(ScanNeeds::LAYOUT_WRITES)
                && decl.kind.is_property()
                && decl.context == Context::TypeBody
                && !decl.is_static()
                && let Some(owner) = outer
            {
                let state = crate::norms::holds_view_state(decl);
                let held = crate::norms::held_type(file, decl).map_or(0, |held| name_key(&held));
                if state || held != 0 {
                    let facts = declared.attributes.get_or_insert_default();
                    for name in decl.names.iter().chain(decl.name.as_ref()) {
                        facts.view_members.push((member_key(owner, name), state, held));
                    }
                }
            }
            if let Some((_, key)) = function {
                if returns_bool(file, decl) {
                    scratch.functions.push(key & !TAG | BOOL_FUNCTION);
                } else {
                    scratch.functions.push(u64::from(high_bits(key)) << 32);
                }
            }
            if decl.kind == DeclKind::Let
                && let (Some(name), Some((first, last))) = (decl.name.as_deref(), decl.value)
                && first == last
                && file.tokens[first].kind == crate::syntax::TokenKind::Number
            {
                let key = match (decl.context, decl.parent) {
                    (Context::File, _) => Some(name_key(name)),
                    (Context::TypeBody, Some(owner)) if decl.has_modifier("static") => {
                        owner_keys[owner].map(|owner| member_key(owner, name))
                    }
                    _ => None,
                };
                if let Some(key) = key {
                    scratch.functions.push(key & !TAG | INTEGER_CONSTANT);
                }
            }
            if decl.context == Context::File
                && !matches!(decl.kind, DeclKind::Import | DeclKind::Extension)
                && let Some(name) = &decl.name
            {
                scratch.globals.push(function.map_or_else(|| name_key(name), |(_, key)| key));
            }
            if type_shapes
                && matches!(decl.kind, DeclKind::Struct | DeclKind::Enum)
                && decl.context != Context::CodeBody
                && let Some(owner) = owner_keys[index]
                && let Some(shape) = crate::norms::type_shape(file, index)
            {
                let start = u32::try_from(scratch.shape_words.len()).unwrap_or(u32::MAX);
                scratch.shape_words.extend(shape.stored.iter().map(|&name| name_key(name)));
                for &(from, to) in &shape.forwards {
                    scratch.shape_words.push(name_key(from));
                    scratch.shape_words.push(name_key(to));
                }
                scratch
                    .shape_words
                    .extend(shape.cases.iter().map(|&(case, payload)| name_key(case) & !1 | u64::from(payload)));
                scratch.shape_words.extend(shape.types.iter().map(|written| written.map_or(0, name_key)));
                scratch.refs.push(ShapeRef {
                    owner,
                    start,
                    stored: u32::try_from(shape.stored.len()).unwrap_or(u32::MAX),
                    forwards: u32::try_from(shape.forwards.len()).unwrap_or(u32::MAX),
                    cases: u32::try_from(shape.cases.len()).unwrap_or(u32::MAX),
                });
            }
            if decl.kind == DeclKind::Typealias
                && decl.context != Context::CodeBody
                && let Some(alias) = owner_keys[index]
            {
                let tokens: Vec<&str> = file
                    .code_between(decl.first, decl.last)
                    .skip_while(|&token| file.token_text(token) != "=")
                    .skip(1)
                    .map(|token| file.token_text(token))
                    .collect();
                let generic = file
                    .code_between(decl.first, decl.last)
                    .map(|token| file.token_text(token))
                    .take_while(|&text| text != "=")
                    .any(|text| text == "<");
                if !generic && let Some(target) = optional_target(&tokens) {
                    let simple = decl.name.as_deref().map_or(alias, name_key);
                    scratch.optional_aliases.push((simple, name_key(&target), alias));
                }
                for segment in tokens.split(|&token| token == "&") {
                    let segment = match segment {
                        ["any" | "some", rest @ ..] => rest,
                        whole => whole,
                    };
                    let target = segment.concat();
                    if !target.is_empty()
                        && target.split('.').all(|part| part.chars().all(|c| c.is_alphanumeric() || c == '_'))
                    {
                        let simple = decl.name.as_deref().map_or(alias, name_key);
                        scratch.aliases.push((alias, qualified_key(&target), name_key(&target), simple));
                    }
                }
            }
            if decl.context != Context::CodeBody
                && !decl.attributes.is_empty()
                && let Some(name) = &decl.name
            {
                match decl.kind {
                    DeclKind::Macro => {
                        let adds = decl.attributes.iter().any(|attribute| {
                            attribute.name == "@attached" && macro_adds_members(file, attribute.first, attribute.last)
                        });
                        let facts = declared.attributes.get_or_insert_default();
                        facts.macros.push((name_key(name), adds));
                        for attribute in decl.attributes.iter().filter(|attribute| attribute.name == "@attached") {
                            for protocol in macro_conformances(file, attribute.first, attribute.last) {
                                facts.macro_conformances.push((name_key(name), name_key(&protocol)));
                            }
                        }
                    }
                    DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor => {
                        let facts = declared.attributes.get_or_insert_default();
                        if decl.has_attribute("@globalActor") {
                            facts.global_actors.push(name_key(name));
                        }
                        if decl.has_attribute("@propertyWrapper")
                            && decl.children.iter().any(|&child| takes_wrapped_value(file, &file.decls[child]))
                        {
                            facts.wrapped.push(name_key(name));
                        }
                        if let Some(owner) = owner_keys[index] {
                            for attribute in &decl.attributes {
                                let text = attribute.name.trim_start_matches('@');
                                if !crate::norms::is_inert_attribute(text) {
                                    facts.types.push((owner, text.into()));
                                }
                            }
                            if needs.has(ScanNeeds::LAYOUT_WRITES) && crate::norms::observable_macro(file, decl) {
                                facts.observable_types.push(owner);
                            }
                            if decl.has_attribute("@MainActor") && !decl.has_modifier("nonisolated") {
                                facts.main_actor_types.push(owner);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let Some(name) = &decl.name else { continue };
            let kind = match decl.kind {
                DeclKind::Protocol => TypeKind::Protocol,
                DeclKind::Struct => TypeKind::Struct,
                DeclKind::Enum => TypeKind::Enum,
                DeclKind::Class => TypeKind::Class,
                DeclKind::Actor => TypeKind::Actor,
                DeclKind::Extension => TypeKind::Extension,
                _ => continue,
            };
            let start = declared.names.len();
            let mut superclass = false;
            for (at, path) in inherited_paths(decl.inherits.as_deref().unwrap_or_default()).enumerate() {
                let Some(entry) =
                    path.rsplit('.').next().map(|name| name.trim_matches('`')).filter(|name| !name.is_empty())
                else {
                    continue;
                };
                if at == 0 && kind == TypeKind::Enum && RAW_TYPES.contains(&entry) {
                    continue;
                }
                let simple = name_key(entry);
                let qualified = if path.len() == entry.len() { simple } else { qualified_key(path) };
                superclass |= at == 0 && kind == TypeKind::Class;
                declared.names.extend([simple, qualified]);
                if simple != qualified && !(at == 0 && kind == TypeKind::Class) {
                    declared.dotted.get_or_insert_default().0.push(simple);
                }
            }
            if kind == TypeKind::Protocol && decl.has_attribute("@objc") {
                let object = name_key("AnyObject");
                declared.names.extend([object, object]);
            }
            let count = (declared.names.len() - start) / 2;
            let before = declared.names.len();
            if kind != TypeKind::Extension
                && decl.context != Context::CodeBody
                && decl.modifiers.iter().any(|modifier| RECORDED_MODIFIERS.contains(&modifier.as_str()))
                && owner_keys[index].is_some()
            {
                declared.names.extend(
                    decl.modifiers
                        .iter()
                        .filter(|modifier| RECORDED_MODIFIERS.contains(&modifier.as_str()))
                        .map(|modifier| modifier_key(modifier)),
                );
            }
            let modifiers = declared.names.len() - before;
            declared.types.push(TypeFact {
                name: name_key(name),
                path: owner_keys[index].unwrap_or(0),
                start: u32::try_from(start).unwrap_or(u32::MAX),
                members_end: u32::try_from(declared.type_members.len()).unwrap_or(u32::MAX),
                count: u16::try_from(count).unwrap_or(u16::MAX),
                modifiers: u8::try_from(modifiers).unwrap_or(u8::MAX),
                kind,
                initializer: if kind == TypeKind::Class && decl.context != Context::CodeBody {
                    designated_initializers(file, decl) | HAS_INITIALIZER_SHAPE
                } else {
                    0
                },
                superclass,
            });
        }
        if needs.has(ScanNeeds::LAZY_ROWS) {
            for (index, name) in crate::norms::lazy_row_names(file) {
                if let Some(owner) = owner_keys[index] {
                    declared.attributes.get_or_insert_default().lazy_rows.push(member_key(owner, name));
                }
            }
            for (index, name) in crate::norms::helper_reference_names(file) {
                let decl = &file.decls[index];
                if let (Some(owner), Some(helper)) = (decl.parent.and_then(|parent| owner_keys[parent]), &decl.name) {
                    declared
                        .attributes
                        .get_or_insert_default()
                        .helper_refs
                        .push((member_key(owner, name), member_key(owner, helper)));
                }
            }
        }
        let mut callers = read_uses(file, needs, delegate_owners, &mut scratch);
        if !callers.is_empty() {
            callers.sort_unstable();
            callers.dedup();
            texts.get_or_insert_default().callers = callers;
        }
        // Keep source spans while the parsed file is still available. The run index
        // can then open selected bodies without walking every parameterized method here.
        let flow = (delegates && (!flow_bodies.is_empty() || !scratch.held.is_empty())).then(|| FlowSource {
            text: match &file.location {
                Some(path) if file.text_on_disk => FlowText::File(path.clone(), std::sync::OnceLock::new()),
                _ => FlowText::Owned(file.text.as_str().into()),
            },
            bodies: flow_bodies,
        });
        declared.shapes = Shapes::of(&scratch, texts, flow);
        declared.outside_tests = !references;
        if references {
            for list in [&mut scratch.tested, &mut scratch.untested] {
                list.sort_unstable();
                list.dedup();
            }
            declared.tested_references = u32::try_from(scratch.tested.len()).unwrap_or(u32::MAX);
            declared.references = Vec::with_capacity(scratch.tested.len() + scratch.untested.len());
            declared.references.extend_from_slice(&scratch.tested);
            declared.references.extend_from_slice(&scratch.untested);
        }
        let classes: Vec<u64> = if imports_xctest {
            file.decls
                .iter()
                .filter(|decl| decl.kind == DeclKind::Class)
                .filter_map(|decl| decl.name.as_deref())
                .map(name_key)
                .collect()
        } else {
            Vec::new()
        };
        if !classes.is_empty() {
            declared.ui_roots = Some(Box::new(UiRoots(classes, named_in(file).into_boxed_slice())));
        }
        if reads_package && file.path.rsplit('/').next() == Some("Package.swift") {
            declared.package = Some(Box::new(Package::read(file)));
        }
        declared.superclasses.shrink_to_fit();
        declared.type_members.shrink_to_fit();
        declared.types.shrink_to_fit();
        declared.names.shrink_to_fit();
        let globals = scratch.globals.len();
        let members = globals + scratch.members.len();
        let imports = members + scratch.imports.len();
        let functions = imports + scratch.functions.len();
        declared.keys = Vec::with_capacity(functions);
        declared.keys.extend_from_slice(&scratch.globals);
        declared.keys.extend_from_slice(&scratch.members);
        declared.keys.extend_from_slice(&scratch.imports);
        declared.keys.extend_from_slice(&scratch.functions);
        declared.cuts = [globals, members, imports, functions].map(|cut| u32::try_from(cut).unwrap_or(u32::MAX));
        SCRATCH.set(scratch);
        declared
    }
}

// Sparse rows keyed by name. Dense symbol rows below need only the offsets and values.
struct NameRows<T> {
    keys: Vec<u64>,
    rows: Rows<T>,
}

impl<T> Default for NameRows<T> {
    fn default() -> Self {
        Self { keys: Vec::new(), rows: Rows::default() }
    }
}

impl<T> NameRows<T> {
    fn of(mut entries: Vec<(u64, T)>) -> Self {
        entries.sort_unstable_by_key(|&(name, _)| name);
        Self::of_sorted(entries)
    }

    fn of_sorted(entries: Vec<(u64, T)>) -> Self {
        let mut keys = Vec::new();
        let mut rows = Rows::default();
        rows.values.reserve_exact(entries.len());
        for (name, value) in entries {
            if keys.last() != Some(&name) {
                if !keys.is_empty() {
                    rows.end_row();
                }
                keys.push(name);
            }
            rows.values.push(value);
        }
        if !keys.is_empty() {
            rows.end_row();
        }
        Self { keys, rows }
    }

    fn get(&self, name: &u64) -> Option<&[T]> {
        self.keys.binary_search(name).ok().map(|row| self.rows.at(row))
    }

    fn contains_key(&self, name: &u64) -> bool {
        self.keys.binary_search(name).is_ok()
    }

    fn iter(&self) -> impl Iterator<Item = (&u64, &[T])> {
        self.keys.iter().enumerate().map(|(row, name)| (name, self.rows.at(row)))
    }
}

struct Rows<T> {
    ends: Vec<u32>,
    values: Vec<T>,
}

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Self { ends: Vec::new(), values: Vec::new() }
    }
}

impl<T> Rows<T> {
    fn range(&self, row: usize) -> std::ops::Range<u32> {
        let start = row.checked_sub(1).map_or(0, |previous| self.ends[previous]);
        start..self.ends[row]
    }

    fn at(&self, row: usize) -> &[T] {
        let range = self.range(row);
        &self.values[range.start as usize..range.end as usize]
    }

    fn get(&self, row: usize) -> Option<&[T]> {
        (row < self.ends.len()).then(|| self.at(row))
    }

    fn end_row(&mut self) {
        self.ends.push(u32::try_from(self.values.len()).unwrap_or(u32::MAX));
    }
}

impl Rows<NodeId> {
    fn from_edges(rows: usize, mut edges: Vec<(NodeId, NodeId)>) -> Self {
        edges.sort_unstable();
        edges.dedup();
        let mut table = Rows { ends: Vec::with_capacity(rows), values: Vec::with_capacity(edges.len()) };
        let mut edges = edges.into_iter().peekable();
        for row in 0..rows {
            while edges.peek().is_some_and(|&(from, _)| from.0 as usize == row) {
                table.values.extend(edges.next().map(|(_, to)| to));
            }
            table.end_row();
        }
        table
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct SymbolId(u32);

#[derive(Clone, Copy)]
struct TypeRef {
    name: u64,
    path: u64,
}

impl TypeRef {
    fn written(name: &str) -> Self {
        Self { name: name_key(name), path: qualified_key(name) }
    }

    fn simple(name: u64) -> Self {
        Self { name, path: name }
    }
}

struct Symbol {
    name: u64,
    path: u64,
    slot: u32,
    kind: TypeKind,
    initializer: u8,
    superclass: bool,
}

impl Symbol {
    fn kind_bits(&self) -> u8 {
        match self.kind {
            TypeKind::Struct => VALUE | STRUCT,
            TypeKind::Enum => VALUE | ENUM,
            TypeKind::Class => REFERENCE | CLASS,
            TypeKind::Actor => REFERENCE | ACTOR,
            TypeKind::Protocol => PROTOCOL,
            TypeKind::Extension => 0,
        }
    }
}

#[derive(Default)]
struct Symbols {
    entries: Vec<Symbol>,
    names: NameRows<SymbolId>,
    paths: NameRows<SymbolId>,
    inherited: Rows<TypeRef>,
    members: Rows<u64>,
}

impl Symbols {
    fn get(&self, id: SymbolId) -> &Symbol {
        &self.entries[id.0 as usize]
    }

    fn finish(&mut self) {
        let entries = self
            .entries
            .iter()
            .enumerate()
            .map(|(row, symbol)| (SymbolId(u32::try_from(row).unwrap_or(u32::MAX)), symbol));
        self.names = NameRows::of(entries.clone().map(|(id, symbol)| (symbol.name, id)).collect());
        self.paths = NameRows::of(entries.map(|(id, symbol)| (symbol.path, id)).collect());
    }

    fn matching(&self, reference: TypeRef) -> &[SymbolId] {
        if reference.path != reference.name {
            self.paths.get(&reference.path).unwrap_or_default()
        } else {
            self.names.get(&reference.name).unwrap_or_default()
        }
    }
}

// A source symbol has one node per target that compiles it. Edges are resolved in
// that target, so traversing through a shared file keeps the selected ancestry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct NodeId(u32);

#[derive(Clone, Copy)]
struct PlacedSymbol {
    symbol: SymbolId,
    target: u32,
}

#[derive(Clone, Copy)]
enum Parent {
    Local(NodeId),
    External(u64),
}

#[derive(Default)]
struct Inheritance {
    nodes: Rows<PlacedSymbol>,
    superclasses: Rows<Parent>,
    adopted: Rows<Parent>,
    children: Rows<NodeId>,
    extensions: Rows<NodeId>,
    external_children: NameRows<NodeId>,
}

impl Inheritance {
    fn node(&self, id: NodeId) -> PlacedSymbol {
        self.nodes.values[id.0 as usize]
    }

    fn placements(&self, symbol: SymbolId) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.range(symbol.0 as usize).map(NodeId)
    }

    fn visible_nodes<'a>(
        &'a self,
        index: &'a Index,
        symbols: &'a [SymbolId],
        asked: u32,
        accept: impl Fn(&Symbol) -> bool + 'a,
    ) -> impl Iterator<Item = NodeId> + 'a {
        let own = asked != 0
            && symbols.iter().any(|&id| {
                let symbol = index.symbols.get(id);
                accept(symbol) && index.file_targets.at(symbol.slot as usize).contains(&asked)
            });
        symbols.iter().flat_map(move |&id| {
            self.placements(id).filter({
                let accepted = accept(index.symbols.get(id));
                move |&node| {
                    let declared = self.node(node).target;
                    accepted && if own { asked == declared } else { index.visible_target(asked, declared) }
                }
            })
        })
    }

    fn resolve<'a>(&'a self, index: &'a Index, reference: TypeRef, target: u32) -> impl Iterator<Item = NodeId> + 'a {
        let nominal = |symbol: &Symbol| symbol.kind != TypeKind::Extension;
        let exact = index.symbols.matching(reference);
        let fallback =
            if reference.path != reference.name && exact.is_empty() && !index.alias_paths.contains_key(&reference.path)
            {
                index.symbols.matching(TypeRef::simple(reference.name))
            } else {
                exact
            };
        self.visible_nodes(index, fallback, target, nominal)
    }

    fn build(index: &Index) -> Self {
        let mut graph = Self::default();
        graph.nodes.values.reserve_exact(index.symbols.entries.len());
        graph.nodes.ends.reserve_exact(index.symbols.entries.len());
        for (row, symbol) in index.symbols.entries.iter().enumerate() {
            let symbol_id = SymbolId(u32::try_from(row).unwrap_or(u32::MAX));
            graph.nodes.values.extend(
                index
                    .file_targets
                    .at(symbol.slot as usize)
                    .iter()
                    .map(|&target| PlacedSymbol { symbol: symbol_id, target }),
            );
            graph.nodes.end_row();
        }
        let mut superclasses = Rows::default();
        let mut adopted = Rows::default();
        let mut extensions = Vec::new();
        let mut children = Vec::new();
        let mut external_children = Vec::new();
        for (row, &PlacedSymbol { symbol, target }) in graph.nodes.values.iter().enumerate() {
            let source = NodeId(u32::try_from(row).unwrap_or(u32::MAX));
            let entry = index.symbols.get(symbol);
            if entry.kind == TypeKind::Extension {
                let names = index.symbols.paths.get(&entry.path).unwrap_or_default();
                extensions.extend(
                    graph
                        .visible_nodes(index, names, target, |entry| entry.kind != TypeKind::Extension)
                        .map(|owner| (owner, source)),
                );
            }
            let mut inherit = index.symbols.inherited.at(symbol.0 as usize).iter().copied();
            if entry.superclass
                && let Some(reference) = inherit.next()
            {
                let start = superclasses.values.len();
                for parent in graph.resolve(index, reference, target) {
                    superclasses.values.push(Parent::Local(parent));
                    children.push((parent, source));
                }
                if superclasses.values.len() == start {
                    superclasses.values.push(Parent::External(index.external_name(reference)));
                    external_children.push((reference.name, source));
                }
            }
            superclasses.end_row();
            for reference in inherit {
                let start = adopted.values.len();
                adopted.values.extend(graph.resolve(index, reference, target).map(Parent::Local));
                if adopted.values.len() == start {
                    adopted.values.push(Parent::External(index.external_name(reference)));
                }
            }
            adopted.end_row();
        }
        let nodes = graph.nodes.values.len();
        graph.superclasses = superclasses;
        graph.adopted = adopted;
        graph.children = Rows::from_edges(nodes, children);
        graph.extensions = Rows::from_edges(nodes, extensions);
        graph.external_children = NameRows::of(external_children);
        graph
    }
}

#[derive(Default)]
pub(crate) struct Index {
    subclasses: NameRows<u64>,
    symbols: Symbols,
    inheritance: std::sync::OnceLock<Inheritance>,
    superclass: NameRows<(u32, u64)>,
    header_superclasses: NameRows<(u32, u64)>,
    protocols: NameRows<(u32, u64)>,
    imports: KeySet,
    file_imports: Rows<u64>,
    #[cfg(test)]
    files: usize,
    file_targets: FileTargets,
    environment_providers: Vec<(u64, u32)>,
    unknown_environment_providers: Vec<u32>,
    sees: Vec<u64>,
    sees_words: usize,
    type_modifiers: NameRows<(u32, u64)>,
    kinds: KeyMap<u8>,
    run_type_kinds: KeyMap<u8>,
    header_kinds: KeyMap<u8>,
    bool_functions: Vec<u64>,
    integer_constants: Vec<u64>,
    written: Vec<u64>,
    ordered: Vec<u64>,
    ordered_calls: Vec<u64>,
    main_calls: Vec<u64>,
    helper_calls: Vec<(u64, u64)>,
    http_members: Vec<u64>,
    returns: Vec<(u64, u64)>,
    stored_types: Vec<(u64, u64)>,
    plus_operands: Vec<u64>,
    changed: Vec<(u64, u64)>,
    called: Vec<(u64, u64)>,
    tested_references: Vec<u64>,
    untested_references: Vec<u64>,
    outside_tests: Vec<usize>,
    shape_refs: Vec<ShapeRef>,
    shape_words: Vec<u64>,
    aliases: Vec<(u64, u64, u64)>,
    alias_targets: Vec<(u64, u64, u64)>,
    alias_paths: NameRows<(u32, u64, u64)>,
    optional_aliases: Vec<(u64, u64, u64, u32)>,
    nested_optional_aliases: Vec<u64>,
    signatures: Signatures,
    ambiguous_overload_types: KeySet,
    synchronous_members: Vec<u64>,
    task_callers: Vec<Box<str>>,
    obtained: Vec<(u64, u64)>,
    accepts: Vec<(u64, u64)>,
    delegate_members: Vec<(u64, u64)>,
    delegate_protocols: Vec<u64>,
    delegators: Vec<(u64, u64)>,
    delegate_registrations: Vec<(u64, u64)>,
    adopted: Vec<(u64, u64)>,
    global_actors: KeySet,
    macros: KeyMap<bool>,
    macro_conformances: NameRows<u64>,
    wrapped: Vec<u64>,
    type_attributes: NameRows<Box<str>>,
    view_members: Vec<(u64, bool, u64)>,
    lazy_rows: Vec<u64>,
    helper_refs: Vec<(u64, u64)>,
    observable_types: Vec<u64>,
    main_actor_types: Vec<u64>,
    ui_roots: Vec<(u64, u32, u32)>,
    ui_names: Vec<Box<[u64]>>,
    dotted: KeySet,
    globals: NameRows<usize>,
    watched_members: Vec<u64>,
    modules: Vec<Target>,
    sdk: Option<std::sync::Arc<crate::sdk::Facts>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Conformance {
    Inherited,
    Own,
    Qualified,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TestAncestry {
    XCTest,
    UI,
    Unresolved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Witness {
    Any,
    Known,
    Conformance,
}

#[derive(Clone, Copy)]
struct ExternalSymbols<'a>(&'a crate::sdk::Facts);

impl<'a> ExternalSymbols<'a> {
    fn conforms(self, name: u64, protocol: u64) -> bool {
        self.0.conforms(name, protocol)
    }

    fn objc_class_conforms(self, name: u64, protocol: u64) -> bool {
        self.0.objc().is_some_and(|objc| {
            objc.get(name).is_some_and(|entry| !entry.protocol) && objc.is_or_conforms(name, protocol)
        })
    }

    fn declares(self, name: u64) -> bool {
        self.0.declares(name)
    }

    fn known_type(self, name: u64) -> bool {
        self.0.type_named(name)
    }

    fn value_type(self, path: &str) -> bool {
        self.0.value_type(path)
    }

    fn kinds_of(self, name: u64) -> u8 {
        self.0.kinds_of(name)
    }

    fn type_kinds(self, path: &str, imports: Option<&[u64]>) -> u8 {
        let sdk = self.0.type_kinds(path);
        if sdk == 0 && self.0.c_struct(path, imports) { STRUCT } else { sdk }
    }

    fn class_bound(self, name: u64, include_objc_protocol: bool) -> Option<bool> {
        match self.0.class_bound(name) {
            Some(true) => Some(true),
            _ if include_objc_protocol
                && self.0.objc().and_then(|objc| objc.get(name)).is_some_and(|entry| entry.protocol) =>
            {
                Some(true)
            }
            other => other,
        }
    }

    fn one_designated_initializer(self, class: &str) -> bool {
        self.0.one_designated_initializer(class)
    }

    fn requires(self, name: u64, member: u64) -> bool {
        self.0.requires(name, member)
    }

    fn open_protocol(self, name: u64) -> Option<&'a crate::sdk::Open> {
        self.0.open_protocol(name)
    }

    fn objc_entry(self, name: u64) -> Option<&'a crate::objc::Entry> {
        self.0.objc().and_then(|objc| objc.get(name))
    }
}

impl Index {
    fn external(&self) -> Option<ExternalSymbols<'_>> {
        self.sdk.as_deref().map(ExternalSymbols)
    }
    fn inheritance(&self) -> &Inheritance {
        self.inheritance.get_or_init(|| Inheritance::build(self))
    }

    fn declares_protocol(&self, name: &u64) -> bool {
        self.symbols.names.get(name).into_iter().flatten().any(|&id| self.symbols.get(id).kind == TypeKind::Protocol)
    }

    fn kinds_in(&self, written: TypeRef, target: u32) -> u8 {
        self.visible_symbols(written, target).fold(0, |bits, id| bits | self.symbols.get(id).kind_bits())
    }

    fn visible_symbols(&self, reference: TypeRef, target: u32) -> impl Iterator<Item = SymbolId> + '_ {
        let symbols = self.symbols.matching(reference);
        let local = target != 0
            && symbols.iter().any(|&id| {
                let symbol = self.symbols.get(id);
                symbol.kind != TypeKind::Extension && self.file_targets.at(symbol.slot as usize).contains(&target)
            });
        symbols.iter().copied().filter(move |&id| {
            let symbol = self.symbols.get(id);
            symbol.kind != TypeKind::Extension
                && if local {
                    self.file_targets.at(symbol.slot as usize).contains(&target)
                } else {
                    self.visible(target, symbol.slot)
                }
        })
    }

    fn roots(&self, reference: TypeRef, target: u32) -> impl Iterator<Item = NodeId> + '_ {
        let graph = self.inheritance();
        let symbols = self.symbols.matching(reference);
        let accept = |symbol: &Symbol| symbol.kind != TypeKind::Extension;
        let nominal = graph.visible_nodes(self, symbols, target, accept);
        let has_nominal = graph.visible_nodes(self, symbols, target, accept).next().is_some();
        nominal.chain(graph.visible_nodes(self, symbols, target, move |symbol| {
            (target == 0 || !has_nominal) && symbol.kind == TypeKind::Extension
        }))
    }

    fn conformances_of(&self, node: NodeId, target: u32) -> impl Iterator<Item = Parent> + '_ {
        let graph = self.inheritance();
        std::iter::once(node)
            .chain(graph.extensions.at(node.0 as usize).iter().copied())
            .filter(move |&node| self.visible_target(target, graph.node(node).target))
            .flat_map(|node| graph.adopted.at(node.0 as usize).iter().copied())
    }

    fn node_has_member(&self, node: NodeId, member: &str, target: u32) -> bool {
        let graph = self.inheritance();
        let id = graph.node(node).symbol;
        let key = member_key(self.symbols.get(id).path, member);
        if self.symbol_has_member(id, key) {
            return true;
        }
        graph.extensions.at(node.0 as usize).iter().any(|&extension| {
            let placed = graph.node(extension);
            self.visible_target(target, placed.target) && self.symbol_has_member(placed.symbol, key)
        })
    }

    fn children_of(&self, class: TypeRef, target: u32) -> impl Iterator<Item = NodeId> + '_ {
        let graph = self.inheritance();
        let roots = self.roots(class, target);
        let external = if self.roots(class, target).next().is_none() {
            graph.external_children.get(&class.name).unwrap_or_default()
        } else {
            &[]
        };
        roots
            .flat_map(|node| graph.children.at(node.0 as usize).iter().copied())
            .chain(external.iter().copied().filter(move |&child| self.visible_target(target, graph.node(child).target)))
    }

    fn overridden_below(&self, class: TypeRef, member: &str, target: u32) -> bool {
        let graph = self.inheritance();
        let mut pending: Vec<_> = self.children_of(class, target).collect();
        let mut seen = KeySet::default();
        while let Some(child) = pending.pop() {
            if !seen.insert(child) {
                continue;
            }
            if self.node_has_member(child, member, graph.node(child).target) {
                return true;
            }
            pending.extend_from_slice(graph.children.at(child.0 as usize));
        }
        false
    }

    fn one_designated_initializer(&self, class: &str, target: u32, allow_sdk: bool) -> bool {
        let reference = TypeRef::written(class);
        let mut symbols = self.visible_symbols(reference, target).peekable();
        if symbols.peek().is_some() {
            let mut shapes = symbols.map(|id| self.symbols.get(id).initializer).filter(|&shape| shape != 0).peekable();
            shapes.peek().is_some()
                && shapes.all(|shape| {
                    shape & SOLE_PLAIN_INITIALIZER != 0 || shape & NO_INITIALIZER != 0 && shape & INHERITS == 0
                })
        } else if allow_sdk && self.aliases_named(reference.name).next().is_none() {
            let found = self.external().is_some_and(|ext| ext.one_designated_initializer(class));
            if !found {
                self.gap();
            }
            found
        } else {
            false
        }
    }

    fn parent_name(&self, parent: Parent) -> u64 {
        match parent {
            Parent::Local(node) => self.symbols.get(self.inheritance().node(node).symbol).name,
            Parent::External(name) => name,
        }
    }

    fn conforms_from(&self, pending: &mut Vec<(Parent, bool)>, protocol: u64, target: u32, mode: Conformance) -> bool {
        let graph = self.inheritance();
        let mut seen = KeySet::default();
        let mut refined = KeySet::default();
        while let Some((parent, superclass)) = pending.pop() {
            let name = self.parent_name(parent);
            if name == protocol || target == 0 && self.refines(name, protocol, 0, &mut refined) {
                return true;
            }
            match parent {
                Parent::Local(node) => {
                    let symbol = self.symbols.get(graph.node(node).symbol);
                    if (superclass || symbol.kind == TypeKind::Protocol) && seen.insert(node) {
                        pending.extend(self.conformances_of(node, target).map(|parent| (parent, false)));
                        if superclass {
                            pending.extend(graph.superclasses.at(node.0 as usize).iter().map(|&parent| (parent, true)));
                        }
                    }
                }
                Parent::External(name)
                    if mode != Conformance::Qualified
                        && (superclass || !self.dotted.contains(&name))
                        && self.sdk_conforms(name, protocol) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn type_conforms(&self, name: TypeRef, protocol: u64, target: u32, mode: Conformance) -> bool {
        let graph = self.inheritance();
        if mode == Conformance::Inherited
            && self.kinds_in(name, target) & KINDS == 0
            && self.sdk_conforms(name.name, protocol)
        {
            return true;
        }
        let mut pending = Vec::new();
        for root in self.roots(name, target) {
            let symbol = self.symbols.get(graph.node(root).symbol);
            if symbol.kind == TypeKind::Protocol {
                continue;
            }
            pending.extend(self.conformances_of(root, target).map(|parent| (parent, false)));
            let parents = graph.superclasses.at(root.0 as usize);
            match mode {
                Conformance::Inherited => pending.extend(parents.iter().map(|&parent| (parent, true))),
                Conformance::Own => pending.extend(parents.iter().filter_map(|&parent| match parent {
                    Parent::Local(parent) if self.symbols.get(graph.node(parent).symbol).kind == TypeKind::Protocol => {
                        Some((Parent::Local(parent), false))
                    }
                    _ => None,
                })),
                Conformance::Qualified => {}
            }
        }
        self.conforms_from(&mut pending, protocol, target, mode)
    }

    fn witnesses_in(&self, name: TypeRef, member: &str, target: u32, mode: Witness) -> bool {
        let graph = self.inheritance();
        let roots = self.roots(name, target);
        let mut pending = Vec::new();
        for root in roots {
            match mode {
                Witness::Conformance => pending.extend(self.conformances_of(root, target)),
                _ => pending.push(Parent::Local(root)),
            }
        }
        let mut visited = KeySet::default();
        let mut outside = KeySet::default();
        let wanted = name_key(member);
        while let Some(parent) = pending.pop() {
            match parent {
                Parent::Local(node) if visited.insert(node) => {
                    let symbol = self.symbols.get(graph.node(node).symbol);
                    if symbol.kind == TypeKind::Protocol {
                        let declared = if mode == Witness::Known {
                            // The effect norms use the written protocol's simple name for this message variant.
                            symbol.path == symbol.name
                                && self.symbol_has_member(graph.node(node).symbol, member_key(symbol.path, member))
                        } else {
                            self.node_has_member(node, member, target)
                        };
                        if declared {
                            return true;
                        }
                    }
                    pending.extend(self.conformances_of(node, target));
                    if matches!(mode, Witness::Any | Witness::Known) {
                        pending.extend_from_slice(graph.superclasses.at(node.0 as usize));
                    }
                }
                Parent::External(name)
                    if self.requirement_outside_the_run(
                        name,
                        false,
                        wanted,
                        &mut outside,
                        true,
                        mode == Witness::Known,
                    ) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    pub(crate) fn read_sdk(&mut self, facts: Option<std::sync::Arc<crate::sdk::Facts>>) {
        if let Some(facts) = &facts {
            facts.import(self.imports.iter().copied().collect());
            facts.want_closures(std::mem::take(&mut self.task_callers));
        }
        self.sdk = facts;
    }

    fn prepare_member_types(&self, batch: &MemberTypeBatch) {
        let Some(facts) = &self.sdk else { return };
        let mut prepared = batch.prepared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let sdk = std::sync::Arc::downgrade(facts);
        if !prepared.ptr_eq(&sdk) {
            facts.want_member_types(
                batch.requests.iter().filter(|(owner, member)| self.sdk_member(owner, member)).cloned().collect(),
            );
            *prepared = sdk;
        }
    }

    fn sdk_member(&self, owner: &str, member: &str) -> bool {
        let owner = qualified_key(owner);
        let key = member_key(owner, member);
        let first = self.stored_types.partition_point(|&(other, _)| other < key);
        !self.run_type_kinds.contains_key(&owner)
            && !self.header_kinds.contains_key(&owner)
            && !self.globals.contains_key(&owner)
            && self.stored_types.get(first).is_none_or(|&(other, _)| other != key)
    }

    fn gap(&self) {
        if self.sdk.as_ref().is_some_and(|facts| facts.missing()) {
            crate::sdk::note_gap();
        }
    }

    fn member_nominal(&self, owner: &str, steps: &[String], written: &[String]) -> bool {
        let Some((last, through)) = steps.split_last() else { return false };
        let mut owner = qualified_key(owner);
        for step in through {
            let Some(next) = self.nominal_of(owner, step, &mut KeySet::default()) else { return false };
            owner = next;
        }
        self.nominal_of(owner, last, &mut KeySet::default())
            .is_some_and(|ty| written.iter().any(|name| name_key(name) == ty))
    }

    fn mutating_string_method(&self, owner: &str, method: &str) -> bool {
        let key = mutating_method_key(method);
        let first = self.stored_types.partition_point(|&(other, _)| other < key);
        self.stored_types[first..].iter().take_while(|&&(other, _)| other == key).any(|&(_, declared_in)| {
            declared_in == name_key(owner)
                || STRING_PROTOCOLS.iter().any(|&protocol| name_key(protocol) == declared_in)
                || self.declares_protocol(&declared_in)
        })
    }

    fn accessed_member(&self, owner: &str, steps: &[String]) -> bool {
        let Some((last, through)) = steps.split_last() else { return false };
        let mut owner = qualified_key(owner);
        for step in through {
            let Some(next) = self.nominal_of(owner, step, &mut KeySet::default()) else { return false };
            owner = next;
        }
        self.accessed_of(owner, last, &mut KeySet::default())
    }

    fn accessed_of(&self, owner: u64, member: &str, seen: &mut KeySet) -> bool {
        if !seen.insert(owner) {
            return false;
        }
        let entries = |key: u64| {
            let first = self.stored_types.partition_point(|&(other, _)| other < key);
            self.stored_types[first..].iter().take_while(move |&&(other, _)| other == key).map(|&(_, ty)| ty)
        };
        if entries(nominal_member_key(owner, &format!("{member}{ACCESSED}"))).next().is_some() {
            return true;
        }
        if entries(nominal_member_key(owner, member)).next().is_some() {
            return false;
        }
        entries(nominal_member_key(owner, PARENT)).any(|parent| self.accessed_of(parent, member, seen))
    }

    fn nominal_of(&self, owner: u64, member: &str, seen: &mut KeySet) -> Option<u64> {
        if !seen.insert(owner) {
            return None;
        }
        let entries = |key: u64| {
            let first = self.stored_types.partition_point(|&(other, _)| other < key);
            self.stored_types[first..].iter().take_while(move |&&(other, _)| other == key).map(|&(_, ty)| ty)
        };
        let mut own = entries(nominal_member_key(owner, member));
        if let Some(ty) = own.next() {
            return own.all(|other| other == ty).then_some(ty);
        }
        entries(nominal_member_key(owner, PARENT)).find_map(|parent| self.nominal_of(parent, member, seen))
    }

    fn closure_returns_void(&self, name: &str, call: &ClosureOf) -> bool {
        let key = name_key(name) & !SHAPE_FLAGS;
        let mut shapes = 0;
        for signature in self.closure_signatures(name) {
            shapes |= self.match_closure(signature, call, &|parameter| self.possible_closure_shape(parameter));
            if shapes & VALUE_CLOSURE != 0 {
                return false;
            }
        }
        if let Some(facts) = &self.sdk {
            if let Some(label) = &call.arguments[call.target].label {
                shapes |= facts.closure_shapes(labeled_key(name, label) & !SHAPE_FLAGS);
            } else {
                // SDK signatures describe labels and closure shapes.
                let labels: Vec<_> = call
                    .arguments
                    .iter()
                    .filter_map(|argument| argument.label.as_ref().filter(|label| *label != "_").cloned())
                    .collect();
                let unlabeled = call.arguments.len() - labels.len() - 1;
                for (_, signature) in facts.signatures(key) {
                    match first_closure_returns_void(signature, unlabeled, &labels) {
                        Some(true) => shapes |= VOID_CLOSURE,
                        Some(false) => return false,
                        None => {}
                    }
                }
            }
        }
        if shapes == 0 {
            self.gap();
        }
        shapes == VOID_CLOSURE
    }

    fn view_builder_closure(&self, name: &str, label: Option<&str>) -> bool {
        let names = &self.signatures.names;
        let builds_synchronously = |parameter: &ClosureParameter| parameter.view_builder;
        self.closure_signatures(name).any(|signature| {
            let parameters = &self.signatures.parameters[signature.parameters.clone()];
            signature.initializer
                && match label {
                    Some(label) => parameters
                        .iter()
                        .any(|parameter| parameter.label(names) == label && builds_synchronously(parameter)),
                    None => parameters.last().is_some_and(builds_synchronously),
                }
        })
    }

    fn initializer_labelled(&self, name: &str, label: &str) -> bool {
        let names = &self.signatures.names;
        self.closure_signatures(name).any(|signature| {
            signature.initializer
                && self.signatures.parameters[signature.parameters.clone()]
                    .first()
                    .is_some_and(|parameter| parameter.label(names) == label)
        })
    }

    fn synchronous_closure(&self, name: &str, label: Option<&str>) -> bool {
        let names = &self.signatures.names;
        self.closure_signatures(name).any(|signature| {
            let parameters = &self.signatures.parameters[signature.parameters.clone()];
            match label {
                Some(label) => {
                    parameters.iter().any(|parameter| parameter.label(names) == label && parameter.synchronous)
                }
                None => parameters.last().is_some_and(|parameter| parameter.synchronous),
            }
        })
    }

    fn closure_parameter(
        &self,
        function: &str,
        owner: &ClosureOwner,
        call: &ClosureOf,
        effect: ClosureEffect,
        target: u32,
    ) -> bool {
        let owners: Vec<u64> = match owner {
            ClosureOwner::Type(name) => self.type_and_supertypes(name, target),
            ClosureOwner::Bare(within) => std::iter::once(0)
                .chain(within.as_deref().into_iter().flat_map(|name| self.type_and_supertypes(name, target)))
                .collect(),
        };
        let pick = |parameter: &ClosureParameter| match parameter.effects {
            0 => ESCAPING_CLOSURE | SYNC_CLOSURE,
            effects => effects,
        };
        let mut effects = 0;
        for signature in self.closure_signatures(function).filter(|signature| owners.contains(&signature.owner)) {
            effects |= self.match_closure(signature, call, &pick);
        }
        let (wanted, other) = match effect {
            ClosureEffect::Inline => (INLINE_CLOSURE, ESCAPING_CLOSURE),
            ClosureEffect::Async => (ASYNC_CLOSURE, SYNC_CLOSURE),
        };
        effects & wanted != 0 && effects & other == 0
    }

    fn type_and_supertypes(&self, name: &str, target: u32) -> Vec<u64> {
        let graph = self.inheritance();
        let mut owners = vec![qualified_key(name)];
        let mut pending: Vec<NodeId> = self.roots(TypeRef::written(name), target).collect();
        let mut seen = KeySet::default();
        while let Some(node) = pending.pop() {
            if !seen.insert(node) {
                continue;
            }
            owners.push(self.symbols.get(graph.node(node).symbol).path);
            let parents =
                graph.superclasses.at(node.0 as usize).iter().copied().chain(self.conformances_of(node, target));
            pending.extend(parents.filter_map(|parent| match parent {
                Parent::Local(parent) => Some(parent),
                Parent::External(_) => None,
            }));
        }
        owners
    }

    fn match_closure(
        &self,
        signature: &ClosureSignature,
        call: &ClosureOf,
        pick: &dyn Fn(&ClosureParameter) -> u64,
    ) -> u64 {
        let parameters = &self.signatures.parameters[signature.parameters.clone()];
        let names = &self.signatures.names;
        if parameters.iter().any(|parameter| parameter.variadic) {
            // Pack expansion and variadic argument positions can depend on the call.
            let labels_match = call
                .arguments
                .iter()
                .filter_map(|arg| arg.label.as_deref())
                .all(|label| label == "_" || parameters.iter().any(|parameter| parameter.label(names) == label));
            if !labels_match {
                return 0;
            }
            let label = call.arguments[call.target].label.as_deref();
            return parameters
                .iter()
                .filter(|parameter| {
                    label.is_none_or(|label| label == parameter.label(names))
                        && parameter.written(names).and_then(|name| self.overload_type(name)).is_none()
                })
                .fold(0, |shapes, parameter| shapes | pick(parameter));
        }
        if call.arguments.len() > parameters.len() {
            return 0;
        }
        let mut shapes = self.match_arguments(parameters.iter(), names, &call.arguments, Some(call.target), pick);
        if let [arguments @ .., trailing] = call.arguments.as_slice()
            && trailing.label.is_none()
            && let [earlier @ .., last] = parameters
            && last.defaulted
        {
            // Swift can match a single trailing closure before explicitly written
            // arguments when the parameters after the closure have defaults.
            for (at, parameter) in earlier.iter().enumerate().rev() {
                if parameter.written(names).and_then(|name| self.overload_type(name)).is_none()
                    && self.match_arguments(
                        parameters[..at].iter().chain(&parameters[at + 1..]),
                        names,
                        arguments,
                        None,
                        pick,
                    ) != 0
                {
                    shapes |= pick(parameter);
                }
                if !parameter.defaulted || shapes & VALUE_CLOSURE != 0 {
                    break;
                }
            }
        }
        shapes
    }

    fn match_arguments<'a>(
        &self,
        parameters: impl Iterator<Item = &'a ClosureParameter>,
        names: &str,
        arguments: &[ClosureArgument],
        target: Option<usize>,
        pick: &dyn Fn(&ClosureParameter) -> u64,
    ) -> u64 {
        // Track every ordered argument mapping through defaulted parameters. The mask
        // records the target closure's possible shapes once it has been matched.
        let mut matched = vec![0; arguments.len() + 1];
        matched[0] = VOID_CLOSURE;
        for parameter in parameters {
            let written = parameter.written(names);
            let concrete = written.and_then(|name| self.overload_type(name));
            for position in (0..matched.len()).rev() {
                let previous = matched[position];
                if !parameter.defaulted {
                    matched[position] = 0;
                }
                let Some(argument) = arguments.get(position).filter(|_| previous != 0) else { continue };
                if argument.label.as_deref().is_some_and(|label| label != parameter.label(names))
                    || argument.is_closure && concrete.is_some()
                    || argument.ty.as_ref().zip(concrete).is_some_and(|(ty, expected)| self.incompatible(ty, expected))
                {
                    continue;
                }
                matched[position + 1] |= if Some(position) == target { pick(parameter) } else { previous };
            }
        }
        matched[arguments.len()]
    }

    fn possible_closure_shape(&self, parameter: &ClosureParameter) -> u64 {
        let void = name_key("Void");
        if parameter.shape == VOID_CLOSURE
            && (!parameter.unqualified_void
                || !self.ambiguous_overload_types.contains(&void) && !self.kinds.contains_key(&void))
        {
            VOID_CLOSURE
        } else {
            VALUE_CLOSURE
        }
    }

    fn incompatible(&self, argument: &ArgumentType, expected: (&str, bool)) -> bool {
        match argument {
            ArgumentType::Literal(literal) => {
                // A custom type can adopt an ExpressibleBy*Literal protocol.
                expected.1
                    && match *literal {
                        "Int" | "Double" => matches!(expected.0, "Bool" | "String" | "Character" | "StaticString"),
                        "String" => !matches!(expected.0, "String" | "Character" | "StaticString"),
                        "Bool" => expected.0 != "Bool",
                        _ => false,
                    }
                    && !self.accepts_literal(expected.0, literal)
            }
            ArgumentType::Constructor(name)
                if self.closure_signatures(name).any(|signature| !signature.initializer)
                    || self.globals.get(&name_key(name)).is_some_and(|slots| slots.len() > 1) =>
            {
                false
            }
            ArgumentType::Written(name) | ArgumentType::Constructor(name) => {
                self.overload_type(name).is_some_and(|actual| actual != expected)
            }
        }
    }

    fn accepts_literal(&self, name: &str, literal: &str) -> bool {
        let protocols: &[_] = match literal {
            "Int" => &["ExpressibleByIntegerLiteral", "ExpressibleByFloatLiteral"],
            "Double" => &["ExpressibleByFloatLiteral"],
            "String" => &[
                "ExpressibleByStringLiteral",
                "ExpressibleByExtendedGraphemeClusterLiteral",
                "ExpressibleByUnicodeScalarLiteral",
            ],
            "Bool" => &["ExpressibleByBooleanLiteral"],
            _ => &[],
        };
        self.written_conformances(name_key(name)).any(|entry| {
            protocols.iter().any(|protocol| self.refines(entry, name_key(protocol), 0, &mut KeySet::default()))
        })
    }

    fn closure_signatures(&self, name: &str) -> impl Iterator<Item = &ClosureSignature> {
        self.signatures.named(name_key(name) & !SHAPE_FLAGS)
    }

    // Only distinguish concrete types whose identity is available to the index.
    #[expect(clippy::disallowed_methods, reason = "`Swift.` qualifies a name with the standard library's module")]
    fn overload_type<'a>(&self, written: &'a str) -> Option<(&'a str, bool)> {
        let name = written.strip_prefix("Swift.").unwrap_or(written);
        let library = matches!(name, "Bool" | "StaticString") || name != "CGFloat" && RAW_TYPES.contains(&name);
        if name != written {
            let module = name_key("Swift");
            return (library
                && !self.globals.contains_key(&module)
                && !self.ambiguous_overload_types.contains(&module))
            .then_some((name, true));
        }
        let key = name_key(name);
        if self.ambiguous_overload_types.contains(&key) {
            return None;
        }
        let kind = self.kinds.get(&key).map_or(0, |&kind| kind & KINDS);
        if self.declares_protocol(&key) || library && kind != 0 {
            return None;
        }
        if library {
            return Some((name, true));
        }
        // Subclasses, protocols, and foreign types may involve conversions the index cannot prove.
        (matches!(kind, STRUCT | ENUM | ACTOR) || kind == CLASS && !self.superclass.contains_key(&key))
            .then_some((name, false))
    }

    fn swift_protocol(&self, name: u64) -> bool {
        self.external().is_some_and(|ext| ext.declares(name))
    }

    pub(crate) fn build(files: impl IntoIterator<Item = Declared>) -> Self {
        let mut index = Self::default();
        let mut other_functions = Vec::new();
        let mut header_types = Vec::new();
        let mut flow = Vec::new();
        let mut held = Vec::new();
        let mut superclasses = Vec::new();
        let mut header_superclasses = Vec::new();
        let mut subclasses = Vec::new();
        let mut protocols = Vec::new();
        let mut modifiers = Vec::new();
        let mut macros = Vec::new();
        let mut attributes_by_type = Vec::new();
        let mut globals = Vec::new();
        let mut alias_paths = Vec::new();
        for (slot, mut declared) in files.into_iter().enumerate() {
            let module = u32::try_from(slot).unwrap_or(u32::MAX);
            #[cfg(test)]
            {
                index.files += 1;
            }
            index.file_imports.values.extend_from_slice(declared.imports());
            index.file_imports.end_row();
            index.imports.extend(declared.imports().iter().copied());
            if let Some(environment) = declared.environment.take() {
                index.environment_providers.extend(environment.providers.iter().map(|&ty| (ty, module)));
                if environment.unknown_provider {
                    index.unknown_environment_providers.push(module);
                }
            }
            for &(superclass, class) in &declared.superclasses {
                header_superclasses.push((class, (module, superclass)));
                superclasses.push((class, (module, superclass)));
                subclasses.push((superclass, class));
            }
            let (tested, untested) = declared.references.split_at(declared.tested_references as usize);
            index.tested_references.extend_from_slice(tested);
            index.untested_references.extend_from_slice(untested);
            if declared.outside_tests {
                index.outside_tests.push(slot);
            }
            if let Some(shapes) = declared.shapes.take() {
                let base = u32::try_from(index.shape_words.len()).unwrap_or(u32::MAX);
                let high = |word: u64| u32::try_from(word >> 32).unwrap_or(u32::MAX);
                let low = |word: u64| u32::try_from(word & u64::from(u32::MAX)).unwrap_or(u32::MAX);
                index.shape_refs.extend(shapes.section(0).as_chunks::<3>().0.iter().map(|&[owner, sizes, counts]| {
                    ShapeRef {
                        owner,
                        start: high(sizes) + base,
                        stored: low(sizes),
                        forwards: high(counts),
                        cases: low(counts),
                    }
                }));
                index.shape_words.extend_from_slice(shapes.section(1));
                for &[alias, target, target_simple, simple] in shapes.section(2).as_chunks::<4>().0 {
                    index.aliases.push((target, alias, simple));
                    alias_paths.push((alias, (module, target, target_simple)));
                }
                held.extend(shapes.section(3).as_chunks::<6>().0.iter().map(|&fact| (flow.len(), fact)));
                let pairs =
                    |at: usize| shapes.section(at).as_chunks::<2>().0.iter().map(|&[first, second]| (first, second));
                index.obtained.extend(pairs(4));
                index.accepts.extend(pairs(5));
                index.optional_aliases.extend(
                    shapes
                        .section(6)
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|&[simple, target, alias]| (alias, target, simple, module)),
                );
                index.ordered.extend_from_slice(shapes.section(7));
                index.ordered_calls.extend_from_slice(shapes.section(8));
                index.returns.extend(pairs(9));
                index.stored_types.extend(pairs(10));
                index.plus_operands.extend_from_slice(shapes.section(11));
                index.changed.extend(pairs(12));
                index.called.extend(pairs(13));
                index.main_calls.extend_from_slice(shapes.section(14));
                index.helper_calls.extend(pairs(15));
                index.http_members.extend_from_slice(shapes.section(16));
                flow.extend(shapes.flow);
                if let Some(texts) = shapes.texts {
                    index.signatures.extend(texts.signatures);
                    index.ambiguous_overload_types.extend(texts.ambiguous_types);
                    index.task_callers.extend(texts.callers);
                    index.synchronous_members.extend(texts.synchronous_members);
                }
            }
            if let Some(attributes) = declared.attributes.take() {
                index.global_actors.extend(attributes.global_actors);
                for (name, adds) in attributes.macros {
                    *index.macros.entry(name).or_default() |= adds;
                }
                macros.extend(attributes.macro_conformances);
                index.wrapped.extend(attributes.wrapped);
                index.view_members.extend(attributes.view_members);
                index.lazy_rows.extend(attributes.lazy_rows);
                index.helper_refs.extend(attributes.helper_refs);
                index.observable_types.extend(attributes.observable_types);
                index.main_actor_types.extend(attributes.main_actor_types);
                attributes_by_type.extend(attributes.types);
            }
            let mut member_start = 0;
            for fact in &declared.types {
                if fact.start == HEADER_TYPE_START {
                    header_types.push(HeaderTypeFact {
                        name: fact.name,
                        swift: fact.path,
                        suffix: declared.names[fact.members_end as usize],
                        protocol: fact.kind == TypeKind::Protocol,
                        renamed: fact.count != 0,
                    });
                    continue;
                }
                let start = fact.start as usize;
                let middle = start + 2 * usize::from(fact.count);
                let mut inherited = declared.names[start..middle].as_chunks::<2>().0.iter();
                let symbol = Symbol {
                    name: fact.name,
                    path: fact.path,
                    slot: module,
                    kind: fact.kind,
                    initializer: fact.initializer,
                    superclass: fact.superclass,
                };
                let bits = symbol.kind_bits();
                if bits != 0 {
                    *index.run_type_kinds.entry(fact.path).or_default() |= bits & (KINDS | PROTOCOL);
                    if bits != PROTOCOL {
                        *index.kinds.entry(fact.name).or_default() |= bits;
                    }
                }
                index.symbols.entries.push(symbol);
                index.symbols.inherited.values.extend(inherited.clone().map(|&[name, path]| TypeRef { name, path }));
                index.symbols.inherited.end_row();
                let row = &mut declared.type_members[member_start..fact.members_end as usize];
                row.sort_unstable();
                index.symbols.members.values.extend_from_slice(row);
                index.symbols.members.end_row();
                member_start = fact.members_end as usize;
                if fact.superclass
                    && let Some(&[parent, _]) = inherited.next()
                {
                    superclasses.push((fact.name, (module, parent)));
                    subclasses.push((parent, fact.name));
                }
                modifiers.extend(
                    declared.names[middle..middle + usize::from(fact.modifiers)]
                        .iter()
                        .map(|&modifier| (fact.path, (module, modifier))),
                );
                if fact.kind == TypeKind::Protocol {
                    protocols.extend(inherited.map(|&[parent, _]| (fact.name, (module, parent))));
                } else if !inherited.as_slice().is_empty() {
                    index.adopted.extend(inherited.clone().map(|&[parent, _]| (fact.name, parent)));
                }
            }
            index.dotted.extend(declared.dotted.iter().flat_map(|dotted| dotted.0.iter().copied()));
            if let Some(roots) = declared.ui_roots.take() {
                let names = u32::try_from(index.ui_names.len()).unwrap_or(u32::MAX);
                index.ui_names.push(roots.1);
                index.ui_roots.extend(roots.0.iter().map(|&root| (root, module, names)));
            }
            globals.extend(declared.globals().iter().map(|&name| (name, slot)));
            index.watched_members.extend_from_slice(declared.members());
            for &entry in declared.functions() {
                match entry & TAG {
                    BOOL_FUNCTION => index.bool_functions.push(entry & !TAG),
                    INTEGER_CONSTANT => index.integer_constants.push(entry & !TAG),
                    WRITTEN => index.written.push(entry & !TAG),
                    _ => other_functions.push(high_bits(entry)),
                }
            }
        }
        index.symbols.finish();
        index.superclass = NameRows::of(superclasses);
        index.header_superclasses = NameRows::of(header_superclasses);
        index.subclasses = NameRows::of(subclasses);
        index.protocols = NameRows::of(protocols);
        index.type_modifiers = NameRows::of(modifiers);
        index.macro_conformances = NameRows::of(macros);
        index.type_attributes = NameRows::of(attributes_by_type);
        globals.sort_unstable();
        globals.dedup();
        index.globals = NameRows::of_sorted(globals);
        index.watched_members.sort_unstable();
        index.watched_members.dedup();
        index.view_members.sort_unstable();
        index.view_members.dedup();
        index.lazy_rows.sort_unstable();
        index.lazy_rows.dedup();
        index.helper_refs.sort_unstable();
        index.helper_refs.dedup();
        index.observable_types.sort_unstable();
        index.observable_types.dedup();
        index.main_actor_types.sort_unstable();
        index.main_actor_types.dedup();
        index.synchronous_members.sort_unstable();
        index.synchronous_members.dedup();
        index.shape_refs.sort_unstable_by_key(|shape| shape.owner);
        index.shape_refs.shrink_to_fit();
        index.shape_words.shrink_to_fit();
        index.aliases.sort_unstable();
        index.aliases.shrink_to_fit();
        index.alias_targets = index.aliases.iter().map(|&(target, alias, simple)| (simple, target, alias)).collect();
        index.alias_targets.sort_unstable();
        index.alias_paths = NameRows::of(alias_paths);
        index.optional_aliases.sort_unstable();
        index.optional_aliases.shrink_to_fit();
        index.nested_optional_aliases = index
            .optional_aliases
            .iter()
            .filter(|&&(alias, _, simple, _)| alias != simple)
            .map(|&(_, _, simple, _)| simple)
            .collect();
        index.nested_optional_aliases.sort_unstable();
        index.nested_optional_aliases.dedup();
        index.ui_roots.sort_unstable();
        index.signatures.entries.sort_unstable_by_key(|signature| signature.name);
        index.obtained.sort_unstable();
        index.obtained.dedup();
        index.stored_types.sort_unstable();
        index.stored_types.dedup();
        index.plus_operands.sort_unstable();
        index.plus_operands.dedup();
        for pairs in [&mut index.changed, &mut index.called] {
            pairs.sort_unstable();
            pairs.dedup();
            pairs.shrink_to_fit();
        }
        index.accepts.sort_unstable();
        index.accepts.dedup();
        if index.accepts.is_empty() {
            held.clear();
        }
        let mut candidates = Vec::new();
        let mut types = KeySet::default();
        let mut protocols = KeySet::default();
        let mut pending = Vec::new();
        for (source, [owner, simple, name, held_protocol, qualified_protocol, span]) in held {
            let aliased = index.optional_alias_target(qualified_protocol, None);
            if aliased.is_none() && !index.declares_protocol(&held_protocol) {
                continue;
            }
            let protocol = aliased.unwrap_or(held_protocol);
            types.clear();
            types.insert(simple);
            pending.push(simple);
            while let Some(current) = pending.pop() {
                let parents = index.superclass.get(&current).into_iter().flatten().map(|&(_, parent)| parent);
                let conformed = index.written_conformances(current);
                let refined = index.protocols.get(&current).into_iter().flatten().map(|&(_, parent)| parent);
                for parent in parents.chain(conformed).chain(refined) {
                    if types.insert(parent) {
                        pending.push(parent);
                    }
                }
            }
            protocols.clear();
            protocols.insert(protocol);
            pending.push(protocol);
            while let Some(current) = pending.pop() {
                for &(_, parent) in index.protocols.get(&current).into_iter().flatten() {
                    if protocols.insert(parent) {
                        pending.push(parent);
                    }
                }
            }
            let taken: Vec<(u64, u64)> = protocols
                .iter()
                .flat_map(|&protocol| {
                    let start = index.accepts.partition_point(|&(known, _)| known < protocol);
                    index.accepts[start..].iter().copied().take_while(move |&(known, _)| known == protocol)
                })
                .filter(|&(_, ty)| types.contains(&ty))
                .collect();
            if taken.is_empty() {
                continue;
            }
            let mut owners = vec![owner];
            let mut seen = KeySet::default();
            pending.push(simple);
            while let Some(class) = pending.pop() {
                if seen.insert(class)
                    && let Some(subclasses) = index.subclasses.get(&class)
                {
                    for &subclass in subclasses {
                        owners.push(subclass);
                        owners.extend(
                            index
                                .symbols
                                .names
                                .get(&subclass)
                                .into_iter()
                                .flatten()
                                .copied()
                                .filter(|&id| !index.written_adoptions(id).is_empty())
                                .map(|id| index.symbols.get(id).path),
                        );
                        pending.push(subclass);
                    }
                }
            }
            if owners.iter().any(|&class| index.obtained.binary_search(&(class, name)).is_ok()) {
                continue;
            }
            let (start, end) = ((span >> 32) as usize, (span & u64::from(u32::MAX)) as usize);
            let property = crate::norms::bare(flow[source].text.as_str().get(start..end).unwrap_or(""));
            let qualified = if aliased.is_some() { protocol } else { qualified_protocol };
            let request = DelegateUse { owners, property, protocol, qualified, taking: taken };
            candidates.push((owner, name, qualified_protocol, aliased.is_some(), request));
        }
        let mut notifications = KeySet::default();
        let results = crate::norms::delegate_call(&index, &flow, candidates.iter().map(|entry| &entry.4));
        for result in &results {
            index.delegate_registrations.extend_from_slice(&result.registrations);
            notifications.extend(result.notifications.iter().copied());
        }
        index.delegate_registrations.retain(|method| !notifications.contains(method));
        index.delegate_registrations.sort_unstable();
        index.delegate_registrations.dedup();
        let candidates: Vec<_> = candidates
            .into_iter()
            .zip(results)
            .filter_map(|(candidate, result)| (!result.notifications.is_empty()).then_some(candidate))
            .collect();
        let mut delegate_types: Vec<u64> =
            candidates.iter().filter(|entry| !entry.3).map(|entry| entry.4.protocol).collect();
        delegate_types.sort_unstable();
        let mut by_values = Vec::new();
        let adopted = std::mem::take(&mut index.adopted);
        if !delegate_types.is_empty() {
            by_values.extend(
                adopted
                    .into_iter()
                    .filter(|(adopter, _)| index.kinds.get(adopter).is_some_and(|&kind| kind & VALUE != 0))
                    .map(|(_, protocol)| protocol),
            );
            by_values.sort_unstable();
            by_values.dedup();
        }
        for (owner, name, qualified_protocol, aliased, mut request) in candidates {
            request.taking.retain(|&(_, taken)| delegate_types.binary_search(&taken).is_err());
            if request.taking.is_empty() {
                continue;
            }
            index.delegate_members.push((owner, name));
            if aliased {
                continue;
            }
            index.delegators.extend(request.taking);
            if by_values.binary_search(&request.protocol).is_err() {
                index.delegate_protocols.push(qualified_protocol);
            }
        }
        index.obtained = Vec::new();
        index.accepts = Vec::new();
        index.delegate_members.sort_unstable();
        index.delegate_members.dedup();
        index.delegate_members.shrink_to_fit();
        index.delegate_protocols.sort_unstable();
        index.delegate_protocols.dedup();
        index.delegate_protocols.shrink_to_fit();
        index.delegators.sort_unstable();
        index.delegators.dedup();
        index.delegators.shrink_to_fit();
        other_functions.sort_unstable();
        other_functions.dedup();
        index.bool_functions.sort_unstable();
        index.bool_functions.dedup();
        index.bool_functions.retain(|&key| other_functions.binary_search(&high_bits(key)).is_err());
        index.bool_functions.shrink_to_fit();
        index.integer_constants.sort_unstable();
        index.integer_constants.dedup();
        index.integer_constants.shrink_to_fit();
        index.written.sort_unstable();
        index.written.dedup();
        index.written.shrink_to_fit();
        index.helper_calls.sort_unstable();
        index.helper_calls.dedup();
        index.helper_calls.shrink_to_fit();
        index.http_members.sort_unstable();
        index.http_members.dedup();
        for keys in [&mut index.ordered, &mut index.ordered_calls, &mut index.main_calls] {
            keys.sort_unstable();
            keys.dedup();
            keys.shrink_to_fit();
        }
        index.returns.sort_unstable();
        index.returns.dedup();
        index.returns.shrink_to_fit();
        index.stored_types.shrink_to_fit();
        for list in [&mut index.tested_references, &mut index.untested_references] {
            list.retain(|name| index.globals.contains_key(name));
            list.sort_unstable();
            list.dedup();
            list.shrink_to_fit();
        }
        index.environment_providers.sort_unstable();
        index.environment_providers.dedup();
        index.environment_providers.shrink_to_fit();
        index.unknown_environment_providers.sort_unstable();
        index.unknown_environment_providers.dedup();
        index.unknown_environment_providers.shrink_to_fit();
        index.header_kinds = header_kinds(&header_types);
        index
    }

    fn shapes_of(&self, owner: u64) -> impl Iterator<Item = Shape<'_>> {
        let first = self.shape_refs.partition_point(|shape| shape.owner < owner);
        self.shape_refs[first..]
            .iter()
            .take_while(move |shape| shape.owner == owner)
            .map(|shape| shape.read(&self.shape_words))
    }

    pub(crate) fn asks_for_modules(&self, query: &Query) -> bool {
        match query {
            Query::Global(name) => self.globals.contains_key(&name_key(name)),
            Query::MainActorByDefault
            | Query::IsolationUnsettled
            | Query::NotDeployedFrom(_)
            | Query::ToolsBefore(_)
            | Query::NotLocalizedPackageTarget
            | Query::NotExecutableTarget
            | Query::EnvironmentObjectProvided(_) => true,
            Query::HasMember(owner, member) => self.has_visible_member(qualified_key(owner), member, 0),
            Query::Conforms(name, _)
            | Query::ConformedMember(name, _)
            | Query::ConformsOwn(name, _)
            | Query::ConformsQualified(name, _)
            | Query::DeclaresType(name)
            | Query::OneDesignatedInitializer { class: name, .. }
            | Query::ValueType(name)
            | Query::Protocol(name)
            | Query::WitnessesRequirement(name, _)
            | Query::WitnessesRequirementOf(name, _)
            | Query::RequiresKnown(name, _)
            | Query::ObservableType(name)
            | Query::PlainClass(name) => !self.symbols.matching(TypeRef::written(name)).is_empty(),
            Query::ProtocolWitness(name, _) => self.owner_may_conform(TypeRef::written(name)),
            Query::ViewStateWrite(owner, member, _) => self.view_members_of(owner, member).next().is_some(),
            Query::LazyRows(..) => false,
            Query::Subclassed(name) | Query::OverriddenBelow(name, _) => {
                self.subclasses.contains_key(&name_key(simple_name(name)))
            }
            Query::NotReturningBool(key) => self.kinds.contains_key(key),
            Query::PlusOverloaded(_) => !self.plus_operands.is_empty(),
            Query::ChangesThrough(..) => false,
            Query::Either(first, second) => self.asks_for_modules(first) || self.asks_for_modules(second),
            Query::Not(inner) | Query::WithMemberTypes(_, inner) => self.asks_for_modules(inner),
            Query::StoredOfType { if_unknown, .. } => {
                if_unknown.as_ref().is_some_and(|query| self.asks_for_modules(query))
            }
            Query::TypeModifier(name, _) => self.type_modifiers.contains_key(&qualified_key(name)),
            Query::NotTestCase(class) => {
                self.symbols.names.contains_key(&name_key(class)) || self.superclass.contains_key(&name_key(class))
            }
            Query::UiTestCase(_) => !self.ui_roots.is_empty(),
            Query::UnresolvedAncestry(classes) => classes.iter().any(|class| {
                self.symbols.names.contains_key(&name_key(class)) || self.superclass.contains_key(&name_key(class))
            }),
            Query::WitnessesOutsideTheRun(name, _, first) => {
                !self.symbols.matching(TypeRef::written(name)).is_empty()
                    || self.superclass_ambiguous(first.as_deref().unwrap_or(name))
            }
            Query::AliasOf(name, _) => self.aliases_named(name_key(name)).next().is_some(),
            Query::MacroConforms(..)
            | Query::ClosureReturnsVoid(..)
            | Query::ViewBuilderClosure(..)
            | Query::SynchronousClosure(..)
            | Query::InitializerLabelled(..)
            | Query::HttpMember(..)
            | Query::SynchronousMember(..)
            | Query::ClosureParameter { .. }
            | Query::KnownType(_)
            | Query::ReferenceType(_)
            | Query::DeclaresMember(_)
            | Query::NotIntegerConstants(_)
            | Query::Written(_)
            | Query::OrderedMember(..)
            | Query::OrderedCall(_)
            | Query::MainThreadHelper(..)
            | Query::MainActorType(_)
            | Query::CalledInTests(_)
            | Query::CalledOutsideTests(_)
            | Query::ComparesStored(..)
            | Query::CasesWithoutPayload(..)
            | Query::ReturnsType(..)
            | Query::MemberNominal(..)
            | Query::AccessedMember(..)
            | Query::MutatingStringMethod(..)
            | Query::ReturnNominal(..)
            | Query::AliasMember(..)
            | Query::GlobalActor(_)
            | Query::KnownAttribute(_)
            | Query::MacroAddsMembers(_)
            | Query::WrapperTakesWrappedValue(_)
            | Query::TypeKeepsMember(..)
            | Query::UsesXctestOnly(..) => false,
        }
    }

    pub(crate) fn check_asks_for_modules(&self, check: &Check) -> bool {
        match check {
            Check::BoolName(_) => self.globals.contains_key(&name_key("Bool")),
            Check::BoolMember { callee, owner_path, owner_name } => {
                self.globals.contains_key(&name_key("Bool"))
                    || callee.is_none_or(|key| self.bool_functions.binary_search(&(key & !TAG)).is_ok())
                        && (callee.is_some_and(|key| self.kinds.contains_key(&key))
                            || self.owner_may_conform(TypeRef { path: *owner_path, name: *owner_name }))
            }
            Check::WeakDelegateAlias(..) | Check::UnboundDelegateProtocol(..) => true,
            Check::WeakDelegate(..) | Check::DelegateProtocol(_) | Check::Delegating(..) => false,
        }
    }

    fn owner_may_conform(&self, reference: TypeRef) -> bool {
        let mut saw_nominal = false;
        let mut saw_extension = false;
        for &id in self.symbols.matching(reference) {
            let symbol = self.symbols.get(id);
            if !self.symbols.inherited.at(id.0 as usize).is_empty() || symbol.kind == TypeKind::Protocol {
                return true;
            }
            if symbol.kind == TypeKind::Extension {
                saw_extension = true;
            } else {
                saw_nominal = true;
            }
        }
        saw_extension && !saw_nominal
    }

    fn witnesses_protocol_requirement(&self, name: TypeRef, member: &str, target: u32) -> bool {
        let graph = self.inheritance();
        let mut local_pending = Vec::new();
        let mut external_pending = Vec::new();
        let mut visited_local = KeySet::default();
        let mut visited_aliases = KeySet::default();
        let mut has_nominal = false;

        for root in self.roots(name, target) {
            let placed = graph.node(root);
            let symbol = self.symbols.get(placed.symbol);
            if symbol.kind != TypeKind::Extension {
                has_nominal = true;
            }
            if symbol.kind == TypeKind::Protocol
                && self.symbol_has_member(placed.symbol, member_key(symbol.path, member))
            {
                return true;
            }
            for parent in
                self.conformances_of(root, target).chain(graph.superclasses.at(root.0 as usize).iter().copied())
            {
                match parent {
                    Parent::Local(node) => local_pending.push(node),
                    Parent::External(ext) => external_pending.push(ext),
                }
            }
        }
        if !has_nominal {
            external_pending.push(name.name);
        }

        let mut sdk_candidates = Vec::new();
        loop {
            while let Some(node) = local_pending.pop() {
                if !visited_local.insert(node) {
                    continue;
                }
                let placed = graph.node(node);
                let symbol = self.symbols.get(placed.symbol);
                if symbol.kind == TypeKind::Protocol
                    && self.symbol_has_member(placed.symbol, member_key(symbol.path, member))
                {
                    return true;
                }
                for parent in
                    self.conformances_of(node, target).chain(graph.superclasses.at(node.0 as usize).iter().copied())
                {
                    match parent {
                        Parent::Local(next) => local_pending.push(next),
                        Parent::External(ext) => external_pending.push(ext),
                    }
                }
            }
            let Some(ext) = external_pending.pop() else { break };
            if visited_aliases.insert(ext) {
                let mut expanded = false;
                for (alias_ref, alias_target) in self.visible_alias_refs(ext, target) {
                    expanded = true;
                    let mut resolved_local = false;
                    for node in graph.resolve(self, alias_ref, alias_target) {
                        resolved_local = true;
                        local_pending.push(node);
                    }
                    if !resolved_local {
                        if alias_ref.path != alias_ref.name && self.alias_paths.contains_key(&alias_ref.path) {
                            external_pending.push(alias_ref.path);
                        } else {
                            external_pending.push(alias_ref.name);
                        }
                    }
                }
                if !expanded {
                    sdk_candidates.push(ext);
                }
            }
        }

        if sdk_candidates.is_empty() {
            return false;
        }
        let wanted = name_key(member);
        let mut outside = KeySet::default();
        for ext in sdk_candidates {
            if self.requirement_outside_the_run(ext, false, wanted, &mut outside, true, true) {
                return true;
            }
        }
        false
    }

    fn refines(&self, name: u64, protocol: u64, module: u32, seen: &mut KeySet) -> bool {
        name == protocol
            || seen.insert(name)
                && self.protocols.get(&name).is_some_and(|refined| {
                    refined.iter().any(|&(other, parent)| {
                        self.visible(module, other) && self.refines(parent, protocol, module, seen)
                    })
                })
    }

    pub(crate) fn conforms(&self, name: &str, protocol: &str, module: usize) -> bool {
        self.type_conforms(
            TypeRef::simple(name_key(name)),
            name_key(protocol),
            u32::try_from(module).unwrap_or(u32::MAX),
            Conformance::Inherited,
        )
    }

    fn sdk_conforms(&self, name: u64, protocol: u64) -> bool {
        let core = ["Sequence", "Collection"].iter().any(|&known| name_key(known) == protocol)
            && STANDARD_COLLECTIONS.iter().any(|&known| name_key(known) == name);
        let found = core || self.external().is_some_and(|ext| ext.conforms(name, protocol));
        if !found {
            self.gap();
        }
        found
    }

    fn sdk_attribute(&self, name: u64, kind: u64) -> bool {
        self.sdk.as_ref().is_some_and(|facts| facts.attribute_is(name, kind))
    }

    fn global_actor(&self, name: u64) -> bool {
        self.global_actors.contains(&name) || self.sdk_attribute(name, crate::sdk::GLOBAL_ACTOR)
    }

    fn objc_class_conforms(&self, name: u64, protocol: u64, target: u32) -> bool {
        self.kinds_in(TypeRef::simple(name), target) & KINDS == 0
            && self.external().is_some_and(|ext| ext.objc_class_conforms(name, protocol))
    }

    fn observable_type(&self, name: u64, module: usize) -> bool {
        let observable = name_key("Observable");
        self.observable_types.binary_search(&name).is_ok()
            || self.conforms_keys(name, name_key("ObservableObject"), module)
            || self.type_attributes.get(&name).is_some_and(|attributes| {
                attributes.iter().any(|attribute| {
                    self.macro_conformances.get(&name_key(attribute)).is_some_and(|added| added.contains(&observable))
                })
            })
    }

    fn plain_class_key(&self, name: u64, module: usize) -> bool {
        let target = u32::try_from(module).unwrap_or(u32::MAX);
        let own = self.kinds_in(TypeRef::simple(name), target) & (KINDS | PROTOCOL);
        let kinds = if own == 0 { self.external().map_or(0, |ext| ext.kinds_of(name)) } else { own };
        kinds == CLASS && !self.observable_type(name, module)
    }

    fn lazy_rows_shown(&self, member: u64) -> bool {
        let mut pending = vec![member];
        let mut seen = KeySet::default();
        while let Some(key) = pending.pop() {
            if !seen.insert(key) {
                continue;
            }
            if self.lazy_rows.binary_search(&key).is_ok() {
                return true;
            }
            let first = self.helper_refs.partition_point(|&(target, _)| target < key);
            pending.extend(
                self.helper_refs[first..].iter().take_while(|&&(target, _)| target == key).map(|&(_, user)| user),
            );
        }
        false
    }

    fn view_members_of(&self, owner: &str, member: &str) -> impl Iterator<Item = &(u64, bool, u64)> {
        let key = member_key(qualified_key(owner), member);
        let first = self.view_members.partition_point(|&(other, ..)| other < key);
        self.view_members[first..].iter().take_while(move |&&(other, ..)| other == key)
    }

    fn conforms_keys(&self, name: u64, protocol: u64, module: usize) -> bool {
        self.type_conforms(
            TypeRef::simple(name),
            protocol,
            u32::try_from(module).unwrap_or(u32::MAX),
            Conformance::Inherited,
        )
    }

    fn conformed_member(&self, name: &str, member: &str, module: usize) -> bool {
        let target = u32::try_from(module).unwrap_or(u32::MAX);
        let graph = self.inheritance();
        let mut pending: Vec<_> = self
            .roots(TypeRef::written(name), target)
            .flat_map(|root| {
                self.conformances_of(root, target).chain(graph.superclasses.at(root.0 as usize).iter().copied())
            })
            .collect();
        let mut seen = KeySet::default();
        while let Some(parent) = pending.pop() {
            if let Parent::Local(node) = parent
                && seen.insert(node)
            {
                if self.symbols.get(graph.node(node).symbol).kind == TypeKind::Protocol
                    && self.node_has_member(node, member, target)
                {
                    return true;
                }
                pending.extend(self.conformances_of(node, target));
                pending.extend_from_slice(graph.superclasses.at(node.0 as usize));
            }
        }
        false
    }

    fn requirement_outside_the_run(
        &self,
        name: u64,
        superclass: bool,
        member: u64,
        seen: &mut KeySet,
        witness: bool,
        known: bool,
    ) -> bool {
        if EMPTY_KEYS.contains(&name) || !seen.insert(name) {
            return false;
        }
        if self.swift_protocol(name) {
            return witness && self.external().is_some_and(|ext| ext.requires(name, member));
        }
        if let Some(open) = self.external().and_then(|ext| ext.open_protocol(name)) {
            return ((witness || open.objc) && self.external().is_some_and(|ext| ext.requires(name, member)))
                || open
                    .parents
                    .iter()
                    .any(|&parent| self.requirement_outside_the_run(parent, false, member, seen, witness, known));
        }
        match self.external().and_then(|ext| ext.objc_entry(name)) {
            Some(entry) => {
                (entry.protocol
                    && (entry.declares(member) || self.external().is_some_and(|ext| ext.requires(name, member))))
                    || entry
                        .parents
                        .iter()
                        .any(|&parent| self.requirement_outside_the_run(parent, false, member, seen, witness, known))
            }
            None => {
                let unknown =
                    !known && (witness || !superclass || !self.external().is_some_and(|ext| ext.known_type(name)));
                if unknown {
                    self.gap();
                }
                unknown
            }
        }
    }

    fn class_bound_or_unknown(&self, name: u64, seen: &mut KeySet) -> bool {
        if CLASS_BOUNDS.iter().any(|&bound| name_key(bound) == name) {
            return true;
        }
        if !seen.insert(name) {
            return false;
        }
        if let Some(refined) = self.protocols.get(&name) {
            return refined.iter().any(|&(_, parent)| self.class_bound_or_unknown(parent, seen));
        }
        if self.declares_protocol(&name) {
            return false;
        }
        match self.external().and_then(|ext| ext.class_bound(name, false)) {
            Some(bound) => bound,
            None => {
                let unknown = !UNBOUND_STANDARD_PROTOCOLS.iter().any(|&standard| name_key(standard) == name);
                if unknown {
                    self.gap();
                }
                unknown
            }
        }
    }

    fn refines_sendable_or_declares_it(&self, name: u64, module: usize) -> bool {
        let sendable = name_key("Sendable");
        let module = u32::try_from(module).unwrap_or(u32::MAX);
        self.declares_protocol(&sendable)
            || self.protocols.get(&name).is_some_and(|refined| {
                let mut seen = KeySet::from_iter([name]);
                refined.iter().any(|&(other, parent)| {
                    self.visible(module, other) && self.refines(parent, sendable, module, &mut seen)
                })
            })
    }

    fn refines_class_bound_or_unknown(&self, name: u64) -> bool {
        self.protocols.get(&name).is_some_and(|refined| {
            let mut seen = KeySet::from_iter([name]);
            refined.iter().any(|&(_, parent)| self.class_bound_or_unknown(parent, &mut seen))
        })
    }

    pub(crate) fn type_kind(&self, written: &str) -> Option<&'static str> {
        let found = self.kinds_written(written);
        [STRUCT, ENUM, CLASS, ACTOR, PROTOCOL].iter().position(|&kind| kind == found).map(|at| TYPE_KINDS[at])
    }

    fn kinds_written(&self, written: &str) -> u8 {
        self.kinds_written_in(written, None, 0)
    }

    fn kinds_written_in(&self, written: &str, imports: Option<&[u64]>, target: u32) -> u8 {
        let Some(path) = type_path(written) else { return 0 };
        let key = qualified_key(&path);
        let names = self.symbols.paths.get(&key).unwrap_or_default();
        let own = names
            .iter()
            .copied()
            .filter(|&id| {
                let symbol = self.symbols.get(id);
                symbol.kind != TypeKind::Extension && self.visible(target, symbol.slot)
            })
            .fold(0, |bits, id| bits | self.symbols.get(id).kind_bits());
        if own != 0 {
            return own & (KINDS | PROTOCOL);
        }
        if let Some(&kind) = self.header_kinds.get(&qualified_key(&path)) {
            return kind;
        }
        let mut found =
            if path.contains('.') { 0 } else { self.declared_kinds(name_key(&path), &mut Vec::new(), target) };
        if let Some(ext) = self.external() {
            found |= ext.type_kinds(&path, imports);
        }
        if found == 0 {
            self.gap();
        }
        found
    }

    fn declared_kinds(&self, name: u64, path: &mut Vec<u64>, target: u32) -> u8 {
        if path.contains(&name) {
            return UNKNOWN;
        }
        path.push(name);
        let mut found = self.kinds_in(TypeRef::simple(name), target) & (KINDS | PROTOCOL);
        for (alias, _) in self.visible_alias_targets(name, target) {
            let resolved =
                self.declared_kinds(alias, path, target) | self.external().map_or(0, |ext| ext.kinds_of(alias));
            found |= if resolved == 0 { UNKNOWN } else { resolved };
        }
        path.pop();
        found
    }

    pub(crate) fn keeps(&self, check: &Check, name: &str, slot: usize) -> bool {
        self.file_targets.at(slot).iter().all(|&module| self.keeps_in(check, name, module as usize))
    }

    fn keeps_in(&self, check: &Check, name: &str, module: usize) -> bool {
        match check {
            Check::BoolName(callee) => {
                !self.global_in(name_key("Bool"), u32::try_from(module).unwrap_or(u32::MAX))
                    && callee.is_none_or(|key| !self.answers_in(&Query::NotReturningBool(key), module))
            }
            Check::BoolMember { callee, owner_path, owner_name } => {
                let target = u32::try_from(module).unwrap_or(u32::MAX);
                !self.global_in(name_key("Bool"), target)
                    && callee.is_none_or(|key| !self.answers_in(&Query::NotReturningBool(key), module))
                    && !self.witnesses_protocol_requirement(
                        TypeRef { path: *owner_path, name: *owner_name },
                        name,
                        target,
                    )
            }
            Check::WeakDelegate(owner, name, protocol) => {
                self.delegate_members.binary_search(&(*owner, *name)).is_ok()
                    && self.class_bound(*protocol, &mut KeySet::default())
            }
            Check::WeakDelegateAlias(owner, name, alias) => {
                self.delegate_members.binary_search(&(*owner, *name)).is_ok()
                    && self
                        .optional_alias_target(*alias, Some(u32::try_from(module).unwrap_or(u32::MAX)))
                        .is_some_and(|target| self.class_bound(target, &mut KeySet::default()))
            }
            Check::DelegateProtocol(name) => self.delegate_protocols.binary_search(name).is_ok(),
            Check::UnboundDelegateProtocol(name, simple) => {
                self.delegate_protocols.binary_search(name).is_ok()
                    && !self.refines_class_bound_or_unknown(*simple)
                    && !self.refines_sendable_or_declares_it(*simple, module)
            }
            Check::Delegating(protocol, method, delegating) => {
                self.delegate_registrations.binary_search(&(*protocol, *method)).is_err()
                    && delegating.iter().any(|&taken| self.delegators.binary_search(&(*protocol, taken)).is_ok())
            }
        }
    }

    fn class_bound(&self, name: u64, seen: &mut KeySet) -> bool {
        if !seen.insert(name) {
            return false;
        }
        match self.protocols.get(&name) {
            Some(refined) => refined.iter().any(|&(_, parent)| {
                CLASS_BOUNDS.iter().any(|&bound| name_key(bound) == parent) || self.class_bound(parent, seen)
            }),
            None => {
                if self.kinds.contains_key(&name) || self.declares_protocol(&name) {
                    return false;
                }
                let bound = self.external().is_some_and(|ext| ext.class_bound(name, true) == Some(true));
                if !bound {
                    self.gap();
                }
                bound
            }
        }
    }

    #[cfg(test)]
    fn conforms_outside_the_run(&self, name: &str) -> bool {
        self.witnesses_outside_the_run(name, "", None, 0)
    }

    pub(crate) fn witnesses_outside_the_run(
        &self,
        name: &str,
        member: &str,
        first: Option<&str>,
        module: usize,
    ) -> bool {
        let target = u32::try_from(module).unwrap_or(u32::MAX);
        let reference = TypeRef::written(name);
        let kind = self.kinds_in(reference, target);
        if kind & SORT == VALUE || kind == 0 && self.external().is_some_and(|ext| ext.value_type(name)) {
            return false;
        }
        let graph = self.inheritance();
        let mut pending = Vec::new();
        let asked_parent = first.map(name_key);
        let mut followed_parent = false;
        for root in self.roots(reference, target) {
            let placed = graph.node(root);
            let symbol = self.symbols.get(placed.symbol);
            if symbol.path == reference.path {
                pending.extend(self.conformances_of(root, target).map(|parent| (parent, false, placed.target)));
                let written = self.symbols.inherited.at(placed.symbol.0 as usize).first();
                if asked_parent.is_none() || symbol.superclass && written.map(|parent| parent.name) == asked_parent {
                    pending.extend(
                        graph.superclasses.at(root.0 as usize).iter().map(|&parent| (parent, true, placed.target)),
                    );
                    followed_parent = true;
                }
            }
        }
        if let Some(first) = first.filter(|_| !followed_parent) {
            self.push_superclass(TypeRef::written(first), target, &mut pending);
        }
        let mut visited = KeySet::default();
        let mut outside = KeySet::default();
        let mut unresolved = KeySet::default();
        let member = name_key(member);
        while let Some((parent, superclass, context)) = pending.pop() {
            match parent {
                Parent::Local(node) if visited.insert(node) => {
                    let context = graph.node(node).target;
                    pending.extend(self.conformances_of(node, target).map(|parent| (parent, false, context)));
                    pending
                        .extend(graph.superclasses.at(node.0 as usize).iter().map(|&parent| (parent, true, context)));
                }
                Parent::External(name) if unresolved.insert((name, context)) => {
                    let before = pending.len();
                    pending.extend(
                        self.visible_alias_targets(name, context)
                            .map(|(alias, target)| (Parent::External(alias), superclass, target)),
                    );
                    if pending.len() == before {
                        // Objective-C headers keep unresolved superclass names outside the Swift graph.
                        if let Some(parents) = self.header_superclasses.get(&name) {
                            pending.extend(
                                parents
                                    .iter()
                                    .filter(|&&(slot, _)| self.visible(context, slot))
                                    .map(|&(_, parent)| (Parent::External(parent), true, context)),
                            );
                        }
                    }
                    if pending.len() == before {
                        let candidates = self.symbols.paths.get(&name).unwrap_or_default();
                        pending.extend(
                            graph
                                .visible_nodes(self, candidates, context, |_| true)
                                .map(|node| (Parent::Local(node), superclass, context)),
                        );
                        if pending.len() == before
                            && self.requirement_outside_the_run(name, superclass, member, &mut outside, false, false)
                        {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn push_superclass(&self, reference: TypeRef, target: u32, pending: &mut Vec<(Parent, bool, u32)>) {
        let before = pending.len();
        pending.extend(
            self.inheritance().resolve(self, reference, target).map(|node| (Parent::Local(node), true, target)),
        );
        if pending.len() == before {
            pending.push((Parent::External(self.external_name(reference)), true, target));
        }
    }

    pub(crate) fn place_files(&mut self, modules: Vec<Target>, assigned: FileTargets) {
        self.place_files_with_dependencies(modules, assigned, std::iter::empty());
    }

    pub(crate) fn place_files_with_dependencies<'a>(
        &mut self,
        modules: Vec<Target>,
        assigned: FileTargets,
        dependencies: impl Iterator<Item = (usize, &'a str)>,
    ) {
        self.file_targets = assigned;
        self.modules = modules;
        self.see_imports(dependencies);
        self.inheritance = std::sync::OnceLock::from(Inheritance::build(self));
    }

    #[cfg(test)]
    pub(crate) fn targets_at(&self, slot: usize) -> &[u32] {
        self.file_targets.at(slot)
    }

    #[cfg(test)]
    pub(crate) fn place(&mut self, modules: Vec<Target>, module_of: impl Fn(usize) -> u32) {
        let mut assigned = FileTargets::with_capacity(self.files);
        for slot in 0..self.files {
            assigned.push([module_of(slot)]);
        }
        self.place_files(modules, assigned);
    }

    pub(crate) fn flow_member_type(&self, owner: u64, member: &str) -> Option<u64> {
        let key = member_key(owner, member);
        let first = self.stored_types.partition_point(|&(other, _)| other < key);
        let [(found, ty), rest @ ..] = &self.stored_types[first..] else { return None };
        (*found == key && rest.first().is_none_or(|&(next, _)| next != key)).then_some(*ty)
    }

    pub(crate) fn flow_type(&self, ty: u64) -> bool {
        self.run_type_kinds.get(&ty).is_some_and(|&kind| kind != PROTOCOL)
    }

    pub(crate) fn flow_memberwise(&self, ty: u64, labels: impl Iterator<Item = u64>) -> bool {
        if !self.run_type_kinds.get(&ty).is_some_and(|kind| kind & STRUCT != 0) {
            return false;
        }
        let mut shapes = self.shapes_of(ty);
        let Some(shape) = shapes.next() else { return false };
        shapes.next().is_none() && labels.eq(shape.stored.iter().copied())
    }

    pub(crate) fn flow_implementers(&self, protocol: u64) -> Vec<u64> {
        let mut protocols = KeySet::default();
        protocols.insert(protocol);
        // A conformance to a refining protocol also implements the base requirements.
        loop {
            let previous = protocols.len();
            for (&child, parents) in self.protocols.iter() {
                if parents.iter().any(|&(_, parent)| protocols.contains(&parent)) {
                    protocols.insert(child);
                }
            }
            if previous == protocols.len() {
                break;
            }
        }
        let mut owners: KeySet = self
            .symbols
            .entries
            .iter()
            .enumerate()
            .filter_map(|(row, symbol)| {
                let id = SymbolId(u32::try_from(row).unwrap_or(u32::MAX));
                self.written_adoptions(id).iter().any(|parent| protocols.contains(&parent.name)).then_some(symbol.path)
            })
            .collect();
        let mut pending: Vec<_> = protocols.iter().copied().chain(owners.iter().copied()).collect();
        while let Some(parent) = pending.pop() {
            for &class in self.subclasses.get(&parent).into_iter().flatten() {
                if owners.insert(class) {
                    pending.push(class);
                }
            }
        }
        owners.into_iter().collect()
    }

    fn written_adoptions(&self, id: SymbolId) -> &[TypeRef] {
        let symbol = self.symbols.get(id);
        if symbol.kind == TypeKind::Protocol {
            return &[];
        }
        &self.symbols.inherited.at(id.0 as usize)[usize::from(symbol.superclass)..]
    }

    fn written_conformances(&self, name: u64) -> impl Iterator<Item = u64> + '_ {
        self.symbols
            .names
            .get(&name)
            .into_iter()
            .flatten()
            .flat_map(|&id| self.written_adoptions(id).iter().map(|parent| parent.name))
    }

    fn aliases_named(&self, name: u64) -> impl Iterator<Item = &(u64, u64, u64)> {
        let first = self.alias_targets.partition_point(|&(simple, ..)| simple < name);
        self.alias_targets[first..].iter().take_while(move |&&(simple, ..)| simple == name)
    }

    fn optional_aliases_keyed(&self, alias: u64) -> &[(u64, u64, u64, u32)] {
        let first = self.optional_aliases.partition_point(|&(key, ..)| key < alias);
        let count = self.optional_aliases[first..].partition_point(|&(key, ..)| key == alias);
        &self.optional_aliases[first..first + count]
    }

    fn only_alias_named(&self, name: u64) -> bool {
        !self.kinds.get(&name).is_some_and(|&kind| kind & KINDS != 0)
            && !self.declares_protocol(&name)
            && self.nested_optional_aliases.binary_search(&name).is_err()
    }

    fn alias_step(&self, key: u64, context: Option<u32>) -> Option<(u64, bool)> {
        let visible = |slot: u32| context.is_none_or(|context| self.visible(context, slot));
        let rows = self.optional_aliases_keyed(key);
        if let Some(&(_, target, simple, _)) = rows.first() {
            let file_scope = simple == key;
            let agreed = rows.iter().all(|&(_, written, ..)| written == target);
            let alone = !file_scope || (self.only_alias_named(key) && self.aliases_named(key).next().is_none());
            return (agreed && alone && rows.iter().any(|&(.., slot)| visible(slot))).then_some((target, true));
        }
        let mut plain = self.aliases_named(key);
        let &(_, target, _) = plain.next()?;
        let agreed = self.aliases_named(key).all(|&(simple, written, alias)| alias == simple && written == target);
        let seen = self
            .globals
            .get(&key)
            .is_some_and(|slots| slots.iter().any(|&slot| visible(u32::try_from(slot).unwrap_or(u32::MAX))));
        (agreed && seen && self.only_alias_named(key)).then_some((target, false))
    }

    fn optional_alias_target(&self, key: u64, context: Option<u32>) -> Option<u64> {
        let mut followed = Vec::new();
        let mut current = key;
        let mut optional = false;
        while let Some((target, step_optional)) = self.alias_step(current, context) {
            if followed.contains(&current) || (optional && step_optional) {
                return None;
            }
            followed.push(current);
            optional |= step_optional;
            current = target;
        }
        optional.then_some(current)
    }

    #[cfg(test)]
    fn targets_of(&self, name: u64) -> impl Iterator<Item = u64> {
        self.aliases_named(name).map(|&(_, target, _)| target)
    }

    pub(crate) fn see(&mut self, modules: usize, seen: impl IntoIterator<Item = (usize, usize)>) {
        self.inheritance.take();
        self.sees_words = modules.div_ceil(64);
        self.sees = vec![0; modules * self.sees_words];
        for (module, other) in seen {
            self.sees[module * self.sees_words + other / 64] |= 1 << (other % 64);
        }
    }

    fn see_imports<'a>(&mut self, dependencies: impl Iterator<Item = (usize, &'a str)>) {
        if self.modules.len() < 2 {
            return;
        }
        // A source import also identifies a target when the project omits the
        // dependency edge (for example, targets linked by Xcode build settings).
        let named = NameRows::of(
            self.modules
                .iter()
                .enumerate()
                .skip(1)
                .flat_map(|(target, module)| {
                    std::iter::once(&module.name)
                        .chain(&module.exports)
                        .filter(|name| !name.is_empty())
                        .map(move |name| (qualified_key(name), target))
                })
                .chain(dependencies.map(|(target, name)| (qualified_key(name), target)))
                .collect(),
        );
        if self.sees_words == 0 {
            self.sees_words = self.modules.len().div_ceil(64);
            self.sees.resize(self.modules.len() * self.sees_words, 0);
        }
        for slot in 0..self.file_imports.ends.len() {
            let imports = self.file_imports.get(slot).unwrap_or_default();
            for &target in self.file_targets.at(slot) {
                if target == 0 || target as usize >= self.modules.len() {
                    continue;
                }
                let row = target as usize * self.sees_words;
                for &import in imports {
                    for &other in named.get(&import).unwrap_or_default() {
                        self.sees[row + other / 64] |= 1 << (other % 64);
                    }
                }
            }
        }
    }

    fn sees(&self, module: usize, other: usize) -> bool {
        other < self.sees_words * 64
            && module
                .checked_mul(self.sees_words)
                .and_then(|row| self.sees.get(row + other / 64))
                .is_some_and(|word| word >> (other % 64) & 1 != 0)
    }

    fn visible_target(&self, asked: u32, declared: u32) -> bool {
        asked == 0 || declared == 0 || asked == declared || self.sees(asked as usize, declared as usize)
    }

    fn visible(&self, asked: u32, slot: u32) -> bool {
        asked == 0 || self.file_targets.at(slot as usize).iter().any(|&declared| self.visible_target(asked, declared))
    }

    pub(crate) fn alone(file: &SourceFile) -> Self {
        Self::build([Declared::of(file)])
    }

    fn symbol_has_member(&self, symbol: SymbolId, key: u64) -> bool {
        self.symbols.members.at(symbol.0 as usize).binary_search(&key).is_ok()
    }

    fn has_visible_member(&self, owner: u64, member: &str, target: u32) -> bool {
        let key = member_key(owner, member);
        self.symbols
            .paths
            .get(&owner)
            .into_iter()
            .flatten()
            .any(|&id| self.visible(target, self.symbols.get(id).slot) && self.symbol_has_member(id, key))
    }

    fn global_in(&self, key: u64, module: u32) -> bool {
        self.globals
            .get(&key)
            .is_some_and(|slots| slots.iter().any(|&slot| self.file_targets.at(slot).contains(&module)))
    }

    #[cfg(test)]
    fn subclassed(&self, name: &str) -> bool {
        self.subclasses.contains_key(&name_key(name))
    }

    pub(crate) fn is_test_case(&self, class: &str, module: usize) -> bool {
        self.test_ancestry(class, module, TestAncestry::XCTest)
    }

    fn superclass_ambiguous(&self, class: &str) -> bool {
        let mut seen = KeySet::default();
        let mut pending = vec![name_key(class)];
        while let Some(name) = pending.pop() {
            if !seen.insert(name) {
                continue;
            }
            if let Some(parents) = self.superclass.get(&name) {
                if parents.iter().any(|&(_, parent)| parent != parents[0].1) {
                    return true;
                }
                pending.push(parents[0].1);
            }
        }
        false
    }

    fn visible_parents(&self, name: u64, context: u32) -> Option<impl Iterator<Item = (u64, u32)>> {
        let parents = self.superclass.get(&name)?;
        let own = parents.iter().any(|&(slot, _)| self.visible(context, slot))
            || self.globals.get(&name).is_some_and(|slots| {
                slots.iter().any(|&slot| self.visible(context, u32::try_from(slot).unwrap_or(u32::MAX)))
            });
        Some(parents.iter().flat_map(move |&(slot, parent)| {
            let targets = self.file_targets.at(slot as usize);
            // A superclass in a shared file is resolved in the current target when available.
            let same = targets.iter().find(|&&declared| declared == context);
            same.map_or(targets, std::slice::from_ref)
                .iter()
                .filter(move |&&declared| !own || self.visible_target(context, declared))
                .map(move |&declared| (parent, declared))
        }))
    }

    fn external_name(&self, reference: TypeRef) -> u64 {
        if self.alias_paths.contains_key(&reference.path) { reference.path } else { reference.name }
    }

    fn visible_alias_targets(&self, name: u64, context: u32) -> impl Iterator<Item = (u64, u32)> + '_ {
        self.alias_paths
            .get(&name)
            .into_iter()
            .flatten()
            .filter(move |&&(slot, _, _)| self.visible(context, slot))
            .map(move |&(_, target, _)| (target, context))
    }

    fn visible_alias_refs(&self, name: u64, context: u32) -> impl Iterator<Item = (TypeRef, u32)> + '_ {
        self.alias_paths
            .get(&name)
            .into_iter()
            .flatten()
            .filter(move |&&(slot, _, _)| self.visible(context, slot))
            .map(move |&(_, path, simple)| (TypeRef { path, name: simple }, context))
    }

    fn ancestry_unresolved(&self, class: &str, module: usize) -> bool {
        self.test_ancestry(class, module, TestAncestry::Unresolved)
    }

    fn names_ui_testing(&self, names: &[u64]) -> bool {
        if names.is_empty() {
            return false;
        }
        let Some(objc) = self.sdk.as_ref().and_then(|facts| facts.objc()) else {
            crate::sdk::note_gap();
            return true;
        };
        let automation = name_key("XCUIAutomation");
        names.iter().any(|&name| objc.declared_in(name, automation))
    }

    fn is_ui_test_case(&self, class: &str, module: usize) -> bool {
        self.test_ancestry(class, module, TestAncestry::UI)
    }

    fn test_ancestry(&self, class: &str, module: usize, mode: TestAncestry) -> bool {
        let target = u32::try_from(module).unwrap_or(u32::MAX);
        let graph = self.inheritance();
        let root = name_key("XCTestCase");
        let mut nodes = KeySet::default();
        let mut external = KeySet::default();
        let mut pending = Vec::new();
        self.push_superclass(TypeRef::written(class), target, &mut pending);
        while let Some((parent, _, context)) = pending.pop() {
            let name = self.parent_name(parent);
            if name == root && mode != TestAncestry::UI {
                if mode == TestAncestry::XCTest {
                    return true;
                }
                continue;
            }
            match parent {
                Parent::Local(node) if nodes.insert(node) => {
                    let placed = graph.node(node);
                    let slot = self.symbols.get(placed.symbol).slot;
                    if mode == TestAncestry::UI && self.ui_root(name, slot) {
                        return true;
                    }
                    pending.extend(
                        graph.superclasses.at(node.0 as usize).iter().map(|&parent| (parent, true, placed.target)),
                    );
                }
                Parent::External(name) if external.insert((name, context)) => {
                    let before = pending.len();
                    for (alias, declared) in self.visible_alias_targets(name, context) {
                        self.push_superclass(TypeRef::simple(alias), declared, &mut pending);
                    }
                    if pending.len() == before
                        && let Some(parents) = self.visible_parents(name, context)
                    {
                        // Test discovery is conservative when the project omits an import or target edge.
                        for (parent, declared) in parents {
                            self.push_superclass(TypeRef::simple(parent), declared, &mut pending);
                        }
                        continue;
                    }
                    if pending.len() == before
                        && mode == TestAncestry::Unresolved
                        && !self.symbols.names.contains_key(&name)
                        && !self.swift_protocol(name)
                        && !self.external().is_some_and(|ext| ext.known_type(name))
                    {
                        self.gap();
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn ui_root(&self, name: u64, slot: u32) -> bool {
        let first = self.ui_roots.partition_point(|&(root, declared, _)| (root, declared) < (name, slot));
        self.ui_roots[first..]
            .iter()
            .take_while(|&&(root, declared, _)| (root, declared) == (name, slot))
            .any(|&(_, _, names)| self.names_ui_testing(&self.ui_names[names as usize]))
    }

    pub(crate) fn answers(&self, query: &Query, slot: usize) -> bool {
        if let Query::NotDeployedFrom(introduced) = query {
            return Self::not_deployed(self.deployed_from(*introduced, slot));
        }
        if matches!(query, Query::NotExecutableTarget) {
            return self.answers_at_target(query, 0, Some(slot));
        }
        self.file_targets.at(slot).iter().any(|&module| self.answers_at_target(query, module as usize, Some(slot)))
    }

    pub(crate) fn deployed_from(&self, introduced: Introduced, slot: usize) -> Option<bool> {
        let mut unknown = false;
        for &module in self.file_targets.at(slot) {
            match self.modules.get(module as usize).and_then(|target| introduced.judge(&target.deployment)) {
                Some(false) => return Some(false),
                Some(true) => {}
                None => unknown = true,
            }
        }
        (!unknown).then_some(true)
    }

    fn not_deployed(deployed: Option<bool>) -> bool {
        if deployed.is_none() {
            crate::sdk::note_gap();
        }
        deployed != Some(true)
    }

    fn answers_in(&self, query: &Query, module: usize) -> bool {
        self.answers_at_target(query, module, None)
    }

    fn answers_at_target(&self, query: &Query, module: usize, slot: Option<usize>) -> bool {
        let target = u32::try_from(module).unwrap_or(u32::MAX);
        match query {
            Query::UiTestCase(classes) => classes.iter().any(|class| self.is_ui_test_case(class, module)),
            Query::UsesXctestOnly(names, metrics) => {
                self.names_ui_testing(names)
                    || match self.sdk.as_ref().and_then(|facts| facts.objc()) {
                        Some(objc) => {
                            let metric = name_key("XCTMetric");
                            metrics.iter().any(|&name| objc.is_or_conforms(name, metric))
                        }
                        None if !metrics.is_empty() => {
                            crate::sdk::note_gap();
                            true
                        }
                        None => false,
                    }
            }
            Query::UnresolvedAncestry(classes) => classes.iter().any(|class| self.ancestry_unresolved(class, module)),
            Query::Subclassed(name) => self.children_of(TypeRef::written(name), target).next().is_some(),
            Query::Global(name) => self.global_in(name_key(name), target),
            Query::HasMember(owner, member) => self.has_visible_member(qualified_key(owner), member, target),
            Query::DeclaresMember(member) => self.watched_members.binary_search(&member_key(ANY_OWNER, member)).is_ok(),
            Query::ChangesThrough(callees, word) => {
                let word = name_key(word);
                let mut pending: Vec<u64> = callees.iter().map(|callee| name_key(callee)).collect();
                let mut seen = KeySet::default();
                while let Some(callee) = pending.pop() {
                    if !seen.insert(callee) {
                        continue;
                    }
                    if self.changed.binary_search(&(callee, word)).is_ok() {
                        return true;
                    }
                    let first = self.called.partition_point(|&(caller, _)| caller < callee);
                    pending.extend(
                        self.called[first..].iter().take_while(|&&(caller, _)| caller == callee).map(|&(_, next)| next),
                    );
                }
                false
            }
            Query::PlusOverloaded(ty) => {
                let wanted = ty.as_deref().map(name_key);
                self.plus_operands.iter().any(|&operand| {
                    operand == ANY_OPERAND
                        || wanted.is_none_or(|wanted| wanted == operand)
                        || crate::norms::RECEIVER_PROTOCOLS.iter().any(|&protocol| name_key(protocol) == operand)
                        || self.kinds_in(TypeRef::simple(operand), target) & PROTOCOL != 0
                        || self.external().is_some_and(|ext| ext.kinds_of(operand) & PROTOCOL != 0)
                })
            }
            Query::OverriddenBelow(class, member) => self.overridden_below(TypeRef::written(class), member, target),
            Query::NotTestCase(class) => !self.is_test_case(class, module),
            Query::WitnessesOutsideTheRun(name, member, first) => {
                self.witnesses_outside_the_run(name, member, first.as_deref(), module)
            }
            Query::Conforms(name, protocol) => self.conforms(name, protocol, module),
            Query::ConformedMember(name, member) => self.conformed_member(name, member, module),
            Query::WitnessesRequirement(name, member) => {
                self.witnesses_in(TypeRef::written(name), member, target, Witness::Any)
            }
            Query::WitnessesRequirementOf(name, member) => {
                self.witnesses_in(TypeRef::written(name), member, target, Witness::Conformance)
            }
            Query::RequiresKnown(name, member) => {
                self.witnesses_in(TypeRef::simple(name_key(name)), member, target, Witness::Known)
            }
            Query::ConformsOwn(name, protocol) => {
                self.type_conforms(TypeRef::written(name), name_key(protocol), target, Conformance::Own)
            }
            Query::DeclaresType(name) => self.kinds_in(TypeRef::written(name), target) != 0,
            Query::NotExecutableTarget => {
                let executable = |module: usize| {
                    self.modules.get(module).is_some_and(|target| target.kind == TargetKind::Executable)
                };
                !slot.map_or_else(
                    || executable(module),
                    |slot| self.file_targets.at(slot).iter().any(|&module| executable(module as usize)),
                )
            }
            Query::EnvironmentObjectProvided(name) => {
                let wanted = name_key(name);
                let asked = u32::try_from(module).unwrap_or(u32::MAX);
                self.environment_providers.iter().any(|&(provided, slot)| {
                    self.visible(asked, slot)
                        && if provided == wanted {
                            true
                        } else if self.kinds_in(TypeRef::simple(provided), asked) != 0 {
                            self.conforms_keys(provided, wanted, module)
                        } else {
                            true
                        }
                }) || self.unknown_environment_providers.iter().any(|&slot| self.visible(asked, slot))
            }
            Query::KnownType(name) => {
                let imports = slot.and_then(|slot| self.file_imports.get(slot));
                let declared = type_path(name).is_some_and(|path| {
                    self.run_type_kinds.contains_key(&qualified_key(&path))
                        || self.declared_kinds(name_key(&path), &mut Vec::new(), 0) & (KINDS | PROTOCOL) != 0
                        || self.header_kinds.contains_key(&qualified_key(&path))
                });
                declared || self.kinds_written_in(name, imports, 0) & (KINDS | PROTOCOL) != 0
            }
            Query::ReferenceType(name) => {
                let imports = slot.and_then(|slot| self.file_imports.get(slot));
                matches!(self.kinds_written_in(name, imports, target), CLASS | ACTOR | PROTOCOL)
            }
            Query::OneDesignatedInitializer { class, allow_sdk } => {
                self.one_designated_initializer(class, target, *allow_sdk)
            }
            Query::ConformsQualified(name, protocol) => {
                self.type_conforms(TypeRef::written(name), name_key(protocol), target, Conformance::Qualified)
            }
            Query::Not(inner) => !self.answers_at_target(inner, module, slot),
            Query::TypeModifier(name, wanted) => {
                let (asked, wanted) = (u32::try_from(module).unwrap_or(u32::MAX), modifier_key(wanted));
                self.type_modifiers.get(&qualified_key(name)).is_some_and(|entries| {
                    entries.iter().any(|&(other, modifier)| modifier == wanted && self.visible(asked, other))
                })
            }
            Query::ValueType(name) => self.kinds_in(TypeRef::written(name), target) & SORT == VALUE,
            Query::NotReturningBool(key) => {
                self.bool_functions.binary_search(&(key & !TAG)).is_err()
                    || self.kinds_in(TypeRef::simple(*key), target) & KINDS != 0
            }
            Query::NotIntegerConstants(keys) => {
                keys.iter().any(|key| self.integer_constants.binary_search(&(key & !TAG)).is_err())
            }
            Query::Written(name) => self.written.binary_search(&(name_key(name) & !TAG)).is_ok(),
            Query::OrderedMember(owner, member) => {
                self.ordered.binary_search(&member_key(qualified_key(owner), member)).is_ok()
            }
            Query::OrderedCall(function) => {
                let key = name_key(function);
                self.ordered_calls.binary_search(&key).is_ok()
                    && self.globals.get(&key).is_some_and(|slots| slots.len() == 1)
            }
            Query::MainThreadHelper(owner, method) => {
                let owner = qualified_key(owner);
                let mut visited = vec![member_key(owner, method)];
                let mut pending = visited.clone();
                while let Some(key) = pending.pop() {
                    if self.main_calls.binary_search(&key).is_ok() {
                        return true;
                    }
                    let first = self.helper_calls.partition_point(|&(called, _)| called < key);
                    for &(called, caller) in &self.helper_calls[first..] {
                        if called != key {
                            break;
                        }
                        if !visited.contains(&caller) {
                            visited.push(caller);
                            pending.push(caller);
                        }
                    }
                }
                false
            }
            Query::CalledInTests(name) => self.tested_references.binary_search(&name_key(name)).is_ok(),
            Query::ComparesStored(name, compared, by_is_equal) => {
                let compared: Vec<u64> = compared.iter().map(|name| name_key(name)).collect();
                let by_is_equal: Vec<u64> = by_is_equal.iter().map(|name| name_key(name)).collect();
                let object = name_key("NSObjectProtocol");
                let mut shapes = self.shapes_of(qualified_key(name)).peekable();
                shapes.peek().is_some()
                    && shapes.all(|shape| {
                        !shape.stored.is_empty()
                            && shape.stored.iter().zip(shape.types).all(|(stored, &written)| {
                                compared.contains(stored)
                                    || written != 0
                                        && by_is_equal.contains(stored)
                                        && (self.objc_class_conforms(written, object, target)
                                            || self.conforms_keys(written, object, module))
                                    || shape
                                        .forwards
                                        .as_chunks::<2>()
                                        .0
                                        .iter()
                                        .any(|pair| pair[1] == *stored && compared.contains(&pair[0]))
                            })
                    })
            }
            Query::WithMemberTypes(batch, inner) => {
                self.prepare_member_types(batch);
                self.answers_at_target(inner, module, slot)
            }
            Query::StoredOfType { owner, member, written, if_unknown } => {
                let key = member_key(qualified_key(owner), member);
                written_as(&self.stored_types, key, written)
                    .or_else(|| {
                        self.sdk
                            .as_ref()
                            .filter(|_| self.sdk_member(owner, member))
                            .and_then(|facts| facts.member_type(owner, member))
                            .map(|ty| written.contains(&ty))
                    })
                    .unwrap_or_else(|| {
                        if_unknown.as_ref().is_some_and(|query| self.answers_at_target(query, module, slot))
                    })
            }
            Query::ReturnsType(function, written) => {
                written_as(&self.returns, name_key(function), written) == Some(true)
            }
            Query::MemberNominal(owner, steps, written) => self.member_nominal(owner, steps, written),
            Query::AccessedMember(owner, steps) => self.accessed_member(owner, steps),
            Query::MutatingStringMethod(owner, method) => self.mutating_string_method(owner, method),
            Query::ReturnNominal(function, written) => {
                written_as(&self.returns, nominal_returns_key(function), written) == Some(true)
            }
            Query::CasesWithoutPayload(name, cases) => {
                let mut shapes = self.shapes_of(qualified_key(name)).peekable();
                shapes.peek().is_some()
                    && shapes.all(|shape| {
                        !shape.cases.is_empty() && cases.iter().all(|case| shape.cases.contains(&(name_key(case) & !1)))
                    })
            }
            Query::AliasMember(name, member) => {
                let aliased = qualified_key(name);
                let first = self.aliases.partition_point(|&(other, ..)| other < aliased);
                self.aliases[first..]
                    .iter()
                    .take_while(|&&(other, ..)| other == aliased)
                    .any(|&(_, alias, _)| self.has_visible_member(alias, member, target))
            }
            Query::ClosureReturnsVoid(name, call) => self.closure_returns_void(name, call),
            Query::ViewBuilderClosure(name, label) => self.view_builder_closure(name, label.as_deref()),
            Query::SynchronousClosure(name, label) => self.synchronous_closure(name, label.as_deref()),
            Query::InitializerLabelled(name, label) => self.initializer_labelled(name, label),
            Query::HttpMember(owner, member) => {
                self.http_members.binary_search(&member_key(qualified_key(owner), member)).is_ok()
            }
            Query::SynchronousMember(owner, name, label) => {
                let method = member_key(qualified_key(owner), name);
                self.synchronous_members
                    .binary_search(&member_key(method, label.as_deref().unwrap_or("\0last")))
                    .is_ok()
            }
            Query::ClosureParameter { function, owner, call, effect } => {
                self.closure_parameter(function, owner, call, *effect, target)
            }
            Query::GlobalActor(name) => self.global_actor(name_key(name)),
            Query::KnownAttribute(name) => {
                let key = name_key(name);
                self.global_actors.contains(&key)
                    || self.macros.contains_key(&key)
                    || [crate::sdk::WRAPPER, crate::sdk::GLOBAL_ACTOR, crate::sdk::MACRO]
                        .into_iter()
                        .any(|kind| self.sdk_attribute(key, kind))
            }
            Query::MacroAddsMembers(name) => {
                let key = name_key(name);
                self.macros.get(&key).copied().unwrap_or(false)
                    || self.sdk_attribute(key, crate::sdk::MACRO_ADDS_INIT)
                    || self.sdk_attribute(key, crate::sdk::MACRO_ADDS_ATTRIBUTES)
            }
            Query::WrapperTakesWrappedValue(name) => {
                let key = name_key(name);
                self.wrapped.contains(&key) || self.sdk_attribute(key, crate::sdk::WRAPPED_INIT)
            }
            Query::ProtocolWitness(name, member) => {
                self.witnesses_protocol_requirement(TypeRef::written(name), member, target)
            }
            Query::MacroConforms(name, protocol) => {
                let wanted = name_key(protocol);
                let parts = [name_key("Encodable"), name_key("Decodable")];
                let codable = name_key("Codable");
                self.type_attributes.get(&qualified_key(name)).is_some_and(|attributes| {
                    attributes.iter().any(|attribute| {
                        self.macro_conformances.get(&name_key(attribute)).is_some_and(|added| {
                            added.iter().any(|&added| added == wanted || added == codable && parts.contains(&wanted))
                        })
                    })
                })
            }
            Query::ObservableType(name) => self.observable_type(name_key(name), module),
            Query::PlainClass(name) => {
                let imports = slot.and_then(|slot| self.file_imports.get(slot));
                self.kinds_written_in(name, imports, target) == CLASS && !self.observable_type(name_key(name), module)
            }
            Query::LazyRows(owner, member) => self.lazy_rows_shown(member_key(qualified_key(owner), member)),
            Query::ViewStateWrite(owner, member, nested) => {
                self.view_members_of(owner, member).any(|&(_, state, held)| match (*nested, held) {
                    (false, _) | (true, 0) => state,
                    (true, held) if state => !self.plain_class_key(held, module),
                    (true, held) => self.observable_type(held, module),
                })
            }
            Query::AliasOf(name, target) => {
                let wanted = [qualified_key(target), qualified_key(&format!("Swift.{target}"))];
                let asked = u32::try_from(module).unwrap_or(u32::MAX);
                let mut followed = Vec::new();
                let mut current = name_key(name);
                while let Some((next, false)) = self.alias_step(current, Some(asked)) {
                    if wanted.contains(&next) {
                        return true;
                    }
                    if followed.contains(&current) {
                        return false;
                    }
                    followed.push(current);
                    current = next;
                }
                false
            }
            Query::MainActorType(name) => self.main_actor_types.binary_search(&qualified_key(name)).is_ok(),
            Query::TypeKeepsMember(name, member) => {
                self.type_attributes.get(&qualified_key(name)).is_some_and(|attributes| {
                    attributes.iter().any(|attribute| {
                        crate::norms::keeps_member(attribute, member) && !self.global_actor(name_key(attribute))
                    })
                })
            }
            Query::CalledOutsideTests(name) => {
                let key = name_key(name);
                self.untested_references.binary_search(&key).is_ok()
                    || self
                        .globals
                        .get(&key)
                        .is_some_and(|slots| slots.iter().any(|slot| self.outside_tests.binary_search(slot).is_ok()))
            }
            Query::Protocol(name) => {
                let key = name_key(name);
                let kinds = self.kinds_in(TypeRef::written(name), target);
                let found = UNBOUND_STANDARD_PROTOCOLS.contains(&name.as_str())
                    || CLASS_BOUNDS.contains(&name.as_str())
                    || kinds & PROTOCOL != 0
                    || (kinds == 0 && self.swift_protocol(key));
                if !found && kinds == 0 {
                    self.gap();
                }
                found
            }
            Query::MainActorByDefault => {
                self.modules.get(module).is_some_and(|target| target.isolation.as_deref() == Some("MainActor"))
            }
            Query::ToolsBefore(version) => {
                self.modules.get(module).and_then(|target| target.tools_version).is_some_and(|tools| tools < *version)
            }
            Query::NotDeployedFrom(introduced) => {
                let deployed = match slot {
                    Some(slot) => self.deployed_from(*introduced, slot),
                    None => self.modules.get(module).and_then(|target| introduced.judge(&target.deployment)),
                };
                Self::not_deployed(deployed)
            }
            Query::NotLocalizedPackageTarget => {
                let localized = |module: usize| {
                    self.modules.get(module).is_some_and(|target| {
                        target.package_default_localization.is_some() && target.has_package_resources
                    })
                };
                // The suggested bundle must be available in every target that compiles this file.
                !slot.map_or_else(
                    || localized(module),
                    |slot| self.file_targets.at(slot).iter().all(|&module| localized(module as usize)),
                )
            }
            Query::IsolationUnsettled => {
                let unsettled = self.modules.get(module).is_some_and(|target| target.isolation_unsettled);
                if unsettled {
                    crate::sdk::note_gap();
                }
                unsettled
            }
            Query::Either(first, second) => {
                self.answers_at_target(first, module, slot) || self.answers_at_target(second, module, slot)
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn settled(norm: impl crate::norm::Norm, sources: &[&str]) -> Vec<Vec<crate::norm::Finding>> {
    settled_in(norm, sources, Vec::new())
}

#[cfg(test)]
pub(crate) fn settled_in(
    norm: impl crate::norm::Norm,
    sources: &[&str],
    modules: Vec<Vec<Target>>,
) -> Vec<Vec<crate::norm::Finding>> {
    settled_with(norm, sources, modules, &crate::norm::Options::default())
}

#[cfg(test)]
pub(crate) fn settled_with(
    norm: impl crate::norm::Norm,
    sources: &[&str],
    modules: Vec<Vec<Target>>,
    options: &crate::norm::Options,
) -> Vec<Vec<crate::norm::Finding>> {
    settle_findings(norm, sources, modules, options, None)
}

#[cfg(test)]
pub(crate) fn settled_with_sdk(
    norm: impl crate::norm::Norm,
    sources: &[&str],
    facts: crate::sdk::Facts,
) -> Vec<Vec<crate::norm::Finding>> {
    settled_with_options_and_sdk(norm, sources, &crate::norm::Options::default(), facts)
}

#[cfg(test)]
pub(crate) fn settled_with_options_and_sdk(
    norm: impl crate::norm::Norm,
    sources: &[&str],
    options: &crate::norm::Options,
    facts: crate::sdk::Facts,
) -> Vec<Vec<crate::norm::Finding>> {
    settle_findings(norm, sources, Vec::new(), options, Some(facts))
}

#[cfg(test)]
fn settle_findings(
    norm: impl crate::norm::Norm,
    sources: &[&str],
    modules: Vec<Vec<Target>>,
    options: &crate::norm::Options,
    facts: Option<crate::sdk::Facts>,
) -> Vec<Vec<crate::norm::Finding>> {
    let files: Vec<SourceFile> = sources
        .iter()
        .enumerate()
        .map(|(number, source)| SourceFile::parse(&format!("F{number}.swift"), (*source).to_string()))
        .collect();
    let mut index = Index::build(files.iter().map(Declared::of));
    index.read_sdk(facts.map(std::sync::Arc::new));
    let modules: Vec<Target> = std::iter::once(Target::default()).chain(modules.into_iter().flatten()).collect();
    let mut assigned = FileTargets::with_capacity(files.len());
    for _ in &files {
        assigned.push((1..modules.len()).map(|module| u32::try_from(module).unwrap_or(u32::MAX)));
    }
    index.place_files(modules, assigned);
    files
        .iter()
        .enumerate()
        .map(|(slot, file)| {
            let mut reporter = crate::norm::Reporter::new(norm.id(), crate::norm::Severity::Warning);
            let checked = norm.check(file, options, &mut reporter);
            assert_eq!(checked, Ok(()));
            reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, slot)));
            for shape in &mut reporter.shapes {
                shape.norm = norm.id();
            }
            for pending in reporter
                .pending
                .iter()
                .filter(|pending| index.keeps(&pending.check, pending.name(&reporter.names), slot))
            {
                let found = pending.finding(&reporter.shapes, &reporter.names, options);
                reporter.findings.push(found);
            }
            reporter.findings
        })
        .collect()
}

#[cfg(test)]
mod tests;
