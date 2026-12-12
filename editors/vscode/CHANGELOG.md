# Changelog

## 0.0.14 (preview)

What 0.0.15's compiler knows, as you type.

- Games and mods: a game's exposed types, enums, messages, events and Bevy's built-ins (`expose_bevy_to_mods()`) come from its bindings, so completion, hover and errors know them; a package with `[game]` is checked as a game, and a mod package with its dependencies.
- Mods that observe events (`On<E>`, `app.add_observer`), and mods refuse `[extensions]` and system grants.
- For programs: `std::process::Command`, integer overflow panics as in Rust's debug builds, and host extensions (`[extensions]`, `ext::<name>`).

## 0.0.13 (preview)

What 0.0.14's compiler knows, as you type.

- **Run test** above each `#[test]` runs that test alone with `oxeon test`, and **Run tests** above a module runs its tests; **Oxeon: Test Package** runs them all.
- Go to type definition: from a variable, parameter or expression to its type's declaration, and to each type inside it (`Option<(Player, Enemy)>` offers `Player` and `Enemy`).
- A diagnostic's labels ("expected due to this", where a value was moved or borrowed) show as related information, in whichever file they are, and each error code links to its section of the error index.
- In a mod, completion leaves out what mods can't use (`std::fs`, `env`, `net`, `thread`, `process`, and a `Path`'s methods that look at the file system); a package with `kind = "mod"`, and a file with a game's bindings, gets a mod's errors.
- `Oxeon.toml`: completion and hover for `env`, `fs` and `net`, and git dependencies read from `oxeon`'s cache (a dependency not fetched yet is a warning).
- Faster: a text is analyzed once, however many requests ask about it (an edit and the requests after it take about 75 ms, where they took up to 1 s).
- For programs: threads (`std::thread`, `Mutex`, `RwLock`, `Condvar`, `Barrier`, channels, atomics), TCP and UDP sockets, `std::path`, `include_str!` and `include_bytes!`, and `#[cfg(test)]`.
- The language: `macro_rules!`, items declared in function bodies, `dyn Iterator`, `Cow`, types that hold themselves, statics, wide integers, and many more of `std`'s methods.

## 0.0.12 (preview)

What 0.0.12's compiler knows, as you type.

- Traits: blanket impls (`impl<T: Display> Shout for T`), supertraits, bounds on associated types, `impl dyn Trait`, and `Default`, `Deref`/`DerefMut` and `Drop` as in Rust.
- The standard library: `Rc`, `Arc`, `Cell`, `RefCell`, `Box<dyn Error>`, `std::any`, `std::io` (`Read`, `Write`, `BufRead`, `Cursor`, `write!` into a writer), `std::mem`, `Duration`, `BTreeMap`, `BTreeSet`, `VecDeque`, `BinaryHeap`, and more `Vec`, slice, `str` and iterator methods.
- For programs: `std::env`, `std::io::stdin`, `std::fs` and the clocks, and an error naming what a program uses that its `Oxeon.toml` doesn't grant.
- Lifetimes in signatures, lifetime bounds and `let x;` initialized later, checked as Rust checks them; borrow errors in every function that type-checks.
- Errors point at their cause, with quick fixes for common mistakes (`.to_string()`, `&`, `2.0`, `.clone()`, a missing `;`), and new errors as in Rust (unknown methods on text, E0618, integer literals out of range).
- Let chains, byte strings, open-ended ranges, `#[track_caller]` and widths from arguments in format strings.

## 0.0.11 (preview)

What 0.0.11's compiler knows, as you type.

- Rust's paths for the standard library (`std::collections::HashMap`, `std::iter::Map`, `core::option::Option`, ...), and an error for a `std` path to something Oxeon doesn't have (E0432). `use`, structs and enums inside function bodies.
- `Option` and `Result`: the rest of Rust's methods (`filter`, `zip`, `flatten`, `as_ref`, `get_or_insert_with`, `transpose`, `expect`, ...).
- Iterators: `flat_map`, `flatten`, `scan`, `map_while`, `fuse`, `reduce`, `find_map`, `partition`, `is_sorted`, `std::iter::{once, empty, repeat, from_fn, successors}`, and `iter_mut()`.
- Numbers: `checked_*`, `saturating_*`, `overflowing_*`, `from_str_radix`, byte conversions, `total_cmp`, `mul_add`, and `TryFrom`/`TryInto`.
- A warning for two systems of a mod that use the same data with no order between them, now that mod systems run in parallel.
- A package's settings file is `Oxeon.toml`, as Cargo's is `Cargo.toml`. The extension starts in a folder with one, checks it as you type, and still does both for an `oxeon.toml` (the old name), with a warning to rename it.

## 0.0.10 (preview)

What 0.0.10's compiler knows, as you type.

- Iterators: `rev()` on the adapters (`filter`, `enumerate`, `zip`, `chain`, ...), `len()` (`ExactSizeIterator`), and `collect()` into a `String`, `HashMap`, `HashSet`, `Option<Vec<T>>` or `Result<Vec<T>, E>`, with `_` in the type inferred. `rev()` on an iterator that can't go backwards and `collect()` with nothing saying what it makes are Rust's errors (E0277, E0282).
- Functions as values: `map(i32::abs)`, `map(Shape::area)`, `map(ToString::to_string)` and `fn` pointer types, with Rust's errors for a function of the wrong shape (E0593, E0631).
- `map[&key]` on a `HashMap`; a key that isn't a reference (E0277) and assigning through it (E0594) are errors.
- `std::panic::catch_unwind`, `std::process::exit`, and `main` and systems that return `Result` and use `?`.
- A warning when the order `add_systems` gives a mod's systems has a cycle.

## 0.0.9 (preview)

Formatting like rustfmt, packages analyzed as a whole, `oxeon.toml`, and the game's types from its Rust source.

- Strings, arrays, `format!`, and the new `Vec`, `str` and `char` methods are known as you type: completion, hover and their errors.
- `==` and `<` on a type without `#[derive(PartialEq)]` (`PartialOrd`), and `.clone()` without `#[derive(Clone)]`, are errors as you type, as in Rust.
- `{:?}` is checked for enums, `Option`, `Result`, arrays and `Vec`s, which can now be printed.
- Quick fixes that fill in a struct literal's missing fields and a `match`'s missing enum variants (with `todo!()`).
- **Run** and **Check** above a package's `main` (they run `oxeon run` / `oxeon check` in a terminal; `oxeon.cli.path` says where `oxeon` is), workspace symbol search (Ctrl+T), the call hierarchy, and a quick fix that imports a name defined elsewhere in the program.
- Packages are analyzed as a whole: errors in all their files, and go to definition, find references, rename and hover across files.
- `oxeon.toml`: problems as you type (unknown keys, package names, dependency folders, capabilities, sizes, experimental features), completion of tables, keys and values, and docs on hover. The extension starts in a folder with an `oxeon.toml`.
- Experimental features: using one that isn't enabled, or enabling one that doesn't exist, is an error as you type.
- `match` must cover every value (E0004), and so must `let` (E0005): errors as you type, naming what's missing.
- **Format Document** and format on save lay files out as rustfmt does: long lines break (one item per line, with trailing commas), short ones join, long method chains go one call per line, and a call's last argument can spill over onto the following lines (`spawn((`). It's much faster on large files.
- The game's types come from its Rust source: for a mod inside the game's crate, the language server reads the types the game exposes (and their docs) without the game having run, and updates as the Rust code changes. A bindings file the game wrote is used when it's newer.

## 0.0.8 (preview)

Formatting, and Rust's deref coercion.

- `&arena` where `arena: Res<Arena>` is accepted as `&Arena`, as in Rust (and `&mut x` for a `ResMut`), and calling a method on a number whose type isn't known yet (`let a = 2.0; a.cos()`) is an error, as in Rust.
- Formatting: **Format Document** (Shift+Alt+F) lays out `.ox` files in Rust's style, and **format on save is on for Oxeon files** by default (turn it off with `"[oxeon]": { "editor.formatOnSave": false }`). Only whitespace changes; a file with syntax errors is left alone.

## 0.0.7 (preview)

Logging, mods' own resources and random numbers.

- `info!`, `warn!`, `error!`, `debug!`, `trace!`, `println!` and `eprintln!` are checked as you type: the format string, placeholders without arguments, arguments without placeholders, and arguments that can't be printed (with a hint to add `#[derive(Debug)]`). Variables captured in the string (`"{x}"`) have hover, go to definition and rename.
- `App` is known in `plugin`: completion and docs for `add_systems`, `init_resource` and `insert_resource`, and a resource without `#[derive(Resource)]` (or without `#[derive(Default)]` for `init_resource`) is an error. `plugin` no longer gets an "isn't compiled" note.
- `rand::random`, `rand::random_range` and `rand::random_bool` are known, with their docs.
- Associated functions through generic bounds (`T::make(..)`) and turbofish on method calls (`app.init_resource::<T>()`) are typed.
- Bevy's math types (`Vec2`, `Vec3`, `Vec4`, `Quat`) are known everywhere, with glam's methods, constants and operators, and `Transform` has its methods.
- The float math functions (`sin`, `cos`, `atan2`, `exp`, `ln`, `powf`, ...) are known, with their docs.
- Operators on your own types are typed through their `std::ops` impls (`a + b`, `-a`, `a += b`), and a missing impl is an error.
## 0.0.6 (preview)

The editor knows more of the language: the borrow checker, traits, `Vec`, `Box` and Rust's methods on numbers.

- The game's bindings can include structs used as fields, such as `Transform`'s `Vec3` and `Quat`.
- `Box<T>` and `Box<dyn Trait>` are typed: `*b`, methods and fields through a box, and `if`/`match` branches that become a `Box<dyn Trait>`.
- Rust's methods on numbers (`count_ones`, `sqrt`, `round`, `min`, `to_bits`, ...) are known, with their docs, and `u8::MAX`-style limits have their type.
- `wat! { .. }` blocks are no longer highlighted as WebAssembly text: Oxeon reaches WebAssembly instructions through Rust's primitive methods instead.
- `vec![a, b]` and `vec![x; n]` are typed, and `vec![x; n]` with a value that isn't `Copy` is an error.
- Inlay hints no longer include hints from the built-in prelude.
- Borrow checker errors point at the value that's used, instead of the start of the file, in more cases.
- `Vec<T>`: its methods are known, `v[i]` and `for x in &v` are typed, and turbofish calls (`f::<T>()`) are checked.

- Borrow checking as you type: use after move, assigning to a variable that isn't `mut` (with a quick fix), changing something through a `&` reference, borrow conflicts (with non-lexical lifetimes) and returning references to locals.

- `&dyn Trait`: methods are found through trait objects, and using a type that doesn't implement the trait as one is an error.
- Traits: methods are found through bounds (`T: Shape`) and default methods, and a type that doesn't implement a bound's trait is an error with a hint.

## 0.0.5 (preview)

The editor knows what mods are compiled with:

- `Option`, `Result` and their methods, and Bevy's `Time`, `Entity`, `Commands` and `MessageWriter`, are known: hover shows them with their docs, completion offers them, and types are inferred through them (`let quarter: i32` from `half(x).unwrap_or(0)`).
- Closures: parameter types are inferred from where they're passed (`opt.map(|v| v + 1)`), and `Option`/`Result` methods that take closures (`map`, `and_then`, `unwrap_or_else`, ...) are known.
- The game's own types: a game using `OxeonPlugin { bindings_file: Some(..) }` writes `oxeon-bindings.ox`, which the editor reads from the mod's folder or a folder above it.
- Built-in and game names can't be renamed from a mod, and go to definition, references and highlights stay inside the file.

## 0.0.4 (preview)

Editor features from the type checker:

- Type checking: mismatched types, wrong argument counts and unknown or missing fields are reported as you type.
- Completion after `.`: fields and methods.
- Hover shows inferred types (`let total: u64`); type hints after variables without a written type.
- Go to definition, references and rename for fields and methods used with `.`.

## 0.0.3 (preview)

Editor features from name resolution:

- Go to definition, find references, highlighting of other uses, and go to implementation.
- Hover showing the declaration and doc comments.
- Completion of names in scope, members after `::`, keywords and primitive types.
- Rename that keeps shorthand fields (`Point { x }`) and imported aliases correct.
- Signature help, and parameter-name inlay hints at call sites.
- Semantic highlighting: parameters, variables, fields, constants and `mut` bindings are told apart.
- Errors for duplicate definitions and misspelled variants or module paths, with "did you mean" suggestions.
- Unused-variable warnings, shown faded, and quick fixes for them and for suggestions.
- Expand selection.
- Code blocks fenced with ` ```oxeon ` or ` ```ox ` are highlighted in the Markdown editor.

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
