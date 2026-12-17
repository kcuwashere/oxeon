//! Trait objects behind `Rc`, `Arc` and `RefCell` (Rust's `CoerceUnsized`),
//! and traits: supertraits met by blanket impls, a written `impl Copy`, an
//! `impl IntoIterator for &S`. Each program is also Rust, and prints what it
//! prints built by rustc.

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

/// `Rc<dyn Trait>`, `Rc<RefCell<dyn Trait>>`, `Arc<dyn Trait>` and
/// `Arc<Mutex<dyn Trait>>`: by `let`, `vec![]`, `as`, arguments, with the
/// counts shared with the concrete `Rc` and the values dropped once.
#[test]
fn rc_and_arc_of_dyn() {
    let src = r#"
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

trait Shape {
    fn area(&self) -> f64;
    fn name(&self) -> String {
        "shape".to_string()
    }
}

struct Square(f64);
struct Circle {
    r: f64,
    label: String,
}

impl Shape for Square {
    fn area(&self) -> f64 {
        self.0 * self.0
    }
}

impl Shape for Circle {
    fn area(&self) -> f64 {
        3.0 * self.r * self.r
    }
    fn name(&self) -> String {
        self.label.clone()
    }
}

impl Drop for Circle {
    fn drop(&mut self) {
        println!("drop {}", self.label);
    }
}

trait Counter {
    fn bump(&mut self) -> u32;
}

struct Clicks {
    n: u32,
    tag: u8,
}

impl Counter for Clicks {
    fn bump(&mut self) -> u32 {
        self.n += u32::from(self.tag);
        self.n
    }
}

fn total(shapes: &[Rc<dyn Shape>]) -> f64 {
    shapes.iter().map(|s| s.area()).sum()
}

fn describe(s: Rc<dyn Shape>) -> String {
    format!("{} {}", s.name(), s.area())
}

fn main() {
    let sq = Rc::new(Square(2.0));
    let a: Rc<dyn Shape> = sq.clone();
    let b: Rc<dyn Shape> = Rc::new(Circle { r: 1.0, label: "c1".to_string() });
    println!("{} {}", a.area(), b.name());
    println!("strong {}", Rc::strong_count(&sq));
    let list: Vec<Rc<dyn Shape>> = vec![a.clone(), b.clone(), sq.clone() as Rc<dyn Shape>];
    println!("total {}", total(&list));
    println!("{}", describe(sq.clone()));
    println!("strong {}", Rc::strong_count(&sq));
    drop(list);
    drop(b);
    println!("after drops");

    let c: Rc<RefCell<dyn Counter>> = Rc::new(RefCell::new(Clicks { n: 0, tag: 3 }));
    let concrete = Rc::new(RefCell::new(Clicks { n: 10, tag: 1 }));
    let d: Rc<RefCell<dyn Counter>> = concrete.clone();
    let first = c.borrow_mut().bump();
    println!("{} {}", first, c.borrow_mut().bump());
    println!("{}", d.borrow_mut().bump());
    println!("shared {}", concrete.borrow().n);
    let counters: Vec<Rc<RefCell<dyn Counter>>> = vec![c.clone(), d.clone()];
    for k in &counters {
        k.borrow_mut().bump();
    }
    let last = c.borrow_mut().bump();
    println!("{} {}", last, concrete.borrow().n);

    let s: Arc<dyn Shape> = Arc::new(Circle { r: 2.0, label: "c2".to_string() });
    let s2 = s.clone();
    println!("{} {}", s2.area(), Arc::strong_count(&s));
    let m: Arc<Mutex<dyn Counter>> = Arc::new(Mutex::new(Clicks { n: 5, tag: 2 }));
    println!("{}", m.lock().unwrap().bump());
    let boxed = Box::new(Square(3.0));
    let bd: Box<dyn Shape> = boxed;
    println!("{}", bd.area());
}
"#;
    assert_eq!(
        run(src),
        "4 c1\nstrong 2\ntotal 11\nshape 4\nstrong 4\ndrop c1\nafter drops\n3 6\n11\nshared 11\n12 12\n12 2\n7\n9\ndrop c2\n"
    );
}

/// `Rc<dyn Trait>` from `if` branches and a function's result, `ptr_eq`,
/// `size_of_val` through it, `Rc<dyn Display>` printed, and
/// `Arc<dyn Trait + Send + Sync>`.
#[test]
fn rc_of_dyn_returned_and_printed() {
    let src = r#"
use std::fmt::Display;
use std::rc::Rc;
use std::sync::Arc;

trait Named {
    fn name(&self) -> String;
}

struct Big {
    a: u64,
    b: u32,
}

impl Named for Big {
    fn name(&self) -> String {
        format!("big {} {}", self.a, self.b)
    }
}

fn pick(first: bool) -> Rc<dyn Named> {
    if first { Rc::new(Big { a: 1, b: 2 }) } else { Rc::new(Big { a: 3, b: 4 }) }
}

fn main() {
    let a = pick(true);
    let b = a.clone();
    println!("{} {}", a.name(), pick(false).name());
    println!("{} {}", Rc::ptr_eq(&a, &b), std::mem::size_of_val(&*a));
    let d: Rc<dyn Display> = Rc::new(42u8);
    println!("{} {}", d, d.to_string().len());
    let shared: Arc<dyn Named + Send + Sync> = Arc::new(Big { a: 5, b: 6 });
    let other = Arc::clone(&shared);
    drop(shared);
    println!("{} {}", other.name(), Arc::strong_count(&other));
}
"#;
    assert_eq!(run(src), "big 1 2 big 3 4\ntrue 16\n42 2\nbig 5 6 1\n");
}

/// A number whose type is still open becomes the `dyn`'s value with its
/// default type (`i32`, `f64`).
#[test]
fn rc_of_dyn_from_a_literal() {
    let src = r#"
use std::fmt::{Debug, Display};
use std::rc::Rc;
fn main() {
    let a: Rc<dyn Display> = Rc::new(-300000);
    let f: Rc<dyn Debug> = Rc::new(1.5);
    println!("{a} {f:?} {}", std::mem::size_of_val(&*f));
}
"#;
    assert_eq!(run(src), "-300000 1.5 8\n");
}

/// A type that doesn't implement the trait can't become an `Rc<dyn Trait>`.
#[test]
fn rc_of_dyn_needs_the_trait() {
    let src = r#"
use std::rc::Rc;
trait O { fn n(&self) -> i32; }
struct L;
fn main() { let b: Rc<dyn O> = Rc::new(L); println!("{}", b.n()); }
"#;
    let errs = errors(src);
    assert!(
        errs.iter().any(|e| e.contains("`L` doesn't implement `O`")),
        "{errs:?}"
    );
}

/// `trait C: Any`, met by `impl<T: 'static> Any for T`.
#[test]
fn supertrait_any() {
    let src = r#"
use std::any::Any;
trait C: Any { fn as_any(&self) -> &dyn Any; }
struct H(i32);
impl C for H { fn as_any(&self) -> &dyn Any { self } }
fn main() { let b: Box<dyn C> = Box::new(H(4)); println!("{:?}", b.as_any().downcast_ref::<H>().map(|h| h.0)); }
"#;
    assert_eq!(run(src), "Some(4)\n");
}

/// `trait C: Debug` implemented for `Vec<T: Debug>`, whose `Debug` is the
/// compiler's.
#[test]
fn supertrait_met_by_a_generic_impl() {
    let src = r#"
use std::fmt::Debug;
trait C: Debug { fn n(&self) -> usize; }
impl<T: Debug> C for Vec<T> { fn n(&self) -> usize { self.len() } }
fn main() { let b: Box<dyn C> = Box::new(vec![1u8]); println!("{:?} {}", b, b.n()); }
"#;
    assert_eq!(run(src), "[1] 1\n");
}

/// `impl<T> Copy for Id<T> {}`, written out: copied whatever `T` is.
#[test]
fn written_copy_impl() {
    let src = r#"
use std::marker::PhantomData;
struct Id<T> { raw: u32, _p: PhantomData<T> }
impl<T> Clone for Id<T> { fn clone(&self) -> Self { Id { raw: self.raw, _p: PhantomData } } } impl<T> Copy for Id<T> {}
struct Ent;
fn main() { let id: Id<Ent> = Id { raw: 7, _p: PhantomData }; let id2 = id; println!("{} {}", id.raw, id2.raw); }
"#;
    assert_eq!(run(src), "7 7\n");
}

/// `for x in &s` over an `impl IntoIterator for &S`, with `Self::IntoIter`.
#[test]
fn for_over_into_iterator_for_a_reference() {
    let src = r#"
struct S { v: Vec<i32> }
impl<'a> IntoIterator for &'a S { type Item = &'a i32; type IntoIter = std::slice::Iter<'a, i32>; fn into_iter(self) -> Self::IntoIter { self.v.iter() } }
fn main() { let s = S { v: vec![1, 2] }; for x in &s { print!("{x} "); } println!(); }
"#;
    assert_eq!(run(src), "1 2 \n");
}

/// A struct whose last parameter is `Sized` (`struct W<T>`) can't end in a
/// `dyn Trait`: rustc's E0277, not an `Rc<W<dyn Tr>>` laid out as `W<Foo>`.
#[test]
fn unsizing_needs_a_maybe_unsized_parameter() {
    let src = r#"
use std::rc::Rc;
trait Tr { fn n(&self) -> u8; }
struct Foo(u8);
impl Tr for Foo { fn n(&self) -> u8 { self.0 } }
struct W<T> { a: u8, v: T }
fn main() { let r: Rc<W<dyn Tr>> = Rc::new(W { a: 1, v: Foo(2) }); println!("{}", r.v.n() + r.a); }
"#;
    let errs = errors(src);
    assert!(
        errs.iter().any(
            |e| e == "the size for values of type `dyn Tr` cannot be known at compilation time"
        ),
        "{errs:?}"
    );
}

/// The same struct with `T: ?Sized` (by a bound, or a `where` clause)
/// unsizes, reading the value after the `u8` where it is.
#[test]
fn unsizing_through_a_maybe_unsized_parameter() {
    let src = r#"
use std::rc::Rc;
trait Tr { fn n(&self) -> u64; }
struct Foo(u64);
impl Tr for Foo { fn n(&self) -> u64 { self.0 } }
struct W<T: ?Sized> { a: u8, v: T }
struct V<T> where T: ?Sized { a: u8, v: T }
fn main() {
    let r: Rc<W<dyn Tr>> = Rc::new(W { a: 1, v: Foo(41) });
    let s: Rc<V<dyn Tr>> = Rc::new(V { a: 2, v: Foo(40) });
    println!("{} {}", r.v.n() + r.a as u64, s.v.n() + s.a as u64);
}
"#;
    assert_eq!(run(src), "42 42\n");
}

/// `__CoerceUnsized` is the library's own (code generation copies only a
/// pointer's first field).
#[test]
fn coerce_unsized_impl_outside_the_library() {
    let src = r#"
struct P<T: ?Sized> { n: u32, p: Box<T> }
impl<T: ?Sized> __CoerceUnsized for P<T> {}
fn main() {}
"#;
    let errs = errors(src);
    assert!(
        errs.iter()
            .any(|e| e == "use of unstable library feature `coerce_unsized`"),
        "{errs:?}"
    );
}

/// `impl Copy for S {}` with a `String` field: rustc's E0204.
#[test]
fn copy_impl_with_a_field_that_isnt_copy() {
    let src = r#"
#[derive(Clone)]
struct S { n: u8, v: String }
impl Copy for S {}
fn main() { let s = S { n: 1, v: String::new() }; let t = s; println!("{} {}", s.n, t.v); }
"#;
    let errs = errors(src);
    assert!(
        errs.iter()
            .any(|e| e == "the trait `Copy` cannot be implemented for this type"),
        "{errs:?}"
    );
}

/// `impl<T: Copy> Copy for P<T> {}`: its `T` field is `Copy`.
#[test]
fn copy_impl_with_a_bounded_parameter() {
    let src = r#"
#[derive(Clone)]
struct P<T> { a: T, b: T }
impl<T: Copy> Copy for P<T> {}
fn main() { let p = P { a: 1, b: 2 }; let q = p; println!("{} {}", p.a, q.b); }
"#;
    assert_eq!(run(src), "1 2\n");
}

/// `self: Box<Self>` methods: called on a `Box<dyn Trait>` through its
/// method table, and on a `Box<T>` with the box as the receiver.
#[test]
fn box_self_methods() {
    assert_eq!(
        run(
            r#"trait T { fn go(self: Box<Self>) -> i32; fn name(&self) -> String; }
struct A(i32);
struct D(String);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
impl T for A { fn go(self: Box<Self>) -> i32 { self.0 * 2 } fn name(&self) -> String { format!("A{}", self.0) } }
impl T for D { fn go(self: Box<Self>) -> i32 { println!("go {}", self.0); 7 } fn name(&self) -> String { self.0.clone() } }
fn run(v: Vec<Box<dyn T>>) -> i32 { let mut t = 0; for b in v { println!("{}", b.name()); t += b.go(); } t }
fn main() {
    let b: Box<dyn T> = Box::new(A(4)); println!("{}", b.go());
    let d: Box<dyn T> = Box::new(D("x".into())); println!("{}", d.go());
    println!("{}", run(vec![Box::new(A(1)), Box::new(D("y".into())), Box::new(A(5))]));
    println!("end");
}
"#
        ),
        "8\ngo x\ndrop x\n7\nA1\ny\ngo y\ndrop y\nA5\n19\nend\n"
    );
    assert_eq!(
        run(r#"trait T { fn go(self: Box<Self>) -> i32; }
impl T for i32 { fn go(self: Box<Self>) -> i32 { *self + 1 } }
struct D(String);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
impl T for D { fn go(self: Box<Self>) -> i32 { let s = *self; println!("go {}", s.0); 7 } }
fn main() { let b = Box::new(41); println!("{}", b.go()); let d = Box::new(D("a".into())); println!("{}", d.go()); println!("end"); }
"#),
        "42\ngo a\ndrop a\n7\nend\n"
    );
}

/// A `self: Box<Self>` method on a `Box<dyn Trait>` moves the box: a second
/// call is E0382, as rustc says, not a second drop.
#[test]
fn box_self_on_dyn_moves_the_box() {
    let codes = |src: &str| -> Vec<(String, String)> {
        oxeon_compiler::compile(src)
            .err()
            .expect("an error")
            .into_iter()
            .map(|d| (d.code.unwrap_or_default().to_string(), d.message))
            .collect()
    };
    let moved = vec![("E0382".to_string(), "use of moved value `b`".to_string())];
    assert_eq!(
        codes(
            r#"trait T { fn eat(self: Box<Self>); }
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
impl T for D { fn eat(self: Box<Self>) { println!("eat"); } }
fn main() { let b: Box<dyn T> = Box::new(D("x")); b.eat(); b.eat(); println!("end"); }
"#
        ),
        moved
    );
    assert_eq!(
        codes(
            r#"trait T { fn eat(self: Box<Self>); }
struct S;
impl T for S { fn eat(self: Box<Self>) {} }
fn main() { let b: Box<dyn T> = Box::new(S); b.eat(); b.eat(); }
"#
        ),
        moved
    );
    // Moved once, then by `let`, into a `Vec`: each value dropped once.
    assert_eq!(
        run(r#"struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
trait T { fn eat(self: Box<Self>) -> u32; }
impl T for D { fn eat(self: Box<Self>) -> u32 { 1 } }
fn main() {
    let b: Box<dyn T> = Box::new(D("x")); let c = b; let n = c.eat(); println!("{}", n);
    let v: Vec<Box<dyn T>> = vec![Box::new(D("p"))]; let x = v; for e in x { e.eat(); }
    println!("end");
}
"#),
        "drop x\n1\ndrop p\nend\n"
    );
}
