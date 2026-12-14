# Differences from Rust

> What works differently from Rust, and what Rust has that Oxeon doesn't have yet.

Oxeon is meant to be Rust: code that compiles in Oxeon should mean the same thing in Rust. It doesn't have all of Rust yet, though. This page lists the gaps, so that someone who knows Rust can find out what to avoid. Most of them are planned (see the [roadmap](https://github.com/kcuwashere/oxeon/blob/main/docs/ROADMAP.md)).

When a function uses something the compiler can't turn into WebAssembly yet, `oxeon check` says so in a note: "`main` isn't compiled to WebAssembly yet: it calls the macro `m!`". The rest of the program still compiles, but calling that function fails.

## Different on purpose

- **No FFI, and raw pointers only as far as their address.** Everything a program can do goes through the sandbox. `v.as_ptr()`, `s.as_ptr()` and `std::ptr::null()` give a `*const T` (or `*mut T`) whose address a program can read (`p as usize`), compare and print, which is what a host extension's functions take; reading or writing through one (`unsafe { *p }`) isn't there.
- **The operating system only as far as it's granted.** A program has `std::env`, `std::io::stdin`, `std::fs`, the clocks, the network (`std::net::TcpStream`, `TcpListener` and `UdpSocket`), threads (`std::thread`) and other programs (`std::process::Command`) only when its `Oxeon.toml` (or `oxeon run`'s options) grants them. A program it runs gets a clean environment (a fixed `PATH` and the variables granted), not its parent's as in Rust ([Runtime capabilities](/docs/latest/capabilities/#the-operating-system-for-programs)). A mod reaches the outside only through the game (see [The sandbox](/book/the-sandbox/)).
- **Random numbers come from the host**, through `rand::random` and friends, which are always in scope.
- **Mods can name the game's types without importing them.** The game's exposed components, resources and messages, Bevy's math types and `Time` are in scope in every mod. A mod can also import them as a module of the game would (`use bevy::prelude::*;`, `use crate::Health;`), and then it compiles with rustc as part of the game too (see [Mods](/book/mods/#a-mod-is-rust-too)).

## Types

- There's no `&mut str`. `&str`, `String`, `format!` and the common methods work, Unicode's letters and case mappings included (see [Strings](/book/strings/)).
- **Slices have the common methods, not all.** `&[T]` and arrays have `Vec`'s reading methods, `sort`, `reverse`, `swap`, `split_at`, `windows`, `chunks`, `chunks_exact`, `concat` and `join`. An array's length must be a number or a constant, and `std::array::from_fn` takes it from the type written where the array goes (`let a: [u32; 4] = from_fn(..)`, a parameter's, a result's), not from how the array is used later. Large values that aren't alive at the same time share their room on the 1 MiB stack, as rustc's do, and a value is built where it goes (a struct's array field in the struct, a function's result in the caller's variable, `Box::new([0; N])` in the box), values that need dropping (holding a `String` or a `Vec`) included. Still, a function with several big values alive at once can overflow sooner than under rustc: keep big data in a `Vec` or a `Box`.
- **The collections are Rust's**, with simpler insides: `BTreeMap` and `BTreeSet` are sorted lists (adding moves later entries along) and `VecDeque` moves its values when you add or take at the front. A `HashMap`'s `{:?}` and iteration order are unspecified, as in Rust.
- **Components and resources hold plain data**: numbers, `bool`, `char`, `Entity`, structs and enums of those, and `Option`s of them. The game's own can hold `String`s and `Vec`s too, and so can a mod's own resources and components, which the host keeps between calls ([resources that own memory](/docs/latest/queries-and-resources/#resources-that-own-memory), [components that own memory](/docs/latest/queries-and-resources/#components-that-own-memory)); a mod's own messages and events can't yet (Bevy keeps them as their bytes, which would point into the mod's memory).

## Printing

- **`{}` and `{:?}` work as in Rust**, with `impl fmt::Display` and `impl fmt::Debug` (or `#[derive(Debug)]`) for your own types. As in Rust, `{:>10}` pads your own type's text only if its `fmt` uses `f.pad(..)` (or reads `f.width()`).

## Patterns and matching

Patterns work as in Rust: tuples, structs, enums, `ref`, `@` bindings, ranges, `|`, guards, `if let`, `while let` and `let else`. A `match` must cover every value (E0004), and so must a `let` (E0005).

## Structs and traits

- **`Drop` runs as in Rust, with a gap.** A closure in a `Box<dyn Fn>` doesn't drop what it captured. Collections drop their elements, a `Box<dyn Trait>` its value, and a panic drops what the functions it leaves hold, as in Rust.
- **`Clone` comes from `#[derive(Clone)]`.** `PartialEq`, `PartialOrd` and `Ord` can be derived or implemented by hand (`==` calls your `eq`, `<` your `partial_cmp`), and `Ord` gives `max`, `min` and `clamp`.
- **`impl Trait` works in arguments and returns** (`f: impl Fn(i32) -> i32`, `-> impl Iterator<Item = u32>`), as do blanket impls (`impl<T: A> B for T`), supertraits and bounds on associated types.

## Functions and closures

- **Closures are returned** as `impl Fn(..)` or `Box<dyn Fn(..)>`, and called straight from the call (`make_adder(2)(3)`).
- **`macro_rules!` isn't hygienic**: a `let` in a macro's expansion is seen by the code it's given, and the other way round.
- **No `async` or `.await`.**
- **`static`s are set on first use**, rather than when the program is built; nothing can tell the difference, as a `static`'s initializer is constant. Under a frame loop's arena they're set again after each frame, as what they held is freed. A mod's calls each start from fresh memory, so a mod refuses a `static` that changes (a `static mut`, or one holding an atomic, a `Mutex`, a `RefCell`, a `OnceLock`, ...) and `thread_local!`, which would reset after every call: it keeps state in a resource ([queries and resources](/docs/latest/queries-and-resources/#state-between-calls)). A `static mut` is used in `unsafe` code, as in Rust (using one outside it is E0133). There's no `&raw mut X` or `addr_of_mut!(X)` (raw pointers go only as far as their address), and a reference to a `static mut` (`&mut X`, `X.push(1)`) isn't warned about as rustc warns (`static_mut_refs`).

## Panics

`std::panic::catch_unwind` works (see the [Standard library](/docs/latest/standard-library/#panics)). Its payload is the message, a `&'static str` or a `String` as in Rust, and the message is logged too, as Rust's default hook prints it. `resume_unwind` logs it again (Rust's doesn't). `UnwindSafe` isn't checked, so `AssertUnwindSafe` is optional. `std::panic::set_hook` and `take_hook` work as Rust's: the hook is given each panic (`info.payload_as_str()`, `info.location()`, `{info}`), and the host doesn't show it then. Whatever the hook does, the panic still unwinds, and the host still decides what an uncaught one does (see [The sandbox](/book/the-sandbox/)).

## Lifetimes

Lifetimes in signatures (written, or elided by Rust's rules) decide what a call's result borrows and what a call may store through a `&mut` argument, a function's body is checked against them, and a borrow can't outlive its variable. `'a: 'b` bounds are followed; `T: 'a` and `for<'a>` are accepted without a check of their own.

## Iterators

Iterators work as in Rust, with the adapters and consumers (see [Closures and iterators](/book/closures-and-iterators/)), and their types have Rust's paths (`std::iter::Peekable<std::str::Chars<'a>>`, `std::slice::Iter<'_, T>`, `std::collections::hash_map::Keys`). One difference so far:

- `Map`, `Flatten` and the adapters that take closures have one type parameter more than Rust's (`Map<I, F, B>`). Name such an iterator as `impl Iterator<Item = T>` (or `Box<dyn Iterator<Item = T>>`), which works the same in both.

## Vec

`Vec` has Rust's methods for building and changing a list (`push`, `insert`, `remove`, `retain`, `extend`, `sort`, `sort_by_key`, `dedup`, `binary_search`, `drain`, `split_off`, `join` and more; see the [Standard library](/docs/latest/standard-library/)).
