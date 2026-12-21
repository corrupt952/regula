use std::collections::HashMap;

use super::control_flow::{has_comment_between, statements};
use super::nodes::{code_slice, node_code, node_range, node_text};
use super::references::{
    PlusOverloads, Resolved, annotation, constructed_collection, declaration, declared_elsewhere, has_observers,
    local_written, plain_storage, reference, resolve,
};
use super::string_count::changed_words;
use super::strings;
use super::types::{written_nominal, written_value};
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile, TokenKind};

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
        autocorrect: Unsafe,
        description: "Change a dictionary value in place with `d[k, default: …]` instead of copying `d[k]` into a variable, mutating it and writing it back, which copies the whole value on every update",
        scan_needs: crate::module::ScanNeeds::NOMINALS.with(crate::module::ScanNeeds::PLUS_OPERANDS),
        references: &[
            "https://developer.apple.com/documentation/swift/dictionary/subscript(_:default:)",
            "https://stackoverflow.com/questions/42486686",
            "https://stackoverflow.com/questions/52637092",
        ],
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let plus = PlusOverloads::of(file);
        for block in syntax
            .of_kind(NodeKind::CodeBlock)
            .chain(syntax.of_kind(NodeKind::ClosureExpr))
            .chain(syntax.of_kind(NodeKind::SwitchCase))
            .chain(syntax.of_kind(NodeKind::IfConfigClause))
        {
            let list = statements(file, block);
            let mut last_use = LastUse::default();
            for (at, &statement) in list.iter().enumerate() {
                if let Some(found) = binding(file, statement, &list, at, &mut last_use) {
                    report(reporter, found);
                } else if let Some(found) = concatenation(file, statement, &plus) {
                    report(reporter, found);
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
                "func f(_ d: inout [String: Box]) {\n  var v = d[\"a\"] ?? []\n  v.append(1)\n  d[\"a\"] = v\n}",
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
            fixed: vec![
                (
                    "func f(_ d: inout [String: [Int]], _ k: String) {\n  var v = d[k] ?? []\n  v.append(1)\n  d[k] = v\n}\n"
                        .to_string(),
                    "func f(_ d: inout [String: [Int]], _ k: String) {\n  d[k, default: []].append(1)\n}\n".to_string(),
                ),
                (
                    "func f(_ d: inout [String: [Int]], _ k: String) {\n  var v = d[k] ?? Array()\n  v.append(1)\n  v += [2]\n  d[k] = v\n}\n"
                        .to_string(),
                    "func f(_ d: inout [String: [Int]], _ k: String) {\n  d[k, default: Array()].append(1)\n  d[k, default: Array()] += [2]\n}\n"
                        .to_string(),
                ),
                (
                    "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n  d[k] = (d[k] ?? [Int]()) + [x]\n}\n"
                        .to_string(),
                    "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n  d[k, default: [Int]()] += [x]\n}\n"
                        .to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

#[derive(Default)]
struct LastUse<'a>(Option<HashMap<&'a str, usize>>);

impl<'a> LastUse<'a> {
    fn after(&mut self, file: &'a SourceFile, list: &[usize], name: &str, index: usize) -> bool {
        let last = self.0.get_or_insert_with(|| {
            let mut last = HashMap::new();
            for (at, &statement) in list.iter().enumerate() {
                for token in node_code(file, statement) {
                    last.insert(file.token_text(token), at);
                }
            }
            last
        });
        last.get(name).is_some_and(|&at| at > index)
    }
}

struct Found {
    start: usize,
    end: usize,
    message: String,
    unless: Vec<Query>,
    fix: Vec<Edit>,
}

fn report(reporter: &mut Reporter, found: Found) {
    reporter.report_with_fix(found.start, found.end, found.message, found.fix);
    reporter.unless(declared_elsewhere("Dictionary"));
    for query in found.unless {
        reporter.unless(query);
    }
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
        || empty_construction(file, node)
}

fn empty_construction(file: &SourceFile, node: usize) -> bool {
    let syntax = &file.syntax;
    if syntax.kind(node) != NodeKind::FunctionCallExpr {
        return false;
    }
    let children = syntax.children(node);
    let Some((callee, rest)) = children.split_first() else { return false };
    let empty_arguments =
        rest.iter().all(|part| syntax.kind(part) == NodeKind::ArgumentList && syntax.children(part).iter().len() == 0);
    let named = match syntax.kind(callee) {
        NodeKind::CollectionExpr => return empty_arguments,
        NodeKind::DeclReferenceExpr => node_text(file, callee).trim(),
        _ => return false,
    };
    let name = named.split('<').next().unwrap_or(named).trim();
    empty_arguments && ["Array", "Set", "Dictionary", "ContiguousArray", "String"].contains(&name)
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[K: V]`, `Name<…>` and `String` are Swift's spellings of the standard library's value collections"
)]
fn value_semantic_value(dictionary: &str) -> bool {
    written_value(dictionary).is_some_and(|value| {
        !value.ends_with(['?', '!'])
            && (value.starts_with('[')
                || value == "String"
                || ["Array<", "Set<", "Dictionary<", "ContiguousArray<"].iter().any(|prefix| value.starts_with(prefix)))
    })
}

fn value_nominal(file: &SourceFile, base: usize) -> Option<&str> {
    local_written(file, base).and_then(written_value).and_then(written_nominal)
}

fn known_dictionary_values(file: &SourceFile, base: usize, need_value_type: bool) -> bool {
    match annotation(file, base) {
        Some(declared) => value_semantic_value(declared),
        None => constructed_collection(file, base).map_or(!need_value_type, value_semantic_value),
    }
}

const VALUE_SEMANTIC: &[&str] = &["Array", "Set", "Dictionary", "ContiguousArray", "String"];

fn receiver(file: &SourceFile, base: usize, need_value_type: bool) -> Option<Vec<Query>> {
    if reference(file, base).is_some_and(|(nominal, _)| nominal == "Dictionary") {
        return known_dictionary_values(file, base, need_value_type).then(Vec::new);
    }
    match resolve(file, base, &["Dictionary"])? {
        Resolved::Here(..) => local_written(file, base).map_or(!need_value_type, value_semantic_value).then(Vec::new),
        Resolved::Elsewhere(_, lookup) => {
            Some(vec![lookup.unless_other_than(&["Dictionary"]), lookup.values().unless_other_than(VALUE_SEMANTIC)])
        }
    }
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

fn binding<'a>(
    file: &'a SourceFile,
    statement: usize,
    list: &[usize],
    at: usize,
    last_use: &mut LastUse<'a>,
) -> Option<Found> {
    let syntax = &file.syntax;
    let following = &list[at + 1..];
    let (name, sub, source, scoped, fallback, replaced_from) = match syntax.kind(statement) {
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
                NodeKind::ForceUnwrapExpr => {
                    (name, syntax.children(value).first()?, Source::Bang, None, None, node_range(file, statement).0)
                }
                NodeKind::SequenceExpr => {
                    let [sub, operator, default] = syntax.children(value).exact()?;
                    (node_text(file, operator).trim() == "??" && literal_default(file, default)).then_some(())?;
                    (name, sub, Source::Default, None, Some(default), node_range(file, statement).0)
                }
                _ => return None,
            }
        }
        NodeKind::IfExpr | NodeKind::GuardStmt => {
            if syntax.kind(statement) == NodeKind::IfExpr {
                let has_else =
                    syntax.children(statement).into_iter().filter(|&c| syntax.kind(c) == NodeKind::CodeBlock).count()
                        > 1
                        || syntax.children(statement).into_iter().any(|c| syntax.kind(c) == NodeKind::IfExpr);
                if has_else {
                    return None;
                }
            }
            let conditions: Vec<usize> = syntax
                .children(statement)
                .into_iter()
                .filter(|&c| syntax.kind(c) == NodeKind::ConditionElement)
                .collect();
            let [condition] = conditions[..] else { return None };
            (code_slice(file, condition).first().map(|&t| file.code_text(t)) == Some("var")).then_some(())?;
            let [pattern, value] = syntax.children(condition).exact()?;
            (syntax.kind(pattern) == NodeKind::ExpressionPattern).then_some(())?;
            let scoped = if syntax.kind(statement) == NodeKind::IfExpr {
                let then = syntax.children(statement).into_iter().find(|&c| syntax.kind(c) == NodeKind::CodeBlock)?;
                Some(statements(file, then))
            } else {
                None
            };
            (node_text(file, pattern).trim(), value, Source::Optional, scoped, None, node_range(file, statement).0)
        }
        _ => return None,
    };
    let (base, key_node) = subscript(file, sub)?;
    let dictionary = node_text(file, base).trim();
    let pending = receiver(file, base, source != Source::Default)?;
    let bare = dictionary.rsplit('.').next().unwrap_or(dictionary);
    let rest = scoped.as_deref().unwrap_or(following);
    let mut written = None;
    for (offset, &next) in rest.iter().enumerate() {
        if written_back(file, next, sub, name) {
            written = Some(offset);
            break;
        }
        if !is_mutation_of(file, next, name, bare) {
            return None;
        }
    }
    let written = written?;
    let mutations = &rest[..written];
    if mutations.is_empty() || key_mutated_in(file, key_node, mutations) {
        return None;
    }
    let used_later = if scoped.is_some() {
        rest[written + 1..]
            .iter()
            .any(|&next| node_code(file, next).iter().any(|&token| file.token_text(token) == name))
    } else {
        last_use.after(file, list, name, at + 1 + written)
    };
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
    let fix = match (source, fallback) {
        (Source::Default, Some(_)) if safe_to_fix_default(file, base, mutations) => {
            default_binding_fix(file, statement, mutations, rest[written], name, &suggestion).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    Some(Found {
        start: replaced_from,
        end: node_range(file, rest[written]).1,
        message: format!(
            "Mutate `{name}` in place through `{suggestion}`; reading the value into a variable and writing it back copies the whole value on every update."
        ),
        unless: pending,
        fix,
    })
}

fn key_mutated_in(file: &SourceFile, key: usize, mutations: &[usize]) -> bool {
    let key_idents: Vec<&str> = code_slice(file, key)
        .iter()
        .filter_map(|&token| {
            matches!(file.code_token(token).kind, TokenKind::Ident | TokenKind::RawIdent)
                .then(|| file.code_text(token))
                .filter(|&text| text != "self")
        })
        .collect();
    if key_idents.is_empty() {
        return false;
    }
    let syntax = &file.syntax;
    mutations.iter().any(|&mutation| {
        if changed_words(file, node_range(file, mutation), |word, _| key_idents.contains(&word)) {
            return true;
        }
        syntax.descendants(mutation).chain([mutation]).any(|node| match syntax.kind(node) {
            NodeKind::InOutExpr => code_slice(file, node).iter().any(|&tok| key_idents.contains(&file.code_text(tok))),
            NodeKind::FunctionCallExpr => syntax
                .children(node)
                .first()
                .filter(|&callee| syntax.kind(callee) == NodeKind::MemberAccessExpr)
                .and_then(|callee| syntax.children(callee).first())
                .is_some_and(|base| {
                    code_slice(file, base).iter().any(|&tok| key_idents.contains(&file.code_text(tok)))
                }),
            _ => false,
        })
    })
}

fn safe_to_fix_default(file: &SourceFile, base: usize, mutations: &[usize]) -> bool {
    if let Some(declared) = declaration(file, base) {
        if !plain_storage(file, declared) || (mutations.len() > 1 && has_observers(file, declared)) {
            return false;
        }
    } else if mutations.len() > 1 && file.syntax.kind(base) != NodeKind::DeclReferenceExpr {
        return false;
    }
    if mutations.len() > 1 {
        let syntax = &file.syntax;
        let may_interrupt = mutations.iter().any(|&mutation| {
            syntax
                .descendants(mutation)
                .chain([mutation])
                .any(|node| matches!(syntax.kind(node), NodeKind::TryExpr | NodeKind::AwaitExpr))
        });
        if may_interrupt {
            return false;
        }
    }
    true
}

fn code_bounds(file: &SourceFile, node: usize) -> Option<(usize, usize)> {
    let tokens = code_slice(file, node);
    let (first, last) = (tokens.first()?, tokens.last()?);
    Some((file.code_token(*first).start(), file.code_token(*last).end()))
}

fn default_binding_fix(
    file: &SourceFile,
    declaration: usize,
    mutations: &[usize],
    write_back: usize,
    name: &str,
    replacement: &str,
) -> Option<Vec<Edit>> {
    let (declaration_start, _) = code_bounds(file, declaration)?;
    let (first_start, _) = code_bounds(file, *mutations.first()?)?;
    let (_, last_end) = code_bounds(file, *mutations.last()?)?;
    let (_, write_end) = code_bounds(file, write_back)?;
    (!has_comment_between(file, declaration_start, first_start) && !has_comment_between(file, last_end, write_end))
        .then_some(())?;
    let mut edits = vec![
        Edit { start: declaration_start, end: first_start, text: String::new() },
        Edit { start: last_end, end: write_end, text: String::new() },
    ];
    for &mutation in mutations {
        let token = *code_slice(file, mutation).iter().find(|&&token| file.token_text(token as usize) == name)?;
        let token = file.code_token(token);
        edits.push(Edit { start: token.start(), end: token.end(), text: replacement.to_string() });
    }
    Some(edits)
}

fn concatenation(file: &SourceFile, statement: usize, plus: &PlusOverloads<'_>) -> Option<Found> {
    let syntax = &file.syntax;
    (syntax.kind(statement) == NodeKind::SequenceExpr).then_some(())?;
    let [target, assignment, group, plus_op, operand] = syntax.children(statement).exact()?;
    (syntax.kind(assignment) == NodeKind::AssignmentExpr && node_text(file, plus_op).trim() == "+").then_some(())?;
    let (base, key) = subscript(file, target)?;
    (syntax.kind(group) == NodeKind::TupleExpr).then_some(())?;
    let [element] = syntax.children(group).exact()?;
    let inner = syntax.children(element).first()?;
    let [read, operator, default] = syntax.children(inner).exact()?;
    (node_text(file, operator).trim() == "??" && literal_default(file, default) && same_code(file, read, target))
        .then_some(())?;
    let mut pending = receiver(file, base, false)?;
    let value = value_nominal(file, base);
    (!plus.overloaded(value)).then_some(())?;
    let (start, end) = node_range(file, statement);
    let dictionary = node_text(file, base).trim();
    let subscripted =
        format!("{dictionary}[{}, default: {}]", node_text(file, key).trim(), node_text(file, default).trim());
    let fix = code_bounds(file, statement)
        .filter(|&(from, to)| !has_comment_between(file, from, to))
        .map(|(from, to)| {
            vec![Edit { start: from, end: to, text: format!("{subscripted} += {}", node_text(file, operand).trim()) }]
        })
        .unwrap_or_default();
    Some(Found {
        start,
        end,
        message: format!(
            "Append in place with `{subscripted} += …`; building a new value from `{dictionary}[…] ?? …` copies the whole value on every update."
        ),
        unless: {
            pending.push(Query::PlusOverloaded(value.map(str::to_string)));
            pending
        },
        fix,
    })
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests assert on the text of a finding and of the source they feed")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    fn findings(source: &str) -> Vec<String> {
        crate::module::settled(DictionaryDefaultSubscript, &[source])
            .remove(0)
            .iter()
            .map(|finding| finding.message.clone())
            .collect()
    }

    fn across(sources: &[&str]) -> Vec<Vec<String>> {
        crate::module::settled(DictionaryDefaultSubscript, sources)
            .into_iter()
            .map(|file| file.iter().map(|finding| finding.message.clone()).collect())
            .collect()
    }

    fn body(statements: &str) -> String {
        format!("func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {{\n{statements}\n}}\n")
    }

    fn fixed(source: &str) -> String {
        let settled = crate::module::settled(DictionaryDefaultSubscript, &[source]);
        let edits: Vec<_> = settled[0].iter().flat_map(|finding| finding.fix.iter()).collect();
        crate::engine::apply(source, &edits)
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAnEmptyConstructedDefault_Reports() {
        for (value, default, mutation) in [
            ("[Int]", "Array()", "v.append(x)"),
            ("[Int]", "[Int]()", "v.append(x)"),
            ("[Int]", "Array<Int>()", "v.append(x)"),
            ("Set<Int>", "Set<Int>()", "v.insert(x)"),
            ("Set<Int>", "Set()", "v.insert(x)"),
            ("[String: Int]", "[String: Int]()", "v[\"n\"] = x"),
            ("[String: Int]", "Dictionary()", "v[\"n\"] = x"),
            ("String", "String()", "v += \"x\""),
        ] {
            let source = format!(
                "func f(_ d: inout [String: {value}], _ k: String, _ x: Int) {{\n  var v = d[k] ?? {default}\n  {mutation}\n  d[k] = v\n}}\n"
            );
            let found = findings(&source);
            assert_eq!(found.len(), 1, "{default}");
            assert!(found[0].contains(&format!("d[k, default: {default}]")), "{found:?}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithANonEmptyOrUnknownDefault_ReportsNothing() {
        for default in [
            "makeEmpty()",
            ".empty",
            "Array.empty",
            "[Int](repeating: 0, count: 2)",
            "Array(other)",
            "Array(repeating: 0, count: 1)",
            "Array(minimumCapacity: 4)",
            "seed",
            "self.seed",
        ] {
            let source = format!(
                "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {{\n  var v = d[k] ?? {default}\n  v.append(x)\n  d[k] = v\n}}\n"
            );
            assert_eq!(findings(&source).len(), 0, "{default}");
            let concatenated = format!(
                "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {{\n  d[k] = (d[k] ?? {default}) + [x]\n}}\n"
            );
            assert_eq!(findings(&concatenated).len(), 0, "{default}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAConstructedDefaultInAConcatenation_Reports() {
        let source =
            "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n  d[k] = (d[k] ?? Array()) + [x]\n}\n";

        assert_eq!(findings(source).len(), 1);
    }

    #[test]
    fn dictionaryDefaultSubscript_WithEachDefaultForm_FixesToTheDefaultSubscript() {
        let head = "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n";
        for default in ["[]", "Array()", "[Int]()"] {
            let source = format!("{head}  var v = d[k] ?? {default}\n  v.append(x)\n  v += [2]\n  d[k] = v\n}}\n");
            assert_eq!(
                fixed(&source),
                format!("{head}  d[k, default: {default}].append(x)\n  d[k, default: {default}] += [2]\n}}\n"),
                "{default}"
            );
            let concatenated = format!("{head}  d[k] = (d[k] ?? {default}) + [x]\n}}\n");
            assert_eq!(fixed(&concatenated), format!("{head}  d[k, default: {default}] += [x]\n}}\n"), "{default}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithACommentInTheRewrittenRange_KeepsTheSource() {
        let head = "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n";
        for source in [
            format!("{head}  var v = d[k] ?? [] // seed\n  v.append(x)\n  d[k] = v\n}}\n"),
            format!("{head}  var v = d[k] ?? []\n  v.append(x) // grow\n  d[k] = v\n}}\n"),
            format!("{head}  var v = d[k] ?? []\n  v.append(x)\n  // store\n  d[k] = v\n}}\n"),
            format!("{head}  d[k] = (d[k] ?? []) /* more */ + [x]\n}}\n"),
        ] {
            assert_eq!(findings(&source).len(), 1, "{source}");
            assert_eq!(fixed(&source), source);
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAForceUnwrapOrOptionalBinding_OffersNoFix() {
        let head = "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n";
        for source in [
            format!("{head}  var v = d[k]!\n  v.append(x)\n  d[k] = v\n}}\n"),
            format!("{head}  if var v = d[k] {{\n    v.append(x)\n    d[k] = v\n  }}\n}}\n"),
        ] {
            assert_eq!(findings(&source).len(), 1);
            assert_eq!(fixed(&source), source);
        }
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
                let reported = findings(&format!("{header} {{\n{shape}\n}}\n")).len();
                assert_eq!(reported, 0, "{header} {shape}");
            }
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAConstructedDictionaryOfValues_ReportsEachBangShape() {
        for (declaration, expected) in [
            ("var d = [String: [Int]]()", 1),
            ("var d = [String: String]()", 1),
            ("var d = Dictionary<String, [Int]>()", 1),
            ("var d = Dictionary<String, Set<Int>>()", 1),
            ("var d = Dictionary<String, String>()", 1),
            ("var d = Dictionary<String, Box>()", 0),
            ("var d = Dictionary<String, [Int]?>()", 0),
            ("var d = Dictionary<String, Int>()", 0),
            ("var d = [String: Box]()", 0),
            ("var d = [String: [Int]?]()", 0),
            ("var d = [String: Int]()", 0),
        ] {
            for shape in [
                "  var v = d[k]!\n  v.append(1)\n  d[k] = v",
                "  if var v = d[k] {\n    v.append(1)\n    d[k] = v\n  }",
            ] {
                let source = format!("func f(_ k: String) {{\n  {declaration}\n{shape}\n}}\n");

                assert_eq!(findings(&source).len(), expected, "{declaration} {shape}");
            }
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAConstructedDictionaryReassigned_ReportsExactMessage() {
        let source =
            "func f(_ k: String) {\n  var d = [String: [Int]]()\n  var v = d[k]!\n  v.append(1)\n  d[k] = v\n}\n";

        assert_eq!(
            findings(source),
            [
                "Mutate `v` in place through `d[k]!`; reading the value into a variable and writing it back copies the whole value on every update."
            ]
        );
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAnInferredDictionary_ReportsTheLiteralDefault() {
        for declaration in [
            "var d = [String: [Int]]()",
            "var d: [String: [Int]] = [:]",
            "var d: Dictionary<String, [Int]> = [:]",
            "var d: [String: Set<Int>] = [:]",
            "var d: [String: [String: Int]] = [:]",
            "var d: [String: String] = [:]",
            "var d: [String: ContiguousArray<Int>] = [:]",
        ] {
            let default = if declaration.contains("String] =") { "\"\"" } else { "[]" };
            let source = format!(
                "func f(_ k: String) {{\n  {declaration}\n  var v = d[k] ?? {default}\n  v += x\n  d[k] = v\n}}\n"
            );
            assert_eq!(findings(&source).len(), 1, "{declaration}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAnotherDictionaryType_ReportsNothing() {
        for declaration in [
            "var d: [String: Box] = [:]",
            "var d: [String: Int] = [:]",
            "var d: [String: [Int]?] = [:]",
            "var d: [String: (Int, Int)] = [:]",
            "var d: Dictionary<String, Box> = [:]",
            "var d: NSMutableDictionary = [:]",
            "var d: OrderedDictionary<String, [Int]> = [:]",
            "var d = make()",
        ] {
            let source = format!(
                "func f(_ k: String) {{\n  {declaration}\n  var v = d[k] ?? []\n  v.append(1)\n  d[k] = v\n  d[k] = (d[k] ?? []) + [1]\n}}\n"
            );
            assert_eq!(findings(&source).len(), 0, "{declaration}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithEachForm_ReportsTheStatementsWithExactRange() {
        let source = body("  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v\n  d[k] = (d[k] ?? []) + [x]");
        let file = SourceFile::parse("A.swift", source.clone());
        let mut reporter = Reporter::new(DictionaryDefaultSubscript.id(), Severity::Warning);
        DictionaryDefaultSubscript.check(&file, &Options::default(), &mut reporter).unwrap();
        let slices: Vec<&str> = reporter.findings.iter().map(|finding| &source[finding.start..finding.end]).collect();
        assert_eq!(slices, ["var v = d[k] ?? []\n  v.append(x)\n  d[k] = v", "d[k] = (d[k] ?? []) + [x]"]);
        assert_eq!(
            reporter.findings[0].message,
            "Mutate `v` in place through `d[k, default: []]`; reading the value into a variable and writing it back copies the whole value on every update."
        );
        assert_eq!(
            reporter.findings[1].message,
            "Append in place with `d[k, default: []] += …`; building a new value from `d[…] ?? …` copies the whole value on every update."
        );
        assert!(reporter.findings.iter().all(|finding| !finding.fix.is_empty()));
    }

    #[test]
    fn dictionaryDefaultSubscript_WithRepeatedNamesAndKeys_FollowsEachBlock() {
        let two = body(
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v\n  var w = d[\"b\"] ?? []\n  w.append(x)\n  d[\"b\"] = w",
        );
        assert_eq!(findings(&two).len(), 2);
        let reuse = body(
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v\n  use(v)\n  var w = d[k] ?? []\n  w.append(x)\n  d[k] = w",
        );
        assert_eq!(findings(&reuse).len(), 1);
        let scoped =
            body("  if x > 0 {\n    var v = d[k] ?? []\n    v.append(x)\n    d[k] = v\n  }\n  var v = 1\n  use(v)");
        assert_eq!(findings(&scoped).len(), 1);
        let member_key = body("  var v = d[k.name] ?? []\n  v.append(x)\n  d[k.name] = v");
        assert_eq!(findings(&member_key).len(), 1);
        let integer_key =
            "func f(_ d: inout [Int: [Int]], _ k: Int) {\n  var v = d[k + 1] ?? []\n  v.append(1)\n  d[k + 1] = v\n}\n";
        assert_eq!(findings(integer_key).len(), 1);
        let key_changed = body("  var v = d[k] ?? []\n  v.append(x)\n  d[k + \"\"] = v");
        assert_eq!(findings(&key_changed).len(), 0);
    }

    #[test]
    fn dictionaryDefaultSubscript_WithOtherStatementsBetween_ReportsNothing() {
        for statements in [
            "  var v = d[k] ?? []\n  v.append(x)\n  print(x)\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  d.removeAll()\n  d[k] = v",
            "  var v = d[k] ?? []\n  if x > 0 { v.append(x) }\n  d[k] = v",
            "  var v = d[k] ?? []\n  for y in 0..<x { v.append(y) }\n  d[k] = v",
            "  var v = d[k] ?? []\n  let n = v.count\n  v.append(n)\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.append(contentsOf: v)\n  d[k] = v",
            "  var v = d[k] ?? [x]\n  v.append(x)\n  d[k] = v\n  v = []",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v.sorted()",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v\n  d[k]?.append(1)\n  use(v)",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = nil",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k, default: []] = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  d.updateValue(v, forKey: k)",
            "  var v = d[k] ?? other\n  v.append(x)\n  d[k] = v",
            "  var v = d[k] ?? make()\n  v.append(x)\n  d[k] = v",
            "  var v = (d[k] ?? [])\n  v.append(x)\n  d[k] = v",
            "  var v: [Int] = d[k] ?? []\n  v.append(x)\n  d[k] = v",
            "  var (v, w) = (d[k] ?? [], 1)\n  v.append(x)\n  d[k] = v",
            "  var v = d[k] ?? [], w = d[k] ?? []\n  v.append(x)\n  d[k] = v",
            "  let v = d[k]!\n  d[k] = v",
            "  var v = try d[k] ?? []\n  v.append(x)\n  d[k] = v",
            "  var v = await d[k] ?? []\n  v.append(x)\n  d[k] = v",
            "  var v = d[k]?.first ?? 0\n  v += 1\n  d[k] = [v]",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k]! = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  self.d[k] = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  other[k] = v",
            "  var v = d[k] ?? []\n  v.append { 1 }\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.sort { $0 > $1 }\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.map { $0 }\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.first?.append(x)\n  d[k] = v",
            "  var v = d[k] ?? []\n  v.append(x)\n  d[k] = v + []",
        ] {
            assert_eq!(findings(&body(statements)).len(), 0, "{statements}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAGuardOrIf_FollowsTheScope() {
        for statements in [
            "  guard var v = d[k] else { return }\n  v.append(x)\n  d[k] = v\n  use(v)",
            "  guard var v = d[k], x > 0 else { return }\n  v.append(x)\n  d[k] = v",
            "  if var v = d[k], x > 0 {\n    v.append(x)\n    d[k] = v\n  }",
            "  if var v = d[k] {\n    v.append(x)\n    d[k] = v\n    use(v)\n  }",
            "  if let v = d[k] {\n    var w = v\n    w.append(x)\n    d[k] = w\n  }",
            "  if var v = d[k] {\n    use(v)\n  } else {\n    d[k] = [x]\n  }",
            "  if var v = d[k] {\n    v.append(x)\n    d[k] = v\n  } else {\n    fallback()\n  }",
            "  if var v = d[k] {\n    v.append(x)\n    d[k] = v\n  } else {\n    d[k] = [x]\n  }",
            "  if var v = d[k] {\n    v.append(x)\n    d[k] = v\n  } else if x > 0 {\n    fallback()\n  }",
            "  while var v = d[k] {\n    v.append(x)\n    d[k] = v\n  }",
        ] {
            assert_eq!(findings(&body(statements)).len(), 0, "{statements}");
        }
        let nested = "  if x > 0 {\n    guard var v = d[k] else { return }\n    v.append(x)\n    d[k] = v\n  }";
        assert_eq!(findings(&body(nested)).len(), 1);
    }

    #[test]
    fn dictionaryDefaultSubscript_WithConcatenationShapes_ReportsOnlyTheLiteralDefaults() {
        for (statement, expected) in [
            ("d[k] = (d[k] ?? []) + [x]", 1),
            ("d[k] = (d[k] ?? []) + y", 1),
            ("d[k] = (d[k] ?? [x]) + [x]", 1),
            ("d[\"a\"] = (d[\"a\"] ?? []) + [x]", 1),
            ("self.d[k] = (self.d[k] ?? []) + [x]", 0),
            ("d[k] = (d[k] ?? []) + [x] + [x]", 0),
            ("d[k] = [x] + (d[k] ?? [])", 0),
            ("d[k] = (d[k] ?? []) - [x]", 0),
            ("d[k] = (d[k] ?? []) + [x]", 1),
            ("d[k] = (d[k] ?? [])", 0),
            ("d[k] = d[k] ?? []", 0),
            ("d[k] = (d[k] ?? other) + [x]", 0),
            ("d[k] = (d[k] ?? make()) + [x]", 0),
            ("d[k] = (e[k] ?? []) + [x]", 0),
            ("d[k] = (d[k + \"s\"] ?? []) + [x]", 0),
            ("d[key()] = (d[key()] ?? []) + [x]", 0),
            ("d[k] = (d[k]! ) + [x]", 0),
            ("d[k] += (d[k] ?? []) + [x]", 0),
            ("let s = \"d[k] = (d[k] ?? []) + [x]\"", 0),
        ] {
            assert_eq!(findings(&body(&format!("  {statement}"))).len(), expected, "{statement}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAPlusOverload_FollowsTheValueType() {
        let shape = "func f(_ d: inout [String: [Int]], _ k: String, _ x: Int) {\n  d[k] = (d[k] ?? []) + [x]\n}\n";
        for (operator, expected) in [
            ("func + (lhs: [Int], rhs: [Int]) -> [Int] { lhs }\n", 0),
            ("extension Array {\n  static func + (lhs: Self, rhs: Self) -> Self { lhs }\n}\n", 0),
            ("func + <T>(lhs: T, rhs: T) -> T { lhs }\n", 0),
            ("struct Path {\n  static func + (a: Path, b: Path) -> Path { a }\n}\n", 1),
            ("func + (lhs: String, rhs: Int) -> String { lhs }\n", 1),
        ] {
            assert_eq!(findings(&format!("{operator}{shape}")).len(), expected, "{operator}");
            let found = crate::module::settled(DictionaryDefaultSubscript, &[shape, operator]);
            assert_eq!(found[0].len(), expected, "another file: {operator}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithManyBindingsInOneBlock_StaysFast() {
        use std::fmt::Write;
        let mut statements = String::new();
        for i in 0..5000 {
            let _ = writeln!(statements, "  var v{i} = d[k] ?? []\n  v{i}.append(x)\n  d[k] = v{i}");
        }
        let file = SourceFile::parse("A.swift", body(&statements));
        let started = std::time::Instant::now();
        let mut reporter = Reporter::new(DictionaryDefaultSubscript.id(), Severity::Warning);
        DictionaryDefaultSubscript.check(&file, &Options::default(), &mut reporter).unwrap();
        assert_eq!(reporter.findings.len(), 5000);
        assert!(started.elapsed() < std::time::Duration::from_secs(6), "took {:?}", started.elapsed());

        let mut unmatched = String::new();
        for i in 0..5000 {
            let _ = writeln!(unmatched, "  var u{i} = d[k] ?? []\n  other(u{i})");
        }
        let file = SourceFile::parse("B.swift", body(&unmatched));
        let started = std::time::Instant::now();
        let mut reporter = Reporter::new(DictionaryDefaultSubscript.id(), Severity::Warning);
        DictionaryDefaultSubscript.check(&file, &Options::default(), &mut reporter).unwrap();
        assert!(reporter.findings.is_empty());
        assert!(started.elapsed() < std::time::Duration::from_secs(6), "took {:?}", started.elapsed());
    }

    #[test]
    fn dictionaryDefaultSubscript_WithSwiftConstructs_ReportsOnlyTheMatchingBlock() {
        let result_builder = "struct V: View {\n  var body: some View {\n    Text(\"a\")\n  }\n  func add(_ d: inout [String: [Int]]) {\n    var v = d[\"a\"] ?? []\n    v.append(1)\n    d[\"a\"] = v\n  }\n}\n";
        assert_eq!(findings(result_builder).len(), 1);
        let actor = "actor A {\n  var groups: [String: [Int]] = [:]\n  func add(_ k: String, _ x: Int) {\n    var v = groups[k] ?? []\n    v.append(x)\n    groups[k] = v\n  }\n}\n";
        assert_eq!(findings(actor).len(), 1);
        let other_member = "struct A {\n  var groups: [String: [Int]] = [:]\n  func add(_ other: A, _ k: String) {\n    var v = other.groups[k] ?? []\n    v.append(1)\n    other.groups[k] = v\n  }\n}\n";
        assert_eq!(findings(other_member).len(), 1);
        let shadowed = "struct A {\n  var groups: [String: [Int]] = [:]\n  mutating func add(_ k: String) {\n    var groups: [String: Int] = [:]\n    var v = groups[k] ?? []\n    v.append(1)\n    groups[k] = v\n  }\n}\n";
        assert_eq!(findings(shadowed).len(), 0);
        let user_type = "struct Dictionary {}\nfunc f(_ d: inout Dictionary, _ k: String) {\n  var v = d[k] ?? []\n  v.append(1)\n  d[k] = v\n}\n";
        assert_eq!(findings(user_type).len(), 0);
        let test_case = "final class T: XCTestCase {\n  func testGroups() {\n    var d: [String: [Int]] = [:]\n    var v = d[\"a\"] ?? []\n    v.append(1)\n    d[\"a\"] = v\n    XCTAssertEqual(d[\"a\"], [1])\n  }\n}\n";
        assert_eq!(findings(test_case).len(), 1);
        let nested_function = "func f(_ d: inout [String: [Int]]) {\n  func add(_ k: String) {\n    var v = d[k] ?? []\n    v.append(1)\n    d[k] = v\n  }\n}\n";
        assert_eq!(findings(nested_function).len(), 1);
    }

    #[test]
    fn dictionaryDefaultSubscript_WithTheNonCopyingForms_ReportsNothing() {
        for statements in [
            "  d[k]!.append(x)",
            "  d[k]?.append(x)",
            "  d[k, default: []].append(x)",
            "  d[k, default: []] += [x]",
            "  d[k, default: []][0] = x",
            "  d[k]?[0] = x",
            "  d[k] = [x]",
            "  d[k] = nil",
            "  if d[k] == nil { d[k] = [x] } else { d[k]!.append(x) }",
            "  let v = d[k] ?? []\n  use(v)",
        ] {
            assert_eq!(findings(&body(statements)).len(), 0, "{statements}");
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

    fn bang(table: &str, update: &str) -> String {
        format!("    var v = {table}[k]!\n    {update}\n    {table}[k] = v\n")
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAPropertyDeclaredInAnotherFile_Reports() {
        let declaration = "final class Index {\n  var groups: [String: [Int]] = [:]\n  var sizes: [String: Int] = [:]\n  var boxes: [String: Box] = [:]\n  var names: [String] = []\n}\n";
        let users = format!(
            "extension Index {{\n  func add(_ k: String) {{\n{}  }}\n  func size(_ k: String) {{\n{}  }}\n  func box(_ k: String) {{\n{}  }}\n  func name(_ k: String) {{\n{}  }}\n}}\n",
            bang("groups", "v.append(1)"),
            bang("sizes", "v += 1"),
            bang("boxes", "v.items.append(1)"),
            bang("names", "v.append(\"x\")"),
        );

        let found = across(&[declaration, &users]);

        assert_eq!(found[1].len(), 1, "{found:?}");
    }

    #[test]
    fn dictionaryDefaultSubscript_WithACallResultDeclaredInAnotherFile_Reports() {
        let declaration = "func makeGroups() -> [String: [Int]] { [:] }\nfunc makeSizes() -> [String: Int] { [:] }\nfunc makeNames() -> [String] { [] }\nfinal class Index {\n  func table() -> [String: [Int]] { [:] }\n  func counts() -> [String: Int] { [:] }\n}\n";
        for (call, update, expected) in [
            ("makeGroups()", "v.append(1)", 1),
            ("makeSizes()", "v += 1", 0),
            ("makeNames()", "v.append(1)", 0),
            ("self.table()", "v.append(1)", 1),
            ("self.counts()", "v += 1", 0),
            ("table()", "v.append(1)", 1),
        ] {
            let users = format!(
                "extension Index {{\n  func run(_ k: String) {{\n    var g = {call}\n{}  }}\n}}\n",
                bang("g", update)
            );

            let found = across(&[declaration, &users]);

            assert_eq!(found[1].len(), expected, "{call} {found:?}");
        }
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAChainOfPropertiesAcrossFiles_Reports() {
        let declaration = "final class State {\n  var groups: [String: [Int]] = [:]\n  var sizes: [String: Int] = [:]\n}\nfinal class Index {\n  var state = State()\n}\n";
        let users = format!(
            "extension Index {{\n  func add(_ k: String) {{\n{}  }}\n  func size(_ k: String) {{\n{}  }}\n}}\n",
            bang("self.state.groups", "v.append(1)"),
            bang("self.state.sizes", "v += 1"),
        );

        let found = across(&[declaration, &users]);

        assert_eq!(found[1].len(), 1, "{found:?}");
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAConstructedDefaultAndAClassValue_ReportsOnlyTheValueTypedOnes() {
        let declaration = "final class Box: ExpressibleByArrayLiteral {\n  init(arrayLiteral elements: Int...) {}\n  func append(_ x: Int) {}\n}\nfinal class Index {\n  var boxes: [String: Box] = [:]\n  var groups: [String: [Int]] = [:]\n}\n";
        let users = "extension Index {\n  func box(_ k: String) {\n    var v = boxes[k] ?? []\n    v.append(1)\n    boxes[k] = v\n  }\n  func group(_ k: String) {\n    var v = groups[k] ?? []\n    v.append(1)\n    groups[k] = v\n  }\n}\n";

        let found = across(&[declaration, users]);

        assert_eq!(found[1].len(), 1, "{found:?}");
        let closures = "func f(_ items: [Int], _ k: String) {\n  items.forEach { (d: inout [String: Box]) in\n    var v = d[k] ?? []\n    v.append(1)\n    d[k] = v\n  }\n  items.forEach { (d: inout [String: [Int]]) in\n    var v = d[k] ?? []\n    v.append(1)\n    d[k] = v\n  }\n  items.forEach { (d: inout [String: Box]) in\n    d[k] = (d[k] ?? []) + [1]\n  }\n}\n";
        assert_eq!(findings(closures).len(), 1);
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAClosureParameter_Reports() {
        let source = "func f(_ items: [Int], _ k: String) {\n  items.forEach { (d: inout [String: [Int]]) in\n    var v = d[k]!\n    v.append(1)\n    d[k] = v\n  }\n  items.forEach { (d: inout [String: Int]) in\n    var v = d[k]!\n    v += 1\n    d[k] = v\n  }\n  _ = items.reduce(into: [String: [Int]]()) { table, _ in\n    var v = table[k]!\n    v.append(1)\n    table[k] = v\n  }\n  _ = items.reduce(into: [String: Int]()) { table, _ in\n    var v = table[k]!\n    v += 1\n    table[k] = v\n  }\n}\n";

        assert_eq!(findings(source).len(), 2);
    }

    #[test]
    fn dictionaryDefaultSubscript_WithAnInheritedMemberDeclaredInAnotherFile_Reports() {
        let declaration = "class Base {\n  var groups: [String: [Int]] = [:]\n  var sizes: [String: Int] = [:]\n}\nprotocol Tabular {}\nextension Tabular {\n  var table: [String: [Int]] { [:] }\n}\n";
        let users = format!(
            "final class Child: Base {{\n  func add(_ k: String) {{\n{}  }}\n  func size(_ k: String) {{\n{}  }}\n}}\n",
            bang("groups", "v.append(1)"),
            bang("sizes", "v += 1"),
        );

        let found = across(&[declaration, &users]);

        assert_eq!(found[1].len(), 1, "{found:?}");
    }

    #[test]
    fn dictionaryDefaultSubscript_WithShorthandClosureParameters_FollowsTheSeedAndTheElement() {
        let source = "func f(_ items: [Int], _ k: String, _ tables: [[String: [Int]]], _ sizes: [[String: Int]]) {\n  _ = items.reduce(into: [String: [Int]]()) {\n    var v = $0[k]!\n    v.append(1)\n    $0[k] = v\n  }\n  _ = items.reduce(into: [String: Int]()) {\n    var v = $0[k]!\n    v += 1\n    $0[k] = v\n  }\n  tables.forEach {\n    var v = $0[k]!\n    v.append(1)\n    $0[k] = v\n  }\n  sizes.forEach {\n    var v = $0[k]!\n    v += 1\n    $0[k] = v\n  }\n}\n";

        assert_eq!(findings(source).len(), 2);
    }

    #[test]
    fn dictionaryDefaultSubscript_WithShorthandElementsDeclaredInAnotherFile_Reports() {
        let declaration = "final class Board {\n  var tables: [[String: [Int]]] = []\n  var sizes: [[String: Int]] = []\n}\nfunc makeTables() -> [[String: [Int]]] { [] }\n";
        let users = "extension Board {\n  func run(_ k: String) {\n    tables.forEach {\n      var v = $0[k]!\n      v.append(1)\n      $0[k] = v\n    }\n    sizes.forEach {\n      var v = $0[k]!\n      v += 1\n      $0[k] = v\n    }\n    makeTables().forEach {\n      var v = $0[k]!\n      v.append(1)\n      $0[k] = v\n    }\n  }\n}\n";

        let found = across(&[declaration, users]);

        assert_eq!(found[1].len(), 2, "{found:?}");
    }

    #[test]
    fn dictionaryDefaultSubscript_WithObserversOrWrappers_DropsTheFix() {
        let did_set_multi = "final class Store {\n  var count = 0\n  var groups: [String: [Int]] = [:] {\n    didSet { count += 1 }\n  }\n  func add(_ k: String) {\n    var v = groups[k] ?? []\n    v.append(1)\n    v.append(2)\n    groups[k] = v\n  }\n}\n";
        let will_set_multi = "final class Store {\n  var groups: [String: [Int]] = [:] {\n    willSet { print(newValue.count) }\n  }\n  func add(_ k: String) {\n    var v = groups[k] ?? []\n    v.append(1)\n    v.append(2)\n    groups[k] = v\n  }\n}\n";
        let did_set_named = "final class Store {\n  var groups: [String: [Int]] = [:] {\n    didSet(prev) { print(prev.count) }\n  }\n  func add(_ k: String) {\n    var v = groups[k] ?? []\n    v.append(1)\n    groups[k] = v\n  }\n}\n";
        let published = "final class Store {\n  @Published var groups: [String: [Int]] = [:]\n  func add(_ k: String) {\n    var v = groups[k] ?? []\n    v.append(1)\n    v.append(2)\n    groups[k] = v\n  }\n}\n";
        let computed = "final class Store {\n  private var backing: [String: [Int]] = [:]\n  var groups: [String: [Int]] {\n    get { backing }\n    set { backing = newValue }\n  }\n  func add(_ k: String) {\n    var v = groups[k] ?? []\n    v.append(1)\n    v.append(2)\n    groups[k] = v\n  }\n}\n";
        let throwing_multi = "func f(_ d: inout [String: [Int]], _ k: String) throws {\n  var v = d[k] ?? []\n  v.append(1)\n  v.append(try next())\n  d[k] = v\n}\n";

        for source in [did_set_multi, will_set_multi, did_set_named, published, computed, throwing_multi] {
            assert_eq!(findings(source).len(), 1, "{source}");
            assert_eq!(fixed(source), source, "{source}");
        }

        let plain_multi = "final class Store {\n  var groups: [String: [Int]] = [:]\n  func add(_ k: String) {\n    var v = groups[k] ?? []\n    v.append(1)\n    v.append(2)\n    groups[k] = v\n  }\n}\n";
        assert_eq!(
            fixed(plain_multi),
            "final class Store {\n  var groups: [String: [Int]] = [:]\n  func add(_ k: String) {\n    groups[k, default: []].append(1)\n    groups[k, default: []].append(2)\n  }\n}\n"
        );
    }

    #[test]
    fn dictionaryDefaultSubscript_WithKeyMutatedInsideMutations_ReportsNothing() {
        let single_inout = "func f(_ d: inout [Int: [Int]], _ k: inout Int) {\n  var v = d[k] ?? []\n  v.append(nextKey(&k))\n  d[k] = v\n}\n";
        let multi_inout = "func f(_ d: inout [Int: [Int]], _ k: inout Int) {\n  var v = d[k] ?? []\n  v.append(nextKey(&k))\n  v.append(2)\n  d[k] = v\n}\n";
        let method_on_key = "func f(_ d: inout [Key: [Int]], _ k: inout Key) {\n  var v = d[k] ?? []\n  v.append(k.next())\n  v.append(2)\n  d[k] = v\n}\n";
        for source in [single_inout, multi_inout, method_on_key] {
            assert_eq!(findings(source).len(), 0, "{source}");
            assert_eq!(fixed(source), source, "{source}");
        }

        let read_only_key = "func f(_ d: inout [Int: [Int]], _ k: Int) {\n  var v = d[k] ?? []\n  v.append(k)\n  v.append(2)\n  d[k] = v\n}\n";
        assert_eq!(findings(read_only_key).len(), 1);
        assert_eq!(
            fixed(read_only_key),
            "func f(_ d: inout [Int: [Int]], _ k: Int) {\n  d[k, default: []].append(k)\n  d[k, default: []].append(2)\n}\n"
        );
    }
}
