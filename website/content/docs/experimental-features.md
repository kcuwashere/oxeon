# Experimental features

> Opting into parts of Oxeon, or of a game's API, that work but may still change: #![feature], experimental in Oxeon.toml, and --experimental.

Some parts of Oxeon, and of the API a game gives its mods, are experimental: they work, but their design may still change. Code has to opt into each one by name, so that it doesn't come to depend on them by accident.

## Enabling a feature

Any of these enables a feature:

- `#![feature(name)]` at the top of a crate's root file: `src/main.ox` or `src/lib.ox` in a package, or a mod's file. Several are separated by commas: `#![feature(a, b)]`.
- `experimental = ["name"]` in `[package]` in `Oxeon.toml`. It applies to the package's program and library, and a dependency's list applies to the programs that use it.
- `--experimental name` on the command line (`oxeon check`, `build` and `run`), for one command.

```oxeon,ignore
#![feature(warp)]

fn jump(ship: &Ship) {
    ship.engage();
}
```

Using an experimental item without enabling its feature is an error (E0658) that names the feature and the three ways to enable it. Enabling a feature that doesn't exist is an error too (E0635), with the list of the ones that do. `#![feature(..)]` in a module other than a crate's root is an error: it applies to a whole crate.

## The features

The core language has no experimental features at the moment. New parts of the language, like iterators, will start out as experimental features and be listed here.

## Marking a game's API as experimental

A game can mark items of the Oxeon code it gives its mods (with `add_mod_source`) as experimental, so mods have to opt in:

```oxeon,ignore
#[unstable(feature = "warp", reason = "its range may change")]
pub fn warp(distance: f32) -> f32 {
    distance * 10.0
}
```

Mods then enable `warp` with `#![feature(warp)]`. The `reason` is shown in the error. `#[unstable]` is only for these declarations (and Oxeon's own prelude): a mod or a package can't mark its own items.
