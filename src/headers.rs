use crate::preprocess::{Branches, Context, Truth, continued_line};
use crate::sdk::position_of;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Imported {
    Class,
    Protocol,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub(crate) protocol: bool,
    pub(crate) imported: Imported,
    pub(crate) initializers: Option<u8>,
    pub(crate) name: String,
    pub(crate) parents: Vec<String>,
    pub(crate) members: Vec<String>,
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn position_from<const N: usize>(bytes: &[u8], from: usize, needles: [u8; N]) -> Option<usize> {
    position_of(bytes.get(from..)?, needles).map(|found| from + found)
}

fn find(haystack: &[u8], needle: &[u8], pivot: usize) -> Option<usize> {
    let mut from = pivot;
    while let Some(found) = position_from(haystack, from, [needle[pivot]]) {
        if haystack.get(found - pivot..found - pivot + needle.len()) == Some(needle) {
            return Some(found - pivot);
        }
        from = found + 1;
    }
    None
}

fn line_end(bytes: &[u8], from: usize) -> usize {
    position_from(bytes, from, *b"\n").unwrap_or(bytes.len())
}

fn directive_end(bytes: &[u8], from: usize) -> usize {
    let mut end = line_end(bytes, from);
    while end < bytes.len() && continued_line(&bytes[from..end]).is_some() {
        end = line_end(bytes, end + 1);
    }
    end
}

fn comment_end(bytes: &[u8], from: usize) -> usize {
    let mut at = from;
    while let Some(star) = position_from(bytes, at, *b"*") {
        if star + 1 >= bytes.len() {
            break;
        }
        if bytes[star + 1] == b'/' {
            return star + 2;
        }
        at = star + 1;
    }
    bytes.len()
}

fn string_end(bytes: &[u8], from: usize) -> usize {
    let mut at = from;
    while let Some(found) = position_from(bytes, at, *b"\"\n\\") {
        if bytes[found] != b'\\' {
            return found;
        }
        at = found + 2;
    }
    at.max(bytes.len())
}

fn imported_framework(rest: &[u8], into: &mut Vec<String>) {
    let rest = &rest[rest.iter().position(|&byte| byte != b' ' && byte != b'\t').unwrap_or(rest.len())..];
    let Some(rest) = rest.strip_prefix(b"<") else { return };
    let Some(slash) = rest.iter().position(|&byte| byte == b'/' || byte == b'>' || byte == b'\n') else { return };
    if rest[slash] == b'/'
        && let Ok(name) = std::str::from_utf8(&rest[..slash])
        && !into.iter().any(|known| known == name)
    {
        into.push(name.to_string());
    }
}

fn has_import(mut bytes: &[u8]) -> bool {
    while let Some(at) = position_of(bytes, *b"#") {
        let (keyword, _) = crate::preprocess::directive_parts(&bytes[at..]);
        if matches!(keyword, b"import" | b"include") {
            return true;
        }
        bytes = &bytes[at + 1..];
    }
    false
}

pub(crate) fn clean_into(bytes: &[u8], out: &mut Vec<u8>, context: &Context<'_>, file: &mut crate::cdecl::File) {
    clean(bytes, out, true, Some(context), &mut Vec::new(), Some(file));
}

fn clean(
    bytes: &[u8],
    out: &mut Vec<u8>,
    keep: bool,
    context: Option<&Context<'_>>,
    imports: &mut Vec<String>,
    mut found: Option<&mut crate::cdecl::File>,
) {
    out.clear();
    if keep {
        out.reserve(bytes.len());
    }
    let mut branches = Branches::default();
    let mut active = true;
    let mut copying = keep;
    let mut at = 0;
    let mut start = 0;
    let mut line_start = true;
    while at < bytes.len() {
        if !line_start {
            match position_from(bytes, at, *b"\n/\"") {
                Some(found) => at = found,
                None => break,
            }
        }
        let byte = bytes[at];
        let next = bytes.get(at + 1).copied();
        let end = if line_start && byte == b'#' {
            let end = directive_end(bytes, at);
            let (keyword, rest) = crate::preprocess::directive_parts(&bytes[at..end]);
            if copying {
                out.extend_from_slice(&bytes[start..at]);
            }
            match context {
                Some(context) if branches.directive(keyword, rest, context) => {
                    active = branches.state() != Truth::No;
                    copying = keep && active;
                }
                _ if active => {
                    if matches!(keyword, b"import" | b"include") {
                        imported_framework(rest, imports);
                    }
                    if let Some(file) = found.as_deref_mut() {
                        file.directive(keyword, rest);
                    }
                }
                _ => {}
            }
            at = end;
            start = at;
            continue;
        } else if byte == b'/' && next == Some(b'/') {
            Some((line_end(bytes, at), false))
        } else if byte == b'/' && next == Some(b'*') {
            Some((comment_end(bytes, at + 2), true))
        } else {
            None
        };
        if let Some((end, blank)) = end {
            if copying {
                out.extend_from_slice(&bytes[start..at]);
                if blank {
                    out.push(b' ');
                }
            }
            at = end;
            start = at;
            continue;
        }
        if byte == b'"' {
            if copying {
                out.extend_from_slice(&bytes[start..=at]);
            }
            let end = string_end(bytes, at + 1);
            start = end.min(bytes.len());
            at = end + 1;
            line_start = false;
            continue;
        }
        if byte == b'\n' {
            line_start = true;
        } else if !byte.is_ascii_whitespace() {
            line_start = false;
        }
        at += 1;
    }
    if copying {
        out.extend_from_slice(&bytes[start.min(bytes.len())..]);
    }
}

struct Cursor<'a> {
    text: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn blank(&mut self) {
        while self.at < self.text.len() && self.text[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn word(&mut self) -> &'a str {
        self.blank();
        let start = self.at;
        while self.at < self.text.len() && is_word(self.text[self.at]) {
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at]).unwrap_or("")
    }

    fn peek(&mut self) -> u8 {
        self.blank();
        self.text.get(self.at).copied().unwrap_or(0)
    }

    fn balanced(&mut self, open: u8, close: u8) -> &'a str {
        let start = self.at + 1;
        let mut depth = 0usize;
        while self.at < self.text.len() {
            let byte = self.text[self.at];
            if byte == open {
                depth += 1;
            } else if byte == close {
                depth -= 1;
                if depth == 0 {
                    self.at += 1;
                    return std::str::from_utf8(&self.text[start..self.at - 1]).unwrap_or("");
                }
            }
            self.at += 1;
        }
        ""
    }

    fn until(&mut self, stop: u8) -> &'a str {
        let start = self.at;
        let mut depth = 0usize;
        while self.at < self.text.len() {
            match self.text[self.at] {
                b'(' | b'[' | b'{' | b'<' => depth += 1,
                b')' | b']' | b'}' | b'>' => depth = depth.saturating_sub(1),
                byte if byte == stop && depth == 0 => break,
                _ => {}
            }
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at]).unwrap_or("")
    }
}

fn names_in(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty() && !entry.contains('*'))
        .filter_map(|entry| {
            let name = entry.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?;
            (!name.is_empty()).then(|| name.to_string())
        })
        .collect()
}

fn swift_name(text: &str) -> Option<String> {
    named(text, "SWIFT_NAME")
}

fn named(text: &str, marker: &str) -> Option<String> {
    let after = text.split(marker).nth(1)?;
    let inner = after.trim_start().strip_prefix('(')?;
    let name = inner.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).next()?;
    let name = name.rsplit('.').next()?;
    (!name.is_empty()).then(|| name.to_string())
}

fn lowered(name: &str) -> String {
    let bytes = name.as_bytes();
    let run = bytes.iter().take_while(|byte| byte.is_ascii_uppercase()).count();
    let keep = if run > 1 && bytes.get(run).is_some_and(u8::is_ascii_lowercase) { run - 1 } else { run };
    if keep == 0 {
        return name.to_string();
    }
    format!("{}{}", name[..keep].to_ascii_lowercase(), &name[keep..])
}

const COMPLETION_SUFFIXES: [&str; 6] =
    ["WithCompletionHandler", "WithCompletion", "WithCompletionBlock", "WithBlock", "WithReplyTo", "WithReply"];

const COMPLETION_NAMES: [&str; 10] = [
    "completionHandler",
    "withCompletionHandler",
    "completion",
    "withCompletion",
    "completionBlock",
    "withCompletionBlock",
    "reply",
    "withReply",
    "replyTo",
    "withReplyTo",
];

const NULLABILITY: [&str; 6] = ["_Nullable", "_Nonnull", "_Null_unspecified", "__nullable", "__nonnull", "nullable"];

struct Parameter<'a> {
    label: &'a str,
    written: &'a str,
    name: &'a str,
}

fn parameters(whole: &str) -> Vec<Parameter<'_>> {
    let mut cursor = Cursor { text: whole.as_bytes(), at: 0 };
    let mut found = Vec::new();
    while cursor.at < cursor.text.len() {
        match cursor.text[cursor.at] {
            b'(' => {
                cursor.balanced(b'(', b')');
            }
            byte if is_word(byte) => {
                let label = cursor.word();
                if cursor.text.get(cursor.at) != Some(&b':') {
                    continue;
                }
                cursor.at += 1;
                let written = if cursor.peek() == b'(' { cursor.balanced(b'(', b')') } else { "" };
                let name = cursor.word();
                found.push(Parameter { label, written, name });
            }
            _ => cursor.at += 1,
        }
    }
    found
}

fn void_block_name(written: &str) -> Option<&str> {
    let (result, rest) = written.split_once("(^")?;
    if result.split_whitespace().last() != Some("void") {
        return None;
    }
    rest.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .find(|word| !word.is_empty() && !NULLABILITY.contains(word))
}

#[derive(Clone, Default)]
struct Typedefs {
    blocks: Vec<String>,
    aliases: Vec<(u64, u64)>,
}

impl Typedefs {
    fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.aliases.is_empty()
    }

    fn append(&mut self, other: Self) {
        self.blocks.extend(other.blocks);
        self.aliases.extend(other.aliases);
    }

    fn collect(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some(at) = find(rest, b"typedef", 1) {
            rest = &rest[at + b"typedef".len()..];
            let end = position_of(rest, *b";").unwrap_or(rest.len());
            let statement = String::from_utf8_lossy(&rest[..end]);
            if let Some(name) = void_block_name(&statement) {
                self.blocks.push(name.to_string());
                continue;
            }
            let mut words = statement.split_whitespace().filter(|word| *word != "const" && !NULLABILITY.contains(word));
            if let (Some(target), Some(name), None) = (words.next(), words.next(), words.next())
                && target.bytes().all(is_word)
                && name.bytes().all(is_word)
            {
                self.aliases.push((crate::module::name_key(name), crate::module::name_key(target)));
            }
        }
    }

    fn block_keys(self) -> HashSet<u64> {
        let mut keys: HashSet<u64> = self.blocks.iter().map(|name| crate::module::name_key(name)).collect();
        let mut pending = self.aliases;
        loop {
            let before = pending.len();
            pending.retain(|&(name, target)| !(keys.contains(&target) && keys.insert(name)));
            if pending.len() == before {
                return keys;
            }
        }
    }
}

enum Handler<'a> {
    Inline,
    Alias(&'a str),
}

fn void_block(written: &str) -> Option<Handler<'_>> {
    let mut words = written.split_whitespace().filter(|word| !NULLABILITY.contains(word));
    match (words.next(), words.next()) {
        (Some(alias), None) if alias.bytes().all(is_word) => Some(Handler::Alias(alias)),
        _ => written
            .split_once("(^")
            .is_some_and(|(result, _)| result.split_whitespace().last() == Some("void"))
            .then_some(Handler::Inline),
    }
}

fn returns_void(whole: &str) -> bool {
    let mut cursor = Cursor { text: whole.as_bytes(), at: 1 };
    cursor.peek() == b'(' && cursor.balanced(b'(', b')').trim() == "void"
}

fn async_index(whole: &str) -> Option<usize> {
    [("NS_SWIFT_ASYNC", false), ("swift_async", true)].iter().find_map(|&(marker, attribute)| {
        whole.match_indices(marker).find_map(|(at, _)| {
            let before = whole[..at].bytes().next_back();
            let inner = whole[at + marker.len()..].trim_start().strip_prefix('(')?;
            let mut arguments = inner.split(')').next()?.split(',').map(str::trim);
            if before.is_some_and(is_word) || (attribute && arguments.next() != Some("not_swift_private")) {
                return None;
            }
            arguments.next()?.parse::<usize>().ok().filter(|&index| index > 0)
        })
    })
}

fn async_is_private(whole: &str) -> bool {
    whole.match_indices("swift_async").any(|(at, _)| {
        let inner = whole[at + "swift_async".len()..].trim_start().strip_prefix('(');
        inner
            .and_then(|inner| inner.split(')').next())
            .and_then(|arguments| arguments.split(',').next())
            .is_some_and(|kind| kind.trim() == "swift_private")
    })
}

const PREPOSITIONS: [&str; 30] = [
    "Above",
    "After",
    "Along",
    "Alongside",
    "As",
    "At",
    "Before",
    "Below",
    "By",
    "Following",
    "For",
    "From",
    "Given",
    "In",
    "Including",
    "Inside",
    "Into",
    "Matching",
    "Of",
    "On",
    "Passing",
    "Preceding",
    "Since",
    "To",
    "Until",
    "Using",
    "Via",
    "When",
    "With",
    "Within",
];

fn selector_prefix(name: &str) -> &str {
    let bytes = name.as_bytes();
    let mut last = None;
    for at in 1..bytes.len() {
        let word_start = bytes[at].is_ascii_uppercase()
            && (bytes[at - 1].is_ascii_lowercase()
                || bytes[at - 1].is_ascii_digit()
                || (bytes[at - 1].is_ascii_uppercase() && bytes.get(at + 1).is_some_and(u8::is_ascii_lowercase)));
        if word_start {
            for preposition in PREPOSITIONS {
                let end = at + preposition.len();
                if name[at..].starts_with(preposition) && end < bytes.len() && bytes[end].is_ascii_uppercase() {
                    last = Some(at);
                    break;
                }
            }
        }
    }
    last.map_or(name, |at| &name[..at])
}

fn error_parameter(parameters: &[Parameter<'_>]) -> Option<usize> {
    parameters.iter().position(|parameter| {
        parameter.written.contains("NSError") && parameter.written.bytes().filter(|&byte| byte == b'*').count() >= 2
    })
}

fn imports_throwing(whole: &str, parameters: &[Parameter<'_>]) -> bool {
    let Some(error) = error_parameter(parameters) else { return false };
    if parameters[error + 1..].iter().any(|parameter| !parameter.written.contains("(^")) {
        return false;
    }
    if whole.contains("swift_error(") || whole.contains("NS_SWIFT_ERROR") {
        return !whole.contains("swift_error(none)");
    }
    let mut cursor = Cursor { text: whole.as_bytes(), at: 1 };
    if cursor.peek() != b'(' {
        return false;
    }
    let result = cursor.balanced(b'(', b')');
    result.contains("BOOL") || result.contains("Boolean") || result.contains("_Nullable") || result.contains("nullable")
}

fn imported_selector_name(first: &str, whole: &str, parameters: &[Parameter<'_>]) -> String {
    if first.starts_with("init") && first[4..].starts_with(|character: char| character.is_ascii_uppercase()) {
        return "init".to_string();
    }
    let mut name = first;
    if imports_throwing(whole, parameters)
        && error_parameter(parameters) == Some(0)
        && let Some(base) = name.strip_suffix("AndReturnError").or_else(|| name.strip_suffix("WithError"))
        && !base.is_empty()
    {
        name = base;
    }
    if !parameters.is_empty() {
        name = selector_prefix(name);
    }
    if parameters.first().is_some_and(|parameter| parameter.written.trim_start().starts_with("SEL"))
        && let Some(base) = name.strip_suffix("Selector")
        && !base.is_empty()
    {
        name = base;
    }
    lowered(name)
}

struct Candidate {
    base: String,
    alias: Option<String>,
}

fn async_candidate(whole: &str) -> Option<Candidate> {
    if !returns_void(whole)
        || whole.contains("NS_SWIFT_DISABLE_ASYNC")
        || whole.contains("NS_REFINED_FOR_SWIFT_ASYNC")
        || async_is_private(whole)
    {
        return None;
    }
    let parameters = parameters(whole);
    let explicit = async_index(whole);
    let handler = match explicit {
        Some(index) => parameters.get(index - 1)?,
        None => parameters.last()?,
    };
    let alias = match void_block(handler.written)? {
        Handler::Inline => None,
        Handler::Alias(alias) => Some(alias.to_string()),
    };
    let first = parameters.first()?.label;
    let base = if explicit.is_some() {
        first
    } else if parameters.len() == 1
        && let Some(stripped) = COMPLETION_SUFFIXES.iter().find_map(|suffix| first.strip_suffix(suffix))
    {
        stripped
    } else if COMPLETION_NAMES.contains(&handler.label) || COMPLETION_NAMES.contains(&handler.name) {
        first
    } else {
        return None;
    };
    let base = selector_prefix(base);
    let base =
        base.strip_prefix("get").filter(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase())).unwrap_or(base);
    let base = base.strip_suffix("Asynchronously").filter(|rest| !rest.is_empty()).unwrap_or(base);
    (!base.is_empty()).then(|| Candidate { base: lowered(base), alias })
}

#[derive(Clone)]
struct Unresolved {
    header: usize,
    alias: String,
    members: Vec<String>,
}

fn method(cursor: &mut Cursor, pending: &mut Vec<(String, Vec<String>)>, members: &mut Vec<String>) {
    let statement_start = cursor.at;
    cursor.at += 1;
    if cursor.peek() == b'(' {
        cursor.balanced(b'(', b')');
    }
    let first = cursor.word().to_string();
    let rest = cursor.until(b';');
    let whole = std::str::from_utf8(&cursor.text[statement_start..cursor.at]).unwrap_or("");
    let _ = rest;
    let refined_async = whole.contains("NS_REFINED_FOR_SWIFT_ASYNC") || async_is_private(whole);
    let async_name = (!refined_async).then(|| named(whole, "SWIFT_ASYNC_NAME")).flatten();
    if let Some(name) = &async_name {
        members.push(name.clone());
    }
    if async_name.is_none()
        && let Some(Candidate { base, alias }) = async_candidate(whole)
    {
        match alias {
            None => members.push(base),
            Some(alias) => pending.push((alias, vec![base])),
        }
    }
    let subscript = first == "objectForKeyedSubscript"
        || whole.contains("forKeyedSubscript:")
        || first == "objectAtIndexedSubscript"
        || whole.contains("atIndexedSubscript:");
    if subscript {
        members.push("subscript".to_string());
    }
    if let Some(name) = swift_name(whole) {
        members.push(name);
    } else if !subscript && !first.is_empty() {
        let parameters = parameters(whole);
        members.push(imported_selector_name(&first, whole, &parameters));
    }
}

fn property(cursor: &mut Cursor, members: &mut Vec<String>) {
    let start = cursor.at;
    let statement = cursor.until(b';');
    let whole = std::str::from_utf8(&cursor.text[start..cursor.at]).unwrap_or("");
    if let Some(name) = swift_name(whole) {
        members.push(name);
        return;
    }
    let attributes = statement.trim_start().strip_prefix('(').and_then(|rest| rest.split(')').next()).unwrap_or("");
    for key in ["getter", "setter"] {
        for part in attributes.split(',') {
            if let Some((name, value)) = part.split_once('=')
                && name.trim() == key
            {
                let value: String = value.trim().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if !value.is_empty() {
                    members.push(value);
                }
            }
        }
    }
    let block = statement.split_once("(^").map(|(_, rest)| {
        let rest = rest.trim_start();
        let rest =
            rest.strip_prefix("_Nullable").or_else(|| rest.strip_prefix("_Nonnull")).unwrap_or(rest).trim_start();
        rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>()
    });
    let name = match block {
        Some(name) if !name.is_empty() => Some(name),
        _ => property_name(statement).map(str::to_string),
    };
    if let Some(name) = name {
        let name = lowered(&name);
        members.push(name.clone());
        if !attributes.split(',').any(|part| part.trim() == "readonly") {
            let mut letters = name.chars();
            if let Some(first) = letters.next() {
                members.push(format!("set{}{}", first.to_ascii_uppercase(), letters.as_str()));
            }
        }
    }
}

fn is_macro(ident: &str) -> bool {
    ident.contains('_') && ident.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn property_name(statement: &str) -> Option<&str> {
    let bytes = statement.as_bytes();
    let mut depth = 0usize;
    let mut last = None;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'(' | b'<' | b'[' => {
                depth += 1;
                at += 1;
            }
            b')' | b'>' | b']' => {
                depth = depth.saturating_sub(1);
                at += 1;
            }
            byte if is_word(byte) => {
                let start = at;
                while at < bytes.len() && is_word(bytes[at]) {
                    at += 1;
                }
                let ident = &statement[start..at];
                if is_macro(ident) {
                    let mut ahead = at;
                    while ahead < bytes.len() && bytes[ahead].is_ascii_whitespace() {
                        ahead += 1;
                    }
                    if bytes.get(ahead) == Some(&b'(') {
                        let mut open = 0usize;
                        at = ahead;
                        while at < bytes.len() {
                            match bytes[at] {
                                b'(' => open += 1,
                                b')' => open -= 1,
                                _ => {}
                            }
                            at += 1;
                            if open == 0 {
                                break;
                            }
                        }
                    }
                } else if depth == 0 {
                    last = Some(ident);
                }
            }
            _ => at += 1,
        }
    }
    last
}

#[derive(Clone)]
pub(crate) struct Header {
    pub(crate) parsed: Parsed,
    pub(crate) superclass: bool,
}

#[cfg(test)]
pub(crate) fn parse_header(text: &[u8]) -> Vec<Header> {
    let mut found = Vec::new();
    parse_header_into(text, &mut Vec::new(), &mut found);
    found
}

pub(crate) fn parse_header_into(text: &[u8], cleaned: &mut Vec<u8>, found: &mut Vec<Header>) {
    clean(text, cleaned, true, None, &mut Vec::new(), None);
    let mut typedefs = Typedefs::default();
    let mut unresolved = Vec::new();
    parse_cleaned(cleaned, found, &mut typedefs, &mut unresolved);
    resolve(found, typedefs, unresolved);
}

const DESIGNATED_INITIALIZER: &[u8] = b"NS_DESIGNATED_INITIALIZER";
// Search for the rare final Z in the macro alongside the next @ directive.
const DESIGNATED_PIVOT: usize = DESIGNATED_INITIALIZER.len() - 3;

fn designated_initializer(bytes: &[u8], body: usize, pivot: usize) -> bool {
    let Some(start) = pivot.checked_sub(DESIGNATED_PIVOT).filter(|&start| start >= body) else { return false };
    let end = start + DESIGNATED_INITIALIZER.len();
    if bytes.get(start..end) != Some(DESIGNATED_INITIALIZER)
        || start > body && is_word(bytes[start - 1])
        || bytes.get(end).copied().is_some_and(is_word)
    {
        return false;
    }
    let before = &bytes[body..start];
    let statement = before.iter().rposition(|&byte| matches!(byte, b';' | b'}')).map_or(before, |at| &before[at + 1..]);
    let mut method = statement.trim_ascii_start();
    while !matches!(method.first(), Some(b'-' | b'+')) {
        let Some(newline) = position_of(method, *b"\n") else { return false };
        method = method[newline + 1..].trim_ascii_start();
    }
    if method.first() != Some(&b'-') {
        return false;
    }
    let mut cursor = Cursor { text: method, at: 1 };
    if cursor.peek() == b'(' {
        cursor.balanced(b'(', b')');
    }
    cursor
        .word()
        .trim_start_matches('_')
        .as_bytes()
        .strip_prefix(b"init")
        .is_some_and(|tail| tail.first().is_none_or(|byte| !byte.is_ascii_lowercase()))
}

fn parse_cleaned(bytes: &[u8], found: &mut Vec<Header>, typedefs: &mut Typedefs, unresolved: &mut Vec<Unresolved>) {
    typedefs.collect(bytes);
    let mut aliases = Vec::new();
    let mut cursor = Cursor { text: bytes, at: 0 };
    let mut class: Option<(usize, usize)> = None;
    while cursor.at < bytes.len() {
        let next = &bytes[cursor.at..];
        let found_at = if class.is_some() { position_of(next, *b"@Z") } else { position_of(next, *b"@") };
        let Some(found_at) = found_at else { break };
        let at = cursor.at + found_at;
        cursor.at = at + 1;
        if bytes[at] == b'Z' {
            if let Some((index, body)) = class
                && designated_initializer(bytes, body, at)
                && let Some(count) = &mut found[index].parsed.initializers
            {
                *count += 1;
                if *count == 2 {
                    class = None;
                }
            }
            continue;
        }
        let keyword = cursor.word();
        match keyword {
            "interface" => {
                class = None;
                let name = cursor.word().to_string();
                let mut parents = Vec::new();
                if cursor.peek() == b'<' {
                    let save = cursor.at;
                    cursor.balanced(b'<', b'>');
                    if cursor.peek() != b':' {
                        cursor.at = save;
                    }
                }
                let (superclass, primary) = match cursor.peek() {
                    b':' => {
                        cursor.at += 1;
                        let parent = cursor.word().to_string();
                        if !parent.is_empty() {
                            parents.push(parent);
                        }
                        if cursor.peek() == b'<' {
                            parents.extend(names_in(cursor.balanced(b'<', b'>')));
                        }
                        (true, true)
                    }
                    b'(' => {
                        cursor.balanced(b'(', b')');
                        if cursor.peek() == b'<' {
                            parents.extend(names_in(cursor.balanced(b'<', b'>')));
                        }
                        if parents.is_empty() {
                            continue;
                        }
                        (false, false)
                    }
                    b';' | b',' => continue,
                    _ => {
                        if cursor.peek() == b'<' {
                            parents.extend(names_in(cursor.balanced(b'<', b'>')));
                        }
                        (false, true)
                    }
                };
                if !name.is_empty() {
                    if primary {
                        class = Some((found.len(), cursor.at));
                    }
                    found.push(Header {
                        parsed: Parsed {
                            protocol: false,
                            imported: Imported::Class,
                            initializers: primary.then_some(0),
                            name,
                            parents,
                            members: Vec::new(),
                        },
                        superclass,
                    });
                }
            }
            "end" => class = None,
            "protocol" => {
                if cursor.peek() == b'(' {
                    continue;
                }
                class = None;
                let name = cursor.word().to_string();
                if name.is_empty() || matches!(cursor.peek(), b';' | b',') {
                    continue;
                }
                let mut parents = Vec::new();
                if cursor.peek() == b'<' {
                    parents = names_in(cursor.balanced(b'<', b'>'));
                }
                let mut members = Vec::new();
                let mut pending = Vec::new();
                loop {
                    match cursor.peek() {
                        0 => break,
                        b'@' => {
                            let save = cursor.at;
                            cursor.at += 1;
                            match cursor.word() {
                                "end" => break,
                                "property" => property(&mut cursor, &mut members),
                                "optional" | "required" => {}
                                _ => {
                                    cursor.at = save + 1;
                                }
                            }
                        }
                        b'-' | b'+' => method(&mut cursor, &mut pending, &mut members),
                        _ => cursor.at += 1,
                    }
                }
                without_own_word(&name, &mut members);
                unresolved.extend(pending.into_iter().map(|(alias, members)| Unresolved {
                    header: found.len(),
                    alias,
                    members,
                }));
                found.push(Header {
                    parsed: Parsed {
                        protocol: true,
                        imported: Imported::Protocol,
                        initializers: None,
                        name,
                        parents,
                        members,
                    },
                    superclass: false,
                });
            }
            _ => {}
        }
    }
    typedefs_in_header(bytes, &mut aliases);
    found.extend(aliases);
    found.extend(os_object_types(bytes));
}

fn resolve(headers: &mut [Header], typedefs: Typedefs, pending: Vec<Unresolved>) {
    if pending.is_empty() {
        return;
    }
    let blocks = typedefs.block_keys();
    for Unresolved { header, alias, mut members } in pending {
        if blocks.contains(&crate::module::name_key(&alias))
            && let Some(parsed) = headers.get_mut(header).map(|header| &mut header.parsed)
        {
            without_own_word(&parsed.name, &mut members);
            parsed.members.extend(members);
        }
    }
}

fn without_own_word(name: &str, members: &mut Vec<String>) {
    let Some(start) = name.rfind(|c: char| c.is_ascii_uppercase()).filter(|&start| start > 0) else { return };
    let word = &name[start..];
    let pruned: Vec<String> = members
        .iter()
        .filter_map(|member| {
            let at = member.find(word).filter(|&at| at > 0)?;
            let after = &member[at + word.len()..];
            after.starts_with(|c: char| c.is_ascii_uppercase()).then(|| format!("{}{after}", &member[..at]))
        })
        .collect();
    members.extend(pruned);
}

fn typedefs_in_header(bytes: &[u8], found: &mut Vec<Header>) {
    let mut from = 0;
    let mut end = 0;
    while let Some(at) = find(&bytes[from..], b"typedef", 1) {
        let keyword = from + at;
        from = keyword + b"typedef".len();
        if keyword >= end {
            end = position_from(bytes, from, *b";").unwrap_or(bytes.len());
            core_foundation_type(&bytes[from..end], found);
        }
        from = end;
    }
}

fn core_foundation_type(statement: &[u8], found: &mut Vec<Header>) {
    let text = String::from_utf8_lossy(statement);
    if let Some(inner) = text.trim().strip_prefix("id").map(str::trim_start).and_then(|rest| rest.strip_prefix('<'))
        && let Some((protocol, alias)) = inner.split_once('>')
        && protocol.trim() == alias.trim()
        && !alias.trim().is_empty()
    {
        let name = alias.trim().to_string();
        found.push(Header {
            parsed: Parsed {
                protocol: false,
                imported: Imported::Other,
                initializers: None,
                name: name.clone(),
                parents: vec![name],
                members: Vec::new(),
            },
            superclass: false,
        });
    } else if statement.contains(&b'*')
        && find(statement, b"struct", 3).is_some()
        && let Some(name) = property_name(&text)
        && let Some(name) = name.strip_suffix("Ref")
        && !name.is_empty()
    {
        found.push(Header {
            parsed: Parsed {
                protocol: false,
                imported: Imported::Other,
                initializers: None,
                name: name.to_string(),
                parents: Vec::new(),
                members: Vec::new(),
            },
            superclass: false,
        });
    }
}

fn os_object_types(bytes: &[u8]) -> Vec<Header> {
    let mut found = Vec::new();
    let mut rest = bytes;
    while let Some(at) = find(rest, b"_OBJECT_DECL", 3) {
        let start = rest[..at].iter().rposition(|&byte| !is_word(byte)).map_or(0, |found| found + 1);
        let prefix = &rest[start..at];
        let after = &rest[at + b"_OBJECT_DECL".len()..];
        let tail = &after[..after.iter().position(|&byte| !is_word(byte)).unwrap_or(after.len())];
        rest = &after[tail.len()..];
        let subclass = tail == b"_SUBCLASS";
        if !(tail.is_empty() || subclass) || !matches!(prefix, b"OS" | b"NW" | b"SEC" | b"NW_SENDABLE") {
            continue;
        }
        let close = position_of(rest, *b")").unwrap_or(rest.len());
        let text = String::from_utf8_lossy(&rest[..close]);
        let Some(arguments) = text.trim_start().strip_prefix('(').and_then(|inner| inner.split(')').next()) else {
            continue;
        };
        let mut arguments = arguments.split(',').map(str::trim);
        let Some(name) = arguments.next().filter(|name| !name.is_empty()) else { continue };
        let parent = match arguments.next().filter(|_| subclass) {
            Some(parent) => format!("OS_{parent}"),
            None => "NSObject".to_string(),
        };
        found.push(Header {
            parsed: Parsed {
                protocol: true,
                imported: Imported::Other,
                initializers: None,
                name: format!("OS_{name}"),
                parents: vec![parent],
                members: Vec::new(),
            },
            superclass: false,
        });
    }
    found
}

fn headers_of(sdk: &Path, support: bool, module: &str) -> Option<PathBuf> {
    if module == "ObjectiveC" {
        return Some(sdk.join("usr/include/objc")).filter(|path| path.is_dir());
    }
    let own = sdk.join(format!("System/Library/Frameworks/{module}.framework/Headers"));
    let ios = sdk.join(format!("System/iOSSupport/System/Library/Frameworks/{module}.framework/Headers"));
    let (first, second) = if support { (ios, own) } else { (own, ios) };
    [Some(first), Some(second), platform_headers(sdk, module)].into_iter().flatten().find(|path| path.is_dir())
}

fn platform_headers(sdk: &Path, module: &str) -> Option<PathBuf> {
    Some(sdk.parent()?.parent()?.join(format!("Library/Frameworks/{module}.framework/Headers")))
}

fn found_later(sdk: &Path, module: &str) -> bool {
    subframework_headers(sdk, module).is_dir() || platform_headers(sdk, module).is_some_and(|path| path.is_dir())
}

pub(crate) fn has_headers(sdk: &Path, support: bool, module: &str) -> bool {
    headers_of(sdk, support, module).is_some()
}

fn subframework_headers(sdk: &Path, module: &str) -> PathBuf {
    sdk.join(format!("System/Library/SubFrameworks/{module}.framework/Headers"))
}

fn files_of(sdk: &Path, support: bool, module: &str) -> (Vec<(PathBuf, Vec<PathBuf>)>, Vec<PathBuf>) {
    let directory = headers_of(sdk, support, module).unwrap_or_else(|| subframework_headers(sdk, module));
    let mut groups = Vec::new();
    let mut notes = Vec::new();
    if module == "ObjectiveC" {
        notes.push(sdk.join("usr/include/ObjectiveC.apinotes"));
    }
    let mut pending = vec![directory.clone()];
    if let Some(framework) = directory.parent()
        && let Ok(entries) = std::fs::read_dir(framework.join("Frameworks"))
    {
        pending.extend(entries.flatten().map(|entry| entry.path().join("Headers")));
    }
    let mut visited = HashSet::new();
    while let Some(directory) = pending.pop() {
        let Ok(canonical) = directory.canonicalize() else { continue };
        if !visited.insert(canonical.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&directory) else { continue };
        let mut headers = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let is_directory = match entry.file_type() {
                Ok(kind) if kind.is_symlink() => path.is_dir(),
                Ok(kind) => kind.is_dir(),
                Err(_) => path.is_dir(),
            };
            if is_directory {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "h") {
                headers.push(path);
            } else if path.extension().is_some_and(|extension| extension == "apinotes") {
                notes.push(path);
            }
        }
        if !headers.is_empty() {
            headers.sort_unstable_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
            groups.push((canonical, headers));
        }
    }
    (groups, notes)
}

#[derive(Clone, Default)]
pub(crate) struct Renamed {
    name: String,
    swift: Option<String>,
    members: Vec<String>,
}

fn unquote(value: &str) -> &str {
    value.trim().trim_matches(['\'', '"'])
}

fn base_name(swift: &str) -> &str {
    let base = swift.split('(').next().unwrap_or(swift);
    base.rsplit('.').next().unwrap_or(base)
}

#[cfg(test)]
fn parse_notes(text: &str) -> (Vec<Renamed>, Vec<Renamed>) {
    let mut classes: Vec<Renamed> = Vec::new();
    let mut protocols: Vec<Renamed> = Vec::new();
    parse_notes_into(text, &mut classes, &mut protocols, &mut Vec::new());
    (classes, protocols)
}

pub(crate) fn parse_notes_into(
    text: &str,
    classes: &mut Vec<Renamed>,
    protocols: &mut Vec<Renamed>,
    tags: &mut Vec<crate::cdecl::Note>,
) {
    let mut section = "";
    let mut top = None;
    for line in text.lines() {
        if !line.starts_with([' ', '-', '#']) && line.ends_with(':') {
            section = line.trim_end_matches(':');
            top = None;
            continue;
        }
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if matches!(section, "Tags" | "Typedefs") {
            if let Some(name) = trimmed.strip_prefix("- Name:")
                && *top.get_or_insert(indent) == indent
            {
                tags.push(crate::cdecl::Note { name: unquote(name).into(), ..crate::cdecl::Note::default() });
            } else if top.is_some_and(|top| indent == top + 2)
                && let Some(last) = tags.last_mut()
                && let Some((key, value)) = trimmed.split_once(':')
            {
                match (key, unquote(value)) {
                    ("SwiftName", swift) => last.swift = Some(swift.into()),
                    ("SwiftPrivate", "true") | ("Availability", "nonswift") => last.hidden = true,
                    _ => {}
                }
            }
            continue;
        }
        let found = match section {
            "Classes" => &mut *classes,
            "Protocols" => &mut *protocols,
            _ => continue,
        };
        if let Some(name) = trimmed.strip_prefix("- Name:")
            && *top.get_or_insert(indent) == indent
        {
            found.push(Renamed { name: unquote(name).to_string(), ..Renamed::default() });
        } else if let Some(swift) = trimmed.strip_prefix("SwiftName:")
            && let Some(top) = top
            && let Some(last) = found.last_mut()
        {
            if indent == top + 2 {
                last.swift = Some(base_name(unquote(swift)).to_string());
            } else if indent > top + 2 {
                last.members.push(base_name(unquote(swift)).to_string());
            }
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Read {
    headers: Vec<Header>,
    classes: Vec<Renamed>,
    protocols: Vec<Renamed>,
    namespaces: HashSet<String>,
    imports: Vec<String>,
    modules: Vec<u64>,
    typedefs: Typedefs,
    unresolved: Vec<Unresolved>,
    pub(crate) c_notes: Vec<(PathBuf, Vec<crate::cdecl::Note>)>,
}

impl Read {
    fn is_empty(&self) -> bool {
        self.headers.is_empty()
            && self.classes.is_empty()
            && self.protocols.is_empty()
            && self.namespaces.is_empty()
            && self.imports.is_empty()
            && self.typedefs.is_empty()
            && self.c_notes.is_empty()
    }

    fn append(&mut self, other: Read) {
        let offset = self.headers.len();
        self.modules.resize(offset, 0);
        self.modules.extend(other.modules);
        self.headers.extend(other.headers);
        self.typedefs.append(other.typedefs);
        self.unresolved
            .extend(other.unresolved.into_iter().map(|item| Unresolved { header: item.header + offset, ..item }));
        self.classes.extend(other.classes);
        self.protocols.extend(other.protocols);
        self.namespaces.extend(other.namespaces);
        self.c_notes.extend(other.c_notes);
    }
}

pub(crate) fn declares_types(bytes: &[u8]) -> bool {
    let mut at = 0;
    while let Some(found) = position_from(bytes, at, *b"@;Jy") {
        let hit = match bytes[found] {
            b'@' => bytes[found + 1..].starts_with(b"interface") || bytes[found + 1..].starts_with(b"protocol"),
            b';' => found >= 3 && &bytes[found - 3..found] == b"Ref",
            b'y' => {
                if found > 0
                    && let Some(after) = bytes[found - 1..].strip_prefix(b"typedef")
                {
                    let end = position_of(after, *b";").unwrap_or(after.len());
                    let statement = &after[..end];
                    statement
                        .trim_ascii_start()
                        .strip_prefix(b"id")
                        .is_some_and(|rest| rest.trim_ascii_start().starts_with(b"<"))
                        || statement.contains(&b'*')
                            && find(statement, b"Ref", 2).is_some()
                            && find(statement, b"struct", 3).is_some()
                        // Cleaning can expose adjacent type tokens or a later statement terminator.
                        || position_of(statement, *b"/\"").is_some()
                } else {
                    false
                }
            }
            _ => found >= 3 && bytes[found - 3..].starts_with(b"_OBJECT_DECL"),
        };
        if hit {
            return true;
        }
        at = found + 1;
    }
    false
}

const KEPT: usize = 1 << 16;

#[derive(Default)]
struct Buffers {
    bytes: Vec<u8>,
    cleaned: Vec<u8>,
}

fn read_whole(path: &Path, buffer: &mut Vec<u8>) -> Option<usize> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut filled = 0;
    loop {
        if filled == buffer.len() {
            let grown = if buffer.len() < KEPT {
                KEPT
            } else {
                file.metadata()
                    .ok()
                    .and_then(|metadata| usize::try_from(metadata.len()).ok())
                    .map_or(buffer.len() * 2, |length| length + 1)
                    .max(buffer.len() + 1)
            };
            buffer.resize(grown, 0);
        }
        match std::io::Read::read(&mut file, &mut buffer[filled..]) {
            Ok(0) => return Some(filled),
            Ok(read) => filled += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

fn read_file(
    path: &Path,
    notes: bool,
    targets: &[(usize, u64)],
    buffers: &mut Buffers,
    contexts: &[Context<'_>],
    parts: &mut [Read],
) {
    if buffers.bytes.len() > KEPT {
        buffers.bytes = Vec::new();
    }
    if buffers.cleaned.capacity() > KEPT {
        buffers.cleaned = Vec::new();
    }
    let Some(length) = read_whole(path, &mut buffers.bytes) else { return };
    let bytes = &buffers.bytes[..length];
    if !notes {
        let declares = declares_types(bytes);
        let has_typedefs = find(bytes, b"typedef", 1).is_some();
        if !declares && !has_import(bytes) && !has_typedefs {
            return;
        }
        for &(at, module) in targets {
            let one = &mut parts[at];
            clean(bytes, &mut buffers.cleaned, declares || has_typedefs, Some(&contexts[at]), &mut one.imports, None);
            if declares {
                parse_cleaned(&buffers.cleaned, &mut one.headers, &mut one.typedefs, &mut one.unresolved);
            } else if has_typedefs {
                one.typedefs.collect(&buffers.cleaned);
            }
            one.modules.resize(one.headers.len(), module);
        }
        return;
    }
    let text = String::from_utf8_lossy(bytes);
    let mut namespaces = Vec::new();
    let mut rest = text.as_bytes();
    while let Some(at) = find(rest, b"SwiftName:", 5) {
        rest = &rest[at + b"SwiftName:".len()..];
        let line = &rest[..line_end(rest, 0)];
        if let Ok(line) = std::str::from_utf8(line)
            && let Some((outer, _)) = unquote(line).split_once('.')
        {
            namespaces.push(outer.to_string());
        }
    }
    let mut classes = Vec::new();
    let mut protocols = Vec::new();
    let mut c_tags = Vec::new();
    parse_notes_into(&text, &mut classes, &mut protocols, &mut c_tags);
    for (index, &(at, _)) in targets.iter().enumerate() {
        let one = &mut parts[at];
        if index + 1 == targets.len() {
            one.namespaces.extend(namespaces);
            one.classes.extend(classes);
            one.protocols.extend(protocols);
            one.c_notes.push((path.to_path_buf(), c_tags));
            break;
        }
        one.namespaces.extend(namespaces.iter().cloned());
        one.classes.extend(classes.iter().cloned());
        one.protocols.extend(protocols.iter().cloned());
        one.c_notes.push((path.to_path_buf(), c_tags.clone()));
    }
}

#[cfg(test)]
pub(crate) fn load_modules(sdk: &Path, modules: &[String], jobs: usize) -> Vec<Parsed> {
    read_all(&[(sdk, false, "arm64e-apple-macos", modules.to_vec())], jobs).pop().map(assemble).unwrap_or_default()
}

pub(crate) type Source<'a> = (&'a Path, bool, &'a str, Vec<String>);

pub(crate) fn target_conditions(sdk: &Path, triple: &str) -> HashMap<Vec<u8>, i64> {
    let mut macros = std::fs::read(sdk.join("usr/include/TargetConditionals.h"))
        .map(|text| crate::preprocess::target_macros(&text, triple))
        .unwrap_or_default();
    let enforce = b"NS_ENFORCE_NSOBJECT_DESIGNATED_INITIALIZER";
    if let Ok(text) = std::fs::read(sdk.join("usr/include/objc/objc-api.h"))
        && let Some(value) = crate::preprocess::target_macros(&text, triple).remove(enforce.as_slice())
    {
        macros.insert(enforce.to_vec(), value);
    }
    macros
}

pub(crate) struct Preloaded {
    keys: Vec<(PathBuf, bool, String)>,
    targets: Vec<HashMap<Vec<u8>, i64>>,
    seen: Vec<HashSet<PathBuf>>,
    done: Vec<HashSet<String>>,
    merged: Vec<Vec<Read>>,
}

fn read_targets(sources: &[Source<'_>], jobs: usize) -> Vec<HashMap<Vec<u8>, i64>> {
    if sources.len() < 2 || jobs < 2 {
        sources.iter().map(|(sdk, _, triple, _)| target_conditions(sdk, triple)).collect()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = sources
                .iter()
                .map(|(sdk, _, triple, _)| {
                    scope.spawn(move || {
                        crate::panic_probe::at("sdk-targets", "");
                        target_conditions(sdk, triple)
                    })
                })
                .collect();
            handles.into_iter().map(crate::threads::joined).collect()
        })
    }
}

fn read_rest(
    sources: &[Source<'_>],
    targets: &[HashMap<Vec<u8>, i64>],
    jobs: usize,
    seen: &mut [HashSet<PathBuf>],
    done: &mut [HashSet<String>],
    merged: &mut [Vec<Read>],
) {
    let mut checked: Vec<HashSet<String>> = done.to_vec();
    loop {
        let next: Vec<Source<'_>> = sources
            .iter()
            .zip(merged.iter())
            .zip(checked.iter_mut())
            .zip(done.iter_mut())
            .map(|((((sdk, support, triple, _), reads), checked), done)| {
                let mut named: Vec<String> = reads
                    .iter()
                    .flat_map(|read| read.imports.iter())
                    .filter(|name| !checked.contains(*name))
                    .cloned()
                    .collect();
                named.sort_unstable();
                named.dedup();
                checked.extend(named.iter().cloned());
                let wanted: Vec<String> = named.into_iter().filter(|name| found_later(sdk, name)).collect();
                done.extend(wanted.iter().cloned());
                (*sdk, *support, *triple, wanted)
            })
            .collect();
        if next.iter().all(|(_, _, _, wanted)| wanted.is_empty()) {
            return;
        }
        for (into, more) in merged.iter_mut().zip(read_round(&next, targets, jobs, seen)) {
            into.extend(more);
        }
    }
}

pub(crate) fn preload(sources: &[Source<'_>], jobs: usize) -> Preloaded {
    let keys =
        sources.iter().map(|(sdk, support, triple, _)| (sdk.to_path_buf(), *support, (*triple).to_string())).collect();
    let targets = read_targets(sources, jobs);
    let mut seen: Vec<HashSet<PathBuf>> = sources.iter().map(|_| HashSet::new()).collect();
    let mut merged = read_round(sources, &targets, jobs, &mut seen);
    let mut done: Vec<HashSet<String>> =
        sources.iter().map(|(_, _, _, modules)| modules.iter().cloned().collect()).collect();
    read_rest(sources, &targets, jobs, &mut seen, &mut done, &mut merged);
    Preloaded { keys, targets, seen, done, merged }
}

pub(crate) fn read_all_with(sources: &[Source<'_>], preloaded: Option<Preloaded>, jobs: usize) -> Vec<Vec<Read>> {
    if let Some(mut pre) = preloaded
        && pre.keys.len() == sources.len()
        && pre
            .keys
            .iter()
            .zip(sources)
            .all(|((p_sdk, p_sup, p_tri), (sdk, sup, tri, _))| p_sdk.as_path() == *sdk && p_sup == sup && p_tri == tri)
    {
        let diff: Vec<Source<'_>> = sources
            .iter()
            .zip(&mut pre.done)
            .map(|((sdk, support, triple, modules), done)| {
                let wanted: Vec<String> = modules.iter().filter(|name| done.insert((*name).clone())).cloned().collect();
                (*sdk, *support, *triple, wanted)
            })
            .collect();
        if diff.iter().any(|(_, _, _, wanted)| !wanted.is_empty()) {
            for (into, more) in pre.merged.iter_mut().zip(read_round(&diff, &pre.targets, jobs, &mut pre.seen)) {
                into.extend(more);
            }
            read_rest(sources, &pre.targets, jobs, &mut pre.seen, &mut pre.done, &mut pre.merged);
        }
        return pre.merged;
    }
    preload(sources, jobs).merged
}

#[cfg(test)]
pub(crate) fn read_all(sources: &[Source<'_>], jobs: usize) -> Vec<Vec<Read>> {
    read_all_with(sources, None, jobs)
}

fn read_round(
    sources: &[Source<'_>],
    targets: &[HashMap<Vec<u8>, i64>],
    jobs: usize,
    seen: &mut [HashSet<PathBuf>],
) -> Vec<Vec<Read>> {
    let contexts: Vec<Context<'_>> = targets.iter().map(|macros| Context { macros, target: None }).collect();
    let pairs: Vec<(usize, &str)> = sources
        .iter()
        .enumerate()
        .flat_map(|(at, (_, _, _, modules))| modules.iter().map(move |module| (at, module.as_str())))
        .collect();
    let taken = std::sync::atomic::AtomicUsize::new(0);
    type Listed = Vec<(usize, usize, u64, Vec<(PathBuf, Vec<PathBuf>)>, Vec<PathBuf>)>;
    let list = || -> Listed {
        crate::panic_probe::at("sdk-list", "");
        let began = crate::stages::begin();
        let mut found = Vec::new();
        loop {
            let order = taken.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(&(at, module)) = pairs.get(order) else { break };
            let (sdk, support, _, _) = &sources[at];
            let key = crate::module::name_key(module);
            let (groups, notes) = files_of(sdk, *support, module);
            found.push((order, at, key, groups, notes));
        }
        crate::stages::work(crate::stages::Stage::SdkObjc, began);
        found
    };
    let listers = jobs.clamp(1, pairs.len().max(1));
    let mut listed: Listed = if listers < 2 {
        list()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..listers).map(|_| scope.spawn(list)).collect();
            handles.into_iter().flat_map(crate::threads::joined).collect()
        })
    };
    listed.sort_unstable_by_key(|(order, ..)| *order);
    struct WorkItem {
        path: PathBuf,
        notes: bool,
        targets: Vec<(usize, u64)>,
    }
    let mut work: Vec<WorkItem> = Vec::new();
    let mut dir_spans: HashMap<PathBuf, (usize, usize)> = HashMap::new();
    let mut note_index: HashMap<PathBuf, usize> = HashMap::new();
    for (_, at, key, groups, notes) in listed {
        for (canonical, files) in groups {
            if !seen[at].insert(canonical.clone()) {
                continue;
            }
            if let Some(&(start, count)) = dir_spans.get(&canonical)
                && files.len() == count
            {
                for item in &mut work[start..start + count] {
                    item.targets.push((at, key));
                }
            } else {
                let start = work.len();
                let count = files.len();
                work.extend(files.into_iter().map(|path| WorkItem { path, notes: false, targets: vec![(at, key)] }));
                dir_spans.entry(canonical).or_insert((start, count));
            }
        }
        for path in notes {
            if let Some(&index) = note_index.get(&path) {
                work[index].targets.push((at, key));
            } else {
                let index = work.len();
                note_index.insert(path.clone(), index);
                work.push(WorkItem { path, notes: true, targets: vec![(at, key)] });
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let run = || {
        crate::panic_probe::at("sdk-headers", "");
        let began = crate::stages::begin();
        let mut parts: Vec<Read> = sources.iter().map(|_| Read::default()).collect();
        let mut buffers = Buffers::default();
        while let Some(item) = work.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            read_file(&item.path, item.notes, &item.targets, &mut buffers, &contexts, &mut parts);
        }
        crate::stages::work(crate::stages::Stage::SdkObjc, began);
        parts.into_iter().map(|one| if one.is_empty() { Vec::new() } else { vec![one] }).collect::<Vec<Vec<Read>>>()
    };
    let threads = jobs.clamp(1, work.len().max(1));
    let workers: Vec<Vec<Vec<Read>>> = if threads < 2 {
        vec![run()]
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads).map(|_| scope.spawn(run)).collect();
            handles.into_iter().map(crate::threads::joined).collect()
        })
    };
    let mut merged: Vec<Vec<Read>> = sources.iter().map(|_| Vec::new()).collect();
    for parts in workers {
        for (into, part) in merged.iter_mut().zip(parts) {
            into.extend(part);
        }
    }
    merged
}

#[cfg(test)]
pub(crate) fn assemble(reads: Vec<Read>) -> Vec<Parsed> {
    assemble_in_modules(reads).into_iter().map(|(parsed, _)| parsed).collect()
}

pub(crate) fn assemble_in_modules(reads: Vec<Read>) -> Vec<(Parsed, u64)> {
    crate::panic_probe::at("sdk-table", "");
    let mut read = Read::default();
    for one in reads {
        read.append(one);
    }
    let Read { mut headers, classes, protocols, namespaces, mut modules, typedefs, unresolved, .. } = read;
    resolve(&mut headers, typedefs, unresolved);
    modules.resize(headers.len(), 0);
    let swift_of = |renamed: &[Renamed]| -> HashMap<String, String> {
        renamed.iter().filter_map(|item| Some((item.name.clone(), item.swift.clone()?))).collect()
    };
    let class_swift = swift_of(&classes);
    let protocol_swift = swift_of(&protocols);
    let extras = |renamed: &[Renamed]| -> HashMap<String, Vec<String>> {
        let mut extra: HashMap<String, Vec<String>> = HashMap::new();
        for item in renamed {
            extra.entry(item.name.clone()).or_default().extend(item.members.iter().cloned());
        }
        extra
    };
    let class_extra = extras(&classes);
    let protocol_extra = extras(&protocols);
    let mut class_names: HashSet<String> = headers
        .iter()
        .filter(|header| !header.parsed.protocol)
        .map(|header| class_swift.get(&header.parsed.name).unwrap_or(&header.parsed.name).clone())
        .collect();
    class_names.extend(namespaces);
    let protocol_name = |name: &str| -> String {
        if let Some(swift) = protocol_swift.get(name) {
            swift.clone()
        } else if class_names.contains(name) {
            format!("{name}Protocol")
        } else {
            name.to_string()
        }
    };
    let class_name = |name: &str| class_swift.get(name).cloned().unwrap_or_else(|| name.to_string());
    headers
        .into_iter()
        .zip(modules)
        .map(|(Header { mut parsed, superclass }, module)| {
            let own_extra = if parsed.protocol { &protocol_extra } else { &class_extra };
            if let Some(members) = own_extra.get(&parsed.name) {
                parsed.members.extend(members.iter().cloned());
            }
            parsed.name = if parsed.protocol { protocol_name(&parsed.name) } else { class_name(&parsed.name) };
            for (at, parent) in parsed.parents.iter_mut().enumerate() {
                *parent =
                    if !parsed.protocol && superclass && at == 0 { class_name(parent) } else { protocol_name(parent) };
            }
            (parsed, module)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

    use super::*;

    const HEADER: &str = "#import <Foundation/Foundation.h>\n\
        NS_ASSUME_NONNULL_BEGIN\n\
        @class NSView;\n\
        @protocol NSTableViewDelegate;\n\
        /* the delegate */\n\
        @protocol NSTableViewDelegate <NSControlTextEditingDelegate, NSObject>\n\
        @optional\n\
        - (nullable NSView *)tableView:(NSTableView *)tableView viewForTableColumn:(nullable NSTableColumn *)column row:(NSInteger)row;\n\
        - (void)copyWithZone:(nullable NSZone *)zone;\n\
        - (instancetype)initWithCoder:(NSCoder *)coder;\n\
        @property (nonatomic, readonly, copy) NSString *name;\n\
        @property (nonatomic) NSInteger count NS_SWIFT_NAME(total);\n\
        @end\n\
        @interface NSView : NSResponder <NSAnimatablePropertyContainer, NSObject>\n\
        - (void)draw;\n\
        @end\n\
        @interface NSArray<ObjectType> : NSObject <NSCopying>\n\
        @end\n\
        @interface NSView (Extra) <NSCoding>\n\
        @end\n";

    #[test]
    fn parse_header_ProtocolsAndClasses_KeepParentsAndProtocolMembers() {
        let parsed: Vec<Parsed> = parse_header(HEADER.as_bytes()).into_iter().map(|header| header.parsed).collect();

        assert_eq!(
            parsed,
            vec![
                Parsed {
                    protocol: true,
                    imported: Imported::Protocol,
                    initializers: None,
                    name: "NSTableViewDelegate".to_string(),
                    parents: vec!["NSControlTextEditingDelegate".to_string(), "NSObject".to_string()],
                    members: ["tableView", "copy", "init", "name", "total"].map(str::to_string).to_vec(),
                },
                Parsed {
                    protocol: false,
                    imported: Imported::Class,
                    initializers: Some(0),
                    name: "NSView".to_string(),
                    parents: vec![
                        "NSResponder".to_string(),
                        "NSAnimatablePropertyContainer".to_string(),
                        "NSObject".to_string()
                    ],
                    members: Vec::new(),
                },
                Parsed {
                    protocol: false,
                    imported: Imported::Class,
                    initializers: Some(0),
                    name: "NSArray".to_string(),
                    parents: vec!["NSObject".to_string(), "NSCopying".to_string()],
                    members: Vec::new(),
                },
                Parsed {
                    protocol: false,
                    imported: Imported::Class,
                    initializers: None,
                    name: "NSView".to_string(),
                    parents: vec!["NSCoding".to_string()],
                    members: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn parse_header_DesignatedInitializers_AreInstanceMethodsOfTheMainInterface() {
        let headers = parse_header(
            b"@interface Root <RootProtocol> { int storage; }\n\
              + (instancetype)initWithValue:(int)value NS_DESIGNATED_INITIALIZER;\n\
              - (void)initialize NS_DESIGNATED_INITIALIZER;\n\
              - (instancetype)initWithName:(id)name NS_DESIGNATED_INITIALIZER_EXTRA;\n\
              - (instancetype)initWithValue:(int)value /* NS_DESIGNATED_INITIALIZER */;\n\
              - (instancetype)\ninit\nNS_DESIGNATED_INITIALIZER;\n@end\n\
              @interface Root (Category) <RootProtocol>\n\
              - (instancetype)initWithOther:(id)other NS_DESIGNATED_INITIALIZER;\n@end\n\
              @interface Child : Root\n\
              - (instancetype)init NS_DESIGNATED_INITIALIZER;\n\
              - (instancetype)initWithFrame:(CGRect)frame\n NS_DESIGNATED_INITIALIZER;\n@end\n\
              @interface Legacy : Root\n- (instancetype)init;\n@end",
        );
        let counts: Vec<_> =
            headers.into_iter().map(|header| (header.parsed.name, header.parsed.initializers)).collect();
        assert_eq!(
            counts,
            [("Root", Some(1)), ("Root", None), ("Child", Some(2)), ("Legacy", Some(0))]
                .map(|(name, count)| (name.to_string(), count))
        );
    }

    fn members_of(text: &str) -> Vec<String> {
        parse_header(text.as_bytes()).into_iter().flat_map(|header| header.parsed.members).collect()
    }

    fn members_of_protocol(text: &str, name: &str) -> Vec<String> {
        parse_header(text.as_bytes())
            .into_iter()
            .find(|header| header.parsed.protocol && header.parsed.name == name)
            .map_or_else(Vec::new, |header| header.parsed.members)
    }

    #[test]
    fn parse_header_PropertyWithAvailabilityMacro_TakesTheNameBeforeTheMacro() {
        let members = members_of(
            "@protocol P\n@property (nonatomic, copy) NSDictionary<NSString *, id> *animations API_AVAILABLE(macos(10.5));\n\
             @property (getter=isHidden) BOOL hidden NS_SWIFT_UNAVAILABLE(\"x\");\n@end\n",
        );

        assert_eq!(members, ["animations", "setAnimations", "isHidden", "hidden", "setHidden"]);
    }

    #[test]
    fn parse_header_SelectorsAndPropertiesOfSwiftNamingRules_KeepTheSwiftNames() {
        let members = members_of(
            "@protocol P\n- (CGRect)initialFrameForViewController:(id)vc;\n- (id)fileURLForIndex:(id)i;\n\
             - (void)player:(id)p restoreUIForExitWithCompletionHandler:(void (^)(BOOL))handler;\n\
             - (void)getInfoWithCompletionHandler:(void (^)(id))handler;\n@property (readonly) NSURL *URL;\n\
             @property (copy) void (^handler)(void);\n- (id)objectForKeyedSubscript:(id)key;\n@end\n",
        );

        for name in ["initialFrame", "fileURL", "player", "info", "url", "handler", "subscript"] {
            assert!(members.iter().any(|member| member == name), "{name} in {members:?}");
        }
        assert!(!members.iter().any(|member| member == "init"));
    }

    #[test]
    fn parse_header_AsyncGettersDigitsAndIndexedSubscripts_KeepTheSwiftNames() {
        let members = members_of(
            "typedef void (^MTRHandler)(id _Nullable value);\n\
             @protocol P\n- (void)getControllerWithFabricID:(id)i completion:(MTRHandler)completion;\n\
             - (id)float4x4AtTime:(double)t;\n- (id)requestServiceV2WithList:(id)l;\n\
             - (id)objectAtIndexedSubscript:(NSUInteger)i;\n@property (readonly) id parentTexture;\n@end\n",
        );

        for name in ["controller", "float4x4", "requestServiceV2", "subscript", "parentTexture"] {
            assert!(members.iter().any(|member| member == name), "{name} in {members:?}");
        }
        assert!(!members.iter().any(|member| member == "parent"), "{members:?}");
    }

    #[test]
    fn parse_header_CompletionHandlerMethods_TakeTheAsyncNamesSwiftcImports() {
        let members = members_of(
            "@protocol P\n- (void)getUserWithCompletion:(void (^)(id))c;\n\
             - (void)loadAsynchronously:(id)a completionHandler:(void(^)(void))h;\n\
             - (void)fetchThing:(id)a block:(void(^)(id))completionHandler;\n\
             - (void)getFooWithBlock:(void(^)(id))b;\n\
             - (void)runAsynchronouslyWithCompletion:(void(^)(void))c;\n\
             - (void)getBarForItem:(id)i withCompletionBlock:(void(^)(id))b;\n@end\n",
        );

        for name in ["user", "load", "fetchThing", "foo", "run", "bar"] {
            assert!(members.iter().any(|member| member == name), "{name} in {members:?}");
        }
    }

    #[test]
    fn parse_header_MethodsSwiftcDoesNotImportAsAsync_TakeNoAsyncNames() {
        let members = members_of(
            "typedef BOOL (^Callback)(id);\n@protocol P\n- (void)getTemplateForComplication:(id)c withHandler:(void(^)(id))h;\n\
             - (void)deviceController:(id)c nodeID:(id)n getStateWithReply:(void(^)(id))r;\n\
             - (void)getStatusWithCompletion:(Callback)c;\n\
             - (BOOL)getValueWithCompletion:(void(^)(id))c;\n\
             - (void)getCountWithCompletion:(BOOL (^)(id))c;\n@end\n",
        );

        for name in ["template", "deviceControllerGetState", "status", "value", "count"] {
            assert!(!members.iter().any(|member| member == name), "{name} in {members:?}");
        }
    }

    #[test]
    fn parse_notes_WithIndentedAndPlainLayouts_ReadsMemberRenamesOfBoth() {
        let indented = "Name: M\nProtocols:\n  - Name: Tag\n    Methods:\n      - Selector: \"readWith:\"\n        SwiftName: \"read(with:)\"\n";
        let plain =
            "Name: M\nProtocols:\n- Name: Tag\n  Methods:\n  - Selector: 'readWith:'\n    SwiftName: read(with:)\n";

        for text in [indented, plain] {
            let (_, protocols) = parse_notes(text);
            assert_eq!(protocols.len(), 1, "{text}");
            assert_eq!(protocols[0].members, ["read"], "{text}");
        }
    }

    #[test]
    fn parse_header_ObjectDeclarationMacros_BecomeOsProtocols() {
        let parsed: Vec<Parsed> = parse_header(
            b"NW_OBJECT_DECL(nw_connection);\nNW_SENDABLE_OBJECT_DECL(nw_endpoint);\n\
              NW_OBJECT_DECL_SUBCLASS(nw_special, nw_object);\nSEC_OBJECT_DECL(sec_identity);\nOS_OBJECT_DECL_CLASS(os_thing);\n",
        )
        .into_iter()
        .map(|header| header.parsed)
        .collect();
        let names: Vec<(&str, &str)> =
            parsed.iter().map(|item| (item.name.as_str(), item.parents[0].as_str())).collect();

        assert_eq!(
            names,
            [
                ("OS_nw_connection", "NSObject"),
                ("OS_nw_endpoint", "NSObject"),
                ("OS_nw_special", "OS_nw_object"),
                ("OS_sec_identity", "NSObject"),
            ]
        );
        assert!(parsed.iter().all(|item| item.protocol && item.members.is_empty()));
    }

    #[test]
    fn parse_header_PropertyWithSpacedGetterAndReadonly_KeepsTheGetterAndNoSetter() {
        let members = members_of("@protocol P\n@property (getter = isElement, readonly) BOOL element;\n@end\n");

        assert_eq!(members, ["isElement", "element"]);
    }

    #[test]
    fn parse_header_CoreFoundationTypedefs_AreClassesWithoutTheRefSuffix() {
        let parsed = parse_header(
            b"typedef struct CF_BRIDGED_TYPE(id) CGColor *CGColorRef; /* x */\ntypedef const struct __SecKey *SecKeyRef;\ntypedef int Plain;\ntypedef struct Point Point;\n",
        );

        let names: Vec<String> = parsed.into_iter().map(|header| header.parsed.name).collect();
        assert_eq!(names, ["CGColor", "SecKey"]);
    }

    #[test]
    fn declaresTypes_WithStandaloneImportedTypedefs_KeepsEachHeader() {
        for (text, expected) in [
            ("typedef id<Proto> Proto;", "Proto"),
            ("typedef id /* note; */ <OtherProto> OtherProto;", "OtherProto"),
            ("typedef struct __Color *ColorRef API_AVAILABLE(macos(13.0));", "Color"),
        ] {
            let bytes = text.as_bytes();
            assert!(declares_types(bytes), "{text}");
            let names: Vec<String> = parse_header(bytes).into_iter().map(|header| header.parsed.name).collect();
            assert_eq!(names, [expected]);
        }
        assert!(!declares_types(b"typedef unsigned long Index; extern void use(Index value);"));
    }

    #[test]
    fn clean_WithACrlfDirectiveContinuation_UsesTheWholeCondition() {
        let text = b"#if 1 \\\r\n && 0\r\n@protocol Excluded\r\n@end\r\n\
                     #else\r\n@protocol Included\r\n@end\r\n#endif\r\n";
        let context = Context { macros: &HashMap::new(), target: None };
        let mut cleaned = Vec::new();
        let mut parsed = Vec::new();
        clean(text, &mut cleaned, true, Some(&context), &mut Vec::new(), None);
        parse_cleaned(&cleaned, &mut parsed, &mut Typedefs::default(), &mut Vec::new());

        let names: Vec<_> = parsed.iter().map(|header| header.parsed.name.as_str()).collect();
        assert_eq!(names, ["Included"]);
    }

    #[test]
    fn parse_header_AsyncName_IsAMemberToo() {
        let members = members_of(
            "@protocol P\n- (void)download:(id)d decidePlaceholderPolicy:(id)h WK_SWIFT_ASYNC_NAME(placeholderPolicy(forDownload:));\n\
             - (void)takeSnapshotUsing:(id)c completionHandler:(id)h NS_SWIFT_NAME(takeSnapshot(using:completionHandler:)) WK_SWIFT_ASYNC_NAME(snapshot(using:));\n@end\n",
        );

        assert_eq!(members, ["placeholderPolicy", "download", "snapshot", "takeSnapshot"]);
    }

    #[test]
    fn parse_header_CommentsAndStrings_AreNotRead() {
        let members = members_of(
            "@protocol P\n// - (void)ignored;\n/* - (void)alsoIgnored; @end */\n#define X - (void)macro;\n\
             - (void)real;\n- (void)text:(NSString *)s; // \"@end\"\n@end\n",
        );

        assert_eq!(members, ["real", "text"]);
    }

    #[test]
    fn parse_header_LeadingAcronymAndSelectorType_UseImportedNames() {
        let members =
            members_of("@protocol P\n- (void)URLSession:(id)s task:(id)t;\n- (id)performSelector:(SEL)s;\n@end\n");

        assert_eq!(members, ["urlSession", "perform"]);
    }

    #[test]
    fn parse_header_MethodSelectors_KeepOnlyTheImportedSwiftBaseName() {
        let members = members_of_protocol(
            "@protocol P\n\
             - (void)fetchUserWithID:(id)identifier completionHandler:(void (^)(id))completionHandler;\n\
             - (void)deleteObjectAtIndex:(NSUInteger)index;\n\
             - (BOOL)getThingAndReturnError:(NSError **)error;\n\
             - (BOOL)loadThingWithError:(NSError **)error;\n\
             - (BOOL)readThingError:(NSError **)error;\n\
             - (BOOL)saveData:(id)data error:(NSError **)error;\n\
             - (void)doTheThing:(id)thing NS_SWIFT_NAME(perform(thing:));\n\
             @end\n",
            "P",
        );

        for expected in ["fetchUser", "deleteObject", "getThing", "loadThing", "readThingError", "saveData", "perform"]
        {
            assert!(members.iter().any(|member| member == expected), "{expected} in {members:?}");
        }
        for prefix in [
            "fetch",
            "delete",
            "fetchUserWith",
            "fetchUserWithID",
            "getThingAndReturnError",
            "loadThingWithError",
            "readThing",
        ] {
            assert!(!members.iter().any(|member| member == prefix), "{prefix} in {members:?}");
        }
    }

    #[test]
    fn parse_header_SwiftAsyncAttributes_UseTheirExplicitNamesAndIndices() {
        let members = members_of_protocol(
            "@protocol P\n\
             - (void)updateThing:(id)thing then:(void (^)(void))done extra:(id)value NS_SWIFT_ASYNC(2);\n\
             - (void)writeThing:(void (^)(void))completion __attribute__((swift_async(not_swift_private, 1)));\n\
             - (void)refreshThing:(void (^)(void))completion NS_SWIFT_ASYNC_NAME(reload());\n\
             - (void)getHiddenWithCompletionHandler:(void (^)(void))completion NS_REFINED_FOR_SWIFT_ASYNC(1);\n\
             - (void)getHiddenOtherWithCompletionHandler:(void (^)(void))completion NS_REFINED_FOR_SWIFT_ASYNC(1) NS_SWIFT_ASYNC_NAME(hidden());\n\
             @end\n",
            "P",
        );

        for expected in ["updateThing", "writeThing", "reload"] {
            assert!(members.iter().any(|member| member == expected), "{expected} in {members:?}");
        }
        assert!(!members.iter().any(|member| member == "hidden"), "{members:?}");
    }

    #[test]
    fn parse_header_ExplicitAsyncIndices_ChooseTheIndexedBlockParameter() {
        let members = members_of_protocol(
            "@protocol P\n\
             - (void)getThing:(void (^)(void))h NS_SWIFT_ASYNC(1);\n\
             - (void)getStuff:(int)s then:(void (^)(void))go NS_SWIFT_ASYNC(2);\n\
             - (void)getPair:(void (^)(void))done extra:(int)e NS_SWIFT_ASYNC(1);\n\
             - (void)getUserInfoWithBlock:(void (^)(void))h __attribute__((swift_async(not_swift_private, 1)));\n\
             @end\n",
            "P",
        );

        for expected in ["thing", "stuff", "pair", "userInfo"] {
            assert!(members.iter().any(|member| member == expected), "{expected} in {members:?}");
        }
    }

    #[test]
    fn parse_header_PrivateOrInvalidAsyncIndices_AddNoAsyncNames() {
        let members = members_of_protocol(
            "@protocol P\n\
             - (void)getThing:(void (^)(void))completionHandler NS_REFINED_FOR_SWIFT_ASYNC(1);\n\
             - (void)getStuff:(int)s then:(void (^)(void))go NS_SWIFT_ASYNC(1);\n\
             - (void)getPair:(void (^)(void))done extra:(int)e NS_SWIFT_ASYNC(3);\n\
             - (void)getMore:(void (^)(void))completionHandler NS_SWIFT_DISABLE_ASYNC;\n\
             - (void)getLast:(void (^)(void))completionHandler __attribute__((swift_async( swift_private, 1)));\n\
             @end\n",
            "P",
        );

        for excluded in ["thing", "stuff", "pair", "more", "last"] {
            assert!(!members.iter().any(|member| member == excluded), "{excluded} in {members:?}");
        }
    }

    #[test]
    fn parse_header_TypedefChainsAndCycles_ResolveVoidBlockAliases() {
        let members = members_of_protocol(
            "typedef void (^Base)(void);\ntypedef Base Mid;\ntypedef Mid Top;\n\
             typedef Cycle2 Cycle1;\ntypedef Cycle1 Cycle2;\ntypedef const Top Top2;\n\
             @protocol P\n- (void)getTask:(Top2)completionHandler;\n\
             - (void)getJob:(Mid)completionHandler;\n\
             - (void)getPlan:(Cycle1)completionHandler;\n\
             - (void)getWork:(Plain)completionHandler;\n@end\ntypedef int Plain;\n",
            "P",
        );

        for expected in ["task", "job"] {
            assert!(members.iter().any(|member| member == expected), "{expected} in {members:?}");
        }
        for excluded in ["plan", "work"] {
            assert!(!members.iter().any(|member| member == excluded), "{excluded} in {members:?}");
        }
    }

    #[test]
    fn load_modules_BlockTypedefsAndChainsAcrossHeaders_ResolveAsyncProtocolNames() {
        let directory = std::env::temp_dir().join(format!("regula-headers-typedefs-{}", std::process::id()));
        let foo = directory.join("System/Library/Frameworks/Foo.framework/Headers");
        std::fs::create_dir_all(&foo).unwrap();
        std::fs::write(
            foo.join("Foo.h"),
            "#import <Bar/Bar.h>\n@protocol P\n\
             - (void)getTask:(FooChained)completionHandler;\n\
             - (void)getJob:(BarChained)completionHandler;\n\
             - (void)getWork:(BarHandler)callback NS_SWIFT_ASYNC(1);\n@end\n",
        )
        .unwrap();
        std::fs::write(foo.join("Types.h"), "typedef BarHandler FooChained;\n").unwrap();
        let bar = directory.join("System/Library/SubFrameworks/Bar.framework/Headers");
        std::fs::create_dir_all(&bar).unwrap();
        std::fs::write(bar.join("Bar.h"), "typedef void (^BarHandler)(void);\ntypedef BarHandler BarChained;\n")
            .unwrap();

        let parsed = load_modules(&directory, &["Foo".to_string()], 2);
        let _ = std::fs::remove_dir_all(&directory);
        let members = parsed.iter().find(|item| item.name == "P").map_or(&[][..], |item| item.members.as_slice());

        for expected in ["task", "job", "work"] {
            assert!(members.iter().any(|member| member == expected), "{expected} in {members:?}");
        }
    }

    #[test]
    #[ignore = "a comparison tool: REGULA_DUMP_SDK, REGULA_DUMP_MODULES and REGULA_DUMP_OUT"]
    fn dump_ReadsTheModulesOfAnSdkIntoAFile() {
        let (Some(sdk), Some(modules), Some(out)) = (
            std::env::var_os("REGULA_DUMP_SDK"),
            std::env::var("REGULA_DUMP_MODULES").ok(),
            std::env::var_os("REGULA_DUMP_OUT"),
        ) else {
            return;
        };
        let modules: Vec<String> = modules.split(',').map(str::to_string).collect();
        let lines: Vec<String> = load_modules(Path::new(&sdk), &modules, 4)
            .iter()
            .map(|item| format!("{}\t{}\t{}", if item.protocol { "p" } else { "c" }, item.name, item.members.join(",")))
            .collect();
        std::fs::write(out, lines.join("\n")).unwrap();
    }

    #[test]
    fn load_modules_WithApiNotesAndClashingNames_RenamesToTheSwiftNames() {
        let directory = std::env::temp_dir().join(format!("regula-headers-{}", std::process::id()));
        let headers = directory.join("System/Library/Frameworks/Foo.framework/Headers");
        std::fs::create_dir_all(&headers).unwrap();
        std::fs::write(
            headers.join("Foo.h"),
            "@interface NSThing : NSObject\n@end\n@interface Widget : NSObject\n@end\n@protocol Widget <NSObject>\n- (void)draw;\n@end\n\
             @protocol Other <Widget>\n@end\n@interface NSRoot <NSObject>\n@end\n",
        )
        .unwrap();
        std::fs::write(headers.join("Foo.apinotes"), "---\nName: Foo\nClasses:\n- Name: NSThing\n  SwiftName: Thing\n")
            .unwrap();

        let parsed = load_modules(&directory, &["Foo".to_string()], 2);
        let _ = std::fs::remove_dir_all(&directory);

        let find = |name: &str, protocol: bool| {
            parsed.iter().find(|item| item.name == name && item.protocol == protocol).map(|item| item.parents.clone())
        };
        assert_eq!(find("Thing", false), Some(vec!["NSObject".to_string()]));
        assert_eq!(find("WidgetProtocol", true), Some(vec!["NSObject".to_string()]));
        assert_eq!(find("Other", true), Some(vec!["WidgetProtocol".to_string()]));
        assert_eq!(find("NSRoot", false), Some(vec!["NSObject".to_string()]));
        assert_eq!(find("NSThing", false), None);
    }

    #[test]
    fn read_all_WithTheSamePathAndSizeInTwoSdks_KeepsEachSdksOwnDeclarations() {
        let directory = std::env::temp_dir().join(format!("regula-headers-same-size-{}", std::process::id()));
        for (sdk, name) in [("A.sdk", "Mine"), ("B.sdk", "Your")] {
            let headers = directory.join(sdk).join("System/Library/Frameworks/Foo.framework/Headers");
            std::fs::create_dir_all(&headers).unwrap();
            std::fs::write(headers.join("Foo.h"), format!("@protocol {name} <NSObject>\n- (void)draw;\n@end\n"))
                .unwrap();
        }
        let modules = ["Foo".to_string()];

        let a = directory.join("A.sdk");
        let b = directory.join("B.sdk");
        let mac = "arm64e-apple-macos";
        let mut both =
            read_all(&[(a.as_path(), false, mac, modules.to_vec()), (b.as_path(), false, mac, modules.to_vec())], 4);
        let second = assemble(both.pop().unwrap());
        let first = assemble(both.pop().unwrap());
        let _ = std::fs::remove_dir_all(&directory);

        assert_eq!(first.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["Mine"]);
        assert_eq!(second.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["Your"]);
    }

    #[test]
    fn read_all_ImportedSubFrameworksAndNestedFrameworks_AreReadWithTheModule() {
        let directory = std::env::temp_dir().join(format!("regula-headers-sub-{}", std::process::id()));
        let sdk = directory.join("A.sdk");
        let files = [
            (
                "System/Library/Frameworks/Foo.framework/Headers/Foo.h",
                "#import <Bar/Bar.h>\n@protocol FooP <BarP>\n@end\n",
            ),
            (
                "System/Library/SubFrameworks/Bar.framework/Headers/Bar.h",
                "@protocol BarP <NSObject>\n- (void)ping;\n@end\n",
            ),
            ("System/Library/SubFrameworks/Unused.framework/Headers/Unused.h", "@protocol UnusedP\n@end\n"),
            (
                "System/Library/Frameworks/Foo.framework/Frameworks/Baz.framework/Headers/Baz.h",
                "@protocol BazP\n@end\n",
            ),
        ];
        for (path, text) in files {
            let path = sdk.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        let parsed = load_modules(&sdk, &["Foo".to_string()], 2);
        let _ = std::fs::remove_dir_all(&directory);

        let mut names: Vec<&str> = parsed.iter().map(|item| item.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["BarP", "BazP", "FooP"]);
    }

    #[cfg(unix)]
    #[test]
    fn files_of_AHeaderDirectorySymlinkToAnAncestor_VisitsEachDirectoryOnce() {
        let root = std::env::temp_dir().join(format!("regula-headers-cycle-{}", std::process::id()));
        let sdk = root.join("A.sdk");
        let headers = sdk.join("System/Library/Frameworks/Foo.framework/Headers");
        let nested = headers.join("Nested");
        let extra = root.join("Extra");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(headers.join("Foo.h"), "").unwrap();
        std::fs::write(nested.join("Bar.h"), "").unwrap();
        std::fs::write(extra.join("Extra.h"), "").unwrap();
        std::os::unix::fs::symlink(&headers, nested.join("Loop")).unwrap();
        std::os::unix::fs::symlink(&extra, headers.join("Linked")).unwrap();

        let (mut groups, notes) = files_of(&sdk, false, "Foo");
        let mut expected = [
            (headers.canonicalize().unwrap(), vec![headers.join("Foo.h")]),
            (nested.canonicalize().unwrap(), vec![nested.join("Bar.h")]),
            (extra.canonicalize().unwrap(), vec![headers.join("Linked/Extra.h")]),
        ];
        let _ = std::fs::remove_dir_all(root);

        groups.sort_unstable();
        expected.sort_unstable();
        assert_eq!(groups, expected);
        assert!(notes.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn read_all_AnImportedAliasOfANestedFramework_ReadsItsHeadersOncePerSdk() {
        let directory = std::env::temp_dir().join(format!("regula-headers-nested-alias-{}", std::process::id()));
        let sdk = directory.join("A.sdk");
        let nested = sdk.join("System/Library/Frameworks/Foo.framework/Frameworks/Nested.framework/Headers");
        let alias = sdk.join("System/Library/SubFrameworks/Nested.framework/Headers");
        let imports = sdk.join("System/Library/Frameworks/Foo.framework/Headers/Foo.h");
        let extra = sdk.join("System/Library/SubFrameworks/Extra.framework/Headers/Extra.h");
        for path in [&imports, &extra, &alias, &nested.join("Nested.h")] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        std::fs::write(&imports, "# include <Nested/Nested.h>\n#import <Extra/Extra.h>\n").unwrap();
        std::fs::write(nested.join("Nested.h"), "@protocol NestedP\n@end\n").unwrap();
        std::fs::write(&extra, "@protocol ExtraP\n@end\n").unwrap();
        std::os::unix::fs::symlink(&nested, &alias).unwrap();

        let modules = vec!["Foo".to_string()];
        let mac = "arm64e-apple-macos";
        let reads = read_all(&[(&sdk, false, mac, modules.clone()), (&sdk, false, mac, modules)], 2);
        let _ = std::fs::remove_dir_all(&directory);

        for source in reads {
            let mut parsed: Vec<_> =
                assemble_in_modules(source).into_iter().map(|(header, module)| (header.name, module)).collect();
            parsed.sort_unstable();
            assert_eq!(
                parsed,
                [
                    ("ExtraP".to_string(), crate::module::name_key("Extra")),
                    ("NestedP".to_string(), crate::module::name_key("Foo"))
                ]
            );
        }
    }

    #[test]
    fn read_all_PlatformFrameworks_AreReadLikeTheSdks() {
        let directory = std::env::temp_dir().join(format!("regula-headers-platform-{}", std::process::id()));
        let sdk = directory.join("Developer/SDKs/A.sdk");
        let files = [
            (
                "Developer/Library/Frameworks/XCTest.framework/Headers/XCTestCase.h",
                "#import <XCUIAutomation/XCUIAutomation.h>\n@interface XCTest : NSObject\n@end\n@interface XCTestCase : XCTest <XCUIRemote>\n@end\n\
                 @protocol XCTWaiterDelegate <NSObject>\n- (void)waiter;\n@end\n\
                 @interface XCTestCase (AsynchronousTesting) <XCTWaiterDelegate>\n@end\n\
                 @interface XCTest (Plain)\n@end\n",
            ),
            (
                "Developer/Library/Frameworks/XCUIAutomation.framework/Headers/XCUIAutomation.h",
                "@protocol XCUIRemote <NSObject>\n- (void)press;\n@end\n",
            ),
            ("Developer/Library/Frameworks/Unused.framework/Headers/Unused.h", "@protocol UnusedP\n@end\n"),
        ];
        std::fs::create_dir_all(&sdk).unwrap();
        for (path, text) in files {
            let path = directory.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        let parsed = load_modules(&sdk, &["XCTest".to_string()], 2);
        let _ = std::fs::remove_dir_all(&directory);

        let mut names: Vec<&str> = parsed.iter().map(|item| item.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["XCTWaiterDelegate", "XCTest", "XCTestCase", "XCTestCase", "XCUIRemote"]);
        let mut parents: Vec<&str> = parsed
            .iter()
            .filter(|item| item.name == "XCTestCase")
            .flat_map(|item| item.parents.iter().map(String::as_str))
            .collect();
        parents.sort_unstable();
        assert_eq!(parents, ["XCTWaiterDelegate", "XCTest", "XCUIRemote"]);
    }

    #[test]
    fn read_all_WithConditionalBlocks_FollowsTheTargetsBranches() {
        let directory = std::env::temp_dir().join(format!("regula-headers-conditions-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        let files = [
            (
                "usr/include/TargetConditionals.h",
                "#if defined(__GNUC__)\n\
                 #if __is_target_os(ios) && __is_target_environment(macabi)\n\
                 #define TARGET_OS_IPHONE 1\n#define TARGET_OS_MACCATALYST 1\n#define TARGET_OS_OSX 0\n\
                 #elif __is_target_os(ios)\n\
                 #define TARGET_OS_IPHONE 1\n#define TARGET_OS_MACCATALYST 0\n#define TARGET_OS_OSX 0\n\
                 #else\n\
                 #define TARGET_OS_IPHONE 0\n#define TARGET_OS_MACCATALYST 0\n#define TARGET_OS_OSX 1\n\
                 #endif\n#endif\n",
            ),
            ("System/Library/SubFrameworks/Desktop.framework/Headers/Desktop.h", "@protocol DesktopOnly\n@end\n"),
            (
                "System/Library/Frameworks/Kit.framework/Headers/Kit.h",
                "#if TARGET_OS_OSX || TARGET_OS_MACCATALYST\n\
                 @interface UIResponder (NSTouchBarProvider) <NSTouchBarProvider>\n@end\n\
                 #import <Desktop/Desktop.h>\n\
                 #else\n\
                 @interface UIResponder (Phone) <PhoneProtocol>\n@end\n\
                 #endif\n\
                 #if TARGET_OS_OSX\n@protocol MacOnly\n@end\n#endif\n\
                 #if defined(UNKNOWN_FLAG)\n@protocol Both\n@end\n#else\n@protocol Both2\n@end\n#endif\n",
            ),
        ];
        for (path, text) in files {
            let path = sdk.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        let read = |triple: &str| -> Vec<String> {
            let mut reads = read_all(&[(sdk.as_path(), false, triple, vec!["Kit".to_string()])], 1);
            let mut found: Vec<String> = assemble(reads.pop().unwrap())
                .into_iter()
                .map(|item| format!("{}:{}", item.name, item.parents.join(",")))
                .collect();
            found.sort_unstable();
            found
        };
        let (mac, catalyst, phone) =
            (read("arm64e-apple-macos"), read("arm64e-apple-ios-macabi"), read("arm64e-apple-ios"));
        let _ = std::fs::remove_dir_all(&directory);

        assert_eq!(mac, ["Both2:", "Both:", "DesktopOnly:", "MacOnly:", "UIResponder:NSTouchBarProvider"]);
        assert_eq!(catalyst, ["Both2:", "Both:", "DesktopOnly:", "UIResponder:NSTouchBarProvider"]);
        assert_eq!(phone, ["Both2:", "Both:", "UIResponder:PhoneProtocol"]);
    }

    #[test]
    fn read_all_ForCatalyst_PrefersTheIosSupportHeaders() {
        let directory = std::env::temp_dir().join(format!("regula-headers-support-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        for (path, name) in [
            ("System/Library/Frameworks/Kit.framework/Headers/Kit.h", "MacKit"),
            ("System/iOSSupport/System/Library/Frameworks/Kit.framework/Headers/Kit.h", "PhoneKit"),
        ] {
            let path = sdk.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("@protocol {name}\n@end\n")).unwrap();
        }

        let names = |support: bool| -> Vec<String> {
            let triple = if support { "arm64e-apple-ios-macabi" } else { "arm64e-apple-macos" };
            let mut reads = read_all(&[(sdk.as_path(), support, triple, vec!["Kit".to_string()])], 1);
            assemble(reads.pop().unwrap()).into_iter().map(|item| item.name).collect()
        };
        let (mac, catalyst) = (names(false), names(true));
        let _ = std::fs::remove_dir_all(&directory);

        assert_eq!(mac, ["MacKit"]);
        assert_eq!(catalyst, ["PhoneKit"]);
    }

    #[test]
    fn parse_header_OsObjectsTypedefsOfTheProtocolAndOwnWords_FollowTheSwiftNames() {
        let read = |text: &str| {
            let mut one = Read::default();
            one.headers.extend(parse_header(text.as_bytes()));
            assemble(vec![one])
        };
        let objects = read("OS_OBJECT_DECL(hv_vm_config);\nOS_OBJECT_DECL_SUBCLASS(la_object, object);\n");
        let typedef = read(
            "@protocol NSFileProviderItem <NSObject>\n- (id)itemIdentifier;\n@end\n\
                            typedef id<NSFileProviderItem> NSFileProviderItem;\n",
        );
        let own = read("@protocol IMKTextInput\n- (void)selectInputMode:(NSString *)mode;\n@end\n");

        let names: Vec<&str> = objects.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["OS_hv_vm_config", "OS_la_object"]);
        assert_eq!(objects[1].parents, ["OS_object"]);
        let protocol = typedef.iter().find(|item| item.protocol).unwrap();
        assert_eq!(protocol.name, "NSFileProviderItemProtocol");
        let alias = typedef.iter().find(|item| !item.protocol).unwrap();
        assert_eq!(
            (alias.name.as_str(), alias.parents.as_slice()),
            ("NSFileProviderItem", &["NSFileProviderItemProtocol".to_string()][..])
        );
        assert!(own[0].members.iter().any(|member| member == "selectMode"), "{:?}", own[0].members);
    }

    #[test]
    fn parse_header_PreprocessorLinesAfterCommentsAndContinuations_AreNotRead() {
        let parsed: Vec<String> = parse_header(
            b"  /* lead */ #define A @protocol Hidden\n#define B \\\n@protocol AlsoHidden\n\"@protocol InString\"\n\
              @protocol Kept <NSObject>\n/* @end */ - (void)real; // @end\n@end\n",
        )
        .into_iter()
        .map(|header| format!("{} {:?}", header.parsed.name, header.parsed.members))
        .collect();

        assert_eq!(parsed, ["Kept [\"real\"]"]);
    }

    #[test]
    fn read_all_MacOsAndCatalystSharingMacOsxSdk_EvaluatesEachTargetsMacrosFromOneRead() {
        let directory = std::env::temp_dir().join(format!("regula-headers-shared-sdk-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        let files = [
            (
                "usr/include/TargetConditionals.h",
                "#if defined(__GNUC__)\n\
                 #if __is_target_os(ios) && __is_target_environment(macabi)\n\
                 #define TARGET_OS_MACCATALYST 1\n#define TARGET_OS_OSX 0\n\
                 #else\n\
                 #define TARGET_OS_MACCATALYST 0\n#define TARGET_OS_OSX 1\n\
                 #endif\n#endif\n",
            ),
            (
                "System/Library/Frameworks/Shared.framework/Headers/Shared.h",
                "#if TARGET_OS_OSX\n@protocol MacOnly\n@end\n#endif\n\
                 #if TARGET_OS_MACCATALYST\n@protocol CatalystOnly\n@end\n#endif\n\
                 @protocol Both\n@end\n",
            ),
        ];
        for (path, text) in files {
            let path = sdk.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        let modules = vec!["Shared".to_string()];
        let mut reads = read_all(
            &[
                (sdk.as_path(), false, "arm64e-apple-macos", modules.clone()),
                (sdk.as_path(), true, "arm64e-apple-ios-macabi", modules),
            ],
            2,
        );
        let _ = std::fs::remove_dir_all(&directory);

        let mut catalyst: Vec<String> = assemble(reads.pop().unwrap()).into_iter().map(|item| item.name).collect();
        let mut mac: Vec<String> = assemble(reads.pop().unwrap()).into_iter().map(|item| item.name).collect();
        mac.sort_unstable();
        catalyst.sort_unstable();
        assert_eq!(mac, ["Both", "MacOnly"]);
        assert_eq!(catalyst, ["Both", "CatalystOnly"]);
    }

    #[test]
    fn readAllWith_PreloadedBaseModules_MatchesFullReadWhenExtraModulesAdded() {
        let directory = std::env::temp_dir().join(format!("regula-headers-preload-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        for (path, text) in [
            ("System/Library/Frameworks/Foundation.framework/Headers/Foundation.h", "@protocol NSBase\n@end\n"),
            ("System/Library/Frameworks/Extra.framework/Headers/Extra.h", "@interface EXWidget : NSObject\n@end\n"),
        ] {
            let path = sdk.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let preloaded = preload(&[(sdk.as_path(), false, "arm64e-apple-macos", vec!["Foundation".to_string()])], 1);
        let both = vec!["Foundation".to_string(), "Extra".to_string()];
        let from_preloaded =
            read_all_with(&[(sdk.as_path(), false, "arm64e-apple-macos", both.clone())], Some(preloaded), 1);
        let from_scratch = read_all(&[(sdk.as_path(), false, "arm64e-apple-macos", both)], 1);
        let _ = std::fs::remove_dir_all(&directory);

        let names = |mut reads: Vec<Vec<Read>>| -> Vec<String> {
            let mut out: Vec<String> = assemble(reads.pop().unwrap()).into_iter().map(|item| item.name).collect();
            out.sort_unstable();
            out
        };
        assert_eq!(names(from_preloaded), names(from_scratch));
    }

    #[test]
    fn readAllWith_PreloadedFoundationImportingCoreFoundation_StillLoadsCoreFoundation() {
        let directory = std::env::temp_dir().join(format!("regula-headers-preload-cf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let sdk = directory.join("MacOSX.sdk");
        for (path, text) in [
            (
                "System/Library/Frameworks/Foundation.framework/Headers/Foundation.h",
                "#import <CoreFoundation/CoreFoundation.h>\n@protocol NSBase\n@end\n",
            ),
            (
                "System/Library/Frameworks/CoreFoundation.framework/Headers/CoreFoundation.h",
                "@protocol CFBaseProto\n@end\n",
            ),
        ] {
            let path = sdk.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let preloaded = preload(&[(sdk.as_path(), false, "arm64e-apple-macos", vec!["Foundation".to_string()])], 1);
        let both = vec!["Foundation".to_string(), "CoreFoundation".to_string()];
        let from_preloaded =
            read_all_with(&[(sdk.as_path(), false, "arm64e-apple-macos", both.clone())], Some(preloaded), 1);
        let from_scratch = read_all(&[(sdk.as_path(), false, "arm64e-apple-macos", both)], 1);
        let _ = std::fs::remove_dir_all(&directory);

        let names = |mut reads: Vec<Vec<Read>>| -> Vec<String> {
            let mut out: Vec<String> = assemble(reads.pop().unwrap()).into_iter().map(|item| item.name).collect();
            out.sort_unstable();
            out
        };
        assert_eq!(names(from_preloaded), ["CFBaseProto", "NSBase"]);
        assert_eq!(names(from_scratch), ["CFBaseProto", "NSBase"]);
    }

    #[test]
    fn readAllWith_WhenPreloadedKeysMismatch_FallsBackToFullRead() {
        let directory = std::env::temp_dir().join(format!("regula-headers-mismatch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let mac_sdk = directory.join("MacOSX.sdk");
        let ios_sdk = directory.join("iPhoneOS.sdk");
        for (path, text) in [
            (
                mac_sdk.join("System/Library/Frameworks/Foundation.framework/Headers/Foundation.h"),
                "@protocol MacBase\n@end\n",
            ),
            (
                ios_sdk.join("System/Library/Frameworks/Foundation.framework/Headers/Foundation.h"),
                "@protocol IosBase\n@end\n",
            ),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let preloaded = preload(&[(mac_sdk.as_path(), false, "arm64e-apple-macos", vec!["Foundation".to_string()])], 1);
        let mut reads = read_all_with(
            &[
                (mac_sdk.as_path(), false, "arm64e-apple-macos", vec!["Foundation".to_string()]),
                (ios_sdk.as_path(), false, "arm64-apple-ios", vec!["Foundation".to_string()]),
            ],
            Some(preloaded),
            1,
        );
        let _ = std::fs::remove_dir_all(&directory);

        let ios_names: Vec<String> = assemble(reads.pop().unwrap()).into_iter().map(|item| item.name).collect();
        let mac_names: Vec<String> = assemble(reads.pop().unwrap()).into_iter().map(|item| item.name).collect();
        assert_eq!(mac_names, ["MacBase"]);
        assert_eq!(ios_names, ["IosBase"]);
    }
}
