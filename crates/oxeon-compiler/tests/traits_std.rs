//! `impl fmt::Display` and `fmt::Debug` (with `write!`), `impl PartialEq`,
//! `PartialOrd` and `Ord` by hand, `Ordering` with `cmp`, `partial_cmp`
//! and `sort_by`, `max_by` and the like, type aliases, and Rust's prelude in
//! nested modules.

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
fn display_debug_and_ordering() {
    let out = run(r#"
use std::cmp::Ordering;
use std::fmt;

enum Suit { Hearts, Spades }

impl fmt::Display for Suit {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Suit::Hearts => f.write_str("♥"),
            Suit::Spades => write!(f, "♠"),
        }
    }
}

struct Card { rank: u8, suit: Suit }

impl fmt::Display for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.rank, self.suit)
    }
}

impl fmt::Debug for Card {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(f, "Card <{}>", self.rank)?;
        write!(f, "end")
    }
}

struct Wrap<T> { inner: T }

impl<T: fmt::Display> fmt::Display for Wrap<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "[{}]", self.inner)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Player { name: String, score: u32 }

impl PartialOrd for Player {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) }
}

impl Ord for Player {
    fn cmp(&self, other: &Self) -> Ordering {
        other.score.cmp(&self.score).then_with(|| self.name.cmp(&other.name))
    }
}

#[derive(Debug, PartialEq, PartialOrd, Clone, Copy)]
struct P2 { x: i32, y: i32 }

fn show<T: fmt::Display>(x: T) -> String { format!("<{}>", x) }

pub fn main() {
    let c = Card { rank: 7, suit: Suit::Hearts };
    println!("{} {} {:?}", c, Suit::Spades, c);
    println!("{} {}", Wrap { inner: Wrap { inner: 5 } }, Wrap { inner: c });
    println!("{} {}", show(Suit::Hearts), Suit::Spades.to_string().len());
    let mut players = vec![
        Player { name: String::from("bo"), score: 3 },
        Player { name: String::from("al"), score: 3 },
        Player { name: String::from("cy"), score: 9 },
    ];
    players.sort();
    let names: Vec<&str> = players.iter().map(|p| p.name.as_str()).collect();
    println!("{:?} {}", names, players[0] < players[1]);
    println!("{:?} {:?}", 2.5_f64.partial_cmp(&1.0), "b".cmp("a"));
    println!("{:?} {:?}", (1, "x").cmp(&(1, "y")), P2 { x: 1, y: 2 }.partial_cmp(&P2 { x: 1, y: 1 }));
    let mut words = vec!["pear", "fig", "apple"];
    words.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
    println!("{:?} {}", words, std::cmp::min(4, 2));
    let mut ps = vec![P2 { x: 2, y: 0 }, P2 { x: 1, y: 5 }];
    ps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("{:?} {:?}", ps, Ordering::Greater.cmp(&Ordering::Less));
}
"#);
    assert_eq!(
        out,
        "7\u{2665} \u{2660} Card <7>\nend\n[[5]] [7\u{2665}]\n<\u{2665}> 3\n[\"cy\", \"al\", \"bo\"] true\nSome(Greater) Greater\nLess Some(Greater)\n[\"fig\", \"pear\", \"apple\"] 2\n[P2 { x: 1, y: 5 }, P2 { x: 2, y: 0 }] Greater\n"
    );
}

#[test]
fn partial_eq_and_partial_ord_by_hand() {
    let out = run(r#"
        use std::cmp::Ordering;

        struct Version { major: u32, minor: u32 }

        // Equal when the major versions are.
        impl PartialEq for Version {
            fn eq(&self, other: &Version) -> bool {
                self.major == other.major
            }
        }

        impl PartialOrd for Version {
            fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
                if self.minor == 99 || other.minor == 99 {
                    return None;
                }
                Some(self.major.cmp(&other.major))
            }
        }

        fn largest<T: PartialOrd>(items: &[T]) -> &T {
            let mut best = &items[0];
            for x in items {
                if x > best {
                    best = x;
                }
            }
            best
        }

        pub fn main() {
            let a = Version { major: 1, minor: 0 };
            let b = Version { major: 1, minor: 5 };
            let c = Version { major: 2, minor: 0 };
            let odd = Version { major: 3, minor: 99 };
            println!("{} {} {} {}", a == b, a != c, a < c, a <= b);
            println!("{} {} {}", odd < a, odd > a, odd == odd);
            let v = vec![a, c, b];
            println!("{} {}", largest(&v).major, v.contains(&Version { major: 2, minor: 7 }));
        }
    "#);
    assert_eq!(out, "true true true true\nfalse false true\n2 true\n");
}

#[test]
fn max_by_and_min_by() {
    let out = run(r#"
#[derive(Debug)]
struct T { name: &'static str, age: u32 }
pub fn main() {
    let v = vec![T { name: "a", age: 30 }, T { name: "b", age: 20 }, T { name: "c", age: 30 }];
    let oldest = v.iter().max_by_key(|t| t.age).unwrap();
    let youngest = v.iter().min_by_key(|t| t.age).unwrap();
    let longest = v.iter().max_by(|a, b| a.name.cmp(b.name)).unwrap();
    let first = v.iter().min_by(|a, b| a.age.cmp(&b.age)).unwrap();
    println!("{} {} {} {}", oldest.name, youngest.name, longest.name, first.name);
    let xs = [2.5, -1.0, 7.25];
    let best = xs.iter().max_by(|a, b| a.partial_cmp(b).unwrap()).unwrap();
    println!("{best}");
}
"#);
    assert_eq!(out, "c b c b\n7.25\n");
}

#[test]
fn type_aliases_and_the_prelude_in_modules() {
    let out = run(r#"
        type Grid = Vec<Vec<u8>>;
        type Res<T> = Result<T, String>;

        mod parse {
            pub fn digit(c: char) -> Option<u32> {
                if c.is_ascii_digit() { Some(c as u32 - '0' as u32) } else { None }
            }
            pub fn check(ok: bool) -> Result<(), String> {
                if ok { Ok(()) } else { Err(String::from("no")) }
            }
        }

        fn first(g: &Grid) -> Res<u8> {
            match g.first().and_then(|row| row.first()) {
                Some(x) => Ok(*x),
                None => Err(String::from("empty")),
            }
        }

        pub fn main() {
            let g: Grid = vec![vec![7, 8], vec![9]];
            println!("{:?} {:?}", first(&g), first(&Vec::new()));
            println!("{:?} {:?} {:?}", parse::digit('4'), parse::digit('x'), parse::check(false));
        }
    "#);
    assert_eq!(out, "Ok(7) Err(\"empty\")\nSome(4) None Err(\"no\")\n");
}

#[test]
fn comparing_without_the_traits_is_an_error() {
    assert_eq!(
        errors("pub fn f() { let _ = 1.5_f32.cmp(&2.0); }"),
        ["`f32` doesn't implement `Ord`"]
    );
    assert_eq!(
        errors("struct S { a: i32 }\npub fn f(s: S) { let _ = s.cmp(&s); }"),
        ["no method named `cmp` found for `S`: it doesn't implement `Ord`"]
    );
    assert_eq!(
        errors("struct S { a: i32 }\npub fn f(s: S) { println!(\"{}\", s); }"),
        ["`S` doesn't implement `Display`"]
    );
}

/// Qualified paths in expressions: `<Sq as Shape>::sides()`,
/// `<u8 as Default>::default()`, `<Vec<u8>>::new()`, `<T as Shape>::f` in
/// generic code, and a trait's default method called by the type's name.
#[test]
fn qualified_paths() {
    assert_eq!(
        run(r#"trait Shape {
    fn sides() -> u32;
    fn name(&self) -> String { String::from("shape") }
}
struct Sq;
impl Shape for Sq {
    fn sides() -> u32 { 4 }
}
impl Default for Sq {
    fn default() -> Sq { Sq }
}

fn total<T: Shape>() -> u32 { <T as Shape>::sides() * 2 }

fn main() {
    let a = <u8 as Default>::default();
    let v = <Vec<u8>>::new();
    let s = <Sq as Shape>::sides();
    let n = <Sq as Shape>::name(&Sq);
    let d: Sq = <Sq as Default>::default();
    let parsed = <i64 as std::str::FromStr>::from_str("42").unwrap();
    println!("{} {} {} {} {} {} {}", a, v.len(), s, n, total::<Sq>(), parsed, <Sq as Shape>::name(&d));
}
"#),
        r#"0 0 4 shape 8 42 shape
"#
    );
}

/// `<T as Trait>::f` on any type (`&str`, `&u8`, `Vec<u8>`, a tuple), with
/// the trait's arguments (`<u32 as From<u8>>::from`), in generic code, and
/// as a value (`map(<u32 as Clone>::clone)`). It was refused on a type
/// that isn't a name. Also Rust, printing what rustc's build prints.
#[test]
fn qualified_paths_on_any_type() {
    assert_eq!(
        run(r#"trait Show {
    fn show(&self) -> String;
    fn kind() -> &'static str;
}
impl Show for u8 {
    fn show(&self) -> String { format!("u8 {self}") }
    fn kind() -> &'static str { "byte" }
}
impl<'a> Show for &'a str {
    fn show(&self) -> String { format!("str {self}") }
    fn kind() -> &'static str { "text" }
}
impl<T: Show> Show for Vec<T> {
    fn show(&self) -> String { format!("{} items", self.len()) }
    fn kind() -> &'static str { "list" }
}
trait Named { fn name(&self) -> String; }
struct P;
impl Named for P { fn name(&self) -> String { "named".into() } }
impl Show for P { fn show(&self) -> String { "shown".into() } fn kind() -> &'static str { "p" } }
trait Show2 { fn show2(&self) -> String; }
impl<'a> Show2 for &'a u8 { fn show2(&self) -> String { format!("ref {}", **self) } }
impl Show2 for u8 { fn show2(&self) -> String { format!("u8 {self}") } }
fn describe<T: Show>(x: &T) -> String { format!("{} {}", <T as Show>::kind(), <T as Show>::show(x)) }
fn main() {
    println!("{} {}", <&str as Show>::show(&"hi"), <&str as Show>::kind());
    println!("{} {}", <Vec<u8> as Show>::show(&vec![1, 2]), <Vec<u8>>::new().len());
    println!("{} {}", describe(&7u8), describe(&P));
    println!("{} {}", <P as Named>::name(&P), <P as Show>::show(&P));
    let n = <u32 as From<u8>>::from(200u8) + 1;
    let s = <String as From<&str>>::from("abc");
    println!("{n} {s} {}", <i64 as Default>::default());
    let total: u32 = [1u32, 2, 3].iter().map(<u32 as Clone>::clone).sum();
    println!("{total}");
    let t = <(u8, bool) as Default>::default();
    println!("{:?} {}", t, <&u8 as Show2>::show2(&&5));
}
"#),
        "str hi text\n2 items 0\nbyte u8 7 p shown\nnamed shown\n201 abc 0\n6\n(0, false) ref 5\n"
    );
}

/// When two of a type's traits have a method by one name, `<S as B>::f`
/// is `B`'s (it was the first trait's).
#[test]
fn qualified_paths_pick_the_trait() {
    assert_eq!(
        run(r#"trait A { fn f(&self) -> u32; }
trait B { fn f(&self) -> u32; }
struct S;
impl A for S { fn f(&self) -> u32 { 1 } }
impl B for S { fn f(&self) -> u32 { 2 } }
fn main() {
    println!("{} {}", <S as A>::f(&S), <S as B>::f(&S));
    println!("{} {}", A::f(&S), B::f(&S));
}
"#),
        "1 2\n1 2\n"
    );
}

/// Without a trait, a qualified path needs a type that's a name.
#[test]
fn qualified_path_without_a_trait() {
    assert_eq!(
        errors("fn main() { let n = <[u8]>::len(&[1u8, 2]); }"),
        ["a qualified path on a type that isn't a name needs its trait: `<&T as Trait>::f`"]
    );
}

/// The methods of the traits the compiler knows by name, called by path:
/// `Clone::clone(&v)`, `Into::into(x)`, `ToOwned::to_owned(s)`,
/// `ToString::to_string(&x)` (as a value too), `Ord::cmp`/`max`/`min`, and
/// `PartialEq::eq`/`ne`, `PartialOrd::lt` as the operators they are. They
/// didn't compile. Also Rust, printing what rustc's build prints.
#[test]
fn compiler_traits_by_path() {
    assert_eq!(
        run(r#"use std::cmp::Ordering;
#[derive(Clone, Debug, PartialEq, PartialOrd)]
struct P(u8, String);
fn main() {
    let v = vec![1, 2];
    let w = Clone::clone(&v);
    let n: u64 = Into::into(5u32);
    let s: String = ToOwned::to_owned("a");
    let t = ToString::to_string(&5) + &ToString::to_string("x");
    let d = PartialEq::eq(&1, &1) && PartialEq::ne(&1u8, &2);
    let o: Ordering = Ord::cmp(&1, &2);
    let m = Ord::max(3, 9) + Ord::min(4, 2);
    let lt = PartialOrd::lt(&1, &2);
    let q = Clone::clone(&P(7, "z".into()));
    let names: Vec<String> = ["a", "b"].iter().map(ToString::to_string).collect();
    println!("{:?} {} {} {} {} {:?} {} {} {:?} {:?}", w, n, s, t, d, o, m, lt, q, names);
}
"#),
        "[1, 2] 5 a 5x true Less 11 true P(7, \"z\") [\"a\", \"b\"]\n"
    );
}

/// `dyn Display` and `dyn Debug`, of any type that prints (numbers, text,
/// `Vec`s, types with their own `fmt`), boxed in a `Vec` too, with the
/// placeholder's width; `to_string()` on one; and `eq`, `ne`, `lt`, `le`,
/// `gt` and `ge` as methods. None of them compiled. Also Rust, printing
/// what rustc's build prints.
#[test]
fn dyn_display_and_comparison_methods() {
    assert_eq!(
        run(r#"use std::fmt::{self, Debug, Display};

struct P;
impl Display for P {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad("p")
    }
}
#[derive(Debug)]
struct Q {
    n: u8,
}

fn show(items: &[Box<dyn Display>]) -> String {
    items.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")
}

fn main() {
    let d: &dyn Display = &5;
    let s: &dyn Display = &"text";
    let owned: &dyn Display = &String::from("owned");
    let p: &dyn Display = &P;
    println!("[{}] [{:>6}] [{}] [{:<4}]", d, s, owned, p);
    let v: Vec<Box<dyn Display>> = vec![Box::new(P), Box::new(3), Box::new(2.5), Box::new('c'), Box::new(true)];
    for x in &v {
        print!("{} ", x);
    }
    println!();
    println!("{}", show(&v));
    let dbg: Vec<Box<dyn Debug>> = vec![Box::new(vec![1, 2]), Box::new(Q { n: 4 }), Box::new("q")];
    println!("{:?}", dbg.iter().map(|x| format!("{:?}", x)).collect::<Vec<_>>());
    println!("{} {}", d.to_string(), ToString::to_string(d));
    println!("{} {} {} {}", 1.ne(&2), 3.lt(&4), 5u8.ge(&5), 'a'.gt(&'b'));
}
"#),
        "[5] [  text] [owned] [p   ]\np 3 2.5 c true \np,3,2.5,c,true\n[\"[1, 2]\", \"Q { n: 4 }\", \"\\\"q\\\"\"]\n5 5\ntrue true true false\n"
    );
}

/// More trait methods by path: through a type (`P::clone(&p)` with
/// `#[derive(Clone)]`, `String::clone`, `u64::cmp(&5, &x)`, whose `5` is
/// the type's), with the trait's argument written (`Into::<u64>::into`,
/// `TryInto::<u8>::try_into`, and a library trait's, `AsRef::<str>::as_ref`,
/// whose result was unknown, so borrowing a temporary looked longer than
/// it is). They didn't compile. A module's function by the same name stays
/// a call. Also Rust, printing what rustc's build prints.
#[test]
fn trait_methods_through_types_and_written_arguments() {
    assert_eq!(
        run(r#"use std::cmp::Ordering;
use std::convert::TryInto;
use std::rc::Rc;
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct P(u8, String);
mod util {
    pub fn clone(x: i32) -> i32 { x + 1 }
}
fn main() {
    let n = AsRef::<str>::as_ref(&String::from("abc")).len();
    let p = P(1, "a".into());
    let q = P::clone(&p);
    let r = P(2, "b".into());
    let c = (P::eq(&p, &q), P::ne(&p, &r), P::lt(&p, &r), P::ge(&p, &r));
    let o: Ordering = P::cmp(&r, &p);
    let po = P::partial_cmp(&p, &r);
    let s = String::clone(&String::from("s"));
    let x: u64 = 9;
    let prims = (i32::clone(&5), u8::eq(&1, &2), u64::cmp(&5, &x), i64::lt(&-5, &-3));
    let f = f64::partial_cmp(&1.5, &0.5);
    let opt = Option::<u8>::eq(&Some(1), &None);
    let v = Vec::<u8>::clone(&vec![1, 2]);
    let big = Into::<u64>::into(7u32) << 40;
    let fit: Result<u8, _> = TryInto::<u8>::try_into(300u32);
    let rc = Rc::new(4);
    let rc2 = Rc::clone(&rc);
    println!("{} {:?} {:?} {:?} {:?} {} {:?} {:?} {} {:?} {} {} {} {}",
        n, q, c, o, po, s, prims, f, opt, v, big, fit.is_err(), Rc::strong_count(&rc2), util::clone(4));
}
"#),
        "3 P(1, \"a\") (true, true, true, false) Greater Some(Less) s (5, false, Less, true) Some(Greater) false [1, 2] 7696581394432 true 2 5\n"
    );
}

/// `Ord`'s `max`, `min` and `clamp` on types that derive or implement it,
/// as methods, through the type (`P::max(p, q)`) or the trait
/// (`Ord::max`), in generic code, and on tuples, text, `Option`s and
/// arrays. A type's own `max` comes first. As rustc's build prints.
#[test]
fn ord_max_min_and_clamp() {
    assert_eq!(
        run(r#"use std::cmp::Ordering;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct P { x: i32, y: i32 }
#[derive(Debug, PartialEq, Eq)]
struct V(u32);
impl PartialOrd for V { fn partial_cmp(&self, o: &Self) -> Option<Ordering> { Some(self.cmp(o)) } }
impl Ord for V { fn cmp(&self, o: &Self) -> Ordering { o.0.cmp(&self.0) } }
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum E { A, B(String), C }
fn main() {
    let p = P { x: 1, y: 2 };
    let q = P { x: 1, y: 5 };
    println!("{:?} {:?} {:?}", p.max(q), p.min(q), P::max(p, q));
    println!("{:?}", P { x: 9, y: 0 }.clamp(p, q));
    println!("{:?} {:?}", V(3).max(V(7)), V(3).min(V(7)));
    println!("{:?}", std::cmp::max(V(1), V(2)));
    println!("{:?} {:?}", E::B("x".into()).max(E::A), E::C.min(E::B("y".into())));
    println!("{:?}", Ord::max(p, q));
    println!("{}", "abc".to_string().max("abd".to_string()));
    let v = vec![q, p];
    println!("{:?}", v.iter().max());
}
"#),
        "P { x: 1, y: 5 } P { x: 1, y: 2 } P { x: 1, y: 5 }\nP { x: 1, y: 5 }\nV(3) V(7)\nV(1)\nB(\"x\") B(\"y\")\nP { x: 1, y: 5 }\nabd\nSome(P { x: 1, y: 5 })\n"
    );
    assert_eq!(
        run(
            r#"#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct P { x: i32 }
struct Q;
impl Q { fn max(a: i32, b: i32) -> i32 { a * 100 + b } }
fn big<T: Ord>(a: T, b: T) -> T { a.max(b) }
fn main() {
    let p = P { x: 1 };
    let q = P { x: 4 };
    println!("{:?} {} {}", big(p, q), big(3, 9), big("x".to_string(), "a".to_string()));
    println!("{}", Q::max(1, 2));
    println!("{:?} {:?}", (1, 2).max((1, 3)), "a".max("b"));
    let r = &p;
    println!("{:?} {:?}", r.max(&q), 2.5f64.max(1.0));
    println!("{:?} {:?}", Some(3).min(None), [1, 2].max([1, 1]));
}
"#
        ),
        "P { x: 4 } 9 x\n102\n(1, 3) \"b\"\nP { x: 4 } 2.5\nNone [1, 2]\n"
    );
    assert_eq!(
        errors("struct N;\nfn main() { let _ = N.max(N); }\n"),
        ["no method named `max` found for `N`"]
    );
}

/// A trait's associated constants in generic code: `Self::SIDES` in a
/// default method and `T::SIDES` in a generic function are the impl's for
/// each type, a default (`const NAME: &str = "shape";`) when the impl has
/// none, and `<Sq as Shape>::SIDES`. An impl leaving out a trait argument
/// that defaults to `Self` (`impl Sum for Pts`) is `Sum<Pts>`.
#[test]
fn trait_constants_and_default_trait_arguments() {
    let out = run(r#"
use std::iter::Sum;

trait Shape {
    const SIDES: u32;
    const NAME: &'static str = "shape";
    fn describe(&self) -> String {
        format!("{} with {} sides", Self::NAME, Self::SIDES)
    }
}
struct Tri;
struct Sq;
impl Shape for Tri {
    const SIDES: u32 = 3;
}
impl Shape for Sq {
    const SIDES: u32 = 4;
    const NAME: &'static str = "square";
}

fn total_sides<A: Shape, B: Shape>() -> u32 {
    A::SIDES + B::SIDES
}

#[derive(Debug, Clone, Copy)]
struct Pts(u32);
impl Sum for Pts {
    fn sum<I: Iterator<Item = Pts>>(it: I) -> Pts {
        Pts(it.map(|p| p.0).sum())
    }
}

fn main() {
    println!("{} | {}", Tri.describe(), Sq.describe());
    println!("{} {}", total_sides::<Tri, Sq>(), <Sq as Shape>::SIDES);
    let p: Pts = vec![Pts(2), Pts(5)].into_iter().sum();
    println!("{p:?}");
}
"#);
    assert_eq!(
        out,
        "shape with 3 sides | square with 4 sides\n7 4\nPts(7)\n"
    );
}

/// `a.max(b)` on references to numbers is `Ord`'s for `&u8`, giving a
/// reference (`*a.max(b)`, a `fold` keeping `&i64`), as in Rust, not the
/// number's own `max` found through the reference.
#[test]
fn ord_methods_on_references_to_numbers() {
    let src = r#"pub fn main() {
    let (a, b) = (&3u8, &7u8);
    let m: &u8 = a.max(b);
    println!("{} {} {}", *a.max(b), *a.min(b), a.clamp(&4, &6));
    let v = vec![5i64, -2, 9];
    let big = v.iter().fold(&v[0], |acc, x| acc.max(x));
    let small = v.iter().copied().fold(i64::MAX, |acc, x| acc.min(x));
    println!("{} {} {}", m, big, small);
    let pairs = [(2u32, 5u32), (8, 1)];
    for (x, y) in pairs.iter() { print!("{} ", x.max(y)); }
    println!();
    let n = 10i32;
    println!("{} {}", n.max(3), (&n).max(&20));
}
"#;
    assert_eq!(run(src), "7 3 4\n7 9 -2\n5 8 \n10 20\n");
}
