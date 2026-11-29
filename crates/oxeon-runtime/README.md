# oxeon-runtime

Runs compiled Oxeon modules in a sandbox, on [Wasmtime](https://wasmtime.dev). It doesn't depend on Bevy.

```rust
use oxeon_runtime::{Runtime, RuntimeConfig, Value};

let compiled = oxeon_compiler::compile("pub fn double(x: i32) -> i32 { x * 2 }").unwrap();
let runtime = Runtime::new(RuntimeConfig::default())?;
let module = runtime.load(&compiled.wasm)?;
let mut instance = runtime.instantiate(&module)?;
assert_eq!(instance.call("double", &[Value::I32(21)])?, [Value::I32(42)]);
```

The runtime owns the sandbox policy:
- **Fuel:** each call gets a budget, so a mod stuck in a loop traps instead of freezing the game.
- **A memory limit:** 64 MiB per instance by default. A mod that tries to grow past it traps.
- **No ambient authority:** a module gets only the host functions the runtime links explicitly, and no file, network or clock access.
- **Identical float results across machines:** NaNs are canonicalized.

Every limit is set in `RuntimeConfig`. A trap, including running out of fuel or memory, is returned as an error, and the host keeps running.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
