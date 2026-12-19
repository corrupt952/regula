use super::nodes::{bare, node_range, node_text};
use super::types::Types;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};

enum Origin<'a> {
    Parameter(usize),
    Declared(usize, &'a str),
}

pub(super) fn reference(file: &SourceFile, node: usize) -> Option<(&str, usize)> {
    let (origin, declared_at) = origin(file, node)?;
    let nominal = match origin {
        Origin::Parameter(parameter) => file.types().nominal(node).or_else(|| inout_nominal(file, parameter))?,
        Origin::Declared(declared, name) => declared_type(file, declared, name)?,
    };
    (!declares_type(file, nominal)).then_some((nominal, declared_at))
}

pub(super) fn declared_elsewhere(name: &str) -> crate::module::Query {
    use crate::module::Query;
    Query::Either(Box::new(Query::DeclaresType(name.to_string())), Box::new(Query::Global(name.to_string())))
}

pub(crate) const RECEIVER_PROTOCOLS: &[&str] = &[
    "Sequence",
    "Collection",
    "BidirectionalCollection",
    "RandomAccessCollection",
    "MutableCollection",
    "RangeReplaceableCollection",
    "StringProtocol",
    "Equatable",
    "Hashable",
    "Comparable",
    "Codable",
    "Encodable",
    "Decodable",
    "Sendable",
    "Copyable",
    "Escapable",
    "CustomStringConvertible",
    "CustomDebugStringConvertible",
    "CustomReflectable",
    "LosslessStringConvertible",
    "TextOutputStream",
    "TextOutputStreamable",
    "ExpressibleByStringLiteral",
    "ExpressibleByStringInterpolation",
    "ExpressibleByExtendedGraphemeClusterLiteral",
    "ExpressibleByUnicodeScalarLiteral",
    "ExpressibleByArrayLiteral",
    "ExpressibleByDictionaryLiteral",
    "DataProtocol",
    "MutableDataProtocol",
    "ContiguousBytes",
];

pub(crate) enum Operand<'a> {
    Any,
    Named(&'a str),
}

#[expect(clippy::disallowed_methods, reason = "`@` opens a Swift attribute")]
pub(crate) fn plus_operand(file: &SourceFile, index: usize) -> Option<Operand<'_>> {
    let decl = &file.decls[index];
    (decl.kind == DeclKind::Func && matches!(decl.name.as_deref(), Some("+" | "+="))).then_some(())?;
    let name = decl.name_token?;
    let end = decl.body.map_or(decl.last, |(open, _)| open);
    let tokens: Vec<&str> = file.code_between(name + 1, end).map(|token| file.token_text(token)).collect();
    let mut generics = Vec::new();
    let mut at = 0;
    if tokens.first() == Some(&"<") {
        let mut depth = 0usize;
        for (position, &text) in tokens.iter().enumerate() {
            match text {
                "<" | "(" | "[" => depth += 1,
                ">" | ")" | "]" => depth = depth.saturating_sub(1),
                _ if depth == 1 && matches!(tokens[position - 1], "<" | ",") => generics.push(text),
                _ => {}
            }
            if depth == 0 {
                at = position + 1;
                break;
            }
        }
    }
    (tokens.get(at) == Some(&"(")).then_some(())?;
    let mut depth = 0usize;
    let first: Vec<&str> = tokens[at + 1..]
        .iter()
        .copied()
        .take_while(|&text| match text {
            "(" | "[" | "<" => {
                depth += 1;
                true
            }
            ")" | "]" | ">" if depth > 0 => {
                depth -= 1;
                true
            }
            ")" | "]" | ">" | "," => depth > 0,
            _ => true,
        })
        .collect();
    let colon = first.iter().position(|&text| text == ":")?;
    let mut written = &first[colon + 1..];
    loop {
        written = match written {
            ["@", _, rest @ ..] => rest,
            [attribute, rest @ ..] if attribute.starts_with('@') => rest,
            ["inout" | "borrowing" | "consuming" | "sending" | "__owned" | "__shared", rest @ ..] => rest,
            _ => break,
        };
    }
    match written {
        ["some" | "any", ..] => Some(Operand::Any),
        ["[", inner @ ..] => {
            let mut depth = 0usize;
            let keyed = inner.iter().any(|&text| {
                match text {
                    "[" | "(" | "<" => depth += 1,
                    "]" | ")" | ">" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                depth == 0 && text == ":"
            });
            Some(Operand::Named(if keyed { "Dictionary" } else { "Array" }))
        }
        [first, rest @ ..] if *first != "(" => {
            let (mut name, mut rest) = (*first, rest);
            while let [".", next, tail @ ..] = rest {
                (name, rest) = (*next, tail);
            }
            if generics.contains(&name) {
                return Some(Operand::Any);
            }
            if name != "Self" {
                return Some(Operand::Named(bare(name)));
            }
            let owner = &file.decls[decl.parent?];
            match owner.kind {
                DeclKind::Protocol => Some(Operand::Any),
                kind if kind.is_type() || kind == DeclKind::Extension => {
                    let owner = owner.name.as_deref()?;
                    Some(Operand::Named(bare(owner.rsplit('.').next().unwrap_or(owner).trim())))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub(super) fn plus_overloaded_here(file: &SourceFile, ty: Option<&str>) -> bool {
    (0..file.decls.len()).filter_map(|index| plus_operand(file, index)).any(|operand| match (operand, ty) {
        (Operand::Any, _) | (_, None) => true,
        (Operand::Named(name), Some(ty)) => {
            name == ty
                || RECEIVER_PROTOCOLS.contains(&name)
                || file.decls.iter().any(|decl| decl.kind == DeclKind::Protocol && decl.name.as_deref() == Some(name))
        }
    })
}

pub(super) fn annotation(file: &SourceFile, node: usize) -> Option<&str> {
    match origin(file, node)?.0 {
        Origin::Parameter(parameter) => Some(parameter_annotation(file, parameter)?.1),
        Origin::Declared(declared, name) => {
            let annotation = Types::bound_named(file, declared, name)?.annotation?;
            Some(node_text(file, annotation).trim())
        }
    }
}

pub(super) fn declaration(file: &SourceFile, node: usize) -> Option<usize> {
    match origin(file, node)?.0 {
        Origin::Declared(declared, _) => Some(declared),
        Origin::Parameter(_) => None,
    }
}

pub(super) fn constructed_collection(file: &SourceFile, node: usize) -> Option<&str> {
    let Origin::Declared(declared, name) = origin(file, node)?.0 else { return None };
    let callee = constructor(file, declared, name)?;
    (file.syntax.kind(callee) == NodeKind::CollectionExpr || generic_name(file, callee).is_some())
        .then(|| node_text(file, callee).trim())
}

fn constructor(file: &SourceFile, declared: usize, name: &str) -> Option<usize> {
    let bound = Types::bound_named(file, declared, name)?;
    let call = bound.value.filter(|_| bound.annotation.is_none())?;
    let syntax = &file.syntax;
    (syntax.kind(call) == NodeKind::FunctionCallExpr).then_some(())?;
    syntax.children(call).first()
}

fn generic_name(file: &SourceFile, callee: usize) -> Option<&str> {
    let syntax = &file.syntax;
    (syntax.kind(callee) == NodeKind::DeclReferenceExpr).then_some(())?;
    let clause =
        syntax.children(callee).into_iter().find(|&child| syntax.kind(child) == NodeKind::GenericArgumentClause)?;
    let (start, end) = (syntax.nodes[callee].start as usize, syntax.nodes[clause].start as usize);
    Some(bare(file.text[start..end].trim()))
}

fn origin(file: &SourceFile, node: usize) -> Option<(Origin<'_>, usize)> {
    let at = node_range(file, node).0;
    let bindings = file.bindings();
    match file.syntax.kind(node) {
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, node).trim());
            match bindings.parameter_of(name, at) {
                Some(parameter) => Some((Origin::Parameter(parameter), node_range(file, parameter).0)),
                None => {
                    let declared = bindings.declared_by(name, at)?;
                    Some((Origin::Declared(declared, name), declaration_start(file, declared)))
                }
            }
        }
        NodeKind::MemberAccessExpr => {
            #[expect(clippy::disallowed_methods, reason = "`self.` is Swift's member access on self")]
            let name = node_text(file, node).trim().strip_prefix("self.")?.trim();
            let declared = match bindings.declared_by(name, at) {
                Some(declared) if file.decls[declared].context == Context::TypeBody => declared,
                _ => property_of_enclosing_type(file, name, at)?,
            };
            Some((Origin::Declared(declared, name), 0))
        }
        _ => None,
    }
}

pub(super) fn owner_path(file: &SourceFile, at: usize) -> Option<String> {
    let mut current = super::lint::enclosing_decl(file, at)
        .and_then(|decl| file.decls.iter().position(|candidate| std::ptr::eq(candidate, decl)));
    while let Some(index) = current {
        let decl = &file.decls[index];
        if decl.kind.is_type() || decl.kind == DeclKind::Extension {
            break;
        }
        current = decl.parent;
    }
    let mut names = Vec::new();
    while let Some(index) = current {
        names.push(file.decls[index].name.as_deref()?);
        current = file.decls[index].parent;
    }
    names.reverse();
    (!names.is_empty()).then(|| names.join("."))
}

fn property_of_enclosing_type(file: &SourceFile, name: &str, at: usize) -> Option<usize> {
    let mut owner = super::lint::enclosing_decl(file, at)
        .and_then(|decl| file.decls.iter().position(|candidate| std::ptr::eq(candidate, decl)));
    while let Some(index) = owner {
        let decl = &file.decls[index];
        if decl.kind.is_type() || decl.kind == DeclKind::Extension {
            break;
        }
        owner = decl.parent;
    }
    let owner = owner?;
    file.decls.iter().position(|decl| {
        decl.context == Context::TypeBody
            && decl.kind.is_property()
            && decl.name.as_deref() == Some(name)
            && decl.parent == Some(owner)
    })
}

fn declared_type<'a>(file: &'a SourceFile, declared: usize, name: &str) -> Option<&'a str> {
    let types = file.types();
    if let Some(callee) = constructor(file, declared, name) {
        if file.syntax.kind(callee) == NodeKind::CollectionExpr {
            return types.nominal(callee);
        }
        if let Some(generic) = generic_name(file, callee) {
            return Some(generic);
        }
    }
    types.declared_nominal(declared, name)
}

#[expect(
    clippy::disallowed_methods,
    reason = "`inout` is Swift's parameter modifier, and `[T]` and `Name<T>` are its type syntax"
)]
fn parameter_annotation(file: &SourceFile, parameter: usize) -> Option<(bool, &str)> {
    let text = node_text(file, parameter);
    let annotation = text.split_once(':')?.1.split('=').next()?.trim();
    match annotation.strip_prefix("inout") {
        Some(rest) => Some((true, rest.trim())),
        None => Some((false, annotation)),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[T]` and `Name<T>` are Swift's type syntax for the standard library's value collections"
)]
fn inout_nominal(file: &SourceFile, parameter: usize) -> Option<&str> {
    let (inout, annotation) = parameter_annotation(file, parameter)?;
    if !inout || annotation.ends_with(['?', '!']) {
        return None;
    }
    if let Some(inner) = annotation.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        return Some(if keyed(inner) { "Dictionary" } else { "Array" });
    }
    let base = annotation.split('<').next()?.trim();
    matches!(base, "Array" | "ContiguousArray" | "String" | "Substring" | "Data" | "Dictionary").then_some(base)
}

fn keyed(inner: &str) -> bool {
    let mut depth = 0usize;
    inner.chars().any(|c| {
        match c {
            '[' | '(' | '<' => depth += 1,
            ']' | ')' | '>' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && c == ':'
    })
}

fn declaration_start(file: &SourceFile, declared: usize) -> usize {
    let decl = &file.decls[declared];
    if decl.context == Context::CodeBody { file.decl_start(decl) } else { 0 }
}

fn declares_type(file: &SourceFile, name: &str) -> bool {
    file.decls
        .iter()
        .any(|decl| (decl.kind.is_type() || decl.kind == DeclKind::Typealias) && decl.name.as_deref() == Some(name))
}
