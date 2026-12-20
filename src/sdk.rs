use crate::module::{
    EMPTY_KEYS, FNV_OFFSET, KeyMap, KeySet, SHAPE_FLAGS, VALUE_CLOSURE, VOID_CLOSURE, fold, labeled_from, labeled_key,
    name_key, parameter_facts, qualified_key,
};
use crate::project::{Family, Platforms};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

type Names = KeyMap<Vec<Declared>>;
type Found = Vec<(u64, Declared)>;
pub(crate) type MemberTypeRequest = (Box<str>, Box<str>);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct MemberEntry {
    scope_key: u64,
    member_key: u64,
    module: u16,
    owner_module: u16,
    ty: u32,
}

struct MemberIndex {
    entries: Vec<MemberEntry>,
    type_buf: String,
    type_spans: Vec<(u32, u32)>,
    modules: Vec<u64>,
    available_modules: KeySet,
    module_names: HashSet<String>,
    aliases: Vec<MemberAlias>,
    aliases_by_module_key: HashMap<(u64, u64), usize>,
    aliases_by_name: HashMap<Box<str>, Option<usize>>,
}

impl MemberIndex {
    fn empty() -> Self {
        Self {
            entries: Vec::new(),
            type_buf: String::new(),
            type_spans: Vec::new(),
            modules: Vec::new(),
            available_modules: KeySet::default(),
            module_names: HashSet::new(),
            aliases: Vec::new(),
            aliases_by_module_key: HashMap::new(),
            aliases_by_name: HashMap::new(),
        }
    }

    fn type_str(&self, id: u32) -> &str {
        let (start, end) = self.type_spans[id as usize];
        &self.type_buf[start as usize..end as usize]
    }

    fn lookup(&self, owner: &str, member: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let member_key = name_key(member);
        let module_and_type =
            owner.split_once('.').filter(|(module, _)| self.available_modules.contains(&fold(FNV_OFFSET, module)));
        let mut first: Option<String> = None;
        let mut saw_any = false;
        let mut check = |entry: &MemberEntry| -> bool {
            let module = self.modules[entry.module as usize];
            let resolved = self.resolve_type(self.type_str(entry.ty), module, 0);
            if !saw_any {
                saw_any = true;
                first = resolved;
                first.is_some()
            } else {
                resolved == first
            }
        };
        let mut scan_key = |scope_key: u64, filter: Option<(bool, u64)>| -> bool {
            let start =
                self.entries.partition_point(|entry| (entry.scope_key, entry.member_key) < (scope_key, member_key));
            for entry in &self.entries[start..] {
                if entry.scope_key != scope_key || entry.member_key != member_key {
                    break;
                }
                if let Some((by_file_module, wanted_module)) = filter {
                    let matched = if by_file_module {
                        self.modules[entry.module as usize] == wanted_module
                    } else {
                        self.modules[entry.owner_module as usize] == wanted_module
                    };
                    if !matched {
                        continue;
                    }
                }
                if !check(entry) {
                    return false;
                }
            }
            true
        };
        if let Some((module, tail)) = module_and_type {
            let owner_module = fold(FNV_OFFSET, module);
            if !scan_key(qualified_key(owner), Some((true, owner_module))) {
                return None;
            }
            if !scan_key(qualified_key(tail), Some((false, owner_module))) {
                return None;
            }
        } else if !scan_key(qualified_key(owner), None) {
            return None;
        }
        first
    }

    fn resolve_type(&self, written: &str, module: u64, depth: usize) -> Option<String> {
        let written = written.trim();
        if depth < 16
            && let Some((alias_module, alias_name)) = alias_path(written, module, &self.module_names)
            && let Some(&index) =
                self.aliases_by_module_key.get(&(alias_module, qualified_key(alias_name))).or_else(|| {
                    if alias_name.as_bytes().contains(&b'.') {
                        return None;
                    }
                    self.aliases_by_name.get(alias_name).and_then(Option::as_ref)
                })
        {
            let alias = &self.aliases[index];
            return self.resolve_type(&alias.target, alias.module, depth + 1);
        }
        // Foundation exposes NSTimeInterval from its Objective-C headers as a Swift Double alias.
        if matches!(written, "Foundation::TimeInterval" | "Foundation.TimeInterval")
            || written == "TimeInterval" && module == fold(FNV_OFFSET, "Foundation")
        {
            return Some("Double".to_string());
        }
        normalize_type(written, &self.module_names)
    }
}

#[derive(Default)]
struct Read {
    keys: Vec<u64>,
    open: KeyMap<Open>,
    signatures: Vec<(u64, Box<str>)>,
    initializers: KeyMap<Initializers>,
}

struct Initializers {
    module: u64,
    sole: bool,
}

const BOUND: u64 = 1;
const VALUE: u64 = 2;
const REFERENCE: u64 = 4;
const REQUIRES: u64 = 8;
const FLAGS: u64 = SHAPE_FLAGS;

fn entry(key: u64, flags: u64) -> u64 {
    key & !FLAGS | flags
}

#[cfg(test)]
fn named(name: &str, flags: u64) -> u64 {
    entry(qualified_key(name), flags)
}

fn requirement(protocol: u64, member: u64) -> u64 {
    entry((protocol ^ member.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15), REQUIRES)
}

fn conformance(name: u64, protocol: u64) -> u64 {
    entry((name.rotate_left(17) ^ protocol).wrapping_mul(0xC2B2_AE3D_27D4_EB4F), REQUIRES | BOUND)
}

pub(crate) const WRAPPER: u64 = 1;
pub(crate) const WRAPPED_INIT: u64 = 2;
pub(crate) const GLOBAL_ACTOR: u64 = 4;
pub(crate) const MACRO: u64 = 8;
pub(crate) const MACRO_ADDS_INIT: u64 = 16;
pub(crate) const MACRO_ADDS_ATTRIBUTES: u64 = 32;
const ATTRIBUTE_KINDS: [u64; 6] = [WRAPPER, WRAPPED_INIT, GLOBAL_ACTOR, MACRO, MACRO_ADDS_INIT, MACRO_ADDS_ATTRIBUTES];

fn attribute(name: u64, kind: u64) -> u64 {
    entry((name.rotate_left(41) ^ kind.wrapping_mul(0x9E37_79B9)).wrapping_mul(0xFF51_AFD7_ED55_8CCD), REQUIRES | VALUE)
}

const IMPLICIT: [&str; 3] = ["Swift", "_Concurrency", "_StringProcessing"];

const ROOTS: [&str; 4] = [
    "usr/lib/swift",
    "System/Library/Frameworks",
    "System/Library/SubFrameworks",
    "System/Cryptexes/OS/System/Library/Frameworks",
];

fn triples(family: Family) -> &'static [&'static str] {
    match family {
        Family::MacOs if cfg!(target_arch = "x86_64") => &["x86_64-apple-macos"],
        Family::MacOs => &["arm64e-apple-macos", "arm64-apple-macos"],
        Family::Ios => &["arm64e-apple-ios", "arm64-apple-ios"],
        Family::TvOs => &["arm64e-apple-tvos", "arm64-apple-tvos"],
        Family::WatchOs => &["arm64e-apple-watchos", "arm64_32-apple-watchos"],
        Family::VisionOs => &["arm64e-apple-xros"],
        Family::Catalyst if cfg!(target_arch = "x86_64") => &["x86_64-apple-ios-macabi"],
        Family::Catalyst => &["arm64e-apple-ios-macabi", "x86_64-apple-ios-macabi"],
    }
}

fn platform_name(family: Family) -> &'static str {
    match family {
        Family::MacOs | Family::Catalyst => "MacOSX",
        Family::Ios => "iPhoneOS",
        Family::TvOs => "AppleTVOS",
        Family::WatchOs => "WatchOS",
        Family::VisionOs => "XROS",
    }
}

thread_local! {
    static GAPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

static UNJUDGED: std::sync::Mutex<std::collections::BTreeMap<String, usize>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

pub(crate) fn note_gap() {
    GAPS.set(GAPS.get() + 1);
}

pub(crate) fn gaps() -> usize {
    GAPS.get()
}

pub(crate) fn record_unjudged(norm: &str, places: usize) {
    let mut found = UNJUDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *found.entry(norm.to_string()).or_default() += places;
}

pub(crate) fn take_unjudged() -> std::collections::BTreeMap<String, usize> {
    std::mem::take(&mut *UNJUDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Chosen {
    family: Family,
    sdk: PathBuf,
}

#[derive(Clone, Debug)]
struct Module {
    family: Family,
    path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lookup {
    pub(crate) jobs: usize,
    pub(crate) platforms: Platforms,
}

impl Lookup {
    pub(crate) fn of(jobs: usize, platforms: Platforms) -> Self {
        Self { jobs: jobs.max(1), platforms }
    }

    fn listing(self, imports: &[u64]) -> (Listing, std::sync::Arc<KeyMap<Vec<Module>>>) {
        let chosen = find_sdks(self.platforms);
        let available =
            std::sync::Arc::new(if chosen.is_empty() { KeyMap::default() } else { modules(&chosen, self.jobs) });
        let stems = chosen
            .iter()
            .map(|one| {
                let mut names: Vec<String> = ["ObjectiveC", "Foundation"]
                    .iter()
                    .map(|module| fold(FNV_OFFSET, module))
                    .chain(imports.iter().copied())
                    .filter_map(|module| available.get(&module))
                    .flatten()
                    .filter(|module| module.family == one.family)
                    .filter_map(|module| module.path.file_stem()?.to_str().map(str::to_string))
                    .collect();
                names.sort_unstable();
                names.dedup();
                names
            })
            .collect();
        (Listing { chosen, stems }, available)
    }

    fn facts(self, chosen: &[Chosen], available: &KeyMap<Vec<Module>>, imports: &[u64], wanted: Wanted) -> Read {
        if chosen.is_empty() {
            return Read::default();
        }
        let mut walk = Walk { wanted, ..Walk::default() };
        self.extend(&mut walk, available, &roots_of(available, imports), chosen);
        let mut signatures = std::mem::take(&mut walk.signatures);
        signatures.sort_unstable();
        signatures.dedup();
        let (keys, initializers) = resolve(&walk.declared, walk.closures);
        Read { keys, open: open(&walk.declared), signatures, initializers }
    }

    fn member_index(self, chosen: &[Chosen], available: &KeyMap<Vec<Module>>, imports: &[u64]) -> MemberIndex {
        if chosen.is_empty() {
            return MemberIndex::empty();
        }
        let known_modules: KeySet =
            available.keys().copied().chain(IMPLICIT.iter().map(|module| fold(FNV_OFFSET, module))).collect();
        let mut walk = Walk::default();
        let mut parts = Vec::new();
        let roots = roots_of(available, imports);
        let mut pending: Vec<(u64, Family)> =
            chosen.iter().flat_map(|one| roots.iter().map(move |&root| (root, one.family))).collect();
        while !pending.is_empty() {
            self.walk_member_from(&mut walk, available, &pending, &known_modules, &mut parts);
            pending = overlays(&mut walk, available);
        }
        build_member_index(parts, available)
    }

    fn walk_member_from(
        self,
        walk: &mut Walk,
        available: &KeyMap<Vec<Module>>,
        roots: &[(u64, Family)],
        known_modules: &KeySet,
        parts: &mut Vec<MemberScanned>,
    ) {
        let mut frontier: Vec<&Module> = Vec::new();
        for &(root, family) in roots {
            if walk.seen.insert((root, family as u8))
                && let Some(modules) = available.get(&root)
            {
                frontier.extend(modules.iter().filter(|module| module.family == family));
            }
        }
        while !frontier.is_empty() {
            let mut next = Vec::new();
            for mut part in self.scan_member_modules(&frontier, known_modules) {
                for (export, family) in part.exports.drain(..) {
                    if walk.seen.insert((export, family as u8))
                        && let Some(modules) = available.get(&export)
                    {
                        next.extend(modules.iter().filter(|module| module.family == family));
                    }
                }
                if !part.facts.is_empty() || !part.aliases.is_empty() {
                    parts.push(part);
                }
            }
            frontier = next;
        }
    }

    fn scan_member_modules(self, modules: &[&Module], known_modules: &KeySet) -> Vec<MemberScanned> {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let scan_next = || {
            let mut part = MemberScanned::default();
            while let Some(module) = modules.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                let module_key = module.path.file_stem().and_then(|name| name.to_str()).map_or(0, name_key);
                for triple in triples(module.family) {
                    let path = module.path.join(format!("{triple}.swiftinterface"));
                    let Ok(file) = std::fs::File::open(&path) else { continue };
                    scan_members(
                        std::io::BufReader::with_capacity(1 << 16, file),
                        known_modules,
                        module_key,
                        module.family,
                        &mut part,
                    );
                    break;
                }
            }
            part
        };
        let threads = self.jobs.min(modules.len());
        if threads < 2 {
            return vec![scan_next()];
        }
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads).map(|_| scope.spawn(scan_next)).collect();
            handles.into_iter().map(crate::threads::joined).collect()
        })
    }

    fn objc(self, listing: &Listing, preloaded: Option<crate::headers::Preloaded>) -> Option<crate::objc::Objc> {
        let Listing { chosen, stems } = listing;
        if chosen.is_empty() {
            return None;
        }
        let names_of = |(one, stems): (&Chosen, &Vec<String>)| -> Vec<String> {
            crate::panic_probe::at("sdk-names", "");
            stems
                .iter()
                .filter(|name| crate::headers::has_headers(&one.sdk, one.family == Family::Catalyst, name))
                .cloned()
                .collect()
        };
        let names: Vec<Vec<String>> = if chosen.len() < 2 || self.jobs < 2 {
            chosen.iter().zip(stems).map(names_of).collect()
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> =
                    chosen.iter().zip(stems).map(|pair| scope.spawn(move || names_of(pair))).collect();
                handles.into_iter().map(crate::threads::joined).collect()
            })
        };
        let sources: Vec<crate::headers::Source<'_>> = chosen
            .iter()
            .zip(names)
            .map(|(one, names)| (one.sdk.as_path(), one.family == Family::Catalyst, triples(one.family)[0], names))
            .collect();
        Some(crate::objc::load_with(&sources, preloaded, self.jobs))
    }

    fn extend(self, walk: &mut Walk, available: &KeyMap<Vec<Module>>, roots: &[u64], chosen: &[Chosen]) {
        let mut pending: Vec<(u64, Family)> =
            chosen.iter().flat_map(|one| roots.iter().map(|&root| (root, one.family))).collect();
        while !pending.is_empty() {
            self.walk_from(walk, available, &pending);
            pending = overlays(&mut *walk, available);
        }
    }

    fn walk_from(self, walk: &mut Walk, available: &KeyMap<Vec<Module>>, roots: &[(u64, Family)]) {
        let mut frontier: Vec<&Module> = Vec::new();
        for &(root, family) in roots {
            if walk.seen.insert((root, family as u8))
                && let Some(modules) = available.get(&root)
            {
                frontier.extend(modules.iter().filter(|module| module.family == family));
            }
        }
        while !frontier.is_empty() {
            let mut next = Vec::new();
            for part in self.scan_modules(&frontier, available, &walk.wanted) {
                keep_new(&mut walk.declared, part.declared);
                walk.closures.extend(part.closures);
                walk.signatures.extend(part.signatures);
                for (export, family) in part.exports {
                    if walk.seen.insert((export, family as u8))
                        && let Some(modules) = available.get(&export)
                    {
                        next.extend(modules.iter().filter(|module| module.family == family));
                    }
                }
            }
            frontier = next;
        }
    }

    fn scan_modules(self, modules: &[&Module], available: &KeyMap<Vec<Module>>, wanted: &Wanted) -> Vec<Scanned> {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let scan_next = || {
            crate::panic_probe::at("sdk-swift", "");
            let began = crate::stages::begin();
            let mut part = Scanned::default();
            let mut extras = Extras { wanted, available: Some(available), ..Extras::default() };
            while let Some(module) = modules.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                extras.module = module.path.file_stem().and_then(|name| name.to_str()).map_or(0, name_key);
                for triple in triples(module.family) {
                    let path = module.path.join(format!("{triple}.swiftinterface"));
                    let Ok(file) = std::fs::File::open(&path) else { continue };
                    let mut found = Found::new();
                    scan(std::io::BufReader::with_capacity(1 << 16, file), &mut found, &mut extras);
                    keep_found(&mut part.declared, &mut found);
                    break;
                }
                part.exports.extend(extras.exports.drain(..).map(|export| (export, module.family)));
            }
            part.closures = extras.closures;
            part.signatures = extras.signatures;
            crate::stages::work(crate::stages::Stage::SdkSwift, began);
            part
        };
        let threads = self.jobs.min(modules.len());
        if threads < 2 {
            return vec![scan_next()];
        }
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads).map(|_| scope.spawn(scan_next)).collect();
            handles.into_iter().map(crate::threads::joined).collect()
        })
    }
}

#[cfg(test)]
fn sorted_keys<'a>(names: impl Iterator<Item = (&'a str, u64)>) -> Vec<u64> {
    let mut keys: Vec<u64> = names.map(|(name, flags)| named(name, flags)).collect();
    keys.sort_unstable();
    keys.dedup();
    keys.shrink_to_fit();
    keys
}

fn roots_of(available: &KeyMap<Vec<Module>>, imports: &[u64]) -> Vec<u64> {
    let mut roots: Vec<u64> = IMPLICIT
        .iter()
        .map(|module| fold(FNV_OFFSET, module))
        .chain(imports.iter().copied())
        .filter(|root| available.contains_key(root))
        .collect();
    roots.sort_unstable();
    roots.dedup();
    roots
}

fn overlays(walk: &mut Walk, available: &KeyMap<Vec<Module>>) -> Vec<(u64, Family)> {
    let mut found = Vec::new();
    for &(key, family) in &walk.seen {
        let pending = walk.overlay_paths.entry((key, family)).or_insert_with(|| {
            let mut pending = Vec::new();
            for module in available.get(&key).into_iter().flatten().filter(|module| module.family as u8 == family) {
                let Ok(entries) = std::fs::read_dir(module.path.with_extension("swiftcrossimport")) else { continue };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(bystander) = path
                        .extension()
                        .filter(|extension| *extension == "swiftoverlay")
                        .and_then(|_| path.file_stem()?.to_str())
                    {
                        pending.push(Overlay { bystander: fold(FNV_OFFSET, bystander), family: module.family, path });
                    }
                }
            }
            pending
        });
        pending.retain(|overlay| {
            if !walk.seen.contains(&(overlay.bystander, family)) {
                return true;
            }
            if walk.crossed.insert(overlay.path.clone())
                && let Ok(text) = std::fs::read_to_string(&overlay.path)
            {
                for line in text.lines() {
                    if let Some(name) = line.trim_start().strip_prefix("- name:") {
                        let next = (fold(FNV_OFFSET, name.trim()), overlay.family);
                        if !walk.seen.contains(&(next.0, family)) && !found.contains(&next) {
                            found.push(next);
                        }
                    }
                }
            }
            false
        });
    }
    found
}

struct Overlay {
    bystander: u64,
    family: Family,
    path: PathBuf,
}

#[derive(Default)]
struct Walk {
    declared: Names,
    closures: Vec<u64>,
    signatures: Vec<(u64, Box<str>)>,
    wanted: Wanted,
    seen: HashSet<(u64, u8)>,
    overlay_paths: HashMap<(u64, u8), Vec<Overlay>>,
    crossed: HashSet<PathBuf>,
}

static NOTHING: Wanted =
    Wanted { names: Vec::new(), types: Vec::new(), labeled: Vec::new(), forward: Vec::new(), first: [0; 4] };

struct Extras<'a> {
    exports: Vec<u64>,
    closures: Vec<u64>,
    signatures: Vec<(u64, Box<str>)>,
    wanted: &'a Wanted,
    available: Option<&'a KeyMap<Vec<Module>>>,
    module: u64,
}

impl Default for Extras<'_> {
    fn default() -> Self {
        Self {
            exports: Vec::new(),
            closures: Vec::new(),
            signatures: Vec::new(),
            wanted: &NOTHING,
            available: None,
            module: 0,
        }
    }
}

struct RawMemberFact {
    scope_key: u64,
    member_key: u64,
    module: u64,
    owner_module: u64,
    ty: u32,
}

struct MemberAlias {
    module: u64,
    name: Box<str>,
    key: u64,
    target: Box<str>,
}

#[derive(Default, Clone)]
pub(crate) struct Wanted {
    names: Vec<Box<str>>,
    types: Vec<u64>,
    labeled: Vec<u64>,
    forward: Vec<u64>,
    first: [u64; 4],
}

impl Wanted {
    pub(crate) fn of(entries: Vec<Box<str>>) -> Self {
        let mut names: Vec<Box<str>> = Vec::new();
        let mut labeled: Vec<u64> = Vec::new();
        let mut forward: Vec<u64> = Vec::new();
        for entry in entries {
            if let Some(name) = entry.strip_suffix('\u{1}') {
                forward.push(name_key(name) & !FLAGS);
                names.push(name.into());
                continue;
            }
            match entry.split_once(':') {
                Some((name, label)) => {
                    labeled.push(labeled_key(name, label) & !FLAGS);
                    names.push(name.into());
                }
                None => names.push(entry),
            }
        }
        names.sort_unstable();
        names.dedup();
        labeled.sort_unstable();
        labeled.dedup();
        forward.sort_unstable();
        forward.dedup();
        let mut types: Vec<u64> = names.iter().map(|name| name_key(name) & !FLAGS).collect();
        types.sort_unstable();
        let mut first = [0u64; 4];
        for name in &names {
            if let Some(&byte) = name.as_bytes().first() {
                first[usize::from(byte >> 6)] |= 1 << (byte & 63);
            }
        }
        Self { names, types, labeled, forward, first }
    }

    fn has_forward(&self, key: u64) -> bool {
        self.forward.binary_search(&(key & !FLAGS)).is_ok()
    }

    fn has_label(&self, key: u64) -> bool {
        self.labeled.binary_search(&(key & !FLAGS)).is_ok()
    }

    fn has_type(&self, key: u64) -> bool {
        self.types.binary_search(&(key & !FLAGS)).is_ok()
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    fn has(&self, name: &[u8]) -> bool {
        let Some(&byte) = name.first() else { return false };
        self.first[usize::from(byte >> 6)] >> (byte & 63) & 1 != 0
            && self.names.binary_search_by(|wanted| wanted.as_bytes().cmp(name)).is_ok()
    }
}

struct Listing {
    chosen: Vec<Chosen>,
    stems: Vec<Vec<String>>,
}

type CStructs = std::sync::Arc<std::sync::OnceLock<Vec<u64>>>;
type CCache = std::sync::Mutex<(HashMap<Vec<u8>, i64>, crate::cdecl::Cache)>;

pub(crate) struct Facts {
    lookup: Option<Lookup>,
    imports: std::sync::OnceLock<Vec<u64>>,
    closures: std::sync::OnceLock<Wanted>,
    added: std::sync::Mutex<Platforms>,
    listing: std::sync::OnceLock<Listing>,
    available: std::sync::Mutex<Option<std::sync::Arc<KeyMap<Vec<Module>>>>>,
    ready: std::sync::OnceLock<Vec<u64>>,
    open: std::sync::OnceLock<KeyMap<Open>>,
    signatures: std::sync::OnceLock<Vec<(u64, Box<str>)>>,
    initializers: std::sync::OnceLock<KeyMap<Initializers>>,
    objc: std::sync::OnceLock<Option<crate::objc::Objc>>,
    structs: std::sync::OnceLock<Vec<u64>>,
    c_structs: std::sync::Mutex<HashMap<Vec<u64>, CStructs>>,
    c_modules: std::sync::OnceLock<Vec<u64>>,
    c_caches: std::sync::OnceLock<Vec<CCache>>,
    member_types: std::sync::OnceLock<MemberIndex>,
}

impl Facts {
    pub(crate) fn new(lookup: Lookup) -> Self {
        Self { lookup: Some(lookup), ..Self::empty() }
    }

    fn listed(&self, lookup: Lookup, imports: &[u64]) -> &Listing {
        self.listing.get_or_init(|| {
            let (listing, available) = lookup.listing(imports);
            *self.available.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(available);
            listing
        })
    }

    pub(crate) fn missing(&self) -> bool {
        self.listing.get().is_some_and(|listing| listing.chosen.is_empty())
    }

    pub(crate) fn platforms(&self, platforms: Platforms) {
        if let Ok(mut added) = self.added.lock() {
            added.merge(platforms);
        }
    }

    fn effective(&self) -> Option<Lookup> {
        let lookup = self.lookup?;
        let mut platforms = lookup.platforms;
        if let Ok(added) = self.added.lock() {
            platforms.merge(*added);
        }
        Some(Lookup { platforms, ..lookup })
    }

    pub(crate) fn objc(&self) -> Option<&crate::objc::Objc> {
        self.objc
            .get_or_init(|| {
                let began = crate::stages::begin();
                let imports = self.imports.get().map_or(&[][..], Vec::as_slice);
                let objc = self.effective().and_then(|lookup| lookup.objc(self.listed(lookup, imports), None));
                crate::stages::wall(crate::stages::Stage::SdkObjc, began);
                objc
            })
            .as_ref()
    }

    #[cfg(test)]
    pub(crate) fn with_objc(self, text: &str) -> Self {
        let _ = self.objc.set(Some(crate::objc::Objc::of(text)));
        self
    }

    #[cfg(test)]
    pub(crate) fn with_swift(self, module: &str, text: &str) -> Self {
        let mut found = Found::new();
        scan(text.as_bytes(), &mut found, &mut Extras { module: name_key(module), ..Extras::default() });
        let mut declared = Names::default();
        keep_found(&mut declared, &mut found);
        let (_, initializers) = resolve(&declared, Vec::new());
        let _ = self.initializers.set(initializers);
        self
    }

    #[cfg(test)]
    pub(crate) fn opening(self, name: &str, objc: bool, parents: &[&str]) -> Self {
        let parents = parents.iter().map(|&parent| name_key(parent)).collect();
        let _ = self.open.set(KeyMap::from_iter([(name_key(name), Open { objc, parents })]));
        self
    }

    #[cfg(test)]
    pub(crate) fn known(names: &[&str]) -> Self {
        Self::known_bound(names, &[])
    }

    #[cfg(test)]
    pub(crate) fn known_bound(names: &[&str], bound: &[&str]) -> Self {
        Self::known_types(names, bound, &[], &[])
    }

    fn empty() -> Self {
        Self {
            lookup: None,
            imports: std::sync::OnceLock::new(),
            closures: std::sync::OnceLock::new(),
            added: std::sync::Mutex::new(Platforms::default()),
            listing: std::sync::OnceLock::new(),
            available: std::sync::Mutex::new(None),
            ready: std::sync::OnceLock::new(),
            open: std::sync::OnceLock::new(),
            signatures: std::sync::OnceLock::new(),
            initializers: std::sync::OnceLock::new(),
            objc: std::sync::OnceLock::new(),
            structs: std::sync::OnceLock::new(),
            c_structs: std::sync::Mutex::new(HashMap::new()),
            c_modules: std::sync::OnceLock::new(),
            c_caches: std::sync::OnceLock::new(),
            member_types: std::sync::OnceLock::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_structs(self, names: &[&str]) -> Self {
        let mut keys: Vec<u64> = names.iter().map(|name| qualified_key(name)).collect();
        keys.sort_unstable();
        let _ = self.structs.set(keys);
        self
    }

    fn read_structs(&self, imports: &[u64]) -> Vec<u64> {
        let began = crate::stages::begin();
        let found = self.read_structs_inner(imports);
        crate::stages::wall(crate::stages::Stage::SdkC, began);
        found
    }

    fn c_caches(&self, listing: &Listing) -> &[CCache] {
        self.c_caches.get_or_init(|| {
            listing
                .chosen
                .iter()
                .map(|one| {
                    let macros = crate::headers::target_conditions(&one.sdk, triples(one.family)[0]);
                    std::sync::Mutex::new((macros, crate::cdecl::Cache::default()))
                })
                .collect()
        })
    }

    fn c_modules(&self) -> &[u64] {
        self.c_modules.get_or_init(|| {
            let Some(lookup) = self.effective() else { return Vec::new() };
            let began = crate::stages::begin();
            let all_imports = self.imports.get().map_or(&[][..], Vec::as_slice);
            let listing = self.listed(lookup, all_imports);
            let caches = self.c_caches(listing);
            let mut found: Vec<u64> = listing.stems.iter().flatten().map(|name| fold(FNV_OFFSET, name)).collect();
            for (one, cell) in listing.chosen.iter().zip(caches) {
                let mut guard = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let (macros, cache) = &mut *guard;
                let sdk = crate::cdecl::Sdk { root: &one.sdk, support: false, platform: None, macros };
                found.extend(crate::cdecl::externs_cached(&sdk, cache).iter().map(|name| fold(FNV_OFFSET, name)));
            }
            found.sort_unstable();
            found.dedup();
            crate::stages::wall(crate::stages::Stage::SdkC, began);
            found
        })
    }

    fn read_structs_inner(&self, imports: &[u64]) -> Vec<u64> {
        let Some(lookup) = self.effective() else { return Vec::new() };
        let all_imports = self.imports.get().map_or(&[][..], Vec::as_slice);
        let listing = self.listed(lookup, all_imports);
        if listing.chosen.is_empty() {
            return Vec::new();
        }
        let caches = self.c_caches(listing);
        let objc_notes = self.objc.get().and_then(Option::as_ref).map(crate::objc::Objc::c_notes);
        let mut found = Vec::new();
        for ((one, stems), cell) in listing.chosen.iter().zip(&listing.stems).zip(caches) {
            let mut names: Vec<String> =
                stems.iter().filter(|name| imports.contains(&fold(FNV_OFFSET, name))).cloned().collect();
            names.sort_unstable();
            names.dedup();
            let (files, notes) = {
                let mut guard = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let (macros, cache) = &mut *guard;
                if let Some(notes) = objc_notes {
                    cache.seed_notes(notes);
                }
                let sdk = crate::cdecl::Sdk {
                    root: &one.sdk,
                    support: one.family == Family::Catalyst,
                    platform: Some(platform_frameworks(one.family)),
                    macros,
                };
                crate::cdecl::collect_cached(&sdk, cache, &names, imports, lookup.jobs)
            };
            found.extend(crate::cdecl::structs_from(&files, &notes));
        }
        found.sort_unstable();
        found.dedup();
        found.shrink_to_fit();
        found
    }

    #[cfg(test)]
    pub(crate) fn conforming(pairs: &[(&str, &str)]) -> Self {
        Self::of_example(&[], pairs)
    }

    #[cfg(test)]
    pub(crate) fn with_attributes(names: &[(&str, u64)]) -> Self {
        let facts = Self::empty();
        let mut keys: Vec<u64> = names.iter().map(|&(name, kind)| attribute(name_key(name), kind)).collect();
        keys.sort_unstable();
        let _ = facts.ready.set(keys);
        facts
    }

    pub(crate) fn of_example(headers: &[(&str, &str)], conformances: &[(&str, &str)]) -> Self {
        let facts = Self::empty();
        let mut keys: Vec<u64> = conformances
            .iter()
            .flat_map(|&(name, protocol)| {
                [entry(name_key(name), VALUE), conformance(name_key(name), name_key(protocol))]
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();
        let _ = facts.ready.set(keys);
        let _ = facts.objc.set(Some(crate::objc::Objc::of_modules(headers)));
        facts
    }

    #[cfg(test)]
    pub(crate) fn known_types(names: &[&str], bound: &[&str], values: &[&str], references: &[&str]) -> Self {
        let facts = Self::empty();
        let _ = facts.ready.set(sorted_keys(
            names
                .iter()
                .map(|&name| (name, if bound.contains(&name) { BOUND } else { 0 }))
                .chain(bound.iter().filter(|name| !names.contains(name)).map(|&name| (name, BOUND)))
                .chain(values.iter().map(|&name| (name, VALUE)))
                .chain(references.iter().map(|&name| (name, REFERENCE))),
        ));
        facts
    }

    #[cfg(test)]
    pub(crate) fn requiring(self, requirements: &[(&str, &str)]) -> Self {
        let mut keys = self.ready.into_inner().unwrap_or_default();
        keys.extend(requirements.iter().map(|&(protocol, member)| requirement(name_key(protocol), name_key(member))));
        keys.sort_unstable();
        let facts = Self { ready: std::sync::OnceLock::new(), ..self };
        let _ = facts.ready.set(keys);
        facts
    }

    pub(crate) fn import(&self, modules: Vec<u64>) {
        let _ = self.imports.set(modules);
    }

    pub(crate) fn want_closures(&self, names: Vec<Box<str>>) {
        let _ = self.closures.set(Wanted::of(names));
    }

    pub(crate) fn want_member_types(&self, _members: Vec<MemberTypeRequest>) {}

    pub(crate) fn member_type(&self, owner: &str, member: &str) -> Option<String> {
        let lookup = self.effective()?;
        let index = self.member_types.get_or_init(|| {
            let imports = self.imports.get().map_or(&[][..], Vec::as_slice);
            let listing = self.listed(lookup, imports);
            if listing.chosen.is_empty() {
                return MemberIndex::empty();
            }
            let available = self
                .available
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .map(std::sync::Arc::clone)
                .unwrap_or_else(|| std::sync::Arc::new(modules(&listing.chosen, lookup.jobs)));
            lookup.member_index(&listing.chosen, &available, imports)
        });
        index.lookup(owner, member)
    }

    pub(crate) fn declares(&self, name: u64) -> bool {
        self.class_bound(name).is_some()
    }

    pub(crate) fn class_bound(&self, name: u64) -> Option<bool> {
        self.flags(name, false).map(|flags| flags & BOUND != 0)
    }

    pub(crate) fn value_type(&self, path: &str) -> bool {
        let value = |key: u64| self.flags(key, true).is_some_and(|flags| flags & VALUE != 0);
        if value(qualified_key(path)) {
            return true;
        }
        let Some((head, tail)) = path.split_once('.') else { return false };
        let module = fold(FNV_OFFSET, head);
        let visible = IMPLICIT.iter().any(|implicit| fold(FNV_OFFSET, implicit) == module)
            || self.imports.get().is_some_and(|imports| imports.contains(&module));
        visible && value(qualified_key(tail))
    }

    pub(crate) fn type_named(&self, name: u64) -> bool {
        self.flags(name, true).is_some()
    }

    pub(crate) fn type_kinds(&self, path: &str) -> u8 {
        let found = self.kinds_of(qualified_key(path));
        if found != 0 {
            return found;
        }
        let Some((head, tail)) = path.split_once('.') else { return 0 };
        let module = fold(FNV_OFFSET, head);
        let visible = IMPLICIT.iter().any(|implicit| fold(FNV_OFFSET, implicit) == module)
            || self.imports.get().is_some_and(|imports| imports.contains(&module));
        if visible { self.kinds_of(qualified_key(tail)) } else { 0 }
    }

    pub(crate) fn kinds_of(&self, name: u64) -> u8 {
        if self.ready.get().is_none()
            && self.objc.get().is_none()
            && let Some(lookup) = self.effective()
            && lookup.jobs >= 2
        {
            let imports = self.imports.get().map_or(&[][..], Vec::as_slice);
            let _ = self.listed(lookup, imports);
            std::thread::scope(|scope| {
                let objc = scope.spawn(|| {
                    let _ = self.objc();
                });
                let _ = self.keys();
                crate::threads::joined(objc);
            });
        }
        let keys = self.keys();
        let base = name & !FLAGS;
        let at = keys.partition_point(|&key| key < base);
        let mut found = keys[at..].iter().take_while(|&&key| key & !FLAGS == base).fold(0, |found, &key| {
            found
                | match key & FLAGS {
                    VALUE => crate::module::STRUCT,
                    flags if flags == VALUE | BOUND => crate::module::ENUM,
                    REFERENCE => crate::module::CLASS,
                    flags if flags == REFERENCE | BOUND => crate::module::ACTOR,
                    0 | BOUND => crate::module::PROTOCOL,
                    _ => 0,
                }
        });
        if let Some(entry) = self.objc().and_then(|objc| objc.get(name)) {
            found |= match entry.imported {
                crate::headers::Imported::Class => crate::module::CLASS,
                crate::headers::Imported::Protocol => crate::module::PROTOCOL,
                crate::headers::Imported::Other => crate::module::UNKNOWN,
            };
        }
        found
    }

    pub(crate) fn c_struct(&self, path: &str, imports: Option<&[u64]>) -> bool {
        let all_imports = self.imports.get().map_or(&[][..], Vec::as_slice);
        let imports = imports.unwrap_or(all_imports);
        let matches = |keys: &[u64]| {
            let present = |name| keys.binary_search(&qualified_key(name)).is_ok();
            present(path)
                || path.split_once('.').is_some_and(|(head, tail)| {
                    let module = fold(FNV_OFFSET, head);
                    let visible = IMPLICIT.iter().any(|implicit| fold(FNV_OFFSET, implicit) == module)
                        || imports.contains(&module);
                    visible && present(tail)
                })
        };
        if let Some(keys) = self.structs.get() {
            return matches(keys);
        }
        let known = self.c_modules();
        let mut modules: Vec<u64> = imports.iter().copied().filter(|module| known.contains(module)).collect();
        modules.sort_unstable();
        modules.dedup();
        let table = std::sync::Arc::clone(
            self.c_structs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(modules.clone())
                .or_default(),
        );
        matches(table.get_or_init(|| self.read_structs(&modules)))
    }

    fn keys(&self) -> &[u64] {
        self.ready.get_or_init(|| {
            let began = crate::stages::begin();
            let imports = self.imports.get().map_or(&[][..], Vec::as_slice);
            let Read { keys, open, signatures, initializers } = self.effective().map_or_else(Read::default, |lookup| {
                let wanted = self.closures.get().map_or_else(Wanted::default, Wanted::clone);
                let listing = self.listed(lookup, imports);
                let available = self
                    .available
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .map(std::sync::Arc::clone)
                    .unwrap_or_default();
                lookup.facts(&listing.chosen, &available, imports, wanted)
            });
            let _ = self.open.set(open);
            let _ = self.signatures.set(signatures);
            let _ = self.initializers.set(initializers);
            crate::stages::wall(crate::stages::Stage::SdkSwift, began);
            keys
        })
    }

    pub(crate) fn open_protocol(&self, name: u64) -> Option<&Open> {
        self.keys();
        self.open.get()?.get(&name)
    }

    pub(crate) fn one_designated_initializer(&self, path: &str) -> bool {
        self.keys();
        let swift = |name: &str| self.initializers.get()?.get(&qualified_key(name));
        if let Some(initializers) = swift(path) {
            return initializers.sole;
        }
        if let Some((module, name)) = path.split_once('.') {
            let module = name_key(module);
            if let Some(initializers) = swift(name).filter(|initializers| initializers.module == module) {
                return initializers.sole;
            }
            let key = qualified_key(name);
            return self
                .objc()
                .is_some_and(|objc| objc.declared_in(key, module) && objc.one_designated_initializer(key));
        }
        self.objc().is_some_and(|objc| objc.one_designated_initializer(name_key(path)))
    }

    fn flags(&self, name: u64, types: bool) -> Option<u64> {
        let keys = self.keys();
        let base = name & !FLAGS;
        let at = keys.partition_point(|&key| key < base);
        keys[at..].iter().take_while(|&&key| key & !FLAGS == base).map(|&key| key & FLAGS).find(|&flags| {
            if types {
                flags & (VALUE | REFERENCE) != 0
            } else {
                flags & (VALUE | REFERENCE | REQUIRES | VOID_CLOSURE | VALUE_CLOSURE) == 0
            }
        })
    }

    pub(crate) fn closure_shapes(&self, name: u64) -> u64 {
        let keys = self.keys();
        let base = name & !FLAGS;
        let at = keys.partition_point(|&key| key < base);
        keys[at..]
            .iter()
            .take_while(|&&key| key & !FLAGS == base)
            .fold(0, |shapes, &key| shapes | key & (VOID_CLOSURE | VALUE_CLOSURE))
    }

    pub(crate) fn signatures(&self, name: u64) -> &[(u64, Box<str>)] {
        self.keys();
        let all = self.signatures.get().map_or(&[][..], Vec::as_slice);
        let base = name & !FLAGS;
        let at = all.partition_point(|&(key, _)| key < base);
        let len = all[at..].iter().take_while(|&&(key, _)| key == base).count();
        &all[at..at + len]
    }

    pub(crate) fn requires(&self, protocol: u64, member: u64) -> bool {
        self.keys().binary_search(&requirement(protocol, member)).is_ok()
    }

    pub(crate) fn conforms(&self, name: u64, protocol: u64) -> bool {
        self.keys().binary_search(&conformance(name, protocol)).is_ok()
    }

    pub(crate) fn attribute_is(&self, name: u64, kind: u64) -> bool {
        self.keys().binary_search(&attribute(name, kind)).is_ok()
    }
}

#[derive(Default)]
struct Scanned {
    declared: Names,
    exports: Vec<(u64, Family)>,
    closures: Vec<u64>,
    signatures: Vec<(u64, Box<str>)>,
}

fn developer_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DEVELOPER_DIR").filter(|dir| !dir.is_empty()) {
        let dir = PathBuf::from(dir);
        let inside = dir.join("Contents/Developer");
        return if inside.is_dir() { inside } else { dir };
    }
    std::fs::read_link("/var/db/xcode_select_link")
        .unwrap_or_else(|_| PathBuf::from("/Applications/Xcode.app/Contents/Developer"))
}

fn find_sdk(family: Family) -> Option<PathBuf> {
    let developer = developer_dir();
    let name = platform_name(family);
    let mut candidates = vec![format!("Platforms/{name}.platform/Developer/SDKs/{name}.sdk")];
    if matches!(family, Family::MacOs | Family::Catalyst) {
        candidates.push("SDKs/MacOSX.sdk".to_string());
    }
    candidates.into_iter().map(|sdk| developer.join(sdk)).find(|sdk| sdk.is_dir())
}

#[cfg(test)]
pub(crate) fn macos_facts() -> Option<Facts> {
    find_sdk(Family::MacOs)?;
    Some(Facts::new(Lookup::of(4, Platforms::of(Family::MacOs))))
}

fn find_declared(platforms: Platforms) -> Vec<Chosen> {
    Family::ALL
        .into_iter()
        .filter(|&family| platforms.contains(family))
        .filter_map(|family| Some(Chosen { family, sdk: find_sdk(family)? }))
        .collect()
}

fn find_sdks(platforms: Platforms) -> Vec<Chosen> {
    let found = find_declared(platforms);
    if found.is_empty() {
        return find_sdk(Family::MacOs).map(|sdk| Chosen { family: Family::MacOs, sdk }).into_iter().collect();
    }
    found
}

fn platform_frameworks(family: Family) -> PathBuf {
    developer_dir().join(format!("Platforms/{}.platform/Developer/Library/Frameworks", platform_name(family)))
}

fn module_roots(chosen: &Chosen) -> Vec<PathBuf> {
    let support: &[&str] = if chosen.family == Family::Catalyst {
        &["System/iOSSupport/usr/lib/swift", "System/iOSSupport/System/Library/Frameworks"]
    } else {
        &[]
    };
    support
        .iter()
        .chain(ROOTS.iter())
        .map(|root| chosen.sdk.join(root))
        .chain(std::iter::once(platform_frameworks(chosen.family)))
        .collect()
}

fn modules(chosen: &[Chosen], jobs: usize) -> KeyMap<Vec<Module>> {
    let owned: Vec<KeyMap<PathBuf>> = if chosen.len() < 2 || jobs < 2 {
        chosen.iter().map(modules_of).collect()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = chosen
                .iter()
                .map(|one| {
                    scope.spawn(move || {
                        crate::panic_probe::at("sdk-modules", "");
                        modules_of(one)
                    })
                })
                .collect();
            handles.into_iter().map(crate::threads::joined).collect()
        })
    };
    let mut found: KeyMap<Vec<Module>> = KeyMap::default();
    for (one, own) in chosen.iter().zip(owned) {
        for (name, path) in own {
            found.entry(name).or_default().push(Module { family: one.family, path });
        }
    }
    found
}

fn modules_of(one: &Chosen) -> KeyMap<PathBuf> {
    let mut own: KeyMap<PathBuf> = KeyMap::default();
    {
        for directory in module_roots(one) {
            let Ok(entries) = std::fs::read_dir(&directory) else { continue };
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else { continue };
                if let Some(module) = name.strip_suffix(".swiftmodule") {
                    own.entry(fold(FNV_OFFSET, module)).or_insert_with(|| directory.join(&name));
                } else if let Some(framework) = name.strip_suffix(".framework") {
                    let path = directory.join(&name).join("Modules").join(format!("{framework}.swiftmodule"));
                    match own.entry(fold(FNV_OFFSET, framework)) {
                        std::collections::hash_map::Entry::Vacant(slot) => {
                            slot.insert(path);
                        }
                        std::collections::hash_map::Entry::Occupied(mut slot) => {
                            let framework = slot.get().parent().and_then(Path::parent).is_some_and(|parent| {
                                parent.extension().is_some_and(|extension| extension == "framework")
                            });
                            if (!framework || !slot.get().is_dir()) && path.is_dir() {
                                slot.insert(path);
                            }
                        }
                    }
                }
            }
        }
    }
    own
}

const ALIAS: u64 = 16;
const EXTENSION: u64 = 32;

fn declare(declared: &mut Found, name: u64, entry: Declared) {
    declared.push((name, entry));
}

fn keep_found(into: &mut Names, from: &mut Found) {
    let mut order: Vec<(u64, usize)> = from.iter().enumerate().map(|(at, &(name, _))| (name, at)).collect();
    order.sort_unstable();
    let mut group: Vec<Declared> = Vec::new();
    let mut next = 0;
    while next < order.len() {
        let name = order[next].0;
        while next < order.len() && order[next].0 == name {
            group.push(std::mem::take(&mut from[order[next].1].1));
            next += 1;
        }
        match into.entry(name) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                let mut kept: Vec<Declared> = Vec::with_capacity(group.len());
                for entry in group.drain(..) {
                    if !kept.contains(&entry) {
                        kept.push(entry);
                    }
                }
                kept.shrink_to_fit();
                slot.insert(kept);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                let known = slot.get_mut();
                for entry in group.drain(..) {
                    if !known.contains(&entry) {
                        known.reserve_exact(1);
                        known.push(entry);
                    }
                }
            }
        }
    }
    from.clear();
}

fn keep_new(into: &mut Names, from: Names) {
    for (name, entries) in from {
        match into.entry(name) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(entries);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                let known = slot.get_mut();
                for entry in entries {
                    if !known.contains(&entry) {
                        known.reserve_exact(1);
                        known.push(entry);
                    }
                }
            }
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct Declared {
    objc: bool,
    bound: bool,
    initializers: Option<u8>,
    initializer_has_default: bool,
    module: u64,
    kind: u64,
    variant: u64,
    parents: Vec<u64>,
    members: Vec<u64>,
    conforms: Vec<u64>,
    attributes: u64,
}

impl Declared {
    fn inherited(&self) -> &[u64] {
        match self.kind {
            0 => &self.parents,
            VALUE | REFERENCE | EXTENSION => &self.conforms,
            _ => &[],
        }
    }
}

fn conformances(name: u64, entries: &[Declared], declared: &Names, keys: &mut Vec<u64>) {
    let mut reached = KeySet::default();
    let mut pending: Vec<u64> = entries.iter().flat_map(|entry| entry.inherited().iter().copied()).collect();
    while let Some(next) = pending.pop() {
        if reached.insert(next) {
            pending
                .extend(declared.get(&next).into_iter().flatten().flat_map(|entry| entry.inherited().iter().copied()));
        }
    }
    keys.extend(reached.into_iter().map(|protocol| conformance(name, protocol)));
}

fn resolve(declared: &Names, closures: Vec<u64>) -> (Vec<u64>, KeyMap<Initializers>) {
    let mut memo = KeyMap::default();
    let mut bounds = KeyMap::default();
    let mut keys: Vec<u64> = closures;
    let mut initializers = KeyMap::default();
    for (&name, entries) in declared {
        if let Some(class) = entries.iter().find(|entry| entry.kind == REFERENCE && entry.variant == 0) {
            let sole = entries.iter().filter(|entry| entry.kind != EXTENSION).all(|entry| {
                entry.initializers == Some(1) && !entry.initializer_has_default
                    || entry.initializers == Some(0) && entry.conforms.is_empty()
            });
            let module = if entries.iter().all(|entry| entry.kind == EXTENSION || entry.module == class.module) {
                class.module
            } else {
                0
            };
            initializers.insert(name, Initializers { module, sole });
        }
        conformances(name, entries, declared, &mut keys);
        let kinds = entries.iter().fold(0, |kinds, entry| kinds | entry.attributes);
        keys.extend(ATTRIBUTE_KINDS.iter().filter(|&&kind| kinds & kind != 0).map(|&kind| attribute(name, kind)));
        let intact = entries.iter().all(|entry| !entry.objc);
        let alias_of_type = entries.iter().find_map(|entry| {
            let target =
                (entry.kind == ALIAS && entry.parents.len() == 1).then(|| declared.get(&entry.parents[0]))??;
            let mut target = target.iter().filter(|entry| entry.kind != EXTENSION).peekable();
            let kind = target.peek()?.kind;
            let target: Vec<&Declared> = target.collect();
            (matches!(kind, VALUE | REFERENCE) && target.iter().all(|entry| entry.kind == kind && !entry.objc))
                .then_some((kind, target))
        });
        if let Some((kind, target)) = alias_of_type {
            for variant in [0, BOUND] {
                if target.iter().any(|entry| entry.variant == variant) {
                    keys.push(entry(name, kind | variant));
                }
            }
            continue;
        }
        let protocol_like = entries.iter().any(|entry| matches!(entry.kind, 0 | ALIAS));
        if protocol_like {
            if known(name, declared, &mut memo) {
                keys.push(entry(name, if class_bound(name, declared, &mut bounds) { BOUND } else { 0 }));
            }
            let mut members = Vec::new();
            collect_members(name, declared, &mut KeySet::default(), &mut members);
            keys.extend(members.into_iter().map(|member| requirement(name, member)));
        }
        for kind in [VALUE, REFERENCE] {
            for variant in [0, BOUND] {
                if intact && entries.iter().any(|entry| entry.kind == kind && entry.variant == variant) {
                    keys.push(entry(name, kind | variant));
                }
            }
        }
    }
    keys.sort_unstable();
    keys.dedup();
    keys.shrink_to_fit();
    (keys, initializers)
}

pub(crate) struct Open {
    pub(crate) objc: bool,
    pub(crate) parents: Vec<u64>,
}

fn open(declared: &Names) -> KeyMap<Open> {
    let mut memo = KeyMap::default();
    let mut found = KeyMap::default();
    for (&name, entries) in declared {
        if entries.iter().any(|entry| matches!(entry.kind, 0 | ALIAS)) && !known(name, declared, &mut memo) {
            let mut parents: Vec<u64> = entries.iter().flat_map(|entry| entry.parents.iter().copied()).collect();
            parents.sort_unstable();
            parents.dedup();
            found.insert(name, Open { objc: entries.iter().any(|entry| entry.objc), parents });
        }
    }
    found
}

fn collect_members(name: u64, declared: &Names, seen: &mut KeySet, out: &mut Vec<u64>) {
    if !seen.insert(name) {
        return;
    }
    for entry in declared.get(&name).into_iter().flatten() {
        out.extend_from_slice(&entry.members);
        for &parent in &entry.parents {
            collect_members(parent, declared, seen, out);
        }
    }
}

fn class_bound(name: u64, declared: &Names, memo: &mut KeyMap<bool>) -> bool {
    if name == name_key("AnyObject") || name == name_key("class") {
        return true;
    }
    if let Some(&answer) = memo.get(&name) {
        return answer;
    }
    memo.insert(name, false);
    let answer = declared.get(&name).is_some_and(|entries| {
        entries
            .iter()
            .any(|entry| entry.bound || entry.parents.iter().any(|&parent| class_bound(parent, declared, memo)))
    });
    memo.insert(name, answer);
    answer
}

fn requires_class(constraints: &str) -> bool {
    constraints.split('{').next().unwrap_or(constraints).split(',').filter_map(|item| item.split_once(':')).any(
        |(subject, bound)| {
            subject.trim() == "Self"
                && bound.trim().rsplit("::").next().and_then(|name| name.rsplit('.').next()) == Some("AnyObject")
        },
    )
}

fn known(name: u64, declared: &Names, memo: &mut KeyMap<bool>) -> bool {
    if EMPTY_KEYS.contains(&name) {
        return true;
    }
    if let Some(&answer) = memo.get(&name) {
        return answer;
    }
    memo.insert(name, true);
    let answer = declared.get(&name).is_some_and(|entries| {
        entries.iter().all(|entry| !entry.objc && entry.parents.iter().all(|&parent| known(parent, declared, memo)))
    });
    memo.insert(name, answer);
    answer
}

fn identifier(text: &str) -> (&str, &str) {
    let end = text.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(text.len());
    text.split_at(end)
}

fn params_have_arrow(tail: &[u8]) -> bool {
    balanced(tail, b'(', b')').is_some_and(|end| tail[..end].windows(2).any(|pair| pair == b"->"))
}

fn shape_words(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut words = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        let start = at;
        if bytes[at..].starts_with(b"->") {
            at += 2;
        } else if is_word(byte) || byte == b'@' {
            at += 1;
            while at < bytes.len() {
                if is_word(bytes[at]) || bytes[at] == b'.' {
                    at += 1;
                } else if bytes[at..].starts_with(b"::") && bytes.get(at + 2).is_some_and(|&next| is_word(next)) {
                    at += 2;
                } else {
                    break;
                }
            }
        } else {
            at += 1;
            while !text.is_char_boundary(at) {
                at += 1;
            }
        }
        words.push(&text[start..at]);
    }
    words
}

fn balanced(text: &[u8], open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = 0;
    loop {
        let found = at + position_of(&text[at..], [open, close, b'"'])?;
        at = found + 1;
        match text[found] {
            b'"' => loop {
                let end = at + position_of(text.get(at..)?, *b"\"\\")?;
                at = end + if text[end] == b'\\' { 2 } else { 1 };
                if text[end] == b'"' {
                    break;
                }
            },
            byte if byte == open => depth += 1,
            _ => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(found + 1);
                }
            }
        }
    }
}

pub(crate) fn position_of<const N: usize>(text: &[u8], needles: [u8; N]) -> Option<usize> {
    const LOW: u64 = 0x0101_0101_0101_0101;
    let (words, remainder) = text.as_chunks::<8>();
    for (at, word) in words.iter().enumerate() {
        let word = u64::from_le_bytes(*word);
        let found = needles.iter().fold(0, |found, &needle| {
            let word = word ^ (LOW * u64::from(needle));
            found | (word.wrapping_sub(LOW) & !word & (LOW << 7))
        });
        if found != 0 {
            return Some(at * 8 + (found.trailing_zeros() / 8) as usize);
        }
    }
    remainder.iter().position(|byte| needles.contains(byte)).map(|found| words.len() * 8 + found)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn trim_start(text: &[u8]) -> &[u8] {
    let start = text.iter().position(|byte| !byte.is_ascii_whitespace()).unwrap_or(text.len());
    &text[start..]
}

fn imported_module(after: &[u8]) -> Option<u64> {
    let mut rest = trim_start(after);
    let end = rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len());
    if matches!(&rest[..end], b"struct" | b"class" | b"enum" | b"protocol" | b"typealias" | b"func" | b"var" | b"let") {
        rest = trim_start(&rest[end..]);
    }
    let end = rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).ok().filter(|module| !module.is_empty()).map(|module| fold(FNV_OFFSET, module))
}

fn newline(text: &[u8]) -> Option<usize> {
    position_of(text, *b"\n")
}

#[derive(Default)]
struct Scan {
    pending: bool,
    pending_attributes: u64,
    pending_missing_initializers: bool,
    wrappers: Vec<u64>,
    scope: Vec<Scope>,
    body: Option<(usize, bool)>,
}

struct Scope {
    indent: usize,
    key: u64,
    protocol: u64,
    owner: u64,
    class: Option<usize>,
}

fn macro_role(arguments: &[u8]) -> u64 {
    let words: Vec<&[u8]> =
        arguments.split(|&byte| !(is_word(byte) || byte == b'$')).filter(|word| !word.is_empty()).collect();
    match words.first() {
        Some(&b"member") if words.iter().any(|&word| word == b"init" || word == b"arbitrary") => MACRO_ADDS_INIT,
        Some(&b"memberAttribute") => MACRO_ADDS_ATTRIBUTES,
        _ => 0,
    }
}

fn takes_wrapped_value(after: &[u8]) -> bool {
    let after = trim_start(after);
    let after = if after.first() == Some(&b'<') {
        balanced(after, b'<', b'>').map_or(&[][..], |end| trim_start(&after[end..]))
    } else {
        after
    };
    let Some(inside) = after.strip_prefix(b"(") else { return false };
    let inside = trim_start(inside);
    let end = inside.iter().position(|&byte| !is_word(byte)).unwrap_or(inside.len());
    &inside[..end] == b"wrappedValue"
}

impl Scan {
    fn skip_body(&mut self, line: &[u8], rest: &[u8], indent: usize) {
        if line.last() == Some(&b'{') && self.scope.last().is_none_or(|scope| scope.indent < indent) && opens_body(rest)
        {
            self.body = Some((indent + 1, false));
        }
    }
}

fn member_declared_type(mut rest: &[u8]) -> Option<(&str, &str)> {
    let keyword = loop {
        rest = trim_start(rest);
        if rest.first() == Some(&b'@') {
            rest = skip_attribute(rest);
            continue;
        }
        let end = rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len());
        match &rest[..end] {
            b"public" | b"open" | b"static" | b"class" | b"final" | b"nonisolated" | b"mutating" | b"nonmutating"
            | b"optional" | b"required" | b"override" | b"dynamic" | b"consuming" | b"borrowing" | b"prefix"
            | b"postfix" | b"infix" => rest = &rest[end..],
            keyword @ (b"func" | b"var" | b"let") => {
                rest = trim_start(&rest[end..]);
                break keyword;
            }
            _ => return None,
        }
    };
    let (member, tail) = member_identifier(rest)?;
    let ty = if keyword == b"func" { method_return_type(tail).unwrap_or("Void") } else { property_type(tail)? };
    Some((member, ty))
}

fn member_identifier(rest: &[u8]) -> Option<(&str, &[u8])> {
    let rest = trim_start(rest);
    let (name, tail) = if rest.first() == Some(&b'`') {
        let end = position_of(&rest[1..], *b"`")? + 1;
        (&rest[1..end], &rest[end + 1..])
    } else {
        let operator = |byte: &u8| b"/=-+!*%<>&|^~?".contains(byte);
        let end = match rest.first() {
            Some(first) if operator(first) => rest.iter().position(|byte| !operator(byte)).unwrap_or(rest.len()),
            _ => rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len()),
        };
        (&rest[..end], &rest[end..])
    };
    let name = std::str::from_utf8(name).ok().filter(|name| !name.is_empty())?;
    Some((name, tail))
}

fn property_type(tail: &[u8]) -> Option<&str> {
    let colon = top_level_delimiter(tail, b':')?;
    let rest = trim_start(&tail[colon + 1..]);
    let end = declared_type_end(rest);
    std::str::from_utf8(trim_start(&rest[..end])).ok().filter(|ty| !ty.is_empty())
}

fn method_return_type(tail: &[u8]) -> Option<&str> {
    let mut parentheses = 0usize;
    let mut brackets = 0usize;
    let mut angles = 0usize;
    let mut at = 0;
    while at < tail.len() {
        if parentheses == 0 && brackets == 0 && angles == 0 && tail[at..].starts_with(b"->") {
            let rest = trim_start(&tail[at + 2..]);
            let end = declared_type_end(rest);
            return std::str::from_utf8(trim_start(&rest[..end])).ok().filter(|ty| !ty.is_empty());
        }
        match tail[at] {
            b'(' => parentheses += 1,
            b')' => parentheses = parentheses.saturating_sub(1),
            b'[' => brackets += 1,
            b']' => brackets = brackets.saturating_sub(1),
            b'<' => angles += 1,
            b'>' => angles = angles.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    None
}

fn top_level_delimiter(text: &[u8], delimiter: u8) -> Option<usize> {
    let mut parentheses = 0usize;
    let mut brackets = 0usize;
    let mut angles = 0usize;
    for (at, &byte) in text.iter().enumerate() {
        if byte == delimiter && parentheses == 0 && brackets == 0 && angles == 0 {
            return Some(at);
        }
        match byte {
            b'(' => parentheses += 1,
            b')' => parentheses = parentheses.saturating_sub(1),
            b'[' => brackets += 1,
            b']' => brackets = brackets.saturating_sub(1),
            b'<' => angles += 1,
            b'>' => angles = angles.saturating_sub(1),
            _ => {}
        }
    }
    None
}

fn declared_type_end(text: &[u8]) -> usize {
    let mut parentheses = 0usize;
    let mut brackets = 0usize;
    let mut angles = 0usize;
    let mut at = 0;
    while at < text.len() {
        let byte = text[at];
        if parentheses == 0
            && brackets == 0
            && angles == 0
            && (matches!(byte, b'{' | b'=' | b';') || text[at..].starts_with(b" where "))
        {
            return at;
        }
        match byte {
            b'(' => parentheses += 1,
            b')' => parentheses = parentheses.saturating_sub(1),
            b'[' => brackets += 1,
            b']' => brackets = brackets.saturating_sub(1),
            b'<' => angles += 1,
            b'>' => angles = angles.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    text.len()
}

#[derive(Default)]
struct TypePool {
    buf: String,
    spans: Vec<(u32, u32)>,
    index: HashMap<Box<str>, u32>,
}

impl TypePool {
    fn intern(&mut self, ty: &str) -> u32 {
        if let Some(&id) = self.index.get(ty) {
            return id;
        }
        let id = u32::try_from(self.spans.len()).unwrap_or(u32::MAX);
        let start = u32::try_from(self.buf.len()).unwrap_or(u32::MAX);
        self.buf.push_str(ty);
        let end = u32::try_from(self.buf.len()).unwrap_or(u32::MAX);
        self.spans.push((start, end));
        self.index.insert(ty.into(), id);
        id
    }

    fn get(&self, id: u32) -> &str {
        let (start, end) = self.spans[id as usize];
        &self.buf[start as usize..end as usize]
    }
}

fn keep_member_fact(found: &mut MemberScanned, scope: &MemberScope, member: &str, ty: &str, module: u64) {
    let owner_module = if scope.extension { scope.target_module.unwrap_or(module) } else { module };
    let ty = found.types.intern(ty);
    found.facts.push(RawMemberFact { scope_key: scope.key, member_key: name_key(member), module, owner_module, ty });
}

#[derive(Default)]
struct MemberScanned {
    exports: Vec<(u64, Family)>,
    facts: Vec<RawMemberFact>,
    types: TypePool,
    aliases: Vec<MemberAlias>,
}

#[derive(Default)]
struct MemberScan {
    scopes: Vec<MemberScope>,
    body: Option<(usize, bool)>,
}

struct MemberScope {
    indent: usize,
    key: u64,
    protocol: bool,
    extension: bool,
    target_module: Option<u64>,
    public: bool,
}

fn scan_members(
    mut reader: impl std::io::BufRead,
    known_modules: &KeySet,
    module: u64,
    family: Family,
    found: &mut MemberScanned,
) {
    let mut state = MemberScan::default();
    let mut carry = Vec::new();
    while let Ok(chunk) = reader.fill_buf()
        && !chunk.is_empty()
    {
        let length = chunk.len();
        let mut start = 0;
        while let Some(end) = newline(&chunk[start..]) {
            let end = start + end;
            if carry.is_empty() {
                scan_member_line(&chunk[start..end], &mut state, known_modules, module, family, found);
            } else {
                carry.extend_from_slice(&chunk[start..end]);
                scan_member_line(&carry, &mut state, known_modules, module, family, found);
                carry.clear();
            }
            start = end + 1;
        }
        carry.extend_from_slice(&chunk[start..]);
        reader.consume(length);
    }
    if !carry.is_empty() {
        scan_member_line(&carry, &mut state, known_modules, module, family, found);
    }
}

fn scan_member_line(
    line: &[u8],
    state: &mut MemberScan,
    known_modules: &KeySet,
    module: u64,
    family: Family,
    found: &mut MemberScanned,
) {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let mut rest = trim_start(line);
    let indent = line.len() - rest.len();
    if let Some((base, settled)) = state.body {
        if rest.is_empty() || rest.first() == Some(&b'#') {
            return;
        }
        if indent >= base {
            if !settled {
                state.body = Some((indent, true));
            }
            return;
        }
        state.body = None;
    }
    if rest.first() == Some(&b'}') {
        while state.scopes.last().is_some_and(|scope| scope.indent >= indent) {
            state.scopes.pop();
        }
        return;
    }
    let mut exported = false;
    while rest.first() == Some(&b'@') {
        let after = &rest[1..];
        let end = after.iter().position(|&byte| !(is_word(byte) || matches!(byte, b'.' | b':'))).unwrap_or(after.len());
        exported |= &after[..end] == b"_exported";
        let after = &after[end..];
        rest = trim_start(if after.first() == Some(&b'(') {
            balanced(after, b'(', b')').map_or(&[][..], |end| &after[end..])
        } else {
            after
        });
    }
    if rest.is_empty() {
        return;
    }
    let mut public = false;
    let keyword = loop {
        let end = rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len());
        match &rest[..end] {
            b"public" | b"open" => public = true,
            b"internal" | b"package" | b"private" | b"fileprivate" | b"static" | b"final" | b"nonisolated"
            | b"mutating" | b"nonmutating" | b"required" | b"optional" | b"override" | b"dynamic" | b"consuming"
            | b"borrowing" | b"prefix" | b"postfix" | b"infix" => {}
            b"class"
                if {
                    let after = trim_start(&rest[end..]);
                    after.starts_with(b"func") || after.starts_with(b"var")
                } => {}
            word => break word,
        }
        rest = trim_start(&rest[end..]);
    };
    if keyword == b"import" {
        if exported && let Some(imported) = imported_module(&rest[keyword.len()..]) {
            found.exports.push((imported, family));
        }
        return;
    }
    while state.scopes.last().is_some_and(|scope| scope.indent >= indent) {
        state.scopes.pop();
    }
    if keyword == b"extension" {
        let after = trim_start(&rest[keyword.len()..]);
        let end = after
            .iter()
            .enumerate()
            .position(|(at, &byte)| {
                b" <{,\t".contains(&byte)
                    || byte == b':' && after.get(at + 1) != Some(&b':') && (at == 0 || after[at - 1] != b':')
            })
            .unwrap_or(after.len());
        if let Ok(target) = std::str::from_utf8(&after[..end]) {
            let mut target_module = target.rsplit_once("::").map(|(module, _)| fold(FNV_OFFSET, module));
            let mut target = target.rsplit("::").next().unwrap_or(target);
            if target_module.is_none()
                && let Some((module_name, tail)) = target.split_once('.')
                && known_modules.contains(&fold(FNV_OFFSET, module_name))
            {
                target_module = Some(fold(FNV_OFFSET, module_name));
                target = tail;
            }
            let mut segments = target.split('.').map(|segment| segment.trim_matches('`'));
            if let Some(first) = segments.next().filter(|first| !first.is_empty()) {
                let key = segments.fold(name_key(first), nested_key);
                if line.last() == Some(&b'{') {
                    state.scopes.push(MemberScope {
                        indent,
                        key,
                        protocol: false,
                        extension: true,
                        target_module,
                        public,
                    });
                }
            }
        }
        return;
    }
    if matches!(keyword, b"struct" | b"class" | b"enum" | b"actor" | b"protocol") {
        let after = trim_start(&rest[keyword.len()..]);
        let Some((name, _)) = member_identifier(after) else { return };
        if public && line.last() == Some(&b'{') {
            let key = state.scopes.last().map_or_else(|| name_key(name), |scope| nested_key(scope.key, name));
            state.scopes.push(MemberScope {
                indent,
                key,
                protocol: keyword == b"protocol",
                extension: false,
                target_module: None,
                public: false,
            });
        }
        return;
    }
    if keyword == b"typealias" && public {
        let after = trim_start(&rest[keyword.len()..]);
        let Some((name, tail)) = member_identifier(after) else { return };
        let tail = trim_start(tail);
        if let Some(target) = tail.strip_prefix(b"=")
            && let Ok(target) = std::str::from_utf8(trim_start(target))
        {
            let key = state.scopes.last().map_or_else(|| name_key(name), |scope| nested_key(scope.key, name));
            found.aliases.push(MemberAlias { module, name: name.into(), key, target: target.trim().into() });
        }
        return;
    }
    let Some(scope) = state.scopes.last() else { return };
    if indent <= scope.indent || !(public || scope.public || scope.protocol) {
        return;
    }
    if line.last() == Some(&b'{') && opens_body(rest) {
        state.body = Some((indent + 1, false));
    }
    if let Some((member, ty)) = member_declared_type(rest) {
        keep_member_fact(found, scope, member, ty, module);
    }
}

fn scan(mut reader: impl std::io::BufRead, declared: &mut Found, exports: &mut Extras) {
    let mut state = Scan::default();
    let mut carry = Vec::new();
    while let Ok(chunk) = reader.fill_buf()
        && !chunk.is_empty()
    {
        let length = chunk.len();
        let mut start = 0;
        while let Some(found) = newline(&chunk[start..]) {
            let end = start + found;
            if carry.is_empty() {
                scan_line(&chunk[start..end], &mut state, declared, exports);
            } else {
                carry.extend_from_slice(&chunk[start..end]);
                scan_line(&carry, &mut state, declared, exports);
                carry.clear();
            }
            start = end + 1;
        }
        carry.extend_from_slice(&chunk[start..]);
        reader.consume(length);
    }
    if !carry.is_empty() {
        scan_line(&carry, &mut state, declared, exports);
    }
}

fn nested_key(outer: u64, name: &str) -> u64 {
    fold(fold(outer, "."), name)
}

fn is_module(name: &str, exports: &Extras<'_>) -> bool {
    let key = fold(FNV_OFFSET, name);
    key == exports.module
        || IMPLICIT.iter().any(|implicit| fold(FNV_OFFSET, implicit) == key)
        || exports.available.is_some_and(|available| available.contains_key(&key))
}

fn skip_attribute(rest: &[u8]) -> &[u8] {
    let after = &rest[1..];
    let end = after.iter().position(|&byte| !(is_word(byte) || matches!(byte, b'.' | b':'))).unwrap_or(after.len());
    let after = &after[end..];
    if after.first() == Some(&b'(') { balanced(after, b'(', b')').map_or(&[][..], |end| &after[end..]) } else { after }
}

fn opens_body(mut rest: &[u8]) -> bool {
    loop {
        rest = trim_start(rest);
        if rest.first() == Some(&b'@') {
            rest = skip_attribute(rest);
            continue;
        }
        let end = rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len());
        match &rest[..end] {
            b"func"
            | b"init"
            | b"deinit"
            | b"subscript"
            | b"var"
            | b"let"
            | b"get"
            | b"set"
            | b"willSet"
            | b"didSet"
            | b"_read"
            | b"_modify"
            | b"read"
            | b"modify"
            | b"unsafeAddress"
            | b"unsafeMutableAddress" => return true,
            b"public" | b"open" | b"internal" | b"package" | b"static" | b"final" | b"nonisolated" | b"mutating"
            | b"nonmutating" | b"override" | b"convenience" | b"required" | b"dynamic" | b"lazy" | b"prefix"
            | b"postfix" | b"infix" | b"consuming" | b"borrowing" | b"optional" | b"distributed" => {
                rest = &rest[end..];
            }
            _ => return false,
        }
    }
}

fn scan_line(line: &[u8], state: &mut Scan, declared: &mut Found, exports: &mut Extras) {
    {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut rest = trim_start(line);
        let indent = line.len() - rest.len();
        if let Some((base, settled)) = state.body {
            if rest.is_empty() || rest.first() == Some(&b'#') {
                return;
            }
            if indent >= base {
                if !settled {
                    state.body = Some((indent, true));
                }
                return;
            }
            state.body = None;
        }
        if rest.first() == Some(&b'}') {
            while state.scope.last().is_some_and(|scope| scope.indent >= indent) {
                state.scope.pop();
            }
            state.pending = false;
            state.pending_attributes = 0;
            state.pending_missing_initializers = false;
            return;
        }
        if let Some(&Scope { indent: open, protocol, .. }) = state.scope.last()
            && protocol != 0
            && indent > open
        {
            if let Some(member) = member_of(rest)
                && let Some((_, entry)) = declared.iter_mut().rev().find(|(name, _)| *name == protocol)
            {
                entry.members.push(member);
            }
            state.pending = false;
            return;
        }
        let asked = !exports.wanted.is_empty();
        let scope = state.scope.last().filter(|scope| indent > scope.indent);
        let class = scope.and_then(|scope| scope.class);
        let wrapper = scope.filter(|scope| state.wrappers.contains(&scope.key)).map(|scope| scope.key);
        let in_wrapper = wrapper.is_some();
        let may_declare = match rest.first() {
            Some(b'@') => true,
            Some(b'e') => rest.starts_with(b"extension "),
            Some(b'p' | b'o' | b'n' | b'i' | b'f') => {
                rest.strip_prefix(b"public ").is_none_or(|after| match after.first() {
                    Some(b'p' | b't' | b'n' | b'o' | b's' | b'e' | b'c' | b'a' | b'r' | b'd') => true,
                    Some(b'm') => asked || after.starts_with(b"macro "),
                    Some(b'f') => after.starts_with(b"final") || asked && after.starts_with(b"func"),
                    Some(b'i') => {
                        after.starts_with(b"indirect")
                            || after.starts_with(b"internal")
                            || (asked || in_wrapper || class.is_some()) && after.starts_with(b"init")
                    }
                    _ => false,
                })
            }
            Some(b'c' | b'r' | b'd') => class.is_some(),
            _ => false,
        };
        if !may_declare {
            state.pending = false;
            state.pending_attributes = 0;
            state.pending_missing_initializers = false;
            state.skip_body(line, rest, indent);
            return;
        }
        let mut objc = std::mem::take(&mut state.pending);
        let mut kinds = std::mem::take(&mut state.pending_attributes);
        let mut missing_initializers = std::mem::take(&mut state.pending_missing_initializers);
        let mut attributes = false;
        let mut exported = false;
        while rest.first() == Some(&b'@') {
            attributes = true;
            let after = &rest[1..];
            let end =
                after.iter().position(|&byte| !(is_word(byte) || matches!(byte, b'.' | b':'))).unwrap_or(after.len());
            let name = &after[..end];
            objc |= name == b"objc";
            missing_initializers |= name == b"_hasMissingDesignatedInitializers";
            exported |= name == b"_exported";
            kinds |= match name {
                b"propertyWrapper" => WRAPPER,
                b"globalActor" => GLOBAL_ACTOR,
                _ => 0,
            };
            let after = &after[end..];
            let arguments = if after.first() == Some(&b'(') { balanced(after, b'(', b')') } else { None };
            if name == b"attached"
                && let Some(close) = arguments
            {
                kinds |= macro_role(&after[1..close - 1]);
            }
            rest = trim_start(match arguments {
                Some(end) => &after[end..],
                None if after.first() == Some(&b'(') => &[][..],
                None => after,
            });
        }
        if rest.is_empty() {
            state.pending = objc && attributes;
            state.pending_attributes = kinds;
            state.pending_missing_initializers = missing_initializers;
            return;
        }
        let mut public = false;
        let mut convenience = false;
        let keyword = loop {
            let end = rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len());
            match &rest[..end] {
                b"public" | b"open" => public = true,
                b"nonisolated" | b"internal" | b"package" | b"final" | b"indirect" | b"required" | b"distributed" => {}
                b"convenience" if asked || class.is_some() => convenience = true,
                b"override" | b"dynamic" if asked || class.is_some() => {}
                b"static" | b"mutating" | b"nonmutating" if asked => {}
                word => break word,
            }
            rest = trim_start(&rest[end..]);
        };
        if keyword == b"import" {
            if exported && let Some(module) = imported_module(&rest[keyword.len()..]) {
                exports.exports.push(module);
            }
            return;
        }
        while state.scope.last().is_some_and(|scope| scope.indent >= indent) {
            state.scope.pop();
        }
        if keyword == b"init"
            && !convenience
            && let Some(at) = class
        {
            let entry = &mut declared[at].1;
            if let Some(count) = &mut entry.initializers {
                // An override does not inherit defaults written on a Swift initializer.
                if *count == 0 {
                    let tail = &rest[keyword.len()..];
                    entry.initializer_has_default = position_of(tail, *b"=")
                        .is_some_and(|equals| balanced(tail, b'(', b')').is_some_and(|end| equals < end));
                }
                *count = (*count + 1).min(2);
            }
        }
        if keyword == b"macro" {
            let (name, _) = identifier(std::str::from_utf8(trim_start(&rest[keyword.len()..])).unwrap_or(""));
            if !name.is_empty() {
                let found = Declared { kind: EXTENSION, attributes: kinds | MACRO, ..Declared::default() };
                declare(declared, name_key(name), found);
            }
            return;
        }
        if keyword == b"init"
            && let Some(key) = wrapper
        {
            if public && takes_wrapped_value(&rest[keyword.len()..]) {
                declare(declared, key, Declared { kind: EXTENSION, attributes: WRAPPED_INIT, ..Declared::default() });
            }
            if !asked {
                state.skip_body(line, rest, indent);
                return;
            }
        }
        let opens = line.last() == Some(&b'{');
        if keyword == b"extension" {
            let after = trim_start(&rest[keyword.len()..]);
            let target_end = after
                .iter()
                .enumerate()
                .position(|(at, &byte)| {
                    b" <{,\t".contains(&byte)
                        || byte == b':' && after.get(at + 1) != Some(&b':') && (at == 0 || after[at - 1] != b':')
                })
                .unwrap_or(after.len());
            if let Ok(target) = std::str::from_utf8(&after[..target_end]) {
                let target = match target.rsplit_once("::") {
                    Some((_, tail)) => tail,
                    None => match target.split_once('.') {
                        Some((head, tail)) if is_module(head.trim_matches('`'), exports) => tail,
                        _ => target,
                    },
                };
                let mut segments = target.split('.').map(|segment| segment.trim_matches('`'));
                let Some(first) = segments.next().filter(|first| !first.is_empty()) else { return };
                let key = segments.fold(name_key(first), nested_key);
                let conforms = conformed(&after[target_end..]);
                if !conforms.is_empty() {
                    declare(
                        declared,
                        key,
                        Declared {
                            objc,
                            bound: false,
                            initializers: None,
                            initializer_has_default: false,
                            module: 0,
                            kind: EXTENSION,
                            variant: 0,
                            parents: Vec::new(),
                            members: Vec::new(),
                            conforms,
                            attributes: 0,
                        },
                    );
                }
                if opens {
                    let simple = target.rsplit('.').next().unwrap_or(target);
                    state.scope.push(Scope { indent, key, protocol: 0, owner: name_key(simple), class: None });
                }
            }
            return;
        }
        let kind = match keyword {
            b"struct" | b"enum" => VALUE,
            b"class" | b"actor" => REFERENCE,
            _ => ALIAS,
        };
        if keyword == b"func" && asked {
            if public {
                let after = trim_start(&rest[keyword.len()..]);
                let after = &after[after.iter().position(|&byte| byte != b'`').unwrap_or(after.len())..];
                let end = after.iter().position(|&byte| !is_word(byte)).unwrap_or(after.len());
                if end > 0
                    && exports.wanted.has(&after[..end])
                    && params_have_arrow(&after[end..])
                    && let Ok(name) = std::str::from_utf8(&after[..end])
                    && let Ok(tail) = std::str::from_utf8(&after[end..])
                {
                    let wanted = exports.wanted;
                    let closures = &mut exports.closures;
                    let words = shape_words(tail);
                    let mut signature = String::new();
                    let found = parameter_facts(&words, &mut signature, |label, shape| {
                        if wanted.has_label(labeled_key(name, label)) {
                            closures.push(labeled_key(name, label) & !FLAGS | shape);
                        }
                    });
                    if found && wanted.has_forward(name_key(name)) {
                        exports.signatures.push((name_key(name) & !FLAGS, signature.into()));
                    }
                }
            }
            state.skip_body(line, rest, indent);
            return;
        }
        if keyword == b"init" && asked {
            if public
                && let Some(&Scope { owner, .. }) = state.scope.last()
                && exports.wanted.has_type(owner)
                && let Ok(tail) = std::str::from_utf8(&rest[keyword.len()..])
                && params_have_arrow(tail.trim_start_matches(['?', '!']).as_bytes())
            {
                let wanted = exports.wanted;
                let closures = &mut exports.closures;
                let words = shape_words(tail);
                let mut signature = String::new();
                let found = parameter_facts(&words, &mut signature, |label, shape| {
                    if wanted.has_label(labeled_from(owner, label)) {
                        closures.push(labeled_from(owner, label) & !FLAGS | shape);
                    }
                });
                if found && wanted.has_forward(owner) {
                    exports.signatures.push((owner & !FLAGS, signature.into()));
                }
            }
            state.skip_body(line, rest, indent);
            return;
        }
        if !public || (kind == ALIAS && !matches!(keyword, b"protocol" | b"typealias")) {
            state.skip_body(line, rest, indent);
            return;
        }
        if matches!(kind, VALUE | REFERENCE) {
            let after = trim_start(&rest[keyword.len()..]);
            let after = &after[after.iter().position(|&byte| byte != b'`').unwrap_or(after.len())..];
            let end = after.iter().position(|&byte| !is_word(byte)).unwrap_or(after.len());
            let Ok(name) = std::str::from_utf8(&after[..end]) else { return };
            let (name, _) = identifier(name);
            if name.is_empty() {
                return;
            }
            let key = state.scope.last().map_or_else(|| name_key(name), |scope| nested_key(scope.key, name));
            let tail = &after[end..];
            let tail = if tail.first() == Some(&b'<') {
                balanced(tail, b'<', b'>').map_or(&[][..], |at| &tail[at..])
            } else {
                tail
            };
            let class = (keyword == b"class").then_some(declared.len());
            declare(
                declared,
                key,
                Declared {
                    objc,
                    bound: false,
                    initializers: class.filter(|_| !missing_initializers).map(|_| 0),
                    initializer_has_default: false,
                    module: class.map_or(0, |_| exports.module),
                    kind,
                    variant: if matches!(keyword, b"enum" | b"actor") { BOUND } else { 0 },
                    parents: Vec::new(),
                    members: Vec::new(),
                    conforms: conformed(tail),
                    attributes: kinds,
                },
            );
            if opens {
                state.scope.push(Scope { indent, key, protocol: 0, owner: name_key(name), class });
                if kinds & WRAPPER != 0 {
                    state.wrappers.push(key);
                }
            }
            return;
        }
        let Ok(after) = std::str::from_utf8(&rest[keyword.len()..]) else { return };
        let (name, tail) = identifier(after.trim_start().trim_start_matches('`'));
        if name.is_empty() {
            return;
        }
        let tail = tail.trim_start_matches('`').trim_start();
        let (parents, bound) = if keyword == b"protocol" {
            let tail = if tail.starts_with('<') {
                balanced(tail.as_bytes(), b'<', b'>').map_or("", |end| &tail[end..])
            } else {
                tail
            };
            let bound = tail
                .strip_prefix("where ")
                .or_else(|| tail.split_once(" where ").map(|(_, constraints)| constraints))
                .is_some_and(requires_class);
            (tail.trim_start().strip_prefix(':').map_or_else(Vec::new, parents), bound)
        } else if !tail.starts_with('<') {
            let Some(target) = tail.strip_prefix('=') else { return };
            (parents(target), false)
        } else {
            return;
        };
        let kind = if keyword == b"protocol" { 0 } else { ALIAS };
        let key = match state.scope.last() {
            Some(scope) if keyword == b"typealias" => nested_key(scope.key, name),
            _ => name_key(name),
        };
        declare(
            declared,
            key,
            Declared {
                objc,
                bound,
                initializers: None,
                initializer_has_default: false,
                module: 0,
                kind,
                variant: 0,
                parents,
                members: Vec::new(),
                conforms: Vec::new(),
                attributes: kinds,
            },
        );
        if keyword == b"protocol" && opens && state.scope.is_empty() {
            state.scope.push(Scope { indent, key, protocol: key, owner: name_key(name), class: None });
        }
    }
}

fn member_of(mut rest: &[u8]) -> Option<u64> {
    loop {
        rest = trim_start(rest);
        let end = rest.iter().position(|&byte| !is_word(byte)).unwrap_or(rest.len());
        if rest.first() == Some(&b'@') {
            let after = &rest[1..];
            let end =
                after.iter().position(|&byte| !(is_word(byte) || byte == b'.' || byte == b':')).unwrap_or(after.len());
            let after = &after[end..];
            rest = if after.first() == Some(&b'(') {
                balanced(after, b'(', b')').map_or(&[][..], |end| &after[end..])
            } else {
                after
            };
            continue;
        }
        match &rest[..end] {
            b"mutating" | b"nonmutating" | b"static" | b"class" | b"nonisolated" | b"optional" | b"required"
            | b"public" | b"internal" | b"consuming" | b"borrowing" | b"convenience" | b"override" | b"final"
            | b"prefix" | b"postfix" | b"infix" => {
                rest = &rest[end..];
            }
            b"func" | b"var" | b"let" | b"associatedtype" => {
                let after = trim_start(&rest[end..]);
                let after = after.strip_prefix(b"`").unwrap_or(after);
                let operator = |byte: &u8| b"/=-+!*%<>&|^~?.".contains(byte);
                let len = match after.first() {
                    Some(first) if operator(first) => after.iter().position(|byte| !operator(byte)),
                    _ => after.iter().position(|&byte| !is_word(byte)),
                }
                .unwrap_or(after.len());
                let name = std::str::from_utf8(&after[..len]).ok().filter(|name| !name.is_empty())?;
                return Some(name_key(name));
            }
            b"init" => return Some(name_key("init")),
            b"subscript" => return Some(name_key("subscript")),
            _ => return None,
        }
    }
}

fn conformed(tail: &[u8]) -> Vec<u64> {
    let tail = trim_start(tail);
    match (tail.first(), tail.get(1)) {
        (Some(b':'), next) if next != Some(&b':') => {
            std::str::from_utf8(&tail[1..]).map_or_else(|_| Vec::new(), parents)
        }
        _ => Vec::new(),
    }
}

fn parents(clause: &str) -> Vec<u64> {
    let clause = clause.split(['{']).next().unwrap_or(clause);
    let clause =
        clause.as_bytes().windows(7).position(|window| window == b" where ").map_or(clause, |at| &clause[..at]);
    let mut depth = 0usize;
    let mut named = [0u64; 8];
    let mut count = 0;
    let mut more = Vec::new();
    let names = clause
        .split(move |c: char| {
            match c {
                '<' | '(' | '[' => depth += 1,
                '>' | ')' | ']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && matches!(c, ',' | '&')
        })
        .filter_map(|entry| {
            let entry = entry.trim();
            if entry.starts_with('~') {
                return None;
            }
            let entry = entry.strip_prefix("any ").unwrap_or(entry).trim_start();
            let entry = entry.split(['<', ' ', '\t']).next()?;
            let entry =
                entry.as_bytes().windows(2).rposition(|window| window == b"::").map_or(entry, |at| &entry[at + 2..]);
            let name = entry.rsplit('.').next()?.trim_matches('`');
            (!name.is_empty()).then(|| name_key(name))
        });
    for key in names {
        if count < named.len() {
            named[count] = key;
            count += 1;
        } else {
            more.push(key);
        }
    }
    if more.is_empty() {
        return named[..count].to_vec();
    }
    let mut found = Vec::with_capacity(count + more.len());
    found.extend_from_slice(&named[..count]);
    found.append(&mut more);
    found
}

fn build_member_index(parts: Vec<MemberScanned>, available: &KeyMap<Vec<Module>>) -> MemberIndex {
    let mut module_names: HashSet<String> = available
        .values()
        .flatten()
        .filter_map(|module| module.path.file_stem()?.to_str().map(str::to_string))
        .collect();
    module_names.extend(IMPLICIT.iter().map(|module| (*module).to_string()));
    let available_modules: KeySet = available.keys().copied().collect();
    let total_facts: usize = parts.iter().map(|part| part.facts.len()).sum();
    let mut entries = Vec::with_capacity(total_facts);
    let mut pool = TypePool::default();
    let mut modules = Vec::new();
    let mut module_ids: KeyMap<u16> = KeyMap::default();
    let mut intern_module = |key: u64| -> u16 {
        if let Some(&id) = module_ids.get(&key) {
            return id;
        }
        let id = u16::try_from(modules.len()).unwrap_or(u16::MAX);
        if usize::from(id) == modules.len() {
            modules.push(key);
            module_ids.insert(key, id);
        }
        id
    };
    let mut aliases = Vec::new();
    for part in parts {
        let mut remap = Vec::with_capacity(part.types.spans.len());
        for id in 0..part.types.spans.len() {
            remap.push(pool.intern(part.types.get(u32::try_from(id).unwrap_or(u32::MAX))));
        }
        for fact in part.facts {
            let module = intern_module(fact.module);
            let owner_module = intern_module(fact.owner_module);
            let ty = remap[fact.ty as usize];
            entries.push(MemberEntry {
                scope_key: fact.scope_key,
                member_key: fact.member_key,
                module,
                owner_module,
                ty,
            });
        }
        aliases.extend(part.aliases);
    }
    entries.sort_unstable();
    entries.dedup();
    entries.shrink_to_fit();
    pool.buf.shrink_to_fit();
    pool.spans.shrink_to_fit();
    modules.shrink_to_fit();
    aliases.shrink_to_fit();
    let mut aliases_by_module_key: HashMap<(u64, u64), usize> = HashMap::with_capacity(aliases.len());
    let mut aliases_by_name: HashMap<Box<str>, Option<usize>> = HashMap::with_capacity(aliases.len());
    for (index, alias) in aliases.iter().enumerate() {
        aliases_by_module_key.entry((alias.module, alias.key)).or_insert(index);
        match aliases_by_name.get_mut(alias.name.as_ref()) {
            Some(slot) => {
                if let Some(first) = *slot
                    && aliases[first].target != alias.target
                {
                    *slot = None;
                }
            }
            None => {
                aliases_by_name.insert(alias.name.clone(), Some(index));
            }
        }
    }
    MemberIndex {
        entries,
        type_buf: pool.buf,
        type_spans: pool.spans,
        modules,
        available_modules,
        module_names,
        aliases,
        aliases_by_module_key,
        aliases_by_name,
    }
}

#[cfg(test)]
fn resolve_member_type(
    written: &str,
    module: u64,
    aliases: &[MemberAlias],
    modules: &HashSet<String>,
    depth: usize,
) -> Option<String> {
    let written = written.trim();
    if depth < 16
        && let Some((alias_module, alias_name)) = alias_path(written, module, modules)
        && let Some(alias) = aliases
            .iter()
            .find(|alias| alias.module == alias_module && alias.key == qualified_key(alias_name))
            .or_else(|| {
                if alias_name.as_bytes().contains(&b'.') {
                    return None;
                }
                let mut matches = aliases.iter().filter(|alias| alias.name.as_ref() == alias_name);
                let first = matches.next()?;
                matches.all(|alias| alias.target == first.target).then_some(first)
            })
    {
        return resolve_member_type(&alias.target, alias.module, aliases, modules, depth + 1);
    }
    // Foundation exposes NSTimeInterval from its Objective-C headers as a Swift Double alias.
    if matches!(written, "Foundation::TimeInterval" | "Foundation.TimeInterval")
        || written == "TimeInterval" && module == fold(FNV_OFFSET, "Foundation")
    {
        return Some("Double".to_string());
    }
    normalize_type(written, modules)
}

fn alias_path<'a>(written: &'a str, module: u64, modules: &HashSet<String>) -> Option<(u64, &'a str)> {
    let written = written.trim();
    let (module, path) = written
        .split_once("::")
        .or_else(|| written.split_once('.'))
        .filter(|(head, _)| modules.contains(*head))
        .map_or((module, written), |(head, tail)| (fold(FNV_OFFSET, head), tail));
    path.split('.').all(|part| !part.is_empty() && part.bytes().all(is_word)).then_some((module, path))
}

fn normalize_type(written: &str, modules: &HashSet<String>) -> Option<String> {
    let mut result = String::with_capacity(written.len());
    let bytes = written.as_bytes();
    let mut at = 0;
    let mut whitespace = false;
    while at < bytes.len() {
        if bytes[at].is_ascii_whitespace() {
            whitespace = true;
            at += 1;
            continue;
        }
        if whitespace && is_word(bytes[at]) && result.as_bytes().last().is_some_and(|&byte| is_word(byte)) {
            result.push(' ');
        }
        whitespace = false;
        if is_word(bytes[at]) || bytes[at] == b'`' {
            let mut parts: Vec<&str> = Vec::new();
            let mut end = at;
            loop {
                if bytes.get(end) == Some(&b'`') {
                    let start = end + 1;
                    let close = position_of(&bytes[start..], *b"`")? + start;
                    parts.push(std::str::from_utf8(&bytes[start..close]).ok()?);
                    end = close + 1;
                } else {
                    let start = end;
                    while bytes.get(end).is_some_and(|&byte| is_word(byte)) {
                        end += 1;
                    }
                    parts.push(std::str::from_utf8(&bytes[start..end]).ok()?);
                }
                let separator = if bytes.get(end) == Some(&b'.') {
                    Some((end + 1, 1))
                } else if bytes.get(end..end + 2) == Some(b"::") {
                    Some((end + 2, 2))
                } else {
                    None
                };
                let Some((next, _)) = separator else { break };
                let mut first = next;
                if bytes.get(first) == Some(&b'`') {
                    first += 1;
                }
                if !bytes.get(first).is_some_and(|&byte| is_word(byte)) {
                    break;
                }
                end = next;
            }
            if parts.len() > 1 && modules.contains(parts[0]) {
                parts.remove(0);
            }
            for (index, part) in parts.iter().enumerate() {
                if index != 0 {
                    result.push('.');
                }
                result.push_str(part);
            }
            at = end;
            continue;
        }
        if bytes[at..].starts_with(b"::") {
            result.push('.');
            at += 2;
            continue;
        }
        result.push(char::from(bytes[at]));
        at += 1;
    }
    (!result.is_empty()).then_some(result)
}

#[cfg(test)]
pub(crate) fn member_facts(interfaces: &[(&str, &str)]) -> (Facts, PathBuf) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let directory = std::env::temp_dir().join(format!(
        "regula-sdk-members-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let sdk = directory.join("MacOSX.sdk");
    let family = Family::MacOs;
    for &(module, text) in interfaces {
        let path = if module == "Swift" {
            sdk.join("usr/lib/swift/Swift.swiftmodule")
        } else {
            sdk.join(format!("System/Library/Frameworks/{module}.framework/Modules/{module}.swiftmodule"))
        };
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(format!("{}.swiftinterface", triples(family)[0])), text).unwrap();
    }
    let chosen = Chosen { family, sdk };
    let available = modules(std::slice::from_ref(&chosen), 1);
    let facts = Facts::new(Lookup::of(1, Platforms::of(family)));
    assert!(facts.listing.set(Listing { chosen: vec![chosen], stems: vec![Vec::new()] }).is_ok());
    *facts.available.lock().unwrap() = Some(std::sync::Arc::new(available));
    facts.import(interfaces.iter().map(|(module, _)| fold(FNV_OFFSET, module)).collect());
    (facts, directory)
}

#[cfg(test)]
mod tests {
    #![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

    use super::*;
    use crate::module::closure_shape;

    fn member_requests(entries: &[(&str, &str)]) -> Vec<(Box<str>, Box<str>)> {
        entries.iter().map(|&(owner, member)| (owner.into(), member.into())).collect()
    }

    #[test]
    #[ignore = "a comparison tool: REGULA_REQ_FAMILY, REGULA_REQ_MODULES, REGULA_REQ_PAIRS and REGULA_REQ_OUT"]
    fn requirements_AskedFromTheCombinedFacts_AreWrittenToAFile() {
        let (Ok(family), Ok(modules), Some(pairs), Some(out)) = (
            std::env::var("REGULA_REQ_FAMILY"),
            std::env::var("REGULA_REQ_MODULES"),
            std::env::var_os("REGULA_REQ_PAIRS"),
            std::env::var_os("REGULA_REQ_OUT"),
        ) else {
            return;
        };
        let family = match family.as_str() {
            "ios" => Family::Ios,
            "tvos" => Family::TvOs,
            "watchos" => Family::WatchOs,
            "visionos" => Family::VisionOs,
            "catalyst" => Family::Catalyst,
            _ => Family::MacOs,
        };
        let facts = Facts::new(Lookup::of(4, Platforms::of(family)));
        facts.import(modules.split(',').map(|module| fold(FNV_OFFSET, module)).collect());
        let mut missing = Vec::new();
        for line in std::fs::read_to_string(pairs).unwrap().lines() {
            let Some((protocol, member)) = line.split_once(' ') else { continue };
            let key = name_key(protocol);
            let covered = if facts.declares(key) {
                facts.requires(key, name_key(member))
            } else {
                facts.requires(key, name_key(member))
                    || facts.objc().and_then(|objc| objc.get(key)).is_some_and(|entry| entry.declares(name_key(member)))
            };
            if !covered {
                missing.push(line.to_string());
            }
        }
        std::fs::write(out, missing.join("\n")).unwrap();
    }

    fn shape_of(text: &str) -> Option<u64> {
        closure_shape(&shape_words(text))
    }

    #[test]
    fn resolve_member_type_WithDoubleColonModuleQualifiers_ResolvesSimpleAndNestedAliases() {
        let aliases = [
            MemberAlias {
                module: name_key("CoreGraphics"),
                name: "CGFloat".into(),
                key: qualified_key("CGFloat"),
                target: "Swift.Double".into(),
            },
            MemberAlias {
                module: name_key("Kit"),
                name: "Inner".into(),
                key: qualified_key("Outer.Inner"),
                target: "Swift.Int".into(),
            },
        ];
        let modules = ["CoreGraphics", "Kit", "Swift"].map(str::to_string).into_iter().collect();

        for (written, expected) in [
            ("CoreGraphics::CGFloat", "Double"),
            ("CoreGraphics.CGFloat", "Double"),
            ("Kit::Outer.Inner", "Int"),
            ("Kit.Outer.Inner", "Int"),
        ] {
            let resolved = resolve_member_type(written, name_key("Consumer"), &aliases, &modules, 0);
            assert_eq!(resolved.as_deref(), Some(expected), "{written}");
        }
    }

    #[test]
    fn c_struct_WithNestedSwiftNames_FindsTheFullNameAndAllowsAVisibleModuleQualifier() {
        let root = std::env::temp_dir().join(format!("regula-sdk-nested-c-structs-{}", std::process::id()));
        let sdk = root.join("MacOSX.sdk");
        let framework = sdk.join("System/Library/Frameworks/Kit.framework");
        std::fs::create_dir_all(framework.join("Headers")).unwrap();
        std::fs::create_dir_all(framework.join("Modules")).unwrap();
        std::fs::write(
            framework.join("Modules/module.modulemap"),
            "framework module Kit { umbrella header \"Kit.h\" export * }",
        )
        .unwrap();
        std::fs::write(
            framework.join("Headers/Kit.h"),
            "#define NS_SWIFT_NAME(name) __attribute__((swift_name(#name)))\n\
             typedef struct { int value; } CGrid NS_SWIFT_NAME(Board.Grid);\n\
             typedef struct { int value; } CCell NS_SWIFT_NAME(Kit.Board.Cell);",
        )
        .unwrap();
        let family = Family::MacOs;
        let facts = Facts::new(Lookup::of(1, Platforms::of(family))).with_objc("");
        let listing = Listing { chosen: vec![Chosen { family, sdk }], stems: vec![vec!["Kit".to_string()]] };
        assert!(facts.listing.set(listing).is_ok());
        facts.import(vec![name_key("Kit")]);

        for path in ["Board.Grid", "Kit.Board.Grid", "Kit.Board.Cell"] {
            assert!(facts.c_struct(path, None), "{path}");
        }
        for path in ["Grid", "Other.Grid", "Other.Board.Grid", "Board.Cell"] {
            assert!(!facts.c_struct(path, None), "{path}");
        }
        assert!(!facts.c_struct("Kit.Board.Grid", Some(&[])));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn c_struct_WithATypedefOfAStructDefinedInAnotherHeader_FindsTheTypedef() {
        let root = std::env::temp_dir().join(format!("regula-sdk-split-c-structs-{}", std::process::id()));
        let sdk = root.join("MacOSX.sdk");
        let framework = sdk.join("System/Library/Frameworks/Kit.framework");
        std::fs::create_dir_all(framework.join("Headers")).unwrap();
        std::fs::create_dir_all(framework.join("Modules")).unwrap();
        std::fs::write(
            framework.join("Modules/module.modulemap"),
            "framework module Kit { umbrella header \"Kit.h\" export * }",
        )
        .unwrap();
        std::fs::write(framework.join("Headers/Kit.h"), "#include <Kit/Alias.h>\n#include <Kit/Defs.h>\n").unwrap();
        std::fs::write(framework.join("Headers/Alias.h"), "typedef struct Tag Alias;\ntypedef Base Chain;\n").unwrap();
        std::fs::write(
            framework.join("Headers/Defs.h"),
            "struct Tag { int value; };\ntypedef struct { int value; } Base;\n",
        )
        .unwrap();
        let family = Family::MacOs;
        let facts = Facts::new(Lookup::of(1, Platforms::of(family))).with_objc("");
        let listing = Listing { chosen: vec![Chosen { family, sdk }], stems: vec![vec!["Kit".to_string()]] };
        assert!(facts.listing.set(listing).is_ok());
        facts.import(vec![name_key("Kit")]);

        for path in ["Alias", "Chain", "Tag", "Base"] {
            assert!(facts.c_struct(path, None), "{path}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn member_type_OnDemand_ResolvesPropertiesMethodsExtensionsAndAliases() {
        let (facts, directory) = member_facts(&[
            ("Swift", "public struct Double {\n  public static var pi: Double { get }\n}\n"),
            (
                "Foundation",
                r#"public typealias TimeInterval = Swift.Double
public struct Date {
  public var timeIntervalSince1970: Foundation.TimeInterval { get }
  public func seconds() -> TimeInterval
  public func conflict(_ value: Int) -> Int
  public func conflict(_ value: String) -> String
  public func consistent(_ value: Int) -> Int
  public func consistent(_ value: String) -> Int
  public func implicitVoid(_ value: Int) -> Int
  public func implicitVoid(_ value: String)
}
extension Foundation::Date {
  public func timestamp() -> Swift::Double
}
extension Foundation.Date {
  public func dottedTimestamp() -> Foundation.TimeInterval
  public func dottedTimestampSimple() -> Foundation.TimeInterval
}
public struct Point {
  public var x: CoreGraphics.CGFloat { get }
}
public extension Point {
  var y: CoreGraphics.CGFloat { get }
}
public class Store {
  public static var shared: Foundation.URL { get }
  public class var classValue: Swift.String { get }
  public static func build() -> Swift.String
  public class func make() -> Swift.String
  public let name: Swift.String
}
public enum Mode {
  public static let current: Swift.String
}
public actor Hub {
  public var state: Swift.String { get }
}
public protocol Loading {
  var value: Foundation.TimeInterval { get }
  static func make() -> Foundation.TimeInterval
}
public struct URL {
  public var absoluteString: Swift.String { get }
}
"#,
            ),
            ("CoreGraphics", "public typealias CGFloat = Swift.Double\n"),
        ]);
        let requests = [
            ("Date", "timeIntervalSince1970"),
            ("Date", "seconds"),
            ("Date", "timestamp"),
            ("Foundation.Date", "dottedTimestamp"),
            ("Date", "dottedTimestampSimple"),
            ("Date", "conflict"),
            ("Date", "consistent"),
            ("Date", "implicitVoid"),
            ("Point", "x"),
            ("Point", "y"),
            ("Store", "shared"),
            ("Store", "classValue"),
            ("Store", "build"),
            ("Store", "make"),
            ("Store", "name"),
            ("Mode", "current"),
            ("Hub", "state"),
            ("Loading", "value"),
            ("Loading", "make"),
            ("Double", "pi"),
            ("URL", "absoluteString"),
        ];
        facts.want_member_types(member_requests(&requests));

        for (owner, member, expected) in [
            ("Date", "timeIntervalSince1970", Some("Double")),
            ("Date", "seconds", Some("Double")),
            ("Date", "timestamp", Some("Double")),
            ("Foundation.Date", "dottedTimestamp", Some("Double")),
            ("Date", "dottedTimestampSimple", Some("Double")),
            ("Date", "conflict", None),
            ("Date", "consistent", Some("Int")),
            ("Date", "implicitVoid", None),
            ("Point", "x", Some("Double")),
            ("Point", "y", Some("Double")),
            ("Store", "shared", Some("URL")),
            ("Store", "classValue", Some("String")),
            ("Store", "build", Some("String")),
            ("Store", "make", Some("String")),
            ("Store", "name", Some("String")),
            ("Mode", "current", Some("String")),
            ("Hub", "state", Some("String")),
            ("Loading", "value", Some("Double")),
            ("Loading", "make", Some("Double")),
            ("Double", "pi", Some("Double")),
            ("URL", "absoluteString", Some("String")),
        ] {
            assert_eq!(facts.member_type(owner, member).as_deref(), expected, "{owner}.{member}");
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn member_type_InTheInstalledMacosSdk_ResolvesFoundationAndSwiftMembers() {
        if find_sdk(Family::MacOs).is_none() {
            return;
        }
        let facts = Facts::new(Lookup::of(4, Platforms::of(Family::MacOs)));
        facts.import([fold(FNV_OFFSET, "Foundation"), fold(FNV_OFFSET, "Swift")].into());
        let requests =
            [("Date", "timeIntervalSince1970"), ("UUID", "uuidString"), ("URL", "absoluteString"), ("Double", "pi")];
        facts.want_member_types(member_requests(&requests));

        assert!(matches!(
            facts.member_type("Date", "timeIntervalSince1970").as_deref(),
            Some("Double" | "TimeInterval")
        ));
        assert_eq!(facts.member_type("UUID", "uuidString").as_deref(), Some("String"));
        assert_eq!(facts.member_type("URL", "absoluteString").as_deref(), Some("String"));
        assert_eq!(facts.member_type("Double", "pi").as_deref(), Some("Double"));
    }

    #[test]
    fn member_type_WithoutAQuery_DoesNotInitializeMemberParsing() {
        let (facts, directory) =
            member_facts(&[("Foundation", "public struct Date {\n  public var x: Int { get }\n}\n")]);
        assert!(facts.member_types.get().is_none());
        let _ = facts.keys();
        assert!(facts.member_types.get().is_none());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn member_type_FirstDirectQueryExtractsOnlyWhenNeeded() {
        let (facts, directory) = member_facts(&[(
            "Foundation",
            "public struct Widget {\n  public var identifier: Swift.String { get }\n}\n",
        )]);
        let _ = facts.keys();
        assert_eq!(facts.member_type("Widget", "identifier").as_deref(), Some("String"));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn closure_shape_OfTheLastParameter_TellsAVoidClosureFromAValueOne() {
        assert_eq!(shape_of("(perform action: (() -> Swift.Void)? = nil) -> some View"), Some(VOID_CLOSURE));
        assert_eq!(shape_of("(execute work: @escaping @convention(block) () -> Void)"), Some(VOID_CLOSURE));
        assert_eq!(shape_of("(_ first: Int, _ f: @Sendable (Int) async -> ())"), Some(VOID_CLOSURE));
        assert_eq!(shape_of("<Result>(_ body: () throws -> Result) rethrows -> Result"), Some(VALUE_CLOSURE));
        assert_eq!(shape_of("(_ value: Int) -> Int"), None);
        assert_eq!(shape_of("(_ pair: (Int, Int)) -> Void"), None);
    }

    #[test]
    fn resolve_WithAFunctionTakingAClosure_KeepsItsShape() {
        let keys = resolved_wanting(
            &[
                "extension View {\n  nonisolated public func onAppear(perform action: (() -> Swift.Void)? = nil) -> some View\n}\n\
                 public func withAnimation<Result>(_ body: () throws -> Result) rethrows -> Result\n\
                 public func plain(_ value: Int) -> Int\n\
                 public func unasked(_ body: () -> Void)\n",
            ],
            &["onAppear:perform", "plain:value"],
        );

        let shapes = |name: &str, label: &str| {
            keys.iter()
                .filter(|&&key| key & !FLAGS == labeled_key(name, label) & !FLAGS)
                .fold(0, |shapes, &key| shapes | key & (VOID_CLOSURE | VALUE_CLOSURE))
        };

        assert_eq!(shapes("onAppear", "perform"), VOID_CLOSURE);
        assert_eq!(shapes("plain", "value"), 0);
        assert_eq!(shapes("unasked", "body"), 0);
    }

    #[test]
    fn resolve_WithNothingAsked_ReadsNoFunction() {
        let keys = resolved(&[
            "extension View {\n  nonisolated public func onAppear(perform action: (() -> Void)?) -> some View\n}\n",
        ]);

        assert!(keys.iter().all(|&key| key & (VOID_CLOSURE | VALUE_CLOSURE) == 0));
    }

    #[test]
    fn oneDesignatedInitializer_InSwiftInterfaces_ReadsClassBodies() {
        let facts = Facts::known(&[]).with_swift(
            "Kit",
            "open class Base {\n  open init()\n  public convenience init(copy: Base)\n\
             \x20 public class Nested {\n    public init()\n    public init?(value: Swift::Int)\n  }\n}\n\
             extension Base {\n  convenience public init(name: Swift::String)\n}\n\
             open class More : Base {\n  public override init()\n  required public init?(value: Swift::Int)\n}\n\
             @_hasMissingDesignatedInitializers\n@available(macOS 15, *)\nopen class Hidden {\n  public init()\n}\n\
             open class Inherited : More {\n}\npublic struct Value {\n  public init()\n}\n",
        );

        assert!(facts.one_designated_initializer("Base"));
        assert!(facts.one_designated_initializer("Kit.Base"));
        for name in ["Base.Nested", "More", "Hidden", "Inherited", "Value", "Other.Base"] {
            assert!(!facts.one_designated_initializer(name), "{name}");
        }
    }

    #[test]
    fn resolve_WithAnInitializerOfAnAskedType_KeepsTheShapeByLabel() {
        let keys = resolved_wanting(
            &[
                "public struct Button<Label> : View {\n  public init(action: @escaping @MainActor () -> Swift::Void, label: () -> Label)\n}\n\
                 extension Button where Label == Text {\n  nonisolated public init(_ title: String, action: @escaping () -> Void)\n}\n\
                 public struct Other {\n  public init(action: () -> Void)\n}\n",
            ],
            &["Button:action", "Button:label"],
        );
        let shapes = |key: u64| {
            keys.iter()
                .filter(|&&entry| entry & !FLAGS == key & !FLAGS)
                .fold(0, |shapes, &entry| shapes | entry & (VOID_CLOSURE | VALUE_CLOSURE))
        };

        assert_eq!(shapes(labeled_key("Button", "action")), VOID_CLOSURE);
        assert_eq!(shapes(labeled_key("Button", "label")), VALUE_CLOSURE);
        assert_eq!(shapes(labeled_key("Other", "action")), 0);
    }

    #[test]
    fn resolve_WithAnAttributeBeforeTheLabel_ReadsTheLabelAfterIt() {
        let keys = resolved_wanting(
            &[
                "public struct Button<Label> : View {\n  public init(action: @escaping () -> Swift::Void, @SwiftUICore.ContentBuilder label: () -> Label)\n}\n",
            ],
            &["Button:label"],
        );
        let shapes = |key: u64| {
            keys.iter()
                .filter(|&&entry| entry & !FLAGS == key & !FLAGS)
                .fold(0, |shapes, &entry| shapes | entry & (VOID_CLOSURE | VALUE_CLOSURE))
        };

        assert_eq!(shapes(labeled_key("Button", "label")), VALUE_CLOSURE);
    }

    #[test]
    fn resolve_WithANestedType_ReadsTheInitializerByTheLastName() {
        let keys = resolved_wanting(
            &["public struct Outer {\n  public struct Inner {\n    public init(action: () -> Void)\n  }\n}\n\
                 extension Outer.Inner {\n  public init(other: () -> Int)\n}\n"],
            &["Inner:action", "Inner:other", "Outer:action"],
        );
        let shapes = |key: u64| {
            keys.iter()
                .filter(|&&entry| entry & !FLAGS == key & !FLAGS)
                .fold(0, |shapes, &entry| shapes | entry & (VOID_CLOSURE | VALUE_CLOSURE))
        };

        assert_eq!(shapes(labeled_key("Inner", "action")), VOID_CLOSURE);
        assert_eq!(shapes(labeled_key("Inner", "other")), VALUE_CLOSURE);
        assert_eq!(shapes(labeled_key("Outer", "action")), 0);
    }

    #[test]
    fn resolve_WithAModuleQualifiedExtension_KeepsItsNestedTypeAndInitializer() {
        let text = "public protocol Control {\n}\npublic struct Button {\n}\n\
                    extension SwiftUICore::Button: Control {\n  public struct Style {\n  }\n  public init(action: () -> Void)\n}\n";
        let keys = resolved_wanting(&[text], &["Button:action"]);

        assert!(keys.contains(&named("Button.Style", VALUE)));
        assert!(keys.contains(&entry(labeled_key("Button", "action"), VOID_CLOSURE)));
        assert!(keys.contains(&conformance(name_key("Button"), name_key("Control"))));
    }

    #[test]
    fn resolve_WithPublicModifiers_KeepsTheInitializerFunctionAndActor() {
        let text = "public class Store {\n  public required init(action: () -> Void)\n}\n\
                    public dynamic func load(completion: () -> Int)\npublic distributed actor Hub {\n}\n";
        let keys = resolved_wanting(&[text], &["Store:action", "load:completion"]);

        assert!(keys.contains(&entry(labeled_key("Store", "action"), VOID_CLOSURE)));
        assert!(keys.contains(&entry(labeled_key("load", "completion"), VALUE_CLOSURE)));
        assert!(resolved(&[text]).contains(&named("Hub", REFERENCE | BOUND)));
    }

    #[test]
    fn scan_WithAForwardedName_KeepsTheSignatureOfEveryInitializerAndFunction() {
        let wanted = Wanted::of(vec![Box::from("Button\u{1}"), Box::from("show\u{1}")]);
        let mut declared = Found::new();
        let mut extras = Extras { wanted: &wanted, ..Extras::default() };
        scan(
            "public struct Button<Label> : View {\n  public init(action: () -> Void, label: () -> Label)\n}\n\
             public func show(_ title: String, perform: () -> Int)\npublic func other(action: () -> Void)\n"
                .as_bytes(),
            &mut declared,
            &mut extras,
        );
        let mut found: Vec<(u64, String)> =
            extras.signatures.iter().map(|(key, signature)| (*key, signature.to_string())).collect();
        found.sort_unstable();
        let mut expected = vec![
            (name_key("Button") & !FLAGS, "action:V,label:C".to_string()),
            (name_key("show") & !FLAGS, "_:0,perform:C".to_string()),
        ];
        expected.sort_unstable();

        assert_eq!(found, expected);
    }

    fn resolved(texts: &[&str]) -> Vec<u64> {
        resolved_wanting(texts, &[])
    }

    fn resolved_wanting(texts: &[&str], names: &[&str]) -> Vec<u64> {
        let wanted = Wanted::of(names.iter().map(|&name| Box::from(name)).collect());
        let mut found = Found::new();
        let mut extras = Extras { wanted: &wanted, ..Extras::default() };
        for text in texts {
            scan(text.as_bytes(), &mut found, &mut extras);
        }
        let mut declared = Names::default();
        keep_found(&mut declared, &mut found);
        resolve(&declared, extras.closures).0
    }

    #[test]
    fn resolve_AttributeDeclarations_KeepTheirKinds() {
        let keys = resolved(&[
            "@frozen @propertyWrapper public struct State<Value> : SwiftUICore::DynamicProperty {\n  public init(wrappedValue value: Value)\n  public var wrappedValue: Value {\n    get\n  }\n}\n\
             @propertyWrapper\n@frozen public struct Binding<Value> {\n  public init(get: @escaping () -> Value, set: @escaping (Value) -> Swift::Void)\n  public var wrappedValue: Value {\n    get\n  }\n}\n\
             @globalActor public actor BackgroundActor {\n  public static let shared: BackgroundActor\n}\n\
             @attached(member, names: named(init), named(count)) public macro Memberwise() = #externalMacro(module: \"M\", type: \"T\")\n\
             @attached(member, names: named(_$registrar)) @attached(memberAttribute) public macro Observable() = #externalMacro(module: \"M\", type: \"O\")\n\
             @attached(peer) public macro Peer() = #externalMacro(module: \"M\", type: \"P\")\n\
             public struct Plain {\n  public init(wrappedValue: Swift::Int)\n}\n\
             @frozen @propertyWrapper public struct Focus<Value> {\n  @frozen @propertyWrapper public struct Binding {\n    public var wrappedValue: Value {\n      get\n    }\n  }\n  public init(wrappedValue: Value)\n}\n\
             @propertyWrapper public struct Hidden<Value> {\n  @usableFromInline\n  internal init(wrappedValue: Value)\n}\n",
        ]);
        let has = |name: &str, bit: u64| keys.binary_search(&attribute(name_key(name), bit)).is_ok();

        assert!(has("State", WRAPPER) && has("State", WRAPPED_INIT));
        assert!(has("Binding", WRAPPER) && !has("Binding", WRAPPED_INIT));
        assert!(has("BackgroundActor", GLOBAL_ACTOR) && !has("BackgroundActor", WRAPPER));
        assert!(has("Memberwise", MACRO) && has("Memberwise", MACRO_ADDS_INIT));
        assert!(
            has("Observable", MACRO) && has("Observable", MACRO_ADDS_ATTRIBUTES) && !has("Observable", MACRO_ADDS_INIT)
        );
        assert!(has("Peer", MACRO) && !has("Peer", MACRO_ADDS_INIT) && !has("Peer", MACRO_ADDS_ATTRIBUTES));
        assert!(!has("Plain", WRAPPER) && !has("Plain", WRAPPED_INIT));
        assert!(has("Focus", WRAPPED_INIT));
        assert!(has("Hidden", WRAPPER) && !has("Hidden", WRAPPED_INIT));
    }

    #[test]
    fn resolve_ConformancesThroughExtensionsAndRefinement_AreKeptForTheType() {
        let keys = resolved(&[
            "public protocol Sequence {\n}\npublic protocol Collection : Swift::Sequence {\n}\npublic protocol BidirectionalCollection : Swift::Collection {\n}\n\
             @frozen public struct Array<Element> : Swift::_DestructorSafeContainer {\n}\n\
             extension Swift::Array : Swift::BidirectionalCollection, Swift::MutableCollection {\n}\n\
             extension Swift::Array : Swift::Equatable where Element : Swift::Equatable {\n}\n\
             public struct Pair : Swift::Hashable {\n}\n",
        ]);
        let conforms =
            |name: &str, protocol: &str| keys.binary_search(&conformance(name_key(name), name_key(protocol))).is_ok();

        assert!(conforms("Array", "Collection"));
        assert!(conforms("Array", "Sequence"));
        assert!(conforms("Array", "MutableCollection"));
        assert!(conforms("Array", "Equatable"));
        assert!(conforms("BidirectionalCollection", "Collection"));
        assert!(conforms("Pair", "Hashable"));
        assert!(!conforms("Pair", "Collection"));
        assert!(keys.iter().any(|&key| key == entry(name_key("Array"), VALUE)));
    }

    fn bases(names: &[&str]) -> Vec<u64> {
        let mut keys: Vec<u64> = names.iter().map(|name| qualified_key(name) & !FLAGS).collect();
        keys.sort_unstable();
        keys
    }

    fn swift_protocols_in(texts: &[&str]) -> Vec<u64> {
        let mut keys: Vec<u64> = resolved(texts)
            .into_iter()
            .filter(|&key| key & (VALUE | REFERENCE | REQUIRES) == 0)
            .map(|key| key & !FLAGS)
            .collect();
        keys.sort_unstable();
        keys
    }

    fn kinds_in(text: &str, kind: u64) -> Vec<u64> {
        let mut keys: Vec<u64> = resolved(&[text])
            .into_iter()
            .filter(|&key| key & (VALUE | REFERENCE) == kind)
            .map(|key| key & !FLAGS)
            .collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn resolve_PublicTypes_AreRecordedByKind() {
        let text = "public struct Point {\n}\npublic enum Mode {\n}\n@frozen public struct Size {\n}\n\
                    public class Store {\n}\npublic final class Cache {\n}\nopen class Base {\n}\npublic actor Hub {\n}\n\
                    @objc public class Bridged {\n}\nstruct Hidden {\n}\nextension Point {\n  public struct Nested {\n  }\n}";
        assert_eq!(kinds_in(text, VALUE), bases(&["Mode", "Point", "Point.Nested", "Size"]));
        assert_eq!(kinds_in(text, REFERENCE), bases(&["Base", "Cache", "Hub", "Store"]));
    }

    #[test]
    fn typeKinds_WithSwiftDeclarations_TellsStructsEnumsClassesActorsAndProtocolsApart() {
        let text = "public struct Point {\n}\npublic enum Mode {\n}\npublic class Store {\n}\npublic actor Hub {\n}\n\
                    public protocol Loading {\n}\npublic typealias Renamed = Mode\npublic struct Twice {\n}\n\
                    public struct Outer {\n  public enum Inner {\n  }\n}\n";
        let other = "public enum Twice {\n}\n";
        let facts = Facts::known_types(&[], &[], &[], &[]);
        let facts = Facts { ready: std::sync::OnceLock::from(resolved(&[text, other])), ..facts };

        let kinds: Vec<u8> =
            ["Point", "Mode", "Store", "Hub", "Loading", "Renamed", "Outer.Inner", "Swift.Mode", "Twice"]
                .iter()
                .map(|path| facts.type_kinds(path))
                .collect();

        use crate::module::{ACTOR, CLASS, ENUM, PROTOCOL, STRUCT};
        assert_eq!(kinds, [STRUCT, ENUM, CLASS, ACTOR, PROTOCOL, ENUM, ENUM, ENUM, STRUCT | ENUM]);
    }

    #[test]
    fn resolve_NestedTypesAndAliases_AreRecordedUnderTheirPath() {
        let text = "public struct Outer {\n  public enum Mode {\n    public struct Deep {\n    }\n  }\n  public class Inner {\n  }\n}\n\
                    public struct Next {\n}\npublic typealias Renamed = Outer\npublic typealias Both = Outer & Next\n\
                    extension Outer.Mode {\n  public struct Tail {\n  }\n}\npublic class Other {\n  public struct Elsewhere {\n  }\n}";
        assert_eq!(
            kinds_in(text, VALUE),
            bases(&["Next", "Outer", "Outer.Mode", "Outer.Mode.Deep", "Outer.Mode.Tail", "Other.Elsewhere", "Renamed"])
        );
        assert_eq!(kinds_in(text, REFERENCE), bases(&["Other", "Outer.Inner"]));
    }

    #[test]
    fn resolve_TheBodyOfAnInlinableFunction_IsNotReadAndTheMembersAfterItAre() {
        let text = "public struct Outer {\n  @inlinable public func helper() {\n        public struct Hidden {\n        }\n    }\n  public struct Kept {\n  }\n}\n\
                    @inlinable public func free() {\n        public struct AlsoHidden {\n        }\n    }\n  public struct After {\n  }\n";
        assert_eq!(kinds_in(text, VALUE), bases(&["After", "Outer", "Outer.Kept"]));
    }

    fn requirements_in(text: &str) -> Vec<u64> {
        let mut keys: Vec<u64> = resolved(&[text]).into_iter().filter(|&key| key & FLAGS == REQUIRES).collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn requires_OnTheFirstQuery_LoadsTheProtocolRequirements() {
        let directory = std::env::temp_dir().join(format!("regula-sdk-requires-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        let family = Family::MacOs;
        let path = sdk.join("usr/lib/swift/Swift.swiftmodule");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join(format!("{}.swiftinterface", triples(family)[0])),
            "public protocol Loading {\n  func load()\n}\n",
        )
        .unwrap();
        let facts = Facts::new(Lookup::of(1, Platforms::of(family)));
        assert!(facts.listing.set(Listing { chosen: vec![Chosen { family, sdk }], stems: vec![Vec::new()] }).is_ok());
        *facts.available.lock().unwrap() =
            Some(std::sync::Arc::new(KeyMap::from_iter([(fold(FNV_OFFSET, "Swift"), vec![Module { family, path }])])));
        assert!(facts.ready.get().is_none());

        let required = facts.requires(name_key("Loading"), name_key("load"));
        let _ = std::fs::remove_dir_all(&directory);

        assert!(required);
        assert!(!facts.requires(name_key("Loading"), name_key("save")));
    }

    #[test]
    fn resolve_ProtocolRequirements_IncludeThoseOfTheRefinedProtocols() {
        let text = "public protocol Base {\n  var id: Int { get }\n  @available(macOS 10.15, *)\n  mutating func reset()\n}\n\
                    public protocol Top : Base {\n  static func make() -> Self\n  init(raw: Int)\n  subscript(at: Int) -> Int { get }\n  associatedtype Item\n  static func == (lhs: Self, rhs: Self) -> Bool\n  static prefix func ! (value: Self) -> Self\n}\n\
                    public protocol Empty {\n}";
        let mut expected: Vec<u64> = [("Base", "id"), ("Base", "reset")]
            .into_iter()
            .chain([
                ("Top", "id"),
                ("Top", "reset"),
                ("Top", "make"),
                ("Top", "init"),
                ("Top", "subscript"),
                ("Top", "Item"),
                ("Top", "=="),
                ("Top", "!"),
            ])
            .map(|(protocol, member)| requirement(name_key(protocol), name_key(member)))
            .collect();
        expected.sort_unstable();
        assert_eq!(requirements_in(text), expected);
    }

    #[test]
    fn resolve_ProtocolWithAnObjectiveCParent_KeepsItsRequirementsButIsNotDeclared() {
        let text = "public protocol Search : ObjectiveC::NSObjectProtocol {\n  associatedtype Id : Swift::Hashable = Swift::String\n  func run()\n}\n";
        let keys = resolved(&[text]);

        assert!(keys.contains(&requirement(name_key("Search"), name_key("Id"))));
        assert!(keys.contains(&requirement(name_key("Search"), name_key("run"))));
        assert!(!keys.iter().any(|&key| key & !FLAGS == name_key("Search") & !FLAGS && key & FLAGS != REQUIRES));
    }

    fn protocols(text: &str) -> Vec<u64> {
        swift_protocols_in(&[text])
    }

    fn class_bound_protocols(text: &str) -> Vec<u64> {
        let mut keys: Vec<u64> =
            resolved(&[text]).into_iter().filter(|&key| key & FLAGS == BOUND).map(|key| key & !FLAGS).collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn resolve_ProtocolsRequiringAClass_AreBound() {
        let text = "public protocol Plain : Swift::Sendable {\n}\n\
                    public protocol Direct : Swift::AnyObject {\n}\n\
                    public protocol Inherited : Direct, Swift::Sendable {\n}\n\
                    public protocol Constrained where Self : Swift::AnyObject {\n}\n\
                    public protocol Mixed<Element> : Plain where Self : AnyObject, Self.Element : Equatable {\n}\n\
                    public typealias Alias = Plain & Inherited";
        assert_eq!(class_bound_protocols(text), bases(&["Alias", "Constrained", "Direct", "Inherited", "Mixed"]));
    }

    #[test]
    fn swift_protocols_in_PublicProtocolsAndTheirRefinements_AreKnown() {
        let text = "public protocol Equatable {\n}\npublic protocol Hashable : Swift::Equatable {\n}\n\
                    public protocol BidirectionalCollection<Element> : Swift::Hashable where Self.Indices : Swift::Hashable {\n}\n\
                    @_marker public protocol Marker : ~Copyable, ~Escapable {\n}";
        assert_eq!(protocols(text), bases(&["BidirectionalCollection", "Equatable", "Hashable", "Marker"]));
    }

    #[test]
    fn swift_protocols_in_AnObjcProtocol_IsUnknown() {
        let text = "@objc public protocol Loader {\n}\n@available(macOS 12, *)\n@objc(PXDelegate) public protocol Delegate {\n}";
        assert!(protocols(text).is_empty());
    }

    #[test]
    fn swift_protocols_in_AnObjcOnTheLineAbove_IsUnknown() {
        assert!(protocols("@objc\npublic protocol Loader {\n}").is_empty());
    }

    #[test]
    fn swift_protocols_in_ARefinementOfAProtocolNotDeclared_IsUnknown() {
        let text = "public protocol Delegate : ObjectiveC::NSObjectProtocol {\n}\npublic protocol Sub : Delegate {\n}";
        assert!(protocols(text).is_empty());
    }

    #[test]
    fn swift_protocols_in_AnInternalProtocol_IsLeftOut() {
        assert!(protocols("internal protocol Hidden {\n}\nprotocol Plain {\n}").is_empty());
    }

    #[test]
    fn swift_protocols_in_AStringWithTheWordProtocolInAnAttribute_IsNotADeclaration() {
        let text = "@available(macOS, deprecated, message: \"Use the Document protocol (\\\"x\\\")\") public struct Old {\n}\n\
                    @available(*, message: \"public protocol Fake\") public protocol Real {\n}";
        assert_eq!(protocols(text), bases(&["Real"]));
    }

    #[test]
    fn swift_protocols_in_ATypealiasOfKnownProtocols_IsKnownUnderItsPath() {
        let text = "public protocol Decodable {\n}\npublic protocol Encodable {\n}\n\
                    public typealias Codable = Swift::Decodable & Swift::Encodable\npublic typealias Interval = Swift::Double\n\
                    public struct S {\n  public typealias Nested = Swift::Decodable\n}";
        assert_eq!(protocols(text), bases(&["Codable", "Decodable", "Encodable", "S.Nested"]));
    }

    #[test]
    fn swift_protocols_in_TheSameNameDeclaredAsObjcElsewhere_IsUnknown() {
        assert!(
            swift_protocols_in(&["public protocol Delegate {\n}", "@objc public protocol Delegate {\n}"]).is_empty()
        );
    }

    #[test]
    fn swift_protocols_in_ProtocolsThatRefineEachOther_AreKnown() {
        let text = "public protocol A : B {\n}\npublic protocol B : A, Swift::AnyObject, Swift::Sendable {\n}";
        assert_eq!(protocols(text), bases(&["A", "B"]));
    }

    #[test]
    fn extend_FromTheRootsAndTheirReexports_ReadsOnlyThoseInterfaces() {
        let directory = std::env::temp_dir().join(format!("regula-sdk-interfaces-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        for (module, text) in [
            ("usr/lib/swift/Swift.swiftmodule", ""),
            (
                "System/Library/Frameworks/SwiftUI.framework/Modules/SwiftUI.swiftmodule",
                "@_exported import struct Foundation.Date\nimport Combine\npublic protocol View {\n}\n",
            ),
            ("System/Library/Frameworks/Foundation.framework/Modules/Foundation.swiftmodule", ""),
            ("System/Library/Frameworks/Combine.framework/Modules/Combine.swiftmodule", ""),
            ("usr/lib/swift/Unrelated.swiftmodule", ""),
        ] {
            std::fs::create_dir_all(sdk.join(module)).unwrap();
            for triple in triples(Family::MacOs) {
                std::fs::write(sdk.join(module).join(format!("{triple}.swiftinterface")), text).unwrap();
            }
        }
        std::fs::create_dir_all(sdk.join("System/Library/Frameworks/AppKit.framework/Headers")).unwrap();
        let swift = [fold(FNV_OFFSET, "Swift")];
        let all = [fold(FNV_OFFSET, "Swift"), fold(FNV_OFFSET, "SwiftUI")];
        let available = modules(&[Chosen { family: Family::MacOs, sdk: sdk.clone() }], 1);

        let whole = walked(Lookup { jobs: 2, platforms: Platforms::default() }, &available, &[&all]);
        let staged = walked(Lookup { jobs: 1, platforms: Platforms::default() }, &available, &[&swift, &all]);

        let seen = |walk: &Walk, name: &str| walk.seen.contains(&(fold(FNV_OFFSET, name), Family::MacOs as u8));
        for walk in [&whole, &staged] {
            assert!(["Swift", "SwiftUI", "Foundation"].iter().all(|name| seen(walk, name)));
            assert!(!seen(walk, "Combine") && !seen(walk, "Unrelated"));
        }
        assert!(whole.declared.contains_key(&name_key("View")));
        assert!(staged.declared.contains_key(&name_key("View")));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn modules_WithTwoFamilies_KeepsBothPathsAndTheirFamilies() {
        let directory = std::env::temp_dir().join(format!("regula-sdk-families-{}", std::process::id()));
        let mac = directory.join("MacOSX.sdk");
        let phone = directory.join("iPhoneOS.sdk");
        for sdk in [&mac, &phone] {
            std::fs::create_dir_all(
                sdk.join("System/Library/Frameworks/SwiftUI.framework/Modules/SwiftUI.swiftmodule"),
            )
            .unwrap();
        }
        std::fs::create_dir_all(phone.join("System/Library/Frameworks/UIKit.framework/Modules/UIKit.swiftmodule"))
            .unwrap();

        let found =
            modules(&[Chosen { family: Family::MacOs, sdk: mac }, Chosen { family: Family::Ios, sdk: phone }], 2);
        let _ = std::fs::remove_dir_all(&directory);

        let families = |name: &str| {
            let mut families: Vec<Family> = found[&fold(FNV_OFFSET, name)].iter().map(|module| module.family).collect();
            families.sort_by_key(|family| *family as u8);
            families
        };
        assert_eq!(families("SwiftUI"), [Family::MacOs, Family::Ios]);
        assert_eq!(families("UIKit"), [Family::Ios]);
    }

    #[test]
    fn modules_AFrameworkInterfaceAndAStubInUsrLibSwift_ReadsTheFrameworkAndKeepsAnOverlayWithoutOne() {
        let directory = std::env::temp_dir().join(format!("regula-sdk-stub-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        for path in [
            "usr/lib/swift/Vision.swiftmodule",
            "System/Library/Frameworks/Vision.framework/Modules/Vision.swiftmodule",
            "usr/lib/swift/QuartzCore.swiftmodule",
            "System/Library/Frameworks/QuartzCore.framework/Headers",
        ] {
            std::fs::create_dir_all(sdk.join(path)).unwrap();
        }

        let found = modules(&[Chosen { family: Family::MacOs, sdk: sdk.clone() }], 1);
        let _ = std::fs::remove_dir_all(&directory);

        let path = |name: &str| found[&fold(FNV_OFFSET, name)][0].path.strip_prefix(&sdk).unwrap().to_path_buf();
        assert_eq!(path("Vision"), Path::new("System/Library/Frameworks/Vision.framework/Modules/Vision.swiftmodule"));
        assert_eq!(path("QuartzCore"), Path::new("usr/lib/swift/QuartzCore.swiftmodule"));
    }

    #[test]
    fn overlays_WithTheBystanderReached_AddsTheCrossImportOverlay() {
        let directory = std::env::temp_dir().join(format!("regula-sdk-overlay-{}", std::process::id()));
        let sdk = directory.join("MacOSX.sdk");
        let cross = sdk.join("System/Library/Frameworks/MapKit.framework/Modules/MapKit.swiftcrossimport");
        std::fs::create_dir_all(sdk.join("System/Library/Frameworks/MapKit.framework/Modules/MapKit.swiftmodule"))
            .unwrap();
        std::fs::create_dir_all(&cross).unwrap();
        std::fs::write(cross.join("SwiftUI.swiftoverlay"), "---\nversion: 1\nmodules:\n  - name: _MapKit_SwiftUI\n")
            .unwrap();

        let available = modules(&[Chosen { family: Family::MacOs, sdk }], 1);
        let mut walk = Walk::default();
        walk.seen.insert((fold(FNV_OFFSET, "MapKit"), Family::MacOs as u8));
        let alone = overlays(&mut walk, &available);
        walk.seen.insert((fold(FNV_OFFSET, "SwiftUI"), Family::MacOs as u8));
        let both = overlays(&mut walk, &available);
        let _ = std::fs::remove_dir_all(&directory);

        assert!(alone.is_empty());
        assert_eq!(both, [(fold(FNV_OFFSET, "_MapKit_SwiftUI"), Family::MacOs)]);
    }

    #[test]
    fn open_ProtocolsRefiningWhatTheInterfacesDoNotDeclare_KeepTheirParents() {
        let mut found = Found::new();
        let text = "public protocol Known {\n}\npublic protocol Hosting : UIKit::UISceneDelegate, Known {\n}\n\
                    @objc public protocol Bridged {\n}\n";
        scan(text.as_bytes(), &mut found, &mut Extras::default());
        let mut declared = Names::default();
        keep_found(&mut declared, &mut found);

        let found = open(&declared);

        assert!(!found.contains_key(&name_key("Known")));
        let mut parents = found[&name_key("Hosting")].parents.clone();
        parents.sort_unstable();
        let mut expected = vec![name_key("UISceneDelegate"), name_key("Known")];
        expected.sort_unstable();
        assert_eq!(parents, expected);
        assert!(!found[&name_key("Hosting")].objc);
        assert!(found[&name_key("Bridged")].objc);
    }

    #[test]
    fn resolve_RequirementsBehindModuleQualifiedAttributes_AreRecorded() {
        let text = "@preconcurrency @_Concurrency::MainActor public protocol View {\n  associatedtype Body\n  \
                    @SwiftUICore::ContentBuilder @_Concurrency::MainActor @preconcurrency var body: Self.Body { get }\n}\n";

        assert!(resolved(&[text]).contains(&requirement(name_key("View"), name_key("body"))));
    }

    #[test]
    fn resolve_DottedModuleQualifiedExtensionsAndWhereBounds_MatchDoubleColonInterfaces() {
        let (facts, directory) = member_facts(&[
            (
                "Swift",
                "public protocol Collection {}\n\
                 public protocol BidirectionalCollection : Swift.Collection {}\n\
                 public protocol RandomAccessCollection : Swift.BidirectionalCollection {}\n\
                 public protocol ClassOnly where Self : Swift.AnyObject {}\n\
                 public struct Array<Element> {}\n\
                 extension Swift.Array : Swift.RandomAccessCollection {}\n\
                 public struct String {\n  public struct UTF8View {}\n}\n\
                 extension Swift.String.UTF8View : Swift.BidirectionalCollection {}\n\
                 extension Swift.Array {\n  public struct Inner {}\n}\n",
            ),
            (
                "Foundation",
                "public struct Date {}\n\
                 extension Foundation.Date : Swift.Collection {}\n",
            ),
        ]);

        assert!(facts.conforms(name_key("Array"), name_key("Collection")));
        assert!(facts.conforms(qualified_key("String.UTF8View"), name_key("Collection")));
        assert!(facts.conforms(name_key("Date"), name_key("Collection")));
        assert!(facts.value_type("Array.Inner"));
        assert_eq!(facts.class_bound(name_key("ClassOnly")), Some(true));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn triples_OfEachFamily_NamesTheFamilysInterface() {
        for (family, os) in [
            (Family::MacOs, "macos"),
            (Family::Ios, "ios"),
            (Family::TvOs, "tvos"),
            (Family::WatchOs, "watchos"),
            (Family::VisionOs, "xros"),
            (Family::Catalyst, "ios-macabi"),
        ] {
            assert!(triples(family).iter().all(|triple| triple.ends_with(&format!("-apple-{os}"))));
        }
    }

    fn walked(lookup: Lookup, available: &KeyMap<Vec<Module>>, stages: &[&[u64]]) -> Walk {
        let mut walk = Walk::default();
        let chosen = [Chosen { family: Family::MacOs, sdk: PathBuf::new() }];
        for roots in stages {
            lookup.extend(&mut walk, available, roots, &chosen);
        }
        walk
    }
}
