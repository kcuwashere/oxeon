# Syntax examples

One file per language feature. Together they show what Oxeon code is meant to look like, and they're the test input for the parser and later compiler stages.

**Status:** every file lexes and parses cleanly (see `crates/oxeon-syntax/tests/examples.rs`). Nothing here type-checks or runs yet.

| File | Covers |
|---|---|
| [01_basics.ox](01_basics.ox) | Bindings, functions, literals, control flow, loops and labels |
| [02_structs_enums.ox](02_structs_enums.ox) | Structs, tuple and unit structs, data-carrying enums, `impl` |
| [03_pattern_matching.ox](03_pattern_matching.ox) | `match`, guards, `@` bindings, ranges, slices, `if let`, `let else` |
| [04_traits_generics.ox](04_traits_generics.ox) | Traits, default methods, associated types, bounds, `impl Trait`, `dyn Trait` |
| [05_ownership.ox](05_ownership.ox) | Moves, borrows, lifetimes, `Drop` |
| [06_closures_iterators.ox](06_closures_iterators.ox) | Closures, `move`, `Fn` bounds, iterator chains |
| [07_error_handling.ox](07_error_handling.ox) | `Result`, `Option`, `?`, custom errors, panics |
| [08_modules.ox](08_modules.ox) | `mod`, `use`, visibility, file modules ([util.ox](util.ox)) |
| [09_const_eval.ox](09_const_eval.ox) | `const fn`, const blocks, const generics |
| [10_async.ox](10_async.ox) | `async fn`, `.await` on host operations, background tasks |
| [11_ecs.ox](11_ecs.ox) | Components, resources, messages, systems, queries, the mod entry point |
| [12_reflection.ox](12_reflection.ox) | Field access by name, `#[reflect_trait]` runtime trait queries |
| [13_macros.ox](13_macros.ox) | `macro_rules!`, sandboxed procedural macros (provisional) |
| [14_wasm_instructions.ox](14_wasm_instructions.ox) | WebAssembly instructions through Rust's primitive methods and `core::arch::wasm32` |

Files 01–12 use only the Rust-compatible core. The procedural macro in 13 and all of 14 use Oxeon-only extensions, so they would not compile as Rust.

Names such as `Health`, `Time` and `Transform` are not defined here. In a real mod they come from the host game's generated bindings. The `oxeon::assets`, `oxeon::net` and `oxeon::macros` paths are placeholders for the mod standard library.
