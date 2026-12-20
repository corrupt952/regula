-- Example: Require an issue tracker reference in TODO / FIXME comments.
-- Demonstrates: fast-path text guards, file:comments() without building
-- file.tokens, setup() + typed options, and regula.match().

local DEFAULT_TAGS = { "TODO", "FIXME" }
local DEFAULT_ISSUE_PATTERN = "(?:#[0-9]+|[A-Z][A-Z0-9]+-[0-9]+)"

local function escape_regex(text)
  return (text:gsub("([%.%+%*%?%^%$%(%)%[%]%{%}%|\\-])", "\\%1"))
end

local function has_any_tag(text, tags)
  for _, tag in ipairs(tags) do
    if text:find(tag, 1, true) then
      return true
    end
  end
  return false
end

regula.norm {
  id = "todo-requires-issue",
  group = "lint",
  description = "Require an issue reference such as `TODO(#123):` or `FIXME(APP-42):` on TODO and FIXME comments",
  options = {
    tags = "strings",
    issue_pattern = "string",
  },
  setup = function(options)
    local tags = options.tags or DEFAULT_TAGS
    local issue_pattern = options.issue_pattern or DEFAULT_ISSUE_PATTERN
    local escaped = {}
    for _, tag in ipairs(tags) do
      escaped[#escaped + 1] = escape_regex(tag)
    end
    local alternation = table.concat(escaped, "|")
    return {
      tags = tags,
      tag_regex = "\\b(?:" .. alternation .. ")\\b",
      linked_regex = "\\b(?:" .. alternation .. ")\\s*\\(" .. issue_pattern .. "\\)",
    }
  end,
  check = function(file, _, state)
    if #state.tags == 0 or not has_any_tag(file.text, state.tags) then
      return
    end

    for _, comment in ipairs(file:comments()) do
      if regula.match(state.tag_regex, comment.text) and not regula.match(state.linked_regex, comment.text) then
        file:report {
          node = comment,
          message = "Include an issue reference in TODO/FIXME comments, such as `TODO(#123):` or `FIXME(APP-42):`.",
        }
      end
    end
  end,
  examples = {
    valid = {
      "// TODO(#123): remove compatibility shim\nlet value = 1\n",
      "// FIXME(APP-42): handle offline retry\nlet value = 1\n",
      'let note = "TODO: string literals are ignored"\n',
      "// Tracked in fetchTODOItems\nlet value = 1\n",
    },
    invalid = {
      "// TODO: clean this up later\n^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Include an issue reference in TODO/FIXME comments, such as `TODO(#123):` or `FIXME(APP-42):`.\nlet value = 1\n",
      "/* FIXME: revisit retry limit */\n^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Include an issue reference in TODO/FIXME comments, such as `TODO(#123):` or `FIXME(APP-42):`.\nlet value = 1\n",
      "// TODO(soon): missing issue number\n^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ Include an issue reference in TODO/FIXME comments, such as `TODO(#123):` or `FIXME(APP-42):`.\nlet value = 1\n",
    },
  },
}
