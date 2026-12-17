// Ported from swiftlang/swift lib/Parse/ParseDecl.cpp, lib/Parse/ParseGeneric.cpp, lib/Parse/ParsePattern.cpp and lib/Parse/ParseIfConfig.cpp (swift-6.4.2-RELEASE) and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::condition;
use crate::swiftparse::parser::{Attribute, Context, Ctx, CtxKind, DeclKind, Parser, Span, TRAILING_COMMA};
use crate::swiftparse::token::{
    Tok, Token, is_contextual_decl_keyword_text, is_contextual_modifier_text, is_decl_attribute_name,
    is_decl_attribute_rejected_by_parser, is_renamed_decl_attribute_name, type_attribute_kind,
};
use crate::swiftparse::tree::NodeKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BraceItemListKind {
    Brace,
    TopLevelCode,
    TopLevelLibrary,
    Case,
    ActiveConditionalBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accessor {
    Get,
    DistributedGet,
    Set,
    Read,
    Modify,
    YieldingBorrow,
    YieldingMutate,
    WillSet,
    DidSet,
    Address,
    MutableAddress,
    Init,
    Borrow,
    Mutate,
}

impl Accessor {
    fn bit(self) -> u16 {
        1 << self as u16
    }

    fn is_coroutine(self) -> bool {
        matches!(self, Self::Read | Self::Modify | Self::YieldingBorrow | Self::YieldingMutate)
    }

    fn allowed_in_limited_syntax(self) -> bool {
        matches!(
            self,
            Self::Get | Self::DistributedGet | Self::Set | Self::YieldingBorrow | Self::Borrow | Self::Mutate
        )
    }
}

struct DeclHead {
    start: usize,
    attributes: (u32, u32),
    modifiers: (u32, u32),
}

impl<'a> Parser<'a> {
    pub(crate) fn parse_top_level_items(&mut self) {
        let kind = if self.allow_top_level_code {
            BraceItemListKind::TopLevelCode
        } else {
            BraceItemListKind::TopLevelLibrary
        };
        let mut mark = self.mark();
        mark.start = 0;
        while !self.is(Tok::Eof) {
            self.parse_brace_items(kind, kind);
            if matches!(self.tok.kind, Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif) {
                self.error();
                self.consume_token();
            }
        }
        self.prev_end = self.src.len() as u32;
        self.node(mark, NodeKind::SourceFile);
    }

    pub(crate) fn is_keyword_possible_decl_start(&self, token: &Token) -> bool {
        match token.kind {
            Tok::AtSign
            | Tok::KwAssociatedtype
            | Tok::KwCase
            | Tok::KwClass
            | Tok::KwDeinit
            | Tok::KwEnum
            | Tok::KwExtension
            | Tok::KwFileprivate
            | Tok::KwFunc
            | Tok::KwImport
            | Tok::KwInit
            | Tok::KwInternal
            | Tok::KwLet
            | Tok::KwOperator
            | Tok::KwPrecedencegroup
            | Tok::KwPrivate
            | Tok::KwProtocol
            | Tok::KwPublic
            | Tok::KwStatic
            | Tok::KwStruct
            | Tok::KwSubscript
            | Tok::KwTypealias
            | Tok::KwVar
            | Tok::Pound
            | Tok::PoundIf
            | Tok::PoundWarning
            | Tok::PoundError
            | Tok::Identifier
            | Tok::PoundSourceLocation => true,
            Tok::PoundLine => token.at_start_of_line,
            Tok::KwTry => true,
            _ => false,
        }
    }

    fn skip_attribute(&mut self) {
        self.consume_token();
        loop {
            if !(self.consume_if(Tok::Identifier) || self.consume_if(Tok::KwRethrows))
                && !self.consume_if(Tok::CodeComplete)
            {
                return;
            }
            if self.starts_with_less(&self.tok) {
                self.consume_starting_less();
                self.skip_until_greater_in_type_list(false);
            }
            if !self.consume_if(Tok::Period) {
                break;
            }
        }
        if self.is_at_attribute_lparen(false) {
            self.skip_single();
        }
    }

    pub(crate) fn skip_any_attribute(&mut self) {
        self.consume_token();
        if !self.is(Tok::Identifier) {
            return;
        }
        if !self.can_parse_type() {
            return;
        }
        if self.is_at_attribute_lparen(true) {
            self.skip_single();
        }
    }

    fn consume_if_parenthesized_modifier(&mut self, allowed: &[&str]) -> bool {
        let position = self.position();
        self.consume_token();
        self.consume_token();
        let argument = self.tok_text();
        if self.is(Tok::Identifier) && allowed.iter().any(|allowed| allowed.as_bytes() == argument) {
            self.consume_token();
            if self.consume_if(Tok::RParen) {
                return true;
            }
        }
        self.backtrack(position);
        false
    }

    pub(crate) fn is_start_of_freestanding_macro_expansion(&self) -> bool {
        if !self.is(Tok::Pound) {
            return false;
        }
        let next = self.peek();
        if next.at_start_of_line {
            return false;
        }
        if matches!(next.kind, Tok::Identifier | Tok::CodeComplete) {
            return true;
        }
        if next.is_keyword() {
            return self.tok.end == next.start;
        }
        false
    }

    pub(crate) fn is_start_of_swift_decl(
        &mut self,
        allow_pound_if_attributes: bool,
        had_attrs_or_modifiers: bool,
    ) -> bool {
        if self.depth >= Self::MAX_RECURSION_DEPTH {
            return false;
        }
        self.depth += 1;
        let result = self.is_start_of_swift_decl_here(allow_pound_if_attributes, had_attrs_or_modifiers);
        self.depth -= 1;
        result
    }

    fn is_start_of_swift_decl_here(&mut self, allow_pound_if_attributes: bool, had_attrs_or_modifiers: bool) -> bool {
        if self.is(Tok::AtSign) && self.peek().is(Tok::KwRethrows) {
        } else if !self.is_keyword_possible_decl_start(&self.tok) {
            return false;
        }

        if self.is(Tok::KwInit) {
            return !matches!(self.ctx.kind, CtxKind::Function { is_init: true, .. });
        }
        if self.is(Tok::KwCase) {
            return !matches!(self.ctx.kind, CtxKind::Function { .. });
        }
        if self.is(Tok::KwProtocol) {
            let next = self.peek();
            return !next.is_any_operator() || self.text(&next) != b"<";
        }
        if self.is(Tok::KwTry) {
            return matches!(self.peek().kind, Tok::KwLet | Tok::KwVar);
        }
        if self.is(Tok::AtSign) {
            return self.lookahead(|p| {
                while p.is(Tok::AtSign) {
                    p.skip_attribute();
                }
                if matches!(p.tok.kind, Tok::RBrace | Tok::Eof) || (p.is(Tok::PoundEndif) && !allow_pound_if_attributes)
                {
                    return true;
                }
                p.is_start_of_swift_decl(allow_pound_if_attributes, true)
            });
        }
        if self.is(Tok::Pound) {
            if self.is_start_of_freestanding_macro_expansion() {
                if had_attrs_or_modifiers {
                    return true;
                }
                return self.ctx.kind == CtxKind::Module && !self.allow_top_level_code;
            }
            return false;
        }
        if self.is(Tok::PoundIf) && allow_pound_if_attributes {
            return self.lookahead(|p| {
                let Some(saw_any_attributes) = p.skip_if_config_of_attributes() else {
                    return false;
                };
                if p.is(Tok::Eof) {
                    return true;
                }
                if !saw_any_attributes {
                    return false;
                }
                p.is_start_of_swift_decl(true, true)
            });
        }
        if matches!(
            self.tok.kind,
            Tok::KwPrivate | Tok::KwFileprivate | Tok::KwInternal | Tok::KwPublic | Tok::KwStatic
        ) {
            return self.lookahead(|p| {
                p.consume_token();
                if p.consume_if(Tok::LParen) {
                    while !matches!(p.tok.kind, Tok::RBrace | Tok::Eof | Tok::PoundEndif) {
                        if p.consume_if(Tok::RParen) {
                            break;
                        }
                        if p.is_start_of_swift_decl(false, true) {
                            return true;
                        }
                        p.skip_single();
                    }
                }
                p.is_start_of_swift_decl(false, true)
            });
        }

        if !self.is(Tok::Identifier) {
            return true;
        }

        let next = self.peek();
        if self.is_start_of_operator_decl(&next) {
            return true;
        }
        if !self.is_contextual_decl_keyword() {
            return false;
        }

        if self.is_ckw("unowned") && next.is_following_lparen() {
            let position = self.position();
            if self.consume_if_parenthesized_modifier(&["safe", "unsafe"]) {
                let result = self.is_start_of_swift_decl(false, true);
                self.backtrack(position);
                return result;
            }
        }
        if self.is_ckw("nonisolated") && next.is_following_lparen() {
            let position = self.position();
            if self.consume_if_parenthesized_modifier(&["unsafe", "nonsending"]) {
                let result = self.is_start_of_swift_decl(false, true);
                self.backtrack(position);
                return result;
            }
        }
        if self.is_ckw("actor") {
            if next.is(Tok::Identifier) {
                return true;
            }
            return self.lookahead(|p| {
                loop {
                    p.consume_token();
                    if !p.is_start_of_swift_decl(false, true) {
                        break;
                    }
                }
                p.is(Tok::Identifier)
            });
        }
        if self.is_ckw("macro") {
            return next.is(Tok::Identifier);
        }
        if self.is_ckw("package") {
            if next.is(Tok::KwCase) {
                return false;
            }
            return self.lookahead(|p| {
                p.consume_token();
                if p.consume_if(Tok::LParen) {
                    while !matches!(p.tok.kind, Tok::RBrace | Tok::Eof | Tok::PoundEndif) {
                        if p.consume_if(Tok::RParen) {
                            break;
                        }
                        if p.is_start_of_swift_decl(false, true) {
                            return true;
                        }
                        p.skip_single();
                    }
                }
                p.is_start_of_swift_decl(false, true)
            });
        }
        if self.is_ckw("using") {
            if had_attrs_or_modifiers {
                return false;
            }
            return !next.at_start_of_line && matches!(next.kind, Tok::AtSign | Tok::Identifier | Tok::CodeComplete);
        }
        if !self.is_keyword_possible_decl_start(&next) {
            return false;
        }
        self.lookahead(|p| {
            p.consume_token();
            p.is_start_of_swift_decl(false, true)
        })
    }

    fn is_contextual_decl_keyword(&self) -> bool {
        self.is(Tok::Identifier) && !self.tok.escaped_identifier && is_contextual_decl_keyword_text(self.tok_text())
    }

    fn is_start_of_operator_decl(&self, next: &Token) -> bool {
        next.is(Tok::KwOperator) && (self.is_ckw("prefix") || self.is_ckw("postfix") || self.is_ckw("infix"))
    }

    pub(crate) fn if_config_contains_only_attributes(&mut self) -> bool {
        if !self.is(Tok::PoundIf) {
            return false;
        }
        self.lookahead(|p| matches!(p.skip_if_config_of_attributes(), Some(true)))
    }

    pub(crate) fn skip_if_config_of_attributes(&mut self) -> Option<bool> {
        let mut saw_any = false;
        while matches!(self.tok.kind, Tok::PoundIf | Tok::PoundElseif | Tok::PoundElse) {
            let is_else = self.is(Tok::PoundElse);
            self.consume_token();
            if !is_else {
                self.skip_until_token_or_end_of_line(Tok::Eof, Tok::Eof);
            }
            loop {
                if self.is(Tok::AtSign) {
                    saw_any = true;
                    self.skip_any_attribute();
                    continue;
                }
                if self.is(Tok::PoundIf) {
                    saw_any |= self.skip_if_config_of_attributes()?;
                    continue;
                }
                break;
            }
            if !matches!(self.tok.kind, Tok::PoundElseif | Tok::PoundElse | Tok::PoundEndif) {
                return None;
            }
        }
        if !self.consume_if(Tok::PoundEndif) {
            return None;
        }
        Some(saw_any)
    }

    fn parse_decl_item(&mut self, previous_had_semi: &mut bool) -> bool {
        if self.is(Tok::Semi) {
            self.error();
            self.consume_token();
            return true;
        }
        let at_start = *previous_had_semi || self.tok.at_start_of_line || self.is(Tok::Unknown);
        if !at_start {
            self.error();
        }
        if matches!(self.tok.kind, Tok::PoundSourceLocation | Tok::PoundLine) {
            let ok = self.parse_line_directive();
            if !ok {
                self.skip_until_decl_rbrace_or(Tok::Semi, Tok::PoundEndif);
            }
            return ok;
        }
        let start = self.tok.start;
        let ok = self.parse_decl(at_start, false);
        if !ok {
            self.skip_until_decl_rbrace_or(Tok::Semi, Tok::PoundEndif);
        }
        if self.tok.start == start
            && !matches!(self.tok.kind, Tok::RBrace | Tok::Eof | Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif)
        {
            self.skip_single();
        }
        *previous_had_semi = self.consume_if(Tok::Semi);
        ok
    }

    fn parse_member_decl_list(&mut self, decl: usize, ctx_kind: CtxKind) -> bool {
        if !self.is(Tok::LBrace) {
            return self.error();
        }
        let mark = self.mark();
        let lbrace = self.consume_token();
        let ctx = Ctx { kind: ctx_kind, decl: Some(decl) };
        self.with_ctx(ctx, |p| {
            let mut previous_had_semi = true;
            while !p.is(Tok::RBrace) {
                p.parse_decl_item(&mut previous_had_semi);
                if matches!(p.tok.kind, Tok::Eof | Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif) {
                    break;
                }
            }
        });
        let rbrace = self.tok.start as usize;
        let ok = self.consume_if(Tok::RBrace);
        self.node(mark, NodeKind::MemberBlock);
        if ok {
            self.decls[decl].body = Some((lbrace, rbrace));
        }
        ok || self.error()
    }

    fn parse_decl_attribute_list(&mut self, if_configs_are_decl_attrs: bool) -> bool {
        let mut ok = true;
        while matches!(self.tok.kind, Tok::AtSign | Tok::PoundIf) {
            if self.is(Tok::AtSign) {
                ok &= self.parse_decl_attribute(true);
            } else {
                if !if_configs_are_decl_attrs && !self.if_config_contains_only_attributes() {
                    break;
                }
                let start = self.tok.start;
                while matches!(self.tok.kind, Tok::PoundIf | Tok::PoundElseif | Tok::PoundElse) {
                    let is_else = self.is(Tok::PoundElse);
                    self.consume_token();
                    let is_version_condition = if is_else {
                        false
                    } else {
                        let nodes = self.nodes.len();
                        let condition = self.parse_if_config_condition();
                        self.nodes.truncate(nodes);
                        if condition.has_error {
                            self.error();
                        }
                        condition.skips_clause
                    };
                    if !self.tok.at_start_of_line && !self.is(Tok::Eof) {
                        self.error();
                    }
                    if !is_else {
                        self.skip_until_token_or_end_of_line(Tok::Eof, Tok::Eof);
                    }
                    if is_version_condition {
                        while !matches!(self.tok.kind, Tok::PoundElseif | Tok::PoundElse | Tok::PoundEndif | Tok::Eof) {
                            self.skip_single();
                        }
                    } else {
                        self.parse_decl_attribute_list(if_configs_are_decl_attrs);
                    }
                }
                if !self.consume_if(Tok::PoundEndif) {
                    ok = self.error();
                    if self.tok.start == start {
                        break;
                    }
                }
            }
        }
        ok
    }

    pub(crate) fn parse_decl_attribute(&mut self, record: bool) -> bool {
        let mark = self.mark();
        let at = self.consume_token();
        let has_module_selector = self.peek().is(Tok::ColonColon);
        if !matches!(self.tok.kind, Tok::Identifier | Tok::KwIn | Tok::KwInout | Tok::KwRethrows)
            && !has_module_selector
        {
            self.node(mark, NodeKind::Attribute);
            return self.error();
        }
        let text = self.tok_text();
        let builtin = !has_module_selector
            && ((is_decl_attribute_name(text) && !is_decl_attribute_rejected_by_parser(text))
                || is_renamed_decl_attribute_name(text));
        let misplaced =
            !has_module_selector && !builtin && (type_attribute_kind(text).is_some() || self.is_ckw("unknown"));
        let is_custom = !builtin && !misplaced;
        let mut ok = true;
        if is_custom {
            if !self.can_parse_type() {
                ok = self.error();
            }
            if self.is_at_attribute_lparen(true) {
                self.parse_argument_list(Tok::LParen, Tok::RParen, false, false);
            }
        } else {
            self.consume_token();
            if builtin {
                ok = self.parse_builtin_attribute_arguments(text);
            } else if self.is_at_attribute_lparen(false) {
                self.skip_single();
            }
        }
        if record {
            self.attributes.push(Attribute { range: Span { start: at as u32, end: self.prev_end } });
        }
        self.node(mark, NodeKind::Attribute);
        if misplaced {
            return self.error();
        }
        ok
    }

    fn parse_decl_modifier_list(&mut self) {
        let mut access = [false; 2];
        let mut seen = 0u32;
        loop {
            match self.tok.kind {
                Tok::KwPrivate | Tok::KwFileprivate | Tok::KwInternal | Tok::KwPublic => {
                    let setter = self.parse_new_decl_modifier(&["set"]);
                    self.note_access_level(setter, &mut access);
                    continue;
                }
                Tok::Identifier => {
                    if self.tok.escaped_identifier || !is_contextual_modifier_text(self.tok_text()) {
                        return;
                    }
                    if self.is_ckw("actor") {
                        let is_actor_modifier = self.lookahead(|p| {
                            p.consume_token();
                            p.is_start_of_swift_decl(false, false)
                        });
                        if !is_actor_modifier {
                            return;
                        }
                        self.error();
                        self.consume_token();
                        continue;
                    }
                    self.tok.kind = Tok::ContextualKeyword;
                    let name = self.tok_text();
                    if !matches!(name, b"package" | b"open") {
                        self.note_repeated(name, &mut seen);
                    }
                    let allowed: &[&str] = match name {
                        b"package" | b"open" => &["set"],
                        b"unowned" => &["safe", "unsafe"],
                        b"nonisolated" => &["unsafe", "nonsending"],
                        _ => &[],
                    };
                    let argument = self.parse_new_decl_modifier(allowed);
                    if matches!(name, b"package" | b"open") {
                        self.note_access_level(argument, &mut access);
                    }
                    continue;
                }
                Tok::KwStatic => {
                    self.note_repeated(b"static", &mut seen);
                    self.parse_new_decl_modifier(&[]);
                    continue;
                }
                Tok::KwClass => {
                    let is_modifier = self.lookahead(|p| {
                        p.consume_token();
                        p.is_start_of_swift_decl(false, false)
                            || (matches!(p.ctx.kind, CtxKind::Nominal(DeclKind::Class))
                                && (p.is(Tok::CodeComplete) || p.tok_text() == b"override"))
                    });
                    if !is_modifier {
                        return;
                    }
                    self.note_repeated(b"static", &mut seen);
                    self.parse_new_decl_modifier(&[]);
                    continue;
                }
                Tok::Unknown => {
                    self.consume_token();
                    continue;
                }
                _ => return,
            }
        }
    }

    fn parse_new_decl_modifier(&mut self, allowed: &[&str]) -> bool {
        let mark = self.mark();
        self.consume_token();
        let mut matched = false;
        if !allowed.is_empty() && self.tok.is_following_lparen() {
            let position = self.position();
            self.consume_token();
            let argument = self.tok_text();
            if self.is(Tok::Identifier) && allowed.iter().any(|allowed| allowed.as_bytes() == argument) {
                self.consume_token();
                matched = self.consume_if(Tok::RParen);
            }
            if !matched {
                self.backtrack(position);
            }
        }
        self.modifiers.push(Span { start: mark.start, end: self.prev_end });
        self.node(mark, NodeKind::Modifier);
        matched
    }

    fn note_repeated(&mut self, name: &[u8], seen: &mut u32) {
        let index = match name {
            b"static" => 0,
            b"final" => 1,
            b"required" => 2,
            b"optional" => 3,
            b"lazy" => 4,
            b"dynamic" => 5,
            b"infix" => 6,
            b"prefix" => 7,
            b"postfix" => 8,
            b"mutating" => 9,
            b"nonmutating" => 10,
            b"override" => 11,
            b"convenience" => 12,
            b"weak" => 13,
            b"unowned" => 14,
            b"indirect" => 15,
            b"nonisolated" => 16,
            b"distributed" => 17,
            b"consuming" => 18,
            b"borrowing" => 19,
            b"__consuming" => 20,
            b"isolated" => 21,
            b"_const" => 22,
            b"_local" => 23,
            _ => return,
        };
        let bit = 1u32 << index;
        if *seen & bit != 0 {
            self.error();
        }
        *seen |= bit;
    }

    fn note_access_level(&mut self, setter: bool, seen: &mut [bool; 2]) {
        if self.ctx.is_local() {
            self.error();
        }
        if std::mem::replace(&mut seen[usize::from(setter)], true) {
            self.error();
        }
    }

    pub(crate) fn parse_decl(
        &mut self,
        at_start_of_line_or_previous_had_semi: bool,
        if_configs_are_decl_attrs: bool,
    ) -> bool {
        self.with_depth(false, |p| p.parse_decl_body(at_start_of_line_or_previous_had_semi, if_configs_are_decl_attrs))
    }

    fn parse_decl_body(
        &mut self,
        at_start_of_line_or_previous_had_semi: bool,
        if_configs_are_decl_attrs: bool,
    ) -> bool {
        if self.is(Tok::PoundIf) && !self.if_config_contains_only_attributes() {
            return self.parse_if_config(|p| {
                let mut previous_had_semi = true;
                while !matches!(
                    p.tok.kind,
                    Tok::PoundElse | Tok::PoundEndif | Tok::PoundElseif | Tok::RBrace | Tok::Eof
                ) {
                    p.parse_decl_item(&mut previous_had_semi);
                }
            });
        }
        if matches!(self.tok.kind, Tok::PoundWarning | Tok::PoundError) {
            return self.parse_decl_pound_diagnostic();
        }

        let start = self.tok.start as usize;
        let decl_mark = self.mark();
        let attributes_start = self.attributes.len() as u32;
        let attr_ok = self.parse_decl_attribute_list(if_configs_are_decl_attrs);
        let attributes = (attributes_start, self.attributes.len() as u32);
        let modifiers_start = self.modifiers.len() as u32;
        self.parse_decl_modifier_list();
        let modifiers = (modifiers_start, self.modifiers.len() as u32);

        if self.is(Tok::KwTry) && matches!(self.peek().kind, Tok::KwLet | Tok::KwVar) {
            self.consume_token();
        }
        self.decl_mark = decl_mark;
        let head = DeclHead { start, attributes, modifiers };

        let ok = match self.tok.kind {
            Tok::KwImport => self.parse_decl_import(head),
            Tok::KwExtension => self.parse_decl_extension(head),
            Tok::KwLet | Tok::KwVar => self.parse_decl_var(head, true),
            Tok::KwTypealias => self.parse_decl_typealias(head),
            Tok::KwAssociatedtype => self.parse_decl_associated_type(head),
            Tok::KwEnum => self.parse_decl_nominal(head, DeclKind::Enum),
            Tok::KwCase => self.parse_decl_enum_case(head),
            Tok::KwClass => self.parse_decl_nominal(head, DeclKind::Class),
            Tok::KwStruct => self.parse_decl_nominal(head, DeclKind::Struct),
            Tok::KwInit => self.parse_decl_init(head),
            Tok::KwDeinit => self.parse_decl_deinit(head),
            Tok::KwOperator => self.parse_decl_operator(head),
            Tok::KwPrecedencegroup => self.parse_decl_precedence_group(head),
            Tok::KwProtocol => self.parse_decl_nominal(head, DeclKind::Protocol),
            Tok::KwFunc => self.parse_decl_func(head, true),
            Tok::KwSubscript => self.parse_decl_subscript(head),
            Tok::Pound => {
                if !self.is_start_of_freestanding_macro_expansion() {
                    self.consume_token();
                    self.error()
                } else {
                    self.parse_decl_macro_expansion(head)
                }
            }
            _ => {
                if self.is_ckw("actor") && self.peek().is(Tok::Identifier) {
                    self.tok.kind = Tok::ContextualKeyword;
                    self.parse_decl_nominal(head, DeclKind::Actor)
                } else if self.is_ckw("macro") && self.peek().is(Tok::Identifier) {
                    self.tok.kind = Tok::ContextualKeyword;
                    self.parse_decl_macro(head)
                } else if self.is_ckw("using")
                    && !self.peek().at_start_of_line
                    && matches!(self.peek().kind, Tok::AtSign | Tok::Identifier)
                {
                    self.consume_token();
                    if self.is(Tok::AtSign) {
                        self.consume_token();
                    }
                    self.consume_if(Tok::Identifier);
                    true
                } else if matches!(self.ctx.kind, CtxKind::Nominal(_) | CtxKind::Extension)
                    && at_start_of_line_or_previous_had_semi
                {
                    let next = self.peek();
                    let probably_var = self.tok.is_identifier_or_underscore()
                        && matches!(next.kind, Tok::Colon | Tok::Equal | Tok::Comma);
                    let probably_tuple = self.is(Tok::LParen) && next.is_identifier_or_underscore();
                    if probably_var || probably_tuple {
                        self.error();
                        self.parse_decl_var(head, false)
                    } else if self.tok.is_identifier_or_underscore() || self.tok.is_any_operator() {
                        self.error();
                        self.parse_decl_func(head, false)
                    } else {
                        self.error()
                    }
                } else {
                    self.error()
                }
            }
        };
        ok && attr_ok
    }

    fn parse_decl_pound_diagnostic(&mut self) -> bool {
        let mark = self.mark();
        self.consume_token();
        if !self.is(Tok::LParen) {
            return self.error();
        }
        self.parse_argument_list(Tok::LParen, Tok::RParen, false, false);
        self.node(mark, NodeKind::PoundDiagnostic);
        true
    }

    pub(crate) fn parse_line_directive(&mut self) -> bool {
        let is_line = self.is(Tok::PoundLine);
        self.consume_token();
        if is_line {
            self.error();
        }
        let was_in_pound_line_environment = std::mem::take(&mut self.in_pound_line_environment);
        if !is_line && !self.tok.at_start_of_line {
            if !self.consume_if(Tok::LParen) {
                return self.error();
            }
            if self.consume_if(Tok::RParen) {
                return was_in_pound_line_environment || self.error();
            }
            if !self.is_ckw("file") {
                return self.error();
            }
            self.consume_token();
            if !self.consume_if(Tok::Colon) {
                return self.error();
            }
            if !self.is_line_directive_file_name() {
                return self.error();
            }
            self.consume_token();
            if !self.consume_if(Tok::Comma) {
                return self.error();
            }
            if !self.is_ckw("line") {
                return self.error();
            }
            self.consume_token();
            if !self.consume_if(Tok::Colon) {
                return self.error();
            }
            if !self.is_line_directive_number() {
                return self.error();
            }
            self.consume_token();
            if !self.is(Tok::RParen) {
                return self.error();
            }
        } else {
            if self.tok.at_start_of_line {
                return was_in_pound_line_environment || self.error();
            }
            if !self.is_line_directive_number() {
                return self.error();
            }
            self.consume_token();
            if !self.is_line_directive_file_name() {
                return self.error();
            }
        }
        let mut end = self.tok.end as usize;
        while matches!(self.src.get(end), Some(b' ' | b'\t')) {
            end += 1;
        }
        let mut had_line_break = false;
        if self.src.get(end) == Some(&b'\r') {
            had_line_break = true;
            end += 1;
        }
        if self.src.get(end) == Some(&b'\n') {
            had_line_break = true;
        }
        if !had_line_break {
            return self.error();
        }
        self.consume_token();
        self.in_pound_line_environment = true;
        true
    }

    fn is_line_directive_file_name(&self) -> bool {
        if !self.is(Tok::StringLiteral) || self.tok.custom_delimiter_len > 0 {
            return false;
        }
        let text = self.tok_text();
        let mut at = 0;
        while at < text.len() {
            match text[at] {
                b'\\' if text.get(at + 1) == Some(&b'(') => return false,
                b'\\' => at += 2,
                _ => at += 1,
            }
        }
        true
    }

    fn is_line_directive_number(&self) -> bool {
        if !self.is(Tok::IntegerLiteral) {
            return false;
        }
        let digits = self.tok_text();
        let (radix, digits) = match digits {
            [b'0', b'x', rest @ ..] => (16, rest),
            [b'0', b'o', rest @ ..] => (8, rest),
            [b'0', b'b', rest @ ..] => (2, rest),
            _ => (10, digits),
        };
        let mut value = 0u32;
        for &digit in digits.iter().filter(|&&digit| digit != b'_') {
            let Some(digit) = (digit as char).to_digit(radix) else { return false };
            let Some(next) = value.checked_mul(radix).and_then(|v| v.checked_add(digit)) else { return false };
            value = next;
        }
        value != 0
    }

    fn parse_if_config_condition(&mut self) -> condition::Condition {
        let saved = self.in_pound_if_environment;
        self.in_pound_if_environment = true;
        let nodes = self.nodes.len();
        if self.tree {
            let start = self.tok.start;
            if !self.tok.at_start_of_line {
                self.parse_expr_sequence(false);
            }
            if !self.tok.at_start_of_line && self.tok.start == start {
                self.skip_until_token_or_end_of_line(Tok::Eof, Tok::Eof);
            }
        }
        self.in_pound_if_environment = saved;
        condition::evaluate(self.src, &self.nodes, nodes)
    }

    pub(crate) fn parse_if_config(&mut self, mut parse_elements: impl FnMut(&mut Self)) -> bool {
        let mut ok = true;
        let config = self.mark();
        let mut is_version_condition = false;
        loop {
            let clause = self.mark();
            let is_else = self.is(Tok::PoundElse);
            self.consume_token();
            if !is_else {
                let condition = self.parse_if_config_condition();
                is_version_condition = condition.skips_clause;
                if condition.has_error {
                    self.error();
                }
            }
            if !self.tok.at_start_of_line && !self.is(Tok::Eof) {
                self.error();
            }
            if !is_else {
                self.skip_until_token_or_end_of_line(Tok::Eof, Tok::Eof);
            }
            if is_version_condition {
                let errors = self.errors;
                let first_error = self.first_error;
                let lexer_diagnostics = self.l.diagnostics.len();
                let outer_clause = self.clause_depth.replace(0);
                self.end_clause_at_directive();
                parse_elements(self);
                self.errors = errors;
                self.first_error = first_error;
                self.l.diagnostics.truncate(lexer_diagnostics);
                while !matches!(self.tok.kind, Tok::PoundElseif | Tok::PoundElse | Tok::PoundEndif | Tok::Eof) {
                    self.skip_single();
                }
                self.clause_depth = outer_clause;
                self.reopen_clause_directive();
                self.end_clause_at_directive();
            } else {
                parse_elements(self);
            }
            self.node(clause, NodeKind::IfConfigClause);
            if matches!(self.tok.kind, Tok::PoundElse | Tok::PoundElseif) {
                continue;
            }
            if !self.consume_if(Tok::PoundEndif) {
                ok = self.error();
            } else if !self.tok.at_start_of_line && !self.is(Tok::Eof) {
                self.error();
                self.skip_until_token_or_end_of_line(Tok::Eof, Tok::Eof);
            }
            break;
        }
        self.node(config, NodeKind::IfConfigDecl);
        ok
    }

    fn parse_identifier_decl_name(&mut self, decl: usize, can_recover: impl Fn(&Self, &Token) -> bool) -> bool {
        if self.is(Tok::Identifier) {
            let token = self.tok;
            self.set_name(decl, &token);
            self.consume_token();
            if self.tok.is_identifier_or_underscore() && !self.is_contextual_decl_keyword() {
                self.error();
                self.consume_token();
            }
            return true;
        }
        if matches!(self.tok.kind, Tok::IntegerLiteral | Tok::FloatingLiteral) {
            let token = self.tok;
            self.set_name(decl, &token);
            self.consume_token();
            self.error();
            return true;
        }
        if self.tok.is_keyword() {
            self.error();
            let next = self.peek();
            if can_recover(self, &next) {
                let token = self.tok;
                self.set_name(decl, &token);
                self.consume_token();
                return true;
            }
            return false;
        }
        self.error()
    }

    fn diagnose_inner_scope(&mut self) -> bool {
        self.ctx.kind == CtxKind::Module || self.error()
    }

    fn parse_decl_import(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Import, head.start.min(keyword), keyword, head.attributes, head.modifiers);
        let mut ok = self.diagnose_inner_scope();
        if matches!(
            self.tok.kind,
            Tok::KwTypealias
                | Tok::KwStruct
                | Tok::KwClass
                | Tok::KwEnum
                | Tok::KwProtocol
                | Tok::KwVar
                | Tok::KwLet
                | Tok::KwFunc
        ) {
            self.consume_token();
        }
        let name_start = self.tok.start as usize;
        let path = self.mark();
        loop {
            if self.is(Tok::Identifier) || self.tok.is_any_operator() || self.tok.is_keyword() {
                self.consume_token();
            } else {
                ok = self.error();
                break;
            }
            if !self.consume_if(Tok::Period) {
                break;
            }
        }
        self.node(path, NodeKind::ImportPath);
        if (self.prev_end as usize) > name_start {
            self.decls[decl].name = Some(Span { start: name_start as u32, end: self.prev_end });
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_inheritance(&mut self, decl: usize) -> bool {
        let clause = self.mark();
        self.consume_token();
        let start = self.tok.start as usize;
        let mut ok = true;
        loop {
            let inherited = self.mark();
            if self.is(Tok::KwClass) {
                self.consume_token();
            } else {
                self.inheritance_entry = true;
                ok &= self.parse_type();
            }
            let has_comma = self.consume_if(Tok::Comma);
            self.node(inherited, NodeKind::InheritedType);
            if !has_comma {
                break;
            }
            if TRAILING_COMMA && matches!(self.tok.kind, Tok::LBrace | Tok::KwWhere) {
                break;
            }
        }
        self.decls[decl].inherits = Some((start, (self.prev_end as usize).max(start)));
        self.node(clause, NodeKind::InheritanceClause);
        ok
    }

    fn parse_decl_extension(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Extension, head.start, keyword, head.attributes, head.modifiers);
        let name_start = self.tok.start as usize;
        let mut ok = self.parse_type();
        if (self.prev_end as usize) > name_start {
            self.decls[decl].name = Some(Span { start: name_start as u32, end: self.prev_end });
        }
        if self.is(Tok::Colon) {
            ok &= self.parse_inheritance(decl);
        }
        if self.is(Tok::KwWhere) {
            ok &= self.parse_generic_where_clause();
        }
        ok &= self.parse_member_decl_list(decl, CtxKind::Extension);
        ok &= self.diagnose_inner_scope();
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_nominal(&mut self, head: DeclHead, kind: DeclKind) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(kind, head.start, keyword, head.attributes, head.modifiers);
        let mut ok = self.parse_identifier_decl_name(decl, |p, next| {
            next.is(Tok::Colon) || next.is(Tok::LBrace) || p.starts_with_less(next)
        });
        if !ok {
            self.finish_decl(decl);
            return false;
        }
        if kind == DeclKind::Protocol {
            if self.starts_with_less(&self.tok) {
                let clause = self.mark();
                self.consume_starting_less();
                loop {
                    let parameter = self.mark();
                    if self.is(Tok::Identifier) {
                        self.consume_token();
                    }
                    if self.is(Tok::Colon) {
                        self.consume_token();
                        ok &= self.parse_type();
                    }
                    if self.is(Tok::Equal) {
                        self.consume_token();
                        ok &= self.parse_type();
                    }
                    let has_comma = self.consume_if(Tok::Comma);
                    self.node(parameter, NodeKind::GenericParameter);
                    if !has_comma {
                        break;
                    }
                }
                if self.starts_with_greater(&self.tok) {
                    self.consume_starting_greater();
                } else {
                    ok = self.error();
                }
                self.node(clause, NodeKind::GenericParameterClause);
            }
        } else {
            ok &= self.maybe_parse_generic_params();
        }
        if self.is(Tok::Colon) {
            ok &= self.parse_inheritance(decl);
        }
        if self.is(Tok::KwWhere) {
            ok &= self.parse_generic_where_clause();
        }
        ok &= self.parse_member_decl_list(decl, CtxKind::Nominal(kind));
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_enum_case(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Case, head.start, keyword, head.attributes, head.modifiers);
        let mut ok = true;
        loop {
            let element = self.mark();
            if self.is(Tok::Identifier) {
                let token = self.tok;
                self.add_name(decl, &token);
                self.consume_token();
            } else if self.tok.is_keyword()
                && matches!(self.peek().kind, Tok::Comma | Tok::LParen | Tok::Equal | Tok::Semi | Tok::RBrace)
                || self.tok.is_keyword() && self.peek().at_start_of_line
            {
                self.error();
                self.consume_token();
            } else {
                ok = self.error();
                break;
            }
            if self.tok.is_following_lparen() {
                ok &= self.parse_parameter_clause(true, decl);
            }
            if self.is(Tok::Equal) {
                let initializer = self.mark();
                self.consume_token();
                ok &= self.parse_expr(false);
                self.node(initializer, NodeKind::InitializerClause);
            }
            let has_comma = self.consume_if(Tok::Comma);
            self.node(element, NodeKind::EnumCaseElement);
            if !has_comma {
                break;
            }
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_typealias(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Typealias, head.start, keyword, head.attributes, head.modifiers);
        let mut ok = self.parse_identifier_decl_name(decl, |p, next| {
            next.is(Tok::Colon) || next.is(Tok::Equal) || p.starts_with_less(next)
        });
        if ok {
            ok &= self.maybe_parse_generic_params();
            if self.is(Tok::Equal) || self.is(Tok::Colon) {
                self.consume_token();
                ok &= self.parse_type();
            }
            if self.is(Tok::KwWhere) {
                ok &= self.parse_generic_where_clause();
            }
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_associated_type(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::AssociatedType, head.start, keyword, head.attributes, head.modifiers);
        let mut ok = self.parse_identifier_decl_name(decl, |p, next| {
            next.is(Tok::Colon) || next.is(Tok::Equal) || p.starts_with_less(next)
        });
        if ok {
            if self.starts_with_less(&self.tok) {
                self.maybe_parse_generic_params();
            }
            if self.is(Tok::Colon) {
                ok &= self.parse_inheritance(decl);
            }
            if self.is(Tok::Equal) {
                self.consume_token();
                ok &= self.parse_type();
            }
            if self.is(Tok::KwWhere) {
                ok &= self.parse_generic_where_clause();
            }
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_operator(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Operator, head.start, keyword, head.attributes, head.modifiers);
        let has_modifier = |parser: &Self, name: &[u8]| {
            parser.modifiers[head.modifiers.0 as usize..head.modifiers.1 as usize]
                .iter()
                .any(|modifier| &parser.src[modifier.start as usize..modifier.end as usize] == name)
        };
        let is_prefix_or_postfix = has_modifier(self, b"prefix") || has_modifier(self, b"postfix");
        if has_modifier(self, b"postfix") && matches!(self.tok_text().first(), Some(b'?' | b'!')) {
            self.error();
        }
        if self.tok.is_any_operator()
            || matches!(
                self.tok.kind,
                Tok::ExclaimPostfix
                    | Tok::QuestionPostfix
                    | Tok::QuestionInfix
                    | Tok::AmpPrefix
                    | Tok::Equal
                    | Tok::Arrow
                    | Tok::Identifier
            )
        {
            let token = self.tok;
            self.set_name(decl, &token);
            self.consume_token();
        }
        if self.consume_if(Tok::Colon) {
            if !self.consume_if(Tok::Identifier) {
                self.error();
            }
            if is_prefix_or_postfix {
                self.error();
            }
            while self.consume_if(Tok::Comma) {
                self.consume_if(Tok::Identifier);
            }
        }
        let mut ok = true;
        if self.is(Tok::LBrace) {
            ok = self.error();
            self.consume_token();
            self.skip_until_decl_rbrace_or(Tok::RBrace, Tok::RBrace);
            self.consume_if(Tok::RBrace);
        }
        ok &= self.diagnose_inner_scope();
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_precedence_group(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::PrecedenceGroup, head.start, keyword, head.attributes, head.modifiers);
        let mut ok = self.diagnose_inner_scope();
        if self.is(Tok::Identifier) {
            let token = self.tok;
            self.set_name(decl, &token);
            self.consume_token();
        } else {
            ok = self.error();
            if !self.tok.at_start_of_line && !self.is(Tok::Eof) && self.peek().is(Tok::LBrace) {
                self.consume_token();
            }
        }
        if !self.is(Tok::LBrace) {
            self.finish_decl(decl);
            return ok && self.error();
        }
        let lbrace = self.consume_token();
        if ok {
            ok = self.parse_precedence_group_attributes();
        } else {
            self.skip_until_decl_rbrace_or(Tok::RBrace, Tok::RBrace);
        }
        self.consume_if(Tok::RBrace);
        self.decls[decl].body = Some((lbrace, self.prev_end as usize - 1));
        self.finish_decl(decl);
        ok
    }

    fn parse_precedence_group_attributes(&mut self) -> bool {
        let mut ok = true;
        let mut seen = [false; 4];
        while !self.is(Tok::RBrace) {
            let (index, kind) = match (self.tok.kind, self.tok_text()) {
                (Tok::Identifier, b"associativity") => (0, NodeKind::PrecedenceGroupAssociativity),
                (Tok::Identifier, b"assignment") => (1, NodeKind::PrecedenceGroupAssignment),
                (Tok::Identifier, b"higherThan") => (2, NodeKind::PrecedenceGroupRelation),
                (Tok::Identifier, b"lowerThan") => (3, NodeKind::PrecedenceGroupRelation),
                _ => {
                    self.skip_until_decl_rbrace_or(Tok::RBrace, Tok::RBrace);
                    return self.error();
                }
            };
            let mark = self.mark();
            if std::mem::replace(&mut seen[index], true) {
                ok = self.error();
            }
            self.consume_token();
            if !self.consume_if(Tok::Colon) {
                ok = self.error();
            }
            let value = match kind {
                NodeKind::PrecedenceGroupAssociativity => {
                    let identifier = self.is(Tok::Identifier);
                    if identifier {
                        if !matches!(self.tok_text(), b"none" | b"left" | b"right") {
                            ok = self.error();
                        }
                        self.consume_token();
                    }
                    identifier
                }
                NodeKind::PrecedenceGroupAssignment => self.consume_if(Tok::KwTrue) || self.consume_if(Tok::KwFalse),
                _ => loop {
                    if !self.consume_if(Tok::Identifier) {
                        break false;
                    }
                    if !self.consume_if(Tok::Comma) {
                        break true;
                    }
                },
            };
            self.node(mark, kind);
            if !value {
                self.skip_until_decl_rbrace_or(Tok::RBrace, Tok::RBrace);
                return self.error();
            }
        }
        ok
    }

    fn parse_decl_macro(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Macro, head.start, keyword, head.attributes, head.modifiers);
        let mut ok = self.parse_identifier_decl_name(decl, |p, next| {
            matches!(next.kind, Tok::LParen | Tok::Colon) || p.starts_with_less(next)
        });
        if ok {
            ok &= self.maybe_parse_generic_params();
            if self.is(Tok::LParen) {
                ok &= self.parse_parameter_clause(false, decl);
            } else {
                ok = self.error();
            }
            if self.consume_if(Tok::Arrow) {
                ok &= self.parse_type();
            }
            if self.consume_if(Tok::Equal) {
                ok &= self.parse_expr(false);
            }
            if self.is(Tok::KwWhere) {
                ok &= self.parse_generic_where_clause();
            }
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_macro_expansion(&mut self, head: DeclHead) -> bool {
        if self.tok.end != self.peek().start {
            self.error();
        }
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::MacroExpansion, head.start, keyword, head.attributes, head.modifiers);
        let token = self.tok;
        self.set_name(decl, &token);
        self.consume_token();
        let ok = self.with_ctx(Ctx { kind: CtxKind::Initializer, decl: Some(decl) }, |p| {
            p.parse_freestanding_macro_expansion_tail(false)
        });
        self.finish_decl(decl);
        ok
    }

    pub(crate) fn parse_freestanding_macro_expansion_tail(&mut self, is_expr_basic: bool) -> bool {
        let mut ok = true;
        if self.tok.is_any_operator()
            && self.tok_text() == b"<"
            && !self.tok.at_start_of_line
            && self.lookahead(|p| p.can_parse_generic_arguments())
        {
            self.can_parse_generic_arguments();
        }
        if self.tok.is_following_lparen() {
            ok &= self.parse_argument_list(Tok::LParen, Tok::RParen, is_expr_basic, true);
        } else if self.is(Tok::LBrace) && self.is_valid_trailing_closure(is_expr_basic) {
            ok &= self.parse_trailing_closures(is_expr_basic);
        }
        ok
    }

    fn parse_typed_pattern(&mut self, decl: usize) -> bool {
        let ok = self.parse_pattern(decl);
        if self.is(Tok::Colon) {
            let annotation = self.mark();
            self.consume_token();
            let type_start = self.tok.start;
            let type_ok = self.parse_type();
            if self.decls[decl].type_annotation.is_none() && self.prev_end > type_start {
                self.decls[decl].type_annotation = Some(Span { start: type_start, end: self.prev_end });
            }
            self.node(annotation, NodeKind::TypeAnnotation);
            return type_ok && ok;
        }
        ok
    }

    fn parse_pattern(&mut self, decl: usize) -> bool {
        let mark = self.mark();
        match self.tok.kind {
            Tok::KwUnderscore => {
                self.consume_token();
                self.node(mark, NodeKind::WildcardPattern);
                true
            }
            Tok::Identifier => {
                let token = self.tok;
                self.add_name(decl, &token);
                self.consume_token();
                self.node(mark, NodeKind::IdentifierPattern);
                true
            }
            Tok::LParen => {
                let ok = self.parse_pattern_tuple(decl);
                self.node(mark, NodeKind::TuplePattern);
                ok
            }
            Tok::KwLet | Tok::KwVar => {
                self.error();
                self.consume_token();
                let ok = self.parse_pattern(decl);
                self.node(mark, NodeKind::ValueBindingPattern);
                ok
            }
            _ => {
                if self.tok.is_keyword() {
                    self.error();
                    self.consume_token();
                    return false;
                }
                self.error()
            }
        }
    }

    fn parse_pattern_tuple(&mut self, decl: usize) -> bool {
        match self.tok.kind {
            Tok::LParen => {
                let start = self.consume_token();
                let mut ok = true;
                let mut first = true;
                loop {
                    if self.consume_if(Tok::RParen) {
                        break;
                    }
                    if !first && !self.consume_if(Tok::Comma) {
                        ok = self.error();
                        self.skip_until(Tok::RParen, Tok::RBrace);
                        self.consume_if(Tok::RParen);
                        break;
                    }
                    first = false;
                    if self.is(Tok::RParen) {
                        continue;
                    }
                    if self.tok.can_be_argument_label() && self.peek().is(Tok::Colon) && !self.is(Tok::KwUnderscore) {
                        self.consume_token();
                        self.consume_token();
                    }
                    ok &= self.parse_pattern(decl);
                    if self.is(Tok::Colon) {
                        let annotation = self.mark();
                        self.consume_token();
                        ok &= self.parse_type();
                        self.node(annotation, NodeKind::TypeAnnotation);
                    }
                    if self.tok.start as usize == start {
                        break;
                    }
                }
                ok
            }
            _ => self.error(),
        }
    }

    fn parse_decl_var(&mut self, head: DeclHead, has_binding_keyword: bool) -> bool {
        let is_let = self.is(Tok::KwLet);
        let keyword = if has_binding_keyword { self.consume_token() } else { self.tok.start as usize };
        let kind = if is_let { DeclKind::Let } else { DeclKind::Var };
        let decl = self.add_decl(kind, head.start, keyword, head.attributes, head.modifiers);
        if self.ctx.output_context() != Context::TypeBody
            && self.modifiers[head.modifiers.0 as usize..head.modifiers.1 as usize].iter().any(|modifier| {
                matches!(&self.src[modifier.start as usize..modifier.end as usize], b"static" | b"class")
            })
        {
            self.error();
        }
        let mut ok = true;
        let mut has_next = true;
        while has_next {
            let binding = self.mark();
            let saved = self.in_binding_pattern;
            self.in_binding_pattern = true;
            let pattern_ok = self.parse_typed_pattern(decl);
            self.in_binding_pattern = saved;
            if !pattern_ok {
                ok = false;
                break;
            }
            let mut has_init = false;
            if self.is(Tok::Equal) {
                let initializer = self.mark();
                self.consume_token();
                has_init = true;
                if self.decls[decl].value_start.is_none() {
                    self.decls[decl].value_start = Some(self.tok.start);
                }
                let init_ok =
                    self.with_ctx(Ctx { kind: CtxKind::Initializer, decl: Some(decl) }, |p| p.parse_expr(false));
                self.node(initializer, NodeKind::InitializerClause);
                if !init_ok {
                    ok = false;
                    break;
                }
            }
            if self.is(Tok::LBrace) && (!has_init || !self.tok.at_start_of_line || self.is_start_of_get_set_accessor())
            {
                ok &= self.parse_decl_var_get_set(decl);
            }
            has_next = self.consume_if(Tok::Comma);
            self.node(binding, NodeKind::PatternBinding);
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_var_get_set(&mut self, decl: usize) -> bool {
        let lbrace = self.tok.start as usize;
        let in_protocol = matches!(self.ctx.kind, CtxKind::Nominal(DeclKind::Protocol));
        let (first, last) = self.decls[decl].attributes;
        let let_with_accessors = self.decls[decl].kind == DeclKind::Let
            && !self.attributes[first as usize..last as usize].iter().any(|attribute| {
                self.src[attribute.range.start as usize + 1..attribute.range.end as usize].trim_ascii_start()
                    == b"_hasStorage"
            });
        let ok = self.parse_get_set(decl, in_protocol, false, let_with_accessors);
        if let_with_accessors {
            self.error();
        }
        if self.decls[decl].body.is_none() {
            self.decls[decl].body = Some((lbrace, (self.prev_end as usize).saturating_sub(1)));
        }
        ok
    }

    fn parse_get_set(&mut self, decl: usize, parsing_limited_syntax: bool, is_subscript: bool, invalid: bool) -> bool {
        let block = self.mark();
        let (ok, seen, failed) = self.parse_get_set_body(decl, parsing_limited_syntax);
        self.classify_accessors(seen, invalid || failed, is_subscript);
        self.node(block, NodeKind::AccessorBlock);
        ok
    }

    fn parse_get_set_body(&mut self, decl: usize, parsing_limited_syntax: bool) -> (bool, u16, bool) {
        let accessor_ctx = Ctx { kind: CtxKind::Function { is_init: false, is_coroutine: false }, decl: Some(decl) };
        if self.peek().is(Tok::RBrace) {
            self.consume_token();
            self.consume_token();
            return (true, if parsing_limited_syntax { 0 } else { Accessor::Get.bit() }, false);
        }
        let position = self.position();
        self.consume_token();
        if self.is(Tok::AtSign) && self.ckw(&self.peek(), "_accessorBlock") {
            self.consume_token();
            self.consume_token();
        }
        let mut ok = true;
        let mut failed = false;
        let mut is_first_accessor = true;
        let mut seen = 0u16;
        let mut effectful_get = false;
        while !matches!(self.tok.kind, Tok::RBrace | Tok::Eof) {
            let accessor = self.mark();
            let introducer = self.parse_accessor_introducer();
            let Some((kind, silgen)) = introducer else {
                if parsing_limited_syntax {
                    ok = self.error();
                    failed = true;
                    break;
                }
                if !is_first_accessor {
                    self.error();
                    self.skip_until(Tok::RBrace, Tok::RBrace);
                    break;
                }
                self.backtrack(position);
                let lbrace = self.tok.start as usize;
                let body_ok = self.parse_body(accessor_ctx);
                self.decls[decl].body = Some((lbrace, (self.prev_end as usize).saturating_sub(1)));
                return (body_ok, Accessor::Get.bit(), false);
            };
            is_first_accessor = false;
            if parsing_limited_syntax && !kind.allowed_in_limited_syntax() {
                self.error();
                continue;
            }
            if parsing_limited_syntax && self.consume_if(Tok::Semi) {
                self.node(accessor, NodeKind::Accessor);
                continue;
            }
            if parsing_limited_syntax && self.is(Tok::LParen) {
                self.error();
            }
            if self.is(Tok::LParen) {
                self.skip_single();
            }
            if self.is_effects_specifier(&self.tok) {
                if kind == Accessor::Get {
                    while self.is_effects_specifier(&self.tok) {
                        ok &= self.parse_effects_specifier();
                    }
                    if !effectful_get && seen & !Accessor::Get.bit() != 0 {
                        self.error();
                    }
                    effectful_get = true;
                } else {
                    while self.is_effects_specifier(&self.tok) {
                        self.error();
                        self.consume_token();
                    }
                }
            }
            if effectful_get && kind != Accessor::Get {
                self.error();
            }
            if seen & kind.bit() != 0 {
                self.error();
            }
            seen |= kind.bit();
            if matches!(kind, Accessor::YieldingBorrow | Accessor::YieldingMutate) {
                self.error();
            }
            if matches!(kind, Accessor::Borrow | Accessor::Mutate)
                && !matches!(self.ctx.kind, CtxKind::Nominal(_) | CtxKind::Extension)
            {
                self.error();
            }
            if parsing_limited_syntax {
                if self.is(Tok::LBrace) {
                    self.error();
                }
                self.node(accessor, NodeKind::Accessor);
                continue;
            }
            if !self.is(Tok::LBrace) {
                self.node(accessor, NodeKind::Accessor);
                if silgen {
                    continue;
                }
                ok = self.error();
                failed = true;
                break;
            }
            let ctx =
                Ctx { kind: CtxKind::Function { is_init: false, is_coroutine: kind.is_coroutine() }, decl: Some(decl) };
            ok &= self.parse_body(ctx);
            self.node(accessor, NodeKind::Accessor);
        }
        if !ok {
            self.skip_until(Tok::RBrace, Tok::RBrace);
        }
        (ok & (self.consume_if(Tok::RBrace) || self.error()), seen, failed)
    }

    fn parse_accessor_introducer(&mut self) -> Option<(Accessor, bool)> {
        let position = self.position();
        let attributes = self.attributes.len();
        self.parse_decl_attribute_list(false);
        let silgen = self.attributes[attributes..].iter().any(|attribute| {
            self.src[attribute.range.start as usize + 1..attribute.range.end as usize]
                .trim_ascii_start()
                .starts_with(b"_silgen_name")
        });
        if self.is(Tok::Identifier)
            && !self.tok.escaped_identifier
            && matches!(self.tok_text(), b"mutating" | b"nonmutating" | b"__consuming" | b"consuming" | b"borrowing")
        {
            self.consume_token();
        }
        if !(self.is(Tok::Identifier) || self.is(Tok::KwInit)) || self.tok.escaped_identifier {
            self.backtrack(position);
            return None;
        }
        let kind = match self.tok_text() {
            b"get" => Accessor::Get,
            b"_distributed_get" => Accessor::DistributedGet,
            b"set" => Accessor::Set,
            b"_read" => Accessor::Read,
            b"_modify" => Accessor::Modify,
            b"willSet" => Accessor::WillSet,
            b"didSet" => Accessor::DidSet,
            b"unsafeAddress" => Accessor::Address,
            b"unsafeMutableAddress" => Accessor::MutableAddress,
            b"init" => Accessor::Init,
            b"borrow" => Accessor::Borrow,
            b"mutate" => Accessor::Mutate,
            b"yielding" => {
                self.consume_token();
                match self.tok_text() {
                    b"borrow" => Accessor::YieldingBorrow,
                    b"mutate" => Accessor::YieldingMutate,
                    _ => {
                        self.backtrack(position);
                        return None;
                    }
                }
            }
            _ => {
                self.backtrack(position);
                return None;
            }
        };
        self.consume_token();
        if self.is(Tok::Eof) {
            self.backtrack(position);
            return None;
        }
        if !matches!(self.tok.kind, Tok::LBrace | Tok::RBrace | Tok::LParen | Tok::Semi | Tok::AtSign)
            && !self.is_effects_specifier(&self.tok)
            && !self.is_accessor_name()
            && !matches!(
                self.tok_text(),
                b"mutating"
                    | b"nonmutating"
                    | b"borrowing"
                    | b"consuming"
                    | b"__consuming"
                    | b"distributed"
                    | b"nonisolated"
            )
        {
            self.backtrack(position);
            return None;
        }
        Some((kind, silgen))
    }

    fn is_accessor_name(&self) -> bool {
        matches!(
            self.tok_text(),
            b"get"
                | b"_distributed_get"
                | b"set"
                | b"_read"
                | b"_modify"
                | b"willSet"
                | b"didSet"
                | b"unsafeAddress"
                | b"unsafeMutableAddress"
                | b"init"
                | b"borrow"
                | b"mutate"
                | b"yielding"
        )
    }

    fn classify_accessors(&mut self, seen: u16, invalid: bool, is_subscript: bool) {
        let has = |kind: Accessor| seen & kind.bit() != 0;
        let conflict = |p: &mut Self, first: Accessor, second: Accessor| {
            if has(first) && has(second) {
                p.error();
            }
        };
        if is_subscript && (has(Accessor::WillSet) || has(Accessor::DidSet)) {
            self.error();
        }
        if has(Accessor::Get) {
            for second in [Accessor::Read, Accessor::YieldingBorrow, Accessor::Address, Accessor::Borrow] {
                conflict(self, Accessor::Get, second);
            }
        } else if has(Accessor::Read) {
            for second in [Accessor::YieldingBorrow, Accessor::Address, Accessor::Borrow] {
                conflict(self, Accessor::Read, second);
            }
        } else if has(Accessor::YieldingBorrow) {
            for second in [Accessor::Address, Accessor::Borrow] {
                conflict(self, Accessor::YieldingBorrow, second);
            }
        } else if has(Accessor::Address) {
            if has(Accessor::Borrow) {
                self.error();
            }
        } else if !has(Accessor::Borrow)
            && !invalid
            && ([
                Accessor::Init,
                Accessor::Set,
                Accessor::Modify,
                Accessor::YieldingMutate,
                Accessor::MutableAddress,
                Accessor::Mutate,
            ]
            .into_iter()
            .any(has)
                || is_subscript)
        {
            self.error();
        }
        if has(Accessor::Set) {
            for second in [Accessor::MutableAddress, Accessor::Mutate] {
                conflict(self, Accessor::Set, second);
            }
        } else if has(Accessor::Modify) {
            for second in [Accessor::YieldingMutate, Accessor::MutableAddress] {
                conflict(self, Accessor::Modify, second);
            }
        } else {
            conflict(self, Accessor::Mutate, Accessor::MutableAddress);
        }
        if has(Accessor::Init)
            && (self.ctx.kind == CtxKind::Extension || !matches!(self.ctx.kind, CtxKind::Nominal(_)) || is_subscript)
        {
            self.error();
        }
        if has(Accessor::Borrow)
            && [Accessor::Set, Accessor::Modify, Accessor::YieldingMutate, Accessor::MutableAddress]
                .into_iter()
                .any(has)
        {
            self.error();
        }
        if has(Accessor::Mutate)
            && [Accessor::Get, Accessor::Read, Accessor::YieldingBorrow, Accessor::Address].into_iter().any(has)
        {
            self.error();
        }
    }

    fn parse_decl_func(&mut self, head: DeclHead, has_func_keyword: bool) -> bool {
        let keyword = if has_func_keyword { self.consume_token() } else { self.tok.start as usize };
        let decl = self.add_decl(DeclKind::Func, head.start, keyword, head.attributes, head.modifiers);
        if self.tok.is_any_operator() || matches!(self.tok.kind, Tok::ExclaimPostfix | Tok::AmpPrefix) {
            let mut text = self.tok_text();
            let next = self.peek();
            if text.len() > 1 && text.last() == Some(&b'<') && matches!(next.kind, Tok::Identifier | Tok::KwLet) {
                text = &text[..text.len() - 1];
            }
            let start = self.tok.start;
            self.decls[decl].name = Some(Span { start, end: start + text.len() as u32 });
            let len = text.len();
            self.consume_starting_character_of_current_token(Tok::OperBinarySpaced, len);
        } else if !self.parse_identifier_decl_name(decl, |p, next| {
            matches!(next.kind, Tok::LParen | Tok::Arrow | Tok::LBrace) || p.starts_with_less(next)
        }) {
            self.finish_decl(decl);
            return false;
        }
        let mut ok = self.maybe_parse_generic_params();
        ok &= self.parse_function_signature(decl);
        if self.is(Tok::KwWhere) {
            ok &= self.parse_generic_where_clause();
        }
        if matches!(self.ctx.kind, CtxKind::Nominal(DeclKind::Protocol)) {
            if self.is(Tok::LBrace) {
                self.error();
                self.skip_single();
            }
        } else {
            ok &= self.parse_abstract_function_body(decl, false);
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_abstract_function_body(&mut self, decl: usize, is_init: bool) -> bool {
        if !self.is(Tok::LBrace) {
            return true;
        }
        let lbrace = self.tok.start as usize;
        let ctx = Ctx { kind: CtxKind::Function { is_init, is_coroutine: false }, decl: Some(decl) };
        let ok = self.parse_body(ctx);
        self.decls[decl].body = Some((lbrace, (self.prev_end as usize).saturating_sub(1)));
        ok
    }

    fn parse_body(&mut self, ctx: Ctx) -> bool {
        if self.skip_bodies && self.is(Tok::LBrace) {
            let position = self.position();
            let block = self.mark();
            self.consume_token();
            let tree = std::mem::replace(&mut self.tree, false);
            self.slash_seen = self.bare_slash_regex.then_some(false);
            self.skip_until(Tok::RBrace, Tok::RBrace);
            self.tree = tree;
            let may_hold_regex = self.slash_seen.take() == Some(true);
            if !may_hold_regex {
                let ok = self.consume_if(Tok::RBrace) || self.error();
                self.node(block, NodeKind::CodeBlock);
                return ok;
            }
            self.backtrack(position);
        }
        self.with_ctx(ctx, |p| p.parse_brace_item_list())
    }

    fn parse_decl_init(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Init, head.start, keyword, head.attributes, head.modifiers);
        if self.ctx.output_context() != Context::TypeBody {
            self.error();
        }
        if matches!(self.tok.kind, Tok::QuestionPostfix | Tok::ExclaimPostfix) {
            self.consume_token();
        } else if (self.tok.is_any_operator()) && matches!(self.tok_text().first(), Some(b'?') | Some(b'!')) {
            self.consume_starting_character_of_current_token(Tok::QuestionPostfix, 1);
        }
        let mut ok = self.maybe_parse_generic_params();
        if self.is(Tok::LParen) {
            ok &= self.parse_function_signature(decl);
        } else {
            ok = self.error();
        }
        if self.is(Tok::KwWhere) {
            ok &= self.parse_generic_where_clause();
        }
        if !matches!(self.ctx.kind, CtxKind::Nominal(DeclKind::Protocol)) {
            ok &= self.parse_abstract_function_body(decl, true);
        }
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_deinit(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Deinit, head.start, keyword, head.attributes, head.modifiers);
        if self.is(Tok::LParen) {
            self.error();
            self.skip_single();
        }
        while self.is_effects_specifier(&self.tok) {
            self.consume_token();
        }
        let ok = self.parse_abstract_function_body(decl, false);
        self.finish_decl(decl);
        ok
    }

    fn parse_decl_subscript(&mut self, head: DeclHead) -> bool {
        let keyword = self.consume_token();
        let decl = self.add_decl(DeclKind::Subscript, head.start, keyword, head.attributes, head.modifiers);
        if self.ctx.output_context() != Context::TypeBody {
            self.error();
        }
        let mut ok = self.maybe_parse_generic_params();
        if self.is(Tok::LParen) {
            ok &= self.parse_parameter_clause(false, decl);
        } else {
            ok = self.error();
        }
        while self.is_effects_specifier(&self.tok) {
            ok &= self.parse_effects_specifier();
        }
        if self.consume_if(Tok::Arrow) {
            ok &= self.parse_type();
        } else {
            ok = self.error();
        }
        if self.is(Tok::KwWhere) {
            ok &= self.parse_generic_where_clause();
        }
        if self.is(Tok::LBrace) {
            let in_protocol = matches!(self.ctx.kind, CtxKind::Nominal(DeclKind::Protocol));
            let lbrace = self.tok.start as usize;
            ok &= self.parse_get_set(decl, in_protocol, true, false);
            if self.decls[decl].body.is_none() {
                self.decls[decl].body = Some((lbrace, (self.prev_end as usize).saturating_sub(1)));
            }
        } else if ok {
            ok = self.error();
        }
        self.finish_decl(decl);
        ok
    }

    pub(crate) fn parse_function_signature(&mut self, decl: usize) -> bool {
        let signature = self.mark();
        let mut ok = true;
        if self.is(Tok::LParen) {
            ok &= self.parse_parameter_clause(false, decl);
        } else {
            ok = self.error();
        }
        let effects = self.mark();
        let mut any_effect = false;
        while self.is_effects_specifier(&self.tok) {
            any_effect = true;
            ok &= self.parse_effects_specifier();
        }
        if any_effect {
            self.node(effects, NodeKind::EffectSpecifiers);
        }
        if self.is(Tok::Arrow) {
            let ret = self.mark();
            self.consume_token();
            if self.is_ckw("sending") {
                self.consume_token();
            }
            ok &= self.parse_type();
            while self.is_effects_specifier(&self.tok) {
                self.consume_token();
            }
            self.node(ret, NodeKind::ReturnClause);
        }
        self.node(signature, NodeKind::FunctionSignature);
        ok
    }

    pub(crate) fn parse_parameter_clause(&mut self, enum_element: bool, decl: usize) -> bool {
        let clause = self.mark();
        let left = self.consume_token();
        let ok = self.parse_list(Tok::RParen, left, |p| {
            let parameter = p.mark();
            let ok = p.parse_parameter(enum_element, decl);
            p.node(parameter, NodeKind::Parameter);
            ok
        });
        self.node(clause, NodeKind::ParameterClause);
        ok
    }

    fn parse_parameter(&mut self, enum_element: bool, decl: usize) -> bool {
        if !enum_element {
            self.parse_decl_attribute_list(false);
        }
        while self.is(Tok::KwInout)
            || ((self.is_ckw("__shared") || self.is_ckw("__owned")) && self.peek().can_be_argument_label())
        {
            self.error();
            self.consume_token();
        }
        let mut ok = true;
        if self.starts_parameter_name(false) {
            self.consume_token();
            if self.tok.can_be_argument_label() && !self.is(Tok::Colon) {
                self.consume_token();
            }
            if !self.consume_if(Tok::Colon) {
                return self.error();
            }
            ok &= self.parse_type();
        } else {
            ok &= self.parse_type();
            if !enum_element {
                self.error();
            }
        }
        if self.tok.is_ellipsis(self.src) {
            self.consume_token();
        }
        if self.is(Tok::Equal) {
            let initializer = self.mark();
            self.consume_token();
            ok &= self.with_ctx(Ctx { kind: CtxKind::Initializer, decl: Some(decl) }, |p| p.parse_expr(false));
            self.node(initializer, NodeKind::InitializerClause);
        }
        ok
    }

    pub(crate) fn starts_parameter_name(&mut self, is_closure: bool) -> bool {
        if !self.tok.can_be_argument_label() {
            return false;
        }
        let next = self.peek();
        if next.is(Tok::Colon) {
            return true;
        }
        if next.can_be_argument_label() {
            let specifier = [
                "isolated",
                "some",
                "any",
                "each",
                "__shared",
                "__owned",
                "borrowing",
                "consuming",
                "sending",
                "_const",
            ]
            .iter()
            .any(|keyword| self.is_ckw(keyword))
                || self.is(Tok::KwRepeat);
            if !specifier {
                return true;
            }
            return self.lookahead(|p| {
                p.consume_token();
                p.consume_token();
                if p.is(Tok::Colon) {
                    return true;
                }
                p.tok.can_be_argument_label() && p.peek().is(Tok::Colon)
            });
        }
        if self.is_optional_token(&next) || self.is_implicitly_unwrapped_optional_token(&next) {
            return false;
        }
        is_closure
    }

    pub(crate) fn maybe_parse_generic_params(&mut self) -> bool {
        if !self.starts_with_less(&self.tok) {
            return true;
        }
        let clause = self.mark();
        let ok = self.parse_generic_parameters();
        self.node(clause, NodeKind::GenericParameterClause);
        ok
    }

    fn parse_generic_parameters(&mut self) -> bool {
        self.consume_starting_less();
        let mut ok = true;
        loop {
            let parameter = self.mark();
            while self.is(Tok::AtSign) {
                self.skip_any_attribute();
            }
            if self.is_ckw("each") || self.is(Tok::KwLet) {
                self.consume_token();
            }
            if matches!(self.tok.kind, Tok::Identifier | Tok::KwSelf | Tok::KwCapitalSelf) {
                self.consume_token();
            } else {
                ok = self.error();
                break;
            }
            if self.consume_if(Tok::Colon) {
                if self.is(Tok::KwClass) {
                    self.consume_token();
                } else {
                    ok &= self.parse_type();
                }
            }
            let has_comma = self.consume_if(Tok::Comma);
            self.node(parameter, NodeKind::GenericParameter);
            if !has_comma || self.starts_with_greater(&self.tok) {
                break;
            }
        }
        if self.is(Tok::KwWhere) {
            ok &= self.parse_generic_where_clause();
            self.error();
        }
        if self.starts_with_greater(&self.tok) {
            self.consume_starting_greater();
        } else {
            ok = self.error();
            self.skip_until_greater_in_type_list(false);
        }
        ok
    }

    pub(crate) fn parse_generic_where_clause(&mut self) -> bool {
        let clause = self.mark();
        let ok = self.parse_generic_where_clause_body();
        self.node(clause, NodeKind::GenericWhereClause);
        ok
    }

    fn parse_generic_where_clause_body(&mut self) -> bool {
        self.consume_token();
        let mut ok = true;
        loop {
            let requirement = self.mark();
            while self.is(Tok::AtSign) {
                self.skip_any_attribute();
            }
            if !self.parse_type_or_value() {
                ok = self.error();
                break;
            }
            if self.consume_if(Tok::Colon) {
                if self.is(Tok::KwClass) {
                    self.consume_token();
                } else if !self.parse_type() {
                    ok = self.error();
                    break;
                }
                if self.is(Tok::LParen) {
                    self.skip_single();
                }
            } else if self.tok.is_any_operator() && self.tok_text() == b"==" {
                self.consume_token();
                if !self.parse_type_or_value() {
                    ok = self.error();
                    break;
                }
            } else {
                ok = self.error();
                break;
            }
            let has_comma = self.consume_if(Tok::Comma);
            self.node(requirement, NodeKind::Requirement);
            if !has_comma {
                break;
            }
            if TRAILING_COMMA && self.is(Tok::LBrace) {
                break;
            }
        }
        ok
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use crate::swiftparse::parser::{Options, parse_tree};

    #[test]
    fn parseDeclAttributeList_WithSwiftVersionElse_RetainsElseAttributes() {
        let source = b"#if swift(>=6.0)\n@Sendable\n#else\n@MainActor\n#endif\nstruct Foo {}";
        let tree = parse_tree(source, Options::default());
        let names: Vec<_> = tree
            .parsed
            .attributes
            .iter()
            .map(|attribute| &source[attribute.range.start as usize + 1..attribute.range.end as usize])
            .collect();

        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
        assert!(names.iter().any(|name| name.starts_with(b"MainActor")), "{names:?}");
    }

    #[test]
    fn parseAccessorIntroducer_WithGetFollowedByOperator_UsesImplicitGetter() {
        let tree = parse_tree(b"struct S { var x: Int { get + 1 } }", Options::default());

        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
    }

    #[test]
    fn parseAccessorIntroducer_WithProtocolSemicolon_ContinuesAccessorList() {
        let tree = parse_tree(b"protocol P { var x: Int { get; set; } }", Options::default());

        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
    }
}
