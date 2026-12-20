use super::control_flow::has_comment_between;
use super::nodes::{report_use, uses_of};
use super::{report_name, strings};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, OptionSpec, Options, Reporter, StyleExamples, style_examples};
use crate::syntax::{Context, Decl, DeclKind, SourceFile};

pub(super) struct FinalClass;

impl Norm for FinalClass {
    norm_meta! {
        id: "final-class",
        group: Style,
        on_by_default: false,
        description: "Mark a class `final`; compose instead of inheriting; `final_or_open` (default) also takes an `open` class, `final` takes only `final` (options: allowed, enforced_style)",
        source: Community,
        options: &[
            OptionSpec::strings("allowed", &[]),
            OptionSpec::style("enforced_style", "supported_styles", &["final_or_open", "final"]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let allowed = options.strings("allowed", &[]);
        let allow_open =
            options.style("enforced_style", "supported_styles", &["final_or_open", "final"]) == "final_or_open";
        for decl in &file.decls {
            if decl.kind != DeclKind::Class || decl.has_modifier("final") {
                continue;
            }
            let open = decl.has_modifier("open");
            if open && allow_open {
                continue;
            }
            let Some(name) = &decl.name else { continue };
            if allowed.contains(&name.as_str()) {
                continue;
            }
            let message = if open {
                format!(
                    "`{name}` is `open`; make it `public final`, or list it in `allowed` as a documented extension point."
                )
            } else {
                format!("Mark `{name}` `final`; if a test double subclasses it, give it a protocol instead.")
            };
            report_name(reporter, file, decl, message);
            reporter.unless(Query::Subclassed(name.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "final class Store {}",
                "open class Base {}",
                "@MainActor\nfinal class SettingsViewModel {}",
                "actor Cache {}",
                "extension S {\n  class func make() -> S { S() }\n}",
                "class Base {}\nfinal class Child: Base {}",
                "class Base<T> {}\nfinal class Child: Base<Int>, Sendable {}",
                "enum Storage {\n  class Object {}\n}\nfinal class Child: Storage.Object {}",
            ]),
            invalid: strings(&[
                "class PaneDropView: NSView {}",
                "@MainActor\nclass Store {}",
                "class Base {}\nfinal class Child: Other, Base {}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("enforced_style".to_string(), toml::Value::String("final".to_string()))],
            Examples {
                valid: strings(&["public final class Plugin {}", "final class Store {}"]),
                invalid: strings(&["open class Plugin {\n  open func run() {}\n}", "class Store {}"]),
                ..Examples::default()
            },
        )]
    }
}

pub(super) struct RedundantTypeAnnotation;

impl Norm for RedundantTypeAnnotation {
    norm_meta! {
        id: "redundant-type-annotation",
        group: Style,
        description: "Remove a redundant type: by default (`infer_locals_only`) a local drops the annotation the value already gives (`let name: String = \"x\"`, `let grid: Grid = Grid()`) and a property keeps it and writes `let grid: Grid = .init()`; `inferred` drops it everywhere, `explicit` keeps it everywhere (option: enforced_style)",
        autocorrect: Safe,
        options: &[OptionSpec::style("enforced_style", "supported_styles", &["infer_locals_only", "inferred", "explicit"])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", &["infer_locals_only", "inferred", "explicit"]);
        if style == "explicit" {
            explicit_types(file, reporter, |_| true);
            return Ok(());
        }
        if style == "infer_locals_only" {
            explicit_types(file, reporter, |decl| decl.context != Context::CodeBody);
        }
        for decl in &file.decls {
            if !decl.kind.is_property()
                || !decl.attributes.is_empty()
                || decl.has_modifier("public")
                || decl.has_modifier("open")
                || (style == "infer_locals_only" && decl.context != Context::CodeBody)
            {
                continue;
            }
            let (Some(annotation), Some((first, last)), Some(name)) =
                (&decl.type_annotation, decl.value, decl.name_token)
            else {
                continue;
            };
            let literal = file.token_text(first);
            let matched = if first == last {
                let types = file.types();
                types.annotated(annotation).filter(|&ty| types.literal_token(first) == Some(ty))
            } else {
                None
            };
            let obvious = matched.is_some();
            let constructed = literal == annotation
                && file
                    .code_between(first + 1, last + 1)
                    .next()
                    .is_some_and(|open| file.token_text(open) == "(" && file.closing(open) == Some(last));
            if !(obvious || constructed) || (constructed && names_something_else(file, literal)) {
                continue;
            }
            let Some(equals) = file.code_between(name + 1, first).find(|&index| file.token_text(index) == "=") else {
                continue;
            };
            let token = &file.tokens[name];
            let end = file.tokens[equals].start();
            let fix = if has_comment_between(file, token.end(), end) {
                Vec::new()
            } else {
                vec![Edit { start: token.end(), end, text: " ".to_string() }]
            };
            reporter.report_with_fix(
                token.start(),
                token.end(),
                format!("Remove `: {annotation}` from `{}`; the value already gives the type.", token.text(&file.text)),
                fix,
            );
            if let Some(ty) = matched {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "`Swift.` qualifies a name with the standard library's module"
                )]
                let root = if annotation.starts_with("Swift.") { "Swift" } else { annotation.as_str() };
                reporter.unless(Query::Global(root.to_string()));
                reporter.unless(Query::Global(ty.literal_type_name().to_string()));
            }
            if constructed {
                reporter.unless(Query::Global(literal.to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct String {}\n\nfunc f() {\n  let name: String = \"John\"\n}",
                "typealias IntegerLiteralType = Double\n\nfunc f() {\n  let count: Int = 1\n}",
                "struct Swift {}\n\nfunc f() {\n  let name: Swift.String = \"John\"\n}",
                "func f() {\n  let name = \"John\"\n}",
                "func f() {\n  let ratio: Double = 1\n}",
                "func f() {\n  let items: [ReminderModel] = []\n}",
                "func f() {\n  let count: Int = base + 1\n}",
                "func f() {\n  let grid: Grid = Grid.make()\n}",
                "func f() {\n  let view: NSView = NSButton()\n}",
                "struct S {\n  @AppStorage(\"k\") var name: String = \"\"\n}",
                "struct S {\n  let name: String = \"John\"\n  let grid: Grid = .init()\n}",
                "struct Builder {\n  static func Box() -> Box { .init(value: 1) }\n  var box: Box = Box()\n}",
                "struct Builder {\n  static let Box: () -> Box = { .init(value: ()) }\n  var box: Box = Box()\n}",
                "struct Builder {\n  func Box() -> Box { .init() }\n  func make() {\n    let box: Box = Box()\n  }\n}",
            ]),
            invalid: strings(&[
                "func f() {\n  let name: String = \"John\"\n}",
                "func f() {\n  let name: Swift.String = \"John\"\n}",
                "func f() {\n  var isLoading: Bool = false\n}",
                "func f() {\n  let grid: Grid = Grid(rows: 2)\n}",
                "struct S {\n  let grid: Grid = Grid(rows: 2)\n}",
            ]),
            fixed: vec![
                (
                    "struct S {\n  let grid: Grid = Grid(rows: 2)\n}\n".to_string(),
                    "struct S {\n  let grid: Grid = .init(rows: 2)\n}\n".to_string(),
                ),
                (
                    "func f() {\n  let name: String = \"John\"\n}\n".to_string(),
                    "func f() {\n  let name = \"John\"\n}\n".to_string(),
                ),
                (
                    "func f() {\n  let grid: Grid = Grid(rows: 2)\n}\n".to_string(),
                    "func f() {\n  let grid = Grid(rows: 2)\n}\n".to_string(),
                ),
            ],
            path: None,
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![
            style_examples(
                "enforced_style",
                "inferred",
                strings(&[
                    "struct S {\n  let name = \"John\"\n}",
                    "struct S {\n  public let name: String = \"John\"\n}",
                ]),
                strings(&["struct S {\n  let name: String = \"John\"\n}", "struct S {\n  var grid: Grid = Grid()\n}"]),
            ),
            style_examples(
                "enforced_style",
                "explicit",
                strings(&[
                    "struct S {\n  let grid: Grid = .init(rows: 2)\n}",
                    "func f() {\n  let name: String = \"John\"\n}",
                    "func f() {\n  let grid = Grid(rows: 2)\n}",
                ]),
                strings(&["func f() {\n  let grid: Grid = Grid(rows: 2)\n}"]),
            ),
        ]
    }
}

fn explicit_types(file: &SourceFile, reporter: &mut Reporter, applies: impl Fn(&Decl) -> bool) {
    for decl in &file.decls {
        if !decl.kind.is_property() || !decl.attributes.is_empty() || decl.computed || !applies(decl) {
            continue;
        }
        let (Some(annotation), Some((first, last))) = (&decl.type_annotation, decl.value) else { continue };
        let callee = file.token_text(first);
        let called = callee == annotation
            && file
                .code_between(first + 1, last + 1)
                .next()
                .is_some_and(|open| file.token_text(open) == "(" && file.closing(open) == Some(last));
        if !called || names_something_else(file, callee) {
            continue;
        }
        let token = &file.tokens[first];
        reporter.report_with_fix(
            token.start(),
            token.end(),
            format!("Write `.init(...)` instead of `{callee}(...)`; the annotation already gives the type."),
            vec![Edit { start: token.start(), end: token.end(), text: ".init".to_string() }],
        );
        reporter.unless(Query::Global(callee.to_string()));
    }
}

fn names_something_else(file: &SourceFile, name: &str) -> bool {
    file.decls
        .iter()
        .any(|decl| !decl.kind.is_type() && decl.kind != DeclKind::Extension && decl.name.as_deref() == Some(name))
}

pub(super) struct FileprivateAtFileScope;

impl Norm for FileprivateAtFileScope {
    norm_meta! {
        id: "fileprivate-at-file-scope",
        file_local: true,
        group: Style,
        description: "Write `private` instead of `fileprivate` at file scope, where they mean the same",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            if decl.context != Context::File || decl.kind == DeclKind::Extension {
                continue;
            }
            let Some(modifier) = (decl.first..decl.keyword).find(|&index| file.token_text(index) == "fileprivate")
            else {
                continue;
            };
            let token = &file.tokens[modifier];
            let fix = vec![Edit { start: token.start(), end: token.end(), text: "private".to_string() }];
            reporter.report_with_fix(
                token.start(),
                token.end(),
                "Replace `fileprivate` with `private`, which means the same at file scope.",
                fix,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["private struct Helper {}", "struct A {\n  fileprivate var shared = 0\n}"]),
            invalid: strings(&["fileprivate struct Helper {}"]),
            fixed: vec![("fileprivate let limit = 3\n".to_string(), "private let limit = 3\n".to_string())],
            path: None,
        }
    }
}

const DEFAULT_CALLS: &[&str] = &["print", "debugPrint", "dump", "_printChanges", "NSLog"];

pub(super) struct NoPrint;

impl Norm for NoPrint {
    norm_meta! {
        id: "no-print",
        known_problems: super::nodes::NAME_LOOKUP_PROBLEMS,
        group: Lint,
        description: "Log through the app's logger instead of `print`, `debugPrint`, `dump`, `_printChanges` or `NSLog`; a command-line program whose output is its job turns the norm off for those files (option: calls)",
        source: Community,
        options: &[OptionSpec::strings("calls", DEFAULT_CALLS)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let calls = options.strings("calls", DEFAULT_CALLS);
        for call in &calls {
            for found in uses_of(file, call, true) {
                report_use(reporter, call, found, format!("Log through a logger instead of calling `{call}`."));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "logger.info(\"x\")",
                "document.print(sender)",
                "logger.NSLog(\"x\")",
                "struct Node {\n  func dump(depth: Int) {\n    log(depth)\n  }\n}",
            ]),
            invalid: strings(&[
                "print(\"x\")",
                "debugPrint(value)",
                "NSLog(\"x\")",
                "@main\nstruct Color: ParsableCommand {\n  func run() {\n    print(\"red\")\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn redundant_type_annotation_keeps_comments_before_the_initializer() {
        let source = "func f() { let value: Int /* why Int */ = 1 }";
        let found = crate::module::settled(RedundantTypeAnnotation, &[source]);

        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].fix.is_empty());
    }

    fn flagged(source: &str) -> usize {
        crate::module::settled(FinalClass, &[source])[0].len()
    }

    macro_rules! flagged_counts {
        ($($test:ident: $source:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let source = $source;

                    assert_eq!(flagged(source), $expected, "{source:?}");
                }
            )*
        };
    }

    flagged_counts! {
        check_WithASubclassInTheSameFile_LeavesTheSuperclassAlone: "class Base {}\nfinal class Child: Base {}\n" => 0,
        check_WithASubclassThatIsNotFinal_FlagsOnlyTheSubclass: "class Base {}\nclass Child: Base {}\n" => 1,
        check_WithASuperclassAfterItsSubclass_LeavesTheSuperclassAlone: "final class Child: Base {}\nclass Base {}\n" => 0,
        check_WithAGenericSuperclass_LeavesTheSuperclassAlone: "class Base<T> {}\nfinal class Child: Base<Int, String>, Sendable {}\n" => 0,
        check_WithAQualifiedSuperclass_LeavesTheNestedClassAlone: "enum S {\n  class Object {}\n}\nfinal class Child: S.Object {}\n" => 0,
        check_WithANameOnlyAfterTheFirstInheritedItem_StillFlagsIt: "class Base {}\nfinal class Child: Other, Base {}\n" => 1,
        check_WithAClassNoOneInherits_FlagsIt: "class Store {}\nfinal class Other {}\n" => 1,
    }

    #[test]
    fn noPrint_WithAGlobalOfTheSameNameInAnotherFile_LeavesTheCallAlone() {
        let caller = "func f() {\n  print(\"a\")\n  dump(1)\n}\n";

        let findings = crate::module::settled(NoPrint, &[caller, "func print(_ s: String) {}\n"]);

        let names: Vec<&str> = findings[0].iter().map(|finding| &caller[finding.start..finding.end]).collect();
        assert_eq!(names, ["dump"]);
    }

    #[test]
    fn noPrint_WithNSLog_FlagsDirectCallAndSkipsShadowedOrMemberCalls() {
        let direct = "func f() {\n  NSLog(\"x\")\n  logger.NSLog(\"y\")\n}\n";
        let findings = crate::module::settled(NoPrint, &[direct]);
        let names: Vec<&str> = findings[0].iter().map(|finding| &direct[finding.start..finding.end]).collect();
        assert_eq!(names, ["NSLog"]);

        let shadowed = "func NSLog(_ message: String) {}\nfunc f() {\n  NSLog(\"x\")\n}\n";
        assert!(crate::module::settled(NoPrint, &[shadowed])[0].is_empty());
        assert!(crate::module::settled(NoPrint, &[direct, "func NSLog(_ message: String) {}\n"])[0].is_empty());
    }

    #[test]
    fn check_WithASubclassOnlyInAnotherFile_LeavesTheSuperclassAlone() {
        let source = "class Base {}\nclass Store {}\n";

        let findings = crate::module::settled(FinalClass, &[source, "final class Child: Base {}\n"]);

        let names: Vec<&str> = findings[0].iter().map(|finding| &source[finding.start..finding.end]).collect();
        assert_eq!(names, ["Store"]);
    }
}
