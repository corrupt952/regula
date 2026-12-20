#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "convention tests inspect norm metadata strings, URLs, and CLI output")]

mod support;

use regula::config::Config;
use regula::engine;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use support::{Project, stderr, stdout};

const KNOWN_GROUPS: &[&str] = &[
    "naming",
    "files",
    "style",
    "idioms",
    "lint",
    "safety",
    "concurrency",
    "testing",
    "architecture",
    "metrics",
    "suppression",
];

const KNOWN_SOURCES: &[&str] = &["built-in/skill", "built-in/community"];
const KNOWN_SEVERITIES: &[&str] = &["info", "warning", "error"];
const KNOWN_FIXES: &[&str] = &["none", "safe", "unsafe"];

#[derive(Debug, Deserialize)]
struct NormExplain {
    id: String,
    description: String,
    group: Option<String>,
    source: String,
    default: NormDefault,
    fix: String,
    options: Vec<NormOption>,
    references: Vec<String>,
    known_problems: Vec<String>,
    examples: NormExamples,
    docs: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NormDefault {
    enabled: bool,
    pending: bool,
    severity: String,
}

#[derive(Debug, Deserialize)]
struct NormOption {
    key: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    default: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct NormExamples {
    good: Vec<String>,
    bad: Vec<String>,
    fixed: Vec<FixedExample>,
}

#[derive(Debug, Deserialize)]
struct FixedExample {
    input: String,
    output: String,
}

#[derive(Debug)]
struct ListedNorm {
    id: String,
    written: String,
    group: String,
    state: String,
    severity: String,
    fix: String,
    description: String,
}

struct Snapshot {
    engine_ids: Vec<String>,
    listed_default: Vec<ListedNorm>,
    listed_enable_pending: BTreeMap<String, String>,
    listed_disable_pending: BTreeMap<String, String>,
    explained_json: Vec<NormExplain>,
    explained_text: String,
}

fn snapshot() -> &'static Snapshot {
    static SNAPSHOT: OnceLock<Snapshot> = OnceLock::new();
    SNAPSHOT.get_or_init(|| {
        let project = Project::temporary("norm-conventions");
        project.write("regula.toml", "");
        project.write("A.swift", "let a = 1\n");

        let config_path = project.root.join("regula.toml");
        let mut config = Config::load(Some(&config_path), &project.root).expect("default configuration loads");
        let engine_ids: Vec<String> = engine::norms(&mut config)
            .expect("built-in norms load")
            .into_iter()
            .map(|configured| configured.id().to_string())
            .collect();

        let norms_out = project.run(&["norms"]);
        assert_eq!(norms_out.status.code(), Some(0), "regula norms failed: {}", stderr(&norms_out));
        let listed_default = parse_norms_list(&stdout(&norms_out));

        let enable_out = project.run(&["norms", "--enable-pending"]);
        assert_eq!(enable_out.status.code(), Some(0), "regula norms --enable-pending failed: {}", stderr(&enable_out));
        let listed_enable_pending =
            parse_norms_list(&stdout(&enable_out)).into_iter().map(|row| (row.id, row.state)).collect();

        let disable_out = project.run(&["norms", "--disable-pending"]);
        assert_eq!(
            disable_out.status.code(),
            Some(0),
            "regula norms --disable-pending failed: {}",
            stderr(&disable_out)
        );
        let listed_disable_pending =
            parse_norms_list(&stdout(&disable_out)).into_iter().map(|row| (row.id, row.state)).collect();

        let mut json_args = vec!["explain", "--format", "json"];
        json_args.extend(engine_ids.iter().map(String::as_str));
        let json_out = project.run(&json_args);
        assert_eq!(json_out.status.code(), Some(0), "regula explain --format json failed: {}", stderr(&json_out));
        let explained_json: Vec<NormExplain> =
            serde_json::from_str(&stdout(&json_out)).expect("explain --format json produces valid JSON");

        let mut text_args = vec!["explain"];
        text_args.extend(engine_ids.iter().map(String::as_str));
        let text_out = project.run(&text_args);
        assert_eq!(text_out.status.code(), Some(0), "regula explain failed: {}", stderr(&text_out));
        let explained_text = stdout(&text_out);

        Snapshot {
            engine_ids,
            listed_default,
            listed_enable_pending,
            listed_disable_pending,
            explained_json,
            explained_text,
        }
    })
}

fn parse_norms_list(output: &str) -> Vec<ListedNorm> {
    let mut lines = output.lines().filter(|line| !line.trim().is_empty());
    let header = lines.next().expect("regula norms prints a header line");
    assert!(header.starts_with("NORM"), "unexpected norms header: {header}");

    lines
        .map(|line| {
            let mut rest = line;
            let mut cols = Vec::with_capacity(6);
            for _ in 0..6 {
                rest = rest.trim_start();
                let split = rest.find(char::is_whitespace).unwrap_or(rest.len());
                cols.push(&rest[..split]);
                rest = &rest[split..];
            }
            let description = rest.trim_start();
            ListedNorm {
                id: cols[0].to_string(),
                written: cols[1].to_string(),
                group: cols[2].to_string(),
                state: cols[3].to_string(),
                severity: cols[4].to_string(),
                fix: cols[5].to_string(),
                description: description.to_string(),
            }
        })
        .collect()
}

fn is_kebab_case(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn is_primary_option(key: &str) -> bool {
    key != "supported_styles" && !key.starts_with("supported_styles_")
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let is_ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    haystack.match_indices(needle).any(|(start, _)| {
        let before_ok = start == 0 || !is_ident(bytes[start - 1]);
        let end = start + needle.len();
        let after_ok = end == bytes.len() || !is_ident(bytes[end]);
        before_ok && after_ok
    })
}

fn is_valid_https_url(url: &str) -> bool {
    let Some(after_scheme) = url.strip_prefix("https://") else {
        return false;
    };
    if url.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return false;
    }
    let host = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
}

#[derive(Debug)]
struct SourceNormFlags {
    file: String,
    struct_name: String,
    on_by_default: bool,
    pending: bool,
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("read src/norms directory")
        .map(|entry| entry.expect("directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Replaces Rust comments, string literals, and char literals with spaces so structural scanning
/// does not mistake comment or string contents for Rust syntax.
fn strip_rust_comments_and_literals(source: &str) -> String {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        // Line comment
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            out.push_str("  ");
            i += 2;
            while i < len && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // Nested block comment
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let mut depth = 1usize;
            out.push_str("  ");
            i += 2;
            while i < len && depth > 0 {
                if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                } else {
                    out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            continue;
        }
        // Raw string literal: r"...", r#"..."#, br#"..."#, cr#"..."#
        let raw_prefix = if bytes[i] == b'r' {
            Some(1)
        } else if i + 1 < len && (bytes[i] == b'b' || bytes[i] == b'c') && bytes[i + 1] == b'r' {
            Some(2)
        } else {
            None
        };
        if let Some(prefix_len) = raw_prefix {
            let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !prev_is_ident {
                let mut j = i + prefix_len;
                let mut hashes = 0usize;
                while j < len && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < len && bytes[j] == b'"' {
                    let start = i;
                    j += 1;
                    while j < len {
                        if bytes[j] == b'"' {
                            let mut matched = 0usize;
                            while matched < hashes && j + 1 + matched < len && bytes[j + 1 + matched] == b'#' {
                                matched += 1;
                            }
                            if matched == hashes {
                                j += 1 + hashes;
                                break;
                            }
                        }
                        j += 1;
                    }
                    for &byte in &bytes[start..j] {
                        out.push(if byte == b'\n' { '\n' } else { ' ' });
                    }
                    i = j;
                    continue;
                }
            }
        }
        // Normal string literal
        if bytes[i] == b'"' {
            out.push(' ');
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    out.push_str("  ");
                    i += 2;
                } else if bytes[i] == b'"' {
                    out.push(' ');
                    i += 1;
                    break;
                } else {
                    out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            continue;
        }
        // Char literal (avoid lifetimes like 'a / 'static)
        if bytes[i] == b'\'' {
            if i + 1 < len && bytes[i + 1] == b'\\' {
                let mut j = i + 2;
                while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' {
                    j += 1;
                }
                if j < len && bytes[j] == b'\'' {
                    for _ in i..=j {
                        out.push(' ');
                    }
                    i = j + 1;
                    continue;
                }
            } else if i + 1 < len {
                let rest = &source[i + 1..];
                if let Some(ch) = rest.chars().next() {
                    let next_pos = i + 1 + ch.len_utf8();
                    if ch != '\'' && ch != '\n' && next_pos < len && bytes[next_pos] == b'\'' {
                        for _ in i..=next_pos {
                            out.push(' ');
                        }
                        i = next_pos + 1;
                        continue;
                    }
                }
            }
        }

        let ch = source[i..].chars().next().expect("valid UTF-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn scan_source_norm_flags() -> Vec<SourceNormFlags> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let norms_dir = manifest_dir.join("src/norms");
    let mut files = Vec::new();
    collect_rs_files(&norms_dir, &mut files);

    let mut results = Vec::new();
    for path in files {
        let source = std::fs::read_to_string(&path).expect("read norm source file");
        let code = strip_rust_comments_and_literals(&source);
        let rel = path.strip_prefix(manifest_dir).unwrap_or(&path).display().to_string();

        let mut cursor = 0usize;
        while let Some(offset) = code[cursor..].find("impl") {
            let impl_pos = cursor + offset;
            let prev_ok = impl_pos == 0 || {
                let prev = code.as_bytes()[impl_pos - 1];
                !(prev.is_ascii_alphanumeric() || prev == b'_')
            };
            let after_impl = impl_pos + 4;
            let next_ok = code.as_bytes().get(after_impl).is_some_and(|byte| byte.is_ascii_whitespace());
            if !prev_ok || !next_ok {
                cursor = after_impl;
                continue;
            }
            let Some(brace_rel) = code[after_impl..].find('{') else {
                break;
            };
            let brace_pos = after_impl + brace_rel;
            let header = code[after_impl..brace_pos].trim();
            let tokens: Vec<&str> = header.split_whitespace().collect();
            let is_norm_impl = matches!(tokens.as_slice(), ["Norm" | "crate::norm::Norm", "for", _]);
            if !is_norm_impl {
                cursor = after_impl;
                continue;
            }
            let struct_name = tokens[2].to_string();

            // Find matching closing brace for the impl block.
            let mut depth = 1usize;
            let mut pos = brace_pos + 1;
            let bytes = code.as_bytes();
            while pos < bytes.len() && depth > 0 {
                match bytes[pos] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                pos += 1;
            }
            assert_eq!(depth, 0, "unbalanced braces in {rel} for impl Norm for {struct_name}");
            let body = &code[brace_pos + 1..pos - 1];
            let compact: String = body.split_whitespace().collect::<Vec<_>>().join(" ");

            let on_by_default = !(compact.contains("on_by_default: false")
                || compact.contains("fn on_by_default(&self) -> bool { false }"));
            let pending = compact.contains("pending: true") || compact.contains("fn pending(&self) -> bool { true }");

            results.push(SourceNormFlags { file: rel.clone(), struct_name, on_by_default, pending });
            cursor = pos;
        }
    }
    results
}

#[test]
fn builtinNormIds_AreNonEmptyUniqueAndKebabCase() {
    let snap = snapshot();
    assert!(!snap.engine_ids.is_empty(), "expected at least one built-in norm");

    let mut seen = HashSet::new();
    let mut violations = Vec::new();
    for id in &snap.engine_ids {
        if !seen.insert(id.as_str()) {
            violations.push(format!("{id:?}: duplicate norm ID"));
        }
        if !is_kebab_case(id) {
            violations.push(format!("{id:?}: ID must be non-empty kebab-case ([a-z0-9-]+, no edge or double hyphens)"));
        }
    }

    assert!(violations.is_empty(), "ID convention violations ({}):\n{}", violations.len(), violations.join("\n"));
}

#[test]
fn builtinNormDescriptions_AreTrimmedAndHaveNoTrailingPeriod() {
    let snap = snapshot();
    let mut violations = Vec::new();

    for norm in &snap.explained_json {
        let desc = norm.description.as_str();
        if desc.is_empty() {
            violations.push(format!("{}: description must not be empty", norm.id));
            continue;
        }
        if desc.trim() != desc {
            violations.push(format!("{}: description has leading or trailing whitespace: {desc:?}", norm.id));
        }
        if desc.chars().any(char::is_control) {
            violations.push(format!("{}: description contains control characters: {desc:?}", norm.id));
        }
        if desc.ends_with('.') {
            violations.push(format!("{}: description must not end with a trailing period: {desc:?}", norm.id));
        }
    }

    assert!(
        violations.is_empty(),
        "description convention violations ({}):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn builtinNormDescriptions_MentionDeclaredOptionsOutsideMetrics() {
    let snap = snapshot();
    let mut violations = Vec::new();

    for norm in &snap.explained_json {
        if norm.group.as_deref() == Some("metrics") || norm.options.is_empty() {
            continue;
        }
        let missing: Vec<&str> = norm
            .options
            .iter()
            .map(|opt| opt.key.as_str())
            .filter(|key| is_primary_option(key))
            .filter(|key| !contains_word(&norm.description, key))
            .collect();
        if !missing.is_empty() {
            violations.push(format!(
                "{}: description does not mention declared option(s) {:?}: {:?}",
                norm.id, missing, norm.description
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "option documentation violations ({}):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn builtinNormPending_IsConsistentWithOnByDefault() {
    let snap = snapshot();

    // 1. Static source audit: catch `on_by_default == false` combined with `pending == true`,
    // which runtime CLI output masks because `explain --format json` reports
    // `default.enabled = norm.on_by_default() && !norm.pending()`.
    let source_flags = scan_source_norm_flags();
    assert_eq!(
        source_flags.len(),
        snap.engine_ids.len(),
        "expected every built-in norm ({}) to have a scanned `impl Norm` block, found {}",
        snap.engine_ids.len(),
        source_flags.len()
    );

    let mut violations = Vec::new();
    for entry in &source_flags {
        if !entry.on_by_default && entry.pending {
            violations.push(format!(
                "{} ({}): `on_by_default == false` must not also set `pending == true`",
                entry.struct_name, entry.file
            ));
        }
    }

    // 2. Runtime CLI consistency: pending norms must report `default.enabled == false` in JSON
    // and transition cleanly between `pend` (default), `on` (--enable-pending), and `off` (--disable-pending).
    let expected_pending_count = source_flags.iter().filter(|entry| entry.pending).count();
    let runtime_pending_count = snap.explained_json.iter().filter(|norm| norm.default.pending).count();
    assert_eq!(
        runtime_pending_count, expected_pending_count,
        "runtime pending count ({runtime_pending_count}) disagrees with source `impl Norm` pending count ({expected_pending_count})"
    );

    for norm in &snap.explained_json {
        if norm.default.pending && norm.default.enabled {
            violations.push(format!("{}: pending norm must not report default.enabled == true", norm.id));
        }
        let enable_state = snap
            .listed_enable_pending
            .get(&norm.id)
            .map(String::as_str)
            .expect("norm present in `regula norms --enable-pending`");
        let disable_state = snap
            .listed_disable_pending
            .get(&norm.id)
            .map(String::as_str)
            .expect("norm present in `regula norms --disable-pending`");

        if norm.default.pending {
            if enable_state != "on" || disable_state != "off" {
                violations.push(format!(
                    "{}: pending norm expected states (--enable-pending=on, --disable-pending=off), got ({enable_state}, {disable_state})",
                    norm.id
                ));
            }
        } else {
            let expected = if norm.default.enabled { "on" } else { "off" };
            if enable_state != expected || disable_state != expected {
                violations.push(format!(
                    "{}: non-pending norm expected state {expected} under both pending flags, got ({enable_state}, {disable_state})",
                    norm.id
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "pending / on_by_default consistency violations ({}):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn builtinNormPending_MatchesReleasedSnapshot() {
    let snap = snapshot();
    let baseline_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/baselines/released_norms.txt");
    let baseline_rel = "tests/baselines/released_norms.txt";
    let content =
        std::fs::read_to_string(&baseline_path).unwrap_or_else(|err| panic!("failed to read {baseline_rel}: {err}"));

    let mut violations = Vec::new();
    let mut released_ids: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut prev: Option<&str> = None;

    for (index, raw_line) in content.lines().enumerate() {
        let line_no = index + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if raw_line != trimmed {
            violations.push(format!("{baseline_rel}:{line_no}: line has leading or trailing whitespace: {raw_line:?}"));
        }
        if !seen.insert(trimmed) {
            violations.push(format!("{baseline_rel}:{line_no}: duplicate norm ID {trimmed:?}"));
            continue;
        }
        if let Some(previous) = prev
            && trimmed < previous
        {
            violations.push(format!(
                "{baseline_rel}:{line_no}: IDs are not sorted in ascending order ({previous:?} must come after {trimmed:?})"
            ));
        }
        prev = Some(trimmed);
        released_ids.push(trimmed);
    }

    let by_id: BTreeMap<&str, &NormExplain> = snap.explained_json.iter().map(|n| (n.id.as_str(), n)).collect();

    for &id in &released_ids {
        let Some(norm) = by_id.get(id) else {
            violations.push(format!(
                "{baseline_rel}: unknown built-in norm ID {id:?} (remove it if the norm was deleted or renamed)"
            ));
            continue;
        };
        if norm.default.pending {
            violations.push(format!(
                "{id}: listed in {baseline_rel} as a released stable norm, but `pending() == true` \
                 (remove `fn pending(&self) -> bool {{ true }}` when promoting on release, or remove {id:?} from {baseline_rel} if it is still pending)"
            ));
        } else if !norm.default.enabled {
            violations.push(format!(
                "{id}: listed in {baseline_rel} as a released default-on norm, but `on_by_default == false` \
                 ({baseline_rel} tracks released default-on norms only; remove {id:?} from {baseline_rel} if it is opt-in, or restore `on_by_default: true`)"
            ));
        }
    }

    for norm in &snap.explained_json {
        if seen.contains(norm.id.as_str()) {
            continue;
        }
        // `default.enabled == norm.on_by_default() && !norm.pending()`, so `!pending && enabled`
        // identifies exactly the non-pending default-on norms absent from the released snapshot.
        // (`!on_by_default && pending` is independently rejected by `builtinNormPending_IsConsistentWithOnByDefault`.)
        if !norm.default.pending && norm.default.enabled {
            violations.push(format!(
                "{}: default-on built-in norm is missing from {baseline_rel} and has `pending() == false` \
                 (if this is a new norm, add `fn pending(&self) -> bool {{ true }}`; if promoting it for a release, add {id:?} to {baseline_rel} in sorted order)",
                norm.id,
                id = norm.id
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "released norm snapshot violations ({}):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn builtinNormReferences_AreValidUniqueHttpsUrls() {
    let snap = snapshot();
    let mut violations = Vec::new();

    for norm in &snap.explained_json {
        let mut seen = HashSet::new();
        for url in &norm.references {
            if !is_valid_https_url(url) {
                violations.push(format!("{}: invalid reference URL {url:?}", norm.id));
            }
            if !seen.insert(url.as_str()) {
                violations.push(format!("{}: duplicate reference URL {url:?}", norm.id));
            }
        }
        match norm.docs.as_deref() {
            Some(docs) => {
                let expected_fragment = format!("#norm-{}", norm.id);
                if !is_valid_https_url(docs) || !docs.ends_with(&expected_fragment) {
                    violations.push(format!(
                        "{}: docs URL {docs:?} must be a valid https URL ending with {expected_fragment:?}",
                        norm.id
                    ));
                }
            }
            None => violations.push(format!("{}: built-in norm is missing docs URL", norm.id)),
        }
    }

    assert!(
        violations.is_empty(),
        "reference URL quality violations ({}):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn builtinNormExplainAndList_AreMutuallyConsistent() {
    let snap = snapshot();

    let listed_ids: Vec<&str> = snap.listed_default.iter().map(|row| row.id.as_str()).collect();
    let json_ids: Vec<&str> = snap.explained_json.iter().map(|norm| norm.id.as_str()).collect();
    let engine_ids: Vec<&str> = snap.engine_ids.iter().map(String::as_str).collect();
    assert_eq!(listed_ids, engine_ids, "`regula norms` IDs differ from `engine::norms`");
    assert_eq!(json_ids, engine_ids, "`regula explain --format json` IDs differ from `engine::norms`");

    let mut violations = Vec::new();
    let text_sections = parse_explain_text_sections(&snap.explained_text);
    let text_ids: Vec<&str> = text_sections.iter().map(|(id, _)| *id).collect();
    assert_eq!(text_ids, engine_ids, "`regula explain` text section IDs differ from `engine::norms`");

    for ((row, norm), (_, section)) in snap.listed_default.iter().zip(&snap.explained_json).zip(&text_sections) {
        let Some(group) = norm.group.as_deref() else {
            violations.push(format!("{}: built-in norm must belong to a group", norm.id));
            continue;
        };
        if !KNOWN_GROUPS.contains(&group) {
            violations.push(format!("{}: unknown group {group:?}", norm.id));
        }
        if !KNOWN_SOURCES.contains(&norm.source.as_str()) {
            violations.push(format!("{}: unexpected built-in source {:?}", norm.id, norm.source));
        }
        if !KNOWN_SEVERITIES.contains(&norm.default.severity.as_str()) {
            violations.push(format!("{}: unexpected severity {:?}", norm.id, norm.default.severity));
        }
        if !KNOWN_FIXES.contains(&norm.fix.as_str()) {
            violations.push(format!("{}: unexpected fix kind {:?}", norm.id, norm.fix));
        }

        let expected_state = if norm.default.pending {
            "pend"
        } else if norm.default.enabled {
            "on"
        } else {
            "off"
        };
        if row.written != norm.source
            || row.group != group
            || row.state != expected_state
            || row.severity != norm.default.severity
            || row.fix != norm.fix
            || row.description != norm.description
        {
            violations
                .push(format!("{}: `regula norms` row disagrees with `explain --format json` (row={row:?})", norm.id));
        }

        let mut seen_options = HashSet::new();
        for opt in &norm.options {
            if !seen_options.insert(opt.key.as_str()) {
                violations.push(format!("{}: duplicate option {:?} in explain JSON", norm.id, opt.key));
            }
            let type_ok = match opt.kind.as_deref() {
                Some("integer") => opt.default.as_u64().is_some(),
                Some("boolean") => opt.default.is_boolean(),
                Some("string") => opt.default.is_string(),
                Some("strings") => {
                    opt.default.as_array().is_some_and(|arr| arr.iter().all(serde_json::Value::is_string))
                }
                other => {
                    violations.push(format!("{}: option {:?} has unexpected type {other:?}", norm.id, opt.key));
                    true
                }
            };
            if !type_ok {
                violations.push(format!(
                    "{}: option {:?} default {:?} does not match declared type {:?}",
                    norm.id, opt.key, opt.default, opt.kind
                ));
            }
            let option_line = format!("\n{} = ", opt.key);
            if !section.contains(&option_line) {
                violations.push(format!(
                    "{}: `regula explain` text output is missing option line for {:?}",
                    norm.id, opt.key
                ));
            }
        }

        for problem in &norm.known_problems {
            if problem.is_empty() || problem.trim() != problem {
                violations.push(format!("{}: known_problem is empty or untrimmed: {problem:?}", norm.id));
            }
        }

        if norm.examples.good.is_empty() {
            violations.push(format!("{}: built-in norm must have at least one valid example", norm.id));
        }
        if norm.examples.good.iter().any(|sample| sample.trim().is_empty()) {
            violations.push(format!("{}: valid example must not be empty", norm.id));
        }
        if norm.examples.bad.iter().any(|sample| sample.trim().is_empty()) {
            violations.push(format!("{}: invalid example must not be empty", norm.id));
        }
        if norm.fix == "none" && !norm.examples.fixed.is_empty() {
            violations.push(format!("{}: fix == \"none\" norm must not declare fixed examples", norm.id));
        }
        if norm.fix != "none" && !norm.examples.fixed.iter().any(|fixed| fixed.input != fixed.output) {
            violations.push(format!(
                "{}: fix == {:?} norm must declare at least one transforming fixed example",
                norm.id, norm.fix
            ));
        }
        if norm.examples.fixed.iter().any(|fixed| fixed.input.trim().is_empty()) {
            violations.push(format!("{}: fixed example input must not be empty", norm.id));
        }

        let expected_written_line = format!("# Written: {}. Group: {group}. Fix: ", norm.source);
        if !section.contains(&expected_written_line) {
            violations.push(format!(
                "{}: `regula explain` text output is missing metadata line {expected_written_line:?}",
                norm.id
            ));
        }
        let expected_enabled_line = format!("\nenabled = {}", norm.default.enabled);
        if !section.contains(&expected_enabled_line) {
            violations.push(format!(
                "{}: `regula explain` text output disagrees on default enabled state ({expected_enabled_line:?})",
                norm.id
            ));
        }
        let expected_severity_line = format!("\nseverity = \"{}\"", norm.default.severity);
        if !section.contains(&expected_severity_line) {
            violations.push(format!(
                "{}: `regula explain` text output disagrees on default severity ({expected_severity_line:?})",
                norm.id
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "explain / norms consistency violations ({}):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

fn parse_explain_text_sections(text: &str) -> Vec<(&str, &str)> {
    // Each norm explanation starts with `# <description>\n# Written: ...` and contains `[norms.<id>]\n`.
    let mut header_starts = Vec::new();
    let mut pos = 0usize;
    for line in text.split_inclusive('\n') {
        if line.starts_with("# Written: ") {
            // Walk back one line to the `# <description>` header line that precedes `# Written:`.
            let prefix = &text[..pos];
            let without_last_nl = prefix.strip_suffix('\n').unwrap_or(prefix);
            let desc_start = without_last_nl.rfind('\n').map_or(0, |idx| idx + 1);
            header_starts.push(desc_start);
        }
        pos += line.len();
    }

    let mut sections = Vec::with_capacity(header_starts.len());
    for (idx, &start) in header_starts.iter().enumerate() {
        let end = header_starts.get(idx + 1).copied().unwrap_or(text.len());
        let block = &text[start..end];
        let marker = "\n[norms.";
        let table_pos = block.find(marker).expect("explain section contains [norms.<id>]");
        let after_marker = &block[table_pos + marker.len()..];
        let close = after_marker.find("]\n").expect("explain section closes [norms.<id>]");
        let id = &after_marker[..close];
        sections.push((id, block));
    }
    sections
}
