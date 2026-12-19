#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use serde_json::Value;
use std::process::Output;
use support::{Project, stderr, stdout};

const COPY: &str = r#"regula.norm {
  id = "duplicate-imports",
  description = "LUA COPY",
  severity = "error",
  autocorrect = "safe",
  options = { word = "string" },
  check = function(file)
    file:report { start = 0, finish = 0, message = "LUA COPY", fix = { start = 0, finish = 0, text = "let luaCopy = 0\n" } }
  end,
  examples = { valid = { "let a = 1\n" } },
}
"#;

const CUSTOM: &str = r#"regula.norm {
  id = "custom-lua",
  description = "Import SwiftUI rather than UIKit",
  check = function(file)
    for _, token in ipairs(file.tokens) do
      if token.text == "UIKit" then
        file:report { node = token, message = "Import SwiftUI instead of UIKit." }
      end
    end
  end,
  examples = { valid = { "import SwiftUI\n" }, invalid = { "import UIKit\n" } },
}
"#;

const LUA: &str = "lua = [\"norms.lua\"]\n";
const A: &str = "import Foundation\nimport Foundation\n";
const B: &str = "import UIKit\nimport UIKit\nlet b = 1\n";
const C: &str = "let c = 1\n";

const FINDINGS: &str = concat!(
    "A.swift:2:1: warning[duplicate-imports] Remove this duplicate import of `Foundation`. (fixable)\n",
    "B.swift:1:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n",
    "B.swift:2:1: warning[duplicate-imports] Remove this duplicate import of `UIKit`. (fixable)\n",
    "B.swift:2:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n",
);

const CUSTOM_FINDINGS: &str = concat!(
    "B.swift:1:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n",
    "B.swift:2:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n",
);

fn copy_and_custom() -> String {
    format!("{COPY}{CUSTOM}")
}

fn fixture(project: &Project, config: &str, lua: &str) {
    project.write("regula.toml", config);
    project.write("norms.lua", lua);
    project.write("A.swift", A);
    project.write("B.swift", B);
    project.write("C.swift", C);
    let _ = std::fs::remove_file(project.root.join("regula.todo.toml"));
}

fn written(project: &Project) -> Vec<(&'static str, Option<String>)> {
    ["regula.toml", "regula.todo.toml", "A.swift", "B.swift", "C.swift"]
        .into_iter()
        .map(|name| (name, std::fs::read_to_string(project.root.join(name)).ok()))
        .collect()
}

fn warning(project: &Project, file: &str, id: &str) -> String {
    let path = project.root.canonicalize().unwrap().join(file);
    let path = path.display();
    format!(
        "regula: the Lua norm {id:?} in {path} has the id of a built-in norm, which takes its place and runs only when it is enabled; rename the Lua norm or remove it from {path}\n"
    )
}

fn run(project: &Project, arguments: &[&str], jobs: &str, input: Option<&str>) -> Output {
    let arguments = [arguments, &["--jobs", jobs]].concat();
    match input {
        Some(input) => project.run_with_input(&arguments, input),
        None => project.run(&arguments),
    }
}

fn assert_same(serial: &Output, parallel: &Output) {
    assert_eq!(stdout(serial), stdout(parallel), "--jobs 1 and --jobs 4");
    assert_eq!(stderr(serial), stderr(parallel), "--jobs 1 and --jobs 4");
    assert_eq!(serial.status.code(), parallel.status.code(), "--jobs 1 and --jobs 4");
}

struct Runs {
    without: Output,
    with: Output,
}

fn runs_in(project: &Project, config: &str, arguments: &[&str], input: Option<&str>) -> Runs {
    let mut outputs = Vec::new();
    let mut files = Vec::new();
    for lua in [CUSTOM.to_string(), copy_and_custom()] {
        for jobs in ["1", "4"] {
            fixture(project, config, &lua);
            outputs.push(run(project, arguments, jobs, input));
            files.push(written(project));
        }
    }
    assert_same(&outputs[0], &outputs[1]);
    assert_same(&outputs[2], &outputs[3]);
    assert_eq!(files[0], files[1], "--jobs 1 and --jobs 4 without the copy");
    assert_eq!(files[2], files[3], "--jobs 1 and --jobs 4 with the copy");
    assert_eq!(files[3], files[1], "with and without the copy");
    let with = outputs.pop().unwrap();
    let without = outputs.swap_remove(1);
    Runs { without, with }
}

fn runs(name: &str, config: &str, arguments: &[&str]) -> (Project, Runs) {
    let project = Project::temporary(name);
    let runs = runs_in(&project, config, arguments, None);
    (project, runs)
}

fn both_jobs(project: &Project, arguments: &[&str]) -> Output {
    let serial = run(project, arguments, "1", None);
    let parallel = run(project, arguments, "4", None);
    assert_same(&serial, &parallel);
    parallel
}

#[test]
fn check_WithALuaNormOfABuiltInId_PrintsTheBuiltInFindingsAndOneWarning() {
    let (project, runs) = runs("check", LUA, &["check"]);

    assert_eq!(stdout(&runs.with), format!("{FINDINGS}3 files, 0 errors, 4 warnings, 2 fixable\n"));
    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
    assert_eq!(runs.without.status.code(), Some(0));
}

fn sources(project: &Project, lua: &str) {
    project.write("regula.toml", LUA);
    project.write("norms.lua", lua);
    for index in 0..12 {
        project.write(&format!("Sources/File{index:02}.swift"), "import Foundation\nimport Foundation\nimport UIKit\n");
    }
}

fn sources_text(custom: bool) -> String {
    let findings: String = (0..12)
        .map(|index| {
            let duplicate = format!(
                "Sources/File{index:02}.swift:2:1: warning[duplicate-imports] Remove this duplicate import of `Foundation`. (fixable)\n"
            );
            let uikit = format!("Sources/File{index:02}.swift:3:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n");
            if custom { duplicate + &uikit } else { duplicate }
        })
        .collect();
    let warnings = if custom { 24 } else { 12 };
    format!("{findings}12 files, 0 errors, {warnings} warnings, 12 fixable\n")
}

#[test]
fn check_WithALuaNormOfABuiltInIdAndJobs_WarnsOnceAndPrintsTheSameFindings() {
    let project = Project::temporary("jobs");
    sources(&project, CUSTOM);
    let without = project.run(&["check", "--jobs", "1"]);
    sources(&project, &copy_and_custom());
    let warned = warning(&project, "norms.lua", "duplicate-imports");

    for jobs in ["1", "2", "8"] {
        let check = project.run(&["check", "--jobs", jobs]);

        assert_eq!(stdout(&check), sources_text(true), "--jobs {jobs}");
        assert_eq!(stdout(&check), stdout(&without), "--jobs {jobs}");
        assert_eq!(stderr(&check), warned, "--jobs {jobs}");
        assert_eq!(check.status.code(), Some(0), "--jobs {jobs}");
    }
}

#[test]
fn check_WithALuaNormOfABuiltInIdAndJobs_RunsEachLuaFileOncePerWorker() {
    let project = Project::temporary("jobs-runs");
    let warned = warning(&project, "norms.lua", "duplicate-imports");
    let ran = "ran norms.lua\n";

    sources(&project, &format!("print(\"ran norms.lua\")\n{}", copy_and_custom()));
    let with_custom: Vec<Output> = ["1", "2", "8"].iter().map(|jobs| project.run(&["check", "--jobs", jobs])).collect();
    sources(&project, &format!("print(\"ran norms.lua\")\n{COPY}"));
    let copy_alone: Vec<Output> = ["1", "2", "8"].iter().map(|jobs| project.run(&["check", "--jobs", jobs])).collect();

    assert_eq!(stderr(&with_custom[0]), format!("{ran}{warned}"));
    assert_eq!(stderr(&with_custom[1]), format!("{ran}{warned}{}", ran.repeat(2)));
    assert_eq!(stderr(&with_custom[2]), format!("{ran}{warned}{}", ran.repeat(8)));
    for check in &with_custom {
        assert_eq!(stdout(check), sources_text(true));
        assert_eq!(check.status.code(), Some(0));
    }
    for check in &copy_alone {
        assert_eq!(stderr(check), format!("{ran}{warned}"));
        assert_eq!(stdout(check), sources_text(false));
        assert_eq!(check.status.code(), Some(0));
    }
}

#[test]
fn fix_WithALuaNormOfABuiltInId_AppliesOnlyTheBuiltInFix() {
    let (project, runs) = runs("fix", LUA, &["fix"]);

    assert_eq!(
        stdout(&runs.with),
        "B.swift:1:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n\
         3 files, 2 changed by 2 fixes; 0 errors, 1 warnings left\n"
    );
    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
    assert_eq!(runs.without.status.code(), Some(0));
    assert_eq!(project.read("A.swift"), "import Foundation\n");
    assert_eq!(project.read("B.swift"), "import UIKit\nlet b = 1\n");
    assert_eq!(project.read("C.swift"), C);
}

#[test]
fn fix_WithALuaNormOfABuiltInIdAndStdin_PrintsTheBuiltInFix() {
    let project = Project::temporary("fix-stdin");

    let runs = runs_in(&project, LUA, &["fix", "--stdin", "A.swift"], Some(A));

    assert_eq!(stdout(&runs.with), "import Foundation\n");
    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    assert_eq!(stderr(&runs.without), "1 files, 1 changed by 1 fixes; 0 errors, 0 warnings left\n");
    assert_eq!(
        stderr(&runs.with),
        format!("{}{}", warning(&project, "norms.lua", "duplicate-imports"), stderr(&runs.without))
    );
    assert_eq!(runs.with.status.code(), Some(0));
    assert_eq!(runs.without.status.code(), Some(0));
    assert_eq!(project.read("A.swift"), A);
}

#[test]
fn check_WithALuaNormOfABuiltInIdAndStdin_PrintsTheBuiltInFindings() {
    let project = Project::temporary("check-stdin");

    let runs = runs_in(&project, LUA, &["check", "--stdin", "B.swift"], Some(B));

    assert_eq!(
        stdout(&runs.with),
        "B.swift:1:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n\
         B.swift:2:1: warning[duplicate-imports] Remove this duplicate import of `UIKit`. (fixable)\n\
         B.swift:2:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n\
         1 files, 0 errors, 3 warnings, 1 fixable\n"
    );
    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
    assert_eq!(runs.without.status.code(), Some(0));
}

const TODO: &str = "# This configuration was generated by\n\
                    # `regula todo`\n\
                    # using regula 0.0.0.\n\
                    # The point is for the user to remove these entries\n\
                    # one by one as the findings are removed from the code base.\n\
                    # Note that changes in the inspected code, or installation of new\n\
                    # versions of regula, may require this file to be generated again.\n\
                    # Paths are relative to the root the configuration names.\n\
                    \n\
                    # Offense count: 2\n\
                    [norms.custom-lua]\n\
                    exclude = [\n  \"B.swift\",\n]\n\
                    \n\
                    # Offense count: 2\n\
                    # This norm supports safe autocorrection (regula fix).\n\
                    [norms.duplicate-imports]\n\
                    exclude = [\n  \"A.swift\",\n  \"B.swift\",\n]\n";

#[test]
fn todo_WithALuaNormOfABuiltInId_ShelvesTheBuiltInFindings() {
    let (project, runs) = runs("todo", LUA, &["todo"]);
    let check = both_jobs(&project, &["check", "--strict"]);

    let root = project.root.canonicalize().unwrap();
    assert_eq!(
        stdout(&runs.with),
        format!(
            "Created {}.\nAdded inheritance from `regula.todo.toml` in `{}`.\n3 files, 4 findings shelved under 2 norms\n",
            root.join("regula.todo.toml").display(),
            root.join("regula.toml").display()
        )
    );
    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
    assert_eq!(runs.without.status.code(), Some(0));
    assert_eq!(project.read("regula.todo.toml"), TODO);
    assert_eq!(project.read("regula.toml"), "inherit = [\"regula.todo.toml\"]\n\nlua = [\"norms.lua\"]\n");
    assert_eq!(stdout(&check), "3 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stderr(&check), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(check.status.code(), Some(0));
}

#[test]
fn test_WithALuaNormOfABuiltInId_RunsTheBuiltInExamples() {
    let (project, named) = runs("test-named", LUA, &["test", "duplicate-imports", "custom-lua"]);
    let (every_project, every) = runs("test-every", LUA, &["test"]);

    assert_eq!(
        stdout(&named.with),
        "PASS duplicate-imports (20 examples)\nPASS custom-lua (2 examples)\n2 norms, 2 passed, 0 failed\n"
    );
    assert_eq!(stdout(&named.with), stdout(&named.without));
    assert_eq!(stderr(&named.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&named.without), "");
    assert_eq!(named.with.status.code(), Some(0));
    let text = stdout(&every.with);
    let passed = text.lines().filter(|line| line.starts_with("PASS ")).count();
    assert_eq!(text.lines().count(), passed + 1, "{text}");
    assert_eq!(text.lines().last(), Some(format!("{passed} norms, {passed} passed, 0 failed").as_str()));
    assert_eq!(text.lines().filter(|line| line.starts_with("PASS duplicate-imports (")).count(), 1, "{text}");
    assert_eq!(text, stdout(&every.without));
    assert_eq!(stderr(&every.with), warning(&every_project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&every.without), "");
    assert_eq!(every.with.status.code(), Some(0));
}

#[test]
fn hook_WithALuaNormOfABuiltInId_ChecksTheStagedFilesWithTheBuiltIn() {
    let project = Project::temporary("hook");
    project.git(&["init", "--quiet"]);
    fixture(&project, LUA, CUSTOM);
    project.git(&["add", "A.swift", "B.swift"]);

    let runs = runs_in(&project, LUA, &["hook", "git", "pre-commit"], None);

    assert_eq!(stdout(&runs.with), format!("{FINDINGS}2 files, 0 errors, 4 warnings, 2 fixable\n"));
    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
    assert_eq!(runs.without.status.code(), Some(0));
}

#[test]
fn check_WithALuaNormOfABuiltInIdAndJson_KeepsStandardOutputTheSameJson() {
    let (project, runs) = runs("json", LUA, &["check", "--format", "json"]);

    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    let findings: Vec<Value> = stdout(&runs.with).lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let findings: Vec<(&str, u64, &str, &str, &str, bool)> = findings
        .iter()
        .map(|finding| {
            (
                finding["path"].as_str().unwrap(),
                finding["line"].as_u64().unwrap(),
                finding["norm"].as_str().unwrap(),
                finding["severity"].as_str().unwrap(),
                finding["message"].as_str().unwrap(),
                finding["fixable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        findings,
        [
            ("A.swift", 2, "duplicate-imports", "warning", "Remove this duplicate import of `Foundation`.", true),
            ("B.swift", 1, "custom-lua", "warning", "Import SwiftUI instead of UIKit.", false),
            ("B.swift", 2, "duplicate-imports", "warning", "Remove this duplicate import of `UIKit`.", true),
            ("B.swift", 2, "custom-lua", "warning", "Import SwiftUI instead of UIKit.", false),
        ]
    );
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
}

#[test]
fn check_WithALuaNormOfABuiltInIdAndSarif_KeepsStandardOutputTheSameSarif() {
    let (project, runs) = runs("sarif", LUA, &["check", "--format", "sarif"]);

    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    let sarif: Value = serde_json::from_str(&stdout(&runs.with)).unwrap();
    let run = &sarif["runs"][0];
    let rules: Vec<(&str, &str)> = run["tool"]["driver"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| (rule["id"].as_str().unwrap(), rule["defaultConfiguration"]["level"].as_str().unwrap()))
        .filter(|(id, _)| ["duplicate-imports", "custom-lua"].contains(id))
        .collect();
    let results: Vec<(&str, &str, &str)> = run["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|result| {
            (
                result["ruleId"].as_str().unwrap(),
                result["level"].as_str().unwrap(),
                result["message"]["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(rules, [("duplicate-imports", "warning"), ("custom-lua", "warning")]);
    assert_eq!(
        results,
        [
            ("duplicate-imports", "warning", "Remove this duplicate import of `Foundation`."),
            ("custom-lua", "warning", "Import SwiftUI instead of UIKit."),
            ("duplicate-imports", "warning", "Remove this duplicate import of `UIKit`."),
            ("custom-lua", "warning", "Import SwiftUI instead of UIKit."),
        ]
    );
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
}

#[test]
fn check_WithALuaNormOfABuiltInIdAndGithub_KeepsStandardOutputTheSameAnnotations() {
    let (project, runs) = runs("github", LUA, &["check", "--format", "github"]);

    assert_eq!(
        stdout(&runs.with),
        "::warning file=A.swift,line=2,col=1,endLine=2,endColumn=18,title=regula duplicate-imports::Remove this duplicate import of `Foundation`. (fixable)\n\
         ::warning file=B.swift,line=1,col=8,endLine=1,endColumn=13,title=regula custom-lua::Import SwiftUI instead of UIKit.\n\
         ::warning file=B.swift,line=2,col=1,endLine=2,endColumn=13,title=regula duplicate-imports::Remove this duplicate import of `UIKit`. (fixable)\n\
         ::warning file=B.swift,line=2,col=8,endLine=2,endColumn=13,title=regula custom-lua::Import SwiftUI instead of UIKit.\n"
    );
    assert_eq!(stdout(&runs.with), stdout(&runs.without));
    assert_eq!(stderr(&runs.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&runs.without), "");
    assert_eq!(runs.with.status.code(), Some(0));
}

#[test]
fn check_WithALuaFileDeclaringACopyAndACustomNorm_RunsTheCustomNorm() {
    let project = Project::temporary("custom");
    fixture(&project, LUA, &format!("{CUSTOM}{COPY}"));

    let check = both_jobs(&project, &["check"]);
    let only = both_jobs(&project, &["check", "--only", "custom-lua"]);

    assert_eq!(stdout(&check), format!("{FINDINGS}3 files, 0 errors, 4 warnings, 2 fixable\n"));
    assert_eq!(stderr(&check), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(check.status.code(), Some(0));
    assert_eq!(stdout(&only), format!("{CUSTOM_FINDINGS}3 files, 0 errors, 2 warnings, 0 fixable\n"));
    assert_eq!(stderr(&only), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(only.status.code(), Some(0));
}

#[test]
fn check_WithALuaNormOfABuiltInIdFromAnInheritedConfig_NamesTheInheritedFile() {
    let project = Project::temporary("inherit");
    fixture(&project, "inherit = [\"shared/base.toml\"]\nlua = [\"norms.lua\"]\n", CUSTOM);
    project.write("shared/base.toml", "lua = [\"lua/copy.lua\"]\n");
    project.write("shared/lua/copy.lua", COPY);

    let check = both_jobs(&project, &["check"]);

    assert_eq!(stdout(&check), format!("{FINDINGS}3 files, 0 errors, 4 warnings, 2 fixable\n"));
    assert_eq!(stderr(&check), warning(&project, "shared/lua/copy.lua", "duplicate-imports"));
    assert_eq!(check.status.code(), Some(0));
}

#[test]
fn check_WithALuaFileThatDeclaresOtherNorms_SaysToRenameOrRemoveTheNormNotTheFile() {
    let project = Project::temporary("advice");
    fixture(&project, LUA, &copy_and_custom());
    let shadowed = both_jobs(&project, &["check"]);
    project.write("norms.lua", &format!("{}{CUSTOM}", COPY.replace("\"duplicate-imports\"", "\"lua-copy\"")));
    let renamed = both_jobs(&project, &["check"]);
    project.write("norms.lua", CUSTOM);
    let removed = both_jobs(&project, &["check"]);

    assert_eq!(stdout(&shadowed), format!("{FINDINGS}3 files, 0 errors, 4 warnings, 2 fixable\n"));
    assert_eq!(stderr(&shadowed), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(shadowed.status.code(), Some(0));
    assert_eq!(
        stdout(&renamed),
        "A.swift:1:1: error[lua-copy] LUA COPY (fixable)\n\
         A.swift:2:1: warning[duplicate-imports] Remove this duplicate import of `Foundation`. (fixable)\n\
         B.swift:1:1: error[lua-copy] LUA COPY (fixable)\n\
         B.swift:1:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n\
         B.swift:2:1: warning[duplicate-imports] Remove this duplicate import of `UIKit`. (fixable)\n\
         B.swift:2:8: warning[custom-lua] Import SwiftUI instead of UIKit.\n\
         C.swift:1:1: error[lua-copy] LUA COPY (fixable)\n\
         3 files, 3 errors, 4 warnings, 5 fixable\n"
    );
    assert_eq!(stderr(&renamed), "");
    assert_eq!(renamed.status.code(), Some(1));
    assert_eq!(stdout(&removed), format!("{FINDINGS}3 files, 0 errors, 4 warnings, 2 fixable\n"));
    assert_eq!(stderr(&removed), "");
    assert_eq!(removed.status.code(), Some(0));
}

const FINAL_CLASS_COPY: &str = "regula.norm { id = \"final-class\", severity = \"error\", check = function(file) file:report { start = 0, finish = 0, message = \"LUA COPY\" } end }\n";

#[test]
fn check_WithALuaNormOfABuiltInIdThatIsOff_SaysTheBuiltInRunsOnlyWhenEnabled() {
    let project = Project::temporary("off");
    project.write("norms.lua", FINAL_CLASS_COPY);
    project.write("Store.swift", "class Store {}\n");
    project.write("regula.toml", LUA);
    let off = both_jobs(&project, &["check"]);
    project.write("regula.toml", &format!("{LUA}[norms.final-class]\nenabled = true\n"));
    let on = both_jobs(&project, &["check"]);
    let disabled = Project::temporary("off-disabled");
    fixture(&disabled, &format!("{LUA}[norms.duplicate-imports]\nenabled = false\n"), COPY);
    let check = both_jobs(&disabled, &["check"]);

    assert_eq!(stdout(&off), "1 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stderr(&off), warning(&project, "norms.lua", "final-class"));
    assert_eq!(off.status.code(), Some(0));
    assert_eq!(
        stdout(&on),
        "Store.swift:1:7: warning[final-class] Mark `Store` `final`; if a test double subclasses it, give it a protocol instead.\n\
         1 files, 0 errors, 1 warnings, 0 fixable\n"
    );
    assert_eq!(stderr(&on), warning(&project, "norms.lua", "final-class"));
    assert_eq!(on.status.code(), Some(0));
    assert_eq!(stdout(&check), "3 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(stderr(&check), warning(&disabled, "norms.lua", "duplicate-imports"));
    assert_eq!(check.status.code(), Some(0));
}

const FINAL_CLASS_WITH_WORD: &str = "regula.norm { id = \"final-class\", severity = \"error\", options = { word = \"string\", allowed = \"strings\" }, check = function(file) file:report { start = 0, finish = 0, message = \"LUA COPY\" } end }\n";

fn classes(project: &Project, config: &str) {
    project.write("regula.toml", config);
    project.write("norms.lua", FINAL_CLASS_WITH_WORD);
    project.write("Store.swift", "class Store {}\n");
    project.write("Cache.swift", "class Cache {}\n");
    project.write("View.swift", "class View {}\n");
}

fn left_out(project: &Project, table: &str, key: &str) -> String {
    let path = project.root.canonicalize().unwrap().join("norms.lua");
    format!(
        "regula: regula.toml: {table}: {key} is an option of the skipped Lua norm \"final-class\" in {}, not of the built-in norm, so it is left out\n",
        path.display()
    )
}

#[test]
fn check_WithAnOptionOnlyTheSkippedLuaNormDeclares_LeavesItOutAndWarns() {
    let project = Project::temporary("lua-option");
    classes(
        &project,
        "lua = [\"norms.lua\"]\n\n[norms.final-class]\nenabled = true\nallowed = [\"Store\"]\nword = \"x\"\n\n\
         [[overrides]]\nfiles = [\"Cache.swift\"]\n\n[overrides.norms.final-class]\nseverity = \"error\"\nword = \"y\"\n",
    );

    let check = both_jobs(&project, &["check"]);
    let explain = project.run(&["explain", "final-class"]);

    assert_eq!(
        stdout(&check),
        "Cache.swift:1:7: error[final-class] Mark `Cache` `final`; if a test double subclasses it, give it a protocol instead.\n\
         View.swift:1:7: warning[final-class] Mark `View` `final`; if a test double subclasses it, give it a protocol instead.\n\
         3 files, 1 errors, 1 warnings, 0 fixable\n"
    );
    let warned = format!(
        "{}{}{}",
        warning(&project, "norms.lua", "final-class"),
        left_out(&project, "norms.final-class", "word"),
        left_out(&project, "overrides[0].norms.final-class", "word")
    );
    assert_eq!(stderr(&check), warned);
    assert_eq!(check.status.code(), Some(1));
    assert_eq!(explain.status.code(), Some(0));
    assert_eq!(stderr(&explain), warned);
    assert_eq!(stdout(&explain).lines().filter(|line| line.contains("word")).count(), 0, "{}", stdout(&explain));
    assert_eq!(
        stdout(&explain).lines().filter(|line| line.contains("allowed = [\"Store\"]")).count(),
        1,
        "{}",
        stdout(&explain)
    );
}

#[test]
fn check_WithReportUnusedTodoAndAnOptionOnlyTheSkippedLuaNormDeclares_WarnsOnce() {
    let project = Project::temporary("lua-option-todo");
    fixture(
        &project,
        "inherit = [\"regula.todo.toml\"]\nlua = [\"norms.lua\"]\n\n[norms.duplicate-imports]\nword = \"x\"\n",
        &copy_and_custom(),
    );
    project.write("regula.todo.toml", "[norms.custom-lua]\nexclude = [\"B.swift\"]\n");

    let check = both_jobs(&project, &["check", "--report-unused-todo"]);

    let path = project.root.canonicalize().unwrap().join("norms.lua");
    let left_out = format!(
        "regula: regula.toml: norms.duplicate-imports: word is an option of the skipped Lua norm \"duplicate-imports\" in {}, not of the built-in norm, so it is left out\n",
        path.display()
    );
    assert_eq!(stderr(&check), format!("{}{left_out}", warning(&project, "norms.lua", "duplicate-imports")));
    assert_eq!(check.status.code(), Some(0), "{}", stdout(&check));
}

#[test]
fn check_WithATodoEntryOfTheShadowedIdAndAnOptionOnlyTheLuaNormDeclares_NamesTheOptionsFileOnce() {
    let project = Project::temporary("lua-option-todo-same-norm");
    fixture(
        &project,
        "inherit = [\"regula.todo.toml\"]\nlua = [\"norms.lua\"]\n\n[norms.duplicate-imports]\nword = \"x\"\n",
        &copy_and_custom(),
    );
    project.write("regula.todo.toml", "[norms.duplicate-imports]\nexclude = [\"B.swift\"]\n");

    let unused = both_jobs(&project, &["check", "--report-unused-todo"]);
    let check = both_jobs(&project, &["check"]);

    let path = project.root.canonicalize().unwrap().join("norms.lua");
    let warned = format!(
        "{}regula: regula.toml: norms.duplicate-imports: word is an option of the skipped Lua norm \"duplicate-imports\" in {}, not of the built-in norm, so it is left out\n",
        warning(&project, "norms.lua", "duplicate-imports"),
        path.display()
    );
    assert_eq!(stderr(&unused), warned);
    assert_eq!(unused.status.code(), Some(0), "{}", stdout(&unused));
    assert_eq!(stderr(&check), warned);
}

#[test]
fn check_WithAnOptionNeitherNormDeclares_StillExitsTwo() {
    let project = Project::temporary("lua-option-unknown");
    classes(&project, "lua = [\"norms.lua\"]\n\n[norms.final-class]\nenabled = true\nbogus = 1\n");

    let check = both_jobs(&project, &["check"]);

    assert_eq!(stdout(&check), "");
    assert_eq!(
        stderr(&check),
        format!(
            "{}regula: regula.toml: norms.final-class: bogus is not an option of final-class; its options are allowed, enforced_style, supported_styles, besides enabled, severity, include, exclude, fix, inherit_mode\n",
            warning(&project, "norms.lua", "final-class")
        )
    );
    assert_eq!(check.status.code(), Some(2));
}

#[test]
fn check_WithALuaNormOfABuiltInIdAndItsSettings_AppliesThemToTheBuiltIn() {
    let raise = "[norms.duplicate-imports]\nseverity = \"error\"\nexclude = [\"B.swift\"]\n";
    let (project, raised) = runs("settings", &format!("{LUA}{raise}"), &["check"]);
    let (disabled_project, disabled) =
        runs("disabled", &format!("{LUA}[norms.duplicate-imports]\nenabled = false\n"), &["check"]);

    assert_eq!(
        stdout(&raised.with),
        format!(
            "A.swift:2:1: error[duplicate-imports] Remove this duplicate import of `Foundation`. (fixable)\n\
             {CUSTOM_FINDINGS}3 files, 1 errors, 2 warnings, 1 fixable\n"
        )
    );
    assert_eq!(stdout(&raised.with), stdout(&raised.without));
    assert_eq!(stderr(&raised.with), warning(&project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&raised.without), "");
    assert_eq!(raised.with.status.code(), Some(1));
    assert_eq!(raised.without.status.code(), Some(1));
    assert_eq!(stdout(&disabled.with), format!("{CUSTOM_FINDINGS}3 files, 0 errors, 2 warnings, 0 fixable\n"));
    assert_eq!(stdout(&disabled.with), stdout(&disabled.without));
    assert_eq!(stderr(&disabled.with), warning(&disabled_project, "norms.lua", "duplicate-imports"));
    assert_eq!(stderr(&disabled.without), "");
    assert_eq!(disabled.with.status.code(), Some(0));
    assert_eq!(disabled.without.status.code(), Some(0));
}
