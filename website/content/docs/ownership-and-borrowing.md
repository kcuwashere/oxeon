# Ownership and borrowing

> Oxeon follows Rust's ownership rules: moves, Copy types, shared and mutable borrows, checked by a borrow checker with non-lexical lifetimes.

Oxeon has Rust's ownership model, checked by a borrow checker as you type. Code that the borrow checker accepts in Rust behaves the same way in Oxeon.

## Moves and copies

Assigning or passing a value moves it, unless its type is `Copy`: numbers, `bool`, `char`, shared references, and structs and enums that `#[derive(Clone, Copy)]`. Using a value after it moved is an error.

```oxeon
struct Ticket {
    id: u32,
}

#[derive(Clone, Copy)]
struct Pos {
    x: i32,
    y: i32,
}

fn consume(t: Ticket) -> u32 {
    t.id
}

pub fn ownership() -> i32 {
    let t = Ticket { id: 7 };
    let id = consume(t);       // `t` moves into `consume`
    // consume(t);             // error: use of moved value `t`
    let p = Pos { x: 1, y: 2 };
    let q = p;                 // `Pos` is Copy: `p` is still usable
    p.x + q.y + id as i32
}
```

Moving out of part of a struct (a partial move) works as in Rust.

## Borrowing

`&value` borrows without moving; `&mut value` borrows mutably. At any point, a value has either any number of shared borrows or one mutable borrow. Borrows last until their last use (non-lexical lifetimes), not until the end of the block.

```oxeon
fn total(v: &Vec<u32>) -> u32 {
    let mut sum = 0;
    for x in v {
        sum += *x;
    }
    sum
}

fn add(v: &mut Vec<u32>, x: u32) {
    v.push(x);
}

pub fn borrowing() -> u32 {
    let mut v = vec![1, 2, 3];
    let first = v[0];          // a copy of the element
    add(&mut v, 4);            // a mutable borrow, ended here
    let sum = total(&v);       // then a shared one
    sum + first
}
```

The borrow checker reports, with the place in the code:

- using a value after it moved;
- assigning twice to a variable that isn't `mut` (with a quick fix that adds `mut`);
- changing something through a `&` reference;
- a mutable borrow while another borrow is still used;
- returning a reference to a local variable.

## Box

`Box<T>` owns a value on the heap, and `Box<dyn Trait>` owns a value of any type that implements the trait. A box moves like a value; `*b` reaches what's inside.

## In systems

`&mut` query items and `ResMut` follow the same rules: a system gets the data it asked for, and the host writes back only what it took as `&mut` (and only values that changed).

## Not yet

Lifetime annotations in signatures (`fn f<'a>(x: &'a T) -> &'a T`) are planned; until then, references returned from functions or stored in structs are checked conservatively. `Drop` is planned.
