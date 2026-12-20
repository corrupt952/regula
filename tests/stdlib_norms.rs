#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

const NORMS: [&str; 4] = [
    "concatenation-reassignment",
    "array-remove-first-in-loop",
    "string-count-in-loop",
    "dictionary-default-subscript",
];

const SOURCE: &str = "final class Log {
  var text = \"\"
  var groups: [String: [Int]] = [:]

  func run(_ line: String, _ queue: inout [Int], _ key: String) {
    text = text + line
    while !queue.isEmpty {
      let first = queue.removeFirst()
      use(first)
    }
    var i = 0
    while i < line.count {
      i += 1
    }
    var members = groups[key] ?? []
    members.append(1)
    groups[key] = members
  }
}
";

impl Project {
    fn new(name: &str, config: &str, source: &str) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", config);
        project.write("Log.swift", source);
        project
    }
}

fn count(text: &str, id: &str) -> usize {
    text.matches(&format!("[{id}]")).count()
}

#[test]
fn stdlibNorms_WithoutDecidingOnPendingNorms_AreOffAndNamedOnStandardError() {
    let project = Project::new("off", "", SOURCE);

    let output = project.regula().arg("check").output().unwrap();

    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let notice = String::from_utf8_lossy(&output.stderr).into_owned();
    for id in NORMS {
        assert_eq!(count(&text, id), 0, "{id}: {text}");
        assert!(notice.contains(id), "{id}: {notice}");
    }
    assert!(output.status.success(), "{text}{notice}");
}

#[test]
fn stdlibNorms_WithEnablePending_EachReportsOnce() {
    let project = Project::new("flag", "", SOURCE);

    let output = project.run(&["check", "--enable-pending"]);

    let text = stdout(&output);
    for id in NORMS {
        assert_eq!(count(&text, id), 1, "{id}: {text}");
    }
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn stdlibNorms_WithPendingNormsDisabled_ReportNothing() {
    let project = Project::new("disable", "pending_norms = \"disable\"\n", SOURCE);

    let output = project.regula().arg("check").output().unwrap();

    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    for id in NORMS {
        assert_eq!(count(&text, id), 0, "{id}: {text}");
    }
    assert!(!String::from_utf8_lossy(&output.stderr).contains("pending norms are off"));
}

#[test]
fn stdlibNorms_WithOneNormEnabledInTheConfig_ReportOnlyThatNorm() {
    for enabled in NORMS {
        let project = Project::new("table", &format!("[norms.{enabled}]\nenabled = true\n"), SOURCE);

        let output = project.regula().arg("check").output().unwrap();

        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        for id in NORMS {
            assert_eq!(count(&text, id), usize::from(id == enabled), "{enabled} / {id}: {text}");
        }
    }
}

#[test]
fn stdlibNorms_WithOnlyOrExcept_FollowTheSelection() {
    let project = Project::new("select", "", SOURCE);

    let only = stdout(&project.run(&["check", "--only", "string-count-in-loop"]));
    assert_eq!(count(&only, "string-count-in-loop"), 1, "{only}");
    assert_eq!(only.matches("warning[").count(), 1, "{only}");

    let except = stdout(&project.run(&["check", "--enable-pending", "--except", "string-count-in-loop"]));
    assert_eq!(count(&except, "string-count-in-loop"), 0, "{except}");
    assert_eq!(count(&except, "concatenation-reassignment"), 1, "{except}");
}

#[test]
fn stdlibNorms_WhenEnabled_LeaveTheFindingsOfEveryOtherNormUnchanged() {
    let source = "import Foundation

final class Store {
  var text = \"\"
  func run(_ value: Any?) {
    let a = value as! Int
    print(a)
    text = text + \"x\"
  }
}
";
    let project = Project::new("others", "", source);
    let findings = |text: String| -> Vec<String> {
        text.lines().filter(|line| line.contains("warning[") || line.contains("error[")).map(str::to_string).collect()
    };
    let before = findings(stdout(&project.run(&["check"])));

    let after = findings(stdout(&project.run(&["check", "--enable-pending"])));

    let kept: Vec<String> =
        after.iter().filter(|line| !line.contains("[concatenation-reassignment]")).cloned().collect();
    assert!(!before.is_empty());
    assert_eq!(kept, before);
    assert_eq!(after.len(), before.len() + 1);
}

#[test]
fn stdlibNorms_WithTheJsonFormat_CarryMessageLocationAndFix() {
    let project = Project::new("json", "", "var s = \"\"\ns = s + \"x\"\n");

    let json = stdout(&project.run(&["check", "--enable-pending", "--format", "json"]));

    assert!(json.contains("\"norm\":\"concatenation-reassignment\""), "{json}");
    assert!(json.contains("\"line\":2"), "{json}");
    assert!(json.contains("Append with `+=` instead of reassigning `s`"), "{json}");
}

#[test]
fn stdlibNorms_FixingConcatenation_IsExactAndIdempotentAndKeepsComments() {
    let source = "var s = \"\"
var items: [Int] = []

func f(_ x: String, _ more: [Int]) {
  // before
  s = s + x // after
  items = items + more
  s = /* kept */ s + x
}
";
    let project = Project::new("fix", "", source);

    project.run(&["fix", "--enable-pending"]);
    let once = project.read("Log.swift");
    project.run(&["fix", "--enable-pending"]);
    let twice = project.read("Log.swift");

    assert_eq!(
        once,
        "var s = \"\"
var items: [Int] = []

func f(_ x: String, _ more: [Int]) {
  // before
  s += x // after
  items += more
  s = /* kept */ s + x
}
"
    );
    assert_eq!(twice, once);
}

#[test]
fn stdlibNorms_FixWithoutPending_LeavesTheFileAlone() {
    let project = Project::new("fix-off", "", "var s = \"\"\ns = s + \"x\"\n");

    project.regula().arg("fix").output().unwrap();

    assert_eq!(project.read("Log.swift"), "var s = \"\"\ns = s + \"x\"\n");
}

#[test]
fn stdlibNorms_WithTypeFactsInAnotherFile_ReportThePropertiesTheyResolve() {
    let project = Project::new(
        "cross",
        "",
        "extension Store {\n  func add(_ x: String) {\n    text = text + x\n    while !queue.isEmpty { queue.removeFirst() }\n    while i < text.count { i += 1 }\n    var v = groups[\"a\"] ?? []\n    v.append(1)\n    groups[\"a\"] = v\n  }\n}\n",
    );
    project.write(
        "Store.swift",
        "final class Store {\n  var text = \"\"\n  var queue: [Int] = []\n  var groups: [String: [Int]] = [:]\n  var i = 0\n}\n",
    );

    let text = stdout(&project.run(&["check", "--enable-pending"]));

    for (id, expected) in [
        ("concatenation-reassignment", 1),
        ("array-remove-first-in-loop", 1),
        ("string-count-in-loop", 1),
        ("dictionary-default-subscript", 1),
    ] {
        assert_eq!(count(&text, id), expected, "{id}: {text}");
    }
}

#[test]
fn stdlibNorms_WithAPlusOperatorDeclaredInAnotherFile_ConcatenationReportsNothing() {
    let project = Project::new("operator", "", "var s = \"\"\nfunc f(_ x: String) {\n  s = s + x\n}\n");
    project.write("Plus.swift", "func + (a: String, b: String) -> String { a }\n");

    let text = stdout(&project.run(&["check", "--enable-pending"]));

    assert_eq!(count(&text, "concatenation-reassignment"), 0, "{text}");
}

#[test]
fn stdlibNorms_WithAPlusOperatorInATypeExtensionInAnotherFile_ConcatenationReportsNothing() {
    let project = Project::new("operator-member", "", "var text = \"\"\nfunc f() {\n  text = text + 1\n}\n");
    project.write("Plus.swift", "extension String {\n  static func + (lhs: String, rhs: Int) -> String { lhs }\n}\n");

    let text = stdout(&project.run(&["check", "--enable-pending", "--only", "concatenation-reassignment"]));

    assert_eq!(count(&text, "concatenation-reassignment"), 0, "{text}");
}

#[test]
fn stdlibNorms_WithAPlusOperatorForAnotherTypeInAnotherFile_ConcatenationStillReports() {
    let project = Project::new("operator-other", "", "var text = \"\"\nfunc f(_ x: String) {\n  text = text + x\n}\n");
    project.write(
        "Geometry.swift",
        "struct Point { var x = 0 }\nfunc + (a: Point, b: Point) -> Point { a }\nextension Array {\n  static func += (lhs: inout Self, rhs: Element) {}\n}\n",
    );

    let text = stdout(&project.run(&["check", "--enable-pending", "--only", "concatenation-reassignment"]));

    assert_eq!(count(&text, "concatenation-reassignment"), 1, "{text}");
}

#[test]
fn stdlibNorms_WithoutAPlusOperatorInAnotherFile_ConcatenationStillReports() {
    let project = Project::new("operator-none", "", "var text = \"\"\nfunc f(_ x: String) {\n  text = text + x\n}\n");
    project.write("Other.swift", "extension String {\n  static func - (lhs: String, rhs: Int) -> String { lhs }\n}\n");

    let text = stdout(&project.run(&["check", "--enable-pending", "--only", "concatenation-reassignment"]));

    assert_eq!(count(&text, "concatenation-reassignment"), 1, "{text}");
}

#[test]
fn stdlibNorms_WithAPlusOperatorInAnotherFile_DictionaryDefaultReportsNothingForConcatenation() {
    let project = Project::new(
        "operator-dictionary",
        "",
        "func f(_ k: String) {\n  var d = [String: [Int]]()\n  d[k] = (d[k] ?? []) + [1]\n}\n",
    );
    let before = stdout(&project.run(&["check", "--enable-pending", "--only", "dictionary-default-subscript"]));
    project.write("Op.swift", "func + (a: [Int], b: Int) -> [Int] { a }\n");

    let after = stdout(&project.run(&["check", "--enable-pending", "--only", "dictionary-default-subscript"]));

    assert_eq!(count(&before, "dictionary-default-subscript"), 1, "{before}");
    assert_eq!(count(&after, "dictionary-default-subscript"), 0, "{after}");
}

#[test]
fn stdlibNorms_WithATypealiasOfTheSameNameInAnotherFile_ReportNothing() {
    let project = Project::new(
        "alias",
        "",
        "func f(_ q: inout Array) {\n  while ready { q.removeFirst() }\n}\nfunc g(_ q: inout [Int]) {\n  while ready { q.removeFirst() }\n}\n",
    );
    project.write("Alias.swift", "typealias Array = Deque<Int>\n");

    let text = stdout(&project.run(&["check", "--enable-pending", "--only", "array-remove-first-in-loop"]));

    assert_eq!(count(&text, "array-remove-first-in-loop"), 0, "{text}");
}

#[test]
fn stdlibNorms_WithANeverFunctionInAnotherFile_ArrayRemovalReportsNothing() {
    let project = Project::new(
        "never",
        "",
        "final class Worker {\n  var queue: [Int] = []\n  func run() {\n    while ready {\n      queue.removeFirst()\n      stop()\n    }\n  }\n}\n",
    );
    project.write("Other.swift", "extension Worker {\n  func stop() {}\n}\n");
    let before = stdout(&project.run(&["check", "--enable-pending", "--only", "array-remove-first-in-loop"]));
    project.write("Other.swift", "extension Worker {\n  func stop() -> Never { fatalError(\"stopped\") }\n}\n");

    let after = stdout(&project.run(&["check", "--enable-pending", "--only", "array-remove-first-in-loop"]));

    assert_eq!(count(&before, "array-remove-first-in-loop"), 1, "{before}");
    assert_eq!(count(&after, "array-remove-first-in-loop"), 0, "{after}");
}

#[test]
fn stdlibNorms_WithAMethodThatChangesTheStringInAnotherFile_StringCountReportsNothing() {
    let source = "final class Buffer {\n  var text = \"\"\n  func run() {\n    while text.count < 10 {\n      fill()\n    }\n  }\n}\n";
    let project = Project::new("fill", "", source);
    let before = stdout(&project.run(&["check", "--enable-pending", "--only", "string-count-in-loop"]));
    project.write("Ext.swift", "extension Buffer {\n  func fill() { text.append(\"x\") }\n}\n");
    project.write("Free.swift", "func unrelated() {}\n");

    let after = stdout(&project.run(&["check", "--enable-pending", "--only", "string-count-in-loop"]));

    assert_eq!(count(&before, "string-count-in-loop"), 1, "{before}");
    assert_eq!(count(&after, "string-count-in-loop"), 0, "{after}");
}

#[test]
fn stdlibNorms_WithAMethodInAnotherFileThatLeavesTheStringAlone_StringCountReports() {
    let source = "final class Buffer {\n  var text = \"\"\n  var helper: Helper?\n  func run() {\n    while text.count < 10 {\n      fill()\n      helper?.refill()\n    }\n  }\n}\n";
    let project = Project::new("fill-alone", "", source);
    project.write("Ext.swift", "extension Buffer {\n  func fill() { print(text) }\n}\n");
    project.write("Helper.swift", "final class Helper {\n  unowned let owner: Buffer\n  init(owner: Buffer) { self.owner = owner }\n  func refill() { print(owner.text) }\n}\n");
    let alone = stdout(&project.run(&["check", "--enable-pending", "--only", "string-count-in-loop"]));
    project.write("Helper.swift", "final class Helper {\n  unowned let owner: Buffer\n  init(owner: Buffer) { self.owner = owner }\n  func refill() { owner.text.append(\"x\") }\n}\n");

    let changed = stdout(&project.run(&["check", "--enable-pending", "--only", "string-count-in-loop"]));

    assert_eq!(count(&alone, "string-count-in-loop"), 1, "{alone}");
    assert_eq!(count(&changed, "string-count-in-loop"), 0, "{changed}");
}

#[test]
fn stdlibNorms_WithAGlobalFunctionInAnotherFile_StringCountOfAGlobalReportsNothing() {
    let project = Project::new(
        "global-fill",
        "",
        "var text = \"\"\nfunc run() {\n  while text.count < 10 {\n    fill()\n  }\n}\n",
    );
    let before = stdout(&project.run(&["check", "--enable-pending", "--only", "string-count-in-loop"]));
    project.write("Fill.swift", "func fill() { text.append(\"x\") }\n");

    let after = stdout(&project.run(&["check", "--enable-pending", "--only", "string-count-in-loop"]));

    assert_eq!(count(&before, "string-count-in-loop"), 1, "{before}");
    assert_eq!(count(&after, "string-count-in-loop"), 0, "{after}");
}

#[test]
fn stdlibNorms_WithAFunctionInAnotherFileAndALocalString_StringCountStillReports() {
    let project = Project::new(
        "local-string",
        "",
        "func run(_ line: String) {\n  var i = 0\n  while i < line.count {\n    fill()\n    i += 1\n  }\n}\n",
    );
    project.write("Fill.swift", "func fill() {}\n");

    let text = stdout(&project.run(&["check", "--enable-pending", "--only", "string-count-in-loop"]));

    assert_eq!(count(&text, "string-count-in-loop"), 1, "{text}");
}

#[test]
fn stdlibNorms_WithATypeOfTheSameNameInAnotherFile_ReportNothing() {
    let project = Project::new(
        "shadow",
        "",
        "var rows: Array = Array()\nfunc f(_ x: Array) {\n  rows = rows + x\n  while ready { rows.removeFirst() }\n}\n",
    );
    project.write("Array.swift", "struct Array {}\n");

    let text = stdout(&project.run(&["check", "--enable-pending"]));

    for id in NORMS {
        assert_eq!(count(&text, id), 0, "{id}: {text}");
    }
}

#[test]
fn stdlibNorms_WithTestFilesAndGeneratedCode_ReportTheLoopsTheyContain() {
    let project = Project::new("tests", "", "import XCTest\n");
    project.write(
        "LogTests.swift",
        "import XCTest\nfinal class LogTests: XCTestCase {\n  func testQueue() {\n    var q = [1, 2, 3]\n    while !q.isEmpty { XCTAssertEqual(q.removeFirst(), 1) }\n  }\n}\n",
    );

    let text = stdout(&project.run(&["check", "--enable-pending", "--only", "array-remove-first-in-loop"]));

    assert_eq!(count(&text, "array-remove-first-in-loop"), 1, "{text}");
}

#[test]
fn stdlibNorms_WithASuppressionComment_HideTheFinding() {
    let source = "var s = \"\"\nfunc f(_ x: String) {\n  // regula:disable-next-line concatenation-reassignment -- measured at n = 3\n  s = s + x\n}\n";
    let project = Project::new("suppress", "", source);

    let text = stdout(&project.run(&["check", "--enable-pending", "--only", "concatenation-reassignment"]));

    assert_eq!(count(&text, "concatenation-reassignment"), 0, "{text}");
}

#[test]
fn stdlibNorms_WithManyFilesAndJobs_PrintTheSameOutput() {
    let project = Project::new("jobs", "", SOURCE);
    for index in 0..12 {
        project.write(&format!("Sources/File{index}.swift"), SOURCE);
    }

    let one = stdout(&project.run(&["check", "--enable-pending", "--jobs", "1"]));
    let many = stdout(&project.run(&["check", "--enable-pending", "--jobs", "8"]));

    assert_eq!(one, many);
    assert_eq!(count(&one, "string-count-in-loop"), 13);
}

#[test]
fn stdlibNorms_WithDottedStringMethodNamedDidSetInsertContentsOfAndElseBranch_FollowSemantics() {
    let project = Project::new(
        "edge-cases",
        "",
        "final class Box {\n  var text = \"\"\n  func run() {\n    while self.text.count > 20 {\n      self.text.dropLastWord()\n    }\n  }\n}\nfunc queueOps(_ q: inout [Int], _ xs: [Int]) {\n  while ready {\n    q.insert(contentsOf: xs, at: 0)\n  }\n  while ready {\n    let x = q.removeFirst()\n    log(x)\n    break\n  }\n}\nfunc dictElse(_ d: inout [String: [Int]], _ k: String) {\n  if var v = d[k] {\n    v.append(1)\n    d[k] = v\n  } else {\n    fallback()\n  }\n}\n",
    );
    project.write(
        "Ext.swift",
        "extension String {\n  mutating func dropLastWord() { removeLast() }\n}\nfinal class Feed {\n  var items: [Int] = [] {\n    didSet(prev) { print(prev.count) }\n  }\n}\nextension Feed {\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}\n",
    );

    let text = stdout(&project.run(&["check", "--enable-pending"]));

    assert_eq!(count(&text, "string-count-in-loop"), 0, "{text}");
    assert_eq!(count(&text, "concatenation-reassignment"), 0, "{text}");
    assert_eq!(count(&text, "dictionary-default-subscript"), 0, "{text}");
    assert_eq!(count(&text, "array-remove-first-in-loop"), 1, "{text}");
}
