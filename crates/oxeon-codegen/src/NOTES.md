# Code generation (`oxeon-codegen/src`): a map

Facts only; a PR that changes this area keeps this file current. Line numbers are approximate.

## Files
- `lib.rs`: entry points `generate`, `generate_with`, `generate_with_options` (~l.341-390), `CodegenOptions`, `emit_empty_module`; assembles the module (types, imports, tables, data, exports).
- `candidates.rs`: which functions compile (candidates, signatures, generic instances); a function it skips is reported by `OXEON_DEBUG_SKIPS=1`. `instances.rs`: instances, interned data, vtables, function tables, compiling one instance's body.
- `layout.rs`: sizes, alignment and how each type is held (a wasm local for numbers/references, linear memory for structs, enums, tuples). Sized and unsized views of a type must agree here.
- `emit.rs`: one MIR body to wasm (blocks/loops from the MIR graph). `frame.rs`: frame slots shared by locals not alive together; a local no statement or terminator mentions (`oxeon_mir::used_locals`) gets none. After emitting, `forward_locals` turns `local.set n; local.get n` into nothing (the only read of `n`) or `local.tee n`, outside the cleanup's registering. `fuel_charges` puts the charges: each stretch (the function, a loop's body on each turn, a long arm of an `if`, an arm ending in `unreachable`, a panic's) charges all its instructions where it starts, so the fuel stays an upper bound; a short arm joins its parent's charge.
- `emit/`: `calls.rs` (direct, closure, `dyn`, fn-pointer calls and the intrinsics, `emit_intrinsic` ~l.158), `memory.rs` (places, loads, stores, allocator; `copy_small` folds `local + k` addresses into the loads' and stores' offsets when `simple_address` finds them unpatched), `values.rs` (rvalues, arithmetic, casts), `wide.rs` (128-bit inline), `atomics.rs`.
- `schedule.rs`: Bevy systems' schedules, order and access conflicts. `plan` reads the root's `plugin`, following calls to functions whose first parameter is `&mut App` (a dependency's `plugin` too), and names each system by its `DefId` (`res.use_at` on the path's last segment, so any path works: `self::`, `crate::`, `super::`, a `use`d or renamed name; `self::`/`super::` in a block with a `use` go from the named module around it, `resolve/paths.rs`'s `named_module`); `lib.rs` turns them into export names (`s::tick`, a dependency's `__oxeon_crates::..::tick`) for `SystemInfo`. A dependency's function (inside the `#[oxeon_extern]` module) is a system only when added. `plan` is static: a call under `if`, `match` or a loop is followed as if it always ran, and each helper is followed once (so recursion ends, and a helper called twice adds its systems once). Not followed yet: `app.add_plugins(MyPlugin)`, a helper whose `App` isn't its first parameter (`fn f(n: u32, app: &mut App)`), and methods (`Self::setup(app)`). Systems are keyed by `DefId` throughout codegen (`schedules_of`, `system_names`), never by export name: a function `plan` adds that isn't a candidate (a generic one) has no export name. A function added to several schedules gets one `SystemInfo` per schedule (Bevy runs it in each); the runtime's `ModReport::Loaded` lists its name once. `threads.rs`: the allocator and thread entry for shared memory. `tests.rs`: unit tests.

## Recipes
- Add an intrinsic: see "Recipes" in `crates/oxeon-mir/src/build/NOTES.md`; the codegen part is a `match` arm in `emit/calls.rs`.
- Add a host import: `oxeon-host` first (module, name, signature, what allows it); codegen and both runtimes read that table.
- New type layout or enum niche: `layout.rs`, then check loads/stores in `emit/memory.rs` and `values.rs`.
- Inspect output: `oxeon build <file> --wat`.

## Traps
- A function that isn't compiled produces a note, not an error; run `oxeon check <file>`.
- Tests that run the module are in `crates/oxeon-compiler/tests/`, with expected output from `rustc`.
