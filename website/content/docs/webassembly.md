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
- An exported `memory`, at most 64 MiB, and a heap that's reset after each call.
- An exported `oxeon_fuel` counter (see below).
- Imports from the host, under `oxeon`: spawning, inserting and despawning, writing messages, adding resources, logging, random numbers, a panic's message, a failed allocation's size, and `catch` for `catch_unwind`. Nothing else: no files, no network, no clock.
- For a module that uses `catch_unwind`, an exported `oxeon_call`: the host's `catch` calls the closure back through it (with its table slot and environment), and catches a trap in it that's a panic.

The prelude (Option, Vec, the math functions, ...) is compiled in, but only the parts the mod uses.

## Fuel

The compiler counts fuel in the module itself: each function and each loop iteration subtracts the work it does from `oxeon_fuel`, and running out traps. This works the same natively and in browsers, which have no fuel of their own. Natively, Wasmtime's own fuel is a backstop. The host sets the budget for each call (`RuntimeConfig::fuel_per_instance`, 10 million by default).

## Building and running with the CLI

```sh
oxeon build math.ox          # writes math.wasm
oxeon run math.ox fib 10     # compiles, calls `fib(10)` in the sandbox, prints the result and logs
oxeon mir math.ox            # prints the MIR, for debugging
```

## In the browser

`oxeon-runtime` has two backends with the same API: Wasmtime natively, and the browser's `WebAssembly` API on wasm32. A Bevy game built for the web runs mods with the second, and refuses modules that don't count fuel or have no memory limit. The [playground](/play/) is this: the compiler, the runtime and a Bevy game, all in the page.

## Not yet

SIMD (`v128`) and `core::arch::wasm32` intrinsics with Rust's names; a custom section carrying type metadata, for modules compiled ahead of time.
