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

Closures have their own types and capture variables by reference (`&`, or `&mut` for variables they change), or by value with `move`. Their parameter types are inferred from how they're used.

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

## Not yet

Returning closures (`impl Fn`) and function pointers (`fn(i32) -> i32`) as values are planned. Closures with iterators (`.map(|x| x * 2)`) are in the [Standard library](/docs/latest/standard-library/).
