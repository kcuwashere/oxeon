# The `oxeon` command (`oxeon-cli/src`): a map

Facts only; a PR that changes this area keeps this file current. Line numbers are approximate.

## Files
- `main.rs`: the clap `Command` enum (~l.73: `New`, `Init`, `Lex`, `Parse`, `Check`, `Mir`, `Build`, `Run`, `Update`, `Extensions` (`approve`), `Inspect`, `Explain`, `Test`, `Fmt`, `Completions`) and `oxeon()` (~l.306) dispatching them; `run` (~l.740) for a file; diagnostics printing (`print_diagnostics`, `report`); sandbox flags to grants (`sandbox_config`, `sandbox_from`, `program_grants`, ~l.1315-1470); shell completion.
- `project.rs`: commands on packages and workspaces (`Oxeon.toml`): `new`, `init`, and `check`/`build`/`run`/`fmt` without a file. `oxeon-package` parses the manifest.
- `standalone.rs`: `oxeon build` executables: find the runner (`oxeon-standalone`, else a copy of `oxeon`), compile ahead of time, append the payload (format in `oxeon-standalone`). `runners.rs`: runners for `--target` (download, cache in `$OXEON_HOME`, digests in `runners.toml`). `ext_runner.rs`: runners with host extensions, built with Cargo, only once approved: `project.rs` `check_approved` before `ext_runner::build`, `oxeon extensions approve` (`approve_extensions`); approvals (a `path` extension pinned by `extension::content_hash` of its files) in `$OXEON_HOME/approved-extensions.toml` (`oxeon_package::Approvals`), never in the project; runner crates and their Cargo target in `$OXEON_HOME/runners/ext/`; `trusted_home` refuses an `OXEON_HOME` inside the project.
- `test.rs`: `oxeon test`; collecting tests and `#[cfg(test)]` are `oxeon-compiler`'s `testing.rs`.
- `game.rs`: `oxeon run` for a package with `[game]`: compiles, writes `target/game/<name>.run`, starts `oxeon-game`, recompiles on source change.
- Tests: `crates/oxeon-cli/tests/` (one file per area; `programs.rs` compares `examples/programs/` with `rustc`; `website_examples.rs`).

## Recipes
- Add a flag: the clap struct in `main.rs`, then thread it to `oxeon_compiler::Options` (`options`, `program_options`, ~l.44/60) or the sandbox config.
- Add a subcommand: a variant in `Command`, an arm in `oxeon()`, completions pick it up from clap; add a test in `crates/oxeon-cli/tests/` and the CLI docs under `website/content/docs/`.
- Add a capability: its name in `all_capability_names`/`is_program_grant`, a flag, and the host table in `oxeon-host` first.

## Traps
- Never trust a project's own files (`Oxeon.toml`, `Oxeon.lock`) to approve what runs natively: the package writes them. Tests that build extension runners set `OXEON_HOME` and run `oxeon extensions approve` first.
- Exit statuses follow rustc/Rust: a panic is 101; other failures 1.
- `oxeon-standalone` must stay free of the compiler (`scripts/check-standalone.sh`).
