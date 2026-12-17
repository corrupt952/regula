// Ported from swiftlang/swift lib/Parse/ParseType.cpp (swift-6.4.2-RELEASE) and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::parser::Parser;
use crate::swiftparse::token::{Tok, Token, TypeAttr, is_decl_attribute_name, type_attribute_kind};
use crate::swiftparse::tree::{Mark, NodeKind};

impl<'a> Parser<'a> {
    pub(crate) fn parse_type(&mut self) -> bool {
        self.with_depth(false, |p| {
            let saved = p.parsing_type;
            p.parsing_type = true;
            let ok = p.parse_type_body();
            p.parsing_type = saved;
            ok
        })
    }

    pub(crate) fn parse_type_or_value(&mut self) -> bool {
        if self.can_parse_generic_value_literal() {
            self.parse_generic_value_literal();
            return true;
        }
        self.parse_type()
    }

    fn can_parse_type_or_value(&mut self) -> bool {
        if self.can_parse_generic_value_literal() && self.uses_full_type_grammar() {
            self.parse_generic_value_literal();
            return true;
        }
        self.can_parse_type()
    }

    fn can_parse_generic_value_literal(&self) -> bool {
        self.is(Tok::IntegerLiteral) || (self.tok.is_minus(self.src) && self.peek().is(Tok::IntegerLiteral))
    }

    fn parse_generic_value_literal(&mut self) {
        let mark = self.mark();
        let kind = if self.is(Tok::IntegerLiteral) {
            NodeKind::IdentifierType
        } else {
            self.consume_token();
            NodeKind::TypeExpr
        };
        self.consume_token();
        self.node(mark, kind);
    }

    fn parse_type_body(&mut self) -> bool {
        let mark = self.mark();
        let repeat = self.consume_if(Tok::KwRepeat);
        let scalar = self.mark();
        let specified = self.parse_type_specifier_list();
        if !self.can_parse_type_scalar() {
            return self.error();
        }
        if specified {
            self.node(scalar, NodeKind::AttributedType);
        }
        if repeat {
            self.node(mark, NodeKind::PackExpansionType);
        } else if self.tok.is_ellipsis(self.src) {
            self.tok.kind = Tok::Ellipsis;
            self.consume_token();
            self.node(mark, NodeKind::PackExpansionType);
        }
        true
    }

    fn parse_type_specifier_list(&mut self) -> bool {
        let mut specified = false;
        let mut specifier: Option<bool> = None;
        let (mut isolated, mut nonsending, mut sending) = (false, false, false);
        while self.is_parameter_specifier() {
            specified = true;
            if self.is_ckw("isolated") {
                self.consume_token();
                if std::mem::replace(&mut isolated, true) {
                    self.error();
                }
                continue;
            }
            if self.is_ckw("_const") {
                self.consume_token();
                continue;
            }
            if self.is_ckw("nonisolated") {
                self.consume_token();
                if nonsending {
                    self.error();
                }
                if !self.is_at_attribute_lparen(false) {
                    self.error();
                    continue;
                }
                self.consume_token();
                if !self.is_ckw("nonsending") {
                    self.error();
                    continue;
                }
                self.consume_token();
                if !self.consume_if(Tok::RParen) {
                    self.error();
                    continue;
                }
                nonsending = true;
                continue;
            }
            if self.is_ckw("sending") {
                if sending {
                    self.error();
                }
                if specifier == Some(true) {
                    self.error();
                }
                sending = true;
                self.consume_token();
                continue;
            }
            if specifier.is_some() {
                self.error();
            } else {
                specifier = Some(self.is_ckw("borrowing"));
                if sending {
                    self.error();
                }
            }
            self.consume_token();
        }
        specified
    }

    pub(crate) fn parse_effects_specifier(&mut self) -> bool {
        let mark = self.mark();
        let is_throws = self.is_throws_effect_specifier(&self.tok);
        self.consume_token();
        if !is_throws || !self.is(Tok::LParen) {
            return true;
        }
        self.consume_token();
        let ok = self.parse_type() && (self.consume_if(Tok::RParen) || self.error());
        self.node(mark, NodeKind::ThrowsClause);
        ok
    }

    pub(crate) fn is_throws_effect_specifier(&self, token: &Token) -> bool {
        matches!(token.kind, Tok::KwThrows | Tok::KwRethrows)
            || (matches!(token.kind, Tok::KwThrow | Tok::KwTry) && !token.at_start_of_line)
    }

    pub(crate) fn is_effects_specifier(&self, token: &Token) -> bool {
        if self.ckw(token, "async")
            || (self.ckw(token, "await") && !token.at_start_of_line)
            || self.ckw(token, "reasync")
        {
            return true;
        }
        self.is_throws_effect_specifier(token)
    }

    pub(crate) fn is_optional_token(&self, token: &Token) -> bool {
        if token.is(Tok::QuestionPostfix) {
            return true;
        }
        matches!(token.kind, Tok::OperPostfix | Tok::OperBinaryUnspaced) && self.text(token).first() == Some(&b'?')
    }

    pub(crate) fn is_implicitly_unwrapped_optional_token(&self, token: &Token) -> bool {
        if token.is(Tok::ExclaimPostfix) {
            return true;
        }
        matches!(token.kind, Tok::OperPostfix | Tok::OperBinaryUnspaced) && self.text(token).first() == Some(&b'!')
    }

    fn consume_optional_token(&mut self, kind: Tok) {
        self.consume_starting_character_of_current_token(kind, 1);
    }

    fn is_generic_type_disambiguating_token(&mut self) -> bool {
        let token = self.tok;
        match token.kind {
            Tok::RParen
            | Tok::RSquare
            | Tok::LBrace
            | Tok::RBrace
            | Tok::Period
            | Tok::PeriodPrefix
            | Tok::Comma
            | Tok::Semi
            | Tok::Eof
            | Tok::CodeComplete
            | Tok::ExclaimPostfix
            | Tok::QuestionPostfix
            | Tok::Colon => true,
            Tok::OperBinarySpaced if self.text(&token) == b"&" => true,
            Tok::OperBinarySpaced | Tok::OperBinaryUnspaced | Tok::OperPostfix => {
                self.is_optional_token(&token) || self.is_implicitly_unwrapped_optional_token(&token)
            }
            Tok::LParen | Tok::LSquare => !token.at_start_of_line,
            _ => self.is_start_of_swift_decl(true, false) || self.is_start_of_stmt(true),
        }
    }

    pub(crate) fn can_parse_as_generic_argument_list(&mut self) -> bool {
        if !self.starts_disambiguated_generic_argument_list() {
            return false;
        }
        self.lookahead(|p| p.can_parse_generic_arguments() && p.is_generic_type_disambiguating_token())
    }

    pub(crate) fn parse_disambiguated_generic_argument_list(&mut self) -> bool {
        if !self.starts_disambiguated_generic_argument_list() {
            return false;
        }
        let position = self.position();
        self.stats.lookaheads += 1;
        // Full type parsing can parse nested expressions. Lexer rewinds can also affect
        // diagnostics from tokens that were buffered before the disambiguation check.
        let needs_reparse = self.parsing_type || self.inheritance_entry || !self.l.diagnostics.is_empty();
        let parsed = self.can_parse_generic_arguments();
        let needs_reparse = needs_reparse || !self.l.diagnostics.is_empty();
        let disambiguated = parsed && self.is_generic_type_disambiguating_token();
        if disambiguated && !needs_reparse {
            return true;
        }
        self.backtrack(position);
        if disambiguated {
            self.can_parse_generic_arguments();
        }
        disambiguated
    }

    fn starts_disambiguated_generic_argument_list(&self) -> bool {
        self.tok.is_any_operator() && self.tok_text() == b"<"
    }

    pub(crate) fn can_parse_generic_arguments(&mut self) -> bool {
        if !self.starts_with_less(&self.tok) {
            return false;
        }
        let clause = self.mark();
        self.consume_starting_less();
        if self.starts_with_greater(&self.tok) {
            self.consume_starting_greater();
            self.node(clause, NodeKind::GenericArgumentClause);
            return true;
        }
        loop {
            if !self.can_parse_type_or_value() {
                return false;
            }
            if !self.consume_if(Tok::Comma) || self.starts_with_greater(&self.tok) {
                break;
            }
        }
        if !self.starts_with_greater(&self.tok) {
            return false;
        }
        self.consume_starting_greater();
        self.node(clause, NodeKind::GenericArgumentClause);
        true
    }

    fn can_parse_type_attribute(&mut self) -> bool {
        if !matches!(self.tok.kind, Tok::Identifier | Tok::KwIn | Tok::KwInout) {
            return false;
        }
        let Some(kind) = type_attribute_kind(self.tok_text()) else {
            if is_decl_attribute_name(self.tok_text()) {
                return false;
            }
            if !self.can_parse_type_identifier() {
                return false;
            }
            while matches!(self.tok.kind, Tok::Period | Tok::PeriodPrefix) {
                self.consume_token();
                if !self.can_parse_type_identifier() {
                    return false;
                }
            }
            if self.is_at_attribute_lparen(true) {
                if self.uses_full_type_grammar() {
                    self.parse_argument_list(Tok::LParen, Tok::RParen, false, false);
                } else {
                    self.skip_single();
                }
            }
            return true;
        };
        self.consume_token();
        match kind {
            TypeAttr::Simple => true,
            TypeAttr::SilSimple => {
                if self.uses_full_type_grammar() {
                    self.error();
                }
                true
            }
            TypeAttr::Differentiable => {
                if self.is_at_attribute_lparen(false) {
                    let is_argument = self.lookahead(|p| {
                        p.consume_token();
                        if !p.consume_if(Tok::Identifier) || !p.consume_if(Tok::RParen) {
                            return false;
                        }
                        matches!(p.tok.kind, Tok::LParen | Tok::AtSign | Tok::Identifier)
                    });
                    if is_argument {
                        if self.uses_full_type_grammar() {
                            return self.parse_type_attribute_arguments(kind);
                        }
                        self.skip_single();
                    }
                }
                true
            }
            TypeAttr::Convention
            | TypeAttr::Lifetime
            | TypeAttr::OpaqueReturnTypeOf
            | TypeAttr::Isolated
            | TypeAttr::Opened
            | TypeAttr::PackElement => {
                if !self.is_at_attribute_lparen(false) {
                    return false;
                }
                if self.uses_full_type_grammar() {
                    return self.parse_type_attribute_arguments(kind);
                }
                self.skip_single();
                true
            }
        }
    }

    fn can_parse_type_simple(&mut self) -> bool {
        let mark = self.mark();
        if self.can_parse_generic_value_literal() && self.uses_full_type_grammar() {
            return false;
        }
        match self.tok.kind {
            Tok::KwCapitalSelf | Tok::KwAny | Tok::Identifier | Tok::CodeComplete => {
                if !self.can_parse_type_identifier() {
                    return false;
                }
                self.node(mark, NodeKind::IdentifierType);
            }
            Tok::OperPrefix => {
                if !self.tok.is_tilde(self.src) && !self.tok.is_minus(self.src) {
                    return false;
                }
                if self.tok.is_tilde(self.src) {
                    self.consume_token();
                    let inner = self.mark();
                    if !self.can_parse_type_identifier() {
                        return false;
                    }
                    self.node(inner, NodeKind::IdentifierType);
                    self.node(mark, NodeKind::SuppressedType);
                } else {
                    self.consume_token();
                    if !self.is(Tok::IntegerLiteral) {
                        return false;
                    }
                    self.consume_token();
                    self.node(mark, NodeKind::TypeExpr);
                }
            }
            Tok::KwProtocol => {
                let ok = self.can_parse_old_style_protocol_composition();
                if self.uses_full_type_grammar() {
                    self.error();
                }
                self.node(mark, NodeKind::ProtocolCompositionOldType);
                return ok;
            }
            Tok::LParen => {
                if self.uses_full_type_grammar() {
                    if !self.parse_type_tuple_body() {
                        return false;
                    }
                } else {
                    self.consume_token();
                    if !self.can_parse_type_tuple_body() {
                        return false;
                    }
                }
                self.node(mark, NodeKind::TupleType);
            }
            Tok::AtSign => {
                let inheritance_entry = std::mem::take(&mut self.inheritance_entry);
                let attribute = self.mark();
                self.consume_token();
                if !self.can_parse_type_attribute() {
                    return false;
                }
                self.node(attribute, NodeKind::Attribute);
                if self.is_parameter_specifier() && self.uses_full_type_grammar() {
                    return false;
                }
                self.inheritance_entry = inheritance_entry;
                let ok = self.can_parse_type();
                self.node(mark, NodeKind::AttributedType);
                return ok;
            }
            Tok::LSquare => {
                let Some(kind) = self.can_parse_collection_type() else {
                    return false;
                };
                self.node(mark, kind);
            }
            Tok::KwUnderscore | Tok::IntegerLiteral => {
                self.consume_token();
                self.node(mark, NodeKind::IdentifierType);
            }
            _ => return false,
        }
        loop {
            if matches!(self.tok.kind, Tok::PeriodPrefix | Tok::Period) {
                self.consume_token();
                if self.is_ckw("Type") || self.is_ckw("Protocol") {
                    self.consume_token();
                    self.node(mark, NodeKind::MetatypeType);
                    continue;
                }
                if !(self.is(Tok::KwAny) && self.uses_full_type_grammar()) && self.can_parse_type_identifier() {
                    self.node(mark, NodeKind::MemberType);
                    continue;
                }
                return false;
            }
            let token = self.tok;
            if self.is_optional_token(&token) {
                self.consume_optional_token(Tok::QuestionPostfix);
                self.node(mark, NodeKind::OptionalType);
                continue;
            }
            if self.is_implicitly_unwrapped_optional_token(&token) {
                self.consume_optional_token(Tok::ExclaimPostfix);
                self.node(mark, NodeKind::ImplicitlyUnwrappedOptionalType);
                continue;
            }
            break;
        }
        true
    }

    fn can_parse_type_simple_or_composition(&mut self) -> bool {
        let can_parse_element = |p: &mut Self, first: bool| -> bool {
            let mark = p.mark();
            if p.is_ckw("some") || p.is_ckw("any") || p.is_ckw("each") {
                p.consume_token();
                if p.is(Tok::AtSign) && p.uses_full_type_grammar() {
                    return false;
                }
                let ok = p.can_parse_type_simple();
                p.node(mark, NodeKind::SomeOrAnyType);
                return ok;
            }
            if !first && p.is(Tok::AtSign) && p.uses_full_type_grammar() {
                return false;
            }
            p.can_parse_type_simple()
        };
        let composition = self.mark();
        if !can_parse_element(self, true) {
            return false;
        }
        let mut is_composition = false;
        while self.tok.is_contextual_punctuator(self.src, "&") {
            is_composition = true;
            self.consume_token();
            if !can_parse_element(self, false) {
                return false;
            }
        }
        if is_composition {
            self.node(composition, NodeKind::CompositionType);
        }
        true
    }

    fn can_parse_nonisolated_as_type_modifier(&mut self) -> bool {
        self.lookahead(|p| {
            p.consume_token();
            if p.tok.at_start_of_line {
                return false;
            }
            if !p.consume_if(Tok::LParen) {
                return false;
            }
            if !p.is_ckw("nonsending") {
                return false;
            }
            p.consume_token();
            p.consume_if(Tok::RParen)
        })
    }

    fn can_parse_type_scalar(&mut self) -> bool {
        self.with_depth(false, |p| {
            let mark = p.mark();
            p.can_parse_type_scalar_body(mark)
        })
    }

    fn can_parse_type_scalar_body(&mut self, mark: crate::swiftparse::tree::Mark) -> bool {
        let specified = self.is(Tok::KwInout) || self.is_ckw("sending") || self.is_ckw("nonisolated");
        let ok = self.can_parse_type_scalar_inner();
        if ok && specified {
            self.node(mark, NodeKind::AttributedType);
        }
        ok
    }

    fn can_parse_type_scalar_inner(&mut self) -> bool {
        let mark = self.mark();
        let inheritance_entry = std::mem::take(&mut self.inheritance_entry);
        self.consume_if(Tok::KwInout);
        if self.is_ckw("sending") {
            self.consume_token();
        }
        if self.is_ckw("nonisolated") {
            if inheritance_entry {
                self.consume_token();
                if self.is(Tok::AtSign) {
                    return false;
                }
            } else {
                if !self.can_parse_nonisolated_as_type_modifier() {
                    return false;
                }
                self.consume_token();
                self.skip_single();
            }
        } else if inheritance_entry && self.is(Tok::AtSign) {
            self.inheritance_entry = true;
        }
        let parameters = self.mark();
        if !self.can_parse_type_simple_or_composition() {
            return false;
        }
        if self.is_at_function_type_arrow() {
            if !self.is_tuple_type_since(parameters) && self.uses_full_type_grammar() {
                self.error();
            }
            while self.is_effects_specifier(&self.tok) {
                if self.uses_full_type_grammar() {
                    if !self.parse_effects_specifier() {
                        return false;
                    }
                    continue;
                }
                let is_throws = self.is_throws_effect_specifier(&self.tok);
                self.consume_token();
                if is_throws && self.is(Tok::LParen) {
                    self.skip_single();
                }
            }
            if !self.consume_if(Tok::Arrow) {
                return false;
            }
            if !self.can_parse_type_scalar() {
                return false;
            }
            self.node(mark, NodeKind::FunctionType);
        }
        true
    }

    fn is_tuple_type_since(&self, mark: crate::swiftparse::tree::Mark) -> bool {
        self.nodes.last().is_some_and(|node| {
            node.kind == NodeKind::TupleType && node.start == mark.start && node.end == self.prev_end
        })
    }

    pub(crate) fn can_parse_type(&mut self) -> bool {
        let mark = self.mark();
        let repeat = self.consume_if(Tok::KwRepeat);
        if !self.can_parse_type_scalar() {
            return false;
        }
        self.finish_type(mark, repeat);
        true
    }

    fn finish_type(&mut self, mark: Mark, repeat: bool) {
        if self.tok.is_ellipsis(self.src) {
            self.tok.kind = Tok::Ellipsis;
            self.consume_token();
            self.node(mark, NodeKind::PackExpansionType);
        } else if repeat {
            self.node(mark, NodeKind::PackExpansionType);
        }
    }

    fn uses_full_type_grammar(&mut self) -> bool {
        self.type_mode_matters = true;
        self.parsing_type
    }

    pub(crate) fn can_parse_collection_type(&mut self) -> Option<NodeKind> {
        if !self.consume_if(Tok::LSquare) {
            return None;
        }
        if self.is(Tok::KwRepeat) {
            // The inline-array count grammar rejects a leading `repeat`.
            self.inheritance_entry = false;
            if !self.can_parse_type() {
                return None;
            }
        } else {
            let element = self.mark();
            let saved_mode = self.parsing_type;
            let outer_mode_matters = std::mem::take(&mut self.type_mode_matters);
            // Inline-array counts always use the permissive scalar grammar. Its result is
            // also the element/key type unless that type depends on the full grammar.
            let needs_reparse = self.inheritance_entry
                || self.l.diagnostics.iter().any(|&(offset, _)| offset >= self.prev_end as usize);
            let position = (saved_mode || needs_reparse).then(|| self.position());
            self.parsing_type = false;
            let parsed = self.can_parse_type_scalar();
            self.parsing_type = saved_mode;
            let mode_matters = std::mem::replace(&mut self.type_mode_matters, outer_mode_matters);
            if parsed && !self.tok.at_start_of_line && self.is_ckw("of") {
                self.consume_token();
                return (self.can_parse_type_or_value() && self.consume_if(Tok::RSquare))
                    .then_some(NodeKind::InlineArrayType);
            }
            self.type_mode_matters |= mode_matters;
            if let Some(position) = position
                && (needs_reparse || mode_matters)
            {
                self.backtrack(position);
                if !self.can_parse_type() {
                    return None;
                }
            } else if parsed {
                self.finish_type(element, false);
            } else {
                return None;
            }
        }
        let mut kind = NodeKind::ArrayType;
        if self.consume_if(Tok::Colon) {
            kind = NodeKind::DictionaryType;
            if !self.can_parse_type() {
                return None;
            }
        }
        self.consume_if(Tok::RSquare).then_some(kind)
    }

    pub(crate) fn can_parse_inline_array_type(&mut self) -> bool {
        if !self.consume_if(Tok::LSquare) {
            return false;
        }
        let parsed = if self.can_parse_generic_value_literal() {
            self.parse_generic_value_literal();
            true
        } else {
            let saved_mode = self.parsing_type;
            self.parsing_type = false;
            let ok = self.can_parse_type_scalar();
            self.parsing_type = saved_mode;
            ok
        };
        if !parsed || self.tok.at_start_of_line || !self.is_ckw("of") {
            return false;
        }
        self.consume_token();
        self.can_parse_type_or_value() && self.consume_if(Tok::RSquare)
    }

    pub(crate) fn can_parse_type_identifier(&mut self) -> bool {
        if matches!(self.tok.kind, Tok::Identifier) && self.peek().is(Tok::ColonColon) {
            self.consume_token();
            self.consume_token();
        }
        if !matches!(self.tok.kind, Tok::Identifier | Tok::KwCapitalSelf | Tok::KwAny | Tok::CodeComplete) {
            return false;
        }
        self.consume_token();
        !(self.starts_with_less(&self.tok) && !self.can_parse_generic_arguments())
    }

    fn can_parse_old_style_protocol_composition(&mut self) -> bool {
        self.consume_token();
        if !self.starts_with_less(&self.tok) {
            return false;
        }
        self.consume_starting_less();
        if self.starts_with_greater(&self.tok) {
            self.consume_starting_greater();
            return true;
        }
        loop {
            if !self.can_parse_type() {
                return false;
            }
            if !self.consume_if(Tok::Comma) {
                break;
            }
        }
        if !self.starts_with_greater(&self.tok) {
            return false;
        }
        self.consume_starting_greater();
        true
    }

    pub(crate) fn is_parameter_specifier(&self) -> bool {
        if self.is(Tok::KwInout) {
            return true;
        }
        if !self.can_have_parameter_specifier_contextual_keyword() {
            return false;
        }
        if ["__shared", "__owned", "borrowing", "consuming", "isolated", "_const", "sending"]
            .iter()
            .any(|keyword| self.is_ckw(keyword))
        {
            return true;
        }
        self.is_ckw("nonisolated") && self.peek().is_following_lparen()
    }

    fn can_have_parameter_specifier_contextual_keyword(&self) -> bool {
        if !self.is(Tok::Identifier) {
            return false;
        }
        let next = self.peek();
        matches!(
            next.kind,
            Tok::AtSign
                | Tok::KwInout
                | Tok::LParen
                | Tok::Identifier
                | Tok::LSquare
                | Tok::KwAny
                | Tok::KwCapitalSelf
                | Tok::KwUnderscore
                | Tok::KwVar
                | Tok::KwLet
                | Tok::CodeComplete
        ) || (next.is(Tok::OperPrefix) && next.is_tilde(self.src))
    }

    fn can_parse_type_tuple_body(&mut self) -> bool {
        if !self.is(Tok::RParen)
            && !self.is(Tok::RBrace)
            && !self.tok.is_ellipsis(self.src)
            && (self.is(Tok::KwInout) || !self.is_start_of_swift_decl(true, false))
        {
            loop {
                let element = self.mark();
                let mut had_parameter_name = false;
                if self.starts_parameter_name(false) {
                    self.consume_token();
                    if self.tok.can_be_argument_label() {
                        self.consume_token();
                        if !self.is(Tok::Colon) {
                            return false;
                        }
                    }
                    self.consume_token();
                    had_parameter_name = true;
                }
                while self.is_parameter_specifier() {
                    if self.is_ckw("nonisolated") {
                        self.consume_token();
                        if !self.consume_if(Tok::LParen) || !self.is_ckw("nonsending") {
                            return false;
                        }
                        self.consume_token();
                        if !self.consume_if(Tok::RParen) {
                            return false;
                        }
                    } else {
                        self.consume_token();
                    }
                }
                if !self.can_parse_type() {
                    return false;
                }
                if had_parameter_name && self.consume_if(Tok::Equal) {
                    while !matches!(self.tok.kind, Tok::Eof | Tok::RParen | Tok::RBrace | Tok::Comma)
                        && !self.tok.is_ellipsis(self.src)
                        && !self.is_start_of_swift_decl(true, false)
                    {
                        self.skip_single();
                    }
                }
                let has_comma = self.consume_if(Tok::Comma);
                self.node(element, NodeKind::TupleTypeElement);
                if !(has_comma && !self.is(Tok::RParen)) {
                    break;
                }
            }
        }
        self.consume_if(Tok::RParen)
    }

    fn parse_type_tuple_body(&mut self) -> bool {
        let left = self.consume_token();
        self.parse_list(Tok::RParen, left, |p| {
            let element = p.mark();
            let mut ok = true;
            let position = p.position();
            let inout = p.consume_if(Tok::KwInout);
            if p.starts_parameter_name(false) {
                p.consume_token();
                if p.tok.can_be_argument_label() {
                    p.consume_token();
                }
                if p.consume_if(Tok::Colon) {
                    if inout {
                        ok = p.error();
                    }
                } else if inout {
                    p.backtrack(position);
                } else {
                    ok = p.error();
                }
            } else if inout {
                p.backtrack(position);
            }
            if !p.parse_type() {
                return false;
            }
            if p.is(Tok::Equal) {
                p.consume_token();
                p.parse_expr(false);
                ok = p.error();
            }
            p.node(element, NodeKind::TupleTypeElement);
            ok
        })
    }

    fn is_at_function_type_arrow(&mut self) -> bool {
        if self.is(Tok::Arrow) {
            return true;
        }
        let token = self.tok;
        if self.is_effects_specifier(&token) {
            let next = self.peek();
            if next.is(Tok::Arrow) {
                return true;
            }
            if self.is_throws_effect_specifier(&token) && next.is(Tok::LParen) {
                return self.lookahead(|p| {
                    p.consume_token();
                    p.skip_single();
                    p.is_at_function_type_arrow()
                });
            }
            if self.is_effects_specifier(&next) {
                return self.lookahead(|p| {
                    p.consume_token();
                    p.is_at_function_type_arrow()
                });
            }
            return false;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{NodeKind, Parser};
    use crate::swiftparse::parser::{Options, parse_tree};

    #[test]
    fn nested_collections_lex_their_elements_once() {
        let depth = 16;
        let src = format!("let x: {}[3 of [Int: String]]{}", "[".repeat(depth), "]".repeat(depth));
        let mut parser = Parser::new_at(src.as_bytes(), 0, false, false);
        parser.tree = true;
        parser.parse_top_level_items();

        assert_eq!(parser.errors, 0);
        assert_eq!(parser.nodes.iter().filter(|node| node.kind == NodeKind::ArrayType).count(), depth);
        assert!(parser.nodes.iter().any(|node| node.kind == NodeKind::InlineArrayType));
        assert!(parser.nodes.iter().any(|node| node.kind == NodeKind::DictionaryType));
        assert_eq!(parser.l.lexed, parser.tokens.len() as u64 + 1);
    }

    #[test]
    fn parse_type_tuple_body_with_nonisolated_nonsending_function_type_parses_cleanly() {
        let tree = parse_tree(b"let t = Array<(nonisolated(nonsending) () -> Void)>.self", Options::default());

        assert_eq!(tree.parsed.errors, 0, "{:?}", tree.diagnostics);
    }
}
