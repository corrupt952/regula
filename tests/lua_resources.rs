#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use std::path::PathBuf;
use std::process::Output;
use support::{Project, finish, stderr, stdout};

const SAMPLE_XCSTRINGS: &str = r#"{
  "sourceLanguage" : "en",
  "version" : "1.0",
  "strings" : {
    "welcome_title" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Welcome"
          }
        },
        "ja" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "ようこそ"
          }
        }
      }
    },
    "greeting" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Hello, friend!"
          }
        }
      }
    },
    "item_count" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld item" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld items" } }
            }
          }
        },
        "ja" : {
          "variations" : {
            "plural" : {
              "zero" : { "stringUnit" : { "state" : "translated", "value" : "0件" } }
            }
          }
        }
      }
    }
  }
}
"#;

const XCSTRINGS_NORM_LUA: &str = r#"
local function string_literal_value(file, expr)
  if not expr or expr.kind ~= "literal" or expr.literal_kind ~= "string" then return nil end
  local raw = file.text:sub(expr.start + 1, expr.finish)
  if raw:sub(1, 1) == '"' and raw:sub(-1) == '"' and not raw:find("\\(", 1, true) then
    return raw:sub(2, -2)
  end
  return nil
end

local function is_string_call(callee)
  if not callee then return false end
  if callee.kind == "ref" and callee.name == "String" then return true end
  if callee.kind == "member" and callee.member == "init" and callee.base and callee.base.kind == "ref" and callee.base.name == "String" then
    return true
  end
  return false
end

regula.norm {
  id = "xcstrings-audit",
  description = "Check String(localized:) calls against Localizable.xcstrings",
  severity = "error",
  setup = function()
    local catalog = regula.read_json("Resources/Localizable.xcstrings")
    if not catalog then return { missing_catalog = true } end
    local source_lang = catalog.sourceLanguage or "en"
    local entries = {}
    for key, entry in pairs(catalog.strings or {}) do
      local info = { default_value = nil, missing_plural_other = {} }
      local locs = entry.localizations or {}
      local src = locs[source_lang]
      if src and src.stringUnit then
        info.default_value = src.stringUnit.value
      end
      for lang, loc in pairs(locs) do
        if loc.variations and loc.variations.plural and loc.variations.plural.other == nil then
          info.missing_plural_other[#info.missing_plural_other + 1] = lang
        end
      end
      table.sort(info.missing_plural_other)
      entries[key] = info
    end
    return { entries = entries }
  end,
  check = function(file, _, state)
    if state.missing_catalog then return end
    for _, call in ipairs(file:exprs("call")) do
      if is_string_call(call.callee) then
        local key, default_value
        for _, arg in ipairs(call.args) do
          if arg.label == "localized" then
            key = string_literal_value(file, arg.expr)
          elseif arg.label == "defaultValue" then
            default_value = string_literal_value(file, arg.expr)
          end
        end
        if key then
          local info = state.entries[key]
          if not info then
            file:report {
              node = call,
              message = ("Localization key `%s` is not registered in Localizable.xcstrings."):format(key),
            }
          else
            if default_value and info.default_value and default_value ~= info.default_value then
              file:report {
                node = call,
                message = ("defaultValue `%s` does not match xcstrings value `%s` for `%s`."):format(
                  default_value,
                  info.default_value,
                  key
                ),
              }
            end
            if #info.missing_plural_other > 0 then
              file:report {
                node = call,
                message = ("Key `%s` is missing plural `other` variation in: %s."):format(
                  key,
                  table.concat(info.missing_plural_other, ", ")
                ),
              }
            end
          end
        end
      end
    end
  end,
}
"#;

const SAMPLE_INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Application Info.plist -->
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>com.example.RegulaApp</string>
  <key>CFBundleDisplayName</key>
  <string>Regula &amp; Friends &lt;1&gt; &#x41;</string>
  <key>CDataNote</key>
  <string><![CDATA[Keep <raw> & intact]]></string>
  <key>LSRequiresIPhoneOS</key>
  <true/>
  <key>UIFileSharingEnabled</key>
  <false/>
  <key>BuildNumber</key>
  <integer>42</integer>
  <key>ScaleFactor</key>
  <real>2.5</real>
  <key>BuildDate</key>
  <date>2026-12-20T06:00:00Z</date>
  <key>Signature</key>
  <data>
    3q2+
    7w==
  </data>
  <key>UTExportedTypeDeclarations</key>
  <array>
    <dict>
      <key>UTTypeIdentifier</key>
      <string>com.example.document</string>
      <key>UTTypeDescription</key>
      <string>Example Document</string>
      <key>UTTypeConformsTo</key>
      <array>
        <string>public.data</string>
        <string>public.content</string>
      </array>
    </dict>
    <dict>
      <key>UTTypeIdentifier</key>
      <string>com.example.archive</string>
      <key>UTTypeDescription</key>
      <string>Example Archive</string>
    </dict>
  </array>
</dict>
</plist>
"#;

const UTTYPE_NORM_LUA: &str = r#"
local function string_literal_value(file, expr)
  if not expr or expr.kind ~= "literal" or expr.literal_kind ~= "string" then return nil end
  local raw = file.text:sub(expr.start + 1, expr.finish)
  if raw:sub(1, 1) == '"' and raw:sub(-1) == '"' and not raw:find("\\(", 1, true) then
    return raw:sub(2, -2)
  end
  return nil
end

regula.norm {
  id = "uttype-exported-declared",
  description = "Ensure every UTType(exportedAs:) identifier is declared in Info.plist",
  severity = "error",
  setup = function()
    local plist = regula.read_plist("App/Info.plist")
    if not plist then return { declared = {} } end
    assert(plist.CFBundleDisplayName == "Regula & Friends <1> A", "entity decode failed")
    assert(plist.CDataNote == "Keep <raw> & intact", "cdata decode failed")
    assert(plist.LSRequiresIPhoneOS == true and plist.UIFileSharingEnabled == false, "bool failed")
    assert(plist.BuildNumber == 42 and math.type(plist.BuildNumber) == "integer", "integer failed")
    assert(plist.ScaleFactor == 2.5, "real failed")
    assert(plist.BuildDate == "2026-12-20T06:00:00Z", "date failed")
    assert(#plist.Signature == 4 and plist.Signature:byte(1) == 0xde and plist.Signature:byte(4) == 0xef, "data failed")
    local declared = {}
    for _, entry in ipairs(plist.UTExportedTypeDeclarations or {}) do
      if type(entry.UTTypeIdentifier) == "string" then
        declared[entry.UTTypeIdentifier] = true
      end
    end
    return { declared = declared }
  end,
  check = function(file, _, state)
    for _, call in ipairs(file:exprs("call")) do
      local callee = call.callee
      local is_uttype = callee and (
        (callee.kind == "ref" and callee.name == "UTType")
        or (callee.kind == "member" and callee.member == "UTType")
      )
      if is_uttype then
        for _, arg in ipairs(call.args) do
          if arg.label == "exportedAs" then
            local identifier = string_literal_value(file, arg.expr)
            if identifier and not state.declared[identifier] then
              file:report {
                node = call,
                message = ("UTType identifier `%s` is not listed in Info.plist UTExportedTypeDeclarations."):format(identifier),
              }
            end
          end
        end
      end
    end
  end,
}
"#;

#[test]
fn readJson_WithLocalizableXcstringsNorm_DetectsUnregisteredKeyDefaultMismatchAndMissingPlural() {
    let project = Project::temporary("xcstrings");
    project.write("regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("norms.lua", XCSTRINGS_NORM_LUA);
    project.write("Resources/Localizable.xcstrings", SAMPLE_XCSTRINGS);
    project.write(
        "Sources/View.swift",
        r#"import Foundation

let okTitle = String(localized: "welcome_title", defaultValue: "Welcome")
let badDefault = String(localized: "greeting", defaultValue: "Hi")
let badPlural = String(localized: "item_count")
let unknown = String(localized: "unknown_key")
"#,
    );

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(!out.contains("welcome_title"), "valid key must not be reported: {out}");
    assert!(
        out.contains(
            "Sources/View.swift:4:18: error[xcstrings-audit] defaultValue `Hi` does not match xcstrings value `Hello, friend!` for `greeting`."
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "Sources/View.swift:5:17: error[xcstrings-audit] Key `item_count` is missing plural `other` variation in: ja."
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "Sources/View.swift:6:15: error[xcstrings-audit] Localization key `unknown_key` is not registered in Localizable.xcstrings."
        ),
        "{out}"
    );
    assert!(out.contains("1 files, 3 errors, 0 warnings"), "{out}");
}

#[test]
fn readPlist_WithInfoPlistUTExportedTypeDeclarationsNorm_MatchesUTTypeExportedAs() {
    let project = Project::temporary("info-plist-uttype");
    project.write("regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("norms.lua", UTTYPE_NORM_LUA);
    project.write("App/Info.plist", SAMPLE_INFO_PLIST);
    project.write(
        "Sources/Types.swift",
        r#"import UniformTypeIdentifiers

extension UTType {
  static let doc = UTType(exportedAs: "com.example.document")
  static let archive = UniformTypeIdentifiers.UTType(exportedAs: "com.example.archive")
  static let secret = UTType(exportedAs: "com.example.undeclared")
}
"#,
    );

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(!out.contains("com.example.document"), "{out}");
    assert!(!out.contains("com.example.archive"), "{out}");
    assert!(
        out.contains(
            "Sources/Types.swift:6:23: error[uttype-exported-declared] UTType identifier `com.example.undeclared` is not listed in Info.plist UTExportedTypeDeclarations."
        ),
        "{out}"
    );
    assert!(out.contains("1 files, 1 errors, 0 warnings"), "{out}");
}

#[test]
fn readJsonAndReadPlist_InSetupAndCheckWithMissingFiles_ReturnsNilAndWorksAcrossBothPhases() {
    let project = Project::temporary("setup-check-missing");
    project.write("regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("meta.json", r#"{"version": 7, "empty": null}"#);
    project.write(
        "meta.plist",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>App</key><string>Demo</string></dict></plist>",
    );
    project.write(
        "norms.lua",
        r#"
regula.norm {
  id = "both-phases",
  severity = "error",
  setup = function()
    local j = regula.read_json("meta.json")
    local p = regula.read_plist("meta.plist")
    assert(regula.read_json("missing.json") == nil, "missing json should be nil")
    assert(regula.read_plist("missing.plist") == nil, "missing plist should be nil")
    assert(j.empty == nil, "JSON null maps to nil")
    return { v = j.version, app = p.App }
  end,
  check = function(file, _, state)
    local j = regula.read_json("meta.json")
    local p = regula.read_plist("meta.plist")
    assert(regula.read_json("no/such/file.json") == nil)
    assert(regula.read_plist("no/such/file.plist") == nil)
    file:report {
      start = 0,
      finish = 0,
      message = ("%d:%s:%d:%s"):format(state.v, state.app, j.version, p.App),
    }
  end,
}
"#,
    );
    project.write("A.swift", "let x = 1\n");

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("A.swift:1:1: error[both-phases] 7:Demo:7:Demo"), "{}", stdout(&output));
}

#[test]
fn readJsonAndReadPlist_WithTableMutationAcrossManyFiles_IsolatesReturnedTables() {
    let project = Project::temporary("mutation-isolation");
    project.write("regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("config.json", r#"{"tag":"original","items":[10,20]}"#);
    project.write(
        "Info.plist",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>Items</key><array><string>first</string></array></dict></plist>",
    );
    project.write(
        "norms.lua",
        r#"
regula.norm {
  id = "isolation-check",
  severity = "error",
  setup = function()
    local j = regula.read_json("config.json")
    local p = regula.read_plist("Info.plist")
    j.tag = "tampered-setup"
    p.Items[1] = "tampered-setup"
    return true
  end,
  check = function(file)
    local j = regula.read_json("config.json")
    local p = regula.read_plist("Info.plist")
    assert(j.tag == "original" and j.items[1] == 10 and #j.items == 2, "json contaminated")
    assert(p.Items[1] == "first" and #p.Items == 1, "plist contaminated")
    j.tag = "tampered-" .. file.path
    j.items[1] = -1
    p.Items[1] = "tampered-" .. file.path
  end,
}
"#,
    );
    for idx in 0..16 {
        project.write(&format!("Sources/File{idx}.swift"), &format!("let v{idx} = {idx}\n"));
    }

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(0), "stdout: {}\nstderr: {}", stdout(&output), stderr(&output));
    assert!(stdout(&output).contains("16 files, 0 errors, 0 warnings"), "{}", stdout(&output));
}

struct ConfinedTree {
    base: Project,
    root: PathBuf,
}

impl ConfinedTree {
    fn new(name: &str) -> Self {
        let base = Project::temporary(name);
        let root = base.root.join("app");
        base.write("app/regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
        base.write("app/A.swift", "let x = 1\n");
        base.write("outside/secret.json", r#"{"secret":"TOP_SECRET_JSON"}"#);
        base.write(
            "outside/secret.plist",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>Secret</key><string>TOP_SECRET_PLIST</string></dict></plist>",
        );
        Self { base, root }
    }

    fn run_with_lua(&self, lua: &str) -> Output {
        self.base.write("app/norms.lua", lua);
        let mut command = self.base.regula();
        command.args(["check"]).current_dir(&self.root);
        finish(&mut command, &["check"], None)
    }
}

#[test]
fn readJsonAndReadPlist_WithAbsoluteParentEmptyDirAndNonStringPaths_RejectsEveryCase() {
    let tree = ConfinedTree::new("sec-paths");
    tree.base.write("app/Resources/keep.txt", "ok");
    let abs_json = tree.base.root.join("outside/secret.json").display().to_string();
    let abs_plist = tree.base.root.join("outside/secret.plist").display().to_string();

    let cases: Vec<(&str, String)> = vec![
        ("abs_json", format!("regula.read_json({abs_json:?})")),
        ("abs_plist", format!("regula.read_plist({abs_plist:?})")),
        ("dotdot_json", r#"regula.read_json("../outside/secret.json")"#.to_string()),
        ("dotdot_nested_plist", r#"regula.read_plist("Resources/../../outside/secret.plist")"#.to_string()),
        ("empty_json", r#"regula.read_json("")"#.to_string()),
        ("empty_plist", r#"regula.read_plist("")"#.to_string()),
        ("curdir", r#"regula.read_json(".")"#.to_string()),
        ("directory", r#"regula.read_json("Resources")"#.to_string()),
        ("non_string_json", "regula.read_json(123)".to_string()),
        ("non_string_plist", "regula.read_plist(nil)".to_string()),
    ];

    for (label, call) in cases {
        let lua =
            format!("regula.norm {{\n  id = \"probe\",\n  check = function(file)\n    local _ = {call}\n  end,\n}}\n");
        let output = tree.run_with_lua(&lua);
        let out = stdout(&output);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(3), "{label}: stdout={out}\nstderr={err}");
        assert!(!out.contains("TOP_SECRET") && !err.contains("TOP_SECRET"), "{label} leaked secret");
    }
}

#[cfg(unix)]
#[test]
fn readJsonAndReadPlist_WithSymlinks_RejectsEscapesAndAllowsInternalLinks() {
    use std::os::unix::fs::symlink;

    let tree = ConfinedTree::new("sec-symlinks");
    tree.base.write("app/Shared/real.json", r#"{"ok":"internal"}"#);
    std::fs::create_dir_all(tree.root.join("Resources")).unwrap();
    symlink("../../outside/secret.json", tree.root.join("Resources/file_escape.json")).unwrap();
    symlink("../../outside/secret.plist", tree.root.join("Resources/file_escape.plist")).unwrap();
    symlink("../../outside", tree.root.join("Resources/dir_escape")).unwrap();
    symlink("../../outside/nonexistent.json", tree.root.join("Resources/broken_escape.json")).unwrap();
    symlink("../Shared/real.json", tree.root.join("Resources/internal_alias.json")).unwrap();

    for (label, call) in [
        ("file_escape_json", r#"regula.read_json("Resources/file_escape.json")"#),
        ("file_escape_plist", r#"regula.read_plist("Resources/file_escape.plist")"#),
        ("dir_escape_existing", r#"regula.read_json("Resources/dir_escape/secret.json")"#),
        ("dir_escape_missing", r#"regula.read_json("Resources/dir_escape/does_not_exist.json")"#),
        ("broken_escape", r#"regula.read_json("Resources/broken_escape.json")"#),
    ] {
        let lua = format!(
            "regula.norm {{\n  id = \"symlink-probe\",\n  check = function(file)\n    local _ = {call}\n  end,\n}}\n"
        );
        let output = tree.run_with_lua(&lua);
        let out = stdout(&output);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(3), "{label}: stdout={out}\nstderr={err}");
        assert!(err.contains("escapes the project root"), "{label}: {err}");
        assert!(!out.contains("TOP_SECRET") && !err.contains("TOP_SECRET"), "{label} leaked secret");
    }

    // A symlink whose target stays inside the project root is permitted.
    let internal = tree.run_with_lua(
        r#"
regula.norm {
  id = "internal-link",
  severity = "error",
  check = function(file)
    local data = regula.read_json("Resources/internal_alias.json")
    assert(data and data.ok == "internal")
  end,
}
"#,
    );
    assert_eq!(internal.status.code(), Some(0), "stderr: {}", stderr(&internal));
}

#[test]
fn readJsonAndReadPlist_WithMalformedFilesBinaryPlistAndOversizedFile_FailsWithClearError() {
    let project = Project::temporary("malformed-and-oversized");
    project.write("regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("A.swift", "let x = 1\n");
    project.write("bad.json", "{ not valid json");
    project.write("bad.plist", "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>only</key></dict></plist>");
    project.write_bytes("binary.plist", b"bplist00\xd1\x01\x02");
    let oversized = vec![b' '; (16 * 1024 * 1024) + 1];
    project.write_bytes("huge.json", &oversized);

    for (label, call, expected) in [
        ("bad_json", r#"regula.read_json("bad.json")"#, "invalid JSON"),
        ("bad_plist", r#"regula.read_plist("bad.plist")"#, "missing value"),
        ("binary_plist", r#"regula.read_plist("binary.plist")"#, "bplist"),
        ("huge_json", r#"regula.read_json("huge.json")"#, "byte limit"),
    ] {
        project.write(
            "norms.lua",
            &format!(
                "regula.norm {{\n  id = \"err-probe\",\n  check = function(file)\n    local _ = {call}\n  end,\n}}\n"
            ),
        );
        let output = project.run(&["check"]);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(3), "{label}: stderr={err}");
        assert!(err.contains(expected), "{label}: expected {expected:?} in {err}");
    }
}

#[test]
fn readPlist_WithOpenStepAsciiPlist_ParsesSuccessfully() {
    let project = Project::temporary("openstep-plist");
    project.write("regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("A.swift", "let x = 1\n");
    project.write(
        "Info.plist",
        r#"
// OpenStep ASCII format
{
  CFBundleIdentifier = "com.example.Ascii";
  Languages = ( "en", "ja" );
  Raw = <cafebabe>;
}
"#,
    );
    project.write(
        "norms.lua",
        r#"
regula.norm {
  id = "openstep-check",
  severity = "error",
  check = function(file)
    local p = regula.read_plist("Info.plist")
    assert(p.CFBundleIdentifier == "com.example.Ascii")
    assert(#p.Languages == 2 and p.Languages[2] == "ja")
    assert(#p.Raw == 4 and p.Raw:byte(1) == 0xca and p.Raw:byte(4) == 0xbe)
    file:report { start = 0, finish = 0, message = p.CFBundleIdentifier }
  end,
}
"#,
    );

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("A.swift:1:1: error[openstep-check] com.example.Ascii"), "{}", stdout(&output));
}

#[test]
fn readResources_PreservesSandboxFrozenRegulaAndHonorsConfigRoot() {
    let project = Project::temporary("sandbox-and-root");
    project.write("regula.toml", "root = \"App\"\nbuiltins = false\nlua = [\"norms.lua\"]\n");
    project.write("parent_secret.json", r#"{"secret": true}"#);
    project.write("App/data.json", r#"{"ok": true}"#);
    project.write("App/A.swift", "let x = 1\n");
    project.write(
        "norms.lua",
        r#"
regula.norm {
  id = "sandbox-check",
  severity = "error",
  check = function(file)
    assert(io == nil, "io must stay removed")
    assert(package == nil, "package must stay removed")
    assert(require == nil, "require must stay removed")
    assert(dofile == nil, "dofile must stay removed")
    assert(loadfile == nil, "loadfile must stay removed")
    assert(debug == nil, "debug must stay removed")
    assert(os.execute == nil and os.getenv == nil and type(os.clock) == "function", "os must only expose clock")
    local mutated = pcall(function() regula.read_json = nil end)
    assert(not mutated, "regula table must remain frozen")
    local data = regula.read_json("data.json")
    assert(data and data.ok == true, "should resolve relative to config.root = App")
    local escaped = pcall(function() regula.read_json("../parent_secret.json") end)
    assert(not escaped, "must not escape config.root into parent directory")
  end,
}
"#,
    );

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(0), "stdout: {}\nstderr: {}", stdout(&output), stderr(&output));
}

#[test]
fn regulaTestAndDocs_WithResourceApi_PassAndDocumentNewFunctions() {
    let project = Project::temporary("test-and-docs");
    project.write("regula.toml", "builtins = false\nlua = [\"norms.lua\"]\n");
    project.write("Resources/Localizable.xcstrings", SAMPLE_XCSTRINGS);
    project.write(
        "norms.lua",
        r#"
regula.norm {
  id = "has-key",
  description = "Check key exists in Localizable.xcstrings",
  severity = "error",
  setup = function()
    return regula.read_json("Resources/Localizable.xcstrings")
  end,
  check = function(file, _, catalog)
    if catalog and catalog.strings and catalog.strings.welcome_title and file.text:find("BAD", 1, true) then
      file:report { start = 0, finish = 0, message = "found BAD" }
    end
  end,
  examples = {
    valid = { "let good = 1\n" },
    invalid = { "let BAD = 1\n" },
  },
}
"#,
    );

    let test_out = project.run(&["test"]);
    assert_eq!(test_out.status.code(), Some(0), "stdout: {}\nstderr: {}", stdout(&test_out), stderr(&test_out));
    assert!(stdout(&test_out).contains("PASS has-key (2 examples)"), "{}", stdout(&test_out));

    let types_out = project.run(&["types"]);
    assert_eq!(types_out.status.code(), Some(0), "stderr: {}", stderr(&types_out));
    assert!(stdout(&types_out).contains("function regula.read_json(path) end"));
    assert!(stdout(&types_out).contains("function regula.read_plist(path) end"));

    let docs_out = project.run(&["docs", "--out", "site"]);
    assert_eq!(docs_out.status.code(), Some(0), "stderr: {}", stderr(&docs_out));
    let html = project.read("site/index.html");
    assert!(html.contains("function regula.read_json(path) end"));
    assert!(html.contains("function regula.read_plist(path) end"));
}
