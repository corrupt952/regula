#![cfg(unix)]
#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use support::{Project, finish, stderr};

// git reads the global excludes file through HOME and XDG_CONFIG_HOME here, so the global config is not cut off.
struct Tree {
    project: Project,
    base: PathBuf,
}

impl Tree {
    fn new(name: &str) -> Self {
        let project = Project::temporary(name);
        let base = project.root.clone();
        std::fs::create_dir_all(base.join("home")).unwrap();
        std::fs::create_dir_all(base.join("xdg")).unwrap();
        Self { project, base }
    }

    fn write(&self, path: &str, text: &str) {
        self.project.write(path, text);
    }

    fn command(&self, program: &str, at: &str) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.base.join(at))
            .env("HOME", self.base.join("home"))
            .env("XDG_CONFIG_HOME", self.base.join("xdg"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_SYSTEM")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        command
    }

    fn git(&self, at: &str, arguments: &[&str]) {
        let output = self
            .command("git", at)
            .args(["-c", "user.name=regula", "-c", "user.email=regula@example.invalid"])
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {arguments:?}: {}", stderr(&output));
    }

    fn run(&self, at: &str, arguments: &[&str]) -> Output {
        finish(self.command(env!("CARGO_BIN_EXE_regula"), at).args(arguments), arguments, None)
    }

    fn git_ignored(&self, at: &str, paths: &[&str]) -> Vec<String> {
        let output = self.command("git", at).args(["check-ignore", "--no-index"]).args(paths).output().unwrap();
        String::from_utf8_lossy(&output.stdout).lines().map(str::to_string).collect()
    }
}

const BAD: &str = "import XCTest\n";
const CONFIG: &str = "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n";

fn flagged(output: &Output) -> Vec<String> {
    let mut flagged: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("[tests-no-xctest]"))
        .map(|line| line.split(':').next().unwrap().to_string())
        .collect();
    flagged.sort();
    flagged
}

fn repository(name: &str) -> Tree {
    let tree = Tree::new(name);
    tree.write("app/regula.toml", CONFIG);
    tree.git("app", &["init", "--quiet"]);
    tree
}

#[test]
fn check_InARepository_SkipsWhatGitIgnoresThroughEachSource() {
    let tree = repository("sources");
    tree.write("app/.gitignore", "Generated/\n*.generated.swift\n");
    tree.write("app/Sources/.gitignore", "/Local\n");
    tree.write("app/.git/info/exclude", "Scratch/\n");
    tree.write("xdg/git/ignore", "tmp/\n");
    for path in [
        "Kept.swift",
        "Generated/A.swift",
        "Sources/B.generated.swift",
        "Sources/Local/C.swift",
        "Local/D.swift",
        "Scratch/E.swift",
        "Deep/tmp/F.swift",
    ] {
        tree.write(&format!("app/{path}"), BAD);
    }

    let output = tree.run("app", &["check"]);

    assert_eq!(flagged(&output), vec!["Kept.swift", "Local/D.swift"]);
    let ignored = tree.git_ignored(
        "app",
        &[
            "Generated/A.swift",
            "Sources/B.generated.swift",
            "Sources/Local/C.swift",
            "Scratch/E.swift",
            "Deep/tmp/F.swift",
        ],
    );
    assert_eq!(ignored.len(), 5, "git agrees on every ignored path");
}

#[test]
fn check_WithAnExcludesFileSetInTheConfig_ReadsThatFileInsteadOfTheDefault() {
    let tree = repository("excludes-file");
    tree.write("home/.gitconfig", "[core]\n\texcludesFile = ~/my-ignore\n");
    tree.write("home/my-ignore", "Mine/\n");
    tree.write("xdg/git/ignore", "Default/\n");
    tree.write("app/Mine/A.swift", BAD);
    tree.write("app/Default/B.swift", BAD);

    let output = tree.run("app", &["check"]);

    assert_eq!(flagged(&output), vec!["Default/B.swift"]);
}

fn climbing_to(tree: &Tree, from: &str, file: &str) -> String {
    let depth = std::path::Path::new(from).components().count();
    let target = std::fs::canonicalize(&tree.base).unwrap().join(file);
    format!("{}{}", "../".repeat(depth), target.to_string_lossy().trim_start_matches('/'))
}

fn user_and_home() -> Option<(String, String)> {
    let user = Command::new("id").arg("-un").output().ok().filter(|output| output.status.success())?;
    let user = String::from_utf8(user.stdout).ok()?.trim().to_string();
    let home = Command::new("sh").args(["-c", &format!("printf %s ~{user}")]).output().ok()?;
    let home = String::from_utf8(home.stdout).ok()?;
    std::path::Path::new(&home).is_dir().then_some((user, home))
}

#[test]
fn check_WithAnExcludesFileUnderAUsersHome_ReadsThatFile() {
    let Some((user, home)) = user_and_home() else { return };
    let tree = repository("excludes-file-user");
    let path = format!("~{user}/{}", climbing_to(&tree, &home, "user-ignore"));
    tree.write("home/.gitconfig", &format!("[core]\n\texcludesFile = {path}\n"));
    tree.write("user-ignore", "Mine/\n");
    tree.write("app/Mine/A.swift", BAD);
    tree.write("app/Other/B.swift", BAD);

    let output = tree.run("app", &["check"]);

    assert_eq!(tree.git_ignored("app", &["Mine/A.swift", "Other/B.swift"]), vec!["Mine/A.swift"]);
    assert_eq!(flagged(&output), vec!["Other/B.swift"]);
}

#[test]
fn check_WithAnExcludesFileUnderGitsPrefix_ReadsThatFile() {
    let tree = repository("excludes-file-prefix");
    let path = format!("%(prefix)/{}", climbing_to(&tree, "/a/b/c/d/e/f/g/h/i/j/k/l", "prefix-ignore"));
    tree.write("home/.gitconfig", &format!("[core]\n\texcludesFile = {path}\n"));
    tree.write("prefix-ignore", "Mine/\n");
    tree.write("app/Mine/A.swift", BAD);
    tree.write("app/Other/B.swift", BAD);

    let output = tree.run("app", &["check"]);

    assert_eq!(tree.git_ignored("app", &["Mine/A.swift", "Other/B.swift"]), vec!["Mine/A.swift"]);
    assert_eq!(flagged(&output), vec!["Other/B.swift"]);
}

#[test]
fn check_WithANegatedPattern_ChecksTheReincludedFile() {
    let tree = repository("negated");
    tree.write("app/.gitignore", "*.swift\n!Kept.swift\n");
    tree.write("app/Kept.swift", BAD);
    tree.write("app/Dropped.swift", BAD);

    assert_eq!(flagged(&tree.run("app", &["check"])), vec!["Kept.swift"]);
}

#[test]
fn check_WithATrackedFileInAnIgnoredDirectory_ChecksIt() {
    let tree = repository("tracked");
    tree.write("app/.gitignore", "Vendor/\n");
    tree.write("app/Vendor/Tracked.swift", BAD);
    tree.write("app/Vendor/Untracked.swift", BAD);
    tree.git("app", &["add", "-f", "Vendor/Tracked.swift"]);

    assert_eq!(flagged(&tree.run("app", &["check"])), vec!["Vendor/Tracked.swift"]);
}

#[test]
fn check_WithAnIgnoredFileNamedOnTheCommandLine_ChecksIt() {
    let tree = repository("named");
    tree.write("app/.gitignore", "tmp/\n");
    tree.write("app/tmp/Named.swift", BAD);
    tree.write("app/tmp/Other.swift", BAD);

    assert_eq!(flagged(&tree.run("app", &["check", "tmp/Named.swift"])), vec!["tmp/Named.swift"]);
}

#[test]
fn check_FromInsideAnIgnoredDirectory_ChecksWhatIsUnderIt() {
    let tree = repository("inside");
    tree.write("app/.gitignore", "tmp/\nbuild/\n");
    tree.write("app/tmp/copy/regula.toml", CONFIG);
    tree.write("app/tmp/copy/A.swift", BAD);
    tree.write("app/tmp/copy/build/B.swift", BAD);

    assert_eq!(flagged(&tree.run("app/tmp/copy", &["check"])), vec!["A.swift"]);
}

#[test]
fn check_WithANestedRepository_LeavesTheOuterIgnoreFilesOutsideIt() {
    let tree = repository("nested");
    tree.write("app/.gitignore", "*.swift\n");
    tree.git("app", &["init", "--quiet", "Inner"]);
    tree.write("app/Inner/A.swift", BAD);
    tree.write("app/Inner/.git/info/exclude", "B.swift\n");
    tree.write("app/Inner/B.swift", BAD);

    assert_eq!(flagged(&tree.run("app", &["check"])), vec!["Inner/A.swift"]);
}

#[test]
fn check_WithIgnoreCaseSet_MatchesPatternsWhateverTheCase() {
    let tree = repository("ignore-case");
    tree.git("app", &["config", "core.ignoreCase", "true"]);
    tree.write("app/.gitignore", "vendor/\n");
    tree.write("app/Vendor/A.swift", BAD);
    tree.write("app/Kept.swift", BAD);

    assert_eq!(flagged(&tree.run("app", &["check"])), vec!["Kept.swift"]);
}

#[test]
fn check_InAWorktree_ReadsTheExcludeOfTheMainRepository() {
    let tree = repository("worktree");
    tree.write("app/Kept.swift", "");
    tree.git("app", &["add", "."]);
    tree.git("app", &["commit", "--quiet", "--no-verify", "-m", "fixture"]);
    tree.write("app/.git/info/exclude", "Scratch/\n");
    tree.git("app", &["worktree", "add", "--quiet", "../wt"]);
    tree.write("wt/regula.toml", CONFIG);
    tree.write("wt/Scratch/A.swift", BAD);
    tree.write("wt/B.swift", BAD);

    assert_eq!(flagged(&tree.run("wt", &["check"])), vec!["B.swift"]);
}

#[test]
fn check_WithALinkToAnIgnoredFile_ReadsItUnderTheLink() {
    let tree = repository("link");
    tree.write("app/.gitignore", "tmp/\n");
    tree.write("app/tmp/Real.swift", BAD);
    std::fs::create_dir_all(tree.base.join("app/Sources")).unwrap();
    std::os::unix::fs::symlink("../tmp/Real.swift", tree.base.join("app/Sources/Link.swift")).unwrap();

    assert_eq!(flagged(&tree.run("app", &["check"])), vec!["Sources/Link.swift"]);
}

fn linked_repository(name: &str) -> Tree {
    let tree = repository(name);
    std::os::unix::fs::symlink(tree.base.join("app"), tree.base.join("alias")).unwrap();
    let pattern = format!("{}/alias/", tree.base.display());
    let include = tree.base.join("home/linked");
    tree.git("app", &["config", &format!("includeIf.gitdir:{pattern}.path"), &include.display().to_string()]);
    tree.write("home/linked", "[core]\n\texcludesFile = ~/linked-ignore\n");
    tree.write("home/linked-ignore", "Mine/\n");
    tree.write("app/Mine/A.swift", BAD);
    tree.write("app/Sub/Mine/B.swift", BAD);
    tree.write("app/Sub/C.swift", BAD);
    tree
}

fn run_with_pwd(tree: &Tree, at: &str, arguments: &[&str]) -> Output {
    tree.command(env!("CARGO_BIN_EXE_regula"), at).env("PWD", tree.base.join(at)).args(arguments).output().unwrap()
}

fn git_ignored_with_pwd(tree: &Tree, at: &str, paths: &[&str]) -> Vec<String> {
    let output = tree
        .command("git", at)
        .env("PWD", tree.base.join(at))
        .args(["check-ignore", "--no-index"])
        .args(paths)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).lines().map(str::to_string).collect()
}

#[test]
fn check_FromALinkTheGitdirConditionNames_AppliesTheIncludedConfig() {
    let tree = linked_repository("gitdir-link");

    let output = run_with_pwd(&tree, "alias", &["check"]);

    assert_eq!(flagged(&output), vec!["Sub/C.swift"]);
    assert_eq!(git_ignored_with_pwd(&tree, "alias", &["Mine/A.swift", "Sub/Mine/B.swift"]).len(), 2);
}

#[test]
fn check_FromASubdirectoryOfTheLink_LeavesTheConditionUnmet() {
    let tree = linked_repository("gitdir-link-sub");

    let output = run_with_pwd(&tree, "alias/Sub", &["check"]);

    assert_eq!(flagged(&output), vec!["Mine/A.swift", "Sub/C.swift", "Sub/Mine/B.swift"]);
    assert!(git_ignored_with_pwd(&tree, "alias/Sub", &["Mine/B.swift"]).is_empty());
}

#[test]
fn check_OutsideAnyRepository_ReadsNoIgnoreFile() {
    let tree = Tree::new("outside");
    tree.write("app/regula.toml", CONFIG);
    tree.write("app/.gitignore", "Generated/\n");
    tree.write("app/Generated/A.swift", BAD);

    assert_eq!(flagged(&tree.run("app", &["check"])), vec!["Generated/A.swift"]);
    assert!(!Path::new(&tree.base.join("app/.git")).exists());
}
