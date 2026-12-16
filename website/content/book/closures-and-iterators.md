# Closures and iterators

> Anonymous functions that capture their surroundings, and Rust's iterators: adapters, consumers, ranges and for loops.

## Closures

A closure is a function without a name, written `|params| body`. It can use the variables around it:

```oxeon,program
fn apply<F: Fn(i32) -> i32>(f: F, x: i32) -> i32 {
    f(x)
}

fn main() {
    let bonus = 10;
    let add_bonus = |x| x + bonus;
    println!("{} {}", add_bonus(5), apply(|x| x * x, 7));

    let mut count = 0;
    let mut tick = || count += 1;
    tick();
    tick();
    println!("{count}");
}
```

```text,output
15 49
2
```

A closure borrows what it uses (or borrows it mutably, if it changes it, like `tick`). `move |x| ..` takes it instead. Either way it's the fields it uses, not the whole struct: while a closure changes `game.score`, the code around it can still read `game.name`. A function takes a closure through a generic bounded by `Fn`, `FnMut` (it may change what it captured) or `FnOnce` (it may be called once).

## Functions as values

A function's name, without a call, is a value too. It goes wherever a closure would, and a `fn` pointer type (`fn(i32) -> i32`) holds any function with that signature, or a closure that captures nothing:

```oxeon,program
fn double(x: i32) -> i32 {
    x * 2
}

fn add(a: i32, b: i32) -> i32 {
    a + b
}

fn main() {
    let highest = vec![1.5, -3.0, 2.0].into_iter().fold(f64::MIN, f64::max);
    let distances: Vec<i32> = vec![-1, 2, -3].into_iter().map(i32::abs).collect();
    println!("{highest} {distances:?} {:?}", Some(4).map(double));

    let ops: Vec<fn(i32, i32) -> i32> = vec![add, |a, b| a * b];
    for op in &ops {
        println!("{}", op(6, 7));
    }
}
```

```text,output
2 [1, 2, 3] Some(8)
13
42
```

Tuple structs and variants are functions too: `.map(Some)` makes `Option`s.

## Iterators

An iterator gives values one at a time, from `next()`. Anything implementing `Iterator` gets the rest of the methods:

```oxeon,program
struct Countdown {
    n: u32,
}

impl Iterator for Countdown {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        if self.n == 0 {
            return None;
        }
        self.n -= 1;
        Some(self.n + 1)
    }
}

fn main() {
    for x in (Countdown { n: 3 }) {
        println!("{x}");
    }
    let evens: u32 = Countdown { n: 10 }.filter(|x| x % 2 == 0).sum();
    println!("{evens}");
}
```

```text,output
3
2
1
30
```

Ranges are iterators, and so are `v.iter()` (references to a `Vec`'s elements) and `v.into_iter()` (the elements themselves):

```oxeon,program
fn main() {
    let squares: Vec<u32> = (1..=5).map(|x| x * x).collect();
    println!("{}", squares[4]);
    let total: u32 = squares.iter().sum();
    let biggest = squares.iter().max().unwrap();
    println!("{total} {biggest}");
    for (i, x) in squares.iter().enumerate().skip(3) {
        println!("{i}: {x}");
    }
    let firsts: Vec<i32> = (0..10).step_by(4).collect();
    println!("{}", firsts.len());
}
```

```text,output
25
55 25
3: 16
4: 25
3
```

Adapters make a new iterator: `map`, `filter`, `filter_map`, `enumerate`, `zip`, `chain`, `take`, `skip`, `step_by`, `take_while`, `skip_while`, `inspect`, `peekable` and `rev`, for iterators that give values from both ends (ranges, a `Vec`'s `iter()` and `into_iter()`, `chars()`, and most adapters of those). Nothing happens until something consumes them: `for`, `count`, `last`, `nth`, `fold`, `for_each`, `any`, `all`, `find`, `position`, `min`, `max`, `sum`, `product` or `collect`.

```oxeon,program
fn main() {
    let words = vec![3, 1, 4, 1, 5, 9, 2, 6];
    let first_big = words.iter().position(|x| *x > 4).unwrap();
    let all_small = words.iter().all(|x| *x < 10);
    let product = (1..=5).fold(1, |acc, x| acc * x);
    let pairs = (1..4).zip(10..20).map(|(a, b)| a * b).sum::<i32>();
    println!("{first_big} {all_small} {product} {pairs}");
}
```

```text,output
4 true 120 68
```

`sum`, `product` and `collect` need to know the type they make: write it on the variable (`let total: u32 = ..`) or with `::<>` (`.sum::<i32>()`, `.collect::<Vec<_>>()`). `collect` makes a `Vec`, a `String` (from `char`s or text), a `HashMap` (from pairs) or a `HashSet`. From `Option`s or `Result`s, it makes an `Option` or `Result` of one of those, which stops at the first `None` or `Err`:

```oxeon,program
use std::collections::HashMap;

fn main() {
    let backwards: String = "stressed".chars().rev().collect();
    let words = vec!["apple", "fig"];
    let lengths: HashMap<&str, usize> = words.iter().map(|w| (*w, w.len())).collect();
    println!("{backwards} {}", lengths["fig"]);
    let half = |x: &i32| if x % 2 == 0 { Some(x / 2) } else { None };
    let evens: Option<Vec<i32>> = vec![4, 6, 8].iter().map(half).collect();
    let mixed: Option<Vec<i32>> = vec![4, 5, 8].iter().map(half).collect();
    println!("{evens:?} {mixed:?}");
}
```

```text,output
desserts 3
Some([2, 3, 4]) None
```
