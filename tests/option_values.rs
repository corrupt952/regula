#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::process::Output;
use support::{Project, stderr};

impl Project {
    fn new(name: &str) -> Self {
        Self::temporary(name)
    }

    fn check(&self) -> Output {
        self.run(&["check"])
    }
}

fn checked(name: &str, files: &[(&str, &str)]) -> Output {
    let project = Project::new(name);
    project.write("A.swift", "func f() {\n    let a = 1\n}\n");
    for (path, text) in files {
        project.write(path, text);
    }
    project.check()
}

macro_rules! refused_values {
    ($($test:ident: $files:expr => $expected:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let output = checked(stringify!($test), $files);

                assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
                assert!(stderr(&output).contains($expected), "{}", stderr(&output));
            }
        )*
    };
}

macro_rules! accepted_values {
    ($($test:ident: $config:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let output = checked(stringify!($test), &[("regula.toml", $config)]);

                assert_ne!(output.status.code(), Some(2), "{}", stderr(&output));
                assert_eq!(stderr(&output), "");
            }
        )*
    };
}

const MAX: &str = "norms.function-body-length: max = ";
const TAKES_A_NUMBER: &str = " is not supported; max takes a whole number, 0 or more";

refused_values! {
    check_WithAStringForAnInteger_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.function-body-length]\nmax = \"x\"\n")] => format!("{MAX}\"x\"{TAKES_A_NUMBER}").as_str(),
    check_WithABooleanForAnInteger_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.function-body-length]\nmax = true\n")] => format!("{MAX}true{TAKES_A_NUMBER}").as_str(),
    check_WithANegativeInteger_ExitsTwoAndNamesTheRange: &[("regula.toml", "[norms.function-body-length]\nmax = -3\n")] => format!("{MAX}-3{TAKES_A_NUMBER}").as_str(),
    check_WithAListForAnInteger_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.function-body-length]\nmax = [1]\n")] => format!("{MAX}[1]{TAKES_A_NUMBER}").as_str(),
    check_WithAFractionForAnInteger_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.function-body-length]\nmax = 3.5\n")] => format!("{MAX}3.5{TAKES_A_NUMBER}").as_str(),
    check_WithAStringForABoolean_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.function-body-length]\ncount_comments = \"yes\"\n")] => "norms.function-body-length: count_comments = \"yes\" is not supported; count_comments takes true or false",
    check_WithANumberForAString_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.protocol-suffix]\nsuffix = 1\n")] => "norms.protocol-suffix: suffix = 1 is not supported; suffix takes a string",
    check_WithAStringForAList_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.no-print]\ncalls = \"print\"\n")] => "norms.no-print: calls = \"print\" is not supported; calls takes a list of strings",
    check_WithANumberInAList_ExitsTwoAndNamesTheType: &[("regula.toml", "[norms.no-print]\ncalls = [\"print\", 1]\n")] => "norms.no-print: calls = [\"print\", 1] is not supported; calls takes a list of strings",
    check_WithAnUnsupportedStyle_ExitsTwoAndNamesTheStyles: &[("regula.toml", "[norms.member-order]\nenforced_style = \"alphabet\"\n")] => "norms.member-order: enforced_style = \"alphabet\" is not supported; supported_styles are kinds, sections, visibility",
    check_WithANumberForAStyle_ExitsTwoAndNamesTheStyles: &[("regula.toml", "[norms.member-order]\nenforced_style = 1\n")] => "norms.member-order: enforced_style = 1 is not supported; supported_styles are kinds, sections, visibility",
    check_WithAPatternThatDoesNotCompile_ExitsTwoAndNamesIt: &[("regula.toml", "[norms.localization-key-shape]\npattern = \"(\"\n")] => "norms.localization-key-shape: invalid pattern \"(\"",
    check_WithAWrongValueInAnOverride_ExitsTwoAndNamesTheOverride: &[("regula.toml", "[[overrides]]\nfiles = [\"A.swift\"]\n[overrides.norms.function-body-length]\nmax = \"x\"\n")] => format!("overrides[0].norms.function-body-length: max = \"x\"{TAKES_A_NUMBER}").as_str(),
    check_WithAWrongValueInAnInheritedFile_ExitsTwo: &[("base.toml", "[norms.function-body-length]\nmax = \"x\"\n"), ("regula.toml", "inherit = [\"base.toml\"]\n")] => format!("{MAX}\"x\"{TAKES_A_NUMBER}").as_str(),
    check_WithTwoWrongValues_NamesBoth: &[("regula.toml", "[norms.function-body-length]\nmax = \"x\"\ncount_comments = 1\n")] => format!("{MAX}\"x\"{TAKES_A_NUMBER}; count_comments = 1 is not supported; count_comments takes true or false").as_str(),
}

accepted_values! {
    check_WithZeroForAnInteger_Accepts: "[norms.function-body-length]\nmax = 0\n",
    check_WithALargeInteger_Accepts: "[norms.function-body-length]\nmax = 9223372036854775807\n",
    check_WithAnEmptyList_Accepts: "[norms.no-print]\ncalls = []\n",
    check_WithASupportedStyle_Accepts: "[norms.member-order]\nenforced_style = \"visibility\"\n",
    check_WithAnOptionOfAnOffNorm_Accepts: "[norms.function-body-length]\nenabled = false\nmax = 5\n",
}
