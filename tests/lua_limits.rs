#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::time::{Duration, Instant};
use support::{Project, stderr, stdout};

const SPIN: &str = "regula.norm { id = \"spin\", check = function(file) while true do end end }\n";
const FINE: &str = "regula.norm { id = \"fine\", check = function(file) file:report { start = 0, finish = 0, message = \"seen\" } end }\n";
const EAT: &str = "regula.norm { id = \"eat\", check = function(file) local t = {} while true do t[#t + 1] = ('x'):rep(100000) .. #t end end }\n";

impl Project {
    fn new(name: &str, config: &str, lua: &str, files: usize) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", &format!("builtins = false\nlua = [\"norms.lua\"]\n{config}\n"));
        project.write("norms.lua", lua);
        for index in 0..files {
            project.write(&format!("F{index}.swift"), &format!("let a = {index}\n"));
        }
        project
    }
}

#[test]
fn check_WithNormsInTwoFiles_KeepsTheirGlobalsAndTheLibrariesApart() {
    let project = Project::new("isolated", "", "", 1);
    project.write("regula.toml", "builtins = false\nlua = [\"a.lua\", \"b.lua\"]\n");
    project.write(
        "a.lua",
        "local function seen() return 'a' end\nfunction helper() return seen() end\nregula.norm { id = \"a\", check = function(file) shared = 1 file:report { start = 0, finish = 0, message = helper() } end }\n",
    );
    project.write(
        "b.lua",
        "regula.norm { id = \"b\", check = function(file) file:report { start = 0, finish = 0, message = tostring(shared) .. ' ' .. tostring(helper) .. ' ' .. ('x'):upper() } end }\nregula.norm { id = \"c\", check = function(file) local ok = pcall(function() string.upper = nil end) local shared = pcall(function() regula.norm = nil end) file:report { start = 0, finish = 0, message = tostring(ok) .. ' ' .. tostring(shared) .. ' ' .. tostring(rawset) .. ' ' .. tostring(regula.File) } end }\n",
    );

    let output = project.run(&["check", "--jobs", "1"]);

    let out = stdout(&output);
    assert!(out.contains("warning[a] a\n"), "{out}");
    assert!(out.contains("warning[b] nil nil X\n"), "{out}");
    assert!(out.contains("warning[c] false false nil nil\n"), "{out}");
}

#[test]
fn check_WithANormThatWalksALibrary_CannotChangeItForTheOthers() {
    let project = Project::new("walked", "", "", 1);
    project.write("regula.toml", "builtins = false\nlua = [\"a.lua\", \"b.lua\"]\n");
    project.write(
        "a.lua",
        "regula.norm { id = \"a\", check = function(file) local _, real = pairs(string) local names = 0 for name in pairs(string) do names = names + 1 end if type(real) == \"table\" then real.upper = nil end file:report { start = 0, finish = 0, message = tostring(real) .. ' ' .. tostring(names > 10) } end }\n",
    );
    project.write(
        "b.lua",
        "regula.norm { id = \"b\", check = function(file) file:report { start = 0, finish = 0, message = ('x'):upper() .. ' ' .. tostring(string.upper ~= nil) } end }\n",
    );

    let output = project.run(&["check", "--jobs", "1"]);

    let out = stdout(&output);
    assert!(out.contains("warning[a] nil true\n"), "{out}");
    assert!(out.contains("warning[b] X true\n"), "{out}");
}

#[test]
fn check_WithANormThatRaisesTheOutOfMemoryText_ReportsItAsAFailingNorm() {
    let lua = "regula.norm { id = \"liar\", check = function(file) error(\"not enough memory\") end }\n";
    let project = Project::new("liar", "", lua, 1);

    let output = project.run(&["check"]);

    let message = stderr(&output);
    assert_eq!(output.status.code(), Some(3), "{message}");
    assert!(!message.contains("lua_max_memory"), "{message}");
}

#[test]
fn check_WithAMessageHoldingControlCharacters_KeepsEachFindingOnOneLine() {
    let lua = "regula.norm { id = \"split\", check = function(file) file:report { start = 0, finish = 1, message = \"one\\ntwo\\27[31m\" } end }\n";
    let project = Project::new("controls", "", lua, 1);

    let text = project.run(&["check"]);
    let xcode = project.run(&["check", "--format", "xcode"]);

    assert_eq!(stdout(&text).lines().next(), Some("F0.swift:1:1: warning[split] one\\ntwo\\u{1b}[31m"));
    let xcode = stdout(&xcode);
    let line = xcode.lines().next().and_then(|line| line.rsplit_once("/F0.swift:")).map(|(_, rest)| rest);
    assert_eq!(line, Some("1:1: warning: one\\ntwo\\u{1b}[31m (split)"), "{xcode}");
}

#[test]
fn check_WithANormThatPrints_KeepsStandardOutputToTheFindings() {
    let chatty = "regula.norm { id = \"chatty\", check = function(file) print(\"seen\", 1, nil) file:report { start = 0, finish = 0, message = \"m\" } end }\n";
    let project = Project::new("print", "", chatty, 1);

    let output = project.run(&["check", "--format", "json"]);

    let out = stdout(&output);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with("{\"path\":\"F0.swift\""), "{out}");
    assert_eq!(stderr(&output), "seen\t1\tnil\n");
}

#[test]
fn check_WithAHugePattern_RefusesItAsAnInvalidPattern() {
    let huge = "regula.norm { id = \"huge\", check = function(file) regula.match('\\\\w{1000}\\\\w{1000}\\\\w{1000}', file.text) end }\n";
    let project = Project::new("huge-pattern", "", huge, 1);

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(3));
    assert!(stderr(&output).contains("invalid pattern"), "{}", stderr(&output));
}

#[test]
fn check_WithASpinningNorm_ReportsItExitsOneAndKeepsTheOtherNorm() {
    let project = Project::new("spin", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), 2);

    let output = project.run(&["check", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "F0.swift:1:1: warning[fine] seen\nF1.swift:1:1: warning[fine] seen\n2 files, 2 errors, 2 warnings, 0 fixable\n"
    );
    assert_eq!(
        stderr(&output),
        "regula: F0.swift: spin: stopped after running longer than 0.3 s (lua_timeout)\nregula: F1.swift: spin: stopped after running longer than 0.3 s (lua_timeout)\n"
    );
}

#[test]
fn check_WithANormThatStopsThreeTimes_LeavesItOutAndSaysSo() {
    let project = Project::new("three", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), 6);

    let output = project.run(&["check", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(1));
    let lines: Vec<String> = stderr(&output).lines().map(str::to_string).collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[2].ends_with("; left out for the rest of this run after 3 stops"), "{lines:?}");
    assert_eq!(stdout(&output).matches("warning[fine] seen").count(), 6);
}

#[test]
fn check_WithAMemoryHog_ReportsTheMemoryLimitAndExitsOne() {
    let project = Project::new("eat", "lua_max_memory = 16", &format!("{EAT}{FINE}"), 1);

    let output = project.run(&["check", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stderr(&output),
        "regula: F0.swift: eat: stopped after using more than 16 MiB of memory (lua_max_memory)\n"
    );
    assert!(stdout(&output).contains("warning[fine] seen"));
}

#[test]
fn check_WithTheJsonFormatAndAStoppedNorm_ReportsTheStopOnStandardOutputOnly() {
    let project = Project::new("json", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), 1);

    let output = project.run(&["check", "--jobs", "1", "--format", "json"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output).lines().count(), 2, "{}", stdout(&output));
    assert!(stdout(&output).contains("\"norm\":\"fine\""), "{}", stdout(&output));
    assert!(stdout(&output).contains("\"limit\":\"lua_timeout\""), "{}", stdout(&output));
    assert_eq!(stderr(&output), "");
}

#[test]
fn check_WithSeveralThreadsAndASpinningNorm_StopsItAndKeepsEveryFile() {
    let project = Project::new("threads", "lua_timeout = 0.3", &format!("{SPIN}{FINE}"), 12);

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output).matches("warning[fine] seen").count(), 12);
    let reports = stderr(&output).lines().filter(|line| line.contains("spin: stopped")).count();
    assert!((3..=12).contains(&reports), "{reports}");
}

#[test]
fn check_WithBothLimitsZero_LetsAShortLoopAndABigAllocationFinish() {
    let lua = "regula.norm { id = \"slow\", check = function(file) local t0 = os.clock() while os.clock() - t0 < 0.6 do end local s = ('x'):rep(24 * 1024 * 1024) file:report { start = 0, finish = 0, message = tostring(#s) } end }\n";
    let limited = Project::new("zero-on", "lua_timeout = 0.3\nlua_max_memory = 16", lua, 1);
    let unlimited = Project::new("zero-off", "lua_timeout = 0\nlua_max_memory = 0", lua, 1);

    let stopped = limited.run(&["check", "--jobs", "1"]);
    let finished = unlimited.run(&["check", "--jobs", "1"]);

    assert_eq!(stopped.status.code(), Some(1));
    assert!(stderr(&stopped).contains("slow: stopped after"), "{}", stderr(&stopped));
    assert_eq!(finished.status.code(), Some(0));
    assert_eq!(stderr(&finished), "");
    assert!(stdout(&finished).contains("warning[slow] 25165824"), "{}", stdout(&finished));
}

macro_rules! bad_limit_values {
    ($($test:ident: $config:expr => $message:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let config = $config;
                let project = Project::new(stringify!($test), config, FINE, 1);

                let output = project.run(&["check"]);

                assert_eq!(output.status.code(), Some(2), "{config}");
                assert!(stderr(&output).contains($message), "{config}: {}", stderr(&output));
            }
        )*
    };
}

bad_limit_values! {
    check_WithANegativeLuaTimeout_ExitsTwoNamingTheKey: "lua_timeout = -1" => "lua_timeout takes a number of seconds",
    check_WithAStringLuaTimeout_ExitsTwoNamingTheKey: "lua_timeout = \"5\"" => "lua_timeout takes a number of seconds",
    check_WithABooleanLuaTimeout_ExitsTwoNamingTheKey: "lua_timeout = true" => "lua_timeout takes a number of seconds",
    check_WithANegativeLuaMaxMemory_ExitsTwoNamingTheKey: "lua_max_memory = -1" => "lua_max_memory takes a whole number of MiB",
    check_WithAStringLuaMaxMemory_ExitsTwoNamingTheKey: "lua_max_memory = \"256\"" => "lua_max_memory takes a whole number of MiB",
    check_WithAFractionalLuaMaxMemory_ExitsTwoNamingTheKey: "lua_max_memory = 1.5" => "lua_max_memory takes a whole number of MiB",
}

#[test]
fn check_WithAnUninterruptibleCFunction_TheWatchdogStopsTheWholeRunWithExitOne() {
    let lua =
        "regula.norm { id = \"stuck\", check = function(file) return #(('a'):rep(3000)):find('.-.-.-.-.-b') end }\n";
    let project = Project::new("watchdog", "lua_timeout = 0.3", lua, 1);

    let started = Instant::now();
    let output = project.run(&["check", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(started.elapsed() < Duration::from_secs(30));
    let message = stderr(&output);
    assert!(message.contains("F0.swift: stuck: still running past twice its 0.3 s time limit"), "{message}");
    assert!(message.contains("the whole run stops"), "{message}");
}

#[test]
fn check_WhenTheWatchdogStopsTheRun_KeepsTheFindingsOfTheFilesBefore() {
    let lua = "regula.norm { id = \"stuck\", check = function(file) if file.path == \"F1.swift\" then file:type_kind(\"X\") return #(('a'):rep(3000)):find('.-.-.-.-.-b') end file:report { start = 0, finish = 1, message = \"seen\" } end }\n";
    let project = Project::new("watchdog-output", "lua_timeout = 0.3", lua, 2);

    let output = project.run(&["check", "--jobs", "1", "--format", "json"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("\"path\":\"F0.swift\""), "{stdout}");
}

#[test]
fn fix_WithAStoppedNorm_StillAppliesTheOtherFixesAndLeavesTheFileIntact() {
    let lua = format!(
        "{SPIN}regula.norm {{ id = \"rename\", autocorrect = \"safe\", check = function(file) local at = file.text:find(\"a\", 1, true) if at then file:report {{ start = at - 1, finish = at, message = \"m\", fix = {{ start = at - 1, finish = at, text = \"b\" }} }} end end }}\n"
    );
    let project = Project::new("fix", "lua_timeout = 0.3", &lua, 1);
    project.write("F0.swift", "let a = 1\n");

    let output = project.run(&["fix", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(project.read("F0.swift"), "let b = 1\n");
    assert!(stderr(&output).contains("spin: stopped after running longer than 0.3 s"), "{}", stderr(&output));
}

#[test]
fn fix_WithAStoppedNormThatOffersAFix_DoesNotApplyIt() {
    let lua = "regula.norm { id = \"spin\", autocorrect = \"safe\", check = function(file) file:report { start = 0, finish = 3, message = \"m\", fix = { start = 0, finish = 3, text = \"var\" } } while true do end end }\n";
    let project = Project::new("fix-spin", "lua_timeout = 0.3", lua, 1);

    let output = project.run(&["fix", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(project.read("F0.swift"), "let a = 0\n");
}

#[test]
fn check_WithAnEndlessLoopAtTheTopOfANormFile_ExitsTwoNamingTheFile() {
    let project = Project::new("load", "lua_timeout = 0.3", "while true do end\n", 1);

    let output = project.run(&["check", "--jobs", "1"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("norms.lua"), "{}", stderr(&output));
    assert!(stderr(&output).contains("0.3 s (lua_timeout)"), "{}", stderr(&output));
}

#[test]
fn check_WithAnOrdinaryNormUnderTheDefaultLimits_PrintsNothingExtra() {
    let project = Project::new("ordinary", "", FINE, 3);

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stderr(&output), "");
    assert_eq!(stdout(&output).matches("warning[fine] seen").count(), 3);
}
