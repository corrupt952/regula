-- Example: Migrate NSLocalizedString calls to String(localized:) for String Catalogs.
-- Demonstrates: fast-path text guards, file:exprs("call") argument inspection,
-- safe autocorrect edits (fix), and examples.fixed verification.

local function is_ns_localized_string(callee)
  if not callee then
    return false
  end
  if callee.kind == "ref" then
    return callee.name == "NSLocalizedString"
  end
  return callee.kind == "member"
    and callee.member == "NSLocalizedString"
    and callee.base ~= nil
    and callee.base.kind == "ref"
    and callee.base.name == "Foundation"
end

local function is_plain_string_literal(file, expr)
  if not expr or expr.kind ~= "literal" or expr.literal_kind ~= "string" then
    return false
  end
  local text = file.text:sub(expr.start + 1, expr.finish)
  return not text:find("\\(", 1, true) and not text:find("\\#(", 1, true)
end

local function safe_fix_for(file, expr)
  local args = expr.args
  if not args or #args ~= 2 then
    return nil
  end
  local key, comment = args[1], args[2]
  if key.label ~= nil or key.trailing or comment.label ~= "comment" or comment.trailing then
    return nil
  end
  if not is_plain_string_literal(file, key.expr) or not is_plain_string_literal(file, comment.expr) then
    return nil
  end
  return {
    { start = expr.callee.start, finish = expr.callee.finish, text = "String" },
    { start = key.start, finish = key.start, text = "localized: " },
  }
end

regula.norm {
  id = "prefer-string-localized",
  group = "idioms",
  autocorrect = "safe",
  description = "Migrate NSLocalizedString calls to String(localized:) for String Catalogs; safely rewrites two-argument string-literal calls",
  known_problems = {
    "Only emits a safe fix for two-argument `(key, comment:)` calls whose key and comment are non-interpolated string literals; calls with dynamic keys, `tableName:`, `bundle:`, or `value:` are reported without a fix.",
  },
  check = function(file)
    if not file.text:find("NSLocalizedString", 1, true) then
      return
    end

    for _, expr in ipairs(file:exprs("call")) do
      if is_ns_localized_string(expr.callee) then
        file:report {
          node = expr,
          message = "Use `String(localized:comment:)` instead of `NSLocalizedString`.",
          fix = safe_fix_for(file, expr),
        }
      end
    end
  end,
  examples = {
    valid = {
      'let title = String(localized: "save.title", comment: "Save button")\n',
      'let note = "NSLocalizedString"\n',
    },
    invalid = {
      'let title = NSLocalizedString("save.title", comment: "Save button")\n            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Use `String(localized:comment:)` instead of `NSLocalizedString`.\n',
      'let custom = NSLocalizedString("save.title", tableName: "Actions", comment: "Save button")\n             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Use `String(localized:comment:)` instead of `NSLocalizedString`.\n',
      'func label(_ key: String) -> String {\n  NSLocalizedString(key, comment: "Dynamic label")\n  ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Use `String(localized:comment:)` instead of `NSLocalizedString`.\n}\n',
    },
    fixed = {
      {
        'let title = NSLocalizedString("save.title", comment: "Save button")\n',
        'let title = String(localized: "save.title", comment: "Save button")\n',
      },
      {
        'let title = Foundation.NSLocalizedString(\n  "save.title",\n  comment: "Save button"\n)\n',
        'let title = String(\n  localized: "save.title",\n  comment: "Save button"\n)\n',
      },
      {
        'func label(_ key: String) -> String {\n  NSLocalizedString(key, comment: "Dynamic label")\n}\n',
        'func label(_ key: String) -> String {\n  NSLocalizedString(key, comment: "Dynamic label")\n}\n',
      },
    },
  },
}
