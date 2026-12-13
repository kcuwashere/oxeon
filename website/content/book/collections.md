# Collections

> Vec for lists that grow, arrays for a fixed number of values, HashMap and HashSet for finding values by key, and Box for values on the heap.

## Vec

`Vec<T>` is a list of values of one type that can grow:

```oxeon,program
fn main() {
    let mut scores = Vec::new();
    scores.push(30);
    scores.push(12);
    scores.push(45);
    let last = scores.pop().unwrap();
    println!("{} {last} {}", scores.len(), scores[0]);
    let mut more = vec![1, 2, 3];
    more[1] = 20;
    for x in &more {
        println!("{x}");
    }
    for x in &mut more {
        *x *= 10;
    }
    println!("{}", more.get(2).unwrap());
    println!("{}", more.get(9).is_none());
}
```

```text,output
2 45 30
1
20
3
30
true
```

`vec![a, b, c]` makes a list of those values, and `vec![x; n]` one of `n` clones of `x`. `v[i]` reads an element, and `v.get(i)` returns an `Option` instead. Also: `first`, `last`, `is_empty`, `clear`, `with_capacity`, `capacity`, `get_mut`, and the methods that change a list, below.

Reading an element that isn't there panics: the program stops, saying why and where, as a Rust program does:

```oxeon,program
fn main() {
    let scores = vec![30, 12];
    println!("{}", scores[1]);
    println!("{}", scores[2]);
}
```

```text,output
12
error: panicked at src/main.ox:4:26: index out of bounds: the len is 2 but the index is 2
```

`for x in &v` visits references to the elements, and `for x in &mut v` mutable references. `v.iter()` and `v.into_iter()` are iterators over them (see [Closures and iterators](/book/closures-and-iterators/)).

Lists can be changed in the middle too, sorted and searched, as in Rust:

```oxeon,program
fn main() {
    let mut v = vec![40, 10, 30];
    v.insert(1, 20);
    v.push(10);
    let first = v.remove(0);
    v.sort();
    v.dedup();
    for x in &v {
        print!("{x} ");
    }
    println!("(removed {first})");
    v.retain(|x| *x != 20);
    v.extend(50..53);
    println!("{} {} {}", v.len(), v.contains(&30), v.contains(&40));
    match v.binary_search(&51) {
        Ok(i) => println!("51 is at {i}"),
        Err(i) => println!("51 would go at {i}"),
    }
}
```

```text,output
10 20 30 (removed 40)
5 true false
51 is at 3
```

`sort` keeps equal elements in order, and `sort_by_key(|x| ..)` sorts by whatever the closure returns.

A `Vec` of structs works the same way:

```oxeon,program
struct Enemy {
    hp: i32,
}

fn main() {
    let mut enemies = vec![Enemy { hp: 10 }, Enemy { hp: 3 }, Enemy { hp: 7 }];
    for e in &mut enemies {
        e.hp -= 5;
    }
    let mut alive = 0;
    for e in &enemies {
        if e.hp > 0 {
            alive += 1;
        }
    }
    println!("{alive} alive");
}
```

```text,output
2 alive
```

## Arrays

An array, `[T; N]`, holds exactly `N` values. Its length is part of its type, so it never grows, and it needs no memory of its own beyond its values:

```oxeon,program
const DAYS: usize = 7;

fn main() {
    let mut rain = [0u32; DAYS];
    rain[2] = 12;
    rain[5] = 4;
    let total: u32 = rain.iter().sum();
    println!("{rain:?} total {total}");

    let mut scores = [40, 10, 30];
    scores.sort();
    let [low, .., high] = scores;
    println!("{low} {high} {}", scores.len());
    for s in &mut scores {
        *s += 1;
    }
    println!("{scores:?}");
}
```

```text,output
[0, 0, 12, 0, 0, 4, 0] total 16
10 40 3
[11, 31, 41]
```

`[x; N]` makes `N` copies of `x`, so `x` must be `Copy`, and `N` must be a number or a constant. Arrays have `Vec`'s reading methods (`len`, `iter`, `contains`, `binary_search`, ...) and `sort`, `sort_by_key`, `reverse` and `swap`. `a.map(|x| x * 2)` makes a new array from each element, and `std::array::from_fn(|i| i * 10)` one from each index, its length from the type where it goes (`let a: [usize; 4] = ...`). `into_iter()` moves the elements out, and an array, or a reference to one, goes wherever an `IntoIterator` does: `grid.iter().flatten()` reads a grid's cells in order, and `.flat_map(|x| [x, -x])` gives two items for each. `to_vec()` copies an array into a `Vec`, for everything else.

## HashMap and HashSet

`HashMap<K, V>` maps keys to values, and `HashSet<T>` holds values without repeats; both find them by hash, from `std::collections`. Keys can be numbers (not floats), text, `bool`, `char`, tuples, `Option`s, `Vec`s, or your own types that derive `PartialEq`, `Eq` and `Hash`:

```oxeon,program
use std::collections::{HashMap, HashSet};

fn main() {
    let text = "the cat saw the dog and the cat ran";
    let mut counts: HashMap<String, u32> = HashMap::new();
    for word in text.split_whitespace() {
        *counts.entry(String::from(word)).or_insert(0) += 1;
    }
    println!("{:?} {:?}", counts.get("the"), counts.get("cow"));

    let mut words: Vec<(&String, &u32)> = counts.iter().collect();
    words.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (word, n) in &words[..2] {
        println!("{word}: {n}");
    }

    let mut seen = HashSet::new();
    for n in [4, 1, 4, 2, 1] {
        if !seen.insert(n) {
            println!("{n} again");
        }
    }
    println!("{} different", seen.len());
}
```

```text,output
Some(3) None
the: 3
cat: 2
4 again
1 again
3 different
```

A map has `insert` (giving back the old value), `get`, `get_mut`, `contains_key`, `remove`, `entry(key).or_insert(..)`, `len`, `retain`, and `iter`, `keys` and `values`; `for (key, value) in &map` visits every entry. A `HashMap<String, _>` is looked up with a `&str` too. The order of the entries is unspecified, as in Rust: sort them when the order matters.

## Box

`Box<T>` puts a value on the heap, and owns it. It's what makes recursive types possible, and lists of different types behind a trait (see [Generics and traits](/book/generics-and-traits/)):

```oxeon,program
enum List {
    Cons(i32, Box<List>),
    Nil,
}

fn sum(list: &List) -> i32 {
    match list {
        List::Cons(x, rest) => x + sum(rest),
        List::Nil => 0,
    }
}

fn main() {
    let list = List::Cons(1, Box::new(List::Cons(2, Box::new(List::Cons(3, Box::new(List::Nil))))));
    println!("{}", sum(&list));
}
```

```text,output
6
```

Memory comes from an arena that's freed when the call into the program ends: when `main` returns, or after each system a mod runs. A mod keeps lasting state in components and resources, not in a local `Vec`; a mod's own resource may hold a `Vec`, which the host keeps between calls.

`std::collections` also has `BTreeMap` and `BTreeSet` (kept in order), `VecDeque` (a queue) and `BinaryHeap` (largest first), as in Rust.
