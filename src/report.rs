use crate::norm::{Autocorrect, Edit, Finding};
use crate::syntax::SourceFile;
use std::borrow::Cow;
use std::fmt::Write as _;

pub(crate) struct MetricType {
    pub name: String,
    pub kind: &'static str,
    pub line: usize,
    pub body_lines: usize,
}

pub(crate) struct MetricFunction {
    pub name: String,
    pub owner: Option<String>,
    pub line: usize,
    pub body_lines: usize,
    pub cyclomatic_complexity: usize,
    pub cognitive_complexity: usize,
    pub max_nesting: usize,
    pub parameter_count: usize,
}

pub(crate) struct MetricFile {
    pub path: String,
    pub lines: usize,
    pub types: Vec<MetricType>,
    pub functions: Vec<MetricFunction>,
}

struct MetricSummary {
    file_count: usize,
    total_lines: usize,
    type_count: usize,
    function_count: usize,
    max_file_lines: usize,
    max_function_lines: usize,
    max_cyclomatic_complexity: usize,
    max_cognitive_complexity: usize,
    max_nesting: usize,
}

impl MetricSummary {
    fn of(files: &[MetricFile]) -> Self {
        let mut summary = Self {
            file_count: files.len(),
            total_lines: 0,
            type_count: 0,
            function_count: 0,
            max_file_lines: 0,
            max_function_lines: 0,
            max_cyclomatic_complexity: 0,
            max_cognitive_complexity: 0,
            max_nesting: 0,
        };
        for file in files {
            summary.total_lines += file.lines;
            summary.type_count += file.types.len();
            summary.function_count += file.functions.len();
            summary.max_file_lines = summary.max_file_lines.max(file.lines);
            for function in &file.functions {
                summary.max_function_lines = summary.max_function_lines.max(function.body_lines);
                summary.max_cyclomatic_complexity =
                    summary.max_cyclomatic_complexity.max(function.cyclomatic_complexity);
                summary.max_cognitive_complexity = summary.max_cognitive_complexity.max(function.cognitive_complexity);
                summary.max_nesting = summary.max_nesting.max(function.max_nesting);
            }
        }
        summary
    }
}

pub(crate) fn metrics_json(files: &[MetricFile]) -> String {
    let files_json: Vec<String> = files
        .iter()
        .map(|file| {
            let types: Vec<String> = file
                .types
                .iter()
                .map(|ty| {
                    format!(
                        "{{\"name\":{},\"kind\":{},\"line\":{},\"body_lines\":{}}}",
                        json_string(&ty.name),
                        json_string(ty.kind),
                        ty.line,
                        ty.body_lines
                    )
                })
                .collect();
            let functions: Vec<String> = file
                .functions
                .iter()
                .map(|function| {
                    format!(
                        "{{\"name\":{},\"owner\":{},\"line\":{},\"body_lines\":{},\"cyclomatic_complexity\":{},\"cognitive_complexity\":{},\"max_nesting\":{},\"parameter_count\":{}}}",
                        json_string(&function.name),
                        function.owner.as_deref().map_or_else(|| "null".to_string(), json_string),
                        function.line,
                        function.body_lines,
                        function.cyclomatic_complexity,
                        function.cognitive_complexity,
                        function.max_nesting,
                        function.parameter_count,
                    )
                })
                .collect();
            format!(
                "{{\"path\":{},\"lines\":{},\"types\":[{}],\"functions\":[{}]}}",
                json_string(&file.path),
                file.lines,
                types.join(","),
                functions.join(",")
            )
        })
        .collect();
    let summary = MetricSummary::of(files);
    format!(
        "{{\"files\":[{}],\"summary\":{{\"file_count\":{},\"total_lines\":{},\"type_count\":{},\"function_count\":{},\"max_file_lines\":{},\"max_function_lines\":{},\"max_cyclomatic_complexity\":{},\"max_cognitive_complexity\":{},\"max_nesting\":{}}}}}",
        files_json.join(","),
        summary.file_count,
        summary.total_lines,
        summary.type_count,
        summary.function_count,
        summary.max_file_lines,
        summary.max_function_lines,
        summary.max_cyclomatic_complexity,
        summary.max_cognitive_complexity,
        summary.max_nesting,
    )
}

pub(crate) fn metrics_text(files: &[MetricFile]) -> String {
    let summary = MetricSummary::of(files);
    let (file_word, type_word, function_word) = (
        if summary.file_count == 1 { "file" } else { "files" },
        if summary.type_count == 1 { "type" } else { "types" },
        if summary.function_count == 1 { "function" } else { "functions" },
    );
    let mut out = format!(
        "{} {file_word}, {} total lines, {} {type_word}, {} {function_word}\n",
        summary.file_count, summary.total_lines, summary.type_count, summary.function_count
    );
    for file in files {
        let _ = writeln!(out, "\n{} ({} lines)", one_line(&file.path), file.lines);
        for ty in &file.types {
            let _ = writeln!(out, "  {} {} at line {}: {} body lines", ty.kind, ty.name, ty.line, ty.body_lines);
        }
        for function in &file.functions {
            let name = function
                .owner
                .as_deref()
                .map_or_else(|| function.name.clone(), |owner| format!("{owner}.{}", function.name));
            let _ = writeln!(
                out,
                "  {name} at line {}: {} body lines, cyclomatic {}, cognitive {}, nesting {}, {} parameters",
                function.line,
                function.body_lines,
                function.cyclomatic_complexity,
                function.cognitive_complexity,
                function.max_nesting,
                function.parameter_count
            );
        }
    }
    out
}

pub(crate) fn text_line(file: &SourceFile, finding: &Finding, fixable: bool) -> String {
    let (line, column) = file.position(finding.start);
    let marker = if fixable { " (fixable)" } else { "" };
    let path = one_line(&file.path);
    let message = escaped_controls(&finding.message);
    format!("{path}:{line}:{column}: {}[{}] {message}{marker}", finding.severity.name(), finding.norm)
}

fn escaped_controls(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.chars().any(char::is_control) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

pub(crate) fn one_line(path: &str) -> std::borrow::Cow<'_, str> {
    if path.bytes().any(|byte| byte.is_ascii_control()) || path.as_bytes().first() == Some(&b'"') {
        std::borrow::Cow::Owned(json_string(path))
    } else {
        std::borrow::Cow::Borrowed(path)
    }
}

pub(crate) fn append_fix_help(out: &mut String, file: &SourceFile, finding: &Finding, safety: Autocorrect) {
    let Some(replacement) = replacement_text(file, &finding.fix) else { return };
    let safety = suggestion_safety(safety);
    let _ = write!(out, "\n  help ({safety}):");
    let mut lines = replacement.lines();
    match (lines.next(), lines.clone().next()) {
        (None, _) => out.push_str(" (empty replacement)"),
        (Some(line), None) if !line.is_empty() => {
            out.push(' ');
            out.push_str(line);
        }
        (Some(first), _) => {
            for line in std::iter::once(first).chain(lines) {
                out.push_str("\n      ");
                out.push_str(line);
            }
        }
    }
}

fn suggestion_safety(safety: Autocorrect) -> &'static str {
    match safety {
        Autocorrect::Safe => "safe",
        Autocorrect::Unsafe | Autocorrect::None => "unsafe",
    }
}

fn replacement_text(file: &SourceFile, edits: &[Edit]) -> Option<String> {
    let start = file.line_start(edits.iter().map(|edit| edit.start).min()?);
    let end = edits.iter().map(|edit| edit.end).max()?;
    let mut replacement = crate::engine::apply_in(&file.text, start..end, edits.iter());
    // At a line boundary, include the next line only if the edit joins it to the preview.
    if file.line_start(end) != end || (!replacement.is_empty() && replacement.as_bytes().last() != Some(&b'\n')) {
        replacement.push_str(&file.text[end..file.line_end(end)]);
    }
    Some(replacement)
}

pub(crate) type Suppressed<'a> = Option<Option<&'a str>>;

pub(crate) fn suppressed_marker(suppressed: Suppressed) -> String {
    let mut out = String::new();
    append_suppressed(&mut out, suppressed);
    out
}

pub(crate) fn append_suppressed(out: &mut String, suppressed: Suppressed) {
    match suppressed {
        None => {}
        Some(None) => out.push_str(" [suppressed]"),
        Some(Some(reason)) => {
            out.push_str(" [suppressed: ");
            out.push_str(reason);
            out.push(']');
        }
    }
}

pub(crate) fn json_line(
    file: &SourceFile,
    finding: &Finding,
    fixable: bool,
    safety: Option<Autocorrect>,
    suggested_safety: Autocorrect,
    suppressed: Suppressed,
    url: Option<&str>,
) -> String {
    let (line, column) = file.position(finding.start);
    let (end_line, end_column) = file.position(finding.end);
    let mut out = String::with_capacity(file.path.len() + finding.norm.len() + finding.message.len() + 144);
    out.push_str("{\"path\":");
    append_json_string(&mut out, &file.path);
    let _ = write!(out, ",\"line\":{line},\"column\":{column},\"end_line\":{end_line},\"end_column\":{end_column}");
    let _ = write!(out, ",\"severity\":\"{}\",\"norm\":", finding.severity.name());
    append_json_string(&mut out, &finding.norm);
    out.push_str(",\"message\":");
    append_json_string(&mut out, &finding.message);
    append_suggestion(&mut out, file, finding, suggested_safety);
    let _ = write!(out, ",\"fixable\":{fixable}");
    if let Some(url) = url {
        out.push_str(",\"url\":");
        append_json_string(&mut out, url);
    }
    if let Some(safety) = fix_safety(finding, safety) {
        let _ = write!(out, ",\"fix\":{{\"safety\":\"{safety}\",\"edits\":[");
        for (index, edit) in finding.fix.iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            let (line, column) = file.position(edit.start);
            let (end_line, end_column) = file.position(edit.end);
            let _ = write!(
                out,
                "{{\"start\":{},\"end\":{},\"line\":{line},\"column\":{column},\"end_line\":{end_line},\"end_column\":{end_column},\"text\":",
                edit.start, edit.end,
            );
            append_json_string(&mut out, &edit.text);
            out.push('}');
        }
        out.push_str("]}");
    }
    if let Some(reason) = suppressed {
        out.push_str(",\"suppressed\":true,\"reason\":");
        match reason {
            Some(reason) => append_json_string(&mut out, reason),
            None => out.push_str("null"),
        }
    }
    out.push('}');
    out
}

fn append_suggestion(out: &mut String, file: &SourceFile, finding: &Finding, safety: Autocorrect) {
    let Some(replacement) = replacement_text(file, &finding.fix) else { return };
    let safety = suggestion_safety(safety);
    let _ = write!(out, ",\"suggestion\":{{\"safety\":\"{safety}\",\"edits\":[");
    for (index, edit) in finding.fix.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        let (start_line, start_column) = file.position(edit.start);
        let (end_line, end_column) = file.position(edit.end);
        let _ = write!(
            out,
            "{{\"start_line\":{start_line},\"start_column\":{start_column},\"end_line\":{end_line},\"end_column\":{end_column},\"replacement\":"
        );
        append_json_string(out, &edit.text);
        out.push('}');
    }
    out.push_str("],\"replacement_text\":");
    append_json_string(out, &replacement);
    out.push('}');
}

fn fix_safety(finding: &Finding, safety: Option<Autocorrect>) -> Option<&'static str> {
    if finding.fix.is_empty() {
        return None;
    }
    match safety? {
        Autocorrect::None => None,
        safety => Some(safety.name()),
    }
}

pub(crate) fn xcode_path(file: &SourceFile) -> Cow<'_, str> {
    file.location.as_ref().and_then(|location| std::fs::canonicalize(location).ok()).map_or_else(
        || Cow::Borrowed(file.path.as_str()),
        |location| Cow::Owned(location.to_string_lossy().into_owned()),
    )
}

pub(crate) fn xcode_line(file: &SourceFile, finding: &Finding, fixable: bool, path: &str) -> String {
    let (line, column) = file.position(finding.start);
    let marker = if fixable { ", fixable" } else { "" };
    let path = one_line(path);
    format!(
        "{path}:{line}:{column}: {}: {} ({}{marker})",
        finding.severity.note_as("note"),
        escaped_controls(&finding.message),
        finding.norm
    )
}

pub(crate) fn github_line(file: &SourceFile, finding: &Finding, fixable: bool, suppressed: Suppressed) -> String {
    let (line, column) = file.position(finding.start);
    let (end_line, end_column) = file.position(finding.end);
    let mut out = String::with_capacity(file.path.len() + finding.norm.len() + finding.message.len() + 96);
    let _ = write!(out, "::{} file=", finding.severity.note_as("notice"));
    github_escape(&mut out, &file.path, true);
    let _ = write!(out, ",line={line},col={column},endLine={end_line},endColumn={end_column},title=regula ");
    github_escape(&mut out, &finding.norm, true);
    out.push_str("::");
    github_escape(&mut out, &finding.message, false);
    if fixable {
        out.push_str(" (fixable)");
    }
    match suppressed {
        None => {}
        Some(None) => out.push_str(" [suppressed]"),
        Some(Some(reason)) => {
            out.push_str(" [suppressed: ");
            github_escape(&mut out, reason, false);
            out.push(']');
        }
    }
    out
}

fn github_escape(out: &mut String, text: &str, property: bool) {
    let mut start = 0;
    for (at, byte) in text.bytes().enumerate() {
        let escaped = match byte {
            b'%' => "%25",
            b'\r' => "%0D",
            b'\n' => "%0A",
            b':' if property => "%3A",
            b',' if property => "%2C",
            _ => continue,
        };
        out.push_str(&text[start..at]);
        out.push_str(escaped);
        start = at + 1;
    }
    out.push_str(&text[start..]);
}

pub(crate) struct SarifRule<'a> {
    pub id: &'a str,
    pub description: &'a str,
    pub severity: crate::norm::Severity,
    pub help_uri: Option<&'a str>,
}

pub(crate) struct SarifShown<'a> {
    pub fixable: bool,
    pub safety: Option<Autocorrect>,
    pub rule_index: Option<usize>,
    pub suppressed: Suppressed<'a>,
}

pub(crate) fn sarif_result(file: &SourceFile, finding: &Finding, shown: &SarifShown) -> String {
    let (line, column) = file.position(finding.start);
    let (end_line, end_column) = file.position(finding.end);
    let index = shown.rule_index.map_or_default(|index| format!("\"ruleIndex\":{index},"));
    let uri = json_string(&uri_path(&file.path));
    let region = |start: usize, end: usize| {
        let (line, column) = file.position(start);
        let (end_line, end_column) = file.position(end);
        format!("{{\"startLine\":{line},\"startColumn\":{column},\"endLine\":{end_line},\"endColumn\":{end_column}}}")
    };
    let fixes = fix_safety(finding, shown.safety).map_or_default(|safety| {
        let replacements: Vec<String> = finding
            .fix
            .iter()
            .map(|edit| {
                format!(
                    "{{\"deletedRegion\":{},\"insertedContent\":{{\"text\":{}}}}}",
                    region(edit.start, edit.end),
                    json_string(&edit.text)
                )
            })
            .collect();
        format!(
            ",\"fixes\":[{{\"description\":{{\"text\":{}}},\"artifactChanges\":[{{\"artifactLocation\":{{\"uri\":{uri},\"uriBaseId\":\"%SRCROOT%\"}},\"replacements\":[{}]}}],\"properties\":{{\"safety\":{}}}}}]",
            json_string(&format!("regula fix{}", if safety == "unsafe" { " --unsafe" } else { "" })),
            replacements.join(","),
            json_string(safety)
        )
    });
    let suppressions = shown.suppressed.map_or_default(|reason| {
        let justification = reason.map_or_default(|reason| format!(",\"justification\":{}", json_string(reason)));
        format!(",\"suppressions\":[{{\"kind\":\"inSource\"{justification}}}]")
    });
    format!(
        "{{\"ruleId\":{},{index}\"level\":{},\"message\":{{\"text\":{}}},\"locations\":[{{\"physicalLocation\":{{\"artifactLocation\":{{\"uri\":{uri},\"uriBaseId\":\"%SRCROOT%\"}},\"region\":{{\"startLine\":{line},\"startColumn\":{column},\"endLine\":{end_line},\"endColumn\":{end_column}}}}}}}]{fixes}{suppressions},\"properties\":{{\"fixable\":{}}}}}",
        json_string(&finding.norm),
        json_string(finding.severity.note_as("note")),
        json_string(&finding.message),
        shown.fixable
    )
}

pub(crate) fn json_read_error_line(file: &SourceFile) -> String {
    let (line, column) = file.position(file.error_offset.unwrap_or(0));
    format!(
        "{{\"path\":{},\"line\":{line},\"column\":{column},\"end_line\":{line},\"end_column\":{column},\"severity\":\"error\",\"norm\":null,\"message\":{},\"fixable\":false,\"fatal\":true}}",
        json_string(&file.path),
        json_string(&format!("read with errors: {}", file.errors.join("; ")))
    )
}

pub(crate) fn sarif_read_error_notification(file: &SourceFile) -> String {
    let (line, column) = file.position(file.error_offset.unwrap_or(0));
    format!(
        "{{\"level\":\"error\",\"message\":{{\"text\":{}}},\"locations\":[{{\"physicalLocation\":{{\"artifactLocation\":{{\"uri\":{},\"uriBaseId\":\"%SRCROOT%\"}},\"region\":{{\"startLine\":{line},\"startColumn\":{column}}}}}}}],\"descriptor\":{{\"id\":\"read-error\"}}}}",
        json_string(&format!("read with errors: {}", file.errors.join("; "))),
        json_string(&uri_path(&file.path))
    )
}

pub(crate) fn json_limit_line(hit: &crate::limits::Hit) -> String {
    let (value, unit) = hit.cause.value();
    format!(
        "{{\"path\":{},\"line\":1,\"column\":1,\"end_line\":1,\"end_column\":1,\"severity\":\"error\",\"norm\":{},\"message\":{},\"fixable\":false,\"fatal\":true,\"limit\":\"{}\",\"value\":{value},\"unit\":\"{unit}\"}}",
        json_string(&hit.file),
        json_string(hit.norm),
        json_string(&format!("the norm {} was stopped: {}", hit.norm, hit.message())),
        hit.cause.limit()
    )
}

pub(crate) fn sarif_limit_notification(hit: &crate::limits::Hit) -> String {
    format!(
        "{{\"level\":\"error\",\"message\":{{\"text\":{}}},\"locations\":[{{\"physicalLocation\":{{\"artifactLocation\":{{\"uri\":{},\"uriBaseId\":\"%SRCROOT%\"}},\"region\":{{\"startLine\":1,\"startColumn\":1}}}}}}],\"descriptor\":{{\"id\":\"lua-limit\"}},\"properties\":{{\"norm\":{},\"limit\":\"{}\"}}}}",
        json_string(&format!("the norm {} was stopped: {}", hit.norm, hit.message())),
        json_string(&uri_path(&hit.file)),
        json_string(hit.norm),
        hit.cause.limit()
    )
}

pub(crate) fn sarif_log(rules: &[SarifRule], results: &[String], notifications: &[String]) -> String {
    let rules: Vec<String> = rules
        .iter()
        .map(|rule| {
            let short = rule.description.lines().next().unwrap_or("");
            format!(
                "{{\"id\":{},\"shortDescription\":{{\"text\":{}}},\"fullDescription\":{{\"text\":{}}},\"help\":{{\"text\":{}}}{},\"defaultConfiguration\":{{\"level\":{}}}}}",
                json_string(rule.id),
                json_string(short),
                json_string(rule.description),
                json_string(rule.description),
                rule.help_uri.map_or_else(String::new, |uri| format!(",\"helpUri\":{}", json_string(uri))),
                json_string(rule.severity.note_as("note"))
            )
        })
        .collect();
    let invocations = if notifications.is_empty() {
        String::new()
    } else {
        format!(
            ",\"invocations\":[{{\"executionSuccessful\":true,\"toolExecutionNotifications\":[{}]}}]",
            notifications.join(",")
        )
    };
    format!(
        "{{\"$schema\":\"https://json.schemastore.org/sarif-2.1.0.json\",\"version\":\"2.1.0\",\"runs\":[{{\"tool\":{{\"driver\":{{\"name\":\"regula\",\"semanticVersion\":{},\"rules\":[{}]}}}}{invocations},\"columnKind\":\"unicodeCodePoints\",\"results\":[{}]}}]}}",
        json_string(crate::VERSION),
        rules.join(","),
        results.join(",")
    )
}

fn uri_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => out.push(byte as char),
            byte => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

pub(crate) fn json_value(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => json_string(text),
        toml::Value::Integer(number) => number.to_string(),
        toml::Value::Float(number) if number.is_finite() => number.to_string(),
        toml::Value::Float(number) => json_string(&number.to_string()),
        toml::Value::Boolean(flag) => flag.to_string(),
        toml::Value::Datetime(moment) => json_string(&moment.to_string()),
        toml::Value::Array(items) => json_list(items.iter().map(json_value)),
        toml::Value::Table(table) => {
            let members: Vec<String> =
                table.iter().map(|(key, value)| format!("{}:{}", json_string(key), json_value(value))).collect();
            format!("{{{}}}", members.join(","))
        }
    }
}

fn json_list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

fn json_or_null(text: Option<&str>) -> String {
    text.map_or_else(|| "null".to_string(), json_string)
}

pub(crate) fn explain_json(configured: &crate::engine::Configured) -> String {
    let norm = configured.norm.as_ref();
    let written = match norm.profile() {
        crate::norm::Profile::BuiltIn => format!("built-in/{}", norm.source().name()),
        crate::norm::Profile::Lua => "lua".to_string(),
    };
    let options = crate::engine::option_shapes(norm).into_iter().map(|(key, kind, default)| {
        format!(
            "{{\"key\":{},\"type\":{},\"default\":{}}}",
            json_string(&key),
            json_or_null(kind),
            default.as_ref().map_or_else(|| "null".to_string(), json_value)
        )
    });
    let shown = norm.examples();
    let sources = |sources: &[String]| json_list(sources.iter().map(|source| json_string(source)));
    let fixed = json_list(
        shown
            .fixed
            .iter()
            .map(|(input, output)| format!("{{\"input\":{},\"output\":{}}}", json_string(input), json_string(output))),
    );
    format!(
        "{{\"id\":{},\"description\":{},\"group\":{},\"source\":{},\"default\":{{\"enabled\":{},\"pending\":{},\"severity\":{}}},\"fix\":{},\"options\":{},\"references\":{},\"known_problems\":{},\"examples\":{{\"good\":{},\"bad\":{},\"fixed\":{}}},\"docs\":{}}}",
        json_string(norm.id()),
        json_string(norm.description()),
        json_or_null(norm.group().map(crate::norm::Group::name)),
        json_string(&written),
        crate::engine::on_by_default(norm),
        norm.pending(),
        json_string(norm.default_severity().name()),
        json_string(norm.autocorrect().name()),
        json_list(options),
        json_list(norm.references().iter().map(|reference| json_string(reference))),
        json_list(norm.known_problems().iter().map(|problem| json_string(problem))),
        sources(&shown.valid),
        sources(&shown.invalid),
        fixed,
        json_or_null(configured.url.as_deref())
    )
}

pub(crate) fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    append_json_string(&mut out, text);
    out
}

fn append_json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn json_string_WithQuotesAndControls_EscapesThem() {
        let escaped = json_string("a \"b\"\n\\c\u{1}");

        assert_eq!(escaped, r#""a \"b\"\n\\c\u0001""#);
    }

    #[test]
    fn json_value_WithFloatsJsonCannotHold_WritesThemAsStrings() {
        let values = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.5].map(toml::Value::Float);

        let written: Vec<String> = values.iter().map(json_value).collect();

        assert_eq!(written, [r#""NaN""#, r#""inf""#, r#""-inf""#, "1.5"]);
    }

    #[test]
    fn replacementText_WithUnorderedEdits_PreservesTheAffectedLines() {
        let source = "// unrelated\r\n  let café = 1\r\n\r\n  let b = 2\r\n// unrelated\r\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let first = source.find('1').unwrap();
        let second = source.find('2').unwrap();
        let edits = [
            Edit { start: second, end: second + 1, text: "4".to_string() },
            Edit { start: first, end: first + 1, text: "3".to_string() },
        ];

        assert_eq!(replacement_text(&file, &edits).as_deref(), Some("  let café = 3\r\n\r\n  let b = 4\r\n"));
    }

    #[test]
    fn replacementText_WithADeletionAtALineBoundary_IncludesOnlyLinesAffectedByTheEdit() {
        let source = "// first\n// second\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let end = source.find('\n').unwrap() + 1;
        let delete = |start| Edit { start, end, text: String::new() };

        assert_eq!(replacement_text(&file, &[delete(0)]).as_deref(), Some(""));
        assert_eq!(replacement_text(&file, &[delete(end - 1)]).as_deref(), Some("// first// second\n"));
    }

    #[test]
    fn replacementText_WithAnInsertionAtTheEnd_UsesTheLastLine() {
        for (source, expected) in [("// first\n", "// added"), ("// first", "// first// added"), ("", "// added")] {
            let file = SourceFile::parse("A.swift", source.to_string());
            let end = source.len();
            let insert = Edit { start: end, end, text: "// added".to_string() };

            assert_eq!(replacement_text(&file, &[insert]).as_deref(), Some(expected));
        }
    }

    #[test]
    fn sarif_result_WithQuotesAndANewline_EscapesTheMessage() {
        let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());
        let finding = Finding {
            norm: "no-print".to_string(),
            severity: crate::norm::Severity::Error,
            start: 4,
            end: 5,
            message: "say \"a\"\nnow".to_string(),
            fix: Vec::new(),
            measured: Vec::new(),
            unless: None,
        };

        let result = sarif_result(
            &file,
            &finding,
            &SarifShown { fixable: true, safety: None, rule_index: Some(0), suppressed: None },
        );

        assert!(result.contains(r#""level":"error","message":{"text":"say \"a\"\nnow"}"#), "{result}");
        assert!(result.contains(r#""region":{"startLine":1,"startColumn":5,"endLine":1,"endColumn":6}"#), "{result}");
        assert!(result.contains(r#""properties":{"fixable":true}"#), "{result}");
        assert!(!result.contains("partialFingerprints"), "{result}");
    }

    #[test]
    fn github_line_WithReservedCharacters_EscapesThem() {
        let file = SourceFile::parse("A, b.swift", "let a = 1\n".to_string());
        let finding = Finding {
            norm: "no-print".to_string(),
            severity: crate::norm::Severity::Warning,
            start: 4,
            end: 5,
            message: "100% sure:\nyes".to_string(),
            fix: Vec::new(),
            measured: Vec::new(),
            unless: None,
        };

        let line = github_line(&file, &finding, false, None);

        assert_eq!(
            line,
            "::warning file=A%2C b.swift,line=1,col=5,endLine=1,endColumn=6,title=regula no-print::100%25 sure:%0Ayes"
        );
    }
}
