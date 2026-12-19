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
    fn noDispatchSyncInAsync_IsPendingAndChecksEveryPathByDefault() {
        assert!(NoDispatchSyncInAsync.pending());
        assert!(NoDispatchSyncInAsync.default_exclude().is_empty());
        assert!(NoSemaphoreAsyncBridge.pending());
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
}
