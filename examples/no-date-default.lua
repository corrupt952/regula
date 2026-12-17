local function interpolated_date(file, start, finish)
  for _, interpolation in ipairs(file:interpolations()) do
    if interpolation.start >= start and interpolation.finish <= finish then
      local code = {}
      for _, token in ipairs(interpolation.tokens) do
        if not token.comment then code[#code + 1] = token.text end
      end
      for index = 1, #code - 2 do
        if code[index] == "Date" and code[index + 1] == "(" and code[index + 2] == ")" then return true end
      end
    end
  end
  return false
end

local function next_code(file, offset)
  while true do
    local at = file.text:find("%S", offset + 1)
    if not at then return nil end
    local token = file:token_at(at - 1)
    if not token then return nil end
    if not token.comment then return token end
    offset = token.finish
  end
end

local function date_call_finish(file, token)
  if token.kind ~= "ident" or token.text ~= "Date" then return nil end
  local open = next_code(file, token.finish)
  if not open or open.text ~= "(" then return nil end
  local close = next_code(file, open.finish)
  if not close or close.text ~= ")" then return nil end
  return close.finish
end

local function is_date_default(file, start, finish)
  local first = next_code(file, start)
  if not first or first.start >= finish then return false end
  local call_finish = date_call_finish(file, first)
  if not call_finish then return false end
  local rest = next_code(file, call_finish)
  return rest == nil or rest.start >= finish
end

local function report_body_dates(file, decl)
  local from = decl.body_start + 1
  while true do
    local found = file.text:find("Date", from, true)
    if not found or found > decl.body_finish then return end
    local token = file:token_at(found - 1)
    if token and token.start == found - 1 then
      local call_finish = date_call_finish(file, token)
      if call_finish and call_finish <= decl.body_finish then
        file:report {
          start = token.start,
          finish = call_finish,
          message = "Take the current date as an argument instead of reading `Date()` in the initializer.",
        }
      end
    end
    from = found + 4
  end
end

regula.norm {
  id = "no-date-default",
  description = "Take the current date as an argument instead of an initializer default of Date(), written out or inside a string interpolation, or a Date() read in the initializer's body",
  check = function(file)
    for _, decl in ipairs(file.decls) do
      if decl.kind == "init" then
        for _, param in ipairs(decl.params) do
          local start, finish = param.default_start, param.default_finish
          if start and (is_date_default(file, start, finish) or (file.text:sub(start + 1, finish):find("\\", 1, true) and interpolated_date(file, start, finish))) then
            file:report {
              start = start,
              finish = finish,
              message = ("Take `%s` without a default so a test passes its own date."):format(param.name),
            }
          end
        end
        if decl.body_start then report_body_dates(file, decl) end
      end
    end
  end,
  examples = {
    valid = {
      "struct Clock {\n  init(now: Date) {}\n}",
      "func stamp(now: Date = Date()) {}",
      "struct Label {\n  init(text: String = \"Date()\") {}\n}",
      "struct Label {\n  init(text: String = \"\\(Date.distantPast)\") {}\n}",
      "struct Clock {\n  init(now: Date) {\n    let label = \"Date()\" // Date()\n    _ = NSDate()\n  }\n}",
      "struct Clock {\n  init(now: Date = Date(timeIntervalSince1970: 0)) {}\n}",
      "struct Clock {\n  init(now: Date) {\n    _ = Date.distantPast\n  }\n}",
    },
    invalid = {
      "struct Clock {\n  init(now: Date = Date()) {}\n}",
      "struct Label {\n  init(text: String = \"at \\(Date())\") {}\n}",
      "struct Label {\n  init(text: String = \"at \\(f(\"\\(Date() /* now */)\"))\") {}\n}",
      "struct Clock {\n  let now: Date\n  init() {\n    now = Date()\n  }\n}",
      "struct Clock {\n  init(now: Date = Date ()) {}\n}",
      "struct Clock {\n  init(now: Date = Date( /* now */ )) {}\n}",
      "struct Clock {\n  let now: Date\n  init() {\n    now = Date\n      ()\n  }\n}",
      "#if DEBUG\nstruct Clock {\n  init(now: Date = /* now */ Date()) {}\n}\n#endif",
      "struct Label {\n  init(text: String = #\"at \\#(Date())\"#) {}\n}",
    },
  },
}
