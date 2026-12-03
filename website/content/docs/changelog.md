# Release notes and changelog

> What changed in each Oxeon release: the crates (oxeon, oxeon-compiler, oxeon-runtime, ...) and the VS Code extension.

Oxeon's crates share one version. The VS Code extension has its own; each release below says which extension version goes with it. Install a release with `cargo add oxeon@<version>` and `cargo install oxeon-cli --version <version>`.

## Unreleased

Merged, not yet released:

{{unreleased}}

## 0.0.13 (VS Code extension 0.0.12)

Programs that run for long: memory is given back (collections drop their elements, a free-list allocator for `fuel = "unlimited"`), `impl Trait` and `dyn Fn` work, the stack is 1 MiB, and reference programs 1 to 3 (`wc`, `grep`, a to-do list) give what rustc's builds give. Upgrade if your game loads mods compiled ahead of time (`.wasm`) from anyone you don't trust: this release includes three security fixes, marked below.

- The changelog's unreleased entries are files in `website/content/docs/changes/`, one per change, so pull requests don't conflict over them.
- `oxeon build <file> --wat` prints the module as WebAssembly text, and `OXEON_DEBUG_SKIPS=1` makes code generation say why it left out each function it couldn't compile, the library's included.
- Fuel follows the code that runs more closely: a long arm of an `if` charges when it runs, so the code after a loop is no longer charged on each of its turns (a typical program uses about a quarter less).
- `format!`, `print!` and `println!` make the whole text, however long its text and lists are (they were cut at 8 KiB of text, or 4,096 parts): what the host can't take in one message is made in the module.
- `{:?}` of text and of a `char` ignores the width and precision, as in Rust (`format!("{:>8?}", "a")` is `"a"`).
- `Vec::reserve`, `Vec::reserve_exact`, `String::reserve` and `String::reserve_exact`; `push_str` and `repeat` copy their text at once, so they cost much less fuel.
- `==` and `!=` between different types call your `impl PartialEq<U> for T` (`Meters(3.0) == Feet(9.84)`), as Rust's `PartialEq<Rhs>`; `os_str == "txt"` and `"txt" == os_str` work, as do `OsString` with `str`. A type with more than one `eq` gets the right one for each comparison.
- `Vec` drops its elements when it's dropped, and `truncate`, `clear`, `retain`, `dedup`, `resize`, `fill`, `drain` and `into_iter` drop exactly the elements they don't hand out, as in Rust; so do `VecDeque` and `BTreeMap`, which keep theirs in a `Vec`. A `Vec<String>` now gives its strings' memory back.
- `v[i] = x` and `*r = x` drop the old value first, as Rust does.
- `HashMap` and `HashSet` drop their entries when they're dropped, and `remove`, `clear`, `retain`, `entry` and `into_iter` drop what they don't keep or hand out, in Rust's order. A map gives back its slots when it's dropped and the old ones when it grows.
- A `let`'s temporaries are dropped at the end of the statement, as in Rust, not at the end of the block: `let n = cell.borrow().len();` no longer keeps the `RefCell` borrowed (a later `borrow_mut()` panicked). What Rust keeps as long as the variable (`let s = &make();`, `Some(&make())`, `&make()[..]`, through tuples, blocks, `if` and `match`, and a `ref` pattern's value) is kept too.
- Borrowing a `let`'s temporary past its statement (`let s = String::from("a").as_str();`) is an error, E0716, as in Rust.
- Type arguments on a type's path are the impl's: `W::<u8>::make()` makes a `W<u8>`, and `Vec::<u32>::with_capacity(4)` needs nothing else to know its type.
- `dyn Fn`, `dyn FnMut` and `dyn FnOnce` values are called, behind a `Box` or a reference: a returned one (`make_adder(2)(3)`), one in a `Vec` (`fs[i](x)`), a struct field (`(b.on_click)(..)`) or a `HashMap`. Before, `dyn Fn(A) -> R` lost its signature, and calling one didn't compile. A closure that doesn't fit the signature is an error.
- A `Box<dyn Trait>` (`Box<dyn Error>`, `Box<dyn Fn()>`) drops its value when it's dropped, and gives back its block. Before, neither happened: what it held stayed until the call ended. Printing a `Box<dyn Error>` no longer counts as moving it, so it's dropped afterwards too.
- `impl Trait` in a function's parameters (`fn show(x: impl Display)`, `f: impl Fn(i32) -> i32`, `items: impl Iterator<Item = u32>`, `&[impl AsRef<str>]`), in functions, methods and traits: each is a type parameter of its own, bounded by the trait, as in Rust. Before, such a function didn't compile.
- A closure passed as `&mut |x| ..` to a parameter `&mut F` with an `F: FnMut(u8)` bound takes the bound's parameter types.
- `impl Trait` in a function's return type (`-> impl Iterator<Item = u32>`, `-> impl Fn(i32) -> i32`, `-> impl Display`) is the type its body returns, as in Rust: iterator chains, closures (a returned `move |x| x + n` takes `i32` from the `Fn` bound) and one such function built on another. Before, such a function didn't compile.
- A `move` closure that changes what it captured keeps the change from call to call (`let mut inc = move || { c += 1; c };` gives 1, then 2). Before, each call changed a copy.
- The stack is 1 MiB, as Rust's is on wasm32 (it was 64 KiB, so a `[u64; 4096]` passed by value overflowed it). An overflow says `stack overflow: the calls go too deep, or their values are too big` instead of `out-of-bounds memory access`, and the stack is put back after any trap, so a mod's next call starts with all of it.
- Security: in the browser, a module whose allocator called the host while `format!` stored its text (a program out of memory, or a made-up `.wasm` mod on purpose) made the runtime panic, which stopped the game's own WebAssembly. The allocator now runs with the runtime's state released, as `catch_unwind`'s closure already did.
- Long-running programs: `fuel = "unlimited"` in `[sandbox]` (or `oxeon run --fuel unlimited`) runs a program until it's done, and gives it memory from a free-list allocator that reuses what's freed in any order and is kept from call to call. The host puts text in such a program's memory through the same allocator (`oxeon_alloc`), so it's freed too. `fuel = 0` is refused. `--stats` shows "unlimited". Mods always have the game's limits.
- **Breaking:** `oxeon_package::Sandbox::fuel` is an `Option<Fuel>` (`Fuel::Limit(n)` or `Fuel::Unlimited`).
- Memory is given back: a `Vec` or `String` frees its buffer when it's dropped, a `Box` its block, and a growing `Vec` grows where it is. Under the per-call arena that mods and programs use, the last block given out is reused, so a loop that allocates and drops stays in the same memory (before, a loop making a 64 KiB `Vec` each turn ran out of memory after a thousand turns).
- "ran out of fuel (it ran too long)" no longer says "the mod" when it's a program.
- `matches!(value, pattern)`, with `|` patterns, ranges and an `if` guard.
- A match guard sees the arm's variables without moving the value out of what's matched: when it fails, the next arm can still take it (before, `Err(e) if .. =>` followed by `Err(e) =>` was refused as a use of a moved value), and each value is dropped once.
- Borrows that can't reach a call's result no longer count as reaching it: a closure given to `find`, `filter` or `ok_or_else` (`F` isn't in the result's type), or something a `&mut self` method can't store (`find`'s closure, in the iterator). `Box<dyn Trait>` is `'static`, as in Rust: a `Result<_, Box<dyn Error>>` holds no borrow, and boxing a closure that borrows a local as a `dyn` is an error.
- A closure's parameters are known before its body is checked, so its patterns see through references: `.find(|(k, _)| ..)` on an iterator of `&(K, V)`.
- `u8`'s ASCII methods (`is_ascii_whitespace`, `to_ascii_uppercase`, ...), `String::from_utf8_lossy`, and more of `[T]`'s methods on slices (`starts_with`, `ends_with`, `split_first`, `sort_by`, `fill`, `rotate_left`, ...).
- Structs with slice or array fields (`struct P<'a> { bytes: &'a [u8] }`) compile.
- A directory granted for reading and writing (`fs = { read = ["data"], write = ["data"] }`) can be written: it was mapped in twice, and the read-only mapping was used.
- Reference program 3: `examples/programs/todo`, a to-do list kept in a JSON file, gives what the same program built by rustc gives, step by step, and leaves the same file (tested).
- `oxeon fmt` keeps the space in `&'a [u8]`, and puts a block's `{` on its own line after a condition whose last line is indented further than its statement, as rustfmt does.
- `std::path` (`Path`, `PathBuf`: `join`, `push`, `pop`, `parent`, `file_name`, `file_stem`, `extension`, `with_extension`, `starts_with`, `strip_prefix`, `display`, `exists`, `is_dir`, ...), `std::ffi::{OsStr, OsString}`, and `fs::read_dir` with `DirEntry` and `FileType`. `std::fs` takes any `AsRef<Path>`, as Rust's does. File errors say what a Rust program built for Linux says (`No such file or directory (os error 2)`).
- `AsRef` (`fn f<S: AsRef<str>>(s: S)`), and methods of generic bounds with arguments: `s.as_ref()` on `S: AsRef<str>` is a `&str`. Before, a method of a bound like `S: Tr<u8>` returned a type the compiler didn't know.
- `&PathBuf` where `&Path` is expected, and the same for any type that dereferences to the one expected (`Deref`), as Rust's deref coercion.
- Reference programs: `examples/programs/wc` and `grep` run with `oxeon run`, and give what the same programs built by rustc give (tested).
- `oxeon fmt` lays out `println!`, `write!`, `assert_eq!` and the other format macros as rustfmt does when their arguments don't fit on one line: the arguments after the format string together on one line.
- A module refused for a capability it uses says "the module", not "the mod", since programs are refused the same way.
- Fixed: a value read through a reference to a local (`*r` after `let r = &t;`) was taken to hold the reference's borrow of the local, so `fn f<T: Copy>(t: T) -> T { let r = &t; *r }` was refused with "cannot return a reference to `t`". It holds what the local holds, as in Rust; returning the reference itself, or a borrow the local holds, is still refused.
- Security: what a mod asks of the game was unbounded. Each command, message, resource and log a call records is kept by the game until the call returns, and the game copied its bytes for a few of the mod's instructions: a mod could spawn about a million entities in one call, and a mod compiled ahead of time (a `.wasm` asset) could have the game copy up to its whole memory (64 MiB) per message, enough to run the game out of memory in a frame. Now each costs fuel, 1,000 plus one per 4 bytes copied, and one call may record at most 100,000 of them, copying 16 MiB together (`RuntimeConfig::max_recorded_calls` and `max_recorded_bytes`); past either, the call fails before anything more is copied, and nothing it asked for is applied. Both runtimes, native and in the browser.
- **Breaking:** `RuntimeConfig` has two new fields, `max_recorded_calls` and `max_recorded_bytes` (a `RuntimeConfig { .., ..Default::default() }` is unaffected).
- A program that uses `std::fs` runs without a directory granted, as one that may read files but needn't (a `wc` reading its input): each file it tries is `PermissionDenied`, with a message saying how to grant a directory (`fs` in `[sandbox]`, or `--fs-read`/`--fs-write`). It used to be refused before it ran, with a message pointing at `--allow`, which doesn't grant directories. The clock is still refused up front.
- A mod is Rust too: it can import what it uses as a module of the game would (`use bevy::prelude::*;`, `use crate::Health;`, where `crate` is the game), and then it moves into the game unchanged. Every example game compiles its mod with rustc as one of its modules (`#[path = "..ox"] mod ..;`), and runs it that way with `--native` (`cargo run -p oxeon --example commands -- --native`); the tests check that both print the same. The example mods import what they use, and `messages.ox` declares its message as Bevy needs (`#[derive(Message)]`, `add_message`).
- Fixed: a method of an impl on a reference (`impl Q for &i32`, `impl L for &String`) got the reference itself as its `&self`, not a reference to it, and read the wrong memory: `(&x).q()` gave 0, and a generic call with `T = &String` read garbage. `fs::read_to_string(&path)` with a `String` path crashed with an out-of-bounds access through it. Called directly, by value or through a generic parameter, such methods now get what Rust gives them.
- `std::fs` takes any reference to a path, as Rust's `AsRef<Path>` does: `&str`, `String`, `&String`, `&&str`, ... (`fs::read_to_string(&name)`). Trait impls for every reference to a type that has the trait (`impl<T: Tr + ?Sized> Tr for &T`) work.
- Security: the layouts the game copies values by are checked once, when a mod loads, into a type (`oxeon_compiler::layout::Layouts`) that the code copying values takes, with views of bytes checked to be the right size: none of it can be handed unchecked layouts or bytes. This closes two gaps in the checks of a mod compiled ahead of time: two different layouts with one name (one was checked, the other used, and could contain itself), and layouts nesting wide, which made the game take forever to load the mod. Layouts with a field of an unknown type are refused too.
- **Breaking:** `ModType::value` takes the mod's `&Layouts` and returns an `Option` (`None` if the bytes are too few), and `ModTypes::layouts` returns `Option<&Layouts>`.

## 0.0.12 (VS Code extension 0.0.12)

- Security: a mod compiled ahead of time (a `.wasm` asset) is checked more closely, as its metadata can be made up. A layout that contains itself, or nests more than 16 deep, is refused when it loads (the game walked layouts recursively, and could overflow its stack). The rows a system's data takes are limited to what the mod's memory can hold before the game makes room for them (a made-up row size made it try to allocate gigabytes). A message renders to at most 1 MiB, however long a list the module says it holds (a made-up length kept the game rendering).
- `std::fs` for programs, in the directories granted with `fs = { read = [..], write = [..] }` (or `--fs-read`, `--fs-write`): `read_to_string`, `read`, `write`, `create_dir_all`, `remove_file`, `rename`, `metadata`, `File`, `OpenOptions`, and `io::BufReader`/`BufWriter`. A path outside the granted directories is `PermissionDenied`.
- Programs reach the operating system through WASI, each part granted in `[sandbox]` (`allow = ["args", "stdin", "clock"]`, `env = ["HOME"]`) or by `oxeon run`'s options (`--allow`, `--env`, and the program's arguments after `--`): `std::env::args`, `var` and `vars`, `std::io::stdin()` (with `lines()` and `read_line`), `stdout()` and `stderr()`, and `std::time::Instant` and `SystemTime`. A program that uses what it isn't granted is refused before it runs, naming what it needs. Built executables keep their grants. A mod can't import the operating system at all.
- Fixed: a closure whose body never finishes (`catch_unwind(|| { panic!("boom"); })`) didn't compile; it returns `()` unless the rest of the function says otherwise, as Rust's never-type fallback gives it.
- A bound fixing an associated type to `Self::Item` (`chain`'s `U: IntoIterator<Item = Self::Item>`) decides the argument's types: `iter::once(1).chain(iter::empty())` infers `empty()`'s items.
- Fixed: `for x in v` on a `Vec<T>` by value didn't compile in generic code, and elsewhere gave references to the elements. It now moves them out through `into_iter`, and moves `v`, as in Rust.
- `write!` and `writeln!` into an `io::Write` (`Vec<u8>`, `Cursor`, a `W: Write`), giving an `io::Result<()>`, as in Rust.
- Byte-string literals: `b"hi\n"` is a `&[u8; 3]`, `br"raw"` too, and `\xNN` gives any byte.
- `[1, 2, 3].into_iter()` gives the elements themselves, as Rust 2021's arrays do.
- Trait bounds are checked on numbers, `bool`, `char` and text too, as in Rust: `"a5b".split(5)` is an error (`Pattern` isn't implemented for integers), while the operators the language gives numbers (`T: Add<Output = T>`) meet their bounds.
- `std::io`'s parts that need no operating system: `Read`, `Write` and `BufRead` with Rust's provided methods (`read_to_string`, `read_line`, `lines`, `write_all`, ...), `Cursor`, `Write` for `Vec<u8>`, and `io::Error` with `ErrorKind` and `io::Result`.
- Closures and functions as patterns in `str`'s searches (`s.split(|c: char| c == ',')`, `s.trim_matches(char::is_numeric)`), and `&[char]` (any of those characters). Calling a closure through a reference, and references to values of no size (a function item), compile.
- Collections: `BTreeMap` and `BTreeSet` (in key order, with `entry`), `VecDeque`, `BinaryHeap`; `HashSet`'s `union`, `intersection`, `difference`, `symmetric_difference`, `is_subset`, `is_superset`, `is_disjoint` and `extend`.
- `IntoIterator`, as in Rust: `extend`, `zip`, `chain`, `flatten` and `flat_map` take collections and `Option`s (`v.extend(vec![3, 4])`, `vec![vec![1], vec![2]].into_iter().flatten()`), as does `HashMap::extend`. The type checker follows an associated type's own bounds (`I::IntoIter`'s items are `I::Item`s), and prefers a type's own impl's associated types to a blanket impl's.
- `Deref` and `DerefMut`: `*x` on a type that implements them, and methods and fields through them, as in Rust (`String` derefs to `str`, `Vec<T>` to `[T]`).
- `std::rc::Rc`, `std::sync::Arc`, `std::cell::Cell` and `RefCell` (with its `Ref`/`RefMut` guards and Rust's panics for conflicting borrows).
- Iterators: `unzip`, `cycle`, `rposition`, `eq` and `ne`. A method's `where Self: Iterator<Item = (A, B)>` decides `A` and `B` at a call, as in Rust.
- `Default`, as in Rust: `T::default()`, `Default::default()`, `Cfg::default()` for types that derive it (each field's default, or an enum's `#[default]` variant), implement it, or have a built-in one (numbers, `String`, `Vec`, `Option`, tuples, ...); `unwrap_or_default` on `Option` and `Result`.
- `std::mem::swap`, `take`, `replace`, `size_of` and `align_of`; `std::cmp::Reverse`; `std::convert::identity`.
- `std::time::Duration`, with Rust's methods and operators, printed as Rust prints it (`1.5s`).
- Bevy's `Result`: with `use bevy::prelude::*`, a system can return `Result` (`Result<(), BevyError>`), and `?` and `into()` turn any error or text into a `BevyError`, whose message the game gets. Type aliases' parameters can have defaults (`type Result<T = (), E = BevyError> = ..`).
- `std::error::Error` and `Box<dyn Error>`, as in Rust: `?` converts any error into a `Box<dyn Error>`, `into()` turns text into one (`Err("negative".into())`), and `{}`, `{:?}` and `to_string()` show the error it holds. `fn main() -> Result<(), Box<dyn Error>>` works. The library's errors implement `Error`, with Rust's messages (`invalid digit found in string`).
- `ParseIntError` and `ParseFloatError` are structs with a `kind`, as Rust's: `{:?}` prints `ParseIntError { kind: InvalidDigit }` (it printed `InvalidDigit`), and `e.kind()` says what was wrong.
- A call's arguments are expected to fit what the call is expected to give, where that holds a `dyn` pointer, as in Rust: `Err(Box::new(e))` where a `Result<_, Box<dyn Error>>` is expected coerces.
- Let chains, as in Rust 2024: `if let Some(x) = a && x > 0 && let Ok(y) = f(x) { .. }`, and the same in `while`, compile. They were accepted before, but a function using one wasn't compiled.
- A caught panic's payload is its message, as in Rust: `catch_unwind(..)`'s `Err` holds a `&'static str` for `panic!("boom")`, `unwrap` on `None` or dividing by zero, and a `String` for a message with arguments, so `payload.downcast_ref::<&str>()` / `::<String>()` read it. `resume_unwind` panics again with it.
- `std::any`: every type is `Any`, as in Rust, so a `Box<dyn Any>` or `&dyn Any` holds a value of any type, and `downcast_ref::<T>()`, `downcast_mut` and `is::<T>()` give it back. `TypeId::of::<T>()` and `value.type_id()` tell types apart.
- `impl dyn Trait { .. }`: methods on a trait object, which can call the trait's methods through it.
- Blanket impls: `impl<T: Display> Shout for T { .. }` gives `shout` to every type that meets the bound (`5.shout()`, `"hi".shout()`, your own types), the trait's default methods included, and those types meet `S: Shout` bounds. A type's own impl beside a blanket one is the one called, as in Rust.
- `mul_add` rounds once, as Rust's does (a software fused multiply-add, the same bits as Rust's `libm`), for `f32` and `f64`.
- Fixed: `sin`, `cos` and `tan` of arguments above about 1.6 million radians were wrong (`cos(1e22)` gave `-5.3e76`); they're now reduced as Rust's are, with the same results.
- Mods compiled ahead of time: `oxeon build mod.ox --bindings oxeon-bindings.ox` writes a module whose `oxeon` custom section holds what the game needs to run it, and the plugin loads `.wasm` mods as it loads `.ox` ones, without compiling them. A module compiled against other bindings, or with inconsistent metadata, is refused.
- `#[track_caller]`: a panic in `unwrap`, `expect`, `unwrap_err` or `expect_err` says where it was called (`panicked at src/main.ox:4:13: ..`), and so does one in a program's own `#[track_caller]` function, through the ones it calls.
- `rev()` on `step_by` (of an iterator that knows its length, as in Rust) and on `peekable`: `(0..10).step_by(3).rev()` is 9, 6, 3, 0.
- Widths and precisions from arguments in format strings: `{:1$}`, `{:w$}`, `{:.p$}` and `{:.*}` (which takes the precision, then the value, as in Rust), for numbers, text, `char` and `bool`.
- Open-ended ranges are iterators: `for i in 5..`, `(1..).take(3)`, `(0u64..).step_by(2)`. Past the type's largest value it wraps, as all integer arithmetic does.
- Lifetime bounds: `fn f<'a: 'b, 'b>(a: &'a str, b: &'b str) -> &'b str { a }` (or `where 'a: 'b`) compiles, as in Rust, and a caller's borrow passed for `'a` then lasts as long as the result.
- Parse errors at the mistake: a missing `;` at a line's end is reported right after the expression, with a fix that adds it; an unclosed `{` points at the brace, and at a `}` whose indentation suggests where one is missing; a mismatched closing delimiter points at where it was opened.
- New errors, as in Rust: an unknown method on text (`"a".foo()`, as on numbers and collections already), calling what isn't a function (E0618), an integer literal out of its type's range (`let d: u8 = 300;`, `overflowing_literals`), and an `if` without `else` used as a value (E0317).
- Fixes for common mistakes, which the editor offers as quick fixes: `.to_string()` for text where a `String` is expected, `&` for a `String` where a `&str` is, `2.0` for `2` where a float is, `.clone()` where a value was moved before it's used, and the missing arms of a `match` (as `todo!()`). A moved value's advice no longer says to derive `Copy` on types that can't.
- Errors point at their cause: a mismatched type at the annotation, the return type, the parameter, the field or the first `if` branch that said which type; a wrong number of arguments at the function's definition (and only that error, not one per argument); a borrow conflict at where the borrow is used later too.
- Borrow errors aren't hidden any more: every function that type-checked is borrow-checked, whatever errors other functions have, and so is a function using something the file doesn't define (a game's name in a mod). Formatting macros borrow their arguments, so a moved value printed is "borrow of moved value", as in Rust.
- Lifetimes in signatures: what a call returns borrows only what its signature's lifetimes (written, or elided by Rust's rules) say, so `fn first_word(s: &str) -> &str { s.split(' ').next().unwrap_or("") }` compiles. A borrow can't outlive its variable (E0597), stored through a `&mut` argument (`v.push(&s)`) too. A function's body is checked against its lifetimes (returning a parameter the return type's lifetime doesn't name is an error), and a result with nothing to borrow from is E0106.
- `let x;` then `x = ..` once: the first assignment initializes it, without `mut`. Fixed: it was "cannot assign twice". Using it before it's assigned on every path is E0381.
- A mod's paths into Bevy reach the game's types: `use bevy::prelude::Health;` and `bevy::math::Vec3::ZERO` work as the bare names do. Before, an explicit import made the type unknown.
- Supertraits: `trait Greeter: Named`, with `Named`'s methods through a `T: Greeter` bound and in `Greeter`'s default methods, and an error for an impl of `Greeter` without one of `Named`. `DoubleEndedIterator` and `ExactSizeIterator` are subtraits of `Iterator`, as in Rust.
- `x.into()` through a bound in generic code (`T: Into<i64>`, `where I::Item: Into<i64>`) compiles: each use calls the target's `from` for its type. An `impl From<C> for i64` satisfies `C: Into<i64>`.
- Bounds on associated types, in their trait (`type Unit: Display;`) and in `where` clauses (`where I::Item: Named`), and `<I as Iterator>::Item`.
- Faster compiles: the standard library is resolved and type-checked once per process instead of with every program (each of its functions the first time a program uses it), so a small program compiles more than three times as fast (2.2 ms instead of 8 ms in one measurement). The first compile in a process is no slower.
- A program's own items may have the names of the standard library's (`String`, `drop`, `Range`, ...): they shadow the library's, as Rust's prelude names are shadowed, where they used to be an error. The library is now a crate of its own.
- The compiler finds what it needs in the standard library by `#[lang = ".."]` attributes on the library's items, and its built-in functions by `#[intrinsic]` declarations, not by their names. A program can't take one over: marking its own item with a lang item the library has is an error.
- A function outside a trait without a body (`fn f();`) is an error, as in Rust; it used to be accepted.
- `Drop`: `impl Drop for T` runs where Rust runs it: at the end of a value's scope (in reverse order, then its fields'), not after it's moved (drop flags decide for a value moved on some paths only), when it's reassigned, at `break`, `continue`, `return` and `?`, and for temporaries at the end of their statement; through `Box`, enums and tuples, recursive types included. `drop(x)`, `std::mem::forget`, `std::ptr::drop_in_place` and `std::ops::Drop`. What's left of a value moved out of in part is dropped too, field by field. Rust's errors: E0040 (`x.drop()`), E0184 (`Copy` and `Drop`), E0366 and E0367 (`Drop` impls for some instances, or with extra bounds), E0509 (moving out of a `Drop` type). Not yet: drops on a panic, and collections dropping their elements.
- Fixed: `ref x` and `ref mut x` in patterns bound a copy of the value instead of a reference to it.
- Text: `str`'s searches take a pattern, as Rust's `Pattern` (a `char`, a `&str` or a `&String`): `split`, `find`, `contains`, `starts_with`, `ends_with` and `replace`, and the new `rfind`, `split_terminator`, `splitn`, `split_once`, `rsplit_once`, `strip_prefix`, `strip_suffix`, `trim_matches` (and `_start_`/`_end_`), `matches`, `match_indices` and `replacen`. Also `char_indices`, `is_char_boundary`, `as_bytes`, `get(range)` and `eq_ignore_ascii_case`; `String`'s `insert`, `insert_str`, `remove`, `retain`, `split_off`, `replace_range`, `into_bytes` and `from_utf8`; and `write!` into a `String` (`fmt::Write`). Fixed: `lines()` gave an empty last line for text ending in `\n`, and kept a `\r` before it.
- Faster compiles: a small mod compiles in about 6.6 ms again, against 11.5 ms in 0.0.11. Code generation only prepares the prelude's functions the program uses (the type checker checked), the borrow checker's MIR context is reused, the compiler's hash tables use a fast hash, and the resolver indexes names without a map per position.
- `Vec` and slices: `drain` (with any range), `split_off`, `resize`, `resize_with`, `extend_from_slice`, `fill`, `fill_with`, `rotate_left`, `rotate_right`, `retain_mut`, `dedup_by_key`, `chunks_exact`, `starts_with`, `ends_with`, `repeat`, `split_first`, `split_last`, `copy_from_slice`, `binary_search_by` and `_by_key`, and `concat` and `join` (`["a", "b"].join(", ")`).
- Ranges are values however they're written: `..2`, `1..`, `..=2` and `..` are `std::ops`' `RangeTo`, `RangeFrom`, `RangeToInclusive` and `RangeFull`, and `RangeBounds<usize>` takes any of them (`fn f<R: RangeBounds<usize>>(r: R)`).
- Trait impls for references to the prelude's types (`impl Shout for &str`), with method calls on them.
- Fixed: a method's `where` bound on its impl's parameter (`fn concat(&self) where T: Concat`) was required by calls of the impl's other methods too.

## 0.0.11 (VS Code extension 0.0.11)

- **Mod systems are Bevy systems** (**breaking**). Each is built at runtime with the data its parameters use as its access, so Bevy runs it in parallel with every system whose data it doesn't conflict with: the game's, other mods', and its own mod's. They follow Bevy's rules for order: systems with no order between them may run in either order, where before they ran in the order they were added. A mod whose systems depend on each other orders them with `.chain()`, `before` or `after`. Their commands and messages are applied at the next sync point, all together, as Bevy applies commands; writes to components and resources take effect when the system returns; a failed call still changes nothing. Mod systems can be in `PreUpdate`, `PostUpdate`, `FixedUpdate` and `Last` too, and are in the `ModSystems` set, which a game orders against its own systems. `Startup` systems run when the mod loads. Each mod keeps a pool of instances, so two of its systems can run at once. `ModStatus` is up to date as soon as a failure happens, even after a mod's panic stopped the frame: its `get` and `iter` return copies (`ModHealth`) instead of references.
- Mod systems are faster: a system moving 1,000 entities takes about 160 µs a frame, against 480 µs in 0.0.10. Changed fields are written straight into the game's components, and nothing is copied per row. Compiling is slower: 11.5 ms for a small mod against 6.6 ms in 0.0.10, because this release's standard library additions made the prelude half as big again. Resolving the prelude once is next.
- `OxeonPlugin::instances_per_mod` (4 by default) caps how many instances a mod has for its systems that run at the same time, and so its memory: each instance may use up to `max_memory_bytes`. A call that finds them all busy waits for one.
- A fuel budget per mod per frame: all of a mod's calls in a frame share `OxeonPlugin::fuel_per_frame` (100 million by default, ten calls' worth; `None` for no limit), on top of each call's own budget. A call that finds it used up runs out of fuel, with a message saying it was the frame's.
- `RuntimeConfig::call_time_limit`: a call that runs longer stops, however it spends its fuel (through Wasmtime's epoch interruption, checked about every 10 ms), and fails as the new `ModFailureKind::TimedOut` (`RuntimeError::TimedOut`). Off by default; native only. `ModInstance::refuel_with` gives a call less than its full budget.
- A warning for two systems of a mod that use the same component, resource or message, one of them changing it, with no order between them (``a` and `b` may run in either order: both use `Health` (`a` changes it)``), with the fix. Queries that can't match the same entities (`With<T>` and `Without<T>`) don't count, nor do `Startup` systems, which run one at a time.
- Rust's paths for the standard library: `std::vec::Vec`, `std::iter::Map`, `std::ops::Add`, `std::str::FromStr`, `core::option::Option`, `alloc::collections::HashMap` and the rest, from any module. A `std`, `core` or `alloc` path to something Oxeon doesn't have is now an error (E0432, `unresolved import `std::mem::swap``) instead of being accepted and failing later.
- `use` and structs and enums (with their derives) inside function bodies.
- `Option` and `Result` have the rest of Rust's methods: `expect`, `filter`, `or`, `xor`, `and`, `zip`, `flatten`, `as_ref`, `as_mut`, `replace`, `insert`, `get_or_insert(_with)`, `is_none_or`, `map_or_else`, `inspect`, `iter`, `into_iter` (and `for x in option`), `copied`, `cloned`, `transpose`; `Result`'s `is_ok_and`, `is_err_and`, `or_else`, `inspect_err` and `expect` (`message: {error:?}`). Only `unwrap_or_default` is missing.
- Iterators: `flat_map`, `flatten`, `scan`, `map_while`, `fuse`, `reduce`, `find_map`, `partition` and `is_sorted`; `std::iter::{once, empty, repeat, repeat_with, from_fn, successors}`; a `Vec`'s `iter_mut()` is an iterator (`for_each`, `rev`, `len`); ranges' `contains`, `is_empty`, `start` and `end`.
- Numbers: integers' `checked_*`, `saturating_*`, `overflowing_*` and `wrapping_*` arithmetic, `abs_diff`, `unsigned_abs`, `ilog2`, `ilog10`, `div_euclid`, `rem_euclid`, `next_power_of_two`, `to_le_bytes`/`to_be_bytes`/`to_ne_bytes` and `from_*_bytes`, and `from_str_radix`; floats' `total_cmp` and `mul_add`. `TryFrom` and `TryInto` between every two integer types (`u8::try_from(300)` is `Err(TryFromIntError(PosOverflow))`), and for your own types: `x.try_into()` uses the target's `TryFrom`.
- Fixed: the borrow checker missed borrows held inside a struct (an iterator from `v.iter()` or `v.iter_mut()`), so `v.push(..)` while one was alive wasn't refused.
- The prelude's types meet `Debug` and `Display` bounds: `fn show<T: Debug>(x: T)` takes a `String`, a `Vec` or an `Option`.
- The standard library page shows how much of Rust's `std` works, from a survey of everyday uses that the test suite checks.
- A package's settings file is `Oxeon.toml`, as Cargo's is `Cargo.toml`. `oxeon new` and `oxeon init` write it. An `oxeon.toml` (the old name) still works: `oxeon` and the language server warn to rename it, and a folder with both is an error.

## 0.0.10 (VS Code extension 0.0.10)

- Programs end as Rust programs do: `fn main() -> Result<(), E>` (an `Err` prints `Error: ` and its `Debug` text, with status 1) and `std::process::exit(code)`, in `oxeon run`, built executables and the book. In a mod, `exit` is a failure the game reports. Built executables print their output as it's printed, not when `main` returns.
- A mod's systems run in the order its `add_systems` calls give, as Bevy orders them (`(a, b).chain()`, `a.before(b)`, `a.after(b)`), and otherwise in the order they're added; before, they ran in the order they were written. An order with a cycle is a warning.
- What happens when a mod fails is the game's choice, and a failure never leaves the game half-changed. A failed call (a panic, an `Err`, running out of fuel or memory, a request the game can't carry out) changes nothing: everything it does is checked before any of it is applied. A failure also ends the mod's frame, so its later systems don't run on top of it, and what failed never runs again (no retries). The `ModFailurePolicy` resource (`OxeonPlugin { failure_policy, .. }`) decides: by default (`Strict`) a mod's panic **panics the game**, as a panic in its own Bevy systems would, with a `ModPanic` payload the game can catch with `catch_unwind` or see in a panic hook, to report it and save before it exits (Bevy can't run another frame after a system panics); any other failure disables the mod. `Always(Panic | DisableMod | DisableSystem)` and `Custom(handler)` choose otherwise. **Breaking:** `ModReport::Disabled` is now `ModReport::Failed(ModFailure)`, with the failure's kind (`Panic`, `Error`, `OutOfFuel`, `OutOfMemory`, `Trap`, `Host`) and the action taken. The `ModStatus` resource says how each mod is doing. Every failure is logged.
- `std::panic::catch_unwind`: a program or mod catches a panic in a closure, as in Rust (`Ok` of what it returns, or `Err` with a `Box<dyn Any + Send>`), and goes on; the panic's message is still logged. Running out of fuel or memory isn't caught. `resume_unwind` and `AssertUnwindSafe` too.
- Systems can return `Result<(), E>` and use `?`. An `Err` is reported to the game (`ModReport::Failed`, kind `Error`, with the error's `Display` text) and, like any failure, changes nothing: unlike in Bevy, what the system did before it is undone. A system without parameters that returns a `Result` can still be called from the mod's own code.
- Running out of memory says so, in Rust's words (`memory allocation of 100000000 bytes failed`), instead of "the program panicked"; `RuntimeError::OutOfMemory`.
- Faster compiles: the prelude is parsed once and kept for the compiles after it (a game's other mods, hot reloads, the playground), taking a small mod's compile from about 10 ms to 6.5 ms.
- `rev()` on any iterator that gives values from both ends: `v.iter().rev()`, `into_iter().rev()`, `s.chars().rev()`, `bytes()`, the adapters `map`, `filter`, `filter_map`, `copied`, `cloned`, `inspect`, `chain`, `enumerate`, `zip`, `take`, `skip` and `rev` of those, and your own types that implement `DoubleEndedIterator` (`next_back`). `rev()` on one that can't (`take_while`, your own iterator without `next_back`) is Rust's E0277.
- `ExactSizeIterator`: `len()` on ranges, a `Vec`'s iterators and the adapters that keep a known length.
- `collect()` into `Option<Vec<T>>` (`None` at the first `None`) and `Result<Vec<T>, E>` (the first `Err`), or `Option`/`Result` of any other `FromIterator`: `collect::<Result<Vec<_>, _>>()?`.
- `map[&key]` (and `map["text"]` for text keys): the value for a key, panicking with Rust's "no entry found for key" when it's missing. As in Rust, the key is a reference (`map[1]` is E0277) and the value can't be assigned through it (E0594).
- `collect()` into a `String` (from `char`s, `&str`s or `String`s), a `HashMap` (from pairs), a `HashSet`, or your own `FromIterator` type, as well as a `Vec`. `_` in a type is inferred (`Vec<_>`, `collect::<HashMap<_, _>>()`), and `collect()` with nothing saying what it makes is Rust's E0282.
- Functions as values: a function, method, trait method or tuple constructor goes where a closure goes (`fold(f64::MIN, f64::max)`, `map(i32::abs)`, `map(Shape::area)`, `map(Some)`, `map(ToString::to_string)`, `map(String::from)`, `map(Into::into)`). `fn` pointers (`fn(i32) -> i32`) hold functions and closures that capture nothing, in variables, struct fields and `Vec`s, and compare with `==`. Rust's errors for a function with the wrong signature (`E0593`, `E0631`).
- Float constants: `f64::MAX`, `MIN`, `MIN_POSITIVE`, `EPSILON`, `INFINITY`, `NEG_INFINITY`, `NAN` (and `f32`'s), and `std::f32::consts` / `std::f64::consts` (`PI`, `TAU`, `E`, ...).
- A `Formatter` knows its placeholder's spec (`width`, `precision`, `fill`, `align`, `alternate`, `sign_plus`), and `f.pad(text)` pads and cuts text as it says, so `{:>8}` works on your own types that use it.
- `Iterator::copied` and `cloned`.
- `assert!`, `assert_eq!` and `assert_ne!` (and the `debug_` forms), with Rust's messages: `assertion failed: x > 1`, or `assertion `left == right` failed` with both values as `{:?}`, and your own message after it.
- A `String` compares with text: `name == "bob"`, `"a" < name`, `assert_eq!(name, "bob")`.
- `HashMap` and `HashSet` (`std::collections`): `insert`, `get`, `get_mut`, `contains_key`, `remove`, `entry(..).or_insert(..)`, `retain`, `iter`, `keys`, `values` and more, `{:?}`, and lookups of `String` keys by `&str`. Keys hash by their fields; `#[derive(Hash)]` makes your own types keys, and a key that can't hash (a float, a struct without the derive) is an error.
- `for x in &v` over any type with `iter()` (and `&mut v` with `iter_mut()`, `v` with `into_iter()`), as Rust's `IntoIterator` does.
- `From` and `Into`: `impl From<A> for B` gives `B::from(a)` and `a.into()`, with several impls per type chosen by the argument's type; `?` converts errors with the function's error type's `From`, as in Rust. Rust's lossless number conversions (`i64::from(x)`, `let f: f64 = x.into();`), `String`'s, and `std::convert`. `Result::unwrap_err` and `expect_err`.
- Fixed: a value printed with your own `fmt` (`impl Display` or `impl Debug`) after an `Option`, an enum or a `Vec` in the same message garbled the message.
- `impl fmt::Display` and `impl fmt::Debug` for your own types: `{}`, `{:?}`, `format!` and `to_string()` use your `fmt`, which writes with `write!`, `writeln!` or `f.write_str`. `T: fmt::Display` bounds work in generic code.
- `impl PartialEq`, `PartialOrd` and `Ord` by hand: `==` and `!=` call your `eq`, and `<`, `<=`, `>` and `>=` your `partial_cmp` (also inside `sort`, `contains` and generic code).
- `std::cmp::Ordering`, with `reverse`, `then`, `then_with` and `is_lt` and friends; `cmp` and `partial_cmp` on numbers, text, tuples, `Vec`s and comparable types; `std::cmp::max` and `min`; `sort_by`, `sort_unstable_by` and `sort_unstable_by_key`; `Iterator::max_by`, `min_by`, `max_by_key` and `min_by_key`.
- `std::fmt` and `std::cmp` paths resolve (`use std::fmt;`, `fmt::Formatter`); other `std` paths stay another crate's names.
- Type aliases (`type Grid = Vec<Vec<u8>>;`, `type Res<T> = Result<T, String>;`).
- Fixed: in a single file (and in mods), `Option`, `Some`, `Ok`, `Vec` and the rest of Rust's prelude weren't known inside `mod` blocks.
- The book's programs run in the page: Run compiles and runs one in the browser, in the same sandbox as `oxeon run`, and the code can be edited first.
- Every mod on the [examples](/examples/) page comes with the Bevy game it runs in, in a Rust tab next to the mod: a Cargo example (`cargo run -p oxeon --example commands`) that the tests run.
- Fixed: in a mod with `use bevy::prelude::*;`, `sin`, `cos` and other float methods weren't compiled (the glob import of a crate the compiler doesn't know hid `f64` from the prelude's own code).
- `Transform::default()` in mods.
- `oxeon run` prints what a program prints as it prints it, not when the call ends.
- `oxeon run --frames N` and `--fps RATE` call a function again and again, like a game calls a system, so a program can animate in the terminal: each call gets the whole fuel budget and a fresh heap, a function that takes one more integer than the arguments given gets the frame number, and Ctrl-C stops between frames. Hosts can do the same with `ModInstance::set_log_sink`, which receives each logged message as it's logged.
- Slices, `&[T]` and `&mut [T]`: a function taking `&[T]` takes a `&Vec<T>` or an array; `&v[1..3]`, `&v[2..]`, `&v[..=1]` and `&s[1..3]` on text, with Rust's panics for bad ranges (and for text cut inside a character); `s[i]`, `for x in s`, slice patterns (`[first, .., last]`, `[head, rest @ ..]`), `{:?}`, `==` and `<` (also against an array: `s == &[1, 2]`), `to_vec`, `Vec`'s reading methods plus `sort`, `reverse`, `swap` and `iter_mut`, and `split_at`, `windows` and `chunks` (on `Vec`s too). Changing the elements through a `&[T]` is an error (E0596).
- Arrays' methods work on the array itself: `sort`, `reverse` and `swap` no longer copy it into a `Vec` and back.
- Faster compiles: the prelude's functions are type-checked only when the program uses them, and of a type the program has, only the methods it calls (and those code generation calls for it, like `next` in a `for` loop). Checking a small program's prelude takes under 2 ms; a whole compile takes about 9 ms with today's larger prelude, most of it parsing and resolving the prelude, which caching will remove.

## 0.0.9 (VS Code extension 0.0.9)

- Strings: string literals and `&str`, and `String` (`new`, `from`, `push_str`, `push`, `pop`, `+`, `+=`, ...), as UTF-8. A `&String` passes as a `&str`, and a `String` has `str`'s methods: `chars`, `bytes`, `split`, `split_whitespace`, `lines`, `find`, `contains`, `starts_with`, `ends_with`, `trim`, `to_uppercase`, `repeat`, `replace` and `parse` (integers, floats, `bool`). `char` has `to_digit`, `is_alphabetic` (ASCII for now) and their kind. Text compares with `==` and `<`, `match` compares it with string literals, and `{}`/`{:?}` print it.
- `format!`, filled in by the host into the mod's memory, and `to_string()` on numbers, `bool` and `char`.
- `{:?}` prints `Vec`s: `[1, 2, 3]`, with `{:#?}` over several lines.
- `Option::ok_or_else`.
- Fixed: a method taking `self` by value called through a reference (`x.abs()` with `x: &i32`) got the reference instead of the value.
- Arrays, `[T; N]`: `[a, b, c]` and `[x; N]` (with a number or constant `N`), `a[i]` with a bounds check, `for` over `a`, `&a` and `&mut a`, array patterns (`[first, .., last]`), `{:?}`, `==` and `<`, `clone`, `to_vec`, and `Vec`'s reading methods plus `sort`, `sort_by_key`, `reverse` and `swap`. A length that isn't a constant is an error (E0435).
- `{:?}` and `{:#?}` print enums with `#[derive(Debug)]`, and `Option` and `Result`, as Rust does: `Move { x: 2, y: -1 }`, `Some(4)`, `Err(true)`. `None::<u8>` and `Option::<u8>::None` take the written type.
- `#[derive(PartialEq)]`, `#[derive(PartialOrd)]` and `#[derive(Clone)]`: `==`, `!=`, `<`, `<=`, `>` and `>=` compare structs and enums field by field (an enum's variants in order), and `.clone()` copies a value and what it holds. `Option`, `Result`, tuples and `Vec` compare and clone when what they hold does, so `contains`, `sort` and `binary_search` work on them. Comparing or cloning a type without the derive is an error, as in Rust (E0369, E0599). `Vec::clone`; `Entity`, `Vec2`, `Vec3`, `Vec4` and `Quat` compare with `==`.
- `Vec`: `insert`, `remove`, `swap_remove`, `swap`, `truncate`, `reverse`, `retain`, `extend`, `append`, `contains`, `dedup`, `sort`, `sort_unstable`, `sort_by_key`, `binary_search`, `first_mut` and `last_mut`. Bad indices panic with Rust's messages.
- Closures inside generic functions compile, once for each instance of the function: closures whose parameters or captures have generic types (`|a: &T, b: &T| *a < *b`), and closures that call a generic closure they capture. Before, they were left out with a note.
- `print!` and `eprint!` no longer end the line; `println!` and `eprintln!` do.

## 0.0.8 (VS Code extension 0.0.8; its changes are in 0.0.9)

- Panics say why and where, in Rust's words: `panicked at src/main.ox:3:20: index out of bounds: the len is 0 but the index is 2`, `panicked: called `Option::unwrap()` on a `None` value`, `attempt to divide by zero`. `panic!`, `unreachable!`, `todo!` and `unimplemented!` take a format string. In `oxeon run`, standalone programs, and `ModReport::Disabled`, instead of WebAssembly's trap with a backtrace. A panic's message needs no capability.
- A `match` must cover every value, as in Rust: one that doesn't is an error (E0004) naming the patterns that aren't covered (`Shape::Circle(_)`, `101..=199`, `(false, false)`), and so is a `let` whose pattern might not match (E0005). Until now, a value no arm matched stopped the program at run time.
- [The Oxeon book](/book/): the language, packages, the sandbox and modding Bevy games, chapter by chapter. Every example in it is compiled and run by the tests.
- `Option` and `Result` are `Copy` when what they hold is, and a generic `T: Copy` is copied instead of moved, as in Rust.
- `&Box<T>` coerces to `&T` (deref coercion through a box), `for _ in 0..n` compiles, and closures take patterns as parameters (`.map(|(a, b)| a * b)`), also on a `zip`'s items.
- Quick fixes: "Add the missing fields" (`y: todo!()` for each) on a struct literal missing some, and "Add missing match arms" (`Enum::Variant => todo!(),`) on a `match` over an enum without a catch-all arm.
- The language server: **Run** and **Check** code lenses above a package's `main`, workspace symbol search, the call hierarchy (incoming and outgoing calls, across files), and a quick fix importing a name defined elsewhere in the program (`use crate::shapes::area;`).
- The language server analyzes a package (or a mod with `mod name;`) as a whole: errors in all its files as you type, and go to definition, references, implementations, rename and hover across files and dependencies, with unsaved changes.
- Iterators: the prelude's `Iterator` (implement `type Item` and `next`) with `map`, `filter`, `filter_map`, `enumerate`, `zip`, `chain`, `take`, `skip`, `step_by`, `take_while`, `skip_while`, `inspect`, `peekable`, `count`, `last`, `nth`, `fold`, `for_each`, `any`, `all`, `find`, `position`, `min`, `max`, `sum`, `product` and `collect`. `for` loops over any iterator. Ranges are values and iterators (`(1..=5).map(..).sum()`, `(0..n).rev()`), and `Vec` has `iter()` and `into_iter()`.
- Arithmetic and comparisons through references to numbers (`x % 2` with `x: &i32`) use the number, as in Rust; they used the reference.
- A bound fixing an associated type (`I: Iterator<Item = i32>`) is checked where the function is called (E0271). Calls through a bound of a generic trait (`S::sum(..)` with `S: Sum<A>`) and two impls of one trait for one type (`Sum<i32>` and `Sum<&i32>`) work.
- `Option::take`.
- Associated types: `type Item;` in traits, `type Item = T;` in impls, `Self::Item` and `T::Item` in generic code, and bounds fixing them (`T: Source<Item = u32>`), inline or in a `where` clause. A bound may name a generic parameter declared after it.
- The language server checks `oxeon.toml` as you type (unknown keys, package names, dependency folders, capabilities, sizes, experimental features), completes its tables, keys and values, and shows each key's docs on hover. In VS Code, for any `oxeon.toml`.
- Experimental features: `#![feature(name)]`, `experimental = [..]` in `[package]`, or `--experimental`. Items a prelude marks `#[unstable(feature = "..")]` (a game's, for its mods) need their feature (E0658); unknown features are errors (E0635). The language server reports both.
- In a package, the prelude is visible from every module and dependency.
- Standalone programs: in a package, `oxeon build` writes `target/<name>`, an executable that runs the program in its `[sandbox]` with nothing else installed (`--wasm` writes the module instead).
- Packages: `oxeon new` and `oxeon init` make one (`oxeon.toml`, `src/main.ox` or `src/lib.ox`), and `oxeon check`, `build`, `run` and `fmt` without a file work on it. Path dependencies (`[dependencies] name = { path = ".." }`) and workspaces (`[workspace] members = [..]`). In a package, unknown names are errors (E0425, E0412, E0433). `oxeon run file.ox` calls `main` when no function is given.
- Programs of several files: `mod name;` loads `name.ox` (or `name/mod.ox`) as in Rust, in `oxeon check`, `build` and `run`; errors point into the file they're about. In such a program, a path to an unknown crate is an error (E0433). `rand` is visible from every module, as a crate.
- More accurate float math: every function now gives exactly the results of Rust's `libm` crate (fdlibm's algorithms), except `exp2` and `cbrt`, within 1 ULP of it. `atanh` near ±1 was up to 169 ULP off (it used Rust's own shorter formula), and `powf` up to 732 ULP for extreme arguments.

## 0.0.7 (VS Code extension 0.0.8; its changes are in 0.0.9)

- Reflection for mods' own types: `oxeon::reflect::ModTypes`, with fields, types, offsets, docs and component ids, and values as `DynamicStruct`.
- Saving and loading mods' data by field name with serde (`oxeon::save`).
- Hot reloads keep data when a component's or resource's fields change; `#[oxeon(was = "old")]` follows a renamed field, and `add_mod_migration` rewrites values.
- A system that spawns an entity and stores its id in another component in the same run stores the real id; `Entity::PLACEHOLDER`.
- `vec![..]` elements coerce to an expected `Box<dyn Trait>`.
- Capabilities (`RuntimeConfig::capabilities`): logging, random numbers, commands, messages and resources can each be denied; a mod that uses a denied one is refused, naming it.
- `oxeon run` sandbox options (`--fuel`, `--max-memory`, `--seed`, `--allow`, `--deny`, `--stats`) and `oxeon.toml`.
- The formatter lays files out as rustfmt does: long lines break (one item per line, with trailing commas), short ones join, and the last argument of a call can overflow (`spawn((`). It's also much faster on large files.
- The language server reads the game's types from its Rust source (`expose_to_mods`, `expose_message_to_mods`, `add_mod_source`, with doc comments), without running the game.
- A component, resource or message a mod passes to the game must be exactly its type's size; anything else is an error naming both sizes. The code that copies mods' own components checks sizes itself, and stores them at their alignment.

## 0.0.6 (VS Code extension 0.0.8)

- A formatter: `oxeon fmt [--check]`, formatting in the language server, and format on save in VS Code (on by default).
- Deref coercion: `&arena` where `arena: Res<Arena>` passes as `&Arena`, and `&mut x` for a `ResMut`.
- Calling a method on a number of unknown type (`let x = 2.0; x.cos()`) is an error, as in Rust.
- `OxeonAppExt::add_mod_source`: a game gives mods its own Oxeon code.
- `ModReport::Loaded` carries the compiler's notes.
- `OxeonPlugin::restart_on_reload`.
- The playground: a general game API (shapes, numbers, outlines, keyboard, mouse, camera, sound), share links, and new examples.

## 0.0.5 (VS Code extension 0.0.7)

- Logging: `info!`, `warn!`, `error!`, `debug!`, `trace!`, `println!`, `eprintln!`, with Rust's format strings.
- Mods' own resources: `#[derive(Resource)]` with `init_resource` and `insert_resource`.
- Random numbers: `rand::random`, `random_range`, `random_bool`.
- Bevy's math types in every mod (`Vec2`, `Vec3`, `Vec4`, `Quat`), operators on your own types through `std::ops`, and the float math functions.
- Mods from source text (`LoadModSource`, `UnloadMod`) and `ModReport`.
- The [playground](/play/).

## 0.0.4 (VS Code extension 0.0.6)

- Traits: bounds, default methods and `&dyn Trait`. `Box<T>` and `Box<dyn Trait>`.
- The borrow checker. A heap, `Vec<T>` and `vec![..]`.
- Rust's methods on numbers. Components with struct fields (`Transform`).
- A browser backend for the runtime, with fuel counted by the compiler.
- Tab completion for the CLI.

## 0.0.3 (VS Code extension 0.0.5)

- Enums and `match`, generic structs and enums, `Option`, `Result` and `?`, closures, and monomorphization.
- Commands, `Entity` in queries, `With`/`Without`/`Changed`/`Added` filters, resources, messages, and components defined by mods.

## 0.0.2 (VS Code extension 0.0.4)

- The type checker and code generation: mods compile to WebAssembly and run in Bevy games.
- `oxeon run`. The language server: completion, rename, hover, inlay hints and more.

## 0.0.1

- The parser, the language server and the VS Code extension.
