# The Bevy plugin (`crates/oxeon/src`): a map

Facts only; add a line when a PR learns something a later agent would need.

## Files
- `lib.rs`: `OxeonPlugin`, `OxeonAppExt` (`expose_to_mods`, `expose_message_to_mods`, `expose_method_to_mods`, `expose_bevy_to_mods`; trait ~l.261-324, impl ~l.379-460), loading mods as assets.
- `bindings.rs`: Oxeon declarations for the game's types, generated at runtime from Bevy's type registry (after all plugins registered). `BUILTINS` (~l.527): Bevy types by type path with their derives and constructors/methods source.
- `bridge.rs`: copies a system's data into the mod's memory and back, through reflection and the compiler's `Layout`s; checked reads. `values.rs`: scalars. `heap.rs`: `String`/`Vec` fields, copied into the call's heap after the rows. Enums and `Option` cross by variant name.
- `systems.rs`: a mod's systems as Bevy systems built at runtime (access from the parameters, so Bevy parallelises them); fuel, time limit and host-call caps per call. `components.rs`/`reflect.rs`: a mod's own structs as dynamic components `{mod path}::{Name}`. `messages.rs`: game and mod messages. `save.rs`: saving what mods hold, by field name. `failures.rs`: `ModFailurePolicy`; a failed call changes nothing and never runs again.
- `handles.rs`: `Handle<A>` as per-mod ids (`HandleTable`): `id_of`, `handle`, `loaded`; an id is checked to be one the mod was given and of the field's asset type. `asset.rs`: `AssetServer::load`, needs the `assets` capability, game asset folders only.
- `events.rs`: the game's events for mods' observers (`expose_event_to_mods`, `EventFns` per type); `systems::observer::<E>` builds a mod observer (`On<E>` first, `schedule == OBSERVER`) on the same `Runner` as systems; `Installed.observers` are despawned on unload/reload. Lifecycle events (`On<Add<T>>`: the compiler marks `SystemParam::On { lifecycle }` by the library's lang items, so a mod's `mine::Remove<T>` isn't one; `events::lifecycle` parses the name; no components is refused, as Bevy would make it a global observer) need no exposing: `systems::lifecycle_observer::<Add<()>>` with `Observer::with_components`, the mod getting only the entity (`Param::Lifecycle`; its `Add<B>` is `{ entity, PhantomData }`). Observers are installed before `Startup` systems run.
- `methods.rs`: the game's methods on its resources (`expose_method_to_mods`): the bindings declare each in an `impl` whose body calls `HostTable.call`; they run on copies of the resources.

## A newly exposed type
- A game's own component/resource/message: `app.expose_to_mods::<T>()` (needs `Reflect`, registered); it derives `Debug` only (derives can't be read from the registry).
- A Bevy built-in: add a `b(path, derives, methods)` row to `BUILTINS` in `bindings.rs`, its Oxeon constructors in `oxeon_compiler::bevy_builtins` (`library/bevy/*.ox`), register the type in `expose_bevy_to_mods`, then `scripts/gen-library.sh` rewrites `library/bevy/builtins.gen.ox` (`crates/oxeon/tests/builtins.rs` fails when stale). Types are named by path, so the crate needs no `bevy_sprite` dependency.
- Bevy UI (`Node`, `Text`, colors) and `ChildOf`: `ui(..)` rows in `BUILTINS` get an `impl Default` written from Bevy's `ReflectDefault` value (`bevy_defaults`), and a row's `hidden` fields (`Node`'s grid) aren't declared: inserts start from Bevy's default (`FromReflect` with `#[reflect(Default)]`), so a mod inserting a whole `Node` resets them; `&mut Node` writes keep them. `ChildOf` cycles are refused before a call's commands apply (`bridge::refuse_child_of_cycles`); a self or gone parent is Bevy's (removed, warned). Tests: `tests/ui.rs`.
- `Entity` fields of game types cross as their bits (`bridge::entity`); provisional ids are resolved before (`resolve_entities`). Immutable components (`ChildOf`) can't be taken `&mut` (systems.rs).
- Methods on Bevy resources (`ButtonInput<KeyCode>::pressed`): an `expose_method_to_mods` call in `expose_bevy_to_mods`; a method the game gives again replaces Bevy's.

## Tests and examples
- `tests/{fields,handles,methods,builtins,plugin,events}.rs`; every mod in `examples/assets/mods/<name>.ox` needs `examples/<name>.rs` and is run by `tests/examples.rs`.
- Mods are refused the OS layer (compiler, plugin, packages and LSP agree); see `docs/PROGRAMS.md` section 8 for the plan and decisions.
