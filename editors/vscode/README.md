# Oxeon for Visual Studio Code

Language support for [Oxeon](https://github.com/kcuwashere/oxeon), the Rust-like scripting language for modding Bevy games.

## Features

- Syntax highlighting for `.ox` files, including inline WebAssembly text in `wat! { ... }` blocks
- Errors from the Oxeon parser as you type
- Document outline and breadcrumbs
- Code folding
- Comment toggling, bracket matching and auto-closing

## Requirements

The editor features beyond highlighting come from the `oxeon-lsp` language server. Install it with Cargo:

```sh
cargo install oxeon-lsp
```

The extension looks for `oxeon-lsp` on your `PATH`. To use a different binary, for example one built from source, set `oxeon.server.path`.

## Settings

| Setting | Description |
|---|---|
| `oxeon.server.path` | Path to the `oxeon-lsp` executable |
| `oxeon.server.extraEnv` | Extra environment variables for the server |
| `oxeon.trace.server` | Log LSP messages to the output panel (`off`, `messages`, `verbose`) |

## Commands

- **Oxeon: Restart Language Server**
- **Oxeon: Show Language Server Output**

## Status

Oxeon is in early development. The language server currently reports syntax errors only. Type checking, completion, hover and go-to-definition will follow as the compiler grows.
