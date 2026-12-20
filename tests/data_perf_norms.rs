#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

const FORMATTER_IN_COMPUTED: &str = "formatter-in-computed-property";
const FETCH_IN_LOOP: &str = "fetch-in-loop";

fn check_only(name: &str, config: &str, files: &[(&str, &str)], norm: &str) -> Vec<serde_json::Value> {
    let project = Project::temporary(name);
    project.write("regula.toml", config);
    for &(path, source) in files {
        project.write(path, source);
    }
    let output = project.run(&["check", "--format", "json", "--only", norm]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    stdout(&output)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("valid JSON line"))
        .collect()
}

fn check_default(name: &str, config: &str, source: &str, norm: &str) -> Vec<serde_json::Value> {
    let project = Project::temporary(name);
    project.write("regula.toml", config);
    project.write("Sources/App/Sample.swift", source);
    let output = project.run(&["check", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    stdout(&output)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("valid JSON line"))
        .filter(|entry: &serde_json::Value| entry.get("norm").and_then(|v| v.as_str()) == Some(norm))
        .collect()
}

#[test]
fn formatterInComputedProperty_IsPendingAndRunsWhenEnabled() {
    let source = r#"
import Foundation
struct Event {
  let date: Date
  var label: String {
    DateFormatter().string(from: date)
  }
}
"#;
    let undecided = check_default("fmt-computed-default-pending", "", source, FORMATTER_IN_COMPUTED);
    assert!(undecided.is_empty(), "{undecided:#?}");

    let findings =
        check_default("fmt-computed-pending-enabled", "pending_norms = \"enable\"\n", source, FORMATTER_IN_COMPUTED);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    let msg = findings[0].get("message").and_then(|v| v.as_str()).unwrap_or("");
    assert!(msg.contains("static let"), "{msg}");
    assert!(msg.contains("Date.formatted(...)"), "{msg}");
}

#[test]
fn formatterInComputedProperty_FlagsAllTenFormattersInComputedProperty() {
    let source = r#"
import Foundation
struct Report {
  let date: Date
  let number: NSNumber
  let interval: TimeInterval
  let bytes: Int64
  let names: PersonNameComponents
  let measurement: Measurement<UnitLength>

  var f1: String { DateFormatter().string(from: date) }
  var f2: String { NumberFormatter().string(from: number) ?? "" }
  var f3: String { ISO8601DateFormatter().string(from: date) }
  var f4: String { MeasurementFormatter().string(from: measurement) }
  var f5: String { DateComponentsFormatter().string(from: interval) ?? "" }
  var f6: String { DateIntervalFormatter().string(from: date, to: date) }
  var f7: String { ByteCountFormatter().string(fromByteCount: bytes) }
  var f8: String { RelativeDateTimeFormatter().localizedString(for: date, relativeTo: date) }
  var f9: String { ListFormatter().string(from: ["a", "b"]) ?? "" }
  var f10: String { PersonNameComponentsFormatter().string(from: names) }
  var f11: String {
    get { Foundation.DateFormatter.init().string(from: date) }
  }
  var f12: String {
    let nf: NumberFormatter = .init()
    return nf.string(from: number) ?? ""
  }
  var f13: String {
    DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .none)
  }
  var f14: String {
    NumberFormatter.localizedString(from: number, number: .decimal)
  }
}
"#;
    let findings =
        check_only("fmt-computed-all-ten", "", &[("Sources/App/Sample.swift", source)], FORMATTER_IN_COMPUTED);
    assert_eq!(findings.len(), 14, "{findings:#?}");
    for finding in &findings {
        let msg = finding.get("message").and_then(|v| v.as_str()).unwrap_or("");
        assert!(msg.contains("static let"), "{msg}");
    }
    let f1_msg = findings[0].get("message").and_then(|v| v.as_str()).unwrap_or("");
    let f2_msg = findings[1].get("message").and_then(|v| v.as_str()).unwrap_or("");
    assert!(f1_msg.contains("Date.formatted(...)"), "{f1_msg}");
    assert!(!f2_msg.contains("Date.formatted(...)"), "{f2_msg}");
}

#[test]
fn formatterInComputedProperty_FlagsValueTypeExtensions() {
    let source = r#"
import Foundation
extension Date {
  var display: String { DateFormatter().string(from: self) }
  func iso() -> String { ISO8601DateFormatter().string(from: self) }
}
extension Int {
  func formattedCount() -> String { NumberFormatter().string(from: NSNumber(value: self)) ?? "" }
}
extension Double {
  var decimalText: String { NumberFormatter().string(from: NSNumber(value: self)) ?? "" }
}
extension Float {
  func text() -> String { NumberFormatter().string(from: NSNumber(value: self)) ?? "" }
}
extension Decimal {
  func currency() -> String { NumberFormatter().string(from: self as NSDecimalNumber) ?? "" }
}
extension TimeInterval {
  func durationText() -> String { DateComponentsFormatter().string(from: self) ?? "" }
}
extension Measurement {
  func displayString() -> String { MeasurementFormatter().string(from: self) }
}
extension Foundation.Date {
  func relative(to other: Date) -> String { RelativeDateTimeFormatter().localizedString(for: self, relativeTo: other) }
}
"#;
    let findings =
        check_only("fmt-computed-extensions", "", &[("Sources/App/Sample.swift", source)], FORMATTER_IN_COMPUTED);
    assert_eq!(findings.len(), 9, "{findings:#?}");
}

#[test]
fn formatterInComputedProperty_FlagsCellPreparationAndDrawingMethods() {
    let source = r#"
import Foundation

class MyCells {
  func tableView(_ tableView: Any, cellForRowAt indexPath: IndexPath) -> Any {
    _ = DateFormatter()
    return tableView
  }
  func tableView(_ tableView: Any, viewForHeaderInSection section: Int) -> Any? {
    _ = NumberFormatter()
    return nil
  }
  func tableView(_ tableView: Any, viewForFooterInSection section: Int) -> Any? {
    _ = ISO8601DateFormatter()
    return nil
  }
  func tableView(_ tableView: Any, willDisplay cell: Any, forRowAt indexPath: IndexPath) {
    _ = ByteCountFormatter()
  }
  func tableView(_ tableView: Any, viewFor tableColumn: Any?, row: Int) -> Any? {
    _ = ListFormatter()
    return nil
  }
  func collectionView(_ collectionView: Any, cellForItemAt indexPath: IndexPath) -> Any {
    _ = DateIntervalFormatter()
    return collectionView
  }
  func collectionView(_ collectionView: Any, willDisplay cell: Any, forItemAt indexPath: IndexPath) {
    _ = RelativeDateTimeFormatter()
  }
  func draw(_ rect: CGRect) {
    _ = DateComponentsFormatter()
  }
  func drawRect(_ dirtyRect: CGRect) {
    _ = MeasurementFormatter()
  }
  func layoutSubviews() {
    _ = PersonNameComponentsFormatter()
  }
  func layout() {
    _ = DateFormatter()
  }
}
"#;
    let findings = check_only("fmt-computed-ui", "", &[("Sources/App/Sample.swift", source)], FORMATTER_IN_COMPUTED);
    assert_eq!(findings.len(), 11, "{findings:#?}");
}

#[test]
fn formatterInComputedProperty_FlagsNonBodyComputedPropertyOnSwiftUIView() {
    let source = r#"
import SwiftUI
struct RowView: View {
  let date: Date
  var formattedDate: String {
    DateFormatter().string(from: date)
  }
  var body: some View {
    Text(DateFormatter().string(from: date))
  }
}
"#;
    let findings =
        check_only("fmt-computed-view-non-body", "", &[("Sources/App/Sample.swift", source)], FORMATTER_IN_COMPUTED);
    assert_eq!(findings.len(), 1, "{findings:#?}");
}

#[test]
fn formatterInComputedProperty_AllowsFactoriesStaticLazyViewBodyLoopsClosuresAndShadowing() {
    let source = r#"
import Foundation
import SwiftUI

struct Model {
  static let shared: DateFormatter = {
    let f = DateFormatter()
    return f
  }()
  static var staticComputed: String { DateFormatter().string(from: Date()) }
  class var classComputed: String { DateFormatter().string(from: Date()) }
  lazy var lazyFormatter: NumberFormatter = {
    let f = NumberFormatter()
    return f
  }()
  var factoryFormatter: DateFormatter { DateFormatter() }
  var optionalFactory: NumberFormatter? { NumberFormatter() }
  var setterOnly: String {
    get { "" }
    set { _ = DateFormatter() }
  }
  var closureInside: () -> DateFormatter {
    { DateFormatter() }
  }
  var loopInside: [String] {
    [Date()].map { DateFormatter().string(from: $0) }
  }
  var forLoopInside: String {
    for _ in 0..<2 {
      _ = NumberFormatter()
    }
    return ""
  }
  var withLocalClosure: String {
    let make = { DateFormatter() }
    return make().string(from: Date())
  }
  func regularHelper(_ date: Date) -> String {
    DateFormatter().string(from: date)
  }
  func makeFormatter() -> ISO8601DateFormatter {
    ISO8601DateFormatter()
  }
  func genericShadow<DateFormatter>(_ x: DateFormatter) -> String {
    ""
  }
}

extension Date {
  static let iso: ISO8601DateFormatter = { ISO8601DateFormatter() }()
  func makeDateFormatter() -> DateFormatter { DateFormatter() }
  func makeOptionalFormatter() -> Foundation.NumberFormatter? { NumberFormatter() }
  private enum Formatters {
    static let display = DateFormatter()
  }
  func loopInExtension(_ dates: [Date]) -> [String] {
    dates.map { DateFormatter().string(from: $0) }
  }
}

struct ContentView: View {
  let date: Date
  var body: some View {
    Text(DateFormatter().string(from: date))
  }
}

struct OtherView: View {
  let date: Date
  var body: some View {
    Text(ISO8601DateFormatter().string(from: date))
  }
}

struct LocalShadow {
  struct DateFormatter { func string(from: Date) -> String { "" } }
  var label: String { DateFormatter().string(from: Date()) }
}

func makeGeneric<NumberFormatter>() {
  struct S {
    var x: String { "" }
  }
  _ = S()
}
"#;
    let findings =
        check_only("fmt-computed-allows", "", &[("Sources/App/Sample.swift", source)], FORMATTER_IN_COMPUTED);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn formatterInComputedProperty_RespectsCrossFileShadowing() {
    let files = [
        (
            "Sources/App/Shadow.swift",
            "struct DateIntervalFormatter { func string(from: Date, to: Date) -> String { \"\" } }\n",
        ),
        (
            "Sources/App/Sample.swift",
            "import Foundation\nstruct S { var label: String { DateIntervalFormatter().string(from: Date(), to: Date()) } }\n",
        ),
    ];
    let findings = check_only("fmt-computed-cross-shadow", "", &files, FORMATTER_IN_COMPUTED);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn fetchInLoop_IsOffByDefault() {
    let source = r#"
import CoreData
func load(_ ctx: NSManagedObjectContext, _ ids: [String], _ req: NSFetchRequest<NSManagedObject>) {
  for _ in ids {
    _ = try? ctx.fetch(req)
  }
}
"#;
    let findings = check_default("fetch-loop-default-off", "", source, FETCH_IN_LOOP);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn fetchInLoop_FlagsCoreDataAndSwiftDataInLoops() {
    let source = r#"
import CoreData
import SwiftData
import SwiftUI

func coreDataCases(
  _ ctx: NSManagedObjectContext,
  _ optCtx: CoreData.NSManagedObjectContext?,
  _ container: NSPersistentContainer,
  _ obj: NSManagedObject,
  _ ids: [String],
  _ req: NSFetchRequest<NSManagedObject>
) {
  for _ in ids {
    _ = try? ctx.fetch(req)
  }
  var i = 0
  while i < ids.count {
    _ = try? ctx.count(for: req)
    i += 1
  }
  repeat {
    _ = try? optCtx?.fetch(req)
  } while false
  ids.forEach { _ in
    _ = try? container.viewContext.fetch(req)
  }
  _ = ids.map { _ in
    try? obj.managedObjectContext?.fetch(req)
  }
  let alias = container.viewContext
  _ = ids.compactMap { _ in
    try? alias.count(for: req)
  }
  for _ in 0..<3 {
    _ = try? NSManagedObjectContext(concurrencyType: .mainQueueConcurrencyType).fetch(req)
  }
}

func swiftDataCases<T: PersistentModel>(
  _ mc: ModelContext,
  _ container: ModelContainer,
  _ ids: [String],
  _ desc: FetchDescriptor<T>
) {
  for _ in ids {
    _ = try? mc.fetch(desc)
  }
  for _ in ids {
    _ = try? mc.fetch(desc, batchSize: 50)
  }
  _ = ids.filter { _ in
    ((try? mc.fetchCount(desc)) ?? 0) > 0
  }
  _ = ids.flatMap { _ in
    (try? mc.fetchIdentifiers(desc)) ?? []
  }
  for _ in ids {
    _ = try? mc.fetchIdentifiers(desc, batchSize: 50)
  }
  for _ in ids {
    _ = try? container.mainContext.fetch(desc)
  }
  let local = ModelContext(container)
  for _ in ids {
    _ = try? local.fetchCount(desc)
  }
}

struct EnvView<T: PersistentModel>: View {
  @Environment(\.modelContext) private var modelContext
  @Environment(\.managedObjectContext) private var moc
  let ids: [String]
  let desc: FetchDescriptor<T>
  let req: NSFetchRequest<NSManagedObject>

  func loadAll() {
    for _ in ids {
      _ = try? modelContext.fetch(desc)
      _ = try? moc.fetch(req)
    }
  }
  var body: some View { Text("") }
}

final class Repository {
  let context: NSManagedObjectContext
  init(context: NSManagedObjectContext) { self.context = context }
  func load(_ ids: [String], _ req: NSFetchRequest<NSManagedObject>) {
    for _ in ids {
      _ = try? self.context.fetch(req)
    }
  }
}
"#;
    let findings = check_only("fetch-loop-flags", "", &[("Sources/App/Sample.swift", source)], FETCH_IN_LOOP);
    assert_eq!(findings.len(), 17, "{findings:#?}");
}

#[test]
fn fetchInLoop_ExcludesPagingLoopsWithFetchOffset() {
    let source = r#"
import CoreData
import SwiftData

func pagedCoreData(_ ctx: NSManagedObjectContext, _ req: NSFetchRequest<NSManagedObject>) {
  var offset = 0
  while true {
    req.fetchOffset = offset
    let batch = (try? ctx.fetch(req)) ?? []
    if batch.isEmpty { break }
    offset += batch.count
  }
}

func pagedCoreDataCompound(_ ctx: NSManagedObjectContext, _ req: NSFetchRequest<NSManagedObject>) {
  var keepGoing = true
  repeat {
    let batch = (try? ctx.fetch(req)) ?? []
    req.fetchOffset += batch.count
    keepGoing = !batch.isEmpty
  } while keepGoing
}

func pagedSwiftData<T: PersistentModel>(_ mc: ModelContext, _ desc: FetchDescriptor<T>, _ pages: Int) {
  var descriptor = desc
  for page in 0..<pages {
    descriptor.fetchOffset = page * 100
    _ = try? mc.fetch(descriptor)
  }
}
"#;
    let findings = check_only("fetch-loop-paging", "", &[("Sources/App/Sample.swift", source)], FETCH_IN_LOOP);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn fetchInLoop_FlagsLoopThatOnlyReadsFetchOffsetWithoutUpdatingIt() {
    let source = r#"
import CoreData
func load(_ ctx: NSManagedObjectContext, _ req: NSFetchRequest<NSManagedObject>, _ ids: [String]) {
  for _ in ids {
    _ = req.fetchOffset
    _ = try? ctx.fetch(req)
  }
}
"#;
    let findings = check_only("fetch-loop-read-offset", "", &[("Sources/App/Sample.swift", source)], FETCH_IN_LOOP);
    assert_eq!(findings.len(), 1, "{findings:#?}");
}

#[test]
fn fetchInLoop_AllowsUnrelatedReceiversOutsideLoopsAndShadowing() {
    let source = r#"
import CoreData
import SwiftData

struct APIClient {
  func fetch(_ id: String) -> String { id }
}

func unrelated(_ apiClient: APIClient, _ context: APIClient, _ ids: [String]) {
  let session = APIClient()
  for id in ids {
    _ = apiClient.fetch(id)
    _ = session.fetch(id)
    _ = context.fetch(id)
  }
}

func outsideAndNonIterated(_ ctx: NSManagedObjectContext, _ req: NSFetchRequest<NSManagedObject>, _ opt: Int?) {
  _ = try? ctx.fetch(req)
  for item in (try? ctx.fetch(req)) ?? [] {
    _ = item
  }
  _ = opt.map { _ in
    try? ctx.fetch(req)
  }
}

func badArgShapes(_ mc: ModelContext, _ ctx: NSManagedObjectContext, _ ids: [String]) {
  for _ in ids {
    _ = mc.fetch()
    _ = mc.fetch(id: 1)
    _ = ctx.count(req)
  }
}

struct UntypedView {
  let context: UnknownWrapper
  func run(_ ids: [String]) {
    for id in ids {
      _ = context.fetch(id)
    }
  }
}

struct Shadowed {
  struct ModelContext { func fetch(_ x: Int) {} }
  func run(_ mc: ModelContext, _ ids: [Int]) {
    for id in ids {
      mc.fetch(id)
    }
  }
}

struct ShadowedViewContext {
  let viewContext: APIClient
  func run(_ ids: [String]) {
    for id in ids {
      _ = viewContext.fetch(id)
    }
  }
}

func crossContextInit(_ ids: [String], _ obj: Any) {
  let unknown = obj
  for _ in ids {
    _ = unknown.fetch(1)
  }
}
"#;
    let findings = check_only("fetch-loop-allows", "", &[("Sources/App/Sample.swift", source)], FETCH_IN_LOOP);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn fetchInLoop_RespectsCrossFileShadowing() {
    let files = [
        ("Sources/App/Shadow.swift", "struct ModelContext { func fetch(_ x: Int) {} }\n"),
        (
            "Sources/App/Sample.swift",
            "import SwiftData\nfunc f(_ mc: ModelContext, _ ids: [Int]) { for id in ids { mc.fetch(id) } }\n",
        ),
    ];
    let findings = check_only("fetch-loop-cross-shadow", "", &files, FETCH_IN_LOOP);
    assert!(findings.is_empty(), "{findings:#?}");
}
