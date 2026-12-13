# Packages and workspaces

> Programs and libraries of several files: Oxeon.toml, src/main.ox and src/lib.ox, path dependencies, workspaces, and the commands that build and run them.

A package is a folder with an `Oxeon.toml` and a `src` folder, laid out as a Cargo package is. The `oxeon` command is its package manager.

## Create a package

```sh
oxeon new asteroids          # a program: src/main.ox
oxeon new --lib physics      # a library: src/lib.ox
cd asteroids && oxeon init   # or: make the current folder a package
```

```text
asteroids/
├── Oxeon.toml
├── .gitignore        # /target
└── src/
    └── main.ox
```

In the package, or any folder inside it:

```sh
oxeon run      # compile src/main.ox and call `main` in the sandbox
oxeon check    # report errors (in the tests too), without writing anything
oxeon build    # write target/asteroids, a standalone executable
oxeon fmt      # format every .ox file in src/ (--check to only list them)
```

Each command also takes a file, for code that isn't a package: `oxeon run tool.ox` calls its `main`, and `oxeon run math.ox fib 10` calls `fib(10)`.

## Standalone programs

`oxeon build` turns each program into an executable, `target/<name>` (`target/<name>.exe` on Windows). It runs the program in the sandbox its `[sandbox]` table describes (the package's, or the workspace's), and needs nothing else installed: copy it to another machine of the same kind and run it.

```sh
oxeon build
./target/asteroids
```

The executable is `oxeon-standalone`, a runner with the sandbox and TLS but without the compiler (about 11 MB, or 4.2 MB installed as [Installation](/docs/latest/installation/) shows), with your program appended, compiled ahead of time: it starts without compiling. It's found next to `oxeon` (`cargo install oxeon-standalone`), or given with `--runner <path>`, and must be the same version as `oxeon`. Without it, the executable is a copy of `oxeon` (about 47 MB), and `oxeon build` says so. The compiled code runs on any machine of the platform it was built for.

`oxeon build --target <triple>` builds for another platform, into `target/<triple>/` (`.exe` for Windows): `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`, `aarch64-apple-darwin` or `x86_64-pc-windows-msvc`. `oxeon` compiles the program for that platform's processor, and puts it on that platform's runner, an `oxeon-standalone` of the same version: the one released with this version of `oxeon`, which it downloads once from the GitHub release `v<version>` into `~/.oxeon/runners/<version>/<triple>/` (`OXEON_HOME` moves `~/.oxeon`), and refuses if its SHA-256 isn't the one `oxeon` carries for it. Or give one with `--runner <path>`, which isn't checked against those, offline, and for a version released without runners (0.0.14 and earlier). Each runner says which platform it's for, and `oxeon build` refuses one for another (`oxeon inspect` shows it).

 What the program prints with `println!` goes to standard output as it prints it, and the other logging macros to standard error. It ends as a Rust program does: if it fails (a panic, running out of fuel or memory, a denied capability), it prints why and exits with status 101; if `main` returns `Err`, it prints `Error: ` and the error's `Debug` text and exits with status 1; `std::process::exit(code)` exits with `code`. `oxeon run` ends the same way, except that a failure other than a panic (running out of fuel or memory, a denied capability) has status 1; a panic is 101 there too. [PROGRAMS.md](https://github.com/kcuwashere/oxeon/blob/main/docs/PROGRAMS.md) plans what's next for standalone programs.

`oxeon inspect` says what an executable carries without running it or loading its code: the program, the version of `oxeon` that built it and the platform its code is for, the runner it's on, and the sandbox it runs in. Run an executable with `OXEON_INSPECT=1` and it prints the same instead of running.

```sh
$ oxeon inspect target/todo
program:  todo
built by: oxeon 0.0.15, for x86_64-linux
runner:   oxeon-standalone 0.0.15
size:     6.2 MiB (153.2 KiB module, 481.4 KiB compiled code)
sandbox:
  fuel:   unlimited
  memory: up to 16 MiB
  allow:  log, args, clock
  env:    HOME
  fs:     data (read and write)
```

With bundled files, it lists them too: `files:    12 files (340 KiB), read-only in assets`.

The file isn't signed: anyone can put another program on a runner, as anyone can replace any executable. `oxeon inspect` shows what a given file holds.

### Bundled files

`[package] include` lists folders (`assets`, or `assets/**`) and files in folders (`data/words.txt`) that the executable carries, from the package's folder. The program reads them through `std::fs` by the same paths, read-only, wherever it runs and without an `fs` grant: they're its own. Writing there is `PermissionDenied`. `oxeon run` and `oxeon test` give it the same files (`oxeon run src/main.ox`, on a file in the package, too), so it sees the same thing built or not. Each run unpacks them into a folder of its own in the system's temporary folder, removed when it ends. A folder can't be both included and granted in `fs`, a file at the package's root has to be in a folder, and what's included has to be in the package: a link to outside it is an error (links inside an included folder are skipped). For a file or two, `include_str!` and `include_bytes!` put them in the code instead ([Modules in files](#modules-in-files)).

```toml
[package]
name = "quiz"
include = ["assets"]
```

```oxeon,ignore
fn main() {
    let questions = std::fs::read_to_string("assets/questions.txt").unwrap();
    println!("{} questions", questions.lines().count());
}
```

### Frame loops

A program that runs frame after frame, like a game, an animation or a dashboard, says so in `[run]`: `oxeon run` and its executable then call `function` again and again, `fps` times a second, as `oxeon run --frames` and `--fps` do.

```toml
[run]
function = "frame"   # default: main
fps = 30             # default: as fast as frames run
frames = 900         # default: until it's stopped
```

```oxeon,ignore
fn frame(n: u64) {
    print!("\rframe {n}");
}
```

The function takes nothing, or the frame number (any integer type). Each frame gets the whole fuel budget and, unless fuel is unlimited, a fresh heap, as each system call of a mod does. Ctrl-C stops it between frames (status 0), `std::process::exit` at once, and a frame that fails stops it as `main` failing would, naming the frame. `oxeon run`'s `--fps` and `--frames` replace the table's, and `oxeon inspect` shows the loop (`runs:     \`frame\` 30 times a second, 900 times`). A program can also run its own loop, with `std::thread::sleep` and `std::time::Instant` and the `clock` capability: `examples/programs/service` does.

`oxeon build --wasm` writes the WebAssembly module, `target/<name>.wasm`, instead.

## Tests

`oxeon test` runs a package's tests, as `cargo test` does: the functions marked `#[test]`, in the library and in the program. Code in `#[cfg(test)]` is compiled only for tests, so a `tests` module goes next to the code it tests:

```rust
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds() {
        assert_eq!(add(2, 2), 4);
    }

    #[test]
    #[should_panic(expected = "index out of bounds")]
    fn out_of_bounds() {
        let v = vec![add(1, 1)];
        println!("{}", v[1]);
    }
}
```

```sh
oxeon test             # every test
oxeon test adds        # those whose names contain `adds`
oxeon test lib.ox      # a file's tests
```

- Each test runs in an instance of its own, in the package's sandbox (`[sandbox]`, and the same options as `oxeon run`). What it prints is shown only if it fails, unless `--nocapture` is given.
- A test fails when it panics or runs out of fuel or memory, and, if it returns `Result`, when it returns `Err`.
- `#[should_panic]` expects a panic, whose message contains `expected` if it's given. `#[ignore]` (or `#[ignore = "why"]`) skips a test; `--ignored` runs only those, `--include-ignored` all of them.
- The options can also come after `--`, as `cargo test -- --include-ignored` passes them to the test harness; `--test-threads` is accepted there, and tests run one at a time.
- The exit status is 101 if any test fails. Only the package's own tests run, not its dependencies'.
- In the editor, **Run test** above a `#[test]` runs `oxeon test -p <package> <path> --exact` in a terminal, and **Run tests** above a module runs the tests whose paths contain its own (`tests::`); **Oxeon: Test Package** runs them all.

## Modules in files

`mod name;` loads the module from another file, as in Rust: `src/name.ox`, or `src/name/mod.ox`. A module's own modules are in a folder named after it.

```text
src/
├── main.ox       mod ship; mod world;
├── ship.ox       mod engine;   →  src/ship/engine.ox
├── ship/
│   └── engine.ox
└── world/
    └── mod.ox
```

```oxeon,ignore
mod ship;
mod world;

fn main() {
    let speed = ship::engine::thrust(3);
    println!("speed {speed}");
}
```

Errors point into the file they're about. A module whose file is missing is an error at its `mod name;`, naming the files it looked for.

`include_str!("data/words.txt")` is a file's text, as a `&'static str`, and `include_bytes!("logo.png")` its bytes, as a `&'static [u8; N]`, both read when the program is compiled, so a built executable carries them. The path is relative to the file that names it, as in Rust, and the file has to be in the package's folder (an absolute path, `..` out of it, or a link to outside it is an error): a dependency can't read the files of the program using it, or yours. A file that can't be read is an error at the macro, and `include_str!` of a file that isn't UTF-8 is one too. They work in a package's files and in a program loaded from disk (`oxeon run file.ox`), not in a mod, which is compiled from its source alone.

```oxeon,ignore
static WORDS: &str = include_str!("data/words.txt");

fn main() {
    println!("{} words", WORDS.split_whitespace().count());
}
```

## A program and its library

A package can have both `src/main.ox` and `src/lib.ox`. The program uses the library by the package's name, with `-` as `_`: in a package named `space-game`, that's `space_game::`.

## Dependencies

A package uses other packages listed under `[dependencies]`: by their folder, relative to its `Oxeon.toml`, or from a git repository:

```toml
[dependencies]
physics = { path = "../physics" }
semver = { git = "https://github.com/someone/semver", tag = "v1.2.0" }
```

Each dependency is a crate of its own, as in Rust: every module of the package can name it (`physics::step(..)`, `use physics::Body;`), `crate::` inside it means its own root, and only its `pub` items are visible. A package sees its own dependencies, not theirs. A dependency must have a `src/lib.ox`.

In a package, every crate and name must be known: a path to a crate that isn't a dependency is an error (E0433), and so is a name that isn't defined (E0425 for values, E0412 for types), with a suggestion when a similar name exists. (A lone file is checked as a mod is: its game may define names it doesn't, so those aren't errors.)

### Git dependencies

A git dependency is the package of its name in the repository, found in any of its folders as Cargo finds one. It comes from the repository's default branch, or the `branch`, `tag` or `rev` (a commit) given. `oxeon` fetches it with the `git` command the first time a command needs it, and keeps it in `~/.oxeon/git` (or `$OXEON_HOME/git`) for every project:

```text
$ oxeon run
    Fetching https://github.com/someone/semver
     Locking semver to 4f1c2a9e07b3
```

The commit is written to `Oxeon.lock`, next to the project's `Oxeon.toml`, as Cargo writes `Cargo.lock`: commit it, and every build of the project uses the same code, without the network once it's fetched. A dependency stays at its locked commit until `oxeon update` (or `oxeon update semver`) moves it to what its branch or tag names now. A dependency's own `[sandbox]` doesn't apply: a program's sandbox is its own package's.

The language server never fetches: it reads what `oxeon` fetched, and says when a dependency hasn't been yet. Dependencies from a registry (`semver = "1.0"`) aren't supported yet.

### Mod packages

A package with `kind = "mod"` is a mod a game loads, and it can use other packages as any package does. Its root is `src/lib.ox`, with the mod's `plugin(app: &mut App)`; it has Bevy's names and the game's types from the game's bindings file, `oxeon-bindings.ox` (written by the game's plugin), found in the package's folder or the one just above it (no further up; `oxeon` prints `note: using bindings from <path>`), or given with `--bindings`. Without one, it has Bevy's names and the built-ins a game may expose. The language server analyzes its files the same way, with the same file. A mod's `Oxeon.toml` can't have `[extensions]` or grant the system in `[sandbox]` (`env`, `fs`, `net`, `threads`, `process`): a mod's limits are the game's. A dependency is compiled as the mod's code, so its own `[sandbox]` gives the mod nothing, and one with `[extensions]` is refused. An editor plugin is a mod too, and asks in its `[sandbox]` for what it may do through the editor: `editor = ["read", "edit"]` (`read` the attached games and the edit log, `edit` them, attach and detach `sessions`, write the `scene` file, or `full`). It names the editor API level it's written for in `[editor]`, `api = 0`, and has only the grants the user approved when installing it (`:install <folder or git+url> read edit`, recorded in the editor's `Plugins.lock`), never one it doesn't ask for: the editor refuses the rest with `not_granted`, and a plugin that asks for more than was approved, or for an API level the editor doesn't support, isn't loaded. The editor (`oxeon-editor`) builds and runs every installed plugin when it starts, with its dependencies, as a mod with limits of the editor's own, and prints why it refused one. It opens a window: the panels in their docks, the commands' answers in the centre, and the command line at the bottom (`:` starts a line, Enter runs it, Escape drops it, Up and Down go through the lines run, Left, Right, Home and End move the cursor, Ctrl+V pastes); with `--headless`, or without a display, it reads one command a line from standard input and prints each answer as JSON. It waits at most 30 seconds for each plugin's build (`--build-deadline <seconds>`), and starts without a plugin not built by then. A plugin installed from a folder reloads when its files change, with the grants approved; a version that's refused or doesn't compile leaves the old one running. `Plugins.lock` records a digest of a folder plugin's files when it's installed, and `:plugins` marks one whose files changed since; `:uninstall <name>` removes a plugin, closing its panels and stopping it. A plugin's path dependencies must be inside its own folder (links followed) and its git dependencies pinned by its `Oxeon.lock` ([the editor's API](https://github.com/kcuwashere/oxeon/blob/main/docs/editor/API.md#grants)). The edit log, a panel listing the session's edits, and a light theme are example plugins to copy and change ([`editor/examples/edit_log`](https://github.com/kcuwashere/oxeon/tree/main/editor/examples/edit_log), [`editor/examples/light_theme`](https://github.com/kcuwashere/oxeon/tree/main/editor/examples/light_theme)). `editor` in a program's or a game's `[sandbox]` is an error, and so is `[editor]`.

```toml
[package]
name = "heal"
kind = "mod"

[dependencies]
common = { path = "../common" }
```

`oxeon build` compiles the mod and its dependencies into one module, `target/heal.wasm`, which the game loads as it loads any mod compiled ahead of time (`OxeonMod(assets.load("mods/heal.wasm"))`, see [Mods compiled ahead of time](/docs/latest/webassembly/#mods-compiled-ahead-of-time)). A dependency's functions, types and components are in the module, and a dependency naming the operating system is refused as the mod itself would be. A dependency's systems run when the mod's `plugin` adds the dependency's plugin or calls its function, as a Rust plugin does (`app.add_plugins(common::plugin)`, `app.add_plugins(common::CommonPlugin)`, `common::plugin(app);`); a dependency's function that no `plugin` adds isn't a system of the mod. Two loaded mods that depend on one package share its types, as two Rust plugins using one crate do: its resources are one resource for both, and a component they query is one component, so each sees the entities the other spawns with it (within what each may reach). The mod's own types stay its own, as does a package's code compiled into the mod: only the types are shared. A dependency's types go by its crate name, the part of its version Cargo keeps compatible (`common@0.1` for `0.1.4`, `common@1` for `1.2.0`) and where it's from (its folder, or its git repository and commit), so a mod built with `common` `0.2`, or with another package named `common` from another folder, has types of its own, as two versions of a crate in a Rust app have; two mods depending on one folder by different paths share. A folder inside the workspace (or, outside one, inside the mod's own package folder) goes by its path from there, so every checkout of the project shares one name; a folder outside it goes by its absolute path, which another machine or checkout doesn't share: keep the mods and the packages they share in one workspace. A mod compiled ahead of time shares only what the game allows: a module could claim any dependency, so the game lists the names its `.wasm` mods may share, which `oxeon build` prints for each mod (`OxeonPlugin { precompiled_shared: vec!["common@0.1#9f3c..".into()], .. }`); a mod using a shared type the game doesn't list is refused. `oxeon run` and `oxeon build` hand a game's own module its dependencies' names themselves. Messages say `common::Score` either way. Only `oxeon` marks a dependency's types as shared: a mod can't claim them itself (the attribute it would use is refused in source), and a module compiled ahead of time naming a shared type of a package it doesn't list as a dependency is refused. Every struct of a dependency the mod is built with is checked, whether the mod uses it or not: a mod whose copy of a shared type is laid out otherwise than a loaded mod's (it was built with an older `0.1.x` of `common` that has another field, or a field holding another type) is refused while that mod is loaded: `` `common::Score` is laid out differently than in the mod `a.wasm`, which uses it too ``. A shared resource stays while any mod using it is loaded, through another's reload (a restart included) or unload; when the last one goes, or reloads into a version that no longer depends on the package, it goes. A save game keeps a shared value once, with its layout, and loads it only into the same layout: one saved laid out otherwise is skipped and reported (`LoadReport::mismatched`).

## Host extensions

Some programs need what the sandbox's operating system doesn't give: a database, a GPU, a native library. A host extension is native code for them, written in Rust, that a program calls through functions of its own, when its sandbox grants it. It's a Rust crate that says it's an extension in its `Cargo.toml`, keeps the Oxeon module programs use it through in `oxeon/<name>.ox`, and gives its extension (an `oxeon_host::Extension`) as `pub fn extension()`:

```toml
# Cargo.toml of the extension
[package]
name = "oxeon-ext-sqlite"
version = "0.1.0"

[package.metadata.oxeon]
extension = "sqlite"

[dependencies]
oxeon-host = "..."         # the version of your `oxeon`
```

A package names its extensions under `[extensions]`, by their crate's folder or from a git repository (found there by its name, and locked in `Oxeon.lock` as a git dependency is), and its sandbox grants each one:

```toml
[extensions]
sqlite = { path = "../oxeon-ext-sqlite" }
# sqlite = { git = "https://github.com/someone/oxeon-ext-sqlite", tag = "v0.1.0" }

[sandbox]
allow = ["log", "ext:sqlite"]
```

Its code uses each as a module of the crate `ext`: `use ext::sqlite::Connection;`. `oxeon check` and the editor read only the extension's `Cargo.toml` and its Oxeon file, so they don't need Rust.

The extension's code isn't in `oxeon`, so a program with extensions runs on a runner that has it. `oxeon` writes that runner, a small Rust program on `oxeon-standalone` with the extension crates, into `~/.oxeon/runners/ext/<hash>/`, and builds it with Cargo there (so Rust must be installed), outside the package: nothing in the package's folder, `target/` included, is built into it. `oxeon build` puts the program on it, and `oxeon run` builds the executable into `target/run/` and runs it, as `cargo run` does (its `[sandbox]` folders are then found from the current folder, as an executable finds them). Cargo runs each time, and does nothing when nothing changed:

```text
$ oxeon run -- Ada
    Building the runner for the host extensions test 0.1.0 (/home/ada/oxeon-ext-test)
    Finished `runner` profile [optimized] target(s) in 0.10s
     Running `target/run/greeter`
hello, Ada
```

A package with `[extensions]` runs code at build time: building an extension runs its build script and procedural macros (and its dependencies') on your machine, and its code then runs outside the sandbox. So `oxeon run`, `build` and `test` build one only once you've approved it for the package, with `oxeon extensions approve` (or `oxeon extensions approve sqlite`), which shows each extension's crate and source as it approves it:

```text
$ oxeon run
error: the host extension `sqlite` (oxeon-ext-sqlite 0.1.0, https://github.com/x/oxeon-ext-sqlite#4f1c2a3b) of `notes` isn't approved: building it runs its code on this machine (build scripts, procedural macros), outside the sandbox

help: read its code, then run `oxeon extensions approve sqlite`
$ oxeon extensions approve
   Approving sqlite for `notes`: oxeon-ext-sqlite 0.1.0 (git+https://github.com/x/oxeon-ext-sqlite#4f1c2a3b9e0d7c6b5a4f3e2d1c0b9a8f7e6d5c4b)
```

An approval is pinned to the extension's source: a git extension's commit (the one `Oxeon.lock` names), or a `path` extension's folder, links followed, and its files as they are: `oxeon` hashes every file in the crate's folder (but `target/` and `.git/` at its top) when it approves it, and again before each build. After `oxeon update` moves it to another commit, its `path` names another folder, or any of its files changes, is added or goes (a `git pull` of a package that carries its extension, a new `build.rs`), it needs approving again, and `oxeon extensions approve` says so when it approves a `path` one. A `path` extension's folder may hold only files and folders: a symbolic link in it is refused, since what it names could change without the folder changing. An approval also covers the extension's own crate only, not its dependencies: Cargo resolves those when it first builds the runner, from crates.io or wherever the extension's `Cargo.toml` names them, and their build scripts and procedural macros run too. A `path` extension inside the package itself needs approving too: the package is what isn't trusted yet. Approvals are yours, kept in `~/.oxeon/approved-extensions.toml` (or `$OXEON_HOME`), never in the project: a package writes its own `Oxeon.toml` and `Oxeon.lock`, so nothing in them can approve its extensions. `oxeon check`, the language server and the editor read an extension without building it, and need no approval, and neither does a runner given with `--runner`. The runner's crate is built in `~/.oxeon` too, and Cargo runs there, never in the package's folder (`OXEON_HOME` must be outside the project), so a `.cargo/config.toml` or `rust-toolchain.toml` the package carries (which could name a linker, a `rustc` wrapper or a toolchain to run) doesn't apply. Once the runner has a lock file and its extensions all come from git, Cargo builds it again with `--locked`.

The runner records the extensions it has and the executable the ones its program was compiled with, by name and version; a runner without one, or with another version, refuses the program. `oxeon inspect` shows both:

```text
runner:   oxeon-standalone 0.0.15, for x86_64-linux, with the host extensions test 0.1.0
uses:     the host extensions test 0.1.0 (native code, outside the sandbox)
```

`oxeon test` builds a test executable the same way, as `cargo test` builds a test binary: the package's tests on its runner, in `target/test/<name>` (`<name>-lib` for its library's), run with the filter and the test options, and reported as `oxeon test` reports any package's. `oxeon inspect` says it's one (`tests:    4 tests of src/main.ox (a test executable)`).

`OXEON_RUNNER_PROFILE` builds runners with another Cargo profile (`dev` builds sooner; the default is `runner`, small and fast), and `OXEON_RUNNER_TARGET_DIR` moves the folder Cargo builds them in (`~/.oxeon/runners/ext/cargo`). For another platform, `oxeon build --target` takes a runner built there with `--runner`.

An extension that opens files opens only those the program could open itself: its `Extension::state` is given the program's sandbox (`oxeon_host::Sandbox`: the granted directories, the memory limit, and whether fuel is limited), and `Sandbox::resolve(path, write)` names a path as the program's `std::fs` does and gives its place on the machine, refusing a path outside the granted directories, `..`, a link on the way, and writing where the program may only read. `Sandbox::resolve_top` asks more, for a file opened by name more than once (a database, beside which SQLite makes its journal): it must be directly in a granted directory that isn't inside another the program may write.

Extensions are trusted native code: what they do isn't sandboxed, so add and approve only those you'd run yourself. A dependency can't name extensions yet, and extensions don't come from crates.io yet (`sqlite = "0.1"`). [PROGRAMS.md](https://github.com/kcuwashere/oxeon/blob/main/docs/PROGRAMS.md), section 7, has the plan.

### SQLite

Oxeon's repository has one extension, `sqlite` ([`extensions/sqlite`](https://github.com/kcuwashere/oxeon/tree/main/extensions/sqlite), on `rusqlite` with SQLite bundled), whose `ext::sqlite` is a part of `rusqlite`'s API with its names and messages: `Connection` (`open`, `open_in_memory`, `execute`, `execute_batch`, `prepare`, `query_row`, `last_insert_rowid`), `Statement::query_map`, `Row::get` by index or column name, `ToSql` and `FromSql` for numbers, `bool`, text, bytes and `Option`, parameters as `()`, `[]`, tuples and `&[&dyn ToSql]`, `OptionalExtension` and `Error`. So one source builds with both, as [`examples/programs/notes`](https://github.com/kcuwashere/oxeon/tree/main/examples/programs/notes) does:

```rust
#[cfg(oxeon)]
use ext::sqlite as rusqlite;

use rusqlite::{Connection, OptionalExtension};
```

A database is opened only directly in a directory the sandbox grants (read-only, and left unchanged, in one granted only for reading), or in memory (`:memory:`). SQL can't reach another file: `ATTACH` and `VACUUM INTO` of a file, `load_extension`, and temporary files on disk are refused, and no link is followed in the database's place or the places of the files SQLite makes beside it. A query's rows count against the program's memory limit, and no value (or SQL text) may be bigger than it, and when its fuel is limited, a statement ends after 2^28 of SQLite's steps (`interrupted`). Unlike `rusqlite`, a query runs to its end before its rows are mapped.

## Games

A package with `[game]` is a Bevy game written in Oxeon. Its program, `src/main.ox`, is the game's root module: instead of `main`, it has `pub fn plugin(app: &mut App)`, which adds the game's systems as a mod's `plugin` does, and its code sees Bevy's built-ins as a mod whose game calls `expose_bevy_to_mods` does: `Transform`, `Sprite` (`Sprite::from_color`), `Color` (`Color::srgb`), `Camera2d`, `Text2d`, `TextColor`, `KeyCode` and `ButtonInput<KeyCode>`'s methods, with `Time`, `Commands`, queries and resources.

```toml
[package]
name = "dodge"
version = "0.1.0"

[game]
title = "Dodge"     # the window's title (default: the package's name)
width = 480         # the window's size in pixels, from 1 to 16384 (default: 1280 by 720)
height = 640
assets = "assets"   # the folder AssetServer::load reads from (default: assets)

[sandbox]
fs = { read = ["data"], write = ["data"] }
```

```rust
use bevy::prelude::*;
use std::fs;

#[derive(Component)]
struct Player;

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}

fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
    commands.spawn((Player, Sprite::from_color(Color::srgb(0.2, 0.7, 0.9), Vec2::splat(32.0))));
    let best = fs::read_to_string("data/best.txt").unwrap_or_default();
    commands.spawn(Text2d::new(best));
}
```

Unlike a mod, a game's code may reach the operating system (`std::fs` above) through what its `[sandbox]` grants, as a program's may; the mods a game loads stay mods, which never can. A `[sandbox]` with `allow` lists what the game may use of a mod's capabilities too: `allow = ["log", "clock", "commands", "resources"]` for a game that prints, reads the clock, spawns and adds resources. `oxeon check` checks a game, in the editor too: a root module without `plugin(app: &mut App)` is an error, and so are Bevy's names it gets wrong. `oxeon test` runs its tests. Its library, if it has one (`src/lib.ox`), sees Bevy's built-ins too. `[game]` can't be in a mod (`kind = "mod"`) or with `[run]`: a game runs frame after frame in Bevy's schedules.

`oxeon run` opens the game's window, on `oxeon-game`: the runner with Bevy's 2D engine (the window, the renderer, sprites, text and input) and Oxeon's mod plugin, which runs the game's code as it runs a mod's, with Bevy's built-ins exposed, and with what its `[sandbox]` grants. `oxeon` compiles the game, and while it runs, compiles it again whenever a file of its source changes: the new version starts again in the same window (what it spawned is despawned, its resources removed, and its `Startup` systems run again), and one with errors is reported in the terminal while the game goes on. Its `println!` prints to the terminal, as a Rust game's does, and the game's exit status is `oxeon run`'s: 101 when it panics. A call that runs out of fuel or fails otherwise stops the game's systems, as it stops a mod's; a new version starts them again.

`oxeon run` finds the runner as `OXEON_GAME_RUNNER` names it, or next to `oxeon`. It isn't released yet: build it from a checkout of Oxeon with `cargo install --locked --path crates/oxeon-game`, or set `OXEON_RUNNER_SOURCE` to the checkout, and `oxeon run` builds it once for its version into `~/.oxeon/game/<version>/` (with Cargo, in a few minutes). With `OXEON_GAME_HEADLESS=<frames>`, the runner opens no window and needs no graphics card: it runs that many frames of the game, each 1/60 s of its time (the first one too), at 60 a second, counted from the game's first, then stops, for tests and CI. Headless, `OXEON_GAME_KEYS` presses keys from a script, as if from the keyboard: `30:Space` presses `Space` for frame 30 and `10-40:ArrowLeft` holds `ArrowLeft` from frame 10 to 40 (Bevy's `KeyCode` names, separated by commas or spaces), and `OXEON_GAME_SNAPSHOTS=<n>` prints the world every `n` frames: `frame <i>:`, then a line for each entity with a `Transform`, its position and its `Text2d`'s text if it has one, sorted.

```sh
OXEON_GAME_HEADLESS=600 OXEON_GAME_KEYS="40-90:ArrowLeft 300:Space" OXEON_GAME_SNAPSHOTS=60 oxeon run
```

A game's source can build as a Rust Bevy app too, with a `Cargo.toml` whose binary is `src/main.ox` and a `main` that only Rust compiles (`#[cfg(not(oxeon))]`). `oxeon_game::harness::run(title, width, height, plugin)`, from the `oxeon-game` crate without its default features (Bevy alone, without the runner), runs it as `oxeon-game` runs the Oxeon build: in a window, or headless with the same keys and snapshots. [`examples/programs/dodge`](https://github.com/kcuwashere/oxeon/tree/main/examples/programs/dodge) does, and Oxeon's tests run its three builds (`oxeon run`, `oxeon build`'s executable and Cargo's) for 1200 frames of a recorded game and check that the world is the same at every frame.

```rust
#[cfg(not(oxeon))]
fn main() -> AppExit {
    oxeon_game::harness::run("Dodge", 480, 640, plugin)
}
```

`oxeon build` makes an executable of a game, `target/<name>` (`.exe` on Windows), as it makes one of a program: a copy of `oxeon-game` with the game at its end, its code compiled ahead of time to native code, its `[sandbox]`, the files it bundles (`include`) and every file of its assets folder, which `AssetServer::load` reads from the executable rather than from a folder (Bevy's in-memory asset source). It runs anywhere, with nothing beside it but the folders its `[sandbox]` grants, found from where it runs, as a built program's are; its arguments are its own command line's, if it's granted `args`. `OXEON_GAME_HEADLESS` runs it without a window too, and `oxeon inspect` shows what it carries (the game, its window, its assets and its sandbox). `oxeon build --target <triple>` builds a game for another platform on a runner for it, given with `--runner` until runners are released to download; `--wasm` writes the game's module, with its metadata, instead.

The runner has no compiler, neither Oxeon's nor Wasmtime's: `oxeon run` and `oxeon build` give it the game's native code, which keeps it about 12 MB smaller (39.5 MB on Linux, stripped, against 51.7 MB with the compiler). A game that loads mods of its own will need the compiler, on a runner built with `oxeon-game`'s `compiler` feature. While `oxeon run` runs a game, the file it hands the runner (`target/game/<name>.run`) is signed with a key made for the run, which only the runner is given: the runner loads native code only from that file, so a game granted the folder can't write a version of its own.

What a game can't do yet: start threads (`threads` in its `[sandbox]`), use host extensions, play sounds, or load mods of its own.

## Workspaces

A workspace is a folder whose `Oxeon.toml` lists packages that are built together:

```toml
[workspace]
members = ["game", "crates/*"]   # a last `*` is every folder with an Oxeon.toml
exclude = ["crates/experiments"]
```

In the workspace's folder, `check`, `build` and `fmt` work on every member, and `run` asks which program with `-p NAME` if there are several. In a member's folder, they work on that member. Members share one `target` folder, in the workspace. A workspace's `Oxeon.toml` may also have a `[package]` of its own.

Packages are compiled after the ones they depend on, and a package whose dependency has errors is skipped, so each error is shown once.

## Oxeon.toml

A package's settings are in `Oxeon.toml`, as Cargo's are in `Cargo.toml`. (Before 0.0.11 it was called `oxeon.toml`: that name still works, with a warning to rename the file; a folder with both is an error.)

```toml
[package]
name = "asteroids"           # letters, digits, - and _, starting with a letter
version = "0.1.0"            # optional
description = "Rocks in space"
authors = ["Ada"]
license = "MIT OR Apache-2.0"
kind = "program"             # or "mod": code a game loads, which can't reach the operating system
include = ["assets"]         # files the executable carries, read-only (see Standalone programs)

[dependencies]
physics = { path = "../physics" }

[extensions]                 # host extensions: native code, granted below
sqlite = { path = "../oxeon-ext-sqlite" }

[workspace]
members = ["crates/*"]

[sandbox]                    # how `oxeon run` runs the program
fuel = 50_000_000
max_memory = "16MiB"
seed = 42
allow = ["log", "random"]    # or: deny = ["random"]

[run]                        # frame after frame, instead of `main` once
function = "frame"
fps = 30

[profile]                    # how the code is compiled
overflow-checks = false      # arithmetic wraps on overflow (default: it panics)
```

In the editor, a package is analyzed as a whole: errors in any of its files show as you type (even in files that aren't open), and go to definition, find references, rename and hover work across files and dependencies, using what you've typed but not saved yet. A mod that declares `mod name;` is analyzed with its modules the same way. Above `main` in `src/main.ox`, **Run** and **Check** run `oxeon run` and `oxeon check` in a terminal, and above each `#[test]` in the package's files **Run test** runs `oxeon test` for that test alone (an `#[ignore]`d one too), as **Run tests** does for a module of them; symbol search (Ctrl+T in VS Code) finds the program's items, the call hierarchy shows who calls a function and what it calls, and a name that's defined elsewhere in the program gets a quick fix adding its `use`.

In VS Code (and other editors with the Oxeon language server), `Oxeon.toml` is checked as you type, its tables, keys, capabilities and features are completed, and hovering over a key shows what it does.

A package with `kind = "mod"` is checked and built as a mod: naming the operating system (`std::fs`, `std::env`, `std::net`, threads, processes, standard input and output, the clocks) in it is an error, as it is in the mods a game loads ([Runtime capabilities](/docs/latest/capabilities/)). Every table is optional, but a package needs `[package]` and a workspace `[workspace]`. An unknown key is an error, naming the file and line. The `[sandbox]` table is described in [Runtime capabilities](/docs/latest/capabilities/); a workspace's applies to members that don't have their own. `[run]` is a package's own ([Frame loops](#frame-loops)), and so is `[game]` ([Games](#games)). `[profile]` is Cargo's, for the one profile Oxeon has, its debug one: `overflow-checks = false` makes integer arithmetic wrap on overflow, as Rust's release builds do, rather than panic; a workspace's applies to members that don't set it.
