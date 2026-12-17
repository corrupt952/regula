#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::process::Output;
use support::{Project, stderr};

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }

    fn stdin(&self, path: &str, text: &str) -> Output {
        self.run_with_input(&["check", "--stdin", path], text)
    }

    fn staged_only(&self, path: &str, text: &str) -> Output {
        self.git(&["init", "--quiet"]);
        self.write(path, text);
        self.git(&["add", "."]);
        std::fs::remove_file(self.root.join(path)).unwrap();
        self.run(&["hook", "git", "pre-commit"])
    }
}

const BARE_REGEX: &str = "func matches(model: String) -> Bool {\n  model.prefixMatch(of: /gpt-(?:[.-]|$)/) != nil\n}\n";

fn unreadable(output: &Output) -> Vec<String> {
    let mut paths: Vec<String> = stderr(output)
        .lines()
        .filter(|line| line.contains("parse error"))
        .filter_map(|line| line.strip_prefix("regula: ")?.split(':').next().map(str::to_string))
        .collect();
    paths.sort();
    paths
}

fn nested(name: &str, config: &str) -> Project {
    let project = Project::new(name);
    project.write("regula.toml", config);
    project.write(
        "Package.swift",
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\")\n",
    );
    project.write("Sources/App/B.swift", BARE_REGEX);
    project.write(
        "Kit/Package.swift",
        "// swift-tools-version:6.0\nimport PackageDescription\nlet package = Package(name: \"Kit\")\n",
    );
    project.write("Kit/Sources/Kit/A.swift", BARE_REGEX);
    project
}

#[test]
fn check_WithANestedSwift6Package_ReadsItsFilesInSwift6AndTheRestInTheRootMode() {
    let project = nested("nested", "");

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Sources/App/B.swift"]);
}

#[test]
fn check_WithASwiftVersionSetting_ReadsEveryFileInThatMode() {
    let project = nested("setting", "swift_version = 5\n");

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Kit/Sources/Kit/A.swift", "Sources/App/B.swift"]);
}

#[test]
fn check_WithANestedPackageNamedOnTheCommandLine_ReadsItInItsOwnMode() {
    let project = nested("named", "");

    assert!(unreadable(&project.run(&["check", "Kit/Sources/Kit/A.swift"])).is_empty());
}

fn swift5_package(name: &str, settings: &str) -> Project {
    let project = Project::new(name);
    project.write(
        "Package.swift",
        &format!(
            "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.target(name: \"App\", swiftSettings: [{settings}])])\n"
        ),
    );
    project.write("Sources/App/B.swift", BARE_REGEX);
    project
}

#[test]
fn check_WithASwift5PackageThatEnablesTheUpcomingFeature_ReadsTheBareRegex() {
    let project = swift5_package("upcoming", ".enableUpcomingFeature(\"BareSlashRegexLiterals\")");

    assert!(unreadable(&project.run(&["check"])).is_empty());
}

#[test]
fn check_WithASwift5PackageThatPassesTheFlag_ReadsTheBareRegex() {
    let project = swift5_package("flag", ".unsafeFlags([\"-enable-bare-slash-regex\"])");

    assert!(unreadable(&project.run(&["check"])).is_empty());
}

#[test]
fn check_WithASwift5PackageThatEnablesAnotherFeature_ReportsTheBareRegex() {
    let project = swift5_package("other", ".enableUpcomingFeature(\"ExistentialAny\")");

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Sources/App/B.swift"]);
}

fn xcode(name: &str, settings: &str) -> Project {
    let project = Project::new(name);
    project.write(
        "App.xcodeproj/project.pbxproj",
        &format!(
            "// !$*UTF8*$!\n{{\n\tobjects = {{\n\t\tC1 = {{isa = XCBuildConfiguration; buildSettings = {{{settings}}}; name = Debug; }};\n\t\tL1 = {{isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; }};\n\t\tT1 = {{isa = PBXNativeTarget; buildConfigurationList = L1; name = App; }};\n\t\tP1 = {{isa = PBXProject; targets = (T1, ); }};\n\t}};\n\trootObject = P1;\n}}\n"
        ),
    );
    project.write("App/B.swift", BARE_REGEX);
    project
}

#[test]
fn check_WithAnXcodeProjectInSwift5_ReadsTheBareRegexXcodeEnablesByDefault() {
    let project = xcode("xcode-default", "SWIFT_VERSION = 5.0;");

    assert!(unreadable(&project.run(&["check"])).is_empty());
}

#[test]
fn check_WithAnXcodeProjectThatSwitchesTheRegexOff_ReportsTheBareRegex() {
    let project = xcode("xcode-off", "SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO;");

    assert_eq!(unreadable(&project.run(&["check"])), vec!["App/B.swift"]);
}

const TWO_TARGETS: &str = "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", targets: [.target(name: \"Regex\", swiftSettings: [.enableUpcomingFeature(\"BareSlashRegexLiterals\")]), .target(name: \"Plain\"), .target(name: \"Six\", swiftSettings: [.swiftLanguageMode(.v6)])])\n";

fn two_targets(project: &Project, base: &str) {
    project.write(&format!("{base}Package.swift"), TWO_TARGETS);
    for target in ["Regex", "Plain", "Six"] {
        project.write(&format!("{base}Sources/{target}/B.swift"), BARE_REGEX);
    }
}

#[test]
fn check_WithTargetsThatDifferInTheRegex_ReadsEachFileInItsTargetsMode() {
    let project = Project::new("targets");
    two_targets(&project, "");

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Sources/Plain/B.swift"]);
}

#[test]
fn check_WithANestedPackageWhoseTargetsDifferInTheRegex_ReadsEachFileInItsTargetsMode() {
    let project = Project::new("nested-targets");
    project.write(
        "Package.swift",
        "// swift-tools-version:6.0\nimport PackageDescription\nlet package = Package(name: \"Root\")\n",
    );
    two_targets(&project, "Kit/");

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Kit/Sources/Plain/B.swift"]);
}

#[test]
fn check_WithXcodeTargetsThatDifferInTheRegex_ReadsEachFileInItsTargetsMode() {
    let project = Project::new("xcode-targets");
    project.write(
        "App.xcodeproj/project.pbxproj",
        "// !$*UTF8*$!\n{\n\tobjects = {\n\t\tC1 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 5.0; }; name = Debug; };\n\t\tL1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; };\n\t\tC2 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO; }; name = Debug; };\n\t\tL2 = {isa = XCConfigurationList; buildConfigurations = (C2, ); defaultConfigurationName = Debug; };\n\t\tG1 = {isa = PBXFileSystemSynchronizedRootGroup; path = On; sourceTree = \"<group>\"; };\n\t\tG2 = {isa = PBXFileSystemSynchronizedRootGroup; path = Off; sourceTree = \"<group>\"; };\n\t\tT1 = {isa = PBXNativeTarget; buildConfigurationList = L1; fileSystemSynchronizedGroups = (G1, ); name = On; };\n\t\tT2 = {isa = PBXNativeTarget; buildConfigurationList = L2; fileSystemSynchronizedGroups = (G2, ); name = Off; };\n\t\tP1 = {isa = PBXProject; targets = (T1, T2, ); };\n\t};\n\trootObject = P1;\n}\n",
    );
    project.write("On/B.swift", BARE_REGEX);
    project.write("Off/B.swift", BARE_REGEX);

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Off/B.swift"]);
}

fn shared_folder(name: &str) -> Project {
    let project = Project::new(name);
    project.write(
        "App.xcodeproj/project.pbxproj",
        "// !$*UTF8*$!\n{\n\tobjects = {\n\t\tC1 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 5.0; }; name = Debug; };\n\t\tL1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; };\n\t\tC2 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 5.0; SWIFT_ENABLE_BARE_SLASH_REGEX = NO; }; name = Debug; };\n\t\tL2 = {isa = XCConfigurationList; buildConfigurations = (C2, ); defaultConfigurationName = Debug; };\n\t\tG1 = {isa = PBXFileSystemSynchronizedRootGroup; path = Shared; sourceTree = \"<group>\"; };\n\t\tT1 = {isa = PBXNativeTarget; buildConfigurationList = L1; fileSystemSynchronizedGroups = (G1, ); name = On; };\n\t\tT2 = {isa = PBXNativeTarget; buildConfigurationList = L2; fileSystemSynchronizedGroups = (G1, ); name = Off; };\n\t\tP1 = {isa = PBXProject; targets = (T1, T2, ); };\n\t};\n\trootObject = P1;\n}\n",
    );
    project
}

#[test]
fn check_WithAFileInTargetsThatDifferInTheRegex_ReportsTheModeItCannotBeReadIn() {
    let project = shared_folder("shared-regex");
    project.write("Shared/B.swift", BARE_REGEX);

    let output = project.run(&["check"]);

    assert_eq!(unreadable(&output), vec!["Shared/B.swift"]);
    let stderr = stderr(&output);
    assert!(stderr.contains("parse errors in the Swift 5 mode"), "{stderr}");
    assert!(!stderr.contains("parse errors in the Swift 5 mode with bare slash regex literals"), "{stderr}");
}

#[test]
fn check_WithAFileInTargetsThatDifferInTheRegex_ReadsCodeEveryModeAccepts() {
    let project = shared_folder("shared-plain");
    project.write("Shared/B.swift", "func f() -> Int {\n  1\n}\n");

    assert!(unreadable(&project.run(&["check"])).is_empty());
}

fn reads_in(output: &Output, mode: &str) -> bool {
    stderr(output).contains(&format!("parse errors in the {mode}"))
}

#[test]
fn checkStdin_WithAPathInTargetsThatDifferInTheRegex_ReportsTheModeItCannotBeReadIn() {
    let project = shared_folder("stdin-shared");

    let output = project.stdin("Shared/New.swift", BARE_REGEX);

    assert!(reads_in(&output, "Swift 5 mode"), "{}", stderr(&output));
    assert!(!reads_in(&output, "Swift 5 mode with bare slash regex literals"));
}

#[test]
fn checkStdin_WithAPathNotOnDisk_ReadsItInItsTargetsMode() {
    let project = Project::new("stdin-targets");
    project.write("Package.swift", TWO_TARGETS);

    let regex = project.stdin("Sources/Regex/New.swift", BARE_REGEX);
    let plain = project.stdin("Sources/Plain/New.swift", BARE_REGEX);

    assert!(unreadable(&regex).is_empty(), "{}", stderr(&regex));
    assert_eq!(unreadable(&plain), vec!["Sources/Plain/New.swift"]);
}

#[test]
fn hook_WithAStagedFileInTargetsThatDifferInTheRegex_ReportsTheModeItCannotBeReadIn() {
    let project = shared_folder("hook-shared");

    let output = project.staged_only("Shared/B.swift", BARE_REGEX);

    assert!(reads_in(&output, "Swift 5 mode"), "{}", stderr(&output));
    assert!(!reads_in(&output, "Swift 5 mode with bare slash regex literals"));
}

#[test]
fn hook_WithAStagedFileNotOnDisk_ReadsItInItsTargetsMode() {
    let regex = Project::new("hook-regex");
    regex.write("Package.swift", TWO_TARGETS);
    let plain = Project::new("hook-plain");
    plain.write("Package.swift", TWO_TARGETS);

    let regex = regex.staged_only("Sources/Regex/B.swift", BARE_REGEX);
    let plain = plain.staged_only("Sources/Plain/B.swift", BARE_REGEX);

    assert!(unreadable(&regex).is_empty(), "{}", stderr(&regex));
    assert_eq!(unreadable(&plain), vec!["Sources/Plain/B.swift"]);
}

#[test]
fn hook_WithStagedFilesInPackagesTheWalkSkips_ReadsEachInItsTargetsMode() {
    let project = Project::new("hook-skipped");
    project.git(&["init", "--quiet"]);
    project.write(".gitignore", "Ign/\n");
    project.write("Ign/Kit/Package.swift", TWO_TARGETS);
    project.write(
        "Ign/Old/Package.swift",
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"Old\")\n",
    );
    let files = [
        "Ign/Kit/Sources/Regex/A.swift",
        "Ign/Kit/Sources/Plain/B.swift",
        "Ign/Old/Sources/Old/C.swift",
        "Ign/Kit/Sources/Regex/D.swift",
        "Ign/Kit/Sources/Plain/E.swift",
    ];
    for file in files {
        project.write(file, BARE_REGEX);
    }
    project.git(&["add", "-f", "Ign"]);
    for file in files {
        std::fs::remove_file(project.root.join(file)).unwrap();
    }

    let output = project.run(&["hook", "git", "pre-commit"]);

    assert_eq!(
        unreadable(&output),
        vec!["Ign/Kit/Sources/Plain/B.swift", "Ign/Kit/Sources/Plain/E.swift", "Ign/Old/Sources/Old/C.swift"],
        "{}",
        stderr(&output)
    );
}

#[test]
fn checkStdin_WithANestedPackageTheWalkSkips_ReadsItsTargetsMode() {
    let project = Project::new("stdin-ignored");
    project.git(&["init", "--quiet"]);
    project.write(".gitignore", "Kit/\n");
    project.write("Kit/Package.swift", TWO_TARGETS);

    let regex = project.stdin("Kit/Sources/Regex/New.swift", BARE_REGEX);
    let plain = project.stdin("Kit/Sources/Plain/New.swift", BARE_REGEX);

    assert!(unreadable(&regex).is_empty(), "{}", stderr(&regex));
    assert_eq!(unreadable(&plain), vec!["Kit/Sources/Plain/New.swift"]);
}

#[test]
fn checkStdin_WithANestedPackageTheWalkReads_ReadsItsTargetsMode() {
    let project = Project::new("stdin-nested");
    project.write("Kit/Package.swift", TWO_TARGETS);
    project.write("Kit/Sources/Regex/A.swift", BARE_REGEX);

    let regex = project.stdin("Kit/Sources/Regex/New.swift", BARE_REGEX);
    let plain = project.stdin("Kit/Sources/Plain/New.swift", BARE_REGEX);

    assert!(unreadable(&regex).is_empty(), "{}", stderr(&regex));
    assert_eq!(unreadable(&plain), vec!["Kit/Sources/Plain/New.swift"]);
}

fn manifest(tools: &str) -> String {
    format!("// swift-tools-version:{tools}\nimport PackageDescription\nlet package = Package(name: \"App\")\n")
}

fn versioned(name: &str, base: &str, versions: &[(&str, &str)]) -> Project {
    let project = Project::new(name);
    for (file, tools) in versions {
        project.write(&format!("{base}{file}"), &manifest(tools));
    }
    project.write(&format!("{base}Sources/T/A.swift"), BARE_REGEX);
    project
}

#[test]
fn check_WithVersionManifestsThatAllGiveSwift6_ReadsTheFilesInSwift6() {
    let project = versioned("versions-same", "", &[("Package.swift", "6.0"), ("Package@swift-6.2.swift", "6.2")]);

    assert!(unreadable(&project.run(&["check"])).is_empty());
}

#[test]
fn check_WithVersionManifestsThatGiveDifferentModes_ReadsTheFilesInEveryMode() {
    let project = versioned("versions-differ", "", &[("Package.swift", "5.9"), ("Package@swift-6.0.swift", "6.0")]);

    let output = project.run(&["check"]);

    assert_eq!(unreadable(&output), vec!["Sources/T/A.swift"]);
    assert!(reads_in(&output, "Swift 5 mode"), "{}", stderr(&output));
    assert!(!reads_in(&output, "Swift 6 mode"));
}

#[test]
fn check_WithVersionManifestsThatGiveDifferentModes_ReadsCodeEveryModeAccepts() {
    let project = versioned("versions-plain", "", &[("Package.swift", "5.9"), ("Package@swift-6.0.swift", "6.0")]);
    project.write("Sources/T/A.swift", "func f() -> Int {\n  1\n}\n");

    assert!(unreadable(&project.run(&["check"])).is_empty());
}

#[test]
fn check_WithAVersionManifestThatGivesSwift5BesideSwift6_ReadsTheFilesInEveryMode() {
    let project = versioned("versions-older", "", &[("Package.swift", "6.0"), ("Package@swift-5.9.swift", "5.9")]);

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Sources/T/A.swift"]);
}

#[test]
fn check_WithANestedPackageWhoseVersionManifestsDiffer_ReadsItsFilesInEveryMode() {
    let project = versioned("versions-nested", "Kit/", &[("Package.swift", "6.0"), ("Package@swift-5.9.swift", "5.9")]);
    project.write("Package.swift", &manifest("6.0"));
    project.write("Sources/App/B.swift", BARE_REGEX);

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Kit/Sources/T/A.swift"]);
}

#[test]
fn check_WithANestedPackageWhoseVersionManifestsAgree_ReadsItsFilesInTheirMode() {
    let project =
        versioned("versions-nested-same", "Kit/", &[("Package.swift", "6.0"), ("Package@swift-6.1.swift", "6.1")]);
    project.write("Package.swift", &manifest("5.9"));
    project.write("Sources/App/B.swift", BARE_REGEX);

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Sources/App/B.swift"]);
}

#[test]
fn check_WithAVersionManifestAloneInADirectory_DoesNotTreatItAsAPackage() {
    let project = versioned("versions-lone", "Kit/", &[("Package@swift-6.0.swift", "6.0")]);
    project.write("Package.swift", &manifest("5.9"));

    assert_eq!(unreadable(&project.run(&["check"])), vec!["Kit/Sources/T/A.swift"]);
}

#[test]
fn checkStdin_WithVersionManifestsThatGiveDifferentModes_ReadsTheFileInEveryMode() {
    let project = versioned("versions-stdin", "", &[("Package.swift", "5.9"), ("Package@swift-6.0.swift", "6.0")]);

    let output = project.stdin("Sources/T/New.swift", BARE_REGEX);

    assert_eq!(unreadable(&output), vec!["Sources/T/New.swift"]);
}

#[test]
fn checkStdin_WithANestedPackageWhoseVersionManifestsDiffer_ReadsTheFileInEveryMode() {
    let project =
        versioned("versions-stdin-nested", "Kit/", &[("Package.swift", "6.0"), ("Package@swift-5.9.swift", "5.9")]);
    project.write("Package.swift", &manifest("6.0"));
    project.git(&["init", "--quiet"]);
    project.write(".gitignore", "Kit/\n");

    let output = project.stdin("Kit/Sources/T/New.swift", BARE_REGEX);

    assert_eq!(unreadable(&output), vec!["Kit/Sources/T/New.swift"]);
}
