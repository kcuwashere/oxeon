# Standalone programs: plan

How Oxeon packages become fully capable programs: what someone would write in Rust (a command-line tool, a server, a long-running service, a game) written in Oxeon, built into one file, run anywhere the `oxeon` command runs, and able to do what the Rust program does, inside a sandbox it states. This is the plan that ties the others together:

- [MEMORY.md](MEMORY.md): memory that's freed, and `Drop`;
- [STD.md](STD.md): the standard library and the operating system;
- [THREADS.md](THREADS.md): threads;
- [ARCHITECTURE.md](ARCHITECTURE.md): `std` as a library and programs as a target.

The roadmap tracks it in M6, with the parts it shares in M2, M7, M8 and M9.

## What "fully capable" means

A program is fully capable when the Rust programs below can be written in Oxeon, as valid Rust, and behave the same. Each one becomes a test (`examples/programs/`): built with `oxeon build`, run, its output and exit status compared with the same program built by `rustc`. They're the definition of done for this plan:

| # | Program | Needs |
|---|---|---|
| 1 | **`wc`**: counts lines, words and bytes of files named on the command line, or of standard input | arguments, files, stdin, exit codes |
| 2 | **`grep`**: lines matching a pattern, in a directory tree | directory walking, text, `Pattern`, iterators |
| 3 | **A to-do list** kept in a JSON file | files, structs, enums, `HashMap`, error handling with `?` and `Box<dyn Error>` |
| 4 | **An HTTP client** that fetches a page and reports its status | networking (outgoing), TLS through the host |
| 5 | **A chat server**: many clients over TCP, one thread each, a shared list of them | sockets, threads, `Arc<Mutex<..>>`, channels |
| 6 | **A long-running service** that ticks, keeps state and frees what it drops | unlimited fuel, the freeing allocator, `Rc<RefCell<..>>`, `Instant`, `sleep` |
| 7 | **A terminal game** (`snake`): keys in, the screen redrawn each frame | raw terminal input, frame loops, `Duration` |
| 8 | **A Bevy game**, whole, in Oxeon: a window, sprites, input | the Bevy runner (below) |
| 9 | **A library with tests**: a package with `#[test]`s and a dependency | `oxeon test`, dependencies |

## Where things stand (December 2026)

**Done:**

- **`oxeon build`** writes one executable: `oxeon-standalone`, a runner without the compiler (10.8 MB with TLS from a plain `cargo install`; 4.2 MB built with the `runner` profile's settings: symbols stripped, fat LTO and `opt-level = "s"`, which cost nothing measured, as a program's code is Cranelift's), with the program, its code compiled ahead of time, its log sites and its `[sandbox]` appended. Programs start without compiling: 2 ms for the to-do list, against 19 ms when they were compiled at each start. Without the runner installed, the executable is a copy of `oxeon` (about 36 MB), as before.
- **Output and exits behave as in Rust:**
  - output streams as it's printed;
  - `main` returning `Err` exits with status 1, `std::process::exit` with its code, a panic with 101.
- **The language** covers most of what programs use: generics, traits (static and `dyn`), closures, iterators, `Option`/`Result` with `?`, `String`, `Vec`, `HashMap`, `Box`, modules and packages with dependencies, and `Drop`.
- **Running for long:** `fuel = "unlimited"` (never a mod's), with memory from a free-list allocator that reuses what's freed (MEMORY.md step 4); `std::thread::sleep`, as precise as Rust's; and `[run]` frame loops (a function called each frame, at an `fps`) for `oxeon run` and executables, which `oxeon inspect` shows. `std`'s calls into the operating system free their buffers, so a program that asks the time a million times stays in the same memory.
- **Shared state:** `Rc`, `Weak`, `Arc`, `Cell` and `RefCell`. An `Rc`'s block is freed with its last reference, so a loop that makes and drops `Rc<RefCell<..>>`s doesn't grow memory.
- **The operating system, as granted:** arguments, the environment, standard input, the clocks, files (`std::fs`, `read_dir`), `std::path`, and the terminal (`crossterm::terminal`'s raw mode and size, built in; `std::io::IsTerminal`). In the browser, a shim in the runtime gives the same by the same grants, but for the input, the terminal, the network and threads: output to the console, the clocks from `performance.now()` and `Date.now()`, and in-memory directories; the book's **Run** buttons use it.
- **`oxeon inspect <executable>`** (and `OXEON_INSPECT=1 ./program`) says what a built program is without running it or loading its code: its name, the oxeon that built it and the platform its code is for, its runner, and its sandbox (fuel, memory, capabilities, variables and directories).
- **`oxeon test`** runs `#[test]` functions (`#[cfg(test)]`, `#[ignore]`, `#[should_panic]`, tests returning `Result`), each in an instance of its own in the package's sandbox, and reports them as `cargo test` does.
- **Reference programs 1 to 3:** `wc`, `grep` and the to-do list (a JSON file it reads and writes, with a JSON reader and writer of its own) are in `examples/programs/`. `crates/oxeon-cli/tests/programs.rs` runs each with `oxeon run` and, on Unix, built by rustc, and checks both print the same and exit the same.
- **Program 6:** `examples/programs/service/` ticks, sleeping between ticks: it takes jobs from clients (`Rc`, `Weak`, `RefCell`, `Cell`, a `Drop` that counts the clients who leave), works through a `VecDeque` of them and drops each when it's done. Its sandbox gives it unlimited fuel and 4 MiB: 40,000 ticks move 198 MB of jobs through those 4 MiB (the whole process stays at 5.2 MB) and print what rustc's build prints. Built, 1000 ticks of 1 ms take 1.17 s, against 1.12 s for rustc's build.
- **Program 9:** `examples/programs/semver/` is a library (versions and requirements: parsing, ordering, matching) with ten `#[test]`s, `#[should_panic]`, `#[ignore]` and a test returning `Result` among them. `examples/programs/pick/` picks versions from an index with `semver`, which it depends on from git. Both are also Cargo packages, and `programs.rs` checks that `oxeon test` prints what `cargo test` prints for the same source, with and without the ignored tests, a filter and `--exact`.
- **Program 4:** `examples/programs/fetch/` fetches a page with HTTP/1.1 over `std::net::TcpStream` and reports its status, the headers asked for and the body (by length, chunked, or to the end), exiting as `curl --fail` does. Its sandbox grants `net = { connect = ["localhost:*", "127.0.0.1:*"] }`; `programs.rs` serves it from a test server and checks it does what rustc's build does.
- **TLS through the host:** `fetch` does `https://` with the `native_tls` crate, which Oxeon has built in: the host does the handshake and the encryption (rustls with aws-lc-rs, Mozilla's roots) over a connection the program opened, so TLS needs no grant of its own, and a mod can't name it. `programs.rs` serves it over HTTPS with a test CA (`--cacert`), and checks an untrusted certificate is refused (exit 60). `#[cfg(oxeon)]` holds its TLS code, so rustc still builds it (without `https://`): `cfg` decides as rustc does for `wasm32-wasip1`. The runner grows from 6.3 MB to 10.6 MB (stripped: 4.0 to 7.7 MB).
- **Program 5:** `examples/programs/chat/` is a chat server: a thread per client, `Arc<Mutex<HashMap<id, TcpStream>>>` of their connections (`TcpStream::try_clone` gives each a writing half), and an `mpsc` channel to a thread that logs each event and broadcasts it. Its sandbox gives it unlimited fuel, `net = { listen = ["127.0.0.1:*"] }` and `threads = 64`. `programs.rs` has three clients join, talk and leave, each step waiting until everyone has heard it, and checks that the server prints what rustc's build prints. Built, 50 clients saying 20 lines each (50,000 lines delivered) take 103 ms (rustc's build: 67 ms), and the process peaks at 13.6 MB (3.5 MB).
- **Program 7:** `examples/programs/snake/` is a snake game in a terminal. A thread reads keys and sends them over an `mpsc` channel; the main loop waits for one with `recv_timeout` until the next tick, moves the snake and redraws the board with ANSI escapes. `#[cfg(oxeon)]` puts the terminal in raw mode with `crossterm::terminal::enable_raw_mode` (built in, behind the `terminal` grant), so keys arrive as they're pressed; when its input isn't a terminal (`std::io::IsTerminal`), each byte is one tick of a recorded game, which `programs.rs` compares with rustc's build. `tests/terminal.rs` plays it live in a pseudo-terminal, and checks the terminal is back in canonical mode after a program returns, panics or exits in raw mode.
- **Mods stay mods:** the compiler refuses a mod that names the operating system (`std::fs`, `std::env`, `std::net`, threads, processes, standard input and output, the clocks) where it names it, for the plugin's mods, packages with `[package] kind = "mod"` and, in the language server, files with a game's bindings; a mod's module that still imports the OS is refused, and the runtime never gives a mod an OS function.
- **Panics unwind:** a panic drops what the frames it leaves hold, up to the `catch_unwind` that catches it or out of `main`, as in Rust, so a program that catches panics doesn't leak (MEMORY.md).
- **Dependencies from git** (`{ git = "..", tag = ".." }`, or a `branch` or `rev`), fetched with the `git` command into `~/.oxeon` and locked to a commit in `Oxeon.lock`, which `oxeon update` moves.
- **UDP:** `std::net::UdpSocket`, with no grant of its own: binding is listening (`listen`), and sending needs `connect` except to an address the socket has heard from, so a server answers its clients with `listen` alone. Built, a round trip of 64 bytes over loopback takes 2.2 µs connected (`send`/`recv`) and 2.7 µs with `send_to`/`recv_from`, against 1.3 and 1.5 µs for rustc's `-O` build.
- **Large blocks:** the allocator that reuses freed memory (threads, `fuel = "unlimited"`) rounds a block above 4 KiB up by at most a quarter rather than to a power of two: a program holding a 130 MiB `Vec` runs in 190 MiB of `max_memory` (it needed 300), with no change in speed.
- **Bulk memory:** `Vec::resize`, `fill` and `vec![x; n]` of `Copy` elements use WebAssembly's `memory.fill` and `memory.copy`: resizing a `Vec<u32>` to 4 million elements takes 0.7 ms, as rustc's `-O` build does (3.6 ms before, 12.2 ms for `u8`). `clone`, `to_vec` and `extend_from_slice` copy them at once too, `String`'s `clone` with them: cloning 16 MB of bytes takes 2.1 ms (75 ms before; rustc's build 2.3 to 7.3 ms), and ten clones of 1 MB of text 2.1 million fuel (844 million).
- **Arrays of any length:** `[u8; 100_000]` and longer (the limit was 65,536), laid out by a stride rather than as a field per element. Long arrays are compared, hashed, cloned, printed and dropped in loops, so the code doesn't grow with them: a program cloning and comparing a struct holding a 10,000-element array 200 times compiles and runs in 0.05 s (10.4 s and 269 MB before; at 20,000 elements it didn't compile). `[x; n]` fills by copies that double: 500,000 bytes in 5.8 µs (rustc's `-O` build: 5.1 µs). Built, a sieve over a `[bool; 500_000]` takes 1.8 ms (0.73 ms), and copying and comparing two `[u32; 100_000]` 66 µs (13.5 µs). `let a = [0; N]` is filled where it is, so a 1 MB array fits the 1 MiB stack, and large values that aren't alive at the same time share their room in the frame (two 560 KB arrays used in turn fit). A value is built where it goes: a struct literal's array field in the struct, a function's result in the caller's memory, and `Box::new(value)` in the box when the value can't panic, so a 600 KB field or result takes its room once (it overflowed), and `Box::new([0u8; 2_000_000])` never touches the stack. Values that need dropping share their room too: each is alive, for the frame, wherever its drop flag may be set (from where it's given its value to where it's moved or dropped), so a panic's cleanup still finds what it drops. A function with eight 300 KB structs holding a `String`, one alive at a time, takes 300 KB of frame (2.4 MB before, which overflowed), and a panic in any of their scopes drops what rustc's build drops. A function returning a 16 KB struct takes 0.095 µs a call (0.32 before; rustc's `-O` build: 0.15), and boxing a 400 KB array 4.8 µs (15.4; rustc: 4.4). An array's elements are dropped with it, and a `for` loop's item at the end of each turn. `std::array::from_fn`, and arrays' `map`, `each_ref` and `each_mut`, fill the new array where it is: over 20,000 `u32`s, `from_fn` takes 33 µs, `map` 37 µs and `each_ref` 13 µs (rustc's `-O` build: 2.9, 4.1 and 8.1; a hand-written loop in Oxeon, 20 µs), the closure called for each element.
- **Text from bytes:** `String::from_utf8` (and the new `std::str::from_utf8`) checks 32 ASCII bytes at a time and a multi-byte sequence at once, so `fs::read_to_string` reads 8 MB of English at 3.6 GB/s, and of mixed text at 1.3 GB/s (476 and 334 MB/s before; rustc's `-O` build: 11.8 and 2.8 GB/s).
- **128-bit integers:** `u128` and `i128`, with Rust's operators, casts, methods, parsing and printing, and `Duration::as_millis`, `as_micros` and `as_nanos`. They're two `u64`s, and their operators are inline but for division, which calls the library: a multiply-add takes 9.8 ns (`u64`: 2.6 ns; rustc's `-O` build: 1.6 ns), a division 42 ns (2.7 ns) and `to_string` 322 ns (16 ns). They print in any base Rust's do.
- **Threads:** `std::thread` (`spawn`, `join`, `Builder`, `scope`, `current`), `Mutex` with poisoning, `RwLock`, `Condvar`, `Once`, `OnceLock`, `Barrier`, `mpsc` channels, and `Arc` with atomic counts, behind a `threads = N` grant. `static`s of them (`static NEXT: AtomicUsize`, `static LOG: Mutex<Vec<String>>`) are set on first use, by whichever thread gets there first while the others wait, and a `static mut` works in `unsafe` code. Each thread is an instance of the module on one shared memory; the threads share WASI, the connections and the fuel budget, and a deadlock ends the program with an error (THREADS.md).

**Missing:**

- **Language gaps** programs hit (STD.md step 10):
  - lifetimes in signatures (checked conservatively).
- **Distribution:** `oxeon build --target <triple>` builds for any of five platforms (Linux and macOS on x86_64 and aarch64, Windows on x86_64), compiling the code for that platform's processor (Cranelift for every architecture adds 3.1 MB to `oxeon`, 43.4 to 46.6 MB), on the runner released with its version, which `oxeon` downloads once into `~/.oxeon/runners/` and checks against the SHA-256 it carries, or on one given with `--runner`. Each runner says which platform it's for in its marker, and `oxeon build` refuses one for another. `oxeon-standalone` is installed with `cargo install`. CI's Runners workflow builds the runner for every platform on its own machine and writes their digests (`runners.toml`), and programs it builds on Linux for every platform run the same on each, macOS included; publishing them with each release is next (section 6): 0.0.14 has none, so until then a runner for another platform is given with `--runner`.
- **Packages:** dependencies by path or from git; none from a registry yet.
- **Host extensions:** in the runtime and the compiler (`#[ext]` declarations, `Runtime::add_extension`, the `ext:<name>` grant, text and bytes by their address), and in packages (`[extensions]` by `path` or `git`, `ext::<name>`, runners `oxeon` builds with Cargo for `oxeon build` and `oxeon run`, shown by `oxeon inspect`, and `oxeon test` through test executables on that runner); a dependency's extensions and crates.io ones are to come (section 7, step 4).
- **Tooling:** no debugger support; a panic shows its backtrace with `RUST_BACKTRACE=1`, but a caught panic (a joined thread's) doesn't.

## Goals

1. **Rust's programs, unchanged.** Programs use Rust's APIs (`std::env::args`, `std::fs::read_to_string`, `std::net::TcpStream`, `std::thread::spawn`), so the code stays valid Rust and Rust's documentation applies.
2. **A sandbox that's stated, not assumed.** Everything a program can reach outside itself is a capability in its `Oxeon.toml`. Anyone can see them in a built program (`oxeon inspect`) before running it, and the program can't widen them.
3. **One small file that starts fast,** for every platform the `oxeon` command supports, built from any of them.
4. **Mods stay mods.** None of this widens what a mod can do. Programs and mods are two targets (ARCHITECTURE.md): what a program gets, a mod doesn't link.

## The parts

### 1. Memory and lifetime of values (MEMORY.md, M2/M7)

- `Drop` (done), then the prelude's types freeing their memory, then a free-list allocator for programs.
- `Rc`, `Weak`, `Cell`, `RefCell` on top.
- Panics that unwind and run drops, for `catch_unwind` and threads' `join` (done).

### 2. Running for long (M6)

- `fuel = "unlimited"` for programs, never mods. A program built from someone else's package can't spin forever unless its manifest says so.
- `[run]` frame loops in `Oxeon.toml` (a function called each frame, at an `fps`), as `oxeon run --frames` does.
- `std::time::{Instant, Duration, SystemTime}` and `std::thread::sleep`, so a program can write its own loop.
- Ctrl-C stops a program between frames, or as any process stops.

### 3. The operating system, through WASI (STD.md, M8)

Programs reach the OS through WASI (Preview 2, `wasmtime-wasi`), each part behind a capability in `[sandbox]`:

| Rust API | Capability | Notes |
|---|---|---|
| `std::env::args`, `var`, `vars` | `args`, `env = ["HOME", ..]` | only the variables listed |
| `std::io::{stdin, stdout, stderr}`, `BufRead` | `stdin` | stdout and stderr are always there |
| `std::fs` | `fs = { "data" = "rw", "assets" = "r" }` | directories mapped in, read-only or read-write; nothing else on the disk |
| `std::time::SystemTime`, `Instant` | `clock` | |
| `std::net::{TcpStream, TcpListener, UdpSocket}` | `net = { connect = ["example.com:443"], listen = ["0.0.0.0:8080"] }` | hosts and ports listed |
| TLS (`native_tls`, built in) | `net` | the host does TLS over a connection the program opened |
| `std::process::Command` | `process = ["git"]` | programs listed, by name on the host's `PATH` or by path; no shell; not WASI: a host capability of Oxeon's (done) |
| `crossterm::terminal` (built in): raw mode, size; `std::io::IsTerminal` | `terminal` (`IsTerminal` needs none) | raw mode needs `stdin` too; the host leaves it when the program ends, however it ends; the cursor and colours are ANSI escapes printed to stdout (done) |

- **`std` is library code over the host interface** (ARCHITECTURE.md): `std::fs::read_to_string` is Oxeon calling `wasi:filesystem` through declared imports, not compiler code.
- **A denied capability** is an error when the module loads ("the program uses `net`, which its sandbox doesn't allow"). A path outside the mapped directories is an `io::Error` with `PermissionDenied`, as an OS would give.

### 4. Threads (THREADS.md, M7)

- `Send`/`Sync`, then shared memory and atomics, then `std::thread::{spawn, scope}`, `Arc`, `Mutex`, `RwLock`, `Condvar`, `mpsc`, behind a `threads` capability with a limit.
- Later, **`async`/`.await`** with a small executor in `std`: WASI Preview 3's async sockets and files for servers that don't want a thread per client. That's after threads, and it's a separate design.

### 5. The language programs need (M2, M8)

In the order the reference programs need them:

1. Blanket impls and `Box<dyn Error>` with `?` (done), then `ToString` for every `Display` type (programs 3, 4).
2. `impl Trait` in arguments and returns (iterator-heavy code, programs 2, 3) (done).
3. `Rc`/`RefCell` (program 6) (done).
4. Lifetimes in signatures, checked (structs holding references, parsers).
5. `macro_rules!` (programs that define their own `vec!`-like helpers) (done, without hygiene), then derive macros for `serde`-like serialization written in Oxeon.

### 6. Small, fast executables for every platform (M6)

- **A runner binary** (done: `oxeon-standalone`): the runtime, Wasmtime and the host interface, without the compiler or the language server. `oxeon build` appends the program to it.
- **Compiled ahead of time** (done): the executable carries Wasmtime's compiled code (`Engine::precompile_module`), for its platform without the building machine's own CPU features. The runner has no compiler to fall back on, so code that doesn't fit is an error that says to build again; a copy of `oxeon` compiles the module instead.
- **`oxeon build --target <triple>`** builds a package's executables for another platform: `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`, `aarch64-apple-darwin` or `x86_64-pc-windows-msvc` (the platforms the VS Code extension is built for), into `target/<triple>/<name>` (`.exe` for Windows). Without `--target`, the platform `oxeon` runs on, as now. The plan:
  - **The code:** `oxeon` compiles the module ahead of time for the target's baseline CPU, as it does for its own platform, with Cranelift for every architecture (Wasmtime's `all-arch`; what it adds to `oxeon` is measured first).
  - **The runner:** `--runner <path>` names one, offline. Otherwise, for `oxeon`'s own platform, the one installed next to it, as now. Otherwise the cache (`~/.oxeon/runners/<version>/<triple>/`), and otherwise `oxeon` downloads it from the GitHub release of its own version (`v<version>`, the asset `oxeon-standalone-<triple>[.exe]`) into the cache. Each runner records its target next to its version (the marker `oxeon inspect` reads), and `oxeon build` refuses a runner that isn't the target's or its version's.
  - **Checked:** `oxeon` carries the SHA-256 of each of its version's runners (`crates/oxeon-cli/runners.toml`), and refuses a downloaded or cached runner whose digest differs. A release's files can be replaced, but a published crate can't, so a runner is as trusted as the `oxeon` that downloads it. A runner given with `--runner` is the user's own file and isn't checked against the digests.
  - **Released** (the workflow and the digests: done): the Runners workflow (`release-runners.yml`) builds `oxeon-standalone` on each platform's machine with the `runner` profile (4.2 MB on Linux), checks each runs there and says its platform, and writes `runners.toml` from their digests. The release's pull request commits that file (`scripts/runner-digests.sh <run>`), and after the merge the same files go into the GitHub release `v<version>`, the first release made there (docs/RELEASING.md). `oxeon-standalone` doesn't depend on `oxeon-cli`, so committing the digests doesn't change the runners they describe. `runners.toml` has none for 0.0.14, which was released without them.
  - **Downloaded** over HTTPS with `ureq` on the rustls (aws-lc-rs) and Mozilla roots Oxeon already builds, so there's no second TLS stack. (done) `runners.rs`'s tests serve a release from a local server: a runner is downloaded once and cached, a cached file that changed is downloaded again, a download with another digest is refused and not cached, and a missing one is an error naming its address. `OXEON_RUNNER_URL` replaces the releases' address (a mirror), and `OXEON_HOME` moves the cache. The Runners workflow builds `wc` and `grep` on Linux for all five platforms, on their runners, and runs them on each platform's machine against `programs.rs`'s expected output (`scripts/cross-built.sh`): they pass on all five (done).
  - **In this order:** `--target` with `--runner` (cross-compiled code, the runner's target, the output path: done); then the release workflow and the digests (done); then downloading and the cache (done); then publishing them with the next release.
  - **macOS** runs an executable whose appended program its signature doesn't cover: CI builds a program on Linux for both Macs and runs it on an Apple Silicon machine, natively and, for the Intel one, under Rosetta (the linker's ad-hoc signature on Apple Silicon covers only the runner).
- **`oxeon inspect <executable>`,** and `OXEON_INSPECT=1 ./program`, print the program's name, version and sandbox without running it (done).
- **Bundled files** (done): `include_str!`/`include_bytes!`, and `[package] include = ["assets"]` read through `std::fs` as a read-only directory. The executable carries the files (payload format 9) and unpacks them for each run into a folder of its own in the system's temporary folder, which it removes after; `oxeon run` and `oxeon test` unpack them the same way, so a program sees the same files built or not. `oxeon inspect` lists them.

### 7. Host extensions (M6)

Some programs need what WASI doesn't give: a GPU, audio, a database, a native library. In Rust they'd use a crate with native code; in Oxeon, the native code lives in the host, behind the sandbox, as `std`'s does: `std` is Oxeon source over body-less functions the host provides (`#[wasi] fn __wasi_fd_write(..);`, `#[net]`, `#[thread]`, `#[process]`, `#[term]`, each imported from a module of its own, `oxeon_net`, ...). An extension is the same thing written outside Oxeon: host functions in Rust, and the Oxeon source that wraps them.

- **What an extension is:** a Rust crate (`oxeon-ext-sqlite`) with two parts.
  - **Host functions**, on what crosses the boundary as it does for `std` today (`__net_tcp_read(handle: u32, buf: usize, len: usize, out: usize) -> i32`): numbers, byte ranges in the program's memory that the host checks before it reads or writes them (text and bytes in, results into a buffer the program gives, lengths through an out-pointer), handles (`u32`s naming what the extension keeps for the program, closed by it or when it ends), and an `i32` status. No pointer of the program's is kept past a call. The crate implements `oxeon_host::Extension`: its name, its version, its functions (added to the `Linker` under the import module `oxeon_ext_<name>`), and its source.
  - **Its Oxeon source:** a module of declarations (`#[ext] fn __sqlite_open(path: usize, len: usize) -> i64;`) and the safe API over them (`pub struct Connection`, `impl Drop`, `Result<_, Error>`), checked and compiled like the library. Programs `use ext::sqlite::Connection;`.
  - Declared in Rust, not WIT: Oxeon compiles to core WebAssembly modules on WASI preview 1, not components, and the boundary rules above are the ones `std`'s host functions already follow. WIT and the component model stay M5's item; an extension's functions could be generated from WIT later.
- **In a package:** `Oxeon.toml` names the extensions a program uses, by `{ path = .. }` or `{ git = .. }` as dependencies are (and by version from crates.io with packages from a registry), and its sandbox grants each one (`allow = ["ext:sqlite"]`). The compiler adds each extension's source as the module `ext::<name>`, and a program runs only with the extensions its sandbox grants.
- **Custom runners:** a runner with extensions is a Rust program: `oxeon-standalone` as a library (`oxeon_standalone::main_with`) and the extension crates. `oxeon build` writes that crate into `target/runners/<hash>/` (the hash of the extensions and their versions), builds it with `cargo build --profile runner` (so it needs Rust installed, as any native code does), and caches it; `oxeon run` and `oxeon test` build executables on the same runner and run them. For another platform, `--runner` gives one built there (CI's own job, as the release runners are built). The runner's marker lists its extensions and their versions, and the payload the ones it needs: a runner without them refuses the program, and `oxeon inspect` shows both.
- **Extensions are trusted code;** the program isn't. An extension's functions are what keep a program inside its sandbox, so each is reviewed like the runtime's host functions: lengths and handles checked, nothing kept from the program's memory, errors returned rather than panics, and no file, socket or process the program's other grants wouldn't give it (an extension that opens files takes the sandbox's directories, as `std::fs` does). Fuel counts the program's instructions, not an extension's: a slow call is the extension's to bound.
- **Not in the browser** at first: a program that uses an extension doesn't run in the playground, which says so. An extension could add a JavaScript half later.
- **Mods** never name extensions: native code is the game's choice, so a game passes it to its mods with the same mechanism (M10's host table: a Bevy app exposes Rust functions to its mods, as it exposes types now).
- **In this order:**
  1. `oxeon-host` (ARCHITECTURE.md, step 5; done): one table of the host's imports, their signatures and what allows each, read by code generation, the sandbox check and both runtimes; the library's `#[wasi]`, `#[net]` and other declarations name its entries.
  2. The `Extension` trait and `#[ext]` declarations (done, for numbers): `oxeon_host::Extension` gives an extension's name, version, Oxeon source and functions, each a plain Rust function on the extension's state for the program, its memory (checked ranges) and its arguments, so the trait doesn't depend on Wasmtime. `#[ext = "test"] fn add(a: i32, b: i32) -> i32;` is imported from `oxeon_ext_test`, with the declaration's signature (integers only). `Runtime::add_extension` gives a runtime one, which a program uses only when its sandbox grants `ext:<name>` (a program that isn't is refused before it runs, and a runtime without the extension says so); its threads share the extension's state; an extension's `Err` stops the program with its message; mods are refused it, as every OS import. `tests/extensions.rs` compiles a program with a test extension's source as the crate `ext` and runs it.
  3. Text and bytes across (done): an extension's source gives its functions the address of a `&str` or a buffer with Rust's raw pointers, as far as Oxeon has them (`name.as_ptr() as usize`, `buf.as_mut_ptr() as usize`), and the extension reads and writes them through `Memory`'s checked ranges. The test extension's `greet` reads a name and writes `hello, <name>` into the program's buffer, refuses an address outside its memory (`-1`) and a buffer too small (`-2`).
  4. Extensions in packages, and custom runners. The plan:
     - **An extension crate says it is one** in its `Cargo.toml`, `[package.metadata.oxeon] extension = "sqlite"`, keeps its Oxeon source in `oxeon/<name>.ox` (its `Extension::source` is `include_str!("../oxeon/sqlite.ox")`), and gives its extension as `pub fn extension() -> impl oxeon_host::Extension`. `oxeon` reads that `Cargo.toml` (its name and version, or its workspace's version) and that file, and neither compiles nor runs any Rust for it: `oxeon check` and the editor don't need Rust.
     - **`[extensions]` in `Oxeon.toml`:** `sqlite = { path = "../oxeon-ext-sqlite" }`, or `{ git = "..", tag = ".." }` (the crate in the repository whose `extension` is that name, locked in `Oxeon.lock` and moved by `oxeon update` as a git dependency is). The key is the extension's name, and must be the crate's. `sqlite = "0.1"`, from crates.io, comes with packages from a registry; until then it's an error that says to give its `path` or `git`.
     - **`ext::<name>`:** the package's program, library and tests get a crate `ext` with a module for each of its extensions, read from its source file, so diagnostics show that file. A dependency (another Oxeon package) can't list extensions yet: that's an error naming it.
     - **The grant:** `allow = ["ext:sqlite"]` in `[sandbox]`, or `--allow ext:sqlite`, for an extension `[extensions]` lists (another name is an error). It goes into the program's grants, in the payload too; a program whose sandbox doesn't grant an extension it uses is refused before it runs, as it is now.
     - **The custom runner:** `oxeon` writes a crate into `target/runners/<hash>/`, the hash of `oxeon`'s version and each extension's name, crate, version and folder: `oxeon-standalone = "=<oxeon's version>"`, each extension crate by its folder (a git one's checkout in `oxeon`'s cache, so Cargo builds the source `oxeon` read), a `[workspace]` of its own, the `runner` profile, and a `main.rs` that calls `oxeon_standalone::main_with(&[..], EXTENSIONS)`. `EXTENSIONS` is a line in the file, `OXEON-RUNNER-EXTENSIONS sqlite 0.1.0`, that `oxeon inspect` reads as it reads the runner's marker, and `main_with` refuses to run when an extension isn't the one that line names, so the line is true. `oxeon` runs `cargo build --profile runner` (`$CARGO`, or `cargo` on the `PATH`; without it, an error says Rust is needed for extensions) each time, which does nothing when nothing changed and rebuilds an extension whose source did. Its build folder, `target/runners/cargo`, is shared by the project's runners (`OXEON_RUNNER_TARGET_DIR` moves it), and `OXEON_RUNNER_SOURCE=<a checkout of Oxeon>` builds against that checkout's crates instead of crates.io's, for Oxeon's own tests.
     - **The payload** (format 10) lists the extensions the program was compiled with, by name and version. A runner that doesn't have one, or has another version, refuses it and says which. `oxeon inspect` shows the runner's extensions and the program's.
     - **`oxeon build`** puts a program with extensions on its custom runner. `--runner` gives another (it must have them), and `--target` for another platform needs one built on that platform, by `oxeon build` there.
     - **`oxeon run`** can't run such a program itself, since the extensions' code isn't in it: it builds the executable as `oxeon build` does and runs it with the arguments, as `cargo run` does.
     - **`oxeon test`** builds a test executable, as `cargo test` does: the payload lists the program's tests, and a runner whose program has tests runs them, with the test options as arguments. The harness `oxeon test` runs moves into `oxeon-standalone`, so both run tests the same way.
     - **In this order:** the packages, `ext`, the grant, the payload, the runners, `oxeon build` and `oxeon run`, with a test extension in `crates/oxeon-ext-test` (done: Wasmtime is pinned to one version, since a runner Cargo resolved on its own had another patch release, whose code `oxeon`'s didn't load); then `oxeon test` (done: the harness is `oxeon_standalone::harness`, and a payload with a test suite is a test executable).
  5. **Program 10:** a reference program on a real extension, a notes store on SQLite (`oxeon-ext-sqlite`, over `rusqlite`), compared with the same program built by `rustc` with `rusqlite`.

### 8. Games: the Bevy runner (M6)

Program 8: a whole Bevy game in Oxeon, without writing Rust.

- **An `oxeon-game` runner** embeds Bevy (windowing, rendering, input, audio) and `OxeonPlugin`. It exposes Bevy's own components and resources (`Transform`, `Sprite`, `Camera2d`, `ButtonInput<KeyCode>`, ...) through the same bindings mods use.
- **The game is an Oxeon package** whose `plugin(app)` builds the app. `oxeon run` opens the window, and `oxeon build` makes an executable with the game's assets bundled. Hot reload comes for free: it's the mod machinery.
- What the game can do is still the sandbox's choice: files, network and so on are capabilities, as for any program.
- This needs `bevy` as a library target (ARCHITECTURE.md) and Bevy's built-in types exposed. It's the largest single part, and it's last.

### 9. Tooling (M6)

- **`oxeon test`:**
  - `#[test]` and `#[cfg(test)] mod tests`, each test in its own instance (done);
  - `#[should_panic]` and `#[ignore]` (done);
  - output captured as `cargo test` captures it (done);
  - "Run test" in the editor (done).
- **`oxeon bench`,** later: timing in the sandbox, with fuel as a stable measure next to wall-clock time.
- **Backtraces:** a panic prints the stack, by function name and line, from the module's name section and a line table Oxeon emits (done, with `RUST_BACKTRACE=1`; a caught panic's, as Rust's hook prints it, to come).
- **Debugging:** DWARF in the module, so Wasmtime's debug support (`gdb`/`lldb` on the JIT code) shows Oxeon source; later, a debug adapter for the editor.
- **Dependencies from a registry or git,** with `Oxeon.lock`. A package's sandbox is its own: a dependency can't widen it.

## Security

A built program is a sandbox whose limits are fixed when it's built:

- Every outside resource is a capability, listed in the program and shown by `oxeon inspect`. Nothing is reachable by default: no arguments, environment, files, network, processes, clock, terminal or threads.
- Unlimited fuel is a program-only, opt-in grant; mods never have it.
- Files are reached only through the directories the sandbox maps, and bundled files are read-only.
- Runners downloaded for cross-builds are checked against the digests `oxeon` itself carries (not a checksum file next to them in the release, which could be replaced with them); a mismatch is an error.
- Host extensions are trusted native code, reviewed as the runtime is, and a program can use only those its sandbox lists.
- The payload isn't signed: anyone can append another program to a runner, as anyone can replace any executable. `oxeon inspect` shows what a given file contains.

## Order

The reference programs, in the order they can work:

1. **Programs 1–3: tools that read and write.** WASI for arguments, stdin and files; the freeing allocator; the runner binary with ahead-of-time code; `oxeon inspect` (done).
2. **Program 9: tests and packages.** `oxeon test` and dependencies from git (done); then a registry.
3. **Program 6: long-running.** Unlimited fuel, `[run]` frame loops, `Instant`/`sleep`, `Rc`/`RefCell`, unwinding panics (done).
4. **Programs 4–5: the network and threads.** `std::net::TcpStream` going out and program 4 over `http://`, `TcpListener`, THREADS.md's `std::thread` and `std::sync`, and program 5; TLS through the host for `https://` (done).
5. **Program 7: the terminal.** Raw terminal input as a capability (done: `snake`).
6. **Cross-platform builds,** with downloaded, checked runners; bundled files.
7. **Host extensions:** the `oxeon-host` table, extensions and custom runners, and **program 10** on SQLite; then **program 8: the Bevy runner.**

Each step adds its reference programs to `examples/programs/`, built and compared with `rustc`'s in CI. ARCHITECTURE.md's first three steps (lang items, split modules, the library as source) come before step 1, because `std` is where most of this work happens.
