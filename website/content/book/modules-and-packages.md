# Modules and packages

> Splitting a program into modules and files, privacy and use, libraries, dependencies and workspaces.

A program that grows past a screen or two is easier to work with in pieces. Oxeon organizes code the way Rust does: functions and types go in **modules**, modules go in **files**, and files make up **packages**.

## Modules

`mod name { .. }` declares a module: a named group of items. Inside it, items are private unless they're marked `pub`. From outside, a path names them: `module::item`.

```oxeon,program
mod geometry {
    pub struct Rect {
        pub width: f32,
        pub height: f32,
    }

    impl Rect {
        pub fn area(&self) -> f32 {
            self.width * self.height
        }

        pub fn is_square(&self) -> bool {
            close(self.width, self.height)
        }
    }

    // Private: only `geometry` can call it.
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }
}

fn main() {
    let r = geometry::Rect { width: 3.0, height: 4.0 };
    println!("{} {}", r.area(), r.is_square());
}
```

```text,output
12 false
```

Calling `geometry::close(..)` from `main` would be an error, because `close` isn't `pub`. A struct's fields are private on their own too: `Rect`'s are `pub` so that `main` can build one.

## use

`use` brings a name into scope, so it doesn't need its whole path every time:

```oxeon,program
mod shapes {
    pub mod circle {
        pub fn area(r: f32) -> f32 {
            3.0 * r * r
        }
    }

    pub fn double(x: f32) -> f32 {
        x * 2.0
    }
}

use shapes::circle;
use shapes::double;

fn main() {
    println!("{}", double(circle::area(2.0)));
}
```

```text,output
24
```

Inside a module, `crate::` starts a path at the root of the program, `super::` at the module around this one, and `self::` at this one.

## Modules in files

`mod name;`, with a semicolon instead of a body, loads the module from a file: `src/name.ox`, or `src/name/mod.ox`. A module's own modules go in a folder named after it.

```text
src/
├── main.ox        mod ship; mod world;
├── ship.ox        mod engine;
├── ship/
│   └── engine.ox
└── world/
    └── mod.ox
```

```oxeon,ignore
// src/main.ox
mod ship;
mod world;

fn main() {
    let speed = ship::engine::thrust(3);
    println!("speed {speed}");
}
```

```oxeon,ignore
// src/ship/engine.ox
pub fn thrust(level: u32) -> u32 {
    level * 10
}
```

This works the same as writing the modules inline. Errors point into the file they're about, and a missing file is an error at its `mod name;` that says where Oxeon looked.

## Libraries

A package can be a program (`src/main.ox`), a library (`src/lib.ox`), or both. `oxeon new --lib physics` makes a library. A library has no `main`: it's code for other packages to use.

When a package has both, the program uses the library by the package's name, with `-` turned into `_`. In a package named `space-game`, `main.ox` calls `space_game::launch()`.

## Dependencies

A package uses other packages by listing them under `[dependencies]` in its `oxeon.toml`, by their folder:

```toml
[package]
name = "asteroids"

[dependencies]
physics = { path = "../physics" }
```

```oxeon,ignore
// asteroids/src/main.ox
use physics::Body;

fn main() {
    let rock = Body::new(10.0);
    println!("{}", physics::fall(&rock, 2.0));
}
```

Each dependency is a crate of its own, as in Rust. Only its `pub` items are visible, and inside it `crate::` means its own root. A package sees its own dependencies but not theirs. Dependencies from a registry or a git repository aren't supported yet: only folders.

In a package, every name must be known. A misspelled function is error E0425, a misspelled type E0412, and a path through a crate that isn't a dependency E0433. When a similar name exists, the error suggests it.

## Workspaces

A larger project can hold several packages in one **workspace**: a folder whose `oxeon.toml` lists them.

```toml
[workspace]
members = ["game", "crates/*"]    # `*`: every folder in crates/ with an oxeon.toml
exclude = ["crates/experiments"]
```

In the workspace's folder, `oxeon check`, `build` and `fmt` work on every member, compiling each package after the ones it depends on. `oxeon run -p game` picks which program to run. In a member's folder, the commands work on that member alone. All members share one `target` folder.

## Summary

- `mod name { .. }` groups items; `pub` makes them visible outside it.
- `use path::to::item;` brings a name into scope. Paths start with `crate::`, `super::` or `self::`, or with a module or crate name.
- `mod name;` loads `src/name.ox` or `src/name/mod.ox`.
- `[dependencies]` lists other packages by folder, and `[workspace]` groups packages that are built together.

The reference for all of this is [Packages and workspaces](/docs/latest/packages/).
