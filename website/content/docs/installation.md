# Installation and setup

> Add Oxeon to a Bevy game, expose components to mods, load a mod, and install the CLI and the VS Code extension.

Oxeon has two sides: the game, a Bevy app written in Rust that adds the `oxeon` plugin, and the mods, `.ox` files the game loads. You only need Rust to build the game; writing mods needs nothing but an editor.

## Requirements

- Rust 1.100 or later, and Bevy 0.20.
- For the tools: the `oxeon` CLI (optional) and the VS Code extension (optional).

## Add Oxeon to a game

```sh
cargo add bevy@0.20
cargo add oxeon@0.0.14
```

Add the plugin, and choose what mods may see. A component, resource or message is only visible to mods if the game exposes it, and it needs `#[derive(Reflect)]` so Oxeon can generate its bindings. These are the types the examples in these docs use: two components, a resource and a message.

```rust file=crates/oxeon/examples/docs_game.rs anchor=types
```

The game's plugin adds Oxeon and exposes them:

```rust file=crates/oxeon/examples/docs_game.rs anchor=plugin
```

Then add it to the app, with Bevy's `DefaultPlugins` in a game with a window:

```rust
fn main() {
    App::new()
        .add_plugins((DefaultPlugins, ModApi))
        .add_systems(Startup, setup)
        .run();
}
```

A mod is an asset. Spawning `OxeonMod(handle)` loads it; the plugin compiles it and runs its systems:

```rust file=crates/oxeon/examples/docs_game.rs anchor=load
```

This game is a runnable example in the repository, headless, with the mods from [Practical examples](/docs/latest/practical-examples/): `cargo run -p oxeon --example docs_game`.

Exposed types' fields must be numbers, `bool`, `char`, `String`s, handles, structs and enums of those, or `Option`s and `Vec`s of any of them, like `Transform` with its `Vec3` and `Quat`. Bevy's `Time` is always available.

## Load mods from text

Errors are logged with the source line, as rustc prints them. Editors and playgrounds that hold the source themselves send it as text instead of loading a file:

```rust
fn add_mod(mut loads: MessageWriter<LoadModSource>) {
    loads.write(LoadModSource {
        name: "regen.ox".to_owned(),
        source: "pub fn plugin(app: &mut App) {}".to_owned(),
    });
}
```

`ModReport` messages say what happened to each mod: loaded (with its systems, and notes about anything the compiler skipped), failed to compile (with the errors, as lines of text and as `diagnostics` a game's own UI can show, with the `source` their spans are in), or a system that failed (why, and what the game's `ModFailurePolicy` did about it).

## Hot reload

Enable the `hot-reload` feature (`cargo add oxeon@0.0.14 --features hot-reload`): editing a `.ox` file recompiles the mod while the game runs. A version with errors leaves the previous one running.

The `compiler` feature, on by default, is what compiles mods as they load (Oxeon's compiler and Wasmtime's). `oxeon-game`, the runner games written in Oxeon are built on, turns it off: its game's module comes compiled ahead of time (`LoadGameModule::with_code`), and it loads no mods.

## Give editors the game's types

The language server reads the game's types from its Rust source: for a mod inside the game's crate (`assets/mods/` in it, say), it finds `expose_to_mods::<T>()`, `expose_message_to_mods::<M>()` and `add_mod_source(..)` and the definitions of those types, with their doc comments, and updates as the Rust code changes. A game that calls `expose_bevy_to_mods()`, or exposes one of Bevy's components itself (`Sprite`, `Text2d`, ...), gets Bevy's built-ins with their constructors and `ButtonInput`'s methods. Nothing to set up. The game's methods (`expose_method_to_mods`) aren't read from the source yet: for them, set `bindings_file` as below.

For mods outside the game's crate, set `bindings_file`: the plugin writes the game's bindings next to the mods, where the language server finds them (when both exist, the newer one is used):

```rust
App::new().add_plugins(OxeonPlugin {
    bindings_file: Some("assets/oxeon-bindings.ox".into()),
    ..default()
});
```

## Install the tools

- **VS Code:** install the Oxeon extension (`oxeon.oxeon`) from the Marketplace or Open VSX. It includes the language server: errors as you type, completion, hover, go to definition, rename, inlay hints and formatting on save.
- **CLI:** `cargo install oxeon-cli oxeon-standalone` installs `oxeon`, the compiler and package manager, and the runner its executables are built on (`oxeon build`; without it, an executable carries the whole compiler). Built with these settings, the runner (and so every executable) is 4.2 MB instead of 10.8 MB on Linux, and runs programs as fast; it takes a few seconds longer to build:

```sh
cargo install oxeon-standalone --config 'profile.release.opt-level="s"' \
    --config 'profile.release.lto="fat"' --config 'profile.release.codegen-units=1' \
    --config 'profile.release.strip="symbols"'
```

Then:

```sh
oxeon check mods/regen.ox   # report errors
oxeon fmt mods/*.ox         # format in place
oxeon build mods/regen.ox   # write regen.wasm
oxeon run math.ox fib 10    # call a function in the sandbox
oxeon new asteroids         # a package: Oxeon.toml and src/main.ox
```

In a package, `oxeon check`, `build`, `run` and `fmt` need no file: see [Packages and workspaces](/docs/latest/packages/).

Shell completion: `source <(oxeon completions bash)` (or `zsh`, `fish`, `powershell`).

## Try it without installing

The [playground](/play/) runs the compiler, the language server and a small game in your browser.
