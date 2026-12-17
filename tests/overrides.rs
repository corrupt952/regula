#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::process::Output;
use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }

    fn with_long_functions(name: &str, config: &str) -> Self {
        let project = Self::new(name);
        project.write("regula.toml", config);
        project.write("Sources/A.swift", &long_function("a", 4));
        project.write("Tests/ATests.swift", &long_function("b", 4));
        project
    }
}

fn long_function(name: &str, lines: usize) -> String {
    format!("func {name}() {{\n{}}}\n", "    let a = 1\n".repeat(lines))
}

fn finding_lines(output: &Output) -> Vec<String> {
    stdout(output).lines().filter(|line| line.contains('[')).map(str::to_string).collect()
}

const BASE: &str = "[norms.function-body-length]\nmax = 2\n";

#[test]
fn check_WithAnOverrideForTests_RaisesTheMaxOnlyThere() {
    let project = Project::with_long_functions(
        "max",
        &format!("{BASE}[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nmax = 10\n"),
    );

    let output = project.run(&["check", "--only", "function-body-length"]);
    let piped =
        project.run(&["check", "--only", "function-body-length", "--stdin", "Tests/BTests.swift", "--jobs", "1"]);

    assert_eq!(
        finding_lines(&output),
        vec!["Sources/A.swift:1:6: warning[function-body-length] `a` has too many lines. [4/2]"]
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    assert_eq!(finding_lines(&piped), Vec::<String>::new());
}

#[test]
fn check_WithAnOverrideThatSetsOnlyTheSeverity_KeepsTheOptionsOfTheNormTable() {
    let project = Project::with_long_functions(
        "severity-only",
        &format!(
            "{BASE}severity = \"warning\"\n[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nseverity = \"error\"\n"
        ),
    );

    let output = project.run(&["check", "--only", "function-body-length"]);

    assert_eq!(
        finding_lines(&output),
        vec![
            "Sources/A.swift:1:6: warning[function-body-length] `a` has too many lines. [4/2]",
            "Tests/ATests.swift:1:6: error[function-body-length] `b` has too many lines. [4/2]",
        ]
    );
    assert_eq!(output.status.code(), Some(1));
}

fn two_overrides(first: &str, second: &str) -> String {
    format!(
        "{BASE}[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nseverity = \"{first}\"\n\
         [[overrides]]\nfiles = [\"**/*Tests.swift\"]\n[overrides.norms.function-body-length]\nseverity = \"{second}\"\n"
    )
}

#[test]
fn check_WithTwoOverridesThatMatch_LetsTheLaterOneWin() {
    let later_error = Project::with_long_functions("later-error", &two_overrides("info", "error"));
    let later_info = Project::with_long_functions("later-info", &two_overrides("error", "info"));

    let error = later_error.run(&["check", "--only", "function-body-length"]);
    let info = later_info.run(&["check", "--only", "function-body-length"]);

    assert!(stdout(&error).contains("Tests/ATests.swift:1:6: error[function-body-length]"), "{}", stdout(&error));
    assert!(stdout(&info).contains("Tests/ATests.swift:1:6: info[function-body-length]"), "{}", stdout(&info));
}

#[test]
fn check_WithAnInheritedOverride_AppliesItBeforeTheFilesOwn() {
    let project = Project::with_long_functions(
        "inherited",
        &format!(
            "inherit = [\"base.toml\"]\n{BASE}[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nseverity = \"error\"\n"
        ),
    );
    project.write(
        "base.toml",
        "[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nseverity = \"info\"\nmax = 3\n",
    );

    let output = project.run(&["check", "--only", "function-body-length"]);

    assert!(
        stdout(&output).contains("Tests/ATests.swift:1:6: error[function-body-length] `b` has too many lines. [4/3]"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn check_WithAnOverrideThatTurnsANormOn_LeavesTheFilesItsExcludeLeavesOut() {
    let project = Project::with_long_functions(
        "exclude",
        &format!(
            "{BASE}enabled = false\nexclude = [\"Tests/ATests.swift\"]\n[[overrides]]\nfiles = [\"Tests/**\", \"Sources/**\"]\n[overrides.norms.function-body-length]\nenabled = true\n"
        ),
    );

    let output = project.run(&["check"]);

    let lines: Vec<String> =
        finding_lines(&output).into_iter().filter(|line| line.contains("function-body-length")).collect();
    assert_eq!(lines, vec!["Sources/A.swift:1:6: warning[function-body-length] `a` has too many lines. [4/2]"]);
}

#[test]
fn check_WithAnOverrideThatTurnsANormOff_KeepsItOffUnderOnlyAndExceptStillWins() {
    let config = format!(
        "{BASE}[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nenabled = false\n[overrides.norms.no-print]\nenabled = true\n"
    );
    let project = Project::with_long_functions("only", &config);
    project.write("Tests/PrintTests.swift", "print(1)\n");

    let only = project.run(&["check", "--only", "function-body-length"]);
    let except = project.run(&["check", "--only", "function-body-length,no-print", "--except", "no-print"]);

    let lines = finding_lines(&only);
    assert_eq!(lines.len(), 1, "{}", stdout(&only));
    assert!(lines[0].starts_with("Sources/"), "{}", stdout(&only));
    assert!(!stdout(&except).contains("no-print"), "{}", stdout(&except));
}

#[test]
fn check_WithSarifAndANormOnlyAnOverrideTurnsOn_ListsItsRuleAndIndexesIt() {
    let project = Project::new("sarif");
    project.write(
        "regula.toml",
        "builtins = false\n[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.no-print]\nenabled = true\n",
    );
    project.write("Tests/ATests.swift", "print(1)\n");
    project.write("Sources/A.swift", "print(1)\n");

    let output = project.run(&["check", "--format", "sarif"]);

    let text = stdout(&output);
    assert!(text.contains("\"rules\":[{\"id\":\"no-print\""), "{text}");
    assert!(text.contains("\"ruleId\":\"no-print\",\"ruleIndex\":0"), "{text}");
    assert_eq!(text.matches("\"ruleId\"").count(), 1, "{text}");
}

#[test]
fn check_WithTimingsAndAnOverride_CountsTheFindingsOfEveryFile() {
    let project = Project::with_long_functions(
        "timings",
        &format!(
            "{BASE}[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nseverity = \"error\"\n"
        ),
    );

    let output = project.run(&["check", "--only", "function-body-length", "--timings", "--jobs", "1"]);

    let row = stderr(&output).lines().find(|line| line.starts_with("function-body-length ")).map(str::to_string);
    assert!(row.as_deref().is_some_and(|row| row.ends_with(" 2")), "{}", stderr(&output));
}

#[test]
fn norms_WithAnOverride_ShowsWhatItChangesAndWhere() {
    let project = Project::with_long_functions(
        "show",
        &format!(
            "{BASE}[[overrides]]\nfiles = [\"Tests/**\"]\n[overrides.norms.function-body-length]\nmax = 10\nseverity = \"error\"\n"
        ),
    );

    let output = project.run(&["norms", "function-body-length"]);

    assert!(
        stdout(&output).contains("# overrides[0] for [\"Tests/**\"]: severity = \"error\", max = 10\n"),
        "{}",
        stdout(&output)
    );
}

macro_rules! refused_overrides {
    ($($test:ident: $config:expr => $expected:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let project = Project::new(stringify!($test));
                project.write("regula.toml", $config);
                project.write("A.swift", "let a = 1\n");

                let output = project.run(&["check"]);

                assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
                assert!(stderr(&output).contains($expected), "{}", stderr(&output));
            }
        )*
    };
}

refused_overrides! {
    check_WithAnOverrideOfAnUnknownNorm_ExitsTwoAndNamesIt: "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.nope]\nenabled = true\n" => "overrides[0] configures \"nope\"",
    check_WithAnOverrideGlobThatDoesNotCompile_ExitsTwoAndNamesIt: "[[overrides]]\nfiles = [\"{A\"]\n" => "overrides[0].files: unclosed `{`",
    check_WithAnOverrideWithoutFiles_ExitsTwo: "[[overrides]]\n[overrides.norms.no-print]\nenabled = true\n" => "overrides[0] takes files",
    check_WithOverrideFilesThatAreAString_ExitsTwo: "[[overrides]]\nfiles = \"A.swift\"\n" => "overrides[0].files takes a list of patterns",
    check_WithAnIncludeInAnOverride_ExitsTwo: "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.no-print]\ninclude = [\"B.swift\"]\n" => "overrides[0].norms.no-print.include is not taken in an override",
    check_WithAnUnknownKeyInAnOverride_ExitsTwo: "[[overrides]]\nfiles = [\"A.swift\"]\nnorm = 1\n" => "overrides[0].norm is not a setting of an override",
    check_WithAnUnknownOptionInAnOverride_ExitsTwo: "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.no-print]\nbogus = 1\n" => "overrides[0].norms.no-print: bogus is not an option of no-print",
    check_WithAnUnsupportedStyleInAnOverride_ExitsTwo: "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.member-order]\nenforced_style = \"alphabet\"\n" => "overrides[0].norms.member-order: enforced_style = \"alphabet\" is not supported",
    check_WithAWrongSeverityInAnOverride_ExitsTwo: "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.no-print]\nseverity = \"fatal\"\n" => "overrides[0].norms.no-print.severity takes",
}
