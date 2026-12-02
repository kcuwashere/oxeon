//! `From` and `Into`: `T::from(x)` choosing among several impls, `x.into()`,
//! `?` converting errors, Rust's number conversions; and values printed
//! with your own `fmt` inside a message that prints other things too.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints, and why it failed if it did.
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
    let result = instance.call("main", &[]);
    let calls = instance.take_host_calls();
    let mut out = String::new();
    for call in &calls {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
    }
    if result.is_err() {
        let (site, args) = HostCall::panic_in(&calls).expect("a panic");
        out.push_str(&render(&compiled.log_sites[site as usize].pieces, args));
    }
    out
}

fn errors(src: &str) -> Vec<String> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| d.message)
        .collect()
}

#[test]
fn from_into_and_question_mark() {
    let out = run(r#"
use std::fmt;
use std::num::ParseIntError;

#[derive(Debug)]
enum AppError {
    Parse(ParseIntError),
    Negative(i64),
    Missing(String),
}

impl From<ParseIntError> for AppError {
    fn from(e: ParseIntError) -> Self {
        AppError::Parse(e)
    }
}

impl From<String> for AppError {
    fn from(s: String) -> AppError {
        AppError::Missing(s)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            AppError::Parse(e) => write!(f, "not a number: {:?}", e),
            AppError::Negative(n) => write!(f, "{n} is negative"),
            AppError::Missing(what) => write!(f, "missing {what}"),
        }
    }
}

struct Meters(f64);

impl From<f64> for Meters {
    fn from(v: f64) -> Meters { Meters(v) }
}

struct Wrap<T> { inner: T }

impl<T> From<T> for Wrap<T> {
    fn from(inner: T) -> Wrap<T> { Wrap { inner } }
}

fn parse_positive(s: &str) -> Result<i64, AppError> {
    let n: i64 = s.trim().parse()?;
    if n < 0 {
        return Err(AppError::Negative(n));
    }
    Ok(n)
}

fn lookup(key: Option<&str>) -> Result<i64, AppError> {
    let k = key.ok_or(String::from("key"))?;
    let doubled = parse_positive(k)? * 2;
    Ok(doubled)
}

pub fn main() {
    for input in ["21", "-4", "x1"] {
        match parse_positive(input) {
            Ok(n) => println!("ok {n}"),
            Err(e) => println!("error: {e}"),
        }
    }
    println!("{:?} {}", lookup(Some("5")).ok(), lookup(None).unwrap_err());
    let wide: i64 = 7_i32.into();
    let f: f64 = 1.5_f32.into();
    let m: Meters = 2.5.into();
    let s: String = "hi".into();
    let w: Wrap<u8> = 3.into();
    let same: i32 = 5.into();
    println!("{wide} {f} {} {s} {} {same} {}", m.0, w.inner, u64::from(true));
    let e: AppError = String::from("name").into();
    println!("{e}");
}
"#);
    assert_eq!(
        out,
        "ok 21\nerror: -4 is negative\nerror: not a number: ParseIntError { kind: InvalidDigit }\nSome(10) missing key\n7 1.5 2.5 hi 3 5 1\nmissing name\n"
    );
}

#[test]
fn own_fmt_among_other_arguments() {
    let out = run(r#"
use std::fmt;
struct C(u8);
impl fmt::Display for C { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "c{}", self.0) } }
impl fmt::Debug for C { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "C<{}>", self.0) } }
pub fn main() {
    let v = vec![C(1), C(2)];
    let o = Some(C(3));
    println!("{:?} {} {:?} {} {:?}", v, C(4), o, 9, (C(5), 6));
    let s = format!("{:?}|{}", v, C(7));
    println!("{s}");
}
"#);
    assert_eq!(
        out,
        "[C<1>, C<2>] c4 Some(C<3>) 9 (C<5>, 6)\n[C<1>, C<2>]|c7\n"
    );
}

#[test]
fn conversions_that_dont_exist_are_errors() {
    assert_eq!(
        errors("struct A;\nstruct B;\npub fn f(a: A) -> B { a.into() }"),
        ["the trait `From<A>` isn't implemented for `B`"]
    );
    assert_eq!(
        errors("struct E;\npub fn f(s: &str) -> Result<i32, E> { let n: i32 = s.parse()?; Ok(n) }"),
        ["`?` couldn't convert the error to `E`"]
    );
    assert_eq!(
        errors("pub fn f() { let x = 5_u8.into(); }"),
        ["type annotations needed: what `into()` makes isn't known"]
    );
}
