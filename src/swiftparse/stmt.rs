// Ported from swiftlang/swift lib/Parse/ParseStmt.cpp (swift-6.4.2-RELEASE) and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::decl::BraceItemListKind;
use crate::swiftparse::parser::{Ctx, CtxKind, DO_EXPRESSIONS, Parser, THEN_STATEMENTS, TRAILING_COMMA};
use crate::swiftparse::token::{Tok, Token};
use crate::swiftparse::tree::NodeKind;

impl<'a> Parser<'a> {
    pub(crate) fn is_start_of_stmt(&mut self, prefer_expr: bool) -> bool {
        match self.tok.kind {
            Tok::KwReturn
            | Tok::KwThrow
            | Tok::KwDefer
            | Tok::KwIf
            | Tok::KwGuard
            | Tok::KwWhile
            | Tok::KwDo
            | Tok::KwFor
            | Tok::KwBreak
            | Tok::KwContinue
            | Tok::KwFallthrough
            | Tok::KwSwitch
            | Tok::KwCase
            | Tok::KwDefault
            | Tok::KwYield
            | Tok::KwDiscard
            | Tok::PoundAssert
            | Tok::PoundIf
            | Tok::PoundWarning
            | Tok::PoundError
            | Tok::PoundSourceLocation => true,
            Tok::KwRepeat => self.peek().is(Tok::LBrace),
            Tok::PoundLine => self.tok.at_start_of_line,
            Tok::KwTry => {
                let next = self.peek();
                if matches!(next.kind, Tok::KwIf | Tok::KwSwitch) || (DO_EXPRESSIONS && next.is(Tok::KwDo)) {
                    return false;
                }
                self.lookahead(|p| {
                    p.consume_token();
                    p.with_depth(false, |p| p.is_start_of_stmt(prefer_expr))
                })
            }
            Tok::Identifier => {
                if !self.peek().is(Tok::Colon) {
                    return self.is_contextual_yield_keyword()
                        || self.is_contextual_discard_keyword()
                        || self.is_contextual_then_keyword(prefer_expr);
                }
                self.lookahead(|p| {
                    p.consume_token();
                    p.consume_token();
                    if p.is(Tok::LBrace) {
                        return true;
                    }
                    p.with_depth(false, |p| p.is_start_of_stmt(prefer_expr))
                })
            }
            Tok::AtSign => {
                if !self.peek().is(Tok::Identifier) {
                    return false;
                }
                self.lookahead(|p| {
                    p.consume_token();
                    p.consume_token();
                    p.with_depth(false, |p| p.is_start_of_stmt(prefer_expr))
                })
            }
            _ => false,
        }
    }

    fn is_contextual_yield_keyword(&self) -> bool {
        self.is_ckw("yield") && matches!(self.ctx.kind, CtxKind::Function { is_coroutine: true, .. })
    }

    pub(crate) fn is_contextual_then_keyword(&self, prefer_expr: bool) -> bool {
        if !THEN_STATEMENTS || !self.is_ckw("then") {
            return false;
        }
        if prefer_expr && !self.tok.at_start_of_line {
            return false;
        }
        let next = self.peek();
        if matches!(next.kind, Tok::LParen | Tok::LSquare | Tok::Period) {
            return next.start != self.tok.end;
        }
        if next.is(Tok::LBrace) || next.is_binary_operator_like() || next.is_postfix_operator_like() {
            return false;
        }
        !matches!(next.kind, Tok::KwIs | Tok::KwAs)
    }

    fn is_contextual_discard_keyword(&self) -> bool {
        if !self.is_ckw("discard") {
            return false;
        }
        let next = self.peek();
        !next.at_start_of_line && matches!(next.kind, Tok::Identifier | Tok::KwSelf | Tok::KwCapitalSelf)
    }

    fn parse_expr_or_stmt(&mut self) -> bool {
        if self.is(Tok::Semi) {
            self.consume_token();
            return self.error();
        }
        if self.is_start_of_stmt(false) {
            let ok = self.parse_stmt();
            if ok && self.is(Tok::KwAs) {
                return self.parse_expr_as();
            }
            return ok;
        }
        self.parse_expr(false)
    }

    fn is_at_start_of_switch_case(&mut self) -> bool {
        if !self.is(Tok::AtSign) {
            return matches!(self.tok.kind, Tok::KwCase | Tok::KwDefault);
        }
        let position = self.position();
        while self.is(Tok::AtSign) {
            if !self.peek().is(Tok::Identifier) {
                self.backtrack(position);
                return false;
            }
            self.consume_token();
            self.consume_token();
            if self.is_at_attribute_lparen(false) {
                self.skip_single();
            }
        }
        let result = matches!(self.tok.kind, Tok::KwCase | Tok::KwDefault);
        self.backtrack(position);
        result
    }

    fn is_terminator_for_brace_item_list_kind(&mut self, kind: BraceItemListKind) -> bool {
        match kind {
            BraceItemListKind::Case => {
                if self.is(Tok::PoundIf) {
                    return self.lookahead(|p| {
                        loop {
                            p.consume_token();
                            p.skip_until_token_or_end_of_line(Tok::Eof, Tok::Eof);
                            if !matches!(p.tok.kind, Tok::PoundIf | Tok::PoundElseif | Tok::PoundElse) {
                                break;
                            }
                        }
                        p.is_at_start_of_switch_case()
                    });
                }
                self.is_at_start_of_switch_case()
            }
            BraceItemListKind::ActiveConditionalBlock => {
                !matches!(self.tok.kind, Tok::PoundElse | Tok::PoundEndif | Tok::PoundElseif)
            }
            _ => false,
        }
    }

    pub(crate) fn parse_brace_items(
        &mut self,
        kind: BraceItemListKind,
        conditional_block_kind: BraceItemListKind,
    ) -> bool {
        let is_top_level = matches!(kind, BraceItemListKind::TopLevelCode | BraceItemListKind::TopLevelLibrary);
        let is_conditional_block = conditional_block_kind == BraceItemListKind::ActiveConditionalBlock;
        let mut status = true;
        let mut previous_had_semi = true;
        loop {
            if !(is_top_level || !self.is(Tok::RBrace)) {
                break;
            }
            if matches!(self.tok.kind, Tok::PoundEndif | Tok::PoundElseif | Tok::PoundElse | Tok::Eof) {
                break;
            }
            if !is_conditional_block && self.is_terminator_for_brace_item_list_kind(kind) {
                break;
            }
            if self.is(Tok::RBrace) {
                self.error();
                self.consume_token();
                continue;
            }
            if self.is(Tok::Unknown) {
                self.consume_token();
                continue;
            }
            let at_start = previous_had_semi || self.tok.at_start_of_line;
            if !at_start {
                self.error();
            }
            let start = self.tok.start;
            previous_had_semi = false;
            let mut need_recovery = false;
            if self.is(Tok::PoundIf) && !self.is_start_of_swift_decl(true, false) {
                let ok = self.parse_if_config(|p| {
                    p.parse_brace_items(kind, BraceItemListKind::ActiveConditionalBlock);
                });
                status &= ok;
                if !ok {
                    need_recovery = true;
                }
            } else if matches!(self.tok.kind, Tok::PoundLine | Tok::PoundSourceLocation) {
                let ok = self.parse_line_directive();
                status &= ok;
                need_recovery = !ok;
            } else if (self.is(Tok::AtSign) && self.peek().is(Tok::Identifier))
                || self.is_start_of_swift_decl(true, false)
            {
                let ok = self.parse_decl(at_start, true);
                status &= ok;
                need_recovery = !ok;
            } else if is_top_level {
                if self.is(Tok::LBrace) {
                    self.error();
                }
                let ctx = Ctx { kind: CtxKind::TopLevelCode, decl: self.ctx.decl };
                let ok = self.with_ctx(ctx, |p| p.parse_expr_or_stmt());
                status &= ok;
                need_recovery = !ok;
            } else {
                let ok = self.parse_expr_or_stmt();
                status &= ok;
                need_recovery = !ok;
            }

            if !need_recovery && self.is(Tok::Semi) {
                previous_had_semi = true;
                self.consume_token();
            }
            if need_recovery {
                self.skip_until_decl_stmt_rbrace();
                previous_had_semi = true;
            }
            if self.tok.start == start
                && !matches!(
                    self.tok.kind,
                    Tok::Eof | Tok::RBrace | Tok::PoundEndif | Tok::PoundElse | Tok::PoundElseif
                )
            {
                self.skip_single();
            }
        }
        status
    }

    pub(crate) fn parse_brace_item_list(&mut self) -> bool {
        self.with_depth(false, |p| {
            if !p.is(Tok::LBrace) {
                p.error();
                if !p.skip_until_token_or_end_of_line(Tok::LBrace, Tok::RBrace) || !p.is(Tok::LBrace) {
                    return false;
                }
            }
            let block = p.mark();
            p.consume_token();
            p.parse_brace_items(BraceItemListKind::Brace, BraceItemListKind::Brace);
            let _ = p.consume_if(Tok::RBrace) || p.error();
            p.node(block, NodeKind::CodeBlock);
            true
        })
    }

    fn parse_optional_control_transfer_target(&mut self) {
        if !self.tok.at_start_of_line
            && self.is(Tok::Identifier)
            && !self.is_start_of_stmt(true)
            && !self.is_start_of_swift_decl(false, false)
        {
            self.consume_token();
        }
    }

    pub(crate) fn parse_stmt(&mut self) -> bool {
        self.with_depth(false, |p| p.parse_stmt_body())
    }

    fn parse_stmt_body(&mut self) -> bool {
        let labeled = self.mark();
        let has_label = self.is(Tok::Identifier) && self.peek().is(Tok::Colon);
        if has_label {
            self.consume_token();
            self.consume_token();
        }
        let mark = self.mark();
        self.consume_if(Tok::KwTry);
        if self.is_contextual_yield_keyword() {
            self.tok.kind = Tok::KwYield;
        } else if self.is_contextual_discard_keyword() {
            self.tok.kind = Tok::KwDiscard;
        }
        if self.is_contextual_then_keyword(false) {
            self.tok.kind = Tok::KwThen;
        }
        let kind = match self.tok.kind {
            Tok::KwThen => NodeKind::ThenStmt,
            Tok::KwReturn => NodeKind::ReturnStmt,
            Tok::KwYield => NodeKind::YieldStmt,
            Tok::KwThrow => NodeKind::ThrowStmt,
            Tok::KwDefer => NodeKind::DeferStmt,
            Tok::KwIf => NodeKind::IfExpr,
            Tok::KwGuard => NodeKind::GuardStmt,
            Tok::KwWhile => NodeKind::WhileStmt,
            Tok::KwRepeat => NodeKind::RepeatStmt,
            Tok::KwDo | Tok::LBrace => NodeKind::DoStmt,
            Tok::KwFor => NodeKind::ForStmt,
            Tok::KwDiscard => NodeKind::DiscardStmt,
            Tok::KwSwitch => NodeKind::SwitchExpr,
            Tok::KwBreak => NodeKind::BreakStmt,
            Tok::KwContinue => NodeKind::ContinueStmt,
            Tok::KwFallthrough => NodeKind::FallthroughStmt,
            Tok::PoundAssert => NodeKind::PoundAssertStmt,
            _ => NodeKind::LabeledStmt,
        };
        let ok = self.parse_stmt_kind();
        if kind != NodeKind::LabeledStmt {
            self.node(mark, kind);
        }
        if has_label {
            self.node(labeled, NodeKind::LabeledStmt);
        }
        ok
    }

    fn parse_stmt_kind(&mut self) -> bool {
        match self.tok.kind {
            Tok::KwReturn => self.parse_stmt_return(),
            Tok::KwYield => {
                self.consume_token();
                if self.tok.is_following_lparen() {
                    self.parse_argument_list(Tok::LParen, Tok::RParen, false, false)
                } else {
                    self.parse_expr(false)
                }
            }
            Tok::KwThrow => {
                self.consume_token();
                self.parse_expr(false)
            }
            Tok::KwDefer => {
                self.consume_token();
                let ctx = Ctx { kind: CtxKind::Function { is_init: false, is_coroutine: false }, decl: self.ctx.decl };
                self.with_ctx(ctx, |p| p.parse_brace_item_list())
            }
            Tok::KwIf => self.parse_stmt_if(),
            Tok::KwGuard => self.parse_stmt_guard(),
            Tok::KwWhile => self.parse_stmt_while(),
            Tok::KwRepeat => self.parse_stmt_repeat(),
            Tok::KwDo => self.parse_stmt_do(false),
            Tok::KwFor => self.parse_stmt_for_each(),
            Tok::KwDiscard => {
                self.consume_token();
                self.parse_expr(false)
            }
            Tok::KwThen => {
                self.consume_token();
                self.parse_expr(false)
            }
            Tok::KwSwitch => self.parse_stmt_switch(),
            Tok::KwCase | Tok::KwDefault => {
                self.error();
                self.skip_until(Tok::Colon, Tok::RBrace);
                false
            }
            Tok::KwBreak | Tok::KwContinue => {
                self.consume_token();
                self.parse_optional_control_transfer_target();
                true
            }
            Tok::KwFallthrough => {
                self.consume_token();
                true
            }
            Tok::PoundAssert => {
                self.consume_token();
                if self.is(Tok::LParen) {
                    self.skip_single();
                }
                true
            }
            Tok::LBrace => {
                self.error();
                self.parse_stmt_do(true)
            }
            _ => {
                if self.is(Tok::AtSign) {
                    self.consume_token();
                    self.consume_if(Tok::Identifier);
                }
                self.error()
            }
        }
    }

    fn parse_stmt_return(&mut self) -> bool {
        self.consume_token();
        let is_start_of_return_expr = if matches!(
            self.tok.kind,
            Tok::RBrace
                | Tok::Semi
                | Tok::Eof
                | Tok::PoundIf
                | Tok::PoundError
                | Tok::PoundWarning
                | Tok::PoundEndif
                | Tok::PoundElse
                | Tok::PoundElseif
        ) {
            false
        } else if matches!(self.tok.kind, Tok::KwIf | Tok::KwSwitch) {
            true
        } else {
            !(self.is_start_of_stmt(true) || self.is_start_of_swift_decl(false, false))
        };
        if is_start_of_return_expr {
            return self.parse_expr(false);
        }
        true
    }

    fn parse_stmt_condition(&mut self) -> bool {
        let mut ok = true;
        loop {
            let element = self.mark();
            ok &= self.parse_stmt_condition_element();
            let has_comma = self.consume_if(Tok::Comma);
            self.node(element, NodeKind::ConditionElement);
            if !has_comma {
                if self.tok.is_binary_operator() && self.tok_text() == b"&&" {
                    self.consume_token();
                    continue;
                }
                break;
            }
            if TRAILING_COMMA && (self.is(Tok::KwElse) || self.is_start_of_conditional_stmt_body()) {
                break;
            }
        }
        ok
    }

    fn is_start_of_conditional_stmt_body(&mut self) -> bool {
        if !self.is(Tok::LBrace) {
            return false;
        }
        self.lookahead(|p| {
            p.skip_single();
            if matches!(p.tok.kind, Tok::Eof | Tok::Semi | Tok::KwElse | Tok::RBrace | Tok::RParen) {
                return true;
            }
            if p.tok.at_start_of_line {
                return !(p.is(Tok::Comma) || p.tok.is_binary_operator());
            }
            false
        })
    }

    fn parse_stmt_condition_element(&mut self) -> bool {
        match self.tok.kind {
            Tok::PoundAvailable | Tok::PoundUnavailable => self.parse_pound_availability(),
            Tok::PoundHasSymbol => self.parse_pound_has_symbol(),
            Tok::KwLet | Tok::KwVar | Tok::KwCase => {
                let is_case = self.is(Tok::KwCase);
                self.consume_token();
                let saved = (self.in_binding_pattern, self.pattern_introducer);
                (self.in_binding_pattern, self.pattern_introducer) = (true, !is_case);
                let mut ok = self.parse_matching_pattern(true) && {
                    if self.is(Tok::Colon) {
                        self.consume_token();
                        self.parse_type()
                    } else {
                        true
                    }
                };
                (self.in_binding_pattern, self.pattern_introducer) = saved;
                if self.consume_if(Tok::Equal) {
                    ok &= self.parse_expr(true);
                } else if is_case {
                    ok = self.error();
                }
                ok
            }
            _ => self.parse_expr(true),
        }
    }

    fn parse_stmt_if(&mut self) -> bool {
        let mut ok = true;
        let mut nested_marks = Vec::new();
        loop {
            self.consume_token();
            ok &= self.parse_stmt_condition_or_diagnose_missing(self.is(Tok::LBrace));
            ok &= self.parse_brace_item_list();
            if !self.is(Tok::KwElse) {
                break;
            }
            self.consume_token();
            if self.is(Tok::KwIf) {
                nested_marks.push(self.mark());
                continue;
            }
            ok &= self.parse_brace_item_list();
            break;
        }
        for mark in nested_marks.into_iter().rev() {
            self.node(mark, NodeKind::IfExpr);
        }
        ok
    }

    fn parse_stmt_guard(&mut self) -> bool {
        self.consume_token();
        let mut ok = self.parse_stmt_condition_or_diagnose_missing(self.is(Tok::LBrace) || self.is(Tok::KwElse));
        if !self.consume_if(Tok::KwElse) {
            ok = self.error();
            if !self.is(Tok::LBrace) {
                return ok;
            }
        }
        ok & self.parse_brace_item_list()
    }

    fn parse_stmt_while(&mut self) -> bool {
        self.consume_token();
        let ok = self.parse_stmt_condition_or_diagnose_missing(self.is(Tok::LBrace));
        ok & self.parse_brace_item_list()
    }

    fn parse_stmt_condition_or_diagnose_missing(&mut self, missing: bool) -> bool {
        if missing {
            self.error();
            return true;
        }
        self.parse_stmt_condition()
    }

    fn parse_stmt_repeat(&mut self) -> bool {
        self.consume_token();
        let mut ok = self.parse_brace_item_list();
        if self.consume_if(Tok::KwWhile) {
            if self.is(Tok::LBrace) {
                self.error();
                return ok;
            }
            ok &= self.parse_expr(false);
        } else {
            ok = self.error();
        }
        ok
    }

    fn parse_stmt_do(&mut self, skip_do_token: bool) -> bool {
        if !skip_do_token {
            self.consume_token();
        }
        let mut ok = !self.is(Tok::KwThrows) || self.parse_effects_specifier();
        ok &= self.parse_brace_item_list();
        while self.is(Tok::KwCatch) {
            let clause = self.mark();
            let ok_clause = self.parse_stmt_catch();
            ok &= ok_clause;
            self.node(clause, NodeKind::CatchClause);
        }
        ok
    }

    fn parse_stmt_catch(&mut self) -> bool {
        let mut ok = true;
        {
            self.consume_token();
            loop {
                if !matches!(self.tok.kind, Tok::LBrace | Tok::KwWhere) {
                    let saved = self.in_binding_pattern;
                    self.in_binding_pattern = true;
                    ok &= self.parse_matching_pattern(true);
                    self.in_binding_pattern = saved;
                }
                if self.consume_if(Tok::KwWhere) {
                    ok &= self.parse_expr(true);
                }
                if !self.consume_if(Tok::Comma) {
                    break;
                }
            }
            ok &= self.parse_brace_item_list();
        }
        ok
    }

    fn parse_stmt_for_each(&mut self) -> bool {
        self.consume_token();
        let mut ok = true;
        if self.is(Tok::KwTry) {
            self.consume_token();
        }
        if self.is_ckw("await") {
            self.consume_token();
        }
        if self.is_ckw("unsafe") && !matches!(self.peek().kind, Tok::Colon | Tok::KwIn) {
            self.consume_token();
        }
        let saved = self.in_binding_pattern;
        self.in_binding_pattern = true;
        if self.consume_if(Tok::KwCase) {
            ok &= self.parse_matching_pattern(true);
        } else {
            let saved_state = (self.pattern_introducer, self.immutable_pattern, self.for_each_pattern);
            (self.immutable_pattern, self.for_each_pattern) = (true, true);
            if matches!(self.tok.kind, Tok::KwLet | Tok::KwVar) {
                if self.is(Tok::KwLet) {
                    self.error();
                }
                self.consume_token();
                (self.pattern_introducer, self.immutable_pattern) = (true, false);
            }
            let pattern_tokens = self.tokens.len();
            ok &= self.parse_matching_pattern(true);
            (self.pattern_introducer, self.immutable_pattern, self.for_each_pattern) = saved_state;
            if ok && !is_typed_pattern(self.src, &self.tokens[pattern_tokens..]) {
                self.error();
            }
            if self.is(Tok::Colon) {
                self.consume_token();
                ok &= self.parse_type();
            }
        }
        self.in_binding_pattern = saved;
        if !self.consume_if(Tok::KwIn) {
            ok = self.error();
        }
        ok &= self.parse_expr(true);
        if self.consume_if(Tok::KwWhere) {
            ok &= self.parse_expr(true);
        }
        ok & self.parse_brace_item_list()
    }

    fn parse_stmt_switch(&mut self) -> bool {
        self.consume_token();
        let mut ok = true;
        if !self.is(Tok::LBrace) {
            ok &= self.parse_expr(true);
        }
        if !self.consume_if(Tok::LBrace) {
            return self.error();
        }
        ok &= self.parse_stmt_cases();
        ok & (self.consume_if(Tok::RBrace) || self.error())
    }

    fn parse_stmt_cases(&mut self) -> bool {
        let mut ok = true;
        while !matches!(self.tok.kind, Tok::RBrace | Tok::PoundElseif | Tok::PoundElse | Tok::PoundEndif | Tok::Eof) {
            let start = self.tok.start;
            if self.is_at_start_of_switch_case() {
                ok &= self.parse_stmt_case();
            } else if self.is(Tok::PoundIf) {
                ok &= self.parse_if_config(|p| {
                    p.parse_stmt_cases();
                });
            } else if matches!(self.tok.kind, Tok::PoundWarning | Tok::PoundError) {
                self.consume_token();
                if self.is(Tok::LParen) {
                    self.skip_single();
                }
            } else {
                ok = self.error();
                self.parse_brace_items(BraceItemListKind::Case, BraceItemListKind::Case);
            }
            if self.tok.start == start {
                self.skip_single();
            }
        }
        ok
    }

    fn parse_stmt_case(&mut self) -> bool {
        let case = self.mark();
        let ok = self.parse_stmt_case_body();
        self.node(case, NodeKind::SwitchCase);
        ok
    }

    fn parse_stmt_case_body(&mut self) -> bool {
        while self.is(Tok::AtSign) {
            let attribute = self.mark();
            self.consume_token();
            self.consume_if(Tok::Identifier);
            if self.is_at_attribute_lparen(false) {
                self.skip_single();
            }
            self.node(attribute, NodeKind::Attribute);
        }
        let label = self.mark();
        let mut ok = true;
        if self.consume_if(Tok::KwCase) {
            let saved_names = self.bound_names.replace(Vec::new());
            let mut first_pattern_end = None;
            loop {
                let pattern_start = self.bound_names.as_ref().map_or(0, Vec::len);
                let saved = self.in_binding_pattern;
                self.in_binding_pattern = true;
                ok &= self.parse_matching_pattern(false);
                self.in_binding_pattern = saved;
                let pattern_end = self.bound_names.as_ref().map_or(0, Vec::len);
                match first_pattern_end {
                    None => first_pattern_end = Some(pattern_end),
                    Some(first_end) => {
                        if self.pattern_names_differ(first_end, pattern_start, pattern_end) {
                            ok = self.error();
                        }
                    }
                }
                if self.consume_if(Tok::KwWhere) {
                    ok &= self.parse_expr(false);
                }
                if !self.consume_if(Tok::Comma) {
                    break;
                }
                if TRAILING_COMMA && self.is(Tok::Colon) {
                    break;
                }
            }
            self.bound_names = saved_names;
        } else {
            self.consume_token();
        }
        if !self.consume_if(Tok::Colon) {
            ok = self.error();
        }
        self.node(label, NodeKind::SwitchCaseLabel);
        if matches!(self.tok.kind, Tok::RBrace) || self.is_at_start_of_switch_case() {
            return ok;
        }
        ok & self.parse_brace_items(BraceItemListKind::Case, BraceItemListKind::Brace)
    }

    fn pattern_names_differ(&self, first_end: usize, start: usize, end: usize) -> bool {
        let Some(names) = self.bound_names.as_ref() else { return false };
        let text = |&(from, to): &(u32, u32)| &self.src[from as usize..to as usize];
        let (first, rest) = (&names[..first_end], &names[start..end]);
        rest.iter().any(|name| !first.iter().any(|other| text(other) == text(name)))
            || first.iter().any(|name| !rest.iter().any(|other| text(other) == text(name)))
    }

    pub(crate) fn parse_matching_pattern(&mut self, is_expr_basic: bool) -> bool {
        self.with_depth(false, |p| p.parse_matching_pattern_body(is_expr_basic))
    }

    fn parse_matching_pattern_body(&mut self, is_expr_basic: bool) -> bool {
        let mark = self.mark();
        if matches!(self.tok.kind, Tok::KwVar | Tok::KwLet) {
            if self.pattern_introducer || (self.immutable_pattern && self.is(Tok::KwLet)) {
                self.error();
            }
            self.consume_token();
            let saved = (self.pattern_introducer, self.immutable_pattern);
            (self.pattern_introducer, self.immutable_pattern) = (true, false);
            let ok = self.parse_matching_pattern(is_expr_basic);
            (self.pattern_introducer, self.immutable_pattern) = saved;
            self.node(mark, NodeKind::ValueBindingPattern);
            return ok;
        }
        if is_borrowing_binding(self.src, &self.tok, &self.peek()) {
            self.consume_token();
            self.consume_token();
            self.node(mark, NodeKind::ValueBindingPattern);
            return true;
        }
        if self.consume_if(Tok::KwIs) {
            let ok = self.parse_type();
            self.node(mark, NodeKind::IsTypePattern);
            return ok;
        }
        let ok = self.parse_expr_sequence(is_expr_basic);
        self.node(mark, NodeKind::ExpressionPattern);
        ok
    }
}

fn is_borrowing_binding(src: &[u8], token: &Token, next: &Token) -> bool {
    (token.is_contextual_keyword(src, "borrowing") || token.is_contextual_keyword(src, "_borrowing"))
        && matches!(next.kind, Tok::Identifier | Tok::KwSelf | Tok::Dollarident)
        && !next.at_start_of_line
}

fn is_typed_pattern(src: &[u8], tokens: &[Token]) -> bool {
    fn pattern(src: &[u8], tokens: &[Token], at: &mut usize) -> bool {
        let Some(token) = tokens.get(*at) else { return false };
        *at += 1;
        match token.kind {
            Tok::KwLet | Tok::KwVar => pattern(src, tokens, at),
            _ if tokens.get(*at).is_some_and(|next| is_borrowing_binding(src, token, next)) => {
                *at += 1;
                true
            }
            Tok::KwUnderscore | Tok::Identifier => true,
            Tok::LParen => {
                loop {
                    if tokens.get(*at).is_some_and(|t| t.kind == Tok::RParen) {
                        break;
                    }
                    if tokens.get(*at).is_some_and(|t| t.can_be_argument_label())
                        && tokens.get(*at + 1).is_some_and(|t| t.kind == Tok::Colon)
                    {
                        *at += 2;
                    }
                    if !pattern(src, tokens, at) {
                        return false;
                    }
                    match tokens.get(*at) {
                        Some(t) if t.kind == Tok::Comma => *at += 1,
                        Some(t) if t.kind == Tok::RParen => break,
                        _ => return false,
                    }
                }
                *at += 1;
                true
            }
            _ => false,
        }
    }

    let mut at = 0;
    pattern(src, tokens, &mut at) && at == tokens.len()
}
