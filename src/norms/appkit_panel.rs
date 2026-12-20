use super::nodes::{accessed_member, bare, code_slice, generic_shadows, has_modifier_child, node_range, node_text};
use super::strings;
use super::types::ungroup;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};
use std::collections::{HashMap, HashSet};

pub(super) struct NonactivatingPanelHidesOnDeactivate;

impl Norm for NonactivatingPanelHidesOnDeactivate {
    norm_meta! {
        id: "nonactivating-panel-hides-on-deactivate",
        group: Safety,
        description: "Set `hidesOnDeactivate = false` when adding `.nonactivatingPanel` to an `NSPanel`'s `styleMask` after initialization, and avoid setting `hidesOnDeactivate = true` on a `.nonactivatingPanel` panel; AppKit initializes `hidesOnDeactivate` to `false` when `.nonactivatingPanel` is passed to `init(contentRect:styleMask:backing:defer:)`, but leaves it `true` when `styleMask` is mutated afterward",
        references: &[
            "https://developer.apple.com/documentation/appkit/nspanel/hidesondeactivate",
            "https://developer.apple.com/documentation/appkit/nswindow/stylemask/nonactivatingpanel",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("nonactivatingPanel") {
            return Ok(());
        }
        check_panel_subclasses(file, reporter);
        check_panel_instances(file, reporter);
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import AppKit\nfinal class FloatingPanel: NSPanel {\n  init() {\n    super.init(contentRect: .zero, styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)\n  }\n}",
                "import AppKit\nfinal class FloatingPanel: NSPanel {\n  func configure() {\n    styleMask.insert(.nonactivatingPanel)\n    hidesOnDeactivate = false\n  }\n}",
                "import AppKit\nfunc makePanel() -> NSPanel {\n  NSPanel(contentRect: .zero, styleMask: [.nonactivatingPanel, .titled], backing: .buffered, defer: false)\n}",
                "class NSPanel {\n  init(contentRect: Int, styleMask: [Int], backing: Int, defer: Bool) {}\n  var hidesOnDeactivate = true\n}\nfinal class CustomPanel: NSPanel {\n  init() {\n    super.init(contentRect: 0, styleMask: [.nonactivatingPanel], backing: 0, defer: false)\n    hidesOnDeactivate = true\n  }\n}",
            ]),
            invalid: strings(&[
                "import AppKit\nfinal class FloatingPanel: NSPanel {\n  init() {\n    super.init(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)\n    hidesOnDeactivate = true\n  }\n}",
                "import AppKit\nfinal class FloatingPanel: NSPanel {\n  func configure() {\n    styleMask.insert(.nonactivatingPanel)\n  }\n}",
                "import AppKit\nfunc makePanel() -> NSPanel {\n  let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)\n  panel.styleMask.insert(.nonactivatingPanel)\n  return panel\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn check_panel_subclasses(file: &SourceFile, reporter: &mut Reporter) {
    let syntax = &file.syntax;
    let mut subclasses = Vec::new();
    for decl in syntax.of_kind(NodeKind::Decl(PortKind::Class)) {
        let Some(root) = panel_superclass_root(file, decl) else { continue };
        if overrides_hides_on_deactivate(file, decl) {
            continue;
        }
        subclasses.push((decl, root));
    }
    if subclasses.is_empty() {
        return;
    }

    let mut extensions_by_target: HashMap<Vec<&str>, Vec<usize>> = HashMap::new();
    for ext in syntax.of_kind(NodeKind::Decl(PortKind::Extension)) {
        if let Some(parts) = extension_target_parts(file, ext) {
            extensions_by_target.entry(parts).or_default().push(ext);
        }
    }

    for (decl, root) in subclasses {
        let matching_exts: &[usize] = declared_class_parts(file, decl)
            .and_then(|target_parts| extensions_by_target.get(&target_parts))
            .map_or(&[], Vec::as_slice);

        let (mut init_nonactivating, mut post_init_nonactivating) = nonactivating_in_subclass(file, decl);
        for &ext in matching_exts {
            let (ext_init, ext_post) = nonactivating_in_subclass(file, ext);
            init_nonactivating |= ext_init;
            post_init_nonactivating = post_init_nonactivating.or(ext_post);
        }
        if !init_nonactivating && post_init_nonactivating.is_none() {
            continue;
        }

        let (mut configured, mut true_assignment) = hides_on_deactivate_state(file, decl);
        for &ext in matching_exts {
            let (ext_configured, ext_true) = hides_on_deactivate_state(file, ext);
            configured |= ext_configured;
            true_assignment = true_assignment.or(ext_true);
        }

        if let Some(true_node) = true_assignment
            && !configured
        {
            let (start, end) = node_range(file, true_node);
            reporter.report(
                start,
                end,
                "`hidesOnDeactivate = true` conflicts with `.nonactivatingPanel`; set `hidesOnDeactivate = false` so the panel stays visible when the app is inactive.",
            );
            reporter.unless(Query::Global(root.to_string()));
        } else if let Some(site) = post_init_nonactivating
            && !configured
        {
            let (start, end) = node_range(file, site);
            reporter.report(
                start,
                end,
                "Adding `.nonactivatingPanel` to `styleMask` after initialization leaves `NSPanel.hidesOnDeactivate` as `true`; set `hidesOnDeactivate = false` so the panel does not hide whenever the app is inactive.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }
    }
}

struct PanelInstance {
    root: &'static str,
    init_nonactivating: bool,
    post_init_nonactivating: Option<usize>,
    configured: bool,
    true_assignment: Option<usize>,
}

fn check_panel_instances(file: &SourceFile, reporter: &mut Reporter) {
    let syntax = &file.syntax;
    let mut instances: Vec<PanelInstance> = Vec::new();
    let mut by_scope_and_name: HashMap<(usize, &str), Option<usize>> = HashMap::new();
    let mut panel_names: HashSet<&str> = HashSet::new();

    for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
        let Some(root) = panel_constructor_root(file, call) else { continue };
        let init_nonactivating =
            labeled_arg_value(file, call, "styleMask").is_some_and(|arg| contains_nonactivating(file, arg));
        let Some(scope) = instance_scope(file, call) else {
            continue;
        };
        let target_name = assigned_target_name(file, call);
        let idx = instances.len();
        instances.push(PanelInstance {
            root,
            init_nonactivating,
            post_init_nonactivating: None,
            configured: false,
            true_assignment: None,
        });
        if let Some(name) = target_name {
            panel_names.insert(name);
            by_scope_and_name.insert((scope, name), Some(idx));
        }
    }

    if instances.is_empty() {
        return;
    }

    // Track non-panel bindings of the same name so nested shadowing does not satisfy an outer panel.
    if !panel_names.is_empty() {
        for binding in syntax.of_kind(NodeKind::PatternBinding) {
            let Some(pattern) = syntax.children(binding).first() else { continue };
            if syntax.kind(pattern) != NodeKind::IdentifierPattern {
                continue;
            }
            let name = bare(node_text(file, pattern).trim());
            if !panel_names.contains(name) {
                continue;
            }
            if let Some(block) = binding_block(file, binding) {
                by_scope_and_name.entry((block, name)).or_insert(None);
            }
        }
    }

    // Single pass for `panel.styleMask = ...` and `panel.hidesOnDeactivate = ...`.
    for seq in syntax.of_kind(NodeKind::SequenceExpr) {
        let parts = syntax.children(seq);
        let Some([lhs, op, rhs]) = parts.exact::<3>() else { continue };
        if syntax.kind(op) != NodeKind::AssignmentExpr || node_text(file, op).trim() != "=" {
            continue;
        }
        let lhs = ungroup(file, lhs);
        match accessed_member(file, lhs) {
            Some("styleMask") => {
                if !contains_nonactivating(file, rhs) {
                    continue;
                }
                let Some(receiver) = syntax.children(lhs).first() else { continue };
                let Some((name, is_self_prefixed)) = receiver_var_name(file, receiver) else { continue };
                if let Some(idx) = lookup_instance(file, seq, name, is_self_prefixed, &by_scope_and_name) {
                    instances[idx].post_init_nonactivating.get_or_insert(seq);
                }
            }
            Some("hidesOnDeactivate") => {
                let Some(receiver) = syntax.children(lhs).first() else { continue };
                let Some((name, is_self_prefixed)) = receiver_var_name(file, receiver) else { continue };
                if let Some(idx) = lookup_instance(file, seq, name, is_self_prefixed, &by_scope_and_name) {
                    match bool_literal(file, rhs) {
                        Some(true) => {
                            instances[idx].true_assignment.get_or_insert(seq);
                        }
                        Some(false) | None => instances[idx].configured = true,
                    }
                }
            }
            _ => {}
        }
    }

    // Check `panel.styleMask.insert(.nonactivatingPanel)` and `formUnion` on tracked instances.
    for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
        let Some(callee) = syntax.children(call).first() else { continue };
        let callee = ungroup(file, callee);
        if !matches!(accessed_member(file, callee), Some("insert" | "formUnion")) {
            continue;
        }
        let Some(list) = syntax.children(call).get(1).filter(|&l| syntax.kind(l) == NodeKind::ArgumentList) else {
            continue;
        };
        if !contains_nonactivating(file, list) {
            continue;
        }
        let Some(style_mask_expr) = syntax.children(callee).first() else { continue };
        let style_mask_expr = ungroup(file, style_mask_expr);
        if accessed_member(file, style_mask_expr) != Some("styleMask") {
            continue;
        }
        let Some(receiver) = syntax.children(style_mask_expr).first() else { continue };
        let Some((name, is_self_prefixed)) = receiver_var_name(file, receiver) else { continue };
        if let Some(idx) = lookup_instance(file, call, name, is_self_prefixed, &by_scope_and_name) {
            instances[idx].post_init_nonactivating.get_or_insert(call);
        }
    }

    let mut reported_nodes: HashSet<usize> = HashSet::new();
    for instance in instances {
        if !instance.init_nonactivating && instance.post_init_nonactivating.is_none() {
            continue;
        }
        if let Some(true_node) = instance.true_assignment
            && !instance.configured
        {
            if reported_nodes.insert(true_node) {
                let (start, end) = node_range(file, true_node);
                reporter.report(
                    start,
                    end,
                    "`hidesOnDeactivate = true` conflicts with `.nonactivatingPanel`; set `hidesOnDeactivate = false` so the panel stays visible when the app is inactive.",
                );
                reporter.unless(Query::Global(instance.root.to_string()));
            }
        } else if let Some(site) = instance.post_init_nonactivating
            && !instance.configured
            && reported_nodes.insert(site)
        {
            let (start, end) = node_range(file, site);
            reporter.report(
                start,
                end,
                "Adding `.nonactivatingPanel` to `styleMask` after initialization leaves `NSPanel.hidesOnDeactivate` as `true`; set `hidesOnDeactivate = false` so the panel does not hide whenever the app is inactive.",
            );
            reporter.unless(Query::Global(instance.root.to_string()));
        }
    }
}

fn binding_block(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax.ancestors(node).find(|&ancestor| {
        matches!(
            syntax.kind(ancestor),
            NodeKind::CodeBlock
                | NodeKind::SwitchCase
                | NodeKind::ClosureExpr
                | NodeKind::AccessorBlock
                | NodeKind::Decl(
                    PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor | PortKind::Extension
                )
        )
    })
}

fn lookup_instance<'a>(
    file: &SourceFile,
    node: usize,
    name: &'a str,
    is_self_prefixed: bool,
    by_scope_and_name: &HashMap<(usize, &'a str), Option<usize>>,
) -> Option<usize> {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        if let Some(&entry) = by_scope_and_name.get(&(ancestor, name)) {
            match entry {
                Some(idx) => return Some(idx),
                None if !is_self_prefixed => return None,
                None => {}
            }
        }
        if matches!(
            syntax.kind(ancestor),
            NodeKind::Decl(PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor | PortKind::Extension)
        ) {
            return None;
        }
    }
    None
}

fn panel_superclass_root(file: &SourceFile, class_decl: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let clause = syntax.children(class_decl).into_iter().find(|&c| syntax.kind(c) == NodeKind::InheritanceClause)?;
    let at = node_range(file, clause).0;
    let mut iter = code_slice(file, clause)
        .iter()
        .map(|&tok| bare(file.code_text(tok)))
        .skip_while(|&tok| tok == ":")
        .take_while(|&tok| tok != ",");
    let root = match (iter.next(), iter.next(), iter.next(), iter.next()) {
        (Some("NSPanel"), None, _, _) => "NSPanel",
        (Some("AppKit"), Some("."), Some("NSPanel"), None) => "AppKit",
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, class_decl, root) {
        return None;
    }
    Some(root)
}

fn panel_constructor_root(file: &SourceFile, call: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let at = node_range(file, callee).0;
    let tokens = code_slice(file, callee);
    let trimmed = match tokens {
        [head @ .., dot, init] if file.code_text(*dot) == "." && bare(file.code_text(*init)) == "init" => head,
        all => all,
    };
    let root = match trimmed {
        [name] if bare(file.code_text(*name)) == "NSPanel" => "NSPanel",
        [module, dot, name]
            if bare(file.code_text(*module)) == "AppKit"
                && file.code_text(*dot) == "."
                && bare(file.code_text(*name)) == "NSPanel" =>
        {
            "AppKit"
        }
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some(root)
}

fn overrides_hides_on_deactivate(file: &SourceFile, class_decl: usize) -> bool {
    let syntax = &file.syntax;
    for decl in syntax.of_kind_within(NodeKind::Decl(PortKind::Var), class_decl) {
        if crosses_nested_type(file, decl, class_decl) {
            continue;
        }
        if !has_modifier_child(file, decl, "override") {
            continue;
        }
        for binding in syntax.children(decl).into_iter().filter(|&c| syntax.kind(c) == NodeKind::PatternBinding) {
            if let Some(pattern) = syntax.children(binding).first()
                && bare(node_text(file, pattern).trim()) == "hidesOnDeactivate"
            {
                return true;
            }
        }
    }
    false
}

fn nonactivating_in_subclass(file: &SourceFile, class_decl: usize) -> (bool, Option<usize>) {
    let syntax = &file.syntax;
    let mut init_nonactivating = false;
    let mut post_init = None;
    // 1. super.init(... styleMask: ...)
    for call in syntax.of_kind_within(NodeKind::FunctionCallExpr, class_decl) {
        if crosses_nested_type(file, call, class_decl) {
            continue;
        }
        let Some(callee) = syntax.children(call).first() else { continue };
        let is_super_init = matches!(
            code_slice(file, callee),
            [sup, dot, init]
                if bare(file.code_text(*sup)) == "super"
                    && file.code_text(*dot) == "."
                    && bare(file.code_text(*init)) == "init"
        );
        if is_super_init
            && let Some(arg) = labeled_arg_value(file, call, "styleMask")
            && contains_nonactivating(file, arg)
        {
            init_nonactivating = true;
            break;
        }
    }
    // 2. self.styleMask = ... or styleMask = ...
    for seq in syntax.of_kind_within(NodeKind::SequenceExpr, class_decl) {
        if crosses_nested_type(file, seq, class_decl) {
            continue;
        }
        let Some([lhs, op, rhs]) = syntax.children(seq).exact::<3>() else { continue };
        if syntax.kind(op) != NodeKind::AssignmentExpr || node_text(file, op).trim() != "=" {
            continue;
        }
        if is_self_member(file, lhs, "styleMask") && contains_nonactivating(file, rhs) {
            post_init = Some(seq);
            break;
        }
    }
    // 3. self.styleMask.insert/formUnion(.nonactivatingPanel) or styleMask.insert/formUnion(.nonactivatingPanel)
    if post_init.is_none() {
        for call in syntax.of_kind_within(NodeKind::FunctionCallExpr, class_decl) {
            if crosses_nested_type(file, call, class_decl) {
                continue;
            }
            let Some(callee) = syntax.children(call).first() else { continue };
            let callee = ungroup(file, callee);
            if !matches!(accessed_member(file, callee), Some("insert" | "formUnion")) {
                continue;
            }
            let Some(list) = syntax.children(call).get(1).filter(|&l| syntax.kind(l) == NodeKind::ArgumentList) else {
                continue;
            };
            if !contains_nonactivating(file, list) {
                continue;
            }
            if let Some(receiver) = syntax.children(callee).first()
                && is_self_member(file, receiver, "styleMask")
            {
                post_init = Some(call);
                break;
            }
        }
    }
    (init_nonactivating, post_init)
}

fn hides_on_deactivate_state(file: &SourceFile, scope: usize) -> (bool, Option<usize>) {
    let syntax = &file.syntax;
    let mut configured = false;
    let mut true_assignment = None;
    for seq in syntax.of_kind_within(NodeKind::SequenceExpr, scope) {
        if crosses_nested_type(file, seq, scope) {
            continue;
        }
        let Some([lhs, op, rhs]) = syntax.children(seq).exact::<3>() else { continue };
        if syntax.kind(op) != NodeKind::AssignmentExpr || node_text(file, op).trim() != "=" {
            continue;
        }
        if !is_self_member(file, lhs, "hidesOnDeactivate") {
            continue;
        }
        match bool_literal(file, rhs) {
            Some(true) => {
                true_assignment.get_or_insert(seq);
            }
            Some(false) | None => configured = true,
        }
    }
    (configured, true_assignment)
}

fn declared_class_parts(file: &SourceFile, class_decl: usize) -> Option<Vec<&str>> {
    let syntax = &file.syntax;
    let mut parts = Vec::new();
    let mut current = Some(class_decl);
    while let Some(node) = current {
        match syntax.kind(node) {
            NodeKind::Decl(PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor) => {
                let tokens = code_slice(file, node);
                let kw = syntax.kind(node).name();
                let pos = tokens.iter().position(|&t| file.code_text(t) == kw)?;
                let name = bare(file.code_text(*tokens.get(pos + 1)?));
                parts.push(name);
            }
            NodeKind::Decl(PortKind::Extension) => {
                let ext_parts = extension_target_parts(file, node)?;
                parts.extend(ext_parts.into_iter().rev());
                break;
            }
            _ => {}
        }
        current = syntax.parent(node);
    }
    parts.reverse();
    (!parts.is_empty()).then_some(parts)
}

fn extension_target_parts(file: &SourceFile, ext_node: usize) -> Option<Vec<&str>> {
    let tokens = code_slice(file, ext_node);
    let kw = tokens.iter().position(|&t| file.code_text(t) == "extension")?;
    let mut parts = Vec::new();
    for &tok in &tokens[kw + 1..] {
        let text = file.code_text(tok);
        if matches!(text, ":" | "{" | "where" | "<") {
            break;
        }
        if text != "." {
            parts.push(bare(text));
        }
    }
    (!parts.is_empty()).then_some(parts)
}

fn is_self_member(file: &SourceFile, expr: usize, member: &str) -> bool {
    let expr = ungroup(file, expr);
    match file.syntax.kind(expr) {
        NodeKind::DeclReferenceExpr => bare(node_text(file, expr).trim()) == member,
        NodeKind::MemberAccessExpr => {
            accessed_member(file, expr) == Some(member)
                && file
                    .syntax
                    .children(expr)
                    .first()
                    .is_some_and(|receiver| bare(node_text(file, ungroup(file, receiver)).trim()) == "self")
        }
        _ => false,
    }
}

fn receiver_var_name(file: &SourceFile, receiver: usize) -> Option<(&str, bool)> {
    let mut node = ungroup(file, receiver);
    while matches!(file.syntax.kind(node), NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr) {
        node = ungroup(file, file.syntax.children(node).first()?);
    }
    match file.syntax.kind(node) {
        NodeKind::DeclReferenceExpr => Some((bare(node_text(file, node).trim()), false)),
        NodeKind::MemberAccessExpr => {
            let base = file.syntax.children(node).first()?;
            if bare(node_text(file, ungroup(file, base)).trim()) == "self" {
                accessed_member(file, node).map(|name| (name, true))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn assigned_target_name(file: &SourceFile, call: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let mut expr = call;
    while let Some(parent) = syntax.parent(expr) {
        if syntax.kind(parent) == NodeKind::TupleExpr && syntax.children(parent).len() == 1 {
            expr = parent;
        } else {
            break;
        }
    }
    let parent = syntax.parent(expr)?;
    match syntax.kind(parent) {
        NodeKind::InitializerClause => {
            let binding = syntax.parent(parent).filter(|&p| syntax.kind(p) == NodeKind::PatternBinding)?;
            let pattern = syntax.children(binding).first()?;
            let name = bare(node_text(file, pattern).trim());
            (name != "_" && !name.is_empty()).then_some(name)
        }
        NodeKind::SequenceExpr => {
            let [lhs, op, rhs] = syntax.children(parent).exact::<3>()?;
            if rhs != expr || syntax.kind(op) != NodeKind::AssignmentExpr {
                return None;
            }
            receiver_var_name(file, lhs).map(|(name, _)| name).filter(|&name| name != "_")
        }
        _ => None,
    }
}

fn is_pattern_binding_init(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let mut expr = call;
    while let Some(parent) = syntax.parent(expr) {
        if syntax.kind(parent) == NodeKind::TupleExpr && syntax.children(parent).len() == 1 {
            expr = parent;
        } else {
            return syntax.kind(parent) == NodeKind::InitializerClause;
        }
    }
    false
}

fn instance_scope(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let local_binding = is_pattern_binding_init(file, call);
    let mut below = call;
    for ancestor in syntax.ancestors(call) {
        match syntax.kind(ancestor) {
            NodeKind::CodeBlock | NodeKind::SwitchCase if local_binding => return Some(ancestor),
            NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Deinit | PortKind::Subscript) => {
                if syntax.kind(below) == NodeKind::CodeBlock {
                    return Some(below);
                }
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
            ) => return Some(ancestor),
            _ => {}
        }
        below = ancestor;
    }
    None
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

fn contains_nonactivating(file: &SourceFile, expr: usize) -> bool {
    if accessed_member(file, expr) == Some("nonactivatingPanel") {
        return true;
    }
    file.syntax
        .of_kind_within(NodeKind::MemberAccessExpr, expr)
        .any(|node| accessed_member(file, node) == Some("nonactivatingPanel"))
}

fn bool_literal(file: &SourceFile, expr: usize) -> Option<bool> {
    let expr = ungroup(file, expr);
    if file.syntax.kind(expr) != NodeKind::BooleanLiteralExpr {
        return None;
    }
    match node_text(file, expr).trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn crosses_nested_type(file: &SourceFile, node: usize, scope: usize) -> bool {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        if ancestor == scope {
            return false;
        }
        if matches!(
            syntax.kind(ancestor),
            NodeKind::Decl(PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor | PortKind::Extension)
        ) {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn found(sources: &[&str]) -> Vec<usize> {
        crate::module::settled(NonactivatingPanelHidesOnDeactivate, sources)
            .into_iter()
            .map(|items| items.len())
            .collect()
    }

    #[test]
    fn nonactivatingPanel_SubclassPostInitOrExplicitTrue_Reports() {
        let explicit_true = r#"
import AppKit
final class FloatingPanel: NSPanel {
    init() {
        super.init(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)
        hidesOnDeactivate = true
    }
}
"#;
        let self_true = r#"
import AppKit
final class FloatingPanel: AppKit.NSPanel {
    init() {
        super.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        self.hidesOnDeactivate = true
    }
}
"#;
        let insert_omitted = r#"
import AppKit
final class FloatingPanel: NSPanel {
    func configure() {
        styleMask.insert(.nonactivatingPanel)
    }
}
"#;
        let assign_style_mask = r#"
import AppKit
final class FloatingPanel: NSPanel {
    func configure() {
        self.styleMask = [.nonactivatingPanel, .titled]
    }
}
"#;
        for source in [explicit_true, self_true, insert_omitted, assign_style_mask] {
            assert_eq!(found(&[source]), vec![1], "{source}");
        }
    }

    #[test]
    fn nonactivatingPanel_SubclassInitNonactivatingFalseOrOverride_Allows() {
        let init_only = r#"
import AppKit
final class FloatingPanel: NSPanel {
    init() {
        super.init(contentRect: .zero, styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)
    }
}
"#;
        let set_false = r#"
import AppKit
final class FloatingPanel: NSPanel {
    func configure() {
        styleMask.insert(.nonactivatingPanel)
        hidesOnDeactivate = false
    }
}
"#;
        let set_self_false_in_helper = r#"
import AppKit
final class FloatingPanel: NSPanel {
    init() {
        super.init(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        styleMask.insert(.nonactivatingPanel)
        configure()
    }
    func configure() {
        self.hidesOnDeactivate = false
    }
}
"#;
        let overridden = r#"
import AppKit
final class FloatingPanel: NSPanel {
    override var hidesOnDeactivate: Bool {
        get { false }
        set {}
    }
    func configure() {
        styleMask.insert(.nonactivatingPanel)
    }
}
"#;
        for source in [init_only, set_false, set_self_false_in_helper, overridden] {
            assert_eq!(found(&[source]), vec![0], "{source}");
        }
    }

    #[test]
    fn nonactivatingPanel_LocalInstance_ReportsPostInitOrExplicitTrueOnly() {
        let init_only = r#"
import AppKit
func makePanel() -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.nonactivatingPanel, .titled], backing: .buffered, defer: false)
    return panel
}
"#;
        let bare_init = r#"
import AppKit
func makePanel() -> NSPanel {
    NSPanel(contentRect: .zero, styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)
}
"#;
        let explicit_true = r#"
import AppKit
func makePanel() -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.nonactivatingPanel, .titled], backing: .buffered, defer: false)
    panel.hidesOnDeactivate = true
    return panel
}
"#;
        let insert_missing = r#"
import AppKit
func makePanel() -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
    panel.styleMask.insert(.nonactivatingPanel)
    return panel
}
"#;
        let assign_missing = r#"
import AppKit
func makePanel() -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
    panel.styleMask = [.nonactivatingPanel]
    return panel
}
"#;
        let valid_false = r#"
import AppKit
func makePanel() -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
    panel.styleMask.insert(.nonactivatingPanel)
    panel.hidesOnDeactivate = false
    return panel
}
"#;
        let valid_property = r#"
import AppKit
final class Controller {
    let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
    init() {
        panel.styleMask.insert(.nonactivatingPanel)
        panel.hidesOnDeactivate = false
    }
}
"#;
        assert_eq!(found(&[init_only]), vec![0]);
        assert_eq!(found(&[bare_init]), vec![0]);
        assert_eq!(found(&[explicit_true]), vec![1]);
        assert_eq!(found(&[insert_missing]), vec![1]);
        assert_eq!(found(&[assign_missing]), vec![1]);
        assert_eq!(found(&[valid_false]), vec![0]);
        assert_eq!(found(&[valid_property]), vec![0]);
    }

    #[test]
    fn nonactivatingPanel_ShadowedOrUnrelatedType_Allows() {
        let shadowed_same_file = r#"
class NSPanel {
    init(contentRect: Int, styleMask: [Int], backing: Int, defer: Bool) {}
    var hidesOnDeactivate = true
}
final class CustomPanel: NSPanel {
    init() {
        super.init(contentRect: 0, styleMask: [.nonactivatingPanel], backing: 0, defer: false)
    }
}
"#;
        let shadowed_other_file_def =
            "class NSPanel { init(contentRect: Int, styleMask: [Int], backing: Int, defer: Bool) {} }";
        let shadowed_other_file_use = r#"
final class CustomPanel: NSPanel {
    init() {
        super.init(contentRect: 0, styleMask: [.nonactivatingPanel], backing: 0, defer: false)
    }
}
"#;
        let unrelated = r#"
struct CustomConfig {
    var styleMask: Set<Mask> = []
    enum Mask { case nonactivatingPanel }
    mutating func configure() {
        styleMask.insert(.nonactivatingPanel)
    }
}
"#;
        assert_eq!(found(&[shadowed_same_file]), vec![0]);
        assert_eq!(found(&[shadowed_other_file_def, shadowed_other_file_use]), vec![0, 0]);
        assert_eq!(found(&[unrelated]), vec![0]);
    }

    #[test]
    fn nonactivatingPanel_DynamicAssignment_Allows() {
        let local_dynamic = r#"
import AppKit
func makePanel(shouldHide: Bool) -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.nonactivatingPanel, .titled], backing: .buffered, defer: false)
    panel.hidesOnDeactivate = shouldHide
    return panel
}
"#;
        let subclass_dynamic = r#"
import AppKit
final class FloatingPanel: NSPanel {
    init(shouldHide: Bool) {
        super.init(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)
        hidesOnDeactivate = shouldHide
    }
}
"#;
        assert_eq!(found(&[local_dynamic]), vec![0]);
        assert_eq!(found(&[subclass_dynamic]), vec![0]);
    }

    #[test]
    fn nonactivatingPanel_SameFileExtension_InspectsHidesOnDeactivate() {
        let ext_false = r#"
import AppKit
final class FloatingPanel: NSPanel {
    init() {
        super.init(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)
        configure()
    }
}
extension FloatingPanel {
    func configure() {
        hidesOnDeactivate = false
    }
}
"#;
        let ext_true = r#"
import AppKit
final class FloatingPanel: NSPanel {
    init() {
        super.init(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)
    }
}
extension FloatingPanel {
    func configure() {
        self.hidesOnDeactivate = true
    }
}
"#;
        assert_eq!(found(&[ext_false]), vec![0]);
        assert_eq!(found(&[ext_true]), vec![1]);
    }

    #[test]
    fn nonactivatingPanel_SiblingBranchesWithLocalPanel_IsolatesScopes() {
        let one_missing = r#"
import AppKit
func makePanel(flag: Bool) -> NSPanel {
    if flag {
        let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        panel.styleMask.insert(.nonactivatingPanel)
        panel.hidesOnDeactivate = false
        return panel
    } else {
        let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        panel.styleMask.insert(.nonactivatingPanel)
        return panel
    }
}
"#;
        let both_configured = r#"
import AppKit
func makePanel(flag: Bool) -> NSPanel {
    if flag {
        let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        panel.styleMask.insert(.nonactivatingPanel)
        panel.hidesOnDeactivate = false
        return panel
    } else {
        let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        panel.styleMask.insert(.nonactivatingPanel)
        panel.hidesOnDeactivate = false
        return panel
    }
}
"#;
        assert_eq!(found(&[one_missing]), vec![1]);
        assert_eq!(found(&[both_configured]), vec![0]);
    }

    #[test]
    fn nonactivatingPanel_ConditionalTrueAndFalseBranches_Allows() {
        let local = r#"
import AppKit
enum Mode { case transient, persistent }
func makePanel(mode: Mode) -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)
    if mode == .transient {
        panel.hidesOnDeactivate = true
    } else {
        panel.hidesOnDeactivate = false
    }
    return panel
}
"#;
        let subclass = r#"
import AppKit
enum Mode { case transient, persistent }
final class FloatingPanel: NSPanel {
    init(mode: Mode) {
        super.init(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)
        if mode == .transient {
            hidesOnDeactivate = true
        } else {
            hidesOnDeactivate = false
        }
    }
}
"#;
        assert_eq!(found(&[local]), vec![0]);
        assert_eq!(found(&[subclass]), vec![0]);
    }

    #[test]
    fn nonactivatingPanel_StyleMaskSetInSameFileExtension_ReportsMissingHidesOnDeactivate() {
        let insert_in_ext = r#"
import AppKit
final class FloatingPanel: NSPanel {}
extension FloatingPanel {
    func configure() {
        styleMask.insert(.nonactivatingPanel)
    }
}
"#;
        let assign_in_ext = r#"
import AppKit
final class FloatingPanel: NSPanel {}
extension FloatingPanel {
    func configure() {
        self.styleMask = [.nonactivatingPanel, .titled]
    }
}
"#;
        let configured_in_ext = r#"
import AppKit
final class FloatingPanel: NSPanel {}
extension FloatingPanel {
    func configure() {
        styleMask.insert(.nonactivatingPanel)
        hidesOnDeactivate = false
    }
}
"#;
        assert_eq!(found(&[insert_in_ext]), vec![1]);
        assert_eq!(found(&[assign_in_ext]), vec![1]);
        assert_eq!(found(&[configured_in_ext]), vec![0]);
    }

    #[test]
    fn nonactivatingPanel_FormUnionStyleMask_Reports() {
        let instance = r#"
import AppKit
func makePanel() -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
    panel.styleMask.formUnion(.nonactivatingPanel)
    return panel
}
"#;
        let subclass = r#"
import AppKit
final class FloatingPanel: NSPanel {
    func configure() {
        styleMask.formUnion(.nonactivatingPanel)
    }
}
"#;
        assert_eq!(found(&[instance]), vec![1]);
        assert_eq!(found(&[subclass]), vec![1]);
    }

    #[test]
    fn nonactivatingPanel_NonPanelShadowingLocalVariable_DoesNotSatisfyOuterPanel() {
        let source = r#"
import AppKit
struct Other { var hidesOnDeactivate = true }
func makePanel(flag: Bool) -> NSPanel {
    let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
    panel.styleMask.insert(.nonactivatingPanel)
    if flag {
        let panel = Other()
        panel.hidesOnDeactivate = false
    }
    return panel
}
"#;
        assert_eq!(found(&[source]), vec![1]);
    }

    #[test]
    fn nonactivatingPanel_WithManyInstancesInOneScope_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("import AppKit\nfunc makePanels() {\n");
        for i in 0..500 {
            let _ = writeln!(
                source,
                "    let p{i} = NSPanel(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)"
            );
            let _ = writeln!(source, "    p{i}.hidesOnDeactivate = false");
        }
        source.push_str("}\n");
        let start = std::time::Instant::now();
        assert_eq!(found(&[&source]), vec![0]);
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "took {:?}", start.elapsed());
    }

    #[test]
    fn nonactivatingPanel_WithManySubclassesAndExtensions_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("import AppKit\n");
        for i in 0..150 {
            let _ = writeln!(
                source,
                "final class Panel{i}: NSPanel {{\n    init() {{\n        super.init(contentRect: .zero, styleMask: [.nonactivatingPanel], backing: .buffered, defer: false)\n    }}\n}}"
            );
            let _ = writeln!(source, "extension Panel{i} {{\n    func configure() {{ hidesOnDeactivate = false }}\n}}");
            let _ = writeln!(source, "extension Panel{i} {{\n    func extra() {{}}\n}}");
        }
        let start = std::time::Instant::now();
        assert_eq!(found(&[&source]), vec![0]);
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "took {:?}", start.elapsed());
    }
}
