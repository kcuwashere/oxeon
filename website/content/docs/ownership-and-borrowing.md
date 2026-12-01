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

## Drop

`impl Drop for T` runs code when a value goes away, where Rust runs it: at the end of its scope, in reverse order of declaration, then its fields' drops in order. A value that's moved isn't dropped where it was, only where it ends up; one moved on some paths only is dropped only if it's still there. Assigning to a variable (or a field) drops its old value first. `break`, `continue`, `return` and `?` drop what's in the scopes they leave, and a temporary is dropped at the end of its statement. `drop(x)` drops a value early, and `std::mem::forget(x)` never drops it.

```oxeon
struct Noisy(&'static str);

impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

fn main() {
    let _a = Noisy("a");
    let b = Noisy("b");
    drop(b);          // drop b
    println!("end");  // end, then drop a
}
```

Different from Rust, for now:

- A value partly moved out of (`let n = s.name;`) counts as moved: its other fields aren't dropped.
- A panic doesn't unwind, so drops don't run then (as Rust with `panic = "abort"`).
- `Vec`, `String`, `HashMap` and the other collections don't drop their elements yet. That comes with freeing their memory (see the [memory plan](https://github.com/kcuwashere/oxeon/blob/main/docs/MEMORY.md)).

## In systems

`&mut` query items and `ResMut` follow the same rules: a system gets the data it asked for, and the host writes back only what it took as `&mut` (and only values that changed).

## Not yet

Lifetime annotations in signatures (`fn f<'a>(x: &'a T) -> &'a T`) are planned; until then, references returned from functions or stored in structs are checked conservatively.
