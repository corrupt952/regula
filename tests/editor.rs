#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::process::Output;
use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str, config: &str) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", config);
        project
    }

    fn fix(&self, path: &str, input: &[u8]) -> Output {
        self.run_with_bytes(&["fix", "--stdin", path], input)
    }
}

const XCTEST: &str = "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n";
const ORDER: &str = "[norms.member-order]\nenabled = true\nenforced_style = \"sections\"\n";
const MISORDERED: &str = "struct LoaderTests {\n  private func helper() {}\n\n  @Test\n  func load() {}\n}\n";
const REORDERED: &str = "struct LoaderTests {\n  @Test\n  func load() {}\n\n  private func helper() {}\n}\n";
const RENAME: &str = "regula.norm { id = \"rename\", autocorrect = \"safe\", check = function(file)\n  local at = file.text:find(\"foo\", 1, true)\n  if at then file:report { start = at - 1, finish = at + 2, message = \"say bar\", fix = { start = at - 1, finish = at + 2, text = \"bar\" } } end\nend }\n";

#[test]
fn types_PrintsTheLuaDefinitionsWithoutAConfiguration() {
    let project = Project::new("types", "this is not toml");

    let output = project.run(&["types"]);
    let help = project.run(&["types", "--help"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).starts_with("---@meta\n"), "{}", stdout(&output));
    assert!(stdout(&output).contains("function regula.norm("));
    assert!(stdout(&output).contains("---@class regula.File"));
    assert_eq!(stderr(&output), "");
    assert!(stdout(&help).starts_with("Usage: regula types"), "{}", stdout(&help));
}

#[test]
fn fix_WithStdin_PrintsTheFixedSourceAndWritesNoFile() {
    let project = Project::new("basic", "");

    let output = project.fix("A.swift", b"fileprivate let a = 1\n");

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "private let a = 1\n");
    assert!(
        stderr(&output).contains("1 files, 1 changed by 1 fixes; 0 errors, 0 warnings left"),
        "{}",
        stderr(&output)
    );
    assert!(!project.root.join("A.swift").exists());
}

#[test]
fn fix_WithStdinAndNothingToFix_PrintsTheSourceUnchanged() {
    let project = Project::new("nothing", "");

    let output = project.fix("A.swift", b"let a = 1\n");

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "let a = 1\n");
    assert!(stderr(&output).contains("0 changed by 0 fixes"), "{}", stderr(&output));
}

#[test]
fn fix_WithEmptyStdin_PrintsNothingAndExitsZero() {
    let project = Project::new("empty", "");

    let output = project.fix("A.swift", b"");

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(output.stdout, b"");
}

#[test]
fn fix_WithStdinThatDoesNotEndInANewline_KeepsItThatWay() {
    let project = Project::new("no-newline", "");

    let output = project.fix("A.swift", b"fileprivate let a = 1");

    assert_eq!(output.stdout, b"private let a = 1");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn fix_WithStdinInCrlf_KeepsTheLineEndings() {
    let project = Project::new("crlf", "");

    let output = project.fix("A.swift", b"fileprivate let a = 1\r\nlet b = 2\r\n");

    assert_eq!(output.stdout, b"private let a = 1\r\nlet b = 2\r\n");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn fix_WithStdinStartingWithAUtf8Bom_KeepsTheBom() {
    let project = Project::new("bom", "");

    let output = project.fix("A.swift", b"\xef\xbb\xbffileprivate let a = 1\n");

    assert_eq!(output.stdout, b"\xef\xbb\xbfprivate let a = 1\n");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn fix_WithStdinAndUnsafe_AppliesAnUnsafeFixOnlyWhenAsked() {
    let project = Project::new("unsafe", ORDER);

    let safe = project.fix("LoaderTests.swift", MISORDERED.as_bytes());
    let unsafe_fix =
        project.run_with_bytes(&["fix", "--stdin", "LoaderTests.swift", "--unsafe"], MISORDERED.as_bytes());

    assert_eq!(stdout(&safe), MISORDERED);
    assert_eq!(stdout(&unsafe_fix), REORDERED);
    assert_eq!(unsafe_fix.status.code(), Some(0), "{}", stderr(&unsafe_fix));
}

#[test]
fn fix_WithStdinAndAFindingLeft_PrintsTheSourceAndReportsTheFindingOnStandardError() {
    let project = Project::new("left", XCTEST);

    let output = project.fix("A.swift", b"fileprivate let a = 1\nimport XCTest\n");

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stdout(&output), "private let a = 1\nimport XCTest\n");
    assert!(stderr(&output).contains("A.swift:2:1: error[tests-no-xctest]"), "{}", stderr(&output));
    assert!(stderr(&output).contains("1 changed by 1 fixes; 1 errors, 0 warnings left"), "{}", stderr(&output));
}

#[test]
fn fix_WithStdinAndWarningsLeft_ExitsZeroUnlessStrict() {
    let project = Project::new("strict", "[norms.tests-no-xctest]\nenabled = true\nseverity = \"warning\"\n");

    let lenient = project.fix("A.swift", b"import XCTest\n");
    let strict = project.run_with_bytes(&["fix", "--stdin", "A.swift", "--strict"], b"import XCTest\n");

    assert_eq!(lenient.status.code(), Some(0), "{}", stderr(&lenient));
    assert_eq!(strict.status.code(), Some(1), "{}", stderr(&strict));
    assert_eq!(stdout(&strict), "import XCTest\n");
}

#[test]
fn fix_WithStdinAndMaxPerNorm_HoldsBackTheExtraFindings() {
    let project = Project::new("max", "");
    let source = b"let a = try! f()\nlet b = try! g()\n";

    let output = project.run_with_bytes(&["fix", "--stdin", "A.swift", "--max-per-norm", "1"], source);

    assert_eq!(output.stdout, source);
    assert_eq!(stderr(&output).matches("[no-force-try]").count(), 1, "{}", stderr(&output));
    assert!(stderr(&output).contains("no-force-try 1"), "{}", stderr(&output));
}

#[test]
fn fix_WithStdinAndDiff_PrintsTheDiffAndExitsOneWhenSomethingWouldChange() {
    let project = Project::new("diff", "");

    let changed = project.run_with_bytes(&["fix", "--stdin", "A.swift", "--diff"], b"fileprivate let a = 1\n");
    let same = project.run_with_bytes(&["fix", "--stdin", "A.swift", "--diff"], b"let a = 1\n");

    assert_eq!(changed.status.code(), Some(1), "{}", stderr(&changed));
    assert_eq!(
        stdout(&changed),
        "--- a/A.swift\n+++ b/A.swift\n@@ -1 +1 @@\n-fileprivate let a = 1\n+private let a = 1\n"
    );
    assert!(stderr(&changed).contains("1 would change by 1 fixes"), "{}", stderr(&changed));
    assert_eq!(same.status.code(), Some(0), "{}", stderr(&same));
    assert_eq!(stdout(&same), "");
}

#[test]
fn fix_WithStdinAtAnExcludedPath_PrintsTheSourceUnchanged() {
    let project = Project::new("excluded", "exclude = [\"Generated/**\"]\n");

    let output = project.fix("Generated/A.swift", b"fileprivate let a = 1\n");

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "fileprivate let a = 1\n");
}

#[test]
fn fix_WithStdinAndDiffAtAPathLeftOut_PrintsAnEmptyDiff() {
    let project = Project::new("excluded-diff", "exclude = [\"Generated/**\"]\ngenerated = [\"@generated\"]\n");

    let excluded =
        project.run_with_bytes(&["fix", "--diff", "--stdin", "Generated/A.swift"], b"fileprivate let a = 1\n");
    let generated =
        project.run_with_bytes(&["fix", "--diff", "--stdin", "B.swift"], b"// @generated\nfileprivate let a = 1\n");

    assert_eq!(excluded.status.code(), Some(0), "{}", stderr(&excluded));
    assert_eq!(stdout(&excluded), "");
    assert_eq!(generated.status.code(), Some(0), "{}", stderr(&generated));
    assert_eq!(stdout(&generated), "");
}

#[test]
fn fix_WithStdinAtAPathNotIncluded_PrintsTheSourceUnchanged() {
    let project = Project::new("not-included", "include = [\"Sources/**/*.swift\"]\n");

    let outside = project.fix("Other/A.swift", b"fileprivate let a = 1\n");
    let inside = project.fix("Sources/A.swift", b"fileprivate let a = 1\n");

    assert_eq!(stdout(&outside), "fileprivate let a = 1\n");
    assert_eq!(stdout(&inside), "private let a = 1\n");
}

#[test]
fn fix_WithStdinAtAPathOutsideTheRoot_ExitsTwoAndPrintsNothing() {
    let project = Project::new("outside", "");

    let output = project.fix("../Outside.swift", b"fileprivate let a = 1\n");

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert_eq!(output.stdout, b"");
    assert!(stderr(&output).contains("the path is outside the root"), "{}", stderr(&output));
}

#[test]
fn fix_WithStdinAGeneratedFile_PrintsItUnchanged() {
    let project = Project::new("generated", "generated = [\"Generated using SwiftGen\"]\n");
    let source = "// Generated using SwiftGen\nfileprivate let a = 1\n";

    let skipped = project.fix("A.swift", source.as_bytes());
    project.write("regula.toml", "");
    let checked = project.fix("A.swift", source.as_bytes());

    assert_eq!(stdout(&skipped), source);
    assert_eq!(stdout(&checked), "// Generated using SwiftGen\nprivate let a = 1\n");
}

#[test]
fn fix_WithStdinThatDoesNotParse_PrintsItUnchangedAndExitsOne() {
    let project = Project::new("unparsable", "");

    let output = project.fix("A.swift", b"fileprivate let a = = 2\n");

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stdout(&output), "fileprivate let a = = 2\n");
    assert!(
        stderr(&output).contains("regula: A.swift: not fixed, the file does not read cleanly"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("1 errors"), "{}", stderr(&output));
}

#[test]
fn fix_WithStdinThatIsNotUtf8_PrintsTheBytesUnchangedAndExitsOne() {
    let project = Project::new("not-utf8", "");
    let latin1: &[u8] = b"fileprivate let a = \"caf\xe9\"\n";
    let utf16: &[u8] = b"\xff\xfef\x00i\x00l\x00e\x00";

    let latin = project.fix("A.swift", latin1);
    let wide = project.fix("A.swift", utf16);

    assert_eq!(latin.status.code(), Some(1), "{}", stderr(&latin));
    assert_eq!(latin.stdout, latin1);
    assert!(
        stderr(&latin)
            .contains("regula: A.swift: read with errors, so it will not be fixed: the file is not valid UTF-8"),
        "{}",
        stderr(&latin)
    );
    assert_eq!(wide.status.code(), Some(1), "{}", stderr(&wide));
    assert_eq!(wide.stdout, utf16);
    assert!(stderr(&wide).contains("the file is UTF-16, not UTF-8"), "{}", stderr(&wide));
}

#[test]
fn fix_WithStdinAndALuaNormWithAFix_AppliesIt() {
    let project = Project::new("lua", "lua = [\"norms/rename.lua\"]\n[norms.rename]\nenabled = true\n");
    project.write("norms/rename.lua", RENAME);

    let output = project.fix("A.swift", b"let foo = 1\nlet food = 2\n");

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "let bar = 1\nlet bard = 2\n");
}

#[test]
fn fix_WithStdinAndJobs_GivesTheSameOutput() {
    let project = Project::new("jobs", "");
    let source = b"fileprivate let a = 1\nfileprivate let b = 2\n";

    let one = project.run_with_bytes(&["fix", "--stdin", "A.swift", "--jobs", "1"], source);
    let many = project.run_with_bytes(&["fix", "--stdin", "A.swift", "--jobs", "8"], source);

    assert_eq!(one.stdout, many.stdout);
    assert_eq!(one.stdout, b"private let a = 1\nprivate let b = 2\n");
    assert_eq!(one.status.code(), many.status.code());
}

#[test]
fn fix_WithStdinAndAPathArgument_ExitsTwo() {
    let project = Project::new("with-path", "");

    let path = project.run_with_bytes(&["fix", "--stdin", "A.swift", "B.swift"], b"let a = 1\n");
    let changed = project.run_with_bytes(&["fix", "--stdin", "A.swift", "--changed"], b"let a = 1\n");

    assert_eq!(path.status.code(), Some(2), "{}", stderr(&path));
    assert_eq!(changed.status.code(), Some(2), "{}", stderr(&changed));
    assert!(stderr(&path).contains("--stdin works on the source it reads"), "{}", stderr(&path));
}

#[test]
fn fix_WithStdinOnACommandThatCannotTakeIt_ExitsTwo() {
    let project = Project::new("wrong-command", "");

    let todo = project.run_with_bytes(&["todo", "--stdin", "A.swift"], b"let a = 1\n");

    assert_eq!(todo.status.code(), Some(2), "{}", stderr(&todo));
    assert!(stderr(&todo).contains("--stdin works with check, fix"), "{}", stderr(&todo));
}

#[test]
fn fix_WithStdinAndAnEditorsFixedOutput_IsStableWhenRunAgain() {
    let project = Project::new("stable", ORDER);

    let first = project.run_with_bytes(&["fix", "--stdin", "LoaderTests.swift", "--unsafe"], MISORDERED.as_bytes());
    let second = project.run_with_bytes(&["fix", "--stdin", "LoaderTests.swift", "--unsafe"], &first.stdout);

    assert_eq!(second.stdout, first.stdout);
    assert!(stderr(&second).contains("0 changed by 0 fixes"), "{}", stderr(&second));
}
