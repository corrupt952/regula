use crate::swiftparse;
use crate::swiftparse::parser::{Context as PortContext, DeclKind as PortKind, Options, Span, is_pound_keyword};
use crate::swiftparse::token::{Tok, Token as PortToken, is_contextual_modifier_text};
use std::sync::OnceLock;

pub(crate) const MAX_SOURCE_BYTES: u64 = u32::MAX as u64;

pub(crate) fn source_size_error() -> String {
    format!("Swift source exceeds {MAX_SOURCE_BYTES} bytes")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum TokenKind {
    Ident,
    RawIdent,
    Number,
    String,
    Regex,
    LineComment,
    DocLineComment,
    BlockComment,
    DocBlockComment,
    Attribute,
    Pound,
    Punct,
    Operator,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub kind: TokenKind,
    start: u32,
    end: u32,
    pub first_on_line: bool,
}

impl Token {
    #[inline]
    pub(crate) fn start(&self) -> usize {
        self.start as usize
    }

    #[inline]
    pub(crate) fn end(&self) -> usize {
        self.end as usize
    }

    pub(crate) fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.start()..self.end()]
    }

    pub(crate) fn is_comment(&self) -> bool {
        matches!(
            self.kind,
            TokenKind::LineComment | TokenKind::DocLineComment | TokenKind::BlockComment | TokenKind::DocBlockComment
        )
    }
}

pub(crate) struct Interpolation {
    pub start: usize,
    pub end: usize,
    pub parent: Option<usize>,
    pub tokens: Vec<Token>,
}

fn token_kind(token: &PortToken) -> TokenKind {
    match token.kind {
        Tok::Identifier if token.escaped_identifier => TokenKind::RawIdent,
        Tok::Backtick => TokenKind::RawIdent,
        Tok::IntegerLiteral | Tok::FloatingLiteral => TokenKind::Number,
        Tok::StringLiteral => TokenKind::String,
        Tok::RegexLiteral => TokenKind::Regex,
        Tok::AtSign => TokenKind::Attribute,
        kind if kind == Tok::Pound || is_pound_keyword(kind) => TokenKind::Pound,
        Tok::LParen
        | Tok::RParen
        | Tok::LBrace
        | Tok::RBrace
        | Tok::LSquare
        | Tok::RSquare
        | Tok::Period
        | Tok::PeriodPrefix
        | Tok::Comma
        | Tok::Colon
        | Tok::ColonColon
        | Tok::Semi => TokenKind::Punct,
        Tok::OperBinaryUnspaced
        | Tok::OperBinarySpaced
        | Tok::OperPostfix
        | Tok::OperPrefix
        | Tok::LAngle
        | Tok::RAngle
        | Tok::Ellipsis
        | Tok::Equal
        | Tok::AmpPrefix
        | Tok::Arrow
        | Tok::ExclaimPostfix
        | Tok::QuestionPostfix
        | Tok::QuestionInfix => TokenKind::Operator,
        _ => TokenKind::Ident,
    }
}

fn comment_kind(text: &[u8]) -> TokenKind {
    if text.starts_with(b"//") {
        if text.starts_with(b"///") && !text.starts_with(b"////") {
            TokenKind::DocLineComment
        } else {
            TokenKind::LineComment
        }
    } else if text.starts_with(b"/**") && !text.starts_with(b"/***") && !text.starts_with(b"/**/") {
        TokenKind::DocBlockComment
    } else {
        TokenKind::BlockComment
    }
}

fn joins_name(token: &PortToken) -> bool {
    !token.escaped_identifier
        && (matches!(token.kind, Tok::Identifier | Tok::ContextualKeyword | Tok::Dollarident) || token.is_keyword())
}

struct Stream {
    tokens: Vec<Token>,
    code: Vec<u32>,
    closing: Vec<u32>,
    places: Vec<u32>,
}

const NO_CLOSING: u32 = u32::MAX;

enum StreamMode {
    Indexed { pairing: bool },
    TokensOnly,
}

fn token_stream(src: &[u8], parsed: &[PortToken], comments: &[(u32, u32)], mode: StreamMode) -> Stream {
    let mut tokens: Vec<Token> = Vec::with_capacity(parsed.len() + comments.len());
    let indexed = matches!(mode, StreamMode::Indexed { .. });
    let (mut code, mut places) = if indexed {
        (Vec::with_capacity(parsed.len()), Vec::with_capacity(parsed.len() + 1))
    } else {
        (Vec::new(), Vec::new())
    };
    let mut last_end = 0;
    let mut literal = 0..0;
    let mut joinable = false;
    let mut pending = comments.iter().peekable();
    let push = |tokens: &mut Vec<Token>, kind: TokenKind, start: u32, end: u32| {
        let first_on_line = tokens
            .last()
            .is_none_or(|previous| src[previous.end()..start as usize].iter().any(|&b| b == b'\n' || b == b'\r'));
        tokens.push(Token { kind, start, end, first_on_line });
    };
    for token in parsed {
        let (start, end) = (token.start, token.end);
        if indexed {
            places.push(code.len() as u32);
        }
        if end <= start || token.kind == Tok::Eof {
            continue;
        }
        if start < last_end {
            debug_assert!(literal.start <= start && end <= literal.end, "token {start}..{end} overlaps {last_end}");
            continue;
        }
        if joinable && start == last_end && joins_name(token) {
            if let Some(previous) = tokens.last_mut() {
                previous.end = end;
            }
            last_end = end;
            joinable = false;
            continue;
        }
        while let Some(&&(comment_start, comment_end)) = pending.peek() {
            if comment_start >= start {
                break;
            }
            pending.next();
            if comment_start >= last_end && comment_end <= start {
                let kind = comment_kind(&src[comment_start as usize..comment_end as usize]);
                push(&mut tokens, kind, comment_start, comment_end);
                last_end = comment_end;
            }
        }
        let kind = token_kind(token);
        push(&mut tokens, kind, start, end);
        if indexed {
            // The stream emits at most one token per input byte.
            code.push((tokens.len() - 1) as u32);
        }
        last_end = end;
        joinable = matches!(token.kind, Tok::AtSign | Tok::Pound);
        if token.kind == Tok::StringLiteral {
            literal = start..end;
        }
    }
    for &(comment_start, comment_end) in pending {
        if comment_start >= last_end {
            let kind = comment_kind(&src[comment_start as usize..comment_end as usize]);
            push(&mut tokens, kind, comment_start, comment_end);
            last_end = comment_end;
        }
    }
    if indexed {
        places.push(code.len() as u32);
    }
    let closing = if matches!(mode, StreamMode::Indexed { pairing: true }) {
        pair_brackets(parsed, &places, &code, tokens.len())
    } else {
        Vec::new()
    };
    Stream { tokens, code, closing, places }
}

fn pair_brackets(parsed: &[PortToken], places: &[u32], code: &[u32], token_count: usize) -> Vec<u32> {
    let mut closing = vec![NO_CLOSING; token_count];
    let mut open: Vec<usize> = Vec::new();
    for (index, token) in parsed.iter().enumerate() {
        // Only tokens emitted as separate code tokens advance the code index.
        if places[index] == places[index + 1] {
            continue;
        }
        let opens = match token.kind {
            Tok::LParen | Tok::LSquare | Tok::LBrace => {
                open.push(index);
                continue;
            }
            Tok::RParen => Tok::LParen,
            Tok::RSquare => Tok::LSquare,
            Tok::RBrace => Tok::LBrace,
            _ => continue,
        };
        if let Some(&top) = open.last()
            && parsed[top].kind == opens
        {
            open.pop();
            let opening = code[places[top] as usize] as usize;
            closing[opening] = code[places[index] as usize];
        }
    }
    closing
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeclKind {
    Import,
    Class,
    Struct,
    Enum,
    Actor,
    Extension,
    Protocol,
    Func,
    Init,
    Deinit,
    Var,
    Let,
    Case,
    Typealias,
    AssociatedType,
    Subscript,
    Macro,
}

impl DeclKind {
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Class => "class",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Actor => "actor",
            Self::Extension => "extension",
            Self::Protocol => "protocol",
            Self::Func => "func",
            Self::Init => "init",
            Self::Deinit => "deinit",
            Self::Var => "var",
            Self::Let => "let",
            Self::Case => "case",
            Self::Typealias => "typealias",
            Self::AssociatedType => "associatedtype",
            Self::Subscript => "subscript",
            Self::Macro => "macro",
        }
    }

    pub(crate) fn is_type(self) -> bool {
        matches!(self, Self::Class | Self::Struct | Self::Enum | Self::Actor | Self::Protocol)
    }

    pub(crate) fn is_property(self) -> bool {
        matches!(self, Self::Var | Self::Let)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Context {
    File,
    TypeBody,
    CodeBody,
}

impl Context {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::TypeBody => "type",
            Self::CodeBody => "code",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Attribute {
    pub name: String,
    pub first: usize,
    pub last: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Decl {
    pub kind: DeclKind,
    pub context: Context,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub first: usize,
    pub keyword: usize,
    pub last: usize,
    pub attributes: Vec<Attribute>,
    pub modifiers: Vec<String>,
    pub name: Option<String>,
    pub name_token: Option<usize>,
    pub names: Vec<String>,
    pub body: Option<(usize, usize)>,
    pub inherits: Option<String>,
    pub type_annotation: Option<String>,
    pub value: Option<(usize, usize)>,
    pub computed: bool,
    pub bound: (u32, u32),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Bound {
    pub token: usize,
    pub annotation: Option<usize>,
    pub value: Option<usize>,
}

impl Decl {
    pub(crate) fn has_modifier(&self, name: &str) -> bool {
        self.modifiers
            .iter()
            .any(|modifier| modifier.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with('(')))
    }

    pub(crate) fn has_attribute(&self, name: &str) -> bool {
        self.attributes.iter().any(|attribute| attribute.name == name)
    }

    pub(crate) fn is_private(&self) -> bool {
        self.modifiers.iter().any(|modifier| modifier == "private" || modifier == "fileprivate")
    }

    pub(crate) fn is_static(&self) -> bool {
        self.has_modifier("static") || self.modifiers.iter().any(|modifier| modifier == "class")
    }

    pub(crate) fn is_stored_instance_property(&self) -> bool {
        self.kind.is_property() && !self.is_static() && !self.computed
    }
}

pub(crate) struct SourceFile {
    pub path: String,
    pub text: String,
    pub tokens: Vec<Token>,
    pub code: Vec<u32>,
    places: Vec<u32>,
    closing: Vec<u32>,
    pub decls: Vec<Decl>,
    pub bound: Vec<Bound>,
    pub roots: Vec<usize>,
    pub errors: Vec<String>,
    pub error_offset: Option<usize>,
    pub location: Option<std::path::PathBuf>,
    pub(crate) text_on_disk: bool,
    pub syntax: Syntax,
    pub(crate) tests: crate::norms::TestScopes,
    line_starts: Vec<u32>,
    parked: Vec<(usize, (usize, usize))>,
    parsed_in: LanguageMode,
    read_in: LanguageMode,
    pub(crate) id: u64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum TypeName {
    Declaration(u32),
    Binding(u32),
}

#[derive(Debug)]
pub(crate) struct TypeFacts {
    pub(crate) names: Vec<(u64, TypeName)>,
    pub(crate) shadowed: [bool; 9],
    pub(crate) signatures: Vec<u32>,
}

#[cfg(test)]
static PARSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn parses_of(text: &str) -> usize {
    PARSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().filter(|parsed| *parsed == text).count()
}

pub(crate) use crate::swiftparse::tree::{Node, NodeKind};

#[derive(Clone, Copy)]
pub(crate) struct Children<'a>(&'a [u32]);

impl<'a> Children<'a> {
    pub(crate) fn iter(self) -> impl DoubleEndedIterator<Item = usize> + ExactSizeIterator + Clone + 'a {
        self.0.iter().map(|&index| index as usize)
    }

    pub(crate) fn first(self) -> Option<usize> {
        self.get(0)
    }

    pub(crate) fn last(self) -> Option<usize> {
        self.0.last().map(|&index| index as usize)
    }

    pub(crate) fn get(self, position: usize) -> Option<usize> {
        self.0.get(position).map(|&index| index as usize)
    }

    pub(crate) fn at(self, position: usize) -> usize {
        self.0[position] as usize
    }

    pub(crate) fn exact<const N: usize>(self) -> Option<[usize; N]> {
        let items: &[u32; N] = self.0.try_into().ok()?;
        Some(items.map(|index| index as usize))
    }

    pub(crate) fn first_chunk<const N: usize>(self) -> Option<[usize; N]> {
        self.0.first_chunk().map(|items: &[u32; N]| items.map(|index| index as usize))
    }

    pub(crate) fn last_chunk<const N: usize>(self) -> Option<[usize; N]> {
        self.0.last_chunk().map(|items: &[u32; N]| items.map(|index| index as usize))
    }

    pub(crate) fn split_first(self) -> Option<(usize, Self)> {
        self.0.split_first().map(|(&index, rest)| (index as usize, Self(rest)))
    }

    pub(crate) fn split_last(self) -> Option<(usize, Self)> {
        self.0.split_last().map(|(&index, rest)| (index as usize, Self(rest)))
    }

    pub(crate) fn split(self, mut separator: impl FnMut(usize) -> bool + 'a) -> impl Iterator<Item = Self> + 'a {
        self.0.split(move |&index| separator(index as usize)).map(Self)
    }

    pub(crate) fn slice(self, range: impl std::slice::SliceIndex<[u32], Output = [u32]>) -> Self {
        Self(&self.0[range])
    }

    pub(crate) fn len(self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0.is_empty()
    }
}

impl<'a> IntoIterator for Children<'a> {
    type Item = usize;
    type IntoIter = std::iter::Map<std::slice::Iter<'a, u32>, fn(&u32) -> usize>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|&index| index as usize)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Syntax {
    pub nodes: Vec<Node>,
    parents: Vec<u32>,
    by_kind: Vec<u32>,
    kind_starts: Vec<u32>,
    child_list: Vec<u32>,
    child_starts: Vec<u32>,
    pub(crate) if_conditions: std::sync::OnceLock<Box<crate::ifconfig::IfConditions>>,
    pub(crate) bindings: std::sync::OnceLock<Box<crate::norms::bindings::Bindings>>,
    pub(crate) type_facts: OnceLock<TypeFacts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClauseAt {
    pub config: usize,
    pub clause: usize,
    pub position: usize,
}

impl Syntax {
    const NO_PARENT: u32 = u32::MAX;

    fn new(nodes: Vec<Node>) -> Self {
        let mut parents = vec![Self::NO_PARENT; nodes.len()];
        let mut child_list = Vec::with_capacity(nodes.len());
        let mut child_starts = Vec::with_capacity(nodes.len() + 1);
        let mut kind_starts = vec![0u32; NodeKind::COUNT + 1];
        for (index, node) in nodes.iter().enumerate() {
            kind_starts[node.kind.ordinal() + 1] += 1;
            let segment = child_list.len();
            child_starts.push(segment as u32);
            let mut child = index;
            while child > node.first as usize {
                child -= 1;
                parents[child] = index as u32;
                child_list.push(child as u32);
                child = nodes[child].first as usize;
            }
            child_list[segment..].reverse();
        }
        child_starts.push(child_list.len() as u32);
        for kind in 0..NodeKind::COUNT {
            kind_starts[kind + 1] += kind_starts[kind];
        }
        let mut filled = [0u32; NodeKind::COUNT];
        filled.copy_from_slice(&kind_starts[..NodeKind::COUNT]);
        let mut by_kind = vec![0u32; nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            let slot = &mut filled[node.kind.ordinal()];
            by_kind[*slot as usize] = index as u32;
            *slot += 1;
        }
        Self {
            nodes,
            parents,
            by_kind,
            kind_starts,
            child_list,
            child_starts,
            if_conditions: std::sync::OnceLock::new(),
            bindings: std::sync::OnceLock::new(),
            type_facts: OnceLock::new(),
        }
    }

    fn kind_slice(&self, kind: NodeKind) -> &[u32] {
        let ordinal = kind.ordinal();
        match (self.kind_starts.get(ordinal), self.kind_starts.get(ordinal + 1)) {
            (Some(&start), Some(&end)) => &self.by_kind[start as usize..end as usize],
            _ => &[],
        }
    }

    pub(crate) fn of_kind(&self, kind: NodeKind) -> impl Iterator<Item = usize> + '_ {
        self.kind_slice(kind).iter().map(|&index| index as usize)
    }

    pub(crate) fn of_kind_within(&self, kind: NodeKind, ancestor: usize) -> impl Iterator<Item = usize> + '_ {
        let all = self.kind_slice(kind);
        let range = self.descendants(ancestor);
        let from = all.partition_point(|&index| (index as usize) < range.start);
        let to = from + all[from..].partition_point(|&index| (index as usize) < range.end);
        all[from..to].iter().map(|&index| index as usize)
    }

    pub(crate) fn of_kinds(&self, kinds: &[NodeKind]) -> Vec<usize> {
        let mut found: Vec<usize> = kinds.iter().flat_map(|&kind| self.of_kind(kind)).collect();
        if kinds.len() > 1 {
            found.sort_unstable();
        }
        found
    }

    pub(crate) fn children(&self, index: usize) -> Children<'_> {
        Children(&self.child_list[self.child_starts[index] as usize..self.child_starts[index + 1] as usize])
    }

    pub(crate) fn descendants(&self, index: usize) -> std::ops::Range<usize> {
        self.nodes[index].first as usize..index
    }

    pub(crate) fn parent(&self, index: usize) -> Option<usize> {
        let parent = self.parents[index];
        (parent != Self::NO_PARENT).then_some(parent as usize)
    }

    pub(crate) fn ancestors(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.parent(index), move |&node| self.parent(node))
    }

    pub(crate) fn kind(&self, index: usize) -> NodeKind {
        self.nodes[index].kind
    }

    fn covers(&self, index: usize, range: &std::ops::Range<usize>) -> bool {
        let node = &self.nodes[index];
        node.start as usize <= range.start && range.end <= node.end as usize
    }

    fn clause_ref(&self, clause: usize) -> Option<ClauseAt> {
        let config = self.parent(clause)?;
        let position = self.children(config).iter().position(|child| child == clause)?;
        Some(ClauseAt { config, clause, position })
    }

    pub(crate) fn clause_at(&self, range: std::ops::Range<usize>) -> Option<ClauseAt> {
        let clause = self.of_kind(NodeKind::IfConfigClause).find(|&clause| self.covers(clause, &range))?;
        self.clause_ref(clause)
    }

    pub(crate) fn exclusive_clauses(
        &self,
        a: std::ops::Range<usize>,
        b: std::ops::Range<usize>,
    ) -> Option<(ClauseAt, ClauseAt)> {
        let mut clause = self.of_kind(NodeKind::IfConfigClause).find(|&clause| self.covers(clause, &a))?;
        loop {
            let config = self.parent(clause)?;
            if self.covers(config, &b) && !self.covers(clause, &b) {
                let other = self.children(config).into_iter().find(|&other| self.covers(other, &b))?;
                return Some((self.clause_ref(clause)?, self.clause_ref(other)?));
            }
            clause = self.ancestors(config).find(|&node| self.kind(node) == NodeKind::IfConfigClause)?;
        }
    }
}

impl SourceFile {
    pub(crate) fn read_from(location: &std::path::Path, path: &str, text: String, mode: LanguageMode) -> Self {
        let mut file = Self::parse_reading(path, text, mode, false);
        file.location = Some(location.to_path_buf());
        file.text_on_disk = true;
        file
    }

    pub(crate) fn read_in_memory(location: &std::path::Path, path: &str, text: String, mode: LanguageMode) -> Self {
        let mut file = Self::parse_reading(path, text, mode, false);
        file.location = Some(location.to_path_buf());
        file
    }

    pub(crate) fn declarations_from(location: &std::path::Path, path: &str, text: String, mode: LanguageMode) -> Self {
        let mut file = Self::parse_reading(path, text, mode, true);
        file.location = Some(location.to_path_buf());
        file.text_on_disk = true;
        file
    }

    pub(crate) fn parsed_as(&self, mode: LanguageMode) -> bool {
        mode == LanguageMode::Unknown
            || self.parsed_in == mode
            || crate::project::manifest_mode(&self.path, &self.text).is_some()
    }

    pub(crate) fn read_in(&self) -> LanguageMode {
        self.read_in
    }

    pub(crate) fn parse(path: &str, text: String) -> Self {
        Self::parse_in(path, text, LanguageMode::Unknown)
    }

    pub(crate) fn parse_in(path: &str, text: String, mode: LanguageMode) -> Self {
        Self::parse_reading(path, text, mode, false)
    }

    fn parse_reading(path: &str, text: String, mode: LanguageMode, skip_bodies: bool) -> Self {
        let oversized = text.len() as u64 > MAX_SOURCE_BYTES;
        let text = if oversized { String::new() } else { text };
        #[cfg(test)]
        PARSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(text.clone());
        let mode = crate::project::manifest_mode(path, &text).unwrap_or(mode);
        let Read { tree, mode: parsed_in, failed } = read_tree(path, &text, mode, skip_bodies);
        let stream_mode = StreamMode::Indexed { pairing: !skip_bodies };
        let Stream { tokens, code, closing, places } =
            token_stream(text.as_bytes(), &tree.tokens, &tree.comments, stream_mode);
        let line_starts = if skip_bodies { Vec::new() } else { line_starts_of(text.as_bytes()) };
        let suffix = if matches!(mode, LanguageMode::Each(_)) { parsed_in.suffix() } else { "" };
        let mut errors: Vec<String> = Vec::new();
        if oversized {
            errors.push(source_size_error());
        }
        note_diagnostics(&mut errors, &tree, suffix);
        let mut file = Self {
            path: path.to_string(),
            text,
            tokens,
            code,
            places,
            closing,
            decls: Vec::new(),
            bound: Vec::new(),
            roots: Vec::new(),
            errors,
            error_offset: None,
            location: None,
            text_on_disk: false,
            syntax: Syntax::default(),
            tests: if skip_bodies { crate::norms::TestScopes::default() } else { crate::norms::TestScopes::new() },
            line_starts,
            parked: Vec::new(),
            parsed_in,
            read_in: mode,
            id: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
        };
        read_declarations(&mut file, tree, suffix);
        for (mode, failure) in failed {
            note_diagnostics(&mut file.errors, &failure, mode.suffix());
            file.errors.push(format!("{} parse errors{}", failure.parsed.errors, mode.suffix()));
            if file.error_offset.is_none() {
                file.error_offset = Some(failure.parsed.first_error.map_or(0, |offset| offset as usize));
            }
        }
        file
    }

    pub(crate) fn token_text(&self, index: usize) -> &str {
        self.tokens[index].text(&self.text)
    }

    pub(crate) fn code_token(&self, index: u32) -> &Token {
        &self.tokens[index as usize]
    }

    pub(crate) fn code_text(&self, index: u32) -> &str {
        self.code_token(index).text(&self.text)
    }

    pub(crate) fn closing(&self, index: usize) -> Option<usize> {
        let closing = *self.closing.get(index)?;
        (closing != NO_CLOSING).then_some(closing as usize)
    }

    pub(crate) fn code_closing(&self, index: u32) -> Option<u32> {
        let closing = self.closing[index as usize];
        (closing != NO_CLOSING).then_some(closing)
    }

    pub(crate) fn code_of(&self, index: usize) -> &[u32] {
        let node = &self.syntax.nodes[index];
        let (start, end) = (node.start, node.end);
        let (first, after) = (node.token_from as usize, node.token_to as usize);
        let place = |at: usize| self.places.get(at).map(|&code| code as usize);
        let search = || {
            let from = self.code.partition_point(|&token| self.code_token(token).start < start);
            (from, from + self.code[from..].partition_point(|&token| self.code_token(token).end <= end))
        };
        let (from, to) = match place(first).zip(place(after.max(first))) {
            Some((from, to)) if self.code_spans(from, to, start, end) => (from, to),
            _ => search(),
        };
        debug_assert_eq!((from, to), search());
        &self.code[from..to]
    }

    fn code_spans(&self, from: usize, to: usize, start: u32, end: u32) -> bool {
        let at = |index: usize| self.code_token(self.code[index]);
        if from < to && to <= self.code.len() && at(from).start == start && at(to - 1).end == end {
            return true;
        }
        from <= to
            && to <= self.code.len()
            && (from == 0 || at(from - 1).start < start)
            && (from == self.code.len() || at(from).start >= start)
            && (to == from || at(to - 1).end <= end)
            && (to == self.code.len() || at(to).end > end)
    }

    pub(crate) fn line_starts(&self) -> &[u32] {
        &self.line_starts
    }

    pub(crate) fn park(&mut self, offsets: impl IntoIterator<Item = usize>) {
        let mut offsets: Vec<usize> = offsets.into_iter().chain(self.error_offset).chain([0]).collect();
        offsets.sort_unstable();
        offsets.dedup();
        self.parked = offsets.into_iter().map(|offset| (offset, self.position(offset))).collect();
        self.text = String::new();
        self.line_starts = Vec::new();
        self.places = Vec::new();
    }

    pub(crate) fn position(&self, offset: usize) -> (usize, usize) {
        if self.line_starts.is_empty() {
            return self
                .parked
                .binary_search_by_key(&offset, |&(at, _)| at)
                .map_or((1, 1), |found| self.parked[found].1);
        }
        let offset = self.text.floor_char_boundary(offset);
        let line = match self.line_starts.binary_search(&(offset as u32)) {
            Ok(index) => index,
            Err(index) => index - 1,
        };
        let start = self.line_starts[line] as usize;
        let prefix = &self.text[start..offset];
        let prefix = if line == 0 { prefix.trim_start_matches('\u{feff}') } else { prefix };
        let column = if prefix.is_ascii() { prefix.len() } else { prefix.chars().count() } + 1;
        (line + 1, column)
    }

    pub(crate) fn line_of(&self, offset: usize) -> usize {
        match self.line_starts.binary_search_by_key(&offset, |&start| start as usize) {
            Ok(index) => index + 1,
            Err(0) if self.text.is_empty() => self.position(offset).0,
            Err(0) => line_starts_of(&self.text.as_bytes()[..offset.min(self.text.len())]).len(),
            Err(index) => index,
        }
    }

    pub(crate) fn line_start(&self, offset: usize) -> usize {
        match self.line_starts.binary_search_by_key(&offset, |&start| start as usize) {
            Ok(index) => self.line_starts[index] as usize,
            Err(0) => line_starts_of(&self.text.as_bytes()[..offset.min(self.text.len())])
                .last()
                .map_or(0, |&start| start as usize),
            Err(index) => self.line_starts[index - 1] as usize,
        }
    }

    pub(crate) fn line_end(&self, offset: usize) -> usize {
        let offset = self.text.floor_char_boundary(offset.min(self.text.len()));
        if !self.line_starts.is_empty() {
            let next = self.line_starts.partition_point(|&start| start as usize <= offset);
            return self.line_starts.get(next).map_or(self.text.len(), |&start| start as usize);
        }
        match self.text[offset..].find(['\n', '\r']) {
            Some(index) if self.text[offset + index..].starts_with("\r\n") => offset + index + 2,
            Some(index) => offset + index + 1,
            None => self.text.len(),
        }
    }

    pub(crate) fn decl_start(&self, decl: &Decl) -> usize {
        self.tokens[decl.first].start()
    }

    pub(crate) fn decl_end(&self, decl: &Decl) -> usize {
        self.tokens[decl.last].end()
    }

    pub(crate) fn bound_of(&self, decl: &Decl) -> &[Bound] {
        &self.bound[decl.bound.0 as usize..decl.bound.1 as usize]
    }

    pub(crate) fn descendants(&self, ancestor: usize) -> Vec<usize> {
        let mut found = Vec::new();
        let mut stack: Vec<usize> = self.decls[ancestor].children.iter().rev().copied().collect();
        while let Some(index) = stack.pop() {
            found.push(index);
            stack.extend(self.decls[index].children.iter().rev().copied());
        }
        found
    }

    pub(crate) fn code_between(&self, first: usize, last: usize) -> impl Iterator<Item = usize> + '_ {
        let start = self.code.partition_point(|&index| (index as usize) < first);
        self.code[start..].iter().map(|&index| index as usize).take_while(move |&index| index <= last)
    }

    pub(crate) fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub(crate) fn interpolations(&self) -> Vec<Interpolation> {
        let syntax = &self.syntax;
        let mut nodes: Vec<usize> = syntax.of_kind(NodeKind::StringInterpolation).collect();
        nodes.sort_unstable_by_key(|&node| syntax.nodes[node].start);
        let src = self.text.as_bytes();
        let options = parse_options(&self.path, self.parsed_in);
        let enclosing = |node: usize| {
            let mut current = syntax.parent(node);
            while let Some(ancestor) = current {
                if syntax.kind(ancestor) == NodeKind::StringInterpolation {
                    let start = syntax.nodes[ancestor].start;
                    return nodes.binary_search_by_key(&start, |&other| syntax.nodes[other].start).ok();
                }
                current = syntax.parent(ancestor);
            }
            None
        };
        nodes
            .iter()
            .map(|&node| {
                let (start, end) = (syntax.nodes[node].start as usize, syntax.nodes[node].end as usize);
                let open = start + 1 + src[start + 1..].iter().take_while(|&&byte| byte == b'#').count();
                let close = end - 1;
                let (parsed, comments) = swiftparse::parser::interpolation_tokens(src, options, open, close);
                let mut tokens = token_stream(src, &parsed, &comments, StreamMode::TokensOnly).tokens;
                if let Some(first) = tokens.first_mut() {
                    first.first_on_line = src[open + 1..first.start()].contains(&b'\n');
                }
                Interpolation { start, end, parent: enclosing(node), tokens }
            })
            .collect()
    }

    pub(crate) fn release_tree(&mut self) {
        self.tokens = Vec::new();
        self.code = Vec::new();
        self.places = Vec::new();
        self.closing = Vec::new();
        self.decls = Vec::new();
        self.bound = Vec::new();
        self.roots = Vec::new();
        self.syntax = Syntax::default();
    }
}

pub(crate) fn line_starts_of(bytes: &[u8]) -> Vec<u32> {
    if bytes.contains(&b'\r') {
        let mut line_starts = Vec::with_capacity(bytes.len() / 32 + 1);
        line_starts.push(0);
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                        i += 1;
                    }
                    line_starts.push(i as u32 + 1);
                }
                b'\n' => line_starts.push(i as u32 + 1),
                _ => {}
            }
            i += 1;
        }
        return line_starts;
    }
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    const NEWLINES: u64 = ONES * b'\n' as u64;
    let mut line_starts = Vec::with_capacity(bytes.len() / 32 + 1);
    line_starts.push(0);
    let (chunks, rest) = bytes.as_chunks::<8>();
    let mut base = 0u32;
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk) ^ NEWLINES;
        let mut found = word.wrapping_sub(ONES) & !word & HIGHS;
        while found != 0 {
            line_starts.push(base + found.trailing_zeros() / 8 + 1);
            found &= found - 1;
        }
        base += 8;
    }
    for (offset, &byte) in rest.iter().enumerate() {
        if byte == b'\n' {
            line_starts.push(base + offset as u32 + 1);
        }
    }
    line_starts
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LanguageMode {
    #[default]
    Unknown,
    Swift5,
    Swift5BareSlashRegex,
    Swift6,
    Each(u8),
}

const MODES: [LanguageMode; 3] = [LanguageMode::Swift5, LanguageMode::Swift5BareSlashRegex, LanguageMode::Swift6];

impl LanguageMode {
    fn bits(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Swift5 => 1,
            Self::Swift5BareSlashRegex => 2,
            Self::Swift6 => 4,
            Self::Each(bits) => bits,
        }
    }

    pub(crate) fn and(self, other: Self) -> Self {
        if self == other {
            self
        } else if self == Self::Unknown || other == Self::Unknown {
            Self::Unknown
        } else {
            Self::Each(self.bits() | other.bits())
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::Swift5 => " in the Swift 5 mode",
            Self::Swift5BareSlashRegex => " in the Swift 5 mode with bare slash regex literals",
            Self::Swift6 => " in the Swift 6 mode",
            Self::Unknown | Self::Each(_) => "",
        }
    }
}

struct Read {
    tree: swiftparse::parser::Tree,
    mode: LanguageMode,
    failed: Vec<(LanguageMode, swiftparse::parser::Tree)>,
}

fn note_diagnostics(errors: &mut Vec<String>, tree: &swiftparse::parser::Tree, suffix: &str) {
    let mut seen: std::collections::HashSet<String> = errors.iter().cloned().collect();
    for &(offset, message) in &tree.diagnostics {
        let error = format!("{message} at byte {offset}{suffix}");
        if seen.insert(error.clone()) {
            errors.push(error);
        }
    }
}

fn parse_options(path: &str, mode: LanguageMode) -> Options {
    Options {
        allow_top_level_code: path.ends_with("main.swift"),
        swift6: mode == LanguageMode::Swift6,
        bare_slash_regex: mode == LanguageMode::Swift5BareSlashRegex,
        skip_bodies: false,
    }
}

fn read_tree(path: &str, text: &str, mode: LanguageMode, skip_bodies: bool) -> Read {
    let src = text.as_bytes();
    let read =
        |mode: LanguageMode| swiftparse::parser::parse_tree(src, Options { skip_bodies, ..parse_options(path, mode) });
    let single = |tree, mode| Read { tree, mode, failed: Vec::new() };
    match mode {
        LanguageMode::Unknown => {
            let tree = read(LanguageMode::Swift5);
            if tree.parsed.errors == 0 {
                return single(tree, LanguageMode::Swift5);
            }
            let swift6 = read(LanguageMode::Swift6);
            if swift6.parsed.errors < tree.parsed.errors {
                single(swift6, LanguageMode::Swift6)
            } else {
                single(tree, LanguageMode::Swift5)
            }
        }
        LanguageMode::Each(bits) => {
            let mut trees: Vec<(LanguageMode, swiftparse::parser::Tree)> =
                MODES.iter().filter(|mode| mode.bits() & bits != 0).map(|&mode| (mode, read(mode))).collect();
            let best = (0..trees.len()).min_by_key(|&at| trees[at].1.parsed.errors).unwrap_or(0);
            let (mode, tree) = trees.remove(best);
            trees.retain(|(_, tree)| tree.parsed.errors > 0);
            Read { tree, mode, failed: trees }
        }
        known => single(read(known), known),
    }
}

fn read_declarations(file: &mut SourceFile, tree: swiftparse::parser::Tree, suffix: &str) {
    let parsed = tree.parsed;
    if parsed.errors > 0 {
        file.errors.push(format!("{} parse errors{suffix}", parsed.errors));
        file.error_offset = Some(parsed.first_error.map_or(0, |offset| offset as usize));
    }
    file.syntax = Syntax::new(tree.nodes);

    let mut index_of: Vec<Option<usize>> = Vec::with_capacity(parsed.decls.len());
    let mut decls: Vec<Decl> = Vec::with_capacity(parsed.decls.len());
    let mut properties: Vec<(usize, usize)> = Vec::new();
    for port in &parsed.decls {
        let Some(kind) = decl_kind(port.kind) else {
            index_of.push(None);
            continue;
        };
        let mut parent = port.parent;
        while let Some(p) = parent {
            if index_of[p].is_some() {
                break;
            }
            parent = parsed.decls[p].parent;
        }
        let parent = parent.and_then(|p| index_of[p]);
        let decl = convert(file, &parsed, port, kind, parent);
        if matches!(kind, DeclKind::Let | DeclKind::Var) {
            properties.push((port.start, decls.len()));
        }
        index_of.push(Some(decls.len()));
        decls.push(decl);
    }
    file.bound = read_bound(file, &mut decls, &mut properties);
    let mut roots = Vec::new();
    for index in 0..decls.len() {
        match decls[index].parent {
            Some(parent) => decls[parent].children.push(index),
            None => roots.push(index),
        }
    }
    file.decls = decls;
    file.roots = roots;
}

fn read_bound(file: &SourceFile, decls: &mut [Decl], properties: &mut [(usize, usize)]) -> Vec<Bound> {
    let syntax = &file.syntax;
    let mut bindings: Vec<(usize, usize, usize)> = syntax
        .of_kind(NodeKind::PatternBinding)
        .filter_map(|binding| {
            let decl = syntax.parent(binding)?;
            matches!(syntax.kind(decl), NodeKind::Decl(PortKind::Let | PortKind::Var))
                .then(|| (syntax.nodes[decl].start as usize, syntax.nodes[binding].start as usize, binding))
        })
        .collect();
    bindings.sort_unstable();
    properties.sort_unstable();
    let mut bound = Vec::new();
    let mut written: Vec<(usize, Option<usize>, Option<usize>)> = Vec::new();
    let mut at = 0;
    for &(start, index) in properties.iter() {
        while bindings.get(at).is_some_and(|&(decl, _, _)| decl < start) {
            at += 1;
        }
        let from = bound.len();
        written.clear();
        while let Some(&(_, _, binding)) = bindings.get(at).filter(|&&(decl, _, _)| decl == start) {
            at += 1;
            let parts = syntax.children(binding);
            let Some(pattern) = parts.first() else { continue };
            let part = |kind: NodeKind| {
                parts.iter().find(|&part| syntax.kind(part) == kind).and_then(|part| syntax.children(part).first())
            };
            written.push((pattern, part(NodeKind::TypeAnnotation), part(NodeKind::InitializerClause)));
        }
        let mut carried = None;
        for (_, annotation, value) in written.iter_mut().rev() {
            match (*annotation, *value) {
                (Some(_), _) => carried = *annotation,
                (None, None) => *annotation = carried,
                (None, Some(_)) => carried = None,
            }
        }
        let tuple = written.first().is_some_and(|&(pattern, _, _)| syntax.kind(pattern) == NodeKind::TuplePattern);
        for &(pattern, annotation, value) in &written {
            bind_pattern(file, pattern, annotation, value, &mut bound);
        }
        let decl = &mut decls[index];
        decl.bound = (from as u32, bound.len() as u32);
        if tuple {
            decl.name = None;
            decl.name_token = None;
        }
    }
    bound
}

fn bind_pattern(
    file: &SourceFile,
    pattern: usize,
    annotation: Option<usize>,
    value: Option<usize>,
    bound: &mut Vec<Bound>,
) {
    let syntax = &file.syntax;
    match syntax.kind(pattern) {
        NodeKind::IdentifierPattern => {
            let token = token_at(&file.tokens, syntax.nodes[pattern].start as usize);
            bound.push(Bound { token, annotation, value });
        }
        NodeKind::TuplePattern => {
            let mut elements: Vec<(usize, Option<usize>)> = Vec::new();
            for child in syntax.children(pattern) {
                if syntax.kind(child) != NodeKind::TypeAnnotation {
                    elements.push((child, None));
                } else if let Some(last) = elements.last_mut() {
                    last.1 = syntax.children(child).first();
                }
            }
            let split =
                |node: Option<usize>, kind: NodeKind, inner: NodeKind, pick: fn(Children<'_>) -> Option<usize>| {
                    node.filter(|&node| syntax.kind(node) == kind)
                        .map(|node| {
                            syntax
                                .children(node)
                                .into_iter()
                                .filter_map(|element| {
                                    if syntax.kind(element) == inner {
                                        pick(syntax.children(element))
                                    } else {
                                        Some(element)
                                    }
                                })
                                .collect::<Vec<usize>>()
                        })
                        .filter(|parts| parts.len() == elements.len())
                };
            let types = split(annotation, NodeKind::TupleType, NodeKind::TupleTypeElement, |parts| parts.last());
            let values = split(value, NodeKind::TupleExpr, NodeKind::LabeledExpr, |parts| parts.first());
            for (position, &(element, own)) in elements.iter().enumerate() {
                let annotation = own.or_else(|| types.as_ref().map(|types| types[position]));
                let value = values.as_ref().map(|values| values[position]);
                bind_pattern(file, element, annotation, value, bound);
            }
        }
        _ => {}
    }
}

fn decl_kind(kind: PortKind) -> Option<DeclKind> {
    Some(match kind {
        PortKind::Import => DeclKind::Import,
        PortKind::Class => DeclKind::Class,
        PortKind::Struct => DeclKind::Struct,
        PortKind::Enum => DeclKind::Enum,
        PortKind::Actor => DeclKind::Actor,
        PortKind::Extension => DeclKind::Extension,
        PortKind::Protocol => DeclKind::Protocol,
        PortKind::Func => DeclKind::Func,
        PortKind::Init => DeclKind::Init,
        PortKind::Deinit => DeclKind::Deinit,
        PortKind::Var => DeclKind::Var,
        PortKind::Let => DeclKind::Let,
        PortKind::Case => DeclKind::Case,
        PortKind::Typealias => DeclKind::Typealias,
        PortKind::AssociatedType => DeclKind::AssociatedType,
        PortKind::Subscript => DeclKind::Subscript,
        PortKind::Macro => DeclKind::Macro,
        PortKind::Operator | PortKind::PrecedenceGroup | PortKind::MacroExpansion => return None,
    })
}

fn token_at(tokens: &[Token], offset: usize) -> usize {
    tokens.partition_point(|token| token.start() <= offset).saturating_sub(1)
}

fn convert(
    file: &SourceFile,
    parsed: &swiftparse::parser::Parsed,
    port: &swiftparse::parser::Decl,
    kind: DeclKind,
    parent: Option<usize>,
) -> Decl {
    let tokens = &file.tokens;
    let text = file.text.as_str();
    let span_text = |span: Span| &text[span.start as usize..span.end as usize];
    let at = |offset: usize| token_at(tokens, offset);
    let keyword = at(port.keyword);
    let last = at(port.end.max(port.keyword + 1) - 1);
    let context = match port.context {
        PortContext::File => Context::File,
        PortContext::TypeBody => Context::TypeBody,
        PortContext::CodeBody => Context::CodeBody,
    };
    let attributes = parsed.attributes[port.attributes.0 as usize..port.attributes.1 as usize]
        .iter()
        .map(|attribute| {
            let first = at(attribute.range.start as usize);
            Attribute {
                name: tokens[first].text(text).to_string(),
                first,
                last: at(attribute.range.end.max(attribute.range.start + 1) as usize - 1),
            }
        })
        .collect();
    let modifiers = parsed.modifiers[port.modifiers.0 as usize..port.modifiers.1 as usize]
        .iter()
        .map(|span| {
            let text = span_text(*span);
            if text.find(char::is_whitespace).is_none() {
                text.to_owned()
            } else {
                text.chars().filter(|c| !c.is_whitespace()).collect()
            }
        })
        .collect();

    let mut name = None;
    let mut name_token = None;
    let mut names = Vec::new();
    if let Some(span) = port.name {
        let token = at(span.start as usize);
        if !matches!(kind, DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript) {
            name_token = Some(token);
            name = Some(match kind {
                DeclKind::Import => span_text(span).to_string(),
                DeclKind::Extension => span_text(span)
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '`' | '$' | ':'))
                    .collect(),
                _ => tokens[token].text(text).to_string(),
            });
        }
        if kind == DeclKind::Case {
            names.push(tokens[token].text(text).to_string());
            names.extend(port.more_names.iter().map(|span| tokens[at(span.start as usize)].text(text).to_string()));
        }
    }

    let mut body = port.body.map(|(open, close)| (at(open), at(close)));
    let mut computed = false;
    let value = port.value_start.filter(|&start| (start as usize) < port.end).map(|start| (at(start as usize), last));
    if kind.is_property() {
        if value.is_some() {
            body = None;
        } else if let Some((open, close)) = body {
            let mut after = file.code.partition_point(|&index| index as usize <= open);
            while let Some(&token) = file.code.get(after).filter(|&&token| (token as usize) < close) {
                let text = file.code_text(token);
                if file.code_token(token).kind == TokenKind::Attribute {
                    let separate_at_sign = text == "@";
                    after += 1;
                    if separate_at_sign
                        && file.code.get(after).is_some_and(|&next| {
                            matches!(file.code_token(next).kind, TokenKind::Ident | TokenKind::RawIdent)
                        })
                    {
                        after += 1;
                    }
                    while file.code.get(after).is_some_and(|&next| matches!(file.code_text(next), "." | "::"))
                        && file.code.get(after + 1).is_some_and(|&next| {
                            matches!(file.code_token(next).kind, TokenKind::Ident | TokenKind::RawIdent)
                        })
                    {
                        after += 2;
                    }
                    if file.code.get(after).is_some_and(|&next| file.code_text(next) == "(")
                        && let Some(end) =
                            file.closing(file.code[after] as usize).or_else(|| matching_paren(file, after))
                    {
                        after = file.code.partition_point(|&index| index as usize <= end);
                    }
                } else if is_accessor_prefix_modifier(text) {
                    after += 1;
                } else {
                    break;
                }
            }
            let first_inside = file.code.get(after).copied().filter(|&index| (index as usize) < close);
            computed = !first_inside.is_some_and(|inside| matches!(file.code_text(inside), "willSet" | "didSet"));
        }
    }

    Decl {
        kind,
        context,
        parent,
        children: Vec::new(),
        first: at(port.start),
        keyword,
        last,
        attributes,
        modifiers,
        name,
        name_token,
        names,
        body,
        inherits: port.inherits.map(|(start, end)| text[start..end].trim().to_string()).filter(|text| !text.is_empty()),
        type_annotation: port.type_annotation.map(|span| span_text(span).trim().to_string()),
        value,
        computed,
        bound: (0, 0),
    }
}

// A declarations-only read pairs no brackets, so an attribute's argument list is closed by counting.
fn matching_paren(file: &SourceFile, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for &token in &file.code[open..] {
        match file.code_text(token) {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    return Some(token as usize);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_accessor_prefix_modifier(text: &str) -> bool {
    is_contextual_modifier_text(text.as_bytes())
        || matches!(text, "private" | "fileprivate" | "internal" | "package" | "public" | "open" | "static" | "class")
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn token_Size_IsTwelveBytes() {
        assert_eq!(std::mem::size_of::<Token>(), 12);
    }

    #[test]
    fn lines_WithoutAnIndex_UseTheSourceOrParkedPosition() {
        let source = "// note\nlet value = 1\n";
        let offset = source.find("value").unwrap();
        let declarations = SourceFile::declarations_from(
            std::path::Path::new("A.swift"),
            "A.swift",
            source.to_string(),
            LanguageMode::Unknown,
        );
        assert_eq!(declarations.line_of(offset), 2);
        assert_eq!(declarations.line_start(offset), source.find("let").unwrap());

        let mut file = SourceFile::parse("A.swift", source.to_string());
        file.park([offset]);
        assert_eq!(file.line_of(offset), 2);
        assert_eq!(file.line_of(offset + 1), 1);
        assert_eq!(file.line_start(offset), 0);
    }

    #[test]
    fn lineEnd_WithParkedAndNonBoundaryOffsets_StaysWithinText() {
        let mut file = SourceFile::parse("A.swift", "é\nnext".to_string());
        assert_eq!(file.line_end(1), 3);
        assert_eq!(file.line_end(usize::MAX), file.text.len());

        file.park([2]);
        assert_eq!(file.line_end(2), 0);
    }

    #[test]
    fn noteDiagnostics_WithDuplicateMessages_EmitsEachOnce() {
        let mut tree = swiftparse::parser::parse_tree(b"\x01", Options::default());
        assert_eq!(tree.diagnostics.len(), 1);
        tree.diagnostics.push(tree.diagnostics[0]);
        let mut errors = Vec::new();

        note_diagnostics(&mut errors, &tree, "");

        assert_eq!(errors.len(), 1);
    }

    fn summary(source: &str) -> Vec<String> {
        let file = SourceFile::parse("Sample.swift", source.to_string());
        assert!(file.errors.is_empty(), "{:?}", file.errors);
        file.decls
            .iter()
            .map(|decl| {
                format!(
                    "{} {} {} [{}] [{}]{}",
                    decl.context.name(),
                    decl.kind.keyword(),
                    decl.name.clone().unwrap_or_default(),
                    decl.modifiers.join(","),
                    decl.attributes.iter().map(|attribute| attribute.name.clone()).collect::<Vec<_>>().join(","),
                    decl.type_annotation.as_ref().map_or_default(|annotation| format!(" : {annotation}"))
                )
            })
            .collect()
    }

    macro_rules! line_starts_of_samples {
        ($($test:ident: $sample:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let sample: &str = $sample;
                    let mut expected = vec![0];
                    expected.extend(sample.match_indices('\n').map(|(index, _)| (index + 1) as u32));

                    assert_eq!(line_starts_of(sample.as_bytes()), expected, "{sample:?}");
                }
            )*
        };
    }

    line_starts_of_samples! {
        lineStartsOf_WithNoText_MatchesAPlainScan: "",
        lineStartsOf_WithOneLetter_MatchesAPlainScan: "a",
        lineStartsOf_WithOneNewline_MatchesAPlainScan: "\n",
        lineStartsOf_WithBlankLinesBetweenLetters_MatchesAPlainScan: "a\nb\n\n\nc",
        lineStartsOf_WithMultibyteCharacters_MatchesAPlainScan: "é\n🏻\nx",
        lineStartsOf_WithThirteenShortLines_MatchesAPlainScan: &"x\n".repeat(13),
        lineStartsOf_WithSeventeenNewlines_MatchesAPlainScan: &"\n".repeat(17),
    }

    const TRICKY: &[&str] = &[
        "",
        "\n",
        "// only a comment",
        "/* unterminated",
        "func",
        "}}}",
        "{{{",
        "let a = \"\\(b) \\(\"\\(c)\")\"\n",
        "let r = #/a`b/#\nlet s = /x+/\n",
        "@MainActor final class A<T: P, U>: B where T == U { var x: [T: U] = [:]; init() {} }\n",
        "enum E { case a(@Sendable () -> Void), b(x: Int = 1) }\n",
        "#if os(macOS)\nimport AppKit\n#elseif canImport(UIKit)\nimport UIKit\n#else\n#endif\n",
        "let 👦🏻 = \"é\"\r\nlet b = 1\r\n",
        "\u{feff}#!/usr/bin/env swift\nprint(1)\n",
        "let x = a ... b ..< c >? d\nlet v = 10.14.4\n",
        "func f() { if a { if b { if c { if d { if e { g() } } } } } }\n",
        "struct S { subscript(i: Int) -> Int { get { 1 } set { } } }\n",
        "let f = { [weak self] (a: Int) async throws -> Int in a }\n",
    ];

    #[test]
    fn children_OnTrickySources_MatchAWalkOverFirstOffsets() {
        for source in TRICKY {
            let file = SourceFile::parse("A.swift", (*source).to_string());
            let syntax = &file.syntax;
            let mut seen = vec![0usize; syntax.nodes.len()];
            for index in 0..syntax.nodes.len() {
                let mut expected = Vec::new();
                let mut child = index;
                while child > syntax.nodes[index].first as usize {
                    child -= 1;
                    expected.push(child);
                    child = syntax.nodes[child].first as usize;
                }
                expected.reverse();

                let children = syntax.children(index);
                assert!(children.iter().eq(expected), "{source:?} node {index}");
                for child in children {
                    assert_eq!(syntax.parent(child), Some(index), "{source:?} node {child}");
                    seen[child] += 1;
                }
            }
            for (index, count) in seen.iter().enumerate() {
                assert_eq!(*count, usize::from(syntax.parent(index).is_some()), "{source:?} node {index}");
            }
        }
    }

    #[test]
    fn children_OfAnEmptyFile_IsEmptyAndDoesNotPanic() {
        let file = SourceFile::parse("A.swift", String::new());

        for index in 0..file.syntax.nodes.len() {
            assert!(file.syntax.children(index).iter().all(|child| child < index));
        }
    }

    fn declarations(file: &SourceFile) -> Vec<String> {
        file.decls
            .iter()
            .filter(|decl| decl.context != Context::CodeBody)
            .map(|decl| {
                let parent = decl.parent.and_then(|parent| file.decls[parent].name.clone()).unwrap_or_default();
                let body = decl.body.map(|(open, close)| (file.tokens[open].start, file.tokens[close].start));
                format!("{} {} {parent} {body:?}", decl.kind.keyword(), decl.name.clone().unwrap_or_default())
            })
            .collect()
    }

    #[test]
    fn declarationsFrom_WithAnAccessorAttributeThatTakesArguments_ReadsThePropertyAsTheWholeParseDoes() {
        let source = "struct S {\n  var a: Int { @inline(__always) get { 1 } }\n  var b: Int { @available(*, deprecated) willSet { } }\n}\n";
        let path = std::path::Path::new("A.swift");
        let full = SourceFile::read_from(path, "A.swift", source.to_string(), LanguageMode::Unknown);
        let skipped = SourceFile::declarations_from(path, "A.swift", source.to_string(), LanguageMode::Unknown);

        let computed =
            |file: &SourceFile| -> Vec<bool> { file.decls.iter().skip(1).map(|decl| decl.computed).collect() };
        assert_eq!(computed(&skipped), computed(&full));
        assert_eq!(computed(&full), [true, false]);
    }

    #[test]
    fn declarationsFrom_WithBodies_KeepsEveryDeclarationOutsideThem() {
        let source = "protocol P { func f() -> Int }\nstruct S: P {\n  var a: Int { get { struct Hidden {}; return 1 } set { } }\n  var b: Int { 2 }\n  let c = { struct InClosure {}; return 3 }()\n  init() { func local() {} }\n  func f() -> Int { if a > 0 { return \"\\(a)\".count } else { return 0 } }\n  deinit { }\n  subscript(i: Int) -> Int { get { i } }\n}\nextension S { class Inner: NSObject { override init() { super.init() } } }\n";
        let path = std::path::Path::new("A.swift");
        let full = SourceFile::read_from(path, "A.swift", source.to_string(), LanguageMode::Unknown);
        let skipped = SourceFile::declarations_from(path, "A.swift", source.to_string(), LanguageMode::Unknown);

        assert!(full.errors.is_empty() && skipped.errors.is_empty(), "{:?} {:?}", full.errors, skipped.errors);
        assert_eq!(declarations(&skipped), declarations(&full));
        let names = |file: &SourceFile| -> Vec<String> {
            file.decls
                .iter()
                .filter(|decl| decl.context == Context::CodeBody)
                .filter_map(|decl| decl.name.clone())
                .collect()
        };
        assert_eq!(names(&full), ["Hidden", "InClosure", "local"]);
        assert_eq!(names(&skipped), ["InClosure"]);
    }

    #[test]
    fn declarationsFrom_WithABraceInABareSlashRegex_ReadsTheBodyInFull() {
        let source = "func f() -> Bool { let r = /\\}/\n  return \"}\".contains(r) }\nstruct After { func g() {} }\n";
        let path = std::path::Path::new("A.swift");
        let full = SourceFile::read_from(path, "A.swift", source.to_string(), LanguageMode::Swift6);
        let skipped = SourceFile::declarations_from(path, "A.swift", source.to_string(), LanguageMode::Swift6);

        assert!(full.errors.is_empty(), "{:?}", full.errors);
        assert!(skipped.errors.is_empty(), "{:?}", skipped.errors);
        assert_eq!(declarations(&skipped), declarations(&full));
        assert!(skipped.decls.iter().any(|decl| decl.name.as_deref() == Some("After")));
    }

    #[test]
    fn parent_OfADeclarationInADefaultArgument_IsTheFunction() {
        let source = "struct S {\n  func f(_ g: () -> Int = { let a = 1; return a }) {}\n  init(_ g: () -> Int = { let b = 1; return b }) {}\n  subscript(_ g: () -> Int = { let c = 1; return c }) -> Int { 0 }\n}\nenum E {\n  case x(_ g: () -> Int = { let d = 1; return d })\n}\n";
        let file = SourceFile::parse("A.swift", source.to_string());

        assert!(file.errors.is_empty(), "{:?}", file.errors);
        let parent_of = |name: &str| {
            let decl = file.decls.iter().find(|decl| decl.name.as_deref() == Some(name)).unwrap();
            file.decls[decl.parent.unwrap()].kind.keyword()
        };
        assert_eq!(["a", "b", "c", "d"].map(parent_of), ["func", "init", "subscript", "case"]);
    }

    const NESTED_IF: &str = "import Top\n#if os(macOS)\nimport Mac\n#if DEBUG\nlet debugMac = 1\n#else\nlet releaseMac = 2\n#endif\n#elseif os(iOS)\nimport Phone\n#else\nimport Other\n#endif\nlet after = 3\n";

    fn span(needle: &str) -> std::ops::Range<usize> {
        let start = NESTED_IF.find(needle).unwrap_or_else(|| panic!("{needle} not in the source"));
        start..start + needle.len()
    }

    fn clause_position(file: &SourceFile, needle: &str) -> Option<(usize, usize)> {
        file.syntax.clause_at(span(needle)).map(|at| (at.config, at.position))
    }

    #[test]
    fn clauseAt_InNestedIfs_FindsTheInnermostClause() {
        let file = SourceFile::parse("A.swift", NESTED_IF.to_string());
        let configs: Vec<usize> = file.syntax.of_kind(NodeKind::IfConfigDecl).collect();
        let (inner, outer) = (configs[0], configs[1]);

        assert_eq!(clause_position(&file, "Top"), None);
        assert_eq!(clause_position(&file, "after"), None);
        assert_eq!(clause_position(&file, "Mac"), Some((outer, 0)));
        assert_eq!(clause_position(&file, "debugMac"), Some((inner, 0)));
        assert_eq!(clause_position(&file, "releaseMac"), Some((inner, 1)));
        assert_eq!(clause_position(&file, "Phone"), Some((outer, 1)));
        assert_eq!(clause_position(&file, "Other"), Some((outer, 2)));
        assert_eq!(clause_position(&file, "#elseif"), Some((outer, 1)));
        assert_eq!(clause_position(&file, "Mac\n#if DEBUG\nlet debugMac"), Some((outer, 0)));
        assert_eq!(clause_position(&file, "Mac\n#if DEBUG\nlet debugMac = 1\n#else\nlet releaseMac"), Some((outer, 0)));
    }

    #[test]
    fn exclusiveClauses_AcrossClausesOfOneIf_NamesBothClauses() {
        let file = SourceFile::parse("A.swift", NESTED_IF.to_string());
        let configs: Vec<usize> = file.syntax.of_kind(NodeKind::IfConfigDecl).collect();
        let (inner, outer) = (configs[0], configs[1]);
        let positions = |a: &str, b: &str| {
            file.syntax
                .exclusive_clauses(span(a), span(b))
                .map(|(left, right)| (left.config, left.position, right.config, right.position))
        };

        assert_eq!(positions("Mac", "Phone"), Some((outer, 0, outer, 1)));
        assert_eq!(positions("Other", "Mac"), Some((outer, 2, outer, 0)));
        assert_eq!(positions("debugMac", "releaseMac"), Some((inner, 0, inner, 1)));
        assert_eq!(positions("debugMac", "Phone"), Some((outer, 0, outer, 1)));
        assert_eq!(positions("Phone", "releaseMac"), Some((outer, 1, outer, 0)));
    }

    #[test]
    fn exclusiveClauses_WhenBothCanBeActive_IsNone() {
        let file = SourceFile::parse("A.swift", NESTED_IF.to_string());
        let exclusive = |a: &str, b: &str| file.syntax.exclusive_clauses(span(a), span(b));

        assert_eq!(exclusive("Mac", "debugMac"), None);
        assert_eq!(exclusive("debugMac", "Mac"), None);
        assert_eq!(exclusive("Mac", "Mac"), None);
        assert_eq!(exclusive("Top", "Mac"), None);
        assert_eq!(exclusive("Mac", "Top"), None);
        assert_eq!(exclusive("Mac", "after"), None);
        assert_eq!(exclusive("Top", "after"), None);
        assert_eq!(exclusive("Mac", "Phone\n#else\nimport Other"), None);
        assert_eq!(exclusive("Mac", "#endif\nlet after"), None);
    }

    #[test]
    fn clauseAt_WithoutEndif_ReachesTheEndOfTheFile() {
        let source = "#if A\nimport One\n#else\nimport Two\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let at = |needle: &str| {
            let start = source.find(needle).unwrap_or_default();
            file.syntax.clause_at(start..start + needle.len()).map(|at| at.position)
        };

        assert_eq!(at("One"), Some(0));
        assert_eq!(at("Two"), Some(1));
    }

    #[test]
    fn clauseAt_WithoutAnyIf_IsNone() {
        let file = SourceFile::parse("A.swift", "import A\n#endif\nimport B\n".to_string());

        assert_eq!(file.syntax.clause_at(0..1), None);
        assert_eq!(file.syntax.exclusive_clauses(0..1, 20..21), None);
    }

    #[test]
    fn lineEnd_WithEveryKindOfLineBreak_EndsPastTheBreak() {
        let file = SourceFile::parse("A.swift", "a\rb\r\nc\nd".to_string());

        let ends: Vec<usize> = [0, 1, 2, 3, 4, 5, 6, 7, 8].into_iter().map(|offset| file.line_end(offset)).collect();

        assert_eq!(ends, [2, 2, 5, 5, 5, 7, 7, 8, 8]);
    }

    #[test]
    fn lineOfAndPosition_OnTrickySources_AgreeWithACharacterCountAtEveryOffset() {
        for source in TRICKY {
            let file = SourceFile::parse("A.swift", (*source).to_string());
            for offset in 0..=source.len() + 2 {
                let floor = source.floor_char_boundary(offset);
                let start = source[..floor].rfind('\n').map_or(0, |at| at + 1);
                let line = source[..floor].matches('\n').count() + 1;
                let mark =
                    if line == 1 { source[start..floor].chars().take_while(|&c| c == '\u{feff}').count() } else { 0 };
                let column = source[start..floor].chars().count() + 1 - mark;

                assert_eq!(file.position(offset), (line, column), "{source:?} {offset}");
                assert_eq!(file.line_of(floor), line, "{source:?} {offset}");
            }
        }
    }

    #[test]
    fn lineOfAndPosition_AtEveryOffset_AgreeWithACharacterCount() {
        let text = "let a = 1\nlet 👦🏻 = \"é\"\n\nx";
        let file = SourceFile::parse("A.swift", text.to_string());
        for offset in 0..=text.len() {
            let floor = text.floor_char_boundary(offset);
            let start = text[..floor].rfind('\n').map_or(0, |at| at + 1);
            let line = text[..floor].matches('\n').count() + 1;
            let column = text[start..floor].chars().count() + 1;

            assert_eq!(file.position(offset), (line, column), "{offset}");
            assert_eq!(file.line_of(offset), line, "{offset}");
        }
    }

    #[test]
    fn parse_WithTypeAndMembers_ReadsEachMember() {
        let source = r#"
import Foundation

@MainActor
final class SampleViewModel: ObservableObject, SampleProtocol {
  private( set ) var isLoading: Bool = false
  let name = "x"
  var count: Int { items.count }
  init(name: String) { self.name = name }
  func load() async throws {
    let local = 1
  }
  private func helper() -> Int { 1 }
}
"#;

        let found = summary(source);

        assert_eq!(
            found,
            vec![
                "file import Foundation [] []",
                "file class SampleViewModel [final] [@MainActor]",
                "type var isLoading [private(set)] [] : Bool",
                "type let name [] []",
                "type var count [] [] : Int",
                "type init  [] []",
                "type func load [] []",
                "code let local [] []",
                "type func helper [private] []",
            ]
        );
    }

    #[test]
    fn parse_WithEnumCasesAndSwitch_KeepsSwitchCasesOut() {
        let source = r#"
enum Mode: Int {
  case one, two
  case three(Int)

  func label() -> String {
    switch self {
    case .one: return "1"
    default: return "x"
    }
  }
}
"#;

        let file = SourceFile::parse("Mode.swift", source.to_string());

        let cases: Vec<_> =
            file.decls.iter().filter(|decl| decl.kind == DeclKind::Case).map(|decl| decl.names.clone()).collect();
        assert_eq!(cases, vec![vec!["one".to_string(), "two".to_string()], vec!["three".to_string()]]);
        assert_eq!(file.decls[0].inherits.as_deref(), Some("Int"));
    }

    #[test]
    fn parse_WithOpenCallInSwitch_ReadsNoDeclaration() {
        let source = "func g(k: Int) {\n  switch k {\n  case 1: return open(content: 1, in: 2)\n  default: open(content: 2, in: 3)\n  }\n}\n";

        let found = summary(source);

        assert_eq!(found, vec!["file func g [] []"]);
    }

    #[test]
    fn parse_WithLocalNonisolatedType_ReadsItInCode() {
        let source = "func f() {\n  // Arrange\n  nonisolated struct Failure: Error {}\n  let x = 1\n}\n";

        let found = summary(source);

        assert_eq!(found, vec!["file func f [] []", "code struct Failure [nonisolated] []", "code let x [] []"]);
    }

    #[test]
    fn parse_WithObserversAndComputed_TellsStoredFromComputed() {
        let source =
            "struct S {\n  var a: Int = 0 {\n    didSet { print(a) }\n  }\n  var b: Int {\n    get { 1 }\n  }\n}\n";

        let file = SourceFile::parse("S.swift", source.to_string());

        let stored: Vec<_> = file
            .decls
            .iter()
            .filter(|decl| decl.kind.is_property())
            .map(|decl| (decl.name.clone().unwrap(), decl.computed))
            .collect();
        assert_eq!(stored, vec![("a".to_string(), false), ("b".to_string(), true)]);
    }

    #[test]
    fn parse_WithAttributedObserver_RecognizesStoredProperty() {
        let file = SourceFile::parse(
            "S.swift",
            "struct S { var x: Int { @inline(__always) mutating didSet {} } }".to_string(),
        );

        assert!(file.errors.is_empty(), "{:?}", file.errors);
        let property = file.decls.iter().find(|decl| decl.name.as_deref() == Some("x")).unwrap();
        assert!(!property.computed, "{:?}", file.code.iter().map(|&token| file.code_text(token)).collect::<Vec<_>>());
    }

    #[test]
    fn parse_WithAwaitCondition_ReadsTheFunctionBodyOnce() {
        let source = "func h() async {\n  while await !flag.value { await Task.yield() }\n  let after = 1\n}\n";

        let found = summary(source);

        assert_eq!(found, vec!["file func h [] []", "code let after [] []"]);
    }

    #[test]
    fn parse_WithMultilineSignature_FindsTheBody() {
        let source = "struct T {\n  func make(\n    a: Int,\n    b: Int\n  ) -> Int\n    where A: B\n  {\n    a\n  }\n  var after = 1\n}\n";

        let found = summary(source);

        assert_eq!(found, vec!["file struct T [] []", "type func make [] []", "type var after [] []"]);
    }

    #[test]
    fn parse_WithGenericReturnTypeOverLines_KeepsLocalsInTheBody() {
        let source = "actor A {\n  func call() async -> Result<\n    Int, Error\n  > {\n    let running: Int\n    return .success(running)\n  }\n}\n";

        let found = summary(source);

        assert_eq!(found, vec!["file actor A [] []", "type func call [] []", "code let running [] [] : Int"]);
    }

    #[test]
    fn parse_WithOptionalAtLineEnd_EndsTheProperty() {
        let source = "final class M {\n  var errorToThrow: (any Error)?\n  private let repository: any RepositoryProtocol\n  var items: [Int]!\n  var next = 1\n}\n";

        let found = summary(source);

        assert_eq!(
            found,
            vec![
                "file class M [final] []",
                "type var errorToThrow [] [] : (any Error)?",
                "type let repository [private] [] : any RepositoryProtocol",
                "type var items [] [] : [Int]!",
                "type var next [] []",
            ]
        );
    }

    #[test]
    fn parse_WithNameWrappedAfterFunc_KeepsLocalsInTheBody() {
        let source = "struct T {\n  @Test\n  func\n    longName_WhenWrapped_StaysOneFunction()\n  {\n    let center = 1\n    _ = center\n  }\n}\n";

        let file = SourceFile::parse("Sample.swift", source.to_string());

        let parent = file.decls.iter().find(|decl| decl.name.as_deref() == Some("center")).map(|decl| decl.parent);
        assert_eq!(parent, Some(Some(1)));
    }

    #[test]
    fn parse_WithUnbalancedBraces_ReportsAnError() {
        let file = SourceFile::parse("Broken.swift", "func broken( {\n".to_string());

        assert!(file.has_errors());
    }

    #[test]
    fn parse_WithConditionBindingOnItsOwnLine_ReadsNoDeclaration() {
        let source = "func f() {\n  guard\n    let window,\n    let index = list.firstIndex(where: { $0 === window })\n  else { return }\n  let after = index\n}\n";

        let found = summary(source);

        assert_eq!(found, vec!["file func f [] []", "code let after [] []"]);
    }

    #[test]
    fn parse_WithClosureInInitializer_ReadsItsLocalsAsCode() {
        let source =
            "enum E {\n  static let table: [Int] = {\n    let levels = [1, 2]\n    return levels\n  }()\n  case a\n}\n";

        let file = SourceFile::parse("E.swift", source.to_string());

        let levels = file.decls.iter().find(|decl| decl.name.as_deref() == Some("levels")).unwrap();
        assert_eq!((levels.context, levels.parent), (Context::CodeBody, Some(1)));
        assert_eq!(file.decls[1].type_annotation.as_deref(), Some("[Int]"));
    }

    #[test]
    fn parse_WithGenericParameterConstraint_ReadsTheInheritanceAfterIt() {
        let source = "struct Host<Content: View>: View {\n  let content: Content\n}\n";

        let file = SourceFile::parse("Host.swift", source.to_string());

        assert_eq!(file.decls[0].inherits.as_deref(), Some("View"));
    }

    #[test]
    fn parse_WithAsyncLet_ReadsTheLocalWithItsModifier() {
        let source = "func f() async {\n  async let reply = request()\n  _ = await reply\n}\n";

        let found = summary(source);

        assert_eq!(found, vec!["file func f [] []", "code let reply [async] []"]);
    }

    fn kinds(source: &str) -> Vec<(TokenKind, String)> {
        let file = SourceFile::parse("Sample.swift", source.to_string());
        assert!(file.errors.is_empty(), "{:?}", file.errors);
        file.tokens.iter().map(|token| (token.kind, token.text(source).to_string())).collect()
    }

    #[test]
    fn interpolations_ReadTheSameCodeTokensAsTheParseOfTheWholeFile() {
        let source = "// header \\(x)\nfunc f() -> String {\n  let a = \"a\\(g(\"b\\(UUID().uuidString)c\", 1))d\\(x)\"\n  let b = #\"\\#(h[0]) \\(no)\"#\n  let c = \"\"\"\n    \\(k(\n      y, // note\n      z /* z */\n    ))\n    \"\"\"\n  return \"\\({ let q = 1; return q > 0 ? \"\\(q)\" : nil }() ?? \"\")\" + a + b + c\n}\n";
        let file = SourceFile::parse("Sample.swift", source.to_string());
        assert!(file.errors.is_empty(), "{:?}", file.errors);
        let src = source.as_bytes();
        let tree = swiftparse::parser::parse_tree(src, parse_options("Sample.swift", file.parsed_in));
        let text = |tokens: &[Token]| -> Vec<String> {
            tokens.iter().filter(|token| !token.is_comment()).map(|token| token.text(source).to_string()).collect()
        };

        let interpolations = file.interpolations();

        assert_eq!(interpolations.len(), 7);
        for interpolation in &interpolations {
            let open =
                interpolation.start + 1 + src[interpolation.start + 1..].iter().take_while(|&&b| b == b'#').count();
            let inside: Vec<PortToken> = tree
                .tokens
                .iter()
                .copied()
                .filter(|token| token.start as usize > open && (token.end as usize) < interpolation.end)
                .collect();
            let expected = token_stream(src, &inside, &[], StreamMode::TokensOnly).tokens;
            assert_eq!(
                text(&interpolation.tokens),
                text(&expected),
                "{}",
                &source[interpolation.start..interpolation.end]
            );
        }
        let comments: Vec<String> = interpolations
            .iter()
            .flat_map(|interpolation| interpolation.tokens.iter().filter(|token| token.is_comment()))
            .map(|token| token.text(source).to_string())
            .collect();
        assert_eq!(comments, ["// note", "/* z */"]);
    }

    #[test]
    fn tokens_WithInterpolatedString_KeepsOneToken() {
        let tokens = kinds(r#"let s = "a \(f("x)")) b""#);

        assert_eq!(tokens.last().unwrap(), &(TokenKind::String, r#""a \(f("x)")) b""#.to_string()));
        assert_eq!(tokens.len(), 4);
    }

    #[test]
    fn tokens_WithRawAndMultilineStrings_KeepsEachAsOneToken() {
        let source = "let a = #\"x\"y\"#\nlet b = \"\"\"\nline \"quoted\"\n\"\"\"\n";

        let strings: Vec<_> = kinds(source).into_iter().filter(|(kind, _)| *kind == TokenKind::String).collect();

        assert_eq!(strings.len(), 2);
        assert_eq!(strings[0].1, "#\"x\"y\"#");
    }

    #[test]
    fn tokens_WithNestedBlockComment_EndsAtTheOuterClose() {
        let tokens = kinds("/* a /* b */ c */ let x = 1");

        assert_eq!(tokens[0], (TokenKind::BlockComment, "/* a /* b */ c */".to_string()));
        assert_eq!(tokens[1], (TokenKind::Ident, "let".to_string()));
    }

    #[test]
    fn tokens_WithCommentKinds_TellsDocFromPlain() {
        let tokens = kinds("// a\n/// b\n//// c\n/** d */\n/* e */\nlet x = 1\n");

        let found: Vec<_> = tokens.iter().take(5).map(|(kind, _)| *kind).collect();

        assert_eq!(
            found,
            vec![
                TokenKind::LineComment,
                TokenKind::DocLineComment,
                TokenKind::LineComment,
                TokenKind::DocBlockComment,
                TokenKind::BlockComment
            ]
        );
    }

    #[test]
    fn tokens_WithAttributesAndPound_KeepsTheirNames() {
        let tokens = kinds("@MainActor func f() {\n#if DEBUG\n  #expect(`default`)\n#endif\n}\n");

        let found: Vec<_> = tokens
            .iter()
            .filter(|(kind, _)| matches!(kind, TokenKind::Attribute | TokenKind::Pound | TokenKind::RawIdent))
            .map(|(kind, text)| (*kind, text.as_str()))
            .collect();

        assert_eq!(
            found,
            vec![
                (TokenKind::Attribute, "@MainActor"),
                (TokenKind::Pound, "#if"),
                (TokenKind::Pound, "#expect"),
                (TokenKind::RawIdent, "`default`"),
                (TokenKind::Pound, "#endif"),
            ]
        );
    }

    #[test]
    fn tokens_WithLines_MarksTheFirstTokenOfEachLine() {
        let file = SourceFile::parse("Sample.swift", "let a = b // c\n  /* d\n */ let e = 1\n".to_string());

        let first: Vec<_> = file.tokens.iter().map(|token| (token.text(&file.text), token.first_on_line)).collect();

        assert_eq!(
            first,
            vec![
                ("let", true),
                ("a", false),
                ("=", false),
                ("b", false),
                ("// c", false),
                ("/* d\n */", true),
                ("let", false),
                ("e", false),
                ("=", false),
                ("1", false),
            ]
        );
    }

    #[test]
    fn tokens_WithRegexLiterals_KeepsEachAsOneToken() {
        let source = "let s = !#/a`b/#.isEmpty\n";

        let found: Vec<_> = kinds(source)
            .into_iter()
            .filter(|(kind, _)| matches!(kind, TokenKind::Regex | TokenKind::Operator))
            .collect();

        assert_eq!(
            found,
            vec![
                (TokenKind::Operator, "=".to_string()),
                (TokenKind::Operator, "!".to_string()),
                (TokenKind::Regex, "#/a`b/#".to_string()),
            ]
        );
    }

    #[test]
    fn tokens_WithNestedGenerics_SplitsTheClosingAngles() {
        let file = SourceFile::parse("Sample.swift", "let a: [Array<Set<Int>>] = []\n".to_string());

        let texts: Vec<_> = file.tokens.iter().map(|token| token.text(&file.text)).collect();
        let open = texts.iter().position(|text| *text == "[").unwrap();

        assert_eq!(texts[9..12], [">", ">", "]"]);
        assert_eq!(file.closing(open), Some(11));
    }

    #[test]
    fn tokens_WithCommentsAndInterpolation_PairOnlyEmittedBrackets() {
        let source = r#"@available(*, deprecated) func f() { print(/* ] */ "\(g([1]))") }"#;
        let file = SourceFile::parse("Sample.swift", source.to_string());
        assert!(file.errors.is_empty(), "{:?}", file.errors);
        assert_eq!(file.closing.len(), file.tokens.len());

        let pairs: Vec<_> =
            (0..file.tokens.len()).filter_map(|open| file.closing(open).map(|close| (open, close))).collect();

        assert_eq!(pairs, [(1, 5), (8, 9), (10, 16), (12, 15)]);
    }

    #[test]
    fn tokens_WithUnterminatedString_ReportsIt() {
        let file = SourceFile::parse("Sample.swift", "let s = \"abc\nlet t = 1\n".to_string());

        assert!(file.errors.iter().any(|error| error.contains("unterminated string literal")), "{:?}", file.errors);
    }

    #[test]
    fn ofKind_ForEveryKind_ListsWhatAFullWalkFinds() {
        let source = "struct S {\n  func f(a: [Int]) -> (Int, Int, Int) {\n    let g = { (x: Int) in x }\n    if a.isEmpty { return (1, 2, g(3)) }\n    return a.map { ($0, $0, $0) }[0]\n  }\n}\n";

        let file = SourceFile::parse("S.swift", source.to_string());

        let syntax = &file.syntax;
        let mut seen = 0;
        for node in &syntax.nodes {
            let walked: Vec<usize> = (0..syntax.nodes.len()).filter(|&index| syntax.kind(index) == node.kind).collect();
            assert_eq!(syntax.of_kind(node.kind).collect::<Vec<_>>(), walked, "{:?}", node.kind);
            seen += walked.len();
        }
        assert!(seen >= syntax.nodes.len());
        let pair = [NodeKind::ClosureExpr, NodeKind::TupleExpr];
        let walked: Vec<usize> = (0..syntax.nodes.len()).filter(|&index| pair.contains(&syntax.kind(index))).collect();
        assert_eq!(syntax.of_kinds(&pair), walked);
        assert_eq!(Syntax::default().of_kind(NodeKind::ClosureExpr).count(), 0);
    }

    #[test]
    fn ofKindWithin_ForEveryNodeAndKind_ListsTheDescendantsOfThatKind() {
        let source = "struct S {\n  func f(a: [Int]) -> (Int, Int, Int) {\n    let g = { (x: Int) in { x }() }\n    if a.isEmpty { return (1, 2, g(3)) }\n    return a.map { ($0, $0, $0) }[0]\n  }\n}\n";

        let file = SourceFile::parse("S.swift", source.to_string());

        let syntax = &file.syntax;
        for ancestor in 0..syntax.nodes.len() {
            for node in &syntax.nodes {
                let walked: Vec<usize> =
                    syntax.descendants(ancestor).filter(|&index| syntax.kind(index) == node.kind).collect();
                assert_eq!(
                    syntax.of_kind_within(node.kind, ancestor).collect::<Vec<_>>(),
                    walked,
                    "{ancestor} {:?}",
                    node.kind
                );
            }
        }
    }

    #[test]
    fn syntax_integration_edge_cases_doc_comment_cr_and_module_selector_extension() {
        let doc = SourceFile::parse("Doc.swift", "/*** banner */\n/**/\n/** doc */\nlet x = 1\n".to_string());
        let comments: Vec<_> = doc
            .tokens
            .iter()
            .filter(|t| {
                matches!(
                    t.kind,
                    TokenKind::LineComment
                        | TokenKind::DocLineComment
                        | TokenKind::BlockComment
                        | TokenKind::DocBlockComment
                )
            })
            .map(|t| t.kind)
            .collect();
        assert_eq!(comments, [TokenKind::BlockComment, TokenKind::BlockComment, TokenKind::DocBlockComment]);

        let cr = SourceFile::parse("CR.swift", "let a = 1\rlet b = 2\r\nlet c = 3\n".to_string());
        assert_eq!(cr.line_starts.len(), 4);
        assert!(cr.tokens.iter().any(|t| t.text(&cr.text) == "let" && t.first_on_line));
        assert_eq!(cr.tokens.iter().filter(|t| t.text(&cr.text) == "let" && t.first_on_line).count(), 3);

        let ext = SourceFile::parse(
            "Ext.swift",
            "extension MyModule::Foo {}\nextension MyModule::Bar<Int>: Sendable {}\n".to_string(),
        );
        let names: Vec<_> = ext.decls.iter().filter_map(|d| d.name.as_deref()).collect();
        assert_eq!(names, ["MyModule::Foo", "MyModule::Bar"]);
    }

    #[test]
    fn releaseTree_ClearsPlacesAlongsideOtherTreeBuffers() {
        let mut file = SourceFile::parse("A.swift", "struct S { func f() -> Int { 1 } }\n".to_string());
        assert!(!file.places.is_empty());

        file.release_tree();

        assert!(file.places.is_empty());
        assert_eq!(file.places.capacity(), 0);
        assert!(file.tokens.is_empty());
        assert!(file.syntax.nodes.is_empty());
    }
}
