use super::nodes::{code_slice, node_range, unquoted};
use super::strings;
use crate::module::Query;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter, StyleExamples};
use crate::syntax::{Context, Decl, DeclKind, NodeKind, SourceFile, TokenKind};

fn in_composition(file: &SourceFile, decl: &Decl, names: &[&str]) -> bool {
    let mut current = Some(decl);
    while let Some(decl) = current {
        if decl.name.as_deref().is_some_and(|name| names.contains(&unquoted(name))) {
            return true;
        }
        current = decl.parent.map(|parent| &file.decls[parent]);
    }
    false
}

struct Defaulted<'a> {
    ty: &'a str,
    value: usize,
}

fn defaulted_parameter<'a>(file: &'a SourceFile, parameter: usize) -> Option<Defaulted<'a>> {
    let syntax = &file.syntax;
    let clause =
        syntax.children(parameter).into_iter().find(|&part| syntax.kind(part) == NodeKind::InitializerClause)?;
    let value = syntax.children(clause).last()?;
    let code = code_slice(file, parameter);
    let colon = code.iter().position(|&token| file.code_text(token) == ":")?;
    let start = file.code_token(code[colon]).end();
    let end = syntax.nodes[clause].start as usize;
    Some(Defaulted { ty: file.text.get(start..end)?.trim(), value })
}

enum Dependency<'a> {
    Plain,
    IfReference(&'a str),
    No,
}

#[expect(
    clippy::disallowed_methods,
    reason = "attributes, `any`, `some`, a parameter list with `->` and generic arguments are Swift's type syntax"
)]
fn dependency<'a>(ty: &'a str, value: &str) -> Dependency<'a> {
    if ty.contains("@escaping") || value.trim_start().starts_with('{') {
        return Dependency::Plain;
    }
    let mut rest = ty.trim();
    while let Some(attribute) = rest.strip_prefix('@') {
        let end = attribute.find(|c: char| c.is_whitespace()).unwrap_or(attribute.len());
        rest = attribute[end..].trim_start();
    }
    let (existential, base) = super::architecture::existential_base(rest);
    if existential || (base.starts_with('(') && base.contains("->")) {
        return Dependency::Plain;
    }
    let base = base.split('<').next().unwrap_or(base).trim();
    if base.is_empty() || !base.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
        return Dependency::No;
    }
    Dependency::IfReference(base)
}

fn body_ranges(file: &SourceFile, names: &[&str]) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = file
        .decls
        .iter()
        .filter(|decl| decl.context != Context::CodeBody && !decl.is_static() && !in_composition(file, decl, names))
        .filter_map(|decl| match decl.kind {
            DeclKind::Func | DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript => decl.body,
            DeclKind::Var | DeclKind::Let => decl.value.or(decl.body),
            _ => None,
        })
        .collect();
    ranges.sort_unstable();
    ranges
}

fn inside(ranges: &[(usize, usize)], token: usize) -> bool {
    let after = ranges.partition_point(|&(first, _)| first <= token);
    ranges[..after].iter().any(|&(_, last)| token <= last)
}

const SYSTEM_EXPRESSIONS: &[&str] = &[
    "UUID.init",
    "UUID()",
    "Date.init",
    "Date()",
    "NSApp.",
    "NSApplication.shared",
    "NSEvent.mouseLocation",
    "NSEvent.modifierFlags",
    "NSEvent.pressedMouseButtons",
    "NSWorkspace.shared",
    "NSPasteboard.general",
    "ProcessInfo.processInfo",
    "NotificationCenter.default",
    "FileManager.default",
    "UserDefaults.standard",
    "URLSession.shared",
    "FileHandle.standardInput",
    "FileHandle.standardOutput",
    "FileHandle.standardError",
    "Locale.current",
    "Locale.autoupdatingCurrent",
    "Locale.preferredLanguages",
    "TimeZone.current",
    "TimeZone.autoupdatingCurrent",
    "Calendar.current",
    "Calendar.autoupdatingCurrent",
    "Bundle.main",
    "CommandLine.arguments",
];

const SYSTEM_CONSTRUCTORS: &[&str] = &["^System[A-Z]\\w*$", "^[A-Z]\\w*Repository$"];

const SYSTEM_TYPES: &[&str] = &[
    "NotificationCenter",
    "FileManager",
    "UserDefaults",
    "URLSession",
    "NSWorkspace",
    "NSPasteboard",
    "ProcessInfo",
    "Locale",
    "TimeZone",
    "Calendar",
    "Bundle",
    "UNUserNotificationCenter",
];

fn needle_parts(needle: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut word = None;
    for (at, c) in needle.char_indices() {
        if c.is_alphanumeric() || c == '_' {
            word.get_or_insert(at);
            continue;
        }
        if let Some(from) = word.take() {
            parts.push(&needle[from..at]);
        }
        if !c.is_whitespace() {
            parts.push(&needle[at..at + c.len_utf8()]);
        }
    }
    parts.extend(word.map(|from| &needle[from..]));
    parts
}

struct SystemReads<'a> {
    needles: Vec<(&'a str, Vec<&'a str>)>,
    constructors: Vec<std::rc::Rc<regex::Regex>>,
    system_types: Vec<&'a str>,
    test_double_prefixes: Vec<&'a str>,
}

impl SystemReads<'_> {
    fn needle_at(&self, file: &SourceFile, position: usize) -> Option<&str> {
        self.needle_in(|at| file.code.get(at).map(|&token| file.code_text(token)), position)
    }

    fn needle_in<'t>(&self, text: impl Fn(usize) -> Option<&'t str>, position: usize) -> Option<&str> {
        if position.checked_sub(1).and_then(&text) == Some(".") {
            return None;
        }
        self.needles.iter().find_map(|(needle, parts)| {
            let spelled = parts.iter().enumerate().all(|(offset, part)| text(position + offset) == Some(part));
            let last = parts.last()?;
            let after = text(position + parts.len());
            let ends_in_word = last.chars().all(|c| c.is_alphanumeric() || c == '_');
            let called_with_arguments = ends_in_word
                && after == Some("(")
                && (*last != "init" || text(position + parts.len() + 1) != Some(")"));
            (spelled && !called_with_arguments).then_some(*needle)
        })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "a test double is named by the prefix the project gives in its options"
    )]
    fn constructed(&self, file: &SourceFile, positions: std::ops::Range<usize>) -> Option<String> {
        let text = |at: usize| file.code.get(at).map(|&token| file.code_text(token));
        let mut at = positions.start;
        while text(at + 1) == Some(".") && at + 2 < positions.end {
            at += 2;
        }
        let name = unquoted(text(at)?);
        if text(at + 1) != Some("(") || !self.constructors.iter().any(|pattern| pattern.is_match(name)) {
            return None;
        }
        let double = self.test_double_prefixes.iter().any(|prefix| {
            name.strip_prefix(prefix).and_then(|rest| rest.chars().next()).is_some_and(char::is_uppercase)
        });
        (!double).then(|| format!("{name}()"))
    }

    fn read_in(&self, file: &SourceFile, positions: std::ops::Range<usize>) -> Option<String> {
        positions.clone().find_map(|position| self.needle_at(file, position).map(str::to_string))
    }
}

fn code_range(file: &SourceFile, node: usize) -> std::ops::Range<usize> {
    let (start, end) = node_range(file, node);
    let from = file.code.partition_point(|&token| file.code_token(token).start() < start);
    from..from + file.code[from..].partition_point(|&token| file.code_token(token).end() <= end)
}

fn code_positions(file: &SourceFile, first: usize, last: usize) -> std::ops::Range<usize> {
    let start = file.code.partition_point(|&token| (token as usize) < first);
    let end = file.code.partition_point(|&token| (token as usize) <= last);
    start..end
}

pub(super) struct NoSystemDefault;

impl Norm for NoSystemDefault {
    norm_meta! {
        id: "no-system-default",
        group: Architecture,
        on_by_default: false,
        known_problems: &[
            "A leading-dot default such as `.default` counts only when the parameter's type is listed in `system_types`.",
            "The initial value of a `static` stored property, such as a singleton's `shared` or a value in a `Live` namespace, is where a singleton or a namespace builds the real value and is not reported.",
            "A repository whose job is the system value itself, such as one that wraps FileManager or URLSession, turns the point-of-use check off with `check_point_of_use = false` in an override, or carries a suppression that says so.",
        ],
        description: "Take what reads the system, an expression in `expressions` and `extra_expressions` (the clock, a UUID, the locale, the time zone, a shared NotificationCenter, FileManager or UserDefaults, NSApp and NSEvent state, and the like) or a value built with a constructor `constructors` matches (by default a `System...` type or a `...Repository`), as a required argument: not as a parameter's default, an instance property's initial value or, unless `check_point_of_use = false`, a read in a function, an initializer or a computed property; build the real value in the composition (a declaration named in `composition_names` and what it contains) or a `Live` namespace; a constructor whose name starts with a prefix in `test_double_prefixes` builds a test double and stays (options: expressions, extra_expressions, constructors, system_types, composition_names, check_point_of_use, test_double_prefixes)",
        options: &[
            OptionSpec::strings("expressions", SYSTEM_EXPRESSIONS),
            OptionSpec::strings("extra_expressions", &[]),
            OptionSpec::strings("constructors", SYSTEM_CONSTRUCTORS),
            OptionSpec::strings("composition_names", &[]),
            OptionSpec::boolean("check_point_of_use", true),
            OptionSpec::strings("system_types", SYSTEM_TYPES),
            OptionSpec::strings("test_double_prefixes", &[]),
        ],
    }
    fn validate_options(&self, options: &Options) -> Result<(), String> {
        for pattern in options.strings("constructors", SYSTEM_CONSTRUCTORS) {
            super::regex(pattern)?;
        }
        Ok(())
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let expressions = options.strings("expressions", SYSTEM_EXPRESSIONS);
        let extra = options.strings("extra_expressions", &[]);
        let constructors = options.strings("constructors", SYSTEM_CONSTRUCTORS);
        let names = options.strings("composition_names", &[]);
        let point_of_use = options.boolean("check_point_of_use", true);
        let reads = SystemReads {
            needles: expressions.iter().chain(&extra).map(|needle| (*needle, needle_parts(needle))).collect(),
            constructors: constructors.iter().map(|pattern| super::regex(pattern)).collect::<Result<_, _>>()?,
            system_types: options.strings("system_types", SYSTEM_TYPES),
            test_double_prefixes: options.strings("test_double_prefixes", &[]),
        };
        let syntax = &file.syntax;
        for parameter in syntax.of_kind(NodeKind::Parameter) {
            let Some(defaulted) = defaulted_parameter(file, parameter) else { continue };
            let start = syntax.nodes[parameter].start as usize;
            let owner = super::lint::enclosing_decl(file, start);
            if owner.is_none_or(|owner| !matches!(owner.kind, DeclKind::Func | DeclKind::Init | DeclKind::Subscript))
                || owner.is_some_and(|owner| in_composition(file, owner, &names))
            {
                continue;
            }
            let positions = code_range(file, defaulted.value);
            let base = super::architecture::existential_base(defaulted.ty).1;
            let leading_dot = file.code.get(positions.start).is_some_and(|&token| file.code_text(token) == ".")
                && reads.system_types.contains(&base);
            let (value_start, value_end) = node_range(file, defaulted.value);
            let found = reads
                .read_in(file, positions.clone())
                .or_else(|| reads.constructed(file, positions))
                .or_else(|| leading_dot.then(|| format!("{base}{}", &file.text[value_start..value_end])));
            if let Some(found) = found {
                reporter.report(
                    value_start,
                    value_end,
                    format!("Take this argument with no default; build `{found}` in the composition or a `Live` namespace, so that a test cannot reach the real one by leaving the argument out."),
                );
            }
        }
        let mut bodies = Vec::new();
        for decl in &file.decls {
            if decl.context == Context::CodeBody || in_composition(file, decl, &names) {
                continue;
            }
            match decl.kind {
                DeclKind::Func | DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript => bodies.extend(decl.body),
                DeclKind::Var | DeclKind::Let if decl.computed => bodies.extend(decl.body),
                DeclKind::Var | DeclKind::Let if decl.context == Context::TypeBody && !decl.is_static() => {
                    let Some((first, last)) = decl.value else { continue };
                    let positions = code_positions(file, first, last);
                    let found =
                        reads.read_in(file, positions.clone()).or_else(|| reads.constructed(file, positions.clone()));
                    if let Some(found) = found {
                        let (start, end) = (file.tokens[first].start(), file.tokens[last].end());
                        reporter.report(
                            start,
                            end,
                            format!("Take what this property holds as an argument; build `{found}` in the composition or a `Live` namespace, not in an instance property."),
                        );
                    }
                }
                _ => {}
            }
        }
        if !point_of_use {
            return Ok(());
        }
        bodies.sort_unstable();
        let report = |reporter: &mut Reporter, token: &crate::syntax::Token, needle: &str| {
            reporter.report(
                token.start(),
                token.end(),
                format!("Take `{needle}` from an argument instead of reading it here; build the real one in the composition or a `Live` namespace."),
            );
        };
        for (position, &token) in file.code.iter().enumerate() {
            if !inside(&bodies, token as usize) || file.code_token(token).kind != TokenKind::Ident {
                continue;
            }
            if let Some(needle) = reads.needle_at(file, position) {
                report(reporter, file.code_token(token), needle);
            }
        }
        if syntax.of_kind(NodeKind::StringInterpolation).next().is_none() {
            return Ok(());
        }
        let spans: Vec<(usize, usize)> =
            bodies.iter().map(|&(open, close)| (file.tokens[open].start(), file.tokens[close].end())).collect();
        for interpolation in file.interpolations() {
            if !spans.iter().any(|&(start, end)| start <= interpolation.start && interpolation.end <= end) {
                continue;
            }
            let code: Vec<&crate::syntax::Token> =
                interpolation.tokens.iter().filter(|token| !token.is_comment()).collect();
            let text = |at: usize| code.get(at).map(|token| token.text(&file.text));
            for (position, token) in code.iter().enumerate() {
                if token.kind != TokenKind::Ident {
                    continue;
                }
                if let Some(needle) = reads.needle_in(text, position) {
                    report(reporter, token, needle);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "final class A {\n  init(now: @escaping () -> Date) {}\n}",
                "struct S {\n  init(retention: RetentionPolicy = .default) {}\n}",
                "final class A {\n  func range(startDate: Date) -> Date { startDate }\n}",
                "final class A {\n  static let shared = A(makeID: UUID.init)\n}",
                "final class A {\n  func day(at seconds: Double) -> Date { Date(timeIntervalSince1970: seconds) }\n}",
                "final class A {\n  func id(of user: User) -> UUID { user.UUID() }\n}",
                "// Date() and UUID() are read elsewhere\nfinal class A {\n  func f(now: Date) {}\n}",
                "final class A {\n  func label() -> String { \"Date()\" }\n}",
            ]),
            invalid: strings(&[
                "final class A {\n  init(makeID: @escaping () -> UUID = UUID.init) {}\n}",
                "final class A {\n  init(center: NotificationCenter = .default) {}\n}",
                "final class A {\n  init(isActive: Bool? = nil) {\n    self.isActive = isActive ?? NSApp.isActive\n  }\n}",
                "final class A {\n  func record(date: Date = Date()) {}\n}",
                "final class A {\n  init(runner: any CommandRunner = SystemCommandRunner()) {}\n}",
                "final class A {\n  let model = Model(makeID: UUID.init)\n}",
                "struct D {\n  var fileSystem: any FileSystem = LocalFileSystemRepository()\n}",
                "final class A {\n  func open() { let id = UUID() }\n}",
                "struct P {\n  func label(locale: Locale = .current) -> String { \"\" }\n}",
                "struct P {\n  func zone() -> TimeZone { TimeZone.current }\n}",
                "struct P {\n  var now: Date { Date.init() }\n}",
                "final class A {\n  func name() -> String {\n    \"pane-\\(UUID().uuidString)\"\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        let texts = |values: &[&str]| {
            toml::Value::Array(values.iter().map(|value| toml::Value::String((*value).to_string())).collect())
        };
        vec![
            (
                vec![("check_point_of_use".to_string(), toml::Value::Boolean(false))],
                Examples {
                    valid: strings(&["final class FileRepository {\n  func read() -> Date { Date() }\n}"]),
                    invalid: strings(&["final class FileRepository {\n  init(now: Date = Date()) {}\n}"]),
                    ..Examples::default()
                },
            ),
            (
                vec![
                    ("composition_names".to_string(), texts(&["AppComposition"])),
                    ("test_double_prefixes".to_string(), texts(&["Mock"])),
                ],
                Examples {
                    valid: strings(&[
                        "enum AppComposition {\n  func clock() -> Date { Date() }\n}",
                        "final class A {\n  init(runner: any CommandRunner = MockSystemRunner()) {}\n}",
                    ]),
                    invalid: strings(&["final class A {\n  init(runner: any CommandRunner = SystemRunner()) {}\n}"]),
                    ..Examples::default()
                },
            ),
        ]
    }
}

pub(super) struct NoDefaultDependency;

impl Norm for NoDefaultDependency {
    norm_meta! {
        id: "no-default-dependency",
        group: Architecture,
        on_by_default: false,
        known_problems: &[
            "A class, actor or protocol type is told from a value type through the declarations of the run and the SDK; a parameter whose type regula cannot find is not reported.",
            "A function type behind a typealias counts only when the parameter is `@escaping` or its default is a closure literal, so a `= nil` default of such a type is not reported.",
        ],
        description: "Take a dependency, a parameter whose type is a protocol (`any P`, `some P` or a protocol the run or the SDK declares), a class, an actor or a function type, as a required argument with no default value, `nil` included, and reach a `Live` namespace or a `live()` factory only from the composition, so that a test cannot reach the real one by leaving the argument out or by building the type; the composition is a declaration named in `composition_names` and what it contains, and a `static` member, such as a `Live` namespace's own, builds the real one too (option: composition_names)",
        options: &[OptionSpec::strings("composition_names", &[])],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let names = options.strings("composition_names", &[]);
        let syntax = &file.syntax;
        for parameter in syntax.of_kind(NodeKind::Parameter) {
            let Some(defaulted) = defaulted_parameter(file, parameter) else { continue };
            let start = syntax.nodes[parameter].start as usize;
            let owner = super::lint::enclosing_decl(file, start);
            if owner.is_none_or(|owner| !matches!(owner.kind, DeclKind::Func | DeclKind::Init | DeclKind::Subscript))
                || owner.is_some_and(|owner| in_composition(file, owner, &names))
            {
                continue;
            }
            let (value_start, value_end) = node_range(file, defaulted.value);
            let found = dependency(defaulted.ty, &file.text[value_start..value_end]);
            if matches!(found, Dependency::No) {
                continue;
            }
            reporter.report(
                value_start,
                value_end,
                "Take this dependency as a required argument with no default; build the real one in the composition or a `Live` namespace, and keep a test's default in a test factory.",
            );
            if let Dependency::IfReference(base) = found {
                reporter.unless(Query::Not(Box::new(Query::ReferenceType(base.to_string()))));
            }
        }
        let ranges = body_ranges(file, &names);
        if ranges.is_empty() {
            return Ok(());
        }
        let text = |position: usize| file.code.get(position).map(|&token| file.code_text(token));
        for (position, &token) in file.code.iter().enumerate() {
            let kind = file.code_token(token).kind;
            if !matches!(kind, TokenKind::Ident) || !inside(&ranges, token as usize) {
                continue;
            }
            let reaches = match file.code_text(token) {
                "Live" => text(position + 1) == Some("."),
                "live" => position.checked_sub(1).and_then(text) == Some(".") && text(position + 1) == Some("("),
                _ => false,
            };
            if reaches {
                let token = file.code_token(token);
                reporter.report(
                    token.start(),
                    token.end(),
                    "Take the real dependency as an argument; only the composition and a `Live` namespace build it.",
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "final class A {\n  init(runner: any CommandRunner) {}\n}",
                "struct S {\n  init(isTransient: Bool = false, retention: RetentionPolicy = .default) {}\n}",
                "struct Limits {}\nstruct S {\n  init(limits: Limits = Limits(), names: [String] = []) {}\n}",
                "enum Live {\n  static func runner() -> Runner { Runner(sleep: Sleeper.Live.sleep) }\n}",
                "struct Runner {\n  static func live() -> Runner { Runner(store: .live()) }\n}",
                "final class D {\n  static let shared = D(hop: B.Live.hop)\n  init(hop: Int) {}\n}",
                "// Live.hop and .live() are named here only\nfinal class A {\n  init(hop: Int = 0) {}\n}",
                "final class A {\n  func f(handlers: [String: () -> Void] = [:]) {}\n}",
            ]),
            invalid: strings(&[
                "final class A {\n  init(sink: (any Sink)? = nil) {}\n}",
                "final class A {\n  init(api: any ConfigurationAPI = ConfigurationClient()) {}\n}",
                "final class A {\n  init(candidates: @escaping @MainActor () -> [URL] = { [] }) {}\n}",
                "final class A {\n  func load(read: @Sendable (String) async throws -> Data = { _ in Data() }) {}\n}",
                "final class A {\n  init(provider: some Provider = LiveProvider()) {}\n}",
                "final class Store {}\nfinal class A {\n  init(store: Store? = nil) {}\n}",
                "protocol Loading {}\nfinal class A {\n  init(loader: Loading? = nil) {}\n}",
                "final class A {\n  init(read: Reader? = { 1 }) {}\n}",
                "final class A {\n  func start() { let c = Coalescer(hop: Coalescer.Live.hop) }\n}",
                "final class A {\n  func start() { let s = Store(repository: .live()) }\n}",
                "final class A {\n  let store = Store(repository: Repository.live())\n}",
                "final class A {\n  var store: Store { Store(repository: .live()) }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![(
                "composition_names".to_string(),
                toml::Value::Array(vec![toml::Value::String("AppComposition".to_string())]),
            )],
            Examples {
                valid: strings(&[
                    "enum AppComposition {\n  static func editor() -> Editor { Editor(store: .live()) }\n  func store(read: any Reader = FileReader()) -> Store { Store(read: read) }\n}",
                ]),
                invalid: strings(&["enum Factory {\n  func store() -> Store { Store(repository: .live()) }\n}"]),
                ..Examples::default()
            },
        )]
    }
}
