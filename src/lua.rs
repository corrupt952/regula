use crate::limits::{Cause, LuaLimits, Meter};
use crate::norm::{
    Autocorrect, DeclaredOption, Edit, Examples, Finding, Group, Kind, Norm, OPTION_TYPES, Options, Profile, Reporter,
    Severity,
};
use crate::syntax::SourceFile;
use crate::syntax::TokenKind;
use crate::syntax::{DeclKind, NodeKind};
use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value};
use regex::Regex;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub(crate) struct LuaRuntime {
    lua: Lua,
    meter: Meter,
    limits: LuaLimits,
    cache: RefCell<Option<(u64, Table)>>,
}

struct Spec {
    id: &'static str,
    description: &'static str,
    known_problems: &'static [&'static str],
    references: &'static [&'static str],
    severity: Severity,
    autocorrect: Autocorrect,
    url: Option<&'static str>,
    group: Option<Group>,
    include: Vec<String>,
    options: Option<Vec<DeclaredOption>>,
    setup: Option<Function>,
    check: Function,
    examples: Examples,
}

pub(crate) struct LuaNorm {
    runtime: Rc<LuaRuntime>,
    spec: Spec,
    file: String,
    needs_index: Cell<bool>,
}

enum SetupState {
    Ready(Value),
    Stopped(Cause),
    Failed(String),
}

impl LuaNorm {
    pub(crate) fn file(&self) -> &str {
        &self.file
    }

    fn build_setup(&self, setup: &Function, options: &Options) -> SetupState {
        let lua = &self.runtime.lua;
        let table = match options_to_lua(lua, options) {
            Ok(table) => table,
            Err(error) => return SetupState::Failed(error.to_string()),
        };
        match self.runtime.meter.run(lua, self.spec.id, "", || setup.call::<Value>(table)) {
            Ok(Ok(value)) => SetupState::Ready(value),
            Ok(Err(error)) => SetupState::Failed(error.to_string()),
            Err(cause) => SetupState::Stopped(cause),
        }
    }
}

const FILE_CLASS: &str = "regula.File";

pub(crate) const PRELUDE: &str = r#"
local rawget, rawset = rawget, rawset
local File = { __metatable = false }
regula.File = File
local lazy = { text = true, tokens = true, decls = true, roots = true }
local function decl_class(file)
  return {
    __index = function(decl, key)
      if key ~= "params" or rawget(file, "_params") then return nil end
      local load = rawget(file, "_load")
      if not load then return nil end
      rawset(file, "_params", true)
      local decls = rawget(file, "decls")
      for index, params in pairs(load("params")) do rawset(decls[index], "params", params) end
      return rawget(decl, "params")
    end,
  }
end
File.__index = function(self, key)
  local method = File[key]
  if method ~= nil then return method end
  if lazy[key] then
    local load = rawget(self, "_load")
    if load then
      local value = load(key, key == "decls" and decl_class(self) or nil)
      rawset(self, key, value)
      return value
    end
  end
  return nil
end

local function tokens_in(self, start, finish, code_only)
  local tokens, found = self.tokens, {}
  local load = rawget(self, "_load")
  local first, last = 1, #tokens
  if load then first, last = load("range", start, finish) end
  for index = first, last do
    local token = tokens[index]
    if token.start >= start and token.finish <= finish and not (code_only and token.comment) then
      found[#found + 1] = token
    end
  end
  return found
end

function File:tokens_between(start, finish)
  return tokens_in(self, start, finish, false)
end

function File:code_tokens_between(start, finish)
  return tokens_in(self, start, finish, true)
end

function File:token_at(offset)
  local load = rawget(self, "_load")
  if not load then return nil end
  local tokens = rawget(self, "tokens")
  local index, token = load("token_at", offset, tokens == nil)
  if index and tokens then return tokens[index] end
  return token
end

function File:children(decl)
  local found = {}
  for _, index in ipairs(decl.children) do found[#found + 1] = self.decls[index] end
  return found
end

function File:parent(decl)
  if decl.parent then return self.decls[decl.parent] end
  return nil
end

function File:has_attribute(decl, name)
  for _, attribute in ipairs(decl.attributes) do
    if attribute == name then return true end
  end
  return false
end

function File:line_start(offset)
  local position = offset
  while position > 0 do
    local byte = self.text:byte(position)
    if byte == 10 or byte == 13 then break end
    position = position - 1
  end
  return position
end

function File:line_end(offset)
  local found = self.text:find("[\r\n]", offset + 1)
  if not found then return #self.text end
  if self.text:byte(found) == 13 and self.text:byte(found + 1) == 10 then return found + 1 end
  return found
end

function File:code_tokens()
  if not self._code then
    local code = {}
    for _, token in ipairs(self.tokens) do
      if not token.comment then code[#code + 1] = token end
    end
    self._code = code
  end
  return self._code
end

function File:comments()
  if not self._comments then
    local load = rawget(self, "_load")
    if load and rawget(self, "tokens") == nil then
      self._comments = load("comments")
    else
      local comments = {}
      for _, token in ipairs(self.tokens) do
        if token.comment then comments[#comments + 1] = token end
      end
      self._comments = comments
    end
  end
  return self._comments
end

function File:dotted_uses(path, needs_call)
  local load = rawget(self, "_load")
  if not path:find("[^.]") then return {} end
  if load then return load("dotted_uses", path, needs_call and true or false) end
  local parts = {}
  for part in path:gmatch("[^.]+") do parts[#parts + 1] = part end
  local code, found, width = self:code_tokens(), {}, #parts * 2 - 1
  for index = 1, #code - width + 1 do
    local starts = index == 1 or code[index - 1].text ~= "."
    local matches = starts
    for offset = 1, #parts do
      local token = code[index + (offset - 1) * 2]
      if token.text ~= parts[offset] then matches = false end
      if offset > 1 and code[index + (offset - 1) * 2 - 1].text ~= "." then matches = false end
    end
    if matches and needs_call then
      local after = code[index + width]
      matches = after ~= nil and after.text == "("
    end
    if matches then
      found[#found + 1] = { start = code[index].start, finish = code[index + width - 1].finish }
    end
  end
  return found
end

function File:if_clauses()
  if not self._if_clauses then
    local load = rawget(self, "_load")
    self._if_clauses = load and load("if_clauses") or {}
  end
  return self._if_clauses
end

function File:interpolations()
  if not self._interpolations then
    local load = rawget(self, "_load")
    self._interpolations = load and load("interpolations") or {}
  end
  return self._interpolations
end

function File:type_kind(name)
  local load = rawget(self, "_load")
  if not load then return nil end
  return load("type_kind", name)
end

function File:has_modifier(decl, name)
  for _, modifier in ipairs(decl.modifiers) do
    if modifier == name or modifier:sub(1, #name + 1) == name .. "(" then return true end
  end
  return false
end
"#;

#[derive(Clone, Copy)]
pub(crate) struct WorkerLuaMeta {
    pub(crate) id: &'static str,
    pub(crate) description: &'static str,
    pub(crate) severity: Severity,
    pub(crate) autocorrect: Autocorrect,
    pub(crate) url: Option<&'static str>,
    pub(crate) group: Option<Group>,
}

pub(crate) struct CompiledLua {
    prelude: Vec<u8>,
    chunks: Vec<(String, Vec<u8>)>,
}

impl LuaRuntime {
    pub(crate) fn compile(files: &[std::path::PathBuf]) -> Result<CompiledLua, String> {
        let lua = Self::sandbox().map_err(|error| format!("regula Lua sandbox: {error}"))?;
        let prelude = lua
            .load(PRELUDE)
            .set_name("=regula prelude")
            .into_function()
            .map_err(|error| format!("regula Lua prelude: {error}"))?
            .dump(false);
        let mut chunks = Vec::with_capacity(files.len());
        for path in files {
            let source = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
            let name = path.display().to_string();
            let bytecode = lua
                .load(&source)
                .set_name(format!("@{name}"))
                .into_function()
                .map_err(|error| error.to_string())?
                .dump(false);
            chunks.push((name, bytecode));
        }
        Ok(CompiledLua { prelude, chunks })
    }

    pub(crate) fn load(files: &[std::path::PathBuf], limits: &LuaLimits) -> Result<Vec<LuaNorm>, String> {
        let lua = Self::sandbox().map_err(|error| format!("regula Lua sandbox: {error}"))?;
        let meter = Meter::install(&lua, limits).map_err(|error| format!("regula Lua limits: {error}"))?;
        let specs: Rc<RefCell<Vec<Spec>>> = Rc::new(RefCell::new(Vec::new()));
        install(&lua, &specs, None).map_err(|error| format!("regula Lua API: {error}"))?;
        lua.load(PRELUDE).set_name("=regula prelude").exec().map_err(|error| format!("regula Lua prelude: {error}"))?;
        Self::seal(&lua).map_err(|error| format!("regula Lua sandbox: {error}"))?;
        let mut owners: Vec<String> = Vec::new();
        for path in files {
            let source = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
            let name = path.display().to_string();
            let env = Self::file_environment(&lua).map_err(|error| format!("regula Lua sandbox: {error}"))?;
            let before = specs.borrow().len();
            let ran = meter.run(&lua, "", &name, || {
                lua.load(&source).set_name(format!("@{name}")).set_environment(env.clone()).exec()
            });
            match ran {
                Ok(result) => result.map_err(|error| error.to_string())?,
                Err(cause) => return Err(format!("{name}: {}", cause.describe())),
            }
            let declared = specs.borrow().len();
            if declared == before {
                return Err(format!("{name}: declares no norm; call regula.norm {{ id = ..., check = ... }}"));
            }
            owners.extend(std::iter::repeat_n(name, declared - before));
        }
        let runtime = Rc::new(Self { lua, meter, limits: limits.clone(), cache: RefCell::new(None) });
        let specs = std::mem::take(&mut *specs.borrow_mut());
        Ok(specs
            .into_iter()
            .zip(owners)
            .map(|(spec, file)| LuaNorm { runtime: Rc::clone(&runtime), spec, file, needs_index: Cell::new(false) })
            .collect())
    }

    pub(crate) fn load_worker(
        compiled: &CompiledLua,
        limits: &LuaLimits,
        known: &[WorkerLuaMeta],
    ) -> Result<Vec<LuaNorm>, String> {
        let lua = Self::sandbox().map_err(|error| format!("regula Lua sandbox: {error}"))?;
        let meter = Meter::install(&lua, limits).map_err(|error| format!("regula Lua limits: {error}"))?;
        let specs: Rc<RefCell<Vec<Spec>>> = Rc::new(RefCell::new(Vec::new()));
        let meta: HashMap<&'static str, WorkerLuaMeta> = known.iter().map(|&item| (item.id, item)).collect();
        install(&lua, &specs, Some(meta)).map_err(|error| format!("regula Lua API: {error}"))?;
        lua.load(&compiled.prelude)
            .set_name("=regula prelude")
            .exec()
            .map_err(|error| format!("regula Lua prelude: {error}"))?;
        Self::seal(&lua).map_err(|error| format!("regula Lua sandbox: {error}"))?;
        let mut owners: Vec<String> = Vec::new();
        for (name, bytecode) in &compiled.chunks {
            let env = Self::file_environment(&lua).map_err(|error| format!("regula Lua sandbox: {error}"))?;
            let before = specs.borrow().len();
            let ran = meter.run(&lua, "", name, || {
                lua.load(bytecode).set_name(format!("@{name}")).set_environment(env.clone()).exec()
            });
            match ran {
                Ok(result) => result.map_err(|error| error.to_string())?,
                Err(cause) => return Err(format!("{name}: {}", cause.describe())),
            }
            owners.extend(std::iter::repeat_n(name.clone(), specs.borrow().len() - before));
        }
        let runtime = Rc::new(Self { lua, meter, limits: limits.clone(), cache: RefCell::new(None) });
        let specs = std::mem::take(&mut *specs.borrow_mut());
        Ok(specs
            .into_iter()
            .zip(owners)
            .map(|(spec, file)| LuaNorm { runtime: Rc::clone(&runtime), spec, file, needs_index: Cell::new(false) })
            .collect())
    }

    fn sandbox() -> mlua::Result<Lua> {
        let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH | StdLib::OS;
        let lua = Lua::new_with(libs, LuaOptions::default())?;
        lua.load(
            r#"
            os = { clock = os.clock }
            dofile, loadfile = nil, nil
            local load = load
            _G.load = function(chunk, name, _, ...)
              return load(chunk, name, "t", ...)
            end
            "#,
        )
        .set_name("=regula sandbox")
        .exec()?;
        // Standard output carries the findings and the LSP stream.
        let print = lua.create_function(|lua, values: mlua::Variadic<mlua::Value>| {
            let tostring: mlua::Function = lua.globals().get("tostring")?;
            let mut line = String::new();
            for (at, value) in values.into_iter().enumerate() {
                if at > 0 {
                    line.push('\t');
                }
                let text: mlua::LuaString = tostring.call(value)?;
                line.push_str(&text.to_string_lossy());
            }
            eprintln!("{line}");
            Ok(())
        })?;
        lua.globals().set("print", print)?;
        Ok(lua)
    }

    fn seal(lua: &Lua) -> mlua::Result<()> {
        register_file_class(lua)?;
        lua.globals().get::<Table>("regula")?.raw_set("File", Value::Nil)?;
        lua.load(
            r#"
            local function frozen(name, library)
              return setmetatable({}, {
                __index = library,
                __newindex = function() error("`" .. name .. "` is shared by every norm and cannot be changed", 2) end,
                __pairs = function() return function(_, key) return next(library, key) end, nil, nil end,
                __metatable = false,
              })
            end
            for _, name in ipairs({ "string", "table", "math", "utf8", "coroutine", "os", "regula" }) do
              _G[name] = frozen(name, _G[name])
            end
            rawset = nil
            getmetatable("").__metatable = false
            setmetatable(_G, {
              __newindex = function(_, key) error("the global `" .. tostring(key) .. "` is shared by every norm and cannot be set", 2) end,
              __metatable = false,
            })
            "#,
        )
        .set_name("=regula sandbox")
        .exec()
    }

    fn file_environment(lua: &Lua) -> mlua::Result<Table> {
        let env = lua.create_table()?;
        let shared = lua.create_table()?;
        shared.set("__index", lua.globals())?;
        shared.set("__metatable", false)?;
        env.set_metatable(Some(shared))?;
        env.set("_G", env.clone())?;
        Ok(env)
    }

    fn file_table(&self, file: &SourceFile) -> mlua::Result<Table> {
        if let Some((known, table)) = &*self.cache.borrow()
            && *known == file.id
        {
            return Ok(table.clone());
        }
        let table = file_to_lua(&self.lua, file)?;
        *self.cache.borrow_mut() = Some((file.id, table.clone()));
        Ok(table)
    }
}

const DUMP: &str = r#"
local file, token_keys, decl_keys, param_keys = ...
local function show(value)
  if type(value) == "string" then
    return (string.format("%q", value):gsub("\\\n", "\\n"))
  elseif type(value) == "table" then
    local parts = {}
    for _, item in ipairs(value) do parts[#parts + 1] = show(item) end
    if #parts == 0 then return "{}" end
    return "{ " .. table.concat(parts, ", ") .. " }"
  end
  return tostring(value)
end
local out = { "path = " .. show(file.path), "has_errors = " .. show(file.has_errors), "roots = " .. show(file.roots) }
local function row(name, entry, keys)
  local parts = {}
  for _, key in ipairs(keys) do
    local value = entry[key]
    if value ~= nil then parts[#parts + 1] = key .. " = " .. show(value) end
  end
  out[#out + 1] = string.format("%s = { %s }", name, table.concat(parts, ", "))
end
for index, token in ipairs(file.tokens) do row(string.format("tokens[%d]", index), token, token_keys) end
for index, decl in ipairs(file.decls) do
  local name = string.format("decls[%d]", index)
  row(name, decl, decl_keys)
  local params = decl.params
  if params and #params == 0 then out[#out + 1] = name .. ".params = {}" end
  for position, param in ipairs(params or {}) do
    row(string.format("%s.params[%d]", name, position), param, param_keys)
  end
end
return table.concat(out, "\n") .. "\n"
"#;

pub(crate) fn dump(file: &SourceFile) -> Result<String, String> {
    let run = || -> mlua::Result<String> {
        let lua = Lua::new();
        install(&lua, &Rc::new(RefCell::new(Vec::new())), None)?;
        lua.load(PRELUDE).set_name("=regula prelude").exec()?;
        register_file_class(&lua)?;
        let table = file_to_lua(&lua, file)?;
        let mut token_keys: Vec<&str> = TOKEN_KEYS.iter().copied().filter(|key| *key != "index").collect();
        token_keys.splice(4..4, ["line", "column"]);
        let decl_keys: Vec<&str> = DECL_KEYS.iter().copied().filter(|key| *key != "index").collect();
        let dumper = lua.load(DUMP).set_name("=regula dump").into_function()?;
        lua.scope(|scope| {
            let loader = scope.create_function(|lua, arguments| load(lua, file, arguments))?;
            table.raw_set("_load", loader)?;
            let out = dumper.call::<String>((table.clone(), token_keys, decl_keys, PARAM_KEYS.to_vec()));
            table.raw_set("_load", Value::Nil)?;
            out
        })
    };
    run().map_err(|error| error.to_string())
}

fn install(
    lua: &Lua,
    specs: &Rc<RefCell<Vec<Spec>>>,
    worker_meta: Option<HashMap<&'static str, WorkerLuaMeta>>,
) -> mlua::Result<()> {
    let regula = lua.create_table()?;
    let registry = Rc::clone(specs);
    regula.set(
        "norm",
        lua.create_function(move |_, spec: Table| {
            let parsed = match &worker_meta {
                Some(known) => parse_spec_worker(&spec, known)?,
                None => parse_spec(&spec)?,
            };
            if registry.borrow().iter().any(|known| known.id == parsed.id) {
                return Err(mlua::Error::runtime(format!("norm {:?} is declared twice", parsed.id)));
            }
            registry.borrow_mut().push(parsed);
            Ok(())
        })?,
    )?;
    let patterns: Rc<RefCell<HashMap<String, Rc<Regex>>>> = Rc::new(RefCell::new(HashMap::new()));
    let cache = Rc::clone(&patterns);
    regula.set(
        "match",
        lua.create_function(move |_, (pattern, text): (String, String)| {
            Ok(compiled(&cache, &pattern)?.is_match(&text))
        })?,
    )?;
    let cache = Rc::clone(&patterns);
    regula.set(
        "find",
        lua.create_function(move |lua, (pattern, text): (String, String)| {
            let regex = compiled(&cache, &pattern)?;
            let Some(captures) = regex.captures(&text) else { return Ok(Value::Nil) };
            let groups = lua.create_table()?;
            for (index, group) in captures.iter().enumerate() {
                if let Some(group) = group {
                    groups.set(index, group.as_str())?;
                }
            }
            Ok(Value::Table(groups))
        })?,
    )?;
    lua.globals().set("regula", regula)?;
    Ok(())
}

const PATTERN_CACHE_LIMIT: usize = 256;
const PATTERN_SIZE_LIMIT: usize = 1 << 20;

fn compiled(cache: &Rc<RefCell<HashMap<String, Rc<Regex>>>>, pattern: &str) -> mlua::Result<Rc<Regex>> {
    if let Some(regex) = cache.borrow().get(pattern) {
        return Ok(Rc::clone(regex));
    }
    let regex = Rc::new(
        regex::RegexBuilder::new(pattern)
            .size_limit(PATTERN_SIZE_LIMIT)
            .build()
            .map_err(|error| mlua::Error::runtime(format!("invalid pattern {pattern:?}: {error}")))?,
    );
    let mut cache = cache.borrow_mut();
    if cache.len() >= PATTERN_CACHE_LIMIT {
        cache.clear();
    }
    cache.insert(pattern.to_string(), Rc::clone(&regex));
    Ok(regex)
}

fn parse_options(id: &str, table: Option<Table>) -> mlua::Result<Option<Vec<DeclaredOption>>> {
    let Some(table) = table else { return Ok(None) };
    let mut listed = Vec::with_capacity(table.raw_len());
    let mut typed = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        match pair? {
            (Value::Integer(_), Value::String(name)) => {
                listed.push(DeclaredOption { name: name.to_str()?.to_string(), kind: None });
            }
            (Value::String(name), Value::String(kind)) => {
                let (name, kind) = (name.to_str()?, kind.to_str()?);
                let kind = Kind::parse(&kind).ok_or_else(|| {
                    mlua::Error::runtime(format!("{id}: option {name} takes the type {OPTION_TYPES}, not {kind:?}"))
                })?;
                typed.push(DeclaredOption { name: name.to_string(), kind: Some(kind) });
            }
            _ => {
                return Err(mlua::Error::runtime(format!(
                    "{id}: options takes names, as {{ \"word\" }}, or names with types, as {{ word = \"string\" }}"
                )));
            }
        }
    }
    typed.sort_by(|left, right| left.name.cmp(&right.name));
    listed.extend(typed);
    Ok(Some(listed))
}

fn parse_spec_worker(spec: &Table, known: &HashMap<&'static str, WorkerLuaMeta>) -> mlua::Result<Spec> {
    let id_value: mlua::LuaString = spec.get("id").map_err(|_| mlua::Error::runtime("a norm needs an id string"))?;
    let id_str = id_value.to_str()?;
    let Some(&meta) = known.get(id_str.as_ref()) else {
        return parse_spec(spec);
    };
    let id = meta.id;
    let check: Function =
        spec.get("check").map_err(|_| mlua::Error::runtime(format!("{id}: a norm needs a check function")))?;
    let setup: Option<Function> = spec.get("setup")?;
    Ok(Spec {
        id,
        description: meta.description,
        known_problems: &[],
        references: &[],
        severity: meta.severity,
        autocorrect: meta.autocorrect,
        url: meta.url,
        group: meta.group,
        include: Vec::new(),
        options: None,
        setup,
        check,
        examples: Examples::default(),
    })
}

fn intern(text: String) -> &'static str {
    static TEXTS: std::sync::Mutex<Option<std::collections::HashSet<&'static str>>> = std::sync::Mutex::new(None);
    let mut texts = TEXTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let texts = texts.get_or_insert_with(std::collections::HashSet::new);
    if let Some(&known) = texts.get(text.as_str()) {
        return known;
    }
    let leaked: &'static str = text.leak();
    texts.insert(leaked);
    leaked
}

fn intern_list(texts: Vec<&'static str>) -> &'static [&'static str] {
    static LISTS: std::sync::Mutex<Option<std::collections::HashSet<&'static [&'static str]>>> =
        std::sync::Mutex::new(None);
    let mut lists = LISTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let lists = lists.get_or_insert_with(std::collections::HashSet::new);
    if let Some(&known) = lists.get(texts.as_slice()) {
        return known;
    }
    let leaked: &'static [&'static str] = texts.leak();
    lists.insert(leaked);
    leaked
}

fn parse_spec(spec: &Table) -> mlua::Result<Spec> {
    let id: String = spec.get("id").map_err(|_| mlua::Error::runtime("a norm needs an id string"))?;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return Err(mlua::Error::runtime(format!("norm id {id:?} takes lower-case letters, digits and hyphens")));
    }
    let description: Option<String> = spec.get("description")?;
    let texts = |key: &str| -> mlua::Result<&'static [&'static str]> {
        let texts: Vec<&'static str> =
            spec.get::<Option<Vec<String>>>(key)?.unwrap_or_default().into_iter().map(intern).collect();
        Ok(intern_list(texts))
    };
    let known_problems = texts("known_problems")?;
    let references = texts("references")?;
    let severity: Option<String> = spec.get("severity")?;
    let severity = match severity {
        None => Severity::Warning,
        Some(text) => Severity::parse_setting(&text)
            .ok_or_else(|| mlua::Error::runtime(format!("{id}: severity takes \"info\", \"warning\" or \"error\"")))?,
    };
    let options = parse_options(&id, spec.get::<Option<Table>>("options")?)?;
    let autocorrect: Option<String> = spec.get("autocorrect")?;
    let autocorrect = match autocorrect {
        None => Autocorrect::None,
        Some(text) => Autocorrect::parse(&text)
            .ok_or_else(|| mlua::Error::runtime(format!("{id}: autocorrect takes \"none\", \"safe\" or \"unsafe\"")))?,
    };
    let url: Option<String> = spec.get("url")?;
    let group = match spec.get::<Option<String>>("group")? {
        None => None,
        Some(text) => Some(Group::parse(&text).ok_or_else(|| {
            mlua::Error::runtime(format!("{id}: group takes one of {}, not {text:?}", Group::names()))
        })?),
    };
    let include: Option<Vec<String>> = spec.get("include")?;
    let check: Function =
        spec.get("check").map_err(|_| mlua::Error::runtime(format!("{id}: a norm needs a check function")))?;
    let setup: Option<Function> = spec.get("setup")?;
    let mut examples = Examples::default();
    if let Some(table) = spec.get::<Option<Table>>("examples")? {
        examples.valid = table.get::<Option<Vec<String>>>("valid")?.unwrap_or_default();
        examples.invalid = table.get::<Option<Vec<String>>>("invalid")?.unwrap_or_default();
        examples.path = table.get("path")?;
        if let Some(fixed) = table.get::<Option<Table>>("fixed")? {
            for pair in fixed.sequence_values::<Table>() {
                let pair = pair?;
                examples.fixed.push((pair.get(1)?, pair.get(2)?));
            }
        }
    }
    Ok(Spec {
        id: intern(id),
        description: intern(description.unwrap_or_default()),
        known_problems,
        references,
        severity,
        autocorrect,
        url: url.map(intern),
        group,
        include: include.unwrap_or_default(),
        options,
        setup,
        check,
        examples,
    })
}

fn register_file_class(lua: &Lua) -> mlua::Result<()> {
    lua.set_named_registry_value(FILE_CLASS, lua.globals().get::<Table>("regula")?.get::<Table>("File")?)
}

fn file_to_lua(lua: &Lua, file: &SourceFile) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.raw_set("path", file.path.as_str())?;
    table.raw_set("has_errors", file.has_errors())?;
    let class: Table = lua.named_registry_value(FILE_CLASS)?;
    table.set_metatable(Some(class))?;
    Ok(table)
}

fn load(lua: &Lua, file: &SourceFile, (key, first, second): (String, Value, Value)) -> mlua::Result<mlua::MultiValue> {
    let one = |value: Value| Ok(mlua::MultiValue::from_vec(vec![value]));
    match key.as_str() {
        "text" => one(Value::String(lua.create_string(&file.text)?)),
        "tokens" => one(Value::Table(tokens_to_lua(lua, file, false)?)),
        "comments" => one(Value::Table(tokens_to_lua(lua, file, true)?)),
        "decls" => one(Value::Table(decls_to_lua(lua, file, first)?)),
        "params" => one(Value::Table(params_to_lua(lua, file)?)),
        "roots" => one(Value::Table(lua.create_sequence_from(file.roots.iter().map(|root| root + 1))?)),
        "if_clauses" => one(Value::Table(if_clauses_to_lua(lua, file)?)),
        "interpolations" => one(Value::Table(interpolations_to_lua(lua, file)?)),
        "range" => {
            let number = |value: &Value| match value {
                Value::Integer(number) => Ok(*number as f64),
                Value::Number(number) => Ok(*number),
                _ => Err(mlua::Error::runtime("tokens_between takes two byte offsets")),
            };
            let (start, finish) = (number(&first)?, number(&second)?);
            let first = file.tokens.partition_point(|token| (token.start() as f64) < start);
            let last = file.tokens.partition_point(|token| (token.end() as f64) <= finish);
            Ok(mlua::MultiValue::from_vec(vec![Value::Integer(first as i64 + 1), Value::Integer(last as i64)]))
        }
        "token_at" => {
            let offset = match first {
                Value::Integer(number) => number as f64,
                Value::Number(number) => number,
                _ => return Err(mlua::Error::runtime("token_at takes a byte offset")),
            };
            let position = file.tokens.partition_point(|token| (token.end() as f64) <= offset);
            let Some(token) = file.tokens.get(position).filter(|token| (token.start() as f64) <= offset) else {
                return one(Value::Nil);
            };
            let index = Value::Integer(position as i64 + 1);
            let table = if matches!(second, Value::Boolean(true)) {
                Value::Table(token_to_lua(lua, file, position, token)?)
            } else {
                Value::Nil
            };
            Ok(mlua::MultiValue::from_vec(vec![index, table]))
        }
        "dotted_uses" => {
            let Value::String(path) = first else { return Err(mlua::Error::runtime("dotted_uses takes a path")) };
            one(Value::Table(dotted_uses(lua, file, &path.to_str()?, matches!(second, Value::Boolean(true)))?))
        }
        _ => one(Value::Nil),
    }
}

fn type_kind(
    lua: &Lua,
    index: Option<&crate::module::Index>,
    deferred: &Cell<bool>,
    name: Value,
) -> mlua::Result<mlua::MultiValue> {
    let Value::String(name) = name else { return Err(mlua::Error::runtime("type_kind takes a type name")) };
    let Some(index) = index else {
        deferred.set(true);
        return Err(mlua::Error::runtime("type_kind is answered once the declaration table is built"));
    };
    let kind = match index.type_kind(&name.to_str()?) {
        Some(kind) => Value::String(lua.create_string(kind)?),
        None => Value::Nil,
    };
    Ok(mlua::MultiValue::from_vec(vec![kind]))
}

fn if_clauses_to_lua(lua: &Lua, file: &SourceFile) -> mlua::Result<Table> {
    use crate::ifconfig::{ClauseKind, Comparison, Condition, ImportVersion, VersionCheck};
    let conditions = file.if_conditions();
    let syntax = &file.syntax;
    let text = |node: usize| &file.text[syntax.nodes[node].start as usize..syntax.nodes[node].end as usize];
    fn condition_to_lua<'f>(
        lua: &Lua,
        conditions: &crate::ifconfig::IfConditions,
        text: &dyn Fn(usize) -> &'f str,
        id: crate::ifconfig::ConditionId,
    ) -> mlua::Result<Table> {
        let table = lua.create_table_with_capacity(0, 3)?;
        let nested = |id| condition_to_lua(lua, conditions, text, id);
        match conditions.get(id) {
            Condition::Check { check, argument } => {
                table.raw_set("kind", check.name())?;
                table.raw_set("argument", text(argument))?;
            }
            Condition::CanImport { module, version } => {
                table.raw_set("kind", "canImport")?;
                table.raw_set("module", text(module))?;
                if let Some((label, value)) = version {
                    let label = match label {
                        ImportVersion::Version => "_version",
                        ImportVersion::UnderlyingVersion => "_underlyingVersion",
                    };
                    table.raw_set("version_label", label)?;
                    table.raw_set("version", text(value).trim_matches('"'))?;
                }
            }
            Condition::Version { check, comparison, version } => {
                table.raw_set("kind", if check == VersionCheck::Swift { "swift" } else { "compiler" })?;
                table.raw_set("comparison", if comparison == Comparison::AtLeast { ">=" } else { "<" })?;
                table.raw_set("version", text(version))?;
            }
            Condition::Flag(node) => {
                table.raw_set("kind", "flag")?;
                table.raw_set("name", text(node))?;
            }
            Condition::Literal(value) => {
                table.raw_set("kind", "literal")?;
                table.raw_set("value", value)?;
            }
            Condition::Not(operand) => {
                table.raw_set("kind", "not")?;
                table.raw_set("operand", nested(operand)?)?;
            }
            Condition::And(left, right) | Condition::Or(left, right) => {
                let kind = if matches!(conditions.get(id), Condition::And(..)) { "and" } else { "or" };
                table.raw_set("kind", kind)?;
                table.raw_set("left", nested(left)?)?;
                table.raw_set("right", nested(right)?)?;
            }
            Condition::Paren(inner) => {
                table.raw_set("kind", "paren")?;
                table.raw_set("inner", nested(inner)?)?;
            }
            Condition::Missing => table.raw_set("kind", "missing")?,
            Condition::Invalid(node) => {
                table.raw_set("kind", "invalid")?;
                table.raw_set("text", text(node))?;
            }
        }
        Ok(table)
    }
    let clauses = conditions.clauses();
    let found = lua.create_table_with_capacity(clauses.len(), 0)?;
    for (position, clause) in clauses.iter().enumerate() {
        let table = lua.create_table_with_capacity(0, 5)?;
        let kind = match clause.kind {
            ClauseKind::If => "if",
            ClauseKind::ElseIf => "elseif",
            ClauseKind::Else => "else",
        };
        table.raw_set("kind", kind)?;
        table.raw_set("start", syntax.nodes[clause.node].start)?;
        table.raw_set("finish", syntax.nodes[clause.node].end)?;
        let block = syntax.parent(clause.node).unwrap_or(clause.node);
        table.raw_set("block_start", syntax.nodes[block].start)?;
        if let Some(id) = clause.condition {
            table.raw_set("condition", condition_to_lua(lua, conditions, &text, id)?)?;
        }
        found.raw_seti(position + 1, table)?;
    }
    Ok(found)
}

fn dotted_uses(lua: &Lua, file: &SourceFile, path: &str, needs_call: bool) -> mlua::Result<Table> {
    let parts: Vec<&str> = path.split('.').filter(|part| !part.is_empty()).collect();
    let found = lua.create_table()?;
    if !parts.first().is_some_and(|&first| file.text.contains(first)) {
        return Ok(found);
    }
    let code = &file.code;
    let text = |position: usize| file.code_text(code[position]);
    let width = parts.len() * 2 - 1;
    let mut count = 0;
    for index in 0..(code.len() + 1).saturating_sub(width) {
        if index > 0 && text(index - 1) == "." {
            continue;
        }
        let matches = parts.iter().enumerate().all(|(offset, part)| {
            text(index + offset * 2) == *part && (offset == 0 || text(index + offset * 2 - 1) == ".")
        });
        if !matches || (needs_call && (index + width >= code.len() || text(index + width) != "(")) {
            continue;
        }
        let range = lua.create_table_with_capacity(0, 2)?;
        range.raw_set("start", file.code_token(code[index]).start())?;
        range.raw_set("finish", file.code_token(code[index + width - 1]).end())?;
        count += 1;
        found.raw_seti(count, range)?;
    }
    Ok(found)
}

pub(crate) const KIND_NAMES: [&str; 13] = [
    "ident",
    "raw_ident",
    "number",
    "string",
    "line_comment",
    "doc_line_comment",
    "block_comment",
    "doc_block_comment",
    "attribute",
    "pound",
    "punct",
    "operator",
    "regex",
];

fn kind_slot(kind: TokenKind) -> usize {
    match kind {
        TokenKind::Ident => 0,
        TokenKind::RawIdent => 1,
        TokenKind::Number => 2,
        TokenKind::String => 3,
        TokenKind::LineComment => 4,
        TokenKind::DocLineComment => 5,
        TokenKind::BlockComment => 6,
        TokenKind::DocBlockComment => 7,
        TokenKind::Attribute => 8,
        TokenKind::Pound => 9,
        TokenKind::Punct => 10,
        TokenKind::Operator => 11,
        TokenKind::Regex => 12,
    }
}

struct Positions {
    text: String,
    line_starts: Vec<u32>,
}

impl Positions {
    fn class(lua: &Lua, file: &SourceFile) -> mlua::Result<Table> {
        let positions = Self { text: file.text.clone(), line_starts: file.line_starts().to_vec() };
        let class = lua.create_table_with_capacity(0, 1)?;
        class.raw_set(
            "__index",
            lua.create_function(move |_, (token, key): (Table, mlua::LuaString)| {
                let start: usize = token.raw_get("start")?;
                Ok(positions.at(start, key.as_bytes().as_ref()))
            })?,
        )?;
        Ok(class)
    }

    fn at(&self, start: usize, key: &[u8]) -> Value {
        match key {
            b"line" => Value::Integer(line_of(&self.line_starts, start) as i64 + 1),
            b"column" => Value::Integer(column_of(&self.text, &self.line_starts, start) as i64 + 1),
            _ => Value::Nil,
        }
    }
}

fn line_of(line_starts: &[u32], start: usize) -> usize {
    match line_starts.binary_search_by_key(&start, |&offset| offset as usize) {
        Ok(line) => line,
        Err(line) => line - 1,
    }
}

fn column_of(text: &str, line_starts: &[u32], start: usize) -> usize {
    text.get(line_starts[line_of(line_starts, start)] as usize..start).map_or(0, |text| text.chars().count())
}

fn token_to_lua(lua: &Lua, file: &SourceFile, position: usize, token: &crate::syntax::Token) -> mlua::Result<Table> {
    let table = lua.create_table_with_capacity(0, TOKEN_KEYS.len() + 2)?;
    table.raw_set("index", position + 1)?;
    table.raw_set("kind", KIND_NAMES[kind_slot(token.kind)])?;
    table.raw_set("text", token.text(&file.text))?;
    table.raw_set("start", token.start())?;
    table.raw_set("finish", token.end())?;
    table.raw_set("first_on_line", token.first_on_line)?;
    table.raw_set("comment", token.is_comment())?;
    table.raw_set("line", line_of(file.line_starts(), token.start()) + 1)?;
    table.raw_set("column", column_of(&file.text, file.line_starts(), token.start()) + 1)?;
    Ok(table)
}

pub(crate) const TOKEN_KEYS: [&str; 7] = ["index", "kind", "text", "start", "finish", "first_on_line", "comment"];

const POSITION_KEYS: [&str; 2] = ["line", "column"];

#[expect(unsafe_code, reason = "building the token tables through the C API is several times faster than mlua's")]
fn tokens_to_lua(lua: &Lua, file: &SourceFile, comments_only: bool) -> mlua::Result<Table> {
    use mlua::ffi;
    let tokens = &file.tokens;
    let count = if comments_only { tokens.len() - file.code.len() } else { tokens.len() };
    let count = i32::try_from(count).map_err(|_| mlua::Error::runtime("too many tokens"))?;
    let class = if comments_only { Value::Nil } else { Value::Table(Positions::class(lua, file)?) };
    let text = file.text.as_str();
    let line_starts = file.line_starts();
    // SAFETY: the closure runs in protected mode on mlua's locked state. The metatable (nil for the comments,
    // which carry their position) is argument 1; the field names, the kind names and the position names follow
    // it at fixed slots, then the list and one token table with one key and value at a time, and the room for
    // all of it is checked first.
    unsafe {
        lua.exec_raw::<Table>(class, |state| {
            let keys = 2;
            let kinds = keys + TOKEN_KEYS.len() as i32;
            let places = kinds + KIND_NAMES.len() as i32;
            let names = TOKEN_KEYS.len() + KIND_NAMES.len() + POSITION_KEYS.len();
            ffi::luaL_checkstack(state, names as i32 + 6, c"regula tokens".as_ptr());
            for name in TOKEN_KEYS.iter().chain(&KIND_NAMES).chain(&POSITION_KEYS) {
                ffi::lua_pushlstring(state, name.as_ptr().cast(), name.len());
            }
            let fields = if comments_only { TOKEN_KEYS.len() + POSITION_KEYS.len() } else { TOKEN_KEYS.len() };
            ffi::lua_createtable(state, count, 0);
            let mut position: ffi::lua_Integer = 0;
            for (index, token) in tokens.iter().enumerate() {
                if comments_only && !token.is_comment() {
                    continue;
                }
                ffi::lua_createtable(state, 0, fields as i32);
                let set = |slot: i32, push: &dyn Fn()| {
                    ffi::lua_pushvalue(state, keys + slot);
                    push();
                    ffi::lua_rawset(state, -3);
                };
                set(0, &|| ffi::lua_pushinteger(state, index as ffi::lua_Integer + 1));
                set(1, &|| ffi::lua_pushvalue(state, kinds + kind_slot(token.kind) as i32));
                let piece = token.text(text);
                set(2, &|| {
                    ffi::lua_pushlstring(state, piece.as_ptr().cast(), piece.len());
                });
                set(3, &|| ffi::lua_pushinteger(state, token.start() as ffi::lua_Integer));
                set(4, &|| ffi::lua_pushinteger(state, token.end() as ffi::lua_Integer));
                set(5, &|| ffi::lua_pushboolean(state, i32::from(token.first_on_line)));
                set(6, &|| ffi::lua_pushboolean(state, i32::from(token.is_comment())));
                if comments_only {
                    let line = line_of(line_starts, token.start()) + 1;
                    let column = column_of(text, line_starts, token.start()) + 1;
                    ffi::lua_pushvalue(state, places);
                    ffi::lua_pushinteger(state, line as ffi::lua_Integer);
                    ffi::lua_rawset(state, -3);
                    ffi::lua_pushvalue(state, places + 1);
                    ffi::lua_pushinteger(state, column as ffi::lua_Integer);
                    ffi::lua_rawset(state, -3);
                } else {
                    ffi::lua_pushvalue(state, 1);
                    ffi::lua_setmetatable(state, -2);
                }
                position += 1;
                ffi::lua_rawseti(state, -2, position);
            }
            ffi::lua_replace(state, 1);
            ffi::lua_settop(state, 1);
        })
    }
}

pub(crate) const INTERPOLATION_KEYS: [&str; 4] = ["start", "finish", "parent", "tokens"];

fn interpolations_to_lua(lua: &Lua, file: &SourceFile) -> mlua::Result<Table> {
    let interpolations = file.interpolations();
    let found = lua.create_table_with_capacity(interpolations.len(), 0)?;
    if interpolations.is_empty() {
        return Ok(found);
    }
    let class = Positions::class(lua, file)?;
    let kinds: Vec<mlua::LuaString> =
        KIND_NAMES.iter().map(|name| lua.create_string(name)).collect::<mlua::Result<_>>()?;
    for (position, interpolation) in interpolations.iter().enumerate() {
        let tokens = lua.create_table_with_capacity(interpolation.tokens.len(), 0)?;
        for (index, token) in interpolation.tokens.iter().enumerate() {
            let table = lua.create_table_with_capacity(0, TOKEN_KEYS.len())?;
            table.raw_set("index", index + 1)?;
            table.raw_set("kind", &kinds[kind_slot(token.kind)])?;
            table.raw_set("text", token.text(&file.text))?;
            table.raw_set("start", token.start())?;
            table.raw_set("finish", token.end())?;
            table.raw_set("first_on_line", token.first_on_line)?;
            table.raw_set("comment", token.is_comment())?;
            table.set_metatable(Some(class.clone()))?;
            tokens.raw_seti(index + 1, table)?;
        }
        let table = lua.create_table_with_capacity(0, INTERPOLATION_KEYS.len())?;
        table.raw_set("start", interpolation.start)?;
        table.raw_set("finish", interpolation.end)?;
        if let Some(parent) = interpolation.parent {
            table.raw_set("parent", parent + 1)?;
        }
        table.raw_set("tokens", tokens)?;
        found.raw_seti(position + 1, table)?;
    }
    Ok(found)
}

pub(crate) const DECL_KEYS: [&str; 26] = [
    "index",
    "kind",
    "context",
    "name",
    "names",
    "modifiers",
    "attributes",
    "start",
    "finish",
    "line",
    "column",
    "keyword_start",
    "keyword_finish",
    "name_start",
    "name_finish",
    "body_start",
    "body_finish",
    "value_start",
    "value_finish",
    "parent",
    "children",
    "inherits",
    "type_annotation",
    "computed",
    "static",
    "private",
];

fn shared_empty(lua: &Lua) -> mlua::Result<Table> {
    const KEY: &str = "regula.empty";
    if let Ok(empty) = lua.named_registry_value::<Table>(KEY) {
        return Ok(empty);
    }
    let empty = lua.create_table()?;
    let guard = lua.create_table()?;
    guard.raw_set(
        "__newindex",
        lua.create_function(|_, ()| -> mlua::Result<()> {
            Err(mlua::Error::runtime("an empty list of a declaration is shared and read-only"))
        })?,
    )?;
    guard.raw_set("__metatable", false)?;
    empty.set_metatable(Some(guard))?;
    lua.set_named_registry_value(KEY, &empty)?;
    Ok(empty)
}

const fn decl_slot(name: &str) -> i32 {
    let mut at = 0;
    while at < DECL_KEYS.len() {
        let key = DECL_KEYS[at].as_bytes();
        let wanted = name.as_bytes();
        if key.len() == wanted.len() {
            let mut same = true;
            let mut byte = 0;
            while byte < key.len() {
                if key[byte] != wanted[byte] {
                    same = false;
                }
                byte += 1;
            }
            if same {
                return at as i32 + 3;
            }
        }
        at += 1;
    }
    panic!("unknown declaration key")
}

#[expect(unsafe_code, reason = "building the declaration tables through the C API is several times faster than mlua's")]
fn decls_to_lua<'f>(lua: &Lua, file: &'f SourceFile, class: Value) -> mlua::Result<Table> {
    use mlua::ffi;
    let count = i32::try_from(file.decls.len()).map_err(|_| mlua::Error::runtime("too many declarations"))?;
    let span = |index: usize| (file.tokens[index].start(), file.tokens[index].end());
    let empty = shared_empty(lua)?;
    let has_class = matches!(class, Value::Table(_));
    // SAFETY: the closure runs in protected mode on mlua's locked state. The shared empty list is argument 1,
    // the class of the declarations with parameters (or nil) is argument 2, the field names take slots 3 to 28,
    // then the list, one declaration, one key, at most one inner list and one value, with the room checked first.
    unsafe {
        lua.exec_raw::<Table>((empty, class), |state| {
            ffi::luaL_checkstack(state, DECL_KEYS.len() as i32 + 8, c"regula decls".as_ptr());
            for name in DECL_KEYS {
                ffi::lua_pushlstring(state, name.as_ptr().cast(), name.len());
            }
            let push_text = |text: &str| {
                ffi::lua_pushlstring(state, text.as_ptr().cast(), text.len());
            };
            let set = |slot: i32, push: &dyn Fn()| {
                ffi::lua_pushvalue(state, slot);
                push();
                ffi::lua_rawset(state, -3);
            };
            let number =
                |slot: i32, value: usize| set(slot, &|| ffi::lua_pushinteger(state, value as ffi::lua_Integer));
            let text = |slot: i32, value: Option<&str>| {
                if let Some(value) = value {
                    set(slot, &|| push_text(value));
                }
            };
            let flag = |slot: i32, value: bool| set(slot, &|| ffi::lua_pushboolean(state, i32::from(value)));
            let texts = |slot: i32, count: usize, value: &dyn Fn(usize) -> &'f str| {
                set(slot, &|| {
                    if count == 0 {
                        ffi::lua_pushvalue(state, 1);
                        return;
                    }
                    ffi::lua_createtable(state, count as i32, 0);
                    for position in 0..count {
                        push_text(value(position));
                        ffi::lua_rawseti(state, -2, position as ffi::lua_Integer + 1);
                    }
                });
            };
            ffi::lua_createtable(state, count, 0);
            for (index, decl) in file.decls.iter().enumerate() {
                ffi::lua_createtable(state, 0, DECL_KEYS.len() as i32);
                let start = file.decl_start(decl);
                let (line, column) = file.position(start);
                number(const { decl_slot("index") }, index + 1);
                text(const { decl_slot("kind") }, Some(decl.kind.keyword()));
                text(const { decl_slot("context") }, Some(decl.context.name()));
                text(const { decl_slot("name") }, decl.name.as_deref());
                texts(const { decl_slot("names") }, decl.names.len(), &|at| decl.names[at].as_str());
                texts(const { decl_slot("modifiers") }, decl.modifiers.len(), &|at| decl.modifiers[at].as_str());
                texts(const { decl_slot("attributes") }, decl.attributes.len(), &|at| {
                    decl.attributes[at].name.as_str()
                });
                number(const { decl_slot("start") }, start);
                number(const { decl_slot("finish") }, file.decl_end(decl));
                number(const { decl_slot("line") }, line);
                number(const { decl_slot("column") }, column);
                number(const { decl_slot("keyword_start") }, span(decl.keyword).0);
                number(const { decl_slot("keyword_finish") }, span(decl.keyword).1);
                if let Some(token) = decl.name_token {
                    number(const { decl_slot("name_start") }, span(token).0);
                    number(const { decl_slot("name_finish") }, span(token).1);
                }
                if let Some((open, close)) = decl.body {
                    number(const { decl_slot("body_start") }, span(open).0);
                    number(const { decl_slot("body_finish") }, span(close).1);
                }
                if let Some((first, last)) = decl.value {
                    number(const { decl_slot("value_start") }, span(first).0);
                    number(const { decl_slot("value_finish") }, span(last).1);
                }
                if let Some(parent) = decl.parent {
                    number(const { decl_slot("parent") }, parent + 1);
                }
                set(const { decl_slot("children") }, &|| {
                    if decl.children.is_empty() {
                        ffi::lua_pushvalue(state, 1);
                        return;
                    }
                    ffi::lua_createtable(state, decl.children.len() as i32, 0);
                    for (position, child) in decl.children.iter().enumerate() {
                        ffi::lua_pushinteger(state, *child as ffi::lua_Integer + 1);
                        ffi::lua_rawseti(state, -2, position as ffi::lua_Integer + 1);
                    }
                });
                text(const { decl_slot("inherits") }, decl.inherits.as_deref());
                text(const { decl_slot("type_annotation") }, decl.type_annotation.as_deref());
                flag(const { decl_slot("computed") }, decl.computed);
                flag(const { decl_slot("static") }, decl.is_static());
                flag(const { decl_slot("private") }, decl.is_private());
                if has_class && takes_parameters(decl.kind) {
                    ffi::lua_pushvalue(state, 2);
                    ffi::lua_setmetatable(state, -2);
                }
                ffi::lua_rawseti(state, -2, index as ffi::lua_Integer + 1);
            }
            ffi::lua_replace(state, 1);
            ffi::lua_settop(state, 1);
        })
    }
}

fn takes_parameters(kind: DeclKind) -> bool {
    matches!(kind, DeclKind::Func | DeclKind::Init | DeclKind::Subscript | DeclKind::Macro | DeclKind::Case)
}

pub(crate) const PARAM_KEYS: [&str; 10] = [
    "label",
    "name",
    "type_annotation",
    "default_start",
    "default_finish",
    "start",
    "finish",
    "variadic",
    "inout",
    "element",
];

const PARAMETER_SPECIFIERS: [&str; 8] =
    ["inout", "borrowing", "consuming", "isolated", "sending", "_const", "__shared", "__owned"];

fn params_to_lua(lua: &Lua, file: &SourceFile) -> mlua::Result<Table> {
    use crate::swiftparse::parser::DeclKind as PortKind;
    let syntax = &file.syntax;
    let (code, text) = (&file.code, file.text.as_str());
    let found = lua.create_table()?;
    let empty = shared_empty(lua)?;
    let mut owners: Vec<(usize, usize)> = Vec::new();
    for (index, decl) in file.decls.iter().enumerate() {
        if takes_parameters(decl.kind) {
            found.raw_seti(index + 1, &empty)?;
            owners.push((file.decl_start(decl), index));
        }
    }
    owners.sort_unstable();
    let code_from = |offset: usize| code.partition_point(|&index| file.code_token(index).start() < offset);
    let token = |position: usize| file.code_token(code[position]);
    let token_text = |position: usize| file.code_text(code[position]);
    for clause in syntax.of_kind(NodeKind::ParameterClause) {
        let Some(mut owner) = syntax.parent(clause) else { continue };
        let mut element = None;
        match syntax.kind(owner) {
            NodeKind::FunctionSignature => {
                let Some(decl) = syntax.parent(owner) else { continue };
                owner = decl;
            }
            NodeKind::EnumCaseElement => {
                let Some(decl) = syntax.parent(owner) else { continue };
                let mut elements =
                    syntax.children(decl).into_iter().filter(|&child| syntax.kind(child) == NodeKind::EnumCaseElement);
                element = elements.position(|child| child == owner).map(|position| position + 1);
                owner = decl;
            }
            _ => {}
        }
        if !matches!(
            syntax.kind(owner),
            NodeKind::Decl(PortKind::Func | PortKind::Init | PortKind::Subscript | PortKind::Macro | PortKind::Case)
        ) {
            continue;
        }
        let start = syntax.nodes[owner].start as usize;
        let at = owners.partition_point(|&(offset, _)| offset < start);
        let Some(&(offset, index)) = owners.get(at) else { continue };
        if offset != start {
            continue;
        }
        let parameters: Vec<usize> =
            syntax.children(clause).into_iter().filter(|&child| syntax.kind(child) == NodeKind::Parameter).collect();
        let earlier: Table = found.raw_get(index + 1)?;
        let (list, before) = if earlier.to_pointer() == empty.to_pointer() {
            (lua.create_table_with_capacity(parameters.len(), 0)?, 0)
        } else {
            let before = earlier.raw_len();
            (earlier, before)
        };
        for (position, &parameter) in parameters.iter().enumerate() {
            let node = syntax.nodes[parameter];
            let (node_start, node_end) = (node.start as usize, node.end as usize);
            let children = syntax.children(parameter);
            let head = children
                .iter()
                .take_while(|&child| syntax.kind(child) == NodeKind::Attribute)
                .last()
                .map_or(node_start, |child| syntax.nodes[child].end as usize);
            let initializer = children
                .iter()
                .find(|&child| syntax.kind(child) == NodeKind::InitializerClause)
                .map(|child| syntax.nodes[child]);
            let type_end = initializer.map_or(node_end, |clause| clause.start as usize);
            let mut cursor = code_from(head);
            let mut names = Vec::new();
            let mut colon = false;
            while cursor < code.len() && token(cursor).start() < type_end {
                let token = token(cursor);
                if token_text(cursor) == ":" {
                    colon = true;
                    cursor += 1;
                    break;
                }
                if !matches!(token.kind, TokenKind::Ident | TokenKind::RawIdent) {
                    break;
                }
                names.push(cursor);
                cursor += 1;
            }
            if !colon {
                names.clear();
                cursor = code_from(head);
            }
            while let Some(&first) = names.first() {
                let skipped = match token_text(first) {
                    "inout" => true,
                    "__shared" | "__owned" => names.len() > 1,
                    _ => false,
                };
                if !skipped {
                    break;
                }
                names.remove(0);
            }
            let table = lua.create_table_with_capacity(0, PARAM_KEYS.len())?;
            match names.as_slice() {
                [] => {}
                [name] => table.raw_set("name", token_text(*name))?,
                [label, name, ..] => {
                    table.raw_set("label", token_text(*label))?;
                    table.raw_set("name", token_text(*name))?;
                }
            }
            let type_first = cursor;
            let mut type_last = code_from(type_end);
            let mut variadic = false;
            if type_last > type_first && token_text(type_last - 1) == "..." {
                variadic = true;
                type_last -= 1;
            }
            if type_last > type_first {
                let annotation = &text[token(type_first).start()..token(type_last - 1).end()];
                table.raw_set("type_annotation", annotation)?;
            }
            let mut inout = false;
            let mut scan = type_first;
            while scan < type_last {
                let piece = token_text(scan);
                if token(scan).kind == TokenKind::Attribute {
                    scan += 1;
                    if scan < type_last && token_text(scan) == "(" {
                        let close = (scan..type_last).find(|&inner| token_text(inner) == ")");
                        scan = close.map_or(type_last, |close| close + 1);
                    }
                } else if PARAMETER_SPECIFIERS.contains(&piece) {
                    inout |= piece == "inout";
                    scan += 1;
                } else {
                    break;
                }
            }
            if let Some(clause) = initializer {
                let value = code_from(clause.start as usize) + 1;
                if value < code.len() && token(value).end() <= clause.end as usize {
                    table.raw_set("default_start", token(value).start())?;
                    table.raw_set("default_finish", clause.end)?;
                }
            }
            table.raw_set("start", node_start)?;
            table.raw_set("finish", node_end)?;
            table.raw_set("variadic", variadic)?;
            table.raw_set("inout", inout)?;
            if let Some(element) = element {
                table.raw_set("element", element)?;
            }
            list.raw_seti(before + position + 1, table)?;
        }
        found.raw_seti(index + 1, list)?;
    }
    Ok(found)
}

fn options_to_lua(lua: &Lua, options: &Options) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (key, value) in &options.values {
        table.set(key.as_str(), toml_to_lua(lua, value)?)?;
    }
    Ok(table)
}

fn toml_to_lua(lua: &Lua, value: &toml::Value) -> mlua::Result<Value> {
    Ok(match value {
        toml::Value::String(text) => Value::String(lua.create_string(text)?),
        toml::Value::Integer(number) => Value::Integer(*number),
        toml::Value::Float(number) => Value::Number(*number),
        toml::Value::Boolean(flag) => Value::Boolean(*flag),
        toml::Value::Datetime(datetime) => Value::String(lua.create_string(datetime.to_string())?),
        toml::Value::Array(items) => {
            let table = lua.create_table()?;
            for (index, item) in items.iter().enumerate() {
                table.set(index + 1, toml_to_lua(lua, item)?)?;
            }
            Value::Table(table)
        }
        toml::Value::Table(entries) => {
            let table = lua.create_table()?;
            for (key, item) in entries {
                table.set(key.as_str(), toml_to_lua(lua, item)?)?;
            }
            Value::Table(table)
        }
    })
}

fn read_report(arguments: &Table) -> mlua::Result<(usize, usize, String, Vec<Edit>)> {
    let (mut start, mut finish): (Option<usize>, Option<usize>) = (arguments.get("start")?, arguments.get("finish")?);
    if let Some(node) = arguments.get::<Option<Table>>("node")? {
        start = start.or(node.get("start")?);
        finish = finish.or(node.get("finish")?);
    }
    let start = start.ok_or_else(|| mlua::Error::runtime("report needs node, or start and finish"))?;
    let finish = finish.unwrap_or(start);
    let message: String =
        arguments.get::<Option<String>>("message")?.ok_or_else(|| mlua::Error::runtime("report needs a message"))?;
    let mut edits = Vec::new();
    if let Some(fix) = arguments.get::<Option<Table>>("fix")? {
        let single: Option<usize> = fix.get("start")?;
        let list: Vec<Table> =
            if single.is_some() { vec![fix] } else { fix.sequence_values::<Table>().collect::<mlua::Result<_>>()? };
        for edit in list {
            let edit_start: usize = edit.get("start")?;
            let edit_finish: usize = edit.get::<Option<usize>>("finish")?.unwrap_or(edit_start);
            let text: String = edit.get::<Option<String>>("text")?.unwrap_or_default();
            edits.push(Edit { start: edit_start, end: edit_finish, text });
        }
    }
    Ok((start, finish, message, edits))
}

fn usable_offsets(text: &str, finding: &Finding) -> Result<(), String> {
    let split = |offset: usize| !text.is_char_boundary(offset);
    if split(finding.start) || split(finding.end) {
        return Err(format!("{}..{} splits a character", finding.start, finding.end));
    }
    let mut edits: Vec<&Edit> = finding.fix.iter().collect();
    edits.sort_by_key(|edit| (edit.start, edit.end));
    for (index, edit) in edits.iter().enumerate() {
        if split(edit.start) || split(edit.end) {
            return Err(format!("the fix {}..{} splits a character", edit.start, edit.end));
        }
        if let Some(next) = edits.get(index + 1)
            && next.start < edit.end
        {
            return Err(format!("the fixes {}..{} and {}..{} overlap", edit.start, edit.end, next.start, next.end));
        }
    }
    Ok(())
}

impl Norm for LuaNorm {
    fn id(&self) -> &'static str {
        self.spec.id
    }
    fn description(&self) -> &'static str {
        self.spec.description
    }
    fn known_problems(&self) -> &'static [&'static str] {
        self.spec.known_problems
    }
    fn references(&self) -> &'static [&'static str] {
        self.spec.references
    }
    fn url(&self) -> Option<&'static str> {
        self.spec.url
    }
    fn group(&self) -> Option<Group> {
        self.spec.group
    }
    fn profile(&self) -> Profile {
        Profile::Lua
    }
    fn default_severity(&self) -> Severity {
        self.spec.severity
    }
    fn autocorrect(&self) -> Autocorrect {
        self.spec.autocorrect
    }
    fn default_include(&self) -> Vec<String> {
        self.spec.include.clone()
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let lua = &self.runtime.lua;
        let id = self.spec.id;
        if self.runtime.limits.is_left_out(id) {
            return Ok(());
        }
        if reporter.index.is_none() && self.needs_index.get() {
            reporter.deferred = true;
            return Ok(());
        }
        let stopped: Cell<Option<Cause>> = Cell::new(None);
        let index = reporter.index;
        let deferred = Cell::new(false);
        let local;
        let state: Option<&SetupState> = match &self.spec.setup {
            None => None,
            Some(setup) => Some(match reporter.prepared {
                Some(slot) => slot
                    .0
                    .get_or_init(|| Box::new(self.build_setup(setup, options)))
                    .downcast_ref::<SetupState>()
                    .ok_or_else(|| format!("{id}: the prepared state is not a Lua state"))?,
                None => {
                    local = self.build_setup(setup, options);
                    &local
                }
            }),
        };
        let ready = match state {
            None => None,
            Some(SetupState::Ready(value)) => Some(value),
            Some(SetupState::Failed(message)) => return Err(format!("{id}: setup: {message}")),
            Some(SetupState::Stopped(cause)) => {
                self.runtime.limits.record(id, &file.path, *cause);
                return Ok(());
            }
        };
        let run = || -> mlua::Result<Vec<Finding>> {
            let table = self.runtime.file_table(file)?;
            let found: Rc<RefCell<Vec<Finding>>> = Rc::new(RefCell::new(Vec::new()));
            let sink = Rc::clone(&found);
            let norm = id;
            let severity = reporter.severity;
            let length = file.text.len();
            let report = lua.create_function(move |_, (_file, arguments): (Value, Table)| {
                let (start, finish, message, fix) = read_report(&arguments)?;
                let in_bounds = start <= finish
                    && finish <= length
                    && fix.iter().all(|edit| edit.start <= edit.end && edit.end <= length);
                if !in_bounds {
                    return Err(mlua::Error::runtime(format!(
                        "report: offsets outside the file ({start}..{finish}, length {length})"
                    )));
                }
                sink.borrow_mut().push(Finding {
                    norm: norm.to_string(),
                    severity,
                    start,
                    end: finish,
                    message,
                    fix,
                    measured: Vec::new(),
                    unless: None,
                });
                Ok(())
            })?;
            table.raw_set("report", report)?;
            let options = options_to_lua(lua, options)?;
            let result = lua.scope(|scope| {
                let loader = scope.create_function(|lua, (key, first, second): (String, Value, Value)| {
                    if key == "type_kind" {
                        return type_kind(lua, index, &deferred, first);
                    }
                    load(lua, file, (key, first, second))
                })?;
                table.raw_set("_load", loader)?;
                let called = self.runtime.meter.run(lua, id, &file.path, || match ready {
                    Some(state) => self.spec.check.call::<()>((table.clone(), options, state.clone())),
                    None => self.spec.check.call::<()>((table.clone(), options)),
                });
                table.raw_set("_load", Value::Nil)?;
                match called {
                    Ok(result) => result,
                    Err(cause) => {
                        stopped.set(Some(cause));
                        Ok(())
                    }
                }
            });
            table.raw_set("report", Value::Nil)?;
            result?;
            let findings = std::mem::take(&mut *found.borrow_mut());
            Ok(findings)
        };
        let ran = run();
        if deferred.get() {
            self.needs_index.set(true);
            reporter.deferred = true;
            return Ok(());
        }
        let findings = ran.map_err(|error| format!("{id}: {error}"))?;
        if let Some(cause) = stopped.take() {
            self.runtime.limits.record(id, &file.path, cause);
            return Ok(());
        }
        for finding in &findings {
            usable_offsets(&file.text, finding).map_err(|error| format!("{id}: report: {error}"))?;
        }
        reporter.findings.extend(findings);
        Ok(())
    }
    fn declared_options(&self) -> Option<Vec<DeclaredOption>> {
        self.spec.options.clone()
    }
    fn examples(&self) -> Examples {
        self.spec.examples.clone()
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::limits::MIB;
    use std::time::{Duration, Instant};

    const AGREEMENT: &str = r#"
local function old_between(file, start, finish, code_only)
  local found = {}
  for _, token in ipairs(file.tokens) do
    if token.start >= start and token.finish <= finish and not (code_only and token.comment) then found[#found + 1] = token end
  end
  return found
end

local function old_dotted(file, path, needs_call)
  local parts = {}
  for part in path:gmatch("[^.]+") do parts[#parts + 1] = part end
  local code, found, width = file:code_tokens(), {}, #parts * 2 - 1
  for index = 1, #code - width + 1 do
    local matches = index == 1 or code[index - 1].text ~= "."
    for offset = 1, #parts do
      if code[index + (offset - 1) * 2].text ~= parts[offset] then matches = false end
      if offset > 1 and code[index + (offset - 1) * 2 - 1].text ~= "." then matches = false end
    end
    if matches and needs_call then
      local after = code[index + width]
      matches = after ~= nil and after.text == "("
    end
    if matches then found[#found + 1] = { start = code[index].start, finish = code[index + width - 1].finish } end
  end
  return found
end

local function same(a, b)
  if #a ~= #b then return false end
  for index = 1, #a do
    if a[index].start ~= b[index].start or a[index].finish ~= b[index].finish then return false end
  end
  return true
end

regula.norm {
  id = "agreement",
  check = function(file)
    local function fail(message) file:report { start = 0, finish = 0, message = message } end
    local comments = file:comments()
    local old_comments = {}
    for _, token in ipairs(file.tokens) do if token.comment then old_comments[#old_comments + 1] = token end end
    if not same(comments, old_comments) or #comments == 0 then fail("comments") end
    for index, comment in ipairs(comments) do
      local token = old_comments[index]
      for _, key in ipairs { "index", "kind", "text", "first_on_line", "comment", "line", "column" } do
        if comment[key] ~= token[key] then fail("comment " .. index .. " " .. key) end
      end
    end
    local length = #file.text
    for start = 0, length, 3 do
      for finish = start, length, 5 do
        if not same(file:tokens_between(start, finish), old_between(file, start, finish, false)) then fail("tokens_between " .. start .. " " .. finish) end
        if not same(file:code_tokens_between(start, finish), old_between(file, start, finish, true)) then fail("code_tokens_between " .. start .. " " .. finish) end
      end
    end
    for _, path in ipairs { "Timer", "Timer.scheduledTimer", "a.b", "DispatchQueue.main.async", "x" } do
      for _, call in ipairs { true, false } do
        if not same(file:dotted_uses(path, call), old_dotted(file, path, call)) then fail("dotted_uses " .. path) end
      end
    end
    for index, token in ipairs(file.tokens) do
      local line, line_start = 1, 0
      for position = 1, token.start do
        if file.text:byte(position) == 10 then line, line_start = line + 1, position end
      end
      local column = utf8.len(file.text:sub(line_start + 1, token.start)) + 1
      if token.index ~= index or token.line ~= line or token.column ~= column then fail("position of token " .. index) end
    end
  end,
}
"#;

    fn run_norm(name: &str, norm: &str, source: &str) -> Result<Vec<String>, String> {
        run_limited(name, norm, source, &LuaLimits::default())
    }

    #[test]
    fn lineStartAndLineEnd_WithEveryKindOfLineBreak_FindTheLineAroundAnOffset() {
        let norm = "regula.norm { id = \"lines\", check = function(file) for _, offset in ipairs({ 0, 3, 5, 7, 9 }) do file:report { start = file:line_start(offset), finish = file:line_end(offset), message = tostring(offset) } end end }";

        let found = run_norm("lines", norm, "a\nb\r\nc\rd\n").unwrap();

        assert_eq!(found, ["0..2 0", "2..5 3", "5..7 5", "7..9 7", "9..9 9"]);
    }

    fn small(timeout: f64, mebibytes: usize) -> LuaLimits {
        LuaLimits::new(Some(Duration::from_secs_f64(timeout)), Some(mebibytes * MIB)).unwatched()
    }

    fn run_limited(name: &str, norm: &str, source: &str, limits: &LuaLimits) -> Result<Vec<String>, String> {
        let directory = std::env::temp_dir().join(format!("regula-lua-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(&path, norm).unwrap();
        let norms = LuaRuntime::load(&[path], limits)?;
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(norms[0].id(), Severity::Warning);
        norms[0].check(&file, &Options::default(), &mut reporter)?;
        Ok(reporter
            .findings
            .iter()
            .map(|finding| format!("{}..{} {}", finding.start, finding.end, finding.message))
            .collect())
    }

    const KINDS: &str = r#"
regula.norm {
  id = "kinds",
  check = function(file)
    for _, decl in ipairs(file.decls) do
      for _, param in ipairs(decl.params or {}) do
        file:report { start = param.start, finish = param.start, message = param.name .. " " .. tostring(file:type_kind(param.type_annotation)) }
      end
    end
  end,
}
"#;

    const CAUGHT: &str = r#"
regula.norm {
  id = "caught",
  check = function(file)
    local ok = pcall(function() return file:type_kind("Store") end)
    file:report { start = 0, finish = 0, message = tostring(ok) }
  end,
}
"#;

    fn kinds_of(name: &str, norm: &str, source: &str, index: Option<&crate::module::Index>) -> (bool, Vec<String>) {
        let directory = std::env::temp_dir().join(format!("regula-lua-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(&path, norm).unwrap();
        let norms = LuaRuntime::load(&[path], &LuaLimits::default()).unwrap();
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(norms[0].id(), Severity::Warning);
        reporter.index = index;
        norms[0].check(&file, &Options::default(), &mut reporter).unwrap();
        (reporter.deferred, reporter.findings.into_iter().map(|finding| finding.message).collect())
    }

    const MODEL: &str = "struct Model {\n  init(loader: Loading, store: Store?, center: NotificationCenter = .default, \
                         count: Int, kind: Kind, boxed: Box<Store>, any: any Loading, missing: Missing) {}\n}\n";

    const SETUP: &str = r#"
local built = 0
regula.norm {
  id = "with-setup",
  options = { word = "string" },
  setup = function(options)
    built = built + 1
    return { word = options.word, built = built }
  end,
  check = function(file, options, state)
    file:report { start = 0, finish = 0, message = tostring(state.word) .. ":" .. state.built }
  end,
}
"#;

    fn setup_findings(options: Options, files: usize) -> Vec<String> {
        let directory = std::env::temp_dir().join(format!("regula-lua-setup-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(&path, SETUP).unwrap();
        let norms = LuaRuntime::load(&[path], &LuaLimits::default()).unwrap();
        let prepared = crate::norm::Prepared::default();
        let mut found = Vec::new();
        for _ in 0..files {
            let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());
            let mut reporter = Reporter::new(norms[0].id(), Severity::Warning);
            reporter.prepared = Some(&prepared);
            norms[0].check(&file, &options, &mut reporter).unwrap();
            found.extend(reporter.findings.into_iter().map(|finding| finding.message));
        }
        let cloned = prepared.clone();
        let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());
        let mut reporter = Reporter::new(norms[0].id(), Severity::Warning);
        reporter.prepared = Some(&cloned);
        norms[0].check(&file, &options, &mut reporter).unwrap();
        found.extend(reporter.findings.into_iter().map(|finding| finding.message));
        found
    }

    #[test]
    fn setup_ManyFilesOneSettings_RunsOncePassesTheResultAndRebuildsForAClone() {
        let mut options = Options::default();
        options.values.insert("word".to_string(), toml::Value::String("a".to_string()));

        let found = setup_findings(options, 3);

        assert_eq!(found, ["a:1", "a:1", "a:1", "a:2"]);
    }

    #[test]
    fn setup_WithoutAPreparedSlot_BuildsForEveryCheck() {
        let directory = std::env::temp_dir().join(format!("regula-lua-setup-bare-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(&path, SETUP).unwrap();
        let norms = LuaRuntime::load(&[path], &LuaLimits::default()).unwrap();
        let mut found = Vec::new();
        for _ in 0..2 {
            let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());
            let mut reporter = Reporter::new(norms[0].id(), Severity::Warning);
            norms[0].check(&file, &Options::default(), &mut reporter).unwrap();
            found.extend(reporter.findings.into_iter().map(|finding| finding.message));
        }

        assert_eq!(found, ["nil:1", "nil:2"]);
    }

    #[test]
    fn typeKind_BeforeTheDeclarationTableIsBuilt_DefersTheCheckWithoutFindings() {
        let (deferred, found) = kinds_of("kinds-early", KINDS, MODEL, None);

        assert!(deferred);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn typeKind_CaughtByTheNormBeforeTheTableIsBuilt_StillDefersTheCheck() {
        let (deferred, found) = kinds_of("kinds-caught", CAUGHT, "let a = 1\n", None);

        assert!(deferred);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn typeKind_WithTheDeclarationTable_AnswersFromTheRunAndTheSdk() {
        let files = [
            SourceFile::parse("A.swift", MODEL.to_string()),
            SourceFile::parse(
                "B.swift",
                "protocol Loading {}\nfinal class Store {}\nenum Kind { case a }\n".to_string(),
            ),
            SourceFile::parse("C.swift", "struct Box<T> {}\n".to_string()),
        ];
        let mut index = crate::module::Index::build(files.iter().map(crate::module::Declared::of));
        index.place(Vec::new(), |_| 0);
        index.read_sdk(Some(std::sync::Arc::new(crate::sdk::Facts::known_types(
            &[],
            &[],
            &["Int"],
            &["NotificationCenter"],
        ))));

        let (deferred, found) = kinds_of("kinds-late", KINDS, MODEL, Some(&index));

        assert!(!deferred);
        assert_eq!(
            found,
            [
                "loader protocol",
                "store class",
                "center class",
                "count struct",
                "kind enum",
                "boxed struct",
                "any nil",
                "missing nil"
            ]
        );
    }

    #[test]
    fn typeKind_WithProjectHeadersAndSdkCStructs_AnswersTheirKinds() {
        let source =
            "struct Model {\n  init(point: CGPoint, time: timeval, widget: Widget, delegate: WidgetDelegate) {}\n}\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let header = crate::module::Declared::of_header(
            b"@protocol WidgetDelegate <NSObject>\n@end\n@interface Widget : NSObject\n@end\n",
            &mut Vec::new(),
            &mut Vec::new(),
        );
        let mut index = crate::module::Index::build([crate::module::Declared::of(&file)].into_iter().chain(header));
        index.place(Vec::new(), |_| 0);
        index.read_sdk(Some(std::sync::Arc::new(
            crate::sdk::Facts::known_types(&[], &[], &[], &[]).with_structs(&["CGPoint", "timeval"]),
        )));

        let (deferred, found) = kinds_of("kinds-c", KINDS, source, Some(&index));

        assert!(!deferred);
        assert_eq!(found, ["point struct", "time struct", "widget class", "delegate protocol"]);
    }

    #[test]
    fn helpers_WithEdgeArguments_ReturnWithoutRaising() {
        let norm = r#"
regula.norm {
  id = "edges",
  check = function(file)
    local function count(list) return tostring(#list) end
    local seen = {}
    for _, path in ipairs { "", ".", "..", "a.", ".a", "a..b", "Timer" } do
      seen[#seen + 1] = path .. "=" .. count(file:dotted_uses(path, false)) .. "/" .. count(file:dotted_uses(path, true))
    end
    seen[#seen + 1] = "between=" .. count(file:tokens_between(0, #file.text)) .. "," .. count(file:tokens_between(#file.text, 0)) .. "," .. count(file:tokens_between(-5, 10 ^ 9))
    seen[#seen + 1] = "lines=" .. file:line_start(0) .. "," .. file:line_start(#file.text + 10) .. "," .. file:line_end(0) .. "," .. file:line_end(#file.text + 10)
    file:report { start = 0, finish = 0, message = table.concat(seen, " ") }
  end,
}
"#;

        let found = run_norm("edges", norm, "let t = Timer\nTimer.x()\n");
        let empty = run_norm("edges-empty", norm, "");

        assert!(found.is_ok(), "{found:?}");
        assert!(empty.is_ok(), "{empty:?}");
    }

    macro_rules! bad_reports {
        ($($test:ident: $call:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let call = $call;
                    let norm = format!("regula.norm {{ id = \"bad\", check = function(file) {call} end }}");

                    let result = run_norm(stringify!($test), &norm, "let a = 1\n");

                    assert!(result.as_ref().is_err_and(|error| error.starts_with("bad: ")), "{call}: {result:?}");
                }
            )*
        };
    }

    bad_reports! {
        report_WithNoMessage_RaisesAnErrorNamingTheNorm: "file:report { start = 0, finish = 1 }",
        report_WithNoRange_RaisesAnErrorNamingTheNorm: "file:report { message = \"m\" }",
        report_WithAStartAfterTheFinish_RaisesAnErrorNamingTheNorm: "file:report { start = 5, finish = 1, message = \"m\" }",
        report_WithAFinishPastTheEnd_RaisesAnErrorNamingTheNorm: "file:report { start = 0, finish = 999, message = \"m\" }",
        report_WithANegativeStart_RaisesAnErrorNamingTheNorm: "file:report { start = -1, finish = 0, message = \"m\" }",
        report_WithAFractionalStart_RaisesAnErrorNamingTheNorm: "file:report { start = 0.5, finish = 1, message = \"m\" }",
        report_WithAFixStartingAfterItsFinish_RaisesAnErrorNamingTheNorm: "file:report { start = 0, finish = 1, message = \"m\", fix = { start = 3, finish = 1 } }",
        report_WithAFixPastTheEnd_RaisesAnErrorNamingTheNorm: "file:report { start = 0, finish = 1, message = \"m\", fix = { { start = 0, finish = 999 } } }",
        report_WithAnErrorRaisedByTheNorm_RaisesAnErrorNamingTheNorm: "error(\"boom\")",
        token_at_WithoutANumber_RaisesAnErrorNamingTheNorm: "file:token_at(\"x\")",
    }

    macro_rules! rejected_reports {
        ($($test:ident: $id:expr, $call:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let id = $id;
                    let call = $call;
                    let norm = format!("regula.norm {{ id = \"{id}\", check = function(file) {call} end }}");

                    let result = run_norm(stringify!($test), &norm, "let é = 1\n");

                    assert_eq!(result, Err(format!("{id}: report: {}", $expected)), "{call}");
                }
            )*
        };
    }

    rejected_reports! {
        report_WithAnOffsetInsideACharacter_RaisesAnErrorNamingTheNorm: "splits", "file:report { start = 5, finish = 6, message = \"m\" }" => "5..6 splits a character",
        report_WithAFixOffsetInsideACharacter_RaisesAnErrorNamingTheNorm: "fix-splits", "file:report { start = 0, finish = 1, message = \"m\", fix = { start = 5, finish = 6, text = \"x\" } }" => "the fix 5..6 splits a character",
        report_WithOverlappingFixes_RaisesAnErrorNamingTheNorm: "overlap", "file:report { start = 0, finish = 1, message = \"m\", fix = { { start = 2, finish = 6, text = \"y\" }, { start = 0, finish = 4, text = \"x\" } } }" => "the fixes 0..4 and 2..6 overlap",
    }

    #[test]
    fn report_WithTouchingFixesAndTwoInsertionsAtOnePoint_AcceptsThem() {
        let norm = "regula.norm { id = \"touching\", check = function(file) file:report { start = 0, finish = 1, message = \"m\", fix = { { start = 0, finish = 3, text = \"var\" }, { start = 3, finish = 4, text = \"\" }, { start = 4, finish = 4, text = \"a\" }, { start = 4, finish = 4, text = \"b\" } } } end }";

        let result = run_norm("touching", norm, "let é = 1\n");

        assert_eq!(result, Ok(vec!["0..1 m".to_string()]));
    }

    #[test]
    fn report_WithGoodArguments_KeepsTheRangeAndMessage() {
        let norm = r#"
regula.norm {
  id = "good",
  check = function(file)
    file:report { start = 0, finish = #file.text, message = "whole" }
    file:report { start = 4, message = "point" }
    file:report { node = { start = 4, finish = 5 }, message = "node" }
    file:report { start = 0, finish = 0, message = "é👦🏻\n" }
  end,
}
"#;

        let found = run_norm("good", norm, "let a = 1\n").unwrap();

        assert_eq!(found, ["0..10 whole", "4..4 point", "4..5 node", "0..0 é👦🏻\n"]);
    }

    #[test]
    fn helpers_OverEveryRange_AgreeWithTheLuaVersions() {
        let directory = std::env::temp_dir().join(format!("regula-lua-agreement-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("agreement.lua");
        std::fs::write(&path, AGREEMENT).unwrap();
        let norms = LuaRuntime::load(&[path], &LuaLimits::default()).unwrap();
        let source = "import Foundation\n// é note\nlet t = Timer.scheduledTimer(withTimeInterval: 1) { _ in }\nlet u = a.b.c /* x */ . d\nDispatchQueue.main.async { x() }\nfunc f() { let s = \"x.y\"; Timer.x; x(1) }\n";
        let file = SourceFile::parse("Example.swift", source.to_string());
        let norm = &norms[0];
        let mut reporter = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&file, &Options::default(), &mut reporter).unwrap();
        let messages: Vec<&str> = reporter.findings.iter().map(|finding| finding.message.as_str()).collect();
        assert_eq!(messages, Vec::<&str>::new());
    }

    const PARAMS: &str = r#"
regula.norm {
  id = "params",
  check = function(file)
    for _, decl in ipairs(file.decls) do
      if decl.params then
        local parts = {}
        for _, p in ipairs(decl.params) do
          local default = p.default_start and file.text:sub(p.default_start + 1, p.default_finish) or "-"
          parts[#parts + 1] = (p.element and ("e" .. p.element .. "|") or "") .. string.format("%s|%s|%s|%s|%s|%s|%s", tostring(p.label), tostring(p.name),
            tostring(p.type_annotation), default, tostring(p.variadic), tostring(p.inout), file.text:sub(p.start + 1, p.finish))
        end
        file:report { start = 0, message = decl.kind .. ":" .. table.concat(parts, " ; ") }
      end
    end
  end,
}
"#;

    macro_rules! params {
        ($($test:ident: $source:expr => [$($expected:expr),* $(,)?],)*) => {
            $(
                #[test]
                fn $test() {
                    let found = run_norm(stringify!($test), PARAMS, $source).unwrap();

                    let expected: Vec<String> = vec![$(format!("0..0 {}", $expected)),*];
                    assert_eq!(found, expected);
                }
            )*
        };
    }

    params! {
        params_WithOneName_ReadsItAsTheNameAndNoLabel: "func f(a: Int) {}\n" => ["func:nil|a|Int|-|false|false|a: Int"],
        params_WithALabelAndAnUnderscore_KeepsBothAsWritten: "func f(from a: Int, _ b: String) {}\n" => [
            "func:from|a|Int|-|false|false|from a: Int ; _|b|String|-|false|false|_ b: String",
        ],
        params_WithDefaults_ReadsTheRangeOfEachValue: "func f(a: Int = 1, b: [String: Int] = [:], c: Date = Date()) {}\n" => [
            "func:nil|a|Int|1|false|false|a: Int = 1 ; nil|b|[String: Int]|[:]|false|false|b: [String: Int] = [:] ; nil|c|Date|Date()|false|false|c: Date = Date()",
        ],
        params_WithAVariadicType_MarksItAndLeavesTheDotsOutOfTheType: "func f(_ a: Int..., b: String) {}\n" => [
            "func:_|a|Int|-|true|false|_ a: Int... ; nil|b|String|-|false|false|b: String",
        ],
        params_WithInout_MarksItAndKeepsItInTheType: "func f(x: inout [Int], y: borrowing Int) {}\n" => [
            "func:nil|x|inout [Int]|-|false|true|x: inout [Int] ; nil|y|borrowing Int|-|false|false|y: borrowing Int",
        ],
        params_WithAttributedTypes_KeepsTheAttributesInTheType: "func f(run: @escaping @Sendable () -> Void, g: @autoclosure () -> Bool, h: inout @convention(c) () -> Void) {}\n" => [
            "func:nil|run|@escaping @Sendable () -> Void|-|false|false|run: @escaping @Sendable () -> Void ; nil|g|@autoclosure () -> Bool|-|false|false|g: @autoclosure () -> Bool ; nil|h|inout @convention(c) () -> Void|-|false|true|h: inout @convention(c) () -> Void",
        ],
        params_WithAParameterAttribute_ReadsTheNameAfterIt: "func f(@ViewBuilder content: () -> V) {}\n" => [
            "func:nil|content|() -> V|-|false|false|@ViewBuilder content: () -> V",
        ],
        params_InAGenericFunction_ReadsTheGenericTypes: "func f<T: Equatable>(a: T, b: [T: Int] = [:]) -> T where T: Hashable { a }\n" => [
            "func:nil|a|T|-|false|false|a: T ; nil|b|[T: Int]|[:]|false|false|b: [T: Int] = [:]",
        ],
        params_OfAnInit_ReadsTheParameters: "struct S {\n  init(now: Date = Date(), _ id: UUID) {}\n  init?() {}\n}\n" => [
            "init:nil|now|Date|Date()|false|false|now: Date = Date() ; _|id|UUID|-|false|false|_ id: UUID",
            "init:",
        ],
        params_OfASubscript_ReadsTheParameters: "struct S {\n  subscript(index: Int) -> Int { 0 }\n  subscript(row r: Int, column c: Int = 0) -> Int { get { 0 } set {} }\n}\n" => [
            "subscript:nil|index|Int|-|false|false|index: Int",
            "subscript:row|r|Int|-|false|false|row r: Int ; column|c|Int|0|false|false|column c: Int = 0",
        ],
        params_OfAFunctionWithoutParameters_IsEmpty: "func f() {}\n" => ["func:"],
        params_OfOtherDeclarations_AreNil: "struct S {}\nlet a = 1\nenum E {}\nlet g = { (x: Int) in x }\n#m(x: 1)\n" => [],
        params_OfEnumCases_ReadEachElementsAssociatedValues: "enum E {\n  case a(x: Int, y: String = \"\"), b(Int), c\n  case d(_ z: Int)\n  case e, f(Bool)\n  case g\n}\n" => [
            "case:e1|nil|x|Int|-|false|false|x: Int ; e1|nil|y|String|\"\"|false|false|y: String = \"\" ; e2|nil|nil|Int|-|false|false|Int",
            "case:e1|_|z|Int|-|false|false|_ z: Int",
            "case:e2|nil|nil|Bool|-|false|false|Bool",
            "case:",
        ],
        params_OfAMacro_ReadsTheParameters: "macro m<T>(_ value: T, label: String = \"\") -> T = #externalMacro(module: \"M\", type: \"T\")\nmacro n() = #externalMacro(module: \"M\", type: \"N\")\n" => [
            "macro:_|value|T|-|false|false|_ value: T ; nil|label|String|\"\"|false|false|label: String = \"\"",
            "macro:",
        ],
        params_WithAFunctionInsideADefault_GivesEachFunctionItsOwn: "func f(a: Int = { func g(b: Int) -> Int { b }; return g(1) }()) {}\n" => [
            "func:nil|a|Int|{ func g(b: Int) -> Int { b }; return g(1) }()|false|false|a: Int = { func g(b: Int) -> Int { b }; return g(1) }()",
            "func:nil|b|Int|-|false|false|b: Int",
        ],
        params_WithComments_LeavesThemOutOfTheNames: "func f(a /* x */ b: Int = 1 /* y */, c: Int) {}\n" => [
            "func:a|b|Int|1|false|false|a /* x */ b: Int = 1 ; nil|c|Int|-|false|false|c: Int",
        ],
        params_WithKeywordsAsLabels_ReadsThem: "func f(in a: Int, for b: Int, `default` c: Int) {}\n" => [
            "func:in|a|Int|-|false|false|in a: Int ; for|b|Int|-|false|false|for b: Int ; `default`|c|Int|-|false|false|`default` c: Int",
        ],
    }

    #[test]
    fn params_UntilANormReadsThem_AreNotBuilt() {
        let norm = r#"
regula.norm {
  id = "lazy",
  check = function(file)
    local seen = {}
    local decl = file.decls[1]
    seen[#seen + 1] = tostring(rawget(decl, "params"))
    for key in pairs(decl) do if key == "params" then seen[#seen + 1] = "listed" end end
    seen[#seen + 1] = tostring(decl.value_start)
    seen[#seen + 1] = tostring(rawget(file, "_params"))
    seen[#seen + 1] = tostring(#decl.params)
    seen[#seen + 1] = tostring(rawget(file.decls[2], "params") ~= nil)
    seen[#seen + 1] = tostring(file.decls[3].params)
    file:report { start = 0, message = table.concat(seen, " ") }
  end,
}
"#;

        let found = run_norm("lazy", norm, "func f(a: Int) {}\nfunc g() {}\nlet x = 1\n").unwrap();

        assert_eq!(found, ["0..0 nil nil nil 1 true nil"]);
    }

    #[test]
    fn params_WithEveryFieldSet_CarryExactlyTheDeclaredKeys() {
        let body = "local keys = {} for key in pairs(file.decls[2].params[1]) do keys[#keys + 1] = key end table.sort(keys) file:report { start = 0, message = table.concat(keys, \" \") }";

        let found =
            run_norm("param-keys", &norm_with("param-keys", body), "enum E { case a(_ b: Int = 1) }\n").unwrap();

        let mut keys = PARAM_KEYS.to_vec();
        keys.sort_unstable();
        assert_eq!(found, [format!("0..0 {}", keys.join(" "))]);
    }

    #[test]
    fn params_OfAFunction_CarryEveryDeclaredKeyButTheElement() {
        let body = "local keys = {} for key in pairs(file.decls[1].params[1]) do keys[#keys + 1] = key end table.sort(keys) file:report { start = 0, message = table.concat(keys, \" \") }";

        let found = run_norm("func-keys", &norm_with("func-keys", body), "func f(a b: Int = 1) {}\n").unwrap();

        let mut keys: Vec<&str> = PARAM_KEYS.iter().copied().filter(|key| *key != "element").collect();
        keys.sort_unstable();
        assert_eq!(found, [format!("0..0 {}", keys.join(" "))]);
    }

    #[test]
    fn params_ReadByASecondNormOnTheSameFile_AreTheSameList() {
        let directory = std::env::temp_dir().join(format!("regula-lua-params-twice-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        let body =
            "file:report { start = 0, message = tostring(#file.decls[1].params) .. file.decls[1].params[2].name }";
        std::fs::write(&path, format!("{}\n{}", norm_with("one", body), norm_with("two", body))).unwrap();
        let norms = LuaRuntime::load(&[path], &LuaLimits::default()).unwrap();
        let file = SourceFile::parse("A.swift", "func f(a: Int, b: Int) {}\n".to_string());

        let mut found = Vec::new();
        for norm in &norms {
            let mut reporter = Reporter::new(norm.id(), Severity::Warning);
            norm.check(&file, &Options::default(), &mut reporter).unwrap();
            found.extend(reporter.findings.iter().map(|finding| finding.message.clone()));
        }

        assert_eq!(found, ["2b", "2b"]);
    }

    const INTERPOLATIONS: &str = r##"
regula.norm {
  id = "interpolations",
  check = function(file)
    for index, item in ipairs(file:interpolations()) do
      local parts = {}
      for _, token in ipairs(item.tokens) do
        parts[#parts + 1] = token.text .. (token.comment and "#" .. token.kind or "")
      end
      file:report { start = 0, message = string.format("%d %s p%s: %s", index, file.text:sub(item.start + 1, item.finish), tostring(item.parent), table.concat(parts, " ")) }
    end
  end,
}
"##;

    macro_rules! interpolations {
        ($($test:ident: $source:expr => [$($expected:expr),* $(,)?],)*) => {
            $(
                #[test]
                fn $test() {
                    let found = run_norm(stringify!($test), INTERPOLATIONS, $source).unwrap();

                    let expected: Vec<String> = vec![$(format!("0..0 {}", $expected)),*];
                    assert_eq!(found, expected);
                }
            )*
        };
    }

    interpolations! {
        interpolations_WithACallInside_ReadItsTokens: "let a = \"x\\(UUID().uuidString)y\"\n" => [
            "1 \\(UUID().uuidString) pnil: UUID ( ) . uuidString",
        ],
        interpolations_WithTwoInOneString_ReadEachInOrder: "let a = \"\\(x)-\\(UUID())\"\n" => [
            "1 \\(x) pnil: x",
            "2 \\(UUID()) pnil: UUID ( )",
        ],
        interpolations_Nested_KeepTheInnerStringOneTokenAndListTheInnerOneWithItsParent: "let a = \"a\\(f(\"b\\(UUID())c\"))d\"\n" => [
            "1 \\(f(\"b\\(UUID())c\")) pnil: f ( \"b\\(UUID())c\" )",
            "2 \\(UUID()) p1: UUID ( )",
        ],
        interpolations_InARawString_ReadOnlyTheOnesWithTheDelimiter: "let a = #\"\\#(x) and \\(y)\"#\n" => [
            "1 \\#(x) pnil: x",
        ],
        interpolations_InAStringWithTwoDelimiters_ReadOnlyTheOnesWithBoth: "let a = ##\"\\##(x) \\#(y)\"##\n" => [
            "1 \\##(x) pnil: x",
        ],
        interpolations_WithAnEscapedBackslash_AreNone: "let a = \"\\\\(x)\"\n" => [],
        interpolations_WithABlockComment_ReadItAsACommentToken: "let a = \"v\\(x /* note */)\"\n" => [
            "1 \\(x /* note */) pnil: x /* note */#block_comment",
        ],
        interpolations_InAMultilineString_ReadTokensAcrossLinesAndALineComment: "let a = \"\"\"\n  head \\(f(\n    x // note\n  )) tail\n  \"\"\"\n" => [
            "1 \\(f(\n    x // note\n  )) pnil: f ( x // note#line_comment )",
        ],
        interpolations_WithAStringInside_ReadItAsOneStringToken: "let a = \"\\(f(\"q\", 1))\"\n" => [
            "1 \\(f(\"q\", 1)) pnil: f ( \"q\" , 1 )",
        ],
        interpolations_WithAClosureInside_ReadItsTokens: "let a = \"\\({ UUID() }())\"\n" => [
            "1 \\({ UUID() }()) pnil: { UUID ( ) } ( )",
        ],
        interpolations_InAFileWithoutAny_AreNone: "// \\(x)\nlet a = \"plain\"\nlet b = 1\n" => [],
    }

    const SHOW_TOKEN: &str = r#"
local function show(token)
  if token == nil then return "nil" end
  return string.format("%d %s %s %d..%d %d:%d %s %s", token.index, token.kind, token.text, token.start, token.finish,
    token.line, token.column, tostring(token.first_on_line), tostring(token.comment))
end
"#;

    macro_rules! token_at {
        ($($test:ident: $source:expr, $offset:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let body = format!("file:report {{ start = 0, message = show(file:token_at({})) .. ' ' .. tostring(rawget(file, 'tokens') ~= nil) }}", $offset);
                    let norm = format!("{SHOW_TOKEN}{}", norm_with("token-at", &body));

                    let found = run_norm(stringify!($test), &norm, $source).unwrap();

                    assert_eq!(found, [format!("0..0 {} false", $expected)]);
                }
            )*
        };
    }

    token_at! {
        token_at_InsideAnIdentifier_ReturnsIt: "let now = Date()\n", "file.text:find('Date', 1, true) + 1" => "4 ident Date 10..14 1:11 false false",
        token_at_AtTheFirstByteOfAToken_ReturnsIt: "let now = Date()\n", "file.text:find('Date', 1, true) - 1" => "4 ident Date 10..14 1:11 false false",
        token_at_AtTheByteAfterAToken_ReturnsTheNextOne: "let now = Date()\n", "file.text:find('(', 1, true) - 1" => "5 punct ( 14..15 1:15 false false",
        token_at_InsideALineComment_ReturnsTheComment: "let a = 1 // Date()\n", "file.text:find('Date', 1, true) - 1" => "5 line_comment // Date() 10..19 1:11 false true",
        token_at_InsideABlockComment_ReturnsTheComment: "/* Date() */\nlet a = 1\n", "file.text:find('Date', 1, true) - 1" => "1 block_comment /* Date() */ 0..12 1:1 true true",
        token_at_InsideAString_ReturnsTheString: "let s = \"Date()\"\n", "file.text:find('Date', 1, true) - 1" => "4 string \"Date()\" 8..16 1:9 false false",
        token_at_InsideAnInterpolation_ReturnsTheWholeString: "let s = \"at \\(Date())\"\n", "file.text:find('Date', 1, true) - 1" => "4 string \"at \\(Date())\" 8..22 1:9 false false",
        token_at_InTheSpaceBetweenTokens_ReturnsNil: "let a = 1\n", "3" => "nil",
        token_at_AtTheNewlineAfterTheLastToken_ReturnsNil: "let a = 1\n", "9" => "nil",
        token_at_AtTheFirstByte_ReturnsTheFirstToken: "let a = 1\n", "0" => "1 ident let 0..3 1:1 true false",
        token_at_AtTheLastByteWithoutANewline_ReturnsTheLastToken: "let a", "4" => "2 ident a 4..5 1:5 false false",
        token_at_AtTheEndOfTheText_ReturnsNil: "let a", "#file.text" => "nil",
        token_at_PastTheEnd_ReturnsNil: "let a", "10 ^ 9" => "nil",
        token_at_BeforeTheStart_ReturnsNil: "let a", "-1" => "nil",
        token_at_InAnEmptyFile_ReturnsNil: "", "0" => "nil",
        token_at_WithAFraction_ReturnsTheTokenHoldingIt: "let a", "4.5" => "2 ident a 4..5 1:5 false false",
        token_at_OnALaterLine_CountsTheLineAndColumnInCharacters: "let é = 1\n  é2 = 3\n", "file.text:find('é2', 1, true) - 1" => "5 ident é2 13..16 2:3 true false",
    }

    #[test]
    fn token_at_BeforeAndAfterTheTokensAreBuilt_ReturnsTheSameToken() {
        let body = r#"
    local keys = { "index", "kind", "text", "start", "finish", "first_on_line", "comment", "line", "column" }
    local before = {}
    for offset = -1, #file.text + 1 do before[offset] = file:token_at(offset) or false end
    local seen = { tostring(rawget(file, "tokens") ~= nil) }
    local tokens = file.tokens
    local covered = 0
    for offset = -1, #file.text + 1 do
      local early, late = before[offset], file:token_at(offset)
      if early then
        covered = covered + 1
        if not rawequal(late, tokens[early.index]) then seen[#seen + 1] = "not the listed table at " .. offset end
        for _, key in ipairs(keys) do
          if early[key] ~= late[key] then seen[#seen + 1] = key .. " differs at " .. offset end
        end
        if not (early.start <= offset and offset < early.finish) then seen[#seen + 1] = "outside at " .. offset end
      elseif late ~= nil then
        seen[#seen + 1] = "found only after at " .. offset
      end
    end
    local inside = 0
    for _, token in ipairs(tokens) do inside = inside + token.finish - token.start end
    seen[#seen + 1] = tostring(covered == inside)
    file:report { start = 0, message = table.concat(seen, " ") }
"#;
        let source = "import Foundation\n// é note\nstruct S {\n  /* x */ init(now: Date = Date()) { let s = \"a\\(f(\"b\\(UUID())c\"))d\"; _ = s }\n}\n";

        let found = run_norm("token-at-agree", &norm_with("token-at-agree", body), source).unwrap();

        assert_eq!(found, ["0..0 false true"]);
    }

    #[test]
    fn comments_BeforeAndAfterTheTokensAreBuilt_CarryTheSameFields() {
        let body = r#"
    local keys = { "index", "kind", "text", "start", "finish", "first_on_line", "comment", "line", "column" }
    local comments = file:comments()
    local seen = { tostring(#comments), tostring(rawget(file, "tokens") ~= nil), tostring(rawget(comments[2], "column")) }
    local tokens = file.tokens
    for _, comment in ipairs(comments) do
      local token = tokens[comment.index]
      for _, key in ipairs(keys) do
        if comment[key] ~= token[key] then seen[#seen + 1] = key .. " differs at " .. comment.index end
      end
    end
    file:report { start = 0, message = table.concat(seen, " ") }
"#;
        let source = "import Foundation\n// é note\nstruct S {\n  /* é */ /// doc\n  init() {}\n}\n";

        let found = run_norm("comments-agree", &norm_with("comments-agree", body), source).unwrap();

        assert_eq!(found, ["0..0 3 false 3"]);
    }

    #[test]
    fn token_at_ReadByASecondNormAfterTheFirstBuiltTheTokens_ReturnsTheListedTable() {
        let directory = std::env::temp_dir().join(format!("regula-lua-token-at-twice-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        let first = "file:report { start = 0, message = tostring(#file.tokens) }";
        let second = "file:report { start = 0, message = tostring(rawequal(file:token_at(4), file.tokens[2])) }";
        std::fs::write(&path, format!("{}\n{}", norm_with("one", first), norm_with("two", second))).unwrap();
        let norms = LuaRuntime::load(&[path], &LuaLimits::default()).unwrap();
        let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());

        let mut found = Vec::new();
        for norm in &norms {
            let mut reporter = Reporter::new(norm.id(), Severity::Warning);
            norm.check(&file, &Options::default(), &mut reporter).unwrap();
            found.extend(reporter.findings.iter().map(|finding| finding.message.clone()));
        }

        assert_eq!(found, ["4", "true"]);
    }

    #[test]
    fn interpolations_LeaveTokensAndCodeTokensBetweenAsTheyWere() {
        let body = "local seen = {} for _, token in ipairs(file:code_tokens_between(0, #file.text)) do seen[#seen + 1] = token.text end local inner = file:interpolations()[1].tokens[1] file:report { start = 0, message = #file.tokens .. ' ' .. table.concat(seen, ' ') .. ' ' .. inner.text .. ' ' .. tostring(file.tokens[inner.index] ~= nil and file.tokens[inner.index].text == inner.text) }";

        let found = run_norm("unchanged", &norm_with("unchanged", body), "let a = \"\\(UUID())\"\n").unwrap();

        assert_eq!(found, ["0..0 4 let a = \"\\(UUID())\" UUID false"]);
    }

    #[test]
    fn interpolations_Tokens_CarryPositionsInTheFile() {
        let body = "local parts = {} for _, token in ipairs(file:interpolations()[1].tokens) do parts[#parts + 1] = token.text .. '@' .. token.line .. ':' .. token.column .. ':' .. tostring(token.first_on_line) .. ':' .. token.index end file:report { start = 0, message = table.concat(parts, ' ') }";
        let source = "let a = \"\"\"\n  é \\(f(\n    x\n  ))\n  \"\"\"\n";

        let found = run_norm("positions", &norm_with("positions", body), source).unwrap();

        assert_eq!(found, ["0..0 f@2:7:false:1 (@2:8:false:2 x@3:5:true:3 )@4:3:true:4"]);
    }

    #[test]
    fn interpolations_WithEveryFieldSet_CarryExactlyTheDeclaredKeys() {
        let body = "local item = file:interpolations()[2] local keys, token_keys = {}, {} for key in pairs(item) do keys[#keys + 1] = key end for key in pairs(item.tokens[1]) do token_keys[#token_keys + 1] = key end table.sort(keys) table.sort(token_keys) file:report { start = 0, message = table.concat(keys, ' ') .. ' / ' .. table.concat(token_keys, ' ') }";

        let found = run_norm("interp-keys", &norm_with("interp-keys", body), "let a = \"\\(f(\"\\(x)\"))\"\n").unwrap();

        let mut keys = INTERPOLATION_KEYS.to_vec();
        keys.sort_unstable();
        let mut token_keys = TOKEN_KEYS.to_vec();
        token_keys.sort_unstable();
        assert_eq!(found, [format!("0..0 {} / {}", keys.join(" "), token_keys.join(" "))]);
    }

    #[test]
    fn interpolations_UntilANormReadsThem_AreNotBuilt() {
        let body = "local before = tostring(rawget(file, '_interpolations')) local first = file:interpolations() file:report { start = 0, message = before .. ' ' .. #first .. ' ' .. tostring(first == file:interpolations()) }";

        let found = run_norm("interp-lazy", &norm_with("interp-lazy", body), "let a = \"\\(x)\"\n").unwrap();

        assert_eq!(found, ["0..0 nil 1 true"]);
    }

    fn norm_with(id: &str, body: &str) -> String {
        format!("regula.norm {{ id = \"{id}\", check = function(file) {body} end }}")
    }

    fn stopped(name: &str, body: &str, limits: &LuaLimits) -> (Result<Vec<String>, String>, Vec<String>) {
        let started = Instant::now();
        let result = run_limited(name, &norm_with(name, body), "let a = 1\n", limits);
        assert!(started.elapsed() < Duration::from_secs(10), "{name} took {:?}", started.elapsed());
        (result, limits.take_reports())
    }

    fn assert_time_stop(name: &str, body: &str) {
        let limits = small(0.2, 16);

        let (result, reports) = stopped(name, body, &limits);

        assert_eq!(result, Ok(Vec::new()), "{name}");
        assert_eq!(
            reports,
            [format!("regula: A.swift: {name}: stopped after running longer than 0.2 s (lua_timeout)")]
        );
    }

    fn assert_memory_stop(name: &str, body: &str) {
        let limits = small(5.0, 16);

        let (result, reports) = stopped(name, body, &limits);

        assert_eq!(result, Ok(Vec::new()), "{name}");
        assert_eq!(
            reports,
            [format!("regula: A.swift: {name}: stopped after using more than 16 MiB of memory (lua_max_memory)")]
        );
    }

    #[test]
    fn check_WithAWhileTrueLoop_StopsAndReportsTheTimeLimit() {
        assert_time_stop("spin", "while true do end");
    }

    #[test]
    fn check_WithRestrictedLibraries_KeepsTheTimeLimit() {
        assert_time_stop(
            "sandbox",
            "assert(debug == nil and io == nil and package == nil and require == nil)
             assert(dofile == nil and loadfile == nil and os.execute == nil and os.exit == nil)
             assert(type(os.clock()) == 'number')
             assert(load('return 42')() == 42)
             assert(load(string.dump(function() end)) == nil)
             while true do end",
        );
    }

    #[test]
    fn check_WithALoopInsidePcall_StopsAndReportsTheTimeLimit() {
        assert_time_stop("inpcall", "pcall(function() while true do end end)");
    }

    #[test]
    fn check_WithPcallRepeatedInALoop_StopsAndReportsTheTimeLimit() {
        assert_time_stop("repeat", "while true do pcall(function() while true do end end) end");
    }

    #[test]
    fn check_WithXpcallRepeatedInALoop_StopsAndReportsTheTimeLimit() {
        assert_time_stop("xrepeat", "while true do xpcall(function() while true do end end, function() end) end");
    }

    #[test]
    fn check_WithATailCallLoop_StopsAndReportsTheTimeLimit() {
        assert_time_stop("tail", "local function f() return f() end return f()");
    }

    #[test]
    fn check_WithALoopInACoroutine_StopsAndReportsTheTimeLimit() {
        assert_time_stop("coroutine", "coroutine.wrap(function() while true do end end)()");
    }

    #[test]
    fn check_WithACoroutineLoopInsidePcall_StopsAndReportsTheTimeLimit() {
        assert_time_stop("coropcall", "while true do pcall(coroutine.wrap(function() while true do end end)) end");
    }

    #[test]
    fn check_WithAnInfiniteGmatchLoop_StopsAndReportsTheTimeLimit() {
        assert_time_stop("gmatch", "local s = ('a'):rep(1000) while true do for _ in s:gmatch('a') do end end");
    }

    #[test]
    fn check_WithUnboundedRecursion_TerminatesWithoutHanging() {
        let limits = small(0.5, 16);

        let (result, reports) = stopped("recurse", "local function f(n) return 1 + f(n + 1) end return f(1)", &limits);

        let ended = result.as_ref().is_err_and(|error| error.contains("stack overflow")) || reports.len() == 1;
        assert!(ended, "{result:?} {reports:?}");
    }

    #[test]
    fn check_WithRecursionThroughPcall_TerminatesWithoutHanging() {
        let limits = small(0.5, 16);

        let body = "local function f(n) local ok = pcall(f, n + 1) return ok end return f(1)";
        let (result, reports) = stopped("recpcall", body, &limits);

        let ended = result.is_ok() || result.as_ref().is_err_and(|error| error.contains("overflow"));
        assert!(ended && reports.len() <= 1, "{result:?} {reports:?}");
    }

    #[test]
    fn check_WithAHugeTable_StopsAndReportsTheMemoryLimit() {
        assert_memory_stop("table", "local t = {} while true do t[#t + 1] = { #t } end");
    }

    #[test]
    fn check_WithManyLongStrings_StopsAndReportsTheMemoryLimit() {
        assert_memory_stop("strings", "local t = {} while true do t[#t + 1] = ('x'):rep(100000) .. #t end");
    }

    #[test]
    fn check_WithOneHugeString_StopsAndReportsTheMemoryLimit() {
        assert_memory_stop("huge", "local s = ('x'):rep(500 * 1024 * 1024) return #s");
    }

    #[test]
    fn check_WithAStringDoublingLoop_StopsAndReportsTheMemoryLimit() {
        assert_memory_stop("doubling", "local s = 'x' while true do s = s .. s end");
    }

    #[test]
    fn check_WithMemoryRunningOutInsidePcall_StillReportsTheMemoryLimit() {
        assert_memory_stop(
            "swallowed",
            "local t = {} pcall(function() while true do t[#t + 1] = ('x'):rep(100000) .. #t end end) local x = 1",
        );
    }

    #[test]
    fn check_WithMemoryRunningOutInsidePcallRepeatedly_StopsAndReportsTheMemoryLimit() {
        let limits = small(0.5, 16);
        let body = "local t = {} while true do pcall(function() for i = 1, 1e9 do t[#t + 1] = ('x'):rep(100000) .. i end end) end";

        let (result, reports) = stopped("mempcall", body, &limits);

        assert_eq!(result, Ok(Vec::new()));
        assert_eq!(reports.len(), 1, "{reports:?}");
    }

    #[test]
    fn check_WithAnErrorThatIsNotALimit_StaysAnErrorNamingTheNorm() {
        let limits = small(0.2, 16);

        let (result, reports) = stopped("plain", "error('boom')", &limits);

        assert!(result.is_err_and(|error| error.starts_with("plain: ") && error.contains("boom")));
        assert_eq!(reports, Vec::<String>::new());
    }

    #[test]
    fn check_WithMemoryUsedBelowTheLimit_ReportsItsFindings() {
        let limits = small(5.0, 16);
        let body = "local s = ('x'):rep(4 * 1024 * 1024) file:report { start = 0, finish = 0, message = tostring(#s) }";

        let (result, reports) = stopped("below", body, &limits);

        assert_eq!(result, Ok(vec!["0..0 4194304".to_string()]));
        assert_eq!(reports, Vec::<String>::new());
    }

    #[test]
    fn check_AfterAMemoryStop_CanAllocateBelowTheLimitAgain() {
        let limits = small(5.0, 16);
        let directory = std::env::temp_dir().join(format!("regula-lua-after-memory-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        let source = format!(
            "{}\n{}",
            norm_with("hog", "local t = {} while true do t[#t + 1] = ('x'):rep(100000) .. #t end"),
            norm_with(
                "small",
                "local s = ('x'):rep(8 * 1024 * 1024) file:report { start = 0, finish = 0, message = tostring(#s) }"
            )
        );
        std::fs::write(&path, source).unwrap();
        let norms = LuaRuntime::load(&[path], &limits).unwrap();
        let file = SourceFile::parse("A.swift", "let a = 1\n".to_string());

        let mut found = Vec::new();
        for _ in 0..2 {
            for norm in &norms {
                let mut reporter = Reporter::new(norm.id(), Severity::Warning);
                norm.check(&file, &Options::default(), &mut reporter).unwrap();
                found.extend(reporter.findings.iter().map(|finding| finding.message.clone()));
            }
        }

        assert_eq!(found, ["8388608", "8388608"]);
        assert_eq!(limits.take_reports().len(), 2);
    }

    #[test]
    fn check_AfterATimeStop_TheOtherNormsAndFilesStillRun() {
        let limits = small(0.2, 16);
        let directory = std::env::temp_dir().join(format!("regula-lua-continue-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        let source = format!(
            "{}\n{}",
            norm_with("spin", "while true do end"),
            norm_with("fine", "file:report { start = 0, finish = 0, message = file.path }")
        );
        std::fs::write(&path, source).unwrap();
        let norms = LuaRuntime::load(&[path], &limits).unwrap();

        let mut found = Vec::new();
        for name in ["A.swift", "B.swift"] {
            let file = SourceFile::parse(name, "let a = 1\n".to_string());
            for norm in &norms {
                let mut reporter = Reporter::new(norm.id(), Severity::Warning);
                norm.check(&file, &Options::default(), &mut reporter).unwrap();
                found.extend(reporter.findings.iter().map(|finding| finding.message.clone()));
            }
        }

        assert_eq!(found, ["A.swift", "B.swift"]);
        assert_eq!(
            limits.take_reports(),
            [
                "regula: A.swift: spin: stopped after running longer than 0.2 s (lua_timeout)",
                "regula: B.swift: spin: stopped after running longer than 0.2 s (lua_timeout)",
            ]
        );
    }

    #[test]
    fn check_WhenTheSameNormStopsThreeTimes_LeavesItOutForTheRestOfTheRun() {
        let limits = small(0.2, 16);
        let directory = std::env::temp_dir().join(format!("regula-lua-threshold-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(&path, norm_with("spin", "while true do end")).unwrap();
        let norms = LuaRuntime::load(&[path], &limits).unwrap();

        for index in 0..6 {
            let file = SourceFile::parse(&format!("F{index}.swift"), "let a = 1\n".to_string());
            let mut reporter = Reporter::new("spin", Severity::Warning);
            norms[0].check(&file, &Options::default(), &mut reporter).unwrap();
        }

        let reports = limits.take_reports();
        assert_eq!(reports.len(), 3, "{reports:?}");
        assert!(!reports[0].contains("left out") && !reports[1].contains("left out"), "{reports:?}");
        assert!(reports[2].ends_with("; left out for the rest of this run after 3 stops"), "{reports:?}");
    }

    #[test]
    fn check_WhenAnotherNormStopsThreeTimes_KeepsTheOneThatDidNot() {
        let limits = small(0.2, 16);
        let directory = std::env::temp_dir().join(format!("regula-lua-neighbour-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        let source = format!(
            "{}\n{}",
            norm_with("spin", "while true do end"),
            norm_with("fine", "file:report { start = 0, finish = 0, message = 'x' }")
        );
        std::fs::write(&path, source).unwrap();
        let norms = LuaRuntime::load(&[path], &limits).unwrap();

        let mut fine = 0;
        for index in 0..5 {
            let file = SourceFile::parse(&format!("F{index}.swift"), "let a = 1\n".to_string());
            for norm in &norms {
                let mut reporter = Reporter::new(norm.id(), Severity::Warning);
                norm.check(&file, &Options::default(), &mut reporter).unwrap();
                fine += reporter.findings.len();
            }
        }

        assert_eq!(fine, 5);
    }

    #[test]
    fn check_WithBothLimitsOff_DoesNotStopAShortLoop() {
        let limits = LuaLimits::new(None, None);
        let body = "local t0 = os.clock() while os.clock() - t0 < 0.5 do end local t = {} for i = 1, 3e6 do t[i] = i end file:report { start = 0, finish = 0, message = 'done' }";

        let (result, reports) = stopped("off", body, &limits);

        assert_eq!(result, Ok(vec!["0..0 done".to_string()]));
        assert_eq!(reports, Vec::<String>::new());
    }

    #[test]
    fn check_WithOnlyTheTimeLimitOff_StillStopsOnMemory() {
        let limits = LuaLimits::new(None, Some(16 * MIB)).unwatched();

        let (result, reports) = stopped("nomem", "local t = {} while true do t[#t + 1] = { #t } end", &limits);

        assert_eq!(result, Ok(Vec::new()));
        assert_eq!(reports.len(), 1, "{reports:?}");
    }

    #[test]
    fn check_WithOnlyTheMemoryLimitOff_StillStopsOnTime() {
        let limits = LuaLimits::new(Some(Duration::from_millis(200)), None).unwatched();

        let (result, reports) = stopped("notime", "while true do end", &limits);

        assert_eq!(result, Ok(Vec::new()));
        assert_eq!(reports.len(), 1, "{reports:?}");
    }

    #[test]
    fn check_WithAnOrdinaryNorm_ReportsFindingsAndNoStopUnderTheDefaultLimits() {
        let limits = LuaLimits::default().unwatched();
        let body = "local n = 0 for _, token in ipairs(file.tokens) do n = n + 1 end for i = 1, 200000 do n = n + #tostring(i) end file:report { start = 0, finish = 0, message = tostring(n > 0) }";

        let (result, reports) = stopped("ordinary", body, &limits);

        assert_eq!(result, Ok(vec!["0..0 true".to_string()]));
        assert_eq!(reports, Vec::<String>::new());
    }

    #[test]
    fn load_WithAnEndlessLoopAtTheTopOfTheFile_ReturnsAnErrorNamingTheFile() {
        let limits = small(0.2, 16);
        let directory = std::env::temp_dir().join(format!("regula-lua-load-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(&path, "while true do end\n").unwrap();

        let started = Instant::now();
        let result = LuaRuntime::load(std::slice::from_ref(&path), &limits);

        assert!(started.elapsed() < Duration::from_secs(10));
        let error = result.err().unwrap();
        assert!(error.contains("norm.lua") && error.contains("0.2 s (lua_timeout)"), "{error}");
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn load_WithAFileThatDeclaresNoNorm_ReturnsAnErrorNamingTheFile() {
        let directory = std::env::temp_dir().join(format!("regula-lua-empty-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("helper.lua");
        std::fs::write(&path, "return { id = \"x\", check = function(file) end }\n").unwrap();

        let result = LuaRuntime::load(std::slice::from_ref(&path), &LuaLimits::default());

        let _ = std::fs::remove_dir_all(&directory);
        let error = result.err().unwrap();
        assert!(error.contains("helper.lua: declares no norm"), "{error}");
    }

    #[test]
    fn luaNorm_NeedsIndex_SkipsPass1OnSubsequentFiles() {
        let directory = std::env::temp_dir().join(format!("regula-lua-needs-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(
            &path,
            "local calls = 0\nregula.norm {\n  id = \"needs-index-test\",\n  description = \"desc\",\n  check = function(file)\n    calls = calls + 1\n    local kind = file:type_kind(\"Box\")\n    file:report { start = 0, finish = 0, message = tostring(calls) .. \":\" .. tostring(kind) }\n  end,\n}\n",
        )
        .unwrap();
        let norms = LuaRuntime::load(std::slice::from_ref(&path), &LuaLimits::default().unwatched()).unwrap();
        let norm = &norms[0];
        let a = SourceFile::parse("A.swift", "struct Box {}\n".to_string());
        let b = SourceFile::parse("B.swift", "struct Other {}\n".to_string());
        let options = Options::default();

        let mut r1 = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&a, &options, &mut r1).unwrap();
        assert!(r1.deferred);
        assert!(norm.needs_index.get());

        // Second file in pass 1 must defer immediately without incrementing `calls`.
        let mut r2 = Reporter::new(norm.id(), Severity::Warning);
        norm.check(&b, &options, &mut r2).unwrap();
        assert!(r2.deferred);

        // Pass 2 runs with index: calls becomes 2 (A) and 3 (B), never 4.
        let index = crate::module::Index::build([crate::module::Declared::of(&a), crate::module::Declared::of(&b)]);
        let mut r3 = Reporter::new(norm.id(), Severity::Warning);
        r3.index = Some(&index);
        norm.check(&a, &options, &mut r3).unwrap();
        assert!(!r3.deferred);
        assert_eq!(r3.findings[0].message, "2:struct");
        let mut r4 = Reporter::new(norm.id(), Severity::Warning);
        r4.index = Some(&index);
        norm.check(&b, &options, &mut r4).unwrap();
        assert!(!r4.deferred);
        assert_eq!(r4.findings[0].message, "3:struct");
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn compileAndLoadWorker_PreserveMetadataAndHandleDynamicIds() {
        let directory = std::env::temp_dir().join(format!("regula-lua-worker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("norm.lua");
        std::fs::write(
            &path,
            "regula.norm {\n  id = \"worker-meta\",\n  description = \"Worker description\",\n  severity = \"error\",\n  autocorrect = \"safe\",\n  url = \"https://example.com/norm\",\n  check = function(file) end,\n}\n",
        )
        .unwrap();
        let limits = LuaLimits::default().unwatched();
        let direct = LuaRuntime::load(std::slice::from_ref(&path), &limits).unwrap();
        let compiled = LuaRuntime::compile(std::slice::from_ref(&path)).unwrap();
        let meta = [WorkerLuaMeta {
            id: direct[0].id(),
            description: direct[0].description(),
            severity: direct[0].default_severity(),
            autocorrect: direct[0].autocorrect(),
            url: direct[0].url(),
            group: direct[0].group(),
        }];
        let worker = LuaRuntime::load_worker(&compiled, &limits, &meta).unwrap();
        assert_eq!(worker[0].id(), direct[0].id());
        assert_eq!(worker[0].description(), "Worker description");
        assert_eq!(worker[0].default_severity(), Severity::Error);
        assert_eq!(worker[0].autocorrect(), Autocorrect::Safe);
        assert_eq!(worker[0].url(), Some("https://example.com/norm"));

        // Unknown ID falls back to full parse_spec without losing metadata.
        let dynamic = LuaRuntime::load_worker(&compiled, &limits, &[]).unwrap();
        assert_eq!(dynamic[0].description(), "Worker description");
        assert_eq!(dynamic[0].autocorrect(), Autocorrect::Safe);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
