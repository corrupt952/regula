use super::*;

struct MetricsPrepared;

impl Prepared for MetricsPrepared {
    fn reads_index(&self) -> bool {
        false
    }

    fn asks_for_modules(&self, _index: &Index) -> bool {
        false
    }

    fn park(&self, _file: &mut SourceFile) {}
}

const METRIC_NORMS: &[&str] = &[
    "file-length",
    "type-body-length",
    "function-body-length",
    "cyclomatic-complexity",
    "cognitive-complexity",
    "block-nesting",
    "parameter-count",
];

const METRICS_EXPORT_OPTION: &str = "_regula_metrics_export";

fn metric_values(file: &SourceFile, norms: &[Configured]) -> Result<BTreeMap<(String, usize), usize>, String> {
    let mut values = BTreeMap::new();
    for id in METRIC_NORMS {
        let Some(configured) = norms.iter().find(|configured| configured.norm.id() == *id) else { continue };
        let mut options = configured.options.clone();
        options.values.insert(METRICS_EXPORT_OPTION.to_string(), toml::Value::Boolean(true));
        let mut reporter = Reporter::new(configured.norm.id(), configured.severity);
        configured.norm.check(file, &options, &mut reporter)?;
        for finding in reporter.findings {
            if let Some(measured) = finding.measured.iter().find(|measured| measured.key == "max") {
                values.insert((finding.norm, finding.start), measured.value);
            }
        }
    }
    Ok(values)
}

fn metric_offset(file: &SourceFile, decl: &Decl) -> usize {
    file.tokens[decl.name_token.unwrap_or(decl.keyword)].start()
}

fn metric_owner(file: &SourceFile, decl: &Decl) -> Option<String> {
    let mut names = Vec::new();
    let mut parent = decl.parent;
    while let Some(index) = parent {
        let owner = &file.decls[index];
        if (owner.kind.is_type() || owner.kind == DeclKind::Extension)
            && let Some(name) = &owner.name
        {
            names.push(name.as_str());
        }
        parent = owner.parent;
    }
    names.reverse();
    (!names.is_empty()).then(|| names.join("."))
}

fn metric_function_name(decl: &Decl) -> String {
    match decl.kind {
        DeclKind::Init => "init".to_string(),
        DeclKind::Deinit => "deinit".to_string(),
        DeclKind::Subscript => "subscript".to_string(),
        _ => decl.name.clone().unwrap_or_default(),
    }
}

fn metric_file(file: &SourceFile, norms: &[Configured]) -> Result<report::MetricFile, String> {
    let values = metric_values(file, norms)?;
    let value = |id: &str, offset: usize| values.get(&(id.to_string(), offset)).copied().unwrap_or(0);
    let mut types = Vec::new();
    let mut functions = Vec::new();
    for decl in &file.decls {
        let offset = metric_offset(file, decl);
        let line = file.position(offset).0;
        if decl.kind.is_type() {
            types.push((
                line,
                offset,
                report::MetricType {
                    name: decl.name.clone().unwrap_or_default(),
                    kind: decl.kind.keyword(),
                    line,
                    body_lines: value("type-body-length", offset),
                },
            ));
        }
        if matches!(decl.kind, DeclKind::Func | DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript) {
            functions.push((
                line,
                offset,
                report::MetricFunction {
                    name: metric_function_name(decl),
                    owner: metric_owner(file, decl),
                    line,
                    body_lines: value("function-body-length", offset),
                    cyclomatic_complexity: value("cyclomatic-complexity", offset),
                    cognitive_complexity: value("cognitive-complexity", offset),
                    max_nesting: value("block-nesting", offset),
                    parameter_count: value("parameter-count", offset),
                },
            ));
        }
    }
    types.sort_by_key(|(line, offset, _)| (*line, *offset));
    functions.sort_by_key(|(line, offset, _)| (*line, *offset));
    Ok(report::MetricFile {
        path: file.path.clone(),
        lines: value("file-length", 0),
        types: types.into_iter().map(|(_, _, ty)| ty).collect(),
        functions: functions.into_iter().map(|(_, _, function)| function).collect(),
    })
}

pub(super) fn metrics(config: &Config, norms: &[Configured], parsed: &Arguments) -> i32 {
    if let Some(path) = &parsed.stdin {
        let mut bytes = Vec::new();
        if let Err(error) = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes) {
            eprintln!("regula: standard input: {error}");
            return USAGE;
        }
        let text = match decode(bytes) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("regula: --stdin {}: {error}", path.display());
                return USAGE;
            }
        };
        let (location, relative) = match stdin_path(config, path) {
            Ok(found) => found,
            Err(error) => {
                eprintln!("regula: {error}");
                return USAGE;
            }
        };
        let selected = if let Some(notice) = left_out_notice(config, &relative, false) {
            eprintln!("{notice}");
            false
        } else {
            true
        };
        let only = Only::files(if selected { HashSet::from([relative.clone()]) } else { HashSet::new() });
        let produce = stdin_listing(config, selected, location, relative.clone());
        return collect_metrics(config, norms, parsed, produce, Some(&only), Some((relative, text)));
    }
    let only = match named(config, parsed) {
        Ok(only) => only,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    collect_metrics(config, norms, parsed, walked(config, only.as_ref()), only.as_ref(), None)
}

fn collect_metrics(
    config: &Config,
    norms: &[Configured],
    parsed: &Arguments,
    produce: Box<Produce<'_>>,
    only: Option<&Only>,
    stdin_source: Option<(String, String)>,
) -> i32 {
    let load = |path: &PathBuf, relative: &str, mode: LanguageMode| {
        let (text, on_disk) = match &stdin_source {
            Some((stdin_path, text)) if stdin_path == relative => (Ok(text.clone()), false),
            _ => (read_text(path).map_err(|error| (USAGE, format!("regula: {error}")))?, true),
        };
        match text {
            Ok(text) => Ok(Loaded::Parsed(parse_read(path, relative, text, mode, on_disk))),
            Err(error) => Ok(Loaded::Settled(Err(error))),
        }
    };
    let work = |norms: &[Configured], file: SourceFile, _prepared: Option<MetricsPrepared>, _scope: Scope<'_>| {
        Ok(metric_file(&file, norms))
    };
    let mut files = Vec::new();
    let mut failure = None;
    let listed = for_each_file(
        config,
        norms,
        parsed,
        produce,
        only,
        passes(load, |_, _, _| Some(MetricsPrepared), work),
        |relative, result| match result {
            Ok(Ok(file)) => {
                files.push(file);
                true
            }
            Ok(Err(error)) => {
                eprintln!("regula: {}: read with errors: {error}", report::one_line(relative));
                failure = Some(FAILED);
                false
            }
            Err((code, message)) => {
                eprintln!("{message}");
                failure = Some(code);
                false
            }
        },
    );
    if let Some(code) = failure {
        return code;
    }
    if let Err(error) = listed {
        eprintln!("regula: {error}");
        return USAGE;
    }
    files.sort_by(|left: &report::MetricFile, right| left.path.cmp(&right.path));
    let output =
        if parsed.format == Format::Json { report::metrics_json(&files) } else { report::metrics_text(&files) };
    print!("{output}");
    if !output.ends_with('\n') {
        println!();
    }
    CLEAN
}
