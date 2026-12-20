#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

use regula::config::Config;
use regula::engine;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const BATCH_SIZE: usize = 512;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("regula-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("creates temporary test directory");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Deserialize)]
struct ExplainedNorm {
    id: String,
    examples: ExplainedExamples,
}

#[derive(Deserialize)]
struct ExplainedExamples {
    good: Vec<String>,
    bad: Vec<String>,
    fixed: Vec<ExplainedFixed>,
}

#[derive(Deserialize)]
struct ExplainedFixed {
    input: String,
    output: String,
}

#[derive(Debug, Clone)]
struct Origin {
    norm_id: String,
    kind: String,
}

struct UniqueSnippet {
    file_name: String,
    code: String,
    origins: Vec<Origin>,
}

struct Swiftc {
    args: Vec<&'static str>,
}

impl Swiftc {
    fn detect(temp_root: &Path) -> Option<Self> {
        match Command::new("swiftc").arg("--version").output() {
            Ok(output) if output.status.success() => {}
            Ok(output) => {
                panic!("swiftc --version exited with {}: {}", output.status, String::from_utf8_lossy(&output.stderr));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let required = cfg!(target_os = "macos") || std::env::var_os("REGULA_REQUIRE_SWIFTC").is_some();
                assert!(
                    !required,
                    "swiftc is required on macOS or when REGULA_REQUIRE_SWIFTC is set, but was not found in PATH"
                );
                eprintln!("skipping norm example swiftc validation: swiftc not found in PATH");
                return None;
            }
            Err(error) => panic!("failed to invoke swiftc --version: {error}"),
        }

        let probe_dir = temp_root.join("probe");
        let probe_cache = probe_dir.join("module-cache");
        fs::create_dir_all(&probe_cache).expect("creates probe directory");
        let probe_file = probe_dir.join("probe.swift");
        fs::write(&probe_file, "let _ = 1\n").expect("writes probe Swift file");

        let candidates: &[&[&'static str]] = &[
            &["-frontend", "-parse", "-swift-version", "6"],
            &["-frontend", "-parse", "-swift-version", "5", "-enable-bare-slash-regex"],
            &["-parse", "-swift-version", "6"],
            &["-parse"],
        ];

        for candidate in candidates {
            let output = Command::new("swiftc")
                .args(*candidate)
                .arg("-module-cache-path")
                .arg(&probe_cache)
                .arg(&probe_file)
                .output()
                .expect("runs swiftc probe");
            if output.status.success() {
                return Some(Self { args: candidate.to_vec() });
            }
        }

        panic!("swiftc is present in PATH, but none of the supported -parse invocations succeeded on a trivial file");
    }

    fn run(&self, cwd: &Path, module_cache: &Path, files: &[String]) -> std::process::Output {
        Command::new("swiftc")
            .args(&self.args)
            .arg("-module-cache-path")
            .arg(module_cache)
            .args(files)
            .current_dir(cwd)
            .output()
            .expect("runs swiftc")
    }
}

#[expect(clippy::disallowed_methods, reason = "matches engine::split_marks caret annotation syntax (`^` / `^{}`)")]
fn strip_marks(source: &str) -> String {
    let mut code = String::with_capacity(source.len());
    let mut line = 0;
    for text in source.split_inclusive('\n') {
        let body = text.trim_end_matches(['\n', '\r']);
        let indent = body.len() - body.trim_start().len();
        let rest = &body[indent..];
        let carets = rest.len() - rest.trim_start_matches('^').len();
        let after = match rest.strip_prefix("^{}") {
            Some(after) => after,
            None => &rest[carets..],
        };
        let marked = line > 0 && carets > 0 && (after.is_empty() || after.starts_with(' '));
        if !marked {
            code.push_str(text);
            line += 1;
        }
    }
    code
}

#[expect(
    clippy::disallowed_methods,
    reason = "parses regula's own `explain` text format (`[norms.<id>]`, `# Good with ...:`, `#   <code>`)"
)]
fn extract_style_examples(explain_text: &str) -> Vec<(Origin, String)> {
    let mut extracted = Vec::new();
    let mut current_norm: Option<String> = None;
    let mut current_section: Option<(bool, String)> = None;
    let mut section_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut buffer: Vec<&str> = Vec::new();
    let mut pending_blanks: usize = 0;

    let flush = |current_norm: &Option<String>,
                 current_section: &mut Option<(bool, String)>,
                 buffer: &mut Vec<&str>,
                 pending_blanks: &mut usize,
                 section_counts: &mut BTreeMap<(String, String), usize>,
                 extracted: &mut Vec<(Origin, String)>| {
        if let (Some(norm_id), Some((is_bad, title))) = (current_norm.as_ref(), current_section.take()) {
            let count = section_counts.entry((norm_id.clone(), title.clone())).or_insert(0);
            let index = *count;
            *count += 1;
            let raw = buffer.join("\n");
            let code = if is_bad { strip_marks(&raw) } else { raw };
            let prefix = if is_bad { "style_bad" } else { "style_good" };
            extracted.push((Origin { norm_id: norm_id.clone(), kind: format!("{prefix}({title})[{index}]") }, code));
        }
        buffer.clear();
        *pending_blanks = 0;
    };

    for line in explain_text.lines() {
        if let Some(rest) = line.strip_prefix("[norms.")
            && let Some(id) = rest.strip_suffix(']')
        {
            flush(
                &current_norm,
                &mut current_section,
                &mut buffer,
                &mut pending_blanks,
                &mut section_counts,
                &mut extracted,
            );
            current_norm = Some(id.to_string());
            continue;
        }

        if line.is_empty() {
            flush(
                &current_norm,
                &mut current_section,
                &mut buffer,
                &mut pending_blanks,
                &mut section_counts,
                &mut extracted,
            );
            continue;
        }

        if let Some(title) = line.strip_prefix("# ").and_then(|rest| rest.strip_suffix(':'))
            && !line.starts_with("#   ")
            && (title == "Good"
                || title == "Bad"
                || title == "Fixed"
                || title.starts_with("Good with ")
                || title.starts_with("Bad with "))
        {
            flush(
                &current_norm,
                &mut current_section,
                &mut buffer,
                &mut pending_blanks,
                &mut section_counts,
                &mut extracted,
            );
            if title.starts_with("Good with ") {
                current_section = Some((false, title.to_string()));
            } else if title.starts_with("Bad with ") {
                current_section = Some((true, title.to_string()));
            }
            continue;
        }

        if current_section.is_some() {
            if let Some(code_line) = line.strip_prefix("#   ") {
                buffer.extend(std::iter::repeat_n("", pending_blanks));
                pending_blanks = 0;
                buffer.push(code_line);
            } else if line == "#" {
                pending_blanks += 1;
            } else {
                flush(
                    &current_norm,
                    &mut current_section,
                    &mut buffer,
                    &mut pending_blanks,
                    &mut section_counts,
                    &mut extracted,
                );
            }
        }
    }

    flush(&current_norm, &mut current_section, &mut buffer, &mut pending_blanks, &mut section_counts, &mut extracted);

    extracted
}

fn collect_all_examples(config_dir: &Path) -> (usize, usize, Vec<UniqueSnippet>) {
    let toml = config_dir.join("regula.toml");
    fs::write(&toml, "").expect("writes empty regula.toml");
    let mut config = Config::load(Some(&toml), config_dir).expect("loads default configuration");
    let norms = engine::norms(&mut config).expect("loads built-in norms");
    let norm_ids: Vec<&str> = norms.iter().map(engine::Configured::id).collect();
    assert!(!norm_ids.is_empty(), "expected built-in norms");

    let json_output = Command::new(env!("CARGO_BIN_EXE_regula"))
        .arg("explain")
        .arg("--format")
        .arg("json")
        .args(&norm_ids)
        .current_dir(config_dir)
        .output()
        .expect("runs regula explain --format json");
    assert!(
        json_output.status.success(),
        "regula explain --format json failed: {}",
        String::from_utf8_lossy(&json_output.stderr)
    );
    let explained: Vec<ExplainedNorm> =
        serde_json::from_slice(&json_output.stdout).expect("parses regula explain JSON");
    assert_eq!(explained.len(), norm_ids.len(), "every built-in norm should appear in explain JSON");

    let text_output = Command::new(env!("CARGO_BIN_EXE_regula"))
        .arg("explain")
        .args(&norm_ids)
        .current_dir(config_dir)
        .output()
        .expect("runs regula explain");
    assert!(text_output.status.success(), "regula explain failed: {}", String::from_utf8_lossy(&text_output.stderr));
    let explain_text = String::from_utf8(text_output.stdout).expect("explain output is UTF-8");

    let mut all_snippets: Vec<(Origin, String)> = Vec::new();
    for norm in explained {
        for (index, source) in norm.examples.good.into_iter().enumerate() {
            all_snippets.push((Origin { norm_id: norm.id.clone(), kind: format!("good[{index}]") }, source));
        }
        for (index, source) in norm.examples.bad.into_iter().enumerate() {
            all_snippets
                .push((Origin { norm_id: norm.id.clone(), kind: format!("bad[{index}]") }, strip_marks(&source)));
        }
        for (index, pair) in norm.examples.fixed.into_iter().enumerate() {
            all_snippets.push((Origin { norm_id: norm.id.clone(), kind: format!("fixed[{index}].input") }, pair.input));
            all_snippets
                .push((Origin { norm_id: norm.id.clone(), kind: format!("fixed[{index}].output") }, pair.output));
        }
    }
    let style_examples = extract_style_examples(&explain_text);
    assert!(!style_examples.is_empty(), "expected style examples from `regula explain` output");
    all_snippets.extend(style_examples);

    let total_snippets = all_snippets.len();
    let mut index_by_code: BTreeMap<String, usize> = BTreeMap::new();
    let mut unique: Vec<UniqueSnippet> = Vec::new();
    for (origin, code) in all_snippets {
        if let Some(&existing) = index_by_code.get(&code) {
            unique[existing].origins.push(origin);
        } else {
            let index = unique.len();
            index_by_code.insert(code.clone(), index);
            unique.push(UniqueSnippet { file_name: format!("{index:04}.swift"), code, origins: vec![origin] });
        }
    }

    (norm_ids.len(), total_snippets, unique)
}

fn failing_files_in_stderr(stderr: &str, batch: &BTreeSet<&str>) -> Vec<String> {
    let mut matched = BTreeSet::new();
    for line in stderr.lines() {
        if let Some((prefix, _)) = line.split_once(':')
            && batch.contains(prefix)
        {
            matched.insert(prefix.to_string());
        }
    }
    matched.into_iter().collect()
}

#[test]
fn examples_ForEveryBuiltInNorm_ParseWithSwiftc() {
    let temp = TempDir::new("norm-examples-swiftc");
    let Some(swiftc) = Swiftc::detect(&temp.path) else {
        return;
    };

    let config_dir = temp.path.join("config");
    let snippets_dir = temp.path.join("snippets");
    let caches_dir = temp.path.join("caches");
    fs::create_dir_all(&config_dir).expect("creates config dir");
    fs::create_dir_all(&snippets_dir).expect("creates snippets dir");
    fs::create_dir_all(&caches_dir).expect("creates caches dir");

    let (norm_count, total_snippets, snippets) = collect_all_examples(&config_dir);
    assert!(norm_count > 0 && total_snippets > 0, "expected built-in norms and examples");

    let mut index_by_file: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, snippet) in snippets.iter().enumerate() {
        fs::write(snippets_dir.join(&snippet.file_name), &snippet.code).expect("writes Swift snippet");
        index_by_file.insert(&snippet.file_name, index);
    }

    // Stage 1: Parse all snippets in multi-file batches. Multi-file mode enforces library-level
    // parsing, which is strictly stricter than single-file script mode: any snippet that passes
    // Stage 1 is guaranteed to parse cleanly on its own.
    let chunks: Vec<Vec<String>> = snippets
        .chunks(BATCH_SIZE)
        .map(|chunk| chunk.iter().map(|snippet| snippet.file_name.clone()).collect())
        .collect();

    let stage1_flagged: Vec<Vec<usize>> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .iter()
            .enumerate()
            .map(|(chunk_id, batch_files)| {
                let swiftc = &swiftc;
                let snippets_dir = &snippets_dir;
                let caches_dir = &caches_dir;
                let index_by_file = &index_by_file;
                scope.spawn(move || {
                    let cache = caches_dir.join(format!("batch-{chunk_id}"));
                    fs::create_dir_all(&cache).expect("creates batch module cache");
                    let output = swiftc.run(snippets_dir, &cache, batch_files);
                    if output.status.success() {
                        return Vec::new();
                    }
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let batch_set: BTreeSet<&str> = batch_files.iter().map(String::as_str).collect();
                    let matched = failing_files_in_stderr(&stderr, &batch_set);
                    if matched.is_empty() {
                        // Safety fallback: if swiftc failed without naming a file, re-check every file in the batch.
                        return batch_files.iter().map(|name| index_by_file[name.as_str()]).collect();
                    }
                    matched.iter().map(|name| index_by_file[name.as_str()]).collect()
                })
            })
            .collect();
        handles.into_iter().map(|handle| handle.join().expect("stage 1 worker joins")).collect()
    });

    let recheck_indices: Vec<usize> = stage1_flagged.into_iter().flatten().collect();

    // Stage 2: Re-check only the snippets that failed library-mode parsing (mainly top-level
    // expressions/statements) individually in single-file script mode.
    let worker_count = std::thread::available_parallelism().map_or(4, usize::from).min(recheck_indices.len().max(1));
    let next_job = AtomicUsize::new(0);

    let failures: Vec<(usize, String)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..worker_count)
            .map(|worker_id| {
                let swiftc = &swiftc;
                let snippets_dir = &snippets_dir;
                let caches_dir = &caches_dir;
                let snippets = &snippets;
                let recheck_indices = &recheck_indices;
                let next_job = &next_job;
                scope.spawn(move || {
                    let cache = caches_dir.join(format!("worker-{worker_id}"));
                    fs::create_dir_all(&cache).expect("creates worker module cache");
                    let mut local_failures = Vec::new();
                    loop {
                        let slot = next_job.fetch_add(1, Ordering::Relaxed);
                        if slot >= recheck_indices.len() {
                            break;
                        }
                        let snippet_index = recheck_indices[slot];
                        let file_arg = std::slice::from_ref(&snippets[snippet_index].file_name);
                        let output = swiftc.run(snippets_dir, &cache, file_arg);
                        if !output.status.success() {
                            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                            local_failures.push((snippet_index, stderr));
                        }
                    }
                    local_failures
                })
            })
            .collect();
        let mut all: Vec<(usize, String)> =
            handles.into_iter().flat_map(|handle| handle.join().expect("stage 2 worker joins")).collect();
        all.sort_by_key(|(index, _)| *index);
        all
    });

    if !failures.is_empty() {
        let mut report = String::new();
        let _ = writeln!(
            report,
            "{} norm example snippet(s) failed `swiftc {}` (checked {total_snippets} snippets across {norm_count} norms):",
            failures.len(),
            swiftc.args.join(" ")
        );
        for (snippet_index, stderr) in failures {
            let snippet = &snippets[snippet_index];
            let origins: Vec<String> =
                snippet.origins.iter().map(|origin| format!("{} [{}]", origin.norm_id, origin.kind)).collect();
            let _ = writeln!(report, "\n--- {} ---", origins.join(", "));
            let _ = writeln!(report, "Snippet:\n{}", snippet.code);
            let _ = writeln!(report, "swiftc error:\n{}", stderr.trim_end());
        }
        panic!("{report}");
    }
}

#[test]
fn stripMarks_RemovesCaretAnnotationLinesAndKeepsSwiftCode() {
    let marked = "let x = a ^ b\n    ^\nlet y = 1\n^{} missing something\nlet z = 2\n";
    let expected = "let x = a ^ b\nlet y = 1\nlet z = 2\n";
    assert_eq!(strip_marks(marked), expected);
}

#[test]
fn extractStyleExamples_PreservesInnerBlankLinesAndStripsBadMarks() {
    let explain = concat!(
        "[norms.demo]\n",
        "#\n",
        "# Good:\n",
        "#   let a = 1\n",
        "#\n",
        "# Good with style = \"alt\":\n",
        "#   struct S {\n",
        "#\n",
        "#     let x = 1\n",
        "#   }\n",
        "#\n",
        "# Bad with style = \"alt\":\n",
        "#   let bad = 1\n",
        "#       ^^^\n",
        "\n",
    );

    let extracted = extract_style_examples(explain);

    assert_eq!(extracted.len(), 2);
    assert_eq!(extracted[0].0.norm_id, "demo");
    assert_eq!(extracted[0].0.kind, "style_good(Good with style = \"alt\")[0]");
    assert_eq!(extracted[0].1, "struct S {\n\n  let x = 1\n}");
    assert_eq!(extracted[1].0.norm_id, "demo");
    assert_eq!(extracted[1].0.kind, "style_bad(Bad with style = \"alt\")[0]");
    assert_eq!(extracted[1].1, "let bad = 1\n");
}
