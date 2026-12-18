# The standard library: plan

Oxeon's standard library will have Rust's shape and Rust's paths (`std::collections::HashMap`, `std::fs::read_to_string`), so Oxeon code stays valid Rust. Standalone programs may opt in to the operating system (files, the environment, the clock, processes, the network), each piece behind a capability. Mods stay sandboxed: they get the parts that don't reach outside the game. This is a plan; the roadmap tracks it as M8.

## Where things stand

- **Written in Oxeon.** The prelude (`crates/oxeon-types/library/`: `core`, `alloc`, `std` and `bevy`) holds `Option`, `Result`, `Vec`, `String` and `str`, `Box`, `HashMap`, `HashSet`, the iterators, the numeric and text methods, the math library, `rand`, and Bevy's math types. It's compiled with every program and type-checked lazily.
- **Rust's paths.**
  - The prelude's items are defined at its root, and re-exported where Rust has them: `std::option`, `std::result`, `std::vec`, `std::string`, `std::boxed`, `std::iter`, `std::ops`, `std::str`, `std::num`, `std::fmt`, `std::cmp`, `std::collections`, `std::convert`, `std::any`, `std::panic`, `std::process`, `std::f32`/`std::f64`, `std::slice`, `std::char`, and the collections' modules (`std::collections::hash_map`, `btree_map`, `hash_set`, `btree_set`, `vec_deque`, `binary_heap`). Iterator types are there too (`std::str::Chars`, `std::slice::Iter`, `hash_map::Keys`), some under Rust's name for a type the library shares (`btree_map::Iter` is `BTreeIter`, `hash_set::Iter` is a map's `Keys`).
  - `core::` and `alloc::` reach the same modules.
  - Paths resolve from any module, including inside function bodies.
  - A `std`, `core` or `alloc` path to something Oxeon doesn't have is an error (E0432). The exception is a name the compiler knows without declaring it (`std::cmp::PartialEq`, `std::marker::Copy`, ...).
- **The OS through the host.** What a program does outside its memory goes through host calls (`log`, `format`, `random`, `spawn`, `exit`, ...), each gated by a capability: log, random, commands, messages, resources, assets. A program reaches the operating system too, through WASI and Oxeon's own `oxeon_net` (sockets) and `oxeon_thread` (threads) imports, only as far as its `[sandbox]` grants (PROGRAMS.md); a mod is refused all of them.

## Coverage today

A survey (December 2026, Oxeon 0.0.10) ran 158 everyday uses of Rust's standard library, one line each, through `oxeon run` (`crates/oxeon-compiler/tests/std_survey.tsv`). **53 work (34%).**

| Area | Works | Missing |
|---|---|---|
| `Option` | 1 / 11 | `filter`, `flatten`, `as_ref`, `as_mut`, `take`/`replace`, `xor`, `zip`, `get_or_insert`, `is_none_or`, `iter`, `unwrap_or_default` |
| `Result` | 1 / 6 | `as_ref`, `is_ok_and`, `transpose`, `iter`, `unwrap_or_default` |
| `Vec` and slices | 7 / 23 | `drain`, `split_off`, `resize`, `extend_from_slice`, `fill`, `rotate_left`, `retain_mut`, `concat`, `join`, `repeat`, `chunks_exact`, `starts_with`; `iter_mut()` as an iterator (it only works in `for`) |
| `str` | 4 / 17 | patterns beyond `&str` (`split(',')` with a `char`, closures), `split_once`, `strip_prefix`, `rfind`, `trim_matches`, `char_indices`, `splitn`, `get`, `is_char_boundary`, `eq_ignore_ascii_case` |
| `String` | 5 / 11 | `insert`, `retain`, `into_bytes`, `from_utf8`, `replace_range`, `fmt::Write` for `String` |
| `char` | 6 / 6 | |
| Numbers | 6 / 19 | `checked_*`, `saturating_*`, `overflowing_*`, `rem_euclid`/`div_euclid`, `abs_diff`, `next_power_of_two`, `to_le_bytes`/`from_be_bytes`, `from_str_radix`, `total_cmp`, `TryFrom`/`TryInto`, `mul_add` |
| Iterators | 9 / 25 | `flat_map`, `flatten`, `scan`, `reduce`, `partition`, `unzip`, `find_map`, `map_while`, `cycle`, `rposition`, `eq`, `is_sorted`; `std::iter::{repeat, once, empty, from_fn, successors}` |
| Collections | 2 / 9 | `HashMap::extend`, `HashSet`'s `union`/`intersection`/`difference`, `BTreeMap`, `BTreeSet`, `VecDeque`, `BinaryHeap` |
| `std::mem` | 0 / 4 | `swap`, `take`, `replace`, `size_of` |
| `std::cmp` | 4 / 5 | `Reverse` in `sort_by_key` |
| `Rc`, `Cell`, `RefCell`, `Arc` | 1 / 5 | all but `Box` |
| `Default` and friends | 3 / 9 | `T::default()`, `Default::default()`, `#[derive(Default)]` values, `Vec::default()`, `<T as Default>::default()`, `impl Fn` returns |
| `std::time` | 0 / 1 | `Duration` |
| Formatting | 3 / 4 | widths and precisions from arguments (`{:w$}`) |
| Ranges | 1 / 3 | `contains`, `is_empty`, `start`/`end` |

The survey also found compiler gaps that stop library code:

- `<T as Trait>::f` works in expressions, on any type (`<&str as Show>::show`, `<(u8, bool) as Default>::default()`), with the trait's arguments (`<u32 as From<u8>>::from`), and calls that trait's `f` even when another of the type's traits has one; without a trait (`<Vec<u8>>::new()`), on a type that's a name.
- The compiler's traits' methods (`Clone`, `ToString`, `PartialEq`, `Ord`, `Into`, ...) by path: through the trait (`Clone::clone(&v)`, `Into::<u64>::into(x)`) or a type that has it (`P::clone(&p)` with `#[derive(Clone)]`, `u64::cmp(&5, &x)`); a library trait's with its arguments written (`AsRef::<str>::as_ref(&s)`). `Ord`'s `max`, `min` and `clamp` work on any type that derives or implements it (`p.max(q)`, `P::min(p, q)`, `Ord::max(p, q)`).
- `impl Trait` works in parameters and returns.
- Blanket impls work, but the library doesn't use them yet: `ToString` isn't given to every `Display` type, nor `Iterator` to `&mut I`.
- `Drop` runs (MEMORY.md), and collections drop their elements and free their memory. An `Rc`'s value is dropped with the last `Rc`, and its block freed with the last `Rc` or `Weak`; a closure in a `Box<dyn Fn>` doesn't drop what it captured.
- An unknown method on a prelude type is only a note in a lone file (see [DIAGNOSTICS.md](DIAGNOSTICS.md)).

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

Rather than inventing host functions for files and sockets, Oxeon programs use **WASI** through `wasmtime-wasi`: for now Preview 1 (`wasi_snapshot_preview1`), which core WebAssembly modules import directly, as Oxeon's code generation makes them; 0.2 (and 0.3 when it's stable) with the component model. The library declares the functions it uses (`#[wasi] fn __wasi_fd_write(..);`) and code generation imports them:

- **Scoped by design:**
  - A program sees only the directories it was given ("preopens"), resolved by `cap-std`, so `..` and symlinks can't escape them.
  - It sees only the environment variables, arguments and sockets the host allows.
- **Rust's `std` behind it:** `wasmtime-wasi` implements it with Rust's `std` and `tokio`, already reviewed and maintained for exactly this.
- **Small Oxeon library code:** `std::fs::File`, `std::env::args` and the rest are written in Oxeon over WASI's imports, the way Rust's own `std` is written over them on `wasm32-wasip2`.
- **In the browser:** a small shim (`oxeon-runtime`'s `browser_os.rs`, done) gives what a page can, by the same grants: standard output and error to the console (or a sink the host sets), the arguments and variables granted, `Instant` from `performance.now()` and `SystemTime` from `Date.now()`, sleeping by watching the clock (programs run in a worker), and each directory granted as an in-memory one, empty at the start. The input is empty. The network and threads are refused when the module loads, naming what the program uses.
- **The network, outside WASI for now.** Preview 1 can't open a connection (wasmtime-wasi 51's `sock_accept`, `sock_recv`, `sock_send` and `sock_shutdown` work only on descriptors the host opened, and log "not implemented"), and Preview 2's `wasi:sockets` and `wasi:http` exist only for components, which Oxeon doesn't emit. So `std::net` calls host functions of Oxeon's own, imported from `oxeon_net` (`tcp_connect`, `tcp_read`, `tcp_write`, `tcp_shutdown`, `tcp_close`, `tcp_set_timeout`, `tcp_addr`), declared in the library with `#[net]` as WASI's are with `#[wasi]`. They return WASI error numbers, so errors read as on Linux (`Connection refused (os error 111)`). The host connects with Rust's `std::net`, only where the grants list (`net = { connect = ["example.com:80"] }`), checked by name before anything is looked up. A program's granted name reaches whatever it resolves to, loopback and private networks included (kept on purpose: the user granted that name, and internal hosts are legitimate; an editor plugin's names reach only public addresses, `plugin_may_reach`). A program holds at most 1024 sockets at once, a plugin 256 (`handles.rs`), copies included; one more is `EMFILE`. Once Oxeon emits components, `std::net` moves to `wasi:sockets` and programs don't change.

## Capabilities for programs

The `[sandbox]` table and `oxeon run` options grow these. All are off by default:

```toml
[sandbox]
allow = ["log", "random", "clock", "stdin", "args"]
env = ["HOME", "LANG"]                  # variables the program can read
fs = { read = ["data"], write = ["out"] } # directories, relative to the package
net = { connect = ["example.com:443"], listen = ["127.0.0.1:8080"] }
process = ["git"]                        # std::process::Command: programs it may run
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
- **`std::process::exit(code)`** ends the run with that code, without a capability, as do `main` returning an `ExitCode` and `abort()`; `std::process::id()` needs none either.
- **Standalone executables** (`oxeon build`) carry their sandbox, as today, so a program built with `fs` grants keeps exactly those.

## Keeping mods sandboxed

Four checks, so one mistake doesn't open a hole:

1. **The compiler** (done):
   - Code compiled as a mod (`Options::target` is `Target::Mod`: the plugin's mods, a package with `kind = "mod"` in `[package]`) can't name the OS layer. `use std::fs;` in a mod is an error, where it's first named: "`std::fs` isn't available to mods: they reach the game only through its systems", with what a mod does instead (Bevy's `Time`, the game's log).
   - Refused: `std::fs`, `std::env`, `std::net`, `std::thread` (`sleep` too), `std::process` (`exit` too), `std::io`'s `stdin`, `stdout` and `stderr`, `std::time::Instant` and `SystemTime`, and `Path`'s methods that look at the file system (`exists`, `metadata`, `read_dir`, ...). `println!` and the logging macros stay (the game's log), and so do `Duration`, `Path` as text and `std::io`'s traits.
   - A module compiled for a mod that still imports an OS function (WASI's, `oxeon_net`'s, `oxeon_thread`'s) is refused, and so is such a module compiled ahead of time when the plugin loads it.
   - The language server shows the same error, for a package with `kind = "mod"` and for a file with a game's bindings.
2. **Completions** (done): the language server doesn't offer a mod what the compiler refuses it (the same list, `oxeon_compiler::sandbox`), after `std::` or a dot.
3. **The runtime** (done): the game's `Linker` never defines WASI or OS imports, and capability checking refuses any module that imports them.
4. **The plugin** (done): `RuntimeConfig` for mods has no OS capability fields at all, so a game can't grant them by accident; it compiles mods as mods.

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
- **For the library's own APIs** (from the survey):
  - `<T as Trait>::f` in expressions (done);
  - the library's blanket impls (`impl<T: Display> ToString for T`, `impl<I: Iterator> Iterator for &mut I`; the language has them);
  - a `Pattern` trait for `str`'s searches (`&str`, `char`, `&[char]`, closures);
  - `Any` with downcasting (done, and a caught panic's payload is its message).

## Order

The library's own APIs come first: they don't need the OS, they help mods and programs alike, and most can be written in Oxeon today. Each step adds tests, and the survey's coverage goes up with it.

1. **A coverage test** (done).
   - The survey (`crates/oxeon-compiler/tests/std_survey.tsv`, each use with its status in 0.0.10) becomes a test (`std_coverage.rs`): each line expected to work, or listed as missing with the step that adds it.
   - The standard library page shows the table, generated from the test, so it's never out of date.
2. **The library's shape** (done):
   - Rust's paths for everything in the prelude, as re-exports (as Rust's prelude is), so new APIs land where Rust has them;
   - `use std::...` resolves for all of it, and inside function bodies too;
   - a path to what `std` doesn't have is an error.
3. **`Option` and `Result`:** the rest of their methods (done).
4. **Iterators** (done):
   - the missing adapters and consumers, and `std::iter`'s constructors;
   - `iter_mut()` as an iterator for `Vec` and slices;
   - ranges' `contains`, `is_empty`, `start` and `end`.
5. **Numbers** (done): `checked_*`, `saturating_*`, `overflowing_*`, the Euclidean operations, byte conversions, `from_str_radix`, `total_cmp`, and `TryFrom`/`TryInto` with Rust's errors.
6. **`Vec` and slices** (done): the missing methods; `concat` and `join`.
7. **Text** (done):
   - a `Pattern` trait for `str`'s searches, and the missing `str` and `String` methods;
   - `fmt::Write` for `String`;
   - `from_utf8` with its error.
8. **Collections** (done): `HashMap` and `HashSet`'s missing methods, set operations, then `BTreeMap`, `BTreeSet`, `VecDeque` and `BinaryHeap`, written in Oxeon (`BTreeMap` as a sorted list for now).
9. **`std::mem`, `cmp::Reverse`, `Default`** (calls, derived values, `Vec::default()`), and **`std::time::Duration`** (done).
10. **The compiler gaps above:** `<T as Trait>::f` (done), `impl Trait` (done), blanket impls (done; next `ToString` for every `Display` type), `Drop`, `Any::downcast_ref`, `Deref`, `Rc`, `Cell` and `RefCell` (done).
11. **Pure `std`** (done): `std::io`'s traits and types (`Read`, `Write`, `BufRead`, `Cursor`, `io::Error`).
12. **A freeing allocator for programs.** Mods keep the per-call arena.
13. **The operating system for programs (WASI):**
    - capabilities and the mod-side refusals (done: `args`, `env`, `stdin`, `clock`, and the runtime's refusal);
    - `std::env`, `std::io::{stdin, stdout}`, `std::time::{Instant, SystemTime}`, `std::thread::sleep` (done);
    - `std::fs` and `std::path` (done);
    - `std::net`: `TcpStream` going out, `TcpListener` and `UdpSocket`, with `net` grants (`connect`, `listen`), and the addresses (done);
    - `std::process::Command`, with `process` grants (done);
    - `std::thread` and `std::sync` (see [THREADS.md](THREADS.md));
    - the browser shim (done).

Done since the first version of this plan: the `core` traits (`Display`, `PartialEq`/`PartialOrd`/`Ord` by hand, `Ordering`, `From`/`Into`, `Hash` through derive), `HashMap` and `HashSet`, `std::panic::catch_unwind` and `std::process::exit`.
