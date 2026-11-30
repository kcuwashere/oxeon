# Sandbox architecture

> How Oxeon keeps mods from harming the game: isolated WebAssembly instances, fuel limits, a memory cap, no ambient access, and what happens when a mod fails.

A mod is untrusted code. The game doesn't have to trust it: the worst a mod can do is stop itself.

## Isolation

Each mod runs in its own WebAssembly instance, with its own linear memory: a Wasmtime store natively, a `WebAssembly.Instance` in browsers. A mod can't read or write the game's memory or another mod's. Data crosses only through the host, which copies it in and out.

## Limits

| Limit | Default | Set with |
|---|---|---|
| Fuel per call | 10,000,000 | `RuntimeConfig::fuel_per_instance` |
| Memory per mod | 64 MiB | `RuntimeConfig::max_memory_bytes` (and the module's own maximum) |
| Log arguments per message | 1,024 | fixed |

A mod in an infinite loop runs out of fuel instead of freezing the game. Growing memory past the cap traps.

## No ambient access

A mod's only imports are the host functions listed in [WebAssembly compilation](/docs/latest/webassembly/). It sees the components, resources and messages the game exposes, the data passed to its systems, and its own types. There's no file system, network, clock or randomness except what the host provides (`Res<Time>`, `rand::random`, seeded by the host). Every host function records a request; the host applies it after the system returns, checking it.

## When a mod fails

A trap (a `panic!`, an out-of-range index, division by zero), running out of fuel or a host request that doesn't make sense disables that mod. The call that failed writes nothing back, its commands are dropped, and the game keeps running. `ModReport::Disabled` says which system failed and why, with a panic's message and place as Rust gives them (`panicked at mods/regen.ox:12:9: index out of bounds: the len is 2 but the index is 5`); logs from before the failure are still shown.

## Determinism

No ambient time or randomness, and canonical NaNs, so a mod given the same inputs does the same thing on every platform. `RuntimeConfig::random_seed` makes random numbers repeatable, for tests and replays.

## Hot reload and restarts

A new version that doesn't compile leaves the previous one running. With `OxeonPlugin { restart_on_reload: true, .. }`, reloading or removing a mod also despawns what it spawned and removes its resources, so each version starts from scratch; the playground uses this.
