use super::control_flow::{has_comment_between, statements};
use super::nodes::{
    FORCE_STYLES, accessed_member, bare, code_slice, explained_by_comment, force_message, node_range, node_text,
};
use super::types::Types;
use super::{strings, with_empty_heading};
use crate::module::{
    ArgumentType, Check, ClosureArgument, ClosureOf, Query, closure_argument_type, name_key, qualified_key,
    without_isolation,
};
use crate::norm::{Edit, Examples, Norm, Options, Reporter, StyleExamples, style_examples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::TokenKind;
use crate::syntax::{Context, Decl, DeclKind, NodeKind, SourceFile};
use std::collections::HashSet;

fn forced<'a>(file: &'a SourceFile, kind: NodeKind, spelling: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
    #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
    let present = file.text.contains(spelling);
    file.syntax.of_kind(kind).take_while(move |_| present).filter_map(move |index| {
        let start = file.syntax.nodes[index].start as usize;
        let end = start + spelling.len();
        (file.text.get(start..end) == Some(spelling)).then_some((start, end))
    })
}

pub(super) struct NoForceCast;

impl Norm for NoForceCast {
    norm_meta! {
        id: "no-force-cast",
        group: Safety,
        description: "Cast with `as?` and handle the miss instead of `as!` (option: enforced_style)",
        source: Community,
        options: &[crate::norm::OptionSpec::style("enforced_style", "supported_styles", FORCE_STYLES)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", FORCE_STYLES);
        for (start, end) in forced(file, NodeKind::AsExpr, "as!") {
            if style == "allow_with_comment" && explained_by_comment(file, start) {
                continue;
            }
            reporter.report(start, end, force_message(style, "Use `as?` and handle the failure instead of `as!`."));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["let view = object as? NSView", "let name = \"as!\"", "let ok = flag != true"]),
            invalid: strings(&[
                "let view = object as! NSView",
                "let items = value as! [String]",
                "let text = \"\\(value as! Int)\"",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "allow_with_comment",
            strings(&[
                "// The nib's root view is always an NSView.\nlet view = object as! NSView",
                "let view = object as! NSView // The nib's root view is always an NSView.",
            ]),
            strings(&[
                "let view = object as! NSView",
                "let view = object as! NSView //",
                "let a = 1 // one\nlet view = object as! NSView",
            ]),
        )]
    }
}

pub(super) struct NoForceTry;

impl Norm for NoForceTry {
    norm_meta! {
        id: "no-force-try",
        group: Safety,
        description: "Handle the error (`do`/`catch`, `try?`, or throw) instead of `try!` (option: enforced_style)",
        source: Community,
        options: &[crate::norm::OptionSpec::style("enforced_style", "supported_styles", FORCE_STYLES)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", FORCE_STYLES);
        for (start, end) in forced(file, NodeKind::TryExpr, "try!") {
            if style == "allow_with_comment" && explained_by_comment(file, start) {
                continue;
            }
            reporter.report(
                start,
                end,
                force_message(style, "Handle the error with `do`/`catch` or `try?`, or rethrow it, instead of `try!`."),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["let data = try? load()", "let data = try load()", "let text = \"try!\""]),
            invalid: strings(&["let data = try! load()", "try! store.save()", "let text = \"\\(try! load())\""]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "allow_with_comment",
            strings(&[
                "// The pattern is a literal that compiles.\nlet regex = try! Regex(\"a+\")",
                "let regex = try! Regex(\"a+\") /* a literal that compiles */",
            ]),
            strings(&["let data = try! load()", "// regula:todo\nlet data = try! load()"]),
        )]
    }
}

pub(super) struct FatalErrorMessage;

impl Norm for FatalErrorMessage {
    norm_meta! {
        id: "fatal-error-message",
        group: Safety,
        description: "Give `fatalError` a message that says what broke; `calls` also names `preconditionFailure` or `assertionFailure` (option: calls)",
        source: Community,
        options: &[crate::norm::OptionSpec::strings("calls", &["fatalError"])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let calls = options.strings("calls", &["fatalError"]);
        #[expect(
            clippy::disallowed_methods,
            reason = "a quick rejection when no configured call appears; the tokens decide"
        )]
        if !calls.iter().any(|call| file.text.contains(call)) {
            return Ok(());
        }
        for (position, &index) in file.code.iter().enumerate() {
            let token = file.code_token(index);
            if token.kind != TokenKind::Ident {
                continue;
            }
            let name = token.text(&file.text);
            if !calls.contains(&name) {
                continue;
            }
            if position > 0 && matches!(file.code_text(file.code[position - 1]), "." | "func") {
                continue;
            }
            let (Some(&open), Some(&close)) = (file.code.get(position + 1), file.code.get(position + 2)) else {
                continue;
            };
            if file.code_text(open) != "(" {
                continue;
            }
            let end = match file.code_text(close) {
                ")" => Some(close),
                "\"\"" => file.code.get(position + 3).copied().filter(|&after| file.code_text(after) == ")"),
                _ => None,
            };
            if let Some(end) = end {
                reporter.report(
                    token.start(),
                    file.code_token(end).end(),
                    format!("Give `{name}` a message that says what went wrong."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "fatalError(\"unreachable: the state is checked above\")",
                "func fatalError() {}",
                "reporter.fatalError()",
            ]),
            invalid: strings(&["fatalError()", "switch x {\ndefault:\n  fatalError()\n}", "fatalError(\"\")"]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        let calls = ["fatalError", "preconditionFailure", "assertionFailure"];
        vec![(
            vec![(
                "calls".to_string(),
                toml::Value::Array(calls.iter().map(|call| toml::Value::String(call.to_string())).collect()),
            )],
            Examples {
                valid: strings(&[
                    "fatalError(\"unreachable\")",
                    "preconditionFailure(\"the index is checked above\")",
                    "assertionFailure(\"never built without a name\")",
                    "func preconditionFailure() {}",
                    "reporter.assertionFailure()",
                ]),
                invalid: strings(&[
                    "fatalError()",
                    "preconditionFailure()",
                    "switch x {\ndefault:\n  assertionFailure()\n}",
                ]),
                ..Examples::default()
            },
        )]
    }
}

fn admits_value_types(file: &SourceFile, protocol: &Decl) -> bool {
    let sendable = protocol.inherits.as_deref().is_some_and(|inherits| {
        inherits.split([',', '&']).map(|item| without_isolation(item.trim())).any(|item| item == "Sendable")
    });
    sendable || protocol.children.iter().any(|&child| file.decls[child].has_modifier("mutating"))
}

pub(super) struct ClassDelegateProtocol;

impl Norm for ClassDelegateProtocol {
    norm_meta! {
        id: "class-delegate-protocol",
        scan_needs: crate::module::ScanNeeds::DELEGATES,
        group: Safety,
        description: "Make a delegate protocol class-bound (`: AnyObject`) so it can be held weakly: a protocol is a delegate protocol when a type stores a property of it, calls its methods passing `self`, and a requirement of it takes that type",
        known_problems: &[
            "A protocol whose delegating type is outside the run, such as a library's delegate protocol that only the library's own types call, goes unreported when only the protocol is checked: the norm learns that a protocol is a delegate protocol from the calls that pass `self` to a property of it, and those calls are in code the run does not read. Check the library together with its delegate protocols, or make the protocol `AnyObject` by hand.",
            "A service protocol may be treated as a delegate protocol when the run cannot follow registration to storage in an implementation. This can happen with implementations outside the run, unresolved forwarding calls, or storage through an opaque wrapper. Include the implementations in the run or suppress the finding with the reason.",
        ],
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for (index, decl) in file.decls.iter().enumerate() {
            if decl.kind != DeclKind::Protocol || decl.has_attribute("@objc") {
                continue;
            }
            let (Some(name), Some(token)) = (&decl.name, decl.name_token) else { continue };
            if admits_value_types(file, decl) {
                continue;
            }
            let qualified = qualified_key(&super::qualified_name(file, index));
            let token = &file.tokens[token];
            let span = (token.start(), token.end());
            match &decl.inherits {
                None => reporter.report_pending(
                    span,
                    name,
                    Check::DelegateProtocol(qualified),
                    |name, _| format!("Make `{name}` class-bound by declaring it `{name}: AnyObject`."),
                    Some(": AnyObject"),
                ),
                Some(inherits) => {
                    let bound = inherits
                        .split(',')
                        .map(|item| without_isolation(item.trim()))
                        .any(|item| matches!(item, "AnyObject" | "class" | "NSObjectProtocol"));
                    if !bound {
                        reporter.report_pending(
                            span,
                            name,
                            Check::UnboundDelegateProtocol(qualified, name_key(name)),
                            |name, _| format!("Make `{name}` class-bound by inheriting `AnyObject`."),
                            None,
                        );
                    }
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  weak var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol Observer: AnyObject {}\nprotocol PaneDelegate: Observer {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  weak var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol PaneDelegate: BaseDelegate {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  weak var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol PaneDelegate {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n}",
                "protocol AccountDelegate {\n  func importOPML(opmlFile: URL)\n}\nfinal class Account {\n  var delegate: AccountDelegate?\n  func load(url: URL) { delegate?.importOPML(opmlFile: url) }\n}",
                "protocol WriterDelegate: Sendable {\n  func writerDidFinish(_ writer: Writer)\n}\nstruct Writer {\n  var delegate: WriterDelegate?\n  func finish() { delegate?.writerDidFinish(self) }\n}",
                "protocol DecoderDelegate {\n  mutating func decoderDidFinish(_ decoder: Decoder)\n}\nfinal class Decoder {\n  var delegate: DecoderDelegate?\n  func finish() { delegate?.decoderDidFinish(self) }\n}",
            ]),
            invalid: strings(&[
                "protocol PaneDelegate {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol Listener: Equatable {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  let listener: any Listener\n  init(listener: any Listener) { self.listener = listener }\n  func close() { listener.paneDidClose(self) }\n}",
                "protocol Observer {}\nprotocol PaneDelegate: Observer {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n  func close() { self.delegate?.paneDidClose(self) }\n}",
            ]),
            fixed: vec![(
                "protocol PaneDelegate {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}\n".to_string(),
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}\n".to_string(),
            )],
            path: None,
        }
    }
}

pub(super) struct WeakDelegate;

impl Norm for WeakDelegate {
    norm_meta! {
        id: "weak-delegate",
        scan_needs: crate::module::ScanNeeds::DELEGATES,
        group: Safety,
        description: "Hold a delegate weakly: a stored optional `var` of a class or actor whose type is a class-bound protocol, and whose methods the type calls passing `self`, is written `weak var`",
        known_problems: &[
            "A callback may go unreported when the path from the property to the call crosses a file outside the run, an unresolved overload, or an indirect flow such as a mutable alias or an arbitrary function return. The norm follows immutable bindings, collection elements, captures and resolvable helper arguments in the run. Make the property weak by hand when the callback is known.",
        ],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for (index, decl) in file.decls.iter().enumerate() {
            if decl.kind != DeclKind::Var || decl.has_modifier("weak") || decl.has_modifier("unowned") {
                continue;
            }
            let owner = decl.parent.map(|parent| file.decls[parent].kind);
            if !matches!(owner, Some(DeclKind::Class | DeclKind::Actor)) {
                continue;
            }
            let Some(held) = super::held_at(file, index) else { continue };
            let (Some(name), Some(token)) = (&decl.name, decl.name_token) else { continue };
            let annotation = decl.type_annotation.as_deref().unwrap_or_default().trim();
            let protocol = held.protocol.rsplit('.').next().unwrap_or(&held.protocol);
            let owner = qualified_key(&super::qualified_name(file, held.owner));
            #[expect(
                clippy::disallowed_methods,
                reason = "`T?`, `T!` and `Optional<T>` are Swift's spellings of an optional type"
            )]
            let optional = annotation.ends_with(['?', '!']) || annotation.starts_with("Optional<");
            let check = if optional {
                Check::WeakDelegate(owner, name_key(held.name), name_key(protocol))
            } else {
                Check::WeakDelegateAlias(owner, name_key(held.name), qualified_key(&held.protocol))
            };
            let token = &file.tokens[token];
            reporter.report_pending(
                (token.start(), token.end()),
                name,
                check,
                |name, _| format!("Write `weak var {name}` so the delegate cannot form a retain cycle."),
                None,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  weak var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n}",
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  let delegate: PaneDelegate?\n  init(delegate: PaneDelegate?) { self.delegate = delegate }\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nstruct Pane {\n  var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol Renderer {\n  func render(_ pane: Pane)\n}\nfinal class Pane {\n  var renderer: Renderer?\n  func draw() { renderer?.render(self) }\n}",
                "protocol AccountDelegate: AnyObject {\n  func importOPML(opmlFile: URL)\n}\nfinal class Account {\n  var delegate: AccountDelegate?\n  func load(url: URL) { delegate?.importOPML(opmlFile: url) }\n}",
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n  func close(delegate: PaneDelegate) { delegate.paneDidClose(self) }\n}",
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\ntypealias Handle = PaneDelegate\nfinal class Pane {\n  var delegate: Handle\n  func close() { delegate.paneDidClose(self) }\n}",
            ]),
            invalid: strings(&[
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol Observer: AnyObject {\n  func pane(_ pane: Pane, didMove index: Int)\n}\nfinal class Pane {\n  var observer: (any Observer)!\n  func move(to index: Int) { self.observer.pane(self, didMove: index) }\n}",
                "@objc protocol Listener {\n  func paneDidClose(_ pane: Pane)\n}\nfinal class Pane {\n  var listener: Listener?\n}\nextension Pane {\n  func close() { listener?.paneDidClose(self) }\n}",
                "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\ntypealias Handle = PaneDelegate?\nfinal class Pane {\n  var delegate: Handle\n  func close() { delegate?.paneDidClose(self) }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct DuplicateImports;

impl Norm for DuplicateImports {
    norm_meta! {
        id: "duplicate-imports",
        group: Lint,
        description: "Import a module once per file, or once per `#if` clause; an import inside an `#if` that the same import outside it already covers goes",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let is_import = |decl: &&Decl| decl.kind == DeclKind::Import && decl.context == Context::File;
        if file.decls.iter().filter(is_import).nth(1).is_none() {
            return Ok(());
        }
        let imports: Vec<(&Decl, Option<usize>, String)> = file
            .decls
            .iter()
            .filter(is_import)
            .map(|decl| {
                let keyword = &file.tokens[decl.keyword];
                let clause = file.syntax.clause_at(keyword.start()..keyword.end()).map(|at| at.clause);
                let mut key: Vec<String> = decl
                    .attributes
                    .iter()
                    .map(|attribute| {
                        let text = &file.text[file.tokens[attribute.first].start()..file.tokens[attribute.last].end()];
                        text.split_whitespace().collect()
                    })
                    .collect();
                key.extend(decl.modifiers.iter().cloned());
                let words = file.text[keyword.start()..file.tokens[decl.last].end()].split_whitespace();
                key.extend(words.map(str::to_string));
                (decl, clause, key.join(" "))
            })
            .collect();
        let outside: HashSet<&str> =
            imports.iter().filter(|(_, clause, _)| clause.is_none()).map(|(_, _, key)| key.as_str()).collect();
        let mut seen = HashSet::new();
        for (decl, clause, key) in &imports {
            let name = decl.name.clone().unwrap_or_default();
            let message = if clause.is_some() && outside.contains(key.as_str()) {
                format!(
                    "Remove this import of `{name}`; the same import outside the `#if` already covers every clause."
                )
            } else if seen.insert((clause, key.as_str())) {
                continue;
            } else {
                format!("Remove this duplicate import of `{name}`.")
            };
            let (first, last) = (&file.tokens[decl.first], &file.tokens[decl.last]);
            let mut fix = Vec::new();
            let line_start = file.line_start(first.start());
            let line_end = file.line_end(last.end());
            let alone = file.text[line_start..first.start()].trim().is_empty()
                && file.text[last.end()..line_end].trim().is_empty();
            if alone {
                let mut end = line_end;
                let previous_blank =
                    line_start > 0 && file.text[file.line_start(line_start - 1)..line_start].trim().is_empty();
                let next_blank = end < file.text.len() && file.text[end..file.line_end(end)].trim().is_empty();
                if previous_blank && next_blank {
                    end = file.line_end(end);
                }
                fix.push(Edit { start: line_start, end, text: String::new() });
            }
            let fix = with_empty_heading(file, first.start(), last.end(), fix);
            reporter.report_with_fix(first.start(), last.end(), message, fix);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nimport AppKit",
                "import Foundation\n@testable import Foundation",
                "#if os(macOS)\nimport AppKit\n#else\nimport AppKit\n#endif",
                "#if DEBUG\n@testable import KsApi\n#else\nimport KsApi\n#endif",
                "#if os(macOS)\nimport AppKit\n#elseif canImport(UIKit)\nimport UIKit\n#endif\nimport Foundation",
                "#if DEBUG\nimport A\n#if os(macOS)\nimport A\n#endif\n#endif",
                "@_spi(Testing) import SwiftFormat\n@_spi(Internal) import SwiftFormat",
            ]),
            invalid: strings(&[
                "import Foundation\nimport AppKit\nimport Foundation",
                "@_spi(Testing) import SwiftFormat\n@_spi(Testing) import SwiftFormat",
                "import A\n#if DEBUG\n@testable import KsApi\n#else\nimport KsApi\n#endif\nimport A",
                "#if DEBUG\nimport A\nimport A\n#endif",
                "#if os(macOS)\nimport AppKit\n#else\nimport UIKit\nimport UIKit\n#endif",
                "import A\n#if X\nimport A\n#endif",
                "#if X\nimport A\n#endif\nimport A",
                "#if TESTABLE\n@testable import A\n#else\nimport A\n#endif\nimport A",
            ]),
            fixed: vec![
                (
                    "#if DEBUG\nimport Foundation\n#endif\n\nimport Foundation\n".to_string(),
                    "#if DEBUG\n#endif\n\nimport Foundation\n".to_string(),
                ),
                (
                    "import Nuke\n\n#if !os(watchOS)\nimport Nuke\nimport UIKit\n#endif\n".to_string(),
                    "import Nuke\n\n#if !os(watchOS)\nimport UIKit\n#endif\n".to_string(),
                ),
                (
                    "import Foundation\n\n// MARK: - Testing\n\nimport Foundation\n".to_string(),
                    "import Foundation\n".to_string(),
                ),
                (
                    "import Foundation\nimport AppKit\nimport Foundation\n\nstruct S {}\n".to_string(),
                    "import Foundation\nimport AppKit\n\nstruct S {}\n".to_string(),
                ),
                (
                    "#if DEBUG\nimport A\nimport A\n#else\nimport A\n#endif\n".to_string(),
                    "#if DEBUG\nimport A\n#else\nimport A\n#endif\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "`Task.detached` is the Swift standard library's detached task")]
fn task_closure(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    let (mut callee, last) = (parts.first()?, parts.last()?);
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        callee = syntax.children(callee).first()?;
    }
    let text = node_text(file, callee);
    let named = match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => {
            let generic = syntax.children(callee).first().is_some_and(|clause| {
                syntax.kind(clause) == NodeKind::GenericArgumentClause
                    && code_slice(file, callee).first().is_some_and(|&name| file.code_text(name) == "Task")
            });
            text == "Task" || generic
        }
        NodeKind::MemberAccessExpr => text
            .strip_prefix("Task")
            .and_then(|rest| rest.trim_start().strip_prefix('.'))
            .is_some_and(|member| member.trim_start() == "detached"),
        _ => false,
    };
    if !named || syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    match syntax.kind(last) {
        NodeKind::ClosureExpr => Some(last),
        NodeKind::ArgumentList => syntax.children(last).into_iter().find_map(|argument| {
            let value = syntax.children(argument).last()?;
            let label = code_slice(file, argument).first().map(|&token| file.code_text(token));
            (syntax.kind(value) == NodeKind::ClosureExpr && label == Some("operation")).then_some(value)
        }),
        _ => None,
    }
}

#[expect(clippy::disallowed_methods, reason = "`for try` is Swift's throwing for-in syntax")]
fn leaks_error(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let own = |node: usize| {
        !syntax.ancestors(node).take_while(|&ancestor| ancestor != closure).any(|ancestor| {
            matches!(
                syntax.kind(ancestor),
                NodeKind::ClosureExpr | NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Deinit)
            ) || syntax.parent(ancestor).and_then(|call| task_closure(file, call)) == Some(ancestor)
        })
    };
    let caught = |node: usize| {
        let mut below = node;
        for ancestor in syntax.ancestors(node).take_while(|&ancestor| ancestor != closure) {
            if syntax.kind(ancestor) == NodeKind::DoStmt
                && syntax.kind(below) == NodeKind::CodeBlock
                && catches_everything(file, ancestor)
            {
                return true;
            }
            below = ancestor;
        }
        false
    };
    syntax
        .of_kind_within(NodeKind::TryExpr, closure)
        .any(|node| own(node) && !caught(node) && !matches!(node_text(file, node).as_bytes().get(3), Some(b'?' | b'!')))
        || syntax.of_kind_within(NodeKind::ThrowStmt, closure).any(|node| own(node) && !caught(node))
        || syntax.of_kind_within(NodeKind::ForStmt, closure).any(|node| {
            own(node)
                && !caught(node)
                && node_text(file, node)
                    .strip_prefix("for")
                    .and_then(|rest| rest.trim_start().strip_prefix("try"))
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
}

pub(super) fn catches_everything(file: &SourceFile, statement: usize) -> bool {
    let syntax = &file.syntax;
    syntax.children(statement).into_iter().filter(|&part| syntax.kind(part) == NodeKind::CatchClause).any(|clause| {
        let Some(body) = syntax.children(clause).last().filter(|&part| syntax.kind(part) == NodeKind::CodeBlock) else {
            return false;
        };
        let code = code_slice(file, clause);
        let end = code.partition_point(|&token| file.code_token(token).start() < syntax.nodes[body].start as usize);
        match code[..end] {
            [_catch] => true,
            [_catch, wildcard] => file.code_text(wildcard) == "_",
            [_catch, binding, name] => {
                matches!(file.code_text(binding), "let" | "var")
                    && matches!(file.code_token(name).kind, TokenKind::Ident | TokenKind::RawIdent)
            }
            _ => false,
        }
    })
}

pub(super) fn code_block_discards_value(file: &SourceFile, block: usize) -> bool {
    let syntax = &file.syntax;
    if syntax.children(block).len() > 1 {
        return true;
    }
    let Some(owner) = syntax.parent(block) else { return false };
    match syntax.kind(owner) {
        NodeKind::Decl(PortKind::Func) => {
            let result = syntax
                .children(owner)
                .into_iter()
                .find(|&part| syntax.kind(part) == NodeKind::FunctionSignature)
                .and_then(|signature| {
                    syntax.children(signature).into_iter().find(|&part| syntax.kind(part) == NodeKind::ReturnClause)
                });
            result.is_none_or(|result| {
                syntax.children(result).first().is_some_and(|ty| {
                    let tokens = code_slice(file, ty).iter().map(|&token| file.code_text(token));
                    tokens.clone().eq(["Void"]) || tokens.clone().eq(["(", ")"]) || tokens.eq(["Swift", ".", "Void"])
                })
            })
        }
        NodeKind::Decl(PortKind::Init | PortKind::Deinit)
        | NodeKind::GuardStmt
        | NodeKind::ForStmt
        | NodeKind::WhileStmt
        | NodeKind::RepeatStmt
        | NodeKind::DoStmt
        | NodeKind::CatchClause
        | NodeKind::DeferStmt => true,
        NodeKind::IfExpr => if_discards_value(file, owner),
        _ => false,
    }
}

fn if_discards_value(file: &SourceFile, mut branch: usize) -> bool {
    let syntax = &file.syntax;
    // Both statement and expression forms use IfExpr, including each else-if.
    while let Some(parent) = syntax.parent(branch) {
        match syntax.kind(parent) {
            NodeKind::IfExpr => branch = parent,
            NodeKind::SourceFile | NodeKind::LabeledStmt => return true,
            NodeKind::CodeBlock => return code_block_discards_value(file, parent),
            NodeKind::ClosureExpr => {
                if statements(file, parent).len() > 1 {
                    return true;
                }
                let mut last = branch;
                while let Some(next) =
                    syntax.children(last).last().filter(|&part| syntax.kind(part) == NodeKind::IfExpr)
                {
                    last = next;
                }
                return syntax
                    .children(last)
                    .into_iter()
                    .filter(|&part| syntax.kind(part) == NodeKind::CodeBlock)
                    .count()
                    == 1;
            }
            _ => return false,
        }
    }
    false
}

enum Discard {
    No,
    Yes,
    WhenVoid(String, ClosureOf),
}

fn discards_task(file: &SourceFile, types: &Types<'_>, call: usize) -> Discard {
    let syntax = &file.syntax;
    let Some(parent) = syntax.parent(call) else { return Discard::No };
    let statements =
        || syntax.children(parent).iter().filter(|&part| syntax.kind(part) != NodeKind::ClosureSignature).count();
    match syntax.kind(parent) {
        NodeKind::SwitchCase => {
            let alone =
                syntax.children(parent).iter().filter(|&part| syntax.kind(part) != NodeKind::SwitchCaseLabel).count()
                    == 1;
            match syntax.parent(parent) {
                Some(switch) if alone && syntax.kind(switch) == NodeKind::SwitchExpr => {
                    discards_task(file, types, switch)
                }
                _ => Discard::Yes,
            }
        }
        NodeKind::SourceFile | NodeKind::IfConfigClause => Discard::Yes,
        NodeKind::CodeBlock if code_block_discards_value(file, parent) => Discard::Yes,
        NodeKind::ClosureExpr if statements() > 1 => Discard::Yes,
        NodeKind::ClosureExpr => match called_with(file, types, parent) {
            Some((name, target)) => Discard::WhenVoid(name, target),
            None if bound_as_void(file, parent) => Discard::Yes,
            None => Discard::No,
        },
        _ => Discard::No,
    }
}

fn closing_of_first(bytes: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    for (at, &byte) in bytes.iter().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

fn returns_void(written: &str) -> bool {
    let mut text = written.trim();
    loop {
        let unwrapped = text.trim_end_matches(['?', '!']).trim_end();
        let bytes = unwrapped.as_bytes();
        if bytes.first() == Some(&b'(') && closing_of_first(bytes) == Some(bytes.len() - 1) && bytes.len() > 2 {
            text = unwrapped[1..bytes.len() - 1].trim();
        } else {
            text = unwrapped;
            break;
        }
    }
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut result = None;
    for at in 0..bytes.len() {
        match bytes[at] {
            b'(' | b'[' | b'<' => depth += 1,
            b')' | b']' => depth -= 1,
            b'>' if at > 0 && bytes[at - 1] == b'-' => {
                if depth == 0 {
                    result = Some(at + 1);
                }
            }
            b'>' => depth -= 1,
            _ => {}
        }
    }
    result.is_some_and(|at| matches!(text[at..].trim(), "Void" | "()" | "Swift.Void"))
}

fn bound_as_void(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let written = |annotation: usize| match syntax.kind(annotation) {
        NodeKind::TypeAnnotation => syntax.children(annotation).first(),
        _ => Some(annotation),
    };
    file.bound.iter().any(|bound| {
        bound.value.is_some_and(|value| value == closure || syntax.children(value).first() == Some(closure))
            && bound.annotation.and_then(written).is_some_and(|annotation| returns_void(node_text(file, annotation)))
    })
}

fn reference_annotation(file: &SourceFile, node: usize) -> Option<String> {
    let syntax = &file.syntax;
    let name = bare(node_text(file, node));
    let at = syntax.nodes[node].start as usize;
    let annotation = if let Some(parameter) = file.bindings().parameter_of(name, at) {
        syntax
            .children(parameter)
            .into_iter()
            .find(|&part| matches!(syntax.kind(part), NodeKind::IdentifierType | NodeKind::MemberType))?
    } else {
        let declaration = file.bindings().declared_by(name, at)?;
        Types::bound_named(file, declaration, name)?.annotation?
    };
    closure_argument_type(file, annotation)
}

fn type_reference(file: &SourceFile, node: usize) -> Option<String> {
    let name = closure_argument_type(file, node)?;
    if file.syntax.kind(node) == NodeKind::DeclReferenceExpr {
        let at = file.syntax.nodes[node].start as usize;
        let bindings = file.bindings();
        if bindings.hides(&name, at)
            && !bindings.declared_by(&name, at).is_some_and(|decl| file.decls[decl].kind.is_type())
        {
            return None;
        }
    } else if let Some([base]) = file.syntax.children(node).exact()
        && file.bindings().hides("Swift", file.syntax.nodes[base].start as usize)
    {
        return None;
    }
    Some(name)
}

fn member_annotation(file: &SourceFile, node: usize) -> Option<String> {
    let syntax = &file.syntax;
    let member = accessed_member(file, node)?;
    let [base] = syntax.children(node).exact()?;
    if syntax.kind(base) != NodeKind::DeclReferenceExpr {
        return None;
    }
    let type_body = |decl: &Decl| decl.kind.is_type() || decl.kind == DeclKind::Extension;
    let (owner, static_member) = if node_text(file, base) == "self" {
        let at = syntax.nodes[base].start as usize;
        let (index, _) = file
            .decls
            .iter()
            .enumerate()
            .rev()
            .find(|(_, decl)| type_body(decl) && file.decl_start(decl) <= at && at < file.decl_end(decl))?;
        (super::qualified_name(file, index), None)
    } else if let Some(owner) = reference_annotation(file, base) {
        (owner, Some(false))
    } else {
        (type_reference(file, base)?, Some(true))
    };
    let mut written = None;
    for (index, _) in file.decls.iter().enumerate().filter(|(_, decl)| type_body(decl)) {
        if super::qualified_name(file, index) != owner {
            continue;
        }
        for &child in &file.decls[index].children {
            let decl = &file.decls[child];
            if static_member.is_some_and(|expected| decl.is_static() != expected) {
                continue;
            }
            if let Some(bound) = Types::bound_named(file, child, member) {
                let annotation = closure_argument_type(file, bound.annotation?)?;
                if written.as_ref().is_some_and(|other| *other != annotation) {
                    return None;
                }
                written = Some(annotation);
            }
        }
    }
    written
}

fn argument_type(file: &SourceFile, types: &Types<'_>, node: usize) -> Option<ArgumentType> {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::IntegerLiteralExpr
        | NodeKind::FloatLiteralExpr
        | NodeKind::StringLiteralExpr
        | NodeKind::BooleanLiteralExpr => Some(ArgumentType::Literal(types.node_type(node)?.name())),
        NodeKind::DeclReferenceExpr => reference_annotation(file, node).map(ArgumentType::Written),
        NodeKind::MemberAccessExpr => member_annotation(file, node).map(ArgumentType::Written),
        NodeKind::FunctionCallExpr => {
            let mut callee = syntax.children(node).first()?;
            if accessed_member(file, callee) == Some("init") {
                callee = syntax.children(callee).first()?;
            }
            if !matches!(syntax.kind(callee), NodeKind::DeclReferenceExpr | NodeKind::MemberAccessExpr) {
                return None;
            }
            type_reference(file, callee).map(ArgumentType::Constructor)
        }
        _ => None,
    }
}

fn argument_label(file: &SourceFile, node: usize) -> Option<&str> {
    let [label, colon, ..] = file.code_of(node) else { return None };
    let expression = file.syntax.children(node).first()?;
    (file.code_text(*colon) == ":" && file.code_token(*colon).end() <= file.syntax.nodes[expression].start as usize)
        .then(|| bare(file.code_text(*label)))
}

pub(super) fn called_with(file: &SourceFile, types: &Types<'_>, closure: usize) -> Option<(String, ClosureOf)> {
    let syntax = &file.syntax;
    let parent = syntax.parent(closure)?;
    let call = match syntax.kind(parent) {
        NodeKind::FunctionCallExpr => parent,
        NodeKind::TrailingClosure => syntax.parent(parent)?,
        NodeKind::LabeledExpr if argument_label(file, parent).is_some() => {
            let list = syntax.parent(parent)?;
            if syntax.kind(list) != NodeKind::ArgumentList {
                return None;
            }
            syntax.parent(list)?
        }
        _ => return None,
    };
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let parts = syntax.children(call);
    let (callee, tail) = parts.split_first()?;
    let name = match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, callee));
            let at = syntax.nodes[callee].start as usize;
            let bindings = file.bindings();
            if bindings.hides(name, at)
                && !bindings.declared_by(name, at).is_some_and(|decl| {
                    let kind = file.decls[decl].kind;
                    kind == DeclKind::Func || kind.is_type() || kind == DeclKind::Typealias
                })
            {
                return None;
            }
            name
        }
        NodeKind::MemberAccessExpr => accessed_member(file, callee)?,
        _ => return None,
    };
    let mut arguments = Vec::new();
    let mut target = None;
    let mut add = |label: Option<&str>, expression: Option<usize>| {
        if expression == Some(closure) {
            target = Some(arguments.len());
        }
        arguments.push(ClosureArgument {
            label: label.map(str::to_string),
            ty: expression.and_then(|node| argument_type(file, types, node)),
            is_closure: expression.is_some_and(|node| syntax.kind(node) == NodeKind::ClosureExpr),
        });
    };
    for part in tail {
        match syntax.kind(part) {
            NodeKind::ArgumentList => {
                for argument in syntax.children(part) {
                    let expression = syntax.children(argument).first();
                    add(Some(argument_label(file, argument).unwrap_or("_")), expression);
                }
            }
            NodeKind::ClosureExpr => add(None, Some(part)),
            NodeKind::TrailingClosure => {
                add(Some(argument_label(file, part)?), syntax.children(part).first());
            }
            _ => {}
        }
    }
    Some((name.to_string(), ClosureOf { arguments, target: target? }))
}

pub(super) struct UnhandledThrowingTask;

impl Norm for UnhandledThrowingTask {
    norm_meta! {
        id: "unhandled-throwing-task",
        scan_needs: crate::module::ScanNeeds::CLOSURES,
        known_problems: &[
            "A `Task` that is the only statement of a closure is reported when the closure has a written `Void` return type in its binding, or when the declarations that could match a trailing or labeled closure argument agree that it returns `Void`. The norm distinguishes source overloads by argument labels and known concrete argument types. Generic, existential, and unknown types can leave a value-returning overload in consideration. SDK interfaces supply closure return shapes, so SDK overloads with different closure return types can still prevent a report. Calls into packages whose sources the run does not read may also go unreported. Wrap the work in `do`/`catch` there by hand, or fetch the package so that its sources are read.",
        ],
        group: Safety,
        description: "Catch what a fire-and-forget `Task { try ... }` throws; its error is dropped silently",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the calls decide")]
        if !file.text.contains("Task") {
            return Ok(());
        }
        let types = Types::of(file);
        for call in file.syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(closure) = task_closure(file, call) else { continue };
            let start = file.syntax.nodes[call].start as usize;
            let discard = discards_task(file, &types, call);
            if !matches!(discard, Discard::No) && leaks_error(file, closure) && !file.bindings().hides("Task", start) {
                reporter.report(
                    start,
                    start + "Task".len(),
                    "Wrap the throwing work in `do`/`catch`; nothing reads the error this `Task` throws.",
                );
                reporter.unless(Query::Global("Task".to_string()));
                if let Discard::WhenVoid(name, target) = discard {
                    reporter.unless(Query::Not(Box::new(Query::ClosureReturnsVoid(name, target))));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f() {\n  Task {\n    do {\n      try await run()\n    } catch {\n      log(error)\n    }\n  }\n}",
                "func f() {\n  Task { await run() }\n}",
                "func f() {\n  let task = Task { try await run() }\n}",
                "func make<T>(_ body: () -> T) {}\n\nfunc f() {\n  make { Task { try await run() } }\n}",
                "func f() {\n  unknown { Task { try await run() } }\n}",
                "func take(action: () -> Int) {}\n\nfunc f() {\n  take(action: { Task { try await run() } })\n}",
                "struct Box {\n  init(action: () -> Int) {}\n}\n\nfunc f() {\n  Box(action: { Task { try await run() } })\n}",
                "struct Box {\n  init(action: () -> Void) {}\n}\n\nextension Box {\n  init(other: () -> Int) {}\n}\n\nfunc f() {\n  Box(other: { Task { try await run() } })\n}",
                "func take(action: () -> Void, other: () -> Int) {}\n\nfunc f() {\n  take(action: {}, other: { Task { try await run() } })\n}",
                "func make(_ body: () -> Int, label: () -> Void) {}\n\nfunc f() {\n  make { Task { try await run() } } label: {}\n}",
                "func make(_ body: () -> Void, label: () -> Int) {}\n\nfunc f() {\n  make {} label: { Task { try await run() } }\n}",
                "enum Outer {\n  struct Inner {\n    init(action: () -> Int) {}\n  }\n}\n\nfunc f() {\n  Outer.Inner(action: { Task { try await run() } })\n}",
                "func f() {\n  Task { try? await run() }\n}",
                "func f() {\n  Task {\n    do {\n      try await run()\n    } catch let error {\n      log(error)\n    }\n  }\n}",
                "func f() {\n  Task {\n    let result = await Result { try await run() }\n    use(result)\n  }\n}",
                "func f() async throws {\n  try await Task { try await run() }.value\n}",
                "func f() {\n  Task { @MainActor in\n    await run()\n  }\n}",
                "func make() -> Task<Int, any Error> {\n  Task {\n    try await run()\n  }\n}",
                "let tasks = items.map { item in\n  Task {\n    try await run(item)\n  }\n}",
                "func f() {\n  let task =\n    Task { try await run() }\n}",
                "struct Task {\n  init(_ work: () throws -> Void) {}\n}\n\nfunc f() {\n  prepare()\n  Task { try load() }\n}",
                "func f() {\n  let make: () -> Task<Void, any Error> = { Task { try await run() } }\n  _ = make\n}",
                "func f() {\n  let make = { Task { try await run() } }\n  _ = make\n}",
                "func start(_ mode: Mode) -> Task<Void, any Error>? {\n  switch mode {\n  case .on: Task { try await run() }\n  case .off: nil\n  }\n}",
            ]),
            invalid: strings(&[
                "func f() {\n  prepare()\n  Task {\n    try await run()\n  }\n}",
                "func f() {\n  prepare()\n  Task<Void, any Error> {\n    try await run()\n  }\n}",
                "func f() {\n  prepare()\n  Task(operation: {\n    try await run()\n  })\n}",
                "func perform(_ action: () -> Void) {}\n\nfunc f() {\n  perform { Task { try await run() } }\n}",
                "func take(action: () -> Void, other: () -> Int) {}\n\nfunc f() {\n  take(action: { Task { try await run() } }, other: { 1 })\n}",
                "struct Box {\n  init(action: () -> Void) {}\n}\n\nfunc f() {\n  Box(action: { Task { try await run() } })\n}",
                "struct Box {\n  init(_ action: () -> Void) {}\n}\n\nfunc f() {\n  Box { Task { try await run() } }\n}",
                "struct Box {}\n\nextension Box {\n  init(action: () -> Void) {}\n}\n\nfunc f() {\n  Box(action: { Task { try await run() } })\n}",
                "func make(_ body: () -> Void, label: () -> Void) {}\n\nfunc f() {\n  make { Task { try await run() } } label: {}\n}",
                "func make(_ body: () -> Void, label: () -> Void) {}\n\nfunc f() {\n  make {} label: { Task { try await run() } }\n}",
                "func make(_ body: () -> Void, @ViewBuilder label: () -> Int) {}\n\nfunc f() {\n  make { Task { try await run() } } label: { 1 }\n}",
                "enum Outer {\n  struct Inner {\n    init(action: () -> Void) {}\n  }\n}\n\nfunc f() {\n  Outer.Inner(action: { Task { try await run() } })\n}",
                "func f() {\n  prepare()\n  Task.detached(priority: .background) {\n    let data = try load()\n    use(data)\n  }\n}",
                "func f() {\n  switch mode {\n  case .on: Task { try await run() }\n  default: break\n  }\n}",
                "func f() {\n  prepare()\n  Task {\n    for try await line in lines { use(line) }\n  }\n}",
                "func f() {\n  prepare()\n  Task {\n    do {\n      try await run()\n    } catch let error as CancellationError {\n      log(error)\n    }\n  }\n}",
                "func f() {\n  prepare()\n  Task {\n    do {\n      try await run()\n    } catch {\n      try await recover(error)\n    }\n  }\n}",
                "func f() {\n  prepare()\n  Task {\n    try await run()\n    do {\n      log()\n    } catch {\n      log(error)\n    }\n  }\n}",
                "func f() {\n  let action: () -> Void = { Task { try await run() } }\n  action()\n}",
                "struct Row {\n  var onTap: (@MainActor () -> ())? = { Task { try await run() } }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct PrivateSwiftUiState;

impl Norm for PrivateSwiftUiState {
    norm_meta! {
        id: "private-swiftui-state",
        group: Safety,
        description: "Make `@State` and `@StateObject` properties `private`",
        known_problems: &[
            "Code in another file that reads or writes the property, or calls the memberwise initializer, stops compiling once the property is private, so the fix is unsafe.",
        ],
        source: Community,
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            if decl.kind != DeclKind::Var
                || decl.context != Context::TypeBody
                || decl.is_static()
                || decl.has_modifier("private")
                || decl.has_modifier("fileprivate")
            {
                continue;
            }
            let Some(attribute) = decl.attributes.iter().find(|a| matches!(a.name.as_str(), "@State" | "@StateObject"))
            else {
                continue;
            };
            let Some(token) = decl.name_token else { continue };
            #[expect(
                clippy::disallowed_methods,
                reason = "public, internal and package, alone or with `(set)`, are Swift's access-level modifiers"
            )]
            let has_access = decl.modifiers.iter().any(|m| {
                m.starts_with("public") || m.starts_with("internal") || m.starts_with("package") || m == "open"
            });
            // A private stored property makes the memberwise init private.
            let memberwise = decl.parent.is_some_and(|owner| {
                let owner = &file.decls[owner];
                #[expect(clippy::disallowed_methods, reason = "`#if` opens Swift's conditional compilation block")]
                let conditional = owner.body.is_some_and(|(open, close)| {
                    file.text[file.tokens[open].start()..file.tokens[close].end()].contains("#if")
                });
                owner.kind == DeclKind::Struct
                    && (conditional || !owner.children.iter().any(|&child| file.decls[child].kind == DeclKind::Init))
            });
            let fix = if has_access || memberwise {
                Vec::new()
            } else {
                let keyword = file.tokens[decl.keyword].start();
                vec![Edit { start: keyword, end: keyword, text: "private ".to_string() }]
            };
            let token = &file.tokens[token];
            reporter.report_with_fix(
                token.start(),
                token.end(),
                format!(
                    "Write `{} private {} {}`; only the view that owns this state should set it.",
                    file.token_text(attribute.first),
                    file.token_text(decl.keyword),
                    token.text(&file.text)
                ),
                fix,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct V: View {\n  @State private var count = 0\n}",
                "struct V: View {\n  @StateObject fileprivate var model = Model()\n}",
                "struct V: View {\n  @Binding var count: Int\n}",
                "struct V: View {\n  @State private(set) var count = 0\n}",
            ]),
            invalid: strings(&[
                "struct V: View {\n  @State var count = 0\n}",
                "struct V: View {\n  @StateObject var model = Model()\n}",
            ]),
            fixed: vec![
                (
                    "struct V: View {\n  @State var count = 0\n  @StateObject\n  var model = Model()\n  init() {}\n}\n"
                        .to_string(),
                    "struct V: View {\n  @State private var count = 0\n  @StateObject\n  private var model = Model()\n  init() {}\n}\n"
                        .to_string(),
                ),
                (
                    "struct V: View {\n  @State var count = 0\n}\n".to_string(),
                    "struct V: View {\n  @State var count = 0\n}\n".to_string(),
                ),
                (
                    "struct V {\n  @State var count = 0\n  #if DEBUG\n  init(count: Int) { self.count = count }\n  #endif\n}\n"
                        .to_string(),
                    "struct V {\n  @State var count = 0\n  #if DEBUG\n  init(count: Int) { self.count = count }\n  #endif\n}\n"
                        .to_string(),
                ),
            ],
            path: None,
        }
    }
}

fn attribute_token(file: &SourceFile, declaration: usize, name: &str) -> Option<usize> {
    let syntax = &file.syntax;
    syntax
        .children(declaration)
        .iter()
        .filter(|&part| syntax.kind(part) == NodeKind::Attribute)
        .find_map(|part| file.code_of(part).first().copied().filter(|&token| file.code_text(token) == name))
        .map(|token| token as usize)
}

#[expect(clippy::disallowed_methods, reason = "`.init` spells the initializer of the type before it")]
fn initialized_type(file: &SourceFile, binding: usize) -> Option<String> {
    let syntax = &file.syntax;
    let parts = syntax.children(binding);
    let initializer = parts.iter().find(|&part| syntax.kind(part) == NodeKind::InitializerClause)?;
    let [call] = syntax.children(initializer).exact()?;
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let callee = node_text(file, syntax.children(call).first()?).trim();
    match callee.strip_suffix(".init") {
        Some("") => parts
            .iter()
            .find(|&part| syntax.kind(part) == NodeKind::TypeAnnotation)
            .map(|annotation| node_text(file, annotation).trim().trim_start_matches(':').trim().to_string()),
        owner => Some(owner.unwrap_or(callee).to_string()),
    }
}

pub(super) struct ObservedObjectInitialValue;

impl Norm for ObservedObjectInitialValue {
    norm_meta! {
        id: "observed-object-initial-value",
        group: Safety,
        description: "Use `@StateObject` for an `@ObservedObject` property that creates its object with `Type(...)`; the view makes a new object each time it is rebuilt and the state is lost; the fix is unsafe because the view becomes the owner",
        references: &["https://developer.apple.com/documentation/swiftui/observedobject"],
        source: Community,
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let variables =
            syntax.of_kind(NodeKind::Decl(PortKind::Var)).chain(syntax.of_kind(NodeKind::Decl(PortKind::Let)));
        for declaration in variables {
            let Some(attribute) = attribute_token(file, declaration, "@ObservedObject") else { continue };
            let parts = syntax.children(declaration);
            let bindings = parts.iter().filter(|&part| syntax.kind(part) == NodeKind::PatternBinding);
            let binding_count = bindings.clone().count();
            let mut types: Vec<_> = bindings.filter_map(|binding| initialized_type(file, binding)).collect();
            if let Some(index) = reporter.index {
                // KnownType searches the run's type table independently of the file's module.
                types.retain(|written| index.answers(&Query::KnownType(written.clone()), 0));
            } else if binding_count > 1 && types.len() == binding_count {
                reporter.deferred = true;
            }
            let all_fresh = types.len() == binding_count && (binding_count == 1 || reporter.index.is_some());
            let token = &file.tokens[attribute];
            for (position, written) in types.into_iter().enumerate() {
                let fix = if position == 0 && all_fresh {
                    vec![Edit { start: token.start(), end: token.end(), text: "@StateObject".to_string() }]
                } else {
                    Vec::new()
                };
                reporter.report_with_fix(
                    token.start(),
                    token.end(),
                    format!(
                        "Use `@StateObject`; `@ObservedObject` does not keep the `{written}` this makes, so every rebuild of the view makes a new one and its state is lost."
                    ),
                    fix,
                );
                if reporter.index.is_none() {
                    reporter.unless(Query::Not(Box::new(Query::KnownType(written))));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct V: View {\n  @StateObject private var model = Model()\n}",
                "struct V: View {\n  @ObservedObject var model: Model\n}",
                "struct V: View {\n  @ObservedObject var model = AppEnvironment.current\n}",
                "struct V: View {\n  @ObservedObject var model = shared\n}",
                "struct V: View {\n  @State private var model = Model()\n}",
                "struct V: View {\n  var model = Model()\n}",
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject var model = Model.current\n}",
                "struct V: View {\n  @ObservedObject var model = makeModel()\n}",
                "struct V: View {\n  @ObservedObject var model = Container.shared.resolve()\n}",
            ]),
            invalid: strings(&[
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject var model = Model()\n}",
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject private var model = Model(id: 1)\n}",
                "enum Feature {\n  final class Model: ObservableObject {}\n}\n\nstruct V: View {\n  @ObservedObject var model = Feature.Model()\n}",
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject var model = Model.init()\n}",
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject var model: Model = .init()\n}",
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject\n  var model = Model()\n}",
            ]),
            fixed: vec![
                (
                    "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject var model = Model()\n}\n"
                        .to_string(),
                    "final class Model: ObservableObject {}\n\nstruct V: View {\n  @StateObject var model = Model()\n}\n"
                        .to_string(),
                ),
                (
                    "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject\n  private var model = Model(id: 1)\n}\n"
                        .to_string(),
                    "final class Model: ObservableObject {}\n\nstruct V: View {\n  @StateObject\n  private var model = Model(id: 1)\n}\n"
                        .to_string(),
                ),
                (
                    "final class Model: ObservableObject {}\n\nstruct V: View {\n  @ObservedObject var a = Model(), b = Model()\n}\n"
                        .to_string(),
                    "final class Model: ObservableObject {}\n\nstruct V: View {\n  @StateObject var a = Model(), b = Model()\n}\n"
                        .to_string(),
                ),
            ],
            path: None,
        }
    }
}

fn single_task(file: &SourceFile, closure: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let statements: Vec<usize> =
        syntax.children(closure).iter().filter(|&part| syntax.kind(part) != NodeKind::ClosureSignature).collect();
    let [call] = statements[..] else { return None };
    let parts = syntax.children(call);
    let (callee, last) = (parts.first()?, parts.last()?);
    (syntax.kind(call) == NodeKind::FunctionCallExpr
        && syntax.kind(callee) == NodeKind::DeclReferenceExpr
        && node_text(file, callee).trim() == "Task"
        && syntax.kind(last) == NodeKind::ClosureExpr)
        .then_some(call)
}

fn appear_closure(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    let (callee, last) = (parts.first()?, parts.last()?);
    if node_text(file, callee).rsplit('.').next()?.trim() != "onAppear" {
        return None;
    }
    match syntax.kind(last) {
        NodeKind::ClosureExpr => Some(last),
        NodeKind::ArgumentList => {
            let [argument] = syntax.children(last).exact()?;
            let [value] = syntax.children(argument).exact()?;
            (syntax.kind(argument) == NodeKind::LabeledExpr && syntax.kind(value) == NodeKind::ClosureExpr)
                .then_some(value)
        }
        _ => None,
    }
}

pub(super) struct OnAppearTask;

impl Norm for OnAppearTask {
    norm_meta! {
        id: "onappear-task",
        group: Safety,
        description: "Use `.task { ... }` instead of `.onAppear { Task { ... } }`; SwiftUI cancels the work of `.task` when the view goes away, and the `Task` keeps running; the fix is unsafe because the work becomes cancellable",
        references: &["https://developer.apple.com/documentation/swiftui/view/task(name:priority:file:line:_:)"],
        source: Community,
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("onAppear") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(closure) = appear_closure(file, call) else { continue };
            let Some(task) = single_task(file, closure) else { continue };
            let start = syntax.nodes[task].start as usize;
            if file.bindings().hides("Task", start) {
                continue;
            }
            let Some(body) = syntax.children(task).last() else { continue };
            let Some(&name) = syntax.children(call).first().and_then(|callee| file.code_of(callee).last()) else {
                continue;
            };
            let (outer_start, outer_end) = node_range(file, closure);
            let (body_start, body_end) = node_range(file, body);
            let plain = syntax.children(call).len() == 2
                && node_range(file, call).1 == outer_end
                && syntax.children(task).len() == 2
                && !syntax.children(closure).iter().any(|part| syntax.kind(part) == NodeKind::ClosureSignature)
                && !syntax.children(body).iter().any(|part| syntax.kind(part) == NodeKind::ClosureSignature)
                && !leaks_error(file, body)
                && !has_comment_between(file, outer_start, body_start)
                && !has_comment_between(file, body_end, outer_end);
            let fix = if plain {
                let inner = &file.text[body_start + 1..body_end - 1];
                let name_start = file.code_token(name).start();
                let indent_to = |offset: usize| {
                    let line = file.line_start(offset);
                    file.text[line..offset].chars().all(|c| c == ' ' || c == '\t').then_some(offset - line)
                };
                let name_line = file.line_start(name_start);
                let base = file.text[name_line..].chars().take_while(|&c| c == ' ' || c == '\t').count();
                let shift = indent_to(start).map_or(0, |task_indent| task_indent.saturating_sub(base));
                let inner = inner
                    .split('\n')
                    .enumerate()
                    .map(|(at, line)| {
                        let strip = if at == 0 {
                            0
                        } else {
                            line.chars().take(shift).take_while(|&c| c == ' ' || c == '\t').count()
                        };
                        &line[strip..]
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                vec![Edit { start: name_start, end: outer_end, text: format!("task {{{inner}}}") }]
            } else {
                Vec::new()
            };
            reporter.report_with_fix(
                start,
                start + "Task".len(),
                "Use `.task { ... }` instead; SwiftUI cancels it when the view goes away, and a `Task` inside `.onAppear` keeps running.",
                fix,
            );
            reporter.unless(Query::Global("Task".to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct V: View {\n  var body: some View {\n    Text(\"\").task { await load() }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { load() }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear {\n      prepare()\n      Task { await load() }\n    }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { let task = Task { await load() } }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onDisappear { Task { await load() } }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { Task.detached { await load() } }\n  }\n}",
                "struct Task {\n  init(_ work: () -> Void) {}\n}\n\nstruct V: View {\n  var body: some View {\n    Text(\"\").onAppear { Task { load() } }\n  }\n}",
            ]),
            invalid: strings(&[
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { Task { await load() } }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear {\n      Task {\n        await load()\n      }\n    }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear(perform: { Task { await load() } })\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { Task(priority: .background) { await load() } }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { Task { [weak model] in await model?.load() } }\n  }\n}",
                "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { Task { try await load() } }\n  }\n}",
            ]),
            fixed: vec![
                (
                    "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear { Task { await load() } }\n  }\n}\n".to_string(),
                    "struct V: View {\n  var body: some View {\n    Text(\"\").task { await load() }\n  }\n}\n".to_string(),
                ),
                (
                    "struct V: View {\n  var body: some View {\n    Text(\"\")\n      .onAppear {\n        Task {\n          await load()\n        }\n      }\n  }\n}\n".to_string(),
                    "struct V: View {\n  var body: some View {\n    Text(\"\")\n      .task {\n        await load()\n      }\n  }\n}\n".to_string(),
                ),
                (
                    "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear(perform: { Task { await load() } })\n  }\n}\n".to_string(),
                    "struct V: View {\n  var body: some View {\n    Text(\"\").onAppear(perform: { Task { await load() } })\n  }\n}\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

fn is_string_receiver(file: &SourceFile, node: usize) -> bool {
    let types = file.types();
    types.node_type(node).is_some_and(|ty| ty.name() == "String")
        || matches!(types.nominal(node), Some("String" | "Substring"))
}

fn string_count_in(file: &SourceFile, expr: usize) -> Option<usize> {
    let syntax = &file.syntax;
    match syntax.kind(expr) {
        NodeKind::MemberAccessExpr => {
            let parts = syntax.children(expr);
            let base = parts.first()?;
            let member = node_text(file, expr).rsplit('.').next()?.trim();
            if member != "count" {
                return None;
            }
            if syntax.kind(base) == NodeKind::MemberAccessExpr {
                let view = node_text(file, base).rsplit('.').next().unwrap_or_default().trim();
                if matches!(view, "utf16" | "utf8" | "unicodeScalars") {
                    return None;
                }
            }
            is_string_receiver(file, base).then_some(expr)
        }
        NodeKind::TupleExpr | NodeKind::SequenceExpr | NodeKind::LabeledExpr | NodeKind::ArgumentList => {
            syntax.children(expr).into_iter().find_map(|child| string_count_in(file, child))
        }
        NodeKind::FunctionCallExpr => {
            let parts = syntax.children(expr);
            let callee = parts.first()?;
            let clamps = syntax.kind(callee) == NodeKind::DeclReferenceExpr
                && matches!(node_text(file, callee).trim(), "max" | "min" | "Swift.max" | "Swift.min");
            if !clamps {
                return None;
            }
            parts.iter().skip(1).find_map(|part| string_count_in(file, part))
        }
        _ => None,
    }
}

pub(super) struct NsRangeStringCount;

impl Norm for NsRangeStringCount {
    norm_meta! {
        id: "nsrange-string-count",
        file_local: true,
        group: Safety,
        description: "Use `.utf16.count`, `(text as NSString).length`, or `NSRange(range, in: text)` instead of `String.count` for `NSRange` / `CFRange` offsets, which are measured in UTF-16 code units rather than grapheme clusters",
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(callee) = parts.first() else { continue };
            let name = node_text(file, callee).rsplit('.').next().unwrap_or_default().trim();
            if !matches!(name, "NSRange" | "NSMakeRange" | "CFRangeMake") {
                continue;
            }
            let Some(list) = parts.iter().find(|&child| syntax.kind(child) == NodeKind::ArgumentList) else {
                continue;
            };
            for argument in
                syntax.children(list).into_iter().filter(|&child| syntax.kind(child) == NodeKind::LabeledExpr)
            {
                let Some(value) = syntax.children(argument).last() else { continue };
                if name == "NSRange" {
                    let arg_node = syntax.nodes[argument];
                    let val_node = syntax.nodes[value];
                    if arg_node.start == val_node.start {
                        continue;
                    }
                    let label = file.text[arg_node.start as usize..val_node.start as usize]
                        .split(':')
                        .next()
                        .unwrap_or_default()
                        .trim();
                    if !matches!(label, "location" | "length") {
                        continue;
                    }
                }
                if let Some(bad) = string_count_in(file, value) {
                    let node = syntax.nodes[bad];
                    reporter.report(
                        node.start as usize,
                        node.end as usize,
                        "Use `.utf16.count` (or `(text as NSString).length` / `NSRange(range, in: text)`) instead of `String.count`; `NSRange` and `CFRange` use UTF-16 code units.",
                    );
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(_ text: String) -> NSRange {\n  NSRange(location: 0, length: text.utf16.count)\n}",
                "func f(_ text: String) -> NSRange {\n  NSRange(location: 0, length: (text as NSString).length)\n}",
                "func f(_ text: String, _ range: Range<String.Index>) -> NSRange {\n  NSRange(range, in: text)\n}",
                "func f(_ units: [UInt16]) -> NSRange {\n  NSRange(location: 0, length: units.count)\n}",
                "func f(_ text: String) -> CFRange {\n  CFRangeMake(0, text.utf16.count)\n}",
                "func f(_ text: String) -> NSRange {\n  NSRange(location: 0, length: clamp(text.count))\n}",
            ]),
            invalid: strings(&[
                "func f(_ text: String) -> NSRange {\n  NSRange(location: 0, length: text.count)\n}",
                "func f(_ text: String) -> NSRange {\n  NSMakeRange(0, text.count)\n}",
                "func f(_ text: String) -> CFRange {\n  CFRangeMake(0, text.count)\n}",
                "func f() -> NSRange {\n  let greeting = \"hello\"\n  return NSRange(location: 0, length: greeting.count)\n}",
                "func f(_ text: String) -> NSRange {\n  NSRange(location: 0, length: max(0, text.count - 1))\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum GStateKind {
    CGContext,
    NSGraphicsContext,
    Lock,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GStateOp {
    Save(GStateKind),
    Restore(GStateKind),
}

fn gstate_call(file: &SourceFile, call: usize) -> Option<(GStateOp, &str)> {
    let syntax = &file.syntax;
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let callee = syntax.children(call).first()?;
    if syntax.kind(callee) != NodeKind::MemberAccessExpr {
        return None;
    }
    let text = node_text(file, callee);
    let (receiver_raw, method) = text.rsplit_once('.')?;
    let op = match method.trim() {
        "saveGState" => GStateOp::Save(GStateKind::CGContext),
        "restoreGState" => GStateOp::Restore(GStateKind::CGContext),
        "saveGraphicsState" => GStateOp::Save(GStateKind::NSGraphicsContext),
        "restoreGraphicsState" => GStateOp::Restore(GStateKind::NSGraphicsContext),
        "lock" => GStateOp::Save(GStateKind::Lock),
        "unlock" => GStateOp::Restore(GStateKind::Lock),
        _ => return None,
    };
    let list = syntax.children(call).into_iter().find(|&c| syntax.kind(c) == NodeKind::ArgumentList);
    if !matches!(op, GStateOp::Restore(GStateKind::Lock))
        && list.is_some_and(|l| syntax.children(l).into_iter().any(|c| syntax.kind(c) == NodeKind::LabeledExpr))
    {
        return None;
    }
    let receiver = receiver_raw.trim().trim_end_matches(['?', '!']).trim();
    #[expect(clippy::disallowed_methods, reason = "explicit `self.` refers to the same member receiver in Swift")]
    let receiver = receiver.strip_prefix("self.").unwrap_or(receiver).trim();
    Some((op, receiver))
}

fn is_nested_scope_boundary(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::ClosureExpr
            | NodeKind::Decl(
                PortKind::Func
                    | PortKind::Init
                    | PortKind::Deinit
                    | PortKind::Subscript
                    | PortKind::Class
                    | PortKind::Struct
                    | PortKind::Enum
                    | PortKind::Actor
                    | PortKind::Protocol
                    | PortKind::Extension
            )
    )
}

fn same_fn_scope(file: &SourceFile, node: usize, root: usize) -> bool {
    let syntax = &file.syntax;
    !syntax
        .ancestors(node)
        .take_while(|&ancestor| ancestor != root)
        .any(|ancestor| is_nested_scope_boundary(syntax.kind(ancestor)))
}

fn block_has_restore_before(file: &SourceFile, block: usize, kind: GStateKind, receiver: &str, before: u32) -> bool {
    let syntax = &file.syntax;
    syntax.descendants(block).any(|node| {
        syntax.nodes[node].end <= before
            && same_fn_scope(file, node, block)
            && matches!(gstate_call(file, node), Some((GStateOp::Restore(k), r)) if k == kind && r == receiver)
    })
}

fn is_direct_restore_stmt(file: &SourceFile, stmt: usize, kind: GStateKind, receiver: &str) -> bool {
    let syntax = &file.syntax;
    matches!(gstate_call(file, stmt), Some((GStateOp::Restore(k), r)) if k == kind && r == receiver)
        || (syntax.kind(stmt) == NodeKind::DeferStmt
            && syntax.descendants(stmt).any(|node| {
                same_fn_scope(file, node, stmt)
                    && matches!(gstate_call(file, node), Some((GStateOp::Restore(k), r)) if k == kind && r == receiver)
            }))
}

fn is_loop_or_switch(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::ForStmt | NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::SwitchExpr)
}

fn exit_leaves_block(file: &SourceFile, exit: usize, block: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(exit) {
        NodeKind::ReturnStmt | NodeKind::ThrowStmt => true,
        NodeKind::BreakStmt | NodeKind::ContinueStmt => !syntax
            .ancestors(exit)
            .take_while(|&ancestor| ancestor != block)
            .any(|ancestor| is_loop_or_switch(syntax.kind(ancestor))),
        NodeKind::TryExpr => {
            let start = syntax.nodes[exit].start as usize;
            let rethrows = file.text.get(start..start + 3) == Some("try")
                && file.text[start + 3..].chars().next().is_some_and(char::is_whitespace);
            let mut in_catch = false;
            rethrows
                && !syntax.ancestors(exit).take_while(|&ancestor| ancestor != block).any(|ancestor| {
                    match syntax.kind(ancestor) {
                        NodeKind::CatchClause => {
                            in_catch = true;
                            false
                        }
                        NodeKind::DoStmt => {
                            let caught = !in_catch && catches_everything(file, ancestor);
                            in_catch = false;
                            caught
                        }
                        _ => false,
                    }
                })
        }
        _ => false,
    }
}

fn unguarded_early_exit(
    file: &SourceFile,
    block: usize,
    kind: GStateKind,
    receiver: &str,
    after: u32,
    before: u32,
) -> Option<usize> {
    let syntax = &file.syntax;
    for stmt in statements(file, block) {
        let range = syntax.nodes[stmt];
        if range.start < after || range.start >= before {
            continue;
        }
        if syntax.kind(stmt) == NodeKind::DeferStmt {
            continue;
        }
        for node in std::iter::once(stmt).chain(syntax.descendants(stmt)) {
            if !same_fn_scope(file, node, block) {
                continue;
            }
            if !exit_leaves_block(file, node, block) {
                continue;
            }
            // Skip exits inside a `defer` statement.
            if syntax.ancestors(node).take_while(|&a| a != block).any(|a| syntax.kind(a) == NodeKind::DeferStmt) {
                continue;
            }
            let exit_start = syntax.nodes[node].start;
            let enclosing_block = syntax
                .ancestors(node)
                .take_while(|&a| a != block)
                .find(|&a| syntax.kind(a) == NodeKind::CodeBlock)
                .unwrap_or(block);
            if enclosing_block != block && block_has_restore_before(file, enclosing_block, kind, receiver, exit_start) {
                continue;
            }
            return Some(node);
        }
    }
    None
}

fn check_paired_state(file: &SourceFile, reporter: &mut Reporter, accept: impl Fn(GStateKind) -> bool) {
    let syntax = &file.syntax;
    let mut scopes: Vec<usize> = Vec::new();
    for block in syntax.of_kind(NodeKind::CodeBlock) {
        if syntax
            .parent(block)
            .is_some_and(|parent| matches!(syntax.kind(parent), NodeKind::Decl(_) | NodeKind::ClosureExpr))
        {
            scopes.push(block);
        }
    }
    for closure in syntax.of_kind(NodeKind::ClosureExpr) {
        if !syntax.children(closure).into_iter().any(|c| syntax.kind(c) == NodeKind::CodeBlock) {
            scopes.push(closure);
        }
    }
    type GStateMap<'a> = std::collections::HashMap<(GStateKind, &'a str), Vec<usize>>;
    let mut per_scope: Vec<(usize, GStateMap<'_>, GStateMap<'_>)> = Vec::with_capacity(scopes.len());
    let mut has_restore_only_helper: HashSet<GStateKind> = HashSet::new();
    for scope in scopes {
        let mut saves: GStateMap<'_> = GStateMap::new();
        let mut restores: GStateMap<'_> = GStateMap::new();
        for call in syntax.of_kind_within(NodeKind::FunctionCallExpr, scope) {
            if !same_fn_scope(file, call, scope) {
                continue;
            }
            let Some((op, receiver)) = gstate_call(file, call) else { continue };
            match op {
                GStateOp::Save(kind) if accept(kind) => saves.entry((kind, receiver)).or_default().push(call),
                GStateOp::Restore(kind) if accept(kind) => restores.entry((kind, receiver)).or_default().push(call),
                _ => {}
            }
        }
        if saves.is_empty() {
            for &(kind, _) in restores.keys() {
                has_restore_only_helper.insert(kind);
            }
        } else {
            per_scope.push((scope, saves, restores));
        }
    }
    for (scope, saves, restores) in per_scope {
        for ((kind, receiver), save_calls) in &saves {
            let restore_calls = restores.get(&(*kind, *receiver)).map_or(&[][..], Vec::as_slice);
            let (save_name, restore_name) = match kind {
                GStateKind::CGContext => ("saveGState()", "restoreGState()"),
                GStateKind::NSGraphicsContext => ("saveGraphicsState()", "restoreGraphicsState()"),
                GStateKind::Lock => ("lock()", "unlock()"),
            };
            if save_calls.len() > restore_calls.len() {
                if save_calls.len() == 1 && restore_calls.is_empty() && has_restore_only_helper.contains(kind) {
                    continue;
                }
                if let Some(&call) = save_calls.last() {
                    let lock = lock_receiver(file, call, *kind);
                    if matches!(lock, LockReceiver::Unknown) {
                        continue;
                    }
                    let (start, end) = node_range(file, call);
                    reporter.report(
                        start,
                        end,
                        format!("Pair `{save_name}` with a matching `{restore_name}` (prefer `defer {{ ... }}`)."),
                    );
                    unless_lock_lacks_unlock(file, lock, reporter);
                }
                continue;
            }
            for &save_call in save_calls {
                let Some(block) =
                    syntax.ancestors(save_call).find(|&a| syntax.kind(a) == NodeKind::CodeBlock || a == scope)
                else {
                    continue;
                };
                let save_end = syntax.nodes[save_call].end;
                let deferred_before = statements(file, block).into_iter().any(|stmt| {
                    syntax.kind(stmt) == NodeKind::DeferStmt
                        && syntax.nodes[stmt].end <= syntax.nodes[save_call].start
                        && is_direct_restore_stmt(file, stmt, *kind, receiver)
                });
                if deferred_before {
                    continue;
                }
                let guard_start = statements(file, block)
                    .into_iter()
                    .find(|&stmt| {
                        syntax.nodes[stmt].start >= save_end && is_direct_restore_stmt(file, stmt, *kind, receiver)
                    })
                    .map_or(syntax.nodes[block].end, |stmt| syntax.nodes[stmt].start);
                if let Some(exit) = unguarded_early_exit(file, block, *kind, receiver, save_end, guard_start) {
                    let lock = lock_receiver(file, save_call, *kind);
                    if matches!(lock, LockReceiver::Unknown) {
                        continue;
                    }
                    let (start, end) = node_range(file, exit);
                    reporter.report(
                        start,
                        end,
                        format!(
                            "Early exit skips `{restore_name}` after `{save_name}`; use `defer` or restore before exiting."
                        ),
                    );
                    unless_lock_lacks_unlock(file, lock, reporter);
                }
            }
        }
    }
}

enum LockReceiver {
    NotALock,
    Unknown,
    Typed(String),
}

fn lock_receiver(file: &SourceFile, call: usize, kind: GStateKind) -> LockReceiver {
    if kind != GStateKind::Lock {
        return LockReceiver::NotALock;
    }
    match receiver_type(file, call) {
        Some(ty) => LockReceiver::Typed(ty),
        None => LockReceiver::Unknown,
    }
}

fn unless_lock_lacks_unlock(file: &SourceFile, receiver: LockReceiver, reporter: &mut Reporter) {
    let LockReceiver::Typed(ty) = receiver else { return };
    let returned_by_a_function = Query::Not(Box::new(Query::Either(
        Box::new(Query::Not(Box::new(Query::Global(ty.clone())))),
        Box::new(Query::DeclaresType(ty.clone())),
    )));
    reporter.unless(returned_by_a_function);
    let mut same_file = file.decls.iter().filter(|decl| decl.name.as_deref() == Some(ty.as_str())).peekable();
    if same_file.peek().is_none() {
        let declared_without_unlock = Query::Not(Box::new(Query::Either(
            Box::new(Query::Not(Box::new(Query::DeclaresType(ty.clone())))),
            Box::new(Query::HasMember(ty, "unlock".to_string())),
        )));
        reporter.unless(declared_without_unlock);
        return;
    }
    let without_superclass = same_file.any(|decl| match decl.kind {
        DeclKind::Struct | DeclKind::Enum | DeclKind::Actor => true,
        DeclKind::Class => decl.inherits.is_none(),
        _ => false,
    });
    if without_superclass {
        reporter.unless(Query::Not(Box::new(Query::HasMember(ty, "unlock".to_string()))));
    }
}

#[expect(clippy::disallowed_methods, reason = "`self.` is member access on the enclosing instance")]
pub(super) fn receiver_type(file: &SourceFile, call: usize) -> Option<String> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let mut base = syntax.children(callee).first()?;
    while matches!(syntax.kind(base), NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr) {
        base = syntax.children(base).first()?;
    }
    if syntax.kind(base) == NodeKind::DeclReferenceExpr {
        return super::types::Types::of(file).nominal(base).map(str::to_string);
    }
    let member = node_text(file, base).trim().strip_prefix("self.")?;
    let declared = self_member(file, syntax.nodes[base].start as usize, member)?;
    super::types::Types::of(file).declared_nominal(declared, member).map(str::to_string)
}

pub(super) fn self_member(file: &SourceFile, at: usize, member: &str) -> Option<usize> {
    member_of_type(file, enclosing_type(file, at)?, member)
}

pub(super) fn enclosing_type(file: &SourceFile, at: usize) -> Option<usize> {
    file.decls
        .iter()
        .enumerate()
        .filter(|(_, decl)| holds_members(decl.kind) && file.decl_start(decl) <= at && at < file.decl_end(decl))
        .min_by_key(|(_, decl)| file.decl_end(decl) - file.decl_start(decl))
        .map(|(index, _)| index)
}

pub(super) fn member_of_type(file: &SourceFile, owner: usize, member: &str) -> Option<usize> {
    let name = super::qualified_name(file, owner);
    file.decls.iter().position(|decl| {
        decl.context == Context::TypeBody
            && decl.name.as_deref() == Some(member)
            && decl.parent.is_some_and(|parent| {
                parent == owner || holds_members(file.decls[parent].kind) && super::qualified_name(file, parent) == name
            })
    })
}

fn holds_members(kind: DeclKind) -> bool {
    matches!(
        kind,
        DeclKind::Struct
            | DeclKind::Class
            | DeclKind::Enum
            | DeclKind::Actor
            | DeclKind::Extension
            | DeclKind::Protocol
    )
}

pub(super) struct BalancedGState;

impl Norm for BalancedGState {
    norm_meta! {
        id: "balanced-gstate",
        file_local: true,
        group: Safety,
        description: "Balance `saveGState()` / `restoreGState()` (and `saveGraphicsState()` / `restoreGraphicsState()`) and guard early exits with `defer`",
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("saveGState")
            && !file.text.contains("restoreGState")
            && !file.text.contains("saveGraphicsState")
            && !file.text.contains("restoreGraphicsState")
        {
            return Ok(());
        }
        check_paired_state(file, reporter, |k| matches!(k, GStateKind::CGContext | GStateKind::NSGraphicsContext));
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  defer { context.restoreGState() }\n  if isEmpty { return }\n  drawRect(context)\n}",
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  drawRect(context)\n  context.restoreGState()\n}",
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  if isEmpty {\n    context.restoreGState()\n    return\n  }\n  drawRect(context)\n  context.restoreGState()\n}",
                "func draw(_ context: CGContext?) {\n  context?.saveGState()\n  defer { context?.restoreGState() }\n  if isEmpty { return }\n}",
                "func draw(_ context: CGContext, _ items: [Int]) {\n  context.saveGState()\n  for item in items {\n    if item == 0 { continue }\n    drawItem(context, item)\n  }\n  items.forEach { if $0 == 0 { return } }\n  context.restoreGState()\n}",
                "func draw() {\n  NSGraphicsContext.saveGraphicsState()\n  defer { NSGraphicsContext.restoreGraphicsState() }\n  if isEmpty { return }\n}",
                "func draw(_ context: CGContext) {\n  defer { context.restoreGState() }\n  context.saveGState()\n  if isEmpty { return }\n  drawRect(context)\n}",
                "enum GraphicsContext {\n  static func begin() {\n    NSGraphicsContext.saveGraphicsState()\n  }\n  static func end() {\n    NSGraphicsContext.restoreGraphicsState()\n  }\n}",
            ]),
            invalid: strings(&[
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  drawRect(context)\n}",
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  context.saveGState()\n  drawRect(context)\n  context.restoreGState()\n}",
                "func draw(_ a: CGContext, _ b: CGContext) {\n  a.saveGState()\n  b.restoreGState()\n}",
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  if isEmpty { return }\n  drawRect(context)\n  context.restoreGState()\n}",
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  if isEmpty { return }\n  defer { context.restoreGState() }\n  drawRect(context)\n}",
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  if a {\n    context.restoreGState()\n    return\n  }\n  if b { return }\n  context.restoreGState()\n}",
                "func draw(_ context: CGContext) {\n  context.saveGState()\n  guard let color else { return }\n  drawRect(context, color)\n  context.restoreGState()\n}",
                "func draw(_ context: CGContext) throws {\n  context.saveGState()\n  if invalid { throw DrawError.bad }\n  context.restoreGState()\n}",
                "func draw(_ context: CGContext, _ items: [Int]) {\n  for item in items {\n    context.saveGState()\n    if item == 0 { continue }\n    context.restoreGState()\n  }\n}",
                "func draw() {\n  NSGraphicsContext.saveGraphicsState()\n  if isEmpty { return }\n  NSGraphicsContext.restoreGraphicsState()\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn is_small_int_literal(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::IntegerLiteralExpr => true,
        NodeKind::PrefixOperatorExpr => {
            syntax.children(node).last().is_some_and(|child| syntax.kind(child) == NodeKind::IntegerLiteralExpr)
        }
        _ => false,
    }
}

fn is_start_index_expr(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    syntax.kind(node) == NodeKind::MemberAccessExpr
        && node_text(file, node).rsplit('.').next().is_some_and(|member| member.trim() == "startIndex")
}

pub(super) fn inside_loop_in_same_scope(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    let mut below = node;
    for ancestor in syntax.ancestors(node) {
        let kind = syntax.kind(ancestor);
        if matches!(kind, NodeKind::WhileStmt | NodeKind::RepeatStmt) {
            return true;
        }
        if kind == NodeKind::ForStmt && !is_iterated_sequence(file, ancestor, below) {
            return true;
        }
        if kind == NodeKind::ClosureExpr && iterates_its_closure(file, ancestor) {
            return true;
        }
        if is_nested_scope_boundary(kind) {
            return false;
        }
        below = ancestor;
    }
    false
}

pub(super) fn is_iterated_sequence(file: &SourceFile, statement: usize, child: usize) -> bool {
    let syntax = &file.syntax;
    let Some(&keyword) = file.code_of(statement).iter().find(|&&token| file.code_text(token) == "in") else {
        return false;
    };
    let after = file.code_token(keyword).end();
    syntax.children(statement).into_iter().find(|&part| syntax.nodes[part].start as usize >= after) == Some(child)
}

fn iterates_its_closure(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let mut call = syntax.parent(closure);
    while let Some(node) =
        call.filter(|&node| matches!(syntax.kind(node), NodeKind::LabeledExpr | NodeKind::ArgumentList))
    {
        call = syntax.parent(node);
    }
    let Some(call) = call.filter(|&node| syntax.kind(node) == NodeKind::FunctionCallExpr) else { return false };
    let Some(callee) = syntax.children(call).first() else { return false };
    if syntax.kind(callee) != NodeKind::MemberAccessExpr {
        return false;
    }
    let Some(method) = file.code_of(callee).last().map(|&name| file.code_text(name)) else { return false };
    if method == "forEach" {
        return true;
    }
    if !matches!(method, "map" | "compactMap" | "flatMap" | "filter" | "reduce") {
        return false;
    }
    let Some(base) = syntax.children(callee).first() else { return false };
    super::types::Types::of(file).nominal(base).is_some_and(|name| {
        matches!(name, "Array" | "ArraySlice" | "ContiguousArray" | "Set" | "Dictionary" | "String" | "Substring")
    })
}

pub(super) struct StringIndexOffsetInLoop;

impl Norm for StringIndexOffsetInLoop {
    norm_meta! {
        id: "string-index-offset-in-loop",
        file_local: true,
        group: Safety,
        description: "Avoid calling `String.index(startIndex, offsetBy:)` inside a loop, which turns iteration into O(n^2); advance an index with `index(after:)` or iterate over characters/code units",
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("offsetBy") || !file.text.contains("startIndex") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(callee) = parts.first() else { continue };
            if syntax.kind(callee) != NodeKind::MemberAccessExpr {
                continue;
            }
            if node_text(file, callee).rsplit('.').next().map(str::trim) != Some("index") {
                continue;
            }
            let Some(receiver) = syntax.children(callee).first() else { continue };
            let Some(list) = parts.iter().find(|&c| syntax.kind(c) == NodeKind::ArgumentList) else { continue };
            let args: Vec<usize> =
                syntax.children(list).into_iter().filter(|&c| syntax.kind(c) == NodeKind::LabeledExpr).collect();
            if args.len() < 2 {
                continue;
            }
            let Some(first_val) = syntax.children(args[0]).last() else { continue };
            if !is_start_index_expr(file, first_val) {
                continue;
            }
            let Some(second_val) = syntax.children(args[1]).last() else { continue };
            let arg_node = syntax.nodes[args[1]];
            let val_node = syntax.nodes[second_val];
            if arg_node.start == val_node.start {
                continue;
            }
            let label = file.text[arg_node.start as usize..val_node.start as usize]
                .split(':')
                .next()
                .unwrap_or_default()
                .trim();
            if label != "offsetBy" || is_small_int_literal(file, second_val) {
                continue;
            }
            if !inside_loop_in_same_scope(file, call) {
                continue;
            }
            if !is_string_receiver(file, receiver) {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(
                start,
                end,
                "`String.index(_:offsetBy:)` is O(n); calling it from `startIndex` inside a loop makes the loop O(n^2). Advance an index incrementally or iterate over characters/views instead.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func scan(_ text: String) {\n  var idx = text.startIndex\n  while idx < text.endIndex {\n    use(text[idx])\n    idx = text.index(after: idx)\n  }\n}",
                "func scan(_ text: String) {\n  for ch in text {\n    use(ch)\n  }\n}",
                "func scan(_ text: String) {\n  for _ in 0..<10 {\n    let second = text.index(text.startIndex, offsetBy: 1)\n    use(second)\n  }\n}",
                "func scan(_ text: String, _ idx: String.Index) {\n  for i in 0..<10 {\n    let next = text.index(idx, offsetBy: i)\n    use(next)\n  }\n}",
                "func scan(_ text: String, _ n: Int) {\n  for _ in 0..<10 {\n    let deferred = { text.index(text.startIndex, offsetBy: n) }\n    register(deferred)\n  }\n}",
                "func scan(_ bytes: [UInt8]) {\n  for i in 0..<bytes.count {\n    let idx = bytes.index(bytes.startIndex, offsetBy: i)\n    use(bytes[idx])\n  }\n}",
                "func scan(_ data: Data) {\n  for i in 0..<data.count {\n    let idx = data.index(data.startIndex, offsetBy: i)\n    use(data[idx])\n  }\n}",
                "func single(_ text: String, _ offset: Int) {\n  let idx = text.index(text.startIndex, offsetBy: offset)\n  use(idx)\n}",
                "func tail(_ text: String, _ k: Int) {\n  for c in text[text.index(text.startIndex, offsetBy: k)...] {\n    use(c)\n  }\n}",
            ]),
            invalid: strings(&[
                "func scan(_ text: String) {\n  for i in 0..<text.count {\n    let idx = text.index(text.startIndex, offsetBy: i)\n    use(text[idx])\n  }\n}",
                "func scan(_ text: Substring, _ offsets: [Int]) {\n  for n in offsets {\n    let idx = text.index(text.startIndex, offsetBy: n, limitedBy: text.endIndex)\n    use(idx)\n  }\n}",
                "func scan() {\n  let text = \"hello\"\n  var i = 0\n  while i < 5 {\n    let idx = text.index(text.startIndex, offsetBy: i)\n    use(text[idx])\n    i += 1\n  }\n}",
                "func scan(_ text: String) {\n  var i = 0\n  repeat {\n    let idx = text.index(text.startIndex, offsetBy: i)\n    use(text[idx])\n    i += 1\n  } while i < text.count\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct LockWithoutDeferUnlock;

impl Norm for LockWithoutDeferUnlock {
    norm_meta! {
        id: "lock-without-defer-unlock",
        group: Safety,
        description: "Balance `lock()` / `unlock()` and guard early exits with `defer { lock.unlock() }` to avoid deadlocks",
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains(".lock(") {
            return Ok(());
        }
        check_paired_state(file, reporter, |k| k == GStateKind::Lock);
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func update(_ lock: NSLock) {\n  lock.lock()\n  defer { lock.unlock() }\n  if isEmpty { return }\n  mutate()\n}",
                "func update(_ lock: NSLock) {\n  lock.lock()\n  mutate()\n  lock.unlock()\n}",
                "func update(_ lock: NSLock) {\n  lock.lock()\n  if isEmpty {\n    lock.unlock()\n    return\n  }\n  mutate()\n  lock.unlock()\n}",
                "struct Wrapper {\n  let inner = NSLock()\n  func lock() { inner.lock() }\n  func unlock() { inner.unlock() }\n}",
                "final class Door {\n  func lock() {}\n}\nfunc close(_ door: Door) {\n  door.lock()\n}",
                "func update(_ lock: NSLock) throws {\n  lock.lock()\n  do { try load() } catch { report(error) }\n  lock.unlock()\n}",
                "final class Door {\n  func lock() {}\n}\nfunc close() {\n  let door = Door()\n  door.lock()\n}",
                "func makeDoor() -> Door { Door() }\nfunc close() {\n  let door = makeDoor()\n  door.lock()\n}",
                "func close() {\n  let door = doors.first\n  door.lock()\n}",
            ]),
            invalid: strings(&[
                "func update(_ lock: NSLock) {\n  lock.lock()\n  mutate()\n}",
                "func update(_ lock: NSLock) {\n  lock.lock()\n  if isEmpty { return }\n  mutate()\n  lock.unlock()\n}",
                "func update(_ lock: NSLock) throws {\n  lock.lock()\n  if invalid { throw UpdateError.bad }\n  mutate()\n  lock.unlock()\n}",
                "func update(_ lock: NSLock) throws {\n  lock.lock()\n  let value = try load()\n  store(value)\n  lock.unlock()\n}",
                "func update(_ lock: NSLock) throws {\n  lock.lock()\n  do { try load() }\n  lock.unlock()\n}",
                "func update(_ lock: NSLock) throws {\n  lock.lock()\n  do { try load() } catch is CancellationError {}\n  lock.unlock()\n}",
                "func update(_ lock: NSLock) throws {\n  lock.lock()\n  let value = try\tload()\n  lock.unlock()\n}",
                "class Base {\n  func lock() {}\n  func unlock() {}\n}\nclass Derived: Base {}\nfunc update(_ lock: Derived) {\n  lock.lock()\n}",
                "func update() {\n  let lock = NSLock()\n  lock.lock()\n  mutate()\n}",
                "final class Store {\n  let lock = NSLock()\n  func update(lock: Bool) {\n    self.lock.lock()\n    mutate()\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

use super::formatter_in_computed::FOUNDATION_FORMATTERS;
const LOCALIZED_STRING_FORMATTERS: [(&str, &[&str]); 2] =
    [("DateFormatter", &["from", "dateStyle", "timeStyle"]), ("NumberFormatter", &["from", "number"])];

fn argument_labels(file: &SourceFile, call: usize) -> Option<Vec<&str>> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    syntax
        .children(list)
        .into_iter()
        .map(|argument| {
            let [label, colon, ..] = code_slice(file, argument) else { return None };
            (file.code_text(*colon) == ":").then(|| bare(file.code_text(*label)))
        })
        .collect()
}

#[expect(clippy::disallowed_methods, reason = "`.init` after a type is Swift's explicit initializer call")]
fn without_init(written: &str) -> &str {
    written.strip_suffix("init").and_then(|head| head.trim_end().strip_suffix('.')).unwrap_or(written)
}

fn formatter_use(file: &SourceFile, call: usize, callee: usize) -> Option<(&'static str, String)> {
    let spelled: String = node_text(file, callee).chars().filter(|c| !c.is_whitespace()).collect();
    let written = without_init(&spelled);
    let (module, path) = match written.split_once('.') {
        Some(("Foundation", rest)) => (Some("Foundation"), rest),
        _ => (None, written),
    };
    if let Some(name) = FOUNDATION_FORMATTERS.into_iter().find(|&name| name == path) {
        return Some((
            module.unwrap_or(name),
            format!(
                "Hoist `{name}()` out of the loop; allocating a Foundation formatter on every iteration is expensive."
            ),
        ));
    }
    let (name, labels) = LOCALIZED_STRING_FORMATTERS
        .into_iter()
        .find(|&(name, _)| path.split_once('.') == Some((name, "localizedString")))?;
    (argument_labels(file, call)? == labels).then(|| {
        (
            module.unwrap_or(name),
            format!(
                "Create one `{name}` before the loop and call its `string(from:)`; `{name}.localizedString(...)` builds a new formatter on every iteration."
            ),
        )
    })
}

pub(super) struct FormatterInLoop;

impl Norm for FormatterInLoop {
    norm_meta! {
        id: "formatter-in-loop",
        group: Safety,
        description: "Hoist the allocation of a `DateFormatter`, `NumberFormatter`, `ISO8601DateFormatter`, `ByteCountFormatter`, `DateComponentsFormatter`, `RelativeDateTimeFormatter`, `MeasurementFormatter`, `DateIntervalFormatter`, `ListFormatter` or `PersonNameComponentsFormatter`, and the calls `DateFormatter.localizedString(from:dateStyle:timeStyle:)` and `NumberFormatter.localizedString(from:number:)`, out of loops; each builds a Foundation formatter, which is expensive",
        references: &[
            "https://developer.apple.com/videos/play/wwdc2025/306/",
            "https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/Foundation/DateFormatter.swift",
            "https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/Foundation/NumberFormatter.swift",
        ],
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("Formatter") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(callee) = parts.first() else { continue };
            let Some((root, message)) = formatter_use(file, call, callee) else { continue };
            if !inside_loop_in_same_scope(file, call)
                || file.bindings().hides(root, node_range(file, callee).0)
                || super::nodes::generic_shadows(file, call, root)
            {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(start, end, message);
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func formatAll(_ dates: [Date]) -> [String] {\n  let formatter = DateFormatter()\n  var out: [String] = []\n  for date in dates {\n    out.append(formatter.string(from: date))\n  }\n  return out\n}",
                "func makeFormatter() -> NumberFormatter {\n  NumberFormatter()\n}",
                "func register(_ items: [Int]) {\n  for _ in items {\n    let factory = { DateFormatter() }\n    store(factory)\n  }\n}",
                "func render(_ date: Date?) -> String? {\n  date.map { DateFormatter().string(from: $0) }\n}",
                "func render(_ dates: [Date?]) -> String? {\n  dates.first?.map { DateFormatter().string(from: $0) }\n}",
                "func days() {\n  for symbol in DateFormatter().shortWeekdaySymbols {\n    print(symbol)\n  }\n}",
                "func render(_ ranges: [DateInterval]) -> [String] {\n  let formatter = DateComponentsFormatter()\n  return ranges.map { formatter.string(from: $0.duration) ?? \"\" }\n}",
                "func render(_ date: Date) -> String {\n  RelativeDateTimeFormatter().localizedString(for: date, relativeTo: Date())\n}",
                "struct DateComponentsFormatter {}\nfunc render(_ ranges: [DateInterval]) {\n  for _ in ranges {\n    use(DateComponentsFormatter())\n  }\n}",
                "func render(_ dates: [Date]) {\n  for date in dates {\n    use(DateFormatter.localizedString(from: date))\n  }\n}",
                "func render(_ date: Date) -> String {\n  DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none)\n}",
                "func render(_ values: [NSNumber], _ formatter: NumberFormatter) {\n  for value in values {\n    use(formatter.string(from: value))\n  }\n}",
            ]),
            invalid: strings(&[
                "func formatAll(_ dates: [Date]) -> [String] {\n  var out: [String] = []\n  for date in dates {\n    let formatter = DateFormatter()\n    out.append(formatter.string(from: date))\n  }\n  return out\n}",
                "func parseAll(_ values: [String]) {\n  var i = 0\n  while i < values.count {\n    let nf = NumberFormatter()\n    use(nf.number(from: values[i]))\n    i += 1\n  }\n}",
                "func render(_ dates: [Date]) {\n  for date in dates {\n    use(ISO8601DateFormatter().string(from: date))\n  }\n}",
                "func render(_ dates: [Date]) {\n  dates.forEach { date in\n    use(DateFormatter().string(from: date))\n  }\n}",
                "func render(_ dates: [Date]) -> [String] {\n  dates.map { DateFormatter().string(from: $0) }\n}",
                "func render(_ ranges: [DateInterval]) {\n  for range in ranges {\n    use(DateComponentsFormatter().string(from: range.duration))\n        ^^^^^^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "func render(_ dates: [Date]) {\n  for date in dates {\n    use(Foundation.RelativeDateTimeFormatter().localizedString(for: date, relativeTo: Date()))\n        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "func render(_ dates: [Date]) {\n  for date in dates {\n    use(DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none))\n        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n  }\n}",
                "func render(_ values: [NSNumber]) -> [String] {\n  values.map { NumberFormatter.localizedString(from: $0, number: .decimal) }\n               ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct StateNonObservableClass;

impl Norm for StateNonObservableClass {
    norm_meta! {
        id: "state-non-observable-class",
        group: Safety,
        description: "Use `@StateObject` (or migrate the class to `@Observable`) instead of `@State` for an `ObservableObject` class; `@State` does not subscribe to `objectWillChange`",
        references: &["https://developer.apple.com/documentation/swiftui/stateobject"],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("@State") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let variables =
            syntax.of_kind(NodeKind::Decl(PortKind::Var)).chain(syntax.of_kind(NodeKind::Decl(PortKind::Let)));
        for declaration in variables {
            let Some(attribute) = attribute_token(file, declaration, "@State") else { continue };
            let token = &file.tokens[attribute];
            for binding in
                syntax.children(declaration).into_iter().filter(|&part| syntax.kind(part) == NodeKind::PatternBinding)
            {
                let Some(written) = initialized_type(file, binding) else { continue };
                let observable_macro_local = file.decls.iter().any(|d| {
                    d.kind == DeclKind::Class
                        && d.name.as_deref() == Some(written.rsplit('.').next().unwrap_or(&written))
                        && d.has_attribute("@Observable")
                });
                if observable_macro_local {
                    continue;
                }
                reporter.report(
                    token.start(),
                    token.end(),
                    format!(
                        "`{written}` conforms to `ObservableObject`; use `@StateObject` (or migrate `{written}` to `@Observable`) instead of `@State`."
                    ),
                );
                reporter.unless(Query::Not(Box::new(Query::Conforms(written, "ObservableObject".to_string()))));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @StateObject private var model = Model()\n}",
                "@Observable final class Model {}\n\nstruct V: View {\n  @State private var model = Model()\n}",
                "struct Counter { var count = 0 }\n\nstruct V: View {\n  @State private var counter = Counter()\n}",
            ]),
            invalid: strings(&[
                "final class Model: ObservableObject {}\n\nstruct V: View {\n  @State private var model = Model()\n}",
                "class Store: ObservableObject {}\n\nstruct V: View {\n  @State private var store: Store = .init()\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct RedundantSendable;

impl Norm for RedundantSendable {
    norm_meta! {
        id: "redundant-sendable",
        group: Concurrency,
        description: "Drop `Sendable` from an `actor` or `@MainActor` type, which already is",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            let isolated = decl.kind == DeclKind::Actor
                || (matches!(decl.kind, DeclKind::Class | DeclKind::Struct | DeclKind::Enum)
                    && decl.has_attribute("@MainActor"));
            let (Some(name_token), Some((open, _)), true) = (decl.name_token, decl.body, isolated) else { continue };
            if decl.inherits.is_none() {
                continue;
            }
            let tokens: Vec<usize> = file.code_between(name_token + 1, open - 1).collect();
            let mut angle = 0usize;
            let Some(colon) = tokens.iter().position(|&index| {
                match file.token_text(index) {
                    "<" => angle += 1,
                    ">" => angle = angle.saturating_sub(1),
                    ":" if angle == 0 => return true,
                    _ => {}
                }
                false
            }) else {
                continue;
            };
            let end = tokens.iter().position(|&index| file.token_text(index) == "where").unwrap_or(tokens.len());
            let list = &tokens[colon + 1..end];
            let Some(at) = list
                .iter()
                .position(|&index| file.token_text(index) == "Sendable" && file.tokens[index].kind == TokenKind::Ident)
            else {
                continue;
            };
            let before = if at == 0 { file.token_text(tokens[colon]) } else { file.token_text(list[at - 1]) };
            if !matches!(before, ":" | ",") {
                continue;
            }
            let after = list.get(at + 1).map(|&index| file.token_text(index));
            if !matches!(after, None | Some(",")) {
                continue;
            }
            let sendable = &file.tokens[list[at]];
            let edit = if at == 0
                && let Some(&next) = list.get(at + 2)
            {
                Edit { start: sendable.start(), end: file.tokens[next].start(), text: String::new() }
            } else if at == 0 {
                let before_colon = file.tokens[tokens.get(colon.wrapping_sub(1)).copied().unwrap_or(name_token)].end();
                let end = list.get(at + 1).map_or(sendable.end(), |&comma| file.tokens[comma].end());
                Edit { start: before_colon, end, text: String::new() }
            } else {
                let comma = &file.tokens[list[at - 1]];
                let previous_end = if at >= 2 { file.tokens[list[at - 2]].end() } else { comma.start() };
                Edit { start: previous_end, end: sendable.end(), text: String::new() }
            };
            let what =
                if decl.kind == DeclKind::Actor { "an actor".to_string() } else { "a `@MainActor` type".to_string() };
            let fix = if has_comment_between(file, edit.start, edit.end) { Vec::new() } else { vec![edit] };
            reporter.report_with_fix(
                sendable.start(),
                sendable.end(),
                format!("Remove `Sendable`; {what} is already `Sendable`."),
                fix,
            );
            reporter.unless(Query::DeclaresType("Sendable".to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@MainActor\nfinal class Store: Equatable {}",
                "final class Box: Sendable {}",
                "struct Value: Sendable {}",
                "actor Cache: Identifiable {}",
                "@MainActor\nfinal class Store: @unchecked Sendable {}",
            ]),
            invalid: strings(&["@MainActor\nfinal class Store: Sendable {}", "actor Cache: Sendable {}"]),
            fixed: vec![
                (
                    "@MainActor\nfinal class Store: Sendable {\n}\n".to_string(),
                    "@MainActor\nfinal class Store {\n}\n".to_string(),
                ),
                (
                    "@MainActor\nstruct Model: Sendable, Equatable {\n}\n".to_string(),
                    "@MainActor\nstruct Model: Equatable {\n}\n".to_string(),
                ),
                ("actor Cache: Equatable, Sendable {\n}\n".to_string(), "actor Cache: Equatable {\n}\n".to_string()),
            ],
            path: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::norm::{Reporter, Severity};

    #[test]
    fn observed_object_replaces_the_attribute_once_only_when_all_bindings_are_fresh() {
        use crate::module::{Declared, Index};

        let types = SourceFile::parse("Models.swift", "final class A {}\nfinal class B {}".to_string());
        let index = Index::build([Declared::of(&types)]);
        for (bindings, (reports, fixes)) in [
            ("a = A(), b = B()", (2, 1)),
            ("a = A(), b = shared", (1, 0)),
            ("a = A(), b = makeB()", (1, 0)),
            ("a = A(), b: B", (1, 0)),
        ] {
            let source = format!("struct V: View {{ @ObservedObject var {bindings} }}");
            let file = SourceFile::parse("View.swift", source.clone());
            assert!(!file.has_errors(), "{:?}", file.errors);
            let norm = ObservedObjectInitialValue;
            let mut reporter = Reporter::new(norm.id(), Severity::Warning);
            reporter.index = Some(&index);

            norm.check(&file, &Options::default(), &mut reporter).unwrap();

            assert_eq!(reporter.findings.len(), reports, "{bindings}");
            let edits: Vec<_> = reporter.findings.iter().flat_map(|finding| &finding.fix).collect();
            assert_eq!(edits.len(), fixes, "{bindings}");
            if fixes == 1 {
                assert_eq!(
                    crate::engine::apply(&source, &edits),
                    format!("struct V: View {{ @StateObject var {bindings} }}")
                );
            }
        }
    }

    fn count(norm: &dyn Norm, path: &str, options: Options, source: &str) -> usize {
        let file = SourceFile::parse(path, source.to_string());
        let mut reporter = Reporter::new(norm.id(), Severity::Error);
        norm.check(&file, &options, &mut reporter).unwrap();
        reporter.findings.len() + reporter.pending.len()
    }

    #[test]
    fn onappear_task_reports_only_a_closure_that_is_one_task() {
        let found = |source: &str| count(&OnAppearTask, "V.swift", Options::default(), source);
        let view =
            |body: &str| format!("struct V: View {{\n  var body: some View {{\n    Text(\"\"){body}\n  }}\n}}\n");
        assert_eq!(found(&view(".onAppear { Task { await a() } }")), 1);
        assert_eq!(found(&view(".onAppear(perform: { Task { await a() } })")), 1);
        assert_eq!(found(&view(".onAppear { Task { await a() }\n b() }")), 0);
        assert_eq!(found(&view(".onAppear { b() }")), 0);
        assert_eq!(found(&view(".onDisappear { Task { await a() } }")), 0);
        assert_eq!(found(&view(".task { await a() }")), 0);
    }

    #[test]
    fn force_cast_and_force_try_are_reported_in_tests_as_in_sources() {
        assert_eq!(count(&NoForceCast, "App/Pane.swift", Options::default(), "let v = x as! Int\n"), 1);
        assert_eq!(count(&NoForceCast, "AppTests/PaneTests.swift", Options::default(), "let v = x as! Int\n"), 1);
        assert_eq!(count(&NoForceTry, "App/Pane.swift", Options::default(), "let v = try! load()\n"), 1);
        assert_eq!(count(&NoForceTry, "Tests/PaneTests.swift", Options::default(), "let v = try! load()\n"), 1);
    }

    #[test]
    fn duplicate_imports_compare_only_the_imports_of_one_if_clause() {
        let duplicates = |source: &str| count(&DuplicateImports, "A.swift", Options::default(), source);
        assert_eq!(duplicates("import B\n#if X\nimport A\n#if Y\nimport A\n#endif\n#elseif Z\nimport A\n#endif\n"), 0);
        assert_eq!(duplicates("#if X\nimport A\nimport A\n#if Y\nimport A\n#endif\n#elseif Z\nimport A\n#endif\n"), 1);
        assert_eq!(duplicates("#if X\nimport A\n#elseif Y\nimport A\nimport A\n#else\nimport A\n#endif\n"), 1);
        assert_eq!(duplicates("#if X\n#if Y\nimport A\nimport A\n#endif\nimport A\n#endif\n"), 1);
        assert_eq!(duplicates("#if X\nimport A\n#endif\n#if X\nimport A\n#endif\n"), 0);
        assert_eq!(duplicates("#if X\nimport A\nimport A\nimport A\n#endif\n"), 2);
        assert_eq!(duplicates("#endif\nimport A\nimport A\n"), 1);
        assert_eq!(duplicates("#if X\nimport B\n#endif\nimport A\nimport A\n"), 1);
        assert_eq!(duplicates("#if X\n@preconcurrency\n#endif\nimport A\nimport A\n"), 0);
        assert_eq!(duplicates("#if X\n@preconcurrency\n#endif\nimport A\nimport B\nimport B\n"), 1);
    }

    #[test]
    fn observed_object_initial_value_reports_only_the_calls_that_make_an_object() {
        let found = |source: &str| count(&ObservedObjectInitialValue, "V.swift", Options::default(), source);
        let with = |view: &str| found(&format!("class A {{}}\nclass B {{}}\n{view}"));
        assert_eq!(
            with("struct V: View {\n  @ObservedObject var a = A()\n  @ObservedObject var b = B.current\n}\n"),
            1
        );
        assert_eq!(with("struct V: View {\n  @ObservedObject var a: A\n  @StateObject var b = B()\n}\n"), 0);
        assert_eq!(with("struct V: View {\n  @ObservedObject var a = A(), b = B()\n}\n"), 2);
        assert_eq!(with("struct V: View {\n  var a = A()\n  func f() { let b = B() }\n}\n"), 0);
        assert_eq!(with("struct V: View {\n  @ObservedObject var a: A = .init()\n}\n"), 1);
    }

    fn reported_lines(source: &str) -> Vec<usize> {
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new("duplicate-imports", Severity::Error);
        DuplicateImports.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.iter().map(|finding| file.position(finding.start).0).collect()
    }

    macro_rules! imports_outside_and_inside_an_if {
        ($($test:ident: $source:expr => $lines:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let source = $source;

                    assert_eq!(reported_lines(source), $lines, "{source:?}");
                }
            )*
        };
    }

    imports_outside_and_inside_an_if! {
        duplicate_imports_with_the_outside_import_first_report_the_one_inside: "import A\n#if X\nimport A\n#endif\n" => vec![3],
        duplicate_imports_with_the_outside_import_last_report_the_one_inside: "#if X\nimport A\n#endif\nimport A\n" => vec![2],
        duplicate_imports_with_an_outside_import_report_every_clause_and_nested_if: "import A\n#if X\nimport A\n#if Y\nimport A\n#endif\n#elseif Z\nimport A\n#endif\n" => vec![3, 5, 8],
        duplicate_imports_with_a_testable_import_inside_compare_whole_imports: "import A\n#if DEBUG\n@testable import A\n#endif\n" => Vec::<usize>::new(),
        duplicate_imports_with_two_copies_inside_and_one_outside_report_both_inside: "#if X\nimport A\nimport A\n#endif\nimport A\n" => vec![2, 3],
        duplicate_imports_with_an_unterminated_if_compare_what_the_parser_reads: "import A\n#if X\nimport A\n" => vec![3],
    }

    #[test]
    fn testable_import_last_reads_each_if_clause_as_its_own_block() {
        let misplaced =
            |source: &str| count(&super::super::files::TestableImportLast, "A.swift", Options::default(), source);
        assert_eq!(
            misplaced("#if X\n@testable import App\nimport UIKit\n#elseif Y\nimport B\n@testable import App\n#endif\n"),
            1
        );
        assert_eq!(misplaced("@testable import App\n#if X\nimport UIKit\n#if Y\nimport B\n#endif\n#endif\n"), 0);
        assert_eq!(misplaced("#if X\n@testable\n#endif\nimport App\nimport Testing\n"), 1);
    }

    macro_rules! testable_ifs_around_whole_imports {
        ($($test:ident: $source:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let source = $source;

                    assert_eq!(count(&DuplicateImports, "A.swift", Options::default(), source), 0, "{source:?}");
                    let misplaced =
                        count(&super::super::files::TestableImportLast, "A.swift", Options::default(), source);
                    assert_eq!(misplaced, 0, "{source:?}");
                }
            )*
        };
    }

    #[test]
    fn class_delegate_protocol_reads_nonisolated_conformances() {
        let count = |source: &str| count(&ClassDelegateProtocol, "A.swift", Options::default(), source);

        assert_eq!(count("protocol ListDelegate: nonisolated Sendable {}\n"), 0);
        assert_eq!(count("protocol ListDelegate: nonisolated AnyObject {}\n"), 0);
        assert_eq!(count("protocol ListDelegate: nonisolated Equatable {}\n"), 1);
    }

    #[test]
    fn class_delegate_protocol_skips_a_protocol_refining_sendable_or_a_run_declaring_it() {
        let user =
            "final class Pane {\n  var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}\n";
        let protocol = "protocol PaneDelegate: Base {\n  func paneDidClose(_ pane: Pane)\n}\n";
        let found = |sources: &[&str]| -> Vec<usize> {
            crate::module::settled(ClassDelegateProtocol, sources).iter().map(Vec::len).collect()
        };

        assert_eq!(found(&[protocol, user, "protocol Base {}\n"]), vec![1, 0, 0]);
        assert_eq!(found(&[protocol, user, "protocol Base: Sendable {}\n"]), vec![0, 0, 0]);
        assert_eq!(found(&[protocol, user, "protocol Base {}\nprotocol Sendable {}\n"]), vec![0, 0, 0]);
    }

    #[test]
    fn class_delegate_protocol_reads_the_delegating_type_in_another_file() {
        let protocol = "protocol Renderer {\n  func render(_ pane: Pane)\n}\n";
        let found = |sources: &[&str]| -> Vec<usize> {
            crate::module::settled(ClassDelegateProtocol, sources).iter().map(Vec::len).collect()
        };

        let passes = "final class Pane {\n  var renderer: Renderer?\n  func draw() { renderer?.render(self) }\n}\n";
        let other = "final class Pane {\n  var renderer: Renderer?\n  func draw() { renderer?.render(other) }\n}\n";

        assert_eq!(found(&[protocol]), vec![0]);
        assert_eq!(found(&[protocol, passes]), vec![1, 0]);
        assert_eq!(found(&[protocol, other]), vec![0, 0]);
        let owned = "final class Pane {\n  let renderer: Renderer\n  func draw() { renderer.render(self) }\n}\n";
        assert_eq!(found(&[protocol, owned]), vec![1, 0]);
        let adopted = "struct Plain: Renderer {\n  func render(_ pane: Pane) {}\n}\n";
        assert_eq!(found(&[protocol, passes, adopted]), vec![0, 0, 0]);
        let extended = "struct Plain {}\nextension Plain: Renderer {\n  func render(_ pane: Pane) {}\n}\n";
        assert_eq!(found(&[protocol, passes, extended]), vec![0, 0, 0]);
        let nested = "final class Pane {\n  protocol Delegate {\n    func paneDidClose(_ pane: Pane)\n    func boardDidClose(_ board: Board)\n  }\n}\n";
        let holder = "extension Pane {\n  func close(_ delegate: Delegate) { delegate.paneDidClose(self) }\n}\nfinal class Grid {\n  var delegate: Pane.Delegate?\n  func close() { delegate?.paneDidClose(Pane()) }\n}\n";
        assert_eq!(found(&[nested, holder]), vec![0, 0]);
        let user = "final class Board {\n  var delegate: Pane.Delegate?\n  func close() { delegate?.boardDidClose(self) }\n}\n";
        assert_eq!(found(&[nested, user]), vec![1, 0]);
    }

    fn weak_delegates(sources: &[&str]) -> Vec<usize> {
        crate::module::settled(WeakDelegate, sources).iter().map(Vec::len).collect()
    }

    #[test]
    fn weak_delegate_reports_only_a_class_bound_protocol() {
        let list =
            "final class List {\n  var delegate: ListDelegate?\n  func reload() { delegate?.listDidReload(self) }\n}\n";
        let protocol =
            |inherits: &str| format!("protocol ListDelegate{inherits} {{\n  func listDidReload(_ list: List)\n}}\n");

        assert_eq!(weak_delegates(&[list, &protocol(": nonisolated Sendable")]), vec![0, 0]);
        assert_eq!(weak_delegates(&[list, &protocol("")]), vec![0, 0]);
        assert_eq!(weak_delegates(&[list, &protocol(": AnyObject")]), vec![1, 0]);
        assert_eq!(weak_delegates(&[list, "protocol Base: AnyObject {}\n", &protocol(": Base")]), vec![1, 0, 0]);
        assert_eq!(weak_delegates(&[list]), vec![0]);
    }

    #[test]
    fn weak_delegate_reads_calls_from_other_files() {
        let held = "protocol ListDelegate: AnyObject {\n  func listDidReload(_ list: List)\n}\nclass List {\n  var delegate: ListDelegate?\n}\n";

        assert_eq!(weak_delegates(&[held]), vec![0]);
        assert_eq!(
            weak_delegates(&[held, "extension List {\n  func reload() { delegate?.listDidReload(self) }\n}\n"]),
            vec![1, 0]
        );
        let subclass = "final class Grid: List {\n  func reload() { self.delegate?.listDidReload(self) }\n}\n";
        assert_eq!(weak_delegates(&[held, subclass]), vec![1, 0]);
        let parameter = "extension List {\n  func reload(delegate: ListDelegate) { delegate.listDidReload(self) }\n}\n";
        assert_eq!(weak_delegates(&[held, parameter]), vec![0, 0]);
        let other =
            "final class Grid {\n  var delegate: ListDelegate?\n  func reload() { delegate?.listDidReload(self) }\n}\n";
        assert_eq!(weak_delegates(&[held, other]), vec![0, 0]);
    }

    #[test]
    fn weak_delegate_follows_a_constant_bound_to_the_property() {
        let held = "protocol ListDelegate: AnyObject {\n  func listDidReload(_ list: List)\n}\nclass List {\n  var delegate: ListDelegate?\n}\n";
        let reload = |body: &str| format!("extension List {{\n  func reload() {{\n    {body}\n  }}\n}}\n");

        let found = |body: &str| weak_delegates(&[held, &reload(body)]);

        assert_eq!(found("guard let delegate else { return }\n    delegate.listDidReload(self)"), vec![1, 0]);
        assert_eq!(found("if let target = self.delegate { target.listDidReload(self) }"), vec![1, 0]);
        assert_eq!(found("let target = delegate\n    target?.listDidReload(self)"), vec![1, 0]);
        assert_eq!(found("let target = makeTarget()\n    target.listDidReload(self)"), vec![0, 0]);
        assert_eq!(found("if let delegate = makeTarget() { delegate.listDidReload(self) }"), vec![0, 0]);
        assert_eq!(found("run { [weak delegate] in delegate?.listDidReload(self) }"), vec![1, 0]);
        assert_eq!(found("run { [weak self] in self?.delegate?.listDidReload(self!) }"), vec![1, 0]);
        let unwrapped = "run { [weak self] in\n      guard let self else { return }\n      self.delegate?.listDidReload(self)\n    }";
        assert_eq!(found(unwrapped), vec![1, 0]);
        let strong = "run { [weak self] in\n      guard let strongSelf = self else { return }\n      strongSelf.delegate?.listDidReload(strongSelf)\n    }";
        assert_eq!(found(strong), vec![1, 0]);
        assert_eq!(found("Task { await self.delegate?.listDidReload(self) }"), vec![1, 0]);
        assert_eq!(found("let other = makeList()\n    other.delegate?.listDidReload(other)"), vec![0, 0]);
        assert_eq!(found("run { delegate in delegate.listDidReload(self) }"), vec![0, 0]);
        assert_eq!(found("for delegate in others { delegate.listDidReload(self) }"), vec![0, 0]);
        assert_eq!(found("var delegate = makeTarget()\n    delegate.listDidReload(self)"), vec![0, 0]);
    }

    #[test]
    fn weak_delegate_follows_helpers_collections_and_closures() {
        let owner = "protocol Listener: AnyObject { func finished(_ owner: Owner) }
            final class Owner { var listener: Listener? }";
        let helper = "func notify(_ target: Listener?, from owner: Owner) { target?.finished(owner) }";
        let method = "extension Owner {
            func notify(_ target: Listener?) { target?.finished(self) }
            static func notify(_ target: Listener?, owner: Owner) { target?.finished(owner) }
        }";
        for body in [
            "notify(listener, from: self)",
            "notify(self.listener, from: self)",
            "notify(listener)",
            "Self.notify(listener, owner: self)",
            "func callback(_ target: Listener?) { target?.finished(self) }; callback(listener)",
            "let listeners = [listener]; for one in listeners { one?.finished(self) }",
            "let listeners = [self.listener]; listeners.forEach { $0?.finished(self) }",
            "let listeners = [self.listener]; listeners.forEach({ one in one?.finished(self) })",
            "run { [listener] in listener?.finished(self) }",
            "run { [target = self.listener] in target?.finished(self) }",
            "DispatchQueue.main.async { self.listener?.finished(self) }",
            "Task { self.listener?.finished(self) }",
        ] {
            let caller = format!("extension Owner {{ func finish() {{ {body} }} }}");
            assert_eq!(weak_delegates(&[owner, helper, method, &caller]), vec![1, 0, 0, 0], "{body}");
        }

        let lazy = "protocol Listener: AnyObject { func finished(_ owner: Owner) }
            final class Owner {
                var listener: Listener?
                lazy var action: Action = Action { [weak self] in
                    guard let self else { return }
                    self.listener?.finished(self)
                }
            }";
        assert_eq!(weak_delegates(&[lazy]), vec![1]);

        let caller = "extension Owner { func finish() { notify(listener, from: self) } }";
        assert_eq!(weak_delegates(&[owner, caller]), vec![0, 0]);
        for body in [
            "let listeners = [listener]; listeners.forEach { $0?.finished(Owner()) }",
            "let listeners = [other]; listeners.forEach { $0?.finished(self) }",
            "run { [listener = other] in listener?.finished(self) }",
            "func callback(_ target: Listener?) { target?.finished(Owner()) }; callback(listener)",
        ] {
            let caller = format!("extension Owner {{ func finish(other: Listener) {{ {body} }} }}");
            assert_eq!(weak_delegates(&[owner, &caller]), vec![0, 0], "{body}");
        }
    }

    #[test]
    fn delegate_safety_rules_distinguish_registration_from_notification() {
        let source = "
            protocol Service { func register(_ owner: Owner) }
            protocol Listener: AnyObject { func finish(_ owner: Owner) }
            final class Owner {
                var service: Service?
                var listener: Listener?
                func start() { service?.register(self); listener?.finish(self) }
            }";
        let classes = |implementation: &str| {
            crate::module::settled(ClassDelegateProtocol, &[source, implementation])
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>()
        };
        assert_eq!(classes(""), vec![1, 0]);
        let both_class_bound = source.replace("protocol Service {", "protocol Service: AnyObject {");
        for body in [
            "saved = owner",
            "child.start(delegate: owner)",
            "child.saved = owner",
            "let add = { [weak self] in self?.owners.append(Box(value: owner)) }; add()",
        ] {
            let implementation = format!(
                "
                protocol Registry: Service {{}}
                struct Box<T> {{
                    var value: T
                    init(value: T) {{ self.value = value }}
                }}
                final class Child {{
                    var saved: Owner?
                    func start(delegate: Owner) {{ saved = delegate }}
                }}
                final class Store: Registry {{
                    var saved: Owner?
                    let child: Child
                    var owners: [Box<Owner>] = []
                    func register(_ owner: Owner) {{ {body} }}
                }}"
            );
            assert_eq!(classes(&implementation), vec![0, 0], "{body}");
            let findings = crate::module::settled(WeakDelegate, &[&both_class_bound, &implementation]);
            assert_eq!(findings[0].len(), 1);
            assert_eq!(findings[0][0].message, "Write `weak var listener` so the delegate cannot form a retain cycle.");
        }
    }

    #[test]
    fn weak_delegate_needs_a_requirement_that_takes_the_delegating_type() {
        let pane = "class Pane {\n  var target: Target?\n  func close() { target?.receive(self) }\n}\n";
        let protocol =
            |parameter: &str| format!("protocol Target: AnyObject {{\n  func receive(_ value: {parameter})\n}}\n");

        assert_eq!(weak_delegates(&[pane, &protocol("Pane")]), vec![1, 0]);
        assert_eq!(weak_delegates(&[pane, &protocol("Pane?")]), vec![1, 0]);
        assert_eq!(weak_delegates(&[pane, &protocol("AnyObject")]), vec![0, 0]);
        assert_eq!(weak_delegates(&[pane, &protocol("Any")]), vec![0, 0]);
        let conforming = "protocol Closable {}\nextension Pane: Closable {}\n";
        assert_eq!(weak_delegates(&[pane, &protocol("Closable"), conforming]), vec![1, 0, 0]);
        let generic = "protocol Target: AnyObject {\n  func receive<State>(_ state: State)\n}\n";
        assert_eq!(weak_delegates(&[pane, generic]), vec![0, 0]);
        let child = "class Window {}\nclass Pane: Window {\n  var target: Target?\n  func close() { target?.receive(self) }\n}\n";
        assert_eq!(weak_delegates(&[child, &protocol("Window")]), vec![1, 0]);
        let listener = "protocol Listener: AnyObject {\n  func changed(_ source: Source)\n}\nfinal class Source {\n  var listener: Listener?\n  func change() { listener?.changed(self) }\n}\nextension Pane: Listener {\n  func changed(_ source: Source) {}\n}\n";
        assert_eq!(weak_delegates(&[pane, &protocol("Listener"), listener]), vec![0, 0, 1]);
        let refined = "protocol Base: AnyObject {\n  func receive(_ value: Pane)\n}\nprotocol Target: Base {}\n";
        assert_eq!(weak_delegates(&[pane, refined]), vec![1, 0]);
    }

    #[test]
    fn weak_delegate_skips_a_property_the_type_fills_from_a_call() {
        let source = "protocol Source: AnyObject {\n  func add(observer: Picker)\n}\nfinal class Store: Source {\n  func add(observer: Picker) {}\n}\n";
        let assigned = "final class Picker {\n  var source: Source?\n  func load() {\n    source = Store()\n    source?.add(observer: self)\n  }\n}\n";
        let initialized =
            "final class Picker {\n  var source: Source? = Store()\n  func load() { source?.add(observer: self) }\n}\n";
        let given = "final class Picker {\n  var source: Source?\n  func load(from store: Source) {\n    source = store\n    source?.add(observer: self)\n  }\n}\n";

        assert_eq!(weak_delegates(&[source, assigned]), vec![0, 0]);
        assert_eq!(weak_delegates(&[source, initialized]), vec![0, 0]);
        assert_eq!(weak_delegates(&[source, given]), vec![0, 1]);
        let served = "final class Picker {\n  var source: Source?\n  func load() {\n    source?.owner = self\n    source?.add(observer: self)\n  }\n}\n";
        let through_self = "final class Picker {\n  var source: Source?\n  init() { self.source?.owner = self }\n  func load() { source?.add(observer: self) }\n}\n";
        assert_eq!(weak_delegates(&[source, served]), vec![0, 0]);
        assert_eq!(weak_delegates(&[source, through_self]), vec![0, 0]);
    }

    #[test]
    fn unhandled_throwing_task_skips_a_task_type_the_run_declares() {
        let source = "func run() {\n  prepare()\n  Task {\n    try await work()\n  }\n}\n";
        let own = "struct Task {\n  init(_ body: () throws -> Void) {}\n}\n";

        assert_eq!(crate::module::settled(UnhandledThrowingTask, &[source])[0].len(), 1);
        assert_eq!(crate::module::settled(UnhandledThrowingTask, &[source, own])[0].len(), 0);
    }

    fn assert_task_reports(sources: &[&str], expected: &[usize]) {
        let findings = crate::module::settled(UnhandledThrowingTask, sources);
        let actual: Vec<_> = findings[0].iter().map(|finding| finding.start).collect();
        let tasks: Vec<_> = sources[0].match_indices("Task {").map(|(at, _)| at).collect();
        let expected: Vec<_> = expected.iter().map(|&position| tasks[position]).collect();
        assert_eq!(actual, expected, "{}", sources[0]);
    }

    #[test]
    fn unhandled_throwing_task_reports_an_uncaught_throw_statement() {
        let source = r#"
            enum MyError: Error { case failed }
            func run() {
                Task { throw MyError.failed }
                Task { do { throw MyError.failed } catch { log(error) } }
                Task { do { try work() } catch { throw MyError.failed } }
                Task { let work = { throw MyError.failed }; use(work) }
            }
        "#;
        assert_task_reports(&[source], &[0, 2]);
    }

    #[test]
    fn unhandled_throwing_task_distinguishes_exhaustive_and_selective_catches() {
        for pattern in ["", "_", "let error", "var /* binding */ `default`"] {
            let source = format!("func run() {{ prepare(); Task {{ do {{ try work() }} catch {pattern} {{}} }} }}");
            assert_task_reports(&[&source], &[]);
        }
        for pattern in [
            "expectedError",
            "where shouldHandle(error)",
            "_ where shouldHandle()",
            "let error where shouldHandle(error)",
            "let error as MyError",
            "is MyError",
        ] {
            let source = format!("func run() {{ prepare(); Task {{ do {{ try work() }} catch {pattern} {{}} }} }}");
            assert_task_reports(&[&source], &[0]);
        }
    }

    #[test]
    fn unhandled_throwing_task_distinguishes_statement_bodies_and_value_results() {
        let source = r#"
            func run() { Task { try work() } }
            func explicitVoid() -> Swift.Void { Task { try work() } }
            func unit() -> () { Task { try work() } }
            class Worker {
                init() { Task { try work() } }
                deinit { Task { try work() } }
            }
            func branches(_ flag: Bool) {
                if flag { Task { try work() } }
                else if ready { Task { try work() } }
                else { Task { try work() } }
                for _ in items { Task { try work() } }
                while flag { Task { try work() } }
                repeat { Task { try work() } } while flag
                do { Task { try work() } }
                do { try work() } catch { Task { try work() } }
                defer { Task { try work() } }
                guard flag else { Task { try work() }; return }
            }
            func make() -> Task<Void, any Error> { Task { try work() } }
            var computed: Task<Void, any Error> { Task { try work() } }
            let bound = if ready { Task { try work() } } else { fallback }
            func explicit() -> Task<Void, any Error> {
                return if ready { Task { try work() } } else { fallback }
            }
            func implicit() -> Task<Void, any Error> {
                if ready { fallback } else if pending { Task { try work() } } else { fallback }
            }
            let action = { if ready { Task { try work() } } }
            let makeTask = { if ready { Task { try work() } } else { fallback } }
        "#;
        assert_task_reports(&[source], &(0..15).chain([20]).collect::<Vec<_>>());
    }

    #[test]
    fn unhandled_throwing_task_uses_argument_types_across_files() {
        let caller = r#"
            func call(_ n: Int, text: String) {
                let number: Int = 2
                let word: String = "word"
                run(1) { Task { try await f() } }
                run("a") { Task { try await f() } }
                run(unknown) { Task { try await f() } }
                run(n) { Task { try await f() } }
                run(text) { Task { try await f() } }
                run(number) { Task { try await f() } }
                run(word) { Task { try await f() } }
                let untyped = makeValue()
                run(untyped) { Task { try await f() } }
            }
        "#;
        let discards = "func run(_ x: Int, _ body: () -> Void) {}";
        let returns = "func run(_ x: String, _ body: () -> Task<Void, Error>) {}";
        assert_task_reports(&[caller, discards, returns], &[0, 3, 5]);
    }

    #[test]
    fn unhandled_throwing_task_matches_constructors_and_labeled_closures() {
        let caller = r#"
            func call(_ foo: Foo) {
                run(value: Foo(), action: { Task { try await f() } })
                run(value: Bar(), action: { Task { try await f() } })
                run(value: foo) { Task { try await f() } }
                run(value: makeFoo()) { Task { try await f() } }
                run(other: Foo()) { Task { try await f() } }
            }
        "#;
        let overloads = r#"
            struct Foo { init() {} }
            final class Bar { init() {} }
            func run(value x: Foo, action: () -> Void) {}
            func run(value x: Bar, action: () -> Task<Void, Error>) {}
            func run(other x: Foo, action: () -> Task<Void, Error>) {}
        "#;
        assert_task_reports(&[caller, overloads], &[0, 2]);
    }

    #[test]
    fn unhandled_throwing_task_matches_methods_with_typed_member_arguments() {
        let caller = r#"
            struct Runner {
                let number: Int
                let text: String
                static let defaultNumber: Int = 0

                func call(_ other: Runner) {
                    self.run(number, then: { Task { try await f() } })
                    other.run(self.number) { Task { try await f() } }
                    other.run(other.number) { Task { try await f() } }
                    other.run(Runner.defaultNumber) { Task { try await f() } }
                    other.run(other.text) { Task { try await f() } }
                    other.run(other.unknown) { Task { try await f() } }
                }
            }
        "#;
        let overloads = r#"
            extension Runner {
                func run(_ x: Int, then body: () -> Void) {}
                func run(_ x: String, then body: () -> Task<Void, Error>) {}
            }
        "#;
        assert_task_reports(&[caller, overloads], &[0, 1, 2, 3]);
    }

    #[test]
    fn unhandled_throwing_task_matches_arity_defaults_and_later_trailing_closures() {
        let caller = r#"
            func call() {
                run(1) {} then: { Task { try await f() } }
                run("a") {} then: { Task { try await f() } }
                run(1, other: true) {} then: { Task { try await f() } }
                choose([:], value: 1) { Task { try await f() } }
                choose([:], value: "a") { Task { try await f() } }
                backwards(value: 1) { Task { try await f() } }
            }
        "#;
        let overloads = r#"
            func run(_ x: Int, flag: Bool = false, _ first: () -> Void, then: () -> Void) {}
            func run(_ x: String, _ first: () -> Void, then: () -> Task<Void, Error>) {}
            func run(_ x: Int, other: Bool, _ first: () -> Void, then: () -> Task<Void, Error>) {}
            func choose(_ options: [String: String], value: Int, _ body: () -> Void) {}
            func choose(_ options: [String: String], value: String, _ body: () -> Task<Void, Error>) {}
            func backwards(value: Int, _ body: () -> Void) {}
            func backwards(_ body: () -> Task<Void, Error>, value: Int = 0) {}
        "#;
        assert_task_reports(&[caller, overloads], &[0, 3]);
    }

    #[test]
    fn unhandled_throwing_task_keeps_overloads_with_possible_conversions() {
        let caller = r#"
            func call(_ n: Int, child: Child) {
                run(n) { Task { try await f() } }
                existential(n) { Task { try await f() } }
                alias(n) { Task { try await f() } }
                number(1) { Task { try await f() } }
                string("a") { Task { try await f() } }
                custom(1) { Task { try await f() } }
                optional(n) { Task { try await f() } }
                derived(child) { Task { try await f() } }
                callable(n) { Task { try await f() } }
                unknown(n) { Task { try await f() } }
                genericResult(n) { Task { try await f() } }
            }
        "#;
        let overloads = r#"
            struct T {}
            typealias Number = Int
            typealias Handler = () -> Task<Void, Error>
            struct Custom: ExpressibleByIntegerLiteral { init(integerLiteral: Int) {} }
            class Base {}
            class Child: Base {}
            func run(_ x: Int, _ body: () -> Void) {}
            func run<T>(_ x: T, _ body: () -> Any) {}
            func existential(_ x: Int, _ body: () -> Void) {}
            func existential(_ x: any Hashable, _ body: () -> Any) {}
            func alias(_ x: Int, _ body: () -> Void) {}
            func alias(_ x: Number, _ body: () -> Any) {}
            func number(_ x: Int, _ body: () -> Void) {}
            func number(_ x: Double, _ body: () -> Any) {}
            func string(_ x: String, _ body: () -> Void) {}
            func string(_ x: Character, _ body: () -> Any) {}
            func custom(_ x: Int, _ body: () -> Void) {}
            func custom(_ x: Custom, _ body: () -> Any) {}
            func optional(_ x: Int, _ body: () -> Void) {}
            func optional(_ x: Int?, _ body: () -> Any) {}
            func derived(_ x: Child, _ body: () -> Void) {}
            func derived(_ x: Base, _ body: () -> Any) {}
            func callable(_ x: Int, _ body: () -> Void) {}
            func callable(_ x: Int, _ body: Handler) {}
            func unknown(_ x: Int, _ body: () -> Void) {}
            func unknown(_ x: Imported, _ body: () -> Any) {}
            func genericResult(_ x: Int, _ body: () -> Void) {}
            func genericResult<Void>(_ x: Int, _ body: () -> Void) {}
        "#;
        assert_task_reports(&[caller, overloads], &[]);
    }

    #[test]
    fn unhandled_throwing_task_keeps_a_literal_overload_with_a_retroactive_conformance() {
        let caller = r#"
            func call() { run(1) { Task { try await f() } } }
            func run(_ x: Int, _ body: () -> Void) {}
            func run(_ x: String, _ body: () -> Task<Void, Error>) {}
        "#;
        let conformance = r#"
            extension String: @retroactive ExpressibleByIntegerLiteral {
                public init(integerLiteral value: Int) { self.init(value) }
            }
        "#;
        assert_task_reports(&[caller], &[0]);
        assert_task_reports(&[caller, conformance], &[]);
    }

    #[test]
    fn redundant_sendable_removes_a_sole_conformance_with_a_trailing_comma() {
        let source = "actor Cache: Sendable, {}";
        let found = crate::module::settled(RedundantSendable, &[source]);
        let [finding] = found[0].as_slice() else { panic!("expected one finding, got {:?}", found[0]) };
        let edits: Vec<&Edit> = finding.fix.iter().collect();

        assert_eq!(crate::engine::apply(source, &edits), "actor Cache {}");
    }

    #[test]
    fn redundant_sendable_keeps_comments_inside_the_removal_span() {
        for source in [
            "actor Cache: /* keep */ Sendable {}",
            "actor Cache: Sendable, /* keep */ Other {}",
            "actor Cache: Other, /* keep */ Sendable {}",
        ] {
            let found = crate::module::settled(RedundantSendable, &[source]);
            assert_eq!(found[0].len(), 1, "{source}");
            assert!(found[0][0].fix.is_empty(), "{source}");
        }
    }

    #[test]
    fn redundant_sendable_skips_a_sendable_protocol_the_run_declares() {
        let source = "actor Store: Sendable {}\n";
        let own = "protocol Sendable {}\n";

        assert_eq!(crate::module::settled(RedundantSendable, &[source])[0].len(), 1);
        assert_eq!(crate::module::settled(RedundantSendable, &[source, own])[0].len(), 0);
    }

    testable_ifs_around_whole_imports! {
        import_norms_on_a_testable_if_with_an_else_report_nothing: "#if TESTABLE\n@testable import A\n#else\nimport A\n#endif\n",
        import_norms_on_a_testable_if_after_other_imports_report_nothing: "import Foundation\nimport Testing\n#if TESTABLE\n@testable import A\n#else\nimport A\n#endif\n",
        import_norms_on_a_testable_if_with_an_elseif_report_nothing: "import Testing\n\n#if TESTABLE\n@testable import A\n#elseif DEBUG\n@testable import A\n#else\nimport A\n#endif\n\nimport B\n",
    }

    fn loop_ranges(sources: &[&str]) -> Vec<String> {
        crate::module::settled(FormatterInLoop, sources)[0]
            .iter()
            .map(|finding| sources[0][finding.start..finding.end].to_string())
            .collect()
    }

    fn in_loop(statement: &str) -> String {
        format!("func render(_ dates: [Date]) {{\n  for date in dates {{\n    {statement}\n  }}\n}}\n")
    }

    #[test]
    fn formatter_in_loop_reports_each_added_formatter_class_with_the_call_range() {
        for (call, name) in [
            ("DateComponentsFormatter()", "DateComponentsFormatter"),
            ("RelativeDateTimeFormatter()", "RelativeDateTimeFormatter"),
            ("Foundation.DateComponentsFormatter()", "DateComponentsFormatter"),
            ("Foundation.RelativeDateTimeFormatter()", "RelativeDateTimeFormatter"),
            ("DateComponentsFormatter ( )", "DateComponentsFormatter"),
        ] {
            let source = in_loop(&format!("use({call}.string(from: date))"));
            let found = crate::module::settled(FormatterInLoop, &[&source]);

            assert_eq!(loop_ranges(&[&source]), [call], "{call}");
            assert_eq!(
                found[0][0].message,
                format!(
                    "Hoist `{name}()` out of the loop; allocating a Foundation formatter on every iteration is expensive."
                )
            );
        }
    }

    #[test]
    fn formatter_in_loop_reports_the_interval_and_person_name_formatters() {
        for (call, name) in [
            ("DateIntervalFormatter()", "DateIntervalFormatter"),
            ("PersonNameComponentsFormatter()", "PersonNameComponentsFormatter"),
            ("Foundation.DateIntervalFormatter()", "DateIntervalFormatter"),
            ("Foundation.PersonNameComponentsFormatter()", "PersonNameComponentsFormatter"),
        ] {
            let source = in_loop(&format!("use({call}.string(from: date))"));
            let found = crate::module::settled(FormatterInLoop, &[&source]);

            assert_eq!(loop_ranges(&[&source]), [call], "{call}");
            assert_eq!(
                found[0][0].message,
                format!(
                    "Hoist `{name}()` out of the loop; allocating a Foundation formatter on every iteration is expensive."
                )
            );
        }
        let shadowed = in_loop("use(DateIntervalFormatter().string(from: date))");
        assert!(crate::module::settled(FormatterInLoop, &[&shadowed, "struct DateIntervalFormatter {}"])[0].is_empty());
    }

    #[test]
    fn formatter_in_loop_reports_the_added_classes_in_each_loop_form() {
        for wrapper in [
            "for date in dates {\n    use(DateComponentsFormatter())\n  }",
            "var i = 0\n  while i < 3 {\n    use(DateComponentsFormatter())\n    i += 1\n  }",
            "repeat {\n    use(DateComponentsFormatter())\n  } while false",
            "dates.forEach { _ in use(DateComponentsFormatter()) }",
            "_ = dates.map { _ in DateComponentsFormatter() }",
            "_ = dates.compactMap { _ in RelativeDateTimeFormatter() }",
        ] {
            let source = format!("func render(_ dates: [Date]) {{\n  {wrapper}\n}}\n");
            assert_eq!(loop_ranges(&[&source]).len(), 1, "{wrapper}");
        }
    }

    #[test]
    fn formatter_in_loop_leaves_the_added_classes_alone_outside_a_loop_scope() {
        for source in [
            "func render() { use(DateComponentsFormatter()) }\n",
            "func render(_ dates: [Date]) {\n  let formatter = DateComponentsFormatter()\n  for _ in dates { use(formatter) }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates {\n    let make = { DateComponentsFormatter() }\n    use(make)\n  }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates {\n    func make() -> DateComponentsFormatter { DateComponentsFormatter() }\n  }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates { use(DateComponentsFormatter.self) }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates { use(Other.DateComponentsFormatter()) }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates { use(\"DateComponentsFormatter()\") }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates {\n    // DateComponentsFormatter()\n  }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates { use(DateComponentsFormatterX()) }\n}\n",
            "func render(_ dates: [Date]) {\n  for _ in dates { use(MyRelativeDateTimeFormatter()) }\n}\n",
        ] {
            assert!(loop_ranges(&[source]).is_empty(), "{source}");
        }
    }

    #[test]
    fn formatter_in_loop_reports_the_localized_string_calls_with_their_exact_labels() {
        for call in [
            "DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none)",
            "Foundation.DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none)",
            "NumberFormatter.localizedString(from: value, number: .decimal)",
            "Foundation.NumberFormatter.localizedString(from: value, number: .decimal)",
            "DateFormatter.localizedString(\n      from: date,\n      dateStyle: .short,\n      timeStyle: .none\n    )",
        ] {
            let source = in_loop(&format!("use({call})"));
            assert_eq!(loop_ranges(&[&source]), [call], "{call}");
        }
        let date = in_loop("use(DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none))");
        let number = in_loop("use(NumberFormatter.localizedString(from: value, number: .decimal))");
        let found_date = crate::module::settled(FormatterInLoop, &[&date]);
        let found_number = crate::module::settled(FormatterInLoop, &[&number]);
        assert_eq!(
            found_date[0][0].message,
            "Create one `DateFormatter` before the loop and call its `string(from:)`; `DateFormatter.localizedString(...)` builds a new formatter on every iteration."
        );
        assert_eq!(
            found_number[0][0].message,
            "Create one `NumberFormatter` before the loop and call its `string(from:)`; `NumberFormatter.localizedString(...)` builds a new formatter on every iteration."
        );
    }

    #[test]
    fn formatter_in_loop_leaves_other_localized_string_shapes_alone() {
        for statement in [
            "use(DateFormatter.localizedString(from: date))",
            "use(DateFormatter.localizedString(from: date, dateStyle: .short))",
            "use(DateFormatter.localizedString(dateStyle: .short, timeStyle: .none, from: date))",
            "use(DateFormatter.localizedString(date, dateStyle: .short, timeStyle: .none))",
            "use(NumberFormatter.localizedString(from: value))",
            "use(NumberFormatter.localizedString(number: .decimal, from: value))",
            "use(NumberFormatter.localizedString(from: value, number: .decimal, style: 1))",
            "use(NumberFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none))",
            "use(DateFormatter.localizedStrings(from: date, dateStyle: .short, timeStyle: .none))",
            "use(formatter.localizedString(from: date, dateStyle: .short, timeStyle: .none))",
            "use(self.DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none))",
            "use(Other.DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none))",
            "use(DateFormatter.localizedString)",
            "use(\"DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none)\")",
        ] {
            assert!(loop_ranges(&[&in_loop(statement)]).is_empty(), "{statement}");
        }
        let outside = "func render(_ date: Date) -> String {\n  DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none)\n}\n";
        assert!(loop_ranges(&[outside]).is_empty());
        let hoisted = "func render(_ dates: [Date]) {\n  let text = NumberFormatter.localizedString(from: 1, number: .decimal)\n  for _ in dates { use(text) }\n}\n";
        assert!(loop_ranges(&[hoisted]).is_empty());
    }

    #[test]
    fn formatter_in_loop_yields_to_a_type_of_the_same_name_in_the_run() {
        let date = in_loop("use(DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none))");
        let interval = in_loop("use(DateComponentsFormatter().string(from: range))");
        let person = in_loop("use(RelativeDateTimeFormatter().string(from: name))");
        let number = in_loop("use(NumberFormatter.localizedString(from: value, number: .decimal))");
        for (source, shadow) in [
            (&date, "struct DateFormatter {}"),
            (&date, "final class DateFormatter {}"),
            (&date, "enum DateFormatter {}"),
            (&interval, "struct DateComponentsFormatter {}"),
            (&interval, "typealias DateComponentsFormatter = Other"),
            (&person, "final class RelativeDateTimeFormatter {}"),
            (&number, "struct NumberFormatter {}"),
        ] {
            assert!(crate::module::settled(FormatterInLoop, &[source, shadow])[0].is_empty(), "{shadow}");
            assert_eq!(crate::module::settled(FormatterInLoop, &[source, "struct Unrelated {}"])[0].len(), 1);
        }
        for (source, own) in [
            (&date, format!("struct DateFormatter {{}}\n{date}")),
            (&interval, format!("struct DateComponentsFormatter {{}}\n{interval}")),
        ] {
            assert!(crate::module::settled(FormatterInLoop, &[&own])[0].is_empty(), "{source}");
        }
        let qualified = in_loop("use(Foundation.DateComponentsFormatter().string(from: range))");
        assert!(crate::module::settled(FormatterInLoop, &[&qualified, "struct Foundation {}"])[0].is_empty());
        assert_eq!(
            crate::module::settled(FormatterInLoop, &[&qualified, "struct DateComponentsFormatter {}"])[0].len(),
            1
        );
    }

    #[test]
    fn formatter_in_loop_yields_to_a_generic_parameter_named_like_the_formatter() {
        for source in [
            "func render<DateFormatter: Maker>(_ dates: [Date], as _: DateFormatter.Type) {\n  for _ in dates { _ = DateFormatter() }\n}\n",
            "struct Box<NumberFormatter: Maker> {\n  func render(_ dates: [Date]) {\n    for _ in dates { _ = NumberFormatter() }\n  }\n}\n",
            "func render<Foundation: Maker>(_ dates: [Date], as _: Foundation.Type) {\n  for _ in dates { _ = Foundation.DateFormatter() }\n}\n",
        ] {
            assert!(loop_ranges(&[source]).is_empty(), "{source}");
        }
        let other = "func render<Other: Maker>(_ dates: [Date]) {\n  for _ in dates { _ = DateFormatter() }\n}\n";
        assert_eq!(loop_ranges(&[other]).len(), 1);
    }

    #[test]
    fn formatter_in_loop_yields_to_a_local_or_parameter_that_hides_the_name() {
        for source in [
            "func render(_ dates: [Date], DateComponentsFormatter: Maker) {\n  for _ in dates { use(DateComponentsFormatter()) }\n}\n",
            "func render(_ dates: [Date]) {\n  struct DateComponentsFormatter {}\n  for _ in dates { use(DateComponentsFormatter()) }\n}\n",
            "func render(_ dates: [Date]) {\n  let DateFormatter = Maker()\n  for date in dates { use(DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none)) }\n}\n",
        ] {
            assert!(loop_ranges(&[source]).is_empty(), "{source}");
        }
    }

    #[test]
    fn formatter_in_loop_keeps_reporting_the_original_formatters() {
        for name in [
            "DateFormatter",
            "NumberFormatter",
            "ISO8601DateFormatter",
            "ByteCountFormatter",
            "DateComponentsFormatter",
            "RelativeDateTimeFormatter",
            "MeasurementFormatter",
        ] {
            let source = in_loop(&format!("use({name}().string(from: date))"));
            let found = crate::module::settled(FormatterInLoop, &[&source]);

            assert_eq!(found[0].len(), 1, "{name}");
            assert_eq!(
                found[0][0].message,
                format!(
                    "Hoist `{name}()` out of the loop; allocating a Foundation formatter on every iteration is expensive."
                )
            );
            assert_eq!(found[0][0].unless, Some(Query::Global(name.to_string())), "{name}");
        }
    }

    #[test]
    fn formatter_in_loop_yields_the_original_formatters_to_a_type_of_the_same_name() {
        for name in [
            "DateFormatter",
            "NumberFormatter",
            "ISO8601DateFormatter",
            "ByteCountFormatter",
            "DateComponentsFormatter",
            "RelativeDateTimeFormatter",
            "MeasurementFormatter",
        ] {
            let source = in_loop(&format!("use({name}().string(from: date))"));
            for shadow in
                [format!("struct {name} {{}}"), format!("final class {name} {{}}"), format!("typealias {name} = Other")]
            {
                assert!(crate::module::settled(FormatterInLoop, &[&source, &shadow])[0].is_empty(), "{shadow}");
            }
            assert_eq!(crate::module::settled(FormatterInLoop, &[&source, "struct Unrelated {}"])[0].len(), 1);
            let own = format!("struct {name} {{}}\n{source}");
            assert!(crate::module::settled(FormatterInLoop, &[&own])[0].is_empty(), "{name}");
            let hidden =
                format!("func render(_ dates: [Date], {name}: Maker) {{\n  for _ in dates {{ use({name}()) }}\n}}\n");
            assert!(loop_ranges(&[&hidden]).is_empty(), "{name}");
            let qualified = in_loop(&format!("use(Foundation.{name}().string(from: date))"));
            assert_eq!(loop_ranges(&[&qualified]), [format!("Foundation.{name}()")]);
            assert!(crate::module::settled(FormatterInLoop, &[&qualified, "struct Foundation {}"])[0].is_empty());
            let nested = in_loop(&format!("use(Other.{name}().string(from: date))"));
            assert!(loop_ranges(&[&nested]).is_empty(), "{name}");
        }
    }

    #[test]
    fn formatter_in_loop_names_exactly_what_it_covers_in_its_description() {
        let named: Vec<&str> = FormatterInLoop.description().split('`').skip(1).step_by(2).collect();

        assert_eq!(
            named,
            [
                "DateFormatter",
                "NumberFormatter",
                "ISO8601DateFormatter",
                "ByteCountFormatter",
                "DateComponentsFormatter",
                "RelativeDateTimeFormatter",
                "MeasurementFormatter",
                "DateIntervalFormatter",
                "ListFormatter",
                "PersonNameComponentsFormatter",
                "DateFormatter.localizedString(from:dateStyle:timeStyle:)",
                "NumberFormatter.localizedString(from:number:)",
            ]
        );
    }

    #[test]
    fn formatter_in_loop_reports_list_formatter_and_respects_shadowing() {
        let source = in_loop("use(ListFormatter().string(from: dates))");
        let qualified = in_loop("use(Foundation.ListFormatter().string(from: dates))");

        assert_eq!(loop_ranges(&[&source]), ["ListFormatter()"]);
        assert_eq!(loop_ranges(&[&qualified]), ["Foundation.ListFormatter()"]);
        assert!(crate::module::settled(FormatterInLoop, &[&source, "struct ListFormatter {}"])[0].is_empty());
        assert_eq!(crate::module::settled(FormatterInLoop, &[&source, "struct Unrelated {}"])[0].len(), 1);
    }

    #[test]
    fn formatter_in_loop_with_an_explicit_init_call_reports_the_construction() {
        for name in [
            "DateComponentsFormatter",
            "RelativeDateTimeFormatter",
            "DateFormatter",
            "NumberFormatter",
            "ISO8601DateFormatter",
            "Foundation.DateComponentsFormatter",
            "Foundation.DateFormatter",
        ] {
            let source = in_loop(&format!("use({name}.init().string(from: date))"));
            let spelled = format!("{name}.init()");
            assert_eq!(loop_ranges(&[&source]), [spelled], "{name}");
            let short = in_loop(&format!("use({name}().string(from: date))"));
            assert_eq!(loop_ranges(&[&short]), [format!("{name}()")], "{name}");
        }
        let outside = "func render(_ date: Date) -> String {\n  DateComponentsFormatter.init().string(from: date)\n}\n";
        assert!(loop_ranges(&[outside]).is_empty());
        let shadowed = in_loop("use(DateComponentsFormatter.init().string(from: date))");
        assert!(
            crate::module::settled(FormatterInLoop, &[&shadowed, "struct DateComponentsFormatter {}"])[0].is_empty()
        );
        let other = in_loop("use(Cache.init().string(from: date))");
        assert!(loop_ranges(&[&other]).is_empty());
    }
}
