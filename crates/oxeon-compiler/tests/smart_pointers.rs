//! `Deref` and `DerefMut`, and the smart pointers built on them: `Rc`,
//! `Cell` and `RefCell`, as Rust's.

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

/// `#[derive(Clone)]` clones an `Rc` or `Arc` field with its own `clone`
/// (one more owner), not by copying its address: the copy wasn't counted,
/// so the value was freed while the clone still pointed to it.
#[test]
fn derived_clone_counts_rc_and_arc_fields() {
    let out = run(r#"
use std::rc::Rc;
use std::sync::Arc;
#[derive(Clone)]
struct S { r: Rc<i32>, a: Arc<String>, n: u8 }
fn main() {
    let s = S { r: Rc::new(1), a: Arc::new(String::from("x")), n: 7 };
    let t = s.clone();
    println!("{} {} {}", Rc::strong_count(&t.r), Arc::strong_count(&t.a), t.n);
    drop(s);
    println!("{} {} {}", Rc::strong_count(&t.r), t.a, t.r);
}
"#);
    assert_eq!(out, "2 2 7\n1 x 1\n");
}

/// `*x` through `Deref` and `DerefMut`, and methods through a chain of them (a type to `String` to `str`), with a generic `Debug` that dereferences.
#[test]
fn deref_and_deref_mut() {
    let out = run(r#"
use std::ops::{Deref, DerefMut};
struct W { v: i32 }
impl Deref for W { type Target = i32; fn deref(&self) -> &i32 { &self.v } }
impl DerefMut for W { fn deref_mut(&mut self) -> &mut i32 { &mut self.v } }
struct G { s: String }
impl Deref for G { type Target = String; fn deref(&self) -> &String { &self.s } }
fn main() {
    let mut w = W { v: 1 };
    *w += 2;
    let g = G { s: String::from("hey") };
    println!("{} {} {}", *w, g.len(), g.to_uppercase());
}
"#);
    assert_eq!(out, "3 3 HEY\n");
}

/// `&**self` in a generic impl, through the type's own `Deref`.
#[test]
fn generic_deref_in_fmt() {
    let out = run(r#"
use std::fmt;
use std::ops::Deref;
struct W<T> { v: T }
impl<T> Deref for W<T> { type Target = T; fn deref(&self) -> &T { &self.v } }
impl<T: fmt::Debug> fmt::Debug for W<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { let v: &T = &**self; write!(f, "{:?}", v) }
}
fn main() { let w = W { v: vec![1] }; println!("{:?}", w); }
"#);
    assert_eq!(out, "[1]\n");
}

/// `Cell`; `RefCell`'s borrows, their guards printing as the value, and a temporary guard lasting to the end of its statement; `Rc` (shared, counted, dropping the value with the last one) and `Arc`; a conflicting borrow panics with Rust's message, where it was called.
/// Fields through a generic `Deref` bound (`t.v` for `t: &T`, `T:
/// Deref<Target = Node>`), whatever `T` turns out to be: a type of the
/// program's, a reference, a `Box` or an `Rc`; and `Deref` for references.
#[test]
fn fields_through_a_generic_deref_bound() {
    let out = run(r#"use std::ops::{Deref, DerefMut};
use std::rc::Rc;
struct Node { v: i32, name: String }
struct Wrap(Node);
impl Deref for Wrap { type Target = Node; fn deref(&self) -> &Node { &self.0 } }
impl DerefMut for Wrap { fn deref_mut(&mut self) -> &mut Node { &mut self.0 } }
fn show<T: Deref<Target = Node>>(t: &T) -> String { format!("{} {}", t.v, t.name.len()) }
fn get<T>(t: T) -> i32 where T: Deref<Target = Node> { t.v + t.deref().v }
fn bump<T: DerefMut<Target = Node>>(t: &mut T) { t.v += 1; t.name.push('!'); }
fn main() {
    let mut w = Wrap(Node { v: 3, name: "ab".into() });
    bump(&mut w);
    println!("{} {}", show(&w), w.name);
    println!("{}", get(&w.0));
    println!("{}", get(Box::new(Node { v: 5, name: String::new() })));
    println!("{}", get(Rc::new(Node { v: 7, name: String::new() })));
}
"#);
    assert_eq!(out, "4 3 ab!\n8\n10\n14\n");
}

#[test]
fn rc_cell_refcell() {
    let out = run(r#"
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
struct Noisy(i32);
impl Drop for Noisy { fn drop(&mut self) { println!("drop {}", self.0); } }
fn main() {
    let c = Cell::new(1);
    c.set(c.get() + 1);
    let r = RefCell::new(vec![1, 2]);
    r.borrow_mut().push(3);
    {
        let a = r.borrow();
        let b = r.borrow();
        println!("{} {} {:?}", c.get(), a.len() + b.len(), *a);
    }
    *r.borrow_mut() = vec![9];
    println!("{:?} {}", r.borrow(), r.try_borrow_mut().is_ok());
    let shared = Rc::new(RefCell::new(String::from("hi")));
    let other = Rc::clone(&shared);
    other.borrow_mut().push_str(" there");
    println!("{} {} {}", shared.borrow(), Rc::strong_count(&shared), Rc::ptr_eq(&shared, &other));
    let n = Rc::new(Noisy(5));
    let m = n.clone();
    drop(n);
    println!("still {}", m.0);
    drop(m);
    let a = Arc::new(3);
    println!("{}", *a + *a.clone());
    let guard = r.borrow_mut();
    let again = r.borrow();
    println!("{:?} {:?}", *guard, *again);
}
"#);
    assert_eq!(
        out,
        "2 6 [1, 2, 3]\n[9] false\nhi there 2 true\nstill 5\ndrop 5\n6\npanicked at 31:19: RefCell already mutably borrowed"
    );
}

/// `Weak`: `downgrade` and `upgrade`, the counts, `upgrade` giving `None`
/// once the last `Rc` is dropped (and the value dropped then, not when the
/// last `Weak` is), `Weak::new()`; `try_unwrap`, `into_inner` and
/// `make_mut`.
#[test]
fn weak_and_unwrapping() {
    let out = run(r#"
use std::rc::{Rc, Weak};
struct Noisy(i32);
impl Drop for Noisy { fn drop(&mut self) { println!("drop {}", self.0); } }
fn main() {
    let a = Rc::new(Noisy(1));
    let w = Rc::downgrade(&a);
    let w2 = w.clone();
    println!("{} {} {}", Rc::strong_count(&a), Rc::weak_count(&a), w.upgrade().map(|r| r.0).unwrap_or(0));
    drop(a);
    println!("{} {} {}", w.upgrade().is_none(), w2.strong_count(), w2.weak_count());
    let empty: Weak<i32> = Weak::new();
    println!("{}", empty.upgrade().is_none());
    let b = Rc::new(String::from("b"));
    let c = Rc::clone(&b);
    let b = Rc::try_unwrap(b).unwrap_err();
    drop(c);
    println!("{}", Rc::into_inner(b).unwrap());
    let mut d = Rc::new(vec![1]);
    let e = Rc::clone(&d);
    Rc::make_mut(&mut d).push(2);
    println!("{:?} {:?} {}", d, e, Rc::ptr_eq(&d, &e));
}
"#);
    assert_eq!(out, "1 2 1\ndrop 1\ntrue 0 0\ntrue\nb\n[1, 2] [1] false\n");
}

/// Through `Rc<RefCell<..>>`: a field changed by a `&mut self` method
/// (`deref_mut` on the guard, `deref` on the `Rc`), an element indexed
/// through the guard, and an assignment through `*rc.field.borrow_mut()`.
#[test]
fn fields_and_indexes_through_guards() {
    let out = run(r#"
use std::cell::RefCell;
use std::rc::Rc;
struct State { items: Vec<String>, best: RefCell<i32> }
fn main() {
    let s = Rc::new(RefCell::new(State { items: Vec::new(), best: RefCell::new(0) }));
    s.borrow_mut().items.push(String::from("a"));
    s.borrow_mut().items.push(String::from("b"));
    let v = Rc::new(RefCell::new(vec![10, 20]));
    v.borrow_mut()[1] += 5;
    *s.borrow().best.borrow_mut() = v.borrow()[1];
    println!("{} {} {}", s.borrow().items[1], v.borrow()[0], s.borrow().best.borrow());
}
"#);
    assert_eq!(out, "b 10 25\n");
}

/// `x.clone()` on a guard (`Ref`, `MutexGuard`) clones what it guards, as
/// Rust's method lookup goes through `Deref`.
#[test]
fn clone_through_a_guard() {
    assert_eq!(
        run(r#"use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq)]
struct Item { name: String, n: u32 }

fn main() {
    let cell = RefCell::new(String::from("abc"));
    let copy: String = cell.borrow().clone();
    let items = Rc::new(RefCell::new(vec![Item { name: String::from("x"), n: 1 }]));
    let snapshot: Vec<Item> = items.borrow().clone();
    items.borrow_mut().push(Item { name: String::from("y"), n: 2 });
    let m = Arc::new(Mutex::new(Item { name: String::from("m"), n: 3 }));
    let got: Item = m.lock().unwrap().clone();
    println!("{} {:?} {} {:?}", copy, snapshot, items.borrow().len(), got);
    println!("{}", *cell.borrow() == String::from("abc"));
    let lens: Vec<usize> = items.borrow().iter().map(|i| i.name.len()).collect();
    println!("{:?} {}", lens, cell.borrow().to_uppercase());
}
"#),
        r#"abc [Item { name: "x", n: 1 }] 2 Item { name: "m", n: 3 }
true
[1, 1] ABC
"#
    );
}

/// `Rc`, `Arc`, `Ref`, `RefMut` and the lock guards print as what they
/// point to, the placeholder passed on: `{:>10}`, `{:08.3}`, `{:+05}`,
/// `{:*<6}` and `{:#?}` (they were ignored). Also Rust, printing what
/// rustc's build prints.
#[test]
fn pointers_and_guards_format_as_their_value() {
    assert_eq!(
        run(r#"use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Debug, Clone)]
struct Tag {
    name: String,
    n: u8,
}
impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(&self.name)
    }
}

fn main() {
    let r = Rc::new(2.5f64);
    let a = Arc::new(String::from("arc"));
    println!("[{:08.3}] [{:>10}] [{:<6}] [{:^7}]", r, a, a, r);
    let v = Rc::new(vec![1, 2]);
    println!("{:?} {:#?}", v, v);
    let t = Rc::new(Tag { name: "tag".into(), n: 3 });
    println!("[{:>6}] [{:*<6}] {:?}", t, t, t);
    let shared = Rc::new(RefCell::new(Tag { name: "cell".into(), n: 4 }));
    println!("[{:>8}] [{:?}]", shared.borrow(), shared.borrow().n);
    shared.borrow_mut().n = 9;
    println!("[{:#?}]", shared.borrow_mut());
    let m = Arc::new(Mutex::new(-7i32));
    let l = RwLock::new(vec!["x"]);
    println!("[{:+05}] [{:?}]", m.lock().unwrap(), l.read().unwrap());
    println!("[{:>4}] [{:?}]", *m.lock().unwrap(), l.write().unwrap());
    let nested = Rc::new(Rc::new(5u8));
    println!("[{:>3}] [{:03}]", nested, nested);
}
"#),
        "[0002.500] [       arc] [arc   ] [  2.5  ]\n[1, 2] [\n    1,\n    2,\n]\n[   tag] [tag***] Tag { name: \"tag\", n: 3 }\n[    cell] [4]\n[Tag {\n    name: \"cell\",\n    n: 9,\n}]\n[-0007] [[\"x\"]]\n[  -7] [[\"x\"]]\n[  5] [005]\n"
    );
}

/// `std::borrow::Cow` of text and of slices: borrowed until `to_mut`
/// makes it owned, `into_owned`, `Deref` to `str`'s and slices' methods,
/// printing, `From`; and `ToOwned` (`[1, 2][..].to_owned()` is a `Vec`).
#[test]
fn cow() {
    let src = r#"use std::borrow::Cow;
fn normalize(s: &str) -> Cow<'_, str> { if s.contains(' ') { Cow::Owned(s.replace(' ', "_")) } else { Cow::Borrowed(s) } }
pub fn main() {
    let a = normalize("no_spaces");
    let b = normalize("has some spaces");
    println!("{} {} {} {}", a, b, matches!(a, Cow::Borrowed(_)), matches!(b, Cow::Owned(_)));
    let mut c = b.clone();
    c.to_mut().push('!');
    println!("{} {} {:?}", c, c.len(), a);
    let mut d = a.clone();
    d.to_mut().push_str("_x");
    println!("{} {}", d, a);
    let owned: String = d.into_owned();
    println!("{owned}");
    let e: Cow<str> = "lit".into();
    let f: Cow<str> = String::from("own").into();
    println!("{} {} {}", e.to_uppercase(), f.starts_with('o'), e.len() + f.len());
    more();
}
fn evens(v: &[i32]) -> Cow<'_, [i32]> { if v.iter().all(|x| x % 2 == 0) { Cow::Borrowed(v) } else { Cow::Owned(v.iter().map(|x| x / 2 * 2).collect()) } }
fn more() {
    use std::borrow::ToOwned;
    let a = [2, 4, 6];
    let b = [1, 2, 3];
    let (x, y) = (evens(&a), evens(&b));
    println!("{:?} {:?} {} {}", x, y, x.len(), y.iter().sum::<i32>());
    let mut z = x.clone();
    z.to_mut().push(8);
    println!("{:?} {:?}", z, x);
    let s: String = "abc".to_owned();
    let v: Vec<u8> = [1u8, 2][..].to_owned();
    let n: i32 = 5.to_owned();
    println!("{} {:?} {}", s, v, n);
    let c: Cow<[u8]> = Cow::from(vec![9u8]);
    println!("{:?}", c.into_owned());
}
"#;
    assert_eq!(
        run(src),
        "no_spaces has_some_spaces true true\nhas_some_spaces! 16 \"no_spaces\"\nno_spaces_x no_spaces\nno_spaces_x\nLIT true 6\n[2, 4, 6] [0, 2, 2] 3 4\n[2, 4, 6, 8] [2, 4, 6]\nabc [1, 2] 5\n[9]\n"
    );
}

/// Types that hold themselves, through a `Box` (`Add(Box<E>, Box<E>)`,
/// a list's `Option<Box<L>>`) or a `Vec` (`Tree { kids: Vec<Tree> }`),
/// with `#[derive(Debug, Clone, PartialEq, Eq, Hash)]`: printed, cloned,
/// compared and hashed call by call (the compiler overflowed its stack),
/// and `Box::new(5).clone()` (it read the wrong memory).
#[test]
fn types_that_hold_themselves() {
    let src = r#"use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum E { N(i64), Add(Box<E>, Box<E>), Neg(Box<E>) }

#[derive(Debug, Clone, PartialEq)]
struct L { v: i32, next: Option<Box<L>> }

#[derive(Debug, Clone, Default)]
struct Tree { val: u32, kids: Vec<Tree> }

fn eval(e: &E) -> i64 { match e { E::N(n) => *n, E::Add(a, b) => eval(a) + eval(b), E::Neg(a) => -eval(a) } }

pub fn main() {
    let e = E::Add(Box::new(E::N(1)), Box::new(E::Neg(Box::new(E::N(2)))));
    let f = e.clone();
    println!("{:?}", e);
    println!("{} {} {}", e == f, e == E::N(1), eval(&f));
    println!("{:#?}", E::Neg(Box::new(E::Add(Box::new(E::N(3)), Box::new(E::N(4))))));
    let l = L { v: 1, next: Some(Box::new(L { v: 2, next: Some(Box::new(L { v: 3, next: None })) })) };
    let m = l.clone();
    println!("{:?} {}", m, l == m);
    let mut set = HashSet::new();
    set.insert(e.clone());
    set.insert(f);
    set.insert(E::N(7));
    println!("{}", set.len());
    let t = Tree { val: 1, kids: vec![Tree { val: 2, kids: vec![] }, Tree { val: 3, kids: vec![Tree::default()] }] };
    let t2 = t.clone();
    println!("{:?}", t2);
    let b = Box::new(5);
    let c = b.clone();
    let s: Box<String> = Box::new("hi".to_string());
    println!("{} {} {:?} {}", b, c, s.clone(), *b == *c);
}
"#;
    assert_eq!(
        run(src),
        "Add(N(1), Neg(N(2)))\ntrue false -1\nNeg(\n    Add(\n        N(\n            3,\n        ),\n        N(\n            4,\n        ),\n    ),\n)\nL { v: 1, next: Some(L { v: 2, next: Some(L { v: 3, next: None }) }) } true\n2\nTree { val: 1, kids: [Tree { val: 2, kids: [] }, Tree { val: 3, kids: [Tree { val: 0, kids: [] }] }] }\n5 5 \"hi\" true\n"
    );
}

/// `{:#?}` of types that hold themselves, indented as Rust's, and
/// `#[derive(PartialOrd, Ord)]` through a box.
#[test]
fn types_that_hold_themselves_pretty_and_ordered() {
    let src = r#"#[derive(Debug, Clone, Default, PartialEq)]
struct Tree { val: u32, kids: Vec<Tree> }
#[derive(Debug)]
enum E { N(i64), Add(Box<E>, Box<E>) }
pub fn main() {
    let t = Tree { val: 1, kids: vec![Tree { val: 2, kids: vec![Tree { val: 4, kids: vec![] }] }, Tree::default()] };
    println!("{:#?}", t);
    println!("{:#?}", vec![E::Add(Box::new(E::N(1)), Box::new(E::Add(Box::new(E::N(2)), Box::new(E::N(3)))))]);
    let s = format!("{:?}", t);
    println!("{} {}", s.len(), t == t.clone());
}
"#;
    assert_eq!(
        run(src),
        "Tree {\n    val: 1,\n    kids: [\n        Tree {\n            val: 2,\n            kids: [\n                Tree {\n                    val: 4,\n                    kids: [],\n                },\n            ],\n        },\n        Tree {\n            val: 0,\n            kids: [],\n        },\n    ],\n}\n[\n    Add(\n        N(\n            1,\n        ),\n        Add(\n            N(\n                2,\n            ),\n            N(\n                3,\n            ),\n        ),\n    ),\n]\n102 true\n"
    );
}

/// Sorting values of an enum that holds itself through a box.
#[test]
fn types_that_hold_themselves_sorted() {
    let src = r#"#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum E { N(i64), Neg(Box<E>) }
pub fn main() {
    let a = E::Neg(Box::new(E::N(2)));
    let b = E::Neg(Box::new(E::N(3)));
    let mut v = vec![b, E::N(9), a];
    v.sort();
    println!("{:?} {}", v, E::N(1) < E::Neg(Box::new(E::N(0))));
}
"#;
    assert_eq!(run(src), "[N(9), Neg(N(2)), Neg(N(3))] true\n");
}

/// A slice's methods through `Deref<Target = [T]>` on a reference
/// (`r.len()` on a `&Row`, as Bevy's `children.len()` on a `&Children`):
/// the reference is followed before `deref`, as rustc does; the length
/// was read from the wrong place. And `make(2.5)` with `S: Into<Size>`
/// takes the one `From` impl for a float, `From<f32>`, as rustc does.
#[test]
fn slice_methods_through_deref_on_a_reference() {
    let out = run(r#"
use std::ops::Deref;
struct Row(Vec<i32>);
impl Deref for Row { type Target = [i32]; fn deref(&self) -> &[i32] { &self.0 } }
fn size(r: &Row) -> usize { r.len() }
struct Size(f32);
impl From<f32> for Size { fn from(v: f32) -> Size { Size(v) } }
fn make<S: Into<Size>>(s: S) -> Size { s.into() }
fn main() {
    let r = Row(vec![4, 5, 6]);
    let rr = &&r;
    println!("{} {} {} {:?}", size(&r), rr.len(), r.first().unwrap(), rr.iter().sum::<i32>());
    let s = make(2.5);
    println!("{}", s.0 * 2.0);
}
"#);
    // rustc's output.
    assert_eq!(out, "3 3 4 15\n5\n");
}
