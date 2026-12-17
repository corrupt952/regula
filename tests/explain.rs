#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str, config: &str) -> Self {
        let project = Self::temporary(name);
        project.write("A.swift", "let a = 1\n");
        if !config.is_empty() {
            project.write("regula.toml", config);
        }
        project
    }
}

macro_rules! refused_names {
    ($($test:ident: $config:expr, $arguments:expr => $expected:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let project = Project::new(stringify!($test), $config);

                let output = project.run($arguments);

                assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
                assert!(stderr(&output).contains($expected), "{}", stderr(&output));
            }
        )*
    };
}

refused_names! {
    check_WithAMisspeltNormTable_SuggestsTheNorm: "[norms.function-body-lenght]\nmax = 1\n", &["check"] => "configures \"function-body-lenght\", which no built-in or Lua norm declares; did you mean \"function-body-length\"?",
    check_WithAMisspeltNormInAnOverride_SuggestsTheNorm: "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.no-prnt]\nenabled = true\n", &["check"] => "overrides[0] configures \"no-prnt\", which no built-in or Lua norm declares; did you mean \"no-print\"?",
    check_WithAMisspeltNormInOnly_SuggestsTheNorm: "", &["check", "--only", "no-prnt"] => "no norm named no-prnt; did you mean \"no-print\"?",
    check_WithAMisspeltNormInExcept_SuggestsTheNorm: "", &["check", "--except", "file-lenth"] => "no norm named file-lenth; did you mean \"file-length\"?",
    explain_WithAMisspeltNorm_SuggestsTheNorm: "", &["explain", "no-prnt"] => "no norm named no-prnt; did you mean \"no-print\"?",
    norms_WithAMisspeltNorm_SuggestsTheNorm: "", &["norms", "no_print"] => "no norm named no_print; did you mean \"no-print\"?",
    explain_WithoutANorm_AsksForOne: "", &["explain"] => "explain takes the NORM to explain",
    check_WithANormTableFarFromEveryName_SaysNoMore: "[norms.zzz-qqq]\nenabled = true\n", &["check"] => "configures \"zzz-qqq\", which no built-in or Lua norm declares\n",
}

#[test]
fn explain_WithTwoNorms_PrintsWhatNormsPrintsForThem() {
    let project = Project::new("same-as-norms", "[norms.no-print]\ncalls = [\"dump\"]\n");

    let explained = project.run(&["explain", "no-print", "file-length"]);
    let shown = project.run(&["norms", "no-print", "file-length"]);

    assert_eq!(explained.status.code(), Some(0), "{}", stderr(&explained));
    assert_eq!(stdout(&explained), stdout(&shown));
    assert!(stdout(&explained).contains("calls = [\"dump\"] # default [\"print\""), "{}", stdout(&explained));
}

#[test]
fn explain_WithALuaNorm_ExplainsIt() {
    let project = Project::new("lua", "lua = [\"no-word.lua\"]\n");
    std::fs::write(
        project.root.join("no-word.lua"),
        "regula.norm {\n  id = \"no-word\",\n  description = \"Avoid the word\",\n  check = function(file) end,\n  examples = { valid = { \"let a = 1\\n\" } },\n}\n",
    )
    .unwrap();

    let output = project.run(&["explain", "no-word"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).starts_with("# Avoid the word\n# Written: lua."), "{}", stdout(&output));
}

#[test]
fn explain_WithKnownProblems_ListsEachUnderTheHeader() {
    let project = Project::new("known", "lua = [\"no-word.lua\"]\n");
    std::fs::write(
        project.root.join("no-word.lua"),
        "regula.norm {\n  id = \"no-word\",\n  description = \"Avoid the word\",\n  known_problems = { \"Misses the word in a comment.\" },\n  check = function(file) end,\n  examples = { valid = { \"let a = 1\\n\" } },\n}\n",
    )
    .unwrap();

    let lua = project.run(&["explain", "no-word"]);
    let built_in = project.run(&["explain", "unused-private-member"]);
    let none = project.run(&["explain", "file-length"]);

    assert!(
        stdout(&lua).starts_with(
            "# Avoid the word\n# Written: lua. Group: none. Fix: none.\n# Known problem: Misses the word in a comment.\n"
        ),
        "{}",
        stdout(&lua)
    );
    assert!(
        stdout(&built_in).contains("\n# Known problem: A name used anywhere in the file keeps every private member"),
        "{}",
        stdout(&built_in)
    );
    assert!(!stdout(&none).contains("Known problem"), "{}", stdout(&none));
}

const REFERENCED_NORM: &str = "regula.norm {\n  id = \"no-word\",\n  description = \"Avoid the word\",\n  url = \"https://example.invalid/no-word\",\n  references = { \"https://example.invalid/guide\", \"https://example.invalid/rule\" },\n  check = function(file) end,\n  examples = { valid = { \"let a = 1\\n\" } },\n}\n";

fn referenced_project(name: &str) -> Project {
    let project = Project::new(name, "lua = [\"no-word.lua\"]\n");
    std::fs::write(project.root.join("no-word.lua"), REFERENCED_NORM).unwrap();
    project
}

#[test]
fn explain_WithReferences_ListsEachUnderTheHeader() {
    let project = referenced_project("references");

    let lua = project.run(&["explain", "no-word"]);
    let built_in = project.run(&["norms", "redundant-suite"]);
    let none = project.run(&["explain", "file-length"]);

    assert!(
        stdout(&lua).starts_with(
            "# Avoid the word\n# Written: lua. Group: none. Fix: none.\n# Reference: https://example.invalid/guide\n# Reference: https://example.invalid/rule\n"
        ),
        "{}",
        stdout(&lua)
    );
    assert!(
        stdout(&built_in).contains(
            "\n# Reference: https://github.com/swiftlang/swift-testing/blob/main/Sources/Testing/Testing.docc/OrganizingTests.md\n# Reference: https://github.com/nicklockwood/SwiftFormat/blob/main/Rules.md#redundantSwiftTestingSuite\n"
        ),
        "{}",
        stdout(&built_in)
    );
    assert!(!stdout(&none).contains("Reference"), "{}", stdout(&none));
}

#[test]
fn explain_WithFormatJsonAndReferences_ListsThemApartFromTheDocsLink() {
    let project = referenced_project("references-json");

    let lua = stdout(&project.run(&["explain", "no-word", "--format", "json"]));
    let none = stdout(&project.run(&["explain", "file-length", "--format", "json"]));

    assert!(
        lua.contains("\"references\":[\"https://example.invalid/guide\",\"https://example.invalid/rule\"]"),
        "{lua}"
    );
    assert!(lua.contains("\"docs\":\"https://example.invalid/no-word\""), "{lua}");
    assert!(none.contains("\"references\":[]"), "{none}");
}

#[test]
fn docs_WithReferences_LinksEachInTheNormSection() {
    let project = referenced_project("references-docs");

    let output = project.run(&["docs", "--out", "site"]);
    let page = std::fs::read_to_string(project.root.join("site/index.html")).unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        page.contains(
            "<li>Reference: <a href=\"https://example.invalid/guide\">https://example.invalid/guide</a></li>"
        ),
        "{page}"
    );
    assert!(
        page.contains("<li>Reference: <a href=\"https://github.com/swiftlang/swift-testing/blob/main/Sources/Testing/Testing.docc/MigratingFromXCTest.md\">"),
        "{page}"
    );
}

#[test]
fn agents_WithoutAConfiguration_PrintsTheLintingSection() {
    let project = Project::new("agents", "");

    let output = project.run(&["agents"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), include_str!("../src/agents.md"));
    assert_eq!(stderr(&output), "");
}

#[test]
fn agents_WithABrokenConfiguration_StillPrints() {
    let project = Project::new("agents-broken", "[norms.nope]\n");

    let output = project.run(&["agents"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).starts_with("## Linting\n"));
}

#[test]
fn explain_WithFormatJson_PrintsOneArrayWithTheNormsContent() {
    let project = Project::new("json", "");

    let output = project.run(&["explain", "no-print", "--format", "json"]);
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(text.starts_with("[{\"id\":\"no-print\",\"description\":\""), "{text}");
    assert!(text.ends_with("}]\n"), "{text}");
    for key in [
        "\"group\":",
        "\"source\":\"built-in/",
        "\"default\":{\"enabled\":",
        "\"pending\":",
        "\"severity\":",
        "\"fix\":\"",
        "\"options\":[{\"key\":\"calls\",\"type\":\"strings\",\"default\":[",
        "\"known_problems\":[",
        "\"examples\":{\"good\":[",
        "\"bad\":[",
        "\"fixed\":[",
        "\"docs\":\"https://corrupt952.github.io/regula/#norm-no-print\"",
    ] {
        assert!(text.contains(key), "{key} in {text}");
    }
    assert_eq!(text.matches('{').count(), text.matches('}').count(), "{text}");
}

#[test]
fn explain_WithFormatJsonAndSeveralNorms_PrintsOneArrayInTheOrderTheNormsAreListed() {
    let project = Project::new("json-several", "");

    let output = project.run(&["explain", "--format", "json", "no-print", "file-length"]);
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(text.matches("\"id\":").count(), 2, "{text}");
    assert_eq!(text.lines().count(), 1, "{text}");
}

#[test]
fn explain_WithFormatJson_EscapesQuotesAndNewlinesInExamples() {
    let project = Project::new("json-escape", "");
    std::fs::write(
        project.root.join("no-word.lua"),
        "regula.norm {\n  id = \"no-word\",\n  description = \"Say \\\"no\\\"\",\n  check = function(file) end,\n  examples = { valid = { \"let a = \\\"x\\\"\\n\" } },\n}\n",
    )
    .unwrap();
    std::fs::write(project.root.join("regula.toml"), "lua = [\"no-word.lua\"]\n").unwrap();

    let output = project.run(&["explain", "no-word", "--format", "json"]);
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(text.contains("\"description\":\"Say \\\"no\\\"\""), "{text}");
    assert!(text.contains("\"good\":[\"let a = \\\"x\\\"\\n\"]"), "{text}");
    assert!(text.contains("\"source\":\"lua\""), "{text}");
    assert!(text.contains("\"docs\":null"), "{text}");
}

#[test]
fn explain_WithFormatJsonAndAnUnknownNorm_ExitsTwoAndPrintsNothing() {
    let project = Project::new("json-unknown", "");

    let output = project.run(&["explain", "no-prnt", "--format", "json"]);

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("no norm named no-prnt; did you mean \"no-print\"?"), "{}", stderr(&output));
}

#[test]
fn explain_WithAFormatThatIsNotTextOrJson_ExitsTwo() {
    let project = Project::new("json-sarif", "");

    let output = project.run(&["explain", "no-print", "--format", "sarif"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("explain prints text or json"), "{}", stderr(&output));
}

const TYPED_NORM: &str = "regula.norm {\n  id = \"typed\",\n  options = { word = \"string\", max = \"integer\", flags = \"strings\", strict = \"boolean\" },\n  check = function(file, options) end,\n  examples = { valid = { \"let a = 1\\n\" } },\n}\n";

fn typed_project(name: &str, settings: &str) -> Project {
    let project = Project::new(name, &format!("lua = [\"typed.lua\"]\n[norms.typed]\n{settings}"));
    std::fs::write(project.root.join("typed.lua"), TYPED_NORM).unwrap();
    project
}

fn lua_project(name: &str, config: &str, options: &str) -> Project {
    let project = Project::new(name, config);
    let norm = format!(
        "regula.norm {{\n  id = \"typed\",\n  options = {options},\n  check = function(file, options) end,\n  examples = {{ valid = {{ \"let a = 1\\n\" }} }},\n}}\n"
    );
    std::fs::write(project.root.join("typed.lua"), norm).unwrap();
    project
}

#[test]
fn check_WithValuesOfTheDeclaredTypes_ExitsZero() {
    let project = typed_project("typed-ok", "word = \"x\"\nmax = 3\nflags = [\"a\", \"b\"]\nstrict = true\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn check_WithAValueOfTheWrongType_ExitsTwoWithTheBuiltInRefusal() {
    let cases = [
        ("word = 1\n", "word = 1 is not supported; word takes a string"),
        ("max = \"3\"\n", "max = \"3\" is not supported; max takes a whole number, 0 or more"),
        ("max = -1\n", "max = -1 is not supported; max takes a whole number, 0 or more"),
        ("flags = \"a\"\n", "flags = \"a\" is not supported; flags takes a list of strings"),
        ("flags = [1]\n", "flags = [1] is not supported; flags takes a list of strings"),
        ("strict = \"yes\"\n", "strict = \"yes\" is not supported; strict takes true or false"),
    ];
    for (index, (settings, expected)) in cases.iter().enumerate() {
        let project = typed_project(&format!("typed-bad-{index}"), settings);

        let output = project.run(&["check"]);

        assert_eq!(output.status.code(), Some(2), "{settings}: {}", stderr(&output));
        assert!(stderr(&output).contains(expected), "{settings}: {}", stderr(&output));
    }
}

#[test]
fn check_WithSeveralValuesOfTheWrongType_NamesEachOfThem() {
    let project = typed_project("typed-several", "word = 1\nstrict = 2\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("word takes a string"), "{}", stderr(&output));
    assert!(stderr(&output).contains("strict takes true or false"), "{}", stderr(&output));
}

#[test]
fn check_WithAnUndeclaredKeyOnATypedNorm_StillSuggestsTheNearestOption() {
    let project = typed_project("typed-unknown", "wrod = \"x\"\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains(
            "wrod is not an option of typed (did you mean \"word\"?); its options are flags, max, strict, word"
        ),
        "{}",
        stderr(&output)
    );
}

#[test]
fn check_WithAWrongTypeInAnOverride_ExitsTwo() {
    let project = typed_project("typed-override", "");
    std::fs::write(
        project.root.join("regula.toml"),
        "lua = [\"typed.lua\"]\n[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.typed]\nmax = \"many\"\n",
    )
    .unwrap();

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("max takes a whole number, 0 or more"), "{}", stderr(&output));
}

#[test]
fn check_WithAnUnknownOptionType_FailsNamingTheTypes() {
    let project = lua_project("typed-unknown-type", "lua = [\"typed.lua\"]\n", "{ max = \"number\" }");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output)
            .contains("option max takes the type \"integer\", \"boolean\", \"string\" or \"strings\", not \"number\""),
        "{}",
        stderr(&output)
    );
}

#[test]
fn check_WithAnOptionsTableOfAnotherShape_Fails() {
    let project = lua_project("typed-shape", "lua = [\"typed.lua\"]\n", "{ max = 3 }");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("options takes names"), "{}", stderr(&output));
}

#[test]
fn check_WithTheListFormAndAnyValueType_StaysUntyped() {
    let project = lua_project(
        "typed-list",
        "lua = [\"typed.lua\"]\n[norms.typed]\nword = 7\nother = [1]\n",
        "{ \"word\", \"other\" }",
    );

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn explain_WithATypedLuaNorm_ShowsEachOptionWithItsType() {
    let project = typed_project("typed-explain", "max = 4\n");

    let output = project.run(&["explain", "typed"]);
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(text.contains("\nmax = 4 # integer; from regula.toml\n"), "{text}");
    assert!(text.contains("# word = ... # string, no default\n"), "{text}");
    assert!(text.contains("# flags = ... # strings, no default\n"), "{text}");
    assert!(text.contains("# strict = ... # boolean, no default\n"), "{text}");
}

#[test]
fn norms_WithAnUntypedLuaOption_ShowsItAsAny() {
    let project = lua_project("typed-any", "lua = [\"typed.lua\"]\n", "{ \"word\" }");

    let output = project.run(&["norms", "typed"]);

    assert!(stdout(&output).contains("# word = ... # any, no default\n"), "{}", stdout(&output));
}

#[test]
fn explain_WithFormatJsonAndATypedLuaNorm_ListsTheOptionTypesWithoutDefaults() {
    let project = typed_project("typed-json", "");

    let output = project.run(&["explain", "typed", "--format", "json"]);
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        text.contains(
            "\"options\":[{\"key\":\"flags\",\"type\":\"strings\",\"default\":null},{\"key\":\"max\",\"type\":\"integer\",\"default\":null},{\"key\":\"strict\",\"type\":\"boolean\",\"default\":null},{\"key\":\"word\",\"type\":\"string\",\"default\":null}]"
        ),
        "{text}"
    );
}

#[test]
fn docs_WithATypedLuaNorm_ListsTheOptionTypes() {
    let project = typed_project("typed-docs", "");

    let output = project.run(&["docs", "--out", "site"]);
    let page = std::fs::read_to_string(project.root.join("site/index.html")).unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(page.contains("<code>max: integer</code>"), "{page}");
    assert!(page.contains("<code>flags: strings</code>"), "{page}");
}

#[test]
fn explain_WithFormatText_StaysTheDefaultText() {
    let project = Project::new("json-text", "");

    let plain = project.run(&["explain", "no-print"]);
    let text = project.run(&["explain", "no-print", "--format", "text"]);

    assert_eq!(stdout(&plain), stdout(&text));
    assert!(stdout(&plain).starts_with("# "), "{}", stdout(&plain));
}
