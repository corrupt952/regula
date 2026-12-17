#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n");
        project
    }
}

const LATIN1: &[u8] = b"let a = \"caf\xe9\"\n";
const UTF16_LE: &[u8] = b"\xff\xfei\x00m\x00p\x00o\x00r\x00t\x00";
const UTF16_BE: &[u8] = b"\xfe\xff\x00i\x00m\x00p\x00o\x00r\x00t";
const XCTEST: &[u8] = b"import XCTest\n";

const LATIN1_NOTE: &str = "regula: Latin.swift: read with errors, so it will not be fixed: the file is not valid UTF-8; the first invalid byte is at offset 12";

#[test]
fn check_WithAFileThatIsNotUtf8_ReportsItAndChecksTheOthers() {
    let project = Project::new("check");
    project.write_bytes("Latin.swift", LATIN1);
    project.write_bytes("Good.swift", XCTEST);
    project.write_bytes("Sources/Deep/Other.swift", XCTEST);

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stderr(&output).trim_end(), LATIN1_NOTE);
    assert!(stdout(&output).contains("Good.swift:1:1: error[tests-no-xctest]"), "{}", stdout(&output));
    assert!(stdout(&output).contains("Sources/Deep/Other.swift:1:1: error[tests-no-xctest]"), "{}", stdout(&output));
    assert!(stdout(&output).contains("3 files, 3 errors, 0 warnings, 0 fixable"), "{}", stdout(&output));
    assert!(!stdout(&output).contains('\u{fffd}') && !stderr(&output).contains('\u{fffd}'));
}

#[test]
fn check_WithOnlyAFileThatIsNotUtf8_ExitsOneAndCountsOneError() {
    let project = Project::new("only");
    project.write_bytes("Sources/Latin.swift", LATIN1);

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("regula: Sources/Latin.swift: read with errors"), "{}", stderr(&output));
    assert!(stdout(&output).contains("1 files, 1 errors, 0 warnings, 0 fixable"), "{}", stdout(&output));
}

#[test]
fn check_WithAFileThatIsNotUtf8AndStrict_ExitsOne() {
    let project = Project::new("fail-on");
    project.write_bytes("Latin.swift", LATIN1);

    let output = project.run(&["check", "--strict"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
}

#[test]
fn check_WithUtf16Files_ReportsThemAsNotUtf8() {
    let project = Project::new("utf16");
    project.write_bytes("Little.swift", UTF16_LE);
    project.write_bytes("Big.swift", UTF16_BE);

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output)
            .contains("regula: Little.swift: read with errors, so it will not be fixed: the file is UTF-16, not UTF-8"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("regula: Big.swift: read with errors"), "{}", stderr(&output));
    assert!(stdout(&output).contains("2 files, 2 errors"), "{}", stdout(&output));
}

#[test]
fn check_WithAUtf8Bom_ReadsTheFile() {
    let project = Project::new("bom");
    project.write_bytes("Bom.swift", b"\xef\xbb\xbflet a = 1\n");
    project.write_bytes("BomBad.swift", b"\xef\xbb\xbfimport XCTest\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    assert!(stdout(&output).contains("BomBad.swift:1:1: error[tests-no-xctest]"), "{}", stdout(&output));
    assert!(stdout(&output).contains("2 files, 1 errors"), "{}", stdout(&output));
}

#[test]
fn check_WithJsonFormatAndAFileThatIsNotUtf8_AddsAFatalLineLikeAnUnreadableFile() {
    let project = Project::new("json");
    project.write_bytes("Latin.swift", LATIN1);
    project.write_bytes("Good.swift", XCTEST);

    let output = project.run(&["check", "--format", "json", "--jobs", "1"]);

    let lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1].replace("Good", "Latin"), lines[1], "the fatal line comes first in path order: {lines:?}");
    assert_eq!(
        lines[0],
        r#"{"path":"Good.swift","line":1,"column":1,"end_line":1,"end_column":14,"severity":"error","norm":"tests-no-xctest","message":"Import `Testing` instead of `XCTest`.","fixable":false,"url":"https://corrupt952.github.io/regula/#norm-tests-no-xctest"}"#
    );
    assert_eq!(
        lines[1],
        r#"{"path":"Latin.swift","line":1,"column":1,"end_line":1,"end_column":1,"severity":"error","norm":null,"message":"read with errors: the file is not valid UTF-8; the first invalid byte is at offset 12","fixable":false,"fatal":true}"#
    );
    assert_eq!(stderr(&output), "");
}

#[test]
fn check_WithSarifFormatAndAFileThatIsNotUtf8_ReportsAToolExecutionNotification() {
    let project = Project::new("sarif");
    project.write_bytes("Latin.swift", LATIN1);

    let output = project.run(&["check", "--format", "sarif"]);

    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        text.contains(r#""toolExecutionNotifications":[{"level":"error","message":{"text":"read with errors: the file is not valid UTF-8; the first invalid byte is at offset 12"},"locations":[{"physicalLocation":{"artifactLocation":{"uri":"Latin.swift","uriBaseId":"%SRCROOT%"},"region":{"startLine":1,"startColumn":1}}}],"descriptor":{"id":"read-error"}}]"#),
        "{text}"
    );
    assert!(text.contains(r#""results":[]"#), "{text}");
}

macro_rules! latin1_formats {
    ($($test:ident: $format:expr => $shown:expr, $hidden:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let format = $format;
                let project = Project::new(stringify!($test));
                project.write_bytes("Latin.swift", LATIN1);
                project.write_bytes("Good.swift", XCTEST);

                let output = project.run(&["check", "--format", format]);

                assert_eq!(output.status.code(), Some(1), "{format}: {}", stderr(&output));
                assert_eq!(stderr(&output).trim_end(), LATIN1_NOTE, "{format}");
                assert!(stdout(&output).contains($shown), "{format}: {}", stdout(&output));
                assert!(!stdout(&output).contains($hidden), "{format}: {}", stdout(&output));
            }
        )*
    };
}

latin1_formats! {
    check_WithTextFormat_NotesTheFileOnStandardError: "text" => "Good.swift:1:1: error[tests-no-xctest]", "Latin.swift",
    check_WithXcodeFormat_NotesTheFileOnStandardError: "xcode" => "Good.swift:1:1: error:", "Latin.swift",
    check_WithGithubFormat_NotesTheFileOnStandardError: "github" => "file=Good.swift,line=1", "Latin.swift",
    check_WithOffensesFormat_NotesTheFileOnStandardError: "offenses" => "1  tests-no-xctest\n", "Latin.swift",
    check_WithSarifFormat_NotesTheFileOnStandardError: "sarif" => "\"uri\":\"Latin.swift\"", "\"ruleId\":\"read-error\"",
}

#[test]
fn check_WithAFileNamedOnTheCommandLineThatIsNotUtf8_ExitsOne() {
    let project = Project::new("named");
    project.write_bytes("Latin.swift", LATIN1);
    project.write_bytes("Good.swift", XCTEST);

    let output = project.run(&["check", "Latin.swift", "Good.swift"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stderr(&output).trim_end(), LATIN1_NOTE);
    assert!(stdout(&output).contains("Good.swift:1:1"), "{}", stdout(&output));
}

#[test]
fn check_WithStdinThatIsNotUtf8_ReportsTheFileAndExitsOne() {
    let project = Project::new("stdin");

    let latin = project.run_with_bytes(&["check", "--stdin", "Latin.swift"], LATIN1);
    let wide = project.run_with_bytes(&["check", "--stdin", "Wide.swift", "--format", "json"], UTF16_LE);
    let good = project.run_with_bytes(&["check", "--stdin", "Good.swift"], b"let a = 1\n");
    let bom = project.run_with_bytes(&["check", "--stdin", "Bom.swift"], b"\xef\xbb\xbflet a = 1\n");

    assert_eq!(latin.status.code(), Some(1), "{}", stderr(&latin));
    assert_eq!(stderr(&latin).trim_end(), LATIN1_NOTE);
    assert!(stdout(&latin).contains("1 files, 1 errors"), "{}", stdout(&latin));
    assert_eq!(wide.status.code(), Some(1), "{}", stderr(&wide));
    assert!(
        stdout(&wide)
            .contains(r#""message":"read with errors: the file is UTF-16, not UTF-8","fixable":false,"fatal":true"#),
        "{}",
        stdout(&wide)
    );
    assert_eq!(good.status.code(), Some(0), "{}", stderr(&good));
    assert_eq!(bom.status.code(), Some(0), "{}", stderr(&bom));
}

#[test]
fn fix_WithAFileThatIsNotUtf8_LeavesItUntouchedAndFixesTheOthers() {
    let project = Project::new("fix");
    project.write_bytes("Latin.swift", b"fileprivate let a = \"caf\xe9\"\n");
    project.write_bytes("Wide.swift", UTF16_LE);
    project.write_bytes("Good.swift", b"fileprivate let a = 1\n");

    let output = project.run(&["fix"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(project.read_bytes("Latin.swift"), b"fileprivate let a = \"caf\xe9\"\n");
    assert_eq!(project.read_bytes("Wide.swift"), UTF16_LE);
    assert_eq!(project.read_bytes("Good.swift"), b"private let a = 1\n");
    assert!(
        stderr(&output)
            .contains("regula: Latin.swift: read with errors, so it will not be fixed: the file is not valid UTF-8"),
        "{}",
        stderr(&output)
    );
    assert!(
        stdout(&output).contains("3 files, 1 changed by 1 fixes; 2 errors, 0 warnings left"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn fix_WithDiffAndAFileThatIsNotUtf8_PrintsNoPatchForIt() {
    let project = Project::new("fix-diff");
    project.write_bytes("Latin.swift", b"fileprivate let a = \"caf\xe9\"\n");
    project.write_bytes("Good.swift", b"fileprivate let a = 1\n");

    let output = project.run(&["fix", "--diff"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).contains("Good.swift"), "{}", stdout(&output));
    assert!(!stdout(&output).contains("Latin.swift"), "{}", stdout(&output));
    assert_eq!(project.read_bytes("Latin.swift"), b"fileprivate let a = \"caf\xe9\"\n");
}

#[test]
fn todo_WithAFileThatIsNotUtf8_LeavesItOutAndRecordsTheOthers() {
    let project = Project::new("todo");
    project.write_bytes("Latin.swift", LATIN1);
    project.write_bytes("Good.swift", XCTEST);

    let output = project.run(&["todo"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("Latin.swift"), "{}", stderr(&output));
    assert!(String::from_utf8_lossy(&project.read_bytes("regula.todo.toml")).contains("Good.swift"));
}
