#![cfg(unix)]
#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Output;
use support::{Project, finish, stderr, stdout};

// The project runs in app/ so that links can reach files outside its root.
struct Tree {
    base: Project,
    root: PathBuf,
}

impl Tree {
    fn new(name: &str, config: &str) -> Self {
        let base = Project::temporary(name);
        let root = base.root.join("app");
        base.write(
            "app/regula.toml",
            &format!("{config}\n[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n"),
        );
        Self { base, root }
    }

    fn write(&self, path: &str, text: &str) {
        self.base.write(path, text);
    }

    fn read(&self, path: &str) -> String {
        self.base.read(path)
    }

    fn link(&self, target: &str, at: &str) {
        let at = self.base.root.join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink(target, at).unwrap();
    }

    fn run(&self, arguments: &[&str]) -> Output {
        let mut command = self.base.regula();
        command.args(arguments).current_dir(&self.root);
        finish(&mut command, arguments, None)
    }

    fn run_with_input(&self, arguments: &[&str], input: &str) -> Output {
        let mut command = self.base.regula();
        command.args(arguments).current_dir(&self.root);
        finish(&mut command, arguments, Some(input.as_bytes()))
    }

    fn git(&self, arguments: &[&str]) {
        self.base.git(&[&["-C", "app"], arguments].concat());
    }
}

const BAD: &str = "import XCTest\n";

fn flagged(output: &Output) -> Vec<String> {
    stdout(output)
        .lines()
        .filter(|line| line.contains("[tests-no-xctest]"))
        .map(|line| line.split(':').next().unwrap().to_string())
        .collect()
}

#[test]
fn check_WithAFileLinkToAFileOutsideTheRoot_ChecksItUnderTheLinkPath() {
    let tree = Tree::new("file-outside", "");
    tree.write("outside/Real.swift", BAD);
    tree.link("../../outside/Real.swift", "app/Sources/Link.swift");

    let output = tree.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(flagged(&output), vec!["Sources/Link.swift"]);
}

#[test]
fn check_WithABackslashOrANewlineInAFileName_ReportsTheNameAsItIs() {
    let tree = Tree::new("odd-names", "");
    tree.write("app/back\\slash.swift", BAD);
    tree.write("app/new\nline.swift", BAD);

    let output = tree.run(&["check"]);
    let diff = tree.run(&["fix", "--diff", "--only", "tests-no-xctest"]);

    let out = stdout(&output);
    assert!(out.contains("back\\slash.swift:1:1: error[tests-no-xctest]"), "{out}");
    assert!(out.contains("\"new\\nline.swift\":1:1: error[tests-no-xctest]"), "{out}");
    assert!(!stdout(&diff).contains("new\nline"), "{}", stdout(&diff));
}

#[test]
fn check_WithANamedLinkToAFileInTheRoot_ChecksTheRealFile() {
    let tree = Tree::new("named-alias", "");
    tree.write("app/Real.swift", BAD);
    tree.link("Real.swift", "app/Alias.swift");

    let output = tree.run(&["check", "Alias.swift"]);

    assert_eq!(flagged(&output), vec!["Real.swift"], "{}", stderr(&output));
}

#[test]
fn check_WithANamedFileUnderADirectoryLink_ChecksIt() {
    let tree = Tree::new("named-under-link", "");
    tree.write("outside/Shared/A.swift", BAD);
    tree.link("../../outside/Shared", "app/Sources/Shared");

    let output = tree.run(&["check", "Sources/Shared/A.swift"]);

    assert_eq!(flagged(&output), vec!["Sources/Shared/A.swift"], "{}", stderr(&output));
}

#[test]
fn check_WithADirectoryLink_EntersItAndNamesFilesUnderTheLinkPath() {
    let tree = Tree::new("dir-link", "");
    tree.write("outside/Shared/A.swift", BAD);
    tree.write("outside/Shared/Deep/B.swift", BAD);
    tree.link("../../outside/Shared", "app/Sources/Shared");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["Sources/Shared/A.swift", "Sources/Shared/Deep/B.swift"]);
}

#[test]
fn check_WithTwoLinksAndTheRealFile_ChecksTheRealFileOnce() {
    let tree = Tree::new("two-links", "");
    tree.write("app/Real/A.swift", BAD);
    tree.link("Real", "app/Aaa");
    tree.link("Real", "app/Zzz");
    tree.link("Real/A.swift", "app/Mid.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["Real/A.swift"]);
}

#[test]
fn check_WithTwoLinksToTheSameOutsideFile_UsesTheFirstPathInOrder() {
    let tree = Tree::new("two-outside", "");
    tree.write("outside/Real.swift", BAD);
    tree.link("../outside/Real.swift", "app/LinkB.swift");
    tree.link("../outside/Real.swift", "app/LinkA.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["LinkA.swift"]);
}

#[test]
fn check_WithTheRealFileFoundAfterALinkToIt_NamesTheRealPath() {
    let tree = Tree::new("real-later", "");
    tree.write("app/Zreal/A.swift", BAD);
    tree.link("Zreal", "app/Alink");

    let json = tree.run(&["check", "--format", "json"]);

    assert!(stdout(&json).contains("Zreal/A.swift"), "{}", stdout(&json));
    assert!(!stdout(&json).contains("Alink"), "{}", stdout(&json));
}

#[test]
fn check_WithALinkToItsOwnAncestor_StopsAndChecksEachFileOnce() {
    let tree = Tree::new("ancestor", "");
    tree.write("app/Sources/A.swift", BAD);
    tree.link("..", "app/Sources/Loop");
    tree.link(".", "app/Sources/Self");

    let output = tree.run(&["check"]);

    assert!(output.status.code() == Some(1), "{}", stderr(&output));
    assert_eq!(flagged(&output), vec!["Sources/A.swift"]);
}

#[test]
fn check_WithTwoDirectoryLinksPointingAtEachOther_StopsAndChecksEachFileOnce() {
    let tree = Tree::new("mutual", "");
    tree.write("app/a/X.swift", BAD);
    tree.write("app/b/Y.swift", BAD);
    tree.link("../b", "app/a/ToB");
    tree.link("../a", "app/b/ToA");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["a/X.swift", "b/Y.swift"]);
}

#[test]
fn check_WithTwoLinksThatPointAtEachOther_SkipsThemWithoutAnError() {
    let tree = Tree::new("cycle-links", "");
    tree.write("app/A.swift", BAD);
    tree.link("Two", "app/One");
    tree.link("One", "app/Two");
    tree.link("Two.swift", "app/One.swift");
    tree.link("One.swift", "app/Two.swift");

    let output = tree.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    assert_eq!(flagged(&output), vec!["A.swift"]);
}

#[test]
fn check_WithAChainOfLinks_FollowsThemToTheFile() {
    let tree = Tree::new("chain", "");
    tree.write("outside/Real.swift", BAD);
    tree.link("../outside/Real.swift", "app/Last.swift");
    tree.link("Last.swift", "app/Middle.swift");
    tree.link("Middle.swift", "app/First.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["First.swift"]);
}

#[test]
fn check_WithAChainOfDirectoryLinks_FollowsThemToTheDirectory() {
    let tree = Tree::new("dir-chain", "");
    tree.write("outside/Real/A.swift", BAD);
    tree.link("../outside/Real", "app/Last");
    tree.link("Last", "app/First");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["First/A.swift"]);
}

#[test]
fn check_WithBrokenLinks_SkipsThemWithoutAnError() {
    let tree = Tree::new("broken", "");
    tree.write("app/A.swift", BAD);
    tree.link("Missing.swift", "app/Dead.swift");
    tree.link("Missing", "app/DeadDirectory");

    let output = tree.run(&["check"]);
    let direct = tree.run(&["check", "Dead.swift"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    assert_eq!(flagged(&output), vec!["A.swift"]);
    assert_eq!(direct.status.code(), Some(0), "{}", stderr(&direct));
    assert_eq!(stderr(&direct), "");
}

#[test]
fn check_WithALinkOutsideTheRootAndAnInclude_JudgesTheLinkPath() {
    let tree = Tree::new("include", "include = [\"Sources/**/*.swift\"]\n");
    tree.write("outside/Shared/A.swift", BAD);
    tree.link("../../outside/Shared", "app/Sources/Shared");
    tree.link("../../outside/Shared", "app/Other/Shared");
    tree.link("../outside/Shared/A.swift", "app/Elsewhere.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["Sources/Shared/A.swift"]);
}

#[test]
fn check_WithALinkToADirectoryMatchingExclude_SkipsTheRealPathAndTheLink() {
    let tree = Tree::new("exclude-real", "exclude = [\"Generated/**\"]\n");
    tree.write("app/Generated/A.swift", BAD);
    tree.write("app/Plain/B.swift", BAD);
    tree.link("Generated", "app/Plain/Linked");
    tree.link("../Generated/A.swift", "app/Plain/Single.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["Plain/B.swift"]);
}

#[test]
fn check_WithALinkPathMatchingExclude_SkipsTheLinkButKeepsTheRealFile() {
    let tree = Tree::new("exclude-link", "exclude = [\"Linked/**\", \"Single.swift\"]\n");
    tree.write("app/Real/A.swift", BAD);
    tree.write("outside/Out/B.swift", BAD);
    tree.link("Real", "app/Linked");
    tree.link("../outside/Out", "app/Linked2");
    tree.link("Real/A.swift", "app/Single.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["Linked2/B.swift", "Real/A.swift"]);
}

#[test]
fn check_WithALinkPassedOnTheCommandLine_ChecksIt() {
    let tree = Tree::new("direct", "");
    tree.write("outside/Real.swift", BAD);
    tree.write("outside/Dir/B.swift", BAD);
    tree.link("../outside/Real.swift", "app/Link.swift");
    tree.link("../outside/Dir", "app/DirLink");

    let file = tree.run(&["check", "Link.swift"]);
    let directory = tree.run(&["check", "DirLink"]);
    let both = tree.run(&["check", "Link.swift", "DirLink", "Link.swift"]);

    assert_eq!(flagged(&file), vec!["Link.swift"]);
    assert_eq!(flagged(&directory), vec!["DirLink/B.swift"]);
    assert_eq!(flagged(&both), vec!["DirLink/B.swift", "Link.swift"]);
}

#[test]
fn check_WithALinkAndItsRealFilePassedTogether_ChecksTheRealFileOnce() {
    let tree = Tree::new("direct-twice", "");
    tree.write("app/Real.swift", BAD);
    tree.link("Real.swift", "app/Alias.swift");

    let output = tree.run(&["check", "Alias.swift", "Real.swift"]);

    assert_eq!(flagged(&output), vec!["Real.swift"]);
}

#[test]
fn check_WithANamedLinkToAFileInsideTheRoot_KeepsExcludeAndFollowSymlinks() {
    let off = Tree::new("named-inside-off", "follow_symlinks = false\n");
    off.write("app/Real.swift", BAD);
    off.link("Real.swift", "app/Alias.swift");
    let excluded = Tree::new("named-inside-excluded", "exclude = [\"Alias.swift\"]\n");
    excluded.write("app/Real.swift", BAD);
    excluded.link("Real.swift", "app/Alias.swift");

    let not_followed = off.run(&["check", "Alias.swift"]);
    let left_out = excluded.run(&["check", "Alias.swift"]);

    assert_eq!(flagged(&not_followed), Vec::<String>::new());
    assert_eq!(flagged(&left_out), Vec::<String>::new());
    assert!(stderr(&left_out).contains("Alias.swift: left out"), "{}", stderr(&left_out));
}

#[test]
fn check_WithFollowSymlinksFalse_IgnoresLinksWalkedOrPassed() {
    let tree = Tree::new("off", "follow_symlinks = false\n");
    tree.write("app/A.swift", BAD);
    tree.write("outside/Real.swift", BAD);
    tree.write("outside/Dir/B.swift", BAD);
    tree.link("../outside/Real.swift", "app/Link.swift");
    tree.link("../outside/Dir", "app/DirLink");
    tree.link("../outside/Dir", "app/Loop");

    let walked = tree.run(&["check"]);
    let file = tree.run(&["check", "Link.swift"]);
    let directory = tree.run(&["check", "DirLink"]);

    assert_eq!(flagged(&walked), vec!["A.swift"]);
    assert_eq!(file.status.code(), Some(0), "{}", stderr(&file));
    assert_eq!(flagged(&file), Vec::<String>::new());
    assert_eq!(directory.status.code(), Some(0), "{}", stderr(&directory));
    assert_eq!(flagged(&directory), Vec::<String>::new());
}

#[test]
fn check_WithoutLinks_GivesTheSameOutputWhetherOrNotFollowing() {
    let following = Tree::new("same-on", "");
    let not_following = Tree::new("same-off", "follow_symlinks = false\n");
    for tree in [&following, &not_following] {
        tree.write("app/B.swift", BAD);
        tree.write("app/Sources/A.swift", BAD);
        tree.write("app/Sources/Deep/C.swift", BAD);
        tree.write("app/Skipped/D.swift", "let d = 1\n");
    }

    let on = following.run(&["check", "--format", "json"]);
    let off = not_following.run(&["check", "--format", "json"]);
    let on_text = following.run(&["check", "Sources", "B.swift"]);
    let off_text = not_following.run(&["check", "Sources", "B.swift"]);

    assert_eq!(stdout(&on), stdout(&off));
    assert_eq!(stdout(&on_text), stdout(&off_text));
    assert_eq!(on_text.status.code(), off_text.status.code());
}

macro_rules! follow_symlinks_not_a_boolean {
    ($($test:ident: $value:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let value = $value;
                let tree = Tree::new(stringify!($test), &format!("follow_symlinks = {value}\n"));
                tree.write("app/A.swift", BAD);

                let output = tree.run(&["check"]);

                assert_eq!(output.status.code(), Some(2), "{value}: {}", stderr(&output));
                assert!(stderr(&output).contains("follow_symlinks takes true or false"), "{}", stderr(&output));
            }
        )*
    };
}

follow_symlinks_not_a_boolean! {
    check_WithFollowSymlinksAString_ExitsTwoNamingTheSetting: "\"yes\"",
    check_WithFollowSymlinksANumber_ExitsTwoNamingTheSetting: "1",
    check_WithFollowSymlinksAnArray_ExitsTwoNamingTheSetting: "[true]",
}

#[test]
fn check_WithFollowSymlinksTrue_BehavesLikeTheDefault() {
    let tree = Tree::new("explicit-on", "follow_symlinks = true\n");
    tree.write("outside/Real.swift", BAD);
    tree.link("../outside/Real.swift", "app/Link.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["Link.swift"]);
}

#[test]
fn fix_WithALinkAndItsRealFile_FixesTheRealFileOnceAndKeepsTheLink() {
    let tree = Tree::new("fix", "");
    tree.write("app/Real.swift", "fileprivate let a = 1\n");
    tree.link("Real.swift", "app/Link.swift");
    tree.link("Real.swift", "app/Another.swift");

    let output = tree.run(&["fix"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("1 changed"), "{}", stdout(&output));
    assert_eq!(tree.read("app/Real.swift"), "private let a = 1\n");
    for name in ["Link.swift", "Another.swift"] {
        let metadata = std::fs::symlink_metadata(tree.root.join(name)).unwrap();
        assert!(metadata.file_type().is_symlink(), "{name}");
    }
}

#[test]
fn fix_WithALinkToAFileOutsideTheRoot_WritesThroughTheLink() {
    let tree = Tree::new("fix-outside", "");
    tree.write("outside/Real.swift", "fileprivate let a = 1\n");
    tree.link("../outside/Real.swift", "app/Link.swift");

    let output = tree.run(&["fix"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("1 changed"), "{}", stdout(&output));
    assert_eq!(tree.read("outside/Real.swift"), "private let a = 1\n");
    assert!(std::fs::symlink_metadata(tree.root.join("Link.swift")).unwrap().file_type().is_symlink());
}

#[test]
fn fix_WithALinkPassedOnTheCommandLine_FixesTheRealFileAndKeepsTheLink() {
    let tree = Tree::new("fix-direct", "");
    tree.write("outside/Real.swift", "fileprivate let a = 1\n");
    tree.link("../outside/Real.swift", "app/Link.swift");

    let output = tree.run(&["fix", "Link.swift"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(tree.read("outside/Real.swift"), "private let a = 1\n");
    assert!(std::fs::symlink_metadata(tree.root.join("Link.swift")).unwrap().file_type().is_symlink());
}

#[test]
fn check_WithStdinAsALinkPath_ChecksTheSourceOnceUnderThatPath() {
    let tree = Tree::new("stdin", "");
    tree.write("app/Real.swift", "let a = 1\n");
    tree.link("Real.swift", "app/Link.swift");

    let output = tree.run_with_input(&["check", "--stdin", "Link.swift"], BAD);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(flagged(&output), vec!["Link.swift"]);
}

#[test]
fn hook_WithALinkAndItsRealFileStaged_ChecksTheRealFileOnce() {
    let tree = Tree::new("hook", "");
    tree.git(&["init", "--quiet"]);
    tree.write("app/Real.swift", BAD);
    tree.link("Real.swift", "app/Link.swift");
    tree.link("Real.swift", "app/Another.swift");
    tree.git(&["add", "."]);

    let output = tree.run(&["hook", "git", "pre-commit"]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert_eq!(text.matches("[tests-no-xctest]").count(), 1, "{text}");
    assert!(text.contains("Real.swift"), "{text}");
}

#[test]
fn check_WithAFileLinkInAnExcludedDirectoryAndTheRealFileElsewhere_ChecksTheRealFileOnce() {
    let tree = Tree::new("exclude-dir-link", "exclude = [\"Vendor/**\"]\n");
    tree.write("app/Sources/A.swift", BAD);
    tree.link("../Sources/A.swift", "app/Vendor/A.swift");

    let output = tree.run(&["check"]);

    assert_eq!(flagged(&output), vec!["Sources/A.swift"]);
}
