// Ported from swiftlang/swift lib/Parse/Parser.cpp (swift-6.4.2-RELEASE) and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::lexer::{Lexer, LexerState};
use crate::swiftparse::token::{Tok, Token};
use crate::swiftparse::tree::{Mark, Node, NodeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclKind {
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
    Operator,
    PrecedenceGroup,
    MacroExpansion,
}

impl DeclKind {
    pub(crate) const COUNT: usize = Self::MacroExpansion as usize + 1;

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
            Self::Operator => "operator",
            Self::PrecedenceGroup => "precedencegroup",
            Self::MacroExpansion => "macroexpansion",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Context {
    File,
    TypeBody,
    CodeBody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Attribute {
    pub range: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct Decl {
    pub kind: DeclKind,
    pub context: Context,
    pub parent: Option<usize>,
    pub start: usize,
    pub keyword: usize,
    pub end: usize,
    pub attributes: (u32, u32),
    pub modifiers: (u32, u32),
    pub name: Option<Span>,
    pub more_names: Vec<Span>,
    pub type_annotation: Option<Span>,
    pub value_start: Option<u32>,
    pub body: Option<(usize, usize)>,
    pub inherits: Option<(usize, usize)>,
    pub(crate) mark: Mark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CtxKind {
    Module,
    TopLevelCode,
    Nominal(DeclKind),
    Extension,
    Function { is_init: bool, is_coroutine: bool },
    Closure,
    Initializer,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Ctx {
    pub kind: CtxKind,
    pub decl: Option<usize>,
}

impl Ctx {
    pub(crate) fn output_context(&self) -> Context {
        match self.kind {
            CtxKind::Module => Context::File,
            CtxKind::Nominal(_) | CtxKind::Extension => Context::TypeBody,
            _ => Context::CodeBody,
        }
    }

    pub(crate) fn is_local(&self) -> bool {
        matches!(self.kind, CtxKind::TopLevelCode | CtxKind::Function { .. } | CtxKind::Closure | CtxKind::Initializer)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Position {
    tok: Token,
    lexer: LexerState,
    prev_end: u32,
    prev_token: u32,
    decls: u32,
    nodes: u32,
    tokens: u32,
    attributes: u32,
    modifiers: u32,
    errors: u32,
    first_error: Option<usize>,
    lexer_diagnostics: u32,
    lexer_comments: u32,
    clause_depth: Option<u32>,
}

pub(crate) struct Parser<'a> {
    pub src: &'a [u8],
    pub(crate) l: Lexer<'a>,
    pub(crate) tok: Token,
    pub(crate) prev_end: u32,
    pub(crate) prev_token: u32,
    pub decls: Vec<Decl>,
    pub(crate) ctx: Ctx,
    pub(crate) in_binding_pattern: bool,
    pub(crate) pattern_introducer: bool,
    pub(crate) immutable_pattern: bool,
    pub(crate) for_each_pattern: bool,
    pub(crate) clause_depth: Option<u32>,
    pub(crate) bound_names: Option<Vec<(u32, u32)>>,
    pub(crate) in_pound_if_environment: bool,
    pub(crate) in_pound_line_environment: bool,
    pub(crate) in_swift_key_path: bool,
    pub(crate) parsing_type: bool,
    pub(crate) type_mode_matters: bool,
    pub(crate) inheritance_entry: bool,
    pub(crate) allow_top_level_code: bool,
    pub(crate) bare_slash_regex: bool,
    pub(crate) swift6: bool,
    pub(crate) skip_bodies: bool,
    pub(crate) slash_seen: Option<bool>,
    pub(crate) depth: u16,
    pub errors: u32,
    pub first_error: Option<usize>,
    pub stats: Stats,
    pub(crate) tree: bool,
    pub nodes: Vec<Node>,
    pub tokens: Vec<Token>,
    pub(crate) decl_mark: Mark,
    pub attributes: Vec<Attribute>,
    pub modifiers: Vec<Span>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Stats {
    pub lookaheads: u64,
    pub interpolations: u64,
}

impl<'a> Parser<'a> {
    pub(crate) fn new_at(src: &'a [u8], offset: usize, allow_top_level_code: bool, keep_comments: bool) -> Self {
        let mut l = Lexer::new_at(src, offset, keep_comments);
        let tok = l.lex();
        Parser {
            src,
            l,
            tok,
            prev_end: offset as u32,
            prev_token: 0,
            decls: Vec::new(),
            ctx: Ctx { kind: CtxKind::Module, decl: None },
            in_binding_pattern: false,
            pattern_introducer: false,
            immutable_pattern: false,
            for_each_pattern: false,
            clause_depth: None,
            bound_names: None,
            in_pound_if_environment: false,
            in_pound_line_environment: false,
            in_swift_key_path: false,
            parsing_type: false,
            type_mode_matters: false,
            inheritance_entry: false,
            allow_top_level_code,
            bare_slash_regex: false,
            swift6: false,
            skip_bodies: false,
            slash_seen: None,
            depth: 0,
            errors: 0,
            first_error: None,
            stats: Stats::default(),
            tree: false,
            nodes: Vec::new(),
            tokens: Vec::new(),
            decl_mark: Mark::default(),
            attributes: Vec::new(),
            modifiers: Vec::new(),
        }
    }

    pub(crate) const MAX_RECURSION_DEPTH: u16 = 256;

    #[inline]
    pub(crate) fn with_depth<T>(&mut self, fallback: T, f: impl FnOnce(&mut Self) -> T) -> T {
        if self.depth >= Self::MAX_RECURSION_DEPTH {
            self.error();
            if !self.is(Tok::Eof) {
                self.consume_token();
            }
            return fallback;
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    #[inline(always)]
    pub(crate) fn mark(&self) -> Mark {
        Mark { node: self.nodes.len() as u32, start: self.tok.start, token: self.tokens.len() as u32 }
    }

    #[inline(always)]
    pub(crate) fn node(&mut self, mark: Mark, kind: NodeKind) {
        if self.tree {
            self.nodes.push(Node {
                kind,
                start: mark.start,
                end: self.prev_end.max(mark.start),
                first: mark.node,
                token_from: mark.token,
                token_to: self.prev_token.max(mark.token),
            });
        }
    }

    #[inline]
    pub(crate) fn text(&self, token: &Token) -> &'a [u8] {
        &self.src[token.start as usize..token.end as usize]
    }

    #[inline]
    pub(crate) fn tok_text(&self) -> &'a [u8] {
        self.text(&self.tok)
    }

    #[inline]
    pub(crate) fn is(&self, kind: Tok) -> bool {
        self.tok.kind == kind
    }

    #[inline]
    pub(crate) fn is_ckw(&self, keyword: &str) -> bool {
        self.tok.is_contextual_keyword(self.src, keyword)
    }

    #[inline]
    pub(crate) fn ckw(&self, token: &Token, keyword: &str) -> bool {
        token.is_contextual_keyword(self.src, keyword)
    }

    #[inline]
    pub(crate) fn peek(&self) -> Token {
        *self.l.peek_next_token()
    }

    pub(crate) fn error(&mut self) -> bool {
        self.errors += 1;
        if self.first_error.is_none() {
            self.first_error = Some(self.tok.start as usize);
        }
        false
    }

    #[inline]
    pub(crate) fn consume_token(&mut self) -> usize {
        let start = self.tok.start as usize;
        self.prev_end = self.tok.end;
        if self.tree {
            self.tokens.push(self.tok);
            self.prev_token = self.tokens.len() as u32;
        } else if self.slash_seen == Some(false) && self.tok.is_any_operator() && self.text(&self.tok).contains(&b'/') {
            self.slash_seen = Some(true);
        }
        let consumed = self.tok.kind;
        self.tok = self.l.lex();
        if let Some(depth) = self.clause_depth.as_mut() {
            match consumed {
                Tok::PoundIf => *depth += 1,
                Tok::PoundEndif => *depth = depth.saturating_sub(1),
                _ => {}
            }
            self.end_clause_at_directive();
        }
        start
    }

    pub(crate) fn end_clause_at_directive(&mut self) {
        if self.clause_depth == Some(0) && matches!(self.tok.kind, Tok::PoundElse | Tok::PoundElseif | Tok::PoundEndif)
        {
            self.tok.kind = Tok::Eof;
        }
    }

    pub(crate) fn reopen_clause_directive(&mut self) {
        if self.tok.kind == Tok::Eof && (self.tok.start as usize) < self.src.len() {
            self.tok.kind = match self.tok_text() {
                b"#else" => Tok::PoundElse,
                b"#elseif" => Tok::PoundElseif,
                _ => Tok::PoundEndif,
            };
        }
    }

    #[inline]
    pub(crate) fn consume_if(&mut self, kind: Tok) -> bool {
        if self.tok.kind == kind {
            self.consume_token();
            return true;
        }
        false
    }

    #[inline]
    pub(crate) fn position(&self) -> Position {
        Position {
            tok: self.tok,
            lexer: self.l.state(),
            prev_end: self.prev_end,
            prev_token: self.prev_token,
            decls: self.decls.len() as u32,
            nodes: self.nodes.len() as u32,
            tokens: self.tokens.len() as u32,
            attributes: self.attributes.len() as u32,
            modifiers: self.modifiers.len() as u32,
            errors: self.errors,
            first_error: self.first_error,
            lexer_diagnostics: self.l.diagnostics.len() as u32,
            lexer_comments: self.l.comments.len() as u32,
            clause_depth: self.clause_depth,
        }
    }

    #[inline]
    pub(crate) fn backtrack(&mut self, position: Position) {
        self.tok = position.tok;
        self.l.restore(position.lexer);
        self.l.diagnostics.truncate(position.lexer_diagnostics as usize);
        self.l.comments.truncate(position.lexer_comments as usize);
        self.errors = position.errors;
        self.first_error = position.first_error;
        self.prev_end = position.prev_end;
        self.prev_token = position.prev_token;
        self.clause_depth = position.clause_depth;
        self.decls.truncate(position.decls as usize);
        self.attributes.truncate(position.attributes as usize);
        self.modifiers.truncate(position.modifiers as usize);
        if self.tree {
            self.nodes.truncate(position.nodes as usize);
            self.tokens.truncate(position.tokens as usize);
        }
    }

    #[inline]
    pub(crate) fn lookahead<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.stats.lookaheads += 1;
        let position = self.position();
        let result = f(self);
        self.backtrack(position);
        result
    }

    pub(crate) fn consume_starting_character_of_current_token(&mut self, kind: Tok, len: usize) -> usize {
        let start = self.tok.start as usize;
        if self.tok.len() == len {
            self.tok.kind = kind;
            return self.consume_token();
        }
        self.prev_end = (start + len) as u32;
        if self.tree {
            let mut part = self.tok;
            part.kind = kind;
            part.end = (start + len) as u32;
            self.tokens.push(part);
            self.prev_token = self.tokens.len() as u32;
        }
        self.l.restore_at(start + len);
        self.tok = self.l.lex();
        start
    }

    pub(crate) fn starts_with_less(&self, token: &Token) -> bool {
        token.is_any_operator() && self.text(token).first() == Some(&b'<')
    }

    pub(crate) fn starts_with_greater(&self, token: &Token) -> bool {
        token.is_any_operator() && self.text(token).first() == Some(&b'>')
    }

    pub(crate) fn starts_with_symbol(&self, token: &Token, symbol: u8) -> bool {
        (token.is_any_operator()
            || matches!(
                token.kind,
                Tok::Period
                    | Tok::PeriodPrefix
                    | Tok::ExclaimPostfix
                    | Tok::QuestionPostfix
                    | Tok::QuestionInfix
                    | Tok::Equal
                    | Tok::Arrow
                    | Tok::AmpPrefix
            ))
            && self.text(token).first() == Some(&symbol)
    }

    pub(crate) fn consume_starting_less(&mut self) -> usize {
        self.consume_starting_character_of_current_token(Tok::LAngle, 1)
    }

    pub(crate) fn consume_starting_greater(&mut self) -> usize {
        self.consume_starting_character_of_current_token(Tok::RAngle, 1)
    }

    pub(crate) fn skip_single(&mut self) -> bool {
        self.with_depth(false, |p| match p.tok.kind {
            Tok::LParen => {
                p.consume_token();
                let ok = p.skip_until(Tok::RParen, Tok::RBrace);
                p.consume_if(Tok::RParen);
                ok
            }
            Tok::LBrace => {
                p.consume_token();
                let ok = p.skip_until(Tok::RBrace, Tok::RBrace);
                p.consume_if(Tok::RBrace);
                ok
            }
            Tok::LSquare => {
                p.consume_token();
                let ok = p.skip_until(Tok::RSquare, Tok::RBrace);
                p.consume_if(Tok::RSquare);
                ok
            }
            Tok::PoundIf | Tok::PoundElse | Tok::PoundElseif => {
                p.consume_token();
                let ok = p.skip_until(Tok::PoundElse, Tok::PoundElseif);
                if matches!(p.tok.kind, Tok::PoundElse | Tok::PoundElseif) {
                    p.skip_single()
                } else {
                    p.consume_if(Tok::PoundEndif);
                    ok
                }
            }
            Tok::Eof => true,
            _ => {
                p.consume_token();
                true
            }
        })
    }

    pub(crate) fn skip_until(&mut self, t1: Tok, t2: Tok) -> bool {
        let mut ok = true;
        while !matches!(self.tok.kind, Tok::Eof | Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif)
            && self.tok.kind != t1
            && self.tok.kind != t2
        {
            ok &= self.skip_single();
        }
        ok
    }

    pub(crate) fn skip_until_greater_in_type_list(&mut self, protocol_composition: bool) {
        loop {
            let kind = self.tok.kind;
            match kind {
                Tok::Eof | Tok::LBrace | Tok::RBrace | Tok::CodeComplete => return,
                Tok::LParen | Tok::RParen | Tok::LSquare | Tok::RSquare => {
                    if protocol_composition {
                        return;
                    }
                }
                _ if kind.is_keyword() || is_pound_keyword(kind) => {
                    if kind != Tok::KwCapitalSelf
                        && (self.is_start_of_stmt(false)
                            || self.is_start_of_swift_decl(true, false)
                            || self.is(Tok::PoundEndif))
                    {
                        return;
                    }
                }
                _ => {
                    if self.tok.is_any_operator() && self.starts_with_greater(&self.tok) {
                        self.consume_starting_greater();
                        return;
                    }
                }
            }
            self.skip_single();
        }
    }

    pub(crate) fn skip_until_decl_rbrace_or(&mut self, t1: Tok, t2: Tok) {
        while !matches!(self.tok.kind, Tok::Eof | Tok::RBrace | Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif)
            && self.tok.kind != t1
            && self.tok.kind != t2
            && !self.is_start_of_swift_decl(false, false)
        {
            self.skip_single();
        }
    }

    pub(crate) fn skip_until_decl_stmt_rbrace(&mut self) {
        while !matches!(
            self.tok.kind,
            Tok::Eof | Tok::RBrace | Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif | Tok::CodeComplete
        ) && !self.is_start_of_stmt(false)
            && !self.is_start_of_swift_decl(false, false)
        {
            self.skip_single();
        }
    }

    pub(crate) fn skip_until_token_or_end_of_line(&mut self, t1: Tok, t2: Tok) -> bool {
        while self.tok.kind != Tok::Eof && self.tok.kind != t1 && self.tok.kind != t2 && !self.tok.at_start_of_line {
            self.skip_single();
        }
        (self.tok.kind == t1 || self.tok.kind == t2) && !self.tok.at_start_of_line
    }

    pub(crate) fn skip_list_until_decl_rbrace(&mut self, start: usize, t1: Tok, t2: Tok) {
        while !matches!(self.tok.kind, Tok::Eof | Tok::RBrace | Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif)
            && self.tok.kind != t1
            && self.tok.kind != t2
        {
            let has_delimiter = self.tok.start as usize == start || self.consume_if(Tok::Comma);
            let possible_decl_starts_line = self.tok.at_start_of_line;
            if self.is_start_of_swift_decl(false, false) {
                if matches!(self.tok.kind, Tok::KwVar | Tok::KwLet) {
                    if possible_decl_starts_line && !has_delimiter {
                        break;
                    }
                    let position = self.position();
                    self.consume_token();
                    if (self.tok.can_be_argument_label() && self.peek().is(Tok::Colon)) || self.peek().is(Tok::Colon) {
                        continue;
                    }
                    self.backtrack(position);
                }
                break;
            }
            self.skip_single();
        }
    }

    pub(crate) fn is_at_attribute_lparen(&mut self, is_custom_attr: bool) -> bool {
        if !self.tok.is_following_lparen() {
            return false;
        }
        if self.swift6 {
            if self.prev_end == self.tok.start {
                return true;
            }
            return self.lookahead(|p| {
                p.skip_single();
                p.is(Tok::AtSign) || p.is_start_of_swift_decl(true, false)
            });
        }
        if !is_custom_attr {
            return true;
        }
        self.lookahead(|p| {
            p.skip_single();
            !matches!(
                p.tok.kind,
                Tok::Arrow
                    | Tok::KwThrow
                    | Tok::KwThrows
                    | Tok::KwRethrows
                    | Tok::RParen
                    | Tok::RBrace
                    | Tok::RSquare
                    | Tok::RAngle
            ) && !p.is_ckw("async")
                && !p.is_ckw("reasync")
        })
    }

    pub(crate) fn parse_list(
        &mut self,
        right: Tok,
        left_start: usize,
        mut parse_element: impl FnMut(&mut Self) -> bool,
    ) -> bool {
        if self.consume_if(right) {
            return true;
        }
        let mut ok = true;
        loop {
            while self.is(Tok::Comma) {
                self.consume_token();
            }
            let start = self.tok.start;
            ok &= parse_element(self);
            if self.is(right) {
                break;
            }
            if self.tok.start == start || !ok {
                self.skip_list_until_decl_rbrace(left_start, right, Tok::Comma);
                if self.is(right) || !self.is(Tok::Comma) {
                    break;
                }
            }
            if self.consume_if(Tok::Comma) {
                if !self.is(right) {
                    continue;
                }
                break;
            }
            if self.tok.at_start_of_line
                && (self.is(Tok::RBrace) || self.is_start_of_swift_decl(false, false) || self.is_start_of_stmt(false))
            {
                break;
            }
            if matches!(self.tok.kind, Tok::Eof | Tok::PoundEndif) {
                break;
            }
            ok = self.error();
        }
        if !ok {
            if self.consume_if(right) {
                return true;
            }
            return false;
        }
        if self.consume_if(right) {
            return true;
        }
        self.error()
    }

    pub(crate) fn add_decl(
        &mut self,
        kind: DeclKind,
        start: usize,
        keyword: usize,
        attributes: (u32, u32),
        modifiers: (u32, u32),
    ) -> usize {
        let index = self.decls.len();
        self.decls.push(Decl {
            kind,
            context: self.ctx.output_context(),
            parent: self.ctx.decl,
            start,
            keyword,
            end: keyword,
            attributes,
            modifiers,
            name: None,
            more_names: Vec::new(),
            type_annotation: None,
            value_start: None,
            body: None,
            inherits: None,
            mark: self.decl_mark,
        });
        index
    }

    pub(crate) fn name_span(&self, token: &Token) -> Span {
        if token.escaped_identifier && token.len() >= 2 {
            return Span { start: token.start + 1, end: token.end - 1 };
        }
        Span { start: token.start, end: token.end }
    }

    pub(crate) fn set_name(&mut self, decl: usize, token: &Token) {
        self.decls[decl].name = Some(self.name_span(token));
    }

    pub(crate) fn add_name(&mut self, decl: usize, token: &Token) {
        let span = self.name_span(token);
        if self.decls[decl].name.is_none() {
            self.decls[decl].name = Some(span);
        } else {
            self.decls[decl].more_names.push(span);
        }
    }

    pub(crate) fn finish_decl(&mut self, decl: usize) {
        self.decls[decl].end = (self.prev_end as usize).max(self.decls[decl].keyword);
        let d = &self.decls[decl];
        let mark = Mark { start: d.start as u32, ..d.mark };
        let kind = NodeKind::Decl(d.kind);
        self.node(mark, kind);
    }

    #[inline]
    pub(crate) fn with_ctx<T>(&mut self, ctx: Ctx, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = self.ctx;
        let saved_binding =
            (self.in_binding_pattern, self.pattern_introducer, self.immutable_pattern, self.for_each_pattern);
        self.ctx = ctx;
        self.in_binding_pattern = false;
        self.pattern_introducer = false;
        self.immutable_pattern = false;
        self.for_each_pattern = false;
        let result = f(self);
        self.ctx = saved;
        (self.in_binding_pattern, self.pattern_introducer, self.immutable_pattern, self.for_each_pattern) =
            saved_binding;
        result
    }
}

pub(crate) fn is_pound_keyword(kind: Tok) -> bool {
    (kind as u16) >= (Tok::PoundIf as u16) && (kind as u16) <= (Tok::PoundColorLiteral as u16)
}

pub struct Parsed {
    pub(crate) decls: Vec<Decl>,
    pub(crate) attributes: Vec<Attribute>,
    pub modifiers: Vec<Span>,
    pub errors: u32,
    pub first_error: Option<u32>,
}

pub(crate) const TRAILING_COMMA: bool = false;
pub(crate) const DO_EXPRESSIONS: bool = false;
pub(crate) const THEN_STATEMENTS: bool = false;

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub allow_top_level_code: bool,
    pub swift6: bool,
    pub bare_slash_regex: bool,
    pub skip_bodies: bool,
}

pub struct Tree {
    pub parsed: Parsed,
    pub nodes: Vec<Node>,
    pub tokens: Vec<Token>,
    pub comments: Vec<(u32, u32)>,
    pub diagnostics: Vec<(usize, &'static str)>,
}

pub fn parse_tree(src: &[u8], options: Options) -> Tree {
    let mut parser = Parser::new_at(src, 0, options.allow_top_level_code, false);
    parser.swift6 = options.swift6;
    parser.bare_slash_regex = options.swift6 || options.bare_slash_regex;
    parser.skip_bodies = options.skip_bodies;
    parser.tree = true;
    parser.tokens.reserve(src.len() / 5);
    parser.nodes.reserve(src.len() / 4);
    parser.parse_top_level_items();
    let errors = parser.errors + parser.l.diagnostics.len() as u32;
    let first_error = parser
        .first_error
        .into_iter()
        .chain(parser.l.diagnostics.iter().map(|(offset, _)| *offset))
        .min()
        .map(|offset| offset as u32);
    Tree {
        parsed: Parsed {
            decls: parser.decls,
            attributes: parser.attributes,
            modifiers: parser.modifiers,
            errors,
            first_error,
        },
        nodes: parser.nodes,
        tokens: parser.tokens,
        comments: parser.l.take_comments(),
        diagnostics: parser.l.diagnostics,
    }
}

pub fn interpolation_tokens(src: &[u8], options: Options, open: usize, close: usize) -> (Vec<Token>, Vec<(u32, u32)>) {
    let mut sub = Parser::interpolation_contents(
        src,
        (open, close),
        (options.allow_top_level_code, options.swift6, options.swift6 || options.bare_slash_regex),
        Ctx { kind: CtxKind::Module, decl: None },
        false,
        0,
    );
    let comments = sub.l.take_comments();
    (sub.tokens, comments)
}

#[cfg(test)]
mod tests {
    use super::{NodeKind, Options, Parser, Tok, parse_tree};

    fn comment_texts<'a>(src: &'a [u8], comments: &[(u32, u32)]) -> Vec<&'a [u8]> {
        comments.iter().map(|&(start, end)| &src[start as usize..end as usize]).collect()
    }

    #[test]
    fn backtracking_restores_errors_and_comments_after_interpolation() {
        let src = br#""\(/* inner */ 1 + )" /* outer */"#;
        let mut parser = Parser::new_at(src, 0, true, false);
        parser.tree = true;

        parser.lookahead(|p| {
            p.parse_expr(false);
            assert_eq!(p.errors, 1);
            assert_eq!(p.first_error, src.iter().position(|&byte| byte == b')'));
            assert_eq!(p.l.comments.len(), 2);
        });

        assert_eq!(parser.errors, 0);
        assert_eq!(parser.first_error, None);
        assert_eq!(comment_texts(src, &parser.l.comments), [b"/* outer */"]);
    }

    #[test]
    fn skipped_body_discards_comments_lexed_inside_a_regex() {
        let src = b"/* before */\nfunc f() {\n    let r = /foo[\\/*]bar/ /* after */\n}\n";
        let tree = parse_tree(src, Options { skip_bodies: true, bare_slash_regex: true, ..Options::default() });

        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert!(tree.tokens.iter().any(|token| token.kind == Tok::RegexLiteral));
        assert_eq!(comment_texts(src, &tree.comments), [b"/* before */".as_slice(), b"/* after */"]);
    }

    #[test]
    fn interpolation_does_not_recount_leading_lexer_diagnostics() {
        let src = b"let\0 text = \"\\(1) \\(2)\"\n";
        let tree = parse_tree(src, Options::default());

        assert_eq!(tree.parsed.errors, 1);
        assert_eq!(tree.parsed.first_error, Some(3));
        assert_eq!(tree.diagnostics, [(3, "nul character embedded in middle of file")]);
        assert_eq!(tree.nodes.iter().filter(|node| node.kind == NodeKind::StringInterpolation).count(), 2);
    }

    #[test]
    fn interpolation_keeps_nested_comments_and_lexer_diagnostics() {
        let src = b"let text = \"\\(/* outer */ \"\\(/* inner */ 1\0)\" /* trailing */)\" /* after */\n";
        let tree = parse_tree(src, Options::default());
        let nul = src.iter().position(|&byte| byte == 0).unwrap();

        assert_eq!(tree.parsed.errors, 1);
        assert_eq!(tree.parsed.first_error, Some(nul as u32));
        assert_eq!(tree.diagnostics, [(nul, "nul character embedded in middle of file")]);
        assert_eq!(
            comment_texts(src, &tree.comments),
            [b"/* outer */".as_slice(), b"/* inner */", b"/* trailing */", b"/* after */"]
        );
    }

    #[test]
    fn interpolation_reports_the_first_parser_error() {
        let src = br#"let text = "\(1 + )""#;
        let tree = parse_tree(src, Options::default());

        assert_eq!(tree.parsed.errors, 1);
        assert_eq!(tree.parsed.first_error, src.iter().position(|&byte| byte == b')').map(|offset| offset as u32));
        assert!(tree.diagnostics.is_empty());
    }

    #[test]
    fn yielding_call_starts_an_implicit_getter_body() {
        let tree = parse_tree(b"var x: Int { yielding() }", Options::default());

        assert_eq!(tree.parsed.errors, 0);
        assert!(tree.nodes.iter().any(|node| node.kind == NodeKind::FunctionCallExpr));
    }

    #[test]
    fn for_each_accepts_borrowing_bindings() {
        let src = b"func f() { for borrowing x in seq {}\nfor _borrowing x in seq {}\nfor borrowing in seq {} }";
        let tree = parse_tree(src, Options::default());

        assert_eq!(tree.parsed.errors, 0);
        assert_eq!(tree.nodes.iter().filter(|node| node.kind == NodeKind::ValueBindingPattern).count(), 2);
    }

    #[test]
    fn a_specifier_word_ending_a_line_is_an_identifier() {
        let src = b"func f() {\n  let g = borrowing\n  let h = consuming\n  g()\n}";
        let tree = parse_tree(src, Options::default());

        assert_eq!(tree.parsed.errors, 0);
    }

    #[test]
    fn thousands_of_nested_trys_stop_at_the_depth_limit() {
        let src = format!("let x = {}1", "try ".repeat(8000));
        let (errors, trys) = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let tree = parse_tree(src.as_bytes(), Options::default());
                (tree.parsed.errors, tree.nodes.iter().filter(|node| node.kind == NodeKind::TryExpr).count())
            })
            .unwrap()
            .join()
            .unwrap();

        assert!(errors > 0);
        assert!(trys <= 300, "{trys}");
    }

    #[test]
    fn two_hundred_and_fifty_levels_of_nesting_parse_cleanly() {
        let shapes: &[(&str, &str, &str)] = &[
            ("f(", "1", ")"),
            ("[", "1", "]"),
            ("(", "1", ")"),
            ("f(a: ", "1", ")"),
            ("a ? ", "b", " : c"),
            ("try ", "f()", ""),
            ("await ", "f()", ""),
        ];
        for &(open, middle, close) in shapes {
            let src =
                format!("func g() async throws {{\n  let x = {}{middle}{}\n}}\n", open.repeat(250), close.repeat(250));
            let errors = std::thread::Builder::new()
                .stack_size(8 << 20)
                .spawn(move || parse_tree(src.as_bytes(), Options::default()).parsed.errors)
                .unwrap()
                .join()
                .unwrap();
            assert_eq!(errors, 0, "{open:?}");
        }
    }

    #[test]
    fn long_runs_of_prefixes_parse_on_a_worker_stack() {
        let runs: &[(&str, &str, &str)] = &[
            ("func f() {\n", "a: ", "print(1)\n}\n"),
            ("", "@a ", "func f() {}\n"),
            ("", "public ", "func f() {}\n"),
            ("", "nonisolated ", "func f() {}\n"),
            ("let x = ", "!", "a\n"),
            ("let x = ", "-", "1\n"),
            ("let x = ", "(", "1\n"),
            ("let x = ", "[", "1\n"),
            ("let x = ", "{ ", "1\n"),
            ("let x: ", "[", "Int\n"),
            ("let x: ", "(", "Int\n"),
            ("let x: ", "Int?", "\n"),
            ("let x = a", ".b", "\n"),
            ("let x = a", "()", "\n"),
            ("let x = ", "await ", "f()\n"),
            ("func f() {\n", "if a { ", "\n"),
            ("", "struct S { ", "\n"),
            ("let x = 1", " + 1", "\n"),
            ("let x = a", " ?? a", "\n"),
            ("let x = ", "a ? b : ", "c\n"),
            ("let x = ", "a ? ", "b\n"),
            ("let x: A", "<A", "\n"),
        ];
        for &(head, repeated, tail) in runs {
            let src = format!("{head}{}{tail}", repeated.repeat(20000));
            let parsed = std::thread::Builder::new()
                .stack_size(2 << 20)
                .spawn(move || parse_tree(src.as_bytes(), Options::default()).parsed.errors)
                .unwrap()
                .join();
            assert!(parsed.is_ok(), "{repeated:?}");
        }
    }

    #[test]
    fn skipping_a_body_reports_its_missing_closing_brace() {
        let src = b"func f() { let x = 1";
        for bare_slash_regex in [false, true] {
            let tree = parse_tree(src, Options { skip_bodies: true, bare_slash_regex, ..Options::default() });

            assert_eq!(tree.parsed.errors, 1);
            assert_eq!(tree.parsed.first_error, Some(src.len() as u32));
        }
    }

    #[test]
    fn deeply_nested_inputs_hit_recursion_limit_without_stack_overflow() {
        let parens = format!("let x = {}1{}", "(".repeat(400), ")".repeat(400));
        let tree = parse_tree(parens.as_bytes(), Options::default());
        assert!(tree.parsed.errors > 0);

        let types = format!("let x: {}Int{}", "[".repeat(400), "]".repeat(400));
        let tree = parse_tree(types.as_bytes(), Options::default());
        assert!(tree.parsed.errors > 0);

        let blocks = format!("func f() {}{}", "{ ".repeat(400), " }".repeat(400));
        let tree = parse_tree(blocks.as_bytes(), Options::default());
        assert!(tree.parsed.errors > 0);

        use std::fmt::Write as _;
        let mut else_if = String::from("func f(_ x: Int) {\nif x == 0 {}\n");
        for i in 1..=500 {
            let _ = writeln!(else_if, "else if x == {i} {{}}");
        }
        else_if.push_str("else {}\n}\n");
        let tree = parse_tree(else_if.as_bytes(), Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);

        let interp = format!("let s = {}{}{}", "\"\\(".repeat(300), "1", ")\"".repeat(300));
        let tree = parse_tree(interp.as_bytes(), Options::default());
        assert!(tree.parsed.errors > 0);
    }

    #[test]
    fn inline_array_sugar_parses_in_expression_position() {
        let src = b"let a = [4 of Int](repeating: 0)\nlet b = [4 of Int].self\nlet c = [N of [2 of String]]()\nlet d = [1, 2, 3]\nlet e: [String: Int] = [:]\nlet f = [\"k\": 1]\nlet g: [Int] = []\n";
        let tree = parse_tree(src, Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert_eq!(tree.nodes.iter().filter(|n| n.kind == NodeKind::InlineArrayType).count(), 4);
        assert_eq!(tree.nodes.iter().filter(|n| n.kind == NodeKind::CollectionExpr).count(), 4);
    }

    #[test]
    fn parameterless_typed_throws_closures_parse_cleanly() {
        let src = b"let f = { throws(MyError) in 1 }\nlet g = { [self] throws(MyError) in 2 }\nlet h = { [self] throws(MyError) -> Int in 3 }\nlet i = { throws(any Error) -> Void in }\nlet j = { () throws(MyError) in }\nlet k = { async in async }\n";
        let tree = parse_tree(src, Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert_eq!(tree.nodes.iter().filter(|n| n.kind == NodeKind::ClosureSignature).count(), 6);
    }

    #[test]
    fn string_interpolation_handles_regex_and_raw_identifiers() {
        let src = br#"let a = "\(#/)/#)"
let b = "\(#/"/#)"
let c = "\(##/)/##)"
let d = "\(`a)b`)"
let e = "\(`a"b`)"
"#;
        let tree = parse_tree(src, Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert_eq!(tree.nodes.iter().filter(|n| n.kind == NodeKind::StringInterpolation).count(), 5);

        let bad = br#"let x = "\(`unclosed)""#;
        let bad_tree = parse_tree(bad, Options::default());
        assert!(bad_tree.parsed.errors > 0);
    }

    #[test]
    fn chained_tuple_access_after_whitespace_and_multiline_regex_edge_cases() {
        let tuple_src = b"let x = t\n  .0.1\nlet y = t .0.1\nlet z = 1.5\n";
        let tree = parse_tree(tuple_src, Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert_eq!(tree.tokens.iter().filter(|t| t.kind == Tok::FloatingLiteral).count(), 1);

        let ext_regex = b"let r1 = #/  \n  abc\n/#\nlet r2 = #/\t\n  def\n/#\n";
        let tree = parse_tree(ext_regex, Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert_eq!(tree.tokens.iter().filter(|t| t.kind == Tok::RegexLiteral).count(), 2);
    }

    #[test]
    fn module_selector_unsafe_postfix_if_and_swift6_specifiers_parse_cleanly() {
        let src = br#"
let a = value.MyModule::method()
let a2 = value.MyModule::method(a:b:)
let b: E = .MyModule::caseName
func f(_ unsafe: Any, _ flag: Bool, _ list: [Int]) {
    if unsafe is Int {}
    let _ = unsafe as? Int
    let _ = unsafe; let _ = 1
    let _ = flag ? unsafe : 0
    for x in list where unsafe is Int { _ = x }
    let _ = if flag { unsafe } else { 0 }
    for x in unsafe { _ = x }
    for (in: x, default: y) in [(in: 1, default: 2)] { _ = (x, y) }
}
let c = arr
#if FOO
#elseif BAR
#else
.count
#endif
let d = ((sending Int) -> Void).self
let e = ((borrowing Int, consuming Int, isolated Any) -> Void).self
let sending = 1
let keepVar = sending
func g(_const x: Int) {}
"#;
        let tree = parse_tree(src, Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
    }

    #[test]
    fn raw_string_with_more_than_255_pounds_parses_interpolation() {
        let pounds = "#".repeat(260);
        let src = format!("let s = {pounds}\"a\\{pounds}(1)b\"{pounds}\n");
        let tree = parse_tree(src.as_bytes(), Options::default());
        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert_eq!(tree.nodes.iter().filter(|n| n.kind == NodeKind::StringInterpolation).count(), 1);
    }
}
