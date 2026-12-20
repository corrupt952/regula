use super::nodes::{
    FORCE_STYLES, code_in, explained_by_comment, force_message, has_attribute_child, has_modifier_child, node_range,
    node_text,
};
use super::strings;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter, StyleExamples, style_examples};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};

#[expect(clippy::disallowed_methods, reason = "`.init` is Swift's explicit reference to an initializer")]
fn literal_argument_call(file: &SourceFile, call: usize) -> Option<String> {
    let syntax = &file.syntax;
    let children = syntax.children(call);
    let (callee, rest) = children.split_first()?;
    let arguments = rest.iter().find(|&child| syntax.kind(child) == NodeKind::ArgumentList)?;
    if rest.len() != 1 {
        return None;
    }
    let mut labels = String::new();
    let elements = syntax.children(arguments);
    if elements.is_empty() {
        return None;
    }
    for element in elements {
        let parts = syntax.children(element);
        let [value] = parts.exact()?;
        if syntax.kind(value) != NodeKind::StringLiteralExpr || !syntax.children(value).is_empty() {
            return None;
        }
        let (start, end) = node_range(file, element);
        let tokens = code_in(file, start, end);
        let label = match tokens.get(1).map(|&token| file.token_text(token)) {
            Some(":") => file.token_text(tokens[0]),
            _ => "_",
        };
        labels.push_str(label);
        labels.push(':');
    }
    let callee = node_text(file, callee);
    let callee = callee.strip_suffix(".init").unwrap_or(callee);
    Some(format!("{callee}({labels})"))
}

pub(super) struct ForceUnwrapping;

impl Norm for ForceUnwrapping {
    norm_meta! {
        id: "force-unwrapping",
        group: Safety,
        description: "Unwrap with `if let`, `guard let` or `??` instead of `!`; a call listed in `ignored_literal_argument_functions`, such as `URL(string:)`, whose arguments are all plain string literals stays (options: enforced_style, ignored_literal_argument_functions, empty by default)",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::style("enforced_style", "supported_styles", FORCE_STYLES),
            OptionSpec::strings("ignored_literal_argument_functions", &[]),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", FORCE_STYLES);
        let ignored = options.strings("ignored_literal_argument_functions", &[]);
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::ForceUnwrapExpr) {
            let node = &syntax.nodes[index];
            let operand = syntax.children(index).first();
            if let Some(operand) = operand
                && syntax.kind(operand) == NodeKind::FunctionCallExpr
                && literal_argument_call(file, operand).is_some_and(|name| ignored.contains(&name.as_str()))
            {
                continue;
            }
            let end = node.end as usize;
            if style == "allow_with_comment" && explained_by_comment(file, end - 1) {
                continue;
            }
            reporter.report(
                end - 1,
                end,
                force_message(style, "Unwrap the optional with `if let`, `guard let` or `??` instead of `!`."),
            );
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["let a = b ?? c", "if let a { use(a) }", "let ok = a != b", "var view: NSView!"]),
            invalid: strings(&[
                "let a = b!",
                "let a = dict[\"k\"]!.count",
                "let url = URL(string: text)!",
                "let url = URL(string: \"https://example.com\")!",
            ]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![style_examples(
            "enforced_style",
            "allow_with_comment",
            strings(&[
                "// `load` registered the key a line above.\nlet a = dict[\"k\"]!",
                "let a = dict[\"k\"]! // `load` registered the key a line above.",
            ]),
            strings(&["let a = b!", "// \nlet a = b!"]),
        )]
    }
}

const IUO_STYLES: &[&str] = &["all_except_iboutlets", "all", "weak_except_iboutlets"];

pub(super) struct ImplicitlyUnwrappedOptional;

impl Norm for ImplicitlyUnwrappedOptional {
    norm_meta! {
        id: "implicitly-unwrapped-optional",
        file_local: true,
        group: Safety,
        description: "Declare `T?` rather than `T!` (option: enforced_style)",
        source: Community,
        on_by_default: false,
        options: &[OptionSpec::style("enforced_style", "supported_styles", IUO_STYLES)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let style = options.style("enforced_style", "supported_styles", IUO_STYLES);
        let syntax = &file.syntax;
        for index in syntax.of_kind(NodeKind::ImplicitlyUnwrappedOptionalType) {
            let node = &syntax.nodes[index];
            let property = syntax
                .ancestors(index)
                .find(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::Decl(_)))
                .filter(|&decl| syntax.kind(decl) == NodeKind::Decl(PortKind::Var));
            let outlet = property.is_some_and(|decl| has_attribute_child(file, decl, "@IBOutlet"));
            let weak = property.is_some_and(|decl| {
                has_modifier_child(file, decl, "weak") || has_modifier_child(file, decl, "unowned")
            });
            let reported = match style {
                "all" => true,
                "weak_except_iboutlets" => weak && !outlet,
                _ => !outlet,
            };
            if reported {
                let written = node_text(file, index);
                let optional = format!("{}?", written.trim_end_matches('!'));
                reporter.report(
                    node.start as usize,
                    node.end as usize,
                    format!("Declare `{optional}` instead of the implicitly unwrapped `{written}`."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "var view: NSView?",
                "@IBOutlet var label: NSTextField!",
                "let a = b!",
                "let ok = a != b",
            ]),
            invalid: strings(&["var view: NSView!", "func load(name: String!) {}", "let views: [NSView!] = []"]),
            ..Examples::default()
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![
            style_examples(
                "enforced_style",
                "all",
                strings(&["var view: NSView?"]),
                strings(&["@IBOutlet var label: NSTextField!"]),
            ),
            style_examples(
                "enforced_style",
                "weak_except_iboutlets",
                strings(&["var view: NSView!", "@IBOutlet weak var label: NSTextField!"]),
                strings(&["weak var delegate: Delegate!"]),
            ),
        ]
    }
}

pub(super) struct UnownedVariableCapture;

impl Norm for UnownedVariableCapture {
    norm_meta! {
        id: "unowned-variable-capture",
        file_local: true,
        group: Safety,
        description: "Capture `weak` rather than `unowned` (option: allow_explicit_unsafe_unowned)",
        source: Community,
        on_by_default: false,
        options: &[OptionSpec::boolean("allow_explicit_unsafe_unowned", false)],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let allow_unsafe = options.boolean("allow_explicit_unsafe_unowned", false);
        let syntax = &file.syntax;
        for clause in syntax.of_kind(NodeKind::ClosureCaptureClause) {
            let node = &syntax.nodes[clause];
            let tokens = code_in(file, node.start as usize, node.end as usize);
            for (position, &token) in tokens.iter().enumerate() {
                if file.token_text(token) != "unowned" {
                    continue;
                }
                let previous = position.checked_sub(1).map(|p| file.token_text(tokens[p]));
                if !matches!(previous, Some("[") | Some(",")) {
                    continue;
                }
                let detail: Vec<&str> = tokens[position + 1..(position + 4).min(tokens.len())]
                    .iter()
                    .map(|&t| file.token_text(t))
                    .collect();
                if allow_unsafe && detail == ["(", "unsafe", ")"] {
                    continue;
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "in Swift's lexical grammar an identifier starts with a letter or `_`"
                )]
                let captured = tokens[position + 1..]
                    .iter()
                    .map(|&t| file.token_text(t))
                    .find(|text| !matches!(*text, "(" | ")" | "safe" | "unsafe"))
                    .filter(|text| text.starts_with(|c: char| c.is_alphabetic() || c == '_'));
                let message = match captured {
                    Some(name) => {
                        format!(
                            "Capture `[weak {name}]` instead of `[unowned {name}]` and handle `{name}` being `nil`."
                        )
                    }
                    None => "Capture with `weak` instead of `unowned` and handle `nil`.".to_string(),
                };
                let token = &file.tokens[token];
                reporter.report(token.start(), token.end(), message);
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&["let a = { [weak self] in self?.run() }", "let a = { [x] in x.run() }"]),
            invalid: strings(&[
                "let a = { [unowned self] in self.run() }",
                "let a = { [weak b, unowned(unsafe) self] in self.run() }",
            ]),
            ..Examples::default()
        }
    }
}
