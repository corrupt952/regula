-- Example: Keep State / Snapshot structs pure value types by forbidding
-- class or actor stored properties.
-- Demonstrates: fast-path text guards before file.decls, file:children(), and
-- calling file:type_kind() (2-pass project/SDK resolution) only after narrowing.

local DEFAULT_SUFFIXES = { "State", "Snapshot" }
local REFERENCE_KINDS = { class = true, actor = true }

local function ends_with_any(name, suffixes)
  for _, suffix in ipairs(suffixes) do
    if #name >= #suffix and name:sub(-#suffix) == suffix then
      return true
    end
  end
  return false
end

local function has_any_needle(text, needles)
  for _, needle in ipairs(needles) do
    if text:find(needle, 1, true) then
      return true
    end
  end
  return false
end

local function trim(text)
  return (text:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function strip_optional_marks(annotation)
  local inner = trim(annotation)
  while true do
    local unwrapped = inner:match("^%((.+)%)$")
    if unwrapped then
      inner = trim(unwrapped)
    elseif inner:sub(-1) == "?" or inner:sub(-1) == "!" then
      inner = trim(inner:sub(1, -2))
    else
      break
    end
  end
  return inner
end

local function collect_type_candidates(annotation, out)
  local inner = strip_optional_marks(annotation)
  if inner == "" then
    return
  end

  local bracket = inner:match("^%[(.+)%]$")
  if bracket then
    local colon = bracket:find(":", 1, true)
    if colon then
      collect_type_candidates(bracket:sub(1, colon - 1), out)
      collect_type_candidates(bracket:sub(colon + 1), out)
    else
      collect_type_candidates(bracket, out)
    end
    return
  end

  local wrapper, args = inner:match("^([%a_][%w_]*)%s*<(.+)>$")
  if wrapper == "Optional" or wrapper == "Array" or wrapper == "Set" then
    collect_type_candidates(args, out)
    return
  elseif wrapper == "Dictionary" then
    local comma = args:find(",", 1, true)
    if comma then
      collect_type_candidates(args:sub(1, comma - 1), out)
      collect_type_candidates(args:sub(comma + 1), out)
      return
    end
  end

  out[#out + 1] = inner
end

regula.norm {
  id = "value-type-state",
  group = "architecture",
  description = "Keep structs whose name ends with a configured state suffix (default: State, Snapshot) free of class and actor stored properties",
  known_problems = {
    "Checks properties with an explicit type annotation; inferred properties without a type annotation are skipped.",
    "Unwraps Optionals, `[T]`, `[K: V]`, `Optional<T>`, `Array<T>`, `Set<T>`, and `Dictionary<K, V>`, but does not expand nested generics or existential protocols (`any P`).",
    "Resolves type names across the project and SDK via `file:type_kind`, so a generic parameter or local type that shadows a class name is resolved as that class.",
  },
  options = {
    suffixes = "strings",
  },
  setup = function(options)
    return {
      suffixes = options.suffixes or DEFAULT_SUFFIXES,
    }
  end,
  check = function(file, _, state)
    if not file.text:find("struct", 1, true) or not has_any_needle(file.text, state.suffixes) then
      return
    end

    for _, decl in ipairs(file.decls) do
      if decl.kind == "struct" and decl.name and ends_with_any(decl.name, state.suffixes) then
        for _, member in ipairs(file:children(decl)) do
          if (member.kind == "var" or member.kind == "let") and not member.static and not member.computed and member.type_annotation then
            local candidates = {}
            collect_type_candidates(member.type_annotation, candidates)
            for _, candidate in ipairs(candidates) do
              local kind = file:type_kind(candidate)
              if kind and REFERENCE_KINDS[kind] then
                file:report {
                  start = member.name_start or member.start,
                  finish = member.name_finish or member.finish,
                  message = ("Keep `%s` a pure value type; `%s` stores %s `%s`."):format(
                    decl.name,
                    member.name or "property",
                    kind,
                    candidate
                  ),
                }
                break
              end
            end
          end
        end
      end
    end
  end,
  examples = {
    valid = {
      "struct Item {}\nfinal class Cache {}\nstruct ProfileState {\n  var title: String\n  var items: [Item]\n  static var sharedCache: Cache? = nil\n  var derived: Cache? { nil }\n}\n",
      "final class Session {}\nstruct Coordinator {\n  let session: Session\n}\n",
    },
    invalid = {
      "final class UserSession {}\nstruct ProfileState {\n  var session: UserSession\n      ^^^^^^^ Keep `ProfileState` a pure value type; `session` stores class `UserSession`.\n}\n",
      "actor ImageCache {}\nstruct GallerySnapshot {\n  let caches: [ImageCache]\n      ^^^^^^ Keep `GallerySnapshot` a pure value type; `caches` stores actor `ImageCache`.\n}\n",
      "final class Record {}\ntypealias RecordRef = Record\nstruct FeedState {\n  var latest: RecordRef?\n      ^^^^^^ Keep `FeedState` a pure value type; `latest` stores class `RecordRef`.\n}\n",
    },
  },
}
