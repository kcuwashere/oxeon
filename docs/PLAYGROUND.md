# Playground plan

A page on oxeon.dev (`/play/`): a game built for modding, running in the browser, with a mod editor next to it. You write mods, they compile and hot-reload into the running game as you type, and you play the result. Everything runs in the browser: there's no server and no build step for visitors.

Status: the MVP is built (2026-11-29): `playground/` and `scripts/build-playground.sh`. Since then: share links (`#mod=name:deflated text`), downloading a mod, removing and renaming any mod (with undo), an Add menu for examples, pause and restart, a resizable split, links from compile errors to their lines, a breakout example, templates for the game's methods on its resources (`hills.ox`) and integer overflow checks (`overflow.ox`), asset handles (`wardrobe.ox`: the game's `Tint` assets live in memory, so there is no asset folder to serve), and a Format button with format on save (Ctrl+S). The game is general now: mods draw shapes (`Draw`), numbers (`Number`) and outlines for a frame (`Line`, `Circle`, `Rect`), read every key and mouse button (`Keyboard`, `Mouse`, held or just pressed), move the camera (`View`), color the `Background` and play `Sound`s (synthesized in the browser); the game's Oxeon code for them is `playground/game/src/api.ox`. In 3D, mods draw lit solids (`Draw3d`: boxes, spheres, cylinders) seen through a camera they place (`View3d`), with numbers and 2D shapes drawn over them; the game builds with Bevy's PBR renderer and lights only, not the whole 3D feature set (24.9 MB of WebAssembly, 8.9 MB compressed, against 21.3 MB without 3D). The first API (`Shape`, `Keys`, `Hud`) still works. Not yet: caching the compiled prelude, and mods that spawn sprites.

## Why a game and a mod editor

The alternative was letting visitors write the Rust side of the game too. Compiling a Bevy app in the browser isn't possible yet. rustc does run in browsers ([rust-playground-inbrowser](https://github.com/ryancbuckley/rust-playground-inbrowser) compiles small programs in under a second with Cranelift and the Wild linker), but no such toolchain targets `wasm32-unknown-unknown` with Bevy's few hundred dependencies. The other option was a build service: a dedicated machine with sandboxed builds and an ongoing cost.

A prebuilt game that gives mods broad access avoids both:

- **No compiler for Rust.** Mods compile in the page in milliseconds: `oxeon-compiler` and `oxeon-lsp` already build for wasm32.
- **Small and fast.** The download is one Bevy build plus the compiler, so it could work on phones.
- **Safe to share.** A shared link only carries mods, and mods run in Oxeon's sandbox, with fuel, a memory limit and no access to the page.
- **It's still Bevy code.** Mods are systems over `Query`, `Commands` and `Res` in a Rust subset. A mod that imports what it uses (`use bevy::prelude::*;`, `use crate::Health;`) is also a Rust module of the game, so code written in the playground can move into a real game.

The game-author side (`expose_to_mods`, choosing what mods may touch) is shown read-only: the game's Rust source and its generated bindings, and a download that runs with `cargo run`. Compiling the Rust side in the browser can come later without undoing anything here.

## Architecture

```text
oxeon.dev/play/ (static files)
┌───────────────────────────────────────────────┐
│ Editor (Monaco) ◀── LSP ──▶ oxeon-lsp (worker) │
│   mods/*.ox, read-only game source, bindings   │
├───────────────────────────────────────────────┤
│ Game: Bevy, wasm32-unknown-unknown             │
│   OxeonPlugin, web runtime backend             │
│   mods compiled in-process, run in the         │
│   browser's WebAssembly engine                 │
└───────────────────────────────────────────────┘
```

- **Mods into the game.** The page sends mod sources to the game through an in-memory asset source. The plugin already compiles `.ox` assets and hot-reloads them on change. Compile errors also show in the editor, through the language server. Game logs go to a console panel.
- **Runtime in the browser.** Wasmtime doesn't run inside a browser: `oxeon-runtime` fails to build for wasm32, and embedding its Pulley interpreter isn't supported. A second backend uses the browser's own engine through `js-sys::WebAssembly`, behind the same `Runtime`, `LoadedModule` and `ModInstance` API. It keeps the sandbox's guarantees:
  - **Fuel:** a *metered* code generation mode decrements a global at function entries and loop headers. A mod in an infinite loop traps instead of freezing the tab.
  - **Memory:** the module's memory gets a declared maximum, 64 MiB by default.
  - **Traps:** a trap disables the mod, as it does natively.
  - **Host functions:** they're passed as the import object.
- **Language server in a worker.** It needs a transport-free core (`handle(message) -> Vec<message>`) that both the stdio binary and the worker use. Every current feature carries over: diagnostics with the borrow checker, completion, hover, rename, inlay hints and semantic tokens. The game sends its generated bindings to the page at startup, so the editor knows the game's types.
- **Page.**
  - **Editor and views:** Monaco with the VS Code extension's grammar; mod files in tabs; the game view with restart; a console; and a panel listing each mod (loaded, failed, disabled) and its systems.
  - **Projects:** kept in IndexedDB, shared as links with the files compressed into the URL fragment, downloadable as a zip, and started from template mods.
- **Hosting.** `/play/` is generated into `website/play/` like `/learn/`, with its own esbuild build. Large files (the game's wasm, Monaco) are built by CI with content-hashed names and aren't committed. nginx serves `application/wasm` and precompressed files. Ports stay as they are.

## What "full access" needs

The game exposes everything a mod needs to make a game. Most of the work is in the bridge. None of it is playground-only: games that use Oxeon need the same.

- **Struct fields:** `Transform`, `Vec2`, `Vec3`, `Quat`. Done: nested host layouts and declarations.
- **Math:**
  - constructors and methods for the math types (`Vec3::new`, `length`, `normalize`, `dot`, `Quat::from_rotation_z`) (done);
  - operators (`a + b` on vectors) through `std::ops` traits (done: the language side; the math types still need their impls);
  - `sin`, `cos`, `atan2`, `sqrt` and friends, as software implementations, since WebAssembly has no instructions for them (done).
- **Drawing without asset handles:** the game defines simple components (`Shape { kind, size, color }`, `Label`) and turns them into sprites, meshes and text itself.
- **Input:** keys and the mouse, exposed like `Time` (`keys.pressed(Key::Space)`, `mouse.position()`).
- **Mod-defined resources**, for score and game state (done); random numbers (done: `rand::random`); and `info!` logging (done, shown in the console panel).

## Phases

| Phase | What ships | Main work |
|---|---|---|
| **0. Groundwork** | The bridge covers what the game needs, and the crates build and are tested for the web. | Struct fields (done); the web runtime backend with metered fuel and a memory maximum, and `oxeon` building for wasm32 (done); mods from source text and reports on them (done); the language server's transport-free core and `oxeon/setBindings` (done); math; shapes, labels and input in the game's vocabulary; mod resources; bindings and logs sent to the page; headless-browser tests in CI. |
| **1. Playground** | `/play/` with the game, the editor, templates, sharing and download. | The 2D sandbox game; the front end; template mods (an asteroid field, a particle toy, a snake-like game); deploy changes. |
| **Later** | Editing the game's Rust side. | An in-browser Rust toolchain once one can build Bevy, or a build service if that's worth its cost. |

## Open choices

- **Editor:** Monaco (recommended: VS Code-like, about 4 MB, only loaded on `/play/`) or CodeMirror 6 (about 0.5 MB).
- **The game:** an empty 2D sandbox that mods fill in, or a small game with hooks for mods.
- **Rendering:** WebGL2 by default (Bevy's web default), with WebGPU where available.
- **Sharing:** links only at first. Saved projects would need storage and moderation.
