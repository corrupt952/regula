use super::control_flow::{Diverging, has_comment_between, is_exit, statements, token_at};
use super::nodes::{node_code, node_range, node_text, unquoted};
use super::types::Types;
use super::{report_name, strings};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter, StyleExamples};
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};

fn has_word_between(file: &SourceFile, start: usize, end: usize, word: &str) -> bool {
    let first = file.code.partition_point(|&index| file.code_token(index).start() < start);
    file.code[first..]
        .iter()
        .take_while(|&&index| file.code_token(index).start() < end)
        .any(|&index| file.code_text(index) == word)
}

fn if_parts(file: &SourceFile, branch: usize) -> (Vec<usize>, Vec<usize>, Option<usize>) {
    let syntax = &file.syntax;
    let mut conditions = Vec::new();
    let mut blocks = Vec::new();
    let mut chained = None;
    for part in syntax.children(branch) {
        match syntax.kind(part) {
            NodeKind::ConditionElement => conditions.push(part),
            NodeKind::CodeBlock => blocks.push(part),
            NodeKind::IfExpr => chained = Some(part),
            _ => {}
        }
    }
    (conditions, blocks, chained)
}

fn condition_opens_with(file: &SourceFile, condition: usize, words: &[&str]) -> bool {
    node_text(file, condition).split_whitespace().next().is_some_and(|first| words.contains(&first))
}

fn joins_conditions(file: &SourceFile, condition: usize) -> bool {
    let syntax = &file.syntax;
    syntax.children(condition).into_iter().any(|sequence| {
        syntax.kind(sequence) == NodeKind::SequenceExpr
            && syntax.children(sequence).into_iter().any(|part| {
                syntax.kind(part) == NodeKind::BinaryOperatorExpr && matches!(node_text(file, part), "&&" | "||")
            })
    })
}

fn exits_loop(file: &SourceFile, block: usize) -> bool {
    let syntax = &file.syntax;
    [NodeKind::ReturnStmt, NodeKind::BreakStmt, NodeKind::ThrowStmt].into_iter().any(|kind| {
        syntax.of_kind_within(kind, block).any(|exit| {
            !syntax
                .ancestors(exit)
                .take_while(|&ancestor| ancestor != block)
                .any(|ancestor| matches!(syntax.kind(ancestor), NodeKind::ClosureExpr | NodeKind::Decl(_)))
        })
    })
}

pub(super) struct ForWhere;

impl Norm for ForWhere {
    norm_meta! {
        id: "for-where",
        file_local: true,
        group: Idioms,
        description: "Move the condition of a `for` whose body is one `if` without `else` into a `where` clause; a binding, a pattern or `&&`/`||` stays an `if`, and so does a search loop that returns, breaks or throws anywhere in that `if` unless `allow_for_as_filter` is false (option: allow_for_as_filter)",
        source: Community,
        options: &[crate::norm::OptionSpec::boolean("allow_for_as_filter", true)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let allow_filter = options.boolean("allow_for_as_filter", true);
        let syntax = &file.syntax;
        for statement in syntax.of_kind(NodeKind::ForStmt) {
            let Some(body) = syntax.children(statement).last().filter(|&last| syntax.kind(last) == NodeKind::CodeBlock)
            else {
                continue;
            };
            let body_statements = statements(file, body);
            let [branch] = body_statements.as_slice() else { continue };
            let branch = *branch;
            if syntax.kind(branch) != NodeKind::IfExpr
                || has_word_between(file, node_range(file, statement).0, node_range(file, body).0, "where")
            {
                continue;
            }
            let (conditions, blocks, chained) = if_parts(file, branch);
            let ([condition], [block], None) = (conditions.as_slice(), blocks.as_slice(), chained) else { continue };
            #[expect(
                clippy::disallowed_methods,
                reason = "`#` opens a compiler directive or an availability condition in Swift"
            )]
            if condition_opens_with(file, *condition, &["let", "var", "case"])
                || node_text(file, *condition).starts_with('#')
                || joins_conditions(file, *condition)
            {
                continue;
            }
            if allow_filter && exits_loop(file, *block) {
                continue;
            }
            let (start, _) = node_range(file, branch);
            reporter.report(start, start + 2, "Move this condition into a `where` clause on the `for`.");
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "for user in users where user.id == 1 {}",
                "for user in users {\n  if let id = user.id { use(id) }\n}",
                "for user in users {\n  if user.id == 1 { a() } else { b() }\n}",
                "for user in users {\n  if user.id == 1 { a() } else if user.id == 2 { b() }\n}",
                "for user in users {\n  if user.id == 1 { a() }\n  b()\n}",
                "for user in users {\n  let id = user.id\n  if id == 1 { a() }\n}",
                "for user in users {\n  if user.id == 1 && user.age > 18 { a() }\n}",
                "for user in users {\n  if user.id == 1 || user.age > 18 { a() }\n}",
                "for user in users {\n  if user.id == 1, user.age > 18 { a() }\n}",
                "for user in users {\n  if case .admin = user.role { a() }\n}",
                "for user in users where user.id == 1 {\n  if user.age > 18 { a() }\n}",
                "for user in users {\n  if #available(macOS 14, *) { a() }\n}",
                "for user in users {\n  guard user.id == 1 else { continue }\n  a()\n}",
                "for user in users {\n  if user.id == 1 { return user }\n}",
                "for user in users {\n  if user.id == 1 { found = user\n    break }\n}",
                "for user in users {\n  if user.id < 0 { throw Invalid() }\n}",
                "func find(_ users: [User]) -> User? {\n  for user in users {\n    if user.isActive {\n      if user.id == 1 { return user }\n    }\n  }\n  return nil\n}",
            ]),
            invalid: strings(&[
                "for user in users {\n  if seen.insert(user.id).inserted { a() }\n}",
                "func insertAll(_ rows: [Row]) -> Bool {\n  var ok = true\n  for row in rows {\n    if !insertRow(row) { ok = false }\n  }\n  return ok\n}",
                "for user in users {\n  if user.isActive {\n    users.forEach { _ in return }\n  }\n}",
                "for user in users {\n  if user.isActive {\n    func f() -> Int { return 1 }\n    use(f())\n  }\n}",
                "for x in xs {\n  if try await pred(x) { use(x) }\n}",
                "var body: some View {\n  VStack {\n    for item in items {\n      if item.visible { Text(item.name) }\n    }\n  }\n}",
                "for user in users {\n  if user.id == 1 { a() }\n}",
                "for user in users {\n  if !(user is Admin) {\n    a()\n    b()\n  }\n}",
                "for user in users {\n  if !(user.id == 1 && user.age > 18) { a() }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("allow_for_as_filter".to_string(), toml::Value::Boolean(false))],
            Examples {
                valid: strings(&["for user in users where user.id == 1 { return true }"]),
                invalid: strings(&[
                    "for user in users {\n  if user.id == 1 { return true }\n}",
                    "for user in users {\n  if user.id == 1 { break }\n}",
                ]),
                ..Examples::default()
            },
        )]
    }
}

pub(super) struct NoFallthroughOnly;

impl Norm for NoFallthroughOnly {
    norm_meta! {
        id: "no-fallthrough-only",
        group: Idioms,
        description: "Join a `case` that holds only `fallthrough` with the next one, `case a, b:`",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for statement in syntax.of_kind(NodeKind::FallthroughStmt) {
            let Some(case) = syntax.parent(statement).filter(|&case| syntax.kind(case) == NodeKind::SwitchCase) else {
                continue;
            };
            if statements(file, case) != [statement] {
                continue;
            }
            let Some(switch) = syntax.parent(case) else { continue };
            let siblings = syntax.children(switch);
            let Some(position) = siblings.iter().position(|sibling| sibling == case) else { continue };
            let Some(next) = siblings.get(position + 1).filter(|&next| syntax.kind(next) == NodeKind::SwitchCase)
            else {
                continue;
            };
            #[expect(clippy::disallowed_methods, reason = "`default` is the Swift keyword of a default case label")]
            let joinable = syntax.children(next).into_iter().all(|part| {
                syntax.kind(part) != NodeKind::Attribute
                    && (syntax.kind(part) != NodeKind::SwitchCaseLabel || !node_text(file, part).starts_with("default"))
            });
            let binds = |case: usize| {
                syntax.children(case).into_iter().filter(|&part| syntax.kind(part) == NodeKind::SwitchCaseLabel).any(
                    |label| file.code_of(label).iter().any(|&token| matches!(file.code_text(token), "let" | "var")),
                )
            };
            let (case_start, case_end) = node_range(file, case);
            if !joinable || binds(case) || binds(next) || has_comment_between(file, case_start, case_end) {
                continue;
            }
            let (start, end) = node_range(file, statement);
            reporter.report(
                start,
                end,
                "Join this `case` with the next one, `case a, b:`, instead of a lone `fallthrough`.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "switch x {\ncase 1:\n  a()\n  fallthrough\ncase 2:\n  b()\ndefault:\n  break\n}",
                "switch x {\ncase 1, 2:\n  b()\ndefault:\n  break\n}",
                "switch x {\ncase 1:\n  fallthrough\n@unknown default:\n  b()\n}",
                "switch x {\ncase 1:\n  // keep the order\n  b()\ndefault:\n  break\n}",
                "switch x {\ncase 1:\n  fallthrough\ndefault:\n  b()\n}",
                "switch x {\ncase 1:\n  // closing too is what 1 needs\n  fallthrough\ncase 2:\n  b()\ndefault:\n  break\n}",
                "switch e {\ncase .a(let x):\n  fallthrough\ncase .b:\n  b()\ndefault:\n  break\n}",
                "switch e {\ncase .a:\n  fallthrough\ncase .b(let y):\n  b(y)\ndefault:\n  break\n}",
            ]),
            invalid: strings(&["switch x {\ncase 1:\n  fallthrough\ncase 2:\n  b()\ndefault:\n  break\n}"]),
            ..Examples::default()
        }
    }
}

const TIGHT_OPERATORS: &[&str] = &["+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>", "&+", "&-", "&*"];
const LOOSE_OPERATORS: &[&str] = &["&&", "||"];

fn is_loose(file: &SourceFile, element: usize) -> bool {
    match file.syntax.kind(element) {
        NodeKind::BinaryOperatorExpr => LOOSE_OPERATORS.contains(&node_text(file, element)),
        NodeKind::AssignmentExpr | NodeKind::TernaryExpr => true,
        _ => false,
    }
}

fn is_operand_part(file: &SourceFile, element: usize) -> bool {
    match file.syntax.kind(element) {
        NodeKind::BinaryOperatorExpr => TIGHT_OPERATORS.contains(&node_text(file, element)),
        NodeKind::AsExpr
        | NodeKind::IsExpr
        | NodeKind::ArrowExpr
        | NodeKind::AssignmentExpr
        | NodeKind::TernaryExpr => false,
        _ => true,
    }
}

fn is_not_equal(file: &SourceFile, element: usize) -> bool {
    file.syntax.kind(element) == NodeKind::BinaryOperatorExpr && node_text(file, element) == "!="
}

fn ends_cleanly(file: &SourceFile, next: Option<usize>) -> bool {
    next.is_none_or(|element| is_loose(file, element))
}

pub(super) struct PreferTypeChecking;

impl Norm for PreferTypeChecking {
    norm_meta! {
        id: "prefer-type-checking",
        group: Idioms,
        description: "Write `x is T` instead of `x as? T != nil`",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for cast in syntax.of_kind(NodeKind::AsExpr) {
            #[expect(clippy::disallowed_methods, reason = "`as?` is Swift's conditional cast operator")]
            if !node_text(file, cast).starts_with("as?") {
                continue;
            }
            let Some(sequence) = syntax.parent(cast).filter(|&parent| syntax.kind(parent) == NodeKind::SequenceExpr)
            else {
                continue;
            };
            if syntax.children(cast).into_iter().any(|part| {
                matches!(syntax.kind(part), NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType)
            }) {
                continue;
            }
            let elements = syntax.children(sequence);
            let Some(position) = elements.iter().position(|element| element == cast) else { continue };
            let (cast_start, cast_end) = node_range(file, cast);
            let after = elements.slice(position + 1..);
            let before_is_clean = |from: usize| {
                elements
                    .slice(..from)
                    .iter()
                    .rev()
                    .take_while(|&element| !is_loose(file, element))
                    .all(|element| is_operand_part(file, element))
            };
            let trailing_form = matches!(after.first_chunk(), Some([not_equal, nil])
                if is_not_equal(file, not_equal)
                    && syntax.kind(nil) == NodeKind::NilLiteralExpr
                    && ends_cleanly(file, after.get(2)))
                && position > 0
                && before_is_clean(position);
            if trailing_form {
                let nil_end = node_range(file, after.at(1)).1;
                if has_comment_between(file, cast_end, nil_end) {
                    reporter.report(cast_start, nil_end, "Write `x is T` instead of `x as? T != nil`.");
                    continue;
                }
                let fix = vec![
                    Edit { start: cast_start, end: cast_start + 3, text: "is".to_string() },
                    Edit { start: cast_end, end: nil_end, text: String::new() },
                ];
                reporter.report_with_fix(cast_start, nil_end, "Write `x is T` instead of `x as? T != nil`.", fix);
                continue;
            }
            if !ends_cleanly(file, after.first()) {
                continue;
            }
            let mut start = position;
            while start > 0
                && is_operand_part(file, elements.at(start - 1))
                && !is_not_equal(file, elements.at(start - 1))
            {
                start -= 1;
            }
            if start < 2
                || !is_not_equal(file, elements.at(start - 1))
                || syntax.kind(elements.at(start - 2)) != NodeKind::NilLiteralExpr
                || (start > 2 && !is_loose(file, elements.at(start - 3)))
                || start == position
            {
                continue;
            }
            let nil_start = node_range(file, elements.at(start - 2)).0;
            let operand_start = node_range(file, elements.at(start)).0;
            let message = "Write `x is T` instead of `nil != x as? T`.";
            if has_comment_between(file, nil_start, operand_start) {
                reporter.report(nil_start, cast_end, message);
                continue;
            }
            let fix = vec![
                Edit { start: nil_start, end: operand_start, text: String::new() },
                Edit { start: cast_start, end: cast_start + 3, text: "is".to_string() },
            ];
            reporter.report_with_fix(nil_start, cast_end, message, fix);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let foo = bar as? Foo",
                "let ok = bar is Foo",
                "let ok = 2 * x is X",
                "if let bar = foo as? Bar { run(bar) }",
                "let ok = bar as Foo != nil",
                "let ok = bar as? Foo? != nil",
                "let ok = bar as? Foo == nil",
                "let ok = bar as? Foo != other",
                "let ok = (bar as? Foo) != nil",
                "let ok = bar ?? baz as? Foo != nil",
                "let ok = bar as? Foo != nil ?? true",
            ]),
            invalid: strings(&[
                "let ok = bar as? Foo != nil",
                "let ok = 2 * x as? X != nil",
                "if foo as? Bar != nil { run() }",
                "let ok = nil != bar as? Foo",
                "let ok = ready && bar as? Foo != nil",
            ]),
            fixed: vec![
                ("let ok = bar as? Foo != nil\n".to_string(), "let ok = bar is Foo\n".to_string()),
                ("let ok = nil != bar as? Foo\n".to_string(), "let ok = bar is Foo\n".to_string()),
                ("let ok = 2 * x as? X != nil\n".to_string(), "let ok = 2 * x is X\n".to_string()),
                (
                    "if foo as? Bar != nil && ready { run() }\n".to_string(),
                    "if foo is Bar && ready { run() }\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

pub(super) struct ToggleBool;

impl Norm for ToggleBool {
    norm_meta! {
        id: "toggle-bool",
        group: Idioms,
        description: "Call `x.toggle()` instead of assigning `x = !x`; only when both sides are the same tokens and hold no call",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for assignment in syntax.of_kind(NodeKind::AssignmentExpr) {
            let Some(sequence) =
                syntax.parent(assignment).filter(|&parent| syntax.kind(parent) == NodeKind::SequenceExpr)
            else {
                continue;
            };
            let elements = syntax.children(sequence);
            let Some([target, _, negation]) = elements.exact() else { continue };
            #[expect(clippy::disallowed_methods, reason = "`!` is Swift's logical-not prefix operator")]
            if syntax.kind(negation) != NodeKind::PrefixOperatorExpr || !node_text(file, negation).starts_with('!') {
                continue;
            }
            if syntax.descendants(target).any(|inner| {
                matches!(
                    syntax.kind(inner),
                    NodeKind::FunctionCallExpr
                        | NodeKind::ClosureExpr
                        | NodeKind::OptionalChainingExpr
                        | NodeKind::MacroExpansionExpr
                        | NodeKind::TryExpr
                        | NodeKind::AwaitExpr
                )
            }) {
                continue;
            }
            let (written, negated) = (node_code(file, target), node_code(file, negation));
            let same = negated.len() == written.len() + 1
                && file.token_text(negated[0]) == "!"
                && written
                    .iter()
                    .zip(&negated[1..])
                    .all(|(&left, &right)| file.token_text(left) == file.token_text(right));
            if !same {
                continue;
            }
            let (start, target_end) = node_range(file, target);
            let end = node_range(file, sequence).1;
            let message = "Call `toggle()` instead of assigning the negation to itself.";
            let text = node_text(file, target).trim();
            #[expect(clippy::disallowed_methods, reason = "`self.` is Swift's member access on self")]
            let named = match syntax.kind(target) {
                NodeKind::DeclReferenceExpr => Some((text, false)),
                NodeKind::MemberAccessExpr => text.strip_prefix("self.").map(|name| (name.trim(), true)),
                _ => None,
            };
            let known_bool = named.is_some_and(|(name, member)| {
                file.bindings().declared_by(name, start).is_some_and(|declaration| {
                    (!member || file.decls[declaration].context == Context::TypeBody)
                        && Types::bound_named(file, declaration, name).is_some_and(|bound| file.types().is_bool(bound))
                })
            });
            if !known_bool || has_comment_between(file, target_end, end) {
                reporter.report(start, end, message);
                if !known_bool {
                    reporter.unless(Query::Either(
                        Box::new(Query::Global("!".to_string())),
                        Box::new(Query::DeclaresMember("!")),
                    ));
                }
                continue;
            }
            let fix = vec![Edit { start: target_end, end, text: ".toggle()".to_string() }];
            reporter.report_with_fix(start, end, message, fix);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "isHidden.toggle()",
                "view.clipsToBounds.toggle()",
                "view.clipsToBounds = !clipsToBounds",
                "disconnected = !connected",
                "flag = !flag && other",
                "items[next()] = !items[next()]",
                "flag?.value = !flag?.value",
                "flag = !!flag",
                "flag = flag",
                "struct Mask {}\nprefix func ! (mask: Mask) -> Mask { mask }\nvar mask = Mask()\nmask = !mask",
            ]),
            invalid: strings(&[
                "isHidden = !isHidden",
                "view.clipsToBounds = !view.clipsToBounds",
                "flags[i] = !flags[i]",
            ]),
            fixed: vec![
                (
                    "var isHidden = false\nisHidden = !isHidden\n".to_string(),
                    "var isHidden = false\nisHidden.toggle()\n".to_string(),
                ),
                (
                    "var isHidden: Bool\nisHidden = !isHidden\n".to_string(),
                    "var isHidden: Bool\nisHidden.toggle()\n".to_string(),
                ),
                (
                    "final class A {\n  var isOn = false\n  func flip() {\n    self.isOn = !self.isOn\n  }\n}\n"
                        .to_string(),
                    "final class A {\n  var isOn = false\n  func flip() {\n    self.isOn.toggle()\n  }\n}\n"
                        .to_string(),
                ),
                (
                    "isHidden = !isHidden\nview.clipsToBounds = !view.clipsToBounds\n".to_string(),
                    "isHidden = !isHidden\nview.clipsToBounds = !view.clipsToBounds\n".to_string(),
                ),
                (
                    "struct Mask {}\nprefix func ! (mask: Mask) -> Mask { mask }\nvar mask = Mask()\nmask = !mask\n"
                        .to_string(),
                    "struct Mask {}\nprefix func ! (mask: Mask) -> Mask { mask }\nvar mask = Mask()\nmask = !mask\n"
                        .to_string(),
                ),
            ],
            path: None,
        }
    }
}

fn exits_in_every_branch(file: &SourceFile, diverging: &Diverging, block: usize) -> bool {
    let syntax = &file.syntax;
    let Some(&last) = statements(file, block).last() else { return false };
    is_exit(syntax.kind(last))
        || (syntax.kind(last) == NodeKind::IfExpr && every_branch_exits(file, diverging, last))
        || diverging.ends(last)
}

fn every_branch_exits(file: &SourceFile, diverging: &Diverging, branch: usize) -> bool {
    let (_, blocks, chained) = if_parts(file, branch);
    let [then, rest @ ..] = blocks.as_slice() else { return false };
    exits_in_every_branch(file, diverging, *then)
        && match (rest, chained) {
            ([otherwise], None) => exits_in_every_branch(file, diverging, *otherwise),
            ([], Some(next)) => every_branch_exits(file, diverging, next),
            _ => false,
        }
}

#[expect(clippy::disallowed_methods, reason = "`#` opens a compiler directive or an availability condition in Swift")]
fn has_superfluous_else(file: &SourceFile, diverging: &Diverging, branch: usize) -> bool {
    let syntax = &file.syntax;
    let (conditions, blocks, chained) = if_parts(file, branch);
    let Some(&then) = blocks.first() else { return false };
    let has_else = blocks.len() == 2 || chained.is_some();
    if !has_else || !exits_in_every_branch(file, diverging, then) || every_branch_exits(file, diverging, branch) {
        return false;
    }
    if let [only] = conditions.as_slice()
        && node_text(file, *only).starts_with('#')
    {
        return false;
    }
    let Some(parent) = syntax.parent(branch) else { return false };
    match syntax.kind(parent) {
        NodeKind::IfExpr => has_superfluous_else(file, diverging, parent),
        NodeKind::CodeBlock | NodeKind::ClosureExpr | NodeKind::SwitchCase => true,
        _ => false,
    }
}

pub(super) struct SuperfluousElse;

impl Norm for SuperfluousElse {
    norm_meta! {
        id: "superfluous-else",
        group: Idioms,
        description: "Leave out the `else` after an `if` whose body ends in `return`, `throw`, `continue` or `break`, when what follows carries on; an `if` that exits in every branch is a decision and stays",
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let diverging = Diverging::of(file);
        for branch in syntax.of_kind(NodeKind::IfExpr) {
            if !has_superfluous_else(file, &diverging, branch) {
                continue;
            }
            let (_, blocks, _) = if_parts(file, branch);
            let Some(&then) = blocks.first() else { continue };
            let keyword = token_at(file, node_range(file, then).1);
            let Some(token) = file.tokens.get(keyword).filter(|token| token.text(&file.text) == "else") else {
                continue;
            };
            reporter.report(
                token.start(),
                token.end(),
                "Remove this `else`; the `if` above already leaves the scope, so what follows can stand on its own.",
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f() {\n  if a {\n    g()\n  } else {\n    h()\n  }\n}",
                "func f() {\n  if a { return }\n  g()\n}",
                "func f() {\n  if a {\n    g()\n  } else if b {\n    return\n  } else {\n    h()\n  }\n}",
                "func f() {\n  if a {\n    if b { g() } else { return }\n  } else {\n    h()\n  }\n}",
                "func f() {\n  if #available(macOS 14, *) {\n    return\n  } else {\n    g()\n  }\n}",
                "func f() -> Int {\n  let x = if a { 1 } else { 2 }\n  return x\n}",
                "func f() {\n  if a {\n    if b { return }\n    g()\n  } else {\n    i()\n  }\n}",
                "func f() -> Int {\n  if a {\n    return 1\n  } else {\n    return 2\n  }\n}",
                "func f() -> Int {\n  if let x {\n    return x\n  } else {\n    fatalError(\"unreachable\")\n  }\n}",
                "func fail() -> Never { fatalError() }\nfunc f() -> Int {\n  if let x {\n    return x\n  } else {\n    fail()\n  }\n}",
                "func exit() {}\nfunc f() {\n  if a {\n    exit()\n  } else {\n    g()\n  }\n}",
                "func f() -> Int {\n  if a {\n    return 1\n  } else if b {\n    return 2\n  } else {\n    throw E()\n  }\n}",
            ]),
            invalid: strings(&[
                "func f() {\n  if a {\n    return\n  } else {\n    g()\n  }\n}",
                "func f() throws {\n  if a {\n    throw E()\n  } else if b {\n    g()\n  }\n}",
                "func f() {\n  for x in xs {\n    if x.ok {\n      continue\n    } else {\n      g(x)\n    }\n  }\n}",
                "func f() {\n  if a {\n    return\n  } else if b {\n    return\n  } else {\n    g()\n  }\n}",
                "func f() {\n  if a {\n    if b { return } else { return }\n  } else {\n    g()\n  }\n}",
                "func fail() -> Never { fatalError() }\nfunc f() {\n  if a {\n    fail()\n  } else {\n    g()\n  }\n}",
                "func f() {\n  if a {\n    abort()\n  } else {\n    g()\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

const SINGLETON_NAMES: &[&str] = &["shared", "sharedInstance", "instance"];

pub(super) struct SingletonDeclaration;

impl Norm for SingletonDeclaration {
    norm_meta! {
        id: "singleton-declaration",
        group: Architecture,
        description: "Do not declare a shared instance such as `static let shared`; pass the dependency in (options: names, allowed)",
        source: Community,
        on_by_default: false,
        options: &[
            crate::norm::OptionSpec::strings("names", SINGLETON_NAMES),
            crate::norm::OptionSpec::strings("allowed", &[]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let names = options.strings("names", SINGLETON_NAMES);
        let allowed = options.strings("allowed", &[]);
        #[expect(
            clippy::disallowed_methods,
            reason = "a quick rejection when no configured name appears; the declarations decide"
        )]
        if !names.iter().any(|name| file.text.contains(name)) {
            return Ok(());
        }
        for decl in &file.decls {
            if !decl.kind.is_property() || !decl.is_static() || decl.is_private() {
                continue;
            }
            let Some(name) = decl.name.as_deref().map(unquoted).filter(|name| names.iter().any(|known| known == name))
            else {
                continue;
            };
            let Some(owner) = decl.parent.map(|parent| &file.decls[parent]) else { continue };
            if !matches!(
                owner.kind,
                DeclKind::Class | DeclKind::Struct | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
            ) {
                continue;
            }
            let owner_name = owner.name.as_deref().unwrap_or_default();
            if allowed.contains(&owner_name) {
                continue;
            }
            report_name(
                reporter,
                file,
                decl,
                format!(
                    "`{owner_name}.{name}` is a shared instance; pass the dependency in, or list `{owner_name}` in `allowed`."
                ),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "final class Cache {}",
                "struct Style {\n  static let `default` = Style()\n}",
                "final class Cache {\n  private static let shared = Cache()\n}",
                "final class Cache {\n  let shared = Cache()\n}",
                "protocol Provider {\n  static var shared: Self { get }\n}",
                "enum Keys {\n  static let name = \"name\"\n}",
                "func f() {\n  struct Local {}\n  let shared = Local()\n}",
            ]),
            invalid: strings(&[
                "final class Cache {\n  static let shared = Cache()\n}",
                "final class Cache {\n  static var shared = Cache()\n}",
                "final class Cache {\n  public static let sharedInstance = Cache()\n}",
                "extension Cache {\n  static let instance = Cache()\n}",
                "actor Store {\n  static let shared = Store()\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![
            (
                vec![("allowed".to_string(), toml::Value::Array(vec![toml::Value::String("Logger".to_string())]))],
                Examples {
                    valid: strings(&["final class Logger {\n  static let shared = Logger()\n}"]),
                    invalid: strings(&["final class Cache {\n  static let shared = Cache()\n}"]),
                    ..Examples::default()
                },
            ),
            (
                vec![("names".to_string(), toml::Value::Array(vec![toml::Value::String("default".to_string())]))],
                Examples {
                    valid: strings(&["final class Cache {\n  static let shared = Cache()\n}"]),
                    invalid: strings(&["struct Style {\n  static let `default` = Style()\n}"]),
                    ..Examples::default()
                },
            ),
        ]
    }
}

fn indentation(file: &SourceFile, offset: usize) -> Option<&str> {
    let line = &file.text[file.line_start(offset)..offset];
    line.chars().all(|c| c == ' ' || c == '\t').then_some(line)
}

#[expect(clippy::disallowed_methods, reason = "compares indentation to shape the edit")]
fn joined(file: &SourceFile, outer: usize, inner: usize, last: usize, first: usize, body_end: usize) -> Vec<Edit> {
    let (outer_start, _) = node_range(file, outer);
    let (inner_start, inner_end) = node_range(file, inner);
    let (Some(outer_indent), Some(inner_indent)) = (indentation(file, outer_start), indentation(file, inner_start))
    else {
        return Vec::new();
    };
    let Some(step) = inner_indent.strip_prefix(outer_indent).filter(|step| !step.is_empty()) else {
        return Vec::new();
    };
    let (_, conditions_end) = node_range(file, last);
    let (first_start, _) = node_range(file, first);
    if has_comment_between(file, conditions_end, first_start) {
        return Vec::new();
    }
    let mut edits = vec![Edit { start: conditions_end, end: first_start, text: ", ".to_string() }];
    let mut line = file.line_end(first_start);
    while line < inner_end {
        let start = line;
        let end = file.line_end(start);
        if file.text[start..end].trim().is_empty() {
            line = end;
            continue;
        }
        if !file.text[start..end].starts_with(step) {
            return Vec::new();
        }
        edits.push(Edit { start, end: start + step.len(), text: String::new() });
        line = end;
    }
    edits.push(Edit { start: inner_end, end: body_end, text: String::new() });
    edits
}

pub(super) struct CollapsibleIf;

impl Norm for CollapsibleIf {
    norm_meta! {
        id: "collapsible-if",
        group: Idioms,
        description: "Join an `if` whose only statement is another `if` into one condition list, `if a, b { ... }`, when neither has an `else`",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for outer in syntax.of_kind(NodeKind::IfExpr) {
            if syntax.parent(outer).is_some_and(|parent| syntax.kind(parent) == NodeKind::IfExpr) {
                continue;
            }
            let (conditions, blocks, chained) = if_parts(file, outer);
            let ([body], None) = (blocks.as_slice(), chained) else { continue };
            let [inner] = statements(file, *body)[..] else { continue };
            if syntax.kind(inner) != NodeKind::IfExpr {
                continue;
            }
            let (inner_conditions, inner_blocks, inner_chained) = if_parts(file, inner);
            if inner_blocks.len() != 1 || inner_chained.is_some() {
                continue;
            }
            let (body_start, body_end) = node_range(file, *body);
            let (inner_start, inner_end) = node_range(file, inner);
            if has_comment_between(file, body_start, inner_start) || has_comment_between(file, inner_end, body_end) {
                continue;
            }
            let fix = match (conditions.last(), inner_conditions.first()) {
                (Some(&last), Some(&first)) => joined(file, outer, inner, last, first, body_end),
                _ => Vec::new(),
            };
            reporter.report_with_fix(
                inner_start,
                inner_start + 2,
                "Join this `if` with the one around it, `if outer, inner { ... }`; neither has an `else`.",
                fix,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if a, b {\n  run()\n}",
                "if a {\n  if b {\n    run()\n  } else {\n    stop()\n  }\n}",
                "if a {\n  if b {\n    run()\n  }\n} else {\n  stop()\n}",
                "if a {\n  prepare()\n  if b {\n    run()\n  }\n}",
                "if a {\n  // b decides whether to run\n  if b {\n    run()\n  }\n}",
                "if a {\n  run()\n} else if b {\n  if c {\n    stop()\n  }\n} else {\n  wait()\n}",
            ]),
            invalid: strings(&[
                "if a {\n  if b {\n    run()\n  }\n}",
                "if let value = load() {\n  if value.isReady {\n    use(value)\n  }\n}",
                "if #available(macOS 15, *) {\n  if enabled {\n    adopt()\n  }\n}",
            ]),
            fixed: vec![
                ("if a {\n  if b {\n    run()\n  }\n}\n".to_string(), "if a, b {\n  run()\n}\n".to_string()),
                (
                    "func f() {\n    if let value = load() {\n        if value.isReady,\n           value.count > 0 {\n            use(value)\n\n            let text = \"\"\"\n                line\n                \"\"\"\n        }\n    }\n}\n"
                        .to_string(),
                    "func f() {\n    if let value = load(), value.isReady,\n       value.count > 0 {\n        use(value)\n\n        let text = \"\"\"\n            line\n            \"\"\"\n    }\n}\n"
                        .to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[test]
fn collapsible_if_keeps_comments_in_both_condition_headers() {
    for source in [
        "if a /* outer condition */ {\n  if b {\n    run()\n  }\n}\n",
        "if a {\n  if /* inner condition */ b {\n    run()\n  }\n}\n",
    ] {
        let found = crate::module::settled(CollapsibleIf, &[source]);

        assert_eq!(found[0].len(), 1, "{source}");
        assert!(found[0][0].fix.is_empty(), "{source}");
    }
}
