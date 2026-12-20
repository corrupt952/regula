#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

use super::*;
use crate::project::Target;

fn index(sources: &[&str]) -> Index {
    let files: Vec<SourceFile> = sources
        .iter()
        .enumerate()
        .map(|(number, source)| SourceFile::parse(&format!("F{number}.swift"), (*source).to_string()))
        .collect();
    let mut index = Index::build(files.iter().map(Declared::of));
    index.place(Vec::new(), |_| 0);
    index
}

#[test]
fn answers_StoredOfType_BatchesMissingSdkMembersAndPrefersProjectDeclarations() {
    let (facts, directory) = crate::sdk::member_facts(&[(
        "Foundation",
        r#"public struct Date {
  public var timeIntervalSince1970: Swift.Double { get }
  public func seconds() -> Swift.Double
  public var label: Swift.String { get }
}
"#,
    )]);
    let mut index = index(&["extension Date { var label: Bool { false } }"]);
    index.read_sdk(Some(std::sync::Arc::new(facts)));
    let query = |member: &str, written: &str| Query::StoredOfType {
        owner: "Date".to_string(),
        member: member.to_string(),
        written: vec![written.to_string()],
        if_unknown: None,
    };
    let mut reporter = crate::norm::Reporter::new("test", crate::norm::Severity::Warning);
    for member in ["timeIntervalSince1970", "seconds"] {
        reporter.report(0, 1, "test");
        reporter.unless(Query::Not(Box::new(query(member, "Double"))));
    }
    Query::batch_member_types(&mut reporter.findings);
    assert!(!index.answers(reporter.findings[0].unless.as_ref().unwrap(), 0));
    std::fs::remove_dir_all(directory).unwrap();
    assert!(!index.answers(reporter.findings[1].unless.as_ref().unwrap(), 0));
    assert!(index.answers(&query("label", "Bool"), 0));
    assert!(!index.answers(&query("label", "String"), 0));
}

fn environment_index(sources: &[&str], kind: TargetKind) -> Index {
    let files: Vec<SourceFile> = sources
        .iter()
        .enumerate()
        .map(|(number, source)| SourceFile::parse(&format!("F{number}.swift"), (*source).to_string()))
        .collect();
    let mut index = Index::build(files.iter().map(Declared::of));
    let target = Target { kind, ..Target::default() };
    let mut assigned = FileTargets::with_capacity(files.len());
    for _ in &files {
        assigned.push([1]);
    }
    index.place_files(vec![Target::default(), target], assigned);
    index
}

#[test]
fn environmentProviders_CollectConstructorsTypedValuesMembersSelfAndPreviewCalls() {
    let index = environment_index(
        &[
            "final class Store { static let shared: Store = Store(); func install() { _ = Screen().environmentObject(Self.shared) } }\nstruct Screen {}\nfunc build() { let model: Store = Store(); _ = Screen().environmentObject(model) }; let root = Screen().environment(Store.shared)",
            "final class Base {}\nfinal class Child: Base {}\nlet root = Screen().environmentObject(Child())",
            "#Preview { Screen().environmentObject(Store()) }\nfinal class Container { var body: some View { Screen().environmentObject(self) } }",
        ],
        TargetKind::Executable,
    );

    for name in ["Store", "Base", "Child", "Container"] {
        assert!(index.answers(&Query::EnvironmentObjectProvided(name.to_string()), 0), "{name}");
    }
    assert!(!index.answers(&Query::EnvironmentObjectProvided("Screen".to_string()), 0));
}

#[test]
fn environmentProviders_UnknownOneArgumentCallsConservativelySuppressAndTwoArgumentEnvironmentDoesNot() {
    let unknown = environment_index(
        &[
            "final class Store {}",
            "let root = Screen().environmentObject(unknownFactory()).environment(unknownEnvironment())",
        ],
        TargetKind::Executable,
    );
    assert!(unknown.answers(&Query::EnvironmentObjectProvided("Store".to_string()), 0));

    let key_path = environment_index(
        &["final class Store {}", "let root = Screen().environment(\\.colorScheme, .dark)"],
        TargetKind::Executable,
    );
    assert!(!key_path.answers(&Query::EnvironmentObjectProvided("Store".to_string()), 0));
}

#[test]
fn returnsBool_WithComments_ReadsTheReturnType() {
    for (source, expected) in [
        ("func f() -> /* ok */ Bool { true }", true),
        ("func f() -> Bool // note\n{ true }", true),
        ("func f<T>(_ t: T) -> /* ok */ Swift.Bool /* note */ where T: Equatable { true }", true),
        ("func f() -> /* ok */ Bool? { nil }", false),
        ("func f() -> Int // Bool\n{ 1 }", false),
        ("func f() -> (() -> Bool) /* note */ { { true } }", false),
    ] {
        let file = SourceFile::parse("Test.swift", source.to_string());
        let decl = file.decls.iter().find(|decl| decl.kind == DeclKind::Func).unwrap();

        assert_eq!(returns_bool(&file, decl), expected, "{source}");
    }
}

#[test]
fn returnType_WithSeparatedTokens_KeepsTheLastTypeName() {
    let mut buffer = String::new();
    for (source, expected) in [
        ("func f() -> Outer<Int, Bool> /* note */ .Inner? { fatalError() }", Some("Inner")),
        ("func f() -> some Loading { fatalError() }", Some("someLoading")),
        ("func f() -> (() -> Bool) { { true } }", None),
        ("func f() -> Swift.Bool { true }", Some("Bool")),
    ] {
        let file = SourceFile::parse("Test.swift", source.to_string());
        let decl = file.decls.iter().find(|decl| decl.kind == DeclKind::Func).unwrap();

        assert_eq!(return_type(&file, decl, &mut buffer), expected, "{source}");
    }
}

macro_rules! type_paths {
    ($($test:ident: $written:expr => $path:expr,)*) => {
        $(
            #[test]
            fn $test() {
                assert_eq!(type_path($written).as_deref(), $path);
            }
        )*
    };
}

type_paths! {
    typePath_WithAPlainName_IsTheName: "Store" => Some("Store"),
    typePath_WithOptionalMarks_DropsThem: " Store?! " => Some("Store"),
    typePath_WithGenericArguments_DropsThem: "Box<Array<Int>, [String: Int]>" => Some("Box"),
    typePath_WithAFunctionTypeAsAGenericArgument_DropsIt: "Box<() -> Void>?" => Some("Box"),
    typePath_WithAQualifiedName_KeepsEveryComponent: "Foundation.NotificationCenter" => Some("Foundation.NotificationCenter"),
    typePath_WithGenericArgumentsInsideThePath_DropsThem: "Outer<Int>.Inner" => Some("Outer.Inner"),
    typePath_WithParentheses_ReadsTheInnerType: "(Store)?" => Some("Store"),
    typePath_WithBackticks_DropsThem: "Outer.`Type`" => Some("Outer.Type"),
    typePath_WithAMetatype_IsNone: "Store.Type" => None,
    typePath_WithAProtocolMetatype_IsNone: "Loading.Protocol" => None,
    typePath_WithAnExistential_IsNone: "any Loading" => None,
    typePath_WithAnOpaqueType_IsNone: "some Loading" => None,
    typePath_WithAnArray_IsNone: "[Store]" => None,
    typePath_WithAFunctionType_IsNone: "(Int) -> Store" => None,
    typePath_WithATuple_IsNone: "(Int, Store)" => None,
    typePath_WithAComposition_IsNone: "Loading & Saving" => None,
    typePath_WithInout_IsNone: "inout Store" => None,
    typePath_WithAnUnclosedGeneric_IsNone: "Box<Int" => None,
    typePath_Empty_IsNone: "" => None,
}

#[test]
fn typeKind_WithDeclarationsInTheSameFile_NamesEachKind() {
    let index = index(&["struct S {}\nenum E { case a }\nclass C {}\nactor A {}\nprotocol P {}\nextension S {}\n"]);

    let kinds: Vec<_> = ["S", "E", "C", "A", "P"].iter().map(|name| index.type_kind(name)).collect();

    assert_eq!(kinds, [Some("struct"), Some("enum"), Some("class"), Some("actor"), Some("protocol")]);
}

#[test]
fn typeKind_WithADeclarationInAnotherFile_ReadsIt() {
    let index = index(&["final class SettingsViewModel {}\n", "protocol Loading: AnyObject {}\n"]);

    assert_eq!(index.type_kind("SettingsViewModel?"), Some("class"));
    assert_eq!(index.type_kind("Loading"), Some("protocol"));
}

#[test]
fn typeKind_WithANestedType_ReadsTheLastComponent() {
    let index = index(&["struct Outer {\n  enum Mode { case a }\n}\n"]);

    assert_eq!(index.type_kind("Outer.Mode"), Some("enum"));
    assert_eq!(index.type_kind("Outer<Int>.Mode!"), Some("enum"));
}

#[test]
fn typeKind_WithTheSameNameDeclaredAsTwoKinds_IsNone() {
    let index = index(&["struct Kind {}\n", "enum Kind { case a }\n", "class Mode {}\nprotocol Mode {}\n"]);

    assert_eq!(index.type_kind("Kind"), None);
    assert_eq!(index.type_kind("Mode"), None);
}

#[test]
fn typeKind_WithAnExtensionOnly_IsNone() {
    let index = index(&["extension Unseen {}\n"]);

    assert_eq!(index.type_kind("Unseen"), None);
    assert_eq!(index.type_kind("Missing"), None);
}

#[test]
fn oneDesignatedInitializer_WithALocalSuperclass_UsesTheProjectDeclaration() {
    let mut index = index(&["class Base { init() {}\n init(value: Int) {} }\n"]);
    index.read_sdk(Some(std::sync::Arc::new(
        crate::sdk::Facts::known(&[]).with_swift("Kit", "open class Base {\n  public init()\n}\n"),
    )));
    let query = Query::OneDesignatedInitializer { class: "Base".to_string(), allow_sdk: true };

    assert!(!index.answers(&query, 0));
}

#[test]
fn typeKind_WithATypealias_FollowsItsTarget() {
    let index = index(&[
        "typealias Store = Real\nclass Real {}\n",
        "typealias Both = P & Q\nprotocol P {}\nprotocol Q {}\n",
        "typealias Mixed = Real & P\ntypealias Lost = Elsewhere\ntypealias Loop = Loop\n",
    ]);

    assert_eq!(index.type_kind("Store"), Some("class"));
    assert_eq!(index.type_kind("Both"), Some("protocol"));
    assert_eq!(index.type_kind("Mixed"), None);
    assert_eq!(index.type_kind("Lost"), None);
    assert_eq!(index.type_kind("Loop"), None);
}

#[test]
fn typeKind_WithSdkTypes_ReadsTheirKind() {
    let mut index = index(&["struct Model {}\n"]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(
        &["Sendable"],
        &[],
        &["Date"],
        &["NotificationCenter"],
    ))));

    assert_eq!(index.type_kind("Sendable"), Some("protocol"));
    assert_eq!(index.type_kind("Date?"), Some("struct"));
    assert_eq!(index.type_kind("NotificationCenter"), Some("class"));
    assert_eq!(index.type_kind("Swift.Date"), Some("struct"));
    assert_eq!(index.type_kind("Elsewhere.Date"), None);
    assert_eq!(index.type_kind("Model"), Some("struct"));
}

#[test]
fn typeKind_WithTheRunAndTheSdkDisagreeing_UsesTheRunDeclaration() {
    let mut index = index(&["class Date {}\nstruct NotificationCenter {}\nclass Session {}\n"]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(
        &[],
        &[],
        &["Date"],
        &["NotificationCenter", "Session"],
    ))));

    assert_eq!(index.type_kind("Date"), Some("class"));
    assert_eq!(index.type_kind("NotificationCenter"), Some("struct"));
    assert_eq!(index.type_kind("Session"), Some("class"));
}

#[test]
fn typeKind_WithSdkCStructs_UsesQualifiedRunDeclarationsFirst() {
    let mut index = index(&["struct Outer {\n  class CGPoint {}\n}\nclass timeval {}\nstruct Local {}\n"]);
    index.read_sdk(Some(std::sync::Arc::new(
        crate::sdk::Facts::known_types(&[], &[], &[], &[]).with_structs(&["CGPoint", "timeval", "Local"]),
    )));

    assert_eq!(index.type_kind("timeval"), Some("class"));
    assert_eq!(index.type_kind("Outer.CGPoint"), Some("class"));
    assert_eq!(index.type_kind("CGPoint"), None);
    assert_eq!(index.type_kind("Local"), Some("struct"));
    assert_eq!(index.type_kind("Outer.timeval"), None);
    assert!(index.answers(&Query::KnownType("timeval".to_string()), 0));
    assert!(!index.answers(&Query::KnownType("Missing".to_string()), 0));
}

#[test]
fn referenceType_WithEachKindOfDeclaration_HoldsForClassesActorsAndProtocolsOnly() {
    let index = index(&[
        "final class Store {}\nactor Cache {}\nprotocol Loading {}\nstruct Limits {}\nenum Mode { case a }\nstruct Twice {}\n",
        "final class Twice {}\n",
    ]);
    let reference = |name: &str| index.answers(&Query::ReferenceType(name.to_string()), 0);

    assert!(reference("Store") && reference("Cache") && reference("Loading"));
    assert!(!reference("Limits") && !reference("Mode") && !reference("Missing"));
    assert!(!reference("Twice"));
}

#[test]
fn typeKind_WithObjectiveCDeclarations_ReadsClassesAndProtocols() {
    let mut index = index(&[""]);
    let objc = "@interface NSObject\n@end\n@interface NSNotificationCenter : NSObject\n@end\n\
                @protocol NSCopying\n@end\ntypedef id<NSAlias> NSAlias;\n";
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(&[], &[], &[], &[]).with_objc(objc))));

    assert_eq!(index.type_kind("NSObject"), Some("class"));
    assert_eq!(index.type_kind("NSNotificationCenter!"), Some("class"));
    assert_eq!(index.type_kind("NSCopying"), Some("protocol"));
    assert_eq!(index.type_kind("NSAlias"), None);
}

fn header_index(header: &[u8], source: &str) -> Index {
    let file = SourceFile::parse("A.swift", source.to_string());
    let header = Declared::of_header(header, &mut Vec::new(), &mut Vec::new());
    let mut index = Index::build([Declared::of(&file)].into_iter().chain(header));
    index.place(Vec::new(), |_| 0);
    index
}

#[test]
fn typeKind_WithProjectObjectiveCHeaders_AnswersPrimaryClassesAndProtocols() {
    let header = b"@protocol WidgetDelegate <NSObject>\n- (void)widgetDidChange;\n@end\n\
        @interface Widget : NSObject\n@end\n@interface Root\n@end\n@protocol Widget\n@end\n\
        NS_SWIFT_NAME(Gadget.Part)\n@interface XYZPart : NSObject\n@end\n\
        @interface Widget (Extras) <NSCopying>\n@end\n";
    let index = header_index(header, "let value = 1\n");

    assert_eq!(index.type_kind("Widget"), Some("class"));
    assert_eq!(index.type_kind("WidgetDelegate"), Some("protocol"));
    assert_eq!(index.type_kind("WidgetProtocol"), Some("protocol"));
    assert_eq!(index.type_kind("Root"), Some("class"));
    assert_eq!(index.type_kind("Gadget.Part"), Some("class"));
    assert_eq!(index.type_kind("XYZPart"), None);
    assert_eq!(index.type_kind("NSCopying"), None);
}

#[test]
fn witnessesOutsideTheRun_WithAProtocolOfAProjectHeader_KeepsItsRequirementsUnknown() {
    let header = b"@protocol Loader <NSObject>\n- (void)load;\n@end\n";
    let index = header_index(header, "class A: Loader {\n  func load() throws {}\n}\n");

    assert!(index.witnesses_outside_the_run("A", "load", None, 0));
}

#[test]
fn answers_WithAGlobalOfAnotherModule_DoesNotHideTheName() {
    let files = [SourceFile::parse("A/print.swift", "func print() {}\n".to_string())];
    let mut index = Index::build([Declared::of(&files[0])]);

    index.place(Vec::new(), |_| 1);

    assert!(index.answers_in(&Query::Global("print".to_string()), 1));
    assert!(!index.answers_in(&Query::Global("print".to_string()), 0));
}

#[test]
fn keeps_WithAShadowedBoolInOneTarget_SuppressesTheSharedFinding() {
    let mut index = index(&["struct Bool {}", "", "", ""]);
    let mut assigned = FileTargets::with_capacity(4);
    for targets in [&[1][..], &[2], &[2, 1], &[0]] {
        assigned.push(targets.iter().copied());
    }
    index.place_files(Vec::new(), assigned);
    let check = Check::BoolName(None);

    assert!(!index.keeps(&check, "flag", 0));
    assert!(index.keeps(&check, "flag", 1));
    assert!(!index.keeps(&check, "flag", 2));
    assert!(index.keeps(&check, "flag", 3));
}

#[test]
fn answers_CalledOutsideTests_HoldsForAFunctionOfAFileOutsideEveryTestTarget() {
    let helper = SourceFile::parse("Sources/A/Timeout.swift", "func withTimeout() {}\n".to_string());
    let test = SourceFile::parse("Tests/ATests/T.swift", "@Test func runs() {\n  withTimeout()\n}\n".to_string());
    let asked = |helper_outside: bool| {
        let mut index = Index::build([Declared::scan_references(&helper, true, !helper_outside), Declared::of(&test)]);
        index.place(Vec::new(), |_| 0);
        (
            index.answers(&Query::CalledInTests("withTimeout".to_string()), 0),
            index.answers(&Query::CalledOutsideTests("withTimeout".to_string()), 0),
        )
    };

    assert_eq!(asked(false), (true, false));
    assert_eq!(asked(true), (true, true));
}

#[test]
fn answers_IsolationUnsettled_HoldsWhenAnyTargetOfTheFileHasUnsettledIsolation() {
    let target = |unsettled: bool| Target {
        name: "T".to_string(),
        isolation: None,
        isolation_unsettled: unsettled,
        ..Target::default()
    };
    let mut index = index(&["", "", ""]);
    let mut assigned = FileTargets::with_capacity(3);
    assigned.push([1, 2]);
    assigned.push([1]);
    assigned.push([0]);
    index.place_files(vec![Target::default(), target(false), target(true)], assigned);

    assert!(index.asks_for_modules(&Query::IsolationUnsettled));
    assert!(index.answers(&Query::IsolationUnsettled, 0));
    assert!(!index.answers(&Query::IsolationUnsettled, 1));
    assert!(!index.answers(&Query::IsolationUnsettled, 2));
    assert!(!index.answers(&Query::IsolationUnsettled, 3));
}

#[test]
fn answers_MainActorByDefault_EvaluatesNegationInEachTarget() {
    let target = |isolation: Option<&str>| Target {
        name: "T".to_string(),
        isolation: isolation.map(str::to_string),
        ..Target::default()
    };
    let mut index = index(&["", "", "", ""]);
    let mut assigned = FileTargets::with_capacity(4);
    assigned.push([1, 2]);
    assigned.push([1, 3]);
    assigned.push([3, 4]);
    assigned.push([0]);
    index.place_files(
        vec![
            Target::default(),
            target(Some("MainActor")),
            target(Some("MainActor")),
            target(None),
            target(Some("nonisolated")),
        ],
        assigned,
    );
    let not_isolated = Query::Not(Box::new(Query::MainActorByDefault));

    assert!(index.asks_for_modules(&Query::MainActorByDefault));
    assert!(index.answers(&Query::MainActorByDefault, 0));
    assert!(index.answers(&Query::MainActorByDefault, 1));
    assert!(!index.answers(&Query::MainActorByDefault, 2));
    assert!(!index.answers(&Query::MainActorByDefault, 3));
    assert!(!index.answers(&Query::MainActorByDefault, 4));
    assert!(!index.answers(&not_isolated, 0));
    assert!(index.answers(&not_isolated, 1));
    assert!(index.answers(&not_isolated, 2));
}

#[test]
fn answers_NotDeployedFrom_RequiresEveryTargetOfTheFileToReachTheThreshold() {
    use crate::project::{Layout, Version};

    let introduced =
        Introduced::new(Version::new(14, 0), Version::new(17, 0), Version::new(17, 0), Version::new(10, 0));
    let mut layout = Layout::default();
    for (name, platforms) in [
        ("App", "platforms: [.iOS(.v17), .macOS(.v14)],"),
        ("Widget", "platforms: [.iOS(\"17.1\")],"),
        ("Legacy", "platforms: [.iOS(.v16)],"),
        ("Unresolved", "platforms: [.iOS(.v17), .tvOS(version)],"),
        ("Unspecified", ""),
    ] {
        let manifest =
            format!("let package = Package(name: \"{name}\", {platforms} targets: [.target(name: \"{name}\")])");
        layout.add_package("", Package::read(&SourceFile::parse("Package.swift", manifest)));
    }
    let (targets, _) = layout.file_targets(&[]);
    let rows = [&[1, 2][..], &[1, 3], &[1, 4], &[4, 3], &[3, 4], &[5], &[]];
    let mut assigned = FileTargets::with_capacity(rows.len());
    for targets in rows {
        assigned.push(targets.iter().copied());
    }
    let mut index = index(&[]);
    index.place_files(targets, assigned);
    let query = Query::NotDeployedFrom(introduced);
    let ruled_out = |slot| {
        let before = crate::sdk::gaps();
        (index.answers(&query, slot), crate::sdk::gaps() - before)
    };

    assert!(index.asks_for_modules(&query));
    for (slot, expected) in
        [Some(true), Some(false), None, Some(false), Some(false), None, None, None].into_iter().enumerate()
    {
        assert_eq!(index.deployed_from(introduced, slot), expected, "slot {slot}");
        assert_eq!(ruled_out(slot), (expected != Some(true), usize::from(expected.is_none())), "slot {slot}");
    }
    let negated = Query::Not(Box::new(query));
    assert!(index.asks_for_modules(&negated));
    assert!(index.answers(&negated, 0));
    assert!(!index.answers(&negated, 1));
}

#[test]
fn answers_NotLocalizedPackageTarget_RequiresAResourceBundleInEveryTarget() {
    let localized =
        Target { package_default_localization: Some("en".into()), has_package_resources: true, ..Target::default() };
    let no_localization = Target { package_default_localization: None, ..localized.clone() };
    let no_resources = Target { has_package_resources: false, ..localized.clone() };
    let mut assigned = FileTargets::with_capacity(6);
    for targets in [&[1][..], &[1, 2], &[1, 3], &[4, 1], &[0, 1], &[]] {
        assigned.push(targets.iter().copied());
    }
    let mut index = index(&[]);
    let query = Query::NotLocalizedPackageTarget;
    assert!(index.answers(&query, 0));
    index.place_files(vec![Target::default(), localized.clone(), localized, no_localization, no_resources], assigned);

    assert!(index.asks_for_modules(&query));
    let negated = Query::Not(Box::new(query.clone()));
    for (slot, suppressed) in [false, false, true, true, true, true, true].into_iter().enumerate() {
        assert_eq!(index.answers(&query, slot), suppressed, "slot {slot}");
        assert_eq!(index.answers(&negated, slot), !suppressed, "slot {slot}");
    }
}

#[test]
fn answers_EitherWithNotExecutableTarget_AccountsForEveryTargetOfTheFile() {
    let app = Target { kind: TargetKind::Executable, ..Target::default() };
    let tests = Target { kind: TargetKind::Test, ..Target::default() };
    let mut assigned = FileTargets::with_capacity(3);
    assigned.push([1, 2]);
    assigned.push([1]);
    assigned.push([2]);
    let mut index = index(&[]);
    index.place_files(vec![Target::default(), app, tests], assigned);
    let either = Query::Either(
        Box::new(Query::NotExecutableTarget),
        Box::new(Query::EnvironmentObjectProvided("Store".to_string())),
    );

    assert!(!index.answers(&either, 0));
    assert!(!index.answers(&either, 1));
    assert!(index.answers(&either, 2));
    assert!(!index.answers_in(&either, 1));
    assert!(index.answers_in(&either, 2));
}

#[test]
fn asks_for_modules_WithOnlyNamesNoFileDeclares_IsFalse() {
    let index = index(&["func print() {}\n"]);
    let either = |name: &str| {
        Query::Either(Box::new(Query::Subclassed("A".to_string())), Box::new(Query::Global(name.to_string())))
    };

    assert!(index.asks_for_modules(&either("print")));
    assert!(!index.asks_for_modules(&either("FileManager")));
    assert!(!index.asks_for_modules(&Query::Subclassed("print".to_string())));
}

#[test]
fn inherited_WithAttributesGenericsAndCompositions_NamesEachEntry() {
    let entries: Vec<&str> =
        inherited("Base<Int, String>, @unchecked Sendable, ~Copyable, any Foundation.P & Q, `Escaped`").collect();

    assert_eq!(entries, ["Base", "Sendable", "P", "Q", "Escaped"]);
}

#[test]
fn inherited_WithIsolatedConformances_NamesTheProtocols() {
    let entries: Vec<&str> =
        inherited("nonisolated P, @MainActor nonisolated Q, nonisolated\n  Foundation.R & S, nonisolatedT").collect();

    assert_eq!(entries, ["P", "Q", "R", "S", "nonisolatedT"]);
}

#[test]
fn subclassed_WithAnIsolatedConformanceFirst_RecordsTheProtocolNotTheKeyword() {
    let index = index(&["class Base: nonisolated P {}\n", "final class Child: Base {}\n"]);

    assert!(index.subclassed("Base"));
    assert!(!index.subclassed("nonisolated"));
}

#[test]
fn conformsOutsideTheRun_WithProtocolsTheRunDeclares_IsFalse() {
    let mut index = index(&[
        "protocol Loader: AnyObject, Sendable {}\nprotocol Cached: Loader {}\n",
        "struct S: Cached {}\nfinal class T: XCTestCase {}\nenum E: String, Sendable { case a }\nactor A {}\nclass Base: NSObject {}\nfinal class Child: Base, Loader {}\n",
    ]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(
        &["Sendable"],
        &[],
        &["String"],
        &["XCTestCase", "NSObject"],
    ))));

    for name in ["S", "T", "E", "A", "Base", "Child", "Undeclared"] {
        assert!(!index.conforms_outside_the_run(name), "{name}");
    }
}

#[test]
fn conformsOutsideTheRun_WithAProtocolTheRunDoesNotDeclare_IsTrue() {
    let index = index(&[
        "protocol Wrapped: UITableViewDelegate {}\nclass Responder: NSObject, WKUIDelegate {}\nactor Session: URLSessionDelegate {}\nclass Store {}\nfinal class Table: Wrapped {}\n",
        "extension Store: Identifiable {}\nfinal class Child: Responder {}\nextension Foreign: UITableViewDelegate {}\n",
    ]);

    for name in ["Responder", "Session", "Store", "Child", "Table", "Foreign"] {
        assert!(index.conforms_outside_the_run(name), "{name}");
    }
    assert!(!index.conforms_outside_the_run("Outer.Store"));
}

#[test]
fn conformsOutsideTheRun_WithSameNamedTypesInOtherScopes_AnswersForTheOwner() {
    let index = index(&[
        "protocol Known {}\nenum Holder { actor Foo: Known {} }\nenum Other { actor Foo: UIKitDelegate {} }\nfunc make() { actor Foo: Known {} }\n",
    ]);

    assert!(!index.conforms_outside_the_run("Holder.Foo"));
    assert!(index.conforms_outside_the_run("Other.Foo"));
    assert!(!index.conforms_outside_the_run("make.Foo"));
    assert!(!index.conforms_outside_the_run("Foo"));
}

#[test]
fn conformsOutsideTheRun_WithASwiftProtocolOfTheSdk_IsFalseUnlessTheRunRedeclaresIt() {
    let mut index = index(&[
        "class Store: NSObject, ObservableObject, Codable {}\nprotocol Hashable: UITableViewDelegate {}\nfinal class Model: NSObject, Codable, Hashable {}\nfinal class Web: NSObject, WKUIDelegate {}\nextension Value: Codable {}\n",
    ]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(
        &["Codable", "Hashable", "ObservableObject"],
        &[],
        &[],
        &["NSObject"],
    ))));

    assert!(!index.conforms_outside_the_run("Store"));
    assert!(!index.conforms_outside_the_run("Value"));
    assert!(index.conforms_outside_the_run("Model"));
    assert!(index.conforms_outside_the_run("Web"));
}

#[test]
fn refines_class_bound_or_unknown_SdkProtocol_ReadsItsClassConstraint() {
    let mut index = index(&[
        "protocol A: View {}\nprotocol B: ObservableObject {}\nprotocol C: Mystery {}\nprotocol D: Equatable {}\n",
    ]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_bound(
        &["View", "Equatable"],
        &["ObservableObject"],
    ))));
    let asked = |name: &str| index.refines_class_bound_or_unknown(name_key(name));

    assert!(!asked("A"));
    assert!(asked("B"));
    assert!(asked("C"));
    assert!(!asked("D"));
}

#[test]
fn answers_ProtocolOfTheSdk_IsAProtocolUnlessTheRunDeclaresATypeOfThatName() {
    let mut index = index(&["class View {}\n"]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&["View", "ObservableObject"]))));

    assert!(index.answers(&Query::Protocol("ObservableObject".to_string()), 0));
    assert!(!index.answers(&Query::Protocol("View".to_string()), 0));
    assert!(!index.answers(&Query::Protocol("XCTestCase".to_string()), 0));
}

#[test]
fn answers_TypeModifierOfAClass_HoldsInTheSameModuleOnly() {
    let files = [
        SourceFile::parse(
            "A/Cache.swift",
            "final class Cache {}\npublic class Store {}\nstruct Value {}\n".to_string(),
        ),
        SourceFile::parse("B/Cache.swift", "final class Other {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    let final_ = |name: &str| Query::TypeModifier(name.to_string(), "final".to_string());

    index.place(Vec::new(), |slot| [1, 2][slot]);

    assert!(index.answers_in(&final_("Cache"), 1));
    assert!(index.answers_in(&final_("Cache"), 0));
    assert!(!index.answers_in(&final_("Cache"), 2));
    assert!(!index.answers_in(&final_("Store"), 1));
    assert!(!index.answers_in(&Query::TypeModifier("Store".to_string(), "public".to_string()), 1));
    assert!(!index.answers_in(&final_("Value"), 1));
    assert!(!index.answers_in(&final_("Other"), 1));
    assert!(index.asks_for_modules(&Query::Not(Box::new(final_("Cache")))));
    assert!(!index.asks_for_modules(&final_("Value")));
}

#[test]
fn conformsOutsideTheRun_WithASwiftProtocolOfTheSdkFirst_ReadsItAsAKnownProtocol() {
    let mut index = index(&[
        "class A: Equatable {}\nclass B: Mystery {}\nclass C: Equatable, Mystery {}\nclass D: Base, Mystery {}\nclass Base {}\n",
    ]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&["Equatable"]))));

    assert!(!index.conforms_outside_the_run("A"));
    assert!(index.conforms_outside_the_run("B"));
    assert!(index.conforms_outside_the_run("C"));
    assert!(index.conforms_outside_the_run("D"));
}

#[test]
fn witnessesOutsideTheRun_WithObjectiveCFacts_ReadsTheRequirementsOfTheProtocolsAClassInherits() {
    let objc = "@protocol NSObjectProtocol\n- (BOOL)isEqual:(id)object;\n@end\n\
                @protocol NSTableViewDelegate <NSObjectProtocol>\n@optional\n- (void)tableView:(NSInteger)t;\n@end\n\
                @interface NSObject <NSObjectProtocol>\n@end\n\
                @interface NSResponder : NSObject\n@end\n";
    let mut index = index(&[
        "class A: NSResponder {}\nclass B: NSTableViewDelegate {}\nclass C: Unheard {}\nclass D: Unheard, NSObjectProtocol {}\nclass E: NSObject, Mystery {}\n",
    ]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&[]).with_objc(objc))));
    let witnesses = |name: &str, member: &str| index.witnesses_outside_the_run(name, member, None, 0);

    assert!(!witnesses("A", "helper"));
    assert!(witnesses("A", "isEqual"));
    assert!(!witnesses("B", "helper"));
    assert!(witnesses("B", "tableView"));
    assert!(witnesses("B", "isEqual"));
    assert!(witnesses("C", "helper"));
    assert!(witnesses("D", "helper"));
    assert!(witnesses("E", "helper"));
}

#[test]
fn witnessesOutsideTheRun_WithAFirstInheritedNameKnownNowhere_HoldsBack() {
    let objc = "@interface NSObject\n@end\n";
    let mut index = index(&[
        "class A: Unheard {}\nclass B: Store {}\nclass C: NSObject {}\nclass D: Base {}\nclass Base: Unheard {}\n",
    ]);
    index
        .read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(&[], &[], &[], &["Store"]).with_objc(objc))));
    let witnesses = |name: &str| index.witnesses_outside_the_run(name, "helper", None, 0);

    assert!(witnesses("A"));
    assert!(!witnesses("B"));
    assert!(!witnesses("C"));
    assert!(witnesses("D"));
}

#[test]
fn witnessesOutsideTheRun_WithASuperclassOfAProjectHeader_FollowsItToItsParent() {
    let objc = "@interface NSObject\n@end\n@interface XCTestCase : NSObject\n@end\n";
    let file = SourceFile::parse("T.swift", "class A: Base {}\nclass B: Orphan {}\n".to_string());
    let header = Declared::of_header(
        b"@interface Base : XCTestCase\n@end\n@interface Orphan : Missing\n@end\n",
        &mut Vec::new(),
        &mut Vec::new(),
    );
    let mut index = Index::build([Declared::of(&file)].into_iter().chain(header));
    index.place(Vec::new(), |_| 0);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(&[], &[], &[], &[]).with_objc(objc))));

    assert!(!index.witnesses_outside_the_run("A", "helper", None, 0));
    assert!(index.witnesses_outside_the_run("B", "helper", None, 0));
}

#[test]
fn witnessesOutsideTheRun_WithATypealiasOfAProtocolTheRunDeclares_ReadsTheProtocol() {
    let index = index(&[
        "protocol Shim {}\ntypealias Api = Shim\ntypealias Lost = Unheard\nclass A: Api {}\nclass B: Lost {}\n",
    ]);

    assert!(!index.witnesses_outside_the_run("A", "helper", Some("Api"), 0));
    assert!(index.witnesses_outside_the_run("B", "helper", Some("Lost"), 0));
}

#[test]
fn witnessesOutsideTheRun_WithATypealiasOfAComposition_ReadsEachPart() {
    let index = index(&[
        "protocol A {}\nprotocol B {}\ntypealias AB = any A & B\ntypealias AU = A & Unheard\nclass X: AB {}\nclass Y: AU {}\n",
    ]);

    assert!(!index.witnesses_outside_the_run("X", "helper", Some("AB"), 0));
    assert!(index.witnesses_outside_the_run("Y", "helper", Some("AU"), 0));
}

#[test]
fn answers_ClosureReturnsVoid_ReadsTheLastParameterOfEveryFunctionOfThatName() {
    let index = index(&[
        "func perform(_ action: () -> Void) {}\nfunc mixed(_ a: () -> Void) {}\nfunc mixed(_ a: () -> Int) {}\n\
         func make<T>(_ body: @escaping () throws -> T) {}\nfunc plain(_ value: Int) {}\n",
    ]);
    let void = |name: &str| index.answers(&closure_call(name, &[None], 0), 0);

    assert!(void("perform"));
    assert!(!void("mixed"));
    assert!(!void("make"));
    assert!(!void("plain"));
    assert!(!void("unknown"));
}

#[test]
fn answers_ClosureReturnsVoid_WithALabel_ReadsTheParameterWithThatLabel() {
    let index = index(&[
        "func refresh(action: () -> Void, other: () -> Int) {}\nfunc run(_ first: () -> Void, then second: () -> Int) {}\n\
         func both(action: () -> Void) {}\nfunc both(action: () -> Int) {}\nfunc inner(outer action: () -> Void) {}\n",
    ]);
    let void = |name: &str, labels: &[Option<&str>], target| index.answers(&closure_call(name, labels, target), 0);

    assert!(void("refresh", &[Some("action"), Some("other")], 0));
    assert!(!void("refresh", &[Some("action"), Some("other")], 1));
    assert!(!void("refresh", &[Some("action")], 0));
    assert!(!void("run", &[None, Some("then")], 1));
    assert!(!void("run", &[Some("first")], 0));
    assert!(!void("both", &[Some("action")], 0));
    assert!(void("inner", &[Some("outer")], 0));
    assert!(!void("inner", &[Some("action")], 0));
}

#[test]
fn answers_ClosureReturnsVoid_WithSeveralTrailingClosures_MatchesTheFirstByTheForwardScan() {
    let index = index(&[
        "func button(action: () -> Void, label: () -> Int) {}\nfunc pair(_ first: () -> Int, second: () -> Void) {}\n\
         func mixed(action: () -> Void, label: () -> Int) {}\nfunc mixed(action: () -> Int, label: () -> Int) {}\n\
         func titled(_ title: String, action: () -> Void, label: () -> Int) {}\n",
    ]);
    let first = |name: &str, labels: &[Option<&str>], target| index.answers(&closure_call(name, labels, target), 0);

    assert!(first("button", &[None, Some("label")], 0));
    assert!(!first("pair", &[None, Some("second")], 0));
    assert!(!first("mixed", &[None, Some("label")], 0));
    assert!(first("titled", &[Some("_"), None, Some("label")], 1));
    assert!(!first("button", &[None, Some("action")], 0));
    assert!(!first("unknown", &[None, Some("label")], 0));
}

fn closure_call(name: &str, labels: &[Option<&str>], target: usize) -> Query {
    let arguments = labels
        .iter()
        .enumerate()
        .map(|(at, label)| ClosureArgument {
            label: label.map(str::to_string),
            ty: None,
            is_closure: at == target || label.is_none(),
        })
        .collect();
    Query::ClosureReturnsVoid(name.to_string(), ClosureOf { arguments, target })
}

#[test]
fn readUses_NamesTheCallWhoseClosureStartsWithATask() {
    let file = SourceFile::parse(
        "F.swift",
        "func f() {\n  view.onAppear { Task { await a() } }\n  list.refreshable(action: 1) { Task { await b() } }\n  \
         run { x in Task.detached { await c() } }\n  other { work(); Task { await d() } }\n  let t = Task { await e() }\n}\n"
            .to_string(),
    );
    let mut found = read_uses(&file, ScanNeeds::CLOSURES, false, &mut Scratch::default());
    found.sort_unstable();
    let expected: Vec<Box<str>> = ["onAppear", "onAppear\u{1}", "refreshable", "refreshable\u{1}", "run", "run\u{1}"]
        .iter()
        .map(|&name| name.into())
        .collect();

    assert_eq!(found, expected);
}

#[test]
fn readUses_WithSeveralTrailingClosures_NamesTheCallByTheLabelOfTheClosureHoldingTheTask() {
    let file = SourceFile::parse(
        "F.swift",
        "func f() {\n  Button { Task { await a() } } label: { Text(\"t\") }\n  Button { go() } label: { Task { await b() } }\n  \
         Outer.Inner(action: { Task { await c() } })\n}\n"
            .to_string(),
    );
    let mut found = read_uses(&file, ScanNeeds::CLOSURES, false, &mut Scratch::default());
    found.sort_unstable();
    let expected: Vec<Box<str>> =
        ["Button\u{1}", "Button", "Button:label", "Inner:action"].iter().map(|&name| name.into()).collect();
    let mut expected = expected;
    expected.sort_unstable();

    assert_eq!(found, expected);
}

#[test]
fn answers_WitnessesOutsideTheRun_FollowsTheSuperclassOfTheSameModuleOnly() {
    let files = [
        SourceFile::parse("A/S.swift", "class S: Unheard {}\n".to_string()),
        SourceFile::parse("B/S.swift", "class S: NSObject {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    index.place(Vec::new(), |slot| [1, 2][slot]);
    index.read_sdk(Some(std::sync::Arc::new(
        crate::sdk::Facts::known_types(&[], &[], &[], &[]).with_objc("@interface NSObject\n@end\n"),
    )));
    let witnesses = Query::WitnessesOutsideTheRun("S".to_string(), "helper".to_string(), None);

    assert!(index.answers_in(&witnesses, 1));
    assert!(!index.answers_in(&witnesses, 2));
    assert!(index.asks_for_modules(&witnesses));
}

#[test]
fn answers_WitnessesOutsideTheRun_WithTheFirstNameOfTheDeclaration_IgnoresTheSameNameElsewhere() {
    let files = [
        SourceFile::parse("A/S.swift", "class S: NSObject {}\n".to_string()),
        SourceFile::parse("B/S.swift", "class S: Unheard {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    index.place(Vec::new(), |_| 1);
    index.read_sdk(Some(std::sync::Arc::new(
        crate::sdk::Facts::known_types(&[], &[], &[], &[]).with_objc("@interface NSObject\n@end\n"),
    )));
    let asked =
        |first: &str| Query::WitnessesOutsideTheRun("S".to_string(), "helper".to_string(), Some(first.to_string()));

    assert!(!index.answers_in(&asked("NSObject"), 1));
    assert!(index.answers_in(&asked("Unheard"), 1));
}

#[test]
fn witnessesOutsideTheRun_SwiftProtocolRefiningAnObjectiveCProtocol_ReadsTheObjectiveCRequirements() {
    let objc = "@protocol NSObject\n@end\n@protocol UISceneDelegate <NSObject>\n- (void)sceneDidBecomeActive:(id)scene;\n@end\n";
    let mut index = index(&["class A: NSObject, UIHostingSceneDelegate {}\n"]);
    let facts = crate::sdk::Facts::known(&[])
        .requiring(&[("UIHostingSceneDelegate", "rootScene")])
        .opening("UIHostingSceneDelegate", false, &["UISceneDelegate"])
        .with_objc(objc);
    index.read_sdk(Some(std::sync::Arc::new(facts)));

    assert!(index.witnesses_outside_the_run("A", "sceneDidBecomeActive", None, 0));
    assert!(!index.witnesses_outside_the_run("A", "helper", None, 0));
    assert!(!index.witnesses_outside_the_run("A", "rootScene", None, 0));
    assert!(index.answers(&Query::WitnessesRequirement("A".to_string(), "rootScene".to_string()), 0));
}

#[test]
fn conformsOutsideTheRun_OfAnExtensionOfAnSdkStructOrEnum_IsFalse() {
    let mut index = index(&[
        "extension URL: Mystery {}\nextension Store: Mystery {}\nextension Mine: Mystery {}\nstruct Mine {}\nextension Other.Style: Mystery {}\n",
    ]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(
        &[],
        &[],
        &["URL", "Table.Style"],
        &["Store"],
    ))));

    assert!(!index.conforms_outside_the_run("URL"));
    assert!(!index.conforms_outside_the_run("Table.Style"));
    assert!(index.conforms_outside_the_run("Other.Style"));
    assert!(index.conforms_outside_the_run("Store"));
    assert!(!index.conforms_outside_the_run("Mine"));
}

#[test]
fn answers_WitnessesRequirement_ReadsTheRequirementsOfTheProtocolsOfTheRun() {
    let mut index = index(&["protocol Q {\n  var name: String { get }\n}\nprotocol P: Q {\n  func run()\n}\n\
         struct A: P {}\nstruct B: Equatable {}\nstruct C: P, Mystery {}\nclass D: Base {}\nclass Base: P {}\nclass E: NSObject {}\nstruct F {}\n"]);
    index.read_sdk(Some(std::sync::Arc::new(
        crate::sdk::Facts::known(&["Equatable"]).requiring(&[("Equatable", "hash")]),
    )));
    let witnesses =
        |name: &str, member: &str| index.answers(&Query::WitnessesRequirement(name.to_string(), member.to_string()), 0);

    assert!(witnesses("A", "run"));
    assert!(witnesses("A", "name"));
    assert!(!witnesses("A", "helper"));
    assert!(witnesses("B", "hash"));
    assert!(!witnesses("B", "helper"));
    assert!(witnesses("C", "helper"));
    assert!(witnesses("D", "run"));
    assert!(!witnesses("D", "helper"));
    assert!(witnesses("E", "helper"));
    assert!(!witnesses("F", "helper"));
}

#[test]
fn answers_NotTestCase_FollowsTheBaseClassOfTheSameModuleOnly() {
    let files = [
        SourceFile::parse("A/Base.swift", "class Base: XCTestCase {}\nclass Leaf: Base {}\n".to_string()),
        SourceFile::parse("B/Base.swift", "class Base {}\nclass Leaf: Base {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    index.place(Vec::new(), |slot| [1, 2][slot]);
    let not_test = Query::NotTestCase("Base".to_string());

    assert!(!index.answers_in(&not_test, 1));
    assert!(index.answers_in(&not_test, 2));
    assert!(index.asks_for_modules(&not_test));
    assert!(!index.asks_for_modules(&Query::NotTestCase("XCTestCase".to_string())));
}

#[test]
fn answers_NotTestCase_ReachesABaseClassOfAnotherModuleWhenTheOwnHasNone() {
    let files = [
        SourceFile::parse("Support/Base.swift", "class Shared: XCTestCase {}\n".to_string()),
        SourceFile::parse("Tests/Leaf.swift", "class Leaf: Shared {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    index.place(Vec::new(), |slot| [1, 2][slot]);

    assert!(!index.answers_in(&Query::NotTestCase("Shared".to_string()), 2));
}

#[test]
fn answers_NotTestCase_WithABaseDeclaredDifferentlyInTwoUnseenModules_LeavesTheAncestryUnresolved() {
    let files = [
        SourceFile::parse("One/Base.swift", "class Shared: XCTestCase {}\n".to_string()),
        SourceFile::parse("Two/Base.swift", "class Shared: NSObject {}\n".to_string()),
        SourceFile::parse("Three/Same.swift", "class Agreed: XCTestCase {}\n".to_string()),
        SourceFile::parse("Tests/Leaf.swift", "class Leaf: Shared {}\nclass Other: Agreed {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    index.place(Vec::new(), |slot| [1, 2, 3, 4][slot]);
    let unresolved = |class: &str| index.answers_in(&Query::UnresolvedAncestry(vec![class.to_string()]), 4);

    assert!(unresolved("Leaf"));
    assert!(!unresolved("Other"));
    assert!(!index.answers_in(&Query::NotTestCase("Other".to_string()), 4));
}

#[test]
fn visible_WithMoreModulesThanAWord_AnswersOnlyTheSeenPairs() {
    let mut index = index(&["", "", ""]);
    let mut assigned = FileTargets::with_capacity(3);
    assigned.push([130]);
    assigned.push([63]);
    assigned.push([63, 130]);
    index.see(131, [(1, 130), (64, 63)]);
    index.place_files(Vec::new(), assigned);

    assert!(index.visible(1, 0));
    assert!(!index.visible(1, 1));
    assert!(index.visible(64, 1));
    assert!(!index.visible(64, 0));
    assert!(!index.visible(129, 0));
    assert!(index.visible(1, 2));
    assert!(index.visible(64, 2));
    assert!(!index.visible(129, 2));
    assert!(!index.visible(u32::MAX, 0));
    assert!(index.visible(0, 0));
}

#[test]
fn targets_of_WithTwoAliasesOfOneName_ReturnsBoth() {
    let index = index(&["typealias Key = First\ntypealias Other = Third\n", "typealias Key = Second\n"]);
    let mut targets: Vec<u64> = index.targets_of(name_key("Key")).collect();
    let mut wanted = vec![qualified_key("First"), qualified_key("Second")];
    targets.sort_unstable();
    wanted.sort_unstable();

    assert_eq!(targets, wanted);
    assert_eq!(index.targets_of(name_key("Missing")).count(), 0);
}

#[test]
fn answers_TypeModifierOfANestedClass_UsesTheQualifiedName() {
    let index =
        index(&["enum Outer {\n  final class Cache {}\n  class Store {}\n}\nclass Cache {}\nfinal class Store {}\n"]);
    let final_ = |name: &str| Query::TypeModifier(name.to_string(), "final".to_string());

    assert!(index.answers(&final_("Outer.Cache"), 0));
    assert!(!index.answers(&final_("Cache"), 0));
    assert!(!index.answers(&final_("Outer.Store"), 0));
    assert!(index.answers(&final_("Store"), 0));
}

#[test]
fn answers_ConformsThroughASuperclassOrRefinementOfAnotherModule_DoesNotHold() {
    let files = [
        SourceFile::parse("A/Child.swift", "final class Child: Base {}\nfinal class Row: Labelled {}\n".to_string()),
        SourceFile::parse("A/Base.swift", "class Base: CustomStringConvertible {}\n".to_string()),
        SourceFile::parse("B/Base.swift", "class Base {}\nprotocol Labelled: CustomStringConvertible {}\n".to_string()),
        SourceFile::parse("A/Labelled.swift", "protocol Labelled {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    let conforms = |name: &str| Query::Conforms(name.to_string(), "CustomStringConvertible".to_string());

    index.place(Vec::new(), |slot| [1, 1, 2, 1][slot]);

    assert!(index.answers_in(&conforms("Child"), 1));
    assert!(!index.answers_in(&conforms("Child"), 2));
    assert!(!index.answers_in(&conforms("Row"), 1));
    assert!(index.answers_in(&conforms("Row"), 0));
}

#[test]
fn answers_ConformsThroughExtensionsRefinementAndSuperclass_HoldsInTheSameModuleOnly() {
    let files = [
        SourceFile::parse(
            "A/P.swift",
            "struct P {}\nclass Base {}\nfinal class Child: Base {}\nprotocol Labelled: CustomStringConvertible {}\n"
                .to_string(),
        ),
        SourceFile::parse("A/P+Text.swift", "extension Base: Labelled {}\n".to_string()),
        SourceFile::parse("B/P+Text.swift", "extension P: CustomStringConvertible {}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    let conforms = |name: &str| Query::Conforms(name.to_string(), "CustomStringConvertible".to_string());

    index.place(Vec::new(), |slot| [1, 1, 2][slot]);

    assert!(index.answers_in(&conforms("Child"), 1));
    assert!(index.answers_in(&conforms("Base"), 1));
    assert!(!index.answers_in(&conforms("P"), 1));
    assert!(index.answers_in(&conforms("P"), 2));
    assert!(index.answers_in(&conforms("P"), 0));
    assert!(index.answers_in(&Query::Not(Box::new(conforms("Other"))), 1));
    assert!(index.asks_for_modules(&Query::Not(Box::new(conforms("P")))));
    assert!(!index.asks_for_modules(&conforms("Other")));
}

#[test]
fn answers_ComparesStoredThroughIsEqualOfAnObjectiveCClass_ReadsTheHeaders() {
    let mut index = index(&["struct P: Hashable {\n  var id: Token\n  var other: Plain\n}\n"]);
    let headers = "@protocol NSObjectProtocol\n@end\n@interface NSObject <NSObjectProtocol>\n@end\n\
        @interface Token : NSObject\n@end\n@interface Plain\n@end\n";
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&[]).with_objc(headers))));
    let compares = |stored: &str| {
        let by_is_equal = vec![stored.to_string()];
        let compared = if stored == "id" { vec!["other".to_string()] } else { vec!["id".to_string()] };
        index.answers(&Query::ComparesStored("P".to_string(), compared, by_is_equal), 0)
    };

    assert!(compares("id"));
    assert!(!compares("other"));
}

#[test]
fn answers_ConformsOfAnSdkTypeAndOfARunTypeAdoptingAnSdkProtocol_ReadsTheSdkFacts() {
    let with_sdk = |source: &str| {
        let mut index = index(&[source]);
        index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::conforming(&[
            ("Array", "Collection"),
            ("String", "Collection"),
            ("RandomAccessCollection", "Collection"),
        ]))));
        index
    };
    let plain = with_sdk("struct Ring: RandomAccessCollection {}\nstruct Array {}\n");
    let qualified = with_sdk("struct Other: Kit.RandomAccessCollection {}\n");
    let conforms =
        |index: &Index, name: &str| index.answers(&Query::Conforms(name.to_string(), "Collection".to_string()), 0);

    assert!(conforms(&plain, "String"));
    assert!(conforms(&plain, "Ring"));
    assert!(!conforms(&plain, "Array"));
    assert!(!conforms(&plain, "Data"));
    assert!(!conforms(&qualified, "Other"));
}

#[test]
fn conformsOutsideTheRun_WithAStructOrEnum_IsFalse() {
    let index = index(&[
        "struct Value: Codable {}\nenum Mode: Int8, Hashable { case a }\nstruct Plain {}\n",
        "extension Plain: UITableViewDelegate {}\n",
    ]);

    for name in ["Value", "Mode", "Plain", "Outer.Plain"] {
        assert!(!index.conforms_outside_the_run(name), "{name}");
    }
}

#[test]
fn answers_HasMemberDeclaredInAnExtensionInAnotherFile_Holds() {
    let index =
        index(&["struct Outer { struct P {} }\n", "extension Outer.P {\n  func hash(into h: inout Hasher) {}\n}\n"]);
    let has = |owner: &str, member: &str| index.answers(&Query::HasMember(owner.to_string(), member.to_string()), 0);

    assert!(has("Outer.P", "hash"));
    assert!(has("Outer", "P"));
    assert!(!has("P", "hash"));
    assert!(!has("Outer.P", "into"));
    assert!(index.asks_for_modules(&Query::HasMember("Outer.P".to_string(), "hash".to_string())));
    assert!(!index.asks_for_modules(&Query::HasMember("Outer.P".to_string(), "hashValue".to_string())));
}

#[test]
fn answers_HasMemberDeclaredInAnotherModule_DoesNotHold() {
    let files = [
        SourceFile::parse("A/P.swift", "struct P {}\n".to_string()),
        SourceFile::parse("B/P+Hash.swift", "extension P {\n  func hash(into h: inout Hasher) {}\n}\n".to_string()),
        SourceFile::parse("Loose/P+Hash.swift", "extension P {\n  var hashValue: Int { 0 }\n}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    let query = |member: &str| Query::HasMember("P".to_string(), member.to_string());

    index.place(Vec::new(), |slot| [1, 2, 0][slot]);

    assert!(index.answers_in(&query("hash"), 2));
    assert!(!index.answers_in(&query("hash"), 1));
    assert!(index.answers_in(&query("hash"), 0));
    assert!(index.answers_in(&query("hashValue"), 1));
}

#[test]
fn answers_IsolatesFactsOfSameNamedTypesInUnrelatedTargets() {
    let mut index = index(&[
        "protocol Loadable { func load() }\n\
         class Store: Loadable { init() {} init(seed: Int) {} func load() {} }\n\
         class Child: Store { override func load() {} }\n\
         struct Record {}\nprotocol Marker {}\n",
        "protocol Loadable { func save() }\n\
         class Store { init() {} func load() {} }\n\
         class Child { func save() {} }\n\
         class Record {}\nstruct Marker {}\n",
        "class Store { init() {} func load() {} }\n",
    ]);
    index.place(Vec::new(), |slot| [1, 2, 3][slot]);
    let check = |query: Query, expected: [bool; 3]| {
        assert_eq!([0, 1, 2].map(|slot| index.answers(&query, slot)), expected, "{query:?}");
    };

    check(Query::Subclassed("Store".into()), [true, false, false]);
    check(Query::OverriddenBelow("Store".into(), "load".into()), [true, false, false]);
    check(Query::OneDesignatedInitializer { class: "Store".into(), allow_sdk: false }, [false, true, true]);
    check(Query::Conforms("Store".into(), "Loadable".into()), [true, false, false]);
    check(Query::WitnessesRequirement("Store".into(), "load".into()), [true, false, false]);
    check(Query::RequiresKnown("Child".into(), "load".into()), [true, false, false]);
    check(Query::ValueType("Record".into()), [true, false, false]);
    check(Query::DeclaresType("Record".into()), [true, true, false]);
    check(Query::Protocol("Marker".into()), [true, false, false]);
}

#[test]
fn answers_ResolvesSharedInheritanceAndExtensionsInEachDeclaringTarget() {
    let mut index = index(&[
        "protocol Loadable { func load() }\nclass Store {}\n",
        "protocol Loadable { func save() }\nclass Store {}\n",
        "class Shared: Store {}\n",
        "extension Store: Loadable {}\n",
        "class Imported: Store { func refresh() {} }\n",
        "struct Outer { class Store {} }\nclass Store {}\nclass Nested: Outer.Store {}\n",
    ]);
    let mut assigned = FileTargets::with_capacity(6);
    assigned.push([1]);
    assigned.push([2]);
    assigned.push([1, 2]);
    assigned.push([1]);
    assigned.push([3]);
    assigned.push([4]);
    index.see(5, [(3, 2)]);
    index.place_files(Vec::new(), assigned);
    let conforms = |name: &str| Query::Conforms(name.into(), "Loadable".into());
    let witness = Query::WitnessesRequirement("Shared".into(), "load".into());
    let witness_of = Query::WitnessesRequirementOf("Store".into(), "load".into());
    let overridden = Query::OverriddenBelow("Store".into(), "refresh".into());

    assert!(index.answers_in(&conforms("Shared"), 1));
    assert!(!index.answers_in(&conforms("Shared"), 2));
    assert!(index.answers(&witness, 2));
    assert!(index.answers(&witness_of, 0));
    assert!(!index.answers(&witness_of, 1));
    assert!(!index.answers(&overridden, 0));
    assert!(index.answers(&overridden, 1));
    assert!(index.answers(&Query::Subclassed("Outer.Store".into()), 5));
    let graph = index.inheritance();
    let top = index.symbols.paths.get(&name_key("Store")).unwrap();
    let top_level = graph.visible_nodes(&index, top, 4, |symbol| symbol.kind == TypeKind::Class).next().unwrap();
    assert!(graph.children.at(top_level.0 as usize).is_empty());
}

#[test]
fn witnessesOutsideTheRun_ResolvesAQualifiedAliasInAnImportedDependency() {
    let mut index = index(&[
        "import Dependency\nclass Store: Outer.Shim {}\n",
        "enum Outer { typealias Shim = Known }\nprotocol Known {}\n",
        "enum Outer { typealias Shim = Mystery }\n",
    ]);
    let mut assigned = FileTargets::with_capacity(3);
    assigned.push([1]);
    assigned.push([2]);
    assigned.push([3]);
    index.see(4, []);
    index.place_files_with_dependencies(vec![Target::default(); 2], assigned, [(2, "Dependency")].into_iter());

    let query = Query::WitnessesOutsideTheRun("Store".into(), "load".into(), Some("Shim".into()));
    assert!(!index.answers(&query, 0));
    assert!(index.visible(1, 1));
    assert!(!index.visible(1, 2));
}

#[test]
fn subclassed_WithTheSubclassInAnotherFile_SeesIt() {
    let index = index(&["class Base {}\n", "final class Child: Module.Base<Int>, Sendable {}\n"]);

    assert!(index.subclassed("Base"));
    assert!(!index.subclassed("Sendable"));
    assert!(!index.subclassed("Child"));
}

#[test]
fn flowText_FileVariant_LoadsLazilyFromDiskAndMatchesOwned() {
    let path = std::env::temp_dir().join(format!("regula-flowtext-{}.swift", std::process::id()));
    std::fs::write(&path, "func greet() {}\n").unwrap();
    let lazy = FlowText::File(path.clone(), std::sync::OnceLock::new());
    if let FlowText::File(_, loaded) = &lazy {
        assert!(loaded.get().is_none());
    }
    assert_eq!(lazy.as_str(), "func greet() {}\n");
    if let FlowText::File(_, loaded) = &lazy {
        assert!(loaded.get().is_some());
    }
    let owned = FlowText::Owned("func greet() {}\n".into());
    assert_eq!(owned.as_str(), lazy.as_str());
    let _ = std::fs::remove_file(&path);
    let missing = FlowText::File(path, std::sync::OnceLock::new());
    assert_eq!(missing.as_str(), "");
}

#[test]
fn flowSource_WithInMemoryFile_KeepsOwnedTextEvenWhenDiskDiffers() {
    let path = std::env::temp_dir().join(format!("regula-flowsource-inmem-{}.swift", std::process::id()));
    std::fs::write(&path, "class DiskOnly {}\n").unwrap();
    let in_memory = "class Staged {\n  var delegate: AnyObject?\n  func set(_ d: AnyObject) { delegate = d }\n}\n";
    let file = crate::syntax::SourceFile::read_in_memory(
        &path,
        "Staged.swift",
        in_memory.to_string(),
        crate::syntax::LanguageMode::Swift6,
    );
    let declared = Declared::scan_with(&file, false, ScanNeeds::DELEGATES);
    let flow = declared.shapes.as_deref().and_then(|shapes| shapes.flow.as_ref()).expect("delegate flow recorded");
    assert!(matches!(flow.text, FlowText::Owned(_)));
    assert_eq!(flow.text.as_str(), in_memory);
    let _ = std::fs::remove_file(path);
}

#[test]
fn scanNeeds_LayoutWrites_GatesViewMembersAndObservableTypes() {
    let source = "import SwiftUI\n@Observable final class Model { var width = 0 }\nstruct Panel: View {\n  @State private var width: CGFloat = 0\n  var body: some View { Color.clear }\n}\n";
    let file = SourceFile::parse("Panel.swift", source.to_string());
    let counts = |needs| {
        let declared = Declared::scan_with(&file, false, needs);
        declared.attributes.as_deref().map_or((0, 0), |facts| (facts.view_members.len(), facts.observable_types.len()))
    };

    assert_eq!(counts(ScanNeeds::NONE), (0, 0));
    assert_eq!(counts(ScanNeeds::ALL.without(ScanNeeds::LAYOUT_WRITES)), (0, 0));
    assert_eq!(counts(ScanNeeds::LAYOUT_WRITES), (2, 1));
    assert_eq!(counts(ScanNeeds::ALL), (2, 1));
}

#[test]
fn scanNeeds_IndividualFlags_GateOnlyRequestedFacts() {
    let source = "import SwiftUI\nstruct EnvView: View {\n  @EnvironmentObject var store: Store\n  var delegate: AnyObject?\n  var body: some View { Text(\"hi\").environmentObject(Store()) }\n  func set(_ d: AnyObject) { delegate = d }\n  func run(_ work: () -> Void) { work() }\n}\n";
    let file = SourceFile::parse("EnvView.swift", source.to_string());
    let none = Declared::scan_with(&file, false, ScanNeeds::NONE);
    let env = Declared::scan_with(&file, false, ScanNeeds::ENVIRONMENT);
    let del = Declared::scan_with(&file, false, ScanNeeds::DELEGATES);

    assert!(none.shapes.as_deref().is_none_or(|shapes| shapes.flow.is_none()));
    assert!(env.shapes.as_deref().is_none_or(|shapes| shapes.flow.is_none()));
    assert!(del.shapes.as_deref().is_some_and(|shapes| shapes.flow.is_some()));

    let query = Query::EnvironmentObjectProvided("Store".to_string());
    assert!(!Index::build([none]).answers(&query, 0));
    assert!(Index::build([env]).answers(&query, 0));
}

#[test]
fn scanNeeds_PlusOperands_AreCollectedOnlyWhenAsked() {
    let source = "struct Money {}\nfunc + (left: Money, right: Money) -> Money { left }\n";
    let file = SourceFile::parse("Money.swift", source.to_string());
    let query = Query::PlusOverloaded(None);

    let nominals = Declared::scan_with(&file, false, ScanNeeds::NOMINALS);
    let asked = Declared::scan_with(&file, false, ScanNeeds::PLUS_OPERANDS);
    let nothing = Declared::scan_with(&file, false, ScanNeeds::NONE);

    assert!(!Index::build([nominals]).answers(&query, 0));
    assert!(!Index::build([nothing]).answers(&query, 0));
    assert!(Index::build([asked]).answers(&query, 0));
}

#[test]
fn scanNeeds_EachConstant_IsADistinctSingleBitAndAllIsTheirUnion() {
    let mut seen = 0u16;
    for needs in ScanNeeds::EACH {
        assert_eq!(needs.0.count_ones(), 1, "{:#b}", needs.0);
        assert_eq!(seen & needs.0, 0, "{:#b} repeats a bit", needs.0);
        seen |= needs.0;
    }
    assert_eq!(ScanNeeds::ALL.0, seen);
    assert_eq!(ScanNeeds::NONE.0, 0);
    assert_eq!(ScanNeeds::CLOSURE_EFFECTS.0, 1 << 6);
    assert_eq!(ScanNeeds::CHANGES.0, 1 << 7);
    assert_eq!(ScanNeeds::NOMINALS.0, 1 << 8);
    assert_eq!(ScanNeeds::LAZY_ROWS.0, 1 << 9);
    assert_eq!(ScanNeeds::MAIN_HELPERS.0, 1 << 10);
    assert_eq!(ScanNeeds::LAYOUT_WRITES.0, 1 << 11);
    assert_eq!(ScanNeeds::PLUS_OPERANDS.0, 1 << 12);
}

#[test]
fn closureEffects_WithSendableEscapingOptionalAndAliases_MatchesSwiftSemantics() {
    let index = index(&["func plainSendable(_ body: @Sendable () -> Void) {}\n\
         func escapingSendable(_ body: @escaping @Sendable () -> Void) {}\n\
         func sendableEscaping(_ body: @Sendable @escaping () -> Void) {}\n\
         func optionalSendable(_ body: (@Sendable () -> Void)?) {}\n\
         func genericOptional(_ body: Optional<@Sendable () -> Void>) {}\n\
         func sendableAsync(_ body: @Sendable () async -> Void) async {}\n\
         func optionalAsync(_ body: Optional<@Sendable () async -> Void>) {}\n\
         typealias Action = @Sendable () -> Void\n\
         typealias OptAction = (@Sendable () -> Void)?\n\
         typealias AsyncAction = @Sendable () async -> Void\n\
         func aliasInline(_ body: Action) {}\n\
         func aliasEscaping(_ body: @escaping Action) {}\n\
         func aliasOptional(_ body: OptAction) {}\n\
         func aliasAsync(_ body: AsyncAction) async {}\n"]);
    let effect = |function: &str, effect: ClosureEffect| {
        index.answers(
            &Query::ClosureParameter {
                function: function.to_string(),
                owner: ClosureOwner::Bare(None),
                call: ClosureOf {
                    arguments: vec![ClosureArgument { label: None, ty: None, is_closure: true }],
                    target: 0,
                },
                effect,
            },
            0,
        )
    };

    assert!(effect("plainSendable", ClosureEffect::Inline));
    assert!(!effect("plainSendable", ClosureEffect::Async));
    assert!(!effect("escapingSendable", ClosureEffect::Inline));
    assert!(!effect("sendableEscaping", ClosureEffect::Inline));
    assert!(!effect("optionalSendable", ClosureEffect::Inline));
    assert!(!effect("genericOptional", ClosureEffect::Inline));
    assert!(effect("sendableAsync", ClosureEffect::Inline));
    assert!(effect("sendableAsync", ClosureEffect::Async));
    assert!(!effect("optionalAsync", ClosureEffect::Inline));
    assert!(effect("optionalAsync", ClosureEffect::Async));
    assert!(effect("aliasInline", ClosureEffect::Inline));
    assert!(!effect("aliasEscaping", ClosureEffect::Inline));
    assert!(!effect("aliasOptional", ClosureEffect::Inline));
    assert!(effect("aliasAsync", ClosureEffect::Async));
}

#[test]
fn protocolWitness_FollowsClassFirstParentLocalSubProtocolsAndSuperclassesWithoutRecordingGaps() {
    let objc = "@protocol NSObject\n@end\n@protocol DragInfo <NSObject>\n@property BOOL animatesToDestination;\n@end\n";
    let mut index = index(&["final class DirectClass: DragInfo {}\n\
         protocol LocalDrag: DragInfo {}\n\
         struct ViaLocalProto: LocalDrag {}\n\
         class DragBase: NSObject, DragInfo {}\n\
         final class DragSub: DragBase {}\n\
         struct UnknownOnly: UnfetchedProto {}\n"]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&[]).with_objc(objc))));
    let required =
        |owner: &str, member: &str| index.answers(&Query::ProtocolWitness(owner.to_string(), member.to_string()), 0);

    assert!(required("DirectClass", "animatesToDestination"));
    assert!(!required("DirectClass", "customFlag"));
    assert!(required("ViaLocalProto", "animatesToDestination"));
    assert!(required("DragSub", "animatesToDestination"));
    assert!(!required("UnknownOnly", "animatesToDestination"));
}

#[test]
fn protocolWitness_ResolvesAliasesExtensionsVisibilityAndGuardsFalseExemptions() {
    let objc = "\
@protocol NSObject\n@end\n\
@protocol DragInfo <NSObject>\n@property BOOL animatesToDestination;\n@end\n\
@interface NSView : NSObject\n@property BOOL opaque;\n@end\n";
    let mut index = index(&["protocol P {\n  var loading: Bool { get }\n}\n\
         protocol Q {\n  var ready: Bool { get }\n}\n\
         protocol HelperOnly {}\n\
         extension HelperOnly {\n  var loading: Bool { false }\n}\n\
         typealias PQ = P & Q\n\
         typealias LocalAlias = P\n\
         typealias MyDrag = DragInfo\n\
         typealias QualifiedDrag = AppKit.DragInfo\n\
         typealias CycleA = CycleB\n\
         typealias CycleB = CycleA\n\
         struct ViaComposition: PQ {}\n\
         struct ViaAlias: LocalAlias {}\n\
         final class ViaSdkAlias: MyDrag {}\n\
         final class ViaQualifiedSdkAlias: QualifiedDrag {}\n\
         struct ViaCycle: CycleA {}\n\
         struct HelperAdopter: HelperOnly {}\n\
         class PlainBase {\n  var loading = false\n}\n\
         final class PlainSub: PlainBase {}\n\
         final class SubView: NSView {}\n\
         struct Plain {}\n\
         struct EquatableOnly: Equatable {}\n\
         extension P {}\n\
         extension DragInfo {}\n"]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&["Equatable"]).with_objc(objc))));
    let witness =
        |owner: &str, member: &str| index.answers(&Query::ProtocolWitness(owner.to_string(), member.to_string()), 0);

    assert!(witness("ViaComposition", "loading"));
    assert!(witness("ViaComposition", "ready"));
    assert!(!witness("ViaComposition", "other"));
    assert!(witness("ViaAlias", "loading"));
    assert!(witness("ViaSdkAlias", "animatesToDestination"));
    assert!(witness("ViaQualifiedSdkAlias", "animatesToDestination"));
    assert!(!witness("ViaCycle", "loading"));
    // Protocol extension helpers are NOT protocol requirements.
    assert!(!witness("HelperAdopter", "loading"));
    // Non-protocol superclass members and @interface properties are NOT protocol requirements.
    assert!(!witness("PlainSub", "loading"));
    assert!(!witness("SubView", "opaque"));
    // Protocol default implementations in `extension P` and `extension DragInfo`.
    assert!(witness("P", "loading"));
    assert!(!witness("P", "extra"));
    assert!(witness("DragInfo", "animatesToDestination"));
    assert!(!witness("DragInfo", "customFlag"));
    // Strict `asks_for_modules` avoids module loading for plain types and non-Bool callees.
    assert!(!index.asks_for_modules(&Query::ProtocolWitness("Plain".to_string(), "loading".to_string())));
    assert!(index.asks_for_modules(&Query::ProtocolWitness("ViaAlias".to_string(), "loading".to_string())));
    assert!(!index.check_asks_for_modules(&Check::BoolMember {
        callee: Some(name_key("UUID")),
        owner_path: qualified_key("EquatableOnly"),
        owner_name: name_key("EquatableOnly"),
    }));
}

#[test]
fn protocolWitness_RespectsMultiTargetVisibility() {
    let files = [
        SourceFile::parse("A/P.swift", "protocol P {\n  var flag: Bool { get }\n}\n".to_string()),
        SourceFile::parse("B/S.swift", "struct Visible: P {\n  var flag = false\n}\n".to_string()),
        SourceFile::parse("C/S.swift", "struct Hidden: P {\n  var flag = false\n}\n".to_string()),
    ];
    let mut index = Index::build(files.iter().map(Declared::of));
    let mut assigned = FileTargets::with_capacity(3);
    for target in [1u32, 2, 3] {
        assigned.push([target]);
    }
    index.see(4, [(2, 1)]);
    index.place_files(vec![Target::default(); 4], assigned);

    assert!(index.answers(&Query::ProtocolWitness("Visible".to_string(), "flag".to_string()), 1));
    assert!(!index.answers(&Query::ProtocolWitness("Hidden".to_string(), "flag".to_string()), 2));
}

#[test]
fn protocolWitness_WithCyclesAndDiamondInheritance_StaysFast() {
    use std::fmt::Write;
    let mut source = String::from(
        "class CycleA: CycleB {}\nclass CycleB: CycleA {}\n\
         protocol ProtoA: ProtoB {}\nprotocol ProtoB: ProtoA {}\n\
         typealias AliasA = AliasB\ntypealias AliasB = AliasA\n\
         struct CycleAdopter: ProtoA, AliasA {}\n",
    );
    for level in 0..29 {
        let next = level + 1;
        let _ = writeln!(
            source,
            "protocol L{level}A: L{next}A, L{next}B {{}}\nprotocol L{level}B: L{next}A, L{next}B {{}}"
        );
    }
    source.push_str("protocol L29A: DragInfo {}\nprotocol L29B: DragInfo {}\nstruct Leaf: L0A, L0B {}\n");
    let objc = "@protocol NSObject\n@end\n@protocol DragInfo <NSObject>\n@property BOOL animatesToDestination;\n@end\n";
    let mut index = index(&[&source]);
    index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known(&[]).with_objc(objc))));

    let started = std::time::Instant::now();
    assert!(!index.answers(&Query::ProtocolWitness("CycleA".to_string(), "flag".to_string()), 0));
    assert!(!index.answers(&Query::ProtocolWitness("CycleAdopter".to_string(), "flag".to_string()), 0));
    assert!(index.answers(&Query::ProtocolWitness("Leaf".to_string(), "animatesToDestination".to_string()), 0));
    assert!(!index.answers(&Query::ProtocolWitness("Leaf".to_string(), "missing".to_string()), 0));
    assert!(started.elapsed().as_secs_f64() < 1.0, "took {:?}", started.elapsed());
}
