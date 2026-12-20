# regula

A fast [Swift](https://www.swift.org) linter written in [Rust](https://www.rust-lang.org).

- Parses Swift with a port of the [Swift compiler](https://github.com/swiftlang/swift)'s own parser, so new syntax does not trip it up.
- Configured the way [RuboCop](https://github.com/rubocop/rubocop) is: inherit configurations, pick a style where conventions differ, park existing findings in a todo file and pay them down.
- Fixes what it can, keeping safe fixes apart from unsafe ones.
- Lets a project write its own norms in [Lua](https://www.lua.org).

## Install

Download a binary from [GitHub Releases](https://github.com/corrupt952/regula/releases), or with [mise](https://mise.jdx.dev):

```sh
mise use github:corrupt952/regula
```

To build from source (Rust 1.100 or newer):

```sh
cargo build --release --locked
```

## Usage

```sh
regula check              # report findings
regula fix                # apply safe fixes (--unsafe for the rest)
regula norms              # list every norm and whether it is on
regula explain NORM       # what a norm looks for, with examples and its settings
regula todo               # park the current findings in regula.todo.toml
regula metrics            # size and complexity of every file, type and function
regula test               # run each norm's documented examples, Lua norms included
regula --version          # the installed version
```

`regula --help` and `regula COMMAND --help` list every option. The [documentation page](https://corrupt952.github.io/regula/) covers the commands, settings, Lua API, output formats and every norm; `regula docs --out DIR` writes the same page for the installed version.

regula reads the whole project, the packages it depends on and, on macOS, the SDK's interfaces, so a finding that depends on another file is the same whether you check one file or all of them. Where that information is missing, as on Linux without an SDK, a norm leaves the finding out rather than guess, and regula counts those places on standard error.

To check staged Swift files before each commit, run `regula hook git pre-commit` from `.git/hooks/pre-commit`.

## Configuration

regula reads the nearest `regula.toml` above the current directory.

```toml
include = ["Sources/**/*.swift"]
exclude = ["Sources/Generated/**"]

[norms.function-body-length]
enabled = true
max = 60

[groups.metrics]
severity = "info"

[[overrides]]
files = ["Tests/**"]

[overrides.norms.function-body-length]
max = 80
```

`regula norms NORM` prints a norm's settings, ready to paste. `include` and `exclude` also apply to files named on the command line, and writing `exclude` replaces its default, which leaves out `.build`. Inside a [git](https://git-scm.com) repository, what git ignores is left out too.

`follow_symlinks` is `true` by default, so `regula fix` writes a linked file where its target is, even outside the project; set it to `false` to keep fixes inside.

## Suppression comments

```swift
// regula:disable-next-line no-force-try -- the bundle always has this file
let data = try! Data(contentsOf: url)
```

`disable-line`, `disable-file`, and `disable` ... `enable` around a range work the same way, in `//` comments only.

## Norms in Lua

```lua
regula.norm {
  id = "no-todo",
  description = "Resolve TODO comments",
  check = function(file)
    for _, token in ipairs(file:comments()) do
      if token.text:find("TODO", 1, true) then
        file:report { node = token, message = "Resolve the TODO comment." }
      end
    end
  end,
  examples = { valid = { "let a = 1" }, invalid = { "// TODO: later" } },
}
```

List the file under `lua` in `regula.toml`. `regula types > .luals/regula.d.lua` prints the API for a Lua language server (including `file.tokens`, `file.decls`, `file:exprs()` for parsed Swift expression trees, and `regula.read_json(path)` / `regula.read_plist(path)` for project resources such as `Localizable.xcstrings` and `Info.plist`), and `regula dump FILE` shows what a norm receives. [examples/](examples/) holds more norms.

A norm gets no `io`, no `require`, no `debug` and of `os` only `os.clock`, so a norm from a project you do not trust cannot write files, read outside the project root, or start programs; `regula.read_json` and `regula.read_plist` only read regular files strictly inside the project root (up to 16 MiB, rejecting absolute paths, `..`, and escaping symlinks), cache each parsed file once per run across `setup`, `check`, and worker threads, and return `nil` when a file does not exist. `lua_timeout` and `lua_max_memory` stop a norm that runs too long or takes too much memory. Every Lua norm that checks a Swift file is handed the same `file` table, so a norm must not write to it.

## Editors

`regula lsp` runs a [Language Server Protocol](https://microsoft.github.io/language-server-protocol/) server over standard input and output, with diagnostics, quick fixes and `source.fixAll.regula`. `regula check --stdin PATH` and `regula fix --stdin PATH` check or fix the text on standard input as the file PATH, with the settings of the project PATH is in.

## Coding agents

`regula agents` prints these instructions for `AGENTS.md` or `CLAUDE.md`:

```markdown
## Linting

- Before finishing, check what you changed with `regula check --changed --format json`. Each finding names its norm, file, line and message, and carries its edits when regula can fix it.
- Apply the safe fixes with `regula fix --changed`. Run `regula fix --unsafe` only when asked to.
- When a finding is unclear, run `regula explain NORM`: what the norm looks for, good and bad code, whether regula fixes it, and the settings that apply here.
- Do not edit `regula.toml` or `regula.todo.toml` to make findings go away, and do not run `regula todo`.
- When a finding has to stay, suppress it on that line and say why: `// regula:disable-next-line NORM -- the reason`.
- A file the `exclude` in `regula.toml` matches, or that its `include` does not, is not checked even when you name it or pass it with `--stdin`; regula says on standard error which setting left it out.
- `regula check --stdin PATH` reads the `regula.toml` of the project PATH is in, wherever you run it from.
- regula exits 1 when a finding reaches the fail level (errors by default, warnings too with `--strict`) or a file could not be read, parsed or written, 0 otherwise, 2 on a usage or configuration error, and 3 when a norm failed; the JSON lists warnings either way.
```

To show the findings to [Claude Code](https://code.claude.com/docs) after every edit, add a `PostToolUse` hook to `.claude/settings.json`:

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Edit|Write",
        "hooks": [{ "type": "command", "command": "${CLAUDE_PROJECT_DIR}/.claude/hooks/regula.sh", "args": [] }]
      }
    ]
  }
}
```

and the script `.claude/hooks/regula.sh`, made executable:

```sh
#!/bin/sh
file=$(jq -r '.tool_input.file_path // empty')
case "$file" in
  *.swift) ;;
  *) exit 0 ;;
esac
regula check --strict "$file" >&2
status=$?
[ "$status" -eq 1 ] && exit 2
exit "$status"
```

Claude Code shows a hook's standard error to the agent only when the hook exits 2, so the script turns regula's 1 into 2.

## Developing regula

regula decides from what the Swift language means, never from a guess at a name, a path or a convention, so `clippy.toml` forbids the string matching such guesses are written with. Where the language does decide it, put `#[expect(clippy::disallowed_methods, reason = "...")]` on the narrowest item and name that ground.

## Licence

MIT. The files in `src/swiftparse` whose header says so are ported from [swiftlang/swift](https://github.com/swiftlang/swift) and [swift-syntax](https://github.com/swiftlang/swift-syntax) and are under Apache-2.0 with Runtime Library Exception; see `LICENSE-swift.txt`.
