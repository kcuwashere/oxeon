# Performance and benchmarks

> How long Oxeon takes to compile a mod, how fast compiled mods run next to native Rust, and what a mod system costs per frame next to a native Bevy system, with the numbers and how to reproduce them.

These numbers come from `crates/oxeon/examples/bench.rs`, run in release mode on a desktop x86-64 CPU (Intel Core Ultra 9 285K) under Linux, with Oxeon's development version just before 0.0.11 and its native runtime (Wasmtime). Each one is the median of several runs after a warm-up. Run them on your machine with:

```sh
cargo run --release -p oxeon --example bench
```

## Compiling

How long compiling a mod takes, with the Bevy prelude, as a game compiles it when the mod loads or changes. The mods are the docs' practical examples and the test suite's mods.

| Source | Lines | Time |
|---|---|---|
| `docs/poison.ox` | 46 | 11.59 ms |
| `docs/regen.ox` | 16 | 11.37 ms |
| `docs/spawner.ox` | 26 | 11.60 ms |
| `mods/broken.ox` | 5 | 11.30 ms |
| `mods/changes.ox` | 28 | 11.44 ms |
| `mods/commands.ox` | 27 | 11.74 ms |
| `mods/messages.ox` | 36 | 11.39 ms |
| `mods/option.ox` | 16 | 11.57 ms |
| `mods/poison.ox` | 28 | 11.73 ms |
| `mods/regen.ox` | 17 | 11.65 ms |
| `mods/spin.ox` | 12 | 11.57 ms |
| `mods/tiers.ox` | 34 | 11.65 ms |
| `mods/lists.ox` | 40 | 12.24 ms |
| `mods/regen.ox` | 10 | 11.84 ms |

Compiling takes about 11.5 ms whatever the mod's size. Nearly all of it is the prelude, which every mod is compiled with. It's parsed once and kept (a game parses it with its first mod), but its names are resolved, its signatures checked and its declarations walked again for each compile. So the time grows with the prelude: 0.0.11's standard library additions (the integer methods, `TryFrom`, iterator adapters) made it half as big again, and compiling went from 6.6 ms in 0.0.10 to 11.5 ms. Resolving the prelude once, as it's parsed once, is the next step; resolving its names alone takes about 5 ms. Even now, compiling is fast enough to recompile on every keystroke, which is what the [playground](/play/) does.

## Running

The same functions in Oxeon (compiled to WebAssembly, run by Wasmtime with fuel counting) and in native Rust (`--release`).

| Function | Oxeon | Native Rust | Ratio |
|---|---|---|---|
| `fib(27)` | 0.97 ms | 0.27 ms | 3.6× |
| `primes below 100,000` | 3.21 ms | 3.19 ms | 1.0× |
| `waves(1,000,000): sin, cos, sqrt` | 114.77 ms | 3.23 ms | 35.6× |
| `vectors(1,000,000): push, then sum` | 3.25 ms | 0.25 ms | 13.0× |

- **Integer loops** run at native speed: Wasmtime compiles WebAssembly to machine code.
- **Function calls** cost more: each one charges fuel and checks it, which is how an infinite recursion is stopped.
- **`sin` and `cos`** are implemented in Oxeon itself (after fdlibm), because WebAssembly has no instructions for them; native Rust uses the platform's optimized math library. `sqrt` is a WebAssembly instruction and costs the same as natively.
- **`Vec`** is written in Oxeon on memory intrinsics, with a bounds check per access; native Rust's iterators avoid both.

## A system each frame

A mod's system against the same system in native Bevy, each moving every entity's `Mover` component (four `f32` fields), with the frame time measured for the whole app.

| Entities | Mod system | Native system | Empty frame |
|---|---|---|---|
| 100 | 20.4 µs | 3.5 µs | 3.5 µs |
| 1000 | 162.3 µs | 4.3 µs | 3.5 µs |
| 10000 | 1675.8 µs | 13.0 µs | 3.5 µs |

A native system's cost hardly changes with 10,000 entities; a mod's grows at about 0.16 µs per entity (0.5 µs in 0.0.10, before changed fields were written back in place and nothing was copied per row). Almost all of it is the boundary: each frame, the query's rows are read through Bevy reflection into the mod's memory, and the changed values are written back the same way. The mod's own code is a small part. Copying components as raw bytes when their layout allows it, instead of field by field through reflection, is the planned improvement. Until then, a mod system that touches a few hundred entities each frame costs well under a frame's budget (16 ms at 60 frames per second); one that touches tens of thousands should filter its query (`Changed`, `With`) or do its work every few frames.

## In browsers

On the web, mods run on the browser's own WebAssembly engine instead of Wasmtime, and the compiler itself runs as WebAssembly. These benchmarks don't cover browsers yet; measuring them in the playground is planned.
