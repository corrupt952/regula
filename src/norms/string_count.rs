use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use super::nodes::{bare, code_in, node_range, node_text};
use super::references::{Resolved, declaration, declared_elsewhere, declared_elsewhere_any, resolve};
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

const STRINGS: &[&str] = &["String", "Substring"];

pub(super) struct StringCountInLoop;

impl Norm for StringCountInLoop {
    norm_meta! {
        id: "string-count-in-loop",
        group: Safety,
        description: "Read `String.count` once before the loop instead of in its condition or body when the loop does not change the string; `count` walks every character, so each read is O(n)",
        references: &["https://developer.apple.com/documentation/swift/string/count"],
        scan_needs: crate::module::ScanNeeds::CHANGES.with(crate::module::ScanNeeds::NOMINALS),
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let call_index = CallIndex::of(file);
        let mut changed: HashMap<(usize, &str), bool> = HashMap::new();
        let mut reached: HashMap<usize, Vec<String>> = HashMap::new();
        let mut called: HashMap<(usize, &str), Vec<&str>> = HashMap::new();
        for access in syntax.of_kind(NodeKind::MemberAccessExpr) {
            let parts = syntax.children(access);
            let Some(receiver) = parts.first().filter(|_| parts.len() == 1) else { continue };
            if node_text(file, access).rsplit('.').next().map(str::trim) != Some("count") {
                continue;
            }
            if syntax.parent(access).is_some_and(|parent| syntax.kind(parent) == NodeKind::FunctionCallExpr) {
                continue;
            }
            let (declared_at, nominal, lookup) = match resolve(file, receiver, STRINGS) {
                Some(Resolved::Here(nominal, declared_at)) => (declared_at, Some(nominal), None),
                Some(Resolved::Elsewhere(declared_at, lookup)) => (declared_at, None, Some(lookup)),
                None => continue,
            };
            if !inside_loop_in_same_scope(file, access) {
                continue;
            }
            let Some(inner) = innermost_loop(file, access) else { continue };
            if node_range(file, inner).0 < declared_at || compared_with_zero(file, access) {
                continue;
            }
            if syntax.kind(inner) == NodeKind::ClosureExpr && node_range(file, inner).0 == declared_at {
                continue;
            }
            let name = node_text(file, receiver).trim();
            let loop_range = node_range(file, inner);
            let shared = shared_state(file, receiver);
            let aliased = shared && aliasable(file, receiver);
            let changed_here = *changed.entry((inner, name)).or_insert_with(|| {
                changes(file, loop_range, name, aliased)
                    || call_index.changed_by_calls(loop_range, name, shared, aliased)
            });
            if changed_here {
                continue;
            }
            let (start, end) = node_range(file, access);
            reporter.report(
                start,
                end,
                "`String.count` walks every character; reading it on each pass is O(n) each time. Read it once before the loop.",
            );
            let methods =
                called.entry((inner, name)).or_insert_with(|| methods_called_on(file, loop_range, name, aliased));
            for method in methods.iter() {
                for owner in
                    nominal.map_or(STRINGS, |nominal| if nominal == "String" { &STRINGS[..1] } else { &STRINGS[1..] })
                {
                    reporter.unless(Query::MutatingStringMethod((*owner).to_string(), (*method).to_string()));
                }
            }
            match (nominal, lookup) {
                (Some(nominal), _) => reporter.unless(declared_elsewhere(nominal)),
                (None, Some(lookup)) => {
                    reporter.unless(lookup.unless_other_than(STRINGS));
                    reporter.unless(declared_elsewhere_any(STRINGS));
                }
                (None, None) => {}
            }
            if shared {
                let callees = reached.entry(inner).or_insert_with(|| call_index.reachable_calls(loop_range));
                if !callees.is_empty() {
                    let word = name.rsplit('.').next().unwrap_or(name).trim();
                    reporter.unless(Query::ChangesThrough(callees.clone(), word.to_string()));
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
                "extension String {\n  mutating func dropLastWord() {\n    removeLast()\n  }\n}\nfunc shorten(_ text: inout String) {\n  while text.count > 20 {\n    text.dropLastWord()\n  }\n}",
                "func f(_ names: [String]) -> [Int] {\n  names.map { $0.count }\n}",
                "func f(_ names: [String]) -> Int {\n  names.reduce(into: 0) { $0 += $1.count }\n}",
                "func f(_ text: String) {\n  while ready {\n    use(text.count())\n  }\n}",
                "func f() {\n  while ready {\n    use(\"text.count\")\n  }\n}",
                "final class Buffer {\n  var text = \"\"\n  func fill() { text.append(\"x\") }\n  func run() {\n    while text.count < 10 { fill() }\n  }\n}",
                "final class Buffer {\n  var text = \"\"\n  func run(_ other: Buffer) {\n    while text.count < 10 { other.text.append(\"x\") }\n  }\n}",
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

fn lvalue_start(code: &[usize], file: &SourceFile, at: usize) -> usize {
    let text = |index: usize| file.token_text(code[index]);
    let mut first = at;
    while first >= 2 && text(first - 1) == "." {
        first -= 2;
        loop {
            if first > 0 && matches!(text(first), "!" | "?") {
                first -= 1;
            } else if first > 0 && text(first) == "]" {
                let mut depth = 1usize;
                while first > 0 && depth > 0 {
                    first -= 1;
                    match text(first) {
                        "]" => depth += 1,
                        "[" => depth -= 1,
                        _ => {}
                    }
                }
                if depth == 0 && first > 0 {
                    first -= 1;
                } else {
                    return first;
                }
            } else {
                break;
            }
        }
    }
    first
}

#[expect(
    clippy::disallowed_methods,
    reason = "a token ending in `=` is Swift's assignment operator, which the comparison operators are excluded from by name"
)]
pub(crate) fn changed_words<'a>(
    file: &'a SourceFile,
    (start, end): (usize, usize),
    mut each: impl FnMut(&'a str, Option<&'a str>) -> bool,
) -> bool {
    let code = code_in(file, start, end);
    let text = |at: usize| code.get(at).map(|&token| file.token_text(token));
    (0..code.len()).any(|at| {
        let Some(word) = text(at) else { return false };
        let dotted = at >= 2 && text(at - 1) == Some(".");
        let first = lvalue_start(&code, file, at);
        let operator = text(at + 1).unwrap_or_default();
        let assigned = operator.ends_with('=') && !matches!(operator, "==" | "!=" | "<=" | ">=" | "===" | "!==");
        let mutated = operator == "." && text(at + 2).is_some_and(|method| MUTATING.contains(&method));
        let borrowed = first > 0 && text(first - 1) == Some("&");
        (assigned || mutated || borrowed) && each(word, if dotted { text(at - 2) } else { None })
    })
}

fn changes(file: &SourceFile, region: (usize, usize), name: &str, any_receiver: bool) -> bool {
    let parts: Vec<&str> = name.split('.').map(str::trim).collect();
    changed_words(file, region, |changed, receiver| {
        parts.iter().enumerate().any(|(at, &word)| {
            let qualifier = at.checked_sub(1).map(|before| parts[before]);
            changed == word
                && (any_receiver
                    || match receiver {
                        Some(receiver) => Some(receiver) == qualifier || (qualifier.is_none() && receiver == "self"),
                        None => qualifier.is_none() || qualifier == Some("self"),
                    })
        })
    })
}

fn receiver_tokens(name: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    for (index, part) in name.split('.').map(str::trim).filter(|part| !part.is_empty()).enumerate() {
        if index > 0 {
            tokens.push(".");
        }
        tokens.push(part);
    }
    tokens
}

fn methods_called_on<'a>(
    file: &'a SourceFile,
    (start, end): (usize, usize),
    name: &str,
    aliased: bool,
) -> Vec<&'a str> {
    let code = code_in(file, start, end);
    let texts: Vec<&str> = code.iter().map(|&token| file.token_text(token)).collect();
    let receiver = receiver_tokens(name);
    let unqualified = match receiver.as_slice() {
        ["self", ".", rest @ ..] if !rest.is_empty() => Some(rest),
        _ => None,
    };
    let mut methods: Vec<&str> = (0..texts.len())
        .filter_map(|at| {
            let preceded_by_dot = at > 0 && texts[at - 1] == ".";
            let preceded_by_self_dot = at >= 2 && texts[at - 1] == "." && texts[at - 2] == "self";
            let matched_len = if texts[at..].starts_with(&receiver)
                && (!preceded_by_dot || (unqualified.is_none() && (preceded_by_self_dot || aliased)))
            {
                Some(receiver.len())
            } else if let Some(bare_receiver) = unqualified
                && texts[at..].starts_with(bare_receiver)
                && (!preceded_by_dot || aliased)
            {
                Some(bare_receiver.len())
            } else {
                None
            }?;
            let after = at + matched_len;
            (texts.get(after) == Some(&".") && matches!(texts.get(after + 2), Some(&("(" | "{"))))
                .then(|| texts[after + 1])
        })
        .filter(|method| !MUTATING.contains(method))
        .collect();
    methods.sort_unstable();
    methods.dedup();
    methods
}

struct CallIndex<'a> {
    file: &'a SourceFile,
    calls: OnceCell<Vec<(usize, &'a str, bool)>>,
    bodies: OnceCell<HashMap<&'a str, Vec<(usize, usize)>>>,
}

impl<'a> CallIndex<'a> {
    fn of(file: &'a SourceFile) -> Self {
        Self { file, calls: OnceCell::new(), bodies: OnceCell::new() }
    }

    fn all_calls(&self) -> &[(usize, &'a str, bool)] {
        self.calls.get_or_init(|| {
            let file = self.file;
            let syntax = &file.syntax;
            let mut calls: Vec<(usize, &'a str, bool)> = syntax
                .of_kind(NodeKind::FunctionCallExpr)
                .filter_map(|call| {
                    let callee = syntax.children(call).first()?;
                    let start = syntax.nodes[call].start as usize;
                    match syntax.kind(callee) {
                        NodeKind::DeclReferenceExpr => Some((start, bare(node_text(file, callee).trim()), false)),
                        NodeKind::MemberAccessExpr => {
                            let base = syntax.children(callee).first()?;
                            let own = syntax.kind(base) == NodeKind::DeclReferenceExpr
                                && node_text(file, base).trim() == "self";
                            let name = node_text(file, callee).rsplit('.').next().map(|name| bare(name.trim()))?;
                            Some((start, name, !own))
                        }
                        _ => None,
                    }
                })
                .collect();
            calls.sort_unstable_by_key(|&(start, _, _)| start);
            calls
        })
    }

    fn called_in(&self, (start, end): (usize, usize), members: bool) -> Vec<&'a str> {
        let calls = self.all_calls();
        let first = calls.partition_point(|&(at, _, _)| at < start);
        calls[first..]
            .iter()
            .take_while(|&&(at, _, _)| at < end)
            .filter(|&&(_, _, member_only)| !member_only || members)
            .map(|&(_, name, _)| name)
            .collect()
    }

    fn bodies_named(&self, name: &str) -> &[(usize, usize)] {
        let bodies = self.bodies.get_or_init(|| {
            let file = self.file;
            let mut map: HashMap<&'a str, Vec<(usize, usize)>> = HashMap::new();
            for decl in &file.decls {
                let Some(decl_name) = decl.name.as_deref() else { continue };
                let Some((open, close)) = (match decl.kind {
                    DeclKind::Func => decl.body,
                    DeclKind::Var | DeclKind::Let => decl.value,
                    _ => None,
                }) else {
                    continue;
                };
                map.entry(decl_name).or_default().push((file.tokens[open].start(), file.tokens[close].end()));
            }
            map
        });
        bodies.get(name).map_or(&[], Vec::as_slice)
    }

    fn changed_by_calls(&self, region: (usize, usize), name: &str, members: bool, any_receiver: bool) -> bool {
        let word = name.rsplit('.').next().unwrap_or(name).trim();
        let mut pending = self.called_in(region, members);
        let mut seen: HashSet<&str> = HashSet::new();
        while let Some(callee) = pending.pop() {
            if !seen.insert(callee) {
                continue;
            }
            for &body in self.bodies_named(callee) {
                if changes(self.file, body, word, any_receiver) {
                    return true;
                }
                pending.extend(self.called_in(body, members));
            }
        }
        false
    }

    fn reachable_calls(&self, region: (usize, usize)) -> Vec<String> {
        let mut pending = self.called_in(region, true);
        let mut seen: HashSet<&str> = HashSet::new();
        while let Some(callee) = pending.pop() {
            if !seen.insert(callee) {
                continue;
            }
            for &body in self.bodies_named(callee) {
                pending.extend(self.called_in(body, true));
            }
        }
        let mut reached: Vec<String> = seen.into_iter().map(str::to_string).collect();
        reached.sort_unstable();
        reached
    }
}

fn aliasable(file: &SourceFile, receiver: usize) -> bool {
    let Some(declared) = declaration(file, receiver) else { return true };
    let decl = &file.decls[declared];
    if decl.context != Context::TypeBody {
        return false;
    }
    if decl.is_static() {
        return true;
    }
    let Some(owner) = decl.parent.map(|parent| &file.decls[parent]) else { return true };
    match owner.kind {
        DeclKind::Struct | DeclKind::Enum => false,
        DeclKind::Extension => !file
            .decls
            .iter()
            .any(|other| matches!(other.kind, DeclKind::Struct | DeclKind::Enum) && other.name == owner.name),
        _ => true,
    }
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

pub(crate) fn callee_name(file: &SourceFile, callee: usize, members: bool) -> Option<&str> {
    let syntax = &file.syntax;
    match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => Some(bare(node_text(file, callee).trim())),
        NodeKind::MemberAccessExpr => {
            let base = syntax.children(callee).first()?;
            let own = syntax.kind(base) == NodeKind::DeclReferenceExpr && node_text(file, base).trim() == "self";
            (own || members).then(|| node_text(file, callee).rsplit('.').next().map(|name| bare(name.trim()))).flatten()
        }
        _ => None,
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn count(source: &str) -> usize {
        crate::module::settled(StringCountInLoop, &[source]).remove(0).len()
    }

    #[test]
    fn stringCountInLoop_WithAPropertyDeclaredInAnotherFile_Reports() {
        let declaration = "final class Page {\n  var text: String = \"\"\n  var rows: [Int] = []\n}\n";
        let extension = "extension Page {\n  func run() {\n    var i = 0\n    while i < text.count { i += 1 }\n    while i < rows.count { i += 1 }\n  }\n}\n";

        let found = crate::module::settled(StringCountInLoop, &[declaration, extension]);

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn stringCountInLoop_WithACallResultDeclaredInAnotherFile_Reports() {
        let declaration = "func makeText() -> String { \"\" }\nfunc makeRows() -> [Int] { [] }\n";
        let caller = "func f() {\n  let text = makeText()\n  let rows = makeRows()\n  var i = 0\n  while i < text.count { i += 1 }\n  while i < rows.count { i += 1 }\n}\n";

        let found = crate::module::settled(StringCountInLoop, &[declaration, caller]);

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn stringCountInLoop_WithAChainOfPropertiesAcrossFiles_Reports() {
        let inner = "final class Page {\n  var text: String = \"\"\n  var rows: [Int] = []\n}\n";
        let outer = "final class Book {\n  var page: Page = Page()\n  func run() {\n    var i = 0\n    while i < self.page.text.count { i += 1 }\n    while i < self.page.rows.count { i += 1 }\n  }\n}\n";

        let found = crate::module::settled(StringCountInLoop, &[inner, outer]);

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn stringCountInLoop_WithAnInheritedMemberDeclaredInAnotherFile_Reports() {
        let base = "class Base {\n  var text: String = \"\"\n}\nprotocol Titled {}\nextension Titled {\n  var title: String { get { \"\" } set {} }\n}\nfinal class Other {}\n";
        let users = "final class Child: Base {\n  func run() {\n    var i = 0\n    while i < text.count { i += 1 }\n    while i < self.text.count { i += 1 }\n  }\n}\nstruct Item: Titled {\n  func run() {\n    var i = 0\n    while i < title.count { i += 1 }\n  }\n}\nextension Other {\n  func run() {\n    var i = 0\n    while i < text.count { i += 1 }\n  }\n}\n";

        let found = crate::module::settled(StringCountInLoop, &[base, users]);

        assert_eq!(found[1].len(), 3);
    }

    #[test]
    fn stringCountInLoop_WithShorthandClosureParameters_FollowsTheElementType() {
        let source = "func f(_ lines: [String], _ numbers: [Int]) {\n  var i = 0\n  lines.forEach { while i < $0.count { i += 1 } }\n  numbers.forEach { while i < $0.count { i += 1 } }\n  _ = numbers.reduce(into: \"\") { while i < $0.count { i += 1 } }\n  _ = lines.reduce(into: 0) { while i < $1.count { i += 1 } }\n}\n";

        let found = crate::module::settled(StringCountInLoop, &[source]);

        assert_eq!(found[0].len(), 3);
    }

    #[test]
    fn stringCountInLoop_WithTheElementOfTheIteratingClosure_ReportsNothing() {
        for source in [
            "func total(_ names: [String]) -> Int {\n  var sum = 0\n  names.forEach { sum += $0.count }\n  return sum\n}\n",
            "func lengths(_ names: [String]) -> [Int] {\n  names.map { $0.count }\n}\n",
            "func total(_ names: [String]) -> Int {\n  names.reduce(into: 0) { $0 += $1.count }\n}\n",
            "func widths(_ names: [String]) -> [Int] {\n  names.compactMap { $0.count > 3 ? $0.count : nil }\n}\n",
            "func lengths(_ names: [String]) -> [Int] {\n  names.map { (name: String) in name.count }\n}\n",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
        let other_string =
            "func f(_ names: [String], _ text: String) {\n  names.forEach { use($0.count + text.count) }\n}\n";
        assert_eq!(count(other_string), 1);
        let inner_loop =
            "func f(_ names: [String]) {\n  var i = 0\n  names.forEach { while i < $0.count { i += 1 } }\n}\n";
        assert_eq!(count(inner_loop), 1);
    }

    #[test]
    fn stringCountInLoop_WithAMutatingMethodOfTheProject_ReportsNothing() {
        let extension = "extension String {\n  mutating func dropLastWord() {\n    while let last = last, last != \" \" {\n      removeLast()\n    }\n  }\n}\n";
        let caller =
            "func shorten(_ text: inout String) {\n  while text.count > 20 {\n    text.dropLastWord()\n  }\n}\n";

        assert_eq!(crate::module::settled(StringCountInLoop, &[&format!("{extension}{caller}")])[0].len(), 0);
        assert_eq!(crate::module::settled(StringCountInLoop, &[caller, extension])[0].len(), 0);
        assert_eq!(crate::module::settled(StringCountInLoop, &[caller])[0].len(), 1);
        let unrelated = "func shorten(_ text: inout String) {\n  while text.count > 20 {\n    text.dropLastWord()\n  }\n}\nextension Array {\n  mutating func dropLastWord() {}\n}\n";
        assert_eq!(crate::module::settled(StringCountInLoop, &[unrelated])[0].len(), 1);
        let reads = "func f(_ text: String) {\n  var i = 0\n  while i < text.count {\n    use(text.hasPrefix(\"a\"))\n    i += 1\n  }\n}\n";
        assert_eq!(count(reads), 1);
    }

    #[test]
    fn stringCountInLoop_WithAMutatingMethodOfAConformedProtocolOrATrailingClosure_ReportsNothing() {
        let caller = |call: &str| {
            format!("func shorten(_ text: inout String) {{\n  while text.count > 20 {{\n    {call}\n  }}\n}}\n")
        };
        for (declaration, call) in [
            (
                "extension String {\n  mutating func edit(_ body: (inout String) -> Void) {\n    body(&self)\n  }\n}\n",
                "text.edit { $0.removeLast() }",
            ),
            (
                "extension BidirectionalCollection where Self: RangeReplaceableCollection {\n  mutating func dropTail() {\n    removeLast()\n  }\n}\n",
                "text.dropTail()",
            ),
            (
                "extension TextOutputStream {\n  mutating func line(_ text: String) {\n    write(text + \"\\n\")\n  }\n}\n",
                "text.line(\"x\")",
            ),
            (
                "protocol Trimmable {}\nextension Trimmable {\n  mutating func trim() {}\n}\nextension String: Trimmable {}\n",
                "text.trim()",
            ),
        ] {
            let source = caller(call);

            assert_eq!(crate::module::settled(StringCountInLoop, &[&source, declaration])[0].len(), 0, "{declaration}");
        }
        let unrelated = "struct Buffer {\n  mutating func dropTail() {}\n}\n";
        assert_eq!(crate::module::settled(StringCountInLoop, &[&caller("text.dropTail()"), unrelated])[0].len(), 1);
    }

    #[test]
    fn stringCountInLoop_WithMethodsOfTheSameNameOnOtherTypes_HoldsBackOnlyForAMutatingStringMethod() {
        let caller =
            "func shorten(_ text: inout String) {\n  while text.count > 20 {\n    text.dropLastWord()\n  }\n}\n";
        let substring_caller =
            "func shorten(_ text: inout Substring) {\n  while text.count > 20 {\n    text.dropLastWord()\n  }\n}\n";
        for (extension, expected) in [
            ("extension String {\n  mutating func dropLastWord() {}\n}\n", 0),
            ("extension String {\n  func dropLastWord() -> String { \"\" }\n}\n", 1),
            ("extension String {\n  static func dropLastWord() {}\n}\n", 1),
            ("extension Array {\n  mutating func dropLastWord() {}\n}\n", 1),
            ("extension RangeReplaceableCollection {\n  mutating func dropLastWord() {}\n}\n", 0),
            ("extension StringProtocol {\n  func dropLastWord() -> String { \"\" }\n}\n", 1),
            ("final class Other {\n  func dropLastWord() {}\n}\n", 1),
        ] {
            assert_eq!(
                crate::module::settled(StringCountInLoop, &[caller, extension])[0].len(),
                expected,
                "{extension}"
            );
        }
        let string_only = "extension String {\n  mutating func dropLastWord() {}\n}\n";
        assert_eq!(crate::module::settled(StringCountInLoop, &[substring_caller, string_only])[0].len(), 1);
        let substring_extension = "extension Substring {\n  mutating func dropLastWord() {}\n}\n";
        assert_eq!(crate::module::settled(StringCountInLoop, &[substring_caller, substring_extension])[0].len(), 0);
    }

    #[test]
    fn stringCountInLoop_WithAGenericParameterNamedLikeTheType_ReportsNothing() {
        for source in [
            "protocol Sized { var count: Int { get } }\nfunc f<String: Sized>(_ t: String) {\n  var i = 0\n  while i < t.count { i += 1 }\n}",
            "protocol Sized { var count: Int { get } }\nfinal class Box<Substring: Sized> {\n  func f(_ t: Substring) {\n    var i = 0\n    while i < t.count { i += 1 }\n  }\n}",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
        let other = "protocol Sized { var count: Int { get } }\nfunc g<String: Sized>(_ t: String) {}\nfunc f(_ t: String) {\n  var i = 0\n  while i < t.count { i += 1 }\n}";
        assert_eq!(count(other), 1);
    }

    #[test]
    fn stringCountInLoop_WithAPrefixOfTheChainReassigned_ReportsNothing() {
        let page = "final class Page {\n  var text: String = \"\"\n}\n";
        for (receiver, body) in [
            ("page.text", "page = pages[i]"),
            ("page.text", "page = pages[i]\n    i += 1"),
            ("self.book.page.text", "book = Book()"),
            ("self.book.page.text", "self.book.page = other"),
            ("book.page.text", "book.page = other"),
            ("self.page.text", "self.page = pages[i]"),
        ] {
            let source = format!(
                "{page}final class Book {{\n  var page: Page = Page()\n  var book: Book! = nil\n  func run(_ pages: [Page], _ other: Page) {{\n    var page: Page = pages[0]\n    var i = 0\n    while i < {receiver}.count {{\n      {body}\n      i += 1\n    }}\n  }}\n}}\n"
            );

            assert_eq!(count(&source), 0, "{receiver}: {body}");
        }
        let unrelated = format!(
            "{page}func run(_ pages: [Page]) {{\n  var page: Page = pages[0]\n  var other: Page = pages[1]\n  var i = 0\n  while i < page.text.count {{\n    other = pages[i]\n    i += 1\n  }}\n}}\n"
        );
        assert_eq!(count(&unrelated), 1);
    }

    #[test]
    fn stringCountInLoop_WithAMemberOfAValueDeclaredInsideTheLoop_ReportsOnlyTheOutsideOnes() {
        let declaration = "final class Page {\n  var text: String = \"\"\n}\n";
        let inside = "func run(_ outside: Page) {\n  while ready {\n    let page: Page = next()\n    use(page.text.count)\n  }\n}\n";
        let outside = "func run() {\n  let page: Page = next()\n  while ready {\n    use(page.text.count)\n  }\n}\n";
        let parameter = "func run(_ page: Page) {\n  while ready {\n    use(page.text.count)\n  }\n}\n";

        assert_eq!(crate::module::settled(StringCountInLoop, &[declaration, inside])[1].len(), 0);
        assert_eq!(crate::module::settled(StringCountInLoop, &[declaration, outside])[1].len(), 1);
        assert_eq!(crate::module::settled(StringCountInLoop, &[declaration, parameter])[1].len(), 1);
    }

    #[test]
    fn stringCountInLoop_WithShorthandElementsDeclaredInAnotherFile_Reports() {
        let declaration = "final class Page {\n  var lines: [String] = []\n  var numbers: [Int] = []\n}\nfunc makeLines() -> [String] { [] }\n";
        let users = "extension Page {\n  func run() {\n    var i = 0\n    lines.forEach { while i < $0.count { i += 1 } }\n    numbers.forEach { while i < $0.count { i += 1 } }\n    self.lines.forEach { while i < $0.count { i += 1 } }\n    let made = makeLines()\n    made.forEach { while i < $0.count { i += 1 } }\n  }\n}\n";

        let found = crate::module::settled(StringCountInLoop, &[declaration, users]);

        assert_eq!(found[1].len(), 3);
    }

    #[test]
    fn stringCountInLoop_WithAClosureParameter_ReportsTheString() {
        let caller = "func f(_ lines: [String]) {\n  var i = 0\n  _ = lines.reduce(into: \"\") { text, line in\n    while i < text.count { i += 1 }\n  }\n  _ = lines.reduce(into: [Int]()) { rows, line in\n    while i < rows.count { i += 1 }\n  }\n  let measure = { (note: String) in\n    while i < note.count { i += 1 }\n  }\n}\n";

        let found = crate::module::settled(StringCountInLoop, &[caller]);

        assert_eq!(found[0].len(), 2);
    }

    fn in_loop(body: &str) -> String {
        format!("func f(_ s: inout String, _ t: String) {{\n  while ready {{\n    {body}\n  }}\n}}\n")
    }

    fn reported(source: &str) -> Vec<(String, String)> {
        crate::module::settled(StringCountInLoop, &[source])
            .remove(0)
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
    fn stringCountInLoop_WithAFunctionInAnotherFile_FollowsWhatItChanges() {
        let member = "final class Buffer {\n  var text = \"\"\n  func run() {\n    while text.count < 10 {\n      fill()\n    }\n  }\n}\n";
        let global = "var log = \"\"\nfunc run() {\n  while log.count < 10 {\n    step()\n  }\n}\n";
        let nested =
            "var log = \"\"\nfunc run() {\n  func each() { step() }\n  while log.count < 10 {\n    each()\n  }\n}\n";
        for (caller, others, expected) in [
            (member, vec!["extension Buffer {\n  func fill() { text.append(\"x\") }\n}\n"], 0),
            (member, vec!["extension Buffer {\n  func fill() { grow(&text) }\n}\n"], 0),
            (member, vec!["extension Buffer {\n  func fill() { self.text = \"\" }\n}\n"], 0),
            (member, vec!["extension Buffer {\n  func fill() { print(text) }\n}\n"], 1),
            (member, vec!["func fill() {}\n"], 1),
            (member, vec!["extension Buffer {\n  func fill() { more() }\n}\n", "func more() { print(1) }\n"], 1),
            (
                member,
                vec![
                    "extension Buffer {\n  func fill() { more() }\n}\n",
                    "extension Buffer {\n  func more() { text += \"x\" }\n}\n",
                ],
                0,
            ),
            (global, vec!["func step() { log.append(\"x\") }\n"], 0),
            (global, vec!["func step() { print(log) }\n"], 1),
            (global, vec!["let step = { log.removeAll() }\n"], 0),
            (nested, vec!["func step() { log.append(\"x\") }\n"], 0),
            (nested, vec!["func step() { print(log) }\n"], 1),
        ] {
            let sources: Vec<&str> = std::iter::once(caller).chain(others.iter().copied()).collect();
            let found = crate::module::settled(StringCountInLoop, &sources);

            assert_eq!(found[0].len(), expected, "{others:?}");
        }
    }

    #[test]
    fn stringCountInLoop_WithTheStringChangedThroughAnAlias_ReportsNothing() {
        for source in [
            "final class A {\n  var text = \"\"\n  func f(_ other: A) {\n    while text.count < 10 {\n      other.text.append(\"x\")\n    }\n  }\n}\n",
            "final class A {\n  var text = \"\"\n  func f() {\n    let me = self\n    while text.count < 10 {\n      me.text += \"x\"\n    }\n  }\n}\n",
            "actor A {\n  var text = \"\"\n  func f(_ other: A) async {\n    while text.count < 10 {\n      await other.grow()\n    }\n  }\n  func grow() { text.append(\"x\") }\n}\n",
            "final class A {\n  var text = \"\"\n  var helper: Helper?\n  func f() {\n    while text.count < 10 {\n      helper?.refill()\n    }\n  }\n}\nfinal class Helper {\n  unowned let owner: A\n  init(owner: A) { self.owner = owner }\n  func refill() { owner.text.append(\"x\") }\n}\n",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
        let elsewhere = "final class A {\n  var text = \"\"\n  var helper: Helper?\n  func f() {\n    while text.count < 10 {\n      helper?.refill()\n    }\n  }\n}\n";
        for (other, expected) in [
            ("final class Helper {\n  unowned let owner: A\n  func refill() { owner.text.append(\"x\") }\n}\n", 0),
            ("final class Helper {\n  unowned let owner: A\n  func refill() { print(owner.text) }\n}\n", 1),
        ] {
            let found = crate::module::settled(StringCountInLoop, &[elsewhere, other]);

            assert_eq!(found[0].len(), expected, "{other}");
        }
    }

    #[test]
    fn stringCountInLoop_WithAValueOfTheSameNameChangedElsewhere_StillReports() {
        for source in [
            "struct A {\n  var text = \"\"\n  func f(_ other: inout A) {\n    var i = 0\n    while i < text.count {\n      other.text.append(\"x\")\n      i += 1\n    }\n  }\n}\n",
            "var text = \"\"\nfunc f(_ other: inout Box) {\n  var i = 0\n  while i < text.count {\n    other.text.append(\"x\")\n    i += 1\n  }\n}\n",
            "func f(_ text: String, _ other: Box) {\n  var i = 0\n  while i < text.count {\n    other.refill()\n    i += 1\n  }\n}\nfinal class Box {\n  var text = \"\"\n  func refill() { text.append(\"x\") }\n}\n",
        ] {
            assert_eq!(count(source), 1, "{source}");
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

    #[test]
    fn stringCountInLoop_WithAMutatingMethodOnADottedReceiver_ReportsNothing() {
        let ext = "extension String {\n  mutating func dropLastWord() {\n    removeLast()\n  }\n}\n";
        let self_both = "final class Box {\n  var text = \"\"\n  func run() {\n    while self.text.count > 20 {\n      self.text.dropLastWord()\n    }\n  }\n}\n";
        let self_count_bare_call = "final class Box {\n  var text = \"\"\n  func run() {\n    while self.text.count > 20 {\n      text.dropLastWord()\n    }\n  }\n}\n";
        let bare_count_self_call = "final class Box {\n  var text = \"\"\n  func run() {\n    while text.count > 20 {\n      self.text.dropLastWord()\n    }\n  }\n}\n";
        let member_chain = "final class Leaf {\n  var text = \"\"\n}\nfinal class Box {\n  var leaf = Leaf()\n  func run() {\n    while self.leaf.text.count > 20 {\n      self.leaf.text.dropLastWord()\n    }\n  }\n}\n";
        let param_member = "final class Box {\n  var text = \"\"\n}\nfunc run(_ box: Box) {\n  while box.text.count > 20 {\n    box.text.dropLastWord()\n  }\n}\n";

        for caller in [self_both, self_count_bare_call, bare_count_self_call, member_chain, param_member] {
            assert_eq!(crate::module::settled(StringCountInLoop, &[caller, ext])[0].len(), 0, "{caller}");
        }

        let non_mutating = "extension String {\n  func peek() -> Int { 0 }\n}\n";
        let reads = "final class Box {\n  var text = \"\"\n  func run() {\n    var i = 0\n    while i < self.text.count {\n      _ = self.text.peek()\n      i += 1\n    }\n  }\n}\n";
        assert_eq!(crate::module::settled(StringCountInLoop, &[reads, non_mutating])[0].len(), 1);
    }

    #[test]
    fn stringCountInLoop_WithAChainedInoutBorrow_ReportsNothing() {
        let leaf = "final class Leaf {\n  var text = \"\"\n}\nfinal class Mid {\n  var leaf = Leaf()\n  var optLeaf: Leaf? = Leaf()\n  var leaves: [Leaf] = [Leaf()]\n}\n";
        let direct_chain = format!(
            "{leaf}final class Root {{\n  var mid = Mid()\n  func run() {{\n    while self.mid.leaf.text.count < 10 {{\n      mutate(&self.mid.leaf.text)\n    }}\n  }}\n}}\n"
        );
        let helper_same_file = format!(
            "{leaf}final class Root {{\n  var mid = Mid()\n  var text = \"\"\n  func fill() {{ mutate(&self.mid.leaf.text) }}\n  func run() {{\n    while text.count < 10 {{\n      fill()\n    }}\n  }}\n}}\n"
        );
        let subscript_borrow = format!(
            "{leaf}final class Root {{\n  var mid = Mid()\n  var text = \"\"\n  func fill() {{ mutate(&mid.leaves[0].text) }}\n  func run() {{\n    while text.count < 10 {{\n      fill()\n    }}\n  }}\n}}\n"
        );
        let unwrap_borrow = format!(
            "{leaf}final class Root {{\n  var mid = Mid()\n  var text = \"\"\n  func fill() {{ mutate(&mid.optLeaf!.text) }}\n  func run() {{\n    while text.count < 10 {{\n      fill()\n    }}\n  }}\n}}\n"
        );
        for source in [direct_chain, helper_same_file, subscript_borrow, unwrap_borrow] {
            assert_eq!(count(&source), 0, "{source}");
        }

        let caller = "final class Buffer {\n  var text = \"\"\n  func run() {\n    while text.count < 10 {\n      fill()\n    }\n  }\n}\n";
        let other = "extension Buffer {\n  func fill() { mutate(&self.mid.leaf.text) }\n}\n";
        assert_eq!(crate::module::settled(StringCountInLoop, &[caller, other])[0].len(), 0);

        let local_unrelated = format!(
            "{leaf}func run(_ text: String, _ a: Mid) {{\n  var i = 0\n  while i < text.count {{\n    mutate(&a.leaf.text)\n    i += 1\n  }}\n}}\n"
        );
        assert_eq!(count(&local_unrelated), 1);
    }

    #[test]
    fn stringCountInLoop_WithManyFunctionsAndCalls_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("final class Worker {\n  var text = \"\"\n");
        for i in 0..300 {
            let _ = writeln!(source, "  func step{i}() {{ step{}() }}", i + 1);
        }
        source.push_str("  func step300() { print(1) }\n");
        for i in 0..200 {
            let _ = writeln!(
                source,
                "  func run{i}() {{\n    var i = 0\n    while i < text.count {{\n      step0()\n      i += 1\n    }}\n  }}"
            );
        }
        source.push_str("}\n");
        let started = std::time::Instant::now();
        assert_eq!(count(&source), 200);
        assert!(started.elapsed() < std::time::Duration::from_secs(3), "took {:?}", started.elapsed());
    }
}
