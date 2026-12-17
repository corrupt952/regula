use super::control_flow::has_comment_between;
use super::nodes::{bare, code_slice, node_code, node_range, node_text, normalized};
use super::types::Ty;
use super::{report_name, strings};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::project::Version;
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::TokenKind;
use crate::syntax::{DeclKind, NodeKind, SourceFile};
use std::collections::HashSet;

pub(super) struct DuplicateConditions;

fn is_pattern(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::ExpressionPattern | NodeKind::ValueBindingPattern | NodeKind::IsTypePattern)
}

type CodeKey<'a> = Vec<(TokenKind, &'a str)>;

fn code_key(file: &SourceFile, node: usize) -> CodeKey<'_> {
    code_slice(file, node).iter().map(|&token| (file.code_token(token).kind, file.code_text(token))).collect()
}

impl Norm for DuplicateConditions {
    norm_meta! {
        id: "duplicate-conditions",
        file_local: true,
        group: Lint,
        description: "Test a condition once per `if`/`else if` chain or `switch`; a branch whose conditions call, await or try something is left alone, as the call may answer differently the second time, and the order of conditions counts once one of them binds a name",
        source: Community,
        severity: Error,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kinds(&[NodeKind::IfExpr, NodeKind::SwitchExpr]) {
            match syntax.nodes[index].kind {
                NodeKind::IfExpr => {
                    if syntax.parent(index).is_some_and(|parent| syntax.kind(parent) == NodeKind::IfExpr)
                        || syntax.children(index).last().is_none_or(|last| syntax.kind(last) != NodeKind::IfExpr)
                    {
                        continue;
                    }
                    let mut seen: HashSet<Vec<CodeKey>> = HashSet::new();
                    let mut current = Some(index);
                    while let Some(branch) = current {
                        let children = syntax.children(branch);
                        let conditions: Vec<usize> =
                            children.iter().filter(|&child| syntax.kind(child) == NodeKind::ConditionElement).collect();
                        let effectful = conditions.iter().any(|&condition| super::bugs::has_effect(file, condition));
                        if let (Some(&first), Some(&last), false) = (conditions.first(), conditions.last(), effectful) {
                            let binds = conditions.iter().any(|&condition| {
                                code_slice(file, condition)
                                    .first()
                                    .is_some_and(|&token| matches!(file.code_text(token), "let" | "var" | "case"))
                            });
                            let mut key: Vec<CodeKey> =
                                conditions.iter().map(|&condition| code_key(file, condition)).collect();
                            if !binds {
                                key.sort_unstable();
                                key.dedup();
                            }
                            if seen.contains(&key) {
                                let start = node_range(file, first).0;
                                let end = code_slice(file, last).last().map_or(start, |&t| file.code_token(t).end());
                                reporter.report(
                                    start,
                                    end,
                                    "Remove these conditions; an earlier branch of this `if` already tests them.",
                                );
                            } else {
                                seen.insert(key);
                            }
                        }
                        current = children.last().filter(|&last| syntax.kind(last) == NodeKind::IfExpr);
                    }
                }
                NodeKind::SwitchExpr => {
                    let mut seen: HashSet<(CodeKey, Option<CodeKey>)> = HashSet::new();
                    for case in syntax.children(index) {
                        if syntax.kind(case) != NodeKind::SwitchCase {
                            continue;
                        }
                        let Some(label) =
                            syntax.children(case).into_iter().find(|&c| syntax.kind(c) == NodeKind::SwitchCaseLabel)
                        else {
                            continue;
                        };
                        let parts = syntax.children(label);
                        let mut position = 0;
                        while position < parts.len() {
                            let pattern = parts.at(position);
                            position += 1;
                            if !is_pattern(syntax.kind(pattern)) {
                                continue;
                            }
                            let mut end = node_range(file, pattern).1;
                            let clause = parts.get(position).filter(|&next| !is_pattern(syntax.kind(next)));
                            if let Some(clause) = clause {
                                end = node_range(file, clause).1;
                                position += 1;
                            }
                            let key = (code_key(file, pattern), clause.map(|clause| code_key(file, clause)));
                            if seen.contains(&key) {
                                let start = node_range(file, pattern).0;
                                reporter.report(
                                    start,
                                    end,
                                    "Remove this pattern; an earlier `case` of this `switch` already matches it.",
                                );
                            } else {
                                seen.insert(key);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if x < 5 {\n  foo()\n} else if y == \"s\" {\n  bar()\n}",
                "if x < 5 {\n  foo()\n}\nif x < 5 {\n  bar()\n}",
                "if x < 5, y == \"s\" {\n  foo()\n} else if x < 5 {\n  bar()\n}",
                "switch x {\ncase \"a\" where y == \"s\":\n  foo()\ncase \"a\" where y == \"t\":\n  bar()\ndefault:\n  break\n}",
                "if let x = maybeAbc {\n  foo()\n} else if let x = maybePqr {\n  bar()\n}",
                "if case .p = x {\n  foo()\n} else if case .q = x {\n  bar()\n}",
                "if it.next() == 1 {\n  foo()\n} else if it.next() == 1 {\n  bar()\n}",
                "if let a = first, a > 0 {\n  foo()\n} else if a > 0, let a = first {\n  bar()\n}",
                "switch x {\n#if DEBUG\ncase \"a\":\n  foo()\n#else\ncase \"a\":\n  bar()\n#endif\ndefault:\n  break\n}",
            ]),
            invalid: strings(&[
                "if x < 5 {\n  foo()\n} else if y == \"s\" {\n  bar()\n} else if x < 5 {\n  baz()\n}",
                "if x < 5, y == \"s\" {\n  foo()\n} else if y == \"s\", x < 5 {\n  baz()\n}",
                "switch x {\ncase \"a\", \"b\":\n  foo()\ncase \"c\", \"a\":\n  bar()\ndefault:\n  break\n}",
                "if #available(macOS 15, *) {\n  foo()\n} else if #available(macOS 15, *) {\n  bar()\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct ShorthandOptionalBinding;

impl Norm for ShorthandOptionalBinding {
    norm_meta! {
        id: "shorthand-optional-binding",
        group: Idioms,
        description: "Write `if let x` rather than `if let x = x`, where the package's swift-tools-version is 5.7 or newer or unknown",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::ConditionElement) {
            let tokens = node_code(file, index);
            let texts: Vec<&str> = tokens.iter().map(|&token| file.token_text(token)).collect();
            let [binding, name, "=", value] = texts[..] else { continue };
            if !matches!(binding, "let" | "var") || name != value || file.tokens[tokens[1]].kind != TokenKind::Ident {
                continue;
            }
            let (start, end) = (file.tokens[tokens[0]].start(), file.tokens[tokens[3]].end());
            let name_end = file.tokens[tokens[1]].end();
            let fix = if has_comment_between(file, name_end, end) {
                Vec::new()
            } else {
                vec![Edit { start: name_end, end, text: String::new() }]
            };
            reporter.report_with_fix(
                start,
                end,
                format!("Write `{binding} {name}` instead of `{binding} {name} = {name}`."),
                fix,
            );
            reporter.unless(Query::ToolsBefore(Version::new(5, 7)));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if let x {\n  use(x)\n}",
                "if let x = y {\n  use(x)\n}",
                "if let x = x.y {\n  use(x)\n}",
                "if let x: Int = x {\n  use(x)\n}",
            ]),
            invalid: strings(&["if let x = x {\n  use(x)\n}", "guard var x = x else { return }"]),
            fixed: vec![
                (
                    "if let x = x, let y = y {\n  use(x, y)\n}".to_string(),
                    "if let x, let y {\n  use(x, y)\n}".to_string(),
                ),
                ("while var a = a {\n  a = next()\n}".to_string(), "while var a {\n  a = next()\n}".to_string()),
            ],
            ..Examples::default()
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "`#available` and `#unavailable` are Swift's availability conditions")]
fn is_availability(file: &SourceFile, condition: usize) -> bool {
    let text = node_text(file, condition);
    text.starts_with("#available") || text.starts_with("#unavailable")
}

pub(super) struct UnavailableCondition;

impl Norm for UnavailableCondition {
    norm_meta! {
        id: "unavailable-condition",
        file_local: true,
        group: Idioms,
        description: "Write `#unavailable` rather than `#available` with an empty body",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::IfExpr) {
            let children = syntax.children(index);
            let conditions: Vec<usize> =
                children.iter().filter(|&c| syntax.kind(c) == NodeKind::ConditionElement).collect();
            let [condition] = conditions[..] else { continue };
            if !is_availability(file, condition) {
                continue;
            }
            let Some(body) = children.iter().find(|&c| syntax.kind(c) == NodeKind::CodeBlock) else { continue };
            let Some(otherwise) = children.last().filter(|&last| last != body) else { continue };
            if !matches!(syntax.kind(otherwise), NodeKind::CodeBlock | NodeKind::IfExpr)
                || !syntax.children(body).is_empty()
            {
                continue;
            }
            let mut other_check = false;
            let mut branch = (syntax.kind(otherwise) == NodeKind::IfExpr).then_some(otherwise);
            while let Some(nested) = branch {
                let nested_children = syntax.children(nested);
                if nested_children
                    .iter()
                    .any(|c| syntax.kind(c) == NodeKind::ConditionElement && is_availability(file, c))
                {
                    other_check = true;
                    break;
                }
                branch = nested_children.last().filter(|&last| syntax.kind(last) == NodeKind::IfExpr);
            }
            if other_check {
                continue;
            }
            let (start, end) = node_range(file, condition);
            let end = node_code(file, condition).last().map_or(end, |&t| file.tokens[t].end());
            let written = file.text[start..end].trim();
            #[expect(clippy::disallowed_methods, reason = "`#available` is Swift's availability condition")]
            let inverted = match written.strip_prefix("#available") {
                Some(rest) => format!("#unavailable{rest}"),
                None => format!("#available{}", written.trim_start_matches("#unavailable")),
            };
            let message = format!(
                "Write `if {inverted}` and move the `else` body into it, instead of leaving `if {written}` empty."
            );
            reporter.report(start, end, message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if #available(macOS 15, *) {}",
                "if #unavailable(macOS 15, *) {\n  legacy()\n}",
                "if #available(macOS 15, *) {\n  modern()\n} else {\n  legacy()\n}",
                "if #available(macOS 15, *) {\n} else if #available(macOS 14, *) {\n  middle()\n}",
                "if #available(macOS 15, *), flag {\n} else {\n  legacy()\n}",
            ]),
            invalid: strings(&[
                "if #available(macOS 15, *) {\n} else {\n  legacy()\n}",
                "if #available(macOS 15, *) {} else if flag {\n  legacy()\n}",
                "if #unavailable(macOS 15, *) {\n} else {\n  modern()\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct LegacySwiftUiAspectRatio;

impl Norm for LegacySwiftUiAspectRatio {
    norm_meta! {
        id: "legacy-swiftui-aspect-ratio",
        group: Idioms,
        description: "Write `scaledToFit()` / `scaledToFill()` rather than `aspectRatio(contentMode:)`; a file that declares its own `aspectRatio` function is left alone, and the fix is offered only where the file imports SwiftUI and no other file of the run declares an `aspectRatio` member",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a call of `aspectRatio` spells the name in the source, so the search of the text is a quick rejection before the tree decides"
        )]
        if !file.text.contains("aspectRatio") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut swiftui: Option<(bool, bool)> = None;
        for index in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let children = syntax.children(index);
            let Some([callee, arguments]) = children.exact() else { continue };
            if !matches!(syntax.kind(callee), NodeKind::DeclReferenceExpr | NodeKind::MemberAccessExpr)
                || syntax.kind(arguments) != NodeKind::ArgumentList
            {
                continue;
            }
            let Some(name) = super::nodes::last_code_token(file, callee) else { continue };
            if file.token_text(name) != "aspectRatio" {
                continue;
            }
            let argument_tokens = node_code(file, arguments);
            let texts: Vec<&str> = argument_tokens.iter().map(|&token| file.token_text(token)).collect();
            let mode = match texts[..] {
                ["(", "contentMode", ":", ".", mode, ")"]
                | ["(", "contentMode", ":", "ContentMode", ".", mode, ")"] => mode,
                _ => continue,
            };
            let replacement = match mode {
                "fit" => "scaledToFit",
                "fill" => "scaledToFill",
                _ => continue,
            };
            let name_token = &file.tokens[name];
            let (arguments_start, arguments_end) = node_range(file, arguments);
            let message = format!("Use `{replacement}()` instead of `aspectRatio(contentMode: .{mode})`.");
            let (swiftui, own) = *swiftui.get_or_insert_with(|| {
                (
                    file.decls.iter().any(|decl| {
                        decl.kind == DeclKind::Import
                            && decl.name.as_deref().is_some_and(|name| name.split('.').next() == Some("SwiftUI"))
                    }),
                    file.decls
                        .iter()
                        .any(|decl| decl.kind == DeclKind::Func && decl.name.as_deref() == Some("aspectRatio")),
                )
            });
            if own {
                continue;
            }
            if !swiftui {
                reporter.report(name_token.start(), arguments_end, message);
                continue;
            }
            reporter.report_with_fix(
                name_token.start(),
                arguments_end,
                message.clone(),
                vec![
                    Edit { start: name_token.start(), end: name_token.end(), text: replacement.to_string() },
                    Edit { start: arguments_start, end: arguments_end, text: "()".to_string() },
                ],
            );
            reporter.unless(Query::DeclaresMember("aspectRatio"));
            reporter.report(name_token.start(), arguments_end, message);
            reporter.unless(Query::Not(Box::new(Query::DeclaresMember("aspectRatio"))));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let a = image.scaledToFit()",
                "let a = image.aspectRatio(16 / 9, contentMode: .fit)",
                "let a = image.aspectRatio(contentMode: mode)",
                "import SwiftUI\nfinal class Thumbnail {\n  func aspectRatio(contentMode: Mode) -> Double { 1 }\n}\nlet a = thumbnail.aspectRatio(contentMode: .fit)",
            ]),
            invalid: strings(&["let a = image.aspectRatio(contentMode: .fill)"]),
            fixed: vec![
                (
                    "import SwiftUI\nlet a = image.aspectRatio(contentMode: .fit)".to_string(),
                    "import SwiftUI\nlet a = image.scaledToFit()".to_string(),
                ),
                (
                    "import SwiftUI\nlet a = Image(\"x\")\n  .resizable()\n  .aspectRatio(contentMode: ContentMode.fill)"
                        .to_string(),
                    "import SwiftUI\nlet a = Image(\"x\")\n  .resizable()\n  .scaledToFill()".to_string(),
                ),
                (
                    "let a = image.aspectRatio(contentMode: .fit)".to_string(),
                    "let a = image.aspectRatio(contentMode: .fit)".to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

pub(super) struct RedundantStringEnumValue;

impl Norm for RedundantStringEnumValue {
    norm_meta! {
        id: "redundant-string-enum-value",
        group: Idioms,
        description: "Leave out a `String` enum raw value that equals the case name",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::Decl(PortKind::Enum)) {
            let children = syntax.children(index);
            let mut string_root = None;
            for child in children.iter().filter(|&child| syntax.kind(child) == NodeKind::InheritanceClause) {
                for inherited in syntax.children(child) {
                    let mut name = normalized(file, inherited);
                    name.retain(|c| c != ' ');
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "`Swift.` qualifies a name with the standard library's module"
                    )]
                    if file.types().annotated(&name) == Some(Ty::String) {
                        string_root = Some(if name.starts_with("Swift.") { "Swift" } else { "String" });
                    }
                }
            }
            let is_string = string_root.is_some();
            let Some(members) = children.iter().find(|&child| syntax.kind(child) == NodeKind::MemberBlock) else {
                continue;
            };
            if !is_string {
                continue;
            }
            let mut explicit = 0;
            let mut redundant = Vec::new();
            for case in syntax.children(members) {
                if syntax.kind(case) != NodeKind::Decl(PortKind::Case) {
                    continue;
                }
                for element in syntax.children(case) {
                    if syntax.kind(element) != NodeKind::EnumCaseElement {
                        continue;
                    }
                    let Some(initializer) =
                        syntax.children(element).into_iter().find(|&c| syntax.kind(c) == NodeKind::InitializerClause)
                    else {
                        continue;
                    };
                    explicit += 1;
                    let Some(&name) = node_code(file, element).first() else { continue };
                    let Some(literal) = syntax
                        .children(initializer)
                        .into_iter()
                        .find(|&c| syntax.kind(c) == NodeKind::StringLiteralExpr)
                    else {
                        continue;
                    };
                    if node_text(file, literal) == format!("\"{}\"", bare(file.token_text(name))) {
                        redundant.push(literal);
                    }
                }
            }
            if explicit > 0 && redundant.len() == explicit {
                for literal in redundant {
                    let (start, end) = node_range(file, literal);
                    let value = node_text(file, literal);
                    reporter.report(
                        start,
                        end,
                        format!("Remove `= {value}`; the raw value already equals the case name."),
                    );
                    reporter.unless(Query::Global(string_root.unwrap_or("String").to_string()));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "enum Mode: String {\n  case light, dark\n}",
                "enum Mode: String {\n  case light = \"light\"\n  case dark = \"night\"\n}",
                "enum Mode: Int {\n  case one = 1\n}",
                "struct String {}\n\nenum Mode: String {\n  case light = \"light\"\n}",
                "struct Swift {}\n\nenum Other: Swift.String {\n  case light = \"light\"\n}",
            ]),
            invalid: strings(&[
                "enum Mode: Swift.String {\n  case light = \"light\"\n}",
                "struct String {}\n\nenum Mode: Swift.String {\n  case light = \"light\"\n}",
                "enum Mode: String {\n  case light = \"light\"\n  case dark = \"dark\"\n}",
                "enum Mode: String, Codable {\n  case light = \"light\", dark\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct StaticOverFinalClass;

impl Norm for StaticOverFinalClass {
    norm_meta! {
        id: "static-over-final-class",
        group: Idioms,
        description: "Write `static` rather than `final class` (or `class` in a final class, including an extension of a class the run declares `final`)",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            if !matches!(decl.kind, DeclKind::Func | DeclKind::Var | DeclKind::Let | DeclKind::Subscript) {
                continue;
            }
            let class = decl.modifiers.iter().any(|modifier| modifier == "class");
            if !class {
                continue;
            }
            let parent = decl.parent.map(|parent| &file.decls[parent]);
            let in_final_class =
                parent.is_some_and(|parent| parent.kind == DeclKind::Class && parent.has_modifier("final"));
            let keyword = file.token_text(decl.keyword);
            if decl.has_modifier("final") {
                report_name(
                    reporter,
                    file,
                    decl,
                    format!("Write `static {keyword}` instead of `final class {keyword}`."),
                );
            } else if in_final_class {
                report_name(
                    reporter,
                    file,
                    decl,
                    format!("Write `static {keyword}` instead of `class {keyword}`; the enclosing class is `final`."),
                );
            } else if let Some(extended) = parent.filter(|parent| parent.kind == DeclKind::Extension)
                && let Some(name) = extended.name.as_deref()
            {
                report_name(
                    reporter,
                    file,
                    decl,
                    format!("Write `static {keyword}` instead of `class {keyword}`; `{name}` is a `final` class."),
                );
                reporter.unless(Query::Not(Box::new(Query::TypeModifier(name.to_string(), "final".to_string()))));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "class A {\n  static func f() {}\n}",
                "class A {\n  class func f() {}\n}",
                "final class A {\n  static var x: Int { 1 }\n}",
                "class A {}\nextension A {\n  class func f() {}\n}",
                "extension Unknown {\n  class func f() {}\n}",
            ]),
            invalid: strings(&[
                "class A {\n  final class func f() {}\n}",
                "final class A {\n  class var x: Int { 1 }\n}",
                "final class A {}\nextension A {\n  class func f() {}\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct NoObjcMembers;

impl Norm for NoObjcMembers {
    norm_meta! {
        id: "no-objc-members",
        file_local: true,
        group: Idioms,
        description: "Mark members `@objc` one by one rather than `@objcMembers`",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for token in &file.tokens {
            if token.kind == TokenKind::Attribute && token.text(&file.text) == "@objcMembers" {
                reporter.report(
                    token.start(),
                    token.end(),
                    "Replace `@objcMembers` with `@objc` on each member that Objective-C needs.",
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["final class A: NSObject {\n  @objc func run() {}\n}", "let name = \"@objcMembers\""]),
            invalid: strings(&["@objcMembers\nfinal class A: NSObject {\n  func run() {}\n}"]),
            ..Examples::default()
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "regula, SwiftLint, swift-format and SwiftFormat each document the comment that opens their directives"
)]
fn is_directive(text: &str) -> bool {
    let body = text.trim_start_matches('/').trim_start_matches('*').trim_start();
    ["regula:", "swiftlint:", "swift-format-ignore", "swiftformat:"].iter().any(|prefix| body.starts_with(prefix))
}

pub(super) struct OrphanedDocComment;

impl Norm for OrphanedDocComment {
    norm_meta! {
        id: "orphaned-doc-comment",
        file_local: true,
        group: Style,
        description: "Put a doc comment right above its declaration, with no ordinary comment between",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let tokens = &file.tokens;
        let mut index = 0;
        while index < tokens.len() {
            let token = &tokens[index];
            let text = token.text(&file.text);
            #[expect(
                clippy::disallowed_methods,
                reason = "Swift's lexer reads `///` and `/**` as documentation comments, and four slashes or `/***` as ordinary ones"
            )]
            let is_doc = match token.kind {
                TokenKind::DocLineComment => text.starts_with("///") && !text.starts_with("////"),
                TokenKind::DocBlockComment => text.starts_with("/**") && !text.starts_with("/***"),
                _ => false,
            };
            if !is_doc {
                index += 1;
                continue;
            }
            let mut next = index + 1;
            while next < tokens.len() {
                let following = &tokens[next];
                let following_text = following.text(&file.text);
                match following.kind {
                    TokenKind::DocLineComment | TokenKind::DocBlockComment => next += 1,
                    TokenKind::LineComment | TokenKind::BlockComment if is_directive(following_text) => next += 1,
                    _ => break,
                }
            }
            if next < tokens.len() && matches!(tokens[next].kind, TokenKind::LineComment | TokenKind::BlockComment) {
                reporter.report(
                    token.start(),
                    token.end(),
                    "Move this doc comment directly above its declaration; an ordinary comment separates them.",
                );
            }
            index = next.max(index + 1);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "/// Loads the list.\nfunc load() {}",
                "/// Loads the list.\n// regula:disable-next-line no-print\nfunc load() { print(1) }",
                "//// Banner\n// note\nfunc load() {}",
            ]),
            invalid: strings(&["/// Loads the list.\n// TODO: cache it\nfunc load() {}"]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn shorthand_optional_binding_keeps_comments_in_the_initializer() {
        let found =
            crate::module::settled(ShorthandOptionalBinding, &["if let value = /* source */ value { use(value) }"]);

        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].fix.is_empty());
    }

    #[test]
    fn staticOverFinalClass_WithAnExtensionOfAFinalClassInAnotherFile_Reports() {
        let extension = "extension Cache {\n  class func make() -> Cache { Cache() }\n}\n";

        let final_class = crate::module::settled(StaticOverFinalClass, &[extension, "final class Cache {}\n"]);
        let open_class = crate::module::settled(StaticOverFinalClass, &[extension, "class Cache {}\n"]);
        let alone = crate::module::settled(StaticOverFinalClass, &[extension]);

        assert_eq!(final_class[0].len(), 1);
        assert!(open_class[0].is_empty());
        assert!(alone[0].is_empty());
    }

    #[test]
    fn staticOverFinalClass_WithANestedClassSharingAFinalClassName_ReportsOnlyTheFinalOne() {
        let classes = "enum Outer {\n  class Cache {}\n}\nfinal class Cache {}\n";
        let nested = "extension Outer.Cache {\n  class func make() {}\n}\n";
        let top = "extension Cache {\n  class func make() {}\n}\n";

        assert!(crate::module::settled(StaticOverFinalClass, &[nested, classes])[0].is_empty());
        assert_eq!(crate::module::settled(StaticOverFinalClass, &[top, classes])[0].len(), 1);
    }
}
