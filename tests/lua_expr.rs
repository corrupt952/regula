#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

fn lua_project(name: &str, config_extra: &str, lua: &str, swift: Option<&str>) -> Project {
    let project = Project::temporary(name);
    project.write("regula.toml", &format!("builtins = false\nlua = [\"norms.lua\"]\n{config_extra}\n"));
    project.write("norms.lua", lua);
    if let Some(swift) = swift {
        project.write("A.swift", swift);
    }
    project
}

// ---------------------------------------------------------------------------
// 1. Three real-world Lua norms verified via `regula test` (no token walking)
// ---------------------------------------------------------------------------

const NO_SILENT_TRY_LUA: &str = r#"
local function is_close_call(expr)
  while expr and (expr.kind == "paren" or expr.kind == "await") do
    expr = expr.expr
  end
  return expr ~= nil
    and expr.kind == "call"
    and #expr.args == 0
    and expr.callee.kind == "member"
    and expr.callee.member == "close"
end

regula.norm {
  id = "no-silent-try",
  description = "Do not silence throwing calls with try?, except zero-argument .close() calls",
  severity = "error",
  check = function(file)
    for _, expr in ipairs(file:exprs("try")) do
      if expr.modifier == "try?" and not is_close_call(expr.expr) then
        file:report { node = expr, message = "Handle the thrown error instead of silencing it with `try?`." }
      end
    end
  end,
  examples = {
    valid = {
      "func f(_ stream: Stream) { _ = try? stream.close() }",
      "func f(_ stream: Stream) {\n  _ = try?\n    stream.close()\n}",
      "func f(_ stream: Stream) {\n  _ = try? /* cleanup */\n    stream /* s */ . /* c */ close()\n}",
      "func f(_ stream: Stream) async {\n  _ = try? await stream.close()\n}",
      "func f(_ stream: Stream) {\n  _ = try? (stream.close())\n}",
      "func f(_ stream: Stream) throws {\n  try stream.open()\n  _ = try! stream.flush()\n}",
    },
    invalid = {
      "func f(_ stream: Stream) {\n  _ = try? stream.open()\n      ^^^^^^^^^^^^^^^^^^\n}",
      "func f(_ stream: Stream) {\n  _ = try?\n    stream.open()\n}",
      "func f(_ stream: Stream) {\n  _ = try? stream.close(force: true)\n      ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n}",
      "func f(_ stream: Stream) {\n  _ = try? stream.close() ?? ()\n      ^^^^^^^^^^^^^^^^^^^^^^^^^\n}",
      "func f(_ a: Int) {\n  _ = try? work(a) + work(a)\n      ^^^^^^^^^^^^^^^^^^^^^^\n}",
    },
  },
}
"#;

const NO_SYNC_CONTENTS_OF_URL_LUA: &str = r#"
local targets = { Data = true, String = true }

local function target_type(callee)
  while callee and callee.kind == "paren" do
    callee = callee.expr
  end
  if callee and callee.kind == "member" and callee.member == "init" then
    callee = callee.base
  end
  while callee and callee.kind == "paren" do
    callee = callee.expr
  end
  if not callee then return nil end
  if callee.kind == "ref" then
    return targets[callee.name] and callee.name or nil
  end
  if callee.kind == "member"
    and callee.base ~= nil
    and callee.base.kind == "ref"
    and callee.base.name == "Foundation"
  then
    return targets[callee.member] and callee.member or nil
  end
  return nil
end

regula.norm {
  id = "no-sync-contents-of-url",
  description = "Do not use synchronous Data(contentsOf:) or String(contentsOf:) initializers",
  severity = "error",
  check = function(file)
    for _, call in ipairs(file:exprs("call")) do
      local kind = target_type(call.callee)
      local first = call.args[1]
      if kind and first and not first.trailing and first.label == "contentsOf" then
        file:report {
          node = call,
          message = ("Avoid synchronous `%s(contentsOf:)`."):format(kind),
        }
      end
    end
  end,
  examples = {
    valid = {
      "let d = Data(bytes: ptr, count: 4)",
      "let s = String(decoding: data, as: UTF8.self)",
      "let m = MyLoader(contentsOf: url)",
      "let s = \"Data(contentsOf: url)\"",
      "let x = Other.Data(contentsOf: url)",
    },
    invalid = {
      "let d = try? Data(contentsOf: url)\n             ^^^^^^^^^^^^^^^^^^^^^",
      "let s = try? String(contentsOf: url, encoding: .utf8)\n             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^",
      "let d = try? Data.init(contentsOf: url)\n             ^^^^^^^^^^^^^^^^^^^^^^^^^^",
      "let d = try? Foundation.Data(contentsOf: url)\n             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^",
      "let s = try? Foundation.String.init(contentsOf: url)\n             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^",
      "let d = try? Foundation /* f */ . /* d */ Data /* i */ . /* init */ init(\n  /* label */ contentsOf /* colon */ : url\n)",
      "let s = \"loaded: \\(try? Data(contentsOf: url))\"",
    },
  },
}
"#;

const NO_PERIODIC_TIMER_LUA: &str = r#"
local function is_schedule_call(callee)
  while callee and callee.kind == "paren" do
    callee = callee.expr
  end
  if not callee then return false end
  if callee.kind == "ref" then return callee.name == "schedule" end
  if callee.kind == "member" then return callee.member == "schedule" end
  return false
end

regula.norm {
  id = "no-periodic-timer",
  description = "Do not schedule repeating timers",
  severity = "error",
  check = function(file)
    for _, call in ipairs(file:exprs("call")) do
      if is_schedule_call(call.callee) then
        for _, arg in ipairs(call.args) do
          if arg.label == "repeating" then
            file:report {
              node = arg,
              message = "Do not pass `repeating:` to `schedule`.",
            }
          end
        end
      end
    end
  end,
  examples = {
    valid = {
      "timer.schedule(deadline: .now() + 1)",
      "timer.schedule(interval: makeConfig(repeating: true))",
      "timer.schedule(after: (repeating: true), handler: { work() })",
      "other(repeating: .seconds(1))",
    },
    invalid = {
      "timer.schedule(deadline: .now(), repeating: .seconds(1))\n                                 ^^^^^^^^^^^^^^^^^^^^^^",
      "schedule(repeating: 1.0) { tick() }\n         ^^^^^^^^^^^^^^",
      "timer.schedule(\n  deadline: compute(a: 1, b: (2, 3)),\n  repeating: .milliseconds(500)\n) {\n  tick()\n}",
    },
  },
}
"#;

#[test]
fn regulaTest_WithNoSilentTryNorm_PassesAllExamplesIncludingMultilineClose() {
    let project = lua_project("norm-no-silent-try", "", NO_SILENT_TRY_LUA, None);

    let output = project.run(&["test"]);

    assert_eq!(output.status.code(), Some(0), "stdout:\n{}\nstderr:\n{}", stdout(&output), stderr(&output));
}

#[test]
fn regulaTest_WithNoSyncContentsOfUrlNorm_PassesAllExamplesIncludingCommentsAndInit() {
    let project = lua_project("norm-no-sync-contents-of-url", "", NO_SYNC_CONTENTS_OF_URL_LUA, None);

    let output = project.run(&["test"]);

    assert_eq!(output.status.code(), Some(0), "stdout:\n{}\nstderr:\n{}", stdout(&output), stderr(&output));
}

#[test]
fn regulaTest_WithNoPeriodicTimerNorm_PassesAllExamplesWithoutParenDepthTracking() {
    let project = lua_project("norm-no-periodic-timer", "", NO_PERIODIC_TIMER_LUA, None);

    let output = project.run(&["test"]);

    assert_eq!(output.status.code(), Some(0), "stdout:\n{}\nstderr:\n{}", stdout(&output), stderr(&output));
}

// ---------------------------------------------------------------------------
// 2. Detailed AST structure & operator precedence tests
// ---------------------------------------------------------------------------

const AST_PRINTER_PRELUDE: &str = r#"
local function fmt(e)
  if not e then return "nil" end
  local k = e.kind
  if k == "ref" then return e.name end
  if k == "literal" then return e.literal_kind .. ":" .. file_text:sub(e.start + 1, e.finish) end
  if k == "super" then return "super" end
  if k == "discard" then return "_" end
  if k == "operator" then return "op(" .. e.operator .. ")" end
  if k == "paren" then return "(" .. fmt(e.expr) .. ")" end
  if k == "try" then return e.modifier .. "(" .. fmt(e.expr) .. ")" end
  if k == "await" then return "await(" .. fmt(e.expr) .. ")" end
  if k == "unsafe" then return "unsafe(" .. fmt(e.expr) .. ")" end
  if k == "member" then
    return (e.base and fmt(e.base) or "") .. "." .. e.member
  end
  if k == "call" then
    local parts = {}
    for _, a in ipairs(e.args) do
      local prefix = a.label and (a.label .. ":") or ""
      local suffix = a.trailing and "@t" or ""
      parts[#parts + 1] = prefix .. fmt(a.expr) .. suffix
    end
    return "call(" .. fmt(e.callee) .. "; " .. table.concat(parts, ", ") .. ")"
  end
  if k == "binary" then
    return "(" .. fmt(e.left) .. " " .. e.operator .. " " .. fmt(e.right) .. ")"
  end
  if k == "ternary" then
    return "(" .. fmt(e.condition) .. " ? " .. fmt(e.then_expr) .. " : " .. fmt(e.else_expr) .. ")"
  end
  if k == "cast" then
    return "(" .. fmt(e.expr) .. " " .. e.operator .. " " .. (e.type_annotation or "?") .. ")"
  end
  if k == "arrow" then
    return "(" .. fmt(e.left) .. " " .. e.operator .. " " .. fmt(e.right) .. ")"
  end
  if k == "sequence" then
    local parts = {}
    for _, item in ipairs(e.elements) do
      parts[#parts + 1] = fmt(item)
    end
    return "seq[" .. table.concat(parts, " | ") .. "]"
  end
  if k == "closure" then return "{...}" end
  if k == "tuple" then
    local parts = {}
    for _, a in ipairs(e.elements) do
      parts[#parts + 1] = (a.label and (a.label .. ":") or "") .. fmt(a.expr)
    end
    return "tuple(" .. table.concat(parts, ", ") .. ")"
  end
  if k == "generic" then return "generic(" .. fmt(e.expr) .. ")" end
  if k == "subscript" then
    local parts = {}
    for _, a in ipairs(e.args) do
      parts[#parts + 1] = (a.label and (a.label .. ":") or "") .. fmt(a.expr)
    end
    return "sub(" .. fmt(e.base) .. "; " .. table.concat(parts, ", ") .. ")"
  end
  if k == "prefix" then return "pre(" .. e.operator .. "," .. fmt(e.expr) .. ")" end
  if k == "postfix" then return "post(" .. fmt(e.expr) .. "," .. e.operator .. ")" end
  if k == "optional_chain" then return "opt(" .. fmt(e.expr) .. ")" end
  if k == "force_unwrap" then return "bang(" .. fmt(e.expr) .. ")" end
  if k == "array" then
    local parts = {}
    for _, item in ipairs(e.elements) do parts[#parts + 1] = fmt(item) end
    return "[" .. table.concat(parts, ", ") .. "]"
  end
  if k == "dictionary" then
    local parts = {}
    for _, entry in ipairs(e.entries) do parts[#parts + 1] = fmt(entry.key) .. ":" .. fmt(entry.value) end
    return "dict[" .. table.concat(parts, ", ") .. "]"
  end
  return k
end

regula.norm {
  id = "dump-roots",
  check = function(file)
    file_text = file.text
    for _, expr in ipairs(file:exprs()) do
      if expr.parent == nil then
        file:report { node = expr, message = fmt(expr) }
      end
    end
  end,
}
"#;

fn root_expr_shapes(name: &str, swift: &str) -> Vec<String> {
    let project = lua_project(name, "", AST_PRINTER_PRELUDE, Some(swift));
    let output = project.run(&["check", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "stderr:\n{}", stderr(&output));
    stdout(&output)
        .lines()
        .map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            value["message"].as_str().unwrap().to_string()
        })
        .collect()
}

#[test]
fn exprs_WithFunctionCallsAndTrailingClosures_ReadsCalleeArgsAndLabels() {
    let swift = "\
let a = f(1, x: 2, _: 3)
let b = UIView.animate(withDuration: 0.3) { show() } completion: { done() }
let c = Task { work() }
let d = nums.reduce(0, +)
let e = f(a ? b : c, label: x ? y : z)
let g = Array<Int>(repeating: 0, count: 3)
let h = Foo.bar<Int>(1)
";
    let shapes = root_expr_shapes("calls", swift);

    assert_eq!(
        shapes,
        [
            "call(f; integer:1, x:integer:2, _:integer:3)",
            "call(UIView.animate; withDuration:float:0.3, {...}@t, completion:{...}@t)",
            "call(show; )",
            "call(done; )",
            "call(Task; {...}@t)",
            "call(work; )",
            "call(nums.reduce; integer:0, op(+))",
            "call(f; (a ? b : c), label:(x ? y : z))",
            "call(Array; repeating:integer:0, count:integer:3)",
            "call(generic(Foo.bar); integer:1)",
        ]
    );
}

#[test]
fn exprs_WithMemberAccesses_HandlesExplicitImplicitCompoundAndBackticked() {
    let swift = "\
let a = foo.bar.baz
let b: Mode = .default
let c = pair.0
let d = Foo.self
let e = Foo.bar(x:y:)
let f = .init(a:b:)
let g = obj.`default`
";
    let shapes = root_expr_shapes("members", swift);

    assert_eq!(shapes, ["foo.bar.baz", ".default", "pair.0", "Foo.self", "Foo.bar", ".init", "obj.`default`"]);
}

#[test]
fn exprs_WithTryExpressionsAndSequences_FoldsExactlyLikeSwiftc() {
    let swift = "\
func f(_ cond: Bool, _ o: Int?) async throws {
  let a = try? f(1) + f(2)
  let b = try? f(1) ?? 0
  let c = try? cond ? f(1) : f(2)
  var v = 0
  let d = try? v = f(1)
  v = try? f(1) + f(2)
  v += try! f(1) + f(2)
  let e = try? await af(1) + af(2)
  let g = (try? f(1)) ?? 0
  let h = cond ? y : try f(1) + 1
  let i = try? f(1) as Int
}
";
    let shapes = root_expr_shapes("try-fold", swift);

    assert_eq!(
        shapes,
        [
            "try?((call(f; integer:1) + call(f; integer:2)))",
            "try?((call(f; integer:1) ?? integer:0))",
            "try?((cond ? call(f; integer:1) : call(f; integer:2)))",
            "integer:0",
            "try?((v = call(f; integer:1)))",
            "(v = try?((call(f; integer:1) + call(f; integer:2))))",
            "(v += try!((call(f; integer:1) + call(f; integer:2))))",
            "try?(await((call(af; integer:1) + call(af; integer:2))))",
            "((try?(call(f; integer:1))) ?? integer:0)",
            "(cond ? y : try((call(f; integer:1) + integer:1)))",
            "try?((call(f; integer:1) as Int))",
        ]
    );
}

#[test]
fn exprs_WithAllStandardOperatorPrecedences_FoldsExactlyLikeSwiftc() {
    let swift = "\
let p1 = a << b * c
let p2 = a * b << c
let p3 = a & b + c
let p4 = a + b & c
let p5 = a & b * c
let p6 = a | b + c ^ d
let p7 = a &+ b &- c &* d
let p8 = a + 1 ..< b + 2
let p9 = a ..< b is Range<Int>
let p10 = anyVal as? Int ?? 0
let p11 = o1 ?? o2 ?? a
let p12 = o1 ?? a == b
let p13 = obj1 === obj2 || obj1 !== obj2 && flag
let p14 = (0...10) ~= a && flag
let p15 = x || y ? a : z ? b : c
let p16 = 1 + 2 as Int + 3
let p17 = 1 as Int + 2
let p18 = 1 == 2 as Bool
let p19 = anyVal as Int as Any
let p20 = anyVal is Int as Bool
m = n += a << 1 | b & c
";
    let shapes = root_expr_shapes("std-prec", swift);

    assert_eq!(
        shapes,
        [
            "((a << b) * c)",
            "(a * (b << c))",
            "((a & b) + c)",
            "(a + (b & c))",
            "((a & b) * c)",
            "(((a | b) + c) ^ d)",
            "((a &+ b) &- (c &* d))",
            "((a + integer:1) ..< (b + integer:2))",
            "((a ..< b) is Range<Int>)",
            "((anyVal as? Int) ?? integer:0)",
            "(o1 ?? (o2 ?? a))",
            "((o1 ?? a) == b)",
            "((obj1 === obj2) || ((obj1 !== obj2) && flag))",
            "((((integer:0 ... integer:10)) ~= a) && flag)",
            "((x || y) ? a : (z ? b : c))",
            "(((integer:1 + integer:2) as Int) + integer:3)",
            "((integer:1 as Int) + integer:2)",
            "(integer:1 == (integer:2 as Bool))",
            "((anyVal as Int) as Any)",
            "((anyVal is Int) as Bool)",
            "(m = (n += ((a << integer:1) | (b & c))))",
        ]
    );
}

#[test]
fn exprs_WithDefaultPrecedenceCustomOperatorsAndConflicts_FoldsOnlyUnambiguousCases() {
    let swift = "\
let singleCustom = a |> b
let singleAssignCustom = a ??= b
let defaultWithTernary = a ~> b ? c : d
let defaultWithAdd = a ~> b + c
let multiCustom = a |> b |> c
let mixedCustom = a + b |> c
let assignCustom = a = b |> c
let tryCustom = try? a |> b |> c
let nonAssocCmp = a == b == c
let nonAssocShift = a << b >> c
let nonAssocRange = a ..< b ... c
";
    let shapes = root_expr_shapes("custom-and-conflicts", swift);

    assert_eq!(
        shapes,
        [
            "(a |> b)",
            "(a ??= b)",
            "((a ~> b) ? c : d)",
            "seq[a | op(~>) | b | op(+) | c]",
            "seq[a | op(|>) | b | op(|>) | c]",
            "seq[a | op(+) | b | op(|>) | c]",
            "seq[a | op(=) | b | op(|>) | c]",
            "try?(seq[a | op(|>) | b | op(|>) | c])",
            "seq[a | op(==) | b | op(==) | c]",
            "seq[a | op(<<) | b | op(>>) | c]",
            "seq[a | op(..<) | b | op(...) | c]",
        ]
    );
}

#[test]
fn exprs_WithStringInterpolationsIfConfigAndKeyPaths_IncludesOnlyRealExpressions() {
    let lua = r#"
regula.norm {
  id = "edge-containers",
  check = function(file)
    local calls = {}
    for _, c in ipairs(file:exprs("call")) do
      calls[#calls + 1] = file.text:sub(c.start + 1, c.finish)
    end
    local members = {}
    for _, m in ipairs(file:exprs("member")) do
      members[#members + 1] = (m.base and file.text:sub(m.base.start + 1, m.base.finish) or "") .. "." .. m.member
    end
    file:report { start = 0, finish = 0, message = "calls=" .. table.concat(calls, ";") .. " | members=" .. table.concat(members, ";") }
  end,
}
"#;
    let swift = "\
#if os(iOS) && canImport(UIKit)
let s = \"outer \\(f(\"inner \\(obj.ping())\"))\"
let kp1 = \\Foo.bar
let kp2 = \\.default
let kp3 = \\Foo.items[getIndex()]
#endif
";
    let project = lua_project("edge-containers", "", lua, Some(swift));
    let output = project.run(&["check", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "stderr:\n{}", stderr(&output));
    let value: serde_json::Value = serde_json::from_str(stdout(&output).lines().next().unwrap()).unwrap();
    let msg = value["message"].as_str().unwrap();

    assert_eq!(msg, "calls=f(\"inner \\(obj.ping())\");obj.ping();getIndex() | members=obj.ping");
}

#[test]
fn exprs_LazinessCachingParentIdentityAndBadArgument_WorkAsSpecified() {
    let lua = r#"
regula.norm {
  id = "lazy-check-1",
  check = function(file)
    local before = rawget(file, "_exprs")
    local tries = file:exprs("try")
    local after_empty_try = rawget(file, "_exprs")
    local calls = file:exprs("call")
    local after_calls = rawget(file, "_exprs")
    local all = file:exprs()
    local call = calls[1]
    local same_callee = rawequal(call.callee, all[call.callee.index])
    local parent_matches = call.callee.parent == call.index and rawequal(all[call.callee.parent], call)
    local ordered = true
    for i = 1, #all do
      if all[i].index ~= i then ordered = false end
      if all[i].parent and all[i].parent >= i then ordered = false end
    end
    file:report {
      start = 0,
      finish = 0,
      message = string.format("%s|%d|%s|%s|%s|%s|%s",
        tostring(before), #tries, tostring(after_empty_try), tostring(after_calls ~= nil),
        tostring(same_callee), tostring(parent_matches), tostring(ordered)),
    }
  end,
}
regula.norm {
  id = "lazy-check-2",
  check = function(file)
    local first = file:exprs()
    local second = file:exprs()
    file:report { start = 0, finish = 0, message = tostring(rawequal(first, second)) .. "|" .. #file:exprs("unknown_kind") }
  end,
}
"#;
    let project = lua_project("lazy-exprs", "", lua, Some("let x = stream.close()\n"));
    let output = project.run(&["check", "--jobs", "1", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "stderr:\n{}", stderr(&output));
    let messages: Vec<String> = stdout(&output)
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["message"].as_str().unwrap().to_string())
        .collect();

    assert_eq!(messages, ["nil|0|nil|true|true|true|true", "true|0"]);
}

#[test]
fn exprs_WithNonStringKindArgument_FailsNamingTheNorm() {
    let lua = "regula.norm { id = \"bad-arg\", check = function(file) file:exprs(123) end }\n";
    let project = lua_project("bad-arg", "", lua, Some("let a = 1\n"));

    let output = project.run(&["check"]);

    assert_eq!(output.status.code(), Some(3));
    assert!(stderr(&output).contains("bad-arg:"), "{}", stderr(&output));
}

#[test]
fn exprs_WithLargeFileAndDeepLeftChain_StaysWithinStrictLuaLimits() {
    use std::fmt::Write as _;
    let mut swift = String::from("func big() -> Int {\n  var total = 0\n");
    for i in 0..800 {
        let _ = writeln!(swift, "  total += foo.bar(a: {i}, b: {i} + 1)");
    }
    swift.push_str("  let chain = ");
    for i in 0..600 {
        if i > 0 {
            swift.push_str(" + ");
        }
        swift.push('1');
    }
    swift.push_str("\n  return total + chain\n}\n");

    let lua = r#"
regula.norm {
  id = "large-file",
  check = function(file)
    local calls = file:exprs("call")
    local bins = file:exprs("binary")
    file:report { start = 0, finish = 0, message = #calls .. ":" .. #bins }
  end,
}
"#;
    let project = lua_project("large-file", "lua_timeout = 2\nlua_max_memory = 16", lua, Some(&swift));

    let output = project.run(&["check", "--jobs", "1", "--format", "json"]);

    assert_eq!(output.status.code(), Some(0), "stderr:\n{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    let value: serde_json::Value = serde_json::from_str(stdout(&output).lines().next().unwrap()).unwrap();
    assert_eq!(value["message"].as_str().unwrap(), "800:2200");
}

#[test]
fn typesAndDocs_ExposeExprArgDictEntryAndFileExprs() {
    let project = Project::temporary("types-and-docs");
    project.write("regula.toml", "");

    let types = project.run(&["types"]);
    assert_eq!(types.status.code(), Some(0), "{}", stderr(&types));
    let types_out = stdout(&types);
    for needle in
        ["---@class regula.Arg", "---@class regula.DictEntry", "---@class regula.Expr", "function File:exprs(kind) end"]
    {
        assert!(types_out.contains(needle), "types missing {needle}");
    }

    let docs = project.run(&["docs", "--out", "site"]);
    assert_eq!(docs.status.code(), Some(0), "{}", stderr(&docs));
    let page = project.read("site/index.html");
    for needle in ["---@class regula.Expr", "---@class regula.Arg", "function File:exprs(kind) end"] {
        assert!(page.contains(needle), "docs missing {needle}");
    }
}
