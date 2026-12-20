use crate::config::{Config, FILE_NAME};
use crate::engine::{self, Configured};
use crate::module::{Declared, Index, UNPLACED};
use crate::norm::{Autocorrect, Group, Kind, Profile, Reporter, Severity};
use crate::project::{Layout, Seed};
use crate::report;
use crate::stages::Stage;
use crate::syntax::{Decl, DeclKind, LanguageMode, MAX_SOURCE_BYTES, SourceFile, source_size_error};
use crate::todo;
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

mod fix;
mod metrics;
mod workspace;
use fix::{fix, write_atomically};
use metrics::metrics;
#[cfg(test)]
use workspace::run_index;
use workspace::{IndexProjects, Projects, build_index, dependency_sources};
pub(crate) use workspace::{LspWorkspace, build_lsp_workspace};

pub(crate) const CLEAN: i32 = 0;
pub(crate) const FINDINGS: i32 = 1;
pub(crate) const USAGE: i32 = 2;
pub(crate) const FAILED: i32 = 3;

const SUMMARY: &str = "regula: checks Swift code against norms, and fixes what it can";

const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "check",
        "regula check [OPTIONS] [--format text|json|xcode|github|sarif|offenses] [--fail-level warning|error]
             [--max-per-norm N] [--changed[=REV]] [--show-suppressed] [--show-url] [--show-description] [--show-fix]
             [--report-unused-todo] [--timings[=N|all]] [--stdin PATH | PATH...]",
        "reports findings; exits 1 when one reaches the fail level (error by default);
        --max-per-norm N reports at most N findings of each norm and says on stderr how many it held back;
        --changed checks only the files that differ from REV (HEAD by default) in git, untracked ones too;
        --show-suppressed also reports the findings a suppression comment covers, marked with its reason,
        without counting them; --show-url adds the norm's documentation link to each line, and
        --show-description its description under it; --show-fix shows the rewritten code and fix safety
        in text output; --stdin PATH checks the source on standard input as the file PATH;
        --report-unused-todo lists the regula.todo.toml entries no finding needs and exits 1 if any",
    ),
    (
        "fix",
        "regula fix   [OPTIONS] [--unsafe] [--diff] [--fail-level warning|error] [--max-per-norm N] [--changed[=REV]]
             [--show-suppressed] [--timings[=N|all]] [--stdin PATH | PATH...]",
        "applies safe fixes (and unsafe ones with --unsafe) until the files stop changing,
        then reports the findings left and, without --unsafe, how many of them an unsafe fix would
        correct; --diff writes nothing and prints a unified diff of what it
        would change instead, exiting 1 when there is one; --show-suppressed also lists the findings a
        suppression comment covers among those left, marked, without counting them; --stdin PATH fixes the source on standard
        input as the file PATH and prints the fixed source on standard output (with --diff, the diff),
        sending the findings left and the summary to standard error; a file it cannot read is printed unchanged",
    ),
    (
        "todo",
        "regula todo  [OPTIONS] [--exclude-limit N | --no-exclude-limit] [--exclude-only]",
        "writes regula.todo.toml next to the configuration, excluding each file with findings
        from its norm (or turning the norm off past --exclude-limit, 15 by default), and adds
        it to the configuration's inherit list; regenerating replaces it; a metrics norm gets
        its max raised to the largest value found instead, unless --exclude-only",
    ),
    (
        "norms",
        "regula norms [OPTIONS] [NORM...]",
        "lists every norm: where it is written, whether it applies, its severity and fix;
        with NORM, shows that norm's description, settings, options and examples",
    ),
    (
        "explain",
        "regula explain [OPTIONS] [--format text|json] NORM...",
        "explains each NORM, as regula norms NORM does: what it looks for, its group, whether and how
        regula fixes it, the settings that apply with the file each value comes from, and good, bad
        and fixed code; --format json prints one JSON array of the norms with their defaults, option
        types, known problems, examples and docs link; an unknown NORM exits 2 and names the nearest norm",
    ),
    (
        "metrics",
        "regula metrics [OPTIONS] [--format text|json] [--jobs N] [--config FILE] [--stdin PATH | PATH...]",
        "writes every file, type and function size and complexity metric, regardless of norm thresholds;
        --format json prints one object with files and a summary; PATH defaults to the configured root",
    ),
    (
        "test",
        "regula test  [--config FILE] [NORM...] [--only NORM,...] [--except NORM,...]",
        "runs each norm's examples with the norm's default options, and each style's examples
        with that style's options, whatever the config, --only and --except set; the norms
        named as arguments and in --only are the ones run (all of them when none is named),
        without those in --except: valid ones report nothing, invalid
        ones report, fixed ones turn into the expected text and stay there; an invalid example with
        `^^^ message` lines under its code reports exactly those findings, at those columns",
    ),
    (
        "dump",
        "regula dump  FILE",
        "prints the file table a Lua norm's check receives for FILE: its path, roots, and every
        token and declaration, with each declaration's params, in the fields a norm can read",
    ),
    (
        "types",
        "regula types",
        "prints the Lua type definitions of the API a norm is written against (regula.norm, the file
        table, tokens and declarations), for a Lua language server to read as a library",
    ),
    (
        "agents",
        "regula agents",
        "prints a Linting section to paste into AGENTS.md or CLAUDE.md, telling a coding agent how to
        check and fix what it changed, how to read a finding with explain, and to leave the
        configuration alone; it writes no file",
    ),
    (
        "docs",
        "regula docs --out DIR",
        "writes DIR/index.html, one page with the commands, the settings, the Lua API, the output
        formats and a section #norm-ID for every norm, which is where the link beside a finding
        points; DIR is created when it does not exist",
    ),
    (
        "hook",
        "regula hook git pre-commit [OPTIONS] [--fail-level warning|error] [--show-suppressed]",
        "a git pre-commit step: checks the staged content of the Swift files the commit adds or
        changes, with the regula.toml found from the repository's root; exits 0 to pass, 1 when a
        finding reaches the fail level, 2 when the check could not run",
    ),
    (
        "lsp",
        "regula lsp [--config FILE]",
        "runs a Language Server Protocol (LSP 3.17) server over standard input and output,
        keeping the workspace index and SDK facts in memory for low-latency push/pull diagnostics
        and safe quickfix / source.fixAll code actions",
    ),
];

const OPTIONS: &str = "\
OPTIONS:
  --config FILE        read FILE instead of the nearest regula.toml
  --only NORM,...      run only these norms, whatever the configuration enables
  --except NORM,...    leave these norms out
  --enable-pending     turn pending norms on (pending_norms = \"enable\")
  --disable-pending    keep pending norms off without naming them (pending_norms = \"disable\")
  --jobs N, -j N       check, fix, todo, hook and metrics use N threads (default: every core); with 1 the files are
                       checked one at a time and only the read of the SDK's interfaces runs beside them;
                       the output is the same, in the same order, whatever N is
  --timings[=N|all]    check and fix print, on standard error, the time of each stage (config, norm setup,
                       projects, walk, read, parse, dependencies, declarations, the SDK's Swift, Objective-C
                       and C, norms, output, the whole run) as wall clock from the start of the run and
                       summed over every thread, then
                       the N norms (10 by default) that took the longest, with the time summed over every
                       thread, its share of all norms' time and the findings each reported, suppressed
                       ones and every fix pass included
  --help, -h           print the usage of the command";

const NOTES: &str = "\
A norm is one convention. Built-in norms ship in the binary; Lua norms are a project's own.
A pending norm was added since the last release; it stays off, and each run names it, until
the configuration decides on it.
PATH defaults to the directory regula.toml names as its root (or the current one); after `--` every
argument is a PATH, even one that starts with `-`.
--format xcode prints Xcode's diagnostic lines; github prints GitHub Actions annotations;
sarif prints one SARIF 2.1.0 log for GitHub code scanning;
offenses (or summary) prints only the count of findings per norm, most first.
--strict is --fail-level warning.
Suppress a finding with `// regula:disable-next-line NORM`, `// regula:disable-line NORM`,
`// regula:disable-file NORM`, or `// regula:disable NORM` ... `// regula:enable NORM`
around a range of lines (NORM may be a comma-separated list, or `all`; ` -- ` starts a reason).
`regula:todo`, `todo-line` and `todo-next-line` are the same, for breaches to come back to.
A configuration inherits other files with `inherit = [\"regula.todo.toml\", ...]`.
`regula --version` (or `regula version`) prints the version.
Exit status: 0 clean, 1 findings or a file not read, parsed or written, 2 usage or configuration, 3 a norm failed.";

fn help() -> String {
    let mut text = format!("{SUMMARY}\n\nUsage:\n");
    for (_, usage, _) in COMMANDS {
        let _ = writeln!(text, "  {usage}");
    }
    let _ = write!(text, "\n{OPTIONS}\n\n");
    for (name, _, description) in COMMANDS {
        let label = if *name == "hook" { "hook git pre-commit\n       ".to_string() } else { format!("{name:<7}") };
        let _ = writeln!(text, "{label} {description}");
    }
    let _ = writeln!(text, "\n{NOTES}");
    text
}

fn command_help(name: &str) -> Option<String> {
    let (_, usage, description) = COMMANDS.iter().find(|(command, _, _)| *command == name)?;
    let description = description.replace("\n        ", "\n");
    Some(format!("Usage: {usage}\n\n{description}\n\n{OPTIONS}\n"))
}

fn asks_for_help(arguments: &[String]) -> bool {
    arguments
        .iter()
        .take_while(|argument| *argument != "--")
        .any(|argument| matches!(argument.as_str(), "--help" | "-h"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Text,
    Json,
    Xcode,
    Github,
    Sarif,
    Offenses,
}

struct Arguments {
    command: String,
    config: Option<PathBuf>,
    format: Format,
    fail_level: Severity,
    fail_level_option: Option<&'static str>,
    unsafe_fixes: bool,
    only: Vec<String>,
    except: Vec<String>,
    pending: Option<bool>,
    exclude_limit: Option<usize>,
    exclude_limit_option: Option<String>,
    jobs: Option<usize>,
    diff: bool,
    max_per_norm: Option<usize>,
    changed: Option<String>,
    show_suppressed: bool,
    show_url: bool,
    show_description: bool,
    show_fix: bool,
    out: Option<PathBuf>,
    stdin: Option<PathBuf>,
    report_unused_todo: bool,
    exclude_only: bool,
    timings: Option<Timings>,
    warnings: Vec<String>,
    rest: Vec<String>,
}

const TIMINGS_SHOWN: usize = 10;

struct Timings {
    shown: Option<usize>,
    totals: std::sync::Mutex<BTreeMap<&'static str, (std::time::Duration, usize)>>,
}

impl Timings {
    fn parse(value: Option<&str>) -> Result<Self, String> {
        let shown = match value {
            None => Some(TIMINGS_SHOWN),
            Some("all") => None,
            Some(count) => Some(
                count
                    .parse::<usize>()
                    .ok()
                    .filter(|count| *count > 0)
                    .ok_or("--timings= takes a number of norms, 1 or more, or all")?,
            ),
        };
        Ok(Self { shown, totals: std::sync::Mutex::new(BTreeMap::new()) })
    }

    fn measure(norms: &mut [Configured]) {
        for configured in norms {
            configured.spent = Some(std::rc::Rc::default());
        }
    }

    fn record(&self, norms: &[Configured]) {
        let Ok(mut totals) = self.totals.lock() else { return };
        for configured in norms {
            let Some(spent) = &configured.spent else { continue };
            let (time, findings) = (spent.time.take(), spent.findings.take());
            if !configured.enabled && !configured.overridden_on && time.is_zero() && findings == 0 {
                continue;
            }
            let total = totals.entry(configured.norm.id()).or_default();
            total.0 += time;
            total.1 += findings;
        }
    }

    fn table(&self) -> String {
        let Ok(totals) = self.totals.lock() else { return String::new() };
        let mut ordered: Vec<(&&str, &(std::time::Duration, usize))> = totals.iter().collect();
        ordered.sort_by(|(a_id, (a, _)), (b_id, (b, _))| b.cmp(a).then(a_id.cmp(b_id)));
        let total: std::time::Duration = totals.values().map(|(time, _)| *time).sum();
        let shown = self.shown.unwrap_or(ordered.len()).min(ordered.len());
        let width = ordered.iter().take(shown).map(|(id, _)| id.len()).max().unwrap_or(0).max("NORM".len());
        let mut out = format!(
            "regula: --timings: the {shown} slowest of {} norms that were on, time summed over every thread\n",
            ordered.len()
        );
        let _ = writeln!(out, "{:<width$}  {:>10}  {:>8}  {:>8}", "NORM", "TIME (ms)", "RELATIVE", "FINDINGS");
        for (id, (time, findings)) in ordered.into_iter().take(shown) {
            let relative = if total.is_zero() { 0.0 } else { time.as_secs_f64() / total.as_secs_f64() * 100.0 };
            let milliseconds = time.as_secs_f64() * 1000.0;
            let _ = writeln!(out, "{id:<width$}  {milliseconds:>10.3}  {relative:>7.1}%  {findings:>8}");
        }
        out
    }
}

fn norm_list(value: Option<&String>, option: &str, allow_none: bool) -> Result<Vec<String>, String> {
    let value = value.ok_or_else(|| format!("{option} takes a comma-separated list of norms"))?;
    let ids: Vec<String> = value.split(',').map(str::trim).filter(|id| !id.is_empty()).map(str::to_string).collect();
    if ids.is_empty() && !allow_none {
        return Err(format!("{option} takes a comma-separated list of norms, and {value:?} names none"));
    }
    Ok(ids)
}

fn parse(arguments: &[String]) -> Result<Arguments, String> {
    let Some(command) = arguments.first() else { return Err("a command is needed".to_string()) };
    let mut parsed = Arguments {
        command: command.clone(),
        config: None,
        format: Format::Text,
        fail_level: Severity::Error,
        fail_level_option: None,
        unsafe_fixes: false,
        only: Vec::new(),
        except: Vec::new(),
        pending: None,
        exclude_limit: Some(todo::DEFAULT_EXCLUDE_LIMIT),
        exclude_limit_option: None,
        jobs: None,
        diff: false,
        max_per_norm: None,
        changed: None,
        show_suppressed: false,
        show_url: false,
        show_description: false,
        show_fix: false,
        out: None,
        stdin: None,
        report_unused_todo: false,
        exclude_only: false,
        timings: None,
        warnings: Vec::new(),
        rest: Vec::new(),
    };
    let mut index = 1;
    while index < arguments.len() {
        let argument = &arguments[index];
        match argument.as_str() {
            "--config" => {
                index += 1;
                parsed.config = Some(PathBuf::from(arguments.get(index).ok_or("--config takes a file")?));
            }
            "--format" => {
                index += 1;
                parsed.format = match arguments.get(index).map(String::as_str) {
                    Some("text") => Format::Text,
                    Some("json") => Format::Json,
                    Some("xcode") => Format::Xcode,
                    Some("github") => Format::Github,
                    Some("sarif") => Format::Sarif,
                    Some("offenses" | "summary") => Format::Offenses,
                    _ if command == "metrics" => return Err("--format for metrics takes text or json".to_string()),
                    _ => return Err("--format takes text, json, xcode, github, sarif or offenses".to_string()),
                };
            }
            "--exclude-limit" => {
                index += 1;
                let limit = arguments
                    .get(index)
                    .and_then(|limit| limit.parse::<usize>().ok())
                    .ok_or("--exclude-limit takes a number of files")?;
                parsed.exclude_limit = Some(limit);
                parsed.exclude_limit_option = Some(format!("--exclude-limit {limit}"));
            }
            "--no-exclude-limit" => {
                parsed.exclude_limit = None;
                parsed.exclude_limit_option = Some("--no-exclude-limit".to_string());
            }
            "--fail-level" => {
                index += 1;
                parsed.fail_level = arguments
                    .get(index)
                    .and_then(|level| Severity::parse(level))
                    .ok_or("--fail-level takes warning or error")?;
                parsed.fail_level_option = Some("--fail-level");
            }
            "--only" => {
                index += 1;
                parsed.only = norm_list(arguments.get(index), "--only", false)?;
            }
            "--except" => {
                index += 1;
                parsed.except = norm_list(arguments.get(index), "--except", true)?;
            }
            "--jobs" | "-j" => {
                index += 1;
                let jobs = arguments
                    .get(index)
                    .and_then(|jobs| jobs.parse::<usize>().ok())
                    .filter(|jobs| *jobs > 0)
                    .ok_or("--jobs takes a number of threads, 1 or more")?;
                parsed.jobs = Some(jobs);
            }
            "--max-per-norm" => {
                index += 1;
                let limit = arguments
                    .get(index)
                    .and_then(|limit| limit.parse::<usize>().ok())
                    .filter(|limit| *limit > 0)
                    .ok_or("--max-per-norm takes a number of findings, 1 or more")?;
                parsed.max_per_norm = Some(limit);
            }
            "--stdin" => {
                index += 1;
                parsed.stdin =
                    Some(PathBuf::from(arguments.get(index).ok_or("--stdin takes the path the source is checked as")?));
            }
            "--changed" => parsed.changed = Some("HEAD".to_string()),
            other if other.starts_with("--changed=") => {
                let revision = &other["--changed=".len()..];
                if revision.is_empty() {
                    return Err("--changed= takes a git revision".to_string());
                }
                parsed.changed = Some(revision.to_string());
            }
            "--timings" => parsed.timings = Some(Timings::parse(None)?),
            other if other.starts_with("--timings=") => {
                parsed.timings = Some(Timings::parse(Some(&other["--timings=".len()..]))?);
            }
            "--diff" => parsed.diff = true,
            "--show-suppressed" => parsed.show_suppressed = true,
            "--show-url" => parsed.show_url = true,
            "--show-description" => parsed.show_description = true,
            "--show-fix" => parsed.show_fix = true,
            "--out" => {
                index += 1;
                parsed.out =
                    Some(PathBuf::from(arguments.get(index).ok_or("--out takes the directory to write into")?));
            }
            "--report-unused-todo" => parsed.report_unused_todo = true,
            "--exclude-only" => parsed.exclude_only = true,
            "--enable-pending" => parsed.pending = Some(true),
            "--disable-pending" => parsed.pending = Some(false),
            "--strict" => {
                parsed.fail_level = Severity::Warning;
                parsed.fail_level_option = Some("--strict");
            }
            "--unsafe" => parsed.unsafe_fixes = true,
            "--" => {
                parsed.rest.extend(arguments[index + 1..].iter().cloned());
                break;
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(format!("unknown option {other}; name a path that starts with `-` after `--`"));
            }
            other => parsed.rest.push(other.to_string()),
        }
        index += 1;
    }
    let renames = crate::obsolete::NORMS;
    renames.resolve(&mut parsed.only, "--only", &mut parsed.warnings)?;
    renames.resolve(&mut parsed.except, "--except", &mut parsed.warnings)?;
    Ok(parsed)
}

fn applicable(parsed: &Arguments) -> Result<(), String> {
    let command = parsed.command.as_str();
    let takes = |option: &str, given: bool, commands: &[&str]| {
        if given && !commands.contains(&command) {
            Err(format!("{option} works with {}", commands.join(", ")))
        } else {
            Ok(())
        }
    };
    takes("--diff", parsed.diff, &["fix"])?;
    takes("--unsafe", parsed.unsafe_fixes, &["fix"])?;
    if let Some(option) = parsed.fail_level_option {
        takes(option, true, &["check", "fix", "hook"])?;
    }
    if let Some(option) = &parsed.exclude_limit_option {
        takes(option.split(' ').next().unwrap_or(option), true, &["todo"])?;
    }
    takes("--max-per-norm", parsed.max_per_norm.is_some(), &["check", "fix", "hook"])?;
    takes("--changed", parsed.changed.is_some(), &["check", "fix"])?;
    takes("--timings", parsed.timings.is_some(), &["check", "fix"])?;
    takes("--show-suppressed", parsed.show_suppressed, &["check", "fix", "hook"])?;
    takes("--show-url", parsed.show_url, &["check"])?;
    takes("--show-description", parsed.show_description, &["check"])?;
    takes("--show-fix", parsed.show_fix, &["check"])?;
    if parsed.show_fix && parsed.format != Format::Text {
        return Err("--show-fix works with text output".to_string());
    }
    takes("--out", parsed.out.is_some(), &["docs"])?;
    if parsed.command == "docs" && parsed.out.is_none() {
        return Err("docs takes --out DIR, the directory to write index.html into".to_string());
    }
    if parsed.command == "explain" && parsed.rest.is_empty() {
        return Err("explain takes the NORM to explain; regula norms lists them".to_string());
    }
    if parsed.command == "explain" && !matches!(parsed.format, Format::Text | Format::Json) {
        return Err("explain prints text or json; --format takes text or json".to_string());
    }
    if parsed.command == "metrics" && !matches!(parsed.format, Format::Text | Format::Json) {
        return Err("metrics prints text or json; --format takes text or json".to_string());
    }
    takes("--stdin", parsed.stdin.is_some(), &["check", "fix", "metrics"])?;
    takes("--report-unused-todo", parsed.report_unused_todo, &["check"])?;
    if parsed.report_unused_todo && (parsed.stdin.is_some() || parsed.changed.is_some() || !parsed.rest.is_empty()) {
        return Err(
            "--report-unused-todo needs every file of the project; it takes no PATH, no --changed and no --stdin"
                .to_string(),
        );
    }
    takes("--exclude-only", parsed.exclude_only, &["todo"])?;
    if parsed.command == "todo" && !parsed.rest.is_empty() {
        return Err("todo rewrites the whole todo file from every file of the project; it takes no PATH".to_string());
    }
    if parsed.stdin.is_some() && (parsed.changed.is_some() || !parsed.rest.is_empty()) {
        return Err("--stdin works on the source it reads; it takes no PATH and no --changed".to_string());
    }
    Ok(())
}

fn dump(files: &[String]) -> i32 {
    let [file] = files else {
        eprintln!("regula: dump takes one FILE\n\n{}", help());
        return USAGE;
    };
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("regula: {file}: {error}");
            return USAGE;
        }
    };
    match crate::lua::dump(&SourceFile::parse(file, text)) {
        Ok(out) => {
            print!("{out}");
            CLEAN
        }
        Err(error) => {
            eprintln!("regula: {file}: {error}");
            FAILED
        }
    }
}

static PANICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn run(arguments: &[String]) -> i32 {
    PANICKED.store(false, std::sync::atomic::Ordering::Relaxed);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_command(arguments))) {
        Ok(code) if PANICKED.load(std::sync::atomic::Ordering::Relaxed) && code != CLEAN => FAILED,
        Ok(code) => code,
        Err(panic) => {
            eprintln!("regula: panicked: {}", panic_detail(&*panic));
            FAILED
        }
    }
}

fn run_command(arguments: &[String]) -> i32 {
    if arguments.is_empty() {
        print!("{}", help());
        return USAGE;
    }
    if matches!(arguments[0].as_str(), "help" | "--help" | "-h") {
        let text = arguments.get(1).and_then(|name| command_help(name)).unwrap_or_else(help);
        print!("{text}");
        return CLEAN;
    }
    if asks_for_help(&arguments[1..]) {
        match command_help(&arguments[0]) {
            Some(text) => {
                print!("{text}");
                return CLEAN;
            }
            None => {
                eprintln!("regula: unknown command {}\n\n{}", arguments[0], help());
                return USAGE;
            }
        }
    }
    if matches!(arguments[0].as_str(), "--version" | "version") {
        println!("regula {}", crate::VERSION);
        return CLEAN;
    }
    if command_help(&arguments[0]).is_none() {
        eprintln!("regula: unknown command {}\n\n{}", arguments[0], help());
        return USAGE;
    }
    let parsed = match parse(arguments) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("regula: {error}\n\n{}", help());
            return USAGE;
        }
    };
    if let Err(error) = applicable(&parsed) {
        eprintln!("regula: {error}\n\n{}", help());
        return USAGE;
    }
    if parsed.timings.is_some() {
        crate::stages::start();
    }
    if parsed.command == "hook" {
        return hook(&parsed);
    }
    if parsed.command == "dump" {
        return dump(&parsed.rest);
    }
    if parsed.command == "types" {
        print!("{}", crate::typedefs::DEFINITIONS);
        return CLEAN;
    }
    if parsed.command == "agents" {
        print!("{}", crate::agents::INSTRUCTIONS);
        return CLEAN;
    }
    if parsed.command == "lsp" {
        return crate::lsp::run(parsed.config.clone());
    }
    let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let start = match (&parsed.stdin, &parsed.config) {
        (Some(path), None) => stdin_start(&start, path).unwrap_or(start),
        _ => start,
    };
    let config_file = Config::find(parsed.config.as_deref(), &start).unwrap_or_else(|| start.join(FILE_NAME));
    let todo_file = config_file.parent().unwrap_or(&start).join(todo::FILE_NAME);
    let skip = if parsed.command == "todo" { Some(todo_file.as_path()) } else { None };
    let (config, norms) = match load(&parsed, &start, skip) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    match parsed.command.as_str() {
        "check" => check(&config, &norms, &parsed),
        "fix" => fix(&config, &norms, &parsed),
        "metrics" => metrics(&config, &norms, &parsed),
        "todo" => write_todo(&config, &norms, &parsed, &config_file, &todo_file),
        "docs" => docs(&norms, &parsed),
        "explain" if parsed.format == Format::Json => show_json(&norms, &parsed.rest),
        "norms" | "explain" if !parsed.rest.is_empty() => show(&config, &norms, &parsed.rest),
        "norms" => list(&norms),
        "test" => test(&config, &norms, &parsed),
        other => {
            eprintln!("regula: unknown command {other}\n\n{}", help());
            USAGE
        }
    }
}

fn load(parsed: &Arguments, start: &Path, skip: Option<&Path>) -> Result<(Config, Vec<Configured>), i32> {
    let began = crate::stages::begin();
    let mut config = Config::load_skipping(parsed.config.as_deref(), start, skip).map_err(|error| {
        eprintln!("regula: {error}");
        USAGE
    })?;
    crate::stages::end(Stage::Config, began);
    if parsed.pending.is_some() {
        config.pending_norms = parsed.pending;
    }
    for warning in config.warnings.iter().chain(&parsed.warnings) {
        eprintln!("regula: {warning}");
    }
    let began = crate::stages::begin();
    let mut norms = engine::norms(&mut config).map_err(|error| {
        eprintln!("regula: {error}");
        USAGE
    })?;
    crate::stages::end(Stage::Setup, began);
    if parsed.command != "test"
        && let Err(error) = select(&mut norms, &parsed.only, &parsed.except)
    {
        eprintln!("regula: {error}");
        return Err(USAGE);
    }
    if parsed.timings.is_some() {
        Timings::measure(&mut norms);
    }
    if matches!(parsed.command.as_str(), "check" | "fix" | "todo" | "hook") && parsed.only.is_empty() {
        let undecided: Vec<&str> =
            norms.iter().filter(|configured| configured.undecided).map(|configured| configured.norm.id()).collect();
        if !undecided.is_empty() {
            eprintln!(
                "regula: pending norms are off until regula.toml decides on them (their own table, or pending_norms): {}",
                undecided.join(", ")
            );
        }
    }
    Ok((config, norms))
}

fn hook(parsed: &Arguments) -> i32 {
    if parsed.rest != ["git", "pre-commit"] {
        eprintln!("regula: hook takes `git pre-commit`\n\n{}", help());
        return USAGE;
    }
    if parsed.format != Format::Text {
        eprintln!("regula: hook git pre-commit prints text; it takes no --format");
        return USAGE;
    }
    let code = hook_pre_commit(parsed);
    match code {
        CLEAN => {}
        FINDINGS => eprintln!(
            "regula: commit blocked. Fix the findings in the staged files and stage the fixes (regula fix PATH, then git add PATH), or suppress one with `// regula:disable-next-line NORM`. 'git commit --no-verify' skips the hook."
        ),
        _ => eprintln!("regula: the check could not run; commit blocked. 'git commit --no-verify' skips the hook."),
    }
    if code == CLEAN || code == FINDINGS { code } else { USAGE }
}

fn hook_pre_commit(parsed: &Arguments) -> i32 {
    let (repository, staged) =
        match crate::hook::repository_root().and_then(|root| Ok((root, crate::hook::staged_swift()?))) {
            Ok(found) => found,
            Err(error) => {
                eprintln!("regula: {error}");
                return USAGE;
            }
        };
    if staged.is_empty() {
        return CLEAN;
    }
    let (config, norms) = match load(parsed, &repository, None) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let canonical = |path: &Path| std::fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()));
    let (root, repository) = match canonical(&config.root).and_then(|root| Ok((root, canonical(&repository)?))) {
        Ok(found) => found,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    let mut selected = Vec::new();
    for file in staged {
        let location = repository.join(&file.path);
        let Ok(relative) = location.strip_prefix(&root) else { continue };
        let relative = engine::slash_path(relative);
        if crate::glob::any(&config.include, &relative) && !crate::glob::any(&config.exclude, &relative) {
            selected.push((location, relative, file));
        }
    }
    if selected.is_empty() {
        return CLEAN;
    }
    let oids: Vec<String> = selected.iter().map(|(_, _, file)| file.oid.clone()).collect();
    let blobs = match crate::hook::read_blobs(&oids) {
        Ok(blobs) => blobs,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    let mut staged_text: BTreeMap<String, (Result<String, String>, String)> = BTreeMap::new();
    let mut files = Vec::new();
    for ((location, relative, file), blob) in selected.into_iter().zip(blobs) {
        staged_text.insert(relative.clone(), (decode(blob), file.path));
        files.push((location, relative));
    }
    let only = Only::files(staged_text.keys().cloned().collect());
    let whole = &config;
    let listed: Box<Produce<'_>> = Box::new(move |emit| {
        let mut seen = HashSet::new();
        let projects = walked(whole, None)(&mut |path, relative, mode, _| {
            seen.insert(relative.clone());
            emit(path, relative, mode, None);
        })?;
        let unseen: Vec<(PathBuf, String)> =
            files.into_iter().filter(|(_, relative)| !seen.contains(relative)).collect();
        let relatives: Vec<&str> = unseen.iter().map(|(_, relative)| relative.as_str()).collect();
        let modes = engine::modes_outside_walk(whole, &projects.packages, &relatives);
        for ((location, relative), mode) in unseen.into_iter().zip(modes) {
            emit(location, relative, mode, None);
        }
        Ok(projects)
    });
    let shown = Shown {
        format: Format::Text,
        suppressed: parsed.show_suppressed,
        url: false,
        description: false,
        fix: false,
        generated: &config.generated,
        mode: config.language_mode,
    };
    let rename = |relative: &str, mut checked: Checked, errors: &[String]| {
        let Some((_, shown)) = staged_text.get(relative) else { return checked };
        let (relative, shown) = (report::one_line(relative), report::one_line(shown));
        for line in &mut checked.lines {
            if let Some(rest) = line.strip_prefix(relative.as_ref()) {
                *line = format!("{shown}{rest}");
            }
        }
        if checked.note.is_some() {
            checked.note = Some(format!("regula: {shown}: read with errors: {}", errors.join("; ")));
        }
        checked
    };
    check_files(
        &config,
        &norms,
        parsed,
        Listing { produce: listed, only: Some(&only) },
        |location, relative, mode| match staged_text.get(relative) {
            None => load_one(location, relative, shown, mode),
            Some((Ok(text), _)) => {
                Ok(Loaded::Parsed(Box::new(SourceFile::read_in_memory(location, relative, text.clone(), mode))))
            }
            Some((Err(reason), _)) => {
                let checked = undecodable(location, relative, reason.clone(), mode, Format::Text);
                Ok(Loaded::Settled(rename(relative, checked, std::slice::from_ref(reason))))
            }
        },
        |norms, file, early, index| {
            Ok(rename(&file.path, check_source(norms, &file, shown, early, index)?, &file.errors))
        },
        true,
    )
}

fn select(norms: &mut [Configured], only: &[String], except: &[String]) -> Result<(), String> {
    for id in only.iter().chain(except) {
        unknown_norm(norms, id)?;
    }
    for configured in norms.iter_mut() {
        let id = configured.id();
        if !only.is_empty() && !only.iter().any(|name| name == id) {
            configured.left_out = configured.enabled;
            configured.enabled = false;
            configured.forced = Some(false);
        } else if !only.is_empty() {
            configured.enabled = true;
            configured.forced = Some(true);
        }
        if except.iter().any(|name| name == id) {
            configured.left_out = configured.enabled;
            configured.enabled = false;
            configured.forced = Some(false);
        }
        configured.listed = configured.forced.unwrap_or(configured.enabled || configured.overridden_on);
    }
    Ok(())
}

fn decode(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err(source_size_error());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err("the file is UTF-16, not UTF-8".to_string());
    }
    String::from_utf8(bytes).map_err(|error| {
        format!("the file is not valid UTF-8; the first invalid byte is at offset {}", error.utf8_error().valid_up_to())
    })
}

fn read_text(path: &Path) -> Result<Result<String, String>, String> {
    let began = crate::stages::begin();
    let unreadable = |error: std::io::Error| format!("the file cannot be read: {error}");
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            crate::stages::end(Stage::Read, began);
            return Ok(Err(unreadable(error)));
        }
    };
    let size = file.metadata().map_or(0, |metadata| metadata.len());
    if size > MAX_SOURCE_BYTES {
        crate::stages::end(Stage::Read, began);
        return Ok(Err(source_size_error()));
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size as usize).map_err(|error| format!("{}: {error}", path.display()))?;
    let read = file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut bytes);
    crate::stages::end(Stage::Read, began);
    match read {
        Ok(_) => Ok(decode(bytes)),
        Err(error) => Ok(Err(unreadable(error))),
    }
}

fn parse_read(location: &Path, relative: &str, text: String, mode: LanguageMode, on_disk: bool) -> Box<SourceFile> {
    let began = crate::stages::begin();
    let file = Box::new(if on_disk {
        SourceFile::read_from(location, relative, text, mode)
    } else {
        SourceFile::read_in_memory(location, relative, text, mode)
    });
    crate::stages::end(Stage::Parse, began);
    file
}

fn undecodable(location: &Path, relative: &str, reason: String, mode: LanguageMode, format: Format) -> Checked {
    let mut file = SourceFile::read_from(location, relative, String::new(), mode);
    file.errors = vec![reason];
    let mut checked = Checked::default();
    mark_unreadable(&mut checked, &file, format);
    checked
}

fn mark_unreadable(checked: &mut Checked, file: &SourceFile, format: Format) {
    checked.unreadable = true;
    match format {
        Format::Json => checked.lines.push(report::json_read_error_line(file)),
        Format::Sarif => checked.notification = Some(report::sarif_read_error_notification(file)),
        _ => {}
    }
    if format != Format::Json {
        let place = match file.error_offset {
            Some(offset) => {
                let (line, column) = file.position(offset);
                format!("{}:{line}:{column}", report::one_line(&file.path))
            }
            None => report::one_line(&file.path).into_owned(),
        };
        checked.note =
            Some(format!("regula: {place}: read with errors, so it will not be fixed: {}", file.errors.join("; ")));
    }
}

type Stop = (i32, String);

type Produce<'a> =
    dyn FnOnce(&mut dyn FnMut(PathBuf, String, LanguageMode, engine::Handed)) -> Result<Projects, String> + Send + 'a;

struct Listing<'a> {
    produce: Box<Produce<'a>>,
    only: Option<&'a Only>,
}

type Waiting<P> = (usize, String, Box<SourceFile>, Option<P>);
type WorkItem<P> = (usize, String, Box<SourceFile>, Option<P>, usize);
type WorkItems<P> = Vec<Mutex<Option<WorkItem<P>>>>;

struct WorkQueue<P> {
    ready: OnceLock<Option<(Index, WorkItems<P>)>>,
    next: AtomicUsize,
}

impl<P> WorkQueue<P> {
    fn next(&self) -> Option<(&Index, WorkItem<P>)> {
        let (index, items) = self.ready.wait().as_ref()?;
        // Every slot has one claimant. The mutex only allows moving out of the shared slice.
        let item = items.get(self.next.fetch_add(1, Ordering::Relaxed))?.lock().ok()?.take()?;
        Some((index, item))
    }
}

struct CloseWork<'a, P>(&'a WorkQueue<P>);

impl<P> Drop for CloseWork<'_, P> {
    fn drop(&mut self) {
        let _ = self.0.ready.set(None);
    }
}

#[derive(Clone, Copy)]
struct Scope<'a> {
    index: &'a Index,
    slot: usize,
    report_norms: &'a OnceCell<ReportNorms>,
}

enum Loaded<T> {
    Parsed(Box<SourceFile>),
    Settled(T),
}

type Load<T> = Result<Loaded<T>, Stop>;

enum Ready<T, P> {
    File(Box<SourceFile>, Option<P>),
    Done(Result<T, Stop>),
    Context(Option<P>),
    Discarded,
}

fn panic_detail(panic: &(dyn std::any::Any + Send)) -> &str {
    panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("no message")
}

fn guarded<R>(stage: &str, relative: &str, run: impl FnOnce() -> R) -> Result<R, Stop> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .map_err(|panic| (FAILED, format!("regula: {relative}: panicked while {stage}: {}", panic_detail(&*panic))))
}

fn guarded_index<R>(run: impl FnOnce() -> R) -> Result<R, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).map_err(|panic| {
        PANICKED.store(true, std::sync::atomic::Ordering::Relaxed);
        format!("panicked while building the index: {}", panic_detail(&*panic))
    })
}

struct Alarm<'a, T, P>(&'a std::sync::mpsc::Sender<Arrival<T, P>>);

impl<T, P> Drop for Alarm<'_, T, P> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            PANICKED.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = self.0.send(Arrival::Failed("a thread panicked outside any one file".to_string()));
        }
    }
}

enum Arrival<T, P> {
    Loaded(usize, String, Ready<T, P>, Option<Declared>),
    Checked(usize, String, Result<T, Stop>),
    Listed(Result<(usize, Projects), String>),
    Failed(String),
}

fn ready<T, P: Prepared>(
    loaded: Load<T>,
    seed: &Seed,
    seeded_package: bool,
    needs: crate::module::ScanNeeds,
    prepare: impl FnOnce(&mut SourceFile) -> (Option<P>, bool),
) -> (Ready<T, P>, Option<Declared>) {
    match loaded {
        Ok(Loaded::Parsed(mut file)) => {
            let began = crate::stages::begin();
            let file_needs = if seed.outside_tests(&file.path) {
                needs.without(crate::module::ScanNeeds::TEST_REFERENCES)
            } else {
                needs
            };
            let declared = Declared::scan_with(&file, !(seeded_package && file.path == "Package.swift"), file_needs);
            crate::stages::end(Stage::Declarations, began);
            let (prepared, context_only) = prepare(&mut file);
            let readied = match (context_only, prepared.as_ref().is_some_and(Prepared::reads_index)) {
                (true, true) => Ready::Context(prepared),
                (true, false) => Ready::Discarded,
                (false, _) => Ready::File(file, prepared),
            };
            (readied, Some(declared))
        }
        Ok(Loaded::Settled(settled)) => (Ready::Done(Ok(settled)), None),
        Err(stop) => (Ready::Done(Err(stop)), None),
    }
}

struct Passes<L, E, W> {
    load: L,
    early: E,
    work: W,
    settles_early: bool,
    staged: bool,
    parks: bool,
}

fn passes<T, P, L, E, W>(load: L, early: E, work: W) -> Passes<L, E, W>
where
    L: Fn(&PathBuf, &str, LanguageMode) -> Load<T> + Sync,
    E: Fn(&[Configured], &mut SourceFile, bool) -> Option<P> + Sync,
    W: Fn(&[Configured], SourceFile, Option<P>, Scope<'_>) -> Result<T, Stop> + Sync,
{
    Passes { load, early, work, settles_early: true, staged: false, parks: false }
}

impl<L, E, W> Passes<L, E, W> {
    fn staged(self) -> Self {
        Self { staged: true, ..self }
    }

    fn rechecking(self) -> Self {
        Self { settles_early: false, ..self }
    }

    fn parking(self) -> Self {
        Self { parks: true, ..self }
    }
}

trait Prepared {
    fn reads_index(&self) -> bool;
    fn asks_for_modules(&self, index: &Index) -> bool;
    fn park(&self, file: &mut SourceFile);
}

fn deferred<T, P: Prepared>(readied: Ready<T, P>, parks: bool) -> Ready<T, P> {
    match readied {
        Ready::File(mut file, Some(prepared)) if parks => {
            prepared.park(&mut file);
            Ready::File(file, Some(prepared))
        }
        other => other,
    }
}

fn ask_for_modules<P: Prepared>(index: &Index, prepared: Option<&P>) -> bool {
    prepared.is_some_and(|prepared| prepared.asks_for_modules(index))
}

fn for_each_file<T: Send, P: Send + Prepared, L, E, W>(
    config: &Config,
    norms: &[Configured],
    parsed: &Arguments,
    produce: Box<Produce<'_>>,
    only: Option<&Only>,
    passes: Passes<L, E, W>,
    mut handle: impl FnMut(&str, Result<T, Stop>) -> bool,
) -> Result<usize, String>
where
    L: Fn(&PathBuf, &str, LanguageMode) -> Load<T> + Sync,
    E: Fn(&[Configured], &mut SourceFile, bool) -> Option<P> + Sync,
    W: Fn(&[Configured], SourceFile, Option<P>, Scope<'_>) -> Result<T, Stop> + Sync,
{
    let handled = std::cell::Cell::new(0);
    let mut handle = |relative: &str, result: Option<Result<T, Stop>>| {
        if let Some(only) = only
            && !only.contains(relative)
        {
            return only.failure().is_none();
        }
        result.is_none_or(|result| {
            handled.set(handled.get() + 1);
            handle(relative, result)
        })
    };
    let counted = |listed: usize| -> Result<usize, String> {
        match only.and_then(Only::failure) {
            Some(error) => Err(error),
            None => Ok(if only.is_some() { handled.get() } else { listed }),
        }
    };
    let Passes { load: walk_load, early: early_pass, work: work_pass, settles_early, staged, parks } = passes;
    // Timings count excluded findings too. Lua can affect other files through its
    // runtime and limits, and a fix in the worktree can introduce new index queries.
    let trim = only.filter(|_| {
        (settles_early || staged)
            && config.lua.is_empty()
            && parsed.timings.is_none()
            && !(cfg!(debug_assertions) && std::env::var_os("REGULA_PANIC_AT").is_some())
    });
    let early = |norms: &[Configured], file: &mut SourceFile, relative: &str| -> (Option<P>, bool) {
        let context_only = trim.is_some_and(|only| !file.has_errors() && only.excludes(relative));
        crate::panic_probe::at("early", &file.path);
        let began = crate::stages::begin();
        let prepared = early_pass(norms, file, context_only);
        crate::stages::end(Stage::Norms, began);
        (prepared, context_only)
    };
    let work = |norms: &[Configured], file: SourceFile, prepared: Option<P>, scope: Scope<'_>| -> Result<T, Stop> {
        crate::panic_probe::at("work", &file.path);
        let began = crate::stages::begin();
        let result = work_pass(norms, file, prepared, scope);
        crate::stages::end(Stage::Norms, began);
        result
    };
    let mut handle = |relative: &str, result: Option<Result<T, Stop>>| -> bool {
        let began = crate::stages::begin();
        let keep = handle(relative, result);
        crate::stages::end(Stage::Output, began);
        keep
    };
    let seeded_package = config.seed.has_package && !staged;
    let needs = workspace::scan_needs(norms);
    let load = |path: &PathBuf, relative: &str, mode: LanguageMode, handed: engine::Handed| -> Load<T> {
        crate::panic_probe::at("load", relative);
        if seeded_package
            && relative == "Package.swift"
            && let Some(file) = config.seed.take_file(mode, path)
        {
            return Ok(Loaded::Parsed(Box::new(file)));
        }
        if !staged && let Some(mut file) = handed.filter(|file| file.parsed_as(mode)) {
            file.location = Some(path.clone());
            file.text_on_disk = true;
            return Ok(Loaded::Parsed(file));
        }
        walk_load(path, relative, mode)
    };
    let available = std::thread::available_parallelism().map_or(1, |count| count.get());
    let jobs = parsed.jobs.unwrap_or(available).max(1);
    let facts = Arc::new(crate::sdk::Facts::new(crate::sdk::Lookup::of(jobs, config.seed.platforms)));
    if jobs == 1 {
        let mut files = Vec::new();
        let began = crate::stages::begin();
        let manifests = produce(&mut |path, relative, mode, handed| files.push((path, relative, mode, handed)))?;
        crate::stages::end(Stage::Walk, began);
        let mut variants = engine::Variants::default();
        let report_norms = &OnceCell::new();
        let mut declared = Vec::with_capacity(files.len());
        let mut readied = Vec::with_capacity(files.len());
        let alone = Index::default();
        for (path, relative, mode, handed) in &mut files {
            if let Some(error) = only.and_then(Only::failed) {
                return Err(error);
            }
            let (readied_file, found) = guarded("reading and checking", relative, || {
                let (readied_file, found) =
                    ready(load(path, relative, *mode, handed.take()), &config.seed, seeded_package, needs, |file| {
                        early(variants.pick(norms, config, relative), file, relative)
                    });
                let readied_file = match readied_file {
                    Ready::File(file, Some(prepared)) if settles_early && !prepared.reads_index() => {
                        let scope = Scope { index: &alone, slot: UNPLACED, report_norms };
                        Ready::Done(work(variants.pick(norms, config, relative), *file, Some(prepared), scope))
                    }
                    other => deferred(other, parks),
                };
                (readied_file, found)
            })
            .unwrap_or_else(|stop| (Ready::Done(Err(stop)), None));
            let slot = found.map(|found| {
                declared.push((relative.as_str(), found));
                declared.len() - 1
            });
            readied.push((readied_file, slot));
        }
        let sdk = Some(facts);
        let has_files = readied.iter().any(|(readied, _)| matches!(readied, Ready::File(_, _)));
        let reads_index = readied.iter().any(|(readied, _)| {
            matches!(readied, Ready::File(_, Some(prepared)) | Ready::Context(Some(prepared)) if prepared.reads_index())
        });
        let index = if has_files {
            guarded_index(|| {
                build_index(
                    IndexProjects { seed: &config.seed, seeded_package, projects: manifests, jobs },
                    declared,
                    sdk,
                    |roots| dependency_sources(config, reads_index, needs, roots),
                    |index| {
                        readied.iter().any(|(readied, _)| {
                            matches!(readied, Ready::File(_, prepared) | Ready::Context(prepared) if ask_for_modules(index, prepared.as_ref()))
                        })
                    },
                )
            })?
        } else {
            guarded_index(|| {
                crate::panic_probe::at("index", "");
                Index::default()
            })?
        };
        for ((_, relative, _, _), (readied, slot)) in files.iter().zip(readied) {
            let result = match readied {
                Ready::File(file, prepared) => {
                    let slot = slot.unwrap_or(UNPLACED);
                    let result = guarded("checking", relative, || {
                        let scope = Scope { index: &index, slot, report_norms };
                        work(variants.pick(norms, config, relative), *file, prepared, scope)
                    })
                    .and_then(|result| result);
                    Some(result)
                }
                Ready::Done(result) => Some(result),
                Ready::Context(_) | Ready::Discarded => None,
            };
            if !handle(relative, result) {
                break;
            }
        }
        if let Some(timings) = &parsed.timings {
            timings.record(norms);
        }
        return counted(files.len());
    }
    let stopped = std::sync::atomic::AtomicBool::new(false);
    let (queue, queued) = std::sync::mpsc::channel::<(usize, PathBuf, String, LanguageMode, engine::Handed)>();
    let queued = std::sync::Mutex::new(queued);
    let work_queue = WorkQueue { ready: OnceLock::new(), next: AtomicUsize::new(0) };
    let (sender, receiver) = std::sync::mpsc::channel::<Arrival<T, P>>();
    let reader = crate::dependencies::Reader::new(config, needs);
    let worker_norms = engine::WorkerNorms::new(norms, config)?;
    std::thread::scope(|scope| {
        let _close_work = CloseWork(&work_queue);
        let (stopped, queued, work_queue, worker_norms) = (&stopped, &queued, &work_queue, &worker_norms);
        let facts = &facts;
        let (load, early, work) = (&load, &early, &work);
        let worker = move |sender: std::sync::mpsc::Sender<Arrival<T, P>>| {
            let _alarm = Alarm(&sender);
            if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            let next = || queued.lock().ok()?.recv().ok();
            let began = crate::stages::begin();
            let mut own = worker_norms.load(config);
            crate::stages::end(Stage::Setup, began);
            if let Ok(own) = &mut own {
                let _ = select(own, &parsed.only, &parsed.except);
                if parsed.timings.is_some() {
                    Timings::measure(own);
                }
            }
            let mut variants = engine::Variants::default();
            let report_norms = &OnceCell::new();
            let alone = Index::default();
            while let Some((index, path, relative, mode, handed)) = next() {
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let (readied, declared) = guarded("reading and checking", &relative, || {
                    let (readied, declared) =
                        ready(load(&path, &relative, mode, handed), &config.seed, seeded_package, needs, |file| {
                            own.as_ref().map_or((None, false), |own| {
                                early(variants.pick(own, config, &relative), file, &relative)
                            })
                        });
                    let readied = match (readied, &own) {
                        (Ready::File(file, Some(prepared)), Ok(own)) if settles_early && !prepared.reads_index() => {
                            let scope = Scope { index: &alone, slot: UNPLACED, report_norms };
                            Ready::Done(work(variants.pick(own, config, &relative), *file, Some(prepared), scope))
                        }
                        (readied, _) => deferred(readied, parks),
                    };
                    (readied, declared)
                })
                .unwrap_or_else(|stop| (Ready::Done(Err(stop)), None));
                if sender.send(Arrival::Loaded(index, relative, readied, declared)).is_err() {
                    return;
                }
            }
            let own = match own {
                Ok(own) => own,
                Err(error) => {
                    if let Some((_, (index, relative, _, _, _))) = work_queue.next() {
                        let _ =
                            sender.send(Arrival::Checked(index, relative, Err((USAGE, format!("regula: {error}")))));
                    }
                    return;
                }
            };
            while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                let Some((run, (index, relative, file, prepared, slot))) = work_queue.next() else { break };
                let scope = Scope { index: run, slot, report_norms };
                let result = guarded("checking", &relative, || {
                    work(variants.pick(&own, config, &relative), *file, prepared, scope)
                })
                .and_then(|result| result);
                let stop = result.is_err();
                if sender.send(Arrival::Checked(index, relative, result)).is_err() || stop {
                    break;
                }
            }
            if let Some(timings) = &parsed.timings {
                timings.record(&own);
            }
        };
        let lister = sender.clone();
        scope.spawn(move || {
            let _alarm = Alarm(&lister);
            let mut listed = 0;
            let began = crate::stages::begin();
            let outcome = produce(&mut |path, relative, mode, handed| {
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                if listed < jobs {
                    let sender = lister.clone();
                    scope.spawn(move || worker(sender));
                }
                let _ = queue.send((listed, path, relative, mode, handed));
                listed += 1;
            });
            crate::stages::end(Stage::Walk, began);
            drop(queue);
            let _ = lister.send(Arrival::Listed(outcome.map(|manifests| (listed, manifests))));
        });
        if let Some(only) = only.filter(|only| only.pending()) {
            let watcher = sender.clone();
            scope.spawn(move || {
                if let Some(error) = only.failure() {
                    stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                    let _ = watcher.send(Arrival::Failed(error));
                }
            });
        }
        drop(sender);
        let mut waiting = BTreeMap::new();
        let mut files: Vec<Waiting<P>> = Vec::new();
        let mut contexts: Vec<Option<P>> = Vec::new();
        let mut declared: Vec<(usize, Declared)> = Vec::new();
        let mut manifests = None;
        let mut loaded = 0;
        let mut listed = None;
        let mut turn = 0;
        let mut reading = Some(crate::dependencies::Reading::new(&reader, jobs));
        'receive: for arrival in receiver.iter() {
            match arrival {
                Arrival::Loaded(index, relative, readied, found) => {
                    loaded += 1;
                    if let Some(reading) = &mut reading {
                        if let Some(found) = &found {
                            let local = found.package.as_ref().map(|package| package.local.clone()).or_else(|| {
                                if seeded_package && relative == "Package.swift" {
                                    config.seed.local_packages()
                                } else {
                                    None
                                }
                            });
                            if let Some(local) = local {
                                let directory = relative.rsplit_once('/').map_or("", |(directory, _)| directory);
                                reading.package(directory, local);
                            }
                        }
                        if matches!(&readied, Ready::File(_, Some(prepared)) | Ready::Context(Some(prepared)) if prepared.reads_index())
                        {
                            reading.enable();
                        }
                    }
                    declared.extend(found.map(|found| (index, found)));
                    match readied {
                        Ready::File(file, prepared) => files.push((index, relative, file, prepared)),
                        Ready::Done(result) => {
                            waiting.insert(index, (relative, Some(result)));
                        }
                        Ready::Context(prepared) => {
                            contexts.push(prepared);
                            waiting.insert(index, (relative, None));
                        }
                        Ready::Discarded => {
                            waiting.insert(index, (relative, None));
                        }
                    }
                }
                Arrival::Checked(index, relative, result) => {
                    waiting.insert(index, (relative, Some(result)));
                }
                Arrival::Listed(Ok((count, read))) => {
                    listed = Some(count);
                    if let Some(reading) = &mut reading {
                        for manifest in &read.manifests {
                            if let Some(project) = manifest.path.parent() {
                                reading.xcode(project.to_path_buf());
                            }
                        }
                    }
                    manifests = Some(read);
                }
                Arrival::Listed(Err(error)) | Arrival::Failed(error) => {
                    stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                    return Err(error);
                }
            }
            if let Some(reading) = &mut reading {
                reading.advance(scope);
            }
            let Some(count) = listed else { continue };
            if loaded == count && work_queue.ready.get().is_none() {
                files.sort_unstable_by_key(|(at, _, _, _)| *at);
                declared.sort_unstable_by_key(|(at, _)| *at);
                let order: Vec<usize> = declared.iter().map(|(at, _)| *at).collect();
                let relative_of = |at: usize| match files.binary_search_by_key(&at, |(index, _, _, _)| *index) {
                    Ok(found) => files[found].1.as_str(),
                    Err(_) => waiting.get(&at).map_or("", |(relative, _)| relative.as_str()),
                };
                let built = if files.is_empty() {
                    let _ = reading.take();
                    declared.clear();
                    guarded_index(|| {
                        crate::panic_probe::at("index", "");
                        Index::default()
                    })
                } else {
                    let projects_read = manifests.take().unwrap_or_default();
                    let entries = declared.drain(..).map(|(at, found)| (relative_of(at), found)).collect();
                    let asks = |index: &Index| {
                        files.iter().any(|(_, _, _, prepared)| ask_for_modules(index, prepared.as_ref()))
                            || contexts.iter().any(|prepared| ask_for_modules(index, prepared.as_ref()))
                    };
                    guarded_index(|| {
                        build_index(
                            IndexProjects { seed: &config.seed, seeded_package, projects: projects_read, jobs },
                            entries,
                            Some(Arc::clone(facts)),
                            |roots| reading.take().map_or_else(Vec::new, |reading| reading.finish(roots)),
                            asks,
                        )
                    })
                };
                let index = match built {
                    Ok(built) => built,
                    Err(error) => {
                        stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                        return Err(error);
                    }
                };
                let mut slots = order.into_iter().enumerate().peekable();
                let items = files
                    .drain(..)
                    .map(|(at, relative, file, prepared)| {
                        while slots.next_if(|&(_, index)| index < at).is_some() {}
                        let slot = slots.next_if(|&(_, index)| index == at).map_or(UNPLACED, |(slot, _)| slot);
                        Mutex::new(Some((at, relative, file, prepared, slot)))
                    })
                    .collect();
                let _ = work_queue.ready.set(Some((index, items)));
            }
            if work_queue.ready.get().is_some() {
                while let Some((relative, result)) = waiting.remove(&turn) {
                    if !handle(&relative, result) {
                        break 'receive;
                    }
                    turn += 1;
                }
            }
            if turn == count {
                break;
            }
        }
        stopped.store(true, std::sync::atomic::Ordering::Relaxed);
        counted(listed.unwrap_or(0))
    })
}

fn walked<'a>(config: &'a Config, only: Option<&Only>) -> Box<Produce<'a>> {
    let named = only.and_then(|only| only.under.clone()).unwrap_or_default();
    let answer = only.and_then(Only::watch);
    Box::new(move |emit| {
        let cancelled = || answer.as_ref().and_then(|answer| answer.get()).is_some_and(Result::is_err);
        let mut probed = |path: PathBuf, relative: String, mode: LanguageMode, handed: engine::Handed| {
            crate::panic_probe::at("walk", &relative);
            emit(path, relative, mode, handed);
        };
        engine::walk(config, std::slice::from_ref(&config.root), &named, &cancelled, &mut probed)
            .map(|walked| Projects { manifests: walked.manifests, headers: walked.headers, packages: walked.packages })
    })
}

type Answer = Result<HashSet<String>, String>;

struct Changed {
    asked: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
    answer: Arc<std::sync::OnceLock<Answer>>,
}

impl Changed {
    fn known(files: HashSet<String>) -> Self {
        Self { asked: std::sync::Mutex::new(None), answer: Arc::new(std::sync::OnceLock::from(Ok(files))) }
    }

    fn ask(root: PathBuf, revision: String) -> Self {
        let answer = Arc::new(std::sync::OnceLock::new());
        let slot = Arc::clone(&answer);
        let asked = std::thread::spawn(move || {
            let _ = slot.set(crate::hook::changed_since(&root, &revision));
        });
        Self { asked: std::sync::Mutex::new(Some(asked)), answer }
    }

    fn get(&self) -> &Answer {
        if let Some(answer) = self.answer.get() {
            return answer;
        }
        if let Ok(mut asked) = self.asked.lock()
            && let Some(asked) = asked.take()
        {
            let _ = asked.join();
        }
        self.answer.get_or_init(|| Err("git: the thread asking for the changed files failed".to_string()))
    }

    fn peek(&self) -> Option<&Answer> {
        self.answer.get()
    }

    fn watch(&self) -> Arc<std::sync::OnceLock<Answer>> {
        Arc::clone(&self.answer)
    }
}

#[derive(Default)]
struct Only {
    files: Option<Changed>,
    under: Option<Vec<String>>,
}

impl Only {
    fn files(files: HashSet<String>) -> Self {
        Self { files: Some(Changed::known(files)), under: None }
    }

    fn failure(&self) -> Option<String> {
        self.files.as_ref()?.get().as_ref().err().cloned()
    }

    fn failed(&self) -> Option<String> {
        self.files.as_ref()?.peek()?.as_ref().err().cloned()
    }

    fn watch(&self) -> Option<Arc<std::sync::OnceLock<Answer>>> {
        self.files.as_ref().map(Changed::watch)
    }

    fn pending(&self) -> bool {
        self.files.as_ref().is_some_and(|files| files.peek().is_none())
    }

    fn contains(&self, relative: &str) -> bool {
        self.files.as_ref().is_none_or(|files| files.get().as_ref().is_ok_and(|files| files.contains(relative)))
            && self.contains_path(relative)
    }

    fn excludes(&self, relative: &str) -> bool {
        !self.contains_path(relative)
            || self
                .files
                .as_ref()
                .and_then(Changed::peek)
                .is_some_and(|answer| answer.as_ref().is_ok_and(|files| !files.contains(relative)))
    }

    fn contains_path(&self, relative: &str) -> bool {
        self.under.as_ref().is_none_or(|under| {
            under.iter().any(|path| {
                path.is_empty()
                    || relative == path
                    || relative.strip_prefix(path.as_str()).is_some_and(|rest| rest.starts_with('/'))
            })
        })
    }
}

fn named(config: &Config, parsed: &Arguments) -> Result<Option<Only>, String> {
    let files = match &parsed.changed {
        Some(revision) => {
            let root =
                std::fs::canonicalize(&config.root).map_err(|error| format!("{}: {error}", config.root.display()))?;
            Some(Changed::ask(root, revision.clone()))
        }
        None => None,
    };
    let under = if parsed.rest.is_empty() {
        None
    } else {
        let mut under = Vec::new();
        let mut notices = Vec::new();
        for path in &parsed.rest {
            std::fs::symlink_metadata(path).map_err(|error| format!("{path}: {error}"))?;
            let directory = std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir());
            let relatives = named_relatives(config, Path::new(path))?;
            if relatives.is_empty() {
                notices.push(format!(
                    "regula: {}: left out, as it is outside {}, the root of the project regula runs in",
                    report::one_line(path),
                    config.root.display()
                ));
            }
            for relative in relatives {
                notices.extend(left_out_notice(config, &relative, directory));
                if !under.contains(&relative) {
                    under.push(relative);
                }
            }
        }
        for notice in notices {
            eprintln!("{notice}");
        }
        Some(under)
    };
    Ok(if files.is_none() && under.is_none() { None } else { Some(Only { files, under }) })
}

fn left_out_notice(config: &Config, relative: &str, directory: bool) -> Option<String> {
    left_out_reason(config, relative, directory)
        .map(|reason| format!("regula: {}: {reason}", report::one_line(relative)))
}

fn left_out_reason(config: &Config, relative: &str, directory: bool) -> Option<String> {
    if directory {
        let glob = config.exclude.iter().find(|glob| !relative.is_empty() && glob.covers_directory(relative))?;
        return Some(format!(
            "every file in it is left out, as it matches \"{}\" in {}",
            glob.pattern,
            setting_source(config, "exclude", std::slice::from_ref(glob))
        ));
    }
    if let Some(glob) = config.exclude.iter().find(|glob| glob.matches(relative)) {
        return Some(format!(
            "left out, as it matches \"{}\" in {}",
            glob.pattern,
            setting_source(config, "exclude", std::slice::from_ref(glob))
        ));
    }
    if crate::glob::any(&config.include, relative) {
        return None;
    }
    Some(format!("left out, as it matches no pattern in {}", setting_source(config, "include", &config.include)))
}

fn setting_source(config: &Config, key: &str, globs: &[crate::glob::Glob]) -> String {
    let mut files: Vec<String> = Vec::new();
    let mut default = false;
    for glob in globs {
        match config.origin(&format!("{key}.{}", glob.pattern)) {
            Some(file) if !files.contains(&file) => files.push(file),
            Some(_) => {}
            None => default = true,
        }
    }
    match (default, files.is_empty()) {
        (true, true) => format!("the default {key}"),
        (false, _) => format!("the {key} of {}", files.join(" + ")),
        (true, false) => format!("the {key} of the defaults + {}", files.join(" + ")),
    }
}

#[derive(Default)]
struct Checked {
    lines: Vec<String>,
    unreadable: bool,
    note: Option<String>,
    findings: Vec<Entry>,
    failed: Option<String>,
    notification: Option<String>,
    unjudged: Vec<String>,
}

#[expect(clippy::disallowed_methods, reason = "quick rejection for regula suppression prefix before reparsing")]
fn unjudged(norms: &[Configured], file: &SourceFile) -> Vec<String> {
    if !norms.iter().any(|configured| configured.left_out) {
        return Vec::new();
    }
    if file.tokens.is_empty() && file.text.contains("// regula:") {
        let reread = SourceFile::parse_in(&file.path, file.text.clone(), file.read_in());
        return crate::suppression::Suppressions::read(&reread)
            .unjudged(&reread, norms)
            .into_iter()
            .map(str::to_string)
            .collect();
    }
    crate::suppression::Suppressions::read(file).unjudged(file, norms).into_iter().map(str::to_string).collect()
}

#[derive(Default)]
struct Unjudged {
    count: usize,
    norms: std::collections::BTreeSet<String>,
}

impl Unjudged {
    fn add(&mut self, names: Vec<String>) {
        self.count += names.len();
        self.norms.extend(names);
    }

    fn clause(&self) -> String {
        if self.count == 0 {
            return String::new();
        }
        let mut norms: Vec<&str> = self.norms.iter().map(String::as_str).filter(|&norm| norm != "all").collect();
        if self.norms.contains("all") {
            norms.push("part of all");
        }
        format!("; {} suppressions not judged, as --only or --except left out {}", self.count, norms.join(", "))
    }
}

struct Entry {
    norm: String,
    severity: Severity,
    can_fix: bool,
    suppressed: bool,
}

struct ReportNorms {
    by_id: HashMap<&'static str, (usize, Option<usize>)>,
}

impl ReportNorms {
    fn new(norms: &[Configured]) -> Self {
        let mut next_rule = 0;
        let by_id = norms
            .iter()
            .enumerate()
            .map(|(index, configured)| {
                let rule = configured.listed.then(|| {
                    let rule = next_rule;
                    next_rule += 1;
                    rule
                });
                (configured.id(), (index, rule))
            })
            .collect();
        Self { by_id }
    }
}

#[derive(Clone, Copy)]
struct Shown<'a> {
    format: Format,
    suppressed: bool,
    url: bool,
    description: bool,
    fix: bool,
    generated: &'a [String],
    mode: LanguageMode,
}

impl<'a> Shown<'a> {
    fn of(parsed: &Arguments, config: &'a Config) -> Self {
        Self {
            format: parsed.format,
            suppressed: parsed.show_suppressed,
            url: parsed.show_url,
            description: parsed.show_description,
            fix: parsed.show_fix,
            generated: &config.generated,
            mode: config.language_mode,
        }
    }
}

fn load_one(path: &Path, relative: &str, shown: Shown<'_>, mode: LanguageMode) -> Load<Checked> {
    let text = read_text(path).map_err(|error| (USAGE, format!("regula: {error}")))?;
    Ok(load_text(path, relative, text, Shown { mode, ..shown }, true))
}

fn load_text(
    path: &Path,
    relative: &str,
    text: Result<String, String>,
    shown: Shown<'_>,
    on_disk: bool,
) -> Loaded<Checked> {
    match text {
        Ok(text) => Loaded::Parsed(parse_read(path, relative, text, shown.mode, on_disk)),
        Err(reason) => Loaded::Settled(undecodable(path, relative, reason, shown.mode, shown.format)),
    }
}

enum Early {
    Generated,
    Ran(Result<engine::Raw, String>, Vec<String>),
}

impl Prepared for Early {
    fn reads_index(&self) -> bool {
        matches!(self, Early::Ran(Ok(raw), _) if raw.has_queries())
    }

    fn asks_for_modules(&self, index: &Index) -> bool {
        matches!(self, Early::Ran(Ok(raw), _) if raw.asks_for_modules(index))
    }

    fn park(&self, file: &mut SourceFile) {
        if let Early::Ran(Ok(raw), _) = self
            && !raw.needs_tree()
        {
            file.park(raw.offsets());
        }
    }
}

fn early_check(norms: &[Configured], file: &mut SourceFile, generated: &[String], context_only: bool) -> Option<Early> {
    if crate::generated::is_generated(&file.text, generated) {
        file.release_tree();
        return Some(Early::Generated);
    }
    let raw = if context_only { engine::raw_context(norms, file)? } else { engine::raw_file(norms, file) };
    file.tests = crate::norms::TestScopes::default();
    let renamed = crate::suppression::renamed_warnings(file);
    if raw.as_ref().is_ok_and(|raw| !raw.needs_tree()) {
        file.release_tree();
    }
    Some(Early::Ran(raw, renamed))
}

enum Plan<'a> {
    Skip,
    Placed(engine::Placed<'a>, Vec<String>),
    Full,
}

fn plan<'a>(
    early: Option<Early>,
    file: &SourceFile,
    generated: &[String],
    scope: Scope<'a>,
) -> Result<Plan<'a>, String> {
    match early {
        Some(Early::Generated) => Ok(Plan::Skip),
        Some(Early::Ran(raw, renamed)) => {
            Ok(Plan::Placed(engine::Placed { raw: raw?, index: scope.index, slot: scope.slot }, renamed))
        }
        None if crate::generated::is_generated(&file.text, generated) => Ok(Plan::Skip),
        None => Ok(Plan::Full),
    }
}

fn check_source(
    norms: &[Configured],
    file: &SourceFile,
    shown: Shown<'_>,
    early: Option<Early>,
    scope: Scope<'_>,
) -> Result<Checked, Stop> {
    let relative = &file.path;
    let (placed, renamed) = match plan(early, file, shown.generated, scope) {
        Ok(Plan::Skip) => return Ok(Checked::default()),
        Ok(Plan::Placed(placed, renamed)) => (Some(placed), renamed),
        Ok(Plan::Full) => (None, crate::suppression::renamed_warnings(file)),
        Err(error) => {
            return Ok(Checked { failed: Some(format!("regula: {relative}: {error}")), ..Checked::default() });
        }
    };
    let file_unjudged = placed.as_ref().map(|placed| placed.raw.unjudged(file, norms));
    type Listed = (crate::norm::Finding, Option<Option<String>>);
    let found = if shown.suppressed {
        engine::check_file_keeping_suppressed(norms, file, placed).map(|(kept, suppressed)| {
            let mut all: Vec<_> = kept.into_iter().map(|finding| (finding, None)).collect();
            all.extend(suppressed.into_iter().map(|(finding, reason)| (finding, Some(reason))));
            all.sort_by(|(a, _), (b, _)| (a.start, &a.norm).cmp(&(b.start, &b.norm)));
            (Vec::new(), all)
        })
    } else {
        engine::check_file(norms, file, placed).map(|found| (found, Vec::<Listed>::new()))
    };
    let (kept, with_suppressions) = match found {
        Ok(found) => found,
        Err(error) => {
            return Ok(Checked { failed: Some(format!("regula: {relative}: {error}")), ..Checked::default() });
        }
    };
    let format = shown.format;
    let xcode_path = OnceCell::new();
    let mut checked = Checked::default();
    let found = kept.into_iter().map(|finding| (finding, None)).chain(with_suppressions);
    for (finding, suppressed) in found {
        // Variants preserve their worker's norm order and listed rules.
        let lookup = scope.report_norms.get_or_init(|| ReportNorms::new(norms));
        let (owner, rule_index) =
            lookup.by_id.get(finding.norm.as_str()).map_or((None, None), |&(index, rule)| (Some(&norms[index]), rule));
        let safety = owner.map(|configured| configured.autocorrect);
        let suggestion_safety = || match safety {
            Some(level @ (Autocorrect::Safe | Autocorrect::Unsafe)) => level,
            _ => owner.map_or(Autocorrect::None, |configured| configured.norm.autocorrect()),
        };
        let can_fix = !finding.fix.is_empty() && matches!(safety, Some(Autocorrect::Safe | Autocorrect::Unsafe));
        let marked = suppressed.as_ref().map(Option::as_deref);
        let url = owner.and_then(|configured| configured.url.as_deref());
        let line = match format {
            Format::Sarif => {
                let shown = report::SarifShown { fixable: can_fix, safety, rule_index, suppressed: marked };
                Some(report::sarif_result(file, &finding, &shown))
            }
            Format::Text => {
                let mut line = report::text_line(file, &finding, can_fix);
                report::append_suppressed(&mut line, marked);
                if let (true, Some(url)) = (shown.url, url) {
                    let _ = write!(line, " {url}");
                }
                if shown.fix {
                    report::append_fix_help(&mut line, file, &finding, suggestion_safety());
                }
                if let (true, Some(configured)) = (shown.description, owner) {
                    for part in configured.norm.description().split('\n') {
                        line.push_str("\n    ");
                        line.push_str(part);
                    }
                }
                Some(line)
            }
            Format::Json => Some(report::json_line(file, &finding, can_fix, safety, suggestion_safety(), marked, url)),
            Format::Xcode => {
                let path = xcode_path.get_or_init(|| report::xcode_path(file));
                let mut line = report::xcode_line(file, &finding, can_fix, path);
                report::append_suppressed(&mut line, marked);
                Some(line)
            }
            Format::Github => Some(report::github_line(file, &finding, can_fix, marked)),
            Format::Offenses => None,
        };
        checked.lines.extend(line);
        checked.findings.push(Entry {
            norm: finding.norm,
            severity: finding.severity,
            can_fix,
            suppressed: suppressed.is_some(),
        });
    }
    if file.has_errors() {
        mark_unreadable(&mut checked, file, format);
    }
    checked.unjudged = file_unjudged.unwrap_or_else(|| unjudged(norms, file));
    let renamed: Vec<String> = renamed.into_iter().map(|warning| format!("regula: {warning}")).collect();
    if !renamed.is_empty() {
        let notes = checked.note.take().into_iter().chain(renamed).collect::<Vec<_>>();
        checked.note = Some(notes.join("\n"));
    }
    Ok(checked)
}

fn sarif_listed(norms: &[Configured]) -> impl Iterator<Item = &Configured> {
    norms.iter().filter(|configured| configured.listed)
}

fn sarif_document(norms: &[Configured], results: &[String], notifications: &[String]) -> String {
    let rules: Vec<report::SarifRule> = sarif_listed(norms)
        .map(|configured| report::SarifRule {
            id: configured.norm.id(),
            description: configured.norm.description(),
            severity: configured.severity,
            help_uri: configured.url.as_deref(),
        })
        .collect();
    report::sarif_log(&rules, results, notifications)
}

fn check(config: &Config, norms: &[Configured], parsed: &Arguments) -> i32 {
    let shown = Shown::of(parsed, config);
    if let Some(path) = &parsed.stdin {
        return check_stdin(config, norms, parsed, path, shown);
    }
    let only = match named(config, parsed) {
        Ok(only) => only,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    let code = check_files(
        config,
        norms,
        parsed,
        Listing { produce: walked(config, only.as_ref()), only: only.as_ref() },
        |path, relative, mode| load_one(path, relative, shown, mode),
        |norms, file, early, index| check_source(norms, &file, shown, early, index),
        false,
    );
    if !parsed.report_unused_todo || !matches!(code, CLEAN | FINDINGS) {
        return code;
    }
    match report_unused_todo(config, parsed) {
        Ok(CLEAN) => code,
        Ok(found) => found,
        Err(found) => found,
    }
}

fn stdin_listing(config: &Config, selected: bool, location: PathBuf, relative: String) -> Box<Produce<'_>> {
    Box::new(move |emit| {
        if !selected {
            return Ok(Projects::default());
        }
        let mut seen = false;
        let projects = walked(config, None)(&mut |path, found, mode, handed| {
            seen |= found == relative;
            emit(path, found, mode, handed);
        })?;
        if !seen {
            let modes = engine::modes_outside_walk(config, &projects.packages, &[relative.as_str()]);
            emit(location, relative, modes[0], None);
        }
        Ok(projects)
    })
}

fn check_stdin(config: &Config, norms: &[Configured], parsed: &Arguments, path: &Path, shown: Shown<'_>) -> i32 {
    let mut bytes = Vec::new();
    if let Err(error) = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes) {
        eprintln!("regula: standard input: {error}");
        return USAGE;
    }
    let text = decode(bytes);
    let (location, relative) = match stdin_path(config, path) {
        Ok(found) => found,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    let notice = left_out_notice(config, &relative, false);
    let selected = notice.is_none();
    if let Some(notice) = notice {
        eprintln!("{notice}");
    }
    let only = Only::files(if selected { HashSet::from([relative.clone()]) } else { HashSet::new() });
    let listed = stdin_listing(config, selected, location, relative.clone());
    check_files(
        config,
        norms,
        parsed,
        Listing { produce: listed, only: Some(&only) },
        |location, found, mode| {
            if found == relative {
                Ok(load_text(location, found, text.clone(), Shown { mode, ..shown }, false))
            } else {
                load_one(location, found, shown, mode)
            }
        },
        |norms, file, early, index| check_source(norms, &file, shown, early, index),
        true,
    )
}

fn stdin_path(config: &Config, path: &Path) -> Result<(PathBuf, String), String> {
    let (absolute, root, relative) = locate(config, path)?;
    let relative = relative
        .ok_or_else(|| format!("--stdin {}: the path is outside the root {}", path.display(), root.display()))?;
    Ok((absolute, relative))
}

fn locate(config: &Config, path: &Path) -> Result<(PathBuf, PathBuf, Option<String>), String> {
    let root = std::fs::canonicalize(&config.root).map_err(|error| format!("{}: {error}", config.root.display()))?;
    let current = std::env::current_dir().map_err(|error| format!("the current directory: {error}"))?;
    let absolute = absolute_path(&current, path);
    let relative = absolute.strip_prefix(&root).ok().map(engine::slash_path);
    Ok((absolute, root, relative))
}

fn named_relatives(config: &Config, path: &Path) -> Result<Vec<String>, String> {
    let (_, root, located) = locate(config, path)?;
    let current = std::env::current_dir().map_err(|error| format!("the current directory: {error}"))?;
    let current = std::fs::canonicalize(&current).unwrap_or(current);
    let mut lexical = PathBuf::new();
    for component in current.join(path).components() {
        match component {
            std::path::Component::ParentDir => {
                lexical.pop();
            }
            std::path::Component::CurDir => {}
            other => lexical.push(other),
        }
    }
    let relative_to_root = |absolute: &Path| absolute.strip_prefix(&root).ok().map(engine::slash_path);
    let mut named: Vec<String> = Vec::new();
    for relative in [located, relative_to_root(&lexical)].into_iter().flatten() {
        if !named.contains(&relative) {
            named.push(relative);
        }
    }
    let real = std::fs::canonicalize(path).ok().as_deref().and_then(relative_to_root);
    let linked = real.as_ref().is_some_and(|real| !named.contains(real));
    let left_out = named.iter().any(|relative| config.exclude.iter().any(|glob| glob.matches(relative)));
    let mut relatives = named;
    if let Some(real) = real
        && !relatives.contains(&real)
        && !left_out
        && (config.follow_symlinks || !linked)
    {
        relatives.push(real);
    }
    Ok(relatives)
}

fn absolute_path(current: &Path, path: &Path) -> PathBuf {
    let mut absolute = PathBuf::new();
    for component in current.join(path).components() {
        match component {
            std::path::Component::ParentDir => {
                absolute.pop();
            }
            std::path::Component::CurDir => {}
            other => absolute.push(other),
        }
    }
    if let (Some(parent), Some(name)) = (absolute.parent(), absolute.file_name())
        && let Ok(parent) = std::fs::canonicalize(parent)
    {
        absolute = parent.join(name);
    }
    absolute
}

fn stdin_start(current: &Path, path: &Path) -> Option<PathBuf> {
    let directory = absolute_path(current, path).parent()?.to_path_buf();
    Config::find(None, &directory).is_some().then_some(directory)
}

fn withheld_note(limit: Option<usize>, reported: &BTreeMap<String, usize>) {
    let Some(limit) = limit else { return };
    let withheld: Vec<String> = reported
        .iter()
        .filter(|(_, count)| **count > limit)
        .map(|(norm, count)| format!("{norm} {}", count - limit))
        .collect();
    if !withheld.is_empty() {
        eprintln!("regula: --max-per-norm {limit} withheld findings: {}", withheld.join(", "));
    }
}

fn sdk_note() {
    let found = crate::sdk::take_unjudged();
    if found.is_empty() {
        return;
    }
    let places: usize = found.values().sum();
    let mut ordered: Vec<(&String, &usize)> = found.iter().collect();
    ordered.sort_by(|(a_id, a), (b_id, b)| b.cmp(a).then(a_id.cmp(b_id)));
    let list: Vec<String> = ordered.iter().map(|(norm, count)| format!("{norm} {count}")).collect();
    let (place, norms, were) = (
        if places == 1 { "place" } else { "places" },
        if found.len() == 1 { "norm" } else { "norms" },
        if places == 1 { "was" } else { "were" },
    );
    eprintln!(
        "regula: {places} {place} in {} {norms} {were} not judged because the SDK facts or the build settings were not available ({})",
        found.len(),
        list.join(", ")
    );
}

fn check_files(
    config: &Config,
    norms: &[Configured],
    parsed: &Arguments,
    listing: Listing<'_>,
    load: impl Fn(&PathBuf, &str, LanguageMode) -> Load<Checked> + Sync,
    work: impl Fn(&[Configured], SourceFile, Option<Early>, Scope<'_>) -> Result<Checked, Stop> + Sync,
    staged: bool,
) -> i32 {
    let generated = &config.generated;
    let passes = passes(load, |norms, file, context| early_check(norms, file, generated, context), work);
    // Keep the source available for suggestions on findings that settle after reading the index.
    let passes = if parsed.show_fix || parsed.format == Format::Json { passes } else { passes.parking() };
    let passes = if staged { passes.staged() } else { passes };
    let flush_each_file = std::io::IsTerminal::is_terminal(&std::io::stdout()) || config.lua_limits.can_stop_the_run();
    let mut out = std::io::BufWriter::with_capacity(1 << 16, std::io::stdout().lock());
    let (mut errors, mut warnings, mut fixable) = (0, 0, 0);
    let mut counts = (parsed.format == Format::Offenses).then(BTreeMap::new);
    let mut offending_files = 0;
    let mut failure = None;
    let mut failed_files = false;
    let mut sarif_results: Vec<String> = Vec::new();
    let mut sarif_notifications: Vec<String> = Vec::new();
    let mut reported: BTreeMap<String, usize> = BTreeMap::new();
    let mut left_unjudged = Unjudged::default();
    let Listing { produce, only } = listing;
    let listed = for_each_file(config, norms, parsed, produce, only, passes, |_, result| {
        let checked = match result {
            Ok(checked) => checked,
            Err((code, message)) => {
                let _ = out.flush();
                eprintln!("{message}");
                failure = Some(code);
                return false;
            }
        };
        if let Some(message) = checked.failed {
            let _ = out.flush();
            eprintln!("{message}");
            failed_files = true;
            return true;
        }
        sarif_notifications.extend(checked.notification);
        left_unjudged.add(checked.unjudged);
        if checked.unreadable {
            errors += 1;
        }
        if counts.is_some() && checked.findings.iter().any(|entry| !entry.suppressed) {
            offending_files += 1;
        }
        for (index, line) in checked.lines.into_iter().enumerate() {
            if let (Some(limit), Some(entry)) = (parsed.max_per_norm, checked.findings.get(index))
                && !entry.suppressed
            {
                let reported = reported.entry(entry.norm.clone()).or_insert(0);
                *reported += 1;
                if *reported > limit {
                    continue;
                }
            }
            if parsed.format == Format::Sarif {
                sarif_results.push(line);
            } else {
                let _ = writeln!(out, "{line}");
            }
        }
        for Entry { norm, severity, can_fix, suppressed } in checked.findings {
            if suppressed {
                continue;
            }
            if let Some(counts) = &mut counts {
                *counts.entry(norm).or_default() += 1;
            }
            match severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Info => {}
            }
            if can_fix {
                fixable += 1;
            }
        }
        if let Some(note) = checked.note {
            let _ = out.flush();
            eprintln!("{note}");
        }
        if flush_each_file && !out.buffer().is_empty() {
            let _ = out.flush();
        }
        true
    });
    let _ = out.flush();
    let listed = match listed {
        Ok(listed) => listed,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    if let Some(code) = failure {
        return code;
    }
    let began = crate::stages::begin();
    for hit in config.lua_limits.take_hits() {
        errors += 1;
        match parsed.format {
            Format::Json => {
                let _ = writeln!(out, "{}", report::json_limit_line(&hit));
            }
            Format::Sarif => sarif_notifications.push(report::sarif_limit_notification(&hit)),
            _ => eprintln!("{}", hit.line()),
        }
    }
    let _ = out.flush();
    withheld_note(parsed.max_per_norm, &reported);
    sdk_note();
    if parsed.format == Format::Text {
        let _ = writeln!(
            out,
            "{listed} files, {errors} errors, {warnings} warnings, {fixable} fixable{}",
            left_unjudged.clause()
        );
    }
    if parsed.format == Format::Sarif {
        let _ = writeln!(out, "{}", sarif_document(norms, &sarif_results, &sarif_notifications));
    }
    if let Some(counts) = counts {
        let _ = write!(out, "{}", offense_counts(norms, &counts, offending_files));
    }
    let _ = out.flush();
    crate::stages::end(Stage::Output, began);
    print_timings(parsed);
    if failed_files {
        return FAILED;
    }
    fails(parsed.fail_level, errors, warnings)
}

fn docs(norms: &[Configured], parsed: &Arguments) -> i32 {
    let Some(directory) = &parsed.out else { return USAGE };
    let reference = crate::docs::Reference {
        commands: COMMANDS
            .iter()
            .map(|(_, usage, description)| (*usage, description.replace("\n        ", "\n")))
            .collect(),
        options: OPTIONS,
        notes: NOTES,
    };
    let page = crate::docs::render(&reference, norms);
    let written = std::fs::create_dir_all(directory).and_then(|()| std::fs::write(directory.join("index.html"), page));
    if let Err(error) = written {
        eprintln!("regula: {}: {error}", directory.display());
        return USAGE;
    }
    println!("{}", directory.join("index.html").display());
    CLEAN
}

fn limit_reports(config: &Config) -> usize {
    let hits = config.lua_limits.take_hits();
    for hit in &hits {
        eprintln!("{}", hit.line());
    }
    hits.len()
}

fn offense_counts(norms: &[Configured], counts: &BTreeMap<String, usize>, offending_files: usize) -> String {
    let total: usize = counts.values().sum();
    let width = total.to_string().len() + 2;
    let mut ordered: Vec<(&String, &usize)> = counts.iter().collect();
    ordered.sort_by(|(a_id, a), (b_id, b)| b.cmp(a).then(a_id.cmp(b_id)));
    let mut out = String::from("\n");
    for (id, count) in ordered {
        let fix = norms.iter().find(|configured| configured.norm.id() == id.as_str()).map(|c| c.autocorrect);
        let marker = match fix {
            Some(Autocorrect::Safe) => " [Safe Correctable]",
            Some(Autocorrect::Unsafe) => " [Unsafe Correctable]",
            _ => "",
        };
        let _ = writeln!(out, "{:<width$}{id}{marker}", count.to_string());
    }
    let noun = if offending_files == 1 { "file" } else { "files" };
    let _ = writeln!(out, "--\n{total}  Total in {offending_files} {noun}\n");
    out
}

fn gather(
    config: &Config,
    norms: &[Configured],
    parsed: &Arguments,
) -> Result<(usize, BTreeMap<String, todo::Offenses>), i32> {
    let mut offenses: BTreeMap<String, todo::Offenses> = BTreeMap::new();
    let mut failure = None;
    let generated = &config.generated;
    let load = |path: &PathBuf, relative: &str, mode: LanguageMode| {
        let text = read_text(path).map_err(|error| (USAGE, format!("regula: {error}")))?;
        let text = match text {
            Ok(text) => text,
            Err(error) => {
                let reason = if error == source_size_error() { &error } else { "the file is not valid UTF-8" };
                eprintln!("regula: {relative}: {reason}, so it is left out of the todo");
                return Ok(Loaded::Settled(Vec::new()));
            }
        };
        Ok(Loaded::Parsed(Box::new(SourceFile::read_from(path, relative, text, mode))))
    };
    let work = |norms: &[Configured], file: SourceFile, early: Option<Early>, scope: Scope<'_>| {
        let failed = |error: String| (FAILED, format!("regula: {}: {error}", file.path));
        let findings = match plan(early, &file, generated, scope).map_err(failed)? {
            Plan::Skip => return Ok(Vec::new()),
            Plan::Placed(placed, _) => engine::check_file(norms, &file, Some(placed)),
            Plan::Full => engine::check_file(norms, &file, None),
        };
        let findings = findings.map_err(failed)?;
        Ok(findings.into_iter().map(|finding| (finding.norm, finding.measured)).collect::<Vec<_>>())
    };
    let only = named(config, parsed).map_err(|error| {
        eprintln!("regula: {error}");
        USAGE
    })?;
    let listed = for_each_file(
        config,
        norms,
        parsed,
        walked(config, only.as_ref()),
        only.as_ref(),
        passes(load, |norms, file, context| early_check(norms, file, generated, context), work).parking(),
        |relative, result| match result {
            Ok(found) => {
                for (norm, measured) in found {
                    offenses.entry(norm).or_default().add(relative, &measured);
                }
                true
            }
            Err((code, message)) => {
                eprintln!("{message}");
                failure = Some(code);
                false
            }
        },
    );
    limit_reports(config);
    sdk_note();
    let listed = listed.map_err(|error| {
        eprintln!("regula: {error}");
        USAGE
    })?;
    match failure {
        Some(code) => Err(code),
        None => Ok((listed, offenses)),
    }
}

fn report_unused_todo(config: &Config, parsed: &Arguments) -> Result<i32, i32> {
    let Some(config_file) = config.file.as_deref() else { return Ok(CLEAN) };
    let todo_file = config_file.parent().unwrap_or(Path::new("")).join(todo::FILE_NAME);
    if !todo_file.is_file() {
        return Ok(CLEAN);
    }
    let failed = |error: String| {
        eprintln!("regula: {error}");
        USAGE
    };
    let text =
        std::fs::read_to_string(&todo_file).map_err(|error| failed(format!("{}: {error}", todo_file.display())))?;
    let table: toml::Table =
        toml::from_str(&text).map_err(|error| failed(format!("{}: {error}", todo_file.display())))?;
    let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut base = Config::load_skipping(Some(config_file), &start, Some(&todo_file)).map_err(failed)?;
    if parsed.pending.is_some() {
        base.pending_norms = parsed.pending;
    }
    let mut norms = engine::norms(&mut base).map_err(failed)?;
    select(&mut norms, &parsed.only, &parsed.except).map_err(failed)?;
    let (_, seen) = gather(&base, &norms, parsed)?;
    let unused = todo::unused(&table, &seen, &norms);
    if unused.is_empty() {
        return Ok(CLEAN);
    }
    let noun = if unused.len() == 1 { "entry" } else { "entries" };
    eprintln!("regula: {} unused {noun} in {}; remove them:", unused.len(), todo_file.display());
    for entry in unused {
        eprintln!("  {entry}");
    }
    Ok(FINDINGS)
}

fn write_todo(config: &Config, norms: &[Configured], parsed: &Arguments, config_file: &Path, todo_file: &Path) -> i32 {
    let (listed, offenses) = match gather(config, norms, parsed) {
        Ok(gathered) => gathered,
        Err(code) => return code,
    };
    let mut command = "regula todo".to_string();
    match parsed.pending {
        Some(true) => command.push_str(" --enable-pending"),
        Some(false) => command.push_str(" --disable-pending"),
        None => {}
    }
    if let Some(option) = &parsed.exclude_limit_option {
        command.push(' ');
        command.push_str(option);
    }
    if parsed.exclude_only {
        command.push_str(" --exclude-only");
    }
    let (text, warnings) = todo::render(&offenses, norms, config, parsed.exclude_limit, parsed.exclude_only, &command);
    for warning in warnings {
        eprintln!("regula: {warning}");
    }
    if let Err(error) = write_atomically(todo_file, &text) {
        eprintln!("regula: {}: {error}", todo_file.display());
        return FAILED;
    }
    println!("Created {}.", todo_file.display());
    let existing = if config_file.is_file() {
        match std::fs::read_to_string(config_file) {
            Ok(text) => Some(text),
            Err(error) => {
                eprintln!("regula: {}: {error}", config_file.display());
                return FAILED;
            }
        }
    } else {
        None
    };
    let updated = match existing.as_deref().map(todo::add_inheritance) {
        None => Some(format!("inherit = [\"{}\"]\n", todo::FILE_NAME)),
        Some(Ok(updated)) => updated,
        Some(Err(error)) => {
            eprintln!("regula: {}: {error}", config_file.display());
            return FAILED;
        }
    };
    if let Some(updated) = updated {
        if let Err(error) = write_atomically(config_file, &updated) {
            eprintln!("regula: {}: {error}", config_file.display());
            return FAILED;
        }
        println!("Added inheritance from `{}` in `{}`.", todo::FILE_NAME, config_file.display());
    }
    let total: usize = offenses.values().map(|found| found.count).sum();
    println!("{listed} files, {total} findings shelved under {} norms", offenses.len());
    CLEAN
}

fn unknown_norm(norms: &[Configured], id: &str) -> Result<(), String> {
    let ids = || norms.iter().map(Configured::id);
    if ids().any(|known| known == id) {
        return Ok(());
    }
    Err(format!("no norm named {id}{}", crate::suggest::did_you_mean(id, ids())))
}

fn known_norms(norms: &[Configured], ids: &[String]) -> Result<(), i32> {
    for id in ids {
        if let Err(error) = unknown_norm(norms, id) {
            eprintln!("regula: {error}");
            return Err(USAGE);
        }
    }
    Ok(())
}

fn show_json(norms: &[Configured], ids: &[String]) -> i32 {
    if let Err(code) = known_norms(norms, ids) {
        return code;
    }
    let shown: Vec<String> = norms
        .iter()
        .filter(|configured| ids.iter().any(|id| id == configured.norm.id()))
        .map(report::explain_json)
        .collect();
    println!("[{}]", shown.join(","));
    CLEAN
}

fn show(config: &Config, norms: &[Configured], ids: &[String]) -> i32 {
    if let Err(code) = known_norms(norms, ids) {
        return code;
    }
    let mut out = String::new();
    for configured in norms.iter().filter(|configured| ids.iter().any(|id| id == configured.norm.id())) {
        let norm = configured.norm.as_ref();
        let written = match norm.profile() {
            Profile::BuiltIn => format!("built-in/{}", norm.source().name()),
            Profile::Lua => "lua".to_string(),
        };
        let fix = match configured.autocorrect {
            Autocorrect::None => "none".to_string(),
            Autocorrect::Safe => "safe (regula fix)".to_string(),
            Autocorrect::Unsafe => "unsafe (regula fix --unsafe)".to_string(),
        };
        let string = |text: &str| todo::value(&toml::Value::String(text.to_string()));
        let patterns = |globs: &[crate::glob::Glob]| {
            format!("[{}]", globs.iter().map(|glob| string(&glob.pattern)).collect::<Vec<_>>().join(", "))
        };
        let id = norm.id();
        let from = |key: &str, joined: &str| {
            config.origin(&format!("norms.{id}.{key}")).map_or_default(|file| format!("{joined}from {file}"))
        };
        let group = norm.group().map(Group::name);
        let from_group = |key: &str, joined: &str| {
            let group = group?;
            config.origin(&format!("groups.{group}.{key}")).map(|file| format!("{joined}from {file} (groups.{group})"))
        };
        let _ = writeln!(out, "# {}", norm.description());
        let _ = writeln!(out, "# Written: {written}. Group: {}. Fix: {fix}.", group.unwrap_or("none"));
        for reference in norm.references() {
            let _ = writeln!(out, "# Reference: {reference}");
        }
        for problem in norm.known_problems() {
            let _ = writeln!(out, "# Known problem: {problem}");
        }
        if configured.undecided {
            out.push_str("# Pending: off until the configuration decides on it.\n");
        }
        let _ = writeln!(out, "[norms.{id}]");
        let enabled_from = match config.origin(&format!("norms.{id}.enabled")) {
            Some(file) => format!(" # from {file}"),
            None if from_group("enabled", "").is_some() => from_group("enabled", " # ").unwrap_or_default(),
            None if norm.pending() && config.pending_norms.is_some() => {
                config.origin("pending_norms").map_or_default(|file| format!(" # from {file} (pending_norms)"))
            }
            None => String::new(),
        };
        let severity_from = config
            .origin(&format!("norms.{id}.severity"))
            .map(|file| format!("; from {file}"))
            .or_else(|| from_group("severity", "; "))
            .unwrap_or_default();
        let _ = writeln!(out, "enabled = {}{enabled_from}", configured.enabled);
        let _ = writeln!(
            out,
            "severity = {}{}{}",
            string(configured.severity.name()),
            if configured.severity == norm.default_severity() {
                " # default".to_string()
            } else {
                format!(" # default {}", string(norm.default_severity().name()))
            },
            severity_from
        );
        if configured.autocorrect != norm.autocorrect() {
            let _ = writeln!(
                out,
                "fix = {} # default {}{}",
                string(configured.autocorrect.name()),
                string(norm.autocorrect().name()),
                from("fix", "; ")
            );
        }
        if !configured.include.is_empty() {
            let _ = writeln!(out, "include = {}{}", patterns(&configured.include), from("include", " # "));
        }
        if !configured.exclude.is_empty() {
            let _ = writeln!(out, "exclude = {}{}", patterns(&configured.exclude), from("exclude", " # "));
        }
        let entries = crate::norm::option_entries(norm.options());
        for entry in &entries {
            let key = entry.name;
            match configured.options.values.get(key) {
                Some(value) if value != &entry.default => {
                    let (value, default) = (todo::value(value), todo::value(&entry.default));
                    let _ = writeln!(out, "{key} = {value} # default {default}{}", from(key, "; "));
                }
                _ => {
                    let _ = writeln!(out, "{key} = {} # default{}", todo::value(&entry.default), from(key, "; "));
                }
            }
        }
        let declared = norm.declared_options().unwrap_or_default();
        for option in &declared {
            let kind = option.kind.map_or("any", Kind::name);
            match configured.options.values.get(&option.name) {
                Some(value) => {
                    let _ =
                        writeln!(out, "{} = {} # {kind}{}", option.name, todo::value(value), from(&option.name, "; "));
                }
                None => {
                    let _ = writeln!(out, "# {} = ... # {kind}, no default", option.name);
                }
            }
        }
        for (key, value) in configured.options.values.iter().filter(|(key, _)| {
            !entries.iter().any(|entry| entry.name == key.as_str())
                && !declared.iter().any(|option| &option.name == *key)
        }) {
            let _ = writeln!(out, "{key} = {}{}", todo::value(value), from(key, " # "));
        }
        for (index, entry) in config.overrides.iter().enumerate() {
            if let Some((name, settings)) =
                norm.group().and_then(|group| Some((group.name(), entry.groups.get(&group)?)))
            {
                let mut changed: Vec<String> = Vec::new();
                changed.extend(settings.enabled.map(|enabled| format!("enabled = {enabled}")));
                changed.extend(settings.severity.map(|severity| format!("severity = {}", string(severity.name()))));
                let _ = writeln!(
                    out,
                    "# overrides[{index}] for {}: groups.{name} {}",
                    patterns(&entry.files),
                    changed.join(", ")
                );
            }
            let Some(settings) = entry.norms.get(id) else { continue };
            let mut changed: Vec<String> = Vec::new();
            changed.extend(settings.enabled.map(|enabled| format!("enabled = {enabled}")));
            changed.extend(settings.severity.map(|severity| format!("severity = {}", string(severity.name()))));
            changed.extend(settings.fix.map(|fix| format!("fix = {}", string(fix.name()))));
            changed
                .extend(settings.options.values.iter().map(|(key, value)| format!("{key} = {}", todo::value(value))));
            let _ = writeln!(out, "# overrides[{index}] for {}: {}", patterns(&entry.files), changed.join(", "));
        }
        let examples = norm.examples();
        let mut section = |title: &str, sources: Vec<String>| {
            for source in sources {
                let _ = writeln!(out, "#\n# {title}:");
                for line in source.trim_end_matches('\n').lines() {
                    out.push_str(&format!("#   {line}\n").replace("#   \n", "#\n"));
                }
            }
        };
        section("Good", examples.valid.clone());
        section("Bad", examples.invalid.clone());
        section(
            "Fixed",
            examples
                .fixed
                .iter()
                .map(|(input, output)| format!("{}\n-- becomes --\n{}", input.trim_end_matches('\n'), output))
                .collect(),
        );
        for (set, variant) in &norm.style_examples() {
            let label = set.iter().map(|(key, value)| format!("{key} = {}", todo::value(value))).collect::<Vec<_>>();
            let label = label.join(", ");
            section(&format!("Good with {label}"), variant.valid.clone());
            section(&format!("Bad with {label}"), variant.invalid.clone());
        }
        out.push('\n');
    }
    print!("{out}");
    CLEAN
}

fn fails(level: Severity, errors: usize, warnings: usize) -> i32 {
    let failing = match level {
        Severity::Error => errors,
        Severity::Warning | Severity::Info => errors + warnings,
    };
    if failing > 0 { FINDINGS } else { CLEAN }
}

fn print_timings(parsed: &Arguments) {
    if let Some(timings) = &parsed.timings {
        eprint!("{}{}", crate::stages::table(), timings.table());
    }
}

fn list(norms: &[Configured]) -> i32 {
    println!(
        "{:<32} {:<19} {:<12} {:<5} {:<8} {:<7} DESCRIPTION",
        "NORM", "WRITTEN", "GROUP", "STATE", "SEVERITY", "FIX"
    );
    for configured in norms {
        let written = match configured.norm.profile() {
            Profile::BuiltIn => format!("built-in/{}", configured.norm.source().name()),
            Profile::Lua => "lua".to_string(),
        };
        println!(
            "{:<32} {:<19} {:<12} {:<5} {:<8} {:<7} {}",
            configured.norm.id(),
            written,
            configured.norm.group().map_or("-", Group::name),
            if configured.undecided {
                "pend"
            } else if configured.enabled {
                "on"
            } else {
                "off"
            },
            configured.severity.name(),
            configured.autocorrect.name(),
            configured.norm.description()
        );
    }
    CLEAN
}

fn test(config: &Config, norms: &[Configured], parsed: &Arguments) -> i32 {
    let named: Vec<&String> = parsed.rest.iter().chain(&parsed.only).collect();
    if let Err(code) = known_norms(norms, &parsed.rest)
        .and_then(|()| known_norms(norms, &parsed.only))
        .and_then(|()| known_norms(norms, &parsed.except))
    {
        return code;
    }
    let mut failed = 0;
    let mut ran = 0;
    for configured in norms.iter().filter(|configured| {
        let id = configured.norm.id();
        (named.is_empty() || named.iter().any(|name| *name == id)) && !parsed.except.iter().any(|name| name == id)
    }) {
        ran += 1;
        let mut problems = engine::test_norm(configured);
        for hit in config.lua_limits.take_hits() {
            eprintln!("{}", hit.line());
            problems.push(format!("an example of {} was stopped: {}", hit.file, hit.message()));
        }
        let examples = configured.norm.examples();
        let count = examples.valid.len()
            + examples.invalid.len()
            + examples.fixed.len()
            + configured
                .norm
                .style_examples()
                .iter()
                .map(|(_, more)| more.valid.len() + more.invalid.len())
                .sum::<usize>();
        let id = configured.norm.id();
        if count == 0 {
            println!("FAIL {id} has no examples");
            failed += 1;
        } else if problems.is_empty() {
            println!("PASS {id} ({count} examples)");
        } else {
            failed += 1;
            println!("FAIL {id}");
            for problem in problems {
                println!("  {}", problem.replace('\n', "\n  "));
            }
        }
    }
    limit_reports(config);
    println!("{ran} norms, {} passed, {failed} failed", ran - failed);
    if failed > 0 { FINDINGS } else { CLEAN }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod regressions {
    use super::*;

    const SHARED_TEST_TARGETS: &str = r#"{
        objects = {
            UI = {isa = PBXFileSystemSynchronizedRootGroup; path = UITests; sourceTree = "<group>"; };
            XCUI = {isa = PBXFileSystemSynchronizedRootGroup; path = XCUITests; sourceTree = "<group>"; };
            SH = {isa = PBXFileSystemSynchronizedRootGroup; path = Shared; sourceTree = "<group>"; };
            G0 = {isa = PBXGroup; children = (UI, XCUI, SH, ); sourceTree = "<group>"; };
            T1 = {isa = PBXNativeTarget; name = UITests; fileSystemSynchronizedGroups = (UI, SH, ); };
            T2 = {isa = PBXNativeTarget; name = XCUITests; fileSystemSynchronizedGroups = (XCUI, SH, ); };
            P0 = {isa = PBXProject; mainGroup = G0; targets = (T1, T2, ); };
        };
        rootObject = P0;
    }"#;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("regula-cli-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn shared_xcode_sources_resolve_in_each_target() {
        shared_sources_resolve("project.pbxproj", SHARED_TEST_TARGETS);
    }

    #[test]
    fn shared_xcproj_sources_resolve_in_each_target() {
        shared_sources_resolve(
            "project.xcproj",
            r#"{
            "files": [
                {"kind": "folder", "path": "UITests", "target-membership": ["UITests"]},
                {"kind": "folder", "path": "XCUITests", "target-membership": ["XCUITests"]},
                {"kind": "folder", "path": "Shared", "target-membership": ["UITests", "XCUITests"]},
            ],
            "targets": [{"name": "UITests"}, {"name": "XCUITests"}],
        }"#,
        );
    }

    fn shared_sources_resolve(filename: &str, fixture: &str) {
        use crate::module::Query;

        let root = scratch(&format!("shared-targets-{filename}"));
        let manifest = root.join("App.xcodeproj").join(filename);
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(&manifest, fixture).unwrap();
        let files = [
            (
                "UITests/HistoryTests.swift",
                "class HistoryTests: SharedBase { func uiOnly() {} }\nclass TargetBase: XCTestCase {}",
            ),
            (
                "XCUITests/HistoryTests.swift",
                "class HistoryTests: SharedBase { func xcuiOnly() {} }\nclass TargetBase {}",
            ),
            ("Shared/AccessibilityIdentifiers.swift", "class SharedBase: TargetBase { func shared() {} }"),
        ];
        let entries = files
            .iter()
            .map(|&(path, source)| (path, Declared::of(&SourceFile::parse(path, source.to_string()))))
            .collect();
        let projects = Projects {
            manifests: vec![engine::Manifest { path: manifest, directory: String::new(), text: None }],
            ..Projects::default()
        };
        let setup = IndexProjects { seed: &Seed::default(), seeded_package: false, projects, jobs: 1 };
        let index = build_index(setup, entries, None, |_| Vec::new(), |_| true);
        std::fs::remove_dir_all(&root).unwrap();

        let has = |slot, owner: &str, member: &str| {
            index.answers(&Query::HasMember(owner.to_string(), member.to_string()), slot)
        };
        let not_test_case = |slot, class: &str| index.answers(&Query::NotTestCase(class.to_string()), slot);
        let ui = index.targets_at(0)[0];
        let xcui = index.targets_at(1)[0];
        assert_ne!(ui, xcui);
        assert_eq!(index.targets_at(2), [ui, xcui]);
        assert!(has(0, "HistoryTests", "uiOnly"));
        assert!(!has(0, "HistoryTests", "xcuiOnly"));
        assert!(has(1, "HistoryTests", "xcuiOnly"));
        assert!(!has(1, "HistoryTests", "uiOnly"));
        assert!(has(0, "SharedBase", "shared"));
        assert!(has(1, "SharedBase", "shared"));
        assert!(has(2, "HistoryTests", "uiOnly"));
        assert!(has(2, "HistoryTests", "xcuiOnly"));
        assert!(!not_test_case(0, "HistoryTests"));
        assert!(not_test_case(1, "HistoryTests"));
        assert!(not_test_case(2, "SharedBase"));
        assert!(index.answers(&Query::Not(Box::new(Query::NotTestCase("SharedBase".to_string()))), 2));
    }

    #[test]
    fn shared_xcode_sources_suppress_pending_findings_in_both_job_modes() {
        let root = scratch("shared-target-pending");
        for (path, text) in [
            ("App.xcodeproj/project.pbxproj", SHARED_TEST_TARGETS),
            ("regula.toml", ""),
            ("UITests/Bool.swift", "struct Bool {}\n"),
            ("Shared/AccessibilityIdentifiers.swift", "let flag: Bool\n"),
            ("XCUITests/Only.swift", "let otherFlag: Bool\n"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let config = root.join("regula.toml");
        let check = |jobs, path| {
            let path = root.join(path);
            let args = [
                "check",
                "--config",
                config.to_str().unwrap(),
                "--jobs",
                jobs,
                "--fail-level",
                "warning",
                "--only",
                "bool-name-prefix",
                path.to_str().unwrap(),
            ];
            run(&args.map(str::to_string))
        };
        for jobs in ["1", "4"] {
            assert_eq!(check(jobs, "Shared/AccessibilityIdentifiers.swift"), CLEAN);
            assert_eq!(check(jobs, "XCUITests/Only.swift"), FINDINGS);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn run_clears_a_previous_panic() {
        PANICKED.store(true, std::sync::atomic::Ordering::Relaxed);

        assert_eq!(run(&[]), USAGE);
    }

    #[test]
    fn only_excludes_paths_while_the_changed_list_is_pending() {
        let answer = Arc::new(OnceLock::new());
        let files = Changed { asked: Mutex::new(None), answer: Arc::clone(&answer) };
        let only = Only { files: Some(files), under: Some(vec!["Sources/App".to_string()]) };

        assert!(only.excludes("Sources/Apple/Removed.swift"));
        assert!(!only.excludes("Sources/App/Changed.swift"));
        assert!(only.pending());

        answer.set(Ok(HashSet::from(["Sources/App/Changed.swift".to_string()]))).unwrap();
        assert!(only.excludes("Sources/App/Unchanged.swift"));
        assert!(!only.excludes("Sources/App/Changed.swift"));
    }

    #[test]
    fn fix_diff_reports_failure_for_a_parse_error() {
        let root = scratch("diff-parse-error");
        let config = root.join("regula.toml");
        let file = root.join("Invalid.swift");
        let source = "let value = (\n";
        std::fs::write(&config, "builtins = false\n").unwrap();
        std::fs::write(&file, source).unwrap();
        let args = ["fix", "--diff", "--config", config.to_str().unwrap(), file.to_str().unwrap()].map(str::to_string);

        let code = run(&args);

        let after = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(code, FINDINGS);
        assert_eq!(after, source);
    }

    #[test]
    fn atomic_writes_can_share_a_target_without_sharing_a_temp_file() {
        let root = scratch("atomic-concurrent");
        let path = root.join("Source.txt");
        let old_temporary = path.with_extension("swift.regula-tmp");
        std::fs::write(&path, "original").unwrap();
        std::fs::write(&old_temporary, "unrelated").unwrap();
        let contents: Vec<_> = (0..8).map(|number| format!("writer {number}\n").repeat(4096)).collect();
        let start = std::sync::Barrier::new(contents.len());

        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = contents
                .iter()
                .map(|text| {
                    let (start, path) = (&start, &path);
                    scope.spawn(move || {
                        start.wait();
                        write_atomically(path, text)
                    })
                })
                .collect();
            handles.into_iter().map(|handle| handle.join().unwrap()).collect::<std::io::Result<Vec<_>>>()
        });

        let final_text = std::fs::read_to_string(&path).unwrap();
        let unrelated = std::fs::read_to_string(&old_temporary);
        let entries = std::fs::read_dir(&root).unwrap().count();
        std::fs::remove_dir_all(root).unwrap();
        assert!(results.is_ok(), "{results:?}");
        assert!(contents.contains(&final_text));
        assert_eq!(unrelated.unwrap(), "unrelated");
        assert_eq!(entries, 2);
    }

    #[test]
    fn atomic_write_removes_the_temp_file_after_a_failed_rename() {
        let root = scratch("atomic-rename-error");
        let directory = root.join("Target.swift");
        std::fs::create_dir(&directory).unwrap();

        let result = write_atomically(&directory, "updated");

        let entries: Vec<_> = std::fs::read_dir(&root).unwrap().map(|entry| entry.unwrap().path()).collect();
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err());
        assert_eq!(entries, [directory]);
    }
}
