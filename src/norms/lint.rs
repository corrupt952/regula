use super::nodes::{accessed_member, code_slice, has_modifier_child, last_code_token, node_range, uses_of};
use super::safety::code_block_discards_value;
use super::strings;
use crate::module::{Query, member_name};
use crate::norm::{Edit, Examples, Norm, Options, Reporter, StyleExamples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::TokenKind;
use crate::syntax::{Decl, DeclKind, NodeKind, SourceFile};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

const INVISIBLE: &[(char, &str)] = &[
    ('\u{200B}', "U+200B ZERO WIDTH SPACE"),
    ('\u{200C}', "U+200C ZERO WIDTH NON-JOINER"),
    ('\u{FEFF}', "U+FEFF ZERO WIDTH NO-BREAK SPACE"),
];

pub(super) struct InvisibleCharacter;

impl Norm for InvisibleCharacter {
    norm_meta! {
        id: "invisible-character",
        group: Lint,
        description: "Keep zero-width characters out of string literals; the zero width non-joiner is reported without a fix, since Persian and other scripts need it",
        source: Community,
        severity: Error,
        autocorrect: Safe,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        if file.text.is_ascii() {
            return Ok(());
        }
        for token in &file.tokens {
            if token.kind != TokenKind::String || token.text(&file.text).is_ascii() {
                continue;
            }
            for (offset, character) in token.text(&file.text).char_indices() {
                let Some((_, name)) = INVISIBLE.iter().find(|(invisible, _)| *invisible == character) else { continue };
                let start = token.start() + offset;
                let end = start + character.len_utf8();
                let fix =
                    if character == '\u{200C}' { Vec::new() } else { vec![Edit { start, end, text: String::new() }] };
                reporter.report_with_fix(
                    start,
                    end,
                    format!("Remove the invisible character {name} from this string."),
                    fix,
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["let a = \"plain\""]),
            invalid: strings(&["let a = \"in\u{200B}visible\""]),
            fixed: vec![
                ("let a = \"in\u{200B}visible\"".to_string(), "let a = \"invisible\"".to_string()),
                ("let a = \"می\u{200C}خواهم\"".to_string(), "let a = \"می\u{200C}خواهم\"".to_string()),
            ],
            ..Examples::default()
        }
    }
}

fn node_text(file: &SourceFile, index: usize) -> &str {
    let node = &file.syntax.nodes[index];
    &file.text[node.start as usize..node.end as usize]
}

fn is_constant_key(file: &SourceFile, key: usize) -> bool {
    let syntax = &file.syntax;
    let constant = |index: usize| {
        matches!(
            syntax.kind(index),
            NodeKind::StringLiteralExpr
                | NodeKind::IntegerLiteralExpr
                | NodeKind::FloatLiteralExpr
                | NodeKind::BooleanLiteralExpr
                | NodeKind::NilLiteralExpr
                | NodeKind::DeclReferenceExpr
                | NodeKind::MemberAccessExpr
                | NodeKind::PrefixOperatorExpr
        )
    };
    constant(key) && syntax.descendants(key).all(constant)
}

fn declared_type(file: &SourceFile, collection: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let parent = syntax.parent(collection)?;
    let type_of = |holder: usize| syntax.children(holder).into_iter().find(|&child| is_type(syntax.kind(child)));
    match syntax.kind(parent) {
        NodeKind::InitializerClause => {
            let binding = syntax.parent(parent).filter(|&binding| syntax.kind(binding) == NodeKind::PatternBinding)?;
            let annotation =
                syntax.children(binding).into_iter().find(|&child| syntax.kind(child) == NodeKind::TypeAnnotation)?;
            type_of(annotation)
        }
        NodeKind::SequenceExpr => {
            let siblings = syntax.children(parent);
            let at = siblings.iter().position(|sibling| sibling == collection)?;
            let cast = siblings.get(at + 1).filter(|&next| syntax.kind(next) == NodeKind::AsExpr)?;
            type_of(cast)
        }
        _ => None,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[K: V]` is Swift's shorthand for `Dictionary<K, V>`, so both spell the type"
)]
fn is_dictionary(file: &SourceFile, declared: usize) -> bool {
    let syntax = &file.syntax;
    match syntax.kind(declared) {
        NodeKind::DictionaryType => true,
        NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => syntax
            .children(declared)
            .into_iter()
            .find(|&child| is_type(syntax.kind(child)))
            .is_some_and(|wrapped| is_dictionary(file, wrapped)),
        NodeKind::IdentifierType => node_text(file, declared).starts_with("Dictionary<"),
        _ => false,
    }
}

fn is_type(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::IdentifierType
            | NodeKind::MemberType
            | NodeKind::OptionalType
            | NodeKind::ImplicitlyUnwrappedOptionalType
            | NodeKind::ArrayType
            | NodeKind::DictionaryType
            | NodeKind::AttributedType
            | NodeKind::SomeOrAnyType
    )
}

fn spelled_alike(file: &SourceFile, one: &[u32], other: &[u32]) -> bool {
    let (mut first, mut second) = (one.iter(), other.iter());
    let (mut left, mut right): (&[u8], &[u8]) = (&[], &[]);
    loop {
        while left.is_empty()
            && let Some(&token) = first.next()
        {
            left = file.code_text(token).as_bytes();
        }
        while right.is_empty()
            && let Some(&token) = second.next()
        {
            right = file.code_text(token).as_bytes();
        }
        let length = left.len().min(right.len());
        if length == 0 {
            return left.is_empty() && right.is_empty();
        }
        if left[..length] != right[..length] {
            return false;
        }
        left = &left[length..];
        right = &right[length..];
    }
}

pub(super) struct DuplicateDictionaryKey;

impl Norm for DuplicateDictionaryKey {
    norm_meta! {
        id: "duplicate-dictionary-key",
        file_local: true,
        known_problems: &[
            "A literal whose type the file does not spell out, such as one passed straight to a parameter of type `KeyValuePairs` (as in `Mirror(_:children:)`), is checked as a dictionary, though `KeyValuePairs` allows a key twice. Annotate the literal `as KeyValuePairs`, or suppress the finding with a comment.",
        ],
        group: Lint,
        description: "Give each key of a dictionary literal once",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::CollectionExpr) {
            if declared_type(file, index).is_some_and(|declared| !is_dictionary(file, declared)) {
                continue;
            }
            let mut seen: HashMap<u64, Vec<&[u32]>> = HashMap::new();
            for element in syntax.children(index) {
                if syntax.kind(element) != NodeKind::DictionaryElement {
                    continue;
                }
                let Some(key) = syntax.children(element).first() else { continue };
                if !is_constant_key(file, key) {
                    continue;
                }
                let key_node = &syntax.nodes[key];
                let (start, end) = (key_node.start as usize, key_node.end as usize);
                let first = file.code.partition_point(|&token| file.code_token(token).start() < start);
                let after = first + file.code[first..].partition_point(|&token| file.code_token(token).end() <= end);
                let tokens = &file.code[first..after];
                let mut hash = seen.hasher().build_hasher();
                // Token boundaries are irrelevant to spelled_alike.
                for byte in tokens.iter().flat_map(|&token| file.code_text(token).bytes()) {
                    hash.write_u8(byte);
                }
                let bucket = seen.entry(hash.finish()).or_default();
                if bucket.iter().any(|other| spelled_alike(file, other, tokens)) {
                    let text: String = tokens.iter().map(|&token| file.code_text(token)).collect();
                    reporter.report(
                        start,
                        end,
                        format!("Remove the duplicate key `{text}`; it already appears earlier in this dictionary."),
                    );
                } else {
                    bucket.push(tokens);
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "let a = [\"x\": 1, \"y\": 2]",
                "let b = [UUID(): 1, UUID(): 2]",
                "let c = [\"f() ->Int\": 1, \"f()->Int\": 2]",
                "let d: KeyValuePairs = [\"x\": 1, \"x\": 2]",
                "let e: HTTPFields = [.accept: \"a\", .accept: \"b\"]",
                "let f = [\"x\": 1, \"x\": 2] as KeyValuePairs",
            ]),
            invalid: strings(&[
                "let a = [\"x\": 1, \"y\": 2, \"x\": 3]",
                "let b: [Mode: Int] = [.on: 1, .off: 2, .on: 3]",
                "let c: [String: Int]? = [\"f() -> Int\": 1, \"f()  ->  Int\": 2, \"f() -> Int\": 3]",
                "let d: Dictionary<Int, Int> = [1: 1, 1: 2]",
            ]),
            ..Examples::default()
        }
    }
}

struct Function<'a> {
    decl: &'a Decl,
    signature: usize,
    body: usize,
}

fn functions(file: &SourceFile) -> impl Iterator<Item = Function<'_>> {
    let syntax = &file.syntax;
    [PortKind::Func, PortKind::Init].into_iter().flat_map(|kind| syntax.of_kind(NodeKind::Decl(kind))).filter_map(
        move |node| {
            let start = syntax.nodes[node].start as usize;
            let first = file.decls.partition_point(|decl| file.decl_start(decl) < start);
            let decl = file.decls[first..]
                .iter()
                .take_while(|decl| file.decl_start(decl) == start)
                .find(|decl| matches!(decl.kind, DeclKind::Func | DeclKind::Init))?;
            let part = |kind| syntax.children(node).into_iter().find(|&part| syntax.kind(part) == kind);
            Some(Function { decl, signature: part(NodeKind::FunctionSignature)?, body: part(NodeKind::CodeBlock)? })
        },
    )
}

fn effect(file: &SourceFile, function: &Function, keywords: &[&str]) -> Option<usize> {
    let syntax = &file.syntax;
    let effects = syntax
        .children(function.signature)
        .into_iter()
        .find(|&part| syntax.kind(part) == NodeKind::EffectSpecifiers)?;
    let (start, end) = (syntax.nodes[effects].start as usize, syntax.nodes[effects].end as usize);
    let first = file.tokens.partition_point(|token| token.start() < start);
    (first..file.tokens.len())
        .take_while(|&index| file.tokens[index].end() <= end)
        .find(|&index| keywords.contains(&file.token_text(index)))
}

fn owned<'a>(file: &'a SourceFile, function: &'a Function, kind: NodeKind) -> impl Iterator<Item = usize> + 'a {
    let syntax = &file.syntax;
    syntax.of_kind_within(kind, function.body).filter(move |&node| {
        !syntax.ancestors(node).take_while(|&ancestor| ancestor != function.body).any(|ancestor| {
            matches!(
                syntax.kind(ancestor),
                NodeKind::ClosureExpr
                    | NodeKind::Decl(
                        PortKind::Func
                            | PortKind::Init
                            | PortKind::Class
                            | PortKind::Struct
                            | PortKind::Enum
                            | PortKind::Actor
                    )
            )
        })
    })
}

fn loop_marked(file: &SourceFile, node: usize, keyword: &str) -> bool {
    let start = file.syntax.nodes[node].start as usize;
    let first = file.tokens.partition_point(|token| token.start() < start);
    file.code_between(first + 1, file.tokens.len()).take(2).any(|index| file.token_text(index) == keyword)
}

fn is_exported(decl: &Decl) -> bool {
    decl.has_modifier("public") || decl.has_modifier("open")
}

fn exposed_to_objc(file: &SourceFile, decl: &Decl) -> bool {
    decl.has_attribute("@objc")
        || decl.has_attribute("@IBAction")
        || decl.has_attribute("@IBSegueAction")
        || decl.has_modifier("dynamic")
        || decl.parent.is_some_and(|parent| file.decls[parent].has_attribute("@objcMembers"))
}

enum Overriding<'a> {
    Impossible,
    OutsideTheModule,
    BySubclassOf(&'a str),
}

fn overriding<'a>(file: &'a SourceFile, decl: &Decl) -> Overriding<'a> {
    let Some(class) = decl.parent.map(|parent| &file.decls[parent]) else { return Overriding::Impossible };
    if class.kind != DeclKind::Class
        || class.has_modifier("final")
        || decl.has_modifier("final")
        || decl.has_modifier("static")
        || decl.is_private()
    {
        return Overriding::Impossible;
    }
    match class.name.as_deref() {
        Some(name) if !class.has_modifier("open") => Overriding::BySubclassOf(name),
        _ => Overriding::OutsideTheModule,
    }
}

fn report_unless_subclassed(reporter: &mut Reporter, overriding: &Overriding<'_>, member: Option<&str>) {
    if let Overriding::BySubclassOf(class) = overriding {
        reporter.unless(match member {
            Some(member) => Query::OverriddenBelow((*class).to_string(), member.to_string()),
            None => Query::Subclassed((*class).to_string()),
        });
    }
}

const KNOWN_REQUIREMENT_PROBLEMS: &[&str] = &[
    "A class whose first inherited name is declared neither by the run, nor by the SDK's Swift interfaces, nor by the headers of the modules the run imports, such as a class of a binary framework or of a package not fetched, is not checked: that name may be a superclass adopting an Objective-C protocol, or such a protocol itself, and its requirements are not known. Fetch the package so that its sources are read.",
    "A member of an extension of a type the run does not declare goes unreported when the extension itself names a protocol unknown to the run, its dependencies and the SDK, unless the SDK declares the type as a struct or enum: the unknown protocol may be an Objective-C one, whose requirement dropping `async` or `throws` would break, and a type of a binary framework or of a package not fetched is not known to be a struct. Fetch the package so that its sources are read.",
    "Without an SDK, as on Linux, or for a platform whose SDK the root `Package.swift` or Xcode project does not declare, every protocol the run does not declare stays unknown and silences the finding, and the protocols of a module the run does not import are not read. Declare the platforms in `Package.swift` or the project, and suppress a wrong finding with a comment.",
    "A protocol of a binary framework or of a package not fetched that shares its name with a Swift protocol of the SDK is taken for the SDK's, so its witnesses are reported: the run reads no declaration of that package, and the protocols of the run and of the packages it fetched answer first. Fetch the package so that its sources are read, or suppress the finding with a comment.",
];

fn report_unless_unknown_requirements(reporter: &mut Reporter, file: &SourceFile, decl: &Decl) {
    if let Some(parent) = decl.parent
        && matches!(file.decls[parent].kind, DeclKind::Class | DeclKind::Actor | DeclKind::Extension)
        && file.decls[parent].name.is_some()
    {
        let member = decl.name.as_deref().unwrap_or("init");
        let first = match file.decls[parent].kind {
            DeclKind::Class => file.decls[parent]
                .inherits
                .as_deref()
                .and_then(|clause| crate::module::inherited(clause).next())
                .map(str::to_string),
            _ => None,
        };
        reporter.unless(Query::WitnessesOutsideTheRun(super::qualified_name(file, parent), member.to_string(), first));
    }
}

fn report_effect(
    reporter: &mut Reporter,
    file: &SourceFile,
    decl: &Decl,
    overriding: &Overriding<'_>,
    range: (usize, usize),
    messages: (String, String),
) {
    let requirement = decl.parent.filter(|&parent| {
        !decl.has_modifier("override")
            && file.decls[parent].name.is_some()
            && matches!(
                file.decls[parent].kind,
                DeclKind::Class | DeclKind::Actor | DeclKind::Extension | DeclKind::Struct | DeclKind::Enum
            )
    });
    let (plain, noted) = messages;
    let variants = match requirement {
        Some(parent) => {
            let query = Query::RequiresKnown(
                super::qualified_name(file, parent),
                member_name(decl).unwrap_or("init").to_string(),
            );
            vec![(plain, Some(query.clone())), (noted, Some(Query::Not(Box::new(query))))]
        }
        None => vec![(plain, None)],
    };
    for (message, unless) in variants {
        reporter.report(range.0, range.1, message);
        if let Some(query) = unless {
            reporter.unless(query);
        }
        report_unless_unknown_requirements(reporter, file, decl);
        report_unless_subclassed(reporter, overriding, member_name(decl));
    }
}

pub(super) struct AsyncWithoutAwait;

impl Norm for AsyncWithoutAwait {
    norm_meta! {
        id: "async-without-await",
        known_problems: KNOWN_REQUIREMENT_PROBLEMS,
        group: Lint,
        description: "Drop `async` from a function that never awaits, one that implements a protocol requirement included since a synchronous function satisfies an `async` requirement, which may stay `async` and which the finding then says; an `override`, which cannot drop it, a member of an `open` class or of a class the run subclasses, which an override could not add it back to, a member of a class or actor that conforms to a protocol neither the run nor the SDK's Swift interfaces declare as a Swift protocol, which may be an Objective-C protocol whose selector the change would break, a member exposed to Objective-C (`@objc`, `@IBAction`, `dynamic`, or in an `@objcMembers` class), whose selector the change would break, and a `@concurrent` one stay; a `public` or `open` one, whose signature is API, stays while `avoid_breaking_exported_api` is true (option: avoid_breaking_exported_api)",
        source: Community,
        options: &[crate::norm::OptionSpec::boolean("avoid_breaking_exported_api", true)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let keep_api = options.boolean("avoid_breaking_exported_api", true);
        for function in functions(file) {
            let decl = function.decl;
            let Some(asynchronous) = effect(file, &function, &["async"]) else { continue };
            let overriding = overriding(file, decl);
            if decl.has_attribute("@concurrent")
                || decl.has_modifier("override")
                || keep_api && is_exported(decl)
                || exposed_to_objc(file, decl)
                || matches!(overriding, Overriding::OutsideTheModule)
            {
                continue;
            }
            let awaits = owned(file, &function, NodeKind::AwaitExpr).next().is_some()
                || [PortKind::Let, PortKind::Var].into_iter().any(|kind| {
                    owned(file, &function, NodeKind::Decl(kind)).any(|node| has_modifier_child(file, node, "async"))
                })
                || owned(file, &function, NodeKind::ForStmt).any(|node| loop_marked(file, node, "await"));
            if !awaits {
                let token = &file.tokens[asynchronous];
                let name = decl.name.clone().unwrap_or_else(|| decl.kind.keyword().to_string());
                report_effect(
                    reporter,
                    file,
                    decl,
                    &overriding,
                    (token.start(), token.end()),
                    (
                        format!("Remove `async` from `{name}`; it never awaits."),
                        format!(
                            "Remove `async` from `{name}`; it never awaits, and the protocol requirement it implements may stay `async`."
                        ),
                    ),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func load() async -> Int {\n  await fetch()\n}",
                "final class Bridge: NSObject {\n  @objc func load() async {}\n}",
                "@objcMembers final class Bridge: NSObject {\n  func load() async {}\n}",
                "func load() async {\n  async let a = fetch()\n  _ = await a\n}",
                "override func load() async {}",
                "protocol P {\n  func load() async\n}",
                "@concurrent func decode(_ data: Data) async throws -> Model {\n  try JSONDecoder().decode(Model.self, from: data)\n}",
                "public func drop(_ count: Int) async throws {\n  skip(count)\n}",
                "func title() async -> String {\n  \"\\(await fetch())\"\n}",
                "func drain() async {\n  for await line in lines { use(line) }\n}",
                "struct S {\n  static func async(_ block: () -> Void) {\n    block()\n  }\n}",
                "class Base {\n  func update() async throws { fatalError(\"override\") }\n}\nclass Child: Base {\n  override func update() async throws { try await sync() }\n}",
                "class Base {\n  func update() async {\n    log()\n  }\n}\nclass Child: Base {}\nfinal class Grandchild: Child {\n  override func update() async { await sync() }\n}",
                "open class Base {\n  func update() async { log() }\n}",
                "final class Responder: NSObject, WKUIDelegate {\n  func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo) async {}\n}",
                "class Responder: NSObject, WKUIDelegate {\n  func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo) async {}\n}",
                "final class Store {}\nextension Store: Delegate {\n  func load() async { log() }\n}",
                "actor Session: URLSessionTaskDelegate {\n  func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest) async -> URLRequest? { nil }\n}",
            ]),
            invalid: strings(&[
                "class Base {\n  func update() async { log() }\n}\nfinal class Child: Base {}",
                "class Base {\n  func update() async { log() }\n  func save() async { await sync() }\n}\nfinal class Child: Base {\n  override func save() async { await sync() }\n}",
                "protocol LoaderProtocol {\n  func load() async -> Int\n}\nfinal class Mock: LoaderProtocol {\n  func load() async -> Int { 1 }\n}",
                "protocol LoaderProtocol {\n  func load() async -> Int\n}\nstruct Mock: LoaderProtocol {\n  func load() async -> Int { 1 }\n}",
                "protocol Service {\n  func load() async throws\n}\nextension Service {\n  func load() async throws {}\n}",
                "protocol Service {}\nactor Impl: Service {}\nextension Impl {\n  func refresh() async throws {}\n}",
                "func load() async -> Int {\n  Task { await fetch() }\n  return 1\n}",
                "@MainActor\nfunc load() async -> Int {\n  1\n}",
                "@GET(\"hello\")\nfunc hello(req: Request) async throws -> String {\n  \"hi\"\n}",
                "struct Impl {}\nextension Impl {\n  private func f() async { g() }\n}",
                "extension Collection {\n  func load() async {}\n}",
                "final class Base {\n  func update() async { fatalError(\"no\") }\n}",
                "struct Value: Sendable {\n  func load() async { log() }\n}",
                "struct Store: Delegate {\n  func load() async { log() }\n}",
                "class Base {\n  private func update() async { log() }\n}",
                "class Base {\n  func update() async { log() }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("avoid_breaking_exported_api".to_string(), toml::Value::Boolean(false))],
            Examples {
                valid: strings(&["public func load() async -> Int {\n  await fetch()\n}"]),
                invalid: strings(&["public func drop(_ count: Int) async throws {\n  skip(count)\n}"]),
                ..Examples::default()
            },
        )]
    }
}

pub(super) struct UnneededThrows;

impl Norm for UnneededThrows {
    norm_meta! {
        id: "unneeded-throws",
        known_problems: KNOWN_REQUIREMENT_PROBLEMS,
        group: Lint,
        description: "Drop `throws` from a function that cannot throw, an `override` and one that implements a protocol requirement included, since a non-throwing function overrides a throwing one and satisfies a throwing requirement, which may stay `throws` and which the finding then says; a member of an `open` class or of a class the run subclasses, which an override could not add it back to, and a member of a class or actor that conforms to a protocol neither the run nor the SDK's Swift interfaces declare as a Swift protocol, which may be an Objective-C protocol whose selector the change would break, and a member exposed to Objective-C (`@objc`, `@IBAction`, `dynamic`, or in an `@objcMembers` class), whose selector the change would break, stay; a `public` or `open` one, whose signature is API, stays while `avoid_breaking_exported_api` is true (option: avoid_breaking_exported_api)",
        source: Community,
        options: &[crate::norm::OptionSpec::boolean("avoid_breaking_exported_api", true)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let keep_api = options.boolean("avoid_breaking_exported_api", true);
        for function in functions(file) {
            let decl = function.decl;
            let Some(throwing) = effect(file, &function, &["throws", "rethrows"]) else { continue };
            let overriding = overriding(file, decl);
            if keep_api && is_exported(decl)
                || exposed_to_objc(file, decl)
                || matches!(overriding, Overriding::OutsideTheModule)
            {
                continue;
            }
            let throws = owned(file, &function, NodeKind::ThrowStmt).next().is_some()
                || owned(file, &function, NodeKind::TryExpr)
                    .any(|node| !matches!(node_text(file, node).as_bytes().get(3), Some(b'?' | b'!')))
                || owned(file, &function, NodeKind::ForStmt).any(|node| loop_marked(file, node, "try"));
            if !throws {
                let token = &file.tokens[throwing];
                let name = decl.name.clone().unwrap_or_else(|| decl.kind.keyword().to_string());
                let keyword = token.text(&file.text);
                report_effect(
                    reporter,
                    file,
                    decl,
                    &overriding,
                    (token.start(), token.end()),
                    (
                        format!("Remove `{keyword}` from `{name}`; nothing in it throws."),
                        format!(
                            "Remove `{keyword}` from `{name}`; nothing in it throws, and the protocol requirement it implements may stay `throws`."
                        ),
                    ),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "func load() throws -> Int {\n  try fetch()\n}",
                "final class Bridge: NSObject {\n  @objc func load() throws {}\n}",
                "@objcMembers final class Bridge: NSObject {\n  func load() throws {}\n}",
                "func check(a: Int) throws {\n  if a < 0 { throw Failure() }\n}",
                "func show(_ body: () throws -> Int) rethrows {\n  print(\"\\(try body())\")\n}",
                "func drain() async throws {\n  for try await line in lines { use(line) }\n}",
                "class Base {\n  func update() async throws { fatalError(\"override\") }\n}\nclass Child: Base {\n  override func update() async throws { try await sync() }\n}",
                "public func load() throws -> Int {\n  1\n}",
                "class Child: Base {\n  override func load() throws {}\n}\nfinal class Grandchild: Child {\n  override func load() throws { try read() }\n}",
                "open class Base {\n  func update() throws { log() }\n}",
                "final class Value: NSObject, NSSecureCoding {\n  func check() throws { log() }\n}",
                "class Coder: NSObject, NSCoding {\n  func check() throws { log() }\n}",
            ]),
            invalid: strings(&[
                "protocol LoaderProtocol {\n  func load() throws\n}\nstruct Mock: LoaderProtocol {\n  func load() throws {}\n}",
                "protocol Service {\n  func load() throws\n}\nextension Service {\n  func load() throws {}\n}",
                "protocol Service {}\nextension Service {\n  func load() throws {}\n}",
                "protocol CommandProcessLaunchingProtocol {\n  func makeProcess(for request: CommandRequest) throws -> any CommandProcessProtocol\n}\nstruct ProcessCommandLauncherRepository: CommandProcessLaunchingProtocol {\n  func makeProcess(for request: CommandRequest) throws -> any CommandProcessProtocol { Process() }\n}",
                "func load() throws -> Int {\n  let a = try? fetch()\n  return a ?? 0\n}",
                "class Base {\n  func load() throws { try read() }\n}\nfinal class Child: Base {\n  override func load() throws {}\n}",
                "class Base {\n  func load() throws { try read() }\n}\nclass Child: Base {\n  override func load() throws {}\n}",
                "class Base {\n  func load() throws { try read() }\n}\nclass Child: Base {\n  override func load() throws {}\n}\nfinal class Grandchild: Child {}",
                "@Controller\nstruct Routes {\n  @GET(\"hi\")\n  func hi(req: Request) async throws -> String { \"hi\" }\n}",
                "struct Impl {}\nextension Impl {\n  func f() throws { g() }\n}",
                "@MainActor\nfunc load() throws -> Int {\n  1\n}",
                "@Test @ImagePipelineActor func streams() async throws {\n  #expect(events.isEmpty)\n}",
                "enum Mode: String, Sendable {\n  case a\n  func check() throws { log() }\n}",
                "struct Value: Codable {\n  var id: Int\n}\nextension Value: Delegate {\n  func check() throws { log() }\n}",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![(
            vec![("avoid_breaking_exported_api".to_string(), toml::Value::Boolean(false))],
            Examples {
                valid: strings(&["public func load() throws -> Int {\n  try fetch()\n}"]),
                invalid: strings(&["public func load() throws -> Int {\n  1\n}"]),
                ..Examples::default()
            },
        )]
    }
}

pub(super) fn enclosing_decl(file: &SourceFile, offset: usize) -> Option<&Decl> {
    file.decls
        .iter()
        .filter(|decl| file.decl_start(decl) <= offset && offset < file.decl_end(decl))
        .min_by_key(|decl| file.decl_end(decl) - file.decl_start(decl))
}

fn default_center(file: &SourceFile, centers: &mut Option<Vec<(usize, usize)>>, path: &str, callee: usize) -> bool {
    let centers = centers.get_or_insert_with(|| {
        uses_of(file, path, false).filter(|found| found.unless.is_empty()).map(|found| found.range()).collect()
    });
    centers.contains(&node_range(file, callee))
}

pub(super) struct NotificationCenterDetachment;

impl Norm for NotificationCenterDetachment {
    norm_meta! {
        id: "notification-center-detachment",
        group: Lint,
        description: "Remove a NotificationCenter observer of `self` only in `deinit`, in a file that adds block-based observers with `addObserver(forName:object:queue:using:)`; a selector-based observer can only be removed by `self`",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the calls decide")]
        if !file.text.contains("removeObserver") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut centers = None;
        let adds_by_block = syntax.of_kind(NodeKind::FunctionCallExpr).any(|call| {
            let parts = syntax.children(call);
            let (Some(callee), Some(list)) = (parts.first(), parts.iter().nth(1)) else { return false };
            if syntax.kind(list) != NodeKind::ArgumentList {
                return false;
            }
            last_code_token(file, callee).is_some_and(|name| file.token_text(name) == "addObserver")
                && syntax.children(list).first().is_some_and(|first| {
                    code_slice(file, first).first().is_some_and(|&label| file.code_text(label) == "forName")
                })
        });
        if !adds_by_block {
            return Ok(());
        }
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let parts = syntax.children(call);
            let Some([callee, list]) = parts.exact() else { continue };
            if syntax.kind(callee) != NodeKind::MemberAccessExpr || syntax.kind(list) != NodeKind::ArgumentList {
                continue;
            }
            let Some(name) = last_code_token(file, callee) else { continue };
            if file.token_text(name) != "removeObserver" {
                continue;
            }
            let Some([argument]) = syntax.children(list).exact() else { continue };
            if !matches!(code_slice(file, argument), &[only] if file.code_text(only) == "self") {
                continue;
            }
            let token = &file.tokens[name];
            if enclosing_decl(file, token.start()).is_some_and(|decl| decl.kind == DeclKind::Deinit) {
                continue;
            }
            reporter.report(
                token.start(),
                token.end(),
                "Remove each observer by the token `addObserver` returned; remove `self` as a whole only in `deinit`.",
            );
            if !default_center(file, &mut centers, "NotificationCenter.default.removeObserver", callee) {
                reporter.unless(Query::DeclaresMember("removeObserver"));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "final class A {\n  deinit {\n    NotificationCenter.default.removeObserver(self)\n  }\n}",
                "final class A {\n  func stop() {\n    NotificationCenter.default.removeObserver(self, name: .x, object: nil)\n  }\n}",
                "final class A {\n  func stop() {\n    NotificationCenter.default.removeObserver(token)\n  }\n}",
                "final class DataCenter {\n  func removeObserver(_ observer: AnyObject) {}\n}\nfinal class A {\n  let dataCenter = DataCenter()\n  func stop() {\n    dataCenter.removeObserver(self)\n  }\n}",
                "final class A {\n  func start() {\n    NotificationCenter.default.addObserver(self, selector: #selector(changed), name: .x, object: nil)\n  }\n  func stop() {\n    NotificationCenter.default.removeObserver(self)\n  }\n}",
            ]),
            invalid: strings(&[
                "final class A {\n  var token: Any?\n  func start() {\n    token = NotificationCenter.default.addObserver(forName: .x, object: nil, queue: nil) { _ in }\n  }\n  func stop() {\n    NotificationCenter.default.removeObserver(self)\n  }\n}",
                "final class A {\n  var token: Any?\n  func start() {\n    token = notificationCenter.addObserver(forName: .x, object: nil, queue: nil) { _ in }\n  }\n  func stop() {\n    notificationCenter\n      .removeObserver(self)\n  }\n}",
                "final class Bus {\n  func removeObserver(_ any: Any) {}\n}\nfinal class A {\n  var token: Any?\n  func start() {\n    token = NotificationCenter.default.addObserver(forName: .x, object: nil, queue: nil) { _ in }\n  }\n  func stop() {\n    let center = NotificationCenter.default\n    center.removeObserver(self)\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

pub(super) struct DiscardedNotificationObserver;

impl Norm for DiscardedNotificationObserver {
    norm_meta! {
        id: "discarded-notification-observer",
        group: Lint,
        description: "Keep the token a block-based NotificationCenter observer returns",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the calls decide")]
        if !file.text.contains("addObserver") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let mut centers = None;
        for index in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let node = &syntax.nodes[index];
            let children = syntax.children(index);
            let Some(callee) = children.first() else { continue };
            if accessed_member(file, callee) != Some("addObserver") {
                continue;
            }
            let Some(list) = children.get(1).filter(|&list| syntax.kind(list) == NodeKind::ArgumentList) else {
                continue;
            };
            let Some(first) = syntax.children(list).first() else { continue };
            if !matches!(code_slice(file, first), [label, colon, ..]
                if file.code_text(*label) == "forName" && file.code_text(*colon) == ":")
            {
                continue;
            }
            let Some(parent) = syntax.parent(index) else { continue };
            let discarded = match syntax.kind(parent) {
                NodeKind::CodeBlock => code_block_discards_value(file, parent),
                NodeKind::ClosureExpr => {
                    let statements = syntax
                        .children(parent)
                        .into_iter()
                        .filter(|&child| !matches!(syntax.kind(child), NodeKind::ClosureSignature))
                        .count();
                    statements > 1
                }
                NodeKind::SequenceExpr => {
                    let siblings = syntax.children(parent);
                    siblings.len() == 3
                        && syntax.kind(siblings.at(0)) == NodeKind::DiscardAssignmentExpr
                        && siblings.at(2) == index
                }
                _ => false,
            };
            if discarded {
                reporter.report(
                    node.start as usize,
                    node.end as usize,
                    "Store the token that `addObserver(forName:...)` returns so the observer can be removed later.",
                );
                if !default_center(file, &mut centers, "NotificationCenter.default.addObserver", callee) {
                    reporter.unless(Query::DeclaresMember("addObserver"));
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "final class A {\n  var token: (any NSObjectProtocol)?\n  func start() {\n    token = NotificationCenter.default.addObserver(forName: .x, object: nil, queue: nil) { _ in }\n  }\n}",
                "final class Bus {\n  func addObserver(forName name: String, using block: () -> Void) {}\n}\nfunc start(bus: Bus) {\n  bus.addObserver(forName: \"x\") {}\n  print(1)\n}",
            ]),
            invalid: strings(&[
                "func start() {\n  NotificationCenter.default.addObserver(forName: .x, object: nil, queue: nil) { _ in }\n  print(1)\n}",
                "func start() {\n  _ = NotificationCenter.default.addObserver(forName: .x, object: nil, queue: nil) { _ in }\n}",
                "final class Bus {\n  func addObserver(forName name: String, using block: () -> Void) {}\n}\nfunc start() {\n  let center = NotificationCenter.default\n  _ = center.addObserver(forName: .x, object: nil, queue: nil) { _ in }\n}",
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
    fn discardedNotificationObserver_WithSingleStatementBodies_ReportsDiscardedTokens() {
        let call = "NotificationCenter.default.addObserver(forName: .x, object: nil, queue: nil) { _ in }";
        for body in [
            "func start() { CALL }",
            "func start() -> Void { CALL }",
            "class Watcher { init() { CALL } }",
            "class Watcher { deinit { CALL } }",
            "func start() { if ready { CALL } else { stop() } }",
            "func start() { for _ in items { CALL } }",
            "func start() { while ready { CALL } }",
            "func start() { do { CALL } }",
            "func start() { defer { CALL } }",
            "let action = { if ready { CALL } }",
        ] {
            let source = body.replace("CALL", call);
            let found = crate::module::settled(DiscardedNotificationObserver, &[&source]);
            assert_eq!(found[0].len(), 1, "{source}");
            assert_eq!(&source[found[0][0].start..found[0][0].end], call);
        }
        for body in [
            "func start() -> any NSObjectProtocol { CALL }",
            "var token: any NSObjectProtocol { CALL }",
            "let token = if ready { CALL } else { fallback }",
            "func start() -> any NSObjectProtocol { if ready { fallback } else if enabled { CALL } else { fallback } }",
            "let makeToken = { if ready { CALL } else { fallback } }",
        ] {
            let source = body.replace("CALL", call);
            assert!(crate::module::settled(DiscardedNotificationObserver, &[&source])[0].is_empty(), "{source}");
        }
    }

    fn messages(norm: impl Norm, source: &str) -> Vec<String> {
        crate::module::settled(norm, &[source]).remove(0).into_iter().map(|finding| finding.message).collect()
    }

    fn messages_with_objc(norm: impl Norm, source: &str, header: &str) -> Vec<String> {
        let file = SourceFile::parse("F.swift", source.to_string());
        let mut index = crate::module::Index::build([crate::module::Declared::of(&file)]);
        index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&[]).with_objc(header))));
        index.place(vec![crate::project::Target::default()], |_| 0);
        let mut reporter = Reporter::new(norm.id(), crate::norm::Severity::Warning);
        let checked = norm.check(&file, &Options::default(), &mut reporter);
        assert_eq!(checked, Ok(()));
        reporter.findings.retain(|finding| finding.unless.as_ref().is_none_or(|query| !index.answers(query, 0)));
        reporter.findings.into_iter().map(|finding| finding.message).collect()
    }

    #[test]
    fn unneededThrows_WithAWitnessOfARequirementOfTheRun_SaysTheRequirementMayStay() {
        let source = "protocol Launching {\n  func make() throws -> Int\n}\nstruct Repository: Launching {\n  func make() throws -> Int { 1 }\n}\n";

        assert_eq!(
            messages(UnneededThrows, source),
            [
                "Remove `throws` from `make`; nothing in it throws, and the protocol requirement it implements may stay `throws`."
            ]
        );
    }

    #[test]
    fn unneededThrows_WithAWitnessThroughAnExtensionOfAClass_SaysTheRequirementMayStay() {
        let source = "protocol Launching {\n  func make() throws\n}\nfinal class Repository {}\nextension Repository: Launching {\n  func make() throws {}\n}\n";

        let found = messages(UnneededThrows, source);

        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("may stay `throws`."), "{}", found[0]);
    }

    #[test]
    fn unneededThrows_WithAMemberOfAProtocolExtensionThatIsNoRequirement_StaysPlain() {
        let source = "protocol Service {}\nextension Service {\n  func load() throws {}\n}\n";

        assert_eq!(messages(UnneededThrows, source), ["Remove `throws` from `load`; nothing in it throws."]);
    }

    #[test]
    fn unneededThrows_WithAProtocolTheRunDoesNotKnow_StaysPlain() {
        let source = "struct Store: Delegate {\n  func load() throws {}\n}\n";

        assert_eq!(messages(UnneededThrows, source), ["Remove `throws` from `load`; nothing in it throws."]);
    }

    #[test]
    fn unneededThrows_WithAnOverride_StaysPlain() {
        let source = "protocol Launching {\n  func make() throws\n}\nclass Base: Launching {\n  func make() throws { try run() }\n}\nfinal class Child: Base {\n  override func make() throws {}\n}\n";

        assert_eq!(messages(UnneededThrows, source), ["Remove `throws` from `make`; nothing in it throws."]);
    }

    #[test]
    fn unneededThrows_WithAFunctionOutsideAnyRequirement_StaysPlain() {
        let source = "protocol Launching {\n  func make() throws\n}\nstruct Repository: Launching {\n  func make() throws { try run() }\n  func other() throws {}\n}\n";

        assert_eq!(messages(UnneededThrows, source), ["Remove `throws` from `other`; nothing in it throws."]);
    }

    #[test]
    fn asyncWithoutAwait_WithAWitnessOfARequirementOfTheRun_SaysTheRequirementMayStay() {
        let source = "protocol Loader {\n  func load() async -> Int\n}\nfinal class Mock: Loader {\n  func load() async -> Int { 1 }\n}\n";

        assert_eq!(
            messages(AsyncWithoutAwait, source),
            [
                "Remove `async` from `load`; it never awaits, and the protocol requirement it implements may stay `async`."
            ]
        );
    }

    #[test]
    fn asyncWithoutAwait_WithAnUnknownProtocolOnAStruct_StaysPlain() {
        let source = "struct Store: Delegate {\n  func load() async { log() }\n}\n";

        assert_eq!(messages(AsyncWithoutAwait, source), ["Remove `async` from `load`; it never awaits."]);
    }

    #[test]
    fn asyncWithoutAwait_WithAnObjectiveCRequirement_ReportsNothing() {
        let source = "final class Responder: NSObject, WKUIDelegate {\n  func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo) async {}\n}\n";

        assert!(messages(AsyncWithoutAwait, source).is_empty());
    }

    #[test]
    fn asyncWithoutAwait_WithAnObjCImportedName_KeepsWitnessAndFlagsPrefixMatches() {
        let source = "struct Client: Fetching {\n  func fetchUser() async {}\n  func fetch() async {}\n  func fetchOther() async {}\n}\n";
        let header = "@protocol Fetching\n- (void)fetchUserWithID:(id)identifier completionHandler:(void (^)(id))completionHandler;\n@end\n";

        assert_eq!(
            messages_with_objc(AsyncWithoutAwait, source, header),
            [
                "Remove `async` from `fetchUser`; it never awaits, and the protocol requirement it implements may stay `async`.",
                "Remove `async` from `fetch`; it never awaits.",
                "Remove `async` from `fetchOther`; it never awaits.",
            ]
        );
    }

    #[test]
    fn unneededThrows_WithAnObjCImportedName_KeepsWitnessAndFlagsPrefixMatches() {
        let source = "struct Client: Fetching {\n  func fetchUser() throws {}\n  func fetch() throws {}\n  func fetchOther() throws {}\n}\n";
        let header = "@protocol Fetching\n- (BOOL)fetchUserWithID:(id)identifier error:(NSError **)error;\n@end\n";

        assert_eq!(
            messages_with_objc(UnneededThrows, source, header),
            [
                "Remove `throws` from `fetchUser`; nothing in it throws, and the protocol requirement it implements may stay `throws`.",
                "Remove `throws` from `fetch`; nothing in it throws.",
                "Remove `throws` from `fetchOther`; nothing in it throws.",
            ]
        );
    }
}
