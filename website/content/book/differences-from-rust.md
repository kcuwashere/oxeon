# Differences from Rust

> What works differently from Rust, and what Rust has that Oxeon doesn't have yet.

Oxeon is meant to be Rust: code that compiles in Oxeon should mean the same thing in Rust. It doesn't have all of Rust yet, though. This page lists the gaps, so that someone who knows Rust can find out what to avoid. Most of them are planned (see the [roadmap](https://github.com/kcuwashere/oxeon/blob/main/docs/ROADMAP.md)).

When a function uses something the compiler can't turn into WebAssembly yet, `oxeon check` says so in a note: "`main` isn't compiled to WebAssembly yet: it calls the macro `m!`". The rest of the program still compiles, but calling that function fails.

## Different on purpose

- **No `unsafe`, no raw pointers, no FFI.** Everything a program can do goes through the sandbox.
- **No standard library beyond the prelude.** There's no `std::fs`, `std::net`, `std::thread` or `std::time`. A program reaches the outside only through the host's capabilities (see [The sandbox](/book/the-sandbox/)).
- **Random numbers come from the host**, through `rand::random` and friends, which are always in scope.
- **Mods name the game's types without importing them.** The game's exposed components, resources and messages, Bevy's math types and `Time` are in scope in every mod.

## Types

- **No strings as values.** String literals appear only as format strings, in `println!("..")` and the other logging macros. `&str` and `String` variables, fields and parameters are planned.
- **No slices.** `&[T]` is planned. Arrays (`[T; N]`) work, with `Vec`'s reading methods and `sort`, `reverse` and `swap`, but not the rest of the slice methods (`windows`, `chunks`, `split_at`, ...). Their length must be a number or a constant, at most 65,536.
- **No `HashMap`, `HashSet` or other collections** besides `Vec`.
- **Components and resources hold plain data**: numbers, `bool`, `char`, `Entity`, and structs of those. Enums and `Vec`s in components are planned.

## Printing

- **`{}` needs a type the host knows how to show**: numbers, `bool`, `char` and the math types. `impl Display` for your own types isn't used yet; `{:?}` with `#[derive(Debug)]` works for structs, enums, `Option`, `Result`, tuples and `Entity`.
- Text values can't be printed, because there aren't any yet (see above).

## Patterns and matching

Patterns work as in Rust: tuples, structs, enums, `ref`, `@` bindings, ranges, `|`, guards, `if let`, `while let` and `let else`. A `match` must cover every value (E0004), and so must a `let` (E0005).

## Structs and traits

- **No struct update syntax** (`Point { x: 1.0, ..p }`).
- **No `Default::default()` or `T::default()` calls.** `#[derive(Default)]` is there for `init_resource`, which starts a resource at all zeros.
- **No `Drop`.** Values are freed, but no code runs when they are.
- **`PartialEq`, `PartialOrd` and `Clone` come from `#[derive(..)]`, not from impls you write.** `impl PartialEq for T` isn't used by `==` yet, and there's no `Ordering` or `cmp` (so no `sort_by`).
- **No supertraits** (`trait B: A`), blanket impls (`impl<T: A> B for T`), `impl Trait`, or bounds on associated types (`where T::Item: Copy`).
- **`?` doesn't convert errors with `From`.** The error types must match.

## Functions and closures

- **No function pointers** (`fn(i32) -> i32`) or functions as values. Pass a closure instead.
- **No returning closures.**
- **No `macro_rules!`**, `async` or `.await`.
- **No `static` items.** `const` works.

## Lifetimes

Lifetime annotations (`fn f<'a>(x: &'a T) -> &'a T`) are accepted but not yet used. Without them, references returned from functions or kept in structs are checked conservatively, so some code Rust accepts is refused.

## Iterators

Iterators work as in Rust, with most adapters and consumers (see [Closures and iterators](/book/closures-and-iterators/)). Missing so far:

- `cloned()` and `copied()`, so `v.iter().map(|x| *x)` is the way to get values.
- `rev()` on anything but ranges.
- `IntoIterator` for your own types (implementing `Iterator` is enough for `for`).
- `collect()` into anything but a `Vec`.

## Vec

`Vec` has Rust's methods for building and changing a list (`push`, `insert`, `remove`, `retain`, `extend`, `sort`, `sort_by_key`, `dedup`, `binary_search` and more; see the [Standard library](/docs/latest/standard-library/)). Missing so far: `sort_by` (it needs `Ordering`), `drain`, `split_off`, and the slice methods (`windows`, `chunks`, `join`).
