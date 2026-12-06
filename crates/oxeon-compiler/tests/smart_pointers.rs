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
    println!("{:?} {}", r.borrow(), r.try_borrow_mut().is_some());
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
        "2 6 [1, 2, 3]\n[9] false\nhi there 2 true\nstill 5\ndrop 5\n6\npanicked at 31:17: already mutably borrowed: BorrowError"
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
