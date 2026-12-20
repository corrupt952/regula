use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub(crate) const MAX_RESOURCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RESOURCE_CACHE_ENTRIES: usize = 1024;
const MAX_SYMLINK_HOPS: usize = 40;
const MAX_DISCOVERY_DEPTH: usize = 32;
const MAX_XCCONFIG_INCLUDE_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ResourceKind {
    Json,
    Plist,
    Text,
}

enum CachedResource {
    Missing,
    Json(Arc<serde_json::Value>),
    Plist(Arc<crate::plist::Value>),
    Text(Arc<str>),
    Error(String),
}

type ResourceKey = (ResourceKind, PathBuf);
type ResourceSlot = Arc<OnceLock<CachedResource>>;

#[derive(Debug, Default)]
pub(crate) struct DiscoveredResources {
    #[cfg(test)]
    pub(crate) xcstrings: Vec<String>,
    #[cfg(test)]
    pub(crate) xcprivacies: Vec<String>,
    pub(crate) info_plists: Vec<String>,
}

#[derive(Debug, Default)]
struct WalkedResources {
    xcstrings: Vec<String>,
    xcprivacies: Vec<String>,
    info_plists: Vec<String>,
    xcode_bundles: Vec<(String, String)>,
}

pub(crate) struct ResourceCache {
    root: PathBuf,
    canonical_root: OnceLock<Result<PathBuf, String>>,
    entries: Mutex<HashMap<ResourceKey, ResourceSlot>>,
    walked: OnceLock<WalkedResources>,
    discovered: OnceLock<Arc<DiscoveredResources>>,
    disk_reads: AtomicUsize,
}

impl std::fmt::Debug for ResourceCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResourceCache").field("root", &self.root).finish_non_exhaustive()
    }
}

impl ResourceCache {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            canonical_root: OnceLock::new(),
            entries: Mutex::new(HashMap::new()),
            walked: OnceLock::new(),
            discovered: OnceLock::new(),
            disk_reads: AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn disk_reads(&self) -> usize {
        self.disk_reads.load(Ordering::Relaxed)
    }

    fn canonical_root(&self) -> Result<&Path, String> {
        let resolved = self.canonical_root.get_or_init(|| {
            std::fs::canonicalize(&self.root).map_err(|error| format!("project root {}: {error}", self.root.display()))
        });
        match resolved {
            Ok(path) => Ok(path.as_path()),
            Err(message) => Err(message.clone()),
        }
    }

    fn load_cached(&self, kind: ResourceKind, raw: &str) -> Result<Option<ResourceSlot>, String> {
        let normalized = normalize_resource_path(raw)?;
        let slot = {
            let mut entries = self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let key = (kind, normalized.clone());
            if let Some(existing) = entries.get(&key) {
                Some(Arc::clone(existing))
            } else if entries.len() < MAX_RESOURCE_CACHE_ENTRIES {
                let created = Arc::new(OnceLock::new());
                entries.insert(key, Arc::clone(&created));
                Some(created)
            } else {
                None
            }
        };
        if let Some(slot) = slot {
            slot.get_or_init(|| self.load_uncached(kind, raw, &normalized));
            Ok(Some(slot))
        } else {
            Ok(None)
        }
    }

    fn load_uncached(&self, kind: ResourceKind, raw: &str, normalized: &Path) -> CachedResource {
        let canonical_root = match self.canonical_root() {
            Ok(root) => root,
            Err(error) => return CachedResource::Error(error),
        };
        let resolved = match resolve_confined_path(canonical_root, normalized, raw) {
            Ok(Some(path)) => path,
            Ok(None) => return CachedResource::Missing,
            Err(error) => return CachedResource::Error(error),
        };
        self.disk_reads.fetch_add(1, Ordering::Relaxed);
        let bytes = match read_bounded(&resolved, raw) {
            Ok(bytes) => bytes,
            Err(error) => return CachedResource::Error(error),
        };
        match kind {
            ResourceKind::Json => {
                let text = match std::str::from_utf8(&bytes) {
                    Ok(text) => text.strip_prefix('\u{feff}').unwrap_or(text),
                    Err(error) => return CachedResource::Error(format!("{raw}: invalid UTF-8: {error}")),
                };
                match serde_json::from_str::<serde_json::Value>(text) {
                    Ok(value) => CachedResource::Json(Arc::new(value)),
                    Err(error) => CachedResource::Error(format!("{raw}: invalid JSON: {error}")),
                }
            }
            ResourceKind::Plist => match crate::plist::parse_bytes(&bytes) {
                Ok(value) => CachedResource::Plist(Arc::new(value)),
                Err(error) => CachedResource::Error(format!("{raw}: {error}")),
            },
            ResourceKind::Text => match std::str::from_utf8(&bytes) {
                Ok(text) => CachedResource::Text(Arc::from(text.strip_prefix('\u{feff}').unwrap_or(text))),
                Err(error) => CachedResource::Error(format!("{raw}: invalid UTF-8: {error}")),
            },
        }
    }

    pub(crate) fn read_json(&self, raw: &str) -> Result<Option<Arc<serde_json::Value>>, String> {
        let cached = self.load_cached(ResourceKind::Json, raw)?;
        let uncached;
        let entry = match &cached {
            Some(slot) => slot.get().ok_or_else(|| "resource cache entry uninitialized".to_string())?,
            None => {
                let normalized = normalize_resource_path(raw)?;
                uncached = self.load_uncached(ResourceKind::Json, raw, &normalized);
                &uncached
            }
        };
        match entry {
            CachedResource::Missing => Ok(None),
            CachedResource::Json(value) => Ok(Some(Arc::clone(value))),
            CachedResource::Error(message) => Err(message.clone()),
            CachedResource::Plist(_) | CachedResource::Text(_) => Err("resource cache kind mismatch".to_string()),
        }
    }

    pub(crate) fn read_plist(&self, raw: &str) -> Result<Option<Arc<crate::plist::Value>>, String> {
        let cached = self.load_cached(ResourceKind::Plist, raw)?;
        let uncached;
        let entry = match &cached {
            Some(slot) => slot.get().ok_or_else(|| "resource cache entry uninitialized".to_string())?,
            None => {
                let normalized = normalize_resource_path(raw)?;
                uncached = self.load_uncached(ResourceKind::Plist, raw, &normalized);
                &uncached
            }
        };
        match entry {
            CachedResource::Missing => Ok(None),
            CachedResource::Plist(value) => Ok(Some(Arc::clone(value))),
            CachedResource::Error(message) => Err(message.clone()),
            CachedResource::Json(_) | CachedResource::Text(_) => Err("resource cache kind mismatch".to_string()),
        }
    }

    pub(crate) fn read_text(&self, raw: &str) -> Result<Option<Arc<str>>, String> {
        let cached = self.load_cached(ResourceKind::Text, raw)?;
        let uncached;
        let entry = match &cached {
            Some(slot) => slot.get().ok_or_else(|| "resource cache entry uninitialized".to_string())?,
            None => {
                let normalized = normalize_resource_path(raw)?;
                uncached = self.load_uncached(ResourceKind::Text, raw, &normalized);
                &uncached
            }
        };
        match entry {
            CachedResource::Missing => Ok(None),
            CachedResource::Text(value) => Ok(Some(Arc::clone(value))),
            CachedResource::Error(message) => Err(message.clone()),
            CachedResource::Json(_) | CachedResource::Plist(_) => Err("resource cache kind mismatch".to_string()),
        }
    }

    pub(crate) fn discovered_xcstrings(&self) -> &[String] {
        &self.walk_once().xcstrings
    }

    pub(crate) fn discovered_xcprivacies(&self) -> &[String] {
        &self.walk_once().xcprivacies
    }

    pub(crate) fn discovered(&self) -> Arc<DiscoveredResources> {
        Arc::clone(self.discovered.get_or_init(|| Arc::new(self.discover_project_files())))
    }

    fn walk_once(&self) -> &WalkedResources {
        self.walked.get_or_init(|| {
            let Ok(canonical_root) = self.canonical_root() else {
                return WalkedResources::default();
            };
            let mut walked = WalkedResources::default();
            let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
            visited_dirs.insert(canonical_root.to_path_buf());
            walk_resources(canonical_root, canonical_root, "", 0, &mut visited_dirs, &mut walked);
            walked.xcstrings.sort();
            walked.xcstrings.dedup();
            walked.xcprivacies.sort();
            walked.xcprivacies.dedup();
            walked
        })
    }

    fn discover_project_files(&self) -> DiscoveredResources {
        let Ok(canonical_root) = self.canonical_root() else {
            return DiscoveredResources::default();
        };
        let walked = self.walk_once();
        let mut found = DiscoveredResources {
            #[cfg(test)]
            xcstrings: walked.xcstrings.clone(),
            #[cfg(test)]
            xcprivacies: walked.xcprivacies.clone(),
            info_plists: walked.info_plists.clone(),
        };
        for (parent_dir, bundle_rel) in &walked.xcode_bundles {
            self.collect_xcode_info_plists(canonical_root, parent_dir, bundle_rel, &mut found.info_plists);
        }
        found.info_plists.sort();
        found.info_plists.dedup();
        found
    }

    fn collect_xcode_info_plists(
        &self,
        canonical_root: &Path,
        parent_dir: &str,
        bundle_rel: &str,
        out: &mut Vec<String>,
    ) {
        let pbx_rel = format!("{bundle_rel}/project.pbxproj");
        if let Ok(Some(plist)) = self.read_plist(&pbx_rel) {
            for candidate in extract_pbxproj_info_plists(self, &plist, parent_dir) {
                if let Some(rel) = confined_existing_relative(canonical_root, &candidate) {
                    out.push(rel);
                }
            }
            return;
        }
        let xcproj_rel = format!("{bundle_rel}/project.xcproj");
        if let Ok(Some(json)) = self.read_json(&xcproj_rel) {
            for candidate in extract_xcproj_info_plists(&json, parent_dir) {
                if let Some(rel) = confined_existing_relative(canonical_root, &candidate) {
                    out.push(rel);
                }
            }
        }
    }
}

fn should_skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | ".build" | "DerivedData" | "Pods" | "Carthage" | "SourcePackages" | "node_modules" | ".swiftpm"
    ) || name.ends_with(".xcworkspace")
        || name.ends_with(".framework")
        || name.ends_with(".xcframework")
        || name.ends_with(".xcassets")
}

fn walk_resources(
    canonical_root: &Path,
    dir: &Path,
    rel_prefix: &str,
    depth: usize,
    visited_dirs: &mut HashSet<PathBuf>,
    found: &mut WalkedResources,
) {
    if depth >= MAX_DISCOVERY_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else { continue };
        let Ok(file_type) = entry.file_type() else { continue };
        let is_symlink = file_type.is_symlink();
        let mut resolved_symlink = None;
        let (is_dir, is_file) = if is_symlink {
            let child_path = entry.path();
            let Ok(resolved) = std::fs::canonicalize(&child_path) else { continue };
            if !resolved.starts_with(canonical_root) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&resolved) else { continue };
            let pair = (meta.is_dir(), meta.is_file());
            resolved_symlink = Some(resolved);
            pair
        } else {
            (file_type.is_dir(), file_type.is_file())
        };
        if is_dir {
            if name.ends_with(".xcodeproj") {
                let rel = if rel_prefix.is_empty() { name.to_string() } else { format!("{rel_prefix}/{name}") };
                found.xcode_bundles.push((rel_prefix.to_string(), rel));
                continue;
            }
            if should_skip_dir(name) {
                continue;
            }
            let canonical_child = match resolved_symlink {
                Some(path) => path,
                None => entry.path(),
            };
            if visited_dirs.insert(canonical_child.clone()) {
                let rel = if rel_prefix.is_empty() { name.to_string() } else { format!("{rel_prefix}/{name}") };
                walk_resources(canonical_root, &canonical_child, &rel, depth + 1, visited_dirs, found);
            }
        } else if is_file {
            if name.ends_with(".xcstrings") {
                let rel = if rel_prefix.is_empty() { name.to_string() } else { format!("{rel_prefix}/{name}") };
                found.xcstrings.push(rel);
            } else if name.ends_with(".xcprivacy") {
                let rel = if rel_prefix.is_empty() { name.to_string() } else { format!("{rel_prefix}/{name}") };
                found.xcprivacies.push(rel);
            } else if name == "Info.plist" || name.ends_with("-Info.plist") {
                let rel = if rel_prefix.is_empty() { name.to_string() } else { format!("{rel_prefix}/{name}") };
                found.info_plists.push(rel);
            }
        }
    }
}

fn confined_existing_relative(canonical_root: &Path, candidate: &str) -> Option<String> {
    let normalized = normalize_resource_path(candidate).ok()?;
    let resolved = resolve_confined_path(canonical_root, &normalized, candidate).ok()??;
    if !resolved.is_file() {
        return None;
    }
    let rel = resolved.strip_prefix(canonical_root).ok()?;
    Some(crate::engine::slash_path(rel))
}

fn join_rel(base: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in base.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn expand_xcode_path(
    raw: &str,
    project_dir: &str,
    target_name: Option<&str>,
    product_name: Option<&str>,
) -> Option<String> {
    let mut expanded = raw.trim().trim_matches('"').to_string();
    if expanded.is_empty() {
        return None;
    }
    for prefix in ["$(SRCROOT)/", "${SRCROOT}/", "$(PROJECT_DIR)/", "${PROJECT_DIR}/"] {
        if let Some(rest) = expanded.strip_prefix(prefix) {
            expanded = rest.to_string();
            break;
        }
    }
    if let Some(target) = target_name {
        expanded = expanded.replace("$(TARGET_NAME)", target).replace("${TARGET_NAME}", target);
    }
    if let Some(product) = product_name.or(target_name) {
        expanded = expanded.replace("$(PRODUCT_NAME)", product).replace("${PRODUCT_NAME}", product);
    }
    if expanded.contains("$(") || expanded.contains("${") || Path::new(&expanded).is_absolute() {
        return None;
    }
    join_rel(project_dir, &expanded)
}

fn extract_pbxproj_info_plists(cache: &ResourceCache, plist: &crate::plist::Value, parent_dir: &str) -> Vec<String> {
    let Some(objects) = plist.get("objects").and_then(crate::plist::Value::as_dict) else {
        return Vec::new();
    };
    let project_dir = plist
        .get("rootObject")
        .and_then(crate::plist::Value::as_str)
        .and_then(|id| objects.get(id))
        .and_then(|root| root.get("projectDirPath"))
        .and_then(crate::plist::Value::as_str)
        .and_then(|dir| if dir.is_empty() { Some(parent_dir.to_string()) } else { join_rel(parent_dir, dir) })
        .unwrap_or_else(|| parent_dir.to_string());

    // Build parent map for resolving PBXGroup/PBXFileReference paths
    let mut parents: HashMap<&str, &str> = HashMap::new();
    for (id, obj) in objects {
        if let Some(children) = obj.get("children").and_then(crate::plist::Value::as_array) {
            for child in children {
                if let Some(child_id) = child.as_str() {
                    parents.insert(child_id, id.as_str());
                }
            }
        }
    }

    // Map XCBuildConfiguration ID -> owning target name (if any)
    let mut config_target: HashMap<&str, &str> = HashMap::new();
    for obj in objects.values() {
        if obj.get("isa").and_then(crate::plist::Value::as_str) != Some("PBXNativeTarget") {
            continue;
        }
        let Some(target_name) = obj.get("name").and_then(crate::plist::Value::as_str) else { continue };
        let Some(list_id) = obj.get("buildConfigurationList").and_then(crate::plist::Value::as_str) else { continue };
        let Some(list_obj) = objects.get(list_id) else { continue };
        let Some(cfgs) = list_obj.get("buildConfigurations").and_then(crate::plist::Value::as_array) else { continue };
        for cfg in cfgs {
            if let Some(cfg_id) = cfg.as_str() {
                config_target.insert(cfg_id, target_name);
            }
        }
    }

    let mut out = Vec::new();
    for (id, obj) in objects {
        if obj.get("isa").and_then(crate::plist::Value::as_str) != Some("XCBuildConfiguration") {
            continue;
        }
        let target_name = config_target.get(id.as_str()).copied();
        let build_settings = obj.get("buildSettings").and_then(crate::plist::Value::as_dict);
        let product_name = build_settings
            .and_then(|s| s.get("PRODUCT_NAME"))
            .and_then(crate::plist::Value::as_str)
            .filter(|v| !v.contains("$(") && !v.contains("${"));

        if let Some(settings) = build_settings {
            for (key, value) in settings {
                if (key == "INFOPLIST_FILE" || key.starts_with("INFOPLIST_FILE["))
                    && let Some(raw) = value.as_str()
                    && let Some(path) = expand_xcode_path(raw, &project_dir, target_name, product_name)
                {
                    out.push(path);
                }
            }
        }

        let xcconfig_rel = obj
            .get("baseConfigurationReference")
            .and_then(crate::plist::Value::as_str)
            .and_then(|ref_id| resolve_pbx_path(objects, &parents, ref_id, &project_dir))
            .or_else(|| {
                let anchor = obj.get("baseConfigurationReferenceAnchor").and_then(crate::plist::Value::as_str)?;
                let rel = obj.get("baseConfigurationReferenceRelativePath").and_then(crate::plist::Value::as_str)?;
                let base = resolve_pbx_path(objects, &parents, anchor, &project_dir)?;
                join_rel(&base, rel)
            });

        if let Some(xcconfig_rel) = xcconfig_rel {
            let mut seen = HashSet::new();
            for raw in read_xcconfig_info_plists(cache, &xcconfig_rel, 0, &mut seen) {
                if let Some(path) = expand_xcode_path(&raw, &project_dir, target_name, product_name) {
                    out.push(path);
                }
            }
        }
    }
    out
}

fn resolve_pbx_path(
    objects: &std::collections::BTreeMap<String, crate::plist::Value>,
    parents: &HashMap<&str, &str>,
    id: &str,
    project_dir: &str,
) -> Option<String> {
    let mut chain = Vec::new();
    let mut current = id;
    let mut hops = 0;
    while hops < 32 {
        hops += 1;
        let obj = objects.get(current)?;
        let path = obj.get("path").and_then(crate::plist::Value::as_str).unwrap_or("");
        let source_tree = obj.get("sourceTree").and_then(crate::plist::Value::as_str).unwrap_or("<group>");
        if !path.is_empty() {
            chain.push(path);
        }
        match source_tree {
            "SOURCE_ROOT" => break,
            "<group>" => match parents.get(current) {
                Some(&parent) => current = parent,
                None => break,
            },
            _ => return None,
        }
    }
    chain.reverse();
    let mut acc = project_dir.to_string();
    for segment in chain {
        acc = join_rel(&acc, segment)?;
    }
    (!acc.is_empty()).then_some(acc)
}

fn read_xcconfig_info_plists(
    cache: &ResourceCache,
    rel_path: &str,
    depth: usize,
    seen: &mut HashSet<String>,
) -> Vec<String> {
    if depth >= MAX_XCCONFIG_INCLUDE_DEPTH || !seen.insert(rel_path.to_string()) {
        return Vec::new();
    }
    let Ok(Some(text)) = cache.read_text(rel_path) else {
        return Vec::new();
    };
    let parent_dir = rel_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let line = strip_xcconfig_comment(raw_line).trim();
        if let Some(rest) = line.strip_prefix("#include") {
            let rest = rest.strip_prefix('?').unwrap_or(rest).trim();
            if let Some((included, _)) = rest.strip_prefix('"').and_then(|s| s.split_once('"'))
                && let Some(inc_rel) = join_rel(parent_dir, included)
            {
                out.extend(read_xcconfig_info_plists(cache, &inc_rel, depth + 1, seen));
            }
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else { continue };
        let key = lhs.split('[').next().unwrap_or(lhs).trim();
        if key == "INFOPLIST_FILE" {
            let value = rhs.trim();
            if !value.is_empty() {
                out.push(value.to_string());
            }
        }
    }
    out
}

fn strip_xcconfig_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut quote = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) if b == b'\\' => i += 1,
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'/' && bytes.get(i + 1) == Some(&b'/') && (i == 0 || bytes[i - 1] != b':') => {
                return &line[..i];
            }
            _ => {}
        }
        i += 1;
    }
    line
}

fn extract_xcproj_info_plists(json: &serde_json::Value, parent_dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut collect_settings = |settings: Option<&serde_json::Map<String, serde_json::Value>>, target: Option<&str>| {
        let Some(settings) = settings else { return };
        let product = settings
            .get("PRODUCT_NAME")
            .and_then(serde_json::Value::as_str)
            .filter(|v| !v.contains("$(") && !v.contains("${"));
        for (key, value) in settings {
            if (key == "INFOPLIST_FILE" || key.starts_with("INFOPLIST_FILE["))
                && let Some(raw) = value.as_str()
                && let Some(path) = expand_xcode_path(raw, parent_dir, target, product)
            {
                out.push(path);
            }
        }
    };
    collect_settings(json.get("build-settings").and_then(serde_json::Value::as_object), None);
    if let Some(targets) = json.get("targets").and_then(serde_json::Value::as_array) {
        for target in targets {
            let name = target.get("name").and_then(serde_json::Value::as_str);
            collect_settings(target.get("build-settings").and_then(serde_json::Value::as_object), name);
        }
    }
    out
}

fn normalize_resource_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("resource path must not be empty".to_string());
    }
    if raw.as_bytes().contains(&0) {
        return Err("resource path must not contain a NUL byte".to_string());
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(format!("resource path {raw:?} must be relative to the project root"));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!("resource path {raw:?} must not escape the project root with `..`"));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("resource path {raw:?} must be relative to the project root"));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(format!("resource path {raw:?} must name a file inside the project root"));
    }
    Ok(normalized)
}

fn verify_broken_symlink_stays_inside(link_path: &Path, canonical_root: &Path, raw: &str) -> Result<(), String> {
    let mut current = link_path.to_path_buf();
    for _ in 0..MAX_SYMLINK_HOPS {
        let target = std::fs::read_link(&current).map_err(|error| format!("{raw}: {error}"))?;
        let mut next = if target.is_absolute() {
            PathBuf::new()
        } else {
            let parent = current.parent().unwrap_or(canonical_root);
            std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf())
        };
        for component in target.components() {
            match component {
                Component::RootDir => next.push(Component::RootDir.as_os_str()),
                Component::Prefix(prefix) => next.push(prefix.as_os_str()),
                Component::CurDir => {}
                Component::Normal(part) => next.push(part),
                Component::ParentDir => {
                    if !target.is_absolute() && next == canonical_root {
                        return Err(format!("resource path {raw:?} escapes the project root through a symbolic link"));
                    }
                    if !next.pop() {
                        return Err(format!("resource path {raw:?} escapes the project root through a symbolic link"));
                    }
                }
            }
        }
        if !next.starts_with(canonical_root) {
            return Err(format!("resource path {raw:?} escapes the project root through a symbolic link"));
        }
        match std::fs::symlink_metadata(&next) {
            Ok(meta) if meta.file_type().is_symlink() => {
                current = next;
            }
            Ok(_) => {
                if let Ok(resolved) = std::fs::canonicalize(&next)
                    && !resolved.starts_with(canonical_root)
                {
                    return Err(format!("resource path {raw:?} escapes the project root through a symbolic link"));
                }
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("{raw}: {error}")),
        }
    }
    Err(format!("resource path {raw:?}: too many levels of symbolic links"))
}

fn resolve_confined_path(canonical_root: &Path, normalized: &Path, raw: &str) -> Result<Option<PathBuf>, String> {
    let mut current = canonical_root.to_path_buf();
    for component in normalized.components() {
        let Component::Normal(part) = component else { continue };
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => match std::fs::canonicalize(&current) {
                Ok(resolved) => {
                    if !resolved.starts_with(canonical_root) {
                        return Err(format!("resource path {raw:?} escapes the project root through a symbolic link"));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    verify_broken_symlink_stays_inside(&current, canonical_root, raw)?;
                    return Ok(None);
                }
                Err(error) => return Err(format!("{raw}: {error}")),
            },
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{raw}: {error}")),
        }
    }
    match std::fs::canonicalize(&current) {
        Ok(resolved) => {
            if !resolved.starts_with(canonical_root) || resolved == canonical_root {
                return Err(format!("resource path {raw:?} escapes the project root"));
            }
            Ok(Some(resolved))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{raw}: {error}")),
    }
}

fn read_bounded(path: &Path, raw: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).map_err(|error| format!("{raw}: {error}"))?;
    let meta = file.metadata().map_err(|error| format!("{raw}: {error}"))?;
    if !meta.is_file() {
        return Err(format!("{raw}: not a regular file"));
    }
    if meta.len() > MAX_RESOURCE_BYTES {
        return Err(format!("{raw}: file size ({} bytes) exceeds the {MAX_RESOURCE_BYTES} byte limit", meta.len()));
    }
    let capacity = usize::try_from(meta.len()).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    file.take(MAX_RESOURCE_BYTES + 1).read_to_end(&mut bytes).map_err(|error| format!("{raw}: {error}"))?;
    if bytes.len() as u64 > MAX_RESOURCE_BYTES {
        return Err(format!("{raw}: file size exceeds the {MAX_RESOURCE_BYTES} byte limit"));
    }
    Ok(bytes)
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("regula-resources-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resourceCache_AcrossRepeatedReadsAndDiscovery_ReadsEachFileOnce() {
        let root = temp_root("single-read");
        std::fs::create_dir_all(root.join("Resources")).unwrap();
        std::fs::create_dir_all(root.join("App")).unwrap();
        std::fs::write(root.join("Resources/Localizable.xcstrings"), r#"{"sourceLanguage":"en","strings":{}}"#)
            .unwrap();
        std::fs::write(root.join("App/Info.plist"), "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n")
            .unwrap();

        let cache = ResourceCache::new(root.clone());
        let first = cache.discovered();
        let second = cache.discovered();
        assert_eq!(first.xcstrings, vec!["Resources/Localizable.xcstrings"]);
        assert_eq!(second.info_plists, vec!["App/Info.plist"]);

        for _ in 0..5 {
            assert!(cache.read_json("Resources/Localizable.xcstrings").unwrap().is_some());
            assert!(cache.read_plist("./App/Info.plist").unwrap().is_some());
        }
        assert_eq!(cache.disk_reads(), 2);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resourceCache_WithXcconfigIncludeAndEscapeAttempt_ResolvesInsideAndIgnoresOutside() {
        let root = temp_root("xcconfig-include");
        std::fs::create_dir_all(root.join("App.xcodeproj")).unwrap();
        std::fs::create_dir_all(root.join("Config")).unwrap();
        std::fs::write(
            root.join("App.xcodeproj/project.pbxproj"),
            r#"{
                objects = {
                    F1 = { isa = PBXFileReference; path = "Config/Main.xcconfig"; sourceTree = "<group>"; };
                    C1 = { isa = XCBuildConfiguration; baseConfigurationReference = F1; buildSettings = {}; name = Release; };
                };
            }"#,
        )
        .unwrap();
        std::fs::write(root.join("Config/Main.xcconfig"), "#include \"Base.xcconfig\"\n").unwrap();
        std::fs::write(
            root.join("Config/Base.xcconfig"),
            "INFOPLIST_FILE = $(SRCROOT)/Config/AppCustom.plist\nINFOPLIST_FILE[sdk=*] = ../outside.plist\n",
        )
        .unwrap();
        std::fs::write(
            root.join("Config/AppCustom.plist"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();

        let cache = ResourceCache::new(root.clone());
        let found = cache.discovered();
        assert_eq!(found.info_plists, vec!["Config/AppCustom.plist"]);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn discoveredXcstrings_WithXcodeProject_SkipsPbxprojReadsUntilDiscoveredIsCalled() {
        let root = temp_root("xcstrings-skips-pbxproj");
        std::fs::create_dir_all(root.join("App.xcodeproj")).unwrap();
        std::fs::create_dir_all(root.join("Resources")).unwrap();
        std::fs::create_dir_all(root.join("Config")).unwrap();
        std::fs::write(root.join("Resources/Localizable.xcstrings"), r#"{"sourceLanguage":"en","strings":{}}"#)
            .unwrap();
        std::fs::write(
            root.join("App.xcodeproj/project.pbxproj"),
            r#"{
                objects = {
                    C1 = { isa = XCBuildConfiguration; buildSettings = { INFOPLIST_FILE = "Config/Custom.plist"; }; name = Release; };
                };
            }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("Config/Custom.plist"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();

        let cache = ResourceCache::new(root.clone());
        assert_eq!(cache.discovered_xcstrings(), ["Resources/Localizable.xcstrings"]);
        assert_eq!(cache.disk_reads(), 0);

        let found = cache.discovered();
        assert_eq!(found.info_plists, vec!["Config/Custom.plist"]);
        assert_eq!(cache.disk_reads(), 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn discoveredXcprivacies_WithXcodeProject_SkipsPbxprojReadsUntilDiscoveredIsCalled() {
        let root = temp_root("xcprivacies-skips-pbxproj");
        std::fs::create_dir_all(root.join("App.xcodeproj")).unwrap();
        std::fs::create_dir_all(root.join("App")).unwrap();
        std::fs::create_dir_all(root.join("Config")).unwrap();
        std::fs::write(
            root.join("App/PrivacyInfo.xcprivacy"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        std::fs::write(
            root.join("App.xcodeproj/project.pbxproj"),
            r#"{
                objects = {
                    C1 = { isa = XCBuildConfiguration; buildSettings = { INFOPLIST_FILE = "Config/Custom.plist"; }; name = Release; };
                };
            }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("Config/Custom.plist"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();

        let cache = ResourceCache::new(root.clone());
        assert_eq!(cache.discovered_xcprivacies(), ["App/PrivacyInfo.xcprivacy"]);
        assert_eq!(cache.disk_reads(), 0);

        let found = cache.discovered();
        assert_eq!(found.xcprivacies, vec!["App/PrivacyInfo.xcprivacy"]);
        assert_eq!(found.info_plists, vec!["Config/Custom.plist"]);
        assert_eq!(cache.disk_reads(), 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn discoveredXcstrings_WithSymlinkedSubtreeAndLoop_VisitsEachCanonicalDirectoryOnce() {
        let root = temp_root("symlink-subtree-loop");
        std::fs::create_dir_all(root.join("Real/Nested")).unwrap();
        std::fs::write(root.join("Real/Nested/Localizable.xcstrings"), r#"{"sourceLanguage":"en","strings":{}}"#)
            .unwrap();
        std::os::unix::fs::symlink(root.join("Real"), root.join("Alias")).unwrap();
        std::os::unix::fs::symlink(root.join("Real/Nested"), root.join("Real/Nested/Loop")).unwrap();

        let cache = ResourceCache::new(root.clone());
        let found = cache.discovered_xcstrings();
        assert_eq!(found.len(), 1, "{found:?}");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resourceCache_SkipsSourcePackagesDuringDiscovery() {
        let root = temp_root("skip-source-packages");
        std::fs::create_dir_all(root.join("SourcePackages/checkouts/Pkg")).unwrap();
        std::fs::create_dir_all(root.join("App")).unwrap();
        std::fs::write(
            root.join("SourcePackages/checkouts/Pkg/PrivacyInfo.xcprivacy"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        std::fs::write(
            root.join("SourcePackages/checkouts/Pkg/Localizable.xcstrings"),
            r#"{"sourceLanguage":"en","strings":{}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("SourcePackages/checkouts/Pkg/Info.plist"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        std::fs::write(
            root.join("App/PrivacyInfo.xcprivacy"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();

        let cache = ResourceCache::new(root.clone());
        let found = cache.discovered();
        assert_eq!(found.xcprivacies, vec!["App/PrivacyInfo.xcprivacy"]);
        assert!(found.xcstrings.is_empty(), "{:?}", found.xcstrings);
        assert!(found.info_plists.is_empty(), "{:?}", found.info_plists);

        let _ = std::fs::remove_dir_all(root);
    }
}
