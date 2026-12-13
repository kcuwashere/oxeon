# Strings

> Text: string literals and &str, String, format!, and the methods for searching, splitting and converting text.

Oxeon has Rust's two kinds of text. A `&str` is text you borrow: a string literal, or part of some other text. A `String` owns its text and can grow. Both hold UTF-8.

## &str

A string literal is a `&str`:

```oxeon,program
fn greet(name: &str) -> usize {
    println!("Hello, {name}!");
    name.len()
}

fn main() {
    let n = greet("Ferris");
    println!("{n} {:?}", "tab\tand \"quotes\"");
}
```

```text,output
Hello, Ferris!
6 "tab\tand \"quotes\""
```

`{}` prints text as it is, and `{:?}` quotes it and shows escapes, as Rust does. Width, alignment and precision work too: `{:>8}` pads to 8 characters, and `{:.3}` keeps the first 3.

## String

A `String` is text you build. `String::from` and `to_string` copy a `&str` into one; `push_str` and `push` add text and characters; `+` and `+=` add a `&str`:

```oxeon,program
fn main() {
    let mut log = String::from("start");
    log.push_str(", load");
    log += ", run";
    log.push('!');
    let shout = log.to_uppercase() + "?";
    println!("{log}");
    println!("{shout} {}", shout.len());
}
```

```text,output
start, load, run!
START, LOAD, RUN!? 18
```

A `&String` passes where a `&str` is expected, and a `String` has all of `str`'s methods, as in Rust. `s.as_str()` borrows its text explicitly. Strings compare with `==` and `<`, clone with `.clone()`, and `#[derive(Debug, Clone, PartialEq)]` works on structs that hold them.

Strings live in the call's memory, like a `Vec`: a mod keeps lasting text in its own resources, which the host keeps between calls (its components hold numbers, not text).

## format! and to_string

`format!` works like `println!`, but gives the text back as a `String`. `to_string()` turns a number, `bool` or `char` into text:

```oxeon,program
fn label(name: &str, hp: f32) -> String {
    format!("{name:<6}|{hp:>6.1}")
}

fn main() {
    let lines = vec![label("Ada", 31.25), label("Grace", 7.0)];
    for line in &lines {
        println!("[{line}]");
    }
    let id = 42.to_string() + "-" + &true.to_string();
    println!("{id}");
}
```

```text,output
[Ada   |  31.2]
[Grace |   7.0]
42-true
```

## Searching and splitting

```oxeon,program
fn main() {
    let line = "  move 3, jump,  wait 10 ";
    let commands: Vec<&str> = line.trim().split(',').map(|c| c.trim()).collect();
    println!("{:?}", commands);
    for c in &commands {
        if c.starts_with("move") || c.contains("wait") {
            let words: Vec<&str> = c.split_whitespace().collect();
            println!("{} x{}", words[0], words[1]);
        }
    }
    println!("{:?} {:?}", line.find("jump"), line.find("run"));
    println!("{}", "a-b-c".replace("-", " + "));
}
```

```text,output
["move 3", "jump", "wait 10"]
move x3
wait x10
Some(10) None
a + b + c
```

Also: `starts_with`, `ends_with`, `trim_start`, `trim_end`, `lines`, `to_lowercase`, `repeat`, and `is_empty`.

## Characters and numbers

`chars()` goes through the characters, and `char`'s methods tell them apart. `parse` turns text into a number, or `true` and `false`, with a `Result` for text that isn't one:

```oxeon,program
fn main() {
    let code = "a1b22c";
    let digits: u32 = code.chars().filter_map(|c| c.to_digit(10)).sum();
    let letters = code.chars().filter(|c| c.is_alphabetic()).count();
    println!("{digits} {letters}");

    let n: i32 = "-17".parse().unwrap();
    let speed = "2.5".parse::<f32>().unwrap();
    println!("{} {}", n * 2, speed * 2.0);
    match "300".parse::<u8>() {
        Ok(v) => println!("{v}"),
        Err(e) => println!("not a u8: {e}"),
    }
}
```

```text,output
5 3
-34 5
not a u8: number too large to fit in target type
```

`len()` counts bytes, not characters: `"héllo".len()` is 6, and `"héllo".chars().count()` is 5. `char`'s methods for kinds of characters (`is_alphabetic`, `is_uppercase`, ...) and case (`to_uppercase`, `to_lowercase`) are Unicode's, from the same tables as the Rust that built Oxeon: `'ß'.to_uppercase()` gives `SS`, and `"ΌΣΟΣ".to_lowercase()` is `"όσος"`.

## Matching on text

A `match` can compare a `&str` with string literals:

```oxeon,program
fn cost(item: &str) -> u32 {
    match item {
        "apple" | "pear" => 2,
        "melon" => 5,
        _ => 0,
    }
}

fn main() {
    let basket = vec![String::from("pear"), String::from("melon"), String::from("rock")];
    let total: u32 = basket.iter().map(|i| cost(i)).sum();
    println!("{total}");
}
```

```text,output
7
```

## Summary

- `&str` is borrowed text: string literals, and parts of other text. `String` owns text and grows.
- `format!` builds a `String` the way `println!` prints. `to_string()` and `parse()` convert to and from text.
- `&s[1..3]` is part of the text, by byte position; cutting inside a character panics.
- Your own types print with `{}` and have `to_string()` once they implement `fmt::Display` (see [Generics and traits](/book/generics-and-traits/#printing-your-own-types)).
