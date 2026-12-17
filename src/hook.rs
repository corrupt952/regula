use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(crate) struct Staged {
    pub path: String,
    pub oid: String,
}

pub(crate) fn repository_root() -> Result<PathBuf, String> {
    if std::env::var_os("GIT_DIR").is_some() || std::env::var_os("GIT_WORK_TREE").is_some() {
        let out = git(&["rev-parse", "--show-toplevel"], None)?;
        let text = String::from_utf8(out).map_err(|_| "git rev-parse: the root is not UTF-8".to_string())?;
        return Ok(PathBuf::from(text.trim_end_matches(['\n', '\r'])));
    }
    let start = std::env::current_dir().map_err(|error| format!("the current directory: {error}"))?;
    start
        .ancestors()
        .find(|directory| directory.join(".git").exists())
        .map(PathBuf::from)
        .ok_or_else(|| "not inside a git repository".to_string())
}

pub(crate) fn staged_swift() -> Result<Vec<Staged>, String> {
    let out = git(
        &[
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--diff-filter=ACMT",
        ],
        None,
    )?;
    parse_raw(&out)
}

fn parse_raw(out: &[u8]) -> Result<Vec<Staged>, String> {
    let mut fields = out.split(|&byte| byte == 0).filter(|field| !field.is_empty());
    let mut staged = Vec::new();
    while let Some(header) = fields.next() {
        let header = String::from_utf8_lossy(header);
        let parts: Vec<&str> = header.trim_start_matches(':').split(' ').collect();
        let [_, new_mode, _, oid, _] = parts[..] else {
            return Err(format!("git diff: unexpected line {header:?}"));
        };
        let path = fields.next().ok_or("git diff: a line without a path")?;
        let path = String::from_utf8_lossy(path).to_string();
        let regular = matches!(new_mode, "100644" | "100755");
        if regular && path.ends_with(".swift") {
            staged.push(Staged { path, oid: oid.to_string() });
        }
    }
    Ok(staged)
}

pub(crate) fn read_blobs(oids: &[String]) -> Result<Vec<Vec<u8>>, String> {
    let input: String = oids.iter().map(|oid| format!("{oid}\n")).collect();
    let out = git(&["cat-file", "--batch"], Some(input.into_bytes()))?;
    let mut blobs = Vec::with_capacity(oids.len());
    let mut cursor = 0;
    for oid in oids {
        let end = out[cursor..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|offset| cursor + offset)
            .ok_or("git cat-file: the output ended early")?;
        let header = String::from_utf8_lossy(&out[cursor..end]).to_string();
        let parts: Vec<&str> = header.split(' ').collect();
        let [_, "blob", size] = parts[..] else { return Err(format!("git cat-file: {oid}: {header}")) };
        let size: usize = size.parse().map_err(|_| format!("git cat-file: {header}"))?;
        let start = end + 1;
        let blob = out.get(start..start + size).ok_or("git cat-file: the output ended early")?;
        blobs.push(blob.to_vec());
        cursor = start + size + 1;
    }
    Ok(blobs)
}

pub(crate) fn changed_since(directory: &Path, revision: &str) -> Result<HashSet<String>, String> {
    let fields = |out: Vec<u8>| -> Vec<String> {
        out.split(|&byte| byte == 0)
            .filter(|field| !field.is_empty())
            .map(|field| String::from_utf8_lossy(field).to_string())
            .collect()
    };
    let diff = [
        "diff",
        "--name-only",
        "-z",
        "--relative",
        "--no-renames",
        "--no-ext-diff",
        "--diff-filter=d",
        "--end-of-options",
        revision,
        "--",
    ];
    let untracked = ["ls-files", "-z", "--others", "--exclude-standard"];
    let others = {
        let directory = directory.to_path_buf();
        std::thread::spawn(move || git_in(Some(&directory), &untracked, None))
    };
    let tracked = match git_in(Some(directory), &diff, None) {
        Ok(tracked) => tracked,
        Err(error) => {
            if directory.ancestors().any(|ancestor| std::fs::symlink_metadata(ancestor.join(".git")).is_ok()) {
                let commit = format!("{revision}^{{commit}}");
                let verify = ["rev-parse", "--verify", "--quiet", "--end-of-options", commit.as_str()];
                if git_in(Some(directory), &verify, None).is_err() {
                    return Err(format!("--changed: `{revision}` names no commit of this repository"));
                }
                return Err(error);
            }
            others.join().map_err(|_| "git ls-files: the thread panicked".to_string())??;
            return Err(error);
        }
    };
    let others = others.join().map_err(|_| "git ls-files: the thread panicked".to_string())?;
    let others = others?;
    let mut changed: HashSet<String> = fields(tracked).into_iter().collect();
    changed.extend(fields(others));
    Ok(changed)
}

fn git(arguments: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    git_in(None, arguments, input)
}

fn git_in(directory: Option<&Path>, arguments: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let mut child = command
        .args(["-c", "core.quotePath=false"])
        .args(arguments)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("running git: {error}"))?;
    let writer = match (input, child.stdin.take()) {
        (Some(input), Some(mut stdin)) => Some(std::thread::spawn(move || stdin.write_all(&input))),
        _ => None,
    };
    let errors = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut errors = Vec::new();
            let _ = pipe.read_to_end(&mut errors);
            errors
        })
    });
    let mut stdout = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        pipe.read_to_end(&mut stdout).map_err(|error| format!("reading git: {error}"))?;
    }
    let status = child.wait().map_err(|error| format!("running git: {error}"))?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let stderr = errors.and_then(|reader| reader.join().ok()).unwrap_or_default();
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr);
        let first = message.lines().find(|line| !line.trim().is_empty()).unwrap_or("failed").trim();
        return Err(format!("git {}: {first}", arguments[0]));
    }
    Ok(stdout)
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn parseRaw_WithModesAndStatuses_KeepsRegularSwiftFiles() {
        let oid = "a".repeat(40);
        let zero = "0".repeat(40);
        let raw = format!(
            ":000000 100644 {zero} {oid} A\0New.swift\0:100644 100755 {oid} {oid} M\0Tool.swift\0:000000 120000 {zero} {oid} A\0Link.swift\0:000000 100644 {zero} {oid} A\0README.md\0"
        );

        let staged = parse_raw(raw.as_bytes()).unwrap();

        let paths: Vec<&str> = staged.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["New.swift", "Tool.swift"]);
    }
}
