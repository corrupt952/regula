use super::nodes::{bare, code_slice, generic_shadows, node_range, node_text};
use super::strings;
use super::types::ungroup;
use crate::module::Query;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter};
use crate::resources::ResourceCache;
use crate::syntax::{NodeKind, SourceFile};
use std::collections::HashSet;

pub(super) struct UttypeExportedDeclaration;

impl Norm for UttypeExportedDeclaration {
    norm_meta! {
        id: "uttype-exported-declaration",
        group: Safety,
        description: "Declare every `UTType(exportedAs:)` identifier under `UTExportedTypeDeclarations` in Info.plist (option: info_plist)",
        references: &["https://developer.apple.com/documentation/uniformtypeidentifiers/uttype/init(exportedas:conformingto:)"],
        source: Community,
        options: &[OptionSpec::string_or_strings("info_plist", &[])],
    }

    fn pending(&self) -> bool {
        true
    }

    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let configured_plists = options.string_or_strings("info_plist", &[]);
        let Some(resources) = reporter.resources else {
            return Ok(());
        };
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("exportedAs") {
            return Ok(());
        }
        let Some(loaded) = load_plists(resources, reporter.prepared, &configured_plists)? else {
            return Ok(());
        };
        let declared = loaded.declared_for(&file.path);

        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(root) = uttype_call_root(file, call) else { continue };
            let Some(identifier) = exported_as_literal(file, call) else { continue };
            if declared.contains(&identifier) {
                continue;
            }
            let (start, end) = node_range(file, call);
            reporter.report(
                start,
                end,
                format!(
                    "Exported UTType `{identifier}` is not declared under `UTExportedTypeDeclarations` in Info.plist."
                ),
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        Ok(())
    }

    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import UniformTypeIdentifiers\nlet imported = UTType(importedAs: \"com.example.foreign\")",
                "import UniformTypeIdentifiers\nfunc make(_ id: String) -> UTType {\n  UTType(exportedAs: id)\n}",
                "struct UTType {\n  init(exportedAs: String) {}\n}\nlet _ = UTType(exportedAs: \"com.example.local\")",
            ]),
            ..Examples::default()
        }
    }
}

struct LoadedPlist {
    dir: String,
    declared: HashSet<String>,
}

struct PreparedPlists {
    explicit: bool,
    plists: Vec<LoadedPlist>,
    all_declared: HashSet<String>,
}

impl PreparedPlists {
    fn declared_for(&self, file_path: &str) -> &HashSet<String> {
        if self.explicit || self.plists.len() <= 1 {
            return &self.all_declared;
        }
        let mut best: Option<&LoadedPlist> = None;
        let mut ambiguous = false;
        for plist in &self.plists {
            if plist.dir.is_empty() {
                continue;
            }
            if is_under_dir(file_path, &plist.dir) {
                match best {
                    None => best = Some(plist),
                    Some(prev) if plist.dir.len() > prev.dir.len() => {
                        best = Some(plist);
                        ambiguous = false;
                    }
                    Some(prev) if plist.dir.len() == prev.dir.len() => {
                        ambiguous = true;
                    }
                    _ => {}
                }
            }
        }
        if !ambiguous && let Some(matched) = best {
            return &matched.declared;
        }
        &self.all_declared
    }
}

#[expect(clippy::disallowed_methods, reason = "matches a project-relative directory prefix using `/` path separators")]
fn is_under_dir(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))
}

fn load_plists<'a>(
    resources: &ResourceCache,
    prepared: Option<&'a crate::norm::Prepared>,
    configured: &[&str],
) -> Result<Option<PreparedRef<'a>>, String> {
    if let Some(cell) = prepared {
        if let Some(cached) = cell.0.get().and_then(|any| any.downcast_ref::<Option<PreparedPlists>>()) {
            return Ok(cached.as_ref().map(PreparedRef::Borrowed));
        }
        let built = build_plists(resources, configured)?;
        let stored = cell.0.get_or_init(|| Box::new(built));
        if let Some(cached) = stored.downcast_ref::<Option<PreparedPlists>>() {
            return Ok(cached.as_ref().map(PreparedRef::Borrowed));
        }
    }
    Ok(build_plists(resources, configured)?.map(PreparedRef::Owned))
}

enum PreparedRef<'a> {
    Borrowed(&'a PreparedPlists),
    Owned(PreparedPlists),
}

impl std::ops::Deref for PreparedRef<'_> {
    type Target = PreparedPlists;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(p) => p,
            Self::Owned(p) => p,
        }
    }
}

fn build_plists(resources: &ResourceCache, configured: &[&str]) -> Result<Option<PreparedPlists>, String> {
    let explicit = !configured.is_empty();
    let mut plists = Vec::new();
    let mut all_declared = HashSet::new();

    if explicit {
        for &path in configured {
            if let Some(value) = resources.read_plist(path)? {
                let declared = extract_exported_identifiers(&value);
                all_declared.extend(declared.iter().cloned());
                let dir = path.rsplit_once('/').map_or_else(String::new, |(d, _)| d.to_string());
                plists.push(LoadedPlist { dir, declared });
            }
        }
    } else {
        let discovered = resources.discovered();
        for path in &discovered.info_plists {
            if let Ok(Some(value)) = resources.read_plist(path) {
                let declared = extract_exported_identifiers(&value);
                all_declared.extend(declared.iter().cloned());
                let dir = path.rsplit_once('/').map_or_else(String::new, |(d, _)| d.to_string());
                plists.push(LoadedPlist { dir, declared });
            }
        }
    }

    if plists.is_empty() {
        return Ok(None);
    }
    Ok(Some(PreparedPlists { explicit, plists, all_declared }))
}

fn extract_exported_identifiers(plist: &crate::plist::Value) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(entries) = plist.get("UTExportedTypeDeclarations").and_then(crate::plist::Value::as_array) else {
        return out;
    };
    for entry in entries {
        if let Some(id) = entry.get("UTTypeIdentifier").and_then(crate::plist::Value::as_str)
            && !id.is_empty()
        {
            out.insert(id.to_string());
        }
    }
    out
}

fn uttype_call_root(file: &SourceFile, call: usize) -> Option<&'static str> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let at = node_range(file, callee).0;
    let root = if syntax.kind(callee) == NodeKind::MemberAccessExpr && syntax.children(callee).is_empty() {
        implicit_member_uttype(file, call, callee, at)?
    } else {
        let tokens = code_slice(file, callee);
        let texts: Vec<&str> = tokens.iter().map(|&t| bare(file.code_text(t))).collect();
        let trimmed = match texts.as_slice() {
            [head @ .., ".", "init"] => head,
            all => all,
        };
        match trimmed {
            ["UTType"] => "UTType",
            ["UniformTypeIdentifiers", ".", "UTType"] => "UniformTypeIdentifiers",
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
    reason = "Swift spells optional types with trailing `?`/`!` and module qualification with `UniformTypeIdentifiers.`"
)]
fn implicit_member_uttype(file: &SourceFile, call: usize, callee: usize, at: usize) -> Option<&'static str> {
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
        "UTType" => "UTType",
        "UniformTypeIdentifiers.UTType" => "UniformTypeIdentifiers",
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some(root)
}

fn exported_as_literal(file: &SourceFile, call: usize) -> Option<String> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    for arg in syntax.children(list) {
        if syntax.kind(arg) != NodeKind::LabeledExpr {
            continue;
        }
        let tokens = code_slice(file, arg);
        let [label, colon, ..] = tokens else { continue };
        if file.code_text(*colon) != ":" || bare(file.code_text(*label)) != "exportedAs" {
            continue;
        }
        let value = ungroup(file, syntax.children(arg).last()?);
        if syntax.kind(value) != NodeKind::StringLiteralExpr {
            return None;
        }
        if syntax.children(value).into_iter().any(|child| syntax.kind(child) == NodeKind::StringInterpolation) {
            return None;
        }
        return decode_static_swift_string(node_text(file, value)).filter(|s| !s.is_empty());
    }
    None
}

pub(super) fn decode_static_swift_string(raw: &str) -> Option<String> {
    let pounds = raw.bytes().take_while(|&b| b == b'#').count();
    let trimmed = raw.get(pounds..raw.len().checked_sub(pounds)?)?;
    if trimmed.len() >= 6
        && trimmed.as_bytes()[..3] == *b"\"\"\""
        && trimmed.as_bytes()[trimmed.len() - 3..] == *b"\"\"\""
    {
        let inner = &trimmed[3..trimmed.len() - 3];
        let body = unindent_multiline(inner)?;
        return unescape_swift_segment(&body, pounds);
    }
    if trimmed.len() >= 2 && trimmed.as_bytes()[0] == b'"' && trimmed.as_bytes()[trimmed.len() - 1] == b'"' {
        let inner = &trimmed[1..trimmed.len() - 1];
        return unescape_swift_segment(inner, pounds);
    }
    None
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift multiline string literals strip the closing delimiter's leading indentation"
)]
pub(super) fn unindent_multiline(inner: &str) -> Option<String> {
    let after_open = inner.strip_prefix("\r\n").or_else(|| inner.strip_prefix('\n'))?;
    let last_nl = after_open.rfind('\n')?;
    let closing_indent = &after_open[last_nl + 1..];
    if !closing_indent.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        return None;
    }
    let body = &after_open[..last_nl];
    let body = body.strip_suffix('\r').unwrap_or(body);
    let mut out = String::with_capacity(body.len());
    for (idx, line) in body.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        out.push_str(line.strip_prefix(closing_indent).unwrap_or(line));
    }
    Some(out)
}

pub(super) fn unescape_swift_segment(segment: &str, pounds: usize) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            let ch = segment[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let mut j = i + 1;
        let mut seen = 0;
        while seen < pounds && j < bytes.len() && bytes[j] == b'#' {
            j += 1;
            seen += 1;
        }
        if seen < pounds {
            out.push('\\');
            i += 1;
            continue;
        }
        let esc = *bytes.get(j)?;
        match esc {
            b'0' => {
                out.push('\0');
                i = j + 1;
            }
            b'\\' => {
                out.push('\\');
                i = j + 1;
            }
            b't' => {
                out.push('\t');
                i = j + 1;
            }
            b'n' => {
                out.push('\n');
                i = j + 1;
            }
            b'r' => {
                out.push('\r');
                i = j + 1;
            }
            b'"' => {
                out.push('"');
                i = j + 1;
            }
            b'\'' => {
                out.push('\'');
                i = j + 1;
            }
            b'u' if bytes.get(j + 1) == Some(&b'{') => {
                let hex_start = j + 2;
                let close = segment[hex_start..].find('}')?;
                let hex = &segment[hex_start..hex_start + close];
                let code = u32::from_str_radix(hex, 16).ok()?;
                out.push(char::from_u32(code)?);
                i = hex_start + close + 1;
            }
            b'\n' => {
                i = j + 1;
            }
            b'\r' => {
                i = if bytes.get(j + 1) == Some(&b'\n') { j + 2 } else { j + 1 };
            }
            _ => {
                let ch = segment[j..].chars().next()?;
                out.push(ch);
                i = j + ch.len_utf8();
            }
        }
    }
    Some(out)
}
