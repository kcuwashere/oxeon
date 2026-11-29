# Roadmap

Milestones are ordered by dependency. M4 is the main differentiator, so a minimal version of it should come soon after M3 to test the design early.

## M0: Scaffold (done)

- [x] Cargo workspace with all crates
- [x] Diagnostics data model with plain rendering
- [x] logos lexer: keywords, literals, operators, nested comments, error recovery
- [x] `oxeon-runtime`: Wasmtime engine, fuel limits, NaN canonicalization
- [x] `OxeonPlugin`: `.ox` asset loader that compiles each mod on load
- [x] `oxeon` CLI: `lex`, `check`, `build`
- [x] Syntax examples for every feature (`examples/syntax`), checked by a lexing test

## M1: Parser

- [ ] AST for items, types, patterns, expressions and statements
- [ ] Recursive-descent parser for items; Pratt parsing for expressions
- [ ] Splitting `>>` when closing generics; attributes and doc comments
- [ ] Error recovery that keeps parsing and reports several errors
- [ ] Rich diagnostic rendering with source snippets
- [ ] `oxeon parse` CLI subcommand that dumps the AST
- [ ] Raw string literals in the lexer
- [ ] Every file in `examples/syntax` parses

## M2: Semantics

- [ ] Modules, `use` and name resolution
- [ ] Type inference and checking
- [ ] Traits, impls, generics, associated types
- [ ] MIR construction
- [ ] Borrow checker with non-lexical lifetimes
- [ ] Drop elaboration

## M3: Codegen

- [ ] MIR → WebAssembly: scalars, structs, enums, control flow, calls
- [ ] Monomorphization; `dyn Trait` vtables
- [ ] Panics as traps
- [ ] Reflection metadata in a custom section
- [ ] Inline WAT in `unsafe` blocks

## M4: Bevy bridge

- [ ] Generate Oxeon bindings from a `TypeRegistry`
- [ ] Batched copy of query data in and out of guest memory, converted through reflection
- [ ] Mod systems registered in Bevy schedules, with access derived from parameter types
- [ ] `Res`, `ResMut`, `Commands` and messages
- [ ] Per-mod capabilities and a fuel budget per frame
- [ ] A trapped mod is disabled without affecting the game

## M5: Mod features

- [ ] Hot reload with state carried over through reflection
- [ ] Mod-defined dynamic components
- [ ] `async`/`.await` with a `bevy_tasks` adapter
- [ ] Procedural macros compiled to WASM and run sandboxed
- [ ] Compile-time evaluation
- [ ] Component Model / WIT host interface

## M6: Tooling

- [ ] Language server (LSP)
- [ ] Formatter
- [ ] Test runner
- [ ] Mod packaging: manifest format and dependencies
- [ ] Deterministic execution profile
