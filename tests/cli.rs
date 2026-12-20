#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::process::{Command, Output};
use support::{Project, finish, isolated, running_as_root, stderr, stdout};

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }
}

const SUPPRESSION_NORMS: &str = "[norms.redundant-suppression]\nenabled = true\n\n[norms.redundant-enable]\nenabled = true\n\n[norms.missing-enable]\nenabled = true\n\n[norms.unknown-norm-in-suppression]\nenabled = true\n";

#[test]
fn help_ForACommand_PrintsThatCommandsUsage() {
    let project = Project::new("help");

    let flag = project.run(&["check", "--help"]);
    let short = project.run(&["fix", "-h"]);
    let word = project.run(&["help", "todo"]);
    let hook = project.run(&["hook", "git", "pre-commit", "--help"]);
    let unknown = project.run(&["bogus", "--help"]);

    assert_eq!(flag.status.code(), Some(0));
    assert!(stdout(&flag).starts_with("Usage: regula check "), "{}", stdout(&flag));
    assert!(stdout(&flag).contains("--config FILE"));
    assert!(stdout(&short).starts_with("Usage: regula fix "));
    assert!(stdout(&word).starts_with("Usage: regula todo "));
    assert!(stdout(&hook).starts_with("Usage: regula hook git pre-commit"));
    assert_eq!(unknown.status.code(), Some(2));
}

macro_rules! help_commands {
    ($($test:ident: $command:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let command = $command;
                let project = Project::new(stringify!($test));

                let output = project.run(&["--help"]);

                assert_eq!(output.status.code(), Some(0));
                assert!(stdout(&output).contains(&format!("  regula {command}")), "{command}");
            }
        )*
    };
}

help_commands! {
    help_WithoutACommand_PrintsCheck: "check",
    help_WithoutACommand_PrintsFix: "fix",
    help_WithoutACommand_PrintsTodo: "todo",
    help_WithoutACommand_PrintsNorms: "norms",
    help_WithoutACommand_PrintsTest: "test",
    help_WithoutACommand_PrintsHookGitPreCommit: "hook git pre-commit",
}

#[test]
fn check_WithAnErrorFinding_ExitsOne() {
    let project = Project::new("error");
    project.write("regula.toml", "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n");
    project.write("Sources/LoaderTests.swift", "import XCTest\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("Sources/LoaderTests.swift:1:1: error[tests-no-xctest]"));
}

#[test]
fn check_WithOnlyWarnings_ExitsZeroUnlessStrict() {
    let project = Project::new("warning");
    project.write("regula.toml", "[norms.protocol-suffix]\nenabled = true\n");
    project.write("Loader.swift", "protocol Loader {}\n");

    let relaxed = project.run(&["check"]);
    let strict = project.run(&["check", "--strict"]);

    assert_eq!(relaxed.status.code(), Some(0));
    assert_eq!(strict.status.code(), Some(1));
}

#[test]
fn check_WithSuppressionComment_SkipsTheLine() {
    let project = Project::new("suppress");
    project.write("regula.toml", "[norms.protocol-suffix]\nenabled = true\n");
    project.write("Loader.swift", "// regula:disable-next-line protocol-suffix\nprotocol Loader {}\n");

    let output = project.run(&["check", "--strict"]);

    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
}

#[test]
fn check_WithDisableEnableRange_SkipsOnlyTheLinesBetween() {
    let project = Project::new("range");
    project.write("regula.toml", "builtins = false\n\n[norms.protocol-suffix]\nenabled = true\n");
    project.write(
        "Loader.swift",
        "// regula:disable protocol-suffix\nprotocol Loader {}\nprotocol Saver {}\n// regula:enable protocol-suffix\nprotocol Reader {}\n",
    );

    let output = project.run(&["check"]);

    let text = stdout(&output);
    assert!(!text.contains("Loader.swift:2:"), "{text}");
    assert!(!text.contains("Loader.swift:3:"), "{text}");
    assert!(text.contains("Loader.swift:5:10: warning[protocol-suffix]"), "{text}");
}

#[test]
fn check_WithOnlyAndExcept_RunsTheChosenNorms() {
    let project = Project::new("only");
    project
        .write("regula.toml", "[norms.protocol-suffix]\nenabled = true\n\n[norms.tests-no-xctest]\nenabled = true\n");
    project.write("Sources/LoaderTests.swift", "import XCTest\n\nprotocol Loader {}\n");

    let only = project.run(&["check", "--only", "protocol-suffix"]);
    let except = project.run(&["check", "--except", "tests-no-xctest,protocol-suffix"]);
    let unknown = project.run(&["check", "--only", "no-such-norm"]);

    let only_text = stdout(&only);
    assert!(only_text.contains("[protocol-suffix]") && !only_text.contains("[tests-no-xctest]"), "{only_text}");
    let except_text = stdout(&except);
    assert!(!except_text.contains("[protocol-suffix]") && !except_text.contains("[tests-no-xctest]"), "{except_text}");
    assert_eq!(unknown.status.code(), Some(2));
}

#[test]
fn check_WithFailLevelWarning_ExitsOneOnAWarning() {
    let project = Project::new("fail-level");
    project.write("regula.toml", "[norms.protocol-suffix]\nenabled = true\n");
    project.write("Loader.swift", "protocol Loader {}\n");

    let error_level = project.run(&["check", "--fail-level", "error"]);
    let warning_level = project.run(&["check", "--fail-level", "warning"]);

    assert_eq!(error_level.status.code(), Some(0));
    assert_eq!(warning_level.status.code(), Some(1));
}

#[test]
fn check_WithXcodeAndGithubFormats_PrintsTheirLines() {
    let project = Project::new("formats");
    project.write("regula.toml", "builtins = false\n\n[norms.protocol-suffix]\nenabled = true\n");
    project.write("Loader.swift", "protocol Loader {}\n");

    let xcode = stdout(&project.run(&["check", "--format", "xcode"]));
    let github = stdout(&project.run(&["check", "--format", "github"]));

    let absolute = std::fs::canonicalize(project.root.join("Loader.swift")).unwrap();
    assert!(xcode.starts_with(&format!("{}:1:10: warning: ", absolute.display())), "{xcode}");
    assert!(xcode.trim_end().ends_with("(protocol-suffix)"), "{xcode}");
    assert!(
        github.starts_with(
            "::warning file=Loader.swift,line=1,col=10,endLine=1,endColumn=16,title=regula protocol-suffix::"
        ),
        "{github}"
    );
}

#[test]
fn check_WithJsonFormat_PrintsOneObjectPerFinding() {
    let project = Project::new("json");
    project.write("regula.toml", "builtins = false\n\n[norms.protocol-suffix]\nenabled = true\n");
    project.write("Loader.swift", "protocol Loader {}\nprotocol Saver {}\n");

    let output = project.run(&["check", "--format", "json"]);

    let lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("{\"path\":\"Loader.swift\",\"line\":1,\"column\":10,"));
    assert!(lines[0].contains("\"norm\":\"protocol-suffix\""));
}

#[test]
fn fix_WithSafeAndUnsafeFixes_AppliesUnsafeOnlyWhenAsked() {
    let project = Project::new("fix");
    project.write(
        "regula.toml",
        "builtins = true\n\n[norms.member-order]\nenabled = true\nenforced_style = \"sections\"\n",
    );
    let source = "struct LoaderTests {\n  private func helper() {}\n\n  @Test\n  func testLoad_WhenEmpty_ReturnsNothing() {}\n}\n";
    project.write("LoaderTests.swift", source);

    project.run(&["fix"]);
    let after_safe = project.read("LoaderTests.swift");
    project.run(&["fix", "--unsafe"]);
    let after_unsafe = project.read("LoaderTests.swift");

    assert_eq!(after_safe, source);
    assert_eq!(
        after_unsafe,
        "struct LoaderTests {\n  @Test\n  func load_WhenEmpty_ReturnsNothing() {}\n\n  private func helper() {}\n}\n"
    );
}

#[cfg(unix)]
#[test]
fn fix_WithAFileItCannotWrite_FixesTheOthersAndExitsOne() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let project = Project::new("unwritable");
    project.write("regula.toml", "");
    for path in ["Sources/a/A.swift", "Sources/b/B.swift", "Sources/C.swift", "Sources/c/D.swift"] {
        project.write(path, "fileprivate let x = 1\n");
    }
    let locked = project.root.join("Sources/b/B.swift");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o444)).unwrap();

    let output = project.run(&["fix", "--only", "fileprivate-at-file-scope"]);

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(project.read("Sources/a/A.swift"), "private let x = 1\n");
    assert_eq!(project.read("Sources/C.swift"), "private let x = 1\n");
    assert_eq!(project.read("Sources/c/D.swift"), "private let x = 1\n");
    assert_eq!(project.read("Sources/b/B.swift"), "fileprivate let x = 1\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Sources/b/B.swift: not fixed:"));
    assert!(
        stdout(&output).contains("Sources/b/B.swift:1:1: warning[fileprivate-at-file-scope]"),
        "{}",
        stdout(&output)
    );
    assert!(stdout(&output).contains("4 files, 3 changed by 3 fixes; 1 errors, 1 warnings"), "{}", stdout(&output));
}

#[cfg(unix)]
#[test]
fn check_WithAFileItCannotRead_ChecksTheOthersAndExitsOne() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let project = Project::new("unreadable-file");
    project.write("regula.toml", "");
    project.write("A.swift", "fileprivate let x = 1\n");
    project.write("B.swift", "fileprivate let y = 1\n");
    let locked = project.root.join("A.swift");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let output = project.run(&["check", "--only", "fileprivate-at-file-scope"]);

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stderr).contains("A.swift: read with errors"));
    assert!(stdout(&output).contains("B.swift:1:1: warning[fileprivate-at-file-scope]"), "{}", stdout(&output));
}

#[cfg(unix)]
#[test]
fn fix_WithAWritableFileInADirectoryItCannotWrite_FixesItInPlace() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::new("locked-directory");
    project.write("regula.toml", "");
    project.write("Sources/b/B.swift", "fileprivate let x = 1\n");
    let directory = project.root.join("Sources/b");
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o555)).unwrap();

    let output = project.run(&["fix", "--only", "fileprivate-at-file-scope"]);

    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(project.read("Sources/b/B.swift"), "private let x = 1\n");
}

#[test]
fn check_WithTaskSleepNanoseconds_ReportsOnlyWhereSleepForIsAvailable() {
    let found = |platforms: &str| {
        let project = Project::new(&format!("sleep-{}", platforms.len()));
        project.write("regula.toml", "");
        project.write(
            "Package.swift",
            &format!(
                "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", platforms: [{platforms}], targets: [.target(name: \"App\")])\n"
            ),
        );
        project.write("Sources/App/T.swift", "func f() async throws { try await Task.sleep(nanoseconds: 1) }\n");
        stdout(&project.run(&["check", "--only", "task-sleep-nanoseconds"]))
    };

    assert!(found(".iOS(.v15), .macOS(.v13)").starts_with("2 files, 0 errors, 0 warnings"));
    assert!(found(".iOS(.v16), .macOS(.v13)").contains("warning[task-sleep-nanoseconds]"));
}

#[test]
fn check_WithShorthandOptionalBinding_ReportsOnlyWhereTheToolsVersionHasIt() {
    let found = |tools: &str, config: &str, nested: &str| {
        let project = Project::new(&format!("shorthand-{tools}-{}-{}", config.len(), nested.len()));
        project.write("regula.toml", config);
        project.write(
            &format!("{nested}Package.swift"),
            &format!(
                "// swift-tools-version:{tools}\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.target(name: \"App\")])\n"
            ),
        );
        project.write(
            &format!("{nested}Sources/App/A.swift"),
            "func f(x: Int?) -> Int {\n  if let x = x { return x }\n  return 0\n}\n",
        );
        stdout(&project.run(&["check", "--only", "shorthand-optional-binding"]))
    };
    let sources_only = "include = [\"**/Sources/**/*.swift\"]\n";

    assert!(!found("5.5", "", "").contains("[shorthand-optional-binding]"), "{}", found("5.5", "", ""));
    assert!(found("5.9", "", "").contains("warning[shorthand-optional-binding]"), "{}", found("5.9", "", ""));
    assert!(!found("5.5", sources_only, "").contains("[shorthand"), "{}", found("5.5", sources_only, ""));
    assert!(!found("5.5", sources_only, "Pkg/").contains("[shorthand"), "{}", found("5.5", sources_only, "Pkg/"));
    assert!(found("5.9", sources_only, "Pkg/").contains("[shorthand"), "{}", found("5.9", sources_only, "Pkg/"));
}

#[test]
fn fix_WithAnEmptyOnly_RefusesInsteadOfRunningEveryNorm() {
    let project = Project::new("empty-only");
    project.write("regula.toml", "");
    project.write("A.swift", "var on = false\nfunc t() { on = !on }\n");

    let output = project.run(&["fix", "--only", " , "]);

    assert_eq!(output.status.code(), Some(2), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(project.read("A.swift"), "var on = false\nfunc t() { on = !on }\n");
}

#[test]
fn check_WithAParseError_NamesItsLineAndColumn() {
    let project = Project::new("parse-place");
    project.write("regula.toml", "");
    project.write("E.swift", "let a = 1 +\n");

    let output = project.run(&["check"]);

    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "regula: E.swift:2:1: read with errors, so it will not be fixed: 1 parse errors\n"
    );
}

#[cfg(unix)]
#[test]
fn fix_WithAHardLinkedFile_KeepsTheLink() {
    use std::os::unix::fs::MetadataExt;
    let project = Project::new("hard-link");
    project.write("regula.toml", "");
    project.write("A.swift", "fileprivate let x = 1\n");
    std::fs::hard_link(project.root.join("A.swift"), project.root.join("B.swift")).unwrap();

    project.run(&["fix", "--only", "fileprivate-at-file-scope", "A.swift"]);

    assert_eq!(project.read("B.swift"), "private let x = 1\n");
    assert_eq!(std::fs::metadata(project.root.join("A.swift")).unwrap().nlink(), 2);
}

#[cfg(target_os = "macos")]
#[test]
fn fix_WithAnExtendedAttribute_KeepsIt() {
    let project = Project::new("xattr");
    project.write("regula.toml", "");
    project.write("A.swift", "fileprivate let x = 1\n");
    let file = project.root.join("A.swift");
    let set = Command::new("xattr").args(["-w", "com.regula.test", "kept"]).arg(&file).output().unwrap();
    assert!(set.status.success());

    project.run(&["fix", "--only", "fileprivate-at-file-scope"]);

    assert_eq!(project.read("A.swift"), "private let x = 1\n");
    let read = Command::new("xattr").args(["-p", "com.regula.test"]).arg(&file).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&read.stdout), "kept\n");
}

#[test]
fn fix_WithUnreadableFile_LeavesItAlone() {
    let project = Project::new("unreadable");
    let source = "struct LoaderTests {\n  @Test func testLoad() {\n";
    project.write("LoaderTests.swift", source);

    let output = project.run(&["fix"]);

    assert_eq!(project.read("LoaderTests.swift"), source);
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not read cleanly"));
}

#[test]
fn check_WithLuaNormWritingIntoAnEmptyDeclarationList_StopsWithAnError() {
    let project = Project::new("lua-empty-list");
    project.write("regula.toml", "lua = [\"write.lua\"]\n");
    project.write(
        "write.lua",
        "regula.norm {\n  id = \"write-list\",\n  check = function(file)\n    file.decls[1].attributes[1] = \"@x\"\n  end,\n}\n",
    );
    project.write("A.swift", "struct A {}\n");

    let check = project.run(&["check"]);

    assert_eq!(check.status.code(), Some(3), "{}", stderr(&check));
    assert!(stderr(&check).contains("shared and read-only"), "{}", stderr(&check));
}

const SHADOWING_NORM: &str = "regula.norm { id = \"duplicate-imports\", check = function(file) file:report { start = 0, finish = 0, message = \"LUA COPY\" } end }\n";

fn shadowed_project(name: &str) -> Project {
    let project = Project::new(name);
    project.write("regula.toml", "lua = [\"shadow.lua\", \"other.lua\"]\n");
    project.write("shadow.lua", SHADOWING_NORM);
    project.write(
        "other.lua",
        "regula.norm { id = \"other-lua\", description = \"other\", check = function(file) file:report { start = 0, finish = 0, message = \"other seen\" } end }\n",
    );
    project.write("A.swift", "import Foundation\nimport Foundation\n");
    project
}

#[test]
fn check_WithLuaNormOfABuiltInId_UsesTheBuiltInAndWarnsOnce() {
    let project = shadowed_project("lua-shadow-check");

    let check = project.run(&["check", "--jobs", "2"]);

    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    let out = stdout(&check);
    assert!(out.contains("warning[duplicate-imports] Remove this duplicate import"), "{out}");
    assert!(out.contains("warning[other-lua] other seen"), "{out}");
    assert!(!out.contains("LUA COPY"), "{out}");
    let shadow = project.root.canonicalize().unwrap().join("shadow.lua");
    assert_eq!(
        stderr(&check),
        format!(
            "regula: the Lua norm \"duplicate-imports\" in {} has the id of a built-in norm, which takes its place and runs only when it is enabled; rename the Lua norm or remove it from {}\n",
            shadow.display(),
            shadow.display()
        )
    );
}

#[test]
fn check_WithLuaNormOfABuiltInIdAndJson_KeepsStandardOutputJson() {
    let project = shadowed_project("lua-shadow-json");

    let check = project.run(&["check", "--format", "json"]);

    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    for line in stdout(&check).lines() {
        serde_json::from_str::<serde_json::Value>(line).unwrap();
    }
    assert!(stderr(&check).contains("has the id of a built-in norm"));
}

#[test]
fn check_WithLuaNormOfABuiltInIdAndStrict_ExitsOnTheFindingsNotOnTheShadowing() {
    let clean = shadowed_project("lua-shadow-strict-clean");
    clean.write("A.swift", "let a = 1\n");
    clean.write("regula.toml", "lua = [\"shadow.lua\"]\n");
    let dirty = shadowed_project("lua-shadow-strict-dirty");

    let clean = clean.run(&["check", "--strict"]);
    let dirty = dirty.run(&["check", "--strict"]);

    assert_eq!(clean.status.code(), Some(0), "{}", stderr(&clean));
    assert!(stderr(&clean).contains("has the id of a built-in norm"));
    assert_eq!(dirty.status.code(), Some(1), "{}", stderr(&dirty));
}

#[test]
fn norms_WithLuaNormOfABuiltInId_ListsTheBuiltInOnce() {
    let project = shadowed_project("lua-shadow-norms");

    let norms = project.run(&["norms"]);
    let explain = project.run(&["explain", "duplicate-imports"]);
    let docs = project.run(&["docs", "--out", "site"]);

    assert_eq!(norms.status.code(), Some(0), "{}", stderr(&norms));
    assert_eq!(stdout(&norms).lines().filter(|line| line.contains("duplicate-imports")).count(), 1);
    assert_eq!(explain.status.code(), Some(0), "{}", stderr(&explain));
    assert!(stdout(&explain).contains("Written: built-in/community"), "{}", stdout(&explain));
    assert_eq!(docs.status.code(), Some(0), "{}", stderr(&docs));
}

#[test]
fn check_WithTwoLuaNormsOfOneId_StopsWithAnError() {
    let project = Project::new("lua-twice");
    project.write("regula.toml", "lua = [\"a.lua\", \"b.lua\"]\n");
    project.write("a.lua", "regula.norm { id = \"dup\", check = function(file) end }\n");
    project.write("b.lua", "regula.norm { id = \"dup\", check = function(file) end }\n");
    project.write("A.swift", "let a = 1\n");

    let check = project.run(&["check"]);

    assert_eq!(check.status.code(), Some(2), "{}", stderr(&check));
    assert!(stderr(&check).contains("declared twice"), "{}", stderr(&check));
}

#[test]
fn check_WithLuaNormReadingIfClauses_SeesEachClauseAndItsCondition() {
    let project = Project::new("lua-if");
    project.write("regula.toml", "lua = [\"if.lua\"]\n");
    project.write(
        "if.lua",
        r#"local function show(condition)
  if condition == nil then return "-" end
  local kind = condition.kind
  if kind == "not" then return "!" .. show(condition.operand) end
  if kind == "and" or kind == "or" then return "(" .. show(condition.left) .. " " .. kind .. " " .. show(condition.right) .. ")" end
  if kind == "flag" then return condition.name end
  if kind == "canImport" then return "canImport(" .. condition.module .. ")" end
  if kind == "swift" then return "swift" .. condition.comparison .. condition.version end
  return kind .. "(" .. (condition.argument or "") .. ")"
end
regula.norm {
  id = "if-shape",
  check = function(file)
    for _, clause in ipairs(file:if_clauses()) do
      file:report { start = clause.start, message = clause.kind .. " " .. clause.block_start .. " " .. show(clause.condition) }
    end
  end,
}
"#,
    );
    project.write(
        "A.swift",
        "#if os(macOS) && !DEBUG\nlet a = 1\n#elseif canImport(UIKit) || swift(>=5.9)\nlet b = 2\n#else\nlet c = 3\n#endif\n",
    );

    let check = project.run(&["check"]);

    let text = stdout(&check);
    assert!(text.contains("A.swift:1:1: warning[if-shape] if 0 (os(macOS) and !DEBUG)"), "{text}");
    assert!(text.contains("A.swift:3:1: warning[if-shape] elseif 0 (canImport(UIKit) or swift>=5.9)"), "{text}");
    assert!(text.contains("A.swift:5:1: warning[if-shape] else 0 -"), "{text}");
}

#[test]
fn check_WithLuaNorm_ReportsItsFindingsAndOptions() {
    let project = Project::new("lua");
    project.write(
        "regula.toml",
        "lua = [\"norms/no-todo.lua\"]\n\n[norms.no-todo]\nword = \"FIXME\"\nseverity = \"error\"\n",
    );
    project.write(
        "norms/no-todo.lua",
        r#"regula.norm {
  id = "no-todo",
  description = "No leftover markers",
  check = function(file, options)
    for _, token in ipairs(file.tokens) do
      if token.comment and token.text:find(options.word, 1, true) then
        file:report { node = token, message = "Resolve the " .. options.word .. " comment." }
      end
    end
  end,
  examples = { valid = { "let a = 1" }, invalid = { "// FIXME: later" } },
}
"#,
    );
    project.write("A.swift", "let a = 1 // FIXME: later\n");

    let check = project.run(&["check"]);
    let norms = project.run(&["norms"]);

    assert_eq!(check.status.code(), Some(1));
    assert!(stdout(&check).contains("A.swift:1:11: error[no-todo] Resolve the FIXME comment."));
    assert!(stdout(&norms).contains("no-todo"));
}

#[test]
fn run_WithUnknownConfiguredNorm_ExitsTwo() {
    let project = Project::new("unknown");
    project.write("regula.toml", "[norms.no-such-norm]\nenabled = false\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn run_WithFailingLuaNorm_ExitsThree() {
    let project = Project::new("lua-error");
    project.write("regula.toml", "lua = [\"broken.lua\"]\n");
    project.write("broken.lua", "regula.norm { id = \"broken\", check = function(file) error(\"boom\") end }\n");
    project.write("A.swift", "let a = 1\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("boom"));
}

macro_rules! failing_norm_jobs {
    ($($test:ident: $jobs:expr,)*) => {
        $(
            #[test]
            fn $test() {
                failing_norm_reports_the_other_files(stringify!($test), $jobs);
            }
        )*
    };
}

failing_norm_jobs! {
    check_WithANormFailingOnOneFileAndOneJob_ReportsTheOtherFilesAndExitsThree: "1",
    check_WithANormFailingOnOneFileAndFourJobs_ReportsTheOtherFilesAndExitsThree: "4",
}

fn failing_norm_reports_the_other_files(name: &str, jobs: &str) {
    let project = Project::new(name);
    project.write("regula.toml", "lua = [\"broken.lua\"]\n");
    project.write(
        "broken.lua",
        r#"regula.norm {
  id = "broken",
  check = function(file)
    if file.path == "B.swift" then error("boom") end
    file:report { node = file.tokens[1], message = "Seen." }
  end,
}
"#,
    );
    project.write("A.swift", "let a = 1\n");
    project.write("B.swift", "let b = 1\n");
    project.write("C.swift", "let c = 1\n");

    let output = project.run(&["check", "--jobs", jobs]);

    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("B.swift"));
    assert!(stdout(&output).contains("A.swift:1:1: warning[broken] Seen."));
    assert!(stdout(&output).contains("C.swift:1:1: warning[broken] Seen."));
}

#[test]
fn check_WithDefaults_ChecksEntryPointsDocumentationAndTestsLikeAnyFile() {
    let project = Project::new("default-excludes");
    project.write("regula.toml", "");
    project.write("Sources/Tool/main.swift", "print(\"hi\")\n");
    project.write("Sources/Color/Color.swift", "@main\nstruct Color {\n  func run() { print(\"red\") }\n}\n");
    project.write("Sources/Kit.docc/Resources/Step-2.swift", "struct ContentView {}\nfunc f() { print(1) }\n");
    project.write("Tests/KitTests/LoadTests.swift", "func load() { _ = try! read() }\n");
    project.write("Sources/Kit/Loader.swift", "struct Loader {\n  func load() { print(try! read()) }\n}\n");

    let output = project.run(&["check", "--only", "no-print,no-force-try,file-name-matches-type"]);
    let found = stdout(&output);

    assert!(found.contains("Sources/Kit/Loader.swift:2:17: warning[no-print]"));
    assert!(found.contains("Sources/Kit/Loader.swift:2:23: warning[no-force-try]"));
    assert!(found.contains("Tests/KitTests/LoadTests.swift:1:19: warning[no-force-try]"), "{found}");
    assert!(found.contains("Sources/Tool/main.swift:1:1: warning[no-print]"), "{found}");
    assert!(found.contains("Sources/Color/Color.swift:3:16: warning[no-print]"), "{found}");
    assert!(found.contains("Sources/Kit.docc/Resources/Step-2.swift:2:12: warning[no-print]"), "{found}");
    assert!(found.contains("Sources/Kit.docc/Resources/Step-2.swift:1:8: warning[file-name-matches-type]"), "{found}");
    assert_eq!(found.lines().filter(|line| line.contains(".swift:")).count(), 7, "{found}");
}

#[test]
fn check_WithEffectNormsOnADocumentationCatalog_ChecksItLikeAnyFile() {
    let project = Project::new("docc-effects");
    project.write("regula.toml", "");
    let source = "@Test\nfunc basics() async throws {\n  // ...\n}\n";
    project.write("Sources/Kit.docc/Resources/Snippet.swift", source);
    project.write("Sources/Kit/Snippet.swift", source);

    let output = project.run(&["check", "--only", "async-without-await,unneeded-throws"]);
    let found = stdout(&output);

    assert!(found.contains("Sources/Kit/Snippet.swift:2:15: warning[async-without-await]"), "{found}");
    assert!(found.contains("Sources/Kit/Snippet.swift:2:21: warning[unneeded-throws]"), "{found}");
    assert!(found.contains("Sources/Kit.docc/Resources/Snippet.swift:2:15: warning[async-without-await]"), "{found}");
    assert!(found.contains("Sources/Kit.docc/Resources/Snippet.swift:2:21: warning[unneeded-throws]"), "{found}");
    assert_eq!(found.lines().filter(|line| line.contains(".swift:")).count(), 4, "{found}");
}

#[test]
fn check_WithAMultiByteCharacterEndingAToken_CountsLinesWithoutPanicking() {
    let project = Project::new("multi-byte-token");
    project.write("regula.toml", "[norms.closure-body-length]\nenabled = true\nmax = 1\n");
    project.write("A.swift", "let x = {\n    let 👦🏻 = 1\n    return 👦🏻\n}()\n");

    let output = project.run(&["check", "--only", "closure-body-length"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("A.swift:1:9: warning[closure-body-length]"));
}

#[test]
fn todo_WithFindings_ShelvesThemAndInheritsTheTodo() {
    let project = Project::new("todo");
    project.write("regula.toml", "# Project\n[norms.protocol-suffix]\nenabled = true\n");
    project.write("A.swift", "protocol Loader {}\nfunc a() { print(1) }\n");
    project.write("B.swift", "protocol Saver {}\nfunc b() { print(2) }\n");
    project.write("C.swift", "let c = 3\n");

    let todo = project.run(&["todo", "--exclude-limit", "1"]);
    let check = project.run(&["check", "--strict"]);

    assert_eq!(todo.status.code(), Some(0), "{}", stdout(&todo));
    let written = project.read("regula.todo.toml");
    assert!(written.contains("# `regula todo --exclude-limit 1`"), "{written}");
    assert!(
        written.contains("# Offense count: 2\n# Configuration parameters: calls.\n[norms.no-print]\nenabled = false\n"),
        "{written}"
    );
    assert!(
        written.contains("[norms.protocol-suffix]\n# More files than the exclude limit")
            && written.contains("exclude = [\n  \"A.swift\",\n  \"B.swift\",\n]\n"),
        "{written}"
    );
    assert_eq!(
        project.read("regula.toml"),
        "# Project\ninherit = [\"regula.todo.toml\"]\n\n[norms.protocol-suffix]\nenabled = true\n"
    );
    assert_eq!(check.status.code(), Some(0), "{}", stdout(&check));
    assert!(stdout(&check).contains("3 files, 0 errors, 0 warnings"), "{}", stdout(&check));
}

#[test]
fn todo_WhenRegenerated_ReplacesTheFileAndKeepsOneInherit() {
    let project = Project::new("todo-again");
    project.write("regula.toml", "[norms.protocol-suffix]\nenabled = true\n");
    project.write("A.swift", "protocol Loader {}\n");
    project.run(&["todo"]);
    let first = project.read("regula.todo.toml");
    project.write("B.swift", "protocol Saver {}\n");

    let again = project.run(&["todo"]);

    assert_eq!(again.status.code(), Some(0));
    let second = project.read("regula.todo.toml");
    assert!(first.contains("  \"A.swift\",\n]") && second.contains("  \"A.swift\",\n  \"B.swift\",\n]"), "{second}");
    assert_eq!(project.read("regula.toml").matches("regula.todo.toml").count(), 1);
    assert!(!stdout(&again).contains("Added inheritance"));
}

#[test]
fn check_WithInheritCycle_ExitsTwo() {
    let project = Project::new("cycle");
    project.write("regula.toml", "inherit = [\"base.toml\"]\n");
    project.write("base.toml", "inherit = [\"regula.toml\"]\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("inherit makes a cycle"));
}

#[test]
fn check_WithAFileOutsideTheProject_SaysItIsLeftOut() {
    let project = Project::new("outside-root");
    project.write("regula.toml", "");
    let other = Project::new("outside-root-other");
    other.write("A.swift", "let a = try! f()\n");

    let output = project.run(&["check", other.root.join("A.swift").to_str().unwrap()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("A.swift: left out, as it is outside"), "{stderr}");
}

#[test]
fn check_WithAnUnknownShortOption_ExitsTwo() {
    let project = Project::new("short-option");
    project.write("regula.toml", "");

    let output = project.run(&["check", "-x"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown option -x"));
}

#[cfg(unix)]
#[test]
fn check_WithItsOutputClosedEarly_StopsWithoutAPanic() {
    let project = Project::new("closed-output");
    project.write("regula.toml", "[norms.fileprivate-at-file-scope]\nenabled = true\n");
    for index in 0..200 {
        project.write(&format!("F{index}.swift"), &"fileprivate let x = 1\n".repeat(50));
    }
    let mut child = project
        .regula()
        .arg("check")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());

    let output = child.wait_with_output().unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(std::os::unix::process::ExitStatusExt::signal(&output.status), Some(13), "{:?} {stderr}", output.status);
}

#[test]
fn check_WithAPathThatStartsWithADashAfterTheTerminator_ChecksIt() {
    let project = Project::new("dash-path");
    project.write("regula.toml", "[norms.fileprivate-at-file-scope]\nenabled = true\n");
    project.write("-odd.swift", "fileprivate let x = 1\n");

    let output = project.run(&["check", "--", "-odd.swift"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("-odd.swift:1:1: warning[fileprivate-at-file-scope]"), "{stdout}");
}

#[test]
fn check_WithADashHAfterTheTerminator_TakesItAsAPath() {
    let project = Project::new("dash-h-path");
    project.write("regula.toml", "[norms.fileprivate-at-file-scope]\nenabled = true\n");
    project.write("-h", "");
    project.write("A.swift", "fileprivate let x = 1\n");

    let output = project.run(&["check", "--", "-h"]);

    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(!stdout(&output).contains("Usage:"), "{}", stdout(&output));
    assert!(!stdout(&output).contains("A.swift"), "{}", stdout(&output));
}

#[test]
fn run_WithAnUnknownCommandAndABrokenConfiguration_NamesTheCommand() {
    let project = Project::new("unknown-command");
    project.write("regula.toml", "include = 1\n");

    let output = project.run(&["frobnicate"]);

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.lines().next(), Some("regula: unknown command frobnicate"), "{stderr}");
}

#[test]
fn check_WithAnEmptyExcept_RunsEveryNorm() {
    let project = Project::new("empty-except");
    project.write("regula.toml", "[norms.fileprivate-at-file-scope]\nenabled = true\n");
    project.write("A.swift", "fileprivate let x = 1\n");

    let output = project.run(&["check", "--except", ""]);

    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("[fileprivate-at-file-scope]"));
}

#[test]
fn check_WithAnEmptyInclude_ExitsTwo() {
    let project = Project::new("empty-include");
    project.write("regula.toml", "include = []\n");
    project.write("A.swift", "let a = try! f()\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("include is empty"));
}

#[test]
fn check_WithAnInheritedBase_AppliesItUnderTheProjectFile() {
    let project = Project::new("inherit");
    project.write("shared/regula.toml", "[norms.protocol-suffix]\nenabled = true\nseverity = \"error\"\n");
    project
        .write("regula.toml", "inherit = [\"shared/regula.toml\"]\n[norms.protocol-suffix]\nseverity = \"warning\"\n");
    project.write("A.swift", "protocol Loader {}\n");

    let output = project.run(&["check"]);

    assert!(stdout(&output).contains("A.swift:1:10: warning[protocol-suffix]"), "{}", stdout(&output));
}

#[test]
fn check_WithSuppressionsThatDoNothing_ReportsThemAndFixRemovesThem() {
    let project = Project::new("hygiene");
    project.write("regula.toml", SUPPRESSION_NORMS);
    project.write(
        "A.swift",
        "let a = 1 // regula:disable-line no-print\n\
         let b = 2 // regula:disable-line no-print, no-force-cast\n\
         func c() { print(b as! Int) } // regula:disable-line no-print, no-force-cast\n\
         // regula:enable no-print\n\
         let d = 4 // regula:todo-line no-prnt\n\
         // regula:disable no-force-try\n\
         let e = try! f()\n",
    );

    let check = project.run(&["check"]);
    let fix = project.run(&["fix"]);

    let text = stdout(&check);
    assert!(
        text.contains("A.swift:1:11: warning[redundant-suppression] Remove this `regula:disable-line` comment; it suppresses no finding of `no-print`. (fixable)"),
        "{text}"
    );
    assert!(
        text.contains(
            "A.swift:2:11: warning[redundant-suppression] Remove this `regula:disable-line` comment; it suppresses no finding of `no-print` or `no-force-cast`."
        ),
        "{text}"
    );
    assert!(!text.contains("A.swift:3:"), "{text}");
    assert!(text.contains("A.swift:4:1: warning[redundant-enable] Remove this `regula:enable` comment; no `regula:disable` of `no-print` is open."), "{text}");
    assert!(text.contains("A.swift:5:31: warning[unknown-norm-in-suppression] Replace `no-prnt` in this `regula:todo-line` comment with `no-print`; no norm is named `no-prnt`."), "{text}");
    assert!(text.contains("A.swift:6:19: warning[missing-enable] Re-enable `no-force-try`"), "{text}");
    assert!(!text.contains("[no-force-try]"), "{text}");
    assert_eq!(fix.status.code(), Some(0), "{}", stdout(&fix));
    assert_eq!(
        project.read("A.swift"),
        "let a = 1\nlet b = 2\nfunc c() { print(b as! Int) } // regula:disable-line no-print, no-force-cast\nlet d = 4 // regula:todo-line no-prnt\n// regula:disable no-force-try\nlet e = try! f()\n"
    );
}

#[test]
fn check_WithPartlyRedundantSuppression_RemovesOnlyThatName() {
    let project = Project::new("partial");
    project.write("regula.toml", SUPPRESSION_NORMS);
    project.write("A.swift", "func c() { print(1) } // regula:disable-line no-force-cast, no-print\n");

    let check = project.run(&["check"]);
    project.run(&["fix"]);

    assert!(
        stdout(&check)
            .contains("A.swift:1:46: warning[redundant-suppression] Remove `no-force-cast` from this `regula:disable-line` comment; it suppresses no finding.")
    );
    assert_eq!(project.read("A.swift"), "func c() { print(1) } // regula:disable-line no-print\n");
}

#[test]
fn check_WithADisableNextLineAtTheEndOfTheFile_ReportsItAsRedundant() {
    let project = Project::new("dangling-next-line");
    project.write("regula.toml", SUPPRESSION_NORMS);
    project.write("A.swift", "let a = 1\n// regula:disable-next-line no-print\n");
    project.write("B.swift", "let a = 1\n// regula:disable-next-line no-print");

    let output = stdout(&project.run(&["check"]));

    assert!(output.contains("A.swift:2:1: warning[redundant-suppression]"), "{output}");
    assert!(output.contains("B.swift:2:1: warning[redundant-suppression]"), "{output}");
}

#[test]
fn check_WithAnExcludedNorm_LeavesItsSuppressionsUnjudged() {
    let project = Project::new("unjudged");
    project.write("regula.toml", &format!("{SUPPRESSION_NORMS}\n[norms.no-print]\nexclude = [\"A.swift\"]\n"));
    project.write("A.swift", "let a = 1 // regula:disable-line no-print\n");
    project.write("B.swift", "let b = 2 // regula:disable-line all\n");

    let output = project.run(&["check"]);
    let except = project.run(&["check", "--strict", "--except", "no-force-cast"]);

    let text = stdout(&output);
    assert!(!text.contains("A.swift:"), "{text}");
    assert!(text.contains("B.swift:1:11: warning[redundant-suppression] Remove this `regula:disable-line` comment; it suppresses no finding of `all`."), "{text}");
    assert_eq!(except.status.code(), Some(0), "{}", stdout(&except));
}

#[test]
fn check_WithOffensesFormat_PrintsCountsPerNormMostFirst() {
    let project = Project::new("offenses");
    project.write("regula.toml", SUPPRESSION_NORMS);
    project.write("A.swift", "func a() { print(1); print(2) }\n");
    project.write("B.swift", "func b() { print(3); _ = c as! Int }\n");
    project.write("C.swift", "let c = 3 // regula:disable-line no-print\n");

    let output = project.run(&["check", "--format", "offenses"]);
    let summary = project.run(&["check", "--format", "summary"]);

    assert_eq!(
        stdout(&output),
        "\n3  no-print\n1  no-force-cast\n1  redundant-suppression [Safe Correctable]\n--\n5  Total in 3 files\n\n"
    );
    assert_eq!(stdout(&summary), stdout(&output));
}

#[test]
fn norms_WithAnId_ShowsSettingsOptionsAndExamples() {
    let project = Project::new("show");
    project.write("regula.toml", "[norms.no-print]\ncalls = [\"dump\"]\nseverity = \"error\"\n");

    let output = project.run(&["norms", "no-print"]);
    let unknown = project.run(&["norms", "no-such-norm"]);

    let text = stdout(&output);
    assert!(text.contains("# Written: built-in/community. Group: lint. Fix: none.\n# Known problem: "), "{text}");
    assert!(text.contains("to have its uses found.\n[norms.no-print]\nenabled = true\n"), "{text}");
    assert!(text.contains("severity = \"error\" # default \"warning\"; from regula.toml\n"), "{text}");
    assert!(
        text.contains(
            "calls = [\"dump\"] # default [\"print\", \"debugPrint\", \"dump\", \"_printChanges\"]; from regula.toml\n"
        ),
        "{text}"
    );
    assert!(text.contains("# Bad:\n#   "), "{text}");
    assert_eq!(unknown.status.code(), Some(2));
}

#[test]
fn todo_WithTheConfigurationsOwnExclude_CopiesItInAndWarns() {
    let project = Project::new("todo-own-exclude");
    project.write("regula.toml", "[norms.no-print]\nexclude = [\"Gen/**\"]\n");
    project.write("A.swift", "func a() { print(1) }\n");

    let todo = project.run(&["todo", "--only", "no-print"]);
    let check = project.run(&["check", "--only", "no-print"]);

    assert!(project.read("regula.todo.toml").contains("exclude = [\n  \"Gen/**\",\n  \"A.swift\",\n]\n"));
    let warning = String::from_utf8_lossy(&todo.stderr).to_string();
    assert!(
        warning.contains("`norms.no-print.exclude` in `")
            && warning.contains("inherit_mode = { merge = [\"exclude\"] }"),
        "{warning}"
    );
    assert!(stdout(&check).contains("A.swift:1:12: warning[no-print]"), "{}", stdout(&check));
}

#[test]
fn todo_WithInheritModeMergingExclude_ListsOnlyTheFiles() {
    let project = Project::new("todo-merge");
    project
        .write("regula.toml", "inherit_mode = { merge = [\"exclude\"] }\n\n[norms.no-print]\nexclude = [\"Gen/**\"]\n");
    project.write("A.swift", "func a() { print(1) }\n");

    let todo = project.run(&["todo", "--only", "no-print"]);
    let check = project.run(&["check", "--only", "no-print", "--strict"]);

    assert!(project.read("regula.todo.toml").contains("exclude = [\n  \"A.swift\",\n]\n"));
    assert!(!String::from_utf8_lossy(&todo.stderr).contains("overrides"));
    assert_eq!(check.status.code(), Some(0), "{}", stdout(&check));
}

#[test]
fn check_WithInheritModeMergingAnOption_AddsItToTheBuiltInDefault() {
    let project = Project::new("option-merge");
    project.write(
        "regula.toml",
        "[norms.constant-naming]\ninherit_mode = { merge = [\"acronyms\"] }\nacronyms = [\"OCR\"]\n",
    );
    project.write("A.swift", "let OCR_RESULT_URL = 1\n");

    let check = project.run(&["check", "--only", "constant-naming"]);
    let norms = project.run(&["norms", "constant-naming"]);

    assert!(stdout(&check).contains("Rename `OCR_RESULT_URL` to `ocrResultURL`"), "{}", stdout(&check));
    let shown = stdout(&norms);
    let line = shown.lines().find(|line| line.starts_with("acronyms = ")).unwrap_or_default();
    assert!(line.contains("\"URL\"") && line.contains("\"OCR\"") && line.contains("# default"), "{shown}");
}

#[test]
fn check_WithoutInheritMode_LetsAnOptionReplaceTheBuiltInDefault() {
    let project = Project::new("option-override");
    project.write("regula.toml", "[norms.constant-naming]\nacronyms = [\"OCR\"]\n");
    project.write("A.swift", "let OCR_RESULT_URL = 1\n");

    let check = project.run(&["check", "--only", "constant-naming"]);

    assert!(stdout(&check).contains("Rename `OCR_RESULT_URL` to `ocrResultUrl`"), "{}", stdout(&check));
}

#[test]
fn check_WithInheritModeMergingInclude_KeepsTheNormsDefaultInclude() {
    let project = Project::new("include-merge");
    project.write(
        "regula.toml",
        "lua = [\"no-ui.lua\"]\n\n[norms.no-ui]\ninherit_mode = { merge = [\"include\"] }\ninclude = [\"Extra/**/*.swift\"]\n",
    );
    project.write(
        "no-ui.lua",
        r#"regula.norm {
  id = "no-ui",
  description = "No UI imports in the domain layer",
  include = { "**/Domain/**/*.swift" },
  check = function(file)
    for _, token in ipairs(file.tokens) do
      if token.text == "SwiftUI" then
        file:report { node = token, message = "Keep SwiftUI out of this layer." }
      end
    end
  end,
}
"#,
    );
    project.write("App/Domain/A.swift", "import SwiftUI\n");
    project.write("Extra/B.swift", "import SwiftUI\n");
    project.write("App/Views/C.swift", "import SwiftUI\n");

    let check = project.run(&["check", "--only", "no-ui"]);

    let text = stdout(&check);
    assert!(text.contains("App/Domain/A.swift:1:8") && text.contains("Extra/B.swift:1:8"), "{text}");
    assert!(!text.contains("App/Views/C.swift"), "{text}");
}

fn parallel_project(name: &str, count: usize) -> Project {
    let project = Project::new(name);
    project.write(
        "regula.toml",
        "pending_norms = \"disable\"\nlua = [\"mark.lua\"]\n\n[norms.no-print]\nenabled = true\n\n[norms.mark]\nenabled = true\n",
    );
    project.write(
        "mark.lua",
        "regula.norm { id = \"mark\", autocorrect = \"safe\", check = function(file)\n  if file.path:find(\"File07\", 1, true) and file.text:find(\"fail\", 1, true) then error(\"failed on purpose\") end\n  if not file.text:find(\"^// marked\") then file:report { start = 0, finish = 0, message = \"mark it\", fix = { start = 0, finish = 0, text = \"// marked\\n\" } } end\nend, examples = { valid = { \"// marked\\nlet a = 1\" } } }\n",
    );
    for index in 0..count {
        project.write(&format!("Sources/File{index:02}.swift"), &format!("func f{index}() {{\n  print({index})\n}}\n"));
    }
    project
}

#[test]
fn check_WithJobs_PrintsTheSerialOutput() {
    let project = parallel_project("jobs", 24);

    let serial = project.run(&["check", "--jobs", "1"]);
    let parallel = project.run(&["check", "--jobs", "4"]);
    let json =
        (project.run(&["check", "--jobs", "1", "--format", "json"]), project.run(&["check", "--format", "json"]));

    assert_eq!(serial.status.code(), parallel.status.code());
    assert!(stdout(&serial).contains("24 files"));
    assert_eq!(stdout(&serial), stdout(&parallel));
    assert_eq!(serial.stderr, parallel.stderr);
    assert_eq!(stdout(&json.0), stdout(&json.1));
}

#[test]
fn fix_WithJobsAndAFailingFile_StopsWhereTheSerialRunStops() {
    let project = parallel_project("jobs-fail", 24);
    project.write("Sources/File07.swift", "// fail\nlet a = 1\n");

    let output = project.run(&["fix", "--jobs", "4"]);

    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("File07.swift: mark: runtime error"));
    assert!(project.read("Sources/File06.swift").starts_with("// marked\n"));
    assert_eq!(project.read("Sources/File07.swift"), "// fail\nlet a = 1\n");
    assert_eq!(project.read("Sources/File08.swift"), "func f8() {\n  print(8)\n}\n");
}

#[test]
fn check_WithJobsZero_IsAUsageError() {
    let project = Project::new("jobs-zero");
    project.write("regula.toml", "");
    assert_eq!(project.run(&["check", "--jobs", "0"]).status.code(), Some(2));
}

fn repository(name: &str, config: &str) -> Project {
    let project = Project::new(&format!("hook-{name}"));
    project.git(&["init", "--quiet"]);
    project.write("regula.toml", config);
    project
}

impl Project {
    fn commit(&self) {
        self.git(&["commit", "--quiet", "--no-verify", "-m", "fixture"]);
    }

    fn hook(&self, options: &[&str]) -> Output {
        self.run(&[&["hook", "git", "pre-commit"], options].concat())
    }
}

const XCTEST: &str = "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n";
const BAD: &str = "import XCTest\n";
const GOOD: &str = "import Testing\n";

#[test]
fn hook_WithBreachStagedAndFixedOnlyInTheWorkingTree_Fails() {
    let project = repository("staged-bad", XCTEST);
    project.write("Sources/LoaderTests.swift", BAD);
    project.git(&["add", "Sources/LoaderTests.swift"]);
    project.write("Sources/LoaderTests.swift", GOOD);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("Sources/LoaderTests.swift:1:1: error[tests-no-xctest]"));
    assert!(stderr(&output).contains("commit blocked"));
}

#[test]
fn hook_WithFixStagedAndBreachOnlyInTheWorkingTree_Passes() {
    let project = repository("staged-good", XCTEST);
    project.write("Sources/LoaderTests.swift", GOOD);
    project.git(&["add", "Sources/LoaderTests.swift"]);
    project.write("Sources/LoaderTests.swift", BAD);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert!(!stdout(&output).contains("tests-no-xctest"));
}

#[test]
fn hook_WithUnstagedAndUntrackedBreaches_ChecksOnlyTheStagedFile() {
    let project = repository("unstaged", XCTEST);
    project.write("Sources/CommittedTests.swift", GOOD);
    project.git(&["add", "."]);
    project.commit();
    project.write("Sources/CommittedTests.swift", BAD);
    project.write("Sources/UntrackedTests.swift", BAD);
    project.write("Sources/StagedTests.swift", GOOD);
    project.git(&["add", "Sources/StagedTests.swift"]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert!(stdout(&output).starts_with("1 files, 0 errors"));
}

#[test]
fn hook_WithStagedDeletion_IgnoresTheDeletedFile() {
    let project = repository("deleted", XCTEST);
    project.write("Sources/OldTests.swift", BAD);
    project.git(&["add", "."]);
    project.commit();
    project.git(&["rm", "--quiet", "Sources/OldTests.swift"]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
}

#[test]
fn hook_WithRenamedFile_ChecksItUnderTheNewPath() {
    let project = repository("renamed", XCTEST);
    project.write("Sources/OldTests.swift", BAD);
    project.git(&["add", "."]);
    project.commit();
    project.git(&["mv", "Sources/OldTests.swift", "Sources/NewTests.swift"]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("Sources/NewTests.swift:1:1: error[tests-no-xctest]"));
    assert!(!stdout(&output).contains("OldTests"));
}

#[test]
fn hook_WithNoSwiftStaged_PassesWithoutReadingTheConfiguration() {
    let project = repository("no-swift", "this is not toml = = =\n");
    project.write("README.md", "# readme\n");
    project.write("Sources/UntrackedTests.swift", BAD);
    project.git(&["add", "README.md"]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert_eq!(stderr(&output), "");
}

#[test]
fn hook_WithABrokenConfiguration_ExitsTwo() {
    let project = repository("bad-config", "this is not toml = = =\n");
    project.write("Sources/LoaderTests.swift", GOOD);
    project.git(&["add", "."]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("could not run"));
}

#[test]
fn hook_WithAFailingLuaNorm_ExitsTwo() {
    let project = repository("lua-fails", "lua = [\"boom.lua\"]\n\n[norms.boom]\nenabled = true\n");
    project.write(
        "boom.lua",
        "regula.norm { id = \"boom\", check = function(file) error(\"failed on purpose\") end, examples = { valid = { \"let a = 1\" } } }\n",
    );
    project.write("Sources/A.swift", "let a = 1\n");
    project.git(&["add", "."]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("failed on purpose"));
}

#[test]
fn hook_OutsideARepository_ExitsTwo() {
    let project = Project::new("hook-no-repository");
    project.write("regula.toml", XCTEST);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("not inside a git repository"));
}

#[test]
fn hook_WithoutGit_ExitsTwo() {
    let project = repository("no-git", XCTEST);
    project.write("Sources/LoaderTests.swift", BAD);
    project.git(&["add", "."]);

    let arguments = ["hook", "git", "pre-commit"];
    let mut command = project.regula();
    command.args(arguments).env("PATH", "");
    let output = finish(&mut command, &arguments, None);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("running git"));
}

#[test]
fn hook_WithOnlyWarningsStaged_FailsOnlyWhenStrict() {
    let project = repository("warning", "[norms.protocol-suffix]\nenabled = true\n");
    project.write("Loader.swift", "protocol Loader {}\n");
    project.git(&["add", "."]);

    let relaxed = project.hook(&[]);
    let strict = project.hook(&["--strict"]);
    let level = project.hook(&["--fail-level", "warning"]);

    assert_eq!(relaxed.status.code(), Some(0));
    assert_eq!(strict.status.code(), Some(1));
    assert_eq!(level.status.code(), Some(1));
}

#[test]
fn hook_WithAnExcludedStagedFile_LeavesItOut() {
    let project = repository("excluded", &format!("exclude = [\"Generated/**\"]\n\n{XCTEST}"));
    project.write("Generated/LoaderTests.swift", BAD);
    project.git(&["add", "."]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
}

#[test]
fn hook_WithJobs_PrintsTheSerialOutput() {
    let project = repository("jobs", "pending_norms = \"disable\"\n\n[norms.no-print]\nenabled = true\n");
    for index in 0..12 {
        project.write(&format!("Sources/File{index:02}.swift"), &format!("func f{index}() {{\n  print({index})\n}}\n"));
    }
    project.git(&["add", "."]);

    let serial = project.hook(&["--jobs", "1"]);
    let parallel = project.hook(&["--jobs", "4"]);

    assert!(stdout(&serial).contains("12 files"));
    assert!(stdout(&serial).contains("Sources/File11.swift:2:3"));
    assert_eq!(serial.status.code(), parallel.status.code());
    assert_eq!(stdout(&serial), stdout(&parallel));
}

#[test]
fn hook_WithAnotherHook_IsAUsageError() {
    let project = repository("pre-push", XCTEST);
    assert_eq!(project.hook(&[]).status.code(), Some(0));
    let output = project.run(&["hook", "git", "pre-push"]);
    assert_eq!(output.status.code(), Some(2));
}

fn hook_in(directory: &std::path::Path) -> Output {
    let arguments = ["hook", "git", "pre-commit"];
    let mut command = isolated(Command::new(env!("CARGO_BIN_EXE_regula")));
    command.args(arguments).current_dir(directory);
    finish(&mut command, &arguments, None)
}

#[test]
fn hook_WithAwkwardFileNames_ReportsEachUnderItsOwnPath() {
    let project = repository("names", XCTEST);
    let names = [
        "Sources/With Space Tests.swift",
        "Sources/日本語Tests.swift",
        "Sources/-dashTests.swift",
        "Sources/quote\"Tests.swift",
        "Sources/new\nlineTests.swift",
    ];
    for name in names {
        project.write(name, BAD);
    }
    project.git(&["add", "."]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    for name in names {
        let shown = if name.contains('\n') { format!("\"{}\"", name.replace('\n', "\\n")) } else { name.to_string() };
        assert!(text.contains(&format!("{shown}:1:1: error[tests-no-xctest]")), "{name:?} in {text}");
    }
    assert!(text.contains("5 files, 5 errors"), "{text}");
}

#[test]
fn hook_WithEmptyAndUnreadableStagedFiles_PassesTheEmptyOneAndFailsTheOther() {
    let empty = repository("empty-staged", XCTEST);
    empty.write("Sources/EmptyTests.swift", "");
    empty.git(&["add", "."]);
    let broken = repository("broken-staged", XCTEST);
    broken.write("Sources/BrokenTests.swift", "let = \n");
    broken.git(&["add", "."]);

    let passed = empty.hook(&[]);
    let failed = broken.hook(&[]);

    assert_eq!(passed.status.code(), Some(0), "{}{}", stdout(&passed), stderr(&passed));
    assert_eq!(failed.status.code(), Some(1), "{}{}", stdout(&failed), stderr(&failed));
}

#[test]
fn hook_FromASubdirectory_ChecksTheSameStagedFiles() {
    let project = repository("subdirectory", XCTEST);
    project.write("Sources/Deep/LoaderTests.swift", BAD);
    project.git(&["add", "."]);

    let top = project.hook(&[]);
    let deep = hook_in(&project.root.join("Sources/Deep"));

    assert_eq!(deep.status.code(), top.status.code());
    assert_eq!(stdout(&deep), stdout(&top));
}

#[test]
fn hook_InALinkedWorktree_ChecksThatWorktreesStagedFiles() {
    let project = repository("worktree", XCTEST);
    project.write("Sources/MainTests.swift", GOOD);
    project.git(&["add", "."]);
    project.commit();
    let worktree =
        project.root.with_file_name(format!("{}-linked", project.root.file_name().unwrap().to_string_lossy()));
    let _ = std::fs::remove_dir_all(&worktree);
    project.git(&["worktree", "add", "--quiet", worktree.to_str().unwrap()]);
    std::fs::write(worktree.join("Sources/LinkedTests.swift"), BAD).unwrap();
    project.git(&["-C", worktree.to_str().unwrap(), "add", "."]);

    let output = hook_in(&worktree);
    let _ = std::fs::remove_dir_all(&worktree);

    assert_eq!(output.status.code(), Some(1), "{}{}", stdout(&output), stderr(&output));
    assert!(stdout(&output).contains("Sources/LinkedTests.swift:1:1: error[tests-no-xctest]"));
}

#[test]
fn hook_WithManyStagedFiles_ReadsEveryBlob() {
    let project = repository("many", XCTEST);
    for index in 0..400 {
        let text = if index % 100 == 0 {
            BAD.to_string()
        } else {
            format!("import Testing\nlet value{index} = \"{}\"\n", "x".repeat(index * 10))
        };
        project.write(&format!("Sources/File{index:03}Tests.swift"), &text);
    }
    project.git(&["add", "."]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("400 files, 4 errors"), "{}", stdout(&output));
}

#[test]
fn hook_WithAStagedFileThatIsNotUtf8_ReportsThatFileAndChecksTheRest() {
    let project = repository("not-utf8", XCTEST);
    std::fs::create_dir_all(project.root.join("Sources")).unwrap();
    std::fs::write(project.root.join("Sources/LatinTests.swift"), b"let a = \"\xff\xfe\"\nimport XCTest\n").unwrap();
    std::fs::write(project.root.join("Sources/WideTests.swift"), b"\xff\xfei\x00m\x00").unwrap();
    std::fs::write(project.root.join("Sources/NulTests.swift"), b"let a = 1\0\nimport XCTest\n").unwrap();
    project.write("Sources/LoaderTests.swift", BAD);
    project.git(&["add", "."]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains(
            "regula: Sources/LatinTests.swift: read with errors: the file is not valid UTF-8; the first invalid byte is at offset 9"
        ),
        "{}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("regula: Sources/WideTests.swift: read with errors: the file is UTF-16, not UTF-8"),
        "{}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("Sources/LoaderTests.swift:1:1: error[tests-no-xctest]"), "{}", stdout(&output));
    assert!(stdout(&output).contains("Sources/NulTests.swift:2:1: error[tests-no-xctest]"), "{}", stdout(&output));
    assert!(stdout(&output).contains("4 files, 5 errors"), "{}", stdout(&output));
}

#[test]
fn hook_WithOnlyAFileThatIsNotUtf8Staged_BlocksTheCommit() {
    let project = repository("only-not-utf8", XCTEST);
    std::fs::write(project.root.join("LatinTests.swift"), b"let a = \"\xe9\"\n").unwrap();
    project.git(&["add", "."]);

    let output = project.hook(&[]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("commit blocked"), "{}", stderr(&output));
}

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
}

impl Json {
    fn parse(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let value = Self::value(&chars, &mut at);
        Self::skip(&chars, &mut at);
        assert_eq!(at, chars.len(), "trailing text after the JSON value");
        value
    }

    fn skip(chars: &[char], at: &mut usize) {
        while *at < chars.len() && chars[*at].is_whitespace() {
            *at += 1;
        }
    }

    fn value(chars: &[char], at: &mut usize) -> Self {
        Self::skip(chars, at);
        match chars[*at] {
            '{' => {
                *at += 1;
                let mut members = Vec::new();
                loop {
                    Self::skip(chars, at);
                    if chars[*at] == '}' {
                        *at += 1;
                        return Self::Object(members);
                    }
                    if chars[*at] == ',' {
                        *at += 1;
                        continue;
                    }
                    let Self::Text(key) = Self::value(chars, at) else { panic!("object key is not a string") };
                    Self::skip(chars, at);
                    assert_eq!(chars[*at], ':');
                    *at += 1;
                    members.push((key, Self::value(chars, at)));
                }
            }
            '[' => {
                *at += 1;
                let mut items = Vec::new();
                loop {
                    Self::skip(chars, at);
                    if chars[*at] == ']' {
                        *at += 1;
                        return Self::Array(items);
                    }
                    if chars[*at] == ',' {
                        *at += 1;
                        continue;
                    }
                    items.push(Self::value(chars, at));
                }
            }
            '"' => {
                *at += 1;
                let mut out = String::new();
                loop {
                    let c = chars[*at];
                    *at += 1;
                    match c {
                        '"' => return Self::Text(out),
                        '\\' => {
                            let escape = chars[*at];
                            *at += 1;
                            match escape {
                                'n' => out.push('\n'),
                                'r' => out.push('\r'),
                                't' => out.push('\t'),
                                'u' => {
                                    let hex: String = chars[*at..*at + 4].iter().collect();
                                    *at += 4;
                                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                                }
                                other => out.push(other),
                            }
                        }
                        c => out.push(c),
                    }
                }
            }
            't' => {
                *at += 4;
                Self::Bool(true)
            }
            'f' => {
                *at += 5;
                Self::Bool(false)
            }
            'n' => {
                *at += 4;
                Self::Null
            }
            _ => {
                let start = *at;
                while *at < chars.len() && "+-.eE0123456789".contains(chars[*at]) {
                    *at += 1;
                }
                Self::Number(chars[start..*at].iter().collect::<String>().parse().unwrap())
            }
        }
    }

    fn get(&self, key: &str) -> &Self {
        match self {
            Self::Object(members) => {
                &members.iter().find(|(name, _)| name == key).unwrap_or_else(|| panic!("no member {key}")).1
            }
            other => panic!("{other:?} is not an object"),
        }
    }

    fn has(&self, key: &str) -> bool {
        matches!(self, Self::Object(members) if members.iter().any(|(name, _)| name == key))
    }

    fn items(&self) -> &[Self] {
        match self {
            Self::Array(items) => items,
            other => panic!("{other:?} is not an array"),
        }
    }

    fn text(&self) -> &str {
        match self {
            Self::Text(text) => text,
            other => panic!("{other:?} is not a string"),
        }
    }

    fn number(&self) -> usize {
        match self {
            Self::Number(number) => *number as usize,
            other => panic!("{other:?} is not a number"),
        }
    }
}

fn assert_valid_sarif(log: &Json) {
    assert_eq!(log.get("version").text(), "2.1.0");
    assert!(log.has("$schema"));
    let runs = log.get("runs").items();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    let driver = run.get("tool").get("driver");
    assert_eq!(driver.get("name").text(), "regula");
    let rules = driver.get("rules").items();
    for rule in rules {
        for member in ["id", "shortDescription", "fullDescription", "help", "defaultConfiguration"] {
            assert!(rule.has(member), "rule without {member}");
        }
        assert!(!rule.get("shortDescription").get("text").text().is_empty());
        assert!(!rule.get("help").get("text").text().is_empty());
        assert!(["note", "warning", "error"].contains(&rule.get("defaultConfiguration").get("level").text()));
    }
    for result in run.get("results").items() {
        assert!(["none", "note", "warning", "error"].contains(&result.get("level").text()));
        assert!(!result.get("message").get("text").text().is_empty());
        let rule = &rules[result.get("ruleIndex").number()];
        assert_eq!(rule.get("id").text(), result.get("ruleId").text());
        let locations = result.get("locations").items();
        assert_eq!(locations.len(), 1);
        let physical = locations[0].get("physicalLocation");
        assert!(!physical.get("artifactLocation").get("uri").text().is_empty());
        let region = physical.get("region");
        for member in ["startLine", "startColumn", "endLine", "endColumn"] {
            assert!(region.get(member).number() >= 1, "{member} counts from 1");
        }
        assert!(!result.has("partialFingerprints"), "upload-sarif computes the fingerprints");
        assert!(matches!(result.get("properties").get("fixable"), Json::Bool(_)));
    }
}

#[test]
fn check_WithSarifFormat_PrintsOneValidLogWithPositionsInCodePoints() {
    let project = Project::new("sarif");
    project.write("regula.toml", "builtins = false\n\n[norms.protocol-suffix]\nenabled = true\n");
    project.write("A/Loader.swift", "/* あい */ protocol Loader {}\n");
    project.write("B.swift", "protocol Other {}\nprotocol Other2 {}\n");

    let output = project.run(&["check", "--format", "sarif", "--jobs", "4"]);

    let text = stdout(&output);
    assert_eq!(text.trim_end().lines().count(), 1, "{text}");
    let log = Json::parse(&text);
    assert_valid_sarif(&log);
    let run = &log.get("runs").items()[0];
    assert_eq!(run.get("columnKind").text(), "unicodeCodePoints");
    let rules = run.get("tool").get("driver").get("rules").items();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].get("id").text(), "protocol-suffix");
    let results = run.get("results").items();
    assert_eq!(results.len(), 3, "{text}");
    let uris: Vec<&str> = results
        .iter()
        .map(|result| {
            result.get("locations").items()[0].get("physicalLocation").get("artifactLocation").get("uri").text()
        })
        .collect();
    assert_eq!(uris, ["A/Loader.swift", "B.swift", "B.swift"]);
    let multibyte = results[0].get("locations").items()[0].get("physicalLocation").get("region");
    assert_eq!((multibyte.get("startLine").number(), multibyte.get("startColumn").number()), (1, 19));
    assert_eq!(multibyte.get("endColumn").number(), 25);
    assert_eq!(output.status.code(), Some(0), "warnings stay under the default fail level");
}

#[test]
fn check_WithSarifFormatAndNoFindings_PrintsAValidLogWithoutResults() {
    let project = Project::new("sarif-empty");
    project.write("regula.toml", "builtins = false\n\n[norms.protocol-suffix]\nenabled = true\n");
    project.write("Loader.swift", "struct Loader {}\n");

    let output = project.run(&["check", "--format", "sarif"]);

    let log = Json::parse(&stdout(&output));
    assert_valid_sarif(&log);
    assert!(log.get("runs").items()[0].get("results").items().is_empty());
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn check_WithSarifFormatAndAnUnsafePath_PercentEncodesTheUri() {
    let project = Project::new("sarif-path");
    project.write("regula.toml", "builtins = false\n\n[norms.protocol-suffix]\nenabled = true\n");
    project.write("A, b/日本.swift", "protocol Loader {}\n");

    let log = Json::parse(&stdout(&project.run(&["check", "--format", "sarif"])));

    let result = &log.get("runs").items()[0].get("results").items()[0];
    let uri = result.get("locations").items()[0].get("physicalLocation").get("artifactLocation").get("uri").text();
    assert_eq!(uri, "A%2C%20b/%E6%97%A5%E6%9C%AC.swift");
}

#[test]
fn check_WithUndecidedPendingNorms_NamesThemOnStandardError() {
    let project = Project::new("pending-notice");
    project.write("A.swift", "import SwiftUI\n");

    let output = project.regula().args(["check"]).output().unwrap();

    let notice = stderr(&output);
    assert!(notice.contains("regula: pending norms are off until regula.toml decides on them"), "{notice}");
    for id in [
        "no-blocking-sleep-in-async",
        "dispatch-global-async-in-loop",
        "no-userdefaults-synchronize",
        "array-copy-in-loop",
        "stored-substring-property",
        "xcstrings-localization",
        "calayer-shadow-without-path",
        "regex-in-loop",
        "formatter-in-computed-property",
        "ephemeral-url-session",
        "unstable-identifiable-id",
        "foreach-computed-data",
        "swiftui-conditional-modifier-extension",
        "uttype-exported-declaration",
    ] {
        assert!(notice.contains(id), "{id}: {notice}");
    }
    for id in [
        "no-semaphore-async-bridge",
        "no-dispatch-sync-in-async",
        "foreach-constant-views",
        "sync-read-on-main",
        "guarded-layout-write",
        "concatenation-reassignment",
        "string-count-in-loop",
        "array-remove-first-in-loop",
        "dictionary-default-subscript",
    ] {
        assert!(!notice.contains(id), "{id} should no longer be pending: {notice}");
    }
}

fn timing_findings(text: &str, norm: &str) -> Option<usize> {
    text.lines().skip_while(|line| !line.starts_with("NORM ")).skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        (fields.next()? == norm).then(|| fields.last()?.parse().ok()).flatten()
    })
}

#[test]
fn check_WithTimingsAllAndPendingCandidates_CountsOnlyFindingsKeptAfterCrossFileLookup() {
    let project = Project::new("timings-pending");
    project.write("regula.toml", "builtins = false\n\n[norms.bool-name-prefix]\nenabled = true\n");
    project.write("Calls.swift", "let count = makeCount()\nlet active = makeFlag()\n");
    project.write("Decls.swift", "func makeCount() -> Int { 1 }\nfunc makeFlag() -> Bool { true }\n");

    for jobs in ["1", "4"] {
        let output = project.run(&["check", "--timings=all", "--jobs", jobs]);

        assert_eq!(output.status.code(), Some(0), "jobs={jobs}:\n{}", stderr(&output));
        let reported = stdout(&output).matches("[bool-name-prefix]").count();
        assert_eq!(reported, 1, "jobs={jobs}:\n{}", stdout(&output));
        assert_eq!(
            timing_findings(&stderr(&output), "bool-name-prefix"),
            Some(reported),
            "jobs={jobs}:\n{}",
            stderr(&output)
        );
    }

    project.write("Calls.swift", "let count = makeCount()\n");
    for jobs in ["1", "4"] {
        let output = project.run(&["check", "--timings=all", "--jobs", jobs]);

        assert_eq!(output.status.code(), Some(0), "jobs={jobs}:\n{}", stderr(&output));
        let reported = stdout(&output).matches("[bool-name-prefix]").count();
        assert_eq!(reported, 0, "jobs={jobs}:\n{}", stdout(&output));
        assert_eq!(timing_findings(&stderr(&output), "bool-name-prefix"), Some(0), "jobs={jobs}:\n{}", stderr(&output));
    }
}

#[test]
fn check_WithTimingsAllAndCrossFileUnlessQueries_CountsOnlyFindingsKeptAfterResolution() {
    let dispatch = Project::new("timings-unless-dispatch");
    dispatch.write("regula.toml", "builtins = false\n\n[norms.no-dispatch-sync-in-async]\nenabled = true\n");
    dispatch.write(
        "Caller.swift",
        "func run(_ queue: DispatchQueue) async {\n  runLater {\n    queue.sync { work() }\n  }\n  runNow {\n    queue.sync { work() }\n  }\n}\n",
    );
    dispatch.write(
        "Helpers.swift",
        "func runLater(_ body: @escaping () -> Void) {}\nfunc runNow(_ body: () -> Void) { body() }\n",
    );

    for jobs in ["1", "4"] {
        let output = dispatch.run(&["check", "--timings=all", "--jobs", jobs]);

        assert_eq!(output.status.code(), Some(0), "jobs={jobs}:\n{}", stderr(&output));
        let reported = stdout(&output).matches("[no-dispatch-sync-in-async]").count();
        assert_eq!(reported, 1, "jobs={jobs}:\n{}", stdout(&output));
        assert_eq!(
            timing_findings(&stderr(&output), "no-dispatch-sync-in-async"),
            Some(reported),
            "jobs={jobs}:\n{}",
            stderr(&output)
        );
    }

    let semaphore = Project::new("timings-unless-semaphore");
    semaphore.write("regula.toml", "builtins = false\n\n[norms.no-semaphore-async-bridge]\nenabled = true\n");
    semaphore.write(
        "Bridge.swift",
        "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n}\n",
    );

    for jobs in ["1", "4"] {
        let output = semaphore.run(&["check", "--timings=all", "--jobs", jobs]);

        assert_eq!(output.status.code(), Some(0), "jobs={jobs}:\n{}", stderr(&output));
        let reported = stdout(&output).matches("[no-semaphore-async-bridge]").count();
        assert_eq!(reported, 1, "jobs={jobs}:\n{}", stdout(&output));
        assert_eq!(
            timing_findings(&stderr(&output), "no-semaphore-async-bridge"),
            Some(reported),
            "jobs={jobs}:\n{}",
            stderr(&output)
        );
    }

    semaphore.write(
        "Shadow.swift",
        "struct DispatchSemaphore {\n  init(value: Int) {}\n  func wait() {}\n  func signal() {}\n}\n",
    );

    for jobs in ["1", "4"] {
        let output = semaphore.run(&["check", "--timings=all", "--jobs", jobs]);

        assert_eq!(output.status.code(), Some(0), "jobs={jobs}:\n{}", stderr(&output));
        let reported = stdout(&output).matches("[no-semaphore-async-bridge]").count();
        assert_eq!(reported, 0, "jobs={jobs}:\n{}", stdout(&output));
        assert_eq!(
            timing_findings(&stderr(&output), "no-semaphore-async-bridge"),
            Some(0),
            "jobs={jobs}:\n{}",
            stderr(&output)
        );
    }
}

#[test]
fn check_WithTimingsAllAndInlineSuppression_CountsSuppressedFindingsButNotDroppedCandidates() {
    let project = Project::new("timings-suppression");
    project.write(
        "regula.toml",
        "builtins = false\n\n[norms.bool-name-prefix]\nenabled = true\n\n[norms.redundant-suppression]\nenabled = true\n",
    );
    project.write(
        "Calls.swift",
        "// regula:disable-next-line bool-name-prefix\nlet count = makeCount()\n// regula:disable-next-line bool-name-prefix\nlet active = makeFlag()\n",
    );
    project.write("Decls.swift", "func makeCount() -> Int { 1 }\nfunc makeFlag() -> Bool { true }\n");

    for jobs in ["1", "4"] {
        let output = project.run(&["check", "--timings=all", "--jobs", jobs]);

        assert_eq!(output.status.code(), Some(0), "jobs={jobs}:\n{}", stderr(&output));
        assert_eq!(stdout(&output).matches("[bool-name-prefix]").count(), 0, "jobs={jobs}:\n{}", stdout(&output));
        assert_eq!(stdout(&output).matches("[redundant-suppression]").count(), 1, "jobs={jobs}:\n{}", stdout(&output));
        assert_eq!(timing_findings(&stderr(&output), "bool-name-prefix"), Some(1), "jobs={jobs}:\n{}", stderr(&output));
        assert_eq!(
            timing_findings(&stderr(&output), "redundant-suppression"),
            Some(1),
            "jobs={jobs}:\n{}",
            stderr(&output)
        );
    }
}
