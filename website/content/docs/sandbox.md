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

A call fails when it panics (`panic!`, `unwrap` on `None`, an out-of-range index, dividing by zero), returns `Err` (see [ECS systems](/docs/latest/ecs-systems/#systems-that-fail)), runs out of fuel or memory, or asks the game for something it can't do.

**A failed call changes nothing.** What it wrote is dropped, and so are its commands and messages; only what it logged is shown. Everything a call does is checked before any of it is applied, so a call can't fail halfway through being applied either.

**A failure ends the mod's frame.** None of the mod's later systems run until the next frame: they may count on what the failed one didn't do.

**What happens next is the game's choice**, with the `ModFailurePolicy` resource (`OxeonPlugin { failure_policy, .. }`, or changed as the game runs):

- `Strict`, the default: a panic (or a trap Rust panics on too, like dividing by zero) **panics the game**, with the mod's message, as a panic in one of its own Bevy systems would; any other failure disables the mod. Nothing a mod does goes on after it failed, and a panic doesn't go unnoticed.
- `Always(action)`: the same action every time: `FailureAction::Panic`, `DisableMod`, `DisableSystem` (the mod's other systems run on) or `Skip` (it all runs again next frame). A game that must keep running whatever mods do, or an editor, uses `Always(DisableMod)`.
- `DisableSystemAfter(n)`: skips failed calls, and disables a system that fails `n` times in a row, for mods whose systems don't depend on each other.
- `Custom(handler)`: the game decides each time, from the failure: the mod, the system, the kind, how many times in a row it failed.

```rust
app.insert_resource(ModFailurePolicy::Custom(Arc::new(|f: &ModFailure| match f.kind {
    ModFailureKind::Panic => FailureAction::Panic,
    ModFailureKind::Error if f.in_a_row < 3 => FailureAction::Skip,
    _ => FailureAction::DisableMod,
})));
```

Unless the game panics, each failure is sent as `ModReport::Failed`, with the system, the kind (`Panic`, `Error`, `OutOfFuel`, `OutOfMemory`, `Trap`, or `Host` for a request the game couldn't carry out), why, with a panic's message and place as Rust gives them (`panicked at mods/regen.ox:12:9: index out of bounds: the len is 2 but the index is 5`), how many times in a row and in all it has failed, and what was done. Every failure is logged at the error level too; one that repeats every frame is summed up once a second. The `ModStatus` resource says at any time how each mod is doing: running or not, its disabled systems, its failures and the latest one.

A failed `plugin` means nothing of the mod can run: skipped, it runs again next frame; otherwise the mod stops. The `EnableMod` message runs a disabled mod, or one of its systems, again; `RestartMod` also runs its `plugin` and `Startup` systems again. Reloading a mod starts its failure counts over.

What a mod did in earlier frames stays when it stops: the game can't know which of it belonged together. `ModStatus` and the reports are there for the game to decide what to do about it.

## Determinism

No ambient time or randomness, and canonical NaNs, so a mod given the same inputs does the same thing on every platform. `RuntimeConfig::random_seed` makes random numbers repeatable, for tests and replays.

## Hot reload and restarts

A new version that doesn't compile leaves the previous one running. With `OxeonPlugin { restart_on_reload: true, .. }`, reloading or removing a mod also despawns what it spawned and removes its resources, so each version starts from scratch; the playground uses this.
