#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

const SPIN: &str = "regula.norm { id = \"spin\", check = function(file) while true do end end, examples = { valid = { \"let a = 1\\n\" } } }\n";
const QUIET: &str =
    "regula.norm { id = \"quiet\", check = function(file) end, examples = { valid = { \"let a = 1\\n\" } } }\n";
const EAT: &str = "regula.norm { id = \"eat\", check = function(file) local t = {} while true do t[#t + 1] = ('x'):rep(100000) .. #t end end }\n";
const FINE: &str = "regula.norm { id = \"fine\", check = function(file) file:report { start = 0, finish = 0, message = \"seen\" } end, examples = { valid = { \"let a = 1\\n\" } } }\n";

impl Project {
    fn new(name: &str, config: &str, lua: &str, files: &[&str]) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", &format!("builtins = false\nlua = [\"norms.lua\"]\n{config}\n"));
        project.write("norms.lua", lua);
        for file in files {
            project.write(file, "let a = 1\n");
        }
        project
    }
}

fn balanced(text: &str) -> bool {
    ["{}", "[]"].iter().all(|pair| text.matches(&pair[..1]).count() == text.matches(&pair[1..]).count())
}

const TIME_LINE: &str = r#"{"path":"F0.swift","line":1,"column":1,"end_line":1,"end_column":1,"severity":"error","norm":"spin","message":"the norm spin was stopped: stopped after running longer than 0.3 s (lua_timeout)","fixable":false,"fatal":true,"limit":"lua_timeout","value":0.3,"unit":"s"}"#;

#[test]
fn check_WithJsonFormatAndAStoppedNorm_AddsAFatalLineAfterTheFindings() {
    let project = Project::new("json", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), &["F0.swift"]);

    let output = project.run(&["check", "--jobs", "1", "--format", "json"]);

    let lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("\"norm\":\"fine\""), "{}", lines[0]);
    assert_eq!(lines[1], TIME_LINE);
    assert_eq!(stderr(&output), "");
}

#[test]
fn check_WithJsonFormatAndSeveralFiles_ListsEachStopInPathOrderWhateverTheJobs() {
    let files = ["B.swift", "Sources/A.swift", "C.swift"];
    let project = Project::new("json-many", "lua_timeout = 0.3\nlua_max_memory = 0", SPIN, &files);

    let one = project.run(&["check", "--jobs", "1", "--format", "json"]);
    let many = project.run(&["check", "--jobs", "4", "--format", "json"]);

    let paths: Vec<String> = stdout(&one).lines().map(|line| line.split('"').nth(3).unwrap().to_string()).collect();
    assert_eq!(paths, ["B.swift", "C.swift", "Sources/A.swift"]);
    assert!(stdout(&one).lines().last().unwrap().contains("left out for the rest of this run after 3 stops"));
    let many_paths: Vec<String> =
        stdout(&many).lines().map(|line| line.split('"').nth(3).unwrap().to_string()).collect();
    assert_eq!(many_paths, paths);
}

#[test]
fn check_WithJsonFormatAndAMemoryHog_NamesTheMemoryLimitAndItsValue() {
    let project = Project::new("json-memory", "lua_max_memory = 16", EAT, &["F0.swift"]);

    let output = project.run(&["check", "--jobs", "1", "--format", "json"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(
        stdout(&output).trim_end(),
        r#"{"path":"F0.swift","line":1,"column":1,"end_line":1,"end_column":1,"severity":"error","norm":"eat","message":"the norm eat was stopped: stopped after using more than 16 MiB of memory (lua_max_memory)","fixable":false,"fatal":true,"limit":"lua_max_memory","value":16,"unit":"MiB"}"#
    );
}

#[test]
fn check_WithJsonFormatAndAFileThatIsAlsoUnreadable_ListsBothKindsOfFatalLine() {
    let project = Project::new("json-both", "lua_timeout = 0.3", SPIN, &["F0.swift"]);
    project.write("A.swift", "let b = = 2\n");

    let output = project.run(&["check", "--jobs", "1", "--format", "json"]);

    let text = stdout(&output);
    assert!(text.contains("\"message\":\"read with errors: 1 parse errors\""), "{text}");
    assert!(text.contains("\"limit\":\"lua_timeout\""), "{text}");
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn check_WithSarifFormatAndAStoppedNorm_AddsAToolExecutionNotification() {
    let project = Project::new("sarif", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), &["F0.swift"]);

    let output = project.run(&["check", "--jobs", "1", "--format", "sarif"]);

    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        text.contains(r#""toolExecutionNotifications":[{"level":"error","message":{"text":"the norm spin was stopped: stopped after running longer than 0.3 s (lua_timeout)"},"locations":[{"physicalLocation":{"artifactLocation":{"uri":"F0.swift","uriBaseId":"%SRCROOT%"},"region":{"startLine":1,"startColumn":1}}}],"descriptor":{"id":"lua-limit"},"properties":{"norm":"spin","limit":"lua_timeout"}}]"#),
        "{text}"
    );
    assert!(text.contains(r#""ruleId":"fine""#), "{text}");
    assert!(balanced(&text), "{text}");
    assert_eq!(stderr(&output), "");
}

#[test]
fn check_WithSarifFormatAndAnUnreadableFileAndAStop_ListsBothNotifications() {
    let project = Project::new("sarif-both", "lua_timeout = 0.3", SPIN, &["F0.swift"]);
    project.write("A.swift", "let b = = 2\n");

    let output = project.run(&["check", "--jobs", "1", "--format", "sarif"]);

    let text = stdout(&output);
    assert_eq!(text.matches("\"descriptor\":{\"id\":\"read-error\"}").count(), 1, "{text}");
    assert_eq!(text.matches("\"descriptor\":{\"id\":\"lua-limit\"}").count(), 2, "{text}");
    assert!(balanced(&text), "{text}");
}

#[test]
fn check_WithSarifFormatAndNoStop_WritesNoLimitNotification() {
    let project = Project::new("sarif-none", "lua_timeout = 0.3", FINE, &["F0.swift"]);

    let output = project.run(&["check", "--format", "sarif"]);

    assert!(!stdout(&output).contains("lua-limit"), "{}", stdout(&output));
    assert!(!stdout(&output).contains("invocations"), "{}", stdout(&output));
}

macro_rules! stop_formats {
    ($($test:ident: $format:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let format = $format;
                let project =
                    Project::new(stringify!($test), "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), &["F0.swift"]);

                let output = project.run(&["check", "--jobs", "1", "--format", format]);

                assert_eq!(output.status.code(), Some(1), "{format}: {}", stderr(&output));
                assert_eq!(
                    stderr(&output),
                    "regula: F0.swift: spin: stopped after running longer than 0.3 s (lua_timeout)\n",
                    "{format}"
                );
                assert!(!stdout(&output).contains("lua_timeout"), "{format}: {}", stdout(&output));
            }
        )*
    };
}

stop_formats! {
    check_WithTextFormat_KeepsTheStopOnStandardError: "text",
    check_WithXcodeFormat_KeepsTheStopOnStandardError: "xcode",
    check_WithGithubFormat_KeepsTheStopOnStandardError: "github",
    check_WithOffensesFormat_KeepsTheStopOnStandardError: "offenses",
}

#[test]
fn check_WithTextFormatAndAStop_CountsItAsAnError() {
    let project = Project::new("count", "lua_timeout = 0.3", SPIN, &["F0.swift", "F1.swift"]);

    let output = project.run(&["check", "--jobs", "1"]);

    assert_eq!(stdout(&output), "2 files, 2 errors, 0 warnings, 0 fixable\n");
}

#[test]
fn todo_WithAStoppedNorm_SaysSoOnStandardError() {
    let project = Project::new("todo", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), &["F0.swift"]);

    let output = project.run(&["todo", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("regula: F0.swift: spin: stopped after running longer than 0.3 s (lua_timeout)"),
        "{}",
        stderr(&output)
    );
    assert!(!stdout(&output).contains("lua_timeout"), "{}", stdout(&output));
}

#[test]
fn test_WithANormWhoseExampleStops_SaysSoAndFailsIt() {
    let project = Project::new("test", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), &[]);

    let output = project.run(&["test", "spin"]);

    assert!(
        stderr(&output).contains("regula: Example.swift: spin: stopped after running longer than 0.3 s (lua_timeout)"),
        "{}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("FAIL spin\n"), "{}", stdout(&output));
    assert!(
        stdout(&output).contains(
            "  an example of Example.swift was stopped: stopped after running longer than 0.3 s (lua_timeout)"
        ),
        "{}",
        stdout(&output)
    );
    assert_eq!(output.status.code(), Some(1), "{}", stdout(&output));
}

#[test]
fn test_WithNoStoppedNorm_PrintsNothingOnStandardError() {
    let project = Project::new("test-quiet", "lua_timeout = 0.3", QUIET, &[]);

    let output = project.run(&["test", "quiet"]);

    assert_eq!(stderr(&output), "");
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
}

#[test]
fn hook_WithAStoppedNorm_SaysSoOnStandardError() {
    let project = Project::new("hook", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), &["F0.swift"]);
    project.git(&["init", "--quiet"]);
    project.git(&["add", "F0.swift"]);

    let output = project.run(&["hook", "git", "pre-commit"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("spin: stopped after running longer than 0.3 s"), "{}", stderr(&output));
}

#[test]
fn fix_WithAStoppedNorm_KeepsTheStopOnStandardError() {
    let project = Project::new("fix", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), &["F0.swift"]);

    let output = project.run(&["fix", "--jobs", "1"]);
    let stdin = project.run_with_input(&["fix", "--stdin", "F0.swift"], "let a = 1\n");

    assert!(stderr(&output).contains("spin: stopped after running longer than 0.3 s"), "{}", stderr(&output));
    assert!(stderr(&stdin).contains("spin: stopped after running longer than 0.3 s"), "{}", stderr(&stdin));
    assert_eq!(stdout(&stdin), "let a = 1\n");
}
