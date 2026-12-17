use super::control_flow::statements;
use super::nodes::{bare, code_in, node_range, node_text};
use super::strings;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{DeclKind, NodeKind, SourceFile, TokenKind};

fn is_loop(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::ForStmt | NodeKind::WhileStmt | NodeKind::RepeatStmt)
}

fn label_of(file: &SourceFile, statement: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let labeled = syntax.parent(statement).filter(|&parent| syntax.kind(parent) == NodeKind::LabeledStmt)?;
    let (start, end) = node_range(file, labeled);
    let tokens = code_in(file, start, end);
    let [label, colon, ..] = tokens[..] else { return None };
    (file.token_text(colon) == ":").then(|| file.token_text(label))
}

fn target_label(file: &SourceFile, jump: usize) -> Option<&str> {
    let (start, end) = node_range(file, jump);
    code_in(file, start, end).get(1).map(|&token| file.token_text(token))
}

fn continues(file: &SourceFile, statement: usize, label: Option<&str>, jump: usize) -> bool {
    if let Some(target) = target_label(file, jump) {
        return label == Some(target);
    }
    let syntax = &file.syntax;
    syntax
        .ancestors(jump)
        .find(|&ancestor| {
            ancestor == statement
                || is_loop(syntax.kind(ancestor))
                || matches!(syntax.kind(ancestor), NodeKind::ClosureExpr | NodeKind::Decl(_))
        })
        .is_some_and(|ancestor| ancestor == statement)
}

fn leaves(file: &SourceFile, statement: usize, label: Option<&str>, block: usize, in_switch: bool) -> bool {
    let syntax = &file.syntax;
    let Some(&last) = statements(file, block).last() else { return false };
    match syntax.kind(last) {
        NodeKind::ReturnStmt | NodeKind::ThrowStmt => true,
        NodeKind::BreakStmt => !in_switch || target_label(file, last).is_some(),
        NodeKind::ContinueStmt => !continues(file, statement, label, last),
        NodeKind::IfExpr => leaves_branch(file, statement, label, last, in_switch),
        NodeKind::DoStmt => {
            let parts = syntax.children(last);
            let Some(body) = parts.iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock) else {
                return false;
            };
            leaves(file, statement, label, body, in_switch)
                && parts.iter().filter(|&part| syntax.kind(part) == NodeKind::CatchClause).all(|clause| {
                    syntax
                        .children(clause)
                        .into_iter()
                        .find(|&part| syntax.kind(part) == NodeKind::CodeBlock)
                        .is_some_and(|block| leaves(file, statement, label, block, in_switch))
                })
        }
        NodeKind::SwitchExpr => {
            let mut cases = syntax.children(last).into_iter().filter(|&part| syntax.kind(part) == NodeKind::SwitchCase);
            let mut any = false;
            cases.all(|case| {
                any = true;
                leaves(file, statement, label, case, true)
            }) && any
        }
        _ => false,
    }
}

fn leaves_branch(file: &SourceFile, statement: usize, label: Option<&str>, branch: usize, in_switch: bool) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(branch);
    let mut blocks = parts.iter().filter(|&part| syntax.kind(part) == NodeKind::CodeBlock);
    let chained = parts.last().filter(|&part| syntax.kind(part) == NodeKind::IfExpr);
    let Some(then) = blocks.next() else { return false };
    let leaves_then = leaves(file, statement, label, then, in_switch);
    match (blocks.next(), chained) {
        (Some(otherwise), _) => leaves_then && leaves(file, statement, label, otherwise, in_switch),
        (None, Some(next)) => leaves_then && leaves_branch(file, statement, label, next, in_switch),
        (None, None) => false,
    }
}

pub(super) struct NeverLoop;

impl Norm for NeverLoop {
    norm_meta! {
        id: "never-loop",
        group: Lint,
        description: "Give a loop a body that can run more than once; a body that always ends in `break`, `return` or `throw` and never continues the loop runs at most once",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for statement in syntax.of_kinds(&[NodeKind::ForStmt, NodeKind::WhileStmt, NodeKind::RepeatStmt]) {
            let Some(body) =
                syntax.children(statement).into_iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock)
            else {
                continue;
            };
            let label = label_of(file, statement);
            if !leaves(file, statement, label, body, false)
                || syntax
                    .of_kind_within(NodeKind::ContinueStmt, body)
                    .any(|jump| continues(file, statement, label, jump))
            {
                continue;
            }
            let start = syntax.nodes[statement].start as usize;
            let keyword = match syntax.kind(statement) {
                NodeKind::ForStmt => "for",
                NodeKind::WhileStmt => "while",
                _ => "repeat",
            };
            reporter.report(
                start,
                start + keyword.len(),
                "This loop's body never runs twice; take the first element with an `if let` (`first`, or `first(where:)` for a `where` clause), or let the body continue.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "for item in items {\n  use(item)\n}",
                "for item in items {\n  if item.done { break }\n  use(item)\n}",
                "while running {\n  if step() { continue }\n  return\n}",
                "outer: for row in rows {\n  for cell in row {\n    if cell { continue outer }\n  }\n  break\n}",
                "repeat {\n  attempt += 1\n} while attempt < 3",
                "outer: for row in rows {\n  for cell in row {\n    if cell { break outer }\n  }\n  continue outer\n}",
                "for item in items {\n  if item.done { return } else if item.skip { continue } else { break }\n}",
                "for item in items {\n  switch item {\n  case .stop: return\n  default: break\n  }\n}",
                "for item in items {\n  if item.done { return }\n}",
                "for item in items {\n  do {\n    try load(item)\n    return\n  } catch {\n    log(error)\n  }\n}",
            ]),
            invalid: strings(&[
                "for item in items {\n  use(item)\n  break\n}",
                "for item in items where item.isReady {\n  return item\n}",
                "for item in items {\n  if item.done { return item } else { throw Failure.missing }\n}",
                "for item in items {\n  do {\n    return try load(item)\n  } catch {\n    throw error\n  }\n}",
                "for item in items {\n  if item.a { return 1 } else if item.b { return 2 } else { break }\n}",
                "for item in items {\n  switch item {\n  case .stop: return\n  default: break outer\n  }\n}",
                "while running {\n  step()\n  return\n}",
                "repeat {\n  try work()\n  throw Failure.done\n} while true",
                "for row in rows {\n  for cell in row {\n    if cell { continue }\n  }\n  break\n}",
                "outer: for row in rows {\n  for cell in row {\n    use(cell)\n    continue outer\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct UnlabeledBreakInLoopSwitch;

impl Norm for UnlabeledBreakInLoopSwitch {
    norm_meta! {
        id: "unlabeled-break-in-loop-switch",
        file_local: true,
        group: Safety,
        description: "Label a `break` inside a `switch` nested in a loop so it is clear whether it exits the `switch` or the loop; single-statement `break` cases (such as `default: break`) are allowed",
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for jump in syntax.of_kind(NodeKind::BreakStmt) {
            if target_label(file, jump).is_some() {
                continue;
            }
            let mut switch_case = None;
            let mut found_switch = false;
            let mut in_loop = false;
            for ancestor in syntax.ancestors(jump) {
                let kind = syntax.kind(ancestor);
                if matches!(kind, NodeKind::ClosureExpr | NodeKind::Decl(_)) {
                    break;
                }
                if !found_switch {
                    if kind == NodeKind::SwitchCase {
                        switch_case = Some(ancestor);
                    } else if kind == NodeKind::SwitchExpr {
                        found_switch = true;
                    } else if is_loop(kind) {
                        break;
                    }
                } else if is_loop(kind) {
                    in_loop = true;
                    break;
                }
            }
            if !in_loop {
                continue;
            }
            if let Some(case) = switch_case
                && statements(file, case).as_slice() == [jump]
            {
                continue;
            }
            let (start, end) = node_range(file, jump);
            reporter.report(
                start,
                end,
                "Add a label to `break` inside a `switch` in a loop so it is clear whether it exits the `switch` or the loop.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "while running {\n  switch state {\n  case .active:\n    step()\n  default:\n    break\n  }\n}",
                "outer: while running {\n  switch state {\n  case .stop:\n    if shouldStop {\n      break outer\n    }\n  default:\n    break\n  }\n}",
                "while running {\n  loopSwitch: switch state {\n  case .skip:\n    if shouldSkip {\n      break loopSwitch\n    }\n  default:\n    break\n  }\n}",
                "switch state {\ncase .done:\n  if ready {\n    break\n  }\ndefault:\n  break\n}",
                "while running {\n  let work = {\n    switch state {\n    case .done:\n      if ready { break }\n    default:\n      break\n    }\n  }\n  work()\n}",
            ]),
            invalid: strings(&[
                "while running {\n  switch state {\n  case .stop:\n    if shouldStop {\n      break\n    }\n    step()\n  default:\n    break\n  }\n}",
                "for item in items {\n  switch item {\n  case .bad:\n    log(item)\n    break\n  default:\n    break\n  }\n}",
                "repeat {\n  switch unit {\n  case 0x60:\n    if done {\n      break\n    }\n  default:\n    break\n  }\n} while i < n",
            ]),
            ..Examples::default()
        }
    }
}

fn same_function_scope(file: &SourceFile, node: usize, root: usize) -> bool {
    let syntax = &file.syntax;
    !syntax
        .ancestors(node)
        .take_while(|&ancestor| ancestor != root)
        .any(|ancestor| matches!(syntax.kind(ancestor), NodeKind::ClosureExpr | NodeKind::Decl(_)))
}

fn break_exits_loop(file: &SourceFile, jump: usize, loop_node: usize) -> bool {
    if target_label(file, jump).is_some() {
        return true;
    }
    let syntax = &file.syntax;
    !syntax
        .ancestors(jump)
        .take_while(|&ancestor| ancestor != loop_node)
        .any(|ancestor| is_loop(syntax.kind(ancestor)) || syntax.kind(ancestor) == NodeKind::SwitchExpr)
}

fn body_has_exit(file: &SourceFile, loop_node: usize, body: usize) -> bool {
    let syntax = &file.syntax;
    for node in syntax.descendants(body) {
        if !same_function_scope(file, node, body) {
            continue;
        }
        match syntax.kind(node) {
            NodeKind::ReturnStmt | NodeKind::ThrowStmt | NodeKind::TryExpr => return true,
            NodeKind::BreakStmt if break_exits_loop(file, node, loop_node) => return true,
            NodeKind::FunctionCallExpr => {
                if let Some(callee) = syntax.children(node).first() {
                    let name = node_text(file, callee).rsplit('.').next().unwrap_or_default().trim();
                    if matches!(
                        name,
                        "fatalError" | "preconditionFailure" | "exit" | "_exit" | "abort" | "dispatchMain"
                    ) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn is_true_condition(file: &SourceFile, statement: usize, body: usize) -> bool {
    let (stmt_start, stmt_end) = node_range(file, statement);
    let (body_start, body_end) = node_range(file, body);
    let tokens = match file.syntax.kind(statement) {
        NodeKind::WhileStmt => code_in(file, stmt_start, body_start),
        NodeKind::RepeatStmt => code_in(file, body_end, stmt_end),
        _ => return false,
    };
    tokens.len() == 2 && file.token_text(tokens[0]) == "while" && file.token_text(tokens[1]) == "true"
}

fn condition_idents(file: &SourceFile, statement: usize, body: usize) -> Option<(&str, Vec<&str>)> {
    if file.syntax.kind(statement) != NodeKind::WhileStmt {
        return None;
    }
    let (stmt_start, _) = node_range(file, statement);
    let (body_start, _) = node_range(file, body);
    let tokens = code_in(file, stmt_start, body_start);
    if tokens.len() < 4 || file.token_text(tokens[0]) != "while" {
        return None;
    }
    if file.tokens[tokens[1]].kind != TokenKind::Ident {
        return None;
    }
    if !matches!(file.token_text(tokens[2]), "<" | "<=" | ">" | ">=" | "==" | "!=") {
        return None;
    }
    let name = bare(file.token_text(tokens[1]));
    let declared = file.bindings().declared_by(name, stmt_start)?;
    let decl = &file.decls[declared];
    if decl.kind != DeclKind::Var || file.decl_start(decl) >= stmt_start {
        return None;
    }
    let decl_tokens = code_in(file, file.decl_start(decl), file.decl_end(decl));
    if !decl_tokens.iter().any(|&tok| file.token_text(tok) == "var") {
        return None;
    }
    // Restrict to local variables inside a function/init/subscript body (not type properties).
    let parent = decl.parent?;
    if !matches!(file.decls[parent].kind, DeclKind::Func | DeclKind::Init | DeclKind::Subscript) {
        return None;
    }
    if tokens.iter().any(|&tok| file.token_text(tok) == "(") {
        return None;
    }
    let function = &file.decls[parent];
    let mut vars = Vec::new();
    for &tok in &tokens[1..] {
        if file.tokens[tok].kind == TokenKind::Ident {
            let ident = bare(file.token_text(tok));
            if !vars.contains(&ident) {
                vars.push(ident);
            }
        }
    }
    let captured = |ident: &str| {
        let syntax = &file.syntax;
        syntax
            .of_kinds(&[NodeKind::ClosureExpr, NodeKind::Decl(crate::swiftparse::parser::DeclKind::Func)])
            .into_iter()
            .any(|node| {
                let (start, end) = node_range(file, node);
                start > file.decl_start(function)
                    && end <= file.decl_end(function)
                    && code_in(file, start, end).iter().any(|&tok| bare(file.token_text(tok)) == ident)
            })
    };
    if vars.iter().any(|&ident| captured(ident)) {
        return None;
    }
    Some((name, vars))
}

fn body_has_await(file: &SourceFile, body: usize) -> bool {
    let syntax = &file.syntax;
    syntax
        .descendants(body)
        .any(|node| same_function_scope(file, node, body) && syntax.kind(node) == NodeKind::AwaitExpr)
}

fn body_mutates_var(file: &SourceFile, body: usize, name: &str) -> bool {
    let (body_start, body_end) = node_range(file, body);
    let tokens = code_in(file, body_start, body_end);
    for (idx, &tok) in tokens.iter().enumerate() {
        if bare(file.token_text(tok)) != name {
            continue;
        }
        if idx > 0 && file.token_text(tokens[idx - 1]) == "&" {
            return true;
        }
        if let Some(&next) = tokens.get(idx + 1)
            && matches!(
                file.token_text(next),
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "." | "["
            )
        {
            return true;
        }
    }
    false
}

pub(super) struct InfiniteLoopNoExit;

impl Norm for InfiniteLoopNoExit {
    norm_meta! {
        id: "infinite-loop-no-exit",
        file_local: true,
        group: Safety,
        description: "Ensure a `while true` / `repeat ... while true` loop has an exit path (`break`, `return`, `throw`, or `fatalError`), and that a simple `while` loop updates its local condition variable",
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for statement in syntax.of_kinds(&[NodeKind::WhileStmt, NodeKind::RepeatStmt]) {
            let Some(body) =
                syntax.children(statement).into_iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock)
            else {
                continue;
            };
            let start = syntax.nodes[statement].start as usize;
            let keyword = if syntax.kind(statement) == NodeKind::WhileStmt { "while" } else { "repeat" };
            if is_true_condition(file, statement, body) {
                if !body_has_exit(file, statement, body) {
                    reporter.report(
                        start,
                        start + keyword.len(),
                        "This `while true` loop has no exit path (`break`, `return`, `throw`, or `fatalError`).",
                    );
                }
            } else if let Some((var, vars)) = condition_idents(file, statement, body)
                && !vars.iter().any(|&ident| body_mutates_var(file, body, ident))
                && !body_has_exit(file, statement, body)
                && !body_has_await(file, body)
            {
                reporter.report(
                    start,
                    start + keyword.len(),
                    format!("This `while` loop never updates `{var}` and has no exit path."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func poll() {\n  while true {\n    if done() { break }\n  }\n}",
                "func fetch() throws -> Int {\n  while true {\n    if let value = try next() { return value }\n  }\n}",
                "func count(_ n: Int) {\n  var i = 0\n  while i < n {\n    work(i)\n    i += 1\n  }\n}",
                "func advance(_ n: Int) {\n  var i = 0\n  while i < n {\n    step(&i)\n  }\n}",
                "func balance() {\n  var pops = 2\n  var starts = 0\n  while pops > starts {\n    starts += 1\n  }\n}",
                "func waitReady() async {\n  var ready = false\n  while ready == false {\n    await Task.yield()\n  }\n}",
                "func runServer() {\n  while true {\n    if failed() { fatalError(\"stopped\") }\n  }\n}",
                "func scan(_ n: Int) {\n  var pos = 0\n  func advance() { pos += 1 }\n  while pos < n {\n    advance()\n  }\n}",
                "func scan(_ n: Int) {\n  var i = 0\n  let step = { i += 1 }\n  while i < n {\n    step()\n  }\n}",
                "func scan(_ n: Int) {\n  var i = 0\n  while i < n && next() {\n    work()\n  }\n}",
            ]),
            invalid: strings(&[
                "func spin() {\n  while true {\n    work()\n  }\n}",
                "func repeatSpin() {\n  repeat {\n    work()\n  } while true\n}",
                "func stuck(_ n: Int) {\n  var i = 0\n  while i < n {\n    work(i)\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}
