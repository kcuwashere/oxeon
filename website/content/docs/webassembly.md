# WebAssembly compilation

> How Oxeon compiles a mod to WebAssembly: the pipeline, what a module contains, fuel metering, memory, and running modules with the CLI and in browsers.

Every mod compiles to a WebAssembly module. The compiler is written in Rust, has no Bevy dependency, and is fast enough to run on every keystroke in the playground.

## The pipeline

```text
.ox source ─lex→ tokens ─parse→ AST ─resolve, check→ typed AST ─lower→ MIR ─borrowck→ ─codegen→ .wasm
```

1. **Lexing and parsing** (`oxeon-syntax`): Rust's full grammar, with error recovery.
2. **Name resolution and type checking** (`oxeon-types`): Rust's type inference, traits and generics.
3. **MIR** (`oxeon-mir`): each function as a control-flow graph, checked by the borrow checker.
4. **Code generation** (`oxeon-codegen`): WebAssembly through `wasm-encoder`, with structured control flow rebuilt from the graph ("Beyond Relooper"). Generic functions get one copy per set of type arguments.

## What a module contains

- One exported function for each `pub` function and each system, and a `plugin` function.
- An exported `memory`, at most 64 MiB (a program's: its `max_memory`), and a heap that's reset after each call.
- An exported `oxeon_fuel` counter (see below).
- Imports from the host, under `oxeon`: spawning, inserting and despawning, writing messages, adding resources, logging, random numbers, a panic's message, a failed allocation's size, and `catch` for `catch_unwind` (with `panic_message`, which puts the caught panic's message on the heap for its payload). Nothing else: no files, no network, no clock.
- For a module that uses `catch_unwind`, an exported `oxeon_call`: the host's `catch` calls the closure back through it (with its table slot and environment), and catches a trap in it that's a panic.
- A custom section named `oxeon`, from `oxeon build`: what the host needs besides the code (the systems and their queries, the layouts of the types they use, the log messages' text, the mod's types), and a fingerprint of the game bindings it was compiled against.

The prelude (Option, Vec, the math functions, ...) is compiled in, but only the parts the mod uses.

## Fuel

The compiler counts fuel in the module itself: each function and each loop iteration subtracts the work it does from `oxeon_fuel`, a bulk copy or fill of memory one more for every 16 bytes, and running out traps. This works the same natively and in browsers, which have no fuel of their own. Natively, Wasmtime's own fuel is a backstop, at 16 times the budget (it charges a bulk copy one for each byte, so the module's count runs out first). The host sets the budget for each call (`RuntimeConfig::fuel_per_instance`, 10 million by default).

## Building and running with the CLI

```sh
oxeon build math.ox          # writes math.wasm
oxeon run math.ox fib 10     # compiles, calls `fib(10)` in the sandbox, prints the result and logs
oxeon mir math.ox            # prints the MIR, for debugging
```

## Mods compiled ahead of time

A game can load a mod as a `.wasm` instead of its source, without compiling it:

```sh
oxeon build mods/regen.ox --bindings assets/oxeon-bindings.ox   # writes mods/regen.wasm
```

The plugin loads `.wasm` assets as it loads `.ox` ones (`OxeonMod(assets.load("mods/regen.wasm"))`), with the metadata in the module's `oxeon` section. It refuses a module compiled against other game bindings (recompile it with the current `oxeon-bindings.ox`), one from another version of the format, and one whose metadata doesn't add up: a field or a query column past the end of its row, a field of an unknown type, two different layouts with one name, or a struct that contains itself or nests more than 16 deep. Every mod's layouts, compiled ahead of time or not, are checked that way before the game copies a value by them. A module using a dependency's shared types (see [mod packages](/docs/latest/packages/#mod-packages)) is refused unless the game lists that dependency's shared name in `OxeonPlugin::precompiled_shared` (`oxeon build` prints the names): the names a module lists itself aren't taken, as a hand-made module could list any. The sandbox is the same as for a mod compiled from source: fuel, memory and capabilities. A module the game didn't compile skipped the compiler's own checks (the borrow checker, the type checker), so it's only as trustworthy as where it came from: the sandbox keeps it from the game, not from doing something wrong with its own data.

## In the browser

`oxeon-runtime` has two backends with the same API: Wasmtime natively, and the browser's `WebAssembly` API on wasm32. A Bevy game built for the web runs mods with the second, and refuses modules that don't count fuel or have no memory limit. The [playground](/play/) is this: the compiler, the runtime and a Bevy game, all in the page.

Programs get the operating system a page can give, by the same grants as natively (`Runtime::load_program` and `instantiate_program`): what they write to standard output and error goes to the console, or to a sink the host sets (`set_output_sink`); `std::env` gives the arguments and variables granted; `Instant` comes from `performance.now()` and `SystemTime` from `Date.now()`, and `std::thread::sleep` waits by watching the clock; and each directory granted is a directory in memory, empty at the start and gone with the instance (`std::fs` works in it, `..` can't leave it, and one granted for reading only can't be changed). The input is empty. A program using the network or threads is refused when it loads. The book's **Run** buttons run programs this way, with the clocks and an empty current directory of their own.

## Not yet

SIMD (`v128`) and `core::arch::wasm32` intrinsics with Rust's names; a custom section carrying type metadata, for modules compiled ahead of time.
