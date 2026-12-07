# Architecture: plan

How Oxeon's implementation becomes modular: each part of the language with one job, a narrow interface, and nothing that knows another part's internals. The standard library is an ordinary library, the compiler finds what it needs in it by declaration rather than by name, and mods and programs are two targets of one compiler. This is a plan; the roadmap tracks it as M9. [DESIGN.md](DESIGN.md) says what Oxeon is; this says how its code is put together.

## Where things stand (December 2026)

The pipeline is split well into crates, and the crates are split by stage:

```text
syntax → types (resolve, check) → mir (build, borrowck, drops) → codegen → runtime
```

Inside the crates, three things have grown together that should be apart.

- **Very large modules.**
  - `oxeon-types/src/check.rs` was 6,199 lines: inference, expressions, patterns, method lookup, coercions, trait impls, formatting checks, conversions, ECS checks and the lazy checking of the prelude, in one `FnCx`. (Now split into `check/`, but still one `FnCx`.)
  - `oxeon-mir/src/build.rs` was 6,023 lines, with every construct lowered in one `Builder`: expressions, patterns, loops, queries, formatting, intrinsics, drops. (Now split into `build/`.)
  - `oxeon-types/src/resolve.rs` was 3,484 lines, code generation's `lib.rs` 2,518 and `emit.rs` 2,296, the formatter's `layout.rs` 1,760. (Now split by pass and concern; three modules are still over 1,500 lines.)
  - `oxeon-types` (17,834 lines) holds the name resolver, the type checker and the whole standard library.
- **The standard library is part of the compiler.**
  - Its source was split between Rust string constants (`prelude.rs`: 2,118 lines, much of it generating integer and float methods in a loop) and `.ox` files, all assembled into one text at run time. (Now all `.ox` files in `library/`, the generated ones checked in.)
  - It's parsed, resolved and checked with every program, and can't be read, tested or versioned as a library.
- **The compiler and the library know each other by name.**
  - About 90 places look up a library item by its name (`prelude_struct(res, "Range")`, `std_item(.., "fmt", "Formatter")`, `d.name == "drop_in_place"`).
  - 34 intrinsics are recognized by their `__` names.
  - A dozen methods are special-cased by name in the checker (`into`, `try_into`, `clone`, `to_string`, `cmp`).
  - Lists of names (`CALLED_BY_CODEGEN`, `RUST_PRELUDE`, `COMPILER_KNOWN`) say which items the lazy checker must not skip.
  - Renaming or moving a library item silently breaks the compiler.
- **Mods' Bevy API is part of the core.** `App`, `Commands`, `Query`, `Transform` and Bevy's math types are in `oxeon-types`' prelude, and the ECS rules (system parameters, queries) are spread through the checker, MIR and code generation. A program that isn't a mod compiles with all of it.

## Principles

1. **One job per module, and a narrow interface.** A module's public items are what other modules need. Its internals can change without touching anything else. No source file over about 1,500 lines.
2. **Dependencies point one way:** syntax, then semantics, then MIR, then code generation, then runtime. No crate reaches back up, and no crate depends on Bevy but the plugin's.
3. **The library is a library.** Oxeon's standard library is Oxeon source, in `library/`, compiled as a dependency, like Rust's `core`, `alloc` and `std`. It's tested with `oxeon test` like any package.
4. **The compiler finds the library by declaration.** What the compiler needs from the library is marked in the library (lang items, intrinsics), never matched by name. Renaming a library item is a library change.
5. **Targets are configuration.** Mods (Bevy, a host with its own API) and programs (the OS through WASI) are two targets of one compiler. What differs is the libraries linked and the host interface, not code paths throughout the compiler.
6. **Every boundary is tested at its interface.** Stage outputs (resolved names, types, MIR) have their own tests, so each stage can change without running the whole pipeline to see it.

## The target structure

```text
library/                 the standard library, in Oxeon
  core/                  no allocation, no host: Option, Result, iterators, numbers, traits, fmt
  alloc/                 Box, Vec, String, HashMap, Rc (needs an allocator)
  std/                   the OS, through the host interface: env, io, fs, net, time, thread, process
  bevy/                  mods' Bevy API: App, Commands, Query, Res, messages, math types
crates/
  oxeon-diagnostics      spans and diagnostics
  oxeon-syntax           lexer, parser, AST, visitor
  oxeon-fmt              the formatter (out of oxeon-syntax)
  oxeon-resolve          name resolution, modules, imports, lang items (out of oxeon-types)
  oxeon-types            type checking only: inference, traits, method lookup, coercions, patterns
  oxeon-mir              MIR, its builder, and passes (borrowck, drops, ...) behind a pass list
  oxeon-codegen          WebAssembly from MIR: layout, the ABI, emission
  oxeon-ecs              mods' ECS rules: system parameters, queries, schedules (out of types/mir/codegen)
  oxeon-host             the host interface: every import, its signature and capability, in one table
  oxeon-compiler         the driver: sessions, targets, the library cache
  oxeon-runtime          the sandbox: Wasmtime natively, the browser's engine on the web
  oxeon, oxeon-shim      the Bevy plugin and the native shim (the only crates on Bevy)
  oxeon-package, -cli, -lsp, -runner   packages, the command, the language server, the book's runner
```

### Lang items and intrinsics

- **Lang items.** An item the compiler relies on is marked in the library: `#[lang = "option"] enum Option<T>`, `#[lang = "drop_in_place"] fn drop_in_place<T>(..)`, `#[lang = "formatter"] struct Formatter`.
  - The resolver collects them into a table, and the rest of the compiler asks it (`res.lang(LangItem::Option)`) instead of looking names up. (Done: the library's types, traits and the functions the compiler calls are lang items.)
  - A lang item missing from the library is one clear error ("uses `Option`, which the library doesn't have (lang item `option`)") instead of a feature failing somewhere later. A program can't take a lang item over: the library's definition is kept, and the program's is reported as defined twice.
- **Intrinsics.** What code generation emits directly is declared in `core`, by signature, without a body:

  ```rust
  #[intrinsic] fn alloc(size: usize, align: usize) -> usize;
  #[intrinsic] fn size_of<T>() -> usize;
  ```

  - An `IntrinsicFn` enum lists them; the resolver matches declarations to it once. An unknown, duplicate or bodied one is an error, and so is any other free function without a body. (Done.)
  - The 34 name matches are gone. The declarations keep their `__` names until the library moves to `core` (step 3), where they become `core::intrinsics`, out of programs' way.
  - Each intrinsic's lowering lives in one module of MIR (`build/intrinsics.rs`), not in the call lowering's match.
- **Methods the checker special-cases** (`into`, `try_into`, `to_string`, `cmp`) become ordinary trait methods resolved through their traits, with the checker's knowledge in one module (`types/conversions.rs`) keyed by lang items.
- **What lazy checking must keep** (today's name lists) comes from the lang items and the intrinsics' declarations, not from lists of names.

### The standard library as source

- **The source is in `crates/oxeon-types/library/{core,alloc,std,bevy}`** (done), as `.ox` files that `prelude.rs` puts together.
- **The library is a crate of its own** (done): `core_prelude()` wraps it in `#[oxeon_library] mod`, its own crate root. A program sees its root items as Rust's prelude (its own items shadow them), and the library never sees the program's, so it can be resolved without it.
- **`library/core`, `alloc`, `std` and `bevy` become packages** (`Oxeon.toml` each), in Oxeon. The compiler depends on them the way a program depends on a package: `core` and `alloc` always, `std` for programs, `bevy` for mods (with the game's bindings).
- **Generated code becomes ordinary code** (done).
  - Integer methods for twelve types, `TryFrom` for 132 pairs and glam's vectors were generated in Rust at run time.
  - They're now `library/**/*.gen.ox`, made by `crates/oxeon-types/src/prelude/generate.rs`, checked in, and checked for being current by a test (`scripts/gen-library.sh` rewrites them).
  - Generics take over where Oxeon can express them (macros, once there are `macro_rules!`).
- **Compiled once.**
  - The library is parsed, resolved and type-checked once per process and kept. (Parsing and resolving are done: `resolve_library` resolves it on its own, and `resolve_on` resolves a program on top of a copy, giving the same results as resolving both together, which a test checks. Its signatures are collected once too: `check_library`, then `check_on`, which a test checks gives what `check_with` does. Its function bodies are checked once each, the first time a program uses one, against the library's own tables, so no program's items can change how they check; and MIR's context takes the library's structs and closures from the same cache. A small program's compile is down from 8 ms to about 2.2 ms.)
  - A program compiles against the library's results, not its source: about 3 ms of a mod's 6.6 ms today is resolving the prelude again.
  - Later, the results are stored on disk with the compiler's version, so `oxeon` starts warm.

### Splitting the big modules

Moves first, behaviour unchanged, each its own pull request:

- **`check.rs`** (done) keeps the types (`Ty`, `TypeckResults`) and the tables' definitions; the rest is in `check/`:
  - `items.rs` (signatures: the `Tables` and their collection), `body.rs` (the walk over bodies, `FnCx`'s setup and `finish`), `lazy.rs` (checking the library on demand);
  - `infer.rs` (variables, unification), `coerce.rs`, `traits.rs` (bounds, impls, the method-`where` rule), `convert.rs` (`From`, `TryFrom`, `?`), `fmt.rs` (format strings);
  - `expr.rs`, `call.rs`, `closure.rs`, `structs.rs`, `ops.rs`, `pat.rs`.
  - Still to do: `FnCx`'s state split to match (an inference table, the results being collected, and the function's context), and `expr_inner` (900 lines, one `match`), with method lookup, broken up by expression kind.
- **`build.rs`** (done) keeps the entry points and the `Builder`'s basics; the rest is in `build/`:
  - `expr.rs`, `place.rs`, `pat.rs`, `control.rs` (`?`, `if`, loops, `match`), `for_loop.rs`;
  - `call.rs`, `fmt.rs`, `intrinsics.rs`, `scope.rs` (drop scopes), `derive.rs` (comparisons, clones, hashes);
  - `ecs.rs` (commands, host calls and queries, moving to `oxeon-ecs`).
- **MIR passes behind a list** (done): `oxeon_mir::passes` lists the analyses `check` runs (borrow checking) and the lowering passes code generation runs (drop elaboration). Future optimizations (constant folding, dead blocks) join the lists, each with its own tests.

### Targets and the host interface

- **`oxeon-host`** (done) declares every function a module may import from the host (`oxeon.log`, `oxeon.spawn`, `oxeon.write`, WASI's, and Oxeon's own `oxeon_net`, `oxeon_thread`, `oxeon_process` and `oxeon_term`), with its signature, what allows it (a mod's capability, a program's grant, or nothing) and whether the browser gives it. Code generation (the imports' signatures), the compiler's sandbox check (which modules are the operating system's), the native runtime (grants and capabilities) and the browser runtime (what its shim gives) read this one table, which has no dependencies, so `oxeon-standalone` has it without the compiler. Tests check that the native runtime links every function in it with its signature, and that the browser's shim gives exactly the ones it says. The library's body-less `#[wasi]`, `#[net]`, `#[thread]`, `#[process]` and `#[term]` functions name its entries.
- **A `Target`** is the libraries a module links and the host interface it can use:
  - `Target::Mod { bindings }`: `core`, `alloc`, `bevy`, the game's bindings, the per-call arena;
  - `Target::Program`: `core`, `alloc`, `std`, WASI, the freeing allocator.
  The compiler takes a target, and nothing else in it asks "is this a mod?".
- **`oxeon-ecs`** owns mods' ECS rules: which functions are systems, what their parameters mean, query layouts, schedules and ordering. It plugs into the checker and code generation through hooks a target enables. A program compiles without it.

## Order

Each step keeps every test passing and lands on its own.

1. **Lang items and intrinsics:** `#[lang]` and `#[intrinsic]` in the library, the `LangItems` table, and every lookup by name moved to it. The library's source doesn't move yet.
2. **Split `check.rs` and `build.rs`** into the modules above (moves only), and MIR passes behind a pass list.
3. **The library as source:** `library/core`, `alloc`, `std`, `bevy`, with the generator script; `prelude.rs` goes.
4. **Compile the library once:** resolve and check it once per process; then cache it on disk.
5. **`oxeon-host`:** one table of imports and capabilities, read by code generation, the sandbox check and both runtimes (done).
6. **Targets:** `Target::Mod` and `Target::Program`; `oxeon-ecs` out of the checker, MIR and code generation.
7. **Crates:** `oxeon-resolve` and `oxeon-fmt` out of `oxeon-types` and `oxeon-syntax`.

Steps 1 and 2 make the rest safe to do. Step 3 is what [PROGRAMS.md](PROGRAMS.md) needs most: `std` for programs is written as library code, not as compiler code.
