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

`Box<T>` owns a value on the heap, and `Box<dyn Trait>` owns a value of any type that implements the trait. A box moves like a value; `*b` reaches what's inside. Dropping a box drops its value (a `Box<dyn Trait>`'s through its method table) and frees its block.

## Drop

`impl Drop for T` runs code when a value goes away, where Rust runs it: at the end of its scope, in reverse order of declaration, then its fields' drops in order. A value that's moved isn't dropped where it was, only where it ends up; one moved on some paths only is dropped only if it's still there. Assigning to a variable (or a field) drops its old value first. `break`, `continue`, `return` and `?` drop what's in the scopes they leave, and a temporary is dropped at the end of its statement, a `let`'s too (`let n = cell.borrow().len();` lets go of the borrow there), except one Rust keeps as long as the variable: what `&` borrows in the value (`let s = &make();`, `Some(&make())`, through tuples, blocks, `if` and `match`). Borrowing a temporary past its statement is an error (E0716), as in Rust. A `&` of a constant expression (`&5`, `&(K * 2)`, `&[1, 2]`, `&mut []`) borrows no temporary: it's promoted to a `'static`, as rustc promotes it, so it can be kept or returned (`fn f() -> &'static i32 { &5 }`). `drop(x)` drops a value early, and `std::mem::forget(x)` never drops it.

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

- A value partly moved out of (`let n = s.name;`) has its other fields dropped at the end of its scope, in order, as in Rust; so does an enum a pattern moves a field out of (`if let E::A(a, _) = e`): the variant's other fields, or the whole value when it's in another variant. A type that implements `Drop` can't be moved out of in part (E0509). `x.drop()` isn't allowed (E0040: `drop(x)` is), a `Copy` type can't implement `Drop` (E0184), and a `Drop` impl is for every instance of its type (E0366) with the type's own bounds (E0367).

## In systems

`&mut` query items and `ResMut` follow the same rules: a system gets the data it asked for, and the host writes back only what it took as `&mut` (and only values that changed).

## Lifetimes

- **What a call returns borrows what its signature says.** `fn longest<'a>(a: &'a str, b: &'a str) -> &'a str` borrows both arguments; `fn pick<'a, 'b>(a: &'a str, b: &'b str) -> &'a str` only `a`. Left out, lifetimes follow Rust's elision rules: a result borrows `&self`, or the only reference parameter, and `fn next(&mut self) -> Option<Self::Item>` doesn't borrow the iterator itself.
- **A borrow can't outlive its variable** (E0597): `let w; { let s = String::from("a"); w = &s; } println!("{}", w);` is an error, at the end of `s`'s block.
- **A borrow stored through `&mut`** (`v.push(&s)`) lasts as long as what it's stored in. A reference parameter whose lifetime is elided (`fn feed(&mut self, s: &str)`) only lasts the call.
- **A function's body keeps to its signature:** in `fn pick<'a, 'b>(a: &'a str, b: &'b str) -> &'a str`, returning `b` is an error. A result with an elided lifetime and nothing to borrow it from (`fn f(a: &str, b: &str) -> &str`) is E0106.
- **A struct or enum that holds a reference names its lifetime** (`struct Token<'a> { text: &'a str }`), or holds `&'static` ones (`enum Error { Missing(&'static str) }`); `text: &str` alone is E0106. A type without a lifetime parameter borrows nothing but through its type arguments, so a `Result<T, Error>` like that doesn't keep a local borrowed.
- **A format string's arguments are borrowed together** until the text is made, as in Rust: `println!("{:?} {:?}", it.peek(), it.next())` borrows `it` mutably while `peek`'s result still borrows it (E0499). Arguments that only give values (`it.next().unwrap()` twice) are fine.
- **A `&mut` a call returns keeps its receiver borrowed** while it's used: with `let first = v.iter_mut().next().unwrap();` (or `v.first_mut()`, `v.chunks_mut(2).next()`, an `iter_mut()` kept in a variable or a `for` loop), reading `v` is E0502 until `first` is last used. A value read through such a reference (`out.push(*w)`) doesn't keep the receiver borrowed.
- **A borrow of a function's own local or temporary can't be stored through a parameter** (`fn g(x: &mut Vec<&i32>) { let s = 5; x.push(&s); }`, `*x = Some(&s)`): E0597, or E0716 for a temporary, since the local is gone when the function returns. Copying values out of the local (`x.push_str(&s)`, `out.push(s.clone())`) is fine.
- **Closures keep to the same rules.** One that stores, where a capture points, a borrow that lasts only as long as its call is refused: of a capture moved into it (`move || p.push(&a)`) or of what a captured `&mut` points to, E0521; of its own local, E0597. A closure whose parameter has a reference inside a reference (`|x: &mut Vec<&str>| ..`) has lifetimes of its own, so storing a capture's borrow there is E0597. A closure passed to a call stores through its captures there, so `run(|| c.push(&a))` keeps `a` borrowed as long as `c` is used (E0502, E0506, E0499).
- **`let x;`** declares a variable to assign later: its first assignment on each path initializes it (no `mut` needed), a second is an error, and using it before it's assigned on every path is E0381.

## Not yet

`'a: 'b` lets a result of lifetime `'b` borrow a parameter of lifetime `'a`. `T: 'a` and higher-ranked bounds (`for<'a>`) are accepted without a check of their own: what they borrow is followed conservatively, as for closures.
