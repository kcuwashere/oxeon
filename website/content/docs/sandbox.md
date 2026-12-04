# Sandbox architecture

> How Oxeon keeps mods from harming the game: isolated WebAssembly instances, fuel limits, a memory cap, no ambient access, and what happens when a mod fails.

A mod is untrusted code. The game doesn't have to trust it: the worst a mod can do is stop itself.

## Isolation

Each mod runs in its own WebAssembly instance, with its own linear memory: a Wasmtime store natively, a `WebAssembly.Instance` in browsers. A mod can't read or write the game's memory or another mod's. Data crosses only through the host, which copies it in and out.

## Limits

| Limit | Default | Set with |
|---|---|---|
| Fuel per call | 10,000,000 | `RuntimeConfig::fuel_per_instance` |
| Fuel per mod per frame | 100,000,000 | `OxeonPlugin::fuel_per_frame` (`None` for no limit) |
| Time per call | none | `RuntimeConfig::call_time_limit` (native only) |
| Memory per instance | 64 MiB | `RuntimeConfig::max_memory_bytes` (and the module's own maximum) |
| Instances per mod | 4 | `OxeonPlugin::instances_per_mod`: a mod's systems that run at the same time each use an instance, so a mod may use this many times the memory limit; one more call waits for an instance to be free |
| Log arguments per message | 1,024 | fixed |
| Commands, messages, resources and logs per call | 100,000 | `RuntimeConfig::max_recorded_calls` |
| Bytes they copy per call | 16 MiB | `RuntimeConfig::max_recorded_bytes` |

A mod in an infinite loop runs out of fuel instead of freezing the game. All of a mod's calls in a frame share its fuel for the frame as well, so a mod with many systems can't take more of a frame than one with few: a call that finds it used up runs out of fuel, with a message saying it was the frame's. (Since a mod's systems can run at the same time, which call that is can change from frame to frame.)

What a call asks of the game costs fuel too, since the game does work the mod's instructions don't count: each command (`spawn`, `insert`, `despawn`), message, resource and log costs 1,000 fuel, and one more for every 4 bytes it copies out of the mod's memory. So a mod can't make the game spawn a million entities, or copy gigabytes, for a few instructions. One call may also ask for at most 100,000 of them, copying 16 MiB together, however much fuel the game gives it; asking for more fails the call, before anything more is copied.

Fuel counts instructions, not time; copying or filling memory in bulk also costs one fuel for every 16 bytes. A call can still be slow while it spends little fuel. A game that needs a hard bound sets `call_time_limit`: a call that runs longer stops (checked about every 10 ms) and fails as `TimedOut`. It's off by default because checking the time costs compiled code a little speed. Browsers can't interrupt WebAssembly, so it only applies natively.

Growing memory past the cap traps.

## No ambient access

A mod's only imports are the host functions listed in [WebAssembly compilation](/docs/latest/webassembly/). It sees the components, resources and messages the game exposes, the data passed to its systems, and its own types. There's no file system, network, clock or randomness except what the host provides (`Res<Time>`, `rand::random`, seeded by the host). Every host function records a request; the host applies it after the system returns, checking it.

## When a mod fails

A call fails when it panics (`panic!`, `unwrap` on `None`, an out-of-range index, dividing by zero), returns `Err` (see [ECS systems](/docs/latest/ecs-systems/#systems-that-fail)), runs out of fuel or memory, or asks the game for something it can't do.

A mod can catch a panic itself with `std::panic::catch_unwind`, as in Rust: then the call doesn't fail (see the [Standard library](/docs/latest/standard-library/#panics)). Everything below is about failures that reach the host.

**A failed call changes nothing.** What it wrote is dropped, and so are its commands and messages; only what it logged is shown. Everything a call does is checked before any of it is applied, so a call can't fail halfway through being applied either.

**A failure ends the mod's frame.** None of the mod's later systems run until the next frame: they may count on what the failed one didn't do.

**What failed never runs again.** There are no retries: a mod or system that failed stays stopped until the mod is reloaded (a new version starts fresh).

**What happens is the game's choice**, with the `ModFailurePolicy` resource (`OxeonPlugin { failure_policy, .. }`, or changed as the game runs):

- `Strict`, the default: a panic (or a trap Rust panics on too, like dividing by zero) **panics the game**, as a panic in one of its own Bevy systems would; any other failure disables the mod.
- `Always(action)`: the same action every time: `FailureAction::Panic`, `DisableMod`, or `DisableSystem` (that system never runs again; from the next frame the mod's others run on). A game that must keep running whatever mods do, or an editor, uses `Always(DisableMod)`.
- `Custom(handler)`: the game decides each time, from the failure: the mod, the system, the kind.

```rust
app.insert_resource(ModFailurePolicy::Custom(Arc::new(|f: &ModFailure| match f.kind {
    ModFailureKind::Panic => FailureAction::Panic,
    _ => FailureAction::DisableMod,
})));
```

### A mod's panic in the game

A mod's panic carried into the game is a real Rust panic, whose payload is a `ModPanic` (the mod, the system, the message). The game handles it as any other panic: `std::panic::catch_unwind` around the code that runs the mods gets it back, and a panic hook sees it. As after any panic in a Bevy system, the app can't run another frame (Bevy loses the schedule that was running), so catching it is for reporting the failure and saving before the game exits: the world is whole when the panic arrives, and `ModStatus` says which mod failed. A game that must keep running whatever mods do uses `Always(DisableMod)`.

```rust
let result = std::panic::catch_unwind(AssertUnwindSafe(|| app.update()));
if let Err(payload) = result
    && let Some(panic) = payload.downcast_ref::<ModPanic>()
{
    eprintln!("{} failed: {}", panic.failure.name, panic.failure.error);
}
```

`OxeonPlugin` adds a panic hook that prints it as `thread 'main' panicked: mod mods/regen.ox: `regen` failed: panicked at mods/regen.ox:12:9: ..` (the standard hook only prints text), and passes other panics on to the hook that was there before.

### Reports and status

Unless the game panics, each failure is sent as `ModReport::Failed`, with the system, the kind (`Panic`, `Error`, `OutOfFuel`, `TimedOut`, `OutOfMemory`, `Trap`, or `Host` for a request the game couldn't carry out), why, with a panic's message and place as Rust gives them (`panicked at mods/regen.ox:12:9: index out of bounds: the len is 2 but the index is 5`), and what was done; it's logged at the error level too. The `ModStatus` resource says at any time how each mod is doing: running or not, its disabled systems, and its failures. A failed `plugin` means nothing of the mod can run: the mod stops (or the game panics).

What a mod did in earlier frames stays when it stops: the game can't know which of it belonged together. `ModStatus` and the reports are there for the game to decide what to do about it.

## Determinism

No ambient time or randomness, and canonical NaNs, so a mod given the same inputs does the same thing on every platform. `RuntimeConfig::random_seed` makes random numbers repeatable, for tests and replays.

## Hot reload and restarts

A new version that doesn't compile leaves the previous one running. With `OxeonPlugin { restart_on_reload: true, .. }`, reloading or removing a mod also despawns what it spawned and removes its resources, so each version starts from scratch; the playground uses this.
