use super::nodes::{accessed_member, bare, code_slice, generic_shadows, node_range, node_text};
use super::safety::self_member;
use super::strings;
use super::types::{ExpressionType, ungroup};
use super::uttype_info_plist::{decode_static_swift_string, unescape_swift_segment, unindent_multiline};
use crate::module::Query;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter};
use crate::resources::ResourceCache;
use crate::syntax::{NodeKind, SourceFile};
use std::collections::HashMap;

/// CLDR cardinal plural languages whose rule has only `other` (no singular/plural distinction).
const NO_PLURAL_DISTINCTION_LANGS: &[&str] = &[
    "bm", "bo", "dz", "hak", "id", "ig", "ii", "ja", "jbo", "jv", "kde", "kea", "km", "ko", "lkt", "lo", "ms", "my",
    "nan", "nqo", "osa", "sah", "ses", "sg", "su", "th", "to", "vi", "wo", "wuu", "yo", "yue", "zh",
];

pub(super) struct XcstringsLocalization;

impl Norm for XcstringsLocalization {
    norm_meta! {
        id: "xcstrings-localization",
        group: Lint,
        description: "Validate `String(localized:)` keys, `defaultValue` strings, and plural variations against `.xcstrings` String Catalogs (option: catalog)",
        references: &["https://developer.apple.com/documentation/xcode/localizing-and-varying-text-with-a-string-catalog"],
        source: Community,
        options: &[OptionSpec::string_or_strings("catalog", &[])],
    }

    fn pending(&self) -> bool {
        true
    }

    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let configured_catalogs = options.string_or_strings("catalog", &[]);
        let Some(resources) = reporter.resources else {
            return Ok(());
        };
        if !has_localized_label(&file.text) {
            return Ok(());
        }

        let mut loaded: Option<PreparedRef<'_>> = None;
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(root) = string_call_root(file, call) else { continue };
            let Some(args) = parse_localized_call_args(file, call) else { continue };
            let catalogs = match loaded.as_ref() {
                Some(catalogs) => catalogs,
                None => match load_catalogs(resources, reporter.prepared, &configured_catalogs)? {
                    Some(catalogs) => loaded.insert(catalogs),
                    None => return Ok(()),
                },
            };
            let selected = catalogs.catalogs_for(&file.path, &args.table);
            if selected.is_empty() {
                continue;
            }

            let Some(key_lit) = parse_swift_string_literal(file, args.localized_expr) else { continue };
            let default_lit = args.default_value_expr.and_then(|expr| parse_swift_string_literal(file, expr));

            let key = if args.default_value_expr.is_some() {
                // In `String(localized:defaultValue:)`, the key is a StaticString.
                if key_lit.has_interpolations {
                    continue;
                }
                key_lit.render_exact()
            } else if !key_lit.has_interpolations {
                key_lit.render_exact()
            } else if !key_lit.has_static_text {
                // Pure interpolation such as `String(localized: "\(dynamicKey)")` is dynamic.
                continue;
            } else {
                // Mixed literal + interpolation without defaultValue: expand if all specifiers are known.
                match key_lit.render_exact() {
                    Some(expanded) => Some(expanded),
                    None => continue,
                }
            };
            let Some(key) = key else { continue };
            let (start, end) = node_range(file, call);
            if key.is_empty() {
                // Report directly at empty-key call sites (and note when a catalog also contains `""`).
                let message = if let Some(with_empty) = selected.iter().find(|catalog| catalog.strings.contains_key(""))
                {
                    format!(
                        "Localization key must not be empty; `{}` also contains an empty `\"\"` entry.",
                        with_empty.path
                    )
                } else {
                    "Localization key must not be empty; pass a non-empty key for String Catalog lookup.".to_string()
                };
                reporter.report(start, end, message);
                reporter.unless(Query::Global(root.to_string()));
                continue;
            }

            let matched = find_entry(&selected, &key, key_lit.has_interpolations);

            let Some((catalog, entry)) = matched else {
                reporter.report(
                    start,
                    end,
                    format!("Localization key `{key}` is not registered in `{}`.", selected[0].path),
                );
                reporter.unless(Query::Global(root.to_string()));
                continue;
            };

            // (1) defaultValue mismatch against sourceLanguage stringUnit / plural.other
            if let Some(dv) = &default_lit {
                let expected = match &entry.source_default {
                    Some(SourceDefault::Plain(value)) | Some(SourceDefault::PluralOther(value)) => Some(value.as_str()),
                    Some(SourceDefault::Substituted) | None => None,
                };
                if let Some(expected) = expected
                    && !format_matches(dv, expected)
                {
                    reporter.report(
                        start,
                        end,
                        format!(
                            "`defaultValue` `{}` for `{key}` does not match `{}` value `{expected}` in `{}`.",
                            dv.render_display(),
                            catalog.source_language,
                            catalog.path
                        ),
                    );
                    reporter.unless(Query::Global(root.to_string()));
                }
            }

            // (2) Missing plural variations for plural-distinguishing languages
            let target_lit = default_lit.as_ref().unwrap_or(&key_lit);
            let formats_integer =
                target_lit.has_integer_format || (target_lit.has_interpolations && entry.catalog_has_integer_specifier);
            if formats_integer && !entry.missing_plural_langs.is_empty() {
                reporter.report(
                    start,
                    end,
                    format!(
                        "Localization key `{key}` formats an integer but lacks `variations.plural` for: {}.",
                        entry.missing_plural_langs.join(", ")
                    ),
                );
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        Ok(())
    }

    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nlet title = String(localized: \"welcome_title\")",
                "import Foundation\nfunc label(_ count: Int) -> String {\n  String(localized: \"item_count\", defaultValue: \"\\(count) items\")\n}",
                "struct String {\n  init(localized: Swift.String) {}\n}\nlet _ = String(localized: \"local_only\")",
            ]),
            ..Examples::default()
        }
    }
}

fn has_localized_label(text: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = "localized";
    let mut offset = 0;
    while let Some(found) = text[offset..].find(needle) {
        let start = offset + found;
        let end = start + needle.len();
        offset = end;
        if start > 0 {
            let prev = bytes[start - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' {
                continue;
            }
        }
        let mut next = end;
        if bytes.get(next) == Some(&b'`') {
            next += 1;
        }
        if bytes.get(next).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
            continue;
        }
        while bytes.get(next).is_some_and(|b| b.is_ascii_whitespace() || *b == 0x0b) {
            next += 1;
        }
        if bytes.get(next).is_some_and(|b| *b == b':' || *b == b'/' || !b.is_ascii()) {
            return true;
        }
    }
    false
}

enum SourceDefault {
    Plain(String),
    PluralOther(String),
    Substituted,
}

struct CatalogEntry {
    source_default: Option<SourceDefault>,
    missing_plural_langs: Vec<String>,
    catalog_has_integer_specifier: bool,
}

struct Catalog {
    path: String,
    dir: String,
    table: String,
    source_language: String,
    strings: HashMap<String, CatalogEntry>,
}

struct PreparedCatalogs {
    explicit: bool,
    catalogs: Vec<Catalog>,
}

impl PreparedCatalogs {
    fn catalogs_for(&self, file_path: &str, table: &str) -> Vec<&Catalog> {
        let matching: Vec<&Catalog> = if self.explicit {
            self.catalogs.iter().collect()
        } else {
            self.catalogs.iter().filter(|catalog| catalog.table == table).collect()
        };
        if self.explicit || matching.len() <= 1 {
            return matching;
        }
        let mut best_len = 0usize;
        let mut best = Vec::new();
        for catalog in &matching {
            if !catalog.dir.is_empty() && is_under_dir(file_path, &catalog.dir) {
                if catalog.dir.len() > best_len {
                    best_len = catalog.dir.len();
                    best.clear();
                    best.push(*catalog);
                } else if catalog.dir.len() == best_len {
                    best.push(*catalog);
                }
            }
        }
        if !best.is_empty() { best } else { matching }
    }
}

#[expect(clippy::disallowed_methods, reason = "matches a project-relative directory prefix using `/` path separators")]
fn is_under_dir(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))
}

enum PreparedRef<'a> {
    Borrowed(&'a PreparedCatalogs),
    Owned(PreparedCatalogs),
}

impl std::ops::Deref for PreparedRef<'_> {
    type Target = PreparedCatalogs;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(c) => c,
            Self::Owned(c) => c,
        }
    }
}

fn load_catalogs<'a>(
    resources: &ResourceCache,
    prepared: Option<&'a crate::norm::Prepared>,
    configured: &[&str],
) -> Result<Option<PreparedRef<'a>>, String> {
    if let Some(cell) = prepared {
        if let Some(cached) = cell.0.get().and_then(|any| any.downcast_ref::<Option<PreparedCatalogs>>()) {
            return Ok(cached.as_ref().map(PreparedRef::Borrowed));
        }
        let built = build_catalogs(resources, configured)?;
        let stored = cell.0.get_or_init(|| Box::new(built));
        if let Some(cached) = stored.downcast_ref::<Option<PreparedCatalogs>>() {
            return Ok(cached.as_ref().map(PreparedRef::Borrowed));
        }
    }
    Ok(build_catalogs(resources, configured)?.map(PreparedRef::Owned))
}

fn build_catalogs(resources: &ResourceCache, configured: &[&str]) -> Result<Option<PreparedCatalogs>, String> {
    let explicit = !configured.is_empty();
    let mut catalogs = Vec::new();

    if explicit {
        for &path in configured {
            if let Some(json) = resources.read_json(path)?
                && let Some(catalog) = parse_catalog(path, &json)
            {
                catalogs.push(catalog);
            }
        }
    } else {
        for path in resources.discovered_xcstrings() {
            if let Ok(Some(json)) = resources.read_json(path)
                && let Some(catalog) = parse_catalog(path, &json)
            {
                catalogs.push(catalog);
            }
        }
    }

    if catalogs.is_empty() {
        return Ok(None);
    }
    Ok(Some(PreparedCatalogs { explicit, catalogs }))
}

#[expect(clippy::disallowed_methods, reason = "extracts the table stem from Xcode's `<Table>.xcstrings` filename")]
fn table_stem(path: &str) -> String {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    file_name.strip_suffix(".xcstrings").unwrap_or(file_name).to_string()
}

fn parse_catalog(path: &str, json: &serde_json::Value) -> Option<Catalog> {
    let root = json.as_object()?;
    let source_language = root.get("sourceLanguage").and_then(serde_json::Value::as_str).unwrap_or("en").to_string();
    let mut strings = HashMap::new();
    if let Some(map) = root.get("strings").and_then(serde_json::Value::as_object) {
        for (key, value) in map {
            let entry = parse_catalog_entry(value, &source_language);
            strings.insert(key.clone(), entry);
        }
    }
    let dir = path.rsplit_once('/').map_or_else(String::new, |(d, _)| d.to_string());
    Some(Catalog { path: path.to_string(), dir, table: table_stem(path), source_language, strings })
}

fn parse_catalog_entry(value: &serde_json::Value, source_language: &str) -> CatalogEntry {
    let mut source_default = None;
    let mut missing_plural_langs = Vec::new();
    let mut catalog_has_integer_specifier = false;

    if let Some(locs) = value.get("localizations").and_then(serde_json::Value::as_object) {
        for (lang, loc) in locs {
            if lang == source_language {
                source_default = extract_source_default(loc);
            }
            if localization_has_integer_specifier(loc) {
                catalog_has_integer_specifier = true;
            }
            if language_uses_plural(lang) && !localization_has_plural(loc) && localization_has_string_unit(loc) {
                missing_plural_langs.push(lang.clone());
            }
        }
    }
    missing_plural_langs.sort();
    CatalogEntry { source_default, missing_plural_langs, catalog_has_integer_specifier }
}

fn extract_source_default(loc: &serde_json::Value) -> Option<SourceDefault> {
    if loc.get("substitutions").and_then(serde_json::Value::as_object).is_some_and(|s| !s.is_empty()) {
        return Some(SourceDefault::Substituted);
    }
    if let Some(value) = loc.get("stringUnit").and_then(|u| u.get("value")).and_then(serde_json::Value::as_str) {
        return Some(SourceDefault::Plain(value.to_string()));
    }
    if let Some(plural) = loc.get("variations").and_then(|v| v.get("plural")).and_then(serde_json::Value::as_object)
        && let Some(value) = plural
            .get("other")
            .and_then(|o| o.get("stringUnit"))
            .and_then(|u| u.get("value"))
            .and_then(serde_json::Value::as_str)
    {
        return Some(SourceDefault::PluralOther(value.to_string()));
    }
    None
}

fn localization_has_plural(loc: &serde_json::Value) -> bool {
    if let Some(variations) = loc.get("variations").and_then(serde_json::Value::as_object) {
        if variations.get("plural").and_then(serde_json::Value::as_object).is_some_and(|p| !p.is_empty()) {
            return true;
        }
        if let Some(devices) = variations.get("device").and_then(serde_json::Value::as_object)
            && !devices.is_empty()
            && devices.values().all(localization_has_plural)
        {
            return true;
        }
    }
    if let Some(subs) = loc.get("substitutions").and_then(serde_json::Value::as_object)
        && subs.values().any(localization_has_plural)
    {
        return true;
    }
    false
}

fn localization_has_string_unit(loc: &serde_json::Value) -> bool {
    if loc.get("stringUnit").is_some() {
        return true;
    }
    if let Some(devices) = loc.get("variations").and_then(|v| v.get("device")).and_then(serde_json::Value::as_object) {
        return devices.values().any(localization_has_string_unit);
    }
    false
}

fn localization_has_integer_specifier(loc: &serde_json::Value) -> bool {
    if let Some(value) = loc.get("stringUnit").and_then(|u| u.get("value")).and_then(serde_json::Value::as_str)
        && text_has_integer_specifier(value)
    {
        return true;
    }
    if let Some(plural) = loc.get("variations").and_then(|v| v.get("plural")).and_then(serde_json::Value::as_object) {
        for variant in plural.values() {
            if let Some(value) =
                variant.get("stringUnit").and_then(|u| u.get("value")).and_then(serde_json::Value::as_str)
                && text_has_integer_specifier(value)
            {
                return true;
            }
        }
    }
    false
}

fn language_uses_plural(lang: &str) -> bool {
    let primary = lang.split(['-', '_']).next().unwrap_or(lang).to_ascii_lowercase();
    !NO_PLURAL_DISTINCTION_LANGS.contains(&primary.as_str())
}

fn find_entry<'a>(catalogs: &[&'a Catalog], key: &str, interpolated: bool) -> Option<(&'a Catalog, &'a CatalogEntry)> {
    for &catalog in catalogs {
        if let Some(entry) = catalog.strings.get(key) {
            return Some((catalog, entry));
        }
    }
    if interpolated {
        for &catalog in catalogs {
            for (candidate, entry) in &catalog.strings {
                if strip_positional_indices(candidate) == key {
                    return Some((catalog, entry));
                }
            }
        }
    }
    None
}

struct LocalizedCallArgs {
    localized_expr: usize,
    default_value_expr: Option<usize>,
    table: String,
}

fn parse_localized_call_args(file: &SourceFile, call: usize) -> Option<LocalizedCallArgs> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    let mut localized_expr = None;
    let mut default_value_expr = None;
    let mut table = "Localizable".to_string();

    for (idx, arg) in syntax.children(list).into_iter().enumerate() {
        if syntax.kind(arg) != NodeKind::LabeledExpr {
            continue;
        }
        let tokens = code_slice(file, arg);
        let [label, colon, ..] = tokens else { continue };
        if file.code_text(*colon) != ":" {
            continue;
        }
        let label_name = bare(file.code_text(*label));
        let value = ungroup(file, syntax.children(arg).last()?);
        match label_name {
            "localized" if idx == 0 => {
                if syntax.kind(value) != NodeKind::StringLiteralExpr {
                    return None;
                }
                localized_expr = Some(value);
            }
            "defaultValue" => {
                if syntax.kind(value) == NodeKind::StringLiteralExpr {
                    default_value_expr = Some(value);
                }
            }
            "table" => {
                if syntax.kind(value) == NodeKind::NilLiteralExpr {
                    // `table: nil` uses the default Localizable table.
                } else if syntax.kind(value) == NodeKind::StringLiteralExpr
                    && !syntax
                        .children(value)
                        .into_iter()
                        .any(|child| syntax.kind(child) == NodeKind::StringInterpolation)
                    && let Some(decoded) = decode_static_swift_string(node_text(file, value))
                {
                    if !decoded.is_empty() {
                        table = decoded;
                    }
                } else {
                    // Dynamic table expression; skip to avoid false positives.
                    return None;
                }
            }
            _ => {}
        }
    }

    Some(LocalizedCallArgs { localized_expr: localized_expr?, default_value_expr, table })
}

fn string_call_root(file: &SourceFile, call: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let at = node_range(file, callee).0;
    let root = if syntax.kind(callee) == NodeKind::MemberAccessExpr && syntax.children(callee).is_empty() {
        implicit_member_string(file, call, callee, at)?
    } else {
        let tokens = code_slice(file, callee);
        let texts: Vec<&str> = tokens.iter().map(|&t| bare(file.code_text(t))).collect();
        let trimmed = match texts.as_slice() {
            [head @ .., ".", "init"] => head,
            all => all,
        };
        match trimmed {
            ["String"] => "String",
            ["Swift", ".", "String"] => "Swift",
            _ => return None,
        }
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some(root)
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells optional types with trailing `?`/`!` and module qualification with `Swift.`"
)]
fn implicit_member_string(file: &SourceFile, call: usize, callee: usize, at: usize) -> Option<&'static str> {
    if code_slice(file, callee).iter().map(|&t| file.code_text(t)).collect::<Vec<_>>() != [".", "init"] {
        return None;
    }
    let syntax = &file.syntax;
    let mut node = call;
    while let Some(parent) = syntax.parent(node) {
        if syntax.kind(parent) == NodeKind::TupleExpr && syntax.children(parent).len() == 1 {
            node = parent;
        } else {
            break;
        }
    }
    let init = syntax.parent(node).filter(|&p| syntax.kind(p) == NodeKind::InitializerClause)?;
    let binding = syntax.parent(init).filter(|&p| syntax.kind(p) == NodeKind::PatternBinding)?;
    let annotation = syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::TypeAnnotation)?;
    let mut written = node_text(file, annotation).trim();
    written = written.strip_prefix(':').unwrap_or(written).trim();
    while let Some(rest) = written.strip_suffix('?').or_else(|| written.strip_suffix('!')) {
        written = rest.trim();
    }
    let root = match written {
        "String" => "String",
        "Swift.String" => "Swift",
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some(root)
}

#[derive(Debug, Clone)]
enum LiteralPart {
    Text(String),
    Specifier { spec: String, is_integer: bool },
    UnknownInterp,
}

struct ParsedLiteral {
    parts: Vec<LiteralPart>,
    has_interpolations: bool,
    has_static_text: bool,
    has_integer_format: bool,
}

impl ParsedLiteral {
    fn render_exact(&self) -> Option<String> {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                LiteralPart::Text(text) => out.push_str(text),
                LiteralPart::Specifier { spec, .. } => out.push_str(spec),
                LiteralPart::UnknownInterp => return None,
            }
        }
        Some(out)
    }

    fn render_display(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                LiteralPart::Text(text) => out.push_str(text),
                LiteralPart::Specifier { spec, .. } => out.push_str(spec),
                LiteralPart::UnknownInterp => out.push_str("%…"),
            }
        }
        out
    }
}

fn parse_swift_string_literal(file: &SourceFile, node: usize) -> Option<ParsedLiteral> {
    let syntax = &file.syntax;
    let (lit_start, lit_end) = node_range(file, node);
    let raw = &file.text[lit_start..lit_end];
    let pounds = raw.bytes().take_while(|&b| b == b'#').count();
    let trimmed = raw.get(pounds..raw.len().checked_sub(pounds)?)?;
    let is_multiline = trimmed.len() >= 6
        && trimmed.as_bytes()[..3] == *b"\"\"\""
        && trimmed.as_bytes()[trimmed.len() - 3..] == *b"\"\"\"";
    let (content_start, content_end) = if is_multiline {
        (lit_start + pounds + 3, lit_end - pounds - 3)
    } else if trimmed.len() >= 2 && trimmed.as_bytes()[0] == b'"' && trimmed.as_bytes()[trimmed.len() - 1] == b'"' {
        (lit_start + pounds + 1, lit_end - pounds - 1)
    } else {
        return None;
    };

    let interps: Vec<usize> = syntax
        .children(node)
        .into_iter()
        .filter(|&child| syntax.kind(child) == NodeKind::StringInterpolation)
        .collect();
    let has_interpolations = !interps.is_empty();

    if !has_interpolations {
        let inner = &file.text[content_start..content_end];
        let body = if is_multiline {
            match unindent_multiline(inner) {
                Some(body) => body,
                None => {
                    // An empty multiline literal such as `"""\n  """` has only the opening newline
                    // followed by the closing delimiter's horizontal whitespace.
                    let bytes = inner.as_bytes();
                    let after_open = if bytes.first() == Some(&b'\n') {
                        &inner[1..]
                    } else if bytes.len() >= 2 && bytes[0] == b'\r' && bytes[1] == b'\n' {
                        &inner[2..]
                    } else {
                        return None;
                    };
                    if after_open.bytes().all(|b| matches!(b, b' ' | b'\t')) {
                        String::new()
                    } else {
                        return None;
                    }
                }
            }
        } else {
            inner.to_string()
        };
        let decoded = unescape_swift_segment(&body, pounds)?;
        let has_static_text = !decoded.is_empty();
        let has_integer_format = text_has_integer_specifier(&decoded);
        return Some(ParsedLiteral {
            parts: vec![LiteralPart::Text(decoded)],
            has_interpolations: false,
            has_static_text,
            has_integer_format,
        });
    }

    let mut parts = Vec::new();
    let mut has_static_text = false;
    let mut has_integer_format = false;
    let mut cursor = content_start;

    for interp in interps {
        let (interp_start, interp_end) = node_range(file, interp);
        if interp_start < cursor || interp_end > content_end {
            return None;
        }
        if interp_start > cursor {
            let seg = unescape_swift_segment(&file.text[cursor..interp_start], pounds)?;
            if !seg.is_empty() {
                has_static_text = true;
                if text_has_integer_specifier(&seg) {
                    has_integer_format = true;
                }
                // Foundation's `String.LocalizationValue` escapes literal `%` to `%%` when interpolations exist.
                parts.push(LiteralPart::Text(seg.replace('%', "%%")));
            }
        }
        let part = classify_interpolation(file, interp);
        if let LiteralPart::Specifier { is_integer: true, .. } = &part {
            has_integer_format = true;
        }
        parts.push(part);
        cursor = interp_end;
    }

    if cursor < content_end {
        let seg = unescape_swift_segment(&file.text[cursor..content_end], pounds)?;
        if !seg.is_empty() {
            has_static_text = true;
            if text_has_integer_specifier(&seg) {
                has_integer_format = true;
            }
            parts.push(LiteralPart::Text(seg.replace('%', "%%")));
        }
    }

    Some(ParsedLiteral { parts, has_interpolations, has_static_text, has_integer_format })
}

fn classify_interpolation(file: &SourceFile, interp: usize) -> LiteralPart {
    let syntax = &file.syntax;
    let Some(list) = syntax.children(interp).into_iter().find(|&c| syntax.kind(c) == NodeKind::ArgumentList) else {
        return LiteralPart::UnknownInterp;
    };
    let args: Vec<usize> =
        syntax.children(list).into_iter().filter(|&c| syntax.kind(c) == NodeKind::LabeledExpr).collect();
    let Some(&first_arg) = args.first() else {
        return LiteralPart::UnknownInterp;
    };

    // Check secondary labeled arguments (`specifier:`, `format:`)
    // Note: `file.code` stores the enclosing string literal as one token, so extract labels
    // from the source slice between the `LabeledExpr` start and its value child start.
    for &extra in &args[1..] {
        let Some(value) = syntax.children(extra).last() else { continue };
        let (extra_start, _) = node_range(file, extra);
        let (value_start, _) = node_range(file, value);
        if value_start <= extra_start {
            continue;
        }
        let prefix = file.text[extra_start..value_start].trim();
        let Some(label_raw) =
            prefix.as_bytes().last().filter(|&&b| b == b':').map(|_| prefix[..prefix.len() - 1].trim())
        else {
            continue;
        };
        match bare(label_raw) {
            "specifier" => {
                let value = ungroup(file, value);
                if syntax.kind(value) == NodeKind::StringLiteralExpr
                    && let Some(spec) = decode_static_swift_string(node_text(file, value))
                {
                    let is_integer = text_has_integer_specifier(&spec);
                    return LiteralPart::Specifier { spec, is_integer };
                }
                return LiteralPart::UnknownInterp;
            }
            "format" => {
                return LiteralPart::Specifier { spec: "%@".to_string(), is_integer: false };
            }
            _ => {}
        }
    }

    let Some(expr) = syntax.children(first_arg).last().map(|v| ungroup(file, v)) else {
        return LiteralPart::UnknownInterp;
    };
    match resolve_interpolation_specifier(file, expr) {
        Some((spec, is_integer)) => LiteralPart::Specifier { spec: spec.to_string(), is_integer },
        None => LiteralPart::UnknownInterp,
    }
}

fn specifier_for_type_name(name: &str) -> Option<(&'static str, bool)> {
    match name {
        "Int" | "Swift.Int" | "Int64" | "Swift.Int64" => Some(("%lld", true)),
        "Int32" | "Swift.Int32" | "Int16" | "Swift.Int16" | "Int8" | "Swift.Int8" => Some(("%d", true)),
        "UInt" | "Swift.UInt" | "UInt64" | "Swift.UInt64" => Some(("%llu", true)),
        "UInt32" | "Swift.UInt32" | "UInt16" | "Swift.UInt16" | "UInt8" | "Swift.UInt8" => Some(("%u", true)),
        "Double" | "Swift.Double" => Some(("%lf", false)),
        "Float" | "Swift.Float" => Some(("%f", false)),
        "String" | "Swift.String" | "Substring" | "Swift.Substring" | "StaticString" | "Swift.StaticString" => {
            Some(("%@", false))
        }
        _ => None,
    }
}

fn resolve_interpolation_specifier(file: &SourceFile, expr: usize) -> Option<(&'static str, bool)> {
    let expr = ungroup(file, expr);
    if let Some(ty) = file.types().expression_type(expr) {
        let name = match ty {
            ExpressionType::Named(name) => Some(name),
            ExpressionType::Literal(lit) => Some(lit.name()),
            _ => None,
        };
        if let Some(name) = name
            && let Some(spec) = specifier_for_type_name(name)
        {
            return Some(spec);
        }
    }
    let syntax = &file.syntax;
    match syntax.kind(expr) {
        NodeKind::IntegerLiteralExpr => Some(("%lld", true)),
        NodeKind::FloatLiteralExpr => Some(("%lf", false)),
        NodeKind::StringLiteralExpr => Some(("%@", false)),
        NodeKind::MemberAccessExpr => {
            let member = accessed_member(file, expr)
                .or_else(|| node_text(file, expr).rsplit_once('.').map(|(_, m)| bare(m.trim())))?;
            if member == "count" {
                return Some(("%lld", true));
            }
            if let Some(base) = syntax.children(expr).first().map(|b| ungroup(file, b))
                && syntax.kind(base) == NodeKind::DeclReferenceExpr
                && node_text(file, base).trim() == "self"
            {
                let declared = self_member(file, node_range(file, base).0, member)?;
                let nominal = file.types().declared_nominal(declared, member)?;
                return specifier_for_type_name(nominal);
            }
            None
        }
        NodeKind::FunctionCallExpr => {
            let callee = syntax.children(expr).first()?;
            specifier_for_type_name(node_text(file, callee).trim())
        }
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, expr).trim());
            let at = node_range(file, expr).0;
            let param = file.bindings().parameter_of(name, at)?;
            let written = parameter_written_type(file, param)?;
            specifier_for_type_name(written)
        }
        _ => None,
    }
}

fn parameter_written_type(file: &SourceFile, parameter: usize) -> Option<&str> {
    let (start, end) = node_range(file, parameter);
    let first = file.code.partition_point(|&token| file.code_token(token).start() < start);
    let mut tokens = file.code[first..].iter().copied().take_while(|&token| file.code_token(token).end() <= end);
    tokens.by_ref().find(|&token| file.code_text(token) == ":")?;
    let mut depth = 0usize;
    let mut from = None;
    let mut to = None;
    for token in tokens {
        match file.code_text(token) {
            "(" | "[" | "<" => depth += 1,
            ")" | "]" | ">" => depth = depth.saturating_sub(1),
            "=" if depth == 0 => break,
            _ => {}
        }
        from.get_or_insert(file.code_token(token).start());
        to = Some(file.code_token(token).end());
    }
    Some(file.text[from?..to?].trim())
}

#[derive(Debug, PartialEq, Eq)]
enum CatalogToken {
    Text(String),
    Format { position: Option<usize>, normalized: String },
}

/// Parses a printf / Apple format string into literal text runs and format specifiers.
fn tokenize_format(text: &str) -> Vec<CatalogToken> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut lit = String::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'%' {
            let ch = text[i..].chars().next().unwrap_or(' ');
            lit.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if bytes.get(i + 1) == Some(&b'%') {
            lit.push_str("%%");
            i += 2;
            continue;
        }
        if let Some((end, position, normalized)) = parse_printf_specifier(text, i) {
            if !lit.is_empty() {
                tokens.push(CatalogToken::Text(std::mem::take(&mut lit)));
            }
            tokens.push(CatalogToken::Format { position, normalized });
            i = end;
        } else {
            lit.push('%');
            i += 1;
        }
    }
    if !lit.is_empty() {
        tokens.push(CatalogToken::Text(lit));
    }
    tokens
}

fn parse_printf_specifier(text: &str, start: usize) -> Option<(usize, Option<usize>, String)> {
    let bytes = text.as_bytes();
    let mut i = start + 1;
    if i >= bytes.len() {
        return None;
    }
    // Optional positional index `N$`
    let mut position = None;
    let pos_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > pos_start && bytes.get(i) == Some(&b'$') {
        position = text[pos_start..i].parse::<usize>().ok();
        i += 1;
    } else {
        i = pos_start;
    }

    let body_start = i;
    // Flags
    while i < bytes.len() && matches!(bytes[i], b'-' | b'+' | b' ' | b'#' | b'0' | b'\'') {
        i += 1;
    }
    // Width
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    // Precision
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    // Length modifier
    match bytes.get(i..i + 2) {
        Some(b"hh" | b"ll") => i += 2,
        _ if bytes.get(i).is_some_and(|b| matches!(b, b'h' | b'l' | b'j' | b'z' | b't' | b'q' | b'L')) => i += 1,
        _ => {}
    }
    // Conversion character (Apple printf + `@` for NSObject/String)
    let conv = *bytes.get(i)?;
    if !matches!(
        conv,
        b'@' | b'd'
            | b'i'
            | b'u'
            | b'o'
            | b'x'
            | b'X'
            | b'f'
            | b'F'
            | b'e'
            | b'E'
            | b'g'
            | b'G'
            | b'a'
            | b'A'
            | b'c'
            | b'C'
            | b's'
            | b'S'
            | b'p'
    ) {
        return None;
    }
    i += 1;
    let normalized = format!("%{}", &text[body_start..i]);
    Some((i, position, normalized))
}

fn specifier_is_decimal_integer(spec: &str) -> bool {
    matches!(spec.as_bytes().last(), Some(b'd' | b'i' | b'u'))
}

fn text_has_integer_specifier(text: &str) -> bool {
    tokenize_format(text)
        .into_iter()
        .any(|tok| matches!(tok, CatalogToken::Format { normalized, .. } if specifier_is_decimal_integer(&normalized)))
}

fn strip_positional_indices(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for token in tokenize_format(text) {
        match token {
            CatalogToken::Text(t) => out.push_str(&t),
            CatalogToken::Format { normalized, .. } => out.push_str(&normalized),
        }
    }
    out
}

fn format_matches(dv: &ParsedLiteral, expected: &str) -> bool {
    if let Some(exact) = dv.render_exact() {
        if exact == expected {
            return true;
        }
        if !dv.has_interpolations {
            return false;
        }
    }

    // Compare structurally against the catalog format string, allowing positional indices (`%1$@`, `%2$lld`)
    // and matching `UnknownInterp` against any single format specifier.
    let expected_tokens = tokenize_format(expected);

    // Flatten dv's literal parts into an equivalent sequence of literal text runs and argument slots.
    let mut dv_tokens: Vec<CatalogToken> = Vec::new();
    let mut arg_specs: Vec<Option<&str>> = Vec::new();
    for part in &dv.parts {
        match part {
            LiteralPart::Text(text) => {
                if let Some(CatalogToken::Text(prev)) = dv_tokens.last_mut() {
                    prev.push_str(text);
                } else if !text.is_empty() {
                    dv_tokens.push(CatalogToken::Text(text.clone()));
                }
            }
            LiteralPart::Specifier { spec, .. } => {
                arg_specs.push(Some(spec.as_str()));
                dv_tokens.push(CatalogToken::Format { position: Some(arg_specs.len()), normalized: spec.clone() });
            }
            LiteralPart::UnknownInterp => {
                arg_specs.push(None);
                dv_tokens.push(CatalogToken::Format { position: Some(arg_specs.len()), normalized: String::new() });
            }
        }
    }

    if dv_tokens.len() != expected_tokens.len() {
        return false;
    }

    let mut seq = 0usize;
    for (dv_tok, exp_tok) in dv_tokens.iter().zip(&expected_tokens) {
        match (dv_tok, exp_tok) {
            (CatalogToken::Text(a), CatalogToken::Text(b)) => {
                if a != b {
                    return false;
                }
            }
            (CatalogToken::Format { normalized: dv_spec, .. }, CatalogToken::Format { position, normalized }) => {
                seq += 1;
                let wanted = match position {
                    Some(pos) if *pos >= 1 && *pos <= arg_specs.len() => arg_specs[*pos - 1],
                    Some(_) => return false,
                    None => {
                        if dv_spec.is_empty() {
                            None
                        } else {
                            Some(dv_spec.as_str())
                        }
                    }
                };
                if let Some(wanted) = wanted
                    && wanted != normalized
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    let _ = seq;
    true
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests assert on diagnostic messages")]
mod tests {
    use super::*;
    use crate::norm::{Prepared, Severity};
    use std::path::PathBuf;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("regula-xcstrings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn xcstringsLocalization_EmptyRawAndMultilineKeys_Reports() {
        let root = temp_root("empty-raw-multiline");
        std::fs::write(
            root.join("Localizable.xcstrings"),
            r#"{"sourceLanguage":"en","version":"1.0","strings":{"ok":{"localizations":{"en":{"stringUnit":{"state":"translated","value":"OK"}}}}}}"#,
        )
        .unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let source = "import Foundation\nlet a = String(localized: #\"\"#)\nlet b = String(localized: \"\"\"\n  \"\"\")\nlet c = String(localized: \"ok\")\n";
        let file = SourceFile::parse("Sources/App.swift", source.to_string());
        let mut reporter = Reporter::new(XcstringsLocalization.id(), Severity::Warning);
        reporter.resources = Some(&resources);
        reporter.prepared = Some(&prepared);

        XcstringsLocalization.check(&file, &Options::default(), &mut reporter).unwrap();

        let messages: Vec<String> = reporter.findings.into_iter().map(|f| f.message).collect();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(messages.iter().all(|m| m.contains("must not be empty")), "{messages:?}");
        let _ = std::fs::remove_dir_all(root);
    }
}
