// Ported from swiftlang/swift lib/Parse/ParseDecl.cpp, ParseStmt.cpp and ParseExpr.cpp (attribute, availability and
// selector arguments) (swift-6.4.2-RELEASE) and translated to Rust; argument node names follow swift-syntax.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::parser::Parser;
use crate::swiftparse::token::{Tok, TypeAttr};
use crate::swiftparse::tree::{Mark, NodeKind};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpecSource {
    Available,
    Unavailable,
}

#[derive(Clone, Copy)]
struct NameFlags {
    compound: bool,
    zero_arg: bool,
    operators: bool,
    keywords: bool,
    self_names: bool,
}

const ATTR_NAME: NameFlags =
    NameFlags { compound: true, zero_arg: true, operators: true, keywords: true, self_names: true };
const MACRO_NAME: NameFlags =
    NameFlags { compound: true, zero_arg: true, operators: true, keywords: true, self_names: false };
const PLAIN_NAME: NameFlags =
    NameFlags { compound: false, zero_arg: false, operators: false, keywords: false, self_names: false };
const KEY_PATH_NAME: NameFlags =
    NameFlags { compound: true, zero_arg: false, operators: false, keywords: false, self_names: true };

impl Parser<'_> {
    fn leaf(&mut self, kind: NodeKind) {
        let mark = self.mark();
        self.consume_token();
        self.node(mark, kind);
    }

    fn open_arguments(&mut self) -> Mark {
        let mark = self.mark();
        self.consume_token();
        mark
    }

    fn close_arguments(&mut self, mark: Mark, kind: NodeKind, ok: bool) -> bool {
        let ok = if ok {
            self.consume_if(Tok::RParen) || self.error()
        } else {
            self.skip_until(Tok::RParen, Tok::RBrace);
            self.consume_if(Tok::RParen);
            false
        };
        self.node(mark, kind);
        ok
    }

    fn is_text(&self, text: &[u8]) -> bool {
        self.is(Tok::Identifier) && self.tok_text() == text
    }

    fn consume_label(&mut self) -> bool {
        if !self.tok.can_be_argument_label() || !self.peek().is(Tok::Colon) {
            return false;
        }
        self.consume_token();
        self.consume_token();
        true
    }

    fn consume_named_label(&mut self, label: &[u8]) -> bool {
        if !self.tok.can_be_argument_label() || self.tok_text() != label || !self.peek().is(Tok::Colon) {
            return self.error();
        }
        self.consume_token();
        self.consume_token();
        true
    }

    fn string_is_interpolated(&self) -> bool {
        let text = self.tok_text();
        let mut i = 0;
        while let Some(found) = text[i..].iter().position(|&byte| byte == b'\\') {
            i += found + 1;
            match text.get(i) {
                Some(b'(') => return true,
                Some(_) => i += 1,
                None => break,
            }
        }
        false
    }

    fn attr_string(&mut self) -> bool {
        if !self.is(Tok::StringLiteral) || self.tok.custom_delimiter_len != 0 || self.string_is_interpolated() {
            return self.error();
        }
        self.leaf(NodeKind::StringLiteralExpr);
        true
    }

    fn attr_string_literal(&mut self) -> bool {
        if !self.is(Tok::StringLiteral) {
            return self.error();
        }
        self.leaf(NodeKind::StringLiteralExpr);
        true
    }

    fn labeled(&mut self, parse: impl FnOnce(&mut Self) -> bool) -> bool {
        let mark = self.mark();
        let ok = parse(self);
        self.node(mark, NodeKind::LabeledExpr);
        ok
    }

    fn identifier_value(&mut self) -> bool {
        if !self.is(Tok::Identifier) {
            return self.error();
        }
        self.leaf(NodeKind::DeclReferenceExpr);
        true
    }

    fn decimal(&self) -> Option<u32> {
        let text = self.tok_text();
        if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(text).ok()?.parse().ok()
    }

    pub(crate) fn parse_builtin_attribute_arguments(&mut self, name: &[u8]) -> bool {
        let paren = self.is_at_attribute_lparen(false);
        match name {
            b"available" | b"_spi_available" => {
                if !paren {
                    return self.error();
                }
                let mark = self.open_arguments();
                let ok = self.parse_availability_arguments();
                self.close_arguments(mark, NodeKind::AvailabilityArgumentList, ok)
            }
            b"objc" => !paren || self.parse_objc_attribute(),
            b"_effects" => {
                if !paren {
                    return self.error();
                }
                self.parse_effects_attribute()
            }
            b"export" => self.parse_single_option(paren, &[b"interface", b"implementation"], false),
            b"inline" => self.parse_single_option(paren, &[b"never", b"always", b"__always"], false),
            b"_optimize" => self.parse_single_option(paren, &[b"speed", b"size", b"none"], false),
            b"exclusivity" => self.parse_single_option(paren, &[b"checked", b"unchecked"], false),
            b"_nonSendable" => self.parse_single_option(paren, &[b"_assumed"], true),
            b"_inheritActorContext" => self.parse_single_option(paren, &[b"always"], true),
            b"nonexhaustive" => self.parse_single_option(paren, &[b"warn"], true),
            b"_swift_native_objc_runtime_base" | b"_objcRuntimeName" | b"_projectedValueProperty" => {
                self.parse_single_option(paren, &[], false)
            }
            b"_objcImplementation" | b"implementation" => self.parse_single_option(paren, &[], true),
            b"_spi" => self.parse_spi_attribute(paren),
            b"c" => !paren || self.parse_single_option(paren, &[], false),
            b"_cdecl" | b"_silgen_name" | b"_expose" => {
                let ok = self.parse_symbol_name_attribute(paren, name);
                ok && (!self.ctx.is_local() || self.error())
            }
            b"section" | b"_section" => {
                let ok = self.parse_argument_values(paren, |p| p.labeled(Self::attr_string));
                ok && (!self.ctx.is_local() || self.error())
            }
            b"_semantics" => self.parse_argument_values(paren, |p| p.labeled(Self::attr_string)),
            b"_alignment" => self.parse_argument_values(paren, |p| {
                p.labeled(|p| {
                    if !p.is(Tok::IntegerLiteral) || p.decimal().is_none() {
                        return p.error();
                    }
                    p.leaf(NodeKind::IntegerLiteralExpr);
                    true
                })
            }),
            b"_extern" => self.parse_extern_attribute(paren),
            b"diagnose" => self.parse_diagnose_attribute(paren),
            b"_private" => self.parse_argument_values(paren, |p| {
                p.labeled(|p| p.consume_named_label(b"sourceFile") && p.attr_string())
            }),
            b"_originallyDefinedIn" => self.parse_originally_defined_in_attribute(paren),
            b"abi" => {
                if !paren {
                    return self.error();
                }
                let mark = self.mark();
                let ok = self.skip_single();
                self.node(mark, NodeKind::ABIAttributeArguments);
                ok
            }
            b"_dynamicReplacement" => {
                if !paren {
                    return self.error();
                }
                let mark = self.open_arguments();
                let ok = self.consume_named_label(b"for") && self.parse_attr_decl_name(ATTR_NAME);
                self.close_arguments(mark, NodeKind::DynamicReplacementAttributeArguments, ok)
            }
            b"_typeEraser" => self.parse_argument_values(paren, |p| p.labeled(Self::parse_type)),
            b"_specialize" | b"specialized" => self.parse_specialize_attribute(paren, name == b"specialized"),
            b"storageRestrictions" => self.parse_storage_restrictions_attribute(),
            b"_implements" => {
                if !paren {
                    return self.error();
                }
                let mark = self.open_arguments();
                let ok = self.parse_type()
                    && (self.consume_if(Tok::Comma) || self.error())
                    && self.parse_attr_decl_name(ATTR_NAME);
                self.close_arguments(mark, NodeKind::ImplementsAttributeArguments, ok)
            }
            b"differentiable" => {
                if !paren {
                    return true;
                }
                let mark = self.open_arguments();
                let ok = self.parse_differentiable_arguments();
                self.close_arguments(mark, NodeKind::DifferentiableAttributeArguments, ok)
            }
            b"derivative" | b"transpose" => {
                if self.ctx.is_local() {
                    self.error();
                }
                if !paren {
                    return self.error();
                }
                let mark = self.open_arguments();
                let ok = self.parse_derivative_arguments(name == b"derivative");
                self.close_arguments(mark, NodeKind::DerivativeAttributeArguments, ok)
            }
            b"_unavailableFromAsync" => !paren || self.parse_unavailable_from_async_attribute(),
            b"backDeployed" | b"_backDeploy" => self.parse_back_deployed_attribute(paren),
            b"_documentation" => self.parse_documentation_attribute(paren),
            b"attached" | b"freestanding" => self.parse_macro_role_attribute(paren, name == b"attached"),
            b"_allowFeatureSuppression" | b"_disallowFeatureSuppression" => {
                if !paren {
                    return self.error();
                }
                let mark = self.open_arguments();
                let left = mark.start as usize;
                let ok = self.parse_list(Tok::RParen, left, |p| p.labeled(Self::identifier_value));
                self.node(mark, NodeKind::ArgumentList);
                ok
            }
            b"_rawLayout" => self.parse_raw_layout_attribute(paren),
            b"_lifetime" | b"lifetime" => self.parse_lifetime_arguments(paren),
            b"_preInverseGenerics" => {
                !paren
                    || self.parse_argument_values(paren, |p| {
                        p.labeled(|p| p.consume_named_label(b"except") && p.parse_type())
                    })
            }
            _ => true,
        }
    }

    fn parse_argument_values(&mut self, paren: bool, parse: impl FnOnce(&mut Self) -> bool) -> bool {
        if !paren {
            return self.error();
        }
        let mark = self.open_arguments();
        let ok = parse(self);
        self.close_arguments(mark, NodeKind::ArgumentList, ok)
    }

    fn parse_single_option(&mut self, paren: bool, options: &[&[u8]], omit_ok: bool) -> bool {
        if !paren {
            return omit_ok || self.error();
        }
        self.parse_argument_values(true, |p| {
            p.labeled(|p| {
                if !p.is(Tok::Identifier) {
                    return p.error();
                }
                let known = options.is_empty() || options.contains(&p.tok_text());
                p.leaf(NodeKind::DeclReferenceExpr);
                known || p.error()
            })
        })
    }

    fn parse_spi_attribute(&mut self, paren: bool) -> bool {
        self.parse_argument_values(paren, |p| {
            p.labeled(|p| {
                if p.is(Tok::KwUnderscore) {
                    p.leaf(NodeKind::DiscardAssignmentExpr);
                    return true;
                }
                if !p.is(Tok::Identifier) || p.is_ckw("set") {
                    return p.error();
                }
                p.leaf(NodeKind::DeclReferenceExpr);
                true
            })
        })
    }

    fn parse_symbol_name_attribute(&mut self, paren: bool, name: &[u8]) -> bool {
        self.parse_argument_values(paren, |p| {
            let mut symbol = true;
            if name == b"_expose" {
                let ok = p.labeled(|p| {
                    let mark = p.mark();
                    let negated = p.is(Tok::OperPrefix) && p.tok_text() == b"!";
                    if negated {
                        p.consume_token();
                    }
                    if !p.is(Tok::Identifier) {
                        return p.error();
                    }
                    let known = p.tok_text() == b"Cxx" || !negated && p.tok_text() == b"wasm";
                    p.leaf(NodeKind::DeclReferenceExpr);
                    if negated {
                        p.node(mark, NodeKind::PrefixOperatorExpr);
                    }
                    known || p.error()
                });
                if !ok {
                    return false;
                }
                symbol = p.consume_if(Tok::Comma);
            }
            if !symbol {
                return true;
            }
            p.labeled(|p| {
                if name == b"_silgen_name" && p.is_text(b"raw") {
                    p.consume_token();
                    if !p.consume_if(Tok::Colon) {
                        return p.error();
                    }
                }
                p.attr_string()
            })
        })
    }

    fn parse_extern_attribute(&mut self, paren: bool) -> bool {
        self.parse_argument_values(paren, |p| {
            if !p.is(Tok::Identifier) {
                return p.error();
            }
            let kind = p.tok_text();
            if !p.labeled(Self::identifier_value) {
                return false;
            }
            match kind {
                b"wasm" => {
                    for label in [b"module".as_slice(), b"name"] {
                        if !p.consume_if(Tok::Comma) {
                            return p.error();
                        }
                        if !p.labeled(|p| p.consume_named_label(label) && p.attr_string()) {
                            return false;
                        }
                    }
                    true
                }
                b"c" => !p.consume_if(Tok::Comma) || p.labeled(Self::attr_string),
                _ => p.error(),
            }
        })
    }

    fn parse_diagnose_attribute(&mut self, paren: bool) -> bool {
        self.parse_argument_values(paren, |p| {
            if !p.labeled(Self::identifier_value) || !(p.consume_if(Tok::Comma) || p.error()) {
                return false;
            }
            let behavior = p.labeled(|p| {
                if !p.consume_named_label(b"as") || !p.is(Tok::Identifier) {
                    return p.error();
                }
                let known = matches!(p.tok_text(), b"error" | b"warning" | b"ignored");
                p.leaf(NodeKind::DeclReferenceExpr);
                known || p.error()
            });
            if !behavior {
                return false;
            }
            !p.consume_if(Tok::Comma) || p.labeled(|p| p.consume_named_label(b"reason") && p.attr_string())
        })
    }

    fn parse_platform_version_in_list(&mut self) -> bool {
        if !matches!(self.tok.kind, Tok::Identifier | Tok::OperBinarySpaced) {
            return self.error();
        }
        let mark = self.mark();
        let wildcard = self.tok.is_binary_operator() && self.tok_text() == b"*";
        self.consume_token();
        if wildcard && matches!(self.tok.kind, Tok::Comma | Tok::RParen) {
            self.node(mark, NodeKind::PlatformVersion);
            return true;
        }
        let ok = self.parse_version_tuple();
        self.node(mark, NodeKind::PlatformVersion);
        ok
    }

    fn parse_platform_version_list(&mut self) -> bool {
        let mut ok = true;
        loop {
            ok &= self.parse_platform_version_in_list();
            if !ok || !self.consume_if(Tok::Comma) {
                return ok;
            }
            if self.is(Tok::RParen) {
                return self.error();
            }
        }
    }

    fn parse_originally_defined_in_attribute(&mut self, paren: bool) -> bool {
        if !paren {
            return self.error();
        }
        let mark = self.open_arguments();
        let ok = self.consume_named_label(b"module")
            && self.attr_string()
            && (self.consume_if(Tok::Comma) || self.error())
            && self.parse_platform_version_list();
        self.close_arguments(mark, NodeKind::OriginallyDefinedInAttributeArguments, ok)
    }

    fn parse_back_deployed_attribute(&mut self, paren: bool) -> bool {
        if !paren {
            return self.error();
        }
        let mark = self.open_arguments();
        let mut ok = true;
        if self.is_text(b"before") {
            self.consume_token();
            if !self.consume_if(Tok::Colon) {
                ok = self.error();
            }
        } else {
            ok = self.error();
        }
        if !self.is(Tok::RParen) {
            ok &= self.parse_platform_version_list();
        } else if ok {
            ok = self.error();
        }
        self.close_arguments(mark, NodeKind::BackDeployedAttributeArguments, ok)
    }

    fn parse_documentation_attribute(&mut self, paren: bool) -> bool {
        if !paren {
            return self.error();
        }
        let mark = self.open_arguments();
        let left = mark.start as usize;
        let mut visibility = false;
        let mut metadata = false;
        let ok = self.parse_list(Tok::RParen, left, |p| {
            let argument = p.mark();
            let ok = p.parse_documentation_argument(&mut visibility, &mut metadata);
            p.node(argument, NodeKind::DocumentationAttributeArgument);
            ok
        });
        self.node(mark, NodeKind::DocumentationAttributeArgumentList);
        ok
    }

    fn parse_documentation_argument(&mut self, visibility: &mut bool, metadata: &mut bool) -> bool {
        if !self.is(Tok::Identifier) {
            return self.error();
        }
        let label = self.tok_text();
        if label != b"visibility" && label != b"metadata" {
            return self.error();
        }
        self.consume_token();
        if !self.consume_if(Tok::Colon) {
            return self.error();
        }
        if label == b"visibility" {
            let known = match self.tok.kind {
                Tok::KwPublic | Tok::KwInternal | Tok::KwPrivate | Tok::KwFileprivate => true,
                Tok::Identifier => matches!(self.tok_text(), b"open" | b"package"),
                _ => return self.error(),
            };
            if !known || *visibility {
                return self.error();
            }
            *visibility = true;
        } else {
            if !matches!(self.tok.kind, Tok::Identifier | Tok::StringLiteral) || *metadata {
                return self.error();
            }
            *metadata = true;
        }
        self.consume_token();
        true
    }

    fn parse_objc_attribute(&mut self) -> bool {
        let mark = self.open_arguments();
        let mut names = 0;
        let mut ok = true;
        loop {
            let piece = self.mark();
            if self.consume_colon_splitting_doubles() {
                self.node(piece, NodeKind::ObjCSelectorPiece);
                names += 1;
                continue;
            }
            if !(self.is(Tok::Identifier) || self.tok.is_keyword()) {
                break;
            }
            self.consume_token();
            names += 1;
            if self.consume_colon_splitting_doubles() {
                self.node(piece, NodeKind::ObjCSelectorPiece);
                continue;
            }
            self.node(piece, NodeKind::ObjCSelectorPiece);
            if self.is(Tok::RParen) {
                if names > 1 {
                    ok = self.error();
                }
                break;
            }
            if self.is(Tok::Identifier) || self.tok.is_keyword() {
                ok = self.error();
                continue;
            }
            break;
        }
        let closed = self.consume_if(Tok::RParen) || self.error();
        self.node(mark, NodeKind::ObjCSelectorPieceList);
        if names == 0 && closed {
            return self.error();
        }
        ok && closed
    }

    fn consume_colon_splitting_doubles(&mut self) -> bool {
        if self.is(Tok::ColonColon) {
            self.consume_starting_character_of_current_token(Tok::Colon, 1);
            return true;
        }
        self.consume_if(Tok::Colon)
    }

    fn parse_effects_attribute(&mut self) -> bool {
        let mark = self.open_arguments();
        if !self.is(Tok::Identifier) {
            let ok = self.error();
            return self.close_arguments(mark, NodeKind::EffectsAttributeArgumentList, ok);
        }
        if matches!(self.tok_text(), b"readonly" | b"readnone" | b"readwrite" | b"releasenone") {
            self.consume_token();
        } else {
            while !matches!(self.tok.kind, Tok::RParen | Tok::Eof) {
                self.consume_token();
            }
        }
        self.close_arguments(mark, NodeKind::EffectsAttributeArgumentList, true)
    }

    fn parse_storage_restrictions_attribute(&mut self) -> bool {
        if !self.is(Tok::LParen) {
            return self.error();
        }
        let mark = self.open_arguments();
        let mut initializes = false;
        let mut accesses = false;
        let mut ok = true;
        while ok && !self.is(Tok::RParen) {
            let first = self.mark();
            let label =
                if self.tok.can_be_argument_label() && self.peek().is(Tok::Colon) { self.tok_text() } else { b"" };
            let seen = match label {
                b"initializes" => &mut initializes,
                b"accesses" => &mut accesses,
                _ => {
                    ok = self.error();
                    break;
                }
            };
            if *seen {
                ok = self.error();
                break;
            }
            *seen = true;
            self.consume_token();
            self.consume_token();
            let mut element = first;
            loop {
                if !self.is(Tok::Identifier) {
                    ok = self.error();
                    break;
                }
                self.leaf(NodeKind::DeclReferenceExpr);
                self.node(element, NodeKind::LabeledExpr);
                if !self.consume_if(Tok::Comma) {
                    break;
                }
                if self.peek().is(Tok::Colon) {
                    break;
                }
                element = self.mark();
            }
        }
        self.close_arguments(mark, NodeKind::ArgumentList, ok)
    }

    fn parse_unavailable_from_async_attribute(&mut self) -> bool {
        self.parse_argument_values(true, |p| {
            p.labeled(|p| {
                if p.tok.can_be_argument_label() && p.peek().is(Tok::Colon) {
                    let label = p.tok_text();
                    p.consume_token();
                    p.consume_token();
                    if label != b"message" {
                        return p.error();
                    }
                } else if p.is_ckw("message") || !matches!(p.tok.kind, Tok::RParen | Tok::Comma) {
                    p.error();
                    if p.is_ckw("message") {
                        p.consume_token();
                    }
                }
                p.attr_string()
            })
        })
    }

    fn parse_raw_layout_attribute(&mut self, paren: bool) -> bool {
        self.parse_argument_values(paren, |p| {
            if !p.tok.can_be_argument_label() || !p.peek().is(Tok::Colon) {
                return p.error();
            }
            let first = p.tok_text();
            let integer = |p: &mut Self| {
                if !p.is(Tok::IntegerLiteral) || p.decimal().is_none() {
                    return p.error();
                }
                p.leaf(NodeKind::IntegerLiteralExpr);
                true
            };
            let moves_as_like = |p: &mut Self| {
                if p.consume_if(Tok::Comma) && p.is(Tok::Identifier) {
                    return p.labeled(|p| {
                        if !p.is_text(b"movesAsLike") {
                            return p.error();
                        }
                        p.leaf(NodeKind::DeclReferenceExpr);
                        true
                    });
                }
                true
            };
            match first {
                b"size" => {
                    p.labeled(|p| p.consume_label() && integer(p))
                        && (p.consume_if(Tok::Comma) || p.error())
                        && p.labeled(|p| p.consume_named_label(b"alignment") && integer(p))
                }
                b"like" => p.labeled(|p| p.consume_label() && p.parse_type()) && moves_as_like(p),
                b"likeArrayOf" => {
                    p.labeled(|p| p.consume_label() && p.parse_type())
                        && (p.consume_if(Tok::Comma) || p.error())
                        && p.labeled(|p| {
                            p.consume_named_label(b"count")
                                && if p.is(Tok::IntegerLiteral) { integer(p) } else { p.parse_type() }
                        })
                        && moves_as_like(p)
                }
                _ => p.error(),
            }
        })
    }

    fn parse_specialize_attribute(&mut self, paren: bool, public: bool) -> bool {
        if !paren {
            return self.error();
        }
        let mark = self.open_arguments();
        let mut ok = true;
        while !self.is(Tok::KwWhere) {
            if !self.is(Tok::Identifier) || public {
                ok = self.error();
                break;
            }
            let element = self.mark();
            let label = self.tok_text();
            self.consume_token();
            if !self.consume_if(Tok::Colon) {
                ok = self.error();
                break;
            }
            let kind = match label {
                b"availability" => {
                    if !self.parse_specialize_availability() {
                        ok = false;
                        break;
                    }
                    self.node(element, NodeKind::SpecializeAvailabilityArgument);
                    continue;
                }
                b"exported" => {
                    if !self.consume_if(Tok::KwTrue) && !self.consume_if(Tok::KwFalse) {
                        ok = self.error();
                        break;
                    }
                    NodeKind::LabeledSpecializeArgument
                }
                b"kind" => {
                    if self.is(Tok::Identifier) {
                        if !matches!(self.tok_text(), b"partial" | b"full") {
                            self.error();
                        }
                        self.consume_token();
                    } else if self.consume_if(Tok::KwTrue) || self.consume_if(Tok::KwFalse) {
                        self.error();
                    }
                    NodeKind::LabeledSpecializeArgument
                }
                b"target" => {
                    if !self.parse_attr_decl_name(ATTR_NAME) {
                        ok = false;
                        break;
                    }
                    NodeKind::SpecializeTargetFunctionArgument
                }
                b"spi" => {
                    if !self.tok.is_identifier_or_underscore() {
                        self.error();
                        self.consume_token();
                        ok = false;
                        break;
                    }
                    self.consume_token();
                    NodeKind::LabeledSpecializeArgument
                }
                _ => {
                    self.error();
                    NodeKind::LabeledSpecializeArgument
                }
            };
            self.node(element, kind);
            if !self.consume_if(Tok::Comma) {
                ok = self.error();
                break;
            }
        }
        if ok && self.is(Tok::KwWhere) {
            ok = self.parse_generic_where_clause();
        }
        let kind =
            if public { NodeKind::SpecializedAttributeArgument } else { NodeKind::SpecializeAttributeArgumentList };
        self.close_arguments(mark, kind, ok)
    }

    fn parse_specialize_availability(&mut self) -> bool {
        self.parse_availability_arguments() && (self.consume_if(Tok::Semi) || self.error())
    }

    fn parse_differentiable_arguments(&mut self) -> bool {
        let start = self.tok.start;
        let trailing_comma = |p: &mut Self| -> bool {
            if !p.consume_if(Tok::Comma) {
                return true;
            }
            if matches!(p.tok.kind, Tok::KwWhere | Tok::RParen) || !p.is_text(b"wrt") {
                return p.error();
            }
            true
        };
        if self.is(Tok::Identifier) {
            match self.tok_text() {
                b"reverse" | b"_linear" => {
                    self.consume_token();
                    if !matches!(self.tok.kind, Tok::Comma | Tok::KwWhere) {
                        return true;
                    }
                    if !trailing_comma(self) {
                        return false;
                    }
                }
                b"wrt" | b"withRespectTo" => {}
                _ => return self.error(),
            }
        }
        if self.is_text(b"withRespectTo") {
            return self.error();
        }
        if self.is_text(b"wrt") {
            if !self.parse_differentiability_parameters(true) {
                return false;
            }
            if !matches!(self.tok.kind, Tok::Comma | Tok::KwWhere) {
                return true;
            }
            if !trailing_comma(self) {
                return false;
            }
        }
        if self.tok.start == start && !matches!(self.tok.kind, Tok::KwWhere | Tok::RParen) {
            return self.error();
        }
        if self.is(Tok::KwWhere) {
            return self.parse_generic_where_clause();
        }
        true
    }

    fn parse_differentiability_parameters(&mut self, named: bool) -> bool {
        let mark = self.mark();
        self.consume_token();
        if !self.consume_if(Tok::Colon) {
            return self.error();
        }
        let parameter = |p: &mut Self| -> bool {
            match p.tok.kind {
                Tok::Identifier if named => {
                    p.consume_token();
                    true
                }
                Tok::IntegerLiteral if p.decimal().is_some() => {
                    p.consume_token();
                    true
                }
                Tok::KwSelf => {
                    p.consume_token();
                    true
                }
                _ => p.error(),
            }
        };
        let ok = if self.consume_if(Tok::LParen) {
            let mut ok = parameter(self);
            while ok && !self.is(Tok::RParen) {
                ok = (self.consume_if(Tok::Comma) || self.error()) && parameter(self);
            }
            ok && self.consume_if(Tok::RParen)
        } else {
            parameter(self)
        };
        self.node(mark, NodeKind::DifferentiabilityWithRespectToArgument);
        ok
    }

    fn parse_derivative_arguments(&mut self, derivative: bool) -> bool {
        if !self.consume_named_label(b"of") || !self.parse_qualified_decl_name() {
            return false;
        }
        if !self.consume_if(Tok::Comma) {
            return self.is(Tok::RParen) || self.error();
        }
        if !self.is_text(b"wrt") {
            return self.error();
        }
        self.parse_differentiability_parameters(derivative)
    }

    fn parse_qualified_decl_name(&mut self) -> bool {
        let mark = self.mark();
        if !self.parse_attr_decl_name(ATTR_NAME) {
            return false;
        }
        while matches!(self.tok.kind, Tok::Period | Tok::PeriodPrefix) {
            let next = self.peek();
            if next.is(Tok::Identifier)
                && matches!(
                    self.text(&next),
                    b"get"
                        | b"set"
                        | b"_read"
                        | b"_modify"
                        | b"unsafeAddress"
                        | b"unsafeMutableAddress"
                        | b"init"
                        | b"willSet"
                        | b"didSet"
                        | b"read"
                        | b"modify"
                )
                && !self.lookahead(|p| {
                    p.consume_token();
                    p.consume_token();
                    matches!(p.tok.kind, Tok::Period | Tok::PeriodPrefix)
                })
            {
                self.consume_token();
                self.consume_token();
                break;
            }
            self.tok.kind = Tok::Period;
            self.consume_token();
            if !self.parse_attr_decl_name_tokens(ATTR_NAME) {
                return false;
            }
            self.node(mark, NodeKind::MemberAccessExpr);
        }
        true
    }

    fn parse_macro_role_attribute(&mut self, paren: bool, attached: bool) -> bool {
        if !paren {
            return self.error();
        }
        let mark = self.open_arguments();
        let left = mark.start as usize;
        let mut role = false;
        let mut conformances = false;
        let mut names = false;
        let ok = self.parse_list(Tok::RParen, left, |p| {
            p.labeled(|p| {
                let label = if p.tok.can_be_argument_label() && p.peek().is(Tok::Colon) {
                    let label = p.tok_text();
                    p.consume_token();
                    p.consume_token();
                    label
                } else {
                    b""
                };
                if !matches!(label, b"" | b"names" | b"conformances") {
                    return p.error();
                }
                if label.is_empty() && !conformances && !names && !role {
                    role = true;
                    let known = if p.is(Tok::KwExtension) {
                        attached
                    } else if p.is(Tok::Identifier) {
                        match p.tok_text() {
                            b"expression" | b"declaration" => !attached,
                            b"accessor" | b"memberAttribute" | b"member" | b"peer" | b"conformance" | b"preamble"
                            | b"body" => attached,
                            _ => false,
                        }
                    } else {
                        return p.error();
                    };
                    p.tok.kind = Tok::Identifier;
                    p.leaf(NodeKind::DeclReferenceExpr);
                    return known || p.error();
                }
                if label == b"conformances" || label.is_empty() && conformances && !names {
                    conformances = true;
                    return p.parse_expr(false);
                }
                if label.is_empty() != names {
                    p.error();
                }
                names = true;
                if !p.is(Tok::Identifier) {
                    return p.error();
                }
                let needs_argument = match p.tok_text() {
                    b"named" | b"prefixed" | b"suffixed" => true,
                    b"overloaded" | b"arbitrary" => false,
                    _ => return p.error(),
                };
                let call = p.mark();
                p.leaf(NodeKind::DeclReferenceExpr);
                if !needs_argument {
                    if p.is(Tok::LParen) {
                        p.error();
                        p.skip_single();
                    }
                    return true;
                }
                if !p.is(Tok::LParen) {
                    return p.error();
                }
                let list = p.open_arguments();
                let ok = p.labeled(|p| p.parse_attr_decl_name(MACRO_NAME));
                let ok = ok && (p.consume_if(Tok::RParen) || p.error());
                p.node(list, NodeKind::ArgumentList);
                p.node(call, NodeKind::FunctionCallExpr);
                ok
            })
        });
        self.node(mark, NodeKind::ArgumentList);
        ok && (role || self.error())
    }

    pub(crate) fn parse_lifetime_arguments(&mut self, paren: bool) -> bool {
        if !paren {
            return self.error();
        }
        let mark = self.open_arguments();
        let left = mark.start as usize;
        let mut first = true;
        let ok = self.parse_list(Tok::RParen, left, |p| {
            p.labeled(|p| {
                if std::mem::take(&mut first)
                    && matches!(p.tok.kind, Tok::Identifier | Tok::IntegerLiteral | Tok::KwSelf)
                    && p.peek().is(Tok::Colon)
                {
                    if p.is(Tok::IntegerLiteral) {
                        return p.error();
                    }
                    p.consume_token();
                    p.consume_token();
                }
                let next = p.peek();
                let source = matches!(next.kind, Tok::Identifier | Tok::IntegerLiteral | Tok::KwSelf);
                let wrapper = if source && p.is_ckw("copy") {
                    Some(NodeKind::CopyExpr)
                } else if source && p.is_ckw("borrow") {
                    Some(NodeKind::BorrowExpr)
                } else if source && p.is(Tok::AmpPrefix) {
                    Some(NodeKind::InOutExpr)
                } else {
                    None
                };
                let expr = p.mark();
                if wrapper.is_some() {
                    p.consume_token();
                }
                if !matches!(p.tok.kind, Tok::Identifier | Tok::KwSelf) {
                    return p.error();
                }
                p.leaf(NodeKind::DeclReferenceExpr);
                if let Some(kind) = wrapper {
                    p.node(expr, kind);
                }
                true
            })
        });
        self.node(mark, NodeKind::ArgumentList);
        ok
    }

    fn parse_attr_decl_name(&mut self, flags: NameFlags) -> bool {
        let mark = self.mark();
        if !self.parse_attr_decl_name_tokens(flags) {
            return false;
        }
        self.node(mark, NodeKind::DeclReferenceExpr);
        true
    }

    fn parse_attr_decl_name_tokens(&mut self, flags: NameFlags) -> bool {
        let ok = match self.tok.kind {
            Tok::Identifier => true,
            Tok::KwSelf | Tok::KwCapitalSelf => flags.self_names || flags.keywords,
            _ if self.tok.is_any_operator() => flags.operators,
            _ => flags.keywords && self.tok.is_keyword(),
        };
        if !ok {
            return self.error();
        }
        if self.tok.is_keyword() && !matches!(self.tok.kind, Tok::KwSelf | Tok::KwCapitalSelf) {
            self.tok.kind = Tok::Identifier;
        }
        self.consume_token();
        if flags.compound && self.tok.is_following_lparen() {
            let next = self.peek();
            let possible = flags.zero_arg && next.is(Tok::RParen)
                || next.can_be_argument_label()
                || matches!(next.kind, Tok::Colon | Tok::ColonColon);
            if possible && self.lookahead(|p| p.can_parse_decl_name_arguments()) {
                self.parse_decl_name_arguments();
            }
        }
        true
    }

    fn can_parse_decl_name_arguments(&mut self) -> bool {
        self.consume_token();
        while !self.is(Tok::RParen) {
            if self.consume_colon_splitting_doubles() {
                continue;
            }
            if !self.tok.can_be_argument_label() {
                return false;
            }
            self.consume_token();
            if !self.consume_colon_splitting_doubles() {
                return false;
            }
        }
        true
    }

    pub(crate) fn parse_decl_name_arguments(&mut self) {
        let mark = self.open_arguments();
        while !self.is(Tok::RParen) {
            let argument = self.mark();
            if self.consume_colon_splitting_doubles() {
                self.error();
            } else {
                self.consume_token();
                self.consume_colon_splitting_doubles();
            }
            self.node(argument, NodeKind::DeclNameArgument);
        }
        self.consume_token();
        self.node(mark, NodeKind::DeclNameArguments);
    }

    fn parse_availability_arguments(&mut self) -> bool {
        if !(self.is(Tok::Identifier) || self.tok.is_any_operator() && self.tok_text() == b"*") {
            return self.error();
        }
        if self.tok_text() != b"*" && matches!(self.peek().kind, Tok::IntegerLiteral | Tok::FloatingLiteral) {
            return self.parse_availability_spec_list(SpecSource::Available);
        }
        self.parse_extended_availability()
    }

    fn parse_extended_availability(&mut self) -> bool {
        self.leaf(NodeKind::AvailabilityArgument);
        if !self.consume_if(Tok::Comma) {
            return self.error();
        }
        loop {
            let argument = self.mark();
            if !self.is(Tok::Identifier) {
                return self.error();
            }
            let label = self.tok_text();
            let ok = match label {
                b"message" | b"renamed" => self.parse_availability_labeled(|p| p.attr_string()),
                b"introduced" | b"obsoleted" => self.parse_availability_labeled(Self::parse_version_tuple),
                b"deprecated" => {
                    if matches!(self.peek().kind, Tok::Colon | Tok::Equal) {
                        self.parse_availability_labeled(Self::parse_version_tuple)
                    } else {
                        self.consume_token();
                        true
                    }
                }
                b"unavailable" | b"noasync" => {
                    self.consume_token();
                    true
                }
                _ => return self.error(),
            };
            self.node(argument, NodeKind::AvailabilityArgument);
            if !ok {
                return false;
            }
            if !self.consume_if(Tok::Comma) {
                return true;
            }
        }
    }

    fn parse_availability_labeled(&mut self, value: impl FnOnce(&mut Self) -> bool) -> bool {
        let mark = self.mark();
        self.consume_token();
        let ok = match self.tok.kind {
            Tok::Colon => {
                self.consume_token();
                value(self)
            }
            Tok::Equal => {
                self.error();
                self.consume_token();
                value(self);
                false
            }
            _ => self.error(),
        };
        self.node(mark, NodeKind::AvailabilityLabeledArgument);
        ok
    }

    pub(crate) fn parse_availability_spec_list(&mut self, source: SpecSource) -> bool {
        let mut ok = true;
        let mut specs = 0;
        loop {
            ok &= self.parse_availability_spec();
            specs += 1;
            if self.tok.is_binary_operator() {
                ok = self.error();
                self.consume_token();
            } else if self.consume_if(Tok::Comma) {
                if source == SpecSource::Unavailable && self.is(Tok::RParen) {
                    break;
                }
                if self.tok.is_identifier_or_underscore()
                    && !matches!(self.peek().kind, Tok::IntegerLiteral | Tok::FloatingLiteral)
                    && specs > 0
                    && matches!(
                        self.tok_text(),
                        b"deprecated" | b"renamed" | b"introduced" | b"message" | b"obsoleted" | b"unavailable"
                    )
                {
                    ok = self.error();
                    self.consume_token();
                    break;
                }
            } else {
                break;
            }
        }
        ok
    }

    fn parse_availability_spec(&mut self) -> bool {
        let mark = self.mark();
        if self.tok.is_binary_operator() && self.tok_text() == b"*" {
            self.consume_token();
            self.node(mark, NodeKind::AvailabilityArgument);
            return true;
        }
        if !self.is(Tok::Identifier) {
            return self.error();
        }
        self.consume_token();
        let mut ok = true;
        if self.tok.is_binary_operator() && self.tok_text() == b">=" {
            ok = self.error();
            self.consume_token();
        }
        if matches!(self.tok.kind, Tok::IntegerLiteral | Tok::FloatingLiteral) {
            ok &= self.parse_version_tuple();
        }
        self.node(mark, NodeKind::PlatformVersion);
        self.node(mark, NodeKind::AvailabilityArgument);
        ok
    }

    fn parse_version_tuple(&mut self) -> bool {
        let mark = self.mark();
        let ok = match self.tok.kind {
            Tok::IntegerLiteral => match self.decimal() {
                Some(major) => {
                    self.consume_token();
                    major != 0 || !self.swift6 || self.error()
                }
                None => {
                    self.consume_token();
                    self.error()
                }
            },
            Tok::FloatingLiteral => {
                let text = self.tok_text();
                let parts: Option<(u32, u32)> = text.iter().position(|&c| c == b'.').and_then(|dot| {
                    let digits = |s: &[u8]| -> Option<u32> {
                        if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
                            return None;
                        }
                        std::str::from_utf8(s).ok()?.parse().ok()
                    };
                    Some((digits(&text[..dot])?, digits(&text[dot + 1..])?))
                });
                self.consume_token();
                match parts {
                    None => self.error(),
                    Some((major, minor)) => {
                        let mut ok = true;
                        let mut micro = 0;
                        if self.is(Tok::Period) {
                            self.consume_token();
                            match (self.is(Tok::IntegerLiteral), self.decimal()) {
                                (true, Some(value)) => {
                                    micro = value;
                                    self.consume_token();
                                }
                                _ => {
                                    ok = self.error();
                                    if self.is(Tok::IntegerLiteral)
                                        || matches!(self.peek().kind, Tok::RParen | Tok::Comma)
                                    {
                                        self.consume_token();
                                    }
                                }
                            }
                        }
                        ok && (major != 0 || minor != 0 || micro != 0 || !self.swift6 || self.error())
                    }
                }
            }
            _ => self.error(),
        };
        self.node(mark, NodeKind::VersionTuple);
        ok
    }

    pub(crate) fn parse_pound_availability(&mut self) -> bool {
        let mark = self.mark();
        let source = if self.is(Tok::PoundUnavailable) { SpecSource::Unavailable } else { SpecSource::Available };
        self.consume_token();
        if !self.tok.is_following_lparen() {
            self.node(mark, NodeKind::AvailabilityCondition);
            return self.error();
        }
        self.consume_token();
        let mut ok = self.parse_availability_spec_list(source);
        ok &= self.consume_if(Tok::RParen) || self.error();
        if source == SpecSource::Available
            && self.tok.is_any_operator()
            && self.tok_text() == b"=="
            && self.peek().is(Tok::KwFalse)
        {
            self.node(mark, NodeKind::AvailabilityCondition);
            self.consume_token();
            self.consume_token();
            return self.error();
        }
        self.node(mark, NodeKind::AvailabilityCondition);
        ok
    }

    pub(crate) fn parse_pound_has_symbol(&mut self) -> bool {
        let mark = self.mark();
        self.consume_token();
        if !self.tok.is_following_lparen() {
            self.node(mark, NodeKind::MacroExpansionExpr);
            return self.error();
        }
        let ok = self.parse_argument_values(true, |p| p.labeled(|p| p.parse_expr(true)));
        self.node(mark, NodeKind::MacroExpansionExpr);
        ok
    }

    pub(crate) fn parse_selector_arguments(&mut self, selector: bool) -> bool {
        let mark = self.open_arguments();
        let element = self.mark();
        let ok = if selector {
            if self.peek().is(Tok::Colon) && (self.is_ckw("getter") || self.is_ckw("setter")) {
                self.tok.kind = Tok::ContextualKeyword;
                self.consume_token();
                self.consume_token();
            }
            self.parse_expr(false)
        } else {
            self.parse_object_key_path()
        };
        self.node(element, NodeKind::LabeledExpr);
        self.close_arguments(mark, NodeKind::ArgumentList, ok)
    }

    fn parse_object_key_path(&mut self) -> bool {
        let mark = self.mark();
        if !self.parse_attr_decl_name(KEY_PATH_NAME) {
            return false;
        }
        let flags = NameFlags { keywords: true, ..KEY_PATH_NAME };
        while self.is(Tok::Period) {
            self.consume_token();
            if !self.parse_attr_decl_name_tokens(flags) {
                return false;
            }
            self.node(mark, NodeKind::MemberAccessExpr);
        }
        true
    }

    pub(crate) fn parse_type_attribute_arguments(&mut self, kind: TypeAttr) -> bool {
        match kind {
            TypeAttr::Convention => self.parse_argument_values(true, |p| {
                if !p.is(Tok::Identifier) {
                    return p.error();
                }
                let witness = p.tok_text() == b"witness_method";
                let ok = p.labeled(|p| {
                    if witness {
                        p.consume_token();
                        return (p.consume_if(Tok::Colon) || p.error()) && p.parse_attr_decl_name(PLAIN_NAME_SELF);
                    }
                    p.leaf(NodeKind::DeclReferenceExpr);
                    true
                });
                ok && (!p.consume_if(Tok::Comma) || p.labeled(|p| p.consume_named_label(b"cType") && p.attr_string()))
            }),
            TypeAttr::Lifetime => self.parse_lifetime_arguments(true),
            TypeAttr::OpaqueReturnTypeOf => self.parse_argument_values(true, |p| {
                p.labeled(Self::attr_string_literal)
                    && (p.consume_if(Tok::Comma) || p.error())
                    && p.labeled(|p| {
                        if !p.is(Tok::IntegerLiteral) || p.decimal().is_none() {
                            return p.error();
                        }
                        p.leaf(NodeKind::IntegerLiteralExpr);
                        true
                    })
            }),
            TypeAttr::Isolated => self.parse_argument_values(true, |p| {
                p.labeled(|p| {
                    let known = p.is_text(b"any");
                    if !p.is(Tok::Identifier) {
                        return p.error();
                    }
                    p.leaf(NodeKind::DeclReferenceExpr);
                    known || p.error()
                })
            }),
            TypeAttr::Differentiable => {
                let mark = self.open_arguments();
                let ok = matches!(self.tok_text(), b"reverse" | b"_linear") || self.error();
                self.consume_token();
                self.close_arguments(mark, NodeKind::DifferentiableAttributeArguments, ok)
            }
            _ => self.parse_argument_list(Tok::LParen, Tok::RParen, false, false),
        }
    }
}

const PLAIN_NAME_SELF: NameFlags = NameFlags { self_names: true, ..PLAIN_NAME };
