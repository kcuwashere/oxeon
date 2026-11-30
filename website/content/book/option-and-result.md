# Option and Result

> Values that may be missing, operations that may fail, and the ? operator.

## Option

`Option<T>` is either `Some(value)` or `None`. It's how Oxeon says "maybe": there's no null, so a value that might be missing has a type that says so, and you have to handle `None` to get at it.

```oxeon,program
fn find_even(list: &Vec<i32>) -> Option<i32> {
    for x in list {
        if x % 2 == 0 {
            return Some(*x);
        }
    }
    None
}

fn main() {
    let a = vec![3, 7, 8, 5];
    let b = vec![1, 9];
    match find_even(&a) {
        Some(x) => println!("found {x}"),
        None => println!("none"),
    }
    println!("{}", find_even(&b).unwrap_or(-1));
}
```

```text,output
found 8
-1
```

`Option` has the methods you'd expect from Rust: `is_some`, `is_none`, `unwrap` (stops the program on `None`), `unwrap_or`, `unwrap_or_else`, `map`, `and_then`, `map_or`, `ok_or`, `is_some_and`, `take`.

```oxeon,program
fn main() {
    let maybe: Option<i32> = Some(4);
    let doubled = maybe.map(|x| x * 2);
    let nothing: Option<i32> = None;
    println!("{} {} {}", doubled.unwrap(), nothing.map_or(0, |x| x + 1), maybe.is_some_and(|x| x > 3));
}
```

```text,output
8 0 true
```

## Result

`Result<T, E>` is `Ok(value)` or `Err(error)`: the result of something that can fail, with the reason it failed.

```oxeon,program
enum ParseError {
    Empty,
    TooBig(u32),
}

fn check(n: u32) -> Result<u32, ParseError> {
    if n == 0 {
        Err(ParseError::Empty)
    } else if n > 100 {
        Err(ParseError::TooBig(n))
    } else {
        Ok(n * 2)
    }
}

fn show(r: Result<u32, ParseError>) {
    match r {
        Ok(n) => println!("ok: {n}"),
        Err(ParseError::Empty) => println!("empty"),
        Err(ParseError::TooBig(n)) => println!("{n} is too big"),
    }
}

fn main() {
    show(check(21));
    show(check(0));
    show(check(500));
}
```

```text,output
ok: 42
empty
500 is too big
```

`Result` has `is_ok`, `is_err`, `unwrap`, `unwrap_or`, `map`, `map_err`, `and_then` and `ok`.

## The ? operator

`?` after a `Result` gives the `Ok` value, or returns the `Err` from the function right away. It turns a chain of checks into straight-line code:

```oxeon,program
fn parse_digit(c: char) -> Result<u32, char> {
    let d = c as u32 - '0' as u32;
    if d < 10 { Ok(d) } else { Err(c) }
}

fn add_digits(a: char, b: char) -> Result<u32, char> {
    let x = parse_digit(a)?;
    let y = parse_digit(b)?;
    Ok(x + y)
}

fn main() {
    println!("{}", add_digits('4', '5').unwrap_or(0));
    match add_digits('4', 'x') {
        Ok(n) => println!("{n}"),
        Err(c) => println!("not a digit: {c}"),
    }
}
```

```text,output
9
not a digit: x
```

It works on `Option` too, in a function that returns an `Option`. The error types must be the same for now: Rust's conversion of errors with `From` is planned.
