use crate::glob::{Glob, compile};
use crate::limits::LuaLimits;
use crate::norm::{Autocorrect, Group, Options, Severity};
use crate::obsolete::{self, Lookup};
use crate::project::{self, Layout, Package, Seed};
use crate::syntax::{LanguageMode, SourceFile};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const FILE_NAME: &str = "regula.toml";

type Origins = BTreeMap<String, Vec<PathBuf>>;

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    root: Option<String>,
    include: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
    builtins: Option<bool>,
    follow_symlinks: Option<toml::Value>,
    docs_url: Option<toml::Value>,
    pending_norms: Option<String>,
    generated: Option<toml::Value>,
    swift_version: Option<toml::Value>,
    #[serde(default)]
    lua: Vec<String>,
    lua_timeout: Option<toml::Value>,
    lua_max_memory: Option<toml::Value>,
    inherit_mode: Option<toml::Value>,
    #[serde(default)]
    norms: BTreeMap<String, toml::Table>,
    #[serde(default)]
    groups: toml::Table,
    #[serde(default)]
    overrides: Vec<toml::Table>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InheritMode {
    pub merge: Vec<String>,
    pub override_: Vec<String>,
}

impl InheritMode {
    fn read(value: Option<&toml::Value>, at: &str) -> Result<Self, String> {
        let Some(value) = value else { return Ok(Self::default()) };
        let error = || format!("{at}inherit_mode takes {{ merge = [keys], override = [keys] }}");
        let table = value.as_table().ok_or_else(error)?;
        let mut mode = Self::default();
        for (key, keys) in table {
            let keys = keys
                .as_array()
                .and_then(|items| {
                    items.iter().map(|item| item.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()
                })
                .ok_or_else(error)?;
            match key.as_str() {
                "merge" => mode.merge = keys,
                "override" => mode.override_ = keys,
                _ => return Err(error()),
            }
        }
        Ok(mode)
    }

    pub(crate) fn merges(&self, key: &str) -> bool {
        self.merge.iter().any(|known| known == key)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct NormSettings {
    pub enabled: Option<bool>,
    pub severity: Option<Severity>,
    pub include: Option<Vec<Glob>>,
    pub exclude: Vec<Glob>,
    pub options: Options,
    pub inherit_mode: InheritMode,
    pub fix: Option<Autocorrect>,
}

impl NormSettings {
    fn read(table: toml::Table, at: &str, in_override: bool) -> Result<Self, String> {
        let mut settings = Self::default();
        for (key, value) in table {
            match key.as_str() {
                "enabled" => {
                    settings.enabled =
                        Some(value.as_bool().ok_or_else(|| format!("{at}.enabled takes true or false"))?);
                }
                "severity" => {
                    let text = value.as_str().unwrap_or("");
                    settings.severity = Some(
                        Severity::parse_setting(text)
                            .ok_or_else(|| format!("{at}.severity takes \"info\", \"warning\" or \"error\""))?,
                    );
                }
                "fix" => {
                    let text = value.as_str().unwrap_or("");
                    settings.fix = Some(
                        Autocorrect::parse(text)
                            .ok_or_else(|| format!("{at}.fix takes \"none\", \"safe\" or \"unsafe\""))?,
                    );
                }
                "include" | "exclude" | "inherit_mode" if in_override => {
                    return Err(format!("{at}.{key} is not taken in an override; its files say where it applies"));
                }
                "include" => settings.include = Some(compile(&string_list(at, &key, &value)?)?),
                "exclude" => settings.exclude = compile(&string_list(at, &key, &value)?)?,
                "inherit_mode" => settings.inherit_mode = InheritMode::read(Some(&value), &format!("{at}."))?,
                _ => {
                    settings.options.values.insert(key, value);
                }
            }
        }
        Ok(settings)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GroupSettings {
    pub enabled: Option<bool>,
    pub severity: Option<Severity>,
}

type Groups = BTreeMap<Group, GroupSettings>;

fn read_groups(table: toml::Table, at: &str) -> Result<Groups, String> {
    let mut groups = Groups::new();
    for (name, settings) in table {
        let place = format!("{at}groups.{name}");
        let group = Group::parse(&name)
            .ok_or_else(|| format!("{place}: regula has no group {name:?}; the groups are {}", Group::names()))?;
        let toml::Value::Table(settings) = settings else {
            return Err(format!("{place} takes a table of settings"));
        };
        let mut read = GroupSettings::default();
        for (key, value) in settings {
            match key.as_str() {
                "enabled" => {
                    read.enabled = Some(value.as_bool().ok_or_else(|| format!("{place}.enabled takes true or false"))?);
                }
                "severity" => {
                    let text = value.as_str().unwrap_or("");
                    read.severity = Some(
                        Severity::parse_setting(text)
                            .ok_or_else(|| format!("{place}.severity takes \"info\", \"warning\" or \"error\""))?,
                    );
                }
                _ => {
                    return Err(format!(
                        "{place}.{key} is not a setting of a group; a group takes enabled and severity"
                    ));
                }
            }
        }
        groups.insert(group, read);
    }
    Ok(groups)
}

#[derive(Debug)]
pub(crate) struct Override {
    pub files: Vec<Glob>,
    pub groups: Groups,
    pub norms: BTreeMap<String, NormSettings>,
}

impl Override {
    fn read(index: usize, table: toml::Table) -> Result<Self, String> {
        let at = format!("overrides[{index}]");
        let mut files = None;
        let mut groups = Groups::new();
        let mut norms = BTreeMap::new();
        for (key, value) in table {
            match (key.as_str(), value) {
                ("files", value) => {
                    let patterns = string_list(&at, "files", &value)?;
                    files = Some(compile(&patterns).map_err(|error| format!("{at}.files: {error}"))?);
                }
                ("groups", toml::Value::Table(table)) => groups = read_groups(table, &format!("{at}."))?,
                ("norms", toml::Value::Table(table)) => {
                    for (id, settings) in table {
                        let toml::Value::Table(settings) = settings else {
                            return Err(format!("{at}.norms.{id} takes a table of settings"));
                        };
                        let settings = NormSettings::read(settings, &format!("{at}.norms.{id}"), true)?;
                        norms.insert(id, settings);
                    }
                }
                ("groups" | "norms", _) => return Err(format!("{at}.{key} takes a table")),
                (other, _) => {
                    return Err(format!(
                        "{at}.{other} is not a setting of an override; it takes files, groups and norms"
                    ));
                }
            }
        }
        let files = files.ok_or_else(|| format!("{at} takes files, a list of patterns"))?;
        Ok(Self { files, groups, norms })
    }
}

#[derive(Debug)]
pub struct Config {
    pub(crate) root: PathBuf,
    pub(crate) include: Vec<Glob>,
    pub(crate) exclude: Vec<Glob>,
    pub(crate) builtins: bool,
    pub(crate) follow_symlinks: bool,
    pub(crate) docs_url: String,
    pub(crate) pending_norms: Option<bool>,
    pub(crate) lua: Vec<PathBuf>,
    pub(crate) lua_limits: LuaLimits,
    resources: std::sync::OnceLock<std::sync::Arc<crate::resources::ResourceCache>>,
    pub(crate) norms: BTreeMap<String, NormSettings>,
    pub(crate) groups: Groups,
    pub(crate) overrides: Vec<Override>,
    pub(crate) file: Option<PathBuf>,
    pub(crate) inherit_mode: InheritMode,
    pub(crate) generated: Vec<String>,
    pub(crate) language_mode: LanguageMode,
    pub(crate) language_mode_set: bool,
    pub(crate) seed: Seed,
    pub(crate) warnings: Vec<String>,
    origins: Origins,
}

impl Config {
    pub fn load(path: Option<&Path>, start: &Path) -> Result<Self, String> {
        Self::load_skipping(path, start, None)
    }

    pub(crate) fn find(path: Option<&Path>, start: &Path) -> Option<PathBuf> {
        match path {
            Some(path) => Some(path.to_path_buf()),
            None => start.ancestors().map(|directory| directory.join(FILE_NAME)).find(|candidate| candidate.is_file()),
        }
    }

    pub(crate) fn load_skipping(path: Option<&Path>, start: &Path, skip: Option<&Path>) -> Result<Self, String> {
        let Some(file) = Self::find(path, start) else {
            return Self::from_raw(
                RawConfig::default(),
                start.to_path_buf(),
                start.to_path_buf(),
                None,
                &Origins::new(),
            );
        };
        let mut loading = Loading::default();
        let (table, origins) = load_table(&file, skip, &mut loading)?;
        let raw: RawConfig =
            toml::Value::Table(table).try_into().map_err(|error| format!("{}: {error}", file.display()))?;
        let directory = file.parent().map_or_else(|| start.to_path_buf(), Path::to_path_buf);
        let directory = if directory.as_os_str().is_empty() { PathBuf::from(".") } else { directory };
        let root = match &raw.root {
            Some(root) => directory.join(root),
            None => directory.clone(),
        };
        let mut config = Self::from_raw(raw, root, directory, Some(file), &origins)?;
        config.origins = origins;
        config.warnings = loading.warnings;
        Ok(config)
    }

    pub(crate) fn origin(&self, key: &str) -> Option<String> {
        let files = self.origins.get(key)?;
        let directory =
            self.file.as_ref().and_then(|file| std::fs::canonicalize(file).ok()?.parent().map(Path::to_path_buf));
        let shown: Vec<String> = files
            .iter()
            .map(|file| {
                directory
                    .as_ref()
                    .and_then(|directory| file.strip_prefix(directory).ok())
                    .unwrap_or(file)
                    .display()
                    .to_string()
            })
            .collect();
        Some(shown.join(" + "))
    }

    pub(crate) fn written_in(&self, key: &str) -> String {
        let nested = format!("{key}.");
        let name = if self.origins.contains_key(key) {
            Some(key)
        } else {
            self.origins.keys().map(String::as_str).find(|name| name.starts_with(&nested))
        };
        name.and_then(|name| self.origin(name))
            .or_else(|| self.file.as_ref()?.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_else(|| FILE_NAME.to_string())
    }

    fn from_raw(
        raw: RawConfig,
        root: PathBuf,
        directory: PathBuf,
        file: Option<PathBuf>,
        origins: &Origins,
    ) -> Result<Self, String> {
        let base = std::fs::canonicalize(&directory).ok();
        let located = |key: &str| {
            let prefix = format!("{key}.");
            let written = origins
                .get(key)
                .or_else(|| origins.iter().find(|(name, _)| name.starts_with(&prefix)).map(|(_, files)| files));
            let shown = written.and_then(|files| files.last()).map(|file| {
                base.as_ref().and_then(|base| file.strip_prefix(base).ok()).unwrap_or(file).display().to_string()
            });
            move |message: String| match &shown {
                Some(file) => format!("{file}: {message}"),
                None => message,
            }
        };
        let inherit_mode = InheritMode::read(raw.inherit_mode.as_ref(), "").map_err(located("inherit_mode"))?;
        let with_default = |key: &str, configured: Option<Vec<String>>, default: &[&str]| {
            let default: Vec<String> = default.iter().map(|item| item.to_string()).collect();
            match configured {
                None => default,
                Some(configured) if should_union(&[&inherit_mode], key) => {
                    let mut merged = default;
                    for item in configured {
                        if !merged.contains(&item) {
                            merged.push(item);
                        }
                    }
                    merged
                }
                Some(configured) => configured,
            }
        };
        let include = with_default("include", raw.include, &["**/*.swift"]);
        if include.is_empty() {
            return Err(located("include")(
                "include is empty, so no file would be checked; list at least one pattern".to_string(),
            ));
        }
        let include = compile(&include).map_err(located("include"))?;
        let exclude = compile(&with_default("exclude", raw.exclude, &[".build/**", "**/.build/**"]))
            .map_err(located("exclude"))?;
        let builtins = raw.builtins.unwrap_or(true);
        let follow_symlinks = match raw.follow_symlinks {
            None => true,
            Some(toml::Value::Boolean(value)) => value,
            Some(_) => return Err(located("follow_symlinks")("follow_symlinks takes true or false".to_string())),
        };
        let pending_norms = match raw.pending_norms.as_deref() {
            None => None,
            Some("enable") => Some(true),
            Some("disable") => Some(false),
            Some(_) => {
                return Err(located("pending_norms")("pending_norms takes \"enable\" or \"disable\"".to_string()));
            }
        };
        let generated = generated_setting(raw.generated.as_ref()).map_err(located("generated"))?;
        let language_mode_set = raw.swift_version.is_some();
        let (language_mode, seed) = match raw.swift_version.as_ref() {
            Some(value) => (language_mode_setting(value).map_err(located("swift_version"))?, Seed::default()),
            None => detect_language_mode(&root),
        };
        let lua = raw.lua.iter().map(|path| directory.join(path)).collect();
        let docs_url = match raw.docs_url {
            None => crate::docs::BASE_URL.to_string(),
            Some(toml::Value::String(url)) if !url.is_empty() => url,
            Some(_) => {
                return Err(located("docs_url")(
                    "docs_url takes the address of the page that documents the norms".to_string(),
                ));
            }
        };
        let lua_limits = LuaLimits::new(
            lua_timeout_setting(raw.lua_timeout.as_ref()).map_err(located("lua_timeout"))?,
            lua_memory_setting(raw.lua_max_memory.as_ref()).map_err(located("lua_max_memory"))?,
        );
        let mut norms = BTreeMap::new();
        for (id, table) in raw.norms {
            let key = format!("norms.{id}");
            let settings = NormSettings::read(table, &key, false).map_err(located(&key))?;
            norms.insert(id, settings);
        }
        let groups = read_groups(raw.groups, "").map_err(located("groups"))?;
        let overrides = raw
            .overrides
            .into_iter()
            .enumerate()
            .map(|(index, table)| Override::read(index, table))
            .collect::<Result<_, _>>()
            .map_err(located("overrides"))?;
        Ok(Self {
            root,
            include,
            exclude,
            builtins,
            follow_symlinks,
            docs_url,
            pending_norms,
            lua,
            lua_limits,
            resources: std::sync::OnceLock::new(),
            norms,
            groups,
            overrides,
            file,
            inherit_mode,
            generated,
            language_mode,
            language_mode_set,
            seed,
            warnings: Vec::new(),
            origins: Origins::new(),
        })
    }

    pub(crate) fn resources(&self) -> std::sync::Arc<crate::resources::ResourceCache> {
        std::sync::Arc::clone(
            self.resources.get_or_init(|| std::sync::Arc::new(crate::resources::ResourceCache::new(self.root.clone()))),
        )
    }

    pub(crate) fn lua_resources(&self) -> std::sync::Arc<crate::resources::ResourceCache> {
        self.resources()
    }

    pub(crate) fn merges_default(&self, id: &str, key: &str) -> bool {
        let norm_mode = self.norms.get(id).map(|settings| &settings.inherit_mode);
        let modes: Vec<&InheritMode> = norm_mode.into_iter().chain([&self.inherit_mode]).collect();
        should_union(&modes, key)
    }
}

fn generated_setting(value: Option<&toml::Value>) -> Result<Vec<String>, String> {
    let error = || {
        "generated takes \"check\" or a list of the comment texts that mark a file as generated, such as [\"Generated using SwiftGen\"]"
            .to_string()
    };
    match value {
        None => Ok(Vec::new()),
        Some(toml::Value::String(text)) if text == "check" => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                toml::Value::String(text) if !text.trim().is_empty() => Ok(text.trim().to_lowercase()),
                _ => Err(error()),
            })
            .collect(),
        Some(_) => Err(error()),
    }
}

fn lua_timeout_setting(value: Option<&toml::Value>) -> Result<Option<Duration>, String> {
    let error = || "lua_timeout takes a number of seconds, 0 or more; 0 turns the limit off".to_string();
    let seconds = match value {
        None => return Ok(LuaLimits::default().timeout),
        Some(toml::Value::Integer(number)) => *number as f64,
        Some(toml::Value::Float(number)) => *number,
        Some(_) => return Err(error()),
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(error());
    }
    if seconds == 0.0 {
        return Ok(None);
    }
    Duration::try_from_secs_f64(seconds).map(Some).map_err(|_| error())
}

fn lua_memory_setting(value: Option<&toml::Value>) -> Result<Option<usize>, String> {
    let error = || "lua_max_memory takes a whole number of MiB, 0 or more; 0 turns the limit off".to_string();
    match value {
        None => Ok(LuaLimits::default().memory),
        Some(toml::Value::Integer(0)) => Ok(None),
        Some(toml::Value::Integer(number)) if *number < 0 => Err(error()),
        Some(toml::Value::Integer(number)) => usize::try_from(*number)
            .ok()
            .and_then(|mebibytes| mebibytes.checked_mul(crate::limits::MIB))
            .map(Some)
            .ok_or_else(|| format!("lua_max_memory is {number} MiB, more than this machine can address")),
        Some(_) => Err(error()),
    }
}

use project::mode_of_major;

fn language_mode_setting(value: &toml::Value) -> Result<LanguageMode, String> {
    let major = match value {
        toml::Value::Integer(number) => u64::try_from(*number).ok(),
        toml::Value::Float(number) if number.is_finite() && *number >= 0.0 => Some(number.trunc() as u64),
        toml::Value::String(text) => project::major(text),
        _ => None,
    };
    major
        .filter(|major| *major >= 4)
        .map(mode_of_major)
        .ok_or_else(|| "swift_version takes a Swift language mode, such as 5 or 6".to_string())
}

fn detect_language_mode(root: &Path) -> (LanguageMode, Seed) {
    if let Ok(manifest) = std::fs::read_to_string(root.join("Package.swift")) {
        let file = SourceFile::parse("Package.swift", manifest);
        let package = Package::read(&file);
        let versions = project::read_version_manifests_in(root);
        return (package_language_mode_of(&package, &versions), Seed::of_package(package, versions, file));
    }
    let Ok(entries) = std::fs::read_dir(root) else { return (LanguageMode::Unknown, Seed::default()) };
    let mut seeded = Vec::new();
    for entry in entries.flatten() {
        let project = entry.path();
        if project.extension().is_none_or(|extension| extension != "xcodeproj") {
            continue;
        }
        let path = project::xcode_manifest(&project);
        let layout = Layout::read_xcode("", &path);
        seeded.push((path, layout));
    }
    let mut found = None;
    let layouts = seeded.iter().filter_map(|(_, read)| read.as_ref().ok());
    for mode in layouts.flat_map(Layout::modes).flatten() {
        if mode == LanguageMode::Unknown || found.is_some_and(|found| found != mode) {
            found = Some(LanguageMode::Unknown);
            break;
        }
        found = Some(mode);
    }
    (found.unwrap_or(LanguageMode::Unknown), Seed::of_xcode(seeded))
}

pub(crate) fn package_language_mode_of(package: &Package, versions: &[Package]) -> LanguageMode {
    versions.iter().fold(package_language_mode(package), |mode, version| mode.and(package_language_mode(version)))
}

pub(crate) fn package_language_mode(package: &Package) -> LanguageMode {
    let mode = |version: Option<&str>| version.and_then(project::major).map(mode_of_major);
    let Some(found) = mode(package.swift_version.as_deref()) else { return LanguageMode::Unknown };
    let mut versions = package
        .targets()
        .map(|target| target.swift_version.as_deref())
        .chain(package.unattributed_versions.iter().map(Option::as_deref));
    if !versions.all(|version| mode(version) == Some(found)) {
        return LanguageMode::Unknown;
    }
    let mut modes = package.target_modes();
    let Some(first) = modes.next() else {
        let shared = if package.unattributed_regex { None } else { Some(false) };
        return project::with_regex(found, shared).unwrap_or(LanguageMode::Unknown);
    };
    if modes.all(|mode| mode == first) { first } else { LanguageMode::Unknown }
}

pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    let resolve = |path: &Path| {
        let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::canonicalize(parent).ok().map(|parent| parent.join(path.file_name().unwrap_or_default()))
    };
    match (resolve(a), resolve(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[derive(Default)]
struct Loading {
    stack: Vec<PathBuf>,
    warnings: Vec<String>,
}

fn rename_norms(table: &mut toml::Table, place: &str, warnings: &mut Vec<String>) -> Result<(), String> {
    let Some(toml::Value::Table(norms)) = table.get_mut("norms") else { return Ok(()) };
    let ids: Vec<String> = norms.keys().cloned().collect();
    for id in ids {
        match obsolete::NORMS.lookup(&id) {
            Lookup::Current => {}
            Lookup::Renamed(new) => {
                warnings.push(obsolete::Table::renamed_warning(&id, new, place));
                if let Some(settings) = norms.remove(&id)
                    && !norms.contains_key(new)
                {
                    norms.insert(new.to_string(), settings);
                }
            }
            Lookup::Removed(reason) => return Err(obsolete::Table::removed_error(&id, reason, place)),
        }
    }
    for (id, settings) in norms.iter_mut() {
        if let toml::Value::Table(settings) = settings {
            obsolete::rename_options(id, settings, place, warnings);
        }
    }
    Ok(())
}

fn own_origins(table: &toml::Table, file: &Path) -> Origins {
    let mut origins = Origins::new();
    for (key, value) in table {
        match (key.as_str(), value) {
            ("norms" | "groups", toml::Value::Table(norms)) => {
                for (id, settings) in norms {
                    if let toml::Value::Table(settings) = settings {
                        for name in settings.keys() {
                            origins.insert(format!("{key}.{id}.{name}"), vec![file.to_path_buf()]);
                        }
                    }
                }
            }
            ("include" | "exclude", toml::Value::Array(patterns)) => {
                origins.insert(key.clone(), vec![file.to_path_buf()]);
                for pattern in patterns.iter().filter_map(toml::Value::as_str) {
                    origins.insert(format!("{key}.{pattern}"), vec![file.to_path_buf()]);
                }
            }
            _ => {
                origins.insert(key.clone(), vec![file.to_path_buf()]);
            }
        }
    }
    origins
}

fn take(origins: &mut Origins, derived: &Origins, key: &str, union: bool) {
    let covered = |name: &str| name == key || name.strip_prefix(key).is_some_and(|rest| rest.starts_with('.'));
    if !union {
        origins.retain(|name, _| !covered(name));
    }
    for (name, files) in derived.iter().filter(|(name, _)| covered(name)) {
        let entry = origins.entry(name.clone()).or_default();
        for file in files {
            if !entry.contains(file) {
                entry.push(file.clone());
            }
        }
    }
}

fn load_table(file: &Path, skip: Option<&Path>, loading: &mut Loading) -> Result<(toml::Table, Origins), String> {
    let canonical = std::fs::canonicalize(file).map_err(|error| format!("{}: {error}", file.display()))?;
    if let Some(at) = loading.stack.iter().position(|seen| *seen == canonical) {
        let chain: Vec<String> =
            loading.stack[at..].iter().chain([&canonical]).map(|path| path.display().to_string()).collect();
        return Err(format!("inherit makes a cycle: {}", chain.join(" -> ")));
    }
    let text = std::fs::read_to_string(&canonical).map_err(|error| format!("{}: {error}", file.display()))?;
    let mut table: toml::Table = toml::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    rename_norms(&mut table, &file.display().to_string(), &mut loading.warnings)?;
    if let Some(toml::Value::Array(overrides)) = table.get_mut("overrides") {
        for (index, entry) in overrides.iter_mut().enumerate() {
            if let toml::Value::Table(entry) = entry {
                let place = format!("{} overrides[{index}]", file.display());
                rename_norms(entry, &place, &mut loading.warnings)?;
            }
        }
    }
    let directory = canonical.parent().map_or_default(Path::to_path_buf);
    let resolve = |text: &str| directory.join(text).to_string_lossy().to_string();
    if let Some(toml::Value::String(root)) = table.get("root") {
        let root = resolve(root);
        table.insert("root".to_string(), toml::Value::String(root));
    }
    if let Some(toml::Value::Array(items)) = table.get_mut("lua") {
        for item in items.iter_mut() {
            if let toml::Value::String(path) = item {
                *path = resolve(path);
            }
        }
    }
    let inherit = match table.remove("inherit") {
        None => Vec::new(),
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("{}: inherit takes a list of file paths", file.display()))?,
        Some(_) => return Err(format!("{}: inherit takes a list of file paths", file.display())),
    };
    let root_mode = InheritMode::read(table.get("inherit_mode"), &format!("{}: ", file.display()))?;
    let own = own_origins(&table, &canonical);
    loading.stack.push(canonical);
    let mut merged = toml::Table::new();
    let mut origins = Origins::new();
    for entry in inherit {
        let path = directory.join(&entry);
        if skip.is_some_and(|skip| same_file(skip, &path)) {
            continue;
        }
        if !path.is_file() {
            return Err(format!("{}: inherit names {entry:?}, which is not a file", file.display()));
        }
        let (parent, parent_origins) = load_table(&path, skip, loading)?;
        merge(&mut merged, parent, &root_mode, &mut origins, &parent_origins)?;
    }
    loading.stack.pop();
    merge(&mut merged, table, &root_mode, &mut origins, &own)?;
    Ok((merged, origins))
}

fn merge(
    base: &mut toml::Table,
    derived: toml::Table,
    root_mode: &InheritMode,
    origins: &mut Origins,
    derived_origins: &Origins,
) -> Result<(), String> {
    for (key, value) in derived {
        match (key.as_str(), base.get_mut(&key), value) {
            ("norms" | "groups", Some(toml::Value::Table(base_norms)), toml::Value::Table(derived_norms)) => {
                for (id, settings) in derived_norms {
                    let at = format!("{key}.{id}");
                    match (base_norms.get_mut(&id), settings) {
                        (Some(toml::Value::Table(base_settings)), toml::Value::Table(derived_settings)) => {
                            let prefix = format!("{at}.");
                            let derived_mode = InheritMode::read(derived_settings.get("inherit_mode"), &prefix)?;
                            let base_mode = InheritMode::read(base_settings.get("inherit_mode"), &prefix)?;
                            let modes = [&derived_mode, &base_mode, root_mode];
                            merge_norm(base_settings, derived_settings, &modes, &at, origins, derived_origins);
                        }
                        (_, settings) => {
                            take(origins, derived_origins, &at, false);
                            base_norms.insert(id, settings);
                        }
                    }
                }
            }
            ("lua" | "overrides", Some(toml::Value::Array(base_items)), toml::Value::Array(derived_items)) => {
                take(origins, derived_origins, &key, true);
                union(base_items, derived_items);
            }
            (_, Some(toml::Value::Array(base_items)), toml::Value::Array(derived_items))
                if should_union(&[root_mode], &key) =>
            {
                take(origins, derived_origins, &key, true);
                union(base_items, derived_items);
            }
            (_, _, value) => {
                take(origins, derived_origins, &key, false);
                base.insert(key, value);
            }
        }
    }
    Ok(())
}

fn should_union(modes: &[&InheritMode], key: &str) -> bool {
    for mode in modes {
        if mode.override_.iter().any(|known| known == key) {
            return false;
        }
        if mode.merges(key) {
            return true;
        }
    }
    false
}

fn merge_norm(
    base: &mut toml::Table,
    derived: toml::Table,
    modes: &[&InheritMode],
    at: &str,
    origins: &mut Origins,
    derived_origins: &Origins,
) {
    for (key, value) in derived {
        let path = format!("{at}.{key}");
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Array(base_items)), toml::Value::Array(derived_items)) if should_union(modes, &key) => {
                take(origins, derived_origins, &path, true);
                union(base_items, derived_items);
            }
            (Some(toml::Value::Table(base_table)), toml::Value::Table(derived_table)) if key != "inherit_mode" => {
                take(origins, derived_origins, &path, true);
                merge_norm(base_table, derived_table, modes, &path, &mut Origins::new(), &Origins::new());
            }
            (_, value) => {
                take(origins, derived_origins, &path, false);
                base.insert(key, value);
            }
        }
    }
}

fn union(base: &mut Vec<toml::Value>, derived: Vec<toml::Value>) {
    for item in derived {
        if !base.contains(&item) {
            base.push(item);
        }
    }
}

fn string_list(at: &str, key: &str, value: &toml::Value) -> Result<Vec<String>, String> {
    let error = || format!("{at}.{key} takes a list of patterns");
    let items = value.as_array().ok_or_else(error)?;
    items.iter().map(|item| item.as_str().map(str::to_string).ok_or_else(error)).collect()
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use std::fmt::Write;

    struct Directory(PathBuf);

    impl Directory {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let path = std::env::temp_dir().join(format!("regula-config-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            for (file, text) in files {
                let file = path.join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            }
            Self(path)
        }

        fn load(&self, file: &str) -> Result<Config, String> {
            Config::load(Some(&self.0.join(file)), &self.0)
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    macro_rules! package_language_modes {
        ($($test:ident: $manifest:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let manifest = $manifest;
                    let package = Package::read(&SourceFile::parse("Package.swift", manifest.to_string()));

                    assert_eq!(package_language_mode(&package), $expected, "{manifest:?}");
                }
            )*
        };
    }

    package_language_modes! {
        packageLanguageMode_WithAnEmptyManifest_IsUnknown: "" => LanguageMode::Unknown,
        packageLanguageMode_WithNoToolsVersion_IsUnknown: "import PackageDescription\n" => LanguageMode::Unknown,
        packageLanguageMode_WithToolsVersion5Dot9_IsSwift5: "// swift-tools-version:5.9\n" => LanguageMode::Swift5,
        packageLanguageMode_WithToolsVersion5Dot10AfterASpace_IsSwift5: "// swift-tools-version: 5.10\n" => LanguageMode::Swift5,
        packageLanguageMode_WithNoSpaceAfterTheSlashes_IsSwift6: "//swift-tools-version:6.0\n" => LanguageMode::Swift6,
        packageLanguageMode_WithToolsVersion6Dot2_IsSwift6: "// swift-tools-version:6.2\n" => LanguageMode::Swift6,
        packageLanguageMode_WithAByteOrderMark_IsSwift6: "\u{feff}// swift-tools-version:6.0\n" => LanguageMode::Swift6,
        packageLanguageMode_WithLanguageModesV5_IsSwift5: "// swift-tools-version:6.0\nlet p = Package(name: \"A\", swiftLanguageModes: [.v5])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithLanguageModesV5AndV6_IsSwift6: "// swift-tools-version:6.0\nlet p = Package(name: \"A\", swiftLanguageModes: [.v5, .v6])\n" => LanguageMode::Swift6,
        packageLanguageMode_WithLanguageModesOnSeparateLines_IsSwift6: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [\n  .v6,\n  .v5,\n])\n" => LanguageMode::Swift6,
        packageLanguageMode_WithLanguageModeVersionSix_IsSwift6: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [.version(\"6\")])\n" => LanguageMode::Swift6,
        packageLanguageMode_WithLanguageModeVersionFive_IsSwift5: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [.version(\"5\")])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithNoLanguageModes_IsSwift6: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [])\n" => LanguageMode::Swift6,
        packageLanguageMode_WithLanguageVersionsV4Dot2AndV5_IsSwift5: "// swift-tools-version:5.9\nlet p = Package(swiftLanguageVersions: [.v4_2, .v5])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithTheModesInALineComment_IsSwift5: "// swift-tools-version:5.9\n// swiftLanguageModes: [.v6]\nlet p = Package(name: \"A\")\n" => LanguageMode::Swift5,
        packageLanguageMode_WithTheModesInABlockComment_IsSwift5: "// swift-tools-version:5.9\n/* swiftLanguageModes: [.v6] */\nlet p = Package(name: \"A\")\n" => LanguageMode::Swift5,
        packageLanguageMode_WithADependencyBeforeTheModes_IsSwift6: "// swift-tools-version:5.9\nlet p = Package(dependencies: [.package(url: \"https://x/y\", from: \"1.0\")], swiftLanguageModes: [.v6])\n" => LanguageMode::Swift6,
        packageLanguageMode_WithTheModesInAString_IsSwift5: "// swift-tools-version:5.9\nlet s = \"swiftLanguageModes: [.v6]\"\n" => LanguageMode::Swift5,
        packageLanguageMode_WithAnEscapedQuoteInAString_IsSwift5: "// swift-tools-version:5.9\nlet s = \"a\\\"b // swiftLanguageModes: [.v6]\"\n" => LanguageMode::Swift5,
        packageLanguageMode_WithNonAsciiBeforeTheModes_IsSwift5: "// swift-tools-version:6.0\nlet é = \"👦🏻\"\nlet p = Package(swiftLanguageModes: [.v5])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithEscapedNonAsciiInAString_IsSwift5: "// swift-tools-version:6.0\nlet s = \"\\é\\👦🏻\"\nlet p = Package(swiftLanguageModes: [.v5])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithAStringEndingInABackslash_IsSwift6: "// swift-tools-version:6.0\nlet s = \"\\" => LanguageMode::Swift6,
        packageLanguageMode_WithAStringEndingInABackslashAndNonAscii_IsSwift6: "// swift-tools-version:6.0\nlet s = \"\\é" => LanguageMode::Swift6,
        packageLanguageMode_WithATargetSettingV6_IsSwift6: "// swift-tools-version:6.0\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.swiftLanguageMode(.v6)])])\n" => LanguageMode::Swift6,
        packageLanguageMode_WithACommentInsideTheModes_IsSwift5: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [.v5 /* six later */])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithAnUnterminatedModeList_IsSwift5: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [.v5\n" => LanguageMode::Swift5,
        packageLanguageMode_WithAnUnterminatedBlockComment_IsSwift6: "// swift-tools-version:6.0\n/* unterminated" => LanguageMode::Swift6,
        packageLanguageMode_WithAnUnterminatedString_IsSwift6: "// swift-tools-version:6.0\nlet s = \"unterminated" => LanguageMode::Swift6,
        packageLanguageMode_WithATargetSettingV5_IsUnknown: "// swift-tools-version:6.0\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.swiftLanguageMode(.v5)])])\n" => LanguageMode::Unknown,
        packageLanguageMode_WithASettingV5InALoopOutsideTheTargets_IsUnknown: "// swift-tools-version:6.0\nlet package = Package(name: \"A\", targets: [.target(name: \"A\"), .testTarget(name: \"ATests\")], swiftLanguageModes: [.v6])\nfor target in package.targets where target.type == .test {\n  target.swiftSettings?.append(contentsOf: [.swiftLanguageMode(.v5)])\n}\n" => LanguageMode::Unknown,
        packageLanguageMode_WithASettingV6InALoopOutsideTheTargets_IsSwift6: "// swift-tools-version:6.0\nlet package = Package(name: \"A\", targets: [.target(name: \"A\")])\nfor target in package.targets {\n  target.swiftSettings = [.swiftLanguageMode(.v6)]\n}\n" => LanguageMode::Swift6,
        packageLanguageMode_WithAnUnreadableTargetSetting_IsUnknown: "// swift-tools-version:6.0\nlet mode = SwiftLanguageMode.v5\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.swiftLanguageMode(mode)])])\n" => LanguageMode::Unknown,
        packageLanguageMode_WithATargetSettingVersionV6_IsUnknown:"// swift-tools-version:5.10\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.swiftLanguageVersion(.v6)])])\n" => LanguageMode::Unknown,
        packageLanguageMode_WithTheUpcomingFeatureOnEveryTarget_IsSwift5WithRegex: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.enableUpcomingFeature(\"BareSlashRegexLiterals\")])])\n" => LanguageMode::Swift5BareSlashRegex,
        packageLanguageMode_WithTheExperimentalFeature_IsSwift5WithRegex: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.enableExperimentalFeature(\"BareSlashRegexLiterals\")])])\n" => LanguageMode::Swift5BareSlashRegex,
        packageLanguageMode_WithTheBareSlashFlag_IsSwift5WithRegex: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.unsafeFlags([\"-enable-bare-slash-regex\"])])])\n" => LanguageMode::Swift5BareSlashRegex,
        packageLanguageMode_WithTheFeatureFlagPair_IsSwift5WithRegex: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.unsafeFlags([\"-enable-upcoming-feature\", \"BareSlashRegexLiterals\"])])])\n" => LanguageMode::Swift5BareSlashRegex,
        packageLanguageMode_WithTheFeatureFlagPairPassedToTheFrontend_IsSwift5WithRegex: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.unsafeFlags([\"-Xfrontend\", \"-enable-upcoming-feature\", \"-Xfrontend\", \"BareSlashRegexLiterals\"])])])\n" => LanguageMode::Swift5BareSlashRegex,
        packageLanguageMode_WithTheFeatureInMigrationMode_IsSwift5: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.enableUpcomingFeature(\"BareSlashRegexLiterals:migrate\")])])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithTheFeatureNameOnlyInAString_IsSwift5: "// swift-tools-version:5.9\nlet name = \"BareSlashRegexLiterals\"\nlet p = Package(targets: [.target(name: \"A\")])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithTheFeatureOnOneOfTwoTargets_IsUnknown: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.enableUpcomingFeature(\"BareSlashRegexLiterals\")]), .target(name: \"B\")])\n" => LanguageMode::Unknown,
        packageLanguageMode_WithTheFeatureUnderACondition_IsUnknown: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.enableUpcomingFeature(\"BareSlashRegexLiterals\", .when(platforms: [.linux]))])])\n" => LanguageMode::Unknown,
        packageLanguageMode_WithTheFeatureUnderAnIfConfig_IsUnknown: "// swift-tools-version:5.9\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [\n#if os(Linux)\n.enableUpcomingFeature(\"BareSlashRegexLiterals\"),\n#endif\n])])\n" => LanguageMode::Unknown,
        packageLanguageMode_WithTheFeatureInASharedSettingEveryTargetUses_IsSwift5WithRegex: "// swift-tools-version:5.9\nlet settings: [SwiftSetting] = [.enableUpcomingFeature(\"ExistentialAny\"), .enableUpcomingFeature(\"BareSlashRegexLiterals\")]\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: settings), .testTarget(name: \"ATests\", swiftSettings: settings)])\n" => LanguageMode::Swift5BareSlashRegex,
        packageLanguageMode_WithTheFeatureInASharedSettingOneTargetUses_IsUnknown: "// swift-tools-version:5.9\nlet settings: [SwiftSetting] = [.enableUpcomingFeature(\"BareSlashRegexLiterals\")]\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: settings), .testTarget(name: \"ATests\")])\n" => LanguageMode::Unknown,
        packageLanguageMode_WithTheFeatureInASettingNoTargetUses_IsSwift5: "// swift-tools-version:5.9\nlet unused = [SwiftSetting.enableUpcomingFeature(\"BareSlashRegexLiterals\")]\nlet p = Package(targets: [.target(name: \"A\")])\n" => LanguageMode::Swift5,
        packageLanguageMode_WithTheFeatureAppendedInALoop_IsUnknown: "// swift-tools-version:5.9\nlet package = Package(targets: [.target(name: \"A\")])\nfor target in package.targets {\n  target.swiftSettings = [.enableUpcomingFeature(\"BareSlashRegexLiterals\")]\n}\n" => LanguageMode::Unknown,
        packageLanguageMode_WithTheFeatureInSwift6_IsSwift6: "// swift-tools-version:6.0\nlet p = Package(targets: [.target(name: \"A\", swiftSettings: [.enableUpcomingFeature(\"BareSlashRegexLiterals\")]), .target(name: \"B\")])\n" => LanguageMode::Swift6,
    }

    fn pbxproj(configurations: &[&str]) -> String {
        let mut objects = String::new();
        let mut ids = String::new();
        for (at, settings) in configurations.iter().enumerate() {
            writeln!(
                objects,
                "\t\tC{at} = {{isa = XCBuildConfiguration; buildSettings = {{{settings}}}; name = N{at}; }};"
            )
            .unwrap();
            write!(ids, "C{at}, ").unwrap();
        }
        format!(
            "// !$*UTF8*$!\n{{\n\tobjects = {{\n{objects}\t\tL1 = {{isa = XCConfigurationList; buildConfigurations = ({ids}); defaultConfigurationName = N0; }};\n\t\tT1 = {{isa = PBXNativeTarget; buildConfigurationList = L1; name = A; }};\n\t\tP0 = {{isa = PBXProject; targets = (T1, ); }};\n\t}};\n\trootObject = P0;\n}}\n"
        )
    }

    fn xcode_language_mode(name: &str, projects: &[&[&str]], expected: LanguageMode) {
        let texts: Vec<(String, String)> = projects
            .iter()
            .enumerate()
            .map(|(at, configurations)| (format!("P{at}.xcodeproj/project.pbxproj"), pbxproj(configurations)))
            .collect();
        let files: Vec<(&str, &str)> = texts.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
        let directory = Directory::new(&format!("xcode-{name}"), &files);
        std::fs::create_dir_all(&directory.0).unwrap();

        assert_eq!(detect_language_mode(&directory.0).0, expected, "{name}");
    }

    macro_rules! xcode_language_modes {
        ($($test:ident: $projects:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    xcode_language_mode(stringify!($test), $projects, $expected);
                }
            )*
        };
    }

    xcode_language_modes! {
        detectLanguageMode_WithNoXcodeProject_IsUnknown: &[] => LanguageMode::Unknown,
        detectLanguageMode_WithEveryXcodeValueFive_IsSwift5WithTheRegexXcodeEnablesByDefault: &[&["SWIFT_VERSION = 5.0;", "SWIFT_VERSION = 5.0;"]] => LanguageMode::Swift5BareSlashRegex,
        detectLanguageMode_WithTheRegexSwitchedOff_IsSwift5: &[&["SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO;"]] => LanguageMode::Swift5,
        detectLanguageMode_WithTheRegexSwitchedOffAndTheFlag_IsSwift5WithRegex: &[&["SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO; OTHER_SWIFT_FLAGS = \"-enable-bare-slash-regex\";"]] => LanguageMode::Swift5BareSlashRegex,
        detectLanguageMode_WithTheRegexSwitchedOffAndTheUpcomingFeatureFlag_IsSwift5WithRegex: &[&["SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO; OTHER_SWIFT_FLAGS = \"$(inherited) -enable-upcoming-feature BareSlashRegexLiterals\";"]] => LanguageMode::Swift5BareSlashRegex,
        detectLanguageMode_WithTheRegexSwitchedOffInOneConfiguration_IsUnknown: &[&["SWIFT_VERSION = 5.0;", "SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO;"]] => LanguageMode::Unknown,
        detectLanguageMode_WithTheRegexSwitchedOffInOneProject_IsUnknown: &[&["SWIFT_VERSION = 5.0;"], &["SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO;"]] => LanguageMode::Unknown,
        detectLanguageMode_WithTheRegexSwitchedOffInSwift6_IsSwift6: &[&["SWIFT_VERSION = 6.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO;"]] => LanguageMode::Swift6,
        detectLanguageMode_WithAnXcodeValueSix_IsSwift6: &[&["SWIFT_VERSION = 6.0;"]] => LanguageMode::Swift6,
        detectLanguageMode_WithAQuotedXcodeValueSix_IsSwift6: &[&["SWIFT_VERSION = \"6.0\";"]] => LanguageMode::Swift6,
        detectLanguageMode_WithXcodeValuesFiveAndSix_IsUnknown: &[&["SWIFT_VERSION = 5.0;", "SWIFT_VERSION = 6.0;"]] => LanguageMode::Unknown,
        detectLanguageMode_WithTwoXcodeProjectsThatDisagree_IsUnknown: &[&["SWIFT_VERSION = 5.0;"], &["SWIFT_VERSION = 6.0;"]] => LanguageMode::Unknown,
        detectLanguageMode_WithNoXcodeSwiftVersion_IsUnknown: &[&["PRODUCT_NAME = A;"]] => LanguageMode::Unknown,
    }

    #[test]
    fn detectLanguageMode_WithXcprojAndPbxproj_PrefersPbxprojUntilItIsRemoved() {
        let legacy = pbxproj(&["SWIFT_VERSION = 5.0;"]);
        let directory = Directory::new(
            "xcproj-preference",
            &[
                ("A.xcodeproj/project.pbxproj", &legacy),
                (
                    "A.xcodeproj/project.xcproj",
                    r#"{
                    "default-configuration": "Release",
                    "configurations": ["Release"],
                    "files": [{"kind": "folder", "path": "App", "target-membership": ["A"]}],
                    "targets": [{"name": "A", "build-settings": {"SWIFT_VERSION": "6.0"}}],
                }"#,
                ),
            ],
        );

        assert_eq!(detect_language_mode(&directory.0).0, LanguageMode::Swift5BareSlashRegex);
        std::fs::remove_file(directory.0.join("A.xcodeproj/project.pbxproj")).unwrap();
        let (mode, seed) = detect_language_mode(&directory.0);
        assert_eq!(mode, LanguageMode::Swift6);
        assert_eq!(seed.mode_of("App/Source.swift"), Some(LanguageMode::Swift6));
    }

    #[test]
    fn detectLanguageMode_WithBothAPackageAndAnXcodeProject_PrefersThePackage() {
        let project = pbxproj(&["SWIFT_VERSION = 5.0;"]);
        let directory = Directory::new(
            "package-and-xcode",
            &[("Package.swift", "// swift-tools-version:6.0\n"), ("A.xcodeproj/project.pbxproj", &project)],
        );

        assert_eq!(detect_language_mode(&directory.0).0, LanguageMode::Swift6);
    }

    macro_rules! accepted_language_modes {
        ($($test:ident: $value:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let value = $value;

                    assert_eq!(language_mode_setting(&value), Ok($expected), "{value:?}");
                }
            )*
        };
    }

    macro_rules! refused_language_modes {
        ($($test:ident: $value:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let value = $value;

                    assert!(language_mode_setting(&value).is_err(), "{value:?}");
                }
            )*
        };
    }

    accepted_language_modes! {
        languageModeSetting_WithIntegerFive_AcceptsSwift5: toml::Value::Integer(5) => LanguageMode::Swift5,
        languageModeSetting_WithIntegerSix_AcceptsSwift6: toml::Value::Integer(6) => LanguageMode::Swift6,
        languageModeSetting_WithIntegerFour_AcceptsSwift5: toml::Value::Integer(4) => LanguageMode::Swift5,
        languageModeSetting_WithFloatFiveDotTen_AcceptsSwift5: toml::Value::Float(5.10) => LanguageMode::Swift5,
        languageModeSetting_WithFloatSix_AcceptsSwift6: toml::Value::Float(6.0) => LanguageMode::Swift6,
        languageModeSetting_WithStringFiveDotTen_AcceptsSwift5: toml::Value::String("5.10".into()) => LanguageMode::Swift5,
        languageModeSetting_WithStringSix_AcceptsSwift6: toml::Value::String("6".into()) => LanguageMode::Swift6,
        languageModeSetting_WithStringSixDotTwoInSpaces_AcceptsSwift6: toml::Value::String(" 6.2 ".into()) => LanguageMode::Swift6,
        languageModeSetting_WithStringV6_AcceptsSwift6: toml::Value::String("v6".into()) => LanguageMode::Swift6,
    }

    refused_language_modes! {
        languageModeSetting_WithIntegerMinusOne_Refuses: toml::Value::Integer(-1),
        languageModeSetting_WithIntegerZero_Refuses: toml::Value::Integer(0),
        languageModeSetting_WithIntegerThree_Refuses: toml::Value::Integer(3),
        languageModeSetting_WithFloatMinusSix_Refuses: toml::Value::Float(-6.0),
        languageModeSetting_WithInfinity_Refuses: toml::Value::Float(f64::INFINITY),
        languageModeSetting_WithNan_Refuses: toml::Value::Float(f64::NAN),
        languageModeSetting_WithAnEmptyString_Refuses: toml::Value::String(String::new()),
        languageModeSetting_WithStringLatest_Refuses: toml::Value::String("latest".into()),
        languageModeSetting_WithAHugeNumberString_Refuses: toml::Value::String("99999999999999999999999".into()),
        languageModeSetting_WithABoolean_Refuses: toml::Value::Boolean(true),
        languageModeSetting_WithAnArray_Refuses: toml::Value::Array(vec![toml::Value::Integer(6)]),
    }

    fn patterns(globs: &[Glob]) -> Vec<&str> {
        globs.iter().map(|glob| glob.pattern.as_str()).collect()
    }

    #[test]
    fn load_WithInherit_LetsTheLaterFileOverrideKeyByKey() {
        let directory = Directory::new(
            "override",
            &[
                ("base.toml", "[norms.no-print]\nseverity = \"error\"\ncalls = [\"print\"]\nenabled = false\n"),
                ("second.toml", "[norms.no-print]\nenabled = true\n"),
                ("regula.toml", "inherit = [\"base.toml\", \"second.toml\"]\n[norms.no-print]\ncalls = [\"dump\"]\n"),
            ],
        );

        let config = directory.load("regula.toml").unwrap();

        let settings = &config.norms["no-print"];
        assert_eq!(settings.severity, Some(Severity::Error));
        assert_eq!(settings.enabled, Some(true));
        assert_eq!(settings.options.strings("calls", &[]), vec!["dump".to_string()]);
    }

    #[test]
    fn load_WithInheritedLists_ReplacesThemByDefault() {
        let directory = Directory::new(
            "exclude",
            &[
                ("todo.toml", "exclude = [\"Y/**\"]\n[norms.no-print]\nexclude = [\"A.swift\"]\n"),
                (
                    "regula.toml",
                    "inherit = [\"todo.toml\"]\nexclude = [\"X/**\"]\n[norms.no-print]\nexclude = [\"B.swift\"]\n",
                ),
            ],
        );

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(patterns(&config.norms["no-print"].exclude), vec!["B.swift"]);
        assert_eq!(patterns(&config.exclude), vec!["X/**"]);
    }

    #[test]
    fn load_WithInheritModeMerge_AddsTheListsUp() {
        let directory = Directory::new(
            "merge",
            &[
                (
                    "todo.toml",
                    "exclude = [\"Y/**\"]\n[norms.no-print]\nexclude = [\"A.swift\"]\n[norms.final-class]\nexclude = [\"C.swift\"]\n",
                ),
                (
                    "regula.toml",
                    "inherit = [\"todo.toml\"]\ninherit_mode = { merge = [\"exclude\"] }\nexclude = [\"X/**\"]\n\
                     [norms.no-print]\nexclude = [\"B.swift\"]\n\
                     [norms.final-class]\ninherit_mode = { override = [\"exclude\"] }\nexclude = [\"D.swift\"]\n",
                ),
            ],
        );

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(patterns(&config.norms["no-print"].exclude), vec!["A.swift", "B.swift"]);
        assert_eq!(patterns(&config.exclude), vec![".build/**", "**/.build/**", "Y/**", "X/**"]);
        assert_eq!(patterns(&config.norms["final-class"].exclude), vec!["D.swift"]);
        assert!(config.inherit_mode.merges("exclude"));
        assert_eq!(config.norms["final-class"].inherit_mode.override_, vec!["exclude".to_string()]);
    }

    #[test]
    fn load_WithInheritModeMerge_AddsTopLevelListsToTheirDefaults() {
        let directory = Directory::new(
            "merge-default",
            &[("regula.toml", "inherit_mode = { merge = [\"include\"] }\ninclude = [\"**/*.swiftinterface\"]\n")],
        );

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(patterns(&config.include), vec!["**/*.swift", "**/*.swiftinterface"]);
        assert_eq!(patterns(&config.exclude), vec![".build/**", "**/.build/**"]);
    }

    #[test]
    fn merges_default_WithNormAndTopLevelModes_LetsTheNormDecideFirst() {
        let directory = Directory::new(
            "merges-default",
            &[(
                "regula.toml",
                "inherit_mode = { merge = [\"acronyms\", \"calls\"] }\n\
                 [norms.no-print]\ninherit_mode = { override = [\"calls\"] }\n",
            )],
        );

        let config = directory.load("regula.toml").unwrap();

        assert!(config.merges_default("constant-naming", "acronyms"));
        assert!(!config.merges_default("no-print", "calls"));
        assert!(config.merges_default("final-class", "calls"));
        assert!(!config.merges_default("constant-naming", "prefixes"));
    }

    #[test]
    fn load_WithPathsInAnInheritedFile_ResolvesThemFromThatFile() {
        let directory = Directory::new(
            "paths",
            &[
                ("shared/base.toml", "root = \"..\"\nlua = [\"norms/a.lua\"]\n"),
                ("project/regula.toml", "inherit = [\"../shared/base.toml\"]\nlua = [\"b.lua\"]\n"),
            ],
        );

        let config = directory.load("project/regula.toml").unwrap();

        let root = std::fs::canonicalize(&directory.0).unwrap();
        assert_eq!(std::fs::canonicalize(&config.root).unwrap(), root);
        assert_eq!(config.lua, vec![root.join("shared/norms/a.lua"), root.join("project/b.lua")]);
    }

    #[test]
    fn load_WithACycle_SaysWhereItCloses() {
        let directory =
            Directory::new("cycle", &[("a.toml", "inherit = [\"b.toml\"]\n"), ("b.toml", "inherit = [\"a.toml\"]\n")]);

        let error = directory.load("a.toml").unwrap_err();

        assert!(error.starts_with("inherit makes a cycle: "), "{error}");
        assert!(error.contains("a.toml -> ") && error.ends_with("a.toml"), "{error}");
    }

    fn loads_inherit(name: &str, files: &[(&str, &str)]) -> Result<Config, String> {
        Directory::new(&format!("shape-{name}"), files).load(files[0].0)
    }

    macro_rules! inherit_loads {
        ($($test:ident: $files:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let loaded = loads_inherit(stringify!($test), $files);

                    assert!(loaded.as_ref().is_ok_and(|config| !config.builtins), "{:?}", loaded.err());
                }
            )*
        };
    }

    macro_rules! inherit_fails {
        ($($test:ident: $files:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let error = loads_inherit(stringify!($test), $files).err().unwrap_or_default();

                    assert!(error.contains($expected), "{error:?}");
                }
            )*
        };
    }

    inherit_loads! {
        load_WithADiamondOfInherits_Loads: &[
            ("a.toml", "inherit = [\"b.toml\", \"c.toml\"]\n"),
            ("b.toml", "inherit = [\"d.toml\"]\n"),
            ("c.toml", "inherit = [\"d.toml\"]\n"),
            ("d.toml", "builtins = false\n"),
        ],
        load_WithTheSameInheritTwice_Loads: &[("a.toml", "inherit = [\"b.toml\", \"b.toml\"]\n"), ("b.toml", "builtins = false\n")],
        load_WithInheritsInNestedDirectories_Loads: &[
            ("a.toml", "inherit = [\"base/b.toml\"]\n"),
            ("base/b.toml", "inherit = [\"../c.toml\"]\n"),
            ("c.toml", "builtins = false\n"),
        ],
        load_WithAnInheritedFileNamedInJapanese_Loads: &[("a.toml", "inherit = [\"設定 b.toml\"]\n"), ("設定 b.toml", "builtins = false\n")],
    }

    #[test]
    fn load_WithAnEmptyInheritList_Loads() {
        let loaded = loads_inherit("load_WithAnEmptyInheritList_Loads", &[("a.toml", "inherit = []\n")]);

        assert!(loaded.is_ok(), "{:?}", loaded.err());
    }

    #[test]
    fn load_WithAChainOfSixtyInherits_Loads() {
        let deep: Vec<(String, String)> = (0..60)
            .map(|level| {
                (
                    format!("d{level}.toml"),
                    if level == 59 {
                        "builtins = false\n".to_string()
                    } else {
                        format!("inherit = [\"d{}.toml\"]\n", level + 1)
                    },
                )
            })
            .collect();
        let deep: Vec<(&str, &str)> = deep.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();

        let loaded = loads_inherit("load_WithAChainOfSixtyInherits_Loads", &deep);

        assert!(loaded.as_ref().is_ok_and(|config| !config.builtins), "{:?}", loaded.err());
    }

    inherit_fails! {
        load_WithAnInheritOfItself_SaysItIsACycle: &[("a.toml", "inherit = [\"a.toml\"]\n")] => "inherit makes a cycle",
        load_WithAnInheritOfItselfThroughDotsAndSubdirectories_SaysItIsACycle: &[("a.toml", "inherit = [\"./sub/../a.toml\"]\n"), ("sub/x.toml", "")] => "inherit makes a cycle",
        load_WithAnInheritOfADirectory_SaysItIsNotAFile: &[("a.toml", "inherit = [\"sub\"]\n"), ("sub/x.toml", "")] => "which is not a file",
        load_WithAnInheritThatIsAString_AsksForAList: &[("a.toml", "inherit = \"b.toml\"\n"), ("b.toml", "")] => "inherit takes a list of file paths",
        load_WithAnInheritOfNumbers_AsksForAList: &[("a.toml", "inherit = [1]\n")] => "inherit takes a list of file paths",
        load_WithAnInheritedFileThatDoesNotParse_NamesTheFile: &[("a.toml", "inherit = [\"b.toml\"]\n"), ("b.toml", "builtins = \n")] => "b.toml",
    }

    #[test]
    fn load_WithAnInheritedFileReachedThroughALinkToItself_SaysItIsACycle() {
        let directory = Directory::new("link-cycle", &[("a.toml", "inherit = [\"b.toml\"]\n")]);
        std::os::unix::fs::symlink(directory.0.join("a.toml"), directory.0.join("b.toml")).unwrap();

        let error = directory.load("a.toml").unwrap_err();

        assert!(error.starts_with("inherit makes a cycle: "), "{error}");
    }

    #[test]
    fn load_WithAMissingInheritedFile_Fails() {
        let directory = Directory::new("missing", &[("regula.toml", "inherit = [\"gone.toml\"]\n")]);

        let error = directory.load("regula.toml").unwrap_err();

        assert!(error.contains("inherit names \"gone.toml\""), "{error}");
    }

    #[test]
    fn load_skipping_WithTheTodoFile_LeavesItOut() {
        let directory = Directory::new(
            "skip",
            &[
                ("regula.todo.toml", "[norms.no-print]\nenabled = false\n"),
                ("regula.toml", "inherit = [\"regula.todo.toml\"]\n"),
            ],
        );
        let file = directory.0.join("regula.toml");

        let config = Config::load_skipping(Some(&file), &directory.0, Some(&directory.0.join("regula.todo.toml")));

        assert!(!config.unwrap().norms.contains_key("no-print"));
    }

    #[test]
    fn load_WithARenamedNorm_ReadsItUnderTheNewIdAndWarns() {
        let directory = Directory::new("renamed", &[("regula.toml", "[norms.no-prints]\nseverity = \"error\"\n")]);

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(config.norms["no-print"].severity, Some(Severity::Error));
        assert!(!config.norms.contains_key("no-prints"));
        assert_eq!(config.warnings.len(), 1);
        assert!(
            config.warnings[0]
                .ends_with("names `no-prints`, which is now `no-print`; it is read as `no-print`, so rename it")
        );
    }

    #[test]
    fn load_WithARenamedNormInAnOverride_ReadsItUnderTheNewIdAndWarns() {
        let directory = Directory::new(
            "renamed-override",
            &[("regula.toml", "[[overrides]]\nfiles = [\"**\"]\n[overrides.norms.no-prints]\nseverity = \"error\"\n")],
        );

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(config.overrides[0].norms["no-print"].severity, Some(Severity::Error));
        assert_eq!(config.warnings.len(), 1);
        assert!(config.warnings[0].contains("overrides[0]"), "{}", config.warnings[0]);
    }

    #[test]
    fn load_WithOverridesInAnInheritedFile_PutsThemBeforeTheFilesOwn() {
        let directory = Directory::new(
            "inherited-overrides",
            &[
                ("base.toml", "[[overrides]]\nfiles = [\"A/**\"]\n[overrides.norms.no-print]\nenabled = false\n"),
                (
                    "regula.toml",
                    "inherit = [\"base.toml\"]\n[[overrides]]\nfiles = [\"B/**\"]\n[overrides.norms.no-print]\nenabled = true\n",
                ),
            ],
        );

        let config = directory.load("regula.toml").unwrap();

        let files: Vec<Vec<&str>> = config.overrides.iter().map(|entry| patterns(&entry.files)).collect();
        assert_eq!(files, vec![vec!["A/**"], vec!["B/**"]]);
        assert_eq!(config.overrides[1].norms["no-print"].enabled, Some(true));
    }

    #[test]
    fn load_WithARemovedNorm_FailsWithTheReason() {
        let directory = Directory::new("removed", &[("regula.toml", "[norms.no-nslog]\nenabled = true\n")]);

        let error = directory.load("regula.toml").unwrap_err();

        assert!(
            error.ends_with("names `no-nslog`, a norm regula no longer has: Swift code does not call NSLog"),
            "{error}"
        );
    }

    #[test]
    fn origin_WithInheritedAndMergedSettings_NamesEachFile() {
        let directory = Directory::new(
            "origin",
            &[
                ("regula.todo.toml", "[norms.no-print]\nexclude = [\"A.swift\"]\nenabled = false\n"),
                (
                    "regula.toml",
                    "inherit = [\"regula.todo.toml\"]\npending_norms = \"enable\"\n\
                     [norms.no-print]\ninherit_mode = { merge = [\"exclude\"] }\nexclude = [\"B.swift\"]\nfix = \"none\"\n",
                ),
            ],
        );

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(config.origin("norms.no-print.enabled").as_deref(), Some("regula.todo.toml"));
        assert_eq!(config.origin("norms.no-print.exclude").as_deref(), Some("regula.todo.toml + regula.toml"));
        assert_eq!(config.origin("norms.no-print.fix").as_deref(), Some("regula.toml"));
        assert_eq!(config.origin("pending_norms").as_deref(), Some("regula.toml"));
        assert_eq!(config.origin("norms.no-print.severity"), None);
        assert_eq!(config.norms["no-print"].fix, Some(Autocorrect::None));
    }

    #[test]
    fn load_WithGeneratedAndSeverityInfo_ReadsThem() {
        let directory = Directory::new(
            "generated",
            &[("regula.toml", "generated = \"check\"\n[norms.no-print]\nseverity = \"info\"\n")],
        );
        let wrong = Directory::new("generated-wrong", &[("regula.toml", "generated = \"skip\"\n")]);
        let marked =
            Directory::new("generated-marked", &[("regula.toml", "generated = [\"Generated using SwiftGen\"]\n")]);

        let config = directory.load("regula.toml").unwrap();

        assert!(config.generated.is_empty());
        assert_eq!(config.norms["no-print"].severity, Some(Severity::Info));
        assert_eq!(marked.load("regula.toml").unwrap().generated, ["generated using swiftgen"]);
        let error = wrong.load("regula.toml").unwrap_err();
        assert!(
            error
                .split_once("regula.toml: ")
                .is_some_and(|(_, message)| message.starts_with("generated takes \"check\" or a list")),
            "{error}"
        );
    }

    #[test]
    fn load_WithoutLuaLimits_UsesFiveSecondsAnd256MiB() {
        let directory = Directory::new("lua-limits-default", &[("regula.toml", "")]);

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(config.lua_limits.timeout, Some(Duration::from_secs(5)));
        assert_eq!(config.lua_limits.memory, Some(256 * 1024 * 1024));
    }

    #[test]
    fn load_WithLuaLimitsSet_ReadsSecondsAndMebibytes() {
        let directory =
            Directory::new("lua-limits-set", &[("regula.toml", "lua_timeout = 0.25\nlua_max_memory = 16\n")]);
        let whole = Directory::new("lua-limits-whole", &[("regula.toml", "lua_timeout = 30\n")]);

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(config.lua_limits.timeout, Some(Duration::from_millis(250)));
        assert_eq!(config.lua_limits.memory, Some(16 * 1024 * 1024));
        assert_eq!(whole.load("regula.toml").unwrap().lua_limits.timeout, Some(Duration::from_secs(30)));
    }

    #[test]
    fn load_WithLuaLimitsZero_TurnsTheLimitsOff() {
        let directory = Directory::new("lua-limits-off", &[("regula.toml", "lua_timeout = 0\nlua_max_memory = 0\n")]);
        let float = Directory::new("lua-limits-off-float", &[("regula.toml", "lua_timeout = 0.0\n")]);

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(config.lua_limits.timeout, None);
        assert_eq!(config.lua_limits.memory, None);
        assert_eq!(float.load("regula.toml").unwrap().lua_limits.timeout, None);
    }

    macro_rules! bad_lua_timeouts {
        ($($test:ident: $value:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let value = $value;
                    let directory = Directory::new(
                        stringify!($test),
                        &[("regula.toml", &format!("lua_timeout = {value}\n"))],
                    );

                    let error = directory.load("regula.toml").unwrap_err();

                    let message = error.split_once("regula.toml: ").map(|(_, message)| message);
                    assert!(message.is_some_and(|message| message.starts_with("lua_timeout takes a number of seconds")), "{value}: {error}");
                }
            )*
        };
    }

    bad_lua_timeouts! {
        load_WithALuaTimeoutOfMinusOne_ReturnsAnErrorNamingTheKey: "-1",
        load_WithALuaTimeoutOfMinusHalf_ReturnsAnErrorNamingTheKey: "-0.5",
        load_WithALuaTimeoutOfAQuotedFive_ReturnsAnErrorNamingTheKey: "\"5\"",
        load_WithALuaTimeoutOfTrue_ReturnsAnErrorNamingTheKey: "true",
        load_WithALuaTimeoutOfAnArray_ReturnsAnErrorNamingTheKey: "[1]",
        load_WithALuaTimeoutOfNan_ReturnsAnErrorNamingTheKey: "nan",
        load_WithALuaTimeoutOfInf_ReturnsAnErrorNamingTheKey: "inf",
        load_WithALuaTimeoutOfMinusInf_ReturnsAnErrorNamingTheKey: "-inf",
        load_WithALuaTimeoutOfOneE300_ReturnsAnErrorNamingTheKey: "1e300",
    }

    macro_rules! bad_lua_max_memories {
        ($($test:ident: $value:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let value = $value;
                    let directory = Directory::new(
                        stringify!($test),
                        &[("regula.toml", &format!("lua_max_memory = {value}\n"))],
                    );

                    let error = directory.load("regula.toml").unwrap_err();

                    let message = error.split_once("regula.toml: ").map(|(_, message)| message);
                    assert!(message.is_some_and(|message| message.starts_with("lua_max_memory takes a whole number of MiB")), "{value}: {error}");
                }
            )*
        };
    }

    bad_lua_max_memories! {
        load_WithALuaMaxMemoryOfMinusOne_ReturnsAnErrorNamingTheKey: "-1",
        load_WithALuaMaxMemoryOfOneAndAHalf_ReturnsAnErrorNamingTheKey: "1.5",
        load_WithALuaMaxMemoryOfAQuoted256_ReturnsAnErrorNamingTheKey: "\"256\"",
        load_WithALuaMaxMemoryOfTrue_ReturnsAnErrorNamingTheKey: "true",
        load_WithALuaMaxMemoryOfAnArray_ReturnsAnErrorNamingTheKey: "[1]",
        load_WithALuaMaxMemoryOfNan_ReturnsAnErrorNamingTheKey: "nan",
    }

    #[test]
    fn load_WithALuaMaxMemoryTooLargeToAddress_SaysSo() {
        let directory = Directory::new("lua-memory-huge", &[("regula.toml", "lua_max_memory = 9223372036854775807\n")]);

        let error = directory.load("regula.toml").unwrap_err();

        assert!(
            error.split_once("regula.toml: ").is_some_and(|(_, message)| message
                == "lua_max_memory is 9223372036854775807 MiB, more than this machine can address"),
            "{error}"
        );
    }

    #[test]
    fn load_WithABadValueInAnInheritedFile_NamesThatFile() {
        let directory = Directory::new(
            "inherited-error",
            &[("base.toml", "follow_symlinks = \"yes\"\n"), ("regula.toml", "inherit = [\"base.toml\"]\n")],
        );

        let error = directory.load("regula.toml").unwrap_err();

        assert!(
            error
                .split_once("base.toml: ")
                .is_some_and(|(_, message)| message == "follow_symlinks takes true or false"),
            "{error}"
        );
    }

    #[test]
    fn load_WithLuaLimitsInAnInheritedFile_TakesTheDerivedValue() {
        let directory = Directory::new(
            "lua-limits-inherit",
            &[
                ("base.toml", "lua_timeout = 10\nlua_max_memory = 64\n"),
                ("regula.toml", "inherit = [\"base.toml\"]\nlua_timeout = 2\n"),
            ],
        );

        let config = directory.load("regula.toml").unwrap();

        assert_eq!(config.lua_limits.timeout, Some(Duration::from_secs(2)));
        assert_eq!(config.lua_limits.memory, Some(64 * 1024 * 1024));
    }
}
