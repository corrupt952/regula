use super::nodes::{bare, closure_parameters, node_range, node_text};
use super::qualified_name;
use crate::module::{FNV_OFFSET, fold};
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile, TokenKind};
use std::borrow::Cow;

#[derive(Debug, Default)]
pub(crate) struct Bindings {
    names: String,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    key: u64,
    name: (u32, u32),
    start: u32,
    end: u32,
    decl: u32,
}

const NO_DECL: u32 = u32::MAX;

const PARAMETER: u32 = 1 << 31;

fn key(name: &str) -> u64 {
    fold(FNV_OFFSET, name)
}

impl SourceFile {
    pub(crate) fn bindings(&self) -> &Bindings {
        self.syntax.bindings.get_or_init(|| Box::new(Bindings::of(self)))
    }
}

impl Bindings {
    fn of(file: &SourceFile) -> Self {
        let mut bindings = Self::default();
        let mut scopes = Vec::new();
        bindings.declarations(file, &mut scopes);
        bindings.parameters(file, &mut scopes);
        bindings.patterns(file, &mut scopes);
        bindings.entries.sort_unstable_by_key(|entry| entry.key);
        bindings
    }

    pub(crate) fn hides(&self, name: &str, offset: usize) -> bool {
        let key = key(name);
        let first = self.entries.partition_point(|entry| entry.key < key);
        self.entries[first..]
            .iter()
            .take_while(|entry| entry.key == key)
            .any(|entry| entry.start as usize <= offset && offset < entry.end as usize && self.name(entry) == name)
    }

    pub(crate) fn declared_by(&self, name: &str, offset: usize) -> Option<usize> {
        self.keyed_declared_by(key(name), name, offset)
    }

    pub(crate) fn keyed_declared_by(&self, key: u64, name: &str, offset: usize) -> Option<usize> {
        self.innermost(key, name, offset).and_then(|entry| (entry.decl & PARAMETER == 0).then_some(entry.decl as usize))
    }

    pub(crate) fn parameter_of(&self, name: &str, offset: usize) -> Option<usize> {
        self.innermost(key(name), name, offset).and_then(|entry| {
            (entry.decl != NO_DECL && entry.decl & PARAMETER != 0).then_some((entry.decl & !PARAMETER) as usize)
        })
    }

    pub(crate) fn innermost_span(&self, name: &str, offset: usize) -> Option<(usize, usize)> {
        self.innermost(key(name), name, offset).map(|entry| (entry.start as usize, entry.end as usize))
    }

    fn innermost(&self, key: u64, name: &str, offset: usize) -> Option<&Entry> {
        let first = self.entries.partition_point(|entry| entry.key < key);
        self.entries[first..]
            .iter()
            .take_while(|entry| entry.key == key)
            .filter(|entry| entry.start as usize <= offset && offset < entry.end as usize && self.name(entry) == name)
            .min_by_key(|entry| (std::cmp::Reverse(entry.start), entry.end))
    }

    fn name(&self, entry: &Entry) -> &str {
        &self.names[entry.name.0 as usize..entry.name.1 as usize]
    }

    fn add(&mut self, name: &str, scopes: &[(usize, usize)], decl: u32) {
        if scopes.is_empty() {
            return;
        }
        let start = self.names.len() as u32;
        self.names.push_str(name);
        let span = (start, self.names.len() as u32);
        let key = key(name);
        self.entries.extend(scopes.iter().map(|&(from, to)| Entry {
            key,
            name: span,
            start: from as u32,
            end: to as u32,
            decl,
        }));
    }

    fn declarations(&mut self, file: &SourceFile, scopes: &mut Vec<(usize, usize)>) {
        let mut types = None;
        let mut members_of = usize::MAX;
        let mut member_scopes = Vec::new();
        for (index, decl) in file.decls.iter().enumerate() {
            let bound = file.bound_of(decl);
            if matches!(decl.kind, DeclKind::Import | DeclKind::Extension | DeclKind::Init | DeclKind::Deinit)
                || decl.name.is_none() && decl.names.is_empty() && bound.is_empty()
            {
                continue;
            }
            scopes.clear();
            let scopes = match (decl.context, decl.parent) {
                (Context::File, _) | (_, None) => {
                    scopes.push((0, file.text.len()));
                    scopes.as_slice()
                }
                (Context::TypeBody, Some(owner)) => {
                    if members_of != owner {
                        members_of = owner;
                        member_scopes.clear();
                        let types = types.get_or_insert_with(|| TypeRanges::of(file));
                        types.scopes(file, owner, &mut member_scopes);
                    }
                    member_scopes.as_slice()
                }
                (Context::CodeBody, Some(owner)) => {
                    scopes.push((file.decl_start(decl), file.decl_end(&file.decls[owner])));
                    scopes.as_slice()
                }
            };
            if bound.is_empty() {
                for name in decl.name.iter().chain(&decl.names) {
                    self.add(bare(name), scopes, index as u32);
                }
            }
            for bound in bound {
                self.add(bare(file.token_text(bound.token)), scopes, index as u32);
            }
        }
    }

    fn parameters(&mut self, file: &SourceFile, scopes: &mut Vec<(usize, usize)>) {
        let syntax = &file.syntax;
        let scope_of = |node: usize| {
            syntax
                .ancestors(node)
                .find(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::Decl(_) | NodeKind::ClosureExpr))
                .map(|scope| node_range(file, scope))
        };
        for parameter in syntax.of_kind(NodeKind::Parameter) {
            let (start, end) = node_range(file, parameter);
            let first = file.code.partition_point(|&token| file.code_token(token).start() < start);
            let named = file.code[first..]
                .iter()
                .copied()
                .take_while(|&token| file.code_token(token).end() <= end)
                .take_while(|&token| file.code_text(token) != ":")
                .filter(|&token| matches!(file.code_token(token).kind, TokenKind::Ident | TokenKind::RawIdent))
                .last();
            if let (Some(token), Some(scope)) = (named, scope_of(parameter)) {
                let decl = u32::try_from(parameter)
                    .ok()
                    .filter(|&node| node & PARAMETER == 0)
                    .map_or(NO_DECL, |node| node | PARAMETER);
                self.add(bare(file.code_text(token)), &[scope], decl);
            }
        }
        for clause in syntax.of_kind(NodeKind::ClosureParameterClause) {
            let Some(scope) = scope_of(clause) else { continue };
            scopes.clear();
            scopes.push(scope);
            for token in closure_parameters(file, clause) {
                self.add(bare(file.token_text(token)), scopes, NO_DECL);
            }
        }
    }

    fn patterns(&mut self, file: &SourceFile, scopes: &mut Vec<(usize, usize)>) {
        binding_patterns(file, |holder, pattern| {
            scopes.clear();
            binding_scope(file, holder, node_range(file, pattern).1, scopes);
            for reference in bound_references(file, pattern) {
                self.add(bare(node_text(file, reference)), scopes, NO_DECL);
            }
        });
    }
}

pub(super) fn binding_patterns(file: &SourceFile, mut each: impl FnMut(usize, usize)) {
    let syntax = &file.syntax;
    let first_text = |node: usize| {
        let start = syntax.nodes[node].start as usize;
        let at = file.code.partition_point(|&token| file.code_token(token).start() < start);
        file.code.get(at).map(|&token| file.code_text(token))
    };
    for pattern in syntax.of_kind(NodeKind::ValueBindingPattern) {
        let holder = syntax.ancestors(pattern).find(|&ancestor| {
            matches!(
                syntax.kind(ancestor),
                NodeKind::ConditionElement
                    | NodeKind::SwitchCaseLabel
                    | NodeKind::CatchClause
                    | NodeKind::ForStmt
                    | NodeKind::Decl(_)
                    | NodeKind::ClosureExpr
                    | NodeKind::CodeBlock
            )
        });
        if let Some(holder) = holder {
            each(holder, pattern);
        }
    }
    for element in syntax.of_kind(NodeKind::ConditionElement) {
        if let Some(pattern) = syntax.children(element).first()
            && syntax.kind(pattern) == NodeKind::ExpressionPattern
            && matches!(first_text(element), Some("let" | "var"))
        {
            each(element, pattern);
        }
    }
    for statement in syntax.of_kind(NodeKind::ForStmt) {
        let Some(pattern) = syntax.children(statement).first() else { continue };
        if syntax.kind(pattern) == NodeKind::ExpressionPattern
            && !file.code
                [..file.code.partition_point(|&token| file.code_token(token).start() < node_range(file, pattern).0)]
                .last()
                .is_some_and(|&token| file.code_text(token) == "case")
        {
            each(statement, pattern);
        }
    }
}

pub(super) fn bound_references(file: &SourceFile, pattern: usize) -> impl Iterator<Item = usize> + '_ {
    let syntax = &file.syntax;
    syntax.of_kind_within(NodeKind::DeclReferenceExpr, pattern).filter(move |&reference| {
        syntax.parent(reference).is_none_or(|parent| match syntax.kind(parent) {
            NodeKind::MemberAccessExpr => false,
            NodeKind::FunctionCallExpr => syntax.children(parent).first() != Some(reference),
            _ => true,
        })
    })
}

struct TypeRange<'a> {
    index: usize,
    name: Cow<'a, str>,
    span: (usize, usize),
}

struct TypeRanges<'a> {
    ranges: Vec<TypeRange<'a>>,
    positions: Vec<usize>,
}

impl<'a> TypeRanges<'a> {
    fn of(file: &'a SourceFile) -> Self {
        let mut ranges: Vec<_> = file
            .decls
            .iter()
            .enumerate()
            .filter(|(_, decl)| {
                matches!(
                    decl.kind,
                    DeclKind::Struct
                        | DeclKind::Class
                        | DeclKind::Enum
                        | DeclKind::Actor
                        | DeclKind::Protocol
                        | DeclKind::Extension
                )
            })
            .map(|(index, decl)| TypeRange {
                index,
                name: if decl.parent.is_none() {
                    Cow::Borrowed(decl.name.as_deref().unwrap_or_default())
                } else {
                    Cow::Owned(qualified_name(file, index))
                },
                span: (file.decl_start(decl), file.decl_end(decl)),
            })
            .collect();
        // Keep equal names in declaration order, including extensions.
        ranges.sort_unstable_by(|left, right| left.name.cmp(&right.name).then(left.index.cmp(&right.index)));
        let mut positions = vec![usize::MAX; file.decls.len()];
        for (position, range) in ranges.iter().enumerate() {
            positions[range.index] = position;
        }
        Self { ranges, positions }
    }

    fn scopes(&self, file: &SourceFile, owner: usize, out: &mut Vec<(usize, usize)>) {
        let computed;
        let name = if let Some(range) = self.ranges.get(self.positions[owner]) {
            range.name.as_ref()
        } else {
            computed = qualified_name(file, owner);
            &computed
        };
        let start = self.ranges.partition_point(|range| range.name.as_ref() < name);
        out.extend(self.ranges[start..].iter().take_while(|range| range.name == name).map(|range| range.span));
    }
}

fn binding_scope(file: &SourceFile, holder: usize, bound_at: usize, scopes: &mut Vec<(usize, usize)>) {
    let syntax = &file.syntax;
    let end_of = |node: usize| node_range(file, node).1;
    match syntax.kind(holder) {
        NodeKind::ConditionElement => {
            let Some(statement) = syntax.parent(holder) else { return };
            let body = syntax.children(statement).into_iter().find(|&part| syntax.kind(part) == NodeKind::CodeBlock);
            match (syntax.kind(statement), body) {
                (NodeKind::IfExpr | NodeKind::WhileStmt, Some(body)) => scopes.push((bound_at, end_of(body))),
                (NodeKind::GuardStmt, Some(otherwise)) => {
                    scopes.push((bound_at, node_range(file, otherwise).0));
                    if let Some(outer) = syntax.parent(statement) {
                        scopes.push((end_of(statement), end_of(outer)));
                    }
                }
                _ => {}
            }
        }
        NodeKind::SwitchCaseLabel => {
            if let Some(case) = syntax.parent(holder) {
                scopes.push((bound_at, end_of(case)));
            }
        }
        NodeKind::CatchClause => scopes.push((bound_at, end_of(holder))),
        NodeKind::ForStmt => {
            let parts = syntax.children(holder);
            let Some([before, body]) = parts.last_chunk() else { return };
            let start = syntax.nodes[before].start as usize;
            let previous = file.code.partition_point(|&token| file.code_token(token).start() < start);
            let after_where = previous > 0 && file.code_text(file.code[previous - 1]) == "where";
            let from = if after_where { start } else { node_range(file, body).0 };
            scopes.push((from.max(bound_at), end_of(holder)));
        }
        _ => {}
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn bindings_WhenAskedTwice_BuildsTheTableOnce() {
        let file = SourceFile::parse("A.swift", "func f(print: Int) { let dump = 1 }\n".to_string());

        let first: *const Bindings = file.bindings();
        let second: *const Bindings = file.bindings();

        assert_eq!(first, second);
    }

    #[test]
    fn hides_WithSeveralNames_AnswersEachInItsOwnScope() {
        let source = "func f(print: Int) {\n  let dump = 1\n}\nlet debugPrint = 2\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let inside = source.find("let dump").unwrap_or(0);
        let outside = source.find("let debugPrint").unwrap_or(0);

        let bindings = file.bindings();

        assert!(bindings.hides("print", inside));
        assert!(!bindings.hides("print", outside));
        assert!(bindings.hides("dump", inside + 5));
        assert!(!bindings.hides("dump", outside));
        assert!(bindings.hides("debugPrint", 0));
        assert!(!bindings.hides("Task", inside));
    }

    #[test]
    fn parameterOf_WithBacktickedNames_UsesTheLocalParameterName() {
        let source = "func f(`default`: Double, label `switch`: Double) { use(`default`, `switch`) }\nlet outside = 0";
        let file = SourceFile::parse("A.swift", source.to_string());
        let inside = source.find("use(").unwrap();
        let outside = source.find("let outside").unwrap();
        let bindings = file.bindings();

        for name in ["default", "switch"] {
            let parameter = bindings.parameter_of(name, inside).unwrap();
            assert_eq!(file.syntax.kind(parameter), NodeKind::Parameter);
            assert!(bindings.hides(name, inside));
            assert!(!bindings.hides(name, outside));
        }
        assert!(!bindings.hides("label", inside));
    }

    #[test]
    fn hides_WithEveryShapeOfPattern_DeclaresEachNameItBinds() {
        let source = "let (a, (b, _)) = (1, (2, 3))\nvar c = 1, d: Int\nfunc f() {\n  for (e, g) in [(1, 2)] { _ = 0 }\n  if case let (h, i) = (1, 2) { _ = 0 }\n  switch (1, 2) { case (let j, let k): _ = 0 }\n}\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let bindings = file.bindings();
        let inside = |text: &str| source.find(text).unwrap_or(0) + text.len() + 2;

        for name in ["a", "b", "c", "d"] {
            assert!(bindings.hides(name, source.len() - 1), "{name}");
        }
        assert!(bindings.hides("e", inside("in [(1, 2)] {")) && bindings.hides("g", inside("in [(1, 2)] {")));
        assert!(bindings.hides("h", inside("= (1, 2) {")) && bindings.hides("i", inside("= (1, 2) {")));
        assert!(bindings.hides("j", inside("let k):")) && bindings.hides("k", inside("let k):")));
        assert!(!bindings.hides("_", source.len() - 1));
    }
}
