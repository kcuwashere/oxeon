# Introduction to Oxeon

> What Oxeon is, what it's for, and what a mod looks like: a Rust-like language for modding Bevy games, compiled to sandboxed WebAssembly.

Oxeon is a programming language for modding games made with the [Bevy](https://bevyengine.org) game engine. It has Rust's syntax and semantics, so a Bevy developer can read and write it without learning anything new. A mod is a `.ox` file. The game loads it as a Bevy asset, the Oxeon compiler turns it into WebAssembly, and it runs sandboxed: a mod that loops forever or crashes is stopped, and the game keeps running.

Mods use Bevy's own ECS. A mod's systems take `Query`, `Res`, `ResMut`, `Commands` and messages, like the game's own systems, and they see the game's components with their real fields, type-checked when the mod compiles.

```oxeon
// A mod: health regenerates over time.
fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        hp.current = (hp.current + regen.per_sec * time.delta_secs()).min(hp.max);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, regen);
}
```

`Health` and `Regen` aren't declared in the mod: they're the game's components, which the game chose to expose to mods (see [Installation and setup](/docs/latest/installation/)).

## What Oxeon is for

- **Game mods.** Players and designers add behavior to a Bevy game without recompiling it, and without the game trusting their code.
- **Scripting during development.** Systems written in Oxeon reload while the game runs, keeping the game's state.
- **Editor tools.** Mods' types are described for the host (fields, types, docs), which is the groundwork for inspectors and editor extensions.

## What's in the box

| | |
|---|---|
| The compiler | Crates on crates.io (`oxeon-syntax`, `oxeon-types`, `oxeon-mir`, `oxeon-codegen`, `oxeon-compiler`), with no Bevy dependency |
| The runtime | `oxeon-runtime`: Wasmtime natively, the browser's own engine on the web |
| The Bevy plugin | `oxeon`: `OxeonPlugin`, bindings from the game's type registry, hot reload |
| Tools | The `oxeon` CLI (`check`, `build`, `run`, `fmt`), a language server, a VS Code extension, and the [playground](/play/) |

## Status

Oxeon is in early development (version 0.0.x). A first slice of the language works today: the [Language](/docs/latest/syntax/) pages say exactly what, and planned features are marked as planned. Mods run in Bevy 0.20, natively and in the browser.

## Next steps

- [Installation and setup](/docs/latest/installation/): add Oxeon to a game, and install the tools.
- [The playground](/play/): write mods for a small game in your browser, nothing to install.
- [How Oxeon differs from Rust](/learn/#how-oxeon-differs-from-rust): what's the same, and what isn't.
