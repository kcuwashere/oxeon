# oxeon-lsp

The language server for [Oxeon](https://oxeon.dev). It speaks the Language Server Protocol over stdio:

```sh
cargo install oxeon-lsp
oxeon-lsp
```

The [VS Code extension](https://marketplace.visualstudio.com/items?itemName=oxeon.oxeon) (also on [Open VSX](https://open-vsx.org/extension/oxeon/oxeon)) bundles it, so you only need this crate for other editors.

Features:
- syntax, name and type errors, updated as you type, with quick fixes (borrow checker errors are reported when the mod compiles);
- completion, signature help, hover and inlay type hints;
- go to definition and implementation, find references, highlights and rename;
- semantic highlighting, the document outline, folding and selection ranges.

The server knows the core library (`Option`, `Result`, `Vec`) and the Bevy API that mods use. For the game's own types, it reads a file named `oxeon-bindings.ox` next to the mod or in a folder above it. The `oxeon` Bevy plugin writes this file when you set `OxeonPlugin::bindings_file`.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
