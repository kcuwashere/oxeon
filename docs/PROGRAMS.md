# Standalone programs: plan

How Oxeon packages become real programs: command-line tools and small games that ship as one file, start fast, run as long as they need, and do what a Rust program does, inside a sandbox the package states. This is a plan; the roadmap tracks it in M6, and the operating system parts in M8 ([STD.md](STD.md)).

## Where things stand

- **`oxeon build`** writes an executable: a copy of the `oxeon` binary with the compiled program, its log sites and its `[sandbox]` appended (`crates/oxeon-cli/src/standalone.rs`). It runs `main` and exits with status 101 if the program fails, as a Rust program that panics does.
- **Output streams, and programs end as Rust's do** (done): the executable prints as the program prints, and `main` returning `Err` or `std::process::exit(code)` gives the status Rust would.
- **One call to `main`.** `oxeon run --frames` / `--fps` call a function frame after frame, each with fresh fuel and heap, but an executable can't.
- **One fuel budget and one arena.** `main` gets one call's fuel (10 million by default) and a bump heap that's only freed when the call ends. A program that runs for long runs out of one or the other.
- **It's big.** The executable carries the whole `oxeon` command, compiler included (about 28 MB), and compiles the module with Wasmtime each time it starts.
- **It runs where it was built.** There's no way to build for another platform, though CI already builds the `oxeon` binary for five targets (for the VS Code extension).
- **No way in or out but logging.** No arguments, environment, standard input, exit code, clock or files. [STD.md](STD.md) plans these, through WASI and behind capabilities.
- **No bundled data.** A program can't carry its own files (levels, text, images).
- **No tests.** There's no `oxeon test`.

## Goals

1. A built program behaves like `oxeon run` of it: same output, at the same time, same exit status.
2. It's one small file that starts fast, for every platform the `oxeon` command supports, built from any of them.
3. It can run for as long as it needs, when the package says so.
4. It reaches the outside world only through what its `[sandbox]` grants, and anyone can see what that is before running it.
5. Its code stays valid Rust: exit codes, arguments, files and tests work through Rust's own APIs.

## 1. Run like a program

- **Stream output.** The executable prints each message as it's logged, through the runtime's log sink, as `oxeon run` does.
- **Exit codes.**
  - `fn main() -> Result<(), E>`: an `Err` prints `Error: {e:?}` and exits with status 1, as in Rust. It reuses the lowering systems returning `Result` already have.
  - `std::process::exit(code)` ends the program with that code, without a capability (as STD.md plans).
- **Ctrl-C.** In a frame loop (below), it stops between frames, as `oxeon run --frames` does; otherwise it ends the program as it ends any process.

## 2. Long-running programs

- **A program's fuel.** `[sandbox] fuel` is per call today. Programs get `fuel = "unlimited"`, never available to mods: the program runs until it returns or is stopped. A finite budget stays the default, so a program built from someone else's package can't spin forever unless it says so.
- **A freeing allocator.** A long `main` needs memory it can give back: a free-list allocator for programs, with `Drop` (both are in STD.md's order, step 5). Mods keep the per-call arena.
- **Frames in executables.** A package can describe a frame loop in `Oxeon.toml`, which the executable runs as `oxeon run --frames`/`--fps` does:

  ```toml
  [run]
  function = "frame"   # called once per frame, with the frame number
  fps = 60
  ```

  Once `std::thread::sleep` and `Instant` exist (STD.md), a program can write its own loop instead.

## 3. Small, fast executables

- **A runner binary.** A separate binary that only runs programs: the runtime, Wasmtime and the log printing, without the compiler, the package loader or the language server. `oxeon build` appends the program to it instead of to `oxeon`. Its size is to be measured; the compiler and its prelude are most of what's left out.
- **Compiled ahead of time.** The executable carries Wasmtime's compiled code for the module (`Engine::precompile_module`), so it starts without compiling. Wasmtime checks that precompiled code matches its version and the machine, and the executable falls back to the module if it doesn't.
- **Release settings.** The runner is built with `lto`, `codegen-units = 1`, `strip` and `panic = "abort"`.

## 4. Build for other platforms

- **`oxeon build --target <triple>`** builds for another platform: the program's module and sandbox are the same everywhere, only the runner differs.
- **Runners come from the release.** Each release publishes the runner for each target (CI already builds per target). `oxeon build --target` downloads the one for its own version, checks it against checksums published with the release (and signed), and caches it. `--runner <path>` uses a local one instead, for offline builds.
- **macOS signing.** An executable for macOS is ad-hoc signed when built on macOS, as today; built elsewhere, it's left for the user to sign, with a note saying so.

## 5. Bundled data

- **`include_str!` and `include_bytes!`**, as in Rust: a file of the package, read when the program compiles, as a `&'static str` or `&'static [u8; N]` in the module's data. A path outside the package is an error.
- **Bundled files.** `[package] include = ["assets/**"]` puts files into the executable. The program reads them through `std::fs`, as a read-only directory the sandbox gives it (a WASI preopen, STD.md), without access to the real disk.

## 6. Tests

- **`oxeon test`** runs a package's `#[test]` functions (and those in `#[cfg(test)] mod tests`), each in its own instance and sandbox. A test passes when it returns, or returns `Ok`, and fails when it panics, with the panic's message and place. `#[should_panic]` and `#[ignore]` work as in Rust.
- Output is captured as `cargo test` captures it, and shown for failed tests.
- The language server shows "Run test" above each test, as it shows "Run" above `main`.

## 7. Seeing what a program may do

- **`oxeon inspect <executable>`** prints what's in a built program without running it: its name, the Oxeon version that built it, and its sandbox (fuel, memory, capabilities, directories, variables, hosts).
- **The executable says so too.** `OXEON_INSPECT=1 ./program` prints the same and exits, for when `oxeon` isn't installed.

Someone given a built program can see what it's allowed to reach before running it.

## Security

A built program is still a sandbox: what it can reach is fixed when it's built, and it can't widen it. What this plan adds keeps that:

- Unlimited fuel is a program-only, opt-in grant; mods never have it.
- Bundled files are read-only and only what the package listed; `include_*!` can't read outside the package.
- A downloaded runner is checked against the release's checksums before it's used, and a mismatch is an error, not a warning.
- Precompiled code is only loaded from the executable's own payload, and only if Wasmtime accepts it as built by its own version for this machine.
- The payload isn't signed: anyone can append another program to a runner, as anyone can replace any executable. `oxeon inspect` shows what a given file contains.

## Order

1. Stream output; `main` returning `Result`; `std::process::exit`.
2. `oxeon inspect`, and the payload's format version (already there) checked with a clear error.
3. The runner binary, with ahead-of-time compiled code.
4. `oxeon test`.
5. `include_str!` and `include_bytes!`.
6. Unlimited fuel for programs, and `[run]` frame loops in executables.
7. Cross-platform builds with downloaded, checked runners.
8. With STD.md: arguments, environment and standard input (WASI), the freeing allocator and `Drop`, then bundled files through `std::fs`.
