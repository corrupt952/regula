use super::{qualified_name, report_name, strings};
use crate::module::Query;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter, StyleExamples};
use crate::syntax::{Context, DeclKind, SourceFile, TokenKind};

pub(super) struct ObservableMainActor;

fn is_observed(decl: &crate::syntax::Decl) -> bool {
    decl.has_attribute("@Observable")
        || decl.inherits.as_deref().is_some_and(|inherits| {
            super::bugs::inherited_names(inherits).any(|name| name.rsplit('.').next() == Some("ObservableObject"))
        })
}

impl Norm for ObservableMainActor {
    norm_meta! {
        id: "observable-main-actor",
        group: Architecture,
        description: "Mark a class SwiftUI observes, one that is `@Observable` or conforms to `ObservableObject`, `@MainActor`: views read its state on the main thread, and the compiler does not stop a nonisolated method from changing that state off it; a module whose default isolation is MainActor already is"
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for (index, decl) in file.decls.iter().enumerate() {
            if decl.kind != DeclKind::Class || decl.has_attribute("@MainActor") || decl.context == Context::CodeBody {
                continue;
            }
            let observed = is_observed(decl);
            let name = decl.name.as_deref().unwrap_or_default();
            report_name(
                reporter,
                file,
                decl,
                format!("Mark `{name}` `@MainActor`; SwiftUI reads its state on the main thread."),
            );
            reporter.unless(Query::MainActorByDefault);
            if !observed {
                let (qualified, protocol) = (qualified_name(file, index), "ObservableObject".to_string());
                reporter.unless(Query::Not(Box::new(if decl.context == Context::File {
                    Query::ConformsOwn(qualified, protocol)
                } else {
                    Query::ConformsQualified(qualified, protocol)
                })));
            }
            reporter.unless(Query::IsolationUnsettled);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@MainActor\n@Observable\nfinal class Settings {}",
                "@MainActor\nfinal class Store: ObservableObject {}",
                "final class Settings {}",
                "@Observable\nstruct Model {}",
                "actor Cache: ObservableObject {}",
                "protocol Model {}\nfinal class Store: Model {}",
                "@MainActor\nclass Base: ObservableObject {}\nfinal class Sub: Base {}",
                "enum Outer {\n  final class Store {}\n}\nextension Outer.Store: Equatable {}\nenum Other {\n  final class Store {}\n}",
                "func f() {\n  final class Local {}\n}",
            ]),
            invalid: strings(&[
                "class Base {}\nfinal class Sub: Base, ObservableObject {}",
                "final class Store {}\nextension Store: ObservableObject {}",
                "protocol Model: ObservableObject {}\nfinal class Store: Model {}",
                "@Observable\nfinal class Settings {}",
                "final class Store: ObservableObject {}",
                "nonisolated final class Store: Combine.ObservableObject {}",
                "enum Outer {\n  final class Store {}\n}\nextension Outer.Store: ObservableObject {}",
                "protocol Model: ObservableObject {}\nenum Outer {\n  final class Store {}\n}\nextension Outer.Store: Model {}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct RestrictedImports;

impl Norm for RestrictedImports {
    norm_meta! {
        id: "restricted-imports",
        file_local: true,
        group: Architecture,
        description: "Import none of the modules in `modules` (none by default), such as UI frameworks in a domain layer; choose the files with `include` or [[overrides]], one override per set of modules (option: modules)",
        options: &[OptionSpec::strings("modules", &[])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let modules = options.strings("modules", &[]);
        if modules.is_empty() {
            return Ok(());
        }
        for decl in file.decls.iter().filter(|decl| decl.kind == DeclKind::Import) {
            let Some(name) = &decl.name else { continue };
            let module = name.split('.').next().unwrap_or(name);
            if modules.contains(&module) {
                reporter.report(
                    file.decl_start(decl),
                    file.decl_end(decl),
                    format!("Remove `import {module}`; this file's configuration restricts `{module}`."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples { valid: strings(&["import SwiftUI"]), ..Examples::default() }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("modules".to_string(), toml::Value::Array(vec![toml::Value::String("SwiftUI".to_string())]))],
            Examples {
                valid: strings(&["import Foundation", "import SwiftUIKit"]),
                invalid: strings(&["import SwiftUI", "@testable import SwiftUI", "import struct SwiftUI.Text"]),
                ..Examples::default()
            },
        )]
    }
}

pub(super) struct RestrictedTypes;

fn effective_public(file: &SourceFile, decl: &crate::syntax::Decl) -> bool {
    if decl.has_modifier("public") || decl.has_modifier("open") {
        return true;
    }
    let explicit = ["private", "fileprivate", "internal", "package"].iter().any(|access| decl.has_modifier(access));
    !explicit
        && decl.parent.is_some_and(|parent| {
            let parent = &file.decls[parent];
            parent.kind == DeclKind::Extension && (parent.has_modifier("public") || parent.has_modifier("open"))
        })
}

fn public_signatures(file: &SourceFile) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = file
        .decls
        .iter()
        .filter(|decl| {
            decl.kind != DeclKind::Extension && decl.context != Context::CodeBody && effective_public(file, decl)
        })
        .map(|decl| {
            let end = decl.body.map(|(open, _)| open).or(decl.value.map(|(first, _)| first)).unwrap_or(decl.last + 1);
            (decl.first, end)
        })
        .collect();
    ranges.sort_unstable();
    ranges
}

impl Norm for RestrictedTypes {
    norm_meta! {
        id: "restricted-types",
        file_local: true,
        group: Architecture,
        description: "Name none of the types in `types` (none by default), such as another layer's models, written alone or after the name of a module the file imports; a global actor among them, such as `MainActor`, counts in an attribute too; with `public_api_only = true` only the signatures of `public` and `open` declarations count, so that a module's API does not expose the types while its code may use them; choose the files with `include` or [[overrides]], one override per set of types (options: types, public_api_only)",
        options: &[
            OptionSpec::strings("types", &[]),
            OptionSpec::boolean("public_api_only", false),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let types = options.strings("types", &[]);
        let public_api_only = options.boolean("public_api_only", false);
        if types.is_empty() {
            return Ok(());
        }
        let signatures = public_api_only.then(|| public_signatures(file));
        let modules: Vec<&str> = file
            .decls
            .iter()
            .filter(|decl| decl.kind == DeclKind::Import)
            .filter_map(|decl| decl.name.as_deref()?.split('.').next())
            .collect();
        for (position, &index) in file.code.iter().enumerate() {
            let token = file.code_token(index);
            let text = file.code_text(index);
            let name = match token.kind {
                TokenKind::Ident | TokenKind::RawIdent => super::nodes::unquoted(text),
                TokenKind::Attribute => text.trim_start_matches('@'),
                _ => continue,
            };
            if !types.contains(&name) {
                continue;
            }
            let qualifier = position.checked_sub(2).map(|before| file.code_text(file.code[before]));
            let after_dot = position > 0 && file.code_text(file.code[position - 1]) == ".";
            if after_dot && !qualifier.is_some_and(|qualifier| modules.contains(&qualifier)) {
                continue;
            }
            let index = index as usize;
            let message = match &signatures {
                Some(signatures) => {
                    let first = signatures.partition_point(|&(start, _)| start <= index);
                    if !signatures[..first].iter().any(|&(_, end)| index < end) {
                        continue;
                    }
                    format!(
                        "Keep `{name}` out of this public declaration; this file's configuration keeps `{name}` out of its API."
                    )
                }
                None => format!("Remove `{name}` from this file; this file's configuration restricts `{name}`."),
            };
            reporter.report(token.start(), token.end(), message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples { valid: strings(&["let model = EditorModel()"]), ..Examples::default() }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        let types = || {
            toml::Value::Array(["EditorModel", "MainActor"].map(|name| toml::Value::String(name.to_string())).to_vec())
        };
        vec![
            (
                vec![("types".to_string(), types())],
                Examples {
                    valid: strings(&[
                        "let name = store.EditorModel",
                        "let text = \"EditorModel\"",
                        "// EditorModel stays in the core\nlet a = 1",
                        "let model = EditorModelFactory()",
                        "nonisolated final class Store {}",
                    ]),
                    invalid: strings(&[
                        "func show(_ model: EditorModel) {}",
                        "@MainActor\nfinal class Store {}",
                        "func run() async {\n  await MainActor.run {}\n}",
                        "import NotulaKit\nlet model = NotulaKit.EditorModel()",
                        "let model = `EditorModel`()",
                    ]),
                    ..Examples::default()
                },
            ),
            (
                vec![("types".to_string(), types()), ("public_api_only".to_string(), toml::Value::Boolean(true))],
                Examples {
                    valid: strings(&[
                        "func show(_ model: EditorModel) {}",
                        "public func show() {\n  let model = EditorModel()\n}",
                        "public var count: Int {\n  EditorModel().count\n}",
                        "public extension Editor {\n  private func show(_ model: EditorModel) {}\n}",
                    ]),
                    invalid: strings(&[
                        "public func show(_ model: EditorModel) {}",
                        "public var model: EditorModel { fatalError() }",
                        "open class Editor: EditorModel {}",
                        "public extension Editor {\n  func show(_ model: EditorModel) {}\n}",
                    ]),
                    ..Examples::default()
                },
            ),
        ]
    }
}

pub(super) struct PolicyShape;

#[expect(
    clippy::disallowed_methods,
    reason = "`any`, `some`, parentheses and the optional marks are Swift's type syntax around the named type"
)]
pub(super) fn existential_base(annotation: &str) -> (bool, &str) {
    let mut text = annotation.trim();
    let mut existential = false;
    loop {
        let before = text;
        text = text.trim_end_matches(['?', '!']).trim();
        if let Some(inner) = text.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')) {
            text = inner.trim();
        }
        for keyword in ["any ", "some "] {
            if let Some(rest) = text.strip_prefix(keyword) {
                existential = true;
                text = rest.trim();
            }
        }
        if text == before {
            return (existential, text);
        }
    }
}

impl Norm for PolicyShape {
    norm_meta! {
        id: "policy-shape",
        group: Architecture,
        on_by_default: false,
        known_problems: &[
            "A stored property whose type is written without `any` or `some` counts only when the run, its fetched dependencies or the SDK declares that type as a protocol; a protocol of a package not fetched is not seen.",
        ],
        description: "Keep a type named `...Policy` a struct or an enum that holds no injected dependency: a Policy takes inputs and returns outputs, and a type that composes injected protocols is a UseCase; a stored instance property whose type is a protocol, written `any P`, `some P` or as a protocol the run or the SDK declares, counts as injected"
    }
    #[expect(clippy::disallowed_methods, reason = "`Policy` is the suffix the architecture gives these types")]
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            if decl.context == Context::CodeBody {
                continue;
            }
            let Some(name) = decl.name.as_deref().map(super::nodes::unquoted) else { continue };
            if !name.ends_with("Policy") {
                continue;
            }
            match decl.kind {
                DeclKind::Class | DeclKind::Actor => {
                    let keyword = if decl.kind == DeclKind::Actor { "an `actor`" } else { "a `class`" };
                    report_name(
                        reporter,
                        file,
                        decl,
                        format!("Make `{name}` a `struct` instead of {keyword}; a Policy is a value type."),
                    );
                }
                DeclKind::Struct | DeclKind::Enum => {
                    for &child in &decl.children {
                        let member = &file.decls[child];
                        let Some(annotation) = member.type_annotation.as_deref() else { continue };
                        if !matches!(member.kind, DeclKind::Var | DeclKind::Let)
                            || !member.is_stored_instance_property()
                        {
                            continue;
                        }
                        let (existential, base) = existential_base(annotation);
                        let property = member.name.as_deref().unwrap_or_default();
                        let renamed = format!("{}UseCase", name.trim_end_matches("Policy"));
                        report_name(
                            reporter,
                            file,
                            member,
                            format!(
                                "Pass what `{property}` provides into `{name}` as an input, or rename the type to `{renamed}`; a Policy holds no injected dependency."
                            ),
                        );
                        if !existential {
                            reporter.unless(Query::Not(Box::new(Query::Protocol(base.to_string()))));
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
                "struct ScrollPolicy {\n  let threshold: Double\n  func resolve(_ delta: Double) -> Bool { delta > threshold }\n}",
                "enum WrapPolicy {\n  static func wrap(_ value: Int) -> Int { value }\n}",
                "protocol WrapPolicy {}",
                "final class Settings {}\nstruct WrapPolicy {\n  let settings: Settings\n}",
                "protocol Store {}\nstruct WrapPolicy {\n  static let fallback: any Store = Empty()\n  var store: any Store { Empty() }\n}",
                "final class WrapUseCase {\n  let repository: any SettingsRepository\n}",
            ]),
            invalid: strings(&[
                "final class WrapPolicy {}",
                "actor WrapPolicy {}",
                "final class `WrapPolicy` {}",
                "struct WrapPolicy {\n  let repository: any SettingsRepository\n}",
                "struct WrapPolicy {\n  let repository: (any SettingsRepository)?\n}",
                "protocol SettingsRepository {}\nstruct WrapPolicy {\n  let repository: SettingsRepository\n}",
                "enum Layout {\n  struct WrapPolicy {\n    var source: some Source\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct PreviewPresent;

impl Norm for PreviewPresent {
    norm_meta! {
        id: "preview-present",
        group: Architecture,
        on_by_default: false,
        description: "Give a file that declares a View a `#Preview` (or a PreviewProvider)"
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let has_preview = file.tokens.iter().any(|token| token.text(&file.text) == "#Preview")
            || file.decls.iter().any(|decl| {
                decl.inherits.as_deref().is_some_and(|inherits| {
                    super::bugs::inherited_names(inherits)
                        .any(|name| matches!(name, "PreviewProvider" | "SwiftUI.PreviewProvider"))
                })
            });
        if has_preview {
            return Ok(());
        }
        let public_structs = file.decls.iter().enumerate().filter(|(_, decl)| {
            decl.kind == DeclKind::Struct
                && decl.context == Context::File
                && !decl.is_private()
                && (decl
                    .inherits
                    .as_deref()
                    .is_some_and(|inherits| super::bugs::inherited_names(inherits).any(|name| name == "View"))
                    || decl.children.iter().any(|&child| file.decls[child].name.as_deref() == Some("body")))
        });
        let mut earlier: Option<Query> = None;
        for (index, decl) in public_structs {
            let name = decl.name.as_deref().unwrap_or_default();
            let conforms = Query::Conforms(qualified_name(file, index), "View".to_string());
            report_name(reporter, file, decl, format!("Add a `#Preview` for `{name}`."));
            reporter.unless(Query::DeclaresType("View".to_string()));
            reporter.unless(Query::Not(Box::new(conforms.clone())));
            if let Some(earlier) = &earlier {
                reporter.unless(earlier.clone());
            }
            earlier = Some(match earlier {
                Some(previous) => Query::Either(Box::new(previous), Box::new(conforms)),
                None => conforms,
            });
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct SettingsView: View {\n  var body: some View { Text(\"\") }\n}\n\n#Preview {\n  SettingsView()\n}",
                "private struct Row: View {\n  var body: some View { Text(\"\") }\n}",
                "struct Model {}",
                "protocol Screen {}\nstruct Home: Screen {}",
            ]),
            invalid: strings(&[
                "struct SettingsView: View {\n  var body: some View { Text(\"\") }\n}",
                "struct SettingsView {\n  var body: some View { Text(\"\") }\n}\nextension SettingsView: View {}",
                "protocol Screen: View {}\nstruct Home: Screen {\n  var body: some View { Text(\"\") }\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    fn count(norm: &dyn Norm, source: &str) -> usize {
        let file = SourceFile::parse("App/Value.swift", source.to_string());
        let mut reporter = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.len()
    }

    fn module_of(isolation: Option<&str>, unsettled: bool) -> Vec<Vec<crate::project::Target>> {
        vec![vec![crate::project::Target {
            isolation: isolation.map(str::to_string),
            isolation_unsettled: unsettled,
            ..crate::project::Target::default()
        }]]
    }

    #[test]
    fn observableMainActor_WithADefaultIsolationTheRunCannotSettle_LeavesTheFindingOutAndCountsIt() {
        let source = ["final class Store: ObservableObject {}\n"];
        let found = |modules| crate::module::settled_in(ObservableMainActor, &source, modules)[0].len();
        let before = crate::sdk::gaps();

        assert_eq!(found(module_of(None, false)), 1);
        assert_eq!(crate::sdk::gaps(), before);
        assert_eq!(found(module_of(Some("MainActor"), false)), 0);
        assert_eq!(crate::sdk::gaps(), before);
        assert_eq!(found(module_of(None, true)), 0);
        assert_eq!(crate::sdk::gaps(), before + 1);
    }

    #[test]
    fn observableMainActor_WithANonisolatedConformance_SeesObservableObject() {
        assert_eq!(count(&ObservableMainActor, "final class Store: nonisolated ObservableObject {}\n"), 1);
    }

    #[test]
    fn observableMainActor_WithANestedClassConformingInAnotherFile_ReportsOnlyThatClass() {
        let types = "enum Outer {\n  final class Store {}\n}\nenum Other {\n  final class Store {}\n}\n";
        let conformance = "extension Outer.Store: ObservableObject {}\n";

        let findings = crate::module::settled(ObservableMainActor, &[types, conformance]);

        assert_eq!(findings[0].len(), 1);
        assert_eq!(findings[0][0].start, types.find("Store").unwrap());
    }

    #[test]
    fn previewPresent_WithTwoViewsConformingInExtensions_ReportsOnlyTheFirst() {
        let source = "struct A {\n  var body: some View { Text(\"\") }\n}\nextension A: View {}\nstruct B {\n  var body: some View { Text(\"\") }\n}\nextension B: View {}\nstruct C {}\n";

        let findings = crate::module::settled(PreviewPresent, &[source]);

        assert_eq!(findings[0].len(), 1);
        assert_eq!(findings[0][0].start, source.find('A').unwrap());
    }

    #[test]
    fn previewPresent_WithANonisolatedConformance_SeesTheView() {
        let source = "struct SettingsView: nonisolated View {\n  var body: some View { Text(\"\") }\n}\n";
        assert_eq!(count(&PreviewPresent, source), 1);
    }

    #[test]
    fn previewPresent_WithAViewProtocolTheRunDeclares_ReportsOnlyTheSwiftUIView() {
        let source = "import SwiftUI\nstruct Row: View {\n  var body: some View { Text(\"\") }\n}\n";
        let own = "protocol View { var title: String { get } }\n";

        assert_eq!(crate::module::settled(PreviewPresent, &[source])[0].len(), 1);
        assert_eq!(crate::module::settled(PreviewPresent, &[source, own])[0].len(), 0);
    }
}
