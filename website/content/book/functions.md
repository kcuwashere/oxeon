# Functions

> Declaring functions, parameters and return values, expressions and statements, and recursion.

## Declaring a function

```oxeon,program
fn area(width: f32, height: f32) -> f32 {
    width * height
}

fn greet(times: u32) {
    for _ in 0..times {
        println!("hi");
    }
}

fn main() {
    greet(2);
    println!("{}", area(3.0, 4.5));
}
```

```text,output
hi
hi
13.5
```

Each parameter's type is written. `-> f32` is what the function returns; without it, it returns `()`. Functions can be declared in any order.

## Expressions and statements

A block's last expression, with no `;` after it, is its value. That's what a function returns, and it works anywhere a value is expected:

```oxeon,program
fn sign(x: i32) -> i32 {
    if x > 0 {
        1
    } else if x < 0 {
        -1
    } else {
        0
    }
}

fn main() {
    let y = {
        let a = 3;
        a * a + 1
    };
    println!("{} {} {y}", sign(-5), sign(0));
}
```

```text,output
-1 0 10
```

`return value;` leaves a function early:

```oxeon,program
fn first_even(a: i32, b: i32) -> i32 {
    if a % 2 == 0 {
        return a;
    }
    b
}

fn main() {
    println!("{} {}", first_even(4, 7), first_even(3, 8));
}
```

```text,output
4 8
```

A `;` after the last expression makes it a statement, and the block's value is `()`. Returning a number from a function that says `-> i32` and ending with a `;` is a common mistake:

```oxeon,fail
fn double(x: i32) -> i32 {
    x * 2;
}

fn main() {
    println!("{}", double(2));
}
```

```text,error
error[E0308]: mismatched types: expected `i32`, found `()`
```

## Recursion

A function can call itself:

```oxeon,program
fn fib(n: u64) -> u64 {
    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
}

fn main() {
    println!("{}", fib(20));
}
```

```text,output
6765
```

Every call costs fuel (see [The sandbox](/book/the-sandbox/)), so a recursion that never ends stops when the fuel runs out, instead of hanging.

## Constant functions

`const fn` can be called in a `const`: the value is worked out when the program compiles.

```oxeon,program
const fn kib(n: u32) -> u32 {
    n * 1024
}

const BUFFER: u32 = kib(16);

fn main() {
    println!("{BUFFER}");
}
```

```text,output
16384
```
