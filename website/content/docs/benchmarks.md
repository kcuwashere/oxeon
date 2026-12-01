# Performance and benchmarks

> How long Oxeon takes to compile a mod, how fast compiled mods run next to native Rust, and what a mod system costs per frame next to a native Bevy system, with the numbers and how to reproduce them.

These numbers come from `crates/oxeon/examples/bench.rs`, run in release mode on a desktop x86-64 CPU (Intel Core Ultra 9 285K) under Linux, with Oxeon's development version just after 0.0.6 and its native runtime (Wasmtime). Each one is the median of several runs after a warm-up. Run them on your machine with:

```sh
cargo run --release -p oxeon --example bench
```

## Compiling

How long compiling a mod takes, with the Bevy prelude, as a game compiles it when the mod loads or changes. The mods are the docs' practical examples and the test suite's mods.

| Source | Lines | Time |
|---|---|---|
| `docs/poison.ox` | 46 | 9.51 ms |
| `docs/regen.ox` | 16 | 9.30 ms |
| `docs/spawner.ox` | 26 | 9.41 ms |
| `mods/broken.ox` | 5 | 9.04 ms |
| `mods/changes.ox` | 28 | 9.35 ms |
| `mods/commands.ox` | 27 | 9.52 ms |
| `mods/messages.ox` | 36 | 9.47 ms |
| `mods/option.ox` | 16 | 9.86 ms |
| `mods/poison.ox` | 28 | 9.30 ms |
| `mods/regen.ox` | 17 | 9.15 ms |
| `mods/spin.ox` | 12 | 9.17 ms |
| `mods/tiers.ox` | 34 | 9.23 ms |
| `mods/lists.ox` | 40 | 9.59 ms |
| `mods/regen.ox` | 10 | 9.30 ms |

Compiling takes about 9 ms whatever the mod's size: most of it is the prelude, which is parsed and resolved again for every mod. Of a small program's 10 ms, parsing the prelude takes about 3.5 ms, resolving names 3 ms, and type checking under 2 ms (the prelude's functions are only type-checked when the program uses them). The prelude has grown a lot (text, the math library, `std::fmt`, `std::cmp`, `From`, `HashMap` and `HashSet`, all written in Oxeon), so caching the parsed and resolved prelude across compiles is the next step; since the time hardly depends on the mod, most of it would go. Even now, compiling is fast enough to recompile on every keystroke, which is what the [playground](/play/) does.

## Running

The same functions in Oxeon (compiled to WebAssembly, run by Wasmtime with fuel counting) and in native Rust (`--release`).

| Function | Oxeon | Native Rust | Ratio |
|---|---|---|---|
| `fib(27)` | 1.15 ms | 0.28 ms | 4.1× |
| `primes below 100,000` | 3.33 ms | 3.32 ms | 1.0× |
| `waves(1,000,000): sin, cos, sqrt` | 117.57 ms | 3.38 ms | 34.8× |
| `vectors(1,000,000): push, then sum` | 3.65 ms | 0.27 ms | 13.7× |

- **Integer loops** run at native speed: Wasmtime compiles WebAssembly to machine code.
- **Function calls** cost more: each one charges fuel and checks it, which is how an infinite recursion is stopped.
- **`sin` and `cos`** are implemented in Oxeon itself (after fdlibm), because WebAssembly has no instructions for them; native Rust uses the platform's optimized math library. `sqrt` is a WebAssembly instruction and costs the same as natively.
- **`Vec`** is written in Oxeon on memory intrinsics, with a bounds check per access; native Rust's iterators avoid both.

## A system each frame

A mod's system against the same system in native Bevy, each moving every entity's `Mover` component (four `f32` fields), with the frame time measured for the whole app.

| Entities | Mod system | Native system | Empty frame |
|---|---|---|---|
| 100 | 55.6 µs | 4.4 µs | 4.3 µs |
| 1000 | 483.5 µs | 5.2 µs | 4.3 µs |
| 10000 | 4777.8 µs | 13.9 µs | 4.3 µs |

A native system's cost hardly changes with 10,000 entities; a mod's grows at about 0.5 µs per entity. Almost all of it is the boundary: each frame, the query's rows are read through Bevy reflection into the mod's memory, and the changed values are written back the same way. The mod's own code is a small part. Copying components as raw bytes when their layout allows it, instead of field by field through reflection, is the planned improvement. Until then, a mod system that touches a few hundred entities each frame costs well under a frame's budget (16 ms at 60 frames per second); one that touches tens of thousands should filter its query (`Changed`, `With`) or do its work every few frames.

## In browsers

On the web, mods run on the browser's own WebAssembly engine instead of Wasmtime, and the compiler itself runs as WebAssembly. These benchmarks don't cover browsers yet; measuring them in the playground is planned.
