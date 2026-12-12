# Tools

> The oxeon command, the language server and the VS Code extension, the formatter, and the playground.

## The oxeon command

`oxeon` is the compiler and the package manager in one, as `cargo` and `rustc` are together. Install it with `cargo install oxeon-cli`.

| Command | Does |
|---|---|
| `oxeon new NAME` (`--lib`) | Makes a package in a new folder |
| `oxeon init` (`--lib`) | Makes the current folder a package |
| `oxeon check` | Reports errors and notes, and writes nothing |
| `oxeon run` | Compiles the program and runs `main` in the sandbox |
| `oxeon build` | Writes `target/NAME`, a standalone executable of a program or a game (`--wasm`: the WebAssembly module) |
| `oxeon update` | Moves git dependencies to the newest commits of their branches or tags, in `Oxeon.lock` |
| `oxeon extensions approve [NAME]...` | Approves the package's host extensions (`[extensions]`), shown with their crate and source: `oxeon` builds one only once it's approved, since building it runs its code |
| `oxeon explain CODE` | Says what an error code means (`E0308`), with an example and the fix |
| `oxeon inspect FILE` | Says what an executable from `oxeon build` carries: the program or game, who built it, the runner and the sandbox, without running it |
| `oxeon test` | Runs the `#[test]` functions, as `cargo test` does (a filter picks some by name) |
| `oxeon fmt` | Formats every `.ox` file in `src/` (`--check` lists the ones that would change) |
| `oxeon completions SHELL` | Prints the script for Tab completion in `bash`, `zsh`, `fish` or `powershell` |

In a package, the commands need no file. In a workspace, they work on every member, and `-p NAME` picks one. Given a file instead, they work on that file and the modules it declares: `oxeon check mods/regen.ox` checks a mod, and `oxeon run math.ox fib 10` calls `fib(10)` and prints what it returns.

`oxeon run` and `oxeon test` take the sandbox's settings as options (`--fuel`, `--max-memory`, `--seed`, `--allow`, `--deny`, `--env`, `--fs-read`, `--fs-write`, `--stats`), arguments after `--` go to the program, `--frames` and `--fps` call a function frame after frame, and `check`, `build` and `run` take `--experimental`. `oxeon help COMMAND` describes each one.

## The editor

The Oxeon extension for VS Code (`oxeon.oxeon`, on the Marketplace and Open VSX) includes the language server, `oxeon-lsp`. Other editors that speak the Language Server Protocol can run `oxeon-lsp` themselves.

It knows a whole package at once, and a mod's game:

- Errors from the parser, the type checker and the borrow checker, as you type, in every file of the package.
- Completion, hover with types and docs, signature help, and inferred types as inlay hints.
- Go to definition, go to type definition, find references, rename and go to implementation, across files.
- Symbol search across the workspace, the outline, and the call hierarchy.
- Quick fixes: a misspelled name, an unused variable, an import for a name defined elsewhere, a struct literal's missing fields, a `match`'s missing variants.
- **Run** and **Check** above a package's `main`, and **Run test** above each `#[test]` (**Run tests** above a module of them), which run the `oxeon` command in a terminal.
- `Oxeon.toml`: problems as you type, completion of its tables, keys and values, and each key's docs on hover.

## The formatter

`oxeon fmt`, Format Document in the editor and format on save (on by default in VS Code) all lay out code the way rustfmt lays out Rust, with its default settings. Only whitespace changes, and a file with syntax errors is left alone.

## The playground

The [playground](/play/) runs the compiler, the language server and a small game in a browser tab. Edit a mod and the game reloads it at once. Share links keep the code in the URL. It's a good place to try out the [modding chapters](/book/mods/) without setting up a game.

## Help and reference

- The [reference](/docs/latest/) describes each part of Oxeon in full, and [Errors and troubleshooting](/docs/latest/errors-and-troubleshooting/) explains the error messages.
- The [Oxeon repository](https://github.com/kcuwashere/oxeon) has the source, the issue tracker and the roadmap.
