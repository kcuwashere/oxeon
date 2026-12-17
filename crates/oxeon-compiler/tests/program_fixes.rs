//! Fixes found writing the reference programs (docs/PROGRAMS.md): each
//! program is also Rust, and prints what it prints built by rustc.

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

/// The errors compiling `src` gives.
fn errors(src: &str) -> Vec<String> {
    match oxeon_compiler::compile(src) {
        Ok(_) => Vec::new(),
        Err(e) => e.into_iter().map(|d| d.message).collect(),
    }
}

/// `matches!`, with `|` patterns, ranges, guards and `ref` bindings.
#[test]
fn matches_macro() {
    assert_eq!(
        run(r#"
#[derive(Debug)]
enum E { A(i32), B(String), C }
fn main() {
    let v = vec![E::A(3), E::B(String::from("x")), E::C, E::A(10)];
    for e in &v {
        println!("{} {} {}", matches!(e, E::A(_)), matches!(e, E::A(n) if *n > 5), matches!(*e, E::B(_) | E::C));
    }
    let b = b'7';
    println!("{}", matches!(b, b'0'..=b'9'));
    let s = Some(String::from("hi"));
    println!("{} {:?}", matches!(s, Some(ref t) if t.len() == 2), s);
}
"#),
        "true false false\nfalse false true\nfalse false true\ntrue true false\ntrue\ntrue Some(\"hi\")\n"
    );
}

/// A guard sees its bindings without moving out of the value; each value is dropped once.
#[test]
fn guards_dont_move_and_drops_run_once() {
    assert_eq!(
        run(r#"
struct D(i32);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
fn pick(o: Option<D>) {
    match o {
        Some(d) if d.0 == 2 => println!("two"),
        Some(d) if d.0 > 5 => println!("big {}", d.0),
        Some(d) => println!("got {}", d.0),
        None => println!("none"),
    }
    println!("end");
}
fn main() {
    pick(Some(D(1)));
    pick(Some(D(2)));
    pick(Some(D(9)));
    pick(None);
}
"#),
        "got 1\ndrop 1\nend\ntwo\ndrop 2\nend\nbig 9\ndrop 9\nend\nnone\nend\n"
    );
}

/// A failed guard leaves the value for the next arm, which moves it.
#[test]
fn a_failed_guard_leaves_the_value_to_the_next_arm() {
    assert_eq!(
        run(r#"
fn f(r: Result<String, String>) -> String {
    let text = match r {
        Ok(t) => t,
        Err(e) if e.len() == 1 => return String::from("short"),
        Err(e) => return e,
    };
    text
}
fn main() { println!("{} {} {}", f(Ok(String::from("a"))), f(Err(String::from("b"))), f(Err(String::from("long")))); }
"#),
        "a short long\n"
    );
}

/// The closure `find` and `ok_or_else` take holds a borrow that their result can't: the result may outlive it.
#[test]
fn closures_given_to_find_and_ok_or_else_dont_reach_the_result() {
    assert_eq!(
        run(r#"
fn f<'a>(v: &'a [(String, i32)], name: &str) -> Option<&'a (String, i32)> {
    v.iter().find(|(k, _)| k == name)
}
fn g(o: Option<i32>, name: &str) -> Result<i32, String> {
    o.ok_or_else(|| format!("no {name}"))
}
fn h<'a>(o: Option<&'a i32>, name: &str) -> Result<&'a i32, String> {
    o.ok_or_else(|| format!("no {name}"))
}
fn main() {
    let v = vec![(String::from("a"), 1)];
    println!("{:?} {:?} {:?}", f(&v, "a"), g(None, "x"), h(Some(&3), "y"));
}
"#),
        "Some((\"a\", 1)) Err(\"no x\") Ok(3)\n"
    );
}

/// A closure's tuple pattern on `&&(A, B)` (`find`'s `&Self::Item`).
#[test]
fn closure_patterns_see_through_references() {
    assert_eq!(
        run(r#"
fn main() {
    let v = vec![(String::from("a"), 1), (String::from("b"), 2)];
    let t = &&v[0];
    let (k, n) = t;
    println!("{k} {n}");
    let found = v.iter().find(|(k, _)| k == "b");
    println!("{:?}", found);
    let f = |(k, _): &(String, i32)| k.len();
    println!("{}", f(&v[1]));
}
"#),
        "a 1\nSome((\"b\", 2))\n1\n"
    );
}

/// `AsRef<str>` and `AsRef<[u8]>` bounds, on text, `String`s, references and `Vec`s.
#[test]
fn as_ref_bounds() {
    assert_eq!(
        run(r#"
fn show<S: AsRef<str>>(s: S) -> usize { s.as_ref().len() }
fn bytes<B: AsRef<[u8]>>(b: B) -> usize { b.as_ref().len() }
fn main() {
    let owned = String::from("abc");
    println!("{} {} {} {}", show("hi"), show(&owned), show(owned.clone()), bytes(vec![1u8, 2]));
    println!("{}", bytes("xyz"));
}
"#),
        "2 3 3 2\n3\n"
    );
}

/// A method of a bound with arguments (`S: Conv<str>`) returns the bound's type.
#[test]
fn methods_of_generic_bounds_get_their_arguments() {
    assert_eq!(
        run(r#"
trait Conv<T: ?Sized> { fn conv(&self) -> &T; }
impl Conv<str> for String { fn conv(&self) -> &str { self.as_str() } }
fn f<S: Conv<str>>(s: S) -> usize { s.conv().len() }
trait Conv2<T> { fn conv2(&self) -> T; }
impl Conv2<u8> for String { fn conv2(&self) -> u8 { 3 } }
fn g<S: Conv2<u8>>(s: S) -> u8 { s.conv2().pow(2) }
fn main() { println!("{} {}", f(String::from("ab")), g(String::new())); }
"#),
        "2 9\n"
    );
}

/// A struct with a `&[u8]` field, `u8`'s ASCII methods, and `matches!` on bytes.
#[test]
fn structs_with_slice_fields_and_byte_methods() {
    assert_eq!(
        run(r#"
struct P<'a> { bytes: &'a [u8], at: usize }
impl<'a> P<'a> {
    fn a(&self) -> bool { self.bytes[self.at] == 32 }
    fn b(&self) -> bool { self.bytes[self.at].is_ascii_whitespace() }
    fn c(&self) -> bool { let x = self.bytes[self.at]; x.is_ascii_whitespace() }
    fn d(&self) -> bool { matches!(self.bytes[self.at], b'a' | b'0'..=b'9') }
    fn e(&self) -> Option<&u8> { self.bytes.get(self.at) }
}
fn main() {
    let p = P { bytes: b"9 x", at: 0 };
    println!("{} {} {} {} {:?}", p.a(), p.b(), p.c(), p.d(), p.e());
}
"#),
        "false false false true Some(57)\n"
    );
}

/// `String::from_utf8_lossy`, and `starts_with` on byte slices.
#[test]
fn text_from_bytes_that_arent_utf8() {
    assert_eq!(
        run(r#"
fn main() {
 let b: &[u8] = b"hi\xffthere\xe2\x82";
 println!("{} {}", String::from_utf8_lossy(b), b[0].is_ascii_whitespace() || b[2].is_ascii());
 println!("{}", String::from_utf8_lossy(b"ok").to_string());
}
"#),
        "hi�there� false\nok\n"
    );
}

/// `Box<dyn Trait>` is `'static`: a closure that borrows a local can't
/// become one, as in Rust (E0597), while a value that owns what it holds
/// can (`&str` into `Box<dyn Error>` copies the text).
#[test]
fn a_boxed_dyn_value_cant_hold_a_borrow() {
    let refused = errors(
        "fn f() -> Box<dyn Fn() -> i32> { let x = 1; let r = &x; Box::new(move || *r) }\nfn main() { println!(\"{}\", f()()); }\n",
    );
    assert!(refused.iter().any(|e| e.contains("`x`")), "{refused:?}");
    assert_eq!(
        run(
            "fn f(n: i32) -> Result<i32, Box<dyn std::error::Error>> { let s = format!(\"bad {n}\"); let r: &str = &s; Err(r.into()) }\nfn main() { println!(\"{}\", f(3).unwrap_err()); }\n"
        ),
        "bad 3\n"
    );
}

/// Type arguments on a type's path (`Vec::<u32>::with_capacity(4)`,
/// `W::<u8>::make()`) are the impl's, as in Rust.
#[test]
fn type_arguments_on_a_types_path() {
    assert_eq!(
        run("struct W<T> { v: T }\n\
             impl<T: Default> W<T> { fn make() -> W<T> { W { v: T::default() } } }\n\
             fn main() {\n\
                 let v = Vec::<u32>::with_capacity(4);\n\
                 let w = W::<u8>::make();\n\
                 let m = std::collections::HashMap::<String, i32>::new();\n\
                 println!(\"{:?} {} {} {}\", v, v.capacity() >= 4, w.v, m.len());\n\
             }\n"),
        "[] true 0 0\n"
    );
    let e = errors("fn main() { let _w: Vec<u16> = Vec::<u8>::new(); }\n");
    assert!(e.iter().any(|m| m.contains("mismatched types")), "{e:?}");
}

/// A `for` loop over a `Vec` (by value, `&` or `&mut`) takes any pattern,
/// not only a name.
#[test]
fn for_loops_over_vecs_take_patterns() {
    let src = r#"
struct P { x: i32, y: i32 }
fn main() {
    let pairs = vec![(String::from("a"), 1), (String::from("b"), 2)];
    for (name, n) in &pairs {
        println!("{} {}", name, n);
    }
    let mut counts = vec![(1, 10), (2, 20)];
    for (k, v) in &mut counts {
        *v += *k;
    }
    for &(k, _) in &counts {
        print!("{} ", k);
    }
    for (_, v) in counts {
        print!("{} ", v);
    }
    let points = vec![P { x: 1, y: 2 }, P { x: 3, y: 4 }];
    for P { x, y } in points {
        print!("({},{})", x, y);
    }
    println!();
}
"#;
    assert_eq!(run(src), "a 1\nb 2\n1 2 11 22 (1,2)(3,4)\n");
}

/// `-> Self` in a generic impl is the type with its parameters
/// (`Wrap<T>`), not `Wrap` alone, which left the function uncompiled.
#[test]
fn self_in_a_generic_impl_has_its_parameters() {
    let out = run(r#"
#[derive(Debug)]
struct Wrap<T> {
    value: T,
}

impl<T: Clone> Wrap<T> {
    fn new(value: T) -> Self {
        Wrap { value }
    }

    fn twice(&self) -> (Self, Option<Self>) {
        (Self { value: self.value.clone() }, Some(Wrap::new(self.value.clone())))
    }
}

fn main() {
    let w = Wrap::new(String::from("hi"));
    println!("{:?}", w.twice());
    println!("{}", Wrap::new(3u8).value);
}
"#);
    assert_eq!(
        out,
        "(Wrap { value: \"hi\" }, Some(Wrap { value: \"hi\" }))\n3\n"
    );
}

/// `-> Self` in `impl<'a> View<'a>` has the lifetime `'a`: a result may
/// borrow an `&'a str`, not an `&'b str`.
#[test]
fn self_has_its_impls_lifetimes() {
    let ok = r#"
struct View<'a> {
    text: &'a str,
}

impl<'a> View<'a> {
    fn new(text: &'a str) -> Self {
        View { text }
    }
}

fn main() {
    let s = String::from("hi");
    println!("{}", View::new(&s).text);
}
"#;
    assert_eq!(run(ok), "hi\n");
    let bad = ok.replace("fn new(text: &'a str)", "fn new<'b>(text: &'b str)");
    let errors = errors(&bad);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("the result borrows `text`")),
        "{errors:#?}"
    );
}

/// `Index` and `IndexMut` on a program's own type: `grid[(x, y)]` read,
/// assigned, `+=`, borrowed mutably and through a method, an `Index<usize>`
/// giving a row (`[T]`) beside it, and `grid[y][x]` through that row.
#[test]
fn index_and_index_mut_on_your_own_types() {
    let out = run(r#"
use std::ops::{Index, IndexMut};

struct Grid<T> {
    w: usize,
    cells: Vec<T>,
}

impl<T: Clone + Default> Grid<T> {
    fn new(w: usize, h: usize) -> Self {
        Grid { w, cells: vec![T::default(); w * h] }
    }
}

impl<T> Index<(usize, usize)> for Grid<T> {
    type Output = T;
    fn index(&self, (x, y): (usize, usize)) -> &T {
        &self.cells[y * self.w + x]
    }
}

impl<T> IndexMut<(usize, usize)> for Grid<T> {
    fn index_mut(&mut self, (x, y): (usize, usize)) -> &mut T {
        &mut self.cells[y * self.w + x]
    }
}

impl<T> Index<usize> for Grid<T> {
    type Output = [T];
    fn index(&self, y: usize) -> &[T] {
        &self.cells[y * self.w..(y + 1) * self.w]
    }
}

fn bump(g: &mut Grid<u32>, at: (usize, usize)) {
    g[at] += 10;
}

fn main() {
    let mut g: Grid<u32> = Grid::new(3, 2);
    g[(1, 1)] = 7;
    g[(0, 0)] += 1;
    bump(&mut g, (2, 0));
    let r = &mut g[(2, 1)];
    *r = 4;
    println!("{:?} {} {:?} {}", g.cells, g[(1, 1)], &g[1], g[0][2]);
    let mut names: Grid<String> = Grid::new(2, 1);
    names[(1, 0)].push_str("bo");
    names[(0, 0)] = String::from("ann");
    println!("{:?} {}", names.cells, names[(1, 0)].len());
}
"#);
    assert_eq!(
        out,
        "[1, 0, 10, 0, 7, 4] 7 [0, 7, 4] 10\n[\"ann\", \"bo\"] 2\n"
    );
}

/// Patterns as a function's parameters: a tuple, a struct, a reference, an
/// array, in generic functions and methods.
#[test]
fn parameters_can_be_patterns() {
    let out = run(r#"
struct P {
    x: i32,
    y: i32,
}

fn swap((a, b): (i32, i32)) -> (i32, i32) {
    (b, a)
}

fn norm1(P { x, y }: P) -> i32 {
    x.abs() + y.abs()
}

fn sum_pairs(&(a, b): &(i32, i32), [c, d]: [i32; 2]) -> i32 {
    a + b + c + d
}

fn first<T: Clone, U>((t, _): &(T, U)) -> T {
    t.clone()
}

impl P {
    fn moved(&self, (dx, dy): (i32, i32)) -> P {
        P { x: self.x + dx, y: self.y + dy }
    }
}

fn main() {
    println!("{:?}", swap((1, 2)));
    println!("{}", norm1(P { x: -3, y: 4 }));
    println!("{}", sum_pairs(&(1, 2), [3, 4]));
    println!("{}", first(&(String::from("s"), 5)));
    let p = P { x: 1, y: 1 }.moved((2, -3));
    println!("{} {}", p.x, p.y);
}
"#);
    assert_eq!(out, "(2, 1)\n7\n10\ns\n3 -2\n");
}

/// Assigning through `Index` without `IndexMut` is E0594, as in Rust.
#[test]
fn assigning_through_index_needs_index_mut() {
    let errors = errors(
        r#"
use std::ops::Index;

struct Row {
    cells: Vec<u8>,
}

impl Index<usize> for Row {
    type Output = u8;
    fn index(&self, i: usize) -> &u8 {
        &self.cells[i]
    }
}

fn main() {
    let mut r = Row { cells: vec![1, 2] };
    println!("{}", r[1]);
    r[0] = 5;
}
"#,
    );
    assert!(
        errors
            .iter()
            .any(|e| e == "cannot assign to data in an index of `Row`"),
        "{errors:#?}"
    );
}

/// Struct update syntax (`..base`): the other fields moved out of `base`
/// (what's left of it usable, and dropped as in Rust; a temporary's unused
/// fields dropped at once), from `Default::default()` too; and labeled
/// blocks (`'a: { break 'a v }`), nested in loops, where an unlabeled
/// `break` is the loop's and leaving drops what the block holds.
#[test]
fn struct_update_and_labeled_blocks() {
    let out = run(r#"
#[derive(Debug)]
struct Noisy(&'static str);
impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

#[derive(Debug)]
struct Pair {
    a: Noisy,
    b: Noisy,
    n: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct P3 {
    x: i32,
    y: i32,
    z: i32,
}

fn make(tag: &'static str) -> Pair {
    println!("make {tag}");
    Pair { a: Noisy("base a"), b: Noisy("base b"), n: 1 }
}

fn main() {
    let p = P3 { x: 5, ..Default::default() };
    let q = P3 { z: 9, ..p };
    println!("{:?} {:?}", p, q);
    {
        let base = make("one");
        let mixed = Pair { a: Noisy("new a"), ..base };
        println!("mixed {:?} {:?} {}", mixed.a, mixed.b, mixed.n);
        // `base.a` is still there; `base.b` moved.
        println!("base.a {:?}", base.a);
    }
    println!("--");
    {
        let fresh = Pair { b: Noisy("new b"), ..make("two") };
        println!("fresh {:?} {:?}", fresh.a, fresh.b);
    }
    println!("--");
    let v = vec![3, 8, 1, 9];
    let first_big = 'search: {
        for (i, &x) in v.iter().enumerate() {
            if x > 5 {
                break 'search Some(i);
            }
        }
        None
    };
    let mut count = 0;
    'outer: for i in 0..5 {
        let skipped = 'blk: {
            if i == 1 {
                break 'blk true;
            }
            if i == 3 {
                break 'outer;
            }
            for j in 0..10 {
                if j == 2 {
                    break;
                }
                count += 1;
            }
            false
        };
        if !skipped {
            count += 100;
        }
    }
    let label_drop = 'd: {
        let _guard = Noisy("guard");
        if count > 0 {
            break 'd count;
        }
        0
    };
    println!("{first_big:?} {count} {label_drop}");
}
"#);
    assert_eq!(
        out,
        "P3 { x: 5, y: 0, z: 0 } P3 { x: 5, y: 0, z: 9 }\nmake one\nmixed Noisy(\"new a\") Noisy(\"base b\") 1\nbase.a Noisy(\"base a\")\ndrop new a\ndrop base b\ndrop base a\n--\nmake two\ndrop base b\nfresh Noisy(\"base a\") Noisy(\"new b\")\ndrop base a\ndrop new b\n--\ndrop guard\nSome(1) 204 204\n"
    );
}

/// A field `..base` moved out can't be used again (E0382).
#[test]
fn struct_update_moves_the_fields() {
    let errors = errors(
        r#"
struct S {
    a: String,
    b: String,
}

fn main() {
    let s = S { a: String::from("a"), b: String::from("b") };
    let t = S { a: String::from("x"), ..s };
    println!("{} {} {}", t.a, s.a, s.b);
}
"#,
    );
    assert!(
        errors.iter().any(|e| e.contains("moved value `s.b`")),
        "{errors:#?}"
    );
}

/// `to_string` on a generic `T: Display` (Rust's blanket `ToString`).
#[test]
fn to_string_on_a_generic_display() {
    let out = run(r#"
use std::fmt::Display;

fn summarize<T, I>(items: I) -> String
where
    I: IntoIterator<Item = T>,
    T: Display,
{
    items.into_iter().map(|t| t.to_string()).collect::<Vec<_>>().join("+")
}

fn label<T: Display>(t: T) -> String {
    t.to_string() + "!"
}

fn main() {
    println!("{} {} {}", summarize(vec![1.5, 2.0]), summarize(vec!["a", "b"]), label('c'));
}
"#);
    assert_eq!(out, "1.5+2 a+b c!\n");
}

/// `Box`'s `as_ref` and `as_mut`, on the box (not what's in it), for a
/// `Box<dyn Trait>` and a `Box<u32>`.
#[test]
fn box_as_ref_and_as_mut() {
    let out = run(r#"
trait S { fn a(&self) -> u8; }
struct R(u8);
impl S for R { fn a(&self) -> u8 { self.0 } }
fn main() {
    let b: Box<dyn S> = Box::new(R(7));
    let r: &dyn S = b.as_ref();
    println!("{}", r.a());
    let mut x: Box<u32> = Box::new(3);
    *x.as_mut() += 1;
    let y: &u32 = x.as_ref();
    println!("{y}");
    let v: Vec<Box<dyn S>> = vec![b, Box::new(R(2))];
    let firsts: Vec<u8> = v.iter().map(|b| b.as_ref()).map(|s| s.a()).collect();
    println!("{firsts:?}");
}
"#);
    assert_eq!(out, "7\n4\n[7, 2]\n");
}

/// Found by a probe program: `collect()` as an argument (its
/// `FromIterator` deciding the `parse` in the closure before it), operators
/// on references (`impl Add<&V> for &V`), generic functions returning a
/// closure (`compose`, `wrap<T>`), and `char` ranges.
#[test]
fn inference_operators_closures_and_char_ranges() {
    let out = run(r#"
use std::ops::{Add, Neg};

#[derive(Debug, Clone, Copy, PartialEq)]
struct V {
    x: f64,
    y: f64,
}

impl<'a> Add<&'a V> for &'a V {
    type Output = V;
    fn add(self, o: &V) -> V {
        V { x: self.x + o.x, y: self.y + o.y }
    }
}

impl Neg for V {
    type Output = V;
    fn neg(self) -> V {
        V { x: -self.x, y: -self.y }
    }
}

fn take(v: Vec<i64>) -> i64 {
    v.iter().sum()
}

fn adder(n: i32) -> impl Fn(i32) -> i32 {
    move |x| x + n
}

fn compose<A, B, C>(f: impl Fn(A) -> B, g: impl Fn(B) -> C) -> impl Fn(A) -> C {
    move |x| g(f(x))
}

fn wrap<T: Copy>(v: T) -> impl Fn() -> T {
    move || v
}

fn main() {
    let mut rows: Vec<Vec<i64>> = Vec::new();
    for line in ["1 2 3", "-4 5"] {
        rows.push(line.split_whitespace().map(|t| t.parse().unwrap()).collect());
    }
    println!("{rows:?} {}", take("7 8".split(' ').map(|t| t.parse().unwrap()).collect()));
    let a = V { x: 1.0, y: 2.0 };
    let b = V { x: 0.5, y: -1.0 };
    println!("{:?} {:?}", &a + &b, -a);
    let f = compose(adder(3), |x: i32| x * 10);
    println!("{} {}", f(2), wrap('w')());
    let letters: String = ('a'..='e').map(|c| c.to_ascii_uppercase()).collect();
    let back: Vec<char> = ('a'..'d').rev().collect();
    println!("{letters} {back:?} {}", ('a'..='z').count());
}
"#);
    assert_eq!(
        out,
        "[[1, 2, 3], [-4, 5]] 15\nV { x: 1.5, y: 1.0 } V { x: -1.0, y: -2.0 }\n50 w\nABCDE ['c', 'b', 'a'] 26\n"
    );
}

/// A small interpreter (a lexer of `&str` tokens, a parser returning
/// `Tok<'a>` by `cloned()`, a recursive `Box` expression, an
/// `Rc<RefCell<HashMap>>` environment) and a blanket impl's method on an
/// integer literal (`3.describe()`). `cloned()` gives the values behind
/// the references, so its result doesn't borrow `self`.
#[test]
fn an_interpreter_as_in_rust() {
    let out = run(r#"
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
enum Tok<'a> { Num(f64), Ident(&'a str), Op(char), LP, RP }

fn lex(src: &str) -> Vec<Tok<'_>> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        match c {
            ' ' => { i += 1; }
            '0'..='9' | '.' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') { i += 1; }
                out.push(Tok::Num(src[start..i].parse().unwrap()));
            }
            'a'..='z' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphanumeric() { i += 1; }
                out.push(Tok::Ident(&src[start..i]));
            }
            '(' => { out.push(Tok::LP); i += 1; }
            ')' => { out.push(Tok::RP); i += 1; }
            op => { out.push(Tok::Op(op)); i += 1; }
        }
    }
    out
}

#[derive(Debug)]
enum Expr { Num(f64), Var(String), Bin(Box<Expr>, char, Box<Expr>), Neg(Box<Expr>) }

struct Parser<'a> { toks: Vec<Tok<'a>>, pos: usize }
impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Tok<'a>> { self.toks.get(self.pos) }
    fn next(&mut self) -> Option<Tok<'a>> { let t = self.toks.get(self.pos).cloned(); self.pos += 1; t }
    fn expr(&mut self) -> Expr {
        let mut lhs = self.term();
        while let Some(Tok::Op(op @ ('+' | '-'))) = self.peek().cloned() { self.next(); lhs = Expr::Bin(Box::new(lhs), op, Box::new(self.term())); }
        lhs
    }
    fn term(&mut self) -> Expr {
        let mut lhs = self.atom();
        while let Some(&Tok::Op(op)) = self.peek() { if op != '*' && op != '/' { break; } self.next(); lhs = Expr::Bin(Box::new(lhs), op, Box::new(self.atom())); }
        lhs
    }
    fn atom(&mut self) -> Expr {
        match self.next() {
            Some(Tok::Num(n)) => Expr::Num(n),
            Some(Tok::Ident(name)) => Expr::Var(name.to_string()),
            Some(Tok::Op('-')) => Expr::Neg(Box::new(self.atom())),
            Some(Tok::LP) => { let e = self.expr(); self.next(); e }
            t => panic!("unexpected {t:?}"),
        }
    }
}

type Env = Rc<RefCell<HashMap<String, f64>>>;

fn eval(e: &Expr, env: &Env) -> Result<f64, String> {
    Ok(match e {
        Expr::Num(n) => *n,
        Expr::Var(v) => *env.borrow().get(v).ok_or_else(|| format!("unbound {v}"))?,
        Expr::Neg(inner) => -eval(inner, env)?,
        Expr::Bin(l, op, r) => {
            let (a, b) = (eval(l, env)?, eval(r, env)?);
            match op { '+' => a + b, '-' => a - b, '*' => a * b, '/' if b == 0.0 => return Err("div by zero".into()), '/' => a / b, _ => unreachable!() }
        }
    })
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Num(n) => write!(f, "{n}"),
            Expr::Var(v) => write!(f, "{v}"),
            Expr::Neg(e) => write!(f, "-{e}"),
            Expr::Bin(l, op, r) => write!(f, "({l} {op} {r})"),
        }
    }
}

trait Describe { fn describe(&self) -> String; }
impl<T: fmt::Debug> Describe for T { fn describe(&self) -> String { format!("<{:?}>", self) } }

fn main() {
    let env: Env = Rc::new(RefCell::new(HashMap::new()));
    env.borrow_mut().insert("x".into(), 4.0);
    let shared = Rc::clone(&env);
    shared.borrow_mut().entry("y".into()).or_insert(0.5);
    for src in ["1 + 2 * 3", "(1 + 2) * x", "-x / y + 10", "x / (y - 0.5)", "z * 2"] {
        let toks = lex(src);
        let mut p = Parser { toks, pos: 0 };
        let e = p.expr();
        match eval(&e, &env) {
            Ok(v) => println!("{e} = {v}"),
            Err(msg) => println!("{e} -> error: {msg}"),
        }
    }
    println!("{} {} {}", Rc::strong_count(&env), 3.describe(), "hi".describe());
    let nested = Some(Ok::<(i32, &str), String>((7, "seven")));
    if let Some(Ok((n @ 1..=9, name))) = nested { println!("{n} {name}"); }
}
"#);
    assert_eq!(
        out,
        "(1 + (2 * 3)) = 7\n((1 + 2) * x) = 12\n((-x / y) + 10) = 2\n(x / (y - 0.5)) -> error: div by zero\n(z * 2) -> error: unbound z\n2 <3> <\"hi\">\n7 seven\n"
    );
}

/// A collection with its own iterator of references (`impl<'a>
/// IntoIterator for &'a Bag`, whose `next` returns what `self.bag` holds,
/// not a borrow of `self`), `Deref`/`DerefMut`, `FromStr`, `AsRef<str>`,
/// `map(Vec::len)` (a method named as a field), and drop order.
#[test]
fn a_collection_with_its_own_iterator() {
    let out = run(r##"
use std::collections::HashMap;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::str::FromStr;

#[derive(Debug, Default)]
struct Bag { items: Vec<String>, label: String }

struct BagIter<'a> { bag: &'a Bag, i: usize }
impl<'a> Iterator for BagIter<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        let s = self.bag.items.get(self.i)?;
        self.i += 1;
        Some(s.as_str())
    }
}
impl<'a> IntoIterator for &'a Bag {
    type Item = &'a str;
    type IntoIter = BagIter<'a>;
    fn into_iter(self) -> BagIter<'a> { BagIter { bag: self, i: 0 } }
}
impl Bag {
    fn iter(&self) -> BagIter<'_> { self.into_iter() }
    fn add<S: AsRef<str>>(&mut self, s: S) -> &mut Self { self.items.push(s.as_ref().to_uppercase()); self }
}

struct Sorted(Vec<i32>);
impl Deref for Sorted { type Target = Vec<i32>; fn deref(&self) -> &Vec<i32> { &self.0 } }
impl DerefMut for Sorted { fn deref_mut(&mut self) -> &mut Vec<i32> { &mut self.0 } }

#[derive(Debug, PartialEq)]
struct Rgb(u8, u8, u8);
impl FromStr for Rgb {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s.strip_prefix('#').ok_or("no #")?;
        if hex.len() != 6 { return Err(format!("bad length {}", hex.len())); }
        let p = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string());
        Ok(Rgb(p(0)?, p(2)?, p(4)?))
    }
}
impl fmt::Display for Rgb { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "#{:02x}{:02x}{:02x}", self.0, self.1, self.2) } }

struct Guard(&'static str);
impl Drop for Guard { fn drop(&mut self) { println!("drop {}", self.0); } }

fn main() {
    let mut bag = Bag { label: "fruit".into(), ..Default::default() };
    bag.add("apple").add(String::from("pear")).add(&String::from("fig"));
    let joined: Vec<&str> = bag.iter().collect();
    let mut total = 0;
    for item in &bag { total += item.len(); }
    println!("{} {:?} {total} {:?}", bag.label, joined, bag.iter().max_by_key(|s| s.len()));
    let mut s = Sorted(vec![3, 1, 2]);
    s.sort();
    s.push(0);
    println!("{:?} {} {:?}", *s, s.len(), s.iter().rev().take(2).collect::<Vec<_>>());
    for input in ["#ff8000", "ff8000", "#12345", "#zz0000"] {
        match input.parse::<Rgb>() { Ok(c) => println!("{c} {:?}", c), Err(e) => println!("err: {e}") }
    }
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, w) in "a b a c b a".split(' ').enumerate() { index.entry(w.to_string()).or_default().push(i); }
    let key = String::from("a");
    println!("{:?} {:?} {}", index.get("a"), index.get(&key).map(Vec::len), index.contains_key("z"));
    {
        let _a = Guard("a");
        let b = Guard("b");
        let v = vec![Guard("v1"), Guard("v2")];
        drop(b);
        let _moved = v;
        println!("end of block");
    }
    println!("after");
}
"##);
    assert_eq!(
        out,
        "fruit [\"APPLE\", \"PEAR\", \"FIG\"] 12 Some(\"APPLE\")\n[1, 2, 3, 0] 4 [0, 3]\n#ff8000 Rgb(255, 128, 0)\nerr: no #\nerr: bad length 5\nerr: invalid digit found in string\nSome([0, 2, 5]) Some(3) false\ndrop b\nend of block\ndrop v1\ndrop v2\ndrop a\nafter\n"
    );
}

/// A method named as a field (`S::n`, `Vec::len`) is what a path names.
#[test]
fn a_path_names_the_method_not_the_field() {
    let out = run(r#"
struct S {
    n: u8,
}

impl S {
    fn n(&self) -> u8 {
        self.n * 2
    }
}

fn main() {
    let v = vec![S { n: 1 }, S { n: 4 }];
    let d: Vec<u8> = v.iter().map(S::n).collect();
    let lens: Vec<usize> = vec![vec![1], vec![2, 3]].iter().map(Vec::len).collect();
    println!("{d:?} {lens:?} {}", v[0].n);
}
"#);
    assert_eq!(out, "[2, 8] [1, 2] 1\n");
}

/// Generic data structures as in Rust: a binary search tree of
/// `Option<Box<Node<T>>>` (inserted through `&mut` links, iterated in order
/// by a stack of `as_deref()`s), an LRU cache, a generic matrix multiplied
/// by reference, and a recursive list.
#[test]
fn generic_data_structures() {
    let out = run(r#"
use std::collections::{HashMap, VecDeque};
use std::fmt::Debug;
use std::ops::{Add, Mul};

#[derive(Debug)]
struct Node<T> { val: T, left: Option<Box<Node<T>>>, right: Option<Box<Node<T>>> }

#[derive(Debug, Default)]
struct Tree<T> { root: Option<Box<Node<T>>>, len: usize }

impl<T: Ord + Debug> Tree<T> {
    fn insert(&mut self, val: T) -> bool {
        let mut cur = &mut self.root;
        while let Some(node) = cur {
            if val == node.val { return false; }
            cur = if val < node.val { &mut node.left } else { &mut node.right };
        }
        *cur = Some(Box::new(Node { val, left: None, right: None }));
        self.len += 1;
        true
    }
    fn depth(node: &Option<Box<Node<T>>>) -> usize {
        match node { None => 0, Some(n) => 1 + Self::depth(&n.left).max(Self::depth(&n.right)) }
    }
    fn iter(&self) -> TreeIter<'_, T> {
        let mut it = TreeIter { stack: Vec::new() };
        it.push_left(self.root.as_deref());
        it
    }
}

struct TreeIter<'a, T> { stack: Vec<&'a Node<T>> }
impl<'a, T> TreeIter<'a, T> {
    fn push_left(&mut self, mut node: Option<&'a Node<T>>) {
        while let Some(n) = node { self.stack.push(n); node = n.left.as_deref(); }
    }
}
impl<'a, T> Iterator for TreeIter<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<&'a T> {
        let n = self.stack.pop()?;
        self.push_left(n.right.as_deref());
        Some(&n.val)
    }
}

struct Lru<K, V> { cap: usize, map: HashMap<K, V>, order: VecDeque<K> }
impl<K: std::hash::Hash + Eq + Clone, V> Lru<K, V> {
    fn new(cap: usize) -> Self { Lru { cap, map: HashMap::new(), order: VecDeque::new() } }
    fn get(&mut self, k: &K) -> Option<&V> {
        if self.map.contains_key(k) {
            self.order.retain(|x| x != k);
            self.order.push_back(k.clone());
        }
        self.map.get(k)
    }
    fn put(&mut self, k: K, v: V) {
        if self.map.len() >= self.cap && !self.map.contains_key(&k) {
            if let Some(old) = self.order.pop_front() { self.map.remove(&old); }
        }
        self.order.retain(|x| x != &k);
        self.order.push_back(k.clone());
        self.map.insert(k, v);
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Mat<T> { n: usize, d: Vec<T> }
impl<T: Copy + Default + Add<Output = T> + Mul<Output = T>> Mul for &Mat<T> {
    type Output = Mat<T>;
    fn mul(self, o: &Mat<T>) -> Mat<T> {
        let n = self.n;
        let mut d = vec![T::default(); n * n];
        for i in 0..n { for j in 0..n { for k in 0..n { d[i * n + j] = d[i * n + j] + self.d[i * n + k] * o.d[k * n + j]; } } }
        Mat { n, d }
    }
}

enum List { Cons(i32, Box<List>), Nil }
fn sum_list(l: &List) -> i32 { match l { List::Cons(v, rest) => v + sum_list(rest), List::Nil => 0 } }

fn main() {
    let mut t: Tree<i32> = Tree::default();
    for v in [5, 3, 8, 1, 4, 7, 9, 3] { t.insert(v); }
    println!("{} {} {:?}", t.len, Tree::depth(&t.root), t.iter().collect::<Vec<_>>());
    let mut words: Tree<String> = Tree { root: None, len: 0 };
    for w in "the quick brown fox".split(' ') { words.insert(w.to_string()); }
    println!("{:?}", words.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    let mut lru = Lru::new(2);
    lru.put("a", 1); lru.put("b", 2);
    println!("{:?}", lru.get(&"a"));
    lru.put("c", 3);
    let a = lru.get(&"a").copied();
    let b = lru.get(&"b").copied();
    let c = lru.get(&"c").copied();
    println!("{:?} {:?} {:?}", a, b, c);
    let m = Mat { n: 2, d: vec![1, 2, 3, 4] };
    let sq = &m * &m;
    let f = Mat { n: 2, d: vec![0.5, 1.0, 1.5, 2.0] };
    println!("{:?} {:?}", sq.d, (&f * &f).d);
    let list = List::Cons(1, Box::new(List::Cons(2, Box::new(List::Cons(3, Box::new(List::Nil))))));
    println!("{}", sum_list(&list));
}
"#);
    assert_eq!(
        out,
        "7 3 [1, 3, 4, 5, 7, 8, 9]\n[\"brown\", \"fox\", \"quick\", \"the\"]\nSome(1)\nSome(1) None Some(3)\n[7, 10, 15, 22] [1.75, 2.5, 3.75, 5.5]\n6\n"
    );
}

/// A calculator: a lexer over `char_indices().peekable()` (`while let
/// Some(&(i, c)) = chars.peek()`, a pattern against `peek()`'s
/// `Option<&I::Item>`), a recursive-descent parser, `%` on `f64`, its own
/// error type through `Box<dyn Error>`, and `x.max(y)` on numbers.
#[test]
fn calculator() {
    let out = run(r#"use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::iter::Peekable;
use std::str::CharIndices;

#[derive(Debug, Clone, PartialEq)]
enum Tok { Num(f64), Ident(String), Op(char), LParen, RParen, Comma, Eq }

#[derive(Debug)]
enum CalcError { Unexpected { at: usize, found: char }, Eof, Unknown(String), Arity { name: String, want: usize, got: usize }, DivZero }

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CalcError::Unexpected { at, found } => write!(f, "unexpected {found:?} at {at}"),
            CalcError::Eof => f.write_str("unexpected end"),
            CalcError::Unknown(n) => write!(f, "unknown name `{}`", n),
            CalcError::Arity { name, want, got } => write!(f, "{name} takes {want} argument{}, got {got}", if *want == 1 { "" } else { "s" }),
            CalcError::DivZero => write!(f, "division by zero"),
        }
    }
}
impl Error for CalcError {}

struct Lexer<'a> { src: &'a str, chars: Peekable<CharIndices<'a>> }

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self { Lexer { src, chars: src.char_indices().peekable() } }
    fn tokens(mut self) -> Result<Vec<Tok>, CalcError> {
        let mut out = Vec::new();
        while let Some(&(i, c)) = self.chars.peek() {
            match c {
                ' ' | '\t' => { self.chars.next(); }
                '0'..='9' | '.' => {
                    let start = i;
                    let mut end = i;
                    while let Some(&(j, d)) = self.chars.peek() {
                        if d.is_ascii_digit() || d == '.' { end = j + d.len_utf8(); self.chars.next(); } else { break; }
                    }
                    out.push(Tok::Num(self.src[start..end].parse().map_err(|_| CalcError::Unexpected { at: start, found: c })?));
                }
                c if c.is_alphabetic() || c == '_' => {
                    let mut name = String::new();
                    while let Some(&(_, d)) = self.chars.peek() {
                        if d.is_alphanumeric() || d == '_' { name.push(d); self.chars.next(); } else { break; }
                    }
                    out.push(Tok::Ident(name));
                }
                '+' | '-' | '*' | '/' | '^' | '%' => { out.push(Tok::Op(c)); self.chars.next(); }
                '(' => { out.push(Tok::LParen); self.chars.next(); }
                ')' => { out.push(Tok::RParen); self.chars.next(); }
                ',' => { out.push(Tok::Comma); self.chars.next(); }
                '=' => { out.push(Tok::Eq); self.chars.next(); }
                other => return Err(CalcError::Unexpected { at: i, found: other }),
            }
        }
        Ok(out)
    }
}

struct Parser<'v> { toks: Vec<Tok>, pos: usize, vars: &'v HashMap<String, f64> }

impl<'v> Parser<'v> {
    fn peek(&self) -> Option<&Tok> { self.toks.get(self.pos) }
    fn next(&mut self) -> Option<Tok> { let t = self.toks.get(self.pos).cloned(); self.pos += 1; t }
    fn expr(&mut self) -> Result<f64, CalcError> {
        let mut v = self.term()?;
        while let Some(Tok::Op(op @ ('+' | '-'))) = self.peek().cloned() {
            self.pos += 1;
            let r = self.term()?;
            if op == '+' { v += r } else { v -= r }
        }
        Ok(v)
    }
    fn term(&mut self) -> Result<f64, CalcError> {
        let mut v = self.power()?;
        loop {
            match self.peek() {
                Some(Tok::Op('*')) => { self.pos += 1; v *= self.power()?; }
                Some(Tok::Op(c)) if matches!(c, '/' | '%') => {
                    let c = *c;
                    self.pos += 1;
                    let r = self.power()?;
                    if r == 0.0 { return Err(CalcError::DivZero); }
                    v = if c == '/' { v / r } else { v % r };
                }
                _ => return Ok(v),
            }
        }
    }
    fn power(&mut self) -> Result<f64, CalcError> {
        let base = self.unary()?;
        if let Some(Tok::Op('^')) = self.peek() { self.pos += 1; let e = self.power()?; return Ok(base.powf(e)); }
        Ok(base)
    }
    fn unary(&mut self) -> Result<f64, CalcError> {
        if self.peek() == Some(&Tok::Op('-')) { self.pos += 1; return Ok(-self.unary()?); }
        self.atom()
    }
    fn atom(&mut self) -> Result<f64, CalcError> {
        match self.next().ok_or(CalcError::Eof)? {
            Tok::Num(n) => Ok(n),
            Tok::LParen => { let v = self.expr()?; match self.next() { Some(Tok::RParen) => Ok(v), Some(_) => Err(CalcError::Unexpected { at: self.pos, found: ')' }), None => Err(CalcError::Eof) } }
            Tok::Ident(name) if self.peek() == Some(&Tok::LParen) => {
                self.pos += 1;
                let mut args = Vec::new();
                if self.peek() != Some(&Tok::RParen) {
                    loop { args.push(self.expr()?); if self.peek() == Some(&Tok::Comma) { self.pos += 1; } else { break; } }
                }
                if self.next() != Some(Tok::RParen) { return Err(CalcError::Eof); }
                call(&name, &args)
            }
            Tok::Ident(name) => self.vars.get(&name).copied().ok_or(CalcError::Unknown(name)),
            t => Err(CalcError::Unexpected { at: self.pos - 1, found: match t { Tok::Op(c) => c, Tok::Comma => ',', Tok::Eq => '=', _ => '?' } }),
        }
    }
}

fn call(name: &str, args: &[f64]) -> Result<f64, CalcError> {
    let want = match name { "sqrt" | "abs" => 1, "max" | "min" | "hypot" => 2, _ => return Err(CalcError::Unknown(name.to_string())) };
    if args.len() != want { return Err(CalcError::Arity { name: name.into(), want, got: args.len() }); }
    Ok(match name { "sqrt" => args[0].sqrt(), "abs" => args[0].abs(), "max" => args[0].max(args[1]), "min" => args[0].min(args[1]), _ => args[0].hypot(args[1]) })
}

fn run_line(line: &str, vars: &mut HashMap<String, f64>) -> Result<Option<f64>, Box<dyn Error>> {
    let toks = Lexer::new(line).tokens()?;
    if let [Tok::Ident(name), Tok::Eq, rest @ ..] = toks.as_slice() {
        let mut p = Parser { toks: rest.to_vec(), pos: 0, vars };
        let v = p.expr()?;
        vars.insert(name.clone(), v);
        return Ok(None);
    }
    let mut p = Parser { toks, pos: 0, vars };
    let v = p.expr()?;
    if p.pos < p.toks.len() { return Err(format!("trailing input after {}", p.pos).into()); }
    Ok(Some(v))
}

pub fn main() {
    let mut vars = HashMap::new();
    vars.insert("pi".to_string(), std::f64::consts::PI);
    let lines = ["1 + 2 * 3", "x = 2 ^ 3 ^ 2", "x / 8", "-(3 - 10) % 4", "hypot(3, 4) + sqrt(16)", "max(1, 2, 3)", "y + 1", "2 * (3 + 4", "7 / (2 - 2)", "3 $ 4", "r = 2.5", "pi * r ^ 2", "1 2"];
    for line in lines.iter() {
        match run_line(line, &mut vars) {
            Ok(Some(v)) => println!("{line:<24} = {v:.4}"),
            Ok(None) => println!("{line:<24} ok"),
            Err(e) => println!("{line:<24} error: {e}"),
        }
    }
    let mut names: Vec<_> = vars.keys().cloned().collect();
    names.sort();
    println!("{}", names.join(","));
}
"#);
    assert_eq!(
        out,
        "1 + 2 * 3                = 7.0000\nx = 2 ^ 3 ^ 2            ok\nx / 8                    = 64.0000\n-(3 - 10) % 4            = 3.0000\nhypot(3, 4) + sqrt(16)   = 9.0000\nmax(1, 2, 3)             error: max takes 2 arguments, got 3\ny + 1                    error: unknown name `y`\n2 * (3 + 4               error: unexpected end\n7 / (2 - 2)              error: division by zero\n3 $ 4                    error: unexpected '$' at 2\nr = 2.5                  ok\npi * r ^ 2               = 19.6350\n1 2                      error: trailing input after 1\npi,r,x\n"
    );
}

/// `use` in a function's body (`use Expr::*;`, `use shapes::area;`, in a
/// block too): its path starts from the scopes around it, as in Rust. A
/// glob made every name after it unknown (`String`, so `"x".into()` was
/// E0282), and an imported function or variant wasn't compiled.
#[test]
fn use_in_a_body() {
    let src = r#"mod shapes { pub fn area(w: u32, h: u32) -> u32 { w * h } }
#[derive(Debug)]
enum Expr { Num(i64), Neg(i64) }
fn eval(e: &Expr) -> i64 { use Expr::*; match e { Num(n) => *n, Neg(x) => -*x } }
pub fn main() {
    use Expr::*;
    use shapes::area;
    use std::collections::HashMap;
    let mut m: HashMap<String, i64> = HashMap::new();
    m.insert("a".into(), eval(&Neg(4)));
    let s: String = "x".into();
    println!("{:?} {} {} {:?}", m, s, area(3, 4), Num(1));
    {
        use shapes::*;
        println!("{}", area(2, 2));
    }
}
"#;
    assert_eq!(run(src), "{\"a\": -4} x 12 Num(1)\n4\n");
}

/// Functions, structs, impls and traits declared in a function's body,
/// generic ones and nested ones included: they weren't compiled (`fn main()
/// { fn helper() {} }`), and an impl's `&mut self` method there moved its
/// receiver (E0382).
#[test]
fn items_in_bodies() {
    let src = r#"fn solve(xs: &[i64]) -> i64 {
    fn square(x: i64) -> i64 { x * x }
    fn sum_by<F: Fn(i64) -> i64>(xs: &[i64], f: F) -> i64 { xs.iter().map(|&x| f(x)).sum() }
    #[derive(Debug)]
    struct Acc { total: i64 }
    impl Acc { fn add(&mut self, v: i64) { self.total += v; } }
    let mut a = Acc { total: 0 };
    a.add(sum_by(xs, square));
    a.add(sum_by(xs, |x| x));
    println!("{:?}", a);
    a.total
}
pub fn main() {
    fn helper(n: u32) -> u32 { fn deeper(m: u32) -> u32 { m + 1 } deeper(n) * 2 }
    fn square(x: u32) -> u32 { x * x + 1 }
    println!("{} {} {}", helper(3), square(4), solve(&[1, 2, 3]));
}
"#;
    assert_eq!(run(src), "Acc { total: 20 }\n8 17 20\n");
}

/// Items declared in a method's body, and an impl in a body naming a path
/// through the file's `use` (`impl fmt::Display for Tag`), which was taken
/// for another crate's.
#[test]
fn items_in_method_bodies() {
    let src = r#"use std::fmt;
struct Outer;
impl Outer {
    fn run(&self) -> String {
        struct Tag(u8);
        impl fmt::Display for Tag { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "<{}>", self.0) } }
        fn wrap(n: u8) -> Tag { Tag(n) }
        format!("{} {}", wrap(1), wrap(2))
    }
}
pub fn main() {
    trait Area { fn area(&self) -> f64; fn twice(&self) -> f64 { self.area() * 2.0 } }
    struct Sq(f64);
    impl Area for Sq { fn area(&self) -> f64 { self.0 * self.0 } }
    fn total(xs: &[&dyn Area]) -> f64 { xs.iter().map(|x| x.twice()).sum() }
    fn largest<T: PartialOrd + Copy>(xs: &[T]) -> T { let mut m = xs[0]; for &x in xs { if x > m { m = x; } } m }
    let (a, b) = (Sq(2.0), Sq(3.0));
    println!("{} {} {} {}", total(&[&a as &dyn Area, &b]), largest(&[3, 9, 4]), largest(&[1.5, 0.5]), Outer.run());
}
"#;
    assert_eq!(run(src), "26 9 1.5 <1> <2>\n");
}

/// Arrays (`[Box::new(|x| ..), ..]`, `&[&a, &b]`) and struct fields take
/// the type expected of them, so their elements are made `dyn` pointers
/// as in Rust.
#[test]
fn elements_take_the_expected_type() {
    let src = r#"trait Area { fn area(&self) -> f64; }
struct Sq(f64);
struct Circle(f64);
impl Area for Sq { fn area(&self) -> f64 { self.0 * self.0 } }
impl Area for Circle { fn area(&self) -> f64 { 3.0 * self.0 * self.0 } }
fn total(xs: &[&dyn Area]) -> f64 { xs.iter().map(|x| x.area()).sum() }
fn run(fs: &[Box<dyn Fn(u32) -> u32>]) -> u32 { fs.iter().fold(1, |a, f| f(a)) }
struct Pipeline { stages: Vec<Box<dyn Fn(u32) -> u32>>, name: String }
pub fn main() {
    let (a, b) = (Sq(2.0), Circle(1.0));
    println!("{}", total(&[&a, &b]));
    let shapes: [&dyn Area; 2] = [&b, &a];
    println!("{}", total(&shapes));
    let fs: [Box<dyn Fn(u32) -> u32>; 2] = [Box::new(|x| x + 1), Box::new(|x| x * 10)];
    println!("{} {}", fs[1](fs[0](4)), run(&[Box::new(|x| x + 2), Box::new(|x| x * 3)]));
    let p = Pipeline { stages: vec![Box::new(|x| x + 1), Box::new(move |x| x * 2)], name: "p".into() };
    println!("{} {}", p.name, p.stages.iter().fold(5, |acc, f| f(acc)));
    let nums: &[u8] = &[1, 2, 3];
    println!("{:?}", nums);
}
"#;
    assert_eq!(run(src), "7\n7\n50 9\np 12\n[1, 2, 3]\n");
}

/// Found by probes: maps and sets of `String` looked up by `&str`, indexing a
/// `BTreeMap` and a `VecDeque`, `String::drain`, `copy_within`,
/// `std::hint` and the `UnwindSafe` bounds. Prints what rustc's build does.
#[test]
fn probe_round_collections_and_hints() {
    let out = run(r#"use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{RefUnwindSafe, UnwindSafe};

fn guarded<F: FnOnce() -> i32 + UnwindSafe>(f: F) -> i32 {
    std::panic::catch_unwind(f).unwrap_or(-1)
}

fn shared<T: RefUnwindSafe + std::fmt::Debug>(t: &T) -> String {
    format!("{:?}", t)
}

fn main() {
    let mut words: BTreeMap<String, usize> = BTreeMap::new();
    for w in "the cat and the hat".split(' ') {
        *words.entry(w.to_string()).or_insert(0) += 1;
    }
    println!("{:?} {} {}", words.get("the"), words.contains_key("cat"), words["hat"]);
    if let Some(n) = words.get_mut("and") {
        *n += 10;
    }
    println!("{:?} {:?}", words.remove("cat"), words);
    let mut ids: BTreeMap<u64, &str> = BTreeMap::new();
    ids.insert(7, "seven");
    println!("{}", ids[&7]);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    seen.insert("x".to_string());
    println!("{} {}", seen.contains("x"), seen.remove("y"));
    let mut d: VecDeque<i32> = (1..=4).collect();
    d.push_front(0);
    d[1] *= 10;
    println!("{} {} {:?}", d[0], d[1], d);
    let mut s = String::from("héllo wörld");
    let taken: String = s.drain(1..7).collect();
    println!("{:?} {:?}", taken, s);
    let mut v = vec![1, 2, 3, 4, 5];
    v.copy_within(1..4, 0);
    v.copy_within(..2, 3);
    println!("{:?}", v);
    let n = std::hint::black_box(41) + 1;
    std::hint::spin_loop();
    println!("{} {} {}", n, guarded(|| 5), shared(&v));
}
"#);
    assert_eq!(
        out,
        "Some(2) true 1\nSome(1) {\"and\": 11, \"hat\": 1, \"the\": 2}\nseven\ntrue false\n0 10 [0, 10, 2, 3, 4]\n\"éllo \" \"hwörld\"\n[2, 3, 4, 2, 3]\n42 5 [2, 3, 4, 2, 3]\n"
    );
}

/// Probe round 2: a trait's methods for slices, arrays and numbers (`impl
/// Stats for [i64]`, called on a `Vec`, a slice or an untyped literal),
/// `range` on a `BTreeMap` and a `BTreeSet`, and `bytes().len()`. Prints
/// what rustc's build does.
#[test]
fn probe_round_slice_traits_and_ranges() {
    let out = run(r#"use std::collections::{BTreeMap, BTreeSet};

trait Stats {
    fn mean(&self) -> f64;
}
impl Stats for [i64] {
    fn mean(&self) -> f64 {
        self.iter().sum::<i64>() as f64 / self.len() as f64
    }
}
trait Top<T> {
    fn top(&self, n: usize) -> Vec<T>;
}
impl<T: Ord + Copy> Top<T> for [T] {
    fn top(&self, n: usize) -> Vec<T> {
        let mut v = self.to_vec();
        v.sort_by(|a, b| b.cmp(a));
        v.truncate(n);
        v
    }
}
trait Bump {
    fn bump(&mut self);
}
impl Bump for [u32] {
    fn bump(&mut self) {
        for x in self.iter_mut() {
            *x += 1;
        }
    }
}
trait Describe {
    fn describe(&self) -> String;
}
impl Describe for [char; 2] {
    fn describe(&self) -> String {
        format!("{}..{}", self[0], self[1])
    }
}
impl Describe for i64 {
    fn describe(&self) -> String {
        format!("i64 {self}")
    }
}
impl Describe for f32 {
    fn describe(&self) -> String {
        format!("f32 {self}")
    }
}

fn main() {
    let v: Vec<i64> = vec![4, 8, 15, 16, 23, 42];
    println!("{:.2} {:.1} {:?}", v.mean(), v[1..3].mean(), v.top(2));
    let mut c = vec![1u32, 2, 3];
    c.bump();
    c[..2].bump();
    println!("{c:?} {} {} {}", ['a', 'z'].describe(), 21.describe(), 2.5.describe());
    let mut m = BTreeMap::new();
    for (k, v) in [(3, "c"), (1, "a"), (7, "g"), (5, "e")] {
        m.insert(k, v);
    }
    println!("{:?}", m.range(2..6).collect::<Vec<_>>());
    println!("{:?} {:?} {:?}", m.range(..=5).map(|(k, _)| k).collect::<Vec<_>>(), m.range(4..).next(), m.range(..7).next_back());
    println!("{} {:?}", m.range(..).count(), m.range(8..).next());
    let set: BTreeSet<i32> = [5, 1, 9, 3, 7].into_iter().collect();
    println!("{:?} {:?}", set.range(3..8).collect::<Vec<_>>(), set.range(..=3).rev().collect::<Vec<_>>());
    println!("{} {}", "ß→x".bytes().len(), "hello".bytes().skip(1).len());
}
"#);
    assert_eq!(
        out,
        "18.00 11.5 [42, 23]\n[3, 4, 4] a..z i64 21 f32 2.5\n[(3, \"c\"), (5, \"e\")]\n[1, 3, 5] Some((5, \"e\")) Some((5, \"e\"))\n4 None\n[3, 5, 7] [3, 1]\n6 4\n"
    );
}

/// An array calling a slice's trait method (`arr.bump()` with `impl Bump
/// for [u32]`) isn't unsized yet: an error, not a call on the wrong value.
/// Probe round 3: an array calls a trait's method for a slice (`impl
/// Total for [i32]`), passed as a slice, as Rust's method lookup unsizes it,
/// through references, in fields, with a generic impl, and after an impl
/// for the array itself.
#[test]
fn an_array_takes_a_slice_impl() {
    let out = run(r#"trait Total { fn total(&self) -> i32; }
impl Total for [i32] { fn total(&self) -> i32 { self.iter().sum() } }
trait Bump { fn bump(&mut self); }
impl Bump for [u32] { fn bump(&mut self) { for x in self.iter_mut() { *x += 1; } } }
trait Top<T> { fn top(&self) -> Option<&T>; }
impl<T: Ord> Top<T> for [T] { fn top(&self) -> Option<&T> { self.iter().max() } }
trait Name { fn name(&self) -> &'static str; }
impl Name for [u8] { fn name(&self) -> &'static str { "slice" } }
impl Name for [u8; 2] { fn name(&self) -> &'static str { "array" } }
struct Grid { cells: [u32; 4] }
fn bump_all(g: &mut Grid) { g.cells.bump(); }
fn main() {
    let a = [1, 2, 3];
    let r = &a;
    println!("{} {} {}", r.total(), [4, 5].total(), (&&a).total());
    let mut b = [1u32, 2, 3];
    let m = &mut b;
    m.bump();
    b.bump();
    println!("{:?}", b);
    let mut g = Grid { cells: [0; 4] };
    bump_all(&mut g);
    g.cells.bump();
    println!("{:?}", g.cells);
    let words = ["pear", "apple", "zoo"];
    let names = [String::from("b"), String::from("a")];
    println!("{:?} {:?} {}", words.top(), [7u64, 1].top(), names.top().unwrap());
    println!("{} {}", [1u8, 2].name(), [1u8, 2, 3].name());
}
"#);
    assert_eq!(
        out,
        "6 9 6\n[3, 4, 5]\n[2, 2, 2, 2]\nSome(\"zoo\") Some(7) b\narray slice\n"
    );
    // What the slice's method returns borrows the array.
    let errors = errors(
        "trait Top<T> { fn top(&self) -> Option<&T>; }\nimpl<T: Ord> Top<T> for [T] { fn top(&self) -> Option<&T> { self.iter().max() } }\nfn main() { let mut a = [1, 2]; let t = a.top(); a[0] = 3; println!(\"{:?}\", t); }\n",
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("cannot borrow `a` as mutable")),
        "{errors:?}"
    );
}

/// Probe round 2, from a shortest-paths program: `[a, b].into_iter()` and
/// a slice pattern's `&str`s (`[a, b, _] = parts[..]`) hold what the text
/// holds, not a borrow of the array or the `Vec` (they were taken to: "cannot
/// assign to `parts` because it is borrowed" in the next loop); `a.cmp(&b)`
/// and `a.max(b)` leave an integer's type to what comes later (`Vec<u8>`,
/// `u64`); and `iter().flatten()` over `&Option`s and `&Result`s.
#[test]
fn probe_round_borrows_and_inference() {
    let out = run(r#"use std::collections::HashMap;

fn main() {
    let text = "home shop 4\nhome park 1\npark shop 2";
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut names: Vec<&str> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let [a, b, _] = parts[..] {
            for (_k, n) in [a, b].into_iter().enumerate() {
                let len = ids.len();
                ids.entry(n).or_insert_with(|| {
                    names.push(n);
                    len
                });
            }
        }
    }
    println!("{names:?} {}", ids["park"]);
    let mut hand = vec![(2, 'c'), (12, 'a'), (3, 'b')];
    hand.sort_by(|x, y| y.0.cmp(&x.0));
    let ranks: Vec<u8> = hand.iter().map(|h| h.0).collect();
    let top = 7;
    let best: u64 = top.max(1) + 3_000_000_000;
    println!("{ranks:?} {best}");
    let d: Vec<Option<u32>> = vec![Some(1), None, Some(4)];
    let total: u32 = d.iter().flatten().sum();
    let r: Vec<Result<i32, String>> = vec![Ok(2), Err("x".into()), Ok(5)];
    println!("{total} {:?}", r.iter().flatten().collect::<Vec<_>>());
}
"#);
    assert_eq!(
        out,
        "[\"home\", \"shop\", \"park\"] 2\n[12, 3, 2] 3000000007\n5 [2, 5]\n"
    );
}

/// Probe round 3: a call's result holds only the borrows its type can.
/// `buf.to_vec()` and `buf.iter().copied().collect()` of a `[&str; 2]` hold
/// the text the elements point at, never a borrow of `buf` (they were taken
/// to: "cannot borrow `buf` as mutable" when the loop changed it), and
/// `self.v.iter().map(|w| *w).collect()` for a `Vec<&'a str>` field holds
/// `'a`, not `self` (a false "the result borrows `self`").
#[test]
fn probe_round_results_hold_what_their_types_can() {
    let out = run(r#"struct Words<'a> { v: Vec<&'a str> }
impl<'a> Words<'a> {
    fn all(&self) -> Vec<&'a str> { self.v.iter().map(|w| *w).collect() }
}
fn main() {
    let mut rows: Vec<Vec<&str>> = Vec::new();
    let mut buf = ["x"; 2];
    for i in 0..2 {
        buf[i] = "y";
        rows.push(buf.to_vec());
        rows.push(buf.iter().copied().collect());
    }
    let kept: Vec<&str>;
    {
        let local = ["p", "q"];
        kept = local.to_vec();
    }
    let text = String::from("a b c");
    let w;
    {
        let words = Words { v: text.split(' ').collect() };
        w = words.all();
    }
    println!("{:?} {:?} {:?}", rows, kept, w);
    let mut it = text.split_whitespace();
    let head: Vec<&str> = it.by_ref().take(2).collect();
    let rest: Vec<&str> = it.collect();
    let nums = vec![1, 2, 3, 4];
    let mut ni = nums.iter();
    let first: Vec<&i32> = ni.by_ref().take(1).collect();
    let others: Vec<&i32> = ni.collect();
    println!("{:?} {:?} {:?} {:?}", head, rest, first, others);
}
"#);
    assert_eq!(
        out,
        "[[\"y\", \"x\"], [\"y\", \"x\"], [\"y\", \"y\"], [\"y\", \"y\"]] [\"p\", \"q\"] [\"a\", \"b\", \"c\"]\n[\"a\", \"b\"] [\"c\"] [1] [2, 3, 4]\n"
    );
    // Results that do point into what they're made from still borrow it.
    for (src, want) in [
        (
            "fn main() { let mut v = vec![\"a\"]; let it = v.iter(); v.push(\"b\"); println!(\"{}\", it.count()); }",
            "cannot borrow `v` as mutable",
        ),
        (
            "fn main() { let mut s = String::from(\"x\"); let b = s.as_bytes(); s.push('y'); println!(\"{:?}\", b); }",
            "cannot borrow `s` as mutable",
        ),
        (
            "fn main() { let mut v = vec![1]; let m = v.iter().max(); v.push(2); println!(\"{:?}\", m); }",
            "cannot borrow `v` as mutable",
        ),
        (
            "use std::path::Path;\nfn main() { let mut s = String::from(\"a/b\"); let p = Path::new(&s); s.push('c'); println!(\"{:?}\", p); }",
            "cannot borrow `s` as mutable",
        ),
        (
            "fn main() { let v: Vec<&str>; { let s = String::from(\"a b\"); v = s.split(' ').collect(); } println!(\"{:?}\", v); }",
            "`s` does not live long enough",
        ),
        (
            "fn main() { let mut v = vec![1, 2]; let mut it = v.iter(); let head: Vec<&i32> = it.by_ref().take(1).collect(); v.push(3); println!(\"{:?}\", head); }",
            "cannot borrow `v` as mutable",
        ),
        (
            "fn main() { let mut words = vec![String::from(\"a\")]; let f: Vec<&str> = words.iter().map(|w| w.as_str()).collect(); words.clear(); println!(\"{:?}\", f); }",
            "cannot borrow `words` as mutable",
        ),
        (
            "struct S<'a> { name: String, v: Vec<&'a str> }\nimpl<'a> S<'a> { fn f(&self) -> Vec<&'a str> { self.name.split(' ').collect() } }\nfn main() { let s = S { name: String::new(), v: vec![] }; println!(\"{:?} {:?}\", s.f(), s.v); }",
            "the result borrows `self`",
        ),
    ] {
        let errors = errors(src);
        assert!(errors.iter().any(|e| e.contains(want)), "{src}\n{errors:?}");
    }
}

/// Probe round 3: a tuple's parts are coerced to the types expected of
/// them (`(w, 1)` with `w: &&str` where a `(&str, usize)` is), in a call, a
/// `let`, and `vec![..]`.
#[test]
fn probe_round_tuple_parts_coerce() {
    let out = run(r#"fn first(p: (&str, u8)) -> u8 { p.1 }
fn main() {
    let words = ["x", "y"];
    let mut v: Vec<(&str, usize)> = Vec::new();
    for w in words.iter() {
        v.push((w, 1));
    }
    let s = String::from("s");
    let t: (&[i32], Option<&str>) = (&[1, 2], Some(&s));
    let w: &&str = &"z";
    let list: Vec<(&str, u8)> = vec![(w, 1), ("q", 2)];
    println!("{:?} {:?} {:?} {}", v, t, list, first((w, 3)));
}
"#);
    assert_eq!(
        out,
        "[(\"x\", 1), (\"y\", 1)] ([1, 2], Some(\"s\")) [(\"z\", 1), (\"q\", 2)] 3\n"
    );
}

/// Probe round 3: `get`, `get_mut` and their `unchecked` forms with a range
/// (`v.get(1..)`, `s.get_mut(..2)`, a `Range` in a variable) on arrays,
/// slices and `Vec`s, and `str::get_unchecked`.
#[test]
fn probe_round_get_with_a_range() {
    let out = run(
        r#"fn tail(s: &mut [u8]) { if let Some(t) = s.get_mut(1..) { t[0] = 9; } }
fn main() {
    let arr = [1, 2, 3, 4, 5];
    println!("{:?} {:?} {:?}", arr.get(1..3), arr.get(..), arr.get(4..=5));
    let mut b = [0u8; 4];
    tail(&mut b);
    if let Some(s) = b.get_mut(..=1) { s[1] = 7; }
    println!("{:?}", b);
    let v = vec![String::from("a"), String::from("b")];
    let first: Option<&[String]> = v.get(..1);
    println!("{:?} {}", first, v.len());
    let s: &[i32] = &arr;
    unsafe {
        println!("{} {:?}", s.get_unchecked(2), s.get_unchecked(1..2));
        let mut w = vec![1, 2];
        *w.get_unchecked_mut(0) = 5;
        w.get_unchecked_mut(1..)[0] = 6;
        println!("{:?} {}", w, "hello".get_unchecked(1..3));
    }
    let r = 1..3;
    println!("{:?}", arr.get(r));
    let words = vec!["x", "y", "z"];
    println!("{:?}", words.get(1..).unwrap_or(&[]));
}
"#,
    );
    assert_eq!(
        out,
        "Some([2, 3]) Some([1, 2, 3, 4, 5]) None\n[0, 7, 0, 0]\nSome([\"a\"]) 2\n3 [2]\n[5, 6] el\nSome([2, 3])\n[\"y\", \"z\"]\n"
    );
}

#[test]
fn probe_round_string_line_continuations() {
    let out = run(r#"fn main() {
    let map = "\
ab
  cd\
    ef";
    let bytes = b"one \
        two";
    println!("{:?} {:?} {}", map, bytes, "x\
              y".len());
}
"#);
    assert_eq!(
        out,
        "\"ab\\n  cdef\" [111, 110, 101, 32, 116, 119, 111] 2\n"
    );
}

#[test]
fn probe_round_bool_then_and_signed_adds() {
    let out = run(r#"fn step(p: usize, d: isize, n: usize) -> Option<usize> {
    let q = p.checked_add_signed(d)?;
    (q < n).then_some(q)
}
fn main() {
    println!("{:?} {:?} {:?}", step(2, -1, 5), step(0, -1, 5), step(4, 1, 5));
    let mut calls = 0;
    let v = (3 > 2).then(|| { calls += 1; "yes" });
    let w = (1 > 2).then(|| { calls += 1; "no" });
    println!("{:?} {:?} {}", v, w, calls);
    println!("{} {} {:?}", 5u8.saturating_add_signed(-9), 250u8.wrapping_add_signed(10), 7u32.checked_add_signed(-8));
    println!("{} {:?} {} {:?}", (-5i32).wrapping_add_unsigned(3), 120i8.checked_add_unsigned(10), (-100i8).saturating_sub_unsigned(200), 5i64.checked_sub_unsigned(3));
    println!("{:?} {:?}", 3u16.overflowing_add_signed(-4), usize::MAX.checked_add_signed(1));
}
"#);
    assert_eq!(
        out,
        "Some(1) None None\nSome(\"yes\") None 1\n0 4 None\n-2 None -128 Some(2)\n(65535, true) None\n"
    );
}

#[test]
fn probe_round_error_downcasts() {
    let out = run(r#"use std::error::Error;
use std::fmt;

#[derive(Debug)]
struct Missing(&'static str);
impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "missing {}", self.0) }
}
impl Error for Missing {}

fn find(k: u8) -> Result<u32, Box<dyn Error>> {
    match k {
        0 => Err(Box::new(Missing("zero"))),
        1 => Ok("x1".parse::<u32>()?),
        _ => Err("other".into()),
    }
}

fn main() {
    for k in 0..3 {
        let e = find(k).unwrap_err();
        println!("{} {} {:?}", e, e.is::<Missing>(), e.downcast_ref::<Missing>().map(|m| m.0));
        if let Some(p) = e.downcast_ref::<std::num::ParseIntError>() {
            println!("  parse: {:?}", p.kind());
        }
    }
    let mut e: Box<dyn Error + Send + Sync> = Box::new(Missing("a"));
    if let Some(m) = e.downcast_mut::<Missing>() { m.0 = "b"; }
    println!("{e}");
    match find(0).unwrap_err().downcast::<Missing>() {
        Ok(m) => println!("owned {}", m.0),
        Err(_) => println!("not missing"),
    }
    println!("{}", find(2).unwrap_err().downcast::<Missing>().is_err());
}
"#);
    assert_eq!(
        out,
        "missing zero true Some(\"zero\")\ninvalid digit found in string false None\n  parse: InvalidDigit\nother false None\nmissing b\nowned zero\ntrue\n"
    );
}

#[test]
fn probe_round_partition_and_extend() {
    let out = run(r#"use std::collections::{HashSet, VecDeque};

fn fill<C: Extend<u8>>(c: &mut C, n: u8) {
    c.extend(0..n);
}

fn main() {
    let areas = vec![3.5, 40.0, 12.25, 99.0];
    let (small, big): (Vec<f64>, Vec<f64>) = areas.iter().partition(|a| **a < 30.0);
    println!("{small:?} {big:?}");
    let (even, odd): (Vec<i32>, Vec<i32>) = (1..10).partition(|n| n % 2 == 0);
    println!("{even:?} {odd:?}");
    let (a, b): (HashSet<char>, HashSet<char>) = "hello".chars().partition(|c| "aeiou".contains(*c));
    println!("{} {}", a.len(), b.len());
    let (s, t): (String, String) = "a1b2c3".chars().partition(char::is_ascii_digit);
    println!("{s} {t}");
    let mut v: Vec<u8> = Vec::new();
    fill(&mut v, 3);
    let mut q: VecDeque<u8> = VecDeque::new();
    fill(&mut q, 2);
    let mut s = String::from("x");
    s.extend(['y', 'z'].iter());
    s.extend(vec!["!".to_string()]);
    println!("{v:?} {q:?} {s}");
    let mut u = Vec::new();
    fill(&mut u, 2);
    let mut w = Vec::new();
    w.extend(vec![String::from("a")]);
    let mut c = Vec::new();
    c.extend("hi".chars());
    println!("{u:?} {w:?} {c:?}");
}
"#);
    assert_eq!(
        out,
        "[3.5, 12.25] [40.0, 99.0]\n[2, 4, 6, 8] [1, 3, 5, 7, 9]\n2 2\n123 abc\n[0, 1, 2] [0, 1] xyz!\n[0, 1] [\"a\"] ['h', 'i']\n"
    );
}

/// A derived `Clone` of an enum, in a loop: its result was left unset on
/// the switch's way past every variant, so the second time round it read
/// as the value the first one had moved.
#[test]
fn probe_round_derived_enum_clone_in_a_loop() {
    let out = run(r#"#[derive(Clone, Debug)]
enum Tok { Num(f64), Ident(String), Op(char) }

#[derive(Clone, Debug)]
enum One { Only(Vec<u8>) }

fn main() {
    let toks = vec![Tok::Num(1.5), Tok::Ident("x".into()), Tok::Op('+')];
    let mut out = Vec::new();
    for t in &toks {
        match t {
            Tok::Num(_) | Tok::Ident(_) => out.push(t.clone()),
            Tok::Op(_) => {}
        }
    }
    println!("{out:?}");
    let ones = [One::Only(vec![1]), One::Only(vec![2, 3])];
    let mut n = 0;
    for _ in 0..2 {
        for o in &ones {
            let One::Only(v) = o.clone();
            n += v.len();
        }
    }
    println!("{n}");
}
"#);
    assert_eq!(out, "[Num(1.5), Ident(\"x\")]\n6\n");
}

/// `BTreeMap`'s `iter_mut` and `values_mut`, and `for (k, v) in &mut map`:
/// the values changed in place, in key order.
#[test]
fn probe_round_btreemap_values_mut() {
    let out = run(r#"use std::collections::BTreeMap;

fn main() {
    let mut m: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    m.insert("b", vec![3, 1, 2]);
    m.insert("a", vec![9, 8]);
    for v in m.values_mut() {
        v.sort();
    }
    println!("{m:?}");
    for (k, v) in m.iter_mut() {
        v.push(k.len() as u32);
    }
    for (_, v) in &mut m {
        v.retain(|x| *x != 2);
    }
    let firsts: Vec<u32> = m.values_mut().map(|v| v.remove(0)).collect();
    println!("{m:?} {firsts:?} {}", m.values_mut().count());
}
"#);
    assert_eq!(
        out,
        "{\"a\": [8, 9], \"b\": [1, 2, 3]}\n{\"a\": [9, 1], \"b\": [3, 1]} [8, 1] 2\n"
    );
}

/// A closure changing what a `&mut` not declared `mut` points at (`self`,
/// `r`): through a field (`r.n += 10`) or a method taking `&mut self`
/// (`self.chars.next_if(..)`, `r.v.pop()`), it takes the reference by a
/// unique borrow, as Rust's does, which doesn't need `mut`. Changing the
/// variable itself still does.
#[test]
fn probe_round_closures_change_through_a_mut_reference() {
    let out = run(r#"struct Lexer<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    n: usize,
}

impl Lexer<'_> {
    fn word(&mut self) -> String {
        let w: String = std::iter::from_fn(|| self.chars.next_if(|c| c.is_alphanumeric())).collect();
        let mut skip = || {
            self.n += 1;
            self.chars.next()
        };
        skip();
        w
    }
}

struct L { v: Vec<i32>, n: i32 }

fn twice<F: FnMut()>(mut f: F) { f(); f(); }

fn main() {
    let mut lx = Lexer { chars: "ab1 cd".chars().peekable(), n: 0 };
    let a = lx.word();
    let b = lx.word();
    println!("{a} {b} {}", lx.n);
    let mut l = L { v: vec![1, 2, 3], n: 0 };
    let r = &mut l;
    twice(|| r.n += 10);
    twice(|| { r.v.pop(); });
    let popped: Vec<i32> = std::iter::from_fn(|| r.v.pop()).collect();
    println!("{} {:?} {popped:?}", l.n, l.v);
}
"#);
    assert_eq!(out, "ab1 cd 2\n20 [] [1]\n");
    let errs = errors(
        "fn main() {\n    let mut a = 1;\n    let mut b = 2;\n    let r = &mut a;\n    let mut f = || { r = &mut b; };\n    f();\n}\n",
    );
    assert!(
        errs.iter().any(|e| e.contains("`r` isn't declared `mut`")),
        "{errs:?}"
    );
}

/// `sum` and `product` of `Result`s and `Option`s, as Rust's `Sum` and
/// `Product` for them: the values added up, or the first `Err` or `None`.
#[test]
fn probe_round_sum_of_results_and_options() {
    let out = run(r#"fn main() {
    let sum: Result<i32, String> = [Ok(1), Err("x".to_string()), Ok(3), Err("y".into())].into_iter().sum();
    let ok: Result<u64, String> = vec![Ok(2u64), Ok(5)].into_iter().sum();
    let parsed: Result<i64, std::num::ParseIntError> = "4 5 6".split(' ').map(str::parse::<i64>).sum();
    let bad: Result<i64, std::num::ParseIntError> = "4 x 6".split(' ').map(str::parse::<i64>).sum();
    let prod: Result<f64, &str> = [Ok(1.5), Ok(4.0)].into_iter().product();
    let some: Option<u32> = [Some(1u32), Some(2), Some(3)].into_iter().sum();
    let none: Option<u32> = [Some(1u32), None, Some(3)].into_iter().sum();
    let p: Option<i32> = (1..=5).map(|x| if x > 0 { Some(x) } else { None }).product();
    println!("{sum:?} {ok:?} {parsed:?} {} {prod:?}", bad.is_err());
    println!("{some:?} {none:?} {p:?}");
}
"#);
    assert_eq!(
        out,
        "Err(\"x\") Ok(7) Ok(15) true Ok(6.0)\nSome(6) None Some(120)\n"
    );
}

/// `sort_unstable_by_key` with a key that owns something (`String`): it
/// passed its closure on to `sort_by_key` with the key's type unknown, and
/// wasn't compiled.
#[test]
fn probe_round_sort_unstable_by_an_owned_key() {
    let out = run(r#"fn main() {
    let mut words: Vec<&str> = "the quick The brown Quick fox".split(' ').collect();
    words.sort_unstable_by_key(|w| w.to_lowercase());
    words.dedup_by_key(|w| w.to_lowercase());
    println!("{}", words.join(" "));
}
"#);
    assert_eq!(out, "brown fox quick the\n");
}

/// A generic method returning a value of a type parameter (`-> Option<K>`,
/// a clone of a key) doesn't borrow `self`: the caller chose `K` before the
/// borrow began, even when it's a reference (`K = &str`).
#[test]
fn probe_round_type_parameter_results_dont_borrow_self() {
    let out = run(r#"use std::collections::HashMap;

struct Lru<K> { map: HashMap<K, u64> }

impl<K: Clone + std::hash::Hash + Eq> Lru<K> {
    fn oldest(&self) -> Option<K> {
        self.map.iter().min_by_key(|(_, t)| **t).map(|(k, _)| k.clone())
    }
}

struct List<K> { v: Vec<K> }

impl<K: Clone> List<K> {
    fn first(&self) -> Option<K> { self.v.first().map(|k| k.clone()) }
}

fn main() {
    let l = Lru { map: HashMap::from([("a", 3u64), ("b", 1)]) };
    let s = List { v: vec![String::from("x")] };
    println!("{:?} {:?}", l.oldest(), s.first());
}
"#);
    assert_eq!(out, "Some(\"b\") Some(\"x\")\n");
}

/// Raw pointers, as far as their address: `as_ptr` and `as_mut_ptr` on
/// text, slices and `Vec`s, `std::ptr::null`, `is_null`, `addr`, `cast`,
/// comparing them, `p as usize`, and `{:?}` (the address in hexadecimal);
/// errors name them as Rust does (`*const u8`).
#[test]
fn raw_pointers_as_far_as_their_address() {
    let out = run(r#"fn twice<T>(p: *const T) -> bool {
    p.addr() == p.addr()
}

fn main() {
    let s = "hello";
    let v = vec![1u8, 2, 3];
    let p = s.as_ptr();
    let q = v.as_ptr();
    let n: *const i32 = std::ptr::null();
    println!("{} {} {}", p.is_null(), q.is_null(), n.is_null());
    println!("{} {}", p as usize != 0, q.addr() == q as usize);
    let c = q.cast::<u32>();
    println!("{} {}", c as usize == q as usize, n as usize);
    let mut w = vec![0u8; 4];
    let m = w.as_mut_ptr();
    println!("{} {}", m.cast_const() == w.as_ptr(), std::ptr::null_mut::<u8>().is_null());
    let p2: *const u8 = p;
    println!("{} {}", p2 == p, format!("{:?}", q).starts_with("0x"));
    let slice: &[u8] = &v[1..];
    println!("{} {}", slice.as_ptr() as usize == q as usize + 1, twice(slice.as_ptr()));
}
"#);
    assert_eq!(
        out,
        "false false true\ntrue true\ntrue 0\ntrue true\ntrue true\ntrue true\n"
    );
    assert_eq!(
        errors("fn main() {\n    let p: *const u8 = \"x\".as_ptr();\n    let n: i32 = p;\n}\n"),
        ["mismatched types: expected `i32`, found `*const u8`"]
    );
}

/// Probe round 7 (the rusqlite-shaped API program 10 uses): `Self` in an
/// impl for a primitive type, a tuple or `()`.
#[test]
fn probe_round_self_in_impls_for_any_type() {
    let out = run(r#"trait Make: Sized {
    fn make(n: i64) -> Self;
}
impl Make for i64 {
    fn make(n: i64) -> Self {
        n
    }
}
impl Make for (i64, bool) {
    fn make(n: i64) -> Self {
        (n, n > 0)
    }
}
struct S(i64);
impl Make for S {
    fn make(n: i64) -> Self {
        S(n)
    }
}
fn main() {
    println!("{} {:?} {}", i64::make(1), <(i64, bool) as Make>::make(2), S::make(3).0);
}
"#);
    assert_eq!(out, "1 (2, true) 3\n");
}

/// A closure held in a type parameter, called with a reference to a
/// temporary: its result (`Result<T, _>`) can't borrow the argument, since
/// `T` is fixed outside the bound, so returning it isn't E0515.
#[test]
fn probe_round_closure_results_dont_borrow_their_arguments() {
    let out = run(r#"struct Row<'a> {
    v: &'a [i64],
}
fn first<T, F: FnOnce(&Row<'_>) -> Option<T>>(data: &Vec<i64>, f: F) -> Option<T> {
    let v: &[i64] = data;
    f(&Row { v })
}
trait Get: Sized {
    fn get(n: i64) -> Self;
}
impl Get for String {
    fn get(n: i64) -> String {
        n.to_string()
    }
}
struct Cell;
impl Cell {
    fn get<T: Get>(&self, i: i64) -> Result<T, ()> {
        Ok(T::get(i))
    }
}
fn query<T, F: FnOnce(&Cell) -> Result<T, ()>>(f: F) -> Result<T, ()> {
    f(&Cell)
}
fn main() {
    println!("{:?}", first(&vec![4, 5], |r| r.v.first().copied()));
    let s: String = query(|c| c.get(7)).unwrap();
    println!("{s}");
}
"#);
    assert_eq!(out, "Some(4)\n7\n");
    // A bound whose result has a reference still borrows the argument.
    assert_eq!(
        errors(
            "fn pick<F: FnOnce(&String) -> &str>(f: F) -> &'static str {\n    let s = String::from(\"x\");\n    f(&s)\n}\nfn main() {}\n"
        )
        .len(),
        1
    );
}

/// An impl for a type alias is the aliased type's, defaults and all
/// (rusqlite's `impl<T> OptionalExtension<T> for Result<T>`), and `_` in
/// an alias's arguments is inferred (`collect::<Result<Vec<_>>>()`).
#[test]
fn probe_round_impls_and_turbofish_through_aliases() {
    let out = run(r#"#[derive(Debug)]
enum Error {
    NoRows,
    Other,
}
type Result<T, E = Error> = std::result::Result<T, E>;
trait OptionalExtension<T> {
    fn optional(self) -> Result<Option<T>>;
}
impl<T> OptionalExtension<T> for Result<T> {
    fn optional(self) -> Result<Option<T>> {
        match self {
            Ok(v) => Ok(Some(v)),
            Err(Error::NoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
fn find(n: i64) -> Result<i64> {
    match n {
        0 => Err(Error::NoRows),
        1 => Err(Error::Other),
        n => Ok(n),
    }
}
fn main() {
    println!("{:?} {:?} {:?}", find(0).optional(), find(1).optional(), find(5).optional());
    let all = [2, 3].iter().map(|n| find(*n)).collect::<Result<Vec<_>>>().unwrap();
    println!("{all:?}");
}
"#);
    assert_eq!(out, "Ok(None) Err(Other) Ok(Some(5))\n[2, 3]\n");
}

/// A trait implemented for `()` (rusqlite's `Params`, for no parameters),
/// called through a type parameter.
#[test]
fn probe_round_trait_impls_for_unit() {
    let out = run(r#"trait Params {
    fn values(self) -> Vec<i64>;
}
impl Params for () {
    fn values(self) -> Vec<i64> {
        Vec::new()
    }
}
impl<A: Into<i64>> Params for (A,) {
    fn values(self) -> Vec<i64> {
        vec![self.0.into()]
    }
}
fn count<P: Params>(p: P) -> usize {
    p.values().len()
}
fn main() {
    println!("{} {}", count(()), count((3i32,)));
}
"#);
    assert_eq!(out, "0 1\n");
}

/// A shorthand field (`Row { values }`) coerces as `values: values` does:
/// `&Vec<T>` to `&[T]`.
#[test]
fn probe_round_shorthand_fields_coerce() {
    let out = run(r#"struct Row<'a> {
    values: &'a [i64],
}
fn sum(r: &Row) -> i64 {
    r.values.iter().sum()
}
fn main() {
    let v = vec![1, 2, 3];
    let values = &v;
    println!("{}", sum(&Row { values }));
}
"#);
    assert_eq!(out, "6\n");
}

/// `std::marker::PhantomData`, and a `for` loop over an iterator whose
/// impl declares its parameters in another order than its type
/// (`impl<T, F> Iterator for Mapped<F, T>`).
#[test]
fn probe_round_phantom_data_and_impl_parameter_order() {
    let out = run(r#"use std::marker::PhantomData;
struct Mapped<F, T> {
    at: i64,
    map: F,
    _t: PhantomData<T>,
}
impl<T, F> Iterator for Mapped<F, T>
where
    F: FnMut(i64) -> T,
{
    type Item = T;
    fn next(&mut self) -> Option<T> {
        if self.at == 3 {
            return None;
        }
        self.at += 1;
        Some((self.map)(self.at))
    }
}
fn mapped<T, F: FnMut(i64) -> T>(map: F) -> Mapped<F, T> {
    Mapped { at: 0, map, _t: PhantomData }
}
fn main() {
    for s in mapped(|i| format!("<{i}>")) {
        print!("{s}");
    }
    let v: Vec<i64> = mapped(|i| i * 10).collect();
    println!(" {v:?} {}", std::mem::size_of::<PhantomData<String>>());
}
"#);
    assert_eq!(out, "<1><2><3> [10, 20, 30] 0\n");
}

/// Ranges print with `{:?}` as they're written, also inside a derived
/// `Debug` (an error that keeps the range it wanted), and that error goes
/// through `?` into a `Box<dyn Error>`.
#[test]
fn probe_round_ranges_print_as_written() {
    let out = run(r#"use std::error::Error;
use std::fmt;
use std::ops::RangeInclusive;

#[derive(Debug)]
enum Bad {
    OutOfRange(i64, RangeInclusive<i64>),
}
impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Bad::OutOfRange(v, r) => write!(f, "{v} not in {}..={}", r.start(), r.end()),
        }
    }
}
impl Error for Bad {}

fn check(v: i64, r: RangeInclusive<i64>) -> Result<i64, Bad> {
    if r.contains(&v) { Ok(v) } else { Err(Bad::OutOfRange(v, r)) }
}
fn total() -> Result<i64, Box<dyn Error>> {
    Ok(check(3, 0..=9)? + check(500, 0..=255)?)
}
fn main() {
    println!("{:?} {:?} {:?} {:?} {:?}", 0..=255i64, 2..5, 3.., ..4, ..=6);
    println!("{:?}", vec![1..3, 4..6]);
    println!("{:?}", check(500, 0..=255));
    match total() {
        Ok(t) => println!("{t}"),
        Err(e) => println!("error: {e}"),
    }
}
"#);
    assert_eq!(
        out,
        "0..=255 2..5 3.. ..4 ..=6\n[1..3, 4..6]\nErr(OutOfRange(500, 0..=255))\nerror: 500 not in 0..=255\n"
    );
}

/// A `dyn` value whose trait has `Display` (or `Debug`) as a supertrait
/// prints with `{}` (`{:?}`), through the supertrait, as Rust's method
/// tables hold the supertraits' methods; with other methods and a default
/// one beside it.
#[test]
fn probe_round_dyn_values_print_through_supertraits() {
    let out = run(r#"use std::fmt;

trait Shape: fmt::Display {
    fn area(&self) -> f64;
    fn name(&self) -> &'static str {
        "shape"
    }
}
trait Named: fmt::Debug {
    fn name(&self) -> String;
}

struct Sq(f64);
impl Shape for Sq {
    fn area(&self) -> f64 {
        self.0 * self.0
    }
}
impl fmt::Display for Sq {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "square {}", self.0)
    }
}

#[derive(Debug)]
struct Tag(u8);
impl Named for Tag {
    fn name(&self) -> String {
        format!("tag{}", self.0)
    }
}

fn describe(s: &dyn Shape) -> String {
    format!("{s} has area {} ({})", s.area(), s.name())
}

fn main() {
    let shapes: Vec<Box<dyn Shape>> = vec![Box::new(Sq(2.0)), Box::new(Sq(1.5))];
    for s in &shapes {
        println!("{}", describe(s.as_ref()));
        println!("[{s}]");
    }
    let n: Box<dyn Named> = Box::new(Tag(4));
    println!("{n:?} {}", n.name());
}
"#);
    assert_eq!(
        out,
        "square 2 has area 4 (shape)\n[square 2]\nsquare 1.5 has area 2.25 (shape)\n[square 1.5]\nTag(4) tag4\n"
    );
}

/// A generic function declared in a method of a generic impl has only its
/// own type parameters, not the impl's (`fn count<K>` in `impl<K> List<K>`),
/// so it can call itself.
#[test]
fn probe_round_functions_in_methods_have_their_own_generics() {
    let out = run(r#"struct Node<K> {
    key: K,
    next: Option<Box<Node<K>>>,
}
struct List<K> {
    head: Option<Box<Node<K>>>,
}
impl<K: std::fmt::Debug> List<K> {
    fn len(&self) -> usize {
        fn count<K>(n: &Option<Box<Node<K>>>) -> usize {
            match n {
                None => 0,
                Some(b) => 1 + count(&b.next),
            }
        }
        count(&self.head)
    }
    fn keys(&self) -> String {
        fn walk<T: std::fmt::Debug>(n: &Option<Box<Node<T>>>, out: &mut Vec<String>) {
            if let Some(b) = n {
                out.push(format!("{:?}", b.key));
                walk(&b.next, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.head, &mut out);
        out.join(",")
    }
}
fn main() {
    let l = List { head: Some(Box::new(Node { key: 'a', next: Some(Box::new(Node { key: 'b', next: None })) })) };
    println!("{} {}", l.len(), l.keys());
}
"#);
    assert_eq!(out, "2 'a','b'\n");
}

/// A named function as a `dyn Fn` (`Box::new(f64::sqrt)`, `&shout`): its
/// method table's slot is the function, after a data pointer it doesn't
/// read. Results returned through memory, generic instances, `FnMut` and
/// `FnOnce` too.
#[test]
fn probe_round_functions_as_dyn_fn() {
    let out = run(r#"#[derive(Debug, Clone)]
struct P {
    x: i64,
    y: i64,
}
fn shift(p: P) -> P {
    P { x: p.x + 1, y: p.y * 2 }
}
fn ident<T>(t: T) -> T {
    t
}
fn shout(s: &str) -> String {
    s.to_uppercase()
}
fn neg(x: i64) -> i64 {
    -x
}
fn size(s: String) -> usize {
    s.len()
}
fn apply_all(fs: &[&dyn Fn(i64) -> i64], v: i64) -> Vec<i64> {
    fs.iter().map(|f| f(v)).collect()
}
fn run_once(f: Box<dyn FnOnce(String) -> usize>) -> usize {
    f("hello".to_string())
}
fn main() {
    let s: Box<dyn Fn(P) -> P> = Box::new(shift);
    println!("{:?}", s(P { x: 1, y: 3 }));
    let i: Box<dyn Fn(String) -> String> = Box::new(ident::<String>);
    let u: &dyn Fn(&str) -> String = &shout;
    let l: &dyn Fn(&str) -> usize = &str::len;
    println!("{} {} {}", i("same".to_string()), u("quiet"), l("four"));
    let a: &dyn Fn(i64) -> i64 = &i64::abs;
    println!("{:?}", apply_all(&[&neg, a, &|x| x * 10], -7));
    let mut m: Box<dyn FnMut(i64) -> i64> = Box::new(neg);
    println!("{} {}", m(5), run_once(Box::new(size)));
    let ops: Vec<(&str, Box<dyn Fn(f64) -> f64>)> =
        vec![("sqrt", Box::new(f64::sqrt)), ("floor", Box::new(f64::floor))];
    for (n, f) in &ops {
        println!("{n} {}", f(6.25));
    }
}
"#);
    assert_eq!(
        out,
        "P { x: 2, y: 6 }\nsame QUIET 4\n[7, 7, -70]\n-5 5\nsqrt 2.5\nfloor 6\n"
    );
}

/// Arrays of arrays where a slice of slices is expected (`&[&[1.0], &[2.0,
/// 3.0]]` for a `&[&[f64]]`): each element's array becomes a slice, whatever
/// its length.
#[test]
fn probe_round_arrays_of_arrays_become_slices_of_slices() {
    let out = run(r#"fn total(rows: &[&[f64]]) -> f64 {
    rows.iter().map(|r| r.iter().sum::<f64>()).sum()
}
fn main() {
    let x: &[&[f64]] = &[&[1.0], &[2.0, 3.0]];
    let names: &[&[&str]] = &[&["a", "b"], &[], &["c"]];
    println!("{} {} {:?}", total(x), total(&[&[1.0, 2.0], &[3.0, 4.0]]), names);
}
"#);
    assert_eq!(out, "6 10 [[\"a\", \"b\"], [], [\"c\"]]\n");
}

/// `into_keys` and `into_values` of `HashMap` and `BTreeMap`: the keys or
/// the values themselves, the map used up.
#[test]
fn probe_round_maps_into_keys_and_values() {
    let out = run(r#"use std::collections::{BTreeMap, HashMap};
fn main() {
    let mut h: HashMap<String, Vec<u32>> = HashMap::new();
    h.entry("odd".to_string()).or_default().extend([1, 3]);
    h.entry("even".to_string()).or_default().push(2);
    let mut vs: Vec<Vec<u32>> = h.clone().into_values().collect();
    vs.sort();
    let mut ks: Vec<String> = h.into_keys().collect();
    ks.sort();
    println!("{:?} {:?}", vs, ks);
    let b: BTreeMap<u8, String> = [(2, "b".to_string()), (1, "a".to_string())].into_iter().collect();
    let total: String = b.clone().into_values().collect();
    println!("{} {:?}", total, b.into_keys().collect::<Vec<_>>());
}
"#);
    assert_eq!(out, "[[1, 3], [2]] [\"even\", \"odd\"]\nab [1, 2]\n");
}

/// `v.into()` on a `Vec` is its own, by the target's `From` (it went to the
/// slice's methods), and a source known only in part takes the argument of
/// the target's only `From` it can be, so `"b".into()` inside it is a
/// `String`.
#[test]
fn probe_round_vec_into_other_collections() {
    let out = run(r#"use std::collections::{BinaryHeap, VecDeque};
fn main() {
    let d: VecDeque<u8> = vec![4u8, 2].into();
    let mut h: BinaryHeap<(u8, String)> = vec![(2, "b".into()), (9, "z".into())].into();
    h.push((5, "m".to_string()));
    println!("{:?} {:?} {}", d, h.peek(), h.len());
}
"#);
    assert_eq!(out, "[4, 2] Some((9, \"z\")) 3\n");
}

/// A `BTreeMap`'s `iter()`, `keys()` and `values()` from the back too
/// (`.rev()`, `next_back`).
#[test]
fn probe_round_btree_map_iterators_from_the_back() {
    let out = run(r#"use std::collections::BTreeMap;
fn main() {
    let m: BTreeMap<char, usize> = [('b', 0), ('a', 1), ('c', 0)].into_iter().collect();
    let ready: Vec<char> = m.iter().filter(|&(_, &d)| d == 0).map(|(&k, _)| k).rev().collect();
    let mut keys = m.keys();
    println!("{:?} {:?} {:?} {:?}", ready, keys.next_back(), keys.next(), m.values().rev().collect::<Vec<_>>());
}
"#);
    assert_eq!(out, "['c', 'b'] Some('c') Some('a') [0, 0, 1]\n");
}

/// `Clone` for `HashMap`, `HashSet`, `BTreeMap`, `BTreeSet`, `VecDeque` and
/// `BinaryHeap` (and so `#[derive(Clone)]` on a struct holding them): a copy
/// that changes apart from the original.
#[test]
fn probe_round_collections_clone() {
    let out = run(r#"use std::collections::*;
#[derive(Clone, Debug)]
struct Db {
    by_name: HashMap<String, Vec<u32>>,
    order: BTreeMap<u32, String>,
    seen: HashSet<String>,
    queue: VecDeque<String>,
    tags: BTreeSet<char>,
    heap: BinaryHeap<u32>,
}
fn sorted<K: Ord + Clone, V: Clone>(m: &HashMap<K, V>) -> Vec<(K, V)> {
    let mut v: Vec<_> = m.clone().into_iter().collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}
fn main() {
    let mut db = Db {
        by_name: HashMap::new(),
        order: BTreeMap::new(),
        seen: HashSet::new(),
        queue: VecDeque::new(),
        tags: BTreeSet::new(),
        heap: BinaryHeap::new(),
    };
    for (i, n) in ["ann", "bob", "ann"].iter().enumerate() {
        db.by_name.entry(n.to_string()).or_default().push(i as u32);
        db.order.insert(i as u32, n.to_string());
        db.seen.insert(n.to_string());
        db.queue.push_back(n.to_uppercase());
        db.tags.extend(n.chars());
        db.heap.push(i as u32 * 7 % 5);
    }
    let snap = db.clone();
    db.by_name.get_mut("ann").unwrap().push(99);
    db.by_name.remove("bob");
    db.order.clear();
    db.seen.insert("zed".into());
    db.queue.pop_front();
    db.tags.insert('z');
    db.heap.pop();
    println!("{:?} {:?}", sorted(&snap.by_name), sorted(&db.by_name));
    println!("{:?} {} {} {}", snap.order, db.order.len(), snap.seen.len(), db.seen.len());
    println!("{:?} {:?} {:?} {:?}", snap.queue, db.queue, snap.tags, db.tags);
    println!("{:?} {:?}", snap.heap.into_sorted_vec(), db.heap.into_sorted_vec());
    let big: HashMap<u32, u32> = (0..100).map(|i| (i, i * 2)).collect();
    let mut c = big.clone();
    c.insert(500, 1);
    println!("{} {} {:?} {:?}", big.len(), c.len(), c.get(&42), big.get(&500));
}
"#);
    assert_eq!(
        out,
        "[(\"ann\", [0, 2]), (\"bob\", [1])] [(\"ann\", [0, 2, 99])]\n\
         {0: \"ann\", 1: \"bob\", 2: \"ann\"} 0 2 3\n\
         [\"ANN\", \"BOB\", \"ANN\"] [\"BOB\", \"ANN\"] {'a', 'b', 'n', 'o'} {'a', 'b', 'n', 'o', 'z'}\n\
         [0, 2, 4] [0, 2]\n\
         100 101 Some(84) None\n"
    );
}

/// `i.to_string()` on a number whose type comes later leaves it to the rest
/// of the function (it made it an `i32`, so collecting into a `Vec<(u8,
/// String)>` failed).
#[test]
fn probe_round_number_to_string_keeps_its_type_open() {
    let out = run(r#"use std::collections::HashMap;
fn main() {
    let v: Vec<(u8, String)> = (0..3).map(|i| (i, i.to_string())).collect();
    let m: HashMap<u64, String> = (7..8).map(|i| (i, i.to_string())).collect();
    let x = 300;
    println!("{:?} {:?} {} {}", v, m, x.to_string(), 2.5.to_string());
}
"#);
    assert_eq!(
        out,
        "[(0, \"0\"), (1, \"1\"), (2, \"2\")] {7: \"7\"} 300 2.5\n"
    );
}

/// `RefCell::try_borrow` and `try_borrow_mut` give a `Result`, with Rust's
/// `BorrowError` and `BorrowMutError` (they gave an `Option`).
#[test]
fn probe_round_refcell_try_borrow_gives_a_result() {
    let out = run(r#"use std::cell::RefCell;
fn main() {
    let c = RefCell::new(vec![1]);
    {
        let r = c.borrow();
        let m = c.try_borrow_mut().unwrap_err();
        println!("{} {:?} {} {}", r.len(), m, m, c.try_borrow().is_ok());
    }
    let w = c.borrow_mut();
    let e = c.try_borrow().unwrap_err();
    println!("{:?} {} {}", e, e, w.len());
}
"#);
    assert_eq!(
        out,
        "1 BorrowMutError RefCell already borrowed true\nBorrowError RefCell already mutably borrowed 1\n"
    );
}

/// A closure in a trait's default method that uses `Self`: each instance
/// of the method has its own (`Self` was left as the trait).
#[test]
fn probe_round_closures_in_default_methods_use_self() {
    let out = run(r#"trait Monoid: Sized {
    fn zero() -> Self;
    fn combine(&self, o: &Self) -> Self;
    fn concat_all<I: IntoIterator<Item = Self>>(it: I) -> Self {
        it.into_iter().fold(Self::zero(), |a, b| a.combine(&b))
    }
}
impl Monoid for i64 {
    fn zero() -> i64 {
        0
    }
    fn combine(&self, o: &i64) -> i64 {
        self + o
    }
}
impl Monoid for String {
    fn zero() -> String {
        String::new()
    }
    fn combine(&self, o: &String) -> String {
        format!("{self}{o}")
    }
}
fn main() {
    println!("{} {}", i64::concat_all(vec![1, 2, 3]), String::concat_all(["a".to_string(), "b".into()]));
}
"#);
    assert_eq!(out, "6 ab\n");
}

/// An integer literal for a bound whose trait (without arguments) only one
/// integer type implements takes that type, as Rust infers it: `get(0)`
/// with `I: RowIndex` (for `usize` and `&str`) is a `usize`, and `wide(7)`
/// with `W: Wide` (for `u8`) a `u8`. A blanket impl leaves it `i32`.
#[test]
fn an_integer_literal_takes_the_only_integer_impl() {
    let out = run(r#"trait RowIndex {
    fn at(&self) -> String;
}
impl RowIndex for usize {
    fn at(&self) -> String {
        format!("column {self}, max {}", usize::MAX > u16::MAX as usize)
    }
}
impl RowIndex for &str {
    fn at(&self) -> String {
        format!("column `{self}`")
    }
}
fn get<I: RowIndex>(i: I) -> String {
    i.at()
}
trait Wide {
    fn wide(self) -> u64;
}
impl Wide for u8 {
    fn wide(self) -> u64 {
        self as u64 * 1000
    }
}
fn wide<W: Wide>(w: W) -> u64 {
    w.wide()
}
trait Named {
    fn named(&self) -> String;
}
impl<T: std::fmt::Debug> Named for T {
    fn named(&self) -> String {
        format!("{self:?}")
    }
}
fn main() {
    let n = 3;
    println!("{} / {} / {}", get(0), get("name"), get(n));
    let k = 5;
    let back: i32 = k;
    println!("{} {} {back}", wide(7), k.named());
}
"#);
    assert_eq!(
        out,
        "column 0, max true / column `name` / column 3, max true\n7000 5 5\n"
    );
}

/// Inherent impls for two instances of one type, each with a method of
/// the same name: a call picks the impl whose `Self` the receiver is, as
/// in Rust (Bevy's `ButtonInput<KeyCode>` and `ButtonInput<MouseButton>`
/// both have `pressed`).
#[test]
fn methods_of_impls_for_instances_follow_the_receiver() {
    let out = run(r#"
use std::marker::PhantomData;
struct Input<T> { marker: PhantomData<T> }
#[derive(Clone, Copy, PartialEq)]
enum Key { A, B }
#[derive(Clone, Copy)]
enum Mouse { Left, Right }
impl Input<Key> {
    fn pressed(&self, key: Key) -> bool { key == Key::A }
    fn name(&self) -> &'static str { "keys" }
}
impl Input<Mouse> {
    fn pressed(&self, button: Mouse) -> bool { matches!(button, Mouse::Left) }
    fn name(&self) -> String { String::from("mouse") }
}
impl<T> Input<T> {
    fn new() -> Self { Input { marker: PhantomData } }
}
fn main() {
    let k: Input<Key> = Input::new();
    let m = Input::<Mouse>::new();
    let r = &m;
    println!("{} {} {} {}", k.pressed(Key::A), k.pressed(Key::B), m.pressed(Mouse::Left), r.pressed(Mouse::Right));
    println!("{} {}", k.name(), r.name().len());
}
"#);
    assert_eq!(out, "true false true false\nkeys 5\n");
}

/// `sum` and `product` of integer literals into a 64-bit (or 128-bit)
/// total: the literals are that type, as the only `Sum`/`Product` impl
/// for it that takes integers says (`u64: Product<u64>`, not
/// `Product<&u64>`). They were left `i32`s and read as `u64`s: 0.
#[test]
fn sum_and_product_take_the_totals_integer_type() {
    assert_eq!(
        run(r#"
fn main() {
    println!("{:?}", (1..=5).product::<u64>());
    let p: u64 = (1..=5).product();
    let q: i32 = (1..=5).product();
    println!("{} {}", p, q);
    println!("{} {} {}", (1..=5).product::<i64>(), (1..=20).product::<u64>(), (1..6).product::<u128>());
    println!("{} {} {}", (1..=5).sum::<u64>(), (1..=5).sum::<i64>(), (1..=5).sum::<i128>());
    let x: u64 = (1..=5).map(|x| x * 2).sum();
    let r = 1..=5;
    let y: usize = r.product();
    println!("{} {} {}", x, y, vec![1, 2, 3].into_iter().product::<u64>());
    println!("{} {}", vec![1u64, 2].iter().sum::<u64>(), vec![3u64, 4].iter().product::<u64>());
    println!("{} {}", [1, 2, 3].iter().sum::<u64>(), [1, 2, 3, 4].iter().product::<u64>());
}
"#),
        "120\n120 120\n120 2432902008176640000 120\n15 15 15\n30 120 6\n3 12\n6 24\n"
    );
}

/// `{:?}` and `{:#?}` of a `Mutex` and an `RwLock` while a guard is held.
#[test]
fn debug_of_locked_mutex_and_rwlock() {
    assert_eq!(
        run(r#"
use std::sync::{Mutex, RwLock};
fn main() {
    let m = Mutex::new(5);
    let g = m.lock().unwrap();
    println!("{:?}", m);
    println!("{:#?}", m);
    let r = RwLock::new(6);
    let w = r.write().unwrap();
    println!("{:?}", r);
    println!("{:#?}", r);
    drop(w);
    drop(g);
}
"#),
        "Mutex { data: \"<locked>\", poisoned: false, .. }\nMutex {\n    data: \"<locked>\",\n    poisoned: false,\n    ..\n}\nRwLock { data: <locked>, poisoned: false, .. }\nRwLock {\n    data: <locked>,\n    poisoned: false,\n    ..\n}\n"
    );
}

/// `{:#?}` of the collections and of what prints as the value it holds
/// (`Rc`, `Cow`, a `Mutex`'s data, a range's ends), alone and in a
/// `#[derive(Debug)]` type: broken over lines as Rust does.
#[test]
fn pretty_debug_of_collections_and_wrappers() {
    assert_eq!(
        run(r#"
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{Mutex, RwLock};
#[derive(Debug)]
struct S {
    m: BTreeMap<i32, Vec<i32>>,
    h: HashMap<&'static str, (i32, bool)>,
    e: BTreeSet<i32>,
    q: VecDeque<i32>,
    r: Rc<Vec<i32>>,
    l: Mutex<Option<i32>>,
    c: Cow<'static, str>,
    g: std::ops::Range<i32>,
}
fn main() {
    let s: BTreeSet<i32> = [2, 1].into_iter().collect();
    println!("{:#?}", s);
    println!("{:#?}", VecDeque::from(vec![1]));
    println!("{:#?}", HashMap::from([(1, 2)]));
    println!("{:#?}", HashSet::from([1]));
    println!("{:#?}", BinaryHeap::from(vec![3]));
    let empty: BTreeMap<i32, i32> = BTreeMap::new();
    println!("{:#?} {:?}", empty, s);
    let s = S {
        m: BTreeMap::from([(1, vec![2, 3]), (4, vec![])]),
        h: HashMap::from([("k", (1, true))]),
        e: BTreeSet::new(),
        q: VecDeque::from(vec![5]),
        r: Rc::new(vec![6]),
        l: Mutex::new(Some(7)),
        c: Cow::Borrowed("c"),
        g: 0..2,
    };
    println!("{:#?}", s);
    println!("{:?}", s);
    println!("{:#?}", vec![RwLock::new(1..=2)]);
}
"#),
        "{\n    1,\n    2,\n}\n[\n    1,\n]\n{\n    1: 2,\n}\n{\n    1,\n}\n[\n    3,\n]\n{} {1, 2}\nS {\n    m: {\n        1: [\n            2,\n            3,\n        ],\n        4: [],\n    },\n    h: {\n        \"k\": (\n            1,\n            true,\n        ),\n    },\n    e: {},\n    q: [\n        5,\n    ],\n    r: [\n        6,\n    ],\n    l: Mutex {\n        data: Some(\n            7,\n        ),\n        poisoned: false,\n        ..\n    },\n    c: \"c\",\n    g: 0..2,\n}\nS { m: {1: [2, 3], 4: []}, h: {\"k\": (1, true)}, e: {}, q: [5], r: [6], l: Mutex { data: Some(7), poisoned: false, .. }, c: \"c\", g: 0..2 }\n[\n    RwLock {\n        data: 1..=2,\n        poisoned: false,\n        ..\n    },\n]\n"
    );
}

/// In a block with a `use` (a module of its own for the resolver),
/// `self::` and `super::` start from the module around it, as in Rust;
/// before, `self::s::two()` there was "cannot find `s`".
#[test]
fn self_and_super_in_a_block_with_a_use() {
    let src = "mod s {\n    pub fn one() -> i32 { 1 }\n    pub fn two() -> i32 { 2 }\n    \
        pub mod inner {\n        pub fn ten() -> i32 {\n            use super::one;\n            \
        one() + self::nine() + super::two() * 0 + 0\n        }\n        \
        pub fn nine() -> i32 { 9 }\n    }\n}\n\
        fn main() {\n    use s::one;\n    let a = one() + self::s::two() + crate::s::one();\n    {\n        \
        use s::inner::ten;\n        println!(\"{} {}\", a, ten() + self::s::inner::nine());\n    }\n}\n";
    assert_eq!(run(src), "4 19\n");
}

/// `Option::as_deref_mut` on a `Box` and a `Vec` (`DerefMut`'s
/// `Self::Target` is `Deref`'s).
#[test]
fn as_deref_mut_on_boxes_and_vecs() {
    let src = r#"#[derive(Debug)]
struct Node { v: i32 }
fn main() {
    let mut b: Option<Box<i32>> = Some(Box::new(3));
    if let Some(x) = b.as_deref_mut() { *x += 1; }
    let mut n: Option<Box<Node>> = Some(Box::new(Node { v: 1 }));
    n.as_deref_mut().unwrap().v = 7;
    let mut v: Option<Vec<i32>> = Some(vec![1, 2]);
    v.as_deref_mut().unwrap()[0] = 9;
    println!("{:?} {:?} {:?}", b, n, v);
}
"#;
    assert_eq!(run(src), "Some(4) Some(Node { v: 7 }) Some([9, 2])\n");
}

/// A linked list walked with `as_deref_mut()?` and `as_mut().unwrap()`.
#[test]
fn linked_list_through_as_deref_mut() {
    let src = r#"#[derive(Debug)] struct Node { v: i32, next: Option<Box<Node>> }
fn push_back(head: &mut Option<Box<Node>>, v: i32) {
    let mut cur = head;
    while let Some(n) = cur { cur = &mut n.next; }
    *cur = Some(Box::new(Node { v, next: None }));
}
fn last(head: &mut Option<Box<Node>>) -> Option<&mut Node> {
    let mut cur = head.as_deref_mut()?;
    while cur.next.is_some() { cur = cur.next.as_deref_mut().unwrap(); }
    Some(cur)
}
fn insert_sorted(head: &mut Option<Box<Node>>, v: i32) {
    let mut cur = head;
    while cur.as_ref().map_or(false, |n| n.v < v) { cur = &mut cur.as_mut().unwrap().next; }
    let rest = cur.take();
    *cur = Some(Box::new(Node { v, next: rest }));
}
fn main() {
    let mut h = None;
    for x in [3, 1, 2] { push_back(&mut h, x); }
    last(&mut h).unwrap().v = 9;
    insert_sorted(&mut h, 2);
    let mut c = h.as_ref(); let mut o = vec![];
    while let Some(n) = c { o.push(n.v); c = n.next.as_ref(); }
    println!("{:?}", o);
}
"#;
    assert_eq!(run(src), "[2, 3, 1, 9]\n");
}

/// A closure's parameter types from an expected `&mut dyn FnMut(&mut
/// String)`, in a `let` and as an argument.
#[test]
fn closure_params_from_an_expected_dyn_fn_mut() {
    let src = r#"fn main() {
    let mut s = String::new();
    let f: &mut dyn FnMut(&mut String) = &mut |s| s.push('x');
    f(&mut s);
    f(&mut s);
    let g: Box<dyn Fn(&str) -> usize> = Box::new(|t| t.len());
    println!("{} {}", s, g("abc"));
}
"#;
    assert_eq!(run(src), "xx 3\n");
}

/// `&mut |s| ..` passed as a `&mut dyn FnMut(&mut String)`.
#[test]
fn closure_as_mut_dyn_fn_mut_argument() {
    let src = r#"fn process(items: &mut Vec<String>, f: &mut dyn FnMut(&mut String)) { for i in items.iter_mut() { f(i); } }
fn modify<T: Clone>(v: &mut Vec<T>, i: usize) { let x = v[i].clone(); v.push(x); let y = v[0].clone(); v[i] = y; }
fn largest<T: PartialOrd>(v: &mut [T]) -> &mut T { let mut m = 0; for i in 1..v.len() { if v[i] > v[m] { m = i; } } &mut v[m] }
fn main() {
    let mut v = vec!["a".to_string(), "b".to_string()];
    let mut c = 0; process(&mut v, &mut |s| { s.push('!'); c += 1; });
    modify(&mut v, 1); *largest(&mut v) += "Z";
    let mut n = [3, 9, 2]; *largest(&mut n) = 0;
    println!("{:?} {} {:?}", v, c, n);
}
"#;
    assert_eq!(run(src), "[\"a!\", \"a!\", \"b!Z\"] 2 [3, 0, 2]\n");
}

/// `&mut Box<Node>` where a `&mut Node` is expected (let, argument,
/// assignment, field), and `push_str` through `&mut &mut String`.
#[test]
fn box_and_mut_ref_receivers_coerce() {
    let src = r#"struct Node { v: i32, next: Option<Box<Node>> }
fn bump(n: &mut Node) { n.v += 1; }
fn main() {
    let mut node = Node { v: 1, next: Some(Box::new(Node { v: 2, next: None })) };
    let r: &mut Node = node.next.as_mut().unwrap();
    r.v += 10;
    bump(node.next.as_mut().unwrap());
    let mut cur: &mut Node = &mut node;
    cur = cur.next.as_mut().unwrap();
    cur.v += 100;
    println!("{} {}", node.v, node.next.as_ref().unwrap().v);
}
"#;
    assert_eq!(run(src), "1 113\n");
}

/// More of the same: a struct field, a returned `&mut Node`, an
/// assignment after a typed `let`, and `&mut &mut String` receivers.
#[test]
fn box_and_mut_ref_receivers_coerce_more() {
    let src = r##"struct Node { v: i32, next: Option<Box<Node>> }
struct W<'a> { n: &'a mut Node }
fn get(o: &mut Option<Box<Node>>) -> &mut Node { o.as_mut().unwrap() }
fn main() {
    let mut node = Node { v: 1, next: Some(Box::new(Node { v: 2, next: None })) };
    { let w = W { n: node.next.as_mut().unwrap() }; w.n.v += 1; }
    get(&mut node.next).v += 5;
    let x: &mut Node;
    x = node.next.as_mut().unwrap();
    x.v += 1;
    let mut a = String::from("a");
    let mut b = String::from("b");
    let mut v: Vec<&mut String> = vec![&mut a, &mut b];
    for s in &mut v { s.push_str("!"); }
    let m = &mut v[0];
    m.push_str("?");
    (&mut v[1]).push_str("#");
    fn add(s: &mut &mut String) { s.push_str("+"); }
    add(&mut v[0]);
    println!("{} {} {}", node.next.as_ref().unwrap().v, a, b);
}
"##;
    assert_eq!(run(src), "9 a!?+ b!#\n");
}

/// `chunks` and `chunks_mut` from the back (`rev`, `next_back`) and their
/// `len()`, and `vec![&s; 3]` as a `Vec<&str>`.
#[test]
fn chunks_from_the_back_and_vec_repeat_coerces() {
    let src = r#"fn main() {
    let mut v = [1, 2, 3, 4, 5];
    for c in v.chunks_mut(2).rev() { c[0] += 10; }
    let mut it = v.chunks_mut(2);
    println!("{}", it.len());
    if let Some(last) = it.next_back() { last[0] = 0; }
    println!("{} {:?}", it.len(), it.next());
    let r: Vec<&[i32]> = v.chunks(2).rev().collect();
    println!("{:?} {} {}", r, v.chunks(2).len(), v.chunks(5).len());
    let mut w = [1, 2, 3, 4];
    for c in w.chunks_mut(2).rev() { c[1] = 0; }
    println!("{:?}", w);
    let s = String::from("hi");
    let rep: Vec<&str> = vec![&s; 3];
    let mut a = [7u8; 2];
    let one: Vec<&mut [u8]> = vec![&mut a];
    println!("{:?} {:?}", rep, one);
}
"#;
    assert_eq!(
        run(src),
        "3\n2 Some([11, 2])\n[[0], [13, 4], [11, 2]] 3 1\n[1, 0, 3, 0]\n[\"hi\", \"hi\", \"hi\"] [[7, 7]]\n"
    );
}

/// A `&[T; N]` never becomes a `&mut [T]` (rustc's E0308), in `vec!` or
/// a `let`.
#[test]
fn shared_array_ref_is_not_a_mut_slice() {
    for src in [
        "fn main() { let a = [1, 2]; let v: Vec<&mut [i32]> = vec![&a]; let _ = v; }",
        "fn main() { let b = [1, 2]; let w: &mut [i32] = &b; let _ = w; }",
    ] {
        let errors = errors(src);
        assert!(
            errors.iter().any(|e| e.contains("mismatched types")),
            "{src}\n{errors:?}"
        );
    }
}
