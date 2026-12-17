#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stdout};

impl Project {
    fn new(name: &str, config: &str) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", config);
        project
    }
}

const NEW_NORMS: [&str; 6] = [
    "for-where",
    "no-fallthrough-only",
    "prefer-type-checking",
    "toggle-bool",
    "superfluous-else",
    "singleton-declaration",
];

const ENABLED: &str = "[norms.for-where]
enabled = true
[norms.no-fallthrough-only]
enabled = true
[norms.prefer-type-checking]
enabled = true
[norms.toggle-bool]
enabled = true
[norms.superfluous-else]
enabled = true
[norms.singleton-declaration]
enabled = true
";

const SOURCE: &str = "final class Cache {
  static let shared = Cache()
  var flag = false

  func run(items: [Item], value: Any) {
    for item in items {
      if item.ready { use(item) }
    }
    flag = !flag
    let known = value as? Item != nil
    if known {
      return
    } else {
      use(value)
    }
    switch kind {
    case 1:
      fallthrough
    case 2:
      use(kind)
    default:
      break
    }
  }
}
";

const CLEAN_SOURCE: &str = "final class Cache {
  private static let shared = Cache()
  static let `default` = Cache()

  func run(items: [Item], value: Any) {
    for item in items where item.ready {
      use(item)
    }
    for item in items {
      if let id = item.id, item.ready { use(id) }
      if item.ready && item.visible { use(item) }
      if item.ready { use(item) } else { skip(item) }
    }
    flag.toggle()
    other = !flag
    items[next()] = !items[next()]
    let known = value is Item
    let optional = value as? Item? != nil
    let compared = (value as? Item) != nil
    let fallback = other ?? value as? Item != nil
    if known {
      use(value)
    } else {
      return
    }
    if #available(macOS 14, *) {
      return
    } else {
      use(value)
    }
    switch kind {
    case 1:
      use(kind)
      fallthrough
    case 2:
      use(kind)
    default:
      break
    }
  }
}
";

const ON_BY_DEFAULT: [&str; 4] = ["for-where", "no-fallthrough-only", "prefer-type-checking", "toggle-bool"];

#[test]
fn newNorms_WithoutEnablingThem_ReportOnlyTheOnesOnByDefault() {
    let project = Project::new("off", "");
    project.write("Cache.swift", SOURCE);

    let output = project.run(&["check"]);

    let text = stdout(&output);
    for id in NEW_NORMS {
        let expected = usize::from(ON_BY_DEFAULT.contains(&id));
        assert_eq!(text.matches(&format!("[{id}]")).count(), expected, "{id}: {text}");
    }
}

#[test]
fn newNorms_WhenEnabled_EachReportsOnce() {
    let project = Project::new("on", ENABLED);
    project.write("Cache.swift", SOURCE);

    let output = project.run(&["check"]);

    let text = stdout(&output);
    for id in NEW_NORMS {
        assert_eq!(text.matches(&format!("[{id}]")).count(), 1, "{id}: {text}");
    }
}

#[test]
fn newNorms_OnTrickyValidSource_ReportNothing() {
    let project = Project::new("clean", ENABLED);
    project.write("Cache.swift", CLEAN_SOURCE);

    let output = project.run(&["check"]);

    let text = stdout(&output);
    for id in NEW_NORMS {
        assert!(!text.contains(&format!("[{id}]")), "{id}: {text}");
    }
}

#[test]
fn fix_WithTheSafeNorms_RewritesToggleAndTypeChecks() {
    let project = Project::new("fix", ENABLED);
    project.write("Cache.swift", SOURCE);

    project.run(&["fix"]);

    let fixed = project.read("Cache.swift");
    assert!(fixed.contains("    flag.toggle()\n"), "{fixed}");
    assert!(fixed.contains("let known = value is Item\n"), "{fixed}");
    assert!(fixed.contains("static let shared = Cache()"), "{fixed}");
}

#[test]
fn singletonDeclaration_WithAllowedType_ReportsOtherTypesOnly() {
    let project = Project::new("allowed", "[norms.singleton-declaration]\nenabled = true\nallowed = [\"Logger\"]\n");
    project.write("Logger.swift", "final class Logger {\n  static let shared = Logger()\n}\n");
    project.write("Cache.swift", "final class Cache {\n  static let shared = Cache()\n}\n");

    let output = project.run(&["check"]);

    let text = stdout(&output);
    assert!(text.contains("Cache.swift"), "{text}");
    assert!(!text.contains("Logger.swift"), "{text}");
}

#[test]
fn finalClass_WithOpenDisallowed_ReportsOpenClasses() {
    let source = "open class Plugin {}\n";
    let allowed = Project::new("open-allowed", "[norms.final-class]\nenabled = true\n");
    allowed.write("Plugin.swift", source);
    let forbidden = Project::new("open-forbidden", "[norms.final-class]\nenabled = true\nenforced_style = \"final\"\n");
    forbidden.write("Plugin.swift", source);

    assert!(!stdout(&allowed.run(&["check"])).contains("[final-class]"));
    assert!(stdout(&forbidden.run(&["check"])).contains("[final-class]"));
}

#[test]
fn fatalErrorMessage_WithCalls_ReportsEachNamedCall() {
    let source = "func f() {\n  fatalError()\n  preconditionFailure()\n  assertionFailure()\n}\n";
    let by_default = Project::new("calls-default", "");
    by_default.write("F.swift", source);
    let widened = Project::new(
        "calls-widened",
        "[norms.fatal-error-message]\ncalls = [\"fatalError\", \"preconditionFailure\", \"assertionFailure\"]\n",
    );
    widened.write("F.swift", source);

    let narrow = stdout(&by_default.run(&["check"]));
    let wide = stdout(&widened.run(&["check"]));

    assert_eq!(narrow.matches("[fatal-error-message]").count(), 1, "{narrow}");
    assert_eq!(wide.matches("[fatal-error-message]").count(), 3, "{wide}");
}
