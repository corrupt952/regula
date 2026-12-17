use super::lint::enclosing_decl;
use super::nodes::{report_use, uses_of};
use super::strings;
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::project::{Family, Introduced, Version};
use crate::syntax::TokenKind;
use crate::syntax::{Context, DeclKind, SourceFile};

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

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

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
}
