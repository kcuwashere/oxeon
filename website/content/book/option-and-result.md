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

It works on `Option` too, in a function that returns an `Option`.

When the errors have different types, `?` converts them with `From`, as in Rust. A program's own error type usually wraps the errors of what it calls, with an `impl From` for each:

```oxeon,program
use std::num::ParseIntError;

#[derive(Debug)]
enum AppError {
    BadNumber(ParseIntError),
    TooBig(u32),
}

impl From<ParseIntError> for AppError {
    fn from(e: ParseIntError) -> Self {
        AppError::BadNumber(e)
    }
}

fn parse_level(s: &str) -> Result<u32, AppError> {
    let n: u32 = s.parse()?; // a `ParseIntError` becomes an `AppError`
    if n > 99 {
        return Err(AppError::TooBig(n));
    }
    Ok(n)
}

fn main() {
    println!("{:?}", parse_level("42"));
    println!("{:?}", parse_level("500"));
    println!("{}", parse_level("x").is_err());
}
```

```text,output
Ok(42)
Err(TooBig(500))
true
```

The same `From` impls give `.into()`: `let e: AppError = parse_error.into();`. Numbers convert the same way where no value can be lost, like `i64::from(x)` for an `i32` and `let big: f64 = small.into();` for an `f32`.

## When main fails

`main` can return a `Result` too, so `?` works in it. As in Rust, an `Err` from `main` ends the program with status 1, printing `Error: ` and the error's `Debug` text, as `Error: "too many lives"`:

```oxeon,program
fn lives(n: u32) -> Result<u32, String> {
    if n > 9 { Err("too many lives".to_string()) } else { Ok(n) }
}

fn main() -> Result<(), String> {
    let n = lives(3)?;
    println!("{n} lives");
    Ok(())
}
```

```text,output
3 lives
```

`std::process::exit(code)` ends a program at once with that status, and a `main` that returns `std::process::ExitCode` ends with the code it returns (`ExitCode::FAILURE`, `ExitCode::from(2)`). A mod can't end the game: it has no `std::process` (the compiler refuses it there).
