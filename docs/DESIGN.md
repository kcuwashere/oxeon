# Oxeon design

Oxeon is a Rust-like language for changing [Bevy](https://bevyengine.org) games while they run. Its code is `.ox` files, compiled to WebAssembly, run sandboxed in Wasmtime, and using Bevy's own ECS and reflection. Its uses, in order ([DIRECTION.md](DIRECTION.md)): iterating on a game without recompiling it, then moving the code into the game as Rust; mods, the same code written by players; and standalone programs.

This document records the decisions made so far and the reasoning behind them. Change it when a decision changes.

## Goals

1. **Rust-compatible first.** Rust's semantics and a strict subset of Rust's syntax. Bevy developers should be able to write mods without learning a new language, and a mod that imports what it uses is a Rust module of the game, which moves into it unchanged.
2. **Safe to run untrusted mods.** A mod can't crash, freeze or corrupt the game, and can only touch what the game grants it.
3. **Fast iteration.** Compile time and runtime performance get equal priority. Mods hot-reload while the game runs.
4. **Easy to adopt.** One `add_plugins(OxeonPlugin::default())` call.

Non-goals for now: self-hosting, supporting more than one Bevy version per release, and competing with Lua for modders who don't write Rust. Bevy is the first host and the one Oxeon is built around; other Rust programs are to host it through an embedding crate ([DIRECTION.md](DIRECTION.md)).

## Architecture

```text
.ox source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
                                                                              │
                         Bevy app ── OxeonPlugin ── oxeon-runtime (Wasmtime) ◄┘
```

| Crate | Role | Depends on Bevy |
|---|---|---|
| `oxeon-diagnostics` | Spans and diagnostics | no |
| `oxeon-syntax` | logos lexer, hand-written parser, AST | no |
| `oxeon-types` | Name resolution, type checking, traits | no |
| `oxeon-mir` | MIR (a control-flow graph per function, built from the typed AST); later borrow checking and drop elaboration | no |
| `oxeon-codegen` | WebAssembly from MIR (`wasm-encoder`); structured control flow rebuilt with Ramsey's "Beyond Relooper" algorithm | no |
| `oxeon-compiler` | Pipeline driver | no |
| `oxeon-runtime` | Sandbox policy, on Wasmtime natively and the browser's engine on the web | no |
| `oxeon-runner` | Compiles a program and runs its `main`, as `oxeon run` shows it: the book's tests, and the book's Run buttons in the browser (not published) | no |
| `oxeon` | Published crate: `OxeonPlugin`, asset loader, ECS bridge | yes |
| `oxeon-shim` | The mod API implemented natively in Rust | yes |
| `oxeon-package` | `Oxeon.toml`: packages, path dependencies, workspaces | no |
| `oxeon-cli` | `oxeon` binary: compiler and package manager (new, init, check, build, run, fmt) | no |
| `oxeon-standalone` | `oxeon-standalone` binary: the runner executables are built on, without the compiler; the payload format | no |
| `oxeon-lsp` | Language server (`oxeon-lsp` binary) | no |

The VS Code extension lives in `editors/vscode`. It provides highlighting through a TextMate grammar and starts `oxeon-lsp` for everything else.

How the implementation becomes more modular (lang items instead of names, the standard library as Oxeon source in `library/`, mods and programs as two targets, the big modules split) is planned in [ARCHITECTURE.md](ARCHITECTURE.md).

The compiler and runtime don't depend on Bevy. That keeps compiler builds fast, lets the CLI and the language server work without Bevy, and keeps Bevy's breaking releases confined to `oxeon` and `oxeon-shim`.

## Language

- **Syntax:** a strict subset of Rust. A mod that imports Bevy's names (`use bevy::prelude::*;`) and the game's types (`use crate::Health;`) is also a Rust module of the game. The example games compile each of their mods with rustc and run it that way with `--native`; the tests compare the two ([DIRECTION.md](DIRECTION.md)).
- **WebAssembly instructions** are reached the way Rust reaches them, so the code stays valid Rust and is type- and borrow-checked:
  - methods on the primitive types that compile to one instruction (`x.count_ones()` is `i32.popcnt`, `f.sqrt()` is `f32.sqrt`). The prelude writes them in Oxeon (`impl u32 { .. }`) on intrinsics that code generation emits directly. Where Rust's method and the instruction differ, the method does what Rust's does: `f32::min` ignores a NaN argument, `round` rounds halves away from zero. `mul_add` must round once, which WebAssembly can't do in one instruction, so it's a software fused multiply-add (musl's).
  - `core::arch::wasm32` (planned), with Rust's names and signatures, for SIMD (`f32x4_add`, ...) and memory (`memory_size`, ...). Operations on raw memory need `unsafe` and raw pointers.
  - There's no inline WebAssembly text: it would make a file invalid Rust, escape the type and borrow checkers, and need its own ABI.
- **Oxeon-only extensions** are explicit and opt-in. A file that uses them is no longer valid Rust.
  - Procedural macros that are compiled to WASM and run sandboxed in the Oxeon runtime.
  - Compile-time evaluation beyond `const fn`, which runs on the same sandboxed engine as macros.
- **Error handling** works like Rust's: `Result`, `Option`, `?`. `Option` and `Result` are ordinary generic enums, with their methods written in Oxeon, in a small built-in prelude that the compiler adds after every mod's source (so the mod's own spans don't move). A panic traps the mod's instance. The host disables that mod and the game keeps running.
- **Ownership** follows Rust: moves, borrows, lifetimes, and a borrow checker with non-lexical lifetimes, run on the MIR. A loan lasts while any reference that may hold it can still be used (liveness); loans flow through copies, values that contain references, and calls: a call's result holds the loans of the arguments its signature's lifetimes (written, or by elision) tie it to, and what the others point to holds. A variable's loans end with its scope (E0597). A borrow of a place behind a `&mut` (`&mut self.v`, `&mut *r`, `r` passed to a call) is a loan of that place, checked against other uses of it; behind a `&` nothing can change, so no loan is needed. A function's body is checked against its signature: a result can't borrow a parameter whose lifetime isn't in the return type, and a borrow passed with a `&mut` argument may be stored through it unless its lifetime is elided. `'a: 'b` bounds let an `'a` parameter flow into a `'b` result; `T: 'a` and `for<'a>` are accepted, followed conservatively.
- **Generics and traits** are monomorphized by default, so trait calls are direct. `&dyn Trait` gives shared code: it's a fat pointer, the data pointer and the index of the type's method table. Method tables aren't stored in memory: each (trait, type) pair gets consecutive slots in the module's function table, in the trait's method order, so a call is `call_indirect` through slot `table + method`. A trait used this way must take `self` by reference in every method.
- **Enums, pattern matching and closures** work as in Rust. Each closure has its own type; it captures as Rust does: by `&`, by `&mut` for variables it changes, or by value with `move`. A borrowed local that's a number moves from a WebAssembly local into the stack frame, since locals have no address. A closure's body is compiled like a function taking its captures, and generic functions bounded by `Fn(A) -> B` are monomorphized per closure, so calls are direct.
- **Async:** `async`/`.await` compile to state machines. When a guest awaits a host operation, the guest suspends and the host's executor drives the work. The integration doesn't depend on a particular executor. The default adapter uses `bevy_tasks`; a tokio adapter is optional.

## Bevy integration

- **ECS:** Bevy's. Mod systems use Bevy's API (`Query`, `Res`, `Commands`, messages) and are added to Bevy schedules at runtime. Each system's data access is derived from its parameter types, so Bevy can run mod systems in parallel.
- **Reflection:** `bevy_reflect`. Only `'static` types are reflected, as in Bevy. Runtime trait queries work like `#[reflect_trait]`.
- **Bindings** are generated from the host's `TypeRegistry`. Mods see the game's real components, resources and messages with full type checking. Nobody writes bindings by hand. Exposure is opt-in per type (`app.expose_to_mods::<T>()`), so a game decides what mods can touch. The bindings are Oxeon declarations compiled together with each mod; errors inside them are reported as host binding problems, not as the mod's.
- **Component data** stays in the Bevy World, in host memory. For each system run, the host copies matching components into the guest's memory, runs the guest code, and writes back the changes. Values are converted through reflection, because Rust's memory layout isn't stable. Zero-copy access is a possible later optimization.
- **Mod-defined components** are registered as dynamic Bevy components, named `{mod path}::{Name}` and laid out exactly as the mod lays them out, so their bytes are copied as they are (no reflection). A struct counts as one when the mod uses it as a component (in a query or a command) and the game didn't expose a component by that name. A reload with the same layout reuses the component, so its data survives; a changed layout gets a new one.
- **Messages:** a `MessageReader<M>` is typed like a read-only query over `M`, and its rows are filled the same way. The game's messages are read through a Bevy `MessageCursor` per mod system; `expose_message_to_mods::<M>()` captures typed read and write functions, since `Messages<M>` is a generic resource reflection can't reach. `writer.write(m)` is a recorded host call (`oxeon.write`), sent after the system returns. Message types a mod declares itself go into a host-side buffer keyed by name and layout, readable during the frame they're sent and the next (like Bevy's), so mods that declare the same struct can talk.
- **Change detection:** each mod system has its own last-run tick, so `Changed<T>` and `Added<T>` behave as in Bevy. A component is written back (and marked changed) only if the system actually changed its bytes.
- **Entry point:** a mod exports `pub fn plugin(app: &mut App)`. Bevy already accepts a `fn(&mut App)` as a plugin, so the same function works natively: `app.add_plugins(the_mod::plugin)`.
- **Editors:** the language server analyzes each mod with the same preludes it's compiled with, and leaves out results that point into them. The game's generated bindings reach the editor through a file: with `OxeonPlugin { bindings_file: Some(..) }` the plugin writes `oxeon-bindings.ox` at startup, and the language server reads the nearest one at or above the mod's folder.
- **Loading:** `.ox` files are Bevy assets (`OxeonSourceLoader`). The loader only reads the source; a system compiles it with the current bindings, since bindings aren't known inside an asset loader.
- **System ABI (current):** a mod exports its linear memory and one function per system. `Res<T>` and `ResMut<T>` are passed as a pointer to `T`; a `Query` as a pointer to its first row and a row count. A row holds the queried components at fixed offsets, laid out field by field in declaration order, each field aligned to its size. The host fills memory from the address in the module's exported `oxeon_data_base` global, calls the system with fresh fuel, then reads back the components the system declared `&mut`. Until mod systems are real Bevy systems, they run in order from one exclusive system in `Update`.
- **Values in memory:** numbers, `bool`, `char` and references live in WebAssembly locals. Structs, enums and tuples live in linear memory, in a per-call frame on a shadow stack (a stack pointer global, growing down from 1 MiB, Rust's stack size on wasm32; running past the bottom traps, and the runtime names it a stack overflow and puts the stack back for the next call). They're passed to functions as a pointer to a copy the callee owns, and returned through a hidden first parameter pointing at the caller's destination. Enums are a `u32` tag (the variant index) followed by the variant's fields.
- **Heap:** each system call gets a fresh arena. The module bumps a heap pointer (exported as `oxeon_heap`), and the host moves it just past its data before every call, which frees everything the previous call allocated. Nothing is freed during a call, so a use-after-free or double free can't happen, and nothing needs to outlive a call: mod state lives in components. The runtime caps each instance's memory (64 MiB by default); growing past it traps the mod. `Vec<T>` and `Box<T>` are written in Oxeon on a few intrinsics (`__alloc`, `__size_of`, `__write`, `__read`, `__ref`, `__copy`, `__box`) that code generation emits directly. A `Box<T>` is laid out like a `&mut T`, and a `Box<dyn Trait>` like a `&dyn Trait` (pointer and method table), but the borrow checker treats it as a value that owns what it points to. Components, resources and messages can't hold boxes, `Vec`s or references, since the memory they point to doesn't outlive the call.
- **Fuel:** code generation meters every module. Each function charges an exported `oxeon_fuel` global on entry, each loop on each iteration, and each arm of an `if` of 16 instructions or more when it runs, with the number of instructions in that stretch (both arms of a shorter `if` count with the code around it, so it's an upper bound, close to the count; structure is free, as in Wasmtime). Code after a loop is charged once, with what follows it. The host sets the budget before each call, and a module that goes below zero traps. This works in any engine, so the browser backend, whose engine has no fuel, accepts only metered modules. Natively, Wasmtime's own fuel is a backstop (16 times the budget). A `memory.copy` or `memory.fill` costs one more for every 16 bytes, after it: Wasmtime's fuel charges a byte each, so the module's count runs out before the backstop does. Modules declare a 64 MiB memory maximum (a program's module declares its `max_memory`), which is the only memory limit in the browser. What a call records for the host (commands, messages, resources, logs) costs fuel too, 1,000 each plus one per 4 bytes copied, charged by the host to the same count, and one call may record at most `max_recorded_calls` of them, copying `max_recorded_bytes` (100,000 and 16 MiB): the host does work the mod's instructions don't count, and keeps what's recorded until the call returns.
- **Failures:** a trap or running out of fuel disables the mod until it's reloaded. Nothing is written back from a failed call.
- **Hot reload:** Bevy's file watcher triggers a reload. Mod state is carried across through reflection: fields are matched by name, new fields get their defaults, removed fields are dropped. If the new version doesn't compile, the previous one keeps running (implemented). If it traps, the mod rolls back to the previous one (planned).

## Sandbox

- **Fuel:** each call gets a fuel budget, and all of a mod's calls in a frame share a budget for the frame. A game can add a wall-clock limit per call (Wasmtime's epoch interruption). Running out traps that call only.
- **Host calls:** commands go through functions the module imports from `oxeon` (`spawn`, `insert`, `despawn`), and a module imports only the ones it uses. They only record what was asked; the host copies component bytes at the call (the mod's stack may be reused) and applies the commands after the system returns, through reflection. Spawned entities have provisional ids (top bit set) until then.
- **Capabilities:** a mod gets no imports by default. Access to resources, messages, assets, time and randomness is granted per mod.
- **Determinism:** designed in from the start, built when a game needs it. That means no ambient time or randomness, canonical NaNs (on by default), and single-threaded execution in a future deterministic mode.
- **Isolation:** each mod has its own Wasmtime store and linear memory.
- **Threads and the operating system:** mods run in parallel only as whole system calls, each on its own instance, and never reach the OS. Standalone programs may use threads and the OS, each behind a capability. See [THREADS.md](THREADS.md) and [STD.md](STD.md).

## Runtime

- Use Wasmtime as a dependency; don't fork it. We get Cranelift code generation, the Component Model and WASI 0.3 async, and can still customize through configuration, host functions and custom sections.
- The host interface uses the Component Model and WIT. The current `call_i32` entry point is a placeholder for this.
- Compiled modules may be cached between runs, so startup doesn't pay the full JIT cost.

## Licensing

Dual-licensed MIT OR Apache-2.0, the same as Rust and Bevy. More permissive licenses such as 0BSD or CC0 give up Apache's patent grant, so they aren't worth switching to.

## Open questions

- How mod packages and dependencies are described: a manifest format and a registry.
- Whether to use the Wasmtime Winch baseline compiler for faster startup, and whether it can be tiered with Cranelift.
