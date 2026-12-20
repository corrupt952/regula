#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

const SUBSTRING_NORM: &str = "stored-substring-property";
const ARRAY_CONTAINS_NORM: &str = "array-contains-in-loop";
const ARRAY_COPY_NORM: &str = "array-copy-in-loop";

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

fn check_default(name: &str, files: &[(&str, &str)]) -> (String, String) {
    let project = Project::temporary(name);
    project.write("regula.toml", "");
    for &(path, content) in files {
        project.write(path, content);
    }
    let output = project.run(&["check", "--format", "json"]);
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
fn storedSubstringProperty_DetectsAnnotatedAndInferredStoredProperties() {
    let source = r#"struct Holder {
  let plain: Substring
  var optional: Substring?
  var implicitlyUnwrapped: Substring!
  let list: [Substring]
  let longArray: Array<Substring>
  let longOptional: Optional<Substring>
  let qualified: Swift.Substring
  let dictValue: [String: Substring]
  let fromSplit = "a,b".split(separator: ",")
  let fromPrefix = "hello".prefix(2)
  let fromSuffix = "hello".suffix(2)
  let fromDropFirst = "hello".dropFirst()
  let fromDropLast = "hello".dropLast(2)
  let fromTrim = "  hi".trimmingPrefix(" ")
  let fromCtor = Substring("hello")
}
"#;
    let (out, err) = check_only("sub-detect", SUBSTRING_NORM, &[("Sources/Holder.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, SUBSTRING_NORM), 15, "{out}");
}

#[test]
fn storedSubstringProperty_DetectsRangeSubscriptOnString() {
    let source = r#"let source = "hello"
let end = source.endIndex
struct SliceBox {
  let rangeSlice = source[source.startIndex..<end]
  let closedSlice = source[source.startIndex...source.startIndex]
  let partialFrom = source[source.startIndex...]
  let partialUpTo = source[..<end]
  let singleChar = source[source.startIndex]
}
"#;
    let (out, err) = check_only("sub-range", SUBSTRING_NORM, &[("Sources/SliceBox.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, SUBSTRING_NORM), 4, "{out}");
}

#[test]
fn storedSubstringProperty_ExcludesComputedStaticWrappedAndBackingString() {
    let source = r#"struct SafeHolder {
  let text: String
  static let shared: Substring = "abc".prefix(1)
  var computed: Substring {
    text.prefix(2)
  }
  let copied = String("hello".prefix(2))
  let copiedParts = "a,b".split(separator: ",").map(String.init)
  let explicitString: String = String("hello".dropFirst())
  let explicitArray: [String] = ["a"]
  let callback: (Substring) -> Int = { $0.count }
}

final class ParserToken {
  let source: String
  let lexeme: Substring

  init(source: String) {
    self.source = source
    self.lexeme = source.prefix(3)
  }
}

struct OptionalBackingToken {
  let source: String?
  let slice: Substring
}

enum SubstringShadow {
  struct Substring {}
  struct Inner {
    let value: Substring
  }
}

struct GenericShadow<Substring> {
  let value: Substring
}

struct NestedTypes {
  static let other: Substring = "abc".dropFirst()
  class InnerClass {
    class var classProp: Substring { "abc".prefix(1) }
  }
}
"#;
    let (out, err) = check_only("sub-exclude", SUBSTRING_NORM, &[("Sources/Safe.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, SUBSTRING_NORM), 0, "{out}");
}

#[test]
fn arrayContainsInLoop_IsOptInByDefault() {
    let source = r#"func f(_ arr: [Int], _ xs: [Int]) {
  for x in xs {
    if arr.contains(x) {
      print(x)
    }
  }
}
"#;
    let (out, _err) = check_default("ac-default", &[("Sources/A.swift", source)]);
    assert_eq!(count(&out, ARRAY_CONTAINS_NORM), 0, "{out}");
}

#[test]
fn arrayContainsInLoop_DetectsArrayReceiversAcrossLoopForms() {
    let source = r#"func scan(
  _ arr: [Int],
  _ longArr: Array<Int>,
  _ contig: ContiguousArray<Int>,
  _ items: [Int],
  _ flag: Bool
) {
  for item in items {
    _ = arr.contains(item)
    _ = longArr.contains(item)
    _ = contig.contains(item)
  }

  var idx = 0
  while idx < items.count {
    _ = arr.contains(items[idx])
    idx += 1
  }

  var cursor = 0
  repeat {
    _ = arr.contains(cursor)
    cursor += 1
  } while cursor < 10

  items.forEach { item in
    _ = arr.contains(item)
  }

  _ = items.map { arr.contains($0) }
  _ = items.compactMap { arr.contains($0) ? $0 : nil }
  _ = items.flatMap { arr.contains($0) ? [$0] : [] }
  _ = items.filter { arr.contains($0) }

  let preset = [1, 2, 3, 4]
  for item in items {
    _ = preset.contains(item)
  }

  if flag {
    let outer = arr
    for item in items {
      _ = outer.contains(item)
    }
  }
}
"#;
    let (out, err) = check_only("ac-detect", ARRAY_CONTAINS_NORM, &[("Sources/Scan.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, ARRAY_CONTAINS_NORM), 11, "{out}");
    assert!(
        findings(&out, ARRAY_CONTAINS_NORM).iter().all(|line| line.contains("Set")),
        "expected Set hint in findings: {out}"
    );
}

#[test]
fn arrayContainsInLoop_ExcludesNonArrayLiteralsLocalInvariantAndWhere() {
    let source = r#"struct Custom {
  func contains(_ x: Int) -> Bool { false }
}

func safe(
  _ arr: [Int],
  _ set: Set<Int>,
  _ dict: [Int: String],
  _ range: Range<Int>,
  _ str: String,
  _ custom: Custom,
  _ items: [Int],
  _ target: Int,
  _ maybe: Int?
) {
  _ = arr.contains(target)

  for x in items {
    _ = set.contains(x)
    _ = dict.keys.contains(x)
    _ = range.contains(x)
    _ = str.contains("a")
    _ = custom.contains(x)
    _ = [1, 2, 3].contains(x)
    _ = arr.contains(where: { $0 == x })
    _ = arr.contains(target)
    _ = arr.contains(42)

    let local = [1, 2, 3]
    _ = local.contains(x)
  }

  _ = maybe.map { arr.contains($0) }
}
"#;
    let (out, err) = check_only("ac-exclude", ARRAY_CONTAINS_NORM, &[("Sources/Safe.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, ARRAY_CONTAINS_NORM), 0, "{out}");
}

#[test]
fn arrayCopyInLoop_DetectsInvariantCopiesAndRecursiveSlices() {
    let source = r#"func loopCopies(_ text: String, _ set: Set<Int>, _ slice: ArraySlice<Int>, _ items: [Int]) {
  for i in 0..<items.count {
    _ = Array(text)[i]
    _ = Array(text).count
    _ = Array(text).contains("a")
    _ = Array(text).first
    _ = Array(text).last
    _ = Swift.Array(set)[0]
  }

  items.forEach { _ in
    _ = Array(slice).first
  }

  _ = items.map { _ in Array(set).count }
}

func sumDropFirst(_ values: [Int]) -> Int {
  guard let first = values.first else { return 0 }
  return first + sumDropFirst(Array(values.dropFirst()))
}

func sumDropLast(_ values: Array<Int>) -> Int {
  guard let last = values.last else { return 0 }
  return last + sumDropLast(Array(values.dropLast(1)))
}

func sumSubscript(_ values: ContiguousArray<Int>) -> Int {
  guard let first = values.first else { return 0 }
  return first + sumSubscript(Array(values[1...]))
}

struct RecursiveBox {
  func walk(_ values: [Int]) -> Int {
    guard !values.isEmpty else { return 0 }
    return self.walk(Array(values.dropFirst()))
  }
}
"#;
    let (out, err) = check_only("copy-detect", ARRAY_COPY_NORM, &[("Sources/Copy.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, ARRAY_COPY_NORM), 12, "{out}");
}

#[test]
fn arrayCopyInLoop_ExcludesLoopDependentSpecialInitsStringRecursionAndShadow() {
    let source = r#"func safe(_ texts: [String], _ items: [Int], _ text: String) {
  let chars = Array(text)
  for i in 0..<chars.count {
    _ = chars[i]
  }

  for s in texts {
    _ = Array(s)[0]
    _ = Array(s).count
    _ = Array(s).first
  }

  for _ in items {
    _ = Array(repeating: 0, count: 4).count
    _ = Array<Int>().count
    _ = Array().first
    let local = "abc"
    _ = Array(local)[0]
  }
}

func recursiveString(_ text: String) -> Int {
  guard !text.isEmpty else { return 0 }
  return 1 + recursiveString(String(text.dropFirst()))
}

func recursiveSlice(_ slice: ArraySlice<Int>) -> Int {
  guard let first = slice.first else { return 0 }
  return first + recursiveSlice(slice.dropFirst())
}

func shadowed() {
  struct Array<T> {
    let items: [T]
    init(_ items: [T]) { self.items = items }
    var count: Int { items.count }
    subscript(_ i: Int) -> T { items[i] }
  }
  let base = [1, 2, 3]
  for i in 0..<3 {
    _ = Array(base)[i]
    _ = Array(base).count
  }
}

func outsideRecursion(_ values: [Int]) -> Int {
  func other(_ xs: [Int]) -> Int { xs.count }
  return other(Array(values.dropFirst()))
}
"#;
    let (out, err) = check_only("copy-exclude", ARRAY_COPY_NORM, &[("Sources/Safe.swift", source)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, ARRAY_COPY_NORM), 0, "{out}");
}

#[test]
fn collectionPerfNorms_ShadowedGlobalSubstringAcrossFiles() {
    let shadow = "public struct Substring {}\n";
    let user = "struct Holder {\n  let value: Substring\n}\n";
    let (out, err) =
        check_only("sub-cross", SUBSTRING_NORM, &[("Sources/Shadow.swift", shadow), ("Sources/Holder.swift", user)]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(count(&out, SUBSTRING_NORM), 0, "{out}");
}
