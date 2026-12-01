# Contributing to Oxeon

> How to set up the repository, where things live, how a language feature goes through the compiler, the checks a pull request has to pass, and how to keep the docs, examples and roadmap in step.

Thanks for helping. Bug reports, fixes, docs, examples and language features are all welcome. Most of Oxeon is ordinary Rust, and the language itself follows Rust's rules, so if you know Rust you know most of what you need.

## Where to start

- **A bug:** [open an issue](https://github.com/kcuwashere/oxeon/issues/new) with the smallest program or mod that shows it, what you expected, and what happened. For anything that escapes the sandbox, use the [security policy](https://github.com/kcuwashere/oxeon/blob/main/SECURITY.md) instead.
- **Something to work on:** the [roadmap](https://github.com/kcuwashere/oxeon/blob/main/docs/ROADMAP.md) lists what's planned, milestone by milestone, with the next item first. The [differences from Rust](https://oxeon.dev/book/differences-from-rust/) list what's missing from the language.
- **A larger change** (a new language feature, a new crate, a change to how mods run): open an issue first, so we can agree on the approach before you write it. The plans in [docs/](https://github.com/kcuwashere/oxeon/tree/main/docs) (`DESIGN.md`, `THREADS.md`, `STD.md`) say where things are meant to go.
- **Small fixes** (a typo, a wrong error message, a missing method): send a pull request directly.

## Setting up

You need Rust (the latest stable release) and its WebAssembly target:

```sh
rustup update stable
rustup target add wasm32-unknown-unknown
git clone https://github.com/kcuwashere/oxeon
cd oxeon
cargo test --workspace
```

That's enough for the compiler, the runtime, the Bevy plugin, the CLI and the language server. Some parts need more:

| To work on | You also need |
|---|---|
| The VS Code extension (`editors/vscode`) | Node.js 20 or later |
| The playground and the book's Run buttons (`playground/`) | Node.js, `wasm-opt` (Binaryen), and `wasm-bindgen-cli` at the version in `playground/Cargo.lock` |
| The tests that run in a JavaScript engine | `wasm-bindgen-cli` at the version in `Cargo.lock` |

Try things out with the CLI:

```sh
cargo run -p oxeon-cli -- run examples/syntax/09_const_eval.ox inline_const   # calls one function
cargo run -p oxeon-cli -- check my_program.ox
cargo run -p oxeon-cli -- mir my_program.ox     # the MIR the compiler builds
cargo run -p oxeon --example commands           # a Bevy game running a mod
```

## Where things live

| Path | What it is |
|---|---|
| `crates/oxeon-syntax` | Lexer, parser, AST, format strings, the formatter |
| `crates/oxeon-types` | Name resolution, the type checker, and the prelude: Oxeon's standard library, written in Oxeon (`prelude.rs`, `iter.ox`, `text.ox`, `libm.ox`, `std.ox`) |
| `crates/oxeon-mir` | Lowering to MIR, and the borrow checker |
| `crates/oxeon-codegen` | WebAssembly from MIR |
| `crates/oxeon-compiler` | The driver: source to a module, with what the host needs to know about it |
| `crates/oxeon-runtime` | The sandbox: Wasmtime natively, the browser's engine on the web; fuel, memory, capabilities, host calls |
| `crates/oxeon` | The Bevy plugin: loading mods, running their systems, hot reload, saving |
| `crates/oxeon-cli`, `crates/oxeon-package` | The `oxeon` command and `Oxeon.toml` |
| `crates/oxeon-lsp`, `editors/vscode` | The language server and the VS Code extension |
| `crates/oxeon-runner` | Runs a program as `oxeon run` does: the book's tests, and its Run buttons |
| `examples/` | The syntax examples on oxeon.dev/examples/ |
| `crates/oxeon/examples` | Bevy games, each with the mod it runs (`assets/mods/`) |
| `website/content/` | The book, the docs, the guide and the examples' text; `website/` is generated from it |
| `playground/` | oxeon.dev/play/ and the browser runner, a separate Cargo workspace |
| `docs/` | The design, the roadmap and the plans |

The compiler and the runtime don't depend on Bevy, so most work builds quickly. [Compiler architecture](https://oxeon.dev/docs/latest/compiler-architecture/) explains how the crates fit together.

## How a language feature goes through the compiler

Most language work touches the same stages in order. Take a new method on a type, or a new kind of expression:

1. **Syntax** (`oxeon-syntax`): only if the feature needs new syntax. Oxeon parses all of Rust's syntax already, so this is rare. Built-in macros like `vec!`, `format!` and `write!` are parsed here.
2. **Names** (`oxeon-types/src/resolve.rs`): what each name refers to.
3. **Types** (`oxeon-types/src/check.rs` and `check/`, a module per construct): inference and checking, with Rust's error messages. When the compiler treats something specially (a derived comparison, a method on an array), the checker records it in `TypeckResults` for the stages after it.
4. **The prelude** (`oxeon-types/src/*.ox`, `prelude.rs`): library code is Oxeon code, not compiler code, whenever it can be. A new method on `Vec` or `Option` is usually just Oxeon in the prelude, on a few intrinsics (`__alloc`, `__ref`, `__copy`, ...). The prelude is type-checked lazily, only for what a program uses, so code generation calling a prelude function the program doesn't name has to say so (see `check_used_prelude`).
5. **MIR** (`oxeon-mir/src/build.rs` and `build/`, a module per construct): lowering to a control-flow graph. The passes in `oxeon-mir/src/passes.rs` run on it: the borrow checker, then drop elaboration for code generation.
6. **WebAssembly** (`oxeon-codegen`): only for new kinds of values or instructions.

A function the compiler can't handle yet isn't an error: it's left out with a note ("`f` isn't compiled to WebAssembly yet: ..."), and the rest of the program runs. That keeps half-finished features from breaking programs. The note should say exactly what's missing.

## Checks

Before you open a pull request:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI also runs the tests on macOS and Windows, builds for `wasm32-unknown-unknown`, and runs the compiler's and runtime's unit tests in a JavaScript engine:

```sh
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --target wasm32-unknown-unknown -p oxeon-runtime -p oxeon-compiler --lib
```

For the VS Code extension, run `npm ci`, `npm run typecheck` and `npm test` in `editors/vscode`.

### Tests to write

- **A feature:** a program that uses it, compiled, run, and its output checked (see `crates/oxeon-compiler/tests/`, for example `slices.rs` and `traits_std.rs`). Test what goes wrong too: panics, with Rust's messages, and compile errors, with their exact text.
- **A mod feature:** a test in `crates/oxeon/tests/plugin.rs`, which runs mods in a headless Bevy app.
- **A bug fix:** a test that fails without the fix.

Errors follow rustc's wording and codes (`E0599`, `E0277`, ...) where Rust has an equivalent, with a `help` that says how to fix the problem.

### Tests that check the docs

The documentation is tested, so it can't drift from what the compiler does:

- Every code block marked `oxeon,program` in the book (`website/content/book/`) is compiled and run, and its output must match the `text,output` block after it (`crates/oxeon-runner/tests/book.rs`). Blocks marked `oxeon,fail` must fail with the error in the `text,error` block after them.
- The docs' code blocks are compiled against an example game (`crates/oxeon/tests/docs.rs`).
- Each example game runs its mod (`crates/oxeon/tests/examples.rs`). An example marked `works` in `website/content/examples.toml` must compile completely, and one marked `partial` must name each function that doesn't compile yet (`crates/oxeon-cli/tests/website_examples.rs`).

## Docs, examples and the roadmap

A change that people will notice comes with its docs, in the same pull request:

- **Docs:** the book (`website/content/book/`) and the reference (`website/content/docs/`). Say what works, and keep the "not yet" lists honest.
- **Changelog:** a line under "Unreleased" in `website/content/docs/changelog.md`.
- **Roadmap:** check off what you finished in `docs/ROADMAP.md`, and add what you found missing. Each milestone's open items are in the order they're planned: the home page shows the first one as "next".
- **Examples:** update the examples that use the feature, and their `works` text. A mod shown on the examples page needs the game it runs in (`crates/oxeon/examples/<name>.rs`).
- **The website:** pages under `website/` are generated. After changing `website/content/`, the roadmap or the examples, run `python3 scripts/build-website.py` and commit the result; CI fails when they're out of date.

`CLAUDE.md` has the same rules, for coding agents.

## Pull requests

- Open pull requests against `main`. Keep each to one change, and say what it does and why. If it depends on another open pull request, say which.
- Commit `Cargo.lock` (and `playground/Cargo.lock`) when dependencies change. New dependencies need a reason: the compiler and runtime aim to stay small and quick to build.
- CI has to pass. A maintainer reviews and merges.
- Code comments explain why, not what. Public items have doc comments.

Releases are made by maintainers ([docs/RELEASING.md](https://github.com/kcuwashere/oxeon/blob/main/docs/RELEASING.md)).

## License

Oxeon is dual-licensed under [MIT](https://github.com/kcuwashere/oxeon/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/kcuwashere/oxeon/blob/main/LICENSE-APACHE). Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Oxeon by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
