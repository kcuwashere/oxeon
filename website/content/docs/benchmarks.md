# Performance and benchmarks

> How long Oxeon takes to compile a mod, how fast compiled mods run next to native Rust, and what a mod system costs per frame next to a native Bevy system, with the numbers and how to reproduce them.

These numbers come from `crates/oxeon/examples/bench.rs`, run in release mode on a desktop x86-64 CPU (Intel Core Ultra 9 285K) under Linux, with Oxeon's development version just after 0.0.11 and its native runtime (Wasmtime). Each one is the median of several runs after a warm-up. Run them on your machine with:

```sh
cargo run --release -p oxeon --example bench
```

## Compiling

How long compiling a mod takes, with the Bevy prelude, as a game compiles it when the mod loads or changes. The mods are the docs' practical examples and the test suite's mods.

| Source | Lines | Time |
|---|---|---|
| `docs/poison.ox` | 46 | 6.65 ms |
| `docs/regen.ox` | 16 | 6.48 ms |
| `docs/spawner.ox` | 26 | 6.62 ms |
| `mods/broken.ox` | 5 | 6.30 ms |
| `mods/changes.ox` | 28 | 6.51 ms |
| `mods/commands.ox` | 27 | 6.72 ms |
| `mods/messages.ox` | 36 | 6.58 ms |
| `mods/option.ox` | 16 | 6.63 ms |
| `mods/poison.ox` | 28 | 6.54 ms |
| `mods/regen.ox` | 17 | 6.58 ms |
| `mods/spin.ox` | 12 | 6.50 ms |
| `mods/tiers.ox` | 34 | 6.52 ms |
| `mods/lists.ox` | 40 | 6.82 ms |
| `mods/regen.ox` | 10 | 6.90 ms |

Compiling takes about 6.6 ms whatever the mod's size. Nearly all of it is the prelude, which every mod is compiled with. It's parsed once and kept (a game parses it with its first mod); its function bodies are only type-checked, and only compiled, when the program uses them. Its names are still resolved for each compile, about 3 ms: resolving the prelude once, as it's parsed once, is the next step. (0.0.11 took 11.5 ms, after its standard library additions made the prelude half as big again; skipping the prelude functions a program doesn't use in code generation, and faster hash tables, brought it back.) Even now, compiling is fast enough to recompile on every keystroke, which is what the [playground](/play/) does.

## Running

The same functions in Oxeon (compiled to WebAssembly, run by Wasmtime with fuel counting) and in native Rust (`--release`).

| Function | Oxeon | Native Rust | Ratio |
|---|---|---|---|
| `fib(27)` | 1.01 ms | 0.27 ms | 3.8× |
| `primes below 100,000` | 3.17 ms | 3.19 ms | 1.0× |
| `waves(1,000,000): sin, cos, sqrt` | 114.00 ms | 3.19 ms | 35.7× |
| `vectors(1,000,000): push, then sum` | 3.27 ms | 0.25 ms | 13.0× |

- **Integer loops** run at native speed: Wasmtime compiles WebAssembly to machine code.
- **Function calls** cost more: each one charges fuel and checks it, which is how an infinite recursion is stopped.
- **`sin` and `cos`** are implemented in Oxeon itself (after fdlibm), because WebAssembly has no instructions for them; native Rust uses the platform's optimized math library. `sqrt` is a WebAssembly instruction and costs the same as natively.
- **`Vec`** is written in Oxeon on memory intrinsics, with a bounds check per access; native Rust's iterators avoid both.
- **Overflow checks** are on, as in Rust's debug builds ([Variables and types](/docs/latest/variables-and-types/)). Turning them off (`[profile] overflow-checks = false`) changes none of these times by more than the 3% they vary between runs. They do use fuel, which counts instructions: a loop of additions and multiplications, then a `sum`, uses about 20% more.

## A system each frame

A mod's system against the same system in native Bevy, each moving every entity's `Mover` component (four `f32` fields), with the frame time measured for the whole app.

| Entities | Mod system | Native system | Empty frame |
|---|---|---|---|
| 100 | 20.3 µs | 3.4 µs | 3.3 µs |
| 1000 | 158.1 µs | 4.3 µs | 3.3 µs |
| 10000 | 1583.1 µs | 12.4 µs | 3.3 µs |

A native system's cost hardly changes with 10,000 entities; a mod's grows at about 0.16 µs per entity (0.5 µs in 0.0.10, before changed fields were written back in place and nothing was copied per row). Almost all of it is the boundary: each frame, the query's rows are read through Bevy reflection into the mod's memory, and the changed values are written back the same way. The mod's own code is a small part. Copying components as raw bytes when their layout allows it, instead of field by field through reflection, is the planned improvement. Until then, a mod system that touches a few hundred entities each frame costs well under a frame's budget (16 ms at 60 frames per second); one that touches tens of thousands should filter its query (`Changed`, `With`) or do its work every few frames.

## In browsers

On the web, mods run on the browser's own WebAssembly engine instead of Wasmtime, and the compiler itself runs as WebAssembly. These benchmarks don't cover browsers yet; measuring them in the playground is planned.
