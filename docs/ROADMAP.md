# Roadmap

Milestones are ordered by dependency. Each starts with a one-line summary (the `>` line), which the home page of oxeon.dev shows with the milestone's progress and its first open item (so open items are listed in the order they're planned); `scripts/build-website.py` generates that from this file, so check items off here in the pull request that does them. M4 is the main differentiator, so a minimal version of it should come soon after M3 to test the design early.

## M0: Scaffold

> Workspace, lexer, sandboxed runtime, Bevy asset loading.

- [x] Cargo workspace with all crates
- [x] Diagnostics data model with plain rendering
- [x] logos lexer: keywords, literals, operators, nested comments, error recovery
- [x] `oxeon-runtime`: Wasmtime engine, fuel limits, NaN canonicalization
- [x] A web backend on the browser's WebAssembly engine (`js-sys`), with fuel metered by code generation and a declared memory maximum; the compiler's and runtime's tests also run in a JavaScript engine in CI, and the plugin builds for `wasm32-unknown-unknown`
- [x] `OxeonPlugin`: `.ox` asset loader
- [x] `oxeon` CLI: `lex`, `check`, `build`
- [x] Syntax examples for every feature (`examples/syntax`), checked by a lexing test

## M1: Parser

> The full Rust subset, with error recovery.

- [x] AST for items, types, patterns, expressions and statements
- [x] Recursive-descent parser for items; precedence climbing for expressions
- [x] Splitting `>>`, `&&` and `||` where the grammar needs single tokens; attributes
- [x] Error recovery that keeps parsing and reports several errors
- [x] `oxeon parse` CLI subcommand that dumps the AST
- [x] Every file in `examples/syntax` parses
- [x] Doc comments (`///`, `//!`) as `doc` attributes; block doc comments (`/** */`) are still plain comments
- [x] Raw string literals (`r"…"`, `r#"…"#`, `br"…"`)
- [x] Diagnostic rendering with source snippets, labels, notes and color

## M2: Semantics

> Name resolution, type checking, exhaustiveness, MIR and the borrow checker.

- [x] Name resolution within a file: modules, `use` (globs, renames, nested), type and value namespaces, local scopes, `Self`, enum variants, impl items, struct fields
- [x] Errors for duplicate definitions and unknown variants or local paths, with suggestions
- [x] `mod name;` loading other files (`name.ox` or `name/mod.ox`, as in Rust), with diagnostics pointing into the file they're about (`oxeon_compiler::sources`)
- [x] Crates: a program's dependencies are crates of their own (`crate::` is their root, and each module sees its crate's dependencies by name); in a program loaded from files, a path to an unknown crate is an error (E0433)
- [x] Field privacy: outside its module (and the module's children), a private field can't be named in a struct literal or a `..base` (E0451), read (E0616) or matched in a struct pattern (E0451), and a tuple struct with a private field can't be called or matched (E0603, or E0423 and E0532 through a `use`); the library's types and the game's (Bevy's `Commands`) count as another crate's
- [ ] Item privacy: private functions and types used from outside their module (E0603)
- [ ] Two glob imports bringing one name (`use a::*; use b::*;`, the name used) are E0659, as in rustc: the first glob's is taken now
- [x] Type checking: supertraits (`trait B: A`, their methods through bounds and default methods, E0277 for a missing supertrait impl), bounds on associated types (in the trait and in `where`), `<T as Trait>::Item`
- [x] `Deref` and `DerefMut`: `*x`, and methods and fields through them (a chain, `String` to `str` and `Vec<T>` to `[T]` included)
- [x] Blanket impls: `impl<T: Display> Shout for T` gives its methods (and the trait's defaults) to every type meeting the bound, which then meets the trait's bounds; a type's own impl comes first
- [x] Conversions through bounds in generic code (`T: Into<i64>`, then `x.into()`), and `impl From<C> for i64` satisfying `C: Into<i64>`
- [x] Resolving names from host bindings and `std`: `bevy::prelude::Transform`, `bevy::math::Vec3::ZERO` and `use bevy::prelude::Health` reach the game's types; `std`, `core` and `alloc` paths reach the library (M9)
- [x] Type checking, first slice: local inference, primitives, structs, enums, tuples, references, arrays, methods and fields on types in the file, binding modes, coercions; unknown (external) types never cause errors
- [x] Type checking: generic structs, enums and functions are instantiated at each use
- [x] Type checking: closures (signatures from `Fn` bounds, so `|v| v + 1` needs no annotations)
- [x] Type checking: traits: methods through bounds (`T: Shape`, `T: A + B`), default methods, `Self` in signatures, and an error when a type doesn't implement a bound's trait
- [x] Type checking: associated types (`type Item;`, `Self::Item`, `T::Item`, `T: Trait<Item = U>` bounds inline or in `where`), resolved for each type when generic code is instantiated
- [x] Traits and impls, generic functions and types (monomorphized)
- [x] Associated types
- [x] Associated types in structs and enums (`struct Peekable<I: Iterator> { peeked: Option<Option<I::Item>> }`), in parameters before the one that decides them (`fn f<I: Iterator>(first: I::Item, rest: I)`), and a subtrait's `Item` the same as its supertrait's; `-> Self` in a generic impl compiled
- [x] MIR construction: a control-flow graph per function, built from the typed AST; `oxeon mir` prints it
- [x] Borrow checker on the MIR: moves (with partial moves and `Copy` types), mutability (`mut`, `&` references), borrow conflicts with non-lexical lifetimes and two-phase borrows, returning references to locals; errors as you type
- [x] Lifetimes in signatures at calls: a result borrows what its signature's lifetimes (written or elided) say; a borrow can't outlive its variable (E0597); `let x;` initialized by its first assignment, E0381 before
- [x] Lifetimes in function bodies: a result can't borrow a parameter its lifetime doesn't name; borrows stored through `&mut` arguments (`v.push(&s)`); E0106 for a missing lifetime
- [x] Drop elaboration: `Drop` in MIR at scope ends, `break`/`continue`/`return`/`?`, temporaries and reassignments, with drop flags; `Drop` impls run (then fields'), through `Box` and enums; `drop`, `mem::forget`, `ptr::drop_in_place` ([MEMORY.md](MEMORY.md))
- [x] Drops: the rest of a partly moved value, and Rust's errors for `Drop` (E0040 calling `drop` directly, E0184 `Copy` and `Drop`, E0366, E0367, E0509)
- [x] A `let`'s temporaries dropped at the statement's end (`let n = cell.borrow().len();` lets go of the borrow), except those Rust extends (`&make()`, through tuples, constructors, blocks, `if`, `match` and `ref` patterns); E0716 for a borrow of one used after
- [x] Diagnostics: per-function stages (type errors elsewhere don't hide borrow errors), and borrow checking for functions code generation can't compile yet ([DIAGNOSTICS.md](DIAGNOSTICS.md))
- [x] Diagnostics: labels at the cause (where a type was expected, the function's definition, where a value moved or was borrowed, where a borrow is used later); follow-on errors not reported (unknown types absorb them)
- [x] Diagnostics: fixes for the common mistakes (`.to_string()`, `&`, `2.0`, `mut`, `.clone()`, missing match arms and fields), and no advice that can't be followed
- [x] Unknown methods on the prelude's types as errors in lone files (`str` too); E0618, `overflowing_literals`, E0317
- [x] Parser diagnostics: a missing `;` after the expression, unclosed and mismatched delimiters at their opening, recovery at statement and item boundaries
- [x] `macro_rules!`: rules tried in order, Rust's fragments and repetitions, macros calling macros (128 deep), items, `$crate`, calls by path, shadowing; expanded before compiling (`oxeon_syntax::expand_macros`), with errors, panics and the editor's diagnostics at the call
- [x] A format string's arguments borrowed together until the text is made, as `format_args!` holds them: `println!("{:?} {:?}", it.peek(), it.next())` is E0499, as in Rust (each borrow ended at its argument)
- [x] `Index` and `IndexMut` on programs' own types (`grid[(x, y)]` read, assigned, `+=`, `&mut`; several impls chosen by the index's type), and patterns as functions' parameters (`fn swap((a, b): (i32, i32))`)
- [x] `IntoIterator` for references to collections (`&Vec<T>`, `&mut Vec<T>`, `&[T]`, `&HashMap`, `&BTreeMap`, `&HashSet`, `&VecDeque`), so `v.iter().flatten()` over `&Vec`s and `zip(&v)` work; `collect` refused without a `FromIterator` for the items (E0277)
- [x] `Extend<&T>` for `Copy` elements (`v.extend(&other)`, `v.extend(other.iter())`) in `Vec`, `VecDeque`, `HashSet`, `BTreeSet` and `BinaryHeap`; an integer literal typed by the only impl that fits; `for` over `copied()` and `cloned()`
- [x] Enums cast to numbers (`suit as usize`), with the values they set (`Push = 0x10`, negative ones, constants) and `Ordering`'s `-1`/`0`/`1`; casting an enum with fields (E0605) or to a float (E0606) refused
- [x] Found by probe programs: `a.max(b)`, `min` and `clamp` on references to numbers give a reference, as `Ord`'s do (`*a.max(b)`); `%` on floats (exact, as C's `fmod`), with `rem_euclid` and `div_euclid`; patterns against an associated type (`while let Some(&(i, c)) = chars.peek()`)
- [x] A reference in a struct's or enum's field needs a lifetime (E0106), and a type without a lifetime parameter holds no borrow but through its type arguments: an error type with `&'static str` fields returned by `?` no longer keeps the call's borrows (a false E0515); `use` in a function's body (`use Expr::*;`) starts from the scopes around it
- [x] Types that hold themselves (`Add(Box<Expr>, Box<Expr>)`, `next: Option<Box<Node>>`, `kids: Vec<Tree>`) with `#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]`: printed (`{:#?}` too), cloned, compared and hashed call by call (the compiler overflowed its stack); `Box`'s `Clone`, `PartialEq`, `PartialOrd`, `Ord` and `Debug` (`Box::new(5).clone()` read the wrong memory)
- [x] A type's arguments in a path to a derived trait's function (`Pair::<u8>::default()`, `<Pair<String>>::default()`), and `Self::name()` in a trait's default method
- [x] A slice of other elements refused (E0308: a `[&Sq; 2]` as a `&[&dyn Area]`, a `Vec<u32>` as a `&[u64]`; they were accepted and read wrong), and arrays, `&[..]` and struct fields taking the type expected of them (`[Box::new(|x| ..), ..]` as `[Box<dyn Fn(u32) -> u32>; 2]`)
- [x] An `if`'s or `while`'s condition drops its temporaries before the branch runs (`if c.borrow().len() < 5 { c.borrow_mut().push(3); }` panicked with `BorrowMutError`)
- [x] Items declared in a function's or method's body compiled (`fn main() { fn helper() {} }`, an impl's `&mut self` methods there), and seeing the names around the block (`impl fmt::Display for Tag` through the file's `use std::fmt`)
- [ ] Hygiene for `macro_rules!` (a macro's own `let`s apart from the code it's given), and hover and navigation in what a macro expands to
- [ ] Macros another crate exports (`#[macro_export]`): a library's, or an extension's (`rusqlite::params!` in `ext::sqlite`)
- [ ] References an array's iterator hands out (`a.iter().next()`, `a.iter().collect::<Vec<&i32>>()`) keep the array borrowed, and `str::from_utf8(&bytes)`'s result the bytes: assigning to the array, or pushing to the bytes, while they're used is accepted now (rustc: E0506, E0502)
- [ ] A closure's returned reference taken as borrowing what the closure captured: `self.map.get_mut(k).map(|e| { e.1 = now; &e.0 })` in a method generic over the value's type is refused (E0515, a reference to `now`); with a concrete type it's accepted
- [x] Borrows behind a `&mut` tracked wherever they're made, not only where a closure captures them: `let r = &mut self.n; self.n += 1; *r += 1`, `for i in &self.v { self.v.push(*i) }`, an element of `s.v` held over `s.v.clear()`, `v.retain(|i| v.len() > *i)` and two `&mut *r` at once are refused, as rustc refuses them (E0499, E0500, E0501, E0502, E0503, E0505, E0506); `v[1] = v[0]` reads the right side first, as Rust does
- [x] Borrows kept as long as Rust keeps them: by a value whose `drop` uses them until it's dropped or overwritten (`impl Drop` types, and collections, options, boxes and tuples of them; not `Vec<&T>`), by a value of a type parameter a bound makes from a borrow (`T: From<&'a mut i32>`, `F: FnOnce(&'a mut i32) -> T`), by a `&Cell<..>` or other cell argument that can store what's passed beside it, and through a reference parameter to the function's end; refused as rustc refuses them (E0499, E0502)
- [x] Borrows followed further (round 3): what's left of a value whose `drop` uses borrows after a part moves out (`let s = t.1;`, every part moved by a pattern) is still dropped at its scope's end; a result a bound makes from an argument's borrow (`T: From<&'a Vec<i32>>`, `T: Extend<&'a i32>`, `Vec<U>` for `F: Fn(&'a T) -> U`) or an associated type tied to a lifetime (`T::Out` for `T: Mk<'a>`, `<M as Mk>::mk(&v)`) holds it; a `Vec` passed as a slice lends its borrow; loans stored through a cell's borrow (`c.borrow_mut().push(&x)`) or a shared owner (`Rc::clone(&c)`, an `Rc` passed by value) stay in the cell; and a loop's earlier turn's `&mut` stored outside it (`for _ in 0..2 { gs.push(&mut v); }`) conflicts with the next: refused as rustc refuses them (E0499, E0502). A variable assigned anew lets go of what it held (`h = None; v.push(2);`, `r = &w;` after `r = &v;`), no longer refused; a borrow of an assignment's temporary used after it (`r = &Vec::new();`, `r = &s.len();`) is E0716; a loan moved between two `&mut` arguments (`mem::swap(&mut h, &mut c)`) stays held; `T: From<&'a str>` takes `String`
- [x] A loan stored through a `&mut` (`let p = &mut c; p.push(&a);`, or through `&mut &mut c`) held by the references it went through as well as by `c`: assigning to `a` while `p` is used later is E0506, as in rustc
- [x] A loan stored through a `&mut` held in a struct's, tuple's or array's field (`w.v.push(&a)`, `arr[0].push(&a)`) or captured by a closure that stores it (`let mut f = || c.push(&a); f();`), and one held by a value a reference to it reaches (`let r = &c; a += 1; r.len()`), refused while used later as rustc refuses them (E0506)
- [x] A closure storing through a capture when it's passed to a call (`run(|| c.push(&a))`, `words.iter().for_each(|w| out.push(w.as_str()))`), a struct's fields sharing a lifetime parameter (`x: &'a mut Vec<&'b i32>`, `y: ..&'b..`), a `&'a mut Vec<&'a T>` field (the container stays borrowed while used), and a `&mut self` method storing its argument through `self`'s field: refused as rustc refuses them (E0502, E0506, E0499)
- [x] A closure passed to a call storing a borrow into its parameter (`call(|v| v.push(&a), &mut v)`, `vs.iter_mut().for_each(|x| x.push(&a))`) or returning one the call keeps (`m.entry(k).or_insert_with(|| &a)`, `o.get_or_insert_with(|| &a)`): refused as rustc refuses them (E0505); a value read through a reference a call made (`out.push(*w)` for `w = words.iter().next().unwrap()`) holds only what its type can, not the borrow of `words`
- [x] An assignment's right side evaluated before the place it assigns to, as rustc does, when the place is made by a call (`*v.last_mut().unwrap() = v[0]`, `*v.first_mut().unwrap() += v.len()`, no longer refused) and in side effects; an overloaded `op=` (`AddAssign` on a struct) the other way, the place first; a two-phase borrow checked where its call activates it, so a borrow of the receiver in the arguments is refused (`v.extend(&v)`, `s.push_str(&s)`, `s += &s`: E0502, accepted before); a callee called through `Deref` (`(u.f)()` for an `Rc<dyn Fn()>`, `Arc<dyn Fn>` or `Rc<F>` field, no longer E0618), with a `dyn FnMut` or `dyn FnOnce` behind an `Rc` refused as rustc refuses it (E0596, E0507)
- [ ] `T: From<&'a str>` with `T = &str` (Rust's `impl<T> From<T> for T`) is refused (E0277)
- [x] A slice's `&mut self` method on a `Vec`, a `&mut Vec` or a `Box<Vec>`, reached through `DerefMut`, or on an array, unsized to a slice, borrows its receiver at once, not in two phases, so a read of the receiver in its arguments is refused (`v.swap(0, v.len() - 1)`, `r.swap(0, r.len() - 1)`, `v.split_at_mut(v.len() / 2)`, `a.swap(0, a.len() - 1)`: E0502, as in rustc); a method called on a slice a call made (`v.as_mut_slice().swap(0, v.len() - 1)`) or a `&mut` taken from it keeps the borrow of what the slice is of (E0502)
- [x] A receiver or argument that is itself a `&mut` variable reborrowed as rustc does (`&mut *r`, two-phase), so a `&mut` borrow of it in the arguments is refused (`r.push({ r.push(1); 2 })`, `g(r, { r.push(2); 0 })`: E0499) while a read isn't (`r.push(r.len())`, `g(r, r.len())`); a reborrow through a `&mut &mut` stored in a value keeps the outer borrow (`c.push(&mut **rr); *r += 1`: E0503)
- [ ] The same through a field (`s.v.push({ s.v.push(1); 2 })` for `v: &mut Vec<i32>`, rustc: E0499) and a shared borrow of the reference beside such a reborrow (`c.push(&mut **rr); let n = &r;`, rustc: E0502): accepted now
- [ ] A `&mut` moved rather than reborrowed: into a binding (`let m = r;`) or a generic parameter (`fn gn<T>(t: T) -> T`, `gn(r)`), so a later use of `r` is E0382 as in rustc; the borrow checker treats every `&mut` as `Copy` (an implicit reborrow) now, and accepts it
- [ ] A value whose `drop` uses a borrow dropped after what it borrows (`let h; let v = vec![1]; h = Guard(&v);`, both dropped at one scope's end) is accepted now (rustc: E0597)
- [ ] A `&mut [T]` a call returns, reborrowed for another call (`let s = v.as_mut_slice(); let a = s.first_mut().unwrap(); v.len(); *a = 1`): the second call's result doesn't keep `v` borrowed, so the read is accepted (rustc: E0502)
- [ ] `Vec::drain` and `String::drain` give an iterator that keeps the collection borrowed while it lives: they give an owned one now, so `let d = v.drain(..); v.len()` is accepted (rustc: E0502)
- [x] A closure given where `T: Copy` or `T: Clone` is asked for checked by what it captures (E0277), and a closure's `.clone()`; types holding one (`Option<{closure}>`, a `#[derive(Clone)]` struct over a closure field) copied and cloned by it, `[c; n]` and `vec![c; n]` of a closure, and `&b` kept a `&Box<dyn Fn()>` where one is expected
- [x] What's left of an enum of several variants when a pattern moves a part of it out (`if let Two::A(x, _) = two`) dropped, as rustc's downcast move paths: the variant's other fields, or the whole value when it's in another variant (it was leaked)
- [ ] Const generics: `struct Matrix<const R: usize, const C: usize>`, `[0; N]` and `[T; N]` in generic code, `impl<const N: usize>`
- [x] A call's result holds only the borrows its type can hold: a `map` closure that copies a reference out (`self.v.iter().map(|w| *w).collect()` for a `Vec<&'a str>` field) no longer "borrows `self`", and a `Vec` made from an array's elements (`arr.to_vec()`, `arr.iter().copied().collect()` of `&str`s) no longer borrows the array
- [x] An array calling a slice's trait method (`a.total()` with `impl Total for [i32]`), unsized as Rust's method lookup does
- [x] A tuple's fields coerced to the type expected of them (`v.push((w, n))` with `w: &&str` into a `Vec<(&str, usize)>`)
- [x] Lifetime bounds: `'a: 'b` (in the parameters or `where`) lets a `'b` result borrow an `'a` parameter, and a caller's borrow then lasts as long as the result; `T: 'a` and `for<'a>` are accepted, their borrows followed conservatively
- [x] Found by probing rusqlite's API (program 10): `Self` in an impl for a primitive, a tuple or `()`; an impl for a type alias (`impl<T> OptionalExtension<T> for Result<T>` with `type Result<T, E = Error>`) and `_` in an alias's arguments (`collect::<Result<Vec<_>>>()`); trait impls for `()`; a closure of a type parameter called with a reference to a temporary, whose result (`Result<T, _>`) can't borrow it (a false E0515); a shorthand field coerced (`Row { values }`, `&Vec<T>` as `&[T]`); `std::marker::PhantomData`; a `for` loop over an iterator whose impl orders its parameters unlike its type (`impl<T, F> Iterator for Mapped<F, T>`)
- [x] An integer literal for a bound whose trait only one integer type implements takes that type, as Rust infers it (`row.get(0)` with `I: RowIndex`, for `usize` and `&str`)
- [x] `as` only as Rust allows it: a coercion or a primitive cast (numbers, `bool`/`char` to integers, `u8` to `char`, fieldless enums, raw pointers and their addresses, functions to pointers or addresses), with rustc's E0054, E0604, E0605, E0606 and E0607; `&x as &u64` for a `u32` read past it before, and `&arr as &[i32]` works
- [ ] A qualified path on a tuple without its trait (`<(i64, bool)>::make(2)`), and a method called on a `()` value itself (`().values()`)
- [ ] `std::any::type_name`
- [x] A closure storing a borrow that lasts only as long as its call where a capture points (E0521, E0597 as rustc): of a capture moved into it (`move || p.push(&a)`), of what a captured `&mut` points to (`|| r = &mut y`, `|| p.push(&mut y)`), or of its own local or parameter (`|| { let s = 5; p.push(&s); }`)
- [ ] A `&mut` assigned another container after a store through it (`p.push(&a); p = &mut d; a += 1; p.push(&0)`: one lifetime for both): accepted now (rustc: E0506)
- [x] A closure whose parameter's type has a `&` inside a reference (`let f = |x: &mut Vec<&str>| x.push(&s);`), with no `Fn` bound to give it a signature, has lifetimes of its own, as rustc's late-bound regions: what it stores there from a capture, or from a parameter whose type was left out (`|x: &mut Vec<&i32>, y| x.push(y)`, `f(&mut out, &n)`), must be borrowed for `'static` (E0597); a store from one parameter into another (`|x: &mut Vec<_>, y| x.push(y)`) holds the argument's borrow where the closure is called (E0506)
- [ ] The same lifetimes elsewhere, accepted now: given by a higher-ranked `Fn` bound (`F: FnOnce(&mut Vec<&str>)`, `call(|o| o.push(&s), ..)`, rustc: E0597), a parameter read into a capture (`|x: &&str| out.push(*x)`, rustc: E0521), one annotated parameter stored into another or returned (`|x: &mut Vec<&str>, y: &str| x.push(y)`, `x.push(y[0])` for `y: &Vec<&str>`, `|x: &Vec<&str>| x[0]`, rustc: lifetime may not live long enough), and a struct's lifetime left out of a parameter's type (`|h: &mut Holder| h.v.push(&s)`, rustc: E0597)
- [x] A borrow of a function's or closure's own local (or a temporary) stored where a parameter's type has a lifetime the caller chose (`fn g(x: &mut Vec<&i32>) { let s = 5; x.push(&s); }`, `*x = Some(&s)`, `x = &mut l`, `|x: &mut Vec<&str>| { let s = String::from("a"); x.push(&s); }`) is refused with rustc's E0597 (E0716 for a temporary), even when removed again before the return; only a parameter whose type can hold a reference into what the local owns holds one, from the types (`out.extend(v.iter().copied())` into a `&mut Vec<i32>`, and the `&'a i32`s copied out of a local `Vec<&'a i32>` into a `&mut Vec<&'a i32>`, `x.extend(l.iter().copied())`, are accepted)
- [x] A `Box<dyn Trait + 'a>` holds borrows that live as long as `'a` (a plain `Box<dyn Trait>` stays `'static`), and a method whose result names one of a struct's lifetime parameters (`fn first(&self) -> &'a str` on `L<'a, 'b>`) borrows only the fields naming it, when the struct was put together once and never changed (both were refused with E0597)
- [ ] False refusal left from probing stores through `&mut`: a `&String` read through `words.iter().next()` taken as borrowing `words` (its type can point into the `Vec`'s length)

## M3: Codegen

> WebAssembly from MIR: the language, the prelude and the standard types.

- [x] First slice, from the typed AST: integers, floats, `bool`, `char`; `let`, assignment, arithmetic (wrapping), comparisons, short-circuit `&&`/`||`, casts; `if`, `while`, `loop` with break values and labels, `for` over ranges; calls, `return`, constants. Unsupported functions are skipped with a note
- [x] `oxeon run file.ox function args...` runs compiled functions in the sandbox

- [x] Code generation from MIR, with structured control flow rebuilt from the graph (Ramsey's "Beyond Relooper")
- [x] Structs, enums and tuples by value (a shadow stack in linear memory); references
- [x] `match`, `if let`, `while let`, `let ... else`; all pattern forms, `|` alternatives that bind variables (`A(x) | B(x) => x`, each binding the same ones, E0408) included; patterns in `for` loops (`for (k, v) in &pairs`); guards
- [x] Exhaustiveness checking: `match` (E0004) and `let` (E0005), with the missing patterns in the error (enums, structs, tuples, bools, integer and char ranges, slices; guards don't count)
- [x] Generic structs and enums, one layout per instantiation; `Option` and `Result` built in; `?`
- [x] Generic functions and methods, monomorphized (one compiled instance per set of type arguments, created when a call needs it)
- [x] Methods on `Option` and `Result` (`is_some`, `unwrap_or`, `ok_or`, `ok`, ...), written in Oxeon in the prelude; `panic!` traps
- [x] Closures: their own types, called directly or through `Fn`/`FnMut`/`FnOnce`-bounded generics (monomorphized); `map`, `and_then`, `map_or`, `unwrap_or_else`, `is_some_and`, `map_err`, ... in the prelude
- [x] Closures capture by reference (`&`, or `&mut` for variables they change), or by value with `move`
- [x] Closures capture the places they use (`p.a`), not whole variables, as since edition 2021 (RFC 2229): disjoint fields, what patterns read, references rather than what's behind them; drop order and partial moves as rustc's
- [x] The language server knows the built-in prelude (`Option`, `Result`, Bevy's types) and the game's types (from the bindings file `OxeonPlugin` writes)
- [x] Monomorphization
- [x] `for` loops over types implementing `Iterator<Item = T>`, with `next(&mut self)` and associated item types
- [x] The prelude's `Iterator` with its adapters (`map`, `filter`, `filter_map`, `enumerate`, `zip`, `chain`, `take`, `skip`, `step_by`, `take_while`, `skip_while`, `inspect`, `peekable`) and consumers (`count`, `last`, `nth`, `fold`, `for_each`, `any`, `all`, `find`, `position`, `min`, `max`, `sum`/`product` through `Sum<A>`/`Product<A>`, `collect` into a `Vec`); ranges as values and iterators, with `rev`; `Vec::iter` and `into_iter`
- [x] `impl fmt::Display` and `fmt::Debug` (`write!`, `writeln!`, `to_string`), `impl PartialEq`/`PartialOrd`/`Ord` by hand for `==` and `<`, `std::cmp::Ordering` with `cmp`, `partial_cmp`, `sort_by` and `max_by`; `std::fmt` and `std::cmp` paths; type aliases
- [x] `From` and `Into` (several impls per type, chosen by argument type; `x.into()` from the target type), `?` converting errors with `From`, Rust's lossless number conversions
- [x] `HashMap` and `HashSet` (open addressing, written in Oxeon), keys hashed by their fields (`#[derive(Hash)]`), `for x in &v` through `iter()`/`iter_mut()`/`into_iter()`
- [x] `assert!`, `assert_eq!` and `assert_ne!` with Rust's messages; `String` compared with `&str`
- [x] Float constants (`f64::MAX`, `EPSILON`, `INFINITY`, `NAN`, ...) and `std::f32::consts`/`std::f64::consts`; a `Formatter`'s spec (`width`, `precision`, `fill`, `align`, `alternate`) and `pad`; `Iterator::copied` and `cloned`
- [x] Functions as values: `fold(f64::MIN, f64::max)`, `map(i32::abs)`, `map(Some)`, `fn` pointers
- [x] Trait methods as values: `map(Shape::area)`, `fn` pointers to them
- [x] `ToString::to_string`, `Clone::clone`, `String::from` and `Into::into` as values (the compiler's own traits)
- [x] `rev` beyond ranges (`DoubleEndedIterator`), `collect` into other collections (`FromIterator`: `String`, `HashMap`, `HashSet`)
- [x] `rev` on `enumerate`, `zip`, `filter`, `chain`, `take`, `skip` and the other adapters, with `ExactSizeIterator` (`len`); `collect` into `Option<Vec<T>>` and `Result<Vec<T>, E>`; `map[&key]` indexing
- [x] `&dyn Trait`: fat pointers (data pointer, method table index) and `call_indirect` through a function table; object-safety checked
- [x] A heap: a bump allocator over a per-call arena, with a memory limit
- [x] `Vec<T>` (written in Oxeon on memory intrinsics): `push`, `pop`, `get`, `get_mut`, `first`, `last`, `len`, `is_empty`, `capacity`, `clear`, `with_capacity`, `v[i]` (bounds-checked), `for x in &v` / `&mut v`; lists of trait objects as `Vec<&dyn Trait>`
- [x] `vec![a, b]` and `vec![x; n]` (`x` is cloned, as in Rust; a size too large to address traps)
- [x] The prelude's functions are type-checked as the program uses them (`check_with`): its own functions, then what they name, the methods code generation calls on the types its values have, and the impls of the trait methods it calls for those types
- [x] Cache the parsed prelude across compiles (parsed once per host prelude, at a place past the program; a small mod's compile from about 10 ms to 6.5 ms)
- [x] Cache the resolved prelude too (the library resolved and checked once per process, M9)
- [x] Text: `&str` (literals in the module's data segment) and the prelude's `String`; `str`, `String` and `char` methods in Oxeon; `format!` filled in by the host from a custom section of messages; text log arguments copied out of the mod's memory; `Debug` for `Vec`s
- [x] Arrays (`[T; N]`, laid out like tuples): literals, `[x; N]` with constant lengths, bounds-checked indexing, `for` loops, patterns, `Debug`, comparison, `clone`, and `Vec`'s methods
- [x] Slices (`&[T]`, `&mut [T]`): from `Vec`s and arrays, `&v[a..b]` and `&s[a..b]` with Rust's panics (and as places: `s[..n].trim()`, `v[1..4].sort()`), indexing, `for`, patterns, printing, comparison, `split_at`, `windows`, `chunks`
- [x] Logging: `info!`, `warn!`, `error!`, `debug!`, `trace!`, `println!`, `eprintln!` with Rust's format strings (captures, positions, names, fill, alignment, width, precision, `+`, `#`, `0`, `?`, `x`, `X`, `b`, `o`, `e`, `E`), checked at compile time; structs (`#[derive(Debug)]`) and tuples are taken apart into their scalars at compile time and the host formats them
- [x] Random numbers: `rand::random::<T>()`, `rand::random_range(a..b)` / `a..=b` (the range written in the call, until ranges are values), `rand::random_bool(p)`; 64 bits at a time from the host's SplitMix64 (`oxeon.random`), seeded per instance or with `RuntimeConfig::random_seed`
- [x] Trait associated functions through generic bounds (`T::make(..)`), for ADTs and primitive types
- [x] Methods on numbers of unknown type are an error, as in Rust (E0689), instead of quietly leaving the function uncompiled
- [x] Deref coercion: `&&T` as `&T` and `&mut &mut T` as `&mut T` (`&arena` for a `Res<Arena>`)
- [x] Ranges as values outside `for` loops (the prelude's `Range` and `RangeInclusive`)
- [x] `for _ in ..` (open-ended ranges): `start..` is an iterator
- [x] Widths and precisions from arguments in format strings (`{:1$}`, `{:w$}`, `{:.*}`), for numbers, text, `char` and `bool`
- [x] `rev` on `step_by` and `peekable`
- [x] Operators on your own types through Rust's `std::ops` traits (`Add`, `Sub`, `Mul`, `Div`, `Rem`, the bit operators, `Neg`, `Not` and the `*Assign` forms): the impl is chosen by the operand types (`Mul<f32>` and `Mul<Vec3>` side by side, `impl Mul<Vec3> for f32`), and `Self::Output` resolves to the impl's `type Output`
- [x] `Box<T>` and `Box<dyn Trait>`: laid out like a reference (a `Box<dyn Trait>` like a `&dyn Trait`), owned like a value (moves, loans and moving out of `*b` as in Rust); `if`/`match` branches and arguments coerce to an expected `Box<dyn Trait>` or `&dyn Trait`
- [x] Panics with Rust's messages and their place (`panicked at src/main.ox:3:20: index out of bounds: ..`), through the `panic` host call before the trap; traps (division by zero, stack overflow) named as Rust names them
- [x] Integer overflow panics as in Rust's debug builds (`attempt to add with overflow`, `-`, `*`, negation, shifts, `abs`, `pow`, `sum`, `product`), and `MIN / -1` and `MIN % -1` always; `[profile] overflow-checks = false` and `OxeonPlugin::overflow_checks` make it wrap, as release builds do
- [x] `#[track_caller]`: a panic in `unwrap` says where it was called
- [x] Reflection for mods' types (`oxeon::reflect::ModTypes`): each struct a mod declares, with its mod, path, kind (component, resource, message), derives, docs, fields (types, offsets, docs) and Bevy `ComponentId`; components and resources read as `DynamicStruct`/`DynamicTupleStruct` and written back from any reflected value
- [x] Saving mods' data (`oxeon::save`): components and resources as serde values by field name (`SavedMods`, JSON or anything serde writes); loading matches fields by name, converts numbers that fit, maps `Entity` fields to the new world's entities, and reports what didn't line up
- [x] Reflection metadata in a custom section, for modules compiled ahead of time: `oxeon build --bindings`, and `.wasm` mods in the plugin
- [x] Rust's methods on the primitive types, each on its WebAssembly instruction where there is one: `count_ones`, `leading_zeros`, `trailing_zeros`, `rotate_left`, `pow`, `abs`, `min`, `max`, `clamp`, `wrapping_*` on integers; `sqrt`, `floor`, `ceil`, `trunc`, `round`, `round_ties_even`, `copysign`, `min`, `max` (Rust's NaN rules), `is_nan`, `powi`, `to_bits`, `from_bits` on floats
- [x] Float functions WebAssembly has no instructions for, written in Oxeon after fdlibm: `sin`, `cos`, `tan`, `sin_cos`, `asin`, `acos`, `atan`, `atan2`, `exp`, `exp2`, `exp_m1`, `ln`, `log`, `log2`, `log10`, `ln_1p`, `powf`, `cbrt`, `hypot` and the hyperbolic functions; `f64` within 2 ULP of Rust's (`powf` within 1e-12), `f32` equal to Rust's in tests
- [x] `mul_add` (it must round once: in software) and precise reduction of trigonometric arguments above about 1.6 million radians
- [x] Let chains (`if let Some(x) = a && let Ok(y) = f(x)`, Rust 2024) in `if` and `while`
- [ ] Collections and boxes in components
- [x] Raw pointers as far as their address: `*const T` and `*mut T`, `as_ptr`/`as_mut_ptr` on text, slices and `Vec`s, `std::ptr::null`, `is_null`, `addr`, `cast`, comparisons, `p as usize`, `{:?}`
- [ ] Raw pointers dereferenced in `unsafe` code (`*cell.get()` on an `UnsafeCell`), `&x as *const T`, `&raw const`/`&raw mut` and `addr_of!`/`addr_of_mut!` (Rust 2024's way to a `static mut`)
- [ ] `core::arch::wasm32`: SIMD (`v128`, `f32x4_add`, ...) and memory intrinsics, with Rust's names (after the editor)

## M4: Bevy bridge

> Mods as Bevy systems: queries, `Commands`, resources, messages, capabilities.

- [x] Generate Oxeon bindings from a `TypeRegistry`, for components the game exposes with `expose_to_mods` (fields that are numbers, `bool`, `char`, `String`s, handles, structs and enums of those, or `Option`s and `Vec`s of them, like `Transform`'s `Vec3` and `Quat`, which are declared too)
- [x] Batched copy of query data in and out of guest memory, converted through reflection
- [x] Values cross only through checked layouts (`oxeon_compiler::layout::Layouts`, made only by a constructor that refuses what the host couldn't walk safely) and views of bytes of the right size
- [x] `Res<T>`, `ResMut<T>` and `Query<..>` as built-in system parameter types; `Res<Time>`
- [x] Mod systems run in `Startup` and `Update`, from `add_systems` in the mod's `plugin` function
- [x] A trapped mod, or one out of fuel, is disabled without affecting the game
- [x] The game decides what a failure does (`ModFailurePolicy`: panic the game, disable the mod or the system; by default a panic panics the game and any other failure disables the mod), with the kind of failure in `ModReport::Failed`, and `ModStatus`; what failed never runs again
- [x] A mod's panic in the game is a Rust panic with a `ModPanic` payload: `catch_unwind` and panic hooks see it
- [x] `std::panic::catch_unwind` in mods (and `resume_unwind`, `AssertUnwindSafe`): the host calls the closure back through the module's `oxeon_call` and catches a panic in it; running out of fuel or memory isn't caught
- [x] `std::any::Any` for every type (a blanket impl), `TypeId`, and `downcast_ref`, `downcast_mut` and `is` on `dyn Any` (`impl dyn Trait` blocks work)
- [x] A caught panic's payload holds its message: `downcast_ref::<&str>()` or `::<String>()`, as in Rust (a trap's too: "attempt to divide by zero")
- [x] A failed call changes nothing, even when it fails while being applied (everything is checked first), and ends the mod's frame
- [x] A mod's systems run in the order `add_systems` gives (`.chain()`, `.before`, `.after`, then the order they're added), not the order they're written; a cycle is a warning
- [x] Demo: `cargo run -p oxeon --example regen`
- [x] Systems that return `Result<(), E>` and use `?`: an `Err` is reported to the game with its `Display` text (`ModFailureKind::Error`), changes nothing, and the game's policy decides
- [x] `bevy::ecs::error::Result` from `use bevy::prelude::*` (`-> Result` holding any error as a `BevyError`, through `?` and `into()`)
- [ ] A mod's frame applied all together or not at all: its systems' changes held until its last system returns
- [x] Mod systems as real Bevy systems in any schedule, with access derived from parameter types (so they run in parallel)
- [x] `Commands`: `spawn` (a component or a tuple), `entity(e).insert(..)` and `despawn()`, applied after the system returns
- [x] `Entity` in queries; `With` and `Without` filters
- [x] `Changed` and `Added` filters (ticks tracked per mod system; unchanged values aren't written back, so they don't count as changed)
- [x] Game resources: `Res<T>` and `ResMut<T>` for resources exposed with `expose_to_mods`
- [x] Mod resources: `#[derive(Resource)]` structs added in `plugin` with `init_resource::<T>()` (zeroed; needs `Default`) or `insert_resource(value)`, stored as dynamic components on their own entities; `plugin` is compiled and run once before `Startup` (its `add_systems` calls are still read from the source)
- [x] Messages: `MessageReader<M>` and `MessageWriter<M>` for the game's message types (`expose_message_to_mods`) and for message types mods declare (shared between mods that declare them the same way)
- [x] Enum and `Option` fields, in the game's types and mods' own: the game's enums declared for mods, values crossing by variant name, reflected as `DynamicEnum`s, saved by variant name, kept across hot reloads
- [x] `String` and `Vec` fields in the game's types: contents copied into the call's data, read back checked (bounds, a budget, UTF-8), patched through `FromReflect`; command data snapshotted while the call holds the instance
- [x] `String` and `Vec` fields in mods' own resources, kept from frame to frame by the host (not as guest addresses), at most 16 MiB a mod; a shared resource, or one with `impl Drop`, owning memory is refused, and so is a closure passed to `add_systems` (dropped without a word before)
- [x] Mutable statics and `thread_local!` in mods refused, with a note pointing to resources and `Local<T>` (each call starts from fresh memory, so they'd silently reset): `static mut`, `static`s that change through `&` (atomics, `Mutex`, `RefCell`, `OnceLock`, `LazyLock`, ...) and `thread_local!`, in mods, editor plugins and a game's module (`static_in_mod`)
- [x] `Local<T>` for mods' systems and observers, kept by the host like a resource that owns memory (one per system, reset on reload, counted toward the 16 MiB)
- [x] Closures as systems (`add_systems(Update, move || ..)`, with or without system parameters, in tuples, `chain`, `before`/`after`), their captures kept by the host like `Local<T>` (one per closure, changed across frames, reset on reload, counted toward the 16 MiB); a capture borrowing a local is refused with rustc's E0373/E0597
- [x] `String` and `Vec` fields in mods' own components, kept by the host per entity (not as guest addresses), counted toward the 16 MiB and freed on despawn; a shared component, or one with `impl Drop`, owning memory is refused
- [x] `String` and `Vec` fields in mods' own messages and events, copied by the host (not as guest addresses) to each reader and observer, counted toward the writer's 16 MiB while held; one with `impl Drop` is refused
- [x] Saving and the inspector for mods' resources and components that own memory: saved, read and edited as their real types (`String`, `Vec`), counted toward the 16 MiB
- [x] `Local<T>` whose `T` has an `impl Drop` in mods, and closure systems capturing one: the host calls the mod's drop when the system goes (the mod unloaded or reloaded), in Bevy's order
- [x] Capabilities (`RuntimeConfig::capabilities`: log, random, commands, messages, resources, assets), checked against a module's imports when it loads; `oxeon run --fuel --max-memory --seed --allow --deny --stats`, and `[sandbox]` in `Oxeon.toml`
- [x] `oxeon run` streams what a program prints (`ModInstance::set_log_sink`); `--frames` and `--fps` call a function frame after frame, each with fresh fuel and heap
- [ ] Per-mod capabilities (a fuel budget per mod per frame is done, M7)
- [ ] `plugin`'s registrations under `if`, `match` and loops, and in helpers called more than once, made as Bevy makes them (each time the call runs), not once as read before the mod runs (each warns, `plugin_registered_once`, today)

## M5: Mod features

> Hot reload, saving, mod-defined types, async and sandboxed macros.

- [x] Hot reload (`hot-reload` feature): a mod is recompiled on change; a version with errors leaves the previous one running
- [x] `OxeonAppExt::add_mod_source`: a game gives mods Oxeon code of its own (methods on its types, constants, enums), compiled with them and shown to editors with the bindings
- [x] `ModReport::Loaded` carries the compiler's notes (functions it couldn't compile yet, and why)
- [x] `OxeonPlugin::restart_on_reload`: reloading or removing a mod despawns what it spawned and removes its resources, so each version starts from scratch (for editors and playgrounds)
- [x] Hot reload keeps data when a mod's component or resource changes: values move to the new layout by field name (or `#[oxeon(was = "old")]`), numbers convert, new fields start at zero, and `add_mod_migration` lets the game rewrite values matching by name can't follow (also used when loading saves)
- [x] Bevy's math types in every mod: `Vec2`, `Vec3`, `Vec4` and `Quat` with glam's constants, methods and operators (`Copy`, as in glam), and `Transform`'s methods when the game exposes it
- [x] Mods from source text (`LoadModSource`, `UnloadMod`), for editors and playgrounds, and a `ModReport` message for each mod: loaded (with its systems), doesn't compile (with the errors, and whether the previous version keeps running) or disabled (with the system and why)
- [x] Mod-defined components: dynamic Bevy components named `{mod path}::{Name}`, kept across reloads with the same layout
- [x] Mod logs reach Bevy's log (prefixed with the mod's name) and a `ModLog` message; the playground shows them in its console, and `oxeon run` prints them
- [ ] `async`/`.await` with a `bevy_tasks` adapter
- [ ] Procedural macros compiled to WASM and run sandboxed
- [ ] Compile-time evaluation
- [ ] Component Model / WIT host interface

## M6: Tooling

> The `oxeon` command, packages, the language server, the VS Code extension, the book and the playground ([PROGRAMS.md](PROGRAMS.md) for standalone programs, [DIAGNOSTICS.md](DIAGNOSTICS.md) for errors).

- [x] Language server (`oxeon-lsp`): parser diagnostics, document outline, folding
- [x] VS Code extension (`editors/vscode`): highlighting, LSP client
- [x] The language server reads the game's types from its Rust source (`syn`): exposed types and their fields, docs, and the game's `add_mod_source` code; a newer bindings file wins
- [x] The language server without a transport (`LanguageServer::handle`), for a browser worker (`WebLanguageServer` on wasm32), and an `oxeon/setBindings` notification for the game's bindings without a file
- [x] The playground (oxeon.dev/play/): a 2D Bevy game built for the web and a mod editor (Monaco, with the language server in a worker), with three template mods; everything runs in the browser
- [x] A formatter (`oxeon_syntax::fmt`): rustfmt's layout (width limits, overflowing last arguments, chains, `where` clauses, trailing commas, `=> x,` arms), checked to change only whitespace, commas and those arm braces, and tested against rustfmt itself; `oxeon fmt [--check]`, `textDocument/formatting` (as small whitespace edits), format on save in VS Code by default and in the playground
- [x] Packages (`oxeon-package`): `Oxeon.toml` with `[package]`, path `[dependencies]`, `[workspace]` and `[sandbox]`; `src/main.ox` and `src/lib.ox`; `oxeon new` / `init`, and `check`, `build`, `run`, `fmt` on the package or the workspace; dependencies built first, each error shown once; in a package every name must be known (E0425, E0412, E0433)
- [x] A package's settings file is `Oxeon.toml`, as Cargo's is `Cargo.toml` (`oxeon.toml`, the name before 0.0.11, still read, with a warning)
- [x] Standalone programs: `oxeon build` writes an executable (a runner with the compiled program, its log sites and its sandbox appended) that runs it in its `[sandbox]`
- [x] Programs end as Rust programs do: executables stream their output as it's printed; `main` returning `Result` (`Error: ..`, status 1) and `std::process::exit(code)`
- [x] Every mod on oxeon.dev/examples/ comes with the Bevy game it runs in (a Cargo example, shown in a Rust tab), and the tests run each pair; a test checks each example's `works` and `partial` claims against what compiles
- [x] The book's programs run in the page (Run, with editable code), on the compiler and the browser runtime in a Web Worker; the book's tests and the page share `oxeon-runner`
- [x] The Oxeon book (oxeon.dev/book/): the language, programs and modding, from the start; every example is compiled, and every program's output checked, by `cargo test`
- [x] The language server analyzes once per edit, not several times: requests share the analysis of the text they ask about, and the open files of a program share their program's; inlay hints look up only the calls in their range
- [x] Programs' command-line arguments, and terminal input for `oxeon run` and executables, behind capabilities (`args`, `terminal`): `crossterm::terminal`'s raw mode and size built in, `std::io::IsTerminal`, and the terminal restored however the program ends
- [x] Dependencies from git (`git`, with a `branch`, `tag` or `rev`), fetched with the `git` command into `~/.oxeon`, locked to a commit in `Oxeon.lock`, moved by `oxeon update`; the language server reads them without fetching
- [ ] Dependencies from a registry
- [x] The language server analyzes a package (or a mod with `mod name;`) as a whole, each file a window of the program's text (`Layout::Contiguous`): diagnostics for every file, definition, references, implementations, rename and hover across files, with open documents' unsaved text
- [x] Quick fixes: missing struct fields and missing match arms, filled in with `todo!()`
- [x] Workspace symbols, the call hierarchy, Run/Check code lenses above a package's `main` (the VS Code extension runs the CLI), and an import quick fix for names defined elsewhere in the program
- [x] `Oxeon.toml` in the language server: diagnostics (structure, names, dependency folders, capabilities, sizes, features), completion of tables, keys and values, hover docs (`oxeon_package::schema`)
- [x] Experimental features: `#![feature(..)]`, `experimental` in `[package]`, `--experimental`; `#[unstable(feature = "..", reason = "..")]` on prelude items (E0658), unknown features (E0635), in the compiler and the language server
- [x] Shell completion for the CLI (`oxeon completions <shell>`): subcommands, `.ox` files, and a file's functions with their signatures for `oxeon run`
- [x] VS Code extension: bundled server builds, snippets, syntax tree view, status bar, icons
- [x] VS Code extension CI: grammar and end-to-end tests, per-platform `.vsix` artifacts
- [x] LSP: go to definition, find references, document highlights, hover with docs
- [x] LSP: completion (scope, `::` members, keywords), rename, signature help, parameter inlay hints, semantic tokens, unused-variable warnings and quick fixes, go to implementation, expand selection
- [x] LSP from the type checker: completion after `.`, types in hover, type inlay hints, navigation and rename for fields and methods
- [x] LSP: go to type definition, from a variable, parameter or expression to the declarations of the types in its type
- [ ] LSP, needs more of the type checker: refactoring assists
- [x] The extension is published to the VS Code Marketplace and Open VSX by a release workflow
- [x] Formatter: a method chain after a call whose last argument breaks over lines (`app.insert_resource(S {\n ..\n})\n.add_systems(..)`) is indented, where rustfmt doesn't indent it
- [x] `oxeon test`: `#[test]` functions, each in an instance of its own in the sandbox, with `#[cfg(test)]`, `#[ignore]`, `#[should_panic]`, tests returning `Result`, and output kept as `cargo test` keeps it
- [x] "Run test" in the editor: the language server's code lenses on `#[test]`s (and "Run tests" on a module of them), run by the VS Code extension as `oxeon test -p <package> <path> --exact`
- [ ] Deterministic execution profile
- [x] `oxeon inspect <executable>` and `OXEON_INSPECT=1 ./program`: the program, the version of oxeon that built it and its platform, the runner, and its sandbox, read from the file without running it or loading its code
- [x] A runner binary without the compiler for `oxeon build` (`oxeon-standalone`), carrying Wasmtime's ahead-of-time compiled code so programs start without compiling
- [x] `include_str!` and `include_bytes!` (files of the package), and `static`s of a slice (`static B: &[u8] = b"..";`)
- [x] Long-running programs: `fuel = "unlimited"` (and `--fuel unlimited`) for programs, never mods; `fuel = 0` refused
- [x] `[run]` frame loops (`function`, `fps`, `frames`) in `Oxeon.toml`, for `oxeon run` and in executables (payload format 5), shown by `oxeon inspect`, with Ctrl-C between frames
- [x] Panics unwind: the frames a panic leaves drop what they hold, up to `catch_unwind` or out of `main` (cleanups each function that may panic registers in its frame, without WebAssembly's exceptions), and a caught panic leaks nothing
- [x] A smaller runner: the `runner` profile (symbols stripped, fat LTO, `opt-level = "s"`) takes `oxeon-standalone` from 10.8 MB to 4.2 MB on Linux, with programs, host calls, TLS and start-up as fast; the installation docs give its settings for `cargo install`, and CI keeps it under 5.5 MB
- [x] `oxeon build --target <triple>` with `--runner`: code compiled ahead of time for the target (Cranelift for every architecture), each runner recording its target, `target/<triple>/`; `oxeon` 3.1 MB larger for it
- [x] Runners built on every platform's machine with the `runner` profile by CI (the Runners workflow), their SHA-256 digests written as `runners.toml` for `oxeon` to carry, and programs built on Linux for every platform run on each (macOS included)
- [ ] Each release's runners published with it (the GitHub release `v<version>`), their digests in `runners.toml`, from the next release
- [x] `oxeon build --target` downloading the runner it needs into `~/.oxeon/runners/`, checked against those digests (`ureq` on the rustls and roots Oxeon already builds)
- [x] Files bundled into an executable (`[package] include`), read through `std::fs` as a read-only directory
- [x] UI tests for diagnostics (whole rendered output, compared exactly, with a bless mode): `crates/oxeon-cli/tests/ui/`, `OXEON_BLESS=1`
- [x] Error codes in the CLI (`error[E0308]`) and Rust's summary (`could not compile .. due to N previous errors`, `aborting due to ..`, the warnings emitted), with rustc's codes for the mistakes Oxeon had its own names for
- [x] A label on the line it's about drawn as rustc draws it (beside the underline, `|` down to its text), and similar names found as rustc finds them (`len` for `lenght`)
- [x] `&v[a..b]` of a `Vec` or a `String` seen as a borrow of it: changing it while the slice is used is an error (E0502), and so is returning a slice of a local one (E0515)
- [x] `oxeon explain <code>` and an error index on oxeon.dev, from one source per code (`crates/oxeon-diagnostics/errors/`, each example checked)
- [x] The language server's diagnostics with labels as related information and links to each code's explanation; diagnostics in `ModReport::CompileFailed`
- [ ] Reference programs (`examples/programs/`), built and compared with `rustc`'s in CI ([PROGRAMS.md](PROGRAMS.md)): `wc`, `grep`, a to-do list, a service that ticks in 4 MiB, an HTTP client over `http://` and `https://` (`fetch`, TLS through the host), libraries with tests (`semver`, and `pick`, which depends on it from git), whose `oxeon test` output is compared with `cargo test`'s, a chat server with a thread per client (`chat`), a terminal game (`snake`, live in a terminal and compared with a recorded game), and a notes store on SQLite through a host extension (`notes`, compared with its build on `rusqlite`), done; a Bevy game to come
- [x] Backtraces on panic with `RUST_BACKTRACE=1`: function names (the `name` section) and lines (`oxeon.lines`), in `oxeon run` and executables
- [x] The formatter overflows an `if .. else if` chain or a `match` as a call's only argument as rustfmt does (`out.push(if x == 0 {` on one line)
- [x] The formatter keeps `?Sized`'s `?` (`T: Show + ?Sized`), and holds a call with `?` after it to the line's width, not a chain's (`let s = conn.prepare("..")?;`)
- [ ] The formatter as rustfmt: a long impl header broken before `for`, a match arm too long for its line put in a block, and rustfmt's one column fewer for a chain that ends in `?` (a 99-column `let n = conn.execute(..)?;` is broken after `=`)
- [ ] The formatter breaks a method called on an `if .. else` argument as rustfmt does (`}` then `.to_string()` below it, the argument on lines of its own); Oxeon's keeps `out.push(if a {` and `}.to_string());`
- [x] Host extensions in the runtime: `oxeon_host::Extension` (functions on numbers, state per program shared by its threads, failures that stop it), `#[ext = "name"]` declarations in an extension's Oxeon module, `Runtime::add_extension`, the `ext:<name>` grant, mods refused
- [x] Host extensions' text and bytes: an extension's source passes `s.as_ptr() as usize` and `buf.as_mut_ptr() as usize`, and the extension reads and writes them through checked ranges
- [x] Host extensions in packages: `[extensions]` in `Oxeon.toml` (`path` and `git`), `use ext::sqlite::Connection;`, the `ext:<name>` grant, custom runners `oxeon build` builds with Cargo, `oxeon run` and `oxeon inspect` ([PROGRAMS.md](PROGRAMS.md) section 7, step 4)
- [x] `oxeon test` for packages with host extensions: test executables on their custom runner, as `cargo test` builds them
- [x] Host extensions are built only once the user approves them (`oxeon extensions approve`), for the package and pinned to their git commit or to a `path` one's folder and the hash of its files, in `$OXEON_HOME`, never the project's files
- [x] Host extensions reach files only inside the program's sandbox: `Extension::state` takes an `oxeon_host::Sandbox` (granted directories, `resolve`, memory limit, fuel) ([PROGRAMS.md](PROGRAMS.md) section 7, step 5)
- [x] Program 10: a notes store on SQLite through an extension (`oxeon-ext-sqlite` in `extensions/sqlite`, over `rusqlite` with its files kept in the sandbox), compared with the same program built by `rustc` with `rusqlite`
- [x] Fields of every kind across the bridge ([PROGRAMS.md](PROGRAMS.md) section 8, step 1): enums, `Option`, `String`, `Vec`
- [x] Handles across the bridge (section 8, step 2): `Handle<A>` fields as ids the host keeps per mod (from a path: the same id for the same path), `Res<AssetServer>` and `load` (the `assets` capability, only from the game's asset folders)
- [x] The game's methods on its resources (section 8, step 3, M10's host table for Bevy games): `expose_method_to_mods` gives mods a Rust function as a method of a resource (`keys.pressed(KeyCode::ArrowLeft)` on `Res<ButtonInput<KeyCode>>`), declared in the bindings and checked when a mod loads, run on a copy of the resource; and inherent impls for two instances of one type (`impl Input<Key>`, `impl Input<Mouse>`) dispatched by the receiver's type, as in Rust
- [x] Bevy's built-ins for games and mods ([PROGRAMS.md](PROGRAMS.md) section 8, step 4): `expose_bevy_to_mods` gives `Transform`, `Sprite`, `Camera2d`, `Text2d`, `TextColor`, `Color` and `ButtonInput`'s `pressed`, `just_pressed` and `just_released` for `KeyCode` and `MouseButton`, with Bevy's derives and constructors (`Sprite::from_color`, `Color::srgb`); their declarations generated from Bevy's types (`library/bevy/builtins.gen.ox`), which the language server uses
- [x] Games as packages (section 8, step 5): `[game]` in `Oxeon.toml` (`title`, `width`, `height`, `assets`), its root module's `plugin(app)` with Bevy's built-ins and the program's grants, checked by `oxeon check` and the editor, tested by `oxeon test`
- [x] The `oxeon-game` runner (Bevy 2D and `OxeonPlugin`) for `[game]` packages (section 8, step 6): `oxeon run` opens the game's window and reloads it when its source changes, headless with `OXEON_GAME_HEADLESS`
- [x] `oxeon build` for games (section 8, step 7): an executable on `oxeon-game` with the game's assets bundled and its code compiled ahead of time, `--target` with a given runner, and `oxeon-game` without the compiler (39.5 MB, from 51.7 MB)
- [x] Program 8: `dodge`, a 2D game in Oxeon (section 8, step 8), plays frame for frame as its Rust build does: `oxeon run`, `oxeon build`'s executable and Cargo's build run headless in CI with recorded keys (`OXEON_GAME_KEYS`) and the world compared at every frame (`OXEON_GAME_SNAPSHOTS`), all three on `oxeon-game`'s harness (`oxeon_game::harness::run` for a Rust build)
- [ ] `oxeon-game` released for each platform beside `oxeon-standalone` (the Runners workflow, digests in `runners.toml`), downloaded by `oxeon run` and `oxeon build --target`
- [ ] More for games: threads and host extensions in a game's own module, sounds (`AudioPlayer`), and mods a game loads, which see the game's own types as bindings read from its Oxeon source
- [ ] More of Bevy's built-ins: `Visibility` (enums as components), conversions between color spaces (`to_srgba`), Bevy's CSS palettes
- [ ] More of the game's methods: results that are structs, enums or `String`s, handles as arguments, `&mut self` methods (on `ResMut`), methods of components; and the language server reading `expose_method_to_mods` from the game's source (today only from the bindings file)
- [ ] `app.init_resource::<R>()` for a resource with its own `impl Default` (today only a derived one, the host adding it all zeros; a hand-written one is refused with a note), as `dodge` would have written it
- [ ] Host extensions a dependency names (a library over an extension), and extensions from crates.io with packages from a registry (after the editor)
- [ ] Backtraces for caught panics (a joined thread's), as Rust's panic hook prints them, and DWARF for debugging (after the editor)


## M7: Threads

> Mod systems in parallel under Bevy's scheduler, and `std::thread` for programs ([THREADS.md](THREADS.md)).

- [x] Mod systems as real Bevy systems (M4), so Bevy runs them in parallel with the game's and each other's, with Bevy's rules for order; a pool of instances per mod; commands applied together at the sync point; reloading by system set
- [x] A warning for two systems of a mod whose data conflicts and that have no order between them
- [x] A system or observer whose own parameters conflict (Bevy's B0001/B0002 panic) is refused with a note
- [x] A mod system's cost per row back to 0.0.10's: changed fields are written in place, and nothing is cloned per row (now about 3× faster than 0.0.10)
- [x] A fuel budget per mod per frame, and epoch interruption for a wall-clock limit
- [x] `__free` and `__realloc`: `Vec`, `String` and `Box` give their memory back when dropped, and a growing `Vec` grows in place; under the per-call arena, the last block given out is reused ([MEMORY.md](MEMORY.md) step 3)
- [x] A free-list allocator for long-running programs (`fuel = "unlimited"`), chosen per module, which the host allocates through too; mods keep the per-call arena ([MEMORY.md](MEMORY.md) step 4)
- [x] Fuel charged by what a loop's turn runs: a long arm of an `if` (a loop's way out among them) charges when it runs, not on each turn
- [x] Less fuel for the same code: values written straight where they go (MIR's moves through temporaries collapsed before drop elaboration, so their drop flags go too), unused temporaries without frame room, small copies with their offsets folded in, results left on the stack rather than set and read back, `String::from` built in place, and a panic's path charged only when it runs (the `editor` library's 1,000-row JSON parse: 59.0 million fuel to 35.1 million)
- [x] `format!` and `print!` of text over 8 KiB and lists of any length, as Rust makes them: what the host can't take in one message is made in the module; `{:?}` of text and `char` ignores the width, as in Rust
- [x] Type arguments on a type's path in a call (`Vec::<u32>::with_capacity(n)`, `W::<u8>::make()`)
- [x] `Vec`'s elements dropped with it (`IntoIter`, `drain`, `truncate` and the rest dropping exactly what they don't hand out), and with it `VecDeque`'s and `BTreeMap`'s; `v[i] = x` and `*r = x` drop the old value
- [x] `HashMap` and `HashSet` dropping their entries (when dropped, and in `clear`, `retain` and `remove`, which drops the key), and freeing their slots
- [x] A 1 MiB stack, as Rust's on wasm32 (it was 64 KiB, so a `[u64; 4096]` overflowed it), and an overflow named as one (not an out-of-bounds access) and undone for the host's next call
- [x] Qualified paths in expressions (`<u8 as Default>::default()`, `<Vec<u8>>::new()`), on a type that's a name; a trait's default method by the type's name (`Sq::name(&sq)`)
- [x] Arrays of any length (`[u8; 100_000]`; the limit was 65,536): laid out by a stride, not one field per element; long ones compared, hashed, cloned, printed and dropped in loops, `[x; n]` filled by copies that double, and a match on one looks only at the elements its arms name. An array's elements are dropped with it (they weren't), and a `for` loop's item and `while let`'s bindings at the end of each turn (all but the last leaked). `let a = [0; N]`, and a `let` of a value made for it (a call's result) that needs no drop, take no second copy in the frame
- [x] `Rc` and `Arc` freeing their block with the last reference, and `Weak` (which keeps the block, not the value)
- [x] `Send` and `Sync` in the type checker: auto traits computed from what a type holds (closures' captures, `dyn Trait + Send`, `unsafe impl`, negative impls in the library), with rustc's E0277 messages
- [x] Shared memory, atomics and a stack per thread in code generation (a mode the runtime turns on for programs that spawn); `std::sync::atomic`
- [x] `std::thread::spawn`, `join`, `Builder` and `scope`; `Arc` with atomic counts and `Mutex` with poisoning, behind a `threads = N` grant; an error for deadlocks
- [x] `RwLock`, `Condvar`, `Once`, `OnceLock`, `Barrier` and `mpsc` channels
- [x] `LazyLock` (`static T: LazyLock<HashMap<..>> = LazyLock::new(|| ..)`), `OnceCell`, `LazyCell` and `UnsafeCell`, with structs' default type parameters (`LazyLock<T, F = fn() -> T>`)
- [x] `static`s with interior mutability (`static NEXT: AtomicUsize`, `static M: Mutex<..>`): a `static` kept in memory, at one address, set by its initializer on first use (by one thread, the others waiting), and again after the host resets the heap (a mod's call, a frame)
- [x] `static mut`, used in `unsafe` code: reading, assigning, and changing it through its fields, elements, methods and `&mut`; using one, or calling an `unsafe fn`, outside `unsafe` is E0133, and moving out of a `static` or changing one that isn't `mut` get rustc's messages (E0507, E0594, E0596)
- [x] Qualified paths on any type (`<&T as Trait>::f`, `<(u8, bool) as Default>::default()`), keeping their trait: `<S as B>::f` is `B`'s when another of `S`'s traits has an `f` too (it was the first trait's); as values too (`map(<u32 as Clone>::clone)`)
- [x] The methods of the traits the compiler knows by name, called by their path: `ToString::to_string(&5)`, `<&str as ToString>::to_string(&s)`, `Clone::clone(&v)`, `Into::into(x)`, `Ord::max(a, b)`, `PartialEq::eq(&a, &b)` (as `a == b`)
- [x] A `while let` chain's bindings (`while let Some(x) = it.next() && x > 0`) dropped at the end of each turn, at `break` and `continue`, and when a later part of the chain fails (all but the last leaked)
- [x] Frame slots shared by values that aren't alive at once, as rustc's stack slots are (values of 64 bytes or more that need no drop; what a reference, an iterator or a closure can still reach stays): two 560 KB arrays used in turn fit the 1 MiB stack
- [x] Values built where they go, so a large value takes its size of the stack once: a struct literal's field in the struct, a function's result in the caller's memory, `Box::new(value)` in the box when the value can't panic (`Box::new([0u8; 2_000_000])`); indexing a boxed array or `Vec` (`b[i]`)
- [x] Frame slots shared by values that need dropping: each alive wherever its drop flag may be set, so the cleanup still finds it
- [ ] Less fuel still, toward a 1,000-row `world.entities` parse within one plugin call (10 million; 11.9 million now): an `if`'s two short arms charged as the longer one, small functions inlined in MIR (`len`, `String::new`), `&&` and `||` without a local per operand
- [ ] Threads in the browser (Web Workers, cross-origin isolation)
- [ ] Parallel queries in mods (`par_iter`), with the same results on any number of threads (after the editor)

## M8: Standard library

> Rust's `std` with Rust's paths; the operating system for programs, behind capabilities; mods stay sandboxed ([STD.md](STD.md)).

- [x] `std::panic::catch_unwind` and `std::process::exit`
- [x] `Rc`, `Arc`, `Cell` and `RefCell` (with `Ref` and `RefMut` guards, Rust's borrow panics); an `Rc`'s memory is kept until the call ends, until the freeing allocator (M7)
- [x] `std::mem` (`swap`, `take`, `replace`, `size_of`), `cmp::Reverse` in sorts, `Default` (calls, `#[derive(Default)]` values, `Type::default()`), `std::time::Duration`
- [x] `std::error::Error` (the library's errors implement it, with Rust's messages) and `Box<dyn Error>`: `?` and `into()` convert into it, and it prints
- [x] A coverage test of everyday `std` use (158 uses, 53 working in 0.0.10), and its table on the standard library page
- [x] Rust's paths for the prelude (`std::vec::Vec`, `core::option::Option`, `alloc::collections::HashMap`, ...) from any module and inside function bodies; a `std` path to what Oxeon doesn't have is an error (E0432); structs and enums declared in function bodies
- [x] `Option` and `Result`: the rest of their methods (`expect`, `filter`, `flatten`, `as_ref`, `as_mut`, `replace`, `insert`, `zip`, `transpose`, `iter`, `copied`, `unwrap_or_default`, ...)
- [x] Iterators: `flat_map`, `flatten`, `scan`, `map_while`, `fuse`, `reduce`, `find_map`, `partition`, `is_sorted`; `std::iter`'s constructors; `iter_mut()` as an iterator; ranges' `contains`, `is_empty`, `start`, `end`
- [x] Numbers: `checked_*`, `saturating_*`, `overflowing_*`, `wrapping_*`, Euclidean division, `abs_diff`, `ilog2`/`ilog10`, `next_power_of_two`, byte conversions, `from_str_radix`, `total_cmp`, `mul_add`, `TryFrom`/`TryInto` between integers and for your own types
- [x] `Vec` and slices: `drain`, `split_off`, `resize`, `extend_from_slice`, `fill`, `rotate_*`, `retain_mut`, `concat`, `join`, `chunks_exact`, ...; ranges as values (`..2`, `1..`, `..`)
- [x] Text: a `Pattern` trait (`char`, `&str`, `&String`) and the missing `str`/`String` methods (`split_once`, `strip_prefix`, `char_indices`, `insert`, `retain`, `from_utf8`, ...); `fmt::Write` for `String`
- [x] Collections: set operations and `HashMap::extend`; `BTreeMap`, `BTreeSet`, `VecDeque`, `BinaryHeap` (as sorted lists and a `Vec`)
- [x] Closures as patterns (`s.split(|c: char| c == ',')`, `char::is_numeric`), and `&[char]`
- [x] Iterators: `unzip`, `cycle`, `eq`/`ne`, `rposition`
- [x] Iterators: `IntoIterator` (with blanket impls), so `flatten`, `flat_map`, `zip`, `chain` and `extend` take collections
- [x] Pure `std`: `std::io`'s traits (`Read`, `Write`, `BufRead`), `io::Error`, `Cursor`
- [x] WASI for programs (`wasmtime-wasi`, Preview 1 for core modules), with `args`, `env`, `stdin` and `clock` granted in `[sandbox]` or by `oxeon run`'s options, kept by built executables, and checked when a module loads
- [x] `std::env`, `std::io::{stdin, stdout, stderr}`, `std::time::{Instant, SystemTime}`
- [x] `std::thread::sleep` (WASI's `poll_oneoff`, the host sleeping the thread: as long as Rust's sleep), and the buffers `std`'s calls to the operating system use freed after each call
- [x] `std::fs`, with `fs` grants mapping directories in; `std::path` (`Path`, `PathBuf`), `std::ffi::{OsStr, OsString}`, `fs::read_dir`, and `AsRef`
- [x] `==` between different types (`impl PartialEq<str> for OsStr`, `PartialEq<i32>`), as Rust's `PartialEq<Rhs>`; `str` compares with `OsStr` and `OsString` both ways
- [x] Calling `dyn Fn`, `dyn FnMut` and `dyn FnOnce` values behind a `Box` or a reference (`f()()` on a returned `Box<dyn Fn>`, `fs[i](x)`), through their method table; `dyn Fn(A) -> R` keeps its signature
- [x] A `Box<dyn Trait>` dropping its value (and freeing it): a drop slot in the method table
- [x] `impl Trait` in arguments (`f: impl Fn(i32) -> i32`, `x: impl Display`, `&mut impl FnMut(u8)`), as an anonymous type parameter
- [x] `impl Trait` in returns (`-> impl Iterator<Item = u32>`, `-> impl Fn(i32) -> i32`): the body's type, hidden
- [ ] `impl Trait` inside a return type (`-> Rc<impl Fn(&str) -> String>`): only a whole `-> impl Trait` is the body's type now, so calling the result is refused (E0618)
- [x] Closures dropping what they capture by value: a `Fn` or `FnMut` call borrows the closure, a `FnOnce` call (whose body moves a capture out) consumes it
- [x] A closure moving a capture out refused wherever it must be `Fn` or `FnMut`, not only given to a bounded parameter: returned as `-> impl Fn()`, made a `Box<dyn Fn()>`, `Rc<dyn Fn()>` or `&dyn Fn()`, put in a `Box<dyn FnMut()>` field (accepted before, and a boxed one called twice dropped what it moved twice); rustc's E0525 for a closure held by a variable, E0507 for one written there
- [x] `std::net::TcpStream` going out (`connect`, `Read`, `Write`, timeouts, `shutdown`, addresses), where `net = { connect = [..] }` grants, through host functions of Oxeon's own (WASI Preview 1 has no connect); `SocketAddr`, `IpAddr`, `Ipv4Addr`, `Ipv6Addr`
- [x] `std::net::TcpListener` (`bind`, `accept`, `incoming`, `local_addr`), where `net = { listen = [..] }` grants; `Read` and `Write` for `&mut R`
- [x] `std::net::UdpSocket` (`bind`, `send_to`, `recv_from`, `connect`, `send`, `recv`, peeking, timeouts, options, `try_clone`), bound where `listen` grants and sending where `connect` grants or to whoever it has heard from
- [x] TLS through the host: the built-in `native_tls` crate (`TlsConnector`, `TlsStream`, `Certificate`, root and verification options) over a connection the program opened, done by the host with rustls (aws-lc-rs) and Mozilla's roots, refused to mods; `#[cfg(..)]` decided as rustc does for `wasm32-wasip1`, with `oxeon` set, so one source builds with both
- [x] `("host", 8080)` inferring `u16` through `ToSocketAddrs` (`TcpStream::connect(("localhost", 8080))`): a tuple or a reference passed where a bound is expected takes its unsolved parts from the only impl it could be
- [x] `Vec::resize`, `fill` and `vec![x; n]` with `memory.fill` and `memory.copy` for `Copy` elements, as fast as Rust's; bulk copies cost fuel by the byte (one per 16)
- [x] A program's `max_memory` above 64 MiB: its module declares the sandbox's limit as its maximum (64 MiB stays the default, and a mod's)
- [x] A faster `String::from_utf8` (32 ASCII bytes at a time, a multi-byte sequence at once: `read_to_string` from 476 to 3,596 MB/s), and `std::str::from_utf8`
- [x] Gaps `std::thread`'s tests hit: `split_at_mut` (on a `Vec`, a slice or an array), and `let v: Vec<_> = it.collect()` deciding the elements before the statements after it use them (`(0..3).map(|i| thread::spawn(..)).collect()`, then `h.join()`)
- [x] 128-bit integers (`u128`, `i128`: two `u64`s in memory, their operators calls of the library's functions), and with them `Duration::as_millis`, `as_micros` and `as_nanos`; copies of up to 64 bytes as loads and stores rather than `memory.copy` (3 times faster for small structs)
- [x] Non-`move` closures that move a capture capture it by value, as Rust's do (they got E0507), shorthand fields (`|| Job { name }`) included; a closure that moves out of what it captured can't be called twice
- [x] A generic `impl From<T> for X<T>` satisfying `T: Into<X<T>>` bounds (it broke `Into`-bound checking): an `Into` bound needs a `From` for its target, and `from` is chosen by the type it gives; the library's `From<T>` for `Option`, `Box`, `Rc`, `Arc`, `Cell`, `RefCell`, `Mutex` and `RwLock`
- [x] `Vec::clone`, `extend_from_slice` and `to_vec` of `Copy` elements in bulk (they cloned an element at a time: a `String`'s `clone` cost fuel by the byte), and so a `String`'s `clone`
- [x] The free-list allocator (threads, `fuel = "unlimited"`) rounding a large block up to a power of two (a 130 MiB `Vec` took 256 MiB): above 4 KiB, four size classes to each power of two, so a block is at most a quarter bigger (160 MiB)
- [x] An integer literal taking a map's key type in a lookup (`map.get(&(1 << 40))` for `u64` keys made the key an `i32`, and missed), in `HashMap`, `HashSet`, `BTreeMap` and `BTreeSet`
- [x] 128-bit integers in `{:x}`, `{:X}`, `{:o}` and `{:b}` (with `#`, widths and zeros; an `i128` as its two's complement bits)
- [x] 128-bit arithmetic inline rather than as calls (a `u128` multiply-add took 60 ns, 23 times a `u64`'s; now 9.8 ns): `+ - * & | ^ << >> ! -x`, comparisons and casts between integers; division stays a call
- [x] Coercion to `Box<dyn Trait>` in `if` and `match` arms (`if bad { Err(Box::new(e)) } else { Ok(1) }` for a `Result<_, Box<dyn Error>>`), in `Option`s and tuples too
- [x] `Vec::from` an array, a slice or a `&str` (`Vec::from([1, 2])`), a `String`, and `array.into()`
- [x] `HashMap::from`, `BTreeMap::from` and `HashSet::from` an array (`HashMap::from([(1, "a")])`), and `BTreeSet::from`
- [x] `HashSet::into_iter` (`set.into_iter().collect()`, `for x in set`)
- [x] Lock guards printing what they guard (`println!("{}", lock.read().unwrap())`): `RwLock`'s guards with `{}` too
- [x] Trait methods through `Deref` when the type itself doesn't implement the trait (`cell.borrow().clone()` clones the `String`, `m.lock().unwrap().clone()` the value)
- [x] `Rc`, `Arc`, `Ref`, `RefMut` and the lock guards printed as what they point to with the placeholder as written: `{:>8}`, `{:08.3}`, `{:+05}`, `{:*<6}` and `{:#?}` were ignored
- [x] Mods refused the OS layer by the compiler and the plugin, as the runtime refuses it: `Target::Mod` (the plugin's mods, `[package] kind = "mod"`, and in the language server a file with a game's bindings); naming `std::fs`, `std::env`, `std::net`, `std::thread`, `std::process`, standard input and output or the clocks is an error where it's named, and a mod's module that still imports the OS is refused
- [x] `dyn Display` and `dyn Debug` of anything that prints (numbers, text, `Vec`s, types with their own `fmt`; `Vec<Box<dyn Display>>`), with the placeholder's width, and their `to_string()`; `eq`, `ne`, `lt`, `le`, `gt` and `ge` as methods (`a.lt(&b)`)
- [x] `as` casts to a `dyn` type (`&p as &dyn Shape`, `Box::new(p) as Box<dyn Shape>`), as the coercion they write
- [x] Trait methods by path through a type (`P::clone(&p)` with `#[derive(Clone)]`, `String::clone`, `u8::eq`, `Option::<u8>::eq`, `u64::cmp(&5, &x)`) and with the trait's argument written (`Into::<u64>::into(x)`, `TryInto::<u8>::try_into(x)`, `AsRef::<str>::as_ref(&s)`, whose result was unknown, so a borrowed temporary looked used after its statement)
- [x] The OS layer left out of completions in mods, from the compiler's list of what mods are refused: `std::` in a mod doesn't offer `fs`, `env`, `net`, `thread` or `process`, nor `path.exists()` after a dot
- [x] Iterator types at Rust's paths (`std::str::Chars`, `std::slice::Iter`, `std::collections::hash_map::Keys`, `btree_map::Entry`, ...) and `Peekable<I>` with Rust's one parameter (`next_if`, `next_if_eq`, `peek_mut`); `VecDeque`'s `rotate_*`, `insert`, `remove`, `append` and `drain`
- [x] `Copied<I>` and `Cloned<I>` with Rust's one parameter: an impl's parameter decided by a bound (`impl<'a, I: Iterator<Item = &'a T>, T> .. for Copied<I>`), at calls, in default methods and in resolving `Item`
- [ ] `Map`, `FilterMap`, `FlatMap`, `Flatten` and the other closure adapters with Rust's parameters (`Map<I, F>`, not `Map<I, F, B>`): a parameter decided by an `Fn` bound's result
- [x] Unicode `char`s: `is_alphabetic`, `is_numeric`, `is_whitespace`, `is_uppercase`, `is_lowercase` and `str`'s `to_uppercase`/`to_lowercase` from tables generated from Rust's own `char` (Unicode 18), `char::to_uppercase`/`to_lowercase` as iterators, `Chars::as_str`
- [x] `HashMap`'s and `BTreeMap`'s `entry` as Rust's: `or_default`, `or_insert_with_key`, and `Entry::Occupied`/`Entry::Vacant` to match (`OccupiedEntry`, `VacantEntry`)
- [x] Struct update syntax (`Config { verbose: true, ..base }`, fields moved out of `base` as in Rust) and labeled blocks (`'found: { .. break 'found v }`)
- [x] `?` in a closure converting the error through `From` (it passed the error on unconverted, read as the wrong type), `to_string` on a generic `T: Display`, and `Box`'s `as_ref`/`as_mut`
- [x] Arrays as `IntoIterator` in generic code (`summarize([1, 2])`, `v.extend(&[1, 2])`, `.chain([x])`), `FromIterator::from_iter` taking an `IntoIterator`; slice iterators that outlive the call that made them; iterators' borrows checked (`v.push(..)` while `v.iter()` is used)
- [x] `for x in items` over a generic `I: IntoIterator`
- [x] `&mut I` as an iterator (`impl Iterator for &mut I`) and `by_ref()`: `f(&mut it)`, `it.by_ref().take(n)`, adapters on an `r: &mut I`
- [x] Items collected through `by_ref()` borrow what the iterator borrows, not the iterator (`let head: Vec<&str> = it.by_ref().take(2).collect();` kept `it` borrowed while `head` lived, and not the `Vec` it read)
- [x] `get`, `get_mut` and their `unchecked` forms with a range (`v.get(1..)`, `s.get_mut(..2)`) on arrays, slices and `Vec`s
- [x] `dyn Iterator<Item = T>` (boxed or borrowed: `next` through the method table, the adapters through `impl Iterator for Box<I>` and `&mut I`, `for` loops), and `dyn Trait<Assoc = T>` for any trait; a method table leaves out what a `dyn` can't call (`self` by value, generic methods)
- [x] Slices' `sort_by_cached_key`, `partition_point`, `select_nth_unstable`, `dedup_by`, `is_sorted` and `is_sorted_by_key`, `rchunks`, `chunk_by` and `split`, `chunks_exact(n).remainder()`; `is_sorted` false with a NaN
- [x] `str`'s `rsplit`, `rsplitn`, `rsplit_terminator`, `split_inclusive`, `rmatches`, `rmatch_indices`, `split_ascii_whitespace`, `split_at` and `escape_default`; `char_indices().rev()` and `split(..).rev()`
- [x] Integers' `reverse_bits`, `swap_bytes`, `to_be`/`to_le`/`from_be`/`from_le`, `isqrt`, `checked_ilog2`/`checked_ilog10`, and unsigned `div_ceil` and `midpoint`
- [x] Arrays of any length as `IntoIterator`, by value and by reference (`impl<T> IntoIterator for [T; _]`): arrays of arrays flattened (`[[1, 2], [3, 4]].into_iter().flatten()`, `grid.iter().flatten()`, `g.iter_mut().flatten()`) and `flat_map` to arrays; `[T; _]` in a `let`'s type
- [x] `.rev()` on `flatten` and `flat_map` (`DoubleEndedIterator` for `Flatten` and `FlatMap`, from both ends at once)
- [x] `std::borrow`: `Cow` (of text and of slices: `to_mut`, `into_owned`, `Deref`, printing, `From`), `ToOwned` and `Borrow`; slice methods through `Deref` (`c.len()` on a `Cow<[T]>`)
- [x] Found by probe programs: `collect()` as a function argument (`v.push(it.map(|t| t.parse().unwrap()).collect())`), operators on references (`impl Add<&V> for &V`), generic functions returning closures, and `char` ranges (`'a'..='z'`)
- [x] Trait constants in generic code (`Self::SIDES`, `T::SIDES`, `<Sq as Shape>::SIDES`, a trait's default value), and an impl's left-out trait argument as `Self` (`impl Sum for Money` is `Sum<Money>`, which #323's check refused)
- [x] `cloned()`/`copied()` results not taken for borrows of what they were called on (a parser's `fn next(&mut self) -> Option<Tok<'a>>`), and a blanket impl's method on an integer literal (`3.describe()`)
- [x] An array of characters as a pattern (`s.split(['.', '!'])`, `trim_matches(['x', 'y'])`), which the closure impl took for a function
- [x] `try_fold` and `try_for_each` (on `Option` and `Result`), and `VecDeque::from`/`BinaryHeap::from` an array
- [x] Found by probe programs: `BTreeMap`/`BTreeSet` lookups by a borrowed key (`m.get("a")` on a `BTreeMap<String, _>`), indexing a `BTreeMap` and a `VecDeque`, `String::drain`, `copy_within`, `std::hint::black_box`, the `UnwindSafe` bounds; Rust's messages and order for out-of-range slicing and text off a character boundary (`range start index 5 out of range for slice of length 1`, `start byte index 1 is not a char boundary; it is inside 'é' (bytes 0..2 of string)`), and a panic's place as Rust gives it (`[` for `Index`, a `#[track_caller]` method's name for `o.unwrap()`, the frames of a backtrace)
- [x] Found by probe programs (round 2): a trait's methods for slices, arrays and numbers (`impl Stats for [i64]` called on a `Vec` or a slice, `impl Twice for i64` on an untyped `let x = 21`), `BTreeMap::range` and `BTreeSet::range`, `bytes().len()`, `IntoIterator` for `&Option` and `&Result` (`iter().flatten()`); an array's `into_iter()` and a slice pattern's elements (`[a, b] = parts[..]`) hold what the elements hold, not a borrow of the array or `Vec`; `a.cmp(&b)` and `a.max(b)` leave an integer's type to what comes later
- [x] Found by probe programs (round 4): Rust's `Extend` trait for the collections and `String` (`partition` into any `Default + Extend`, so `&f64`s into a `Vec<f64>`; an untyped `Vec::new()` takes its element type from `extend`), `downcast_ref`, `downcast_mut`, `is` and `Box::downcast` on `dyn Error`, `bool::then_some` and `then`, `checked_add_signed` and the other mixed-sign integer methods, and a string's line continuation (`\` at the end of a line)
- [x] Found by probe programs (round 5): a derived `Clone` of an enum in a loop (`t.clone()` read as moved the second time round), `BTreeMap::iter_mut`, `values_mut` and `for (k, v) in &mut map`, and a closure changing what a `&mut` that isn't `mut` points at (`std::iter::from_fn(|| self.chars.next_if(..))`, `|| r.n += 1`), which takes it by a unique borrow as Rust's does
- [x] Found by probe programs (round 6): `sum` and `product` of `Result`s and `Option`s (the values added up, or the first `Err` or `None`), `sort_unstable_by_key` with a key that owns something (`|w| w.to_lowercase()`), and a generic method returning a value of a type parameter (`-> Option<K>`, a key's clone) taken as borrowing `self`
- [x] Found by probe programs (round 8): ranges printed with `{:?}` (`1..3`, `2..=4`, `..5`), a `dyn Trait` printed through its `Debug` or `Display` supertrait (`Box<dyn Shape>` with `trait Shape: Debug`), named functions as `dyn Fn` (`Box::new(f64::sqrt)`, `&shout`, a generic function's instance, as `FnMut` and `FnOnce` too), a generic function declared in a method of a generic impl (it took the impl's parameters, E0282), `Clone` for `HashMap`, `HashSet`, `BTreeMap`, `BTreeSet`, `VecDeque` and `BinaryHeap`, `into_keys` and `into_values`, `.rev()` on a `BTreeMap`'s `iter()`, `keys()` and `values()`, `v.into()` from a `Vec` to a `VecDeque` or `BinaryHeap` (with `"b".into()` inside it told its target), `&[&[1.0], &[2.0, 3.0]]` as a `&[&[f64]]`, `i.to_string()` leaving the number's type to what comes later, `RefCell::try_borrow`/`try_borrow_mut` giving a `Result` (`BorrowError`, `BorrowMutError`, Rust's panic messages), and in a trait's default method a parameter bounded by `IntoIterator<Item = Self>` and a closure using `Self`
- [x] Found by probe programs (round 9a), results that were silently wrong: `sum` and `product` of integer literals into a 64- or 128-bit total (`(1..=5).product::<u64>()` gave 0: the literals stayed `i32`s), and `{:#?}` of `HashMap`, `BTreeMap`, `HashSet`, `BTreeSet`, `VecDeque` and `BinaryHeap`, and through `Rc`, `Arc`, `Cow`, `Ref`, a lock and its guard, and a range's ends, on one line where Rust breaks it over lines
- [ ] `Box<[T]>` from a `Vec` (`vec.into()`, `into_boxed_slice`), and `.rev()` refused while type checking (not only when compiling) on an iterator without `next_back`
- [ ] `{:x?}` and `{:X?}`: `Debug` with integers in hexadecimal (`[a, ff]`)
- [ ] `Debug` for `RefCell` and `Cell`, and `.into()` from an array to a `HashMap`, `BTreeMap`, `HashSet`, `BTreeSet` or `VecDeque` (`let h: HashMap<i32, i32> = [(1, 2)].into()`: an array's `into()` is always a `Vec` today)
- [x] Borrows through a reference held in a field keep that reference's lifetime (an iterator's `next` returning `&'a str` from `self.bag`), and a method named as a field is what a path names (`map(Vec::len)`)
- [x] `Option::as_deref`/`as_deref_mut`, `Deref` for `Box` in generic code (a trait's method on a boxed `Self` takes the box)
- [x] Fields through a generic `Deref` bound (`t.v` for `t: &T`, `T: Deref<Target = N>`, with `T` a type of the program's, a reference, a `Box` or an `Rc`), `Deref` for references, and a bound fixing a supertrait's associated type (`T: DerefMut<Target = N>`)
- [ ] A method called on a reference that only the reference's own `Deref` impl has (`(&node).deref()`, where `Node` isn't `Deref`)
- [x] `std::process::Command` (`output`, `status`, `spawn`, `Child` with piped `stdin`, `stdout` and `stderr`, `wait`, `try_wait`, `kill`, `wait_with_output`, the environment and `current_dir`, `get_args`/`get_envs`, `Stdio::from` a child's pipe; `process::id`, `abort` and `ExitCode` without a grant) for programs, running only what `process = [..]` lists, by name on the host's `PATH` or by path, without a shell; a clean environment (a fixed `PATH`, the granted variables; `PATH`, `LD_*`, `DYLD_*` and other variables that choose code refused), a tool in or reached through a writable `fs` folder refused, `current_dir` confined to the program's directories, held output bounded by the program's memory
- [x] A browser shim for the OS layer (console, in-memory files, `performance.now()`): programs on the web runtime get their output, arguments, variables, clocks and in-memory directories; the network and threads are refused when they load
- [x] `OsString::to_string_lossy` (and `OsStr`'s, `Path`'s), and `fs::write` of a byte string or an array (`fs::write(path, b"..")`)
- [x] `std::panic::set_hook` and `take_hook` (a hook the panic's message goes to instead of standard error), `PanicHookInfo` and `Location`
- [x] `[CONST; N]` of a type that isn't `Copy` (the constant made again for each element), `Default` for arrays, and `cmp`/`partial_cmp` on arrays
- [x] `std::array::from_fn` (its length from the type where the array goes), and arrays' own `map`, `each_ref` and `each_mut`
- [x] `max`, `min` and `clamp` on types that derive or implement `Ord` (`p.max(q)`, `P::max(p, q)`), and on tuples, text, `Option`s and arrays
- [x] `Rc<dyn Trait>`, `Arc<dyn Trait>`, `Rc<RefCell<dyn Trait>>` and `Arc<Mutex<dyn Trait>>` (Rust's `CoerceUnsized`: by `let`, `vec![]`, `as`, arguments and branches; counts shared with the concrete `Rc`, the value dropped and freed through its method table, `size_of_val` of a `dyn`, `Rc<dyn Display>` printed); and, found by probe programs (round 9): a supertrait met by a blanket impl or the compiler's formatting (`trait C: Any`, `trait C: Debug` for `Vec<T>`), a written `impl<T> Copy for Id<T> {}` (refused, as E0204, for a field that isn't `Copy`), and `for x in &s` over an `impl IntoIterator for &S`
- [ ] Found by probe programs (round 9), still open: `len` of a user's `impl ExactSizeIterator for C {}` (a trait's default method calling `Iterator`'s `size_hint` on `self`), a default type parameter (`struct W<T = i32>` used as `W`), `Err("zero")?` into a `Box<dyn Error>`, and `Rc::downgrade` and `Weak` of an `Rc<dyn Trait>` (and `Arc`'s)

## M9: Modular compiler

> The library as Oxeon source, found by the compiler through lang items; mods and programs as two targets; no module over 1,500 lines ([ARCHITECTURE.md](ARCHITECTURE.md)).

- [x] Lang items (`#[lang = ".."]`) declared in the library; the compiler finds the library's types, traits and functions through them, not by name
- [x] Intrinsics (`#[intrinsic]`) declared in the library, in place of the compiler's matches on `__` names
- [x] `check.rs` and `build.rs` split into modules by construct; MIR passes behind a pass list
- [x] `resolve.rs`, code generation's `lib.rs` and `emit.rs`, and the formatter's `layout.rs` split into modules by pass and concern
- [x] The standard library's source as `.ox` files in `library/core`, `alloc`, `std` and `bevy`, its generated code checked in; `prelude.rs` only puts it together
- [x] The library a crate of its own: its names and a program's are apart, and a program's items shadow the library's, as Rust's prelude
- [x] The library's names resolved once per process, and programs resolved on top of them
- [x] The library's signatures collected once per process, and programs checked on top of them
- [x] The library's function bodies checked once, on first use and against the library alone, then reused; its structs' layouts and closures collected for MIR once
- [ ] The library's resolved and checked results cached on disk, so `oxeon` starts warm
- [ ] `core`, `alloc`, `std` and `bevy` as crates of their own (`Oxeon.toml` each), with Bevy's types and the game's bindings in `bevy`
- [x] `oxeon-host`: one table of host imports, their signatures and what allows each (a mod's capability, a program's grant), read by code generation, the sandbox check and both runtimes; tests check the native runtime links each with its signature and the browser gives what it says
- [ ] Targets (`Mod`, `Program`), and `oxeon-ecs` holding mods' ECS rules
- [ ] `oxeon-resolve` and `oxeon-fmt` as their own crates
- [ ] The type checker's `FnCx` split into inference, results and context, and its expression `match` broken up by kind
- [ ] The last modules over 1,500 lines: MIR's `build/expr.rs` (its expression `match`), `borrowck.rs` and the language server's `lib.rs`

## M10: Hosts

> Rust you can change while it runs: mods that move into Rust unchanged, and Bevy as the first of several hosts ([DIRECTION.md](DIRECTION.md)).

- [x] Explicit imports in mods (`use bevy::prelude::*;`, `use crate::Health;`), and every example mod compiled by `rustc` in its game, its output compared with the mod's
- [x] README, DESIGN.md and the home page lead with iteration; Bevy as the first host, not the only one
- [x] A path into a crate a mod doesn't have (`use bevy::prelude::Nope;`) is an error in the mod, not only under `rustc`
- [x] A mod's own item at its root shadows the game's of that name (`struct Health` beside the game's `Health`), as an item shadows a glob import in Rust, and an explicit import beats the game's names; an import beside an item of its name is E0255
- [ ] `oxeon export`: a mod as a Rust module; "Move to Rust" in the language server
- [ ] Reload and frame times measured against hot-patching (`subsecond`)
- [ ] The host table open to hosts other than Bevy: a Rust program declares the functions and types scripts may use, and gets their bindings (a Bevy game does so for its resources' methods with `expose_method_to_mods`) (after the editor)
- [ ] An embedding crate without Bevy (compile, load, call, hot-reload, sandbox), with the Bevy plugin on top of it (after the editor)
- [ ] A plain Rust host, as an example with a test (after the editor)
- [ ] A macroquad host, as an example with a test (after the editor)

## M11: The editor

> A minimal editor for Bevy games, built with Bevy and extended by plugins written in Oxeon ([EDITOR.md](EDITOR.md)).

- [x] First thin step: attach to a headless game over BRP with the companion plugin; the command line; one command that reads an entity; tested against dodge, the reference game, with the companion in a build for development (`editor/dodge`)
- [x] The editor's API spec for the first building blocks: small, documented and versioned ([editor/API.md](editor/API.md))
- [x] The companion's time per frame (`session.timing`, `:timing`: the frame and BRP's share of it) and the game's access limits (read-only, hidden components and resources), enforced before BRP runs a request
- [x] Packages depending on packages, with plugins calling each other's code (the editor's plugins build on one another): mod packages build with their dependencies into one module (`oxeon build`), and a dependency's systems run when the mod's `plugin` reaches the dependency's, every way Bevy's `App` does (`common::plugin(app)`, `app.add_plugins(MyPlugin)`, `app.add_plugins(common::plugin)`, tuples, `fn f(n: u32, app: &mut App)`, `Self::setup(app)`); a dependency's resources and components are shared between the loaded mods depending on it, by crate name and compatible version (`common@0.1`), a copy laid out otherwise refused
- [x] A system added by path is scheduled: a module path (`add_systems(Update, s::tick)` with `mod s` in the same file), `self::`, `crate::`, `super::`, a `use`d name, and tuples of these, by what the path names
- [x] Host events and callbacks: a mod's observer (`app.add_observer` with a function taking `On<E>`) runs when the game triggers an event it gives mods (`expose_event_to_mods`), the host calling back into the mod with the event's fields
- [x] Host events and callbacks, lifecycle: Bevy's lifecycle events for mods' observers (`On<Add<T>>`, `Insert`, `Discard`, `Remove`, `Despawn`), of the game's components and the mod's own, and the game's events holding an `Entity`
- [x] Host events and callbacks, triggered by mods: `commands.trigger(..)` of the game's events and of a mod's own (`#[derive(Event)]`), heard by every mod that declares it the same way; nesting and per-frame limits
- [x] Host events and callbacks, one entity: a mod's `commands.entity(e).observe(f)` runs `f` only for the events targeting `e` (the game's `EntityEvent`s, lifecycle events), despawned with it and when the mod unloads or reloads
- [x] Host events and callbacks, bundles: a tuple a mod spawns or inserts goes in as one bundle (an observer of `Add<(A, B)>` runs once for it, as in Rust)
- [x] Host events and callbacks, closures: a closure as an entity's observer (`commands.entity(e).observe(move |ev: On<E>, ..| ..)`), each observer keeping its own copy of its captures (plain data), freed with it; a borrowing closure refused (E0373)
- [x] Host events and callbacks, owned captures: closure observers capturing what owns memory (`String`, `Vec`, `Box`, and `Option`s and the mod's own types of them), kept in the mod's memory for each call and dropped once when the observer goes; an `FnOnce` closure refused (E0525)
- [x] Host events and callbacks, the rest: closure observers, closure systems and `Local`s keeping the library's collections (`HashMap`, `HashSet`, `VecDeque`, `BTreeMap`, `BTreeSet`, `BinaryHeap`); `Cell`/`RefCell` in `Local`s; `Rc` (and `Cell`/`RefCell` in closures) refused as rustc refuses them (E0277, not `Send`/`Sync`)
- [x] Host events and callbacks, `Arc`: closure observers, closure systems and `Local`s holding an `Arc` (of what's `Send + Sync`: `Mutex`, `RwLock`, atomics), kept with the clones it shares its value with across calls (`Arc::strong_count` as in Rust, the value dropped once with its last holder); tested against the same code compiled by rustc in a Bevy app
- [x] Host events and callbacks, `std::sync::Weak`: closures and `Local`s holding a `Weak` of a kept `Arc` (`upgrade` while an `Arc` is kept, `None` once the last went and the value was dropped; `strong_count`/`weak_count` and `Weak::new()` as in Rust); tested against the same code compiled by rustc in a Bevy app
- [x] Edit log: every live edit of a component recorded in the editor (`world.set`, `:set`), from what to what; reverting one or all, and edits the game overwrites marked so, never shown as applied
- [x] Edit log, kept: an edit of an entity of the game's scene file written into it (`log.keep`, `:keep`; the file named with `session.scene`, `:scene`), in Bevy's own `.scn.ron` format, sorted so diffs stay small; entities the game's code spawns refused as live only
- [x] Bevy UI components for mods, enough to build panels: `Node` and its layout types, `Text`, `BackgroundColor`, `BorderColor`, `ChildOf` for nesting, Bevy's constructors and defaults
- [x] Buttons for mods: `bevy_ui_widgets::Button` and its press (`Activate`, through observers; `oxeon-game` has Bevy's widgets and UI picking, so a `[game]`'s buttons click too), `Query::get` and `get_mut` to find a node by its entity, borrowing the query as rustc does
- [x] Children and fonts for mods: `with_children`, `with_child` and `children!` (nested, and replacing an entity's children as Bevy's does), `Children` to read in queries, `TextFont`'s size and weight; tested against the same code compiled by rustc in a Bevy app
- [x] Images and fonts for mods: `ImageNode` (Bevy's constructors, its default's transparent image), `TextFont`'s font (a handle, a family name, families, a generic family); tested against the same code compiled by rustc in a Bevy app
- [ ] Bevy UI for mods, the rest (`Node`'s grid fields and `FontSource::List`, with any type holding itself through a `Vec`, are done): `Query::get` and iteration on a `&Query`/`&mut Query` a helper is lent, captured by a closure, or passed through a function pointer or `dyn Fn` and a query moved into a closure (`move`, the system's own) are done
- [x] Mods: returning a lent query from a function (`-> &Query<..>`, `Option<&Query<..>>`, `Option::unwrap` on one, a closure capturing one), and assigning a lent query's variable a second time (`cur = b`)
- [x] Grants for editor plugins: what each plugin may do through the editor (`editor = ["read", "edit"]` in its `Oxeon.toml`'s `[sandbox]`: `read`, `edit`, `sessions`, `scene`, `full`), checked by the core before each call and where it takes effect, so a command a plugin runs has the plugin's grants; refused with `not_granted`
- [x] Plugin installer with a lockfile, an API-level check and grants: `:inspect` shows what a plugin (a folder or `git+<url>`) asks for, `:install <source> <grants>` records the approved ones in `Plugins.lock` (with its version, git commit and API level), and a loaded plugin has the approved grants, refused when it asks for more or targets an API level the editor doesn't support
- [x] Plugin installer, the rest: removing a plugin by command (`:uninstall <name>`: out of `Plugins.lock` and the running editor, its panels closed and its commands removed), and a digest of a folder plugin's files (`digest = "sha256:.."` in `Plugins.lock`, shown by `:inspect`; a folder changed since is marked `changed` by `:plugins` and still loads with the grants approved)
- [x] Grants for editor plugins, the machine's: `fs`, `net` and `process` in a plugin's `[sandbox]`, for the plugins the editor runs (shown by `:inspect`, approved per kind, pinned in `Plugins.lock`, `grants_grew` when they grow; folders in the plugin's own, never the editor's configuration folder or another plugin's folder to write)
- [x] Edit log, replayed one at a time (`log.replay`, `:replay`, `:step`, `:back`, `:replay_end`): from all reverted, one edit forward or back, the current one shown; into the next run of the game by stable id; edits it can't make skipped and listed with why
- [x] Resource edits: read and changed (`world.get_resource`, `world.set` with `resource`; `:resource`, `:set_resource`), logged, reverted and replayed like a component's, and kept in the scene file's resources
- [x] Moving an entity the game's code spawns into the scene file (`scene.move`, `:move`): written under a stable id with every component the game can serialize, the rest listed; the user removes the spawning code
- [x] Scene writing to `.scn.ron`, the rest: values holding asset handles, kept by their asset path (`Path("ship.png")`), as Bevy writes them; a handle to an asset made at run time refused, with the reason
- [x] Plugins running in the editor: the editor's Bevy app (`editor/app`, with `oxeon-editor`) adds `OxeonPlugin` with fuel, memory and time limits of its own and loads every plugin in `Plugins.lock` at start, checked again and built from what was checked, with its dependencies (path ones inside its folder, git ones pinned by its `Oxeon.lock`), a compiler panic that plugin's failure; no editor calls and no UI yet; tested headless with a plugin whose system runs and ones refused for grants that grew or another API level ([EDITOR.md](EDITOR.md), "Running in the editor")
- [x] A deadline for building a plugin at start, so a compile that never ends can't hold the editor's start: 30 s a plugin by default (`oxeon-editor --build-deadline <seconds>`, `PluginBuild`), a plugin past it refused (`build_timed_out`) and the editor started without it
- [x] Editor calls from plugins: the `oxeon_editor` host module (`call`, `response`) in `oxeon-host`, given only by the editor's app, each call made as the plugin with its approved grants (`Editor::call_as`); the `editor` library (a JSON value, typed calls); a security review
- [x] Plugins' commands: `command.register` from a plugin, its handler (a public function) run as the plugin by `command.run` and the command line, a name registered again by its plugin replaced; names kept to the plugin's namespace, re-entry refused (`reentered`), per-frame limits the plugin's
- [x] Events for plugins: the spec in [editor/API.md](editor/API.md) ("Events"), and the core's events `core.session_attached`, `core.session_detached`, `core.session_lost`, `core.edit_applied` and `core.edit_reverted`, queued by the core during a call (bounded) and triggered in the editor's world once per frame, in order, for plugins' observers (`On<editor::EditApplied>`), each needing `read`; only the editor triggers them
- [x] The selection: `selection.set`, `selection.get` and `:select` (entities of one session, the editor's state, needing `read`), and `core.selection_changed` for plugins' observers ([editor/API.md](editor/API.md), "The selection")
- [x] Reloading plugins as their files change, their commands replaced (those no longer registered removed) and their panels closed first (`Editor::plugin_unloaded`): folder plugins watched twice a second, checked again with the grants approved, built on a thread of their own; a version refused or not compiling leaves the old one running
- [x] The `editor` library from the compiler, for packages with `[editor]`, so `oxeon check` and the language server know `editor::`
- [x] The editor's own names (`editor::Theme`, its events) for `oxeon check` and the language server: the app's bindings, generated into the library and kept current by a test
- [x] Typed calls for every level-0 call in the `editor` library (`editor::session::attach`, `editor::world::get_resource`, `editor::log::replay`, `editor::scene::move_entity`, ...)
- [x] The editor's UI, panels: the docks and the command line as Bevy UI, panels (`ui.panel`, `ui.close`, `ui.panels`; `:panels`, `:hide`, `:show`), the core's own nodes out of plugins' reach and each panel its plugin's (`HiddenFromMods`, `OwnedByMod`); tested headless ([editor/API.md](editor/API.md), "UI")
- [x] Panels isolated from other plugins' queries: another plugin can't read or write a panel's nodes (`Text`, `Node`, `BackgroundColor`)
- [x] The editor's UI in a window: the docks and panels drawn with the theme, the centre's lines and answers, keys on the command line (`:`, Enter, Escape, Backspace, Up and Down), clicks on plugins' buttons through picking; `--headless` or without a display as before
- [x] The command line's cursor (Left, Right, Home, End, Delete, editing where it is) and pasting (Ctrl+V, Cmd+V, Shift+Insert)
- [x] The editor's UI, the rest: the wheel scrolls the centre and each panel under the cursor (the centre keeping its newest line in view until scrolled back), and dragging the splitter between a dock and the centre resizes the dock (at least 120 px, the centre at least 200 px); tested headless
- [x] The docks' sizes saved with the editor's configuration (`docks.toml`, written when a drag ends), so the next start keeps them
- [x] The theme: `editor::Theme` as a resource, `core.default`, `theme.define` with its contrast check (`low_contrast`), `theme.set`, `:theme` ([editor/API.md](editor/API.md), "Theme")
- [x] `core.theme_changed`, through the events' queue, for plugins' observers to restyle
- [x] The first panel, the edit log, as an example plugin (`editor/examples/edit_log`): made with `ui.panel`, styled from the theme, refreshed on `core.edit_applied` and `core.edit_reverted`; tested headless against dodge
- [x] The theme example, a theme plugin to copy (`editor/examples/light_theme`): a light theme defined with `theme.define` and chosen at start, every checked pair at 7:1; tested headless against dodge beside the edit log
- [x] Listing a game's entities for a hierarchy: `world.entities` (each entity with its stable id, `Name`, parent and `12v0` form, Bevy's resources left out), `core.entities`, `editor::world::entities` and `editor::session::list` ([editor/API.md](editor/API.md), "Listing entities")
- [x] The `editor` library's JSON parsed in less fuel: 1,000 `world.entities` rows (75 KB) from 59.0 million fuel to 23.1 million (bytes read in place, strings copied as slices, numbers checked by hand), then 11.9 million with the compiler's fuel work; a test holds it under 15 million
- [x] `world.entities` without Bevy's observers and registered systems (unreflected markers BRP can't filter by): the companion marks them `Internal`, and the core filters them out
- [x] The hierarchy panel as an example plugin (`editor/examples/hierarchy`): the attached game's entities as a tree from one `world.entities`, named as the command line names them; tested headless against dodge
- [x] The inspector panel as an example plugin (`editor/examples/inspector`): the first selected entity's components and values from one `world.get`, read-only, following `core.selection_changed`; tested headless against dodge
- [x] Selecting from the hierarchy (a row pressed sets the selection, the selected rows show it) and editing numbers in the inspector (`-` and `+` through `world.set` and the edit log, `editor::world::set`); tested headless against dodge
- [x] Text fields for plugins (`editor::TextField`, the core editing and drawing it, `editor::TextSubmitted` on Enter; no keys reach plugins) and editing strings, numbers and bools in the inspector by typing; tested headless against dodge
- [x] Spawning entities from plugins: world.spawn, undone by a despawn in the edit log
- [x] The duplicate tool as an example plugin (`editor/examples/duplicate`): the command `:duplicate` copies each selected entity with `world.get`, then `world.spawn` (less what spawn refuses, `ChildOf` kept), one edit-log entry per copy, the copies selected; tested headless against dodge
- [ ] A keymap plugin, as an example to copy and change
- [x] The hierarchy example pages through all of a game's entities across frames (500 a frame, collected in the plugin; the tree is built once when the last page is in, the panel showing the last complete tree meanwhile; tested against a 1,200-entity game)
- [x] Long lists within one call's fuel: `world.entities`, `log.list` and `selection.get` in pages (`offset`, `limit`, at most 500 rows, about 6 million of a call's 10 million fuel; `truncated` counts the rest), `entities_page`, `list_page` and `get_page` in the `editor` library; a plugin reads 1,200 entities in three pages
- [x] The oxeon.dev/editor/ section (what the editor is, running it, attaching a game, the window and its keys; writing plugins from the examples; the API page rendered from `docs/editor/API.md`)
- [x] Editor plugins' waits end with their call: a wait on the machine (a child, its output or input, a connection, a lookup, a socket's read or write) lasts no longer than what's left of the plugin's call (its 250 ms time limit) nor 5 seconds, and a call past its limit fails then, not after the wait: a frame is held up to 250 ms by each call that waits, no longer 5 s; a plugin's children left when it goes are reaped off the frame
- [x] Editor plugins' machine calls off the editor's frame, step 1: a call that waits for a child (`wait`, `output`, its pipes) is suspended (Wasmtime's fibers, its `async` feature) and resumed on a later frame, the wait on a machine thread of the plugin's, so blocking calls stay blocking to the plugin; while it's pending the plugin's other systems are skipped, its events dropped and counted, and a write-back over data changed meanwhile is refused (the call fails); other mods' systems writing what it writes wait too; waits stay bounded at 5 seconds, and the time limit counts only the plugin's own code (an observer's wait, and one inside `catch_unwind`, still hold the frame)
- [x] Editor plugins' machine calls off the frame, step 2: connecting, lookups, accepting and sockets' reads and writes (TCP and UDP) are suspended and resumed as a child's waits are, within the same bounds; on Unix a read, write or accept that needn't wait doesn't suspend the call, and a call dropped while it waits (the plugin unloaded or reloaded) ends the wait at once (a `poll` beside a cancel socket, a non-blocking connect), so its machine thread lets the socket go; TLS's handshake is bounded by the call in all
- [x] Editor plugins' machine calls off the frame, step 3: files (WASI's file operations run on a Tokio blocking thread of the plugin's; one not ended within 2 ms suspends the call, bounded at 5 s like the others, past which the call fails `TimedOut`, its thread left until the machine answers; at most 4 stuck per plugin, the next refused; an observer's within its call's 250 ms)
- [x] TLS for editor plugins granted `net`: the built-in `native_tls` over a connection the plugin opened, no grant of its own; certificates always checked (the `danger_*` options refused, a root of the plugin's own allowed); the handshake, reads, writes and `shutdown` wait off the frame as a socket's do, within the same bounds, cancelled when the plugin goes (on Unix); the editor builds with the runtime's `tls`
- [x] Editor plugins' children on Windows killed with what they started: each in a job object of its own (started suspended, put in the job, then resumed; no breakaway), ended where Unix kills the process group (a wait's timeout, the plugin's `kill`, closing a child not waited for, the plugin unloaded or reloaded, the editor ending) and closed with the child's record, which kills what's left in it, also when the editor crashes
- [x] Editor plugins' machine calls off the frame, the rest: an observer's wait suspends its call as a system's does (Bevy's trigger returns at once, the call is polled in `First` of later frames, its write-back refused if the data changed meanwhile, `in_event` kept across the wait), and so does a wait inside `catch_unwind` (its nested fiber awaited, not blocked on)
- [x] Editor plugins' machine calls off the frame: a wait inside a panic hook (`std::panic::set_hook`) suspends the call as one inside `catch_unwind` does (the hook's nested fiber awaited, not blocked on); uninstalling the plugin meanwhile ends the call and its child
- [x] Editor plugins' machine grants, the rest: a program a `process` grant runs that holds a game's port (before `:attach`, or after the game ends) gets no token and can't answer as the game: the editor signs each request with the token (HMAC-SHA256 over a fresh nonce, its time and the body; the companion refuses a stale time or a nonce it has seen), and the companion each answer, which the editor checks before reading it (`not_the_game`); the token no longer goes over the wire (protocol 1)
