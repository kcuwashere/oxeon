# oxeon-cli

The `oxeon` command-line tool: compiles Oxeon source files and runs their functions in the sandbox.

```sh
cargo install oxeon-cli
```

```sh
oxeon check mod.ox          # report errors without producing output
oxeon build mod.ox          # write mod.wasm (or pass -o <path>)
oxeon run mod.ox fib 10     # compile, then call `fib(10)` in the sandbox
```

`run` takes the function's arguments as `10`, `2.5`, `true` or `'x'`, and a path like `math::double` for functions in modules.

These print the compiler's intermediate stages, for debugging:

```sh
oxeon lex mod.ox            # tokens
oxeon parse mod.ox          # syntax tree
oxeon mir mod.ox            # the MIR of each function
```

Errors are printed with the source lines they point at, in color on a terminal (unless `NO_COLOR` is set). The exit code is non-zero when there are errors.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
