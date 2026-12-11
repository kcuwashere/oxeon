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

/// Generic `From` impls (`impl<T> From<T> for Wrap<T>`, and the library's
/// for `Option`, `Box`, `Rc`, `Arc`, `Cell`, `RefCell`, `Mutex` and
/// `RwLock`): each gives its own type only, so a `Box<i32>` takes
/// `Box<T>`'s `from` and a `Box<dyn Error>` the error's, and a literal
/// takes the type the target's `from` does (`let o: Option<u32> = 3.into()`).
#[test]
fn generic_from_impls() {
    assert_eq!(
        run(r#"#[derive(Debug)]
struct Wrap<T>(T);

impl<T> From<T> for Wrap<T> {
    fn from(x: T) -> Wrap<T> { Wrap(x) }
}

fn name<S: Into<String>>(s: S) -> String { s.into() }
fn wide<N: Into<i64>>(n: N) -> i64 { n.into() }
fn wrap_it<T, W: Into<Wrap<T>>>(w: W) -> Wrap<T> { w.into() }

fn main() {
    println!("{}", name("x"));
    println!("{}", name(String::from("y")));
    println!("{}", wide(3u8) + wide(4i32));
    println!("{:?}", wrap_it::<u8, u8>(5));
    let o: Option<u32> = 3.into();
    println!("{:?}", o);
    let b: Box<i32> = Box::from(4);
    println!("{}", b);
    let w: Wrap<&str> = "z".into();
    println!("{:?}", w);
}
"#),
        r#"x
y
7
Wrap(5)
Some(3)
4
Wrap("z")
"#
    );
    assert_eq!(
        run(r#"use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};
use std::error::Error;
use std::fmt;

#[derive(Debug)]
struct Mine(i32);
impl fmt::Display for Mine {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "mine {}", self.0) }
}
impl Error for Mine {}

fn wrapped<T: Into<Option<u8>>>(x: T) -> Option<u8> { x.into() }

fn fails(bad: bool) -> Result<i32, Box<dyn Error>> {
    if bad {
        return Err(Box::from(Mine(4)));
    }
    Err(Mine(5))?
}

fn main() {
    let r: Rc<String> = String::from("rc").into();
    let a: Arc<Vec<i32>> = Arc::from(vec![1, 2]);
    let c: Cell<u32> = 5.into();
    let rc = RefCell::from(String::from("x"));
    rc.borrow_mut().push('y');
    let m: Mutex<i32> = Mutex::from(6);
    let l = RwLock::from(7u8);
    println!("{} {:?} {} {} {} {}", r, a, c.get(), rc.borrow(), *m.lock().unwrap(), *l.read().unwrap());
    let b: Box<(i32, char)> = (1, 'b').into();
    println!("{:?} {:?} {:?}", b, wrapped(3u8), wrapped(None));
    let o: Option<f64> = 2.5.into();
    println!("{:?}", o);
    match fails(true) { Err(e) => println!("{}", e), Ok(_) => {} }
    match fails(false) { Err(e) => println!("{}", e), Ok(_) => {} }
    let e: Box<dyn Error> = "text".into();
    println!("{}", e);
}
"#),
        r#"rc [1, 2] 5 xy 6 7
(1, 'b') Some(3) None
Some(2.5)
mine 4
mine 5
text
"#
    );
}

/// `T: Into<X>` needs a `From<T>` for `X`, not for anything: a generic
/// `From` impl for another type doesn't meet it.
#[test]
fn an_into_bound_needs_a_from_for_its_target() {
    assert_eq!(
        errors(
            "struct Wrap<T>(T);\n\
             impl<T> From<T> for Wrap<T> { fn from(x: T) -> Wrap<T> { Wrap(x) } }\n\
             fn f<T: Into<i64>>(x: T) -> i64 { x.into() }\n\
             struct C(i32);\n\
             fn main() { f(C(1)); }\n"
        ),
        ["the trait `Into<i64>` isn't implemented for `C`"]
    );
}

/// A `W: Into<A>` bound vouches for `w.into()` (and for passing `w` on to
/// another such function) when `A` has no `From` impls at all: its only
/// instance is `A` itself.
#[test]
fn an_into_bound_works_for_a_target_without_from_impls() {
    assert_eq!(
        run("struct A(u16);\n\
             fn f<W: Into<A>>(w: W) -> A { g(w) }\n\
             fn g<W: Into<A>>(w: W) -> A { w.into() }\n\
             fn main() { let a = f(A(3)); println!(\"{}\", a.0); }\n"),
        "3\n"
    );
}

/// `w.into()` under `W: Into<B>` makes a `B`, whatever is expected: rustc
/// says E0308 for an `A` (an `Into` bound to another type doesn't vouch
/// for it).
#[test]
fn an_into_bound_vouches_only_for_its_target() {
    let errs = oxeon_compiler::compile(
        "struct A;\nstruct B;\n\
         fn f<W: Into<B>>(w: W) -> A { w.into() }\n\
         fn main() { let _ = f(B); }\n",
    )
    .err()
    .expect("an error");
    let found: Vec<_> = errs.iter().map(|d| (d.code, d.message.as_str())).collect();
    assert_eq!(
        found,
        [(Some("E0308"), "mismatched types: expected `A`, found `B`")]
    );
}

/// `S: Into<FontSize>` given `24.0`: the float is the target's one `From`
/// impl for a float (`From<f32>`), as rustc infers it.
#[test]
fn a_float_literal_for_an_into_bound_takes_the_targets_from() {
    assert_eq!(
        run("#[derive(Debug)]\nstruct Size(f32);\n\
             impl From<f32> for Size { fn from(v: f32) -> Size { Size(v) } }\n\
             fn size<S: Into<Size>>(s: S) -> Size { s.into() }\n\
             fn main() { println!(\"{:?}\", size(24.0)); }\n"),
        "Size(24.0)\n"
    );
}

/// An enum whose variants have no fields, cast to a number (`suit as
/// usize`): its variant's index, or the value it sets (`Push = 0x10`, and
/// one more for each variant after), negative ones (`Low = -2`) and
/// constants (`BASE as isize`, `1 << 20`) included; `Ordering`'s are
/// `-1`, `0` and `1`.
#[test]
fn enums_as_numbers() {
    let src = r#"use std::cmp::Ordering;
#[derive(Debug, Clone, Copy, PartialEq)]
enum Suit { Clubs, Diamonds, Hearts, Spades }
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
enum Op { Nop = 0, Push = 0x10, Pop, Add = 0x20, Sub, Jump = 0x30 }
#[derive(Debug, Clone, Copy)]
enum Level { Low = -2, Mid, High = 10 }
const BASE: i32 = 100;
#[derive(Clone, Copy)]
enum Code { First = BASE as isize, Second, Big = 1 << 20 }
fn decode(b: u8) -> Option<Op> {
    [Op::Nop, Op::Push, Op::Pop, Op::Add, Op::Sub, Op::Jump].into_iter().find(|o| *o as u8 == b)
}
pub fn main() {
    let suits = [Suit::Clubs, Suit::Diamonds, Suit::Hearts, Suit::Spades];
    let mut hist = [0usize; 4];
    for s in suits.iter().chain(&[Suit::Hearts, Suit::Hearts]) { hist[*s as usize] += 1; }
    println!("{:?} {}", hist, Suit::Spades as u8);
    let ops = [Op::Nop, Op::Push, Op::Pop, Op::Add, Op::Sub, Op::Jump];
    let bytes: Vec<u8> = ops.iter().map(|&o| o as u8).collect();
    println!("{:?} {:?}", bytes, decode(0x21));
    println!("{} {} {} {}", Level::Low as i32, Level::Mid as i8, Level::High as i64, Level::Low as u8);
    println!("{} {} {}", Code::First as i32, Code::Second as u16, Code::Big as u32);
    println!("{} {} {}", Ordering::Less as i32, Ordering::Equal as i8, 3.cmp(&1) as i32);
    let s = Suit::Hearts;
    let r = &s;
    println!("{} {}", *r as i64, (s as u32 + 1) * 10);
    println!("{}", Level::Mid as i128);
}
"#;
    assert_eq!(
        run(src),
        "[1, 1, 3, 1] 3\n[0, 16, 17, 32, 33, 48] Some(Sub)\n-2 -1 10 254\n100 101 1048576\n-1 0 1\n2 30\n-1\n"
    );
}
