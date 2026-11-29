# oxeon-codegen

WebAssembly code generation for [Oxeon](https://oxeon.dev).

```text
source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
```

This crate is the last arrow. It turns each function's MIR back into WebAssembly's structured control flow. It compiles generic code once per set of type arguments (monomorphization), and `dyn Trait` calls through a table of functions. It also describes the module's Bevy systems and memory layouts, so the host knows how to call them.

The module's calling convention for systems is documented in the crate docs.

This is an internal crate of the Oxeon compiler, and its API changes between releases without notice. Games should depend on [`oxeon`](https://crates.io/crates/oxeon) instead.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
