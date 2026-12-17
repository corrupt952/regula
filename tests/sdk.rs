#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::path::PathBuf;
use std::process::Output;
use support::{Project, finish};

const INTERFACE: &str = "// swift-interface-format-version: 1.0\n\
public protocol Equatable {\n}\n\
@available(macOS 10.15, *)\npublic protocol Identifiable<ID> : Swift::Equatable {\n  associatedtype ID\n}\n\
@objc public protocol Loader : ObjectiveC::NSObjectProtocol {\n}\n\
public protocol Bridged : ObjectiveC::NSObjectProtocol {\n}\n\
open class NSObject {\n}\n";

const SOURCE: &str = "final class Model: NSObject, Identifiable {\n  func load() async { log() }\n}\n\
final class Web: NSObject, Loader {\n  func load() async { log() }\n}\n\
final class Other: NSObject, Bridged {\n  func load() async { log() }\n}\n";

impl Project {
    fn new(name: &str) -> Self {
        let project = Self::temporary(name);
        project.write("work/regula.toml", "");
        project.write("work/Model.swift", SOURCE);
        let module = "developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk/usr/lib/swift/Swift.swiftmodule";
        for triple in ["arm64e-apple-macos", "arm64-apple-macos", "x86_64-apple-macos"] {
            project.write(&format!("{module}/{triple}.swiftinterface"), INTERFACE);
        }
        project
    }

    fn run_with_sdk(&self, developer: &str, cache: &str, environment: &[(&str, &str)], arguments: &[&str]) -> Output {
        let mut command = self.regula();
        command
            .args(arguments)
            .current_dir(self.root.join("work"))
            .env("DEVELOPER_DIR", self.root.join(developer))
            .env("XDG_CACHE_HOME", self.root.join(cache));
        for (name, value) in environment {
            command.env(name, value);
        }
        finish(&mut command, arguments, None)
    }

    fn cached(&self, cache: &str) -> Vec<PathBuf> {
        std::fs::read_dir(self.root.join(cache).join("regula"))
            .map(|entries| {
                entries.flatten().map(|entry| entry.path()).filter(|path| !path.ends_with(".pruned")).collect()
            })
            .unwrap_or_default()
    }
}

fn reported(output: &Output) -> Vec<String> {
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines: Vec<String> = text
        .lines()
        .filter(|line| line.contains("async-without-await"))
        .map(|line| line[..line.find(": ").unwrap_or(0)].to_string())
        .collect();
    lines.sort();
    lines
}

fn only(extra: &[&'static str]) -> Vec<&'static str> {
    let mut arguments = vec!["check", "--only", "async-without-await"];
    arguments.extend_from_slice(extra);
    arguments
}

#[test]
fn check_WithASwiftProtocolOfTheSdk_ReportsItsMemberOnEveryThreadCount() {
    let project = Project::new("swift-protocol");

    for jobs in ["1", "4"] {
        let output = project.run_with_sdk("developer", "cache", &[], &only(&["--jobs", jobs]));

        assert_eq!(reported(&output), ["Model.swift:2:15"], "{}", String::from_utf8_lossy(&output.stdout));
    }
}

#[test]
fn check_WithoutAnSdk_TreatsEveryProtocolTheRunDoesNotDeclareAsUnknown() {
    let project = Project::new("no-sdk");

    let output = project.run_with_sdk("nowhere", "cache", &[], &only(&[]));

    assert!(reported(&output).is_empty(), "{}", String::from_utf8_lossy(&output.stdout));
    assert!(project.cached("cache").is_empty());
}

fn xctest_run(project: &Project, developer: &str, format: &str) -> Output {
    project.write("work/A.swift", "import XCTest\nlet app = XCUIApplication()\n");
    project.run_with_sdk(developer, "cache", &[], &["check", "--only", "tests-no-xctest", "--format", format])
}

#[test]
fn check_WithoutAnSdk_JudgesAFileThatOnlyImportsXctestAndCountsOverAnArray() {
    let project = Project::new("no-sdk-plain");
    project.write("work/A.swift", "import XCTest\n");
    project.write("work/B.swift", "func f(items: [Int]) {\n  for i in 0...(items.count - 1) { print(i) }\n}\n");

    let output =
        project.run_with_sdk("nowhere", "cache", &[], &["check", "--only", "tests-no-xctest,no-count-minus-one-range"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("A.swift:1:1: warning[tests-no-xctest]"), "{stdout}");
    assert!(stdout.contains("B.swift:2:13: warning[no-count-minus-one-range]"), "{stdout}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn check_WithoutAnSdk_LeavesAFileThatNamesAnXctestMetricOrAnInterpolatedUiTypeAlone() {
    let project = Project::new("no-sdk-metric");
    project.write("work/A.swift", "import XCTest\nlet metric = XCTClockMetric()\n");
    project.write("work/B.swift", "import XCTest\nlet text = \"\\(XCUIApplication())\"\n");
    project.write("work/C.swift", "import XCTest\nlet app = `XCUIApplication`()\n");

    let output = project.run_with_sdk("nowhere", "cache", &[], &["check", "--only", "tests-no-xctest"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("[tests-no-xctest]"), "{stdout}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("(tests-no-xctest 3)"));
}

#[test]
fn check_WithoutAnSdk_NamesTheNormsItCouldNotJudgeOnStandardError() {
    let project = Project::new("unknown-note");

    let output = xctest_run(&project, "nowhere", "text");

    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "regula: 1 place in 1 norm was not judged because the SDK facts or the build settings were not available (tests-no-xctest 1)\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2 files, 0 errors, 0 warnings, 0 fixable\n");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn check_WithoutAnSdk_KeepsJsonOutputFreeOfTheNote() {
    let project = Project::new("unknown-json");

    let output = xctest_run(&project, "nowhere", "json");

    assert!(output.stdout.is_empty(), "{}", String::from_utf8_lossy(&output.stdout));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("not judged because the SDK facts or the build settings were not available")
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn check_WithAnSdk_SaysNothingOfUnjudgedPlaces() {
    let project = Project::new("unknown-silent");

    let output = xctest_run(&project, "developer", "text");

    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(String::from_utf8_lossy(&output.stdout).contains("tests-no-xctest"));
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn check_WithAnSdk_ReadsItAgainOnEveryRunAndSavesNothing() {
    let project = Project::new("nothing-saved");

    let first = project.run_with_sdk("developer", "cache", &[], &only(&[]));
    let second = project.run_with_sdk("developer", "cache", &[], &only(&[]));

    assert_eq!(reported(&first), ["Model.swift:2:15"]);
    assert_eq!(reported(&second), ["Model.swift:2:15"]);
    assert!(project.cached("cache").is_empty());
}

const PHONE_SOURCE: &str = "final class Phone: NSObject, Mobile {\n  func load() async { log() }\n}\n";

fn phone_project(name: &str, manifest: &str) -> Project {
    let project = Project::new(name);
    project.write("work/Package.swift", manifest);
    project.write("work/Phone.swift", PHONE_SOURCE);
    let module = "developer/Platforms/iPhoneOS.platform/Developer/SDKs/iPhoneOS.sdk/usr/lib/swift/Swift.swiftmodule";
    project.write(
        &format!("{module}/arm64e-apple-ios.swiftinterface"),
        "public protocol Mobile {\n}\nopen class NSObject {\n}\n",
    );
    project
}

fn phone_reported(output: &Output) -> bool {
    reported(output).iter().any(|place| place.starts_with("Phone.swift"))
}

#[test]
fn check_WithAPackageForIos_ReadsTheIosSdk() {
    let manifest = "// swift-tools-version:6.0\nimport PackageDescription\n\
                    let package = Package(name: \"A\", platforms: [.iOS(.v17)])\n";
    let project = phone_project("ios-package", manifest);

    let output = project.run_with_sdk("developer", "cache", &[], &only(&[]));

    assert!(phone_reported(&output), "{}", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn check_WithAPackageBelowTheRootForIos_ReadsTheIosSdkToo() {
    let project = phone_project("ios-below", "// swift-tools-version:6.0\n");
    std::fs::remove_file(project.root.join("work/Package.swift")).unwrap();
    project.write(
        "work/Kit/Package.swift",
        "// swift-tools-version:6.0\nimport PackageDescription\nlet package = Package(name: \"K\", platforms: [.iOS(.v17)])\n",
    );

    let output = project.run_with_sdk("developer", "cache", &[], &only(&[]));

    assert_eq!(reported(&output), ["Phone.swift:2:15"], "{}", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn check_WithAnXcodeProjectBelowTheRootForIos_ReadsTheIosSdkToo() {
    let project = phone_project("ios-xcode-below", "// swift-tools-version:6.0\n");
    std::fs::remove_file(project.root.join("work/Package.swift")).unwrap();
    project.write(
        "work/App/App.xcodeproj/project.pbxproj",
        "{\n\tobjects = {\n\t\tC1 = {isa = XCBuildConfiguration; buildSettings = {SDKROOT = iphoneos; }; name = Debug; };\n\
         \t\tL1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; };\n\
         \t\tT1 = {isa = PBXNativeTarget; buildConfigurationList = L1; name = App; };\n\
         \t\tP0 = {isa = PBXProject; targets = (T1, ); };\n\t};\n\trootObject = P0;\n}\n",
    );

    let output = project.run_with_sdk("developer", "cache", &[], &only(&[]));

    assert!(phone_reported(&output), "{}", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn check_WithAPackageWithoutPlatforms_ReadsOnlyTheMacosSdk() {
    let manifest = "// swift-tools-version:6.0\nimport PackageDescription\nlet package = Package(name: \"A\")\n";
    let project = phone_project("mac-package", manifest);

    let output = project.run_with_sdk("developer", "cache", &[], &only(&[]));

    assert!(!phone_reported(&output), "{}", String::from_utf8_lossy(&output.stdout));
    assert_eq!(reported(&output), ["Model.swift:2:15"]);
}

#[test]
fn check_WithAnIosPackageAndNoIosSdk_FallsBackToTheMacosSdk() {
    let manifest = "// swift-tools-version:6.0\nimport PackageDescription\n\
                    let package = Package(name: \"A\", platforms: [.tvOS(.v17)])\n";
    let project = phone_project("no-tvos", manifest);

    let output = project.run_with_sdk("developer", "cache", &[], &only(&[]));

    assert_eq!(reported(&output), ["Model.swift:2:15"]);
}

#[test]
fn check_WithAnXcodeProjectForIos_ReadsTheIosSdk() {
    let project = phone_project("ios-xcode", "// swift-tools-version:6.0\n");
    std::fs::remove_file(project.root.join("work/Package.swift")).unwrap();
    project.write(
        "work/App.xcodeproj/project.pbxproj",
        "{\n\tobjects = {\n\t\tC1 = {isa = XCBuildConfiguration; buildSettings = {SDKROOT = iphoneos; }; name = Debug; };\n\
         \t\tL1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; };\n\
         \t\tT1 = {isa = PBXNativeTarget; buildConfigurationList = L1; name = App; };\n\
         \t\tP0 = {isa = PBXProject; targets = (T1, ); };\n\t};\n\trootObject = P0;\n}\n",
    );

    let output = project.run_with_sdk("developer", "cache", &[], &only(&[]));

    assert!(phone_reported(&output), "{}", String::from_utf8_lossy(&output.stdout));
}
