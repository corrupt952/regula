use super::nodes::{accessed_member, bare, code_slice, node_range, node_text};
use super::strings;
use super::types::{Types, ungroup};
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};
use std::collections::HashSet;

const SHADOW_PROPERTIES: &[&str] = &["shadowOpacity", "shadowRadius", "shadowOffset", "shadowColor"];
const LAYER_TYPES: &[&str] = &[
    "CALayer",
    "CAShapeLayer",
    "CAGradientLayer",
    "CATextLayer",
    "CATiledLayer",
    "CAEmitterLayer",
    "CAReplicatorLayer",
];

pub(super) struct CalayerShadowWithoutPath;

impl Norm for CalayerShadowWithoutPath {
    norm_meta! {
        id: "calayer-shadow-without-path",
        group: Safety,
        description: "Set `shadowPath` when configuring a `CALayer` shadow (`shadowOpacity`, `shadowRadius`, `shadowOffset`, or `shadowColor`); without `shadowPath`, Core Animation computes the shadow silhouette from the composited alpha channel",
        references: &["https://developer.apple.com/documentation/quartzcore/calayer/shadowpath"],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("shadowOpacity")
            && !file.text.contains("shadowRadius")
            && !file.text.contains("shadowOffset")
            && !file.text.contains("shadowColor")
        {
            return Ok(());
        }
        let syntax = &file.syntax;
        let types = Types::of(file);
        let mut scopes_with_path: HashSet<ScopeKey> = HashSet::new();
        let mut candidates: Vec<(usize, ScopeKey, String)> = Vec::new();

        for seq in syntax.of_kind(NodeKind::SequenceExpr) {
            let parts = syntax.children(seq);
            let Some([lhs, op, rhs]) = parts.exact::<3>() else { continue };
            if syntax.kind(op) != NodeKind::AssignmentExpr || node_text(file, op).trim() != "=" {
                continue;
            }
            let lhs = ungroup(file, lhs);
            if syntax.kind(lhs) != NodeKind::MemberAccessExpr {
                continue;
            }
            let Some(member) = accessed_member(file, lhs) else { continue };
            let Some(receiver) = syntax.children(lhs).first() else { continue };
            if !is_layer_receiver(file, &types, receiver) {
                continue;
            }
            if member == "shadowPath" {
                if !is_nil_expr(file, rhs) {
                    scopes_with_path.insert(scope_key(file, seq));
                }
                continue;
            }
            if !SHADOW_PROPERTIES.contains(&member) {
                continue;
            }
            if is_disabling_assignment(file, member, rhs) {
                continue;
            }
            candidates.push((lhs, scope_key(file, seq), node_text(file, receiver).trim().to_string()));
        }

        let mut reported: HashSet<(ScopeKey, String)> = HashSet::new();
        for (lhs, key, receiver_name) in candidates {
            if scopes_with_path.contains(&key) {
                continue;
            }
            if !reported.insert((key, receiver_name)) {
                continue;
            }
            let (start, end) = node_range(file, lhs);
            reporter.report(
                start,
                end,
                "Set `shadowPath` when configuring a `CALayer` shadow so Core Animation does not have to compute the shadow silhouette from the composited alpha channel.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import QuartzCore\nfinal class Card {\n  let layer = CALayer()\n  func setup() {\n    layer.shadowOpacity = 0.5\n    layer.shadowRadius = 8\n  }\n  func layout() {\n    layer.shadowPath = CGPath(rect: .zero, transform: nil)\n  }\n}",
                "import QuartzCore\nfinal class Card {\n  let layer = CALayer()\n  func clear() {\n    layer.shadowOpacity = 0\n    layer.shadowRadius = 0.0\n    layer.shadowColor = nil\n  }\n}",
                "func view() {\n  let _ = Text(\"hi\").shadow(color: .black, radius: 4, x: 0, y: 2)\n}",
            ]),
            invalid: strings(&[
                "import QuartzCore\nfinal class Card {\n  let layer = CALayer()\n  func setup() {\n    layer.shadowOpacity = 0.5\n  }\n}",
                "import QuartzCore\nfunc configure(_ layer: CALayer) {\n  layer.shadowRadius = 4\n}",
                "import QuartzCore\nfinal class Card {\n  let layer = CALayer()\n  func setup() {\n    layer.shadowOpacity = 0.4\n    layer.shadowPath = nil\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ScopeKey {
    Type(String),
    Decl(usize),
    File,
}

fn scope_key(file: &SourceFile, node: usize) -> ScopeKey {
    let syntax = &file.syntax;
    let mut nearest_callable = None;
    for ancestor in syntax.ancestors(node) {
        match syntax.kind(ancestor) {
            NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Deinit | PortKind::Subscript) => {
                nearest_callable.get_or_insert(ancestor);
            }
            NodeKind::Decl(
                PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor | PortKind::Extension,
            ) => {
                if let Some(name) = decl_type_name(file, ancestor) {
                    return ScopeKey::Type(name);
                }
                return ScopeKey::Decl(ancestor);
            }
            _ => {}
        }
    }
    nearest_callable.map_or(ScopeKey::File, ScopeKey::Decl)
}

fn decl_type_name(file: &SourceFile, decl: usize) -> Option<String> {
    let tokens = code_slice(file, decl);
    let mut iter = tokens.iter().copied();
    while let Some(tok) = iter.next() {
        let text = file.code_text(tok);
        if matches!(text, "class" | "struct" | "enum" | "actor" | "extension") {
            let name_tok = iter.next()?;
            return Some(bare(file.code_text(name_tok)).to_string());
        }
    }
    None
}

fn is_layer_receiver(file: &SourceFile, types: &Types<'_>, node: usize) -> bool {
    let syntax = &file.syntax;
    let mut expr = ungroup(file, node);
    while matches!(syntax.kind(expr), NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr) {
        let Some(inner) = syntax.children(expr).first() else { return false };
        expr = ungroup(file, inner);
    }
    let at = node_range(file, expr).0;
    match syntax.kind(expr) {
        NodeKind::MemberAccessExpr => {
            if accessed_member(file, expr) == Some("layer") {
                return true;
            }
            types.nominal(expr).is_some_and(is_calayer_type_name)
        }
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, expr).trim());
            if name == "layer" {
                return true;
            }
            if let Some(param) = file.bindings().parameter_of(name, at)
                && parameter_is_calayer(file, param)
            {
                return true;
            }
            types.nominal(expr).is_some_and(is_calayer_type_name)
        }
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(expr).first() else { return false };
            let tokens = code_slice(file, callee);
            let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
            let trimmed = match texts.as_slice() {
                [head @ .., ".", "init"] => head,
                all => all,
            };
            match trimmed {
                [name] => is_calayer_type_name(bare(name)) && !file.bindings().hides(bare(name), at),
                ["QuartzCore", ".", name] => is_calayer_type_name(bare(name)),
                _ => false,
            }
        }
        _ => false,
    }
}

fn is_calayer_type_name(name: &str) -> bool {
    LAYER_TYPES.contains(&name)
}

#[expect(clippy::disallowed_methods, reason = "Swift spells optional types with trailing `?`/`!` and `QuartzCore.`")]
fn parameter_is_calayer(file: &SourceFile, parameter: usize) -> bool {
    let (start, end) = node_range(file, parameter);
    let first = file.code.partition_point(|&token| file.code_token(token).start() < start);
    let mut tokens = file.code[first..].iter().copied().take_while(|&token| file.code_token(token).end() <= end);
    if tokens.by_ref().find(|&token| file.code_text(token) == ":").is_none() {
        return false;
    }
    let rest: Vec<&str> = tokens.map(|t| file.code_text(t)).take_while(|&t| t != "=").collect();
    let joined = rest.join("");
    let trimmed = joined.trim_end_matches(['?', '!']);
    let base = trimmed.strip_prefix("QuartzCore.").unwrap_or(trimmed);
    is_calayer_type_name(bare(base))
}

fn is_disabling_assignment(file: &SourceFile, member: &str, rhs: usize) -> bool {
    match member {
        "shadowOpacity" | "shadowRadius" => is_zero_literal(file, rhs),
        "shadowColor" => is_nil_expr(file, rhs),
        _ => false,
    }
}

fn is_nil_expr(file: &SourceFile, expr: usize) -> bool {
    let expr = ungroup(file, expr);
    node_text(file, expr).trim() == "nil"
}

fn is_zero_literal(file: &SourceFile, expr: usize) -> bool {
    let expr = ungroup(file, expr);
    let text = node_text(file, expr).trim();
    let cleaned: String = text.chars().filter(|&c| c != '_').collect();
    cleaned.parse::<f64>().is_ok_and(|value| value == 0.0)
}
