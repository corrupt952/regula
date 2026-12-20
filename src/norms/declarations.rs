use super::bindings::{binding_patterns, bound_references};
use super::declarations_unused::differs_from_extension;
use super::naming::ACRONYMS;
use super::nodes::{has_modifier_child, node_text};
use super::{qualified_name, removal_of, strings};
use crate::module::{Check, Query, name_key};
use crate::norm::{Edit, Examples, Norm, Options, Reporter, StyleExamples, style_examples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{Context, TokenKind};
use crate::syntax::{DeclKind, NodeKind, SourceFile};
use std::cmp::Reverse;

fn token_at(file: &SourceFile, offset: usize) -> usize {
    file.tokens.partition_point(|token| token.start() < offset)
}

fn enclosing_decl(file: &SourceFile, index: usize) -> Option<usize> {
    file.syntax.ancestors(index).find(|&ancestor| matches!(file.syntax.kind(ancestor), NodeKind::Decl(_)))
}

fn default_acronym(word: &str) -> Option<&'static str> {
    let bytes = word.as_bytes();
    let first = bytes.first()?.to_ascii_uppercase();
    match (bytes.len(), first) {
        (2, b'I') => {
            if word.eq_ignore_ascii_case("ID") {
                Some("ID")
            } else if word.eq_ignore_ascii_case("IO") {
                Some("IO")
            } else if word.eq_ignore_ascii_case("IP") {
                Some("IP")
            } else {
                None
            }
        }
        (2, b'U') => word.eq_ignore_ascii_case("UI").then_some("UI"),
        (3, b'A') => word.eq_ignore_ascii_case("API").then_some("API"),
        (3, b'C') => {
            if word.eq_ignore_ascii_case("CPU") {
                Some("CPU")
            } else if word.eq_ignore_ascii_case("CSS") {
                Some("CSS")
            } else if word.eq_ignore_ascii_case("CSV") {
                Some("CSV")
            } else {
                None
            }
        }
        (3, b'D') => word.eq_ignore_ascii_case("DNS").then_some("DNS"),
        (3, b'G') => word.eq_ignore_ascii_case("GPU").then_some("GPU"),
        (3, b'P') => word.eq_ignore_ascii_case("PDF").then_some("PDF"),
        (3, b'R') => word.eq_ignore_ascii_case("RGB").then_some("RGB"),
        (3, b'S') => {
            if word.eq_ignore_ascii_case("SQL") {
                Some("SQL")
            } else if word.eq_ignore_ascii_case("SDK") {
                Some("SDK")
            } else if word.eq_ignore_ascii_case("SSH") {
                Some("SSH")
            } else {
                None
            }
        }
        (3, b'T') => {
            if word.eq_ignore_ascii_case("TCP") {
                Some("TCP")
            } else if word.eq_ignore_ascii_case("TLS") {
                Some("TLS")
            } else {
                None
            }
        }
        (3, b'U') => {
            if word.eq_ignore_ascii_case("UDP") {
                Some("UDP")
            } else if word.eq_ignore_ascii_case("URL") {
                Some("URL")
            } else if word.eq_ignore_ascii_case("URI") {
                Some("URI")
            } else if word.eq_ignore_ascii_case("UTF") {
                Some("UTF")
            } else {
                None
            }
        }
        (3, b'X') => word.eq_ignore_ascii_case("XML").then_some("XML"),
        (4, b'H') => {
            if word.eq_ignore_ascii_case("HTML") {
                Some("HTML")
            } else if word.eq_ignore_ascii_case("HTTP") {
                Some("HTTP")
            } else {
                None
            }
        }
        (4, b'J') => word.eq_ignore_ascii_case("JSON").then_some("JSON"),
        (4, b'U') => word.eq_ignore_ascii_case("UUID").then_some("UUID"),
        (5, b'H') => word.eq_ignore_ascii_case("HTTPS").then_some("HTTPS"),
        _ => None,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the subject of acronym-case is the name itself, and an English plural of an acronym ends in s"
)]
fn acronym_in(word: &str, acronyms: &[&str], use_default: bool) -> Option<String> {
    let find = |word: &str| -> Option<&str> {
        if use_default {
            default_acronym(word)
        } else {
            acronyms.iter().copied().find(|acronym| acronym.len() > 1 && acronym.eq_ignore_ascii_case(word))
        }
    };
    if let Some(acronym) = find(word) {
        return Some(acronym.to_string());
    }
    let singular = word.strip_suffix('s')?;
    find(singular).filter(|acronym| !acronym.ends_with(['s', 'S'])).map(|acronym| format!("{acronym}s"))
}

const AMBIGUOUS_PLURALS: &[(&str, &str)] =
    &[("Ips", "or as `IPS` if it is its own acronym"), ("Ios", "and leave it as it is if it names iOS")];

type Spans = Vec<(usize, usize, String)>;

fn has_upper_then_lower(name: &str) -> bool {
    name.as_bytes().windows(2).any(|pair| pair[0].is_ascii_uppercase() && pair[1].is_ascii_lowercase())
}

fn titled_acronyms(name: &str, acronyms: &[&str], longest: usize, use_default: bool) -> Spans {
    let bytes = name.as_bytes();
    let mut found = Vec::new();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_uppercase() || !bytes.get(start + 1).is_some_and(u8::is_ascii_lowercase) {
            continue;
        }
        let end = (start + 1..bytes.len()).find(|&at| !bytes[at].is_ascii_lowercase()).unwrap_or(bytes.len());
        if end - start > longest {
            continue;
        }
        if let Some(upper) = acronym_in(&name[start..end], acronyms, use_default) {
            found.push((start, end, upper));
        }
    }
    found
}

fn upper_acronyms(name: &str, acronyms: &[&str]) -> Spans {
    let bytes = name.as_bytes();
    let mut found = Vec::new();
    for acronym in acronyms.iter().filter(|acronym| acronym.len() > 1) {
        let mut chars = acronym.chars();
        let Some(initial) = chars.next() else { continue };
        for (start, _) in name.match_indices(*acronym) {
            let end = start + acronym.len();
            if start > 0 && bytes[start - 1].is_ascii_uppercase() {
                continue;
            }
            let next = bytes.get(end).copied();
            let after = bytes.get(end + 1).copied();
            let word_ends = match next {
                None => true,
                Some(c) if !c.is_ascii_alphabetic() => true,
                Some(c) if c.is_ascii_uppercase() => after.is_some_and(|c| c.is_ascii_lowercase()),
                Some(b's') => !after.is_some_and(|c| c.is_ascii_lowercase()),
                Some(_) => false,
            };
            if word_ends {
                let plural = next == Some(b's');
                let titled = format!("{initial}{}", chars.as_str().to_lowercase());
                let span_end = if plural { end + 1 } else { end };
                found.push((start, span_end, if plural { format!("{titled}s") } else { titled }));
            }
        }
    }
    found.sort_by_key(|&(start, end, _)| (start, Reverse(end)));
    let mut previous_end = 0;
    found.retain(|&(start, end, _)| {
        if start < previous_end {
            return false;
        }
        previous_end = end;
        true
    });
    found
}

fn replaced(name: &str, spans: &[(usize, usize, String)]) -> String {
    let mut renamed = String::new();
    let mut at = 0;
    for (start, end, text) in spans {
        renamed.push_str(&name[at..*start]);
        renamed.push_str(text);
        at = *end;
    }
    renamed.push_str(&name[at..]);
    renamed
}

fn chosen_names(file: &SourceFile, titled_only: bool) -> Vec<usize> {
    let keep = |token: usize| !titled_only || has_upper_then_lower(file.token_text(token));
    let mut names: Vec<usize> = file
        .decls
        .iter()
        .filter(|decl| !matches!(decl.kind, DeclKind::Import | DeclKind::Extension | DeclKind::Case))
        .filter(|decl| !decl.has_modifier("override"))
        .flat_map(|decl| decl.name_token.into_iter().chain(file.bound_of(decl).iter().map(|bound| bound.token)))
        .filter(|&token| keep(token))
        .collect();
    let syntax = &file.syntax;
    binding_patterns(file, |_, pattern| {
        names.extend(
            bound_references(file, pattern)
                .filter_map(|reference| file.code_of(reference).first().map(|&token| token as usize))
                .filter(|&token| keep(token)),
        );
    });
    for element in syntax.of_kind(NodeKind::EnumCaseElement) {
        names.extend(file.code_of(element).first().map(|&token| token as usize).filter(|&token| keep(token)));
    }
    for parameter in syntax.of_kind(NodeKind::Parameter) {
        let labels = file.code_of(parameter).iter().copied().take_while(|&token| file.code_text(token) != ":");
        if titled_only
            && !labels.clone().any(|token| {
                file.code_token(token).kind == TokenKind::Ident && has_upper_then_lower(file.code_text(token))
            })
        {
            continue;
        }
        if enclosing_decl(file, parameter).is_some_and(|decl| has_modifier_child(file, decl, "override")) {
            continue;
        }
        names.extend(
            labels
                .filter(|&token| file.code_token(token).kind == TokenKind::Ident)
                .map(|token| token as usize)
                .filter(|&token| keep(token)),
        );
    }
    names.sort_unstable();
    names.dedup();
    names
}

enum Coding {
    Unchanged,
    Raw(Option<Query>),
    KeyIfCodable(usize, bool, Option<Query>),
}

enum Changes {
    Yes,
    No,
    Ask(Query),
}

fn not(query: Query) -> Query {
    Query::Not(Box::new(query))
}

fn either(first: Query, second: Query) -> Query {
    Query::Either(Box::new(first), Box::new(second))
}

fn conforms_to(file: &SourceFile, owner: usize, protocol: &str) -> Query {
    let name = qualified_name(file, owner);
    let protocol = protocol.to_string();
    match (file.decls[owner].context == Context::File, file.decls[owner].kind == DeclKind::Class) {
        (true, true) => Query::ConformsOwn(name, protocol),
        (true, false) => Query::Conforms(name, protocol),
        (false, _) => Query::ConformsQualified(name, protocol),
    }
}

fn names_a_codable(file: &SourceFile, owner: usize) -> bool {
    file.decls[owner].inherits.as_deref().is_some_and(|text| {
        super::bugs::inherited_names(text).any(|name| matches!(name, "Codable" | "Encodable" | "Decodable"))
    })
}

fn is_written_with_value(file: &SourceFile, token: usize) -> bool {
    file.code
        .get(file.code.partition_point(|&code| code as usize <= token))
        .is_some_and(|&next| file.code_text(next) == "=")
}

fn case_position(file: &SourceFile, enum_index: usize, name: &str) -> Option<usize> {
    file.decls[enum_index].children.iter().find_map(|&child| {
        let case = &file.decls[child];
        if case.kind != DeclKind::Case {
            return None;
        }
        (case.first..=case.last)
            .find(|&token| file.tokens[token].kind == TokenKind::Ident && file.token_text(token) == name)
    })
}

fn case_changes_coding(file: &SourceFile, enum_index: usize, token: usize) -> Changes {
    let inherited: Vec<&str> = file.decls[enum_index]
        .inherits
        .as_deref()
        .map(|text| super::bugs::inherited_names(text).collect())
        .unwrap_or_default();
    let explicit = is_written_with_value(file, token);
    if inherited.contains(&"String") {
        return if explicit { Changes::No } else { Changes::Yes };
    }
    let coding_key = inherited.contains(&"CodingKey");
    let raw = inherited.first().filter(|&&first| first != "CodingKey").map(|&first| first.to_string());
    let keyed = || conforms_to(file, enum_index, "CodingKey");
    match (raw, explicit, coding_key) {
        (None, _, true) | (Some(_), false, true) => Changes::Yes,
        (None, _, false) => Changes::Ask(keyed()),
        (Some(raw), true, true) => Changes::Ask(not(Query::AliasOf(raw, "String".to_string()))),
        (Some(raw), true, false) => Changes::Ask(not(either(Query::AliasOf(raw, "String".to_string()), not(keyed())))),
        (Some(raw), false, false) => Changes::Ask(either(Query::AliasOf(raw, "String".to_string()), keyed())),
    }
}

fn coding_after_rename(file: &SourceFile, token: usize) -> Coding {
    if let Some(case) =
        file.decls.iter().find(|decl| decl.kind == DeclKind::Case && decl.first <= token && token <= decl.last)
        && let Some(parent) = case.parent
        && file.decls[parent].kind == DeclKind::Enum
    {
        return match case_changes_coding(file, parent, token) {
            Changes::Yes => Coding::Raw(None),
            Changes::No => Coding::Unchanged,
            Changes::Ask(query) => Coding::Raw(Some(query)),
        };
    }
    let Some(index) = file.decls.iter().position(|decl| decl.name_token == Some(token)) else {
        return Coding::Unchanged;
    };
    let property = &file.decls[index];
    let Some(owner) = property.parent else { return Coding::Unchanged };
    if !property.is_stored_instance_property()
        || (property.kind == DeclKind::Let && property.value.is_some())
        || !matches!(file.decls[owner].kind, DeclKind::Struct | DeclKind::Class)
    {
        return Coding::Unchanged;
    }
    let keys = file.decls[owner].children.iter().copied().find(|&child| {
        file.decls[child].kind == DeclKind::Enum && file.decls[child].name.as_deref() == Some("CodingKeys")
    });
    match keys {
        Some(keys) => match property.name.as_deref().and_then(|name| case_position(file, keys, name)) {
            Some(case_token) => match case_changes_coding(file, keys, case_token) {
                Changes::Yes => Coding::KeyIfCodable(owner, true, None),
                Changes::No => Coding::Unchanged,
                Changes::Ask(query) => Coding::KeyIfCodable(owner, true, Some(query)),
            },
            None => Coding::Unchanged,
        },
        None => Coding::KeyIfCodable(owner, false, None),
    }
}

fn codable(file: &SourceFile, owner: usize) -> Query {
    let name = qualified_name(file, owner);
    let asks = |protocol: &str| conforms_to(file, owner, protocol);
    let declared = either(either(asks("Codable"), asks("Encodable")), asks("Decodable"));
    let added = |protocol: &str| Query::MacroConforms(name.clone(), protocol.to_string());
    either(declared, either(added("Encodable"), added("Decodable")))
}

pub(super) struct AcronymCase;

impl Norm for AcronymCase {
    norm_meta! {
        id: "acronym-case",
        group: Naming,
        description: "Write an acronym in one case, `userID` or `urlString`, never `userId` (options: enforced_style, acronyms)",
        source: Community,
        options: &[
            crate::norm::OptionSpec::style("enforced_style", "supported_styles", &["upper", "consistent"]),
            crate::norm::OptionSpec::strings("acronyms", ACRONYMS),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", &["upper", "consistent"]);
        let acronyms = options.strings("acronyms", ACRONYMS);
        let use_default = acronyms.as_slice() == ACRONYMS;
        let longest = if use_default { 6 } else { acronyms.iter().map(|acronym| acronym.len() + 1).max().unwrap_or(0) };
        let names = chosen_names(file, style != "consistent");
        let titled: Vec<_> = names
            .iter()
            .map(|&token| (token, titled_acronyms(file.token_text(token), &acronyms, longest, use_default)))
            .filter(|(_, spans)| !spans.is_empty())
            .collect();
        if titled.is_empty() {
            return Ok(());
        }
        let mut reported = titled;
        let mut reason = "write the acronym in one case";
        if style == "consistent" {
            let upper: Vec<_> = names
                .iter()
                .map(|&token| (token, upper_acronyms(file.token_text(token), &acronyms)))
                .filter(|(_, spans)| !spans.is_empty())
                .collect();
            let count = |found: &[(usize, Spans)]| found.iter().map(|(_, spans)| spans.len()).sum::<usize>();
            if upper.is_empty() {
                return Ok(());
            }
            reason = "match how the rest of this file writes acronyms";
            if count(&reported) > count(&upper) {
                reported = upper;
            }
        }
        let owners = (!reported.is_empty()).then(|| super::naming::RequirementOwners::of(file));
        let exempt_acronym_witness = |owner: Option<usize>, member: &str, reporter: &mut Reporter| {
            let Some(owner) = owner else { return };
            super::naming::exempt_protocol_witness(file, owner, member, reporter);
            let decl = &file.decls[owner];
            if decl.kind == DeclKind::Enum
                && decl.name.as_deref() == Some("CodingKeys")
                && let Some(enclosing) = super::naming::member_requirement_owner(file, decl.parent)
            {
                super::naming::exempt_protocol_witness(file, enclosing, member, reporter);
            }
        };
        for (token, spans) in reported {
            let witness = owners.as_ref().and_then(|owners| owners.owner_of(token));
            let name = file.token_text(token);
            let member = name.trim_matches('`');
            let coding = coding_after_rename(file, token);
            let ambiguous = spans.iter().find_map(|(start, end, upper)| {
                let word = &name[*start..*end];
                AMBIGUOUS_PLURALS.iter().find(|(plural, _)| *plural == word).map(|(_, other)| (word, upper, other))
            });
            let token = &file.tokens[token];
            if let Some((word, upper, other)) = ambiguous {
                let singular = &upper[..upper.len() - 1];
                reporter.report(
                    token.start(),
                    token.end(),
                    format!(
                        "Write `{word}` in `{name}` as `{singular}s` if it is the plural of `{singular}`, {other}, to {reason}."
                    ),
                );
                exempt_acronym_witness(witness, member, reporter);
                continue;
            }
            let renamed = replaced(name, &spans);
            let plain = format!("Rename `{name}` to `{renamed}` to {reason}.");
            let (start, end) = (token.start(), token.end());
            match coding {
                Coding::Unchanged => {
                    reporter.report(start, end, plain);
                    exempt_acronym_witness(witness, member, reporter);
                }
                Coding::Raw(query) => {
                    if let Some(query) = &query {
                        reporter.report(start, end, plain);
                        reporter.unless(query.clone());
                        exempt_acronym_witness(witness, member, reporter);
                    }
                    reporter.report(
                        start,
                        end,
                        format!(
                            "Rename `{name}` to `{renamed}` to {reason}; the string it is coded as changes with the name, so write `{renamed} = \"{name}\"` to keep it."
                        ),
                    );
                    if let Some(query) = query {
                        reporter.unless(not(query));
                    }
                    exempt_acronym_witness(witness, member, reporter);
                }
                Coding::KeyIfCodable(owner, declared, changes) => {
                    let known = names_a_codable(file, owner);
                    let keys = Query::HasMember(qualified_name(file, owner), "CodingKeys".to_string());
                    let keyless = match (declared, known) {
                        (true, true) => None,
                        (true, false) => Some(not(codable(file, owner))),
                        (false, true) => Some(keys),
                        (false, false) => Some(either(not(codable(file, owner)), keys)),
                    };
                    let keyless = match (keyless, changes) {
                        (keyless, None) => keyless,
                        (None, Some(changes)) => Some(not(changes)),
                        (Some(keyless), Some(changes)) => Some(either(keyless, not(changes))),
                    };
                    let remedy = if declared {
                        format!("write its `CodingKeys` case as `{renamed} = \"{name}\"`")
                    } else {
                        format!("add `case {renamed} = \"{name}\"` to `CodingKeys`")
                    };
                    if let Some(keyless) = &keyless {
                        reporter.report(start, end, plain);
                        reporter.unless(not(keyless.clone()));
                        exempt_acronym_witness(witness, member, reporter);
                    }
                    reporter.report(
                        start,
                        end,
                        format!(
                            "Rename `{name}` to `{renamed}` to {reason}; the key it is coded under changes with the name, so {remedy} to keep it."
                        ),
                    );
                    if let Some(keyless) = keyless {
                        reporter.unless(keyless);
                    }
                    exempt_acronym_witness(witness, member, reporter);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let userID = 1",
                "let urlString = \"\"",
                "struct URLSessionClient {}",
                "func load(id: Int) {}",
                "let identifier = 1",
                "let imageURLs: [URL] = []",
                "class C: B {\n  override func loadUrl() {}\n}",
                "func f(ids: [Int]) {\n  for _ in ids {}\n  for (userID, _) in ids.enumerated() { print(userID) }\n}",
                "func f(id: Int?) {\n  if case .some(Kind.userId) = id {}\n}",
            ]),
            invalid: strings(&[
                "let userId = 1",
                "struct UrlSessionClient {}",
                "func load(userId: Int) {}",
                "enum Kind {\n  case jsonFile, htmlPage, rawJson\n}",
                "let imageUrls: [URL] = []",
                "struct User: Codable {\n  var userId: Int\n}",
                "enum Kind: String {\n  case rawJson\n}",
                "let minimumIosVersion = 17",
                "let (name, userId) = pair()",
                "let (count, (label, htmlUrl)) = (1, (\"a\", \"b\"))",
                "let name = \"a\", userId = 1",
                "func f(ids: [Int: String]) {\n  for (userId, name) in ids { print(userId, name) }\n}",
                "func f(id: Int?) {\n  if let userId = id { print(userId) }\n}",
                "func f(id: Int?) {\n  guard let userId = id else { return }\n  print(userId)\n}",
                "func f(next: () -> Int?) {\n  while let userId = next() { print(userId) }\n}",
                "func f(pair: (Int, Int)) {\n  if case let (count, userId) = pair { print(count, userId) }\n}",
                "func f(id: Int?) {\n  switch id {\n  case .some(let userId): print(userId)\n  case .none: break\n  }\n}",
                "func f(id: Int?) {\n  if case let .some(userId) = id { print(userId) }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "consistent",
            strings(&["let userId = 1\nlet imageUrl = \"\"", "let userID = 1\nlet imageURL = \"\""]),
            strings(&["let userId = 1\nlet imageURL = \"\"\nlet fileURL = \"\""]),
        )]
    }
}

pub(super) struct RedundantInternal;

impl Norm for RedundantInternal {
    norm_meta! {
        id: "redundant-internal",
        file_local: true,
        group: Style,
        description: "Leave out `internal`, the default access level; `internal(set)`, `internal import` and `internal` inside an extension that has another access level (`public`, `package`, `fileprivate`, `private`) stay, since there it sets the access of the member",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for modifier in syntax.of_kind(NodeKind::Modifier) {
            if node_text(file, modifier) != "internal"
                || syntax.parent(modifier).is_some_and(|decl| {
                    syntax.kind(decl) == NodeKind::Decl(PortKind::Import) || differs_from_extension(file, decl)
                })
            {
                continue;
            }
            let token = token_at(file, syntax.nodes[modifier].start as usize);
            let (start, end) = (file.tokens[token].start(), file.tokens[token].end());
            reporter.report_with_fix(
                start,
                end,
                "Remove `internal`; it is the default access level.",
                vec![removal_of(file, token)],
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct Store {}",
                "public struct Store {}",
                "struct S {\n  public internal(set) var count = 0\n}",
                "internal import Foundation",
                "public extension Store {\n  internal func load() {}\n}",
                "package extension Store {\n  internal var count: Int { 0 }\n}",
                "private extension Store {\n  internal func load() {}\n}",
                "fileprivate extension Store {\n  internal func load() {}\n}",
            ]),
            invalid: strings(&["internal struct Store {}", "struct S {\n  internal func load() {}\n}"]),
            fixed: vec![
                ("internal struct Store {}\n".to_string(), "struct Store {}\n".to_string()),
                (
                    "struct S {\n  internal static let limit = 3\n}\n".to_string(),
                    "struct S {\n  static let limit = 3\n}\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

const ACCESS_LEVELS: &[&str] = &["open", "public", "package", "internal", "fileprivate", "private"];

fn modifier_rank(modifier: &str, order: &[&str]) -> Option<usize> {
    let base = modifier.split('(').next().unwrap_or(modifier);
    let key = if ACCESS_LEVELS.contains(&base) { "access" } else { base };
    order.iter().position(|entry| *entry == key)
}

pub(super) struct ModifierOrder;

impl Norm for ModifierOrder {
    norm_meta! {
        id: "modifier-order",
        group: Style,
        description: "Write modifiers in the order of `order`, the access level first (`public static`, `private override`) (option: order)",
        source: Community,
        on_by_default: false,
        autocorrect: Safe,
        options: &[crate::norm::OptionSpec::strings("order", &["access", "override", "final", "static"])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let order = options.strings("order", &["access", "override", "final", "static"]);
        let syntax = &file.syntax;
        let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
        for modifier in syntax.of_kind(NodeKind::Modifier) {
            let Some(parent) = syntax.parent(modifier) else { continue };
            match groups.last_mut() {
                Some((owner, members)) if *owner == parent => members.push(modifier),
                _ => groups.push((parent, vec![modifier])),
            }
        }
        for (_, members) in groups {
            let ranked: Vec<(usize, &str)> = members
                .iter()
                .map(|&member| node_text(file, member))
                .filter_map(|text| modifier_rank(text, &order).map(|rank| (rank, text)))
                .collect();
            let mut sorted = ranked.clone();
            sorted.sort_by_key(|(rank, _)| *rank);
            if sorted == ranked {
                continue;
            }
            let slots: Vec<usize> = members
                .iter()
                .copied()
                .filter(|&member| modifier_rank(node_text(file, member), &order).is_some())
                .collect();
            let fix = slots
                .iter()
                .zip(&sorted)
                .filter(|(slot, (_, text))| node_text(file, **slot) != *text)
                .map(|(&slot, (_, text))| {
                    let node = &syntax.nodes[slot];
                    Edit { start: node.start as usize, end: node.end as usize, text: text.to_string() }
                })
                .collect();
            let written = ranked.iter().map(|(_, text)| *text).collect::<Vec<_>>().join(" ");
            let wanted = sorted.iter().map(|(_, text)| *text).collect::<Vec<_>>().join(" ");
            let first = &syntax.nodes[members[0]];
            let last = &syntax.nodes[members[members.len() - 1]];
            reporter.report_with_fix(
                first.start as usize,
                last.end as usize,
                format!("Write `{wanted}` instead of `{written}`."),
                fix,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "public final class Store {}",
                "struct S {\n  private static let limit = 3\n}",
                "class C: B {\n  public override func load() {}\n}",
                "struct S {\n  public private(set) var count = 0\n}",
                "struct S {\n  nonisolated public static func make() {}\n}",
            ]),
            invalid: strings(&[
                "final public class Store {}",
                "struct S {\n  static private let limit = 3\n}",
                "class C: B {\n  override public func load() {}\n}",
            ]),
            fixed: vec![
                ("final public class Store {}\n".to_string(), "public final class Store {}\n".to_string()),
                (
                    "class C: B {\n  override final public func load() {}\n}\n".to_string(),
                    "class C: B {\n  public override final func load() {}\n}\n".to_string(),
                ),
            ],
            path: None,
        }
    }
}

pub(super) struct NoCustomOperator;

impl Norm for NoCustomOperator {
    norm_meta! {
        id: "no-custom-operator",
        known_problems: &[
            "Every operator declaration is reported, including those of a library whose operators are its API, such as a pipeline or lens library: the norm reads the declaration, not whether the operator is the point of the module. Turn the norm off for such a module with an `overrides` entry for its path, or suppress the declaration with a comment.",
        ],
        group: Style,
        description: "Name a function instead of declaring a new operator; overloading an existing operator stays",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for operator in syntax.of_kind(NodeKind::Decl(PortKind::Operator)) {
            let node = &syntax.nodes[operator];
            let first = token_at(file, node.start as usize);
            let mut tokens = file.code_between(first, file.tokens.len());
            let Some(keyword) = tokens.find(|&token| file.token_text(token) == "operator") else { continue };
            let Some(name) = file.code_between(keyword + 1, file.tokens.len()).next() else { continue };
            let end = file.tokens[name].end().min(node.end as usize);
            reporter.report(
                node.start as usize,
                end,
                format!("Use a named function instead of the custom operator `{}`.", file.token_text(name)),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct V {\n  static func + (a: V, b: V) -> V { a }\n}",
                "func combine(_ a: V, _ b: V) -> V { a }",
            ]),
            invalid: strings(&["infix operator **: MultiplicationPrecedence", "prefix operator √"]),
            ..Examples::default()
        }
    }
}

const NOTIFYING_RETURNS: &[&str] = &["Void", "()", "Bool"];

#[expect(
    clippy::disallowed_methods,
    reason = "reads Swift type syntax: `@` opens an attribute, inout, any, some, borrowing and consuming are keywords, and an identifier starts as the lexical grammar says"
)]
fn plain_type(parameter: &str) -> Option<&str> {
    let (_, written) = parameter.split_once(':')?;
    let mut written = written.split('=').next().unwrap_or(written).trim();
    while let Some(rest) = written.strip_prefix('@') {
        written = rest.split_once(char::is_whitespace).map_or("", |(_, rest)| rest).trim_start();
    }
    for keyword in ["inout ", "any ", "some ", "borrowing ", "consuming "] {
        written = written.strip_prefix(keyword).map_or(written, str::trim_start);
    }
    let written = written.trim_end_matches(['?', '!']).rsplit('.').next()?;
    let plain = written.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && written.chars().all(|c| c.is_alphanumeric() || c == '_');
    plain.then_some(written)
}

pub(super) struct DelegateFirstParameter;

impl Norm for DelegateFirstParameter {
    norm_meta! {
        id: "delegate-first-parameter",
        scan_needs: crate::module::ScanNeeds::DELEGATES,
        known_problems: &[
            "A delegate protocol whose delegating type is outside the run, such as a library's delegate protocol that only the library's own types call, goes unreported when only the protocol is checked: the norm learns that a protocol is a delegate protocol from the calls that pass `self` to a property of it, and those calls are in code the run does not read. Check the library together with its delegate protocols.",
            "A registration method may be treated as a delegate method when the run cannot follow its argument to storage in an implementation. This can happen with implementations outside the run, unresolved forwarding calls, or storage through an opaque wrapper. Include the implementations in the run or suppress the finding with the reason.",
        ],
        group: Style,
        description: "Pass the delegating object as the unlabeled first parameter of a delegate method (`func pane(_ pane: Pane, didMove index: Int)`); a single parameter after a noun phrase returning a value may keep its label. A method is a delegate method when it is a requirement of a protocol that a type stores a property of and calls passing `self`, and it takes that type",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let word_after = |node: usize, keyword: &str| {
            let first = token_at(file, syntax.nodes[node].start as usize);
            file.code_between(first, file.tokens.len()).skip_while(|&token| file.token_text(token) != keyword).nth(1)
        };
        for function in syntax.of_kind(NodeKind::Decl(PortKind::Func)) {
            let protocol = syntax
                .parent(function)
                .filter(|&block| syntax.kind(block) == NodeKind::MemberBlock)
                .and_then(|block| syntax.parent(block))
                .filter(|&owner| syntax.kind(owner) == NodeKind::Decl(PortKind::Protocol))
                .and_then(|owner| word_after(owner, "protocol"))
                .map(|token| file.token_text(token).trim_matches('`'));
            let Some(protocol) = protocol else { continue };
            let signature =
                syntax.children(function).into_iter().find(|&child| syntax.kind(child) == NodeKind::FunctionSignature);
            let Some(signature) = signature else { continue };
            let parts = syntax.children(signature);
            let parameters: Vec<usize> = parts
                .iter()
                .filter(|&part| syntax.kind(part) == NodeKind::ParameterClause)
                .flat_map(|clause| syntax.children(clause))
                .filter(|&child| syntax.kind(child) == NodeKind::Parameter)
                .collect();
            let Some(&first) = parameters.first() else { continue };
            let returned = parts
                .iter()
                .find(|&part| syntax.kind(part) == NodeKind::ReturnClause)
                .map(|clause| node_text(file, clause).trim_start_matches("->").trim());
            let notifying = returned.is_none_or(|returned| NOTIFYING_RETURNS.contains(&returned));
            if parameters.len() == 1 && !notifying {
                continue;
            }
            // A parameter list cut off at the end of the file has its parameter past the last token.
            let Some(label) = file.tokens.get(token_at(file, syntax.nodes[first].start as usize)) else { continue };
            if label.text(&file.text) == "_" {
                continue;
            }
            let delegating: Box<[u64]> = parameters
                .iter()
                .filter_map(|&parameter| plain_type(node_text(file, parameter)))
                .map(name_key)
                .collect();
            if delegating.is_empty() {
                continue;
            }
            let Some(name) = word_after(function, "func") else { continue };
            let token = &file.tokens[name];
            reporter.report_pending(
                (token.start(), token.end()),
                token.text(&file.text),
                Check::Delegating(
                    name_key(protocol),
                    super::delegates::method_signature(file, function, token.text(&file.text)),
                    delegating,
                ),
                |name, _| {
                    format!("Make the delegating object the unlabeled first parameter of `{name}`, such as `_ sender: Sender`.")
                },
                None,
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "protocol PaneDelegate: AnyObject {\n  func pane(_ pane: Pane, didMove index: Int)\n  func paneDidClose(_ pane: Pane)\n  func numberOfTabs(in pane: Pane) -> Int\n  func refresh()\n}\nfinal class Pane {\n  weak var delegate: PaneDelegate?\n  func close() { delegate?.paneDidClose(self) }\n}",
                "protocol Loader {\n  func load(url: URL, into cache: Cache)\n}\nfinal class Cache {\n  var loader: Loader?\n  func fill(_ url: URL) { loader?.load(url: url, into: Cache()) }\n}",
                "protocol Fetcher: AnyObject {\n  var owner: Session? { get set }\n  func fetch(from session: Session)\n}\nfinal class Session {\n  var fetcher: Fetcher?\n  func load() {\n    fetcher?.owner = self\n    fetcher?.fetch(from: self)\n  }\n}",
                "protocol PaneDelegate: AnyObject {\n  func didMove(pane: Pane, to index: Int)\n}",
            ]),
            invalid: strings(&[
                "protocol PaneDelegate: AnyObject {\n  func didMove(pane: Pane, to index: Int)\n}\nfinal class Pane {\n  weak var delegate: PaneDelegate?\n  func move(to index: Int) { delegate?.didMove(pane: self, to: index) }\n}",
                "protocol Listener: AnyObject {\n  func changed(table: Table, row: Int)\n}\nfinal class Table {\n  weak var listener: Listener?\n  func select(_ row: Int) { listener?.changed(table: self, row: row) }\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests read the text of the messages the norms write")]
mod tests {
    use super::*;

    #[test]
    fn delegate_first_parameter_follows_registration_to_storage() {
        let protocol = "
            protocol Service {
                func register(delegate: Owner)
                func finish(owner: Owner)
            }
            final class Owner {
                var service: Service?
                func run() { service?.register(delegate: self); service?.finish(owner: self) }
            }";
        let weak = "
            struct Weak<T> {
                var value: T
            }";
        for body in [
            "saved = delegate",
            "let target = delegate; self.saved = target",
            "let add = { [weak self] in self?.owners.append(Weak(value: delegate)) }; add()",
            "child.delegate = delegate",
            "child.start(delegate: delegate)",
            "let coordinator = Child(); coordinator.start(delegate: delegate)",
            "var coordinator: Child; coordinator = child; coordinator.start(delegate: delegate)",
        ] {
            let implementation = format!(
                "
                final class Store: Service {{
                    var child: Child
                    var saved: Owner?
                    var owners: [Weak<Owner>] = []
                    func register(delegate: Owner) {{ {body} }}
                    func finish(owner: Owner) {{ owner.refresh() }}
                }}
                final class Child {{
                    var delegate: Owner?
                    func start(delegate: Owner) {{ self.delegate = delegate }}
                }}"
            );
            let findings = crate::module::settled(DelegateFirstParameter, &[protocol, &implementation, weak]);
            assert_eq!(findings[0].len(), 1, "{body}: {:?}", findings[0]);
            assert!(findings[0][0].message.contains("`finish`"), "{body}");
        }
        let implementation = "
            final class Store: Service {
                let child: Child
                func register(delegate: Owner) { child.start(delegate: delegate) }
                func finish(owner: Owner) { owner.refresh() }
            }
            final class Child {
                func start(delegate: Owner) { delegate.refresh() }
            }";
        assert_eq!(crate::module::settled(DelegateFirstParameter, &[protocol, implementation])[0].len(), 2);
    }

    fn messages(source: &str) -> Vec<String> {
        crate::module::settled(AcronymCase, &[source])[0].iter().map(|finding| finding.message.clone()).collect()
    }

    fn consistent_messages(source: &str, acronyms: Option<&[&str]>) -> Vec<String> {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("consistent".to_string()));
        if let Some(acronyms) = acronyms {
            options.values.insert(
                "acronyms".to_string(),
                toml::Value::Array(strings(acronyms).into_iter().map(toml::Value::String).collect()),
            );
        }
        crate::module::settled_with(AcronymCase, &[source], Vec::new(), &options)[0]
            .iter()
            .map(|finding| finding.message.clone())
            .collect()
    }

    #[test]
    fn acronymCase_WithOverlappingAcronyms_PrefersTheLongestSpan() {
        let source = "let HTTPSs = 0\nlet firstUrl = 0\nlet secondUrl = 0\nlet thirdUrl = 0\n";

        assert_eq!(
            consistent_messages(source, None),
            ["Rename `HTTPSs` to `Httpss` to match how the rest of this file writes acronyms."]
        );
    }

    #[test]
    fn acronymCase_WithDuplicateConfiguredAcronyms_CountsEachSpanOnce() {
        let source = "let userID = 0\nlet firstId = 0\nlet secondId = 0\n";

        assert_eq!(
            consistent_messages(source, Some(&["ID", "ID"])),
            ["Rename `userID` to `userId` to match how the rest of this file writes acronyms."]
        );
    }

    #[test]
    fn acronymCase_WithANonAsciiConfiguredAcronym_TitleCasesItsCharacters() {
        let source = "let prefixÉÜ = 0\nlet firstUrl = 0\nlet secondUrl = 0\n";

        assert_eq!(
            consistent_messages(source, Some(&["ÉÜ", "URL"])),
            ["Rename `prefixÉÜ` to `prefixÉü` to match how the rest of this file writes acronyms."]
        );
    }

    #[test]
    fn acronymCase_WithAWordThatIsIpPlusSOrIps_NamesBothReadingsAndRenamesNothing() {
        let found = messages("struct IpsCrashReport {}\n");

        assert_eq!(found.len(), 1);
        assert!(found[0].contains("`IPs`") && found[0].contains("`IPS`"), "{found:?}");
        assert!(!found[0].starts_with("Rename"), "{found:?}");
    }

    #[test]
    fn acronymCase_WithIosThatIsIoPlusSOrIos_NamesThePluralAndRenamesNothing() {
        let found = messages("let minimumIosVersion = 17\n");

        assert_eq!(found.len(), 1);
        assert!(found[0].contains("`IOs`") && found[0].contains("iOS"), "{found:?}");
        assert!(!found[0].starts_with("Rename"), "{found:?}");
    }

    #[test]
    fn acronymCase_WithACodablePropertyWithoutCodingKeys_NamesTheKeyThatChanges() {
        let found = messages("struct User: Codable {\n  var userId: Int\n}\n");

        assert_eq!(found.len(), 1);
        assert!(found[0].contains("key it is coded under changes") && found[0].contains("`userID`"), "{found:?}");
        assert!(messages("final class User: Codable {\n  var userId = 1\n}\n")[0].contains("key it is coded under"));
        assert!(
            messages("struct Outer {\n  struct User: Codable {\n    var userId: Int\n  }\n}\n")[0]
                .contains("key it is coded under")
        );
    }

    #[test]
    fn acronymCase_WithAPropertyThatIsNotCoded_RenamesPlainly() {
        for source in [
            "struct User {\n  var userId: Int\n}\n",
            "struct User: Codable {\n  static var userId = 1\n}\n",
            "struct User: Codable {\n  var userId: Int { 1 }\n}\n",
            "struct User: Codable {\n  let userId = 1\n}\n",
        ] {
            let found = messages(source);
            assert_eq!(found.len(), 1, "{source}");
            assert!(!found[0].contains("coded"), "{found:?}");
        }
    }

    #[test]
    fn acronymCase_WithCodingKeysThatSpellTheKey_RenamesPlainlyAndNamesTheCaseWithoutOne() {
        let explicit = "struct User: Codable {\n  var userId: Int\n  enum CodingKeys: String, CodingKey {\n    case userId = \"user_id\"\n  }\n}\n";
        let found = messages(explicit);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|message| !message.contains("coded")), "{found:?}");

        let implicit = "struct User: Codable {\n  var userId: Int\n  enum CodingKeys: String, CodingKey {\n    case userId\n  }\n}\n";
        let found = messages(implicit);
        assert_eq!(found.len(), 2);
        assert!(found[0].contains("write its `CodingKeys` case as `userID = \"userId\"`"), "{found:?}");
        assert!(found[1].contains("string it is coded as changes"), "{found:?}");
    }

    #[test]
    fn acronymCase_WithCodingKeysInAnExtension_RenamesPlainly() {
        let found = crate::module::settled(
            AcronymCase,
            &[
                "struct User: Codable {\n  var userId: Int\n}\n",
                "extension User {\n  enum CodingKeys: String, CodingKey {\n    case userId = \"user_id\"\n  }\n}\n",
            ],
        );

        assert!(found[0].iter().all(|finding| !finding.message.contains("coded")));
    }

    #[test]
    fn acronymCase_WithACodableDeclaredInAnotherFile_NamesTheKeyThatChanges() {
        let found = crate::module::settled(
            AcronymCase,
            &["struct User {\n  var userId: Int\n}\n", "extension User: Codable {}\n"],
        );

        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].message.contains("key it is coded under changes"));
    }

    #[test]
    fn acronymCase_WithARawTypeWrittenAsATypealiasOfString_NamesTheRawValueThatChanges() {
        let found = crate::module::settled(
            AcronymCase,
            &["typealias Text = String\n", "enum Kind: Text {\n  case rawJson\n  case userId = \"user\"\n}\n"],
        );

        assert_eq!(found[1].len(), 2);
        assert!(found[1][0].message.contains("string it is coded as changes"), "{:?}", found[1]);
        assert!(!found[1][1].message.contains("coded"), "{:?}", found[1]);
    }

    #[test]
    fn acronymCase_WithARawTypeWrittenAsATypealiasOfInt_RenamesPlainly() {
        let found = crate::module::settled(
            AcronymCase,
            &["typealias Number = Int\n", "enum Kind: Number {\n  case rawJson\n}\n"],
        );

        assert_eq!(found[1].len(), 1);
        assert!(!found[1][0].message.contains("coded"), "{:?}", found[1]);
    }

    #[test]
    fn acronymCase_WithCodingKeyGivenByAnExtension_NamesTheRawValueThatChanges() {
        let found = crate::module::settled(
            AcronymCase,
            &["enum Keys {\n  case rawJson\n}\n", "extension Keys: CodingKey {}\n"],
        );

        assert_eq!(found[0].len(), 1);
        assert!(found[0][0].message.contains("string it is coded as changes"), "{:?}", found[0]);
    }

    #[test]
    fn acronymCase_WithCodingKeysWhoseRawTypeIsATypealiasAndThatSpellTheKey_RenamesPlainly() {
        let found = crate::module::settled(
            AcronymCase,
            &[
                "typealias Text = String\n",
                "struct User: Codable {\n  var userId: Int\n  enum CodingKeys: Text, CodingKey {\n    case userId = \"user_id\"\n  }\n}\n",
            ],
        );

        assert_eq!(found[1].len(), 2);
        assert!(found[1].iter().all(|finding| !finding.message.contains("coded")), "{:?}", found[1]);
    }

    #[test]
    fn acronymCase_WithCodableGivenByAMacro_NamesTheKeyThatChanges() {
        let found = crate::module::settled(
            AcronymCase,
            &[
                "@attached(extension, conformances: Codable)\nmacro AutoCodable() = #externalMacro(module: \"M\", type: \"T\")\n",
                "@AutoCodable\nstruct User {\n  var userId: Int\n}\n",
            ],
        );

        assert_eq!(found[1].len(), 1);
        assert!(found[1][0].message.contains("key it is coded under changes"), "{:?}", found[1]);
    }

    #[test]
    fn acronymCase_WithAMacroThatAddsNoCodable_RenamesPlainly() {
        let found = crate::module::settled(
            AcronymCase,
            &[
                "@attached(extension, conformances: Sendable)\nmacro AutoSendable() = #externalMacro(module: \"M\", type: \"T\")\n",
                "@AutoSendable\nstruct User {\n  var userId: Int\n}\n",
            ],
        );

        assert_eq!(found[1].len(), 1);
        assert!(!found[1][0].message.contains("coded"), "{:?}", found[1]);
    }

    #[test]
    fn acronymCase_WithACaseThatCodesAsItsName_NamesTheRawValueThatChanges() {
        let implicit = messages("enum Kind: String {\n  case rawJson\n}\n");
        assert!(
            implicit[0].contains("string it is coded as changes") && implicit[0].contains("`rawJSON = \"rawJson\"`")
        );

        let keys = messages("enum Keys: CodingKey {\n  case rawJson\n}\n");
        assert!(keys[0].contains("string it is coded as changes"));

        let integer_keys = messages("enum Keys: Int, CodingKey {\n  case rawJson = 1\n}\n");
        assert!(integer_keys[0].contains("string it is coded as changes"));

        for source in [
            "enum Kind: String {\n  case rawJson = \"raw\"\n}\n",
            "enum Kind: Int {\n  case rawJson\n}\n",
            "enum Kind {\n  case rawJson\n}\n",
            "enum Keys: String, CodingKey {\n  case rawJson = \"raw\"\n}\n",
        ] {
            assert!(!messages(source)[0].contains("coded"), "{source}");
        }
    }

    #[test]
    fn acronymCase_WithAnUnambiguousPlural_StillRenames() {
        assert_eq!(messages("let urlsWithIds = 1\n").len(), 1);
        assert!(messages("let imageUrls = 1\n")[0].contains("`imageURLs`"));
    }

    #[test]
    fn defaultAcronym_MatchesEveryEntryInAcronymsAndPlurals() {
        assert_eq!(ACRONYMS.iter().map(|acronym| acronym.len() + 1).max(), Some(6));
        for &acronym in ACRONYMS {
            let mut chars = acronym.chars();
            let first = chars.next().unwrap();
            let titled = format!("{first}{}", chars.as_str().to_ascii_lowercase());
            let lower = acronym.to_ascii_lowercase();
            assert_eq!(default_acronym(acronym), Some(acronym), "{acronym}");
            assert_eq!(default_acronym(&titled), Some(acronym), "{titled}");
            assert_eq!(default_acronym(&lower), Some(acronym), "{lower}");
            assert_eq!(acronym_in(&titled, ACRONYMS, true), acronym_in(&titled, ACRONYMS, false));
            let plural = format!("{titled}s");
            assert_eq!(acronym_in(&plural, ACRONYMS, true), acronym_in(&plural, ACRONYMS, false), "{plural}");
        }
        assert_eq!(acronym_in("Https", ACRONYMS, true), Some("HTTPS".to_string()));
        assert_eq!(acronym_in("Httpss", ACRONYMS, true), None);
        assert_eq!(acronym_in("Csss", ACRONYMS, true), None);
        assert_eq!(acronym_in("FooBar", &["FOOBAR"], false), Some("FOOBAR".to_string()));
    }

    #[test]
    fn delegateFirstParameter_ReadsTheDelegatingTypeInAnotherFile() {
        let found = |sources: &[&str]| -> Vec<usize> {
            crate::module::settled(DelegateFirstParameter, sources).iter().map(Vec::len).collect()
        };
        let protocol = "protocol Listener: AnyObject {\n  func changed(table: Table, row: Int)\n}\n";
        let holder = "final class Table {\n  weak var listener: Listener?\n  func select(_ row: Int) { listener?.changed(table: self, row: row) }\n}\n";
        let caller = "final class Table {\n  weak var listener: Listener?\n  func select(_ row: Int) { listener?.changed(table: Table(), row: row) }\n}\n";
        let nested = "final class Pane {\n  protocol Delegate: AnyObject {\n    func moved(pane: Pane)\n  }\n  weak var delegate: Delegate?\n  func move() { delegate?.moved(pane: self) }\n}\n";

        assert_eq!(found(&[protocol]), vec![0]);
        assert_eq!(found(&[protocol, holder]), vec![1, 0]);
        assert_eq!(found(&[protocol, caller]), vec![0, 0]);
        assert_eq!(found(&[nested]), vec![1]);
        let other = "protocol Listener: AnyObject {\n  func changed(table: Table, row: Int)\n  func resized(width: Int, height: Int)\n}\n";
        assert_eq!(found(&[other, holder]), vec![1, 0]);
        let parent =
            "protocol Base: AnyObject {\n  func changed(table: Table, row: Int)\n}\nprotocol Listener: Base {}\n";
        assert_eq!(found(&[parent, holder]), vec![1, 0]);
    }

    #[test]
    fn acronymCase_WithProtocolRequirement_ReportsOnlyProtocolAndNonRequirements() {
        let objc = "@protocol NSObject\n@end\n@protocol LegacyMedia <NSObject>\n@property NSString *userId;\n@end\n";
        let facts = crate::sdk::Facts::known(&[]).with_objc(objc);
        let found = crate::module::settled_with_sdk(
            AcronymCase,
            &[
                "protocol Media {\n  var userId: Int { get }\n  func loadUrl()\n}\nprotocol KindProto {\n  static var rawJson: Self { get }\n}\n",
                "struct Store: Media {\n  var userId = 1\n  func loadUrl() {}\n  var otherUrl = \"\"\n}\n",
                "final class DirectClass: Media {\n  var userId = 1\n  func loadUrl() {}\n}\n",
                "struct CodableStore: Codable, Media {\n  var userId: Int\n  func loadUrl() {}\n  var otherUrl: String\n}\n",
                "final class ExternalMedia: NSObject, LegacyMedia {\n  var userId = \"\"\n  var otherUrl = \"\"\n}\n",
                "enum Kind: String, KindProto {\n  case rawJson\n  case other(userId: Int)\n}\n",
                "struct UnknownOnly: UnfetchedProto {\n  var userId = 1\n}\n",
            ],
            facts,
        );
        let names = |findings: &[crate::norm::Finding]| -> Vec<String> {
            findings.iter().map(|finding| finding.message.split('`').nth(1).unwrap_or("").to_string()).collect()
        };

        assert_eq!(names(&found[0]), ["userId", "loadUrl", "rawJson"]);
        assert_eq!(names(&found[1]), ["otherUrl"]);
        assert!(found[2].is_empty(), "{:?}", found[2]);
        assert_eq!(names(&found[3]), ["otherUrl"]);
        assert!(found[3][0].message.contains("key it is coded under changes"), "{:?}", found[3]);
        assert_eq!(names(&found[4]), ["otherUrl"]);
        assert_eq!(names(&found[5]), ["userId"]);
        assert_eq!(names(&found[6]), ["userId"]);
    }

    #[test]
    fn acronymCase_WithCodingKeysRawAliasBackticksAndAmbiguousPluralWitness_MatchesSwiftSemantics() {
        let found = crate::module::settled(
            AcronymCase,
            &[
                "typealias Text = String\n\
                 protocol Media {\n  var userId: Int { get }\n  var `httpUrl`: String { get }\n}\n\
                 protocol KindProto {\n  static var rawJson: Self { get }\n}\n\
                 protocol Stats {\n  var maxIps: Int { get }\n}\n",
                "struct CodableStore: Codable, Media {\n\
                   var userId: Int\n\
                   var `httpUrl`: String\n\
                   var otherUrl: String\n\
                   enum CodingKeys: String, CodingKey {\n\
                     case userId\n\
                     case otherUrl\n\
                   }\n\
                 }\n",
                "enum Kind: Text, KindProto {\n  case rawJson, otherUrl\n}\n",
                "struct Metrics: Stats {\n  var maxIps = 0\n  var minIosVersion = 17\n}\n",
            ],
        );
        let names = |findings: &[crate::norm::Finding]| -> Vec<String> {
            findings.iter().map(|finding| finding.message.split('`').nth(1).unwrap_or("").to_string()).collect()
        };

        assert_eq!(names(&found[1]), ["otherUrl", "otherUrl"]);
        assert_eq!(names(&found[2]), ["otherUrl"]);
        assert_eq!(names(&found[3]), ["Ios"]);
    }

    #[test]
    fn acronymCase_WithLargeEnumAndManyProperties_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("enum Big {\n");
        for i in 0..2_000 {
            let _ = writeln!(source, "  case item{i}(userId: Int)");
        }
        source.push_str("}\nstruct Holder {\n");
        for i in 0..500 {
            let _ = writeln!(source, "  var userId{i} = 0");
        }
        source.push_str("}\n");

        let started = std::time::Instant::now();
        let file = SourceFile::parse("App/Big.swift", source);
        let mut reporter = Reporter::new(AcronymCase.id(), crate::norm::Severity::Warning);
        AcronymCase.check(&file, &Options::default(), &mut reporter).unwrap();
        assert_eq!(reporter.findings.len(), 5_000);
        assert!(started.elapsed().as_secs_f64() < 2.0, "took {:?}", started.elapsed());
    }
}
