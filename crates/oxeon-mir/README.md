# oxeon-mir

The mid-level IR (MIR) of [Oxeon](https://oxeon.dev), and its borrow checker.

```text
source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
```

The MIR follows rustc's: each function body is a control-flow graph of basic blocks, with numbered locals and places like `(*_1).x`. Because control flow is explicit there, it's where the borrow checker runs, with non-lexical lifetimes and two-phase borrows like Rust's. It also checks moves and mutability. Code generation then reads the MIR.

Run `oxeon mir file.ox` (from [`oxeon-cli`](https://crates.io/crates/oxeon-cli)) to see the MIR of a file.

This is an internal crate of the Oxeon compiler, and its API changes between releases without notice. Games should depend on [`oxeon`](https://crates.io/crates/oxeon) instead.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
