#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str, config: &str) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", config);
        project.write("Sources/A.swift", SOURCE);
        project
    }

    fn findings(&self, arguments: &[&str]) -> Vec<String> {
        let output = self.run(arguments);
        assert!(matches!(output.status.code(), Some(0 | 1)), "{}", stderr(&output));
        stdout(&output)
            .lines()
            .filter_map(|line| line.split_once(": ").map(|(_, rest)| rest.split(' ').next().unwrap_or("").to_string()))
            .filter(|label| label.contains('['))
            .collect()
    }
}

const SOURCE: &str = "func a() {\n    print(try! b())\n}\n";
const ONLY: &[&str] = &["check", "--only", "no-print,no-force-try"];
const ALL: &[&str] = &["check"];

fn labels(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

#[test]
fn norms_WithTheBuiltInNorms_ShowsAGroupForEach() {
    let project = Project::new("table", "");

    let output = project.run(&["norms"]);

    let text = stdout(&output);
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
    assert_eq!(header[..4], ["NORM", "WRITTEN", "GROUP", "STATE"]);
    let groups: Vec<&str> = lines.map(|line| line.split_whitespace().nth(2).unwrap_or("")).collect();
    assert!(!groups.is_empty(), "{text}");
    let known = [
        "naming",
        "files",
        "style",
        "idioms",
        "lint",
        "safety",
        "concurrency",
        "testing",
        "architecture",
        "metrics",
        "suppression",
    ];
    assert!(groups.iter().all(|group| known.contains(group)), "{groups:?}");
    for group in known {
        assert!(groups.contains(&group), "no norm in {group}");
    }
}

#[test]
fn check_WithAGroupTurnedOff_RunsNoneOfItsNorms() {
    let project = Project::new("off", "[groups.lint]\nenabled = false\n");

    let found = project.findings(ALL);

    assert!(found.iter().all(|label| !label.contains("[no-print]")), "{found:?}");
    assert!(found.contains(&"warning[no-force-try]".to_string()), "{found:?}");
}

#[test]
fn check_WithAGroupOffAndOneOfItsNormsOn_RunsThatNorm() {
    let project = Project::new(
        "norm-wins",
        "[groups.lint]\nenabled = false\nseverity = \"info\"\n[norms.no-print]\nenabled = true\n",
    );

    let found = project.findings(ALL);

    assert!(found.contains(&"info[no-print]".to_string()), "{found:?}");
}

#[test]
fn check_WithBuiltinsOffAndAGroupOn_RunsOnlyTheNormsOfThatGroupThatAreOnByDefault() {
    let project = Project::new("builtins-off", "builtins = false\n[groups.safety]\nenabled = true\n");

    let found = project.findings(ALL);
    let listed = stdout(&project.run(&["norms"]));

    assert_eq!(found, labels(&["warning[no-force-try]"]));
    let states: Vec<(&str, &str)> = listed
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields[3] == "on").then_some((fields[0], fields[2]))
        })
        .collect();
    assert!(states.iter().all(|(_, group)| *group == "safety"), "{states:?}");
    let defaults = Project::new("builtins-default", "");
    let on_by_default = stdout(&defaults.run(&["norms"]))
        .lines()
        .skip(1)
        .filter(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            fields[2] == "safety" && fields[3] == "on"
        })
        .count();
    assert!(on_by_default > 0);
    assert_eq!(states.len(), on_by_default, "{states:?}");
}

#[test]
fn check_WithLocalizedSwiftPackageResources_EnablesSwiftUiTextBundleByDefault() {
    let project = Project::new("swiftui-text-bundle", "");
    project.write(
        "Package.swift",
        r#"// swift-tools-version: 5.9
import PackageDescription

let package = Package(name: "Demo", defaultLocalization: "en", targets: [
    .target(name: "Views", resources: [.process("Resources")]),
    .target(name: "Other")
])
"#,
    );
    let source = r#"import SwiftUI

let title = Text("Hello")
let icon = Label("Title", systemImage: "star")
let button = Button("Save") {}
"#;
    project.write("Sources/Views/Content.swift", source);
    project.write("Sources/Other/Content.swift", source);
    let output = project.run(ALL);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    let findings: Vec<_> = text.lines().filter(|line| line.contains("warning[swiftui-text-bundle]")).collect();
    assert_eq!(findings.len(), 3, "{text}");
    assert!(findings.iter().all(|line| line.contains("Sources/Views/Content.swift")), "{findings:?}");
}

#[test]
fn check_WithAGroupSeverity_AppliesItUnlessTheNormSetsItsOwn() {
    let group = Project::new("severity", "[groups.lint]\nseverity = \"info\"\n");
    let own =
        Project::new("severity-own", "[groups.lint]\nseverity = \"info\"\n[norms.no-print]\nseverity = \"warning\"\n");

    let grouped = group.findings(ONLY);
    let owned = own.findings(ONLY);

    assert_eq!(grouped, labels(&["info[no-print]", "warning[no-force-try]"]));
    assert_eq!(owned, labels(&["warning[no-print]", "warning[no-force-try]"]));
}

#[test]
fn check_WithAGroupInAnInheritedFile_MergesItKeyByKey() {
    let project = Project::new("inherit", "inherit = [\"base.toml\"]\n[groups.lint]\nenabled = true\n");
    project.write("base.toml", "[groups.lint]\nseverity = \"info\"\nenabled = false\n");

    let found = project.findings(ONLY);
    let shown = stdout(&project.run(&["norms", "no-print"]));

    assert_eq!(found, labels(&["info[no-print]", "warning[no-force-try]"]));
    assert!(shown.contains("enabled = true # from regula.toml (groups.lint)\n"), "{shown}");
    assert!(shown.contains("severity = \"info\" # default \"warning\"; from base.toml (groups.lint)\n"), "{shown}");
}

#[test]
fn check_WithAnOverrideOfAGroup_AppliesItToThoseFilesUnlessTheNormSetsItsOwn() {
    let config = "[[overrides]]\nfiles = [\"Scripts/**\"]\n[overrides.groups.lint]\nenabled = false\n[overrides.groups.safety]\nseverity = \"info\"\n";
    let project = Project::new("override", config);
    project.write("Scripts/B.swift", SOURCE);
    let pinned = Project::new("override-pinned", &format!("[norms.no-print]\nenabled = true\n{config}"));
    pinned.write("Scripts/B.swift", SOURCE);
    let two = |label: &String| label.contains("[no-print]") || label.contains("[no-force-try]");

    let found: Vec<String> = project.findings(ALL).into_iter().filter(two).collect();
    let forced = project.findings(ONLY);
    let kept: Vec<String> = pinned.findings(ALL).into_iter().filter(two).collect();

    assert_eq!(found, labels(&["info[no-force-try]", "warning[no-print]", "warning[no-force-try]"]));
    assert_eq!(forced, labels(&["info[no-force-try]", "warning[no-print]", "warning[no-force-try]"]));
    assert_eq!(
        kept,
        labels(&["warning[no-print]", "info[no-force-try]", "warning[no-print]", "warning[no-force-try]"])
    );
}

#[test]
fn check_WithALuaNormInAGroup_FollowsThatGroup() {
    let norm = |group: &str| {
        format!(
            "regula.norm {{\n  id = \"no-a\",\n  {group}\n  check = function(file)\n    file:report {{ start = 0, finish = 1, message = \"No a.\" }}\n  end,\n  examples = {{ invalid = {{ \"let a = 1\\n\" }} }},\n}}\n"
        )
    };
    let grouped = Project::new("lua", "builtins = false\nlua = [\"no-a.lua\"]\n[groups.testing]\nenabled = false\n");
    grouped.write("no-a.lua", &norm("group = \"testing\","));
    let plain =
        Project::new("lua-plain", "builtins = false\nlua = [\"no-a.lua\"]\n[groups.testing]\nenabled = false\n");
    plain.write("no-a.lua", &norm(""));

    let off = grouped.findings(ALL);
    let on = plain.findings(ALL);
    let listed = stdout(&grouped.run(&["norms"]));
    let listed_plain = stdout(&plain.run(&["norms"]));

    assert_eq!(off, Vec::<String>::new());
    assert_eq!(on, labels(&["warning[no-a]"]));
    assert!(listed.lines().any(|line| line.starts_with("no-a ") && line.split_whitespace().nth(2) == Some("testing")));
    assert!(listed_plain.lines().any(|line| line.starts_with("no-a ") && line.split_whitespace().nth(2) == Some("-")));
}

#[test]
fn check_WithALuaNormInAnUnknownGroup_ExitsTwoAndNamesTheGroups() {
    let project = Project::new("lua-unknown", "builtins = false\nlua = [\"no-a.lua\"]\n");
    project.write(
        "no-a.lua",
        "regula.norm {\n  id = \"no-a\",\n  group = \"tests\",\n  check = function(file) end,\n  examples = { valid = { \"let a = 1\\n\" } },\n}\n",
    );

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("no-a: group takes one of naming, files, style"), "{}", stderr(&output));
}

#[test]
fn docs_WithTheBuiltInNorms_ShowsEachNormsGroupAndListsTheGroups() {
    let project = Project::new("docs", "");

    let output = project.run(&["docs", "--out", "site"]);

    let page = std::fs::read_to_string(project.root.join("site/index.html")).unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(page.contains("<h3 id=\"group-lint\">lint</h3>"), "no lint group");
    assert!(page.contains("<li>Group: lint</li>"), "no group line");
    assert!(page.contains("<code>[groups.NAME] enabled</code>"), "no setting");
}

macro_rules! refused_groups {
    ($($test:ident: $config:expr => $expected:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let project = Project::new(stringify!($test), $config);

                let output = project.run(&["check"]);

                assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
                assert!(stderr(&output).contains($expected), "{}", stderr(&output));
            }
        )*
    };
}

refused_groups! {
    check_WithAnUnknownGroup_ExitsTwoAndNamesTheGroups: "[groups.tests]\nenabled = false\n" => "groups.tests: regula has no group \"tests\"; the groups are naming, files, style, idioms, lint, safety, concurrency, testing, architecture, metrics, suppression",
    check_WithAnUnknownGroupInAnOverride_ExitsTwo: "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.groups.tests]\nenabled = false\n" => "overrides[0].groups.tests: regula has no group",
    check_WithAnOptionInAGroup_ExitsTwo: "[groups.metrics]\nmax = 3\n" => "groups.metrics.max is not a setting of a group",
    check_WithAWrongSeverityInAGroup_ExitsTwo: "[groups.lint]\nseverity = \"fatal\"\n" => "groups.lint.severity takes",
    check_WithAGroupThatIsNotATable_ExitsTwo: "[groups]\nlint = false\n" => "groups.lint takes a table of settings",
}
