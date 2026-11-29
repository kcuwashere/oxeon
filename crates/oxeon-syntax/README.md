# oxeon-syntax

The lexer, parser and syntax tree (AST) of [Oxeon](https://oxeon.dev).

```text
source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
```

This crate covers the first two arrows. `lex` turns source text into tokens, and `parse` turns it into a `SourceFile`. The parser recovers from errors, so it always returns a tree, along with diagnostics for what it couldn't parse. `visit` walks the tree.

The syntax is Rust's, so code written for Oxeon also parses as Rust.

This is an internal crate of the Oxeon compiler, and its API changes between releases without notice. Games should depend on [`oxeon`](https://crates.io/crates/oxeon) instead.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
