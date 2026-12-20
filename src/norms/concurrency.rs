use super::lint::enclosing_decl;
use super::nodes::{accessed_member, bare, code_slice, node_range, node_text, report_use, uses_of};
use super::safety::{enclosing_type, member_of_type, self_member};
use super::strings;
use crate::module::{ClosureEffect, ClosureOwner, Query};
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::project::{Family, Introduced, Version};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::TokenKind;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

pub(super) struct NoUncheckedSendable;

impl Norm for NoUncheckedSendable {
    norm_meta! {
        id: "no-unchecked-sendable",
        group: Concurrency,
        description: "Make a type Sendable for real (isolate it, or guard its state with a Mutex) instead of `@unchecked Sendable`",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for (position, &index) in file.code.iter().enumerate() {
            let token = file.code_token(index);
            if token.kind != TokenKind::Attribute || token.text(&file.text) != "@unchecked" {
                continue;
            }
            let Some(&next) = file.code.get(position + 1) else { continue };
            if file.code_text(next) == "Sendable" {
                let owner =
                    enclosing_decl(file, token.start()).and_then(|decl| decl.name.as_deref()).unwrap_or("the type");
                reporter.report(
                    token.start(),
                    file.code_token(next).end(),
                    format!(
                        "Make `{owner}` `Sendable` by isolating it or guarding its state with a `Mutex`; `@unchecked Sendable` turns off data-race checking."
                    ),
                );
                reporter.unless(Query::DeclaresType("Sendable".to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["final class Store: Sendable {}", "struct Value: Sendable {}"]),
            invalid: strings(&["final class Store: @unchecked Sendable {}", "extension Store: @unchecked Sendable {}"]),
            ..Examples::default()
        }
    }
}

pub(super) struct NoTaskDetached;

impl Norm for NoTaskDetached {
    norm_meta! {
        id: "no-task-detached",
        known_problems: super::nodes::NAME_LOOKUP_PROBLEMS,
        group: Concurrency,
        description: "Prefer a child task or a `@concurrent` function to `Task.detached`",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for found in uses_of(file, "Task.detached", false) {
            let message = "Use a child task or a `@concurrent` function instead of `Task.detached`.";
            report_use(reporter, "Task.detached", found, message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["Task { await run() }", "@concurrent func decode() async {}"]),
            invalid: strings(&["Task.detached { await run() }", "let task = Task.detached(priority: .low) { 1 }"]),
            ..Examples::default()
        }
    }
}

pub(super) struct TaskSleepNanoseconds;

impl Norm for TaskSleepNanoseconds {
    norm_meta! {
        id: "task-sleep-nanoseconds",
        example_target: crate::norm::ExampleTarget { deployed: true, ..crate::norm::ExampleTarget::PLAIN },
        group: Concurrency,
        description: "Use `Task.sleep(for:)` with a `Duration` instead of `Task.sleep(nanoseconds:)`, whose raw count is easy to get wrong, where the deployment targets have `Task.sleep(for:)` (macOS 13, iOS 16, tvOS 16, watchOS 9)",
        references: &["https://developer.apple.com/documentation/swift/task/sleep(for:tolerance:clock:)"],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("nanoseconds") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(crate::syntax::NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(callee) = parts.first() else { continue };
            let callee_text = super::nodes::node_text(file, callee).trim();
            if !matches!(callee_text, "Task.sleep" | "_Concurrency.Task.sleep") {
                continue;
            }
            if callee_text == "Task.sleep" && file.bindings().hides("Task", syntax.nodes[call].start as usize) {
                continue;
            }
            let Some(list) = parts.iter().find(|&c| syntax.kind(c) == crate::syntax::NodeKind::ArgumentList) else {
                continue;
            };
            let args: Vec<usize> = syntax
                .children(list)
                .into_iter()
                .filter(|&c| syntax.kind(c) == crate::syntax::NodeKind::LabeledExpr)
                .collect();
            let Some(&first) = args.first() else { continue };
            let Some(val) = syntax.children(first).last() else { continue };
            let arg_node = syntax.nodes[first];
            let val_node = syntax.nodes[val];
            if arg_node.start == val_node.start {
                continue;
            }
            let label = file.text[arg_node.start as usize..val_node.start as usize]
                .split(':')
                .next()
                .unwrap_or_default()
                .trim();
            if label != "nanoseconds" {
                continue;
            }
            let (start, end) = super::nodes::node_range(file, call);
            reporter.report(
                start,
                end,
                "Use `Task.sleep(for:)` with a `Duration` instead of `Task.sleep(nanoseconds:)`.",
            );
            reporter.unless(Query::NotDeployedFrom(SLEEP_FOR_INTRODUCED));
            if callee_text == "Task.sleep" {
                reporter.unless(Query::DeclaresType("Task".to_string()));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func wait() async throws {\n  try await Task.sleep(for: .seconds(1))\n}",
                "func wait() async throws {\n  try await Task.sleep(for: .milliseconds(250))\n}",
                "struct Task {\n  static func sleep(nanoseconds: UInt64) async {}\n}\nfunc wait() async {\n  await Task.sleep(nanoseconds: 1_000)\n}",
            ]),
            invalid: strings(&[
                "func wait() async throws {\n  try await Task.sleep(nanoseconds: 1_000_000_000)\n}",
                "func wait() async throws {\n  try await _Concurrency.Task.sleep(nanoseconds: 500)\n}",
            ]),
            ..Examples::default()
        }
    }
}

const SLEEP_FOR_INTRODUCED: Introduced =
    Introduced::new(Version::new(13, 0), Version::new(16, 0), Version::new(16, 0), Version::new(9, 0))
        .with_platform(Family::Catalyst, Version::new(16, 0));

pub(super) struct NoDispatchMainAsync;

impl Norm for NoDispatchMainAsync {
    norm_meta! {
        id: "no-dispatch-main-async",
        known_problems: super::nodes::NAME_LOOKUP_PROBLEMS,
        group: Concurrency,
        description: "Hop to the main actor with Swift concurrency instead of `DispatchQueue.main.async`",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for (path, replacement) in [
            ("DispatchQueue.main.async", "Task { @MainActor in ... }"),
            ("DispatchQueue.main.asyncAfter", "Task { @MainActor in try await Task.sleep(for: ...); ... }"),
        ] {
            for found in uses_of(file, path, false) {
                report_use(
                    reporter,
                    path,
                    found,
                    format!(
                        "Use `{replacement}` instead of `{path}`; a `Task` does not keep the main queue's order, so check code that relies on it."
                    ),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "Task { @MainActor in self.reload() }",
                "queue.async { work() }",
                "func f() {\n  var queue = DispatchQueue.main\n  queue = other\n  queue.async { work() }\n}",
                "func f() {\n  var queue = DispatchQueue.main\n  swap(&queue, &other)\n  queue.async { work() }\n}",
                "final class A {\n  var queue = DispatchQueue.main\n  func f() {\n    queue.async { work() }\n  }\n}\nfunc reset(_ a: A) {\n  a.queue = .global()\n}",
                "final class A {\n  public var queue = DispatchQueue.main\n  func f() {\n    queue.async { work() }\n  }\n}",
                "struct A {\n  var queue = DispatchQueue.main\n  func f() {\n    queue.async { work() }\n  }\n}",
                "final class A {\n  private var queue = DispatchQueue.main\n  func reset() {\n    self.queue = .global()\n  }\n  func f() {\n    queue.async { work() }\n  }\n}",
                "func f() {\n  let (queue, other) = pair()\n  queue.async { work(other) }\n}",
                "func f() {\n  var (queue, other) = (DispatchQueue.main, 1)\n  queue = .global()\n  queue.async { work(other) }\n}",
            ]),
            invalid: strings(&[
                "func f() {\n  var queue = DispatchQueue.main\n  queue.async { work() }\n}",
                "func f() {\n  let (queue, other) = (DispatchQueue.main, 1)\n  queue.async { work(other) }\n}",
                "func f() {\n  let (count, (_, queue)) = (1, (2, DispatchQueue.main))\n  queue.async { work(count) }\n}",
                "func f() {\n  let main = DispatchQueue.main\n  let queue = main\n  queue.async { work() }\n}",
                "final class A {\n  private let queue = DispatchQueue.main\n  func f() {\n    self.queue.async { work() }\n  }\n}",
                "final class A {\n  private var queue = DispatchQueue.main\n  func f() {\n    queue.async { work() }\n  }\n}",
                "final class A {\n  var queue = DispatchQueue.main\n  func f() {\n    queue.async { work() }\n  }\n}",
                "struct A {\n  var queue = DispatchQueue.main\n  init() {}\n  func f() {\n    queue.async { work() }\n  }\n}",
                "DispatchQueue.main.async { self.reload() }",
                "DispatchQueue.main.asyncAfter(deadline: .now() + 1) { run() }",
                "let queue = DispatchQueue.main\nqueue.async { self.reload() }",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct NoSemaphoreAsyncBridge;

impl Norm for NoSemaphoreAsyncBridge {
    norm_meta! {
        id: "no-semaphore-async-bridge",
        scan_needs: crate::module::ScanNeeds::CLOSURES.with(crate::module::ScanNeeds::CLOSURE_EFFECTS),
        group: Concurrency,
        description: "Await a `Task`'s result instead of blocking on a `DispatchSemaphore` that the `Task` signals; the semaphore hides the dependency from Swift concurrency's runtime, and the blocked thread can starve the pool the `Task` runs on (a semaphore held in a local, a parameter, a global or a stored property, signalled by a `Task` or task group child that the waiting synchronous function, closure or top-level code starts; test files are left out by default)",
        references: &["https://developer.apple.com/videos/play/wwdc2021/10254/"],
        source: Community,
    }
    fn default_exclude(&self) -> Vec<String> {
        strings(&["**/*Tests.swift", "**/Tests/**", "**/*Tests/**"])
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("DispatchSemaphore") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let scan = Scan::new(file);
        let inside = |node: usize, closure: usize| syntax.ancestors(node).any(|ancestor| ancestor == closure);
        let mut waits: Vec<(usize, usize)> = Vec::new();
        let mut signals: Vec<(usize, usize, usize, usize, Vec<Query>)> = Vec::new();
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(callee) = syntax.children(call).first() else { continue };
            let member = member_name(file, callee);
            if !matches!(member, Some("wait" | "signal")) {
                continue;
            }
            let Some(base) = syntax.children(callee).first() else { continue };
            if member == Some("wait") {
                if !times_out_at_once(file, call) || repeats_in_a_loop(file, call) {
                    waits.push((call, base));
                }
                continue;
            }
            for task in syntax.ancestors(call) {
                if let Some((closure, unless)) = scan.started_task(task)
                    && inside(call, closure)
                {
                    signals.push((call, base, task, closure, unless));
                }
            }
        }
        if waits.is_empty() || signals.is_empty() {
            return Ok(());
        }
        let waits: Vec<(usize, usize, Held)> =
            waits.into_iter().filter_map(|(wait, base)| Some((wait, base, scan.held_of(base, DEPTH)?))).collect();
        let mut waits_of: HashMap<&Held, Vec<usize>> = HashMap::new();
        for (wait, _, held) in &waits {
            waits_of.entry(held).or_default().push(*wait);
        }
        let mut signalled: HashMap<Held, Vec<(Option<usize>, Cond)>> = HashMap::new();
        for (_, base, task, closure, unless) in signals {
            let Some(held) = scan.held_of(base, DEPTH) else { continue };
            let Some(held_waits) = waits_of.get(&held) else { continue };
            if held_waits.iter().any(|&wait| inside(wait, closure)) {
                continue;
            }
            let started = unless.into_iter().fold(Cond::Always, |cond, query| cond.and(Cond::not(query)));
            let scopes = signalled.entry(held).or_default();
            scan.contexts(task, |branch| {
                let cond = started.clone().and(branch.cond);
                if cond.is_never() {
                    return;
                }
                match scopes.iter_mut().find(|(scope, _)| *scope == branch.scope) {
                    Some((_, known)) => *known = known.clone().or(cond),
                    None => scopes.push((branch.scope, cond)),
                }
            });
        }
        if signalled.is_empty() {
            return Ok(());
        }
        let stability = Stability::new(file, waits.iter().map(|(_, base, _)| *base));
        for (wait, base, held) in &waits {
            let Some(scopes) = signalled.get(held) else { continue };
            let mut paired = None::<Cond>;
            scan.contexts(*wait, |branch| {
                if !branch.asynchronous
                    && let Some((_, task)) = scopes.iter().find(|(scope, _)| *scope == branch.scope)
                {
                    let cond = branch.cond.and(task.clone());
                    if cond.is_never() {
                        return;
                    }
                    paired = Some(match paired.take() {
                        Some(other) => other.or(cond),
                        None => cond,
                    });
                }
            });
            let Some(task) = paired else { continue };
            let (Some(kind), Some(stable)) = (scan.semaphore_type(held), stability.of(held)) else { continue };
            let name = match syntax.kind(*base) {
                NodeKind::DeclReferenceExpr => bare(node_text(file, *base).trim()).to_string(),
                _ => spelled(file, *base),
            };
            let (start, end) = node_range(file, *wait);
            reporter.report(
                start,
                end,
                format!(
                    "Do not block on `{name}` for work a `Task` signals; make the caller `async` and await the work, or bridge with `withCheckedContinuation`."
                ),
            );
            for query in kind.into_iter().chain(stable).chain(task.unless()) {
                reporter.unless(query);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func load() -> Int {\n  let semaphore = DispatchSemaphore(value: 0)\n  var result = 0\n  DispatchQueue.global().async {\n    result = compute()\n    semaphore.signal()\n  }\n  semaphore.wait()\n  return result\n}",
                "func load() -> Int {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task { await run() }\n  semaphore.wait()\n  return 1\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  DispatchQueue.global().async {\n    semaphore.wait()\n  }\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  let other = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    other.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  let text = \"semaphore.wait()\"\n  use(text)\n}",
                "struct DispatchSemaphore {\n  func wait() {}\n  func signal() {}\n}\nfunc load() {\n  let semaphore = DispatchSemaphore()\n  Task {\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  struct Task {\n    init(_ work: () -> Void) {}\n  }\n  Task {\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  var semaphore = DispatchSemaphore(value: 0)\n  Task {\n    semaphore.signal()\n  }\n  semaphore = DispatchSemaphore(value: 1)\n  semaphore.wait()\n}",
                "final class Cache {\n  let lock = DispatchSemaphore(value: 1)\n  func update() {\n    lock.wait()\n    lock.signal()\n    Task {\n      lock.wait()\n      await refresh()\n      lock.signal()\n    }\n  }\n}",
                "func load() {\n  Task {\n    let semaphore = DispatchSemaphore(value: 0)\n    Task {\n      semaphore.signal()\n    }\n    semaphore.wait()\n  }\n}",
                "func poll() -> Bool {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await work()\n    semaphore.signal()\n  }\n  return semaphore.wait(timeout: .now()) == .success\n}",
            ]),
            invalid: strings(&[
                "func load() -> Int {\n  let semaphore = DispatchSemaphore(value: 0)\n  var result = 0\n  Task {\n    result = await compute()\n    semaphore.signal()\n  }\n  semaphore.wait()\n  return result\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task.detached {\n    await run()\n    semaphore.signal()\n  }\n  _ = semaphore.wait(timeout: .now() + 5)\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    defer { semaphore.signal() }\n    await run()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task(priority: .high) {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await withTaskGroup(of: Int.self) { group in\n      group.addTask { 1 }\n    }\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let run = {\n    let semaphore = DispatchSemaphore(value: 0)\n    Task {\n      await work()\n      semaphore.signal()\n    }\n    semaphore.wait()\n  }\n  run()\n}",
                "func load() {\n  var semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load(_ semaphore: DispatchSemaphore) {\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "final class Loader {\n  let semaphore = DispatchSemaphore(value: 0)\n  func load() {\n    Task {\n      await run()\n      semaphore.signal()\n    }\n    semaphore.wait()\n  }\n}",
                "let semaphore = DispatchSemaphore(value: 0)\nTask {\n  await run()\n  semaphore.signal()\n}\nsemaphore.wait()",
            ]),
            ..Examples::default()
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Held {
    parameter: Option<usize>,
    path: Vec<usize>,
}

struct Stability<'a> {
    file: &'a SourceFile,
    reassigned: HashSet<usize>,
    written: OnceCell<HashSet<&'a str>>,
}

impl<'a> Stability<'a> {
    #[expect(
        clippy::disallowed_methods,
        reason = "in Swift's grammar an operator that ends in `=` and is not a comparison is an assignment operator"
    )]
    fn new(file: &'a SourceFile, bases: impl Iterator<Item = usize>) -> Self {
        let syntax = &file.syntax;
        let mut names: HashSet<&str> = HashSet::new();
        for base in bases {
            chain_names(file, base, &mut names);
        }
        let mut reassigned = HashSet::new();
        for node in syntax.of_kind(NodeKind::DeclReferenceExpr) {
            let name = bare(node_text(file, node).trim());
            if !names.contains(name) {
                continue;
            }
            let Some(parent) = syntax.parent(node) else { continue };
            let assigned = match syntax.kind(parent) {
                NodeKind::InOutExpr => true,
                NodeKind::SequenceExpr => {
                    let parts = syntax.children(parent);
                    parts.first() == Some(node)
                        && parts.get(1).is_some_and(|operator| {
                            syntax.kind(operator) == NodeKind::AssignmentExpr
                                || (syntax.kind(operator) == NodeKind::BinaryOperatorExpr
                                    && node_text(file, operator).trim().ends_with('=')
                                    && !matches!(
                                        node_text(file, operator).trim(),
                                        "==" | "!=" | "<=" | ">=" | "===" | "!=="
                                    ))
                        })
                }
                _ => false,
            };
            if assigned && let Some(declared) = file.bindings().declared_by(name, syntax.nodes[node].start as usize) {
                reassigned.insert(declared);
            }
        }
        Self { file, reassigned, written: OnceCell::new() }
    }

    fn of(&self, held: &Held) -> Option<Vec<Query>> {
        let file = self.file;
        let mut unless = Vec::new();
        for &declared in &held.path {
            let decl = &file.decls[declared];
            let name = bare(decl.name.as_deref()?);
            if decl.computed {
                return None;
            }
            if decl.kind == DeclKind::Let {
                continue;
            }
            match decl.context {
                Context::CodeBody if !self.reassigned.contains(&declared) => {}
                Context::File if !self.reassigned.contains(&declared) => unless.push(Query::Written(name.to_string())),
                Context::TypeBody => {
                    let written = self.written.get_or_init(|| super::nodes::written_names(file)).contains(name);
                    unless.extend(super::nodes::member_binding_with(file, declared, name, written)?);
                }
                _ => return None,
            }
        }
        Some(unless)
    }
}

fn chain_names<'a>(file: &'a SourceFile, base: usize, names: &mut HashSet<&'a str>) {
    match file.syntax.kind(base) {
        NodeKind::DeclReferenceExpr => {
            names.insert(bare(node_text(file, base).trim()));
        }
        NodeKind::MemberAccessExpr => {
            names.extend(member_name(file, base));
            if let Some(inner) = file.syntax.children(base).first() {
                chain_names(file, inner, names);
            }
        }
        _ => {}
    }
}

pub(super) struct NonisolatedExtension;

impl Norm for NonisolatedExtension {
    norm_meta! {
        id: "nonisolated-extension",
        example_isolation: "MainActor",
        group: Concurrency,
        description: "Repeat `nonisolated` on an extension of a `nonisolated` type declared in the same module, for modules with MainActor default isolation (SE-0466); an extension with a global actor or any other custom attribute is left alone",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        for decl in &file.decls {
            if decl.kind != DeclKind::Extension
                || decl.context == Context::CodeBody
                || decl.has_modifier("nonisolated")
                || decl.attributes.iter().any(|attribute| {
                    !matches!(
                        attribute.name.as_str(),
                        "@available" | "@objc" | "@preconcurrency" | "@_spi" | "@usableFromInline"
                    )
                })
            {
                continue;
            }
            let Some(name) = decl.name.as_deref() else { continue };
            let keyword = &file.tokens[decl.keyword];
            let fix = vec![Edit { start: keyword.start(), end: keyword.start(), text: "nonisolated ".to_string() }];
            reporter.report_with_fix(
                keyword.start(),
                keyword.end(),
                format!("Write `nonisolated extension {name}`; `{name}` is `nonisolated`, and an extension does not inherit that."),
                fix,
            );
            let not_nonisolated =
                Query::Not(Box::new(Query::TypeModifier(name.to_string(), "nonisolated".to_string())));
            reporter.unless(Query::Either(
                Box::new(Query::Either(Box::new(not_nonisolated), Box::new(Query::IsolationUnsettled))),
                Box::new(Query::Not(Box::new(Query::MainActorByDefault))),
            ));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "nonisolated struct Point {}\n\nnonisolated extension Point {\n  func f() {}\n}",
                "struct Point {}\n\nextension Point {\n  func f() {}\n}",
                "func f() {\n  nonisolated struct Local {}\n}\n\nextension Local {}",
                "nonisolated struct Point {}\n\n@MainActor extension Point {\n  func f() {}\n}",
                "nonisolated struct Point {}\n\n@DatabaseActor extension Point {\n  func f() {}\n}",
            ]),
            invalid: strings(&[
                "nonisolated struct Point {}\n\nextension Point {\n  func f() {}\n}",
                "enum Shape {\n  nonisolated struct Point {}\n}\n\nextension Shape.Point {}",
            ]),
            fixed: vec![(
                "nonisolated struct Point {}\n\nextension Point {\n  func f() {}\n}\n".to_string(),
                "nonisolated struct Point {}\n\nnonisolated extension Point {\n  func f() {}\n}\n".to_string(),
            )],
            ..Examples::default()
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "`wait(timeout:)` and `wait(wallTimeout:)` take their deadline after the label"
)]
fn times_out_at_once(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let Some(list) = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    let arguments = syntax.children(list);
    let (Some(argument), 1) = (arguments.first(), arguments.len()) else { return false };
    let written: String = node_text(file, argument).split_whitespace().collect();
    let deadline = written.strip_prefix("timeout:").or_else(|| written.strip_prefix("wallTimeout:"));
    matches!(deadline, Some(".now()" | "DispatchTime.now()" | "DispatchWallTime.now()"))
}

fn repeats_in_a_loop(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let scope = scope_of(file, call);
    syntax
        .ancestors(call)
        .take_while(|&ancestor| Some(ancestor) != scope)
        .any(|ancestor| matches!(syntax.kind(ancestor), NodeKind::WhileStmt | NodeKind::RepeatStmt))
}
pub(super) struct NoDispatchSyncInAsync;

impl Norm for NoDispatchSyncInAsync {
    norm_meta! {
        id: "no-dispatch-sync-in-async",
        scan_needs: crate::module::ScanNeeds::CLOSURES.with(crate::module::ScanNeeds::CLOSURE_EFFECTS),
        group: Concurrency,
        description: "Do not call `DispatchQueue.sync` or `asyncAndWait` in async code: an `async` function, initializer or accessor, an async closure, a `Task` or task group child, async top-level code, or a closure such code runs before the call returns; it blocks a thread of the cooperative pool, which does not grow to cover it (option: report_main_sync_outside_async, also report `DispatchQueue.main.sync` or `asyncAndWait` where code is not async; default false)",
        references: &["https://developer.apple.com/videos/play/wwdc2021/10254/"],
        source: Community,
        options: &[crate::norm::OptionSpec::boolean("report_main_sync_outside_async", false)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("sync") {
            return Ok(());
        }
        let report_main = options.boolean("report_main_sync_outside_async", false);
        let syntax = &file.syntax;
        let main_uses = OnceCell::new();
        let scan = Scan::new(file);
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(callee) = syntax.children(call).first() else { continue };
            let Some(blocking @ ("sync" | "asyncAndWait")) = member_name(file, callee) else { continue };
            let Some(base) = syntax.children(callee).first() else { continue };
            let (mut asynchronous, mut synchronous) = (None::<Cond>, None::<Cond>);
            scan.contexts(call, |branch| {
                let side = if branch.asynchronous { &mut asynchronous } else { &mut synchronous };
                *side = Some(match side.take() {
                    Some(cond) => cond.or(branch.cond),
                    None => branch.cond,
                });
            });
            let synchronous = synchronous.filter(|_| report_main);
            if asynchronous.is_none() && synchronous.is_none() {
                continue;
            }
            let Some(queue) = scan.queue_of(base) else { continue };
            let (start, end) = node_range(file, call);
            if let Some(cond) = asynchronous {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not call `{blocking}` on a `DispatchQueue` in async code; it blocks a thread of the cooperative pool until the queue runs the closure. Isolate the state with an actor, or `await` an async API."
                    ),
                );
                for query in queue.iter().cloned().chain(cond.unless()) {
                    reporter.unless(query);
                }
            }
            if let Some(cond) = synchronous
                && let Some(main) = main_uses
                    .get_or_init(|| main_queue_uses(file))
                    .iter()
                    .find(|found| found.range() == node_range(file, callee))
            {
                reporter.report(
                    start,
                    end,
                    format!(
                        "`DispatchQueue.main.{blocking}` deadlocks when it runs on the main thread; hop with `await MainActor.run {{ ... }}` or `DispatchQueue.main.async` instead."
                    ),
                );
                for query in queue.into_iter().chain(main.unless.iter().cloned()).chain(cond.unless()) {
                    reporter.unless(query);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func read(_ queue: DispatchQueue) -> Int {\n  queue.sync { value }\n}",
                "func read() -> Int {\n  DispatchQueue.main.sync { value }\n}",
                "func read(_ queue: DispatchQueue) async {\n  queue.async { work() }\n}",
                "func read(_ store: Store) async {\n  store.sync { work() }\n}",
                "final class Store {\n  func sync(_ body: () -> Void) {}\n}\nfunc read(_ store: Store) async {\n  store.sync { work() }\n}",
                "func read() async {\n  DispatchQueue.global().async {\n    DispatchQueue.main.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue, _ items: [Int]) async {\n  _ = items.lazy.map { _ in\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue) {\n  Task { await run() }\n  queue.sync { work() }\n}",
                "struct DispatchQueue {\n  func sync(_ body: () -> Void) {}\n}\nfunc read(_ queue: DispatchQueue) async {\n  queue.sync { work() }\n}",
                "func read(_ queue: DispatchQueue) async {\n  let text = \"queue.sync { }\"\n  use(text)\n}",
                "func read(_ queue: DispatchQueue) {\n  func inner() {\n    queue.sync { work() }\n  }\n  Task { inner() }\n}",
                "func read() {\n  let queue = DispatchQueue(label: \"x\")\n  Task {\n    let queue = Other()\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue) {\n  let load = { (work: () async -> Void) in\n    queue.sync { work() }\n  }\n}",
                "struct Scheduler {\n  func addTask(_ body: () -> Void) {}\n}\nfunc read(_ scheduler: Scheduler, _ queue: DispatchQueue) {\n  scheduler.addTask {\n    queue.sync { work() }\n  }\n}",
            ]),
            invalid: strings(&[
                "func read() async {\n  DispatchQueue.main.sync { work() }\n}",
                "func read() async -> Int {\n  DispatchQueue.global().sync { value }\n}",
                "func read() async {\n  DispatchQueue.global(qos: .utility).sync { work() }\n}",
                "func read() async {\n  let queue = DispatchQueue(label: \"x\")\n  queue.sync { work() }\n}",
                "func read(_ queue: DispatchQueue) async throws {\n  try queue.sync { try work() }\n}",
                "func read(_ queue: DispatchQueue) async {\n  queue.sync(execute: { work() })\n}",
                "func read(_ queue: DispatchQueue) async {\n  queue.sync(flags: .barrier) { work() }\n}",
                "func read() async {\n  let queue = DispatchQueue.main\n  queue.sync { work() }\n}",
                "final class Store {\n  private let queue = DispatchQueue(label: \"x\")\n  func read() async {\n    queue.sync { work() }\n  }\n}",
                "final class Store {\n  private let queue = DispatchQueue(label: \"x\")\n  func read() async {\n    self.queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue) {\n  Task {\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue) {\n  Task.detached {\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue) async {\n  await withTaskGroup(of: Void.self) { group in\n    group.addTask {\n      queue.sync { work() }\n    }\n  }\n}",
                "func read(_ queue: DispatchQueue) async {\n  await withTaskGroup(of: Void.self) { group in\n    group.addTaskUnlessCancelled {\n      queue.sync { work() }\n    }\n  }\n}",
                "func read(_ queue: DispatchQueue) {\n  Task { @MainActor in\n    queue.sync { work() }\n  }\n}",
                "struct Store {\n  init(_ queue: DispatchQueue) async {\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue) {\n  let load = { () async in\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue, _ items: [Int]) async {\n  items.forEach { _ in\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue?) async {\n  queue?.sync { work() }\n}",
                "func read() async {\n  Dispatch.DispatchQueue.main.sync { work() }\n}",
                "func read(_ queue: DispatchQueue) async -> Int {\n  queue.asyncAndWait { 1 }\n}",
                "func read(_ queue: DispatchQueue) async {\n  queue.asyncAndWait(flags: .barrier) { work() }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn main_queue_uses(file: &SourceFile) -> Vec<super::nodes::Use> {
    let mut uses: Vec<_> = uses_of(file, "DispatchQueue.main.sync", false).collect();
    #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
    let qualified = file.text.contains("Dispatch.DispatchQueue");
    if qualified {
        uses.extend(uses_of(file, "Dispatch.DispatchQueue.main.sync", false));
    }
    #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
    if file.text.contains("asyncAndWait") {
        uses.extend(uses_of(file, "DispatchQueue.main.asyncAndWait", false));
        if qualified {
            uses.extend(uses_of(file, "Dispatch.DispatchQueue.main.asyncAndWait", false));
        }
    }
    uses
}

pub(super) struct NoBlockingSleepInAsync;

impl Norm for NoBlockingSleepInAsync {
    norm_meta! {
        id: "no-blocking-sleep-in-async",
        scan_needs: crate::module::ScanNeeds::CLOSURES.with(crate::module::ScanNeeds::CLOSURE_EFFECTS),
        group: Concurrency,
        description: "Do not call `sleep`, `usleep`, `nanosleep` or `Thread.sleep` in async code or on `@MainActor`: an `async` function, initializer or accessor, an async closure, a `Task` or task group child, async top-level code, a closure such code runs before the call returns, or a synchronous `@MainActor` function, initializer, accessor, subscript, `isolated deinit`, closure or extension; the call blocks a thread of the cooperative pool (or the main thread) without suspending the task",
        references: &["https://developer.apple.com/videos/play/wwdc2022/110350/"],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("sleep") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let scan = Scan::new(file);
        let main_actor = MainActorIndex::new(file);
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((label, callee_unless)) = blocking_sleep_call(file, &scan, call) else { continue };
            let (mut asynchronous, mut on_main) = (None::<Cond>, None::<Cond>);
            scan.contexts(call, |branch| {
                if branch.asynchronous {
                    asynchronous = Some(match asynchronous.take() {
                        Some(cond) => cond.or(branch.cond),
                        None => branch.cond,
                    });
                } else if let Some(scope) = branch.scope {
                    let iso = main_actor.cond_of_scope(scope);
                    let cond = branch.cond.and(iso);
                    if !cond.is_never() {
                        on_main = Some(match on_main.take() {
                            Some(other) => other.or(cond),
                            None => cond,
                        });
                    }
                }
            });
            let (start, end) = node_range(file, call);
            if let Some(cond) = asynchronous {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not call `{label}` in async code; it blocks a thread of the cooperative pool without suspending the task. Replace it with `try await Task.sleep(for: ...)`."
                    ),
                );
                for query in callee_unless.iter().cloned().chain(cond.unless()) {
                    reporter.unless(query);
                }
            }
            if let Some(cond) = on_main {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not call `{label}` on `@MainActor`; it blocks the main thread. Move the work to an async context and replace it with `try await Task.sleep(for: ...)`."
                    ),
                );
                for query in callee_unless.into_iter().chain(cond.unless()) {
                    reporter.unless(query);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func wait() async throws {\n  try await Task.sleep(for: .seconds(1))\n}",
                "func wait() {\n  sleep(1)\n}",
                "func wait() {\n  usleep(1000)\n}",
                "func wait() {\n  Thread.sleep(forTimeInterval: 1)\n}",
                "func wait() async {\n  obj.sleep(1)\n}",
                "func sleep(_ seconds: UInt32) {}\nfunc wait() async {\n  sleep(1)\n}",
                "func wait() async {\n  DispatchQueue.global().async {\n    sleep(1)\n  }\n}",
                "@MainActor\nfinal class Model {\n  nonisolated func wait() {\n    sleep(1)\n  }\n}",
            ]),
            invalid: strings(&[
                "func wait() async {\n  sleep(1)\n}",
                "func wait() async {\n  usleep(1000)\n}",
                "func wait() async {\n  var ts = timespec(tv_sec: 0, tv_nsec: 1000)\n  nanosleep(&ts, nil)\n}",
                "func wait() async {\n  Darwin.sleep(1)\n}",
                "func wait() async {\n  Thread.sleep(forTimeInterval: 1)\n}",
                "func wait() async {\n  Thread.sleep(until: .distantFuture)\n}",
                "func wait() {\n  Task {\n    usleep(500)\n  }\n}",
                "func wait() {\n  Task.detached {\n    sleep(1)\n  }\n}",
                "@MainActor\nfunc wait() {\n  sleep(1)\n}",
                "@MainActor\nfinal class Model {\n  func wait() {\n    usleep(1000)\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn has_zero_args(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    if parts.iter().skip(1).any(|part| matches!(syntax.kind(part), NodeKind::ClosureExpr | NodeKind::TrailingClosure)) {
        return false;
    }
    let Some(list) = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    !syntax.children(list).into_iter().any(|part| syntax.kind(part) == NodeKind::LabeledExpr)
}

pub(super) struct NoBlockingProcessInAsync;

impl Norm for NoBlockingProcessInAsync {
    norm_meta! {
        id: "no-blocking-process-in-async",
        scan_needs: crate::module::ScanNeeds::CLOSURES.with(crate::module::ScanNeeds::CLOSURE_EFFECTS),
        group: Concurrency,
        description: "Do not call `Process.waitUntilExit()`, `Pipe.fileHandleForReading.readDataToEndOfFile()`, `Pipe.fileHandleForReading.readToEnd()`, `FileHandle.standardInput.readDataToEndOfFile()` or `FileHandle.standardInput.readToEnd()` in async code or on `@MainActor`: an `async` function, initializer or accessor, an async closure, a `Task` or task group child, async top-level code, a closure such code runs before the call returns, or a synchronous `@MainActor` function, initializer, accessor, subscript, `isolated deinit`, closure or extension; the call blocks a thread of the cooperative pool (or the main thread) until the process exits or closes the pipe. Test files are left out by default",
        references: &[
            "https://developer.apple.com/documentation/foundation/process/waituntilexit()",
            "https://developer.apple.com/documentation/foundation/filehandle/readdatatoendoffile()",
            "https://developer.apple.com/documentation/foundation/filehandle/readtoend()",
        ],
        source: Community,
    }
    fn default_exclude(&self) -> Vec<String> {
        strings(&["**/*Tests.swift", "**/Tests/**", "**/*Tests/**"])
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("waitUntilExit")
            && !file.text.contains("readDataToEndOfFile")
            && !file.text.contains("readToEnd")
        {
            return Ok(());
        }
        let syntax = &file.syntax;
        let scan = Scan::new(file);
        let main_actor = MainActorIndex::new(file);
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((label, callee_unless)) = blocking_process_call(file, &scan, call) else { continue };
            let (mut asynchronous, mut on_main) = (None::<Cond>, None::<Cond>);
            scan.contexts(call, |branch| {
                if branch.asynchronous {
                    asynchronous = Some(match asynchronous.take() {
                        Some(cond) => cond.or(branch.cond),
                        None => branch.cond,
                    });
                } else if let Some(scope) = branch.scope {
                    let iso = main_actor.cond_of_scope(scope);
                    let cond = branch.cond.and(iso);
                    if !cond.is_never() {
                        on_main = Some(match on_main.take() {
                            Some(other) => other.or(cond),
                            None => cond,
                        });
                    }
                }
            });
            let (start, end) = node_range(file, call);
            if let Some(cond) = asynchronous {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not call `{label}()` in async code; it blocks a thread of the cooperative pool until the process exits or reaches EOF. Read asynchronously via `readabilityHandler` or `FileHandle.bytes`, and wait via `terminationHandler` or a continuation."
                    ),
                );
                for query in callee_unless.iter().cloned().chain(cond.unless()) {
                    reporter.unless(query);
                }
            }
            if let Some(cond) = on_main {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Do not call `{label}()` on `@MainActor`; it blocks the main thread until the process exits or reaches EOF. Move the work off the main actor or use async I/O (`readabilityHandler`, `terminationHandler`, or `FileHandle.bytes`)."
                    ),
                );
                for query in callee_unless.into_iter().chain(cond.unless()) {
                    reporter.unless(query);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nfunc run() {\n  let process = Process()\n  process.waitUntilExit()\n}",
                "import Foundation\nfunc run() {\n  let pipe = Pipe()\n  _ = pipe.fileHandleForReading.readDataToEndOfFile()\n}",
                "import Foundation\nfunc run(_ process: Process) async {\n  DispatchQueue.global().async {\n    process.waitUntilExit()\n  }\n}",
                "struct Reader {\n  func readToEnd() -> [UInt8] { [] }\n}\nfunc run(_ reader: Reader) async {\n  _ = reader.readToEnd()\n}",
                "struct Process {\n  func waitUntilExit() {}\n}\nfunc run() async {\n  let process = Process()\n  process.waitUntilExit()\n}",
                "import Foundation\nfunc run(url: URL) async throws -> Data? {\n  let handle = try FileHandle(forReadingFrom: url)\n  return try handle.readToEnd()\n}",
                "@MainActor\nfinal class Model {\n  nonisolated func wait(_ process: Process) {\n    process.waitUntilExit()\n  }\n}",
            ]),
            invalid: strings(&[
                "import Foundation\nfunc run() async {\n  let process = Process()\n  process.waitUntilExit()\n}",
                "import Foundation\nfunc run(_ process: Process) async {\n  process.waitUntilExit()\n}",
                "import Foundation\nfunc run() async -> Data {\n  let pipe = Pipe()\n  return pipe.fileHandleForReading.readDataToEndOfFile()\n}",
                "import Foundation\nfunc run(_ pipe: Pipe) async throws -> Data? {\n  try pipe.fileHandleForReading.readToEnd()\n}",
                "import Foundation\nfunc run() async throws -> Data? {\n  try FileHandle.standardInput.readToEnd()\n}",
                "import Foundation\nfunc run(_ process: Process) {\n  Task {\n    process.waitUntilExit()\n  }\n}",
                "import Foundation\nfunc run(_ process: Process) {\n  Task.detached {\n    process.waitUntilExit()\n  }\n}",
                "import Foundation\n@MainActor\nfunc run(_ process: Process) {\n  process.waitUntilExit()\n}",
                "import Foundation\n@MainActor\nfunc run(_ pipe: Pipe) {\n  _ = pipe.fileHandleForReading.readDataToEndOfFile()\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn blocking_process_call(file: &SourceFile, scan: &Scan<'_>, call: usize) -> Option<(String, Vec<Query>)> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    if syntax.kind(callee) != NodeKind::MemberAccessExpr {
        return None;
    }
    let member = member_name(file, callee)?;
    if !matches!(member, "waitUntilExit" | "readDataToEndOfFile" | "readToEnd") || !has_zero_args(file, call) {
        return None;
    }
    let base = syntax.children(callee).first()?;
    match member {
        "waitUntilExit" => {
            let queries = scan.process_of(base, DEPTH)?;
            Some(("Process.waitUntilExit".to_string(), queries))
        }
        "readDataToEndOfFile" | "readToEnd" => {
            let queries = scan.pipe_or_stdin_handle_of(base, DEPTH)?;
            Some((format!("FileHandle.{member}"), queries))
        }
        _ => None,
    }
}

pub(super) struct NoIsolationEscapeHatch;

impl Norm for NoIsolationEscapeHatch {
    norm_meta! {
        id: "no-isolation-escape-hatch",
        on_by_default: false,
        group: Concurrency,
        description: "Disallow Swift concurrency isolation escape hatches: `nonisolated(unsafe)` declarations, `MainActor.assumeIsolated` calls, and `@preconcurrency import` statements (options: check_nonisolated_unsafe, check_assume_isolated, check_preconcurrency_import; all default true)",
        references: &[
            "https://github.com/swiftlang/swift-evolution/blob/main/proposals/0412-strict-concurrency-for-global-variables.md",
            "https://developer.apple.com/documentation/swift/mainactor/assumeisolated(_:file:line:)",
            "https://github.com/swiftlang/swift-evolution/blob/main/proposals/0337-support-incremental-migration-to-concurrency-checking.md",
        ],
        source: Community,
        options: &[
            crate::norm::OptionSpec::boolean("check_nonisolated_unsafe", true),
            crate::norm::OptionSpec::boolean("check_assume_isolated", true),
            crate::norm::OptionSpec::boolean("check_preconcurrency_import", true),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let check_nonisolated_unsafe = options.boolean("check_nonisolated_unsafe", true);
        let check_assume_isolated = options.boolean("check_assume_isolated", true);
        let check_preconcurrency_import = options.boolean("check_preconcurrency_import", true);

        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        let scan_decls = (check_nonisolated_unsafe && file.text.contains("nonisolated"))
            || (check_preconcurrency_import && file.text.contains("@preconcurrency"));
        if scan_decls {
            for decl in &file.decls {
                if check_nonisolated_unsafe && decl.modifiers.iter().any(|modifier| modifier == "nonisolated(unsafe)") {
                    let (start, end) = nonisolated_unsafe_span(file, decl);
                    reporter.report(
                        start,
                        end,
                        "Avoid `nonisolated(unsafe)`; isolate the state with an actor, protect it with a lock/Mutex, or prove `Sendable` conformance instead.",
                    );
                }
                if check_preconcurrency_import
                    && decl.kind == DeclKind::Import
                    && let Some(attr) = decl.attributes.iter().find(|attr| attr.name == "@preconcurrency")
                {
                    let start = file.tokens[attr.first].start();
                    let end = file.tokens[attr.last].end();
                    reporter.report(
                        start,
                        end,
                        "Avoid `@preconcurrency import`; it silences Sendable diagnostics from the imported module. Adopt strict concurrency annotations or remove `@preconcurrency` once the dependency is updated.",
                    );
                }
            }
        }

        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        let scan_assume = check_assume_isolated && file.text.contains("assumeIsolated");
        if scan_assume {
            for path in
                ["MainActor.assumeIsolated", "_Concurrency.MainActor.assumeIsolated", "Swift.MainActor.assumeIsolated"]
            {
                for found in uses_of(file, path, false) {
                    report_use(
                        reporter,
                        path,
                        found,
                        format!(
                            "Avoid `{path}`; it traps at runtime if called off the main actor. Isolate the caller with `@MainActor` or hop asynchronously with `await MainActor.run {{ ... }}`."
                        ),
                    );
                }
            }
        }

        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nnonisolated func helper() -> Int { 1 }",
                "nonisolated(nonsending) func fetch() async -> Int { 1 }",
                "@preconcurrency protocol Legacy {}",
                "func run() async {\n  await MainActor.run { }\n}",
            ]),
            invalid: strings(&[
                "nonisolated(unsafe) var globalCount = 0",
                "func read() -> Int {\n  MainActor.assumeIsolated { 1 }\n}",
                "@preconcurrency import Foundation",
            ]),
            ..Examples::default()
        }
    }
}

fn nonisolated_unsafe_span(file: &SourceFile, decl: &crate::syntax::Decl) -> (usize, usize) {
    let mut non_comments =
        file.tokens.get(decl.first..decl.keyword).unwrap_or(&[]).iter().filter(|token| !token.is_comment());
    while let Some(first) = non_comments.next() {
        if first.text(&file.text) != "nonisolated" {
            continue;
        }
        let mut lookahead = non_comments.clone();
        if let (Some(open), Some(arg), Some(close)) = (lookahead.next(), lookahead.next(), lookahead.next())
            && open.text(&file.text) == "("
            && arg.text(&file.text) == "unsafe"
            && close.text(&file.text) == ")"
        {
            return (first.start(), close.end());
        }
    }
    let keyword = &file.tokens[decl.keyword];
    (keyword.start(), keyword.end())
}

const SLEEP_MODULES: [&str; 6] = ["Darwin", "Foundation", "Dispatch", "Glibc", "Musl", "Android"];

const EXTENSION_INERT_ATTRIBUTES: [&str; 5] = ["@available", "@objc", "@preconcurrency", "@_spi", "@usableFromInline"];

fn sleep_arity(name: &str) -> Option<usize> {
    match name {
        "sleep" | "usleep" => Some(1),
        "nanosleep" => Some(2),
        _ => None,
    }
}

fn has_unlabeled_args(file: &SourceFile, call: usize, expected: usize) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    if parts.iter().skip(1).any(|part| matches!(syntax.kind(part), NodeKind::ClosureExpr | NodeKind::TrailingClosure)) {
        return false;
    }
    let Some(list) = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    let args: Vec<usize> =
        syntax.children(list).into_iter().filter(|&part| syntax.kind(part) == NodeKind::LabeledExpr).collect();
    if args.len() != expected {
        return false;
    }
    args.into_iter().all(|arg| {
        let Some(value) = syntax.children(arg).last() else { return false };
        !matches!(
            code_slice(file, arg),
            [_, colon, ..]
                if file.code_text(*colon) == ":"
                    && file.code_token(*colon).end() <= syntax.nodes[value].start as usize
        )
    })
}

fn has_single_label(file: &SourceFile, call: usize, labels: &[&str]) -> bool {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    if parts.iter().skip(1).any(|part| matches!(syntax.kind(part), NodeKind::ClosureExpr | NodeKind::TrailingClosure)) {
        return false;
    }
    let Some(list) = parts.iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    let args: Vec<usize> =
        syntax.children(list).into_iter().filter(|&part| syntax.kind(part) == NodeKind::LabeledExpr).collect();
    let [arg] = args.as_slice() else { return false };
    let Some(value) = syntax.children(*arg).last() else { return false };
    matches!(
        code_slice(file, *arg),
        [label, colon, ..]
            if file.code_text(*colon) == ":"
                && file.code_token(*colon).end() <= syntax.nodes[value].start as usize
                && labels.contains(&bare(file.code_text(*label)))
    )
}

fn blocking_sleep_call(file: &SourceFile, scan: &Scan<'_>, call: usize) -> Option<(String, Vec<Query>)> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, callee).trim());
            let arity = sleep_arity(name)?;
            if !has_unlabeled_args(file, call, arity) {
                return None;
            }
            let offset = syntax.nodes[callee].start as usize;
            if scan.shadowed(name, offset) {
                return None;
            }
            let mut unless = vec![Query::Global(name.to_string())];
            if let Some(owner) = enclosing_type(file, offset) {
                unless.push(Query::HasMember(super::qualified_name(file, owner), name.to_string()));
            }
            Some((name.to_string(), unless))
        }
        NodeKind::MemberAccessExpr => {
            let member = member_name(file, callee)?;
            let arity = sleep_arity(member)?;
            let base = syntax.children(callee).first()?;
            let module = spelled(file, base);
            if member == "sleep" && matches!(module.as_str(), "Thread" | "Foundation.Thread") {
                if !has_single_label(file, call, &["forTimeInterval", "until"]) {
                    return None;
                }
                let root = if module == "Foundation.Thread" { "Foundation" } else { "Thread" };
                if scan.shadowed(root, syntax.nodes[base].start as usize) {
                    return None;
                }
                return Some((format!("{module}.sleep"), vec![Query::Global(root.to_string())]));
            }
            if !SLEEP_MODULES.contains(&module.as_str()) {
                return None;
            }
            if !has_unlabeled_args(file, call, arity) {
                return None;
            }
            if scan.shadowed(&module, syntax.nodes[base].start as usize) {
                return None;
            }
            Some((format!("{module}.{member}"), vec![Query::Global(module)]))
        }
        _ => None,
    }
}

fn is_main_actor_attribute(name: &str) -> bool {
    matches!(name, "@MainActor" | "@_Concurrency.MainActor" | "@Swift.MainActor")
}

fn decl_has_main_actor(decl: &crate::syntax::Decl) -> bool {
    decl.attributes.iter().any(|attr| is_main_actor_attribute(&attr.name))
}

struct MainActorIndex<'a> {
    file: &'a SourceFile,
    by_start: OnceCell<HashMap<usize, usize>>,
}

impl<'a> MainActorIndex<'a> {
    fn new(file: &'a SourceFile) -> Self {
        Self { file, by_start: OnceCell::new() }
    }

    fn decl_at(&self, node: usize) -> Option<usize> {
        let file = self.file;
        let by_start = self.by_start.get_or_init(|| {
            let mut map = HashMap::with_capacity(file.decls.len());
            for (index, decl) in file.decls.iter().enumerate() {
                map.entry(file.decl_start(decl)).or_insert(index);
            }
            map
        });
        let start = file.syntax.nodes[node].start as usize;
        by_start.get(&start).copied()
    }

    fn cond_of_scope(&self, scope: usize) -> Cond {
        let file = self.file;
        let syntax = &file.syntax;
        match syntax.kind(scope) {
            NodeKind::ClosureExpr => {
                if self.closure_has_main_actor(scope) || self.annotated_main_actor(scope) {
                    Cond::Always
                } else {
                    Cond::Never
                }
            }
            NodeKind::Accessor => {
                if direct_texts(file, scope).any(|text| text == "nonisolated") {
                    return Cond::Never;
                }
                if syntax.children(scope).into_iter().any(|part| {
                    syntax.kind(part) == NodeKind::Attribute && is_main_actor_attribute(node_text(file, part).trim())
                }) {
                    return Cond::Always;
                }
                let Some(owner) = syntax
                    .ancestors(scope)
                    .find(|&ancestor| {
                        matches!(syntax.kind(ancestor), NodeKind::Decl(PortKind::Var | PortKind::Subscript))
                    })
                    .and_then(|node| self.decl_at(node))
                else {
                    return Cond::Never;
                };
                self.cond_of_decl(owner)
            }
            NodeKind::AccessorBlock => {
                let Some(owner) = syntax
                    .ancestors(scope)
                    .find(|&ancestor| {
                        matches!(syntax.kind(ancestor), NodeKind::Decl(PortKind::Var | PortKind::Subscript))
                    })
                    .and_then(|node| self.decl_at(node))
                else {
                    return Cond::Never;
                };
                self.cond_of_decl(owner)
            }
            NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Subscript | PortKind::Deinit) => {
                match self.decl_at(scope) {
                    Some(index) => self.cond_of_decl(index),
                    None => Cond::Never,
                }
            }
            _ => Cond::Never,
        }
    }

    fn closure_has_main_actor(&self, closure: usize) -> bool {
        let file = self.file;
        let syntax = &file.syntax;
        let Some(signature) =
            syntax.children(closure).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureSignature)
        else {
            return false;
        };
        let sig_in = code_slice(file, signature)
            .iter()
            .find(|&&token| file.code_text(token) == "in")
            .map(|&token| file.code_token(token).start());
        syntax.children(signature).into_iter().any(|part| {
            syntax.kind(part) == NodeKind::Attribute
                && sig_in.is_none_or(|limit| (syntax.nodes[part].start as usize) < limit)
                && is_main_actor_attribute(node_text(file, part).trim())
        })
    }

    fn annotated_main_actor(&self, closure: usize) -> bool {
        let file = self.file;
        let syntax = &file.syntax;
        let Some(initializer) = syntax.parent(closure).filter(|&node| syntax.kind(node) == NodeKind::InitializerClause)
        else {
            return false;
        };
        let annotation = syntax
            .parent(initializer)
            .filter(|&node| syntax.kind(node) == NodeKind::PatternBinding)
            .and_then(|binding| {
                syntax.children(binding).into_iter().find(|&part| syntax.kind(part) == NodeKind::TypeAnnotation)
            })
            .and_then(|annotation| syntax.children(annotation).first());
        let Some(mut written) = annotation else { return false };
        loop {
            match syntax.kind(written) {
                NodeKind::TupleType if syntax.children(written).len() == 1 => {
                    let Some(element) = syntax.children(written).first() else { return false };
                    let Some(next) = syntax.children(element).last() else { return false };
                    written = next;
                }
                NodeKind::AttributedType => {
                    let parts = syntax.children(written);
                    let has_main = parts.iter().any(|part| {
                        syntax.kind(part) == NodeKind::Attribute
                            && is_main_actor_attribute(node_text(file, part).trim())
                    });
                    if has_main {
                        return true;
                    }
                    let Some(next) = parts.last() else { return false };
                    written = next;
                }
                _ => return false,
            }
        }
    }

    fn cond_of_decl(&self, index: usize) -> Cond {
        let file = self.file;
        let mut current = Some(index);
        while let Some(id) = current {
            let decl = &file.decls[id];
            if decl.has_modifier("nonisolated") {
                return Cond::Never;
            }
            if decl_has_main_actor(decl) {
                return Cond::Always;
            }
            if decl.kind == DeclKind::Deinit && !decl.has_modifier("isolated") {
                return Cond::Never;
            }
            match (decl.context, decl.parent) {
                (Context::TypeBody, Some(owner)) => {
                    let owner_decl = &file.decls[owner];
                    if owner_decl.has_modifier("nonisolated") {
                        return Cond::Never;
                    }
                    if decl_has_main_actor(owner_decl) {
                        return Cond::Always;
                    }
                    if owner_decl.kind == DeclKind::Extension {
                        if owner_decl
                            .attributes
                            .iter()
                            .any(|attr| !EXTENSION_INERT_ATTRIBUTES.contains(&attr.name.as_str()))
                        {
                            return Cond::Never;
                        }
                        let Some(name) = owner_decl.name.as_deref() else { return Cond::Never };
                        return Cond::atom(Query::MainActorType(name.to_string()));
                    }
                    return Cond::Never;
                }
                (Context::CodeBody, Some(owner)) if decl.kind == DeclKind::Func => {
                    current = Some(owner);
                }
                _ => return Cond::Never,
            }
        }
        Cond::Never
    }
}

const DEPTH: usize = 16;

const MAX_WALK_STEPS: usize = 256;

const TASK_GROUPS: [&str; 4] = ["TaskGroup", "ThrowingTaskGroup", "DiscardingTaskGroup", "ThrowingDiscardingTaskGroup"];

const TASK_GROUP_SCOPES: [&str; 4] =
    ["withTaskGroup", "withThrowingTaskGroup", "withDiscardingTaskGroup", "withThrowingDiscardingTaskGroup"];

const TASK_STARTS: [&str; 5] = ["", ".init", ".detached", ".immediate", ".immediateDetached"];

const ADD_TASK: [&str; 4] =
    ["addTask", "addTaskUnlessCancelled", "addImmediateTask", "addImmediateTaskUnlessCancelled"];

const INLINE_METHODS: [&str; 36] = [
    "forEach",
    "map",
    "flatMap",
    "compactMap",
    "filter",
    "reduce",
    "contains",
    "allSatisfy",
    "first",
    "last",
    "firstIndex",
    "lastIndex",
    "min",
    "max",
    "sorted",
    "sort",
    "drop",
    "prefix",
    "split",
    "removeAll",
    "partition",
    "elementsEqual",
    "starts",
    "lexicographicallyPrecedes",
    "count",
    "mapValues",
    "compactMapValues",
    "merge",
    "merging",
    "withUnsafeBufferPointer",
    "withUnsafeMutableBufferPointer",
    "withUnsafeBytes",
    "withUnsafeMutableBytes",
    "withContiguousStorageIfAvailable",
    "withCString",
    "withUTF8",
];

const INLINE_FUNCTIONS: [&str; 12] = [
    "withExtendedLifetime",
    "withUnsafePointer",
    "withUnsafeMutablePointer",
    "withUnsafeBytes",
    "withUnsafeMutableBytes",
    "withUnsafeTemporaryAllocation",
    "withoutActuallyEscaping",
    "autoreleasepool",
    "withCheckedContinuation",
    "withCheckedThrowingContinuation",
    "withUnsafeContinuation",
    "withUnsafeThrowingContinuation",
];

const EAGER_TRANSFORMS: [&str; 13] = [
    "enumerated",
    "reversed",
    "sorted",
    "shuffled",
    "filter",
    "map",
    "compactMap",
    "flatMap",
    "prefix",
    "suffix",
    "dropFirst",
    "dropLast",
    "split",
];

const STANDARD_SEQUENCES: [&str; 11] = [
    "Array",
    "Dictionary",
    "Set",
    "String",
    "Substring",
    "ArraySlice",
    "ContiguousArray",
    "Range",
    "ClosedRange",
    "Optional",
    "Result",
];

struct Scan<'a> {
    file: &'a SourceFile,
    top_level_awaits: OnceCell<bool>,
    generic_parameters: OnceCell<HashMap<&'a str, Vec<(usize, usize)>>>,
    func_overloads: OnceCell<HashMap<Option<&'a str>, usize>>,
    func_nodes: OnceCell<HashMap<usize, usize>>,
    typealias_nodes: OnceCell<HashMap<usize, usize>>,
}

#[derive(Clone, PartialEq, Eq)]
enum Cond {
    Always,
    Never,
    Atom(Query),
    Not(Box<Cond>),
    All(Vec<Cond>),
    Any(Vec<Cond>),
}

fn balanced_either(items: Vec<Query>) -> Query {
    fn build(slots: &mut [Option<Query>]) -> Query {
        if slots.len() == 1 {
            return slots[0].take().expect("balanced_either leaf is present");
        }
        let mid = slots.len() / 2;
        let (left, right) = slots.split_at_mut(mid);
        Query::Either(Box::new(build(left)), Box::new(build(right)))
    }
    debug_assert!(!items.is_empty());
    let mut slots: Vec<Option<Query>> = items.into_iter().map(Some).collect();
    build(&mut slots)
}

impl Cond {
    fn atom(query: Query) -> Self {
        Self::Atom(query)
    }

    fn not(query: Query) -> Self {
        Self::Not(Box::new(Self::Atom(query)))
    }

    fn is_never(&self) -> bool {
        matches!(self, Self::Never)
    }

    fn negate(self) -> Self {
        match self {
            Self::Always => Self::Never,
            Self::Never => Self::Always,
            Self::Not(inner) => *inner,
            other => Self::Not(Box::new(other)),
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Never, _) | (_, Self::Never) => Self::Never,
            (Self::Always, other) | (other, Self::Always) => other,
            (left, right) => {
                let mut items = Vec::new();
                for part in [left, right] {
                    if !Self::push_all(&mut items, part) {
                        return Self::Never;
                    }
                }
                match items.len() {
                    0 => Self::Always,
                    1 => items.pop().expect("single item"),
                    _ => Self::All(items),
                }
            }
        }
    }

    fn push_all(items: &mut Vec<Self>, item: Self) -> bool {
        match item {
            Self::Always => true,
            Self::Never => false,
            Self::All(sub) => sub.into_iter().all(|inner| Self::push_all(items, inner)),
            other => {
                if items.contains(&other) {
                    return true;
                }
                if items.contains(&other.clone().negate()) {
                    return false;
                }
                items.push(other);
                true
            }
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Always, _) | (_, Self::Always) => Self::Always,
            (Self::Never, other) | (other, Self::Never) => other,
            (left, right) => {
                let mut items = Vec::new();
                for part in [left, right] {
                    if Self::push_any(&mut items, part) {
                        return Self::Always;
                    }
                }
                match items.len() {
                    0 => Self::Never,
                    1 => items.pop().expect("single item"),
                    _ => Self::Any(items),
                }
            }
        }
    }

    fn push_any(items: &mut Vec<Self>, item: Self) -> bool {
        match item {
            Self::Never => false,
            Self::Always => true,
            Self::Any(sub) => sub.into_iter().any(|inner| Self::push_any(items, inner)),
            other => {
                if items.contains(&other) {
                    return false;
                }
                if items.contains(&other.clone().negate()) {
                    return true;
                }
                items.push(other);
                false
            }
        }
    }

    fn into_query(self) -> Query {
        match self {
            Self::Atom(query) => query,
            Self::Not(inner) => match *inner {
                Self::All(items) => balanced_either(items.into_iter().map(|item| item.negate().into_query()).collect()),
                other => Query::Not(Box::new(other.into_query())),
            },
            Self::Any(items) => balanced_either(items.into_iter().map(Self::into_query).collect()),
            Self::All(items) => Query::Not(Box::new(balanced_either(
                items.into_iter().map(|item| item.negate().into_query()).collect(),
            ))),
            Self::Always | Self::Never => unreachable!("Always/Never are handled before into_query"),
        }
    }

    fn unless(self) -> Option<Query> {
        match self {
            Self::Always | Self::Never => None,
            other => Some(other.negate().into_query()),
        }
    }
}

struct Branch {
    scope: Option<usize>,
    asynchronous: bool,
    cond: Cond,
}

enum InlineStatus {
    Inline(Vec<Query>),
    Escaping,
    Unknown,
}

impl<'a> Scan<'a> {
    fn new(file: &'a SourceFile) -> Self {
        Self {
            file,
            top_level_awaits: OnceCell::new(),
            generic_parameters: OnceCell::new(),
            func_overloads: OnceCell::new(),
            func_nodes: OnceCell::new(),
            typealias_nodes: OnceCell::new(),
        }
    }

    fn contexts(&self, node: usize, mut each: impl FnMut(Branch)) {
        self.walk(scope_of(self.file, node), Cond::Always, &mut each);
    }

    fn walk(&self, mut scope: Option<usize>, mut cond: Cond, each: &mut impl FnMut(Branch)) {
        let file = self.file;
        let syntax = &file.syntax;
        let mut steps = 0usize;
        loop {
            if cond.is_never() {
                return;
            }
            let Some(current) = scope else {
                let asynchronous = *self.top_level_awaits.get_or_init(|| top_level_awaits(file));
                each(Branch { scope, asynchronous, cond });
                return;
            };
            let asynchronous = match syntax.kind(current) {
                NodeKind::ClosureExpr => {
                    if let Some(unless) = self.async_closure(current) {
                        let cond = unless.into_iter().fold(cond, |cond, query| cond.and(Cond::not(query)));
                        if !cond.is_never() {
                            each(Branch { scope, asynchronous: true, cond });
                        }
                        return;
                    }
                    match self.runs_inline(current) {
                        InlineStatus::Inline(unless) if unless.is_empty() => {
                            scope = scope_of(file, current);
                            continue;
                        }
                        InlineStatus::Escaping => false,
                        status => {
                            let shadowing = match status {
                                InlineStatus::Inline(unless) => {
                                    Some(unless.into_iter().fold(Cond::Never, |acc, query| acc.or(Cond::atom(query))))
                                }
                                InlineStatus::Unknown => None,
                                InlineStatus::Escaping => unreachable!(),
                            };
                            let elsewhere = self.parameter_elsewhere(current);
                            if steps >= MAX_WALK_STEPS {
                                each(Branch { scope, asynchronous: false, cond });
                                return;
                            }
                            steps += 1;
                            match (shadowing, elsewhere) {
                                (Some(shadow), Some([asynchronous, inline_param])) => {
                                    let shadow_cond = cond.clone().and(shadow.clone());
                                    let not_async = Cond::not(asynchronous.clone());
                                    let async_branch = shadow_cond.clone().and(Cond::atom(asynchronous));
                                    if !async_branch.is_never() {
                                        each(Branch { scope, asynchronous: true, cond: async_branch });
                                    }
                                    let sync_branch =
                                        shadow_cond.and(not_async.clone()).and(Cond::not(inline_param.clone()));
                                    if !sync_branch.is_never() {
                                        each(Branch { scope, asynchronous: false, cond: sync_branch });
                                    }
                                    let step_inline = shadow.negate().or(not_async.and(Cond::atom(inline_param)));
                                    cond = cond.and(step_inline);
                                    scope = scope_of(file, current);
                                    continue;
                                }
                                (Some(shadow), None) => {
                                    let sync_branch = cond.clone().and(shadow.clone());
                                    if !sync_branch.is_never() {
                                        each(Branch { scope, asynchronous: false, cond: sync_branch });
                                    }
                                    cond = cond.and(shadow.negate());
                                    scope = scope_of(file, current);
                                    continue;
                                }
                                (None, Some([asynchronous, inline_param])) => {
                                    let not_async = Cond::not(asynchronous.clone());
                                    let async_branch = cond.clone().and(Cond::atom(asynchronous));
                                    if !async_branch.is_never() {
                                        each(Branch { scope, asynchronous: true, cond: async_branch });
                                    }
                                    let sync_branch =
                                        cond.clone().and(not_async.clone()).and(Cond::not(inline_param.clone()));
                                    if !sync_branch.is_never() {
                                        each(Branch { scope, asynchronous: false, cond: sync_branch });
                                    }
                                    cond = cond.and(not_async).and(Cond::atom(inline_param));
                                    scope = scope_of(file, current);
                                    continue;
                                }
                                (None, None) => false,
                            }
                        }
                    }
                }
                NodeKind::Accessor => direct_texts(file, current).any(|text| text == "async"),
                NodeKind::AccessorBlock | NodeKind::Decl(PortKind::Deinit | PortKind::Subscript) => false,
                NodeKind::Decl(PortKind::Func | PortKind::Init) => function_is_async(file, current),
                _ => return,
            };
            each(Branch { scope, asynchronous, cond });
            return;
        }
    }

    fn held_of(&self, base: usize, depth: usize) -> Option<Held> {
        let file = self.file;
        let depth = depth.checked_sub(1)?;
        let syntax = &file.syntax;
        match syntax.kind(base) {
            NodeKind::DeclReferenceExpr => {
                let name = bare(node_text(file, base).trim());
                let at = syntax.nodes[base].start as usize;
                if let Some(parameter) = file.bindings().parameter_of(name, at) {
                    return Some(Held { parameter: Some(parameter), path: Vec::new() });
                }
                let declared = file.bindings().declared_by(name, at)?;
                file.decls[declared].kind.is_property().then(|| Held { parameter: None, path: vec![declared] })
            }
            NodeKind::MemberAccessExpr => {
                let (declared, value) = self.member_decl(base, depth)?;
                if !file.decls[declared].kind.is_property() {
                    return None;
                }
                let mut held = match value {
                    Some(value) => self.held_of(value, depth)?,
                    None => Held { parameter: None, path: Vec::new() },
                };
                held.path.push(declared);
                Some(held)
            }
            _ => None,
        }
    }

    fn semaphore_type(&self, held: &Held) -> Option<Vec<Query>> {
        let file = self.file;
        let Some(&declared) = held.path.last() else {
            let written = parameter_type(file, held.parameter?)?;
            return self.dispatch_type(written, "DispatchSemaphore", &[""]);
        };
        let decl = &file.decls[declared];
        let bound = super::types::Types::bound_named(file, declared, bare(decl.name.as_deref()?))?;
        if let Some(annotation) = bound.annotation {
            return self.dispatch_type(annotation, "DispatchSemaphore", &[""]);
        }
        let value = bound.value?;
        (file.syntax.kind(value) == NodeKind::FunctionCallExpr).then_some(())?;
        self.dispatch_type(callee_of(file, value)?, "DispatchSemaphore", &["", ".init"])
    }

    fn parameter_elsewhere(&self, closure: usize) -> Option<[Query; 2]> {
        let file = self.file;
        let syntax = &file.syntax;
        let (call, _) = call_of_closure(file, closure)?;
        let callee = callee_of(file, call)?;
        let owner = match syntax.kind(callee) {
            NodeKind::DeclReferenceExpr => ClosureOwner::Bare(
                enclosing_type(file, syntax.nodes[callee].start as usize)
                    .map(|owner| super::qualified_name(file, owner)),
            ),
            NodeKind::MemberAccessExpr => ClosureOwner::Type(self.receiver_owner(syntax.children(callee).first()?)?),
            _ => return None,
        };
        let (function, call) = super::safety::called_with(file, &super::types::Types::of(file), closure)?;
        let query = |effect| Query::ClosureParameter {
            function: function.clone(),
            owner: owner.clone(),
            call: call.clone(),
            effect,
        };
        Some([query(ClosureEffect::Async), query(ClosureEffect::Inline)])
    }

    #[expect(clippy::disallowed_methods, reason = "a type's initializer is its `init` member")]
    fn receiver_owner(&self, receiver: usize) -> Option<String> {
        let file = self.file;
        let syntax = &file.syntax;
        if syntax.kind(receiver) == NodeKind::DeclReferenceExpr
            && matches!(node_text(file, receiver).trim(), "self" | "Self")
        {
            return Some(super::qualified_name(file, enclosing_type(file, syntax.nodes[receiver].start as usize)?));
        }
        let spelling = match self.source_of(receiver, DEPTH)? {
            Source::Written(written) => spelled(file, unwrapped(file, written)),
            Source::Value(value) if syntax.kind(value) == NodeKind::FunctionCallExpr => {
                let name = spelled(file, callee_of(file, value)?);
                name.strip_suffix(".init").map(str::to_string).unwrap_or(name)
            }
            Source::Value(_) => return None,
        };
        let plain = spelling.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_alphanumeric() || character == '_')
        });
        plain.then_some(spelling)
    }

    fn async_closure(&self, closure: usize) -> Option<Vec<Query>> {
        let file = self.file;
        let syntax = &file.syntax;
        let signature =
            syntax.children(closure).into_iter().find(|&part| syntax.kind(part) == NodeKind::ClosureSignature);
        if signature.is_some_and(|signature| effects_async(file, signature)) {
            return Some(Vec::new());
        }
        if let Some((call, argument)) = call_of_closure(file, closure) {
            if let Some((body, unless)) = self.started_task(call)
                && body == closure
            {
                return Some(unless);
            }
            if let Some(unless) = self.group_body(closure).or_else(|| self.cancellation_operation(call, &argument)) {
                return Some(unless);
            }
            let parameter = self.parameter_for(call, closure).and_then(|parameter| parameter_type(file, parameter));
            if parameter.and_then(|written| self.function_type(written)).is_some_and(|function| function.asynchronous) {
                return Some(Vec::new());
            }
        }
        self.annotated_async(closure).then(Vec::new)
    }

    fn annotated_async(&self, closure: usize) -> bool {
        let file = self.file;
        let syntax = &file.syntax;
        let Some(initializer) = syntax.parent(closure).filter(|&node| syntax.kind(node) == NodeKind::InitializerClause)
        else {
            return false;
        };
        let annotation = syntax
            .parent(initializer)
            .filter(|&node| syntax.kind(node) == NodeKind::PatternBinding)
            .and_then(|binding| {
                syntax.children(binding).into_iter().find(|&part| syntax.kind(part) == NodeKind::TypeAnnotation)
            })
            .and_then(|annotation| syntax.children(annotation).first());
        annotation.and_then(|written| self.function_type(written)).is_some_and(|function| function.asynchronous)
    }

    fn cancellation_operation(&self, call: usize, argument: &Argument<'_>) -> Option<Vec<Query>> {
        let operation = match argument {
            Argument::Labeled(label) => *label == "operation",
            Argument::Trailing => !labeled_argument(self.file, call, "operation"),
            _ => false,
        };
        if operation { self.named_function(call, "withTaskCancellationHandler") } else { None }
    }

    #[expect(clippy::disallowed_methods, reason = "`_Concurrency.` qualifies a name with Swift's concurrency module")]
    fn named_function(&self, call: usize, name: &str) -> Option<Vec<Query>> {
        let file = self.file;
        let callee = callee_of(file, call)?;
        let spelled = spelled(file, callee);
        match spelled.strip_prefix("_Concurrency.") {
            Some(rest) => (rest == name).then(Vec::new),
            None => (spelled == name && !self.shadowed(name, file.syntax.nodes[callee].start as usize))
                .then(|| vec![Query::Global(name.to_string())]),
        }
    }

    fn runs_inline(&self, closure: usize) -> InlineStatus {
        let file = self.file;
        let syntax = &file.syntax;
        let Some((call, argument)) = call_of_closure(file, closure) else {
            return InlineStatus::Unknown;
        };
        if matches!(argument, Argument::Invoked) {
            return InlineStatus::Inline(Vec::new());
        }
        let Some(callee) = callee_of(file, call) else {
            return InlineStatus::Unknown;
        };
        let receiver = syntax.children(callee).first();
        if syntax.kind(callee) == NodeKind::MemberAccessExpr
            && member_name(file, callee).is_some_and(|member| INLINE_METHODS.contains(&member))
            && let Some(unless) = receiver.and_then(|receiver| self.standard_receiver(receiver, DEPTH))
        {
            return InlineStatus::Inline(unless);
        }
        if syntax.kind(callee) == NodeKind::DeclReferenceExpr {
            let name = bare(node_text(file, callee).trim());
            if INLINE_FUNCTIONS.contains(&name) && !self.shadowed(name, syntax.nodes[callee].start as usize) {
                return InlineStatus::Inline(vec![Query::Global(name.to_string())]);
            }
        }
        match self
            .parameter_for(call, closure)
            .and_then(|parameter| parameter_type(file, parameter))
            .and_then(|written| self.function_type(written))
        {
            Some(function) if !function.escaping => InlineStatus::Inline(Vec::new()),
            Some(_) => InlineStatus::Escaping,
            None => InlineStatus::Unknown,
        }
    }

    fn standard_receiver(&self, receiver: usize, depth: usize) -> Option<Vec<Query>> {
        let file = self.file;
        let depth = depth.checked_sub(1)?;
        let syntax = &file.syntax;
        let inner = syntax.children(receiver).first();
        match syntax.kind(receiver) {
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
                let inner = inner?;
                match self.source_of(inner, depth)? {
                    Source::Written(written) => self.standard_type(unwrapped(file, written)),
                    Source::Value(value) if value != inner => self.standard_receiver(value, depth),
                    Source::Value(_) => None,
                }
            }
            NodeKind::CollectionExpr | NodeKind::StringLiteralExpr => Some(Vec::new()),
            NodeKind::TupleExpr => (syntax.children(receiver).len() == 1
                && syntax
                    .of_kind_within(NodeKind::BinaryOperatorExpr, receiver)
                    .any(|operator| matches!(node_text(file, operator).trim(), "..<" | "...")))
            .then(Vec::new),
            NodeKind::FunctionCallExpr => {
                let callee = callee_of(file, receiver)?;
                match syntax.kind(callee) {
                    NodeKind::DeclReferenceExpr => {
                        let name = bare(node_text(file, callee).trim());
                        (matches!(name, "zip" | "stride") && !self.shadowed(name, syntax.nodes[callee].start as usize))
                            .then(|| vec![Query::Global(name.to_string())])
                    }
                    NodeKind::MemberAccessExpr => {
                        if !member_name(file, callee).is_some_and(|member| EAGER_TRANSFORMS.contains(&member)) {
                            return None;
                        }
                        self.standard_receiver(syntax.children(callee).first()?, depth)
                    }
                    _ => None,
                }
            }
            NodeKind::MemberAccessExpr
                if member_name(file, receiver)
                    .is_some_and(|member| matches!(member, "indices" | "keys" | "values")) =>
            {
                self.standard_receiver(inner?, depth)
            }
            _ => match self.source_of(receiver, depth)? {
                Source::Written(written) => self.standard_type(written),
                Source::Value(value) if value != receiver => self.standard_receiver(value, depth),
                Source::Value(_) => None,
            },
        }
    }

    fn standard_type(&self, written: usize) -> Option<Vec<Query>> {
        let file = self.file;
        match file.syntax.kind(written) {
            NodeKind::ArrayType
            | NodeKind::DictionaryType
            | NodeKind::OptionalType
            | NodeKind::ImplicitlyUnwrappedOptionalType => Some(Vec::new()),
            NodeKind::IdentifierType => {
                let name = spelled(file, written);
                (STANDARD_SEQUENCES.contains(&name.as_str())
                    && !self.shadowed(&name, file.syntax.nodes[written].start as usize))
                .then(|| vec![Query::Global(name)])
            }
            _ => None,
        }
    }

    fn started_task(&self, call: usize) -> Option<(usize, Vec<Query>)> {
        self.task_body(call).or_else(|| self.added_task(call))
    }

    #[expect(clippy::disallowed_methods, reason = "`_Concurrency.` qualifies a name with Swift's concurrency module")]
    fn task_body(&self, call: usize) -> Option<(usize, Vec<Query>)> {
        let file = self.file;
        let syntax = &file.syntax;
        if syntax.kind(call) != NodeKind::FunctionCallExpr {
            return None;
        }
        let callee = syntax.children(call).first()?;
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !node_text(file, callee).contains("Task") {
            return None;
        }
        let spelled = spelled(file, callee);
        let (qualified, rest) = match spelled.strip_prefix("_Concurrency.") {
            Some(rest) => (true, rest),
            None => (false, spelled.as_str()),
        };
        if !rest.strip_prefix("Task").is_some_and(|start| TASK_STARTS.contains(&start)) {
            return None;
        }
        if !qualified && self.shadowed("Task", syntax.nodes[callee].start as usize) {
            return None;
        }
        let closure = closure_argument(file, call, "operation")?;
        Some((closure, if qualified { Vec::new() } else { vec![Query::Global("Task".to_string())] }))
    }

    fn added_task(&self, call: usize) -> Option<(usize, Vec<Query>)> {
        let file = self.file;
        let syntax = &file.syntax;
        if syntax.kind(call) != NodeKind::FunctionCallExpr {
            return None;
        }
        let callee = syntax.children(call).first()?;
        if !member_name(file, callee).is_some_and(|member| ADD_TASK.contains(&member)) {
            return None;
        }
        let mut base = syntax.children(callee).first()?;
        while syntax.kind(base) == NodeKind::OptionalChainingExpr {
            base = syntax.children(base).first()?;
        }
        let unless = self.task_group(base)?;
        Some((closure_argument(file, call, "operation")?, unless))
    }

    fn task_group(&self, base: usize) -> Option<Vec<Query>> {
        let file = self.file;
        let syntax = &file.syntax;
        if syntax.kind(base) == NodeKind::DeclReferenceExpr
            && let Some(closure) = binding_closure(file, base)
        {
            return self.group_body(closure);
        }
        let Source::Written(written) = self.source_of(base, DEPTH)? else { return None };
        let written = without_specifiers(file, written);
        let spelled = spelled(file, written);
        let group = TASK_GROUPS.iter().find(|&&group| group == spelled)?;
        (!self.shadowed(group, syntax.nodes[written].start as usize)).then(|| vec![Query::Global((*group).to_string())])
    }

    #[expect(clippy::disallowed_methods, reason = "`_Concurrency.` qualifies a name with Swift's concurrency module")]
    fn group_body(&self, closure: usize) -> Option<Vec<Query>> {
        let file = self.file;
        let (call, argument) = call_of_closure(file, closure)?;
        if !matches!(argument, Argument::Trailing | Argument::Labeled("body")) {
            return None;
        }
        let callee = callee_of(file, call)?;
        let spelled = spelled(file, callee);
        match spelled.strip_prefix("_Concurrency.") {
            Some(rest) => TASK_GROUP_SCOPES.contains(&rest).then(Vec::new),
            None => (TASK_GROUP_SCOPES.contains(&spelled.as_str())
                && !self.shadowed(&spelled, file.syntax.nodes[callee].start as usize))
            .then(|| vec![Query::Global(spelled)]),
        }
    }

    fn queue_of(&self, base: usize) -> Option<Vec<Query>> {
        let file = self.file;
        let syntax = &file.syntax;
        match self.source_of(base, DEPTH)? {
            Source::Written(written) => self.dispatch_type(unwrapped(file, written), "DispatchQueue", &[""]),
            Source::Value(value) => match syntax.kind(value) {
                NodeKind::FunctionCallExpr => {
                    self.dispatch_type(callee_of(file, value)?, "DispatchQueue", &["", ".init", ".global"])
                }
                NodeKind::MemberAccessExpr => self.dispatch_type(value, "DispatchQueue", &[".main"]),
                _ => None,
            },
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "`Dispatch.` qualifies a name with the Dispatch module, and a type's members follow its name after `.`"
    )]
    fn dispatch_type(&self, spelling: usize, name: &str, members: &[&str]) -> Option<Vec<Query>> {
        let file = self.file;
        let spelled = spelled(file, spelling);
        let (root, rest) = match spelled.strip_prefix("Dispatch.") {
            Some(qualified) => ("Dispatch", qualified.strip_prefix(name)?),
            None => (name, spelled.strip_prefix(name)?),
        };
        let offset = file.syntax.nodes[spelling].start as usize;
        (members.contains(&rest) && !self.shadowed(root, offset)).then(|| vec![Query::Global(root.to_string())])
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "`Foundation.` qualifies a name with the Foundation module, and a type's members follow its name after `.`"
    )]
    fn foundation_type(&self, spelling: usize, name: &str, members: &[&str]) -> Option<Vec<Query>> {
        let file = self.file;
        let spelled = spelled(file, spelling);
        let (root, rest) = match spelled.strip_prefix("Foundation.") {
            Some(qualified) => ("Foundation", qualified.strip_prefix(name)?),
            None => (name, spelled.strip_prefix(name)?),
        };
        let offset = file.syntax.nodes[spelling].start as usize;
        (members.contains(&rest) && !self.shadowed(root, offset)).then(|| vec![Query::Global(root.to_string())])
    }

    fn process_of(&self, base: usize, depth: usize) -> Option<Vec<Query>> {
        let depth = depth.checked_sub(1)?;
        let syntax = &self.file.syntax;
        match self.source_of(base, depth)? {
            Source::Written(written) => self.foundation_type(unwrapped(self.file, written), "Process", &[""]),
            Source::Value(value) => {
                let ungrouped = super::types::ungroup(self.file, value);
                if ungrouped != value {
                    return self.process_of(ungrouped, depth);
                }
                match syntax.kind(value) {
                    NodeKind::TryExpr => self.process_of(syntax.children(value).last()?, depth),
                    NodeKind::FunctionCallExpr => self.foundation_type(
                        callee_of(self.file, value)?,
                        "Process",
                        &["", ".init", ".run", ".launchedProcess"],
                    ),
                    _ => None,
                }
            }
        }
    }

    fn pipe_of(&self, base: usize, depth: usize) -> Option<Vec<Query>> {
        let depth = depth.checked_sub(1)?;
        let syntax = &self.file.syntax;
        match self.source_of(base, depth)? {
            Source::Written(written) => self.foundation_type(unwrapped(self.file, written), "Pipe", &[""]),
            Source::Value(value) => {
                let ungrouped = super::types::ungroup(self.file, value);
                if ungrouped != value {
                    return self.pipe_of(ungrouped, depth);
                }
                match syntax.kind(value) {
                    NodeKind::TryExpr => self.pipe_of(syntax.children(value).last()?, depth),
                    NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
                        self.pipe_of(syntax.children(value).first()?, depth)
                    }
                    NodeKind::FunctionCallExpr => {
                        self.foundation_type(callee_of(self.file, value)?, "Pipe", &["", ".init"])
                    }
                    _ => None,
                }
            }
        }
    }

    fn pipe_or_stdin_handle_of(&self, base: usize, depth: usize) -> Option<Vec<Query>> {
        let depth = depth.checked_sub(1)?;
        let syntax = &self.file.syntax;
        if let Some(bound) = self.bound_of_expr(base, depth)
            && let Some(annotation) = bound.annotation
            && let Some(queries) = self.foundation_type(unwrapped(self.file, annotation), "FileHandle", &[""])
        {
            let init = bound.value?;
            return self.typed_stdin_or_pipe_handle_of(init, queries, depth);
        }
        let Source::Value(value) = self.source_of(base, depth)? else {
            return None;
        };
        let ungrouped = super::types::ungroup(self.file, value);
        if ungrouped != value {
            return self.pipe_or_stdin_handle_of(ungrouped, depth);
        }
        match syntax.kind(value) {
            NodeKind::TryExpr => self.pipe_or_stdin_handle_of(syntax.children(value).last()?, depth),
            NodeKind::MemberAccessExpr => {
                if let Some(queries) = self.foundation_type(value, "FileHandle", &[".standardInput"]) {
                    return Some(queries);
                }
                if member_name(self.file, value) == Some("fileHandleForReading") {
                    return self.pipe_of(syntax.children(value).first()?, depth);
                }
                None
            }
            _ => None,
        }
    }

    fn typed_stdin_or_pipe_handle_of(&self, value: usize, queries: Vec<Query>, depth: usize) -> Option<Vec<Query>> {
        let depth = depth.checked_sub(1)?;
        let syntax = &self.file.syntax;
        let ungrouped = super::types::ungroup(self.file, value);
        if ungrouped != value {
            return self.typed_stdin_or_pipe_handle_of(ungrouped, queries, depth);
        }
        if syntax.kind(value) == NodeKind::TryExpr {
            return self.typed_stdin_or_pipe_handle_of(syntax.children(value).last()?, queries, depth);
        }
        if syntax.kind(value) == NodeKind::MemberAccessExpr
            && matches!(
                code_slice(self.file, value),
                [dot, member] if self.file.code_text(*dot) == "." && bare(self.file.code_text(*member)) == "standardInput"
            )
        {
            return Some(queries);
        }
        self.pipe_or_stdin_handle_of(value, depth)
    }

    fn bound_of_expr(&self, expr: usize, depth: usize) -> Option<crate::syntax::Bound> {
        let file = self.file;
        let syntax = &file.syntax;
        let declared = match syntax.kind(expr) {
            NodeKind::DeclReferenceExpr => {
                let name = bare(node_text(file, expr).trim());
                let at = syntax.nodes[expr].start as usize;
                file.bindings().declared_by(name, at)?
            }
            NodeKind::MemberAccessExpr => self.member_decl(expr, depth)?.0,
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
                return self.bound_of_expr(syntax.children(expr).first()?, depth);
            }
            _ => return None,
        };
        let decl = &file.decls[declared];
        if !decl.kind.is_property() {
            return None;
        }
        super::types::Types::bound_named(file, declared, bare(decl.name.as_deref()?)).copied()
    }

    fn shadowed(&self, name: &str, offset: usize) -> bool {
        let file = self.file;
        if file.bindings().hides(name, offset) {
            return true;
        }
        let generic_parameters = self.generic_parameters.get_or_init(|| {
            let syntax = &file.syntax;
            let mut by_name: HashMap<&'a str, Vec<(usize, usize)>> = HashMap::new();
            for parameter in syntax.of_kind(NodeKind::GenericParameter) {
                let Some(declared) = code_slice(file, parameter)
                    .iter()
                    .map(|&token| file.code_text(token))
                    .find(|&text| text != "each")
                    .map(bare)
                else {
                    continue;
                };
                if let Some(owner) = syntax.parent(parameter).and_then(|clause| syntax.parent(clause)) {
                    by_name.entry(declared).or_default().push(node_range(file, owner));
                }
            }
            by_name
        });
        generic_parameters
            .get(name)
            .is_some_and(|ranges| ranges.iter().any(|&(start, end)| start <= offset && offset < end))
    }

    fn source_of(&self, expression: usize, depth: usize) -> Option<Source> {
        let file = self.file;
        let depth = depth.checked_sub(1)?;
        let syntax = &file.syntax;
        match syntax.kind(expression) {
            NodeKind::DeclReferenceExpr => {
                let name = bare(node_text(file, expression).trim());
                let at = syntax.nodes[expression].start as usize;
                if let Some(parameter) = file.bindings().parameter_of(name, at) {
                    return parameter_type(file, parameter).map(Source::Written);
                }
                self.declared_source(file.bindings().declared_by(name, at)?, depth)
            }
            NodeKind::MemberAccessExpr => match self.member_decl(expression, depth) {
                Some((declared, _)) => self.declared_source(declared, depth),
                None => Some(Source::Value(expression)),
            },
            NodeKind::FunctionCallExpr => {
                match callee_of(file, expression).and_then(|callee| self.same_file_function(callee)) {
                    Some(function) => self.return_type(function).map(Source::Written),
                    None => Some(Source::Value(expression)),
                }
            }
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
                self.source_of(syntax.children(expression).first()?, depth)
            }
            _ => Some(Source::Value(expression)),
        }
    }

    fn declared_source(&self, declared: usize, depth: usize) -> Option<Source> {
        let file = self.file;
        let decl = &file.decls[declared];
        if !decl.kind.is_property() {
            return None;
        }
        let bound = super::types::Types::bound_named(file, declared, bare(decl.name.as_deref()?))?;
        match bound.annotation {
            Some(annotation) => Some(Source::Written(annotation)),
            None => self.source_of(bound.value?, depth),
        }
    }

    fn member_decl(&self, access: usize, depth: usize) -> Option<(usize, Option<usize>)> {
        let file = self.file;
        let depth = depth.checked_sub(1)?;
        let syntax = &file.syntax;
        if syntax.kind(access) != NodeKind::MemberAccessExpr {
            return None;
        }
        let member = member_name(file, access)?;
        let base = syntax.children(access).first()?;
        let at = syntax.nodes[access].start as usize;
        if syntax.kind(base) == NodeKind::DeclReferenceExpr {
            match node_text(file, base).trim() {
                "self" => return self_member(file, at, member).map(|declared| (declared, None)),
                "Self" => {
                    return member_of_type(file, enclosing_type(file, at)?, member).map(|declared| (declared, None));
                }
                _ => {}
            }
        }
        if let Some(owner) = self.named_type(base, depth) {
            return member_of_type(file, owner, member).map(|declared| (declared, None));
        }
        let owner = self.value_type(base, depth)?;
        member_of_type(file, owner, member).map(|declared| (declared, Some(base)))
    }

    fn named_type(&self, expression: usize, depth: usize) -> Option<usize> {
        let file = self.file;
        let syntax = &file.syntax;
        let declared = match syntax.kind(expression) {
            NodeKind::DeclReferenceExpr => file
                .bindings()
                .declared_by(bare(node_text(file, expression).trim()), syntax.nodes[expression].start as usize)?,
            NodeKind::MemberAccessExpr => self.member_decl(expression, depth)?.0,
            _ => return None,
        };
        file.decls[declared].kind.is_type().then_some(declared)
    }

    #[expect(clippy::disallowed_methods, reason = "a type's initializer is its `init` member")]
    fn value_type(&self, expression: usize, depth: usize) -> Option<usize> {
        let file = self.file;
        let syntax = &file.syntax;
        let (spelling, name) = match self.source_of(expression, depth)? {
            Source::Written(written) => (written, spelled(file, written)),
            Source::Value(value) if syntax.kind(value) == NodeKind::FunctionCallExpr => {
                let callee = callee_of(file, value)?;
                let name = spelled(file, callee);
                (callee, name.strip_suffix(".init").map(str::to_string).unwrap_or(name))
            }
            Source::Value(_) => return None,
        };
        let declared = file.bindings().declared_by(&name, syntax.nodes[spelling].start as usize)?;
        file.decls[declared].kind.is_type().then_some(declared)
    }

    fn same_file_function(&self, callee: usize) -> Option<usize> {
        let file = self.file;
        let syntax = &file.syntax;
        let declared = match syntax.kind(callee) {
            NodeKind::DeclReferenceExpr => {
                let at = syntax.nodes[callee].start as usize;
                let name = bare(node_text(file, callee).trim());
                let declared = file.bindings().declared_by(name, at)?;
                let member_of_enclosing =
                    || enclosing_type(file, at).and_then(|owner| member_of_type(file, owner, name)) == Some(declared);
                (file.decls[declared].context != Context::TypeBody || member_of_enclosing()).then_some(declared)?
            }
            NodeKind::MemberAccessExpr => self.member_decl(callee, DEPTH)?.0,
            _ => return None,
        };
        let decl = &file.decls[declared];
        if decl.kind != DeclKind::Func {
            return None;
        }
        let overloads = self.func_overloads.get_or_init(|| {
            let mut counts: HashMap<Option<&'a str>, usize> = HashMap::new();
            for other in &file.decls {
                if other.kind == DeclKind::Func {
                    *counts.entry(other.name.as_deref()).or_insert(0) += 1;
                }
            }
            counts
        });
        (overloads.get(&decl.name.as_deref()).copied() == Some(1)).then_some(declared)
    }

    fn function_node(&self, function: usize) -> Option<usize> {
        let file = self.file;
        let start = file.decl_start(&file.decls[function]);
        let nodes = self.func_nodes.get_or_init(|| {
            let mut by_start = HashMap::new();
            for node in file.syntax.of_kind(NodeKind::Decl(PortKind::Func)) {
                by_start.entry(file.syntax.nodes[node].start as usize).or_insert(node);
            }
            by_start
        });
        nodes.get(&start).copied()
    }

    fn typealias_rhs(&self, node: usize) -> Option<usize> {
        let file = self.file;
        let syntax = &file.syntax;
        let name = bare(code_slice(file, node).first().map(|&token| file.code_text(token))?);
        let declared = file.bindings().declared_by(name, syntax.nodes[node].start as usize)?;
        if file.decls[declared].kind != DeclKind::Typealias {
            return None;
        }
        let start = file.decl_start(&file.decls[declared]);
        let nodes = self.typealias_nodes.get_or_init(|| {
            let mut by_start = HashMap::new();
            for candidate in syntax.of_kind(NodeKind::Decl(PortKind::Typealias)) {
                by_start.entry(syntax.nodes[candidate].start as usize).or_insert(candidate);
            }
            by_start
        });
        let decl_node = *nodes.get(&start)?;
        syntax.children(decl_node).into_iter().find(|&part| {
            !matches!(
                syntax.kind(part),
                NodeKind::Attribute | NodeKind::GenericParameterClause | NodeKind::GenericWhereClause
            )
        })
    }

    fn signature_part(&self, function: usize, kind: NodeKind) -> Option<usize> {
        let syntax = &self.file.syntax;
        let node = self.function_node(function)?;
        let signature =
            syntax.children(node).into_iter().find(|&part| syntax.kind(part) == NodeKind::FunctionSignature)?;
        syntax.children(signature).into_iter().find(|&part| syntax.kind(part) == kind)
    }

    fn return_type(&self, function: usize) -> Option<usize> {
        self.file.syntax.children(self.signature_part(function, NodeKind::ReturnClause)?).last()
    }

    fn parameter_for(&self, call: usize, target_closure: usize) -> Option<usize> {
        let file = self.file;
        let syntax = &file.syntax;
        let function = self.same_file_function(callee_of(file, call)?)?;
        let clause = self.signature_part(function, NodeKind::ParameterClause)?;
        let mut params = Vec::new();
        for node in syntax.children(clause).into_iter().filter(|&part| syntax.kind(part) == NodeKind::Parameter) {
            let tokens = code_slice(file, node);
            let mut variadic = false;
            for &token in tokens {
                let text = file.code_text(token);
                if text == "=" {
                    break;
                }
                if text == "repeat" {
                    return None;
                }
                if text == "..." {
                    variadic = true;
                }
            }
            let label = direct_texts(file, node).next().map(bare).unwrap_or("_");
            let initializer =
                syntax.children(node).into_iter().find(|&part| syntax.kind(part) == NodeKind::InitializerClause);
            let defaulted = initializer.is_some();
            let accepts_closure = self.parameter_accepts_trailing_closure(node, initializer);
            params.push(ParamInfo { node, label, defaulted, variadic, accepts_closure });
        }

        let mut explicit: Vec<(Option<&str>, bool)> = Vec::new();
        let mut first_trailing: Option<bool> = None;
        let mut extra_trailing: Vec<(&str, bool)> = Vec::new();
        for part in syntax.children(call).into_iter().skip(1) {
            match syntax.kind(part) {
                NodeKind::ArgumentList => {
                    for arg in syntax.children(part) {
                        if syntax.kind(arg) != NodeKind::LabeledExpr {
                            continue;
                        }
                        let value = syntax.children(arg).last();
                        let label = match (code_slice(file, arg), value) {
                            ([label, colon, ..], Some(value))
                                if file.code_text(*colon) == ":"
                                    && file.code_token(*colon).end() <= syntax.nodes[value].start as usize =>
                            {
                                Some(bare(file.code_text(*label)))
                            }
                            _ => None,
                        };
                        explicit.push((label, value == Some(target_closure)));
                    }
                }
                NodeKind::ClosureExpr => {
                    first_trailing = Some(part == target_closure);
                }
                NodeKind::TrailingClosure => {
                    let label = bare(file.code_text(*code_slice(file, part).first()?));
                    let value = syntax.children(part).last();
                    extra_trailing.push((label, value == Some(target_closure)));
                }
                _ => {}
            }
        }

        let Some(first_is_target) = first_trailing else {
            let (cursor, target) = match_explicit(&params, &explicit)?;
            return params[cursor..].iter().all(ParamInfo::optional).then_some(target).flatten();
        };

        if !extra_trailing.is_empty() {
            // SE-0286: multiple trailing closures use Forward Scan only.
            let (cursor, mut target) = match_explicit(&params, &explicit)?;
            let mut first_idx = None;
            for (idx, param) in params.iter().enumerate().skip(cursor) {
                match param.accepts_closure {
                    ClosureAccept::Yes => {
                        first_idx = Some(idx);
                        break;
                    }
                    ClosureAccept::Maybe => return None,
                    ClosureAccept::No => {
                        if !param.optional() {
                            return None;
                        }
                    }
                }
            }
            let first_idx = first_idx?;
            if first_is_target {
                target = Some(params[first_idx].node);
            }
            let mut extra_cursor = first_idx + 1;
            for (label, is_target) in extra_trailing {
                let mut matched = None;
                for (idx, param) in params.iter().enumerate().skip(extra_cursor) {
                    if param.label == label {
                        matched = Some(idx);
                        break;
                    }
                    if !param.optional() {
                        return None;
                    }
                }
                let idx = matched?;
                if is_target {
                    target = Some(params[idx].node);
                }
                extra_cursor = idx + 1;
            }
            return params[extra_cursor..].iter().all(ParamInfo::optional).then_some(target).flatten();
        }

        // SE-0286: single trailing closure tries Forward Scan first and falls back to Backward Scan.
        let mut ambiguous = false;
        let forward = (|| -> Option<(usize, Option<usize>)> {
            let (cursor, mut target) = match_explicit(&params, &explicit)?;
            let mut matched = None;
            for (idx, param) in params.iter().enumerate().skip(cursor) {
                match param.accepts_closure {
                    ClosureAccept::Yes => {
                        matched = Some(idx);
                        break;
                    }
                    ClosureAccept::Maybe => {
                        ambiguous = true;
                        return None;
                    }
                    ClosureAccept::No => {
                        if !param.optional() {
                            return None;
                        }
                    }
                }
            }
            let idx = matched?;
            if !params[idx + 1..].iter().all(ParamInfo::optional) {
                return None;
            }
            if first_is_target {
                target = Some(params[idx].node);
            }
            Some((idx, target))
        })();
        if ambiguous {
            return None;
        }

        let backward = (|| -> Option<(usize, Option<usize>)> {
            for idx in (0..params.len()).rev() {
                match params[idx].accepts_closure {
                    ClosureAccept::Maybe => {
                        ambiguous = true;
                        return None;
                    }
                    ClosureAccept::Yes => {
                        let remaining: Vec<ParamInfo<'_>> =
                            params.iter().enumerate().filter(|&(i, _)| i != idx).map(|(_, &param)| param).collect();
                        if let Some((cursor, mut target)) = match_explicit(&remaining, &explicit)
                            && remaining[cursor..].iter().all(ParamInfo::optional)
                        {
                            if first_is_target {
                                target = Some(params[idx].node);
                            }
                            return Some((idx, target));
                        }
                        return None;
                    }
                    ClosureAccept::No => {
                        if !params[idx].optional() {
                            return None;
                        }
                    }
                }
            }
            None
        })();
        if ambiguous {
            return None;
        }

        match (forward, backward) {
            (Some((f, target)), Some((b, _))) if f == b => target,
            (Some((_, target)), None) | (None, Some((_, target))) => target,
            _ => None,
        }
    }

    fn parameter_accepts_trailing_closure(&self, parameter: usize, initializer: Option<usize>) -> ClosureAccept {
        let file = self.file;
        let syntax = &file.syntax;
        let Some(written) = parameter_type(file, parameter) else {
            return ClosureAccept::No;
        };
        if has_autoclosure(file, parameter) || has_autoclosure(file, written) {
            return ClosureAccept::No;
        }
        if self.function_type(written).is_some() {
            return ClosureAccept::Yes;
        }
        if initializer.is_some_and(|clause| {
            syntax.children(clause).last().is_some_and(|expr| syntax.kind(expr) == NodeKind::ClosureExpr)
        }) {
            return ClosureAccept::Maybe;
        }
        ClosureAccept::No
    }

    fn function_type(&self, written: usize) -> Option<FunctionType> {
        let file = self.file;
        let syntax = &file.syntax;
        let mut node = written;
        let mut escaping = false;
        let mut alias_depth = 8usize;
        loop {
            match syntax.kind(node) {
                NodeKind::AttributedType => {
                    let parts = syntax.children(node);
                    escaping |= parts.iter().any(|part| {
                        syntax.kind(part) == NodeKind::Attribute && node_text(file, part).trim() == "@escaping"
                    });
                    let inner = parts.last()?;
                    let inner_start = syntax.nodes[inner].start as usize;
                    escaping |= code_slice(file, node)
                        .iter()
                        .take_while(|&&token| file.code_token(token).start() < inner_start)
                        .any(|&token| file.code_text(token) == "inout");
                    node = inner;
                }
                NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => {
                    escaping = true;
                    node = syntax.children(node).first()?;
                }
                NodeKind::IdentifierType | NodeKind::MemberType => {
                    if let Some(inner) = optional_generic_inner(file, node) {
                        escaping = true;
                        node = inner;
                    } else if syntax.kind(node) == NodeKind::IdentifierType
                        && let Some(next_depth) = alias_depth.checked_sub(1)
                        && let Some(rhs) = self.typealias_rhs(node)
                    {
                        alias_depth = next_depth;
                        node = rhs;
                    } else {
                        return None;
                    }
                }
                NodeKind::TupleType if syntax.children(node).len() == 1 => {
                    let element = syntax.children(node).first()?;
                    node = syntax.children(element).last()?;
                }
                NodeKind::FunctionType => {
                    let asynchronous =
                        direct_texts(file, node).take_while(|&text| text != "->").any(|text| text == "async");
                    return Some(FunctionType { escaping, asynchronous });
                }
                _ => return None,
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClosureAccept {
    Yes,
    Maybe,
    No,
}

#[derive(Clone, Copy)]
struct ParamInfo<'a> {
    node: usize,
    label: &'a str,
    defaulted: bool,
    variadic: bool,
    accepts_closure: ClosureAccept,
}

impl ParamInfo<'_> {
    fn optional(&self) -> bool {
        self.defaulted || self.variadic
    }
}

fn match_explicit(params: &[ParamInfo<'_>], explicit: &[(Option<&str>, bool)]) -> Option<(usize, Option<usize>)> {
    let mut cursor = 0usize;
    let mut active_variadic = None::<usize>;
    let mut target = None::<usize>;
    for &(arg_label, is_target) in explicit {
        if let Some(label) = arg_label {
            active_variadic = None;
            let mut matched = None;
            for (idx, param) in params.iter().enumerate().skip(cursor) {
                if param.label == label {
                    matched = Some(idx);
                    break;
                }
                if !param.optional() {
                    return None;
                }
            }
            let idx = matched?;
            if is_target {
                target = Some(params[idx].node);
            }
            if params[idx].variadic {
                active_variadic = Some(idx);
            }
            cursor = idx + 1;
        } else {
            if let Some(variadic_idx) = active_variadic {
                if is_target {
                    target = Some(params[variadic_idx].node);
                }
                continue;
            }
            let mut matched = None;
            for (idx, param) in params.iter().enumerate().skip(cursor) {
                if param.label == "_" {
                    matched = Some(idx);
                    break;
                }
                if !param.optional() {
                    return None;
                }
            }
            let idx = matched?;
            if is_target {
                target = Some(params[idx].node);
            }
            if params[idx].variadic {
                active_variadic = Some(idx);
            }
            cursor = idx + 1;
        }
    }
    Some((cursor, target))
}

fn has_autoclosure(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    syntax
        .children(node)
        .into_iter()
        .any(|part| syntax.kind(part) == NodeKind::Attribute && node_text(file, part).trim() == "@autoclosure")
}

fn optional_generic_inner(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let clause =
        syntax.children(node).into_iter().find(|&part| syntax.kind(part) == NodeKind::GenericArgumentClause)?;
    let clause_start = syntax.nodes[clause].start as usize;
    let head: Vec<&str> = code_slice(file, node)
        .iter()
        .take_while(|&&token| file.code_token(token).start() < clause_start)
        .map(|&token| bare(file.code_text(token)))
        .collect();
    if !matches!(head.as_slice(), ["Optional"] | ["Swift", ".", "Optional"]) {
        return None;
    }
    let args = syntax.children(clause);
    (args.len() == 1).then(|| args.first()).flatten()
}

fn scope_of(file: &SourceFile, node: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax.ancestors(node).find(|&ancestor| match syntax.kind(ancestor) {
        NodeKind::ClosureExpr | NodeKind::Accessor => true,
        NodeKind::AccessorBlock => {
            !syntax.children(ancestor).into_iter().any(|part| syntax.kind(part) == NodeKind::Accessor)
        }
        NodeKind::Decl(kind) => !matches!(kind, PortKind::Var | PortKind::Let),
        _ => false,
    })
}

fn top_level_awaits(file: &SourceFile) -> bool {
    let syntax = &file.syntax;
    syntax.of_kind(NodeKind::AwaitExpr).any(|node| scope_of(file, node).is_none())
        || syntax
            .of_kind(NodeKind::ForStmt)
            .any(|node| scope_of(file, node).is_none() && direct_texts(file, node).take(3).any(|text| text == "await"))
        || file
            .decls
            .iter()
            .any(|decl| decl.kind == DeclKind::Let && decl.context == Context::File && decl.has_modifier("async"))
}

fn function_is_async(file: &SourceFile, function: usize) -> bool {
    let syntax = &file.syntax;
    let part =
        |node: usize, kind: NodeKind| syntax.children(node).into_iter().find(|&child| syntax.kind(child) == kind);
    part(function, NodeKind::FunctionSignature)
        .and_then(|signature| part(signature, NodeKind::EffectSpecifiers))
        .is_some_and(|effects| code_slice(file, effects).iter().any(|&token| file.code_text(token) == "async"))
}

fn direct_texts(file: &SourceFile, node: usize) -> impl Iterator<Item = &str> {
    let syntax = &file.syntax;
    let parts: Vec<(usize, usize)> = syntax.children(node).into_iter().map(|part| node_range(file, part)).collect();
    code_slice(file, node)
        .iter()
        .filter(move |&&token| {
            let start = file.code_token(token).start();
            !parts.iter().any(|&(from, to)| from <= start && start < to)
        })
        .map(|&token| file.code_text(token))
}

fn effects_async(file: &SourceFile, signature: usize) -> bool {
    direct_texts(file, signature).take_while(|&text| !matches!(text, "->" | "in")).any(|text| text == "async")
}

enum Argument<'a> {
    Invoked,
    Trailing,
    Labeled(&'a str),
    Positional,
}

fn call_of_closure(file: &SourceFile, closure: usize) -> Option<(usize, Argument<'_>)> {
    let syntax = &file.syntax;
    let parent = syntax.parent(closure)?;
    match syntax.kind(parent) {
        NodeKind::FunctionCallExpr => {
            let invoked = syntax.children(parent).first() == Some(closure);
            Some((parent, if invoked { Argument::Invoked } else { Argument::Trailing }))
        }
        NodeKind::LabeledExpr => {
            let list = syntax.parent(parent).filter(|&list| syntax.kind(list) == NodeKind::ArgumentList)?;
            let call = syntax.parent(list).filter(|&call| syntax.kind(call) == NodeKind::FunctionCallExpr)?;
            let argument = match code_slice(file, parent) {
                [label, colon, ..]
                    if file.code_text(*colon) == ":"
                        && (file.code_token(*colon).start()) < syntax.nodes[closure].start as usize =>
                {
                    Argument::Labeled(bare(file.code_text(*label)))
                }
                _ => Argument::Positional,
            };
            Some((call, argument))
        }
        NodeKind::TrailingClosure => {
            let call = syntax.parent(parent).filter(|&call| syntax.kind(call) == NodeKind::FunctionCallExpr)?;
            let label = code_slice(file, parent).first()?;
            Some((call, Argument::Labeled(bare(file.code_text(*label)))))
        }
        _ => None,
    }
}

fn closure_argument(file: &SourceFile, call: usize, label: &str) -> Option<usize> {
    let syntax = &file.syntax;
    let trailing = syntax.children(call).iter().skip(1).find(|&part| syntax.kind(part) == NodeKind::ClosureExpr);
    trailing.or_else(|| labeled_closure(file, call, label))
}

fn labeled_argument(file: &SourceFile, call: usize, label: &str) -> bool {
    let syntax = &file.syntax;
    let Some(list) = syntax.children(call).iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    syntax
        .children(list)
        .into_iter()
        .any(|argument| code_slice(file, argument).first().map(|&token| file.code_text(token)) == Some(label))
}

fn labeled_closure(file: &SourceFile, call: usize, label: &str) -> Option<usize> {
    let syntax = &file.syntax;
    let list = syntax.children(call).iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    syntax.children(list).into_iter().find_map(|argument| {
        let value = syntax.children(argument).last()?;
        let named = code_slice(file, argument).first().map(|&token| file.code_text(token));
        (syntax.kind(value) == NodeKind::ClosureExpr && named == Some(label)).then_some(value)
    })
}

fn callee_of(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
        return syntax.children(callee).first();
    }
    Some(callee)
}

fn binding_closure(file: &SourceFile, reference: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let text = node_text(file, reference).trim();
    let mut closures = syntax.ancestors(reference).filter(|&node| syntax.kind(node) == NodeKind::ClosureExpr);
    if text == "$0" {
        return closures.next();
    }
    let span = file.bindings().innermost_span(bare(text), syntax.nodes[reference].start as usize)?;
    closures.find(|&closure| node_range(file, closure) == span)
}

fn spelled(file: &SourceFile, node: usize) -> String {
    let mut depth = 0usize;
    let mut previous = ' ';
    let mut text = String::new();
    for character in node_text(file, node).chars() {
        match character {
            '<' => depth += 1,
            '>' if previous != '-' => depth = depth.saturating_sub(1),
            character if depth == 0 && !character.is_whitespace() => text.push(character),
            _ => {}
        }
        previous = character;
    }
    text
}

#[expect(clippy::disallowed_methods, reason = "in Swift's member access the member follows `.`")]
fn member_name(file: &SourceFile, access: usize) -> Option<&str> {
    accessed_member(file, access).or_else(|| {
        let syntax = &file.syntax;
        if syntax.kind(access) != NodeKind::MemberAccessExpr {
            return None;
        }
        let base = syntax.children(access).first()?;
        let tail = file.text[syntax.nodes[base].end as usize..syntax.nodes[access].end as usize].trim_start();
        Some(bare(tail.strip_prefix('.')?.trim()))
    })
}

enum Source {
    Written(usize),
    Value(usize),
}

fn parameter_type(file: &SourceFile, parameter: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax
        .children(parameter)
        .into_iter()
        .find(|&part| !matches!(syntax.kind(part), NodeKind::Attribute | NodeKind::InitializerClause))
}

struct FunctionType {
    escaping: bool,
    asynchronous: bool,
}

fn without_specifiers(file: &SourceFile, written: usize) -> usize {
    let syntax = &file.syntax;
    let mut node = written;
    while syntax.kind(node) == NodeKind::AttributedType {
        let Some(inner) = syntax.children(node).last() else { break };
        node = inner;
    }
    node
}

fn unwrapped(file: &SourceFile, written: usize) -> usize {
    let syntax = &file.syntax;
    let mut node = written;
    loop {
        let inner = match syntax.kind(node) {
            NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => syntax.children(node).first(),
            NodeKind::IdentifierType if spelled(file, node) == "Optional" => syntax
                .children(node)
                .into_iter()
                .find(|&part| syntax.kind(part) == NodeKind::GenericArgumentClause)
                .and_then(|clause| syntax.children(clause).first()),
            _ => None,
        };
        match inner {
            Some(inner) => node = inner,
            None => return node,
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn sync_findings(source: &str) -> usize {
        crate::module::settled(NoDispatchSyncInAsync, &[source])[0].len()
    }

    fn main_option(on: bool) -> Options {
        let values = [("report_main_sync_outside_async".to_string(), toml::Value::Boolean(on))].into_iter().collect();
        Options { values, ..Options::default() }
    }

    fn found_with(options: &Options, source: &str) -> usize {
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(NoDispatchSyncInAsync.id(), crate::norm::Severity::Warning);
        assert_eq!(NoDispatchSyncInAsync.check(&file, options, &mut reporter), Ok(()));
        reporter.findings.len() + reporter.pending.len()
    }

    #[test]
    fn noDispatchSyncInAsync_WithMainSyncInASynchronousFunction_ReportsNothingByDefault() {
        let source = "func f() {\n  DispatchQueue.main.sync { work() }\n}\n";

        assert_eq!(sync_findings(source), 0);
        assert_eq!(found_with(&main_option(false), source), 0);
    }

    #[test]
    fn noDispatchSyncInAsync_WithTheMainOption_ReportsMainSyncOutsideAsyncCode() {
        let source =
            "func f() {\n  DispatchQueue.main.sync { work() }\n  let q = DispatchQueue.main\n  q.sync { work() }\n}\n";

        assert_eq!(found_with(&main_option(true), source), 2);
    }

    #[test]
    fn noDispatchSyncInAsync_WithTheMainOption_LeavesOtherQueuesAlone() {
        let source =
            "func f(_ queue: DispatchQueue) {\n  queue.sync { work() }\n  DispatchQueue.global().sync { work() }\n}\n";

        assert_eq!(found_with(&main_option(true), source), 0);
    }

    #[test]
    fn noDispatchSyncInAsync_WithTheMainOptionInAsyncCode_ReportsTheAsyncMessageOnce() {
        let source = "func f() async {\n  DispatchQueue.main.sync { work() }\n}\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(NoDispatchSyncInAsync.id(), crate::norm::Severity::Warning);
        assert_eq!(NoDispatchSyncInAsync.check(&file, &main_option(true), &mut reporter), Ok(()));

        assert_eq!(reporter.findings.len(), 1);
        assert_eq!(
            reporter.findings[0].message,
            "Do not call `sync` on a `DispatchQueue` in async code; it blocks a thread of the cooperative pool until the queue runs the closure. Isolate the state with an actor, or `await` an async API."
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnOwnDispatchQueueType_ReportsNothing() {
        let source = "struct DispatchQueue {\n  static let main = DispatchQueue()\n  func sync(_ body: () -> Void) {}\n}\nfunc f() async {\n  DispatchQueue.main.sync { work() }\n}\n";

        assert_eq!(sync_findings(source), 0);
    }

    #[test]
    fn noDispatchSyncInAsync_WithASyncInsideTheSyncClosureOfAnotherQueue_ReportsOnlyTheOuterCall() {
        let source =
            "func f(_ a: DispatchQueue, _ b: DispatchQueue) async {\n  a.sync {\n    b.sync { work() }\n  }\n}\n";

        assert_eq!(sync_findings(source), 1);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAConditionalBlock_ReportsTheCallInside() {
        let source = "func f(_ queue: DispatchQueue) async {\n#if DEBUG\n  queue.sync { work() }\n#endif\n}\n";

        assert_eq!(sync_findings(source), 1);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnOptionalQueue_ReportsTheCall() {
        let source = "func f(_ queue: DispatchQueue?) async {\n  queue?.sync { work() }\n}\n";

        assert_eq!(sync_findings(source), 1);
    }

    fn module_of(isolation: Option<&str>, unsettled: bool) -> Vec<Vec<crate::project::Target>> {
        vec![vec![crate::project::Target {
            isolation: isolation.map(str::to_string),
            isolation_unsettled: unsettled,
            ..crate::project::Target::default()
        }]]
    }

    #[test]
    fn nonisolatedExtension_WithADefaultIsolationTheRunCannotSettle_LeavesTheFindingOutAndCountsIt() {
        let source = ["nonisolated struct Point {}\nextension Point {}\n"];
        let found = |modules| crate::module::settled_in(NonisolatedExtension, &source, modules)[0].len();
        let before = crate::sdk::gaps();

        assert_eq!(found(module_of(Some("MainActor"), false)), 1);
        assert_eq!(crate::sdk::gaps(), before);
        assert_eq!(found(module_of(None, false)), 0);
        assert_eq!(crate::sdk::gaps(), before);
        assert_eq!(found(module_of(None, true)), 0);
        assert_eq!(crate::sdk::gaps(), before + 1);
    }

    #[test]
    fn nonisolatedExtension_WithAnUnsettledDefaultAndATypeThatIsNotNonisolated_CountsNothing() {
        let source = ["struct Point {}\nextension Point {}\n"];
        let before = crate::sdk::gaps();

        assert_eq!(crate::module::settled_in(NonisolatedExtension, &source, module_of(None, true))[0].len(), 0);
        assert_eq!(crate::sdk::gaps(), before);
    }

    #[test]
    fn noUncheckedSendable_WithAProtocolTheRunNamesSendable_ReportsOnlyTheStandardOne() {
        let source = "final class Box: @unchecked Sendable {}\n";
        let own = "protocol Sendable {}\n";

        assert_eq!(crate::module::settled(NoUncheckedSendable, &[source])[0].len(), 1);
        assert_eq!(crate::module::settled(NoUncheckedSendable, &[source, own])[0].len(), 0);
    }

    fn bridge(source: &str) -> Vec<String> {
        crate::module::settled(NoSemaphoreAsyncBridge, &[source]).remove(0).into_iter().map(|f| f.message).collect()
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithATaskSignalAndAWait_ReportsTheWaitByName() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert_eq!(
            bridge(source),
            [
                "Do not block on `done` for work a `Task` signals; make the caller `async` and await the work, or bridge with `withCheckedContinuation`."
            ]
        );
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAnAsyncFunction_ReportsNothing() {
        let source = "func f() async {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert!(bridge(source).is_empty());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAnAsyncClosure_ReportsNothing() {
        let source = "let g = { () async in\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert!(bridge(source).is_empty());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheWaitInANestedClosure_ReportsNothing() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  items.forEach { _ in\n    done.wait()\n  }\n}\n";

        assert!(bridge(source).is_empty());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheSignalInANestedClosureOfTheTask_ReportsTheWait() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    items.forEach { _ in\n      done.signal()\n    }\n  }\n  done.wait()\n}\n";

        assert_eq!(bridge(source).len(), 1);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithASignalOutsideTheTask_ReportsNothing() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n  }\n  done.signal()\n  done.wait()\n}\n";

        assert!(bridge(source).is_empty());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheWaitInAConditionalBlock_ReportsTheWait() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n#if DEBUG\n  done.wait()\n#endif\n}\n";

        assert_eq!(bridge(source).len(), 1);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheWaitInACommentOrString_ReportsNothing() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  /* done.wait() */\n  print(\"done.wait()\")\n}\n";

        assert!(bridge(source).is_empty());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithASemaphoreShadowedInsideTheTask_ReportsNothing() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    let done = Other()\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert!(bridge(source).is_empty());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithADifferentTypeNamedLikeASemaphoreWait_ReportsNothing() {
        let source = "func f() {\n  let done = Latch()\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert!(bridge(source).is_empty());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithASecondWait_ReportsEachWait() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n  _ = done.wait(timeout: .now() + 1)\n}\n";

        assert_eq!(bridge(source).len(), 2);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithATestFile_IsLeftOutByDefault() {
        let excluded = crate::glob::compile(&NoSemaphoreAsyncBridge.default_exclude()).unwrap();
        let left_out = |path: &str| excluded.iter().any(|glob| glob.matches(path));

        assert!(left_out("Tests/AppTests/LoaderTests.swift"));
        assert!(left_out("AppTests/LoaderTests.swift"));
        assert!(!left_out("Sources/App/Loader.swift"));
    }

    const SYNC_IN_ASYNC: &str = "Do not call `sync` on a `DispatchQueue` in async code; it blocks a thread of the cooperative pool until the queue runs the closure. Isolate the state with an actor, or `await` an async API.";

    const MAIN_SYNC_DEADLOCK: &str = "`DispatchQueue.main.sync` deadlocks when it runs on the main thread; hop with `await MainActor.run { ... }` or `DispatchQueue.main.async` instead.";

    const BRIDGE_BODY: &str =
        "  let done = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    done.signal()\n  }\n  done.wait()\n";

    type Found = Vec<(usize, usize, String)>;

    fn found_in(findings: Vec<crate::norm::Finding>) -> Found {
        findings.into_iter().map(|finding| (finding.start, finding.end, finding.message)).collect()
    }

    fn sync_in(sources: &[&str]) -> Found {
        found_in(crate::module::settled(NoDispatchSyncInAsync, sources).remove(0))
    }

    fn bridge_in(sources: &[&str]) -> Found {
        found_in(crate::module::settled(NoSemaphoreAsyncBridge, sources).remove(0))
    }

    fn at(source: &str, text: &str, message: &str) -> (usize, usize, String) {
        let starts: Vec<usize> = source.match_indices(text).map(|(start, _)| start).collect();
        assert_eq!(starts.len(), 1, "{text:?} must occur once in {source:?}");
        (starts[0], starts[0] + text.len(), message.to_string())
    }

    fn sync_at(source: &str, text: &str) -> (usize, usize, String) {
        at(source, text, SYNC_IN_ASYNC)
    }

    fn bridge_at(source: &str, name: &str, text: &str) -> (usize, usize, String) {
        let message = format!(
            "Do not block on `{name}` for work a `Task` signals; make the caller `async` and await the work, or bridge with `withCheckedContinuation`."
        );
        at(source, text, &message)
    }

    fn assert_sync_reports_only(sources: &[&str], text: &str) {
        for source in sources {
            assert_eq!(sync_in(&[source]), [sync_at(source, text)], "{source}");
        }
    }

    fn assert_sync_reports_nothing(sources: &[&str]) {
        for source in sources {
            assert_eq!(sync_in(&[source]), Found::new(), "{source}");
        }
    }

    fn assert_bridge_reports_only_the_wait(sources: &[&str]) {
        for source in sources {
            assert_eq!(bridge_in(&[source]), [bridge_at(source, "done", "done.wait()")], "{source}");
        }
    }

    fn assert_bridge_reports_nothing(sources: &[&str]) {
        for source in sources {
            assert_eq!(bridge_in(&[source]), Found::new(), "{source}");
        }
    }

    #[test]
    fn noDispatchSyncInAsync_WithMainSyncInAnAsyncFunction_ReportsTheWholeCallWithTheAsyncMessage() {
        let source = "func f() async {\n  DispatchQueue.main.sync { work() }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "DispatchQueue.main.sync { work() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithGlobalQueues_ReportsEachCall() {
        let source = "func f() async {\n  DispatchQueue.global().sync { a() }\n  DispatchQueue.global(qos: .utility).sync { b() }\n}\n";

        assert_eq!(
            sync_in(&[source]),
            [
                sync_at(source, "DispatchQueue.global().sync { a() }"),
                sync_at(source, "DispatchQueue.global(qos: .utility).sync { b() }"),
            ]
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithQueuesCreatedInPlace_ReportsEachCall() {
        let source = "func f() async {\n  DispatchQueue(label: \"a\").sync { a() }\n  DispatchQueue.init(label: \"b\").sync { b() }\n  DispatchQueue(label: \"c\", attributes: .concurrent).sync { c() }\n}\n";

        assert_eq!(
            sync_in(&[source]),
            [
                sync_at(source, "DispatchQueue(label: \"a\").sync { a() }"),
                sync_at(source, "DispatchQueue.init(label: \"b\").sync { b() }"),
                sync_at(source, "DispatchQueue(label: \"c\", attributes: .concurrent).sync { c() }"),
            ]
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithLocalQueues_ReportsEachCall() {
        let source = "func f() async {\n  let queue = DispatchQueue(label: \"a\")\n  queue.sync { a() }\n  let typed: DispatchQueue = .main\n  typed.sync { b() }\n  var held = DispatchQueue(label: \"c\")\n  held = DispatchQueue(label: \"d\")\n  held.sync { c() }\n}\n";

        assert_eq!(
            sync_in(&[source]),
            [
                sync_at(source, "queue.sync { a() }"),
                sync_at(source, "typed.sync { b() }"),
                sync_at(source, "held.sync { c() }")
            ]
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithQueueParameters_ReportsEachCall() {
        let source = "func f(_ queue: DispatchQueue, on other: DispatchQueue) async {\n  queue.sync { a() }\n  other.sync { b() }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync { a() }"), sync_at(source, "other.sync { b() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAliasesOfTheMainQueue_ReportsEachCall() {
        let source = "func f() async {\n  let main = DispatchQueue.main\n  main.sync { a() }\n  let queue = main\n  queue.sync { b() }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "main.sync { a() }"), sync_at(source, "queue.sync { b() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAQueueProperty_ReportsBothSpellings() {
        let source = "final class Store {\n  private let queue = DispatchQueue(label: \"x\")\n  func read() async {\n    queue.sync { a() }\n    self.queue.sync { b() }\n  }\n}\n";

        assert_eq!(
            sync_in(&[source]),
            [sync_at(source, "queue.sync { a() }"), sync_at(source, "self.queue.sync { b() }")]
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithEveryShapeOfCall_ReportsTheCallWithoutTryOrAssignment() {
        let source = "func f(_ queue: DispatchQueue) async throws -> Int {\n  try queue.sync { try a() }\n  queue.sync(execute: { b() })\n  queue.sync(flags: .barrier) { c() }\n  queue.sync(execute: work)\n  queue.sync {\n    d()\n  }\n  let value = queue.sync { 1 }\n  _ = queue.sync { 2 }\n  return queue.sync { value }\n}\n";

        assert_eq!(
            sync_in(&[source]),
            [
                sync_at(source, "queue.sync { try a() }"),
                sync_at(source, "queue.sync(execute: { b() })"),
                sync_at(source, "queue.sync(flags: .barrier) { c() }"),
                sync_at(source, "queue.sync(execute: work)"),
                sync_at(source, "queue.sync {\n    d()\n  }"),
                sync_at(source, "queue.sync { 1 }"),
                sync_at(source, "queue.sync { 2 }"),
                sync_at(source, "queue.sync { value }"),
            ]
        );
    }

    #[test]
    fn noDispatchSyncInAsync_InEveryShapeOfAsyncFunction_ReportsTheCall() {
        assert_sync_reports_only(
            &[
                "func f(_ q: DispatchQueue) async {\n  q.sync { work() }\n}\n",
                "func f(_ q: DispatchQueue) async throws {\n  q.sync { work() }\n}\n",
                "func f(_ q: DispatchQueue) async -> Int {\n  q.sync { work() }\n}\n",
                "func f(_ q: DispatchQueue) async throws(LoadError) -> Int {\n  q.sync { work() }\n}\n",
                "func f<T>(_ q: DispatchQueue, _ value: T) async where T: Sendable {\n  q.sync { work() }\n}\n",
                "@MainActor func f(_ q: DispatchQueue) async {\n  q.sync { work() }\n}\n",
                "nonisolated func f(_ q: DispatchQueue) async {\n  q.sync { work() }\n}\n",
                "@concurrent func f(_ q: DispatchQueue) async {\n  q.sync { work() }\n}\n",
                "enum E {\n  static func f(_ q: DispatchQueue) async {\n    q.sync { work() }\n  }\n}\n",
                "struct S {\n  mutating func f(_ q: DispatchQueue) async {\n    q.sync { work() }\n  }\n}\n",
                "extension Array {\n  func f(_ q: DispatchQueue) async {\n    q.sync { work() }\n  }\n}\n",
                "struct S {\n  init(_ q: DispatchQueue) async {\n    q.sync { work() }\n  }\n}\n",
                "struct S {\n  init?(_ q: DispatchQueue) async throws {\n    q.sync { work() }\n  }\n}\n",
                "func outer(_ q: DispatchQueue) {\n  func inner() async {\n    q.sync { work() }\n  }\n}\n",
            ],
            "q.sync { work() }",
        );
    }

    #[test]
    fn noDispatchSyncInAsync_InsideStatementsOfAnAsyncFunction_ReportsTheCall() {
        assert_sync_reports_only(
            &[
                "func f(_ q: DispatchQueue) async {\n  if ready {\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  for _ in 0..<2 {\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  while ready {\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  defer {\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async throws {\n  do {\n    q.sync { work() }\n  } catch {\n    throw error\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  switch mode {\n  case .a:\n    q.sync { work() }\n  default:\n    break\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  guard ready else {\n    q.sync { work() }\n    return\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  let value = ready ? q.sync { work() } : 0\n}\n",
            ],
            "q.sync { work() }",
        );
    }

    #[test]
    fn noDispatchSyncInAsync_InAnActor_ReportsOnlyTheAsyncMethod() {
        let source = "actor Store {\n  let queue = DispatchQueue(label: \"x\")\n  func read() async {\n    queue.sync { a() }\n  }\n  func write() {\n    queue.sync { b() }\n  }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync { a() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_InAMainActorType_ReportsOnlyTheAsyncMethod() {
        let source = "@MainActor\nfinal class Model {\n  let queue = DispatchQueue(label: \"x\")\n  func load() async {\n    queue.sync { a() }\n  }\n  func reload() {\n    queue.sync { b() }\n  }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync { a() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_InEveryShapeOfAsyncClosure_ReportsTheCall() {
        for open in [
            "{ () async in",
            "{ () async throws in",
            "{ () async -> Int in",
            "{ (x: Int) async in",
            "{ x async in",
            "{ @MainActor () async in",
            "{ @Sendable () async throws -> Void in",
            "{ [weak self] () async in",
            "{ [q] () async in",
        ] {
            let source =
                format!("func f(_ q: DispatchQueue) {{\n  let run = {open}\n    q.sync {{ work() }}\n  }}\n}}\n");

            assert_eq!(sync_in(&[&source]), [sync_at(&source, "q.sync { work() }")], "{source}");
        }
    }

    #[test]
    fn noDispatchSyncInAsync_InEveryShapeOfTask_ReportsTheCall() {
        for (open, close) in [
            ("Task {", "}"),
            ("Task.detached {", "}"),
            ("Task(priority: .high) {", "}"),
            ("Task.detached(priority: .low) {", "}"),
            ("Task(operation: {", "})"),
            ("Task<Void, Never> {", "}"),
            ("Task { @MainActor in", "}"),
            ("Task { [weak self] in", "}"),
            ("let task = Task {", "}"),
            ("_ = Task {", "}"),
        ] {
            let source = format!("func f(_ q: DispatchQueue) {{\n  {open}\n    q.sync {{ work() }}\n  {close}\n}}\n");

            assert_eq!(sync_in(&[&source]), [sync_at(&source, "q.sync { work() }")], "{source}");
        }
    }

    #[test]
    fn noDispatchSyncInAsync_InEveryShapeOfTaskGroupChild_ReportsTheCall() {
        for (with, add, close) in [
            ("await withTaskGroup(of: Void.self) { group in", "group.addTask {", "}"),
            ("try await withThrowingTaskGroup(of: Void.self) { group in", "group.addTask {", "}"),
            ("await withDiscardingTaskGroup { group in", "group.addTask {", "}"),
            ("try await withThrowingDiscardingTaskGroup { group in", "group.addTask {", "}"),
            ("await withTaskGroup(of: Void.self) { group in", "group.addTaskUnlessCancelled {", "}"),
            ("await withTaskGroup(of: Void.self) { group in", "group.addTask(priority: .high) {", "}"),
            ("await withTaskGroup(of: Void.self) { group in", "group.addTask(operation: {", "})"),
            ("await withTaskGroup(of: Int.self, returning: Void.self) { tasks in", "tasks.addTask {", "}"),
        ] {
            let source = format!(
                "func f(_ q: DispatchQueue) async throws {{\n  {with}\n    {add}\n      q.sync {{ work() }}\n    {close}\n  }}\n}}\n"
            );

            assert_eq!(sync_in(&[&source]), [sync_at(&source, "q.sync { work() }")], "{source}");
        }
    }

    #[test]
    fn noDispatchSyncInAsync_InAChildOfATaskGroupParameter_ReportsTheCall() {
        for group in [
            "inout TaskGroup<Void>",
            "inout ThrowingTaskGroup<Void, any Error>",
            "inout DiscardingTaskGroup",
            "inout ThrowingDiscardingTaskGroup<any Error>",
        ] {
            let source = format!(
                "func spawn(_ group: {group}, _ q: DispatchQueue) {{\n  group.addTask {{\n    q.sync {{ work() }}\n  }}\n}}\n"
            );

            assert_eq!(sync_in(&[&source]), [sync_at(&source, "q.sync { work() }")], "{source}");
        }
    }

    #[test]
    fn noDispatchSyncInAsync_InATaskStartedFromASynchronousClosure_ReportsTheCall() {
        let source = "func f(_ q: DispatchQueue, _ items: [Int]) {\n  items.forEach { _ in\n    Task {\n      q.sync { work() }\n    }\n  }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "q.sync { work() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_InSynchronousCode_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f(_ q: DispatchQueue) {\n  q.sync { work() }\n}\n",
            "func f(_ q: DispatchQueue) throws -> Int {\n  q.sync { work() }\n}\n",
            "func f(_ q: DispatchQueue, _ body: () throws -> Void) rethrows {\n  q.sync { work() }\n}\n",
            "func f(_ q: DispatchQueue, async: Bool) {\n  q.sync { work() }\n}\n",
            "func f(_ q: DispatchQueue, _ work: () async -> Void) {\n  q.sync { run() }\n}\n",
            "func f(_ q: DispatchQueue, _ work: @escaping @Sendable () async throws -> Void) {\n  q.sync { run() }\n}\n",
            "func f(_ q: DispatchQueue) -> () async -> Void {\n  q.sync { run() }\n  return {}\n}\n",
            "struct S {\n  init(_ q: DispatchQueue) {\n    q.sync { work() }\n  }\n}\n",
            "final class C {\n  let q = DispatchQueue(label: \"x\")\n  deinit {\n    q.sync { work() }\n  }\n}\n",
            "struct S {\n  let q = DispatchQueue(label: \"x\")\n  var value: Int {\n    q.sync { 1 }\n  }\n}\n",
            "struct S {\n  let q = DispatchQueue(label: \"x\")\n  subscript(i: Int) -> Int {\n    q.sync { i }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  let run = {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  let run = { () throws -> Int in\n    q.sync { 1 }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  let run = { @Sendable () -> Void in\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  let run = { (x: Int) -> Int in\n    q.sync { x }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_InAnEscapingClosureOrNestedFunctionOfAsyncCode_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f(_ q: DispatchQueue) async {\n  DispatchQueue.global().async {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue, _ other: DispatchQueue) async {\n  other.async(flags: .barrier) {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) async {\n  Thread {\n    q.sync { work() }\n  }.start()\n}\n",
            "func f(_ q: DispatchQueue) async {\n  let run = {\n    q.sync { work() }\n  }\n  later(run)\n}\n",
            "func f(_ q: DispatchQueue) async {\n  func inner() {\n    q.sync { work() }\n  }\n  later(inner)\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_InAClosureThatOnlyLooksLikeATask_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f(_ q: DispatchQueue) {\n  MyTask {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  Tasks.detached {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  Task.sleepThen {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  scheduler.run {\n    q.sync { work() }\n  }\n}\n",
            "struct Task {\n  init(_ body: () -> Void) {}\n}\nfunc f(_ q: DispatchQueue) {\n  Task {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  struct Task {\n    init(_ body: () -> Void) {}\n  }\n  Task {\n    q.sync { work() }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithASyncMethodOfAnotherType_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "final class Store {\n  func sync(_ body: () -> Void) {}\n}\nfunc f(_ store: Store) async {\n  store.sync { work() }\n}\n",
            "func f(_ queue: OperationQueue) async {\n  queue.sync { work() }\n}\n",
            "func f(_ group: DispatchGroup) async {\n  group.sync { work() }\n}\n",
            "func f(_ q: MyDispatchQueue) async {\n  q.sync { work() }\n}\n",
            "func f(_ q: Box<DispatchQueue>) async {\n  q.sync { work() }\n}\n",
            "func f(_ q: [DispatchQueue]) async {\n  q.sync { work() }\n}\n",
            "final class Store {\n  func sync(_ body: () -> Void) {}\n  func f() async {\n    self.sync { work() }\n    sync { work() }\n  }\n}\n",
            "func f() async {\n  sync { work() }\n}\n",
            "func f(_ q: DispatchQueue) async {\n  q.label.sync { work() }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithOtherDispatchQueueMethods_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f(_ q: DispatchQueue) async {\n  q.async { work() }\n  q.asyncAfter(deadline: .now()) { work() }\n  q.async(flags: .barrier) { work() }\n  DispatchQueue.main.async { work() }\n  DispatchQueue.global().async { work() }\n  q.syncAll { work() }\n  q.performSync { work() }\n}\n",
            "func f(_ q: DispatchQueue) async {\n  let run = q.sync\n  use(run)\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnOwnDispatchQueueTypeInTheSameFile_ReportsNothing() {
        let uses = "func f(_ q: DispatchQueue) async {\n  q.sync { a() }\n  DispatchQueue.main.sync { b() }\n  DispatchQueue.global().sync { c() }\n  DispatchQueue(label: \"x\").sync { d() }\n}\n";
        for own in [
            "struct DispatchQueue {\n  static let main = DispatchQueue()\n  static func global() -> DispatchQueue { main }\n  init(label: String = \"\") {}\n  func sync(_ body: () -> Void) {}\n}\n",
            "final class DispatchQueue {\n  static let main = DispatchQueue()\n  static func global() -> DispatchQueue { main }\n  init(label: String = \"\") {}\n  func sync(_ body: () -> Void) {}\n}\n",
            "typealias DispatchQueue = SerialQueue\n",
        ] {
            let source = format!("{own}{uses}");

            assert_eq!(sync_in(&[&source]), Found::new(), "{source}");
        }
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnOwnDispatchQueueTypeInAnotherFile_ReportsNothing() {
        let source = "func f(_ q: DispatchQueue) async {\n  q.sync { a() }\n  DispatchQueue.main.sync { b() }\n  DispatchQueue.global().sync { c() }\n  DispatchQueue(label: \"x\").sync { d() }\n}\n";
        let own = "struct DispatchQueue {\n  static let main = DispatchQueue()\n  static func global() -> DispatchQueue { main }\n  init(label: String = \"\") {}\n  func sync(_ body: () -> Void) {}\n}\n";

        assert_eq!(sync_in(&[source]).len(), 4);
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithALocalOrParameterNamedDispatchQueue_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f() async {\n  let DispatchQueue = FakeQueues()\n  DispatchQueue.main.sync { a() }\n  DispatchQueue.global().sync { b() }\n  DispatchQueue(label: \"x\").sync { c() }\n}\n",
            "func f(DispatchQueue: FakeQueues) async {\n  DispatchQueue.main.sync { a() }\n  DispatchQueue.global().sync { b() }\n}\n",
            "func f() {\n  let run = { (DispatchQueue: FakeQueues) async in\n    DispatchQueue.main.sync { a() }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithALocalShadowingAQueueProperty_ReportsNothing() {
        let source = "final class Store {\n  let queue = DispatchQueue(label: \"x\")\n  func a() async {\n    let queue = Other()\n    queue.sync { a() }\n  }\n  func b(queue: Other) async {\n    queue.sync { b() }\n  }\n  func c(_ others: [Other]) async {\n    for queue in others {\n      queue.sync { c() }\n    }\n  }\n  func d(_ other: Other?) async {\n    if let queue = other {\n      queue.sync { d() }\n    }\n  }\n  func e() {\n    Task {\n      let queue = Other()\n      queue.sync { e() }\n    }\n  }\n}\n";

        assert_eq!(sync_in(&[source]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithALocalQueueBesideAPropertyOfAnotherType_ReportsOnlyTheLocal() {
        let source = "final class Store {\n  let queue = Other()\n  func f() async {\n    let queue = DispatchQueue(label: \"x\")\n    self.queue.sync { a() }\n    queue.sync { b() }\n  }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync { b() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAGenericOrExistentialReceiver_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f<Q: Syncing>(_ q: Q) async {\n  q.sync { work() }\n}\n",
            "func f(_ q: some Syncing) async {\n  q.sync { work() }\n}\n",
            "func f(_ q: any Syncing) async {\n  q.sync { work() }\n}\n",
            "struct Box<Q: Syncing> {\n  let q: Q\n  func f() async {\n    q.sync { work() }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_InConditionalCompilationBlocks_ReportsTheCallsInAsyncCodeOnly() {
        let both =
            "func f(_ q: DispatchQueue) async {\n#if DEBUG\n  q.sync { a() }\n#else\n  q.sync { b() }\n#endif\n}\n";
        let in_task = "func f(_ q: DispatchQueue) {\n  Task {\n#if os(iOS)\n    q.sync { a() }\n#endif\n  }\n}\n";
        let around = "#if DEBUG\nfunc f(_ q: DispatchQueue) async {\n  q.sync { a() }\n}\n#endif\n";
        let in_type = "final class S {\n  let q = DispatchQueue(label: \"x\")\n#if DEBUG\n  func f() async {\n    q.sync { a() }\n  }\n#endif\n}\n";
        let synchronous = "func f(_ q: DispatchQueue) {\n#if DEBUG\n  q.sync { a() }\n#endif\n}\n";

        assert_eq!(sync_in(&[both]), [sync_at(both, "q.sync { a() }"), sync_at(both, "q.sync { b() }")]);
        assert_eq!(sync_in(&[in_task]), [sync_at(in_task, "q.sync { a() }")]);
        assert_eq!(sync_in(&[around]), [sync_at(around, "q.sync { a() }")]);
        assert_eq!(sync_in(&[in_type]), [sync_at(in_type, "q.sync { a() }")]);
        assert_eq!(sync_in(&[synchronous]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithTheCallOnlyInStringsOrComments_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f(_ q: DispatchQueue) async {\n  let a = \"q.sync { work() }\"\n  let b = \"DispatchQueue.main.sync { work() }\"\n  let c = \"\"\"\n    DispatchQueue.global().sync { work() }\n    \"\"\"\n  let d = #\"q.sync { work() }\"#\n  use(a, b, c, d)\n}\n",
            "func f(_ q: DispatchQueue) async {\n  // q.sync { work() }\n  /* DispatchQueue.main.sync { work() } */\n  /// DispatchQueue.global().sync { work() }\n  /* outer /* q.sync { nested() } */ */\n}\n",
            "func f(_ q: DispatchQueue, _ name: String) async {\n  print(\"\\(name): q.sync { work() }\")\n  print(\"DispatchQueue.main.sync { \\(name) }\")\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithTheMainOption_ReportsTheDeadlockMessageOnTheWholeCall() {
        let source = "func f() {\n  DispatchQueue.main.sync { work() }\n}\n";

        let found = crate::module::settled_with(NoDispatchSyncInAsync, &[source], Vec::new(), &main_option(true));

        assert_eq!(
            found_in(found.into_iter().next().unwrap()),
            [at(source, "DispatchQueue.main.sync { work() }", MAIN_SYNC_DEADLOCK)]
        );
    }

    #[test]
    fn noDispatchSyncInAsync_IsEnabledByDefaultAndChecksEveryPath() {
        assert!(!NoDispatchSyncInAsync.pending());
        assert!(NoDispatchSyncInAsync.on_by_default());
        assert!(NoDispatchSyncInAsync.default_exclude().is_empty());
        assert!(!NoSemaphoreAsyncBridge.pending());
        assert!(NoSemaphoreAsyncBridge.on_by_default());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithATaskSignalAndAWait_ReportsTheWaitCallWithTheExactMessage() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert_eq!(bridge_in(&[source]), [bridge_at(source, "done", "done.wait()")]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTimedWaits_ReportsEachWaitCallAlone() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  _ = done.wait(timeout: .now() + 5)\n  if done.wait(wallTimeout: .now() + 1) == .timedOut {\n    return\n  }\n  let result = done.wait(timeout: .distantFuture)\n  use(result)\n}\n";

        assert_eq!(
            bridge_in(&[source]),
            [
                bridge_at(source, "done", "done.wait(timeout: .now() + 5)"),
                bridge_at(source, "done", "done.wait(wallTimeout: .now() + 1)"),
                bridge_at(source, "done", "done.wait(timeout: .distantFuture)"),
            ]
        );
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAnIdentityComparisonOfTheSemaphore_ReportsTheWait() {
        let source = "func f(_ other: DispatchSemaphore) {\n  var done = DispatchSemaphore(value: 0)\n  if done !== other {}\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert_eq!(bridge_in(&[source]), [bridge_at(source, "done", "done.wait()")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithASendableClosureParameterInTheSameFile_AgreesWithAnotherFile() {
        let source = "func f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n";
        let declaration = "func run(_ body: @Sendable () -> Void) {}\n";
        let together = format!("{source}{declaration}");

        assert_eq!(sync_in(&[source, declaration]), [sync_at(source, "q.sync { work() }")]);
        assert_eq!(sync_in(&[&together]), [sync_at(&together, "q.sync { work() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAFunctionReferenceAsTheOperation_LeavesTheTrailingClosureAlone() {
        let sync = "func read(_ queue: DispatchQueue, _ work: () async -> Void) {\n  withTaskCancellationHandler(operation: work) {\n    queue.sync { cleanup() }\n  }\n}\n";
        let literal = "func read(_ queue: DispatchQueue) {\n  withTaskCancellationHandler {\n    queue.sync { work() }\n  } onCancel: {}\n}\n";

        assert_eq!(sync_in(&[sync]), Found::new());
        assert_eq!(sync_in(&[literal]), [sync_at(literal, "queue.sync { work() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAsyncAndWait_ReportsTheCallByItsName() {
        let message = SYNC_IN_ASYNC.replace("`sync`", "`asyncAndWait`");

        for (statement, reported) in [
            ("queue.asyncAndWait { 1 }", "queue.asyncAndWait { 1 }"),
            ("queue.asyncAndWait(execute: { 1 })", "queue.asyncAndWait(execute: { 1 })"),
            ("queue.asyncAndWait(flags: .barrier) { 1 }", "queue.asyncAndWait(flags: .barrier) { 1 }"),
            ("try queue.asyncAndWait { try work() }", "queue.asyncAndWait { try work() }"),
        ] {
            let source = format!("func read(_ queue: DispatchQueue) async -> Int {{\n  {statement}\n}}\n");

            assert_eq!(sync_in(&[&source]), [at(&source, reported, &message)], "{statement}");
        }
        let task = "func read(_ queue: DispatchQueue) {\n  Task {\n    queue.asyncAndWait { work() }\n  }\n}\n";
        assert_eq!(sync_in(&[task]), [at(task, "queue.asyncAndWait { work() }", &message)]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAsyncAndWaitOutsideAsyncCodeOrOnAnotherType_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func read(_ queue: DispatchQueue) -> Int {\n  queue.asyncAndWait { 1 }\n}\n",
            "func read() async {\n  store.asyncAndWait { work() }\n}\n",
            "final class Store {\n  func asyncAndWait(_ body: () -> Void) {}\n}\nfunc read(_ store: Store) async {\n  store.asyncAndWait { work() }\n}\n",
        ]);
        assert_eq!(
            found_with(
                &main_option(true),
                "func read(_ queue: DispatchQueue) {\n  DispatchQueue.main.asyncAndWait { work() }\n}\n"
            ),
            1
        );
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAWaitThatTimesOutAtOnce_ReportsOnlyTheWaitsThatBlock() {
        for polling in [
            "semaphore.wait(timeout: .now())",
            "semaphore.wait(timeout: DispatchTime.now())",
            "semaphore.wait(wallTimeout: .now())",
            "semaphore.wait(wallTimeout: DispatchWallTime.now())",
        ] {
            let source = format!(
                "func poll() -> Bool {{\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {{\n    await work()\n    semaphore.signal()\n  }}\n  _ = {polling}\n  return semaphore.wait(timeout: .now() + 1) == .success\n}}\n"
            );

            assert_eq!(
                bridge_in(&[&source]),
                [bridge_at(&source, "semaphore", "semaphore.wait(timeout: .now() + 1)")],
                "{polling}"
            );
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAWaitThatTimesOutAtOnceInsideAWhileOrRepeatLoop_ReportsTheSpin() {
        for (looped, reported) in [
            (
                "while semaphore.wait(timeout: .now()) == .timedOut {\n    tick()\n  }",
                "semaphore.wait(timeout: .now())",
            ),
            (
                "repeat {\n    tick()\n  } while semaphore.wait(wallTimeout: .now()) != .success",
                "semaphore.wait(wallTimeout: .now())",
            ),
            (
                "while true {\n    if semaphore.wait(timeout: DispatchTime.now()) == .success {\n      break\n    }\n    tick()\n  }",
                "semaphore.wait(timeout: DispatchTime.now())",
            ),
        ] {
            let source = format!(
                "func load() {{\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {{\n    await work()\n    semaphore.signal()\n  }}\n  {looped}\n}}\n"
            );

            assert_eq!(bridge_in(&[&source]), [bridge_at(&source, "semaphore", reported)], "{looped}");
        }
        let bounded = "func load() -> Bool {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await work()\n    semaphore.signal()\n  }\n  for _ in 0..<3 {\n    if semaphore.wait(timeout: .now()) == .success {\n      return true\n    }\n  }\n  return false\n}\n";
        assert_eq!(bridge_in(&[bounded]), Found::new());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTwoBridgedSemaphores_ReportsEachWaitByItsName() {
        let source = "func f() {\n  let first = DispatchSemaphore(value: 0)\n  let second = DispatchSemaphore(value: 0)\n  Task {\n    first.signal()\n    second.signal()\n  }\n  first.wait()\n  second.wait()\n}\n";

        assert_eq!(
            bridge_in(&[source]),
            [bridge_at(source, "first", "first.wait()"), bridge_at(source, "second", "second.wait()")]
        );
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithEveryShapeOfTask_ReportsTheWait() {
        for (open, close) in [
            ("Task {", "}"),
            ("Task.detached {", "}"),
            ("Task(priority: .high) {", "}"),
            ("Task.detached(priority: .low) {", "}"),
            ("Task(operation: {", "})"),
            ("Task<Void, Never> {", "}"),
            ("Task { @MainActor in", "}"),
            ("Task { [done] in", "}"),
            ("let task = Task {", "}"),
            ("_ = Task {", "}"),
        ] {
            let source = format!(
                "func f() {{\n  let done = DispatchSemaphore(value: 0)\n  {open}\n    await run()\n    done.signal()\n  {close}\n  done.wait()\n}}\n"
            );

            assert_bridge_reports_only_the_wait(&[&source]);
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheSignalNestedInsideTheTask_ReportsTheWait() {
        for signal in [
            "defer { done.signal() }\n    await run()",
            "if ready {\n      done.signal()\n    }",
            "do {\n      try await run()\n      done.signal()\n    } catch {\n      done.signal()\n    }",
            "items.forEach { _ in\n      done.signal()\n    }",
            "await withTaskGroup(of: Void.self) { group in\n      group.addTask { await run() }\n      done.signal()\n    }",
            "await MainActor.run {\n      done.signal()\n    }",
            "Task {\n      done.signal()\n    }",
            "let finish = {\n      done.signal()\n    }\n    finish()",
        ] {
            let source = format!(
                "func f() {{\n  let done = DispatchSemaphore(value: 0)\n  Task {{\n    {signal}\n  }}\n  done.wait()\n}}\n"
            );

            assert_bridge_reports_only_the_wait(&[&source]);
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithEveryWayOfCreatingTheSemaphore_ReportsTheWait() {
        for create in [
            "let done = DispatchSemaphore(value: 0)",
            "let done = Dispatch.DispatchSemaphore(value: 0)",
            "let done: DispatchSemaphore = DispatchSemaphore(value: 0)",
            "var done = DispatchSemaphore(value: 0)",
            "let done = DispatchSemaphore(value: 1)",
        ] {
            let source = format!("func f() {{\n  {create}\n  Task {{\n    done.signal()\n  }}\n  done.wait()\n}}\n");

            assert_bridge_reports_only_the_wait(&[&source]);
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_InEverySynchronousFunctionOrClosure_ReportsTheWait() {
        for (open, close) in [
            ("func f() {", "}"),
            ("func f() throws -> Int {", "  return 1\n}"),
            ("func f<T>(_ value: T) -> T {", "  return value\n}"),
            ("func f(_ work: @escaping () async -> Void) {", "}"),
            ("struct S {\n  init() {", "  }\n}"),
            ("final class C {\n  func f() {", "  }\n}"),
            ("enum E {\n  static func f() {", "  }\n}"),
            ("actor A {\n  func f() {", "  }\n}"),
            ("@MainActor func f() {", "}"),
            ("let run = {", "}"),
            ("let run = { () -> Int in", "  return 1\n}"),
            ("func f() async {\n  let run = {", "  }\n  later(run)\n}"),
            ("func f() async {\n  func inner() {", "  }\n  later(inner)\n}"),
        ] {
            let source = format!("{open}\n{BRIDGE_BODY}{close}\n");

            assert_bridge_reports_only_the_wait(&[&source]);
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_InAsyncFunctionsOrClosures_ReportsNothing() {
        for (open, close) in [
            ("func f() async {", "}"),
            ("func f() async throws -> Int {", "  return 1\n}"),
            ("struct S {\n  init() async {", "  }\n}"),
            ("actor A {\n  func f() async {", "  }\n}"),
            ("@MainActor func f() async {", "}"),
            ("let run = { () async in", "}"),
            ("let run = { () async throws -> Int in", "  return 1\n}"),
            ("let run = { (x: Int) async in", "}"),
            ("func f() {\n  let run = { @MainActor () async in", "  }\n}"),
        ] {
            let source = format!("{open}\n{BRIDGE_BODY}{close}\n");

            assert_bridge_reports_nothing(&[&source]);
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheWaitInANestedFunctionOrEscapingClosure_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  func inner() {\n    done.wait()\n  }\n  inner()\n}\n",
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  DispatchQueue.global().async {\n    done.wait()\n  }\n}\n",
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  let later = {\n    done.wait()\n  }\n  keep(later)\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithASemaphoreOfUnknownType_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f() {\n  let done = makeSemaphore()\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
            "func f<S: Latching>(_ make: () -> S) {\n  let done = make()\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
            "func f() {\n  let done = Latch()\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheSignalOutsideATask_ReportsNothing() {
        for signal in [
            "done.signal()",
            "DispatchQueue.global().async {\n    done.signal()\n  }",
            "DispatchQueue.main.async {\n    done.signal()\n  }",
            "MyTask {\n    done.signal()\n  }",
            "Tasks.detached {\n    done.signal()\n  }",
            "scheduler.run {\n    done.signal()\n  }",
            "Thread {\n    done.signal()\n  }.start()",
            "let finish = {\n    done.signal()\n  }\n  finish()",
            "Task {\n    await run()\n  }\n  done.signal()",
        ] {
            let source =
                format!("func f() {{\n  let done = DispatchSemaphore(value: 0)\n  {signal}\n  done.wait()\n}}\n");

            assert_bridge_reports_nothing(&[&source]);
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheNameShadowedAtTheSignalOrTheWait_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    let done = Latch()\n    done.signal()\n  }\n  done.wait()\n}\n",
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  do {\n    let done = Latch()\n    done.wait()\n  }\n}\n",
            "func f(_ latch: Latch?) {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  if let done = latch {\n    done.wait()\n  }\n}\n",
            "func f(_ latches: [Latch]) {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  for done in latches {\n    done.wait()\n  }\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAnOwnDispatchSemaphoreOrTaskType_ReportsNothing() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";
        let semaphore = "struct DispatchSemaphore {\n  init(value: Int) {}\n  func wait() {}\n  func signal() {}\n}\n";
        let alias = "typealias DispatchSemaphore = Latch\n";
        let task = "struct Task {\n  init(_ body: () -> Void) {}\n}\n";

        assert_eq!(bridge_in(&[source]).len(), 1);
        for own in [semaphore, alias, task] {
            assert_eq!(bridge_in(&[&format!("{own}{source}")]), Found::new(), "{own}");
            assert_eq!(bridge_in(&[source, own]), Found::new(), "{own}");
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAReassignedVar_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f() {\n  var done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done = DispatchSemaphore(value: 1)\n  done.wait()\n}\n",
            "func f(_ other: DispatchSemaphore) {\n  var done = DispatchSemaphore(value: 0)\n  var spare = other\n  Task {\n    done.signal()\n  }\n  swap(&done, &spare)\n  done.wait()\n}\n",
            "func f() {\n  var done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  reset(&done)\n  done.wait()\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheWaitOrSignalOnlyInStringsOrComments_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  // done.wait()\n  /// done.wait()\n  /* done.wait() */\n}\n",
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  let a = \"done.wait()\"\n  let b = \"\"\"\n    done.wait()\n    \"\"\"\n  let c = #\"done.wait()\"#\n  use(a, b, c)\n}\n",
            "func f(_ name: String) {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  print(\"\\(name) done.wait()\")\n}\n",
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    // done.signal()\n    await run()\n  }\n  done.wait()\n}\n",
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    print(\"done.signal()\")\n  }\n  done.wait()\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_InConditionalCompilationBlocks_ReportsTheWait() {
        assert_bridge_reports_only_the_wait(&[
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n#if DEBUG\n    done.signal()\n#endif\n  }\n  done.wait()\n}\n",
            "func f() {\n  let done = DispatchSemaphore(value: 0)\n#if DEBUG\n  Task {\n    done.signal()\n  }\n#endif\n  done.wait()\n}\n",
            "#if DEBUG\nfunc f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n#endif\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_InASynchronousClosureWithAsyncInItsParametersOrResult_ReportsNothing() {
        for open in [
            "{ (work: @escaping () async -> Void) in",
            "{ (async: Bool) in",
            "{ async in",
            "{ () -> () async -> Void in",
            "{ (x: Int) throws -> (Int) async -> Int in",
        ] {
            let source =
                format!("func f(_ q: DispatchQueue) {{\n  let run = {open}\n    q.sync {{ work() }}\n  }}\n}}\n");

            assert_eq!(sync_in(&[&source]), Found::new(), "{source}");
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_InASynchronousClosureWithAsyncInItsParametersOrResult_ReportsTheWait() {
        let review = "let run = { (work: @escaping () async -> Void) in\n  let sem = DispatchSemaphore(value: 0)\n  Task {\n    await work()\n    sem.signal()\n  }\n  sem.wait()\n}\n";

        assert_eq!(bridge_in(&[review]), [bridge_at(review, "sem", "sem.wait()")]);
        for open in ["{ (async: Bool) in", "{ async in", "{ () -> () async -> Void in"] {
            let source = format!("let run = {open}\n{BRIDGE_BODY}}}\n");

            assert_bridge_reports_only_the_wait(&[&source]);
        }
    }

    #[test]
    fn noDispatchSyncInAsync_WithASelfMember_ResolvesItInTheEnclosingType() {
        let other = "struct A {\n  let queue = DispatchQueue(label: \"a\")\n}\nstruct B {\n  let queue = CustomSyncer()\n  func f() async {\n    self.queue.sync { work() }\n  }\n}\n";
        let own = "struct A {\n  let queue = CustomSyncer()\n}\nstruct B {\n  let queue = DispatchQueue(label: \"b\")\n  func f() async {\n    self.queue.sync { work() }\n  }\n}\n";
        let extended = "struct A {\n  let queue = CustomSyncer()\n}\nstruct B {\n  let queue = DispatchQueue(label: \"b\")\n}\nextension B {\n  func f() async {\n    self.queue.sync { work() }\n  }\n}\n";

        assert_eq!(sync_in(&[other]), Found::new());
        assert_eq!(sync_in(&[own]), [sync_at(own, "self.queue.sync { work() }")]);
        assert_eq!(sync_in(&[extended]), [sync_at(extended, "self.queue.sync { work() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAddTaskOnSomethingOtherThanATaskGroup_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "struct Scheduler {\n  func addTask(_ body: () -> Void) {}\n}\nfunc f(_ scheduler: Scheduler, _ queue: DispatchQueue) {\n  scheduler.addTask {\n    queue.sync { work() }\n  }\n}\n",
            "func f(_ scheduler: Scheduler, _ queue: DispatchQueue) {\n  scheduler.addTaskUnlessCancelled {\n    queue.sync { work() }\n  }\n}\n",
            "func f(_ queue: DispatchQueue) {\n  let group = Scheduler()\n  group.addTask {\n    queue.sync { work() }\n  }\n}\n",
            "func f(_ queue: DispatchQueue) {\n  run { group in\n    group.addTask {\n      queue.sync { work() }\n    }\n  }\n}\n",
            "func f(_ queue: DispatchQueue) async {\n  await withTaskGroup(of: Void.self) { group in\n    let group = Scheduler()\n    group.addTask {\n      queue.sync { work() }\n    }\n  }\n}\n",
            "func make() -> Scheduler {\n  Scheduler()\n}\nfunc f(_ queue: DispatchQueue) {\n  make().addTask {\n    queue.sync { work() }\n  }\n}\n",
            "struct TaskGroup<T> {\n  func addTask(_ body: () -> Void) {}\n}\nfunc f(_ group: TaskGroup<Void>, _ queue: DispatchQueue) {\n  group.addTask {\n    queue.sync { work() }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_InAChildOfATaskGroupHeldInAPropertyOrReturnedByAHelper_ReportsTheCall() {
        assert_sync_reports_only(
            &[
                "final class Spawner {\n  var group: TaskGroup<Void>\n  init(group: TaskGroup<Void>) {\n    self.group = group\n  }\n  func spawn(_ q: DispatchQueue) {\n    group.addTask {\n      q.sync { work() }\n    }\n  }\n}\n",
                "final class Spawner {\n  var group: ThrowingTaskGroup<Void, any Error>\n  init(group: ThrowingTaskGroup<Void, any Error>) {\n    self.group = group\n  }\n  func spawn(_ q: DispatchQueue) {\n    self.group.addTask {\n      q.sync { work() }\n    }\n  }\n}\n",
                "func currentGroup() -> DiscardingTaskGroup {\n  fatalError()\n}\nfunc spawn(_ q: DispatchQueue) {\n  currentGroup().addTask {\n    q.sync { work() }\n  }\n}\n",
                "func currentGroup() -> TaskGroup<Int> {\n  fatalError()\n}\nfunc spawn(_ q: DispatchQueue) {\n  var group = currentGroup()\n  group.addTask {\n    q.sync { work() }\n  }\n}\n",
            ],
            "q.sync { work() }",
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithADispatchQueueTypeNestedInATypeOrFunction_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "struct Store {\n  struct DispatchQueue {\n    static let main = DispatchQueue()\n    static func global() -> DispatchQueue { main }\n    func sync(_ body: () -> Void) {}\n  }\n  let queue = DispatchQueue()\n  func f(_ q: DispatchQueue) async {\n    queue.sync { a() }\n    q.sync { b() }\n    DispatchQueue.main.sync { c() }\n    DispatchQueue.global().sync { d() }\n    DispatchQueue().sync { e() }\n  }\n}\n",
            "func f() async {\n  struct DispatchQueue {\n    func sync(_ body: () -> Void) {}\n  }\n  let queue = DispatchQueue()\n  queue.sync { a() }\n  DispatchQueue().sync { b() }\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithADispatchSemaphoreTypeNestedInATypeOrFunction_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "final class Loader {\n  struct DispatchSemaphore {\n    init(value: Int) {}\n    func wait() {}\n    func signal() {}\n  }\n  func load() {\n    let done = DispatchSemaphore(value: 0)\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
            "func load() {\n  struct DispatchSemaphore {\n    init(value: Int) {}\n    func wait() {}\n    func signal() {}\n  }\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAGenericParameterNamedDispatchQueue_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "struct Box<DispatchQueue: Syncing> {\n  let q: DispatchQueue\n  func f() async {\n    q.sync { work() }\n  }\n}\n",
            "func f<DispatchQueue: Syncing>(_ q: DispatchQueue) async {\n  q.sync { work() }\n}\n",
            "struct Box<DispatchQueue: Syncing> {\n  func f() async {\n    DispatchQueue.main.sync { work() }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAGenericParameterNamedDispatchSemaphore_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f<DispatchSemaphore: Latching>() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
            "struct Loader<DispatchSemaphore: Latching> {\n  func f(_ done: DispatchSemaphore) {\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithTheModuleQualifiedDispatchQueue_ReportsEachCall() {
        let source = "func f(_ q: Dispatch.DispatchQueue) async {\n  Dispatch.DispatchQueue.main.sync { a() }\n  Dispatch.DispatchQueue.global().sync { b() }\n  Dispatch.DispatchQueue(label: \"c\").sync { c() }\n  q.sync { d() }\n  let main = Dispatch.DispatchQueue.main\n  main.sync { e() }\n}\n";

        assert_eq!(
            sync_in(&[source]),
            [
                sync_at(source, "Dispatch.DispatchQueue.main.sync { a() }"),
                sync_at(source, "Dispatch.DispatchQueue.global().sync { b() }"),
                sync_at(source, "Dispatch.DispatchQueue(label: \"c\").sync { c() }"),
                sync_at(source, "q.sync { d() }"),
                sync_at(source, "main.sync { e() }"),
            ]
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnOwnTypeNamedDispatch_ReportsNothingForTheQualifiedSpelling() {
        let own = "enum Dispatch {\n  struct DispatchQueue {\n    static let main = DispatchQueue()\n    static func global() -> DispatchQueue { main }\n    func sync(_ body: () -> Void) {}\n  }\n}\n";
        let source = "func f() async {\n  Dispatch.DispatchQueue.main.sync { a() }\n  Dispatch.DispatchQueue.global().sync { b() }\n}\n";

        assert_eq!(sync_in(&[&format!("{own}{source}")]), Found::new());
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTwelveHundredVarSemaphoresInOneFunction_FinishesInLinearTime() {
        use std::fmt::Write as _;
        let mut source = String::from("func f() {\n");
        for number in 0..1200 {
            let _ = write!(
                source,
                "  var s{number} = DispatchSemaphore(value: 0)\n  Task {{\n    s{number}.signal()\n  }}\n  s{number}.wait()\n"
            );
        }
        source.push_str("}\n");
        let started = std::time::Instant::now();

        let found = bridge_in(&[&source]);

        let elapsed = started.elapsed();
        assert_eq!(found.len(), 1200);
        assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
    }

    #[test]
    fn noDispatchSyncInAsync_InAClosureRunInlineByAStandardCall_ReportsTheCall() {
        assert_sync_reports_only(
            &[
                "func f(_ q: DispatchQueue, _ items: [Int]) async {\n  items.forEach { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue, _ items: [Int]) async {\n  _ = items.map { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue, _ items: [Int]) async {\n  items.enumerated().forEach { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue, _ items: [String: Int]) async {\n  _ = items.mapValues { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  [1, 2].forEach { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  (0..<3).forEach { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue, _ value: Int?) async {\n  _ = value.map { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue, _ items: [Int]) async {\n  _ = items.filter { $0 > 0 }.map { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  let items = [1, 2]\n  items.forEach { _ in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue, _ items: [Int]) async {\n  items.forEach { _ in\n    items.forEach { _ in\n      q.sync { work() }\n    }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  await withCheckedContinuation { continuation in\n    q.sync { work() }\n    continuation.resume()\n  }\n}\n",
                "func f(_ q: DispatchQueue, _ value: Int) async {\n  withExtendedLifetime(value) {\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) {\n  Task {\n    [1, 2].forEach { _ in\n      q.sync { work() }\n    }\n  }\n}\n",
                "func each(_ body: () -> Void) {\n  body()\n}\nfunc f(_ q: DispatchQueue) async {\n  each {\n    q.sync { work() }\n  }\n}\n",
                "func each(times: Int, _ body: (Int) -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  each(times: 2) { _ in\n    q.sync { work() }\n  }\n}\n",
                "func each(do body: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  each(do: {\n    q.sync { work() }\n  })\n}\n",
                "struct Runner {\n  func each(_ body: () -> Void) {}\n  func f(_ q: DispatchQueue) async {\n    each {\n      q.sync { work() }\n    }\n  }\n}\n",
                "struct Runner {\n  func each(_ body: () -> Void) {}\n  func f(_ q: DispatchQueue) async {\n    self.each {\n      q.sync { work() }\n    }\n  }\n}\n",
            ],
            "q.sync { work() }",
        );
    }

    #[test]
    fn noDispatchSyncInAsync_InAnEscapingOrUnknownClosureArgument_ReportsNothing() {
        assert_sync_reports_nothing(&[
            "func f(_ q: DispatchQueue, _ items: [Int]) async {\n  _ = items.lazy.map { _ in\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue, _ publisher: AnyPublisher<Int, Never>) async {\n  _ = publisher.map { _ in\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) async {\n  items.forEach { _ in\n    q.sync { work() }\n  }\n}\n",
            "struct Bag {\n  func forEach(_ body: @escaping (Int) -> Void) {}\n}\nfunc f(_ q: DispatchQueue, _ bag: Bag) async {\n  bag.forEach { _ in\n    q.sync { work() }\n  }\n}\n",
            "func later(_ body: @escaping () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  later {\n    q.sync { work() }\n  }\n}\n",
            "func later(_ body: (() -> Void)?) {}\nfunc f(_ q: DispatchQueue) async {\n  later {\n    q.sync { work() }\n  }\n}\n",
            "func each(_ body: () -> Void) {}\nfunc each(_ body: @escaping (Int) -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  each {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue, _ items: [Int]) {\n  items.forEach { _ in\n    q.sync { work() }\n  }\n}\n",
            "func withExtendedLifetime(_ value: Int, _ body: @escaping () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  withExtendedLifetime(1) {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) async {\n  await withTaskCancellationHandler(operation: {\n    await run()\n  }, onCancel: {\n    q.sync { work() }\n  })\n}\n",
            "func run(_ work: @escaping () -> Void) {}\nfunc f(_ q: DispatchQueue) {\n  run {\n    q.sync { work() }\n  }\n}\n",
            "func f(_ q: DispatchQueue) {\n  let run: () -> Void = {\n    q.sync { work() }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithOptionalQueues_ReportsEachCall() {
        let source = "final class Store {\n  private var queue: DispatchQueue?\n  private var forced: DispatchQueue!\n  func f(_ q: DispatchQueue?, _ other: Optional<DispatchQueue>) async {\n    q?.sync { a() }\n    q!.sync { b() }\n    other?.sync { c() }\n    queue?.sync { d() }\n    self.queue?.sync { e() }\n    forced.sync { g() }\n  }\n}\n";

        assert_eq!(
            sync_in(&[source]),
            [
                sync_at(source, "q?.sync { a() }"),
                sync_at(source, "q!.sync { b() }"),
                sync_at(source, "other?.sync { c() }"),
                sync_at(source, "queue?.sync { d() }"),
                sync_at(source, "self.queue?.sync { e() }"),
                sync_at(source, "forced.sync { g() }"),
            ]
        );
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithASemaphoreStoredInAPropertyOfTheEnclosingType_ReportsTheWait() {
        assert_bridge_reports_only_the_wait(&[
            "final class Loader {\n  let done = DispatchSemaphore(value: 0)\n  func load() {\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
            "final class Loader {\n  private let done = DispatchSemaphore(value: 0)\n  func load() {\n    Task {\n      self.done.signal()\n    }\n    done.wait()\n  }\n}\n",
            "final class Loader {\n  private var done = DispatchSemaphore(value: 0)\n  func load() {\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
            "final class Loader {\n  let done: DispatchSemaphore\n  init() {\n    done = DispatchSemaphore(value: 0)\n  }\n  func load() {\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
            "final class Loader {\n  let done = DispatchSemaphore(value: 0)\n}\nextension Loader {\n  func load() {\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
            "enum Loader {\n  static let done = DispatchSemaphore(value: 0)\n  static func load() {\n    Task {\n      Self.done.signal()\n    }\n    done.wait()\n  }\n}\n",
        ]);
        let through_self = "final class Loader {\n  let done = DispatchSemaphore(value: 0)\n  func load() {\n    Task {\n      done.signal()\n    }\n    self.done.wait()\n  }\n}\n";
        let through_type = "enum Loader {\n  static let done = DispatchSemaphore(value: 0)\n  static func load() {\n    Task {\n      done.signal()\n    }\n    Loader.done.wait()\n  }\n}\n";

        assert_eq!(bridge_in(&[through_self]), [bridge_at(through_self, "self.done", "self.done.wait()")]);
        assert_eq!(bridge_in(&[through_type]), [bridge_at(through_type, "Loader.done", "Loader.done.wait()")]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithASemaphoreReachedThroughStoredProperties_ReportsTheWait() {
        let source = "final class Holder {\n  let done = DispatchSemaphore(value: 0)\n}\nfinal class Loader {\n  let holder = Holder()\n  func load() {\n    Task {\n      holder.done.signal()\n    }\n    holder.done.wait()\n  }\n}\n";

        assert_eq!(bridge_in(&[source]), [bridge_at(source, "holder.done", "holder.done.wait()")]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAPropertyThatMayHoldAnotherSemaphore_ReportsNothing() {
        let body = "  func load() {\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n";
        for (open, rest) in [
            (
                "final class Loader {\n  var done = DispatchSemaphore(value: 0)\n",
                "  func reset() {\n    done = DispatchSemaphore(value: 0)\n  }\n}\n",
            ),
            ("open class Loader {\n  open var done = DispatchSemaphore(value: 0)\n", "}\n"),
            ("public final class Loader {\n  public var done = DispatchSemaphore(value: 0)\n", "}\n"),
            ("final class Loader {\n  @Locked var done = DispatchSemaphore(value: 0)\n", "}\n"),
            ("final class Loader {\n  var done: DispatchSemaphore { DispatchSemaphore(value: 0) }\n", "}\n"),
            (
                "final class Holder {\n  var done = DispatchSemaphore(value: 0)\n}\nfinal class Loader {\n  var holder = Holder()\n  var done: DispatchSemaphore { holder.done }\n",
                "}\n",
            ),
        ] {
            let source = format!("{open}{body}{rest}");

            assert_eq!(bridge_in(&[&source]), Found::new(), "{source}");
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAGlobalOrParameterSemaphore_ReportsTheWait() {
        assert_bridge_reports_only_the_wait(&[
            "let done = DispatchSemaphore(value: 0)\nfunc f() {\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
            "var done = DispatchSemaphore(value: 0)\nfunc f() {\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
            "func f(_ done: DispatchSemaphore) {\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
            "func f(semaphore done: DispatchSemaphore) {\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAGlobalOrParameterThatMayHoldAnotherSemaphore_ReportsNothing() {
        let global =
            "var done = DispatchSemaphore(value: 0)\nfunc f() {\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n";
        let reset = "func reset() {\n  done = DispatchSemaphore(value: 1)\n}\n";

        assert_eq!(bridge_in(&[&format!("{global}{reset}")]), Found::new());
        assert_eq!(bridge_in(&[global, reset]), Found::new());
        assert_bridge_reports_nothing(&[
            "func f(_ done: inout DispatchSemaphore) {\n  Task {\n    done.signal()\n  }\n  done.wait()\n}\n",
            "func f(_ done: DispatchSemaphore?) {\n  Task {\n    done?.signal()\n  }\n  done?.wait()\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_InTopLevelCode_ReportsTheWaitUnlessTheTopLevelAwaits() {
        let synchronous =
            "let done = DispatchSemaphore(value: 0)\nTask {\n  await run()\n  done.signal()\n}\ndone.wait()\n";
        let awaiting = "let done = DispatchSemaphore(value: 0)\nTask {\n  await run()\n  done.signal()\n}\ndone.wait()\nawait finish()\n";

        assert_eq!(bridge_in(&[synchronous]), [bridge_at(synchronous, "done", "done.wait()")]);
        assert_eq!(bridge_in(&[awaiting]), Found::new());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithATaskThatAlsoWaitsOnTheSemaphore_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f() {\n  let lock = DispatchSemaphore(value: 1)\n  Task {\n    lock.wait()\n    defer { lock.signal() }\n    await run()\n  }\n  lock.wait()\n}\n",
            "final class Cache {\n  let lock = DispatchSemaphore(value: 1)\n  func update() {\n    lock.wait()\n    value = 1\n    lock.signal()\n    Task {\n      lock.wait()\n      value = await fetch()\n      lock.signal()\n    }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithTheWaitInsideATaskOrATaskGroup_ReportsNothing() {
        assert_bridge_reports_nothing(&[
            "func f() {\n  Task {\n    let done = DispatchSemaphore(value: 0)\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
            "func f() async {\n  await withTaskGroup(of: Void.self) { group in\n    group.addTask {\n      let done = DispatchSemaphore(value: 0)\n      Task {\n        done.signal()\n      }\n      done.wait()\n    }\n  }\n}\n",
            "func f() async {\n  await withTaskGroup(of: Void.self) { group in\n    let done = DispatchSemaphore(value: 0)\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n",
        ]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithATaskGroupChildThatSignals_ReportsTheWait() {
        let source = "func f(_ group: inout TaskGroup<Void>) {\n  let done = DispatchSemaphore(value: 0)\n  group.addTask {\n    done.signal()\n  }\n  done.wait()\n}\n";

        assert_eq!(bridge_in(&[source]), [bridge_at(source, "done", "done.wait()")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnOwnTaskTypeInAnotherFile_ReportsNothing() {
        let source = "func f(_ q: DispatchQueue) {\n  Task {\n    q.sync { work() }\n  }\n}\n";
        let own = "struct Task {\n  init(_ body: () -> Void) {}\n}\n";

        assert_eq!(sync_in(&[source]).len(), 1);
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_InAnAsyncAccessor_ReportsTheCall() {
        assert_sync_reports_only(
            &[
                "struct S {\n  let q = DispatchQueue(label: \"x\")\n  var value: Int {\n    get async {\n      q.sync { work() }\n    }\n  }\n}\n",
                "struct S {\n  let q = DispatchQueue(label: \"x\")\n  var value: Int {\n    get async throws {\n      q.sync { work() }\n    }\n  }\n}\n",
                "struct S {\n  let q = DispatchQueue(label: \"x\")\n  subscript(i: Int) -> Int {\n    get async {\n      q.sync { work() }\n    }\n  }\n}\n",
            ],
            "q.sync { work() }",
        );
    }

    #[test]
    fn noSemaphoreAsyncBridge_InADeinitAccessorOrSubscript_ReportsTheWait() {
        for (open, close) in [
            ("final class C {\n  deinit {", "  }\n}"),
            ("struct S {\n  var value: Int {", "    return 1\n  }\n}"),
            ("struct S {\n  var value: Int {\n    get {", "      return 1\n    }\n  }\n}"),
            ("struct S {\n  var value: Int {\n    get { 1 }\n    set {", "    }\n  }\n}"),
            ("struct S {\n  subscript(i: Int) -> Int {", "    return i\n  }\n}"),
            ("final class C {\n  var value = 0 {\n    didSet {", "    }\n  }\n}"),
        ] {
            let source = format!("{open}\n{BRIDGE_BODY}{close}\n");

            assert_bridge_reports_only_the_wait(&[&source]);
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_InAnAsyncAccessor_ReportsNothing() {
        let source = format!(
            "struct S {{\n  var value: Int {{\n    get async {{\n{BRIDGE_BODY}      return 1\n    }}\n  }}\n}}\n"
        );

        assert_eq!(bridge_in(&[&source]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_InEveryOtherSpellingOfATask_ReportsTheCall() {
        for open in [
            "Task.init {",
            "Task.init(priority: .low) {",
            "_Concurrency.Task {",
            "_Concurrency.Task.detached {",
            "Task.immediate {",
            "Task.immediateDetached {",
            "Task<Void, Never>.detached {",
        ] {
            let source = format!("func f(_ q: DispatchQueue) {{\n  {open}\n    q.sync {{ work() }}\n  }}\n}}\n");

            assert_eq!(sync_in(&[&source]), [sync_at(&source, "q.sync { work() }")], "{source}");
        }
        let qualified = "struct Task {\n  init(_ body: () -> Void) {}\n}\nfunc f(_ q: DispatchQueue) {\n  _Concurrency.Task {\n    q.sync { work() }\n  }\n}\n";

        assert_eq!(sync_in(&[qualified]), [sync_at(qualified, "q.sync { work() }")]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_InEveryOtherSpellingOfATask_ReportsTheWait() {
        for open in ["Task.init {", "_Concurrency.Task {", "Task.immediate {", "Task<Void, Never>.detached {"] {
            let source = format!(
                "func f() {{\n  let done = DispatchSemaphore(value: 0)\n  {open}\n    done.signal()\n  }}\n  done.wait()\n}}\n"
            );

            assert_bridge_reports_only_the_wait(&[&source]);
        }
    }

    #[test]
    fn noDispatchSyncInAsync_WithAQueueReachedThroughATypeOrAStoredProperty_ReportsTheCall() {
        let statics = "enum Store {\n  static let queue = DispatchQueue(label: \"x\")\n  static func f() async {\n    Self.queue.sync { a() }\n    Store.queue.sync { b() }\n    queue.sync { c() }\n  }\n}\n";
        let chained = "final class Holder {\n  let queue = DispatchQueue(label: \"x\")\n}\nfunc f(_ holder: Holder) async {\n  holder.queue.sync { a() }\n}\n";

        assert_eq!(
            sync_in(&[statics]),
            [
                sync_at(statics, "Self.queue.sync { a() }"),
                sync_at(statics, "Store.queue.sync { b() }"),
                sync_at(statics, "queue.sync { c() }"),
            ]
        );
        assert_eq!(sync_in(&[chained]), [sync_at(chained, "holder.queue.sync { a() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_InAClosureThatIsAsyncByItsContext_ReportsTheCall() {
        assert_sync_reports_only(
            &[
                "func f(_ q: DispatchQueue) {\n  let run: () async -> Void = {\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) {\n  let run: @Sendable () async throws -> Void = {\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  await withTaskGroup(of: Void.self) { group in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  await withDiscardingTaskGroup { group in\n    q.sync { work() }\n  }\n}\n",
                "func f(_ q: DispatchQueue) async {\n  await withTaskCancellationHandler(operation: {\n    q.sync { work() }\n  }, onCancel: {})\n}\n",
                "func run(_ work: @escaping () async -> Void) {}\nfunc f(_ q: DispatchQueue) {\n  run {\n    q.sync { work() }\n  }\n}\n",
            ],
            "q.sync { work() }",
        );
    }

    #[test]
    fn noDispatchSyncInAsync_WithARealCallInsideAStringInterpolation_ReportsTheCall() {
        let source = "func f(_ q: DispatchQueue) async {\n  print(\"value: \\(q.sync { 1 })\")\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "q.sync { 1 }")]);
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithARealWaitInsideAStringInterpolation_ReportsTheWait() {
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  print(\"\\(done.wait())\")\n}\n";

        assert_eq!(bridge_in(&[source]), [bridge_at(source, "done", "done.wait()")]);
    }

    #[test]
    fn noDispatchSyncInAsync_InTopLevelCode_ReportsOnlyWhenTheTopLevelAwaits() {
        let awaiting = "let queue = DispatchQueue(label: \"x\")\nawait prepare()\nqueue.sync { work() }\n";
        let synchronous = "let queue = DispatchQueue(label: \"x\")\nqueue.sync { work() }\n";

        assert_eq!(sync_in(&[awaiting]), [sync_at(awaiting, "queue.sync { work() }")]);
        assert_eq!(sync_in(&[synchronous]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithAMainQueueHeldInAPublicVar_ReportsTheCallInAsyncCodeOnly() {
        let source = "public final class Store {\n  public var queue = DispatchQueue.main\n  func read() async {\n    queue.sync { a() }\n  }\n  func write() {\n    queue.sync { b() }\n  }\n}\n";

        let found = crate::module::settled_with(NoDispatchSyncInAsync, &[source], Vec::new(), &main_option(true));

        assert_eq!(found_in(found.into_iter().next().unwrap()), [sync_at(source, "queue.sync { a() }")]);
    }

    const RUN_IN_ASYNC: &str = "func f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n";

    const RUN_IN_SYNC: &str = "func f(_ q: DispatchQueue) {\n  run {\n    q.sync { work() }\n  }\n}\n";

    #[test]
    fn noDispatchSyncInAsync_WithAClosureParameterDeclaredInAnotherFile_FollowsItsEffects() {
        let plain = "func run(_ body: () -> Void) {}\n";
        let escaping = "func run(_ body: @escaping () -> Void) {}\n";
        let sendable = "func run(_ body: @Sendable () -> Void) {}\n";
        let optional = "func run(_ body: (() -> Void)?) {}\n";
        let asynchronous = "func run(_ body: @escaping () async -> Void) {}\n";

        assert_eq!(sync_in(&[RUN_IN_ASYNC, plain]), [sync_at(RUN_IN_ASYNC, "q.sync { work() }")]);
        assert_eq!(sync_in(&[RUN_IN_SYNC, plain]), Found::new());
        assert_eq!(sync_in(&[RUN_IN_ASYNC, escaping]), Found::new());
        assert_eq!(sync_in(&[RUN_IN_ASYNC, sendable]), [sync_at(RUN_IN_ASYNC, "q.sync { work() }")]);
        assert_eq!(sync_in(&[RUN_IN_ASYNC, optional]), Found::new());
        assert_eq!(sync_in(&[RUN_IN_SYNC, asynchronous]), [sync_at(RUN_IN_SYNC, "q.sync { work() }")]);
        assert_eq!(sync_in(&[RUN_IN_ASYNC, asynchronous]), [sync_at(RUN_IN_ASYNC, "q.sync { work() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnUndeclaredFunction_KeepsTheClosureAsItsOwnSynchronousScope() {
        assert_eq!(sync_in(&[RUN_IN_ASYNC]), Found::new());
        assert_eq!(sync_in(&[RUN_IN_SYNC]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithOverloadsInAnotherFile_FollowsTheOverloadTheLabelsSelect() {
        let overloads = "func run(inline body: () -> Void) {}\nfunc run(later body: @escaping () -> Void) {}\n";
        let source = "func f(_ q: DispatchQueue) async {\n  run(inline: {\n    q.sync { a() }\n  })\n  run(later: {\n    q.sync { b() }\n  })\n}\n";
        let disagreeing =
            "func run(_ body: () -> Void) {}\nfunc run(_ body: @escaping () -> Void, times: Int = 1) {}\n";

        assert_eq!(sync_in(&[source, overloads]), [sync_at(source, "q.sync { a() }")]);
        assert_eq!(sync_in(&[RUN_IN_ASYNC, disagreeing]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithAMethodDeclaredInAnotherFile_FollowsTheReceiversType() {
        let types = "final class Runner {\n  func each(_ body: () -> Void) {}\n}\nfinal class Scheduler {\n  func each(_ body: @escaping () -> Void) {}\n}\n";
        let source = "func f(_ q: DispatchQueue, _ runner: Runner, _ scheduler: Scheduler) async {\n  runner.each {\n    q.sync { a() }\n  }\n  scheduler.each {\n    q.sync { b() }\n  }\n  unknown.each {\n    q.sync { c() }\n  }\n}\n";

        assert_eq!(sync_in(&[source, types]), [sync_at(source, "q.sync { a() }")]);
        assert_eq!(sync_in(&[source]), Found::new());
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithAClosureParameterDeclaredInAnotherFile_FollowsItsEffects() {
        let inside = "func f() {\n  run {\n    let done = DispatchSemaphore(value: 0)\n    Task {\n      done.signal()\n    }\n    done.wait()\n  }\n}\n";
        let across = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  run {\n    done.wait()\n  }\n}\n";
        let plain = "func run(_ body: () -> Void) {}\n";
        let escaping = "func run(_ body: @escaping () -> Void) {}\n";
        let asynchronous = "func run(_ body: @escaping () async -> Void) {}\n";

        assert_eq!(bridge_in(&[inside]), [bridge_at(inside, "done", "done.wait()")]);
        assert_eq!(bridge_in(&[inside, escaping]), [bridge_at(inside, "done", "done.wait()")]);
        assert_eq!(bridge_in(&[inside, asynchronous]), Found::new());
        assert_eq!(bridge_in(&[across, plain]), [bridge_at(across, "done", "done.wait()")]);
        assert_eq!(bridge_in(&[across, escaping]), Found::new());
        assert_eq!(bridge_in(&[across]), Found::new());
    }

    const SCREEN: &str = "import UIKit\n\nfinal class Screen: UIViewController {\n  let queue = DispatchQueue(label: \"x\")\n\n  func show(_ next: UIViewController) async {\n    present(next, animated: true) {\n      self.queue.sync {}\n    }\n  }\n}\n";

    #[test]
    fn noDispatchSyncInAsync_WithABareCallAndAnUnrelatedTypesMethodInAnotherFile_ReportsNothing() {
        let router = "protocol Router {\n  func present(_ name: String, animated: Bool, completion: () -> Void)\n}\n";

        assert_eq!(sync_in(&[SCREEN, router]), Found::new());
        assert_eq!(sync_in(&[SCREEN]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithABareCallAndAnUnrelatedTypesMethodInTheSameFile_ReportsNothing() {
        let helper = "struct Helper {\n  func present(_ vc: UIViewController, animated: Bool, completion: () -> Void) {\n    completion()\n  }\n}\n";
        let source = format!("{helper}{SCREEN}");

        assert_eq!(sync_in(&[&source]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithATaskGroupScopeDeclaredInAnotherFile_ReportsNothing() {
        let source = "func read(_ queue: DispatchQueue) {\n  withTaskGroup(of: Int.self) { value in\n    queue.sync { print(value) }\n  }\n}\n";
        let own = "func withTaskGroup(of type: Int.Type, body: (Int) -> Void) {\n  body(0)\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync { print(value) }")]);
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithACancellationHandlerDeclaredInAnotherFile_ReportsNothing() {
        let source = "func read(_ queue: DispatchQueue) {\n  withTaskCancellationHandler(operation: {\n    queue.sync { work() }\n  }, onCancel: {})\n}\n";
        let own = "func withTaskCancellationHandler(operation: @escaping () -> Void, onCancel: () -> Void) {}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync { work() }")]);
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithAnInlineFunctionDeclaredInAnotherFile_FollowsTheDeclaration() {
        let source =
            "func read(_ queue: DispatchQueue) async {\n  autoreleasepool {\n    queue.sync { work() }\n  }\n}\n";
        let own = "func autoreleasepool(_ body: @escaping () -> Void) {}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync { work() }")]);
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithAStandardTypeNameDeclaredInAnotherFile_FollowsTheDeclaration() {
        let source = "func read(_ queue: DispatchQueue, _ result: Result<Int>) async {\n  result.map { _ in\n    queue.sync {}\n  }\n}\n";
        let own = "final class Result<Value> {\n  var handlers: [(Value) -> Void] = []\n\n  func map(_ body: @escaping (Value) -> Void) {\n    handlers.append(body)\n  }\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync {}")]);
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithAZipDeclaredInAnotherFile_FollowsTheDeclaration() {
        let source =
            "func read(_ queue: DispatchQueue) async {\n  zip([1], [2]).map { _ in\n    queue.sync {}\n  }\n}\n";
        let own = "struct Pairs {\n  func map(_ body: @escaping (Int) -> Void) {}\n}\nfunc zip(_ first: [Int], _ second: [Int]) -> Pairs { Pairs() }\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "queue.sync {}")]);
        assert_eq!(sync_in(&[source, own]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithABareCallOfTheEnclosingTypesMethod_FollowsItsParameter() {
        let source = "final class Screen {\n  let queue = DispatchQueue(label: \"x\")\n  func run(_ body: @escaping () async -> Void) {}\n  func show() {\n    run {\n      self.queue.sync {}\n    }\n  }\n}\n";
        let other = "struct Helper {\n  func run(_ body: @escaping () -> Void) {}\n}\n";

        assert_eq!(sync_in(&[source]), [sync_at(source, "self.queue.sync {}")]);
        assert_eq!(sync_in(&[source, other]), [sync_at(source, "self.queue.sync {}")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithACallOfAnInheritedMethod_FollowsItsParameter() {
        let base = "class Base {\n  func run(_ body: () -> Void) {\n    body()\n  }\n}\n";
        let child = "final class Child: Base {\n  func show(_ queue: DispatchQueue) async {\n    run {\n      queue.sync {}\n    }\n  }\n}\n";
        let together = format!("{child}{base}");
        let through_self = "final class Child: Base {\n  func show(_ queue: DispatchQueue) async {\n    self.run {\n      queue.sync {}\n    }\n  }\n}\n";
        let protocol = "protocol Runner {}\nextension Runner {\n  func run(_ body: () -> Void) {\n    body()\n  }\n}\n";
        let conforming = "final class Child: Runner {\n  func show(_ queue: DispatchQueue) async {\n    run {\n      queue.sync {}\n    }\n  }\n}\n";
        let escaping = "class Base {\n  func run(_ body: @escaping () -> Void) {}\n}\n";
        let unrelated = "class Base {}\nfinal class Other {\n  func run(_ body: () -> Void) {\n    body()\n  }\n}\n";

        assert_eq!(sync_in(&[child, base]), [sync_at(child, "queue.sync {}")]);
        assert_eq!(sync_in(&[&together]), [sync_at(&together, "queue.sync {}")]);
        assert_eq!(sync_in(&[through_self, base]), [sync_at(through_self, "queue.sync {}")]);
        assert_eq!(sync_in(&[conforming, protocol]), [sync_at(conforming, "queue.sync {}")]);
        assert_eq!(sync_in(&[child, escaping]), Found::new());
        assert_eq!(sync_in(&[child, unrelated]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithDeeplyNestedAutoreleasepool_FinishesQuicklyWithoutOverflow() {
        let depth = 24;
        let mut source = String::from("func f(_ q: DispatchQueue) async {\n");
        for _ in 0..depth {
            source.push_str("  autoreleasepool {\n");
        }
        source.push_str("    q.sync { work() }\n");
        for _ in 0..depth {
            source.push_str("  }\n");
        }
        source.push_str("}\n");
        let shadowed = "func autoreleasepool(_ body: @escaping () -> Void) {}\n";

        let started = std::time::Instant::now();
        assert_eq!(sync_in(&[&source]), [sync_at(&source, "q.sync { work() }")]);
        assert_eq!(sync_in(&[&source, shadowed]), Found::new());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn noDispatchSyncInAsync_WithDeeplyNestedArrayForEach_FinishesQuicklyWithoutOverflow() {
        let depth = 24;
        let mut source = String::from("func f(_ q: DispatchQueue, _ items: Array<Int>) async {\n");
        for _ in 0..depth {
            source.push_str("  items.forEach { _ in\n");
        }
        source.push_str("    q.sync { work() }\n");
        for _ in 0..depth {
            source.push_str("  }\n");
        }
        source.push_str("}\n");
        let shadowed = "struct Array<T> {\n  func forEach(_ body: @escaping (T) -> Void) {}\n}\n";

        let started = std::time::Instant::now();
        assert_eq!(sync_in(&[&source]), [sync_at(&source, "q.sync { work() }")]);
        assert_eq!(sync_in(&[&source, shadowed]), Found::new());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithDeeplyNestedAutoreleasepool_FinishesQuicklyWithoutOverflow() {
        let depth = 24;
        let mut source =
            String::from("func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n");
        for _ in 0..depth {
            source.push_str("  autoreleasepool {\n");
        }
        source.push_str("    done.wait()\n");
        for _ in 0..depth {
            source.push_str("  }\n");
        }
        source.push_str("}\n");
        let shadowed = "func autoreleasepool(_ body: @escaping () -> Void) {}\n";

        let started = std::time::Instant::now();
        assert_eq!(bridge_in(&[&source]), [bridge_at(&source, "done", "done.wait()")]);
        assert_eq!(bridge_in(&[&source, shadowed]), Found::new());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn noDispatchSyncInAsync_WithDeeplyNestedDistinctInlineCalls_FinishesQuicklyWithoutOverflow() {
        use std::fmt::Write as _;
        let depth = 30;
        let mut helpers = String::new();
        let mut source = String::from("func f(_ q: DispatchQueue, _ items: Array<Int>, _ x: Int) async {\n");
        for i in 0..depth {
            let _ = writeln!(helpers, "func wrap{i}(_ body: () -> Void) {{ body() }}");
            match i % 3 {
                0 => source.push_str("  autoreleasepool {\n"),
                1 => source.push_str("  withExtendedLifetime(x) {\n"),
                _ => {
                    let _ = writeln!(source, "  wrap{i} {{");
                }
            }
        }
        source.push_str("    q.sync { work() }\n");
        for _ in 0..depth {
            source.push_str("  }\n");
        }
        source.push_str("}\n");

        let started = std::time::Instant::now();
        assert_eq!(sync_in(&[&source, &helpers]), [sync_at(&source, "q.sync { work() }")]);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn noDispatchSyncInAsync_WithSendableClosureParameterVariants_MatchesSwiftSemantics() {
        let inline_decls = [
            "func run(_ body: @Sendable () -> Void) {}\n",
            "func run(_ body: ((@Sendable () -> Void))) {}\n",
            "typealias Action = @Sendable () -> Void\nfunc run(_ body: Action) {}\n",
        ];
        for decl in inline_decls {
            let together_async = format!("{RUN_IN_ASYNC}{decl}");
            let together_sync = format!("{RUN_IN_SYNC}{decl}");
            assert_eq!(sync_in(&[RUN_IN_ASYNC, decl]), [sync_at(RUN_IN_ASYNC, "q.sync { work() }")], "cross: {decl}");
            assert_eq!(sync_in(&[&together_async]), [sync_at(&together_async, "q.sync { work() }")], "same: {decl}");
            assert_eq!(sync_in(&[RUN_IN_SYNC, decl]), Found::new(), "cross sync: {decl}");
            assert_eq!(sync_in(&[&together_sync]), Found::new(), "same sync: {decl}");
        }

        let escaping_decls = [
            "func run(_ body: @escaping @Sendable () -> Void) {}\n",
            "func run(_ body: @Sendable @escaping () -> Void) {}\n",
            "func run(_ body: (@Sendable () -> Void)?) {}\n",
            "func run(_ body: (@Sendable () -> Void)!) {}\n",
            "func run(_ body: Optional<@Sendable () -> Void>) {}\n",
            "func run(_ body: Swift.Optional<@Sendable () -> Void>) {}\n",
            "typealias Action = @Sendable () -> Void\nfunc run(_ body: @escaping Action) {}\n",
            "typealias OptAction = (@Sendable () -> Void)?\nfunc run(_ body: OptAction) {}\n",
            "typealias Loop = Loop\nfunc run(_ body: Loop) {}\n",
        ];
        for decl in escaping_decls {
            let together = format!("{RUN_IN_ASYNC}{decl}");
            assert_eq!(sync_in(&[RUN_IN_ASYNC, decl]), Found::new(), "cross: {decl}");
            assert_eq!(sync_in(&[&together]), Found::new(), "same: {decl}");
        }

        let async_decls = [
            "func run(_ body: @Sendable () async -> Void) async {}\n",
            "func run(_ body: @escaping @Sendable () async -> Void) {}\n",
            "func run(_ body: (@Sendable () async -> Void)?) {}\n",
            "func run(_ body: Optional<@Sendable () async -> Void>) {}\n",
            "typealias AsyncAction = @Sendable () async -> Void\nfunc run(_ body: AsyncAction) async {}\n",
        ];
        for decl in async_decls {
            let together_sync = format!("{RUN_IN_SYNC}{decl}");
            let together_async = format!("{RUN_IN_ASYNC}{decl}");
            assert_eq!(
                sync_in(&[RUN_IN_SYNC, decl]),
                [sync_at(RUN_IN_SYNC, "q.sync { work() }")],
                "cross sync: {decl}"
            );
            assert_eq!(sync_in(&[&together_sync]), [sync_at(&together_sync, "q.sync { work() }")], "same sync: {decl}");
            assert_eq!(
                sync_in(&[RUN_IN_ASYNC, decl]),
                [sync_at(RUN_IN_ASYNC, "q.sync { work() }")],
                "cross async: {decl}"
            );
            assert_eq!(
                sync_in(&[&together_async]),
                [sync_at(&together_async, "q.sync { work() }")],
                "same async: {decl}"
            );
        }
    }

    #[test]
    fn noSemaphoreAsyncBridge_WithSendableClosureParameters_MatchesSwiftSemantics() {
        let across = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  run {\n    done.wait()\n  }\n}\n";
        let sendable = "func run(_ body: @Sendable () -> Void) {}\n";
        let escaping = "func run(_ body: @escaping @Sendable () -> Void) {}\n";
        let optional = "func run(_ body: (@Sendable () -> Void)?) {}\n";

        let together_sendable = format!("{across}{sendable}");
        let together_escaping = format!("{across}{escaping}");
        let together_optional = format!("{across}{optional}");

        assert_eq!(bridge_in(&[across, sendable]), [bridge_at(across, "done", "done.wait()")]);
        assert_eq!(bridge_in(&[&together_sendable]), [bridge_at(&together_sendable, "done", "done.wait()")]);
        assert_eq!(bridge_in(&[across, escaping]), Found::new());
        assert_eq!(bridge_in(&[&together_escaping]), Found::new());
        assert_eq!(bridge_in(&[across, optional]), Found::new());
        assert_eq!(bridge_in(&[&together_optional]), Found::new());
    }

    #[test]
    fn noDispatchSyncInAsync_WithTheMainOption_ReportsMainAsyncAndWaitOutsideAsyncCode() {
        let deadlock = MAIN_SYNC_DEADLOCK.replace("`DispatchQueue.main.sync`", "`DispatchQueue.main.asyncAndWait`");
        let async_msg = SYNC_IN_ASYNC.replace("`sync`", "`asyncAndWait`");

        let direct = "func f(_ workItem: DispatchWorkItem) {\n  DispatchQueue.main.asyncAndWait { a() }\n  DispatchQueue.main.asyncAndWait(flags: .barrier) { b() }\n  DispatchQueue.main.asyncAndWait(execute: workItem)\n  Dispatch.DispatchQueue.main.asyncAndWait { c() }\n  let q = DispatchQueue.main\n  q.asyncAndWait { d() }\n}\n";
        let found = crate::module::settled_with(NoDispatchSyncInAsync, &[direct], Vec::new(), &main_option(true));
        assert_eq!(
            found_in(found.into_iter().next().unwrap()),
            [
                at(direct, "DispatchQueue.main.asyncAndWait { a() }", &deadlock),
                at(direct, "DispatchQueue.main.asyncAndWait(flags: .barrier) { b() }", &deadlock),
                at(direct, "DispatchQueue.main.asyncAndWait(execute: workItem)", &deadlock),
                at(direct, "Dispatch.DispatchQueue.main.asyncAndWait { c() }", &deadlock),
                at(direct, "q.asyncAndWait { d() }", &deadlock),
            ]
        );

        let in_async = "func f() async {\n  DispatchQueue.main.asyncAndWait { work() }\n}\n";
        let found_async =
            crate::module::settled_with(NoDispatchSyncInAsync, &[in_async], Vec::new(), &main_option(true));
        assert_eq!(
            found_in(found_async.into_iter().next().unwrap()),
            [at(in_async, "DispatchQueue.main.asyncAndWait { work() }", &async_msg)]
        );

        let other = "func f(_ q: DispatchQueue) {\n  q.asyncAndWait { a() }\n  DispatchQueue.global().asyncAndWait { b() }\n}\n";
        assert_eq!(found_with(&main_option(true), other), 0);
        assert_eq!(found_with(&main_option(false), direct), 0);
    }

    #[test]
    fn noDispatchSyncInAsync_WithMultipleTrailingClosuresInSameFile_MatchesFirstByForwardScan() {
        let both = "func run(_ first: () -> Void, second: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { a() }\n  } second: {\n    q.sync { b() }\n  }\n}\n";
        assert_eq!(sync_in(&[both]), [sync_at(both, "q.sync { a() }"), sync_at(both, "q.sync { b() }")]);

        let first_inline = "func run(first: () -> Void, second: @escaping () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { a() }\n  } second: {\n    q.sync { b() }\n  }\n}\n";
        assert_eq!(sync_in(&[first_inline]), [sync_at(first_inline, "q.sync { a() }")]);

        let first_escaping = "func run(first: @escaping () -> Void, second: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { a() }\n  } second: {\n    q.sync { b() }\n  }\n}\n";
        assert_eq!(sync_in(&[first_escaping]), [sync_at(first_escaping, "q.sync { b() }")]);

        let skip_default = "func run(a: Int = 0, first: () -> Void, second: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { a() }\n  } second: {}\n}\n";
        assert_eq!(sync_in(&[skip_default]), [sync_at(skip_default, "q.sync { a() }")]);

        let forward_not_mid = "func run(first: () -> Void = {}, mid: @escaping () -> Void = {}, second: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { a() }\n  } second: {}\n}\n";
        assert_eq!(sync_in(&[forward_not_mid]), [sync_at(forward_not_mid, "q.sync { a() }")]);

        let local_fn = "func f(_ q: DispatchQueue) async {\n  func run(_ first: () -> Void, second: @escaping () -> Void) {}\n  run {\n    q.sync { a() }\n  } second: {\n    q.sync { b() }\n  }\n}\n";
        assert_eq!(sync_in(&[local_fn]), [sync_at(local_fn, "q.sync { a() }")]);
        assert_eq!(found_with(&Options::default(), local_fn), 1);

        let async_first = "func run(first: @escaping () async -> Void, second: () -> Void) {}\nfunc f(_ q: DispatchQueue) {\n  run {\n    q.sync { a() }\n  } second: {\n    q.sync { b() }\n  }\n}\n";
        assert_eq!(sync_in(&[async_first]), [sync_at(async_first, "q.sync { a() }")]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithDefaultArgumentsInSameFile_MatchesClosureParametersSafely() {
        assert_sync_reports_only(
            &[
                "func run(_ body: () -> Void, flag: Bool = true) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n",
                "func run(a: Int = 0, body: () -> Void, b: Int = 0) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n",
                "func run(a: @escaping () -> Void = {}, b: Int = 0, c: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n",
                "func run(a: () -> Void, b: Int = 0) {}\nfunc f(_ q: DispatchQueue) async {\n  run(b: 1) {\n    q.sync { work() }\n  }\n}\n",
                "func run(_ body: () -> Void, flag: Bool = true) {}\nfunc f(_ q: DispatchQueue) async {\n  run({\n    q.sync { work() }\n  })\n}\n",
                "func run(x: Int = 0, _ body: () -> Void, flag: Bool = true) {}\nfunc f(_ q: DispatchQueue) async {\n  run({\n    q.sync { work() }\n  })\n}\n",
                "func run(_ xs: Int..., body: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run(1, 2) {\n    q.sync { work() }\n  }\n}\n",
                "func run(body: () -> Void, cond: @autoclosure () -> Bool = true) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n",
                "func run(x: Int = 0, x body: () -> Void) {}\nfunc f(_ q: DispatchQueue) async {\n  run(x: 1, x: {\n    q.sync { work() }\n  })\n}\n",
            ],
            "q.sync { work() }",
        );

        assert_sync_reports_nothing(&[
            "func run(_ body: @escaping () -> Void, second: () -> Void = {}) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n",
            "func run(a: () -> Void = {}, b: @escaping () -> Void = {}) {}\nfunc f(_ q: DispatchQueue) async {\n  run {\n    q.sync { work() }\n  }\n}\n",
        ]);
    }

    #[test]
    fn noDispatchSyncInAsync_WithManyFunctionsAndGenericParameters_FinishesInLinearTime() {
        use std::fmt::Write as _;
        let mut source = String::new();
        for number in 0..400 {
            let _ = writeln!(source, "func helper{number}<T{number}>(_ x: T{number}, _ body: () -> Void) {{ body() }}");
        }
        source.push_str("func f(_ q: DispatchQueue) async {\n");
        for number in 0..400 {
            let _ = writeln!(source, "  helper{number}({number}) {{ q.sync {{ work() }} }}");
        }
        source.push_str("}\n");

        let started = std::time::Instant::now();
        let found = sync_in(&[&source]);
        let elapsed = started.elapsed();

        assert_eq!(found.len(), 400);
        assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
    }

    fn sleep_in(sources: &[&str]) -> Found {
        found_in(crate::module::settled(NoBlockingSleepInAsync, sources).remove(0))
    }

    fn sleep_async_msg(callee: &str) -> String {
        format!(
            "Do not call `{callee}` in async code; it blocks a thread of the cooperative pool without suspending the task. Replace it with `try await Task.sleep(for: ...)`."
        )
    }

    fn sleep_main_msg(callee: &str) -> String {
        format!(
            "Do not call `{callee}` on `@MainActor`; it blocks the main thread. Move the work to an async context and replace it with `try await Task.sleep(for: ...)`."
        )
    }

    fn assert_sleep_async_only(sources: &[&str], text: &str, callee: &str) {
        let message = sleep_async_msg(callee);
        for source in sources {
            assert_eq!(sleep_in(&[source]), [at(source, text, &message)], "{source}");
        }
    }

    fn assert_sleep_main_only(sources: &[&str], text: &str, callee: &str) {
        let message = sleep_main_msg(callee);
        for source in sources {
            assert_eq!(sleep_in(&[source]), [at(source, text, &message)], "{source}");
        }
    }

    fn assert_sleep_nothing(sources: &[&str]) {
        for source in sources {
            assert_eq!(sleep_in(&[source]), Found::new(), "{source}");
        }
    }

    #[test]
    fn noBlockingSleepInAsync_IsPendingAndChecksEveryPathByDefault() {
        assert!(NoBlockingSleepInAsync.pending());
        assert!(NoBlockingSleepInAsync.default_exclude().is_empty());
    }

    #[test]
    fn noBlockingSleepInAsync_InAsyncFunctions_ReportsBareSleepCalls() {
        assert_sleep_async_only(
            &[
                "func f() async {\n  sleep(1)\n}\n",
                "func f() async throws {\n  _ = sleep(1)\n}\n",
                "func f() async {\n  if ready {\n    sleep(1)\n  }\n}\n",
                "struct S {\n  init() async {\n    sleep(1)\n  }\n}\n",
                "struct S {\n  var v: Int {\n    get async {\n      sleep(1)\n      return 1\n    }\n  }\n}\n",
                "actor A {\n  func f() async {\n    sleep(1)\n  }\n}\n",
                "@MainActor\nfunc f() async {\n  sleep(1)\n}\n",
                "@MainActor\nfinal class M {\n  nonisolated func f() async {\n    sleep(1)\n  }\n}\n",
            ],
            "sleep(1)",
            "sleep",
        );
        assert_sleep_async_only(
            &["func f() async {\n  usleep(1000)\n}\n", "func f() async {\n  _ = usleep(1000)\n}\n"],
            "usleep(1000)",
            "usleep",
        );
        assert_sleep_async_only(
            &["func f() async {\n  var ts = timespec(tv_sec: 0, tv_nsec: 1000)\n  nanosleep(&ts, nil)\n}\n"],
            "nanosleep(&ts, nil)",
            "nanosleep",
        );
    }

    #[test]
    fn noBlockingSleepInAsync_InAsyncFunctions_ReportsNanosleepWithRemainder() {
        let source = "func f() async {\n  var ts = timespec(tv_sec: 0, tv_nsec: 1000)\n  var rem = timespec(tv_sec: 0, tv_nsec: 0)\n  _ = nanosleep(&ts, &rem)\n}\n";
        assert_eq!(sleep_in(&[source]), [at(source, "nanosleep(&ts, &rem)", &sleep_async_msg("nanosleep"))]);
    }

    #[test]
    fn noBlockingSleepInAsync_WithModuleQualifiers_ReportsEachCall() {
        for module in ["Darwin", "Foundation", "Dispatch", "Glibc", "Musl", "Android"] {
            let sleep_call = format!("{module}.sleep(1)");
            let usleep_call = format!("{module}.usleep(500)");
            let nanosleep_call = format!("{module}.nanosleep(&ts, nil)");
            let source = format!(
                "func f() async {{\n  var ts = timespec(tv_sec: 0, tv_nsec: 1)\n  _ = {sleep_call}\n  _ = {usleep_call}\n  _ = {nanosleep_call}\n}}\n"
            );
            assert_eq!(
                sleep_in(&[&source]),
                [
                    at(&source, &sleep_call, &sleep_async_msg(&format!("{module}.sleep"))),
                    at(&source, &usleep_call, &sleep_async_msg(&format!("{module}.usleep"))),
                    at(&source, &nanosleep_call, &sleep_async_msg(&format!("{module}.nanosleep"))),
                ],
                "{module}"
            );
        }
    }

    #[test]
    fn noBlockingSleepInAsync_InTasksAndTaskGroupsAndAsyncClosures_ReportsTheCall() {
        assert_sleep_async_only(
            &[
                "func f() {\n  Task {\n    usleep(500)\n  }\n}\n",
                "func f() {\n  Task.detached {\n    usleep(500)\n  }\n}\n",
                "func f() {\n  Task.detached(priority: .low) {\n    usleep(500)\n  }\n}\n",
                "func f() {\n  Task { @MainActor in\n    usleep(500)\n  }\n}\n",
                "func f() async {\n  await withTaskGroup(of: Void.self) { group in\n    group.addTask {\n      usleep(500)\n    }\n  }\n}\n",
                "func f() async {\n  await withTaskGroup(of: Void.self) { group in\n    group.addTaskUnlessCancelled {\n      usleep(500)\n    }\n  }\n}\n",
                "func f() {\n  let run = { () async in\n    usleep(500)\n  }\n}\n",
                "func f() {\n  let run: () async -> Void = {\n    usleep(500)\n  }\n}\n",
                "await prepare()\nusleep(500)\n",
                "func f(_ items: [Int]) async {\n  items.forEach { _ in\n    usleep(500)\n  }\n}\n",
                "func f() async {\n  autoreleasepool {\n    usleep(500)\n  }\n}\n",
            ],
            "usleep(500)",
            "usleep",
        );
    }

    #[test]
    fn noBlockingSleepInAsync_WithInlineAndAsyncClosureParametersAcrossFiles_FollowsEffects() {
        let plain = "func run(_ body: () -> Void) {}\n";
        let sendable = "func run(_ body: @Sendable () -> Void) {}\n";
        let escaping = "func run(_ body: @escaping () -> Void) {}\n";
        let async_param = "func run(_ body: @escaping () async -> Void) {}\n";
        let in_async = "func f() async {\n  run {\n    sleep(1)\n  }\n}\n";
        let in_sync = "func f() {\n  run {\n    sleep(1)\n  }\n}\n";
        let in_main = "@MainActor\nfunc f() {\n  run {\n    sleep(1)\n  }\n}\n";

        assert_eq!(sleep_in(&[in_async, plain]), [at(in_async, "sleep(1)", &sleep_async_msg("sleep"))]);
        assert_eq!(sleep_in(&[in_async, sendable]), [at(in_async, "sleep(1)", &sleep_async_msg("sleep"))]);
        assert_eq!(sleep_in(&[in_async, escaping]), Found::new());
        assert_eq!(sleep_in(&[in_sync, async_param]), [at(in_sync, "sleep(1)", &sleep_async_msg("sleep"))]);
        assert_eq!(sleep_in(&[in_main, plain]), [at(in_main, "sleep(1)", &sleep_main_msg("sleep"))]);
        assert_eq!(sleep_in(&[in_main, escaping]), Found::new());
        assert_eq!(sleep_in(&[in_main, async_param]), [at(in_main, "sleep(1)", &sleep_async_msg("sleep"))]);
    }

    #[test]
    fn noBlockingSleepInAsync_InMainActorSynchronousContexts_ReportsMainThreadMessage() {
        assert_sleep_main_only(
            &[
                "@MainActor\nfunc f() {\n  sleep(1)\n}\n",
                "@MainActor\nfinal class M {\n  func f() {\n    sleep(1)\n  }\n}\n",
                "@MainActor\nstruct S {\n  init() {\n    sleep(1)\n  }\n}\n",
                "@MainActor\nstruct S {\n  var value: Int {\n    sleep(1)\n    return 1\n  }\n}\n",
                "@MainActor\nstruct S {\n  var value: Int {\n    get {\n      sleep(1)\n      return 1\n    }\n  }\n}\n",
                "@MainActor\nstruct S {\n  subscript(i: Int) -> Int {\n    sleep(1)\n    return i\n  }\n}\n",
                "@MainActor\nfinal class M {\n  isolated deinit {\n    sleep(1)\n  }\n}\n",
                "@MainActor\nfunc outer() {\n  func inner() {\n    sleep(1)\n  }\n  inner()\n}\n",
                "@MainActor\nextension String {\n  func f() {\n    sleep(1)\n  }\n}\n",
                "struct S {\n  @MainActor var value: Int {\n    sleep(1)\n    return 1\n  }\n}\n",
                "func f() {\n  let run = { @MainActor in\n    sleep(1)\n  }\n}\n",
                "func f() {\n  let run: @MainActor () -> Void = {\n    sleep(1)\n  }\n}\n",
                "@MainActor\nfunc f(_ items: [Int]) {\n  items.forEach { _ in\n    sleep(1)\n  }\n}\n",
                "@MainActor\nstruct S {}\nextension S {\n  func f() {\n    sleep(1)\n  }\n}\n",
            ],
            "sleep(1)",
            "sleep",
        );
    }

    #[test]
    fn noBlockingSleepInAsync_InExtensionOfMainActorTypeInAnotherFile_FollowsTypeIsolation() {
        let model = "@MainActor\nfinal class Model {}\n";
        let plain = "final class Model {}\n";
        let ext = "extension Model {\n  func f() {\n    sleep(1)\n  }\n}\n";
        let nonisolated_ext = "nonisolated extension Model {\n  func f() {\n    sleep(1)\n  }\n}\n";
        let other_actor_ext = "@DatabaseActor extension Model {\n  func f() {\n    sleep(1)\n  }\n}\n";

        assert_eq!(sleep_in(&[ext, model]), [at(ext, "sleep(1)", &sleep_main_msg("sleep"))]);
        assert_eq!(sleep_in(&[ext, plain]), Found::new());
        assert_eq!(sleep_in(&[nonisolated_ext, model]), Found::new());
        assert_eq!(sleep_in(&[other_actor_ext, model]), Found::new());
    }

    #[test]
    fn noBlockingSleepInAsync_InSwift6NonisolatedContexts_ReportsNothing() {
        assert_sleep_nothing(&[
            "func f() {\n  sleep(1)\n  usleep(1000)\n  var ts = timespec(tv_sec: 0, tv_nsec: 1)\n  nanosleep(&ts, nil)\n}\n",
            "let ts = timespec(tv_sec: 0, tv_nsec: 1)\nsleep(1)\nusleep(1000)\n",
            "func f() async {\n  DispatchQueue.global().async {\n    sleep(1)\n  }\n}\n",
            "actor A {\n  func f() {\n    sleep(1)\n  }\n}\n",
            "@MainActor\nfinal class M {\n  nonisolated func f() {\n    sleep(1)\n  }\n  nonisolated var value: Int {\n    sleep(1)\n    return 1\n  }\n  deinit {\n    sleep(1)\n  }\n  struct Nested {\n    func f() {\n      sleep(1)\n    }\n  }\n}\n",
            "func f() async {\n  let later: @Sendable () -> Void = {\n    sleep(1)\n  }\n  keep(later)\n}\n",
            "@MainActor\nfunc f() {\n  let later: @Sendable () -> Void = {\n    sleep(1)\n  }\n  keep(later)\n}\n",
            "func f() async {\n  func inner() {\n    sleep(1)\n  }\n  later(inner)\n}\n",
        ]);
    }

    #[test]
    fn noBlockingSleepInAsync_WithNonDarwinSleepCalls_ReportsNothing() {
        assert_sleep_nothing(&[
            "func f() async throws {\n  try await Task.sleep(for: .seconds(1))\n  try await Task.sleep(nanoseconds: 1_000)\n}\n",
            "func f() async {\n  obj.sleep(1)\n  self.sleep(1)\n  clock.usleep(100)\n  timer.nanosleep(&ts, nil)\n  MyDarwin.sleep(1)\n  obj.Thread.sleep(forTimeInterval: 1)\n}\n",
            "func f() async {\n  sleep(seconds: 1)\n  usleep(microseconds: 100)\n  nanosleep(&ts)\n  sleep()\n  sleep(1, 2)\n  Thread.sleep(1)\n  Thread.sleep(seconds: 1)\n  Thread.sleep(forTimeInterval: 1, extra: 2)\n  Thread.sleep(forTimeInterval: 1) {}\n  let fn = sleep\n  let threadFn = Thread.sleep\n  use(fn, threadFn)\n}\n",
            "func f() async {\n  let text = \"sleep(1) usleep(1) nanosleep(&ts, nil) Thread.sleep(forTimeInterval: 1)\"\n  // sleep(1)\n  /* usleep(1) */\n  use(text)\n}\n",
        ]);
    }

    #[test]
    fn noBlockingSleepInAsync_WithThreadSleep_ReportsInAsyncAndMainActorOnly() {
        let interval = "func f() async {\n  Thread.sleep(forTimeInterval: 1)\n}\n";
        let until = "func f() async {\n  Thread.sleep(until: .distantFuture)\n}\n";
        let qualified_interval = "func f() async {\n  Foundation.Thread.sleep(forTimeInterval: 1)\n}\n";
        let qualified_until = "@MainActor\nfunc f() {\n  Foundation.Thread.sleep(until: .distantFuture)\n}\n";
        let sync =
            "func f() {\n  Thread.sleep(forTimeInterval: 1)\n  Foundation.Thread.sleep(until: .distantFuture)\n}\n";
        let shadowed_same = "struct Thread {\n  static func sleep(forTimeInterval: Double) {}\n}\nfunc f() async {\n  Thread.sleep(forTimeInterval: 1)\n}\n";
        let shadowed_other = "struct Thread {\n  static func sleep(forTimeInterval: Double) {}\n}\n";
        let shadowed_foundation = "struct Foundation {\n  enum Thread {\n    static func sleep(forTimeInterval: Double) {}\n  }\n}\nfunc f() async {\n  Foundation.Thread.sleep(forTimeInterval: 1)\n}\n";

        assert_sleep_async_only(&[interval], "Thread.sleep(forTimeInterval: 1)", "Thread.sleep");
        assert_sleep_async_only(&[until], "Thread.sleep(until: .distantFuture)", "Thread.sleep");
        assert_sleep_async_only(
            &[qualified_interval],
            "Foundation.Thread.sleep(forTimeInterval: 1)",
            "Foundation.Thread.sleep",
        );
        assert_sleep_main_only(
            &[qualified_until],
            "Foundation.Thread.sleep(until: .distantFuture)",
            "Foundation.Thread.sleep",
        );
        assert_sleep_nothing(&[sync, shadowed_same, shadowed_foundation]);
        assert_eq!(sleep_in(&[interval, shadowed_other]), Found::new());
    }

    #[test]
    fn noBlockingSleepInAsync_WithShadowedSleepOrModule_ReportsNothingForShadowedSpelling() {
        let local_fn = "func f() async {\n  func sleep(_ x: UInt32) {}\n  sleep(1)\n}\n";
        let local_with_darwin = "func f() async {\n  func sleep(_ x: UInt32) {}\n  sleep(1)\n  Darwin.sleep(1)\n}\n";
        let param = "func f(sleep: (Int) -> Void) async {\n  sleep(1)\n}\n";
        let member = "struct S {\n  func sleep(_ x: Int) {}\n  func f() async {\n    sleep(1)\n  }\n}\n";
        let same_file_global = "func sleep(_ x: UInt32) {}\nfunc f() async {\n  sleep(1)\n}\n";
        let generic_param = "func f<sleep>(_ x: sleep) async {\n  sleep(1)\n}\n";
        let shadow_darwin_same =
            "struct Darwin {\n  static func sleep(_ x: Int) {}\n}\nfunc f() async {\n  Darwin.sleep(1)\n}\n";
        let bare_call = "func f() async {\n  sleep(1)\n}\n";
        let other_file_global = "func sleep(_ x: UInt32) {}\n";
        let ext_call = "extension S {\n  func f() async {\n    sleep(1)\n  }\n}\n";
        let other_file_member = "struct S {\n  func sleep(_ x: Int) {}\n}\n";
        let darwin_call = "func f() async {\n  Darwin.sleep(1)\n}\n";
        let other_file_darwin = "enum Darwin {\n  static func sleep(_ x: Int) {}\n}\n";

        assert_sleep_nothing(&[local_fn, param, member, same_file_global, generic_param, shadow_darwin_same]);
        assert_eq!(
            sleep_in(&[local_with_darwin]),
            [at(local_with_darwin, "Darwin.sleep(1)", &sleep_async_msg("Darwin.sleep"))]
        );
        assert_eq!(sleep_in(&[bare_call, other_file_global]), Found::new());
        assert_eq!(sleep_in(&[ext_call, other_file_member]), Found::new());
        assert_eq!(sleep_in(&[darwin_call, other_file_darwin]), Found::new());
    }

    #[test]
    fn noBlockingSleepInAsync_WithConditionalCompilationAndStringInterpolation_ReportsTheCall() {
        let cond = "func f() async {\n#if DEBUG\n  sleep(1)\n#endif\n}\n";
        let interp = "func f() async {\n  print(\"\\(sleep(1))\")\n}\n";

        assert_eq!(sleep_in(&[cond]), [at(cond, "sleep(1)", &sleep_async_msg("sleep"))]);
        assert_eq!(sleep_in(&[interp]), [at(interp, "sleep(1)", &sleep_async_msg("sleep"))]);
    }

    fn process_in(sources: &[&str]) -> Found {
        found_in(crate::module::settled(NoBlockingProcessInAsync, sources).remove(0))
    }

    fn process_async_msg(callee: &str) -> String {
        format!(
            "Do not call `{callee}()` in async code; it blocks a thread of the cooperative pool until the process exits or reaches EOF. Read asynchronously via `readabilityHandler` or `FileHandle.bytes`, and wait via `terminationHandler` or a continuation."
        )
    }

    fn process_main_msg(callee: &str) -> String {
        format!(
            "Do not call `{callee}()` on `@MainActor`; it blocks the main thread until the process exits or reaches EOF. Move the work off the main actor or use async I/O (`readabilityHandler`, `terminationHandler`, or `FileHandle.bytes`)."
        )
    }

    #[test]
    fn noBlockingProcessInAsync_IsPendingAndExcludesTestFilesByDefault() {
        assert!(NoBlockingProcessInAsync.pending());
        assert_eq!(NoBlockingProcessInAsync.default_exclude(), ["**/*Tests.swift", "**/Tests/**", "**/*Tests/**"]);
    }

    #[test]
    fn noBlockingProcessInAsync_ExamplesMatchExpectedFindings() {
        let examples = NoBlockingProcessInAsync.examples();
        assert!(!examples.valid.is_empty());
        assert!(!examples.invalid.is_empty());
        for valid in &examples.valid {
            assert_eq!(process_in(&[valid]), Found::new(), "{valid}");
        }
        for invalid in &examples.invalid {
            assert!(!process_in(&[invalid]).is_empty(), "{invalid}");
        }
    }

    #[test]
    fn noBlockingProcessInAsync_WaitUntilExit_ReportsInAsyncTaskAndMainActor() {
        let local_async = "import Foundation\nfunc run() async {\n  let p = Process()\n  p.waitUntilExit()\n}\n";
        let qualified_async =
            "import Foundation\nfunc run() async {\n  let p = Foundation.Process()\n  p.waitUntilExit()\n}\n";
        let direct_async = "import Foundation\nfunc run() async {\n  Process().waitUntilExit()\n}\n";
        let param_async = "import Foundation\nfunc run(_ p: Process) async {\n  p.waitUntilExit()\n}\n";
        let opt_param_async = "import Foundation\nfunc run(_ p: Process?) async {\n  p?.waitUntilExit()\n}\n";
        let prop_async = "import Foundation\nfinal class Runner {\n  let p = Process()\n  func run() async {\n    self.p.waitUntilExit()\n  }\n}\n";
        let in_task = "import Foundation\nfunc run(_ p: Process) {\n  Task {\n    p.waitUntilExit()\n  }\n}\n";
        let in_detached =
            "import Foundation\nfunc run(_ p: Process) {\n  Task.detached {\n    p.waitUntilExit()\n  }\n}\n";
        let in_main = "import Foundation\n@MainActor\nfunc run(_ p: Process) {\n  p.waitUntilExit()\n}\n";
        let in_group = "import Foundation\nfunc run(_ p: Process) async {\n  await withTaskGroup(of: Void.self) { group in\n    group.addTask {\n      p.waitUntilExit()\n    }\n  }\n}\n";
        let grouped = "import Foundation\nfunc run() async {\n  let p = (Process())\n  p.waitUntilExit()\n}\n";
        let process_run = "import Foundation\nfunc run(url: URL) async throws {\n  let p = try Process.run(url, arguments: [])\n  p.waitUntilExit()\n}\n";
        let launched = "import Foundation\nfunc run() async {\n  let p = Process.launchedProcess(launchPath: \"/bin/ls\", arguments: [])\n  p.waitUntilExit()\n}\n";

        let async_msg = process_async_msg("Process.waitUntilExit");
        assert_eq!(process_in(&[local_async]), [at(local_async, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[qualified_async]), [at(qualified_async, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[direct_async]), [at(direct_async, "Process().waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[param_async]), [at(param_async, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[opt_param_async]), [at(opt_param_async, "p?.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[prop_async]), [at(prop_async, "self.p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[in_task]), [at(in_task, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[in_detached]), [at(in_detached, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[in_group]), [at(in_group, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[grouped]), [at(grouped, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[process_run]), [at(process_run, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(process_in(&[launched]), [at(launched, "p.waitUntilExit()", &async_msg)]);
        assert_eq!(
            process_in(&[in_main]),
            [at(in_main, "p.waitUntilExit()", &process_main_msg("Process.waitUntilExit"))]
        );
    }

    #[test]
    fn noBlockingProcessInAsync_FileHandleReads_ReportsInAsyncTaskAndMainActor() {
        let pipe_read = "import Foundation\nfunc run() async -> Data {\n  let pipe = Pipe()\n  return pipe.fileHandleForReading.readDataToEndOfFile()\n}\n";
        let pipe_alias = "import Foundation\nfunc run() async throws -> Data? {\n  let pipe = Pipe()\n  let handle = pipe.fileHandleForReading\n  return try handle.readToEnd()\n}\n";
        let pipe_direct =
            "import Foundation\nfunc run() async throws -> Data? {\n  try Pipe().fileHandleForReading.readToEnd()\n}\n";
        let pipe_qualified = "import Foundation\nfunc run() async -> Data {\n  let pipe = Foundation.Pipe()\n  return pipe.fileHandleForReading.readDataToEndOfFile()\n}\n";
        let stdin_read =
            "import Foundation\nfunc run() async -> Data {\n  FileHandle.standardInput.readDataToEndOfFile()\n}\n";
        let stdin_qualified = "import Foundation\nfunc run() async throws -> Data? {\n  try Foundation.FileHandle.standardInput.readToEnd()\n}\n";
        let pipe_main = "import Foundation\n@MainActor\nfunc run(_ pipe: Pipe) {\n  _ = pipe.fileHandleForReading.readDataToEndOfFile()\n}\n";
        let pipe_task = "import Foundation\nfunc run(_ pipe: Pipe) {\n  Task {\n    _ = try pipe.fileHandleForReading.readToEnd()\n  }\n}\n";
        let pipe_detached = "import Foundation\nfunc run(_ pipe: Pipe) {\n  Task.detached {\n    _ = pipe.fileHandleForReading.readDataToEndOfFile()\n  }\n}\n";

        let data_async = process_async_msg("FileHandle.readDataToEndOfFile");
        let end_async = process_async_msg("FileHandle.readToEnd");
        let data_main = process_main_msg("FileHandle.readDataToEndOfFile");

        assert_eq!(
            process_in(&[pipe_read]),
            [at(pipe_read, "pipe.fileHandleForReading.readDataToEndOfFile()", &data_async)]
        );
        assert_eq!(process_in(&[pipe_alias]), [at(pipe_alias, "handle.readToEnd()", &end_async)]);
        assert_eq!(
            process_in(&[pipe_direct]),
            [at(pipe_direct, "Pipe().fileHandleForReading.readToEnd()", &end_async)]
        );
        assert_eq!(
            process_in(&[pipe_qualified]),
            [at(pipe_qualified, "pipe.fileHandleForReading.readDataToEndOfFile()", &data_async)]
        );
        assert_eq!(
            process_in(&[stdin_read]),
            [at(stdin_read, "FileHandle.standardInput.readDataToEndOfFile()", &data_async)]
        );
        assert_eq!(
            process_in(&[stdin_qualified]),
            [at(stdin_qualified, "Foundation.FileHandle.standardInput.readToEnd()", &end_async)]
        );
        assert_eq!(
            process_in(&[pipe_main]),
            [at(pipe_main, "pipe.fileHandleForReading.readDataToEndOfFile()", &data_main)]
        );
        assert_eq!(process_in(&[pipe_task]), [at(pipe_task, "pipe.fileHandleForReading.readToEnd()", &end_async)]);
        assert_eq!(
            process_in(&[pipe_detached]),
            [at(pipe_detached, "pipe.fileHandleForReading.readDataToEndOfFile()", &data_async)]
        );
    }

    #[test]
    fn noBlockingProcessInAsync_ValidAndShadowedCases_ReportsNothing() {
        let regular_file_handle = "import Foundation\nfunc run(url: URL) async throws -> Data? {\n  let handle = try FileHandle(forReadingFrom: url)\n  return try handle.readToEnd()\n}\n";
        let unknown_file_handle_param =
            "import Foundation\nfunc run(_ handle: FileHandle) async throws -> Data? {\n  try handle.readToEnd()\n}\n";
        let null_device_read =
            "import Foundation\nfunc run() async -> Data {\n  FileHandle.nullDevice.readDataToEndOfFile()\n}\n";
        let sync_proc = "import Foundation\nfunc run() {\n  let p = Process()\n  p.waitUntilExit()\n}\n";
        let sync_pipe = "import Foundation\nfunc run() -> Data {\n  let pipe = Pipe()\n  return pipe.fileHandleForReading.readDataToEndOfFile()\n}\n";
        let dispatch_bg = "import Foundation\nfunc run(_ p: Process, _ h: FileHandle) async {\n  DispatchQueue.global().async {\n    p.waitUntilExit()\n    _ = h.readDataToEndOfFile()\n    _ = try? h.readToEnd()\n  }\n}\n";
        let nonisolated_method = "import Foundation\n@MainActor\nfinal class M {\n  nonisolated func run(_ p: Process) {\n    p.waitUntilExit()\n  }\n}\n";
        let custom_proc = "struct MyProcess {\n  func waitUntilExit() {}\n}\nfunc run() async {\n  let p = MyProcess()\n  p.waitUntilExit()\n}\n";
        let custom_reader = "struct MyReader {\n  func readDataToEndOfFile() -> [UInt8] { [] }\n  func readToEnd() -> [UInt8] { [] }\n}\nfunc run(_ r: MyReader) async {\n  _ = r.readDataToEndOfFile()\n  _ = r.readToEnd()\n}\n";
        let with_args = "import Foundation\nfunc run(_ p: Process, _ h: FileHandle) async {\n  p.waitUntilExit(1)\n  _ = h.readToEnd(limit: 10)\n}\n";
        let shadowed_proc_same = "struct Process {\n  func waitUntilExit() {}\n}\nfunc run() async {\n  let p = Process()\n  p.waitUntilExit()\n}\n";
        let shadowed_proc_other = "struct Process {\n  func waitUntilExit() {}\n}\n";
        let proc_call = "import Foundation\nfunc run() async {\n  let p = Process()\n  p.waitUntilExit()\n}\n";
        let shadowed_pipe_same = "struct Pipe {\n  struct H {\n    func readDataToEndOfFile() -> [UInt8] { [] }\n  }\n  let fileHandleForReading = H()\n}\nfunc run() async {\n  let pipe = Pipe()\n  _ = pipe.fileHandleForReading.readDataToEndOfFile()\n}\n";
        let shadowed_pipe_other = "struct Pipe {\n  struct H {\n    func readDataToEndOfFile() -> [UInt8] { [] }\n  }\n  let fileHandleForReading = H()\n}\n";
        let pipe_call = "import Foundation\nfunc run() async {\n  let pipe = Pipe()\n  _ = pipe.fileHandleForReading.readDataToEndOfFile()\n}\n";
        let shadowed_handle_same = "struct FileHandle {\n  func readToEnd() -> [UInt8] { [] }\n}\nfunc run(_ h: FileHandle) async {\n  _ = h.readToEnd()\n}\n";
        let shadowed_foundation_same = "enum Foundation {\n  struct Process {\n    func waitUntilExit() {}\n  }\n}\nfunc run() async {\n  Foundation.Process().waitUntilExit()\n}\n";
        let inner_shadow = "import Foundation\nfunc run() {\n  let p = Process()\n  Task {\n    let p = Other()\n    p.waitUntilExit()\n  }\n}\n";
        let in_string = "import Foundation\nfunc run() async {\n  let s = \"Process().waitUntilExit()\"\n  use(s)\n}\n";
        let local_proc_still_flags_qualified = "struct Process {\n  func waitUntilExit() {}\n}\nfunc run() async {\n  Process().waitUntilExit()\n  Foundation.Process().waitUntilExit()\n}\n";

        for src in [
            regular_file_handle,
            unknown_file_handle_param,
            null_device_read,
            sync_proc,
            sync_pipe,
            dispatch_bg,
            nonisolated_method,
            custom_proc,
            custom_reader,
            with_args,
            shadowed_proc_same,
            shadowed_pipe_same,
            shadowed_handle_same,
            shadowed_foundation_same,
            inner_shadow,
            in_string,
        ] {
            assert_eq!(process_in(&[src]), Found::new(), "{src}");
        }
        assert_eq!(process_in(&[proc_call, shadowed_proc_other]), Found::new());
        assert_eq!(process_in(&[pipe_call, shadowed_pipe_other]), Found::new());
        assert_eq!(
            process_in(&[local_proc_still_flags_qualified]),
            [at(
                local_proc_still_flags_qualified,
                "Foundation.Process().waitUntilExit()",
                &process_async_msg("Process.waitUntilExit")
            )]
        );
    }

    fn escape_in(sources: &[&str]) -> Found {
        found_in(crate::module::settled(NoIsolationEscapeHatch, sources).remove(0))
    }

    fn escape_with(options: &Options, sources: &[&str]) -> Found {
        found_in(crate::module::settled_with(NoIsolationEscapeHatch, sources, Vec::new(), options).remove(0))
    }

    fn escape_options(nonisolated_unsafe: bool, assume_isolated: bool, preconcurrency_import: bool) -> Options {
        let mut values = std::collections::BTreeMap::new();
        values.insert("check_nonisolated_unsafe".to_string(), toml::Value::Boolean(nonisolated_unsafe));
        values.insert("check_assume_isolated".to_string(), toml::Value::Boolean(assume_isolated));
        values.insert("check_preconcurrency_import".to_string(), toml::Value::Boolean(preconcurrency_import));
        Options::from_values(values)
    }

    #[test]
    fn noIsolationEscapeHatch_IsOffByDefaultAndNotPending() {
        assert!(!NoIsolationEscapeHatch.on_by_default());
        assert!(!NoIsolationEscapeHatch.pending());
    }

    #[test]
    fn noIsolationEscapeHatch_ExamplesMatchExpectedFindings() {
        let examples = NoIsolationEscapeHatch.examples();
        assert!(!examples.valid.is_empty());
        assert!(!examples.invalid.is_empty());
        for valid in &examples.valid {
            assert_eq!(escape_in(&[valid]), Found::new(), "{valid}");
        }
        for invalid in &examples.invalid {
            assert!(!escape_in(&[invalid]).is_empty(), "{invalid}");
        }
    }

    #[test]
    fn noIsolationEscapeHatch_ReportsAllThreePatternsByDefault() {
        let source = "@preconcurrency import Foundation\n\nnonisolated(unsafe) var globalCount = 0\n\nfinal class C {\n  nonisolated ( unsafe ) static var cache = 0\n}\n\nfunc read() -> Int {\n  let a = MainActor.assumeIsolated { 1 }\n  let b = _Concurrency.MainActor.assumeIsolated { 2 }\n  return a + b\n}\n";
        let found = escape_in(&[source]);
        let unqualified_start = source.find("= MainActor.assumeIsolated").unwrap() + 2;
        let unqualified_end = unqualified_start + "MainActor.assumeIsolated".len();

        assert_eq!(
            found,
            [
                at(
                    source,
                    "@preconcurrency",
                    "Avoid `@preconcurrency import`; it silences Sendable diagnostics from the imported module. Adopt strict concurrency annotations or remove `@preconcurrency` once the dependency is updated."
                ),
                at(
                    source,
                    "nonisolated(unsafe)",
                    "Avoid `nonisolated(unsafe)`; isolate the state with an actor, protect it with a lock/Mutex, or prove `Sendable` conformance instead."
                ),
                at(
                    source,
                    "nonisolated ( unsafe )",
                    "Avoid `nonisolated(unsafe)`; isolate the state with an actor, protect it with a lock/Mutex, or prove `Sendable` conformance instead."
                ),
                (
                    unqualified_start,
                    unqualified_end,
                    "Avoid `MainActor.assumeIsolated`; it traps at runtime if called off the main actor. Isolate the caller with `@MainActor` or hop asynchronously with `await MainActor.run { ... }`.".to_string()
                ),
                at(
                    source,
                    "_Concurrency.MainActor.assumeIsolated",
                    "Avoid `_Concurrency.MainActor.assumeIsolated`; it traps at runtime if called off the main actor. Isolate the caller with `@MainActor` or hop asynchronously with `await MainActor.run { ... }`."
                ),
            ]
        );
    }

    #[test]
    fn noIsolationEscapeHatch_OptionsDisableEachCheckIndependently() {
        let source = "@preconcurrency import Foundation\nnonisolated(unsafe) var x = 0\nfunc f() -> Int { MainActor.assumeIsolated { 1 } }\n";

        let only_unsafe = escape_with(&escape_options(true, false, false), &[source]);
        assert_eq!(
            only_unsafe,
            [at(
                source,
                "nonisolated(unsafe)",
                "Avoid `nonisolated(unsafe)`; isolate the state with an actor, protect it with a lock/Mutex, or prove `Sendable` conformance instead."
            )]
        );

        let only_assume = escape_with(&escape_options(false, true, false), &[source]);
        assert_eq!(
            only_assume,
            [at(
                source,
                "MainActor.assumeIsolated",
                "Avoid `MainActor.assumeIsolated`; it traps at runtime if called off the main actor. Isolate the caller with `@MainActor` or hop asynchronously with `await MainActor.run { ... }`."
            )]
        );

        let only_preconcurrency = escape_with(&escape_options(false, false, true), &[source]);
        assert_eq!(
            only_preconcurrency,
            [at(
                source,
                "@preconcurrency",
                "Avoid `@preconcurrency import`; it silences Sendable diagnostics from the imported module. Adopt strict concurrency annotations or remove `@preconcurrency` once the dependency is updated."
            )]
        );

        let none = escape_with(&escape_options(false, false, false), &[source]);
        assert_eq!(none, Found::new());
    }

    #[test]
    fn noIsolationEscapeHatch_ValidAndShadowedCases_ReportsNothing() {
        let valid = "import Foundation\n\nnonisolated func plain() -> Int { 1 }\nnonisolated(nonsending) func nonsending() async -> Int { 2 }\n@preconcurrency protocol Legacy {}\n@preconcurrency func legacyFn() {}\n\nfunc run() async {\n  await MainActor.run { }\n}\n\nlet text = \"@preconcurrency import Foo nonisolated(unsafe) var a = 0 MainActor.assumeIsolated { }\"\n";
        let shadowed_same = "struct MainActor {\n  static func assumeIsolated<T>(_ body: () -> T) -> T { body() }\n}\nfunc f() -> Int { MainActor.assumeIsolated { 1 } }\n";
        let assume_call = "func f() -> Int { MainActor.assumeIsolated { 1 } }\n";
        let shadowed_other =
            "struct MainActor {\n  static func assumeIsolated<T>(_ body: () -> T) -> T { body() }\n}\n";

        assert_eq!(escape_in(&[valid]), Found::new());
        assert_eq!(escape_in(&[shadowed_same]), Found::new());
        assert_eq!(escape_in(&[assume_call, shadowed_other]), Found::new());
    }

    #[test]
    fn noBlockingProcessInAsync_TypeAnnotatedPipeHandleAndStdin_Reports() {
        let annotated_pipe = "import Foundation\nfunc run() async throws -> Data? {\n  let pipe = Pipe()\n  let handle: FileHandle = pipe.fileHandleForReading\n  return try handle.readToEnd()\n}\n";
        let annotated_stdin = "import Foundation\nfunc run() async -> Data {\n  let stdin: FileHandle = .standardInput\n  return stdin.readDataToEndOfFile()\n}\n";
        let optional_pipe = "import Foundation\nfunc run(_ pipe: Pipe?) async throws -> Data? {\n  try pipe?.fileHandleForReading.readToEnd()\n}\n";
        let annotated_regular = "import Foundation\nfunc run(url: URL) async throws -> Data? {\n  let fh: FileHandle = try FileHandle(forReadingFrom: url)\n  return try fh.readToEnd()\n}\n";

        let end_async = process_async_msg("FileHandle.readToEnd");
        let data_async = process_async_msg("FileHandle.readDataToEndOfFile");

        assert_eq!(process_in(&[annotated_pipe]), [at(annotated_pipe, "handle.readToEnd()", &end_async)]);
        assert_eq!(process_in(&[annotated_stdin]), [at(annotated_stdin, "stdin.readDataToEndOfFile()", &data_async)]);
        assert_eq!(
            process_in(&[optional_pipe]),
            [at(optional_pipe, "pipe?.fileHandleForReading.readToEnd()", &end_async)]
        );
        assert_eq!(process_in(&[annotated_regular]), Found::new());
    }

    #[test]
    fn noIsolationEscapeHatch_LocalNonisolatedUnsafeLetAndSwiftQualifiedMainActor_Reports() {
        let source = "func run() -> Int {\n  nonisolated(unsafe) var localVar = 0\n  nonisolated(unsafe) let localLet = 1\n  localVar += localLet\n  return Swift.MainActor.assumeIsolated { localVar }\n}\n";
        let found = escape_in(&[source]);
        let first_unsafe = source.find("nonisolated(unsafe)").unwrap();
        let second_unsafe = source[first_unsafe + 1..].find("nonisolated(unsafe)").unwrap() + first_unsafe + 1;
        let unsafe_msg = "Avoid `nonisolated(unsafe)`; isolate the state with an actor, protect it with a lock/Mutex, or prove `Sendable` conformance instead.";

        assert_eq!(
            found,
            [
                (first_unsafe, first_unsafe + "nonisolated(unsafe)".len(), unsafe_msg.to_string()),
                (second_unsafe, second_unsafe + "nonisolated(unsafe)".len(), unsafe_msg.to_string()),
                at(
                    source,
                    "Swift.MainActor.assumeIsolated",
                    "Avoid `Swift.MainActor.assumeIsolated`; it traps at runtime if called off the main actor. Isolate the caller with `@MainActor` or hop asynchronously with `await MainActor.run { ... }`."
                ),
            ]
        );
    }

    #[test]
    fn noBlockingSleepInAsync_WithManyChainedMemberCallsAndTaskSleep_StaysFast() {
        let mut source =
            String::from("func run(_ a: Builder) async throws {\n  try await Task.sleep(for: .seconds(1))\n");
        for _ in 0..500 {
            source.push_str("  _ = a.b().c().d().e().f().g()\n");
        }
        source.push_str("}\n");

        let started = std::time::Instant::now();
        let found = crate::module::settled(NoBlockingSleepInAsync, &[&source]);
        let elapsed = started.elapsed();

        assert!(found[0].is_empty(), "{:?}", found[0]);
        assert!(elapsed.as_secs() < 3, "took {elapsed:?}");
    }

    #[test]
    fn noIsolationEscapeHatch_WithManyMainActorDeclsAndMemberAccesses_StaysFast() {
        use std::fmt::Write as _;
        let mut source = String::from("@MainActor final class Holder {\n");
        for index in 0..1000 {
            let _ = writeln!(source, "  func f{index}(_ x: A) {{ _ = x.a.b.c }}");
        }
        source.push_str("}\n");

        let started = std::time::Instant::now();
        let found = escape_in(&[&source]);
        let elapsed = started.elapsed();

        assert_eq!(found, Found::new());
        assert!(elapsed.as_secs() < 3, "took {elapsed:?}");
    }
}
