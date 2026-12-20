#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

mod support;

use support::{Project, stderr, stdout};

const NO_SILENT_TRY: &str = "no-silent-try";
const NO_PERIODIC_TIMER: &str = "no-periodic-timer";

fn check_only(name: &str, config: &str, files: &[(&str, &str)], norm: &str) -> Vec<serde_json::Value> {
    let project = Project::temporary(name);
    project.write("regula.toml", config);
    for &(path, source) in files {
        project.write(path, source);
    }
    let output = project.run(&["check", "--format", "json", "--only", norm]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    stdout(&output)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("valid JSON line"))
        .collect()
}

fn check_default(name: &str, config: &str, source: &str, norm: &str) -> Vec<serde_json::Value> {
    let project = Project::temporary(name);
    project.write("regula.toml", config);
    project.write("Sources/App/Sample.swift", source);
    let output = project.run(&["check", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    stdout(&output)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("valid JSON line"))
        .filter(|entry: &serde_json::Value| entry.get("norm").and_then(|v| v.as_str()) == Some(norm))
        .collect()
}

#[test]
fn noSilentTry_IsOffByDefault() {
    let source = r#"
func load() throws -> Int { 1 }
func run() {
  _ = try? load()
}
"#;
    let findings = check_default("no-silent-try-default-off", "", source, NO_SILENT_TRY);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn noSilentTry_FlagsDisallowedTryOptionalExpressions() {
    let source = r#"
struct Stream {
  func open() throws {}
  func close() throws -> Int { 0 }
  func close(force: Bool) throws {}
  func close(handler: () -> Void) throws {}
}
func a() throws -> Int { 1 }
func b() throws -> Int { 2 }
func open() throws -> Int { 3 }
func run(stream: Stream) async {
  var x: Int?
  _ = try? stream.open()
  _ = try? stream.close(force: true)
  _ = try? a() + b()
  let _ = (try? stream.close()) ?? 0
  _ = try? stream.close() ?? 0
  x = try? stream.close() ?? 0
  _ = try? (stream.close() ?? 0)
  _ = try? await open()
  _ = try? (try? stream.close())
  _ = try? stream.close()!
  _ = try? stream.close { }
  _ = try? stream.close().byteWidth
  _ = "\(try? open())"
  _ = x
}
"#;
    let findings = check_only("no-silent-try-flags", "", &[("Sources/App/Sample.swift", source)], NO_SILENT_TRY);
    let lines: Vec<u64> = findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(lines, vec![13, 14, 15, 17, 18, 19, 20, 21, 22, 23, 24, 25], "{findings:#?}");
}

#[test]
fn noSilentTry_IgnoresRegularTryForceTryStringsAndComments() {
    let source = r#"
func load() throws -> Int { 1 }
func run() throws {
  _ = try load()
  _ = try! load()
  let text = "try? load()"
  // try? load()
  /* try? load() */
  _ = text
}
"#;
    let findings = check_only("no-silent-try-ignores", "", &[("Sources/App/Sample.swift", source)], NO_SILENT_TRY);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn noSilentTry_AllowsDefaultCloseAcrossLinesCommentsParensAndAwait() {
    let source = r#"
struct Stream {
  func close() throws {}
  func close() async throws {}
}
func close() throws {}
struct Holder {
  let stream: Stream
  func run(opt: Stream?) async {
    var result: ()?
    try? stream.close()
    try?
      stream.close()
    try? /* cleanup */ stream.close()
    try? (stream.close())
    try? await stream.close()
    try? (await stream.close())
    try? await (stream.close())
    try? close()
    try? opt?.close()
    try? self.stream.close()
    let _: () = (try? stream.close()) ?? ()
    result = try? stream.close()
    _ = result
  }
}
"#;
    let findings = check_only("no-silent-try-allowed", "", &[("Sources/App/Sample.swift", source)], NO_SILENT_TRY);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn noSilentTry_RespectsAllowedCallsOption() {
    let source = r#"
struct Resource {
  func close() throws {}
  func flush() throws {}
  func disconnect() throws {}
}
func run(_ r: Resource) {
  try? r.close()
  try? r.flush()
  try? r.disconnect()
}
"#;
    let custom = "[norms.no-silent-try]\nallowed_calls = [\"flush\", \"disconnect\"]\n";
    let custom_findings =
        check_only("no-silent-try-custom-opt", custom, &[("Sources/App/Sample.swift", source)], NO_SILENT_TRY);
    let custom_lines: Vec<u64> =
        custom_findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(custom_lines, vec![8], "{custom_findings:#?}");

    let empty = "[norms.no-silent-try]\nallowed_calls = []\n";
    let empty_findings =
        check_only("no-silent-try-empty-opt", empty, &[("Sources/App/Sample.swift", source)], NO_SILENT_TRY);
    let empty_lines: Vec<u64> = empty_findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(empty_lines, vec![8, 9, 10], "{empty_findings:#?}");
}

#[test]
fn noPeriodicTimer_IsOffByDefault() {
    let source = r#"
import Foundation
func start() {
  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in }
}
"#;
    let findings = check_default("no-periodic-timer-default-off", "", source, NO_PERIODIC_TIMER);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn noPeriodicTimer_FlagsTimerScheduledTimerOverloads() {
    let source = r#"
import Foundation
class Target: NSObject {
  @objc func tick(_ timer: Timer) {}
}
func start(target: Target, shouldRepeat: Bool, invocation: Any) {
  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true, block: { _ in })
  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in }
  _ = Timer.scheduledTimer(timeInterval: 1.0, target: target, selector: #selector(Target.tick(_:)), userInfo: nil, repeats: true)
  _ = Timer.scheduledTimer(timeInterval: 1.0, invocation: invocation, repeats: true)
  _ = Foundation.Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in }
  _ = NSTimer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in }
  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: shouldRepeat) { _ in }
  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: (shouldRepeat || false)) { _ in }
}
"#;
    let findings =
        check_only("no-periodic-timer-scheduled", "", &[("Sources/App/Sample.swift", source)], NO_PERIODIC_TIMER);
    let lines: Vec<u64> = findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(lines, vec![7, 8, 9, 10, 11, 12, 13, 14], "{findings:#?}");
}

#[test]
fn noPeriodicTimer_FlagsTimerInitOverloads() {
    let source = r#"
import Foundation
class Target: NSObject {
  @objc func tick(_ timer: Timer) {}
}
func create(target: Target, date: Date, flag: Bool) {
  _ = Timer(timeInterval: 1.0, repeats: true, block: { _ in })
  _ = Timer(timeInterval: 1.0, repeats: true) { _ in }
  _ = Timer(timeInterval: 1.0, target: target, selector: #selector(Target.tick(_:)), userInfo: nil, repeats: true)
  _ = Timer(fire: date, interval: 1.0, repeats: true) { _ in }
  _ = Timer(fireAt: date, interval: 1.0, target: target, selector: #selector(Target.tick(_:)), userInfo: nil, repeats: true)
  _ = Timer.init(timeInterval: 1.0, repeats: true) { _ in }
  _ = Foundation.Timer(timeInterval: 1.0, repeats: true) { _ in }
  _ = NSTimer(timeInterval: 1.0, repeats: true) { _ in }
  _ = Timer(timeInterval: 1.0, repeats: flag) { _ in }
}
"#;
    let findings = check_only("no-periodic-timer-init", "", &[("Sources/App/Sample.swift", source)], NO_PERIODIC_TIMER);
    let lines: Vec<u64> = findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(lines, vec![7, 8, 9, 10, 11, 12, 13, 14, 15], "{findings:#?}");
}

#[test]
fn noPeriodicTimer_FlagsCombineTimerPublish() {
    let source = r#"
import Foundation
import Combine
func publish() {
  _ = Timer.publish(every: 1.0, on: .main, in: .common)
  _ = Timer.publish(every: 1.0, tolerance: 0.1, on: .main, in: .common, options: nil)
  _ = Foundation.Timer.publish(every: 2.0, on: .main, in: .default)
}
"#;
    let findings =
        check_only("no-periodic-timer-publish", "", &[("Sources/App/Sample.swift", source)], NO_PERIODIC_TIMER);
    let lines: Vec<u64> = findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(lines, vec![5, 6, 7], "{findings:#?}");
}

#[test]
fn noPeriodicTimer_FlagsDispatchSourceTimerRepeating() {
    let source = r#"
import Dispatch
func schedule(queue: DispatchQueue, interval: DispatchTimeInterval) {
  let ds = DispatchSource.makeTimerSource(queue: queue)
  ds.schedule(deadline: .now(), repeating: .seconds(1))
  ds.schedule(deadline: .now(), repeating: .seconds(1), leeway: .milliseconds(100))
  ds.schedule(deadline: .now(), repeating: 1.0)
  ds.schedule(deadline: .now(), repeating: 0.0)
  ds.schedule(wallDeadline: .now(), repeating: .milliseconds(500))
  ds.schedule(wallDeadline: .now(), repeating: interval, leeway: .never)
}
"#;
    let findings =
        check_only("no-periodic-timer-dispatch", "", &[("Sources/App/Sample.swift", source)], NO_PERIODIC_TIMER);
    let lines: Vec<u64> = findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(lines, vec![5, 6, 7, 8, 9, 10], "{findings:#?}");
}

#[test]
fn noPeriodicTimer_ExcludesOneShotTimersAndNestedLabels() {
    let source = r#"
import Foundation
import Dispatch
func makeDeadline(repeating: Bool) -> DispatchTime { .now() }
func makeHelper(repeats: Bool) {}
class Target: NSObject {
  @objc func tick(_ timer: Timer) {}
}
func oneShot(target: Target, date: Date, queue: DispatchQueue) {
  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: false) { _ in }
  _ = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: (false)) { _ in }
  _ = Timer.scheduledTimer(timeInterval: 1.0, target: target, selector: #selector(Target.tick(_:)), userInfo: nil, repeats: false)
  _ = Timer(timeInterval: 1.0, repeats: false) { _ in }
  _ = Timer(fire: date, interval: 0, repeats: false) { _ in }
  let ds = DispatchSource.makeTimerSource(queue: queue)
  ds.schedule(deadline: .now() + 1.0)
  ds.schedule(deadline: .now() + 1.0, leeway: .milliseconds(100))
  ds.schedule(wallDeadline: .now() + 1.0)
  ds.schedule(deadline: .now(), repeating: .never)
  ds.schedule(deadline: .now(), repeating: (.never))
  ds.schedule(deadline: .now(), repeating: DispatchTimeInterval.never)
  ds.schedule(deadline: .now(), repeating: Dispatch.DispatchTimeInterval.never)
  ds.schedule(deadline: .now(), repeating: .infinity)
  ds.schedule(deadline: .now(), repeating: Double.infinity)
  ds.schedule(deadline: .now(), repeating: Swift.Double.infinity)
  ds.schedule(deadline: .now(), repeating: (Double.infinity))
  ds.schedule(deadline: makeDeadline(repeating: true))
  makeHelper(repeats: true)
  let s = "Timer.publish(every: 1.0, on: .main, in: .common)"
  // Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in }
  _ = s
}
"#;
    let findings =
        check_only("no-periodic-timer-oneshot", "", &[("Sources/App/Sample.swift", source)], NO_PERIODIC_TIMER);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn noPeriodicTimer_IgnoresShadowedTimerSameFileAndCrossFile() {
    let same_file = r#"
struct Timer {
  static func scheduledTimer(withTimeInterval: Double, repeats: Bool, block: () -> Void) {}
  static func publish(every: Double) {}
  init(timeInterval: Double, repeats: Bool, block: () -> Void) {}
}
struct NSTimer {
  static func scheduledTimer(withTimeInterval: Double, repeats: Bool, block: () -> Void) {}
}
func run() {
  Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) {}
  Timer.publish(every: 1.0)
  _ = Timer(timeInterval: 1.0, repeats: true) {}
  NSTimer.scheduledTimer(withTimeInterval: 1.0, repeats: true) {}
}
"#;
    let same_findings =
        check_only("no-periodic-timer-shadow-same", "", &[("Sources/App/Sample.swift", same_file)], NO_PERIODIC_TIMER);
    assert!(same_findings.is_empty(), "{same_findings:#?}");

    let cross_def = r#"
struct Timer {
  static func scheduledTimer(withTimeInterval: Double, repeats: Bool, block: () -> Void) {}
}
struct Foundation {
  struct Timer {
    static func publish(every: Double) {}
  }
}
"#;
    let cross_use = r#"
func run() {
  Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) {}
  Foundation.Timer.publish(every: 1.0)
}
"#;
    let cross_findings = check_only(
        "no-periodic-timer-shadow-cross",
        "",
        &[("Sources/App/Defs.swift", cross_def), ("Sources/App/Use.swift", cross_use)],
        NO_PERIODIC_TIMER,
    );
    assert!(cross_findings.is_empty(), "{cross_findings:#?}");
}

#[test]
fn noPeriodicTimer_HandlesMultilineAndComments() {
    let source = r#"
import Foundation
import Dispatch
func run(queue: DispatchQueue) {
  _ = Timer.scheduledTimer(
    withTimeInterval: 1.0,
    /* repeating */ repeats: true
  ) { _ in }
  let ds = DispatchSource.makeTimerSource(queue: queue)
  ds.schedule(
    deadline: .now(),
    /* periodic */ repeating: .seconds(5)
  )
}
"#;
    let findings =
        check_only("no-periodic-timer-multiline", "", &[("Sources/App/Sample.swift", source)], NO_PERIODIC_TIMER);
    let lines: Vec<u64> = findings.iter().filter_map(|f| f.get("line").and_then(|v| v.as_u64())).collect();
    assert_eq!(lines, vec![5, 10], "{findings:#?}");
}
