#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::process::Output;
use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n");
        project
    }

    fn hook(&self, options: &[&str]) -> Output {
        self.run(&[&["hook", "git", "pre-commit"], options].concat())
    }
}

const WITH_REASON: &str = "// regula:disable-next-line tests-no-xctest -- legacy\nimport XCTest\n";
const NO_REASON: &str = "// regula:disable-next-line tests-no-xctest\nimport XCTest\n";
const LEGACY_LINE: &str =
    "A.swift:2:1: error[tests-no-xctest] Import `Testing` instead of `XCTest`. [suppressed: legacy]";

#[test]
fn fix_WithShowSuppressed_ListsASuppressedFindingMarkedAndDoesNotCountIt() {
    let project = Project::new("fix");
    project.write("A.swift", WITH_REASON);

    let shown = project.run(&["fix", "--show-suppressed"]);
    let hidden = project.run(&["fix"]);

    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    assert_eq!(stdout(&shown), format!("{LEGACY_LINE}\n1 files, 0 changed by 0 fixes; 0 errors, 0 warnings left\n"));
    assert_eq!(stdout(&hidden), "1 files, 0 changed by 0 fixes; 0 errors, 0 warnings left\n");
    assert_eq!(project.read("A.swift"), WITH_REASON);
}

#[test]
fn fix_WithShowSuppressedAndNoReason_MarksItWithoutOne() {
    let project = Project::new("fix-no-reason");
    project.write("A.swift", NO_REASON);

    let output = project.run(&["fix", "--show-suppressed"]);

    assert!(stdout(&output).contains("Import `Testing` instead of `XCTest`. [suppressed]\n"), "{}", stdout(&output));
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn fix_WithShowSuppressedAndAFileLevelSuppression_ListsEveryCoveredFinding() {
    let project = Project::new("fix-file");
    project.write(
        "A.swift",
        "// regula:disable-file tests-no-xctest -- kept by hand\nimport XCTest\nfileprivate let a = 1\n",
    );

    let output = project.run(&["fix", "--show-suppressed"]);

    assert_eq!(stdout(&output).matches("[suppressed: kept by hand]").count(), 1, "{}", stdout(&output));
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn fix_WithShowSuppressedAndAFixableFindingSuppressed_DoesNotApplyItAndListsIt() {
    let project = Project::new("fix-fixable");
    let source =
        "// regula:disable-next-line fileprivate-at-file-scope -- kept\nfileprivate let a = 1\nfileprivate let b = 2\n";
    project.write("A.swift", source);

    let output = project.run(&["fix", "--show-suppressed"]);

    assert_eq!(
        project.read("A.swift"),
        "// regula:disable-next-line fileprivate-at-file-scope -- kept\nfileprivate let a = 1\nprivate let b = 2\n"
    );
    assert!(stdout(&output).contains("[suppressed: kept]"), "{}", stdout(&output));
    assert!(stdout(&output).contains("1 changed by 1 fixes; 0 errors, 0 warnings left"), "{}", stdout(&output));
}

#[test]
fn fix_WithShowSuppressedAndARealFindingLeft_CountsOnlyTheRealOne() {
    let project = Project::new("fix-real");
    project.write("regula.toml", "[norms.no-force-try]\nseverity = \"error\"\n");
    project.write("A.swift", &format!("{WITH_REASON}let a = try! f()\n"));

    let output = project.run(&["fix", "--show-suppressed"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].ends_with("[suppressed: legacy]"), "{lines:?}");
    assert!(lines[1].starts_with("A.swift:3:9: error[no-force-try]"), "{lines:?}");
    assert!(!lines[1].contains("suppressed"), "{lines:?}");
    assert!(lines[2].contains("1 errors, 0 warnings left"), "{lines:?}");
}

#[test]
fn fix_WithShowSuppressedAndMaxPerNorm_DoesNotSpendTheLimitOnSuppressedFindings() {
    let project = Project::new("fix-max");
    project.write("A.swift", &format!("{WITH_REASON}let a = try! f()\nlet b = try! g()\n"));

    let output = project.run(&["fix", "--show-suppressed", "--max-per-norm", "1"]);

    assert_eq!(stdout(&output).matches("[suppressed: legacy]").count(), 1, "{}", stdout(&output));
    assert_eq!(stdout(&output).matches("[no-force-try]").count(), 1, "{}", stdout(&output));
    assert!(stderr(&output).contains("no-force-try 1"), "{}", stderr(&output));
}

#[test]
fn fix_WithShowSuppressedAndDiff_PrintsOnlyTheDiff() {
    let project = Project::new("fix-diff");
    project.write("A.swift", &format!("{WITH_REASON}fileprivate let a = 1\n"));

    let output = project.run(&["fix", "--show-suppressed", "--diff"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).starts_with("--- a/A.swift"), "{}", stdout(&output));
    assert!(!stdout(&output).contains("suppressed"), "{}", stdout(&output));
}

#[test]
fn fix_WithShowSuppressedOnSeveralFiles_ListsThemInPathOrder() {
    let project = Project::new("fix-order");
    project.write("B.swift", WITH_REASON);
    project.write("A.swift", WITH_REASON);

    let output = project.run(&["fix", "--show-suppressed", "--jobs", "4"]);

    let lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    assert!(lines[0].starts_with("A.swift:2:1"), "{lines:?}");
    assert!(lines[1].starts_with("B.swift:2:1"), "{lines:?}");
}

#[test]
fn fix_WithShowSuppressedOnAFileThatDoesNotParse_ListsNothingExtra() {
    let project = Project::new("fix-unreadable");
    project.write("A.swift", "let a = = 2\n");

    let output = project.run(&["fix", "--show-suppressed"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("not fixed, the file does not read cleanly"), "{}", stderr(&output));
    assert!(!stdout(&output).contains("suppressed"), "{}", stdout(&output));
}

#[test]
fn fix_WithShowSuppressedAndStdin_ListsTheSuppressedFindingOnStandardError() {
    let project = Project::new("fix-stdin");

    let shown = project.run_with_input(&["fix", "--stdin", "A.swift", "--show-suppressed"], WITH_REASON);
    let hidden = project.run_with_input(&["fix", "--stdin", "A.swift"], WITH_REASON);

    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    assert_eq!(stdout(&shown), WITH_REASON);
    assert!(stderr(&shown).contains(LEGACY_LINE), "{}", stderr(&shown));
    assert!(!stderr(&hidden).contains("suppressed"), "{}", stderr(&hidden));
}

#[test]
fn hook_WithShowSuppressed_ListsASuppressedFindingAndStillPasses() {
    let project = Project::new("hook");
    project.git(&["init", "--quiet"]);
    project.write("Sources/A.swift", WITH_REASON);
    project.git(&["add", "."]);

    let shown = project.hook(&["--show-suppressed"]);
    let hidden = project.hook(&[]);

    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    assert!(
        stdout(&shown).contains(
            "Sources/A.swift:2:1: error[tests-no-xctest] Import `Testing` instead of `XCTest`. [suppressed: legacy]"
        ),
        "{}",
        stdout(&shown)
    );
    assert!(stdout(&shown).contains("1 files, 0 errors"), "{}", stdout(&shown));
    assert!(!stdout(&hidden).contains("suppressed"), "{}", stdout(&hidden));
}

#[test]
fn hook_WithShowSuppressedAndARealFinding_BlocksOnlyForTheRealOne() {
    let project = Project::new("hook-real");
    project.git(&["init", "--quiet"]);
    project.write("A.swift", &format!("{WITH_REASON}import XCTest\n"));
    project.git(&["add", "."]);

    let output = project.hook(&["--show-suppressed"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).contains("[suppressed: legacy]"), "{}", stdout(&output));
    assert!(stdout(&output).contains("1 files, 1 errors"), "{}", stdout(&output));
    assert!(stderr(&output).contains("commit blocked"), "{}", stderr(&output));
}

#[test]
fn hook_WithShowSuppressedReadsTheStagedContentNotTheWorkingTree() {
    let project = Project::new("hook-staged");
    project.git(&["init", "--quiet"]);
    project.write("A.swift", WITH_REASON);
    project.git(&["add", "."]);
    project.write("A.swift", "let a = 1\n");

    let output = project.hook(&["--show-suppressed"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("[suppressed: legacy]"), "{}", stdout(&output));
}

#[test]
fn todo_WithShowSuppressed_ExitsTwoNamingTheCommandsThatTakeIt() {
    let project = Project::new("todo");

    let output = project.run(&["todo", "--show-suppressed"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("--show-suppressed works with check, fix, hook"), "{}", stderr(&output));
}
