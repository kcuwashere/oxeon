# The editor (`editor/`): a map

Facts only; a PR that changes this area keeps this file current. The design is `docs/EDITOR.md`, the API `docs/editor/API.md`.

- A workspace of its own (own `Cargo.lock`, CI's `editor.yml`); `scripts/check.sh` builds it in `$CARGO_TARGET_DIR/editor` when the branch changes `editor/`, dodge, `oxeon-game`, `oxeon-package` or `crates/oxeon`.
- `core` (`oxeon-editor`, no Bevy, no Wasmtime): `lib.rs` the `Editor` (sessions, calls, the edit log, `call_as`), `api.rs` the messages, `line.rs` the command line, `brp.rs` the game connection, `scene.rs` scene files, `grants.rs` `Plugin` and `not_granted`, `install.rs` `Plugins.lock` (`inspect`, `install`, `load`: every check of a plugin, at install and load).
- `app` (`oxeon-editor-app`, the `oxeon-editor` executable): the Bevy app, `oxeon_editor_app::app(editor)`; `OxeonPlugin` with the editor's limits (`oxeon_plugin()`); at `Startup`, `load_plugins` checks each `Plugins.lock` entry with `Editor::plugin_package`, builds the package (`compile`: `oxeon_package::Project` + `oxeon_compiler::compile_program_with`, `Target::Mod`, against `OxeonBindings.prelude`, then `metadata::embed`) and adds it as an `OxeonSource` with `module` and `name`, which `OxeonPlugin` loads as a module compiled ahead of time. Refusals: `PluginRefused`; compile errors: `ModReport::CompileFailed`. `main.rs`: stdin lines on a thread, run by a system each frame; exits when stdin ends.
- `companion`: the game-side plugin (BRP server with checks, `access.rs` limits). `protocol`: shared types (read-only methods). `dodge`: the reference game with the companion.
- Tests: `core/tests/{attach,install,scene}.rs`, `app/tests/{plugins,cli}.rs` (headless; a plugin is a folder written under `CARGO_TARGET_TMPDIR`, installed with `:install`).
- Building `oxeon-runtime` here (compiler without `wasi`) warns of dead code in `native.rs` used only by threads: harmless.
