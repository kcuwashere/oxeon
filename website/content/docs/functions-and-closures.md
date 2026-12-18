# Functions and closures

> Functions, methods, const fn, recursion, and closures that capture by reference or by value and are passed to generic functions.

## Functions

Functions take typed parameters and return the value of their last expression, or use `return`.

```oxeon
fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        return a;
    }
    gcd(b, a % b)
}

const fn square(n: i32) -> i32 {
    n * n
}

const AREA: i32 = square(12);

pub fn reduced(num: u32, den: u32) -> (u32, u32) {
    let g = gcd(num, den);
    (num / g, den / g)
}
```

`pub` functions are exported: `oxeon run file.ox reduced 12 18` calls one in the sandbox.

A parameter can be a pattern, as in a `let`: `fn swap((a, b): (i32, i32))`, `fn norm(P { x, y }: P)`, `fn sum(&(a, b): &(i32, i32))`, `fn first([a, _]: [u8; 2])`, in functions, methods and generic code alike.

Functions, structs, enums, traits and impls can be declared inside a function's (or method's) body, as in Rust, for helpers only it uses: `fn main() { fn helper(n: u32) -> u32 { n * 2 } .. }`. They see the names around them, the file's `use`s included.

## Methods

Methods live in `impl` blocks, with `self`, `&self` or `&mut self`. Associated functions (no `self`) are called with `Type::name`.

```oxeon
struct Counter {
    n: u32,
}

impl Counter {
    fn new() -> Counter {
        Counter { n: 0 }
    }

    fn bump(&mut self) {
        self.n += 1;
    }

    fn get(&self) -> u32 {
        self.n
    }
}

pub fn count_to(limit: u32) -> u32 {
    let mut c = Counter::new();
    while c.get() < limit {
        c.bump();
    }
    c.get()
}
```

## Closures

Closures have their own types and capture variables as Rust's do: by reference (`&`, or `&mut` for variables they change; a `&mut` reference changed only through it, such as `self` in `|| self.count += 1`, needn't be declared `mut`), by value when they move the variable (`|| drop(name)`, `|| name + "!"`), and everything by value with `move`. They capture the places they use, not whole variables: `|| self.count += 1` borrows only `self.count`, so `self.items` can be used beside it, and `move || p.name.len()` takes only `p.name`. `let _ = p;` captures nothing. A closure that moves out of what it captured can be called only once (Rust's `FnOnce`). Their parameter types are inferred from how they're used. A closure that moves out of a capture is `FnOnce` only: where a function's bound is `Fn` or `FnMut` it's E0525 (E0507 when written in the call), and so is returning it as `impl Fn()`, boxing it as `Box<dyn Fn()>`, `Rc<dyn Fn()>` or `&dyn Fn()`, or storing it in a `Box<dyn FnMut()>` field. Calling a `Box<dyn FnOnce()>` takes the box, so using it again is E0382. Calling a closure that changes what it captured needs a `mut` variable (E0596; E0594 for a variable a `move` closure took).

```oxeon
fn apply_twice<F: Fn(i32) -> i32>(f: F, x: i32) -> i32 {
    f(f(x))
}

pub fn closures() -> i32 {
    let offset = 10;
    let add = |x| x + offset;           // captures `offset` by reference
    let mut total = 0;
    let mut record = |x: i32| total += x; // captures `total` by `&mut`
    record(1);
    record(2);
    apply_twice(add, total)             // (3 + 10) + 10
}
```

Generic functions take closures through `Fn`, `FnMut` and `FnOnce` bounds; each closure gets its own compiled copy of the function (monomorphization). `Option` and `Result` have closure methods: `map`, `and_then`, `unwrap_or_else`, `map_or`, `is_some_and`, `map_err`.

## Functions as values

A function named without a call is a value: it goes where a closure goes (`fold(f64::MIN, f64::max)`, `map(i32::abs)`, `map(Some)`, `map(Shape::area)`, `map(ToString::to_string)`, `map(String::from)`), and is called directly, like a closure. A `fn` pointer (`fn(i32) -> i32`) holds any function with that signature, or a closure that captures nothing; it can be stored in structs and `Vec`s, returned, compared with `==`, and called through a reference (`op(1, 2)` for an `op: &fn(i32, i32) -> i32`).

```oxeon
fn add(a: i32, b: i32) -> i32 { a + b }
fn mul(a: i32, b: i32) -> i32 { a * b }

pub fn pick(big: bool) -> i32 {
    let op: fn(i32, i32) -> i32 = if big { mul } else { add };
    op(6, 7)
}
```

A function returns a closure as `impl Fn(i32) -> i32` (`fn adder(n: i32) -> impl Fn(i32) -> i32 { move |x| x + n }`), and a `FnMut` closure keeps what it changes from call to call (`fn counter() -> impl FnMut() -> u32`).

Closures of different types go together as `Box<dyn Fn(i32) -> i32>` (or `&dyn Fn`, `dyn FnMut`, `dyn FnOnce`): in a `Vec`, a struct field or a `HashMap`, or returned from a function. They're called as any function, through a method table, even straight from a call (`make_adder(2)(3)`). Named functions go there too (`Box::new(f64::sqrt)`, `&str::len`).

```oxeon
fn make_adder(n: i32) -> Box<dyn Fn(i32) -> i32> {
    Box::new(move |x| x + n)
}

pub fn adders() -> i32 {
    let fs = vec![make_adder(1), make_adder(10)];
    fs.iter().map(|f| f(5)).sum::<i32>() + make_adder(2)(3)
}
```

Closures with iterators (`.map(|x| x * 2)`) are in the [Standard library](/docs/latest/standard-library/).
