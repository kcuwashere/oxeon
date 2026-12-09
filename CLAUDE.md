# Working on Oxeon

Rules for changes to this repository, for people and coding agents alike.

## Where things are

The pipeline is `syntax → types (resolve, check) → mir (build, borrowck, drops) → codegen → runtime`, one crate per stage under `crates/`:

- `oxeon-syntax`: lexer, `parser/` (items, expressions, patterns, types), `desugar.rs`, and the formatter in `fmt/`.
- `oxeon-types`: name resolution (`resolve.rs`, including lang items, intrinsics and WASI imports), type checking (`check/`, one file per concern: `call`, `coerce`, `traits`, `pat`, `fmt`, `lazy`, ...).
- `oxeon-types/library/`: the standard library as Oxeon source (`core`, `alloc`, `std`, `bevy`). `*.gen.ox` files come from `src/prelude/generate.rs`; rewrite them with `scripts/gen-library.sh`. WASI imports are declared in `core/types.ox` (`__wasi_*`) and used by `std/std.ox`.
- `oxeon-mir`: lowering in `build/` (one file per construct), `borrowck.rs`, `drops.rs`.
- `oxeon-codegen`: WebAssembly from MIR (`lib.rs`, `emit.rs`, `layout.rs`).
- `oxeon-runtime`: Wasmtime (`native.rs`, with WASI) and the browser's engine (`web.rs`); fuel and memory limits in `lib.rs`.
- `oxeon-compiler`: the driver tying the stages together. Its `tests/` has one file per feature area; most language and `std` tests belong there.
- `oxeon-cli`: the `oxeon` command (`main.rs`), packages (`project.rs`), executables (`standalone.rs`: finding the runner, compiling ahead of time), `oxeon test` (`test.rs`; `#[cfg(test)]` and collecting tests are `oxeon-compiler`'s `testing.rs`). `tests/programs.rs` compares `examples/programs/` with `rustc`'s builds.
- `oxeon-host`: the host interface as one table (every import's module, name, signature, and what allows it), read by codegen, the sandbox check and both runtimes. A new host function goes here first.
- `oxeon-standalone`: the runner executables are built on, without the compiler (`scripts/check-standalone.sh` keeps it so), and the payload format and run path `oxeon` shares.
- `oxeon`: the Bevy plugin (mods as systems). `oxeon-lsp`: the language server. `oxeon-package`: `Oxeon.toml`. `oxeon-shim`: mods compiled as plain Bevy plugins.

Plans live in `docs/`: `PROGRAMS.md` (standalone programs, the current priority), `STD.md`, `THREADS.md`, `MEMORY.md`, `ARCHITECTURE.md`. `docs/ROADMAP.md` is long; for the open items only, read `grep -nE '^## |^> |- \[ \]' docs/ROADMAP.md`.

## Keep the roadmap current

`docs/ROADMAP.md` is the source of the roadmap on oxeon.dev's home page. In the pull request that does the work:

- Check off the items it finishes (`- [x]`), and reword an item it finishes only in part so the open rest stays listed.
- Add an item for planned work that isn't listed, in the milestone it belongs to.
- Keep each milestone's open items in the order they're planned: the home page shows the first one as "next".
- Keep the one-line `>` summary under each milestone heading; the site build fails without it.

## The website

Pages under `website/` are generated from `website/content/` (the home page is `website/content/index.html`), `docs/ROADMAP.md` (the home page's roadmap) and the examples, by `python3 scripts/build-website.py`. They aren't in git: CI and `deploy/deploy-website.sh` build them. Only each released version's docs (`website/docs/<version>/`) are committed, written by the release's pull request. Don't edit generated pages by hand.

## Keep the examples honest

`website/content/examples.toml` says what each example shows and what works. When a feature lands, update the examples that use it, and their `works` text, in the same pull request. `oxeon check <file>` prints a note for every function that doesn't compile yet. Tests enforce it:

- `crates/oxeon-cli/tests/website_examples.rs`: an example marked `works` compiles with nothing left out, and one marked `partial` names (in backticks) each function that doesn't compile yet.
- `crates/oxeon-compiler/tests/std_survey.tsv` lists everyday uses of Rust's `std` and whether each works (`ok` or `missing`). `tests/std_coverage.rs` fails when one marked `missing` starts working: mark it `ok` (the website's standard library page shows the table).
- Every mod shown runs in a game: a mod in `crates/oxeon/examples/assets/mods/<name>.ox` needs `crates/oxeon/examples/<name>.rs`, the Bevy app that loads it (shown in the mod's Rust tab), and `crates/oxeon/tests/examples.rs` runs each one. A mod elsewhere names its game with `game = ".."` in `examples.toml`.

## Before a pull request

- `scripts/check.sh` (formatting, clippy for native and wasm32, the tests, the website); `scripts/check.sh fast` while working. It prints only what fails, and each step's time. For tests alone, `scripts/test.py` takes `cargo test`'s options (`scripts/test.py -p oxeon-compiler`, `-- <filter>`) and runs the test binaries several at once (CI does too); `cargo test` runs them one after another.
- Bring a branch up to date with `scripts/update-branch.sh [branch] [--push]`.
- Debugging: `OXEON_DEBUG_SKIPS=1` (why a function wasn't compiled, the library's included), `oxeon mir <file>`, `oxeon build <file> --wat`.
- Commit `Cargo.lock` (and `playground/Cargo.lock`) when dependencies change.
- Update the docs and the book for user-visible changes, and add a changelog entry as a file of its own in `website/content/docs/changes/` (`<topic>.md`, one or more `- ` lines): the build puts them under "Unreleased" in the order they were committed, so pull requests don't conflict over the changelog.

## Working as an agent

- `.claude/queue.md` (not in git) is the queue of branches and next steps; a new session is shown it. Keep it current, one line per branch.
- Scripts: `scripts/wt.sh <branch>` (a worktree in `~/oxeon-wt/`, its own `target/wt/<branch>`; never copy a build directory), `scripts/probe.sh` (a program through `rustc` and `oxeon`), `scripts/pr.sh` (squash, push, open), `scripts/merge.sh <pr>` (merges now or by auto-merge, then `scripts/tidy.sh` cleans up), `scripts/update-branch.sh` (never `git rebase`).
- Skills: `feature-pr` before a pull request, `probe-gap` to find and fix what doesn't work like Rust, `merge-queue` for several open pull requests.
- Hooks: `cargo fmt` runs after each edit of a crate's `.rs` file; a `gh pr merge` with a pending check, `git worktree prune` and a force push to main are refused.
- Builds: `RUSTC_WRAPPER=sccache CARGO_TARGET_DIR=<repo>/target/wt/<branch> CARGO_BUILD_JOBS=7`, under `taskset -c 2,3,5-23` (cores 0, 1 and 4 of this machine are faulty: a random SIGSEGV or ICE is the hardware, run it again). One `check.sh` or `cargo test` per build directory at a time.
- While working, the tests of what changed (`scripts/test.py -p <crate>`, `-- <filter>`) and `scripts/check.sh fast`; the full `scripts/check.sh` once before the pull request; CI for the rest (macOS, ...). Push work in progress often. Pull request drafts (message, body) go in `~/oxeon-wt/drafts/`.
- Agents: Opus with high effort for compiler and runtime work; Sonnet for docs, examples and research.
- At most three branches in progress at once; a branch whose pull request is green and on auto-merge doesn't count. Find code with `grep -n` and read about 40 lines around it. Wait for CI and long runs in the background: `scripts/wait-pr.sh <pr>` returns when a pull request's checks finish (with the failed ones' logs), so run it with run_in_background instead of polling. Nothing goes in a changelog, doc or pull request description without a test or a run that shows it.
