#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, running_as_root, stderr, stdout};

impl Project {
    fn new(name: &str, config: &str) -> Self {
        let project = Self::temporary(name);
        project.write("regula.toml", config);
        project
    }
}

const XCTEST: &str = "[norms.tests-no-xctest]\nenabled = true\nseverity = \"error\"\n";
const LUA_WITHOUT_URL: &str = "regula.norm { id = \"plain\", severity = \"error\", check = function(file) file:report { start = 0, finish = 0, message = \"seen\" } end, examples = { invalid = { \"let a = 1\\n\" } } }\n";
const LUA_WITH_URL: &str = "regula.norm { id = \"linked\", severity = \"error\", url = \"https://example.com/rules/linked\", check = function(file) file:report { start = 0, finish = 0, message = \"seen\" } end, examples = { invalid = { \"let a = 1\\n\" } } }\n";
const BASE: &str = "https://corrupt952.github.io/regula/";

fn section<'a>(page: &'a str, id: &str) -> &'a str {
    let start = page.find(&format!("<section id=\"norm-{id}\">")).unwrap_or_else(|| panic!("no section for {id}"));
    let rest = &page[start..];
    &rest[..rest.find("</section>").unwrap()]
}

#[test]
fn docs_WithAnOutDirectory_WritesOneSectionForEveryBuiltInNorm() {
    let project = Project::new("sections", "");

    let output = project.run(&["docs", "--out", "site"]);
    let listing = project.run(&["norms"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).trim_end().ends_with("site/index.html"), "{}", stdout(&output));
    let page = project.read("site/index.html");
    let ids: Vec<String> = stdout(&listing)
        .lines()
        .skip(1)
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| word.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        .map(str::to_string)
        .collect();
    assert!(ids.len() > 90, "{}", ids.len());
    for id in &ids {
        assert_eq!(page.matches(&format!("<section id=\"norm-{id}\">")).count(), 1, "{id}");
        assert!(page.contains(&format!("<a href=\"#norm-{id}\">{id}</a>")), "{id}");
    }
    assert_eq!(page.matches("<section id=\"norm-").count(), ids.len());
}

#[test]
fn docs_WithABuiltInNorm_ListsItsFactsOptionsAndExamples() {
    let project = Project::new("facts", "");

    project.run(&["docs", "--out", "site"]);

    let page = project.read("site/index.html");
    let order = section(&page, "member-order");
    for needle in [
        "<li>Written: built-in/skill</li>",
        "<li>On by default: no</li>",
        "<li>Pending: no</li>",
        "<li>Severity: warning</li>",
        "<li>Fix: unsafe (regula fix --unsafe)</li>",
        "<code>https://corrupt952.github.io/regula/#norm-member-order</code>",
        "<code>enforced_style = &quot;kinds&quot;</code>",
        "<em>Good</em>",
        "<em>Bad</em>",
        "<em>Good with enforced_style = &quot;sections&quot;</em>",
    ] {
        assert!(order.contains(needle), "{needle}");
    }
    let xctest = section(&page, "no-print");
    assert!(xctest.contains("<li>Severity: warning</li>"), "{xctest}");
    let invisible = section(&page, "invisible-character");
    assert!(invisible.contains("<li>Severity: error</li>"), "{invisible}");
    assert!(xctest.contains("<li>Fix: none</li>"), "{xctest}");
    assert!(section(&page, "fileprivate-at-file-scope").contains("<em>Fixed</em>"));
    let file_length = section(&page, "file-length");
    assert!(file_length.contains(" lines left out\n"), "{file_length}");
    assert!(file_length.len() < 20_000, "{}", file_length.len());
}

#[test]
fn docs_WithTheOtherChapters_CarriesCommandsSettingsTheLuaApiAndOutputFormats() {
    let project = Project::new("chapters", "");

    project.run(&["docs", "--out", "site"]);

    let page = project.read("site/index.html");
    for needle in [
        "<section id=\"commands\">",
        "regula docs --out DIR",
        "<section id=\"configuration\">",
        "<code>follow_symlinks</code>",
        "<code>docs_url</code>",
        "<section id=\"lua\">",
        "---@meta",
        "function regula.norm(",
        "<section id=\"output\">",
        "<code>sarif</code>",
        "[--show-fix]",
        "--show-fix adds a help block",
        "replacement_text with the affected lines",
        "Exit status: 0 clean",
    ] {
        assert!(page.contains(needle), "{needle}");
    }
    assert!(!page.contains("<link") && !page.contains("<script") && !page.contains("url("));
    assert!(page.contains("<meta name=\"viewport\""));
    assert_eq!(page.matches("<style>").count(), 1);
    assert!(page.contains("prefers-color-scheme: dark"));
}

#[test]
fn docs_WithSpecialCharactersInADescriptionAndExamples_EscapesThemInThePage() {
    let lua = "regula.norm { id = \"tricky\", description = \"a < b && c > \\\"d\\\" 'e' </section>\", check = function(file) end, examples = { valid = { \"let a = \\\"<b>&'x'\\\"\\n\" }, invalid = {} } }\n";
    let project = Project::new("escape", "lua = [\"norms.lua\"]\n");
    project.write("norms.lua", lua);

    let output = project.run(&["docs", "--out", "site"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let page = project.read("site/index.html");
    let tricky = section(&page, "tricky");
    assert!(tricky.contains("a &lt; b &amp;&amp; c &gt; &quot;d&quot; &#39;e&#39; &lt;/section&gt;"), "{tricky}");
    assert!(tricky.contains("let a = &quot;&lt;b&gt;&amp;&#39;x&#39;&quot;"), "{tricky}");
    assert!(!page.contains("a < b"), "the raw description leaked");
    assert!(!page.contains("<b>&"), "the raw example leaked");
    assert_eq!(page.matches("<section id=\"norm-tricky\">").count(), 1);
    assert!(tricky.contains("<li>Written: lua</li>"), "{tricky}");
    assert!(tricky.contains("<li>On by default: yes</li>"), "{tricky}");
    assert!(!tricky.contains("<li>Link:"), "a Lua norm without a url has no link: {tricky}");
}

#[test]
fn docs_WithALuaNormThatHasAUrl_ShowsItsOwnLink() {
    let project = Project::new("lua-link", "lua = [\"norms.lua\"]\n");
    project.write("norms.lua", LUA_WITH_URL);

    project.run(&["docs", "--out", "site"]);

    assert!(
        section(&project.read("site/index.html"), "linked").contains("<code>https://example.com/rules/linked</code>")
    );
}

#[test]
fn docs_WithADocsUrlSetting_LinksFromThatAddress() {
    let project = Project::new("base", "docs_url = \"https://example.com/lint/\"\n");

    project.run(&["docs", "--out", "site"]);

    let page = project.read("site/index.html");
    assert!(section(&page, "no-print").contains("<code>https://example.com/lint/#norm-no-print</code>"));
    assert!(!page.contains(BASE));
}

#[test]
fn docs_WithAnOutDirectoryThatDoesNotExist_CreatesItAndItsParents() {
    let project = Project::new("create", "");

    let output = project.run(&["docs", "--out", "a/b/c"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(project.root.join("a/b/c/index.html").is_file());
}

#[test]
fn docs_WithAnOutDirectoryThatAlreadyHasAPage_ReplacesIt() {
    let project = Project::new("replace", "");
    project.write("site/index.html", "old");

    let output = project.run(&["docs", "--out", "site"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(project.read("site/index.html").starts_with("<!DOCTYPE html>"));
}

#[test]
fn docs_WithAnOutThatIsAFile_ExitsTwoNamingIt() {
    let project = Project::new("file", "");
    project.write("site", "not a directory");

    let output = project.run(&["docs", "--out", "site"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("regula: site:"), "{}", stderr(&output));
    assert_eq!(project.read("site"), "not a directory");
}

#[test]
fn docs_WithAnOutDirectoryThatCannotBeWritten_ExitsTwoNamingIt() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let project = Project::new("readonly", "");
    project.write("site/keep", "");
    let directory = project.root.join("site");
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o555)).unwrap();

    let output = project.run(&["docs", "--out", "site"]);
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("regula: site:"), "{}", stderr(&output));
    assert!(!directory.join("index.html").exists());
}

#[test]
fn docs_WithoutOutOrWithOutOnAnotherCommand_ExitsTwo() {
    let project = Project::new("usage", "");

    let missing = project.run(&["docs"]);
    let wrong = project.run(&["check", "--out", "site"]);
    let empty = project.run(&["docs", "--out"]);

    assert_eq!(missing.status.code(), Some(2), "{}", stderr(&missing));
    assert!(stderr(&missing).contains("docs takes --out DIR"), "{}", stderr(&missing));
    assert_eq!(wrong.status.code(), Some(2), "{}", stderr(&wrong));
    assert!(stderr(&wrong).contains("--out works with docs"), "{}", stderr(&wrong));
    assert_eq!(empty.status.code(), Some(2), "{}", stderr(&empty));
}

#[test]
fn check_WithJsonFormat_CarriesTheUrlOfABuiltInNorm() {
    let project = Project::new("json", XCTEST);
    project.write("A.swift", "import XCTest\n");

    let output = project.run(&["check", "--format", "json"]);

    assert!(
        stdout(&output).contains(&format!("\"fixable\":false,\"url\":\"{BASE}#norm-tests-no-xctest\"}}")),
        "{}",
        stdout(&output)
    );
}

#[test]
fn check_WithJsonFormatAndALuaNorm_CarriesAUrlOnlyWhenTheNormGivesOne() {
    let project = Project::new("json-lua", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("norms.lua", &format!("{LUA_WITHOUT_URL}{LUA_WITH_URL}"));
    project.write("A.swift", "let a = 1\n");

    let output = project.run(&["check", "--format", "json"]);

    let text = stdout(&output);
    let linked = text.lines().find(|line| line.contains("\"norm\":\"linked\"")).unwrap();
    let plain = text.lines().find(|line| line.contains("\"norm\":\"plain\"")).unwrap();
    assert!(linked.contains("\"url\":\"https://example.com/rules/linked\""), "{linked}");
    assert!(!plain.contains("url"), "{plain}");
}

#[test]
fn check_WithADocsUrlSetting_BuildsTheUrlFromIt() {
    let with_slash = Project::new("base-slash", &format!("docs_url = \"https://example.com/rules/\"\n{XCTEST}"));
    let without = Project::new("base-bare", &format!("docs_url = \"https://example.com/rules\"\n{XCTEST}"));
    for project in [&with_slash, &without] {
        project.write("A.swift", "import XCTest\n");
    }

    let one = with_slash.run(&["check", "--format", "json"]);
    let two = without.run(&["check", "--format", "json"]);

    assert!(stdout(&one).contains("\"url\":\"https://example.com/rules/#norm-tests-no-xctest\""), "{}", stdout(&one));
    assert!(stdout(&two).contains("\"url\":\"https://example.com/rules#norm-tests-no-xctest\""), "{}", stdout(&two));
}

macro_rules! bad_docs_urls {
    ($($test:ident: $value:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let value = $value;
                let project = Project::new(stringify!($test), &format!("docs_url = {value}\n"));

                let output = project.run(&["check"]);

                assert_eq!(output.status.code(), Some(2), "{value}: {}", stderr(&output));
                assert!(stderr(&output).contains("docs_url takes the address"), "{value}: {}", stderr(&output));
            }
        )*
    };
}

bad_docs_urls! {
    check_WithADocsUrlThatIsANumber_ExitsTwoNamingTheSetting: "5",
    check_WithADocsUrlThatIsEmpty_ExitsTwoNamingTheSetting: "\"\"",
    check_WithADocsUrlThatIsAnArray_ExitsTwoNamingTheSetting: "[\"a\"]",
}

#[test]
fn check_WithSarifFormat_GivesEveryBuiltInRuleAHelpUri() {
    let project = Project::new("sarif", XCTEST);
    project.write("A.swift", "import XCTest\n");

    let output = project.run(&["check", "--format", "sarif"]);

    let text = stdout(&output);
    let rules = text.matches("\"helpUri\":").count();
    assert_eq!(rules, text.matches("\"shortDescription\"").count(), "{text}");
    assert!(text.contains(&format!("\"helpUri\":\"{BASE}#norm-tests-no-xctest\"")), "{text}");
    assert!(text.contains(&format!("\"helpUri\":\"{BASE}#norm-no-print\"")), "{text}");
}

#[test]
fn check_WithSarifFormatAndLuaNorms_GivesAHelpUriOnlyToTheOneWithAUrl() {
    let project = Project::new("sarif-lua", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("norms.lua", &format!("{LUA_WITHOUT_URL}{LUA_WITH_URL}"));
    project.write("A.swift", "let a = 1\n");

    let output = project.run(&["check", "--format", "sarif"]);

    let text = stdout(&output);
    assert_eq!(text.matches("\"helpUri\":").count(), 1, "{text}");
    assert!(text.contains("\"helpUri\":\"https://example.com/rules/linked\""), "{text}");
}

#[test]
fn check_WithTextFormat_PrintsNoUrlOrDescriptionByDefault() {
    let project = Project::new("text-default", XCTEST);
    project.write("A.swift", "import XCTest\n");

    let output = project.run(&["check"]);

    assert_eq!(
        stdout(&output),
        "A.swift:1:1: error[tests-no-xctest] Import `Testing` instead of `XCTest`.\n1 files, 1 errors, 0 warnings, 0 fixable\n"
    );
}

#[test]
fn check_WithShowUrl_AppendsTheLinkToEachFinding() {
    let project = Project::new("show-url", XCTEST);
    project.write("A.swift", "import XCTest\nimport XCTest\n");

    let output = project.run(&["check", "--show-url"]);

    let lines: Vec<String> = stdout(&output).lines().map(str::to_string).collect();
    assert_eq!(
        lines[0],
        format!(
            "A.swift:1:1: error[tests-no-xctest] Import `Testing` instead of `XCTest`. {BASE}#norm-tests-no-xctest"
        )
    );
    assert!(lines[1].starts_with("A.swift:2:1: warning[duplicate-imports]"), "{lines:?}");
    assert!(lines[1].ends_with(&format!("(fixable) {BASE}#norm-duplicate-imports")), "{lines:?}");
}

#[test]
fn check_WithShowDescription_AddsTheDescriptionUnderEachFinding() {
    let project = Project::new("show-description", XCTEST);
    project.write("A.swift", "import XCTest\n");

    let output = project.run(&["check", "--show-description"]);

    assert_eq!(
        stdout(&output),
        "A.swift:1:1: error[tests-no-xctest] Import `Testing` instead of `XCTest`.\n    Use Swift Testing (`import Testing`), not XCTest; a file that uses an API only XCTest has (UI testing through the types the XCUIAutomation framework declares, performance metrics through types conforming to `XCTMetric` and `measure`, test observation, `XCTContext`) stays, and so does a test class that inherits from a class using XCUIAutomation; without the SDK's Objective-C facts regula cannot tell which framework declares a name, so it reports nothing for a file that names an `XCUI` type or an `XCT…Metric` type\n1 files, 1 errors, 0 warnings, 0 fixable\n"
    );
}

#[test]
fn check_WithShowUrlShowDescriptionAndMaxPerNorm_KeepsEachFindingOnItsOwnCount() {
    let project = Project::new("both", XCTEST);
    project.write("A.swift", "import XCTest\n");
    project.write("B.swift", "import XCTest\n");

    let output = project.run(&["check", "--show-url", "--show-description", "--max-per-norm", "1"]);

    assert_eq!(stdout(&output).matches("error[tests-no-xctest]").count(), 1, "{}", stdout(&output));
    assert_eq!(stdout(&output).matches("    Use Swift Testing").count(), 1, "{}", stdout(&output));
    assert!(
        stdout(&output).contains(&format!("{BASE}#norm-tests-no-xctest\n    Use Swift Testing")),
        "{}",
        stdout(&output)
    );
}

#[test]
fn check_WithShowUrlAndALuaNormWithoutAUrl_PrintsTheLineAsItIs() {
    let project = Project::new("show-url-lua", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("norms.lua", &format!("{LUA_WITHOUT_URL}{LUA_WITH_URL}"));
    project.write("A.swift", "let a = 1\n");

    let output = project.run(&["check", "--show-url", "--show-description"]);

    let text = stdout(&output);
    assert!(text.contains("A.swift:1:1: error[plain] seen\n"), "{text}");
    assert!(text.contains("A.swift:1:1: error[linked] seen https://example.com/rules/linked\n"), "{text}");
}

#[test]
fn check_WithShowUrlAndSuppressedFindings_PutsTheLinkAfterTheMarker() {
    let project = Project::new("show-url-suppressed", XCTEST);
    project.write("A.swift", "// regula:disable-next-line tests-no-xctest -- kept\nimport XCTest\n");

    let output = project.run(&["check", "--show-suppressed", "--show-url"]);

    assert!(
        stdout(&output).contains(&format!("[suppressed: kept] {BASE}#norm-tests-no-xctest\n")),
        "{}",
        stdout(&output)
    );
}

#[test]
fn check_WithShowUrlOnAnotherFormat_LeavesThatFormatAlone() {
    let project = Project::new("show-url-json", XCTEST);
    project.write("A.swift", "import XCTest\n");

    let plain = project.run(&["check", "--format", "json"]);
    let asked = project.run(&["check", "--format", "json", "--show-url", "--show-description"]);

    assert_eq!(stdout(&plain), stdout(&asked));
}

#[test]
fn fix_WithShowUrl_ExitsTwoNamingTheCommandThatTakesIt() {
    let project = Project::new("misplaced", "");

    let output = project.run(&["fix", "--show-url"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("--show-url works with check"), "{}", stderr(&output));
}

#[test]
fn types_WithTheNormDefinition_DeclaresTheUrlField() {
    let project = Project::new("types", "");

    let output = project.run(&["types"]);

    assert!(stdout(&output).contains("---@field url string?"), "{}", stdout(&output));
}
