# Generics and traits

> Generic functions and types, traits with default methods, bounds, associated types, trait objects and operators.

## Generics

A generic function works for any type its caller picks. `T` is a type parameter:

```oxeon,program
fn largest<T: PartialOrd + Copy>(a: T, b: T) -> T {
    if a > b { a } else { b }
}

struct Pair<T> {
    first: T,
    second: T,
}

impl<T: Copy> Pair<T> {
    fn swap(&self) -> Pair<T> {
        Pair { first: self.second, second: self.first }
    }
}

fn main() {
    println!("{} {}", largest(3, 9), largest(2.5, -1.0));
    let p = Pair { first: 1, second: 2 }.swap();
    println!("{} {}", p.first, p.second);
}
```

```text,output
9 2.5
2 1
```

Each use with different types gets its own compiled copy (monomorphization, as in Rust), so generic code is as fast as code written for one type.

## Traits

A trait is a set of methods a type can implement. Methods can have a default body, which implementations get unless they write their own:

```oxeon,program
trait Shape {
    fn area(&self) -> f32;

    fn describe(&self) -> f32 {
        self.area() * 100.0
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
        3.0 * self.r * self.r
    }
    fn describe(&self) -> f32 {
        -1.0
    }
}

fn total_area<S: Shape>(shapes: &Vec<S>) -> f32 {
    let mut sum = 0.0;
    for s in shapes {
        sum += s.area();
    }
    sum
}

fn main() {
    let squares = vec![Square { side: 1.0 }, Square { side: 2.0 }];
    println!("{}", total_area(&squares));
    println!("{} {}", squares[1].describe(), Circle { r: 1.0 }.describe());
}
```

```text,output
5
400 -1
```

`<S: Shape>` is a *bound*: `total_area` takes a `Vec` of any type implementing `Shape`, and can call its methods. Several bounds are joined with `+`, and they can go in a `where` clause:

```oxeon,ignore
fn show<T>(x: T) where T: Shape + Copy { .. }
```

## Trait objects

`dyn Trait` is "some type implementing the trait", decided when the program runs. Behind a reference or a `Box`, it lets a list hold different types:

```oxeon,program
trait Animal {
    fn legs(&self) -> u32;
}

struct Bird;
struct Dog;

impl Animal for Bird {
    fn legs(&self) -> u32 {
        2
    }
}

impl Animal for Dog {
    fn legs(&self) -> u32 {
        4
    }
}

fn main() {
    let zoo: Vec<Box<dyn Animal>> = vec![Box::new(Bird), Box::new(Dog), Box::new(Dog)];
    let mut legs = 0;
    for a in &zoo {
        legs += a.legs();
    }
    println!("{legs} legs");
}
```

```text,output
10 legs
```

## Associated types

A trait can declare a type each implementation picks, like `Item` in an iterator. Generic code refers to it as `T::Item`, and a bound can fix it: `T: Source<Item = u32>`.

```oxeon,program
trait Source {
    type Item;
    fn take(&mut self) -> Option<Self::Item>;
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

fn main() {
    println!("{}", total(Countdown { left: 5 }));
}
```

```text,output
10
```

That's exactly how `Iterator` is built, in the [next chapter](/book/closures-and-iterators/).

## Operators

Operators on your own types come from the `std::ops` traits (`Add`, `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Not`, the bit operators, the `*Assign` forms, and `Index` and `IndexMut` for `c[i]`):

```oxeon,program
use std::ops::{Add, Mul};

#[derive(Clone, Copy, Debug)]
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

fn main() {
    let a = V2 { x: 1.0, y: 2.0 };
    println!("{:?}", (a + a) * 3.0);
}
```

```text,output
V2 { x: 6.0, y: 12.0 }
```

Mods also get Bevy's math types (`Vec2`, `Vec3`, `Quat`, ...) with their operators.

## Printing your own types

`{}` prints a type that implements `std::fmt::Display`. Its `fmt` writes the text to a `Formatter`, with `write!` (or `f.write_str`), and `to_string()` and `format!` use it too. `{:?}` prints with `#[derive(Debug)]`, or with an `impl fmt::Debug` of your own:

```oxeon,program
use std::fmt;

enum Suit {
    Hearts,
    Spades,
}

struct Card {
    rank: u8,
    suit: Suit,
}

impl fmt::Display for Suit {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Suit::Hearts => write!(f, "hearts"),
            Suit::Spades => write!(f, "spades"),
        }
    }
}

impl fmt::Display for Card {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} of {}", self.rank, self.suit)
    }
}

fn main() {
    let card = Card { rank: 7, suit: Suit::Hearts };
    println!("{card}");
    let label = card.to_string();
    println!("{} letters", label.len());
}
```

```text,output
7 of hearts
11 letters
```

## Comparing your own way

`#[derive(PartialEq, PartialOrd)]` compares field by field. To compare some other way, implement the traits yourself: `==` and `!=` call your `eq`, and `<`, `<=`, `>` and `>=` call your `partial_cmp`. `cmp` and `partial_cmp` give a `std::cmp::Ordering` (`Less`, `Equal` or `Greater`) for numbers, text and every comparable type, and `sort_by` sorts by one (these methods can also be called by path, as in Rust: `PartialEq::eq(&a, &b)`, `P::clone(&p)`, `Into::<u64>::into(x)`):

```oxeon,program
use std::cmp::Ordering;

#[derive(Debug, PartialEq, Eq)]
struct Player {
    name: String,
    score: u32,
}

// The highest score first, then by name.
impl PartialOrd for Player {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Player {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .cmp(&self.score)
            .then_with(|| self.name.cmp(&other.name))
    }
}

fn main() {
    let mut players = vec![
        Player { name: String::from("bo"), score: 3 },
        Player { name: String::from("al"), score: 3 },
        Player { name: String::from("cy"), score: 9 },
    ];
    players.sort();
    for p in &players {
        println!("{} {}", p.name, p.score);
    }

    let mut words = vec!["pear", "fig", "apple"];
    words.sort_by(|a, b| a.len().cmp(&b.len()));
    println!("{:?} {:?}", words, 2.cmp(&5));
}
```

```text,output
cy 9
al 3
bo 3
["fig", "pear", "apple"] Less
```
