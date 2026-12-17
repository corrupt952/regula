## Linting

- Before finishing, check what you changed with `regula check --changed --format json`. Each finding names its norm, file, line and message, and carries its edits when regula can fix it.
- Apply the safe fixes with `regula fix --changed`. Run `regula fix --unsafe` only when asked to.
- When a finding is unclear, run `regula explain NORM`: what the norm looks for, good and bad code, whether regula fixes it, and the settings that apply here.
- Do not edit `regula.toml` or `regula.todo.toml` to make findings go away, and do not run `regula todo`.
- When a finding has to stay, suppress it on that line and say why: `// regula:disable-next-line NORM -- the reason`.
- A file the `exclude` in `regula.toml` matches, or that its `include` does not, is not checked even when you name it or pass it with `--stdin`; regula says on standard error which setting left it out.
- `regula check --stdin PATH` reads the `regula.toml` of the project PATH is in, wherever you run it from.
- regula exits 1 when a finding reaches the fail level (errors by default, warnings too with `--strict`) or a file could not be read, parsed or written, 0 otherwise, 2 on a usage or configuration error, and 3 when a norm failed; the JSON lists warnings either way.
