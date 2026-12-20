use super::strings;
use crate::norm::{Examples, Measured, Norm, OptionSpec, Options, Reporter, StyleExamples, style_examples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{Children, Decl, DeclKind, NodeKind, SourceFile};
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::HashMap;

const METRICS_EXPORT: &str = "_regula_metrics_export";

fn exporting(options: &Options) -> bool {
    options.values.get(METRICS_EXPORT).and_then(toml::Value::as_bool).unwrap_or(false)
}

fn lines_between(file: &SourceFile, start: usize, end: usize, count_comments: bool, skip: &[(usize, usize)]) -> usize {
    let first = file.tokens.partition_point(|token| token.start() < start);
    let starts = file.line_starts();
    let line_at = |cursor: &mut usize, offset: usize| {
        while *cursor < starts.len() && starts[*cursor] as usize <= offset {
            *cursor += 1;
        }
        *cursor
    };
    let mut start_cursor = 0;
    let mut end_cursor = 0;
    let mut counted = 0;
    let mut last_line = 0usize;
    for token in &file.tokens[first..] {
        if token.start() >= end {
            break;
        }
        if token.end() > end || skip.iter().any(|&(from, to)| token.start() >= from && token.end() <= to) {
            continue;
        }
        if token.is_comment() && !count_comments {
            continue;
        }
        if start_cursor == 0 {
            start_cursor = file.line_of(token.start()).saturating_sub(1);
            end_cursor = start_cursor;
        }
        let from = line_at(&mut start_cursor, token.start());
        let to = line_at(&mut end_cursor, token.end().saturating_sub(1).max(token.start()));
        let from = from.max(last_line + 1);
        if to >= from {
            counted += to - from + 1;
            last_line = to;
        }
    }
    counted
}

fn foldable_ranges(file: &SourceFile, options: &Options) -> Vec<(usize, usize)> {
    let kinds = options.strings("count_as_one", &[]);
    if kinds.is_empty() {
        return Vec::new();
    }
    let array = kinds.contains(&"array");
    let dictionary = kinds.contains(&"dictionary");
    let mut selected = Vec::new();
    if array || dictionary {
        selected.push(NodeKind::CollectionExpr);
    }
    if kinds.contains(&"string") {
        selected.push(NodeKind::StringLiteralExpr);
    }
    if kinds.contains(&"call") {
        selected.push(NodeKind::FunctionCallExpr);
    }
    let syntax = &file.syntax;
    let mut ranges: Vec<_> = selected
        .into_iter()
        .flat_map(|kind| syntax.of_kind(kind))
        .filter_map(|index| {
            let node = &syntax.nodes[index];
            let (start, end) = (node.start as usize, node.end as usize);
            if node.kind == NodeKind::CollectionExpr && array != dictionary {
                let is_dictionary =
                    syntax.children(index).iter().any(|child| syntax.kind(child) == NodeKind::DictionaryElement)
                        || file.text[start..end].replace(char::is_whitespace, "") == "[:]";
                if is_dictionary != dictionary {
                    return None;
                }
            }
            Some((start, end))
        })
        .collect();
    ranges.sort_unstable_by_key(|&(start, end)| (start, Reverse(end)));
    ranges
}

struct BodyLines {
    count_comments: bool,
    foldable: Vec<(usize, usize)>,
}

impl BodyLines {
    fn new(file: &SourceFile, options: &Options) -> Self {
        Self { count_comments: options.boolean("count_comments", false), foldable: foldable_ranges(file, options) }
    }

    fn folded_lines(&self, file: &SourceFile, start: usize, end: usize, skip: &[(usize, usize)]) -> usize {
        let first = self.foldable.partition_point(|&(from, _)| from < start);
        let candidates = &self.foldable[first..];
        let after = candidates.partition_point(|&(from, _)| from <= end);
        let mut folded = 0;
        let mut covered_until = 0;
        for &(from, to) in &candidates[..after] {
            if to > end || from < covered_until || skip.iter().any(|&(start, end)| from >= start && to <= end) {
                continue;
            }
            let lines = lines_between(file, from, to, self.count_comments, &[]);
            if lines > 1 {
                folded += lines - 1;
                covered_until = to;
            }
        }
        folded
    }

    fn measure(&self, file: &SourceFile, start: usize, end: usize, skip: &[(usize, usize)]) -> usize {
        let length = lines_between(file, start, end, self.count_comments, skip);
        length.saturating_sub(self.folded_lines(file, start, end, skip))
    }

    fn body_length(&self, file: &SourceFile, open: usize, close: usize, skip: &[(usize, usize)]) -> usize {
        self.measure(file, file.tokens[open].end(), file.tokens[close].start(), skip)
    }
}

fn function_body_lines(file: &SourceFile, decl: &Decl, lines: &BodyLines) -> Option<usize> {
    let (open, close) = decl.body?;
    Some(lines.body_length(file, open, close, &[]))
}

fn type_body_lines(file: &SourceFile, index: usize, decl: &Decl, lines: &BodyLines) -> Option<usize> {
    let (open, close) = decl.body?;
    let nested: Vec<(usize, usize)> = file
        .descendants(index)
        .into_iter()
        .map(|child| &file.decls[child])
        .filter(|child| child.kind.is_type())
        .map(|child| (file.decl_start(child), file.decl_end(child)))
        .collect();
    Some(lines.body_length(file, open, close, &nested))
}

fn file_lines(file: &SourceFile, options: &Options) -> usize {
    let text = &file.text;
    let mut lines = text.lines().count();
    if !options.boolean("count_comments", true) {
        let with_code = lines_between(file, 0, text.len(), false, &[]);
        let with_anything = lines_between(file, 0, text.len(), true, &[]);
        lines -= with_anything - with_code;
    }
    lines
}

fn report_decl(reporter: &mut Reporter, file: &SourceFile, decl: &Decl, message: String, measured: Measured) {
    let token = &file.tokens[decl.name_token.unwrap_or(decl.keyword)];
    reporter.report_measured(token.start(), token.end(), message, measured);
}

fn max_of(value: usize, limit: usize) -> Measured {
    Measured { key: "max", value, limit }
}

fn display_name(decl: &Decl) -> String {
    match decl.kind {
        DeclKind::Init => "init".to_string(),
        DeclKind::Deinit => "deinit".to_string(),
        DeclKind::Subscript => "subscript".to_string(),
        _ => decl.name.clone().unwrap_or_default(),
    }
}

fn is_function(kind: DeclKind) -> bool {
    matches!(kind, DeclKind::Func | DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript)
}

fn length_examples(long: &str) -> Examples {
    Examples {
        valid: strings(&["func short() {\n  let a = 1\n  // a comment does not count\n\n  print(a)\n}"]),
        invalid: strings(&[long]),
        ..Examples::default()
    }
}

fn many_lines(count: usize, indent: &str) -> String {
    (0..count).map(|index| format!("{indent}let value{index} = {index}\n")).collect()
}

pub(super) struct FunctionBodyLength;

impl Norm for FunctionBodyLength {
    norm_meta! {
        id: "function-body-length",
        file_local: true,
        group: Metrics,
        description: "Keep a function's body short",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::integer("max", 50),
            OptionSpec::boolean("count_comments", false),
            OptionSpec::strings("count_as_one", &[]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let max = options.integer("max", 50);
        let export = exporting(options);
        let lines = OnceCell::new();
        for decl in &file.decls {
            if !is_function(decl.kind) {
                continue;
            }
            let Some(length) = function_body_lines(file, decl, lines.get_or_init(|| BodyLines::new(file, options)))
            else {
                continue;
            };
            if length > max || export {
                let name = display_name(decl);
                let message = format!("`{name}` has too many lines. [{length}/{max}]");
                report_decl(reporter, file, decl, message, max_of(length, max));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        length_examples(&format!("func long() {{\n{}}}", many_lines(51, "  ")))
    }
}

pub(super) struct TypeBodyLength;

impl Norm for TypeBodyLength {
    norm_meta! {
        id: "type-body-length",
        file_local: true,
        group: Metrics,
        description: "Keep a type's body short",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::integer("max", 250),
            OptionSpec::boolean("count_comments", false),
            OptionSpec::strings("count_as_one", &[]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let max = options.integer("max", 250);
        let export = exporting(options);
        let lines = OnceCell::new();
        for (index, decl) in file.decls.iter().enumerate() {
            if !matches!(decl.kind, DeclKind::Class | DeclKind::Struct | DeclKind::Enum | DeclKind::Actor)
                && !(export && decl.kind == DeclKind::Protocol)
            {
                continue;
            }
            let Some(length) = type_body_lines(file, index, decl, lines.get_or_init(|| BodyLines::new(file, options)))
            else {
                continue;
            };
            if length > max || export {
                let name = display_name(decl);
                let message = format!("`{name}` has too many lines. [{length}/{max}]");
                report_decl(reporter, file, decl, message, max_of(length, max));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["struct Small {\n  let a = 1\n}"]),
            invalid: vec![format!("struct Large {{\n{}}}", many_lines(251, "  "))],
            ..Examples::default()
        }
    }
}

pub(super) struct FileLength;

impl Norm for FileLength {
    norm_meta! {
        id: "file-length",
        file_local: true,
        group: Metrics,
        description: "Keep a file short",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::integer("max", 400),
            OptionSpec::boolean("count_comments", true),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let max = options.integer("max", 400);
        let lines = file_lines(file, options);
        if lines > max || exporting(options) {
            reporter.report_measured(0, 0, format!("The file has too many lines. [{lines}/{max}]"), max_of(lines, max));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples { valid: strings(&["let a = 1\n"]), invalid: vec![many_lines(401, "")], ..Examples::default() }
    }
}

fn function_nodes(file: &SourceFile) -> HashMap<u32, usize> {
    let kinds = [PortKind::Func, PortKind::Init, PortKind::Deinit, PortKind::Subscript].map(NodeKind::Decl);
    file.syntax.of_kinds(&kinds).into_iter().map(|index| (file.syntax.nodes[index].start, index)).collect()
}

fn node_text(file: &SourceFile, index: usize) -> &str {
    let node = &file.syntax.nodes[index];
    &file.text[node.start as usize..node.end as usize]
}

fn is_else_if(file: &SourceFile, index: usize) -> bool {
    file.syntax.parent(index).is_some_and(|parent| file.syntax.kind(parent) == NodeKind::IfExpr)
}

const ITERATING_METHODS: &[&str] = &[
    "map",
    "compactMap",
    "flatMap",
    "filter",
    "forEach",
    "reduce",
    "first",
    "last",
    "contains",
    "allSatisfy",
    "sorted",
    "sort",
    "min",
    "max",
    "drop",
    "prefix",
    "partition",
    "removeAll",
    "firstIndex",
    "lastIndex",
    "count",
    "split",
    "enumerated",
    "zip",
];

fn is_iterating_block(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let Some(call) =
        syntax.ancestors(closure).take(3).find(|&ancestor| syntax.kind(ancestor) == NodeKind::FunctionCallExpr)
    else {
        return false;
    };
    let Some(callee) = syntax.children(call).first() else { return false };
    let name = node_text(file, callee).rsplit('.').next().unwrap_or("").trim();
    ITERATING_METHODS.contains(&name)
}

#[expect(clippy::disallowed_methods, reason = "`default` and `@unknown default` are Swift's default case labels")]
fn is_default_case(file: &SourceFile, index: usize) -> bool {
    let label = node_text(file, index).trim_start();
    label.starts_with("default") || label.starts_with("@unknown")
}

const CYCLOMATIC_STYLES: &[&str] = &["mccabe", "statements", "conditions"];

#[expect(clippy::disallowed_methods, reason = "`?` ends Swift's optional-chaining expression")]
fn cyclomatic(file: &SourceFile, function: usize, style: &str) -> usize {
    let syntax = &file.syntax;
    let statements = style == "statements";
    let conditions = style == "conditions";
    let mut score: isize = if statements { 0 } else { 1 };
    let mut chained_receivers = std::collections::HashSet::new();
    let first = syntax.nodes[function].first as usize;
    let mut next = function;
    while next > first {
        let index = next - 1;
        next = index;
        if let NodeKind::Decl(kind) = syntax.kind(index)
            && !matches!(kind, PortKind::Var | PortKind::Let)
        {
            next = syntax.nodes[index].first as usize;
            continue;
        }
        match syntax.kind(index) {
            NodeKind::IfExpr
            | NodeKind::GuardStmt
            | NodeKind::WhileStmt
            | NodeKind::RepeatStmt
            | NodeKind::ForStmt
            | NodeKind::CatchClause => score += 1,
            NodeKind::TernaryExpr if !statements => score += 1,
            NodeKind::SwitchCase if statements || !is_default_case(file, index) => score += 1,
            NodeKind::FallthroughStmt if statements => score -= 1,
            NodeKind::BinaryOperatorExpr if !statements => {
                let operator = node_text(file, index);
                if operator == "&&" || operator == "||" || (conditions && operator == "??") {
                    score += 1;
                }
            }
            NodeKind::ConditionElement if conditions => {
                let first = syntax.parent(index).and_then(|parent| {
                    syntax.children(parent).into_iter().find(|&child| syntax.kind(child) == NodeKind::ConditionElement)
                });
                if first != Some(index) {
                    score += 1;
                }
            }
            NodeKind::OptionalChainingExpr if conditions => {
                let text = node_text(file, index);
                if chained_receivers.insert(text.strip_suffix('?').unwrap_or(text).to_string()) {
                    score += 1;
                }
            }
            NodeKind::ClosureExpr if conditions && is_iterating_block(file, index) => score += 1,
            _ => {}
        }
    }
    score.max(0) as usize
}

fn is_local_function(decl: &Decl) -> bool {
    decl.context == crate::syntax::Context::CodeBody
}

#[expect(
    clippy::disallowed_methods,
    reason = "`self.` and `Self.` are Swift's member access on the instance and on the type"
)]
fn cognitive(file: &SourceFile, function: usize, name: Option<&str>) -> usize {
    let syntax = &file.syntax;
    let mut score = 0usize;
    let mut stack: Vec<(usize, usize)> = syntax.children(function).into_iter().rev().map(|child| (child, 0)).collect();
    while let Some((index, level)) = stack.pop() {
        let kind = syntax.kind(index);
        let mut inner = level;
        match kind {
            NodeKind::IfExpr => {
                if is_else_if(file, index) {
                    score += 1;
                } else {
                    score += 1 + level;
                }
                inner = level + 1;
                let blocks = syntax
                    .children(index)
                    .into_iter()
                    .filter(|&child| syntax.kind(child) == NodeKind::CodeBlock)
                    .count();
                if blocks > 1 {
                    score += 1;
                }
            }
            NodeKind::GuardStmt
            | NodeKind::TernaryExpr
            | NodeKind::SwitchExpr
            | NodeKind::ForStmt
            | NodeKind::WhileStmt
            | NodeKind::RepeatStmt
            | NodeKind::CatchClause => {
                score += 1 + level;
                inner = level + 1;
            }
            NodeKind::ClosureExpr => inner = level + 1,
            NodeKind::Decl(PortKind::Func | PortKind::Init) => inner = level + 1,
            NodeKind::Decl(PortKind::Class | PortKind::Struct | PortKind::Enum | PortKind::Actor) => continue,
            NodeKind::BreakStmt | NodeKind::ContinueStmt => {
                if node_text(file, index).split_whitespace().count() > 1 {
                    score += 1;
                }
            }
            NodeKind::SequenceExpr => {
                let mut previous: Option<&str> = None;
                for child in syntax.children(index) {
                    if syntax.kind(child) != NodeKind::BinaryOperatorExpr {
                        continue;
                    }
                    let operator = node_text(file, child);
                    if matches!(operator, "&&" | "||") {
                        if previous != Some(operator) {
                            score += 1;
                        }
                        previous = Some(operator);
                    }
                }
            }
            NodeKind::FunctionCallExpr => {
                if let (Some(name), Some(callee)) = (name, syntax.children(index).first()) {
                    let callee = node_text(file, callee);
                    if (callee == name
                        || callee.strip_prefix("self.") == Some(name)
                        || callee.strip_prefix("Self.") == Some(name))
                        && super::delegates::call_fits(file, index, function)
                    {
                        score += 1;
                    }
                }
            }
            _ => {}
        }
        for child in syntax.children(index).into_iter().rev() {
            let child_level =
                if kind == NodeKind::IfExpr && syntax.kind(child) == NodeKind::IfExpr { level } else { inner };
            stack.push((child, child_level));
        }
    }
    score
}

fn check_functions(
    file: &SourceFile,
    options: &Options,
    reporter: &mut Reporter,
    default_max: usize,
    label: &str,
    skip_local: bool,
    score: impl Fn(&SourceFile, usize, &Decl) -> usize,
) -> Result<(), String> {
    let max = options.integer("max", default_max);
    let export = exporting(options);
    let nodes = function_nodes(file);
    for decl in &file.decls {
        if !is_function(decl.kind) || decl.body.is_none() || (skip_local && is_local_function(decl) && !export) {
            continue;
        }
        let Some(&node) = nodes.get(&(file.tokens[decl.first].start() as u32)) else { continue };
        let value = score(file, node, decl);
        if value > max || export {
            let name = display_name(decl);
            let message = format!("{label} complexity for `{name}` is too high. [{value}/{max}]");
            report_decl(reporter, file, decl, message, max_of(value, max));
        }
    }
    Ok(())
}

pub(super) struct CyclomaticComplexity;

impl Norm for CyclomaticComplexity {
    norm_meta! {
        id: "cyclomatic-complexity",
        file_local: true,
        group: Metrics,
        description: "Keep a function's decision points few: `mccabe` counts each branch, loop, `catch`, ternary, `&&` and `||`; `statements` counts only branching statements, every `case` included and `fallthrough` taken off, and only in functions and initializers; `conditions` also counts each further condition of an `if`, `guard` or `while`, `??`, each optional-chained receiver and each iterating closure (options: enforced_style, max)",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::style("enforced_style", "supported_styles", CYCLOMATIC_STYLES),
            OptionSpec::integer("max", 10),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", CYCLOMATIC_STYLES);
        check_functions(file, options, reporter, 10, "Cyclomatic", false, |file, node, decl| {
            if style == "statements" && !matches!(decl.kind, DeclKind::Func | DeclKind::Init) {
                return 0;
            }
            cyclomatic(file, node, style)
        })
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(a: Bool) -> Int {\n  if a { return 1 }\n  return 0\n}",
                "func f(a: A?, b: Int?) -> Int {\n  if let x = a?.b?.c, let y = b, x > 0 { return y }\n  return a?.d ?? b ?? 0\n}",
            ]),
            invalid: strings(&[
                "func f(a: Int, b: Bool, c: Bool) -> Int {\n  if a > 0 && b || c { return 1 }\n  guard b else { return 2 }\n  for x in [1] where x > 0 { _ = x }\n  while c { break }\n  switch a {\n  case 1: return 3\n  case 2: return 4\n  case 3: return 5\n  case 4: return 6\n  default: return 7\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![
            style_examples(
                "enforced_style",
                "statements",
                strings(&[
                    "func f(a: Int, b: Bool, c: Bool) -> Int {\n  if a > 0 && b || c && !b || a < -1 && c { return 1 }\n  let d = b ? 1 : c ? 2 : a > 3 ? 3 : 4\n  for x in [1] where x > 0 { _ = x }\n  switch a {\n  case 1: fallthrough\n  case 2: return 3\n  case 3: return 5\n  default: return d\n  }\n}",
                ]),
                strings(&[
                    "func f(a: Int, b: Bool) -> Int {\n  if b { return 0 }\n  if a > 9 { return 7 }\n  guard b else { return 1 }\n  for _ in [1] {}\n  while b {}\n  repeat {} while b\n  do { try g() } catch {}\n  switch a {\n  case 1: return 3\n  case 2: return 4\n  case 3: return 5\n  default: return 6\n  }\n}",
                ]),
            ),
            style_examples(
                "enforced_style",
                "conditions",
                strings(&["func f(a: A?) -> Int {\n  return a?.b ?? a?.c ?? 0\n}"]),
                strings(&[
                    "func f(a: A?, b: Int?, xs: [Int]) -> Int {\n  if let x = a?.b, let y = b, x > 0, y > 0 { return y }\n  let z = a?.d ?? b ?? 0\n  let w = c?.e ?? d?.f ?? 0\n  return xs.map { $0 + z }.filter { $0 > w }.count\n}",
                ]),
            ),
        ]
    }
}

pub(super) struct CognitiveComplexity;

impl Norm for CognitiveComplexity {
    norm_meta! {
        id: "cognitive-complexity",
        file_local: true,
        group: Metrics,
        description: "Keep a function easy to understand",
        source: Community,
        on_by_default: false,
        options: &[OptionSpec::integer("max", 15)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        check_functions(file, options, reporter, 15, "Cognitive", true, |file, node, decl| {
            let name = if decl.kind == DeclKind::Func { decl.name.as_deref() } else { None };
            cognitive(file, node, name)
        })
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(a: Int) -> String {\n  switch a {\n  case 1: return \"one\"\n  case 2: return \"two\"\n  case 3: return \"three\"\n  default: return \"many\"\n  }\n}",
                "func sumOfPrimes(max: Int) -> Int {\n  var total = 0\n  outer: for i in 1...max {\n    for j in 2..<i {\n      if i % j == 0 {\n        continue outer\n      }\n    }\n    total += i\n  }\n  return total\n}",
            ]),
            invalid: strings(&[
                "func f(a: [Int], b: Bool, c: Bool) {\n  for x in a {\n    if x > 0 && b || c {\n      while b {\n        if c { break } else { continue }\n      }\n    } else if x < 0 {\n      a.forEach { y in\n        if y > x { print(y) }\n      }\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct BlockNesting;

fn nesting_kind(file: &SourceFile, kind: NodeKind, index: usize, count_blocks: bool, guard_nests: bool) -> bool {
    match kind {
        NodeKind::IfExpr => !is_else_if(file, index),
        NodeKind::TernaryExpr
        | NodeKind::SwitchExpr
        | NodeKind::WhileStmt
        | NodeKind::RepeatStmt
        | NodeKind::ForStmt
        | NodeKind::CatchClause => true,
        NodeKind::ClosureExpr => count_blocks,
        NodeKind::GuardStmt => guard_nests,
        _ => false,
    }
}

fn nested_blocks(
    file: &SourceFile,
    root: usize,
    count_blocks: bool,
    guard_nests: bool,
    max: Option<usize>,
    skip_nested_declarations: bool,
) -> Vec<(usize, usize)> {
    let syntax = &file.syntax;
    let mut found = Vec::new();
    let mut stack: Vec<(usize, usize)> = syntax.children(root).iter().rev().map(|child| (child, 0)).collect();
    while let Some((index, level)) = stack.pop() {
        let kind = syntax.kind(index);
        let declaration =
            matches!(kind, NodeKind::Decl(decl_kind) if !matches!(decl_kind, PortKind::Var | PortKind::Let));
        if declaration && skip_nested_declarations {
            continue;
        }
        let level = if declaration { 0 } else { level };
        let nests = nesting_kind(file, kind, index, count_blocks, guard_nests);
        let level = level + usize::from(nests);
        if nests {
            found.push((index, level));
        }
        if max.is_some_and(|max| nests && level > max) {
            continue;
        }
        stack.extend(syntax.children(index).iter().rev().map(|child| (child, level)));
    }
    found
}

fn maximum_nesting(file: &SourceFile, function: usize, count_blocks: bool, guard_nests: bool) -> usize {
    nested_blocks(file, function, count_blocks, guard_nests, None, true)
        .into_iter()
        .map(|(_, level)| level)
        .max()
        .unwrap_or(0)
}

impl Norm for BlockNesting {
    norm_meta! {
        id: "block-nesting",
        file_local: true,
        group: Metrics,
        description: "Avoid deeply nested conditions and loops; a function or type declared inside a block starts again from no nesting",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::integer("max", 4),
            OptionSpec::boolean("count_blocks", false),
            OptionSpec::style("enforced_style_for_guard", "supported_styles_for_guard", &["flat", "nested"]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let max = options.integer("max", 4);
        let count_blocks = options.boolean("count_blocks", false);
        let guard_nests =
            options.style("enforced_style_for_guard", "supported_styles_for_guard", &["flat", "nested"]) == "nested";
        let syntax = &file.syntax;
        let export = exporting(options);
        if export {
            let nodes = function_nodes(file);
            for decl in &file.decls {
                if !is_function(decl.kind) {
                    continue;
                }
                let value = nodes
                    .get(&(file.tokens[decl.first].start() as u32))
                    .map_or(0, |&node| maximum_nesting(file, node, count_blocks, guard_nests));
                let name = display_name(decl);
                let message = format!("Maximum nesting for `{name}` is {value}.");
                report_decl(reporter, file, decl, message, max_of(value, max));
            }
            return Ok(());
        }
        let Some(root) = syntax.nodes.len().checked_sub(1) else { return Ok(()) };
        for (index, level) in nested_blocks(file, root, count_blocks, guard_nests, Some(max), false) {
            if level > max {
                let node = &syntax.nodes[index];
                reporter.report(
                    node.start as usize,
                    node.start as usize + 1,
                    format!("Avoid more than {max} levels of block nesting."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(a: Bool) {\n  if a {\n    for _ in [1] {\n      while a {\n        if a { break }\n      }\n    }\n  }\n}",
                "func f(a: Bool) {\n  if a {\n    for _ in [1] {\n      while a {\n        guard a else { break }\n        if a { break }\n      }\n    }\n  }\n}",
                "func f(a: Bool) {\n  for _ in [1] {\n    if a {\n      func g() {\n        if a {\n          while a {\n            if a { break }\n          }\n        }\n      }\n      g()\n    }\n  }\n}",
            ]),
            invalid: strings(&[
                "func f(a: Bool) {\n  if a {\n    for _ in [1] {\n      while a {\n        if a {\n          switch a {\n          default: break\n          }\n        }\n      }\n    }\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style_for_guard",
            "nested",
            strings(&[
                "func f(a: Bool) {\n  if a {\n    for _ in [1] {\n      while a {\n        guard a else { break }\n      }\n    }\n  }\n}",
            ]),
            strings(&[
                "func f(a: Bool) {\n  if a {\n    for _ in [1] {\n      while a {\n        if a {\n          guard a else { break }\n        }\n      }\n    }\n  }\n}",
            ]),
        )]
    }
}

pub(super) struct ParameterCount;

const DEFAULT_PARAMETER_STYLES: &[&str] = &["ignored", "counted", "counted_and_limited"];

fn parameter_counts(file: &SourceFile, function: usize, style: &str) -> Option<(usize, usize)> {
    let syntax = &file.syntax;
    let mut clause = None;
    for child in syntax.children(function) {
        match syntax.kind(child) {
            NodeKind::ParameterClause => clause = Some(child),
            NodeKind::FunctionSignature => {
                clause = syntax.children(child).into_iter().find(|&c| syntax.kind(c) == NodeKind::ParameterClause);
            }
            _ => {}
        }
        if clause.is_some() {
            break;
        }
    }
    let clause = clause?;
    let parameters: Vec<usize> =
        syntax.children(clause).into_iter().filter(|&child| syntax.kind(child) == NodeKind::Parameter).collect();
    let defaulted = parameters
        .iter()
        .filter(|&&parameter| syntax.children(parameter).iter().any(|c| syntax.kind(c) == NodeKind::InitializerClause))
        .count();
    let counted = if style == "ignored" { parameters.len() - defaulted } else { parameters.len() };
    Some((counted, defaulted))
}

impl Norm for ParameterCount {
    norm_meta! {
        id: "parameter-count",
        group: Metrics,
        description: "Avoid long parameter lists; an `override`, whose parameters its superclass fixes, is left alone",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::integer("max", 5),
            OptionSpec::style(
                "enforced_style_for_default_parameters",
                "supported_styles_for_default_parameters",
                DEFAULT_PARAMETER_STYLES,
            ),
            OptionSpec::integer("max_default_parameters", 3),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let max = options.integer("max", 5);
        let style = options.style(
            "enforced_style_for_default_parameters",
            "supported_styles_for_default_parameters",
            DEFAULT_PARAMETER_STYLES,
        );
        let max_defaulted = options.integer("max_default_parameters", 3);
        let export = exporting(options);
        let nodes = function_nodes(file);
        for decl in &file.decls {
            if !matches!(decl.kind, DeclKind::Func | DeclKind::Init | DeclKind::Subscript)
                || decl.has_modifier("override")
            {
                continue;
            }
            let Some(&node) = nodes.get(&(file.tokens[decl.first].start() as u32)) else { continue };
            let Some((counted, defaulted)) = parameter_counts(file, node, style) else { continue };
            let name = display_name(decl);
            let too_many_defaulted = style == "counted_and_limited" && defaulted > max_defaulted;
            let defaulted_measure = Measured { key: "max_default_parameters", value: defaulted, limit: max_defaulted };
            if counted > max || export {
                let message = format!("`{name}` has too many parameters. [{counted}/{max}]");
                report_decl(reporter, file, decl, message, max_of(counted, max));
                if too_many_defaulted {
                    reporter.also_measured(defaulted_measure);
                }
            } else if too_many_defaulted {
                let message =
                    format!("`{name}` has too many parameters with a default value. [{defaulted}/{max_defaulted}]");
                report_decl(reporter, file, decl, message, defaulted_measure);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(a: Int, b: Int, c: Int, d: Int, e: Int) {}",
                "struct S {\n  init(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int = 1, g: Int = 2) {}\n}",
                "final class Cell: Base {\n  override func layout(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int) {}\n}",
            ]),
            invalid: strings(&["func f(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int) {}"]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![
            style_examples(
                "enforced_style_for_default_parameters",
                "counted",
                strings(&["struct S {\n  init(a: Int, b: Int, c: Int, d: Int = 1, e: Int = 2) {}\n}"]),
                strings(&["struct S {\n  init(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int = 1) {}\n}"]),
            ),
            style_examples(
                "enforced_style_for_default_parameters",
                "counted_and_limited",
                strings(&["func f(a: Int, b: Int = 1, c: Int = 2, d: Int = 3) {}"]),
                strings(&[
                    "func f(a: Int = 1, b: Int = 2, c: Int = 3, d: Int = 4) {}",
                    "func f(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int = 1) {}",
                ]),
            ),
        ]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Holder {
    Declaration(usize),
    Parameter(usize),
}

fn ordered_holders(file: &SourceFile) -> std::collections::HashSet<Holder> {
    let syntax = &file.syntax;
    let bindings = file.bindings();
    let mut holders = std::collections::HashSet::new();
    for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
        let parts = syntax.children(sequence);
        for (position, part) in parts.iter().enumerate() {
            if syntax.kind(part) != NodeKind::BinaryOperatorExpr
                || !matches!(node_text(file, part), "<" | "<=" | ">" | ">=")
            {
                continue;
            }
            let neighbors = [position.checked_sub(1), Some(position + 1)];
            for operand in neighbors.into_iter().flatten().filter_map(|at| parts.get(at)) {
                if syntax.kind(operand) != NodeKind::DeclReferenceExpr {
                    continue;
                }
                let (name, offset) = (node_text(file, operand), syntax.nodes[operand].start as usize);
                if let Some(declaration) = bindings.declared_by(name, offset) {
                    holders.insert(Holder::Declaration(declaration));
                } else if let Some(parameter) = bindings.parameter_of(name, offset) {
                    holders.insert(Holder::Parameter(parameter));
                }
            }
        }
    }
    holders
}

fn holder_of_tuple(file: &SourceFile, tuple: usize) -> Option<Holder> {
    let syntax = &file.syntax;
    let written = |annotation: usize| {
        if syntax.kind(annotation) == NodeKind::TypeAnnotation {
            syntax.children(annotation).first()
        } else {
            Some(annotation)
        }
    };
    if let Some(declaration) = file
        .decls
        .iter()
        .position(|decl| file.bound_of(decl).iter().any(|bound| bound.annotation.and_then(written) == Some(tuple)))
    {
        return Some(Holder::Declaration(declaration));
    }
    let parent = syntax.parent(tuple)?;
    let owner = if syntax.kind(parent) == NodeKind::TypeAnnotation { syntax.parent(parent)? } else { parent };
    (syntax.kind(owner) == NodeKind::Parameter).then_some(Holder::Parameter(owner))
}

fn enclosing_type(file: &SourceFile, at: usize) -> Option<usize> {
    file.decls
        .iter()
        .enumerate()
        .filter(|(_, decl)| {
            matches!(
                decl.kind,
                DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
            ) && file.tokens[decl.first].start() <= at
                && at < file.tokens[decl.last].end()
        })
        .map(|(index, _)| index)
        .last()
}

pub(super) fn operand_owner(file: &SourceFile, types: &super::types::Types<'_>, base: usize) -> Option<String> {
    let syntax = &file.syntax;
    match syntax.kind(base) {
        NodeKind::DeclReferenceExpr if node_text(file, base).trim() == "self" => {
            enclosing_type(file, syntax.nodes[base].start as usize).map(|owner| super::qualified_name(file, owner))
        }
        NodeKind::DeclReferenceExpr => types.nominal(base).map(str::to_string),
        _ => None,
    }
}

pub(crate) fn ordered_operands(
    file: &SourceFile,
    parts: Children<'_>,
    mut member: impl FnMut(String, &str),
    mut call: impl FnMut(&str),
) {
    let syntax = &file.syntax;
    let mut types = None;
    for (position, part) in parts.iter().enumerate() {
        if syntax.kind(part) != NodeKind::BinaryOperatorExpr
            || !matches!(node_text(file, part).trim(), "<" | "<=" | ">" | ">=")
        {
            continue;
        }
        let neighbors = [position.checked_sub(1), Some(position + 1)];
        for operand in neighbors.into_iter().flatten().filter_map(|at| parts.get(at)) {
            match syntax.kind(operand) {
                NodeKind::MemberAccessExpr => {
                    let Some(base) = syntax.children(operand).first() else { continue };
                    let Some(name) = super::nodes::accessed_member(file, operand) else { continue };
                    let types = types.get_or_insert_with(|| super::types::Types::of(file));
                    if let Some(owner) = operand_owner(file, types, base) {
                        member(owner, name);
                    }
                }
                NodeKind::FunctionCallExpr => {
                    let Some(callee) = syntax.children(operand).first() else { continue };
                    if syntax.kind(callee) == NodeKind::DeclReferenceExpr {
                        call(node_text(file, callee).trim());
                    }
                }
                _ => {}
            }
        }
    }
}

fn ordered_elsewhere(file: &SourceFile, tuple: usize, holder: Option<Holder>) -> Option<crate::module::Query> {
    let syntax = &file.syntax;
    if let Some(Holder::Declaration(declaration)) = holder {
        let decl = &file.decls[declaration];
        let owner = decl.parent.filter(|&owner| {
            matches!(
                file.decls[owner].kind,
                DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
            )
        })?;
        return Some(crate::module::Query::OrderedMember(super::qualified_name(file, owner), decl.name.clone()?));
    }
    let clause = syntax.parent(tuple).filter(|&parent| syntax.kind(parent) == NodeKind::ReturnClause)?;
    let function = syntax.ancestors(clause).find(|&node| syntax.kind(node) == NodeKind::Decl(PortKind::Func))?;
    let start = syntax.nodes[function].start as usize;
    let decl = file.decls.iter().find(|decl| decl.kind == DeclKind::Func && file.decl_start(decl) == start)?;
    (decl.context == crate::syntax::Context::File)
        .then(|| decl.name.clone().map(crate::module::Query::OrderedCall))
        .flatten()
}

fn lays_out_storage(file: &SourceFile, tuple: usize, elements: &[usize]) -> bool {
    let syntax = &file.syntax;
    let Some((&first, rest)) = elements.split_first() else { return false };
    let element = node_text(file, first).trim();
    if rest.iter().any(|&other| node_text(file, other).trim() != element) {
        return false;
    }
    if syntax.parent(tuple).is_some_and(|parent| syntax.kind(parent) == NodeKind::Decl(PortKind::Typealias)) {
        return true;
    }
    matches!(
        holder_of_tuple(file, tuple),
        Some(Holder::Declaration(declaration))
            if file.decls[declaration].kind.is_property() && !file.decls[declaration].computed
    )
}

pub(super) struct LargeTuple;

impl Norm for LargeTuple {
    norm_meta! {
        id: "large-tuple",
        scan_needs: crate::module::ScanNeeds::ORDERED,
        known_problems: &[
        ],
        group: Metrics,
        description: "Use a struct instead of a tuple of four or more elements; a tuple of three stays (option: max)",
        source: Community,
        options: &[OptionSpec::integer("max", 3)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let max = options.integer("max", 3);
        let syntax = &file.syntax;
        let mut ordered = None;
        for index in syntax.of_kind(NodeKind::TupleType) {
            let node = &syntax.nodes[index];
            if let Some(parent) = syntax.parent(index)
                && syntax.kind(parent) == NodeKind::FunctionType
                && syntax.children(parent).first() == Some(index)
            {
                continue;
            }
            let members: Vec<usize> = syntax
                .children(index)
                .into_iter()
                .filter(|&child| syntax.kind(child) == NodeKind::TupleTypeElement)
                .collect();
            let elements = members.len();
            if elements > max {
                if lays_out_storage(file, index, &members) {
                    continue;
                }
                let ordered = ordered.get_or_insert_with(|| ordered_holders(file));
                let holder = holder_of_tuple(file, index);
                if holder.is_some_and(|holder| ordered.contains(&holder)) {
                    continue;
                }
                reporter.report_measured(
                    node.start as usize,
                    node.end as usize,
                    format!("Use a struct instead of this tuple; it has too many elements. [{elements}/{max}]"),
                    max_of(elements, max),
                );
                if let Some(query) = ordered_elsewhere(file, index, holder) {
                    reporter.unless(query);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f() -> (Int, String) { (1, \"\") }",
                "func f() -> (Int, String, Bool) { (1, \"\", true) }",
                "let g: (Int, Int, Int, Int) -> Void = { _, _, _, _ in }",
                "func less(_ l: (Int, Int, Int, Int), _ r: (Int, Int, Int, Int)) -> Bool { l < r }",
                "func f(a: Int, b: Int) -> Bool {\n  let low: (Int, Int, Int, Int) = (a, b, 0, 0)\n  let high: (Int, Int, Int, Int) = (b, a, 0, 0)\n  return low <= high\n}",
                "struct S {\n  var key: (Int, Int, Int, Int)\n  func before(_ other: S) -> Bool { key < other.key }\n}",
                "struct S {\n  var key: (Int, Int, Int, String)\n}\nfunc before(_ a: S, _ b: S) -> Bool { a.key < b.key }",
                "struct S {\n  var key: (Int, Int, Int, String)\n  func before(_ other: S) -> Bool { self.key < other.key }\n}",
                "func key(_ s: Int) -> (Int, Int, Int, String) { (s, 0, 0, \"\") }\nfunc before(_ a: Int, _ b: Int) -> Bool { key(a) < key(b) }",
                "struct S {\n  var slots: (Int, Int, Int, Int, Int, Int, Int, Int, Int, Int, Int, Int, Int, Int, Int, Int)\n}",
                "struct S {\n  let slots: (UInt8, UInt8, UInt8, UInt8) = (0, 0, 0, 0)\n}",
                "class S {\n  static var slots: (Int, Int, Int, Int) = (0, 0, 0, 0)\n}",
                "var slots: (Int, Int, Int, Int) = (0, 0, 0, 0)",
                "typealias Slots = (Int32, Int32, Int32, Int32)",
                "func f() {\n  var buffer: (UInt8, UInt8, UInt8, UInt8) = (0, 0, 0, 0)\n  withUnsafeMutableBytes(of: &buffer) { _ in }\n}",
                "struct S {\n  var slots: (Int, Int, Int, Int) {\n    didSet { print(slots.0) }\n  }\n}",
            ]),
            invalid: strings(&[
                "func f() -> (Int, String, Bool, Double) { (1, \"\", true, 2) }",
                "func same(_ l: (Int, Int, Int, Int), _ r: (Int, Int, Int, Int)) -> Bool { l == r }",
                "func f(a: Int) -> Bool {\n  let key: (Int, Int, Int, String) = (a, 0, 0, \"\")\n  func g() -> Bool {\n    let key = 1\n    return key < 2\n  }\n  return g()\n}",
                "struct S {\n  var key: (Int, Int, Int, String)\n  var rank = 0\n}\nfunc before(_ a: S, _ b: S) -> Bool { a.rank < b.rank }",
                "struct S {\n  var key: (Int, Int, Int, String)\n}\nfunc same(_ a: S, _ b: S) -> Bool { a.key == b.key }",
                "func key(_ s: Int) -> (Int, Int, Int, String) { (s, 0, 0, \"\") }\nfunc same(_ a: Int, _ b: Int) -> Bool { key(a) == key(b) }",
                "let pair: (a: Int, b: Int, c: Int, d: Int) = (1, 2, 3, 4)",
                "struct S {\n  var mixed: (Int, Int, Int, String)\n}",
                "struct S {\n  var slots: (Int, Int, Int, Int) { (0, 0, 0, 0) }\n}",
                "struct S {\n  var slots: (Int, Int, Int, Int) {\n    get { (0, 0, 0, 0) }\n    set {}\n  }\n}",
                "struct S {\n  func slots() -> (Int, Int, Int, Int) { (0, 0, 0, 0) }\n}",
                "struct S {\n  var slots: [(Int, Int, Int, Int)]\n}",
                "struct S {\n  var slots: Int, other: (Int, Int, Int, Int, String)\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct ClosureBodyLength;

impl Norm for ClosureBodyLength {
    norm_meta! {
        id: "closure-body-length",
        file_local: true,
        group: Metrics,
        description: "Keep a closure's body short",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::integer("max", 30),
            OptionSpec::strings("allowed_methods", &[]),
            OptionSpec::boolean("count_comments", false),
            OptionSpec::strings("count_as_one", &[]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let max = options.integer("max", 30);
        let allowed = options.strings("allowed_methods", &[]);
        let syntax = &file.syntax;
        let lines = OnceCell::new();
        for index in syntax.of_kind(NodeKind::ClosureExpr) {
            let node = &syntax.nodes[index];
            if !allowed.is_empty() {
                let callee = syntax
                    .ancestors(index)
                    .take(3)
                    .find(|&ancestor| syntax.kind(ancestor) == NodeKind::FunctionCallExpr)
                    .and_then(|call| syntax.children(call).first())
                    .map(|callee| node_text(file, callee).rsplit('.').next().unwrap_or("").trim());
                if callee.is_some_and(|name| allowed.contains(&name)) {
                    continue;
                }
            }
            let signature = syntax
                .children(index)
                .into_iter()
                .find(|&child| syntax.kind(child) == NodeKind::ClosureSignature)
                .map(|child| (syntax.nodes[child].start as usize, syntax.nodes[child].end as usize));
            let start = signature.map_or(node.start as usize + 1, |(_, end)| end);
            let end = (node.end as usize).saturating_sub(1);
            let length = lines.get_or_init(|| BodyLines::new(file, options)).measure(file, start, end, &[]);
            if length > max {
                reporter.report_measured(
                    node.start as usize,
                    node.start as usize + 1,
                    format!("The closure has too many lines. [{length}/{max}]"),
                    max_of(length, max),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["let f = { (a: Int) in\n  a + 1\n}"]),
            invalid: vec![format!("let f = {{\n{}}}", many_lines(31, "  "))],
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn run_with_export<N: Norm>(norm: &N, source: &str) -> (Vec<crate::norm::Finding>, Vec<String>) {
        let read = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let values = [(METRICS_EXPORT.to_string(), toml::Value::Boolean(true))].into_iter().collect();
        let options = Options { values, read: Some(read.clone()) };
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(norm.id(), norm.default_severity());
        assert_eq!(norm.check(&file, &options, &mut reporter), Ok(()));
        let names =
            read.lock().expect("option discovery lock is available").iter().map(|entry| entry.name.clone()).collect();
        (reporter.findings, names)
    }

    fn cognitive_of(source: &str) -> usize {
        let file = SourceFile::parse("A.swift", source.to_string());
        let nodes = function_nodes(&file);
        let decl = file.decls.iter().find(|decl| decl.kind == DeclKind::Func).unwrap();
        cognitive(&file, nodes[&(file.tokens[decl.first].start() as u32)], decl.name.as_deref())
    }

    #[test]
    fn cognitive_WithACallToItselfAndToAnOverload_CountsOnlyTheRecursion() {
        let recursive = cognitive_of("func walk(_ node: Node) {\n  walk(node.next)\n}\n");
        let overload = cognitive_of("func walk(_ node: Node) {\n  walk(nodes: node.children)\n}\n");

        assert_eq!((recursive, overload), (1, 0));
    }

    fn assert_export_is_private<N: Norm>(norm: &N, source: &str) {
        let declared = crate::norm::option_entries(norm.options());
        assert!(!declared.iter().any(|entry| entry.name == METRICS_EXPORT), "{declared:?}");

        let (findings, read) = run_with_export(norm, source);
        assert!(!read.iter().any(|name| name == METRICS_EXPORT), "{read:?}");
        assert!(!findings.is_empty(), "{} did not export its metric", norm.id());
    }

    fn counted_by_search(
        file: &SourceFile,
        start: usize,
        end: usize,
        count_comments: bool,
        skip: &[(usize, usize)],
    ) -> usize {
        let mut counted = 0;
        let mut last_line = 0usize;
        for token in file.tokens.iter().filter(|token| token.start() >= start && token.start() < end) {
            if token.end() > end || skip.iter().any(|&(from, to)| token.start() >= from && token.end() <= to) {
                continue;
            }
            if token.is_comment() && !count_comments {
                continue;
            }
            let from = file.line_of(token.start()).max(last_line + 1);
            let to = file.line_of(token.end().saturating_sub(1).max(token.start()));
            if to >= from {
                counted += to - from + 1;
                last_line = to;
            }
        }
        counted
    }

    #[test]
    fn linesBetween_OverEveryRange_MatchesCountingByBinarySearch() {
        let sources = [
            "",
            "\n\n\n",
            "let a = 1",
            "/* a\n b\n c */ let d = \"\"\"\n  x\n  y\n  \"\"\"\n// e\n\n\nlet f = 2 // g\n",
            "func f() {\n  let a = \"\\(b\n)\"\n\n  /// doc\n  return\n}\n",
            "let 👦🏻 = \"é\"\r\nlet b = [\n  1,\n  2,\n]\r\n",
            "#if A\nlet a = 1\n#else\nlet a = 2\n#endif\n",
        ];
        for source in sources {
            let file = SourceFile::parse("A.swift", source.to_string());
            let mut cuts: Vec<usize> = file.tokens.iter().flat_map(|token| [token.start(), token.end()]).collect();
            cuts.extend([0, source.len()]);
            cuts.sort_unstable();
            cuts.dedup();
            let skips: Vec<Vec<(usize, usize)>> = vec![
                Vec::new(),
                file.tokens.iter().step_by(3).map(|token| (token.start(), token.end())).collect(),
                vec![(0, source.len() / 2)],
            ];
            for &start in &cuts {
                for &end in cuts.iter().filter(|&&end| end >= start) {
                    for skip in &skips {
                        for count_comments in [false, true] {
                            assert_eq!(
                                lines_between(&file, start, end, count_comments, skip),
                                counted_by_search(&file, start, end, count_comments, skip),
                                "{source:?} {start}..{end} comments={count_comments} skip={skip:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn metricsExport_IsNotDiscoveredAsAnOptionAndStillExportsMetrics() {
        assert_export_is_private(&FileLength, "let value = 1");
        assert_export_is_private(&CyclomaticComplexity, "func value() {}");
    }

    #[test]
    fn largeTuple_WithASortKeyComparedInAnotherFile_KeepsTheKey() {
        let found = crate::module::settled(
            LargeTuple,
            &[
                "struct S {\n  var key: (Int, Int, Int, String)\n  var other: (Int, Int, Int, String)\n}\n",
                "func before(_ a: S, _ b: S) -> Bool { a.key < b.key }\n",
            ],
        );

        assert_eq!(found[0].len(), 1);
        assert_eq!(found[0][0].start, 59);
    }

    #[test]
    fn largeTuple_WithAFunctionNameDeclaredTwice_ReportsItsResult() {
        let found = crate::module::settled(
            LargeTuple,
            &[
                "func key(_ s: Int) -> (Int, Int, Int, String) { (s, 0, 0, \"\") }\n",
                "func key(_ s: String) -> (Int, Int, Int, String) { (0, 0, 0, s) }\n",
                "func before(_ a: Int, _ b: Int) -> Bool { key(a) < key(b) }\n",
            ],
        );

        assert_eq!(found[0].len(), 1);
        assert_eq!(found[1].len(), 1);
    }
}
