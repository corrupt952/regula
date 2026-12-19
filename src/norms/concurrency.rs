use super::lint::enclosing_decl;
use super::nodes::{accessed_member, bare, code_slice, node_range, node_text, owner, reassigned, report_use, uses_of};
use super::safety::{receiver_type, task_closure};
use super::strings;
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::project::{Family, Introduced, Version};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::TokenKind;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};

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
        group: Concurrency,
        description: "Await a `Task`'s result instead of blocking on a `DispatchSemaphore` that the `Task` signals; the semaphore hides the dependency from Swift concurrency's runtime, and the blocked thread can starve the pool the `Task` runs on (a local semaphore created, signalled by a `Task` and waited on in one synchronous function or closure; test files are left out by default)",
        known_problems: &[
            "Only a semaphore declared as a local `let` or never-reassigned `var` in the same function or closure as the `wait` is followed; a semaphore stored in a property or passed in as a parameter goes unreported.",
        ],
        references: &["https://developer.apple.com/videos/play/wwdc2021/10254/"],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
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
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((name, semaphore)) = semaphore_call(file, call, &["wait"]) else { continue };
            let Some(scope) = owner(file, call).filter(|&scope| is_synchronous_scope(file, scope)) else { continue };
            if !declared_in(file, semaphore, scope) || !signalled_by_task(file, semaphore, name, scope) {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(
                start,
                end,
                format!(
                    "Do not block on `{name}` for work a `Task` signals; make the caller `async` and await the work, or bridge with `withCheckedContinuation`."
                ),
            );
            reporter.unless(Query::Global("DispatchSemaphore".to_string()));
            reporter.unless(Query::Global("Task".to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func load() -> Int {\n  let semaphore = DispatchSemaphore(value: 0)\n  var result = 0\n  DispatchQueue.global().async {\n    result = compute()\n    semaphore.signal()\n  }\n  semaphore.wait()\n  return result\n}",
                "func load() -> Int {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task { await run() }\n  semaphore.wait()\n  return 1\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n}",
                "func load(_ semaphore: DispatchSemaphore) {\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "final class Loader {\n  let semaphore = DispatchSemaphore(value: 0)\n  func load() {\n    Task {\n      await run()\n      semaphore.signal()\n    }\n    semaphore.wait()\n  }\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  DispatchQueue.global().async {\n    semaphore.wait()\n  }\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  let other = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    other.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  let text = \"semaphore.wait()\"\n  use(text)\n}",
                "struct DispatchSemaphore {\n  func wait() {}\n  func signal() {}\n}\nfunc load() {\n  let semaphore = DispatchSemaphore()\n  Task {\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  struct Task {\n    init(_ work: () -> Void) {}\n  }\n  Task {\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  var semaphore = DispatchSemaphore(value: 0)\n  Task {\n    semaphore.signal()\n  }\n  semaphore = DispatchSemaphore(value: 1)\n  semaphore.wait()\n}",
            ]),
            invalid: strings(&[
                "func load() -> Int {\n  let semaphore = DispatchSemaphore(value: 0)\n  var result = 0\n  Task {\n    result = await compute()\n    semaphore.signal()\n  }\n  semaphore.wait()\n  return result\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task.detached {\n    await run()\n    semaphore.signal()\n  }\n  _ = semaphore.wait(timeout: .now() + 5)\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    defer { semaphore.signal() }\n    await run()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task(priority: .high) {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await withTaskGroup(of: Int.self) { group in\n      group.addTask { 1 }\n    }\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
                "func load() {\n  let run = {\n    let semaphore = DispatchSemaphore(value: 0)\n    Task {\n      await work()\n      semaphore.signal()\n    }\n    semaphore.wait()\n  }\n  run()\n}",
                "func load() {\n  var semaphore = DispatchSemaphore(value: 0)\n  Task {\n    await run()\n    semaphore.signal()\n  }\n  semaphore.wait()\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn semaphore_call<'a>(file: &'a SourceFile, call: usize, members: &[&str]) -> Option<(&'a str, usize)> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    if !accessed_member(file, callee).is_some_and(|member| members.contains(&member)) {
        return None;
    }
    let base = syntax.children(callee).first()?;
    if syntax.kind(base) != NodeKind::DeclReferenceExpr {
        return None;
    }
    let name = bare(node_text(file, base).trim());
    let declared = file.bindings().declared_by(name, syntax.nodes[base].start as usize)?;
    is_local_semaphore(file, declared, name).then_some((name, declared))
}

fn is_local_semaphore(file: &SourceFile, declared: usize, name: &str) -> bool {
    let decl = &file.decls[declared];
    if !matches!(decl.kind, DeclKind::Let | DeclKind::Var) || decl.context != Context::CodeBody {
        return false;
    }
    let syntax = &file.syntax;
    let creates = file.bound_of(decl).iter().any(|bound| {
        bare(file.token_text(bound.token)) == name
            && bound.value.is_some_and(|value| {
                let callee = (syntax.kind(value) == NodeKind::FunctionCallExpr)
                    .then(|| syntax.children(value).first())
                    .flatten();
                callee.is_some_and(|callee| {
                    matches!(node_text(file, callee).trim(), "DispatchSemaphore" | "Dispatch.DispatchSemaphore")
                })
            })
    });
    creates && (decl.kind == DeclKind::Let || !reassigned(file, declared, name))
}

fn declaration_node(file: &SourceFile, declared: usize) -> Option<usize> {
    let decl = &file.decls[declared];
    let kind = match decl.kind {
        DeclKind::Let => PortKind::Let,
        DeclKind::Var => PortKind::Var,
        _ => return None,
    };
    let start = file.decl_start(decl);
    file.syntax.of_kind(NodeKind::Decl(kind)).find(|&node| file.syntax.nodes[node].start as usize == start)
}

fn declared_in(file: &SourceFile, declared: usize, scope: usize) -> bool {
    declaration_node(file, declared).is_some_and(|node| owner(file, node) == Some(scope))
}

fn is_synchronous_scope(file: &SourceFile, scope: usize) -> bool {
    let syntax = &file.syntax;
    let signature = match syntax.kind(scope) {
        NodeKind::ClosureExpr => NodeKind::ClosureSignature,
        NodeKind::Decl(PortKind::Func | PortKind::Init) => NodeKind::FunctionSignature,
        _ => return false,
    };
    let Some(signature) = syntax.children(scope).into_iter().find(|&part| syntax.kind(part) == signature) else {
        return true;
    };
    let effects = if syntax.kind(signature) == NodeKind::FunctionSignature {
        syntax.children(signature).into_iter().find(|&part| syntax.kind(part) == NodeKind::EffectSpecifiers)
    } else {
        Some(signature)
    };
    !effects.is_some_and(|node| code_slice(file, node).iter().any(|&token| file.code_text(token) == "async"))
}

fn signalled_by_task(file: &SourceFile, declared: usize, name: &str, scope: usize) -> bool {
    let syntax = &file.syntax;
    syntax.of_kind_within(NodeKind::FunctionCallExpr, scope).any(|signal| {
        let Some((found, signalled)) = semaphore_call(file, signal, &["signal"]) else { return false };
        found == name
            && signalled == declared
            && syntax.ancestors(signal).take_while(|&ancestor| ancestor != scope).any(|ancestor| {
                syntax.kind(ancestor) == NodeKind::FunctionCallExpr
                    && task_closure(file, ancestor).is_some_and(|closure| {
                        syntax.ancestors(signal).any(|node| node == closure)
                            && owner(file, ancestor) == Some(scope)
                            && !file.bindings().hides("Task", syntax.nodes[ancestor].start as usize)
                    })
            })
    })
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

pub(super) struct NoDispatchSyncInAsync;

impl Norm for NoDispatchSyncInAsync {
    norm_meta! {
        id: "no-dispatch-sync-in-async",
        known_problems: super::nodes::NAME_LOOKUP_PROBLEMS,
        group: Concurrency,
        description: "Do not call `DispatchQueue.sync` in an `async` function or in a `Task`, `Task.detached` or `addTask` closure; it blocks a thread of the cooperative pool, which does not grow to cover it (option: report_main_sync_outside_async, also report `DispatchQueue.main.sync` where code is not async; default false)",
        references: &["https://developer.apple.com/videos/play/wwdc2021/10254/"],
        source: Community,
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("sync") {
            return Ok(());
        }
        let report_main = options.boolean("report_main_sync_outside_async", false);
        let syntax = &file.syntax;
        let main_uses: Vec<_> = uses_of(file, "DispatchQueue.main.sync", false).collect();
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(callee) = syntax.children(call).first() else { continue };
            if accessed_member(file, callee) != Some("sync") {
                continue;
            }
            let main = main_uses.iter().find(|found| found.range() == node_range(file, callee));
            if main.is_none() && !is_dispatch_queue(file, call, callee) {
                continue;
            }
            let message = if runs_in_async_context(file, call) {
                "Do not call `sync` on a `DispatchQueue` in async code; it blocks a thread of the cooperative pool until the queue runs the closure. Isolate the state with an actor, or `await` an async API."
            } else if main.is_some() && report_main {
                "`DispatchQueue.main.sync` deadlocks when it runs on the main thread; hop with `await MainActor.run { ... }` or `DispatchQueue.main.async` instead."
            } else {
                continue;
            };
            let (start, end) = node_range(file, call);
            reporter.report(start, end, message);
            reporter.unless(Query::Global("DispatchQueue".to_string()));
            for query in main.into_iter().flat_map(|found| found.unless.iter().cloned()) {
                reporter.unless(query);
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
                "func read(_ queue: DispatchQueue) async {\n  items.forEach { _ in\n    queue.sync { work() }\n  }\n}",
                "func read(_ queue: DispatchQueue) {\n  Task { await run() }\n  queue.sync { work() }\n}",
                "struct DispatchQueue {\n  func sync(_ body: () -> Void) {}\n}\nfunc read(_ queue: DispatchQueue) async {\n  queue.sync { work() }\n}",
                "func read(_ queue: DispatchQueue) async {\n  let text = \"queue.sync { }\"\n  use(text)\n}",
                "func read(_ queue: DispatchQueue) {\n  func inner() {\n    queue.sync { work() }\n  }\n  Task { inner() }\n}",
                "func read() {\n  let queue = DispatchQueue(label: \"x\")\n  Task {\n    let queue = Other()\n    queue.sync { work() }\n  }\n}",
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
            ]),
            ..Examples::default()
        }
    }
}

fn is_dispatch_queue(file: &SourceFile, call: usize, callee: usize) -> bool {
    let syntax = &file.syntax;
    let Some(base) = syntax.children(callee).first() else { return false };
    if syntax.kind(base) != NodeKind::FunctionCallExpr {
        return receiver_type(file, call).as_deref() == Some("DispatchQueue");
    }
    let Some(constructor) = syntax.children(base).first() else { return false };
    let spelled: String = node_text(file, constructor).chars().filter(|c| !c.is_whitespace()).collect();
    matches!(spelled.as_str(), "DispatchQueue" | "DispatchQueue.init" | "DispatchQueue.global")
        && !file.bindings().hides("DispatchQueue", syntax.nodes[constructor].start as usize)
}

fn runs_in_async_context(file: &SourceFile, node: usize) -> bool {
    let Some(scope) = owner(file, node) else { return false };
    match file.syntax.kind(scope) {
        NodeKind::Decl(PortKind::Func | PortKind::Init) => declares_async(file, scope),
        NodeKind::ClosureExpr => declares_async(file, scope) || is_task_body(file, scope),
        _ => false,
    }
}

fn declares_async(file: &SourceFile, scope: usize) -> bool {
    let syntax = &file.syntax;
    let signature = syntax
        .children(scope)
        .into_iter()
        .find(|&part| matches!(syntax.kind(part), NodeKind::FunctionSignature | NodeKind::ClosureSignature));
    let Some(signature) = signature else { return false };
    let effects = if syntax.kind(signature) == NodeKind::FunctionSignature {
        syntax.children(signature).into_iter().find(|&part| syntax.kind(part) == NodeKind::EffectSpecifiers)
    } else {
        Some(signature)
    };
    effects.is_some_and(|node| code_slice(file, node).iter().any(|&token| file.code_text(token) == "async"))
}

fn is_task_body(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let Some(call) = syntax.ancestors(closure).take(3).find(|&node| syntax.kind(node) == NodeKind::FunctionCallExpr)
    else {
        return false;
    };
    let start = syntax.nodes[call].start as usize;
    task_closure(file, call) == Some(closure) && !file.bindings().hides("Task", start)
        || added_task_closure(file, call) == Some(closure)
}

fn added_task_closure(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let parts = syntax.children(call);
    let (callee, last) = (parts.first()?, parts.last()?);
    if !matches!(accessed_member(file, callee)?, "addTask" | "addTaskUnlessCancelled") {
        return None;
    }
    match syntax.kind(last) {
        NodeKind::ClosureExpr => Some(last),
        NodeKind::ArgumentList => syntax.children(last).into_iter().find_map(|argument| {
            let value = syntax.children(argument).last()?;
            let label = code_slice(file, argument).first().map(|&token| file.code_text(token));
            (syntax.kind(value) == NodeKind::ClosureExpr && label == Some("operation")).then_some(value)
        }),
        _ => None,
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
    fn noDispatchSyncInAsync_WithAnOptionalQueue_ReportsNothing() {
        let source = "func f(_ queue: DispatchQueue?) async {\n  queue?.sync { work() }\n}\n";

        assert_eq!(sync_findings(source), 0);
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
        let source = "func f() {\n  let done = DispatchSemaphore(value: 0)\n  Task {\n    done.signal()\n  }\n  done.wait()\n  _ = done.wait(timeout: .now())\n}\n";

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
}
