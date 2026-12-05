# Traits and generics

> Traits with default methods, generic functions and types with bounds, associated functions through bounds, trait objects, and operators through std::ops.

## Traits

A trait declares methods a type can implement; methods can have default bodies.

```oxeon
trait Shape {
    fn area(&self) -> f32;
    fn describe(&self) -> f32 {
        self.area() * 2.0
    }
}

struct Square {
    side: f32,
}

struct Circle {
    r: f32,
}

impl Shape for Square {
    fn area(&self) -> f32 {
        self.side * self.side
    }
}

impl Shape for Circle {
    fn area(&self) -> f32 {
        3.14159 * self.r * self.r
    }
}

// Generics: compiled once for each type used (monomorphization).
fn largest<T: Shape>(a: T, b: T) -> f32 {
    a.area().max(b.area())
}

// Trait objects: one function for any `Shape`, through a method table.
fn total(shapes: &Vec<Box<dyn Shape>>) -> f32 {
    let mut sum = 0.0;
    for s in shapes {
        sum += s.area();
    }
    sum
}

pub fn shapes() -> f32 {
    let list: Vec<Box<dyn Shape>> = vec![Box::new(Square { side: 2.0 }), Box::new(Circle { r: 1.0 })];
    largest(Square { side: 1.0 }, Square { side: 3.0 }) + total(&list)
}
```

Bounds can be combined (`T: A + B`). Traits can be implemented for the primitive types too (`impl Shape for u32`).

## Associated functions through bounds

A trait's functions without `self` are called on the type parameter, as in Rust:

```oxeon
trait Zero {
    fn zero() -> Self;
}

impl Zero for f32 {
    fn zero() -> f32 {
        0.0
    }
}

fn reset<T: Zero>() -> T {
    T::zero()
}

pub fn zeroed() -> f32 {
    reset::<f32>()
}
```

## Associated types

A trait can declare a type that each implementation chooses, like `Item` in an iterator. Generic code refers to it as `T::Item` (or `Self::Item` in the trait), and a bound can fix it: `T: Source<Item = u32>`.

```oxeon
trait Source {
    type Item;
    fn take(&mut self) -> Option<Self::Item>;

    fn drain_count(mut self) -> u32 {
        let mut n = 0;
        while let Some(_) = self.take() {
            n += 1;
        }
        n
    }
}

struct Countdown {
    left: u32,
}

impl Source for Countdown {
    type Item = u32;
    fn take(&mut self) -> Option<u32> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        Some(self.left)
    }
}

fn total<S: Source<Item = u32>>(mut s: S) -> u32 {
    let mut sum = 0;
    while let Some(x) = s.take() {
        sum += x;
    }
    sum
}

pub fn sources() -> u32 {
    total(Countdown { left: 4 }) + Countdown { left: 3 }.drain_count()
}
```

A trait can declare constants too (`const SIDES: u32;`, or with a default: `const NAME: &str = "shape";`), which each impl sets; `Self::SIDES` in a default method and `T::SIDES` in generic code are the impl's for each type, as `<Sq as Shape>::SIDES` is.

Inside generic code, `S::Item` is a type of its own: without a bound fixing it, using it as a `u32` is an error, as in Rust. Bounds can also go in a `where` clause, and a bound may name a parameter declared after it (`impl<F: Fn(i32) -> B, B>`).

Structs and enums can hold associated types, as Rust's `Peekable` does: `struct Peek<I: Iterator> { iter: I, peeked: Option<Option<I::Item>> }`, or `enum Step<I: Iterator> { One(I::Item), Rest(I) }`. A parameter typed by one may come before the parameter that decides it: `fn prepend<I: Iterator>(first: I::Item, rest: I)` called as `prepend(4, v.into_iter())` takes `first`'s type from `rest`'s. An impl's parameter can be decided by a bound alone, as in Rust's `Copied`: in `impl<'a, I: Iterator<Item = &'a T>, T: Copy> Iterator for Cp<I>`, `T` is what `I`'s items refer to.

## Operators

Operators on your own types come from the `std::ops` traits: `Add`, `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Not`, the bit operators and the `*Assign` forms. The impl is chosen by both operand types, so `Mul<f32>` and `Mul<Vec2>` can live side by side, and impls for references (`impl Add<&V> for &V`) make `&a + &b` work as in Rust.

```oxeon
#[derive(Clone, Copy)]
struct V2 {
    x: f32,
    y: f32,
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        V2 { x: self.x + o.x, y: self.y + o.y }
    }
}

impl Mul<f32> for V2 {
    type Output = V2;
    fn mul(self, k: f32) -> V2 {
        V2 { x: self.x * k, y: self.y * k }
    }
}

pub fn ops() -> f32 {
    let a = V2 { x: 1.0, y: 2.0 };
    let b = (a + a) * 3.0;
    b.x + b.y
}
```

Bevy's math types (`Vec2`, `Vec3`, `Vec4`, `Quat`) come with their operators in every mod.

`Index` and `IndexMut` make `c[i]` work on your own types: `impl Index<(usize, usize)> for Grid` (with `type Output` and `fn index(&self, i) -> &Output`) is what `grid[(x, y)]` reads, and `impl IndexMut` (`fn index_mut(&mut self, i) -> &mut Output`) what `grid[(x, y)] = v`, `+=` and `&mut grid[(x, y)]` change. A type can have several, chosen by the index's type (`Index<usize>` giving a row, a `[T]`, beside `Index<(usize, usize)>`).

## Formatting and comparing

- `impl fmt::Display for T` (with `use std::fmt;`) makes `{}`, `format!` and `t.to_string()` use your `fmt`, which writes with `write!(f, ..)`, `writeln!` or `f.write_str(..)` and returns `fmt::Result`. The `Formatter` has the placeholder's spec (`f.width()`, `f.precision()`, `f.fill()`, `f.align()`, `f.alternate()`), and `f.pad(text)` writes text padded and cut as `{:>8.3}` says, as Rust's does. `impl fmt::Debug` does the same for `{:?}`. `T: fmt::Display` bounds work in generic code, where `t.to_string()` gives the text, as Rust's blanket `ToString` does.
- `impl PartialEq for T` (`fn eq(&self, other: &T) -> bool`) is what `==` and `!=` call (and `impl PartialEq<U> for T`, `fn eq(&self, other: &U)`, what `t == u` calls, as `os_str == "txt"` does), and `impl PartialOrd for T` (`fn partial_cmp(&self, other: &T) -> Option<Ordering>`) is what `<`, `<=`, `>` and `>=` call; returning `None` makes them all false. `impl Ord` gives `cmp`. Without impls, `#[derive(..)]` compares field by field. Either way, `Ord` gives `max`, `min` and `clamp` (`p.max(q)`, `P::min(p, q)`, `v.clamp(lo, hi)`, which panics unless `lo <= hi`), as tuples, text, `Option`s and arrays have them.
- `a.cmp(&b)` and `a.partial_cmp(&b)` work for numbers (floats have only `partial_cmp`), `bool`, `char`, text, tuples, `Vec`s, slices and types that derive or implement the traits. `std::cmp::Ordering` has `reverse`, `then`, `then_with` and `is_lt`-style tests; `std::cmp::max` and `min` pick one of two values.
- These traits' methods can be called by path, as in Rust, through the trait or a type that has it: `Clone::clone(&v)`, `P::clone(&p)` (with `#[derive(Clone)]`), `String::clone(&s)`, `PartialEq::eq(&a, &b)` and `P::lt(&a, &b)` (the comparisons they are), `u64::cmp(&5, &x)` (the `5` is a `u64`), `Ord::max(a, b)`, and with the trait's argument written: `Into::<u64>::into(x)`, `TryInto::<u8>::try_into(x)`, `AsRef::<str>::as_ref(&s)`.

## Supertraits and bounds on associated types

- `trait Greeter: Named { .. }` makes `Named` a supertrait: a type implementing `Greeter` must implement `Named` too, `Greeter`'s default methods can call `Named`'s (`self.name()`), and a `T: Greeter` bound gives `Named`'s methods and satisfies `T: Named`.
- An associated type can be bounded in its trait (`type Unit: Copy + fmt::Display;`) or in a `where` clause (`where I::Item: Named`, `where <I as Iterator>::Item: fmt::Display`): values of that type then have the bound's methods and print with `{}`.
- `<I as Iterator>::Item` names an associated type with the trait spelled out.
- `x.into()` works through a bound in generic code (`fn widen<T: Into<i64>>(x: T) -> i64 { x.into() }`, or `where I::Item: Into<i64>`): each use calls the target's `from` for its type. A type with `impl From<C> for i64` satisfies `C: Into<i64>`.
- `DoubleEndedIterator` and `ExactSizeIterator` are subtraits of `Iterator`, as in Rust: `I: DoubleEndedIterator` is enough for `next` and `next_back`.
- Blanket implementations: `impl<T: Display> Shout for T` gives `shout` to every type that meets the bound, numbers, `str` and your own types alike, and those types then meet `S: Shout` bounds. A type's own impl beside a blanket one (for a type the bound doesn't cover) is the one called, as in Rust.
- `impl Trait` in a parameter (`fn show(x: impl Display)`, `f: impl Fn(i32) -> i32`) is a type parameter of its own, bounded by the trait, as in Rust.
- `impl Trait` in a return type (`fn evens(n: u32) -> impl Iterator<Item = u32>`, `-> impl Fn(i32) -> i32`, `-> impl Display`) is the type the body returns, which the caller uses only through the trait.
