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
