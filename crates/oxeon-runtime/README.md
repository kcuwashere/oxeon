# oxeon-runtime

Runs compiled Oxeon modules in a sandbox: on [Wasmtime](https://wasmtime.dev) natively, and on the browser's own WebAssembly engine when built for `wasm32-unknown-unknown`. Both backends have the same API. It doesn't depend on Bevy.

```rust
use oxeon_runtime::{Runtime, RuntimeConfig, Value};

let compiled = oxeon_compiler::compile("pub fn double(x: i32) -> i32 { x * 2 }").unwrap();
let runtime = Runtime::new(RuntimeConfig::default())?;
let module = runtime.load(&compiled.wasm)?;
let mut instance = runtime.instantiate(&module)?;
assert_eq!(instance.call("double", &[Value::I32(21)])?, [Value::I32(42)]);
```

The runtime owns the sandbox policy:
- **Fuel:** each call gets a budget, so a mod stuck in a loop traps instead of freezing the game. Oxeon's compiler meters every module: functions and loop iterations charge an exported `oxeon_fuel` global, which works in any engine, including browsers, which have no fuel of their own. In the browser, a module without it is refused. Natively, Wasmtime's own fuel is a backstop.
- **A time limit** (native only, off by default): `call_time_limit` stops a call that runs longer, however it spends its fuel, through Wasmtime's epoch interruption.
- **A memory limit:** 64 MiB per instance by default. A mod that tries to grow past it traps. In the browser, a module's memory must declare a maximum within the limit.
- **No ambient authority:** a module gets only the host functions the runtime links explicitly, and no file, network or clock access. With the `wasi` feature (for standalone programs, not mods), `load_program` and `instantiate_program` link WASI Preview 1, limited to what `OsGrants` allows: arguments, standard input, clocks, named environment variables and directories granted for reading or writing; and Oxeon's own functions for TCP and UDP sockets, to and from the hosts and ports listed, and for threads that share the program's memory, up to a number. A program holds at most 1024 sockets and 1024 handles to children and their pipes at once (an editor plugin 256 of each; WASI files aren't capped). A mod is refused all of them when it loads.
- **Identical float results across machines** (native only): NaNs are canonicalized.

Every limit is set in `RuntimeConfig`. A trap, including running out of fuel or memory, is returned as an error, and the host keeps running.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
