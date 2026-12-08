# Structs and enums

> Named, tuple and unit structs, enums whose variants carry data, impl blocks, associated constants, and pattern matching.

## Structs

```oxeon
#[derive(Clone, Copy, Debug)]
struct Point {
    x: f32,
    y: f32,
}

struct Meters(f32);   // a tuple struct
struct Marker;        // a unit struct

impl Point {
    const ORIGIN: Point = Point { x: 0.0, y: 0.0 };

    fn length(&self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

pub fn far(x: f32, y: f32) -> bool {
    let p = Point { x, y };          // field init shorthand
    let moved = Point { x: p.x + 1.0, y: p.y };
    let m = Meters(moved.length());
    m.0 > Point::ORIGIN.length() + 10.0
}
```

Struct update syntax fills the fields not written from another value, as in Rust: they're moved out of it (or copied), so what's left of it can still be used, and a temporary's unused fields are dropped.

```oxeon,program
#[derive(Debug, Default)]
struct Config {
    name: String,
    retries: u32,
    verbose: bool,
}

fn main() {
    let base = Config { name: String::from("base"), ..Default::default() };
    let loud = Config { verbose: true, ..base };
    println!("{loud:?}");
}
```

```text,output
Config { name: "base", retries: 0, verbose: true }
```

`#[derive(Clone, Copy)]` makes a struct copy instead of move; `#[derive(Clone)]` alone gives it `.clone()`, which copies what it holds too (a `Vec` field gets a copy of its own). `#[derive(PartialEq)]` lets `==` and `!=` compare it field by field, and `#[derive(PartialOrd)]` adds `<`, `<=`, `>` and `>=` (fields in order; an enum's variants in the order they're declared). `#[derive(Debug)]` lets logging macros print it with `{:?}` (and `{:#?}`, over several lines), structs and enums alike: `Move { x: 2, y: -1 }`, `Some(4)`. Comparing or cloning a type without the derive is an error (E0369, E0599). `Option`, `Result`, tuples and `Vec` compare and clone when what they hold does.

## Enums

Variants can be plain, tuple-like or struct-like. A `match` must cover every value, as in Rust: one that leaves a case out is an error (E0004) naming what's missing, and so is a `let` whose pattern might not match (E0005). Arms with guards don't count, and floats, strings and `usize` need a `_` arm.

An enum whose variants hold no data casts to an integer type with `as` (`suit as usize`): its variant's index, or the value it sets (`enum Op { Push = 0x10, Pop, Add = 0x20 }`, `Pop` being `0x11`). Values can be negative or constants (`Low = -1`, `Big = 1 << 20`, `First = BASE as isize`), and `std::cmp::Ordering`'s are `-1`, `0` and `1`, as in Rust. Casting an enum with fields is an error (E0605), as is casting one to a float (E0606).

A type can hold itself through a `Box`, an `Option<Box<..>>` or a `Vec` (`enum Expr { Num(i64), Add(Box<Expr>, Box<Expr>) }`, `struct Tree { kids: Vec<Tree> }`), and its derives work as Rust's: `{:?}` and `{:#?}`, `clone`, `==`, `<`, and hashing.

```oxeon
enum Shape {
    Circle(f32),
    Rect { w: f32, h: f32 },
    Empty,
}

impl Shape {
    fn area(&self) -> f32 {
        match self {
            Shape::Circle(r) => 3.14159 * r * r,
            Shape::Rect { w, h } => w * h,
            Shape::Empty => 0.0,
        }
    }
}

pub fn total_area() -> f32 {
    let shapes = vec![Shape::Circle(1.0), Shape::Rect { w: 2.0, h: 3.0 }, Shape::Empty];
    let mut sum = 0.0;
    for s in &shapes {
        sum += s.area();
    }
    sum
}
```

## Patterns

`match` with guards, `@` bindings and ranges; `if let`, `while let` and `let ... else`; let chains, as in Rust 2024 (`if let Some(x) = a && x > 0 && let Ok(y) = f(x)`, and in `while`); destructuring of tuples, structs, enums, arrays and slices (`[first, .., last]`).

```oxeon,fragment
let n = 42;
let kind = match n {
    0 => 0,
    small @ 1..=9 => small,
    x if x % 2 == 0 => 2,
    _ => 3,
};
let maybe: Option<u32> = Some(5);
if let Some(v) = maybe {
    let doubled = v * 2;
}
let Some(v) = maybe else { return; };
```

## Generic types

Structs and enums can be generic: `struct Pair<T> { a: T, b: T }`. `Option<T>` and `Result<T, E>` are ordinary generic enums in the prelude. See [Traits and generics](/docs/latest/traits-and-generics/).

## In components

Structs you declare can be ECS components and resources (see [ECS components](/docs/latest/ecs-components/)). Components' fields can be numbers, `bool`, `char`, structs and enums of those, and `Option`s of them. The game's components can hold `String`s and `Vec`s too; in a mod's own components they're planned, and references aren't allowed.
