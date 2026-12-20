use super::nodes::{accessed_member, bare, code_slice, generic_shadows, has_modifier_child, node_range, node_text};
use super::strings;
use super::types::ungroup;
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};
use std::collections::{HashMap, HashSet};

pub(super) struct ProcessPipeDeadlock;

impl Norm for ProcessPipeDeadlock {
    norm_meta! {
        id: "process-pipe-deadlock",
        group: Safety,
        description: "Drain `Process` pipes before `waitUntilExit()`, and drain separate `standardOutput` and `standardError` pipes concurrently or via `readabilityHandler` to avoid 64 KB pipe buffer deadlocks",
        references: &[
            "https://developer.apple.com/documentation/foundation/process/waituntilexit()",
            "https://developer.apple.com/documentation/foundation/pipe",
        ],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("Process") || !file.text.contains("Pipe") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut checked_scopes: HashSet<usize> = HashSet::new();
        for binding in syntax.of_kind(NodeKind::PatternBinding) {
            let Some(init_clause) =
                syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::InitializerClause)
            else {
                continue;
            };
            let Some(init_expr) = syntax.children(init_clause).last() else { continue };
            if constructor_root(file, init_expr, binding, "Process", "Foundation").is_none() {
                continue;
            }
            let Some(scope) = enclosing_scope(file, binding) else { continue };
            if checked_scopes.insert(scope) {
                check_scope(file, scope, reporter);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nfunc run() throws -> Data {\n  let process = Process()\n  let pipe = Pipe()\n  process.standardOutput = pipe\n  try process.run()\n  let data = pipe.fileHandleForReading.readDataToEndOfFile()\n  process.waitUntilExit()\n  return data\n}",
                "import Foundation\nfunc run() throws -> Data {\n  let process = Process()\n  let pipe = Pipe()\n  process.standardOutput = pipe\n  process.standardError = pipe\n  try process.run()\n  let data = pipe.fileHandleForReading.readDataToEndOfFile()\n  process.waitUntilExit()\n  return data\n}",
                "import Foundation\nfunc run() throws {\n  let process = Process()\n  let outPipe = Pipe()\n  let errPipe = Pipe()\n  process.standardOutput = outPipe\n  process.standardError = errPipe\n  outPipe.fileHandleForReading.readabilityHandler = { _ in }\n  errPipe.fileHandleForReading.readabilityHandler = { _ in }\n  try process.run()\n  process.waitUntilExit()\n}",
                "import Foundation\nfunc run() throws {\n  let process = Process()\n  let outPipe = Pipe()\n  let errPipe = Pipe()\n  process.standardOutput = outPipe\n  process.standardError = errPipe\n  try process.run()\n  DispatchQueue.global().async {\n    _ = errPipe.fileHandleForReading.readDataToEndOfFile()\n  }\n  _ = outPipe.fileHandleForReading.readDataToEndOfFile()\n  process.waitUntilExit()\n}",
                "struct Process {\n  var standardOutput: Any?\n  func run() {}\n  func waitUntilExit() {}\n}\nstruct Pipe {\n  let fileHandleForReading = FileHandle()\n}\nstruct FileHandle {\n  func readDataToEndOfFile() -> [UInt8] { [] }\n}\nfunc run() {\n  let process = Process()\n  let pipe = Pipe()\n  process.standardOutput = pipe\n  process.run()\n  process.waitUntilExit()\n  _ = pipe.fileHandleForReading.readDataToEndOfFile()\n}",
            ]),
            invalid: strings(&[
                "import Foundation\nfunc run() throws -> Data {\n  let process = Process()\n  let pipe = Pipe()\n  process.standardOutput = pipe\n  try process.run()\n  process.waitUntilExit()\n  return pipe.fileHandleForReading.readDataToEndOfFile()\n}",
                "import Foundation\nfunc run() throws {\n  let process = Process()\n  let outPipe = Pipe()\n  let errPipe = Pipe()\n  process.standardOutput = outPipe\n  process.standardError = errPipe\n  try process.run()\n  _ = outPipe.fileHandleForReading.readDataToEndOfFile()\n  _ = errPipe.fileHandleForReading.readDataToEndOfFile()\n  process.waitUntilExit()\n}",
            ]),
            ..Examples::default()
        }
    }
}

type BindingKey<'a> = (usize, &'a str);

struct ProcessInfo<'a> {
    name: &'a str,
    root: &'static str,
    stdout_pipe: Option<BindingKey<'a>>,
    stderr_pipe: Option<BindingKey<'a>>,
    wait_calls: Vec<(usize, usize)>,
}

struct ReadCall {
    node: usize,
    start: usize,
    end: usize,
}

fn check_scope(file: &SourceFile, scope: usize, reporter: &mut Reporter) {
    let syntax = &file.syntax;
    let mut processes: HashMap<BindingKey<'_>, ProcessInfo<'_>> = HashMap::new();
    let mut pipes: HashMap<BindingKey<'_>, &'static str> = HashMap::new();
    let mut handle_aliases: HashMap<BindingKey<'_>, BindingKey<'_>> = HashMap::new();
    let mut pipes_with_handler: HashSet<BindingKey<'_>> = HashSet::new();
    let mut reads: HashMap<BindingKey<'_>, Vec<ReadCall>> = HashMap::new();

    // Pass 1: collect local Process() and Pipe() bindings in this scope, keyed by declaring lexical block.
    for binding in syntax.of_kind_within(NodeKind::PatternBinding, scope) {
        if crosses_nested_scope(file, binding, scope) {
            continue;
        }
        let Some(name) = bound_identifier(file, binding) else { continue };
        let Some(init_clause) =
            syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::InitializerClause)
        else {
            continue;
        };
        let Some(init_expr) = syntax.children(init_clause).last() else { continue };
        let block = lexical_block(file, binding, scope);
        if let Some(root) = constructor_root(file, init_expr, binding, "Process", "Foundation") {
            processes.insert(
                (block, name),
                ProcessInfo { name, root, stdout_pipe: None, stderr_pipe: None, wait_calls: Vec::new() },
            );
        } else if let Some(root) = constructor_root(file, init_expr, binding, "Pipe", "Foundation") {
            pipes.insert((block, name), root);
        }
    }

    if processes.is_empty() || pipes.is_empty() {
        return;
    }

    // Pass 2: collect `let handle = pipe.fileHandleForReading` aliases.
    for binding in syntax.of_kind_within(NodeKind::PatternBinding, scope) {
        if crosses_nested_scope(file, binding, scope) {
            continue;
        }
        let Some(name) = bound_identifier(file, binding) else { continue };
        let Some(init_clause) =
            syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::InitializerClause)
        else {
            continue;
        };
        let Some(init_expr) = syntax.children(init_clause).last() else { continue };
        if let Some(pipe_key) = pipe_for_reading_handle(file, init_expr, scope, &pipes) {
            let block = lexical_block(file, binding, scope);
            handle_aliases.insert((block, name), pipe_key);
        }
    }

    // Pass 3: collect assignments to standardOutput/standardError and readabilityHandler.
    for seq in syntax.of_kind_within(NodeKind::SequenceExpr, scope) {
        let parts = syntax.children(seq);
        let Some([lhs, op, rhs]) = parts.exact::<3>() else { continue };
        if syntax.kind(op) != NodeKind::AssignmentExpr || node_text(file, op).trim() != "=" {
            continue;
        }
        let lhs = ungroup(file, lhs);
        if syntax.kind(lhs) != NodeKind::MemberAccessExpr {
            continue;
        }
        let Some(member) = accessed_member(file, lhs) else { continue };
        let Some(receiver) = syntax.children(lhs).first() else { continue };
        match member {
            "standardOutput" | "standardError" if !crosses_nested_scope(file, seq, scope) => {
                let Some(proc_name) = simple_ident(file, receiver) else { continue };
                let Some(proc_key) = resolve_in_blocks(file, receiver, scope, proc_name, &processes) else {
                    continue;
                };
                let pipe_key =
                    simple_ident(file, rhs).and_then(|name| resolve_in_blocks(file, rhs, scope, name, &pipes));
                if let Some(proc_info) = processes.get_mut(&proc_key) {
                    if member == "standardOutput" {
                        proc_info.stdout_pipe = pipe_key;
                    } else {
                        proc_info.stderr_pipe = pipe_key;
                    }
                }
            }
            "readabilityHandler" => {
                if is_nil_expr(file, rhs) {
                    continue;
                }
                if let Some(pipe_key) = pipe_for_receiver(file, receiver, scope, &pipes, &handle_aliases) {
                    pipes_with_handler.insert(pipe_key);
                }
            }
            _ => {}
        }
    }

    // Pass 4: collect waitUntilExit() and readDataToEndOfFile()/readToEnd() calls.
    for call in syntax.of_kind_within(NodeKind::FunctionCallExpr, scope) {
        let Some(callee) = syntax.children(call).first() else { continue };
        let callee = ungroup(file, callee);
        if syntax.kind(callee) != NodeKind::MemberAccessExpr {
            continue;
        }
        let Some(member) = accessed_member(file, callee) else { continue };
        let Some(receiver) = syntax.children(callee).first() else { continue };
        match member {
            "waitUntilExit" => {
                if !is_inside_termination_handler(file, call, scope)
                    && !crosses_nested_scope(file, call, scope)
                    && !is_inside_defer(file, call, scope)
                    && let Some(proc_name) = simple_ident(file, receiver)
                    && let Some(proc_key) = resolve_in_blocks(file, receiver, scope, proc_name, &processes)
                    && let Some(proc_info) = processes.get_mut(&proc_key)
                {
                    let (start, end) = node_range(file, call);
                    proc_info.wait_calls.push((start, end));
                }
            }
            "readDataToEndOfFile" | "readToEnd" => {
                if is_inside_termination_handler(file, call, scope) || is_concurrent_context(file, call, scope) {
                    continue;
                }
                if let Some(pipe_key) = pipe_for_reading_handle(file, receiver, scope, &pipes)
                    .or_else(|| handle_alias_pipe(file, receiver, scope, &handle_aliases))
                {
                    let (start, end) = node_range(file, call);
                    reads.entry(pipe_key).or_default().push(ReadCall { node: call, start, end });
                }
            }
            _ => {}
        }
    }

    // Evaluate Pattern A and Pattern B for each process in deterministic order.
    let mut keys: Vec<BindingKey<'_>> = processes.keys().copied().collect();
    keys.sort_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(&b.0)));
    for key in keys {
        let proc_info = &processes[&key];
        let name = proc_info.name;
        let mut reported_pattern_a = false;

        // Pattern A: waitUntilExit() called before reading a pipe without readabilityHandler.
        let attached: Vec<BindingKey<'_>> = [proc_info.stdout_pipe, proc_info.stderr_pipe]
            .into_iter()
            .flatten()
            .filter(|pipe| !pipes_with_handler.contains(pipe))
            .collect();

        if !attached.is_empty() {
            'wait_loop: for &(wait_start, wait_end) in &proc_info.wait_calls {
                for &pipe_key in &attached {
                    if let Some(pipe_reads) = reads.get(&pipe_key)
                        && pipe_reads.iter().any(|read| read.start > wait_start)
                    {
                        let pipe_root = pipes.get(&pipe_key).copied();
                        let pipe_name = pipe_key.1;
                        reporter.report(
                            wait_start,
                            wait_end,
                            format!(
                                "Calling `{name}.waitUntilExit()` before draining `{pipe_name}` can deadlock if the process writes more than the 64 KB pipe buffer; read the pipe before waiting or set `readabilityHandler`."
                            ),
                        );
                        reporter.unless(Query::Global(proc_info.root.to_string()));
                        if let Some(pipe_root) = pipe_root
                            && pipe_root != proc_info.root
                        {
                            reporter.unless(Query::Global(pipe_root.to_string()));
                        }
                        reported_pattern_a = true;
                        break 'wait_loop;
                    }
                }
            }
        }

        if reported_pattern_a {
            continue;
        }

        // Pattern B: two different pipes assigned to stdout and stderr, neither has readabilityHandler,
        // and both are read sequentially on the same thread (not in mutually exclusive branches).
        if let (Some(stdout_pipe), Some(stderr_pipe)) = (proc_info.stdout_pipe, proc_info.stderr_pipe)
            && stdout_pipe != stderr_pipe
            && !pipes_with_handler.contains(&stdout_pipe)
            && !pipes_with_handler.contains(&stderr_pipe)
            && let (Some(out_reads), Some(err_reads)) = (reads.get(&stdout_pipe), reads.get(&stderr_pipe))
        {
            'pair_loop: for out_read in out_reads {
                for err_read in err_reads {
                    if are_mutually_exclusive(file, out_read.node, err_read.node, scope) {
                        continue;
                    }
                    let second = if out_read.start <= err_read.start { err_read } else { out_read };
                    let out_name = stdout_pipe.1;
                    let err_name = stderr_pipe.1;
                    reporter.report(
                        second.start,
                        second.end,
                        format!(
                            "Reading separate `standardOutput` (`{out_name}`) and `standardError` (`{err_name}`) pipes sequentially on the same thread can deadlock if the second pipe fills its 64 KB buffer while waiting on the first; drain at least one pipe concurrently (e.g., `readabilityHandler` or a background queue) or share a single `Pipe`."
                        ),
                    );
                    reporter.unless(Query::Global(proc_info.root.to_string()));
                    for pipe_key in [stdout_pipe, stderr_pipe] {
                        if let Some(&pipe_root) = pipes.get(&pipe_key)
                            && pipe_root != proc_info.root
                        {
                            reporter.unless(Query::Global(pipe_root.to_string()));
                        }
                    }
                    break 'pair_loop;
                }
            }
        }
    }
}

fn are_mutually_exclusive(file: &SourceFile, a: usize, b: usize, scope: usize) -> bool {
    let syntax = &file.syntax;
    let mut path_a: Vec<(usize, usize)> = Vec::new();
    let mut child = a;
    for ancestor in syntax.ancestors(a) {
        path_a.push((ancestor, child));
        child = ancestor;
        if ancestor == scope {
            break;
        }
    }
    let mut child_b = b;
    for ancestor_b in syntax.ancestors(b) {
        if let Some(&(_, child_a)) = path_a.iter().find(|&&(anc_a, _)| anc_a == ancestor_b) {
            if child_a == child_b {
                return false;
            }
            return match syntax.kind(ancestor_b) {
                NodeKind::IfExpr => {
                    matches!(syntax.kind(child_a), NodeKind::CodeBlock | NodeKind::IfExpr)
                        && matches!(syntax.kind(child_b), NodeKind::CodeBlock | NodeKind::IfExpr)
                }
                NodeKind::SwitchExpr => {
                    syntax.kind(child_a) == NodeKind::SwitchCase && syntax.kind(child_b) == NodeKind::SwitchCase
                }
                _ => false,
            };
        }
        child_b = ancestor_b;
        if ancestor_b == scope {
            break;
        }
    }
    false
}

fn constructor_root(
    file: &SourceFile,
    expr: usize,
    binding: usize,
    type_name: &'static str,
    module_name: &'static str,
) -> Option<&'static str> {
    let syntax = &file.syntax;
    let expr = ungroup(file, expr);
    if syntax.kind(expr) != NodeKind::FunctionCallExpr {
        return None;
    }
    let callee = syntax.children(expr).first()?;
    let at = node_range(file, callee).0;
    let root = if syntax.kind(callee) == NodeKind::MemberAccessExpr && syntax.children(callee).is_empty() {
        implicit_member_root(file, callee, binding, type_name, module_name)?
    } else {
        let tokens = code_slice(file, callee);
        let trimmed = match tokens {
            [head @ .., dot, init] if file.code_text(*dot) == "." && bare(file.code_text(*init)) == "init" => head,
            all => all,
        };
        match trimmed {
            [name] if bare(file.code_text(*name)) == type_name => type_name,
            [module, dot, name]
                if bare(file.code_text(*module)) == module_name
                    && file.code_text(*dot) == "."
                    && bare(file.code_text(*name)) == type_name =>
            {
                module_name
            }
            _ => return None,
        }
    };
    if file.bindings().hides(root, at) || generic_shadows(file, expr, root) {
        return None;
    }
    Some(root)
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells optional types with trailing `?`/`!` and module qualification with `Foundation.`"
)]
fn implicit_member_root(
    file: &SourceFile,
    callee: usize,
    binding: usize,
    type_name: &'static str,
    module_name: &'static str,
) -> Option<&'static str> {
    if !matches!(
        code_slice(file, callee),
        [dot, init] if file.code_text(*dot) == "." && file.code_text(*init) == "init"
    ) {
        return None;
    }
    let annotation =
        file.syntax.children(binding).into_iter().find(|&c| file.syntax.kind(c) == NodeKind::TypeAnnotation)?;
    let mut written = node_text(file, annotation).trim();
    written = written.strip_prefix(':').unwrap_or(written).trim();
    while let Some(rest) = written.strip_suffix('?').or_else(|| written.strip_suffix('!')) {
        written = rest.trim();
    }
    if written == type_name {
        Some(type_name)
    } else if written.strip_prefix(module_name).and_then(|rest| rest.strip_prefix('.')) == Some(type_name) {
        Some(module_name)
    } else {
        None
    }
}

fn bound_identifier(file: &SourceFile, binding: usize) -> Option<&str> {
    let pattern = file.syntax.children(binding).first()?;
    if file.syntax.kind(pattern) != NodeKind::IdentifierPattern {
        return None;
    }
    let name = bare(node_text(file, pattern).trim());
    (name != "_" && !name.is_empty()).then_some(name)
}

fn simple_ident(file: &SourceFile, expr: usize) -> Option<&str> {
    let expr = ungroup(file, expr);
    if file.syntax.kind(expr) != NodeKind::DeclReferenceExpr {
        return None;
    }
    Some(bare(node_text(file, expr).trim()))
}

fn lexical_block(file: &SourceFile, node: usize, scope: usize) -> usize {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        if ancestor == scope {
            return scope;
        }
        if matches!(syntax.kind(ancestor), NodeKind::CodeBlock | NodeKind::SwitchCase) {
            return ancestor;
        }
    }
    scope
}

fn resolve_in_blocks<'a, V>(
    file: &SourceFile,
    node: usize,
    scope: usize,
    name: &'a str,
    map: &HashMap<BindingKey<'a>, V>,
) -> Option<BindingKey<'a>> {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        if ancestor == scope {
            let key = (scope, name);
            return map.contains_key(&key).then_some(key);
        }
        if matches!(syntax.kind(ancestor), NodeKind::CodeBlock | NodeKind::SwitchCase) {
            let key = (ancestor, name);
            if map.contains_key(&key) {
                return Some(key);
            }
        }
    }
    None
}

fn pipe_for_reading_handle<'a>(
    file: &'a SourceFile,
    expr: usize,
    scope: usize,
    pipes: &HashMap<BindingKey<'a>, &'static str>,
) -> Option<BindingKey<'a>> {
    let expr = ungroup(file, expr);
    if file.syntax.kind(expr) != NodeKind::MemberAccessExpr {
        return None;
    }
    if accessed_member(file, expr) != Some("fileHandleForReading") {
        return None;
    }
    let receiver = file.syntax.children(expr).first()?;
    let pipe_name = simple_ident(file, receiver)?;
    resolve_in_blocks(file, receiver, scope, pipe_name, pipes)
}

fn handle_alias_pipe<'a>(
    file: &'a SourceFile,
    expr: usize,
    scope: usize,
    handle_aliases: &HashMap<BindingKey<'a>, BindingKey<'a>>,
) -> Option<BindingKey<'a>> {
    let name = simple_ident(file, expr)?;
    let alias_key = resolve_in_blocks(file, expr, scope, name, handle_aliases)?;
    handle_aliases.get(&alias_key).copied()
}

fn pipe_for_receiver<'a>(
    file: &'a SourceFile,
    receiver: usize,
    scope: usize,
    pipes: &HashMap<BindingKey<'a>, &'static str>,
    handle_aliases: &HashMap<BindingKey<'a>, BindingKey<'a>>,
) -> Option<BindingKey<'a>> {
    pipe_for_reading_handle(file, receiver, scope, pipes)
        .or_else(|| handle_alias_pipe(file, receiver, scope, handle_aliases))
        .or_else(|| {
            let name = simple_ident(file, receiver)?;
            resolve_in_blocks(file, receiver, scope, name, pipes)
        })
}

fn is_nil_expr(file: &SourceFile, expr: usize) -> bool {
    file.syntax.kind(ungroup(file, expr)) == NodeKind::NilLiteralExpr
}

fn enclosing_scope(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let mut below = node;
    for ancestor in syntax.ancestors(node) {
        match syntax.kind(ancestor) {
            NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Deinit | PortKind::Subscript) => {
                if syntax.kind(below) == NodeKind::CodeBlock {
                    return Some(below);
                }
                return None;
            }
            NodeKind::ClosureExpr => return Some(ancestor),
            NodeKind::AccessorBlock => {
                if syntax.kind(below) == NodeKind::CodeBlock {
                    return Some(below);
                }
                return Some(ancestor);
            }
            NodeKind::Decl(
                PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor | PortKind::Extension,
            ) => return None,
            _ => {}
        }
        below = ancestor;
    }
    None
}

fn crosses_nested_scope(file: &SourceFile, node: usize, scope: usize) -> bool {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        if ancestor == scope {
            return false;
        }
        if matches!(
            syntax.kind(ancestor),
            NodeKind::ClosureExpr
                | NodeKind::Decl(
                    PortKind::Func
                        | PortKind::Init
                        | PortKind::Deinit
                        | PortKind::Subscript
                        | PortKind::Class
                        | PortKind::Struct
                        | PortKind::Enum
                        | PortKind::Actor
                        | PortKind::Extension
                )
        ) {
            return true;
        }
    }
    false
}

fn is_inside_defer(file: &SourceFile, node: usize, scope: usize) -> bool {
    file.syntax
        .ancestors(node)
        .take_while(|&ancestor| ancestor != scope)
        .any(|ancestor| file.syntax.kind(ancestor) == NodeKind::DeferStmt)
}

fn is_inside_termination_handler(file: &SourceFile, node: usize, scope: usize) -> bool {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        if ancestor == scope {
            return false;
        }
        if syntax.kind(ancestor) == NodeKind::ClosureExpr
            && let Some(parent) = syntax.parent(ancestor)
            && syntax.kind(parent) == NodeKind::SequenceExpr
            && let Some([lhs, op, rhs]) = syntax.children(parent).exact::<3>()
            && rhs == ancestor
            && syntax.kind(op) == NodeKind::AssignmentExpr
            && accessed_member(file, ungroup(file, lhs)) == Some("terminationHandler")
        {
            return true;
        }
    }
    false
}

fn is_concurrent_context(file: &SourceFile, node: usize, scope: usize) -> bool {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(node) {
        if ancestor == scope {
            return false;
        }
        match syntax.kind(ancestor) {
            NodeKind::Decl(PortKind::Let | PortKind::Var) if has_modifier_child(file, ancestor, "async") => {
                return true;
            }
            NodeKind::ClosureExpr if is_async_launch_closure(file, ancestor) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn is_async_launch_closure(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let Some(mut parent) = syntax.parent(closure) else { return false };
    if syntax.kind(parent) == NodeKind::TrailingClosure {
        let Some(call) = syntax.parent(parent) else { return false };
        parent = call;
    } else if syntax.kind(parent) == NodeKind::LabeledExpr {
        let Some(list) = syntax.parent(parent) else { return false };
        let Some(call) = syntax.parent(list) else { return false };
        parent = call;
    }
    if syntax.kind(parent) != NodeKind::FunctionCallExpr {
        return false;
    }
    let Some(callee) = syntax.children(parent).first() else { return false };
    let callee = ungroup(file, callee);
    match syntax.kind(callee) {
        NodeKind::MemberAccessExpr => {
            if matches!(
                accessed_member(file, callee),
                Some(
                    "async"
                        | "detached"
                        | "addTask"
                        | "addTaskUnlessCancelled"
                        | "addOperation"
                        | "concurrentPerform"
                        | "detachNewThread"
                )
            ) {
                return true;
            }
            if accessed_member(file, callee) == Some("init")
                && let Some(base) = syntax.children(callee).first()
            {
                let base = ungroup(file, base);
                return syntax.kind(base) == NodeKind::DeclReferenceExpr
                    && matches!(bare(node_text(file, base).trim()), "Task" | "Thread" | "DispatchWorkItem");
            }
            false
        }
        NodeKind::DeclReferenceExpr => {
            matches!(bare(node_text(file, callee).trim()), "Task" | "Thread" | "DispatchWorkItem")
        }
        _ => false,
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn found(sources: &[&str]) -> Vec<usize> {
        crate::module::settled(ProcessPipeDeadlock, sources).into_iter().map(|items| items.len()).collect()
    }

    #[test]
    fn processPipeDeadlock_PatternA_WaitBeforeRead_Reports() {
        let stdout_read = r#"
import Foundation
func run() throws -> Data {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    try process.run()
    process.waitUntilExit()
    return pipe.fileHandleForReading.readDataToEndOfFile()
}
"#;
        let stderr_read_to_end = r#"
import Foundation
func run() throws -> Data? {
    let process = Foundation.Process()
    let errPipe = Foundation.Pipe()
    process.standardError = errPipe
    try process.run()
    process.waitUntilExit()
    return try errPipe.fileHandleForReading.readToEnd()
}
"#;
        let handle_alias = r#"
import Foundation
func run() throws -> Data {
    let process = Process()
    let pipe = Pipe()
    let handle = pipe.fileHandleForReading
    process.standardOutput = pipe
    try process.run()
    process.waitUntilExit()
    return handle.readDataToEndOfFile()
}
"#;
        for source in [stdout_read, stderr_read_to_end, handle_alias] {
            assert_eq!(found(&[source]), vec![1], "{source}");
        }
    }

    #[test]
    fn processPipeDeadlock_PatternB_TwoPipesSequential_Reports() {
        let two_pipes = r#"
import Foundation
func run() throws -> (Data, Data) {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    let outData = outPipe.fileHandleForReading.readDataToEndOfFile()
    let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    return (outData, errData)
}
"#;
        assert_eq!(found(&[two_pipes]), vec![1]);
    }

    #[test]
    fn processPipeDeadlock_SafePatterns_Allows() {
        let single_pipe_read_before_wait = r#"
import Foundation
func run() throws -> Data {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    try process.run()
    let data = pipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    return data
}
"#;
        let combined_pipe = r#"
import Foundation
func run() throws -> Data {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    process.standardError = pipe
    try process.run()
    let data = pipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    return data
}
"#;
        let readability_handler = r#"
import Foundation
func run() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    outPipe.fileHandleForReading.readabilityHandler = { _ in }
    errPipe.fileHandleForReading.readabilityHandler = { _ in }
    try process.run()
    process.waitUntilExit()
}
"#;
        let readability_handler_one_pipe = r#"
import Foundation
func run() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    errPipe.fileHandleForReading.readabilityHandler = { _ in }
    try process.run()
    _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
}
"#;
        let dispatch_async_drain = r#"
import Foundation
func run() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    DispatchQueue.global().async {
        _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    }
    _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
}
"#;
        let null_device = r#"
import Foundation
func run() throws {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = FileHandle.nullDevice
    process.standardError = nil
    try process.run()
    process.waitUntilExit()
    _ = pipe.fileHandleForReading.readDataToEndOfFile()
}
"#;
        let termination_handler_read = r#"
import Foundation
func run() throws {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    process.terminationHandler = { _ in
        _ = pipe.fileHandleForReading.readDataToEndOfFile()
    }
    try process.run()
    process.waitUntilExit()
}
"#;
        let task_drain = r#"
import Foundation
func run() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    Task {
        _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    }
    _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
}
"#;
        let async_let_drain = r#"
import Foundation
func run() async throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    async let err = errPipe.fileHandleForReading.readDataToEndOfFile()
    _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    _ = await err
    process.waitUntilExit()
}
"#;
        let defer_wait = r#"
import Foundation
func run() throws -> Data {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    try process.run()
    defer { process.waitUntilExit() }
    return pipe.fileHandleForReading.readDataToEndOfFile()
}
"#;
        let sibling_if_else = r#"
import Foundation
func run(flag: Bool) throws {
    if flag {
        let process = Process()
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        process.waitUntilExit()
    } else {
        let process = Process()
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        _ = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
    }
}
"#;
        let sequential_do_blocks = r#"
import Foundation
func run() throws {
    do {
        let process = Process()
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        process.waitUntilExit()
    }
    do {
        let process = Process()
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        _ = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
    }
}
"#;
        let dispatch_work_item_drain = r#"
import Foundation
func run() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    let work = DispatchWorkItem {
        _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    }
    DispatchQueue.global().async(execute: work)
    _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
}
"#;
        let task_init_and_thread_init = r#"
import Foundation
func run() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    Task.init {
        _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    }
    _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
}
func runThread() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    Thread.init {
        _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    }.start()
    _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
}
"#;
        let task_group_unless_cancelled = r#"
import Foundation
func run() async throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    await withTaskGroup(of: Void.self) { group in
        group.addTaskUnlessCancelled {
            _ = errPipe.fileHandleForReading.readDataToEndOfFile()
        }
        _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    }
    process.waitUntilExit()
}
"#;
        for source in [
            single_pipe_read_before_wait,
            combined_pipe,
            readability_handler,
            readability_handler_one_pipe,
            dispatch_async_drain,
            null_device,
            termination_handler_read,
            task_drain,
            async_let_drain,
            defer_wait,
            sibling_if_else,
            sequential_do_blocks,
            dispatch_work_item_drain,
            task_init_and_thread_init,
            task_group_unless_cancelled,
        ] {
            assert_eq!(found(&[source]), vec![0], "{source}");
        }
    }

    #[test]
    fn processPipeDeadlock_ShadowedProcess_Allows() {
        let same_file = r#"
struct Process {
    var standardOutput: Any?
    func run() {}
    func waitUntilExit() {}
}
func run() {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    process.run()
    process.waitUntilExit()
    _ = pipe.fileHandleForReading.readDataToEndOfFile()
}
"#;
        assert_eq!(found(&[same_file]), vec![0]);

        let other_file_def = "struct Process { var standardOutput: Any?; func run() {}; func waitUntilExit() {} }";
        let other_file_use = r#"
func run() {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    process.run()
    process.waitUntilExit()
    _ = pipe.fileHandleForReading.readDataToEndOfFile()
}
"#;
        assert_eq!(found(&[other_file_def, other_file_use]), vec![0, 0]);
    }

    #[test]
    fn processPipeDeadlock_MutuallyExclusiveIfElseBranches_Allows() {
        let if_else = r#"
import Foundation
func run(flag: Bool) throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    if flag {
        _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    } else {
        _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    }
    process.waitUntilExit()
}
"#;
        let switch_cases = r#"
import Foundation
func run(flag: Bool) throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    try process.run()
    switch flag {
    case true:
        _ = outPipe.fileHandleForReading.readDataToEndOfFile()
    case false:
        _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    }
    process.waitUntilExit()
}
"#;
        assert_eq!(found(&[if_else]), vec![0]);
        assert_eq!(found(&[switch_cases]), vec![0]);
    }

    #[test]
    fn processPipeDeadlock_ReadabilityHandlerClearedToNilAfterWait_Allows() {
        let source = r#"
import Foundation
func run() throws {
    let process = Process()
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe
    outPipe.fileHandleForReading.readabilityHandler = { _ in }
    errPipe.fileHandleForReading.readabilityHandler = { _ in }
    try process.run()
    process.waitUntilExit()
    outPipe.fileHandleForReading.readabilityHandler = nil
    errPipe.fileHandleForReading.readabilityHandler = nil
}
"#;
        assert_eq!(found(&[source]), vec![0]);
    }

    #[test]
    fn processPipeDeadlock_ReadabilityHandlerOnlySetToNil_Reports() {
        let source = r#"
import Foundation
func run() throws -> Data {
    let process = Process()
    let pipe = Pipe()
    process.standardOutput = pipe
    pipe.fileHandleForReading.readabilityHandler = nil
    try process.run()
    process.waitUntilExit()
    return pipe.fileHandleForReading.readDataToEndOfFile()
}
"#;
        assert_eq!(found(&[source]), vec![1]);
    }

    #[test]
    fn processPipeDeadlock_WithManyProcessesInOneScope_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("import Foundation\nfunc run() throws {\n");
        for i in 0..300 {
            let _ = writeln!(source, "    let p{i} = Process()");
            let _ = writeln!(source, "    let pipe{i} = Pipe()");
            let _ = writeln!(source, "    p{i}.standardOutput = pipe{i}");
            let _ = writeln!(source, "    try p{i}.run()");
            let _ = writeln!(source, "    _ = pipe{i}.fileHandleForReading.readDataToEndOfFile()");
            let _ = writeln!(source, "    p{i}.waitUntilExit()");
        }
        source.push_str("}\n");
        let start = std::time::Instant::now();
        assert_eq!(found(&[&source]), vec![0]);
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "took {:?}", start.elapsed());
    }

    #[test]
    fn processPipeDeadlock_WithDeeplyNestedUnrelatedCalls_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from(
            "import Foundation\nfunc run() throws -> Data {\n    let process = Process()\n    let pipe = Pipe()\n    process.standardOutput = pipe\n    try process.run()\n    let data = pipe.fileHandleForReading.readDataToEndOfFile()\n    process.waitUntilExit()\n",
        );
        for i in 0..2000 {
            let _ = writeln!(source, "    helper{i}()");
        }
        source.push_str("    return data\n}\n");
        let start = std::time::Instant::now();
        assert_eq!(found(&[&source]), vec![0]);
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "took {:?}", start.elapsed());
    }
}
