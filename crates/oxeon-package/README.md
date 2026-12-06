# oxeon-package

Oxeon's packages and workspaces: the `Oxeon.toml` format, finding the crates a project is made of, and fetching git dependencies into a shared cache, locked in `Oxeon.lock`. The `oxeon` command and the language server use it.

A package is a folder with an `Oxeon.toml` and a `src` folder: `src/main.ox` for a program, `src/lib.ox` for a library, or both.

```toml
[package]
name = "asteroids"
version = "0.1.0"
include = ["assets"]          # files a built executable carries

[dependencies]
physics = { path = "../physics" }
semver = { git = "https://github.com/x/semver", tag = "v1.2.0" }

[sandbox]                     # what the program may reach, when it runs
fuel = 50_000_000
fs = { read = ["data"], write = ["out"] }
net = { connect = ["example.com:443"] }
```

A workspace is a folder whose `Oxeon.toml` has a `[workspace]` table listing its packages (`members = ["game", "crates/*"]`). Git dependencies are fetched with the `git` command, into `~/.oxeon/git` (or `$OXEON_HOME/git`). A dependency's own `[sandbox]` doesn't apply: a program runs in its own package's.

See [Packages](https://oxeon.dev/docs/latest/packages/) and [Runtime capabilities](https://oxeon.dev/docs/latest/capabilities/) for every key.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
