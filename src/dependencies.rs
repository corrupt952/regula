use crate::config::Config;
use crate::module::{Declared, ScanNeeds};
use crate::project::{Layout, Package};
use crate::syntax::{LanguageMode, SourceFile};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{Scope, ScopedJoinHandle};

pub(crate) struct Roots {
    pub(crate) packages: Vec<(String, Vec<String>)>,
    pub(crate) xcode: Vec<PathBuf>,
}

fn directories(path: &Path) -> Vec<PathBuf> {
    let Ok(listing) = std::fs::read_dir(path) else { return Vec::new() };
    let mut found: Vec<PathBuf> = listing
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

fn derived_data_checkouts(project: &Path) -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) else { return Vec::new() };
    let Ok(project) = std::fs::canonicalize(project) else { return Vec::new() };
    let project = project.as_path();
    let Some(stem) = project.file_stem().and_then(|stem| stem.to_str()) else { return Vec::new() };
    let Some(parent) = project.parent() else { return Vec::new() };
    let derived = PathBuf::from(home).join("Library/Developer/Xcode/DerivedData");
    let prefix = format!("{stem}-");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for candidate in directories(&derived) {
        let named = candidate.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(&prefix));
        if !named {
            continue;
        }
        let Ok(plist) = std::fs::read_to_string(candidate.join("info.plist")) else { continue };
        let Some(workspace) = plist
            .split_once("<key>WorkspacePath</key>")
            .and_then(|(_, rest)| rest.split_once("<string>"))
            .and_then(|(_, rest)| rest.split_once("</string>"))
            .map(|(path, _)| PathBuf::from(xml_text(path)))
        else {
            continue;
        };
        let workspace = std::fs::canonicalize(&workspace).unwrap_or(workspace);
        if workspace.parent() != Some(parent) || workspace.file_stem().and_then(|name| name.to_str()) != Some(stem) {
            continue;
        }
        let modified =
            std::fs::metadata(&candidate).and_then(|metadata| metadata.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(time, _)| modified > *time) {
            best = Some((modified, candidate));
        }
    }
    best.map_or_else(Vec::new, |(_, candidate)| directories(&candidate.join("SourcePackages/checkouts")))
}

fn workspace_packages(beside: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for workspace in directories(beside) {
        if workspace.extension().is_none_or(|extension| extension != "xcworkspace") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(workspace.join("contents.xcworkspacedata")) else { continue };
        for piece in text.split("location").skip(1) {
            let Some((_, rest)) = piece.split_once('"') else { continue };
            let Some((location, _)) = rest.split_once('"') else { continue };
            let location = xml_text(location);
            let Some((kind, path)) = location.split_once(':') else { continue };
            let path = match kind {
                "group" | "container" => beside.join(path),
                "absolute" => PathBuf::from(path),
                _ => continue,
            };
            if path.join("Package.swift").is_file() {
                found.push(path);
            }
        }
    }
    found
}

fn xml_text(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        text.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';') else {
            text.push_str(tail);
            return text;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .map_or_else(
                    || entity.strip_prefix('#').and_then(|digits| digits.parse().ok()),
                    |hex| u32::from_str_radix(hex, 16).ok(),
                )
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                text.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                text.push('&');
                rest = &tail[1..];
            }
        }
    }
    text.push_str(rest);
    text
}

fn outside(root: &Path, path: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(path).ok()?;
    (!canonical.starts_with(root)).then_some(canonical)
}

fn workspace_directories(root: &Path) -> Vec<PathBuf> {
    workspace_packages(root).iter().filter_map(|path| outside(root, path)).collect()
}

fn package_root_directories(root: &Path, directory: &str, local: &[String]) -> Vec<PathBuf> {
    let base = root.join(directory);
    let mut found = directories(&base.join(".build/checkouts"));
    found.extend(local.iter().filter_map(|path| outside(root, &base.join(path))));
    found.extend(workspace_packages(&base).iter().filter_map(|path| outside(root, path)));
    found
}

fn xcode_directories(root: &Path, project: &Path) -> Vec<PathBuf> {
    let mut found = derived_data_checkouts(project);
    let Some(beside) = project.parent() else { return found };
    let manifest = crate::project::xcode_manifest(project);
    if let Ok(text) = std::fs::read_to_string(&manifest) {
        found.extend(
            crate::project::xcode_local_packages(&manifest, &text)
                .iter()
                .filter_map(|path| outside(root, &beside.join(path))),
        );
    }
    found.extend(workspace_packages(beside).iter().filter_map(|path| outside(root, path)));
    found
}

fn library_roots(package: &Path, read: Option<&Package>) -> Vec<PathBuf> {
    let folders = read.map(|read| read.library_folders("")).unwrap_or_default();
    let mut chosen: Vec<PathBuf> =
        folders.iter().map(|folder| package.join(folder)).filter(|path| path.is_dir()).collect();
    if chosen.is_empty() {
        chosen.push(package.join("Sources"));
    }
    let mut seen = HashSet::new();
    chosen.retain(|path| seen.insert(path.clone()));
    let nested: Vec<bool> =
        chosen.iter().map(|path| chosen.iter().any(|other| other != path && path.starts_with(other))).collect();
    let mut kept = nested.iter();
    chosen.retain(|_| kept.next().is_some_and(|nested| !nested));
    chosen
}

fn read_one(path: &Path, mode: LanguageMode, needs: ScanNeeds) -> Option<Declared> {
    crate::panic_probe::at("deps", "");
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    let name = path.to_string_lossy();
    let file = SourceFile::declarations_from(path, &name, text, mode);
    Some(Declared::scan_with(&file, false, needs).without_imports())
}

struct Modes {
    base: PathBuf,
    layout: Option<Layout>,
    fallback: LanguageMode,
}

impl Modes {
    fn of(package: &Path, read: Option<&Package>) -> Self {
        let Some(read) = read else {
            return Self { base: package.to_path_buf(), layout: None, fallback: LanguageMode::Unknown };
        };
        let versions = crate::project::read_version_manifests_in(package);
        let fallback = crate::config::package_language_mode_of(read, &versions);
        Self { base: package.to_path_buf(), layout: Some(Layout::of_packages("", read, &versions)), fallback }
    }

    fn mode_of(&self, path: &Path) -> LanguageMode {
        let relative = path.strip_prefix(&self.base).ok().map(|relative| relative.to_string_lossy());
        relative
            .and_then(|relative| self.layout.as_ref().and_then(|layout| layout.mode_of(&relative)))
            .unwrap_or(self.fallback)
    }
}

enum Item {
    Package(PathBuf, usize),
    Directory(PathBuf, usize, Arc<Modes>),
    File(PathBuf, usize, Arc<Modes>),
}

struct State {
    items: Vec<Item>,
    busy: usize,
    closed: bool,
}

#[derive(Default)]
struct Done {
    packages: Vec<(usize, Vec<String>, Vec<String>)>,
    files: Vec<(usize, String, Declared)>,
}

pub(crate) struct Reader<'a> {
    config: &'a Config,
    needs: ScanNeeds,
    state: Mutex<State>,
    wake: Condvar,
    failure: Mutex<Option<Box<dyn std::any::Any + Send>>>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(config: &'a Config, needs: ScanNeeds) -> Self {
        Self {
            config,
            needs,
            state: Mutex::new(State { items: Vec::new(), busy: 0, closed: false }),
            wake: Condvar::new(),
            failure: Mutex::new(None),
        }
    }

    fn push(&self, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        self.state.lock().unwrap_or_else(PoisonError::into_inner).items.extend(items);
        self.wake.notify_all();
    }

    fn close(&self) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
        self.wake.notify_all();
    }

    fn abandon(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.items.clear();
        state.closed = true;
        drop(state);
        self.wake.notify_all();
    }

    fn work(&self) -> Done {
        let mut done = Done::default();
        loop {
            let item = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                loop {
                    if let Some(item) = state.items.pop() {
                        state.busy += 1;
                        break Some(item);
                    }
                    if state.closed && state.busy == 0 {
                        break None;
                    }
                    state = self.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
                }
            };
            let Some(item) = item else {
                self.wake.notify_all();
                return done;
            };
            let mut more = Vec::new();
            let stepped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match item {
                Item::Package(package, slot) => {
                    let read = manifest(&package, self.config);
                    let mut names = read.as_ref().map(Package::exported).unwrap_or_default();
                    names.extend(package.file_name().map(|name| name.to_string_lossy().to_string()));
                    let uses = read.as_ref().map(Package::uses).unwrap_or_default();
                    let modes = Arc::new(Modes::of(&package, read.as_ref()));
                    more.extend(
                        library_roots(&package, read.as_ref())
                            .into_iter()
                            .map(|path| Item::Directory(path, slot, Arc::clone(&modes))),
                    );
                    done.packages.push((slot, names, uses));
                }
                Item::Directory(directory, slot, modes) => {
                    if let Ok(listing) = std::fs::read_dir(&directory) {
                        for entry in listing.flatten() {
                            let Ok(kind) = entry.file_type() else { continue };
                            let path = entry.path();
                            if kind.is_dir() {
                                if !entry.file_name().to_string_lossy().starts_with('.') {
                                    more.push(Item::Directory(path, slot, Arc::clone(&modes)));
                                }
                            } else if kind.is_file() && path.extension().is_some_and(|extension| extension == "swift") {
                                more.push(Item::File(path, slot, Arc::clone(&modes)));
                            }
                        }
                    }
                }
                Item::File(path, slot, modes) => {
                    if let Some(declared) = read_one(&path, modes.mode_of(&path), self.needs) {
                        done.files.push((slot, path.to_string_lossy().to_string(), declared));
                    }
                }
            }));
            if let Err(panic) = stepped {
                more.clear();
                self.failure.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(panic);
            }
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.busy -= 1;
            state.items.extend(more);
            drop(state);
            self.wake.notify_all();
        }
    }
}

pub(crate) struct Dependency {
    pub(crate) names: Vec<String>,
    pub(crate) uses: Vec<String>,
    pub(crate) entries: Vec<(String, Declared)>,
}

fn manifest(package: &Path, config: &Config) -> Option<Package> {
    let path = package.join("Package.swift");
    let text = std::fs::read_to_string(&path).ok()?;
    Some(Package::read(&SourceFile::read_from(&path, "Package.swift", text, config.language_mode)))
}

enum Waiting {
    Workspace,
    Package(String, Vec<String>),
    Xcode(PathBuf),
}

pub(crate) struct Reading<'scope, 'a> {
    reader: &'a Reader<'a>,
    jobs: usize,
    root: Option<Option<PathBuf>>,
    waiting: Vec<Waiting>,
    workspace: Vec<usize>,
    packages: HashMap<String, Vec<usize>>,
    projects: HashMap<PathBuf, Vec<usize>>,
    slots: HashMap<PathBuf, usize>,
    workers: Vec<ScopedJoinHandle<'scope, Done>>,
}

impl<'scope, 'a> Reading<'scope, 'a> {
    pub(crate) fn new(reader: &'a Reader<'a>, jobs: usize) -> Self {
        Self {
            reader,
            jobs,
            root: None,
            waiting: Vec::new(),
            workspace: Vec::new(),
            packages: HashMap::new(),
            projects: HashMap::new(),
            slots: HashMap::new(),
            workers: Vec::new(),
        }
    }

    pub(crate) fn enable(&mut self) {
        if self.root.is_none() {
            self.root = Some(std::fs::canonicalize(&self.reader.config.root).ok());
            self.waiting.push(Waiting::Workspace);
        }
    }

    pub(crate) fn package(&mut self, directory: &str, local: Vec<String>) {
        self.waiting.push(Waiting::Package(directory.to_string(), local));
    }

    pub(crate) fn xcode(&mut self, project: PathBuf) {
        self.waiting.push(Waiting::Xcode(project));
    }

    fn queue(&mut self) {
        let Some(root) = &self.root else { return };
        let waiting = std::mem::take(&mut self.waiting);
        let Some(root) = root else { return };
        let mut items = Vec::new();
        for arrived in waiting {
            let (paths, source) = match arrived {
                Waiting::Workspace => (workspace_directories(root), None),
                Waiting::Package(directory, local) => {
                    (package_root_directories(root, &directory, &local), Some(Ok(directory)))
                }
                Waiting::Xcode(project) => (xcode_directories(root, &project), Some(Err(project))),
            };
            let mut found = Vec::with_capacity(paths.len());
            for path in paths {
                let next = self.slots.len();
                match self.slots.entry(path) {
                    Entry::Occupied(known) => found.push(*known.get()),
                    Entry::Vacant(vacant) => {
                        items.push(Item::Package(vacant.key().clone(), next));
                        vacant.insert(next);
                        found.push(next);
                    }
                }
            }
            match source {
                None => self.workspace = found,
                Some(Ok(directory)) => {
                    self.packages.insert(directory, found);
                }
                Some(Err(project)) => {
                    self.projects.insert(project, found);
                }
            }
        }
        self.reader.push(items);
    }

    pub(crate) fn advance<'env>(&mut self, scope: &'scope Scope<'scope, 'env>)
    where
        'a: 'scope,
    {
        if self.waiting.is_empty() || self.root.is_none() {
            return;
        }
        self.queue();
        if self.jobs > 1 && self.workers.is_empty() && !self.slots.is_empty() {
            let reader = self.reader;
            self.workers = (0..self.jobs).map(|_| scope.spawn(move || reader.work())).collect();
        }
    }

    pub(crate) fn finish(mut self, roots: &Roots) -> Vec<Dependency> {
        if !matches!(self.root, Some(Some(_))) {
            return Vec::new();
        }
        for (directory, local) in &roots.packages {
            if !self.packages.contains_key(directory) {
                self.package(directory, local.clone());
            }
        }
        for project in &roots.xcode {
            if !self.projects.contains_key(project) {
                self.xcode(project.clone());
            }
        }
        self.queue();
        let mut order = self.workspace.clone();
        for (directory, _) in &roots.packages {
            order.extend_from_slice(self.packages.get(directory).map_or(&[], Vec::as_slice));
        }
        for project in &roots.xcode {
            order.extend_from_slice(self.projects.get(project).map_or(&[], Vec::as_slice));
        }
        let mut seen = vec![false; self.slots.len()];
        order.retain(|&slot| !std::mem::replace(&mut seen[slot], true));
        self.reader.close();
        let workers = std::mem::take(&mut self.workers);
        let mut parts = Vec::new();
        if workers.is_empty() && self.jobs > 1 && seen.len() > 1 {
            let reader = self.reader;
            std::thread::scope(|scope| {
                let late: Vec<_> = (0..self.jobs.min(seen.len())).map(|_| scope.spawn(move || reader.work())).collect();
                for worker in late {
                    match worker.join() {
                        Ok(part) => parts.push(part),
                        Err(panic) => std::panic::resume_unwind(panic),
                    }
                }
            });
        } else if workers.is_empty() {
            parts.push(self.reader.work());
        }
        for worker in workers {
            match worker.join() {
                Ok(part) => parts.push(part),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        if let Some(panic) = self.reader.failure.lock().unwrap_or_else(PoisonError::into_inner).take() {
            std::panic::resume_unwind(panic);
        }
        let mut meta: Vec<Option<(Vec<String>, Vec<String>)>> = (0..seen.len()).map(|_| None).collect();
        let mut files = Vec::new();
        for part in parts {
            for (slot, names, uses) in part.packages {
                meta[slot] = Some((names, uses));
            }
            files.extend(part.files);
        }
        files.sort_unstable_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let mut entries: Vec<Vec<(String, Declared)>> = (0..seen.len()).map(|_| Vec::new()).collect();
        for (slot, path, declared) in files {
            entries[slot].push((path, declared));
        }
        order
            .into_iter()
            .filter_map(|slot| {
                let (names, uses) = meta[slot].take()?;
                let entries = std::mem::take(&mut entries[slot]);
                (!entries.is_empty()).then_some(Dependency { names, uses, entries })
            })
            .collect()
    }
}

impl Drop for Reading<'_, '_> {
    fn drop(&mut self) {
        self.reader.abandon();
    }
}

pub(crate) fn read(config: &Config, needs: ScanNeeds, roots: &Roots) -> Vec<Dependency> {
    let reader = Reader::new(config, needs);
    let mut reading = Reading::new(&reader, 1);
    reading.enable();
    reading.finish(roots)
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn read_with(jobs: usize, root: &Path) -> Vec<(Vec<String>, Vec<String>)> {
        let config = Config::load(None, root).unwrap();
        let roots = Roots { packages: vec![(String::new(), Vec::new())], xcode: Vec::new() };
        let reader = Reader::new(&config, ScanNeeds::ALL);
        let mut reading = Reading::new(&reader, jobs);
        reading.enable();
        reading
            .finish(&roots)
            .into_iter()
            .map(|dependency| (dependency.names, dependency.entries.into_iter().map(|(path, _)| path).collect()))
            .collect()
    }

    #[test]
    fn finish_WithRootsFoundOnlyAtTheEnd_ReadsWithFourJobsWhatOneJobReads() {
        let root = std::env::temp_dir().join(format!("regula-late-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for name in ["A", "B", "C", "D", "E"] {
            let package = root.join(".build/checkouts").join(name);
            std::fs::create_dir_all(package.join("Sources/Core")).unwrap();
            let manifest = format!(
                "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"{name}\", targets: [.target(name: \"Core\")])\n"
            );
            std::fs::write(package.join("Package.swift"), manifest).unwrap();
            std::fs::write(package.join(format!("Sources/Core/{name}.swift")), format!("public struct {name} {{}}\n"))
                .unwrap();
        }
        std::fs::write(root.join("regula.toml"), "").unwrap();

        let serial = read_with(1, &root);
        let parallel = read_with(4, &root);
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(serial.len(), 5, "{serial:?}");
        assert_eq!(parallel, serial);
    }

    #[test]
    fn xmlText_WithEntities_DecodesThem() {
        assert_eq!(xml_text("R&amp;D/&lt;a&gt; &quot;b&quot; &apos;c&apos; &#233;&#xE9;"), "R&D/<a> \"b\" 'c' éé");
    }

    #[test]
    fn xmlText_WithAnUnknownOrUnclosedEntity_KeepsTheText() {
        assert_eq!(xml_text("a &bogus; b & c &amp"), "a &bogus; b & c &amp");
    }
}
