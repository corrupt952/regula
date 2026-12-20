use super::control_flow::{Diverging, statements};
use super::nodes::{bare, code_in, node_code, node_range, node_text};
use super::references::{Resolved, declared_elsewhere, declared_elsewhere_any, owner_path, resolve};
use super::safety::{catches_everything, inside_loop_in_same_scope};
use super::strings;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{DeclKind, NodeKind, SourceFile, TokenKind};

const FRONT_REMOVALS: &[&str] = &["removeFirst", "remove", "insert"];
const ARRAYS: &[&str] = &["Array", "ContiguousArray"];
const SMALL_COUNT_LIMIT: u64 = 8;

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
        scan_needs: crate::module::ScanNeeds::NOMINALS,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let mut diverging: Option<Diverging<'_>> = None;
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
            let (declared_at, nominal, lookup) = match resolve(file, receiver, ARRAYS) {
                Some(Resolved::Here(nominal, declared_at)) => (declared_at, Some(nominal), None),
                Some(Resolved::Elsewhere(declared_at, lookup)) => (declared_at, None, Some(lookup)),
                None => continue,
            };
            if !inside_loop_in_same_scope(file, call) || !loop_outlives(file, call, declared_at) {
                continue;
            }
            if bounded_window(file, call, receiver) || bounded_small_count(file, call, receiver) {
                continue;
            }
            let diverging = diverging.get_or_insert_with(|| Diverging::of(file));
            let exit = leaves_the_loop(file, diverging, call, receiver);
            if matches!(exit, Exit::Leaves) {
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
            match (nominal, lookup) {
                (Some(nominal), _) => reporter.unless(declared_elsewhere(nominal)),
                (None, Some(lookup)) => {
                    reporter.unless(lookup.unless_other_than(ARRAYS));
                    reporter.unless(declared_elsewhere_any(ARRAYS));
                }
                (None, None) => {}
            }
            if let Exit::Unless(query) = exit {
                reporter.unless(query);
            }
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
                "func f(_ queue: inout [Int]) {\n  while ready {\n    queue.removeFirst()\n    fatalError(\"drained\")\n  }\n}",
                "func f(_ rows: [[Int]]) {\n  for row in rows {\n    var copy = row\n    copy.removeFirst()\n    use(copy)\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  let drop = { queue.removeFirst() }\n  while ready {\n    register(drop)\n  }\n}",
                "func f(_ queue: inout [Int]) {\n  while ready {\n    queue.remove(at: 1)\n    queue.insert(0, at: 1)\n  }\n}",
                "func f(_ queue: inout [Int], _ index: Int) {\n  while ready {\n    queue.remove(at: index)\n  }\n}",
                "func f(_ queue: inout [Int]?) {\n  while ready {\n    queue?.removeFirst()\n  }\n}",
                "func f() {\n  let note = \"queue.removeFirst()\"\n  while ready {\n    use(note)\n  }\n}",
                "func smooth(_ samples: [Double]) -> [Double] {\n  var window: [Double] = []\n  var result: [Double] = []\n  for sample in samples {\n    window.append(sample)\n    if window.count > 5 {\n      window.removeFirst()\n    }\n    result.append(window.reduce(0, +) / Double(window.count))\n  }\n  return result\n}",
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
            labeled(*element).is_some_and(|(label, _)| label.is_empty() || label == "contentsOf")
                && labeled(*position).is_some_and(|(label, value)| label == "at" && zero(value))
        }
        _ => false,
    }
}

fn bounded_window(file: &SourceFile, call: usize, receiver: usize) -> bool {
    let syntax = &file.syntax;
    let name: Vec<&str> = node_code(file, receiver).iter().map(|&token| file.token_text(token)).collect();
    syntax.ancestors(call).any(|ancestor| {
        matches!(syntax.kind(ancestor), NodeKind::IfExpr | NodeKind::GuardStmt | NodeKind::WhileStmt)
            && keeps_within_a_limit(file, ancestor, &name)
            && syntax
                .ancestors(ancestor)
                .find(|&outer| {
                    matches!(
                        syntax.kind(outer),
                        NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ForStmt | NodeKind::ClosureExpr
                    )
                })
                .is_some_and(|outer| grows_by_a_bounded_step(file, node_range(file, outer), &name))
    })
}

fn grows_by_a_bounded_step(file: &SourceFile, (start, end): (usize, usize), name: &[&str]) -> bool {
    let texts: Vec<&str> = code_in(file, start, end).iter().map(|&token| file.token_text(token)).collect();
    let mut appends = false;
    for at in (0..texts.len()).filter(|&at| texts[at..].starts_with(name)) {
        match &texts[at + name.len()..] {
            [".", "append", "(", "contentsOf", ":", "[", rest @ ..] => {
                if !closes_a_literal_argument(rest) {
                    return false;
                }
                appends = true;
            }
            [".", "append", "(", "contentsOf", ..] | ["+=", ..] => return false,
            [".", "append", ..] => appends = true,
            _ => {}
        }
    }
    appends
}

fn closes_a_literal_argument(after_open: &[&str]) -> bool {
    let mut depth = 1usize;
    for (at, &text) in after_open.iter().enumerate() {
        match text {
            "[" => depth += 1,
            "]" => {
                depth -= 1;
                if depth == 0 {
                    return after_open.get(at + 1) == Some(&")");
                }
            }
            _ => {}
        }
    }
    false
}

fn keeps_within_a_limit(file: &SourceFile, statement: usize, name: &[&str]) -> bool {
    let syntax = &file.syntax;
    let (start, _) = node_range(file, statement);
    let Some(block) = syntax.children(statement).into_iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock)
    else {
        return false;
    };
    let guard = syntax.kind(statement) == NodeKind::GuardStmt;
    let condition = code_in(file, start, node_range(file, block).0);
    let texts: Vec<&str> = condition.iter().map(|&token| file.token_text(token)).collect();
    let (forward, reversed): (&[&str], &[&str]) =
        if guard { (&["<=", "<", "=="], &[">=", ">", "=="]) } else { (&[">", ">=", "=="], &["<", "<=", "=="]) };
    let wanted = name.len() + 2;
    (0..texts.len()).any(|at| {
        texts[at..].starts_with(name)
            && texts.get(at + name.len()) == Some(&".")
            && texts.get(at + name.len() + 1) == Some(&"count")
            && (texts.get(at + wanted).is_some_and(|operator| forward.contains(operator))
                && condition.get(at + wanted + 1).is_some_and(|&bound| fixed_limit(file, bound))
                || at >= 2
                    && texts.get(at - 1).is_some_and(|operator| reversed.contains(operator))
                    && fixed_limit(file, condition[at - 2]))
    })
}

fn bounded_small_count(file: &SourceFile, call: usize, receiver: usize) -> bool {
    let syntax = &file.syntax;
    let Some(nearest_loop) = syntax.ancestors(call).find(|&ancestor| {
        matches!(
            syntax.kind(ancestor),
            NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ForStmt | NodeKind::ClosureExpr
        )
    }) else {
        return false;
    };
    if syntax.kind(nearest_loop) != NodeKind::WhileStmt {
        return false;
    }
    let Some(block) = syntax.children(nearest_loop).into_iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock)
    else {
        return false;
    };
    let (start, _) = node_range(file, nearest_loop);
    let condition = code_in(file, start, node_range(file, block).0);
    let texts: Vec<&str> = condition.iter().map(|&token| file.token_text(token)).collect();
    if texts.iter().any(|&t| matches!(t, "||" | "!" | "?")) {
        return false;
    }
    let raw_name: Vec<&str> = node_code(file, receiver).iter().map(|&token| file.token_text(token)).collect();
    let bare_name = match raw_name.as_slice() {
        ["self", ".", rest @ ..] if !rest.is_empty() => rest,
        all => all,
    };
    let wanted = bare_name.len() + 2;
    (0..texts.len()).any(|at| {
        if !texts[at..].starts_with(bare_name) {
            return false;
        }
        let boundary_ok = match at {
            0 => true,
            1 => texts[0] != ".",
            _ => texts[at - 1] != "." || texts[at - 2] == "self",
        };
        if !boundary_ok {
            return false;
        }
        let cmp_start = if at >= 2 && texts[at - 1] == "." && texts[at - 2] == "self" {
            if at >= 3 && texts[at - 3] == "." {
                return false;
            }
            at - 2
        } else {
            at
        };
        texts.get(at + bare_name.len()) == Some(&".")
            && texts.get(at + bare_name.len() + 1) == Some(&"count")
            && (texts.get(at + wanted).is_some_and(|&op| matches!(op, "<" | "<="))
                && condition.get(at + wanted + 1).is_some_and(|&bound| small_integer_literal(file, bound))
                || cmp_start >= 2
                    && texts.get(cmp_start - 1).is_some_and(|&op| matches!(op, ">" | ">="))
                    && small_integer_literal(file, condition[cmp_start - 2]))
    })
}

fn small_integer_literal(file: &SourceFile, token: usize) -> bool {
    if file.tokens[token].kind != TokenKind::Number {
        return false;
    }
    let raw = file.token_text(token);
    let value = if raw.as_bytes().contains(&b'_') {
        let cleaned: String = raw.chars().filter(|&ch| ch != '_').collect();
        cleaned.parse::<u64>()
    } else {
        raw.parse::<u64>()
    };
    value.is_ok_and(|value| value <= SMALL_COUNT_LIMIT)
}

fn fixed_limit(file: &SourceFile, bound: usize) -> bool {
    if file.tokens[bound].kind == TokenKind::Number {
        return true;
    }
    let word = file.token_text(bound);
    let at = file.tokens[bound].start();
    let bindings = file.bindings();
    bindings.parameter_of(word, at).is_some()
        || bindings.declared_by(word, at).is_some_and(|declared| file.decls[declared].kind == DeclKind::Let)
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

fn exits_the_loop(file: &SourceFile, exit: usize) -> bool {
    let syntax = &file.syntax;
    let kind = syntax.kind(exit);
    let target =
        (kind == NodeKind::BreakStmt).then(|| file.code_of(exit).get(1).map(|&token| file.code_text(token))).flatten();
    let mut below = exit;
    for ancestor in syntax.ancestors(exit) {
        if kind == NodeKind::ThrowStmt
            && syntax.kind(ancestor) == NodeKind::DoStmt
            && syntax.kind(below) == NodeKind::CodeBlock
            && catches_everything(file, ancestor)
        {
            return false;
        }
        if let Some(target) = target
            && syntax.kind(ancestor) == NodeKind::LabeledStmt
            && label_name(file, ancestor) == Some(target)
        {
            return syntax.children(ancestor).first().is_some_and(|inner| {
                matches!(syntax.kind(inner), NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ForStmt)
            });
        }
        below = ancestor;
        match syntax.kind(ancestor) {
            NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ForStmt => return true,
            NodeKind::SwitchExpr if kind == NodeKind::BreakStmt && target.is_none() => return false,
            NodeKind::ClosureExpr => return kind == NodeKind::ThrowStmt,
            _ => {}
        }
    }
    kind == NodeKind::ThrowStmt
}

fn label_name(file: &SourceFile, labeled: usize) -> Option<&str> {
    let (start, end) = node_range(file, labeled);
    let tokens = code_in(file, start, end);
    let [label, colon, ..] = tokens[..] else { return None };
    (file.token_text(colon) == ":").then(|| file.token_text(label))
}

enum Exit {
    Leaves,
    Stays,
    Unless(Query),
}

fn leaves_the_loop(file: &SourceFile, diverging: &Diverging, call: usize, receiver: usize) -> Exit {
    let syntax = &file.syntax;
    let mut statement = call;
    while let Some(parent) = syntax.parent(statement) {
        if matches!(syntax.kind(parent), NodeKind::ReturnStmt | NodeKind::ThrowStmt) {
            return if exits_the_loop(file, parent) { Exit::Leaves } else { Exit::Stays };
        }
        if matches!(syntax.kind(parent), NodeKind::CodeBlock | NodeKind::SwitchCase | NodeKind::ClosureExpr) {
            let siblings = statements(file, parent);
            let Some(at) = siblings.iter().position(|&sibling| sibling == statement) else {
                return Exit::Stays;
            };
            let in_do = in_catching_do_within_loop(file, parent);
            let receiver_tokens: Vec<&str> = node_code(file, receiver).iter().map(|&t| file.token_text(t)).collect();
            let mut unless: Option<Query> = None;
            for &next in &siblings[at + 1..] {
                match after(file, diverging, next) {
                    Exit::Leaves => return Exit::Leaves,
                    Exit::Unless(query) => {
                        unless = Some(match unless {
                            Some(existing) => Query::Either(Box::new(existing), Box::new(query)),
                            None => query,
                        });
                    }
                    Exit::Stays => {}
                }
                if blocks_unconditional_exit(file, next, &receiver_tokens, in_do) {
                    break;
                }
            }
            return unless.map_or(Exit::Stays, Exit::Unless);
        }
        statement = parent;
    }
    Exit::Stays
}

fn in_catching_do_within_loop(file: &SourceFile, block: usize) -> bool {
    let syntax = &file.syntax;
    let mut below = block;
    for ancestor in syntax.ancestors(block) {
        match syntax.kind(ancestor) {
            NodeKind::DoStmt if syntax.kind(below) == NodeKind::CodeBlock => {
                if syntax.children(ancestor).into_iter().any(|c| syntax.kind(c) == NodeKind::CatchClause) {
                    return true;
                }
            }
            NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ForStmt | NodeKind::ClosureExpr => return false,
            _ => {}
        }
        below = ancestor;
    }
    false
}

#[expect(
    clippy::disallowed_methods,
    reason = "a token ending in `=` is Swift's assignment operator, which the comparison operators are excluded from by name"
)]
fn blocks_unconditional_exit(file: &SourceFile, next: usize, receiver_tokens: &[&str], in_do: bool) -> bool {
    let syntax = &file.syntax;
    if matches!(
        syntax.kind(next),
        NodeKind::ContinueStmt
            | NodeKind::BreakStmt
            | NodeKind::WhileStmt
            | NodeKind::RepeatStmt
            | NodeKind::ForStmt
            | NodeKind::LabeledStmt
    ) {
        return true;
    }
    if syntax.descendants(next).chain([next]).any(|node| {
        matches!(
            syntax.kind(node),
            NodeKind::ContinueStmt | NodeKind::WhileStmt | NodeKind::RepeatStmt | NodeKind::ForStmt
        ) || (in_do && matches!(syntax.kind(node), NodeKind::TryExpr | NodeKind::ThrowStmt))
    }) {
        return true;
    }
    if receiver_tokens.is_empty() {
        return false;
    }
    let texts: Vec<&str> = node_code(file, next).iter().map(|&token| file.token_text(token)).collect();
    (0..texts.len()).any(|at| {
        if !texts[at..].starts_with(receiver_tokens) || (at > 0 && texts[at - 1] == ".") {
            return false;
        }
        let borrowed = at > 0 && texts[at - 1] == "&";
        let after = at + receiver_tokens.len();
        let operator = texts.get(after).copied().unwrap_or_default();
        let assigned = operator.ends_with('=') && !matches!(operator, "==" | "!=" | "<=" | ">=" | "===" | "!==");
        let method_call = operator == "." && matches!(texts.get(after + 2), Some(&("(" | "{")));
        borrowed || assigned || method_call
    })
}

fn after(file: &SourceFile, diverging: &Diverging, next: usize) -> Exit {
    let syntax = &file.syntax;
    if matches!(syntax.kind(next), NodeKind::BreakStmt | NodeKind::ReturnStmt | NodeKind::ThrowStmt) {
        return if exits_the_loop(file, next) { Exit::Leaves } else { Exit::Stays };
    }
    if diverging.ends(next) {
        return Exit::Leaves;
    }
    let Some((name, own)) = own_callee(file, next) else { return Exit::Stays };
    if diverging.never_returns(name) {
        return Exit::Leaves;
    }
    if !diverging.unknown_here(name) {
        return Exit::Stays;
    }
    let never = vec!["Never".to_string()];
    let method = owner_path(file, node_range(file, next).0).map(|owner| Query::StoredOfType {
        owner,
        member: name.to_string(),
        written: never.clone(),
        if_unknown: None,
    });
    let function = (!own).then(|| Query::ReturnsType(name.to_string(), never));
    match (function, method) {
        (Some(function), Some(method)) => Exit::Unless(Query::Either(Box::new(function), Box::new(method))),
        (Some(query), None) | (None, Some(query)) => Exit::Unless(query),
        (None, None) => Exit::Stays,
    }
}

fn own_callee(file: &SourceFile, call: usize) -> Option<(&str, bool)> {
    let syntax = &file.syntax;
    (syntax.kind(call) == NodeKind::FunctionCallExpr).then_some(())?;
    let callee = syntax.children(call).first()?;
    match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => Some((bare(node_text(file, callee).trim()), false)),
        NodeKind::MemberAccessExpr => {
            let base = syntax.children(callee).first()?;
            (syntax.kind(base) == NodeKind::DeclReferenceExpr && node_text(file, base).trim() == "self")
                .then(|| node_text(file, callee).rsplit('.').next().map(str::trim))
                .flatten()
                .map(|name| (bare(name), true))
        }
        _ => None,
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests derive the expected count from the text of the source they feed")]
mod tests {
    use super::*;

    fn count(source: &str) -> usize {
        crate::module::settled(ArrayRemoveFirstInLoop, &[source]).remove(0).len()
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAPropertyDeclaredInAnotherFile_Reports() {
        let declaration = "final class Worker {\n  var queue: [Int] = []\n  var name: String = \"\"\n}\n";
        let extension = "extension Worker {\n  func run() {\n    while ready {\n      queue.removeFirst()\n      name.removeFirst()\n    }\n  }\n}\n";

        let found = crate::module::settled(ArrayRemoveFirstInLoop, &[declaration, extension]);

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithACallResultDeclaredInAnotherFile_Reports() {
        let declaration = "func makeQueue() -> [Int] { [] }\nfunc makeName() -> String { \"\" }\n";
        let caller = "func f() {\n  var queue = makeQueue()\n  var name = makeName()\n  while ready {\n    queue.removeFirst()\n    name.removeFirst()\n  }\n}\n";

        let found = crate::module::settled(ArrayRemoveFirstInLoop, &[declaration, caller]);

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAChainOfPropertiesAcrossFiles_Reports() {
        let inner = "final class Inbox {\n  var queue: [Int] = []\n  var tag: String = \"\"\n}\n";
        let outer = "final class Worker {\n  var inbox: Inbox = Inbox()\n  func run(_ other: Worker) {\n    while ready {\n      self.inbox.queue.removeFirst()\n      other.inbox.queue.removeFirst()\n      self.inbox.tag.removeFirst()\n    }\n  }\n}\n";

        let found = crate::module::settled(ArrayRemoveFirstInLoop, &[inner, outer]);

        assert_eq!(found[1].len(), 2);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAnInheritedMemberDeclaredInAnotherFile_Reports() {
        let base = "class Base {\n  var queue: [Int] = []\n}\nprotocol Queued {}\nextension Queued {\n  var backlog: [Int] { get { [] } set {} }\n}\nfinal class Other {}\n";
        let users = "final class Child: Base {\n  func run() {\n    while ready { queue.removeFirst() }\n    while ready { self.queue.removeFirst() }\n  }\n}\nstruct Item: Queued {\n  mutating func run() {\n    while ready { backlog.removeFirst() }\n  }\n}\nextension Other {\n  func run() {\n    while ready { queue.removeFirst() }\n  }\n}\n";

        let found = crate::module::settled(ArrayRemoveFirstInLoop, &[base, users]);

        assert_eq!(found[1].len(), 3);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithTheReduceAccumulator_FollowsTheSeedType() {
        let source = "import DequeModule\n\nfunc f(_ names: [String]) {\n  _ = names.reduce(into: [Int]()) {\n    _ = $1\n    while ready { $0.removeFirst() }\n  }\n  _ = names.reduce(into: Set<Int>()) {\n    _ = $1\n    while ready { $0.removeFirst() }\n  }\n  _ = names.reduce(into: Deque<Int>()) {\n    _ = $1\n    while ready { $0.removeFirst() }\n  }\n}\n";

        let found = crate::module::settled(ArrayRemoveFirstInLoop, &[source]);

        assert_eq!(found[0].len(), 1);
        assert_eq!(Some(found[0][0].start), source.find("$0.removeFirst()"));
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAGenericParameterNamedLikeTheType_ReportsNothing() {
        for source in [
            "protocol Queue { mutating func removeFirst() }\nfunc f<Array: Queue>(_ q: inout Array) {\n  while ready { q.removeFirst() }\n}",
            "protocol Queue { mutating func removeFirst() }\nfinal class Box<ContiguousArray: Queue> {\n  func f(_ q: inout ContiguousArray) {\n    while ready { q.removeFirst() }\n  }\n}",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
        let other = "protocol Queue { mutating func removeFirst() }\nfunc g<Array: Queue>(_ q: inout Array) {}\nfunc f(_ q: inout [Int]) {\n  while ready { q.removeFirst() }\n}";
        assert_eq!(count(other), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAMemberOfAValueDeclaredInsideTheLoop_ReportsOnlyTheOutsideOnes() {
        let declaration = "final class Inbox {\n  var queue: [Int] = []\n}\n";
        let inside =
            "func run() {\n  while ready {\n    let box: Inbox = next()\n    box.queue.removeFirst()\n  }\n}\n";
        let outside = "func run() {\n  let box: Inbox = next()\n  while ready {\n    box.queue.removeFirst()\n  }\n}\n";
        let parameter = "func run(_ box: Inbox) {\n  while ready {\n    box.queue.removeFirst()\n  }\n}\n";

        assert_eq!(crate::module::settled(ArrayRemoveFirstInLoop, &[declaration, inside])[1].len(), 0);
        assert_eq!(crate::module::settled(ArrayRemoveFirstInLoop, &[declaration, outside])[1].len(), 1);
        assert_eq!(crate::module::settled(ArrayRemoveFirstInLoop, &[declaration, parameter])[1].len(), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAClosureParameter_ReportsTheArray() {
        let caller = "func f(_ items: [Int]) {\n  _ = items.reduce(into: [Int]()) { queue, item in\n    while ready { queue.removeFirst() }\n  }\n  _ = items.reduce(into: \"\") { text, item in\n    while ready { text.removeFirst() }\n  }\n  let drain = { (queue: inout [Int]) in\n    while ready { queue.removeFirst() }\n  }\n}\n";

        let found = crate::module::settled(ArrayRemoveFirstInLoop, &[caller]);

        assert_eq!(found[0].len(), 2);
    }

    fn in_loop(body: &str) -> String {
        format!("func f(_ q: inout [Int], _ other: [Int]) {{\n  while ready {{\n    {body}\n  }}\n}}\n")
    }

    fn reported(source: &str) -> Vec<(String, String)> {
        crate::module::settled(ArrayRemoveFirstInLoop, &[source])
            .remove(0)
            .iter()
            .map(|finding| (source[finding.start..finding.end].to_string(), finding.message.clone()))
            .collect()
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithEachFrontOperation_ReportsTheCallWithExactMessage() {
        for (body, method) in [
            ("q.removeFirst()", "removeFirst"),
            ("_ = q.removeFirst(3)", "removeFirst"),
            ("q.remove(at: 0)", "remove"),
            ("q.insert(9, at: 0)", "insert"),
        ] {
            let found = reported(&in_loop(body));
            assert_eq!(found.len(), 1, "{body}");
            assert_eq!(
                found[0].1,
                format!(
                    "`{method}` at the front of an `Array` moves every element; inside a loop it makes the loop O(n^2). Walk an index, reverse the array once and take from the end, or use a `Deque`."
                ),
                "{body}"
            );
            assert!(body.ends_with(&found[0].0), "{body}: {}", found[0].0);
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithEachLoopKind_Reports() {
        for source in [
            "func f(_ q: inout [Int]) {\n  while ready { q.removeFirst() }\n}",
            "func f(_ q: inout [Int]) {\n  repeat { q.removeFirst() } while ready\n}",
            "func f(_ q: inout [Int]) {\n  for _ in 0..<3 { q.removeFirst() }\n}",
            "func f(_ q: inout [Int]) {\n  for _ in 0..<3 where ready { q.removeFirst() }\n}",
            "func f(_ q: inout [Int]) {\n  outer: while ready {\n    while more { q.removeFirst() }\n  }\n}",
            "func f(_ q: inout [Int], _ xs: [Int]) {\n  xs.forEach { _ in q.removeFirst() }\n}",
            "func f(_ q: inout [Int], _ xs: [Int]) {\n  _ = xs.map { _ in q.removeFirst() }\n}",
            "func f(_ q: inout [Int], _ xs: [Int]) {\n  _ = xs.compactMap { _ in q.removeFirst() }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    if cond { q.removeFirst() } else { q.insert(1, at: 0) }\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    switch n {\n    case 1: q.removeFirst()\n    default: break\n    }\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    do { try work(q.removeFirst()) } catch { }\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    guard cond else { continue }\n    q.removeFirst()\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while let n = next(), n > q.removeFirst() { }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    _ = q.removeFirst()\n    use(q)\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    let n = q.removeFirst() + q.removeFirst()\n  }\n}",
        ] {
            let expected = if source.contains("removeFirst() +") || source.contains("} else {") { 2 } else { 1 };
            assert_eq!(count(source), expected, "{source}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithTheArrayDeclaredElsewhere_FollowsItsType() {
        for (source, expected) in [
            ("func f() {\n  var q: [Int] = []\n  while ready { q.removeFirst() }\n}", 1),
            ("func f() {\n  var q = Array<Int>()\n  while ready { q.removeFirst() }\n}", 1),
            ("func f() {\n  var q = [Int](repeating: 0, count: 3)\n  while ready { q.removeFirst() }\n}", 1),
            ("func f() {\n  var q: ArraySlice<Int> = []\n  while ready { q.removeFirst() }\n}", 0),
            ("func f() {\n  var q = Deque<Int>()\n  while ready { q.removeFirst() }\n}", 0),
            ("func f() {\n  var q = make()\n  while ready { q.removeFirst() }\n}", 0),
            ("func f() {\n  var q = other.queue\n  while ready { q.removeFirst() }\n}", 0),
            ("func f() {\n  var q: [Int]? = []\n  while ready { q?.removeFirst() }\n}", 0),
            ("func f() {\n  var q: [Int]? = []\n  while ready { q!.removeFirst() }\n}", 0),
            ("func f() {\n  var q: [[Int]] = [[1]]\n  while ready { q[0].removeFirst() }\n}", 0),
            ("func f() {\n  var q: [Int] = []\n  while ready { q.reversed().removeFirst() }\n}", 0),
            ("func f() {\n  var s = \"abc\"\n  while ready { s.removeFirst() }\n}", 0),
            ("func f() {\n  var s: Set<Int> = []\n  while ready { s.insert(1, at: 0) }\n}", 0),
            ("func f() {\n  var d: [Int: Int] = [:]\n  while ready { d.removeFirst() }\n}", 0),
            ("func f() {\n  var q: [Int] = []\n  func each() {\n    while ready { q.removeFirst() }\n  }\n}", 1),
            (
                "func f() {\n  let q: [Int] = []\n  func drain() {\n    q.removeFirst()\n  }\n  while ready { drain() }\n}",
                0,
            ),
            ("func f() {\n  var q: [Int] = []\n  Task { q.removeFirst() }\n}", 0),
            ("func f() {\n  var q: [Int] = []\n  DispatchQueue.main.async { q.removeFirst() }\n}", 0),
            ("func f() {\n  var q: [Int] = []\n  let work = { q.removeFirst() }\n  while ready { work() }\n}", 0),
            ("func f(_ q: inout [Int]) {\n  defer { q.removeFirst() }\n  while ready { }\n}", 0),
            ("func f(_ q: inout [Int]) {\n  q.removeFirst()\n  q.insert(1, at: 0)\n}", 0),
            ("func f(_ q: inout [Int]) {\n  if ready { q.removeFirst() }\n}", 0),
            ("func f(_ q: inout [Int]) {\n  for x in [q.removeFirst()] { use(x) }\n}", 0),
            ("func f(_ q: inout [Int]) {\n  for _ in q { q.removeFirst() }\n}", 1),
            ("func f(_ q: inout [Int], _ xs: [Int]) {\n  _ = xs.sorted { _, _ in q.removeFirst() > 0 }\n}", 0),
            ("func f(_ q: inout [Int], _ xs: [Int]) {\n  _ = xs.first { _ in q.removeFirst() > 0 }\n}", 0),
            ("func f(_ q: inout [Int], _ xs: [Int]) {\n  _ = xs.lazy.map { _ in q.removeFirst() }\n}", 0),
            (
                "func f(_ xs: [Int], _ q: inout [Int]) {\n  xs.forEach { x in\n    while ready { q.insert(x, at: 0) }\n  }\n}",
                1,
            ),
        ] {
            assert_eq!(count(source), expected, "{source}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAGenericInitializer_ReportsOnlyTheArrays() {
        for (declaration, expected) in [
            ("var q = Array<Int>()", 1),
            ("var q = Array<String>(repeating: \"\", count: 3)", 1),
            ("var q = ContiguousArray<Int>()", 1),
            ("var q = Array<[Int]>()", 1),
            ("var q = Set<Int>()", 0),
            ("var q = Deque<Int>()", 0),
            ("var q = ArraySlice<Int>()", 0),
            ("var q = Dictionary<Int, Int>()", 0),
        ] {
            let source = format!("func f() {{\n  {declaration}\n  while ready {{\n    q.removeFirst()\n  }}\n}}\n");

            assert_eq!(count(&source), expected, "{declaration}");
        }
        let property = "final class A {\n  var queue = Array<Int>()\n  func run() {\n    while ready { queue.removeFirst() }\n  }\n}\n";
        assert_eq!(count(property), 1);
        let shadowed = "struct Array<T> {}\nfunc f() {\n  var q = Array<Int>()\n  while ready { q.removeFirst() }\n}\n";
        assert_eq!(count(shadowed), 0);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithMembersOfDeclaredTypes_FollowsTheOwner() {
        let shadowed = "final class A {\n  var queue: [Int] = []\n  func run() {\n    var queue = Deque<Int>()\n    while ready { queue.removeFirst() }\n  }\n}\n";
        assert_eq!(count(shadowed), 0);
        let other_type = "struct A { var queue: [Int] = [] }\nstruct B {\n  var queue = Deque<Int>()\n  mutating func run() { while ready { queue.removeFirst() } }\n}\n";
        assert_eq!(count(other_type), 0);
        let actor = "actor A {\n  var queue: [Int] = []\n  func run() { while ready { queue.removeFirst() } }\n}\n";
        assert_eq!(count(actor), 1);
        let ext = "struct A { var queue: [Int] = [] }\nextension A {\n  mutating func run() { while ready { queue.removeFirst() } }\n}\n";
        assert_eq!(count(ext), 1);
        let local_type = "final class A {\n  struct Array {}\n  var queue: Array = Array()\n  func run() { while ready { queue.removeFirst() } }\n}\n";
        assert_eq!(count(local_type), 0);
        let alias = "typealias Array = Deque<Int>\nfunc f(_ q: inout Array) {\n  while ready { q.removeFirst() }\n}\n";
        assert_eq!(count(alias), 0);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAnOptionalInoutParameter_ReportsNothing() {
        for annotation in ["Array<Int>?", "Array<Int>!", "ContiguousArray<Int>?", "[Int]?"] {
            let source =
                format!("func f(_ q: inout {annotation}) {{\n  while ready {{\n    q.removeFirst()\n  }}\n}}\n");

            assert_eq!(count(&source), 0, "{annotation}");
        }
        let plain = "func f(_ q: inout Array<Int>) {\n  while ready {\n    q.removeFirst()\n  }\n}\n";
        assert_eq!(count(plain), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAnExitDirectlyAfter_ReportsNothing() {
        for exit in ["break", "return", "return nil", "throw Failure()", "break outer"] {
            let source = format!(
                "func f(_ q: inout [Int]) throws {{\n  outer: while ready {{\n    q.removeFirst()\n    {exit}\n  }}\n}}\n"
            );
            assert_eq!(count(&source), 0, "{exit}");
        }
        let guarded = "func f(_ q: inout [Int]) {\n  while ready {\n    if done {\n      q.removeFirst()\n      return\n    }\n  }\n}\n";
        assert_eq!(count(guarded), 0);
        let switched = "func f(_ q: inout [Int]) {\n  while ready {\n    switch n {\n    case 1:\n      q.removeFirst()\n      break\n    default: break\n    }\n  }\n}\n";
        assert_eq!(count(switched), 1);
        let labeled_switch = "func f(_ q: inout [Int]) {\n  outer: while ready {\n    switch n {\n    case 1:\n      q.removeFirst()\n      break outer\n    default: break\n    }\n  }\n}\n";
        assert_eq!(count(labeled_switch), 0);
        let returned_from_switch = "func f(_ q: inout [Int]) {\n  while ready {\n    switch n {\n    case 1:\n      q.removeFirst()\n      return\n    default: break\n    }\n  }\n}\n";
        assert_eq!(count(returned_from_switch), 0);
        let in_closure_loop =
            "func f(_ q: inout [Int], _ xs: [Int]) {\n  xs.forEach { _ in\n    q.removeFirst()\n    return\n  }\n}\n";
        assert_eq!(count(in_closure_loop), 1);
        let closure_in_loop_with_throw = "func f(_ q: inout [Int], _ xs: [Int]) throws {\n  xs.forEach { _ in\n    q.removeFirst()\n    throw Failure()\n  }\n}\n";
        assert_eq!(count(closure_in_loop_with_throw), 0);
        let loop_inside_closure = "func f(_ q: inout [Int]) {\n  run {\n    while ready {\n      q.removeFirst()\n      return\n    }\n  }\n}\n";
        assert_eq!(count(loop_inside_closure), 0);
        let in_return_value = "func f(_ queue: inout [Int]) -> Int? {\n  while !queue.isEmpty {\n    return queue.removeFirst()\n  }\n  return nil\n}\n";
        assert_eq!(count(in_return_value), 0);
        let in_throw_value =
            "func f(_ q: inout [Int]) throws {\n  while ready {\n    throw Failure(q.removeFirst())\n  }\n}\n";
        assert_eq!(count(in_throw_value), 0);
        let in_closure_return_value =
            "func f(_ q: inout [Int], _ xs: [Int]) {\n  xs.forEach { _ in\n    return q.removeFirst()\n  }\n}\n";
        assert_eq!(count(in_closure_return_value), 1);
        let after_other =
            "func f(_ q: inout [Int]) {\n  while ready {\n    q.removeFirst()\n    use(q)\n    return\n  }\n}\n";
        assert_eq!(count(after_other), 0);
        let continued = "func f(_ q: inout [Int]) {\n  while ready {\n    q.removeFirst()\n    continue\n  }\n}\n";
        assert_eq!(count(continued), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithABoundedWindow_ReportsOnlyTheUnbounded() {
        let window = |declaration: &str, guard: &str, append: &str| {
            format!(
                "func smooth(_ samples: [Double], _ limit: Int) -> [Double] {{\n  {declaration}\n  var window: [Double] = []\n  var other: [Double] = []\n  for sample in samples {{\n    {append}\n    if {guard} {{\n      window.removeFirst()\n    }}\n  }}\n  return window\n}}\n"
            )
        };
        for (declaration, guard, append) in [
            ("let a = 1", "window.count > 5", "window.append(sample)"),
            ("let a = 1", "window.count >= 5", "window.append(sample)"),
            ("let a = 1", "window.count > limit", "window.append(sample)"),
            ("let size = 5", "window.count > size", "window.append(sample)"),
            ("let a = 1", "window.count > 5", "window.append(contentsOf: [sample])"),
        ] {
            assert_eq!(count(&window(declaration, guard, append)), 0, "{guard} {append}");
        }
        for (declaration, guard, append) in [
            ("var size = 5", "window.count > size", "window.append(sample)"),
            ("let a = 1", "other.count > 5", "window.append(sample)"),
            ("let a = 1", "window.count > 5", "other.append(sample)"),
            ("let a = 1", "window.count < 5", "window.append(sample)"),
            ("let a = 1", "ready", "window.append(sample)"),
        ] {
            assert_eq!(count(&window(declaration, guard, append)), 1, "{declaration} {guard} {append}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithABoundAndAnAppendOfAWholeSequence_ReportsTheRemoval() {
        let wrap = |append: &str, bound: &str| {
            format!(
                "func drain(_ batches: [[Int]], _ limit: Int) {{\n  var queue: [Int] = []\n  for batch in batches {{\n    {append}\n    {bound}\n  }}\n}}\n"
            )
        };
        let bounds = [
            "while queue.count > 0 {\n      queue.removeFirst()\n    }",
            "if queue.count > limit {\n      queue.removeFirst()\n    }",
        ];
        for append in [
            "queue.append(contentsOf: batch)",
            "queue.append(contentsOf: [batch[0]] + batch)",
            "queue.append(batch[0])\n    queue += batch",
        ] {
            for bound in bounds {
                assert_eq!(count(&wrap(append, bound)), 1, "{append} {bound}");
            }
        }
        for append in ["queue.append(batch[0])", "queue.append(contentsOf: [batch[0], batch[1]])"] {
            for bound in bounds {
                assert_eq!(count(&wrap(append, bound)), 0, "{append} {bound}");
            }
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithOtherBoundForms_ReportsOnlyTheUnbounded() {
        let wrap = |body: &str| {
            format!(
                "func smooth(_ samples: [Double], _ limit: Int) {{\n  var window: [Double] = []\n  for sample in samples {{\n    window.append(sample)\n    {body}\n  }}\n}}\n"
            )
        };
        for body in [
            "if limit < window.count { window.removeFirst() }",
            "if limit <= window.count { window.removeFirst() }",
            "if 5 < window.count { window.removeFirst() }",
            "if window.count == limit { window.removeFirst() }",
            "if limit == window.count { window.removeFirst() }",
            "guard window.count <= limit else {\n      window.removeFirst()\n      continue\n    }",
            "guard window.count < limit else {\n      window.removeFirst()\n      continue\n    }",
            "guard limit >= window.count else {\n      window.removeFirst()\n      continue\n    }",
            "while window.count > limit { window.removeFirst() }",
            "while limit < window.count { window.removeFirst() }",
        ] {
            assert_eq!(count(&wrap(body)), 0, "{body}");
        }
        for body in [
            "if limit > window.count { window.removeFirst() }",
            "if window.count < limit { window.removeFirst() }",
            "guard window.count >= limit else {\n      window.removeFirst()\n      continue\n    }",
            "while window.count < limit { window.removeFirst() }",
            "while ready { window.removeFirst() }",
        ] {
            assert_eq!(count(&wrap(body)), 1, "{body}");
        }
        let without_append = "func f(_ window: inout [Int], _ limit: Int) {\n  while window.count > limit {\n    window.removeFirst()\n  }\n}\n";
        assert_eq!(count(without_append), 1);
        let outer_without_append = "func f(_ window: inout [Int], _ limit: Int, _ xs: [Int]) {\n  for _ in xs {\n    while window.count > limit {\n      window.removeFirst()\n    }\n  }\n}\n";
        assert_eq!(count(outer_without_append), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithAThrowOrBreakThatStaysInsideTheLoop_FollowsWhereItLeads() {
        for source in [
            "func f(_ q: inout [Int]) {\n  while !q.isEmpty {\n    do {\n      _ = q.removeFirst()\n      throw Failure()\n    } catch {}\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    do {\n      q.removeFirst()\n      throw Failure()\n    } catch let error {\n      log(error)\n    }\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    inner: switch n {\n    case 1:\n      q.removeFirst()\n      break inner\n    default: break\n    }\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    block: do {\n      q.removeFirst()\n      break block\n    }\n  }\n}",
        ] {
            assert_eq!(count(source), 1, "{source}");
        }
        for source in [
            "func f(_ q: inout [Int]) throws {\n  while ready {\n    do {\n      q.removeFirst()\n      throw Failure()\n    } catch is Other {\n    }\n  }\n}",
            "func f(_ q: inout [Int]) {\n  outer: while ready {\n    inner: while more {\n      q.removeFirst()\n      break outer\n    }\n  }\n}",
            "func f(_ q: inout [Int]) throws {\n  while ready {\n    q.removeFirst()\n    throw Failure()\n  }\n}",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithACallThatNeverReturnsDirectlyAfter_ReportsNothing() {
        for exit in [
            "fatalError(\"drained\")",
            "fatalError()",
            "preconditionFailure(\"drained\")",
            "exit(1)",
            "abort()",
            "Swift.fatalError(\"drained\")",
        ] {
            assert_eq!(count(&in_loop(&format!("q.removeFirst()\n    {exit}"))), 0, "{exit}");
        }
        let declared = "func fail() -> Never { fatalError() }\nfunc f(_ q: inout [Int]) {\n  while ready {\n    q.removeFirst()\n    fail()\n  }\n}\n";
        assert_eq!(count(declared), 0);
        let method = "final class W {\n  var q: [Int] = []\n  func stop() -> Never { fatalError() }\n  func run() {\n    while ready {\n      q.removeFirst()\n      self.stop()\n    }\n  }\n}\n";
        assert_eq!(count(method), 0);
        let in_closure = "func f(_ q: inout [Int], _ xs: [Int]) {\n  xs.forEach { _ in\n    q.removeFirst()\n    fatalError()\n  }\n}\n";
        assert_eq!(count(in_closure), 0);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithACallThatReturnsDirectlyAfter_Reports() {
        for next in ["assertionFailure(\"drained\")", "use(q)", "print(\"x\")", "precondition(q.isEmpty)"] {
            assert_eq!(count(&in_loop(&format!("q.removeFirst()\n    {next}"))), 1, "{next}");
        }
        let shadowed = "func fatalError(_ s: String) {}\nfunc f(_ q: inout [Int]) {\n  while ready {\n    q.removeFirst()\n    fatalError(\"x\")\n  }\n}\n";
        assert_eq!(count(shadowed), 1);
        let returning = "func fail() -> Int { 0 }\nfunc f(_ q: inout [Int]) {\n  while ready {\n    q.removeFirst()\n    fail()\n  }\n}\n";
        assert_eq!(count(returning), 1);
        let earlier = "func f(_ q: inout [Int]) {\n  while ready {\n    fatalError()\n    q.removeFirst()\n  }\n}\n";
        assert_eq!(count(earlier), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithANeverFunctionInAnotherFile_FollowsItsReturnType() {
        let caller = "func f(_ q: inout [Int]) {\n  while ready {\n    q.removeFirst()\n    fail()\n  }\n}\n";
        for (other, expected) in [
            ("func fail() -> Never { fatalError() }\n", 0),
            ("func fail() -> Swift.Never { fatalError() }\n", 0),
            ("func fail() {}\n", 1),
            ("func other() -> Never { fatalError() }\n", 1),
        ] {
            let found = crate::module::settled(ArrayRemoveFirstInLoop, &[caller, other]);

            assert_eq!(found[0].len(), expected, "{other}");
        }
        let method_caller = "final class Worker {\n  var queue: [Int] = []\n  func run() {\n    while ready {\n      queue.removeFirst()\n      stop()\n    }\n  }\n}\n";
        for (other, expected) in [
            ("extension Worker {\n  func stop() -> Never { fatalError() }\n}\n", 0),
            ("extension Worker {\n  func stop() {}\n}\n", 1),
            ("extension Other {\n  func stop() -> Never { fatalError() }\n}\n", 1),
        ] {
            let found = crate::module::settled(ArrayRemoveFirstInLoop, &[method_caller, other]);

            assert_eq!(found[0].len(), expected, "{other}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithTextOrCommentsOrMacros_ReportsNothing() {
        for source in [
            "func f(_ q: inout [Int]) {\n  while ready {\n    use(\"q.removeFirst()\")\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    use(\"\\(q.count) q.removeFirst()\")\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    // q.removeFirst()\n    /* q.insert(1, at: 0) */\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    let s = \"\"\"\n    q.removeFirst()\n    \"\"\"\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    #expect(q.first == 1)\n  }\n}",
            "func f(_ q: inout [Int]) {\n  while ready {\n    q.removeFirst\n  }\n}",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
        let in_interpolation = "func f(_ q: inout [Int]) {\n  while ready {\n    use(\"\\(q.removeFirst())\")\n  }\n}";
        assert_eq!(count(in_interpolation), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithSwiftTestingAndXCTest_StillReportsTheLoop() {
        let source = "import XCTest\nfinal class T: XCTestCase {\n  func testQueue() {\n    var q = [1, 2, 3]\n    while !q.isEmpty {\n      XCTAssertEqual(q.removeFirst(), 1)\n    }\n  }\n}\n";
        assert_eq!(count(source), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithLabelsAndExtraArguments_ReportsOnlyTheFrontForms() {
        for body in [
            "q.removeFirst(k: 1)",
            "q.remove(0)",
            "q.remove(at: -1)",
            "q.remove(at: 0 + 1)",
            "q.remove(at: 00x0)",
            "q.insert(1, at: 0, extra: 1)",
            "q.insert(at: 0)",
            "q.insert(1, 0)",
            "q.insert(1, at: 0.0)",
            "q.insert(1, at: zero)",
            "q.removeFirst(where: { $0 > 1 })",
        ] {
            assert_eq!(count(&in_loop(body)), 0, "{body}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithManyLoops_StaysFast() {
        let mut source = String::from("func f(_ q: inout [Int]) {\n");
        for _ in 0..2000 {
            source.push_str("  while ready { q.removeFirst() }\n");
        }
        source.push_str("}\n");
        let started = std::time::Instant::now();
        assert_eq!(count(&source), 2000);
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithEachFrontOperation_Reports() {
        for body in [
            "q.removeFirst()",
            "q.removeFirst(2)",
            "q.remove(at: 0)",
            "q.insert(1, at: 0)",
            "q.insert(contentsOf: other, at: 0)",
            "let n = try q.removeFirst()",
        ] {
            assert_eq!(count(&in_loop(body)), 1, "{body}");
        }
        let contiguous = "func f(_ q: inout ContiguousArray<Int>, _ other: [Int]) {\n  while ready {\n    q.insert(contentsOf: other, at: 0)\n  }\n}\n";
        assert_eq!(count(contiguous), 1);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithOtherPositionsOrMethods_ReportsNothing() {
        for body in [
            "q.removeLast()",
            "q.remove(at: 1)",
            "q.remove(at: other.count)",
            "q.insert(1, at: 1)",
            "q.insert(contentsOf: other, at: 1)",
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
        assert_eq!(count(&in_loop("let x = q.removeFirst()\n    log(x)\n    break")), 0);
        assert_eq!(count(&in_loop("q.removeFirst()\n    use()\n    break")), 0);
        assert_eq!(count(&in_loop("let x = q.removeFirst()\n    log(x)\n    fatalError(\"done\")")), 0);
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithABranchOrAnotherArrayOpBeforeExit_StillReports() {
        for body in [
            "let x = q.removeFirst()\n    if x > 0 { continue }\n    break",
            "let x = q.removeFirst()\n    guard x == 0 else { continue }\n    break",
            "let x = q.removeFirst()\n    switch x {\n    case 1: continue\n    default: break\n    }\n    break",
            "let x = q.removeFirst()\n    q.removeFirst()\n    break",
            "let x = q.removeFirst()\n    mutate(&q)\n    break",
            "do {\n      let x = q.removeFirst()\n      try work(x)\n      break\n    } catch {\n      log(error)\n    }",
        ] {
            assert_eq!(count(&in_loop(body)), 1, "{body}");
        }
        let cross_file = "func f(_ q: inout [Int]) {\n  while ready {\n    let x = q.removeFirst()\n    log(x)\n    fail()\n  }\n}\n";
        let other = "func fail() -> Never { fatalError() }\n";
        assert_eq!(crate::module::settled(ArrayRemoveFirstInLoop, &[cross_file, other])[0].len(), 0);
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
            1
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

    #[test]
    fn arrayRemoveFirstInLoop_WithSmallConstantWhileCountBound_ReportsNothing() {
        for source in [
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count < 2 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count <= 4 && ready {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f() {\n  var numbers: [Int] = []\n  while 8 > numbers.count {\n    numbers.insert(0, at: 0)\n  }\n}\n",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
        for source in [
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count < 100 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f(_ limit: Int) {\n  var numbers: [Int] = []\n  while numbers.count < limit {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f(_ ready: Bool) {\n  var numbers: [Int] = []\n  while numbers.count < 2 || ready {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f(_ items: [Int]) {\n  var numbers: [Int] = []\n  while numbers.count < 2 {\n    for item in items {\n      numbers.insert(item, at: 0)\n    }\n  }\n}\n",
        ] {
            assert_eq!(count(source), 1, "{source}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithNegatedTernaryAndOtherReceiverSmallCount_StillReports() {
        for source in [
            "func f() {\n  var numbers: [Int] = []\n  while !(numbers.count < 2) {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f(_ other: Box) {\n  var numbers: [Int] = []\n  while other.numbers.count < 2 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f(_ ready: Bool) {\n  var numbers: [Int] = []\n  while numbers.count < 2 ? true : ready {\n    numbers.insert(0, at: 0)\n  }\n}\n",
        ] {
            assert_eq!(count(source), 1, "{source}");
        }
    }

    #[test]
    fn arrayRemoveFirstInLoop_WithSelfQualifiedAndBoundarySmallCount_RespectsLimit() {
        for source in [
            "final class Holder {\n  var numbers: [Int] = []\n  func f() {\n    while self.numbers.count < 2 {\n      numbers.insert(0, at: 0)\n    }\n  }\n}\n",
            "final class Holder {\n  var numbers: [Int] = []\n  func f() {\n    while numbers.count < 2 {\n      self.numbers.insert(0, at: 0)\n    }\n  }\n}\n",
            "final class Holder {\n  var numbers: [Int] = []\n  func f() {\n    while 8 > self.numbers.count {\n      numbers.insert(0, at: 0)\n    }\n  }\n}\n",
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count < 8 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count <= 8 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count < 0_8 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
        ] {
            assert_eq!(count(source), 0, "{source}");
        }
        for source in [
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count < 9 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
            "func f() {\n  var numbers: [Int] = []\n  while numbers.count <= 9 {\n    numbers.insert(0, at: 0)\n  }\n}\n",
        ] {
            assert_eq!(count(source), 1, "{source}");
        }
    }
}
