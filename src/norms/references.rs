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

pub(super) fn annotation(file: &SourceFile, node: usize) -> Option<&str> {
    match origin(file, node)?.0 {
        Origin::Parameter(parameter) => Some(parameter_annotation(file, parameter)?.1),
        Origin::Declared(declared, name) => {
            let annotation = Types::bound_named(file, declared, name)?.annotation?;
            Some(node_text(file, annotation).trim())
        }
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
