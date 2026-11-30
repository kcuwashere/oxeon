# Collections

> Vec for lists that grow, and Box for values on the heap.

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

`vec![a, b, c]` makes a list of those values, and `vec![x; n]` one of `n` copies of `x`. `v[i]` reads an element, and `v.get(i)` returns an `Option` instead. Also: `first`, `last`, `is_empty`, `clear`, `with_capacity`, `capacity`, `get_mut`.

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
error: panicked at src/main.ox:4:20: index out of bounds: the len is 2 but the index is 2
```

`for x in &v` visits references to the elements, and `for x in &mut v` mutable references. `v.iter()` and `v.into_iter()` are iterators over them (see [Closures and iterators](/book/closures-and-iterators/)).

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

Memory comes from an arena that's freed when the call into the program ends: when `main` returns, or after each system a mod runs. A mod keeps lasting state in components and resources, not in a `Vec`.

`HashMap` and the rest of Rust's collections are planned.
