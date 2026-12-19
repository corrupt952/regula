use std::collections::{HashMap, HashSet};

use super::nodes::{code_in, node_range, node_text};
use super::references::{declared_elsewhere, reference};
use super::safety::{inside_loop_in_same_scope, is_iterated_sequence};
use super::strings;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};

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
    "popFirst",
    "trimPrefix",
    "replace",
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
        let mut changed: HashMap<(usize, &str), bool> = HashMap::new();
        let mut unseen: HashMap<usize, Vec<&str>> = HashMap::new();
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
            let name = node_text(file, receiver).trim();
            let loop_range = node_range(file, inner);
            let changed_here = *changed
                .entry((inner, name))
                .or_insert_with(|| changes(file, loop_range, name) || changed_by_calls(file, loop_range, name));
            if changed_here {
                continue;
            }
            let (start, end) = node_range(file, access);
            reporter.report(
                start,
                end,
                "`String.count` walks every character; reading it on each pass is O(n) each time. Read it once before the loop.",
            );
            reporter.unless(declared_elsewhere(nominal));
            if shared_state(file, receiver) {
                let owner = owning_type(file, start);
                for &callee in unseen.entry(inner).or_insert_with(|| unseen_calls(file, loop_range)).iter() {
                    reporter.unless(Query::Global(callee.to_string()));
                    if let Some(owner) = owner {
                        reporter.unless(Query::HasMember(owner.to_string(), callee.to_string()));
                    }
                }
            }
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
                "final class Buffer {\n  var text = \"\"\n  func fill() { text.append(\"x\") }\n  func run() {\n    while text.count < 10 { fill() }\n  }\n}",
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
fn changes(file: &SourceFile, (start, end): (usize, usize), name: &str) -> bool {
    let code = code_in(file, start, end);
    let text = |at: usize| code.get(at).map(|&token| file.token_text(token));
    let mut parts = name.rsplit('.').map(str::trim);
    let word = parts.next().unwrap_or(name);
    let qualifier = parts.next();
    (0..code.len()).any(|at| {
        if text(at) != Some(word) {
            return false;
        }
        let dotted = at >= 2 && text(at - 1) == Some(".");
        let first = if dotted { at - 2 } else { at };
        let same = if dotted {
            text(at - 2) == qualifier || (qualifier.is_none() && text(at - 2) == Some("self"))
        } else {
            qualifier.is_none() || qualifier == Some("self")
        };
        if !same {
            return false;
        }
        let operator = text(at + 1).unwrap_or_default();
        let assigned = operator.ends_with('=') && !matches!(operator, "==" | "!=" | "<=" | ">=" | "===" | "!==");
        let mutated = operator == "." && text(at + 2).is_some_and(|method| MUTATING.contains(&method));
        let borrowed = first > 0 && text(first - 1) == Some("&");
        assigned || mutated || borrowed
    })
}

fn changed_by_calls(file: &SourceFile, region: (usize, usize), name: &str) -> bool {
    let word = name.rsplit('.').next().unwrap_or(name).trim();
    let mut pending = called_in(file, region);
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(callee) = pending.pop() {
        if !seen.insert(callee) {
            continue;
        }
        for decl in file.decls.iter().filter(|decl| decl.name.as_deref() == Some(callee)) {
            let source = match decl.kind {
                DeclKind::Func => decl.body,
                DeclKind::Var | DeclKind::Let => decl.value,
                _ => None,
            };
            let Some((open, close)) = source else { continue };
            let body = (file.tokens[open].start(), file.tokens[close].end());
            if changes(file, body, word) {
                return true;
            }
            pending.extend(called_in(file, body));
        }
    }
    false
}

fn shared_state(file: &SourceFile, receiver: usize) -> bool {
    let syntax = &file.syntax;
    if syntax.kind(receiver) != NodeKind::DeclReferenceExpr {
        return true;
    }
    let name = node_text(file, receiver).trim();
    if file.bindings().parameter_of(name, node_range(file, receiver).0).is_some() {
        return false;
    }
    file.bindings()
        .declared_by(name, node_range(file, receiver).0)
        .is_none_or(|declared| matches!(file.decls[declared].context, Context::TypeBody | Context::File))
}

fn owning_type(file: &SourceFile, at: usize) -> Option<&str> {
    let mut current =
        super::lint::enclosing_decl(file, at).and_then(|decl| file.decls.iter().position(|d| std::ptr::eq(d, decl)));
    while let Some(index) = current {
        let decl = &file.decls[index];
        if matches!(
            decl.kind,
            DeclKind::Class | DeclKind::Struct | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
        ) {
            return decl.name.as_deref();
        }
        current = decl.parent;
    }
    None
}

fn unseen_calls(file: &SourceFile, region: (usize, usize)) -> Vec<&str> {
    let mut pending = called_in(file, region);
    let mut seen: HashSet<&str> = HashSet::new();
    let mut unseen = Vec::new();
    while let Some(callee) = pending.pop() {
        if !seen.insert(callee) {
            continue;
        }
        let mut declared = false;
        for decl in file.decls.iter().filter(|decl| decl.name.as_deref() == Some(callee)) {
            declared = true;
            let source = match decl.kind {
                DeclKind::Func => decl.body,
                DeclKind::Var | DeclKind::Let => decl.value,
                _ => None,
            };
            if let Some((open, close)) = source {
                pending.extend(called_in(file, (file.tokens[open].start(), file.tokens[close].end())));
            }
        }
        if !declared {
            unseen.push(callee);
        }
    }
    unseen
}

fn called_in(file: &SourceFile, (start, end): (usize, usize)) -> Vec<&str> {
    let syntax = &file.syntax;
    syntax
        .of_kind(NodeKind::FunctionCallExpr)
        .filter(|&call| (start..end).contains(&(syntax.nodes[call].start as usize)))
        .filter_map(|call| {
            let callee = syntax.children(call).first()?;
            match syntax.kind(callee) {
                NodeKind::DeclReferenceExpr => Some(node_text(file, callee).trim()),
                NodeKind::MemberAccessExpr => {
                    let base = syntax.children(callee).first()?;
                    let own =
                        syntax.kind(base) == NodeKind::DeclReferenceExpr && node_text(file, base).trim() == "self";
                    own.then(|| node_text(file, callee).rsplit('.').next().map(str::trim)).flatten()
                }
                _ => None,
            }
        })
        .collect()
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

    fn reported(source: &str) -> Vec<(String, String)> {
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(StringCountInLoop.id(), Severity::Warning);
        StringCountInLoop.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter
            .findings
            .iter()
            .map(|finding| (source[finding.start..finding.end].to_string(), finding.message.clone()))
            .collect()
    }

    #[test]
    fn stringCountInLoop_WithEachLoopKind_ReportsTheCountWithExactMessage() {
        let message = "`String.count` walks every character; reading it on each pass is O(n) each time. Read it once before the loop.";
        for (source, slice) in [
            ("func f(_ t: String) {\n  var i = 0\n  while i < t.count { i += 1 }\n}", "t.count"),
            ("func f(_ t: String) {\n  var i = 0\n  repeat { i += 1 } while i < t.count\n}", "t.count"),
            ("func f(_ t: String) {\n  for i in 0..<3 { use(i + t.count) }\n}", "t.count"),
            ("func f(_ t: String, _ xs: [Int]) {\n  for x in xs where x < t.count { use(x) }\n}", "t.count"),
            ("func f(_ t: String, _ xs: [Int]) {\n  xs.forEach { use($0 + t.count) }\n}", "t.count"),
            ("func f(_ t: String, _ xs: [Int]) {\n  _ = xs.map { $0 + t.count }\n}", "t.count"),
            ("func f(_ t: String, _ xs: [Int]) {\n  _ = xs.filter { $0 < t.count }\n}", "t.count"),
            ("func f(_ t: String, _ xs: [Int]) {\n  _ = xs.reduce(0) { $0 + t.count }\n}", "t.count"),
            ("func f(_ t: String) {\n  var i = 0\n  while i < t.count - 1 { i += 1 }\n}", "t.count"),
            ("func f(_ t: String) {\n  var i = 0\n  while i < t.count, i > 0 { i += 1 }\n}", "t.count"),
            ("func f(_ t: String) {\n  var i = 0\n  while let n = next(), n < t.count { i += 1 }\n}", "t.count"),
            ("func f(_ t: Substring) {\n  var i = 0\n  while i < t.count { i += 1 }\n}", "t.count"),
            ("func f() {\n  let t: String = read()\n  var i = 0\n  while i < t.count { i += 1 }\n}", "t.count"),
            (
                "func f() {\n  let t = String(repeating: \"a\", count: 3)\n  var i = 0\n  while i < t.count { i += 1 }\n}",
                "t.count",
            ),
            (
                "final class A {\n  let text = \"\"\n  func f() {\n    var i = 0\n    while i < self.text.count { i += 1 }\n  }\n}",
                "self.text.count",
            ),
            (
                "actor A {\n  let text = \"\"\n  func f() {\n    var i = 0\n    while i < text.count { i += 1 }\n  }\n}",
                "text.count",
            ),
            ("let text = \"\"\nfunc f() {\n  var i = 0\n  while i < text.count { i += 1 }\n}", "text.count"),
            (
                "func f(_ t: String) {\n  while ready {\n    for c in t { if c == \"a\" && t.count > 2 { use(c) } }\n  }\n}",
                "t.count",
            ),
        ] {
            let found = reported(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!(found[0], (slice.to_string(), message.to_string()), "{source}");
        }
    }

    #[test]
    fn stringCountInLoop_WithTheStringChangedThroughACall_ReportsNothing() {
        for source in [
            "final class A {\n  var buffer = \"\"\n  func fill() { buffer.append(\"x\") }\n  func run() { while buffer.count < 10 { fill() } }\n}",
            "final class A {\n  var buffer = \"\"\n  func fill() { buffer += \"x\" }\n  func run() { while buffer.count < 10 { self.fill() } }\n}",
            "final class A {\n  var buffer = \"\"\n  func fill() { buffer = buffer + \"x\" }\n  func more() { fill() }\n  func run() { while buffer.count < 10 { more() } }\n}",
            "final class A {\n  var buffer = \"\"\n  func fill() { self.buffer.removeAll() }\n  func run() { while self.buffer.count < 10 { fill() } }\n}",
            "final class A {\n  var buffer = \"\"\n  func fill() { fill() ; buffer.append(\"x\") }\n  func run() { while buffer.count < 10 { fill() } }\n}",
            "func f() {\n  var s = \"\"\n  func add() { s += \"x\" }\n  while s.count < 3 { add() }\n}",
            "func f() {\n  var s = \"\"\n  let add = { s += \"x\" }\n  while s.count < 3 { add() }\n}",
            "var buffer = \"\"\nfunc fill() { buffer.append(\"x\") }\nfunc run() { while buffer.count < 10 { fill() } }",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
    }

    #[test]
    fn stringCountInLoop_WithCallsThatLeaveTheStringAlone_StillReports() {
        for source in [
            "final class A {\n  var buffer = \"\"\n  func log() { print(1) }\n  func run() { while buffer.count < 10 { log() } }\n}",
            "final class A {\n  var buffer = \"\"\n  func fill() { other.append(\"x\") }\n  func run() { while buffer.count < 10 { fill() } }\n}",
            "final class A {\n  var buffer = \"\"\n  func run() { while buffer.count < 10 { delegate.fill() } }\n}",
            "final class A {\n  var buffer = \"\"\n  func run() { while buffer.count < 10 { unknown() } }\n}",
        ] {
            assert_eq!(count(source), 1, "{source}");
        }
    }

    #[test]
    fn stringCountInLoop_WithTheSubstringChangedByAPop_ReportsNothing() {
        for body in [
            "_ = s.popFirst()",
            "_ = s.popLast()",
            "s.trimPrefix(\"a\")",
            "s.removeFirst()",
            "s.replace(\"a\", with: \"b\")",
        ] {
            let source = format!("func f(_ s: inout Substring) {{\n  while s.count > 1 {{\n    {body}\n  }}\n}}\n");

            assert_eq!(count(&source), 0, "{body}");
        }
        let untouched = "func f(_ s: inout Substring) {\n  while s.count > 1 {\n    use(s.first)\n  }\n}\n";
        assert_eq!(count(untouched), 1);
    }

    #[test]
    fn stringCountInLoop_WithAnotherReceiverChangedUnderTheSameName_StillReports() {
        for body in [
            "other.text.append(\"x\")",
            "other.text += \"x\"",
            "other.text = \"x\"",
            "use(&other.text)",
            "a.b.text.removeAll()",
        ] {
            let source = format!(
                "func f(_ text: String, _ other: Box, _ a: Box) {{\n  var i = 0\n  while i < text.count {{\n    {body}\n    i += 1\n  }}\n}}\n"
            );

            assert_eq!(reported(&source).len(), 1, "{body}");
        }
    }

    #[test]
    fn stringCountInLoop_WithTheQualifiedReceiverChanged_ReportsNothing() {
        for (receiver, body) in [
            ("self.text", "text.append(\"x\")"),
            ("text", "self.text.append(\"x\")"),
            ("self.text", "self.text += \"x\""),
        ] {
            let source = format!(
                "final class A {{\n  var text = \"\"\n  func f(_ other: Box) {{\n    var i = 0\n    while i < {receiver}.count {{\n      {body}\n      i += 1\n    }}\n  }}\n}}\n"
            );

            assert_eq!(count(&source), 0, "{receiver}: {body}");
        }
    }

    #[test]
    fn stringCountInLoop_WithLookAlikes_ReportsNothing() {
        for source in [
            "func f(_ t: [String]) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "func f(_ t: Set<String>) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "func f(_ t: [String: Int]) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "func f(_ t: Data) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < t.utf8.count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < t.utf16.count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < t.unicodeScalars.count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < t.components(separatedBy: \",\").count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < t.split(separator: \",\").count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < t.lines.count { i += 1 }\n}",
            "func f(_ t: String?) {\n  var i = 0\n  while i < (t?.count ?? 0) { i += 1 }\n}",
            "func f(_ t: String!) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < t.count() { i += 1 }\n}",
            "func f(_ t: String) {\n  let count = t.count\n  var i = 0\n  while i < count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < other.text.count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < make().count { i += 1 }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < \"abc\".count { i += 1 }\n}",
            "struct Text { var count = 0 }\nfunc f(_ t: Text) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "protocol Sized { var count: Int { get } }\nfunc f(_ t: some Sized) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "func f<T: Collection>(_ t: T) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "typealias String = [Int]\nfunc f(_ t: String) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "func f() {\n  var i = 0\n  while i < 3 {\n    let t = \"abc\"\n    use(t.count)\n    i += 1\n  }\n}",
            "func f(_ t: String) {\n  for c in t { use(c) }\n  for i in 0..<t.count { use(i) }\n  for i in stride(from: 0, to: t.count, by: 2) { use(i) }\n  for i in (0..<t.count).reversed() { use(i) }\n}",
            "func f(_ t: String) -> Int {\n  let n = t.count\n  return n\n}",
            "func f(_ t: String) {\n  let a = t.count\n  let b = t.count\n  use(a, b)\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < 3 {\n    // t.count\n    /* t.count */\n    use(\"t.count \\(i)\")\n    i += 1\n  }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < 3 {\n    use(\"\"\"\n    t.count\n    \"\"\")\n    i += 1\n  }\n}",
            "func f(_ t: String) {\n  let measure = { t.count }\n  let g = { () -> Int in\n    return t.count\n  }\n}",
            "func f(_ t: String) {\n  var i = 0\n  while i < 3 {\n    func inner() -> Int { t.count }\n    i += 1\n  }\n}",
            "func f(_ t: String) {\n  Task { use(t.count) }\n  DispatchQueue.main.async { use(t.count) }\n}",
            "func f(_ t: String, _ xs: [Int]) {\n  _ = xs.lazy.map { $0 + t.count }\n  _ = xs.sorted { $0 < t.count }\n  _ = xs.first { $0 < t.count }\n}",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
    }

    #[test]
    fn stringCountInLoop_WithTheStringChangedByTheLoop_ReportsNothing() {
        for body in [
            "s.append(contentsOf: t)",
            "s.insert(contentsOf: t, at: s.endIndex)",
            "s.removeFirst()",
            "s.removeLast()",
            "s.removeSubrange(s.startIndex..<s.endIndex)",
            "s.replaceSubrange(s.startIndex..<s.endIndex, with: t)",
            "s.removeAll(keepingCapacity: true)",
            "s.popLast()",
            "s += t",
            "s = s + t",
            "s = String(s.dropFirst())",
            "swap(&s, &other)",
            "mutate(&s)",
            "self.s = t",
            "s.reserveCapacity(10)",
            "s.write(t)",
        ] {
            let source = format!(
                "func f(_ s: inout String, _ t: String) {{\n  while ready {{\n    {body}\n    use(s.count)\n  }}\n}}\n"
            );
            assert_eq!(count(&source), 0, "{body}");
        }
    }

    #[test]
    fn stringCountInLoop_WithAnotherNameChanged_StillReports() {
        for body in [
            "other.append(\"x\")",
            "other += t",
            "other = s",
            "swap(&other, &more)",
            "use(s == t)",
            "use(s.hasPrefix(t))",
            "use(s.first)",
            "let copy = s",
            "var copy = s\n    copy.append(\"x\")",
        ] {
            let source = format!(
                "func f(_ s: String, _ t: String, _ other: inout String, _ more: inout String) {{\n  while ready {{\n    {body}\n    use(s.count)\n  }}\n}}\n"
            );
            assert_eq!(count(&source), 1, "{body}");
        }
    }

    #[test]
    fn stringCountInLoop_WithNestedLoops_ChecksTheInnermostOne() {
        let inner_changes =
            "func f(_ s: inout String) {\n  while a {\n    while s.count < 3 {\n      s.append(\"x\")\n    }\n  }\n}\n";
        assert_eq!(count(inner_changes), 0);
        let outer_changes = "func f(_ s: inout String) {\n  while a {\n    s.append(\"x\")\n    for _ in 0..<3 {\n      use(s.count)\n    }\n  }\n}\n";
        assert_eq!(count(outer_changes), 1);
        let both_read =
            "func f(_ s: String) {\n  while a {\n    use(s.count)\n    while b {\n      use(s.count)\n    }\n  }\n}\n";
        assert_eq!(count(both_read), 2);
    }

    #[test]
    fn stringCountInLoop_WithManyReadsInOneLoop_StaysFast() {
        let reads: String = (0..6000).map(|i| format!("    use(t.count + {i})\n")).collect();
        let source = format!("func f(_ t: String) {{\n  while ready {{\n{reads}  }}\n}}\n");
        let started = std::time::Instant::now();
        assert_eq!(count(&source), 6000);
        assert!(started.elapsed() < std::time::Duration::from_secs(6));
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
