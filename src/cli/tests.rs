#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

use super::*;

const PACKAGE: &str = "// swift-tools-version:6.0\nlet p = Package(name: \"A\", targets: [.target(name: \"Core\")])\n";

const SYNCHRONIZED: &str = "{ objects = {\n\
    R1 = {isa = PBXFileSystemSynchronizedRootGroup; path = App; sourceTree = \"<group>\"; };\n\
    G0 = {isa = PBXGroup; children = (R1, ); sourceTree = \"<group>\"; };\n\
    T1 = {isa = PBXNativeTarget; fileSystemSynchronizedGroups = (R1, ); name = App; };\n\
    P0 = {isa = PBXProject; mainGroup = G0; targets = (T1, ); };\n\
    }; rootObject = P0; }";

const NO_SDK: Option<Arc<crate::sdk::Facts>> = None;

struct Directory(PathBuf);

impl Directory {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let path = std::env::temp_dir().join(format!("regula-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        for (file, text) in files {
            let file = path.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn runIndex_WithTheRootPackageAmongTheEntries_TakesItFromTheSeedNotFromTheWalk() {
    let directory = Directory::new("seeded-entry", &[("Package.swift", PACKAGE)]);
    let config = Config::load(None, &directory.0).unwrap();
    std::fs::remove_file(directory.0.join("Package.swift")).unwrap();
    let manifest = SourceFile::parse("Package.swift", PACKAGE.to_string());
    let entries =
        vec![("Package.swift", Declared::scan(&manifest, false)), ("Sources/Core/A.swift", Declared::default())];

    let (_, assigned) = run_index(&config.seed, true, Projects::default(), entries, NO_SDK, |_| Vec::new(), |_| true);

    assert_ne!(assigned[1], 0);
    assert!(config.seed.take_package().is_none());
}

#[test]
fn runIndex_WithTheRootPackageStaged_PrefersTheStagedText() {
    let directory = Directory::new("staged-package", &[("Package.swift", "// swift-tools-version:6.0\n")]);
    let config = Config::load(None, &directory.0).unwrap();
    let manifest = SourceFile::parse("Package.swift", PACKAGE.to_string());
    let entries = vec![("Package.swift", Declared::of(&manifest)), ("Sources/Core/A.swift", Declared::default())];

    let (_, assigned) = run_index(&config.seed, false, Projects::default(), entries, NO_SDK, |_| Vec::new(), |_| true);

    assert_ne!(assigned[1], 0);
}

#[test]
fn runIndex_WithARootXcodeProjectSeededAndRemoved_StillPlacesTheFileInItsTarget() {
    let directory = Directory::new("seeded-xcode", &[("X.xcodeproj/project.pbxproj", SYNCHRONIZED)]);
    let config = Config::load(None, &directory.0).unwrap();
    std::fs::remove_dir_all(directory.0.join("X.xcodeproj")).unwrap();
    let projects = Projects {
        manifests: vec![engine::Manifest {
            path: directory.0.join("X.xcodeproj/project.pbxproj"),
            directory: String::new(),
            text: None,
        }],
        headers: Vec::new(),
        packages: Vec::new(),
    };
    let entries = vec![("App/A.swift", Declared::default())];

    let (_, assigned) = run_index(&config.seed, false, projects, entries, NO_SDK, |_| Vec::new(), |_| true);

    assert_ne!(assigned[0], 0);
}

fn parses_of_the_manifest_in_a_check(name: &str, manifest: &str, jobs: &str) -> usize {
    let directory =
        Directory::new(name, &[("regula.toml", ""), ("Package.swift", manifest), ("A.swift", "let a = 1\n")]);
    let config = directory.0.join("regula.toml").to_string_lossy().into_owned();
    let arguments: Vec<String> =
        ["check", "--config", &config, "--jobs", jobs].iter().map(ToString::to_string).collect();

    run(&arguments);

    crate::syntax::parses_of(manifest)
}

#[test]
fn check_WithAManifestParsedInTheRunsMode_ParsesTheRootPackageOnce() {
    let manifest = "// swift-tools-version:5.9\n// reused-in-swift5-one-job\nlet p = Package(name: \"A\")\n";

    assert_eq!(parses_of_the_manifest_in_a_check("reuse-swift5-one", manifest, "1"), 1);
}

#[test]
fn check_WithAManifestParsedInTheRunsModeAndManyJobs_ParsesTheRootPackageOnce() {
    let manifest = "// swift-tools-version:5.9\n// reused-in-swift5-many-jobs\nlet p = Package(name: \"A\")\n";

    assert_eq!(parses_of_the_manifest_in_a_check("reuse-swift5-many", manifest, "4"), 1);
}

#[test]
fn check_WithAManifestWithNoToolsVersion_ParsesTheRootPackageOnce() {
    let manifest = "// reused-in-unknown-mode\nlet p = Package(name: \"A\")\n";

    assert_eq!(parses_of_the_manifest_in_a_check("reuse-unknown", manifest, "1"), 1);
}

#[test]
fn check_WithAToolsVersion6Manifest_ParsesTheRootPackageOnce() {
    let manifest = "// swift-tools-version:6.0\n// reused-in-swift6\nlet p = Package(name: \"A\")\n";

    assert_eq!(parses_of_the_manifest_in_a_check("reuse-swift6", manifest, "1"), 1);
}

#[test]
fn check_WithAManifestWhoseModeComesFromItsLanguageModesNotItsToolsVersion_ParsesTheRootPackageAgain() {
    let manifest = "// parsed-again-in-swift6\nlet p = Package(name: \"A\", swiftLanguageModes: [.v6])\n";

    assert_eq!(parses_of_the_manifest_in_a_check("reparse-swift6", manifest, "1"), 2);
}
