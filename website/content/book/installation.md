# Installation

> Installing the oxeon command and the editor support, or trying Oxeon in the browser.

## The oxeon command

`oxeon` compiles, runs and formats Oxeon code, and manages packages (like `cargo` does for Rust). Install it with Rust's `cargo`:

```sh
cargo install oxeon-cli
oxeon --version
```

If you don't have `cargo`, install Rust from [rustup.rs](https://rustup.rs) first. You only need it to install `oxeon`: Oxeon programs don't use Rust's compiler.

## Editor support

The Oxeon extension for VS Code (`oxeon.oxeon`, on the Marketplace and Open VSX) gives you errors as you type, completion, go to definition, rename, hover with types and docs, formatting on save, **Run** and **Check** buttons above `main`, and **Run test** above each test. It includes the language server, so there's nothing else to install. Other editors can use the same language server, `oxeon-lsp` (`cargo install oxeon-lsp`).

Shell completion for `oxeon`: `source <(oxeon completions bash)` (or `zsh`, `fish`, `powershell`).

## Without installing anything

The [playground](/play/) runs the compiler, the language server and a small game in your browser. You write mods for the game there, and they run as you type.

## Modding a game

To load mods into your own Bevy game, add the `oxeon` crate to it. [Mods](/book/mods/) shows how. To write mods for someone else's game, you need only the game, and an editor with the extension.
