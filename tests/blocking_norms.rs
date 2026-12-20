#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stdout};

const LOADER: &str = "func load() -> Int {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n  return 1\n}\n\nfunc read(_ queue: DispatchQueue) async {\n  queue.sync { work() }\n}\n";

const OTHER: &str = "final class Cache {\n  var items: [Int] = []\n  func first() -> Int {\n    let value = try! load()\n    print(value)\n    return items.count - 1\n  }\n}\n";

const BRIDGE: &str = "no-semaphore-async-bridge";

const SYNC: &str = "no-dispatch-sync-in-async";

const BRIDGE_JSON: &str = r#"{"path":"Sources/App/Loader.swift","line":7,"column":3,"end_line":7,"end_column":19,"severity":"warning","norm":"no-semaphore-async-bridge","message":"Do not block on `semaphore` for work a `Task` signals; make the caller `async` and await the work, or bridge with `withCheckedContinuation`.","fixable":false,"url":"https://corrupt952.github.io/regula/#norm-no-semaphore-async-bridge"}"#;

const SYNC_JSON: &str = r#"{"path":"Sources/App/Loader.swift","line":12,"column":3,"end_line":12,"end_column":24,"severity":"warning","norm":"no-dispatch-sync-in-async","message":"Do not call `sync` on a `DispatchQueue` in async code; it blocks a thread of the cooperative pool until the queue runs the closure. Isolate the state with an actor, or `await` an async API.","fixable":false,"url":"https://corrupt952.github.io/regula/#norm-no-dispatch-sync-in-async"}"#;

const BRIDGE_TEXT: &str = "Sources/App/Loader.swift:7:3: warning[no-semaphore-async-bridge] Do not block on `semaphore` for work a `Task` signals; make the caller `async` and await the work, or bridge with `withCheckedContinuation`.";

const SYNC_TEXT: &str = "Sources/App/Loader.swift:12:3: warning[no-dispatch-sync-in-async] Do not call `sync` on a `DispatchQueue` in async code; it blocks a thread of the cooperative pool until the queue runs the closure. Isolate the state with an actor, or `await` an async API.";

const NOTICE: &str =
    "regula: pending norms are off until regula.toml decides on them (their own table, or pending_norms): ";

fn project(name: &str, config: &str) -> Project {
    let project = Project::temporary(name);
    project.write("regula.toml", config);
    project.write("Sources/App/Loader.swift", LOADER);
    project.write("Sources/App/Other.swift", OTHER);
    project
}

fn json(project: &Project, arguments: &[&str]) -> Vec<String> {
    let output = project.run(&[&["check", "--format", "json"], arguments].concat());
    assert_eq!(output.status.code(), Some(0), "{}", support::stderr(&output));
    stdout(&output).lines().map(str::to_string).collect()
}

fn blocking(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter(|line| [BRIDGE, SYNC].iter().any(|norm| line.contains(&format!(r#""norm":"{norm}""#))))
        .cloned()
        .collect()
}

fn blocking_notice(stderr: &str) -> String {
    stderr
        .lines()
        .map(|line| match line.strip_prefix(NOTICE) {
            Some(names) => {
                let names: Vec<&str> = names.split(", ").filter(|name| [BRIDGE, SYNC].contains(name)).collect();
                format!("{NOTICE}{}\n", names.join(", "))
            }
            None => format!("{line}\n"),
        })
        .collect()
}

fn others(lines: &[String]) -> Vec<String> {
    let blocking = blocking(lines);
    lines.iter().filter(|line| !blocking.contains(line)).cloned().collect()
}

fn unfiltered_stderr(project: &Project, arguments: &[&str]) -> String {
    let output = project.regula().args(arguments).output().unwrap();
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn check_WithoutADecision_LeavesBothNormsOffAndNamesThemOnStandardError() {
    let project = project("undecided", "");

    let lines = json(&project, &[]);
    let notice = unfiltered_stderr(&project, &["check"]);

    assert_eq!(blocking(&lines), Vec::<String>::new());
    assert_eq!(blocking_notice(&notice), format!("{NOTICE}{BRIDGE}, {SYNC}\n"));
}

#[test]
fn check_WithEnablePending_ReportsBothNormsAtTheirExactRanges() {
    let project = project("enable-flag", "");

    let lines = json(&project, &["--enable-pending"]);
    let text = stdout(&project.run(&["check", "--enable-pending"]));

    let text_lines: Vec<&str> = text
        .lines()
        .filter(|line| [BRIDGE, SYNC].iter().any(|norm| line.contains(&format!("warning[{norm}]"))))
        .collect();

    assert_eq!(blocking(&lines), [BRIDGE_JSON, SYNC_JSON]);
    assert_eq!(text_lines, [BRIDGE_TEXT, SYNC_TEXT]);
    assert_eq!(unfiltered_stderr(&project, &["check", "--enable-pending"]), "");
}

#[test]
fn check_WithPendingNormsEnabledInTheConfiguration_ReportsBothNorms() {
    let project = project("enable-config", "pending_norms = \"enable\"\n");

    assert_eq!(blocking(&json(&project, &[])), [BRIDGE_JSON, SYNC_JSON]);
    assert_eq!(unfiltered_stderr(&project, &["check"]), "");
}

#[test]
fn check_WithPendingNormsDisabled_ReportsNeitherAndPrintsNoNotice() {
    let configured = project("disable-config", "pending_norms = \"disable\"\n");
    let flagged = project("disable-flag", "");

    assert_eq!(blocking(&json(&configured, &[])), Vec::<String>::new());
    assert_eq!(unfiltered_stderr(&configured, &["check"]), "");
    assert_eq!(blocking(&json(&flagged, &["--disable-pending"])), Vec::<String>::new());
    assert_eq!(unfiltered_stderr(&flagged, &["check", "--disable-pending"]), "");
}

#[test]
fn check_WithOneNormEnabledInItsTable_ReportsOnlyThatNormAndNamesTheOther() {
    let bridge = project("table-bridge", "[norms.no-semaphore-async-bridge]\nenabled = true\n");
    let sync = project("table-sync", "[norms.no-dispatch-sync-in-async]\nenabled = true\n");

    assert_eq!(blocking(&json(&bridge, &[])), [BRIDGE_JSON]);
    assert_eq!(blocking_notice(&unfiltered_stderr(&bridge, &["check"])), format!("{NOTICE}{SYNC}\n"));
    assert_eq!(blocking(&json(&sync, &[])), [SYNC_JSON]);
    assert_eq!(blocking_notice(&unfiltered_stderr(&sync, &["check"])), format!("{NOTICE}{BRIDGE}\n"));
}

#[test]
fn check_WithATableThatTurnsANormOff_LeavesItOffWithoutTheNotice() {
    let project = project("table-off", "[norms.no-semaphore-async-bridge]\nenabled = false\n");

    assert_eq!(blocking(&json(&project, &[])), Vec::<String>::new());
    assert_eq!(blocking_notice(&unfiltered_stderr(&project, &["check"])), format!("{NOTICE}{SYNC}\n"));
}

#[test]
fn check_WithOnly_RunsThePendingNormItNames() {
    let project = project("only", "");

    let bridge = json(&project, &["--only", BRIDGE]);
    let sync = json(&project, &["--only", SYNC]);
    let both = json(&project, &["--only", &format!("{BRIDGE},{SYNC}")]);

    assert_eq!(blocking(&bridge), [BRIDGE_JSON]);
    assert_eq!(others(&bridge), Vec::<String>::new());
    assert_eq!(blocking(&sync), [SYNC_JSON]);
    assert_eq!(others(&sync), Vec::<String>::new());
    assert_eq!(blocking(&both), [BRIDGE_JSON, SYNC_JSON]);
    assert_eq!(unfiltered_stderr(&project, &["check", "--only", BRIDGE]), "");
}

#[test]
fn check_WithExcept_LeavesTheNamedPendingNormOff() {
    let flagged = project("except-flag", "");
    let configured = project("except-config", "pending_norms = \"enable\"\n");

    assert_eq!(blocking(&json(&flagged, &["--enable-pending", "--except", SYNC])), [BRIDGE_JSON]);
    assert_eq!(blocking(&json(&flagged, &["--enable-pending", "--except", BRIDGE])), [SYNC_JSON]);
    assert_eq!(blocking(&json(&configured, &["--except", &format!("{BRIDGE},{SYNC}")])), Vec::<String>::new());
}

#[test]
fn check_WithBothNormsOn_LeavesTheOtherNormsOutputUnchanged() {
    let project = project("others", "");

    let off = json(&project, &[]);
    let on = json(&project, &["--enable-pending"]);
    let text_off = stdout(&project.run(&["check"]));
    let text_on_without_them =
        stdout(&project.run(&["check", "--enable-pending", "--except", &format!("{BRIDGE},{SYNC}")]));

    assert!(!others(&off).is_empty());
    assert_eq!(others(&on), off);
    assert_eq!(text_on_without_them, text_off);
}

#[test]
fn check_WithOneJobOrEight_PrintsTheSameOutput() {
    let project = project("jobs", "");
    for number in 0..24 {
        project.write(&format!("Sources/App/Loader{number}.swift"), LOADER);
        project.write(&format!("Sources/App/Other{number}.swift"), OTHER);
    }

    let serial = json(&project, &["--enable-pending", "--jobs", "1"]);
    let parallel = json(&project, &["--enable-pending", "--jobs", "8"]);
    let serial_text = stdout(&project.run(&["check", "--enable-pending", "--jobs", "1"]));
    let parallel_text = stdout(&project.run(&["check", "--enable-pending", "--jobs", "8"]));

    assert_eq!(blocking(&serial).len(), 50);
    assert_eq!(serial, parallel);
    assert_eq!(serial_text, parallel_text);
}

#[test]
fn fix_WithBothNormsOn_ChangesNoFile() {
    let project = project("fix", "");

    let safe = project.run(&["fix", "--enable-pending", "--only", &format!("{BRIDGE},{SYNC}")]);
    let unsafe_fix = project.run(&["fix", "--unsafe", "--enable-pending", "--only", &format!("{BRIDGE},{SYNC}")]);
    let diff = project.run(&["fix", "--diff", "--enable-pending", "--only", &format!("{BRIDGE},{SYNC}")]);

    assert_eq!(safe.status.code(), Some(0), "{}", support::stderr(&safe));
    assert_eq!(unsafe_fix.status.code(), Some(0), "{}", support::stderr(&unsafe_fix));
    assert_eq!(stdout(&diff), "");
    assert_eq!(project.read("Sources/App/Loader.swift"), LOADER);
    assert_eq!(blocking(&json(&project, &["--enable-pending"])), [BRIDGE_JSON, SYNC_JSON]);
}

#[test]
fn check_WithTheBridgeInTestFiles_LeavesThemOutByDefault() {
    let project = project("test-files", "");
    for path in ["Tests/AppTests/LoaderTests.swift", "Sources/AppTests/Helper.swift", "Sources/App/LoaderTests.swift"] {
        project.write(path, LOADER);
    }

    let lines = json(&project, &["--only", BRIDGE]);

    assert_eq!(blocking(&lines), [BRIDGE_JSON]);
}

#[test]
fn check_WithReportMainSyncOutsideAsync_ReportsMainAsyncAndWaitToo() {
    let project = Project::temporary("main-async-and-wait");
    project.write(
        "regula.toml",
        "[norms.no-dispatch-sync-in-async]\nenabled = true\nreport_main_sync_outside_async = true\n",
    );
    project.write(
        "Sources/App/Main.swift",
        "func f() {\n  DispatchQueue.main.sync { a() }\n  DispatchQueue.main.asyncAndWait { b() }\n}\n",
    );

    let lines = json(&project, &["--only", SYNC]);

    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("`DispatchQueue.main.sync` deadlocks"), "{}", lines[0]);
    assert!(lines[1].contains("`DispatchQueue.main.asyncAndWait` deadlocks"), "{}", lines[1]);
}

#[test]
fn check_WithNoBlockingSleepInAsyncEnabled_ReportsAsyncAndMainActorCallsAndChecksTests() {
    let project = Project::temporary("blocking-sleep");
    project.write("regula.toml", "[norms.no-blocking-sleep-in-async]\nenabled = true\n");
    project.write(
        "Sources/App/Sleeper.swift",
        "func waitAsync() async {\n  usleep(500)\n}\n\n@MainActor\nfunc waitMain() {\n  Darwin.sleep(1)\n}\n",
    );
    project.write("Tests/AppTests/SleeperTests.swift", "func testWait() async {\n  sleep(1)\n}\n");

    let lines = json(&project, &["--only", "no-blocking-sleep-in-async"]);

    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains(r#""path":"Sources/App/Sleeper.swift""#), "{}", lines[0]);
    assert!(lines[0].contains("Replace it with `try await Task.sleep(for: ...)`."), "{}", lines[0]);
    assert!(lines[1].contains(r#""path":"Sources/App/Sleeper.swift""#), "{}", lines[1]);
    assert!(lines[1].contains("blocks the main thread"), "{}", lines[1]);
    assert!(lines[2].contains(r#""path":"Tests/AppTests/SleeperTests.swift""#), "{}", lines[2]);
}
