# The standard library: plan

Oxeon's standard library will have Rust's shape and Rust's paths (`std::collections::HashMap`, `std::fs::read_to_string`), so Oxeon code stays valid Rust. Standalone programs may opt in to the operating system (files, the environment, the clock, processes, the network), each piece behind a capability. Mods stay sandboxed: they get the parts that don't reach outside the game. This is a plan; the roadmap tracks it as M8.

## Where things stand

- **One flat prelude:** `Option`, `Result`, `Vec`, `String`, `Box`, iterators, the numeric and text methods, the math library, `rand`, and Bevy's math types. It's written in Oxeon (`crates/oxeon-types/src/prelude.rs`, `iter.ox`, `text.ox`, `libm.ox`), compiled with every program, and type-checked lazily.
- **`std::` paths are only tolerated:** the resolver accepts paths into `std`, `core` and `alloc` and treats them as unknown external names. So `use std::collections::HashMap;` doesn't error, but it doesn't resolve either.
- **The OS through the host:** what a program does outside its memory goes through host calls (`log`, `format`, `random`, `spawn`, ...), each gated by a capability: log, random, commands, messages, resources.

## Principles

1. **Rust's API and paths:**
   - Each item is where Rust has it, with Rust's name, signature and behaviour, including its panics and error messages.
   - The prelude stays Rust's prelude: what's in scope without a `use`.
   - What Oxeon can't provide yet is a compile error naming the item, not a silent difference.
2. **Written in Oxeon where it can be:** collections, algorithms, formatting and text are Oxeon code, as the prelude is today, so they're metered by fuel, safe in the sandbox, and the same in the browser.
3. **Rust's `std` on the host where it must be:** the operating system is reached through host functions that the runtime implements with Rust's `std` (or WASI's implementation of it). That's how Oxeon "integrates" Rust's standard library: it doesn't re-implement it.
4. **Nothing reaches the OS unless asked:** every OS capability is off by default, granted in `[sandbox]` or on the command line, and scoped (to directories, variables, hosts).
5. **Mods can't ask:**
   - The OS capabilities don't exist for mods.
   - The compiler rejects OS modules in a mod.
   - The game's runtime never links OS functions into a mod.
   - The plugin refuses a module that imports them.

## Layers

Like Rust's `core`, `alloc` and `std`:

| Layer | What | Mods | Programs | Browser |
|---|---|---|---|---|
| `core` | Primitives and their methods, `Option`, `Result`, `cmp` (`Ordering`, `PartialEq`, ...), `ops`, `iter`, slices, `str`, `char`, `fmt` (`Display`, `Debug`, `Formatter`), `convert` (`From`, `Into`, `TryFrom`), `mem`, `num`, `hash`, `cell` | yes | yes | yes |
| `alloc` | `Vec`, `String`, `Box`, `Rc`, `Arc`, `format!`, `collections` (`HashMap`, `HashSet`, `BTreeMap`, `BTreeSet`, `VecDeque`, `BinaryHeap`) | yes | yes | yes |
| `std`, pure | `f32`/`f64` math (the software libm), `std::time::Duration`, `std::io`'s traits and types (`Read`, `Write`, `BufRead`, `Cursor`, `io::Error`) | yes | yes | yes |
| `std`, OS | `std::env`, `std::fs`, `std::io::{stdin, stdout, stderr}`, `std::time::{Instant, SystemTime}`, `std::process`, `std::net`, `std::thread` (see [THREADS.md](THREADS.md)) | no | with a capability | where the browser allows |

Mods keep their game-facing APIs: time through `Res<Time>`, randomness through `rand` (seeded per game), and logging through `info!`.

## How the OS is reached: WASI

Rather than inventing host functions for files and sockets, Oxeon programs use **WASI** (0.2, and 0.3 when it's stable) through `wasmtime-wasi`:

- **Scoped by design:**
  - A program sees only the directories it was given ("preopens"), resolved by `cap-std`, so `..` and symlinks can't escape them.
  - It sees only the environment variables, arguments and sockets the host allows.
- **Rust's `std` behind it:** `wasmtime-wasi` implements it with Rust's `std` and `tokio`, already reviewed and maintained for exactly this.
- **Small Oxeon library code:** `std::fs::File`, `std::env::args` and the rest are written in Oxeon over WASI's imports, the way Rust's own `std` is written over them on `wasm32-wasip2`.
- **In the browser:** a small shim provides what a page can (stdout to the console, an in-memory file system, `Instant` from `performance.now()`). Everything else is refused when the module loads, with the capability named.

## Capabilities for programs

The `[sandbox]` table and `oxeon run` options grow these. All are off by default:

```toml
[sandbox]
allow = ["log", "random", "clock", "stdin", "args"]
env = ["HOME", "LANG"]                  # variables the program can read
fs = { read = ["data"], write = ["out"] } # directories, relative to the package
net = { connect = ["example.com:443"], listen = ["127.0.0.1:8080"] }
process = false                          # std::process::Command
threads = 8                              # see THREADS.md
```

```sh
oxeon run --allow clock,stdin --fs-read data --fs-write out --env HOME
```

- **Checked at load:** the module's imports are checked against the grants when it loads, as today. A program that uses `std::fs` without `fs` is refused before it runs, and the error names what it needs and how to grant it.
- **Fine grants enforced by the host:**
  - which directories (preopens);
  - which variables (the environment given to WASI);
  - which hosts (a socket address check).
- **`std::process::exit(code)`** ends the run with that code, without a capability.
- **Standalone executables** (`oxeon build`) carry their sandbox, as today, so a program built with `fs` grants keeps exactly those.

## Keeping mods sandboxed

Four checks, so one mistake doesn't open a hole:

1. **The compiler:**
   - A crate compiled as a mod (`OxeonPlugin`, or `kind = "mod"` in `[package]`) can't name the OS layer. `use std::fs;` in a mod is an error: "`std::fs` isn't available to mods: they reach the game only through its systems".
   - The language server shows the same error.
2. **The prelude:** the OS modules are marked `#[oxeon(program_only)]`, so they're not offered for completion in mods.
3. **The runtime:** the game's `Linker` never defines WASI or OS imports, and capability checking refuses any module that imports them.
4. **The plugin:** `RuntimeConfig` for mods has no OS capability fields at all, so a game can't grant them by accident.

## What it needs from the rest of the compiler

- **Module paths for the prelude:**
  - The prelude moves from one flat namespace into `core`, `alloc` and `std` modules, with Rust's paths.
  - The resolver resolves `std::...`, `core::...` and `alloc::...` into them, instead of tolerating them (M2's open item "Resolving names from host bindings and `std`").
  - Rust's prelude is re-exported into every crate.
- **Traits:**
  - `Display` and `Formatter`, so `io::Error` and user types print;
  - `From`/`Into`, so `?` converts errors (`io::Error` into an application's error type);
  - `Hash`, for `HashMap`;
  - `Read`/`Write`/`BufRead`, and `Iterator` over lines.
- **Drop:** files and sockets close when dropped, and long-running programs free memory. That needs drop elaboration (M2) and a freeing allocator for programs (shared with [THREADS.md](THREADS.md)). Mods keep the per-call arena.
- **Byte buffers:** `&[u8]`, `&mut [u8]` (done) and `Vec<u8>` for `Read::read` and `Write::write`.

## Order

1. **The library's shape:** the prelude reorganized into `core`/`alloc`/`std` modules with Rust's paths; `use std::...` resolves.
2. **`core` traits:** `Display`, `PartialEq`/`PartialOrd`/`Ord` impls by hand, `Ordering`, `From`/`Into`, `Hash`. Already next on the roadmap (M3).
3. **`alloc`:** `HashMap`, `HashSet`, `BTreeMap`, `VecDeque`, `BinaryHeap`, `Rc`.
4. **Pure `std`:** `Duration`, `std::io`'s traits, `io::Error`, `Cursor`.
5. **Drop elaboration, and a freeing allocator for programs.**
6. **WASI in the runtime for programs:**
   - `wasmtime-wasi` behind the new capabilities, with the load-time import check;
   - `[sandbox]` and CLI options for the grants;
   - the mod-side refusals (compiler, runtime, plugin).
7. **`std::env`** (`args`, `var`), **`std::io`** (`stdin`, `stdout`), **`std::time`** (`Instant`, `SystemTime`), **`std::process::exit`**.
8. **`std::fs`:** `File`, `read_to_string`, `write`, `read_dir`, `create_dir_all`, `metadata`.
9. **`std::net`:** `TcpStream`, `TcpListener`, `UdpSocket`; `std::process::Command`.
10. **`std::thread` and `std::sync`:** see [THREADS.md](THREADS.md).
11. **The browser shim** for the OS layer, for the playground and the book.
