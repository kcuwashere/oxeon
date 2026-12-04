//! Blanket impls: `impl<T: Display> Shout for T`, as Rust's.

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

/// The errors compiling `src` gives.
fn errors(src: &str) -> Vec<String> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// A blanket impl's methods on numbers and `str`, one through another, and through a bound.
#[test]
fn methods_on_primitives() {
    let out = run(r#"
use std::fmt::Display;
trait Shout { fn shout(&self) -> String; }
impl<T: Display> Shout for T { fn shout(&self) -> String { format!("{}!", self) } }
trait Double { fn double(&self) -> i64; }
impl Double for i64 { fn double(&self) -> i64 { self * 2 } }
trait Quad { fn quad(&self) -> i64; }
impl<T: Double> Quad for T { fn quad(&self) -> i64 { self.double() * 2 } }
fn loud<S: Shout>(s: &S) -> String { s.shout() }
fn main() {
    println!("{} {} {}", 5i32.shout(), "hi".shout(), 3i64.quad());
    println!("{}", loud(&2.5));
}
"#);
    assert_eq!(out, "5! hi! 12\n2.5!\n");
}

/// A type's own impl beside a blanket one, which its bound keeps from the type; a struct and `String` meeting a bound through the blanket impl.
#[test]
fn a_types_own_impl_comes_first() {
    let out = run(r#"
use std::fmt;
use std::fmt::Display;
trait Shout { fn shout(&self) -> String; }
impl<T: Display> Shout for T { fn shout(&self) -> String { format!("{}!", self) } }
struct P;
impl Shout for P { fn shout(&self) -> String { String::from("P direct") } }
struct Q(i32);
impl fmt::Display for Q { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "Q{}", self.0) } }
fn loud<S: Shout>(s: &S) -> String { s.shout() }
fn twice<S: Shout + ?Sized>(s: &S) -> String { format!("{}{}", s.shout(), s.shout()) }
fn main() {
    println!("{} {} {} {}", P.shout(), Q(3).shout(), loud(&P), loud(&Q(4)));
    println!("{} {}", loud(&String::from("s")), twice("x"));
}
"#);
    assert_eq!(out, "P direct Q3! P direct Q4!\ns! x!x!\n");
}

/// Over a trait of the program's: the impl's methods, the trait's defaults, and `T: Into<i64>`.
#[test]
fn over_a_programs_own_trait() {
    let out = run(r#"
trait Shape { fn area(&self) -> f64; fn name(&self) -> String { String::from("shape") } }
trait Describe { fn describe(&self) -> String; fn short(&self) -> String { format!("<{}>", self.describe()) } }
impl<T: Shape> Describe for T { fn describe(&self) -> String { format!("{} of area {:.1}", self.name(), self.area()) } }
struct Sq(f64);
impl Shape for Sq { fn area(&self) -> f64 { self.0 * self.0 } fn name(&self) -> String { String::from("square") } }
struct Ci(f64);
impl Shape for Ci { fn area(&self) -> f64 { 3.14 * self.0 * self.0 } }
fn all<D: Describe>(items: &[D]) -> Vec<String> { items.iter().map(|d| d.short()).collect() }
trait Widen { fn widen(self) -> i64; }
impl<T: Into<i64>> Widen for T { fn widen(self) -> i64 { self.into() * 10 } }
fn main() {
    println!("{} | {}", Sq(2.0).describe(), Ci(1.0).short());
    println!("{:?}", all(&[Sq(1.0), Sq(3.0)]));
    println!("{} {}", 7i32.widen(), 3u8.widen());
}
"#);
    assert_eq!(
        out,
        "square of area 4.0 | <shape of area 3.1>\n[\"<square of area 1.0>\", \"<square of area 9.0>\"]\n70 30\n"
    );
}

/// A type that doesn't meet the blanket impl's bound doesn't get it.
#[test]
fn bounds_not_met() {
    let errs = errors(
        r#"
use std::fmt::Display;
trait Shout { fn shout(&self) -> String; }
impl<T: Display> Shout for T { fn shout(&self) -> String { format!("{}!", self) } }
struct R;
fn loud<S: Shout>(s: &S) -> String { s.shout() }
fn main() {
    println!("{}", R.shout());
    println!("{}", loud(&R));
}
"#,
    );
    assert_eq!(
        errs,
        [
            "no method named `shout` found for `R`",
            "the trait `Shout` isn't implemented for `R`"
        ]
    );
}

/// A trait implemented for tuples (`impl ToSocketAddrs for (&str, u16)`),
/// called through a bound and on a tuple directly (whose literals take the
/// impl's types, as in Rust).
#[test]
fn impls_for_tuples() {
    let out = run(r#"
trait Describe {
    fn describe(&self) -> String;
}

impl Describe for (&str, u16) {
    fn describe(&self) -> String {
        format!("{}:{}", self.0, self.1)
    }
}

impl Describe for (u8, bool, char) {
    fn describe(&self) -> String {
        format!("{} {} {}", self.0, self.1, self.2)
    }
}

fn show<T: Describe>(t: T) -> String {
    t.describe()
}

fn main() {
    let port: u16 = 80;
    println!("{}", show(("example.com", port)));
    println!("{}", show((7u8, true, 'x')));
    let t = ("localhost", 8080);
    println!("{} {}", t.describe(), (1, false, 'y').describe());
}
"#);
    assert_eq!(out, "example.com:80\n7 true x\nlocalhost:8080 1 false y\n");
    assert_eq!(
        errors("fn main() { let t = (1, 2); t.nope(); }"),
        ["no method named `nope` found for `(_, _)`"]
    );
}
