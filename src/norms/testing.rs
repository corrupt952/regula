use super::nodes::{bare, binding, is_test_function, node_range, node_text, report_use, uses_of};
use super::{regex, removal_of, report_name, strings};
use crate::module::{Query, inherited, metric_names_in, name_key, named_in, static_member_key};
use crate::norm::{Edit, Examples, Norm, Options, Reporter, StyleExamples, style_examples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::TokenKind;
use crate::syntax::{Decl, DeclKind, NodeKind, SourceFile};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(super) struct TestsNoXctest;

impl Norm for TestsNoXctest {
    norm_meta! {
        id: "tests-no-xctest",
        group: Testing,
        known_problems: &[
            "A test class whose base class is declared nowhere the run can read, such as a class of a binary framework or of a package not fetched, is taken for a UI test and keeps its `import XCTest`: that base may use `XCUI*` types, and a binary has no Swift source to read. Fetch the package into `.build/checkouts` or Xcode's `SourcePackages` so that its sources are read, or remove the import by hand.",
        ],
        description: "Use Swift Testing (`import Testing`), not XCTest; a file that uses an API only XCTest has (UI testing through the types the XCUIAutomation framework declares, performance metrics through types conforming to `XCTMetric` and `measure`, test observation, `XCTContext`) stays, and so does a test class that inherits from a class using XCUIAutomation; without the SDK's Objective-C facts regula cannot tell which framework declares a name, so it reports nothing for a file that names an `XCUI` type or an `XCT…Metric` type",
        example_headers: &[
            ("XCUIAutomation", "@interface XCUIApplication : NSObject\n- (void)launch;\n@end\n"),
            (
                "XCTest",
                "@protocol XCTMetric <NSObject>\n@end\n@interface XCTClockMetric : NSObject <XCTMetric>\n@end\n@interface XCTestCase : NSObject\n@end\n",
            ),
        ]
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let imports: Vec<&crate::syntax::Decl> = file
            .decls
            .iter()
            .filter(|decl| decl.kind == DeclKind::Import && decl.name.as_deref() == Some("XCTest"))
            .collect();
        if imports.is_empty() || uses_xctest_only_api(file) {
            return Ok(());
        }
        let named = |decl: &&crate::syntax::Decl| decl.kind == DeclKind::Class;
        let classes: Vec<String> =
            file.decls.iter().filter(named).filter_map(|decl| decl.name.as_deref()).map(str::to_string).collect();
        #[expect(
            clippy::disallowed_methods,
            reason = "XCTest's documentation says it runs the instance methods of a test case whose name begins with `test` and that take no arguments"
        )]
        let testing: Vec<String> = file
            .decls
            .iter()
            .filter(named)
            .filter(|decl| {
                decl.children.iter().any(|&child| {
                    let child = &file.decls[child];
                    child.kind == DeclKind::Func
                        && child.name.as_deref().is_some_and(|name| name.starts_with("test"))
                        && takes_nothing(file, child)
                })
            })
            .filter_map(|decl| decl.name.as_deref())
            .map(str::to_string)
            .collect();
        for decl in imports {
            reporter.report(file.decl_start(decl), file.decl_end(decl), "Import `Testing` instead of `XCTest`.");
            let only = Query::UsesXctestOnly(named_in(file), metric_names_in(file));
            reporter.unless(if classes.is_empty() {
                only
            } else {
                Query::Either(
                    Box::new(only),
                    Box::new(Query::Either(
                        Box::new(Query::UiTestCase(classes.clone())),
                        Box::new(Query::UnresolvedAncestry(testing.clone())),
                    )),
                )
            });
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Testing",
                "import XCTest\n\nfinal class LaunchTests: XCTestCase {\n  func testLaunch() {\n    XCUIApplication().launch()\n  }\n}",
                "import XCTest\n\nfinal class SpeedTests: XCTestCase {\n  func testSpeed() {\n    measure(metrics: [XCTClockMetric()]) { run() }\n  }\n}",
                "import XCTest\n\nfinal class SpeedTests: XCTestCase {\n  func testSpeed() {\n    measure { run() }\n  }\n}",
                "import XCTest\n\nfinal class SpeedTests: XCTestCase {\n  func testSpeed() {\n    self.measure({ run() })\n  }\n}",
                "import XCTest\n\nfinal class Watcher: NSObject, XCTestObservation {}",
                "import XCTest\n\nfinal class LoaderTests: FrameworkCase {\n  func testLoad() {\n    XCTAssertEqual(load(), 1)\n  }\n}",
                "import XCTest\n\nfinal class FlowTests: XCTestCase {\n  func testFlow() {\n    XCTContext.runActivity(named: \"step\") { _ in }\n  }\n}",
            ]),
            invalid: strings(&[
                "import XCTest",
                "import XCTest\n\nfinal class LoaderTests: XCTestCase {\n  func testLoad() {\n    XCTAssertEqual(load(), 1)\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn takes_nothing(file: &SourceFile, decl: &crate::syntax::Decl) -> bool {
    let Some(name) = decl.name_token else { return false };
    let Ok(at) = file.code.binary_search_by_key(&name, |&token| token as usize) else { return false };
    matches!(
        (file.code.get(at + 1), file.code.get(at + 2)),
        (Some(&open), Some(&close)) if file.code_text(open) == "(" && file.code_text(close) == ")"
    )
}

fn uses_xctest_only_api(file: &SourceFile) -> bool {
    file.code.iter().enumerate().any(|(position, &index)| {
        if file.code_token(index).kind != TokenKind::Ident {
            return false;
        }
        let text = file.code_text(index);
        let next = |offset: usize| file.code.get(position + offset).map(|&token| file.code_text(token));
        match text {
            "XCTContext" | "XCTestObservation" | "XCTestObservationCenter" | "measureMetrics" => true,
            "measure" => {
                next(1) == Some("{")
                    || (next(1) == Some("(")
                        && (next(2) == Some("{")
                            || (matches!(next(2), Some("metrics" | "options" | "block")) && next(3) == Some(":"))))
            }
            _ => false,
        }
    })
}

pub(super) struct SuiteIsStruct;

impl Norm for SuiteIsStruct {
    norm_meta! {
        id: "suite-is-struct",
        group: Testing,
        description: "Make a test suite (`@Suite`, or a type holding `@Test` functions) a struct or an actor rather than a class; a class that needs teardown in `deinit`, or that inherits, such as an `XCTestCase`, stays",
        references: &["https://github.com/swiftlang/swift-testing/blob/main/Sources/Testing/Testing.docc/MigratingFromXCTest.md"],
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            if decl.kind != DeclKind::Class {
                continue;
            }
            let name = decl.name.as_deref().unwrap_or_default();
            let holds_tests = decl.children.iter().any(|&child| file.decls[child].has_attribute("@Test"));
            let tears_down = decl.children.iter().any(|&child| file.decls[child].kind == DeclKind::Deinit);
            if (decl.has_attribute("@Suite") || holds_tests) && !tears_down {
                let first = decl.inherits.as_deref().and_then(|clause| inherited(clause).next());
                let holds_state = decl.children.iter().any(|&child| {
                    let child = &file.decls[child];
                    child.kind == DeclKind::Var && child.is_stored_instance_property()
                });
                let mutating = if holds_state {
                    " As a `struct`, mark the tests that change its stored `var` properties `mutating`."
                } else {
                    ""
                };
                report_name(
                    reporter,
                    file,
                    decl,
                    format!(
                        "Make `{name}` a `struct` or an `actor`; Swift Testing creates a fresh suite instance for each test, and a class is needed only for teardown in `deinit`.{mutating}"
                    ),
                );
                if let Some(first) = first {
                    reporter.unless(Query::Not(Box::new(Query::Protocol(first.to_string()))));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@Suite(\"Loader\")\nstruct LoaderTests {}",
                "final class Loader {}",
                "final class LoaderTests {}",
                "final class LoaderTests: XCTestCase {}",
                "final class DataStreamIntegrationTests: BaseTestCase {}",
                "@Suite final class StoreTests {\n  let store = Store()\n  deinit { store.close() }\n  @Test func saves() {}\n}",
                "final class StoreChecks {\n  @Test func saves() {}\n  deinit {}\n}",
                "@Suite actor StoreTests {\n  @Test func saves() {}\n}",
                "actor StoreChecks {\n  @Test func saves() {}\n  deinit {}\n}",
            ]),
            invalid: strings(&[
                "@Suite(\"Loader\")\nfinal class LoaderTests {}",
                "final class LoaderChecks {\n  @Test func loads() {}\n}",
                "@Suite final class Checks: Sendable {\n  @Test func works() {}\n}",
                "protocol Fixture {}\n@Suite final class Checks: Fixture {\n  @Test func works() {}\n}",
                "final class CounterChecks {\n  var count = 0\n  @Test func increments() {\n    count += 1\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct TestNameNoTestPrefix;

impl Norm for TestNameNoTestPrefix {
    norm_meta! {
        id: "test-name-no-test-prefix",
        group: Testing,
        description: "Drop the `test` prefix from a `@Test` function; the attribute already marks it",
        known_problems: &[
            "The rename can collide with a member of the same name declared in another file, or break a reference from another file; regula checks the same file only, so the fix is unsafe.",
        ],
        autocorrect: Unsafe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let mut planned = HashSet::new();
        for decl in &file.decls {
            if decl.kind != DeclKind::Func || !decl.has_attribute("@Test") {
                continue;
            }
            let (Some(name), Some(token)) = (&decl.name, decl.name_token) else { continue };
            #[expect(
                clippy::disallowed_methods,
                reason = "the norm checks the spelling of the test function's name itself"
            )]
            let (rest, underscored) = match name.strip_prefix("test_") {
                Some(rest) => (rest, true),
                None => match name.strip_prefix("test") {
                    Some(rest) => (rest, false),
                    None => continue,
                },
            };
            let Some(head) = rest.chars().next() else { continue };
            if !head.is_alphabetic() || !underscored && !head.is_uppercase() {
                continue;
            }
            let target = super::naming::lower_first(rest);
            let (renamed, message) = if crate::swiftparse::token::keyword_kind(target.as_bytes()).is_keyword() {
                (format!("`{target}`"), format!("Rename `{name}` to `` `{target}` ``."))
            } else {
                (target.clone(), format!("Rename `{name}` to `{target}`."))
            };
            let token = &file.tokens[token];
            let owner = owner_name(file, decl);
            let taken = file.decls.iter().any(|other| {
                other.name.as_deref().map(bare) == Some(target.as_str())
                    && (other.parent == decl.parent || owner.is_some() && owner_name(file, other) == owner)
            });
            if taken || referenced_in(file, name) || !planned.insert((owner, target)) {
                reporter.report(token.start(), token.end(), message);
                continue;
            }
            let fix = vec![Edit { start: token.start(), end: token.end(), text: renamed }];
            reporter.report_with_fix(token.start(), token.end(), message, fix);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct T {\n  @Test\n  func load_WhenEmpty_ReturnsNothing() {}\n}",
                "struct T {\n  func testHelper() {}\n}",
                "struct T {\n  @Test func testing() {}\n  @Test func testableImports() {}\n}",
            ]),
            invalid: strings(&["struct T {\n  @Test func test_load() {}\n}"]),
            fixed: vec![
                (
                    "struct T {\n  @Test\n  func testLoad_WhenEmpty_ReturnsNothing() {}\n}\n".to_string(),
                    "struct T {\n  @Test\n  func load_WhenEmpty_ReturnsNothing() {}\n}\n".to_string(),
                ),
                (
                    "struct T {\n  @Test func testDefault() {}\n}\n".to_string(),
                    "struct T {\n  @Test func `default`() {}\n}\n".to_string(),
                ),
                (
                    "struct T {\n  let load = 1\n  @Test func testLoad() {}\n}\n".to_string(),
                    "struct T {\n  let load = 1\n  @Test func testLoad() {}\n}\n".to_string(),
                ),
                (
                    "struct T {\n  @Test func testURLParsing() {}\n  @Test func testID() {}\n}\n".to_string(),
                    "struct T {\n  @Test func urlParsing() {}\n  @Test func id() {}\n}\n".to_string(),
                ),
                (
                    "struct T {\n  @Test func testHelper() {}\n  func other() { testHelper() }\n}\n".to_string(),
                    "struct T {\n  @Test func testHelper() {}\n  func other() { testHelper() }\n}\n".to_string(),
                ),
                (
                    "struct T {\n  @Test func testHelper() {}\n  func other() { self.testHelper() }\n}\n".to_string(),
                    "struct T {\n  @Test func testHelper() {}\n  func other() { self.testHelper() }\n}\n".to_string(),
                ),
                (
                    "struct T {\n  @Test func testID() {}\n}\nextension T {\n  func id() {}\n}\n".to_string(),
                    "struct T {\n  @Test func testID() {}\n}\nextension T {\n  func id() {}\n}\n".to_string(),
                ),
                (
                    "struct T {\n  @Test func testLoad() {}\n  func show() { print(\"\\(testLoad())\") }\n}\n"
                        .to_string(),
                    "struct T {\n  @Test func testLoad() {}\n  func show() { print(\"\\(testLoad())\") }\n}\n"
                        .to_string(),
                ),
            ],
            path: None,
        }
    }
}

fn referenced_in(file: &SourceFile, name: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let text = file.text.as_bytes();
    let declared = file.decls.iter().filter(|decl| decl.name.as_deref().map(bare) == Some(name)).count();
    let mentions = file
        .text
        .match_indices(name)
        .filter(|&(at, _)| {
            let end = at + name.len();
            (at == 0 || !word(text[at - 1])) && (end == text.len() || !word(text[end]))
        })
        .count();
    mentions > declared
}

fn owner_name(file: &SourceFile, decl: &crate::syntax::Decl) -> Option<String> {
    decl.parent.and_then(|parent| file.decls[parent].name.clone())
}

#[expect(clippy::disallowed_methods, reason = "builds the renamed spelling of the name the norm checks")]
fn joined_camel(name: &str) -> Option<String> {
    let mut segments = name.split('_').filter(|segment| !segment.is_empty());
    let head = segments.next()?;
    if !head.starts_with(|c: char| c.is_ascii_lowercase())
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let mut out = head.to_string();
    for segment in segments {
        let mut chars = segment.chars();
        out.extend(chars.next().map(|c| c.to_ascii_uppercase()));
        out.push_str(chars.as_str());
    }
    Some(out)
}

const TEST_NAME_STYLES: &[&str] = &["lower_camel", "segments"];
const LOWER_CAMEL_TEST_PATTERN: &str = r"^[a-z][A-Za-z0-9]*$";
const SEGMENTS_TEST_PATTERN: &str = r"^[a-z][A-Za-z0-9]*_[A-Z][A-Za-z0-9]*_[A-Z][A-Za-z0-9]*$";

pub(super) struct TestNameShape;

impl Norm for TestNameShape {
    norm_meta! {
        id: "test-name-shape",
        group: Testing,
        on_by_default: false,
        description: "Name a `@Test` function in lowerCamelCase without underscores, or `method_Condition_Expected` with `enforced_style = \"segments\"`; `pattern` replaces the style's form (options: enforced_style, pattern)",
        options: &[
            crate::norm::OptionSpec::style("enforced_style", "supported_styles", TEST_NAME_STYLES),
            crate::norm::OptionSpec::string("pattern", LOWER_CAMEL_TEST_PATTERN),
        ],
    }
    fn validate_options(&self, options: &Options) -> Result<(), String> {
        let lower_camel = options.style("enforced_style", "supported_styles", TEST_NAME_STYLES) == "lower_camel";
        let default = if lower_camel { LOWER_CAMEL_TEST_PATTERN } else { SEGMENTS_TEST_PATTERN };
        regex(options.string("pattern", default))?;
        Ok(())
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let lower_camel = options.style("enforced_style", "supported_styles", TEST_NAME_STYLES) == "lower_camel";
        let default = if lower_camel { LOWER_CAMEL_TEST_PATTERN } else { SEGMENTS_TEST_PATTERN };
        let pattern = regex(options.string("pattern", default))?;
        for decl in &file.decls {
            if decl.kind != DeclKind::Func || !decl.has_attribute("@Test") {
                continue;
            }
            let (Some(name), Some(token)) = (&decl.name, decl.name_token) else { continue };
            if file.tokens[token].kind == TokenKind::RawIdent || pattern.is_match(name) {
                continue;
            }
            let message = if !lower_camel {
                format!(
                    "Rename the test `{name}` to the form `method_Condition_Expected`, such as `load_WhenEmpty_ReturnsNothing`."
                )
            } else if let Some(renamed) = joined_camel(name) {
                format!("Rename the test `{name}` to `{renamed}`.")
            } else {
                format!(
                    "Rename the test `{name}` in lowerCamelCase without underscores, such as `loadingAnEmptyListReturnsNothing`."
                )
            };
            report_name(reporter, file, decl, message);
        }
        Ok(())
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "segments",
            strings(&["struct T {\n  @Test\n  func execute_WithValidTitle_CreatesReminder() {}\n}"]),
            strings(&[
                "struct T {\n  @Test\n  func executeCreatesReminder() {}\n}",
                "struct T {\n  @Test(arguments: [1, 2])\n  func execute_Works(value: Int) {}\n}",
            ]),
        )]
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct T {\n  @Test\n  func executeWithValidTitleCreatesReminder() {}\n}",
                "struct T {\n  func helper() {}\n}",
                "struct T {\n  @Test\n  func `adds two numbers`() {}\n}",
            ]),
            invalid: strings(&[
                "struct T {\n  @Test\n  func execute_WithValidTitle_CreatesReminder() {}\n}",
                "struct T {\n  @Test\n  func ExecuteCreatesReminder() {}\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct AaaMarkers;

impl Norm for AaaMarkers {
    norm_meta! {
        id: "aaa-markers",
        group: Testing,
        on_by_default: false,
        description: "Mark a `@Test` function's sections with // Act and, when it asserts, // Assert (or // Act & Assert); // When and // Then count as the same markers"
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            if decl.kind != DeclKind::Func || !decl.has_attribute("@Test") {
                continue;
            }
            let Some((open, close)) = decl.body else { continue };
            let (mut act, mut assert, mut asserts) = (false, false, false);
            for token in &file.tokens[open..=close] {
                let text = token.text(&file.text).trim_end();
                if token.is_comment() {
                    match text {
                        "// Act" | "// When" => act = true,
                        "// Assert" | "// Then" => assert = true,
                        "// Act & Assert" | "// When & Then" | "// When/Then" => (act, assert) = (true, true),
                        _ => {}
                    }
                } else if token.kind == TokenKind::Pound && matches!(text, "#expect" | "#require") {
                    asserts = true;
                }
            }
            let mut missing = Vec::new();
            if !act {
                missing.push("`// Act`");
            }
            if asserts && !assert {
                missing.push("`// Assert`");
            }
            if !missing.is_empty() {
                let name = decl.name.as_deref().unwrap_or_default();
                report_name(
                    reporter,
                    file,
                    decl,
                    format!("Add {} to mark the sections of the test `{name}`.", missing.join(" and ")),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct T {\n  @Test\n  func run_WhenReady_Runs() {\n    // Arrange\n    let a = 1\n\n    // Act\n    let b = a + 1\n\n    // Assert\n    #expect(b == 2)\n  }\n}",
                "struct T {\n  @Test\n  func run_WhenEmpty_Throws() {\n    // Act & Assert\n    #expect(throws: E.self) { try run() }\n  }\n}",
                "struct T {\n  @Test\n  func run_WithoutCommand_Returns() {\n    // Act\n    run(arguments: [])\n  }\n}",
                "struct T {\n  @Test\n  func run_WhenReady_Runs() {\n    // Given\n    let a = 1\n\n    // When\n    let b = a + 1\n\n    // Then\n    #expect(b == 2)\n  }\n}",
            ]),
            invalid: strings(&[
                "struct T {\n  @Test\n  func run_WhenReady_Runs() {\n    let b = 1 + 1\n    #expect(b == 2)\n  }\n}",
                "struct T {\n  @Test\n  func run_WhenReady_Runs() {\n    // Act\n    let b = 1 + 1\n    #expect(b == 2)\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct RedundantSuite;

impl Norm for RedundantSuite {
    norm_meta! {
        id: "redundant-suite",
        group: Testing,
        description: "Remove a bare `@Suite` that gives no name and no traits",
        references: &[
            "https://github.com/swiftlang/swift-testing/blob/main/Sources/Testing/Testing.docc/OrganizingTests.md",
            "https://github.com/nicklockwood/SwiftFormat/blob/main/Rules.md#redundantSwiftTestingSuite",
        ],
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            for attribute in &decl.attributes {
                if attribute.name == "@Suite" && attribute.first == attribute.last {
                    let token = &file.tokens[attribute.first];
                    let fix = vec![removal_of(file, attribute.first)];
                    reporter.report_with_fix(
                        token.start(),
                        token.end(),
                        "Remove the bare `@Suite`; Swift Testing treats a type as a suite without it.",
                        fix,
                    );
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@Suite(\"Loader\")\nstruct LoaderTests {}",
                "@Suite(.serialized)\nstruct DatabaseTests {}",
            ]),
            invalid: strings(&["@Suite\nstruct LoaderTests {}"]),
            fixed: vec![
                (
                    "import Testing\n\n@Suite\nstruct LoaderTests {}\n".to_string(),
                    "import Testing\n\nstruct LoaderTests {}\n".to_string(),
                ),
                ("@Suite struct LoaderTests {}\n".to_string(), "struct LoaderTests {}\n".to_string()),
            ],
            path: None,
        }
    }
}

enum Bound {
    Constant,
    Elsewhere(u64),
    Unless(Vec<Query>),
    Unknown,
}

fn integer_constant(file: &SourceFile, index: usize) -> Option<Vec<Query>> {
    let decl = &file.decls[index];
    let (first, last) = decl.value?;
    let literal = match last - first {
        0 => true,
        1 => file.token_text(first) == "-" && file.tokens[first].end() == file.tokens[last].start(),
        _ => false,
    };
    if !literal
        || file.tokens[last].kind != TokenKind::Number
        || !(decl.kind == DeclKind::Let || decl.kind == DeclKind::Var && !decl.is_static())
    {
        return None;
    }
    binding(file, index, bare(decl.name.as_deref()?))
}

fn held(unless: Option<Vec<Query>>) -> Bound {
    match unless {
        Some(unless) if unless.is_empty() => Bound::Constant,
        Some(unless) => Bound::Unless(unless),
        None => Bound::Unknown,
    }
}

fn constant_bound(file: &SourceFile, node: usize) -> Bound {
    let syntax = &file.syntax;
    let constant = |known: bool| if known { Bound::Constant } else { Bound::Unknown };
    match syntax.kind(node) {
        NodeKind::IntegerLiteralExpr => Bound::Constant,
        #[expect(clippy::disallowed_methods, reason = "`-` is Swift's negation prefix operator")]
        NodeKind::PrefixOperatorExpr => constant(
            node_text(file, node).starts_with('-')
                && matches!(syntax.children(node).exact(), Some([operand]) if syntax.kind(operand) == NodeKind::IntegerLiteralExpr),
        ),
        NodeKind::DeclReferenceExpr => {
            let start = syntax.nodes[node].start as usize;
            let name = node_text(file, node).trim();
            match file.bindings().declared_by(name, start) {
                Some(index) => held(integer_constant(file, index)),
                None if !file.bindings().hides(name, start) => Bound::Elsewhere(name_key(name)),
                None => Bound::Unknown,
            }
        }
        NodeKind::MemberAccessExpr => {
            let text = node_text(file, node);
            let Some((owner, member)) = text.trim().rsplit_once('.') else { return Bound::Unknown };
            let start = syntax.nodes[node].start as usize;
            let found = if owner == "Self" {
                file.bindings().declared_by(member, start)
            } else {
                file.decls.iter().position(|decl| {
                    decl.name.as_deref() == Some(member)
                        && decl.parent.is_some_and(|parent| file.decls[parent].name.as_deref() == Some(owner))
                })
            };
            match found {
                Some(index) => held(integer_constant(file, index)),
                None if owner != "Self" => Bound::Elsewhere(static_member_key(owner, member)),
                None => Bound::Unknown,
            }
        }
        _ => Bound::Unknown,
    }
}

type Unresolved = (Vec<u64>, Vec<Query>);

#[expect(clippy::disallowed_methods, reason = "`#expect` is the expectation macro Swift Testing defines")]
fn loops_over_literal_inputs(file: &SourceFile, statement: usize) -> Option<Unresolved> {
    let syntax = &file.syntax;
    let [before, last, body] = syntax.children(statement).last_chunk()?;
    let start = syntax.nodes[last].start as usize;
    let previous = file.code.partition_point(|&token| file.code_token(token).start() < start);
    let after_where = previous > 0 && file.code_text(file.code[previous - 1]) == "where";
    let sequence = if after_where { before } else { last };
    let mut elsewhere = Vec::new();
    let mut unless = Vec::new();
    match syntax.kind(sequence) {
        NodeKind::CollectionExpr => {}
        NodeKind::SequenceExpr => {
            let [low, operator, high] = syntax.children(sequence).exact()?;
            if syntax.kind(operator) != NodeKind::BinaryOperatorExpr
                || !matches!(node_text(file, operator).trim(), "..." | "..<")
            {
                return None;
            }
            for bound in [low, high] {
                match constant_bound(file, bound) {
                    Bound::Constant => {}
                    Bound::Elsewhere(key) => elsewhere.push(key),
                    Bound::Unless(queries) => unless.extend(queries),
                    Bound::Unknown => return None,
                }
            }
        }
        _ => return None,
    }
    (syntax.kind(body) == NodeKind::CodeBlock
        && syntax.of_kind_within(NodeKind::MacroExpansionExpr, body).any(|expansion| {
            node_text(file, expansion)
                .strip_prefix("#expect")
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        }))
    .then_some((elsewhere, unless))
}

pub(super) struct TestNoLoop;

impl Norm for TestNoLoop {
    norm_meta! {
        id: "test-no-loop",
        known_problems: &[
            "A loop whose range bound is held in a `public` or `open` member `var`, in a `var` with a property wrapper, or computed or returned by a call goes unreported: code outside the run, or the wrapper's own code, can change the first two, and only running the test gives the value of the third. Declare the bound with `let` to have the loop reported.",
        ],
        group: Testing,
        description: "Parameterize a test with `@Test(arguments:)` instead of looping over a literal array or range of inputs inside it",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for function in syntax.of_kind(NodeKind::Decl(PortKind::Func)) {
            if !is_test_function(file, function) {
                continue;
            }
            let mut loops: Vec<(u32, Unresolved)> = syntax
                .of_kind_within(NodeKind::ForStmt, function)
                .filter_map(|statement| {
                    loops_over_literal_inputs(file, statement).map(|found| (syntax.nodes[statement].start, found))
                })
                .collect();
            loops.sort_by_key(|(start, (names, unless))| (!names.is_empty() || !unless.is_empty(), *start));
            if let Some((start, (names, unless))) = loops.into_iter().next() {
                let start = start as usize;
                reporter.report(
                    start,
                    start + "for".len(),
                    "Pass the inputs through `@Test(arguments:)` instead of looping over them.",
                );
                if !names.is_empty() {
                    reporter.unless(Query::NotIntegerConstants(names));
                }
                for query in unless {
                    reporter.unless(query);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct T {\n  @Test(arguments: [\"\", \" \"])\n  func validate_WithBlank_Throws(input: String) {\n    // Act & Assert\n    #expect(throws: E.self) { try validate(input) }\n  }\n}",
                "struct T {\n  func helper() {\n    for item in items { use(item) }\n  }\n}",
                "struct T {\n  @Test\n  func append_PastCapacity_DropsOldest() {\n    // Act\n    for index in 1...5 { sut.append(index) }\n\n    // Assert\n    #expect(sut.count == 3)\n  }\n}",
                "struct T {\n  @Test\n  func timelines_Match() {\n    for pair in zip(first.timeline, second.timeline) {\n      #expect(pair.0 == pair.1)\n    }\n  }\n}",
                "struct T {\n  @Test\n  func elements_Match() {\n    for i in 0..<count {\n      #expect(sut[i] == i)\n    }\n  }\n}",
                "struct T {\n  @Test\n  func grown_IsPositive() {\n    var count = 3\n    count += 1\n    for value in 0..<count {\n      #expect(value >= 0)\n    }\n  }\n}",
                "struct T {\n  static var count = 3\n  @Test\n  func square_IsPositive() {\n    for value in 0..<Self.count {\n      #expect(value * value >= 0)\n    }\n  }\n}",
            ]),
            invalid: strings(&[
                "struct T {\n  @Test\n  func validate_WithBlanks_Throws() {\n    for input in [\"\", \" \"] {\n      #expect(throws: E.self) { try validate(input) }\n    }\n  }\n}",
                "struct T {\n  @Test\n  func square_IsPositive() {\n    let count = 3\n    for value in 0..<count {\n      #expect(value * value >= 0)\n    }\n  }\n}",
                "struct T {\n  static let count = 3\n  @Test\n  func square_IsPositive() {\n    for value in 0..<Self.count {\n      #expect(value * value >= 0)\n    }\n  }\n}",
                "struct T {\n  @Test\n  func square_IsPositive() {\n    for value in -3...3 {\n      #expect(value * value >= 0)\n    }\n  }\n}",
                "struct T {\n  @Test\n  func square_IsPositive() {\n    var count = 3\n    for value in 0..<count {\n      #expect(value * value >= 0)\n    }\n  }\n}",
                "final class T {\n  var count = 3\n  @Test\n  func square_IsPositive() {\n    for value in 0..<count {\n      #expect(value * value >= 0)\n    }\n  }\n}",
                "struct T {\n  @Test\n  func square_IsPositive() {\n    let low = -3\n    for value in low...3 {\n      #expect(value * value >= 0)\n    }\n  }\n}",
                "struct T {\n  @Test\n  func square_IsPositive() {\n    values: for value: Int in 0 ..< 3 {\n      #expect(value >= 0)\n    }\n  }\n}",
                "struct T {\n  @Test\n  func square_IsPositive() {\n    for value in [1, -2, 3] where value > 0 {\n      #expect(value * value > 0)\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn is_test_scope(file: &SourceFile, decl: &Decl) -> bool {
    match decl.kind {
        DeclKind::Func => decl.has_attribute("@Test"),
        kind if kind.is_type() => {
            decl.has_attribute("@Suite")
                || decl.children.iter().any(|&child| {
                    let member = &file.decls[child];
                    member.kind == DeclKind::Func && member.has_attribute("@Test")
                })
                || kind == DeclKind::Class
                    && decl
                        .inherits
                        .as_deref()
                        .is_some_and(|inherits| super::bugs::inherited_names(inherits).any(|name| name == "XCTestCase"))
        }
        _ => false,
    }
}

pub(crate) struct TestScopes(std::sync::OnceLock<ScopeRanges>);

impl Default for TestScopes {
    fn default() -> Self {
        // Declaration-only and released files have no test scopes to build.
        Self(std::sync::OnceLock::from(ScopeRanges::default()))
    }
}

impl TestScopes {
    pub(crate) fn new() -> Self {
        Self(std::sync::OnceLock::new())
    }

    fn get(&self, file: &SourceFile) -> &ScopeRanges {
        self.0.get_or_init(|| ScopeRanges::of(file))
    }
}

#[derive(Default)]
struct ScopeRanges {
    tests: Vec<(usize, usize, Option<Query>)>,
    subclasses: Vec<(usize, usize, usize)>,
}

struct Helper<'a> {
    name: &'a str,
    start: usize,
    end: usize,
    shared: bool,
    group: usize,
}

#[derive(Default)]
struct HelperCalls {
    helpers: Vec<usize>,
    references: Vec<usize>,
    uncovered: usize,
}

#[derive(Clone, Copy)]
enum HelperScope {
    Outside,
    Unconditional,
    Conditional(usize),
}

struct HelperReference {
    start: usize,
    end: usize,
    group: usize,
    scope: HelperScope,
}

fn superclass(decl: &Decl) -> Option<&str> {
    decl.inherits.as_deref().and_then(|clause| crate::module::inherited(clause).next())
}

fn either(queries: impl IntoIterator<Item = Query>) -> Option<Query> {
    queries.into_iter().reduce(|first, second| Query::Either(Box::new(first), Box::new(second)))
}

impl ScopeRanges {
    fn is_empty(&self) -> bool {
        self.tests.is_empty() && self.subclasses.is_empty()
    }

    fn of(file: &SourceFile) -> Self {
        let mut scopes = Self::default();
        for (index, decl) in file.decls.iter().enumerate() {
            let range = (file.decl_start(decl), file.decl_end(decl));
            if is_test_scope(file, decl) {
                scopes.tests.push((range.0, range.1, None));
            } else if decl.kind == DeclKind::Class && superclass(decl).is_some() {
                scopes.subclasses.push((range.0, range.1, index));
            }
        }
        scopes.add_helpers(file);
        scopes
    }

    fn add_helpers(&mut self, file: &SourceFile) {
        let mut by_name = HashMap::new();
        let mut groups = Vec::<HelperCalls>::new();
        let mut helpers = Vec::new();
        for decl in file
            .decls
            .iter()
            .filter(|decl| decl.kind == DeclKind::Func && decl.parent.is_none() && !is_test_scope(file, decl))
        {
            let Some(name) = decl.name.as_deref() else { continue };
            let group = *by_name.entry(name).or_insert_with(|| {
                groups.push(HelperCalls::default());
                groups.len() - 1
            });
            groups[group].helpers.push(helpers.len());
            helpers.push(Helper {
                name,
                start: file.decl_start(decl),
                end: file.decl_end(decl),
                shared: !decl.is_private(),
                group,
            });
        }
        if helpers.is_empty() {
            return;
        }
        let mut references = Vec::new();
        for reference in file.syntax.of_kind(NodeKind::DeclReferenceExpr) {
            let name = bare(node_text(file, reference).trim());
            let Some(&group) = by_name.get(name) else { continue };
            let (start, end) = node_range(file, reference);
            groups[group].references.push(references.len());
            references.push(HelperReference { start, end, group, scope: HelperScope::Outside });
        }
        let mut by_start: Vec<_> = (0..references.len()).collect();
        by_start.sort_unstable_by_key(|&index| references[index].start);

        // At this point every recorded test scope is unconditional.
        let mut tests: Vec<_> = self.tests.iter().map(|&(start, end, _)| (start, end)).collect();
        tests.sort_unstable();
        let mut tests = tests.into_iter().peekable();
        let mut test_end: Option<usize> = None;
        for &index in &by_start {
            let reference = &mut references[index];
            while let Some((_, end)) = tests.next_if(|&(start, _)| start <= reference.start) {
                test_end = Some(test_end.map_or(end, |previous| previous.max(end)));
            }
            if test_end.is_some_and(|end| reference.end <= end) {
                reference.scope = HelperScope::Unconditional;
            } else {
                groups[reference.group].uncovered += 1;
            }
        }

        // A helper unlocked by an earlier declaration can still run in the same pass.
        let mut ready: BTreeSet<_> = helpers
            .iter()
            .enumerate()
            .filter(|(_, helper)| {
                let calls = &groups[helper.group];
                calls.uncovered == 0 && (helper.shared || !calls.references.is_empty())
            })
            .map(|(index, _)| (0, index))
            .collect();
        while let Some((pass, index)) = ready.pop_first() {
            let helper = &helpers[index];
            let calls = &groups[helper.group].references;
            let conditions = calls.iter().filter_map(|&call| match references[call].scope {
                HelperScope::Conditional(scope) => self.tests[scope].2.clone(),
                _ => None,
            });
            let shared = helper.shared.then(|| {
                let outside = Query::CalledOutsideTests(helper.name.to_string());
                if calls.is_empty() {
                    Query::Either(
                        Box::new(Query::Not(Box::new(Query::CalledInTests(helper.name.to_string())))),
                        Box::new(outside),
                    )
                } else {
                    outside
                }
            });
            let condition = either(conditions.chain(shared));
            let scope = if condition.is_some() {
                HelperScope::Conditional(self.tests.len())
            } else {
                HelperScope::Unconditional
            };
            self.tests.push((helper.start, helper.end, condition));

            let first = by_start.partition_point(|&call| references[call].start < helper.start);
            for &call in &by_start[first..] {
                let reference = &mut references[call];
                if reference.start > helper.end {
                    break;
                }
                if reference.end > helper.end || matches!(reference.scope, HelperScope::Unconditional) {
                    continue;
                }
                if matches!(reference.scope, HelperScope::Outside) {
                    let calls = &mut groups[reference.group];
                    calls.uncovered -= 1;
                    if calls.uncovered == 0 {
                        for &next in &calls.helpers {
                            ready.insert((pass + usize::from(next <= index), next));
                        }
                    }
                }
                reference.scope = scope;
            }
        }
    }

    fn containing(&self, start: usize, end: usize) -> Option<Option<&Query>> {
        let mut found = None;
        for (_, _, condition) in self.tests.iter().filter(|&&(first, last, _)| first <= start && end <= last) {
            match condition {
                None => return Some(None),
                Some(condition) => found = Some(Some(condition)),
            }
        }
        found
    }

    fn query(&self, file: &SourceFile, start: usize, end: usize) -> Option<Option<Query>> {
        if let Some(condition) = self.containing(start, end) {
            return Some(condition.cloned());
        }
        let &(_, _, class) = self.subclasses.iter().find(|&&(first, last, _)| first <= start && end <= last)?;
        Some(superclass(&file.decls[class]).map(|superclass| Query::NotTestCase(superclass.to_string())))
    }
}

pub(crate) struct TestReferences {
    own: Vec<u64>,
    tests: Vec<(usize, usize)>,
}

impl TestReferences {
    pub(crate) fn of(file: &SourceFile) -> Self {
        let mut own: Vec<u64> = file
            .decls
            .iter()
            .filter(|decl| decl.parent.is_none())
            .filter_map(|decl| decl.name.as_deref())
            .map(crate::module::qualified_key)
            .collect();
        own.sort_unstable();
        let mut ranges: Vec<(usize, usize)> = file
            .tests
            .get(file)
            .tests
            .iter()
            .filter(|(.., condition)| condition.is_none())
            .map(|&(first, last, _)| (first, last))
            .collect();
        ranges.sort_unstable();
        let mut tests: Vec<(usize, usize)> = Vec::new();
        for (first, last) in ranges {
            match tests.last_mut() {
                Some(previous) if first <= previous.1 => previous.1 = previous.1.max(last),
                _ => tests.push((first, last)),
            }
        }
        Self { own, tests }
    }

    pub(crate) fn read(&self, file: &SourceFile, name: &str, start: usize, end: usize) -> Option<(u64, bool)> {
        let key = crate::module::qualified_key(name);
        if self.own.binary_search(&key).is_ok() {
            return None;
        }
        let at = self.tests.partition_point(|&(first, _)| first <= start);
        let tested = at > 0 && end <= self.tests[at - 1].1;
        if tested && file.bindings().keyed_declared_by(key, name, start).is_some() {
            return None;
        }
        Some((key, tested))
    }
}

const TEST_SCOPE_PROBLEMS: &[&str] = &[
    "A class that inherits `XCTestCase` through a base class declared outside the project and outside the sources of its dependencies, such as a class of a binary framework or of a package not fetched, is not seen as a test and goes unchecked: a binary has no Swift source to read. Fetch the package into `.build/checkouts` or Xcode's `SourcePackages`, or declare the base class in the project.",
    "A base class declared in code the run does not read, such as a binary framework or a package not fetched, is taken for a class of the same name that only another module of the run declares: when no module the class's target depends on declares the name, the run looks in every module, and holds back only when two of them declare it differently. Fetch the package so that its sources are read, or rename one of the two classes.",
];

pub(super) struct TestsNoRealIo;

impl Norm for TestsNoRealIo {
    norm_meta! {
        id: "tests-no-real-io",
        scan_needs: crate::module::ScanNeeds::TEST_REFERENCES,
        known_problems: TEST_SCOPE_PROBLEMS,
        group: Testing,
        description: "Hand a test a stand-in instead of real time, files or processes: Swift Testing runs tests in parallel in one process, on arbitrary tasks, so a real sleep, file or process makes a test slow or flaky; a test is a `@Test` function, a `@Suite` type, a type holding `@Test` functions or an `XCTestCase` subclass (options: calls, members)",
        options: &[
            crate::norm::OptionSpec::strings("calls", &["Task.sleep", "Process", "WKWebView"]),
            crate::norm::OptionSpec::strings("members", &["FileManager.default"]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let scopes = file.tests.get(file);
        if scopes.is_empty() {
            return Ok(());
        }
        let calls = options.strings("calls", &["Task.sleep", "Process", "WKWebView"]);
        let members = options.strings("members", &["FileManager.default"]);
        let mut uses = Vec::new();
        for call in &calls {
            uses.extend(uses_of(file, call, true).map(|found| (found, call)));
        }
        for member in &members {
            uses.extend(uses_of(file, member, false).map(|found| (found, member)));
        }
        uses.sort_by(|(one, first), (other, second)| (one.range(), first).cmp(&(other.range(), second)));
        for (found, path) in uses {
            let Some(scope) = scopes.query(file, found.start, found.end) else { continue };
            report_use(reporter, path, found, format!("Replace `{path}` with a stand-in the test controls."));
            if let Some(query) = scope {
                reporter.unless(query);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@Test func loads() {\n  let clock = MockClock()\n}",
                "@Test func info() {\n  let p = ProcessInfo.processInfo\n}",
                "func retry() async throws {\n  try await Task.sleep(for: .seconds(1))\n}",
                "final class Loader {\n  let manager = FileManager.default\n}",
                "@Test func loads() {\n  prepare()\n}\nfunc prepare() {\n  let fm = FileManager.default\n}\nfunc run() {\n  prepare()\n}",
            ]),
            invalid: strings(&[
                "@Test func waits() async throws {\n  try await Task.sleep(for: .seconds(1))\n}",
                "@Test func loads() {\n  prepare()\n}\nfunc prepare() {\n  fill()\n}\nfunc fill() {\n  let fm = FileManager.default\n}",
                "@Suite struct FileTests {\n  let fm = FileManager.default\n}",
                "final class RunnerTests: XCTestCase {\n  func testRun() {\n    let p = Process()\n  }\n}",
                "struct LoaderTests {\n  @Test func loads() {}\n  func helper() {\n    let fm = FileManager.default\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct TestsNoSharedState;

impl Norm for TestsNoSharedState {
    norm_meta! {
        id: "tests-no-shared-state",
        scan_needs: crate::module::ScanNeeds::TEST_REFERENCES,
        known_problems: TEST_SCOPE_PROBLEMS,
        group: Testing,
        description: "Reach no singleton (`Type.shared`), UserDefaults.standard or NotificationCenter.default from a test, and declare no stored `static var` on a test type; inject a stand-in or use `static let` or an instance property: Swift Testing runs tests in parallel in one process, so state shared across the process lets tests change each other's results; a test is a `@Test` function, a `@Suite` type, a type holding `@Test` functions or an `XCTestCase` subclass (options: members, paths)",
        options: &[
            crate::norm::OptionSpec::strings("members", &["shared"]),
            crate::norm::OptionSpec::strings("paths", &["UserDefaults.standard", "NotificationCenter.default"]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let scopes = file.tests.get(file);
        if scopes.is_empty() {
            return Ok(());
        }
        let members = options.strings("members", &["shared"]);
        let paths = options.strings("paths", &["UserDefaults.standard", "NotificationCenter.default"]);
        let syntax = &file.syntax;
        for access in syntax.of_kind(NodeKind::MemberAccessExpr) {
            let Some([owner]) = syntax.children(access).exact() else { continue };
            if syntax.kind(owner) != NodeKind::DeclReferenceExpr {
                continue;
            }
            let (owner_text, (start, end)) = (node_text(file, owner), node_range(file, access));
            #[expect(clippy::disallowed_methods, reason = "`.` is Swift's member access")]
            let Some(member_text) =
                file.text[syntax.nodes[owner].end as usize..end].trim_start().strip_prefix('.').map(str::trim_start)
            else {
                continue;
            };
            let named = members.contains(&member_text);
            #[expect(
                clippy::disallowed_methods,
                reason = "compares the member access with the paths the configuration names"
            )]
            let listed = paths
                .iter()
                .any(|path| path.strip_prefix(owner_text).and_then(|rest| rest.strip_prefix('.')) == Some(member_text));
            if !named && !listed {
                continue;
            }
            let Some(scope) = scopes.query(file, start, end) else { continue };
            let declared = if named { file.bindings().declared_by(owner_text, start) } else { None };
            let singleton = named && declared.is_none_or(|index| file.decls[index].kind.is_type());
            if singleton || listed {
                let path = format!("{owner_text}.{member_text}");
                reporter.report(start, end, format!("Inject a stand-in instead of reaching `{path}` from a test."));
                if !listed && declared.is_none() {
                    reporter.unless(Query::Not(Box::new(Query::KnownType(owner_text.to_string()))));
                }
                if let Some(query) = scope {
                    reporter.unless(query);
                }
            }
        }
        let mut owner_scopes: Option<OwnerScopes> = None;
        for decl in &file.decls {
            if decl.kind != DeclKind::Var || !decl.is_static() || decl.computed || decl.has_attribute("@TaskLocal") {
                continue;
            }
            let Some(parent) = decl.parent else { continue };
            let Some(scope) =
                owner_scopes.get_or_insert_with(|| OwnerScopes::build(file, scopes)).scope_for_owner(file, parent)
            else {
                continue;
            };
            let bounds = file.bound_of(decl);
            if bounds.is_empty() {
                let name = decl.name.as_deref().unwrap_or("property");
                report_name(
                    reporter,
                    file,
                    decl,
                    format!(
                        "Avoid stored `static var {name}` on a test type; mutable static state is shared across parallel tests. Use `static let` or an instance property."
                    ),
                );
                if let Some(query) = scope {
                    reporter.unless(query);
                }
            } else {
                for bound in bounds {
                    let token = &file.tokens[bound.token];
                    let name = token.text(&file.text);
                    reporter.report(
                        token.start(),
                        token.end(),
                        format!(
                            "Avoid stored `static var {name}` on a test type; mutable static state is shared across parallel tests. Use `static let` or an instance property."
                        ),
                    );
                    if let Some(query) = &scope {
                        reporter.unless(query.clone());
                    }
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@Test func loads() {\n  let service = MockReminderService()\n}",
                "@Test func reads() {\n  let shared = sut.shared\n}",
                "final class AppDelegate {\n  let session = URLSession.shared\n}",
                "final class Downloader: NSObject {\n  let session = URLSession.shared\n}",
                "@Suite struct SettingsTests {\n  static let timeout = 5\n}",
                "@Suite struct SettingsTests {\n  static var timeout: Int { 5 }\n}",
                "struct Counter {\n  static var count = 0\n}",
            ]),
            invalid: strings(&[
                "final class ReminderService {\n  static let shared = ReminderService()\n}\n@Test func loads() {\n  let service = ReminderService.shared\n}",
                "@Suite struct SettingsTests {\n  init() {\n    UserDefaults.standard.set(true, forKey: \"k\")\n  }\n}",
                "final class SessionTests: XCTestCase {\n  func testLoad() {\n    let defaults = UserDefaults.standard\n  }\n}",
                "final class FileSystem {\n  static let shared = FileSystem()\n}\n@Test func path() {\n  let path = \"\\(FileSystem.shared)/a\"\n}",
                "class BaseTestCase: XCTestCase {}\nfinal class LoadTests: BaseTestCase {\n  func testLoad() {\n    let defaults = UserDefaults.standard\n  }\n}",
                "@Suite struct SettingsTests {\n  static var count = 0\n}",
                "struct LoaderTests {\n  static var calls = 0\n  @Test func loads() {}\n}",
            ]),
            ..Examples::default()
        }
    }
}

struct OwnerScopes {
    tests_by_range: HashMap<(usize, usize), Option<Query>>,
    subclasses_by_decl: HashMap<usize, Option<Query>>,
    extension_targets: Option<HashMap<String, Option<Query>>>,
}

impl OwnerScopes {
    fn build(file: &SourceFile, scopes: &ScopeRanges) -> Self {
        let mut tests_by_range: HashMap<(usize, usize), Option<Query>> = HashMap::with_capacity(scopes.tests.len());
        for &(first, last, ref condition) in &scopes.tests {
            tests_by_range
                .entry((first, last))
                .and_modify(|existing| {
                    if existing.is_some() {
                        *existing = condition.clone();
                    }
                })
                .or_insert_with(|| condition.clone());
        }
        let subclasses_by_decl: HashMap<usize, Option<Query>> = scopes
            .subclasses
            .iter()
            .map(|&(_, _, class)| {
                (class, superclass(&file.decls[class]).map(|name| Query::NotTestCase(name.to_string())))
            })
            .collect();
        Self { tests_by_range, subclasses_by_decl, extension_targets: None }
    }

    fn direct_scope(&self, file: &SourceFile, decl_index: usize) -> Option<Option<Query>> {
        let mut current = Some(decl_index);
        let mut found_conditional = None;
        while let Some(index) = current {
            let decl = &file.decls[index];
            if let Some(condition) = self.tests_by_range.get(&(file.decl_start(decl), file.decl_end(decl))) {
                match condition {
                    None => return Some(None),
                    Some(cond) => found_conditional = Some(cond.clone()),
                }
            }
            current = decl.parent;
        }
        if let Some(cond) = found_conditional {
            return Some(Some(cond));
        }
        let mut current = Some(decl_index);
        while let Some(index) = current {
            if let Some(query) = self.subclasses_by_decl.get(&index) {
                return Some(query.clone());
            }
            current = file.decls[index].parent;
        }
        None
    }

    fn extension_target_scope(&mut self, file: &SourceFile, raw_name: &str) -> Option<Option<Query>> {
        if self.extension_targets.is_none() {
            let mut map = HashMap::new();
            for (index, candidate) in file.decls.iter().enumerate() {
                if candidate.kind.is_type()
                    && let Some(scope) = self.direct_scope(file, index)
                {
                    map.entry(super::qualified_name(file, index)).or_insert(scope);
                }
            }
            self.extension_targets = Some(map);
        }
        self.extension_targets.as_ref()?.get(extension_target_name(raw_name)).cloned()
    }

    fn scope_for_owner(&mut self, file: &SourceFile, parent: usize) -> Option<Option<Query>> {
        if let Some(scope) = self.direct_scope(file, parent) {
            return Some(scope);
        }
        let owner = &file.decls[parent];
        if owner.kind == DeclKind::Extension
            && let Some(raw_name) = owner.name.as_deref()
        {
            return self.extension_target_scope(file, raw_name);
        }
        None
    }
}

fn extension_target_name(raw_name: &str) -> &str {
    let name = raw_name.split([':', '<']).next().unwrap_or(raw_name).trim();
    if let Some((index, _)) = name.match_indices("where").find(|&(idx, _)| {
        name[..idx].chars().next_back().is_some_and(char::is_whitespace)
            && name[idx + "where".len()..].chars().next().is_some_and(char::is_whitespace)
    }) {
        name[..index].trim()
    } else {
        name
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn testNameNoTestPrefix_WithCollidingRenames_FixesOnlyOnePerScope() {
        let source = "struct A {\n  @Test func testLoad() {}\n  @Test func test_load() {}\n}\nstruct B {\n  @Test func test_load() {}\n}\n";
        let found = crate::module::settled(TestNameNoTestPrefix, &[source]);
        assert_eq!(found[0].iter().map(|finding| finding.fix.len()).collect::<Vec<_>>(), [1, 0, 1]);

        let edits = found[0].iter().flat_map(|finding| &finding.fix).collect::<Vec<_>>();
        let fixed = crate::engine::apply(source, &edits);
        assert_eq!(
            fixed,
            "struct A {\n  @Test func load() {}\n  @Test func test_load() {}\n}\nstruct B {\n  @Test func load() {}\n}\n"
        );
        let found = crate::module::settled(TestNameNoTestPrefix, &[&fixed]);
        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].fix.is_empty());
    }

    const BASE: &str = "class BaseTestCase: XCTestCase {}\n";
    const MIDDLE: &str = "class AuthenticationTestCase: BaseTestCase {}\n";
    const USES: &str = "final class BasicAuthenticationTestCase: AuthenticationTestCase {\n  func testLogin() {\n    let session = URLSession.shared\n    let fm = FileManager.default\n  }\n}\nfinal class Downloader: NSObject {\n  let session = URLSession.shared\n  let fm = FileManager.default\n}\n";

    fn lines(findings: &[crate::norm::Finding]) -> Vec<usize> {
        let file = SourceFile::parse("F.swift", USES.to_string());
        findings.iter().map(|finding| file.line_of(finding.start)).collect()
    }

    #[test]
    fn testsNoSharedState_WithXCTestCaseReachedThroughBaseClassesInOtherFiles_ReportsOnlyTheTestClass() {
        let findings = crate::module::settled(TestsNoSharedState, &[USES, MIDDLE, BASE, "final class URLSession {}\n"]);

        assert_eq!(lines(&findings[0]), [3]);
    }

    #[test]
    fn testsNoSharedState_WithStoredStaticVarOnTestType_ReportsOnlyMutableStoredProperties() {
        let source = "@Suite struct SuiteTests {\n  static var count = 0\n  static var observed = 0 { didSet {} }\n  static let limit = 10\n  static var computed: Int { count }\n  var instance = 0\n}\nstruct TestHolder {\n  static var sharedFlag = false\n  @Test func runs() {}\n}\nfinal class LegacyTests: XCTestCase {\n  static var token: String?\n  func testRuns() {}\n}\nstruct Helper {\n  static var count = 0\n}\n";
        let findings = crate::module::settled(TestsNoSharedState, &[source]);
        let names: Vec<&str> = findings[0].iter().map(|finding| &source[finding.start..finding.end]).collect();

        assert_eq!(names, ["count", "observed", "sharedFlag", "token"]);
    }

    #[test]
    fn testsNoSharedState_WithMultipleStoredStaticVarBindings_ReportsEachName() {
        let source = "@Suite struct SuiteTests {\n  static var first = 0, second = 1\n}\n";
        let findings = crate::module::settled(TestsNoSharedState, &[source]);
        let names: Vec<&str> = findings[0].iter().map(|finding| &source[finding.start..finding.end]).collect();

        assert_eq!(names, ["first", "second"]);
    }

    #[test]
    fn testsNoSharedState_WithStoredStaticVarOnIndirectXCTestCase_ReportsSameFileAndCrossFile() {
        let same_file =
            "class BaseTestCase: XCTestCase {}\nfinal class LoadTests: BaseTestCase {\n  static var count = 0\n}\n";
        let same_findings = crate::module::settled(TestsNoSharedState, &[same_file]);
        let same_names: Vec<&str> =
            same_findings[0].iter().map(|finding| &same_file[finding.start..finding.end]).collect();
        assert_eq!(same_names, ["count"]);

        let base = "class BaseTestCase: XCTestCase {}\n";
        let sub = "final class LoadTests: BaseTestCase {\n  static var count = 0\n}\n";
        let cross_findings = crate::module::settled(TestsNoSharedState, &[sub, base]);
        let cross_names: Vec<&str> = cross_findings[0].iter().map(|finding| &sub[finding.start..finding.end]).collect();
        assert_eq!(cross_names, ["count"]);
    }

    #[test]
    fn testsNoSharedState_WithStoredStaticVarInSameFileExtension_ReportsTestType() {
        let source = "@Suite struct SuiteTests {}\nextension SuiteTests {\n  static var count = 0\n}\nextension SuiteTests: Sendable {\n  static var flag = false\n}\nstruct Helper {}\nextension Helper {\n  static var count = 0\n}\n";
        let findings = crate::module::settled(TestsNoSharedState, &[source]);
        let names: Vec<&str> = findings[0].iter().map(|finding| &source[finding.start..finding.end]).collect();
        assert_eq!(names, ["count", "flag"]);
    }

    #[test]
    fn testsNoSharedState_WithTaskLocalStaticVarOnTestType_Allows() {
        let source =
            "@Suite struct SuiteTests {\n  @TaskLocal static var requestID = \"\"\n  static var mutable = 0\n}\n";
        let findings = crate::module::settled(TestsNoSharedState, &[source]);
        let names: Vec<&str> = findings[0].iter().map(|finding| &source[finding.start..finding.end]).collect();
        assert_eq!(names, ["mutable"]);
    }

    #[test]
    fn testsNoSharedState_WithStaticVarInConstrainedExtension_Reports() {
        let source =
            "@Suite struct GenericTests<T> {}\nextension GenericTests where T == Int {\n  static var x = 0\n}\n";
        let findings = crate::module::settled(TestsNoSharedState, &[source]);
        let names: Vec<&str> = findings[0].iter().map(|finding| &source[finding.start..finding.end]).collect();
        assert_eq!(names, ["x"]);
    }

    #[test]
    fn testsNoSharedState_WithManyTypesAndExtensionStaticVars_StaysFast() {
        use std::fmt::Write as _;
        let mut source = String::from("class Base: NSObject {}\n");
        for index in 0..300 {
            let _ = writeln!(source, "struct Model{index} {{}}\nextension Model{index} {{ static var cache = 0 }}");
        }

        let started = std::time::Instant::now();
        let findings = crate::module::settled(TestsNoSharedState, &[&source]);
        let elapsed = started.elapsed();

        assert!(findings[0].is_empty(), "{:?}", findings[0]);
        assert!(elapsed.as_secs() < 3, "took {elapsed:?}");
    }

    #[test]
    fn testsNoRealIo_WithXCTestCaseReachedThroughBaseClassesInOtherFiles_ReportsOnlyTheTestClass() {
        let findings = crate::module::settled(TestsNoRealIo, &[USES, MIDDLE, BASE]);

        assert_eq!(lines(&findings[0]), [4]);
    }

    #[test]
    fn testsNoRealIo_WithTheBaseClassOutsideTheRun_ReportsNothing() {
        let findings = crate::module::settled(TestsNoRealIo, &[USES, MIDDLE]);

        assert!(findings[0].is_empty(), "{:?}", findings[0]);
    }

    #[test]
    fn testsNoRealIo_WithAHelperOtherFilesCall_ReportsItOnlyWhenOnlyTestsCallIt() {
        let helper = "func makeStore() -> Store {\n  Store(root: FileManager.default.homeDirectoryForCurrentUser)\n}\n";
        let private_helper = "private func makeStore() {\n  _ = FileManager.default\n}\n";
        let test = "@Test func loads() {\n  let store = makeStore()\n}\n";
        let app = "func launch() {\n  let store = makeStore()\n}\n";
        let passed = "func launch() {\n  run(makeStore)\n}\n";
        let local = "@Test func loads() {\n  let makeStore = { Store() }\n  _ = makeStore()\n}\n";
        let count = |sources: &[&str]| crate::module::settled(TestsNoRealIo, sources)[0].len();

        assert_eq!(count(&[helper, test]), 1);
        assert_eq!(count(&[helper, test, app]), 0);
        assert_eq!(count(&[helper, test, passed]), 0);
        assert_eq!(count(&[helper]), 0);
        assert_eq!(count(&[helper, local]), 0);
        assert_eq!(count(&[private_helper, test]), 0);
    }

    #[test]
    fn testsNoRealIo_WithAHelperTheFileCallsFromTests_AsksWhetherOtherFilesCallItElsewhere() {
        let helper = "func makeStore() {\n  _ = FileManager.default\n}\n@Test func loads() {\n  makeStore()\n}\n";
        let app = "func launch() {\n  makeStore()\n}\n";

        assert_eq!(crate::module::settled(TestsNoRealIo, &[helper])[0].len(), 1);
        assert_eq!(crate::module::settled(TestsNoRealIo, &[helper, app])[0].len(), 0);
    }
}
