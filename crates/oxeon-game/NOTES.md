# `oxeon-game`: a map

Facts only; a PR that changes this area keeps this file current. Line numbers are approximate.

- Outside the workspace (own `Cargo.lock`, `[workspace]` in its `Cargo.toml`): Bevy's window and renderer are most of its build. CI's `game` job builds and tests it. Build it with its own manifest: `cargo test --manifest-path crates/oxeon-game/Cargo.toml` (heavy; one build directory at a time).
- Its version is Oxeon's: `oxeon` runs only the `oxeon-game` of its own version (bump together).
- `src/main.rs`: calls `lib.rs`'s `main`. `src/lib.rs`: `Mode::from_env` (~l.49), `main` (~l.64), `app(run, mode, file)` (~l.112) building the Bevy `App` with `OxeonPlugin` (feature `os`: the game's module gets its `[sandbox]` grants, a mod never does) and `expose_bevy_to_mods`; `load_game` (sends `LoadGameModule`), `watch_game` (polls the `GameRun` file's stamp, reloads by restarting the game's module), `report_game` (shows compile errors, leaves the running game alone).
- The handoff: `oxeon run` (`crates/oxeon-cli/src/game.rs`) compiles and writes the `GameRun` file; the runner never compiles (no compiler dependency). The shared names of the game's dependencies come with it (`GameRun.shared`, `GameInfo.shared` for a built game) and go to `LoadGameModule::sharing`: the plugin never takes them from the module (test `a_game_shares_only_the_names_oxeon_hands_over`).
- Its Bevy has `2d_bevy_render` and `ui_bevy_render`: the runner's bindings must equal `builtins.gen.ox` (which games are compiled with), so a Bevy type `expose_bevy_to_mods` gives needs its feature here.
- Tests: `tests/games.rs` (headless).
- Change recipes: expose another Bevy type to games: the Bevy built-ins table in `crates/oxeon` (`expose_bevy_to_mods`) and `builtins.gen.ox`, not here. A new `[game]` key: `oxeon-package`, `crates/oxeon-cli/src/game.rs`, then `lib.rs` if the runner reads it.
