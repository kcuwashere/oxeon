//! `std::error::Error` and `Box<dyn Error>`, as Rust's.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints.
fn run(src: &str) -> String {
    let compiled = match oxeon_compiler::compile(src) {
        Ok(c) => c,
        Err(e) => panic!("{e:#?}"),
    };
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(notes.is_empty(), "{notes:#?}");
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    instance.call("main", &[]).unwrap();
    let mut out = String::new();
    for call in &instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
    }
    out
}

/// `?` into `Box<dyn Error>` from the library's errors and a program's own; text with `into()`; `Err(Box::new(e))`; `{}` and `{:?}` print the error's own `Display` and `Debug`.
#[test]
fn box_dyn_error() {
    let out = run(r#"
use std::error::Error;
use std::fmt;
#[derive(Debug)]
struct Mine { code: i32 }
impl fmt::Display for Mine { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "mine {}", self.code) } }
impl Error for Mine {}
fn parse(s: &str) -> Result<i32, Box<dyn Error>> {
    let n: i32 = s.parse()?;
    if n < 0 { return Err("negative".into()); }
    if n == 0 { return Err(Box::new(Mine { code: 7 })); }
    if n > 100 { Err(Mine { code: n })? }
    Ok(n * 2)
}
fn main() {
    for s in ["4", "x", "-1", "0", "200"] {
        match parse(s) {
            Ok(v) => println!("ok {v}"),
            Err(e) => println!("err {} / {:?}", e, e),
        }
    }
    let b: Box<dyn Error> = String::from("text").into();
    println!("{}", b.to_string());
}
"#);
    assert_eq!(
        out,
        "ok 8\nerr invalid digit found in string / ParseIntError { kind: InvalidDigit }\nerr negative / \"negative\"\nerr mine 7 / Mine { code: 7 }\nerr mine 200 / Mine { code: 200 }\ntext\n"
    );
}

/// The library's errors print Rust's messages, and `Debug` as Rust's does.
#[test]
fn library_errors_display() {
    let out = run(r#"
use std::error::Error;
fn main() {
    let e = "12x".parse::<i32>().unwrap_err();
    println!("{} | {:?}", e, e);
    println!("{}", "maybe".parse::<bool>().unwrap_err());
}
"#);
    assert_eq!(
        out,
        "invalid digit found in string | ParseIntError { kind: InvalidDigit }\nprovided string was not `true` or `false`\n"
    );
}

/// An `if` or `match` whose type holds a `dyn` pointer (`Result<_, Box<dyn
/// Error>>`, `Option<Box<dyn Shape>>`, a tuple) gives each branch that type,
/// so a `Box::new(..)` inside one (`Err(Box::new(e))`, `(n, Box::new(s))`)
/// becomes the `Box<dyn ..>`, as in Rust.
#[test]
fn branches_coerce_to_dyn_inside_other_types() {
    assert_eq!(
        run(r#"use std::error::Error;
use std::fmt;

#[derive(Debug)]
struct Bad(u32);
impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "bad {}", self.0) }
}
impl Error for Bad {}

#[derive(Debug)]
struct Worse;
impl fmt::Display for Worse {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "worse") }
}
impl Error for Worse {}

trait Shape { fn area(&self) -> f64; }
struct Sq(f64);
struct Circle(f64);
impl Shape for Sq { fn area(&self) -> f64 { self.0 * self.0 } }
impl Shape for Circle { fn area(&self) -> f64 { 3.0 * self.0 * self.0 } }

fn check(n: u32) -> Result<u32, Box<dyn Error>> {
    if n > 3 { Err(Box::new(Bad(n))) } else { Ok(n) }
}

fn classify(n: u32) -> Result<&'static str, Box<dyn Error>> {
    match n {
        0 => Ok("zero"),
        1..=9 => Err(Box::new(Bad(n))),
        _ => Err(Box::new(Worse)),
    }
}

fn maybe(n: u32) -> Option<Box<dyn Shape>> {
    if n == 0 {
        None
    } else if n % 2 == 0 {
        Some(Box::new(Sq(n as f64)))
    } else {
        Some(Box::new(Circle(n as f64)))
    }
}

fn nested(a: bool, b: bool) -> Result<u8, Box<dyn Error>> {
    if a {
        if b { Err(Box::new(Worse)) } else { Ok(1) }
    } else {
        Err(Box::new(Bad(7)))
    }
}

fn pair(n: u32) -> (u32, Box<dyn Shape>) {
    if n > 1 { (n, Box::new(Sq(1.5))) } else { (n, Box::new(Circle(1.0))) }
}

fn run() -> Result<u32, Box<dyn Error>> {
    let a = check(2)?;
    let b = check(a + 5)?;
    Ok(b)
}

fn main() {
    println!("{:?}", check(2).ok());
    for n in [0, 4, 12] {
        match classify(n) {
            Ok(s) => println!("ok {}", s),
            Err(e) => println!("err {}", e),
        }
    }
    for n in 0..4 {
        println!("{:?}", maybe(n).map(|s| s.area()));
    }
    for (a, b) in [(true, true), (true, false), (false, true)] {
        match nested(a, b) { Ok(v) => println!("{}", v), Err(e) => println!("{}", e) }
    }
    let (n, s) = pair(3);
    println!("{} {}", n, s.area());
    match run() { Ok(v) => println!("{}", v), Err(e) => println!("run: {}", e) }
}
"#),
        r#"Some(2)
ok zero
err bad 4
err worse
None
Some(3.0)
Some(4.0)
Some(27.0)
worse
1
bad 7
3 2.25
run: bad 7
"#
    );
}

/// `?` in a closure converts the error through `From` as in a function,
/// once the closure's return type is known (it passed the error on as it
/// was: a `ParseIntError` read as the `AppError`, `Neg(0)`).
#[test]
fn question_mark_in_closures_converts_errors() {
    let out = run(r#"
use std::num::ParseIntError;
#[derive(Debug)]
enum AppError { Parse(ParseIntError), Neg(i64) }
impl From<ParseIntError> for AppError { fn from(e: ParseIntError) -> Self { AppError::Parse(e) } }
fn one(p: &str) -> Result<i64, AppError> {
    let n: i64 = p.trim().parse()?;
    if n < 0 { Err(AppError::Neg(n)) } else { Ok(n) }
}
fn all(s: &str) -> Result<Vec<i64>, AppError> {
    s.split(',').map(|p| {
        let n: i64 = p.trim().parse()?;
        if n < 0 { Err(AppError::Neg(n)) } else { Ok(n) }
    }).collect()
}
fn main() {
    println!("{:?}", one("x"));
    println!("{:?}", all("4, x"));
    let r: Result<i64, AppError> = (|| { let n: i64 = "y".parse()?; Ok(n) })();
    println!("{:?}", r);
}
"#);
    assert_eq!(
        out,
        "Err(Parse(ParseIntError { kind: InvalidDigit }))\nErr(Parse(ParseIntError { kind: InvalidDigit }))\nErr(Parse(ParseIntError { kind: InvalidDigit }))\n"
    );
}
