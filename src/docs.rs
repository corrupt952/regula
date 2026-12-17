use crate::engine::Configured;
use crate::norm::{Autocorrect, Examples, Profile};
use std::fmt::Write as _;

pub(crate) const BASE_URL: &str = "https://corrupt952.github.io/regula/";

pub(crate) fn url(base: &str, id: &str) -> String {
    format!("{base}#norm-{id}")
}

pub(crate) struct Reference<'a> {
    pub commands: Vec<(&'a str, String)>,
    pub options: &'a str,
    pub notes: &'a str,
}

const SETTINGS: &[(&str, &str)] = &[
    ("root", "The directory include and exclude are read from; by default the directory of regula.toml."),
    (
        "include",
        "Glob patterns of the files to check: * and ? stay within a directory, ** crosses directories, {a,b} takes either, and \\ makes the next character literal. Default: [\"**/*.swift\"].",
    ),
    (
        "exclude",
        "Glob patterns of the files to leave out, written as include's. Setting it replaces the default, so list .build again to keep it out. Default: [\".build/**\", \"**/.build/**\"].",
    ),
    ("builtins", "false turns every built-in norm off, leaving only the Lua norms. Default: true."),
    (
        "follow_symlinks",
        "Whether the walk reads symbolic links and enters linked directories; a file reached through several links is read once. Default: true.",
    ),
    (
        "pending_norms",
        "\"enable\" or \"disable\": what to do with the norms added since the last release, which stay off and are named on every run until this or their own table decides.",
    ),
    (
        "generated",
        "\"check\" (the default) checks every file; a list of comment texts, such as [\"Generated using SwiftGen\"], leaves out a file whose leading comments hold one of them, ignoring case.",
    ),
    (
        "swift_version",
        "The Swift language mode norms assume, such as 5 or 6; read from Package.swift or the Xcode project when absent.",
    ),
    ("lua", "A list of Lua files that declare norms, relative to regula.toml."),
    (
        "lua_timeout",
        "Seconds one Lua norm may run on one file before it is stopped; 0 turns the limit off. Default: 5.",
    ),
    ("lua_max_memory", "MiB one Lua norm may use before it is stopped; 0 turns the limit off. Default: 256."),
    (
        "docs_url",
        "The address of the page that documents the norms, which is where a built-in norm's link points: this address followed by #norm- and the norm's id.",
    ),
    (
        "inherit",
        "A list of configuration files to read first; later files and this one override earlier ones key by key.",
    ),
    (
        "inherit_mode",
        "{ merge = [keys], override = [keys] }: which list settings add up across inherited files instead of replacing each other.",
    ),
    ("[norms.ID] enabled", "true or false: whether the norm runs."),
    ("[norms.ID] severity", "\"info\", \"warning\" or \"error\"."),
    ("[norms.ID] fix", "\"none\", \"safe\" or \"unsafe\": which fixes regula fix may apply for this norm."),
    ("[norms.ID] include, exclude", "Glob patterns that narrow or widen the files this norm looks at."),
    (
        "[norms.ID] other keys",
        "The norm's own options and styles, listed under the norm. Each takes the type of its default (a whole number 0 or more, true or false, a string, a list of strings, or one of the styles); another type, an unknown key or a pattern that does not compile exits 2 and names the norm, the key, what it takes and the value written.",
    ),
    (
        "[groups.NAME] enabled",
        "false turns off every norm of the group; true turns on those of its norms that are on by default, even with builtins = false, and leaves pending and off-by-default norms as they are. A norm's own enabled wins.",
    ),
    (
        "[groups.NAME] severity",
        "\"info\", \"warning\" or \"error\" for every norm of the group whose own table sets no severity.",
    ),
    (
        "[[overrides]] files",
        "Glob patterns, read from root as include is, of the files an override applies to. Overrides apply in the order they are written, those of inherited files first, and a later one wins key by key.",
    ),
    (
        "[overrides.norms.ID]",
        "enabled, severity, fix and options of the norm for those files, laid over its [norms.ID] table; a key it leaves out keeps the table's value, and a list replaces the table's. include and exclude are not taken: the norm's own still decide which files it looks at, and --only and --except still win.",
    ),
    (
        "[overrides.groups.NAME]",
        "enabled and severity of a group for those files, as [groups.NAME] takes them; a norm's own setting, in [norms.ID] or in an override, still wins over a group's.",
    ),
];

const FORMATS: &[(&str, &str)] = &[
    (
        "text",
        "Each finding starts with path:line:column: severity[norm] message, with (fixable) when regula can apply a fix. --show-url and --show-description add the norm's link and description. --show-fix adds a help block with the rewritten code and its safety. A summary follows the findings.",
    ),
    (
        "json",
        "Each line contains one object with path, line, column, end_line, end_column, severity, norm, message, url (when the norm has one), fixable, fix, and suppressed with reason under --show-suppressed. A finding with edits also has a suggestion with safety (safe or unsafe), edits (start_line, start_column, end_line, end_column, replacement), and replacement_text with the affected lines after those edits. Edit positions refer to the original source and use 1-based lines and Unicode code point columns, with an exclusive end. Edits without a safety declaration are listed as unsafe. A file regula could not read, or a Lua norm it had to stop, is an object with \"fatal\":true.",
    ),
    ("xcode", "Lines Xcode shows as build issues: path:line:column: severity: message (norm)."),
    ("github", "GitHub Actions workflow commands that annotate the changed lines."),
    (
        "sarif",
        "One SARIF 2.1.0 log for code scanning: a rule per norm with helpUri when the norm has a link, a result per finding, and a tool execution notification per unreadable file or stopped norm.",
    ),
    ("offenses", "Only the number of findings of each norm, most first."),
];

pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

const SHOWN_HEAD: usize = 12;
const SHOWN_TAIL: usize = 6;

fn pre(out: &mut String, text: &str) {
    let _ = writeln!(out, "<pre>{}</pre>", escape(text.trim_end_matches('\n')));
}

fn example_pre(out: &mut String, text: &str) {
    let text = text.trim_end_matches('\n');
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= SHOWN_HEAD + SHOWN_TAIL + 22 {
        pre(out, text);
        return;
    }
    let left_out = lines.len() - SHOWN_HEAD - SHOWN_TAIL;
    let _ = writeln!(
        out,
        "<pre>{}\n⋮ {left_out} lines left out\n{}</pre>",
        escape(&lines[..SHOWN_HEAD].join("\n")),
        escape(&lines[lines.len() - SHOWN_TAIL..].join("\n"))
    );
}

fn examples(out: &mut String, title: &str, sources: &[String]) {
    for source in sources {
        let _ = writeln!(out, "<p><em>{}</em></p>", escape(title));
        example_pre(out, source);
    }
}

fn fixed(out: &mut String, pairs: &[(String, String)]) {
    for (input, output) in pairs {
        out.push_str("<p><em>Fixed</em></p>\n");
        example_pre(out, &format!("{}\n-- becomes --\n{}", input.trim_end_matches('\n'), output));
    }
}

fn norm_section(out: &mut String, configured: &Configured) {
    let norm = configured.norm.as_ref();
    let id = norm.id();
    let written = match norm.profile() {
        Profile::BuiltIn => format!("built-in/{}", norm.source().name()),
        Profile::Lua => "lua".to_string(),
    };
    let on = match norm.profile() {
        Profile::Lua => true,
        Profile::BuiltIn => norm.on_by_default() && !norm.pending(),
    };
    let fix = match norm.autocorrect() {
        Autocorrect::None => "none",
        Autocorrect::Safe => "safe (regula fix)",
        Autocorrect::Unsafe => "unsafe (regula fix --unsafe)",
    };
    let _ = writeln!(out, "<section id=\"norm-{}\">", escape(id));
    let _ = writeln!(out, "<h3><a href=\"#norm-{0}\">{0}</a></h3>", escape(id));
    let _ = writeln!(out, "<p>{}</p>", escape(norm.description()));
    out.push_str("<ul>\n");
    let _ = writeln!(out, "<li>Written: {}</li>", escape(&written));
    let _ = writeln!(out, "<li>Group: {}</li>", norm.group().map_or("none", crate::norm::Group::name));
    let _ = writeln!(out, "<li>On by default: {}</li>", if on { "yes" } else { "no" });
    let _ = writeln!(out, "<li>Pending: {}</li>", if norm.pending() { "yes" } else { "no" });
    let _ = writeln!(out, "<li>Severity: {}</li>", escape(norm.default_severity().name()));
    let _ = writeln!(out, "<li>Fix: {}</li>", escape(fix));
    if let Some(url) = &configured.url {
        let _ = writeln!(out, "<li>Link: <code>{}</code></li>", escape(url));
    }
    for reference in norm.references() {
        let _ = writeln!(out, "<li>Reference: <a href=\"{0}\">{0}</a></li>", escape(reference));
    }
    out.push_str("</ul>\n");
    let shapes = crate::engine::option_shapes(norm);
    if !shapes.is_empty() {
        out.push_str("<p>Options and styles, with their defaults and types:</p>\n<ul>\n");
        for (key, kind, default) in &shapes {
            let shown = match default {
                Some(default) => format!("{key} = {}", crate::todo::value(default)),
                None => format!("{key}: {}", kind.unwrap_or("any")),
            };
            let _ = writeln!(out, "<li><code>{}</code></li>", escape(&shown));
        }
        out.push_str("</ul>\n");
    }
    if !norm.known_problems().is_empty() {
        out.push_str("<p>Known problems:</p>\n<ul>\n");
        for problem in norm.known_problems() {
            let _ = writeln!(out, "<li>{}</li>", escape(problem));
        }
        out.push_str("</ul>\n");
    }
    let shown: Examples = norm.examples();
    examples(out, "Good", &shown.valid);
    examples(out, "Bad", &shown.invalid);
    fixed(out, &shown.fixed);
    for (set, variant) in &norm.style_examples() {
        let label = set
            .iter()
            .map(|(key, value)| format!("{key} = {}", crate::todo::value(value)))
            .collect::<Vec<_>>()
            .join(", ");
        examples(out, &format!("Good with {label}"), &variant.valid);
        examples(out, &format!("Bad with {label}"), &variant.invalid);
    }
    out.push_str("</section>\n");
}

const STYLE: &str = "<style>
:root { --bg: #fbfbfa; --fg: #1d2126; --muted: #5b6470; --line: #dfe2e6; --code: #f1f3f5; --accent: #2f5f8f; }
@media (prefers-color-scheme: dark) { :root { --bg: #15181c; --fg: #e3e6ea; --muted: #9aa3ad; --line: #2c3238; --code: #1d2227; --accent: #8db4dc; color-scheme: dark; } }
body { background: var(--bg); color: var(--fg); font: 15px/1.6 -apple-system, BlinkMacSystemFont, \"Segoe UI\", sans-serif; max-width: 860px; margin: 0 auto; padding: 24px 16px 64px; }
a { color: var(--accent); }
h2 { margin-top: 2.5em; border-bottom: 1px solid var(--line); padding-bottom: .3em; }
section[id^=\"norm-\"] { border-top: 1px solid var(--line); margin-top: 2em; }
h3 a { text-decoration: none; }
pre, code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 13px; }
pre { background: var(--code); padding: 10px 12px; border-radius: 4px; overflow-x: auto; }
code { overflow-wrap: anywhere; }
em { color: var(--muted); }
#norms ul { columns: 16rem; }
</style>
";

pub(crate) fn render(reference: &Reference<'_>, norms: &[Configured]) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>regula</title>\n");
    out.push_str(STYLE);
    out.push_str("</head>\n<body>\n");
    out.push_str("<h1>regula</h1>\n<p>regula checks Swift code against norms, and fixes what it can.</p>\n");
    out.push_str("<nav>\n<ul>\n<li><a href=\"#commands\">Commands</a></li>\n<li><a href=\"#configuration\">Configuration</a></li>\n<li><a href=\"#lua\">Lua API</a></li>\n<li><a href=\"#output\">Output formats</a></li>\n<li><a href=\"#norms\">Norms</a></li>\n</ul>\n</nav>\n");
    out.push_str("<section id=\"commands\">\n<h2>Commands</h2>\n");
    for (usage, description) in &reference.commands {
        pre(&mut out, usage);
        let _ = writeln!(out, "<p>{}</p>", escape(description).replace('\n', "<br>\n"));
    }
    pre(&mut out, reference.options);
    pre(&mut out, reference.notes);
    out.push_str("</section>\n<section id=\"configuration\">\n<h2>Configuration</h2>\n<p>regula reads the nearest regula.toml.</p>\n<dl>\n");
    for (key, text) in SETTINGS {
        let _ = writeln!(out, "<dt><code>{}</code></dt>\n<dd>{}</dd>", escape(key), escape(text));
    }
    out.push_str("</dl>\n</section>\n<section id=\"lua\">\n<h2>Lua API</h2>\n<p>A Lua norm is written against these definitions, which regula types prints for a Lua language server.</p>\n");
    pre(&mut out, crate::typedefs::DEFINITIONS);
    out.push_str("</section>\n<section id=\"output\">\n<h2>Output formats</h2>\n<dl>\n");
    for (name, text) in FORMATS {
        let _ = writeln!(out, "<dt><code>{}</code></dt>\n<dd>{}</dd>", escape(name), escape(text));
    }
    out.push_str("</dl>\n</section>\n<section id=\"norms\">\n<h2>Norms</h2>\n<p>Each norm belongs to a group, which [groups.NAME] turns on or off and gives a severity; a Lua norm names its own group, or none.</p>\n");
    let groups = crate::norm::Group::ALL.map(Some);
    for group in groups.iter().chain([&None]) {
        let mut members = norms.iter().filter(|configured| configured.norm.group() == *group).peekable();
        if members.peek().is_none() {
            continue;
        }
        let name = group.map_or("no group", crate::norm::Group::name);
        let _ = writeln!(out, "<h3 id=\"group-{0}\">{0}</h3>\n<ul>", escape(&name.replace(' ', "-")));
        for configured in members {
            let _ = writeln!(out, "<li><a href=\"#norm-{0}\">{0}</a></li>", escape(configured.norm.id()));
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</section>\n");
    for configured in norms {
        norm_section(&mut out, configured);
    }
    out.push_str("</body>\n</html>\n");
    out
}
