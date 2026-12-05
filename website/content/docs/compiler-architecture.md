# Compiler architecture

> The crates that make up Oxeon, how they depend on each other, and why the compiler and runtime don't depend on Bevy.

```text
oxeon-diagnostics   spans, diagnostics, rustc-style rendering
oxeon-syntax        lexer (logos), parser, AST, formatter, format strings
oxeon-types         name resolution, the type checker, the prelude
oxeon-mir           MIR lowering, the borrow checker
oxeon-codegen       WebAssembly generation (wasm-encoder)
oxeon-compiler      the driver: source (one file, or a program's files and crates) to module, with metadata for the host
oxeon-runtime       Wasmtime natively, WebAssembly in browsers; fuel, memory, host calls
oxeon               the Bevy plugin: bindings, systems, assets, hot reload
oxeon-lsp           the language server (also built for browsers)
oxeon-package       Oxeon.toml, packages and workspaces
oxeon-cli           the `oxeon` command: compiler and package manager
```

Only `oxeon` depends on Bevy. Keeping Bevy out of the compiler and runtime keeps them fast to build, lets the CLI and the language server work without a game, and confines Bevy's breaking changes to one crate.

## The prelude

The prelude is Oxeon source text, compiled with every mod: `Option`, `Result`, `Vec`, `Box`, the number methods, the float math functions (after fdlibm), the math types, `rand`, and the operator traits. It's compiled on demand, so a mod only pays for what it uses. Low-level operations are intrinsics (`__alloc`, `__sqrt`, `__random`, ...), declared with `#[intrinsic]` and no body, that code generation turns into WebAssembly instructions or host calls. The items the compiler relies on (`Option`, `Vec`, `Formatter`, `drop_in_place`, ...) carry `#[lang = ".."]` attributes, and the compiler finds them by those, never by name.

## The host side

`oxeon-compiler` returns, with the module: the exported functions and systems (with each parameter's layout), struct layouts, the types each command refers to, logging call sites, and notes about anything it couldn't compile yet. The `oxeon` plugin uses these to copy data in and out of the module, apply commands and format logs, so the module itself never calls into Bevy.

## Tooling

The language server reuses the compiler's front end: diagnostics, go to definition and type definition, references, completion, rename, hover, signature help, inlay hints, semantic tokens, quick fixes and formatting. The playground runs it in a browser worker.

The source code is on [GitHub](https://github.com/kcuwashere/oxeon), and each crate is documented on [docs.rs](https://docs.rs/oxeon).
