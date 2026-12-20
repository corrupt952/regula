#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

const LOG_ONLY_CATCH: &str = "log-only-catch";
const DISPATCH_GLOBAL_IN_LOOP: &str = "dispatch-global-async-in-loop";
const EPHEMERAL_URL_SESSION: &str = "ephemeral-url-session";
const CALAYER_SHADOW_WITHOUT_PATH: &str = "calayer-shadow-without-path";

fn check_only(name: &str, config: &str, source: &str, norm: &str) -> Vec<serde_json::Value> {
    let project = Project::temporary(name);
    project.write("regula.toml", config);
    project.write("Sources/App/Sample.swift", source);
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
fn logOnlyCatch_IsOffByDefault() {
    let source = r#"
func load() {
  do { try fetch() } catch { print(error) }
}
"#;
    let findings = check_default("log-catch-default-off", "", source, LOG_ONLY_CATCH);
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn logOnlyCatch_FlagsPrintDebugPrintDumpNSLogOsLogAndLoggerCalls() {
    let source = r#"
import Foundation
import os

func load(_ logger: Logger) {
  do { try f() } catch { print(error) }
  do { try f() } catch { debugPrint(error) }
  do { try f() } catch { dump(error) }
  do { try f() } catch { NSLog("err: %@", error.localizedDescription) }
  do { try f() } catch { os_log("err: %{public}@", error.localizedDescription) }
  do { try f() } catch {
    logger.log("failed")
    logger.error("details")
  }
  do { try f() } catch let e {
    log.warning("warn: \(e)")
  }
  do { try f() } catch {
    Logger.shared.critical("boom")
  }
  do { try f() } catch {
    Logger(subsystem: "a", category: "b").fault("fault")
  }
  do { try f() } catch is CancellationError {
    logger.trace("cancelled")
  }
  do { try f() } catch {
    logger.info("info")
    logger.debug("debug")
    logger.notice("notice")
  }
}
"#;
    let findings = check_only("log-catch-flags", "", source, LOG_ONLY_CATCH);
    assert_eq!(findings.len(), 11, "{findings:#?}");
}

#[test]
fn logOnlyCatch_AllowsEmptyCommentsPropagationStateChangeAndCallbacks() {
    let source = r#"
import Foundation
import os

func load(_ logger: Logger, _ onError: (Error) -> Void) throws {
  var failed = false
  do { try f() } catch { }
  do { try f() } catch {
    // intentional best-effort cache refresh
    print(error)
  }
  do { try f() } catch {
    print(error)
    throw error
  }
  do { try f() } catch {
    logger.error("\(error)")
    return
  }
  do { try f() } catch {
    logger.error("\(error)")
    failed = true
  }
  do { try f() } catch {
    logger.error("\(error)")
    onError(error)
  }
  do { try f() } catch {
    other.error("\(error)")
  }
  _ = failed
}
"#;
    let findings = check_only("log-catch-allows", "", source, LOG_ONLY_CATCH);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn logOnlyCatch_RespectsLoggersAndAllowCommentOptions() {
    let source = r#"
func load(_ telemetry: Telemetry) {
  do { try f() } catch { telemetry.error("err") }
  do { try f() } catch {
    // acknowledged
    telemetry.info("info")
  }
}
"#;
    let config = "[norms.log-only-catch]\nenabled = true\nloggers = [\"telemetry\"]\nallow_comment = false\n";
    let findings = check_only("log-catch-options", config, source, LOG_ONLY_CATCH);
    assert_eq!(findings.len(), 2, "{findings:#?}");
    for finding in &findings {
        let msg = finding.get("message").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!msg.contains("comment"), "{msg}");
    }

    let default_findings = check_only(
        "log-catch-default-msg",
        "",
        "func load() { do { try f() } catch { print(error) } }\n",
        LOG_ONLY_CATCH,
    );
    assert_eq!(default_findings.len(), 1, "{default_findings:#?}");
    let default_msg = default_findings[0].get("message").and_then(|v| v.as_str()).unwrap_or("");
    assert!(default_msg.contains("comment"), "{default_msg}");
}

#[test]
fn dispatchGlobalAsyncInLoop_FlagsGlobalAndConcurrentQueuesInLoops() {
    let source = r#"
import Dispatch

func work(_ items: [Int]) {
  let group = DispatchGroup()
  for _ in items {
    DispatchQueue.global().async { }
  }
  for _ in items {
    DispatchQueue.global(qos: .background).async(group: group) { }
  }
  let concurrent = DispatchQueue(label: "c", attributes: .concurrent)
  while items.count > 0 {
    concurrent.async { }
  }
  repeat {
    DispatchQueue(label: "d", attributes: [.concurrent, .initiallyInactive]).async { }
  } while false
  items.forEach { _ in
    DispatchQueue.global().async { }
  }
  let _ = items.map { _ in
    DispatchQueue.global().async { }
  }
  for _ in 0..<4 {
    DispatchQueue.global().async { }
  }
}
"#;
    let findings = check_only("dispatch-loop-flags", "", source, DISPATCH_GLOBAL_IN_LOOP);
    assert_eq!(findings.len(), 7, "{findings:#?}");
    for finding in &findings {
        let msg = finding.get("message").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!msg.to_lowercase().contains("slow"), "message must not say 'slow': {msg}");
        assert!(msg.contains("thread explosion"), "message must explain thread explosion: {msg}");
        assert!(
            msg.contains("concurrentPerform") && msg.contains("TaskGroup"),
            "message must suggest concurrentPerform and TaskGroup: {msg}"
        );
    }
}

#[test]
fn dispatchGlobalAsyncInLoop_AllowsMainSerialSmallRangeShadowingAndOutsideLoop() {
    let source = r#"
import Dispatch

func work(_ items: [Int], _ opt: Int?) {
  DispatchQueue.global().async { }
  let serial = DispatchQueue(label: "serial")
  for _ in items {
    DispatchQueue.main.async { }
    serial.async { }
    DispatchQueue.global().asyncAfter(deadline: .now() + 1) { }
    DispatchQueue.concurrentPerform(iterations: 1) { _ in }
  }
  for _ in 0..<3 {
    DispatchQueue.global().async { }
  }
  for _ in 0...2 {
    DispatchQueue.global().async { }
  }
  _ = opt.map { _ in
    DispatchQueue.global().async { }
  }
  for _ in items {
    let callback: () -> Void = {
      DispatchQueue.global().async { }
    }
    _ = callback
  }
}

struct Shadowed {
  struct DispatchQueue {
    static func global() -> DispatchQueue { DispatchQueue() }
    func async(_ block: () -> Void) {}
  }
  func run(_ items: [Int]) {
    for _ in items {
      DispatchQueue.global().async { }
    }
  }
}
"#;
    let findings = check_only("dispatch-loop-allows", "", source, DISPATCH_GLOBAL_IN_LOOP);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn dispatchGlobalAsyncInLoop_RespectsMinIterationsOption() {
    let source = r#"
import Dispatch

func work() {
  for _ in 0..<3 {
    DispatchQueue.global().async { }
  }
}
"#;
    let config = "[norms.dispatch-global-async-in-loop]\nmin_iterations = 2\n";
    let findings = check_only("dispatch-loop-min-iter", config, source, DISPATCH_GLOBAL_IN_LOOP);
    assert_eq!(findings.len(), 1, "{findings:#?}");
}

#[test]
fn ephemeralUrlSession_FlagsUninvalidatedNonEscapingSessions() {
    let source = r#"
import Foundation

final class Delegate: NSObject, URLSessionDelegate {}

func fetch(_ url: URL) async throws {
  let session = URLSession(configuration: .default)
  let _ = try await session.data(from: url)

  let delegated = URLSession(configuration: .ephemeral, delegate: Delegate(), delegateQueue: nil)
  let _ = try await delegated.data(from: url)

  let _ = try await URLSession(configuration: .default).data(from: url)

  let _: URLSession = .init(configuration: .ephemeral)
}
"#;
    let findings = check_only("ephemeral-session-flags", "", source, EPHEMERAL_URL_SESSION);
    assert_eq!(findings.len(), 4, "{findings:#?}");
    let delegate_msg = findings[1].get("message").and_then(|v| v.as_str()).unwrap_or("");
    assert!(delegate_msg.contains("delegate"), "{delegate_msg}");
}

#[test]
fn ephemeralUrlSession_WithNilOrParenNilDelegate_UsesConnectionReuseMessage() {
    let source = r#"
import Foundation

func fetch(_ url: URL) async throws {
  let s1 = URLSession(configuration: .default, delegate: nil, delegateQueue: nil)
  let _ = try await s1.data(from: url)

  let s2 = URLSession(configuration: .ephemeral, delegate: (nil), delegateQueue: nil)
  let _ = try await s2.data(from: url)
}
"#;
    let findings = check_only("ephemeral-session-nil-delegate", "", source, EPHEMERAL_URL_SESSION);
    assert_eq!(findings.len(), 2, "{findings:#?}");
    for finding in &findings {
        let msg = finding.get("message").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!msg.contains("delegate"), "{msg}");
        assert!(msg.contains("URLSession.shared"), "{msg}");
    }
}

#[test]
fn ephemeralUrlSession_AllowsSharedInvalidatedReturnedStoredPassedAndShadowed() {
    let source = r#"
import Foundation

final class Client {
  let session: URLSession
  var optionalSession: URLSession?
  static let sharedSession = URLSession(configuration: .default)

  init() {
    self.session = URLSession(configuration: .default)
  }

  func configure() {
    let s = URLSession(configuration: .default)
    optionalSession = s
  }

  func make() -> URLSession {
    let s = URLSession(configuration: .ephemeral)
    return s
  }

  func makeDirect() -> URLSession {
    return URLSession(configuration: .default)
  }

  func passOut(_ register: (URLSession) -> Void) {
    let s = URLSession(configuration: .default)
    register(s)
  }

  func withDefer(_ url: URL) async throws {
    let s = URLSession(configuration: .default)
    defer { s.finishTasksAndInvalidate() }
    let _ = try await s.data(from: url)
  }

  func withCancel() {
    let s = URLSession(configuration: .ephemeral)
    s.invalidateAndCancel()
  }

  func useShared(_ url: URL) async throws {
    let _ = try await URLSession.shared.data(from: url)
  }

  func tempInvalidated() {
    URLSession(configuration: .default).finishTasksAndInvalidate()
  }
}

struct Shadowed {
  struct URLSession {
    struct Config { static let `default` = Config() }
    init(configuration: Config) {}
  }
  func run() {
    let _ = URLSession(configuration: .default)
  }
}
"#;
    let findings = check_only("ephemeral-session-allows", "", source, EPHEMERAL_URL_SESSION);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn calayerShadowWithoutPath_FlagsShadowConfigMissingShadowPath() {
    let source = r#"
import QuartzCore

final class BadCard {
  let layer = CALayer()
  func setup() {
    layer.shadowOpacity = 0.5
    layer.shadowRadius = 8
    layer.shadowOffset = CGSize(width: 0, height: 2)
  }
}

final class BadView {
  let view = SomeView()
  func configure() {
    view.layer?.shadowColor = nil
    view.layer?.shadowOpacity = 0.3
  }
}

func configureFree(_ layer: CALayer) {
  layer.shadowRadius = 4
}
"#;
    let findings = check_only("calayer-shadow-flags", "", source, CALAYER_SHADOW_WITHOUT_PATH);
    assert_eq!(findings.len(), 3, "{findings:#?}");
}

#[test]
fn calayerShadowWithoutPath_AllowsShadowPathDisabledShadowsAndSwiftUI() {
    let source = r#"
import QuartzCore

final class GoodCard {
  let layer = CALayer()
  func setup() {
    layer.shadowOpacity = 0.5
    layer.shadowRadius = 8
  }
  func layout() {
    layer.shadowPath = CGPath(rect: .zero, transform: nil)
  }
}

final class DisabledCard {
  let layer = CALayer()
  func clear() {
    layer.shadowOpacity = 0
    layer.shadowRadius = 0.0
    layer.shadowColor = nil
  }
}

func swiftUIStyle() {
  let _ = Text("hi").shadow(color: .black, radius: 4, x: 0, y: 2)
}

func onlyNilPath() -> Bool {
  let layer = CALayer()
  layer.shadowPath = nil
  return true
}
"#;
    let findings = check_only("calayer-shadow-allows", "", source, CALAYER_SHADOW_WITHOUT_PATH);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn calayerShadowWithoutPath_FlagsWhenShadowPathIsOnlySetToNil() {
    let source = r#"
import QuartzCore

final class NilPathCard {
  let layer = CALayer()
  func setup() {
    layer.shadowOpacity = 0.4
    layer.shadowPath = nil
  }
}
"#;
    let findings = check_only("calayer-shadow-nil-path", "", source, CALAYER_SHADOW_WITHOUT_PATH);
    assert_eq!(findings.len(), 1, "{findings:#?}");
}
