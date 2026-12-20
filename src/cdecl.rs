use crate::module::qualified_key;
use crate::preprocess::Context;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Default, Debug)]
pub(crate) struct File {
    includes: Vec<Include>,
    statements: Vec<Statement>,
    defines: Vec<Define>,
}

#[derive(Clone, Debug)]
enum CachedTarget {
    Struct,
    Tag(Box<str>),
    Name(Box<str>),
}

#[derive(Clone, Debug)]
struct StmtDecl {
    tags: Box<[Box<str>]>,
    typedefs: Box<[(Box<str>, CachedTarget)]>,
    renamed: Box<[(Box<str>, Box<str>)]>,
    hidden: Box<[Box<str>]>,
}

#[derive(Clone, Debug)]
struct Statement {
    raw: Box<str>,
    words: Box<[(u32, u32)]>,
    fn_count: u32,
    decl: Option<Box<StmtDecl>>,
    ambiguous: bool,
}

impl Statement {
    fn fn_words(&self) -> &[(u32, u32)] {
        &self.words[..self.fn_count as usize]
    }

    fn obj_words(&self) -> &[(u32, u32)] {
        &self.words[self.fn_count as usize..]
    }
}

#[derive(Clone, Debug)]
struct Include {
    spelling: Box<str>,
    quoted: bool,
    next: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Define {
    name: Box<str>,
    function: bool,
    body: Box<str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Note {
    pub(crate) name: Box<str>,
    pub(crate) swift: Option<Box<str>>,
    pub(crate) hidden: bool,
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

#[derive(Clone)]
struct TokenIter<'a> {
    text: &'a [u8],
    at: usize,
}

impl<'a> TokenIter<'a> {
    fn new(text: &'a [u8]) -> Self {
        Self { text, at: 0 }
    }
}

impl<'a> Iterator for TokenIter<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let text = self.text;
        while self.at < text.len() {
            let byte = text[self.at];
            let start = self.at;
            if byte.is_ascii_whitespace() || !byte.is_ascii() {
                self.at += 1;
                continue;
            }
            if is_word_byte(byte) {
                while self.at < text.len()
                    && (is_word_byte(text[self.at]) || (byte.is_ascii_digit() && text[self.at] == b'.'))
                {
                    self.at += 1;
                }
            } else if byte == b'"' || byte == b'\'' {
                self.at += 1;
                while self.at < text.len() && text[self.at] != byte && text[self.at] != b'\n' {
                    self.at += if text[self.at] == b'\\' { 2 } else { 1 };
                }
                self.at = (self.at + 1).min(text.len());
            } else {
                self.at += 1;
            }
            if let Ok(token) = std::str::from_utf8(&text[start..self.at]) {
                return Some(token);
            }
        }
        None
    }
}

fn tokens(text: &[u8]) -> Vec<&str> {
    TokenIter::new(text).collect()
}

fn without_comments(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        match (text[at], text.get(at + 1)) {
            (b'/', Some(b'*')) => {
                at += 2;
                while at + 1 < text.len() && !(text[at] == b'*' && text[at + 1] == b'/') {
                    at += 1;
                }
                at += 2;
                out.push(b' ');
            }
            (b'/', Some(b'/')) => {
                while at < text.len() && text[at] != b'\n' {
                    at += 1;
                }
            }
            (b'\\', Some(b'\n')) => {
                at += 2;
                out.push(b' ');
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

fn is_word(token: &str) -> bool {
    token.bytes().next().is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
}

impl File {
    pub(crate) fn directive(&mut self, keyword: &[u8], rest: &[u8]) {
        match keyword {
            b"include" | b"import" | b"include_next" => {
                let rest = &rest[rest.iter().position(|byte| !byte.is_ascii_whitespace()).unwrap_or(rest.len())..];
                let (quoted, close) = match rest.first() {
                    Some(b'<') => (false, b'>'),
                    Some(b'"') => (true, b'"'),
                    _ => return,
                };
                let Some(end) = rest[1..].iter().position(|&byte| byte == close) else { return };
                if let Ok(spelling) = std::str::from_utf8(&rest[1..=end]) {
                    self.includes.push(Include { spelling: spelling.into(), quoted, next: keyword == b"include_next" });
                }
            }
            b"define" => self.define(rest),
            _ => {}
        }
    }

    fn define(&mut self, rest: &[u8]) {
        let rest = &rest[rest.iter().position(|byte| !byte.is_ascii_whitespace()).unwrap_or(rest.len())..];
        let end = rest.iter().position(|&byte| !is_word_byte(byte)).unwrap_or(rest.len());
        let Ok(name) = std::str::from_utf8(&rest[..end]) else { return };
        if name.is_empty() {
            return;
        }
        let function = rest.get(end) == Some(&b'(');
        let after = if function {
            match rest[end..].iter().position(|&byte| byte == b')') {
                Some(close) => &rest[end + close + 1..],
                None => return,
            }
        } else {
            &rest[end..]
        };
        let cleaned;
        let source = if after.contains(&b'/') || after.contains(&b'\\') {
            cleaned = without_comments(after);
            cleaned.as_slice()
        } else {
            after
        };
        let body = tokens(source);
        let kept = if function {
            body.first() == Some(&"__attribute__")
                || (body.len() == 4 && is_word(body[0]) && body[1] == "(" && body[3] == ")")
        } else {
            body.is_empty()
                || matches!(body[0], "__attribute__" | "struct" | "union" | "{")
                || (body.len() == 1 && is_word(body[0]))
        };
        if !kept {
            return;
        }
        let body = if body.first() == Some(&"{") { "{}".to_string() } else { body.join(" ") };
        self.defines.push(Define { name: name.into(), function, body: body.into() });
    }
}

fn matching(tokens: &[&str], open: usize) -> usize {
    let (left, right) = match tokens[open] {
        "(" => ("(", ")"),
        "[" => ("[", "]"),
        _ => ("{", "}"),
    };
    let mut depth = 0usize;
    for (at, &token) in tokens.iter().enumerate().skip(open) {
        if token == left {
            depth += 1;
        } else if token == right {
            depth -= 1;
            if depth == 0 {
                return at;
            }
        }
    }
    tokens.len()
}

pub(crate) fn scan(text: &[u8], file: &mut File) {
    let mut iter = TokenIter::new(text);
    let mut statement: Vec<&str> = Vec::new();
    while let Some(token) = iter.next() {
        match token {
            "@" => {
                let mut ahead = iter.clone();
                let word = ahead.next().unwrap_or("");
                let forward = {
                    let _ = ahead.next();
                    matches!(ahead.next(), Some(";" | ","))
                };
                if matches!(word, "interface" | "implementation") || (word == "protocol" && !forward) {
                    let _ = iter.next();
                    let mut saw_at = false;
                    for tok in iter.by_ref() {
                        if saw_at && tok == "end" {
                            break;
                        }
                        saw_at = tok == "@";
                    }
                    statement.clear();
                    continue;
                }
                statement.push(token);
            }
            "{" => {
                let length = statement.len();
                if length >= 2
                    && statement[length - 2] == "extern"
                    && statement[length - 1].as_bytes().first() == Some(&b'"')
                {
                    statement.clear();
                    continue;
                }
                let mut depth = 1usize;
                for tok in iter.by_ref() {
                    if tok == "{" {
                        depth += 1;
                    } else if tok == "}" {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                let declares =
                    statement.iter().any(|&word| matches!(word, "struct" | "union" | "enum" | "typedef" | "="));
                let function = !declares && statement.contains(&"(");
                let foreign = statement.iter().any(|&word| matches!(word, "namespace" | "template" | "operator"));
                if function || foreign {
                    statement.clear();
                } else {
                    statement.push("{}");
                }
            }
            "}" => statement.clear(),
            ";" => {
                let candidate = statement.iter().any(|&word| matches!(word, "typedef" | "struct" | "union" | "{}"));
                let foreign = statement.iter().any(|&word| matches!(word, "template" | "namespace" | "operator"));
                if candidate && !foreign {
                    file.statements.push(Statement::parse(&statement));
                }
                statement.clear();
            }
            _ => statement.push(token),
        }
    }
}

pub(crate) fn objc_swift_names(text: &[u8]) -> Vec<(String, String)> {
    let tokens = tokens(text);
    let mut found = Vec::new();
    let mut pending: Option<String> = None;
    let mut at = 0;
    while at < tokens.len() {
        match tokens[at] {
            ";" | "}" => pending = None,
            "NS_SWIFT_NAME" | "CF_SWIFT_NAME" | "swift_name" if tokens.get(at + 1) == Some(&"(") => {
                let close = matching(&tokens, at + 1).min(tokens.len());
                let name: String =
                    tokens[at + 2..close].iter().filter(|token| **token != "#").map(|token| unquoted(token)).collect();
                pending = Some(name);
                at = close + 1;
                continue;
            }
            "@" => match tokens.get(at + 1).copied() {
                Some("interface" | "protocol") => {
                    if let (Some(name), Some(swift)) = (tokens.get(at + 2), pending.take()) {
                        found.push(((*name).to_string(), swift));
                    }
                }
                _ => pending = None,
            },
            _ => {}
        }
        at += 1;
    }
    found
}

#[derive(Clone, PartialEq, Eq)]
enum Meaning {
    Attribute(bool),
    Tokens(Vec<String>),
    Ambiguous,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    SwiftName,
    Hidden,
    Attribute,
}

enum Bodies<'a> {
    One(&'a str),
    Many(Vec<&'a str>),
}

impl<'a> Bodies<'a> {
    fn push(&mut self, body: &'a str) {
        match self {
            Self::One(first) if *first == body => {}
            Self::One(first) => *self = Self::Many(vec![*first, body]),
            Self::Many(list) => {
                if !list.contains(&body) {
                    list.push(body);
                }
            }
        }
    }

    fn as_slice(&self) -> &[&'a str] {
        match self {
            Self::One(first) => std::slice::from_ref(first),
            Self::Many(list) => list.as_slice(),
        }
    }
}

struct Macros<'a> {
    objects: HashMap<&'a str, Bodies<'a>>,
    functions: HashMap<&'a str, Bodies<'a>>,
    meanings: std::cell::RefCell<HashMap<&'a str, Meaning>>,
    calls: std::cell::RefCell<HashMap<&'a str, Call>>,
}

fn hides(tokens: &[&str]) -> bool {
    tokens.contains(&"swift_private")
        || (tokens.contains(&"availability") && tokens.contains(&"swift") && tokens.contains(&"unavailable"))
}

impl<'a> Macros<'a> {
    fn empty() -> Self {
        Self {
            objects: HashMap::new(),
            functions: HashMap::new(),
            meanings: HashMap::new().into(),
            calls: HashMap::new().into(),
        }
    }

    fn of(files: &[&'a File]) -> Self {
        let mut objects: HashMap<&str, Bodies<'a>> = HashMap::new();
        let mut functions: HashMap<&str, Bodies<'a>> = HashMap::new();
        for file in files {
            for define in &file.defines {
                let into = if define.function { &mut functions } else { &mut objects };
                match into.entry(&define.name) {
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(Bodies::One(&define.body));
                    }
                    std::collections::hash_map::Entry::Occupied(mut slot) => {
                        slot.get_mut().push(&define.body);
                    }
                }
            }
        }
        Self { objects, functions, meanings: HashMap::new().into(), calls: HashMap::new().into() }
    }

    fn meaning(&self, name: &str, depth: usize) -> Option<Meaning> {
        if let Some(known) = self.meanings.borrow().get(name) {
            return Some(known.clone());
        }
        let (&name, bodies) = self.objects.get_key_value(name)?;
        if depth > 16 {
            return Some(Meaning::Ambiguous);
        }
        let mut attribute: Option<bool> = None;
        let mut found: Vec<Vec<String>> = Vec::new();
        let mut ambiguous = false;
        for body in bodies.as_slice() {
            let words: Vec<&str> = body.split(' ').filter(|word| !word.is_empty()).collect();
            let meaning = match words.as_slice() {
                [] => Meaning::Attribute(false),
                ["__attribute__", ..] => Meaning::Attribute(hides(&words)),
                [single] if is_word(single) => {
                    self.meaning(single, depth + 1).unwrap_or_else(|| Meaning::Tokens(vec![(*single).to_string()]))
                }
                _ => Meaning::Tokens(words.iter().map(|word| (*word).to_string()).collect()),
            };
            match meaning {
                Meaning::Attribute(hidden) => attribute = Some(attribute.unwrap_or(false) || hidden),
                Meaning::Tokens(tokens) => {
                    if !found.contains(&tokens) {
                        found.push(tokens);
                    }
                }
                Meaning::Ambiguous => ambiguous = true,
            }
        }
        let meaning = match (attribute, found.len(), ambiguous) {
            (_, _, true) => Meaning::Ambiguous,
            (Some(hidden), 0, false) => Meaning::Attribute(hidden),
            (None, 1, false) => Meaning::Tokens(found.remove(0)),
            _ => Meaning::Ambiguous,
        };
        self.meanings.borrow_mut().insert(name, meaning.clone());
        Some(meaning)
    }

    fn call(&self, name: &str, depth: usize) -> Option<Call> {
        if let Some(&known) = self.calls.borrow().get(name) {
            return Some(known);
        }
        let (&name, bodies) = self.functions.get_key_value(name)?;
        let mut call = Call::Attribute;
        for body in bodies.as_slice() {
            let words: Vec<&str> = body.split(' ').collect();
            let one = if words.first() == Some(&"__attribute__") {
                if words.contains(&"swift_name") {
                    Call::SwiftName
                } else if hides(&words) {
                    Call::Hidden
                } else {
                    Call::Attribute
                }
            } else if depth < 16 {
                self.call(words[0], depth + 1).unwrap_or(Call::Attribute)
            } else {
                Call::Attribute
            };
            if one != Call::Attribute {
                call = one;
            }
        }
        self.calls.borrow_mut().insert(name, call);
        Some(call)
    }
}

#[derive(Default)]
struct Read {
    swift: Option<String>,
    hidden: bool,
    ambiguous: bool,
}

fn unquoted(token: &str) -> &str {
    token.trim_matches(|c| c == '"' || c == '#').trim()
}

fn rename(read: &mut Read, name: String) {
    if name.is_empty() {
        read.hidden = true;
    } else {
        read.swift = Some(name);
    }
}

fn attribute_group(group: &[&str], read: &mut Read) {
    for (at, &word) in group.iter().enumerate() {
        if word == "swift_name"
            && group.get(at + 1) == Some(&"(")
            && let Some(name) = group.get(at + 2)
        {
            rename(read, unquoted(name).to_string());
        }
    }
    if hides(group) {
        read.hidden = true;
    }
}

fn expand<'a>(
    statement: &[&'a str],
    macros: &Macros<'_>,
    depth: usize,
    read: &mut Read,
    out: &mut Vec<std::borrow::Cow<'a, str>>,
) {
    let mut at = 0;
    while at < statement.len() {
        let token = statement[at];
        let next = statement.get(at + 1).copied();
        if is_word(token) && next == Some("(") && !matches!(statement.get(at + 2).copied(), Some("*" | "^")) {
            let close = matching(statement, at + 1);
            if close == statement.len() {
                read.ambiguous = true;
                return;
            }
            let group = &statement[at + 2..close];
            if token == "__attribute__" || token == "__declspec" {
                attribute_group(group, read);
            } else if macros.functions.contains_key(token) {
                match macros.call(token, 0) {
                    Some(Call::SwiftName) => {
                        let arguments: Vec<&str> = group.iter().copied().filter(|word| *word != "#").collect();
                        let name = match arguments.as_slice() {
                            [name] => unquoted(name).to_string(),
                            _ => arguments.concat(),
                        };
                        rename(read, name);
                    }
                    Some(Call::Hidden) => read.hidden = true,
                    Some(Call::Attribute) | None => {}
                }
            }
            at = close + 1;
            continue;
        }
        if is_word(token) && macros.objects.contains_key(token) {
            match macros.meaning(token, 0) {
                Some(Meaning::Attribute(hidden)) => read.hidden |= hidden,
                Some(Meaning::Tokens(tokens)) if depth < 8 => {
                    let words: Vec<&str> = tokens.iter().map(String::as_str).collect();
                    let mut nested = Vec::new();
                    expand(&words, macros, depth + 1, read, &mut nested);
                    out.extend(nested.into_iter().map(|token| std::borrow::Cow::Owned(token.into_owned())));
                }
                Some(Meaning::Tokens(_) | Meaning::Ambiguous) => read.ambiguous = true,
                None if !QUALIFIERS.contains(&token) => out.push(std::borrow::Cow::Borrowed(token)),
                None => {}
            }
        } else if !QUALIFIERS.contains(&token) {
            out.push(std::borrow::Cow::Borrowed(token));
        }
        at += 1;
    }
}

enum Target<'a> {
    Struct,
    Tag(std::borrow::Cow<'a, str>),
    Name(std::borrow::Cow<'a, str>),
}

#[derive(Default)]
struct Declared<'a> {
    tags: HashSet<std::borrow::Cow<'a, str>>,
    typedefs: Vec<(std::borrow::Cow<'a, str>, Target<'a>)>,
    renamed: HashMap<std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>>,
    hidden: HashSet<std::borrow::Cow<'a, str>>,
}

impl StmtDecl {
    fn from_declared(declared: Declared<'_>) -> Option<Self> {
        if declared.tags.is_empty()
            && declared.typedefs.is_empty()
            && declared.renamed.is_empty()
            && declared.hidden.is_empty()
        {
            return None;
        }
        let tags = declared.tags.into_iter().map(|tag| tag.into_owned().into_boxed_str()).collect();
        let typedefs = declared
            .typedefs
            .into_iter()
            .map(|(name, target)| {
                let target = match target {
                    Target::Struct => CachedTarget::Struct,
                    Target::Tag(tag) => CachedTarget::Tag(tag.into_owned().into_boxed_str()),
                    Target::Name(other) => CachedTarget::Name(other.into_owned().into_boxed_str()),
                };
                (name.into_owned().into_boxed_str(), target)
            })
            .collect();
        let renamed = declared
            .renamed
            .into_iter()
            .map(|(name, swift)| (name.into_owned().into_boxed_str(), swift.into_owned().into_boxed_str()))
            .collect();
        let hidden = declared.hidden.into_iter().map(|name| name.into_owned().into_boxed_str()).collect();
        Some(Self { tags, typedefs, renamed, hidden })
    }

    fn apply<'a>(&'a self, into: &mut Declared<'a>) {
        for tag in &self.tags {
            into.tags.insert(std::borrow::Cow::Borrowed(tag));
        }
        for (name, target) in &self.typedefs {
            let target = match target {
                CachedTarget::Struct => Target::Struct,
                CachedTarget::Tag(tag) => Target::Tag(std::borrow::Cow::Borrowed(tag)),
                CachedTarget::Name(other) => Target::Name(std::borrow::Cow::Borrowed(other)),
            };
            into.typedefs.push((std::borrow::Cow::Borrowed(name), target));
        }
        for (name, swift) in &self.renamed {
            into.renamed.insert(std::borrow::Cow::Borrowed(name), std::borrow::Cow::Borrowed(swift));
        }
        for name in &self.hidden {
            into.hidden.insert(std::borrow::Cow::Borrowed(name));
        }
    }
}

impl Statement {
    fn parse(words: &[&str]) -> Self {
        let total_len: usize = words.iter().map(|w| w.len()).sum::<usize>() + words.len().saturating_sub(1);
        let mut raw = String::with_capacity(total_len);
        let mut spans: Vec<(u32, u32)> = Vec::with_capacity(words.len());
        let mut overflow = false;
        for (idx, &word) in words.iter().enumerate() {
            if idx > 0 {
                raw.push(' ');
            }
            let Ok(start) = u32::try_from(raw.len()) else {
                overflow = true;
                break;
            };
            raw.push_str(word);
            let Ok(end) = u32::try_from(raw.len()) else {
                overflow = true;
                break;
            };
            spans.push((start, end));
        }
        if overflow {
            return Self {
                raw: words.join(" ").into_boxed_str(),
                words: Box::new([]),
                fn_count: 0,
                decl: None,
                ambiguous: true,
            };
        }
        let mut obj_words: Vec<(u32, u32)> = Vec::new();
        let mut fn_words: Vec<(u32, u32)> = Vec::new();
        let mut ambiguous = false;
        let mut at = 0;
        while at < words.len() {
            let token = words[at];
            let next = words.get(at + 1).copied();
            if is_word(token) && next == Some("(") && !matches!(words.get(at + 2).copied(), Some("*" | "^")) {
                let close = matching(words, at + 1);
                if close == words.len() {
                    ambiguous = true;
                    break;
                }
                if token != "__attribute__" && token != "__declspec" {
                    let span = spans[at];
                    if !fn_words.iter().any(|&(s, e)| &raw[s as usize..e as usize] == token) {
                        fn_words.push(span);
                    }
                }
                at = close + 1;
                continue;
            }
            if is_word(token) {
                let span = spans[at];
                if !obj_words.iter().any(|&(s, e)| &raw[s as usize..e as usize] == token) {
                    obj_words.push(span);
                }
            }
            at += 1;
        }
        let decl = if ambiguous {
            None
        } else {
            let empty = Macros::empty();
            let mut read = Read::default();
            let mut expanded = Vec::new();
            expand(words, &empty, 0, &mut read, &mut expanded);
            if read.ambiguous {
                ambiguous = true;
                None
            } else {
                let mut declared = Declared::default();
                interpret(&expanded, &read, &mut declared);
                StmtDecl::from_declared(declared).map(Box::new)
            }
        };
        let fn_count = u32::try_from(fn_words.len()).unwrap_or(u32::MAX);
        fn_words.extend(obj_words);
        Self { raw: raw.into_boxed_str(), words: fn_words.into_boxed_slice(), fn_count, decl, ambiguous }
    }
}

fn declarators<'a, 'b>(
    tokens: &'b [std::borrow::Cow<'a, str>],
) -> impl Iterator<Item = std::borrow::Cow<'a, str>> + 'b {
    tokens.split(|token| token.as_ref() == ",").filter_map(|part| match part {
        [name] if is_word(name) => Some(name.clone()),
        _ => None,
    })
}

const QUALIFIERS: [&str; 4] = ["const", "volatile", "extern", "static"];

fn interpret<'a>(tokens: &[std::borrow::Cow<'a, str>], read: &Read, into: &mut Declared<'a>) {
    let typedef = tokens.iter().position(|token| token.as_ref() == "typedef");
    let start = typedef.map_or_else(
        || tokens.iter().position(|token| matches!(token.as_ref(), "struct" | "union")),
        |at| Some(at + 1),
    );
    let Some(start) = start else { return };
    let rest = &tokens[start..];
    let track = read.hidden || read.swift.is_some();
    let mut named: Vec<std::borrow::Cow<'a, str>> = Vec::new();
    match rest.first().map(std::borrow::Cow::as_ref) {
        Some("struct" | "union") => {
            let after = &rest[1..];
            let body = after.iter().position(|token| token.as_ref() == "{}");
            let before = body.map_or(after, |at| &after[..at]);
            if before.iter().any(|token| token.as_ref() == ":") {
                return;
            }
            match body {
                Some(at) => {
                    let tag = match before {
                        [] => None,
                        [tag] if is_word(tag) => Some(tag.clone()),
                        _ => return,
                    };
                    if let Some(tag) = tag {
                        if track {
                            named.push(tag.clone());
                        }
                        into.tags.insert(tag);
                    }
                    if typedef.is_some() {
                        for name in declarators(&after[at + 1..]) {
                            if track {
                                named.push(name.clone());
                            }
                            into.typedefs.push((name, Target::Struct));
                        }
                    }
                }
                None if typedef.is_some() => {
                    let words = after.iter().take_while(|token| is_word(token)).count();
                    if words != 2 {
                        return;
                    }
                    let tag = &after[0];
                    for name in declarators(&after[1..]) {
                        if track {
                            named.push(name.clone());
                        }
                        into.typedefs.push((name, Target::Tag(tag.clone())));
                    }
                }
                None => return,
            }
        }
        Some(first) if typedef.is_some() && is_word(first) && first != "enum" => {
            let first = &rest[0];
            for name in declarators(&rest[1..]) {
                if track {
                    named.push(name.clone());
                }
                into.typedefs.push((name, Target::Name(first.clone())));
            }
        }
        _ => return,
    }
    if read.hidden {
        into.hidden.extend(named);
    } else if let (Some(swift), Some(name)) = (&read.swift, named.pop()) {
        into.renamed.insert(name, std::borrow::Cow::Owned(swift.clone()));
    }
}

fn is_struct(name: &str, declared: &Declared<'_>, aliases: &HashMap<&str, &Target<'_>>, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    match aliases.get(name) {
        Some(Target::Struct) => true,
        Some(Target::Tag(tag)) => declared.tags.contains(tag.as_ref()),
        Some(Target::Name(other)) => is_struct(other, declared, aliases, depth + 1),
        None => false,
    }
}

fn names_of(files: &[&File], notes: &[Note]) -> Vec<u64> {
    if files.iter().all(|file| file.statements.is_empty()) {
        return Vec::new();
    }
    let macros = Macros::of(files);
    let mut declared = Declared::default();
    let mut words = Vec::new();
    let mut expanded = Vec::new();
    for file in files {
        for statement in &file.statements {
            let needs_macro = statement.ambiguous
                || statement
                    .fn_words()
                    .iter()
                    .any(|&(s, e)| macros.functions.contains_key(&statement.raw[s as usize..e as usize]))
                || statement
                    .obj_words()
                    .iter()
                    .any(|&(s, e)| macros.objects.contains_key(&statement.raw[s as usize..e as usize]));
            if !needs_macro {
                if let Some(decl) = &statement.decl {
                    decl.apply(&mut declared);
                }
                continue;
            }
            words.clear();
            words.extend(statement.raw.split(' ').filter(|word| !word.is_empty()));
            let mut read = Read::default();
            expanded.clear();
            expand(&words, &macros, 0, &mut read, &mut expanded);
            if !read.ambiguous {
                interpret(&expanded, &read, &mut declared);
            }
        }
    }
    let mut ambiguous: HashSet<&str> = HashSet::new();
    let mut aliases: HashMap<&str, &Target<'_>> = HashMap::new();
    for (name, target) in &declared.typedefs {
        if let Some(known) = aliases.insert(name.as_ref(), target) {
            let same = match (known, target) {
                (Target::Struct, Target::Struct) => true,
                (Target::Tag(left), Target::Tag(right)) | (Target::Name(left), Target::Name(right)) => left == right,
                _ => false,
            };
            if !same {
                ambiguous.insert(name.as_ref());
            }
        }
    }
    let renamed: HashMap<&str, &Note> = notes.iter().map(|note| (&*note.name, note)).collect();
    let mut keys = Vec::new();
    let mut add = |name: &str| {
        if declared.hidden.contains(name) {
            return;
        }
        match renamed.get(name) {
            Some(note) if note.hidden => {}
            Some(Note { swift: Some(swift), .. }) => keys.push(qualified_key(swift)),
            _ => keys.push(qualified_key(declared.renamed.get(name).map_or(name, std::borrow::Cow::as_ref))),
        }
    };
    for tag in &declared.tags {
        add(tag.as_ref());
    }
    for name in aliases.keys() {
        if !ambiguous.contains(name) && is_struct(name, &declared, &aliases, 0) {
            add(name);
        }
    }
    keys.sort_unstable();
    keys.dedup();
    keys.shrink_to_fit();
    keys
}

#[derive(Default, Clone)]
struct Module {
    explicit: bool,
    exports: bool,
    umbrella: Option<PathBuf>,
    headers: Vec<(PathBuf, bool)>,
    excluded: Vec<PathBuf>,
    inferred: Option<bool>,
    children: Vec<Module>,
    externs: Vec<PathBuf>,
    name: String,
}

fn attach(modules: &mut [Module], depth: usize) {
    for module in modules {
        for path in std::mem::take(&mut module.externs) {
            if depth < 8
                && let Ok(text) = std::fs::read(&path)
                && let Some(directory) = path.parent()
            {
                let (found, _) = parse_at(&text, directory, depth + 1);
                module.children.extend(found);
            }
        }
        attach(&mut module.children, depth + 1);
    }
}

struct Parser<'t> {
    tokens: Vec<&'t str>,
    at: usize,
}

impl<'t> Parser<'t> {
    fn peek(&self) -> &'t str {
        self.tokens.get(self.at).copied().unwrap_or("")
    }

    fn next(&mut self) -> &'t str {
        let token = self.peek();
        self.at += 1;
        token
    }

    fn skip_attributes(&mut self) {
        while self.peek() == "[" {
            while self.at < self.tokens.len() && self.next() != "]" {}
        }
    }

    fn skip_block(&mut self) {
        if self.peek() == "{" {
            let close = matching(&self.tokens, self.at);
            self.at = close + 1;
        }
    }

    fn module(&mut self, directory: &Path, explicit: bool) -> Option<Module> {
        let mut module = Module { explicit, ..Module::default() };
        let name = self.next();
        if name == "*" {
            module.name = "*".to_string();
        } else {
            module.name = name.to_string();
            while self.peek() == "." {
                self.at += 1;
                module.name.push('.');
                module.name.push_str(self.next());
            }
        }
        self.skip_attributes();
        if self.next() != "{" {
            return None;
        }
        while self.at < self.tokens.len() {
            match self.next() {
                "}" => return Some(module),
                "extern" => {
                    if self.next() == "module" {
                        self.at += 1;
                        module.externs.push(directory.join(unquoted(self.next())));
                    }
                }
                "explicit" => {
                    let mut word = self.next();
                    if word == "framework" {
                        word = self.next();
                    }
                    if word == "module"
                        && let Some(child) = self.module(directory, true)
                    {
                        module.children.push(child);
                    }
                }
                "framework" => {
                    if self.next() == "module"
                        && let Some(child) = self.module(directory, false)
                    {
                        module.children.push(child);
                    }
                }
                "module" => {
                    if let Some(child) = self.module(directory, false) {
                        if child.name == "*" {
                            module.inferred = Some(child.exports);
                        } else {
                            module.children.push(child);
                        }
                    }
                }
                "export" => {
                    if self.next() == "*" {
                        module.exports = true;
                    }
                }
                "umbrella" => {
                    if self.peek() == "header" {
                        self.at += 1;
                        let path = directory.join(unquoted(self.next()));
                        module.umbrella = Some(path);
                    } else {
                        self.at += 1;
                    }
                    self.skip_block();
                }
                "exclude" => {
                    if self.next() == "header" {
                        module.excluded.push(directory.join(unquoted(self.next())));
                    }
                    self.skip_block();
                }
                "private" | "textual" | "header" => {
                    let mut textual = false;
                    let mut word = self.tokens[self.at - 1];
                    while word != "header" && self.at < self.tokens.len() {
                        textual |= word == "textual";
                        word = self.next();
                    }
                    module.headers.push((directory.join(unquoted(self.next())), textual));
                    self.skip_block();
                }
                "{" => {
                    self.at -= 1;
                    self.skip_block();
                }
                _ => {}
            }
        }
        Some(module)
    }

    fn top(&mut self, directory: &Path, into: &mut Vec<Module>, externs: &mut Vec<(String, PathBuf)>) {
        while self.at < self.tokens.len() {
            match self.next() {
                "extern" => {
                    if self.next() == "module" {
                        let name = self.next().to_string();
                        let file = directory.join(unquoted(self.next()));
                        externs.push((name, file));
                    }
                }
                "module" => {
                    if let Some(module) = self.module(directory, false) {
                        into.push(module);
                    }
                }
                "explicit" | "framework" => {}
                _ => {}
            }
        }
    }
}

fn parse_map(text: &[u8], directory: &Path) -> (Vec<Module>, Vec<(String, PathBuf)>) {
    parse_at(text, directory, 0)
}

fn parse_at(text: &[u8], directory: &Path, depth: usize) -> (Vec<Module>, Vec<(String, PathBuf)>) {
    let cleaned = without_comments(text);
    let mut parser = Parser { tokens: tokens(&cleaned), at: 0 };
    let mut modules = Vec::new();
    let mut externs = Vec::new();
    parser.top(directory, &mut modules, &mut externs);
    attach(&mut modules, depth);
    (modules, externs)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Exports,
    Closed,
    Textual,
}

#[derive(Default)]
struct Owners {
    listed: HashMap<PathBuf, Owner>,
    umbrellas: Vec<(PathBuf, Owner)>,
}

impl Owners {
    fn add(&mut self, module: &Module, framework_headers: Option<&Path>) {
        let own = if module.exports { Owner::Exports } else { Owner::Closed };
        for (path, textual) in &module.headers {
            self.listed.insert(path.clone(), if *textual { Owner::Textual } else { own });
        }
        for path in &module.excluded {
            self.listed.insert(path.clone(), Owner::Textual);
        }
        if let Some(umbrella) = &module.umbrella {
            self.listed.insert(umbrella.clone(), own);
            if let Some(directory) = framework_headers.or_else(|| umbrella.parent()) {
                let inferred = match module.inferred {
                    Some(true) => Owner::Exports,
                    Some(false) => Owner::Closed,
                    None => own,
                };
                self.umbrellas.push((directory.to_path_buf(), inferred));
            }
        }
        for child in &module.children {
            self.add(child, framework_headers);
        }
    }

    fn owner(&self, path: &Path) -> Option<Owner> {
        if let Some(&owner) = self.listed.get(path) {
            return Some(owner);
        }
        self.umbrellas.iter().find(|(directory, _)| path.starts_with(directory)).map(|&(_, owner)| owner)
    }
}

fn root_headers(module: &Module, into: &mut Vec<PathBuf>) {
    if let Some(umbrella) = &module.umbrella {
        into.push(umbrella.clone());
    }
    into.extend(module.headers.iter().filter(|(_, textual)| !textual).map(|(path, _)| path.clone()));
    for child in module.children.iter().filter(|child| !child.explicit) {
        root_headers(child, into);
    }
}

pub(crate) struct Sdk<'a> {
    pub(crate) root: &'a Path,
    pub(crate) support: bool,
    pub(crate) platform: Option<PathBuf>,
    pub(crate) macros: &'a HashMap<Vec<u8>, i64>,
}

#[derive(Clone, Copy)]
enum EntryKind {
    File,
    Symlink,
}

#[derive(Default)]
struct DirEntries {
    exact: HashMap<std::ffi::OsString, EntryKind>,
    #[cfg(target_os = "macos")]
    lower: Option<HashMap<String, EntryKind>>,
}

type ResolvedInclude = Option<(PathBuf, bool)>;
type QuotedInclude = (PathBuf, Box<str>);

#[derive(Default)]
struct Maps {
    frameworks: HashMap<String, Vec<PathBuf>>,
    owners: Owners,
    include_externs: Option<HashMap<String, PathBuf>>,
    usr_modules: HashMap<String, Vec<PathBuf>>,
    directories: HashSet<PathBuf>,
    framework_dirs: HashMap<String, Option<PathBuf>>,
    resolved_system: HashMap<Box<str>, ResolvedInclude>,
    resolved_quoted: HashMap<QuotedInclude, ResolvedInclude>,
    dir_entries: HashMap<PathBuf, DirEntries>,
}

impl Maps {
    fn has_file(&mut self, path: &Path) -> bool {
        if path.components().any(|component| matches!(component, std::path::Component::ParentDir)) {
            return path.is_file();
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        if !self.dir_entries.contains_key(parent) {
            let mut entries = DirEntries::default();
            if let Ok(read) = std::fs::read_dir(parent) {
                for entry in read.flatten() {
                    if let Ok(kind) = entry.file_type() {
                        let mapped = if kind.is_file() {
                            Some(EntryKind::File)
                        } else if kind.is_symlink() {
                            Some(EntryKind::Symlink)
                        } else {
                            None
                        };
                        if let Some(mapped) = mapped {
                            entries.exact.insert(entry.file_name(), mapped);
                        }
                    }
                }
            }
            self.dir_entries.insert(parent.to_path_buf(), entries);
        }
        let Some(entries) = self.dir_entries.get_mut(parent) else { return false };
        let found = entries.exact.get(name).copied();
        #[cfg(target_os = "macos")]
        let found = found.or_else(|| {
            let needle = name.to_str()?;
            let lower = entries.lower.get_or_insert_with(|| {
                entries
                    .exact
                    .iter()
                    .filter_map(|(file_name, &kind)| Some((file_name.to_str()?.to_ascii_lowercase(), kind)))
                    .collect()
            });
            if needle.bytes().any(|byte| byte.is_ascii_uppercase()) {
                lower.get(&needle.to_ascii_lowercase()).copied()
            } else {
                lower.get(needle).copied()
            }
        });
        match found {
            Some(EntryKind::File) => true,
            Some(EntryKind::Symlink) => path.is_file(),
            None => false,
        }
    }
}

impl Sdk<'_> {
    fn framework_dirs(&self, name: &str) -> Vec<PathBuf> {
        let own = self.root.join(format!("System/Library/Frameworks/{name}.framework"));
        let support = self.root.join(format!("System/iOSSupport/System/Library/Frameworks/{name}.framework"));
        let sub = self.root.join(format!("System/Library/SubFrameworks/{name}.framework"));
        let (first, second) = if self.support { (support, own) } else { (own, support) };
        let mut found = vec![first, second, sub];
        if let Some(platform) = &self.platform {
            found.push(platform.join(format!("{name}.framework")));
        }
        found
    }

    fn framework(&self, maps: &mut Maps, name: &str) -> Option<PathBuf> {
        if let Some(found) = maps.framework_dirs.get(name) {
            return found.clone();
        }
        let found = self.framework_dirs(name).into_iter().find(|path| path.join("Headers").is_dir());
        maps.framework_dirs.insert(name.to_string(), found.clone());
        found
    }

    fn usr_include(&self) -> PathBuf {
        self.root.join("usr/include")
    }

    fn resolve(&self, maps: &mut Maps, include: &Include, from: &Path) -> Option<PathBuf> {
        let found = if include.quoted && !include.next {
            let parent = from.parent()?;
            let key = (parent.to_path_buf(), include.spelling.clone());
            match maps.resolved_quoted.get(&key) {
                Some(found) => found.clone(),
                None => {
                    let found = self.resolve_uncached(maps, Some(parent), &include.spelling);
                    maps.resolved_quoted.insert(key, found.clone());
                    found
                }
            }
        } else {
            match maps.resolved_system.get(include.spelling.as_ref()) {
                Some(found) => found.clone(),
                None => {
                    let found = self.resolve_uncached(maps, None, &include.spelling);
                    maps.resolved_system.insert(include.spelling.clone(), found.clone());
                    found
                }
            }
        };
        let (path, usr) = found?;
        (!usr || path != from).then_some(path)
    }

    fn resolve_uncached(&self, maps: &mut Maps, parent: Option<&Path>, spelling: &str) -> Option<(PathBuf, bool)> {
        if let Some(parent) = parent {
            let local = parent.join(spelling);
            if maps.has_file(&local) {
                return Some((local, false));
            }
        }
        if let Some((framework, rest)) = spelling.split_once('/')
            && let Some(directory) = self.framework(maps, framework)
        {
            let path = directory.join("Headers").join(rest);
            if maps.has_file(&path) {
                return Some((path, false));
            }
        }
        let path = self.usr_include().join(spelling);
        maps.has_file(&path).then_some((path, true))
    }

    fn framework_of(path: &Path) -> Option<(&str, &Path)> {
        let mut current = path.parent()?;
        loop {
            if current.extension().is_some_and(|extension| extension == "framework") {
                let name = current.file_stem()?.to_str()?;
                return Some((name, current));
            }
            current = current.parent()?;
        }
    }

    fn load_framework(&self, maps: &mut Maps, name: &str, directory: &Path) {
        if maps.frameworks.contains_key(name) {
            return;
        }
        let headers = directory.join("Headers");
        let mut roots = Vec::new();
        if let Ok(text) = std::fs::read(directory.join("Modules/module.modulemap")) {
            let (modules, _) = parse_map(&text, &headers);
            for module in &modules {
                maps.owners.add(module, Some(&headers));
                if module.name == name {
                    root_headers(module, &mut roots);
                }
            }
        }
        maps.frameworks.insert(name.to_string(), roots);
    }

    fn load_include(&self, maps: &mut Maps) {
        if maps.include_externs.is_some() {
            return;
        }
        let directory = self.usr_include();
        let mut externs = HashMap::new();
        let mut pending = vec![directory.join("module.modulemap")];
        while let Some(path) = pending.pop() {
            let Ok(text) = std::fs::read(&path) else { continue };
            let base = path.parent().map_or_else(|| directory.clone(), Path::to_path_buf);
            let (found, more) = parse_map(&text, &base);
            for module in &found {
                maps.owners.add(module, None);
                let mut roots = Vec::new();
                root_headers(module, &mut roots);
                maps.usr_modules.insert(module.name.clone(), roots);
            }
            for (name, file) in more {
                if !externs.contains_key(&name) && !externs.values().any(|known| *known == file) {
                    pending.push(file.clone());
                }
                externs.insert(name, file);
            }
        }
        maps.directories.insert(directory);
        maps.include_externs = Some(externs);
    }

    fn load_directory(&self, maps: &mut Maps, path: &Path) {
        let top = self.usr_include();
        let mut current = path.parent();
        while let Some(directory) = current {
            if !directory.starts_with(&top) || !maps.directories.insert(directory.to_path_buf()) {
                break;
            }
            let map_path = directory.join("module.modulemap");
            if maps.has_file(&map_path)
                && let Ok(text) = std::fs::read(&map_path)
            {
                let (found, _) = parse_map(&text, directory);
                for module in &found {
                    maps.owners.add(module, None);
                    let mut roots = Vec::new();
                    root_headers(module, &mut roots);
                    maps.usr_modules.insert(module.name.clone(), roots);
                }
            }
            current = directory.parent();
        }
    }

    fn follows(&self, maps: &mut Maps, path: &Path) -> bool {
        match Self::framework_of(path) {
            Some((name, directory)) => self.load_framework(maps, name, directory),
            None => {
                self.load_include(maps);
                self.load_directory(maps, path);
            }
        }
        maps.owners.owner(path).is_none_or(|owner| owner != Owner::Closed)
    }

    fn roots(&self, maps: &mut Maps, names: &[String], imports: &[u64]) -> Vec<PathBuf> {
        self.load_include(maps);
        let mut found = Vec::new();
        let mut wanted: Vec<String> = names.to_vec();
        if let Some(externs) = &maps.include_externs {
            wanted.extend(
                externs
                    .keys()
                    .filter(|name| imports.contains(&crate::module::fold(crate::module::FNV_OFFSET, name)))
                    .cloned(),
            );
        }
        wanted.sort_unstable();
        wanted.dedup();
        for name in &wanted {
            if let Some(directory) = self.framework(maps, name) {
                self.load_framework(maps, name, &directory);
                if let Some(roots) = maps.frameworks.get(name) {
                    found.extend(roots.iter().cloned());
                }
            } else if let Some(roots) = maps.usr_modules.get(name) {
                found.extend(roots.iter().cloned());
            }
        }
        found
    }
}

const KEPT: usize = 1 << 16;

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
                    .max(buffer.len() * 2)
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

fn read_one(path: &Path, context: &Context<'_>, buffer: &mut Vec<u8>, cleaned: &mut Vec<u8>) -> File {
    let mut file = File::default();
    if buffer.len() > KEPT {
        *buffer = Vec::new();
    }
    if cleaned.capacity() > KEPT {
        *cleaned = Vec::new();
    }
    let Some(length) = read_whole(path, buffer) else { return file };
    crate::headers::clean_into(&buffer[..length], cleaned, context, &mut file);
    scan(cleaned, &mut file);
    file
}

struct CachedFile {
    file: std::sync::Arc<File>,
    edges: Box<[usize]>,
    framework_note: Option<(Box<str>, PathBuf)>,
}

#[derive(Default)]
pub(crate) struct Cache {
    maps: Maps,
    path_to_id: HashMap<PathBuf, usize>,
    paths: Vec<PathBuf>,
    entries: Vec<Option<CachedFile>>,
    notes: HashMap<PathBuf, Vec<Note>>,
    framework_notes: HashMap<PathBuf, Option<(Box<str>, PathBuf)>>,
    notes_seeded: bool,
    usr_notes_checked: HashSet<String>,
    usr_notes: Vec<(String, Vec<Note>)>,
}

impl Cache {
    pub(crate) fn seed_notes(&mut self, notes: &HashMap<PathBuf, Vec<Note>>) {
        if self.notes_seeded {
            return;
        }
        self.notes_seeded = true;
        for (path, parsed) in notes {
            self.notes.entry(path.clone()).or_insert_with(|| parsed.clone());
        }
    }

    fn intern(&mut self, path: PathBuf) -> usize {
        if let Some(&id) = self.path_to_id.get(&path) {
            return id;
        }
        let id = self.paths.len();
        self.path_to_id.insert(path.clone(), id);
        self.paths.push(path);
        self.entries.push(None);
        id
    }

    fn framework_note_for(&mut self, path: &Path) -> Option<(Box<str>, PathBuf)> {
        let (name, directory) = Sdk::framework_of(path)?;
        if let Some(found) = self.framework_notes.get(directory) {
            return found.clone();
        }
        let note_path = directory.join("Headers").join(format!("{name}.apinotes"));
        let found =
            (!cached_notes(&mut self.notes, &mut self.maps, &note_path).is_empty()).then(|| (name.into(), note_path));
        self.framework_notes.insert(directory.to_path_buf(), found.clone());
        found
    }

    fn sync_usr_notes(&mut self, sdk: &Sdk<'_>) {
        if self.maps.usr_modules.len() == self.usr_notes_checked.len() {
            return;
        }
        let usr = sdk.usr_include();
        let pending: Vec<String> =
            self.maps.usr_modules.keys().filter(|name| !self.usr_notes_checked.contains(*name)).cloned().collect();
        for name in pending {
            if self.usr_notes_checked.insert(name.clone()) {
                let note_path = usr.join(format!("{name}.apinotes"));
                let parsed = cached_notes(&mut self.notes, &mut self.maps, &note_path);
                if !parsed.is_empty() {
                    self.usr_notes.push((name, parsed.to_vec()));
                }
            }
        }
    }
}

pub(crate) fn externs_cached(sdk: &Sdk<'_>, cache: &mut Cache) -> Vec<String> {
    sdk.load_include(&mut cache.maps);
    cache.maps.include_externs.as_ref().map(|externs| externs.keys().cloned().collect()).unwrap_or_default()
}

fn cached_notes<'a>(cache: &'a mut HashMap<PathBuf, Vec<Note>>, maps: &mut Maps, path: &Path) -> &'a [Note] {
    if !cache.contains_key(path) {
        let mut parsed = Vec::new();
        if maps.has_file(path)
            && let Ok(text) = std::fs::read_to_string(path)
        {
            crate::headers::parse_notes_into(&text, &mut Vec::new(), &mut Vec::new(), &mut parsed);
        }
        cache.insert(path.to_path_buf(), parsed);
    }
    cache.get(path).map_or(&[], Vec::as_slice)
}

fn store_loaded(sdk: &Sdk<'_>, cache: &mut Cache, id: usize, mut file: File) -> Box<[usize]> {
    let path = cache.paths[id].clone();
    let edge_paths: Vec<PathBuf> = if sdk.follows(&mut cache.maps, &path) {
        file.includes.iter().filter_map(|include| sdk.resolve(&mut cache.maps, include, &path)).collect()
    } else {
        Vec::new()
    };
    file.includes = Vec::new();
    file.statements.shrink_to_fit();
    file.defines.shrink_to_fit();
    let edges: Box<[usize]> = edge_paths.into_iter().map(|edge| cache.intern(edge)).collect();
    let framework_note = cache.framework_note_for(&path);
    cache.entries[id] = Some(CachedFile { file: std::sync::Arc::new(file), edges: edges.clone(), framework_note });
    edges
}

fn collect_missing(cache: &Cache, starts: &[usize], visited: &mut Vec<bool>, missing: &mut Vec<(usize, PathBuf)>) {
    let mut stack = starts.to_vec();
    while let Some(id) = stack.pop() {
        if visited.len() <= id {
            visited.resize(cache.paths.len().max(id + 1), false);
        }
        if visited[id] {
            continue;
        }
        visited[id] = true;
        match &cache.entries[id] {
            Some(entry) => stack.extend_from_slice(&entry.edges),
            None => missing.push((id, cache.paths[id].clone())),
        }
    }
}

pub(crate) fn collect_cached(
    sdk: &Sdk<'_>,
    cache: &mut Cache,
    names: &[String],
    imports: &[u64],
    jobs: usize,
) -> (Vec<std::sync::Arc<File>>, Vec<Note>) {
    let context = Context { macros: sdk.macros, target: None };
    let roots = sdk.roots(&mut cache.maps, names, imports);
    let root_ids: Vec<usize> = roots.into_iter().map(|path| cache.intern(path)).collect();
    let mut visited: Vec<bool> = vec![false; cache.paths.len()];
    let mut to_load: Vec<(usize, PathBuf)> = Vec::new();
    collect_missing(cache, &root_ids, &mut visited, &mut to_load);
    if !to_load.is_empty() {
        if jobs < 2 {
            let mut buffer = Vec::new();
            let mut cleaned = Vec::new();
            let mut queue = std::collections::VecDeque::from(to_load);
            let mut more = Vec::new();
            while let Some((id, path)) = queue.pop_front() {
                crate::panic_probe::at("sdk-c", "");
                let began = crate::stages::begin();
                let file = read_one(&path, &context, &mut buffer, &mut cleaned);
                crate::stages::work(crate::stages::Stage::SdkC, began);
                let edges = store_loaded(sdk, cache, id, file);
                collect_missing(cache, &edges, &mut visited, &mut more);
                queue.extend(more.drain(..));
            }
        } else {
            struct Alarm<'a>(&'a std::sync::mpsc::Sender<Option<(usize, File)>>);
            impl Drop for Alarm<'_> {
                fn drop(&mut self) {
                    if std::thread::panicking() {
                        let _ = self.0.send(None);
                    }
                }
            }
            struct CloseQueue<'a>(
                &'a std::sync::Mutex<(std::collections::VecDeque<(usize, PathBuf)>, bool)>,
                &'a std::sync::Condvar,
            );
            impl Drop for CloseQueue<'_> {
                fn drop(&mut self) {
                    {
                        let mut guard = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        guard.1 = true;
                        guard.0.clear();
                    }
                    self.1.notify_all();
                }
            }
            let max_workers = jobs.min(8);
            let mut in_flight = to_load.len();
            let queue = std::sync::Mutex::new((std::collections::VecDeque::from(to_load), false));
            let notify = std::sync::Condvar::new();
            let (tx, rx) = std::sync::mpsc::channel::<Option<(usize, File)>>();
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                let rx = rx;
                let close_queue = CloseQueue(&queue, &notify);
                let queue_ref = &queue;
                let notify_ref = &notify;
                let context_ref = &context;
                let mut spawn_workers = |wanted: usize| {
                    let target = wanted.min(max_workers);
                    while handles.len() < target {
                        let tx = tx.clone();
                        handles.push(scope.spawn(move || {
                            let _alarm = Alarm(&tx);
                            crate::panic_probe::at("sdk-c", "");
                            let began = crate::stages::begin();
                            let mut buffer = Vec::new();
                            let mut cleaned = Vec::new();
                            let mut local = Vec::with_capacity(4);
                            loop {
                                local.clear();
                                {
                                    let mut guard = queue_ref.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                    loop {
                                        if guard.1 {
                                            break;
                                        }
                                        if !guard.0.is_empty() {
                                            let take = (guard.0.len() / max_workers).clamp(1, 4);
                                            for _ in 0..take {
                                                if let Some(item) = guard.0.pop_front() {
                                                    local.push(item);
                                                }
                                            }
                                            break;
                                        }
                                        guard =
                                            notify_ref.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner);
                                    }
                                }
                                if local.is_empty() {
                                    break;
                                }
                                for (id, path) in local.drain(..) {
                                    let file = read_one(&path, context_ref, &mut buffer, &mut cleaned);
                                    if tx.send(Some((id, file))).is_err() {
                                        return;
                                    }
                                }
                            }
                            crate::stages::work(crate::stages::Stage::SdkC, began);
                        }));
                    }
                };
                spawn_workers(in_flight);
                let mut batch = Vec::new();
                let mut next_load = Vec::new();
                let mut aborted = false;
                while in_flight > 0 {
                    match rx.recv() {
                        Ok(Some(first)) => batch.push(first),
                        Ok(None) | Err(_) => {
                            aborted = true;
                            break;
                        }
                    }
                    let mut panicked = false;
                    while let Ok(item) = rx.try_recv() {
                        match item {
                            Some(more) => batch.push(more),
                            None => {
                                panicked = true;
                                break;
                            }
                        }
                    }
                    if panicked {
                        aborted = true;
                        break;
                    }
                    for (id, file) in batch.drain(..) {
                        in_flight -= 1;
                        let edges = store_loaded(sdk, cache, id, file);
                        collect_missing(cache, &edges, &mut visited, &mut next_load);
                    }
                    let pushed = next_load.len();
                    if pushed > 0 {
                        in_flight += pushed;
                        {
                            let mut guard = queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            guard.0.extend(next_load.drain(..));
                        }
                        spawn_workers(in_flight);
                        if pushed == 1 {
                            notify.notify_one();
                        } else {
                            notify.notify_all();
                        }
                    }
                }
                drop(close_queue);
                if aborted {
                    drop(rx);
                }
                drop(tx);
                for handle in handles {
                    crate::threads::joined(handle);
                }
            });
        }
    }
    let mut notes: Vec<Note> = Vec::new();
    let mut noted: HashSet<String> = HashSet::new();
    let mut frontier: Vec<usize> = root_ids;
    let mut seen: Vec<bool> = vec![false; cache.paths.len()];
    let mut files: Vec<std::sync::Arc<File>> = Vec::new();
    while !frontier.is_empty() {
        frontier.retain(|&id| {
            let fresh = !seen[id];
            seen[id] = true;
            fresh
        });
        if frontier.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for id in std::mem::take(&mut frontier) {
            if let Some(entry) = &cache.entries[id] {
                if let Some((name, note_path)) = &entry.framework_note
                    && !noted.contains(name.as_ref())
                {
                    noted.insert(name.to_string());
                    if let Some(parsed) = cache.notes.get(note_path) {
                        notes.extend_from_slice(parsed);
                    }
                }
                files.push(std::sync::Arc::clone(&entry.file));
                next.extend_from_slice(&entry.edges);
            }
        }
        frontier = next;
    }
    cache.sync_usr_notes(sdk);
    for (name, parsed) in &cache.usr_notes {
        if noted.insert(name.clone()) {
            notes.extend_from_slice(parsed);
        }
    }
    (files, notes)
}

pub(crate) fn structs_from(files: &[std::sync::Arc<File>], notes: &[Note]) -> Vec<u64> {
    let refs: Vec<&File> = files.iter().map(std::sync::Arc::as_ref).collect();
    names_of(&refs, notes)
}

#[cfg(test)]
pub(crate) fn structs(sdk: &Sdk<'_>, names: &[String], imports: &[u64], jobs: usize) -> Vec<u64> {
    let mut cache = Cache::default();
    let (files, notes) = collect_cached(sdk, &mut cache, names, imports, jobs);
    structs_from(&files, &notes)
}

#[cfg(test)]
pub(crate) fn names_in(texts: &[&str], notes: &[Note]) -> Vec<u64> {
    let macros: HashMap<Vec<u8>, i64> = HashMap::new();
    let context = Context { macros: &macros, target: None };
    let files: Vec<File> = texts
        .iter()
        .map(|text| {
            let mut file = File::default();
            let mut cleaned = Vec::new();
            crate::headers::clean_into(text.as_bytes(), &mut cleaned, &context, &mut file);
            scan(&cleaned, &mut file);
            file
        })
        .collect();
    let refs: Vec<&File> = files.iter().collect();
    names_of(&refs, notes)
}

#[cfg(test)]
mod tests {
    #![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

    use super::*;

    fn keys(names: &[&str]) -> Vec<u64> {
        let mut keys: Vec<u64> = names.iter().map(|name| qualified_key(name)).collect();
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    const CF_MACROS: &str = "#if __has_attribute(objc_boxable)\n#define CF_BOXABLE __attribute__((objc_boxable))\n#else\n#define CF_BOXABLE\n#endif\n\
        #define CF_SWIFT_SENDABLE __attribute__((swift_attr(\"@Sendable\")))\n\
        #define NS_SWIFT_SENDABLE CF_SWIFT_SENDABLE\n\
        #if __has_attribute(swift_name)\n#define CF_SWIFT_NAME(_name) __attribute__((swift_name(#_name)))\n#else\n#define CF_SWIFT_NAME(_name)\n#endif\n\
        #define NS_SWIFT_NAME(_name) CF_SWIFT_NAME(_name)\n\
        #define NS_REFINED_FOR_SWIFT __attribute__((swift_private))\n";

    #[test]
    fn namesOf_TheCoreFoundationGeometryTypes_AreStructs() {
        let text = "/* Points. */\nstruct\nCF_SWIFT_SENDABLE\nCGPoint {\n    CGFloat x;\n    CGFloat y;\n};\n\
            typedef struct CF_BOXABLE CGPoint CGPoint;\n\
            struct CF_SWIFT_SENDABLE CGSize { CGFloat width; CGFloat height; };\ntypedef struct CF_BOXABLE CGSize CGSize;\n\
            struct CGRect { CGPoint origin; CGSize size; };\ntypedef struct CF_BOXABLE CGRect CGRect;\n";

        assert_eq!(names_in(&[CF_MACROS, text], &[]), keys(&["CGPoint", "CGSize", "CGRect"]));
    }

    #[test]
    fn namesOf_ATagAndItsTypedefName_AreBothStructs() {
        let text = "typedef struct NS_SWIFT_SENDABLE _NSRange {\n    NSUInteger location;\n    NSUInteger length;\n} NSRange;\n";

        assert_eq!(names_in(&[CF_MACROS, text], &[]), keys(&["_NSRange", "NSRange"]));
    }

    #[test]
    fn namesOf_DarwinStructsDeclaredThroughMacros_AreTheirOwnTags() {
        let timeval = "#ifndef _STRUCT_TIMEVAL\n#define _STRUCT_TIMEVAL         struct timeval /* struct timeval */\n_STRUCT_TIMEVAL\n{\n\t__darwin_time_t tv_sec;\n};\n#endif /* _STRUCT_TIMEVAL */\n";
        let timespec = "#ifndef _STRUCT_TIMESPEC\n#define _STRUCT_TIMESPEC        struct timespec\n_STRUCT_TIMESPEC\n{\n\t__darwin_time_t tv_sec;\n\tlong tv_nsec;\n};\n#endif\n";
        let stat = "#define __DARWIN_STRUCT_STAT64 { \\\n\tdev_t st_dev; \\\n\tmode_t st_mode; \\\n}\n\
            #if __DARWIN_64_BIT_INO_T\nstruct stat __DARWIN_STRUCT_STAT64;\n#else\nstruct stat {\n\tdev_t st_dev;\n};\n#endif\n\
            struct stat64 __DARWIN_STRUCT_STAT64;\nint stat(const char *, struct stat *);\n";
        let tm = "struct tm {\n\tint tm_sec;\n};\nstruct tm *localtime(const time_t *);\n";

        assert_eq!(
            names_in(&[timeval, timespec, stat, tm], &[]),
            keys(&["timeval", "timespec", "stat", "stat64", "tm"])
        );
    }

    #[test]
    fn namesOf_PointersOpaqueTagsAndPlainTypedefs_AreNotStructs() {
        let text = "typedef const struct __CFString * CFStringRef;\ntypedef struct Opaque Opaque;\ntypedef int Count;\n\
            typedef unsigned long Size;\ntypedef struct { int a; } *Pointer;\ntypedef struct Defined { int a; } Grid[4];\n\
            typedef int (*Callback)(struct tm *);\nenum Color { red };\ntypedef enum { up } Direction;\n";

        assert_eq!(names_in(&[text], &[]), keys(&["Defined"]));
    }

    #[test]
    fn namesOf_AnUnclosedParenthesis_SkipsTheMalformedTypedef() {
        let text = "typedef FOO (;\nstruct Kept { int member; };";

        assert_eq!(names_in(&[text], &[]), keys(&["Kept"]));
    }

    #[test]
    fn namesOf_AMacroDefinedTwiceUnderIf_IsNotExpanded() {
        let text = "#if A\n#define _STRUCT_X struct alpha\n#else\n#define _STRUCT_X struct beta\n#endif\n_STRUCT_X { int a; };\n";

        assert_eq!(names_in(&[text], &[]), Vec::<u64>::new());
    }

    #[test]
    fn namesOf_AnEmptyMacroBeforeABody_DeclaresNothing() {
        let text = "#define EMPTY\nEMPTY { int a; };\n#define HALF struct\nHALF { int b; };\n";

        assert_eq!(names_in(&[text], &[]), Vec::<u64>::new());
    }

    #[test]
    fn namesOf_ASwiftNameAndARefinedStruct_TakeTheSwiftSide() {
        let text = "typedef struct { int a; } XYZPoint NS_SWIFT_NAME(Point);\n\
            typedef struct XYZGrid { int a; } XYZGrid NS_SWIFT_NAME(Board.Grid);\n\
            typedef struct NS_REFINED_FOR_SWIFT { int a; } XYZPrivate;\n";

        assert_eq!(names_in(&[CF_MACROS, text], &[]), keys(&["Point", "Board.Grid"]));
    }

    #[test]
    fn namesOf_ApiNotes_RenameOrHideTagsAndTypedefs() {
        let text = "struct Hidden { int a; };\nstruct Old { int a; };\ntypedef struct { int a; } Kept;\n";
        let notes = [
            Note { name: "Hidden".into(), swift: None, hidden: true },
            Note { name: "Old".into(), swift: Some("New".into()), hidden: false },
        ];

        assert_eq!(names_in(&[text], &notes), keys(&["New", "Kept"]));
    }

    #[test]
    fn namesOf_CppTemplatesFunctionBodiesAndNestedStructs_AreSkipped() {
        let text = "extern \"C\" {\nstruct Inside { int a; };\n}\ntemplate <typename T> struct Box { T a; };\n\
            static inline int f(void) { struct Local { int a; } l; return 0; }\nstruct Outer { struct Inner { int a; } inner; };\n\
            @interface Foo : NSObject { struct Ivar { int a; } ivar; }\n- (void)run;\n@end\n@protocol Bar;\nstruct After { int a; };\n";

        assert_eq!(names_in(&[text], &[]), keys(&["Inside", "Outer", "After"]));
    }

    #[test]
    fn namesOf_ATypedefOfAStructTypedef_IsAStruct() {
        let text = "struct CGPoint { double x; };\ntypedef struct CGPoint CGPoint;\ntypedef CGPoint NSPoint;\ntypedef NSPoint *NSPointPointer;\n";

        assert_eq!(names_in(&[text], &[]), keys(&["CGPoint", "NSPoint"]));
    }

    #[test]
    fn objcSwiftNames_ASwiftNameBeforeAnInterface_RenamesIt() {
        let text = b"NS_SWIFT_NAME(Widget.Delegate)\n@protocol XYZWidgetDelegate <NSObject>\n@end\n__attribute__((swift_name(\"Gadget\")))\n@interface XYZGadget : NSObject\n@end\n@interface Plain : NSObject\n@end\n";

        assert_eq!(
            objc_swift_names(text),
            [
                ("XYZWidgetDelegate".to_string(), "Widget.Delegate".to_string()),
                ("XYZGadget".to_string(), "Gadget".to_string())
            ]
        );
    }

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn sdk(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("regula-cdecl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let frameworks = "System/Library/Frameworks";
        write(
            &root,
            &format!("{frameworks}/Foundation.framework/Modules/module.modulemap"),
            "framework module Foundation [system] {\n  umbrella header \"Foundation.h\"\n  export *\n  module * { export * }\n  explicit module NSDebug {\n    header \"NSDebug.h\"\n    export *\n  }\n}\n",
        );
        write(
            &root,
            &format!("{frameworks}/Foundation.framework/Headers/Foundation.h"),
            "#include <CoreFoundation/CoreFoundation.h>\n#import <Foundation/NSRange.h>\n#include <closed.h>\n",
        );
        write(
            &root,
            &format!("{frameworks}/Foundation.framework/Headers/NSRange.h"),
            "typedef struct _NSRange { unsigned long location; } NSRange;\n",
        );
        write(&root, &format!("{frameworks}/Foundation.framework/Headers/NSDebug.h"), "struct Debugged { int a; };\n");
        write(
            &root,
            &format!("{frameworks}/CoreFoundation.framework/Modules/module.modulemap"),
            "framework module CoreFoundation [system] {\n  umbrella header \"CoreFoundation.h\"\n  export *\n  module * {\n    export *\n  }\n}\n",
        );
        write(
            &root,
            &format!("{frameworks}/CoreFoundation.framework/Headers/CoreFoundation.h"),
            "#include <CoreFoundation/CFCGTypes.h>\n#include <sys/_types/_timeval.h>\n",
        );
        write(
            &root,
            &format!("{frameworks}/CoreFoundation.framework/Headers/CFCGTypes.h"),
            "struct CGPoint { double x; };\ntypedef struct CGPoint CGPoint;\n",
        );
        write(
            &root,
            "usr/include/module.modulemap",
            "extern module Darwin \"Darwin.modulemap\"\nmodule Closed [system] {\n  header \"closed.h\"\n}\n",
        );
        write(
            &root,
            "usr/include/Darwin.modulemap",
            "module Darwin [system] {\n  module time {\n    header \"sys/_types/_timeval.h\"\n    export *\n  }\n}\n",
        );
        write(
            &root,
            "usr/include/sys/_types/_timeval.h",
            "#define _STRUCT_TIMEVAL struct timeval\n_STRUCT_TIMEVAL { long tv_sec; };\n",
        );
        write(&root, "usr/include/closed.h", "#include <hidden.h>\nstruct Seen { int a; };\n");
        write(&root, "usr/include/hidden.h", "struct Hidden { int a; };\n");
        root
    }

    fn visible(root: &Path) -> Vec<u64> {
        let macros = HashMap::new();
        let sdk = Sdk { root, support: false, platform: None, macros: &macros };
        let names = ["Foundation".to_string()];
        structs(&sdk, &names, &[], 2)
    }

    #[test]
    fn structs_FromFoundationAlone_ReachesTheReExportedCoreFoundationAndDarwinStructs() {
        let root = sdk("reexport");

        let found = visible(&root);

        assert_eq!(found, keys(&["CGPoint", "_NSRange", "NSRange", "timeval", "Seen"]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn structs_ARootWithANestedExternModule_ReadsTheHeadersOfThatFile() {
        let root = sdk("nested");
        write(
            &root,
            "usr/include/Darwin.modulemap",
            "module Darwin [system] {\n  extern module POSIX \"Darwin_POSIX.modulemap\"\n  explicit module ar {\n    header \"ar.h\"\n  }\n}\n",
        );
        write(
            &root,
            "usr/include/Darwin_POSIX.modulemap",
            "module Darwin.POSIX {\n  module stat {\n    header \"sys/stat.h\"\n    export *\n  }\n}\n",
        );
        write(&root, "usr/include/sys/stat.h", "struct stat { int st_dev; };\n");
        write(&root, "usr/include/ar.h", "struct ar_hdr { char ar_name[16]; };\n");
        let macros = HashMap::new();
        let sdk = Sdk { root: &root, support: false, platform: None, macros: &macros };
        let found = structs(&sdk, &["Darwin".to_string()], &[], 1);

        assert_eq!(found, keys(&["stat"]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn collectCached_AcrossMultipleImportSets_ReusesParsedHeadersAndMatchesUncached() {
        let root = sdk("cache-reuse");
        let macros = HashMap::new();
        let sdk = Sdk { root: &root, support: false, platform: None, macros: &macros };
        let mut cache = Cache::default();

        let (files_a, notes_a) = collect_cached(&sdk, &mut cache, &["CoreFoundation".to_string()], &[], 1);
        let found_a = structs_from(&files_a, &notes_a);
        let (files_b, notes_b) =
            collect_cached(&sdk, &mut cache, &["Foundation".to_string(), "CoreFoundation".to_string()], &[], 2);
        let found_b = structs_from(&files_b, &notes_b);

        assert_eq!(found_a, structs(&sdk, &["CoreFoundation".to_string()], &[], 1));
        assert_eq!(found_b, structs(&sdk, &["Foundation".to_string(), "CoreFoundation".to_string()], &[], 1));
        assert!(files_a.iter().all(|a| files_b.iter().any(|b| std::sync::Arc::ptr_eq(a, b))));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn namesOf_PreparsedFastPath_MatchesFullExpansionAcrossMacroAndPlainStatements() {
        let plain = "struct Plain { int x; };\n\
            typedef struct Plain PlainAlias;\n\
            typedef struct { int y; } __attribute__((objc_boxable)) RawBoxed;\n\
            typedef struct __attribute__((swift_private)) { int z; } RawHidden;\n\
            typedef struct Opaque *OpaqueRef;\n\
            typedef struct PlainAlias2 PlainAlias2;\n";
        let macro_header = "#define MY_BOX __attribute__((objc_boxable))\n\
            #define MY_NAME(_n) __attribute__((swift_name(#_n)))\n\
            #define MY_HIDE __attribute__((swift_private))\n";
        let mixed = "typedef struct MY_BOX { int a; } MacroBoxed;\n\
            typedef struct { int b; } MacroRenamed MY_NAME(SwiftMacro);\n\
            typedef struct MY_HIDE { int c; } MacroHidden;\n\
            typedef PlainAlias SplitAlias;\n";
        let macros: HashMap<Vec<u8>, i64> = HashMap::new();
        let context = Context { macros: &macros, target: None };
        let parse = |text: &str| {
            let mut file = File::default();
            let mut cleaned = Vec::new();
            crate::headers::clean_into(text.as_bytes(), &mut cleaned, &context, &mut file);
            scan(&cleaned, &mut file);
            file
        };
        let fast_files = [parse(plain), parse(macro_header), parse(mixed)];
        let mut slow_files = fast_files.clone();
        for file in &mut slow_files {
            for statement in &mut file.statements {
                statement.ambiguous = true;
            }
        }
        let fast_refs: Vec<&File> = fast_files.iter().collect();
        let slow_refs: Vec<&File> = slow_files.iter().collect();

        let fast = names_of(&fast_refs, &[]);
        let slow = names_of(&slow_refs, &[]);

        assert_eq!(fast, slow);
        assert_eq!(fast, keys(&["Plain", "PlainAlias", "RawBoxed", "MacroBoxed", "SwiftMacro", "SplitAlias"]));
    }

    #[test]
    fn collectCached_WithFrameworkApiNotes_AppliesNotesAcrossReuses() {
        let root = sdk("cache-notes");
        write(
            &root,
            "System/Library/Frameworks/CoreFoundation.framework/Headers/CoreFoundation.apinotes",
            "Name: CoreFoundation\nTags:\n- Name: CGPoint\n  SwiftName: RenamedPoint\n",
        );
        let macros = HashMap::new();
        let sdk = Sdk { root: &root, support: false, platform: None, macros: &macros };
        let mut cache = Cache::default();

        let (files_a, notes_a) = collect_cached(&sdk, &mut cache, &["CoreFoundation".to_string()], &[], 1);
        let found_a = structs_from(&files_a, &notes_a);
        let (files_b, notes_b) = collect_cached(&sdk, &mut cache, &["Foundation".to_string()], &[], 1);
        let found_b = structs_from(&files_b, &notes_b);

        assert_eq!(found_a, keys(&["RenamedPoint", "timeval"]));
        assert_eq!(found_b, keys(&["RenamedPoint", "_NSRange", "NSRange", "timeval", "Seen"]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cacheSeedNotes_FromPreparsedMap_AvoidsDiskReadEvenWhenFileDeleted() {
        let root = sdk("cache-seed-notes");
        let note_path = root.join("System/Library/Frameworks/CoreFoundation.framework/Headers/CoreFoundation.apinotes");
        let seeded = HashMap::from([(
            note_path,
            vec![Note { name: "CGPoint".into(), swift: Some("SeededPoint".into()), hidden: false }],
        )]);
        let macros = HashMap::new();
        let sdk = Sdk { root: &root, support: false, platform: None, macros: &macros };
        let mut cache = Cache::default();
        cache.seed_notes(&seeded);

        let (files, notes) = collect_cached(&sdk, &mut cache, &["CoreFoundation".to_string()], &[], 1);
        let found = structs_from(&files, &notes);

        assert_eq!(found, keys(&["SeededPoint", "timeval"]));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mapsHasFile_HandlesRegularFilesSymlinksParentDirAndMissingDir() {
        let root = std::env::temp_dir().join(format!("regula-cdecl-hasfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let target = root.join("RealHeader.h");
        std::fs::write(&target, "struct A { int x; };\n").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, root.join("link_file.h")).unwrap();
            std::os::unix::fs::symlink(&sub, root.join("link_dir")).unwrap();
            std::os::unix::fs::symlink(root.join("missing.h"), root.join("broken.h")).unwrap();
        }
        let mut maps = Maps::default();
        assert!(maps.has_file(&target));
        assert!(!maps.has_file(&root.join("absent.h")));
        assert!(!maps.has_file(&sub));
        assert!(!maps.has_file(&root.join("no_such_dir/foo.h")));
        assert!(maps.has_file(&sub.join("../RealHeader.h")));
        #[cfg(target_os = "macos")]
        assert!(maps.has_file(&root.join("realheader.h")));
        #[cfg(unix)]
        {
            assert!(maps.has_file(&root.join("link_file.h")));
            assert!(!maps.has_file(&root.join("link_dir")));
            assert!(!maps.has_file(&root.join("broken.h")));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
