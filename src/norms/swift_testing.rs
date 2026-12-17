use super::nodes::{code_in, in_test_body, node_code, node_range, node_text, owner};
use super::strings;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

fn convertible(file: &SourceFile, guard: usize) -> bool {
    let syntax = &file.syntax;
    let Some(test) = owner(file, guard) else { return false };
    let guard_start = node_range(file, guard).0;
    let block = syntax.parent(guard).filter(|&parent| syntax.kind(parent) == NodeKind::CodeBlock);
    let scope_start = node_range(file, block.unwrap_or(test)).0;
    let mut depth = 0usize;
    let earlier: Vec<&str> = code_in(file, scope_start, guard_start)
        .iter()
        .map(|&t| file.token_text(t))
        .filter(|&text| {
            let at = depth;
            match text {
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
            block.is_none() || at == 1
        })
        .collect();
    syntax.children(guard).into_iter().filter(|&c| syntax.kind(c) == NodeKind::ConditionElement).all(|condition| {
        let tokens = node_code(file, condition);
        let texts: Vec<&str> = tokens.iter().map(|&t| file.token_text(t)).collect();
        match texts.first() {
            Some(&"case") | Some(&"#available") | Some(&"#unavailable") => false,
            _ if texts.contains(&"await") => false,
            Some(&"let") | Some(&"var") => {
                let name = texts.get(1).copied().unwrap_or("");
                !earlier.windows(2).any(|pair| matches!(pair[0], "let" | "var") && pair[1] == name)
            }
            _ => true,
        }
    })
}

pub(super) struct TestNoGuard;

impl Norm for TestNoGuard {
    norm_meta! {
        id: "test-no-guard",
        group: Testing,
        description: "Unwrap with `try #require(...)` in a test rather than `guard ... else { return }`",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::GuardStmt) {
            let node = &syntax.nodes[index];
            if !in_test_body(file, index) {
                continue;
            }
            let Some(body) = syntax.children(index).iter().rev().find(|&c| syntax.kind(c) == NodeKind::CodeBlock)
            else {
                continue;
            };
            let (start, end) = node_range(file, body);
            let tokens = code_in(file, start, end);
            let texts: Vec<&str> = tokens.iter().map(|&t| file.token_text(t)).collect();
            if texts.len() < 2 {
                continue;
            }
            if texts[1..texts.len() - 1] == ["return"] && convertible(file, index) {
                let keyword = code_in(file, node.start as usize, node.end as usize)[0];
                let keyword = &file.tokens[keyword];
                reporter.report(
                    keyword.start(),
                    keyword.end(),
                    "Use `try #require(...)` instead of `guard ... else { return }` so that the test fails instead of passing silently.",
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@Test func load() throws {\n  let a = try #require(b)\n  #expect(a == 1)\n}",
                "func helper() {\n  guard let a = b else { return }\n  use(a)\n}",
                "@Test func load() {\n  guard let a = b else { throw Failure() }\n  use(a)\n}",
                "@Test func load() {\n  let run = {\n    guard let a = b else { return }\n    use(a)\n  }\n  run()\n}",
                "@Test func load() {\n  guard case .some(let a) = b else { return }\n  use(a)\n}",
                "@Test func load() async {\n  guard let a = await b() else { return }\n  use(a)\n}",
                "@Test func load() {\n  guard let a = b else {\n    Issue.record(\"no b\")\n    return\n  }\n  #expect(a == 1)\n}",
                "@Test func load() {\n  guard let a = b else {\n    XCTFail(\"no b\")\n    return\n  }\n  #expect(a == 1)\n}",
                "@Test func load() {\n  let a = c\n  guard let a = b else { return }\n  #expect(a == 1)\n}",
            ]),
            invalid: strings(&[
                "@Test func load() {\n  if flag {\n    let a = 1\n    use(a)\n  }\n  guard let a = b else { return }\n  #expect(a == 1)\n}",
                "@Test func load() {\n  items.forEach { item in\n    let a = item\n    use(a)\n  }\n  guard let a = b else { return }\n  #expect(a == 1)\n}",
                "@Test func load() {\n  guard let a = b else { return }\n  #expect(a == 1)\n}",
                "@Test func load() {\n  guard flag else { return }\n  #expect(a == 1)\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct TestNoForceUnwrap;

impl Norm for TestNoForceUnwrap {
    norm_meta! {
        id: "test-no-force-unwrap",
        group: Testing,
        description: "Unwrap with `try #require(...)` in a test rather than `!`",
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::ForceUnwrapExpr) {
            let node = &syntax.nodes[index];
            if !in_test_body(file, index) {
                continue;
            }
            let end = node.end as usize;
            let operand = node_text(file, index).trim_end_matches('!').trim();
            #[expect(
                clippy::disallowed_methods,
                reason = "decides whether the operand fits on one line of the message"
            )]
            let message = if operand.len() <= 40 && !operand.contains('\n') {
                format!("Replace `{operand}!` with `try #require({operand})` so that a `nil` fails only this test.")
            } else {
                "Use `try #require(...)` instead of `!` so that a `nil` fails only this test.".to_string()
            };
            reporter.report(end - 1, end, message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@Test func load() throws {\n  let a = try #require(b)\n  #expect(a.count == 1)\n}",
                "func helper() -> Int {\n  b!\n}",
                "@Test func load() {\n  #expect(a != b)\n}",
            ]),
            invalid: strings(&["@Test func load() {\n  #expect(b!.count == 1)\n}"]),
            ..Examples::default()
        }
    }
}

pub(super) struct TestNoForceTry;

impl Norm for TestNoForceTry {
    norm_meta! {
        id: "test-no-force-try",
        group: Testing,
        description: "Mark a test `throws` and write `try` rather than `try!`; a `try!` in a `defer`, which cannot throw, stays",
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::TryExpr) {
            let node = &syntax.nodes[index];
            if !in_test_body(file, index)
                || syntax.ancestors(index).any(|ancestor| syntax.kind(ancestor) == NodeKind::DeferStmt)
            {
                continue;
            }
            let tokens = code_in(file, node.start as usize, node.end as usize);
            let [keyword, bang, ..] = tokens[..] else { continue };
            if file.token_text(bang) != "!" || file.tokens[bang].start() != file.tokens[keyword].end() {
                continue;
            }
            reporter.report(
                file.tokens[keyword].start(),
                file.tokens[bang].end(),
                "Mark the test `throws` and write `try` instead of `try!`.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "@Test func load() throws {\n  let a = try decode()\n  #expect(a == 1)\n}",
                "func helper() -> Int {\n  try! decode()\n}",
                "@Test func load() {\n  let a = try? decode()\n  #expect(a == 1)\n}",
                "@Test func load() throws {\n  defer { try! cleanUp() }\n  #expect(try decode() == 1)\n}",
            ]),
            invalid: strings(&["@Test func load() {\n  let a = try! decode()\n  #expect(a == 1)\n}"]),
            ..Examples::default()
        }
    }
}
