# Example Lua Norms

These examples demonstrate project-specific norms that belong in a project's own repository rather than in regula's built-in suite. Each file is self-documented and verified by `regula test`.

| File | Rule | Lua APIs demonstrated |
|---|---|---|
| [`no-hardcoded-color.lua`](no-hardcoded-color.lua) | Enforce design-system color tokens instead of hardcoded `Color`, `UIColor`, or `NSColor` values | `file.text:find` guard, `setup(options)`, typed `options`, `file:exprs("member")`, `file:exprs("call")` with argument labels |
| [`value-type-state.lua`](value-type-state.lua) | Keep `*State` and `*Snapshot` structs free of `class` and `actor` stored properties | `file.text:find` guard, `file.decls`, `file:children()`, deferred 2-pass `file:type_kind()`, `known_problems` |
| [`todo-requires-issue.lua`](todo-requires-issue.lua) | Require an issue tracker reference (such as `#123` or `APP-42`) on `TODO` and `FIXME` comments | `file.text:find` guard, `file:comments()` without `file.tokens`, `setup(options)`, `regula.match()` |
| [`prefer-string-localized.lua`](prefer-string-localized.lua) | Migrate `NSLocalizedString` to `String(localized:)` with a safe autofix for plain two-argument calls | `file.text:find` guard, `file:exprs("call")`, `autocorrect = "safe"`, `fix`, `examples.fixed` |
| [`known-feature-flag.lua`](known-feature-flag.lua) | Verify string-literal flags passed to `FeatureFlags.isEnabled(_:)` against [`feature-flags.json`](feature-flags.json) | `regula.read_json()` cached in `setup()`, `file.text:find` guard, `file:exprs("call")` |

## Usage

Copy the norms you want into your project (for example under `Scripts/regula/`), list them in `regula.toml`, and adapt options or examples to match your codebase:

```toml
lua = [
  "Scripts/regula/no-hardcoded-color.lua",
  "Scripts/regula/todo-requires-issue.lua",
]

[norms.no-hardcoded-color]
allowed_members = ["clear", "primary", "secondary", "brandAccent"]

[norms.todo-requires-issue]
issue_pattern = "APP-[0-9]+"
```

Run `regula test` to verify every norm's `examples` (including `valid`, `invalid` with `^^^` markers, and `fixed` pairs), and run `regula types > .luals/regula.d.lua` to enable LuaLS completion and type checking.

## Performance Guidelines

- **Guard early with plain string search**: check `file.text:find("...", 1, true)` at the top of `check(file)` before reading `file.decls`, `file:exprs()`, or `file:comments()`. Files that cannot match return immediately without building Lua tables.
- **Avoid `file.tokens`**: reading `file.tokens` materializes every token in the file. Prefer `file:comments()`, `file:exprs(kind)`, `file:dotted_uses(path, needs_call)`, or `file:token_at(offset)`.
- **Precompute in `setup(options)`**: build lookup tables, regex strings, and load project files with `regula.read_json()` or `regula.read_plist()` in `setup` rather than inside `check`.
- **Defer `file:type_kind(name)` until narrowed**: calling `file:type_kind()` triggers a 2-pass re-run after all declarations are collected, so filter by text and declaration shape first.
