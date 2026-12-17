use super::control_flow::has_comment_between;
use super::nodes::{accessed_member, bare, closure_parameters, code_in, node_code, node_range, node_text};
use super::strings;
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

fn used_in(file: &SourceFile, root: usize, start: usize, end: usize, name: &str) -> bool {
    let tokens = code_in(file, start, end);
    let in_tokens = tokens.iter().enumerate().any(|(position, &token)| {
        bare(file.token_text(token)) == name
            && !(position > 0 && file.token_text(tokens[position - 1]) == "." && {
                let dot = &file.tokens[tokens[position - 1]];
                dot.end() == file.tokens[token].start()
            })
    });
    in_tokens
        || file.syntax.descendants(root).any(|index| {
            let node = &file.syntax.nodes[index];
            node.kind == NodeKind::DeclReferenceExpr
                && node.start as usize >= start
                && node.end as usize <= end
                && bare(node_text(file, index)) == name
        })
}

pub(super) struct UnusedClosureParameter;

impl Norm for UnusedClosureParameter {
    norm_meta! {
        id: "unused-closure-parameter",
        file_local: true,
        group: Lint,
        description: "Name a closure parameter the body does not use `_`",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::ClosureExpr) {
            let node = &syntax.nodes[index];
            let Some(signature) =
                syntax.children(index).into_iter().find(|&c| syntax.kind(c) == NodeKind::ClosureSignature)
            else {
                continue;
            };
            let Some(clause) =
                syntax.children(signature).into_iter().find(|&c| syntax.kind(c) == NodeKind::ClosureParameterClause)
            else {
                continue;
            };
            let body_start = node_range(file, signature).1;
            let body_end = node.end as usize;
            for token in closure_parameters(file, clause) {
                let text = file.token_text(token);
                #[expect(
                    clippy::disallowed_methods,
                    reason = "in Swift's lexical grammar a closure parameter name starts with a letter, `_`, a backtick or `$`"
                )]
                if text == "_" || !text.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '`' || c == '$') {
                    continue;
                }
                if used_in(file, index, body_start, body_end, bare(text)) {
                    continue;
                }
                let token = &file.tokens[token];
                reporter.report_with_fix(
                    token.start(),
                    token.end(),
                    format!("Replace the unused closure parameter `{}` with `_`.", bare(text)),
                    vec![Edit { start: token.start(), end: token.end(), text: "_".to_string() }],
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let a = items.map { item in item.name }",
                "let a = items.map { _ in 1 }",
                "let a = items.map { item in \"\\(item)\" }",
                "let a = pairs.map { (key: String, value) in key + value }",
                "let a = items.map { item in if let item { use(item) } }",
            ]),
            invalid: strings(&["let a = items.map { item in 1 }", "let a = pairs.map { key, value in key }"]),
            fixed: vec![
                (
                    "let a = pairs.map { key, value in key }".to_string(),
                    "let a = pairs.map { key, _ in key }".to_string(),
                ),
                (
                    "let a = items.map { (item: Item) -> Int in 1 }".to_string(),
                    "let a = items.map { (_: Item) -> Int in 1 }".to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

pub(super) struct UnusedControlFlowLabel;

impl Norm for UnusedControlFlowLabel {
    norm_meta! {
        id: "unused-control-flow-label",
        file_local: true,
        group: Lint,
        description: "Remove a statement label no `break` or `continue` names",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::LabeledStmt) {
            let node = &syntax.nodes[index];
            let tokens = code_in(file, node.start as usize, node.end as usize);
            let [label, colon, next, ..] = tokens[..] else { continue };
            if file.token_text(colon) != ":" {
                continue;
            }
            let name = file.token_text(label);
            let named = syntax.descendants(index).any(|inner| {
                matches!(syntax.kind(inner), NodeKind::BreakStmt | NodeKind::ContinueStmt) && {
                    let (start, end) = node_range(file, inner);
                    code_in(file, start, end).get(1).is_some_and(|&target| file.token_text(target) == name)
                }
            });
            if named {
                continue;
            }
            let label_token = &file.tokens[label];
            let end = file.tokens[next].start();
            let fix = if has_comment_between(file, label_token.start(), end) {
                Vec::new()
            } else {
                vec![Edit { start: label_token.start(), end, text: String::new() }]
            };
            reporter.report_with_fix(
                label_token.start(),
                file.tokens[colon].end(),
                format!("Remove the label `{name}`; no `break` or `continue` names it."),
                fix,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "outer: for a in rows {\n  for b in a {\n    if b { break outer }\n  }\n}",
                "loop: while true {\n  continue loop\n}",
            ]),
            invalid: strings(&["outer: for a in rows {\n  if a { break }\n}"]),
            fixed: vec![(
                "outer: for a in rows {\n  if a { break }\n}".to_string(),
                "for a in rows {\n  if a { break }\n}".to_string(),
            )],
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[test]
fn unused_control_flow_label_keeps_comments_before_the_statement() {
    let source = "outer: /* loop explanation */ for value in values { use(value) }";
    let found = crate::module::settled(UnusedControlFlowLabel, &[source]);

    assert_eq!(found[0].len(), 1);
    assert!(found[0][0].fix.is_empty());
}

fn is_enumerated_call(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return false;
    }
    let children = syntax.children(call);
    let Some([callee, arguments]) = children.exact() else { return false };
    syntax.kind(callee) == NodeKind::MemberAccessExpr
        && !syntax.children(callee).is_empty()
        && accessed_member(file, callee) == Some("enumerated")
        && syntax.kind(arguments) == NodeKind::ArgumentList
        && syntax.children(arguments).is_empty()
}

const INDEX_UNUSED: &str = "Remove `.enumerated()`; the index goes unused.";
const ITEM_UNUSED: &str = "The item from `.enumerated()` goes unused; iterate over the offsets alone.";

pub(super) struct UnusedEnumerated;

impl Norm for UnusedEnumerated {
    norm_meta! {
        id: "unused-enumerated",
        group: Lint,
        description: "Drop `.enumerated()` when its index or its item goes unused",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kinds(&[NodeKind::ForStmt, NodeKind::FunctionCallExpr]) {
            let pair: Option<(usize, usize)> = match syntax.nodes[index].kind {
                NodeKind::ForStmt => {
                    let children = syntax.children(index);
                    let (Some(pattern), Some(sequence)) = (children.first(), children.get(1)) else { continue };
                    if syntax.kind(pattern) != NodeKind::ExpressionPattern || !is_enumerated_call(file, sequence) {
                        continue;
                    }
                    let tokens = node_code(file, pattern);
                    let texts: Vec<&str> = tokens.iter().map(|&t| file.token_text(t)).collect();
                    match texts[..] {
                        ["(", _, ",", _, ")"] => Some((tokens[1], tokens[3])),
                        _ => None,
                    }
                }
                NodeKind::FunctionCallExpr => {
                    let children = syntax.children(index);
                    let Some([callee, closure]) = children.exact() else { continue };
                    if syntax.kind(callee) != NodeKind::MemberAccessExpr
                        || syntax.kind(closure) != NodeKind::ClosureExpr
                    {
                        continue;
                    }
                    let Some(base) = syntax.children(callee).first() else { continue };
                    if !is_enumerated_call(file, base) || accessed_member(file, callee) == Some("filter") {
                        continue;
                    }
                    let Some(signature) =
                        syntax.children(closure).into_iter().find(|&c| syntax.kind(c) == NodeKind::ClosureSignature)
                    else {
                        continue;
                    };
                    let Some(clause) = syntax
                        .children(signature)
                        .into_iter()
                        .find(|&c| syntax.kind(c) == NodeKind::ClosureParameterClause)
                    else {
                        continue;
                    };
                    let tokens = node_code(file, clause);
                    let texts: Vec<&str> = tokens.iter().map(|&t| file.token_text(t)).collect();
                    match texts[..] {
                        [_, ",", _] if texts[0] != "(" => Some((tokens[0], tokens[2])),
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some((first, second)) = pair else { continue };
            let (token, message) = if file.token_text(first) == "_" {
                (first, INDEX_UNUSED)
            } else if file.token_text(second) == "_" {
                (second, ITEM_UNUSED)
            } else {
                continue;
            };
            let token = &file.tokens[token];
            reporter.report(token.start(), token.end(), message);
            reporter.unless(Query::DeclaresMember("enumerated"));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct Grid {\n  func enumerated() -> [(Int, Int)] { [] }\n}\nfor (_, cell) in grid.enumerated() { use(cell) }",
                "for (index, item) in items.enumerated() { use(index, item) }",
                "for item in items { use(item) }",
                "let a = items.enumerated().filter { _, item in item.isOn }",
                "let a = items.enumerated().map { index, item in (index, item) }",
            ]),
            invalid: strings(&[
                "for (_, item) in items.enumerated() { use(item) }",
                "for (index, _) in items.enumerated() { use(index) }",
                "let a = items.enumerated().map { _, item in item }",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct UnusedSetterValue;

impl Norm for UnusedSetterValue {
    norm_meta! {
        id: "unused-setter-value",
        file_local: true,
        group: Lint,
        description: "Read `newValue` in a setter",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::Accessor) {
            let node = &syntax.nodes[index];
            let tokens = code_in(file, node.start as usize, node.end as usize);
            let Some(set_position) = tokens.iter().position(|&t| file.token_text(t) == "set") else { continue };
            if tokens[..set_position].iter().any(|&t| file.token_text(t) == "{") {
                continue;
            }
            let Some(body) = syntax.children(index).into_iter().find(|&c| syntax.kind(c) == NodeKind::CodeBlock) else {
                continue;
            };
            let name = match tokens
                .get(set_position + 1..set_position + 4)
                .map(|slice| slice.iter().map(|&t| file.token_text(t)).collect::<Vec<_>>())
            {
                Some(texts) if texts[0] == "(" && texts[2] == ")" => bare(texts[1]).to_string(),
                _ => "newValue".to_string(),
            };
            let (start, end) = node_range(file, body);
            if syntax.children(body).is_empty() || used_in(file, body, start, end, &name) {
                continue;
            }
            let set_token = &file.tokens[tokens[set_position]];
            reporter.report(
                set_token.start(),
                set_token.end(),
                format!("Use `{name}` in the setter; it is never read."),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "var a: Int {\n  get { b }\n  set { b = newValue }\n}",
                "var a: Int {\n  get { b }\n  set(value) { b = value }\n}",
                "override var a: Int {\n  get { 1 }\n  set {}\n}",
                "var a: Int {\n  get { 1 }\n  // swiftlint:disable:next unused_setter_value\n  set { }\n}",
                "var a: Int {\n  didSet { print(1) }\n}",
            ]),
            invalid: strings(&[
                "var a: Int {\n  get { b }\n  set { b = 1 }\n}",
                "var a: Int {\n  get { b }\n  set(value) { b = newValue }\n}",
            ]),
            ..Examples::default()
        }
    }
}
