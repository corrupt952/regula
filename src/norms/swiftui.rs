use super::control_flow::has_comment_between;
use super::nodes::{closure_parameters, code_slice, last_code_token, node_text, unquoted};
use super::{removal_of, strings};
use crate::module::{Query, type_path};
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::project::{Family, Introduced, Version};
use crate::swiftparse::parser::DeclKind;
use crate::syntax::{Context, DeclKind as SourceDeclKind, LanguageMode, NodeKind, SourceFile};
use std::collections::HashSet;

fn swiftui_name(file: &SourceFile, node: usize, name: &'static str) -> Option<(usize, &'static str)> {
    let (token, root) = match *file.code_of(node) {
        [token] => (token, name),
        [module, dot, token] if unquoted(file.code_text(module)) == "SwiftUI" && file.code_text(dot) == "." => {
            (token, "SwiftUI")
        }
        _ => return None,
    };
    (unquoted(file.code_text(token)) == name && !file.bindings().hides(root, file.syntax.nodes[node].start as usize))
        .then_some((token as usize, root))
}

fn framework_type_name(
    file: &SourceFile,
    node: usize,
    name: &'static str,
    module: &'static str,
) -> Option<(usize, &'static str)> {
    let (token, root) = match *file.code_of(node) {
        [token] => (token, name),
        [qualified_module, dot, token]
            if unquoted(file.code_text(qualified_module)) == module && file.code_text(dot) == "." =>
        {
            (token, module)
        }
        _ => return None,
    };
    (unquoted(file.code_text(token)) == name && !file.bindings().hides(root, file.syntax.nodes[node].start as usize))
        .then_some((token as usize, root))
}

fn constructor(file: &SourceFile, call: usize) -> Option<(usize, usize)> {
    let syntax = &file.syntax;
    let [mut callee, arguments] = syntax.children(call).first_chunk()?;
    if syntax.kind(arguments) != NodeKind::ArgumentList {
        return None;
    }
    if syntax.kind(callee) == NodeKind::MemberAccessExpr
        && last_code_token(file, callee).is_some_and(|token| file.token_text(token) == "init")
    {
        callee = syntax.children(callee).first()?;
    }
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        callee = syntax.children(callee).first()?;
    }
    matches!(syntax.kind(callee), NodeKind::DeclReferenceExpr | NodeKind::MemberAccessExpr)
        .then_some((callee, arguments))
}

pub(super) struct AnyView;

impl Norm for AnyView {
    norm_meta! {
        id: "anyview",
        group: Idioms,
        description: "Keep the concrete view type when possible. SwiftUI rebuilds the hierarchy when the type wrapped by `AnyView` changes",
        references: &["https://developer.apple.com/documentation/swiftui/anyview"],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("AnyView") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let types = syntax.of_kind(NodeKind::IdentifierType).chain(syntax.of_kind(NodeKind::MemberType));
        let callees = syntax
            .of_kind(NodeKind::FunctionCallExpr)
            .filter_map(|call| constructor(file, call).map(|(callee, _)| callee));
        for node in types.chain(callees) {
            let Some((name, root)) = swiftui_name(file, node, "AnyView") else { continue };
            let token = &file.tokens[name];
            reporter.report(
                token.start(),
                token.end(),
                "Keep the concrete view type when possible. SwiftUI rebuilds this hierarchy when the type wrapped by `AnyView` changes.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["import SwiftUI\n\nfunc row() -> some View {\n  Text(\"Row\")\n}"]),
            invalid: strings(&[
                "import SwiftUI\n\nfunc row() -> AnyView {\n              ^^^^^^^\n  SwiftUI.AnyView(Text(\"Row\"))\n          ^^^^^^^\n}",
                "import SwiftUI\n\nlet rows: [AnyView] = []\n           ^^^^^^^",
            ]),
            ..Examples::default()
        }
    }
}

fn integer_literal(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    syntax.kind(node) == NodeKind::IntegerLiteralExpr
        || syntax.kind(node) == NodeKind::PrefixOperatorExpr
            && matches!(syntax.children(node).exact(), Some([operand]) if syntax.kind(operand) == NodeKind::IntegerLiteralExpr)
            && file.code_of(node).first().is_some_and(|&token| file.code_text(token) == "-")
}

fn fixed_range(file: &SourceFile, argument: usize) -> bool {
    let syntax = &file.syntax;
    let Some([range]) = syntax.children(argument).exact() else { return false };
    let Some([lower, operator, upper]) = syntax.children(range).exact() else { return false };
    syntax.kind(range) == NodeKind::SequenceExpr
        && syntax.kind(operator) == NodeKind::BinaryOperatorExpr
        && node_text(file, operator) == "..<"
        && integer_literal(file, lower)
        && integer_literal(file, upper)
}

pub(super) struct ForEachIdSelf;

impl Norm for ForEachIdSelf {
    norm_meta! {
        id: "foreach-id-self",
        group: Safety,
        description: r"Give `ForEach` a stable, unique ID. With `id: \.self`, duplicate elements share an ID and a value change can reset the row's state. Half-open integer range literals are allowed",
        references: &["https://developer.apple.com/documentation/swiftui/foreach/init(_:id:content:)"],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("ForEach") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((callee, arguments)) = constructor(file, call) else { continue };
            let Some([data, id]) = syntax.children(arguments).first_chunk() else { continue };
            let &[label, colon, slash, dot, member] = code_slice(file, id) else { continue };
            if unquoted(file.code_text(label)) != "id"
                || ![colon, slash, dot, member]
                    .into_iter()
                    .map(|token| file.code_text(token))
                    .eq([":", "\\", ".", "self"])
                || fixed_range(file, data)
            {
                continue;
            }
            let Some((_, root)) = swiftui_name(file, callee, "ForEach") else { continue };
            reporter.report(
                file.code_token(label).start(),
                file.code_token(member).end(),
                r"Use a stable, unique ID for each element. With `id: \.self`, duplicate values share an ID and changes to a value can reset its row's state.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Item {\n  let id: Int\n  let title: String\n}\n\nfunc rows(_ items: [Item]) -> some View {\n  ForEach(items, id: \\.id) { Text($0.title) }\n}",
                "import SwiftUI\n\nfunc rows() -> some View {\n  ForEach(0..<10) { Text(String($0)) }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nfunc rows(_ items: [String]) -> some View {\n  ForEach(items, id: \\.self) { Text($0) }\n                 ^^^^^^^^^^\n}",
                "import SwiftUI\n\nfunc rows(_ items: [String]) -> some View {\n  SwiftUI.ForEach(items, id: \\.self, content: { Text($0) })\n                         ^^^^^^^^^^\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn generic_shadows(file: &SourceFile, declaration: usize, name: &str) -> bool {
    let syntax = &file.syntax;
    std::iter::once(declaration)
        .chain(syntax.ancestors(declaration))
        .filter_map(|owner| {
            syntax.children(owner).into_iter().find(|&part| syntax.kind(part) == NodeKind::GenericParameterClause)
        })
        .flat_map(|clause| syntax.children(clause))
        .filter(|&parameter| syntax.kind(parameter) == NodeKind::GenericParameter)
        .any(|parameter| {
            code_slice(file, parameter)
                .iter()
                .map(|&token| file.code_text(token))
                .take_while(|&text| text != ":")
                .last()
                .is_some_and(|text| unquoted(text) == name)
        })
}

fn view_conformance(file: &SourceFile, declaration: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let clause =
        syntax.children(declaration).into_iter().find(|&part| syntax.kind(part) == NodeKind::InheritanceClause)?;
    let view = |ty| {
        let (_, root) = swiftui_name(file, ty, "View")?;
        (!generic_shadows(file, declaration, root)).then_some(root)
    };
    syntax.children(clause).into_iter().find_map(|entry| {
        let [ty] = syntax.children(entry).exact()?;
        if syntax.kind(ty) == NodeKind::CompositionType {
            syntax.children(ty).into_iter().find_map(view)
        } else {
            view(ty)
        }
    })
}

fn syntax_declaration(file: &SourceFile, declaration: usize) -> Option<usize> {
    let decl = &file.decls[declaration];
    let kind = match decl.kind {
        SourceDeclKind::Class => DeclKind::Class,
        SourceDeclKind::Struct => DeclKind::Struct,
        SourceDeclKind::Enum => DeclKind::Enum,
        SourceDeclKind::Actor => DeclKind::Actor,
        SourceDeclKind::Extension => DeclKind::Extension,
        _ => return None,
    };
    let keyword = file.tokens[decl.keyword].start();
    file.syntax.of_kind(NodeKind::Decl(kind)).find(|&node| {
        let span = &file.syntax.nodes[node];
        span.start as usize <= keyword && keyword < span.end as usize
    })
}

fn owner_view_root(file: &SourceFile, owner: usize) -> Option<&'static str> {
    let decl = &file.decls[owner];
    if let Some(node) = syntax_declaration(file, owner)
        && let Some(root) = view_conformance(file, node)
    {
        return Some(root);
    }
    if decl.kind != SourceDeclKind::Extension {
        return None;
    }
    let name = decl.name.as_deref()?;
    file.decls.iter().enumerate().find_map(|(index, candidate)| {
        if matches!(
            candidate.kind,
            SourceDeclKind::Class | SourceDeclKind::Struct | SourceDeclKind::Enum | SourceDeclKind::Actor
        ) && candidate.name.as_deref() == Some(name)
        {
            syntax_declaration(file, index).and_then(|node| view_conformance(file, node))
        } else {
            None
        }
    })
}

fn in_closure(file: &SourceFile, node: usize) -> bool {
    file.syntax.ancestors(node).any(|ancestor| file.syntax.kind(ancestor) == NodeKind::ClosureExpr)
}

fn function_calls_within<'a>(
    syntax: &'a crate::syntax::Syntax,
    calls: &'a [usize],
    start: usize,
    end: usize,
) -> impl Iterator<Item = usize> + 'a {
    let first = calls.partition_point(|&call| (syntax.nodes[call].start as usize) < start);
    calls[first..].iter().copied().take_while(move |&call| (syntax.nodes[call].start as usize) < end)
}

pub(super) struct PreferPreviewMacro;

impl Norm for PreferPreviewMacro {
    norm_meta! {
        id: "prefer-preview-macro",
        group: Idioms,
        description: "Prefer SwiftUI's `#Preview` macro to a `PreviewProvider` declaration when the Swift language mode is known. Regula tracks major language modes, so Swift 5 minor versions aren't distinguishable",
        references: &[
            "https://developer.apple.com/documentation/swiftui/preview(_:body:)",
            "https://developer.apple.com/documentation/swiftui/previews-deprecated",
            "https://developer.apple.com/documentation/xcode-release-notes/xcode-15-release-notes",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        // Swift5 and Swift6 are the only known modes that can be used by this
        // norm. SourceFile doesn't retain a Swift 5 minor version, so a 5.9
        // minimum can't be checked more precisely here.
        if !matches!(file.read_in(), LanguageMode::Swift5 | LanguageMode::Swift5BareSlashRegex | LanguageMode::Swift6) {
            return Ok(());
        }
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("PreviewProvider") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for declaration in syntax.of_kinds(&[
            NodeKind::Decl(DeclKind::Class),
            NodeKind::Decl(DeclKind::Struct),
            NodeKind::Decl(DeclKind::Enum),
            NodeKind::Decl(DeclKind::Actor),
        ]) {
            let Some(clause) =
                syntax.children(declaration).into_iter().find(|&part| syntax.kind(part) == NodeKind::InheritanceClause)
            else {
                continue;
            };
            for inherited in syntax.children(clause) {
                let Some([ty]) = syntax.children(inherited).exact() else { continue };
                let Some((token, root)) = framework_type_name(file, ty, "PreviewProvider", "SwiftUI") else {
                    continue;
                };
                if generic_shadows(file, declaration, root) {
                    continue;
                }
                let span = &file.tokens[token];
                reporter.report(
                    span.start(),
                    span.end(),
                    "Replace this `PreviewProvider` with SwiftUI's `#Preview` macro.",
                );
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            path: Some("Package.swift".to_string()),
            valid: strings(&[
                "// swift-tools-version: 5.9\nimport SwiftUI\n\n#Preview {\n  Text(\"Hello\")\n}",
                "// swift-tools-version: 5.9\nstruct PreviewProvider {}\nstruct LocalPreview: PreviewProvider {}",
            ]),
            invalid: strings(&[
                "// swift-tools-version: 5.9\nimport SwiftUI\n\nstruct Legacy_Previews: PreviewProvider {\n                        ^^^^^^^^^^^^^^^\n  static var previews: some View { Text(\"Hello\") }\n}",
                "// swift-tools-version: 5.9\nstruct Legacy_Previews: SwiftUI.PreviewProvider {\n                                ^^^^^^^^^^^^^^^\n  static var previews: some View { Text(\"Hello\") }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct ExpensiveInitInBody;

impl Norm for ExpensiveInitInBody {
    norm_meta! {
        id: "expensive-init-in-body",
        group: Lint,
        description: "Reuse a `DateFormatter` instead of creating one directly in a SwiftUI `View.body`; nested closures are ignored because they may run later",
        references: &[
            "https://developer.apple.com/documentation/xcode/understanding-and-improving-swiftui-performance",
            "https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/DataFormatting/Articles/dfDateFormatting10_4.html",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("DateFormatter") || !file.text.contains("View") || !file.text.contains("body") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut calls: Vec<_> = syntax.of_kind(NodeKind::FunctionCallExpr).collect();
        calls.sort_unstable_by_key(|&call| syntax.nodes[call].start);
        for property in &file.decls {
            if property.kind != SourceDeclKind::Var
                || property.name.as_deref() != Some("body")
                || !property.computed
                || property.is_static()
            {
                continue;
            }
            let Some(owner) = property.parent else { continue };
            let Some(view_root) = owner_view_root(file, owner) else { continue };
            let Some((open, close)) = property.body else { continue };
            let start = file.tokens[open].end();
            let end = file.tokens[close].start();
            for call in function_calls_within(syntax, &calls, start, end) {
                let node = &syntax.nodes[call];
                if (node.end as usize) > end || in_closure(file, call) {
                    continue;
                }
                if syntax.ancestors(call).any(|ancestor| syntax.kind(ancestor) == NodeKind::Decl(DeclKind::Func)) {
                    continue;
                }
                let Some((callee, arguments)) = constructor(file, call) else { continue };
                if !syntax.children(arguments).is_empty() {
                    continue;
                }
                let Some((token, root)) = framework_type_name(file, callee, "DateFormatter", "Foundation") else {
                    continue;
                };
                let span = &file.tokens[token];
                reporter.report(
                    span.start(),
                    span.end(),
                    "Reuse a `DateFormatter` from a stored property or helper instead of creating one while evaluating `View.body`.",
                );
                reporter.unless(Query::Global(view_root.to_string()));
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  static let formatter = DateFormatter()\n  var body: some View { Text(Self.formatter.string(from: Date())) }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Button(\"Format\") { _ = DateFormatter() }\n  }\n}",
                "import Foundation\n\nlet formatter = DateFormatter()\n\nfunc format(_ date: Date) -> String {\n  formatter.string(from: date)\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(DateFormatter().string(from: Date()))\n         ^^^^^^^^^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(Foundation.DateFormatter().string(from: Date()))\n                    ^^^^^^^^^^^^^\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn is_uuid_creation(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(node) {
        NodeKind::FunctionCallExpr => {
            let Some((callee, arguments)) = constructor(file, node) else { return false };
            if !syntax.children(arguments).is_empty() {
                return false;
            }
            let name = node_text(file, callee).trim();
            name == "UUID" || name == "Foundation.UUID"
        }
        NodeKind::MemberAccessExpr => {
            let parts = syntax.children(node);
            let Some(base) = parts.first() else { return false };
            node_text(file, node).rsplit('.').next().map(str::trim) == Some("uuidString")
                && is_uuid_creation(file, base)
        }
        _ => false,
    }
}

pub(super) struct SwiftUiIdUuid;

impl Norm for SwiftUiIdUuid {
    norm_meta! {
        id: "swiftui-id-uuid",
        group: Safety,
        description: "Avoid `.id(UUID())` inside a SwiftUI `View.body`; generating a fresh `UUID` on every body evaluation destroys and recreates the subtree and resets its `@State`",
        references: &["https://developer.apple.com/documentation/swiftui/view/id(_:)"],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("UUID(") || !file.text.contains(".id(") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut calls: Vec<_> = syntax.of_kind(NodeKind::FunctionCallExpr).collect();
        calls.sort_unstable_by_key(|&call| syntax.nodes[call].start);
        for property in &file.decls {
            if property.kind != SourceDeclKind::Var
                || property.name.as_deref() != Some("body")
                || !property.computed
                || property.is_static()
            {
                continue;
            }
            let Some(owner) = property.parent else { continue };
            let Some(view_root) = owner_view_root(file, owner) else { continue };
            let Some((open, close)) = property.body else { continue };
            let start = file.tokens[open].end();
            let end = file.tokens[close].start();
            for call in function_calls_within(syntax, &calls, start, end) {
                let node = &syntax.nodes[call];
                if (node.end as usize) > end {
                    continue;
                }
                if syntax.ancestors(call).any(|ancestor| syntax.kind(ancestor) == NodeKind::Decl(DeclKind::Func)) {
                    continue;
                }
                let parts = syntax.children(call);
                let Some(callee) = parts.first() else { continue };
                if syntax.kind(callee) != NodeKind::MemberAccessExpr
                    || node_text(file, callee).rsplit('.').next().map(str::trim) != Some("id")
                {
                    continue;
                }
                let Some(list) = parts.iter().find(|&c| syntax.kind(c) == NodeKind::ArgumentList) else { continue };
                let args: Vec<usize> =
                    syntax.children(list).into_iter().filter(|&c| syntax.kind(c) == NodeKind::LabeledExpr).collect();
                if args.len() != 1 {
                    continue;
                }
                let Some(arg_val) = syntax.children(args[0]).last() else { continue };
                if !is_uuid_creation(file, arg_val) {
                    continue;
                }
                let val_node = syntax.nodes[arg_val];
                reporter.report(
                    val_node.start as usize,
                    val_node.end as usize,
                    "Do not pass a fresh `UUID()` to `.id(_:)` in `View.body`; use a stable identifier so SwiftUI does not destroy and recreate the view on every update.",
                );
                reporter.unless(Query::Global(view_root.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  let itemID: UUID\n  var body: some View {\n    Text(\"Row\").id(itemID)\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  @State private var token = UUID()\n  var body: some View {\n    VStack { Text(\"Row\").id(token) }\n  }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Text(\"Row\").id(UUID())\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    VStack {\n      Text(\"Row\").id(UUID().uuidString)\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct RedundantMainActorOnView;

impl Norm for RedundantMainActorOnView {
    norm_meta! {
        id: "redundant-main-actor-on-view",
        group: Concurrency,
        known_problems: &[
            "The `View` protocol isolates its conformers to the main actor in the SDKs of Xcode 16 and later (iOS 18, macOS 15); with an older SDK only `body` is isolated, so removing `@MainActor` there changes the isolation of the type's other members. regula does not read which SDK the project builds with, so the fix is unsafe.",
        ],
        description: "Omit `@MainActor` when a type declares its SwiftUI `View` conformance in its own inheritance clause. That conformance already isolates the type to the main actor",
        references: &["https://developer.apple.com/documentation/swiftui/view"],
        source: Community,
        on_by_default: true,
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("@MainActor") || !file.text.contains("View") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for attribute in syntax.of_kind(NodeKind::Attribute) {
            let [token] = *file.code_of(attribute) else { continue };
            if file.code_text(token) != "@MainActor" {
                continue;
            }
            let Some(declaration) = syntax.parent(attribute) else { continue };
            if !matches!(
                syntax.kind(declaration),
                NodeKind::Decl(DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor)
            ) {
                continue;
            }
            let span = file.code_token(token);
            if file.bindings().hides("MainActor", span.start()) || generic_shadows(file, declaration, "MainActor") {
                continue;
            }
            let Some(root) = view_conformance(file, declaration) else { continue };
            let edit = removal_of(file, token as usize);
            let fix = if has_comment_between(file, edit.start, edit.end) { Vec::new() } else { vec![edit] };
            reporter.report_with_fix(
                span.start(),
                span.end(),
                "Remove `@MainActor`; the SwiftUI `View` conformance already isolates this type to the main actor.",
                fix,
            );
            reporter.unless(Query::Global(root.to_string()));
            reporter.unless(Query::Global("MainActor".to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}",
                "import SwiftUI\n\n@MainActor struct Row {}\n\nextension Row: View {\n  var body: some View { Text(\"Row\") }\n}",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\n@MainActor\n^^^^^^^^^^\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}",
                "import SwiftUI\n\n@MainActor struct Row: SwiftUI.View {\n^^^^^^^^^^\n  var body: some View { Text(\"Row\") }\n}",
            ]),
            fixed: vec![
                (
                    "import SwiftUI\n\n@MainActor\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                    "import SwiftUI\n\nstruct Row: View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                ),
                (
                    "import SwiftUI\n\n@MainActor struct Row: SwiftUI.View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                    "import SwiftUI\n\nstruct Row: SwiftUI.View {\n  var body: some View { Text(\"Row\") }\n}\n".to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

fn modifier_call(file: &SourceFile, call: usize) -> Option<(usize, usize)> {
    let syntax = &file.syntax;
    if syntax.kind(call) != NodeKind::FunctionCallExpr {
        return None;
    }
    let member = syntax.children(call).first()?;
    if syntax.kind(member) != NodeKind::MemberAccessExpr {
        return None;
    }
    let [receiver] = syntax.children(member).exact()?;
    let [.., dot, name] = *file.code_of(member) else { return None };
    (file.code_text(dot) == ".").then_some((receiver, name as usize))
}

fn call_name(file: &SourceFile, call: usize, name: &'static str) -> Option<(usize, &'static str)> {
    let syntax = &file.syntax;
    let mut callee = syntax.children(call).first()?;
    if syntax.kind(callee) == NodeKind::MemberAccessExpr
        && last_code_token(file, callee).is_some_and(|token| unquoted(file.token_text(token)) == "init")
    {
        callee = syntax.children(callee).first()?;
    }
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        callee = syntax.children(callee).first()?;
    }
    swiftui_name(file, callee, name)
}

fn argument_label(file: &SourceFile, argument: usize) -> Option<&str> {
    let [label, colon, ..] = code_slice(file, argument) else { return None };
    (file.code_text(*colon) == ":").then(|| unquoted(file.code_text(*label)))
}

fn argument_value(file: &SourceFile, argument: usize) -> Option<usize> {
    file.syntax.children(argument).last()
}

fn closure_argument(file: &SourceFile, argument: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax.children(argument).into_iter().find(|&child| syntax.kind(child) == NodeKind::ClosureExpr)
}

fn call_arguments(file: &SourceFile, call: usize) -> Option<usize> {
    file.syntax.children(call).into_iter().find(|&child| file.syntax.kind(child) == NodeKind::ArgumentList)
}

fn has_argument_label(file: &SourceFile, call: usize, label: &str) -> bool {
    call_arguments(file, call).is_some_and(|arguments| {
        file.syntax.children(arguments).into_iter().any(|argument| argument_label(file, argument) == Some(label))
    })
}

fn labeled_closure(file: &SourceFile, call: usize, label: &str, legacy_arguments: &[&str]) -> Option<usize> {
    let syntax = &file.syntax;
    if let Some(arguments) = call_arguments(file, call)
        && let Some(closure) = syntax.children(arguments).into_iter().find_map(|argument| {
            (argument_label(file, argument) == Some(label)).then(|| closure_argument(file, argument)).flatten()
        })
    {
        return Some(closure);
    }
    let children = syntax.children(call);
    if let Some(closure) = children.into_iter().find_map(|child| {
        (syntax.kind(child) == NodeKind::TrailingClosure && argument_label(file, child) == Some(label))
            .then(|| closure_argument(file, child))
            .flatten()
    }) {
        return Some(closure);
    }
    if legacy_arguments.iter().any(|&required| has_argument_label(file, call, required)) {
        return children.into_iter().find(|&child| syntax.kind(child) == NodeKind::ClosureExpr);
    }
    None
}

fn closure_has_text(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    syntax
        .of_kind_within(NodeKind::FunctionCallExpr, closure)
        .any(|call| call_name(file, call, "Text").is_some() || call_name(file, call, "Label").is_some())
        || syntax.of_kind_within(NodeKind::StringLiteralExpr, closure).any(|string| {
            !syntax
                .ancestors(string)
                .take_while(|&ancestor| ancestor != closure)
                .any(|ancestor| syntax.kind(ancestor) == NodeKind::FunctionCallExpr)
        })
}

fn call_has_string_title(file: &SourceFile, call: usize) -> bool {
    let Some(arguments) = call_arguments(file, call) else { return false };
    file.syntax.children(arguments).first().is_some_and(|argument| unlabeled_string(file, argument).is_some())
}

fn unlabeled_string(file: &SourceFile, argument: usize) -> Option<usize> {
    let value = argument_value(file, argument)?;
    (argument_label(file, argument).is_none() && file.syntax.kind(value) == NodeKind::StringLiteralExpr)
        .then_some(value)
}

fn hidden_is_literal_true(file: &SourceFile, call: usize, label: Option<&str>) -> bool {
    let Some(arguments) = call_arguments(file, call) else { return false };
    let values: Vec<_> = file.syntax.children(arguments).into_iter().collect();
    let hidden = match label {
        Some(label) => values.iter().copied().find(|&argument| argument_label(file, argument) == Some(label)),
        None => values.first().copied(),
    };
    let Some(hidden) = hidden.and_then(|argument| argument_value(file, argument)) else { return false };
    if file.syntax.kind(hidden) != NodeKind::BooleanLiteralExpr || node_text(file, hidden) != "true" {
        return false;
    }
    let Some(enabled) = values.into_iter().find(|&argument| argument_label(file, argument) == Some("isEnabled")) else {
        return true;
    };
    argument_value(file, enabled).is_some_and(|value| {
        file.syntax.kind(value) == NodeKind::BooleanLiteralExpr && node_text(file, value) == "true"
    })
}

fn accessibility_modifier_exempts(file: &SourceFile, call: usize) -> bool {
    let Some((_, member)) = modifier_call(file, call) else { return false };
    match unquoted(file.token_text(member)) {
        "accessibilityLabel" => true,
        "accessibilityHidden" => hidden_is_literal_true(file, call, None),
        "accessibility" => {
            let Some(arguments) = call_arguments(file, call) else { return false };
            file.syntax.children(arguments).into_iter().any(|argument| match argument_label(file, argument) {
                Some("label") => true,
                Some("hidden") => hidden_is_literal_true(file, call, Some("hidden")),
                _ => false,
            })
        }
        _ => false,
    }
}

fn modifier_chain_exempts(file: &SourceFile, receiver: usize) -> bool {
    let mut current = receiver;
    while let Some(call) = next_modifier(file, current) {
        if accessibility_modifier_exempts(file, call) {
            return true;
        }
        current = call;
    }
    false
}

fn inside_closure(file: &SourceFile, node: usize, closure: usize) -> bool {
    file.syntax.ancestors(node).any(|ancestor| ancestor == closure)
}

fn container_context_exempts(file: &SourceFile, image_call: usize) -> bool {
    let syntax = &file.syntax;
    for container in
        syntax.ancestors(image_call).filter(|&ancestor| syntax.kind(ancestor) == NodeKind::FunctionCallExpr)
    {
        if call_name(file, container, "NavigationLink").is_some() {
            return true;
        }
        if call_name(file, container, "Label").is_some()
            && labeled_closure(file, container, "icon", &[])
                .is_some_and(|closure| inside_closure(file, image_call, closure))
        {
            return true;
        }
        if call_name(file, container, "Button").is_none() {
            continue;
        }
        let Some(label) = labeled_closure(file, container, "label", &["action"]) else {
            continue;
        };
        if !inside_closure(file, image_call, label) {
            continue;
        }
        if modifier_chain_exempts(file, container)
            || call_has_string_title(file, container)
            || closure_has_text(file, label)
        {
            return true;
        }
    }
    false
}

fn image_chain_exempts(file: &SourceFile, call: usize) -> bool {
    let mut current = call;
    while let Some(modifier) = next_modifier(file, current) {
        if accessibility_modifier_exempts(file, modifier) {
            return true;
        }
        current = modifier;
    }
    false
}

pub(super) struct AccessibilityImageLabel;

impl Norm for AccessibilityImageLabel {
    norm_meta! {
        id: "accessibility-image-label",
        group: Safety,
        description: "Give contextual SwiftUI images an accessibility label or mark them decorative. SwiftUI exposes images to accessibility by default, so this norm is enabled by default to prevent asset names from becoming their spoken labels",
        references: &[
            "https://developer.apple.com/documentation/swiftui/image",
            "https://developer.apple.com/documentation/swiftui/view/accessibilitylabel(_:)",
            "https://developer.apple.com/documentation/swiftui/view/accessibilityhidden(_:)",
            "https://realm.github.io/SwiftLint/accessibility_label_for_image.html",
            "https://biomejs.dev/linter/rules/use-alt-text/",
        ],
        source: Community,
        // Apple exposes Image to accessibility by default; the local corpus scan found 466 findings in 15 OSS repositories.
        on_by_default: true,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the syntax tree decides")]
        if !file.text.contains("Image") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let has_swiftui_import = imports_swiftui(file);
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((callee, arguments)) = constructor(file, call) else { continue };
            let Some((token, root)) = swiftui_name(file, callee, "Image") else { continue };
            if root != "SwiftUI" && !has_swiftui_import {
                continue;
            }
            let image_arguments = syntax.children(arguments);
            if image_arguments.first().is_some_and(|argument| argument_label(file, argument) == Some("decorative"))
                || image_arguments.iter().any(|argument| argument_label(file, argument) == Some("label"))
                || image_chain_exempts(file, call)
                || container_context_exempts(file, call)
            {
                continue;
            }
            let span = &file.tokens[token];
            reporter.report(
                span.start(),
                span.end(),
                "Give this SwiftUI image an accessibility label or mark it decorative.",
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Image(decorative: \"divider\")\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    SwiftUI.Image(\"avatar\", label: Text(\"Account avatar\"))\n  }\n}",
                "import SwiftUI\n\nLabel {\n  Text(\"Connected\")\n} icon: {\n  Image(systemName: \"checkmark.circle\")\n}",
                "import SwiftUI\n\nImage(\"spacer\")\n  .accessibilityHidden(true)",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    Image(\"banner\")\n    ^^^^^\n  }\n}",
                "import SwiftUI\n\nstruct Row: View {\n  var body: some View {\n    SwiftUI.Image(systemName: \"bell\")\n            ^^^^^\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn grouped_expression(file: &SourceFile, tuple: usize) -> Option<usize> {
    let syntax = &file.syntax;
    if syntax.kind(tuple) != NodeKind::TupleExpr {
        return None;
    }
    let [item] = syntax.children(tuple).exact()?;
    let [value] = syntax.children(item).exact()?;
    let [_, inner @ .., _] = file.code_of(tuple) else { return None };
    (inner == file.code_of(value)).then_some(value)
}

fn next_modifier(file: &SourceFile, mut receiver: usize) -> Option<usize> {
    let syntax = &file.syntax;
    loop {
        let parent = syntax.parent(receiver)?;
        if syntax.children(parent).first() != Some(receiver) {
            return None;
        }
        receiver = match syntax.kind(parent) {
            NodeKind::MemberAccessExpr => {
                let call = syntax.parent(parent)?;
                return (syntax.children(call).first() == Some(parent) && modifier_call(file, call).is_some())
                    .then_some(call);
            }
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => parent,
            NodeKind::LabeledExpr => {
                let tuple = syntax.parent(parent)?;
                if grouped_expression(file, tuple) != Some(receiver) {
                    return None;
                }
                tuple
            }
            _ => return None,
        };
    }
}

fn with_button_trait(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let Some([_, arguments]) = syntax.children(call).first_chunk() else { return false };
    if syntax.kind(arguments) != NodeKind::ArgumentList {
        return false;
    }
    let Some([argument]) = syntax.children(arguments).exact() else { return false };
    let Some([value]) = syntax.children(argument).exact() else { return false };
    let is_button = |expression| {
        let [dot, name] = *file.code_of(expression) else { return false };
        syntax.kind(expression) == NodeKind::MemberAccessExpr
            && file.code_text(dot) == "."
            && unquoted(file.code_text(name)) == "isButton"
    };
    is_button(value)
        || syntax.kind(value) == NodeKind::CollectionExpr && syntax.children(value).into_iter().any(is_button)
}

fn accessible_chain(file: &SourceFile, tap: usize) -> bool {
    let syntax = &file.syntax;
    let mut call = std::iter::successors(Some(tap), |&node| next_modifier(file, node)).last().unwrap_or(tap);
    while let Some((mut receiver, name)) = modifier_call(file, call) {
        match unquoted(file.token_text(name)) {
            "accessibilityAction" => return true,
            "accessibilityAddTraits" if with_button_trait(file, call) => return true,
            _ => {}
        }
        loop {
            receiver = match syntax.kind(receiver) {
                NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
                    let Some(base) = syntax.children(receiver).first() else { return false };
                    base
                }
                NodeKind::TupleExpr => {
                    let Some(value) = grouped_expression(file, receiver) else { return false };
                    value
                }
                _ => break,
            };
        }
        call = receiver;
    }
    call_name(file, call, "Button").is_some()
}

pub(super) struct AccessibilityTapGesture;

impl Norm for AccessibilityTapGesture {
    norm_meta! {
        id: "accessibility-tap-gesture",
        group: Safety,
        description: "Give a view with `.onTapGesture` the button trait using `.accessibilityAddTraits(.isButton)` or provide an `.accessibilityAction` on the same modifier chain",
        references: &[
            "https://realm.github.io/SwiftLint/accessibility_trait_for_button.html",
            "https://biomejs.dev/linter/rules/use-key-with-click-events/javascript/",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("onTapGesture") {
            return Ok(());
        }
        for call in file.syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((_, name)) = modifier_call(file, call) else { continue };
            if unquoted(file.token_text(name)) == "onTapGesture" && !accessible_chain(file, call) {
                let token = &file.tokens[name];
                reporter.report(
                    token.start(),
                    token.end(),
                    "Add `.accessibilityAddTraits(.isButton)` or `.accessibilityAction` to this view so assistive technologies can identify or activate it.",
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nText(\"Open\")\n  .onTapGesture { open() }\n  .accessibilityAddTraits(.isButton)",
                "import SwiftUI\n\nText(\"Open\")\n  .accessibilityAddTraits([.isHeader, .isButton])\n  .padding()\n  .onTapGesture { open() }",
                "import SwiftUI\n\nText(\"Open\")\n  .accessibilityAction { open() }\n  .onTapGesture(perform: open)",
                "import SwiftUI\n\nButton(\"Open\") { open() }\n  .padding()\n  .onTapGesture { track() }",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nText(\"Open\")\n  .onTapGesture { open() }\n   ^^^^^^^^^^^^",
                "import SwiftUI\n\nText(\"Open\")\n  .onTapGesture(perform: open)\n   ^^^^^^^^^^^^\n  .accessibilityAddTraits(.isHeader)",
            ]),
            ..Examples::default()
        }
    }
}

const DEPRECATED_SWIFTUI_APIS: [&str; 4] = ["foregroundColor", "cornerRadius", "NavigationView", "onChange"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeprecatedSwiftUiApi {
    ForegroundColor,
    CornerRadius,
    NavigationView,
    OnChange,
}

impl DeprecatedSwiftUiApi {
    fn named(name: &str) -> Option<Self> {
        match name {
            "foregroundColor" => Some(Self::ForegroundColor),
            "cornerRadius" => Some(Self::CornerRadius),
            "NavigationView" => Some(Self::NavigationView),
            "onChange" => Some(Self::OnChange),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::ForegroundColor => "foregroundColor",
            Self::CornerRadius => "cornerRadius",
            Self::NavigationView => "NavigationView",
            Self::OnChange => "onChange",
        }
    }

    const fn introduced(self) -> Introduced {
        match self {
            Self::ForegroundColor => {
                Introduced::new(Version::new(12, 0), Version::new(15, 0), Version::new(15, 0), Version::new(8, 0))
                    .with_platform(Family::Catalyst, Version::new(15, 0))
            }
            Self::CornerRadius => {
                Introduced::new(Version::new(10, 15), Version::new(13, 0), Version::new(13, 0), Version::new(6, 0))
                    .with_platform(Family::Catalyst, Version::new(13, 0))
            }
            Self::NavigationView => {
                Introduced::new(Version::new(13, 0), Version::new(16, 0), Version::new(16, 0), Version::new(9, 0))
                    .with_platform(Family::Catalyst, Version::new(16, 0))
            }
            Self::OnChange => {
                Introduced::new(Version::new(14, 0), Version::new(17, 0), Version::new(17, 0), Version::new(10, 0))
                    .with_platform(Family::Catalyst, Version::new(17, 0))
            }
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::ForegroundColor => "Use `foregroundStyle(_:)` instead of `foregroundColor(_:)`.",
            Self::CornerRadius => "Use `clipShape(RoundedRectangle(cornerRadius: ...))` instead of `cornerRadius(_:)`.",
            Self::NavigationView => {
                "Use `NavigationStack` for stack navigation or `NavigationSplitView` for column navigation instead of `NavigationView`."
            }
            Self::OnChange => {
                "Use the zero- or two-parameter `onChange(of:initial:_:)` closure instead of the deprecated one-parameter form."
            }
        }
    }
}

fn imports_swiftui(file: &SourceFile) -> bool {
    file.decls.iter().any(|decl| {
        decl.kind == SourceDeclKind::Import
            && decl.name.as_deref().is_some_and(|name| name.split('.').next() == Some("SwiftUI"))
    })
}

fn qualified_swiftui(file: &SourceFile, node: usize) -> bool {
    let [module, dot, ..] = code_slice(file, node) else { return false };
    unquoted(file.code_text(*module)) == "SwiftUI" && file.code_text(*dot) == "."
}

fn swiftui_root(file: &SourceFile, root: &str) -> bool {
    root == "SwiftUI" || imports_swiftui(file)
}

fn closure_parameter_count(file: &SourceFile, closure: usize) -> usize {
    let syntax = &file.syntax;
    syntax
        .children(closure)
        .into_iter()
        .find(|&part| syntax.kind(part) == NodeKind::ClosureSignature)
        .and_then(|signature| {
            syntax.children(signature).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureParameterClause)
        })
        .map_or(0, |parameters| closure_parameters(file, parameters).len())
}

fn deprecated_on_change(file: &SourceFile, call: usize) -> bool {
    if has_argument_label(file, call, "initial") {
        return false;
    }
    if has_argument_label(file, call, "perform") {
        return true;
    }
    let syntax = &file.syntax;
    let Some(closure) = syntax.children(call).into_iter().find_map(|child| match syntax.kind(child) {
        NodeKind::ClosureExpr => Some(child),
        NodeKind::TrailingClosure => closure_argument(file, child),
        _ => None,
    }) else {
        return false;
    };
    let has_parameter_list =
        syntax.children(closure).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureSignature).is_some_and(
            |signature| {
                syntax.children(signature).into_iter().any(|part| syntax.kind(part) == NodeKind::ClosureParameterClause)
            },
        );
    if has_parameter_list {
        return closure_parameter_count(file, closure) == 1;
    }
    let uses_shorthand = |name| {
        syntax.of_kind_within(NodeKind::DeclReferenceExpr, closure).any(|reference| {
            !syntax
                .ancestors(reference)
                .take_while(|&ancestor| ancestor != closure)
                .any(|ancestor| syntax.kind(ancestor) == NodeKind::ClosureExpr)
                && node_text(file, reference) == name
        })
    };
    uses_shorthand("$0") && !uses_shorthand("$1")
}

fn shadows_member(file: &SourceFile, name: &str, at: usize) -> bool {
    file.bindings().declared_by(name, at).is_some_and(|index| file.decls[index].context == Context::TypeBody)
}

fn report_deprecated_swiftui_api(reporter: &mut Reporter, file: &SourceFile, token: usize, api: DeprecatedSwiftUiApi) {
    let token = &file.tokens[token];
    reporter.report(token.start(), token.end(), api.message());
    reporter.unless(Query::NotDeployedFrom(api.introduced()));
}

pub(super) struct DeprecatedSwiftUiApiNorm;

impl Norm for DeprecatedSwiftUiApiNorm {
    norm_meta! {
        id: "deprecated-swiftui-api",
        example_target: crate::norm::ExampleTarget { deployed: true, ..crate::norm::ExampleTarget::PLAIN },
        group: Idioms,
        description: "Use supported SwiftUI replacements for deprecated APIs when the replacement is available on every deployment target in the file (option: apis)",
        references: &[
            "https://developer.apple.com/documentation/swiftui/view/foregroundcolor(_:)",
            "https://developer.apple.com/documentation/swiftui/view/cornerradius(_:antialiased:)",
            "https://developer.apple.com/documentation/swiftui/navigationview",
            "https://developer.apple.com/documentation/swiftui/view/onchange(of:perform:)",
            "https://developer.apple.com/documentation/swiftui/migrating-to-new-navigation-types",
        ],
        source: Community,
        on_by_default: true,
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let selected = options.strings("apis", &DEPRECATED_SWIFTUI_APIS);
        if selected.is_empty() {
            return Ok(());
        }
        let imports_swiftui = imports_swiftui(file);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if (!imports_swiftui && !file.text.contains("SwiftUI")) || !selected.iter().any(|name| file.text.contains(name))
        {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut reported = HashSet::new();
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            if let Some((receiver, token)) = modifier_call(file, call) {
                let name = unquoted(file.token_text(token));
                let Some(
                    api @ (DeprecatedSwiftUiApi::ForegroundColor
                    | DeprecatedSwiftUiApi::CornerRadius
                    | DeprecatedSwiftUiApi::OnChange),
                ) = DeprecatedSwiftUiApi::named(name)
                else {
                    continue;
                };
                if !selected.contains(&api.name())
                    || !(imports_swiftui || qualified_swiftui(file, receiver))
                    || shadows_member(file, name, file.tokens[token].start())
                    || api == DeprecatedSwiftUiApi::OnChange && !deprecated_on_change(file, call)
                    || !reported.insert(token)
                {
                    continue;
                }
                report_deprecated_swiftui_api(reporter, file, token, api);
                continue;
            }
            let Some((token, root)) = [
                DeprecatedSwiftUiApi::ForegroundColor,
                DeprecatedSwiftUiApi::CornerRadius,
                DeprecatedSwiftUiApi::OnChange,
            ]
            .into_iter()
            .filter(|api| selected.contains(&api.name()))
            .find_map(|api| call_name(file, call, api.name())) else {
                continue;
            };
            let Some(api) = DeprecatedSwiftUiApi::named(unquoted(file.token_text(token))) else { continue };
            if !swiftui_root(file, root)
                || api == DeprecatedSwiftUiApi::OnChange && !deprecated_on_change(file, call)
                || !reported.insert(token)
            {
                continue;
            }
            report_deprecated_swiftui_api(reporter, file, token, api);
            reporter.unless(Query::Global(root.to_string()));
        }

        if !selected.contains(&DeprecatedSwiftUiApi::NavigationView.name()) {
            return Ok(());
        }
        let types = syntax.of_kind(NodeKind::IdentifierType).chain(syntax.of_kind(NodeKind::MemberType));
        for node in types {
            let Some((token, root)) = swiftui_name(file, node, "NavigationView") else { continue };
            if !swiftui_root(file, root) || !reported.insert(token) {
                continue;
            }
            report_deprecated_swiftui_api(reporter, file, token, DeprecatedSwiftUiApi::NavigationView);
            reporter.unless(Query::Global(root.to_string()));
        }
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((token, root)) = call_name(file, call, "NavigationView") else { continue };
            if !swiftui_root(file, root) || !reported.insert(token) {
                continue;
            }
            report_deprecated_swiftui_api(reporter, file, token, DeprecatedSwiftUiApi::NavigationView);
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nlet colored = Text(\"Hello\").foregroundStyle(.red)\nlet rounded = Text(\"Card\").clipShape(RoundedRectangle(cornerRadius: 12))\nlet navigation = NavigationStack { Text(\"Home\") }",
                "import SwiftUI\n\nview.onChange(of: value) { oldValue, newValue in print(oldValue, newValue) }\nview.onChange(of: value, initial: true) { print(value) }",
                "let view = SwiftUI.Text(\"Hello\").foregroundStyle(.red)\nlet navigation = SwiftUI.NavigationStack { SwiftUI.Text(\"Home\") }",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nlet colored = Text(\"Hello\").foregroundColor(.red)",
                "import SwiftUI\n\nlet navigation = NavigationView { Text(\"Home\") }",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct SwiftUiTextBundle;

impl Norm for SwiftUiTextBundle {
    norm_meta! {
        id: "swiftui-text-bundle",
        example_target: crate::norm::ExampleTarget { localized_package: true, ..crate::norm::ExampleTarget::PLAIN },
        group: Safety,
        description: "Load SwiftUI titles from the target’s resource bundle in Swift packages that declare a default localization. Title literals in `Text`, `Label`, and `Button` otherwise look up translations in the main bundle; a title with no letter, such as `\"•\"` or `\"42\"`, has nothing to translate and is left alone",
        references: &[
            "https://developer.apple.com/documentation/swiftui/text/init(_:tablename:bundle:comment:)",
            "https://developer.apple.com/documentation/swiftui/label/init(title:icon:)",
            "https://developer.apple.com/documentation/swiftui/button/init(action:label:)",
        ],
        source: Community,
        on_by_default: true,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let imports_swiftui = imports_swiftui(file);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !imports_swiftui && !file.text.contains("SwiftUI") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((callee, arguments)) = constructor(file, call) else { continue };
            let Some(token) = last_code_token(file, callee) else { continue };
            let (name, message) = match unquoted(file.token_text(token)) {
                "Text" => ("Text", "Pass `bundle: .module` to `Text` to load translations from this package."),
                "Label" => (
                    "Label",
                    "Use `Text(..., bundle: .module)` in the `Label` title closure to load translations from this package.",
                ),
                "Button" => (
                    "Button",
                    "Use `Text(..., bundle: .module)` in the `Button` label closure to load translations from this package.",
                ),
                _ => continue,
            };
            let Some((token, root)) = swiftui_name(file, callee, name) else { continue };
            if !imports_swiftui && root != "SwiftUI" {
                continue;
            }
            let arguments = syntax.children(arguments);
            let Some(title) = arguments.first().and_then(|argument| unlabeled_string(file, argument)) else {
                continue;
            };
            let wording = node_text(file, title).trim_matches('#');
            if !wording.chars().any(char::is_alphabetic)
                || arguments.iter().any(|argument| argument_label(file, argument) == Some("bundle"))
            {
                continue;
            }
            let token = &file.tokens[token];
            reporter.report(token.start(), token.end(), message);
            reporter.unless(Query::NotLocalizedPackageTarget);
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nlet title = Text(\"Welcome\", bundle: .module)",
                "import SwiftUI\n\nlet label = Label { Text(\"Favorites\", bundle: .module) } icon: { Image(systemName: \"star\") }",
                "import SwiftUI\n\nlet button = Button { save() } label: { Text(\"Save\", bundle: .module) }",
                "import SwiftUI\n\nlet button = Button(String(localized: \"Save\", bundle: .module)) { save() }",
                "import SwiftUI\n\nlet bullet = Text(\"•\")\nlet count = Text(\"42\")",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nlet title = Text(\"Welcome\")",
                "import SwiftUI\n\nlet button = Button(\"Save\") { save() }",
            ]),
            ..Examples::default()
        }
    }
}

const OBSERVATION_INTRODUCED: Introduced =
    Introduced::new(Version::new(14, 0), Version::new(17, 0), Version::new(17, 0), Version::new(10, 0))
        .with_platform(Family::Catalyst, Version::new(17, 0));

fn attribute_path(file: &SourceFile, attribute: &crate::syntax::Attribute) -> Option<String> {
    let start = file.tokens.get(attribute.first)?.start();
    let end = file.tokens.get(attribute.last)?.end();
    file.text.get(start..end)?.split_whitespace().next()?.split('(').next().map(str::to_string)
}

fn attribute_root(path: &str, name: &str, module: Option<&str>) -> Option<String> {
    let path = path.trim_start_matches('@');
    let mut parts = path.split('.');
    let first = parts.next()?;
    let second = parts.next();
    match (first, second, parts.next(), module) {
        (found, None, None, None) if found == name => Some(name.to_string()),
        (found_module, Some(found), None, Some(module)) if found_module == module && found == name => {
            Some(module.to_string())
        }
        _ => None,
    }
}

fn observable_macro(file: &SourceFile, declaration: &crate::syntax::Decl) -> bool {
    declaration.attributes.iter().any(|attribute| {
        let Some(path) = attribute_path(file, attribute) else { return false };
        let Some(root) = attribute_root(&path, "Observable", None)
            .or_else(|| attribute_root(&path, "Observable", Some("Observation")))
        else {
            return false;
        };
        !file.bindings().hides(&root, file.tokens[attribute.first].start())
    })
}

fn environment_type_name(written: &str) -> Option<String> {
    let path = type_path(written)?;
    let mut components = path.split('.');
    let name = components.next()?.trim_matches('`');
    if components.next().is_some() {
        return None;
    }
    (!name.is_empty()).then(|| name.to_string())
}

fn environment_attribute_root(
    file: &SourceFile,
    attribute: &crate::syntax::Attribute,
    name: &'static str,
) -> Option<&'static str> {
    let path = attribute_path(file, attribute)?;
    let start = file.tokens[attribute.first].start();
    if attribute_root(&path, name, None).is_some() {
        return (imports_swiftui(file) && !file.bindings().hides(name, start)).then_some(name);
    }
    if attribute_root(&path, name, Some("SwiftUI")).is_some() {
        return (!file.bindings().hides("SwiftUI", start)).then_some("SwiftUI");
    }
    None
}

fn environment_attribute_type(file: &SourceFile, attribute: &crate::syntax::Attribute) -> Option<String> {
    let tokens: Vec<&str> =
        file.code_between(attribute.first, attribute.last).map(|token| file.token_text(token)).collect();
    let open = tokens.iter().position(|&token| token == "(")?;
    let close = tokens.iter().rposition(|&token| token == ")")?;
    if open + 1 > close {
        return None;
    }
    let object_type = &tokens[open + 1..close];
    if object_type.len() < 3 || object_type[object_type.len() - 2..] != [".", "self"] {
        return None;
    }
    let written = object_type[..object_type.len() - 2].concat();
    environment_type_name(&written)
}

fn optional_environment_property(property: &crate::syntax::Decl) -> bool {
    property.type_annotation.as_deref().is_some_and(|annotation| {
        let annotation: String = annotation.chars().filter(|character| !character.is_whitespace()).collect();
        if annotation.chars().last().is_some_and(|character| matches!(character, '?' | '!')) {
            return true;
        }
        let annotation = match annotation.split_once('.') {
            Some(("Swift", rest)) => rest,
            _ => &annotation,
        };
        annotation
            .split_once('<')
            .is_some_and(|(name, arguments)| name == "Optional" && arguments.as_bytes().last() == Some(&b'>'))
    })
}

pub(super) struct EnvironmentObjectNeverProvided;

impl Norm for EnvironmentObjectNeverProvided {
    norm_meta! {
        id: "environment-object-never-provided",
        example_target: crate::norm::ExampleTarget { executable: true, ..crate::norm::ExampleTarget::PLAIN },
        scan_needs: crate::module::ScanNeeds::ENVIRONMENT,
        group: Safety,
        description: "Provide each required SwiftUI environment object in an ancestor view hierarchy",
        references: &[
            "https://developer.apple.com/documentation/swiftui/environmentobject",
            "https://developer.apple.com/documentation/swiftui/environment/init%28_%3A%29",
            "https://developer.apple.com/documentation/swiftui/view/environment%28_%3A%29",
        ],
        source: Community,
        on_by_default: true,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the token check below decides")]
        if !file.text.contains("Environment") {
            return Ok(());
        }
        if !file.code.iter().any(|&token| {
            matches!(file.code_text(token), "@EnvironmentObject" | "@Environment" | "EnvironmentObject" | "Environment")
        }) {
            return Ok(());
        }
        for property in file.decls.iter().filter(|decl| decl.kind == SourceDeclKind::Var) {
            for attribute in &property.attributes {
                let start = file.tokens[attribute.first].start();
                let (object_type, root) =
                    if let Some(root) = environment_attribute_root(file, attribute, "EnvironmentObject") {
                        (property.type_annotation.as_deref().and_then(environment_type_name), root)
                    } else if let Some(root) = environment_attribute_root(file, attribute, "Environment") {
                        if optional_environment_property(property) {
                            continue;
                        }
                        (environment_attribute_type(file, attribute), root)
                    } else {
                        continue;
                    };
                let Some(object_type) = object_type else { continue };
                let end = file.tokens[attribute.last].end();
                reporter.report(
                    start,
                    end,
                    format!("Provide `{object_type}` with `.environmentObject(_:)` or `.environment(_:)` in this app's view hierarchy."),
                );
                reporter.unless(Query::Global(root.to_string()));
                reporter.unless(Query::NotExecutableTarget);
                reporter.unless(Query::Not(Box::new(Query::DeclaresType(object_type.clone()))));
                reporter.unless(Query::EnvironmentObjectProvided(object_type));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen { @EnvironmentObject var store: Store }\nWindowGroup { Screen() }.environmentObject(Store())",
                "import SwiftUI\n\n@Observable final class Store {}\nstruct Screen { @Environment(Store.self) private var store: Store? }",
                "import SwiftUI\n\nstruct Screen { @Environment(\\.dismiss) private var dismiss }",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen { @EnvironmentObject var store: Store }",
                "import SwiftUI\n\n@Observable final class Store {}\nstruct Screen { @Environment(Store.self) private var store }",
            ]),
            ..Examples::default()
        }
    }
}

fn owner_type(file: &SourceFile, property: &crate::syntax::Decl) -> Option<(String, String)> {
    let owner = property.parent?;
    let declaration = &file.decls[owner];
    let name = match declaration.kind {
        SourceDeclKind::Class | SourceDeclKind::Struct | SourceDeclKind::Enum | SourceDeclKind::Actor => {
            super::qualified_name(file, owner)
        }
        SourceDeclKind::Extension => declaration.name.clone()?,
        _ => return None,
    };
    let simple = name.rsplit('.').next()?.trim_matches('`').to_string();
    (!simple.is_empty()).then_some((name, simple))
}

fn annotated_type_name(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let text = match trimmed.split_once(' ') {
        Some(("any" | "some", rest)) => rest.trim_start(),
        _ => trimmed,
    };
    let path: String = text
        .chars()
        .take_while(|character| character.is_alphanumeric() || matches!(character, '_' | '.' | '`'))
        .collect();
    if path.chars().any(|character| character == '.') {
        return None;
    }
    let name = path.rsplit('.').next()?.trim_matches('`');
    (!name.is_empty() && name.chars().next()?.is_alphabetic()).then(|| name.to_string())
}

fn property_type_name(file: &SourceFile, property: &crate::syntax::Decl) -> Option<String> {
    if let Some(annotation) = &property.type_annotation {
        return annotated_type_name(annotation);
    }
    let (first, last) = property.value?;
    let tokens: Vec<_> = file.code_between(first, last).map(|token| file.token_text(token)).collect();
    let call = tokens.iter().position(|&token| token == "(")?;
    let path = &tokens[..call];
    if path.is_empty()
        || path.iter().enumerate().any(|(index, token)| {
            if index % 2 == 0 {
                !token.chars().all(|character| character.is_alphanumeric() || character == '_')
            } else {
                *token != "."
            }
        })
    {
        return None;
    }
    annotated_type_name(&path.concat())
}

fn observation_wrapper(path: &str) -> Option<(&'static str, String)> {
    ["StateObject", "ObservedObject", "EnvironmentObject"].into_iter().find_map(|name| {
        let root = attribute_root(path, name, None).or_else(|| attribute_root(path, name, Some("SwiftUI")))?;
        Some((name, root))
    })
}

pub(super) struct PreferObservableMacro;

impl Norm for PreferObservableMacro {
    norm_meta! {
        id: "prefer-observable-macro",
        example_target: crate::norm::ExampleTarget { deployed: true, ..crate::norm::ExampleTarget::PLAIN },
        group: Idioms,
        description: "Prefer Observation’s `@Observable` model and `@State`, `@Bindable`, and `@Environment` data flow when every deployment target supports it; model types must be declared in this run for wrapper findings",
        references: &[
            "https://developer.apple.com/documentation/swiftui/migrating-from-the-observable-object-protocol-to-the-observable-macro",
            "https://developer.apple.com/documentation/observation/observable()",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !["ObservableObject", "Published", "StateObject", "ObservedObject", "EnvironmentObject"]
            .iter()
            .any(|name| file.text.contains(name))
        {
            return Ok(());
        }

        for (index, declaration) in file.decls.iter().enumerate() {
            if declaration.kind != SourceDeclKind::Class
                || declaration.context == Context::CodeBody
                || observable_macro(file, declaration)
            {
                continue;
            }
            let reference = file.tokens[declaration.first].start();
            let combine_qualified = declaration.inherits.as_deref().is_some_and(|inherits| {
                super::bugs::inherited_names(inherits).any(|name| name == "Combine.ObservableObject")
            });
            if file.bindings().hides("ObservableObject", reference) && !combine_qualified
                || combine_qualified && file.bindings().hides("Combine", reference)
            {
                continue;
            }
            let Some(name) = declaration.name.as_deref() else { continue };
            let qualified = super::qualified_name(file, index);
            let token = declaration.name_token.unwrap_or(declaration.keyword);
            let span = &file.tokens[token];
            reporter.report(
                span.start(),
                span.end(),
                format!("Replace `{name}: ObservableObject` with the `@Observable` macro when migrating this model."),
            );
            reporter.unless(Query::Not(Box::new(Query::DeclaresType(name.to_string()))));
            reporter.unless(Query::Not(Box::new(Query::Conforms(qualified, "ObservableObject".to_string()))));
            if combine_qualified {
                reporter.unless(Query::Global("Combine".to_string()));
            } else {
                reporter.unless(Query::Global("ObservableObject".to_string()));
            }
            reporter.unless(Query::NotDeployedFrom(OBSERVATION_INTRODUCED));
        }

        for property in file.decls.iter().filter(|decl| decl.kind == SourceDeclKind::Var) {
            if property.parent.is_some_and(|owner| file.decls[owner].kind == SourceDeclKind::Actor) {
                continue;
            }
            for attribute in &property.attributes {
                let Some(path) = attribute_path(file, attribute) else { continue };
                let Some(root) = attribute_root(&path, "Published", None)
                    .or_else(|| attribute_root(&path, "Published", Some("Combine")))
                else {
                    continue;
                };
                let start = file.tokens[attribute.first].start();
                if file.bindings().hides(&root, start) {
                    continue;
                }
                let Some((owner, simple)) = owner_type(file, property) else { continue };
                let end = file.tokens[attribute.last].end();
                reporter.report(
                    start,
                    end,
                    "Remove `@Published` when migrating its owning `ObservableObject` type to `@Observable`.",
                );
                reporter.unless(Query::Not(Box::new(Query::DeclaresType(simple))));
                reporter.unless(Query::Not(Box::new(Query::Conforms(owner, "ObservableObject".to_string()))));
                reporter.unless(Query::Global("ObservableObject".to_string()));
                reporter.unless(Query::Global(root.to_string()));
                if root == "Combine" {
                    reporter.unless(Query::Global("Combine".to_string()));
                }
                reporter.unless(Query::NotDeployedFrom(OBSERVATION_INTRODUCED));
            }

            for attribute in &property.attributes {
                let Some(path) = attribute_path(file, attribute) else { continue };
                let Some((name, root)) = observation_wrapper(&path) else { continue };
                let start = file.tokens[attribute.first].start();
                if file.bindings().hides(&root, start)
                    || file.bindings().hides("ObservableObject", start)
                    || root != "SwiftUI" && !imports_swiftui(file)
                {
                    continue;
                }
                let Some(model) = property_type_name(file, property) else { continue };
                let end = file.tokens[attribute.last].end();
                let guidance = match name {
                    "StateObject" => "Use `@State` for a view-owned model after migrating its type to `@Observable`.",
                    "ObservedObject" => {
                        "Use a plain property for reads or `@Bindable` when the view needs bindings to an `@Observable` model."
                    }
                    _ => "Use `@Environment(Type.self)` with an `@Observable` model.",
                };
                reporter.report(start, end, guidance);
                reporter.unless(Query::Not(Box::new(Query::DeclaresType(model))));
                reporter.unless(Query::Global("ObservableObject".to_string()));
                reporter.unless(Query::Global(root.to_string()));
                reporter.unless(Query::NotDeployedFrom(OBSERVATION_INTRODUCED));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen: View { @State private var store = Store(); var body: some View { Text(String(store.value)) } }",
                "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen: View { @Bindable var store: Store; var body: some View { Text(String(store.value)) } }",
                "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen: View { @Environment(Store.self) private var store; var body: some View { Text(String(store.value)) } }",
            ]),
            invalid: strings(&[
                "import SwiftUI\n\nfinal class Store: ObservableObject {\n  @Published var value = 0\n}",
                "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen: View { @StateObject private var store = Store(); var body: some View { Text(\"\") } }",
            ]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::module::{Declared, Index, settled};
    use crate::project::{FileTargets, Layout, Package};

    const TEXT_BUNDLE_MANIFEST: &str = r#"
        let package = Package(name: "Demo", defaultLocalization: "en", targets: [
            .target(name: "App", resources: [.process("Resources")]),
            .target(name: "Other")
        ])
    "#;

    fn text_bundle_layout(manifest: &str) -> Layout {
        let mut layout = Layout::default();
        layout.add_package("", Package::read(&SourceFile::parse("Package.swift", manifest.to_string())));
        layout
    }

    fn text_bundle_findings(
        layout: Layout,
        path: &str,
        source: &str,
        other_files: &[(&str, &str)],
    ) -> Vec<crate::norm::Finding> {
        let files: Vec<_> = std::iter::once((path, source))
            .chain(other_files.iter().copied())
            .map(|(path, text)| SourceFile::parse(path, text.to_string()))
            .collect();
        let paths: Vec<_> = std::iter::once(path).chain(other_files.iter().map(|&(path, _)| path)).collect();
        let mut index = Index::build(files.iter().map(Declared::of));
        let (targets, assigned) = layout.file_targets(&paths);
        index.place_files(targets, assigned);
        let mut reporter = Reporter::new(SwiftUiTextBundle.id(), SwiftUiTextBundle.default_severity());
        assert_eq!(SwiftUiTextBundle.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn environment_findings(layout: Layout, sources: &[(&str, &str)]) -> Vec<crate::norm::Finding> {
        let files: Vec<_> = sources.iter().map(|(path, text)| SourceFile::parse(path, (*text).to_string())).collect();
        let paths: Vec<_> = sources.iter().map(|(path, _)| *path).collect();
        let mut index = Index::build(files.iter().map(Declared::of));
        let (targets, assigned) = layout.file_targets(&paths);
        index.place_files(targets, assigned);
        let norm = EnvironmentObjectNeverProvided;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn package_layout(target: &str) -> Layout {
        let manifest = format!("let package = Package(name: \"Demo\", targets: [{target}])");
        let package = Package::read(&SourceFile::parse("Package.swift", manifest));
        let mut layout = Layout::default();
        layout.add_package("", package);
        layout
    }

    fn xcode_app_layout() -> Layout {
        let project = r#"{
            objects = {
                F1 = {isa = PBXFileReference; path = App.swift; sourceTree = "<group>"; };
                B1 = {isa = PBXBuildFile; fileRef = F1; };
                G1 = {isa = PBXGroup; children = (F1, ); path = App; sourceTree = "<group>"; };
                S1 = {isa = PBXSourcesBuildPhase; files = (B1, ); };
                T1 = {isa = PBXNativeTarget; buildPhases = (S1, ); name = App; productType = com.apple.product-type.application; };
                P0 = {isa = PBXProject; mainGroup = G1; targets = (T1, ); };
            };
            rootObject = P0;
        }"#;
        let mut layout = Layout::default();
        layout.add_xcode("", project).expect("the app project is valid");
        layout
    }

    #[test]
    fn environmentObjectNeverProvided_ReportsRequiredObjectsInExecutableSwiftPackageTargets() {
        let view = "import SwiftUI\n\nstruct Screen { @EnvironmentObject var store: Store; @Environment(Store.self) var modern }";
        let model = "final class Store {}";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", view), ("Sources/App/Store.swift", model)],
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].norm, "environment-object-never-provided");
    }

    #[test]
    fn environmentObjectNeverProvided_ReportsRequiredObjectsInXcodeApplicationTargets() {
        let source = "import SwiftUI\n\nfinal class Store {}\nstruct Screen { @SwiftUI.EnvironmentObject var store: Store; @SwiftUI.Environment(Store.self) var modern }";
        let found = environment_findings(xcode_app_layout(), &[("App/App.swift", source)]);
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn environmentObjectNeverProvided_SkipsProvidedObjectsAndOptionalEnvironmentReads() {
        let view = "import SwiftUI\n\nstruct Screen { @EnvironmentObject var store: Store; @Environment(Store.self) var modern; @Environment(Store.self) var optional: Store?; @Environment(Store.self) var wrapped: Optional<Store>; @Environment(Store.self) var qualifiedWrapped: Swift.Optional<Store> }";
        let providers = "import SwiftUI\n\nlet typed: Store = Store()\nlet a = Screen().environmentObject(Store())\nlet b = Screen().environmentObject(typed)\nlet c = Screen().environment(Store())\n#Preview { Screen().environmentObject(Store()) }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[
                ("Sources/App/View.swift", view),
                ("Sources/App/App.swift", providers),
                ("Sources/App/Store.swift", "final class Store {}"),
            ],
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn environmentObjectNeverProvided_SkipsLibrariesTestsMissingManifestsAndExternalTypes() {
        let source = "import SwiftUI\n\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }";
        for (layout, path) in [
            (package_layout(".target(name: \"Kit\")"), "Sources/Kit/View.swift"),
            (package_layout(".testTarget(name: \"KitTests\")"), "Tests/KitTests/View.swift"),
            (Layout::default(), "View.swift"),
        ] {
            let found = environment_findings(layout, &[(path, source)]);
            assert!(found.is_empty(), "{path}: {found:?}");
        }

        let external = "import SwiftUI\nstruct Screen { @EnvironmentObject var settings: UserDefaults }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", external)],
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn environmentObjectNeverProvided_UnknownProvidersAndShadowedAttributesStaySilent() {
        let source = "import SwiftUI\n\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }";
        let unknown = "let app = Screen().environmentObject(unknownFactory())";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", source), ("Sources/App/App.swift", unknown)],
        );
        assert!(found.is_empty(), "{found:?}");

        let shadowed = "import SwiftUI\nstruct EnvironmentObject<T> {}\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", shadowed)],
        );
        assert!(found.is_empty(), "{found:?}");

        for shadowed in [
            "import SwiftUI\nstruct Environment<T> {}\nfinal class Store {}\nstruct Screen { @Environment(Store.self) var store }",
            "import SwiftUI\nstruct SwiftUI {}\nfinal class Store {}\nstruct Screen { @SwiftUI.EnvironmentObject var store: Store }",
            "final class Store {}\nstruct Screen { @EnvironmentObject var store: Store }",
        ] {
            let found = environment_findings(
                package_layout(".executableTarget(name: \"App\")"),
                &[("Sources/App/View.swift", shadowed)],
            );
            assert!(found.is_empty(), "{shadowed}: {found:?}");
        }

        for (view, shadow) in [
            (
                "import SwiftUI\nfinal class Store {}\nstruct Screen { @EnvironmentObject var store: Store }",
                "struct EnvironmentObject<T> {}",
            ),
            (
                "import SwiftUI\nfinal class Store {}\nstruct Screen { @Environment(Store.self) var store }",
                "struct Environment<T> {}",
            ),
            (
                "import SwiftUI\nfinal class Store {}\nstruct Screen { @SwiftUI.EnvironmentObject var store: Store }",
                "struct SwiftUI {}",
            ),
        ] {
            let found = environment_findings(
                package_layout(".executableTarget(name: \"App\")"),
                &[("Sources/App/View.swift", view), ("Sources/App/Shadow.swift", shadow)],
            );
            assert!(found.is_empty(), "{shadow}: {found:?}");
        }

        let qualified_external =
            "import SwiftUI\nstruct Store {}\nstruct Screen { @EnvironmentObject var store: SDK.Store }";
        let found = environment_findings(
            package_layout(".executableTarget(name: \"App\")"),
            &[("Sources/App/View.swift", qualified_external)],
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn environmentAttributeType_WithMisorderedParenthesesReturnsNone() {
        let file = SourceFile::parse("Malformed.swift", ") (".to_string());
        let close =
            file.code.iter().copied().find(|&token| file.code_text(token) == ")").expect("closing token exists");
        let open = file.code.iter().copied().find(|&token| file.code_text(token) == "(").expect("opening token exists");
        let attribute =
            crate::syntax::Attribute { name: "Environment".to_string(), first: close as usize, last: open as usize };

        assert!(environment_attribute_type(&file, &attribute).is_none());
    }

    #[test]
    fn swiftUiTextBundle_WithTitlesInALocalizedPackage_ReportsTheBundleFixForEachView() {
        let source = r#"
            import SwiftUI
            let text = Text("Hello", tableName: "Greetings", comment: "Welcome title")
            let label = Label("Title", systemImage: "star")
            let button = Button("Save") {}
            let interpolated = Text("Hello, \(name)")
        "#;
        let found =
            text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/App/View.swift", source, &[]);
        assert_eq!(
            found.iter().map(|finding| &source[finding.start..finding.end]).collect::<Vec<_>>(),
            ["Text", "Label", "Button", "Text"]
        );
        assert_eq!(found[0].message, "Pass `bundle: .module` to `Text` to load translations from this package.");
        assert_eq!(
            found[1].message,
            "Use `Text(..., bundle: .module)` in the `Label` title closure to load translations from this package."
        );
        assert_eq!(
            found[2].message,
            "Use `Text(..., bundle: .module)` in the `Button` label closure to load translations from this package."
        );

        let qualified = r##"let title = SwiftUI.Text.init(#"Hello"#)"##;
        let found =
            text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/App/View.swift", qualified, &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(&qualified[found[0].start..found[0].end], "Text");
    }

    #[test]
    fn swiftUiTextBundle_WithExplicitBundlesOrNonliteralTitles_ReportsNothing() {
        let source = r##"
            import SwiftUI
            let a = Text("Hello", bundle: .module)
            let b = Text("Hello", bundle: nil)
            let c = Text(verbatim: "Hello")
            let d = Text(variable)
            let e = Text("")
            let f = Text(#""#)
            let g = Text("One" + "Two")
            let label = Label { Text("Title", bundle: .module) } icon: { Image(systemName: "star") }
            let button = Button(String(localized: "Save", bundle: .module)) {}
            let translated = Label(String(localized: "Title", bundle: .module), systemImage: "star")
            let icon = Label(variable, systemImage: "star")
            let empty = Button("") {}
        "##;
        let found =
            text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/App/View.swift", source, &[]);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn swiftUiTextBundle_WithoutALocalizedPackageTarget_ReportsNothing() {
        let source = "import SwiftUI\nlet a = Text(\"Hello\")\nlet b = Label(\"Title\", systemImage: \"star\")\nlet c = Button(\"Save\") {}";
        let path = "Sources/App/View.swift";
        let mut xcode = Layout::default();
        xcode
            .add_xcode(
                "",
                r#"{
            rootObject = P;
            objects = {
                P = {isa = PBXProject; targets = (A,);};
                A = {isa = PBXNativeTarget; name = App; productType = com.apple.product-type.application;
                    fileSystemSynchronizedGroups = (S,);};
                S = {isa = PBXFileSystemSynchronizedRootGroup; path = Sources/App; sourceTree = SOURCE_ROOT;};
            };
        }"#,
            )
            .unwrap();
        assert_eq!(xcode.membership(path), Some(false));

        for (layout, path) in [
            (Layout::default(), path),
            (xcode, path),
            (text_bundle_layout(&TEXT_BUNDLE_MANIFEST.replace("defaultLocalization: \"en\",", "")), path),
            (text_bundle_layout(&TEXT_BUNDLE_MANIFEST.replace("[.process(\"Resources\")]", "[]")), path),
            (text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/Other/View.swift"),
            (text_bundle_layout(TEXT_BUNDLE_MANIFEST), "Sources/Implicit/View.swift"),
        ] {
            let found = text_bundle_findings(layout, path, source, &[]);
            assert!(found.is_empty(), "{path}: {found:?}");
        }
    }

    #[test]
    fn swiftUiTextBundle_WithoutASwiftUiInitializer_ReportsNothing() {
        let calls =
            "let a = Text(\"Hello\")\nlet b = Label(\"Title\", systemImage: \"star\")\nlet c = Button(\"Save\") {}";
        let path = "Sources/App/View.swift";
        let declared = "struct Text {}\nstruct Label {}\nstruct Button {}\nstruct SwiftUI {}";
        let shadowed = format!("import SwiftUI\n{declared}\n{calls}\nlet d = SwiftUI.Text(\"Hello\")");
        let locally_shadowed = "import SwiftUI\nfunc build(Text: (String) -> Int) { _ = Text(\"Hello\") }";
        for source in [calls, &shadowed, locally_shadowed, "import SwiftUI\nlet title = Other.Text(\"Hello\")"] {
            let found = text_bundle_findings(text_bundle_layout(TEXT_BUNDLE_MANIFEST), path, source, &[]);
            assert!(found.is_empty(), "{source}: {found:?}");
        }
        let cross_file = format!("import SwiftUI\n{calls}\nlet d = SwiftUI.Text(\"Hello\")");
        let found = text_bundle_findings(
            text_bundle_layout(TEXT_BUNDLE_MANIFEST),
            path,
            &cross_file,
            &[("Sources/App/Other.swift", declared)],
        );
        assert!(found.is_empty(), "{found:?}");
        let found = text_bundle_findings(
            text_bundle_layout(TEXT_BUNDLE_MANIFEST),
            path,
            &cross_file,
            &[("Sources/Other/Other.swift", declared)],
        );
        assert_eq!(found.len(), 4);
    }

    fn findings_at_deployment(source: &str, platform: Option<&str>, options: &Options) -> Vec<crate::norm::Finding> {
        let file = SourceFile::parse("Sources/App/View.swift", source.to_string());
        let mut index = Index::alone(&file);
        if let Some(platform) = platform {
            let manifest = format!(
                "let package = Package(name: \"App\", platforms: [{platform}], targets: [.target(name: \"App\")])"
            );
            let package = Package::read(&SourceFile::parse("Package.swift", manifest));
            let mut layout = Layout::default();
            layout.add_package("", package);
            let (targets, _) = layout.file_targets(&[]);
            let mut assigned = FileTargets::with_capacity(1);
            assigned.push([1]);
            index.place_files(targets, assigned);
        }
        let mut reporter = Reporter::new("deprecated-swiftui-api", DeprecatedSwiftUiApiNorm.default_severity());
        assert_eq!(DeprecatedSwiftUiApiNorm.check(&file, options, &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn deprecated_findings_with_global_shadow(source: &str, shadow: &str, platform: &str) -> Vec<crate::norm::Finding> {
        let sources = [source, shadow];
        let files: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(number, source)| {
                SourceFile::parse(&format!("Sources/App/File{number}.swift"), (*source).to_string())
            })
            .collect();
        let paths = ["Sources/App/File0.swift", "Sources/App/File1.swift"];
        let mut index = Index::build(files.iter().map(Declared::of));
        let manifest = format!(
            "let package = Package(name: \"App\", platforms: [{platform}], targets: [.executableTarget(name: \"App\")])"
        );
        let mut layout = Layout::default();
        layout.add_package("", Package::read(&SourceFile::parse("Package.swift", manifest)));
        let (targets, assigned) = layout.file_targets(&paths);
        index.place_files(targets, assigned);
        let norm = DeprecatedSwiftUiApiNorm;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    fn apis_option(apis: &[&str]) -> Options {
        let values = [(
            "apis".to_string(),
            toml::Value::Array(apis.iter().map(|api| toml::Value::String((*api).to_string())).collect()),
        )]
        .into_iter()
        .collect();
        Options { values, ..Options::default() }
    }

    fn has_deployment_guard(query: Option<&Query>) -> bool {
        match query {
            Some(Query::NotDeployedFrom(_)) => true,
            Some(Query::Either(first, second)) => {
                has_deployment_guard(Some(first)) || has_deployment_guard(Some(second))
            }
            _ => false,
        }
    }

    fn has_global_guard(query: Option<&Query>, name: &str) -> bool {
        match query {
            Some(Query::Global(root)) => root == name,
            Some(Query::Either(first, second)) => {
                has_global_guard(Some(first), name) || has_global_guard(Some(second), name)
            }
            _ => false,
        }
    }

    fn observable_findings(
        source: &str,
        other_sources: &[&str],
        platforms: Option<&[&str]>,
    ) -> Vec<crate::norm::Finding> {
        let sources: Vec<_> = std::iter::once(source).chain(other_sources.iter().copied()).collect();
        let files: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(number, source)| {
                SourceFile::parse(&format!("Sources/App/File{number}.swift"), (*source).to_string())
            })
            .collect();
        let mut index = Index::build(files.iter().map(Declared::of));
        if let Some(platforms) = platforms {
            let manifest = format!(
                "let package = Package(name: \"App\", platforms: [{}], targets: [.target(name: \"App\")])",
                platforms.join(", ")
            );
            let package = Package::read(&SourceFile::parse("Package.swift", manifest));
            let mut layout = Layout::default();
            layout.add_package("", package);
            let (targets, _) = layout.file_targets(&[]);
            let mut assigned = FileTargets::with_capacity(files.len());
            for _ in &files {
                assigned.push([1]);
            }
            index.place_files(targets, assigned);
        } else {
            index.place(Vec::new(), |_| 0);
        }
        let norm = PreferObservableMacro;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&files[0], &Options::default(), &mut reporter), Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings
    }

    const OBSERVATION_USAGE: &str = "import SwiftUI\n\nfinal class Store: ObservableObject {\n  @Published var value = 0\n}\n\nstruct Screen: View {\n  @StateObject private var owned = Store()\n  @ObservedObject var observed: Store\n  @EnvironmentObject var environment: Store\n  var body: some View { Text(String(owned.value)) }\n}";

    const OBSERVATION_PLATFORMS: [&str; 6] =
        [".iOS(.v17)", ".macOS(\"14.0\")", ".tvOS(.v17)", ".watchOS(.v10)", ".visionOS(.v1)", ".macCatalyst(.v17)"];

    #[test]
    fn preferObservableMacro_ReportsModelsPublishedPropertiesAndWrappersOnEverySupportedFamily() {
        for platform in OBSERVATION_PLATFORMS {
            let found = observable_findings(OBSERVATION_USAGE, &[], Some(&[platform]));
            assert_eq!(found.len(), 5, "{platform}: {found:?}");
            assert!(found.iter().all(|finding| has_deployment_guard(finding.unless.as_ref())));
        }

        let found = observable_findings(OBSERVATION_USAGE, &[], Some(&OBSERVATION_PLATFORMS));
        assert_eq!(found.len(), 5, "{found:?}");
    }

    #[test]
    fn preferObservableMacro_DoesNotRecommendTheMacroOrFlagPublishedInsideActors() {
        let actor = "actor Store: ObservableObject { @Published var value = 0 }";
        let file = SourceFile::parse("A.swift", actor.to_string());
        let norm = PreferObservableMacro;
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());

        assert_eq!(norm.check(&file, &Options::default(), &mut reporter), Ok(()));
        assert!(reporter.findings.is_empty(), "{:?}", reporter.findings);
    }

    #[test]
    fn preferObservableMacro_ReportsObservableObjectWrappersWhenTheModelIsDeclaredInAnotherFile() {
        let view = "import SwiftUI\n\nstruct Screen: View {\n  @SwiftUI.StateObject private var owned: Store\n  @SwiftUI.ObservedObject var observed: Store\n  @SwiftUI.EnvironmentObject var environment: Store\n  var body: some View { EmptyView() }\n}";
        let model = "final class Store: Combine.ObservableObject { @Combine.Published var value = 0 }";

        let found = observable_findings(view, &[model], Some(&[".iOS(.v17)"]));

        assert_eq!(found.len(), 3, "{found:?}");
    }

    #[test]
    fn preferObservableMacro_ReportsPublishedInAnExtensionOfACrossFileModel() {
        let extension = "extension Store { @Published var value: Int { get { 0 } set {} } }";
        let model = "final class Store: ObservableObject {}";

        let found = observable_findings(extension, &[model], Some(&[".iOS(.v17)"]));

        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn preferObservableMacro_StaysSilentBelowTheIntroductionOrWhenDeploymentIsUnknown() {
        for platform in [
            ".iOS(.v16)",
            ".macOS(\"13.0\")",
            ".tvOS(.v16)",
            ".watchOS(.v9)",
            ".visionOS(\"0.9\")",
            ".macCatalyst(.v16)",
        ] {
            assert!(observable_findings(OBSERVATION_USAGE, &[], Some(&[platform])).is_empty(), "{platform}");
        }
        assert!(observable_findings(OBSERVATION_USAGE, &[], None).is_empty());
        assert!(observable_findings(OBSERVATION_USAGE, &[], Some(&[".iOS(.v17)", ".macOS(\"13.0\")"])).is_empty());
    }

    #[test]
    fn preferObservableMacro_SkipsShadowedProtocolAttributesAndWrappers() {
        let shadowed_protocol =
            "protocol ObservableObject {}\nclass Store: ObservableObject { @Published var value = 0 }";
        assert!(observable_findings(shadowed_protocol, &[], Some(&[".iOS(.v17)"])).is_empty());

        let source = "import SwiftUI\n\nfinal class Store: ObservableObject {}\nstruct Screen { @StateObject var store: Store; @ObservedObject var observed: Store; @EnvironmentObject var environment: Store; @Published var value = 0 }";
        let shadows =
            "struct StateObject {}\nstruct ObservedObject {}\nstruct EnvironmentObject {}\nstruct Published {}";
        let found = observable_findings(source, &[shadows], Some(&[".iOS(.v17)"]));
        assert_eq!(found.len(), 1, "only the project ObservableObject model remains: {found:?}");
        assert!(observable_findings(source, &["struct ObservableObject {}"], Some(&[".iOS(.v17)"])).is_empty());
    }

    #[test]
    fn preferObservableMacro_SkipsExternalModelsAndModernObservationSyntax() {
        let external = "import SwiftUI\n\nstruct Screen { @StateObject var store: ExternalStore; @ObservedObject var observed: ExternalStore; @EnvironmentObject var environment: ExternalStore }";
        assert!(observable_findings(external, &[], Some(&[".iOS(.v17)"])).is_empty());
        let qualified_external = "import SwiftUI\n\nstruct Screen { @StateObject var store: External.Store }";
        assert!(
            observable_findings(qualified_external, &["final class Store: ObservableObject {}"], Some(&[".iOS(.v17)"]))
                .is_empty()
        );

        let modern = "import SwiftUI\n\n@Observable final class Store { var value = 0 }\nstruct Screen { @State private var store = Store(); @Bindable var editor: Store; @Environment(Store.self) private var environment }";
        assert!(observable_findings(modern, &[], Some(&[".iOS(.v17)"])).is_empty());
    }

    #[test]
    fn preferObservableMacro_ReportsLegacyWrappersForAProjectObservableModel() {
        let view = "import SwiftUI\n\nstruct Screen { @StateObject var store: Store }";
        let model = "@Observable final class Store {}";

        let found = observable_findings(view, &[model], Some(&[".iOS(.v17)"]));

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].message, "Use `@State` for a view-owned model after migrating its type to `@Observable`.");
    }

    #[test]
    fn deprecatedSwiftUiApi_ReportsEachApiWhenItsReplacementIsAvailable() {
        for (api, platforms, source) in [
            (
                "foregroundColor",
                [
                    ".iOS(.v15)",
                    ".macOS(\"12.0\")",
                    ".tvOS(.v15)",
                    ".watchOS(.v8)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v15)",
                ],
                "import SwiftUI\nText(\"A\").foregroundColor(.red)",
            ),
            (
                "cornerRadius",
                [
                    ".iOS(.v13)",
                    ".macOS(\"10.15\")",
                    ".tvOS(.v13)",
                    ".watchOS(.v6)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v13)",
                ],
                "import SwiftUI\nText(\"A\").cornerRadius(8)",
            ),
            (
                "NavigationView",
                [
                    ".iOS(.v16)",
                    ".macOS(\"13.0\")",
                    ".tvOS(.v16)",
                    ".watchOS(.v9)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v16)",
                ],
                "import SwiftUI\nNavigationView { Text(\"A\") }",
            ),
            (
                "onChange",
                [
                    ".iOS(.v17)",
                    ".macOS(\"14.0\")",
                    ".tvOS(.v17)",
                    ".watchOS(.v10)",
                    ".visionOS(.v1)",
                    ".macCatalyst(.v17)",
                ],
                "import SwiftUI\nview.onChange(of: value) { newValue in print(newValue) }",
            ),
        ] {
            for platform in platforms {
                let found = findings_at_deployment(source, Some(platform), &Options::default());
                assert_eq!(found.len(), 1, "{api} at {platform}: {found:?}");
                assert!(has_deployment_guard(found[0].unless.as_ref()), "{api}: {found:?}");
            }
        }
    }

    #[test]
    fn deprecatedSwiftUiApi_RecognizesShorthandOnChangeClosuresAndTheirModernTwoParameterForm() {
        let source =
            "import SwiftUI\nview.onChange(of: value) { print($0) }\nview.onChange(of: value) { print($0, $1) }";

        let found = findings_at_deployment(source, Some(".iOS(.v17)"), &Options::default());

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(Some(found[0].start), source.find("onChange"));
    }

    #[test]
    fn deprecatedSwiftUiApi_DirectCallSkipsACrossFileShadow() {
        let source = "import SwiftUI\nlet color = foregroundColor(.red)";
        let shadow = "func foregroundColor(_ color: Int) {}";

        assert!(deprecated_findings_with_global_shadow(source, shadow, ".iOS(.v17)").is_empty());
    }

    #[test]
    fn deprecatedSwiftUiApi_StaysSilentBelowEachReplacementIntroduction() {
        for (api, platforms, source) in [
            (
                "foregroundColor",
                [
                    ".iOS(.v14)",
                    ".macOS(\"11.0\")",
                    ".tvOS(.v14)",
                    ".watchOS(.v7)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v14)",
                ],
                "import SwiftUI\nText(\"A\").foregroundColor(.red)",
            ),
            (
                "cornerRadius",
                [
                    ".iOS(.v12)",
                    ".macOS(\"10.14\")",
                    ".tvOS(.v12)",
                    ".watchOS(.v5)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v12)",
                ],
                "import SwiftUI\nText(\"A\").cornerRadius(8)",
            ),
            (
                "NavigationView",
                [
                    ".iOS(.v15)",
                    ".macOS(\"12.0\")",
                    ".tvOS(.v15)",
                    ".watchOS(.v8)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v15)",
                ],
                "import SwiftUI\nNavigationView { Text(\"A\") }",
            ),
            (
                "onChange",
                [
                    ".iOS(.v16)",
                    ".macOS(\"13.0\")",
                    ".tvOS(.v16)",
                    ".watchOS(.v9)",
                    ".visionOS(\"0.9\")",
                    ".macCatalyst(.v16)",
                ],
                "import SwiftUI\nview.onChange(of: value) { newValue in print(newValue) }",
            ),
        ] {
            for platform in platforms {
                assert!(
                    findings_at_deployment(source, Some(platform), &Options::default()).is_empty(),
                    "{api} at {platform}"
                );
            }
        }
    }

    #[test]
    fn deprecatedSwiftUiApi_RequiresEveryFileTargetToSupportTheReplacement() {
        let source = "import SwiftUI\nview.onChange(of: value) { newValue in print(newValue) }";

        assert!(findings_at_deployment(source, Some(".iOS(.v17), .macOS(\"13.0\")"), &Options::default()).is_empty());
        assert_eq!(findings_at_deployment(source, Some(".iOS(.v17), .macOS(\"14.0\")"), &Options::default()).len(), 1);
    }

    #[test]
    fn deprecatedSwiftUiApi_StaysSilentWhenDeploymentIsUnknown() {
        let source = "import SwiftUI\nText(\"A\").foregroundColor(.red)\nText(\"B\").cornerRadius(8)\nNavigationView { Text(\"C\") }\nview.onChange(of: value) { newValue in print(newValue) }";

        assert!(findings_at_deployment(source, None, &Options::default()).is_empty());
    }

    #[test]
    fn deprecatedSwiftUiApi_FiltersTheApisOptionAndIgnoresEmptyOrUnknownNames() {
        let source = "import SwiftUI\nText(\"A\").foregroundColor(.red)\nText(\"B\").cornerRadius(8)\nNavigationView { Text(\"C\") }";

        let found = findings_at_deployment(source, Some(".iOS(.v17)"), &apis_option(&["cornerRadius"]));
        assert_eq!(found.len(), 1);
        assert_eq!(&source[found[0].start..found[0].end], "cornerRadius");
        assert!(findings_at_deployment(source, Some(".iOS(.v17)"), &apis_option(&[])).is_empty());
        assert!(findings_at_deployment(source, Some(".iOS(.v17)"), &apis_option(&["unknown"])).is_empty());
    }

    #[test]
    fn deprecatedSwiftUiApi_RequiresSwiftUiAndSkipsShadowedOrModernForms() {
        let non_swiftui = "view.foregroundColor(.red)\nview.cornerRadius(8)\nNavigationView { Text(\"A\") }\nview.onChange(of: value) { newValue in print(newValue) }";
        assert!(findings_at_deployment(non_swiftui, Some(".iOS(.v17)"), &Options::default()).is_empty());

        let qualified = "let view = SwiftUI.Text(\"A\").foregroundColor(.red)\nlet navigation = SwiftUI.NavigationView { SwiftUI.Text(\"B\") }";
        let found = findings_at_deployment(qualified, Some(".iOS(.v17)"), &Options::default());
        assert_eq!(found.len(), 2);

        let shadowed = "import SwiftUI\nstruct NavigationView {}\nfunc foregroundColor(_ value: Int) {}\nstruct Custom {\n  func cornerRadius(_ value: Int) {}\n  func onChange(of value: Int, perform: (Int) -> Void) {}\n  func make() {\n    foregroundColor(1)\n    self.cornerRadius(8)\n    self.onChange(of: 1, perform: { _ in })\n  }\n}\nNavigationView()";
        assert!(findings_at_deployment(shadowed, Some(".iOS(.v17)"), &Options::default()).is_empty());

        let modern_on_change = "import SwiftUI\nview.onChange(of: value) { oldValue, newValue in print(oldValue, newValue) }\nview.onChange(of: value, initial: true) { print(value) }\nview.onChange(of: value) { print(value) }";
        assert!(findings_at_deployment(modern_on_change, Some(".iOS(.v17)"), &Options::default()).is_empty());
    }

    fn findings_in_mode<N: Norm>(norm: &N, source: &str, mode: LanguageMode) -> Vec<crate::norm::Finding> {
        let file = SourceFile::parse_in("A.swift", source.to_string(), mode);
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&file, &Options::default(), &mut reporter), Ok(()));
        reporter.findings
    }

    #[test]
    fn anyView_WithTypeAnnotationsAndConstructors_ReportsEachUse() {
        let source = "struct V: View {\n  var body: AnyView { AnyView(Text(\"Row\")) }\n  let rows: [SwiftUI.AnyView]\n}\nfunc row() -> SwiftUI /* module */ .AnyView { SwiftUI.AnyView.init(Text(\"Row\")) }";

        let found = settled(AnyView, &[source]);

        assert_eq!(found[0].len(), 5);
        assert!(found[0].iter().all(|finding| &source[finding.start..finding.end] == "AnyView"));
    }

    #[test]
    fn anyView_WithCommentsStringsAndUnrelatedMembers_ReportsNothing() {
        let source = "// AnyView(Text(\"Row\"))\nlet name = \"AnyView\"\nstruct Other { struct AnyView {} }\nlet row: Other.AnyView = Other.AnyView()";

        assert!(settled(AnyView, &[source])[0].is_empty());
    }

    #[test]
    fn anyView_WithCustomTypesInTheFileOrModule_ReportsOnlyTheSwiftUiType() {
        let source = "let local: AnyView = AnyView()\nlet erased: SwiftUI.AnyView\n";
        let declaration = "struct AnyView {}\n";
        let declared_here = format!("{declaration}{source}");

        for (source, found) in [
            (declared_here.as_str(), settled(AnyView, &[&declared_here])),
            (source, settled(AnyView, &[source, declaration])),
        ] {
            assert_eq!(found[0].len(), 1);
            assert_eq!(found[0][0].start, source.find("SwiftUI.").unwrap() + "SwiftUI.".len());
        }
    }

    #[test]
    fn forEachIdSelf_WithDifferentCallForms_ReportsEachSelfArgument() {
        let source = "ForEach(items, id: \\.self) { Text($0) }\nSwiftUI.ForEach(items, id: /* key */ \\.self, content: { Text($0) })\nForEach(0..<limit, id: \\.self) { Text(String($0)) }\nSwiftUI.ForEach<[String], String, Text>(items, id: \\.self) { Text($0) }";

        let found = settled(ForEachIdSelf, &[source]);

        let arguments: Vec<_> = found[0].iter().map(|finding| &source[finding.start..finding.end]).collect();
        assert_eq!(arguments, [r"id: \.self", r"id: /* key */ \.self", r"id: \.self", r"id: \.self"]);
    }

    #[test]
    fn forEachIdSelf_WithOtherIDsOrFixedRanges_ReportsNothing() {
        let source = "ForEach(items, id: \\.id) { Text($0.title) }\nForEach(items) { Text($0.title) }\nForEach(0..<10) { Text(String($0)) }\nForEach(0..<10, id: \\.self) { Text(String($0)) }\nSwiftUI.ForEach(-2 ..< 2, id: \\.self) { Text(String($0)) }\nOther.ForEach(items, id: \\.self) { Text($0) }\nForEach(items, content: makeRow(id: \\.self))";

        assert!(settled(ForEachIdSelf, &[source])[0].is_empty());
    }

    #[test]
    fn forEachIdSelf_WithACustomTypeInAnotherFile_ReportsOnlyTheSwiftUiCall() {
        let source = "ForEach(items, id: \\.self) { Text($0) }\nSwiftUI.ForEach(items, id: \\.self) { Text($0) }";

        let found = settled(ForEachIdSelf, &[source, "struct ForEach {}"]);

        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].start > source.find('\n').unwrap());
    }

    #[test]
    fn redundantMainActorOnView_WithDirectConformances_RemovesTheAttribute() {
        let source = concat!(
            "@MainActor\r\nstruct Row: View {}\r\n",
            "@MainActor final class Panel: Base, SwiftUI /* module */ .View {}\n",
            "@MainActor enum State: Equatable & View {}\n",
            "@MainActor actor Controller: View {}\n",
        );
        let expected = concat!(
            "struct Row: View {}\r\n",
            "final class Panel: Base, SwiftUI /* module */ .View {}\n",
            "enum State: Equatable & View {}\n",
            "actor Controller: View {}\n",
        );

        let found = settled(RedundantMainActorOnView, &[source]);

        assert_eq!(found[0].len(), 4);
        assert!(found[0].iter().all(|finding| &source[finding.start..finding.end] == "@MainActor"));
        let edits: Vec<_> = found[0].iter().flat_map(|finding| &finding.fix).collect();
        assert_eq!(crate::engine::apply(source, &edits), expected);
    }

    #[test]
    fn redundantMainActorOnView_WithInlineAndAdjacentComments_PreservesTheComments() {
        let source = r"struct Container {
  // Row
  @MainActor /* keep */ struct Row: View {}
  @MainActor // Panel
  struct Panel: View {}
  @available(*, deprecated) @MainActor struct State: View {}
}
";
        let expected = r"struct Container {
  // Row
  /* keep */ struct Row: View {}
  // Panel
  struct Panel: View {}
  @available(*, deprecated) struct State: View {}
}
";

        let found = settled(RedundantMainActorOnView, &[source]);

        assert_eq!(found[0].len(), 3);
        let edits: Vec<_> = found[0].iter().flat_map(|finding| &finding.fix).collect();
        assert_eq!(crate::engine::apply(source, &edits), expected);
    }

    #[test]
    fn redundantMainActorOnView_WithoutDirectConformance_ReportsNothing() {
        let source = r"@MainActor struct Row {}
@MainActor extension Row: View {}
@MainActor struct Indirect: CustomView {}
@MainActor struct Generic<T: View> {}
@MainActor struct Foreign: Other.View {}
@MainActor struct Explicit: nonisolated View {}
@MainActor protocol Refined: View {}
@MainActor func makeRow() -> some View {}
";

        assert!(settled(RedundantMainActorOnView, &[source])[0].is_empty());
    }

    #[test]
    fn redundantMainActorOnView_WithShadowedNames_SkipsOnlyTheShadowedConformance() {
        let source = "@MainActor struct Bare: View {}\n@MainActor struct Qualified: SwiftUI.View {}\n";
        for (shadow, expected) in
            [("protocol View {}", "@MainActor struct Qualified"), ("enum SwiftUI {}", "@MainActor struct Bare")]
        {
            let found = settled(RedundantMainActorOnView, &[source, shadow]);

            assert_eq!(found[0].len(), 1, "{shadow}");
            assert_eq!(Some(found[0][0].start), source.find(expected));
        }
        assert!(settled(RedundantMainActorOnView, &[source, "@globalActor actor MainActor {}"])[0].is_empty());

        let source = r"struct Outer {
  protocol View {}
  @MainActor struct Nested: View {}
}
struct Generic<SwiftUI> {
  @MainActor struct Nested: SwiftUI.View {}
}
@MainActor struct GenericRow<View>: View {}
";
        assert!(settled(RedundantMainActorOnView, &[source])[0].is_empty());
    }

    #[test]
    fn accessibilityImageLabel_ReportsUnlabeledDirectQualifiedAndInitCalls() {
        let source = r#"import SwiftUI
struct Row: View {
  var body: some View {
    Image("banner")
    SwiftUI.Image(systemName: "bell")
    SwiftUI.Image.init("avatar")
  }
}
"#;

        let found = settled(AccessibilityImageLabel, &[source]);

        assert_eq!(found[0].len(), 3);
        assert!(found[0].iter().all(|finding| &source[finding.start..finding.end] == "Image"));
        assert!(matches!(&found[0][0].unless, Some(Query::Global(root)) if root == "Image"));
        assert!(
            found[0][1..]
                .iter()
                .all(|finding| matches!(&finding.unless, Some(Query::Global(root)) if root == "SwiftUI"))
        );
    }

    #[test]
    fn accessibilityImageLabel_AllowsDecorativeAndLabeledInitializers() {
        let source = r#"import SwiftUI
struct Row: View {
  var body: some View {
    Image(decorative: "divider")
    Image("save", bundle: nil, label: Text("Save"))
    Image(cgImage, scale: 1, orientation: .up, label: Text("Photo"))
    Image(nsImage: image)
  }
}
"#;

        let found = settled(AccessibilityImageLabel, &[source]);

        assert_eq!(found[0].len(), 1);
        assert_eq!(&source[found[0][0].start..found[0][0].end], "Image");
        assert_eq!(Some(found[0][0].start), source.find("Image(nsImage:"));
    }

    #[test]
    fn accessibilityImageLabel_RequiresLiteralEffectiveHidingOrAnAccessibilityLabel() {
        let source = r#"import SwiftUI
Image("labelled").accessibilityLabel(Text("Photo"))
Image("hidden").resizable().accessibilityHidden(true)
Image("legacy label").accessibility(label: Text("Photo"))
Image("legacy hidden").accessibility(hidden: true)
Image("visible").accessibilityHidden(false)
Image("conditional").accessibilityHidden(isHidden)
Image("disabled").accessibilityHidden(true, isEnabled: false)
Image("enabled").accessibilityHidden(true, isEnabled: true)
"#;

        let found = settled(AccessibilityImageLabel, &[source]);
        let actual: Vec<_> = found[0].iter().map(|finding| &source[finding.start..finding.end]).collect();

        assert_eq!(actual, ["Image", "Image", "Image"]);
        let expected: Vec<_> = ["visible", "conditional", "disabled"]
            .iter()
            .filter_map(|name| source.find(&format!("Image(\"{name}\")")))
            .collect();
        let starts: Vec<_> = found[0].iter().map(|finding| finding.start).collect();
        assert_eq!(starts, expected);
    }

    #[test]
    fn accessibilityImageLabel_UsesTextAndExplicitLabelsForControlContexts() {
        let source = r#"import SwiftUI
Button(action: save) {
  HStack { Image("button text"); Text("Save") }
}
Button(action: save) { Image("button label") }
  .accessibilityLabel(Text("Save"))
Button(action: save) { Image("button only") }
NavigationLink(destination: Detail()) {
  HStack { Image("link text"); Text("Open") }
}
NavigationLink(destination: Detail()) { Image("link only") }
NavigationLink(value: item) { Image("value only") }
Label { Text("Connected") } icon: { Image("label icon") }
Label { Image("label title") } icon: { Image("second icon") }
"#;

        let found = settled(AccessibilityImageLabel, &[source]);
        let expected: Vec<_> = ["button only", "label title"]
            .iter()
            .filter_map(|name| source.find(&format!("Image(\"{name}\")")))
            .collect();
        let starts: Vec<_> = found[0].iter().map(|finding| finding.start).collect();

        assert_eq!(starts, expected);
    }

    #[test]
    fn accessibilityImageLabel_SkipsLocallyAndGloballyShadowedTypes() {
        let source = r#"func localNames() {
  let Image = 1
  Image("not SwiftUI")
  let SwiftUI = 1
  SwiftUI.Image("not SwiftUI")
}
"#;
        assert!(settled(AccessibilityImageLabel, &[source])[0].is_empty());

        let source = "Image(\"asset\")\nSwiftUI.Image(\"asset\")\n";
        let found = settled(AccessibilityImageLabel, &[source, "struct Image {}"]);
        assert_eq!(found[0].len(), 1);
        assert_eq!(Some(found[0][0].start), source.find("SwiftUI.Image").map(|start| start + "SwiftUI.".len()));
        assert!(settled(AccessibilityImageLabel, &[source, "struct SwiftUI {}"])[0].is_empty());
    }

    #[test]
    fn accessibilityImageLabel_RequiresSwiftUiImportForUnqualifiedImageButAllowsQualifiedImage() {
        let unqualified = "import Nuke\nImage(\"remote-image\")";
        assert!(settled(AccessibilityImageLabel, &[unqualified])[0].is_empty());

        let qualified = "import Nuke\nSwiftUI.Image(\"remote-image\")";
        let found = settled(AccessibilityImageLabel, &[qualified]);
        assert_eq!(found[0].len(), 1);
    }

    #[test]
    fn accessibilityTapGesture_WithButtonTraitsOrActionsInTheChain_ReportsNothing() {
        let source = r"row.onTapGesture { tap() }.padding().accessibilityAddTraits(.isButton)
row.accessibilityAddTraits([.isHeader, /* button */ .isButton,]).padding().onTapGesture(perform: tap)
row.onTapGesture(count: 2) { tap() }.onTapGesture { tap() }.accessibilityAction(.default, tap)
row.accessibilityAction { tap() }.onTapGesture { tap() }
(row.onTapGesture { tap() }).accessibilityAction { tap() }
(row.accessibilityAction { tap() }).onTapGesture { tap() }
row?.accessibilityAddTraits(.isButton).onTapGesture { tap() }
";

        assert!(settled(AccessibilityTapGesture, &[source])[0].is_empty());
    }

    #[test]
    fn accessibilityTapGesture_WithOtherTraitsOrNonCalls_ReportsOnlyTapCalls() {
        let source = r#"row.onTapGesture { tap() }.accessibilityRemoveTraits(.isButton)
row.onTapGesture(perform: tap).accessibilityAddTraits([.isHeader, .isLink])
row.onTapGesture(count: 2) { tap() }.accessibilityAddTraits(transform(.isButton))
row.onTapGesture { tap() }.accessibilityAction
let modifier = row.onTapGesture(perform:)
onTapGesture { tap() }
let text = ".onTapGesture {}"
// row.onTapGesture {}
"#;

        let found = settled(AccessibilityTapGesture, &[source]);

        assert_eq!(found[0].len(), 4);
        assert!(found[0].iter().all(|finding| &source[finding.start..finding.end] == "onTapGesture"));
        assert!(found[0].iter().all(|finding| finding.fix.is_empty()));
    }

    #[test]
    fn accessibilityTapGesture_WithAccessibilityOnOtherViews_ReportsEachUncoveredTap() {
        let source = r"VStack { row.onTapGesture { tap() } }.accessibilityAction { tap() }
row.onTapGesture { other.accessibilityAddTraits(.isButton) }
wrapper(row.onTapGesture { tap() }).accessibilityAddTraits(.isButton)
row.onTapGesture { tap() }.anotherView.accessibilityAction { tap() }
other.accessibilityAction { tap() }
";

        let found = settled(AccessibilityTapGesture, &[source]);

        assert_eq!(found[0].len(), 4);
        assert!(found[0].iter().all(|finding| &source[finding.start..finding.end] == "onTapGesture"));
    }

    #[test]
    fn preferPreviewMacro_WithKnownSwiftModes_ReportsTheProtocolName() {
        let source = "import SwiftUI\nstruct Legacy_Previews: PreviewProvider {}";
        for mode in [LanguageMode::Swift5, LanguageMode::Swift5BareSlashRegex, LanguageMode::Swift6] {
            let found = findings_in_mode(&PreferPreviewMacro, source, mode);
            assert_eq!(found.len(), 1, "{mode:?}");
            assert_eq!(&source[found[0].start..found[0].end], "PreviewProvider");
            assert!(matches!(&found[0].unless, Some(Query::Global(root)) if root == "PreviewProvider"));
        }
    }

    #[test]
    fn preferPreviewMacro_WithUnknownModeOrShadowedNames_ReportsNothing() {
        let source = "import SwiftUI\nstruct Legacy_Previews: PreviewProvider {}";
        assert!(findings_in_mode(&PreferPreviewMacro, source, LanguageMode::Unknown).is_empty());
        assert!(
            settled(PreferPreviewMacro, &["struct PreviewProvider {}\nstruct Local: PreviewProvider {}"])[0].is_empty()
        );
        assert!(
            settled(
                PreferPreviewMacro,
                &["struct SwiftUI { struct PreviewProvider {} }\nstruct Local: SwiftUI.PreviewProvider {}"]
            )[0]
            .is_empty()
        );
    }

    #[test]
    fn expensiveInitInBody_ReportsOnlyDirectFormatterCreationInAViewBody() {
        let source = r#"let global = DateFormatter()
struct Row: View {
  let stored = DateFormatter()
  static let cached = Foundation.DateFormatter()
  func makeFormatter() -> DateFormatter { DateFormatter() }
  var body: some View {
    Button("Run") { _ = DateFormatter() }
    Text(DateFormatter().string(from: Date()))
  }
}
struct Other {
  var body: String { DateFormatter().string(from: Date()) }
}
"#;

        let found = settled(ExpensiveInitInBody, &[source]);

        assert_eq!(found[0].len(), 1);
        assert_eq!(&source[found[0][0].start..found[0][0].end], "DateFormatter");
    }

    #[test]
    fn expensiveInitInBody_RangesCallsToEachBodyAndSkipsCrossFileViewShadows() {
        let source = "let before = make()\nlet inside = Wrap(make())\nlet after = finish()";
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut calls: Vec<_> = file.syntax.of_kind(NodeKind::FunctionCallExpr).collect();
        calls.sort_unstable_by_key(|&call| file.syntax.nodes[call].start);
        let start = source.find("inside").expect("body start exists");
        let end = source.find("after").expect("body end exists");
        let found: Vec<_> =
            function_calls_within(&file.syntax, &calls, start, end).map(|call| node_text(&file, call)).collect();
        assert_eq!(found, ["Wrap(make())", "make()"]);

        for (view, shadow) in [
            ("import SwiftUI\nstruct Row: View { var body: some View { DateFormatter() } }", "protocol View {}"),
            (
                "import SwiftUI\nstruct Row: SwiftUI.View { var body: some View { Foundation.DateFormatter() } }",
                "struct SwiftUI {}",
            ),
        ] {
            assert!(settled(ExpensiveInitInBody, &[view, shadow])[0].is_empty(), "{shadow}");
        }
    }

    #[test]
    fn expensiveInitInBody_WithQualifiedFormatterAndViewExtension_ReportsTheBodyUse() {
        let source = r"struct Row: View {}
extension Row {
  var body: some View { Text(Foundation.DateFormatter().string(from: Date())) }
}
";

        let found = settled(ExpensiveInitInBody, &[source]);

        assert_eq!(found[0].len(), 1);
        assert_eq!(&source[found[0][0].start..found[0][0].end], "DateFormatter");
        assert!(has_global_guard(found[0][0].unless.as_ref(), "Foundation"));
        assert!(has_global_guard(found[0][0].unless.as_ref(), "View"));
    }
}
