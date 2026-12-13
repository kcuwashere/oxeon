# Mods

> What a mod is, how a game loads one, and a first mod that changes a game's units.

Everything so far has been about programs that run on their own. Oxeon was made for something else as well: **mods** for games built with [Bevy](https://bevyengine.org/). A mod is an Oxeon file that a game loads while it runs. It adds behavior to the game: new rules, new enemies, a different score.

If you know Bevy, a mod will look familiar. It's written the way a Bevy plugin is, with systems, queries, resources and commands, and it uses the game's own components by name.

## The two sides

There are two kinds of code here, written by different people.

- **The game** is a Bevy app written in Rust. Its developers add the `oxeon` plugin and choose what mods may see.
- **The mods** are `.ox` files. Their authors need only an editor: no Rust and no build step. The game compiles each mod itself, in the sandbox from [The sandbox](/book/the-sandbox/).

This part of the book is mostly about the second side. The game's side is short. Here are the types used in this book's examples: two components, a resource and a message, as the docs' example game declares them.

```rust file=crates/oxeon/examples/docs_game.rs anchor=types
```

The game adds Oxeon, and **exposes** each type it wants mods to use:

```rust file=crates/oxeon/examples/docs_game.rs anchor=plugin
```

A mod can't see anything the game doesn't expose. `Transform` and `Time` are always there.

A game can also give mods Bevy's own 2D types at once, with `app.expose_bevy_to_mods()`: sprites, the 2D camera, text, colors, and the keyboard and mouse, with Bevy's names and constructors, so a mod spawns `Sprite::from_color(Color::srgb(0.2, 0.6, 1.0), Vec2::new(40.0, 20.0))` as a Bevy system would. With Bevy's UI plugin it gives Bevy UI too: a mod builds a panel of `Node`s and `Text` under one another (`children!`, `with_children` or `ChildOf`), in the font size it gives (`TextFont`), with `Button`s whose presses (`Activate`) it hears with observers, and finds a node by its entity with `query.get(entity)`. [ECS components](/docs/latest/ecs-components/) lists them.

Mods can share code as Rust plugins do: a mod package depends on a library package, and two mods depending on the same library (the same crate name, a compatible version, and the same folder or git commit) share its types. A `Score` resource the library declares is one resource for both mods, and a component it declares is one component, so each mod sees what the other spawns. Each mod's own types stay its own. Mods compiled ahead of time share only what the game allows: it lists the shared names `oxeon build` prints in `OxeonPlugin::precompiled_shared`. [Packages](/docs/latest/packages/#mod-packages) has the details.

The game itself can be written in Oxeon too: a package with a `[game]` table in its `Oxeon.toml`, whose `src/main.ox` has a `plugin` function like a mod's, sees Bevy's built-ins, and may use what its `[sandbox]` grants, as a program may (saving a best score with `std::fs`). `oxeon check` and the editor check one, `oxeon test` runs its tests, and `oxeon run` opens its window (on `oxeon-game`, a runner with Bevy) and reloads it as you edit its source, as a game reloads its mods; `oxeon build` makes an executable of it, its assets inside. [Packages](/docs/latest/packages/#games) shows one.

## A first mod

A mod is a file with a `plugin` function. The function has the same shape as a Bevy plugin function: it gets the `App` and registers the mod's systems.

```oxeon
fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        hp.current = (hp.current + regen.per_sec * time.delta_secs()).min(hp.max);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, regen);
}
```

Each frame, `regen` gets every entity that has both a `Health` and a `Regen` component, and heals it a little, up to its maximum. `Health` and `Regen` aren't declared in the mod. They're the game's, and the compiler knows their fields from the game, so `hp.curent` would be an error, as it would in Rust.

## Loading a mod

A mod is a Bevy asset. The game loads one by spawning an `OxeonMod` with a handle to it:

```rust file=crates/oxeon/examples/docs_game.rs anchor=load
```

The plugin compiles the mod and calls its `plugin` function. From then on, the mod's systems run with the game's. If the mod doesn't compile, the errors are logged with the source line, as rustc prints them, and the game goes on without it.

## A mod is Rust too

A mod can import what it uses, as a module of the game would: Bevy's names from `bevy::prelude`, and the game's types from `crate`, which is the game.

```oxeon
use bevy::prelude::*;

use crate::{Health, Regen};
```

In a mod, these imports are optional. With them, the file is also a Rust module of the game, and moving it into the game takes no changes: include it with `mod` (or move the file into `src/`) and add its `plugin` function as a plugin.

```rust
#[path = "../assets/mods/regen.ox"]
mod regen;

app.add_plugins(regen::plugin);
```

Every example game in Oxeon's repository does this with its mod. With `--native`, the game runs the mod compiled by rustc in place of the `.ox` file (`cargo run -p oxeon --example commands -- --native`), and the tests check that both print the same.

One thing changes when a mod moves into the game. A mod's `Startup` systems run when it loads, after the game's own `Startup` systems. In the game, they run alongside the game's. A mod's `Startup` system that expects the game's entities to exist then needs the game to spawn them first, in `PreStartup` for example, as the docs' example game does.

## Writing mods in an editor

The language server shows a mod's errors as you type, and it needs the game's types for that. For a mod inside the game's Rust crate (in `assets/mods/`, for example), it reads them from the game's source, with nothing to set up. For mods elsewhere, the game writes its bindings to a file the editor finds (see [Installation and setup](/docs/latest/installation/#give-editors-the-games-types)).

The [playground](/play/) works the same way: it's a small Bevy game running in the browser, with the compiler and language server beside it. It's the quickest way to try the examples in this part of the book.

## Summary

- A game exposes components, resources and messages to mods. A mod uses them by name, or imports them from `crate` as a module of the game would.
- A mod with its imports is a Rust module of the game too, and moves into the game unchanged.
- A mod is an `.ox` file with `pub fn plugin(app: &mut App)`, which registers its systems.
- The game loads mods as assets and compiles them itself. A mod that doesn't compile is left out.
