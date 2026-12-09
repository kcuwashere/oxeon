# Code generation (`oxeon-codegen/src`): a map

Facts only; a PR that changes this area keeps this file current. Line numbers are approximate.

## Files
- `lib.rs`: entry points `generate`, `generate_with`, `generate_with_options` (~l.341-390), `CodegenOptions`, `emit_empty_module`; assembles the module (types, imports, tables, data, exports).
- `candidates.rs`: which functions compile (candidates, signatures, generic instances); a function it skips is reported by `OXEON_DEBUG_SKIPS=1`. `instances.rs`: instances, interned data, vtables, function tables, compiling one instance's body.
- `layout.rs`: sizes, alignment and how each type is held (a wasm local for numbers/references, linear memory for structs, enums, tuples). Sized and unsized views of a type must agree here.
- `emit.rs`: one MIR body to wasm (blocks/loops from the MIR graph). `frame.rs`: frame slots shared by locals not alive together.
- `emit/`: `calls.rs` (direct, closure, `dyn`, fn-pointer calls and the intrinsics, `emit_intrinsic` ~l.158), `memory.rs` (places, loads, stores, allocator), `values.rs` (rvalues, arithmetic, casts), `wide.rs` (128-bit inline), `atomics.rs`.
- `schedule.rs`: Bevy systems' order and access conflicts. `threads.rs`: the allocator and thread entry for shared memory. `tests.rs`: unit tests.

## Recipes
- Add an intrinsic: see "Recipes" in `crates/oxeon-mir/src/build/NOTES.md`; the codegen part is a `match` arm in `emit/calls.rs`.
- Add a host import: `oxeon-host` first (module, name, signature, what allows it); codegen and both runtimes read that table.
- New type layout or enum niche: `layout.rs`, then check loads/stores in `emit/memory.rs` and `values.rs`.
- Inspect output: `oxeon build <file> --wat`.

## Traps
- A function that isn't compiled produces a note, not an error; run `oxeon check <file>`.
- Tests that run the module are in `crates/oxeon-compiler/tests/`, with expected output from `rustc`.
