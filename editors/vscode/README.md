# Oxeon for Visual Studio Code

Language support for [Oxeon](https://oxeon.dev), the Rust-like scripting language for modding Bevy games. Source code and issues are on [GitHub](https://github.com/kcuwashere/oxeon).

## Features

- **Syntax highlighting** for `.ox` files
- **Errors as you type**, from the parser, the type checker and the borrow checker, for every file of a package
- **Go to definition, find references and highlighting of other uses**, across a package's files, for items, fields, variants, modules, imports, generic parameters and local variables
- **Hover** showing a name's declaration and doc comments
- **Completion** of names in scope, members after `::`, fields and methods after `.`, keywords and primitive types
- **Type checking** as you type, with inferred types in hovers and as inlay hints
- **Rename** across files, keeping shorthand fields (`Point { x }`) and imported aliases correct
- **Signature help** and **parameter-name inlay hints** at call sites
- **Semantic highlighting**: parameters, variables, fields, constants and mutable bindings are told apart
- **Unused-variable warnings**, and **quick fixes** for them and for "did you mean" suggestions
- **Go to implementation** (from a type or trait to its `impl` blocks), **go to type definition** (from a variable or expression to its type's declaration, and those inside it, as in `Option<Player>`) and **expand selection**
- **Errors as you type** for duplicate definitions and misspelled variants or module paths, with "did you mean" suggestions
- **Outline and breadcrumbs** for structs, enums, traits, impls and functions, and **workspace symbol search** (Ctrl+T)
- **Call hierarchy**: who calls a function, and what it calls
- **Quick fixes** that import a name defined elsewhere in the program, fill in a struct literal's missing fields, and add a `match`'s missing variants
- **Run** and **Check** above a package's `main`, which run `oxeon run` and `oxeon check` in a terminal, and **Run test** above each `#[test]` (**Run tests** above a module of them), which runs `oxeon test` for it
- **Code folding** for items and groups of `use` declarations
- **Packages**: analyzed as a whole, with go to definition, references and rename across files; **Run** and **Check** above `main`; workspace symbol search; the call hierarchy; and a quick fix that adds the `use` for a name defined elsewhere
- **`Oxeon.toml`**: problems as you type, completion of tables, keys, capabilities and features, and docs on hover
- **Highlighting in Markdown:** code blocks fenced with ` ```oxeon ` (or ` ```ox `) are highlighted as Oxeon in the Markdown editor
- **Snippets** for Bevy mods: `plugin`, `system`, `component`, `resource`, `message`, plus common Rust constructs
- **Oxeon: Show Syntax Tree**, a live view of the parsed syntax tree beside your file
- A **status bar item** showing whether the language server is running

## Language server

The editor features beyond highlighting and snippets come from the `oxeon-lsp` language server. The extension finds it in this order:

1. The `oxeon.server.path` setting
2. The server bundled with the extension. Platform-specific builds (Linux, Windows, macOS) include it, so no setup is needed.
3. `oxeon-lsp` on your `PATH`. On platforms without a bundled server, install it from source:

   ```sh
   cargo install --git https://github.com/kcuwashere/oxeon oxeon-lsp
   ```

## Settings

| Setting | Description |
|---|---|
| `oxeon.server.path` | Path to the `oxeon-lsp` executable. Relative paths resolve against the workspace folder. |
| `oxeon.server.extraEnv` | Extra environment variables for the server |
| `oxeon.cli.path` | The `oxeon` command, for **Run**, **Check** and **Run test** (install it with `cargo install oxeon-cli`) |
| `oxeon.trace.server` | Log LSP messages to the output panel (`off`, `messages`, `verbose`) |

## Commands

- **Oxeon: Restart Language Server**
- **Oxeon: Show Syntax Tree**
- **Oxeon: Show Language Server Output**
- **Oxeon: Run Package**, **Oxeon: Check Package** and **Oxeon: Test Package**: `oxeon run`, `oxeon check` and `oxeon test` in a terminal, in the workspace's (first) folder

## Status

This extension is a preview, and Oxeon itself is in early development. A package's files are checked together, and a mod is checked against the game's types: from the game's Rust source when the mod is inside the game's crate, or from a bindings file the game writes.

## Development

```sh
npm ci
npm run build        # bundle the extension into out/
npm test             # grammar tests
npm run test:e2e     # end-to-end tests in a real VS Code (opens a window; use xvfb-run in CI)
npm run package      # .vsix for this platform with oxeon-lsp bundled, in dist/
npm run package:universal   # .vsix without a bundled server
```

The grammar is generated: edit `scripts/gen-grammar.py`, then run `npm run grammar`.

To try local changes, open this folder in VS Code and press F5, or install a packaged build with `code --install-extension dist/<file>.vsix`.

### Releasing

1. Update `version` in `package.json` and add a section to `CHANGELOG.md`. A Marketplace version can't be published twice.
2. On GitHub, run **Actions → Release VS Code extension → Run workflow**. It tests and builds every package, then publishes them to the Visual Studio Marketplace (Trusted Publishing, no secret) and Open VSX (the `OVSX_PAT` secret).

One-time setup is described at the top of `.github/workflows/release-vscode.yml`.

