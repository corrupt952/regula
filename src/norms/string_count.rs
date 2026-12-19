use super::nodes::{code_in, node_range, node_text};
use super::references::reference;
use super::safety::{inside_loop_in_same_scope, is_iterated_sequence};
use super::strings;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

const MUTATING: &[&str] = &[
    "append",
    "insert",
    "remove",
    "removeFirst",
    "removeLast",
    "removeAll",
    "removeSubrange",
    "replaceSubrange",
    "reserveCapacity",
    "write",
    "popLast",
    "makeContiguousUTF8",
];

pub(super) struct StringCountInLoop;

impl Norm for StringCountInLoop {
    norm_meta! {
        id: "string-count-in-loop",
        group: Safety,
        description: "Read `String.count` once before the loop instead of in its condition or body when the loop does not change the string; `count` walks every character, so each read is O(n)",
        references: &["https://developer.apple.com/documentation/swift/string/count"],
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for access in syntax.of_kind(NodeKind::MemberAccessExpr) {
            let parts = syntax.children(access);
            let Some(receiver) = parts.first().filter(|_| parts.len() == 1) else { continue };
            if node_text(file, access).rsplit('.').next().map(str::trim) != Some("count") {
                continue;
            }
            if syntax.parent(access).is_some_and(|parent| syntax.kind(parent) == NodeKind::FunctionCallExpr) {
                continue;
            }
            let Some((nominal, declared_at)) = reference(file, receiver) else { continue };
            if !matches!(nominal, "String" | "Substring") || !inside_loop_in_same_scope(file, access) {
                continue;
            }
            let Some(inner) = innermost_loop(file, access) else { continue };
            if node_range(file, inner).0 < declared_at || compared_with_zero(file, access) {
                continue;
            }
            if changes(file, inner, node_text(file, receiver).trim()) {
                continue;
            }
            let (start, end) = node_range(file, access);
            reporter.report(
                start,
                end,
                "`String.count` walks every character; reading it on each pass is O(n) each time. Read it once before the loop.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(_ text: String) {\n  let count = text.count\n  var i = 0\n  while i < count {\n    i += 1\n  }\n}",
                "func f(_ text: String) {\n  for i in 0..<text.count {\n    use(i)\n  }\n}",
                "func f(_ text: String) {\n  while ready {\n    if text.count == 0 { break }\n  }\n}",
                "func f(_ text: String) {\n  while ready {\n    if text.count > 0 { use() }\n  }\n}",
                "func f(_ text: String) -> Int {\n  text.count\n}",
                "func f(_ items: [Int]) {\n  var i = 0\n  while i < items.count {\n    i += 1\n  }\n}",
                "func f(_ data: Data) {\n  var i = 0\n  while i < data.count {\n    i += 1\n  }\n}",
                "func f(_ text: String) {\n  var i = 0\n  while i < text.utf8.count {\n    i += 1\n  }\n}",
                "func f(_ text: inout String) {\n  while text.count < 10 {\n    text.append(\"x\")\n  }\n}",
                "func f(_ text: inout String) {\n  while text.count > 1 {\n    text.removeLast()\n  }\n}",
                "func f(_ text: inout String) {\n  while text.count < 10 {\n    text += \"x\"\n  }\n}",
                "func f(_ text: inout String) {\n  while text.count < 10 {\n    text = text + \"x\"\n  }\n}",
                "func f(_ text: inout String) {\n  while text.count < 10 {\n    grow(&text)\n  }\n}",
                "func f(_ lines: [String]) {\n  for line in lines {\n    use(line.count)\n  }\n}",
                "func f(_ lines: [String]) {\n  for _ in lines {\n    let line = next()\n    use(line.count)\n  }\n}",
                "func f(_ text: String) {\n  let measure = { text.count }\n  while ready {\n    register(measure)\n  }\n}",
                "struct Text {\n  var count = 0\n}\nfunc f(_ text: Text) {\n  while text.count < 3 {\n    step()\n  }\n}",
                "func f(_ text: String) {\n  while ready {\n    use(text.count())\n  }\n}",
                "func f() {\n  while ready {\n    use(\"text.count\")\n  }\n}",
            ]),
            invalid: strings(&[
                "func f(_ text: String) {\n  var i = 0\n  while i < text.count {\n    i += 1\n  }\n}",
                "func f(_ text: String) {\n  var i = 0\n  repeat {\n    i += 1\n  } while i < text.count\n}",
                "func f(_ text: String) {\n  for i in 0..<10 {\n    use(i, text.count)\n  }\n}",
                "func f(_ text: Substring) {\n  var i = 0\n  while i < text.count {\n    i += 1\n  }\n}",
                "func f() {\n  let text = \"hello\"\n  var i = 0\n  while i < text.count {\n    i += 1\n  }\n}",
                "func f() {\n  let text: String = read()\n  for _ in 0..<3 {\n    use(text.count)\n  }\n}",
                "final class Box {\n  var text = \"\"\n  func run() {\n    var i = 0\n    while i < self.text.count {\n      i += 1\n    }\n  }\n}",
                "final class Box {\n  var text = \"\"\n  func run() {\n    var i = 0\n    while i < text.count {\n      i += 1\n    }\n  }\n}",
                "func f(_ text: String, _ xs: [Int]) {\n  xs.forEach { use(text.count + $0) }\n}",
                "func f(_ text: String, _ other: inout String) {\n  while ready {\n    other.append(\"x\")\n    use(text.count)\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn innermost_loop(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let mut below = node;
    for ancestor in syntax.ancestors(node) {
        match syntax.kind(ancestor) {
            NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ClosureExpr => return Some(ancestor),
            NodeKind::ForStmt if !is_iterated_sequence(file, ancestor, below) => return Some(ancestor),
            _ => {}
        }
        below = ancestor;
    }
    None
}

fn compared_with_zero(file: &SourceFile, count: usize) -> bool {
    let syntax = &file.syntax;
    let Some(sequence) = syntax.parent(count).filter(|&parent| syntax.kind(parent) == NodeKind::SequenceExpr) else {
        return false;
    };
    let Some([first, operator, last]) = syntax.children(sequence).exact() else { return false };
    if !matches!(node_text(file, operator).trim(), "==" | "!=" | ">" | "<" | ">=" | "<=") {
        return false;
    }
    let other = if first == count { last } else { first };
    syntax.kind(other) == NodeKind::IntegerLiteralExpr && node_text(file, other).trim() == "0"
}

#[expect(
    clippy::disallowed_methods,
    reason = "a token ending in `=` is Swift's assignment operator, which the comparison operators are excluded from by name"
)]
fn changes(file: &SourceFile, region: usize, name: &str) -> bool {
    let (start, end) = node_range(file, region);
    let code = code_in(file, start, end);
    let text = |at: usize| code.get(at).map(|&token| file.token_text(token));
    let words: Vec<&str> = name.rsplit('.').take(1).collect();
    (0..code.len()).any(|at| {
        if !words.iter().enumerate().all(|(offset, word)| {
            text(at + 2 * offset) == Some(word) && (offset == 0 || text(at + 2 * offset - 1) == Some("."))
        }) {
            return false;
        }
        let after = at + 2 * (words.len() - 1);
        let operator = text(after + 1).unwrap_or_default();
        let assigned = operator.ends_with('=') && !matches!(operator, "==" | "!=" | "<=" | ">=" | "===" | "!==");
        let mutated = operator == "." && text(after + 2).is_some_and(|method| MUTATING.contains(&method));
        let borrowed = at > 0 && text(at - 1) == Some("&");
        assigned || mutated || borrowed
    })
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    fn count(source: &str) -> usize {
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(StringCountInLoop.id(), Severity::Warning);
        StringCountInLoop.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.len()
    }

    fn in_loop(body: &str) -> String {
        format!("func f(_ s: inout String, _ t: String) {{\n  while ready {{\n    {body}\n  }}\n}}\n")
    }

    #[test]
    fn stringCountInLoop_WithAStringTheLoopLeavesAlone_Reports() {
        for body in ["use(t.count)", "if i < t.count { step() }", "let n = s.count + 1", "use(t.count * 2)"] {
            assert_eq!(count(&in_loop(body)), 1, "{body}");
        }
    }

    #[test]
    fn stringCountInLoop_WithAStringTheLoopChanges_ReportsNothing() {
        for body in [
            "s.append(\"x\")\n    use(s.count)",
            "s += \"x\"\n    use(s.count)",
            "s = t\n    use(s.count)",
            "s.removeAll()\n    use(s.count)",
            "grow(&s)\n    use(s.count)",
            "s.insert(\"x\", at: s.startIndex)\n    use(s.count)",
        ] {
            assert_eq!(count(&in_loop(body)), 0, "{body}");
        }
        assert_eq!(count(&in_loop("s.hasPrefix(t)\n    use(s.count)")), 1);
        assert_eq!(count(&in_loop("use(s == t)\n    use(s.count)")), 1);
    }

    #[test]
    fn stringCountInLoop_WithZeroComparisons_ReportsNothing() {
        for body in [
            "if t.count == 0 { step() }",
            "if t.count > 0 { step() }",
            "if 0 < t.count { step() }",
            "if t.count != 0 { step() }",
        ] {
            assert_eq!(count(&in_loop(body)), 0, "{body}");
        }
        assert_eq!(count(&in_loop("if t.count == 1 { step() }")), 1);
    }

    #[test]
    fn stringCountInLoop_WithOtherTypesOrViews_ReportsNothing() {
        for header in [
            "func f(_ t: [Int])",
            "func f(_ t: Data)",
            "func f(_ t: String?)",
            "func f(_ t: Dictionary<Int, Int>)",
            "func f(_ t: Unknown)",
        ] {
            let source = format!("{header} {{\n  while ready {{\n    use(t.count)\n  }}\n}}\n");
            assert_eq!(count(&source), 0, "{header}");
        }
        assert_eq!(count(&in_loop("use(t.utf8.count)\n    use(t.unicodeScalars.count)")), 0);
        assert_eq!(count("struct String {}\nfunc f(_ t: String) {\n  while ready {\n    use(t.count)\n  }\n}\n"), 0);
    }

    #[test]
    fn stringCountInLoop_WithTheForSequence_ReportsOnlyTheBody() {
        assert_eq!(count("func f(_ t: String) {\n  for i in 0..<t.count {\n    use(i)\n  }\n}\n"), 0);
        assert_eq!(count("func f(_ t: String) {\n  for i in 0..<5 {\n    use(t.count)\n  }\n}\n"), 1);
        assert_eq!(
            count(
                "func f(_ t: String) {\n  for _ in 0..<5 {\n    for j in 0..<t.count {\n      use(j)\n    }\n  }\n}\n"
            ),
            1
        );
    }

    #[test]
    fn stringCountInLoop_WithMembersAndLocals_FollowsWhereTheStringLives() {
        let member = "final class A {\n  var text = \"\"\n  func f() {\n    while ready {\n      use(self.text.count)\n    }\n  }\n}\n";
        assert_eq!(count(member), 1);
        let mutated = "final class A {\n  var text = \"\"\n  func f() {\n    while ready {\n      text.append(\"x\")\n      use(self.text.count)\n    }\n  }\n}\n";
        assert_eq!(count(mutated), 0);
        assert_eq!(count("func f() {\n  while ready {\n    let s = \"abc\"\n    use(s.count)\n  }\n}\n"), 0);
        assert_eq!(count("func f() {\n  let s = \"abc\"\n  while ready {\n    use(s.count)\n  }\n}\n"), 1);
    }

    #[test]
    fn stringCountInLoop_WithClosuresAndConditionalCompilation_FollowsTheLoop() {
        assert_eq!(
            count("func f(_ t: String) {\n  let m = { t.count }\n  while ready {\n    register(m)\n  }\n}\n"),
            0
        );
        assert_eq!(count("func f(_ t: String, _ xs: [Int]) {\n  xs.forEach { use(t.count + $0) }\n}\n"), 1);
        assert_eq!(count("func f(_ t: String) {\n  while ready {\n#if DEBUG\n    use(t.count)\n#endif\n  }\n}\n"), 1);
        assert_eq!(count("func f(_ t: String) {\n  while ready {\n    // t.count\n    use(\"t.count\")\n  }\n}\n"), 0);
    }
}
