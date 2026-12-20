use std::cell::OnceCell;
use std::collections::HashSet;

use super::nodes::{bare, closure_parameters, generic_shadows, node_code, node_range, node_text};
use super::types::Types;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};

enum Origin<'a> {
    Parameter(usize),
    Declared(usize, &'a str),
}

pub(super) fn reference(file: &SourceFile, node: usize) -> Option<(&str, usize)> {
    let (origin, declared_at) = origin(file, node)?;
    let nominal = match origin {
        Origin::Parameter(parameter) => file.types().nominal(node).or_else(|| inout_nominal(file, parameter))?,
        Origin::Declared(declared, name) => declared_type(file, declared, name)?,
    };
    (!declares_type(file, nominal) && !generic_shadows(file, node, nominal)).then_some((nominal, declared_at))
}

pub(super) enum Resolved<'a> {
    Here(&'a str, usize),
    Elsewhere(usize, Lookup),
}

pub(super) enum Lookup {
    Member(String, Vec<String>),
    Call { name: String, function: bool, owner: Option<String>, suffix: String },
}

impl Lookup {
    pub(super) fn elements(self) -> Self {
        self.suffixed(super::types::ELEMENT)
    }

    pub(super) fn values(self) -> Self {
        self.suffixed(super::types::VALUE)
    }

    fn suffixed(self, more: &str) -> Self {
        match self {
            Self::Member(owner, mut steps) => {
                if let Some(last) = steps.last_mut() {
                    last.push_str(more);
                }
                Self::Member(owner, steps)
            }
            Self::Call { name, function, owner, mut suffix } => {
                suffix.push_str(more);
                Self::Call { name, function, owner, suffix }
            }
        }
    }

    pub(super) fn unless_other_than(&self, wanted: &[&str]) -> crate::module::Query {
        use crate::module::Query;
        let wanted: Vec<String> = wanted.iter().map(|name| (*name).to_string()).collect();
        let resolved = match self {
            Self::Member(owner, steps) => Query::MemberNominal(owner.clone(), steps.clone(), wanted),
            Self::Call { name, function, owner, suffix } => {
                let function = function.then(|| Query::ReturnNominal(format!("{name}{suffix}"), wanted.clone()));
                let method = owner.as_ref().map(|owner| {
                    Query::MemberNominal(owner.clone(), vec![format!("{name}(){suffix}")], wanted.clone())
                });
                match (function, method) {
                    (Some(function), Some(method)) => Query::Either(Box::new(function), Box::new(method)),
                    (Some(query), None) | (None, Some(query)) => query,
                    (None, None) => Query::MemberNominal(String::new(), Vec::new(), wanted),
                }
            }
        };
        Query::Not(Box::new(resolved))
    }
}

pub(super) fn declared_elsewhere_any(names: &[&str]) -> crate::module::Query {
    names
        .iter()
        .map(|name| declared_elsewhere(name))
        .reduce(|first, second| crate::module::Query::Either(Box::new(first), Box::new(second)))
        .unwrap_or_else(|| declared_elsewhere(""))
}

pub(crate) fn property_nominal<'a>(file: &'a SourceFile, index: usize, name: &str) -> Option<&'a str> {
    file.types().declared_nominal(index, bare(name))
}

pub(crate) fn property_written<'a>(file: &'a SourceFile, index: usize, name: &str) -> Option<&'a str> {
    let name = bare(name);
    let bound = Types::bound_named(file, index, name)?;
    let written = match bound.annotation {
        Some(annotation) => annotation,
        None => constructor(file, index, name)?,
    };
    Some(node_text(file, written).trim())
}

pub(super) fn resolve<'a>(file: &'a SourceFile, node: usize, wanted: &[&str]) -> Option<Resolved<'a>> {
    resolve_named(file, node, wanted)
        .filter(|found| !matches!(found, Resolved::Here(nominal, _) if generic_shadows(file, node, nominal)))
}

fn resolve_named<'a>(file: &'a SourceFile, node: usize, wanted: &[&str]) -> Option<Resolved<'a>> {
    match reference(file, node) {
        Some((nominal, declared_at)) if wanted.contains(&nominal) => Some(Resolved::Here(nominal, declared_at)),
        Some((_, declared_at)) => call_lookup(file, node).map(|lookup| Resolved::Elsewhere(declared_at, lookup)),
        None => call_lookup(file, node)
            .zip(origin(file, node))
            .map(|(lookup, (_, declared_at))| Resolved::Elsewhere(declared_at, lookup))
            .or_else(|| {
                elsewhere(file, node).filter(|found| match found {
                    Resolved::Here(nominal, _) => wanted.contains(nominal),
                    Resolved::Elsewhere(..) => true,
                })
            }),
    }
}

fn call_lookup(file: &SourceFile, node: usize) -> Option<Lookup> {
    let Origin::Declared(declared, name) = origin(file, node)?.0 else { return None };
    let bound = Types::bound_named(file, declared, name)?;
    let call = bound.value.filter(|_| bound.annotation.is_none())?;
    lookup_of_call(file, call, node_range(file, node).0)
}

fn lookup_of_call(file: &SourceFile, call: usize, at: usize) -> Option<Lookup> {
    let syntax = &file.syntax;
    (syntax.kind(call) == NodeKind::FunctionCallExpr).then_some(())?;
    let callee = syntax.children(call).first()?;
    let owner = owner_path(file, at);
    match syntax.kind(callee) {
        NodeKind::DeclReferenceExpr if generic_name(file, callee).is_none() => Some(Lookup::Call {
            name: bare(node_text(file, callee).trim()).to_string(),
            function: true,
            owner,
            suffix: String::new(),
        }),
        NodeKind::MemberAccessExpr => {
            let base = syntax.children(callee).first()?;
            let on_self = syntax.kind(base) == NodeKind::DeclReferenceExpr && node_text(file, base).trim() == "self";
            let name = node_text(file, callee).rsplit('.').next()?.trim();
            (on_self && owner.is_some()).then(|| Lookup::Call {
                name: bare(name).to_string(),
                function: false,
                owner,
                suffix: String::new(),
            })
        }
        _ => None,
    }
}

fn elsewhere(file: &SourceFile, node: usize) -> Option<Resolved<'_>> {
    let syntax = &file.syntax;
    let at = node_range(file, node).0;
    let bindings = file.bindings();
    match syntax.kind(node) {
        NodeKind::DeclReferenceExpr => {
            let written = node_text(file, node).trim();
            #[expect(clippy::disallowed_methods, reason = "`$0`, `$1` are Swift's shorthand closure parameters")]
            let shorthand_position = written.strip_prefix('$').and_then(|digits| digits.parse::<usize>().ok());
            if let Some(position) = shorthand_position {
                return shorthand(file, node, position);
            }
            let name = bare(written);
            if bindings.parameter_of(name, at).is_some() || bindings.declared_by(name, at).is_some() {
                return None;
            }
            if bindings.hides(name, at) {
                return closure_parameter(file, node, name);
            }
            let owner = owner_path(file, at)?;
            Some(Resolved::Elsewhere(0, Lookup::Member(owner, vec![name.to_string()])))
        }
        NodeKind::MemberAccessExpr => {
            let mut base = node;
            while syntax.kind(base) == NodeKind::MemberAccessExpr {
                base = syntax.children(base).first()?;
            }
            (syntax.kind(base) == NodeKind::DeclReferenceExpr).then_some(())?;
            let base_text = node_text(file, base).trim();
            let steps: Vec<String> = file.text[node_range(file, base).1..node_range(file, node).1]
                .split('.')
                .skip(1)
                .map(|step| bare(step.trim()).to_string())
                .collect();
            let plain = |step: &String| !step.is_empty() && step.chars().all(|c| c.is_alphanumeric() || c == '_');
            if steps.is_empty() || !steps.iter().all(plain) {
                return None;
            }
            let owner =
                if base_text == "self" { owner_path(file, at)? } else { file.types().nominal(base)?.to_string() };
            let declared_at = origin(file, base).map_or(0, |(_, declared_at)| declared_at);
            Some(Resolved::Elsewhere(declared_at, Lookup::Member(owner, steps)))
        }
        _ => None,
    }
}

fn find_closure_parameter(file: &SourceFile, node: usize, name: &str) -> Option<(usize, usize, Vec<usize>, usize)> {
    let syntax = &file.syntax;
    syntax.ancestors(node).find_map(|ancestor| {
        (syntax.kind(ancestor) == NodeKind::ClosureExpr).then_some(())?;
        let clause = syntax.of_kind_within(NodeKind::ClosureParameterClause, ancestor).find(|&clause| {
            syntax.ancestors(clause).find(|&outer| syntax.kind(outer) == NodeKind::ClosureExpr) == Some(ancestor)
        })?;
        let names = closure_parameters(file, clause);
        let position = names.iter().position(|&token| bare(file.token_text(token)) == name)?;
        Some((ancestor, clause, names, position))
    })
}

fn closure_parameter<'a>(file: &'a SourceFile, node: usize, name: &str) -> Option<Resolved<'a>> {
    let (closure, clause, names, position) = find_closure_parameter(file, node, name)?;
    let declared_at = node_range(file, closure).0;
    if let Some(nominal) =
        annotated_closure_parameter(file, clause, &names, position).and_then(super::types::written_nominal)
    {
        return Some(Resolved::Here(nominal, declared_at));
    }
    (position == 0).then_some(())?;
    let (call, _, method) = closure_call(file, closure)?;
    (method == "reduce").then_some(())?;
    let seed = reduce_seed(file, call)?;
    Some(Resolved::Here(seed_nominal(file, seed)?, declared_at))
}

fn annotated_closure_parameter<'a>(
    file: &'a SourceFile,
    clause: usize,
    names: &[usize],
    position: usize,
) -> Option<&'a str> {
    let tokens = node_code(file, clause);
    let at = tokens.iter().position(|&token| token == names[position])?;
    (tokens.get(at + 1).map(|&token| file.token_text(token)) == Some(":")).then_some(())?;
    let mut depth = 0usize;
    let mut written: Vec<usize> = Vec::new();
    for &token in &tokens[at + 2..] {
        match file.token_text(token) {
            "(" | "[" | "<" => depth += 1,
            ")" | "]" | ">" if depth > 0 => depth -= 1,
            ")" | "," => break,
            _ => {}
        }
        written.push(token);
    }
    if written.first().is_some_and(|&token| file.token_text(token) == "inout") {
        written.remove(0);
    }
    let (first, last) = (*written.first()?, *written.last()?);
    Some(&file.text[file.tokens[first].start()..file.tokens[last].end()])
}

pub(super) fn local_written(file: &SourceFile, node: usize) -> Option<&str> {
    if let Some(written) = annotation(file, node).or_else(|| constructed_collection(file, node)) {
        return Some(written);
    }
    let syntax = &file.syntax;
    if syntax.kind(node) != NodeKind::DeclReferenceExpr {
        return None;
    }
    let text = node_text(file, node).trim();
    #[expect(clippy::disallowed_methods, reason = "`$0`, `$1` are Swift's shorthand closure parameters")]
    let shorthand_position = text.strip_prefix('$').and_then(|digits| digits.parse::<usize>().ok());
    let (closure, position) = match shorthand_position {
        Some(position) => {
            (syntax.ancestors(node).find(|&ancestor| syntax.kind(ancestor) == NodeKind::ClosureExpr)?, position)
        }
        None => {
            let (closure, clause, names, position) = find_closure_parameter(file, node, bare(text))?;
            if let Some(written) = annotated_closure_parameter(file, clause, &names, position) {
                return Some(written);
            }
            (closure, position)
        }
    };
    let (call, base, method) = closure_call(file, closure)?;
    if method == "reduce" {
        return match (position, reduce_seed(file, call)) {
            (0, Some(seed)) => seed_written(file, seed),
            (1, Some(_)) => element_written(file, base),
            _ => None,
        };
    }
    let wanted = position == 0 || position == 1 && PAIRED_METHODS.contains(&method);
    (wanted && ELEMENT_METHODS.contains(&method)).then_some(())?;
    element_written(file, base)
}

fn element_written(file: &SourceFile, base: usize) -> Option<&str> {
    super::types::element_written(local_written(file, base)?)
}

fn seed_written(file: &SourceFile, seed: usize) -> Option<&str> {
    let syntax = &file.syntax;
    (syntax.kind(seed) == NodeKind::FunctionCallExpr).then_some(())?;
    let callee = syntax.children(seed).first()?;
    Some(node_text(file, callee).trim())
}

const ELEMENT_METHODS: &[&str] = &[
    "forEach",
    "map",
    "compactMap",
    "flatMap",
    "filter",
    "contains",
    "first",
    "last",
    "firstIndex",
    "lastIndex",
    "allSatisfy",
    "removeAll",
    "drop",
    "prefix",
    "sorted",
    "sort",
    "min",
    "max",
];
const PAIRED_METHODS: &[&str] = &["sorted", "sort", "min", "max"];

fn closure_call(file: &SourceFile, closure: usize) -> Option<(usize, usize, &str)> {
    let syntax = &file.syntax;
    let mut parent = syntax.parent(closure)?;
    if syntax.kind(parent) == NodeKind::LabeledExpr {
        parent = syntax.parent(parent)?;
    }
    if syntax.kind(parent) == NodeKind::ArgumentList {
        parent = syntax.parent(parent)?;
    }
    (syntax.kind(parent) == NodeKind::FunctionCallExpr).then_some(())?;
    let callee = syntax.children(parent).first()?;
    (syntax.kind(callee) == NodeKind::MemberAccessExpr).then_some(())?;
    let base = syntax.children(callee).first()?;
    Some((parent, base, node_text(file, callee).rsplit('.').next()?.trim()))
}

fn shorthand<'a>(file: &'a SourceFile, node: usize, position: usize) -> Option<Resolved<'a>> {
    let syntax = &file.syntax;
    let closure = syntax.ancestors(node).find(|&ancestor| syntax.kind(ancestor) == NodeKind::ClosureExpr)?;
    let declared_at = node_range(file, closure).0;
    let (call, base, method) = closure_call(file, closure)?;
    if method == "reduce" {
        return match (position, reduce_seed(file, call)) {
            (0, Some(seed)) => Some(Resolved::Here(seed_nominal(file, seed)?, declared_at)),
            (1, Some(_)) => element_of(file, base, declared_at),
            _ => None,
        };
    }
    let wanted = position == 0 || position == 1 && PAIRED_METHODS.contains(&method);
    (wanted && ELEMENT_METHODS.contains(&method)).then_some(())?;
    element_of(file, base, declared_at)
}

fn element_of<'a>(file: &'a SourceFile, base: usize, declared_at: usize) -> Option<Resolved<'a>> {
    if let Some(element) =
        annotation(file, base).or_else(|| constructed_collection(file, base)).and_then(super::types::element_nominal)
    {
        return Some(Resolved::Here(element, declared_at));
    }
    let lookup = match reference(file, base) {
        _ if file.syntax.kind(base) == NodeKind::FunctionCallExpr => {
            lookup_of_call(file, base, node_range(file, base).0)?
        }
        Some(_) => call_lookup(file, base)?,
        None => match elsewhere(file, base)? {
            Resolved::Elsewhere(_, lookup) => lookup,
            Resolved::Here(..) => return None,
        },
    };
    Some(Resolved::Elsewhere(declared_at, lookup.elements()))
}

fn reduce_seed(file: &SourceFile, call: usize) -> Option<usize> {
    let syntax = &file.syntax;
    syntax
        .children(call)
        .into_iter()
        .filter(|&part| syntax.kind(part) == NodeKind::ArgumentList)
        .flat_map(|list| syntax.children(list))
        .filter(|&argument| syntax.kind(argument) == NodeKind::LabeledExpr)
        .find_map(|argument| {
            let value = syntax.children(argument).last()?;
            let (from, to) = (syntax.nodes[argument].start as usize, syntax.nodes[value].start as usize);
            (file.text[from..to].split(':').next()?.trim() == "into").then_some(value)
        })
}

fn seed_nominal(file: &SourceFile, seed: usize) -> Option<&str> {
    let syntax = &file.syntax;
    if syntax.kind(seed) != NodeKind::FunctionCallExpr {
        return file.types().nominal(seed);
    }
    let callee = syntax.children(seed).first()?;
    match syntax.kind(callee) {
        NodeKind::CollectionExpr => file.types().nominal(callee),
        NodeKind::DeclReferenceExpr => {
            Some(generic_name(file, callee).unwrap_or_else(|| bare(node_text(file, callee).trim())))
        }
        _ => None,
    }
}

pub(super) fn declared_elsewhere(name: &str) -> crate::module::Query {
    use crate::module::Query;
    Query::Either(Box::new(Query::DeclaresType(name.to_string())), Box::new(Query::Global(name.to_string())))
}

pub(crate) const RECEIVER_PROTOCOLS: &[&str] = &[
    "Sequence",
    "Collection",
    "BidirectionalCollection",
    "RandomAccessCollection",
    "MutableCollection",
    "RangeReplaceableCollection",
    "StringProtocol",
    "Equatable",
    "Hashable",
    "Comparable",
    "Codable",
    "Encodable",
    "Decodable",
    "Sendable",
    "Copyable",
    "Escapable",
    "CustomStringConvertible",
    "CustomDebugStringConvertible",
    "CustomReflectable",
    "LosslessStringConvertible",
    "TextOutputStream",
    "TextOutputStreamable",
    "ExpressibleByStringLiteral",
    "ExpressibleByStringInterpolation",
    "ExpressibleByExtendedGraphemeClusterLiteral",
    "ExpressibleByUnicodeScalarLiteral",
    "ExpressibleByArrayLiteral",
    "ExpressibleByDictionaryLiteral",
    "DataProtocol",
    "MutableDataProtocol",
    "ContiguousBytes",
];

pub(crate) enum Operand<'a> {
    Any,
    Named(&'a str),
}

#[expect(clippy::disallowed_methods, reason = "`@` opens a Swift attribute")]
pub(crate) fn plus_operand(file: &SourceFile, index: usize) -> Option<Operand<'_>> {
    let decl = &file.decls[index];
    (decl.kind == DeclKind::Func && matches!(decl.name.as_deref(), Some("+" | "+="))).then_some(())?;
    let name = decl.name_token?;
    let end = decl.body.map_or(decl.last, |(open, _)| open);
    let tokens: Vec<&str> = file.code_between(name + 1, end).map(|token| file.token_text(token)).collect();
    let mut generics = Vec::new();
    let mut at = 0;
    if tokens.first() == Some(&"<") {
        let mut depth = 0usize;
        for (position, &text) in tokens.iter().enumerate() {
            match text {
                "<" | "(" | "[" => depth += 1,
                ">" | ")" | "]" => depth = depth.saturating_sub(1),
                _ if depth == 1 && matches!(tokens[position - 1], "<" | ",") => generics.push(text),
                _ => {}
            }
            if depth == 0 {
                at = position + 1;
                break;
            }
        }
    }
    (tokens.get(at) == Some(&"(")).then_some(())?;
    let mut depth = 0usize;
    let first: Vec<&str> = tokens[at + 1..]
        .iter()
        .copied()
        .take_while(|&text| match text {
            "(" | "[" | "<" => {
                depth += 1;
                true
            }
            ")" | "]" | ">" if depth > 0 => {
                depth -= 1;
                true
            }
            ")" | "]" | ">" | "," => depth > 0,
            _ => true,
        })
        .collect();
    let colon = first.iter().position(|&text| text == ":")?;
    let mut written = &first[colon + 1..];
    loop {
        written = match written {
            ["@", _, rest @ ..] => rest,
            [attribute, rest @ ..] if attribute.starts_with('@') => rest,
            ["inout" | "borrowing" | "consuming" | "sending" | "__owned" | "__shared", rest @ ..] => rest,
            _ => break,
        };
    }
    match written {
        ["some" | "any", ..] => Some(Operand::Any),
        ["[", inner @ ..] => {
            let mut depth = 0usize;
            let keyed = inner.iter().any(|&text| {
                match text {
                    "[" | "(" | "<" => depth += 1,
                    "]" | ")" | ">" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                depth == 0 && text == ":"
            });
            Some(Operand::Named(if keyed { "Dictionary" } else { "Array" }))
        }
        [first, rest @ ..] if *first != "(" => {
            let (mut name, mut rest) = (*first, rest);
            while let [".", next, tail @ ..] = rest {
                (name, rest) = (*next, tail);
            }
            if generics.contains(&name) {
                return Some(Operand::Any);
            }
            if name != "Self" {
                return Some(Operand::Named(bare(name)));
            }
            let owner = &file.decls[decl.parent?];
            match owner.kind {
                DeclKind::Protocol => Some(Operand::Any),
                kind if kind.is_type() || kind == DeclKind::Extension => {
                    let owner = owner.name.as_deref()?;
                    Some(Operand::Named(bare(owner.rsplit('.').next().unwrap_or(owner).trim())))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

const PLAIN_ATTRIBUTES: &[&str] = &[
    "@objc",
    "@nonobjc",
    "@available",
    "@MainActor",
    "@IBOutlet",
    "@IBInspectable",
    "@usableFromInline",
    "@inlinable",
    "@preconcurrency",
    "@_spi",
];

pub(crate) fn plain_storage(file: &SourceFile, declared: usize) -> bool {
    let decl = &file.decls[declared];
    if decl.computed
        || decl.has_modifier("dynamic")
        || decl.attributes.iter().any(|attribute| !PLAIN_ATTRIBUTES.contains(&attribute.name.as_str()))
    {
        return false;
    }
    let mut tokens = file.code_between(decl.first, decl.last).peekable();
    let mut did_set = false;
    let mut reads_old_value = false;
    let mut previous: Option<&str> = None;
    while let Some(token) = tokens.next() {
        let text = file.token_text(token);
        let next = tokens.peek().map(|&next| file.token_text(next));
        let observer_position = !matches!(previous, Some("." | "func"));
        match text {
            "willSet" if observer_position && matches!(next, Some("(" | "{")) => return false,
            "didSet" if observer_position && next == Some("(") => return false,
            "didSet" if observer_position && next == Some("{") => did_set = true,
            "oldValue" if did_set && previous != Some(".") => reads_old_value = true,
            _ => {}
        }
        previous = Some(text);
    }
    !(did_set && reads_old_value)
}

pub(super) fn has_observers(file: &SourceFile, declared: usize) -> bool {
    let decl = &file.decls[declared];
    let mut tokens = file.code_between(decl.first, decl.last).peekable();
    let mut previous: Option<&str> = None;
    while let Some(token) = tokens.next() {
        let text = file.token_text(token);
        let next = tokens.peek().map(|&next| file.token_text(next));
        if !matches!(previous, Some("." | "func"))
            && matches!(text, "willSet" | "didSet")
            && matches!(next, Some("(" | "{"))
        {
            return true;
        }
        previous = Some(text);
    }
    false
}

struct PlusIndex<'a> {
    any: bool,
    named: HashSet<&'a str>,
}

pub(super) struct PlusOverloads<'a> {
    file: &'a SourceFile,
    index: OnceCell<PlusIndex<'a>>,
}

impl<'a> PlusOverloads<'a> {
    pub(super) fn of(file: &'a SourceFile) -> Self {
        Self { file, index: OnceCell::new() }
    }

    pub(super) fn overloaded(&self, ty: Option<&str>) -> bool {
        let index = self.index.get_or_init(|| build_plus_index(self.file));
        if index.any {
            return true;
        }
        match ty {
            None => !index.named.is_empty(),
            Some(ty) => index.named.contains(ty),
        }
    }
}

fn build_plus_index(file: &SourceFile) -> PlusIndex<'_> {
    let mut any = false;
    let mut named = HashSet::new();
    let mut protocols: Option<HashSet<&str>> = None;
    for index in 0..file.decls.len() {
        let Some(operand) = plus_operand(file, index) else { continue };
        match operand {
            Operand::Any => {
                any = true;
                break;
            }
            Operand::Named(name) => {
                if RECEIVER_PROTOCOLS.contains(&name)
                    || protocols
                        .get_or_insert_with(|| {
                            file.decls
                                .iter()
                                .filter(|decl| decl.kind == DeclKind::Protocol)
                                .filter_map(|decl| decl.name.as_deref())
                                .collect()
                        })
                        .contains(name)
                {
                    any = true;
                    break;
                }
                named.insert(name);
            }
        }
    }
    PlusIndex { any, named }
}

pub(super) fn annotation(file: &SourceFile, node: usize) -> Option<&str> {
    match origin(file, node)?.0 {
        Origin::Parameter(parameter) => Some(parameter_annotation(file, parameter)?.1),
        Origin::Declared(declared, name) => {
            let annotation = Types::bound_named(file, declared, name)?.annotation?;
            Some(node_text(file, annotation).trim())
        }
    }
}

pub(super) fn declaration(file: &SourceFile, node: usize) -> Option<usize> {
    match origin(file, node)?.0 {
        Origin::Declared(declared, _) => Some(declared),
        Origin::Parameter(_) => None,
    }
}

pub(super) fn constructed_collection(file: &SourceFile, node: usize) -> Option<&str> {
    let Origin::Declared(declared, name) = origin(file, node)?.0 else { return None };
    let callee = constructor(file, declared, name)?;
    (file.syntax.kind(callee) == NodeKind::CollectionExpr || generic_name(file, callee).is_some())
        .then(|| node_text(file, callee).trim())
}

fn constructor(file: &SourceFile, declared: usize, name: &str) -> Option<usize> {
    let bound = Types::bound_named(file, declared, name)?;
    let call = bound.value.filter(|_| bound.annotation.is_none())?;
    let syntax = &file.syntax;
    (syntax.kind(call) == NodeKind::FunctionCallExpr).then_some(())?;
    syntax.children(call).first()
}

fn generic_name(file: &SourceFile, callee: usize) -> Option<&str> {
    let syntax = &file.syntax;
    (syntax.kind(callee) == NodeKind::DeclReferenceExpr).then_some(())?;
    let clause =
        syntax.children(callee).into_iter().find(|&child| syntax.kind(child) == NodeKind::GenericArgumentClause)?;
    let (start, end) = (syntax.nodes[callee].start as usize, syntax.nodes[clause].start as usize);
    Some(bare(file.text[start..end].trim()))
}

fn origin(file: &SourceFile, node: usize) -> Option<(Origin<'_>, usize)> {
    let at = node_range(file, node).0;
    let bindings = file.bindings();
    match file.syntax.kind(node) {
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, node).trim());
            match bindings.parameter_of(name, at) {
                Some(parameter) => Some((Origin::Parameter(parameter), node_range(file, parameter).0)),
                None => {
                    let declared = bindings.declared_by(name, at)?;
                    Some((Origin::Declared(declared, name), declaration_start(file, declared)))
                }
            }
        }
        NodeKind::MemberAccessExpr => {
            #[expect(clippy::disallowed_methods, reason = "`self.` is Swift's member access on self")]
            let name = node_text(file, node).trim().strip_prefix("self.")?.trim();
            let declared = match bindings.declared_by(name, at) {
                Some(declared) if file.decls[declared].context == Context::TypeBody => declared,
                _ => property_of_enclosing_type(file, name, at)?,
            };
            Some((Origin::Declared(declared, name), 0))
        }
        _ => None,
    }
}

pub(super) fn owner_path(file: &SourceFile, at: usize) -> Option<String> {
    let mut current = super::lint::enclosing_decl(file, at)
        .and_then(|decl| file.decls.iter().position(|candidate| std::ptr::eq(candidate, decl)));
    while let Some(index) = current {
        let decl = &file.decls[index];
        if decl.kind.is_type() || decl.kind == DeclKind::Extension {
            break;
        }
        current = decl.parent;
    }
    let mut names = Vec::new();
    while let Some(index) = current {
        names.push(file.decls[index].name.as_deref()?);
        current = file.decls[index].parent;
    }
    names.reverse();
    (!names.is_empty()).then(|| names.join("."))
}

fn property_of_enclosing_type(file: &SourceFile, name: &str, at: usize) -> Option<usize> {
    let mut owner = super::lint::enclosing_decl(file, at)
        .and_then(|decl| file.decls.iter().position(|candidate| std::ptr::eq(candidate, decl)));
    while let Some(index) = owner {
        let decl = &file.decls[index];
        if decl.kind.is_type() || decl.kind == DeclKind::Extension {
            break;
        }
        owner = decl.parent;
    }
    let owner = owner?;
    file.decls.iter().position(|decl| {
        decl.context == Context::TypeBody
            && decl.kind.is_property()
            && decl.name.as_deref() == Some(name)
            && decl.parent == Some(owner)
    })
}

fn declared_type<'a>(file: &'a SourceFile, declared: usize, name: &str) -> Option<&'a str> {
    let types = file.types();
    if let Some(callee) = constructor(file, declared, name) {
        if file.syntax.kind(callee) == NodeKind::CollectionExpr {
            return types.nominal(callee);
        }
        if let Some(generic) = generic_name(file, callee) {
            return Some(generic);
        }
    }
    types.declared_nominal(declared, name)
}

#[expect(
    clippy::disallowed_methods,
    reason = "`inout` is Swift's parameter modifier, and `[T]` and `Name<T>` are its type syntax"
)]
fn parameter_annotation(file: &SourceFile, parameter: usize) -> Option<(bool, &str)> {
    let text = node_text(file, parameter);
    let annotation = text.split_once(':')?.1.split('=').next()?.trim();
    match annotation.strip_prefix("inout") {
        Some(rest) => Some((true, rest.trim())),
        None => Some((false, annotation)),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[T]` and `Name<T>` are Swift's type syntax for the standard library's value collections"
)]
fn inout_nominal(file: &SourceFile, parameter: usize) -> Option<&str> {
    let (inout, annotation) = parameter_annotation(file, parameter)?;
    if !inout || annotation.ends_with(['?', '!']) {
        return None;
    }
    if let Some(inner) = annotation.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        return Some(if keyed(inner) { "Dictionary" } else { "Array" });
    }
    let base = annotation.split('<').next()?.trim();
    matches!(base, "Array" | "ContiguousArray" | "String" | "Substring" | "Data" | "Dictionary").then_some(base)
}

fn keyed(inner: &str) -> bool {
    let mut depth = 0usize;
    inner.chars().any(|c| {
        match c {
            '[' | '(' | '<' => depth += 1,
            ']' | ')' | '>' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && c == ':'
    })
}

fn declaration_start(file: &SourceFile, declared: usize) -> usize {
    let decl = &file.decls[declared];
    if decl.context == Context::CodeBody { file.decl_start(decl) } else { 0 }
}

fn declares_type(file: &SourceFile, name: &str) -> bool {
    file.decls
        .iter()
        .any(|decl| (decl.kind.is_type() || decl.kind == DeclKind::Typealias) && decl.name.as_deref() == Some(name))
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn property_index(file: &SourceFile, name: &str) -> usize {
        file.decls.iter().position(|decl| decl.kind.is_property() && decl.name.as_deref() == Some(name)).unwrap()
    }

    #[test]
    fn plainStorage_WithDidSetObservers_MatchesSe0268Semantics() {
        let source = "final class C {\n  static let oldValue = 1\n  var plain: [Int] = []\n  var didSetUnused: [Int] = [] {\n    didSet { print(didSetUnused.count) }\n  }\n  var didSetOldValue: [Int] = [] {\n    didSet { print(oldValue.count) }\n  }\n  var didSetNamedUsed: [Int] = [] {\n    didSet(prev) { print(prev.count) }\n  }\n  var didSetNamedUnused: [Int] = [] {\n    didSet(prev) { print(\"changed\") }\n  }\n  var didSetExplicitOldValue: [Int] = [] {\n    didSet(oldValue) { print(\"changed\") }\n  }\n  var didSetMemberOldValue: [Int] = [] {\n    didSet { print(Self.oldValue) }\n  }\n  var didSetCallsMethodNamedDidSet: [Int] = [] {\n    didSet { logger.didSet(1) }\n  }\n  var willSetUnused: [Int] = [] {\n    willSet { print(\"will\") }\n  }\n  var willSetNamed: [Int] = [] {\n    willSet(next) { print(next.count) }\n  }\n}\n";
        let file = SourceFile::parse("C.swift", source.to_string());

        for (name, expected_plain, expected_observers) in [
            ("plain", true, false),
            ("didSetUnused", true, true),
            ("didSetOldValue", false, true),
            ("didSetNamedUsed", false, true),
            ("didSetNamedUnused", false, true),
            ("didSetExplicitOldValue", false, true),
            ("didSetMemberOldValue", true, true),
            ("didSetCallsMethodNamedDidSet", true, true),
            ("willSetUnused", false, true),
            ("willSetNamed", false, true),
        ] {
            let index = property_index(&file, name);
            assert_eq!(plain_storage(&file, index), expected_plain, "plain_storage({name})");
            assert_eq!(has_observers(&file, index), expected_observers, "has_observers({name})");
        }
    }

    #[test]
    fn plusOverloads_WithCachedFileIndex_FollowsOperandTypesAndProtocols() {
        let none = SourceFile::parse("None.swift", "var s = \"\"\n".to_string());
        let plus_none = PlusOverloads::of(&none);
        assert!(!plus_none.overloaded(None));
        assert!(!plus_none.overloaded(Some("String")));

        let named = SourceFile::parse(
            "Named.swift",
            "func + (lhs: String, rhs: Int) -> String { lhs }\nstruct Vec {}\nfunc + (lhs: Vec, rhs: Vec) -> Vec { lhs }\n"
                .to_string(),
        );
        let plus_named = PlusOverloads::of(&named);
        assert!(plus_named.overloaded(None));
        assert!(plus_named.overloaded(Some("String")));
        assert!(plus_named.overloaded(Some("Vec")));
        assert!(!plus_named.overloaded(Some("Array")));

        let protocol_local = SourceFile::parse(
            "Proto.swift",
            "protocol Joinable {}\nextension Joinable {\n  static func + (lhs: Self, rhs: Int) -> Self { lhs }\n}\n"
                .to_string(),
        );
        let plus_proto = PlusOverloads::of(&protocol_local);
        assert!(plus_proto.overloaded(None));
        assert!(plus_proto.overloaded(Some("String")));
        assert!(plus_proto.overloaded(Some("Array")));

        let generic = SourceFile::parse("Gen.swift", "func + <T>(lhs: T, rhs: Int) -> T { lhs }\n".to_string());
        let plus_gen = PlusOverloads::of(&generic);
        assert!(plus_gen.overloaded(None));
        assert!(plus_gen.overloaded(Some("Data")));
    }
}
