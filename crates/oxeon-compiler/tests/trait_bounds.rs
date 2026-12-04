//! Traits in bounds: supertraits, bounds on associated types (in `where`
//! clauses and in the trait), and `<T as Trait>::Item`.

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
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
        }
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

/// A supertrait's methods are there through a bound on the subtrait, in
/// the subtrait's default methods, and where the supertrait is required.
#[test]
fn supertraits() {
    let src = "trait Named { fn name(&self) -> String; }\n\
               trait Greeter: Named { fn greet(&self) -> String { format!(\"hi {}\", self.name()) } }\n\
               trait Loud: Greeter { fn shout(&self) -> String { self.greet().to_uppercase() } }\n\
               struct P;\n\
               impl Named for P { fn name(&self) -> String { \"p\".to_string() } }\n\
               impl Greeter for P {}\n\
               impl Loud for P {}\n\
               fn only_named<N: Named>(n: &N) -> String { n.name() }\n\
               fn hello<L: Loud>(l: &L) -> String { format!(\"{} {} {}\", l.shout(), l.greet(), only_named(l)) }\n\
               fn main() { println!(\"{}\", hello(&P)); }\n";
    assert_eq!(run(src), "HI P hi p p\n");
}

#[test]
fn an_impl_needs_its_supertraits() {
    assert_eq!(
        errors(
            "trait Named { fn name(&self) -> String; }\n\
             trait Greeter: Named {}\n\
             struct P;\n\
             impl Greeter for P {}\n\
             fn main() {}\n"
        ),
        ["the trait `Named` isn't implemented for `P`"]
    );
}

/// `<I as Iterator>::Item`, as a return type.
#[test]
fn qualified_associated_types() {
    let src = "fn first<I: Iterator>(mut it: I) -> Option<<I as Iterator>::Item> { it.next() }\n\
               fn main() { let v = vec![4, 5]; println!(\"{:?}\", first(v.iter())); }\n";
    assert_eq!(run(src), "Some(4)\n");
}

/// Bounds on associated types: in a `where` clause, with the trait named
/// or not, and in the trait itself.
#[test]
fn bounds_on_associated_types() {
    let src = "trait Named { fn name(&self) -> String; }\n\
               impl Named for i32 { fn name(&self) -> String { format!(\"#{}\", self) } }\n\
               fn names<I: Iterator>(it: I) -> String where I::Item: Named {\n\
                   let mut s = String::new(); for x in it { s.push_str(&x.name()); } s }\n\
               fn shown<I: Iterator>(mut it: I) -> String where <I as Iterator>::Item: std::fmt::Display {\n\
                   match it.next() { Some(x) => format!(\"[{}]\", x), None => String::new() } }\n\
               trait Shape { type Unit: Copy + std::fmt::Display; fn area(&self) -> Self::Unit; }\n\
               struct Sq(i32);\n\
               impl Shape for Sq { type Unit = i32; fn area(&self) -> i32 { self.0 * self.0 } }\n\
               fn show<S: Shape>(s: &S) -> String { format!(\"{}\", s.area()) }\n\
               fn main() { println!(\"{} {} {}\", names(vec![1, 2].into_iter()), shown(vec![7].into_iter()), show(&Sq(3))); }\n";
    assert_eq!(run(src), "#1#2 [7] 9\n");
}

/// `x.into()` through a bound in generic code: each instance calls the
/// target's `from` for its type, a program's own `From` impls included.
#[test]
fn conversions_through_bounds() {
    let src = "fn widen<T: Into<i64>>(x: T) -> i64 { x.into() }\n\
               fn total<I: Iterator>(it: I) -> i64 where I::Item: Into<i64> {\n\
                   let mut t = 0i64; for x in it { t += x.into(); } t }\n\
               struct C(i32);\n\
               impl From<C> for i64 { fn from(c: C) -> i64 { c.0 as i64 * 10 } }\n\
               fn main() { println!(\"{} {} {} {}\", widen(3i32), widen(2u8), widen(C(4)), total(vec![1i32, 2, 3].into_iter())); }\n";
    assert_eq!(run(src), "3 2 40 6\n");
}

#[test]
fn a_conversion_needs_its_bound() {
    assert_eq!(
        errors("fn h<T>(x: T) -> i64 { x.into() }\nfn main() {}\n"),
        ["the trait `From<T>` isn't implemented for `i64`"]
    );
    assert_eq!(
        errors(
            "fn f<T: Into<i64>>(x: T) -> i64 { x.into() }\n\
             struct C(i32);\n\
             fn main() { f(C(1)); }\n"
        ),
        ["the trait `Into<i64>` isn't implemented for `C`"]
    );
}

/// Bounds are checked on numbers too: a trait no number implements is an
/// error (an integer literal is checked as an `i32`), while the operators
/// the language gives numbers, and their library impls, meet bounds.
#[test]
fn bounds_on_numbers() {
    assert_eq!(
        errors("fn main() { let v: Vec<&str> = \"a5b\".split(5).collect(); }\n"),
        ["the trait `Pattern` isn't implemented for `i32`"]
    );
    assert_eq!(
        errors(
            "use std::ops::Neg;\n\
             fn neg<T: Neg<Output = T>>(x: T) -> T { -x }\n\
             fn main() { let _ = neg(3u8); }\n"
        ),
        ["the trait `Neg` isn't implemented for `u8`"]
    );
    let out = run(r#"
use std::ops::Add;
use std::fmt::Display;
use std::str::FromStr;
fn sum2<T: Add<Output = T> + Copy>(a: T, b: T) -> T { a + b }
fn show<T: Display>(x: T) -> String { format!("{x}") }
fn parse<T: FromStr>(s: &str) -> Option<T> { s.parse().ok() }
fn total<I: Iterator<Item = u8>>(it: I) -> u32 { it.map(|x| x as u32).sum() }
fn main() {
    println!("{} {} {} {:?}", sum2(1, 2), sum2(1.5, 2.0), show(3u8), parse::<i64>("7"));
    println!("{}", total(vec![1u8, 2].into_iter()));
}
"#);
    assert_eq!(out, "3 3.5 3 Some(7)\n3\n");
}

/// An integer in a tuple (or behind a reference) passed where a bound is
/// expected takes its type from the only impl the tuple could be, as in
/// Rust: `TcpStream::connect(("localhost", 8080))` needs a `u16`, from
/// `impl ToSocketAddrs for (&str, u16)`.
#[test]
fn integers_take_their_type_from_the_only_impl_that_fits() {
    let src = r#"
trait Addr {
    fn text(&self) -> String;
}
impl Addr for (&str, u16) {
    fn text(&self) -> String { format!("{}:{} u16 {}", self.0, self.1, self.1 == u16::MAX) }
}
impl Addr for (String, u16) {
    fn text(&self) -> String { format!("{}:{} String", self.0, self.1) }
}
impl Addr for (u8, u8, u8, u8) {
    fn text(&self) -> String { format!("{}.{}.{}.{}", self.0, self.1, self.2, self.3) }
}
impl<'a, T: Addr + ?Sized> Addr for &'a T {
    fn text(&self) -> String { (**self).text() }
}
fn show<A: Addr>(a: A) -> String {
    a.text()
}
struct Host;
impl Host {
    fn connect<A: Addr>(&self, a: A) -> String { a.text() }
}
fn main() {
    println!("{}", show(("localhost", 8080)));
    println!("{}", show(("max", 65535)));
    println!("{}", show((String::from("owned"), 80)));
    println!("{}", show((127, 0, 0, 1)));
    println!("{}", show(&("by reference", 1)));
    println!("{}", Host.connect(("method", 443)));
}
"#;
    assert_eq!(
        run(src),
        "localhost:8080 u16 false\nmax:65535 u16 true\nowned:80 String\n127.0.0.1\n\
         by reference:1 u16 false\nmethod:443 u16 false\n"
    );
}
