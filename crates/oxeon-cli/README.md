# oxeon-cli

The `oxeon` command-line tool: compiles Oxeon source files and runs their functions in the sandbox.

```sh
cargo install oxeon-cli oxeon-standalone
```

`oxeon-standalone` is the runner `oxeon build` puts programs on: without it, an executable carries the whole compiler.

```sh
oxeon check mod.ox          # report errors without producing output
oxeon build mod.ox          # write mod.wasm (or pass -o <path>)
oxeon run mod.ox fib 10     # compile, then call `fib(10)` in the sandbox
```

`run` takes the function's arguments as `10`, `2.5`, `true` or `'x'`, and a path like `math::double` for functions in modules.

## Packages and programs

```sh
oxeon new game              # a package: Oxeon.toml and src/main.ox
oxeon run                   # compile the package and run its `main` in its [sandbox]
oxeon build                 # write target/game, an executable that runs it anywhere
oxeon test                  # run its #[test] functions, as cargo test does
```

A program ends as a Rust program does: a panic prints its message and exits with status 101 (1 from `oxeon run`), `main` returning `Err` prints `Error: ` and the error's `Debug` text with status 1, and `std::process::exit(code)` exits with `code`. What it prints is shown as it prints it.

These print the compiler's intermediate stages, for debugging:

```sh
oxeon lex mod.ox            # tokens
oxeon parse mod.ox          # syntax tree
oxeon mir mod.ox            # the MIR of each function
```

## Tab completion

```sh
source <(oxeon completions bash)    # in ~/.bashrc (zsh: the same, in ~/.zshrc)
oxeon completions fish | source     # in ~/.config/fish/config.fish
```

Completion knows the subcommands and their flags, and offers `.ox` files. For `oxeon run`, it lists the file's functions with their signatures as hints (`fib  fn fib(u32) -> u32`), and offers `true` and `false` for `bool` arguments. `oxeon completions --help` covers PowerShell and elvish too.

Errors are printed with the source lines they point at, in color on a terminal (unless `NO_COLOR` is set). The exit code is non-zero when there are errors.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
