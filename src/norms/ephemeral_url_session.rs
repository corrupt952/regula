use super::bindings::bound_references;
use super::nodes::{accessed_member, bare, code_slice, generic_shadows, has_modifier_child, node_range, node_text};
use super::strings;
use super::types::ungroup;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};
use std::collections::{HashSet, VecDeque};

const INVALIDATION_METHODS: &[&str] = &["finishTasksAndInvalidate", "invalidateAndCancel"];

pub(super) struct EphemeralUrlSession;

impl Norm for EphemeralUrlSession {
    norm_meta! {
        id: "ephemeral-url-session",
        group: Safety,
        description: "Reuse a long-lived `URLSession` instead of creating one inside a function or closure without invalidating or returning it; ephemeral sessions cannot reuse connections, and sessions with a delegate strongly retain the delegate until invalidated",
        references: &["https://developer.apple.com/documentation/foundation/urlsession"],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("URLSession") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(matched) = url_session_construction(file, call) else { continue };
            let Some(scope) = enclosing_function_or_closure_body(file, call) else { continue };
            if handles_without_leak(file, call, scope) {
                continue;
            }
            let (start, end) = node_range(file, call);
            let message = if matched.has_delegate {
                "Reuse a long-lived `URLSession` or call `finishTasksAndInvalidate()` / `invalidateAndCancel()` before leaving this scope; a session with a delegate retains its delegate strongly until invalidated."
            } else {
                "Reuse a long-lived `URLSession` (such as `URLSession.shared` or a stored instance) instead of creating one per call, or call `finishTasksAndInvalidate()` / `invalidateAndCancel()` when done."
            };
            reporter.report(start, end, message);
            reporter.unless(Query::Global(matched.root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nfunc f(_ url: URL) async throws {\n  _ = try await URLSession.shared.data(from: url)\n}",
                "import Foundation\nfinal class C {\n  let session = URLSession(configuration: .default)\n}",
                "import Foundation\nfunc make() -> URLSession {\n  let s = URLSession(configuration: .default)\n  return s\n}",
                "import Foundation\nfunc f(_ url: URL) async throws {\n  let s = URLSession(configuration: .default)\n  defer { s.finishTasksAndInvalidate() }\n  _ = try await s.data(from: url)\n}",
                "import Foundation\nfunc f() {\n  let s = URLSession(configuration: .ephemeral)\n  s.invalidateAndCancel()\n}",
                "import Foundation\nfunc f(_ register: (URLSession) -> Void) {\n  let s = URLSession(configuration: .default)\n  register(s)\n}",
                "struct URLSession {\n  struct Config { static let `default` = Config() }\n  init(configuration: Config) {}\n}\nfunc f() {\n  let _ = URLSession(configuration: .default)\n}",
            ]),
            invalid: strings(&[
                "import Foundation\nfunc f(_ url: URL) async throws {\n  let s = URLSession(configuration: .default)\n  _ = try await s.data(from: url)\n}",
                "import Foundation\nfunc f(_ url: URL) async throws {\n  let s = URLSession(configuration: .ephemeral, delegate: nil, delegateQueue: nil)\n  _ = try await s.data(from: url)\n}",
                "import Foundation\nfunc f(_ url: URL) async throws {\n  _ = try await URLSession(configuration: .default).data(from: url)\n}",
                "import Foundation\nfunc f() {\n  let _: URLSession = .init(configuration: .ephemeral)\n}",
            ]),
            ..Examples::default()
        }
    }
}

struct SessionMatch {
    root: &'static str,
    has_delegate: bool,
}

fn url_session_construction(file: &SourceFile, call: usize) -> Option<SessionMatch> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let at = node_range(file, callee).0;
    let root = if syntax.kind(callee) == NodeKind::MemberAccessExpr && syntax.children(callee).is_empty() {
        implicit_member_url_session(file, call, callee, at)?
    } else {
        let tokens = code_slice(file, callee);
        let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
        let trimmed = match texts.as_slice() {
            [head @ .., ".", "init"] => head,
            all => all,
        };
        match trimmed {
            ["URLSession"] => "URLSession",
            ["Foundation", ".", "URLSession"] => "Foundation",
            _ => return None,
        }
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    labeled_arg_value(file, call, "configuration")?;
    let has_delegate = labeled_arg_value(file, call, "delegate").is_some_and(|value| !is_nil_literal(file, value));
    Some(SessionMatch { root, has_delegate })
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells optional types with trailing `?`/`!` and module qualification with `Foundation.`"
)]
fn implicit_member_url_session(file: &SourceFile, call: usize, callee: usize, at: usize) -> Option<&'static str> {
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
    let mut written = node_text(file, annotation).trim();
    written = written.strip_prefix(':').unwrap_or(written).trim();
    while let Some(rest) = written.strip_suffix('?').or_else(|| written.strip_suffix('!')) {
        written = rest.trim();
    }
    let root = match written {
        "URLSession" => "URLSession",
        "Foundation.URLSession" => "Foundation",
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some(root)
}

fn labeled_arg_value(file: &SourceFile, call: usize, wanted: &str) -> Option<usize> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    let arg = syntax.children(list).into_iter().find(|&part| {
        syntax.kind(part) == NodeKind::LabeledExpr
            && matches!(
                code_slice(file, part),
                [label, colon, ..] if file.code_text(*colon) == ":" && bare(file.code_text(*label)) == wanted
            )
    })?;
    syntax.children(arg).last()
}

fn is_nil_literal(file: &SourceFile, expr: usize) -> bool {
    let syntax = &file.syntax;
    let mut node = ungroup(file, expr);
    while syntax.kind(node) == NodeKind::TupleExpr {
        let Some([element]) = syntax.children(node).exact() else { break };
        let Some([inner]) = syntax.children(element).exact() else { break };
        if matches!(code_slice(file, element), [_, colon, ..] if file.code_text(*colon) == ":") {
            break;
        }
        node = inner;
    }
    syntax.kind(node) == NodeKind::NilLiteralExpr
}

fn enclosing_function_or_closure_body(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let mut below = node;
    for ancestor in syntax.ancestors(node) {
        let kind = syntax.kind(ancestor);
        match kind {
            NodeKind::Decl(PortKind::Var | PortKind::Let)
                if (has_modifier_child(file, ancestor, "lazy")
                    || has_modifier_child(file, ancestor, "static")
                    || has_modifier_child(file, ancestor, "class"))
                    && syntax.kind(below) == NodeKind::PatternBinding =>
            {
                return None;
            }
            NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Deinit | PortKind::Subscript) => {
                if syntax.kind(below) == NodeKind::CodeBlock {
                    return Some(below);
                }
                return None;
            }
            NodeKind::ClosureExpr => return Some(ancestor),
            NodeKind::AccessorBlock => {
                if syntax.kind(below) == NodeKind::CodeBlock {
                    return Some(below);
                }
                return Some(ancestor);
            }
            NodeKind::Decl(
                PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor | PortKind::Extension,
            ) => return None,
            _ => {}
        }
        below = ancestor;
    }
    None
}

fn handles_without_leak(file: &SourceFile, call: usize, scope: usize) -> bool {
    let syntax = &file.syntax;
    let mut expr = call;
    while let Some(parent) = syntax.parent(expr) {
        match syntax.kind(parent) {
            NodeKind::TupleExpr if syntax.children(parent).len() == 1 => expr = parent,
            NodeKind::ForceUnwrapExpr | NodeKind::OptionalChainingExpr => expr = parent,
            _ => break,
        }
    }
    let Some(parent) = syntax.parent(expr) else { return false };

    // Case 1: direct binding `let session = URLSession(...)`
    if syntax.kind(parent) == NodeKind::InitializerClause
        && let Some(binding) = syntax.parent(parent).filter(|&p| syntax.kind(p) == NodeKind::PatternBinding)
    {
        if let Some(pattern) = syntax.children(binding).first() {
            let names = pattern_names(file, pattern);
            if names.is_empty() || names.iter().all(|n| n == "_") {
                return false;
            }
            return local_aliases_escape_or_invalidate(file, scope, &names);
        }
        return false;
    }

    // Case 2: direct escape or direct invalidation of temporary expression
    match syntax.kind(parent) {
        NodeKind::ReturnStmt | NodeKind::LabeledExpr | NodeKind::CollectionExpr => return true,
        NodeKind::SequenceExpr => {
            let parts = syntax.children(parent);
            if let Some([target, op, value]) = parts.exact::<3>()
                && value == expr
                && syntax.kind(op) == NodeKind::AssignmentExpr
            {
                return node_text(file, target).trim() != "_";
            }
        }
        NodeKind::MemberAccessExpr => {
            if let Some(member) = accessed_member(file, parent)
                && INVALIDATION_METHODS.contains(&member)
            {
                return true;
            }
        }
        NodeKind::CodeBlock if parent == scope => return is_implicit_return_scope(file, scope, expr),
        NodeKind::ClosureExpr if parent == scope => return is_implicit_return_scope(file, scope, expr),
        _ => {}
    }
    false
}

fn local_aliases_escape_or_invalidate(file: &SourceFile, scope: usize, initial_names: &[String]) -> bool {
    let syntax = &file.syntax;
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    for name in initial_names {
        if visited.insert(name.clone()) {
            queue.push_back(name.clone());
        }
    }

    let refs: Vec<usize> = syntax.of_kind_within(NodeKind::DeclReferenceExpr, scope).collect();
    while let Some(name) = queue.pop_front() {
        for &reference in &refs {
            let ref_name = bare(node_text(file, reference).trim());
            if ref_name != name {
                continue;
            }
            // Skip the declaration pattern itself (e.g. `let session = ...`)
            if is_binding_name(file, reference) {
                continue;
            }
            let Some(parent) = syntax.parent(reference) else { continue };
            match syntax.kind(parent) {
                NodeKind::MemberAccessExpr => {
                    if syntax.children(parent).first() == Some(reference)
                        && let Some(member) = accessed_member(file, parent)
                        && INVALIDATION_METHODS.contains(&member)
                    {
                        return true;
                    }
                    // e.g. `self.session = session` is SequenceExpr; `session.data(...)` is neither escape nor invalidate
                }
                NodeKind::ReturnStmt | NodeKind::LabeledExpr | NodeKind::CollectionExpr => return true,
                NodeKind::TupleExpr if syntax.children(parent).len() > 1 => return true,
                NodeKind::InitializerClause => {
                    if let Some(binding) = syntax.parent(parent).filter(|&p| syntax.kind(p) == NodeKind::PatternBinding)
                        && let Some(pattern) = syntax.children(binding).first()
                    {
                        for alias_name in pattern_names(file, pattern) {
                            if alias_name != "_" && visited.insert(alias_name.clone()) {
                                queue.push_back(alias_name);
                            }
                        }
                    }
                }
                NodeKind::SequenceExpr => {
                    let parts = syntax.children(parent);
                    if let Some([target, op, value]) = parts.exact::<3>()
                        && value == reference
                        && syntax.kind(op) == NodeKind::AssignmentExpr
                    {
                        let target_text = node_text(file, target).trim();
                        if target_text != "_" {
                            // Assigning to property, static, subscript, or outer variable escapes.
                            if !is_simple_local_var(file, target, scope) {
                                return true;
                            }
                            let target_name = bare(target_text).to_string();
                            if visited.insert(target_name.clone()) {
                                queue.push_back(target_name);
                            }
                        }
                    }
                }
                NodeKind::CodeBlock | NodeKind::ClosureExpr
                    if parent == scope && is_implicit_return_scope(file, scope, reference) =>
                {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

fn pattern_names(file: &SourceFile, pattern: usize) -> Vec<String> {
    let syntax = &file.syntax;
    match syntax.kind(pattern) {
        NodeKind::IdentifierPattern | NodeKind::DeclReferenceExpr => {
            vec![bare(node_text(file, pattern).trim()).to_string()]
        }
        _ => {
            let mut names: Vec<String> = syntax
                .of_kind_within(NodeKind::IdentifierPattern, pattern)
                .map(|node| bare(node_text(file, node).trim()).to_string())
                .collect();
            if names.is_empty() {
                names = bound_references(file, pattern).map(|r| bare(node_text(file, r).trim()).to_string()).collect();
            }
            names
        }
    }
}

fn is_binding_name(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    syntax.ancestors(node).any(|ancestor| {
        matches!(syntax.kind(ancestor), NodeKind::IdentifierPattern | NodeKind::ValueBindingPattern)
            && syntax.parent(ancestor).is_some_and(|p| syntax.kind(p) == NodeKind::PatternBinding)
    })
}

fn is_simple_local_var(file: &SourceFile, target: usize, scope: usize) -> bool {
    let syntax = &file.syntax;
    let target = ungroup(file, target);
    if syntax.kind(target) != NodeKind::DeclReferenceExpr {
        return false;
    }
    let name = bare(node_text(file, target).trim());
    let at = node_range(file, target).0;
    let (scope_start, scope_end) = node_range(file, scope);
    file.bindings()
        .innermost_span(name, at)
        .is_some_and(|(decl_start, _)| decl_start >= scope_start && decl_start < scope_end)
}

fn is_implicit_return_scope(file: &SourceFile, scope: usize, node: usize) -> bool {
    let syntax = &file.syntax;
    let statements: Vec<usize> =
        syntax.children(scope).into_iter().filter(|&c| syntax.kind(c) != NodeKind::ClosureSignature).collect();
    if statements.last() != Some(&node) {
        return false;
    }
    match syntax.kind(scope) {
        NodeKind::ClosureExpr => true,
        NodeKind::CodeBlock => syntax.parent(scope).is_some_and(|owner| {
            matches!(syntax.kind(owner), NodeKind::Decl(PortKind::Func | PortKind::Subscript))
                && file.code_of(owner).iter().any(|&tok| file.code_text(tok) == "->")
        }),
        _ => false,
    }
}
