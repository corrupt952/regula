use super::*;
use crate::dependencies::Dependency;

#[derive(Default)]
pub(super) struct Projects {
    pub(super) manifests: Vec<engine::Manifest>,
    pub(super) headers: Vec<(PathBuf, String)>,
    pub(super) packages: Vec<engine::Nested>,
}

fn read_headers(headers: &[(PathBuf, String)], jobs: usize) -> Vec<(&str, Declared)> {
    fn read(headers: &[(PathBuf, String)]) -> Vec<(&str, Declared)> {
        let mut cleaned = Vec::new();
        let mut found = Vec::new();
        headers
            .iter()
            .filter_map(|(path, relative)| {
                let text = std::fs::read(path).ok()?;
                Some((relative.as_str(), Declared::of_header(&text, &mut cleaned, &mut found)?))
            })
            .collect()
    }

    if jobs == 1 || headers.len() < 2 {
        return read(headers);
    }
    std::thread::scope(|scope| {
        let mut chunks = headers.chunks(headers.len().div_ceil(jobs));
        let first = chunks.next().unwrap_or_default();
        let workers: Vec<_> = chunks.map(|chunk| scope.spawn(move || read(chunk))).collect();
        let mut declared = read(first);
        for worker in workers {
            declared.extend(worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        }
        declared
    })
}

fn add_xcode_projects(
    layout: &mut Layout,
    platforms: &mut crate::project::Platforms,
    seed: &Seed,
    manifests: &[engine::Manifest],
    needs_platforms: bool,
    needs_modules: bool,
) {
    for engine::Manifest { path, directory, text: preloaded } in manifests {
        let xcproj = path.extension().is_some_and(|extension| extension == "xcproj");
        let scan_platforms = needs_platforms && !xcproj && !directory.is_empty();
        let read_layout = needs_modules || (needs_platforms && xcproj);
        if !read_layout && !scan_platforms {
            continue;
        }
        let text: Option<Result<String, std::io::Error>> = match preloaded {
            Some(cached) => {
                if scan_platforms {
                    platforms.merge(crate::project::Platforms::of_xcode(cached));
                }
                None
            }
            None => {
                let text = scan_platforms.then(|| std::fs::read_to_string(path));
                if let Some(Ok(text)) = &text {
                    platforms.merge(crate::project::Platforms::of_xcode(text));
                }
                text
            }
        };
        if !read_layout {
            continue;
        }
        let read = seed.take_xcode(path).unwrap_or_else(|| match (preloaded.as_deref(), text) {
            (Some(cached), _) => {
                let mut read = Layout::default();
                read.add_xcode_at(directory, cached, Some(path))?;
                Ok(read)
            }
            (None, Some(text)) => {
                let mut read = Layout::default();
                read.add_xcode_at(directory, &text.map_err(|error| error.to_string())?, Some(path))?;
                Ok(read)
            }
            (None, None) => Layout::read_xcode(directory, path),
        });
        match read {
            Ok(read) => {
                if needs_platforms && xcproj {
                    platforms.merge(read.platforms());
                }
                if needs_modules {
                    layout.append(read);
                }
            }
            Err(error) if needs_modules => {
                eprintln!("regula: {}: {error}; its targets are not read as modules", path.display());
            }
            Err(_) => {}
        }
    }
}

pub(super) struct IndexProjects<'a> {
    pub(super) seed: &'a Seed,
    pub(super) seeded_package: bool,
    pub(super) projects: Projects,
    pub(super) jobs: usize,
}

pub(super) fn build_index(
    setup: IndexProjects<'_>,
    mut entries: Vec<(&str, Declared)>,
    sdk: Option<Arc<crate::sdk::Facts>>,
    read_dependencies: impl FnOnce(&crate::dependencies::Roots) -> Dependencies,
    asks_for_modules: impl FnOnce(&Index) -> bool,
) -> Index {
    crate::panic_probe::at("index", "");
    let IndexProjects { seed, seeded_package, projects, jobs } = setup;
    let mut layout = Layout::default();
    let mut platforms = crate::project::Platforms::default();
    let mut roots = crate::dependencies::Roots {
        packages: Vec::new(),
        xcode: projects.manifests.iter().filter_map(|manifest| manifest.path.parent().map(Path::to_path_buf)).collect(),
    };
    let mut added: Vec<String> = Vec::new();
    for (path, declared) in &mut entries {
        let path: &str = path;
        let seeded = if seeded_package && path == "Package.swift" { seed.take_package() } else { None };
        if let Some(package) = declared.package.take().map(|package| *package).or(seeded) {
            let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
            platforms.merge(package.platforms);
            roots.packages.push((directory.to_string(), package.local.clone()));
            layout.add_package(directory, package);
            added.push(directory.to_string());
        }
    }
    if seeded_package
        && !added.iter().any(String::is_empty)
        && let Some(package) = seed.take_package()
    {
        platforms.merge(package.platforms);
        roots.packages.push((String::new(), package.local.clone()));
        layout.add_package("", package);
    }
    for nested in projects.packages {
        if !added.iter().any(|directory| directory == nested.base()) {
            layout.append(nested.into_layout());
        }
    }
    let began = crate::stages::begin();
    let mut dependencies = read_dependencies(&roots);
    crate::stages::end(Stage::Dependencies, began);
    let began = crate::stages::begin();
    let mut headers = read_headers(&projects.headers, jobs);
    let mut index = Index::build(
        entries
            .iter_mut()
            .map(|(_, declared)| std::mem::take(declared))
            .chain(headers.iter_mut().map(|(_, declared)| std::mem::take(declared)))
            .chain(
                dependencies
                    .iter_mut()
                    .flat_map(|dependency| dependency.entries.iter_mut())
                    .map(|(_, declared)| std::mem::take(declared)),
            ),
    );
    let needs_modules = asks_for_modules(&index);
    crate::stages::end(Stage::Declarations, began);
    let began = crate::stages::begin();
    add_xcode_projects(&mut layout, &mut platforms, seed, &projects.manifests, sdk.is_some(), needs_modules);
    if let Some(sdk) = &sdk {
        sdk.platforms(platforms);
    }
    if needs_modules {
        let paths = entries.iter().map(|(path, _)| *path).chain(headers.iter().map(|(path, _)| *path));
        let (modules, mut assigned) = layout.assign_files(paths);
        for (at, package) in dependencies.iter().enumerate() {
            let module = u32::try_from(modules.len() + at).unwrap_or(u32::MAX);
            for _ in &package.entries {
                assigned.push([module]);
            }
        }
        index.see(modules.len() + dependencies.len(), visible_modules(&modules, &dependencies));
        let project_targets = modules.len();
        let dependency_names = dependencies.iter().enumerate().flat_map(|(at, dependency)| {
            dependency.names.iter().map(move |name| (project_targets + at, name.as_str()))
        });
        index.place_files_with_dependencies(modules, assigned, dependency_names);
    }
    crate::stages::end(Stage::Projects, began);
    let began = crate::stages::begin();
    index.read_sdk(sdk);
    crate::stages::end(Stage::Declarations, began);
    index
}

#[cfg(test)]
pub(super) fn run_index(
    seed: &Seed,
    seeded_package: bool,
    projects: Projects,
    entries: Vec<(&str, Declared)>,
    sdk: Option<Arc<crate::sdk::Facts>>,
    read_dependencies: impl FnOnce(&crate::dependencies::Roots) -> Dependencies,
    asks_for_modules: impl FnOnce(&Index) -> bool,
) -> (Index, Vec<u32>) {
    let files = entries.len();
    let setup = IndexProjects { seed, seeded_package, projects, jobs: 1 };
    let index = build_index(setup, entries, sdk, read_dependencies, asks_for_modules);
    let assigned = (0..files).map(|slot| index.targets_at(slot)[0]).collect();
    (index, assigned)
}

fn visible_modules(modules: &[crate::project::Target], dependencies: &[Dependency]) -> Vec<(usize, usize)> {
    let mut named: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    let mut name = |name: &String, module: usize| {
        named.entry(name.to_ascii_lowercase()).or_default().push(module);
    };
    for (module, target) in modules.iter().enumerate().skip(1) {
        std::iter::once(&target.name).chain(&target.exports).for_each(|text| name(text, module));
    }
    for (at, dependency) in dependencies.iter().enumerate() {
        dependency.names.iter().for_each(|text| name(text, modules.len() + at));
    }
    let mut seen = Vec::new();
    let mut add = |module, uses: &[String]| {
        for used in uses {
            let others = named.get(&used.to_ascii_lowercase()).into_iter().flatten();
            seen.extend(others.filter(|&&other| other != module).map(|&other| (module, other)));
        }
    };
    for (module, target) in modules.iter().enumerate().skip(1) {
        add(module, &target.uses);
    }
    for (at, dependency) in dependencies.iter().enumerate() {
        add(modules.len() + at, &dependency.uses);
    }
    seen
}

pub(crate) struct LspWorkspace {
    pub(crate) config: Config,
    pub(crate) norms: Vec<Configured>,
    pub(crate) index: Index,
    pub(crate) sdk: Option<Arc<crate::sdk::Facts>>,
    pub(crate) slots: HashMap<String, usize>,
    pub(crate) modes: HashMap<String, LanguageMode>,
    pub(crate) variants: engine::Variants,
}

pub(super) fn scan_needs(norms: &[Configured]) -> crate::module::ScanNeeds {
    norms
        .iter()
        .filter(|configured| configured.enabled || (configured.overridden_on && configured.forced != Some(false)))
        .fold(crate::module::ScanNeeds::NONE, |acc, configured| acc.with(configured.norm.scan_needs()))
}

pub(crate) fn build_lsp_workspace(
    root: &Path,
    config_path: Option<&Path>,
    sdk_cache: Option<Arc<crate::sdk::Facts>>,
) -> Result<LspWorkspace, String> {
    let mut config = Config::load_skipping(config_path, root, None)?;
    let norms = engine::norms(&mut config)?;
    let available = std::thread::available_parallelism().map_or(1, |count| count.get());
    let sdk = sdk_cache
        .unwrap_or_else(|| Arc::new(crate::sdk::Facts::new(crate::sdk::Lookup::of(available, config.seed.platforms))));
    let mut files = Vec::new();
    let projects = walked(&config, None)(&mut |path, relative, mode, handed| {
        files.push((path, relative, mode, handed));
    })?;
    let seeded_package = config.seed.has_package;
    let needs = scan_needs(&norms);
    let mut entries: Vec<(String, Declared)> = Vec::with_capacity(files.len());
    let mut slots = HashMap::with_capacity(files.len());
    let mut modes = HashMap::with_capacity(files.len());
    for (slot, (path, relative, mode, handed)) in files.into_iter().enumerate() {
        let declared = if let Some(mut file) = handed
            .map(|boxed| *boxed)
            .or_else(|| std::fs::read_to_string(&path).ok().map(|text| SourceFile::parse_in(&relative, text, mode)))
        {
            file.location = Some(path);
            file.text_on_disk = true;
            Declared::scan_with(&file, !(seeded_package && relative == "Package.swift"), needs)
        } else {
            Declared::default()
        };
        slots.insert(relative.clone(), slot);
        modes.insert(relative.clone(), mode);
        entries.push((relative, declared));
    }
    let borrowed: Vec<(&str, Declared)> =
        entries.iter_mut().map(|(rel, d)| (rel.as_str(), std::mem::take(d))).collect();
    let setup = IndexProjects { seed: &config.seed, seeded_package, projects, jobs: available };
    let index = build_index(
        setup,
        borrowed,
        Some(Arc::clone(&sdk)),
        |roots| dependency_sources(&config, true, needs, roots),
        |_| true,
    );
    Ok(LspWorkspace { config, norms, index, sdk: Some(sdk), slots, modes, variants: engine::Variants::default() })
}

pub(super) type Dependencies = Vec<Dependency>;

pub(super) fn dependency_sources(
    config: &Config,
    wanted: bool,
    needs: crate::module::ScanNeeds,
    roots: &crate::dependencies::Roots,
) -> Dependencies {
    if wanted { crate::dependencies::read(config, needs, roots) } else { Vec::new() }
}
