use super::nodes::{code_slice, function_name_token, is_test_function, node_text};
use super::types::Types;
use super::{has_word_prefix, regex, strings};
use crate::module::{Check, Query, inherited, name_key, qualified_key};
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter, StyleExamples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::TokenKind;
use crate::syntax::{Context, DeclKind, NodeKind, SourceFile};

pub(super) struct ProtocolSuffix;

impl Norm for ProtocolSuffix {
    norm_meta! {
        id: "protocol-suffix",
        file_local: true,
        group: Naming,
        on_by_default: false,
        description: "End a protocol name with `Protocol` (options: suffix, allowed)",
        options: &[
            OptionSpec::string("suffix", "Protocol"),
            OptionSpec::strings("allowed", &[]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let suffix = options.string("suffix", "Protocol");
        let allowed = options.strings("allowed", &[]);
        for decl in &file.decls {
            if decl.kind != DeclKind::Protocol {
                continue;
            }
            let (Some(name), Some(token)) = (&decl.name, decl.name_token) else { continue };
            #[expect(clippy::disallowed_methods, reason = "the norm checks the spelling of the protocol's name itself")]
            if !name.ends_with(suffix) && !allowed.iter().any(|known| known == name) {
                let token = &file.tokens[token];
                reporter.report(
                    token.start(),
                    token.end(),
                    format!("Rename the protocol `{name}` to `{name}{suffix}`."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["protocol ReminderRepositoryProtocol {}"]),
            invalid: strings(&["protocol ReminderRepository {}", "protocol Loadable: Sendable {}"]),
            ..Examples::default()
        }
    }
}

pub(super) struct BoolNamePrefix;

impl Norm for BoolNamePrefix {
    norm_meta! {
        id: "bool-name-prefix",
        known_problems: &[
            "Whether a name leads with a third-person verb or holds a past participle is read from its spelling, as regula carries no dictionary: a first word ending in `s` (not `ss` or `us`), or a first or last word ending in `ed`, counts as one. A noun so spelled, such as `canvas`, `bias` or `speed`, therefore passes as an assertion and is not reported. Set `accept_verb_forms = false` to report such names too.",
        ],
        group: Naming,
        description: "Name a Boolean as an assertion about its owner (is, has, should, can, did, allows, needs, ...), as the Swift API Design Guidelines ask; a name led by a third-person verb (`throws...`) or a past participle (`completed`, `...Supported`) already reads so unless `accept_verb_forms = false`; a property counts as Boolean when it is annotated `Bool` or its initial value is a Boolean literal, `!`, `&&` or `||` of Booleans, an `is` check, or a comparison of two values of the same known type (options: prefixes, exempt_suffixes, matched by whole words and ignoring case, accept_verb_forms)",
        options: &[
            OptionSpec::strings("prefixes", BOOL_PREFIXES),
            OptionSpec::strings("exempt_suffixes", &[]),
            OptionSpec::boolean("accept_verb_forms", true),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let prefixes = bool_prefixes(options);
        let exempt = options.strings("exempt_suffixes", &[]);
        let verb_forms = options.boolean("accept_verb_forms", true);
        for decl in file.decls.iter().filter(|decl| !decl.has_modifier("override")) {
            let witness_owner = member_requirement_owner(file, decl.parent);
            for bound in file.bound_of(decl) {
                let token = bound.token;
                if file.tokens[token].kind != TokenKind::Ident {
                    continue;
                }
                let full = file.token_text(token).trim_matches('`');
                let name = full.trim_start_matches('_');
                if name.is_empty() {
                    continue;
                }
                if !Types::may_be_bool(file, bound) || has_word_prefix(name, &prefixes) {
                    continue;
                }
                let words = camel_words(name);
                if (verb_forms && reads_as_assertion(&words))
                    || exempt.iter().any(|suffix| ends_with_words(&words, &camel_words(suffix)))
                {
                    continue;
                }
                let types = file.types();
                let callee = if types.is_bool_candidate(bound) {
                    None
                } else {
                    let Some(callee) = types.unresolved_call(bound) else { continue };
                    Some(name_key(callee))
                };
                let token = &file.tokens[token];
                let check = match witness_owner {
                    Some(owner) => {
                        let (owner_path, owner_name) = owner_keys_of(file, owner);
                        Check::BoolMember { callee, owner_path, owner_name }
                    }
                    None => Check::BoolName(callee),
                };
                reporter.report_pending((token.start(), token.end()), full, check, bool_message, None);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "var isLoading = false",
                "@abi(var ready: Bool)\npublic var isReady: Bool = false",
                "let hasChildren: Bool",
                "var count = 0",
                "var closeCalled = false",
                "var didResolveSurface = false",
                "var needsLayout = true",
                "final class V: NSView {\n  override var mouseDownCanMoveWindow: Bool { true }\n}",
                "var throwsErrorOnFirstAdapt = false",
                "var completed = false",
                "var errored = false",
                "var done = false",
                "let multicastSupported: Bool",
                "var called = false",
                "private var _isLoading = false",
                "let count = 1\nlet isEmpty = count == 0",
                "let same = left.id == right.id",
                "let (a, b) = pair",
                "let a = load",
            ]),
            invalid: strings(&[
                "var loading = false",
                "private var _loading = false",
                "let verbose: Bool",
                "struct S {\n  private(set) var allow: Bool = true\n}",
                "var status = false",
                "let count = 1\nlet empty = count == 0",
                "let enabled = true\nlet hidden = !enabled",
                "var (total, flag) = (1, false)",
                "let (count, (toggle, label)) = (1, (true, \"x\"))",
                "let (_, ready): (Int, Bool) = pair()",
                "let size = 1, visible = true",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("accept_verb_forms".to_string(), toml::Value::Boolean(false))],
            Examples {
                valid: strings(&["var isFinished = false"]),
                invalid: strings(&[
                    "var finished = false",
                    "var succeeds = false",
                    "let multicastSupported: Bool",
                    "var closeCalled = false",
                ]),
                ..Examples::default()
            },
        )]
    }
}

pub(super) struct EventHandlerPrefix;

impl Norm for EventHandlerPrefix {
    norm_meta! {
        id: "event-handler-prefix",
        group: Naming,
        description: "Name an event handler `did...` or `will...`, not `handle...` or `on...`; an `on...` function that registers a closure (a parameter written with a function type) is exempt, one with a parameter type neither the run nor the SDK declares is left alone because that type may name a function type, and so is a `@Test` function, which the test framework calls and which is named for what it checks (options: forbidden, registration)",
        options: &[
            OptionSpec::strings("forbidden", &["handle", "on"]),
            OptionSpec::strings("registration", &["on"]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let forbidden = options.strings("forbidden", &["handle", "on"]);
        let registration = options.strings("registration", &["on"]);
        for (index, decl) in file.decls.iter().enumerate() {
            if decl.kind != DeclKind::Func || decl.has_modifier("override") || decl.has_attribute("@Test") {
                continue;
            }
            let (Some(name), Some(token)) = (&decl.name, decl.name_token) else { continue };
            let registers = has_word_prefix(name, &registration);
            if registers && takes_closure(file, token) || returns_self(file, decl, token) {
                continue;
            }
            if has_word_prefix(name, &forbidden) {
                let token = &file.tokens[token];
                reporter.report(
                    token.start(),
                    token.end(),
                    format!("Rename the handler `{name}` to say what happened, such as `did…` or `will…`."),
                );
                if registers {
                    let generic: Vec<&str> = std::iter::successors(Some(index), |&at| file.decls[at].parent)
                        .flat_map(|at| super::delegates::generic_parameters(file, at))
                        .collect();
                    super::delegates::parameter_types(file, index, |written, existential| {
                        if !existential && !matches!(written, "Any" | "Self") && !generic.contains(&written) {
                            reporter.unless(Query::Not(Box::new(Query::KnownType(written.to_string()))));
                        }
                    });
                }
                if let Some(owner) = member_requirement_owner(file, decl.parent) {
                    exempt_protocol_witness(file, owner, name.trim_matches('`'), reporter);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func didTapSaveButton() {}",
                "func once() {}",
                "func handler() {}",
                "func onClose(_ handler: @escaping @Sendable (Key) -> Void) {}",
                "func onCancel(perform action: () -> Void) {}",
                "final class Sink: Base {\n  override func onCore(_ event: Event) {}\n}",
                "struct Options {\n  func onFailureImage(_ image: Image?) -> Self { self }\n}",
                "func onProgress(_ block: DownloadProgressBlock?) {}",
                "@Test func onClose_WhenClosed_RemovesEntry() {}",
                "struct T {\n  @Test\n  func onClose_WhenEvicted_ReportsIt() {}\n}",
                "@Test(\"closing\") func handleClose_WhenClosed_RemovesEntry() {}",
                "@Test(arguments: [1, 2]) func onClose_WhenGiven_RemovesEntry(_ value: Int) {}",
            ]),
            invalid: strings(&[
                "func handleSaveButtonTap() {}",
                "func onRowSelected() {}",
                "func onClose_WhenEvicted_ReportsIt() {}",
                "func handleCompletion(_ completion: () -> Void) {}",
            ]),
            ..Examples::default()
        }
    }
}

fn camel_words(name: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    for (at, c) in name.char_indices() {
        if c == '_' {
            words.push(&name[start..at]);
            start = at + 1;
            previous = None;
            continue;
        }
        if c.is_uppercase() && previous.is_some_and(|previous| !previous.is_uppercase()) {
            words.push(&name[start..at]);
            start = at;
        }
        previous = Some(c);
    }
    words.push(&name[start..]);
    words.retain(|word| !word.is_empty());
    words
}

fn ends_with_words(words: &[&str], suffix: &[&str]) -> bool {
    words.len() >= suffix.len()
        && words[words.len() - suffix.len()..]
            .iter()
            .zip(suffix)
            .all(|(word, other)| word.to_lowercase() == other.to_lowercase())
}

fn reads_as_assertion(words: &[&str]) -> bool {
    let (Some(first), Some(last)) = (words.first(), words.last()) else { return false };
    let ends = |word: &str, suffix: &str| {
        word.len() > 3 && word.as_bytes()[word.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
    };
    let participle = |word: &str| word.eq_ignore_ascii_case("done") || ends(word, "ed");
    let third_person = ends(first, "s") && !ends(first, "ss") && !ends(first, "us");
    participle(first) || participle(last) || third_person
}

#[expect(clippy::disallowed_methods, reason = "the norm checks the English words of the Boolean's name itself")]
fn suggested_bool_name(name: &str, prefixes: &[&str], verb_forms: bool) -> Option<String> {
    let first_word_end = name.find(|c: char| c.is_uppercase()).unwrap_or(name.len());
    let word = &name[..first_word_end];
    let participle = word.len() > 3 && (word.ends_with("ing") || (!verb_forms && word.ends_with("ed")));
    (participle && prefixes.contains(&"is")).then(|| format!("is{}", upper_first(name)))
}

const BOOL_PREFIXES: &[&str] = &[
    "is", "has", "should", "can", "did", "will", "was", "allows", "needs", "wants", "uses", "supports", "requires",
    "contains", "accepts", "shows", "includes",
];

fn bool_prefixes(options: &Options) -> Vec<&str> {
    options.strings("prefixes", BOOL_PREFIXES)
}

#[expect(clippy::disallowed_methods, reason = "the norm checks the spelling of the Boolean's name itself")]
fn bool_message(full: &str, options: &Options) -> String {
    let prefixes = bool_prefixes(options);
    let verb_forms = options.boolean("accept_verb_forms", true);
    let name = full.trim_start_matches('_');
    let underscores = &full[..full.len() - name.len()];
    match suggested_bool_name(name, &prefixes, verb_forms) {
        Some(renamed) => {
            let rest: Vec<&&str> = prefixes.iter().filter(|prefix| !renamed.starts_with(**prefix)).collect();
            let others = match rest[..] {
                [first, second, ..] => format!(", or start it with another prefix such as `{first}` or `{second}`"),
                [first] => format!(", or start it with `{first}`"),
                [] => String::new(),
            };
            format!("Rename the Boolean `{full}` to `{underscores}{renamed}`{others}.")
        }
        None => match &prefixes[..] {
            [first, second, ..] => format!(
                "Rename the Boolean `{full}` so that it reads as an assertion about its owner, such as `{underscores}{first}…` or `{underscores}{second}…`."
            ),
            _ => format!("Rename the Boolean `{full}` so that it reads as an assertion about its owner."),
        },
    }
}

pub(super) const ACRONYMS: &[&str] = &[
    "API", "CPU", "CSS", "CSV", "DNS", "GPU", "HTML", "HTTP", "HTTPS", "ID", "IO", "IP", "JSON", "PDF", "RGB", "SQL",
    "SDK", "SSH", "TCP", "TLS", "UDP", "UI", "URL", "URI", "UTF", "UUID", "XML",
];

fn upper_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect()
}

pub(super) fn lower_first(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let run = chars.iter().take_while(|c| c.is_uppercase()).count();
    let plural = chars.get(run) == Some(&'s') && chars.get(run + 1).is_none_or(|c| c.is_uppercase());
    let followed_by_lower = chars.get(run).is_some_and(|c| c.is_lowercase()) && !plural;
    let lowered = if run > 1 && followed_by_lower { run - 1 } else { run.max(1) };
    text.chars()
        .enumerate()
        .flat_map(|(at, c)| if at < lowered { c.to_lowercase().collect::<Vec<_>>() } else { vec![c] })
        .collect()
}

#[expect(clippy::disallowed_methods, reason = "the norm checks the shape of the localization key itself")]
fn localization_key(literal: &str) -> Option<String> {
    let inner = literal.trim_matches('"');
    if !inner.contains(['.', '_', '-']) {
        return None;
    }
    let segments: Vec<String> = inner
        .split(['.', '_'])
        .map(|segment| {
            let words: Vec<&str> = segment.split('-').filter(|word| !word.is_empty()).collect();
            let joined: String = words
                .iter()
                .enumerate()
                .map(|(position, word)| if position == 0 { lower_first(word) } else { upper_first(word) })
                .collect();
            joined
        })
        .filter(|segment| !segment.is_empty())
        .collect();
    Some(format!("\"{}\"", segments.join(".")))
}

fn takes_closure(file: &SourceFile, name: usize) -> bool {
    let mut parameters = file.code_between(name + 1, file.tokens.len().saturating_sub(1));
    let Some(open) = parameters.find(|&index| file.token_text(index) == "(") else { return false };
    let Some(close) = file.closing(open) else { return false };
    file.code_between(open + 1, close).any(|index| file.token_text(index) == "->")
}

fn returns_self(file: &SourceFile, decl: &crate::syntax::Decl, name: usize) -> bool {
    let last = decl.body.map_or(decl.last, |(open, _)| open);
    let mut after = file.code_between(name + 1, last);
    let Some(open) = after.find(|&index| file.token_text(index) == "(") else { return false };
    let Some(close) = file.closing(open) else { return false };
    let mut tail =
        file.code_between(close + 1, last).map(|index| file.token_text(index)).take_while(|&text| text != "{");
    tail.any(|text| text == "->") && tail.next() == Some("Self")
}

const LOCALIZATION_KEY_PATTERN: &str = r#"^"[a-z][A-Za-z0-9]*(\.[a-z][A-Za-z0-9]*)+"$"#;

pub(super) struct LocalizationKeyShape;

impl Norm for LocalizationKeyShape {
    norm_meta! {
        id: "localization-key-shape",
        group: Naming,
        on_by_default: false,
        description: "Write a localization key as dot-separated lowerCamelCase, such as `settings.general.title` (option: pattern)",
        options: &[OptionSpec::string("pattern", LOCALIZATION_KEY_PATTERN)],
    }
    fn validate_options(&self, options: &Options) -> Result<(), String> {
        regex(options.string("pattern", LOCALIZATION_KEY_PATTERN))?;
        Ok(())
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let pattern = regex(options.string("pattern", LOCALIZATION_KEY_PATTERN))?;
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let (Some(callee), Some(list)) = (parts.first(), parts.get(1)) else { continue };
            if syntax.kind(list) != NodeKind::ArgumentList
                || !matches!(node_text(file, callee), "String" | "Swift.String" | "String.init" | "Swift.String.init")
            {
                continue;
            }
            let Some(argument) = syntax.children(list).into_iter().next() else { continue };
            let &[label, colon, ..] = code_slice(file, argument) else { continue };
            if file.code_text(label) != "localized" || file.code_text(colon) != ":" {
                continue;
            }
            let Some([value]) = syntax.children(argument).exact() else { continue };
            let &[key] = code_slice(file, value) else { continue };
            if syntax.kind(value) != NodeKind::StringLiteralExpr || file.code_token(key).kind != TokenKind::String {
                continue;
            }
            let text = file.code_text(key);
            #[expect(clippy::disallowed_methods, reason = "`\\(` opens an interpolation in a Swift string literal")]
            if text.contains("\\(") || pattern.is_match(text) {
                continue;
            }
            let token = file.code_token(key);
            let suggested = localization_key(text).filter(|suggested| pattern.is_match(suggested));
            let message = if let Some(suggested) = suggested {
                format!("Rename the localization key `{text}` to `{suggested}`, dot-separated lowerCamelCase.")
            } else {
                format!(
                    "Write the localization key `{text}` as dot-separated lowerCamelCase, such as `\"settings.general.title\"`."
                )
            };
            reporter.report(token.start(), token.end(), message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                r#"let t = String(localized: "settings.general.title", defaultValue: "General")"#,
                r#"let t = String(localized: "command.hardReloadPage", defaultValue: "Reload")"#,
                r#"let t = Label(localized: "SettingsGeneralTitle")"#,
                r#"let t = String(format: "SettingsGeneralTitle")"#,
            ]),
            invalid: strings(&[
                r#"let t = String(localized: "SettingsGeneralTitle", defaultValue: "General")"#,
                r#"let t = String(localized: "settings_general_title", defaultValue: "General")"#,
                "let t = String(\n  localized: \"browser.open-in-default.help\",\n  defaultValue: \"Open\"\n)",
                r#"let t = String.init(localized: "SettingsGeneralTitle")"#,
            ]),
            ..Examples::default()
        }
    }
}

fn mirrors_c(file: &SourceFile, bound: &crate::syntax::Bound, name: &str) -> bool {
    let c_type = bound.annotation.map(|node| node_text(file, node).trim()).is_some_and(|annotation| {
        let mut chars = annotation.chars();
        chars.next() == Some('C')
            && chars.next().is_some_and(char::is_uppercase)
            && annotation.chars().all(char::is_alphanumeric)
    });
    let same_name =
        bound.value.is_some_and(|value| code_slice(file, value).iter().any(|&index| file.code_text(index) == name));
    c_type || same_name
}

const SCREAMING_CONSTANT: &str = r"^[A-Z][A-Z0-9]*(_[A-Z0-9]+)+$|^[A-Z]{2,}[0-9]*$";

pub(super) struct ConstantNaming;

impl Norm for ConstantNaming {
    norm_meta! {
        id: "constant-naming",
        group: Naming,
        description: "Name a constant in lowerCamelCase, without a `k` prefix or SCREAMING_SNAKE_CASE; the suggested name keeps the words in `acronyms` uppercase, and a name matching a pattern in `allowed`, such as one that mirrors a C macro, stays (options: acronyms, allowed)",
        options: &[
            OptionSpec::strings("acronyms", ACRONYMS),
            OptionSpec::strings("allowed", &[]),
        ],
    }
    fn validate_options(&self, options: &Options) -> Result<(), String> {
        for pattern in options.strings("allowed", &[]) {
            regex(pattern)?;
        }
        Ok(())
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let acronyms = options.strings("acronyms", ACRONYMS);
        let allowed =
            options.strings("allowed", &[]).iter().map(|pattern| regex(pattern)).collect::<Result<Vec<_>, _>>()?;
        let screaming = regex(SCREAMING_CONSTANT)?;
        let hungarian = regex(r"^k[A-Z]")?;
        for decl in file.decls.iter().filter(|decl| decl.context != Context::CodeBody && !decl.has_modifier("override"))
        {
            let witness_owner = member_requirement_owner(file, decl.parent);
            for bound in file.bound_of(decl) {
                let token = bound.token;
                let name = file.token_text(token).trim_matches('`');
                if file.tokens[token].kind != TokenKind::Ident || allowed.iter().any(|pattern| pattern.is_match(name)) {
                    continue;
                }
                let message = if hungarian.is_match(name) {
                    let renamed = lower_first(&name[1..]);
                    format!("Rename `{name}` to `{renamed}`, without the `k` prefix.")
                } else if screaming.is_match(name) && !mirrors_c(file, bound, name) {
                    let renamed: String = name
                        .split('_')
                        .enumerate()
                        .map(|(position, word)| match (position, acronyms.contains(&word)) {
                            (0, _) => word.to_lowercase(),
                            (_, true) => word.to_string(),
                            (_, false) => upper_first(&word.to_lowercase()),
                        })
                        .collect();
                    format!("Rename `{name}` to `{renamed}`; Swift names constants in lowerCamelCase.")
                } else {
                    continue;
                };
                let token = &file.tokens[token];
                reporter.report(token.start(), token.end(), message);
                if let Some(owner) = witness_owner {
                    exempt_protocol_witness(file, owner, name, reporter);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct APIConstants {\n  static let baseURL = \"x\"\n  static let timeoutInterval = 30\n}",
                "let kind = 1",
                "let maxRetryCount = 3",
                "enum Epoll {\n  static let EPOLL_CTL_ADD: CInt = numericCast(CNIOLinux.EPOLL_CTL_ADD)\n  static let EFD_CLOEXEC = CNIOLinux.EFD_CLOEXEC\n}",
                "let DT_BLK: CInt = 6",
            ]),
            invalid: strings(&[
                "let API_BASE_URL = \"...\"",
                "let kMaxRetryCount = 3",
                "var TIMEOUT = 30",
                "let (limit, MAX_COUNT) = (1, 2)",
                "let limit = 1, kTimeout = 2",
            ]),
            ..Examples::default()
        }
    }
}

fn starts_lowercase(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_lowercase)
}

pub(super) struct TypeNameCase;

impl Norm for TypeNameCase {
    norm_meta! {
        id: "type-name-case",
        group: Naming,
        description: "Start the name of a type, protocol, typealias, associated type or generic parameter with an uppercase letter (UpperCamelCase)",
        references: &["https://www.swift.org/documentation/api-design-guidelines/#follow-case-conventions"],
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let mut names = Vec::new();
        for decl in &file.decls {
            if matches!(decl.kind, DeclKind::Typealias | DeclKind::AssociatedType) || decl.kind.is_type() {
                names.extend(decl.name_token);
            }
        }
        for parameter in file.syntax.of_kind(NodeKind::GenericParameter) {
            let tokens = file.code_of(parameter);
            if tokens.first().is_some_and(|&token| file.code_text(token) == "let") {
                continue;
            }
            let before_bound = tokens.iter().position(|&token| file.code_text(token) == ":").unwrap_or(tokens.len());
            let named = tokens[..before_bound].iter().rev().find(|&&token| file.code_text(token) != ",");
            names.extend(named.map(|&token| token as usize));
        }
        for token in names {
            let name = file.token_text(token).trim_matches('`');
            if !starts_lowercase(name) {
                continue;
            }
            let token = &file.tokens[token];
            reporter.report(
                token.start(),
                token.end(),
                format!("Rename `{name}` to start with an uppercase letter; Swift names types in UpperCamelCase."),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct Point {}",
                "class _Hidden {}",
                "protocol Loader {}",
                "typealias Handler = () -> Void",
                "func f<T, U: Equatable>(a: T, b: U) {}",
                "struct Box<Value> {}",
                "protocol P {\n  associatedtype Element\n}",
                "extension point {}",
                "struct Pack<each Item> {}",
                "struct Buffer<let count: Int, Element> {}",
                "let value = 1",
            ]),
            invalid: strings(&[
                "struct point {}",
                "class myClass {}",
                "enum direction {}",
                "actor worker {}",
                "protocol loader {}",
                "typealias handler = () -> Void",
                "protocol P {\n  associatedtype element\n}",
                "func f<t>(a: t) {}",
                "struct Box<value> {}",
                "func f<T, u: Equatable>(a: T, b: u) {}",
                "struct Pack<each item> {}",
            ]),
            ..Examples::default()
        }
    }
}

fn snake_to_camel(name: &str) -> String {
    let spelled =
        |word: &str| if word.chars().any(char::is_lowercase) { word.to_string() } else { word.to_lowercase() };
    let mut words = name.split('_').filter(|word| !word.is_empty());
    let first = words.next().map(|word| lower_first(&spelled(word))).unwrap_or_default();
    words.fold(first, |joined, word| joined + &upper_first(&spelled(word)))
}

enum TestMethod {
    Certain,
    IfTestCase(String),
}

#[expect(clippy::disallowed_methods, reason = "XCTest runs the methods whose names start with `test`")]
fn xctest_method(file: &SourceFile, declaration: usize, name: usize) -> Option<TestMethod> {
    if !file.token_text(name).starts_with("test") {
        return None;
    }
    let tokens = file.code_of(declaration);
    let at = tokens.iter().position(|&token| token as usize == name)?;
    let without_parameters = matches!(tokens.get(at + 1..at + 3), Some(&[open, close])
        if file.code_text(open) == "(" && file.code_text(close) == ")");
    let after = file.decls.partition_point(|decl| decl.first <= name);
    let decl = file.decls.get(after.checked_sub(1)?).filter(|decl| decl.name_token == Some(name))?;
    if !without_parameters || decl.is_static() {
        return None;
    }
    let owner = &file.decls[decl.parent?];
    let named = match owner.kind {
        DeclKind::Class => owner.inherits.as_deref().and_then(|clause| inherited(clause).next())?,
        DeclKind::Extension => owner.name.as_deref()?,
        _ => return None,
    };
    Some(if inherits_xctest_case(file, named) {
        TestMethod::Certain
    } else {
        TestMethod::IfTestCase(named.to_string())
    })
}

fn inherits_xctest_case<'a>(file: &'a SourceFile, mut class: &'a str) -> bool {
    for _ in 0..file.decls.len() {
        if class == "XCTestCase" {
            return true;
        }
        let Some(next) = file
            .decls
            .iter()
            .find(|decl| decl.kind == DeclKind::Class && decl.name.as_deref() == Some(class))
            .and_then(|decl| decl.inherits.as_deref())
            .and_then(|clause| inherited(clause).next())
        else {
            return false;
        };
        class = next;
    }
    false
}

fn fixed_by_declaration(file: &SourceFile, declaration: usize) -> bool {
    let syntax = &file.syntax;
    syntax.children(declaration).iter().any(|part| {
        syntax.kind(part) == NodeKind::Modifier
            && file.code_of(part).first().is_some_and(|&token| file.code_text(token) == "override")
    })
}

fn owning_declaration(file: &SourceFile, node: usize) -> Option<usize> {
    file.syntax.ancestors(node).find(|&ancestor| matches!(file.syntax.kind(ancestor), NodeKind::Decl(_)))
}

fn in_code_body(file: &SourceFile, node: usize) -> bool {
    file.syntax
        .ancestors(node)
        .find_map(|ancestor| match file.syntax.kind(ancestor) {
            NodeKind::CodeBlock | NodeKind::ClosureExpr => Some(true),
            NodeKind::MemberBlock | NodeKind::SourceFile => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

fn bound_in(file: &SourceFile, pattern: usize) -> Vec<usize> {
    let syntax = &file.syntax;
    syntax
        .of_kind_within(NodeKind::DeclReferenceExpr, pattern)
        .filter(|&reference| {
            syntax.parent(reference).is_none_or(|parent| match syntax.kind(parent) {
                NodeKind::MemberAccessExpr => false,
                NodeKind::FunctionCallExpr | NodeKind::SubscriptCallExpr => {
                    syntax.children(parent).first() != Some(reference)
                }
                _ => true,
            })
        })
        .filter_map(|reference| file.code_of(reference).first().map(|&token| token as usize))
        .collect()
}

fn segment_name(file: &SourceFile, segment: &[u32]) -> Option<usize> {
    let name = match segment.iter().position(|&token| file.code_text(token) == ":") {
        Some(colon) => segment[..colon].last().copied(),
        None => match segment {
            [only] => Some(*only),
            _ => None,
        },
    }?;
    Some(name as usize)
}

fn closure_parameter_names(file: &SourceFile, clause: usize) -> Vec<usize> {
    let tokens = file.code_of(clause);
    let inner = match tokens {
        [open, inner @ .., close] if file.code_text(*open) == "(" && file.code_text(*close) == ")" => inner,
        _ => tokens,
    };
    let mut names = Vec::new();
    let (mut start, mut depth) = (0, 0_i32);
    for (at, &token) in inner.iter().enumerate() {
        match file.code_text(token) {
            "(" | "[" => depth += 1,
            ")" | "]" => depth -= 1,
            "," if depth == 0 => {
                names.extend(segment_name(file, &inner[start..at]));
                start = at + 1;
            }
            _ => {}
        }
    }
    names.extend(segment_name(file, &inner[start..]));
    names
}

fn misspelled(file: &SourceFile, token: usize) -> bool {
    let name = file.token_text(token);
    file.tokens[token].kind == TokenKind::Ident
        && name.chars().next().is_some_and(|first| {
            first != '`' && first != '_' && (first.is_uppercase() || name.chars().any(|c| c == '_'))
        })
}

pub(super) fn member_requirement_owner(file: &SourceFile, parent: Option<usize>) -> Option<usize> {
    let owner = parent?;
    matches!(
        file.decls[owner].kind,
        DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor | DeclKind::Extension
    )
    .then_some(owner)
}

fn owner_keys_of(file: &SourceFile, owner: usize) -> (u64, u64) {
    if file.decls[owner].parent.is_none()
        && let Some(name) = file.decls[owner].name.as_deref()
    {
        return (qualified_key(name), name_key(name));
    }
    let name = super::qualified_name(file, owner);
    (qualified_key(&name), name_key(&name))
}

pub(super) fn exempt_protocol_witness(file: &SourceFile, owner: usize, name: &str, reporter: &mut Reporter) {
    let owner = super::qualified_name(file, owner);
    reporter.unless(Query::ProtocolWitness(owner, name.to_string()));
}

pub(super) struct RequirementOwners {
    entries: Vec<(usize, usize)>,
}

impl RequirementOwners {
    pub(super) fn of(file: &SourceFile) -> Self {
        let mut entries = Vec::new();
        let mut case_spans: Vec<(usize, usize, usize)> = Vec::new();
        for decl in &file.decls {
            let Some(owner) = member_requirement_owner(file, decl.parent) else { continue };
            match decl.kind {
                DeclKind::Func => {
                    if let Some(token) = decl.name_token {
                        entries.push((token, owner));
                    }
                }
                DeclKind::Var | DeclKind::Let => {
                    if let Some(token) = decl.name_token {
                        entries.push((token, owner));
                    }
                    for bound in file.bound_of(decl) {
                        entries.push((bound.token, owner));
                    }
                }
                DeclKind::Case => {
                    if let Some(token) = decl.name_token {
                        entries.push((token, owner));
                    }
                    case_spans.push((decl.first, decl.last, owner));
                }
                _ => {}
            }
        }
        if !case_spans.is_empty() {
            case_spans.sort_unstable_by_key(|&(first, last, _)| (first, std::cmp::Reverse(last)));
            for element in file.syntax.of_kind(NodeKind::EnumCaseElement) {
                let Some(&token) = file.code_of(element).first() else { continue };
                let token = token as usize;
                let before = case_spans.partition_point(|&(first, _, _)| first <= token);
                if let Some(&(_, _, owner)) =
                    case_spans[..before].iter().rev().find(|&&(first, last, _)| first <= token && token <= last)
                {
                    entries.push((token, owner));
                }
            }
        }
        entries.sort_unstable();
        entries.dedup_by_key(|entry| entry.0);
        Self { entries }
    }

    pub(super) fn owner_of(&self, token: usize) -> Option<usize> {
        self.entries.binary_search_by_key(&token, |&(candidate, _)| candidate).ok().map(|at| self.entries[at].1)
    }
}

pub(super) struct IdentifierCase;

impl Norm for IdentifierCase {
    norm_meta! {
        id: "identifier-case",
        known_problems: &[
            "A member that satisfies a requirement of a protocol of a binary framework or of a package not fetched is reported: the protocol's requirements are not in Swift source, a Swift interface or a header the run reads. Fetch the package so that its sources are read, or list the name in `allowed`.",
        ],
        group: Naming,
        description: "Start the name of a variable, constant, function, parameter or enum case with a lowercase letter and write it without `_` inside (lowerCamelCase); a name that starts with `_`, a backticked name, a name that `override` fixes, a constant that constant-naming owns, and a `_` inside the name of a `@Test` function or of a `test` method without parameters in an XCTestCase subclass stay (options: allowed)",
        references: &["https://www.swift.org/documentation/api-design-guidelines/#follow-case-conventions"],
        source: Community,
        options: &[OptionSpec::strings("allowed", &[])],
    }
    fn validate_options(&self, options: &Options) -> Result<(), String> {
        for pattern in options.strings("allowed", &[]) {
            regex(pattern)?;
        }
        Ok(())
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let allowed =
            options.strings("allowed", &[]).iter().map(|pattern| regex(pattern)).collect::<Result<Vec<_>, _>>()?;
        let screaming = regex(SCREAMING_CONSTANT)?;
        let syntax = &file.syntax;
        let mut names: Vec<usize> = Vec::new();
        for pattern in syntax.of_kind(NodeKind::IdentifierPattern) {
            let Some(token) = file.code_of(pattern).first().map(|&token| token as usize) else { continue };
            if !misspelled(file, token) {
                continue;
            }
            let owner = owning_declaration(file, pattern);
            let constant = owner.is_some_and(|owner| {
                matches!(syntax.kind(owner), NodeKind::Decl(PortKind::Let | PortKind::Var))
                    && !in_code_body(file, pattern)
            });
            if owner.is_some_and(|owner| fixed_by_declaration(file, owner))
                || (constant && screaming.is_match(file.token_text(token)))
            {
                continue;
            }
            names.push(token);
        }
        let mut tests: Vec<(usize, Option<String>)> = Vec::new();
        for declaration in syntax.of_kind(NodeKind::Decl(PortKind::Func)) {
            let Some(token) = function_name_token(file, declaration) else { continue };
            if !misspelled(file, token) || fixed_by_declaration(file, declaration) {
                continue;
            }
            names.push(token);
            if is_test_function(file, declaration) {
                tests.push((token, None));
            } else {
                match xctest_method(file, declaration, token) {
                    Some(TestMethod::Certain) => tests.push((token, None)),
                    Some(TestMethod::IfTestCase(class)) => tests.push((token, Some(class))),
                    None => {}
                }
            }
        }
        for element in syntax.of_kind(NodeKind::EnumCaseElement) {
            let Some(token) = file.code_of(element).first().map(|&token| token as usize) else { continue };
            if !misspelled(file, token)
                || owning_declaration(file, element).is_some_and(|owner| fixed_by_declaration(file, owner))
            {
                continue;
            }
            names.push(token);
        }
        for parameter in syntax.of_kind(NodeKind::Parameter) {
            let tokens = file.code_of(parameter);
            if tokens.iter().any(|&token| file.code_text(token) == ":") {
                names.extend(segment_name(file, tokens));
            }
        }
        for clause in syntax.of_kind(NodeKind::ClosureParameterClause) {
            names.extend(closure_parameter_names(file, clause));
        }
        for element in syntax.of_kind(NodeKind::ConditionElement) {
            let introduced =
                file.code_of(element).first().is_some_and(|&token| matches!(file.code_text(token), "let" | "var"));
            let pattern = syntax.children(element).first();
            if let Some(pattern) =
                pattern.filter(|&pattern| introduced && syntax.kind(pattern) == NodeKind::ExpressionPattern)
            {
                names.extend(bound_in(file, pattern));
            }
        }
        for statement in syntax.of_kind(NodeKind::ForStmt) {
            let with_case =
                file.code_of(statement).iter().skip(1).take(1).any(|&token| file.code_text(token) == "case");
            let pattern = syntax.children(statement).first();
            if let Some(pattern) =
                pattern.filter(|&pattern| !with_case && syntax.kind(pattern) == NodeKind::ExpressionPattern)
            {
                names.extend(bound_in(file, pattern));
            }
        }
        for pattern in syntax.of_kind(NodeKind::ValueBindingPattern) {
            names.extend(bound_in(file, pattern));
        }
        names.sort_unstable();
        names.dedup();
        tests.sort_unstable_by_key(|&(start, _)| start);
        let mut owners: Option<RequirementOwners> = None;
        for token in names {
            let name = file.token_text(token);
            let first = name.chars().next();
            let test = tests.binary_search_by_key(&token, |&(named, _)| named).ok().map(|at| &tests[at].1);
            let uppercase = first.is_some_and(char::is_uppercase);
            let message = if file.tokens[token].kind != TokenKind::Ident
                || first.is_none_or(|c| c == '`' || c == '_')
                || allowed.iter().any(|pattern| pattern.is_match(name))
                || (test.is_some() && !uppercase && !name.chars().any(|c| c == '_'))
            {
                continue;
            } else if test.is_none() && name.chars().any(|c| c == '_') {
                format!(
                    "Rename `{name}` to `{}`; Swift writes names in lowerCamelCase, without `_`.",
                    snake_to_camel(name)
                )
            } else if uppercase {
                format!("Rename `{name}` to `{}`; Swift starts these names with a lowercase letter.", lower_first(name))
            } else if let Some(Some(_)) = test {
                format!(
                    "Rename `{name}` to `{}`; Swift writes names in lowerCamelCase, without `_`.",
                    snake_to_camel(name)
                )
            } else {
                continue;
            };
            let place = &file.tokens[token];
            reporter.report(place.start(), place.end(), message);
            if let Some(Some(class)) = test
                && !uppercase
            {
                reporter.unless(Query::Not(Box::new(Query::NotTestCase(class.clone()))));
            }
            let owners = owners.get_or_insert_with(|| RequirementOwners::of(file));
            if let Some(owner) = owners.owner_of(token) {
                exempt_protocol_witness(file, owner, name, reporter);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let maxCount = 3",
                "var _storage = 0",
                "func loadItems(from url: URL) {}",
                "enum Direction { case north, southWest }",
                "let `Type` = 1",
                "let API_BASE_URL = \"x\"",
                "struct S {\n  static let MAX_COUNT = 1\n}",
                "class A: B {\n  override func Do_It() {}\n}",
                "for item in items {}",
                "if let value = x {}",
                "let f = { first, second in }",
                "struct T {\n  @Test func load_WhenEmpty_ReturnsNothing() {}\n}",
                "class T: XCTestCase {\n  func test_loadsNothing() {}\n}",
            ]),
            invalid: strings(&[
                "let Foo = 1",
                "var my_value = 1",
                "func Load_Items() {}",
                "func f(Label arg_one: Int) {}",
                "enum E { case North }",
                "enum E { case south_west }",
                "enum E { case a(Xx: Int) }",
                "func f() {\n  let MAX_COUNT = 1\n}",
                "for Item in items {}",
                "for (key, Value_Two) in pairs {}",
                "if let Foo = x {}",
                "guard var my_value = x else { return }",
                "while let Next_Item = it.next() {}",
                "switch v { case .a(let Qq): break\ndefault: break }",
                "if case let .a(Pp, _) = v {}",
                "let f = { (Aa: Int, b) in }",
                "let f = { Aa, b in }",
                "let (a, Bc) = pair",
                "class A {\n  @objc func Do_It() {}\n}",
                "class A {\n  @objc(doIt) func f(Arg_One: Int) {}\n}",
                "class A {\n  @objc(do_it) func Do_It() {}\n}",
                "struct T {\n  @Test func Load_WhenEmpty() {}\n}",
                "class T: XCTestCase {\n  func test_loads(value: Int) {}\n}",
                "class T: Base {\n  func test_loadsNothing_Never() {}\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    #[test]
    fn lowerFirst_WithAnAcronym_LowersTheWholeAcronym() {
        let lowered: Vec<String> =
            ["Load", "URLParsing", "URL", "IDs", "URLsByHost", "UIScrollView", "Sets"].map(lower_first).into();
        assert_eq!(lowered, ["load", "urlParsing", "url", "ids", "urlsByHost", "uiScrollView", "sets"]);
    }

    fn messages(norm: &dyn Norm, options: Options, source: &str) -> Vec<String> {
        let file = SourceFile::parse("App/Constants.swift", source.to_string());
        let mut reporter = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&file, &options, &mut reporter).unwrap();
        reporter.findings.into_iter().map(|finding| finding.message).collect()
    }

    #[test]
    fn constantNaming_WithDefaultAcronyms_KeepsKnownAcronymUppercase() {
        let found = messages(&ConstantNaming, Options::default(), "let API_BASE_URL = \"x\"\nlet SDK_KEY = 1\n");

        assert_eq!(
            found,
            [
                "Rename `API_BASE_URL` to `apiBaseURL`; Swift names constants in lowerCamelCase.",
                "Rename `SDK_KEY` to `sdkKey`; Swift names constants in lowerCamelCase.",
            ]
        );
    }

    #[test]
    fn constantNaming_WithConfiguredAcronym_KeepsItUppercase() {
        let mut options = Options::default();
        let acronyms = ["URL", "OCR"].iter().map(|word| toml::Value::String(word.to_string())).collect();
        options.values.insert("acronyms".to_string(), toml::Value::Array(acronyms));

        let found = messages(&ConstantNaming, options, "let MAX_OCR_URL = 1\nlet API_KEY = 2\n");

        assert_eq!(
            found,
            [
                "Rename `MAX_OCR_URL` to `maxOCRURL`; Swift names constants in lowerCamelCase.",
                "Rename `API_KEY` to `apiKey`; Swift names constants in lowerCamelCase.",
            ]
        );
    }

    #[test]
    fn constantNaming_WithAllowedPattern_KeepsTheMatchingNames() {
        let mut options = Options::default();
        let allowed = vec![toml::Value::String("^(SO|NSEC)_".to_string())];
        options.values.insert("allowed".to_string(), toml::Value::Array(allowed));

        let found = messages(
            &ConstantNaming,
            options,
            "let SO_RCVTIMEO = SO_RCVTIMEO_OLD\nlet NSEC_PER_SEC = 1\nlet API_KEY = 2\n",
        );

        assert_eq!(found, ["Rename `API_KEY` to `apiKey`; Swift names constants in lowerCamelCase."]);
    }

    #[test]
    fn typeNameCase_WithLowercaseTypeKinds_ReportsEachName() {
        let found = messages(
            &TypeNameCase,
            Options::default(),
            "struct point {}\nenum direction {}\ntypealias handler = Int\nprotocol P {\n  associatedtype element\n}\n",
        );

        assert_eq!(found.len(), 4);
        assert_eq!(found[0], "Rename `point` to start with an uppercase letter; Swift names types in UpperCamelCase.");
    }

    #[test]
    fn typeNameCase_WithGenericParameters_ReportsOnlyTheLowercaseNames() {
        let found = messages(
            &TypeNameCase,
            Options::default(),
            "func f<T, u: Equatable, each item>(a: T, b: u) {}\nstruct Box<Value, other> {}\n",
        );

        assert_eq!(
            found,
            [
                "Rename `u` to start with an uppercase letter; Swift names types in UpperCamelCase.",
                "Rename `item` to start with an uppercase letter; Swift names types in UpperCamelCase.",
                "Rename `other` to start with an uppercase letter; Swift names types in UpperCamelCase.",
            ]
        );
    }

    #[test]
    fn typeNameCase_WithUnderscoreOrExtension_ReportsNothing() {
        let found =
            messages(&TypeNameCase, Options::default(), "class _hidden {}\nextension point {}\nlet value = 1\n");

        assert!(found.is_empty());
    }

    #[test]
    fn typeNameCase_WithValueGenericParameter_ReportsNothing() {
        let found = messages(&TypeNameCase, Options::default(), "struct Buffer<let count: Int, Element> {}\n");

        assert!(found.is_empty());
    }

    #[test]
    fn identifierCase_WithUnderscoreAndUppercaseNames_SuggestsLowerCamelCase() {
        let found = messages(
            &IdentifierCase,
            Options::default(),
            "func Load_Items(Label arg_one: Int) {}\nvar my_value = 1\nlet URLString = \"\"\n",
        );

        assert_eq!(
            found,
            [
                "Rename `Load_Items` to `loadItems`; Swift writes names in lowerCamelCase, without `_`.",
                "Rename `arg_one` to `argOne`; Swift writes names in lowerCamelCase, without `_`.",
                "Rename `my_value` to `myValue`; Swift writes names in lowerCamelCase, without `_`.",
                "Rename `URLString` to `urlString`; Swift starts these names with a lowercase letter.",
            ]
        );
    }

    #[test]
    fn identifierCase_WithBindingsInPatterns_ReportsEachBoundName() {
        let found = messages(
            &IdentifierCase,
            Options::default(),
            "func f() {\n  if let Xx = a, var Yy: Int = b {}\n  for (Aa, bb) in c {}\n  if case let .d(Pp, _) = e {}\n  switch e { case .f(let Qq): break\n  default: break }\n  let g = { Zz, w in }\n}\n",
        );

        let names: Vec<&str> = found.iter().filter_map(|message| message.split('`').nth(1)).collect();
        assert_eq!(names, ["Xx", "Yy", "Aa", "Pp", "Qq", "Zz"]);
    }

    #[test]
    fn identifierCase_WithConstantOutsideACodeBody_LeavesItToConstantNaming() {
        let found = messages(
            &IdentifierCase,
            Options::default(),
            "let MAX_COUNT = 1\nstruct S {\n  static let LIMIT = 2\n  static let Default_Name = 3\n}\nfunc f() {\n  let MIN_COUNT = 1\n}\n",
        );

        assert_eq!(
            found,
            [
                "Rename `Default_Name` to `defaultName`; Swift writes names in lowerCamelCase, without `_`.",
                "Rename `MIN_COUNT` to `minCount`; Swift writes names in lowerCamelCase, without `_`.",
            ]
        );
    }

    #[test]
    fn identifierCase_WithOverrideAndBackticks_ReportsNothing() {
        let found = messages(
            &IdentifierCase,
            Options::default(),
            "class A: B {\n  override func Do_It() {}\n  var _Storage = 1\n  let `Type` = 2\n}\n",
        );

        assert!(found.is_empty());
    }

    #[test]
    fn identifierCase_WithObjcName_StillReportsTheSwiftName() {
        let found = messages(&IdentifierCase, Options::default(), "class A {\n  @objc(do_it) func Other_One() {}\n}\n");

        assert_eq!(found, ["Rename `Other_One` to `otherOne`; Swift writes names in lowerCamelCase, without `_`."]);
    }

    #[test]
    fn identifierCase_WithTestFunctions_AllowsUnderscoresOnlyWhereTheTestRunnerRunsThem() {
        let source = "struct T {\n  @Test func load_WhenEmpty_ReturnsNothing(Some_Arg: Int) {}\n  @Test func Load_Upper() {}\n  func other_Name() {}\n}\nclass C: Base {\n  func test_works() {}\n  func test_takes(arg: Int) {}\n  func Test_Upper() {}\n  static func test_static() {}\n}\nclass D {\n  func test_nothing() {}\n}\n";
        let file = SourceFile::parse("Tests/T.swift", source.to_string());
        let mut reporter = Reporter::new(IdentifierCase.id(), Severity::Warning);
        IdentifierCase.check(&file, &Options::default(), &mut reporter).unwrap();

        fn asks_test_case(query: &Query) -> bool {
            match query {
                Query::NotTestCase(_) => true,
                Query::Not(inner) => asks_test_case(inner),
                Query::Either(first, second) => asks_test_case(first) || asks_test_case(second),
                _ => false,
            }
        }
        let found: Vec<(String, bool)> = reporter
            .findings
            .into_iter()
            .filter_map(|finding| {
                let held = finding.unless.as_ref().is_some_and(asks_test_case);
                finding.message.split('`').nth(1).map(|name| (name.to_string(), held))
            })
            .collect();

        let expected = [
            ("Some_Arg", false),
            ("Load_Upper", false),
            ("other_Name", false),
            ("test_works", true),
            ("test_takes", false),
            ("Test_Upper", false),
            ("test_static", false),
            ("test_nothing", false),
        ];
        assert_eq!(found, expected.map(|(name, held)| (name.to_string(), held)));
    }

    #[test]
    fn identifierCase_WithNestedTestMethods_AllowsUnderscoresInBothTests() {
        let source = "class OuterTests: XCTestCase {\n  func test_outer_case() {\n    class InnerTests: XCTestCase {\n      func test_inner_case() {}\n    }\n    func other_name() {}\n  }\n}\n";
        let found = messages(&IdentifierCase, Options::default(), source);

        assert_eq!(found, ["Rename `other_name` to `otherName`; Swift writes names in lowerCamelCase, without `_`."]);
    }

    #[test]
    fn identifierCase_WithAllowedPattern_KeepsTheMatchingNames() {
        let mut options = Options::default();
        let allowed = vec![toml::Value::String("^test_".to_string())];
        options.values.insert("allowed".to_string(), toml::Value::Array(allowed));

        let found = messages(&IdentifierCase, options, "func test_Loads_Items() {}\nfunc other_Name() {}\n");

        assert_eq!(found, ["Rename `other_Name` to `otherName`; Swift writes names in lowerCamelCase, without `_`."]);
    }

    #[test]
    fn identifierCase_WithAMemberThatSatisfiesARequirementOfAnotherFile_ReportsOnlyTheRequirement() {
        let found = crate::module::settled(
            IdentifierCase,
            &[
                "protocol Loading {\n  func Load_Items()\n  var Item_Count: Int { get }\n}\n",
                "struct Store: Loading {\n  func Load_Items() {}\n  var Item_Count: Int { 0 }\n  func Other_Name() {}\n}\n",
                "final class Cache {}\nextension Cache: Loading {\n  func Load_Items() {}\n  var Item_Count: Int { 0 }\n}\n",
            ],
        );

        assert_eq!(found[0].len(), 2);
        let names = |findings: &[crate::norm::Finding]| {
            findings
                .iter()
                .map(|finding| finding.message.split('`').nth(1).unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&found[1]), ["Other_Name"]);
        assert!(found[2].is_empty(), "{:?}", found[2]);
    }

    #[test]
    fn identifierCase_WithAMemberOfATypeThatAdoptsNoSuchRequirement_ReportsIt() {
        let found = crate::module::settled(
            IdentifierCase,
            &[
                "protocol Loading {\n  func loadItems()\n}\n",
                "struct Store: Loading {\n  func loadItems() {}\n  func Load_Items() {}\n}\n",
            ],
        );

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn identifierCase_WithClassDirectlyAdoptingProtocolAndMultiBinding_ExemptsWitnesses() {
        let found = crate::module::settled(
            IdentifierCase,
            &[
                "protocol Loading {\n  func Load_Items()\n  var Item_Count: Int { get }\n}\n",
                "final class Store: Loading {\n  func Load_Items() {}\n  var ok = 0, Item_Count = 1\n  func Extra_Name() {}\n}\n",
            ],
        );

        assert_eq!(found[0].len(), 2);
        let names: Vec<&str> = found[1].iter().filter_map(|finding| finding.message.split('`').nth(1)).collect();
        assert_eq!(names, ["Extra_Name"]);
    }

    fn reported_names(findings: &[crate::norm::Finding]) -> Vec<String> {
        findings.iter().map(|finding| finding.message.split('`').nth(1).unwrap_or("").to_string()).collect()
    }

    #[test]
    fn boolNamePrefix_WithLocalProtocolRequirement_ReportsOnlyProtocolAndNonRequirements() {
        let found = crate::module::settled(
            BoolNamePrefix,
            &[
                "protocol Loading {\n  var loading: Bool { get }\n}\nprotocol SubLoading: Loading {}\n",
                "struct Store: Loading {\n  var loading = false\n  var active = true\n}\n",
                "final class DirectClass: Loading {\n  var loading = false\n  var verbose = true\n}\n",
                "final class Cache {}\nextension Cache: Loading {\n  var loading: Bool { false }\n}\n",
                "struct Transitive: SubLoading {\n  var loading = false\n}\n",
                "class Base: Loading {}\nfinal class Child: Base {\n  var loading = false\n}\n",
                "struct UnknownOnly: UnfetchedProto {\n  var loading = false\n}\n",
            ],
        );

        assert_eq!(reported_names(&found[0]), ["loading"]);
        assert_eq!(reported_names(&found[1]), ["active"]);
        assert_eq!(reported_names(&found[2]), ["verbose"]);
        assert!(found[3].is_empty(), "{:?}", found[3]);
        assert!(found[4].is_empty(), "{:?}", found[4]);
        assert!(found[5].is_empty(), "{:?}", found[5]);
        assert_eq!(reported_names(&found[6]), ["loading"]);
    }

    #[test]
    fn boolNamePrefix_WithSdkProtocolRequirement_ExemptsWitnessesAndReportsOtherMembers() {
        let objc = "@protocol NSObject\n@end\n@protocol DragInfo <NSObject>\n@property BOOL animatesToDestination;\n@property BOOL flag;\n@end\n";
        let facts =
            || crate::sdk::Facts::known(&["SwiftSDKProto"]).requiring(&[("SwiftSDKProto", "loading")]).with_objc(objc);
        let sources = [
            "struct SwiftConformer: SwiftSDKProto {\n  var loading = false\n  var active = false\n}\n",
            "final class ObjcConformer: NSObject, DragInfo {\n  var flag = false\n  var animatesToDestination = false\n  var active = false\n}\n",
            "final class DirectObjcClass: DragInfo {\n  var flag = false\n  var active = false\n}\n",
            "protocol LocalDrag: DragInfo {}\nstruct Transitive: LocalDrag {\n  var flag = false\n}\n",
            "class DragBase: NSObject, DragInfo {}\nfinal class DragSub: DragBase {\n  var flag = false\n}\n",
            "struct UnknownOnly: UnfetchedProto {\n  var flag = false\n}\n",
        ];

        let mut strict = Options::default();
        strict.values.insert("accept_verb_forms".to_string(), toml::Value::Boolean(false));
        let found = crate::module::settled_with_options_and_sdk(BoolNamePrefix, &sources, &strict, facts());

        assert_eq!(reported_names(&found[0]), ["active"]);
        assert_eq!(reported_names(&found[1]), ["active"]);
        assert_eq!(reported_names(&found[2]), ["active"]);
        assert!(found[3].is_empty(), "{:?}", found[3]);
        assert!(found[4].is_empty(), "{:?}", found[4]);
        assert_eq!(reported_names(&found[5]), ["flag"]);
    }

    #[test]
    fn boolNamePrefix_WithShadowedGlobalBool_SuppressesMemberFindingsToo() {
        let found =
            crate::module::settled(BoolNamePrefix, &["struct Bool {}\n", "struct Store {\n  var loading = false\n}\n"]);

        assert!(found[1].is_empty(), "{:?}", found[1]);
    }

    #[test]
    fn boolNamePrefix_WithInstalledMacosSdk_ExemptsNSDraggingInfoRequirement() {
        let Some(facts) = crate::sdk::macos_facts() else { return };
        let mut strict = Options::default();
        strict.values.insert("accept_verb_forms".to_string(), toml::Value::Boolean(false));
        let source = "\
import AppKit

final class MockDraggingInfo: NSObject, NSDraggingInfo {
  var animatesToDestination = false
  var customFlag = false
}

final class DirectDraggingInfo: NSDraggingInfo {
  var animatesToDestination = false
}
";
        let found = crate::module::settled_with_options_and_sdk(BoolNamePrefix, &[source], &strict, facts);

        assert_eq!(reported_names(&found[0]), ["customFlag"]);
    }

    #[test]
    fn eventHandlerPrefix_WithProtocolRequirement_ReportsOnlyProtocolAndNonRequirements() {
        let objc = "@protocol NSObject\n@end\n@protocol EventSink <NSObject>\n- (void)handleEvent:(id)sender;\n@end\n";
        let facts = crate::sdk::Facts::known(&[]).with_objc(objc);
        let found = crate::module::settled_with_sdk(
            EventHandlerPrefix,
            &[
                "struct Item {}\nprotocol Events {\n  func handleTap()\n  func onReload(_ item: Item)\n}\n",
                "struct Store: Events {\n  func handleTap() {}\n  func onReload(_ item: Item) {}\n  func handleExtra() {}\n}\n",
                "final class DirectClass: Events {\n  func handleTap() {}\n  func onReload(_ item: Item) {}\n}\n",
                "final class Cache {}\nextension Cache: Events {\n  func handleTap() {}\n  func onReload(_ item: Item) {}\n}\n",
                "final class SdkSink: NSObject, EventSink {\n  func handleEvent(_ sender: Any) {}\n  func handleExtra() {}\n}\n",
                "struct UnknownOnly: UnfetchedProto {\n  func handleTap() {}\n}\n",
            ],
            facts,
        );

        assert_eq!(reported_names(&found[0]), ["handleTap", "onReload"]);
        assert_eq!(reported_names(&found[1]), ["handleExtra"]);
        assert!(found[2].is_empty(), "{:?}", found[2]);
        assert!(found[3].is_empty(), "{:?}", found[3]);
        assert_eq!(reported_names(&found[4]), ["handleExtra"]);
        assert_eq!(reported_names(&found[5]), ["handleTap"]);
    }

    #[test]
    fn constantNaming_WithProtocolRequirementAndOverride_ReportsOnlyProtocolAndNonRequirements() {
        let facts = crate::sdk::Facts::known(&["LegacySDK"]).requiring(&[("LegacySDK", "API_URL")]);
        let found = crate::module::settled_with_sdk(
            ConstantNaming,
            &[
                "protocol LegacyConfig {\n  static var API_URL: String { get }\n  var kMaxCount: Int { get }\n}\n",
                "struct Store: LegacyConfig {\n  static let API_URL = \"x\"\n  let kMaxCount = 3\n  let OTHER_KEY = 1\n}\n",
                "final class DirectClass: LegacyConfig {\n  static let API_URL = \"x\"\n  let kMaxCount = 3\n}\n",
                "class Base {}\nfinal class Child: Base {\n  override var kMaxCount: Int { 3 }\n}\n",
                "struct SdkConformer: LegacySDK {\n  let API_URL = \"x\"\n  let OTHER_KEY = 1\n}\n",
                "struct UnknownOnly: UnfetchedProto {\n  let API_URL = \"x\"\n}\n",
            ],
            facts,
        );

        assert_eq!(reported_names(&found[0]), ["API_URL", "kMaxCount"]);
        assert_eq!(reported_names(&found[1]), ["OTHER_KEY"]);
        assert!(found[2].is_empty(), "{:?}", found[2]);
        assert!(found[3].is_empty(), "{:?}", found[3]);
        assert_eq!(reported_names(&found[4]), ["OTHER_KEY"]);
        assert_eq!(reported_names(&found[5]), ["API_URL"]);
    }

    #[test]
    fn boolNamePrefix_WithNestedExtensionsAliasesBackticksTuplesAndUnresolvedCalls_MatchesSwiftSemantics() {
        let found = crate::module::settled(
            BoolNamePrefix,
            &[
                "func makeCount() -> Int { 0 }\n\
                 func makeFlag() -> Bool { false }\n\
                 protocol P {\n  var loading: Bool { get }\n  var `default`: Bool { get }\n}\n\
                 protocol Q {\n  var active: Bool { get }\n}\n\
                 protocol HelperOnly {}\n\
                 extension HelperOnly {\n  var loading: Bool { false }\n}\n\
                 typealias PQ = P & Q\n",
                "extension P {\n  var loading: Bool { false }\n  var extra: Bool { false }\n}\n",
                "struct Outer {\n  struct Inner: PQ {\n    var ok = true, loading = false\n    var (count, active) = (1, false)\n    var `default` = makeFlag()\n    var other = makeCount()\n    private var _loading = false\n  }\n}\n\
                 extension Outer.Inner {\n  var extra: Bool { false }\n}\n",
                "struct HelperAdopter: HelperOnly {\n  var loading = false\n}\n\
                 class Base {\n  var loading = false\n}\n\
                 final class Sub: Base {\n  var loading = false\n}\n",
            ],
        );

        assert_eq!(reported_names(&found[1]), ["extra"]);
        assert_eq!(reported_names(&found[2]), ["ok", "_loading", "extra"]);
        assert_eq!(reported_names(&found[3]), ["loading", "loading", "loading"]);
    }

    #[test]
    fn constantNaming_WithBackticksExtensionMultiBindingAndProtocolHelper_MatchesSwiftSemantics() {
        let found = crate::module::settled(
            ConstantNaming,
            &[
                "protocol Legacy {\n  static var `API_URL`: String { get }\n}\n\
                 protocol HelperOnly {}\n\
                 extension HelperOnly {\n  static var API_URL: String { \"\" }\n}\n",
                "struct Holder {}\n\
                 extension Holder: Legacy {\n  static let `API_URL` = \"a\", EXTRA_KEY = \"b\"\n}\n\
                 struct HelperAdopter: HelperOnly {\n  static let API_URL = \"a\"\n}\n",
            ],
        );

        assert_eq!(reported_names(&found[1]), ["EXTRA_KEY", "API_URL"]);
    }

    #[test]
    fn boolNamePrefix_WithManyUnresolvedCallPropertiesInCleanTypes_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("struct Maker {}\nstruct Clean: Equatable {\n");
        for i in 0..2_000 {
            let _ = writeln!(source, "  let item{i} = Maker()");
        }
        source.push_str("}\n");

        let started = std::time::Instant::now();
        let file = SourceFile::parse("App/Clean.swift", source.clone());
        let mut reporter = Reporter::new(BoolNamePrefix.id(), Severity::Warning);
        BoolNamePrefix.check(&file, &Options::default(), &mut reporter).unwrap();
        assert!(reporter.findings.is_empty(), "clean unresolved-call properties should stay pending");
        let index = crate::module::Index::build([crate::module::Declared::of(&file)]);
        assert!(reporter.pending.iter().all(|pending| !index.check_asks_for_modules(&pending.check)));
        let found = crate::module::settled(BoolNamePrefix, &[&source]);
        assert!(found[0].is_empty());
        assert!(started.elapsed().as_secs_f64() < 2.0, "took {:?}", started.elapsed());
    }

    #[test]
    fn identifierCase_WithLargeEnumAssociatedValuesAndMultiBindings_StaysFast() {
        use std::fmt::Write;
        let mut source = String::from("enum Big {\n");
        for i in 0..2_000 {
            let _ = writeln!(source, "  case item{i}(User_Id: Int)");
        }
        source.push_str("}\nstruct Holder {\n");
        for i in 0..500 {
            let _ = writeln!(source, "  var ok{i} = 0, Bad_{i} = 1");
        }
        source.push_str("}\n");

        let started = std::time::Instant::now();
        let file = SourceFile::parse("App/Big.swift", source);
        let mut reporter = Reporter::new(IdentifierCase.id(), Severity::Warning);
        IdentifierCase.check(&file, &Options::default(), &mut reporter).unwrap();
        assert_eq!(reporter.findings.len(), 2_500);
        assert!(started.elapsed().as_secs_f64() < 2.0, "took {:?}", started.elapsed());
    }
}
