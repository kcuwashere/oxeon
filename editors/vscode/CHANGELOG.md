# Changelog

## Unreleased

- Completion, rename, signature help, parameter-name inlay hints and semantic highlighting.
- Unused-variable warnings (shown faded) and quick fixes.
- Go to implementation and expand selection.

- Go to definition, find references and highlighting of other uses.
- Hover with the declaration and doc comments.
- Errors for duplicate definitions and misspelled variants or module paths, with "did you mean" suggestions.
- Code blocks fenced with ` ```oxeon ` or ` ```ox ` are highlighted as Oxeon in the Markdown editor.

## 0.0.2 (preview)

- The Visual Studio Marketplace now offers the builds with the language server bundled, for Linux (x64, Arm), Windows (x64) and macOS (Intel, Apple Silicon). In 0.0.1 it only offered the build without the server, so the extension couldn't start `oxeon-lsp` unless it was installed separately.

## 0.0.1 (preview)

First release.

- Syntax highlighting for `.ox` files, including inline WebAssembly text in `wat! { ... }` blocks
- Errors from the Oxeon parser as you type, through the `oxeon-lsp` language server
- Document outline, breadcrumbs and code folding
- Snippets for Bevy mods (`plugin`, `system`, `component`, `resource`, `message`) and common constructs
- **Oxeon: Show Syntax Tree**, a live syntax tree view
- Status bar item showing the language server's state
- Platform-specific builds with the language server bundled
