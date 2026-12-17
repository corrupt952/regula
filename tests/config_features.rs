#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }
}

fn long_function(name: &str, lines: usize) -> String {
    format!("func {name}() {{\n{}}}\n", "    let a = 1\n".repeat(lines))
}

#[test]
fn check_WithAnUnknownOption_ExitsTwoAndNamesTheOptions() {
    let project = Project::new("unknown-option");
    project.write("regula.toml", "[norms.no-print]\nbogus_key = 1\n");
    project.write("A.swift", "let a = 1\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("norms.no-print: bogus_key is not an option of no-print; its options are calls"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn check_WithAnOptionTheLuaNormDeclares_AcceptsOnlyThat() {
    let project = Project::new("lua-options");
    project.write(
        "norms/no-word.lua",
        "regula.norm {\n  id = \"no-word\",\n  options = { \"word\" },\n  check = function(file, options) end,\n  examples = { valid = { \"let a = 1\\n\" } },\n}\n",
    );
    project.write("A.swift", "let a = 1\n");
    project.write("regula.toml", "lua = [\"norms/no-word.lua\"]\n[norms.no-word]\nword = \"x\"\n");
    let declared = project.run(&["check"]);
    project.write("regula.toml", "lua = [\"norms/no-word.lua\"]\n[norms.no-word]\nwrod = \"x\"\n");

    let misspelt = project.run(&["check"]);

    assert_eq!(declared.status.code(), Some(0), "{}", stderr(&declared));
    assert_eq!(misspelt.status.code(), Some(2));
    assert!(
        stderr(&misspelt).contains("wrod is not an option of no-word (did you mean \"word\"?); its options are word"),
        "{}",
        stderr(&misspelt)
    );
}

#[test]
fn check_WithSeverityInfo_ReportsButExitsZeroEvenWhenStrict() {
    let project = Project::new("info");
    project.write("regula.toml", "[norms.tests-no-xctest]\nenabled = true\nseverity = \"info\"\n");
    project.write("A.swift", "import XCTest\n");

    let output = project.run(&["check", "--strict"]);
    let github = project.run(&["check", "--format", "github"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("A.swift:1:1: info[tests-no-xctest]"), "{}", stdout(&output));
    assert!(stdout(&github).starts_with("::notice "), "{}", stdout(&github));
}

#[test]
fn fix_WithFixNone_LeavesASafeFixAlone() {
    let project = Project::new("fix-none");
    project.write("regula.toml", "[norms.fileprivate-at-file-scope]\nfix = \"none\"\n");
    project.write("A.swift", "fileprivate let a = 1\n");

    let fix = project.run(&["fix"]);
    let norms = project.run(&["norms", "fileprivate-at-file-scope"]);

    assert_eq!(project.read("A.swift"), "fileprivate let a = 1\n");
    assert!(stdout(&fix).contains("0 changed by 0 fixes"), "{}", stdout(&fix));
    assert!(stdout(&norms).contains("fix = \"none\" # default \"safe\"; from regula.toml"), "{}", stdout(&norms));
}

#[test]
fn check_WithAGeneratedFile_SkipsItOnlyForAConfiguredMarker() {
    let project = Project::new("generated");
    let norm = "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n";
    project.write("Strings.swift", "// swiftlint:disable all\n// Generated using SwiftGen\nimport XCTest\n");

    project.write("regula.toml", &format!("generated = [\"Generated using SwiftGen\"]\n{norm}"));
    let skipped = project.run(&["check"]);
    project.write("regula.toml", norm);
    let checked = project.run(&["check"]);

    assert_eq!(skipped.status.code(), Some(0), "{}", stdout(&skipped));
    assert_eq!(checked.status.code(), Some(1), "{}", stdout(&checked));
}

#[test]
fn todo_WithAMetricsNorm_RaisesTheMaxToTheLargestValue() {
    let project = Project::new("todo-max");
    project.write("regula.toml", "[norms.function-body-length]\nenabled = true\n");
    project.write("A.swift", &long_function("a", 5));
    project.write("B.swift", &long_function("b", 55));
    project.write("C.swift", &long_function("c", 60));

    let raised = project.run(&["todo"]);
    let written = project.read("regula.todo.toml");
    let check = project.run(&["check", "--strict"]);
    project.run(&["todo", "--exclude-only"]);
    let excluded = project.read("regula.todo.toml");

    assert_eq!(raised.status.code(), Some(0), "{}", stderr(&raised));
    assert!(written.contains("[norms.function-body-length]\nmax = 60\n"), "{written}");
    assert!(!written.contains("exclude"), "{written}");
    assert_eq!(check.status.code(), Some(0), "{}", stdout(&check));
    assert!(excluded.contains("exclude = [\n  \"B.swift\",\n  \"C.swift\",\n]"), "{excluded}");
    assert!(!excluded.contains("max ="), "{excluded}");
}

#[test]
fn check_WithReportUnusedTodo_NamesStaleEntriesAndExitsOne() {
    let project = Project::new("unused-todo");
    project.write("regula.toml", "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n");
    project.write("A.swift", "import XCTest\n");
    project.write("B.swift", "import XCTest\n");
    project.run(&["todo"]);
    project.write("B.swift", "import Testing\n");

    let output = project.run(&["check", "--report-unused-todo"]);
    let clean = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("1 unused entry in "), "{}", stderr(&output));
    assert!(stderr(&output).contains("  tests-no-xctest: exclude \"B.swift\""), "{}", stderr(&output));
    assert!(!stderr(&output).contains("A.swift"), "{}", stderr(&output));
    assert_eq!(clean.status.code(), Some(0));
}

#[test]
fn norms_WithASettingFromTheTodo_SaysWhereItComesFrom() {
    let project = Project::new("origin");
    project.write("regula.todo.toml", "[norms.no-print]\nexclude = [\"A.swift\"]\n");
    project.write(
        "regula.toml",
        "inherit = [\"regula.todo.toml\"]\n[norms.no-print]\nseverity = \"info\"\ncalls = [\"dump\"]\n",
    );

    let output = project.run(&["norms", "no-print"]);

    let text = stdout(&output);
    assert!(text.contains("exclude = [\"A.swift\"] # from regula.todo.toml"), "{text}");
    let severity = text.lines().find(|line| line.starts_with("severity = \"info\" # default ")).unwrap_or_default();
    assert!(severity.ends_with("; from regula.toml"), "{text}");
    let calls = text.lines().find(|line| line.starts_with("calls = [\"dump\"]")).unwrap_or_default();
    assert!(calls.ends_with("; from regula.toml"), "{text}");
    assert!(text.contains("enabled = true\n"), "{text}");
}

#[test]
fn check_WithSuppressionReasonOn_FlagsBareAndBlanketComments() {
    let project = Project::new("reason");
    project.write("regula.toml", "[norms.suppression-reason]\nenabled = true\nallow_no_reason = [\"final-class\"]\n");
    project.write(
        "A.swift",
        "print(a) // regula:disable-line no-print\nprint(b) // regula:disable-line no-print -- the CLI prints\n// regula:disable-next-line final-class\nclass C {}\n// regula:disable-file all -- generated\n",
    );

    let output = project.run(&["check"]);

    let text = stdout(&output);
    assert!(text.contains("A.swift:1:10: warning[suppression-reason] Add a reason after ` -- `"), "{text}");
    assert!(!text.contains("A.swift:2:"), "{text}");
    assert!(!text.contains("A.swift:3:"), "{text}");
    assert!(text.contains("A.swift:5:1: warning[suppression-reason] Name the norms"), "{text}");
}

#[test]
fn todo_WithTooManyParametersAndDefaults_RaisesBothLimitsToTheirLargestValues() {
    let project = Project::new("todo-parameters");
    project.write(
        "regula.toml",
        "[norms.parameter-count]\nenabled = true\nenforced_style_for_default_parameters = \"counted_and_limited\"\n",
    );
    project.write(
        "A.swift",
        "func f(a: Int = 1, b: Int = 2, c: Int = 3, d: Int = 4, e: Int = 5, g: Int, i: Int) {}\nfunc h(a: Int = 1, b: Int = 2, c: Int = 3, d: Int = 4) {}\n",
    );

    let todo = project.run(&["todo"]);
    let written = project.read("regula.todo.toml");
    let check = project.run(&["check", "--strict"]);

    assert_eq!(todo.status.code(), Some(0), "{}", stderr(&todo));
    assert!(written.contains("[norms.parameter-count]\nmax = 7\nmax_default_parameters = 5\n"), "{written}");
    assert!(!written.contains("exclude"), "{written}");
    assert_eq!(check.status.code(), Some(0), "{}", stdout(&check));
}

const BARE_REGEX: &str = "let r = /^]: (\\d+)$/\n";

fn reads_with_errors(project: &Project) -> bool {
    stderr(&project.run(&["check"])).contains("read with errors")
}

#[test]
fn check_WithASwiftVersion_ReadsInThatLanguageMode() {
    let swift5 = Project::new("swift-version-5");
    swift5.write("regula.toml", "builtins = false\nswift_version = 5\n");
    swift5.write("A.swift", BARE_REGEX);
    let swift6 = Project::new("swift-version-6");
    swift6.write("regula.toml", "builtins = false\nswift_version = \"6.0\"\n");
    swift6.write("A.swift", BARE_REGEX);

    assert!(reads_with_errors(&swift5));
    assert!(!reads_with_errors(&swift6));
}

#[test]
fn check_WithoutASwiftVersion_TakesTheModeFromThePackage() {
    let tools6 = Project::new("package-tools-6");
    tools6.write("regula.toml", "builtins = false\n");
    tools6.write("Package.swift", "// swift-tools-version:6.0\nimport PackageDescription\n");
    tools6.write("A.swift", BARE_REGEX);
    let modes5 = Project::new("package-modes-5");
    modes5.write("regula.toml", "builtins = false\n");
    modes5.write(
        "Package.swift",
        "// swift-tools-version:6.0\nlet p = Package(name: \"a\", swiftLanguageModes: [.v5])\n",
    );
    modes5.write("A.swift", BARE_REGEX);
    let xcode5 = |name: &str, settings: &str| {
        let project = Project::new(name);
        project.write("regula.toml", "builtins = false\n");
        project.write(
            "App.xcodeproj/project.pbxproj",
            &format!("{{\n\tobjects = {{\n\t\tC1 = {{isa = XCBuildConfiguration; buildSettings = {{{settings}}}; name = Debug; }};\n\t\tC2 = {{isa = XCBuildConfiguration; buildSettings = {{{settings}}}; name = Release; }};\n\t\tL1 = {{isa = XCConfigurationList; buildConfigurations = (C1, C2, ); defaultConfigurationName = Release; }};\n\t\tT1 = {{isa = PBXNativeTarget; buildConfigurationList = L1; name = App; }};\n\t\tP0 = {{isa = PBXProject; targets = (T1, ); }};\n\t}};\n\trootObject = P0;\n}}\n"),
        );
        project.write("A.swift", BARE_REGEX);
        project
    };
    let xcode_default = xcode5("xcode-5", "SWIFT_VERSION = 5.0; ");
    let xcode_off = xcode5("xcode-5-off", "SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO; ");

    assert!(!reads_with_errors(&tools6));
    assert!(reads_with_errors(&modes5));
    assert!(!reads_with_errors(&xcode_default));
    assert!(reads_with_errors(&xcode_off));
}

#[test]
fn check_WithAnUnreadableSwiftVersion_ExitsTwo() {
    let project = Project::new("swift-version-bad");
    project.write("regula.toml", "swift_version = \"latest\"\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("swift_version takes a Swift language mode"), "{}", stderr(&output));
}

#[test]
fn check_WithAnUnknownNormOrOptionInAnInheritedFile_NamesThatFile() {
    let option = Project::new("inherited-option");
    option.write("base.toml", "[norms.no-print]\nmax = 5\n");
    option.write("regula.toml", "inherit = [\"base.toml\"]\n");
    let norm = Project::new("inherited-norm");
    norm.write("base.toml", "[norms.nope]\nenabled = true\n");
    norm.write("regula.toml", "inherit = [\"base.toml\"]\n");

    let unknown_option = option.run(&["check"]);
    let unknown_norm = norm.run(&["check"]);

    assert_eq!(unknown_option.status.code(), Some(2));
    assert!(
        stderr(&unknown_option).starts_with("regula: base.toml: norms.no-print: max is not an option of no-print"),
        "{}",
        stderr(&unknown_option)
    );
    assert_eq!(unknown_norm.status.code(), Some(2));
    assert!(
        stderr(&unknown_norm)
            .starts_with("regula: base.toml configures \"nope\", which no built-in or Lua norm declares"),
        "{}",
        stderr(&unknown_norm)
    );
}
