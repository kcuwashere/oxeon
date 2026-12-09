# The Oxeon playground

The game behind [oxeon.dev/play](https://oxeon.dev/play/): a 2D sandbox that mods fill in. See [docs/PLAYGROUND.md](../docs/PLAYGROUND.md) for the plan.

This is its own Cargo workspace, so the main one's builds and CI don't build Bevy's renderer.

| Path | What it is |
|---|---|
| `game/` | The game (`oxeon-playground`): `ModApi`, what mods see, and the drawing, input and score display around it. On the web, `game/src/web.rs` is the page's interface |
| `templates/` | The template mods. `cargo test` runs each one headless against the game's mod API |
| `runner/` | The book's examples in the browser: the compiler and the browser runtime (`crates/oxeon-runner`) as a WebAssembly module, run in a Web Worker (`web/src/runner-worker.js`). `website/book-run.js` adds the Run buttons, and finds the worker through `/play/runner.json` |

## What mods see

| Name | Kind | What it is |
|---|---|---|
| `Transform` | component | Bevy's, with its methods (`from_xyz`, `rotate_z`, `up`, ...) |
| `Shape { kind, size, r, g, b }` | component | What the game draws at the entity's `Transform`. `kind`: 0 circle, 1 square, 2 triangle |
| `Keys` | resource | Arrow keys or WASD (`left`, `right`, `up`, `down`), `space`, and the mouse (`mouse_x`, `mouse_y`, `mouse_down`) |
| `Arena { width, height }` | resource | The visible area, centered on (0, 0) |
| `Hud { score, lives }` | resource | Shown at the top left when not 0 |
| `Random { seed }` | resource | A new random number each frame |
| `Skin { tint }` | component | A handle to a `Tint`, an asset of the game's (a color in `red.tint` and its kin, in memory): mods load one with `Res<AssetServer>`, and the game paints the entity's `Draw` with it (`wardrobe.ox`) |
| `Hills` | resource | The land `hills.ox` reads: mods can't see inside it, but call its method `height(x, y)` (lent with `expose_method_to_mods`) |

Bevy's `Vec2`, `Vec3` and `Quat`, `Time`, `Commands` and mod-defined components work as in any game.

## Build and run

```sh
cargo run -p oxeon-playground            # on the desktop, with the templates as mods
cargo test -p oxeon-playground           # the templates, headless

# For the web (the version of wasm-bindgen must match Cargo.lock's):
cargo build --target wasm32-unknown-unknown --profile web -p oxeon-playground --lib
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section \
  --out-dir dist target/wasm32-unknown-unknown/web/oxeon_playground.wasm
wasm-opt -Oz --all-features dist/oxeon_playground_bg.wasm -o dist/oxeon_playground_bg.wasm
```

The optimized module is about 21 MB, or 4.8 MB with brotli (7.6 MB with gzip).

## Using it from a page

```js
import init, { start, load_mod, unload_mod, set_listener } from "./oxeon_playground.js";
await init();
set_listener((json) => console.log(JSON.parse(json)));
start("#game");                      // a <canvas id="game">
load_mod("ship.ox", source);         // add, or replace, a mod by name
```

The listener gets `{"type": "bindings", "text"}` once (for the editor's language server), then one event per mod: `loaded` (with its `systems`), `compile_failed` (with `errors` and `kept_previous`) or `disabled` (with the `system` and the `error`).
