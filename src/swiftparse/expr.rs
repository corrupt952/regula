// Ported from swiftlang/swift lib/Parse/ParseExpr.cpp (swift-6.4.2-RELEASE) and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::decl::BraceItemListKind;
use crate::swiftparse::lexer::ForwardSlashRegexMode;
use crate::swiftparse::parser::{Ctx, CtxKind, DO_EXPRESSIONS, Parser};
use crate::swiftparse::token::{Tok, Token};
use crate::swiftparse::tree::{Mark, NodeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Primary {
    LiteralOrTuple,
    Other,
}

impl<'a> Parser<'a> {
    pub(crate) fn parse_expr(&mut self, is_expr_basic: bool) -> bool {
        self.with_depth(false, |p| {
            if p.in_binding_pattern && matches!(p.tok.kind, Tok::KwVar | Tok::KwLet | Tok::KwIs) {
                return p.parse_matching_pattern(false);
            }
            p.parse_expr_sequence(is_expr_basic)
        })
    }

    pub(crate) fn parse_expr_sequence(&mut self, is_expr_basic: bool) -> bool {
        let sequence = self.mark();
        let mut operators = 0u32;
        let ok = self.parse_expr_sequence_elements(is_expr_basic, &mut operators);
        if operators > 0 {
            self.node(sequence, NodeKind::SequenceExpr);
        }
        ok
    }

    fn parse_expr_sequence_elements(&mut self, is_expr_basic: bool, operators: &mut u32) -> bool {
        loop {
            if !self.parse_expr_sequence_element(is_expr_basic) {
                return false;
            }
            loop {
                if self.in_pound_if_environment && self.tok.at_start_of_line {
                    return true;
                }
                let operator = self.mark();
                *operators += 1;
                match self.tok.kind {
                    Tok::OperBinarySpaced | Tok::OperBinaryUnspaced => {
                        if self.tok_text() == b"&&"
                            && matches!(
                                self.peek().kind,
                                Tok::PoundAvailable
                                    | Tok::PoundUnavailable
                                    | Tok::PoundHasSymbol
                                    | Tok::KwLet
                                    | Tok::KwVar
                                    | Tok::KwCase
                            )
                        {
                            *operators -= 1;
                            return true;
                        }
                        self.consume_token();
                        self.node(operator, NodeKind::BinaryOperatorExpr);
                        break;
                    }
                    Tok::QuestionInfix => {
                        self.consume_token();
                        if !self.with_depth(false, |p| p.parse_expr_sequence(is_expr_basic)) {
                            return false;
                        }
                        if !self.consume_if(Tok::Colon) {
                            return self.error();
                        }
                        self.node(operator, NodeKind::TernaryExpr);
                        break;
                    }
                    Tok::Equal => {
                        if self.in_binding_pattern {
                            *operators -= 1;
                            return true;
                        }
                        self.consume_token();
                        self.node(operator, NodeKind::AssignmentExpr);
                        break;
                    }
                    Tok::KwIs => {
                        if !self.parse_expr_is() {
                            return false;
                        }
                        self.node(operator, NodeKind::IsExpr);
                        continue;
                    }
                    Tok::KwAs => {
                        if !self.parse_expr_as() {
                            return false;
                        }
                        self.node(operator, NodeKind::AsExpr);
                        continue;
                    }
                    Tok::Identifier
                        if self.is_ckw("async") && matches!(self.peek().kind, Tok::Arrow | Tok::KwThrows) =>
                    {
                        if !self.parse_expr_arrow() {
                            return false;
                        }
                        self.node(operator, NodeKind::ArrowExpr);
                        break;
                    }
                    Tok::Arrow | Tok::KwThrows => {
                        if !self.parse_expr_arrow() {
                            return false;
                        }
                        self.node(operator, NodeKind::ArrowExpr);
                        break;
                    }
                    _ => {
                        *operators -= 1;
                        return true;
                    }
                }
            }
        }
    }

    fn parse_expr_is(&mut self) -> bool {
        self.consume_token();
        self.parse_type()
    }

    pub(crate) fn parse_expr_as(&mut self) -> bool {
        self.consume_token();
        if matches!(self.tok.kind, Tok::QuestionPostfix | Tok::ExclaimPostfix) {
            self.consume_token();
        }
        self.parse_type()
    }

    fn parse_expr_arrow(&mut self) -> bool {
        let mut ok = true;
        while self.is_effects_specifier(&self.tok) {
            ok &= self.parse_effects_specifier();
        }
        if !self.consume_if(Tok::Arrow) {
            return self.error();
        }
        ok
    }

    fn parse_prefixed_element(&mut self, is_expr_basic: bool, kind: NodeKind, contextual: bool) -> bool {
        let mark = self.mark();
        if contextual {
            self.tok.kind = Tok::ContextualKeyword;
        }
        self.consume_token();
        let ok = self.with_depth(false, |p| p.parse_expr_sequence_element(is_expr_basic));
        self.node(mark, kind);
        ok
    }

    fn parse_expr_sequence_element(&mut self, is_expr_basic: bool) -> bool {
        if !self.for_each_pattern
            && let Some(ok) = self.parse_contextual_prefixed_element(is_expr_basic)
        {
            return ok;
        }
        let mark = self.mark();
        let had_try = self.consume_if(Tok::KwTry);
        if had_try && matches!(self.tok.kind, Tok::ExclaimPostfix | Tok::QuestionPostfix) {
            self.consume_token();
        }
        self.parse_expr_sequence_element_after_try(is_expr_basic, mark, had_try)
    }

    fn parse_contextual_prefixed_element(&mut self, is_expr_basic: bool) -> Option<bool> {
        let next = self.peek();
        let is_replaceable_async =
            self.is_ckw("async") && !next.at_start_of_line && matches!(next.kind, Tok::Identifier | Tok::KwTry);
        if self.is_ckw("await") || is_replaceable_async {
            return Some(self.parse_prefixed_element(is_expr_basic, NodeKind::AwaitExpr, true));
        }
        if self.is_ckw("unsafe")
            && !(next.at_start_of_line
                || matches!(
                    next.kind,
                    Tok::RParen
                        | Tok::RBrace
                        | Tok::RSquare
                        | Tok::Equal
                        | Tok::Colon
                        | Tok::Comma
                        | Tok::Semi
                        | Tok::QuestionInfix
                        | Tok::KwIs
                        | Tok::KwAs
                        | Tok::KwWhere
                        | Tok::KwElse
                        | Tok::KwIn
                        | Tok::Eof
                )
                || (is_expr_basic && next.is(Tok::LBrace))
                || next.is(Tok::Period)
                || (matches!(next.kind, Tok::LParen | Tok::LSquare) && next.start == self.tok.end)
                || next.is_binary_operator_like()
                || next.is_postfix_operator_like())
        {
            return Some(self.parse_prefixed_element(is_expr_basic, NodeKind::UnsafeExpr, true));
        }
        if (self.is_ckw("consume") || self.is_ckw("copy"))
            && matches!(next.kind, Tok::Identifier | Tok::KwSelf | Tok::Dollarident | Tok::CodeComplete)
            && !next.at_start_of_line
        {
            let kind = if self.is_ckw("consume") { NodeKind::ConsumeExpr } else { NodeKind::CopyExpr };
            return Some(self.parse_prefixed_element(is_expr_basic, kind, true));
        }
        if self.is_ckw("any")
            && (next.is(Tok::Identifier) || next.is_contextual_punctuator(self.src, "~"))
            && !next.at_start_of_line
        {
            let mark = self.mark();
            let ok = self.parse_type();
            self.node(mark, NodeKind::TypeExpr);
            return Some(ok);
        }
        if self.is(Tok::KwRepeat) {
            let mark = self.mark();
            self.consume_token();
            let ok = self.parse_expr(is_expr_basic);
            self.node(mark, NodeKind::PackExpansionExpr);
            return Some(ok);
        }
        if self.is_ckw("each")
            && matches!(next.kind, Tok::Identifier | Tok::KwSelf | Tok::Dollarident)
            && !next.at_start_of_line
        {
            return Some(self.parse_prefixed_element(is_expr_basic, NodeKind::EachExpr, false));
        }
        None
    }

    fn parse_expr_sequence_element_after_try(&mut self, is_expr_basic: bool, mark: Mark, had_try: bool) -> bool {
        if matches!(self.tok.kind, Tok::AtSign | Tok::KwInout)
            || self.is_ckw("nonisolated")
            || (self.is_parameter_specifier() && !self.peek().at_start_of_line)
        {
            let is_type = self.lookahead(|p| p.can_parse_type());
            if is_type {
                let type_mark = self.mark();
                let ok = self.parse_type();
                self.node(type_mark, NodeKind::TypeExpr);
                if had_try {
                    self.node(mark, NodeKind::TryExpr);
                }
                return ok;
            }
        }

        if had_try {
            let ok = self.with_depth(false, |p| p.parse_expr_sequence_element(is_expr_basic));
            self.node(mark, NodeKind::TryExpr);
            ok
        } else {
            self.parse_expr_unary(is_expr_basic)
        }
    }

    fn parse_expr_unary(&mut self, is_expr_basic: bool) -> bool {
        self.try_lex_regex_literal(false);

        if matches!(self.tok.kind, Tok::KwIf | Tok::KwSwitch) || (DO_EXPRESSIONS && self.is(Tok::KwDo)) {
            return self.parse_stmt();
        }

        let mark = self.mark();
        let (ok, kind) = match self.tok.kind {
            Tok::AmpPrefix => {
                self.consume_token();
                (self.parse_expr_unary(is_expr_basic), NodeKind::InOutExpr)
            }
            Tok::Backslash => (self.parse_expr_key_path(), NodeKind::KeyPathExpr),
            Tok::OperPostfix => {
                self.error();
                self.tok.kind = Tok::OperPrefix;
                self.consume_token();
                (self.parse_expr_unary(is_expr_basic), NodeKind::PrefixOperatorExpr)
            }
            Tok::OperPrefix => {
                self.consume_token();
                (self.parse_expr_unary(is_expr_basic), NodeKind::PrefixOperatorExpr)
            }
            Tok::OperBinarySpaced | Tok::OperBinaryUnspaced => {
                self.error();
                self.consume_token();
                (self.parse_expr_unary(is_expr_basic), NodeKind::PrefixOperatorExpr)
            }
            _ => return self.parse_expr_postfix(is_expr_basic),
        };
        self.node(mark, kind);
        ok
    }

    fn try_lex_regex_literal(&mut self, for_unapplied_operator: bool) {
        if !self.bare_slash_regex {
            return;
        }
        let must_be_regex = match self.tok.kind {
            Tok::OperPrefix => false,
            Tok::OperBinarySpaced | Tok::OperBinaryUnspaced => !for_unapplied_operator,
            _ => return,
        };
        let Some(slash) = self.tok_text().iter().position(|&c| c == b'/') else { return };
        let position = self.position();
        self.l.forward_slash_regex_mode =
            if must_be_regex { ForwardSlashRegexMode::Always } else { ForwardSlashRegexMode::Tentative };
        let start = self.tok.start as usize;
        self.l.restore_at(start);
        let did_split = self.l.peek_next_token().len() == slash;
        if !did_split {
            self.l.forward_slash_regex_mode = ForwardSlashRegexMode::None;
        }
        self.tok = self.l.lex();
        self.l.forward_slash_regex_mode = ForwardSlashRegexMode::None;
        if did_split && !must_be_regex && !self.peek().is(Tok::RegexLiteral) {
            self.backtrack(position);
        }
    }

    fn parse_expr_key_path(&mut self) -> bool {
        self.consume_token();
        let saved = self.in_swift_key_path;
        self.in_swift_key_path = true;
        let mut ok = true;
        if !self.starts_with_symbol(&self.tok, b'.') {
            ok = self.parse_expr_postfix(true);
            if !ok {
                self.in_swift_key_path = saved;
                return false;
            }
        }
        if self.starts_with_symbol(&self.tok, b'.') {
            let mark = self.mark();
            if (self.tok.is_any_operator() && self.tok.len() != 1) || self.peek().is(Tok::LSquare) {
                self.consume_starting_character_of_current_token(Tok::Period, 1);
            }
            ok &= self.parse_expr_postfix_suffix(mark, Primary::Other, true, false);
        }
        self.in_swift_key_path = saved;
        ok
    }

    fn parse_expr_postfix(&mut self, is_expr_basic: bool) -> bool {
        let mark = self.mark();
        let Some((primary, kind)) = self.parse_expr_primary(is_expr_basic) else {
            return false;
        };
        self.node(mark, kind);
        let key_path = self.in_swift_key_path;
        self.parse_expr_postfix_suffix(mark, primary, is_expr_basic, key_path)
    }

    fn parse_expr_primary(&mut self, is_expr_basic: bool) -> Option<(Primary, NodeKind)> {
        match self.tok.kind {
            Tok::IntegerLiteral
            | Tok::FloatingLiteral
            | Tok::StringLiteral
            | Tok::RegexLiteral
            | Tok::KwNil
            | Tok::KwTrue
            | Tok::KwFalse => {
                let kind = match self.tok.kind {
                    Tok::IntegerLiteral => NodeKind::IntegerLiteralExpr,
                    Tok::FloatingLiteral => NodeKind::FloatLiteralExpr,
                    Tok::StringLiteral => NodeKind::StringLiteralExpr,
                    Tok::RegexLiteral => NodeKind::RegexLiteralExpr,
                    Tok::KwNil => NodeKind::NilLiteralExpr,
                    _ => NodeKind::BooleanLiteralExpr,
                };
                let token = self.tok;
                self.consume_token();
                if self.tree && token.kind == Tok::StringLiteral {
                    self.parse_string_interpolations(token);
                }
                Some((Primary::LiteralOrTuple, kind))
            }
            Tok::AtSign => {
                if !self.peek().is(Tok::StringLiteral) {
                    self.error();
                    return None;
                }
                self.consume_token();
                self.consume_token();
                Some((Primary::LiteralOrTuple, NodeKind::StringLiteralExpr))
            }
            Tok::PoundFile
            | Tok::PoundFileID
            | Tok::PoundFilePath
            | Tok::PoundFunction
            | Tok::PoundColumn
            | Tok::PoundDsohandle
            | Tok::PoundLine => {
                self.consume_token();
                Some((Primary::LiteralOrTuple, NodeKind::MagicLiteralExpr))
            }
            Tok::Identifier | Tok::KwSelf | Tok::KwInit | Tok::KwCapitalSelf | Tok::ColonColon => {
                if self.in_binding_pattern
                    && (self.pattern_introducer || self.immutable_pattern)
                    && matches!(self.tok.kind, Tok::Identifier | Tok::KwSelf)
                    && self.bound_names.is_some()
                {
                    let next = self.peek();
                    let binds = !matches!(next.kind, Tok::Period | Tok::PeriodPrefix | Tok::LParen | Tok::LSquare)
                        && (!(next.is_any_operator() && self.text(&next) == b"<")
                            || self.lookahead(|p| {
                                p.consume_token();
                                !p.can_parse_as_generic_argument_list()
                            }));
                    if binds && let Some(names) = self.bound_names.as_mut() {
                        names.push((self.tok.start, self.tok.end));
                    }
                }
                self.parse_expr_identifier();
                Some((Primary::Other, NodeKind::DeclReferenceExpr))
            }
            Tok::KwAny => {
                if self.peek().is(Tok::ColonColon) {
                    self.parse_expr_identifier();
                    return Some((Primary::Other, NodeKind::DeclReferenceExpr));
                }
                self.consume_token();
                Some((Primary::Other, NodeKind::TypeExpr))
            }
            Tok::Dollarident => {
                self.consume_token();
                Some((Primary::Other, NodeKind::DeclReferenceExpr))
            }
            Tok::KwUnderscore => {
                self.consume_token();
                Some((Primary::Other, NodeKind::DiscardAssignmentExpr))
            }
            Tok::PoundSelector | Tok::PoundKeyPath => {
                let selector = self.is(Tok::PoundSelector);
                self.consume_token();
                if self.is(Tok::LParen) {
                    self.parse_selector_arguments(selector);
                    Some((Primary::Other, NodeKind::SelectorExpr))
                } else {
                    self.error();
                    None
                }
            }
            Tok::LBrace => {
                if self.parse_expr_closure() {
                    Some((Primary::Other, NodeKind::ClosureExpr))
                } else {
                    None
                }
            }
            Tok::Period | Tok::PeriodPrefix => {
                self.tok.kind = Tok::PeriodPrefix;
                self.consume_token();
                if self.is(Tok::IntegerLiteral) && !self.tok.at_start_of_line {
                    self.consume_token();
                    return Some((Primary::LiteralOrTuple, NodeKind::FloatLiteralExpr));
                }
                if self.parse_decl_name_ref(true) { Some((Primary::Other, NodeKind::MemberAccessExpr)) } else { None }
            }
            Tok::KwSuper => {
                self.consume_token();
                Some((Primary::Other, NodeKind::SuperExpr))
            }
            Tok::LParen => {
                let left = self.consume_token();
                self.parse_list(Tok::RParen, left, |p| p.parse_labeled_list_element(Tok::RParen));
                Some((Primary::LiteralOrTuple, NodeKind::TupleExpr))
            }
            Tok::LSquare => {
                if self.lookahead(|p| p.can_parse_inline_array_type()) {
                    let inner = self.mark();
                    let saved = self.parsing_type;
                    self.parsing_type = true;
                    let kind = self.can_parse_collection_type().unwrap_or(NodeKind::InlineArrayType);
                    self.parsing_type = saved;
                    self.node(inner, kind);
                    Some((Primary::Other, NodeKind::TypeExpr))
                } else {
                    self.parse_expr_collection();
                    Some((Primary::Other, NodeKind::CollectionExpr))
                }
            }
            Tok::PoundAvailable | Tok::PoundUnavailable => {
                self.error();
                self.parse_pound_availability();
                Some((Primary::Other, NodeKind::MacroExpansionExpr))
            }
            Tok::PoundHasSymbol => {
                self.error();
                self.parse_pound_has_symbol();
                Some((Primary::Other, NodeKind::MacroExpansionExpr))
            }
            Tok::PoundFileLiteral | Tok::PoundImageLiteral | Tok::PoundColorLiteral => {
                self.consume_token();
                if !self.is(Tok::LParen) {
                    self.error();
                    return None;
                }
                self.parse_argument_list(Tok::LParen, Tok::RParen, is_expr_basic, true);
                Some((Primary::LiteralOrTuple, NodeKind::ObjectLiteralExpr))
            }
            Tok::Pound => {
                if !self.is_start_of_freestanding_macro_expansion() {
                    self.consume_token();
                    self.error();
                    return None;
                }
                if self.tok.end != self.peek().start {
                    self.error();
                }
                self.consume_token();
                self.consume_token();
                self.parse_freestanding_macro_expansion_tail(is_expr_basic);
                Some((Primary::Other, NodeKind::MacroExpansionExpr))
            }
            Tok::Unknown => {
                self.consume_token();
                None
            }
            Tok::KwDo => {
                self.error();
                None
            }
            _ => {
                self.error();
                None
            }
        }
    }

    fn parse_string_interpolations(&mut self, token: crate::swiftparse::token::Token) {
        let src = self.src;
        let delimiter = if token.custom_delimiter_len == u8::MAX {
            src[token.start as usize..token.end as usize].iter().take_while(|&&b| b == b'#').count()
        } else {
            token.custom_delimiter_len as usize
        };
        let start = token.start as usize + delimiter;
        let end = (token.end as usize).saturating_sub(delimiter);
        if !src[start..end].contains(&b'\\') {
            return;
        }
        let mut i = start + 1;
        while i < end {
            if src[i] != b'\\' {
                i += 1;
                continue;
            }
            let backslash = i;
            let mut j = i + 1;
            let mut pounds = 0;
            while pounds < delimiter && j < end && src[j] == b'#' {
                j += 1;
                pounds += 1;
            }
            if pounds < delimiter {
                i = j;
                continue;
            }
            if j >= end || src[j] != b'(' {
                i = j + 1;
                continue;
            }
            let open = j;
            let close = self.l.skip_to_end_of_interpolated_expression(open + 1, token.multiline_string);
            if close >= end || src[close] != b')' {
                return;
            }
            self.parse_interpolation(backslash, open, close);
            i = close + 1;
        }
    }

    pub(crate) fn interpolation_contents(
        src: &'a [u8],
        (open, close): (usize, usize),
        (allow_top_level_code, swift6, bare_slash_regex): (bool, bool, bool),
        ctx: Ctx,
        keep_comments: bool,
        depth: u16,
    ) -> Self {
        let mut sub = Parser::new_at(&src[..close], open + 1, allow_top_level_code, keep_comments);
        sub.swift6 = swift6;
        sub.bare_slash_regex = bare_slash_regex;
        sub.tree = true;
        sub.ctx = ctx;
        sub.depth = depth;
        let list = sub.mark();
        sub.parse_list(Tok::Eof, open, |p| p.parse_labeled_list_element(Tok::Eof));
        sub.prev_end = close as u32;
        sub.node(list, NodeKind::ArgumentList);
        sub
    }

    fn parse_interpolation(&mut self, backslash: usize, open: usize, close: usize) {
        if self.depth >= Self::MAX_RECURSION_DEPTH {
            self.error();
            return;
        }
        let sub = Self::interpolation_contents(
            self.src,
            (open, close),
            (self.allow_top_level_code, self.swift6, self.bare_slash_regex),
            self.ctx,
            self.l.keep_comments(),
            self.depth + 1,
        );
        self.errors += sub.errors;
        self.first_error = self.first_error.into_iter().chain(sub.first_error).min();
        self.l.comments.extend(sub.l.comments);
        self.l.diagnostics.extend(sub.l.diagnostics);
        self.stats.interpolations += 1;
        let base = self.nodes.len() as u32;
        let token = self.tokens.len() as u32;
        self.nodes.extend(sub.nodes.iter().map(|node| crate::swiftparse::tree::Node {
            first: node.first + base,
            token_from: node.token_from + token + 2,
            token_to: node.token_to + token + 2,
            ..*node
        }));
        let piece = |kind: Tok, at: usize| crate::swiftparse::token::Token {
            kind,
            start: at as u32,
            end: at as u32 + 1,
            comment_start: at as u32,
            ..crate::swiftparse::token::Token::NONE
        };
        self.tokens.push(piece(Tok::Backslash, backslash));
        self.tokens.push(piece(Tok::LParen, open));
        self.tokens.extend(sub.tokens.iter().filter(|token| token.kind != Tok::Eof));
        self.tokens.push(piece(Tok::RParen, close));
        let (end, last) = (self.prev_end, self.prev_token);
        (self.prev_end, self.prev_token) = (close as u32 + 1, self.tokens.len() as u32);
        self.node(Mark { node: base, start: backslash as u32, token }, NodeKind::StringInterpolation);
        (self.prev_end, self.prev_token) = (end, last);
    }

    fn parse_expr_identifier(&mut self) {
        if self.is(Tok::ColonColon) {
            self.consume_token();
        }
        self.parse_decl_name_ref(true);
        if self.is(Tok::ColonColon) {
            self.consume_token();
            self.parse_decl_name_ref(true);
        }
        self.parse_disambiguated_generic_argument_list();
    }

    fn parse_decl_name_ref(&mut self, allow_keywords: bool) -> bool {
        if matches!(self.tok.kind, Tok::Identifier | Tok::KwSelf) && self.peek().is(Tok::ColonColon) {
            self.consume_token();
            self.consume_token();
        }
        let ok = match self.tok.kind {
            Tok::Identifier | Tok::Dollarident | Tok::KwSelf | Tok::KwCapitalSelf | Tok::KwInit => true,
            _ if allow_keywords && self.tok.is_keyword() => true,
            _ => false,
        };
        if !ok {
            return self.error();
        }
        self.consume_token();
        if self.tok.is_following_lparen()
            && self.peek().can_be_argument_label()
            && self.lookahead(|p| p.can_parse_argument_label_list())
        {
            self.parse_decl_name_arguments();
        }
        true
    }

    fn can_parse_argument_label_list(&mut self) -> bool {
        self.consume_token();
        if self.is(Tok::RParen) {
            return false;
        }
        while !self.is(Tok::RParen) {
            if !self.tok.can_be_argument_label() {
                return false;
            }
            self.consume_token();
            if !self.consume_if(Tok::Colon) {
                return false;
            }
        }
        true
    }

    fn parse_expr_collection(&mut self) -> bool {
        let left = self.consume_token();
        if self.is(Tok::Colon) && self.peek().is(Tok::RSquare) {
            self.consume_token();
            self.consume_token();
            return true;
        }
        self.parse_list(Tok::RSquare, left, |p| {
            let element = p.mark();
            let mut ok = p.parse_expr(false);
            if p.consume_if(Tok::Colon) {
                ok &= p.parse_expr(false);
                p.node(element, NodeKind::DictionaryElement);
            }
            ok
        })
    }

    fn parse_expr_list_element(&mut self, right: Tok) -> bool {
        if self.tok.can_be_argument_label() && self.peek().is(Tok::Colon) && !self.is(Tok::KwUnderscore)
            || (self.is(Tok::KwUnderscore) && self.peek().is(Tok::Colon))
        {
            self.consume_token();
            self.consume_token();
        }
        if self.tok.is_binary_operator() && matches!(self.peek().kind, Tok::Comma)
            || (self.tok.is_binary_operator() && self.peek().kind == right)
        {
            self.try_lex_regex_literal(true);
        }
        if self.tok.is_binary_operator() && (self.peek().kind == right || self.peek().is(Tok::Comma)) {
            self.consume_token();
            return true;
        }
        self.parse_expr(false)
    }

    pub(crate) fn parse_argument_list(
        &mut self,
        left: Tok,
        right: Tok,
        is_expr_basic: bool,
        allow_trailing_closure: bool,
    ) -> bool {
        debug_assert!(self.is(left));
        let list = self.mark();
        let left_start = self.consume_token();
        let mut ok = self.parse_list(right, left_start, |p| p.parse_labeled_list_element(right));
        self.node(list, NodeKind::ArgumentList);
        if allow_trailing_closure && self.is(Tok::LBrace) && self.is_valid_trailing_closure(is_expr_basic) {
            ok &= self.parse_trailing_closures(is_expr_basic);
        }
        ok
    }

    fn parse_labeled_list_element(&mut self, right: Tok) -> bool {
        let element = self.mark();
        let ok = self.parse_expr_list_element(right);
        self.node(element, NodeKind::LabeledExpr);
        ok
    }

    fn is_start_of_labelled_trailing_closure(&mut self) -> bool {
        if !self.tok.can_be_argument_label() || self.is(Tok::KwDefault) || !self.peek().is(Tok::Colon) {
            return false;
        }
        self.lookahead(|p| {
            p.consume_token();
            let next = p.peek();
            next.is(Tok::LBrace) || next.is_editor_placeholder(p.src)
        })
    }

    pub(crate) fn parse_trailing_closures(&mut self, _is_expr_basic: bool) -> bool {
        let closure = self.mark();
        if !self.parse_expr_closure() {
            return false;
        }
        self.node(closure, NodeKind::ClosureExpr);
        loop {
            if !self.is_start_of_labelled_trailing_closure() {
                break;
            }
            let labeled = self.mark();
            self.consume_token();
            self.consume_token();
            if self.is(Tok::LBrace) {
                let closure = self.mark();
                if !self.parse_expr_closure() {
                    return false;
                }
                self.node(closure, NodeKind::ClosureExpr);
            } else if self.is(Tok::Identifier) {
                self.consume_token();
            } else {
                return false;
            }
            self.node(labeled, NodeKind::TrailingClosure);
        }
        true
    }

    pub(crate) fn is_start_of_get_set_accessor(&mut self) -> bool {
        let next = self.peek();
        if self.ckw(&next, "didSet") || self.ckw(&next, "willSet") || next.is(Tok::KwInit) {
            return true;
        }
        if !next.is(Tok::AtSign) {
            return false;
        }
        self.lookahead(|p| {
            p.consume_token();
            if p.ckw(&p.peek(), "_accessorBlock") {
                return true;
            }
            while p.consume_if(Tok::AtSign) {
                if !p.consume_if(Tok::Identifier) {
                    return false;
                }
                if p.is(Tok::LParen) {
                    p.skip_single();
                }
            }
            p.is_ckw("didSet") || p.is_ckw("willSet") || p.is(Tok::KwInit)
        })
    }

    pub(crate) fn is_valid_trailing_closure(&mut self, is_expr_basic: bool) -> bool {
        if self.is_start_of_get_set_accessor() {
            return false;
        }
        if self.peek().is(Tok::KwCase) {
            return false;
        }
        if !is_expr_basic {
            return true;
        }
        if self.peek().at_start_of_line {
            return false;
        }
        self.lookahead(|p| {
            p.consume_token();
            p.skip_until(Tok::RBrace, Tok::RBrace);
            if !p.consume_if(Tok::RBrace) {
                return false;
            }
            match p.tok.kind {
                Tok::LBrace | Tok::KwWhere | Tok::Comma => true,
                Tok::LSquare
                | Tok::LParen
                | Tok::Period
                | Tok::PeriodPrefix
                | Tok::KwIs
                | Tok::KwAs
                | Tok::QuestionPostfix
                | Tok::QuestionInfix
                | Tok::ExclaimPostfix
                | Tok::Colon
                | Tok::Equal
                | Tok::OperPostfix
                | Tok::OperBinarySpaced
                | Tok::OperBinaryUnspaced => !p.tok.at_start_of_line,
                _ => false,
            }
        })
    }

    fn parse_expr_postfix_suffix(
        &mut self,
        mark: Mark,
        mut primary: Primary,
        is_expr_basic: bool,
        period_has_key_path_behavior: bool,
    ) -> bool {
        loop {
            if self.in_pound_if_environment && self.tok.at_start_of_line {
                return true;
            }
            if matches!(self.tok.kind, Tok::Period | Tok::PeriodPrefix) {
                if period_has_key_path_behavior && self.peek().is(Tok::LSquare) {
                    break;
                }
                self.tok.kind = Tok::Period;
                self.consume_token();
                primary = Primary::Other;
                if self.is(Tok::IntegerLiteral) || (self.is(Tok::KwSelf) && !self.peek().is(Tok::ColonColon)) {
                    self.consume_token();
                    self.node(mark, NodeKind::MemberAccessExpr);
                    continue;
                }
                if !self.parse_decl_name_ref(true) {
                    return false;
                }
                self.node(mark, NodeKind::MemberAccessExpr);
                if self.parse_disambiguated_generic_argument_list() {
                    self.node(mark, NodeKind::GenericSpecializationExpr);
                }
                continue;
            }
            if self.tok.is_following_lparen() {
                if !self.parse_argument_list(Tok::LParen, Tok::RParen, is_expr_basic, true) {
                    return false;
                }
                self.node(mark, NodeKind::FunctionCallExpr);
                primary = Primary::Other;
                continue;
            }
            if self.tok.is_following_lsquare() {
                if !self.parse_argument_list(Tok::LSquare, Tok::RSquare, is_expr_basic, false) {
                    return false;
                }
                self.node(mark, NodeKind::SubscriptCallExpr);
                primary = Primary::Other;
                continue;
            }
            if self.is(Tok::LBrace) && self.is_valid_trailing_closure(is_expr_basic) {
                if primary == Primary::LiteralOrTuple {
                    break;
                }
                if !self.parse_trailing_closures(is_expr_basic) {
                    return false;
                }
                self.node(mark, NodeKind::FunctionCallExpr);
                primary = Primary::Other;
                if self.is(Tok::LBrace) {
                    break;
                }
                continue;
            }
            if self.consume_if(Tok::QuestionPostfix) {
                self.node(mark, NodeKind::OptionalChainingExpr);
                primary = Primary::Other;
                continue;
            }
            if self.consume_if(Tok::ExclaimPostfix) {
                self.node(mark, NodeKind::ForceUnwrapExpr);
                primary = Primary::Other;
                continue;
            }
            if self.is(Tok::OperPostfix) {
                if period_has_key_path_behavior && self.starts_with_symbol(&self.tok, b'.') {
                    break;
                }
                self.consume_token();
                self.node(mark, NodeKind::PostfixOperatorExpr);
                primary = Primary::Other;
                continue;
            }
            if self.is(Tok::PoundIf) {
                let is_postfix_if_config = self.lookahead(|p| {
                    loop {
                        p.consume_token();
                        p.skip_until_token_or_end_of_line(Tok::Eof, Tok::Eof);
                        if !matches!(p.tok.kind, Tok::PoundIf | Tok::PoundElseif | Tok::PoundElse) {
                            break;
                        }
                    }
                    p.is_at_start_of_postfix_expr_suffix()
                });
                if !is_postfix_if_config {
                    break;
                }
                let ok = self.parse_if_config(|p| {
                    if p.is_at_start_of_postfix_expr_suffix() || p.is(Tok::PoundIf) {
                        let inner = p.mark();
                        p.parse_expr_postfix_suffix(inner, Primary::Other, is_expr_basic, period_has_key_path_behavior);
                    }
                });
                self.node(mark, NodeKind::PostfixIfConfigExpr);
                if !ok {
                    break;
                }
                continue;
            }
            if !self.tok.at_start_of_line && self.is(Tok::Unknown) {
                self.consume_token();
                continue;
            }
            break;
        }
        true
    }

    fn is_at_start_of_postfix_expr_suffix(&self) -> bool {
        if !matches!(self.tok.kind, Tok::Period | Tok::PeriodPrefix) {
            return false;
        }
        let next = self.peek();
        matches!(
            next.kind,
            Tok::Identifier | Tok::KwCapitalSelf | Tok::KwSelf | Tok::IntegerLiteral | Tok::CodeComplete
        ) || next.is_keyword()
    }

    pub(crate) fn parse_expr_closure(&mut self) -> bool {
        self.consume_token();
        let ctx = Ctx { kind: CtxKind::Closure, decl: self.ctx.decl };
        self.with_ctx(ctx, |p| {
            let mut ok = p.parse_closure_signature_if_present();
            ok &= p.parse_brace_items(BraceItemListKind::Brace, BraceItemListKind::Brace);
            ok
        }) & (self.consume_if(Tok::RBrace) || self.error())
    }

    fn parse_closure_signature_if_present(&mut self) -> bool {
        let next = self.peek();
        if !(matches!(
            self.tok.kind,
            Tok::AtSign | Tok::LParen | Tok::LSquare | Tok::Identifier | Tok::KwUnderscore | Tok::CodeComplete
        ) || (self.is(Tok::KwThrows) && next.is(Tok::LParen)))
        {
            return true;
        }
        if self.is(Tok::Identifier)
            && !matches!(next.kind, Tok::Comma | Tok::KwIn | Tok::Arrow)
            && !self.can_consume_closure_effects_specifier(&next)
        {
            return true;
        }
        let has_signature = self.lookahead(|p| p.can_parse_closure_signature());
        if !has_signature {
            return true;
        }
        let signature = self.mark();
        let ok = self.parse_closure_signature();
        self.node(signature, NodeKind::ClosureSignature);
        ok
    }

    fn parse_closure_signature(&mut self) -> bool {
        let mut ok = true;
        while self.is(Tok::AtSign) {
            ok &= self.parse_decl_attribute(false);
        }
        if self.is(Tok::LSquare) {
            let capture = self.mark();
            let left = self.consume_token();
            ok &= self.parse_list(Tok::RSquare, left, |p| {
                if p.is_ckw("weak") {
                    p.consume_token();
                } else if p.is_ckw("unowned") {
                    p.consume_token();
                    if p.consume_if(Tok::LParen) {
                        p.consume_if(Tok::Identifier);
                        p.consume_if(Tok::RParen);
                    }
                }
                if !matches!(p.tok.kind, Tok::Identifier | Tok::KwSelf) {
                    return p.error();
                }
                p.consume_token();
                if p.consume_if(Tok::Equal) {
                    return p.parse_expr(false);
                }
                if p.is(Tok::Period) {
                    let inner = p.mark();
                    p.parse_expr_postfix_suffix(inner, Primary::Other, false, false);
                }
                true
            });
            self.node(capture, NodeKind::ClosureCaptureClause);
        }
        let parameters = self.mark();
        if self.is(Tok::LParen) {
            let left = self.consume_token();
            ok &= self.parse_list(Tok::RParen, left, |p| {
                let mut ok = true;
                while p.is(Tok::AtSign) {
                    ok &= p.parse_decl_attribute(false);
                }
                if !ok {
                    return false;
                }
                if p.starts_parameter_name(true) {
                    p.consume_token();
                    if p.tok.can_be_argument_label() && !p.is(Tok::Colon) {
                        p.consume_token();
                    }
                    if p.consume_if(Tok::Colon) && !p.parse_type() {
                        return false;
                    }
                } else {
                    let bare = p.mark();
                    if !p.parse_type() {
                        return false;
                    }
                    if p.nodes.last().is_some_and(|node| {
                        node.start == bare.start
                            && node.end == p.prev_end
                            && matches!(
                                node.kind,
                                NodeKind::OptionalType
                                    | NodeKind::ImplicitlyUnwrappedOptionalType
                                    | NodeKind::TupleType
                            )
                    }) {
                        p.error();
                    }
                }
                if p.tok.is_ellipsis(p.src) {
                    p.consume_token();
                }
                true
            });
            self.node(parameters, NodeKind::ClosureParameterClause);
        } else if self.tok.is_identifier_or_underscore() {
            self.consume_token();
            while self.consume_if(Tok::Comma) {
                if self.tok.is_identifier_or_underscore() {
                    self.consume_token();
                }
            }
            self.node(parameters, NodeKind::ClosureParameterClause);
        }
        while self.is_effects_specifier(&self.tok) {
            ok &= self.parse_effects_specifier();
        }
        if self.consume_if(Tok::Arrow) {
            ok &= self.parse_type();
        }
        if !self.consume_if(Tok::KwIn) {
            ok = self.error();
        }
        ok
    }

    fn can_parse_closure_signature(&mut self) -> bool {
        let mut saw_top_level_arrow = false;
        while self.is(Tok::AtSign) {
            self.skip_any_attribute();
        }
        if self.consume_if(Tok::LSquare) {
            self.skip_until(Tok::RSquare, Tok::RSquare);
            if !self.consume_if(Tok::RSquare) {
                return false;
            }
        }
        if self.consume_if(Tok::LParen) {
            while !self.is(Tok::RParen) && !self.is(Tok::Eof) {
                self.skip_single();
            }
            if !self.consume_if(Tok::RParen) {
                return false;
            }
            self.consume_effects_specifiers();
            if self.consume_if(Tok::Arrow) {
                saw_top_level_arrow = true;
                if !self.can_parse_type() {
                    return false;
                }
                self.consume_effects_specifiers();
            }
        } else if self.tok.is_identifier_or_underscore() || self.is(Tok::CodeComplete) {
            self.consume_token();
            while self.consume_if(Tok::Comma) {
                if self.tok.is_identifier_or_underscore() || self.is(Tok::CodeComplete) {
                    self.consume_token();
                    continue;
                }
                return false;
            }
            self.consume_effects_specifiers();
            if self.consume_if(Tok::Arrow) {
                saw_top_level_arrow = true;
                if !self.can_parse_type() {
                    return false;
                }
                self.consume_effects_specifiers();
            }
        } else if self.is(Tok::KwThrows) && self.peek().is(Tok::LParen) {
            self.consume_effects_specifiers();
            if self.consume_if(Tok::Arrow) {
                saw_top_level_arrow = true;
                if !self.can_parse_type() {
                    return false;
                }
                self.consume_effects_specifiers();
            }
        }
        if !self.is(Tok::KwIn) {
            return saw_top_level_arrow;
        }
        true
    }

    fn can_consume_closure_effects_specifier(&self, token: &Token) -> bool {
        self.is_effects_specifier(token) || (token.is(Tok::CodeComplete) && !token.at_start_of_line)
    }

    fn consume_effects_specifiers(&mut self) {
        while self.can_consume_closure_effects_specifier(&self.tok) {
            let is_throws = self.is_throws_effect_specifier(&self.tok);
            self.consume_token();
            if is_throws && self.is(Tok::LParen) {
                self.skip_single();
            }
        }
    }
}
