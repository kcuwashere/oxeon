# oxeon-compiler

The Oxeon compiler: runs the whole pipeline from source text to a WebAssembly module, and collects the diagnostics from every stage.

```text
source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
```

```rust
let compiled = oxeon_compiler::compile("pub fn double(x: i32) -> i32 { x * 2 }")
    .expect("no errors");
std::fs::write("double.wasm", &compiled.wasm).unwrap();
```

Besides the module, [`Compiled`](https://docs.rs/oxeon-compiler/latest/oxeon_compiler/struct.Compiled.html) describes what the host needs to call it: the exported functions, the Bevy systems and their parameters, and the memory layouts of the structs the mod uses. On errors, `compile` returns the diagnostics instead, which you can print with `Diagnostic::render`.

`compile_with_prelude` also compiles declarations the game provides, such as the bindings the `oxeon` plugin generates for the types it exposes.

To run a module, use [`oxeon-runtime`](https://crates.io/crates/oxeon-runtime). To load mods into a Bevy game, use [`oxeon`](https://crates.io/crates/oxeon), which does both.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
