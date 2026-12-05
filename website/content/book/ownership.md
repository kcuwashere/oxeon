# Ownership and borrowing

> Moves, copies, references, mutable references, and the borrow checker's rules.

Oxeon manages memory the way Rust does: every value has one owner, and other code *borrows* it through references. The compiler checks the rules, so programs can't use a value after it's been moved away or change something while it's being read.

## Moves

Assigning a value or passing it to a function *moves* it: the new owner has it, and the old name can't be used any more.

```oxeon,fail
struct Ship {
    fuel: u32,
}

fn launch(ship: Ship) -> u32 {
    ship.fuel
}

fn main() {
    let ship = Ship { fuel: 10 };
    launch(ship);
    println!("{}", ship.fuel);
}
```

```text,error
error[E0382]: borrow of moved value `ship`
```

## Copies

Small values that are just bits (numbers, `bool`, `char`, and tuples of them) are *copied* instead: both names stay usable. A struct or enum is copied too if it says `#[derive(Clone, Copy)]`.

```oxeon,program
#[derive(Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

fn main() {
    let a = 5;
    let b = a;
    let p = Point { x: 1, y: 2 };
    let q = p;
    println!("{a} {b} {} {}", p.x, q.y);
}
```

```text,output
5 5 1 2
```

## References

`&value` borrows a value without taking it. The function reads it through the reference, and the owner keeps it:

```oxeon,program
struct Ship {
    fuel: u32,
}

fn fuel_of(ship: &Ship) -> u32 {
    ship.fuel
}

fn main() {
    let ship = Ship { fuel: 10 };
    let a = fuel_of(&ship);
    let b = fuel_of(&ship);
    println!("{a} {b} {}", ship.fuel);
}
```

```text,output
10 10 10
```

`&mut value` borrows it to change it:

```oxeon,program
struct Ship {
    fuel: u32,
}

fn refuel(ship: &mut Ship, amount: u32) {
    ship.fuel += amount;
}

fn main() {
    let mut ship = Ship { fuel: 10 };
    refuel(&mut ship, 5);
    refuel(&mut ship, 1);
    println!("{}", ship.fuel);
}
```

```text,output
16
```

## The rules

At any moment a value has either any number of `&` references, or exactly one `&mut` reference, but not both. That's what makes it safe to change something through a `&mut`: nothing else is reading it.

```oxeon,fail
fn main() {
    let mut score = 10;
    let reader = &score;
    let writer = &mut score;
    *writer += 1;
    println!("{}", *reader);
}
```

```text,error
error[E0502]: cannot borrow `score` as mutable because it is also borrowed
```

A borrow lasts only as long as the reference is used, so this is fine: `reader` isn't used after `writer` starts.

```oxeon,program
fn main() {
    let mut score = 10;
    let reader = &score;
    println!("{}", *reader);
    let writer = &mut score;
    *writer += 1;
    println!("{score}");
}
```

```text,output
10
11
```

`*` reads or writes the value behind a reference. Field access and method calls go through references on their own (`ship.fuel` works on a `&Ship`), so you mostly write `*` with numbers.

A reference can't outlive what it points to. Returning a reference to a function's own variable is an error, because the variable is gone when the function returns.
