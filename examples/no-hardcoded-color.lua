-- Example: Enforce design-system color tokens instead of hardcoded colors.
-- Demonstrates: fast-path text guards, setup() + typed options, and
-- file:exprs("member") / file:exprs("call") with argument label inspection.

local DEFAULT_TYPES = { "Color", "UIColor", "NSColor" }

local DEFAULT_ALLOWED_MEMBERS = {
  "clear",
  "primary",
  "secondary",
  "accentColor",
  "label",
  "secondaryLabel",
  "labelColor",
  "secondaryLabelColor",
}

local META_MEMBERS = {
  self = true,
  Type = true,
  Protocol = true,
  init = true,
}

local RAW_COLOR_LABELS = {
  red = true,
  green = true,
  blue = true,
  white = true,
  hue = true,
  saturation = true,
  brightness = true,
  displayP3Red = true,
  calibratedRed = true,
  calibratedWhite = true,
  srgbRed = true,
  genericGamma22White = true,
  hex = true,
}

local function to_set(list)
  local set = {}
  for _, item in ipairs(list) do
    set[item] = true
  end
  return set
end

local function has_any_needle(text, needles)
  for _, needle in ipairs(needles) do
    if text:find(needle, 1, true) then
      return true
    end
  end
  return false
end

local function called_color_type(callee, types)
  if not callee then
    return nil
  end
  if callee.kind == "ref" and types[callee.name] then
    return callee.name
  end
  if callee.kind == "member"
    and callee.member == "init"
    and callee.base
    and callee.base.kind == "ref"
    and types[callee.base.name]
  then
    return callee.base.name
  end
  return nil
end

local function has_raw_color_label(args)
  if not args then
    return false
  end
  for _, arg in ipairs(args) do
    if arg.label and RAW_COLOR_LABELS[arg.label] then
      return true
    end
  end
  return false
end

regula.norm {
  id = "no-hardcoded-color",
  group = "style",
  description = "Use design-system color tokens or Asset Catalog names instead of hardcoded Color, UIColor or NSColor values",
  known_problems = {
    "Checks explicit type references such as `Color.red` or `Color(red:green:blue:)`; implicit member syntax such as `.red` is left alone because its expected type is not resolved.",
  },
  options = {
    types = "strings",
    allowed_members = "strings",
  },
  setup = function(options)
    local types_list = options.types or DEFAULT_TYPES
    local allowed_list = options.allowed_members or DEFAULT_ALLOWED_MEMBERS
    return {
      needles = types_list,
      types = to_set(types_list),
      allowed = to_set(allowed_list),
    }
  end,
  check = function(file, _, state)
    if not has_any_needle(file.text, state.needles) then
      return
    end

    for _, expr in ipairs(file:exprs("member")) do
      local base = expr.base
      if base and base.kind == "ref" and state.types[base.name] then
        local member = expr.member
        if member and not META_MEMBERS[member] and not state.allowed[member] then
          file:report {
            node = expr,
            message = ("Use a design-system color token instead of `%s.%s`."):format(base.name, member),
          }
        end
      end
    end

    for _, expr in ipairs(file:exprs("call")) do
      local color_type = called_color_type(expr.callee, state.types)
      if color_type and has_raw_color_label(expr.args) then
        file:report {
          node = expr,
          message = ("Use a design-system color token instead of constructing `%s` from raw color values."):format(
            color_type
          ),
        }
      end
    end
  end,
  examples = {
    valid = {
      'let brand = Color("BrandPrimary")\n',
      "let bg = Color.clear\nlet fg = Color.primary\n",
      "let tint = Theme.accent\n",
      'let note = "Color.red" // Color.blue\n',
      "let metatype = Color.self\n",
    },
    invalid = {
      "let danger = Color.red\n             ^^^^^^^^^ Use a design-system color token instead of `Color.red`.\n",
      "let tint = UIColor.systemBlue\n           ^^^^^^^^^^^^^^^^^^ Use a design-system color token instead of `UIColor.systemBlue`.\n",
      "let fill = Color(red: 0.2, green: 0.4, blue: 0.8)\n           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Use a design-system color token instead of constructing `Color` from raw color values.\n",
      "let raw = Color.init(white: 0.9, opacity: 0.5)\n          ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Use a design-system color token instead of constructing `Color` from raw color values.\n",
      "let dim = Color.red.opacity(0.5)\n          ^^^^^^^^^ Use a design-system color token instead of `Color.red`.\n",
    },
  },
}
