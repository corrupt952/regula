#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stdout};

const VIEW: &str = "import SwiftUI

struct Rows: View {
  var body: some View {
    List {
      ForEach(items) { item in
        if item.visible {
          Text(item.name)
        }
      }
    }
    .onAppear { _ = try? Data(contentsOf: fileURL) }
    .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { newWidth in
      width = newWidth
    }
  }

  @State private var width: CGFloat = 0
}
";

const LOOP: &str = "func render(_ dates: [Date]) {
  for date in dates {
    use(DateComponentsFormatter().string(from: date))
    use(NumberFormatter.localizedString(from: 1, number: .decimal))
  }
}
";

const BODY: &str = "import SwiftUI

struct Price: View {
  var body: some View {
    Text(NumberFormatter().string(from: 1) ?? \"\")
  }
}
";

const PENDING: [&str; 3] = ["foreach-constant-views", "sync-read-on-main", "guarded-layout-write"];

fn project(name: &str, config: &str) -> Project {
    let project = Project::temporary(name);
    project.write("regula.toml", &format!("{config}\n[norms.expensive-init-in-body]\nenabled = true\n"));
    project.write("Rows.swift", VIEW);
    project.write("Loop.swift", LOOP);
    project.write("Price.swift", BODY);
    project
}

fn check(project: &Project, extra: &[&str]) -> String {
    let mut arguments = vec!["check"];
    arguments.extend_from_slice(extra);
    stdout(&project.run(&arguments))
}

fn without_pending(report: &str) -> String {
    report
        .lines()
        .filter(|line| PENDING.iter().all(|id| !line.contains(&format!("[{id}]"))))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn check_WithUndecidedPendingNorms_ReportsNoneOfTheNewNorms() {
    let project = project("swiftui-off", "");

    let report = check(&project, &[]);

    for id in PENDING {
        assert!(!report.contains(&format!("[{id}]")), "{id}: {report}");
    }
}

#[test]
fn check_WithEnablePending_ReportsEachNewNormOnItsLine() {
    let project = project("swiftui-flag", "");

    let report = check(&project, &["--enable-pending"]);

    assert!(report.contains("Rows.swift:7:9: warning[foreach-constant-views]"), "{report}");
    assert!(report.contains("Rows.swift:12:26: warning[sync-read-on-main]"), "{report}");
    assert!(report.contains("Rows.swift:14:7: warning[guarded-layout-write]"), "{report}");
}

#[test]
fn check_WithEnablePending_LeavesEveryOtherFindingUnchanged() {
    let project = project("swiftui-others", "");

    let without = check(&project, &[]);
    let with = check(&project, &["--enable-pending"]);

    assert_eq!(
        without_pending(&with).lines().filter(|line| line.contains("[")).count(),
        without.lines().filter(|line| line.contains("[")).count()
    );
    assert_eq!(
        without_pending(&with)
            .lines()
            .filter(|line| line.contains("warning[") || line.contains("error["))
            .collect::<Vec<_>>(),
        without.lines().filter(|line| line.contains("warning[") || line.contains("error[")).collect::<Vec<_>>()
    );
}

#[test]
fn check_WithOneNormEnabledInItsOwnTable_ReportsOnlyThatNorm() {
    for id in PENDING {
        let project = project("swiftui-table", &format!("[norms.{id}]\nenabled = true\n"));

        let report = check(&project, &[]);

        for other in PENDING {
            assert_eq!(report.contains(&format!("[{other}]")), other == id, "{id} {other}: {report}");
        }
    }
}

#[test]
fn check_WithPendingNormsEnabledOrDisabledInTheConfig_FollowsTheSetting() {
    let enabled = project("swiftui-enable", "pending_norms = \"enable\"\n");
    let disabled = project("swiftui-disable", "pending_norms = \"disable\"\n");
    let overridden =
        project("swiftui-override", "pending_norms = \"disable\"\n\n[norms.sync-read-on-main]\nenabled = true\n");

    let report = check(&enabled, &[]);
    for id in PENDING {
        assert!(report.contains(&format!("[{id}]")), "{id}: {report}");
    }
    let report = check(&disabled, &[]);
    for id in PENDING {
        assert!(!report.contains(&format!("[{id}]")), "{id}: {report}");
    }
    let report = check(&overridden, &[]);
    assert!(report.contains("[sync-read-on-main]"), "{report}");
    assert!(!report.contains("[foreach-constant-views]"), "{report}");
}

#[test]
fn check_WithSyncReadOnMainEnabled_LeavesTestFilesOut() {
    let project = project("swiftui-tests", "[norms.sync-read-on-main]\nenabled = true\n");
    project.write("AppTests/RowsTests.swift", VIEW);
    project.write("Tests/RowsSpec.swift", VIEW);

    let report = check(&project, &[]);

    let reads: Vec<&str> = report.lines().filter(|line| line.contains("[sync-read-on-main]")).collect();
    assert_eq!(reads.len(), 1, "{report}");
    assert!(reads[0].starts_with("Rows.swift:12:26: warning[sync-read-on-main]"), "{report}");
}

#[test]
fn check_WithFormatterNormsByDefault_ReportsTheNewFormsWithoutEnablingAnything() {
    let project = project("swiftui-widened", "");

    let report = check(&project, &[]);

    assert!(report.contains("Loop.swift:3:9: warning[formatter-in-loop]"), "{report}");
    assert!(report.contains("Loop.swift:4:9: warning[formatter-in-loop]"), "{report}");
    assert!(report.contains("Price.swift:5:10: warning[expensive-init-in-body]"), "{report}");
}

#[test]
fn check_WithAUserTypeOfTheSameNameInAnotherFile_ReportsNoWidenedForm() {
    let project = project("swiftui-shadow", "pending_norms = \"enable\"\n");
    project.write(
        "Types.swift",
        "struct DateComponentsFormatter {}\nstruct NumberFormatter {}\nstruct Data {}\nstruct View {}\n",
    );

    let report = check(&project, &[]);

    assert!(!report.contains("[formatter-in-loop]"), "{report}");
    assert!(!report.contains("[expensive-init-in-body]"), "{report}");
    assert!(!report.contains("[sync-read-on-main]"), "{report}");
}

#[test]
fn check_WithAnUnrelatedTypeInAnotherFile_KeepsTheFindings() {
    let project = project("swiftui-unrelated", "pending_norms = \"enable\"\n");
    project.write("Types.swift", "struct Unrelated {}\n");

    let report = check(&project, &[]);

    for id in [
        "formatter-in-loop",
        "expensive-init-in-body",
        "sync-read-on-main",
        "foreach-constant-views",
        "guarded-layout-write",
    ] {
        assert!(report.contains(&format!("[{id}]")), "{id}: {report}");
    }
}

#[test]
fn check_WithAnOnGeometryChangeDeclaredInAnotherFile_ReportsNoLayoutWrite() {
    let project = project("swiftui-callback", "[norms.guarded-layout-write]\nenabled = true\n");
    project.write(
        "Callbacks.swift",
        "extension View {\n  func onGeometryChange(for type: CGFloat.Type, action: () -> Void) -> some View { self }\n}\n",
    );

    let report = check(&project, &[]);

    assert!(!report.contains("[guarded-layout-write]"), "{report}");
}

#[test]
fn check_WithRefinedSwiftUiNorms_ReportsEmptyViewMainActorAndUnrelatedComparisonGuards() {
    let project = Project::temporary("swiftui-refined");
    project.write("regula.toml", "pending_norms = \"enable\"\n");
    project.write(
        "Refined.swift",
        "import SwiftUI

struct Refined: View {
  @State private var width: Float = 0
  let isEnabled = true
  let loadSendable = { try? Data(contentsOf: fileURL) }

  var body: some View {
    List {
      ForEach(items) { item in
        if item.visible { Text(item.name) } else { EmptyView() }
      }
    }
    .onAppear {
      Task.detached { @MainActor in _ = try? Data(contentsOf: fileURL) }
      Task { @concurrent in _ = try? Data(contentsOf: fileURL) }
    }
    .onGeometryChange(for: Swift.Float.self, of: { Float($0.size.width) }) { newWidth in
      if isEnabled == true { width = newWidth }
    }
    .onGeometryChange(for: CoreGraphics.CGFloat.self, of: { $0.size.width }) { newWidth in
      if newWidth.isLess(than: 100) { width = Float(newWidth) }
    }
  }
}
",
    );

    let report = check(&project, &[]);

    assert!(report.contains("Refined.swift:11:9: warning[foreach-constant-views]"), "{report}");
    assert!(report.contains("Refined.swift:6:29: warning[sync-read-on-main]"), "{report}");
    assert!(report.contains("Refined.swift:15:46: warning[sync-read-on-main]"), "{report}");
    assert!(!report.contains("Refined.swift:16:"), "{report}");
    assert!(report.contains("Refined.swift:19:30: warning[guarded-layout-write]"), "{report}");
    assert!(!report.contains("Refined.swift:22:"), "{report}");
}

#[test]
fn check_WithSwiftUiIdentityNorms_ReportsVolatileIdsAndRespectsCrossFileShadowing() {
    let project = Project::temporary("swiftui-identity");
    project.write("regula.toml", "pending_norms = \"enable\"\n");
    project.write(
        "Identity.swift",
        "import SwiftUI

struct VolatileView: View {
  @State private var token = UUID()
  var body: some View {
    VStack {
      Text(\"a\").id(UUID())
      Text(\"b\").id(Date.now)
      Text(\"c\").id(Int.random(in: 0..<10))
      Text(\"d\").id(arc4random())
      Text(\"e\").id(CFAbsoluteTimeGetCurrent())
      Text(\"f\").id(CACurrentMediaTime())
      Text(\"ok\").id(token)
    }
  }
}

struct UnstableItem: Identifiable {
  var id: UUID { UUID() }
}

struct StableItem: Identifiable {
  let id = UUID()
  let name: String
}

struct ExtItem { let name: String }
extension ExtItem: Identifiable {
  var id: Date { Date.now }
}
",
    );

    let report = check(&project, &[]);

    assert!(report.contains("Identity.swift:7:20: warning[swiftui-id-uuid]"), "{report}");
    assert!(report.contains("Identity.swift:8:20: warning[swiftui-id-uuid]"), "{report}");
    assert!(report.contains("Identity.swift:9:20: warning[swiftui-id-uuid]"), "{report}");
    assert!(report.contains("Identity.swift:10:20: warning[swiftui-id-uuid]"), "{report}");
    assert!(report.contains("Identity.swift:11:20: warning[swiftui-id-uuid]"), "{report}");
    assert!(report.contains("Identity.swift:12:20: warning[swiftui-id-uuid]"), "{report}");
    assert!(!report.contains("Identity.swift:13:"), "{report}");
    assert!(report.contains("Identity.swift:19:18: warning[unstable-identifiable-id]"), "{report}");
    assert!(!report.contains("Identity.swift:23:"), "{report}");
    assert!(report.contains("Identity.swift:29:18: warning[unstable-identifiable-id]"), "{report}");

    project.write("Shadow.swift", "struct Date {}\n");
    let shadowed = check(&project, &[]);
    assert!(shadowed.contains("Identity.swift:7:20: warning[swiftui-id-uuid]"), "{shadowed}");
    assert!(!shadowed.contains("Identity.swift:8:20: warning[swiftui-id-uuid]"), "{shadowed}");
    assert!(!shadowed.contains("Identity.swift:29:18: warning[unstable-identifiable-id]"), "{shadowed}");
    assert!(shadowed.contains("Identity.swift:19:18: warning[unstable-identifiable-id]"), "{shadowed}");
}

#[test]
fn check_WithNewSwiftUiPerfNorms_RespectsDefaultsAndCrossFileShadowing() {
    let project = Project::temporary("swiftui-performance-norms");
    project.write("regula.toml", "");
    project.write(
        "Perf.swift",
        "import SwiftUI

struct Rows: View {
  let items: [Item]
  var filteredItems: [Item] { items.filter { $0.isActive } }
  var lightItems: [Item] { items }

  var body: some View {
    VStack {
      ForEach(items.sorted { $0.name < $1.name }) { Text($0.name) }
      ForEach(filteredItems) { Text($0.name) }
      ForEach(lightItems) { Text($0.name) }
    }
  }
}

extension View {
  @ViewBuilder
  func `if`<Content: View>(_ condition: Bool, transform: (Self) -> Content) -> some View {
    if condition {
      transform(self)
    } else {
      self
    }
  }

  @ViewBuilder
  func adapted() -> some View {
    if #available(iOS 17, *) {
      self.padding()
    } else {
      self
    }
  }
}

struct Card<Content: View>: View {
  @ViewBuilder let content: () -> Content
  let onTap: () -> Void
  var body: some View { content() }
}
",
    );

    let undecided_report = check(&project, &[]);
    assert!(!undecided_report.contains("[foreach-computed-data]"), "{undecided_report}");
    assert!(!undecided_report.contains("[swiftui-conditional-modifier-extension]"), "{undecided_report}");
    assert!(!undecided_report.contains("[swiftui-stored-view-closure]"), "{undecided_report}");

    project.write("regula.toml", "pending_norms = \"enable\"\n");
    let default_report = check(&project, &[]);
    assert!(default_report.contains("Perf.swift:10:15: warning[foreach-computed-data]"), "{default_report}");
    assert!(default_report.contains("Perf.swift:11:15: warning[foreach-computed-data]"), "{default_report}");
    assert!(!default_report.contains("Perf.swift:12:"), "{default_report}");
    assert!(
        default_report.contains("Perf.swift:19:8: warning[swiftui-conditional-modifier-extension]"),
        "{default_report}"
    );
    assert!(!default_report.contains("Perf.swift:28:"), "{default_report}");
    assert!(!default_report.contains("[swiftui-stored-view-closure]"), "{default_report}");

    project.write("regula.toml", "pending_norms = \"enable\"\n[norms.swiftui-stored-view-closure]\nenabled = true\n");
    let enabled_report = check(&project, &[]);
    assert!(enabled_report.contains("Perf.swift:38:20: warning[swiftui-stored-view-closure]"), "{enabled_report}");
    assert!(!enabled_report.contains("Perf.swift:39:"), "{enabled_report}");

    project.write("Shadow.swift", "struct ForEach<T> {}\nprotocol View {}\n");
    let shadowed_report = check(&project, &[]);
    assert!(!shadowed_report.contains("[foreach-computed-data]"), "{shadowed_report}");
    assert!(!shadowed_report.contains("[swiftui-conditional-modifier-extension]"), "{shadowed_report}");
    assert!(!shadowed_report.contains("[swiftui-stored-view-closure]"), "{shadowed_report}");
}
