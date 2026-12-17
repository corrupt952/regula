#![cfg(debug_assertions)]
#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, finish, stderr};

impl Project {
    fn new(name: &str) -> Self {
        let project = Self::temporary(name);
        project.write("work/regula.toml", "");
        for number in 1..=8 {
            let text = format!("import Foundation\nstruct S{number} {{\n  var value = {number}\n}}\n");
            project.write(&format!("work/Sources/F{number}.swift"), &text);
        }
        project
    }

    fn with_sdk(name: &str) -> Self {
        let project = Self::new(name);
        let write = |path: &str, text: &str| project.write(path, text);
        write(
            "work/Package.swift",
            "// swift-tools-version: 6.0\nimport PackageDescription\nlet package = Package(name: \"P\", platforms: [.macOS(.v13), .iOS(.v16)], targets: [.target(name: \"P\", path: \"Sources\")])\n",
        );
        write(
            "work/Sources/Model.swift",
            "import Foundation\nfinal class Model: NSObject {\n  func load() async { log() }\n}\n",
        );
        for (platform, sdk, triples) in [
            ("MacOSX", "MacOSX", ["arm64e-apple-macos", "arm64-apple-macos", "x86_64-apple-macos"]),
            ("iPhoneOS", "iPhoneOS", ["arm64e-apple-ios", "arm64-apple-ios", "arm64-apple-ios"]),
        ] {
            let base = format!("developer/Platforms/{platform}.platform/Developer/SDKs/{sdk}.sdk");
            for module in ["Swift", "Foundation"] {
                for triple in triples {
                    write(
                        &format!("{base}/usr/lib/swift/{module}.swiftmodule/{triple}.swiftinterface"),
                        "// swift-interface-format-version: 1.0\npublic protocol Equatable {\n}\nopen class NSObject {\n}\n",
                    );
                }
            }
            write(
                &format!("{base}/System/Library/Frameworks/Foundation.framework/Headers/Foundation.h"),
                "@interface NSThing : NSObject\n- (void)draw;\n@end\n",
            );
        }
        project
    }

    fn with_dependency(name: &str) -> Self {
        let project = Self::new(name);
        let write = |path: &str, text: &str| project.write(path, text);
        write(
            "work/Package.swift",
            "// swift-tools-version: 6.0\nimport PackageDescription\nlet package = Package(name: \"P\", dependencies: [.package(path: \"../Dep\")], targets: [.target(name: \"P\", dependencies: [\"Dep\"], path: \"Sources\")])\n",
        );
        write(
            "Dep/Package.swift",
            "// swift-tools-version: 6.0\nimport PackageDescription\nlet package = Package(name: \"Dep\", products: [.library(name: \"Dep\", targets: [\"Dep\"])], targets: [.target(name: \"Dep\")])\n",
        );
        for number in 1..=6 {
            write(
                &format!("Dep/Sources/Dep/D{number}.swift"),
                &format!("public struct D{number} {{\n  public init() {{}}\n}}\n"),
            );
        }
        project
    }

    fn probe(&self, probe: &str, jobs: &str) -> (Option<i32>, String) {
        self.probe_with(probe, jobs, &["--only", "async-without-await"])
    }

    fn probe_with(&self, probe: &str, jobs: &str, selection: &[&str]) -> (Option<i32>, String) {
        let arguments = [&["check", "--jobs", jobs], selection].concat();
        let mut command = self.regula();
        command
            .args(&arguments)
            .env("DEVELOPER_DIR", self.root.join("developer"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("REGULA_PANIC_AT", probe)
            .current_dir(self.root.join("work"));
        let output = finish(&mut command, &arguments, None);
        (output.status.code(), stderr(&output))
    }
}

macro_rules! sdk_stops {
    ($name:ident, $stage:literal) => {
        #[test]
        fn $name() {
            let project = Project::with_sdk(stringify!($name));

            let (code, stderr) = project.probe(concat!($stage, ":"), "4");

            assert_eq!(code, Some(3), "a panic in the {} thread must end the run with exit 3: {stderr}", $stage);
            assert!(stderr.contains(concat!("probe panic at ", $stage)), "{stderr}");
        }
    };
}

sdk_stops!(sdkModules_PanicInAThread_EndsWithFailure, "sdk-modules");
sdk_stops!(sdkNames_PanicInAThread_EndsWithFailure, "sdk-names");
sdk_stops!(sdkSwift_PanicInAThread_EndsWithFailure, "sdk-swift");
sdk_stops!(sdkTargets_PanicInAThread_EndsWithFailure, "sdk-targets");
sdk_stops!(sdkList_PanicInAThread_EndsWithFailure, "sdk-list");
sdk_stops!(sdkHeaders_PanicInAThread_EndsWithFailure, "sdk-headers");
sdk_stops!(sdkTable_PanicInAThread_EndsWithFailure, "sdk-table");

#[test]
fn deps_PanicInADependencyReader_EndsWithFailure() {
    let project = Project::with_dependency("deps");

    let (code, stderr) = project.probe_with("deps:", "4", &[]);

    assert_eq!(code, Some(3), "a panic reading a dependency must end the run with exit 3: {stderr}");
    assert!(stderr.contains("probe panic at deps"), "{stderr}");
}

macro_rules! stops {
    ($name:ident, $stage:literal, $suffix:literal, $jobs:literal, $text:literal) => {
        #[test]
        fn $name() {
            let project = Project::new(stringify!($name));

            let (code, stderr) = project.probe(concat!($stage, ":", $suffix), $jobs);

            assert_eq!(code, Some(3), "a panic in the {} stage must end the run with exit 3: {stderr}", $stage);
            assert!(stderr.contains($text), "{stderr}");
        }
    };
}

stops!(
    walk_PanicInParallelRun_EndsWithFailure,
    "walk",
    "Sources/F3.swift",
    "4",
    "probe panic at walk for Sources/F3.swift"
);
stops!(
    walk_PanicInSingleRun_EndsWithFailure,
    "walk",
    "Sources/F3.swift",
    "1",
    "probe panic at walk for Sources/F3.swift"
);
stops!(load_PanicInParallelRun_NamesTheFile, "load", "Sources/F3.swift", "4", "Sources/F3.swift: panicked while");
stops!(load_PanicInSingleRun_NamesTheFile, "load", "Sources/F3.swift", "1", "Sources/F3.swift: panicked while");
stops!(early_PanicInParallelRun_NamesTheFile, "early", "Sources/F3.swift", "4", "Sources/F3.swift: panicked while");
stops!(early_PanicInSingleRun_NamesTheFile, "early", "Sources/F3.swift", "1", "Sources/F3.swift: panicked while");
stops!(work_PanicInParallelRun_NamesTheFile, "work", "Sources/F3.swift", "4", "Sources/F3.swift: panicked while");
stops!(work_PanicInSingleRun_NamesTheFile, "work", "Sources/F3.swift", "1", "Sources/F3.swift: panicked while");
stops!(index_PanicInParallelRun_EndsWithFailure, "index", "", "4", "panicked while building the index");
stops!(index_PanicInSingleRun_EndsWithFailure, "index", "", "1", "panicked while building the index");
