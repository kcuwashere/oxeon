# Error messages and troubleshooting

> What Oxeon's errors and notes mean, and how to fix the common ones: type errors, borrow errors, functions that aren't compiled yet, mods that stop, and problems in the game's bindings.

Oxeon reports errors as rustc does: a message with its code (`error[E0308]`), the code it points at, and often a help line. `oxeon explain E0308` says what a code means, with an example and the fix, and the [error index](/docs/latest/error-index/) lists them all. The editor shows them as you type; `oxeon check file.ox` prints them; a game logs them and sends them in `ModReport::CompileFailed`.

## Errors

| Message | What to do |
|---|---|
| mismatched types: expected `f32`, found `{integer}` | Use a value of the expected type (`1.0`, not `1`), or convert with `as` |
| use of moved value `x`, borrow of moved value `x` | `x` moved earlier; borrow it (`&x`), clone it, or derive `Copy` for small types |
| cannot borrow `x` as mutable, as `x` isn't declared `mut` | Declare it `let mut x` (the quick fix does this) |
| cannot borrow `v` as mutable because it is also borrowed | Finish using the other borrow first; borrows end at their last use |
| cannot assign twice to immutable variable `x` | Declare it `let mut x` |
| can't call method `sqrt` on ambiguous numeric type `{float}` | Give the number a type: `2.0_f32`, or `let x: f32` |
| no field `y` on type `Health` | Check the field name; the game's types are as the game declares them (see the bindings) |
| `Foo` doesn't implement `Debug` | Add `#[derive(Debug)]`, or log the fields one by one |
| `invalid reference to positional argument 1 (there is 1 argument)` | A format string has more `{}` than arguments |
| `Score` isn't a resource | Add `#[derive(Resource)]` to the struct passed to `init_resource` or `insert_resource` |
| `Score` doesn't implement `Default` | `init_resource` needs `#[derive(Default)]`; or use `insert_resource(Score { .. })` |

## Notes: "isn't compiled to WebAssembly yet"

```text
note: `waves` isn't compiled to WebAssembly yet: it calls `new_rock`, which isn't compiled yet
```

The function uses something that type-checks but that code generation doesn't support yet (`..` in a struct expression, ...). The rest of the mod compiles and runs without it. The note says what the function uses; the [Language pages](/docs/latest/syntax/) list what works. If a system is affected, it doesn't run: `ModReport::Loaded` carries these notes so they're visible, and the playground prints them.

## Runtime failures

| Message | Cause |
|---|---|
| `ran out of fuel (it ran too long)` | A loop that doesn't end, or too much work in one call. Split work across frames, or raise `RuntimeConfig::fuel_per_instance` |
| `panicked at mods/regen.ox:12:9: index out of bounds: the len is 2 but the index is 5` | A panic, with where it happened: `panic!`, `unreachable!`, `todo!`, an index past the end of a `Vec`. The message is Rust's |
| `panicked at src/main.ox:4:13: called `Option::unwrap()` on a `None` value` | `unwrap()` on `None` (or on an `Err`), at that call |
| `attempt to divide by zero` | Dividing an integer by zero, or taking the remainder (`%`) |
| `stack overflow: the calls go too deep, or their values are too big` | Recursion that doesn't stop, or local values over the 1 MiB stack (Rust's stack on wasm32). Put big arrays in a `Vec` (`vec![0; n]`): `Box::new([0; N])` makes the array on the stack first |
| the mod's resource `Ticks` hasn't been added: ... | The system uses a mod resource that `plugin` doesn't add with `init_resource` or `insert_resource` |

In `oxeon run` and in executables from `oxeon build`, a panic shows its backtrace when `RUST_BACKTRACE` is set (and not to `0`), as Rust's runtime does: each function the program was in, the innermost first, with the line and column it was at (`stack backtrace:`, then `0: Stack::top` and `at src/main.ox:6:9`, ...). Functions from the standard library are named, without a place, and a closure is named after the function it's in (`main::{{closure}}`). A panic that's caught (`catch_unwind`, a thread's that `join` gets) doesn't show one. The module carries the functions' names (WebAssembly's `name` section) and a line table for this, about a tenth of its size.

A failed call changes nothing, and what failed never runs again. By default, a mod's panic panics the game (a `ModPanic` the game can catch), and any other failure disables the mod, reported with `ModReport::Failed` (which system, what kind of failure, and why); the game can choose otherwise (see [The sandbox](/docs/latest/sandbox/#when-a-mod-fails)). Edit and reload the mod to run it again.

| Error | Cause |
|---|---|
| `memory allocation of 100000000 bytes failed` | The mod asked for more memory than it may have (`RuntimeConfig::max_memory_bytes`, 64 MiB by default) |
| `ran out of fuel (it ran too long)` | A loop that doesn't end, or too much work in one call (`RuntimeConfig::fuel_per_instance`) |

## Problems in the game's bindings

`error: in the host bindings: ...` is a problem with the types the game exposes, not with the mod: a name defined twice (a mod type at the mod's root with the same name as a game type: declare it in a module of the mod's, `mod mine { .. }`, to keep both), or a game type that can't be exposed. Warnings at startup say which types were left out and why: usually a missing `#[reflect(Component)]`, or a field whose type isn't a number, `bool`, `char`, `String`, a `Handle`, or a struct, enum, `Option` or `Vec` of those. A mod whose own component, resource or message holds a `String` or a `Vec` fails when it uses it, saying so: only the game's types can (see [ECS components](/docs/latest/ecs-components/)).

## The editor doesn't know the game's types

Set `OxeonPlugin { bindings_file: Some("assets/oxeon-bindings.ox".into()), .. }` and run the game once: the language server reads that file from the mod's folder or a folder above it.

## Still stuck?

Search or open an issue on [GitHub](https://github.com/kcuwashere/oxeon/issues). For security problems, see the [security policy](https://github.com/kcuwashere/oxeon/blob/main/SECURITY.md).
