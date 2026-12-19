use super::control_flow::statements;
use super::nodes::{node_range, node_text};
use super::references::reference;
use super::safety::inside_loop_in_same_scope;
use super::strings;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

const FRONT_REMOVALS: &[&str] = &["removeFirst", "remove", "insert"];

pub(super) struct ArrayRemoveFirstInLoop;

impl Norm for ArrayRemoveFirstInLoop {
    norm_meta! {
        id: "array-remove-first-in-loop",
        group: Safety,
        description: "Avoid `removeFirst()`, `remove(at: 0)` and `insert(_, at: 0)` on an `Array` inside a loop, which moves every element each time and turns the loop into O(n^2); walk an index, reverse once, or use a `Deque`",
        references: &[
            "https://developer.apple.com/documentation/swift/array/removefirst()",
            "https://developer.apple.com/documentation/swift/array/insert(_:at:)",
        ],
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(callee) = parts.first() else { continue };
            if syntax.kind(callee) != NodeKind::MemberAccessExpr {
                continue;
            }
            let Some(receiver) = syntax.children(callee).first() else { continue };
            let method = node_text(file, callee).rsplit('.').next().unwrap_or_default().trim();
            if !FRONT_REMOVALS.contains(&method) || !at_front(file, call, method) {
                continue;
            }
            let Some((nominal, declared_at)) = reference(file, receiver) else { continue };
            if !matches!(nominal, "Array" | "ContiguousArray") {
                continue;
            }
            if !inside_loop_in_same_scope(file, call) || !loop_outlives(file, call, declared_at) {
                continue;
            }
            if leaves_the_loop(file, call) {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(
                start,
                end,
                format!(
                    "`{method}` at the front of an `Array` moves every element; inside a loop it makes the loop O(n^2). Walk an index, reverse the array once and take from the end, or use a `Deque`."
                ),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(_ queue: inout [Int]) {\n  let first = queue.removeFirst()\n  use(first)\n}",
                "func f(_ queue: inout [Int]) {\n  while !queue.isEmpty {\n    queue.removeLast()\n  }\n}",
                "func f(_ queue: inout ArraySlice<Int>) {\n  while !queue.isEmpty {\n    queue.removeFirst()\n  }\n}",
                "func f(_ queue: inout Deque<Int>) {\n  while !queue.isEmpty {\n    queue.removeFirst()\n  }\n}",
                "struct Line {\n  func removeFirst() {}\n}\nfunc f(_ line: Line) {\n  while ready {\n    line.removeFirst()\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  while !queue.isEmpty {\n    let first = queue.removeFirst()\n    return use(first)\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  for _ in 0..<3 {\n    if ready {\n      queue.removeFirst()\n      break\n    }\n  }\n}",
                "func f(_ rows: [[Int]]) {\n  for row in rows {\n    var copy = row\n    copy.removeFirst()\n    use(copy)\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  let drop = { queue.removeFirst() }\n  while ready {\n    register(drop)\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  while ready {\n    queue.remove(at: 1)\n    queue.insert(0, at: 1)\n  }\n}",
                "func f(_ queue: inout [Int], _ index: Int) {\n  while ready {\n    queue.remove(at: index)\n  }\n}",
                "func f(_ queue: inout [Int]?) {\n  while ready {\n    queue?.removeFirst()\n  }\n}",
                "func f() {\n  let note = \"queue.removeFirst()\"\n  while ready {\n    use(note)\n  }\n}",
            ]),
            invalid: strings(&[
                "func f(_ queue: inout [Int]) {\n  while !queue.isEmpty {\n    let first = queue.removeFirst()\n    use(first)\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  while ready {\n    queue.removeFirst(2)\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  for _ in 0..<3 {\n    queue.remove(at: 0)\n  }\n}",
                "func f(_ items: [Int]) {\n  var result: [Int] = []\n  for item in items {\n    result.insert(item, at: 0)\n  }\n}",
                "func f() {\n  var queue = [Int]()\n  repeat {\n    queue.removeFirst()\n  } while !queue.isEmpty\n}",
                "final class Worker {\n  var queue: [Int] = []\n  func run() {\n    while !queue.isEmpty {\n      self.queue.removeFirst()\n    }\n  }\n}",
                "func f(_ queue: inout ContiguousArray<Int>) {\n  while ready {\n    queue.removeFirst()\n  }\n}",
                "func f(_ queue: inout [Int], _ other: [Int]) {\n  other.forEach { _ in\n    queue.removeFirst()\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  while ready {\n    if cond {\n      queue.removeFirst()\n      continue\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn at_front(file: &SourceFile, call: usize, method: &str) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    let arguments: Vec<usize> = parts
        .iter()
        .filter(|&part| syntax.kind(part) == NodeKind::ArgumentList)
        .flat_map(|list| syntax.children(list))
        .filter(|&argument| syntax.kind(argument) == NodeKind::LabeledExpr)
        .collect();
    if parts.iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr) {
        return false;
    }
    let labeled = |argument: usize| {
        let value = syntax.children(argument).last()?;
        let (from, to) = (syntax.nodes[argument].start as usize, syntax.nodes[value].start as usize);
        let label = if from == to { "" } else { file.text[from..to].split(':').next().unwrap_or_default().trim() };
        Some((label, value))
    };
    let zero =
        |value: usize| syntax.kind(value) == NodeKind::IntegerLiteralExpr && node_text(file, value).trim() == "0";
    match (method, arguments.as_slice()) {
        ("removeFirst", []) => true,
        ("removeFirst", [argument]) => labeled(*argument).is_some_and(|(label, _)| label.is_empty()),
        ("remove", [argument]) => labeled(*argument).is_some_and(|(label, value)| label == "at" && zero(value)),
        ("insert", [element, position]) => {
            labeled(*element).is_some_and(|(label, _)| label.is_empty())
                && labeled(*position).is_some_and(|(label, value)| label == "at" && zero(value))
        }
        _ => false,
    }
}

fn loop_outlives(file: &SourceFile, call: usize, declared_at: usize) -> bool {
    let syntax = &file.syntax;
    syntax.ancestors(call).any(|ancestor| {
        matches!(
            syntax.kind(ancestor),
            NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ForStmt | NodeKind::ClosureExpr
        ) && node_range(file, ancestor).0 > declared_at
    })
}

fn leaves_the_loop(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let mut statement = call;
    while let Some(parent) = syntax.parent(statement) {
        if matches!(syntax.kind(parent), NodeKind::CodeBlock | NodeKind::SwitchCase | NodeKind::ClosureExpr) {
            let siblings = statements(file, parent);
            return siblings
                .iter()
                .position(|&sibling| sibling == statement)
                .and_then(|at| siblings.get(at + 1))
                .is_some_and(|&next| {
                    matches!(syntax.kind(next), NodeKind::BreakStmt | NodeKind::ReturnStmt | NodeKind::ThrowStmt)
                });
        }
        statement = parent;
    }
    false
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    fn count(source: &str) -> usize {
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(ArrayRemoveFirstInLoop.id(), Severity::Warning);
        ArrayRemoveFirstInLoop.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.len()
    }

    fn in_loop(body: &str) -> String {
        format!("func f(_ q: inout [Int], _ other: [Int]) {{\n  while ready {{\n    {body}\n  }}\n}}\n")
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithEachFrontOperation_Reports() {
        for body in [
            "q.removeFirst()",
            "q.removeFirst(2)",
            "q.remove(at: 0)",
            "q.insert(1, at: 0)",
            "let n = try q.removeFirst()",
        ] {
            assert_eq!(count(&in_loop(body)), 1, "{body}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithOtherPositionsOrMethods_ReportsNothing() {
        for body in [
            "q.removeLast()",
            "q.remove(at: 1)",
            "q.remove(at: other.count)",
            "q.insert(1, at: 1)",
            "q.insert(contentsOf: other, at: 0)",
            "q.removeFirst { $0 > 1 }",
            "q.dropFirst()",
        ] {
            assert_eq!(count(&in_loop(body)), 0, "{body}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAnExitRightAfter_ReportsNothing() {
        assert_eq!(count(&in_loop("let n = q.removeFirst()\n    return")), 0);
        assert_eq!(count(&in_loop("q.removeFirst()\n    break")), 0);
        assert_eq!(count(&in_loop("q.removeFirst()\n    use()\n    break")), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithOtherReceivers_ReportsNothing() {
        for header in [
            "func f(_ q: inout ArraySlice<Int>)",
            "func f(_ q: inout Deque<Int>)",
            "func f(_ q: inout [Int]?)",
            "func f(_ q: inout Unknown)",
            "func f(_ q: inout [Int: Int])",
        ] {
            let source = format!("{header} {{\n  while ready {{\n    q.removeFirst()\n  }}\n}}\n");
            assert_eq!(count(&source), 0, "{header}");
        }
        assert_eq!(
            count("struct Array {}\nfunc f(_ q: inout Array) {\n  while ready {\n    q.removeFirst()\n  }\n}\n"),
            0
        );
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithLocalsAndMembers_FollowsWhereTheArrayLives() {
        assert_eq!(count("func f() {\n  var q = [1, 2]\n  while ready {\n    q.removeFirst()\n  }\n}\n"), 1);
        assert_eq!(count("func f() {\n  var q = [Int]()\n  while ready {\n    q.removeFirst()\n  }\n}\n"), 1);
        assert_eq!(count("func f() {\n  while ready {\n    var q = [1, 2]\n    q.removeFirst()\n  }\n}\n"), 0);
        assert_eq!(
            count("func f() {\n  var q = [1, 2]\n  while ready {\n    var q = [1]\n    q.removeFirst()\n  }\n}\n"),
            0
        );
        assert_eq!(
            count(
                "final class A {\n  func run() {\n    while ready {\n      queue.removeFirst()\n    }\n  }\n  var queue: [Int] = []\n}\n"
            ),
            1
        );
        assert_eq!(
            count(
                "final class A {\n  var queue: [Int] = []\n  func run() {\n    for _ in 0..<2 {\n      self.queue.removeFirst()\n    }\n  }\n}\n"
            ),
            1
        );
        assert_eq!(
            count(
                "final class A {\n  var queue: [Int] = []\n  func run(_ b: A) {\n    while ready {\n      b.queue.removeFirst()\n    }\n  }\n}\n"
            ),
            0
        );
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithClosuresAndConditionalCompilation_FollowsTheLoop() {
        let kept = "func f(_ q: inout [Int]) {\n  let drop = { q.removeFirst() }\n  while ready {\n    register(drop)\n  }\n}\n";
        assert_eq!(count(kept), 0);
        let each = "func f(_ q: inout [Int], _ xs: [Int]) {\n  xs.forEach { _ in q.removeFirst() }\n}\n";
        assert_eq!(count(each), 1);
        let conditional =
            "func f(_ q: inout [Int]) {\n  while ready {\n#if DEBUG\n    q.removeFirst()\n#endif\n  }\n}\n";
        assert_eq!(count(conditional), 1);
        let text = "func f() {\n  while ready {\n    let s = \"q.removeFirst()\"\n    // q.removeFirst()\n  }\n}\n";
        assert_eq!(count(text), 0);
    }
}
