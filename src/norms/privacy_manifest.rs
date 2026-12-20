use super::nodes::{bare, code_slice, generic_shadows, node_range, node_text};
use super::strings;
use super::types::ungroup;
use super::uttype_info_plist::decode_static_swift_string;
use crate::module::Query;
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter};
use crate::resources::ResourceCache;
use crate::syntax::{DeclKind, NodeKind, SourceFile};
use std::collections::HashSet;

const USER_DEFAULTS_CATEGORY: &str = "NSPrivacyAccessedAPICategoryUserDefaults";
const REASON_APP_OWNED: &str = "CA92.1";
const REASON_APP_GROUP: &str = "1C8F.1";
const REASON_THIRD_PARTY_SDK: &str = "C56D.1";
const REASON_BACKUP_RESTORE: &str = "AC6B.1";
const KNOWN_REASONS: &[&str] = &[REASON_APP_OWNED, REASON_APP_GROUP, REASON_THIRD_PARTY_SDK, REASON_BACKUP_RESTORE];

pub(super) struct PrivacyManifestUserDefaultsReason;

impl Norm for PrivacyManifestUserDefaultsReason {
    norm_meta! {
        id: "privacy-manifest-userdefaults-reason",
        group: Safety,
        description: "Declare an appropriate `NSPrivacyAccessedAPICategoryUserDefaults` reason in `PrivacyInfo.xcprivacy` for `UserDefaults` and `@AppStorage` usage (options: privacy_manifest, allow_sdk_reason; test files are left out by default)",
        references: &["https://developer.apple.com/documentation/bundleresources/privacy-manifest-files/describing-use-of-required-reason-api"],
        source: Community,
        options: &[
            OptionSpec::string_or_strings("privacy_manifest", &[]),
            OptionSpec::boolean("allow_sdk_reason", false),
        ],
    }

    fn default_exclude(&self) -> Vec<String> {
        strings(&["**/*Tests.swift", "**/Tests/**", "**/*Tests/**"])
    }

    fn pending(&self) -> bool {
        true
    }

    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let configured_manifests = options.string_or_strings("privacy_manifest", &[]);
        let allow_sdk_reason = options.boolean("allow_sdk_reason", false);
        let Some(resources) = reporter.resources else {
            return Ok(());
        };
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("UserDefaults") && !file.text.contains("AppStorage") {
            return Ok(());
        }

        let prepared = reporter.prepared;
        let mut summary: Option<ScopedManifestSummary> = None;
        let mut test_ranges: Option<Vec<(usize, usize)>> = None;
        let syntax = &file.syntax;

        for access in syntax.of_kind(NodeKind::MemberAccessExpr) {
            let Some(root) = user_defaults_member_root(file, access) else { continue };
            let (start, end) = node_range(file, access);
            if in_test_ranges(test_ranges.get_or_insert_with(|| test_scope_ranges(file)), start) {
                continue;
            }
            let Some(scoped) =
                ensure_summary(&mut summary, resources, prepared, &configured_manifests, &file.path, allow_sdk_reason)?
            else {
                return Ok(());
            };
            check_usage(reporter, scoped, start, end, root, UsageKind::Standard);
        }

        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some((root, kind)) = user_defaults_call(file, call) else { continue };
            let (start, end) = node_range(file, call);
            if in_test_ranges(test_ranges.get_or_insert_with(|| test_scope_ranges(file)), start) {
                continue;
            }
            let Some(scoped) =
                ensure_summary(&mut summary, resources, prepared, &configured_manifests, &file.path, allow_sdk_reason)?
            else {
                return Ok(());
            };
            check_usage(reporter, scoped, start, end, root, kind);
        }

        for attr in syntax.of_kind(NodeKind::Attribute) {
            let Some((root, kind)) = app_storage_attribute(file, attr) else { continue };
            let (start, end) = node_range(file, attr);
            if in_test_ranges(test_ranges.get_or_insert_with(|| test_scope_ranges(file)), start) {
                continue;
            }
            let Some(scoped) =
                ensure_summary(&mut summary, resources, prepared, &configured_manifests, &file.path, allow_sdk_reason)?
            else {
                return Ok(());
            };
            check_usage(reporter, scoped, start, end, root, kind);
        }

        Ok(())
    }

    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import Foundation\nlet defaults = UserDefaults.standard",
                "import SwiftUI\nstruct SettingsView {\n  @AppStorage(\"theme\") var theme = \"light\"\n}",
                "struct UserDefaults {\n  static let standard = UserDefaults()\n}\nlet _ = UserDefaults.standard",
            ]),
            ..Examples::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UsageKind {
    Standard,
    SuiteName,
}

enum ManifestVerdict {
    MissingCategory,
    UnknownReasons(String),
    SdkOnly,
    AppOwnedOnly,
    Ok,
}

struct ScopedManifestSummary {
    manifest_label: String,
    verdict: ManifestVerdict,
}

fn summarize_manifests(
    manifests: &PreparedManifests,
    file_path: &str,
    allow_sdk_reason: bool,
) -> Option<ScopedManifestSummary> {
    let scoped = manifests.scoped_to(file_path);
    if scoped.is_empty() {
        return None;
    }
    let mut reasons: HashSet<&str> = HashSet::new();
    for manifest in &scoped {
        reasons.extend(manifest.reasons.iter().map(String::as_str));
    }
    let manifest_label = if scoped.len() == 1 {
        scoped[0].path.clone()
    } else {
        scoped.iter().map(|m| m.path.as_str()).collect::<Vec<_>>().join(", ")
    };
    let verdict = if reasons.is_empty() {
        ManifestVerdict::MissingCategory
    } else if !reasons.iter().any(|r| KNOWN_REASONS.contains(r)) {
        let mut declared: Vec<&str> = reasons.into_iter().collect();
        declared.sort_unstable();
        ManifestVerdict::UnknownReasons(declared.join(", "))
    } else if reasons.contains(REASON_THIRD_PARTY_SDK)
        && !reasons.contains(REASON_APP_OWNED)
        && !reasons.contains(REASON_APP_GROUP)
        && !reasons.contains(REASON_BACKUP_RESTORE)
    {
        if allow_sdk_reason { ManifestVerdict::Ok } else { ManifestVerdict::SdkOnly }
    } else if reasons.contains(REASON_APP_OWNED) && !reasons.contains(REASON_APP_GROUP) {
        ManifestVerdict::AppOwnedOnly
    } else {
        ManifestVerdict::Ok
    };
    if matches!(verdict, ManifestVerdict::Ok) {
        return None;
    }
    Some(ScopedManifestSummary { manifest_label, verdict })
}

fn ensure_summary<'b>(
    loaded: &'b mut Option<ScopedManifestSummary>,
    resources: &ResourceCache,
    prepared: Option<&crate::norm::Prepared>,
    configured: &[&str],
    file_path: &str,
    allow_sdk_reason: bool,
) -> Result<Option<&'b ScopedManifestSummary>, String> {
    if loaded.is_none() {
        let Some(manifests) = load_manifests(resources, prepared, configured)? else {
            return Ok(None);
        };
        let Some(summary) = summarize_manifests(&manifests, file_path, allow_sdk_reason) else {
            return Ok(None);
        };
        *loaded = Some(summary);
    }
    Ok(loaded.as_ref())
}

fn check_usage(
    reporter: &mut Reporter,
    summary: &ScopedManifestSummary,
    start: usize,
    end: usize,
    root: &'static str,
    kind: UsageKind,
) {
    let manifest_label = &summary.manifest_label;
    match &summary.verdict {
        ManifestVerdict::MissingCategory => {
            let message = match kind {
                UsageKind::SuiteName => format!(
                    "`{USER_DEFAULTS_CATEGORY}` is missing from `{manifest_label}` (add reason `{REASON_APP_GROUP}` for App Group `UserDefaults(suiteName:)` or `{REASON_APP_OWNED}` for app-owned `UserDefaults`)."
                ),
                UsageKind::Standard => format!(
                    "`{USER_DEFAULTS_CATEGORY}` is missing from `{manifest_label}` (add reason `{REASON_APP_OWNED}` for app-owned `UserDefaults` or `{REASON_APP_GROUP}` for App Groups)."
                ),
            };
            reporter.report(start, end, message);
            reporter.unless(Query::Global(root.to_string()));
        }
        ManifestVerdict::UnknownReasons(declared) => {
            reporter.report(
                start,
                end,
                format!(
                    "Privacy manifest `{manifest_label}` declares unrecognized reason(s) `{declared}` for `{USER_DEFAULTS_CATEGORY}`; valid TN3183 reasons are `{REASON_APP_OWNED}`, `{REASON_APP_GROUP}`, `{REASON_THIRD_PARTY_SDK}`, `{REASON_BACKUP_RESTORE}`."
                ),
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        ManifestVerdict::SdkOnly => {
            reporter.report(
                start,
                end,
                format!(
                    "Privacy manifest `{manifest_label}` declares `{REASON_THIRD_PARTY_SDK}` for `{USER_DEFAULTS_CATEGORY}`, which is for third-party SDKs; use `{REASON_APP_OWNED}` for app-owned `UserDefaults`, `{REASON_APP_GROUP}` for App Groups, or set `allow_sdk_reason = true` for SDK targets."
                ),
            );
            reporter.unless(Query::Global(root.to_string()));
        }
        ManifestVerdict::AppOwnedOnly => {
            if kind == UsageKind::SuiteName {
                reporter.report(
                    start,
                    end,
                    format!(
                        "App Group `UserDefaults(suiteName:)` requires reason `{REASON_APP_GROUP}` in `{manifest_label}`, not only `{REASON_APP_OWNED}`."
                    ),
                );
                reporter.unless(Query::Global(root.to_string()));
            }
        }
        ManifestVerdict::Ok => {}
    }
}

fn resolve_same_file_type(scope: &str, written: &str, declared: &HashSet<String>) -> String {
    let mut prefix = scope;
    loop {
        if prefix.is_empty() {
            return written.to_string();
        }
        let candidate = format!("{prefix}.{written}");
        if declared.contains(&candidate) {
            return candidate;
        }
        prefix = prefix.rsplit_once('.').map_or("", |(outer, _)| outer);
    }
}

fn test_scope_ranges(file: &SourceFile) -> Vec<(usize, usize)> {
    let declared_types: HashSet<String> = file
        .decls
        .iter()
        .enumerate()
        .filter(|(_, decl)| decl.kind.is_type() && decl.name.is_some())
        .map(|(index, _)| super::qualified_name(file, index))
        .collect();

    let mut test_types: HashSet<String> = HashSet::new();
    let mut class_parents: Vec<(usize, String, Vec<String>)> = Vec::new();
    let mut ranges: Vec<(usize, usize)> = Vec::new();

    for (index, decl) in file.decls.iter().enumerate() {
        match decl.kind {
            DeclKind::Func if decl.has_attribute("@Test") => {
                ranges.push((file.decl_start(decl), file.decl_end(decl)));
            }
            kind if kind.is_type() => {
                let is_direct_test_type = decl.has_attribute("@Suite")
                    || decl.children.iter().any(|&child| {
                        let member = &file.decls[child];
                        member.kind == DeclKind::Func && member.has_attribute("@Test")
                    });
                if is_direct_test_type {
                    ranges.push((file.decl_start(decl), file.decl_end(decl)));
                    if decl.name.is_some() {
                        test_types.insert(super::qualified_name(file, index));
                    }
                }
                if kind == DeclKind::Class
                    && let Some(inherits) = decl.inherits.as_deref()
                {
                    let qualified = decl.name.is_some().then(|| super::qualified_name(file, index));
                    let scope = qualified.as_deref().and_then(|q| q.rsplit_once('.')).map_or("", |(outer, _)| outer);
                    let mut is_direct_xctest = false;
                    let mut resolved_bases = Vec::new();
                    for name in super::bugs::inherited_names(inherits) {
                        if matches!(name, "XCTestCase" | "XCTest.XCTestCase") {
                            is_direct_xctest = true;
                        } else {
                            resolved_bases.push(resolve_same_file_type(scope, name, &declared_types));
                        }
                    }
                    if is_direct_xctest {
                        ranges.push((file.decl_start(decl), file.decl_end(decl)));
                        if let Some(name) = qualified {
                            test_types.insert(name);
                        }
                    } else if let Some(name) = qualified
                        && !resolved_bases.is_empty()
                    {
                        class_parents.push((index, name, resolved_bases));
                    }
                }
            }
            _ => {}
        }
    }

    // Propagate same-file `XCTestCase` subclassing transitively (e.g. `class Base: XCTestCase {} class Sub: Base {}`).
    let mut changed = true;
    while changed {
        changed = false;
        class_parents.retain(|&(index, ref name, ref bases)| {
            if bases.iter().any(|base| test_types.contains(base)) {
                let decl = &file.decls[index];
                ranges.push((file.decl_start(decl), file.decl_end(decl)));
                test_types.insert(name.clone());
                changed = true;
                false
            } else {
                true
            }
        });
    }

    // Include same-file extensions on recognized test types.
    if !test_types.is_empty() {
        for (index, decl) in file.decls.iter().enumerate() {
            if decl.kind != DeclKind::Extension {
                continue;
            }
            let Some(written) = decl.name.as_deref() else { continue };
            let qualified = super::qualified_name(file, index);
            let scope = qualified.rsplit_once('.').map_or("", |(outer, _)| outer);
            let target = resolve_same_file_type(scope, written, &declared_types);
            if test_types.contains(&target) || test_types.contains(written) {
                ranges.push((file.decl_start(decl), file.decl_end(decl)));
            }
        }
    }

    ranges.sort_unstable_by_key(|&(start, _)| start);
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

fn in_test_ranges(ranges: &[(usize, usize)], at: usize) -> bool {
    let idx = ranges.partition_point(|&(start, _)| start <= at);
    idx > 0 && at <= ranges[idx - 1].1
}

struct LoadedManifest {
    path: String,
    dir: String,
    reasons: HashSet<String>,
}

struct PreparedManifests {
    explicit: bool,
    manifests: Vec<LoadedManifest>,
}

impl PreparedManifests {
    fn scoped_to(&self, file_path: &str) -> Vec<&LoadedManifest> {
        if self.explicit {
            return self.manifests.iter().collect();
        }
        let mut best_len: Option<usize> = None;
        let mut best = Vec::new();
        for manifest in &self.manifests {
            let matches = manifest.dir.is_empty() || is_under_dir(file_path, &manifest.dir);
            if !matches {
                continue;
            }
            let len = manifest.dir.len();
            match best_len {
                None => {
                    best_len = Some(len);
                    best.push(manifest);
                }
                Some(prev) if len > prev => {
                    best_len = Some(len);
                    best.clear();
                    best.push(manifest);
                }
                Some(prev) if len == prev => {
                    best.push(manifest);
                }
                Some(_) => {}
            }
        }
        best
    }
}

fn manifest_scope_dir(path: &str) -> String {
    let mut dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    while !dir.is_empty() {
        match dir.rsplit_once('/') {
            Some((parent, "Resources" | "Privacy")) => dir = parent,
            None if matches!(dir, "Resources" | "Privacy") => dir = "",
            _ => break,
        }
    }
    dir.to_string()
}

#[expect(clippy::disallowed_methods, reason = "matches a project-relative directory prefix using `/` path separators")]
fn is_under_dir(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))
}

enum PreparedRef<'a> {
    Borrowed(&'a PreparedManifests),
    Owned(PreparedManifests),
}

impl std::ops::Deref for PreparedRef<'_> {
    type Target = PreparedManifests;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(m) => m,
            Self::Owned(m) => m,
        }
    }
}

fn load_manifests<'a>(
    resources: &ResourceCache,
    prepared: Option<&'a crate::norm::Prepared>,
    configured: &[&str],
) -> Result<Option<PreparedRef<'a>>, String> {
    if let Some(cell) = prepared {
        if let Some(cached) = cell.0.get().and_then(|any| any.downcast_ref::<Option<PreparedManifests>>()) {
            return Ok(cached.as_ref().map(PreparedRef::Borrowed));
        }
        let built = build_manifests(resources, configured)?;
        let stored = cell.0.get_or_init(|| Box::new(built));
        if let Some(cached) = stored.downcast_ref::<Option<PreparedManifests>>() {
            return Ok(cached.as_ref().map(PreparedRef::Borrowed));
        }
    }
    Ok(build_manifests(resources, configured)?.map(PreparedRef::Owned))
}

fn build_manifests(resources: &ResourceCache, configured: &[&str]) -> Result<Option<PreparedManifests>, String> {
    let explicit = !configured.is_empty();
    let mut manifests = Vec::new();

    if explicit {
        for &path in configured {
            if let Some(value) = resources.read_plist(path)? {
                let reasons = extract_user_defaults_reasons(&value);
                let dir = manifest_scope_dir(path);
                manifests.push(LoadedManifest { path: path.to_string(), dir, reasons });
            }
        }
    } else {
        for path in resources.discovered_xcprivacies() {
            if let Ok(Some(value)) = resources.read_plist(path) {
                let reasons = extract_user_defaults_reasons(&value);
                let dir = manifest_scope_dir(path);
                manifests.push(LoadedManifest { path: path.clone(), dir, reasons });
            }
        }
    }

    if manifests.is_empty() {
        return Ok(None);
    }
    Ok(Some(PreparedManifests { explicit, manifests }))
}

fn extract_user_defaults_reasons(plist: &crate::plist::Value) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(entries) = plist.get("NSPrivacyAccessedAPITypes").and_then(crate::plist::Value::as_array) else {
        return out;
    };
    for entry in entries {
        if entry.get("NSPrivacyAccessedAPIType").and_then(crate::plist::Value::as_str) != Some(USER_DEFAULTS_CATEGORY) {
            continue;
        }
        let Some(reasons) = entry.get("NSPrivacyAccessedAPITypeReasons").and_then(crate::plist::Value::as_array) else {
            continue;
        };
        for reason in reasons {
            if let Some(code) = reason.as_str() {
                let trimmed = code.trim();
                if !trimmed.is_empty() {
                    out.insert(trimmed.to_string());
                }
            }
        }
    }
    out
}

fn is_dot_init(file: &SourceFile, callee: usize) -> bool {
    matches!(code_slice(file, callee), [dot, init] if file.code_text(*dot) == "." && file.code_text(*init) == "init")
}

fn unwrap_store_expr(file: &SourceFile, mut node: usize) -> usize {
    let syntax = &file.syntax;
    loop {
        let ungrouped = ungroup(file, node);
        if ungrouped != node {
            node = ungrouped;
            continue;
        }
        if matches!(syntax.kind(node), NodeKind::ForceUnwrapExpr | NodeKind::OptionalChainingExpr)
            && let Some(inner) = syntax.children(node).first()
        {
            node = inner;
            continue;
        }
        return node;
    }
}

fn user_defaults_member_root(file: &SourceFile, access: usize) -> Option<&'static str> {
    let (root, member) = match code_slice(file, access) {
        [a, dot, b] if file.code_text(*dot) == "." && bare(file.code_text(*a)) == "UserDefaults" => {
            ("UserDefaults", bare(file.code_text(*b)))
        }
        [m, d1, a, d2, b]
            if file.code_text(*d1) == "."
                && file.code_text(*d2) == "."
                && bare(file.code_text(*m)) == "Foundation"
                && bare(file.code_text(*a)) == "UserDefaults" =>
        {
            ("Foundation", bare(file.code_text(*b)))
        }
        _ => return None,
    };
    if !matches!(member, "standard" | "resetStandardUserDefaults") {
        return None;
    }
    let at = node_range(file, access).0;
    if file.bindings().hides(root, at) || generic_shadows(file, access, root) {
        return None;
    }
    Some(root)
}

fn user_defaults_call(file: &SourceFile, call: usize) -> Option<(&'static str, UsageKind)> {
    let syntax = &file.syntax;
    let callee = syntax.children(call).first()?;
    let at = node_range(file, callee).0;
    let root = if syntax.kind(callee) == NodeKind::MemberAccessExpr && syntax.children(callee).is_empty() {
        implicit_member_user_defaults(file, call, callee, at)?
    } else {
        let tokens = code_slice(file, callee);
        let trimmed = match tokens {
            [head @ .., dot, init] if file.code_text(*dot) == "." && bare(file.code_text(*init)) == "init" => head,
            all => all,
        };
        match trimmed {
            [a] if bare(file.code_text(*a)) == "UserDefaults" => "UserDefaults",
            [m, dot, a]
                if file.code_text(*dot) == "."
                    && bare(file.code_text(*m)) == "Foundation"
                    && bare(file.code_text(*a)) == "UserDefaults" =>
            {
                "Foundation"
            }
            _ => return None,
        }
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    let kind = if call_is_app_group_suite(file, call) { UsageKind::SuiteName } else { UsageKind::Standard };
    Some((root, kind))
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells optional types with trailing `?`/`!` and module qualification with `Foundation.`"
)]
fn implicit_member_user_defaults(file: &SourceFile, call: usize, callee: usize, at: usize) -> Option<&'static str> {
    if !is_dot_init(file, callee) {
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
        "UserDefaults" => "UserDefaults",
        "Foundation.UserDefaults" => "Foundation",
        _ => return None,
    };
    if file.bindings().hides(root, at) || generic_shadows(file, call, root) {
        return None;
    }
    Some(root)
}

fn call_is_app_group_suite(file: &SourceFile, call: usize) -> bool {
    let syntax = &file.syntax;
    let Some(list) = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) else {
        return false;
    };
    for arg in syntax.children(list) {
        if syntax.kind(arg) != NodeKind::LabeledExpr {
            continue;
        }
        let tokens = code_slice(file, arg);
        let [label, colon, ..] = tokens else { continue };
        if file.code_text(*colon) != ":" || bare(file.code_text(*label)) != "suiteName" {
            continue;
        }
        let Some(value) = syntax.children(arg).last().map(|v| ungroup(file, v)) else { continue };
        if syntax.kind(value) != NodeKind::StringLiteralExpr {
            return false;
        }
        if syntax.children(value).into_iter().any(|child| syntax.kind(child) == NodeKind::StringInterpolation) {
            return false;
        }
        let Some(suite) = decode_static_swift_string(node_text(file, value)) else {
            return false;
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "Apple documents App Group identifiers as beginning with `group.`"
        )]
        return suite.starts_with("group.");
    }
    false
}

fn app_storage_attribute(file: &SourceFile, attr: usize) -> Option<(&'static str, UsageKind)> {
    let tokens = code_slice(file, attr);
    let head_end = tokens.iter().position(|&t| file.code_text(t) == "(").unwrap_or(tokens.len());
    let root = match &tokens[..head_end] {
        [a] if bare(file.code_text(*a)) == "@AppStorage" => "AppStorage",
        [at, a] if file.code_text(*at) == "@" && bare(file.code_text(*a)) == "AppStorage" => "AppStorage",
        [m, dot, a]
            if bare(file.code_text(*m)) == "@SwiftUI"
                && file.code_text(*dot) == "."
                && bare(file.code_text(*a)) == "AppStorage" =>
        {
            "SwiftUI"
        }
        [at, m, dot, a]
            if file.code_text(*at) == "@"
                && bare(file.code_text(*m)) == "SwiftUI"
                && file.code_text(*dot) == "."
                && bare(file.code_text(*a)) == "AppStorage" =>
        {
            "SwiftUI"
        }
        _ => return None,
    };
    let at = node_range(file, attr).0;
    if file.bindings().hides(root, at) || generic_shadows(file, attr, root) {
        return None;
    }
    // If `store:` already passes an explicit `UserDefaults(...)` call or `UserDefaults.standard`,
    // the call/member loop reports it once.
    let syntax = &file.syntax;
    let mut store_uses_implicit_suite = false;
    if let Some(list) = syntax.children(attr).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList) {
        for arg in syntax.children(list) {
            if syntax.kind(arg) != NodeKind::LabeledExpr {
                continue;
            }
            let arg_tokens = code_slice(file, arg);
            let [label, colon, ..] = arg_tokens else { continue };
            if file.code_text(*colon) != ":" || bare(file.code_text(*label)) != "store" {
                continue;
            }
            let Some(value) = syntax.children(arg).last().map(|v| unwrap_store_expr(file, v)) else { continue };
            if syntax.kind(value) == NodeKind::MemberAccessExpr && user_defaults_member_root(file, value).is_some() {
                return None;
            }
            if syntax.kind(value) == NodeKind::FunctionCallExpr {
                if user_defaults_call(file, value).is_some() {
                    return None;
                }
                if let Some(callee) = syntax.children(value).first()
                    && syntax.kind(callee) == NodeKind::MemberAccessExpr
                    && syntax.children(callee).is_empty()
                    && is_dot_init(file, callee)
                {
                    store_uses_implicit_suite = call_is_app_group_suite(file, value);
                }
            }
        }
    }
    let kind = if store_uses_implicit_suite { UsageKind::SuiteName } else { UsageKind::Standard };
    Some((root, kind))
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#[expect(clippy::disallowed_methods, reason = "tests assert on diagnostic messages")]
mod tests {
    use super::*;
    use crate::norm::{Prepared, Severity};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("regula-privacy-manifest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn privacy_plist(reasons: &[&str]) -> String {
        let items: String = reasons.iter().map(|r| format!("<string>{r}</string>")).collect();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>NSPrivacyAccessedAPITypes</key>
  <array>
    <dict>
      <key>NSPrivacyAccessedAPIType</key>
      <string>NSPrivacyAccessedAPICategoryUserDefaults</string>
      <key>NSPrivacyAccessedAPITypeReasons</key>
      <array>{items}</array>
    </dict>
  </array>
</dict>
</plist>
"#
        )
    }

    fn run_check(
        resources: &ResourceCache,
        prepared: &Prepared,
        options: &Options,
        path: &str,
        source: &str,
    ) -> Vec<String> {
        let file = SourceFile::parse(path, source.to_string());
        let norm = PrivacyManifestUserDefaultsReason;
        let mut reporter = Reporter::new(norm.id(), Severity::Warning);
        reporter.resources = Some(resources);
        reporter.prepared = Some(prepared);
        norm.check(&file, options, &mut reporter).unwrap();
        reporter.findings.into_iter().map(|f| f.message).collect()
    }

    #[test]
    fn privacyManifestUserDefaultsReason_WithoutManifest_ProducesZeroFindings() {
        let root = temp_root("no-manifest");
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let messages = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "Sources/Settings.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert!(messages.is_empty(), "{messages:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_MissingCategoryOrEmptyReasons_ReportsAllUsages() {
        let root = temp_root("missing-category");
        std::fs::write(
            root.join("PrivacyInfo.xcprivacy"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let messages = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/Settings.swift",
            r#"import Foundation
import SwiftUI

struct SettingsView {
    @AppStorage("theme") var theme = "light"
    func load() {
        let _ = UserDefaults.standard
        let _ = Foundation.UserDefaults.standard
        let _ = UserDefaults(suiteName: "group.example.app")
    }
}
"#,
        );
        assert_eq!(messages.len(), 4, "{messages:?}");
        assert!(messages.iter().all(|m| m.contains("NSPrivacyAccessedAPICategoryUserDefaults")), "{messages:?}");
        assert!(messages.iter().all(|m| m.contains("PrivacyInfo.xcprivacy")), "{messages:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_C56D1Only_ReportsThirdPartySdkReason() {
        let root = temp_root("c56d1");
        std::fs::write(root.join("PrivacyInfo.xcprivacy"), privacy_plist(&["C56D.1"])).unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let messages = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/Settings.swift",
            "import Foundation\nimport SwiftUI\nstruct V { @AppStorage(\"k\") var k = 0 }\nlet d = UserDefaults.standard\n",
        );
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(
            messages.iter().all(|m| m.contains("C56D.1")
                && m.contains("third-party SDKs")
                && m.contains("CA92.1")
                && m.contains("1C8F.1")
                && m.contains("allow_sdk_reason = true")),
            "{messages:?}"
        );

        let mut sdk_values = BTreeMap::new();
        sdk_values.insert("allow_sdk_reason".to_string(), toml::Value::Boolean(true));
        let sdk_opts = Options::from_values(sdk_values);
        let sdk_messages = run_check(
            &resources,
            &prepared,
            &sdk_opts,
            "App/Settings.swift",
            "import Foundation\nimport SwiftUI\nstruct V { @AppStorage(\"k\") var k = 0 }\nlet d = UserDefaults.standard\n",
        );
        assert!(sdk_messages.is_empty(), "{sdk_messages:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_UnknownReasonAndTestScopesAndRootScoping_Work() {
        // Unknown reason code only
        let unknown_root = temp_root("unknown-reason");
        std::fs::write(unknown_root.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.2"])).unwrap();
        let unknown_res = ResourceCache::new(unknown_root.clone());
        let unknown_prep = Prepared::default();
        let unknown_msgs = run_check(
            &unknown_res,
            &unknown_prep,
            &Options::default(),
            "App/Settings.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert_eq!(unknown_msgs.len(), 1, "{unknown_msgs:?}");
        assert!(unknown_msgs[0].contains("CA92.2") && unknown_msgs[0].contains("AC6B.1"), "{unknown_msgs:?}");

        // Double reporting eliminated on `@AppStorage("k", store: UserDefaults.standard)`
        let double_msgs = run_check(
            &unknown_res,
            &unknown_prep,
            &Options::default(),
            "App/Settings.swift",
            "import Foundation\nimport SwiftUI\nstruct V { @AppStorage(\"k\", store: UserDefaults.standard) var k = 0 }\n",
        );
        assert_eq!(double_msgs.len(), 1, "{double_msgs:?}");

        // Test scopes skipped & non-App-Group suiteName allowed with CA92.1
        let ca_root = temp_root("test-scopes");
        std::fs::write(ca_root.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1"])).unwrap();
        let ca_res = ResourceCache::new(ca_root.clone());
        let ca_prep = Prepared::default();
        let test_msgs = run_check(
            &ca_res,
            &ca_prep,
            &Options::default(),
            "App/SomeFile.swift",
            r#"import Foundation
import Testing
import XCTest

@Test func usesSuite() {
    let _ = UserDefaults(suiteName: "group.example.test")
}

final class MyTests: XCTestCase {
    func testDefaults() {
        let _ = UserDefaults(suiteName: "group.example.xctest")
    }
}

func makeTempDefaults() {
    let _ = UserDefaults(suiteName: "test-suite")
    let _ = UserDefaults(suiteName: "group.\(UUID())")
}
"#,
        );
        assert!(test_msgs.is_empty(), "{test_msgs:?}");

        // Root manifest vs Widget/ manifest scoping
        let root_scope = temp_root("root-vs-widget");
        std::fs::create_dir_all(root_scope.join("Widget")).unwrap();
        std::fs::write(root_scope.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1"])).unwrap();
        std::fs::write(root_scope.join("Widget/PrivacyInfo.xcprivacy"), privacy_plist(&["1C8F.1"])).unwrap();
        let root_res = ResourceCache::new(root_scope.clone());
        let root_prep = Prepared::default();

        let sources_msgs = run_check(
            &root_res,
            &root_prep,
            &Options::default(),
            "Sources/App.swift",
            "import Foundation\nlet d = UserDefaults(suiteName: \"group.example.app\")\n",
        );
        assert_eq!(sources_msgs.len(), 1, "{sources_msgs:?}");
        assert!(
            sources_msgs[0].contains("PrivacyInfo.xcprivacy") && !sources_msgs[0].contains("Widget/"),
            "{sources_msgs:?}"
        );

        let widget_msgs = run_check(
            &root_res,
            &root_prep,
            &Options::default(),
            "Widget/View.swift",
            "import Foundation\nlet d = UserDefaults(suiteName: \"group.example.app\")\n",
        );
        assert!(widget_msgs.is_empty(), "{widget_msgs:?}");

        let _ = std::fs::remove_dir_all(unknown_root);
        let _ = std::fs::remove_dir_all(ca_root);
        let _ = std::fs::remove_dir_all(root_scope);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_CA921Only_AllowsStandardAndFlagsSuiteName() {
        let root = temp_root("ca921-suite");
        std::fs::write(root.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1"])).unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let messages = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/Settings.swift",
            r#"import Foundation
import SwiftUI

struct SettingsView {
    @AppStorage("theme") var theme = "light"
    @AppStorage("shared", store: UserDefaults(suiteName: "group.example.app")) var shared = false
    func load() {
        let _ = UserDefaults.standard
        let _ = UserDefaults(suiteName: nil)
        let _ = UserDefaults(suiteName: "group.example.other")
    }
}
"#,
        );
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(messages.iter().all(|m| m.contains("1C8F.1") && m.contains("CA92.1")), "{messages:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_ValidReasonsAndShadowing_ProducesZeroFindings() {
        let root = temp_root("valid-and-shadowed");
        std::fs::write(root.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1", "1C8F.1"])).unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let valid = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/Settings.swift",
            "import Foundation\nlet a = UserDefaults.standard\nlet b = UserDefaults(suiteName: \"group.example\")\n",
        );
        assert!(valid.is_empty(), "{valid:?}");

        let empty_root = temp_root("shadowed");
        std::fs::write(
            empty_root.join("PrivacyInfo.xcprivacy"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        let empty_resources = ResourceCache::new(empty_root.clone());
        let empty_prepared = Prepared::default();
        let shadowed = run_check(
            &empty_resources,
            &empty_prepared,
            &Options::default(),
            "App/Shadow.swift",
            "struct UserDefaults {\n  static let standard = UserDefaults()\n  init(suiteName: String?) {}\n}\n@propertyWrapper struct AppStorage { var wrappedValue: Int = 0; init(_ key: String) {} }\nstruct V { @AppStorage(\"k\") var k: Int }\nlet a = UserDefaults.standard\nlet b = UserDefaults(suiteName: \"group.x\")\n",
        );
        assert!(shadowed.is_empty(), "{shadowed:?}");
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(empty_root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_ExplicitOptionAndTargetScoping_Work() {
        let root = temp_root("scoping");
        std::fs::create_dir_all(root.join("App")).unwrap();
        std::fs::create_dir_all(root.join("Ext")).unwrap();
        std::fs::write(root.join("App/PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1"])).unwrap();
        std::fs::write(root.join("Ext/PrivacyInfo.xcprivacy"), privacy_plist(&["1C8F.1"])).unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();

        let app_msgs = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/Store.swift",
            "import Foundation\nlet d = UserDefaults(suiteName: \"group.example\")\n",
        );
        assert_eq!(app_msgs.len(), 1, "{app_msgs:?}");
        assert!(app_msgs[0].contains("App/PrivacyInfo.xcprivacy"), "{app_msgs:?}");

        let ext_msgs = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "Ext/Store.swift",
            "import Foundation\nlet d = UserDefaults(suiteName: \"group.example\")\n",
        );
        assert!(ext_msgs.is_empty(), "{ext_msgs:?}");

        let mut values = BTreeMap::new();
        values.insert("privacy_manifest".to_string(), toml::Value::String("Ext/PrivacyInfo.xcprivacy".to_string()));
        let explicit_opts = Options::from_values(values);
        let explicit_prepared = Prepared::default();
        let explicit_msgs = run_check(
            &resources,
            &explicit_prepared,
            &explicit_opts,
            "App/Store.swift",
            "import Foundation\nlet d = UserDefaults(suiteName: \"group.example\")\n",
        );
        assert!(explicit_msgs.is_empty(), "{explicit_msgs:?}");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_SingleSubdirManifest_DoesNotApplyToSiblingTargets() {
        let root = temp_root("ios-vs-mac");
        std::fs::create_dir_all(root.join("AppiOS")).unwrap();
        std::fs::write(
            root.join("AppiOS/PrivacyInfo.xcprivacy"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();

        let mac_msgs = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "AppMac/DesktopApp.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert!(mac_msgs.is_empty(), "{mac_msgs:?}");

        let ios_msgs = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "AppiOS/MobileApp.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert_eq!(ios_msgs.len(), 1, "{ios_msgs:?}");
        assert!(ios_msgs[0].contains("AppiOS/PrivacyInfo.xcprivacy"), "{ios_msgs:?}");

        let res_root = temp_root("resources-subdir");
        std::fs::create_dir_all(res_root.join("AppiOS/Resources")).unwrap();
        std::fs::write(
            res_root.join("AppiOS/Resources/PrivacyInfo.xcprivacy"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        let res_cache = ResourceCache::new(res_root.clone());
        let res_prep = Prepared::default();

        let res_ios = run_check(
            &res_cache,
            &res_prep,
            &Options::default(),
            "AppiOS/MobileApp.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert_eq!(res_ios.len(), 1, "{res_ios:?}");

        let res_mac = run_check(
            &res_cache,
            &res_prep,
            &Options::default(),
            "AppMac/DesktopApp.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert!(res_mac.is_empty(), "{res_mac:?}");

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(res_root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_DefaultExclude_ExcludesTests() {
        assert_eq!(
            PrivacyManifestUserDefaultsReason.default_exclude(),
            ["**/*Tests.swift", "**/Tests/**", "**/*Tests/**"]
        );
    }

    #[test]
    fn privacyManifestUserDefaultsReason_AppStorageWithForceUnwrappedStore_ReportsOnce() {
        let root = temp_root("appstorage-force-unwrap");
        std::fs::write(root.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1"])).unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let messages = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/Settings.swift",
            r#"import Foundation
import SwiftUI

struct SettingsView {
    @AppStorage("k", store: UserDefaults(suiteName: "group.x")!) var flag = false
}
"#,
        );
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].contains("1C8F.1") && messages[0].contains("CA92.1"), "{messages:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_IndirectXCTestCaseSubclass_Allows() {
        let root = temp_root("indirect-xctestcase");
        std::fs::write(root.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1"])).unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let messages = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/TestHelpers.swift",
            r#"import Foundation
import XCTest

class BaseTests: XCTestCase {}

final class MyTests: BaseTests {
    func testIt() {
        let _ = UserDefaults(suiteName: "group.example.indirect")
    }
}

extension MyTests {
    func makeDefaults() {
        let _ = UserDefaults(suiteName: "group.example.extension")
    }
}
"#,
        );
        assert!(messages.is_empty(), "{messages:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_NestedResourcesPrivacyDir_ResolvesParentScope() {
        let root = temp_root("nested-resources-privacy");
        std::fs::create_dir_all(root.join("App/Resources/Privacy")).unwrap();
        std::fs::write(root.join("App/Resources/Privacy/PrivacyInfo.xcprivacy"), privacy_plist(&[])).unwrap();
        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();

        let app_msgs = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "App/Settings.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert_eq!(app_msgs.len(), 1, "{app_msgs:?}");
        assert!(app_msgs[0].contains("App/Resources/Privacy/PrivacyInfo.xcprivacy"), "{app_msgs:?}");

        let sibling_msgs = run_check(
            &resources,
            &prepared,
            &Options::default(),
            "OtherTarget/Settings.swift",
            "import Foundation\nlet d = UserDefaults.standard\n",
        );
        assert!(sibling_msgs.is_empty(), "{sibling_msgs:?}");
        assert_eq!(manifest_scope_dir("App/Resources/Privacy/PrivacyInfo.xcprivacy"), "App");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn privacyManifestUserDefaultsReason_WithManyUsagesAndDecls_StaysFast() {
        use std::fmt::Write as _;

        let root = temp_root("stress");
        std::fs::create_dir_all(root.join("Target0")).unwrap();
        std::fs::write(root.join("Target0/PrivacyInfo.xcprivacy"), privacy_plist(&[])).unwrap();
        for idx in 1..10 {
            let dir = root.join(format!("Target{idx}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("PrivacyInfo.xcprivacy"), privacy_plist(&["CA92.1", "1C8F.1"])).unwrap();
        }
        let mut source = String::from("import Foundation\nimport SwiftUI\n");
        for i in 0..500 {
            let _ = writeln!(source, "func helper{i}() -> Int {{ {i} }}");
        }
        source.push_str("struct StressView {\n");
        for i in 0..250 {
            let _ = writeln!(source, "    @AppStorage(\"k{i}\") var v{i} = {i}");
        }
        source.push_str("    func load() {\n");
        for _ in 0..250 {
            source.push_str("        let _ = UserDefaults.standard\n");
        }
        source.push_str("    }\n}\n");

        let resources = ResourceCache::new(root.clone());
        let prepared = Prepared::default();
        let started = std::time::Instant::now();
        let messages = run_check(&resources, &prepared, &Options::default(), "Target0/Stress.swift", &source);
        assert_eq!(messages.len(), 500);
        assert!(started.elapsed() < std::time::Duration::from_secs(3), "elapsed: {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(root);
    }
}
