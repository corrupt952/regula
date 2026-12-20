use super::nodes::{bare, code_slice, node_text};
use super::{removal_of, strings};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, OptionSpec, Options, Reporter, StyleExamples, style_examples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{DeclKind, NodeKind, SourceFile};

pub(super) fn token_at(file: &SourceFile, offset: usize) -> usize {
    file.tokens.partition_point(|token| token.start() < offset)
}

pub(super) fn is_exit(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::ReturnStmt | NodeKind::ThrowStmt | NodeKind::ContinueStmt | NodeKind::BreakStmt)
}

pub(super) fn statements(file: &SourceFile, block: usize) -> Vec<usize> {
    let syntax = &file.syntax;
    syntax
        .children(block)
        .into_iter()
        .filter(|&child| {
            !matches!(
                syntax.kind(child),
                NodeKind::ClosureSignature
                    | NodeKind::ClosureCaptureClause
                    | NodeKind::SwitchCaseLabel
                    | NodeKind::Attribute
            )
        })
        .collect()
}

fn exit_keyword(file: &SourceFile, statement: usize) -> &str {
    node_text(file, statement).split_whitespace().next().unwrap_or("return")
}

pub(super) fn has_comment_between(file: &SourceFile, start: usize, end: usize) -> bool {
    let first = file.tokens.partition_point(|token| token.start() < start);
    file.tokens[first..].iter().take_while(|token| token.start() < end).any(|token| token.is_comment())
}

pub(super) struct UseEarlyExit;

impl Norm for UseEarlyExit {
    norm_meta! {
        id: "use-early-exit",
        group: Idioms,
        description: "Exit early with `guard` instead of `if … else { return }`, or an `if … { return }` or `if … { throw … }` that opens a longer function (an `if` returning a value is a decision, not an exit)",
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for branch in syntax.of_kind(NodeKind::IfExpr) {
            let Some(parent) = syntax.parent(branch) else { continue };
            if !matches!(syntax.kind(parent), NodeKind::CodeBlock | NodeKind::ClosureExpr | NodeKind::SwitchCase) {
                continue;
            }
            let parts = syntax.children(branch);
            if parts.iter().any(|part| syntax.kind(part) == NodeKind::IfExpr) {
                continue;
            }
            let blocks: Vec<usize> = parts.iter().filter(|&part| syntax.kind(part) == NodeKind::CodeBlock).collect();
            let node = &syntax.nodes[branch];
            let keyword_end = node.start as usize + 2;
            let binds = parts.iter().any(|part| {
                syntax.kind(part) == NodeKind::ConditionElement
                    && matches!(node_text(file, part).split_whitespace().next(), Some("let" | "var" | "case"))
            });
            match blocks.as_slice() {
                [then, otherwise] => {
                    let ends_in_exit =
                        |block: usize| statements(file, block).last().is_some_and(|&last| is_exit(syntax.kind(last)));
                    if !ends_in_exit(*otherwise) || (ends_in_exit(*then) && !binds) {
                        continue;
                    }
                    let Some(&exit) = statements(file, *otherwise).last() else { continue };
                    reporter.report(
                        node.start as usize,
                        keyword_end,
                        format!(
                            "Use `guard` instead of `if … else {{ {} }}` so that the main path stays unindented.",
                            exit_keyword(file, exit)
                        ),
                    );
                }
                [then] => {
                    let body = statements(file, *then);
                    let [exit] = body.as_slice() else { continue };
                    let returns_value =
                        syntax.kind(*exit) == NodeKind::ReturnStmt && node_text(file, *exit) != "return";
                    if !is_exit(syntax.kind(*exit)) || returns_value || syntax.kind(parent) != NodeKind::CodeBlock {
                        continue;
                    }
                    let enclosing = statements(file, parent);
                    let opens_function = enclosing.len() > 1
                        && enclosing.first() == Some(&branch)
                        && syntax.parent(parent).is_some_and(|owner| {
                            matches!(
                                syntax.kind(owner),
                                NodeKind::Decl(PortKind::Func) | NodeKind::Decl(PortKind::Init) | NodeKind::Accessor
                            )
                        });
                    let conditions =
                        parts.iter().filter(|&part| syntax.kind(part) == NodeKind::ConditionElement).count();
                    if !opens_function || binds || conditions > 1 {
                        continue;
                    }
                    reporter.report(
                        node.start as usize,
                        keyword_end,
                        format!(
                            "Use `guard` with the negated condition instead of `if … {{ {} }}` at the top of the function.",
                            exit_keyword(file, *exit)
                        ),
                    );
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f() -> Int {\n  guard let x else { return 0 }\n  return x\n}",
                "func f() {\n  if a {\n    g()\n  } else {\n    h()\n  }\n}",
                "func f() {\n  if a {\n    return\n  } else {\n    return\n  }\n}",
                "func f() {\n  g()\n  if a { return }\n}",
                "func f() {\n  if let x { return }\n  g()\n}",
                "func f() -> Int {\n  if a { return 1 }\n  return 2\n}",
                "func f() {\n  if a, b { return }\n  g()\n}",
                "func f() throws {\n  if a { throw E() }\n}",
                "func f() {\n  if a { g() } else if b { h() } else { return }\n}",
            ]),
            invalid: strings(&[
                "func f() -> Int {\n  if let x {\n    return x\n  } else {\n    return 0\n  }\n}",
                "func f() {\n  for x in xs {\n    if x.ok {\n      g(x)\n    } else {\n      continue\n    }\n  }\n}",
                "func f() {\n  if a { return }\n  g()\n}",
                "func f() throws {\n  if a { throw E() }\n  g()\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct RedundantBreak;

impl Norm for RedundantBreak {
    norm_meta! {
        id: "redundant-break",
        file_local: true,
        group: Idioms,
        description: "Leave out a `break` that ends a `case` with other statements; a `case` holding only `break` stays",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for statement in syntax.of_kind(NodeKind::BreakStmt) {
            if node_text(file, statement) != "break" {
                continue;
            }
            let Some(case) = syntax.parent(statement).filter(|&case| syntax.kind(case) == NodeKind::SwitchCase) else {
                continue;
            };
            let body = statements(file, case);
            if body.len() < 2 || body.last() != Some(&statement) {
                continue;
            }
            let token = token_at(file, syntax.nodes[statement].start as usize);
            let (start, end) = (file.tokens[token].start(), file.tokens[token].end());
            reporter.report_with_fix(
                start,
                end,
                "Remove this `break`; a Swift `case` does not fall through.",
                vec![removal_of(file, token)],
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "switch x {\ncase 1:\n  g()\ndefault:\n  break\n}",
                "outer: for x in xs {\n  switch x {\n  case 1:\n    g()\n    break outer\n  default: break\n  }\n}",
                "switch x {\ncase 1:\n  if a { break }\n  g()\ndefault: break\n}",
                "switch o {\ncase .up: g()\n@unknown default:\n  break\n}",
            ]),
            invalid: strings(&["switch x {\ncase 1:\n  g()\n  break\ndefault:\n  break\n}"]),
            fixed: vec![(
                "switch x {\ncase 1:\n  g()\n  break\ndefault:\n  break\n}\n".to_string(),
                "switch x {\ncase 1:\n  g()\ndefault:\n  break\n}\n".to_string(),
            )],
            path: None,
        }
    }
}

fn forbids_trailing_closure(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    for ancestor in syntax.ancestors(call) {
        match syntax.kind(ancestor) {
            NodeKind::ClosureExpr
            | NodeKind::CodeBlock
            | NodeKind::ArgumentList
            | NodeKind::TupleExpr
            | NodeKind::CollectionExpr
            | NodeKind::MemberBlock
            | NodeKind::SourceFile => return false,
            NodeKind::ConditionElement
            | NodeKind::GuardStmt
            | NodeKind::IfExpr
            | NodeKind::WhileStmt
            | NodeKind::ForStmt
            | NodeKind::SwitchExpr
            | NodeKind::SwitchCaseLabel
            | NodeKind::CatchClause
            | NodeKind::RepeatStmt => return true,
            _ => {}
        }
    }
    false
}

const TRAILING_CLOSURE_STYLES: &[&str] = &["unlabeled", "single_closure"];

pub(super) struct TrailingClosure;

impl Norm for TrailingClosure {
    norm_meta! {
        id: "trailing-closure",
        group: Style,
        description: "Pass a call's only closure argument, when it comes last and has no label, as a trailing closure; `single_closure` also takes a labeled one, losing its label; conditions stay as they are (option: enforced_style)",
        known_problems: &[
            "A trailing closure can make a call ambiguous when the function or initializer has another overload whose closure parameter has a label; regula sees overloads in the same file only, so the fix is unsafe.",
        ],
        source: Community,
        autocorrect: Unsafe,
        options: &[OptionSpec::style("enforced_style", "supported_styles", TRAILING_CLOSURE_STYLES)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", TRAILING_CLOSURE_STYLES);
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some(position) = parts.iter().position(|part| syntax.kind(part) == NodeKind::ArgumentList) else {
                continue;
            };
            if position + 1 != parts.len() {
                continue;
            }
            let list = parts.at(position);
            let arguments: Vec<usize> = syntax
                .children(list)
                .into_iter()
                .filter(|&child| syntax.kind(child) == NodeKind::LabeledExpr)
                .collect();
            let closure_of = |argument: usize| {
                syntax.children(argument).last().filter(|&value| syntax.kind(value) == NodeKind::ClosureExpr)
            };
            let Some((&last, others)) = arguments.split_last() else { continue };
            let Some(closure) = closure_of(last) else { continue };
            if others.iter().any(|&argument| closure_of(argument).is_some()) || forbids_trailing_closure(file, call) {
                continue;
            }
            let argument = &syntax.nodes[last];
            let value = &syntax.nodes[closure];
            let labeled = argument.start != value.start;
            if labeled && style == "unlabeled" {
                continue;
            }
            let list_node = &syntax.nodes[list];
            let open = list_node.start as usize;
            #[expect(clippy::disallowed_methods, reason = "`(` opens the argument list in Swift's call syntax")]
            if !file.text[open..].starts_with('(') {
                continue;
            }
            let (before, joiner) = match others.last() {
                Some(&previous) => (syntax.nodes[previous].end as usize, ") "),
                None => (open, " "),
            };
            let closure_start = value.start as usize;
            let closure_end = value.end as usize;
            let close_end = list_node.end as usize;
            let callee = parts.first().map(|callee| node_text(file, callee).trim()).unwrap_or_default();
            let name = bare(callee.rsplit('.').next().unwrap_or(callee));
            let overloads = file
                .decls
                .iter()
                .filter(|decl| match decl.kind {
                    DeclKind::Func => decl.name.as_deref() == Some(name),
                    DeclKind::Init => decl.parent.and_then(|parent| file.decls[parent].name.as_deref()) == Some(name),
                    _ => false,
                })
                .count();
            let fixable = !labeled
                && overloads < 2
                && !has_comment_between(file, before, closure_start)
                && !has_comment_between(file, closure_end, close_end);
            let fix = if fixable {
                vec![
                    Edit { start: before, end: closure_start, text: joiner.to_string() },
                    Edit { start: closure_end, end: close_end, text: String::new() },
                ]
            } else {
                Vec::new()
            };
            let message = if labeled {
                let label = node_text(file, last).split(':').next().unwrap_or_default().trim();
                format!("Pass `{label}` as a trailing closure, outside the parentheses.")
            } else {
                "Pass the closure as a trailing closure, outside the parentheses.".to_string()
            };
            reporter.report_with_fix(argument.start as usize, closure_start + 1, message, fix);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "items.map { $0 * 2 }",
                "load(id) { result in show(result) }",
                "Button(action: { save() }, label: { Text(\"Save\") })",
                "if items.contains(where: { $0 > 1 }) {}",
                "guard items.allSatisfy({ $0 > 1 }) else { return }",
                "for item in items.filter({ $0 > 1 }) {}",
                "let pairs = zip(a, b)",
                "UIView.animate(withDuration: 1, animations: { view.alpha = 0 })",
            ]),
            invalid: strings(&["items.map({ $0 * 2 })", "load(id, { result in show(result) })"]),
            fixed: vec![
                ("items.map({ $0 * 2 })\n".to_string(), "items.map { $0 * 2 }\n".to_string()),
                (
                    "load(id, { result in show(result) })\n".to_string(),
                    "load(id) { result in show(result) }\n".to_string(),
                ),
                (
                    "func run(_ body: () -> Void) {}\nfunc run(failure: () -> Void) {}\nrun({ print(1) })\n"
                        .to_string(),
                    "func run(_ body: () -> Void) {}\nfunc run(failure: () -> Void) {}\nrun({ print(1) })\n"
                        .to_string(),
                ),
                (
                    "struct Svc {\n  init(_ body: () -> Void) {}\n  init(failure: () -> Void) {}\n}\nlet s = Svc({ })\n"
                        .to_string(),
                    "struct Svc {\n  init(_ body: () -> Void) {}\n  init(failure: () -> Void) {}\n}\nlet s = Svc({ })\n"
                        .to_string(),
                ),
            ],
            path: None,
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "single_closure",
            strings(&["items.map { $0 * 2 }"]),
            strings(&["UIView.animate(withDuration: 1, animations: { view.alpha = 0 })"]),
        )]
    }
}

const NEVER_RETURNING: &[&str] = &["fatalError", "preconditionFailure", "exit", "abort"];

fn return_type(file: &SourceFile, function: usize) -> Option<&str> {
    let syntax = &file.syntax;
    let signature =
        syntax.children(function).into_iter().find(|&part| syntax.kind(part) == NodeKind::FunctionSignature)?;
    let clause =
        syntax.children(signature).into_iter().find(|&clause| syntax.kind(clause) == NodeKind::ReturnClause)?;
    Some(node_text(file, clause).trim_start_matches("->").trim())
}

#[derive(Default)]
struct Declared<'f> {
    never: Vec<&'f str>,
    returning: Vec<&'f str>,
}

fn declared_functions(file: &SourceFile) -> Declared<'_> {
    let mut declared = Declared::default();
    for function in file.syntax.of_kind(NodeKind::Decl(PortKind::Func)) {
        let code = code_slice(file, function);
        let Some(keyword) = code.iter().position(|&token| file.code_text(token) == "func") else { continue };
        let Some(&name) = code.get(keyword + 1) else { continue };
        let name = bare(file.code_text(name));
        if return_type(file, function) == Some("Never") {
            declared.never.push(name);
        } else if NEVER_RETURNING.contains(&name) {
            declared.returning.push(name);
        }
    }
    declared
}

pub(super) struct Diverging<'f> {
    file: &'f SourceFile,
    mentions_never: std::cell::OnceCell<bool>,
    declared: std::cell::OnceCell<Declared<'f>>,
}

impl<'f> Diverging<'f> {
    pub(super) fn of(file: &'f SourceFile) -> Self {
        Self { file, mentions_never: std::cell::OnceCell::new(), declared: std::cell::OnceCell::new() }
    }

    pub(super) fn ends(&self, call: usize) -> bool {
        self.callee(call).is_some_and(|name| self.never_returns(name))
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "a quick rejection: a file that never spells `Never` declares no function returning it, and the declarations decide"
    )]
    pub(super) fn never_returns(&self, name: &str) -> bool {
        let file = self.file;
        let listed = NEVER_RETURNING.contains(&name);
        if !listed && !*self.mentions_never.get_or_init(|| file.text.contains("Never")) {
            return false;
        }
        let declared = self.declared.get_or_init(|| declared_functions(file));
        !declared.returning.contains(&name) && (listed || declared.never.contains(&name))
    }

    pub(super) fn declared_elsewhere(&self, call: usize) -> Option<String> {
        self.callee(call).filter(|name| self.unknown_here(name)).map(str::to_string)
    }

    pub(super) fn unknown_here(&self, name: &str) -> bool {
        let declared = self.declared.get_or_init(|| declared_functions(self.file));
        let here = declared.never.contains(&name) || declared.returning.contains(&name);
        !here && !NEVER_RETURNING.contains(&name)
    }

    #[expect(clippy::disallowed_methods, reason = "`Swift.` qualifies a name with the standard library's module")]
    fn callee(&self, call: usize) -> Option<&'f str> {
        let file = self.file;
        let syntax = &file.syntax;
        if syntax.kind(call) != NodeKind::FunctionCallExpr {
            return None;
        }
        let callee = syntax.children(call).first()?;
        let text = node_text(file, callee);
        match syntax.kind(callee) {
            NodeKind::DeclReferenceExpr => Some(bare(text)),
            NodeKind::MemberAccessExpr => text.trim().strip_prefix("Swift.").map(bare),
            _ => None,
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "`get` is the Swift keyword that opens a getter accessor")]
fn returns_value(file: &SourceFile, block: usize) -> bool {
    let syntax = &file.syntax;
    let Some(owner) = syntax.parent(block) else { return false };
    match syntax.kind(owner) {
        NodeKind::Decl(PortKind::Func) => {
            return_type(file, owner).is_some_and(|returned| !matches!(returned, "Void" | "()" | "Never"))
        }
        NodeKind::AccessorBlock => true,
        NodeKind::Accessor => node_text(file, owner).starts_with("get"),
        _ => false,
    }
}

fn is_plain_expression(file: &SourceFile, diverging: &Diverging, item: usize) -> bool {
    let syntax = &file.syntax;
    let kind = syntax.kind(item);
    let statement = matches!(
        kind,
        NodeKind::Decl(_)
            | NodeKind::LabeledStmt
            | NodeKind::ReturnStmt
            | NodeKind::ThrowStmt
            | NodeKind::DeferStmt
            | NodeKind::IfExpr
            | NodeKind::GuardStmt
            | NodeKind::WhileStmt
            | NodeKind::RepeatStmt
            | NodeKind::DoStmt
            | NodeKind::ForStmt
            | NodeKind::SwitchExpr
            | NodeKind::BreakStmt
            | NodeKind::ContinueStmt
            | NodeKind::FallthroughStmt
            | NodeKind::YieldStmt
            | NodeKind::DiscardStmt
            | NodeKind::ThenStmt
            | NodeKind::PoundAssertStmt
            | NodeKind::IfConfigDecl
            | NodeKind::PoundDiagnostic
            | NodeKind::MacroExpansionExpr
    );
    let assigns = kind == NodeKind::SequenceExpr
        && syntax.children(item).into_iter().any(|part| syntax.kind(part) == NodeKind::AssignmentExpr);
    !statement && !assigns && !diverging.ends(item)
}

const OMIT_RETURN_STYLES: &[&str] = &["omit", "explicit"];

pub(super) struct OmitExplicitReturn;

impl Norm for OmitExplicitReturn {
    norm_meta! {
        id: "omit-explicit-return",
        group: Style,
        description: "Leave out `return` in a body of a single expression (`omit`), or write it in function and property bodies (`explicit`) (option: enforced_style)",
        source: Community,
        on_by_default: false,
        autocorrect: Safe,
        options: &[OptionSpec::style("enforced_style", "supported_styles", OMIT_RETURN_STYLES)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", OMIT_RETURN_STYLES);
        let syntax = &file.syntax;
        if style == "omit" {
            for statement in syntax.of_kind(NodeKind::ReturnStmt) {
                let Some(value) = syntax.children(statement).last() else { continue };
                let Some(block) = syntax.parent(statement) else { continue };
                let single = statements(file, block) == [statement];
                let body = match syntax.kind(block) {
                    NodeKind::ClosureExpr => true,
                    NodeKind::CodeBlock => {
                        returns_value(file, block) || {
                            syntax
                                .parent(block)
                                .is_some_and(|owner| syntax.kind(owner) == NodeKind::Decl(PortKind::Func))
                        }
                    }
                    _ => false,
                };
                if !single || !body {
                    continue;
                }
                let start = syntax.nodes[statement].start as usize;
                let value_start = syntax.nodes[value].start as usize;
                let fix = if has_comment_between(file, start, value_start) {
                    Vec::new()
                } else {
                    vec![Edit { start, end: value_start, text: String::new() }]
                };
                reporter.report_with_fix(
                    start,
                    start + "return".len(),
                    "Remove `return`; a body of a single expression returns its value.",
                    fix,
                );
            }
            return Ok(());
        }
        let diverging = Diverging::of(file);
        for block in syntax.of_kind(NodeKind::CodeBlock) {
            if !returns_value(file, block) {
                continue;
            }
            let body = statements(file, block);
            let [item] = body.as_slice() else { continue };
            if !is_plain_expression(file, &diverging, *item) {
                continue;
            }
            let start = syntax.nodes[*item].start as usize;
            let end = file.line_end(start).min(syntax.nodes[*item].end as usize);
            reporter.report_with_fix(
                start,
                end,
                "Write `return` before the value of this body.",
                vec![Edit { start, end: start, text: "return ".to_string() }],
            );
            if let Some(callee) = diverging.declared_elsewhere(*item) {
                reporter.unless(Query::ReturnsType(callee, vec!["Never".to_string()]));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f() -> Int { 1 }",
                "var count: Int { items.count }",
                "let g = { $0 + 1 }",
                "func f() -> Int {\n  let x = 1\n  return x\n}",
                "func f() {\n  guard a else { return }\n  g()\n}",
                "struct S {\n  init?() { return nil }\n}",
            ]),
            invalid: strings(&[
                "func f() -> Int { return 1 }",
                "var count: Int { return items.count }",
                "var count: Int {\n  get { return items.count }\n}",
                "let g = { x in return x + 1 }",
            ]),
            fixed: vec![
                ("func f() -> Int { return 1 }\n".to_string(), "func f() -> Int { 1 }\n".to_string()),
                ("let g = { x in return x + 1 }\n".to_string(), "let g = { x in x + 1 }\n".to_string()),
            ],
            path: None,
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "explicit",
            strings(&[
                "func f() -> Int { return 1 }",
                "func f() { g() }",
                "let g = { $0 + 1 }",
                "func f() -> Int { fatalError() }",
                "func fail() -> Never { fatalError() }\nfunc f() -> Int { fail() }",
                "func f() -> Int { exit(1) }",
                "func f() -> Int { Swift.fatalError(\"unreachable\") }",
                "var count: Int {\n  get { return items.count }\n  set { store(newValue) }\n}",
            ]),
            strings(&[
                "func f() -> Int { 1 }",
                "var count: Int { items.count }",
                "func exit(_ code: Int) -> Int { code }\nfunc f() -> Int { exit(1) }",
            ]),
        )]
    }
}
