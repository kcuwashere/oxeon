# Working on Oxeon

Rules for changes to this repository, for people and coding agents alike.

## Principles

- Follow Rust: syntax, `std`, error messages, exit statuses. When in doubt, do what `rustc` does.
- Mods stay sandboxed: no processes, files, sockets, threads or native code of their own. A new host function goes into `oxeon-host` first.
- State each design choice and its reason in the pull request.
- A change that adds host functions or native code gets a security review (the `security-review` skill).
- Wasmtime stays pinned (`=51.0.0` in `Cargo.toml`), with `wasmtime` and `wasmtime-wasi` moving together.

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
- `oxeon-game`: the runner games written in Oxeon (`[game]` packages) run on, Bevy 2D with the plugin; outside the workspace with its own lock file (`scripts/check.sh` and CI's `game` job build it). `oxeon run` hands it the game (`oxeon-cli`'s `game.rs`); `OXEON_GAME_HEADLESS=<frames>` runs it without a window.
- `editor/`: the editor (`docs/EDITOR.md`, API spec in `docs/editor/`), a workspace of its own with its own lock file and CI job: `core` (sessions, command line, BRP client, plugins' install and checks; no Bevy), `app` (the Bevy app running plugins as mods, the `oxeon-editor` executable), `protocol`, `companion` (the game-side plugin). `scripts/check.sh` checks it when the branch changes it.
- `oxeon`: the Bevy plugin (mods as systems). `oxeon-lsp`: the language server. `oxeon-package`: `Oxeon.toml`. `oxeon-shim`: mods compiled as plain Bevy plugins.

A `NOTES.md` beside the code (`git ls-files '*NOTES.md'`) maps an area: what lives where, entry points, change recipes. A pull request that changes an area keeps its `NOTES.md` current.

Plans live in `docs/`: `PROGRAMS.md` (standalone programs, maintained; its section 8, Bevy games, is the current priority, with the editor), `EDITOR.md` (the editor, a design), `STD.md`, `THREADS.md`, `MEMORY.md`, `ARCHITECTURE.md`. `docs/ROADMAP.md` is long; for the open items only, read `grep -nE '^## |^> |- \[ \]' docs/ROADMAP.md`.

## Keep the roadmap current

`docs/ROADMAP.md` is the source of the roadmap on oxeon.dev's home page. In the pull request that does the work:

- Check off the items it finishes (`- [x]`), and reword an item it finishes only in part so the open rest stays listed.
- Add an item for planned work that isn't listed, in the milestone it belongs to.
- Keep each milestone's open items in the order they're planned: the home page shows the first one as "next".
- Keep the one-line `>` summary under each milestone heading; the site build fails without it.

## The website

Pages under `website/` are generated from `website/content/` (the home page is `website/content/index.html`), `docs/ROADMAP.md` (the home page's roadmap) and the examples, by `python3 scripts/build-website.py`. They aren't in git: CI and `deploy/deploy-website.sh` build them. Only each released version's docs (`website/docs/<version>/`) are committed, written by the release's pull request. Don't edit generated pages by hand.

## Keep the examples honest

`website/content/examples/<name>.toml` (one file per example) says what it shows and what works. When a feature lands, update the examples that use it, and their `works` text, in the same pull request. `oxeon check <file>` prints a note for every function that doesn't compile yet. Tests enforce it:

- `crates/oxeon-cli/tests/website_examples.rs`: an example marked `works` compiles with nothing left out, and one marked `partial` names (in backticks) each function that doesn't compile yet.
- `crates/oxeon-compiler/tests/std_survey.tsv` lists everyday uses of Rust's `std` and whether each works (`ok` or `missing`). `tests/std_coverage.rs` fails when one marked `missing` starts working: mark it `ok` (the website's standard library page shows the table).
- Every mod shown runs in a game: a mod in `crates/oxeon/examples/assets/mods/<name>.ox` needs `crates/oxeon/examples/<name>.rs`, the Bevy app that loads it (shown in the mod's Rust tab), and `crates/oxeon/tests/examples.rs` runs each one. A mod elsewhere names its game with `game = ".."` in its example file.

## Before a pull request

- `scripts/check.sh` (formatting, clippy for native and wasm32, the tests, the website); `scripts/check.sh fast` while working, or `scripts/check.sh changed` (the same with only the tests of the packages the branch changed and of those depending on them). It prints only what fails, and each step's time. For tests alone, `scripts/test.py` takes `cargo test`'s options (`scripts/test.py -p oxeon-compiler`, `-- <filter>`) and runs the test binaries several at once (CI does too); `cargo test` runs them one after another.
- Bring a branch up to date with `scripts/update-branch.sh [branch] [--push]`.
- Debugging: `OXEON_DEBUG_SKIPS=1` (why a function wasn't compiled, the library's included), `oxeon mir <file>`, `oxeon build <file> --wat`.
- Commit `Cargo.lock` (and `playground/Cargo.lock`) when dependencies change.
- Update the docs and the book for user-visible changes, and add a changelog entry as a file of its own in `website/content/docs/changes/` (`<topic>.md`, one or more `- ` lines): the build puts them under "Unreleased" in the order they were committed, so pull requests don't conflict over the changelog.

## Working as an agent

- `.claude/queue.md` (not in git) is the queue of branches and next steps; a new session is shown it. Keep it current, one line per branch.
- `scripts/wt.sh <branch>` makes a worktree in `~/oxeon-wt/` with its own `target/wt/<branch>`. Never copy a build directory: test binaries keep the path of the worktree they were built in. A track keeps one worktree and build dir: `scripts/wt.sh --track <letter> <branch>` marks it, and `scripts/tidy.sh` then only deletes the merged branch.
- `scripts/probe.sh` runs a program through `rustc` and `oxeon`. `scripts/pr.sh` squashes, pushes and opens the pull request. `scripts/merge.sh <pr>` merges now or by auto-merge, then `scripts/tidy.sh` cleans up.
- Bring a branch up to date with `scripts/update-branch.sh`, never `git rebase`.
- Skills: `feature-pr` before a pull request, `probe-gap` to find and fix what doesn't work like Rust, `merge-queue` for several open pull requests, `security-review` for the changes the Principles name.
- Hooks: `cargo fmt` runs after each edit of a crate's `.rs` file. A force push to main and `git worktree prune` are refused. A merge is refused unless every check passed, non-required ones included. A cancelled check counts as not passed: re-run it, don't work around the hook. A shell command that mentions the merge subcommand without a pull request number is refused too.
- At most three branches in progress at once; a branch whose pull request is green and on auto-merge doesn't count.
- One `scripts/check.sh` or `cargo test` per build directory at a time: overlapping runs share `CARGO_TARGET_TMPDIR` and give false failures.
- `scripts/merge-chain.sh PR[:worktree]...` merges pull requests in order (updates the worktree's branch first, waits for CI, merges only when every check passed, stops at the first conflict, red check or failed merge); run it in the background.
- Wait for CI and long runs in the background: `scripts/wait-pr.sh <pr>` returns when a pull request's checks finish (with the failed ones' logs), so run it with run_in_background instead of polling.
- Nothing goes in a changelog, doc or pull request description without a test or a run that shows it.

## Merging

- Two pull requests that pass alone can break main together (one adds a required field to `Case` in `programs.rs`, another adds cases without it). Before merging, update a branch whose test files or shared types changed on main since its CI ran, and let CI run again.
- Pull requests that touch shared hand-written files (the roadmap, `programs.rs`) merge in a fixed order. Update the next one right after each merge.

## Saving tokens

- Find code with `grep -n` and read about 40 lines around it.
- While working, run targeted tests (`scripts/test.py -p <crate>`, `-- <filter>`) and `scripts/check.sh fast`. Run the full `scripts/check.sh` once before the pull request; CI does the rest.
- Wait in the background (`scripts/wait-pr.sh`) instead of polling.
- Read the area's `NOTES.md` first where there is one (`crates/oxeon-types/src/check/`, `crates/oxeon/src/`), and add a line to it when a pull request learns something a later agent would need.
- Use `scripts/gh-q` instead of `gh` for pull request commands: it drops gh's long "hint: ... gh event listen" block from stderr.
- Keep reports short.

Machine-specific rules (cores, build limits, approvals) go in `CLAUDE.local.md`, which isn't in git.
