use crate::config::Config;
use crate::gitignore::{Patterns, Place, Repo, Rules};
use crate::glob::{self, Glob};
use crate::module::Index;
use crate::norm::{Autocorrect, Edit, Finding, Norm, Options, Pending, Profile, Reporter, Severity, Shape};
use crate::suppression::Suppressions;
use crate::syntax::{LanguageMode, SourceFile};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_PASSES: usize = 10;

#[derive(Clone)]
pub struct Configured {
    pub(crate) norm: Rc<dyn Norm>,
    pub(crate) enabled: bool,
    pub(crate) severity: Severity,
    pub(crate) autocorrect: Autocorrect,
    pub(crate) include: Arc<Vec<Glob>>,
    pub(crate) exclude: Arc<Vec<Glob>>,
    pub(crate) options: Options,
    pub(crate) prepared: crate::norm::Prepared,
    pub(crate) resources: Option<Arc<crate::resources::ResourceCache>>,
    pub(crate) undecided: bool,
    pub(crate) left_out: bool,
    pub(crate) url: Option<String>,
    pub(crate) spent: Option<Rc<Spent>>,
    pub(crate) overridden_on: bool,
    pub(crate) forced: Option<bool>,
    pub(crate) listed: bool,
    base_enabled: bool,
    own_enabled: bool,
    own_severity: bool,
}

#[derive(Default)]
pub(crate) struct Spent {
    pub time: Cell<Duration>,
    pub findings: Cell<usize>,
}

impl Spent {
    fn add_time(&self, time: Duration) {
        self.time.set(self.time.get() + time);
    }

    fn add_finding(&self) {
        self.findings.set(self.findings.get() + 1);
    }
}

impl Configured {
    pub fn id(&self) -> &'static str {
        self.norm.id()
    }

    pub(crate) fn applies_to(&self, path: &str) -> bool {
        (self.include.is_empty() || glob::any(&self.include, path)) && !glob::any(&self.exclude, path)
    }
}

pub fn norms(config: &mut Config) -> Result<Vec<Configured>, String> {
    let mut all = crate::norms::all();
    append_lua(&mut all, config)?;
    configure(all, config)
}

type Globs = (Arc<Vec<Glob>>, Arc<Vec<Glob>>);

pub(crate) struct WorkerNorms {
    builtins: Vec<NormSettings>,
    lua_settings: HashMap<&'static str, NormSettings>,
    lua_meta: Vec<crate::lua::WorkerLuaMeta>,
    compiled_lua: Option<crate::lua::CompiledLua>,
}

struct NormSettings {
    enabled: bool,
    severity: Severity,
    autocorrect: Autocorrect,
    globs: Globs,
    options: Options,
    resources: Option<Arc<crate::resources::ResourceCache>>,
    undecided: bool,
    overridden_on: bool,
    url: Option<String>,
    own_enabled: bool,
    own_severity: bool,
}

impl NormSettings {
    fn from_configured(configured: &Configured) -> Self {
        Self {
            enabled: configured.base_enabled,
            severity: configured.severity,
            autocorrect: configured.autocorrect,
            globs: (Arc::clone(&configured.include), Arc::clone(&configured.exclude)),
            options: configured.options.clone(),
            resources: configured.resources.clone(),
            undecided: configured.undecided,
            overridden_on: configured.overridden_on,
            url: configured.url.clone(),
            own_enabled: configured.own_enabled,
            own_severity: configured.own_severity,
        }
    }

    fn build_configured(&self, norm: Box<dyn Norm>) -> Configured {
        Configured {
            norm: Rc::from(norm),
            enabled: self.enabled,
            severity: self.severity,
            autocorrect: self.autocorrect,
            include: Arc::clone(&self.globs.0),
            exclude: Arc::clone(&self.globs.1),
            options: self.options.clone(),
            prepared: crate::norm::Prepared::default(),
            resources: self.resources.clone(),
            undecided: self.undecided,
            left_out: false,
            url: self.url.clone(),
            spent: None,
            overridden_on: self.overridden_on,
            forced: None,
            listed: false,
            base_enabled: self.enabled,
            own_enabled: self.own_enabled,
            own_severity: self.own_severity,
        }
    }
}

impl WorkerNorms {
    pub(crate) fn new(norms: &[Configured], config: &Config) -> Result<Self, String> {
        let mut builtins = Vec::new();
        let mut lua_settings = HashMap::new();
        let mut lua_meta = Vec::new();
        let mut needs_lua = false;
        for configured in norms {
            let settings = NormSettings::from_configured(configured);
            match configured.norm.profile() {
                Profile::BuiltIn => builtins.push(settings),
                Profile::Lua => {
                    if configured.enabled || (configured.overridden_on && configured.forced != Some(false)) {
                        needs_lua = true;
                    }
                    let id = configured.id();
                    lua_meta.push(crate::lua::WorkerLuaMeta {
                        id,
                        description: configured.norm.description(),
                        severity: configured.norm.default_severity(),
                        autocorrect: configured.norm.autocorrect(),
                        url: configured.norm.url(),
                        group: configured.norm.group(),
                    });
                    lua_settings.insert(id, settings);
                }
            }
        }
        let compiled_lua = if needs_lua && !config.lua.is_empty() {
            Some(crate::lua::LuaRuntime::compile(&config.lua)?)
        } else {
            None
        };
        Ok(Self { builtins, lua_settings, lua_meta, compiled_lua })
    }

    pub(crate) fn load(&self, config: &Config) -> Result<Vec<Configured>, String> {
        // The registry erases Send and Sync from its zero-sized built-in norms. Reuse their
        // validated settings while giving each worker its own norm handles and Lua runtime.
        let mut all = crate::norms::all();
        if let Some(compiled) = &self.compiled_lua {
            for norm in crate::lua::LuaRuntime::load_worker_in(
                compiled,
                &config.lua_limits,
                &self.lua_meta,
                config.lua_resources(),
            )? {
                if all.iter().any(|known| known.id() == norm.id()) {
                    continue;
                }
                all.push(Box::new(norm));
            }
        }
        let mut builtin = self.builtins.iter();
        all.into_iter()
            .map(|norm| match norm.profile() {
                Profile::BuiltIn => {
                    let Some(settings) = builtin.next() else { unreachable!("the built-in registry is fixed") };
                    Ok(settings.build_configured(norm))
                }
                Profile::Lua => match self.lua_settings.get(norm.id()) {
                    Some(settings) => Ok(settings.build_configured(norm)),
                    None => configure_norm(norm, config, false),
                },
            })
            .collect()
    }
}

fn append_lua(all: &mut Vec<Box<dyn Norm>>, config: &mut Config) -> Result<(), String> {
    if !config.lua.is_empty() {
        for norm in crate::lua::LuaRuntime::load_in(&config.lua, &config.lua_limits, config.lua_resources())? {
            if let Some(built_in) = all.iter().find(|known| known.id() == norm.id()) {
                warn_shadowed(norm.file(), norm.id());
                leave_out_options(built_in.as_ref(), &norm, config);
                continue;
            }
            all.push(Box::new(norm));
        }
    }
    Ok(())
}

fn warn_shadowed(file: &str, id: &str) {
    warn_once(format!(
        "regula: the Lua norm {id:?} in {file} has the id of a built-in norm, which takes its place and runs only when it is enabled; rename the Lua norm or remove it from {file}"
    ));
}

fn leave_out_options(built_in: &dyn Norm, skipped: &crate::lua::LuaNorm, config: &mut Config) {
    let declared: Vec<String> =
        skipped.declared_options().unwrap_or_default().into_iter().map(|option| option.name).collect();
    if declared.is_empty() {
        return;
    }
    let id = built_in.id();
    let (top, overrides) = (config.written_in(&format!("norms.{id}")), config.written_in("overrides"));
    let top_by_key: Vec<(&String, String)> =
        declared.iter().map(|key| (key, config.written_in(&format!("norms.{id}.{key}")))).collect();
    let tables = config.norms.get_mut(id).map(|settings| (None, settings)).into_iter().chain(
        config.overrides.iter_mut().enumerate().filter_map(|(index, entry)| {
            Some((Some(format!("{overrides}: overrides[{index}].norms.{id}")), entry.norms.get_mut(id)?))
        }),
    );
    let mut known: Option<Vec<String>> = None;
    for (in_override, settings) in tables {
        let keys: Vec<String> = settings.options.values.keys().filter(|key| declared.contains(key)).cloned().collect();
        for key in keys {
            let known = known.get_or_insert_with(|| {
                let builtin =
                    crate::norm::option_entries(built_in.options()).into_iter().map(|entry| entry.name.to_string());
                builtin
                    .chain(built_in.declared_options().unwrap_or_default().into_iter().map(|option| option.name))
                    .collect()
            });
            if known.contains(&key) {
                continue;
            }
            settings.options.values.remove(&key);
            let at = in_override.clone().unwrap_or_else(|| {
                let file = top_by_key.iter().find(|(name, _)| **name == key).map_or(&top, |(_, file)| file);
                format!("{file}: norms.{id}")
            });
            warn_once(format!(
                "regula: {at}: {key} is an option of the skipped Lua norm {id:?} in {}, not of the built-in norm, so it is left out",
                skipped.file()
            ));
        }
    }
}

fn warn_once(message: String) {
    static WARNED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !warned.contains(&message) {
        eprintln!("{message}");
        warned.push(message);
    }
}

fn validate_ids(all: &[Box<dyn Norm>], config: &Config) -> Result<(), String> {
    let ids = || all.iter().map(|norm| norm.id());
    for id in config.norms.keys() {
        if !ids().any(|known| known == id) {
            let near = crate::suggest::did_you_mean(id, ids());
            let file = config.written_in(&format!("norms.{id}"));
            return Err(format!("{file} configures {id:?}, which no built-in or Lua norm declares{near}"));
        }
    }
    for (index, entry) in config.overrides.iter().enumerate() {
        for id in entry.norms.keys() {
            if !ids().any(|known| known == id) {
                let near = crate::suggest::did_you_mean(id, ids());
                let file = config.written_in("overrides");
                return Err(format!(
                    "{file} overrides[{index}] configures {id:?}, which no built-in or Lua norm declares{near}"
                ));
            }
        }
    }
    Ok(())
}

fn configure(all: Vec<Box<dyn Norm>>, config: &Config) -> Result<Vec<Configured>, String> {
    validate_ids(&all, config)?;
    all.into_iter().map(|norm| configure_norm(norm, config, true)).collect()
}

fn configure_norm(norm: Box<dyn Norm>, config: &Config, validating: bool) -> Result<Configured, String> {
    let validate_options = |norm: &dyn Norm, options: &Options, table: &str, at: &str| {
        if validating && !options.values.is_empty() {
            validate_options(norm, options, &format!("{}: {at}", config.written_in(table)))
        } else {
            Ok(())
        }
    };
    let norm: Rc<dyn Norm> = Rc::from(norm);
    let mut settings = config.norms.get(norm.id()).cloned().unwrap_or_default();
    let key = format!("norms.{}", norm.id());
    validate_options(norm.as_ref(), &settings.options, &key, &key)?;
    let default_on = on_by_default(norm.as_ref());
    let mut overridden_on = false;
    for (index, entry) in config.overrides.iter().enumerate() {
        if let Some(overriding) = entry.norms.get(norm.id()) {
            let at = format!("overrides[{index}].norms.{}", norm.id());
            validate_options(norm.as_ref(), &overriding.options, "overrides", &at)?;
            overridden_on |= overriding.enabled == Some(true);
        }
        let grouped = norm.group().and_then(|group| entry.groups.get(&group));
        overridden_on |= default_on && grouped.is_some_and(|group| group.enabled == Some(true));
    }
    let group = norm.group().and_then(|group| config.groups.get(&group)).copied().unwrap_or_default();
    if norm.profile() == Profile::BuiltIn && !settings.options.values.is_empty() {
        let merging = |key: &str| config.merges_default(norm.id(), key);
        if settings.options.values.iter().any(|(key, value)| value.is_array() && merging(key)) {
            for entry in crate::norm::option_entries(norm.options()) {
                if let (true, toml::Value::Array(mut merged), Some(toml::Value::Array(configured))) =
                    (merging(entry.name), entry.default, settings.options.values.get_mut(entry.name))
                {
                    for item in configured.drain(..) {
                        if !merged.contains(&item) {
                            merged.push(item);
                        }
                    }
                    *configured = merged;
                }
            }
        }
    }
    let on = match norm.profile() {
        Profile::Lua => true,
        Profile::BuiltIn if norm.pending() => config.builtins && config.pending_norms.unwrap_or(false),
        Profile::BuiltIn => config.builtins && norm.on_by_default(),
    };
    let on = match group.enabled {
        Some(false) => false,
        Some(true) => on || default_on,
        None => on,
    };
    let undecided = norm.pending()
        && config.builtins
        && config.pending_norms.is_none()
        && settings.enabled.is_none()
        && group.enabled != Some(false);
    let (own_enabled, own_severity) = (settings.enabled.is_some(), settings.severity.is_some());
    let include = match settings.include {
        Some(include) if config.merges_default(norm.id(), "include") => {
            let mut merged = glob::compile(&norm.default_include())?;
            for glob in include {
                if !merged.iter().any(|known| known.pattern == glob.pattern) {
                    merged.push(glob);
                }
            }
            merged
        }
        Some(include) => include,
        None => glob::compile(&norm.default_include())?,
    };
    let mut exclude = glob::compile(&norm.default_exclude())?;
    exclude.extend(settings.exclude);
    let (include, exclude) = (Arc::new(include), Arc::new(exclude));
    let enabled = settings.enabled.unwrap_or(on);
    Ok(Configured {
        enabled,
        severity: settings.severity.or(group.severity).unwrap_or_else(|| norm.default_severity()),
        autocorrect: settings.fix.unwrap_or_else(|| norm.autocorrect()),
        include,
        exclude,
        options: settings.options,
        prepared: crate::norm::Prepared::default(),
        resources: Some(config.resources()),
        undecided,
        left_out: false,
        spent: None,
        overridden_on,
        forced: None,
        listed: false,
        base_enabled: enabled,
        own_enabled,
        own_severity,
        url: match norm.profile() {
            Profile::BuiltIn => Some(crate::docs::url(&config.docs_url, norm.id())),
            Profile::Lua => norm.url().map(str::to_string),
        },
        norm,
    })
}

pub(crate) fn on_by_default(norm: &dyn Norm) -> bool {
    match norm.profile() {
        Profile::Lua => true,
        Profile::BuiltIn => norm.on_by_default() && !norm.pending(),
    }
}

fn validate_options(norm: &dyn Norm, options: &Options, at: &str) -> Result<(), String> {
    if options.values.is_empty() {
        return Ok(());
    }
    if norm.profile() == Profile::BuiltIn {
        let entries = crate::norm::option_entries(norm.options());
        let refused: Vec<String> = entries
            .iter()
            .filter_map(|entry| entry.kind.refused(entry.name, options.values.get(entry.name)?))
            .collect();
        if !refused.is_empty() {
            return Err(format!("{at}: {}", refused.join("; ")));
        }
        let known: Vec<String> = entries.iter().map(|entry| entry.name.to_string()).collect();
        unknown_options(at, norm.id(), options, &known)?;
        if let Err(error) = norm.validate_options(options) {
            return Err(format!("{at}: {error}"));
        }
        return Ok(());
    }
    if let Some(declared) = norm.declared_options() {
        let names: Vec<String> = declared.iter().map(|option| option.name.clone()).collect();
        unknown_options(at, norm.id(), options, &names)?;
        let refused: Vec<String> = declared
            .iter()
            .filter_map(|option| option.kind?.refused(&option.name, options.values.get(&option.name)?))
            .collect();
        if !refused.is_empty() {
            return Err(format!("{at}: {}", refused.join("; ")));
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Variants {
    matched: Vec<usize>,
    built: HashMap<Vec<usize>, Vec<Configured>>,
}

impl Variants {
    pub(crate) fn pick<'a>(&'a mut self, base: &'a [Configured], config: &Config, path: &str) -> &'a [Configured] {
        if config.overrides.is_empty() {
            return base;
        }
        self.matched.clear();
        for (index, entry) in config.overrides.iter().enumerate() {
            if glob::any(&entry.files, path) {
                self.matched.push(index);
            }
        }
        if self.matched.is_empty() {
            return base;
        }
        if !self.built.contains_key(self.matched.as_slice()) {
            let variant = overridden(base, config, &self.matched);
            self.built.insert(self.matched.clone(), variant);
        }
        &self.built[self.matched.as_slice()]
    }
}

fn overridden(base: &[Configured], config: &Config, matched: &[usize]) -> Vec<Configured> {
    let mut variant = base.to_vec();
    for &index in matched {
        let entry = &config.overrides[index];
        if !entry.groups.is_empty() {
            for configured in &mut variant {
                let Some(group) = configured.norm.group().and_then(|group| entry.groups.get(&group)) else { continue };
                if let (Some(enabled), false) = (group.enabled, configured.own_enabled) {
                    match configured.forced {
                        None => {
                            configured.enabled =
                                enabled && (configured.enabled || on_by_default(configured.norm.as_ref()));
                        }
                        Some(true) => configured.enabled &= enabled,
                        Some(false) => {}
                    }
                }
                if let (Some(severity), false) = (group.severity, configured.own_severity) {
                    configured.severity = severity;
                }
            }
        }
        for (id, settings) in &entry.norms {
            let Some(configured) = variant.iter_mut().find(|configured| configured.norm.id() == id) else { continue };
            if let Some(enabled) = settings.enabled {
                match configured.forced {
                    None => configured.enabled = enabled,
                    Some(true) => configured.enabled &= enabled,
                    Some(false) => {}
                }
            }
            configured.own_enabled |= settings.enabled.is_some();
            configured.own_severity |= settings.severity.is_some();
            if let Some(severity) = settings.severity {
                configured.severity = severity;
            }
            if let Some(fix) = settings.fix {
                configured.autocorrect = fix;
            }
            for (key, value) in &settings.options.values {
                configured.options.values.insert(key.clone(), value.clone());
            }
        }
    }
    variant
}

const SETTINGS: [&str; 6] = ["enabled", "severity", "include", "exclude", "fix", "inherit_mode"];

fn unknown_options(at: &str, id: &str, options: &Options, known: &[String]) -> Result<(), String> {
    let unknown: Vec<&str> = options.values.keys().filter(|key| !known.contains(key)).map(String::as_str).collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let what = if unknown.len() == 1 { "is not an option" } else { "are not options" };
    let takes = if known.is_empty() {
        "it takes no options".to_string()
    } else {
        format!("its options are {}", known.join(", "))
    };
    let names = known.iter().map(String::as_str).chain(SETTINGS);
    let near = match unknown[..] {
        [only] => crate::suggest::nearest(only, names).map_or_default(|found| format!(" (did you mean {found:?}?)")),
        _ => String::new(),
    };
    Err(format!("{at}: {} {what} of {id}{near}; {takes}, besides {}", unknown.join(", "), SETTINGS.join(", ")))
}

pub(crate) struct Manifest {
    pub path: PathBuf,
    pub directory: String,
    pub text: Option<String>,
}

pub(crate) struct Walked {
    pub manifests: Vec<Manifest>,
    pub headers: Vec<(PathBuf, String)>,
    pub packages: Vec<Nested>,
}

pub(crate) struct Nested {
    base: String,
    layout: crate::project::Layout,
    mode: LanguageMode,
}

impl Nested {
    pub(crate) fn base(&self) -> &str {
        &self.base
    }

    pub(crate) fn into_layout(self) -> crate::project::Layout {
        self.layout
    }
}

fn nested<'a>(packages: &'a [Nested], relative: &str) -> Option<&'a Nested> {
    packages
        .iter()
        .filter(|nested| relative.strip_prefix(nested.base.as_str()).is_some_and(|rest| rest.starts_with('/')))
        .max_by_key(|nested| nested.base.len())
}

enum Above<'a> {
    Read(&'a Nested),
    Manifest(&'a str),
    Root,
}

fn package_above<'a>(config: &Config, packages: &'a [Nested], relative: &'a str) -> Above<'a> {
    let mut directory = relative;
    while let Some((parent, _)) = directory.rsplit_once('/') {
        directory = parent;
        if let Some(read) = packages.iter().find(|nested| nested.base == directory) {
            return Above::Read(read);
        }
        if config.root.join(directory).join("Package.swift").is_file() {
            return Above::Manifest(directory);
        }
    }
    Above::Root
}

pub(crate) fn modes_outside_walk(config: &Config, packages: &[Nested], relatives: &[&str]) -> Vec<LanguageMode> {
    if config.language_mode_set {
        return vec![config.language_mode; relatives.len()];
    }
    let mut modes = vec![config.language_mode; relatives.len()];
    let mut unread: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, &relative) in relatives.iter().enumerate() {
        modes[index] = match package_above(config, packages, relative) {
            Above::Read(read) => read.layout.mode_of(relative).unwrap_or(read.mode),
            Above::Manifest(directory) => {
                unread.entry(directory).or_default().push(index);
                continue;
            }
            Above::Root => config.seed.mode_of(relative).unwrap_or(config.language_mode),
        };
    }
    for (directory, indices) in unread {
        let Some(package) = package_mode(&config.root.join(directory).join("Package.swift")) else {
            for index in indices {
                modes[index] = LanguageMode::Unknown;
            }
            continue;
        };
        let versions = crate::project::read_version_manifests_in(&config.root.join(directory));
        let layout = crate::project::Layout::of_packages(directory, &package, &versions);
        let fallback = crate::config::package_language_mode_of(&package, &versions);
        for index in indices {
            modes[index] = layout.mode_of(relatives[index]).unwrap_or(fallback);
        }
    }
    modes
}

pub(crate) fn walk(
    config: &Config,
    paths: &[PathBuf],
    named: &[String],
    cancelled: &dyn Fn() -> bool,
    emit: &mut dyn FnMut(PathBuf, String, LanguageMode, Handed),
) -> Result<Walked, String> {
    let root = std::fs::canonicalize(&config.root).map_err(|error| format!("{}: {error}", config.root.display()))?;
    let mut named: Vec<String> = named.iter().filter(|path| !path.is_empty()).cloned().collect();
    named.sort_unstable();
    let walk = Walk {
        root: &root,
        config,
        named,
        cancelled,
        projects: std::cell::RefCell::new(Vec::new()),
        headers: std::cell::RefCell::new(Vec::new()),
        packages: std::cell::RefCell::new(Vec::new()),
    };
    walk_from(&walk, paths, emit)?;
    Ok(Walked {
        manifests: walk.projects.into_inner(),
        headers: walk.headers.into_inner(),
        packages: walk.packages.into_inner(),
    })
}

struct Origin {
    repo: Repo,
    patterns: Vec<Patterns>,
    dir: String,
}

fn origin(start: &Path) -> Option<Origin> {
    if std::fs::symlink_metadata(start.join(".git")).is_ok() {
        return None;
    }
    let (top, git) = start.ancestors().skip(1).find_map(|ancestor| {
        std::fs::symlink_metadata(ancestor.join(".git")).ok().map(|git| (ancestor, git.file_type()))
    })?;
    let mut patterns = Vec::new();
    let mut current = top.to_path_buf();
    let mut dir = String::new();
    for component in start.strip_prefix(top).ok()?.components() {
        patterns.extend(Patterns::read(&current.join(".gitignore"), &dir));
        let name = component.as_os_str().to_string_lossy();
        current.push(component);
        dir = if dir.is_empty() { name.into_owned() } else { format!("{dir}/{name}") };
    }
    Some(Origin { repo: Repo::open(top, Some(git)), patterns, dir })
}

fn from_origin<R>(start: &Path, then: impl FnOnce(Option<Place<'_>>) -> R) -> R {
    match origin(start) {
        Some(Origin { repo, patterns, dir }) => {
            let rules = Rules { patterns, parent: None };
            then(Some(Place { repo: &repo, rules: Some(&rules), dir: &dir }))
        }
        None => then(None),
    }
}

fn scoped<R>(
    real: &Path,
    path: &Path,
    entries: &[NamedEntry],
    start: bool,
    place: Option<Place<'_>>,
    then: impl FnOnce(Option<Place<'_>>) -> R,
) -> R {
    let local = |place: Option<Place<'_>>| {
        if let Some(current) = place
            && has_entry(entries, ".gitignore")
            && let Some(patterns) = Patterns::read(&path.join(".gitignore"), current.dir)
        {
            let rules = Rules { patterns: vec![patterns], parent: current.rules };
            return then(Some(Place { rules: Some(&rules), ..current }));
        }
        then(place)
    };
    if has_entry(entries, ".git") {
        // A directory listing can expose a .git entry whose attributes cannot be read.
        let repo = Repo::open(real, None);
        local(Some(Place { repo: &repo, rules: None, dir: "" }))
    } else if start {
        from_origin(real, local)
    } else {
        local(place)
    }
}

type NamedEntry = (std::ffi::OsString, std::fs::DirEntry);

fn named_entries(directory: &Path) -> std::io::Result<Vec<NamedEntry>> {
    let mut entries = std::fs::read_dir(directory)?
        .map(|entry| entry.map(|entry| (entry.file_name(), entry)))
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort_unstable_by(|(first, _), (second, _)| first.cmp(second));
    Ok(entries)
}

fn has_entry(entries: &[NamedEntry], name: &str) -> bool {
    entries.binary_search_by(|(known, _)| known.as_os_str().cmp(name.as_ref())).is_ok()
}

fn projects_first(entries: &[NamedEntry]) -> impl Iterator<Item = &NamedEntry> {
    let project =
        |name: &std::ffi::OsStr| Path::new(name).extension().is_some_and(|extension| extension == "xcodeproj");
    entries.iter().filter(move |(name, _)| project(name)).chain(entries.iter().filter(move |(name, _)| !project(name)))
}

pub(crate) fn slash_path(relative: &Path) -> String {
    relative.components().map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn relevant(name: &std::ffi::OsStr, directory: bool) -> bool {
    directory || Path::new(name).extension().is_some_and(|extension| extension == "swift" || extension == "h")
}

#[derive(PartialEq)]
enum Named {
    Exactly,
    Inside,
    No,
}

struct Start<'a> {
    original: &'a Path,
    path: PathBuf,
    kind: std::io::Result<std::fs::FileType>,
    canonical: Option<PathBuf>,
}

fn walk_from(
    walk: &Walk<'_>,
    paths: &[PathBuf],
    emit: &mut dyn FnMut(PathBuf, String, LanguageMode, Handed),
) -> Result<(), String> {
    let current = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut links = Links::default();
    let starts: Vec<_> = paths
        .iter()
        .map(|original| {
            let path = current.join(original);
            let kind = std::fs::symlink_metadata(&path).map(|metadata| metadata.file_type());
            let canonical = if original.as_os_str() == walk.config.root.as_os_str() {
                Some(walk.root.to_path_buf())
            } else {
                std::fs::canonicalize(&path).ok()
            };
            if walk.config.follow_symlinks
                && kind.as_ref().is_ok_and(|kind| !kind.is_symlink())
                && let Some(canonical) = &canonical
            {
                links.starts.push(canonical.clone());
            }
            Start { original, path, kind, canonical }
        })
        .collect();
    let mut select = |file: PathBuf, relative: Option<String>, mode: LanguageMode, handed: Handed| {
        if let Some(relative) = relative {
            emit(file, relative, mode, handed);
        }
    };
    if let [start] = starts.as_slice() {
        walk.start(start, &mut links, &mut select)?;
        links.flush(&mut select);
        return Ok(());
    }
    let mut found = BTreeMap::new();
    let mut gather = |file, relative, mode, handed| {
        found.insert(file, (relative, mode, handed));
    };
    for start in &starts {
        walk.start(start, &mut links, &mut gather)?;
    }
    links.flush(&mut gather);
    for (file, (relative, mode, handed)) in found {
        select(file, relative, mode, handed);
    }
    Ok(())
}

pub(crate) type Handed = Option<Box<SourceFile>>;

// Keep rejected visits so they can replace earlier visits to the same path.
type Found<'a> = dyn FnMut(PathBuf, Option<String>, LanguageMode, Handed) + 'a;

fn package_mode(manifest: &Path) -> Option<crate::project::Package> {
    let text = std::fs::read_to_string(manifest).ok()?;
    Some(crate::project::Package::read(&SourceFile::parse("Package.swift", text)))
}

fn package_handed(manifest: &Path, path: &str) -> Option<(crate::project::Package, Box<SourceFile>)> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let file = SourceFile::parse(path, text);
    Some((crate::project::Package::read(&file), Box::new(file)))
}

#[derive(Default)]
struct Links {
    starts: Vec<PathBuf>,
    emitted: HashSet<PathBuf>,
    plain: HashSet<PathBuf>,
    pending: Vec<(PathBuf, String, LanguageMode, Handed, PathBuf)>,
}

impl Links {
    fn flush(&mut self, found: &mut Found<'_>) {
        for (path, relative, mode, handed, real) in std::mem::take(&mut self.pending) {
            if !self.plain.contains(&real) && self.emitted.insert(real) {
                found(path, Some(relative), mode, handed);
            }
        }
    }
}

struct Chain<'a> {
    real: &'a Path,
    parent: Option<&'a Chain<'a>>,
}

impl Chain<'_> {
    fn contains(&self, real: &Path) -> bool {
        let mut link = Some(self);
        while let Some(chain) = link {
            if chain.real == real {
                return true;
            }
            link = chain.parent;
        }
        false
    }
}

struct Spot<'a> {
    path: &'a Path,
    logical: &'a Path,
    real: &'a Path,
}

struct Plain<'a> {
    path: PathBuf,
    canonical: Option<&'a Path>,
}

struct Walk<'a> {
    root: &'a Path,
    config: &'a Config,
    named: Vec<String>,
    cancelled: &'a dyn Fn() -> bool,
    projects: std::cell::RefCell<Vec<Manifest>>,
    headers: std::cell::RefCell<Vec<(PathBuf, String)>>,
    packages: std::cell::RefCell<Vec<Nested>>,
}

impl Walk<'_> {
    fn file_mode(&self, relative: Option<&str>, inherited: LanguageMode) -> LanguageMode {
        let Some(relative) = relative.filter(|_| !self.config.language_mode_set) else { return inherited };
        let packages = self.packages.borrow();
        let found = match nested(&packages, relative) {
            Some(nested) => nested.layout.mode_of(relative),
            None => self.config.seed.mode_of(relative),
        };
        found.unwrap_or(inherited)
    }

    fn note_header(&self, path: &Path, relative: impl FnOnce() -> Option<String>) {
        if path.extension().is_some_and(|extension| extension == "h")
            && let Some(relative) = relative()
            && !glob::any(&self.config.exclude, &relative)
        {
            self.headers.borrow_mut().push((path.to_path_buf(), relative));
        }
    }

    fn relative(&self, canonical: &Path) -> Option<String> {
        Some(slash_path(canonical.strip_prefix(self.root).ok()?))
    }

    fn selects(&self, relative: &str) -> bool {
        glob::any(&self.config.include, relative) && !glob::any(&self.config.exclude, relative)
    }

    fn project_bundle(&self, spot: &Spot<'_>) -> bool {
        if spot.path.extension().is_none_or(|extension| extension != "xcodeproj") {
            return false;
        }
        let excluded = [spot.logical, spot.real].into_iter().any(|path| {
            self.relative(path)
                .is_some_and(|relative| self.config.exclude.iter().any(|glob| glob.covers_directory(&relative)))
        });
        if !excluded && let Some(directory) = spot.logical.parent().and_then(|parent| self.relative(parent)) {
            let path = crate::project::xcode_manifest(spot.path);
            if !self.config.language_mode_set && path.extension().is_some_and(|extension| extension == "xcproj") {
                self.config.seed.remember_xcproj(&path, &directory);
            }
            self.projects.borrow_mut().push(Manifest { path, directory, text: None });
        }
        true
    }

    fn skips(&self, relative: Option<&str>) -> bool {
        let Some(relative) = relative else { return false };
        if relative.is_empty() {
            return false;
        }
        self.config.exclude.iter().any(|glob| glob.covers_directory(relative))
            || !self.config.include.iter().any(|glob| glob.may_match_under(relative))
    }

    fn named(&self, real: &Path) -> Named {
        if self.named.is_empty() {
            return Named::No;
        }
        let Some(relative) = self.relative(real) else { return Named::No };
        if self.named.binary_search(&relative).is_ok() {
            return Named::Exactly;
        }
        let prefix = format!("{relative}/");
        let at = self.named.partition_point(|named| named.as_str() < prefix.as_str());
        if self.named.get(at).is_some_and(|named| named.starts_with(&prefix)) { Named::Inside } else { Named::No }
    }

    fn mode_below(
        &self,
        chain: Option<&Chain<'_>>,
        entries: &[NamedEntry],
        directory: &Path,
        relative: Option<&str>,
        inherited: LanguageMode,
    ) -> (LanguageMode, Handed) {
        if chain.is_none() || self.config.language_mode_set || !has_entry(entries, "Package.swift") {
            return (inherited, None);
        }
        let manifest = directory.join("Package.swift");
        let (package, handed) = match relative {
            Some(relative) => {
                let Some((package, file)) = package_handed(&manifest, &format!("{relative}/Package.swift")) else {
                    return (LanguageMode::Unknown, None);
                };
                (package, Some(file))
            }
            None => {
                let Some(package) = package_mode(&manifest) else { return (LanguageMode::Unknown, None) };
                (package, None)
            }
        };
        let versions =
            crate::project::read_version_manifests(directory, entries.iter().map(|(name, _)| name.as_os_str()));
        let mode = crate::config::package_language_mode_of(&package, &versions);
        if let Some(relative) = relative {
            let layout = crate::project::Layout::of_packages(relative, &package, &versions);
            self.packages.borrow_mut().push(Nested { base: relative.to_string(), layout, mode });
        }
        (mode, handed)
    }

    fn admit(&self, at: At<'_>, path: &str, directory: bool, real: &Path) -> Option<bool> {
        let Some(place) = at.place else { return Some(at.restricted) };
        if !at.restricted && !place.ignored(path, directory) {
            return Some(false);
        }
        let named = self.named(real);
        if named == Named::Exactly || place.repo.tracks(path) {
            return Some(false);
        }
        (directory && (named == Named::Inside || place.repo.holds(path))).then_some(true)
    }

    fn start(&self, start: &Start<'_>, links: &mut Links, found: &mut Found<'_>) -> Result<(), String> {
        let path = start.path.as_path();
        let canonical = start.canonical.as_deref().unwrap_or(path);
        let error_at = |error: &std::io::Error| format!("{}: {error}", start.original.display());
        let file_type = *start.kind.as_ref().map_err(error_at)?;
        let result = (|| {
            let at = At { place: None, restricted: false, mode: self.config.language_mode, manifest: None };
            if file_type.is_symlink() && self.config.follow_symlinks {
                let Some(real) = &start.canonical else { return Ok(()) };
                let logical = match (path.parent().map(std::fs::canonicalize), path.file_name()) {
                    (Some(Ok(parent)), Some(name)) => parent.join(name),
                    _ => path.to_path_buf(),
                };
                let Ok(metadata) = std::fs::metadata(path) else { return Ok(()) };
                let spot = Spot { path, logical: &logical, real };
                return self.enter(&spot, metadata.file_type(), None, at, links, found);
            }
            let canonical = (canonical.as_os_str() != path.as_os_str()).then_some(canonical);
            self.visit(Plain { path: path.to_path_buf(), canonical }, file_type, None, at, links, found)
        })();
        result.map_err(|error| error_at(&error))
    }

    fn visit(
        &self,
        Plain { path, canonical }: Plain<'_>,
        file_type: std::fs::FileType,
        chain: Option<&Chain<'_>>,
        at: At<'_>,
        links: &mut Links,
        found: &mut Found<'_>,
    ) -> std::io::Result<()> {
        let real = canonical.unwrap_or(&path);
        if file_type.is_file() {
            if path.extension().is_some_and(|extension| extension == "swift") {
                let relative = self.relative(real);
                let mode = self.file_mode(relative.as_deref(), at.mode);
                let relative = relative.filter(|relative| self.selects(relative));
                if !links.starts.is_empty() && relative.is_some() {
                    links.plain.insert(real.to_path_buf());
                }
                let handed = at.handed(&path);
                found(path, relative, mode, handed);
            } else {
                self.note_header(&path, || self.relative(real));
            }
            return Ok(());
        }
        if !file_type.is_dir() {
            return Ok(());
        }
        if self.project_bundle(&Spot { path: &path, logical: real, real }) {
            return Ok(());
        }
        let relative = self.relative(real);
        if path.file_name().is_some_and(|name| name == ".git") || self.skips(relative.as_deref()) {
            return Ok(());
        }
        let here = Chain { real, parent: chain };
        let entries = named_entries(&path)?;
        let (mode, handed) = self.mode_below(chain, &entries, &path, relative.as_deref(), at.mode);
        let manifest = std::cell::RefCell::new(handed);
        scoped(real, &path, &entries, chain.is_none(), at.place, |place| {
            let mut scratch = String::new();
            for (name, entry) in projects_first(&entries) {
                if (self.cancelled)() {
                    return Ok(());
                }
                let file_type = entry.file_type()?;
                let child =
                    Child { name, place, restricted: at.restricted, mode, scratch: &mut scratch, manifest: &manifest };
                if file_type.is_symlink() && self.config.follow_symlinks {
                    self.linked(&path.join(name), &real.join(name), Some(&here), child, links, found)?;
                    continue;
                }
                if !relevant(name, file_type.is_dir()) {
                    continue;
                }
                let child_path = path.join(name);
                let child_real = canonical.map(|canonical| canonical.join(name));
                if let Some(at) = child.admitted(self, file_type.is_dir(), child_real.as_deref().unwrap_or(&child_path))
                {
                    let plain = Plain { path: child_path, canonical: child_real.as_deref() };
                    self.visit(plain, file_type, Some(&here), at, links, found)?;
                }
            }
            Ok(())
        })
    }

    fn linked(
        &self,
        path: &Path,
        logical: &Path,
        chain: Option<&Chain<'_>>,
        child: Child<'_>,
        links: &mut Links,
        found: &mut Found<'_>,
    ) -> std::io::Result<()> {
        let Ok(metadata) = std::fs::metadata(path) else { return Ok(()) };
        if !relevant(child.name, metadata.is_dir()) {
            return Ok(());
        }
        let Ok(real) = std::fs::canonicalize(path) else { return Ok(()) };
        let spot = Spot { path, logical, real: &real };
        if let Some(at) = child.admitted(self, metadata.is_dir(), logical) {
            self.enter(&spot, metadata.file_type(), chain, at, links, found)?;
        }
        Ok(())
    }

    fn enter(
        &self,
        spot: &Spot<'_>,
        kind: std::fs::FileType,
        chain: Option<&Chain<'_>>,
        at: At<'_>,
        links: &mut Links,
        found: &mut Found<'_>,
    ) -> std::io::Result<()> {
        let real_relative = self.relative(spot.real);
        if kind.is_file() {
            if spot.path.extension().is_none_or(|extension| extension != "swift") {
                if spot.path.extension().is_some_and(|extension| extension == "h")
                    && links.emitted.insert(spot.real.to_path_buf())
                {
                    self.note_header(spot.path, || self.relative(spot.logical));
                }
                return Ok(());
            }
            let Some(relative) = self.relative(spot.logical) else { return Ok(()) };
            let excluded = |relative: &String| glob::any(&self.config.exclude, relative);
            if excluded(&relative) || real_relative.as_ref().is_some_and(excluded) {
                return Ok(());
            }
            if !glob::any(&self.config.include, &relative) {
                return Ok(());
            }
            if self.may_be_reached_plainly(spot.real, links) {
                let mode = self.file_mode(Some(&relative), at.mode);
                links.pending.push((
                    spot.path.to_path_buf(),
                    relative,
                    mode,
                    at.handed(spot.path),
                    spot.real.to_path_buf(),
                ));
                return Ok(());
            }
            if links.emitted.insert(spot.real.to_path_buf()) {
                let mode = self.file_mode(Some(&relative), at.mode);
                found(spot.path.to_path_buf(), Some(relative), mode, at.handed(spot.path));
            }
            return Ok(());
        }
        if !kind.is_dir() {
            return Ok(());
        }
        if self.project_bundle(spot) {
            return Ok(());
        }
        let relative = self.relative(spot.logical);
        if spot.path.file_name().is_some_and(|name| name == ".git") || self.skips(relative.as_deref()) {
            return Ok(());
        }
        if let Some(relative) = &real_relative
            && !relative.is_empty()
            && self.config.exclude.iter().any(|glob| glob.covers_directory(relative))
        {
            return Ok(());
        }
        if chain.is_some_and(|chain| chain.contains(spot.real)) {
            return Ok(());
        }
        let here = Chain { real: spot.real, parent: chain };
        let entries = named_entries(spot.path)?;
        let (mode, handed) = self.mode_below(chain, &entries, spot.path, relative.as_deref(), at.mode);
        let manifest = std::cell::RefCell::new(handed);
        scoped(spot.real, spot.path, &entries, chain.is_none(), at.place, |place| {
            let mut scratch = String::new();
            for (name, entry) in projects_first(&entries) {
                if (self.cancelled)() {
                    return Ok(());
                }
                let file_type = entry.file_type()?;
                if !file_type.is_symlink() && !relevant(name, file_type.is_dir()) {
                    continue;
                }
                let path = spot.path.join(name);
                let logical = spot.logical.join(name);
                let child =
                    Child { name, place, restricted: at.restricted, mode, scratch: &mut scratch, manifest: &manifest };
                if file_type.is_symlink() {
                    self.linked(&path, &logical, Some(&here), child, links, found)?;
                    continue;
                }
                let real = spot.real.join(name);
                if let Some(at) = child.admitted(self, file_type.is_dir(), &logical) {
                    self.enter(
                        &Spot { path: &path, logical: &logical, real: &real },
                        file_type,
                        Some(&here),
                        at,
                        links,
                        found,
                    )?;
                }
            }
            Ok(())
        })
    }

    fn may_be_reached_plainly(&self, real: &Path, links: &Links) -> bool {
        links.starts.iter().any(|start| {
            if !real.starts_with(start) || real.extension().is_none_or(|extension| extension != "swift") {
                return false;
            }
            let Some(relative) = self.relative(real) else { return false };
            if !self.selects(&relative) {
                return false;
            }
            for directory in real.ancestors().skip(1) {
                if directory.file_name().is_some_and(|name| name == ".git")
                    || self.skips(self.relative(directory).as_deref())
                {
                    return false;
                }
                if directory == start {
                    break;
                }
            }
            true
        })
    }
}

#[derive(Clone, Copy)]
struct At<'a> {
    place: Option<Place<'a>>,
    restricted: bool,
    mode: LanguageMode,
    manifest: Option<&'a std::cell::RefCell<Handed>>,
}

impl At<'_> {
    fn handed(&self, path: &Path) -> Handed {
        if path.file_name().is_some_and(|name| name == "Package.swift") {
            return self.manifest?.borrow_mut().take();
        }
        None
    }
}

struct Child<'a> {
    name: &'a std::ffi::OsStr,
    place: Option<Place<'a>>,
    restricted: bool,
    mode: LanguageMode,
    scratch: &'a mut String,
    manifest: &'a std::cell::RefCell<Handed>,
}

impl<'a> Child<'a> {
    fn admitted(self, walk: &Walk<'_>, directory: bool, real: &Path) -> Option<At<'a>> {
        let mode = self.mode;
        let manifest = Some(self.manifest);
        let at = At { place: self.place, restricted: self.restricted, mode, manifest };
        let Some(place) = self.place else {
            return Some(at);
        };
        let path = self.scratch;
        path.clear();
        if !place.dir.is_empty() {
            path.push_str(place.dir);
            path.push('/');
        }
        path.push_str(&self.name.to_string_lossy());
        let restricted = walk.admit(at, path, directory, real)?;
        Some(At { place: Some(Place { dir: path, ..place }), restricted, mode, manifest })
    }
}

pub(crate) struct Raw {
    suppressions: Suppressions,
    findings: Vec<Finding>,
    pending: Vec<Pending>,
    names: String,
    held: Option<Box<Held>>,
}

#[derive(Default)]
struct Held {
    shapes: Box<[Shape]>,
    deferred: Box<[&'static str]>,
}

impl Raw {
    fn deferred(&self) -> bool {
        self.held.as_ref().is_some_and(|held| !held.deferred.is_empty())
    }

    pub(crate) fn needs_tree(&self) -> bool {
        self.deferred()
    }

    pub(crate) fn unjudged(&self, file: &SourceFile, norms: &[Configured]) -> Vec<String> {
        if !norms.iter().any(|configured| configured.left_out) {
            return Vec::new();
        }
        self.suppressions.unjudged(file, norms).into_iter().map(str::to_string).collect()
    }

    pub(crate) fn has_queries(&self) -> bool {
        !self.pending.is_empty() || self.deferred() || self.queries().next().is_some()
    }

    fn queries(&self) -> impl Iterator<Item = &crate::module::Query> {
        self.findings.iter().filter_map(|finding| finding.unless.as_ref())
    }

    pub(crate) fn asks_for_modules(&self, index: &Index) -> bool {
        self.queries().any(|query| index.asks_for_modules(query))
            || self.pending.iter().any(|pending| index.check_asks_for_modules(&pending.check))
    }

    pub(crate) fn offsets(&self) -> impl Iterator<Item = usize> + '_ {
        self.findings
            .iter()
            .flat_map(|finding| {
                [finding.start, finding.end]
                    .into_iter()
                    .chain(finding.fix.iter().flat_map(|edit| [edit.start, edit.end]))
            })
            .chain(self.pending.iter().flat_map(|pending| [pending.start(), pending.end()]))
            .chain(self.suppressions.offsets())
    }
}

pub(crate) struct Placed<'a> {
    pub raw: Raw,
    pub index: &'a Index,
    pub slot: usize,
}

pub(crate) fn raw_file(norms: &[Configured], file: &SourceFile) -> Result<Raw, String> {
    raw_selected(norms, file, true)
}

pub(crate) fn raw_context(norms: &[Configured], file: &SourceFile) -> Option<Result<Raw, String>> {
    let mut norms = norms
        .iter()
        .filter(|configured| configured.enabled && !configured.norm.file_local() && configured.applies_to(&file.path))
        .peekable();
    norms.peek()?;
    Some(raw_for(norms, file))
}

fn raw_selected(norms: &[Configured], file: &SourceFile, select: bool) -> Result<Raw, String> {
    let norms = norms.iter().filter(|configured| !select || (configured.enabled && configured.applies_to(&file.path)));
    raw_for(norms, file)
}

fn raw_for<'a>(norms: impl Iterator<Item = &'a Configured>, file: &SourceFile) -> Result<Raw, String> {
    let suppressions = Suppressions::read(file);
    let mut raw = Raw { suppressions, findings: Vec::new(), pending: Vec::new(), names: String::new(), held: None };
    let (mut shapes, mut deferred) = (Vec::new(), Vec::new());
    run_norms(norms, file, &mut raw, (&mut shapes, &mut deferred))?;
    if !shapes.is_empty() || !deferred.is_empty() {
        raw.held = Some(Box::new(Held { shapes: shapes.into_boxed_slice(), deferred: deferred.into_boxed_slice() }));
    }
    Ok(raw)
}

fn settle(
    norms: &[Configured],
    file: &SourceFile,
    select: bool,
    placed: Option<Placed<'_>>,
) -> Result<(Suppressions, Vec<Finding>), String> {
    let (Raw { suppressions, mut findings, pending, names, held }, index) = match placed {
        Some(Placed { raw, index, slot }) => (raw, Some((index, slot))),
        None => (raw_selected(norms, file, select)?, None),
    };
    let Held { shapes, deferred } = held.map(|held| *held).unwrap_or_default();
    if !pending.is_empty() || !deferred.is_empty() || findings.iter().any(|finding| finding.unless.is_some()) {
        let alone;
        let (index, slot) = match index {
            Some(found) => found,
            None => {
                alone = Index::alone(file);
                (&alone, 0)
            }
        };
        findings.retain(|finding| {
            finding.unless.as_ref().is_none_or(|query| {
                let before = crate::sdk::gaps();
                let answered = index.answers(query, slot);
                if answered && crate::sdk::gaps() != before {
                    crate::sdk::record_unjudged(&finding.norm, 1);
                }
                !answered
            })
        });
        let kept = |pending: &&Pending| {
            let before = crate::sdk::gaps();
            let kept = index.keeps(&pending.check, pending.name(&names), slot);
            if !kept && crate::sdk::gaps() != before {
                crate::sdk::record_unjudged(pending.norm(&shapes), 1);
            }
            kept
        };
        let unset = Options::default();
        let options: Vec<&Options> = shapes
            .iter()
            .map(|shape| {
                let owner = norms.iter().find(|configured| configured.norm.id() == shape.norm);
                owner.map_or(&unset, |configured| &configured.options)
            })
            .collect();
        findings.extend(
            pending.iter().filter(kept).map(|pending| pending.finding(&shapes, &names, options[pending.shape()])),
        );
        for &id in &deferred {
            if let Some(configured) = norms.iter().find(|configured| configured.norm.id() == id) {
                let mut reporter = Reporter::new(id, configured.severity);
                reporter.prepared = Some(&configured.prepared);
                reporter.resources = configured.resources.as_deref();
                reporter.index = Some(index);
                let before = crate::sdk::gaps();
                run_one(configured, file, &mut reporter)?;
                if crate::sdk::gaps() != before {
                    crate::sdk::record_unjudged(id, crate::sdk::gaps() - before);
                }
                findings.extend(reporter.findings);
            }
        }
    }
    let judged = suppressions.judge(file, norms, select, &findings);
    findings.extend(judged);
    record_findings(norms, &findings);
    Ok((suppressions, findings))
}

fn record_findings(norms: &[Configured], findings: &[Finding]) {
    if findings.is_empty() || !norms.iter().any(|configured| configured.spent.is_some()) {
        return;
    }
    let mut last: Option<(&str, &Spent)> = None;
    for finding in findings {
        if let Some((id, spent)) = last
            && id == finding.norm
        {
            spent.add_finding();
            continue;
        }
        if let Some(configured) = norms.iter().find(|configured| configured.norm.id() == finding.norm)
            && let Some(spent) = configured.spent.as_deref()
        {
            spent.add_finding();
            last = Some((configured.norm.id(), spent));
        }
    }
}

pub(crate) fn check_file(
    norms: &[Configured],
    file: &SourceFile,
    placed: Option<Placed<'_>>,
) -> Result<Vec<Finding>, String> {
    check_selected(norms, file, true, placed)
}

pub(crate) type SuppressedFinding = (Finding, Option<String>);

pub(crate) fn check_file_keeping_suppressed(
    norms: &[Configured],
    file: &SourceFile,
    placed: Option<Placed<'_>>,
) -> Result<(Vec<Finding>, Vec<SuppressedFinding>), String> {
    keeping_suppressed(norms, file, true, placed)
}

fn keeping_suppressed(
    norms: &[Configured],
    file: &SourceFile,
    select: bool,
    placed: Option<Placed<'_>>,
) -> Result<(Vec<Finding>, Vec<SuppressedFinding>), String> {
    let (suppressions, mut findings) = settle(norms, file, select, placed)?;
    let mut suppressed = Vec::new();
    let mut kept = Vec::new();
    for finding in findings.drain(..) {
        match suppressions.reason_covering(&finding.norm, file.line_of(finding.start)) {
            Some(reason) => suppressed.push((finding, reason)),
            None => kept.push(finding),
        }
    }
    kept.sort_by(|first, second| (first.start, &first.norm).cmp(&(second.start, &second.norm)));
    suppressed.sort_by(|(first, _), (second, _)| (first.start, &first.norm).cmp(&(second.start, &second.norm)));
    Ok((kept, suppressed))
}

fn run_norms<'a>(
    norms: impl Iterator<Item = &'a Configured>,
    file: &SourceFile,
    raw: &mut Raw,
    held: (&mut Vec<Shape>, &mut Vec<&'static str>),
) -> Result<(), String> {
    let (all_shapes, deferred) = held;
    for configured in norms {
        let mut reporter = Reporter::new(configured.norm.id(), configured.severity);
        reporter.prepared = Some(&configured.prepared);
        reporter.resources = configured.resources.as_deref();
        run_one(configured, file, &mut reporter)?;
        if reporter.deferred {
            deferred.push(configured.norm.id());
            continue;
        }
        raw.findings.extend(reporter.findings);
        let names = u32::try_from(raw.names.len()).unwrap_or(u32::MAX);
        let shapes = u32::try_from(all_shapes.len()).unwrap_or(u32::MAX);
        raw.names.push_str(&reporter.names);
        all_shapes.extend(reporter.shapes.into_iter().map(|shape| Shape { norm: configured.norm.id(), ..shape }));
        raw.pending.extend(reporter.pending.into_iter().map(|pending| Pending {
            name: (pending.name.0 + names, pending.name.1 + names),
            shape: pending.shape + shapes,
            ..pending
        }));
    }
    Ok(())
}

fn run_one(configured: &Configured, file: &SourceFile, reporter: &mut Reporter<'_>) -> Result<(), String> {
    let started = configured.spent.as_ref().map(|_| Instant::now());
    let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        configured.norm.check(file, &configured.options, reporter)
    }));
    checked.map_err(|panic| panicked(configured.norm.id(), panic.as_ref()))??;
    if let (Some(spent), Some(started)) = (&configured.spent, started) {
        spent.add_time(started.elapsed());
    }
    Ok(())
}

fn panicked(id: &str, panic: &(dyn std::any::Any + Send)) -> String {
    let detail = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("no message");
    format!("{id} panicked: {detail}")
}

fn check_selected(
    norms: &[Configured],
    file: &SourceFile,
    select: bool,
    placed: Option<Placed<'_>>,
) -> Result<Vec<Finding>, String> {
    let (suppressions, mut findings) = settle(norms, file, select, placed)?;
    findings.retain(|finding| !suppressions.covers(&finding.norm, file.line_of(finding.start)));
    findings.sort_by(|first, second| (first.start, &first.norm).cmp(&(second.start, &second.norm)));
    Ok(findings)
}

pub(crate) fn can_fix(norms: &[Configured], finding: &Finding, unsafe_fixes: bool) -> bool {
    if finding.fix.is_empty() {
        return false;
    }
    let Some(configured) = norms.iter().find(|configured| configured.norm.id() == finding.norm) else { return false };
    match configured.autocorrect {
        Autocorrect::None => false,
        Autocorrect::Safe => true,
        Autocorrect::Unsafe => unsafe_fixes,
    }
}

pub(crate) fn non_overlapping_fixes<'a>(findings: impl Iterator<Item = &'a Finding>) -> (Vec<&'a Edit>, usize) {
    let mut taken: BTreeMap<usize, usize> = BTreeMap::new();
    let mut accepted = Vec::new();
    let mut count = 0;
    for finding in findings {
        let span = |edit: &Edit| (edit.start, edit.end.max(edit.start + 1));
        let mut own: Vec<(usize, usize)> = finding.fix.iter().map(|edit| (edit.start, edit.end)).collect();
        own.sort_unstable();
        if own.windows(2).any(|pair| pair[1].0 < pair[0].1) {
            continue;
        }
        let overlaps = finding.fix.iter().any(|edit| {
            let (start, end) = span(edit);
            taken.range(..end).next_back().is_some_and(|(_, &taken_end)| start < taken_end)
        });
        if overlaps {
            continue;
        }
        for edit in &finding.fix {
            let (start, end) = span(edit);
            let widest = taken.get(&start).map_or(end, |&known| known.max(end));
            taken.insert(start, widest);
        }
        accepted.extend(finding.fix.iter());
        count += 1;
    }
    (accepted, count)
}

pub(crate) struct Fixed {
    pub file: SourceFile,
    pub applied: usize,
    pub stopped: Option<String>,
    pub kept: Vec<Finding>,
    pub suppressed: Vec<SuppressedFinding>,
}

pub(crate) fn unfixed(norms: &[Configured], file: SourceFile, placed: Option<Placed<'_>>) -> Result<Fixed, String> {
    let (kept, suppressed) = keeping_suppressed(norms, &file, true, placed)?;
    Ok(Fixed { file, applied: 0, stopped: None, kept, suppressed })
}

pub(crate) fn fix_file(
    norms: &[Configured],
    file: SourceFile,
    unsafe_fixes: bool,
    mode: LanguageMode,
    placed: Option<Placed<'_>>,
) -> Result<Fixed, String> {
    fix_selected(norms, file, unsafe_fixes, true, mode, placed)
}

fn fix_selected(
    norms: &[Configured],
    mut file: SourceFile,
    unsafe_fixes: bool,
    select: bool,
    mode: LanguageMode,
    placed: Option<Placed<'_>>,
) -> Result<Fixed, String> {
    let mut applied = 0;
    let index = placed.as_ref().map(|placed| (placed.index, placed.slot));
    let mut placed = placed;
    if file.has_errors() {
        let stopped = Some(format!("not fixed, the file does not read cleanly: {}", file.errors.join("; ")));
        let (kept, suppressed) = keeping_suppressed(norms, &file, select, placed)?;
        return Ok(Fixed { file, applied, stopped, kept, suppressed });
    }
    for _ in 0..MAX_PASSES {
        let pass = match (placed.take(), index) {
            (Some(placed), _) => Some(placed),
            (None, Some((index, slot))) => Some(Placed { raw: raw_selected(norms, &file, select)?, index, slot }),
            (None, None) => None,
        };
        let (kept, suppressed) = keeping_suppressed(norms, &file, select, pass)?;
        let (accepted, count) =
            non_overlapping_fixes(kept.iter().filter(|finding| can_fix(norms, finding, unsafe_fixes)));
        if accepted.is_empty() {
            return Ok(Fixed { file, applied, stopped: None, kept, suppressed });
        }
        let mut reread = SourceFile::parse_in(&file.path, apply(&file.text, &accepted), mode);
        if reread.has_errors() {
            let stopped = Some(format!(
                "a fix would leave the file unreadable ({}), so it was not applied",
                reread.errors.join("; ")
            ));
            return Ok(Fixed { file, applied, stopped, kept, suppressed });
        }
        reread.location = file.location.take();
        applied += count;
        file = reread;
    }
    let last = match index {
        Some((index, slot)) => Some(Placed { raw: raw_selected(norms, &file, select)?, index, slot }),
        None => None,
    };
    let (kept, suppressed) = keeping_suppressed(norms, &file, select, last)?;
    let stopped = Some(format!("fixes did not settle within {MAX_PASSES} passes"));
    Ok(Fixed { file, applied, stopped, kept, suppressed })
}

pub(crate) fn apply(text: &str, edits: &[&Edit]) -> String {
    apply_in(text, 0..text.len(), edits.iter().copied())
}

pub(crate) fn apply_in<'a>(text: &str, range: std::ops::Range<usize>, edits: impl Iterator<Item = &'a Edit>) -> String {
    let mut sorted: Vec<&Edit> = edits.collect();
    sorted.sort_by_key(|edit| (edit.start, edit.end));
    let mut out = String::with_capacity(range.len());
    let mut cursor = range.start;
    for edit in sorted {
        out.push_str(&text[cursor..edit.start]);
        out.push_str(&edit.text);
        cursor = edit.end;
    }
    out.push_str(&text[cursor..range.end]);
    out
}

pub(crate) type OptionShape = (String, Option<&'static str>, Option<toml::Value>);

pub(crate) fn option_shapes(norm: &dyn Norm) -> Vec<OptionShape> {
    if norm.profile() == Profile::Lua {
        return norm
            .declared_options()
            .unwrap_or_default()
            .into_iter()
            .map(|option| (option.name, option.kind.map(crate::norm::Kind::name), None))
            .collect();
    }
    crate::norm::option_entries(norm.options())
        .into_iter()
        .map(|entry| (entry.name.to_string(), Some(entry.kind.name()), Some(entry.default)))
        .collect()
}

pub fn test_norm(configured: &Configured) -> Vec<String> {
    let configured = &Configured { options: Options::default(), resources: None, ..configured.clone() };
    let examples = configured.norm.examples();
    let path = examples.path.clone().unwrap_or_else(|| "Example.swift".to_string());
    let alone = std::slice::from_ref(configured);
    let mut problems = Vec::new();
    let isolation = configured.norm.example_isolation();
    let shape = configured.norm.example_target();
    let headers = configured.norm.example_headers();
    let conformances = configured.norm.example_conformances();
    let facts = !headers.is_empty() || !conformances.is_empty();
    let placed = isolation.is_some() || shape != crate::norm::ExampleTarget::PLAIN;
    let placed_index = |file: &SourceFile| {
        (placed || facts).then(|| {
            let mut index = Index::alone(file);
            if placed {
                let target = crate::project::Target {
                    isolation: isolation.map(str::to_string),
                    deployment: if shape.deployed {
                        crate::project::Deployment::current_mac()
                    } else {
                        crate::project::Deployment::default()
                    },
                    kind: if shape.executable {
                        crate::project::TargetKind::Executable
                    } else {
                        crate::project::TargetKind::default()
                    },
                    package_default_localization: shape.localized_package.then(|| "en".into()),
                    has_package_resources: shape.localized_package,
                    ..crate::project::Target::default()
                };
                let mut assigned = crate::project::FileTargets::with_capacity(1);
                assigned.push([1]);
                index.place_files(vec![crate::project::Target::default(), target], assigned);
            }
            if facts {
                index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::of_example(headers, conformances))));
            }
            index
        })
    };
    let check = |source: &str| {
        let file = SourceFile::parse(&path, source.to_string());
        match placed_index(&file) {
            Some(index) => {
                let raw = raw_selected(alone, &file, false)?;
                check_selected(alone, &file, false, Some(Placed { raw, index: &index, slot: 0 }))
            }
            None => check_selected(alone, &file, false, None),
        }
    };
    for source in &examples.valid {
        match check(source) {
            Ok(findings) if findings.is_empty() => {}
            Ok(findings) => problems.push(format!("valid example reported: {}\n{source}", findings[0].message)),
            Err(error) => problems.push(error),
        }
    }
    for source in &examples.invalid {
        problems.extend(judge_invalid(&path, source, "", |code| check(code)));
    }
    for (input, expected) in &examples.fixed {
        let fix = |source: String| {
            let file = SourceFile::parse(&path, source);
            match placed_index(&file) {
                Some(index) => {
                    let raw = raw_selected(alone, &file, false)?;
                    let placed = Placed { raw, index: &index, slot: 0 };
                    fix_selected(alone, file, true, false, LanguageMode::Unknown, Some(placed))
                }
                None => fix_selected(alone, file, true, false, LanguageMode::Unknown, None),
            }
        };
        match fix(input.clone()) {
            Ok(fixed) if fixed.file.text == *expected => match fix(fixed.file.text) {
                Ok(again) if again.applied == 0 => {}
                Ok(_) => problems.push(format!("fix does not settle; a second run changes it again:\n{input}")),
                Err(error) => problems.push(error),
            },
            Ok(fixed) => problems.push(format!("fix gives\n{}\ninstead of\n{expected}", fixed.file.text)),
            Err(error) => problems.push(error),
        }
    }
    for (set, variant) in &configured.norm.style_examples() {
        let options = Options::from_values(set.iter().cloned().collect());
        let label = set
            .iter()
            .map(|(key, value)| format!("{key} = {}", crate::todo::value(value)))
            .collect::<Vec<_>>()
            .join(", ");
        let styled = Configured { options, ..configured.clone() };
        let check = |source: &str| {
            let file = SourceFile::parse(&path, source.to_string());
            settle(std::slice::from_ref(&styled), &file, false, None).map(|(_, findings)| findings)
        };
        for source in &variant.valid {
            match check(source) {
                Ok(findings) if findings.is_empty() => {}
                Ok(findings) => {
                    problems.push(format!("valid example with {label} reported: {}\n{source}", findings[0].message));
                }
                Err(error) => problems.push(error),
            }
        }
        for source in &variant.invalid {
            problems.extend(judge_invalid(&path, source, &format!(" with {label}"), |code| check(code)));
        }
    }
    problems
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Mark {
    line: usize,
    column: usize,
    width: usize,
    message: Option<String>,
}

#[cfg(test)]
pub(crate) fn strip_marks(source: &str) -> String {
    split_marks(source).0
}

fn split_marks(source: &str) -> (String, Vec<Mark>) {
    let mut code = String::with_capacity(source.len());
    let mut marks = Vec::new();
    let mut line = 0;
    for text in source.split_inclusive('\n') {
        let body = text.trim_end_matches(['\n', '\r']);
        let indent = body.len() - body.trim_start().len();
        let rest = &body[indent..];
        let carets = rest.len() - rest.trim_start_matches('^').len();
        let (width, after) = match rest.strip_prefix("^{}") {
            Some(after) => (0, after),
            None => (carets, &rest[carets..]),
        };
        let marked = line > 0 && carets > 0 && (after.is_empty() || after.starts_with(' '));
        if !marked {
            code.push_str(text);
            line += 1;
            continue;
        }
        let message = Some(after.trim()).filter(|message| !message.is_empty()).map(str::to_string);
        marks.push(Mark { line, column: body[..indent].chars().count() + 1, width, message });
    }
    (code, marks)
}

fn marks_of(file: &SourceFile, findings: &[Finding]) -> Vec<Mark> {
    findings
        .iter()
        .map(|finding| {
            let (line, column) = file.position(finding.start);
            let line_stop = file.text[finding.start..].find('\n').map_or(file.text.len(), |at| finding.start + at);
            let stop = finding.end.min(line_stop).max(finding.start);
            let width = file.text[finding.start..stop].chars().count();
            Mark { line, column, width, message: Some(finding.message.clone()) }
        })
        .collect()
}

fn render_marks(code: &str, marks: &[Mark]) -> String {
    let mut out = String::new();
    for (index, text) in code.split_inclusive('\n').enumerate() {
        out.push_str(text);
        if !text.ends_with('\n') {
            out.push('\n');
        }
        for mark in marks.iter().filter(|mark| mark.line == index + 1) {
            let carets = if mark.width == 0 { "^{}".to_string() } else { "^".repeat(mark.width) };
            let message = mark.message.as_deref().map_or_default(|message| format!(" {message}"));
            out.push_str(&" ".repeat(mark.column - 1));
            out.push_str(&carets);
            out.push_str(&message);
            out.push('\n');
        }
    }
    out
}

fn judge_invalid(
    path: &str,
    source: &str,
    label: &str,
    check: impl Fn(&str) -> Result<Vec<Finding>, String>,
) -> Option<String> {
    let (code, expected) = split_marks(source);
    let findings = match check(&code) {
        Ok(findings) => findings,
        Err(error) => return Some(error),
    };
    if expected.is_empty() {
        return findings.is_empty().then(|| format!("invalid example{label} not reported:\n{source}"));
    }
    let actual = marks_of(&SourceFile::parse(path, code.clone()), &findings);
    let mut unmatched: Vec<_> = actual.iter().collect();
    let agrees = actual.len() == expected.len()
        && expected.iter().all(|mark| {
            let matching = unmatched.iter().position(|found| {
                (found.line, found.column, found.width) == (mark.line, mark.column, mark.width)
                    && mark.message.as_ref().is_none_or(|message| Some(message) == found.message.as_ref())
            });
            matching.map(|at| unmatched.swap_remove(at)).is_some()
        });
    (!agrees).then(|| format!("invalid example{label} reports\n{}instead of\n{source}", render_marks(&code, &actual)))
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::norm::Examples;

    #[test]
    fn nonOverlappingFixes_WithAFindingThatTouchesATakenEdit_SkipsTheWholeFinding() {
        let finding = |edits: &[(usize, usize)]| Finding {
            norm: "n".to_string(),
            severity: Severity::Warning,
            start: 0,
            end: 0,
            message: String::new(),
            fix: edits.iter().map(|&(start, end)| Edit { start, end, text: String::new() }).collect(),
            measured: Vec::new(),
            unless: None,
        };
        let findings =
            [finding(&[(10, 11), (20, 21)]), finding(&[(0, 1), (20, 20)]), finding(&[(11, 12)]), finding(&[(5, 5)])];

        let (accepted, count) = non_overlapping_fixes(findings.iter());

        assert_eq!(count, 3);
        let spans: Vec<(usize, usize)> = accepted.iter().map(|edit| (edit.start, edit.end)).collect();
        assert_eq!(spans, [(10, 11), (20, 21), (11, 12), (5, 5)]);
    }

    #[test]
    fn judgeInvalid_WithTwoEqualMarksAndOneFindingElsewhere_Disagrees() {
        let finding = |start: usize, end: usize| Finding {
            norm: "n".to_string(),
            severity: Severity::Warning,
            start,
            end,
            message: "m".to_string(),
            fix: Vec::new(),
            measured: Vec::new(),
            unless: None,
        };
        let source = "let a = 1\n    ^\n    ^\n";

        let twice_the_same = judge_invalid("A.swift", source, "", |_| Ok(vec![finding(4, 5), finding(4, 5)]));
        let one_elsewhere = judge_invalid("A.swift", source, "", |_| Ok(vec![finding(4, 5), finding(8, 9)]));

        assert_eq!(twice_the_same, None);
        assert!(one_elsewhere.is_some());
    }

    #[test]
    fn nonOverlappingFixes_WithAFindingWhoseOwnEditsOverlap_SkipsIt() {
        let finding = |edits: &[(usize, usize)]| Finding {
            norm: "n".to_string(),
            severity: Severity::Warning,
            start: 0,
            end: 0,
            message: String::new(),
            fix: edits.iter().map(|&(start, end)| Edit { start, end, text: String::new() }).collect(),
            measured: Vec::new(),
            unless: None,
        };
        let findings = [finding(&[(10, 15), (12, 13)]), finding(&[(3, 4), (4, 4), (4, 4)])];

        let (accepted, count) = non_overlapping_fixes(findings.iter());

        assert_eq!(count, 1);
        let spans: Vec<(usize, usize)> = accepted.iter().map(|edit| (edit.start, edit.end)).collect();
        assert_eq!(spans, [(3, 4), (4, 4), (4, 4)]);
    }

    #[test]
    fn everyNorm_OnTextCutOffAtAnyCharacter_DoesNotPanic() {
        let source = "protocol P: AnyObject {\n  associatedtype A = Int\n  func f(_ a: A, b: Int) -> Bool\n}\nstruct S { @State var x = 0; func g() -> Int { return x } }\n";
        let norms = crate::norms::all();
        for (cut, _) in source.char_indices() {
            let file = SourceFile::parse("Example.swift", source[..cut].to_string());
            for norm in &norms {
                let mut reporter = Reporter::new(norm.id(), norm.default_severity());
                let _ = norm.check(&file, &Options::default(), &mut reporter);
            }
        }
    }

    #[test]
    fn fileLocalNorms_OnTheirExamples_DoNotRequestIndexFacts() {
        let local: Vec<_> = crate::norms::all().into_iter().filter(|norm| norm.file_local()).collect();
        assert_eq!(local.len(), 40);
        for norm in local {
            let check = |examples: Examples, options: &Options| {
                let path = examples.path.as_deref().unwrap_or("Example.swift");
                let sources =
                    examples.valid.iter().chain(&examples.invalid).chain(examples.fixed.iter().map(|(input, _)| input));
                for source in sources {
                    let file = SourceFile::parse(path, strip_marks(source));
                    let mut reporter = Reporter::new(norm.id(), norm.default_severity());
                    assert!(norm.check(&file, options, &mut reporter).is_ok(), "{}: {source}", norm.id());
                    assert!(
                        !reporter.deferred
                            && reporter.pending.is_empty()
                            && reporter.findings.iter().all(|finding| finding.unless.is_none()),
                        "{}: {source}",
                        norm.id()
                    );
                }
            };
            check(norm.examples(), &Options::default());
            for (values, examples) in norm.style_examples() {
                check(examples, &Options::from_values(values.into_iter().collect()));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn walk_WithASymlinkedXcodeProject_RecordsTheManifestWithoutDescending() {
        let directory = std::env::temp_dir().join(format!("regula-engine-xcode-link-{}", std::process::id()));
        let root = directory.join("Project");
        let subdirectory = root.join("App");
        let target = directory.join("Bundle");
        std::fs::create_dir_all(&subdirectory).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("project.pbxproj"), "{}").unwrap();
        std::fs::write(target.join("Ignored.swift"), "let ignored = 1\n").unwrap();
        let linked = subdirectory.join("Linked.xcodeproj");
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        let mut config = Config::load(None, &root).unwrap();
        config.follow_symlinks = true;
        let mut files = Vec::new();

        let walked = walk(&config, &[root], &[], &|| false, &mut |path, _, _, _| files.push(path));

        std::fs::remove_dir_all(directory).unwrap();
        let walked = walked.unwrap();
        assert!(files.is_empty(), "{files:?}");
        assert_eq!(walked.manifests.len(), 1);
        assert_eq!(walked.manifests[0].path, linked.join("project.pbxproj"));
        assert_eq!(walked.manifests[0].directory, "App");
    }

    #[test]
    fn walk_WithANestedXcproj_ReadsTheTargetModeBeforeEmittingSources() {
        let directory = std::env::temp_dir().join(format!("regula-engine-xcproj-mode-{}", std::process::id()));
        let manifest = directory.join("Sub/Z.xcodeproj/project.xcproj");
        let sources = directory.join("Sub/ASources");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&sources).unwrap();
        std::fs::write(sources.join("A.swift"), "let regex = /a/\n").unwrap();
        std::fs::write(manifest.parent().unwrap().join("Ignored.swift"), "let ignored = 1\n").unwrap();
        std::fs::write(
            &manifest,
            r#"{
            "files": [{"kind": "folder", "path": "ASources", "target-membership": ["App"]}],
            "targets": [{"name": "App", "build-settings": {"SWIFT_VERSION": "5.0"}}],
        }"#,
        )
        .unwrap();
        let config = Config::load(None, &directory).unwrap();
        let mut files = Vec::new();
        let walked = walk(&config, std::slice::from_ref(&directory), &[], &|| false, &mut |_, path, mode, _| {
            files.push((path, mode));
        })
        .unwrap();
        std::fs::remove_dir_all(directory).unwrap();

        assert_eq!(files, [("Sub/ASources/A.swift".to_string(), LanguageMode::Swift5BareSlashRegex)]);
        assert_eq!(walked.manifests.len(), 1);
        assert_eq!(walked.manifests[0].path, manifest);
        assert_eq!(walked.manifests[0].directory, "Sub");
    }

    #[cfg(unix)]
    #[test]
    fn walk_FromAnAliasedSubdirectory_InheritsIgnoreRulesAndKeepsPathSpelling() {
        let root = std::env::temp_dir().join(format!("regula-engine-origin-{}", std::process::id()));
        let sources = root.join("Sub/Sources");
        let alias = root.join("Alias");
        let start = alias.join("Sources");
        std::fs::create_dir_all(&sources).unwrap();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/config"), "[core]\nexcludesFile\n").unwrap();
        std::fs::write(root.join(".git/info/exclude"), "/Sub/Sources/Info.swift\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/Sub/Sources/Skip.swift\n").unwrap();
        for name in ["B.swift", "Skip.swift", "Info.swift", "A.swift"] {
            std::fs::write(sources.join(name), "").unwrap();
        }
        std::os::unix::fs::symlink("Sub", &alias).unwrap();
        let mut config = Config::load(None, &root).unwrap();
        config.follow_symlinks = false;
        let mut files = Vec::new();

        walk(&config, std::slice::from_ref(&start), &[], &|| false, &mut |path, relative, _, _| {
            files.push((path, relative));
        })
        .unwrap();

        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(
            files,
            [
                (start.join("A.swift"), "Sub/Sources/A.swift".to_string()),
                (start.join("B.swift"), "Sub/Sources/B.swift".to_string()),
            ]
        );
    }

    struct Fresh;

    impl Norm for Fresh {
        fn id(&self) -> &'static str {
            "fresh"
        }
        fn description(&self) -> &'static str {
            "A pending norm"
        }
        fn group(&self) -> Option<crate::norm::Group> {
            Some(crate::norm::Group::Lint)
        }
        fn pending(&self) -> bool {
            true
        }
        fn check(&self, _file: &SourceFile, _options: &Options, _reporter: &mut Reporter) -> Result<(), String> {
            Ok(())
        }
        fn examples(&self) -> Examples {
            Examples::default()
        }
    }

    fn configured(text: &str) -> Configured {
        let directory = std::env::temp_dir().join(format!("regula-engine-{}-{}", std::process::id(), text.len()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("regula.toml");
        std::fs::write(&path, text).unwrap();
        let config = Config::load(Some(&path), &directory).unwrap();
        let _ = std::fs::remove_dir_all(&directory);
        configure(vec![Box::new(Fresh)], &config).unwrap().remove(0)
    }

    const ASKING: &str = r#"
regula.norm {
  id = "asking",
  check = function(file)
    for _, decl in ipairs(file.decls) do
      if decl.type_annotation then
        file:report { start = decl.start, finish = decl.finish, message = decl.name .. " " .. tostring(file:type_kind(decl.type_annotation)) }
      end
    end
  end,
}
"#;

    const PLAIN: &str = r#"
regula.norm {
  id = "plain",
  check = function(file)
    file:report { start = 0, finish = 0, message = "plain" }
  end,
}
"#;

    fn lua_norms(name: &str) -> Vec<Configured> {
        let directory = std::env::temp_dir().join(format!("regula-engine-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let (asking, plain, toml) =
            (directory.join("asking.lua"), directory.join("plain.lua"), directory.join("regula.toml"));
        std::fs::write(&asking, ASKING).unwrap();
        std::fs::write(&plain, PLAIN).unwrap();
        std::fs::write(&toml, "").unwrap();
        let config = Config::load(Some(&toml), &directory).unwrap();
        let loaded = crate::lua::LuaRuntime::load(&[asking, plain], &crate::limits::LuaLimits::default()).unwrap();
        let _ = std::fs::remove_dir_all(&directory);
        configure(loaded.into_iter().map(|norm| Box::new(norm) as Box<dyn Norm>).collect(), &config).unwrap()
    }

    #[test]
    fn checkFile_WithALuaNormAskingTypeKind_RunsItAgainOnceTheTableIsBuilt() {
        let mut norms = lua_norms("asking");
        for configured in &mut norms {
            configured.spent = Some(Rc::default());
        }
        let file =
            SourceFile::parse("A.swift", "struct Model {\n  let store: Store\n  let count: Int\n}\n".to_string());
        let other = SourceFile::parse("B.swift", "final class Store {}\n".to_string());
        let mut index = Index::build([crate::module::Declared::of(&file), crate::module::Declared::of(&other)]);
        index.place(Vec::new(), |_| 0);

        let raw = raw_file(&norms, &file).unwrap();
        let waits = (raw.has_queries(), raw.needs_tree());
        let found = check_file(&norms, &file, Some(Placed { raw, index: &index, slot: 0 })).unwrap();

        assert_eq!(waits, (true, true));
        let messages: Vec<&str> = found.iter().map(|finding| finding.message.as_str()).collect();
        assert_eq!(messages, ["plain", "store class", "count nil"]);
        let counts: Vec<(&str, usize)> = norms
            .iter()
            .map(|configured| (configured.id(), configured.spent.as_ref().unwrap().findings.get()))
            .collect();
        assert_eq!(counts, [("asking", 2), ("plain", 1)]);
    }

    #[test]
    fn checkFile_WithALuaNormAskingTypeKindAndNoPlacedIndex_AnswersFromTheFileAlone() {
        let norms = lua_norms("alone");
        let file = SourceFile::parse("A.swift", "actor Hub {}\nlet hub: Hub? = nil\n".to_string());

        let found = check_file(&norms, &file, None).unwrap();

        let messages: Vec<&str> = found.iter().map(|finding| finding.message.as_str()).collect();
        assert_eq!(messages, ["plain", "hub actor"]);
    }

    #[test]
    fn rawFile_WithLuaNormsThatNeverAskTypeKind_LeavesNothingWaiting() {
        let norms: Vec<Configured> = lua_norms("never").into_iter().filter(|norm| norm.id() == "plain").collect();
        let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());

        let raw = raw_file(&norms, &file).unwrap();

        assert_eq!((raw.has_queries(), raw.needs_tree()), (false, false));
    }

    #[test]
    fn rawFile_WithSuppressions_ReleasesTreeAndParksWithoutLosingHygieneFindings() {
        let directory = std::env::temp_dir().join(format!("regula-engine-supp-park-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("regula.toml");
        std::fs::write(&path, "").unwrap();
        let mut config = Config::load(Some(&path), &directory).unwrap();
        let _ = std::fs::remove_dir_all(&directory);
        let norms = norms(&mut config).unwrap();
        let source = concat!(
            "// regula:disable-next-line no-print\n",
            "let ok = 1\n",
            "// regula:enable no-print\n",
            "// regula:disable no-print\n",
            "print(ok)\n",
            "// regula:disable-next-line not-a-real-norm\n",
            "let x = 2\n",
        );
        let mut file = SourceFile::parse("A.swift", source.to_string());
        let index = Index::alone(&file);

        let raw = raw_file(&norms, &file).unwrap();
        assert!(!raw.needs_tree());
        file.release_tree();
        file.park(raw.offsets());

        let found = check_file(&norms, &file, Some(Placed { raw, index: &index, slot: 0 })).unwrap();
        let ids: Vec<&str> = found.iter().map(|finding| finding.norm.as_str()).collect();
        assert!(ids.contains(&"redundant-suppression"), "{ids:?}");
        assert!(ids.contains(&"redundant-enable"), "{ids:?}");
        assert!(ids.contains(&"missing-enable"), "{ids:?}");
        assert!(ids.contains(&"unknown-norm-in-suppression"), "{ids:?}");
        assert!(!ids.contains(&"no-print"), "print(ok) should remain suppressed: {ids:?}");
        for finding in &found {
            let (line, col) = file.position(finding.start);
            assert!(line >= 1 && col >= 1, "{} at {:?}", finding.norm, (line, col));
        }
        let redundant = found.iter().find(|f| f.norm == "redundant-suppression").unwrap();
        assert_eq!(redundant.fix.len(), 1);
        assert_eq!(
            apply(source, &[&redundant.fix[0]]),
            concat!(
                "let ok = 1\n",
                "// regula:enable no-print\n",
                "// regula:disable no-print\n",
                "print(ok)\n",
                "// regula:disable-next-line not-a-real-norm\n",
                "let x = 2\n",
            )
        );
    }

    struct Panicking;

    impl Norm for Panicking {
        fn id(&self) -> &'static str {
            "panicking"
        }
        fn description(&self) -> &'static str {
            "A norm that panics"
        }
        fn check(&self, _file: &SourceFile, _options: &Options, _reporter: &mut Reporter) -> Result<(), String> {
            panic!("byte index is not a char boundary")
        }
        fn examples(&self) -> Examples {
            Examples::default()
        }
    }

    #[test]
    fn check_file_WithAPanickingNorm_ReturnsTheNormAndTheMessage() {
        let directory = std::env::temp_dir().join(format!("regula-engine-panic-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("regula.toml");
        std::fs::write(&path, "").unwrap();
        let config = Config::load(Some(&path), &directory).unwrap();
        let _ = std::fs::remove_dir_all(&directory);
        let mut norms = configure(vec![Box::new(Panicking)], &config).unwrap();
        norms[0].enabled = true;
        let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());

        let error = check_file(&norms, &file, None).unwrap_err();

        assert_eq!(error, "panicking panicked: byte index is not a char boundary");
    }

    #[test]
    fn position_WithAnOffsetInsideACharacter_UsesTheCharacterItIsIn() {
        let file = SourceFile::parse("A.swift", "let 👦🏻 = 1\n".to_string());

        assert_eq!(file.position(9), (1, 6));
    }

    #[test]
    fn configure_WithPendingNormUndecided_KeepsItOffAndNamesIt() {
        let fresh = configured("");

        assert!(!fresh.enabled);
        assert!(fresh.undecided);
    }

    #[test]
    fn configure_WithNewNormsEnabled_TurnsItOn() {
        let fresh = configured("pending_norms = \"enable\"\n");

        assert!(fresh.enabled);
        assert!(!fresh.undecided);
    }

    #[test]
    fn configure_WithItsOwnTable_FollowsTheTable() {
        let fresh = configured("[norms.fresh]\nenabled = true\n");

        assert!(fresh.enabled);
        assert!(!fresh.undecided);
    }

    #[test]
    fn configure_WithNewNormsDisabled_KeepsItOffQuietly() {
        let fresh = configured("pending_norms = \"disable\"\n");

        assert!(!fresh.enabled);
        assert!(!fresh.undecided);
    }

    #[test]
    fn configure_WithItsGroupTurnedOff_KeepsItOffQuietly() {
        let fresh = configured("[groups.lint]\nenabled = false\n");

        assert!(!fresh.enabled);
        assert!(!fresh.undecided);
    }

    #[test]
    fn configure_WithItsGroupTurnedOn_LeavesItPending() {
        let fresh = configured("[groups.lint]\nenabled = true\nseverity = \"info\"\n");

        assert!(!fresh.enabled);
        assert!(fresh.undecided);
        assert_eq!(fresh.severity, Severity::Info);
    }

    fn options_of(values: &[(String, toml::Value)]) -> Options {
        Options::from_values(values.iter().cloned().collect())
    }

    fn record_options(
        norm: &dyn Norm,
        examples: &Examples,
        values: BTreeMap<String, toml::Value>,
    ) -> Vec<crate::norm::RecordedOption> {
        let read = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let options = Options { values, read: Some(read.clone()) };
        let path = examples.path.as_deref().unwrap_or("Example.swift");
        let sources =
            examples.valid.iter().chain(&examples.invalid).chain(examples.fixed.iter().map(|(input, _)| input));
        for source in sources {
            let file = SourceFile::parse(path, strip_marks(source));
            let mut reporter = Reporter::new(norm.id(), norm.default_severity());
            assert!(norm.check(&file, &options, &mut reporter).is_ok(), "{}: {source}", norm.id());
        }
        read.lock().map_or_default(|read| read.clone())
    }

    #[test]
    fn everyBuiltInNorm_DeclaredOptions_HaveNoDuplicatesAndValidDefaults() {
        for norm in crate::norms::all() {
            for spec in norm.options() {
                if let crate::norm::OptionSpec::Style { supported, .. } = spec {
                    assert!(!supported.is_empty(), "{}: style option has empty supported list", norm.id());
                }
            }
            let entries = crate::norm::option_entries(norm.options());
            let mut seen = HashSet::new();
            for entry in &entries {
                assert!(seen.insert(entry.name), "{}: duplicate option {:?}", norm.id(), entry.name);
                assert!(
                    !SETTINGS.contains(&entry.name),
                    "{}: option {:?} collides with a norm setting",
                    norm.id(),
                    entry.name
                );
                assert_ne!(entry.name, "_regula_metrics_export", "{}: internal export option was declared", norm.id());
            }
            let defaults: Vec<(String, toml::Value)> =
                entries.into_iter().map(|entry| (entry.name.to_string(), entry.default)).collect();
            assert_eq!(validate_options(norm.as_ref(), &options_of(&defaults), norm.id()), Ok(()), "{}", norm.id());
        }
    }

    #[test]
    fn everyBuiltInNorm_DeclaredOptions_MatchOptionsActuallyReadByCheck() {
        for norm in crate::norms::all() {
            let declared: Vec<crate::norm::RecordedOption> = crate::norm::option_entries(norm.options())
                .into_iter()
                .map(|entry| crate::norm::RecordedOption {
                    name: entry.name.to_string(),
                    kind: crate::norm::RecordedKind::from_kind(entry.kind),
                    default: entry.default,
                })
                .collect();
            let actual = record_options(norm.as_ref(), &norm.examples(), BTreeMap::new());
            assert_eq!(
                actual,
                declared,
                "{}: declared options do not match options actually read by check()",
                norm.id()
            );

            for (set, examples) in norm.style_examples() {
                let values: BTreeMap<String, toml::Value> = set.into_iter().collect();
                let styled_read = record_options(norm.as_ref(), &examples, values);
                for recorded in &styled_read {
                    let matching = declared.iter().find(|entry| entry.name == recorded.name);
                    assert!(
                        matching.is_some(),
                        "{}: style_examples read undeclared option {:?}",
                        norm.id(),
                        recorded.name
                    );
                    assert_eq!(
                        matching.map(|entry| &entry.kind),
                        Some(&recorded.kind),
                        "{}: style_examples option {:?} kind mismatch",
                        norm.id(),
                        recorded.name
                    );
                }
            }
        }
    }

    #[test]
    fn validateOptions_WithEveryBuiltInDefault_AcceptsIt() {
        for norm in crate::norms::all() {
            let defaults: Vec<(String, toml::Value)> = crate::norm::option_entries(norm.options())
                .into_iter()
                .map(|entry| (entry.name.to_string(), entry.default))
                .collect();

            let validated = validate_options(norm.as_ref(), &options_of(&defaults), norm.id());

            assert_eq!(validated, Ok(()), "{}", norm.id());
        }
    }

    #[test]
    fn validateOptions_WithAValueOfTheWrongTypeForEveryBuiltInOption_RefusesItByName() {
        for norm in crate::norms::all() {
            for entry in crate::norm::option_entries(norm.options()) {
                let wrong = if entry.default.is_integer() { toml::Value::Integer(-1) } else { toml::Value::Float(1.5) };
                let value = crate::todo::value(&wrong);

                let validated =
                    validate_options(norm.as_ref(), &options_of(&[(entry.name.to_string(), wrong)]), norm.id());

                let error = validated.err().unwrap_or_default();
                assert!(
                    error.contains(&format!("{} = {value} is not supported", entry.name)),
                    "{}: {error}",
                    norm.id()
                );
            }
        }
    }

    #[test]
    fn validateOptions_WithCustomOptionValidators_RefusesInvalidValuesWithoutRunningExamples() {
        let norms = crate::norms::all();
        let find = |id: &str| norms.iter().find(|norm| norm.id() == id).unwrap().as_ref();

        for (id, key, value, needle) in [
            ("localization-key-shape", "pattern", toml::Value::String("(".to_string()), "invalid pattern"),
            ("test-name-shape", "pattern", toml::Value::String("(".to_string()), "invalid pattern"),
            (
                "constant-naming",
                "allowed",
                toml::Value::Array(vec![toml::Value::String("(".to_string())]),
                "invalid pattern",
            ),
            (
                "identifier-case",
                "allowed",
                toml::Value::Array(vec![toml::Value::String("(".to_string())]),
                "invalid pattern",
            ),
            (
                "no-system-default",
                "constructors",
                toml::Value::Array(vec![toml::Value::String("(".to_string())]),
                "invalid pattern",
            ),
            (
                "member-order",
                "order",
                toml::Value::Array(vec![toml::Value::String("bogus".to_string())]),
                "unknown type content",
            ),
        ] {
            let error = validate_options(find(id), &options_of(&[(key.to_string(), value)]), id).unwrap_err();
            assert!(error.contains(needle), "{id}: {error}");
        }

        let sections_error = validate_options(
            find("member-order"),
            &options_of(&[
                ("enforced_style".to_string(), toml::Value::String("sections".to_string())),
                ("order".to_string(), toml::Value::Array(vec![toml::Value::String("bogus".to_string())])),
            ]),
            "member-order",
        )
        .unwrap_err();
        assert!(sections_error.contains("unknown category"), "{sections_error}");

        // TextOrTexts options accept both a single string and a list of strings.
        for (id, key) in [("uttype-exported-declaration", "info_plist"), ("xcstrings-localization", "catalog")] {
            let norm = find(id);
            assert_eq!(
                validate_options(norm, &options_of(&[(key.to_string(), toml::Value::String("a".to_string()))]), id),
                Ok(())
            );
            assert_eq!(
                validate_options(
                    norm,
                    &options_of(&[(key.to_string(), toml::Value::Array(vec![toml::Value::String("a".to_string())]))]),
                    id
                ),
                Ok(())
            );
            let error =
                validate_options(norm, &options_of(&[(key.to_string(), toml::Value::Integer(42))]), id).unwrap_err();
            assert!(error.contains("takes a string or a list of strings"), "{id}: {error}");
        }
    }

    struct StaticOptionsOnly;

    impl Norm for StaticOptionsOnly {
        fn id(&self) -> &'static str {
            "static-options-only"
        }
        fn description(&self) -> &'static str {
            "A norm with declarative options and empty examples"
        }
        fn options(&self) -> &'static [crate::norm::OptionSpec] {
            const {
                &[
                    crate::norm::OptionSpec::integer("limit", 10),
                    crate::norm::OptionSpec::style("enforced_style", "supported_styles", &["a", "b"]),
                ]
            }
        }
        fn check(&self, _file: &SourceFile, _options: &Options, _reporter: &mut Reporter) -> Result<(), String> {
            panic!("check must not be called for option discovery or validation")
        }
        fn examples(&self) -> Examples {
            Examples::default()
        }
    }

    #[test]
    fn declarativeOptions_WithoutRunningCheckOrExamples_PowerShapesAndValidation() {
        let shapes = option_shapes(&StaticOptionsOnly);
        assert_eq!(
            shapes,
            vec![
                ("limit".to_string(), Some("integer"), Some(toml::Value::Integer(10))),
                ("enforced_style".to_string(), Some("string"), Some(toml::Value::String("a".to_string()))),
                (
                    "supported_styles".to_string(),
                    Some("strings"),
                    Some(toml::Value::Array(vec![
                        toml::Value::String("a".to_string()),
                        toml::Value::String("b".to_string()),
                    ])),
                ),
            ]
        );
        assert_eq!(
            validate_options(
                &StaticOptionsOnly,
                &options_of(&[
                    ("limit".to_string(), toml::Value::Integer(5)),
                    ("enforced_style".to_string(), toml::Value::String("b".to_string())),
                ]),
                "static-options-only",
            ),
            Ok(())
        );
        let bad_type = validate_options(
            &StaticOptionsOnly,
            &options_of(&[("limit".to_string(), toml::Value::Integer(-1))]),
            "static-options-only",
        )
        .unwrap_err();
        assert!(bad_type.contains("limit = -1 is not supported"), "{bad_type}");
        let bad_style = validate_options(
            &StaticOptionsOnly,
            &options_of(&[("enforced_style".to_string(), toml::Value::String("c".to_string()))]),
            "static-options-only",
        )
        .unwrap_err();
        assert!(bad_style.contains("supported_styles are a, b"), "{bad_style}");
        let unknown = validate_options(
            &StaticOptionsOnly,
            &options_of(&[("bogus".to_string(), toml::Value::Boolean(true))]),
            "static-options-only",
        )
        .unwrap_err();
        assert!(unknown.contains("bogus is not an option of static-options-only"), "{unknown}");
    }
}
