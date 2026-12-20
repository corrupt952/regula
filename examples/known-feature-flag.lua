-- Example: Verify that feature flag names passed in Swift code are declared in
-- a project JSON manifest (such as feature-flags.json).
-- Demonstrates: regula.read_json() cached once in setup(), fast-path text
-- guards, and file:exprs("call") with string-literal extraction.

local DEFAULT_MANIFEST = "feature-flags.json"
local DEFAULT_RECEIVER = "FeatureFlags"
local DEFAULT_METHOD = "isEnabled"

local function extract_plain_string(file, expr)
  if not expr or expr.kind ~= "literal" or expr.literal_kind ~= "string" then
    return nil
  end
  local raw = file.text:sub(expr.start + 1, expr.finish)
  if raw:sub(1, 1) ~= '"' or raw:sub(-1) ~= '"' or raw:sub(1, 3) == '"""' then
    return nil
  end
  if raw:find("\\", 1, true) then
    return nil
  end
  return raw:sub(2, -2)
end

local function load_flag_set(manifest_path)
  local data = regula.read_json(manifest_path)
  if type(data) ~= "table" then
    return nil
  end
  local flags = {}
  if type(data.flags) == "table" and #data.flags > 0 then
    for _, name in ipairs(data.flags) do
      if type(name) == "string" then
        flags[name] = true
      end
    end
  else
    for name in pairs(data) do
      if type(name) == "string" then
        flags[name] = true
      end
    end
  end
  return flags
end

regula.norm {
  id = "known-feature-flag",
  group = "lint",
  description = "Check that string-literal flag names passed to FeatureFlags.isEnabled(_:) exist in the project's feature-flags.json manifest",
  known_problems = {
    "Checks plain double-quoted string literals without escape sequences or interpolation; dynamic variables are skipped.",
    "Skips checking when the configured manifest file does not exist at the project root.",
  },
  options = {
    manifest = "string",
    receiver = "string",
    method = "string",
  },
  setup = function(options)
    local manifest = options.manifest or DEFAULT_MANIFEST
    return {
      manifest = manifest,
      receiver = options.receiver or DEFAULT_RECEIVER,
      method = options.method or DEFAULT_METHOD,
      flags = load_flag_set(manifest),
    }
  end,
  check = function(file, _, state)
    if not state.flags or not file.text:find(state.method, 1, true) then
      return
    end

    for _, expr in ipairs(file:exprs("call")) do
      local callee = expr.callee
      if callee
        and callee.kind == "member"
        and callee.member == state.method
        and callee.base
        and callee.base.kind == "ref"
        and callee.base.name == state.receiver
      then
        local first = expr.args and expr.args[1]
        if first and first.expr then
          local flag = extract_plain_string(file, first.expr)
          if flag and not state.flags[flag] then
            file:report {
              node = first.expr,
              message = ("Unknown feature flag `%s`; declare it in `%s` or remove the stale check."):format(
                flag,
                state.manifest
              ),
            }
          end
        end
      end
    end
  end,
  examples = {
    valid = {
      'if FeatureFlags.isEnabled("new_checkout") {}\n',
      'if FeatureFlags.isEnabled("offline_sync") {}\n',
      "if FeatureFlags.isEnabled(dynamicFlag) {}\n",
      'if Other.isEnabled("unregistered") {}\n',
    },
    invalid = {
      'if FeatureFlags.isEnabled("removed_experiment") {}\n                          ^^^^^^^^^^^^^^^^^^^^ Unknown feature flag `removed_experiment`; declare it in `feature-flags.json` or remove the stale check.\n',
    },
  },
}
