# Oxeon

Change your [Bevy](https://bevyengine.org) game while it runs, in Rust you can keep.

Oxeon is a Rust-like language you can reload. Write a system in a `.ox` file and see it change the running game in milliseconds, without recompiling the game. When it's right, move it into the game's Rust code unchanged. The same code ships as sandboxed mods for players, and runs as standalone programs.

**Try it in your browser: [oxeon.dev/play](https://oxeon.dev/play/).** Write mods for a small Bevy game and play it; the compiler, the sandbox and the game all run on the page.

Mods are written in a subset of Rust, compiled to WebAssembly and run sandboxed in [Wasmtime](https://wasmtime.dev). They use Bevy's own ECS and reflection, so a mod's systems and components look like ordinary Bevy code:

```rust
// mods/regen.ox
use bevy::prelude::*;
use crate::{Health, Regen}; // the game's own types

fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        hp.0 += regen.per_sec * time.delta_secs();
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, regen);
}
```

```rust
// In the game
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Health(f32);

App::new()
    .add_plugins(DefaultPlugins)
    .add_plugins(oxeon::OxeonPlugin::default())
    .expose_to_mods::<Health>() // mods see the game's real types
    .expose_to_mods::<Regen>()
    .run();
```

The mod is a Rust module of the game too: `#[path = "mods/regen.ox"] mod regen;` and `app.add_plugins(regen::plugin)` compile it into the game with rustc (`cargo run -p oxeon --example regen -- --native`).

> **Status:** early development. Mods run in Bevy: systems that take `Res`/`ResMut` of the game's resources, `Commands`, `MessageReader`/`MessageWriter`, and `Query`s over the game's components and their own (with `Entity`, `With`, `Without`, `Changed` and `Added`) are Bevy systems: they run in parallel with the game's where their data doesn't conflict, in `Update`, `PreUpdate`, `PostUpdate`, `FixedUpdate` or `Last` (and `Startup`), ordered as Bevy orders them, with fuel limits per call and per frame and hot reloading. A failed call changes nothing, and the game decides what a failure does. Mods can also be compiled ahead of time and shipped as `.wasm`. The compiler handles numbers, structs, enums and tuples, `match` and patterns, generics, closures, functions as values, traits (static dispatch, `dyn Trait`, supertraits, blanket impls, associated types with bounds), `Drop`, `Deref`, `Default`, `Option` and `Result` with `?`, `Box<dyn Error>`, `catch_unwind`, `String` and `format!`, `Vec`, slices and arrays, Rust's collections (`HashMap`, `BTreeMap`, `VecDeque`, `BinaryHeap`, ...), iterators with their adapters and `collect`, `Box`, `Rc`, `Arc`, `Cell` and `RefCell`, `std::any`, `std::io`, Rust's methods on numbers and the math library, all checked by a borrow checker like Rust's, with lifetimes in signatures. Packages build into standalone programs, which reach the operating system (`std::env`, `std::io::stdin`, `std::fs`, clocks, `std::net`'s TCP and UDP sockets) only as far as they're granted, and run threads (`std::thread`, `Mutex`, `RwLock`, `Condvar`, channels, atomics) up to a granted number. `oxeon build` turns one into a single executable (`--target` for five platforms), and a program may run the programs its `[sandbox]` lists (`std::process::Command`, in a clean environment) and use host extensions you approve (`oxeon extensions approve`). A package can be a Bevy game (`[game]`, `oxeon run`), and mods cross into it with enums, strings, vectors, handles and Bevy's built-ins; Oxeon's editor for Bevy games (`editor/`) takes plugins. See [docs/ROADMAP.md](docs/ROADMAP.md).

## Features (planned)

- Rust semantics: ownership, borrowing, lifetimes, traits, generics, enums, pattern matching, closures, `Result` and `?`
- A sandbox that is safe for untrusted mods: fuel and memory limits, per-mod capabilities, and failed calls that change nothing (the game chooses whether a mod's panic stops the game or only the mod)
- Hot reloading, with mod state carried across reloads through reflection
- Bindings generated from the game's Bevy `TypeRegistry`
- `async`/`.await` driven by the host's executor
- Procedural macros that run sandboxed, and compile-time evaluation

The decisions behind these are in [docs/DESIGN.md](docs/DESIGN.md).

## Workspace

| Crate | Purpose |
|---|---|
| [`oxeon`](crates/oxeon) | The Bevy plugin, which is the crate games depend on |
| [`oxeon-shim`](crates/oxeon-shim) | The mod API implemented natively in Rust |
| [`oxeon-package`](crates/oxeon-package) | `Oxeon.toml`: packages, dependencies and workspaces |
| [`oxeon-cli`](crates/oxeon-cli) | The `oxeon` command-line tool: compiler and package manager |
| [`oxeon-standalone`](crates/oxeon-standalone) | The runner `oxeon build` puts programs on: the sandbox without the compiler |
| [`oxeon-lsp`](crates/oxeon-lsp) | Language server |
| [`editors/vscode`](editors/vscode) | VS Code extension |
| [`oxeon-compiler`](crates/oxeon-compiler) | Compiler pipeline driver |
| [`oxeon-syntax`](crates/oxeon-syntax), [`oxeon-types`](crates/oxeon-types), [`oxeon-mir`](crates/oxeon-mir), [`oxeon-codegen`](crates/oxeon-codegen) | Compiler stages |
| [`oxeon-runtime`](crates/oxeon-runtime) | Sandboxed runtime: Wasmtime natively, the browser's engine on the web |
| [`oxeon-runner`](crates/oxeon-runner) | Runs a program as `oxeon run` shows it, for the book's tests and pages (not published) |
| [`oxeon-diagnostics`](crates/oxeon-diagnostics) | Spans and error reporting |

```sh
cargo test --workspace
cargo run -p oxeon --example regen        # a headless game running a mod
cargo run -p oxeon-cli -- parse examples/mods/regen.ox
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md): setting up, where things live, how a feature goes through the compiler, and the checks a pull request has to pass. Report security issues as [SECURITY.md](SECURITY.md) says.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
