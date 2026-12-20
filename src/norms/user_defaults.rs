use super::bindings::bound_references;
use super::nodes::{accessed_member, bare, code_slice, generic_shadows, node_range, node_text};
use super::safety::{code_block_discards_value, self_member};
use super::strings;
use super::types::{Types, ungroup};
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{DeclKind, NodeKind, SourceFile};

const MAX_DEPTH: usize = 6;

pub(super) struct NoUserDefaultsSynchronize;

impl Norm for NoUserDefaultsSynchronize {
    norm_meta! {
        id: "no-userdefaults-synchronize",
        group: Lint,
        description: "Remove calls to `UserDefaults.synchronize()`; it is unnecessary and does not provide reliable synchronization on modern Apple platforms (verify callers that inspect its `Bool` return value)",
        references: &["https://developer.apple.com/documentation/foundation/userdefaults/synchronize()"],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("synchronize") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(callee) = parts.first() else { continue };
            if accessed_member(file, callee) != Some("synchronize") {
                continue;
            }
            if !has_no_arguments(file, call) {
                continue;
            }
            let Some(receiver) = syntax.children(callee).first() else { continue };
            let Some(root) = resolve_user_defaults(file, receiver, MAX_DEPTH) else { continue };
            let (start, end) = node_range(file, call);
            let message = if return_value_used(file, call) {
                "Remove `UserDefaults.synchronize()`; it is unnecessary. Check the code that relies on its `Bool` return value before removing it."
            } else {
                "Remove `UserDefaults.synchronize()`; it is unnecessary because preferences are persisted asynchronously."
            };
            reporter.report(start, end, message);
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nfunc sync(cloud: NSUbiquitousKeyValueStore) {\n  cloud.synchronize()\n}",
                "struct Store {\n  func synchronize() -> Bool { true }\n}\nfunc run(_ store: Store) {\n  store.synchronize()\n}",
                "struct UserDefaults {\n  static let standard = UserDefaults()\n  func synchronize() -> Bool { true }\n}\nfunc run() {\n  UserDefaults.standard.synchronize()\n}",
                "import Foundation\nfunc run() {\n  UserDefaults.standard.synchronize(true)\n}",
                "import Foundation\nfunc run() {\n  let fn = UserDefaults.standard.synchronize\n  _ = fn\n}",
            ]),
            invalid: strings(&[
                "import Foundation\nfunc save() {\n  UserDefaults.standard.synchronize()\n}",
                "import Foundation\nfunc save() {\n  Foundation.UserDefaults.standard.synchronize()\n}",
                "import Foundation\nfunc save() {\n  UserDefaults(suiteName: \"group.app\")?.synchronize()\n}",
                "import Foundation\nfunc save(_ defaults: UserDefaults) {\n  defaults.synchronize()\n}",
                "import Foundation\nfunc save(_ defaults: UserDefaults) {\n  if defaults.synchronize() {\n    print(\"ok\")\n  }\n}",
                "import Foundation\nclass AppDefaults: UserDefaults {}\nfunc save(_ defaults: AppDefaults) {\n  defaults.synchronize()\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn has_no_arguments(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    if parts.iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr) {
        return false;
    }
    let Some(list) = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    !syntax.children(list).iter().any(|part| syntax.kind(part) == NodeKind::LabeledExpr)
}

fn return_value_used(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let mut node = call;
    while let Some(parent) = syntax.parent(node) {
        match syntax.kind(parent) {
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => node = parent,
            NodeKind::TupleExpr if syntax.children(parent).len() == 1 => node = parent,
            _ => break,
        }
    }
    let Some(parent) = syntax.parent(node) else { return false };
    match syntax.kind(parent) {
        NodeKind::SourceFile | NodeKind::IfConfigClause => false,
        NodeKind::CodeBlock => !code_block_discards_value(file, parent),
        NodeKind::ClosureExpr => {
            syntax.children(parent).iter().filter(|&part| syntax.kind(part) != NodeKind::ClosureSignature).count() > 1
        }
        NodeKind::SequenceExpr => {
            let parts = syntax.children(parent);
            let discarded = parts.exact::<3>().is_some_and(|[target, op, value]| {
                value == node && syntax.kind(op) == NodeKind::AssignmentExpr && node_text(file, target).trim() == "_"
            });
            !discarded
        }
        _ => true,
    }
}

fn resolve_user_defaults(file: &SourceFile, node: usize, depth: usize) -> Option<&'static str> {
    let depth = depth.checked_sub(1)?;
    let syntax = &file.syntax;
    let mut expr = ungroup(file, node);
    while matches!(syntax.kind(expr), NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr) {
        expr = ungroup(file, syntax.children(expr).first()?);
    }
    let at = node_range(file, expr).0;
    match syntax.kind(expr) {
        NodeKind::MemberAccessExpr => {
            if let Some(root) = qualified_user_defaults_member(file, expr) {
                return not_shadowed(file, expr, at, root);
            }
            let member = accessed_member(file, expr)?;
            let base = syntax.children(expr).first().map(|base| ungroup(file, base))?;
            if syntax.kind(base) == NodeKind::DeclReferenceExpr && node_text(file, base).trim() == "self" {
                let declared = self_member(file, node_range(file, base).0, member)?;
                return resolve_decl_binding(file, declared, member, depth);
            }
            None
        }
        NodeKind::FunctionCallExpr => {
            let callee = syntax.children(expr).first()?;
            let root = type_expr_root(file, callee, at)?;
            Some(root)
        }
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, expr).trim());
            let bindings = file.bindings();
            if let Some(parameter) = bindings.parameter_of(name, at) {
                return written_type_of_parameter(file, parameter)
                    .and_then(|written| written_user_defaults(file, written, node_range(file, parameter).0, expr));
            }
            if let Some(declared) = bindings.declared_by(name, at) {
                return resolve_decl_binding(file, declared, name, depth);
            }
            let value = condition_binding_value(file, expr, name)?;
            resolve_user_defaults(file, value, depth)
        }
        _ => None,
    }
}

fn resolve_decl_binding(file: &SourceFile, declared: usize, name: &str, depth: usize) -> Option<&'static str> {
    let bound = Types::bound_named(file, declared, name)?;
    if let Some(annotation) = bound.annotation {
        let written = node_text(file, annotation);
        return written_user_defaults(file, written, node_range(file, annotation).0, annotation);
    }
    resolve_user_defaults(file, bound.value?, depth)
}

fn not_shadowed(file: &SourceFile, node: usize, at: usize, root: &'static str) -> Option<&'static str> {
    if file.bindings().hides(root, at) || generic_shadows(file, node, root) {
        return None;
    }
    Some(root)
}

fn qualified_user_defaults_member(file: &SourceFile, expr: usize) -> Option<&'static str> {
    let tokens = code_slice(file, expr);
    match tokens.iter().map(|&t| file.code_text(t)).collect::<Vec<_>>().as_slice() {
        ["UserDefaults", ".", _] => Some("UserDefaults"),
        ["Foundation", ".", "UserDefaults", ".", _] => Some("Foundation"),
        _ => None,
    }
}

fn type_expr_root(file: &SourceFile, callee: usize, at: usize) -> Option<&'static str> {
    let tokens = code_slice(file, callee);
    let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
    let trimmed = match texts.as_slice() {
        [head @ .., ".", "init"] => head,
        all => all,
    };
    match trimmed {
        ["UserDefaults"] => not_shadowed(file, callee, at, "UserDefaults"),
        ["Foundation", ".", "UserDefaults"] => not_shadowed(file, callee, at, "Foundation"),
        [name] => subclass_root(file, bare(name), at),
        _ => None,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells optional types with trailing `?`/`!` or `Optional<...>` and module qualification with `Foundation.`"
)]
fn unwrap_type_text(mut text: &str) -> &str {
    loop {
        text = text.trim();
        if let Some(rest) = text.strip_suffix('?').or_else(|| text.strip_suffix('!')) {
            text = rest;
            continue;
        }
        if let Some(inner) = text.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')) {
            text = inner;
            continue;
        }
        if let Some(inner) = text.strip_prefix("Optional<").and_then(|rest| rest.strip_suffix('>')) {
            text = inner;
            continue;
        }
        if let Some(inner) = text.strip_prefix("ImplicitlyUnwrappedOptional<").and_then(|rest| rest.strip_suffix('>')) {
            text = inner;
            continue;
        }
        break;
    }
    text
}

#[expect(clippy::disallowed_methods, reason = "`Foundation.` qualifies `UserDefaults` with its SDK module")]
fn written_user_defaults(file: &SourceFile, written: &str, at: usize, node: usize) -> Option<&'static str> {
    let unwrapped = unwrap_type_text(written);
    if unwrapped == "UserDefaults" {
        return not_shadowed(file, node, at, "UserDefaults");
    }
    if let Some(rest) = unwrapped.strip_prefix("Foundation.")
        && rest.trim() == "UserDefaults"
    {
        return not_shadowed(file, node, at, "Foundation");
    }
    subclass_root(file, bare(unwrapped), at)
}

#[expect(clippy::disallowed_methods, reason = "`Foundation.` qualifies `UserDefaults` with its SDK module")]
fn subclass_root(file: &SourceFile, name: &str, _use_at: usize) -> Option<&'static str> {
    let mut current = name;
    for _ in 0..MAX_DEPTH {
        let index = file.decls.iter().position(|decl| {
            decl.kind == DeclKind::Class && decl.name.as_deref().map(bare) == Some(current) && decl.inherits.is_some()
        })?;
        let decl = &file.decls[index];
        let inherits = decl.inherits.as_deref()?;
        let base = inherits.split(',').next()?.trim();
        let decl_at = file.tokens[decl.keyword].start();
        if base == "UserDefaults" {
            return (!file.bindings().hides("UserDefaults", decl_at)).then_some("UserDefaults");
        }
        if let Some(rest) = base.strip_prefix("Foundation.")
            && rest.trim() == "UserDefaults"
        {
            return (!file.bindings().hides("Foundation", decl_at)).then_some("Foundation");
        }
        current = bare(base);
    }
    None
}

fn written_type_of_parameter(file: &SourceFile, parameter: usize) -> Option<&str> {
    let (start, end) = node_range(file, parameter);
    let first = file.code.partition_point(|&token| file.code_token(token).start() < start);
    let mut tokens = file.code[first..].iter().copied().take_while(|&token| file.code_token(token).end() <= end);
    tokens.by_ref().find(|&token| file.code_text(token) == ":")?;
    let mut depth = 0usize;
    let mut from = None;
    let mut to = None;
    for token in tokens {
        match file.code_text(token) {
            "(" | "[" | "<" => depth += 1,
            ")" | "]" | ">" => depth = depth.saturating_sub(1),
            "=" if depth == 0 => break,
            _ => {}
        }
        from.get_or_insert(file.code_token(token).start());
        to = Some(file.code_token(token).end());
    }
    Some(file.text[from?..to?].trim())
}

fn condition_binding_value(file: &SourceFile, node: usize, name: &str) -> Option<usize> {
    let syntax = &file.syntax;
    let use_start = node_range(file, node).0;
    let mut below = node;
    for ancestor in syntax.ancestors(node) {
        match syntax.kind(ancestor) {
            NodeKind::IfExpr | NodeKind::WhileStmt => {
                if let Some(value) = condition_list_binding(file, ancestor, name) {
                    return Some(value);
                }
            }
            NodeKind::CodeBlock => {
                for stmt in syntax.children(ancestor) {
                    if stmt == below || syntax.nodes[stmt].start as usize >= use_start {
                        break;
                    }
                    if syntax.kind(stmt) == NodeKind::GuardStmt
                        && let Some(value) = condition_list_binding(file, stmt, name)
                    {
                        return Some(value);
                    }
                }
            }
            NodeKind::Decl(_) => break,
            _ => {}
        }
        below = ancestor;
    }
    None
}

fn condition_list_binding(file: &SourceFile, stmt: usize, name: &str) -> Option<usize> {
    let syntax = &file.syntax;
    for element in syntax.of_kind_within(NodeKind::ConditionElement, stmt) {
        let is_direct = syntax.ancestors(element).find(|&a| {
            matches!(syntax.kind(a), NodeKind::IfExpr | NodeKind::WhileStmt | NodeKind::GuardStmt | NodeKind::CodeBlock)
        }) == Some(stmt);
        if !is_direct {
            continue;
        }
        let Some(pattern) = syntax
            .children(element)
            .into_iter()
            .find(|&c| matches!(syntax.kind(c), NodeKind::ValueBindingPattern | NodeKind::ExpressionPattern))
        else {
            continue;
        };
        if syntax.kind(pattern) == NodeKind::ExpressionPattern
            && !matches!(code_slice(file, element).first().map(|&tok| file.code_text(tok)), Some("let" | "var"))
        {
            continue;
        }
        if !bound_references(file, pattern).any(|reference| bare(node_text(file, reference).trim()) == name) {
            continue;
        }
        if let Some(init) =
            syntax.children(element).into_iter().find(|&c| syntax.kind(c) == NodeKind::InitializerClause)
        {
            return syntax.children(init).last();
        }
        let pattern_end = syntax.nodes[pattern].end as usize;
        let eq = code_slice(file, element)
            .iter()
            .copied()
            .find(|&tok| file.code_token(tok).start() >= pattern_end && file.code_text(tok) == "=")?;
        let eq_end = file.code_token(eq).end();
        return syntax.children(element).into_iter().find(|&c| syntax.nodes[c].start as usize >= eq_end);
    }
    None
}
