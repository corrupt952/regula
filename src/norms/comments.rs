use super::{regex, strings};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, OptionSpec, Options, Reporter, StyleExamples, style_examples};
use crate::syntax::TokenKind;
use crate::syntax::{DeclKind, SourceFile};
use std::collections::HashSet;

pub(super) struct MarkFormat;

impl Norm for MarkFormat {
    norm_meta! {
        id: "mark-format",
        group: Style,
        description: "Write a MARK as `// MARK: - Name` or `// MARK: Name`, or only as `// MARK: - Name` under `enforced_style = \"dash\"` (option: enforced_style)",
        autocorrect: Safe,
        options: &[OptionSpec::style("enforced_style", "supported_styles", &["either", "dash"])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let dash_only = options.style("enforced_style", "supported_styles", &["either", "dash"]) == "dash";
        let mark = regex(r"^//\s*MARK\b")?;
        let canonical = if dash_only {
            regex(r"^// MARK: - \S.*\S$|^// MARK: - \S$")?
        } else {
            regex(r"^// MARK: (- )?\S.*\S$|^// MARK: (- )?\S$")?
        };
        let parts = regex(r"^//\s*MARK\s*:?\s*(-)?\s*(.*?)\s*$")?;
        for token in &file.tokens {
            if token.kind != TokenKind::LineComment {
                continue;
            }
            let text = token.text(&file.text);
            if !mark.is_match(text) || canonical.is_match(text) {
                continue;
            }
            let Some(captures) = parts.captures(text) else { continue };
            let name = captures.get(2).map_or("", |name| name.as_str());
            if name.is_empty() {
                reporter.report(token.start(), token.end(), "Add a section name after `// MARK:`.");
                continue;
            }
            let dash = if dash_only || captures.get(1).is_some() { "- " } else { "" };
            let fixed = format!("// MARK: {dash}{name}");
            let fix = vec![Edit { start: token.start(), end: token.end(), text: fixed.clone() }];
            reporter.report_with_fix(token.start(), token.end(), format!("Write the MARK as `{fixed}`."), fix);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["// MARK: - Properties", "// MARK: Call tracking"]),
            invalid: strings(&[
                "//MARK: - Properties",
                "// MARK:- Properties",
                "// MARK - Properties",
                "//  MARK:Helpers",
            ]),
            fixed: vec![
                ("//MARK: - Properties\n".to_string(), "// MARK: - Properties\n".to_string()),
                ("  // MARK:-Private methods  \n".to_string(), "  // MARK: - Private methods\n".to_string()),
            ],
            path: None,
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "dash",
            strings(&["// MARK: - Properties", "// MARK: - Call tracking"]),
            strings(&["// MARK: Call tracking", "//MARK:Helpers"]),
        )]
    }
}

pub(super) struct MarkSectionName;

// A protocol extension's default implementations, and the sections of a test double after the testing standard's mock patterns.
const MORE_SECTIONS: [&str; 5] =
    ["Default implementations", "Protocol implementation", "Call tracking", "Return value control", "Error control"];

const DEFAULT_SECTIONS: [&str; super::order::ORDER.len() + MORE_SECTIONS.len()] = {
    let mut sections = [""; super::order::ORDER.len() + MORE_SECTIONS.len()];
    let mut index = 0;
    while index < super::order::ORDER.len() {
        sections[index] = super::order::ORDER[index].1;
        index += 1;
    }
    let mut extra = 0;
    while extra < MORE_SECTIONS.len() {
        sections[super::order::ORDER.len() + extra] = MORE_SECTIONS[extra];
        extra += 1;
    }
    sections
};

struct Named<'a> {
    names: HashSet<&'a str>,
    types: Vec<String>,
}

fn named_in(file: &SourceFile) -> Named<'_> {
    let mut names = HashSet::new();
    let mut types = Vec::new();
    for (index, decl) in file.decls.iter().enumerate() {
        let typed = matches!(
            decl.kind,
            DeclKind::Struct
                | DeclKind::Class
                | DeclKind::Enum
                | DeclKind::Actor
                | DeclKind::Protocol
                | DeclKind::Extension
        );
        if let Some(name) = decl.name.as_deref().filter(|_| typed) {
            names.insert(name);
            names.extend(name.rsplit('.').next());
            types.push(super::qualified_name(file, index));
        }
        for inherited in decl.inherits.as_deref().map(crate::module::inherited_paths).into_iter().flatten() {
            names.insert(inherited);
            names.extend(inherited.rsplit('.').next());
        }
    }
    types.sort_unstable();
    types.dedup();
    Named { names, types }
}

impl Norm for MarkSectionName {
    norm_meta! {
        id: "mark-section-name",
        group: Style,
        on_by_default: false,
        description: "Name a `// MARK: -` section from `sections`, by default the sections `member-order` writes, `Default implementations` and those of a test double (protocol implementation, call tracking, return value control, error control), or after a type: one the file declares or extends, a protocol a type of the file conforms to, or any type or protocol the run or the SDK declares, such as a superclass whose methods the section overrides; a subsection without the dash is named freely (option: sections)",
        options: &[OptionSpec::strings("sections", &DEFAULT_SECTIONS)],
    }
    #[expect(clippy::disallowed_methods, reason = "`// MARK: - ` is the section comment Xcode defines")]
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let sections = options.strings("sections", &DEFAULT_SECTIONS);
        let mut named = None;
        for token in &file.tokens {
            if token.kind != TokenKind::LineComment {
                continue;
            }
            let Some(name) = token.text(&file.text).strip_prefix("// MARK: - ").map(str::trim_end) else { continue };
            let named = named.get_or_insert_with(|| named_in(file));
            if name.is_empty() || sections.contains(&name) || named.names.contains(name) {
                continue;
            }
            match sections.iter().find(|section| section.eq_ignore_ascii_case(name)) {
                Some(section) => {
                    reporter.report(token.start(), token.end(), format!("Rename the section `{name}` to `{section}`."));
                }
                None => {
                    reporter.report(
                        token.start(),
                        token.end(),
                        format!("Rename the section `{name}` to a standard one, such as `Private methods`, or after a type this file declares or extends or a protocol it conforms to."),
                    );
                    reporter.unless(Query::KnownType(name.to_string()));
                    for owner in &named.types {
                        reporter.unless(Query::Conforms(owner.clone(), name.to_string()));
                    }
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "// MARK: - Private methods",
                "// MARK: Helpers for the view",
                "// MARK: - Call tracking",
                "final class Window {}\n\n// MARK: - WindowHosting\n\nextension Window: WindowHosting {}",
                "// MARK: - NSWindow\n\nextension NSWindow {}",
                "struct Row: Identifiable {\n  // MARK: - Identifiable\n\n  let id: Int\n}",
                "final class TextView: NSView, @preconcurrency NSTextInputClient {\n  // MARK: - NSTextInputClient\n}",
                "protocol Pane {}\n\n// MARK: - Default implementations\n\nextension Pane {}",
                "struct Request: Codable {\n  // MARK: - CodingKeys\n\n  enum CodingKeys: String, CodingKey { case id }\n}",
                "protocol Dragging {}\nclass Base: Dragging {}\nfinal class DropView: Base {\n  // MARK: - Dragging\n}",
                "/* // MARK: - Helpers */\nstruct A {}",
                "let s = \"\"\"\n// MARK: - Helpers\n\"\"\"",
            ]),
            invalid: strings(&[
                "// MARK: - Helpers",
                "// MARK: - Private Methods",
                "// MARK: - Lifecycle",
                "#if DEBUG\n// MARK: - Helpers\n#endif",
                "let a = 1 // MARK: - Trailing",
                "// MARK: - WindowHosting\n\nfinal class Window {}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("sections".to_string(), toml::Value::Array(vec![toml::Value::String("Helpers".to_string())]))],
            Examples {
                valid: strings(&["// MARK: - Helpers"]),
                invalid: strings(&["// MARK: - Private methods"]),
                ..Examples::default()
            },
        )]
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    #[test]
    fn markFormat_WithDashStyle_AddsTheDash() {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("dash".to_string()));
        let file = SourceFile::parse("App/A.swift", "  // MARK: Call tracking\n//MARK:Helpers\n".to_string());
        let mut reporter = Reporter::new("mark-format", Severity::Error);

        MarkFormat.check(&file, &options, &mut reporter).unwrap();

        let fixes: Vec<&str> =
            reporter.findings.iter().flat_map(|finding| &finding.fix).map(|edit| edit.text.as_str()).collect();
        assert_eq!(fixes, ["// MARK: - Call tracking", "// MARK: - Helpers"]);
    }
}
