use super::{report_name, strings};
use crate::norm::{Examples, Norm, Options, Reporter, StyleExamples, style_examples};
use crate::syntax::{Context, Decl, DeclKind, SourceFile};

#[expect(clippy::disallowed_methods, reason = "takes the file name without its extension; it decides nothing")]
fn file_stem(file: &SourceFile) -> Option<&str> {
    let base = file.path.rsplit('/').next().unwrap_or(&file.path);
    base.strip_suffix(".swift")
}

fn top_level_types<'a>(
    file: &'a SourceFile,
    exempt: &[&str],
    skip_extension_files: bool,
    count_private: bool,
) -> Option<(&'a str, Vec<&'a Decl>)> {
    let stem = file_stem(file)?;
    if (skip_extension_files && extends_only(file)) || exempt.contains(&stem) {
        return None;
    }
    let mut types: Vec<&Decl> = Vec::new();
    for decl in file.roots.iter().map(|&index| &file.decls[index]) {
        let counted = decl.kind.is_type() && decl.context == Context::File && (count_private || !decl.is_private());
        if counted && !types.iter().any(|&kept| is_alternative(file, kept, decl)) {
            types.push(decl);
        }
    }
    Some((stem, types))
}

fn extends_only(file: &SourceFile) -> bool {
    let roots = || file.roots.iter().map(|&index| &file.decls[index]).filter(|decl| decl.kind != DeclKind::Import);
    roots().any(|decl| decl.kind == DeclKind::Extension)
        && roots().all(|decl| decl.kind == DeclKind::Extension || decl.kind.is_type() && decl.is_private())
}

fn is_alternative(file: &SourceFile, kept: &Decl, decl: &Decl) -> bool {
    let (kept_keyword, keyword) = (&file.tokens[kept.keyword], &file.tokens[decl.keyword]);
    kept.name == decl.name
        && file
            .syntax
            .exclusive_clauses(kept_keyword.start()..kept_keyword.end(), keyword.start()..keyword.end())
            .is_some()
}

pub(super) struct FileNameMatchesType;

impl Norm for FileNameMatchesType {
    norm_meta! {
        id: "file-name-matches-type",
        file_local: true,
        group: Files,
        description: "Name a file after the non-private top-level type it holds; `main.swift`, the only file Swift runs top-level code in, keeps its name (option: exempt_files)",
        options: &[crate::norm::OptionSpec::strings("exempt_files", &["main", "LinuxMain"])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let exempt = options.strings("exempt_files", &["main", "LinuxMain"]);
        let Some((stem, types)) = top_level_types(file, &exempt, false, false) else { return Ok(()) };
        if types.is_empty() || types.iter().any(|decl| decl.name.as_deref() == Some(stem)) {
            return Ok(());
        }
        let first = types[0];
        let name = first.name.clone().unwrap_or_default();
        report_name(
            reporter,
            file,
            first,
            format!("Rename `{stem}.swift` to `{name}.swift`, after the type it holds."),
        );
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct ReminderModel {}\n\nprivate struct Helper {}\n\nextension ReminderModel {}",
                "extension String {}",
                "struct ReminderModel {}\n\nstruct ReminderList {}",
                "#if os(macOS)\nstruct ReminderModel {}\n#else\nstruct ReminderModel {}\n#endif",
            ]),
            invalid: strings(&["struct Reminder {}"]),
            path: Some("App/Models/ReminderModel.swift".to_string()),
            ..Examples::default()
        }
    }
}

pub(super) struct OneTypePerFile;

impl Norm for OneTypePerFile {
    norm_meta! {
        id: "one-type-per-file",
        file_local: true,
        group: Files,
        description: "Keep one top-level type per file, counting private ones; `count_private = false` lets private helper types stay, and `skip_extension_files` skips a file whose top-level declarations are extensions and private types that serve them (options: count_private, exempt_files, skip_extension_files)",
        on_by_default: false,
        options: &[
            crate::norm::OptionSpec::boolean("count_private", true),
            crate::norm::OptionSpec::strings("exempt_files", &[]),
            crate::norm::OptionSpec::boolean("skip_extension_files", false),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let count_private = options.boolean("count_private", true);
        let exempt = options.strings("exempt_files", &[]);
        let skip_extension_files = options.boolean("skip_extension_files", false);
        let Some((stem, types)) = top_level_types(file, &exempt, skip_extension_files, count_private) else {
            return Ok(());
        };
        if types.len() < 2 {
            return Ok(());
        }
        let primary = types.iter().position(|decl| decl.name.as_deref() == Some(stem)).unwrap_or(0);
        for (position, other) in types.iter().enumerate() {
            if position == primary {
                continue;
            }
            let name = other.name.clone().unwrap_or_default();
            let message = if count_private {
                format!("Move `{name}` into `{name}.swift`.")
            } else {
                format!("Move `{name}` into `{name}.swift`, or make it private.")
            };
            report_name(reporter, file, other, message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct ReminderModel {}\n\nextension ReminderModel {}",
                "struct Reminder {}",
                "#if os(macOS)\nstruct ReminderModel {}\n#else\nstruct ReminderModel {}\n#endif",
            ]),
            invalid: strings(&[
                "struct ReminderModel {}\n\nstruct ReminderList {}",
                "struct ReminderModel {}\n\nprivate struct Helper {}",
                "#if os(macOS)\nstruct ReminderModel {}\n#else\nstruct ReminderList {}\n#endif",
            ]),
            path: Some("App/Models/ReminderModel.swift".to_string()),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![
            (
                vec![("count_private".to_string(), toml::Value::Boolean(false))],
                Examples {
                    valid: strings(&[
                        "struct ReminderModel {}\n\nprivate struct Helper {}\n\nextension ReminderModel {}",
                    ]),
                    invalid: strings(&["struct ReminderModel {}\n\nstruct ReminderList {}"]),
                    ..Examples::default()
                },
            ),
            (
                vec![("skip_extension_files".to_string(), toml::Value::Boolean(true))],
                Examples {
                    valid: strings(&["extension ReminderModel {}\n\nprivate struct Row {}\n\nprivate enum Key {}"]),
                    invalid: strings(&["extension ReminderModel {}\n\nstruct Row {}\n\nprivate enum Key {}"]),
                    ..Examples::default()
                },
            ),
        ]
    }
}

pub(super) struct ExtensionsAtEnd;

impl Norm for ExtensionsAtEnd {
    norm_meta! {
        id: "extensions-at-end",
        file_local: true,
        group: Files,
        description: "Place a file's extensions after its types",
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let roots: Vec<_> = file.roots.iter().map(|&index| &file.decls[index]).collect();
        let Some(last_type) = roots.iter().rposition(|decl| decl.kind.is_type()) else { return Ok(()) };
        let last = roots[last_type].name.as_deref().unwrap_or_default();
        for decl in &roots[..last_type] {
            if decl.kind == DeclKind::Extension {
                let name = decl.name.clone().unwrap_or_default();
                report_name(
                    reporter,
                    file,
                    decl,
                    format!("Move the extension of `{name}` below `{last}`, the file's last type."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["struct A {}\n\nextension A: Equatable {}", "extension A {}\n\nfunc helper() {}"]),
            invalid: strings(&["extension A: Equatable {}\n\nstruct A {}"]),
            ..Examples::default()
        }
    }
}

pub(super) struct ExtensionFile;

impl Norm for ExtensionFile {
    norm_meta! {
        id: "extension-file",
        file_local: true,
        group: Files,
        on_by_default: false,
        description: "Move a `Type+Topic.swift` file that only extends `Type` into the end of `Type.swift` in the same directory"
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let Some(stem) = file_stem(file) else { return Ok(()) };
        let Some((type_name, _)) = stem.split_once('+') else { return Ok(()) };
        if let Some(location) = &file.location
            && !location.with_file_name(format!("{type_name}.swift")).is_file()
        {
            return Ok(());
        }
        let declarations: Vec<_> =
            file.roots.iter().map(|&index| &file.decls[index]).filter(|decl| decl.kind != DeclKind::Import).collect();
        let only_extensions = !declarations.is_empty()
            && declarations
                .iter()
                .all(|decl| decl.kind == DeclKind::Extension && decl.name.as_deref() == Some(type_name));
        if only_extensions {
            let keyword = &file.tokens[declarations[0].keyword];
            reporter.report(
                keyword.start(),
                keyword.end(),
                format!("Move these extensions of `{type_name}` to the end of `{type_name}.swift`."),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["extension Point {}\n\nstruct Other {}"]),
            invalid: strings(&["import Foundation\n\nextension Point: Equatable {}"]),
            path: Some("App/Models/Point+Equatable.swift".to_string()),
            ..Examples::default()
        }
    }
}

pub(super) struct TestableImportLast;

impl Norm for TestableImportLast {
    norm_meta! {
        id: "testable-import-last",
        file_local: true,
        group: Files,
        description: "Put `@testable import` after the other imports, or before them with `enforced_style = \"first\"` (option: enforced_style)",
        options: &[crate::norm::OptionSpec::style("enforced_style", "supported_styles", &["last", "first"])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let first = options.style("enforced_style", "supported_styles", &["last", "first"]) == "first";
        let mut blocks: Vec<(Option<usize>, Vec<&Decl>)> = Vec::new();
        for decl in file.roots.iter().map(|&index| &file.decls[index]).filter(|decl| decl.kind == DeclKind::Import) {
            let first = &file.tokens[decl.first];
            let clause = file.syntax.clause_at(first.start()..first.end()).map(|at| at.clause);
            match blocks.iter_mut().find(|(id, _)| *id == clause) {
                Some((_, imports)) => imports.push(decl),
                None => blocks.push((clause, vec![decl])),
            }
        }
        let place = if first { "above" } else { "below" };
        for (_, imports) in &blocks {
            let misplaced: &[&Decl] = if first {
                let Some(first_plain) = imports.iter().position(|decl| !decl.has_attribute("@testable")) else {
                    continue;
                };
                &imports[first_plain + 1..]
            } else {
                let Some(last_plain) = imports.iter().rposition(|decl| !decl.has_attribute("@testable")) else {
                    continue;
                };
                &imports[..last_plain]
            };
            for decl in misplaced.iter().filter(|decl| decl.has_attribute("@testable")) {
                let module = decl.name.as_deref().unwrap_or_default();
                reporter.report(
                    file.decl_start(decl),
                    file.decl_end(decl),
                    format!("Move `@testable import {module}` {place} the other imports."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nimport Testing\n\n@testable import App",
                "import Testing\n@testable import App\n\n#if canImport(UIKit)\nimport UIKit\n#endif",
                "#if canImport(AppKit)\nimport AppKit\n@testable import App\n#else\nimport UIKit\n#endif",
            ]),
            invalid: strings(&[
                "@testable import App\nimport Testing",
                "#if canImport(AppKit)\n@testable import App\nimport AppKit\n#endif",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "first",
            strings(&["@testable import App\n\nimport Foundation\nimport Testing"]),
            strings(&["import Foundation\nimport Testing\n\n@testable import App"]),
        )]
    }
}
