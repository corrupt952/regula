// Ported from swiftlang/swift lib/Parse/Lexer.cpp (swift-6.4.2-RELEASE) and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::token::{Tok, Token, keyword_kind, pound_kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForwardSlashRegexMode {
    None,
    Tentative,
    Always,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LexerState {
    cur: usize,
    next: Token,
}

pub(crate) struct Lexer<'a> {
    pub src: &'a [u8],
    content_start: usize,
    cur: usize,
    next: Token,
    keep_comments: bool,
    comment_start: Option<usize>,
    pub forward_slash_regex_mode: ForwardSlashRegexMode,
    pub diagnostics: Vec<(usize, &'static str)>,
    pub comments: Vec<(u32, u32)>,
    pub lexed: u64,
}

#[inline]
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

#[inline]
fn is_hex_digit(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

#[inline]
fn is_ascii_ident_continue(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

static IDENT_CONTINUE: [bool; 256] = {
    let mut table = [false; 256];
    let mut c = 0;
    while c < 128 {
        table[c] = (c as u8).is_ascii_alphanumeric() || c == b'_' as usize || c == b'$' as usize;
        c += 1;
    }
    table
};

#[inline]
pub(crate) fn decode_utf8(src: &[u8], i: usize) -> Option<(u32, usize)> {
    let b0 = *src.get(i)? as u32;
    if b0 < 0x80 {
        return Some((b0, 1));
    }
    let (len, init) = if b0 & 0xE0 == 0xC0 {
        (2, b0 & 0x1F)
    } else if b0 & 0xF0 == 0xE0 {
        (3, b0 & 0x0F)
    } else if b0 & 0xF8 == 0xF0 {
        (4, b0 & 0x07)
    } else {
        return None;
    };
    let mut c = init;
    for k in 1..len {
        let b = *src.get(i + k)? as u32;
        if b & 0xC0 != 0x80 {
            return None;
        }
        c = (c << 6) | (b & 0x3F);
    }
    let min = [0, 0, 0x80, 0x800, 0x10000][len];
    if c < min || c > 0x10FFFF || (0xD800..=0xDFFF).contains(&c) {
        return None;
    }
    Some((c, len))
}

fn is_valid_identifier_continuation_code_point(c: u32) -> bool {
    if c < 0x80 {
        return is_ascii_ident_continue(c as u8);
    }
    c == 0x00A8
        || c == 0x00AA
        || c == 0x00AD
        || c == 0x00AF
        || (0x00B2..=0x00B5).contains(&c)
        || (0x00B7..=0x00BA).contains(&c)
        || (0x00BC..=0x00BE).contains(&c)
        || (0x00C0..=0x00D6).contains(&c)
        || (0x00D8..=0x00F6).contains(&c)
        || (0x00F8..=0x00FF).contains(&c)
        || (0x0100..=0x167F).contains(&c)
        || (0x1681..=0x180D).contains(&c)
        || (0x180F..=0x1FFF).contains(&c)
        || (0x200B..=0x200D).contains(&c)
        || (0x202A..=0x202E).contains(&c)
        || (0x203F..=0x2040).contains(&c)
        || c == 0x2054
        || (0x2060..=0x206F).contains(&c)
        || (0x2070..=0x218F).contains(&c)
        || (0x2460..=0x24FF).contains(&c)
        || (0x2776..=0x2793).contains(&c)
        || (0x2C00..=0x2DFF).contains(&c)
        || (0x2E80..=0x2FFF).contains(&c)
        || (0x3004..=0x3007).contains(&c)
        || (0x3021..=0x302F).contains(&c)
        || (0x3031..=0x303F).contains(&c)
        || (0x3040..=0xD7FF).contains(&c)
        || (0xF900..=0xFD3D).contains(&c)
        || (0xFD40..=0xFDCF).contains(&c)
        || (0xFDF0..=0xFE44).contains(&c)
        || (0xFE47..=0xFFF8).contains(&c)
        || ((0x10000..=0xEFFFD).contains(&c) && (c & 0xFFFF) <= 0xFFFD)
}

fn is_valid_identifier_start_code_point(c: u32) -> bool {
    if !is_valid_identifier_continuation_code_point(c) {
        return false;
    }
    if c < 0x80 && (is_digit(c as u8) || c == b'$' as u32) {
        return false;
    }
    !((0x0300..=0x036F).contains(&c)
        || (0x1DC0..=0x1DFF).contains(&c)
        || (0x20D0..=0x20FF).contains(&c)
        || (0xFE20..=0xFE2F).contains(&c))
}

pub(crate) fn is_operator_start_code_point(c: u32) -> bool {
    if c < 0x80 {
        return matches!(
            c as u8,
            b'/' | b'=' | b'-' | b'+' | b'*' | b'%' | b'<' | b'>' | b'!' | b'&' | b'|' | b'^' | b'~' | b'.' | b'?'
        );
    }
    (0x00A1..=0x00A7).contains(&c)
        || c == 0x00A9
        || c == 0x00AB
        || c == 0x00AC
        || c == 0x00AE
        || c == 0x00B0
        || c == 0x00B1
        || c == 0x00B6
        || c == 0x00BB
        || c == 0x00BF
        || c == 0x00D7
        || c == 0x00F7
        || c == 0x2016
        || c == 0x2017
        || (0x2020..=0x2027).contains(&c)
        || (0x2030..=0x203E).contains(&c)
        || (0x2041..=0x2053).contains(&c)
        || (0x2055..=0x205E).contains(&c)
        || (0x2190..=0x23FF).contains(&c)
        || (0x2500..=0x2775).contains(&c)
        || (0x2794..=0x2BFF).contains(&c)
        || (0x2E00..=0x2E7F).contains(&c)
        || (0x3001..=0x3003).contains(&c)
        || (0x3008..=0x3030).contains(&c)
}

pub(crate) fn is_operator_continuation_code_point(c: u32) -> bool {
    if is_operator_start_code_point(c) {
        return true;
    }
    (0x0300..=0x036F).contains(&c)
        || (0x1DC0..=0x1DFF).contains(&c)
        || (0x20D0..=0x20FF).contains(&c)
        || (0xFE00..=0xFE0F).contains(&c)
        || (0xFE20..=0xFE2F).contains(&c)
        || (0xE0100..=0xE01EF).contains(&c)
}

fn is_forbidden_raw_identifier_whitespace(c: u32) -> bool {
    (0x0009..=0x000D).contains(&c)
        || c == 0x0085
        || c == 0x00A0
        || c == 0x1680
        || (0x2000..=0x200A).contains(&c)
        || (0x2028..=0x2029).contains(&c)
        || c == 0x202F
        || c == 0x205F
        || c == 0x3000
}

fn is_permitted_raw_identifier_whitespace(c: u32) -> bool {
    c == 0x0020 || c == 0x200E || c == 0x200F
}

fn is_valid_identifier_escaped_code_point(c: u32) -> bool {
    if c == b'`' as u32 || c == b'\\' as u32 {
        return false;
    }
    if c <= 0x001F || c == 0x007F {
        return false;
    }
    !is_forbidden_raw_identifier_whitespace(c)
}

#[inline(always)]
fn advance_if(src: &[u8], ptr: &mut usize, predicate: impl Fn(u32) -> bool) -> bool {
    if *ptr < src.len() && src[*ptr] < 0x80 {
        if predicate(src[*ptr] as u32) {
            *ptr += 1;
            return true;
        }
        return false;
    }
    match decode_utf8(src, *ptr) {
        Some((c, n)) if predicate(c) => {
            *ptr += n;
            true
        }
        _ => false,
    }
}

#[inline]
fn advance_if_valid_start_of_identifier(src: &[u8], ptr: &mut usize) -> bool {
    advance_if(src, ptr, is_valid_identifier_start_code_point)
}

#[inline]
fn advance_if_valid_continuation_of_identifier(src: &[u8], ptr: &mut usize) -> bool {
    advance_if(src, ptr, is_valid_identifier_continuation_code_point)
}

#[inline]
fn advance_if_valid_escaped_identifier(src: &[u8], ptr: &mut usize) -> bool {
    advance_if(src, ptr, is_valid_identifier_escaped_code_point)
}

#[inline]
fn advance_if_valid_start_of_operator(src: &[u8], ptr: &mut usize) -> bool {
    advance_if(src, ptr, is_operator_start_code_point)
}

#[inline]
fn advance_if_valid_continuation_of_operator(src: &[u8], ptr: &mut usize) -> bool {
    advance_if(src, ptr, is_operator_continuation_code_point)
}

fn is_escaped_identifier_entirely_whitespace(s: &[u8]) -> bool {
    if s.is_empty() {
        return true;
    }
    let mut p = 0;
    if !advance_if(s, &mut p, is_permitted_raw_identifier_whitespace) {
        return false;
    }
    while p < s.len() && advance_if(s, &mut p, is_permitted_raw_identifier_whitespace) {}
    p == s.len()
}

pub(crate) fn is_operator(s: &[u8]) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut p = 0;
    if !advance_if_valid_start_of_operator(s, &mut p) {
        return false;
    }
    while p < s.len() && advance_if_valid_continuation_of_operator(s, &mut p) {}
    p == s.len()
}

#[inline]
fn is_editor_placeholder(s: &[u8]) -> bool {
    s.starts_with(b"<#")
}

const LOW_BITS: u64 = 0x0101_0101_0101_0101;
const HIGH_BITS: u64 = 0x8080_8080_8080_8080;

#[inline]
fn end_of_spaces(src: &[u8], mut at: usize) -> usize {
    while let Some(chunk) = src.get(at..).and_then(<[u8]>::first_chunk::<8>) {
        let other = u64::from_le_bytes(*chunk) ^ (LOW_BITS * 0x20);
        if other != 0 {
            return at + other.trailing_zeros() as usize / 8;
        }
        at += 8;
    }
    while src.get(at) == Some(&b' ') {
        at += 1;
    }
    at
}

#[inline]
fn end_of_plain_text(src: &[u8], mut at: usize) -> usize {
    let equal = |word: u64, byte: u8| {
        let other = word ^ (LOW_BITS * u64::from(byte));
        other.wrapping_sub(LOW_BITS) & !other
    };
    while let Some(chunk) = src.get(at..).and_then(<[u8]>::first_chunk::<8>) {
        let word = u64::from_le_bytes(*chunk);
        let control = word.wrapping_sub(LOW_BITS * 0x20) & !word;
        let special = equal(word, b'"') | equal(word, b'\'') | equal(word, b'\\') | equal(word, 0x7F);
        let stop = (control | special | word) & HIGH_BITS;
        if stop != 0 {
            return at + stop.trailing_zeros() as usize / 8;
        }
        at += 8;
    }
    at
}

impl<'a> Lexer<'a> {
    pub(crate) fn new_at(src: &'a [u8], offset: usize, keep_comments: bool) -> Self {
        let content_start = if src.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
        let mut lexer = Lexer {
            src,
            content_start,
            cur: offset,
            next: Token::NONE,
            keep_comments,
            comment_start: None,
            forward_slash_regex_mode: ForwardSlashRegexMode::None,
            diagnostics: Vec::new(),
            comments: Vec::new(),
            lexed: 0,
        };
        lexer.lex_impl();
        lexer
    }

    pub(crate) fn keep_comments(&self) -> bool {
        self.keep_comments
    }

    pub(crate) fn take_comments(&mut self) -> Vec<(u32, u32)> {
        // Lookahead and interpolation can discover comments out of source order.
        // Keep insertion order until parsing finishes so backtracking can truncate it.
        self.comments.sort_by_key(|&(start, _)| start);
        self.comments.dedup_by_key(|(start, _)| *start);
        std::mem::take(&mut self.comments)
    }

    #[inline]
    fn at(&self, i: usize) -> u8 {
        if i < self.src.len() { self.src[i] } else { 0 }
    }

    #[inline]
    fn buffer_end(&self) -> usize {
        self.src.len()
    }

    fn diagnose(&mut self, offset: usize, message: &'static str) {
        self.diagnostics.push((offset, message));
    }

    #[inline]
    pub(crate) fn lex(&mut self) -> Token {
        let result = self.next;
        if result.kind != Tok::Eof {
            self.lex_impl();
        }
        result
    }

    #[inline]
    pub(crate) fn peek_next_token(&self) -> &Token {
        &self.next
    }

    pub(crate) fn state(&self) -> LexerState {
        LexerState { cur: self.cur, next: self.next }
    }

    pub(crate) fn restore(&mut self, state: LexerState) {
        self.cur = state.cur;
        self.next = state.next;
    }

    pub(crate) fn restore_at(&mut self, offset: usize) {
        let mut ptr = offset;
        while ptr > self.content_start {
            let c = self.src[ptr - 1];
            if c == b' ' || c == b'\t' || c == 0 {
                ptr -= 1;
                continue;
            }
            if c == b'\n' || c == b'\r' {
                ptr -= 1;
                break;
            }
            break;
        }
        self.cur = ptr;
        self.diagnostics.retain(|&(offset, _)| offset < ptr);
        self.lex_impl();
    }

    #[inline]
    fn form_token(&mut self, kind: Tok, tok_start: usize) {
        let comment_start = match self.comment_start {
            Some(start) if !self.keep_comments => start as u32,
            _ => tok_start as u32,
        };
        let at_start_of_line = self.next.at_start_of_line;
        self.next = Token {
            kind,
            start: tok_start as u32,
            end: self.cur as u32,
            at_start_of_line,
            escaped_identifier: false,
            multiline_string: false,
            custom_delimiter_len: 0,
            comment_start,
        };
    }

    fn form_escaped_identifier_token(&mut self, tok_start: usize) {
        self.form_token(Tok::Identifier, tok_start);
        self.next.escaped_identifier = true;
    }

    fn form_string_literal_token(
        &mut self,
        tok_start: usize,
        multiline: bool,
        custom_delimiter_len: usize,
        interpolations: &[(usize, usize)],
    ) {
        self.form_token(Tok::StringLiteral, tok_start);
        self.next.multiline_string = multiline;
        self.next.custom_delimiter_len = custom_delimiter_len.min(255) as u8;
        if multiline && self.next.kind != Tok::Eof {
            let begin = tok_start + custom_delimiter_len + 3;
            let end = (self.next.end as usize).saturating_sub(custom_delimiter_len + 3);
            self.validate_multiline_indents(begin, end, custom_delimiter_len, interpolations);
        }
    }

    fn validate_multiline_indents(
        &mut self,
        begin: usize,
        end: usize,
        custom_delimiter_len: usize,
        interpolations: &[(usize, usize)],
    ) {
        let mut start = end;
        while start > begin {
            start -= 1;
            match self.src[start] {
                b' ' | b'\t' => continue,
                b'\n' | b'\r' => {
                    let mut at = start;
                    if self.src[at] == b'\n' && at > 0 {
                        at -= 1;
                    }
                    if self.src[at] == b'\r' && at > 0 {
                        at -= 1;
                    }
                    while at > begin && matches!(self.src[at], b' ' | b'\t') {
                        at -= 1;
                    }
                    if custom_delimiter_len == 0 && self.src[at] == b'\\' {
                        let escape = at;
                        let mut invalid = true;
                        while at > 0 {
                            at -= 1;
                            if self.src[at] != b'\\' {
                                break;
                            }
                            invalid = !invalid;
                        }
                        if invalid {
                            self.diagnose(escape, "escaped newline at the last line is not allowed");
                        }
                    }
                    let src = self.src;
                    let indent = &src[start + 1..end];
                    if indent.is_empty() {
                        return;
                    }
                    let mut segment_start = begin;
                    for (interpolation_start, interpolation_end) in
                        interpolations.iter().copied().chain(std::iter::once((end, end)))
                    {
                        for newline in segment_start..interpolation_start {
                            if !matches!(src[newline], b'\r' | b'\n') {
                                continue;
                            }
                            let line = &src[newline + 1..end];
                            if matches!(line.first(), None | Some(b'\n' | b'\r')) {
                                continue;
                            }
                            let matching = indent.iter().zip(line).take_while(|(a, b)| a == b).count();
                            if matching < indent.len() {
                                self.diagnose(
                                    newline + 1 + matching,
                                    "insufficient indentation of line in multi-line string literal",
                                );
                                return;
                            }
                        }
                        segment_start = interpolation_end;
                    }
                    return;
                }
                _ => {
                    self.diagnose(start + 1, "multi-line string literal closing delimiter must begin on a new line");
                    return;
                }
            }
        }
    }

    fn advance_to_end_of_line(&self, ptr: &mut usize) -> bool {
        let end = self.buffer_end();
        let src = self.src;
        let mut i = *ptr;
        while let Some(chunk) = src.get(i..).and_then(<[u8]>::first_chunk::<8>) {
            let word = u64::from_le_bytes(*chunk);
            let low = word.wrapping_sub(0x0E0E_0E0E_0E0E_0E0E) & !word & 0x8080_8080_8080_8080;
            if low != 0 {
                break;
            }
            i += 8;
        }
        while i < end {
            let c = src[i];
            if c == b'\n' || c == b'\r' {
                *ptr = i;
                return true;
            }
            i += 1;
        }
        *ptr = end;
        false
    }

    fn skip_to_end_of_line(&mut self, eat_newline: bool) {
        let mut ptr = self.cur;
        let is_eol = self.advance_to_end_of_line(&mut ptr);
        self.cur = ptr;
        if eat_newline && is_eol {
            self.cur += 1;
            self.next.at_start_of_line = true;
        }
    }

    fn skip_to_end_of_slash_star_comment(&mut self, ptr: &mut usize, diagnose: bool) -> bool {
        let start = *ptr - 1;
        *ptr += 1;
        let mut depth = 1u32;
        let mut is_multiline = false;
        let end = self.buffer_end();
        loop {
            if *ptr >= end {
                if diagnose {
                    self.diagnose(start, "unterminated '/*' comment");
                }
                return is_multiline;
            }
            let c = self.src[*ptr];
            *ptr += 1;
            match c {
                b'*' => {
                    if self.at(*ptr) == b'/' {
                        *ptr += 1;
                        depth -= 1;
                        if depth == 0 {
                            return is_multiline;
                        }
                    }
                }
                b'/' => {
                    if self.at(*ptr) == b'*' {
                        *ptr += 1;
                        depth += 1;
                    }
                }
                b'\n' | b'\r' => is_multiline = true,
                _ => {}
            }
        }
    }

    fn skip_slash_star_comment(&mut self) {
        let mut ptr = self.cur;
        let is_multiline = self.skip_to_end_of_slash_star_comment(&mut ptr, true);
        self.cur = ptr;
        if is_multiline {
            self.next.at_start_of_line = true;
        }
    }

    fn lex_identifier(&mut self, tok_start: usize) {
        let src = self.src;
        let mut cur = self.cur;
        while cur < src.len() && IDENT_CONTINUE[src[cur] as usize] {
            cur += 1;
        }
        self.cur = cur;
        if cur < src.len() && src[cur] >= 0x80 {
            while advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {}
        }
        let kind = keyword_kind(&self.src[tok_start..self.cur]);
        self.form_token(kind, tok_start);
    }

    fn lex_hash(&mut self) {
        let tok_start = self.cur - 1;
        let mut tmp = self.cur;
        let c = self.at(tmp);
        if c.is_ascii_alphabetic() || c == b'_' {
            loop {
                tmp += 1;
                let c = self.at(tmp);
                if !(c.is_ascii_alphanumeric() || c == b'_') {
                    break;
                }
            }
        }
        let mut kind = pound_kind(&self.src[self.cur..tmp]);
        if kind == Tok::PoundAssert {
            kind = Tok::Pound;
        }
        if kind == Tok::Pound {
            return self.form_token(Tok::Pound, tok_start);
        }
        self.cur = tmp;
        self.form_token(kind, tok_start);
    }

    fn is_left_bound(&self, tok_begin: usize) -> bool {
        if tok_begin == self.content_start {
            return false;
        }
        match self.src[tok_begin - 1] {
            b' ' | b'\r' | b'\n' | b'\t' | b'(' | b'[' | b'{' | b',' | b';' | b':' | 0 => false,
            b'/' => !(tok_begin - 1 != self.content_start && self.src[tok_begin - 2] == b'*'),
            0xA0 => !(tok_begin - 1 != self.content_start && self.src[tok_begin - 2] == 0xC2),
            _ => true,
        }
    }

    fn is_right_bound(&self, tok_end: usize, is_left_bound: bool) -> bool {
        match self.at(tok_end) {
            b':' => self.at(tok_end + 1) == b':',
            b' ' | b'\r' | b'\n' | b'\t' | b')' | b']' | b'}' | b',' | b';' => false,
            0 => false,
            b'.' => !is_left_bound,
            b'/' => !(self.at(tok_end + 1) == b'/' || self.at(tok_end + 1) == b'*'),
            0xC2 => self.at(tok_end + 1) != 0xA0,
            _ => true,
        }
    }

    fn range_contains_placeholder_end(&self, from: usize) -> bool {
        let end = self.buffer_end();
        let mut sub = from;
        while sub + 1 < end {
            if self.src[sub] == b'\n' {
                return false;
            }
            if self.src[sub] == b'#' && self.src[sub + 1] == b'>' {
                return true;
            }
            sub += 1;
        }
        false
    }

    fn lex_operator_identifier(&mut self) {
        let tok_start = self.cur - 1;
        self.cur = tok_start;
        let did_start = advance_if_valid_start_of_operator(self.src, &mut self.cur);
        debug_assert!(did_start);
        loop {
            if self.at(self.cur) == b'.' && self.src[tok_start] != b'.' {
                break;
            }
            if is_editor_placeholder(&self.src[self.cur.min(self.src.len())..])
                && self.range_contains_placeholder_end(self.cur + 2)
            {
                break;
            }
            if self.forward_slash_regex_mode != ForwardSlashRegexMode::None && self.at(self.cur) == b'/' {
                break;
            }
            if !advance_if_valid_continuation_of_operator(self.src, &mut self.cur) {
                break;
            }
        }

        if self.cur - tok_start > 2 {
            let mut ptr = tok_start + 1;
            while ptr != self.cur - 1 {
                if self.src[ptr] == b'/' && (self.src[ptr + 1] == b'/' || self.src[ptr + 1] == b'*') {
                    self.cur = ptr;
                    break;
                }
                ptr += 1;
            }
        }

        let left_bound = self.is_left_bound(tok_start);
        let right_bound = self.is_right_bound(self.cur, left_bound);

        let len = self.cur - tok_start;
        if len == 1 {
            match self.src[tok_start] {
                b'=' => {
                    if self.next.kind != Tok::KwOperator && left_bound != right_bound {
                        self.diagnose(tok_start, "'=' must have consistent whitespace on both sides");
                    }
                    return self.form_token(Tok::Equal, tok_start);
                }
                b'&' => {
                    if !(left_bound == right_bound || left_bound) {
                        return self.form_token(Tok::AmpPrefix, tok_start);
                    }
                }
                b'.' => {
                    if left_bound == right_bound {
                        return self.form_token(Tok::Period, tok_start);
                    }
                    if right_bound {
                        return self.form_token(Tok::PeriodPrefix, tok_start);
                    }
                    let mut after = self.cur;
                    while self.at(after) == b' ' || self.at(after) == b'\t' {
                        after += 1;
                    }
                    if self.is_right_bound(after, left_bound) && self.at(after) != b'/' {
                        self.diagnose(tok_start, "extraneous whitespace after '.' is not permitted");
                        return self.form_token(Tok::Period, tok_start);
                    }
                    self.diagnose(tok_start, "expected member name following '.'");
                    return self.form_token(Tok::Unknown, tok_start);
                }
                b'?' => {
                    if left_bound {
                        return self.form_token(Tok::QuestionPostfix, tok_start);
                    }
                    return self.form_token(Tok::QuestionInfix, tok_start);
                }
                _ => {}
            }
        } else if len == 2 {
            match (self.src[tok_start], self.src[tok_start + 1]) {
                (b'-', b'>') => return self.form_token(Tok::Arrow, tok_start),
                (b'*', b'/') => {
                    self.diagnose(tok_start, "unexpected end of block comment");
                    return self.form_token(Tok::Unknown, tok_start);
                }
                _ => {}
            }
        } else if self.src[tok_start..self.cur].windows(2).any(|pair| pair == b"*/") {
            self.diagnose(tok_start, "unexpected end of block comment");
            return self.form_token(Tok::Unknown, tok_start);
        }

        if left_bound == right_bound {
            let kind = if left_bound { Tok::OperBinaryUnspaced } else { Tok::OperBinarySpaced };
            return self.form_token(kind, tok_start);
        }
        let kind = if left_bound { Tok::OperPostfix } else { Tok::OperPrefix };
        self.form_token(kind, tok_start);
    }

    fn lex_dollar_ident(&mut self) {
        let tok_start = self.cur - 1;
        let mut is_all_digits = true;
        loop {
            if is_digit(self.at(self.cur)) {
                self.cur += 1;
                continue;
            } else if advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {
                is_all_digits = false;
                continue;
            }
            break;
        }
        if self.cur == tok_start + 1 || !is_all_digits {
            return self.form_token(Tok::Identifier, tok_start);
        }
        self.form_token(Tok::Dollarident, tok_start);
    }

    fn expected_digit(&mut self, tok_start: usize) {
        while advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {}
        self.form_token(Tok::Unknown, tok_start);
    }

    fn lex_hex_number(&mut self) {
        let tok_start = self.cur - 1;
        self.cur += 1;
        if !is_hex_digit(self.at(self.cur)) {
            self.diagnose(self.cur, "invalid digit in hex literal");
            return self.expected_digit(tok_start);
        }
        while is_hex_digit(self.at(self.cur)) || self.at(self.cur) == b'_' {
            self.cur += 1;
        }
        if !matches!(self.at(self.cur), b'.' | b'p' | b'P') {
            let tmp = self.cur;
            if advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {
                self.diagnose(tmp, "invalid digit in hex literal");
                return self.expected_digit(tok_start);
            }
            return self.form_token(Tok::IntegerLiteral, tok_start);
        }
        let mut ptr_on_dot = None;
        if self.at(self.cur) == b'.' {
            ptr_on_dot = Some(self.cur);
            self.cur += 1;
            if !is_hex_digit(self.at(self.cur)) {
                self.cur -= 1;
                return self.form_token(Tok::IntegerLiteral, tok_start);
            }
            while is_hex_digit(self.at(self.cur)) || self.at(self.cur) == b'_' {
                self.cur += 1;
            }
            if self.at(self.cur) != b'p' && self.at(self.cur) != b'P' {
                let dot = ptr_on_dot.unwrap_or(self.cur);
                if !is_digit(self.at(dot + 1)) {
                    self.cur = dot;
                    return self.form_token(Tok::IntegerLiteral, tok_start);
                }
                self.diagnose(self.cur, "hexadecimal floating point literal must end with an exponent");
                return self.form_token(Tok::Unknown, tok_start);
            }
        }
        self.cur += 1;
        let mut signed_exponent = false;
        if matches!(self.at(self.cur), b'+' | b'-') {
            self.cur += 1;
            signed_exponent = true;
        }
        if !is_digit(self.at(self.cur)) {
            if let Some(dot) = ptr_on_dot
                && !is_digit(self.at(dot + 1))
                && !signed_exponent
            {
                self.cur = dot;
                return self.form_token(Tok::IntegerLiteral, tok_start);
            }
            self.diagnose(self.cur, "expected a digit in floating point exponent");
            return self.expected_digit(tok_start);
        }
        while is_digit(self.at(self.cur)) || self.at(self.cur) == b'_' {
            self.cur += 1;
        }
        let tmp = self.cur;
        if advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {
            self.diagnose(tmp, "invalid digit in floating point exponent");
            return self.expected_digit(tok_start);
        }
        self.form_token(Tok::FloatingLiteral, tok_start);
    }

    fn lex_number(&mut self) {
        let tok_start = self.cur - 1;
        let first = self.src[tok_start];
        if first == b'0' && self.at(self.cur) == b'x' {
            return self.lex_hex_number();
        }
        if first == b'0' && (self.at(self.cur) == b'o' || self.at(self.cur) == b'b') {
            let octal = self.at(self.cur) == b'o';
            let valid = |c: u8| if octal { (b'0'..=b'7').contains(&c) } else { c == b'0' || c == b'1' };
            self.cur += 1;
            if !valid(self.at(self.cur)) {
                self.diagnose(self.cur, "invalid digit in integer literal");
                return self.expected_digit(tok_start);
            }
            while valid(self.at(self.cur)) || self.at(self.cur) == b'_' {
                self.cur += 1;
            }
            let tmp = self.cur;
            if advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {
                self.diagnose(tmp, "invalid digit in integer literal");
                return self.expected_digit(tok_start);
            }
            return self.form_token(Tok::IntegerLiteral, tok_start);
        }

        while is_digit(self.at(self.cur)) || self.at(self.cur) == b'_' {
            self.cur += 1;
        }

        if self.at(self.cur) == b'.' {
            if !is_digit(self.at(self.cur + 1)) || matches!(self.next.kind, Tok::Period | Tok::PeriodPrefix) {
                return self.form_token(Tok::IntegerLiteral, tok_start);
            }
        } else if self.at(self.cur) != b'e' && self.at(self.cur) != b'E' {
            let tmp = self.cur;
            if advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {
                self.diagnose(tmp, "invalid digit in integer literal");
                return self.expected_digit(tok_start);
            }
            return self.form_token(Tok::IntegerLiteral, tok_start);
        }

        if self.at(self.cur) == b'.' {
            self.cur += 1;
            while is_digit(self.at(self.cur)) || self.at(self.cur) == b'_' {
                self.cur += 1;
            }
        }

        if self.at(self.cur) == b'e' || self.at(self.cur) == b'E' {
            self.cur += 1;
            if matches!(self.at(self.cur), b'+' | b'-') {
                self.cur += 1;
            }
            if !is_digit(self.at(self.cur)) {
                self.diagnose(self.cur, "expected a digit in floating point exponent");
                return self.expected_digit(tok_start);
            }
            while is_digit(self.at(self.cur)) || self.at(self.cur) == b'_' {
                self.cur += 1;
            }
            let tmp = self.cur;
            if advance_if_valid_continuation_of_identifier(self.src, &mut self.cur) {
                self.diagnose(tmp, "invalid digit in floating point exponent");
                return self.expected_digit(tok_start);
            }
        }
        self.form_token(Tok::FloatingLiteral, tok_start);
    }

    fn lex_unicode_escape(&self, ptr: &mut usize) -> Option<u32> {
        *ptr += 1;
        let digit_start = *ptr;
        let mut num_digits = 0;
        while is_hex_digit(self.at(*ptr)) {
            *ptr += 1;
            num_digits += 1;
        }
        if self.at(*ptr) != b'}' {
            return None;
        }
        *ptr += 1;
        if !(1..=8).contains(&num_digits) {
            return None;
        }
        let text = std::str::from_utf8(&self.src[digit_start..digit_start + num_digits]).ok()?;
        u32::from_str_radix(text, 16).ok()
    }

    fn maybe_consume_newline_escape(&self, ptr: &mut usize, offset: usize) -> bool {
        let mut tmp = *ptr + offset;
        loop {
            let c = self.at(tmp);
            tmp += 1;
            match c {
                b' ' | b'\t' => continue,
                b'\r' => {
                    if self.at(tmp) == b'\n' {
                        tmp += 1;
                    }
                    *ptr = tmp;
                    return true;
                }
                b'\n' => {
                    *ptr = tmp;
                    return true;
                }
                _ => return false,
            }
        }
    }

    fn advance_if_custom_delimiter(&self, ptr: &mut usize) -> usize {
        let mut tmp = *ptr;
        let mut len = 1;
        while self.at(tmp) == b'#' {
            tmp += 1;
            len += 1;
        }
        if self.at(tmp) == b'"' {
            *ptr = tmp + 1;
            return len;
        }
        0
    }

    fn delimiter_matches(&mut self, custom_delimiter_len: usize, bytes: &mut usize, diagnose: bool) -> bool {
        if custom_delimiter_len == 0 {
            return true;
        }
        let mut tmp = *bytes;
        while self.at(tmp) == b'#' {
            tmp += 1;
        }
        if tmp - *bytes < custom_delimiter_len {
            return false;
        }
        *bytes += custom_delimiter_len;
        if diagnose && tmp > *bytes {
            self.diagnose(*bytes, "too many '#' characters in delimiter");
        }
        true
    }

    fn advance_if_multiline_delimiter(
        &mut self,
        custom_delimiter_len: usize,
        ptr: &mut usize,
        is_opening: bool,
    ) -> bool {
        let tmp = *ptr;
        if !(tmp >= 1 && self.at(tmp - 1) == b'"' && self.at(tmp) == b'"' && self.at(tmp + 1) == b'"') {
            return false;
        }
        let delim_end = tmp + 2;
        let mut tmp = delim_end - 1;
        if is_opening && custom_delimiter_len > 0 {
            let end = self.buffer_end();
            while tmp != end && self.at(tmp) != b'\r' && self.at(tmp) != b'\n' {
                if self.at(tmp) == b'"' {
                    tmp += 1;
                    if self.delimiter_matches(custom_delimiter_len, &mut tmp, false) {
                        return false;
                    }
                    continue;
                }
                tmp += 1;
            }
        }
        *ptr = delim_end;
        true
    }

    fn lex_character(
        &mut self,
        ptr: &mut usize,
        stop_quote: u8,
        emit_diagnostics: bool,
        is_multiline: bool,
        custom_delimiter_len: usize,
    ) -> Result<Option<u32>, ()> {
        let char_start = *ptr;
        let c = self.at(*ptr);
        *ptr += 1;
        match c {
            b'"' | b'\'' => {
                if c == stop_quote {
                    if stop_quote != b'"' {
                        return Ok(None);
                    }
                    if !is_multiline && custom_delimiter_len == 0 {
                        return Ok(None);
                    }
                    let mut tmp = *ptr;
                    if is_multiline && !self.advance_if_multiline_delimiter(custom_delimiter_len, &mut tmp, false) {
                        return Ok(Some(b'"' as u32));
                    }
                    if custom_delimiter_len > 0
                        && !self.delimiter_matches(custom_delimiter_len, &mut tmp, emit_diagnostics)
                    {
                        return Ok(Some(b'"' as u32));
                    }
                    *ptr = tmp;
                    return Ok(None);
                }
                return Ok(Some(c as u32));
            }
            0 => {
                if emit_diagnostics {
                    self.diagnose(char_start, "nul character embedded in middle of file");
                }
                return Ok(Some(0));
            }
            b'\n' | b'\r' => return Ok(Some(c as u32)),
            b'\\' => {
                if !self.delimiter_matches(custom_delimiter_len, ptr, emit_diagnostics) {
                    return Ok(Some(b'\\' as u32));
                }
            }
            _ => {
                if c < 0x80 {
                    if emit_diagnostics && !(0x20..0x7F).contains(&c) && !(is_multiline && c == b'\t') {
                        self.diagnose(char_start, "unprintable ASCII character found in source file");
                    }
                    return Ok(Some(c as u32));
                }
                *ptr -= 1;
                return match decode_utf8(self.src, *ptr) {
                    Some((value, n)) => {
                        *ptr += n;
                        Ok(Some(value))
                    }
                    None => {
                        *ptr += 1;
                        if emit_diagnostics {
                            self.diagnose(char_start, "invalid UTF-8 found in source file");
                        }
                        Err(())
                    }
                };
            }
        }

        let escape = self.at(*ptr);
        let value = match escape {
            b' ' | b'\t' | b'\n' | b'\r' => {
                if is_multiline && self.maybe_consume_newline_escape(ptr, 0) {
                    return Ok(Some(b'\n' as u32));
                }
                if emit_diagnostics {
                    self.diagnose(*ptr, "invalid escape sequence in literal");
                }
                return Err(());
            }
            b'0' => 0,
            b'n' => b'\n' as u32,
            b'r' => b'\r' as u32,
            b't' => b'\t' as u32,
            b'"' => b'"' as u32,
            b'\'' => b'\'' as u32,
            b'\\' => b'\\' as u32,
            b'u' => {
                *ptr += 1;
                if self.at(*ptr) != b'{' {
                    if emit_diagnostics {
                        self.diagnose(*ptr - 1, "expected hexadecimal code in braces after unicode escape");
                    }
                    return Err(());
                }
                let value = self.lex_unicode_escape(ptr);
                return match value {
                    Some(value) if char::from_u32(value).is_some() => Ok(Some(value)),
                    _ => {
                        if emit_diagnostics {
                            self.diagnose(char_start, "invalid unicode scalar");
                        }
                        Err(())
                    }
                };
            }
            _ => {
                if emit_diagnostics {
                    self.diagnose(*ptr, "invalid escape sequence in literal");
                }
                if escape.is_ascii_alphanumeric() {
                    *ptr += 1;
                }
                return Err(());
            }
        };
        *ptr += 1;
        Ok(Some(value))
    }

    pub(crate) fn skip_to_end_of_interpolated_expression(&mut self, mut ptr: usize, is_multiline: bool) -> usize {
        let end = self.buffer_end();
        let mut open_delimiters: Vec<u8> = Vec::new();
        let mut allow_newline: Vec<bool> = Vec::new();
        let mut custom_delimiter: Vec<usize> = Vec::new();
        let in_string_literal = |open: &Vec<u8>| -> bool { matches!(open.last(), Some(b'"') | Some(b'\'')) };
        let allows_newline = |allow: &Vec<bool>| -> bool { allow.last().copied().unwrap_or(is_multiline) };
        loop {
            let mut custom_delimiter_len = 0;
            if ptr >= end {
                return end;
            }
            let c = self.src[ptr];
            ptr += 1;
            match c {
                b'\n' | b'\r' => {
                    if allows_newline(&allow_newline) {
                        continue;
                    }
                    return ptr - 1;
                }
                0 => continue,
                b'#' | b'"' | b'\'' => {
                    if c == b'#' {
                        if in_string_literal(&open_delimiters) {
                            continue;
                        }
                        if let Some((tok_end, _)) = self.try_scan_regex_literal(ptr - 1, false) {
                            if !allows_newline(&allow_newline)
                                && self.src[ptr - 1..tok_end].iter().any(|&b| b == b'\n' || b == b'\r')
                            {
                                return ptr - 1;
                            }
                            ptr = tok_end;
                            continue;
                        }
                        custom_delimiter_len = self.advance_if_custom_delimiter(&mut ptr);
                        if custom_delimiter_len == 0 {
                            continue;
                        }
                    }
                    let quote = self.src[ptr - 1];
                    if !in_string_literal(&open_delimiters) {
                        open_delimiters.push(quote);
                        let multiline = self.advance_if_multiline_delimiter(custom_delimiter_len, &mut ptr, true);
                        allow_newline.push(multiline);
                        custom_delimiter.push(custom_delimiter_len);
                        continue;
                    }
                    if open_delimiters.last() != Some(&quote) {
                        continue;
                    }
                    if allows_newline(&allow_newline)
                        && !self.advance_if_multiline_delimiter(custom_delimiter_len, &mut ptr, false)
                    {
                        continue;
                    }
                    let delimiter = *custom_delimiter.last().unwrap_or(&0);
                    if !self.delimiter_matches(delimiter, &mut ptr, false) {
                        continue;
                    }
                    open_delimiters.pop();
                    allow_newline.pop();
                    custom_delimiter.pop();
                    continue;
                }
                b'\\' => {
                    let delimiter = *custom_delimiter.last().unwrap_or(&0);
                    if in_string_literal(&open_delimiters) && self.delimiter_matches(delimiter, &mut ptr, false) {
                        let next = self.at(ptr);
                        ptr += 1;
                        match next {
                            b'(' => open_delimiters.push(b'('),
                            b'\n' | b'\r' | 0 => ptr -= 1,
                            _ => {}
                        }
                    }
                    continue;
                }
                b'(' => {
                    if !in_string_literal(&open_delimiters) {
                        open_delimiters.push(b'(');
                    }
                    continue;
                }
                b')' => {
                    match open_delimiters.last() {
                        None => return ptr - 1,
                        Some(b'(') => {
                            open_delimiters.pop();
                        }
                        _ => {}
                    }
                    continue;
                }
                b'`' => {
                    if !in_string_literal(&open_delimiters) {
                        let mut scan = ptr;
                        while scan < end && !matches!(self.src[scan], b'`' | b'\n' | b'\r') {
                            scan += 1;
                        }
                        if scan < end && self.src[scan] == b'`' {
                            ptr = scan + 1;
                        }
                    }
                    continue;
                }
                b'/' => {
                    if in_string_literal(&open_delimiters) {
                        continue;
                    }
                    if self.at(ptr) == b'*' {
                        let comment_start = ptr - 1;
                        let is_multiline_comment = self.skip_to_end_of_slash_star_comment(&mut ptr, false);
                        if is_multiline_comment && !allows_newline(&allow_newline) {
                            return comment_start;
                        }
                    } else if self.at(ptr) == b'/' {
                        if !allows_newline(&allow_newline) {
                            return ptr - 1;
                        }
                        if self.advance_to_end_of_line(&mut ptr) {
                            ptr += 1;
                        }
                    }
                    continue;
                }
                _ => continue,
            }
        }
    }

    fn lex_string_literal(&mut self, custom_delimiter_len: usize) {
        let quote_char = self.src[self.cur - 1];
        let tok_start = self.cur - 1 - custom_delimiter_len;
        let mut cur = self.cur;
        let is_multiline = self.advance_if_multiline_delimiter(custom_delimiter_len, &mut cur, true);
        if is_multiline && self.at(cur) != b'\n' && self.at(cur) != b'\r' {
            self.diagnose(cur, "multi-line string literal content must begin on a new line");
        }
        let end = self.buffer_end();
        let mut was_erroneous = false;
        let mut interpolations = Vec::new();
        loop {
            cur = end_of_plain_text(self.src, cur);
            let mut tmp = cur + 1;
            if self.at(cur) == b'\\'
                && self.delimiter_matches(custom_delimiter_len, &mut tmp, false)
                && self.at(tmp) == b'('
            {
                let interpolation_start = cur;
                tmp += 1;
                cur = self.skip_to_end_of_interpolated_expression(tmp, is_multiline);
                if self.at(cur) == b')' && cur < end {
                    cur += 1;
                    if is_multiline {
                        interpolations.push((interpolation_start, cur));
                    }
                    continue;
                }
                if (self.at(cur) == b'\r' || self.at(cur) == b'\n') && is_multiline {
                    self.diagnose(tmp - 1, "cannot find ')' to match opening '(' in string interpolation");
                    was_erroneous = true;
                    continue;
                }
                self.diagnose(tok_start, "unterminated string literal");
                self.cur = cur;
                return self.form_token(Tok::Unknown, tok_start);
            }

            if ((self.at(cur) == b'\r' || self.at(cur) == b'\n') && !is_multiline) || cur >= end {
                self.diagnose(tok_start, "unterminated string literal");
                self.cur = cur;
                return self.form_token(Tok::Unknown, tok_start);
            }

            let c = self.src[cur];
            if (0x20..0x7F).contains(&c) && c != b'"' && c != b'\\' && c != b'\'' {
                cur += 1;
                continue;
            }

            match self.lex_character(&mut cur, quote_char, true, is_multiline, custom_delimiter_len) {
                Ok(None) => break,
                Ok(Some(_)) => {}
                Err(()) => was_erroneous = true,
            }
        }
        self.cur = cur;
        if quote_char == b'\'' {
            self.diagnose(tok_start, "single-quoted string literal found, use '\"'");
        }
        if was_erroneous {
            return self.form_token(Tok::Unknown, tok_start);
        }
        self.form_string_literal_token(tok_start, is_multiline, custom_delimiter_len, &interpolations);
    }

    fn find_end_of_curly_quote_string_literal(&mut self, mut body: usize) -> Option<usize> {
        let end = self.buffer_end();
        loop {
            if self.at(body) == b'\\' && self.at(body + 1) == b'(' {
                return None;
            }
            if self.at(body) == b'\r' || self.at(body) == b'\n' || body >= end {
                return None;
            }
            match self.lex_character(&mut body, 0, false, false, 0) {
                Err(()) => return None,
                Ok(Some(c)) if c == b'"' as u32 || c == 0x201D => return Some(body),
                _ => {}
            }
        }
    }

    fn try_scan_regex_literal(&self, tok_start: usize, must_be_regex: bool) -> Option<(usize, bool)> {
        let is_forward_slash = self.at(tok_start) == b'/';
        let mut ptr = tok_start;
        let mut pounds = 0;
        while self.at(ptr) == b'#' {
            ptr += 1;
            pounds += 1;
        }
        if self.at(ptr) != b'/' {
            return None;
        }
        ptr += 1;
        if is_forward_slash && (self.at(ptr) == b' ' || self.at(ptr) == b'\t') && !must_be_regex {
            return None;
        }
        let multiline = pounds > 0 && {
            let mut ws = ptr;
            while matches!(self.at(ws), b' ' | b'\t') {
                ws += 1;
            }
            matches!(self.at(ws), b'\n' | b'\r')
        };
        let end = self.buffer_end();
        let mut erroneous = false;
        let mut trailing_unescaped_whitespace = false;
        let tok_end;
        loop {
            if ptr >= end {
                if !must_be_regex {
                    return None;
                }
                erroneous = true;
                tok_end = ptr;
                break;
            }
            let c = self.src[ptr];
            if (c == b'\n' || c == b'\r') && !multiline {
                if !must_be_regex {
                    return None;
                }
                erroneous = true;
                tok_end = ptr;
                break;
            }
            if c == b'/' && (0..pounds).all(|k| self.at(ptr + 1 + k) == b'#') {
                tok_end = ptr + 1 + pounds;
                break;
            }
            trailing_unescaped_whitespace = matches!(c, b' ' | b'\t');
            ptr += 1;
            if c == b'\\' && ptr < end && (multiline || !matches!(self.src[ptr], b'\n' | b'\r')) {
                ptr += 1;
            }
        }
        if is_forward_slash && !erroneous {
            if self.at(tok_end - 1) == b'/' && (self.at(tok_end) == b'*' || self.at(tok_end) == b'/') && !must_be_regex
            {
                return None;
            }
            if trailing_unescaped_whitespace && !must_be_regex {
                return None;
            }
            if !must_be_regex {
                let mut char_class_depth = 0u32;
                let mut group_depth = 0u32;
                let mut cursor = tok_start + 1;
                while cursor < tok_end - 1 {
                    match self.src[cursor] {
                        b'\\' => cursor += 1,
                        b'(' if char_class_depth == 0 => group_depth += 1,
                        b')' if char_class_depth == 0 => {
                            if group_depth == 0 {
                                return None;
                            }
                            group_depth -= 1;
                        }
                        b'[' => char_class_depth += 1,
                        b']' if char_class_depth != 0 => char_class_depth -= 1,
                        _ => {}
                    }
                    cursor += 1;
                }
            }
        }
        Some((tok_end, erroneous))
    }

    fn try_lex_regex_literal(&mut self, tok_start: usize) -> bool {
        let is_forward_slash = self.at(tok_start) == b'/';
        let mut must_be_regex = true;
        if is_forward_slash {
            match self.forward_slash_regex_mode {
                ForwardSlashRegexMode::None => return false,
                ForwardSlashRegexMode::Tentative => must_be_regex = false,
                ForwardSlashRegexMode::Always => {}
            }
        }
        let Some((end, erroneous)) = self.try_scan_regex_literal(tok_start, must_be_regex) else {
            return false;
        };
        self.cur = end;
        if erroneous {
            self.diagnose(tok_start, "unterminated regex literal");
            self.form_token(Tok::Unknown, tok_start);
            return true;
        }
        self.form_token(Tok::RegexLiteral, tok_start);
        true
    }

    fn lex_escaped_identifier(&mut self) {
        let quote = self.cur - 1;
        let identifier_start = self.cur;
        while advance_if_valid_escaped_identifier(self.src, &mut self.cur) {}
        let id = &self.src[identifier_start..self.cur];
        if self.at(self.cur) == b'`'
            && self.cur < self.buffer_end()
            && !is_operator(id)
            && !is_escaped_identifier_entirely_whitespace(id)
        {
            self.cur += 1;
            self.form_escaped_identifier_token(quote);
            return;
        }
        self.cur = identifier_start;
        self.form_token(Tok::Backtick, quote);
    }

    fn find_conflict_end(&self, ptr: usize, perforce: bool) -> Option<usize> {
        let terminator: &[u8] = if perforce { b"<<<<\n" } else { b">>>>>>> " };
        let term_len = terminator.len();
        let mut rest = (ptr + term_len).min(self.src.len());
        while let Some(offset) = find_bytes(&self.src[rest..], terminator) {
            let at = rest + offset;
            if at > 0 && matches!(self.src[at - 1], b'\r' | b'\n') {
                return Some(at);
            }
            rest = at + term_len;
        }
        None
    }

    fn try_lex_conflict_marker(&mut self, eat_newline: bool) -> bool {
        let ptr = self.cur - 1;
        if ptr != self.content_start && self.src[ptr - 1] != b'\n' && self.src[ptr - 1] != b'\r' {
            return false;
        }
        let rest = &self.src[ptr..];
        if !rest.starts_with(b"<<<<<<< ") && !rest.starts_with(b">>>> ") {
            return false;
        }
        let perforce = self.src[ptr] != b'<';
        if let Some(end) = self.find_conflict_end(ptr, perforce) {
            self.diagnose(self.cur, "source control conflict marker in source file");
            self.cur = end;
            if self.cur != self.buffer_end() {
                self.skip_to_end_of_line(eat_newline);
            }
            return true;
        }
        false
    }

    fn lex_unknown(&mut self, emit_diagnostics: bool) -> bool {
        let mut tmp = self.cur - 1;
        if advance_if_valid_continuation_of_identifier(self.src, &mut tmp) {
            if emit_diagnostics {
                self.diagnose(self.cur - 1, "an identifier cannot begin with this character");
            }
            while advance_if_valid_continuation_of_identifier(self.src, &mut tmp) {}
            self.cur = tmp;
            return true;
        }
        let start = self.cur - 1;
        match decode_utf8(self.src, start) {
            None => {
                self.diagnose(start, "invalid UTF-8 found in source file");
                self.cur = start + 1;
                false
            }
            Some((0xA0, n)) => {
                let mut tmp = start + n;
                while self.at(tmp) == 0xC2 && self.at(tmp + 1) == 0xA0 {
                    tmp += 2;
                }
                self.diagnose(start, "non-breaking space (U+00A0) used instead of regular space");
                self.cur = tmp;
                false
            }
            Some((0x201D, n)) => {
                if emit_diagnostics {
                    self.diagnose(start, "unicode curly quote found, replace with '\"'");
                }
                self.cur = start + n;
                true
            }
            Some((0x201C, n)) => {
                let mut tmp = start + n;
                if let Some(end) = self.find_end_of_curly_quote_string_literal(tmp) {
                    tmp = end;
                }
                if emit_diagnostics {
                    self.diagnose(start, "unicode curly quote found, replace with '\"'");
                }
                self.cur = tmp;
                true
            }
            Some((_, n)) => {
                self.diagnose(start, "invalid character in source file");
                self.cur = start + n;
                false
            }
        }
    }

    fn try_lex_editor_placeholder(&mut self) {
        let tok_start = self.cur - 1;
        let end = self.buffer_end();
        let mut ptr = self.cur + 1;
        while ptr + 1 < end {
            if self.src[ptr] == b'\n' {
                break;
            }
            if self.src[ptr] == b'<' && self.src[ptr + 1] == b'#' {
                break;
            }
            if self.src[ptr] == b'#' && self.src[ptr + 1] == b'>' {
                self.diagnose(tok_start, "editor placeholder in source file");
                self.cur = ptr + 2;
                self.form_token(Tok::Identifier, tok_start);
                return;
            }
            ptr += 1;
        }
        self.lex_operator_identifier();
    }

    fn lex_impl(&mut self) {
        self.lexed += 1;
        if self.cur == 0 {
            self.cur = self.content_start;
            self.next.at_start_of_line = true;
        } else {
            self.next.at_start_of_line = false;
        }

        self.lex_trivia();

        let tok_start = self.cur;
        if self.cur >= self.buffer_end() {
            self.cur = self.buffer_end();
            return self.form_token(Tok::Eof, tok_start);
        }
        let c = self.src[self.cur];
        self.cur += 1;
        match c {
            b'@' => self.form_token(Tok::AtSign, tok_start),
            b'{' => self.form_token(Tok::LBrace, tok_start),
            b'[' => self.form_token(Tok::LSquare, tok_start),
            b'(' => self.form_token(Tok::LParen, tok_start),
            b'}' => self.form_token(Tok::RBrace, tok_start),
            b']' => self.form_token(Tok::RSquare, tok_start),
            b')' => self.form_token(Tok::RParen, tok_start),
            b',' => self.form_token(Tok::Comma, tok_start),
            b';' => self.form_token(Tok::Semi, tok_start),
            b'\\' => self.form_token(Tok::Backslash, tok_start),
            b':' => {
                if self.at(self.cur) == b':' {
                    self.cur += 1;
                    return self.form_token(Tok::ColonColon, tok_start);
                }
                self.form_token(Tok::Colon, tok_start);
            }
            b'#' => {
                let mut ptr = self.cur;
                let custom_delimiter_len = self.advance_if_custom_delimiter(&mut ptr);
                if custom_delimiter_len > 0 {
                    self.cur = ptr;
                    return self.lex_string_literal(custom_delimiter_len);
                }
                if self.try_lex_regex_literal(tok_start) {
                    return;
                }
                self.lex_hash();
            }
            b'/' => {
                if self.at(self.cur) == b'/' {
                    self.skip_to_end_of_line(false);
                    return self.form_token(Tok::Comment, tok_start);
                }
                if self.at(self.cur) == b'*' {
                    self.skip_slash_star_comment();
                    return self.form_token(Tok::Comment, tok_start);
                }
                if self.try_lex_regex_literal(tok_start) {
                    return;
                }
                self.lex_operator_identifier();
            }
            b'%' => self.lex_operator_identifier(),
            b'!' => {
                if self.is_left_bound(tok_start) {
                    return self.form_token(Tok::ExclaimPostfix, tok_start);
                }
                self.lex_operator_identifier();
            }
            b'?' => {
                if self.is_left_bound(tok_start) {
                    return self.form_token(Tok::QuestionPostfix, tok_start);
                }
                self.lex_operator_identifier();
            }
            b'<' => {
                if self.at(self.cur) == b'#' {
                    return self.try_lex_editor_placeholder();
                }
                self.lex_operator_identifier();
            }
            b'>' | b'=' | b'-' | b'+' | b'*' | b'&' | b'|' | b'^' | b'~' | b'.' => self.lex_operator_identifier(),
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => self.lex_identifier(tok_start),
            b'$' => self.lex_dollar_ident(),
            b'0'..=b'9' => self.lex_number(),
            b'\'' | b'"' => self.lex_string_literal(0),
            b'`' => self.lex_escaped_identifier(),
            0xFF | 0xFE => {
                self.diagnose(tok_start, "input files must be encoded as UTF-8 instead of UTF-16");
                self.cur = self.buffer_end();
                self.form_token(Tok::Unknown, tok_start);
            }
            _ => {
                let mut tmp = tok_start;
                if advance_if_valid_start_of_identifier(self.src, &mut tmp) {
                    self.cur = tmp;
                    return self.lex_identifier(tok_start);
                }
                let mut tmp = self.cur - 1;
                if advance_if_valid_start_of_operator(self.src, &mut tmp) {
                    return self.lex_operator_identifier();
                }
                let should_tokenize = self.lex_unknown(true);
                debug_assert!(should_tokenize);
                self.form_token(Tok::Unknown, tok_start);
            }
        }
    }

    fn lex_trivia(&mut self) {
        self.comment_start = None;
        let end = self.buffer_end();
        loop {
            let trivia_start = self.cur;
            if self.cur >= end {
                return;
            }
            let c = self.src[self.cur];
            self.cur += 1;
            match c {
                b'\n' => {
                    self.next.at_start_of_line = true;
                    continue;
                }
                b'\r' => {
                    self.next.at_start_of_line = true;
                    if self.at(self.cur) == b'\n' {
                        self.cur += 1;
                    }
                    continue;
                }
                b' ' => {
                    self.cur = end_of_spaces(self.src, self.cur);
                    continue;
                }
                b'\t' | 0x0B | 0x0C => continue,
                b'/' => {
                    if self.keep_comments {
                    } else if self.at(self.cur) == b'/' {
                        if self.comment_start.is_none() {
                            self.comment_start = Some(self.cur - 1);
                        }
                        self.skip_to_end_of_line(false);
                        self.comments.push((trivia_start as u32, self.cur as u32));
                        continue;
                    } else if self.at(self.cur) == b'*' {
                        if self.comment_start.is_none() {
                            self.comment_start = Some(self.cur - 1);
                        }
                        self.skip_slash_star_comment();
                        self.comments.push((trivia_start as u32, self.cur as u32));
                        continue;
                    }
                }
                b'#' => {
                    if trivia_start == self.content_start && self.at(self.cur) == b'!' {
                        self.cur -= 1;
                        self.skip_to_end_of_line(false);
                        continue;
                    }
                }
                b'<' | b'>' => {
                    if self.try_lex_conflict_marker(false) {
                        continue;
                    }
                }
                0 => {
                    self.diagnose(self.cur - 1, "nul character embedded in middle of file");
                    continue;
                }
                b'@'
                | b'{'
                | b'['
                | b'('
                | b'}'
                | b']'
                | b')'
                | b','
                | b';'
                | b':'
                | b'\\'
                | b'$'
                | b'0'..=b'9'
                | b'"'
                | b'\''
                | b'`'
                | b'A'..=b'Z'
                | b'a'..=b'z'
                | b'_'
                | b'%'
                | b'!'
                | b'?'
                | b'='
                | b'-'
                | b'+'
                | b'*'
                | b'&'
                | b'|'
                | b'^'
                | b'~'
                | b'.'
                | 0xFF
                | 0xFE => {}
                _ => {
                    let mut tmp = self.cur - 1;
                    if advance_if_valid_start_of_identifier(self.src, &mut tmp) {
                        self.cur -= 1;
                        return;
                    }
                    let mut tmp = self.cur - 1;
                    if advance_if_valid_start_of_operator(self.src, &mut tmp) {
                        self.cur -= 1;
                        return;
                    }
                    let saved = self.cur;
                    let should_tokenize = self.lex_unknown(false);
                    if should_tokenize {
                        self.cur = saved - 1;
                        return;
                    }
                    continue;
                }
            }
            self.cur -= 1;
            return;
        }
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::{Lexer, Tok, end_of_plain_text, end_of_spaces, find_bytes};

    fn each_byte_at_each_place(filler: &[u8], mut check: impl FnMut(&[u8])) {
        for length in 0..20 {
            for place in 0..length {
                for byte in 0..=u8::MAX {
                    for other in 0..length {
                        let mut text: Vec<u8> = filler.iter().copied().cycle().take(length).collect();
                        text[place] = byte;
                        text[other] = if other > place { byte.wrapping_add(1) } else { text[other] };
                        check(&text);
                    }
                }
            }
        }
    }

    #[test]
    fn end_of_spaces_WithAnyByteAtAnyPlace_StopsAtTheFirstOther() {
        each_byte_at_each_place(b" ", |text| {
            let wanted = text.iter().position(|&byte| byte != b' ').unwrap_or(text.len());
            assert_eq!(end_of_spaces(text, 0), wanted, "{text:?}");
        });
    }

    #[test]
    fn end_of_plain_text_WithAnyByteAtAnyPlace_NeverPassesASpecialByte() {
        each_byte_at_each_place(b"a Z~", |text| {
            let plain = |byte: u8| (0x20..0x7F).contains(&byte) && !matches!(byte, b'"' | b'\\' | b'\'');
            let first = text.iter().position(|&byte| !plain(byte));
            let wanted = first.unwrap_or(text.len());
            let wanted = if wanted < text.len() / 8 * 8 { wanted } else { text.len() / 8 * 8 };
            assert_eq!(end_of_plain_text(text, 0), wanted, "{text:?}");
        });
    }

    #[test]
    fn undefined_ascii_controls_are_diagnosed_and_skipped() {
        let mut lexer = Lexer::new_at(b"\x01left\x1Fright\x7F", 0, false);

        let left = lexer.lex();
        let right = lexer.lex();
        assert_eq!((left.kind, left.start, left.end), (Tok::Identifier, 1, 5));
        assert_eq!((right.kind, right.start, right.end), (Tok::Identifier, 6, 11));
        assert_eq!(lexer.lex().kind, Tok::Eof);
        assert_eq!(lexer.diagnostics, [0, 5, 11].map(|offset| (offset, "invalid character in source file")));
    }

    #[test]
    fn single_line_regex_cannot_escape_a_line_break() {
        for newline in [b"\n".as_slice(), b"\r", b"\r\n"] {
            let src = [b"/foo\\".as_slice(), newline, b"bar/"].concat();
            let lexer = Lexer::new_at(&src, 0, false);
            assert_eq!(lexer.try_scan_regex_literal(0, false), None);
            assert_eq!(lexer.try_scan_regex_literal(0, true), Some((5, true)));

            let src = [b"#/foo\\".as_slice(), newline, b"bar/#"].concat();
            let mut lexer = Lexer::new_at(&src, 0, false);
            let regex = lexer.lex();
            assert_eq!((regex.kind, regex.end), (Tok::Unknown, 6));
            assert_eq!(lexer.diagnostics, [(0, "unterminated regex literal")]);
            assert!(lexer.lex().at_start_of_line);
        }
    }

    #[test]
    fn tentative_regex_requires_odd_backslashes_before_trailing_whitespace() {
        for (src, accepted) in
            [(br"/foo\ /".as_slice(), true), (br"/foo\\ /", false), (br"/foo\\\ /", true), (b"/foo\\\\\t/", false)]
        {
            let lexer = Lexer::new_at(src, 0, false);
            assert_eq!(lexer.try_scan_regex_literal(0, false), accepted.then_some((src.len(), false)), "{src:?}");
        }
    }

    #[test]
    fn multiline_string_checks_indentation_of_text_around_interpolation() {
        for newline in [b"\n".as_slice(), b"\r", b"\r\n"] {
            let lines = [b"\"\"\"".as_slice(), b"    \\(", b"1", b")", b"    text", b"    \"\"\""];
            let src = lines.join(newline);
            let mut lexer = Lexer::new_at(&src, 0, false);
            assert_eq!(lexer.lex().kind, Tok::StringLiteral);
            assert!(lexer.diagnostics.is_empty(), "{newline:?}: {:?}", lexer.diagnostics);

            let mut invalid = lines;
            invalid[4] = b"  text";
            let src = invalid.join(newline);
            let text_start = find_bytes(&src, b"text").unwrap();
            let lexer = Lexer::new_at(&src, 0, false);
            assert_eq!(
                lexer.diagnostics,
                [(text_start, "insufficient indentation of line in multi-line string literal")]
            );
        }
    }

    #[test]
    fn perforce_conflict_marker_accepts_terminator_after_inline_match() {
        let src = b">>>> HEAD\ninside <<<<\n<<<<\nlet x = 1\n";
        let mut lexer = Lexer::new_at(src, 0, false);

        assert_eq!(lexer.lex().kind, Tok::KwLet);
        assert_eq!(lexer.diagnostics, [(1, "source control conflict marker in source file")]);
    }
}
