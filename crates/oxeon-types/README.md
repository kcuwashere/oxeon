# oxeon-types

Name resolution and type checking for [Oxeon](https://oxeon.dev).

```text
source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
```

This crate is the `check` arrow:
- `resolve` connects every name to its definition, across modules, `use` imports, and the preludes;
- `check` infers and checks types, including generics, traits, method calls and closures.

The `prelude` module holds Oxeon's core library (`Option`, `Result`, `Vec`), written in Oxeon, and the declarations of the Bevy API mods use. The game's own types come from bindings the `oxeon` plugin generates from Bevy's type registry.

This is an internal crate of the Oxeon compiler, and its API changes between releases without notice. Games should depend on [`oxeon`](https://crates.io/crates/oxeon) instead.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
