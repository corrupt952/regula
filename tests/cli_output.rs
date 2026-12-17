#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::process::{Command, Output};
use support::{Project, finish, isolated, stderr, stdout};

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }

    fn with_let_norm(name: &str, config: &str) -> Self {
        let project = Self::new(name);
        project.write("regula.toml", &format!("builtins = false\nlua = [\"let.lua\"]\n{config}"));
        project.write("let.lua", LET_NORM);
        project
    }
}

const LET_NORM: &str = r#"regula.norm {
  id = "prefer-let",
  description = "Declare with let",
  severity = "error",
  autocorrect = "safe",
  check = function(file)
    for _, token in ipairs(file.tokens) do
      if token.text == "var" then
        file:report { node = token, message = "Write `let` instead of `var`.", fix = { start = token.start, finish = token.finish, text = "let" } }
      end
      if token.text == "lazy" then
        file:report { node = token, message = "Remove `lazy`." }
      end
    end
  end,
  examples = { valid = { "let a = 1\n" }, invalid = { "var a = 1\n" } },
}
"#;

#[test]
fn check_WithJsonFormat_CarriesTheFixOfEachFindingThatHasOne() {
    let project = Project::with_let_norm("json-fix", "");
    project.write("A.swift", "let b = 0\nvar a = 1\nlazy\n");

    let output = project.run(&["check", "--format", "json"]);

    let lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].ends_with(r#""fixable":true,"fix":{"safety":"safe","edits":[{"start":10,"end":13,"line":2,"column":1,"end_line":2,"end_column":4,"text":"let"}]}}"#),
        "{}",
        lines[0]
    );
    assert!(lines[1].ends_with(r#""fixable":false}"#), "{}", lines[1]);
    assert!(
        lines[0].contains(r#""suggestion":{"safety":"safe","edits":[{"start_line":2,"start_column":1,"end_line":2,"end_column":4,"replacement":"let"}],"replacement_text":"let a = 1\n"}"#),
        "{}",
        lines[0]
    );
    assert!(!lines[1].contains(r#""suggestion""#), "{}", lines[1]);
}

#[test]
fn check_WithShowFix_PrintsHelpOnlyForFindingsWithEdits() {
    let project = Project::with_let_norm("show-fix", "");
    project.write("let.lua", &LET_NORM.replace("  severity", "  url = \"https://example.com/let\",\n  severity"));
    project.write("A.swift", "var a = 1\nlazy\n");

    let plain = project.run(&["check"]);
    let shown = project.run(&["check", "--show-fix", "--show-description", "--show-url"]);

    assert_eq!(plain.status.code(), Some(1));
    assert_eq!(shown.status.code(), plain.status.code());
    assert_eq!(
        stdout(&plain),
        "A.swift:1:1: error[prefer-let] Write `let` instead of `var`. (fixable)\n\
         A.swift:2:1: error[prefer-let] Remove `lazy`.\n\
         1 files, 2 errors, 0 warnings, 1 fixable\n"
    );
    assert_eq!(
        stdout(&shown),
        concat!(
            "A.swift:1:1: error[prefer-let] Write `let` instead of `var`. (fixable) https://example.com/let\n",
            "  help (safe): let a = 1\n",
            "    Declare with let\n",
            "A.swift:2:1: error[prefer-let] Remove `lazy`. https://example.com/let\n",
            "    Declare with let\n",
            "1 files, 2 errors, 0 warnings, 1 fixable\n",
        )
    );
    assert_eq!(project.read("A.swift"), "var a = 1\nlazy\n");
}

#[test]
fn check_WithAnUnsafeMultiEditSuggestion_PrintsTheRewrittenLinesWithUnicodeColumns() {
    let project = Project::with_let_norm("multi-edit-fix", "");
    project.write(
        "let.lua",
        r#"regula.norm {
  id = "update-values",
  description = "Update the values",
  severity = "error",
  autocorrect = "unsafe",
  check = function(file)
    local first, second
    for _, token in ipairs(file.tokens) do
      if token.text == "1" then first = token end
      if token.text == "2" then second = token end
    end
    if first and second then
      file:report { node = first, message = "Update these values.", fix = {
        { start = first.start, finish = first.finish, text = "10" },
        { start = second.start, finish = second.finish, text = "20\r\nlet c = 3" },
      } }
    end
  end,
}"#,
    );
    let source = "let café = 1\r\nlet b = 2\r\nlet keep = 3\r\n";

    let json = project.run_with_input(&["check", "--format", "json", "--stdin", "A.swift"], source);
    let shown = project.run_with_input(
        &["check", "--format", "text", "--show-fix", "--show-description", "--stdin", "A.swift"],
        source,
    );

    assert_eq!(json.status.code(), Some(1), "{}", stderr(&json));
    let json = stdout(&json);
    assert_eq!(json.lines().count(), 1, "{json}");
    assert!(json.contains(r#""line":1,"column":12,"end_line":1,"end_column":13"#), "{json}");
    assert!(
        json.contains(concat!(
            r#""suggestion":{"safety":"unsafe","edits":["#,
            r#"{"start_line":1,"start_column":12,"end_line":1,"end_column":13,"replacement":"10"},"#,
            r#"{"start_line":2,"start_column":9,"end_line":2,"end_column":10,"replacement":"20\r\nlet c = 3"}],"#,
            r#""replacement_text":"let café = 10\r\nlet b = 20\r\nlet c = 3\r\n"}"#,
        )),
        "{json}"
    );
    assert!(json.contains(r#""fixable":true,"fix":{"safety":"unsafe""#), "{json}");
    assert_eq!(shown.status.code(), Some(1), "{}", stderr(&shown));
    assert_eq!(
        stdout(&shown),
        concat!(
            "A.swift:1:12: error[update-values] Update these values. (fixable)\n",
            "  help (unsafe):\n",
            "      let café = 10\n",
            "      let b = 20\n",
            "      let c = 3\n",
            "    Update the values\n",
            "1 files, 1 errors, 0 warnings, 1 fixable\n",
        )
    );
}

#[test]
fn check_WithAutocorrectDisabled_StillSuggestsTheRewrite() {
    let project = Project::with_let_norm("disabled-fix", "[norms.prefer-let]\nfix = \"none\"\n");
    project.write("A.swift", "var a = 1\n");

    for (declared, safety) in [("safe", "safe"), ("none", "unsafe")] {
        project
            .write("let.lua", &LET_NORM.replace(r#"autocorrect = "safe""#, &format!("autocorrect = \"{declared}\"")));
        let json = stdout(&project.run(&["check", "--format", "json"]));
        let shown = stdout(&project.run(&["check", "--show-fix"]));

        assert!(json.contains(&format!("\"suggestion\":{{\"safety\":\"{safety}\"")), "{json}");
        assert!(json.ends_with("\"fixable\":false}\n"), "{json}");
        assert!(shown.contains(&format!("\n  help ({safety}): let a = 1\n")), "{shown}");
        assert!(shown.ends_with("1 files, 1 errors, 0 warnings, 0 fixable\n"), "{shown}");
    }
}

#[test]
fn check_WithADeferredFix_PreviewsTheSourceAfterResolvingCrossFileReferences() {
    let project = Project::new("deferred-fix");
    project.write("regula.toml", "[norms.class-delegate-protocol]\nenabled = true\n");
    project.write("Delegate.swift", "protocol PaneDelegate {\n  func paneDidClose(_ pane: Pane)\n}\n");
    project.write(
        "Pane.swift",
        "final class Pane {\n  var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}\n",
    );

    for jobs in ["1", "4"] {
        let args = ["check", "--only", "class-delegate-protocol", "--jobs", jobs];
        let json = stdout(&project.run(&[args.as_slice(), &["--format", "json"]].concat()));
        let shown = stdout(&project.run(&[args.as_slice(), &["--show-fix"]].concat()));

        assert!(json.contains(r#""replacement_text":"protocol PaneDelegate: AnyObject {\n""#), "{json}");
        assert!(shown.contains("\n  help (safe): protocol PaneDelegate: AnyObject {\n"), "{shown}");
    }
}

#[test]
fn check_WithJsonFormatAndAFileReadWithErrors_AddsAFatalLineAfterItsFindings() {
    let project = Project::with_let_norm("json-read-error", "");
    project.write("A.swift", "var a = 1\nlet b = = 2\n");
    project.write("B.swift", "var c = 1\n");

    let output = project.run(&["check", "--format", "json", "--jobs", "1"]);

    let lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].starts_with(r#"{"path":"A.swift","line":1,"#), "{}", lines[0]);
    assert_eq!(
        lines[1],
        r#"{"path":"A.swift","line":2,"column":9,"end_line":2,"end_column":9,"severity":"error","norm":null,"message":"read with errors: 1 parse errors","fixable":false,"fatal":true}"#
    );
    assert!(
        lines[2].starts_with(r#"{"path":"B.swift","#) && lines[2].contains(r#""norm":"prefer-let""#),
        "{}",
        lines[2]
    );
    assert_eq!(stderr(&output), "");
}

#[test]
fn check_WithSarifFormatAndAFileReadWithErrors_ReportsAToolExecutionNotification() {
    let project = Project::with_let_norm("sarif-read-error", "");
    project.write("A.swift", "let b = = 2\n");

    let output = project.run(&["check", "--format", "sarif"]);

    let text = stdout(&output);
    assert!(
        text.contains(r#""invocations":[{"executionSuccessful":true,"toolExecutionNotifications":[{"level":"error","message":{"text":"read with errors: 1 parse errors"},"locations":[{"physicalLocation":{"artifactLocation":{"uri":"A.swift","uriBaseId":"%SRCROOT%"},"region":{"startLine":1,"startColumn":9}}}],"descriptor":{"id":"read-error"}}]}]"#),
        "{text}"
    );
    assert!(text.contains(r#""results":[]"#), "{text}");
}

#[test]
fn check_WithSarifFormatAndNoReadErrors_WritesNoInvocation() {
    let project = Project::with_let_norm("sarif-no-read-error", "");
    project.write("A.swift", "var a = 1\n");

    let output = project.run(&["check", "--format", "sarif"]);

    assert!(!stdout(&output).contains("invocations"), "{}", stdout(&output));
}

#[test]
fn check_WithSarifFormat_CarriesTheFixAsReplacements() {
    let project = Project::with_let_norm("sarif-fix", "");
    project.write("A.swift", "var a = 1\n");

    let output = project.run(&["check", "--format", "sarif"]);

    let text = stdout(&output);
    assert!(
        text.contains(r#""fixes":[{"description":{"text":"regula fix"},"artifactChanges":[{"artifactLocation":{"uri":"A.swift","uriBaseId":"%SRCROOT%"},"replacements":[{"deletedRegion":{"startLine":1,"startColumn":1,"endLine":1,"endColumn":4},"insertedContent":{"text":"let"}}]}],"properties":{"safety":"safe"}}]"#),
        "{text}"
    );
}

fn with_suppressed_final_class(name: &str) -> Project {
    let project = Project::new(name);
    project.write("regula.toml", "[norms.final-class]\nenabled = true\n");
    project.write("A.swift", "// regula:disable-next-line final-class\nclass Base {}\n");
    project.write("B.swift", "final class Sub: Base {}\n");
    project
}

#[test]
fn check_WithOnlyLeavingOutTheSuppressedNorm_SaysTheSuppressionWasNotJudged() {
    let project = with_suppressed_final_class("unjudged-only");

    let output = project.run(&["check", "--only", "redundant-suppression"]);

    assert_eq!(
        stdout(&output),
        "2 files, 0 errors, 0 warnings, 0 fixable; 1 suppressions not judged, as --only or --except left out final-class\n"
    );
}

#[test]
fn check_WithOnlyAndASuppressionOfAll_SaysPartOfAllWasLeftOut() {
    let project = with_suppressed_final_class("unjudged-all");
    project.write("C.swift", "let c = 1 // regula:disable-line all\n");

    let output = project.run(&["check", "--only", "redundant-suppression"]);

    assert!(
        stdout(&output)
            .ends_with("; 2 suppressions not judged, as --only or --except left out final-class, part of all\n"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn check_WithExceptLeavingOutTheSuppressedNorm_SaysTheSuppressionWasNotJudged() {
    let project = with_suppressed_final_class("unjudged-except");

    let output = project.run(&["check", "--except", "final-class", "A.swift"]);

    assert!(
        stdout(&output).ends_with("; 1 suppressions not judged, as --only or --except left out final-class\n"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn check_WithTheSuppressedNormRunning_JudgesTheSuppressionAndSaysNothingMore() {
    let project = with_suppressed_final_class("unjudged-none");

    let output = project.run(&["check", "--only", "final-class,redundant-suppression", "A.swift"]);

    assert!(stdout(&output).contains("warning[redundant-suppression]"), "{}", stdout(&output));
    assert!(stdout(&output).ends_with("1 files, 0 errors, 1 warnings, 1 fixable\n"), "{}", stdout(&output));
}

#[test]
fn check_WithJsonAndAnUnjudgedSuppression_PrintsNoSummary() {
    let project = with_suppressed_final_class("unjudged-json");

    let output = project.run(&["check", "--only", "redundant-suppression", "--format", "json"]);

    assert_eq!(stdout(&output), "");
}

#[test]
fn fix_WithDiffAndOnlyLeavingOutTheSuppressedNorm_SaysTheSuppressionWasNotJudged() {
    let project = with_suppressed_final_class("unjudged-fix");

    let output = project.run(&["fix", "--diff", "--only", "redundant-suppression", "A.swift"]);

    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).contains(
            "regula: 1 files, 0 would change by 0 fixes; 1 suppressions not judged, as --only or --except left out final-class\n"
        ),
        "{}",
        stderr(&output)
    );
}

#[test]
fn fix_WithDiff_PrintsAUnifiedDiffAndWritesNothing() {
    let project = Project::with_let_norm("diff", "");
    let source = "let b = 0\nvar a = 1\n";
    project.write("A.swift", source);
    project.write("B.swift", "let c = 2\n");

    let output = project.run(&["fix", "--diff"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "--- a/A.swift\n+++ b/A.swift\n@@ -1,2 +1,2 @@\n let b = 0\n-var a = 1\n+let a = 1\n");
    assert!(stderr(&output).contains("regula: 2 files, 1 would change by 1 fixes"), "{}", stderr(&output));
    assert_eq!(project.read("A.swift"), source);
}

fn with_unsafe_let_norm(name: &str) -> Project {
    let project = Project::with_let_norm(name, "");
    project.write("let.lua", &LET_NORM.replace(r#"autocorrect = "safe""#, r#"autocorrect = "unsafe""#));
    project
}

#[test]
fn fix_WithAnUnsafeFixLeft_SaysHowManyMoreUnsafeWouldFix() {
    let project = with_unsafe_let_norm("unsafe-left");
    project.write("A.swift", "var a = 1\nvar b = 2\n");

    let output = project.run(&["fix"]);

    assert!(
        stdout(&output)
            .ends_with("1 files, 0 changed by 0 fixes; 2 errors, 0 warnings left; 2 more can be fixed with --unsafe\n"),
        "{}",
        stdout(&output)
    );
    assert_eq!(project.read("A.swift"), "var a = 1\nvar b = 2\n");
}

#[test]
fn fix_WithDiffAndAnUnsafeFixLeft_SaysHowManyMoreUnsafeWouldFix() {
    let project = with_unsafe_let_norm("unsafe-left-diff");
    project.write("A.swift", "var a = 1\n");

    let output = project.run(&["fix", "--diff"]);

    assert!(
        stderr(&output).contains("regula: 1 files, 0 would change by 0 fixes; 1 more can be fixed with --unsafe\n"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn fix_WithStdinAndAnUnsafeFixLeft_SaysHowManyMoreUnsafeWouldFix() {
    let project = with_unsafe_let_norm("unsafe-left-stdin");
    project.write("A.swift", "let a = 1\n");

    let output = project.run_with_input(&["fix", "--stdin", "A.swift"], "var a = 1\n");

    assert_eq!(stdout(&output), "var a = 1\n");
    assert!(
        stderr(&output)
            .contains("1 files, 0 changed by 0 fixes; 1 errors, 0 warnings left; 1 more can be fixed with --unsafe\n"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn fix_WithUnsafe_SaysNothingMoreCanBeFixed() {
    let project = with_unsafe_let_norm("unsafe-applied");
    project.write("A.swift", "var a = 1\n");

    let output = project.run(&["fix", "--unsafe"]);

    assert!(
        stdout(&output).ends_with("1 files, 1 changed by 1 fixes; 0 errors, 0 warnings left\n"),
        "{}",
        stdout(&output)
    );
    assert_eq!(project.read("A.swift"), "let a = 1\n");
}

#[test]
fn fix_WithDiffAndNothingToFix_ExitsZeroWithoutOutput() {
    let project = Project::with_let_norm("diff-clean", "");
    project.write("A.swift", "let a = 1\nlazy\n");

    let output = project.run(&["fix", "--diff"]);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
}

#[test]
fn check_WithMaxPerNorm_WithholdsTheRestAndSaysHowMany() {
    let project = Project::with_let_norm("max", "");
    project.write("A.swift", "var a = 1\nvar b = 2\n");
    project.write("B.swift", "var c = 3\n");

    let output = project.run(&["check", "--max-per-norm", "2"]);

    let text = stdout(&output);
    assert_eq!(
        text,
        "A.swift:1:1: error[prefer-let] Write `let` instead of `var`. (fixable)\nA.swift:2:1: error[prefer-let] Write `let` instead of `var`. (fixable)\n2 files, 3 errors, 0 warnings, 3 fixable\n"
    );
    assert_eq!(stderr(&output), "regula: --max-per-norm 2 withheld findings: prefer-let 1\n");
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn check_WithChanged_ChecksOnlyTheFilesThatDifferAndTheUntrackedOnes() {
    let project = Project::with_let_norm("changed", "");
    project.git(&["init", "--quiet"]);
    project.write("Same.swift", "var a = 1\n");
    project.write("Edited.swift", "var b = 2\n");
    project.write("Ignored.swift", "var z = 0\n");
    project.write(".gitignore", "Ignored.swift\n");
    project.git(&["add", "."]);
    project.git(&["commit", "--quiet", "--no-verify", "-m", "fixture"]);
    project.write("Edited.swift", "var b = 3\n");
    project.write("New.swift", "var c = 4\n");

    let head = project.run(&["check", "--changed"]);
    project.git(&["add", "."]);
    project.git(&["commit", "--quiet", "--no-verify", "-m", "next"]);
    let since = project.run(&["check", "--changed=HEAD~1"]);
    let clean = project.run(&["check", "--changed"]);

    let text = stdout(&head);
    assert!(text.contains("Edited.swift:1:1") && text.contains("New.swift:1:1"), "{text}");
    assert!(!text.contains("Same.swift") && !text.contains("Ignored.swift"), "{text}");
    assert!(text.ends_with("2 files, 2 errors, 0 warnings, 2 fixable\n"), "{text}");
    assert!(stdout(&since).ends_with("2 files, 2 errors, 0 warnings, 2 fixable\n"), "{}", stdout(&since));
    assert_eq!(stdout(&clean), "0 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(clean.status.code(), Some(0));
}

#[test]
fn check_WithChangedInARepositoryWithoutACommit_ExitsTwoSayingSo() {
    let project = Project::with_let_norm("changed-nocommit", "");
    project.git(&["init", "--quiet"]);
    project.write("A.swift", "var a = 1\n");

    let output = project.run(&["check", "--changed"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert_eq!(stderr(&output), "regula: --changed: `HEAD` names no commit of this repository\n");
}

#[test]
fn check_WithChangedAndARevisionThatLooksLikeAnOption_TakesItAsARevision() {
    let project = Project::with_let_norm("changed-dash", "");
    project.git(&["init", "--quiet"]);
    project.write("A.swift", "var a = 1\n");
    project.git(&["add", "."]);
    project.git(&["commit", "--quiet", "--no-verify", "-m", "fixture"]);

    let output = project.run(&["check", "--changed=--stat"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert_eq!(stderr(&output), "regula: --changed: `--stat` names no commit of this repository\n");
}

#[test]
fn check_WithChangedOutsideARepository_ExitsTwo() {
    let project = Project::with_let_norm("changed-norepo", "");
    project.write("A.swift", "var a = 1\n");

    let output = project.run(&["check", "--changed"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).starts_with("regula: git ls-files: fatal: not a git repository"), "{}", stderr(&output));
}

#[test]
fn check_WithShowSuppressed_ListsThemWithTheirReasonWithoutFailing() {
    let project = Project::with_let_norm("suppressed", "");
    project.write(
        "A.swift",
        "var a = 1 // regula:disable-line prefer-let -- the generator writes var\n// regula:disable-next-line prefer-let\nvar b = 2\n",
    );

    let text = project.run(&["check", "--show-suppressed"]);
    let json = project.run(&["check", "--show-suppressed", "--format", "json"]);
    let sarif = project.run(&["check", "--show-suppressed", "--format", "sarif"]);
    let plain = project.run(&["check"]);

    assert_eq!(
        stdout(&text),
        "A.swift:1:1: error[prefer-let] Write `let` instead of `var`. (fixable) [suppressed: the generator writes var]\nA.swift:3:1: error[prefer-let] Write `let` instead of `var`. (fixable) [suppressed]\n1 files, 0 errors, 0 warnings, 0 fixable\n"
    );
    assert_eq!(text.status.code(), Some(0));
    assert!(stdout(&json).contains(r#""suppressed":true,"reason":"the generator writes var"}"#), "{}", stdout(&json));
    assert!(stdout(&json).contains(r#""suppressed":true,"reason":null}"#), "{}", stdout(&json));
    assert!(
        stdout(&sarif).contains(r#""suppressions":[{"kind":"inSource","justification":"the generator writes var"}]"#),
        "{}",
        stdout(&sarif)
    );
    assert_eq!(stdout(&plain), "1 files, 0 errors, 0 warnings, 0 fixable\n");
}

#[test]
fn check_WithStdin_ChecksTheSourceAsTheFileItNames() {
    let project = Project::with_let_norm("stdin", "exclude = [\"Generated/**\"]\n");
    std::fs::create_dir_all(project.root.join("Sources")).unwrap();

    let named = project.run_with_input(&["check", "--stdin", "Sources/A.swift"], "let b = 0\nvar a = 1\n");
    let excluded = project.run_with_input(&["check", "--stdin", "Generated/A.swift"], "var a = 1\n");
    let outside = project.run_with_input(&["check", "--stdin", "../A.swift"], "var a = 1\n");

    assert_eq!(
        stdout(&named),
        "Sources/A.swift:2:1: error[prefer-let] Write `let` instead of `var`. (fixable)\n1 files, 1 errors, 0 warnings, 1 fixable\n"
    );
    assert_eq!(named.status.code(), Some(1));
    assert_eq!(stdout(&excluded), "0 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(outside.status.code(), Some(2));
    assert!(stderr(&outside).contains("the path is outside the root"), "{}", stderr(&outside));
}

#[test]
fn run_WithAnExcludedFileNamedOrOnStdin_SaysWhichExcludeLeftItOutOnStandardErrorOnly() {
    let project = Project::with_let_norm("excluded-named", "exclude = [\"Gen/**\"]\n");
    project.write("Gen/A.swift", "var a = 1\n");
    project.write("Gen/B.swift", "var b = 1\n");
    project.write("Sources/C.swift", "let c = 1\n");
    let notice = "regula: Gen/A.swift: left out, as it matches \"Gen/**\" in the exclude of regula.toml\n";

    let named = project.run(&["check", "Gen/A.swift"]);
    let json = project.run(&["check", "--format", "json", "Gen/A.swift", "Sources/C.swift"]);
    let directory = project.run(&["check", "Gen"]);
    let piped = project.run_with_input(&["check", "--stdin", "Gen/A.swift"], "var a = 1\n");
    let fixed = project.run_with_input(&["fix", "--stdin", "Gen/A.swift"], "var a = 1\n");
    let fix_named = project.run(&["fix", "Gen/A.swift"]);

    assert_eq!(stdout(&named), "0 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stderr(&named), notice);
    assert_eq!(named.status.code(), Some(0));
    assert_eq!(stdout(&json), "");
    assert_eq!(stderr(&json), notice);
    assert_eq!(json.status.code(), Some(0));
    assert_eq!(
        stderr(&directory),
        "regula: Gen: every file in it is left out, as it matches \"Gen/**\" in the exclude of regula.toml\n"
    );
    assert_eq!(stdout(&directory), "0 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stdout(&piped), "0 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stderr(&piped), notice);
    assert_eq!(piped.status.code(), Some(0));
    assert_eq!(stdout(&fixed), "var a = 1\n");
    assert_eq!(stderr(&fixed), notice);
    assert_eq!(fixed.status.code(), Some(0));
    assert_eq!(stderr(&fix_named), notice);
    assert_eq!(project.read("Gen/A.swift"), "var a = 1\n");
}

#[test]
fn run_WithAFileOutsideTheIncludeNamedOrOnStdin_SaysTheIncludeLeftItOut() {
    let project = Project::with_let_norm("outside-include", "include = [\"Sources/**/*.swift\"]\n");
    project.write("Sources/A.swift", "let a = 1\n");
    project.write("Scripts/B.swift", "var b = 1\n");
    project.write("Sources/C.m", "int c = 1;\n");
    let scripts = "regula: Scripts/B.swift: left out, as it matches no pattern in the include of regula.toml\n";

    let named = project.run(&["check", "Scripts/B.swift"]);
    let objc = project.run(&["check", "Sources/C.m"]);
    let partly = project.run(&["check", "Scripts"]);
    let piped = project.run_with_input(&["check", "--stdin", "Scripts/B.swift"], "var b = 1\n");
    let fixed = project.run_with_input(&["fix", "--stdin", "Scripts/B.swift"], "var b = 1\n");

    assert_eq!(stderr(&named), scripts);
    assert_eq!(named.status.code(), Some(0));
    assert_eq!(
        stderr(&objc),
        "regula: Sources/C.m: left out, as it matches no pattern in the include of regula.toml\n"
    );
    assert_eq!(stderr(&partly), "");
    assert_eq!(stderr(&piped), scripts);
    assert_eq!(stdout(&piped), "0 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stdout(&fixed), "var b = 1\n");
    assert_eq!(stderr(&fixed), scripts);
}

#[test]
fn check_WithAMergedExclude_NamesTheFileThatWroteTheMatchingPattern() {
    let project = Project::with_let_norm(
        "merged-exclude",
        "inherit = [\"base.toml\"]\ninherit_mode = { merge = [\"exclude\"] }\nexclude = [\"Gen/**\"]\n",
    );
    project.write("base.toml", "exclude = [\"Vendor/**\"]\n");
    project.write("Gen/A.swift", "let a = 1\n");
    project.write("Vendor/B.swift", "let b = 1\n");
    project.write(".build/C.swift", "let c = 1\n");

    let generated = project.run(&["check", "Gen/A.swift"]);
    let vendor = project.run(&["check", "Vendor/B.swift"]);
    let build = project.run(&["check", ".build/C.swift"]);

    assert_eq!(
        stderr(&generated),
        "regula: Gen/A.swift: left out, as it matches \"Gen/**\" in the exclude of regula.toml\n"
    );
    assert_eq!(
        stderr(&vendor),
        "regula: Vendor/B.swift: left out, as it matches \"Vendor/**\" in the exclude of base.toml\n"
    );
    assert_eq!(
        stderr(&build),
        "regula: .build/C.swift: left out, as it matches \".build/**\" in the default exclude\n"
    );
}

#[test]
fn check_WithAFileNamedUnderTheDefaultExclude_SaysTheDefaultLeftItOut() {
    let project = Project::new("excluded-default");
    project.write("regula.toml", "builtins = false\n");
    project.write(".build/A.swift", "let a = 1\n");

    let output = project.run(&["check", ".build/A.swift"]);

    assert_eq!(
        stderr(&output),
        "regula: .build/A.swift: left out, as it matches \".build/**\" in the default exclude\n"
    );
}

#[test]
fn run_WithChangedOrTheHook_StaysQuietAboutExcludedFiles() {
    let project = Project::with_let_norm("excluded-changed", "exclude = [\"Gen/**\"]\n");
    project.write("Sources/C.swift", "let c = 1\n");
    project.git(&["init", "-q"]);
    project.git(&["add", "."]);
    project.git(&["commit", "-q", "-m", "first"]);
    project.write("Gen/A.swift", "var a = 1\n");
    project.git(&["add", "."]);

    let output = project.run(&["check", "--changed"]);
    let hook = project.run(&["hook", "git", "pre-commit"]);

    assert_eq!(stdout(&output), "0 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stderr(&output), "");
    assert_eq!(stderr(&hook), "");
    assert_eq!(hook.status.code(), Some(0));
}

fn run_in_with_input(directory: &std::path::Path, arguments: &[&str], input: &str) -> Output {
    let mut command = isolated(Command::new(env!("CARGO_BIN_EXE_regula")));
    command.args(arguments).current_dir(directory);
    finish(&mut command, arguments, Some(input.as_bytes()))
}

#[test]
fn check_WithStdin_ReadsTheConfigOfTheProjectThePathIsIn() {
    let projects = Project::new("stdin-config");
    projects.write("one/regula.toml", "builtins = false\nlua = [\"let.lua\"]\n");
    projects.write("one/let.lua", LET_NORM);
    projects.write("one/Sources/A.swift", "let a = 1\n");
    projects.write(
        "two/regula.toml",
        "builtins = false\nlua = [\"let.lua\"]\n[norms.prefer-let]\nseverity = \"warning\"\n",
    );
    projects.write("two/let.lua", LET_NORM);
    projects.write("two/Sources/B.swift", "let b = 1\n");
    let one = projects.root.join("one");
    let error = "Sources/A.swift:1:1: error[prefer-let] Write `let` instead of `var`. (fixable)\n\
                 1 files, 1 errors, 0 warnings, 1 fixable\n";

    let at_root = run_in_with_input(&one, &["check", "--stdin", "Sources/A.swift"], "var a = 1\n");
    let below = run_in_with_input(&one.join("Sources"), &["check", "--stdin", "A.swift"], "var a = 1\n");
    let other = run_in_with_input(&one, &["check", "--stdin", "../two/Sources/B.swift"], "var b = 1\n");
    let outside = run_in_with_input(&projects.root, &["check", "--stdin", "one/Sources/A.swift"], "var a = 1\n");
    let fixed = run_in_with_input(&one, &["fix", "--stdin", "../two/Sources/B.swift"], "var b = 1\n");
    let configured = run_in_with_input(
        &one,
        &["check", "--config", "regula.toml", "--stdin", "../two/Sources/B.swift"],
        "var b = 1\n",
    );

    assert_eq!(stdout(&at_root), error);
    assert_eq!(stdout(&below), error);
    assert_eq!(
        stdout(&other),
        "Sources/B.swift:1:1: warning[prefer-let] Write `let` instead of `var`. (fixable)\n\
         1 files, 0 errors, 1 warnings, 1 fixable\n"
    );
    assert_eq!(other.status.code(), Some(0));
    assert_eq!(stdout(&outside), error);
    assert_eq!(stdout(&fixed), "let b = 1\n");
    assert_eq!(configured.status.code(), Some(2));
    assert!(stderr(&configured).contains("the path is outside the root"), "{}", stderr(&configured));
}

#[test]
fn check_WithStdinOutsideEveryConfig_KeepsTheCurrentDirectoryAsTheRoot() {
    let project = Project::new("stdin-no-config");
    project.write("Sources/A.swift", "let a = 1\n");

    let output = project.run_with_input(&["check", "--stdin", "Sources/A.swift", "--only", "no-print"], "print(1)\n");

    assert!(stdout(&output).starts_with("Sources/A.swift:1:1: "), "{}", stdout(&output));
}

#[test]
fn check_WithStdinAndPaths_ExitsTwo() {
    let project = Project::with_let_norm("stdin-paths", "");

    let output = project.run_with_input(&["check", "--stdin", "A.swift", "B.swift"], "let a = 1\n");

    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn run_WithAnOptionTheCommandDoesNotTake_ExitsTwo() {
    let project = Project::with_let_norm("misplaced", "");

    let diff = project.run(&["check", "--diff"]);
    let suppressed = project.run(&["todo", "--show-suppressed"]);
    let zero = project.run(&["check", "--max-per-norm", "0"]);

    assert_eq!(diff.status.code(), Some(2));
    assert!(stderr(&diff).starts_with("regula: --diff works with fix\n"), "{}", stderr(&diff));
    assert_eq!(suppressed.status.code(), Some(2));
    assert_eq!(zero.status.code(), Some(2));
}

#[test]
fn run_WithShowFixOutsideTextCheck_ExitsTwo() {
    let project = Project::with_let_norm("misplaced-show-fix", "");
    let fix = project.run(&["fix", "--show-fix"]);

    assert_eq!(fix.status.code(), Some(2));
    assert!(stderr(&fix).starts_with("regula: --show-fix works with check\n"), "{}", stderr(&fix));
    for format in ["json", "sarif", "github", "xcode", "offenses", "summary"] {
        let check = project.run(&["check", "--format", format, "--show-fix"]);

        assert_eq!(check.status.code(), Some(2), "{format}");
        assert!(stderr(&check).starts_with("regula: --show-fix works with text output\n"), "{}", stderr(&check));
    }
}

#[test]
fn dump_WithAFile_PrintsWhatALuaNormSees() {
    let project = Project::new("dump");
    project.write("A.swift", "struct A {\n  let b = \"x\\n\" // note\n}\n");

    let output = project.run(&["dump", "A.swift"]);

    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(0));
    assert!(text.starts_with("path = \"A.swift\"\nhas_errors = false\nroots = { 1 }\n"), "{text}");
    assert!(
        text.contains("tokens[1] = { kind = \"ident\", text = \"struct\", start = 0, finish = 6, line = 1, column = 1, first_on_line = true, comment = false }\n"),
        "{text}"
    );
    assert!(text.contains("text = \"\\\"x\\\\n\\\"\""), "{text}");
    assert!(text.contains("kind = \"line_comment\", text = \"// note\""), "{text}");
    assert!(text.contains("decls[1] = { kind = \"struct\", context = \"file\", name = \"A\""), "{text}");
    assert!(text.contains("decls[2] = { kind = \"let\""), "{text}");
    assert!(text.contains("parent = 1"), "{text}");
}

#[test]
fn dump_WithDeclarationsThatTakeParameters_PrintsTheirParams() {
    let project = Project::new("dump-params");
    project.write(
        "A.swift",
        "func f(a: Int = 1) {}\nenum E { case b(Int), c(_ d: String) }\nmacro m() = #externalMacro(module: \"M\", type: \"T\")\n",
    );

    let output = project.run(&["dump", "A.swift"]);

    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(0));
    let params: Vec<&str> = text.lines().filter(|line| line.contains(".params")).collect();
    assert_eq!(
        params,
        [
            "decls[1].params[1] = { name = \"a\", type_annotation = \"Int\", default_start = 16, default_finish = 17, start = 7, finish = 17, variadic = false, inout = false }",
            "decls[3].params[1] = { type_annotation = \"Int\", start = 38, finish = 41, variadic = false, inout = false, element = 1 }",
            "decls[3].params[2] = { label = \"_\", name = \"d\", type_annotation = \"String\", start = 46, finish = 57, variadic = false, inout = false, element = 2 }",
            "decls[4].params = {}",
        ],
        "{text}"
    );
}

#[test]
fn dump_WithoutAFile_ExitsTwo() {
    let project = Project::new("dump-none");

    assert_eq!(project.run(&["dump"]).status.code(), Some(2));
    assert_eq!(project.run(&["dump", "Missing.swift"]).status.code(), Some(2));
}

fn marked_norm(invalid: &str) -> String {
    LET_NORM.replace("invalid = { \"var a = 1\\n\" }", &format!("invalid = {{ {invalid} }}"))
}

#[test]
fn test_WithMarkedInvalidExamples_ChecksTheirPositionsAndMessages() {
    let project = Project::new("marks");
    project.write("regula.toml", "builtins = false\nlua = [\"let.lua\"]\n");
    project.write(
        "let.lua",
        &marked_norm(
            r#""let b = 0\nvar a = 1\n^^^ Write `let` instead of `var`.\n", "  var a = 1\n  ^^^\n", "var a = lazy\n        ^^^^ Remove `lazy`.\n^^^ Write `let` instead of `var`.\n""#,
        ),
    );

    let output = project.run(&["test", "prefer-let"]);

    assert_eq!(stdout(&output), "PASS prefer-let (4 examples)\n1 norms, 1 passed, 0 failed\n", "{}", stdout(&output));
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_WithOptionsSetInTheConfig_RunsExamplesWithTheNormsDefaults() {
    let project = Project::new("test-defaults");
    project.write(
        "regula.toml",
        "lua = [\"word.lua\"]\n[norms.bool-name-prefix]\naccept_verb_forms = false\n[norms.no-word]\nword = \"let\"\n",
    );
    project.write(
        "word.lua",
        "regula.norm {\n  id = \"no-word\",\n  options = { word = \"string\" },\n  check = function(file, options)\n    local word = options.word or \"var\"\n    for _, token in ipairs(file.tokens) do\n      if token.text == word then\n        file:report { node = token, message = \"Avoid the word.\" }\n      end\n    end\n  end,\n  examples = { valid = { \"let a = 1\\n\" }, invalid = { \"var a = 1\\n\" } },\n}\n",
    );

    let output = project.run(&["test", "bool-name-prefix", "no-word"]);

    let text = stdout(&output);
    assert!(text.starts_with("PASS bool-name-prefix ("), "{text}");
    assert!(text.contains("\nPASS no-word (2 examples)\n2 norms, 2 passed, 0 failed\n"), "{text}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_WithOnly_RunsJustThoseNormsAndTheirExamplesStillPass() {
    let project = Project::new("test-only");
    project.write("regula.toml", "");

    let output = project.run(&["test", "--only", "final-class,redundant-suppression"]);

    let text = stdout(&output);
    assert!(text.starts_with("PASS final-class ("), "{text}");
    assert!(text.contains("\nPASS redundant-suppression ("), "{text}");
    assert!(text.ends_with("2 norms, 2 passed, 0 failed\n"), "{text}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_WithExcept_RunsTheOthersAndTheirExamplesStillPass() {
    let project = Project::new("test-except");
    project.write("regula.toml", "");

    let output = project.run(&["test", "--except", "final-class"]);

    let text = stdout(&output);
    assert!(!text.contains("PASS final-class ("), "{text}");
    assert!(text.contains("\nPASS redundant-suppression ("), "{text}");
    assert!(text.ends_with(" 0 failed\n"), "{text}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_WithANamedNormAndOnly_RunsBoth() {
    let project = Project::new("test-named-only");
    project.write("regula.toml", "");

    let output = project.run(&["test", "final-class", "--only", "redundant-suppression"]);

    let text = stdout(&output);
    assert!(text.starts_with("PASS final-class ("), "{text}");
    assert!(text.ends_with("2 norms, 2 passed, 0 failed\n"), "{text}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_WithOnlyAndExceptNamingTheSameNorm_RunsNothingForIt() {
    let project = Project::new("test-only-except");
    project.write("regula.toml", "");

    let output = project.run(&["test", "--only", "final-class", "--except", "final-class"]);

    assert_eq!(stdout(&output), "0 norms, 0 passed, 0 failed\n");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_WithAnUnknownNormInOnly_ExitsWithUsageError() {
    let project = Project::new("test-only-unknown");
    project.write("regula.toml", "");

    let output = project.run(&["test", "--only", "no-such-norm"]);

    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn test_WithAMarkThatMissesTheFinding_FailsAndShowsWhatItReports() {
    let project = Project::new("marks-wrong");
    project.write("regula.toml", "builtins = false\nlua = [\"let.lua\"]\n");
    project.write("let.lua", &marked_norm(r#""var a = lazy\n^^^ Write `let` instead of `var`.\n""#));

    let output = project.run(&["test", "prefer-let"]);

    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(text.contains("FAIL prefer-let\n  invalid example reports\n  var a = lazy\n  ^^^ Write `let` instead of `var`.\n          ^^^^ Remove `lazy`.\n"), "{text}");
}

const UNREADABLE: &str = "let a = 1\nlet = \n";

macro_rules! unreadable_formats {
    ($($test:ident: $format:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let format = $format;
                let project = Project::with_let_norm(stringify!($test), "");
                project.write("A.swift", UNREADABLE);
                project.write("B.swift", "let b = 2\n");

                let output = project.run(&["check", "--format", format]);

                assert_eq!(output.status.code(), Some(1), "{format}: {}{}", stdout(&output), stderr(&output));
            }
        )*
    };
}

unreadable_formats! {
    check_WithAFileThatDoesNotParse_FailsInTextFormat: "text",
    check_WithAFileThatDoesNotParse_FailsInJsonFormat: "json",
    check_WithAFileThatDoesNotParse_FailsInSarifFormat: "sarif",
    check_WithAFileThatDoesNotParse_FailsInGithubFormat: "github",
    check_WithAFileThatDoesNotParse_FailsInXcodeFormat: "xcode",
    check_WithAFileThatDoesNotParse_FailsInOffensesFormat: "offenses",
}

#[test]
fn check_WithAFileThatDoesNotParse_CountsItInTheTextSummary() {
    let project = Project::with_let_norm("unreadable-summary", "");
    project.write("A.swift", UNREADABLE);
    project.write("B.swift", "let b = 2\n");

    assert_eq!(stdout(&project.run(&["check"])), "2 files, 1 errors, 0 warnings, 0 fixable\n");
}

macro_rules! unreadable_fail_levels {
    ($($test:ident: $level:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let level = $level;
                let project = Project::with_let_norm(stringify!($test), "");
                project.write("A.swift", UNREADABLE);

                assert_eq!(project.run(&["check", "--fail-level", level]).status.code(), Some(1), "{level}");
            }
        )*
    };
}

unreadable_fail_levels! {
    check_WithAFileThatDoesNotParse_FailsAtTheErrorFailLevel: "error",
    check_WithAFileThatDoesNotParse_FailsAtTheWarningFailLevel: "warning",
}

#[test]
fn check_WithSeveralFilesThatDoNotParse_CountsEachFileOnce() {
    let project = Project::with_let_norm("unreadable-several", "");
    project.write("A.swift", "let = \nlet = \nlet = \n");
    project.write("B.swift", UNREADABLE);

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "2 files, 2 errors, 0 warnings, 0 fixable\n");
}

#[test]
fn check_WithAFileThatDoesNotParseAndASuppression_StillFails() {
    let project = Project::with_let_norm("unreadable-suppressed", "");
    project.write("A.swift", &format!("// regula:disable-file all\n{UNREADABLE}"));

    assert_eq!(project.run(&["check"]).status.code(), Some(1));
}

#[test]
fn check_WithAGeneratedFileThatDoesNotParse_SkipsItOnlyForAConfiguredMarker() {
    let skipped = Project::with_let_norm("unreadable-generated", "generated = [\"@generated\"]\n");
    let checked = Project::with_let_norm("unreadable-generated-checked", "");
    for project in [&skipped, &checked] {
        project.write("A.swift", &format!("// @generated\n{UNREADABLE}"));
    }

    assert_eq!(skipped.run(&["check"]).status.code(), Some(0));
    assert_eq!(checked.run(&["check"]).status.code(), Some(1));
}

#[test]
fn check_WithStdinThatDoesNotParse_Fails() {
    let project = Project::with_let_norm("unreadable-stdin", "");

    let output = project.run_with_input(&["check", "--stdin", "A.swift"], UNREADABLE);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "1 files, 1 errors, 0 warnings, 0 fixable\n");
}

#[test]
fn fix_WithAFileThatDoesNotParse_LeavesItAndFails() {
    let project = Project::with_let_norm("unreadable-fix", "");
    project.write("A.swift", &format!("var b = 2\n{UNREADABLE}"));

    let output = project.run(&["fix"]);

    assert_eq!(output.status.code(), Some(1), "{}{}", stdout(&output), stderr(&output));
    assert_eq!(project.read("A.swift"), format!("var b = 2\n{UNREADABLE}"));
    assert!(stderr(&output).contains("not fixed, the file does not read cleanly"), "{}", stderr(&output));
}

#[test]
fn check_WithAnEmptyFileOrOnlyComments_Passes() {
    let project = Project::with_let_norm("readable-empty", "");
    project.write("A.swift", "");
    project.write("B.swift", "// only\n/* comments */\n");
    project.write("C.swift", "\n\n\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(0), "{}{}", stdout(&output), stderr(&output));
}

fn timing_rows(text: &str) -> Vec<(String, String)> {
    text.lines()
        .skip_while(|line| !line.starts_with("NORM "))
        .skip(1)
        .map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields[0].to_string(), fields[fields.len() - 1].to_string())
        })
        .collect()
}

const STAGES: [&str; 14] = [
    "config",
    "norm setup",
    "projects",
    "walk",
    "read",
    "parse",
    "dependencies",
    "declarations",
    "sdk swift",
    "sdk objc",
    "sdk c",
    "norms",
    "output",
    "whole run",
];

fn stage_rows(text: &str) -> Vec<(String, Vec<String>)> {
    text.lines()
        .skip_while(|line| !line.starts_with("STAGE "))
        .skip(1)
        .take_while(|line| !line.starts_with("regula: "))
        .map(|line| {
            let name = STAGES.iter().find(|name| line.starts_with(*name)).map_or("", |name| name);
            let fields = line[name.len()..].split_whitespace().map(str::to_string).collect();
            (name.to_string(), fields)
        })
        .collect()
}

#[test]
fn check_WithTimings_PrintsTheStagesAboveTheNorms() {
    let project = Project::with_let_norm("timings-stages", "");
    project.write("A.swift", "var a = 1\n");
    project.write("B.swift", "var b = 2\n");

    for jobs in ["1", "4"] {
        let output = project.run(&["check", "--timings", "--jobs", jobs]);

        let text = stderr(&output);
        assert!(
            text.starts_with(
                "regula: --timings: stages, wall clock from the start of the run and time summed over every thread\nSTAGE "
            ),
            "{text}"
        );
        assert!(text.find("\nSTAGE ") < text.find("\nNORM "), "{text}");
        let rows = stage_rows(&text);
        assert_eq!(rows.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), STAGES, "{text}");
        for (name, fields) in &rows {
            let ran = ["config", "norm setup", "walk", "read", "parse", "declarations", "norms", "output", "whole run"];
            if ran.contains(&name.as_str()) {
                assert!(fields[..3].iter().all(|field| field.parse::<f64>().is_ok()), "{name}: {text}");
            }
        }
        let number = |row: &str, column: usize| {
            rows.iter().find(|(name, _)| name == row).and_then(|(_, fields)| fields[column].parse::<f64>().ok())
        };
        let whole = number("whole run", 1).unwrap_or(0.0);
        for name in ["read", "parse", "norms"] {
            assert!(number(name, 1).is_some_and(|to| to <= whole), "{name}: {text}");
        }
    }
}

#[test]
fn check_WithoutTimings_PrintsNoStagesOrNorms() {
    let project = Project::with_let_norm("timings-none", "");
    project.write("A.swift", "let a = 1\n");

    for format in ["text", "json"] {
        let output = project.run(&["check", "--format", format]);

        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stderr(&output), "");
    }
}

#[test]
fn check_WithTimingsAndJson_KeepsTheTablesOnStandardError() {
    let project = Project::with_let_norm("timings-json", "");
    project.write("A.swift", "var a = 1\n");

    let plain = project.run(&["check", "--format", "json"]);
    let timed = project.run(&["check", "--format", "json", "--timings"]);

    assert_eq!(stdout(&timed), stdout(&plain));
    assert!(stderr(&timed).starts_with("regula: --timings: stages,"), "{}", stderr(&timed));
    assert!(stderr(&timed).contains("\nNORM "), "{}", stderr(&timed));
}

#[test]
fn check_WithTimings_PrintsATableOnStandardErrorAndLeavesStandardOutputAlone() {
    let project = Project::with_let_norm("timings", "");
    project.write("A.swift", "var a = 1\nvar b = 2\n");
    project.write("B.swift", "var c = 3\n");

    let plain = project.run(&["check"]);
    let serial = project.run(&["check", "--timings", "--jobs", "1"]);
    let parallel = project.run(&["check", "--timings", "--jobs", "4"]);

    for timed in [&serial, &parallel] {
        assert_eq!(stdout(timed), stdout(&plain));
        assert_eq!(timed.status.code(), plain.status.code());
        let text = stderr(timed);
        assert!(
            text.contains(
                "\nregula: --timings: the 1 slowest of 1 norms that were on, time summed over every thread\n"
            ),
            "{text}"
        );
        assert!(text.contains("\nNORM         TIME (ms)  RELATIVE  FINDINGS\nprefer-let  "), "{text}");
        assert_eq!(timing_rows(&text), vec![("prefer-let".to_string(), "3".to_string())], "{text}");
    }
    assert_eq!(stderr(&plain), "");
}

#[test]
fn check_WithTimingsAll_CountsEveryNormThatIsOnInEveryRun() {
    let project = Project::new("timings-all-on");
    project.write("regula.toml", "");
    project.write("A.swift", "let a = 1\n");

    let counts: Vec<String> = (0..5)
        .map(|_| {
            let text = stderr(&project.run(&["check", "--timings=all", "--jobs", "1"]));
            text.lines().find(|line| line.contains(" slowest of ")).unwrap_or_default().to_string()
        })
        .collect();

    let on =
        stdout(&project.run(&["norms"])).lines().filter(|line| line.split_whitespace().nth(3) == Some("on")).count();
    assert!(counts.iter().all(|line| line == &counts[0]), "{counts:?}");
    assert!(counts[0].contains(&format!("the {on} slowest of {on} norms that were on")), "{counts:?} {on}");
}

#[test]
fn check_WithTimingsOfOne_ShowsOnlyTheSlowestOfTheNormsThatWereOn() {
    let project = Project::new("timings-one");
    project.write("regula.toml", "");
    project.write("A.swift", "print(1)\nlet a = b!\n");

    let one = project.run(&["check", "--only", "no-print,force-unwrapping", "--timings=1"]);
    let all = project.run(&["check", "--only", "no-print,force-unwrapping", "--timings=all"]);

    assert!(stderr(&one).contains("\nregula: --timings: the 1 slowest of 2 norms that were on"), "{}", stderr(&one));
    assert_eq!(timing_rows(&stderr(&one)).len(), 1, "{}", stderr(&one));
    let mut rows = timing_rows(&stderr(&all));
    rows.sort();
    assert_eq!(
        rows,
        vec![("force-unwrapping".to_string(), "1".to_string()), ("no-print".to_string(), "1".to_string())],
        "{}",
        stderr(&all)
    );
}

#[test]
fn fix_WithTimings_CountsTheFindingsOfEveryPass() {
    let project = Project::with_let_norm("timings-fix", "");
    project.write("A.swift", "var a = 1\n");

    let output = project.run(&["fix", "--timings"]);
    let piped = project.run_with_input(&["fix", "--stdin", "B.swift", "--timings"], "var b = 1\n");

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(project.read("A.swift"), "let a = 1\n");
    assert_eq!(timing_rows(&stderr(&output)), vec![("prefer-let".to_string(), "1".to_string())]);
    assert_eq!(stdout(&piped), "let b = 1\n");
    assert_eq!(timing_rows(&stderr(&piped)), vec![("prefer-let".to_string(), "1".to_string())], "{}", stderr(&piped));
}

macro_rules! refused_timings {
    ($($test:ident: $arguments:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let project = Project::with_let_norm(stringify!($test), "");

                let output = project.run($arguments);

                assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
            }
        )*
    };
}

macro_rules! refused_options {
    ($($test:ident: $arguments:expr => $message:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let project = Project::with_let_norm(stringify!($test), "");

                let output = project.run($arguments);

                assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
                assert_eq!(stderr(&output).lines().next(), Some(format!("regula: {}", $message).as_str()));
            }
        )*
    };
}

refused_options! {
    check_WithUnsafe_ExitsTwo: &["check", "--unsafe"] => "--unsafe works with fix",
    todo_WithStrict_ExitsTwo: &["todo", "--strict"] => "--strict works with check, fix, hook",
    norms_WithFailLevel_ExitsTwo: &["norms", "--fail-level", "warning"] => "--fail-level works with check, fix, hook",
    check_WithExcludeLimit_ExitsTwo: &["check", "--exclude-limit", "3"] => "--exclude-limit works with todo",
    fix_WithNoExcludeLimit_ExitsTwo: &["fix", "--no-exclude-limit"] => "--no-exclude-limit works with todo",
    check_WithReportUnusedTodoAndAPath_ExitsTwo: &["check", "--report-unused-todo", "A.swift"]
        => "--report-unused-todo needs every file of the project; it takes no PATH, no --changed and no --stdin",
    check_WithReportUnusedTodoAndChanged_ExitsTwo: &["check", "--report-unused-todo", "--changed"]
        => "--report-unused-todo needs every file of the project; it takes no PATH, no --changed and no --stdin",
    todo_WithAPath_ExitsTwo: &["todo", "A.swift"]
        => "todo rewrites the whole todo file from every file of the project; it takes no PATH",
    todo_WithChanged_ExitsTwo: &["todo", "--changed"] => "--changed works with check, fix",
}

refused_timings! {
    check_WithTimingsOfZero_ExitsTwo: &["check", "--timings=0"],
    check_WithTimingsOfAWord_ExitsTwo: &["check", "--timings=most"],
    check_WithTimingsOfNothing_ExitsTwo: &["check", "--timings="],
    todo_WithTimings_ExitsTwo: &["todo", "--timings"],
    norms_WithTimings_ExitsTwo: &["norms", "--timings"],
}
