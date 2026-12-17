#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout, write_file};

impl Project {
    fn new(name: &str, config: &str) -> Self {
        let project = Self::temporary(name).with_home();
        project.write("regula.toml", config);
        project
    }

    fn beside_name(&self) -> String {
        self.sibling("beside").file_name().unwrap().to_string_lossy().to_string()
    }

    fn beside(&self, path: &str, text: &str) {
        write_file(&self.sibling("beside").join(path), text.as_bytes());
    }

    fn write_home(&self, path: &str, text: &str) {
        write_file(&self.home().join(path), text.as_bytes());
    }
}

#[test]
fn check_WithASubclassInAnotherFile_LeavesTheSuperclassAloneOnEveryThreadCount() {
    let project = Project::new("final-class", "[norms.final-class]\nenabled = true\n");
    project.write("Base.swift", "class Base {}\nclass Store {}\n");
    project.write("Child.swift", "final class Child: Base {}\n");

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "final-class", "--jobs", jobs]));

        assert!(text.contains("Base.swift:2:7"), "{text}");
        assert!(!text.contains("Base.swift:1:"), "{text}");
        assert!(text.contains("2 files, 0 errors, 1 warnings"), "{text}");
    }
}

#[test]
fn check_WithAnAspectRatioMethodInAnotherFile_ReportsTheCallWithoutAFix() {
    let project = Project::new("aspect-ratio", "");
    let call = "import SwiftUI\nlet a = image.aspectRatio(contentMode: .fit)\n";
    project.write("View.swift", call);
    project.write("Picture.swift", "struct Picture {\n  func aspectRatio(contentMode: Mode) -> Picture { self }\n}\n");

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "legacy-swiftui-aspect-ratio", "--jobs", jobs]));

        assert!(text.contains("View.swift:2:15"), "{text}");
        assert!(text.contains("1 warnings, 0 fixable"), "{text}");
    }
    project.write("Picture.swift", "struct Picture {\n  var aspectRatio: Double { 1 }\n}\n");

    let text = stdout(&project.run(&["check", "--only", "legacy-swiftui-aspect-ratio"]));

    assert!(text.contains("1 warnings, 1 fixable"), "{text}");
}

#[test]
fn check_WithANeverFunctionInAnotherFile_LeavesItsCallWithoutReturn() {
    let project =
        Project::new("never-call", "[norms.omit-explicit-return]\nenabled = true\nenforced_style = \"explicit\"\n");
    project.write("Use.swift", "func f() -> Int { fail() }\nfunc g() -> Int { compute() }\n");
    project.write("Fail.swift", "func fail() -> Never { fatalError() }\nfunc compute() -> Int { return 1 }\n");

    let text = stdout(&project.run(&["check", "--only", "omit-explicit-return"]));

    assert!(!text.contains("Use.swift:1:"), "{text}");
    assert!(text.contains("Use.swift:2:19: warning[omit-explicit-return]"), "{text}");
}

#[test]
fn check_WithABoolFunctionInAnotherFile_ReportsTheValueItReturns() {
    let project = Project::new("bool-call", "");
    project
        .write("Use.swift", "let visible = ready()\nlet shown = count()\nlet open = either()\nlet same = equal(1)\n");
    project.write(
        "Ready.swift",
        "func ready() -> Bool { true }\nfunc count() -> Int { 0 }\nfunc either() -> Bool { true }\nfunc either(_ x: Int) -> Int { x }\nfunc equal<T>(_ x: T) -> Bool where T: Equatable { true }\n",
    );

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "bool-name-prefix", "--jobs", jobs]));

        assert!(text.contains("Use.swift:1:5"), "{text}");
        assert!(!text.contains("Use.swift:2:"), "{text}");
        assert!(!text.contains("Use.swift:3:"), "{text}");
        assert!(text.contains("Use.swift:4:5"), "{text}");
    }
}

#[test]
fn check_WithALoopBoundDeclaredInAnotherFile_ReportsOnlyAnIntegerConstant() {
    let project = Project::new("loop-bound", "");
    let test = "import Testing\nstruct T {\n  @Test func a() {\n    for value in 0..<limit {\n      #expect(value >= 0)\n    }\n  }\n  @Test func b() {\n    for value in 0..<size {\n      #expect(value >= 0)\n    }\n  }\n  @Test func c() {\n    for value in 0..<Limits.most {\n      #expect(value >= 0)\n    }\n  }\n  @Test func d() {\n    for value in 0..<Limits.least {\n      #expect(value >= 0)\n    }\n  }\n}\n";
    project.write("Tests.swift", test);
    project.write(
        "Limits.swift",
        "let limit = 3\nlet size = compute()\nenum Limits {\n  static let most = 5\n  static var least = 1\n}\n",
    );

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "test-no-loop", "--jobs", jobs]));

        assert!(text.contains("Tests.swift:4:5"), "{text}");
        assert!(!text.contains("Tests.swift:9:"), "{text}");
        assert!(text.contains("Tests.swift:14:5"), "{text}");
        assert!(!text.contains("Tests.swift:19:"), "{text}");
    }
}

#[test]
fn check_WithOnlyTheSuperclassFile_SeesTheSubclassInTheOtherFile() {
    let project = Project::new("final-class-alone", "[norms.final-class]\nenabled = true\n");
    project.write("Base.swift", "class Base {}\nclass Store {}\n");
    project.write("Child.swift", "final class Child: Base {}\n");

    let text = stdout(&project.run(&["check", "--only", "final-class", "Base.swift"]));

    assert!(!text.contains("Base.swift:1:7"), "{text}");
    assert!(text.contains("Base.swift:2:7"), "{text}");
    assert!(text.contains("1 files,"), "{text}");
}

#[test]
fn fix_OnStdinWithASubclassInAnotherFile_ReportsOnlyTheOtherClass() {
    let project = Project::new("final-class-fix-stdin", "[norms.final-class]\nenabled = true\n");
    let base = "class Base {}\nclass Store {}\n";
    project.write("Base.swift", "");
    project.write("Child.swift", "final class Child: Base {}\n");
    let output = project.run_with_input(&["fix", "--only", "final-class", "--stdin", "Base.swift"], base);
    let text = stderr(&output);

    assert!(text.contains("Base.swift:2:7"), "{text}");
    assert!(!text.contains("Base.swift:1:"), "{text}");
}

#[test]
fn fix_WithASubclassInAnotherFile_LeavesOnlyTheOtherClass() {
    let project = Project::new("final-class-fix", "[norms.final-class]\nenabled = true\n");
    let base = "class Base {}\n// regula:disable-next-line final-class\nclass Kept {}\nclass Store {}\n";
    project.write("Base.swift", base);
    project.write("Child.swift", "final class Child: Base {}\n");

    let text = stdout(&project.run(&["fix", "--only", "final-class", "--show-suppressed"]));

    assert!(text.contains("Base.swift:3:7"), "{text}");
    assert!(text.contains("Base.swift:4:7"), "{text}");
    assert!(!text.contains("Base.swift:1:"), "{text}");
    assert!(text.contains("1 warnings left"), "{text}");
}

#[test]
fn check_WithAGlobalDeclaredInAnotherFile_LeavesTheUsesOfThatNameAlone() {
    let project = Project::new("globals", "");
    project.write("Task.swift", "struct Task {\n  static func detached(_ body: () -> Void) {}\n}\n");
    project.write("Run.swift", "func run() {\n  Task.detached {}\n  print(\"a\")\n}\n");

    let text = stdout(&project.run(&["check", "--only", "no-task-detached,no-print"]));

    assert!(text.contains("Run.swift:3:3"), "{text}");
    assert!(!text.contains("Run.swift:2:"), "{text}");
}

#[test]
fn check_WithATaskTypeDeclaredInAnotherFile_LeavesItsThrowingClosureAlone() {
    let project = Project::new("task-type", "");
    project.write("Task.swift", "struct Task {\n  init(_ work: () throws -> Void) {}\n}\n");
    project.write("Run.swift", "func run() {\n  prepare()\n  Task { try load() }\n}\n");
    let control = Project::new("task-type-control", "");
    control.write("Run.swift", "func run() {\n  prepare()\n  Task { try load() }\n}\n");

    let text = stdout(&project.run(&["check", "--only", "unhandled-throwing-task"]));
    let reported = stdout(&control.run(&["check", "--only", "unhandled-throwing-task"]));

    assert!(!text.contains("Run.swift"), "{text}");
    assert!(reported.contains("Run.swift:3:3"), "{reported}");
}

#[test]
fn check_WithAnEquatableExtensionInAnotherFile_KeepsThePrivateStoredProperty() {
    let project = Project::new("synthesized", "");
    project.write("Point.swift", "struct Point {\n  private var x = 0\n  private func unused() {}\n}\n");
    project.write("Point+Equatable.swift", "extension Point: Equatable {}\n");

    let text = stdout(&project.run(&["check", "--only", "unused-private-member"]));

    assert!(!text.contains("Point.swift:2:"), "{text}");
    assert!(text.contains("Point.swift:3:"), "{text}");
}

#[test]
fn check_WithHashableDeclaredInAnotherFile_ReportsTheEqualityWithoutHash() {
    let project = Project::new("hashable-elsewhere", "");
    project.write(
        "P.swift",
        "struct P {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}\n",
    );
    project.write("P+Hashable.swift", "extension P: Hashable {}\n");

    let text = stdout(&project.run(&["check", "--only", "hashable-requires-hash"]));

    assert!(text.contains("P.swift:4:"), "{text}");
}

#[test]
fn check_WithAnEqualityInAnExtensionInAnotherFile_JudgesItByTheTypesStoredProperties() {
    let project = Project::new("equality-elsewhere", "");
    project.write(
        "Types.swift",
        "struct P: Hashable {\n  var id: Int\n  var name: String\n}\nstruct Q: Hashable {\n  var id: Int\n  var name: String\n}\nstruct R: Hashable {\n  var storage: Int\n  var id: Int { storage }\n}\nenum E: Hashable {\n  case a, b\n}\nenum F: Hashable {\n  case a(Int), b\n}\nfinal class C: Hashable {\n  var id = 0\n  func hash(into hasher: inout Hasher) {}\n}\n",
    );
    project.write(
        "Equality.swift",
        "extension P {\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}\nextension Q {\n  static func == (l: Q, r: Q) -> Bool { l.id == r.id && l.name == r.name }\n}\nextension R {\n  static func == (l: R, r: R) -> Bool { l.id == r.id }\n}\nextension E {\n  static func == (l: E, r: E) -> Bool {\n    switch (l, r) {\n    case (.a, .a), (.b, .b): return true\n    default: return false\n    }\n  }\n}\nextension F {\n  static func == (l: F, r: F) -> Bool {\n    switch (l, r) {\n    case (.a, .a), (.b, .b): return true\n    default: return false\n    }\n  }\n}\nextension C {\n  static func == (l: C, r: C) -> Bool { l.id == r.id }\n}\nextension Unknown {\n  static func == (l: Unknown, r: Unknown) -> Bool { true }\n}\n",
    );

    let text = stdout(&project.run(&["check", "--only", "hashable-requires-hash"]));

    assert!(text.contains("Equality.swift:2:"), "{text}");
    assert!(!text.contains("Equality.swift:5:"), "{text}");
    assert!(!text.contains("Equality.swift:8:"), "{text}");
    assert!(!text.contains("Equality.swift:11:"), "{text}");
    assert!(text.contains("Equality.swift:19:"), "{text}");
    assert!(!text.contains("Equality.swift:27:"), "{text}");
    assert!(!text.contains("Equality.swift:30:"), "{text}");
}

#[test]
fn check_WithHashAddedThroughATypealiasInAnotherFile_KeepsTheEquality() {
    let project = Project::new("hash-through-alias", "");
    project.write(
        "P.swift",
        "struct P: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: P, r: P) -> Bool { l.id == r.id }\n}\nstruct Q: Hashable {\n  var id: Int\n  var name: String\n  static func == (l: Q, r: Q) -> Bool { l.id == r.id }\n}\n",
    );
    project.write("Alias.swift", "typealias Alias = P\n");
    project
        .write("P+Hash.swift", "extension Alias {\n  func hash(into hasher: inout Hasher) { hasher.combine(id) }\n}\n");

    let text = stdout(&project.run(&["check", "--only", "hashable-requires-hash"]));

    assert!(!text.contains("P.swift:4:"), "{text}");
    assert!(text.contains("P.swift:9:"), "{text}");
}

#[test]
fn check_WithObservableObjectDeclaredInAnotherFile_ReportsTheClass() {
    let project = Project::new("observable-elsewhere", "");
    project.write("Store.swift", "final class Store {}\nfinal class Plain {}\n");
    project.write("Store+Observable.swift", "extension Store: ObservableObject {}\n");

    let text = stdout(&project.run(&["check", "--only", "observable-main-actor"]));

    assert!(text.contains("Store.swift:1:"), "{text}");
    assert!(!text.contains("Store.swift:2:"), "{text}");
}

#[test]
fn check_WithViewDeclaredInAnotherFile_ReportsTheMissingPreview() {
    let project = Project::new("preview-elsewhere", "[norms.preview-present]\nenabled = true\n");
    project.write("Home.swift", "struct Home {\n  var body: some View { Text(\"\") }\n}\n");
    project.write("Home+View.swift", "extension Home: View {}\n");

    let text = stdout(&project.run(&["check", "--only", "preview-present"]));

    assert!(text.contains("Home.swift:1:"), "{text}");
}

#[test]
fn check_WithAnObservableSuperclass_ReportsOnlyTheSuperclassAndKeepsTheSubclassPrivateMemberReported() {
    let project = Project::new("superclass", "");
    project.write("Base.swift", "class Base {}\nextension Base: ObservableObject {}\nextension Base: Equatable {}\n");
    project.write("Sub.swift", "final class Sub: Base {\n  private var unused = 0\n}\n");

    let text = stdout(&project.run(&["check", "--only", "observable-main-actor,unused-private-member"]));

    assert!(text.contains("Base.swift:1:"), "{text}");
    assert!(!text.contains("Sub.swift:1:"), "{text}");
    assert!(text.contains("Sub.swift:2:"), "{text}");
}

#[test]
fn check_WithALiteralTypeAliasInAnotherFile_LeavesTheAnnotationAlone() {
    let project = Project::new("literal-alias", "");
    project.write("Alias.swift", "typealias IntegerLiteralType = Double\n");
    project.write("Use.swift", "func f() {\n  let count: Int = 1\n  let name: String = \"x\"\n}\n");

    let text = stdout(&project.run(&["check", "--only", "redundant-type-annotation"]));

    assert!(!text.contains("Use.swift:2:"), "{text}");
    assert!(text.contains("Use.swift:3:"), "{text}");
}

#[test]
fn check_WithAStringTypeDeclaredInAnotherFile_LeavesTheStandardTypeChecksAlone() {
    let project = Project::new("string-type", "");
    project.write("String.swift", "struct String {}\n");
    project.write(
        "Use.swift",
        "enum Mode: String {\n  case light = \"light\"\n}\n\nfunc f() {\n  let name: String = \"x\"\n  let count: Int = 1\n}\n",
    );

    let text = stdout(&project.run(&["check", "--only", "redundant-type-annotation,redundant-string-enum-value"]));

    assert!(
        !text.contains("Use.swift:1:") && !text.contains("Use.swift:2:") && !text.contains("Use.swift:6:"),
        "{text}"
    );
    assert!(text.contains("Use.swift:7:"), "{text}");
}

#[test]
fn check_WithAGlobalInOneTargetOfAnXcodeProject_HidesTheNameOnlyInThatTarget() {
    let project = Project::new("xcode-modules", "");
    project.write(
        "App.xcodeproj/project.pbxproj",
        "{\n\tobjects = {\n\t\tR1 = {isa = PBXFileSystemSynchronizedRootGroup; path = A; sourceTree = \"<group>\"; };\n\t\tR2 = {isa = PBXFileSystemSynchronizedRootGroup; path = B; sourceTree = \"<group>\"; };\n\t\tG0 = {isa = PBXGroup; children = (R1, R2, ); sourceTree = \"<group>\"; };\n\t\tT1 = {isa = PBXNativeTarget; fileSystemSynchronizedGroups = (R1, ); name = A; };\n\t\tT2 = {isa = PBXNativeTarget; fileSystemSynchronizedGroups = (R2, ); name = B; };\n\t\tP0 = {isa = PBXProject; mainGroup = G0; targets = (T1, T2, ); };\n\t};\n\trootObject = P0;\n}\n",
    );
    project.write("A/Print.swift", "func print(_ s: String) {}\n");
    project.write("A/Use.swift", "func a() {\n  print(\"a\")\n}\n");
    project.write("B/Use.swift", "func b() {\n  print(\"b\")\n}\n");

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "no-print", "--jobs", jobs]));

        assert!(text.contains("B/Use.swift:2:3"), "{text}");
        assert!(!text.contains("A/Use.swift"), "{text}");
    }
}

#[test]
fn check_WithAGlobalInOneTargetOfAPackage_HidesTheNameOnlyInThatTarget() {
    let project = Project::new("modules", "");
    project.write(
        "Package.swift",
        "// swift-tools-version:6.0\nimport PackageDescription\n\nlet package = Package(\n  name: \"Kit\",\n  targets: [.target(name: \"A\"), .target(name: \"B\")]\n)\n",
    );
    project.write("Sources/A/Print.swift", "func print(_ s: String) {}\n");
    project.write("Sources/A/Use.swift", "func a() {\n  print(\"a\")\n}\n");
    project.write("Sources/B/Use.swift", "func b() {\n  print(\"b\")\n}\n");

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "no-print", "--jobs", jobs]));

        assert!(text.contains("Sources/B/Use.swift:2:3"), "{text}");
        assert!(!text.contains("Sources/A/Use.swift"), "{text}");
    }
}

const PACKAGE: &str = "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.testTarget(name: \"AppTests\")]%LOCAL%)\n";

const LIBRARY: &str = "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"Dep\", targets: [.target(name: \"Dep\")])\n";

const SHARED_TEST: &str = "import XCTest\nfinal class FooTests: BaseCase {\n    func testShared() {\n        _ = Store.shared\n    }\n}\nfinal class Store {\n    static let shared = Store()\n}\n";

const BASE_CASE: &str = "import XCTest\nopen class BaseCase: XCTestCase {}\n";

fn shared_state(project: &Project, jobs: &str, extra: &[&str]) -> String {
    let mut arguments = vec!["check", "--only", "tests-no-shared-state", "--jobs", jobs];
    arguments.extend_from_slice(extra);
    stdout(&project.run(&arguments))
}

#[test]
fn check_WithTheBaseClassInASwiftPmCheckout_SeesTheTestAndReportsOnlyTheProject() {
    let project = Project::new("checkout", "");
    project.write("Package.swift", &PACKAGE.replace("%LOCAL%", ""));
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    for jobs in ["1", "4"] {
        let without = shared_state(&project, jobs, &[]);
        assert!(without.contains("0 warnings"), "{without}");
    }
    project.write(".build/checkouts/Dep/Package.swift", LIBRARY);
    project.write(".build/checkouts/Dep/Sources/Dep/BaseCase.swift", BASE_CASE);
    project.write(
        ".build/checkouts/Dep/Tests/DepTests/Noise.swift",
        "import XCTest\nfinal class NoiseTests: XCTestCase {}\n",
    );

    for jobs in ["1", "4"] {
        for extra in [&[][..], &["Tests/AppTests/FooTests.swift"][..]] {
            let text = shared_state(&project, jobs, extra);

            assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
            assert!(!text.contains(".build"), "{text}");
            assert!(text.contains("1 warnings"), "{text}");
        }
    }
}

fn two_targets(project: &Project, first: &str, second: &str) {
    let manifest = format!(
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [\n    .testTarget(name: \"AppTests\", dependencies: [{first}]),\n    .testTarget(name: \"OtherTests\", dependencies: [{second}]),\n])\n"
    );
    project.write("Package.swift", &manifest);
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    project.write("Tests/OtherTests/BarTests.swift", &SHARED_TEST.replace("FooTests", "BarTests"));
}

fn checkout(project: &Project, directory: &str, manifest: &str, source: &str) {
    project.write(&format!(".build/checkouts/{directory}/Package.swift"), manifest);
    project.write(&format!(".build/checkouts/{directory}/Sources/Core/Base.swift"), source);
}

#[test]
fn check_WithTwoCheckoutsDeclaringTheSameBase_LooksEachTargetUpInThePackageItUses() {
    let project = Project::new("targets-use-packages", "");
    two_targets(&project, "\"Alpha\"", "\"Beta\"");
    let library = |name: &str| {
        format!(
            "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"{name}\", targets: [.target(name: \"Core\")])\n"
        )
    };
    checkout(&project, "Alpha", &library("Alpha"), BASE_CASE);
    checkout(&project, "Beta", &library("Beta"), "open class BaseCase {}\n");

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
    assert!(!text.contains("Tests/OtherTests"), "{text}");
}

#[test]
fn check_WithATargetUsingAProductOfAnotherName_FindsThePackageThatExportsIt() {
    let project = Project::new("product-names", "");
    two_targets(&project, ".product(name: \"KitA\", package: \"x\")", ".product(name: \"KitB\", package: \"y\")");
    let library = |product: &str| {
        format!(
            "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"Other\", products: [.library(name: \"{product}\", targets: [\"Core\"])], targets: [.target(name: \"Core\")])\n"
        )
    };
    checkout(&project, "first", &library("KitA"), BASE_CASE);
    checkout(&project, "second", &library("KitB"), "open class BaseCase {}\n");

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
    assert!(!text.contains("Tests/OtherTests"), "{text}");
}

#[test]
fn check_WithACheckoutInAnotherLanguageMode_ReadsItInItsOwnMode() {
    let project = Project::new("checkout-own-mode", "");
    project.write(
        "Package.swift",
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.testTarget(name: \"AppTests\", dependencies: [\"Alpha\"])])\n",
    );
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    checkout(
        &project,
        "Alpha",
        "// swift-tools-version:6.0\nimport PackageDescription\nlet package = Package(name: \"Alpha\", targets: [.target(name: \"Core\")])\n",
        "import XCTest\nlet hash = /#/\nopen class BaseCase: XCTestCase {}\n",
    );

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
}

#[test]
fn check_WithACheckoutWhoseVersionManifestSetsTheMode_ReadsItInThatMode() {
    let project = Project::new("checkout-version-manifest", "");
    project.write(
        "Package.swift",
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.testTarget(name: \"AppTests\", dependencies: [\"Alpha\"])])\n",
    );
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    checkout(
        &project,
        "Alpha",
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"Alpha\", targets: [.target(name: \"Core\")])\n",
        "import XCTest\nlet hash = /#/\nopen class BaseCase: XCTestCase {}\n",
    );
    project.write(
        ".build/checkouts/Alpha/Package@swift-6.0.swift",
        "// swift-tools-version:6.0\nimport PackageDescription\nlet package = Package(name: \"Alpha\", targets: [.target(name: \"Core\")])\n",
    );

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
}

#[test]
fn check_WithADependencyThatUsesAnotherPackage_LooksItsBaseUpInThatPackage() {
    let project = Project::new("dependency-of-dependency", "");
    project.write(
        "Package.swift",
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.testTarget(name: \"AppTests\", dependencies: [\"Mid\"])])\n",
    );
    project.write("Tests/AppTests/FooTests.swift", &SHARED_TEST.replace("BaseCase", "MidCase"));
    let library = |name: &str, uses: &str| {
        format!(
            "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"{name}\", targets: [.target(name: \"Core\", dependencies: [{uses}])])\n"
        )
    };
    checkout(&project, "Mid", &library("Mid", "\"Base\""), "open class MidCase: BaseCase {}\n");
    checkout(&project, "Base", &library("Base", ""), "open class BaseCase {}\n");
    checkout(&project, "Alt", &library("Alt", ""), BASE_CASE);

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("0 warnings"), "{text}");
}

#[test]
fn check_WithTheBaseClassInALocalPackageOutsideTheRoot_SeesTheTest() {
    let project = Project::new("local-package", "");
    let local = format!(", dependencies: [.package(path: \"../{}\")]", project.beside_name());
    project.write("Package.swift", &PACKAGE.replace("%LOCAL%", &local));
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    project.beside("Package.swift", LIBRARY);
    project.beside("Sources/Dep/BaseCase.swift", BASE_CASE);

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
    assert!(text.contains("2 files, 0 errors, 1 warnings"), "{text}");
}

#[test]
fn check_WithAUiTestClassOfTheSameNameInAnotherTarget_StillReportsTheUnitTestImport() {
    let project = Project::new("same-name-targets", "");
    let manifest = "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.testTarget(name: \"UnitTests\"), .testTarget(name: \"UITests\")])\n";
    project.write("Package.swift", manifest);
    project.write(
        "Tests/UITests/Launch.swift",
        "import XCTest\nclass LaunchCase: XCTestCase {\n    let app = XCUIApplication()\n}\nfinal class FooTests: LaunchCase {\n    func testLaunch() {}\n}\n",
    );
    project.write(
        "Tests/UnitTests/Foo.swift",
        "import XCTest\nfinal class FooTests: XCTestCase {\n    func testFoo() {}\n}\n",
    );

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "tests-no-xctest", "--jobs", jobs]));

        assert!(text.contains("Tests/UnitTests/Foo.swift:1:1"), "{text}");
        assert!(!text.contains("UITests"), "{text}");
    }
}

#[test]
fn check_WithTheBaseClassInALocalPackageOfAnXcodeProject_SeesTheTest() {
    let project = Project::new("xcode-local-package", "");
    project.write(
        "App.xcodeproj/project.pbxproj",
        &format!(
            "{{ objects = {{ L0 = {{isa = XCLocalSwiftPackageReference; relativePath = \"../{}\"; }}; P0 = {{isa = PBXProject; targets = (); }}; }}; rootObject = P0; }}",
            project.beside_name()
        ),
    );
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    project.beside("Package.swift", LIBRARY);
    project.beside("Sources/Dep/BaseCase.swift", BASE_CASE);

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
    assert!(text.contains("1 files"), "{text}");
}

#[test]
fn check_WithTheBaseClassInAPackageOnlyAWorkspaceReferences_SeesTheTest() {
    let project = Project::new("workspace-package", "");
    project.write("App.xcworkspace/contents.xcworkspacedata", &format!(
        "<?xml version=\"1.0\"?>\n<Workspace version = \"1.0\">\n   <FileRef location = \"group:../{}\"></FileRef>\n</Workspace>\n",
        project.beside_name()
    ));
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    project.beside("Package.swift", LIBRARY);
    project.beside("Sources/Dep/BaseCase.swift", BASE_CASE);

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
}

#[test]
fn check_WithTheBaseClassInAPackageInsideTheRootOnlyAWorkspaceReferences_SeesTheTest() {
    let project = Project::new("workspace-inside", "");
    project.write(
        "App.xcworkspace/contents.xcworkspacedata",
        "<Workspace version = \"1.0\">\n   <FileRef location = \"group:Dep\"></FileRef>\n</Workspace>\n",
    );
    project.write("Dep/Package.swift", LIBRARY);
    project.write("Dep/Sources/Dep/BaseCase.swift", BASE_CASE);
    project.write("Tests/FooTests.swift", SHARED_TEST);

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/FooTests.swift:4:13"), "{text}");
}

#[test]
fn check_WithTheBaseClassInADerivedDataCheckout_SeesTheTest() {
    let project = Project::new("derived-data", "");
    project.write(
        "App.xcodeproj/project.pbxproj",
        "{ objects = { P0 = {isa = PBXProject; targets = (); }; }; rootObject = P0; }",
    );
    project.write("Tests/AppTests/FooTests.swift", SHARED_TEST);
    let derived = "Library/Developer/Xcode/DerivedData/App-abcdef";
    let workspace = std::fs::canonicalize(&project.root).unwrap().join("App.xcodeproj");
    project.write_home(
        &format!("{derived}/info.plist"),
        &format!("<plist><dict><key>WorkspacePath</key>\n<string>{}</string></dict></plist>", workspace.display()),
    );
    project.write_home(&format!("{derived}/SourcePackages/checkouts/Dep/Package.swift"), LIBRARY);
    project.write_home(&format!("{derived}/SourcePackages/checkouts/Dep/Sources/Dep/BaseCase.swift"), BASE_CASE);

    let text = shared_state(&project, "1", &[]);

    assert!(text.contains("Tests/AppTests/FooTests.swift:4:13"), "{text}");
    assert!(text.contains("1 files"), "{text}");
}

fn isolated_package(name: &str, settings: &str) -> Project {
    let project = Project::new(name, "");
    project.write(
        "Package.swift",
        &format!(
            "// swift-tools-version:6.2\nimport PackageDescription\n\nlet package = Package(\n  name: \"Kit\",\n  targets: [.target(name: \"Kit\"{settings})]\n)\n"
        ),
    );
    project.write("Sources/Kit/Settings.swift", "@Observable\nfinal class Settings {\n  var on = false\n}\n");
    project
}

fn check_on_stdin(project: &Project, path: &str) -> String {
    let source = project.read_bytes(path);
    stdout(&project.run_with_bytes(&["check", "--only", "observable-main-actor", "--stdin", path], &source))
}

#[test]
fn check_InAModuleIsolatedToTheMainActorByDefault_LeavesObservedClassesAloneHoweverTheFilesArePassed() {
    let project = isolated_package("main-actor", ", swiftSettings: [.defaultIsolation(MainActor.self)]");

    let whole = stdout(&project.run(&["check", "--only", "observable-main-actor"]));
    let named = stdout(&project.run(&["check", "--only", "observable-main-actor", "Sources/Kit/Settings.swift"]));
    let piped = check_on_stdin(&project, "Sources/Kit/Settings.swift");

    for text in [whole, named, piped] {
        assert!(text.contains("0 warnings"), "{text}");
    }
}

#[test]
fn check_InAModuleWithoutDefaultIsolation_ReportsObservedClassesHoweverTheFilesArePassed() {
    let project = isolated_package("nonisolated", "");

    let whole = stdout(&project.run(&["check", "--only", "observable-main-actor"]));
    let named = stdout(&project.run(&["check", "--only", "observable-main-actor", "Sources/Kit/Settings.swift"]));
    let piped = check_on_stdin(&project, "Sources/Kit/Settings.swift");

    for text in [whole, named, piped] {
        assert!(text.contains("Sources/Kit/Settings.swift:2:13"), "{text}");
    }
}

fn xcconfig_project(name: &str, xcconfig: &str) -> Project {
    let project = Project::new(name, "");
    project.write(
        "App.xcodeproj/project.pbxproj",
        "{\n\tobjects = {\n\t\tX1 = {isa = PBXFileReference; path = Config/App.xcconfig; sourceTree = SOURCE_ROOT; };\n\t\tC1 = {isa = XCBuildConfiguration; baseConfigurationReference = X1; buildSettings = {}; name = Debug; };\n\t\tL1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; };\n\t\tR1 = {isa = PBXFileSystemSynchronizedRootGroup; path = App; sourceTree = \"<group>\"; };\n\t\tG0 = {isa = PBXGroup; children = (R1, ); sourceTree = \"<group>\"; };\n\t\tT1 = {isa = PBXNativeTarget; buildConfigurationList = L1; fileSystemSynchronizedGroups = (R1, ); name = App; };\n\t\tP0 = {isa = PBXProject; mainGroup = G0; targets = (T1, ); };\n\t};\n\trootObject = P0;\n}\n",
    );
    project.write("Config/App.xcconfig", xcconfig);
    project.write("App/Settings.swift", "@Observable\nfinal class Settings {\n  var on = false\n}\n");
    project
}

#[test]
fn check_InATargetWhoseXcconfigIncludesTheMainActorDefault_LeavesObservedClassesAlone() {
    let project = xcconfig_project("xcconfig-main-actor", "#include \"Shared.xcconfig\"\n");
    project.write("Config/Shared.xcconfig", "// isolation\nSWIFT_DEFAULT_ACTOR_ISOLATION = MainActor\n");

    for jobs in ["1", "4"] {
        let whole = stdout(&project.run(&["check", "--only", "observable-main-actor", "--jobs", jobs]));
        let named =
            stdout(&project.run(&["check", "--only", "observable-main-actor", "--jobs", jobs, "App/Settings.swift"]));

        for text in [whole, named] {
            assert!(text.contains("0 warnings"), "{text}");
        }
    }
}

#[test]
fn check_InATargetWhoseXcconfigSetsNoDefaultIsolation_ReportsObservedClasses() {
    let project = xcconfig_project("xcconfig-nonisolated", "OTHER = 1\n");

    let text = stdout(&project.run(&["check", "--only", "observable-main-actor"]));

    assert!(text.contains("App/Settings.swift:2:13"), "{text}");
}

#[test]
fn check_WithAFileOfANestedPackage_UsesTheNearestPackageOnly() {
    let project = isolated_package("nested", ", swiftSettings: [.defaultIsolation(MainActor.self)]");
    project.write(
        "Tools/Package.swift",
        "// swift-tools-version:6.2\nimport PackageDescription\n\nlet package = Package(\n  name: \"Tools\",\n  targets: [.target(name: \"Tools\")]\n)\n",
    );
    project.write("Tools/Sources/Tools/Model.swift", "@Observable\nfinal class Model {\n  var on = false\n}\n");

    let named = stdout(&project.run(&[
        "check",
        "--only",
        "observable-main-actor",
        "Tools/Sources/Tools/Model.swift",
        "Sources/Kit/Settings.swift",
    ]));

    assert!(named.contains("Tools/Sources/Tools/Model.swift:2:13"), "{named}");
    assert!(!named.contains("Sources/Kit/Settings.swift:"), "{named}");
}

fn nonisolated_extension_package(name: &str, settings: &str) -> Project {
    let project = isolated_package(name, settings);
    project.write("Sources/Kit/Settings.swift", "nonisolated struct Point {}\n\nextension Point {\n  func f() {}\n}\n");
    project
}

#[test]
fn check_InAModuleIsolatedToTheMainActorByDefault_ReportsAnExtensionOfANonisolatedType() {
    let project =
        nonisolated_extension_package("extension-main-actor", ", swiftSettings: [.defaultIsolation(MainActor.self)]");

    let whole = stdout(&project.run(&["check", "--only", "nonisolated-extension"]));
    let named = stdout(&project.run(&["check", "--only", "nonisolated-extension", "Sources/Kit/Settings.swift"]));

    for text in [whole, named] {
        assert!(text.contains("Sources/Kit/Settings.swift:3:1"), "{text}");
    }
}

#[test]
fn check_InAModuleWithoutDefaultIsolation_LeavesAnExtensionOfANonisolatedTypeAlone() {
    let project = nonisolated_extension_package("extension-nonisolated", "");

    let whole = stdout(&project.run(&["check", "--only", "nonisolated-extension"]));
    let named = stdout(&project.run(&["check", "--only", "nonisolated-extension", "Sources/Kit/Settings.swift"]));

    for text in [whole, named] {
        assert!(text.contains("0 warnings"), "{text}");
    }
}

#[test]
fn check_WithoutAnyManifest_LeavesAnExtensionOfANonisolatedTypeAlone() {
    let project = Project::new("extension-unknown", "");
    project.write("Settings.swift", "nonisolated struct Point {}\n\nextension Point {\n  func f() {}\n}\n");

    let whole = stdout(&project.run(&["check", "--only", "nonisolated-extension"]));
    let named = stdout(&project.run(&["check", "--only", "nonisolated-extension", "Settings.swift"]));
    let source = project.read("Settings.swift");
    let piped = stdout(
        &project.run_with_input(&["check", "--only", "nonisolated-extension", "--stdin", "Settings.swift"], &source),
    );

    for text in [whole, named, piped] {
        assert!(text.contains("0 warnings"), "{text}");
    }
}

#[test]
fn check_WithATestClassInheritingAUiTestBaseInAnotherFile_LeavesItsXctestImportAlone() {
    let project = Project::new("ui-test-base", "");
    project
        .write("Base.swift", "import XCTest\n\nclass BaseTestCase: XCTestCase {\n  let app = XCUIApplication()\n}\n");
    project.write("Login.swift", "import XCTest\n\nfinal class LoginTests: BaseTestCase {\n  func testA() {}\n}\n");
    project.write("Deep.swift", "import XCTest\n\nclass DeepTests: LoginTests {\n  func testB() {}\n}\n");
    project.write("Plain.swift", "import XCTest\n\nfinal class PlainTests: XCTestCase {\n  func testA() {}\n}\n");

    for jobs in ["1", "4"] {
        let text = stdout(&project.run(&["check", "--only", "tests-no-xctest", "--jobs", jobs]));

        assert!(text.contains("Plain.swift:1:1"), "{text}");
        assert!(!text.contains("Base.swift"), "{text}");
        assert!(!text.contains("Login.swift"), "{text}");
        assert!(!text.contains("Deep.swift"), "{text}");
    }
}

#[test]
fn todo_WithASubclassInAnotherFile_ShelvesNothingForTheSuperclass() {
    let project = Project::new("final-class-todo", "[norms.final-class]\nenabled = true\n");
    project.write("Base.swift", "class Base {}\n");
    project.write("Child.swift", "final class Child: Base {}\n");

    let output = project.run(&["todo", "--only", "final-class"]);

    assert!(stdout(&output).contains("0 findings shelved"), "{}", stdout(&output));
}

#[test]
fn check_WithATestClassWhoseBaseIsDeclaredNowhere_LeavesTheImportAlone() {
    let project = Project::new("unresolved-base", "");
    let tests = "import XCTest\nfinal class FooTests: FrameworkCase {\n    func testOne() {}\n}\n";
    project.write("FooTests.swift", tests);

    let unresolved = stdout(&project.run(&["check", "--only", "tests-no-xctest"]));
    project.write("FrameworkCase.swift", "import XCTest\nopen class FrameworkCase: XCTestCase {}\n");
    let resolved = stdout(&project.run(&["check", "--only", "tests-no-xctest"]));

    assert!(!unresolved.contains("FooTests.swift"), "{unresolved}");
    assert!(resolved.contains("FooTests.swift:1:1"), "{resolved}");
}

#[test]
fn check_WithATestClassWhoseBaseIsAnObjectiveCClassOfTheProject_ReadsItsHeader() {
    let project = Project::new("objc-base", "");
    project.write("FooTests.swift", "import XCTest\nfinal class FooTests: BaseCase {\n    func testOne() {}\n}\n");
    project.write("Support/BaseCase.h", "#import <XCTest/XCTest.h>\n@interface BaseCase : XCTestCase\n@end\n");

    let known = stdout(&project.run(&["check", "--only", "tests-no-xctest"]));
    project.write("Support/BaseCase.h", "@interface BaseCase : Mystery\n@end\n");
    let unknown = stdout(&project.run(&["check", "--only", "tests-no-xctest"]));

    assert!(known.contains("FooTests.swift:1:1"), "{known}");
    assert!(!unknown.contains("FooTests.swift"), "{unknown}");
}

#[test]
fn check_WithATestClassWhoseBaseIsATypealiasInAnotherFile_FollowsTheAlias() {
    let project = Project::new("alias-base", "");
    project.write("FooTests.swift", "import XCTest\nfinal class FooTests: Base {\n    func testOne() {}\n}\n");
    project.write("Base.swift", "import XCTest\ntypealias Base = XCTestCase\n");

    let aliased = stdout(&project.run(&["check", "--only", "tests-no-xctest"]));
    project.write("Base.swift", "import XCTest\ntypealias Base = Mystery\n");
    let unknown = stdout(&project.run(&["check", "--only", "tests-no-xctest"]));

    assert!(aliased.contains("FooTests.swift:1:1"), "{aliased}");
    assert!(!unknown.contains("FooTests.swift"), "{unknown}");
}

#[test]
fn check_WithATypealiasAndAClassOfTheSameName_DoesNotTakeTheClassForATest() {
    let project = Project::new("alias-and-class", "");
    let tests = "import XCTest\nimport Foundation\nfinal class FooTests: Base {\n    func testOne() {\n        _ = FileManager.default\n    }\n}\n";
    project.write("FooTests.swift", tests);
    project.write("Base.swift", "class Base {}\n");
    project
        .write("Alias.swift", "import XCTest\nenum Space {}\nextension Space {\n    typealias Base = XCTestCase\n}\n");
    project.write("Direct.swift", "import XCTest\ntypealias Root = XCTestCase\n");

    let class_named = stdout(&project.run(&["check", "--only", "tests-no-real-io"]));
    project.write("Base.swift", "import XCTest\ntypealias Base = XCTestCase\n");
    let aliased = stdout(&project.run(&["check", "--only", "tests-no-real-io"]));

    assert!(!class_named.contains("FooTests.swift"), "{class_named}");
    assert!(aliased.contains("FooTests.swift:5:"), "{aliased}");
}

#[test]
fn check_WithAFileScopeAliasAndANestedAliasOfOneName_FollowsOnlyTheFileScopeOne() {
    let project = Project::new("alias-nested", "");
    let tests = "import XCTest\nimport Foundation\nfinal class FooTests: Base {\n    func testOne() {\n        _ = FileManager.default\n    }\n}\n";
    project.write("FooTests.swift", tests);
    project.write("Base.swift", "class Plain {}\ntypealias Base = Plain\n");
    project
        .write("Alias.swift", "import XCTest\nenum Space {}\nextension Space {\n    typealias Base = XCTestCase\n}\n");

    let text = stdout(&project.run(&["check", "--only", "tests-no-real-io"]));

    assert!(!text.contains("FooTests.swift"), "{text}");
}

#[test]
fn check_WithAHelperClassNamedLikeATestButTakingArguments_DoesNotHideTheImport() {
    let project = Project::new("helper-not-test", "");
    project.write(
        "FooTests.swift",
        "import XCTest\nfinal class Spy: Unknown {\n    func testEvent(_ value: Int) {}\n}\nfinal class FooTests: XCTestCase {\n    func testOne() {}\n}\n",
    );

    let text = stdout(&project.run(&["check", "--only", "tests-no-xctest"]));

    assert!(text.contains("FooTests.swift:1:1"), "{text}");
}

#[test]
fn check_WithAGlobalActorDeclaredInAnotherFile_ReportsTheMemberItIsOn() {
    let project = Project::new("actor-elsewhere", "");
    project.write("Worker.swift", "@globalActor actor Worker {\n  static let shared = Worker()\n}\n");
    project.write(
        "A.swift",
        "final class A {\n  @Worker private var count = 0\n  @State private var other = 0\n}\n@Worker final class B {\n  private var count = 0\n}\n",
    );

    let text = stdout(&project.run(&["check", "--only", "unused-private-member"]));

    assert!(text.contains("A.swift:2:"), "{text}");
    assert!(!text.contains("A.swift:3:"), "{text}");
    assert!(text.contains("A.swift:6:"), "{text}");
}

#[test]
fn check_WithAnExtensionOfATypeWithAttributesInAnotherFile_KeepsWhatTheAttributeReads() {
    let project = Project::new("extension-attributes", "");
    project.write(
        "Types.swift",
        "@Model final class Shown {}\n@resultBuilder enum Builder {}\n@MainActor final class Plain {}\n",
    );
    project.write(
        "Extensions.swift",
        "extension Shown {\n  private func helper() {}\n}\nextension Builder {\n  private static func buildBlock(_ parts: Int...) -> Int { 0 }\n  private static func other() {}\n}\nextension Plain {\n  private func unused() {}\n}\n",
    );

    let text = stdout(&project.run(&["check", "--only", "unused-private-member"]));

    assert!(!text.contains("Extensions.swift:2:"), "{text}");
    assert!(!text.contains("Extensions.swift:5:"), "{text}");
    assert!(text.contains("Extensions.swift:6:"), "{text}");
    assert!(text.contains("Extensions.swift:9:"), "{text}");
}

#[test]
fn fix_WithAttributesDeclaredInAnotherFile_RemovesTheInitializerOnlyWhereTheAttributeIsKnown() {
    let project = Project::new("macro-elsewhere", "");
    project.write(
        "Attributes.swift",
        "@globalActor actor Worker {\n  static let shared = Worker()\n}\n@attached(member, names: named(init))\nmacro AddsInit() = #externalMacro(module: \"M\", type: \"T\")\n@attached(member, names: named(describe))\nmacro Describes() = #externalMacro(module: \"M\", type: \"T\")\n@attached(extension, conformances: Equatable)\nmacro Conforms() = #externalMacro(module: \"M\", type: \"T\")\n",
    );
    let structure = |name: &str, attribute: &str| {
        format!("@{attribute} struct {name} {{\n  let a: Int\n  init(a: Int) {{\n    self.a = a\n  }}\n}}\n")
    };
    let text: String = [
        structure("Adds", "AddsInit"),
        structure("Describing", "Describes"),
        structure("Acting", "Worker"),
        structure("Conforming", "Conforms"),
        structure("Unknown", "Observable"),
    ]
    .concat();
    project.write("Structs.swift", &text);

    let checked = stdout(&project.run(&["check", "--only", "unneeded-synthesized-initializer"]));
    project.run(&["fix", "--only", "unneeded-synthesized-initializer"]);
    let fixed = std::fs::read_to_string(project.root.join("Structs.swift")).unwrap();

    assert!(!checked.contains("Structs.swift:3:"), "{checked}");
    assert!(checked.contains("Structs.swift:9:"), "{checked}");
    assert!(checked.contains("Structs.swift:15:"), "{checked}");
    assert!(checked.contains("Structs.swift:21:"), "{checked}");
    assert!(checked.contains("Structs.swift:27:"), "{checked}");
    assert!(fixed.contains("struct Adds {\n  let a: Int\n  init(a: Int)"), "{fixed}");
    assert!(!fixed.contains("struct Describing {\n  let a: Int\n  init"), "{fixed}");
    assert!(!fixed.contains("struct Acting {\n  let a: Int\n  init"), "{fixed}");
    assert!(!fixed.contains("struct Conforming {\n  let a: Int\n  init"), "{fixed}");
    assert!(fixed.contains("struct Unknown {\n  let a: Int\n  init(a: Int)"), "{fixed}");
}

#[test]
fn check_WithAnEnumeratedMemberDeclaredInAnotherFile_LeavesTheCallAlone() {
    let project = Project::new("enumerated-elsewhere", "");
    project.write("A.swift", "func f(grid: Grid) {\n  for (_, cell) in grid.enumerated() { print(cell) }\n}\n");

    let alone = stdout(&project.run(&["check", "--only", "unused-enumerated"]));
    project.write("B.swift", "struct Grid {\n  func enumerated() -> [(Int, Int)] { [] }\n}\n");
    let declared = stdout(&project.run(&["check", "--only", "unused-enumerated"]));

    assert!(alone.contains("A.swift:2:"), "{alone}");
    assert!(!declared.contains("A.swift:2:"), "{declared}");
}

#[test]
fn check_WithAPrefixNotDeclaredAsAMemberInAnotherFile_LeavesTheNegationAlone() {
    let project = Project::new("not-elsewhere", "");
    project.write("A.swift", "func f(mask: Mask) {\n  var mask = mask\n  mask = !mask\n}\n");

    let alone = stdout(&project.run(&["check", "--only", "toggle-bool"]));
    project.write("B.swift", "struct Mask {\n  static prefix func ! (value: Mask) -> Mask { value }\n}\n");
    let declared = stdout(&project.run(&["check", "--only", "toggle-bool"]));

    assert!(alone.contains("A.swift:3:"), "{alone}");
    assert!(!declared.contains("A.swift:3:"), "{declared}");
}

const BOUND_DELEGATE: &str = "protocol PaneDelegate: AnyObject {\n  func paneDidClose(_ pane: Pane)\n}\n";
const ALIASED_PANE: &str =
    "final class Pane {\n  var delegate: Handle\n  func close() { delegate?.paneDidClose(self) }\n}\n";

#[test]
fn check_WithADelegateTypedThroughAnOptionalAliasInAnotherFile_ReportsTheProperty() {
    let project = Project::new("weak-alias", "");
    project.write("Delegate.swift", BOUND_DELEGATE);
    project.write("Pane.swift", ALIASED_PANE);
    project.write("Handle.swift", "typealias Handle = PaneDelegate?\n");

    let question = stdout(&project.run(&["check", "--only", "weak-delegate"]));
    project.write("Handle.swift", "typealias Handle = Optional<PaneDelegate>\n");
    let spelled = stdout(&project.run(&["check", "--only", "weak-delegate"]));

    assert!(question.contains("Pane.swift:2:7"), "{question}");
    assert!(spelled.contains("Pane.swift:2:7"), "{spelled}");
}

#[test]
fn check_WithAPropertyTypedThroughAQualifiedOptionalAlias_FollowsOnlyThatAlias() {
    let project = Project::new("weak-alias-qualified", "");
    project.write("Delegate.swift", BOUND_DELEGATE);
    project.write(
        "Pane.swift",
        "final class Pane {\n  var delegate: Space.Handle\n  func close() { delegate?.paneDidClose(self) }\n}\n",
    );
    project.write(
        "Handle.swift",
        "enum Space {}\nextension Space {\n  typealias Handle = PaneDelegate?\n}\nenum Other {}\nextension Other {\n  typealias Handle = Optional<Unbound>\n}\nprotocol Unbound {}\n",
    );

    let qualified = stdout(&project.run(&["check", "--only", "weak-delegate"]));
    project.write(
        "Pane.swift",
        "final class Pane {\n  var delegate: Other.Handle\n  func close() { delegate?.paneDidClose(self) }\n}\n",
    );
    let other = stdout(&project.run(&["check", "--only", "weak-delegate"]));

    assert!(qualified.contains("Pane.swift:2:7"), "{qualified}");
    assert!(!other.contains("Pane.swift"), "{other}");
}

#[test]
fn check_WithAnOptionalAliasOfAnAlias_FollowsTheChain() {
    let project = Project::new("weak-alias-chain", "");
    project.write("Delegate.swift", BOUND_DELEGATE);
    project.write("Pane.swift", ALIASED_PANE);
    project.write("Handle.swift", "typealias Handle = Inner?\n");
    project.write("Inner.swift", "typealias Inner = PaneDelegate\n");

    let optional_outside = stdout(&project.run(&["check", "--only", "weak-delegate"]));
    project.write("Handle.swift", "typealias Handle = Inner\n");
    project.write("Inner.swift", "typealias Inner = PaneDelegate?\n");
    let optional_inside = stdout(&project.run(&["check", "--only", "weak-delegate"]));
    project.write("Inner.swift", "typealias Inner = Handle\n");
    let cycle = stdout(&project.run(&["check", "--only", "weak-delegate"]));
    project.write("Handle.swift", "typealias Handle = Inner?\n");
    project.write("Inner.swift", "typealias Inner = Unbound\nprotocol Unbound {}\n");
    let unbound = stdout(&project.run(&["check", "--only", "weak-delegate"]));

    assert!(optional_outside.contains("Pane.swift:2:7"), "{optional_outside}");
    assert!(optional_inside.contains("Pane.swift:2:7"), "{optional_inside}");
    assert!(!cycle.contains("Pane.swift"), "{cycle}");
    assert!(!unbound.contains("Pane.swift"), "{unbound}");
}

#[test]
fn check_WithAStructNamedLikeTheOptionalAlias_LeavesThePropertyAlone() {
    let project = Project::new("weak-alias-struct", "");
    project.write("Delegate.swift", BOUND_DELEGATE);
    project.write("Pane.swift", ALIASED_PANE);
    project.write("Handle.swift", "typealias Handle = PaneDelegate?\n");
    project.write("Other.swift", "enum Space {\n  struct Handle {}\n}\n");

    let text = stdout(&project.run(&["check", "--only", "weak-delegate"]));

    assert!(!text.contains("Pane.swift"), "{text}");
}

#[test]
fn check_WithOnlyANestedOptionalAlias_LeavesThePropertyAlone() {
    let project = Project::new("weak-alias-nested", "");
    project.write("Delegate.swift", BOUND_DELEGATE);
    project.write("Pane.swift", ALIASED_PANE);
    project.write("Handle.swift", "enum Space {}\nextension Space {\n  typealias Handle = PaneDelegate?\n}\n");

    let nested = stdout(&project.run(&["check", "--only", "weak-delegate"]));
    project.write(
        "Handle.swift",
        "typealias Handle = PaneDelegate?\nextension Pane {\n  typealias Handle = Optional<Other>\n}\nprotocol Other {}\n",
    );
    let member = stdout(&project.run(&["check", "--only", "weak-delegate"]));

    assert!(!nested.contains("Pane.swift"), "{nested}");
    assert!(!member.contains("Pane.swift"), "{member}");
}

#[test]
fn check_WithANonOptionalAlias_LeavesThePropertyAlone() {
    let project = Project::new("weak-alias-plain", "");
    project.write("Delegate.swift", BOUND_DELEGATE);
    project.write("Pane.swift", ALIASED_PANE);
    project.write("Handle.swift", "typealias Handle = PaneDelegate\n");

    let text = stdout(&project.run(&["check", "--only", "weak-delegate"]));

    assert!(!text.contains("Pane.swift"), "{text}");
}

#[test]
fn check_WithAnOptionalAliasOfAnUnboundProtocol_LeavesThePropertyAlone() {
    let project = Project::new("weak-alias-unbound", "");
    project.write("Delegate.swift", "protocol PaneDelegate {\n  func paneDidClose(_ pane: Pane)\n}\n");
    project.write("Pane.swift", ALIASED_PANE);
    project.write("Handle.swift", "typealias Handle = PaneDelegate?\n");

    let text = stdout(&project.run(&["check", "--only", "weak-delegate"]));

    assert!(!text.contains("Pane.swift"), "{text}");
}
