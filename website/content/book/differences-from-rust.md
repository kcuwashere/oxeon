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

- There's no `&mut str`, and `char`'s `is_alphabetic` and the like only know ASCII. `&str`, `String`, `format!` and the common methods work (see [Strings](/book/strings/)).
- **Slices have the common methods, not all.** `&[T]` and arrays have `Vec`'s reading methods, `sort`, `reverse`, `swap`, `split_at`, `windows` and `chunks`; not yet `concat`, `join` or `chunks_exact`. An array's length must be a number or a constant, at most 65,536.
- **`Vec`, `HashMap` and `HashSet` are the collections so far**: no `BTreeMap`, `VecDeque` or `BinaryHeap` yet. A map's `{:?}` and iteration order are unspecified, as in Rust.
- **Components and resources hold plain data**: numbers, `bool`, `char`, `Entity`, and structs of those. Enums and `Vec`s in components are planned.

## Printing

- **`{}` and `{:?}` work as in Rust**, with `impl fmt::Display` and `impl fmt::Debug` (or `#[derive(Debug)]`) for your own types. As in Rust, `{:>10}` pads your own type's text only if its `fmt` uses `f.pad(..)` (or reads `f.width()`).

## Patterns and matching

Patterns work as in Rust: tuples, structs, enums, `ref`, `@` bindings, ranges, `|`, guards, `if let`, `while let` and `let else`. A `match` must cover every value (E0004), and so must a `let` (E0005).

## Structs and traits

- **No struct update syntax** (`Point { x: 1.0, ..p }`).
- **No `Default::default()` or `T::default()` calls.** `#[derive(Default)]` is there for `init_resource`, which starts a resource at all zeros.
- **`Drop` runs as in Rust, with gaps.** A partly moved value's other fields aren't dropped, a panic doesn't run drops (as with `panic = "abort"`), and collections don't drop their elements yet.
- **`Clone` comes from `#[derive(Clone)]`.** `PartialEq`, `PartialOrd` and `Ord` can be derived or implemented by hand (`==` calls your `eq`, `<` your `partial_cmp`).
- **No supertraits** (`trait B: A`), blanket impls (`impl<T: A> B for T`), `impl Trait`, or bounds on associated types (`where T::Item: Copy`).

## Functions and closures

- **No returning closures.**
- **No `macro_rules!`**, `async` or `.await`.
- **No `static` items.** `const` works.

## Panics

`std::panic::catch_unwind` works (see the [Standard library](/docs/latest/standard-library/#panics)). Its payload is a `Box<dyn Any + Send>` that can't be downcast yet (`payload.downcast_ref::<&str>()`): the panic's message is logged instead. `UnwindSafe` isn't checked, so `AssertUnwindSafe` is optional. There's no `std::panic::set_hook`: the host decides what a panic does (see [The sandbox](/book/the-sandbox/)).

## Lifetimes

Lifetime annotations (`fn f<'a>(x: &'a T) -> &'a T`) are accepted but not yet used. Without them, references returned from functions or kept in structs are checked conservatively, so some code Rust accepts is refused.

## Iterators

Iterators work as in Rust, with most adapters and consumers (see [Closures and iterators](/book/closures-and-iterators/)). Missing so far:

- `IntoIterator`: `for` works on your own iterators and the standard collections, but `flat_map`, `flatten` and `from_iter` take iterators, so a `Vec` needs `.into_iter()` there.
- `unzip`, `cycle`, `eq`/`ne`, `rposition`, and `rev()` on `step_by` and `peekable`.
- `DoubleEndedIterator` and `ExactSizeIterator` aren't subtraits of `Iterator` (there are no supertraits yet), so a bound says each one it needs: `I: Iterator + DoubleEndedIterator`.

## Vec

`Vec` has Rust's methods for building and changing a list (`push`, `insert`, `remove`, `retain`, `extend`, `sort`, `sort_by_key`, `dedup`, `binary_search` and more; see the [Standard library](/docs/latest/standard-library/)). Missing so far: `drain`, `split_off`, and `join`.
