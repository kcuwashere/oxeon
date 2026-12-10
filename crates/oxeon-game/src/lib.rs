//! `oxeon-game`: the runner games written in Oxeon run on (docs/PROGRAMS.md,
//! section 8). It's Bevy's 2D engine (a window, the renderer, sprites, text
//! and input) with the mods' plugin, `OxeonPlugin`, which runs the game's
//! module as it runs a mod: its systems on Bevy's schedules, its values
//! crossing as a mod's do, Bevy's built-ins exposed
//! (`expose_bevy_to_mods`). Unlike a mod, the game's module reaches the
//! operating system as its `[sandbox]` grants, as a program does.
//!
//! `oxeon run` compiles the game and hands it over in a file
//! ([`GameRun`]), which it writes again when the game's source changes:
//! the runner watches it and reloads the game in its window. `oxeon build`
//! puts the game at the end of a copy of the runner, as it puts a program
//! on `oxeon-standalone`: the game's module, its native code and its
//! assets, which the runner finds in its own file and runs.
//!
//! Either way the game's module comes compiled ahead of time, to native
//! code: the runner has no compiler (Wasmtime's Cranelift, and Oxeon's),
//! which a game that loads mods of its own would need (the `compiler`
//! feature).
//!
//! With `OXEON_GAME_HEADLESS=<frames>`, it runs without a window or a
//! graphics card, for that many frames at 60 a second, each one 1/60 s of
//! the game's time, then stops: for tests, and CI. [`harness`] says how,
//! with keys from a script and snapshots of the world; a game's Rust
//! build runs on it too (this crate without its default features: Bevy
//! alone), so the two builds can be compared.

pub mod harness;

#[cfg(feature = "runner")]
mod runner;
pub use harness::Mode;
#[cfg(feature = "runner")]
pub use runner::*;
