use super::control_flow::statements;
use super::nodes::{code_slice, node_code, node_range, node_text};
use super::references::{annotation, reference};
use super::strings;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

const MUTATING: &[&str] = &[
    "append",
    "insert",
    "remove",
    "removeAll",
    "removeFirst",
    "removeLast",
    "removeSubrange",
    "removeValue",
    "replaceSubrange",
    "updateValue",
    "formUnion",
    "formIntersection",
    "subtract",
    "merge",
    "sort",
    "reverse",
    "shuffle",
    "swapAt",
    "popLast",
];

const COMPOUND: &[&str] = &["+=", "-=", "*=", "/="];

pub(super) struct DictionaryDefaultSubscript;

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Default,
    Bang,
    Optional,
}

impl Norm for DictionaryDefaultSubscript {
    norm_meta! {
        id: "dictionary-default-subscript",
        group: Safety,
        description: "Change a dictionary value in place with `d[k, default: …]` instead of copying `d[k]` into a variable, mutating it and writing it back, which copies the whole value on every update",
        references: &[
            "https://developer.apple.com/documentation/swift/dictionary/subscript(_:default:)",
            "https://stackoverflow.com/questions/42486686",
            "https://stackoverflow.com/questions/52637092",
        ],
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for block in syntax
            .of_kind(NodeKind::CodeBlock)
            .chain(syntax.of_kind(NodeKind::ClosureExpr))
            .chain(syntax.of_kind(NodeKind::SwitchCase))
            .chain(syntax.of_kind(NodeKind::IfConfigClause))
        {
            let list = statements(file, block);
            for (at, &statement) in list.iter().enumerate() {
                if let Some(found) = binding(file, statement, &list[at + 1..]) {
                    report(file, reporter, &found);
                } else if let Some(found) = concatenation(file, statement) {
                    report(file, reporter, &found);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func f(_ d: inout [String: [Int]]) {\n  d[\"a\", default: []].append(1)\n}",
                "func f(_ d: inout [String: [Int]]) {\n  d[\"a\"]?.append(1)\n}",
                "func f(_ d: inout [String: [Int]]) {\n  d[\"a\"]!.append(1)\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"b\"] = v\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"a\"] = v\n  use(v)\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  log(v)\n  d[\"a\"] = v\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(d.count)\n  d[\"a\"] = v\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(v.count)\n  d[\"a\"] = v\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  d[\"a\"] = v\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[next()] ?? []\n  v.append(1)\n  d[next()] = v\n}",
                "func f(_ d: inout [String: Int]) {\n  var v = d[\"a\"] ?? 0\n  v += 1\n  d[\"a\"] = v\n}",
                "func f(_ d: inout [String: Box]) {\n  var v = d[\"a\"]!\n  v.items.append(1)\n  d[\"a\"] = v\n}",
                "func f(_ d: inout [String: Box]) {\n  if var v = d[\"a\"] {\n    v.items.append(1)\n    d[\"a\"] = v\n  }\n}",
                "func f(_ d: inout [String: [Int]], _ e: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  e[\"a\"] = v\n}",
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"a\"] = v + [2]\n}",
                "func f(_ d: inout [String: [Int]], _ other: [Int]) {\n  d[\"a\"] = other + (d[\"a\"] ?? [])\n}",
                "func f(_ d: inout [String: [Int]], _ other: [Int]) {\n  d[\"a\"] = (d[\"b\"] ?? []) + other\n}",
                "func f(_ d: inout [String: [Int]]) {\n  let note = \"var v = d[k] ?? []\"\n  use(note)\n}",
                "func f(_ d: inout Table) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"a\"] = v\n}",
            ]),
            invalid: strings(&[
                "func f(_ d: inout [String: [Int]]) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"a\"] = v\n}",
                "func f(_ d: inout [String: [Int]], _ k: String) {\n  var v = d[k] ?? []\n  v.append(1)\n  v.append(2)\n  d[k] = v\n}",
                "func f(_ d: inout [String: String], _ k: String) {\n  var v = d[k] ?? \"\"\n  v += \"x\"\n  d[k] = v\n}",
                "func f(_ d: inout [String: [String: Int]], _ k: String) {\n  var v = d[k] ?? [:]\n  v[\"n\"] = 1\n  d[k] = v\n}",
                "func f(_ d: inout [String: Set<Int>], _ k: String) {\n  var v = d[k] ?? []\n  v.insert(1)\n  d[k] = v\n  other()\n}",
                "func f(_ d: inout [String: [Int]], _ k: String) {\n  var v = d[k]!\n  v.append(1)\n  d[k] = v\n}",
                "func f(_ d: inout [String: [Int]], _ k: String) {\n  if var v = d[k] {\n    v.append(1)\n    d[k] = v\n  }\n}",
                "func f(_ d: inout [String: [Int]], _ k: String) {\n  guard var v = d[k] else { return }\n  v.append(1)\n  d[k] = v\n}",
                "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n  d[k] = (d[k] ?? []) + [x]\n}",
                "final class Index {\n  var groups: [String: [Int]] = [:]\n  func add(_ k: String, _ x: Int) {\n    var v = self.groups[k] ?? []\n    v.append(x)\n    self.groups[k] = v\n  }\n}",
                "func f() {\n  var d = [String: [Int]]()\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"a\"] = v\n}",
            ]),
            ..Examples::default()
        }
    }
}

struct Found {
    start: usize,
    end: usize,
    message: String,
}

fn report(file: &SourceFile, reporter: &mut Reporter, found: &Found) {
    let _ = file;
    reporter.report(found.start, found.end, found.message.clone());
}

fn subscript(file: &SourceFile, node: usize) -> Option<(usize, usize)> {
    let syntax = &file.syntax;
    (syntax.kind(node) == NodeKind::SubscriptCallExpr).then_some(())?;
    let [base, list] = syntax.children(node).exact()?;
    (syntax.kind(list) == NodeKind::ArgumentList).then_some(())?;
    let [argument] = syntax.children(list).exact()?;
    let key = syntax.children(argument).last()?;
    (syntax.nodes[argument].start == syntax.nodes[key].start).then_some(())?;
    let effects = syntax.descendants(key).chain([key]).any(|inner| {
        matches!(
            syntax.kind(inner),
            NodeKind::FunctionCallExpr
                | NodeKind::ClosureExpr
                | NodeKind::TryExpr
                | NodeKind::AwaitExpr
                | NodeKind::MacroExpansionExpr
        )
    });
    (!effects).then_some((base, key))
}

fn same_code(file: &SourceFile, left: usize, right: usize) -> bool {
    let (left, right) = (node_code(file, left), node_code(file, right));
    left.len() == right.len() && left.iter().zip(&right).all(|(&a, &b)| file.token_text(a) == file.token_text(b))
}

fn literal_default(file: &SourceFile, node: usize) -> bool {
    matches!(file.syntax.kind(node), NodeKind::CollectionExpr | NodeKind::StringLiteralExpr)
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[K: V]`, `Name<…>` and `String` are Swift's spellings of the standard library's value collections"
)]
fn value_semantic_value(dictionary: &str) -> bool {
    let value = if let Some(inner) = dictionary.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        let mut depth = 0usize;
        let colon = inner.char_indices().find(|&(_, c)| {
            match c {
                '[' | '(' | '<' => depth += 1,
                ']' | ')' | '>' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && c == ':'
        });
        colon.map(|(at, _)| inner[at + 1..].trim())
    } else if let Some(inner) = dictionary.strip_prefix("Dictionary<").and_then(|rest| rest.strip_suffix('>')) {
        let mut depth = 0usize;
        let comma = inner.char_indices().find(|&(_, c)| {
            match c {
                '[' | '(' | '<' => depth += 1,
                ']' | ')' | '>' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && c == ','
        });
        comma.map(|(at, _)| inner[at + 1..].trim())
    } else {
        None
    };
    value.is_some_and(|value| {
        value.starts_with('[')
            || value == "String"
            || ["Array<", "Set<", "Dictionary<", "ContiguousArray<"].iter().any(|prefix| value.starts_with(prefix))
    })
}

fn known_dictionary(file: &SourceFile, base: usize, need_value_type: bool) -> bool {
    reference(file, base).is_some_and(|(nominal, _)| nominal == "Dictionary")
        && (!need_value_type || annotation(file, base).is_some_and(value_semantic_value))
}

fn is_mutation_of(file: &SourceFile, statement: usize, name: &str, dictionary: &str) -> bool {
    let syntax = &file.syntax;
    let tokens = node_code(file, statement);
    let mentions = |word: &str| tokens.iter().filter(|&&token| file.token_text(token) == word).count();
    if mentions(name) != 1 || mentions(dictionary) != 0 {
        return false;
    }
    match syntax.kind(statement) {
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(statement).first() else { return false };
            if syntax.kind(callee) != NodeKind::MemberAccessExpr {
                return false;
            }
            let Some(base) = syntax.children(callee).first() else { return false };
            let method = node_text(file, callee).rsplit('.').next().unwrap_or_default().trim();
            syntax.kind(base) == NodeKind::DeclReferenceExpr
                && node_text(file, base).trim() == name
                && MUTATING.contains(&method)
                && !syntax.children(statement).iter().any(|part| syntax.kind(part) == NodeKind::ClosureExpr)
        }
        NodeKind::SequenceExpr => {
            let Some([target, operator, _]) = syntax.children(statement).exact() else { return false };
            let operator = node_text(file, operator).trim();
            if operator != "=" && !COMPOUND.contains(&operator) {
                return false;
            }
            match syntax.kind(target) {
                NodeKind::DeclReferenceExpr => node_text(file, target).trim() == name && operator != "=",
                NodeKind::SubscriptCallExpr => syntax.children(target).first().is_some_and(|base| {
                    syntax.kind(base) == NodeKind::DeclReferenceExpr && node_text(file, base).trim() == name
                }),
                _ => false,
            }
        }
        _ => false,
    }
}

fn written_back(file: &SourceFile, statement: usize, sub: usize, name: &str) -> bool {
    let syntax = &file.syntax;
    if syntax.kind(statement) != NodeKind::SequenceExpr {
        return false;
    }
    let Some([target, operator, value]) = syntax.children(statement).exact() else { return false };
    syntax.kind(operator) == NodeKind::AssignmentExpr
        && syntax.kind(value) == NodeKind::DeclReferenceExpr
        && node_text(file, value).trim() == name
        && same_code(file, target, sub)
}

fn binding(file: &SourceFile, statement: usize, following: &[usize]) -> Option<Found> {
    let syntax = &file.syntax;
    let (name, sub, source, rest, fallback, replaced_from) = match syntax.kind(statement) {
        NodeKind::Decl(_) => {
            let [binding] = syntax
                .children(statement)
                .into_iter()
                .filter(|&c| syntax.kind(c) == NodeKind::PatternBinding)
                .collect::<Vec<_>>()[..]
            else {
                return None;
            };
            (code_slice(file, statement).first().map(|&t| file.code_text(t)) == Some("var")).then_some(())?;
            let [pattern, clause] = syntax.children(binding).exact()?;
            (syntax.kind(pattern) == NodeKind::IdentifierPattern && syntax.kind(clause) == NodeKind::InitializerClause)
                .then_some(())?;
            let value = syntax.children(clause).first()?;
            let name = node_text(file, pattern).trim();
            match syntax.kind(value) {
                NodeKind::ForceUnwrapExpr => (
                    name,
                    syntax.children(value).first()?,
                    Source::Bang,
                    following.to_vec(),
                    None,
                    node_range(file, statement).0,
                ),
                NodeKind::SequenceExpr => {
                    let [sub, operator, default] = syntax.children(value).exact()?;
                    (node_text(file, operator).trim() == "??" && literal_default(file, default)).then_some(())?;
                    (name, sub, Source::Default, following.to_vec(), Some(default), node_range(file, statement).0)
                }
                _ => return None,
            }
        }
        NodeKind::IfExpr | NodeKind::GuardStmt => {
            let conditions: Vec<usize> = syntax
                .children(statement)
                .into_iter()
                .filter(|&c| syntax.kind(c) == NodeKind::ConditionElement)
                .collect();
            let [condition] = conditions[..] else { return None };
            (code_slice(file, condition).first().map(|&t| file.code_text(t)) == Some("var")).then_some(())?;
            let [pattern, value] = syntax.children(condition).exact()?;
            (syntax.kind(pattern) == NodeKind::ExpressionPattern).then_some(())?;
            let rest = if syntax.kind(statement) == NodeKind::IfExpr {
                let then = syntax.children(statement).into_iter().find(|&c| syntax.kind(c) == NodeKind::CodeBlock)?;
                statements(file, then)
            } else {
                following.to_vec()
            };
            (node_text(file, pattern).trim(), value, Source::Optional, rest, None, node_range(file, statement).0)
        }
        _ => return None,
    };
    let (base, _) = subscript(file, sub)?;
    let dictionary = node_text(file, base).trim();
    if !known_dictionary(file, base, source != Source::Default) {
        return None;
    }
    let bare = dictionary.rsplit('.').next().unwrap_or(dictionary);
    let written = rest.iter().position(|&next| written_back(file, next, sub, name))?;
    let mutations = &rest[..written];
    if mutations.is_empty() || !mutations.iter().all(|&next| is_mutation_of(file, next, name, bare)) {
        return None;
    }
    let used_later = rest[written + 1..]
        .iter()
        .any(|&next| node_code(file, next).iter().any(|&token| file.token_text(token) == name));
    if used_later {
        return None;
    }
    let key = node_text(file, syntax.children(syntax.children(sub).last()?).first()?).trim();
    let suggestion = match (source, fallback) {
        (Source::Default, Some(default)) => {
            format!("{dictionary}[{key}, default: {}]", node_text(file, default).trim())
        }
        (Source::Bang, _) => format!("{dictionary}[{key}]!"),
        _ => format!("{dictionary}[{key}]?"),
    };
    Some(Found {
        start: replaced_from,
        end: node_range(file, rest[written]).1,
        message: format!(
            "Mutate `{name}` in place through `{suggestion}`; reading the value into a variable and writing it back copies the whole value on every update."
        ),
    })
}

fn concatenation(file: &SourceFile, statement: usize) -> Option<Found> {
    let syntax = &file.syntax;
    (syntax.kind(statement) == NodeKind::SequenceExpr).then_some(())?;
    let [target, assignment, group, plus, _] = syntax.children(statement).exact()?;
    (syntax.kind(assignment) == NodeKind::AssignmentExpr && node_text(file, plus).trim() == "+").then_some(())?;
    let (base, key) = subscript(file, target)?;
    (syntax.kind(group) == NodeKind::TupleExpr).then_some(())?;
    let [element] = syntax.children(group).exact()?;
    let inner = syntax.children(element).first()?;
    let [read, operator, default] = syntax.children(inner).exact()?;
    (node_text(file, operator).trim() == "??" && literal_default(file, default) && same_code(file, read, target))
        .then_some(())?;
    known_dictionary(file, base, false).then_some(())?;
    let (start, end) = node_range(file, statement);
    let dictionary = node_text(file, base).trim();
    Some(Found {
        start,
        end,
        message: format!(
            "Append in place with `{dictionary}[{}, default: {}] += …`; building a new value from `{dictionary}[…] ?? …` copies the whole value on every update.",
            node_text(file, key).trim(),
            node_text(file, default).trim()
        ),
    })
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests assert on the text of a finding and of the source they feed")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    fn findings(source: &str) -> Vec<String> {
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(DictionaryDefaultSubscript.id(), Severity::Warning);
        DictionaryDefaultSubscript.check(&file, &Options::default(), &mut reporter).unwrap();
        reporter.findings.iter().map(|finding| finding.message.clone()).collect()
    }

    fn body(statements: &str) -> String {
        format!("func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {{\n{statements}\n}}\n")
    }

    #[test]
    fn dictionaryDefaultSubscript_WithEachSource_NamesTheRewrite() {
        let default = findings(&body("  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v"));
        assert_eq!(default.len(), 1);
        assert!(default[0].contains("d[k, default: []]"), "{default:?}");
        let bang = findings(&body("  var v = d[k]!\n  v.append(x)\n  d[k] = v"));
        assert!(bang.len() == 1 && bang[0].contains("d[k]!"), "{bang:?}");
        let optional = findings(&body("  if var v = d[k] {\n    v.append(x)\n    d[k] = v\n  }"));
        assert!(optional.len() == 1 && optional[0].contains("d[k]?"), "{optional:?}");
        let guarded = findings(&body("  guard var v = d[k] else { return }\n  v.append(x)\n  d[k] = v"));
        assert!(guarded.len() == 1 && guarded[0].contains("d[k]?"), "{guarded:?}");
        let concatenated = findings(&body("  d[k] = (d[k] ?? []) + [x]"));
        assert!(concatenated.len() == 1 && concatenated[0].contains("default: []"), "{concatenated:?}");
    }

    #[test]
    fn dictionaryDefaultSubscript_WithEachMutationShape_Reports() {
        for mutation in
            ["v.append(x)", "v.insert(x, at: 0)", "v += [x]", "v[0] = x", "v.removeAll()", "v.append(x)\n  v.append(x)"]
        {
            let source = body(&format!("  var v = d[k] ?? []\n  {mutation}\n  d[k] = v"));
            assert_eq!(findings(&source).len(), 1, "{mutation}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAChangedShape_ReportsNothing() {
        for statements in [
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v\n  use(v)",
            "  var v = d[k] ?? []\n  v.append(x)\n  use(v)\n  d[k] = v",
            "  var v = d[k] ?? []\n  v = [x]\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.append(v.count)\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.append(d.count)\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[\"other\"] = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k + \"s\"] = v",
            "  var v = d[k] ?? []\n  d[k] = v",
            "  var v = d[k] ?? [1]\n  v.sort { $0 > $1 }\n  d[k] = v",
            "  var v = d[key()] ?? []\n  v.append(x)\n  d[key()] = v",
            "  let v = d[k] ?? []\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v + [x]",
            "  d[k] = other + (d[k] ?? [])",
            "  d[k] = (d[k] ?? []) - [x]",
            "  d[k, default: []].append(x)",
            "  d[k]?.append(x)",
        ] {
            assert_eq!(findings(&body(statements)).len(), 0, "{statements}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithValuesOfUnknownKind_ReportsNothing() {
        for header in [
            "func f(_ d: inout [String: Box], _ k: String)",
            "func f(_ d: inout [String: Int], _ k: String)",
            "func f(_ d: inout [String: [Int]]?, _ k: String)",
            "func f(_ d: inout Table, _ k: String)",
            "func f(_ d: inout [Int], _ k: Int)",
        ] {
            for shape in [
                "  var v = d[k]!\n  v.append(1)\n  d[k] = v",
                "  if var v = d[k] {\n    v.append(1)\n    d[k] = v\n  }",
                "  var v = d[k] ?? []\n  v.append(1)\n  d[k] = v",
            ] {
                let known =
                    header.contains("[String: [Int]]?") || header.contains("Table") || header.contains("[Int],");
                let literal = shape.contains("?? []");
                let reported = findings(&format!("{header} {{\n{shape}\n}}\n")).len();
                assert_eq!(reported, usize::from(!known && literal), "{header} {shape}");
            }
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithMembersClosuresAndSwitch_FollowsTheBlock() {
        let member = "final class A {\n  var groups: [String: [Int]] = [:]\n  func f(_ k: String) {\n    var v = self.groups[k] ?? []\n    v.append(1)\n    self.groups[k] = v\n  }\n}\n";
        assert_eq!(findings(member).len(), 1);
        let closure = "func f(_ d: inout [String: [Int]], _ xs: [Int]) {\n  xs.forEach { x in\n    var v = d[\"a\"] ?? []\n    v.append(x)\n    d[\"a\"] = v\n  }\n}\n";
        assert_eq!(findings(closure).len(), 1);
        let switched = "func f(_ d: inout [String: [Int]], _ n: Int) {\n  switch n {\n  case 1:\n    var v = d[\"a\"] ?? []\n    v.append(n)\n    d[\"a\"] = v\n  default:\n    break\n  }\n}\n";
        assert_eq!(findings(switched).len(), 1);
        let conditional = "func f(_ d: inout [String: [Int]]) {\n#if DEBUG\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"a\"] = v\n#endif\n}\n";
        assert_eq!(findings(conditional).len(), 1);
        let text = "func f(_ d: inout [String: [Int]]) {\n  // var v = d[k] ?? []\n  let s = \"d[k] = (d[k] ?? []) + [x]\"\n}\n";
        assert_eq!(findings(text).len(), 0);
    }
}
