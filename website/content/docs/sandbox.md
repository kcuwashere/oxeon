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

A call fails when it traps (a `panic!`, an out-of-range index, division by zero), runs out of fuel or memory, or asks the host for something that doesn't make sense. The call that failed writes nothing back and its commands are dropped, so the game is as it was before the call; logs from before the failure are still shown. The game keeps running.

What happens next is the game's choice, with the `ModFailurePolicy` resource (`OxeonPlugin { failure_policy, .. }`, or changed as the game runs):

- `DisableSystemAfter(n)`, the default with 3: a failed call is skipped and the system runs again next frame; a system that fails `n` times in a row is disabled, and the mod's other systems keep running. A system that panics on the same data, or never finishes, stops after a few frames; one that failed once goes on.
- `Always(action)`: the same action every time: `FailureAction::Skip`, `DisableSystem` or `DisableMod`.
- `Custom(handler)`: the game decides each time, from the failure: the mod, the system, the kind, how many times in a row it failed.

```rust
app.insert_resource(ModFailurePolicy::Custom(Arc::new(|f: &ModFailure| match f.kind {
    ModFailureKind::OutOfFuel => FailureAction::DisableMod,
    _ if f.in_a_row >= 10 => FailureAction::DisableSystem,
    _ => FailureAction::Skip,
})));
```

A system can also fail on purpose: one that returns `Result<(), E>` and gives `Err` (see [ECS systems](/docs/latest/ecs-systems/#systems-that-fail)) is reported the same way, with the kind `Error` and the error's `Display` text, but unlike a trap, what it did before stays, as in Bevy.

Each failure is sent as `ModReport::Failed`, with the system, the kind (`Panic`, `Error`, `OutOfFuel`, `OutOfMemory`, `Trap`, or `Host` for a request the game couldn't carry out), why, with a panic's message and place as Rust gives them (`panicked at mods/regen.ox:12:9: index out of bounds: the len is 2 but the index is 5`), how many times in a row and in all it has failed, and what was done. A failed `plugin` means nothing of the mod can run: skipped, it runs again next frame; otherwise the mod stops. The `EnableMod` message runs a disabled mod, or one of its systems, again; `RestartMod` also runs its `plugin` and `Startup` systems again. Reloading a mod starts its failure counts over.

## Determinism

No ambient time or randomness, and canonical NaNs, so a mod given the same inputs does the same thing on every platform. `RuntimeConfig::random_seed` makes random numbers repeatable, for tests and replays.

## Hot reload and restarts

A new version that doesn't compile leaves the previous one running. With `OxeonPlugin { restart_on_reload: true, .. }`, reloading or removing a mod also despawns what it spawned and removes its resources, so each version starts from scratch; the playground uses this.
