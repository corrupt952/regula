#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::Project;

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }
}

const NORMS: [&str; 7] = [
    "hashable-requires-hash",
    "no-count-minus-one-range",
    "recursive-description",
    "identical-operands",
    "redundant-nil-coalescing",
    "identical-branches",
    "empty-catch",
];

const SOURCE: &str = "func f(a: Int, items: [Int]) {\n  if a == a {}\n  for i in 0...(items.count - 1) {}\n  do { try g() } catch {}\n}\n";

#[test]
fn check_WithoutNamingTheNorms_ReportsTheNormsOnByDefault() {
    let project = Project::new("defaults");
    project.write("A.swift", SOURCE);

    let output = project.run(&["check"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("[identical-operands]"), "{stdout}");
    assert!(stdout.contains("[no-count-minus-one-range]"), "{stdout}");
    assert!(stdout.contains("[empty-catch]"), "{stdout}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn check_WithOnly_ReportsTheNewNorms() {
    let project = Project::new("only");
    project.write("A.swift", SOURCE);

    let names = NORMS.join(",");
    let output = project.run(&["check", "--only", &names]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("A.swift:2:") && stdout.contains("[identical-operands]"), "{stdout}");
    assert!(stdout.contains("A.swift:3:") && stdout.contains("[no-count-minus-one-range]"), "{stdout}");
    assert!(stdout.contains("A.swift:4:") && stdout.contains("[empty-catch]"), "{stdout}");
}

#[test]
fn fix_WithRedundantNilCoalescing_RemovesTheTail() {
    let project = Project::new("fix");
    project.write("regula.toml", "[norms.redundant-nil-coalescing]\nenabled = true\n");
    project.write("A.swift", "let v = (try? load()) ?? nil\nlet w = (try? load()) ?? other\n");

    project.run(&["fix"]);
    assert_eq!(project.read("A.swift"), "let v = (try? load()) ?? nil\nlet w = (try? load()) ?? other\n");

    project.run(&["fix", "--unsafe"]);
    assert_eq!(project.read("A.swift"), "let v = try? load()\nlet w = (try? load()) ?? other\n");
}
