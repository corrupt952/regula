#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }
}

fn fixture(project: &Project) {
    project.write(
        "A.swift",
        "struct Box {\n  func compute(_ x: Int, y: Int) -> Int {\n    if x > 0 {\n      return x\n    } else {\n      return y\n    }\n  }\n}\n",
    );
    project.write("B.swift", "func top(_ enabled: Bool) {\n  guard enabled else { return }\n}\n");
}

#[test]
fn metrics_JsonFormat_ReportsEveryMetricAndTheSummary() {
    let project = Project::new("json");
    fixture(&project);

    let output = project.run(&["metrics", "--format", "json"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "{\"files\":[{\"path\":\"A.swift\",\"lines\":9,\"types\":[{\"name\":\"Box\",\"kind\":\"struct\",\"line\":1,\"body_lines\":7}],\"functions\":[{\"name\":\"compute\",\"owner\":\"Box\",\"line\":2,\"body_lines\":5,\"cyclomatic_complexity\":2,\"cognitive_complexity\":2,\"max_nesting\":1,\"parameter_count\":2}]},{\"path\":\"B.swift\",\"lines\":3,\"types\":[],\"functions\":[{\"name\":\"top\",\"owner\":null,\"line\":1,\"body_lines\":1,\"cyclomatic_complexity\":2,\"cognitive_complexity\":1,\"max_nesting\":0,\"parameter_count\":1}]}],\"summary\":{\"file_count\":2,\"total_lines\":12,\"type_count\":1,\"function_count\":2,\"max_file_lines\":9,\"max_function_lines\":5,\"max_cyclomatic_complexity\":2,\"max_cognitive_complexity\":2,\"max_nesting\":1}}\n"
    );
}

#[test]
fn metrics_DefaultTextFormat_PrintsAReadableBreakdownAndSucceeds() {
    let project = Project::new("text");
    fixture(&project);

    let output = project.run(&["metrics"]);
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(text.contains("2 files, 12 total lines, 1 type, 2 functions"), "{text}");
    assert!(text.contains("A.swift (9 lines)"), "{text}");
    assert!(
        text.contains("Box.compute at line 2: 5 body lines, cyclomatic 2, cognitive 2, nesting 1, 2 parameters"),
        "{text}"
    );
}

#[test]
fn metrics_JobsOneAndFour_ProduceIdenticalJson() {
    let project = Project::new("jobs");
    fixture(&project);

    let one = project.run(&["metrics", "--format", "json", "--jobs", "1"]);
    let four = project.run(&["metrics", "--format", "json", "--jobs", "4"]);

    assert_eq!(one.status.code(), Some(0), "{}", stderr(&one));
    assert_eq!(four.status.code(), Some(0), "{}", stderr(&four));
    assert_eq!(stdout(&one), stdout(&four));
}

#[test]
fn metrics_StdinPath_MeasuresTheProvidedSource() {
    let project = Project::new("stdin");
    let output = project.run_with_input(
        &["metrics", "--format", "json", "--stdin", "Foo.swift"],
        "func greet() {\n  print(\"hi\")\n}\n",
    );

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "{\"files\":[{\"path\":\"Foo.swift\",\"lines\":3,\"types\":[],\"functions\":[{\"name\":\"greet\",\"owner\":null,\"line\":1,\"body_lines\":1,\"cyclomatic_complexity\":1,\"cognitive_complexity\":0,\"max_nesting\":0,\"parameter_count\":0}]}],\"summary\":{\"file_count\":1,\"total_lines\":3,\"type_count\":0,\"function_count\":1,\"max_file_lines\":3,\"max_function_lines\":1,\"max_cyclomatic_complexity\":1,\"max_cognitive_complexity\":0,\"max_nesting\":0}}\n"
    );
}

#[test]
fn metrics_InvalidFormat_ExitsTwoWithACommandSpecificMessage() {
    let project = Project::new("format");

    let output = project.run(&["metrics", "--format", "yaml"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--format for metrics takes text or json"), "{}", stderr(&output));
}

#[test]
fn metrics_ConfigAndGitignore_ExcludeFilesFromTheWalk() {
    let project = Project::new("filters");
    project.git(&["init", "--quiet"]);
    project.write("custom.toml", "include = [\"Sources/**\"]\nexclude = [\"Sources/Excluded.swift\"]\n");
    project.write(".gitignore", "Sources/Ignored.swift\n");
    project.write("Sources/Kept.swift", "func kept() {}\n");
    project.write("Sources/Excluded.swift", "func excluded() {}\n");
    project.write("Sources/Ignored.swift", "func ignored() {}\n");

    let output = project.run(&["metrics", "--config", "custom.toml", "--format", "json"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("\"path\":\"Sources/Kept.swift\""), "{}", stdout(&output));
    assert!(!stdout(&output).contains("Excluded.swift"), "{}", stdout(&output));
    assert!(!stdout(&output).contains("Ignored.swift"), "{}", stdout(&output));
    assert!(stdout(&output).contains("\"file_count\":1"), "{}", stdout(&output));
}
