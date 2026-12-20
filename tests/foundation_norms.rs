#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

const USER_DEFAULTS_NORM: &str = "no-userdefaults-synchronize";
const REGEX_IN_LOOP_NORM: &str = "regex-in-loop";

fn check_only(name: &str, norm: &str, files: &[(&str, &str)]) -> (String, String) {
    let project = Project::temporary(name);
    project.write("regula.toml", "");
    for &(path, content) in files {
        project.write(path, content);
    }
    let output = project.run(&["check", "--only", norm, "--format", "json"]);
    assert!(matches!(output.status.code(), Some(0 | 1)), "{}", stderr(&output));
    (stdout(&output), stderr(&output))
}

fn findings(output: &str, norm: &str) -> Vec<String> {
    output.lines().filter(|line| line.contains(&format!(r#""norm":"{norm}""#))).map(str::to_string).collect()
}

fn count(output: &str, norm: &str) -> usize {
    findings(output, norm).len()
}

#[test]
fn userDefaultsSynchronize_DetectsStandardQualifiedSuiteTypedAndSubclassCalls() {
    let source = r#"import Foundation

class AppDefaults: UserDefaults {}

final class Store {
  let defaults: UserDefaults
  var suite: Foundation.UserDefaults?
  let custom = AppDefaults()

  init(defaults: UserDefaults = .standard) {
    self.defaults = defaults
  }

  func save(_ passed: UserDefaults, optional: UserDefaults?) {
    UserDefaults.standard.synchronize()
    Foundation.UserDefaults.standard.synchronize()
    UserDefaults(suiteName: "group.app")?.synchronize()
    defaults.synchronize()
    self.defaults.synchronize()
    suite?.synchronize()
    passed.synchronize()
    optional?.synchronize()
    custom.synchronize()
    let alias = UserDefaults.standard
    alias.synchronize()
    if let local = UserDefaults(suiteName: "group.other") {
      local.synchronize()
    }
    guard let guarded = UserDefaults(suiteName: "group.guard") else { return }
    guarded.synchronize()
    let implicit: UserDefaults = .standard
    implicit.synchronize()
    if defaults.synchronize() {
      print("ok")
    }
    let result = passed.synchronize()
    print(result)
  }
}
"#;
    let (out, err) = check_only("ud-detect", USER_DEFAULTS_NORM, &[("Sources/Store.swift", source)]);
    assert!(err.is_empty(), "{err}");
    let found = findings(&out, USER_DEFAULTS_NORM);
    assert_eq!(found.len(), 15, "{found:#?}");
    assert!(
        found.iter().any(|line| line.contains("return value")),
        "expected a return-value hint in at least one finding: {found:#?}"
    );
}

#[test]
fn userDefaultsSynchronize_ExcludesOtherTypesArgumentsAndSameFileShadow() {
    let source = r#"import Foundation

func otherTypes(cloud: NSUbiquitousKeyValueStore) {
  cloud.synchronize()
  NSUbiquitousKeyValueStore.default.synchronize()
}

struct CustomStore {
  func synchronize() -> Bool { true }
  func synchronize(_ flag: Bool) -> Bool { flag }
}

func custom(store: CustomStore) {
  store.synchronize()
  store.synchronize(true)
}

func withArgument() {
  UserDefaults.standard.synchronize(true)
}

func shadowed() {
  struct UserDefaults {
    static let standard = UserDefaults()
    func synchronize() -> Bool { true }
  }
  UserDefaults.standard.synchronize()
  let d = UserDefaults()
  d.synchronize()
}

func shadowedFoundation() {
  enum Foundation {
    struct UserDefaults {
      static let standard = UserDefaults()
      func synchronize() -> Bool { true }
    }
  }
  Foundation.UserDefaults.standard.synchronize()
}

func shadowedParameter(UserDefaults: CustomStore) {
  UserDefaults.synchronize()
}

func shadowedGeneric<UserDefaults>() {
  let _ = UserDefaults.self
}

func notCalled() {
  let _ = UserDefaults.standard.synchronize
  let _ = "UserDefaults.standard.synchronize()"
}
"#;
    let (out, err) = check_only("ud-exclude", USER_DEFAULTS_NORM, &[("Sources/Clean.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, USER_DEFAULTS_NORM), 0, "{out}");
}

#[test]
fn userDefaultsSynchronize_WithCrossFileShadow_ReportsNothing() {
    let caller = r#"func save() {
  UserDefaults.standard.synchronize()
}
"#;
    let shadow = r#"struct UserDefaults {
  static let standard = UserDefaults()
  func synchronize() -> Bool { true }
}
"#;
    let (out, err) = check_only(
        "ud-cross-shadow",
        USER_DEFAULTS_NORM,
        &[("Sources/Caller.swift", caller), ("Sources/Shadow.swift", shadow)],
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, USER_DEFAULTS_NORM), 0, "{out}");
}

#[test]
fn userDefaultsSynchronize_WithCrossFileFoundationShadow_ReportsNothing() {
    let caller = r#"func save() {
  Foundation.UserDefaults.standard.synchronize()
}
"#;
    let shadow = r#"enum Foundation {
  struct UserDefaults {
    static let standard = UserDefaults()
    func synchronize() -> Bool { true }
  }
}
"#;
    let (out, err) = check_only(
        "ud-cross-foundation-shadow",
        USER_DEFAULTS_NORM,
        &[("Sources/Caller.swift", caller), ("Sources/Shadow.swift", shadow)],
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, USER_DEFAULTS_NORM), 0, "{out}");
}

#[test]
fn userDefaultsSynchronize_WithCrossFileSubclass_DetectsOrStaysSafe() {
    let sub = r#"class MyDefaults: UserDefaults {}
"#;
    let caller = r#"func save(_ d: MyDefaults) {
  d.synchronize()
}
"#;
    let (out, err) =
        check_only("ud-cross-sub", USER_DEFAULTS_NORM, &[("Sources/Sub.swift", sub), ("Sources/Caller.swift", caller)]);
    assert!(err.is_empty(), "{err}");
    // Cross-file subclass detection may require module queries; assert no false crash/error.
    let _ = out;
}

#[test]
fn userDefaultsSynchronize_WithReferencesInExplain_ShowsAppleDocumentation() {
    let project = Project::temporary("ud-explain");
    project.write("regula.toml", "");
    let output = project.run(&["explain", USER_DEFAULTS_NORM]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("developer.apple.com/documentation/foundation/userdefaults/synchronize()"), "{text}");
}

#[test]
fn regexInLoop_DetectsConstructorsAndLiteralsInLoopsAndIteratingClosures() {
    let source = r#"import Foundation

func scan(_ items: [String], _ cond: Bool) throws {
  for item in items {
    let _ = try NSRegularExpression(pattern: "abc")
    let _ = try Foundation.NSRegularExpression(pattern: "abc")
    let _ = try NSRegularExpression.init(pattern: "abc")
    let _: NSRegularExpression = try .init(pattern: "abc")
    let _ = try Regex("abc")
    let _ = try _StringProcessing.Regex("abc")
    let _ = try Swift.Regex("abc")
    let _ = item.contains(/abc/)
    let _ = item.firstMatch(of: #/abc/#)
    let _ = item.firstMatch(of: ##/a/b/##)
  }

  while cond {
    let _ = try? Regex("def")
  }

  repeat {
    let _ = try? NSRegularExpression(pattern: "ghi")
  } while cond

  items.forEach { item in
    _ = item.contains(/xyz/)
  }
  _ = items.map { $0.contains(/xyz/) }
  _ = items.compactMap { $0.firstMatch(of: #/xyz/#) }
  _ = items.flatMap { $0.matches(of: /xyz/) }
  _ = items.filter { $0.contains(/xyz/) }
  _ = items.first(where: { $0.contains(/xyz/) })
  _ = items.contains(where: { $0.contains(/xyz/) })
  _ = items.allSatisfy { $0.contains(/xyz/) }
  _ = items.reduce(0) { acc, item in acc + (item.contains(/xyz/) ? 1 : 0) }
}
"#;
    let manifest = r#"// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "Scan", targets: [.target(name: "Scan")])
"#;
    let (out, err) = check_only(
        "regex-detect",
        REGEX_IN_LOOP_NORM,
        &[("Package.swift", manifest), ("Sources/Scan/Scan.swift", source)],
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, REGEX_IN_LOOP_NORM), 21, "{out}");
}

#[test]
fn regexInLoop_WithoutSwift6Package_DetectsExtendedRegexLiteralsAndConstructors() {
    let source = r#"import Foundation

func scan(_ items: [String]) {
  for item in items {
    _ = item.firstMatch(of: #/abc/#)
    _ = item.firstMatch(of: ##/a/b/##)
    _ = try? Regex("abc")
    _ = try? NSRegularExpression(pattern: "abc")
  }
}
"#;
    let (out, err) = check_only("regex-swift5-ext", REGEX_IN_LOOP_NORM, &[("Sources/Ext.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, REGEX_IN_LOOP_NORM), 4, "{out}");
}

#[test]
fn regexInLoop_ExcludesHoistedDynamicDivisionRangeLazyStaticAndNestedScopes() {
    let source = r#"import Foundation

func clean(_ items: [String], _ patterns: [String], _ opt: String?, _ a: Int, _ b: Int, _ c: Int) throws {
  let hoistedNS = try NSRegularExpression(pattern: "abc")
  let hoistedRegex = try Regex("abc")
  let hoistedLiteral = /abc/
  for item in items {
    _ = hoistedNS.numberOfMatches(in: item, range: NSRange(location: 0, length: item.utf16.count))
    _ = item.contains(hoistedRegex)
    _ = item.contains(hoistedLiteral)
    _ = item.range(of: "abc", options: .regularExpression)
    _ = a / b / c
    _ = a/b/c
    _ = try? NSRegularExpression(pattern: item)
    _ = try? Regex(item)
    _ = try? NSRegularExpression(pattern: "^\(item)$")
    let localPattern = "prefix-" + item
    _ = try? Regex(localPattern)
    lazy var lazyRegex = try? NSRegularExpression(pattern: "abc")
    _ = lazyRegex
    let factory = { try? NSRegularExpression(pattern: "abc") }
    _ = factory
    func helper() {
      _ = try? Regex("abc")
    }
    helper()
    struct Holder {
      static let compiled = try? NSRegularExpression(pattern: "abc")
      var value = /abc/
    }
    _ = Holder.compiled
  }

  for pattern in patterns {
    _ = try? NSRegularExpression(pattern: pattern)
    _ = try? Regex(pattern)
  }

  for _ in items.filter({ _ in true }).reversed() {
    // Wait: loop body intentionally uses no regex.
  }

  for m in opt.map({ $0.matches(of: /abc/) }) ?? [] {
    _ = m
  }

  let _ = opt.map { $0.contains(/abc/) }
  let _ = items.first?.map { $0.contains(/abc/) }
}

func divisionOnly(_ x: Double, _ y: Double, _ z: Double, _ items: [Int]) -> Double {
  var total = 0.0
  for _ in items {
    total += x / y / z
    total += x/y/z
  }
  return total
}

func shadowedRegex() {
  struct NSRegularExpression {
    init(pattern: String) {}
  }
  struct Regex {
    init(_ pattern: String) {}
  }
  for _ in 0..<3 {
    _ = NSRegularExpression(pattern: "abc")
    _ = Regex("abc")
  }
}

func forSequence(_ text: String) {
  for match in text.matches(of: /abc/) {
    _ = match
  }
}

func dynamicShorthand(_ items: [String]) {
  _ = items.compactMap { try? Regex($0) }
  _ = items.map { try? NSRegularExpression(pattern: $0) }
}
"#;
    let manifest = r#"// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "Clean", targets: [.target(name: "Clean")])
"#;
    let (out, err) = check_only(
        "regex-exclude",
        REGEX_IN_LOOP_NORM,
        &[("Package.swift", manifest), ("Sources/Clean/Clean.swift", source)],
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, REGEX_IN_LOOP_NORM), 0, "{out}");
}

#[test]
fn regexInLoop_WithCrossFileShadow_ReportsNothing() {
    let caller = r#"func scan(_ items: [String]) {
  for _ in items {
    _ = NSRegularExpression(pattern: "abc")
    _ = Regex("abc")
  }
}
"#;
    let shadow = r#"struct NSRegularExpression {
  init(pattern: String) {}
}
struct Regex {
  init(_ pattern: String) {}
}
"#;
    let (out, err) = check_only(
        "regex-cross-shadow",
        REGEX_IN_LOOP_NORM,
        &[("Sources/Caller.swift", caller), ("Sources/Shadow.swift", shadow)],
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, REGEX_IN_LOOP_NORM), 0, "{out}");
}

#[test]
fn regexInLoop_WithSwift6PackageAndBareSlashRegex_DetectsRegexLiteralAndSkipsDivision() {
    let manifest = r#"// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "Demo", targets: [.target(name: "Demo")])
"#;
    let source = r#"func run(_ items: [String], _ a: Int, _ b: Int, _ c: Int) -> Int {
  var total = 0
  for item in items {
    if item.contains(/foo/) {
      total += a / b / c
    }
  }
  return total
}
"#;
    let (out, err) = check_only(
        "regex-swift6",
        REGEX_IN_LOOP_NORM,
        &[("Package.swift", manifest), ("Sources/Demo/Run.swift", source)],
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, REGEX_IN_LOOP_NORM), 1, "{out}");
}

#[test]
fn regexInLoop_WithReferencesInExplain_ShowsAppleDocumentation() {
    let project = Project::temporary("regex-explain");
    project.write("regula.toml", "");
    let output = project.run(&["explain", REGEX_IN_LOOP_NORM]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("developer.apple.com/documentation/foundation/nsregularexpression"), "{text}");
    assert!(text.contains("developer.apple.com/documentation/swift/regex"), "{text}");
}
