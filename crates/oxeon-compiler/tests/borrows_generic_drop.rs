//! Borrows a value keeps where the borrow checker once lost them: in a
//! value of a type parameter a bound can make from a borrow (`T:
//! From<&'a mut i32>`), behind a shared reference to a cell (`&Cell<Option<T>>`
//! can store a `&mut`), and in a value whose `drop` uses them (`impl Drop`),
//! until it's dropped. Each program is also Rust: the codes, the places named
//! and the output are rustc's.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// The types the programs use.
const TYPES: &str = r#"use std::cell::{Cell, RefCell};
struct H<'a>(&'a Vec<i32>);
impl Drop for H<'_> { fn drop(&mut self) { println!("drop {}", self.0.len()); } }
struct M<'a>(&'a mut Vec<i32>);
impl Drop for M<'_> { fn drop(&mut self) { self.0.push(9); } }
struct P<'a>(&'a Vec<i32>);
struct W<T>(T);
impl<T> Drop for W<T> { fn drop(&mut self) {} }
fn consume<T>(_t: T) {}
fn put<T>(c: &Cell<Option<T>>, t: T) { c.set(Some(t)); }
fn put_all<T>(c: &RefCell<Vec<T>>, t: T) { c.borrow_mut().push(t); }
"#;

fn source(src: &str) -> String {
    let main = if src.contains("fn main") {
        ""
    } else {
        "\nfn main() {}\n"
    };
    format!("{TYPES}\n{src}{main}")
}

/// The first error's code and the place its message names.
fn first_error(src: &str) -> Option<(String, String)> {
    let e = oxeon_compiler::compile(&source(src)).err()?;
    let d = e.into_iter().min_by_key(|d| d.span.start)?;
    let place = d.message.split('`').nth(1).unwrap_or_default().to_owned();
    Some((d.code.unwrap_or_default().to_string(), place))
}

/// What `main` prints; it compiles with nothing left out.
fn run(src: &str) -> Result<String, String> {
    let compiled = oxeon_compiler::compile(&source(src))
        .map_err(|e| format!("{:?}", e.iter().map(|d| &d.message).collect::<Vec<_>>()))?;
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .filter(|m| m.contains("compiled"))
        .collect();
    if !notes.is_empty() {
        return Err(format!("{notes:?}"));
    }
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
    Ok(out)
}

/// What rustc refuses: (what it shows, code, the place named, program).
const REFUSED: &[(&str, &str, &str, &str)] = &[
    // A type parameter a bound makes from a borrow holds it.
    (
        "a_closure_bound_gives_a_parameter_type",
        "E0499",
        "*v",
        r#"fn f<'a, T, F: FnOnce(&'a mut i32) -> T>(v: &'a mut Vec<i32>, g: F) -> T { let t = g(&mut v[0]); v.clear(); t }"#,
    ),
    (
        "a_parameter_type_extended_with_borrows",
        "E0499",
        "*v",
        r#"fn f<'a, T: Default + Extend<&'a mut i32>>(v: &'a mut Vec<i32>) -> T { let mut t = T::default(); t.extend(v.iter_mut()); v.clear(); t }"#,
    ),
    (
        "a_parameter_type_from_a_borrow",
        "E0499",
        "*v",
        r#"fn f<'a, T: From<&'a mut i32>>(v: &'a mut Vec<i32>) -> T { let r = &mut v[0]; let t = T::from(r); v.clear(); t }"#,
    ),
    (
        "a_parameter_type_from_a_borrow_in_where",
        "E0502",
        "*v",
        r#"fn f<'a, T>(v: &'a mut Vec<i32>) -> T where T: From<&'a i32> { let t = T::from(&v[0]); v.push(1); t }"#,
    ),
    // A shared reference to a cell can store what's passed beside it.
    (
        "a_borrow_stored_in_a_cell",
        "E0499",
        "v",
        r#"fn main() { let mut v = vec![1]; let c: Cell<Option<&mut Vec<i32>>> = Cell::new(None); put(&c, &mut v); v.push(2); let r = c.take().unwrap(); r.push(3); }"#,
    ),
    (
        "a_borrow_stored_in_a_refcell",
        "E0499",
        "v",
        r#"fn main() { let mut v = vec![1]; let c: RefCell<Vec<&mut Vec<i32>>> = RefCell::new(vec![]); put_all(&c, &mut v); v.push(2); c.borrow_mut()[0].push(3); }"#,
    ),
    (
        "a_borrow_behind_mut_stored_in_a_cell",
        "E0499",
        "*v",
        r#"fn f<'a>(c: &Cell<Option<&'a mut i32>>, v: &'a mut Vec<i32>) { put(c, &mut v[0]); v.clear(); }"#,
    ),
    // A value whose `drop` uses its borrows holds them until it's dropped.
    (
        "a_drop_uses_a_shared_borrow",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let h = H(&v); v.push(2); println!("x"); }"#,
    ),
    (
        "a_drop_uses_a_mut_borrow",
        "E0499",
        "v",
        r#"fn main() { let mut v = vec![1]; let h = M(&mut v); v.push(2); println!("x"); }"#,
    ),
    (
        "a_drop_uses_a_reborrow",
        "E0502",
        "*r",
        r#"fn main() { let mut v = vec![1]; let r = &mut v; let h = H(&*r); r.push(2); println!("x"); }"#,
    ),
    (
        "an_overwrite_drops_the_old_value",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let w = vec![2]; let mut h = H(&v); println!("{}", h.0.len()); v.push(2); h = H(&w); println!("x"); }"#,
    ),
    (
        "a_vec_drops_what_it_holds",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let hs = vec![H(&v)]; v.push(2); println!("x"); }"#,
    ),
    (
        "an_option_drops_what_it_holds",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let h = Some(H(&v)); v.push(2); println!("x"); }"#,
    ),
    (
        "an_option_emptied_is_still_dropped",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let mut o = Some(H(&v)); if let Some(h) = o.take() { drop(h); } v.push(7); }"#,
    ),
    (
        "a_generic_drop_uses_its_argument",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let w = W(&v); v.push(2); println!("x"); }"#,
    ),
    (
        "a_box_in_a_tuple_drops_what_it_holds",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let h = (Box::new(H(&v)), 1); v.push(2); println!("x"); }"#,
    ),
    // What's stored through a reference parameter outlives the function.
    (
        "a_borrow_stored_behind_a_parameter",
        "E0499",
        "*v",
        r#"fn f<'a>(v: &'a mut Vec<i32>, t: &mut Vec<&'a mut i32>) { t.extend(v.iter_mut()); v.clear(); }"#,
    ),
    (
        "a_borrow_put_through_a_bound",
        "E0499",
        "*v",
        r#"trait Put<A> { fn put(&mut self, a: A); }
fn f<'a, T: Put<&'a mut i32>>(v: &'a mut Vec<i32>, t: &mut T) { t.put(&mut v[0]); v.clear(); }"#,
    ),
];

#[test]
fn what_rustc_refuses_is_refused() {
    let mut wrong = Vec::new();
    for (name, code, place, src) in REFUSED {
        let got = first_error(src);
        if got.as_ref() != Some(&(code.to_string(), place.to_string())) {
            wrong.push(format!("{name}: want {code} `{place}`, got {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What rustc accepts: (what it shows, program, what it prints).
const ACCEPTED: &[(&str, &str, &str)] = &[
    (
        "a_closure_bound_with_its_own_lifetime",
        r#"fn f<T, F: FnOnce(&mut i32) -> T>(v: &mut Vec<i32>, g: F) -> T { let t = g(&mut v[0]); v.clear(); t }
fn main() { let mut v = vec![1, 2]; let n = f(&mut v, |x| { *x += 1; *x }); println!("{n} {v:?}"); }"#,
        "2 []\n",
    ),
    (
        "a_parameter_type_extended_with_values",
        r#"fn f<T: Default + Extend<i32>>(v: &mut Vec<i32>) -> T { let mut t = T::default(); t.extend(v.iter().copied()); v.clear(); t }
fn main() { let mut v = vec![1, 2]; let t: Vec<i32> = f(&mut v); println!("{t:?} {v:?}"); }"#,
        "[1, 2] []\n",
    ),
    (
        "a_parameter_type_from_a_value",
        r#"fn f<T: From<i32>>(v: &mut Vec<i32>) -> T { let r = &mut v[0]; let t = T::from(*r); v.clear(); t }
fn main() { let mut v = vec![1, 2]; let t: i64 = f(&mut v); println!("{t} {v:?}"); }"#,
        "1 []\n",
    ),
    (
        "generic_options_and_adapters",
        r#"fn f<T: Clone>(v: &mut Vec<T>) -> Option<T> { let x = v.first().cloned(); v.clear(); x }
fn g<T, U, F: FnMut(&T) -> U>(v: &mut Vec<T>, f: F) -> Vec<U> { let out: Vec<U> = v.iter().map(f).collect(); v.clear(); out }
fn main() { let mut v = vec![1, 2]; let x = f(&mut v); let mut w = vec![3]; let y = g(&mut w, |x| x + 1); println!("{x:?} {v:?} {y:?} {w:?}"); }"#,
        "Some(1) [] [4] []\n",
    ),
    (
        "cells_of_values_beside_a_mut",
        r#"fn set(c: &Cell<i32>, s: &RefCell<String>, v: &mut Vec<i32>) { c.set(v.len() as i32); s.borrow_mut().push('x'); v.push(1); }
fn main() { let mut v = vec![1]; let c = Cell::new(0); let s = RefCell::new(String::new()); set(&c, &s, &mut v); v.push(2); set(&c, &s, &mut v); println!("{} {} {:?}", c.get(), s.borrow(), v); }"#,
        "3 xx [1, 1, 2, 1]\n",
    ),
    (
        "a_refcell_of_values",
        r#"fn main() { let mut v = vec![1]; let c: RefCell<Vec<i32>> = RefCell::new(vec![]); put_all(&c, v.len() as i32); v.push(2); put_all(&c, v[0]); println!("{:?} {:?}", c.borrow(), v); }"#,
        "[1, 1] [1, 2]\n",
    ),
    (
        "a_cell_of_a_length",
        r#"fn f(c: &Cell<Option<usize>>, v: &mut Vec<i32>) { put(c, v.len()); v.clear(); }
fn main() { let c = Cell::new(None); let mut v = vec![1]; f(&c, &mut v); println!("{:?} {:?}", c.get(), v); }"#,
        "Some(1) []\n",
    ),
    (
        "dropped_before_the_change",
        r#"fn main() { let mut v = vec![1]; let h = H(&v); drop(h); v.push(2); println!("{:?}", v); }"#,
        "drop 1\n[1, 2]\n",
    ),
    (
        "references_in_collections_dangle_at_drop",
        r#"fn main() { let mut v = vec![1]; let x: Vec<&i32> = vec![&v[0]]; println!("{}", x[0]); v.push(2); let o = Some(&v); println!("{:?}", o); v.push(3); println!("{:?}", v); }"#,
        "1\nSome([1, 2])\n[1, 2, 3]\n",
    ),
    (
        "holders_without_drop",
        r#"fn main() { let mut v = vec![1]; let p = P(&v); println!("{}", p.0.len()); v.push(2); let b = Box::new(&v); println!("{}", b.len()); v.push(3); let t = (vec![&v], Some(&v), Box::new(Some(&v))); println!("{}", t.0.len()); v.push(4); println!("{:?}", v); }"#,
        "1\n2\n1\n[1, 2, 3, 4]\n",
    ),
    (
        "moved_out_before_the_change",
        r#"fn main() { let mut v = vec![1]; let h = H(&v); consume(h); v.push(2); let m = M(&mut v); consume(m); v.push(3); println!("{:?}", v); }"#,
        "drop 1\n[1, 2, 9, 3]\n",
    ),
    (
        "guards_held_beside_other_data",
        r#"fn main() { let mut v = vec![1]; let c = RefCell::new(vec![0]); let mut g = c.borrow_mut(); g.push(1); v.push(2); let m = std::sync::Mutex::new(1); let mut k = m.lock().unwrap(); *k += 1; v.push(3); println!("{:?} {}", v, g.len()); }"#,
        "[1, 2, 3] 2\n",
    ),
    (
        "dropped_at_the_end_of_a_block",
        r#"fn main() { let mut v = vec![1]; { let h = H(&v); println!("{}", h.0.len()); } v.push(2); let w = vec![5]; let mut h = H(&w); h = H(&w); println!("{}", h.0.len()); v.push(3); println!("{:?}", v); }"#,
        "1\ndrop 1\ndrop 1\n1\n[1, 2, 3]\ndrop 1\n",
    ),
    (
        "dropped_in_each_turn_of_a_loop",
        r#"fn main() { let mut v = vec![1]; for i in 0..3 { let h = H(&v); println!("{}", h.0.len()); drop(h); v.push(i); } println!("{:?}", v); }"#,
        "1\ndrop 1\n2\ndrop 2\n3\ndrop 3\n[1, 0, 1, 2]\n",
    ),
    (
        "drops_holding_no_borrow",
        r#"fn main() { let mut v = vec![1]; let x = vec![W(1)]; v.push(2); let o: Option<W<&i32>> = None; v.push(3); println!("{:?} {}", v, x.len()); }"#,
        "[1, 2, 3] 1\n",
    ),
    (
        "values_stored_behind_parameters",
        r#"fn fill(out: &mut Vec<String>, v: &mut Vec<i32>) { for x in v.iter() { out.push(x.to_string()); } v.clear(); }
struct Parser<'a> { src: &'a str, pos: usize, names: Vec<&'a str>, buf: Vec<i32> }
impl<'a> Parser<'a> {
    fn step(&mut self) { let tok = &self.src[self.pos..self.pos + 1]; self.names.push(tok); let b = &mut self.buf; b.push(1); self.pos += 1; self.buf.clear(); }
}
fn main() { let mut out = vec![]; let mut v = vec![1, 2]; fill(&mut out, &mut v); let mut p = Parser { src: "abc", pos: 0, names: vec![], buf: vec![] }; p.step(); p.step(); println!("{:?} {:?} {:?} {}", out, v, p.names, p.buf.len()); }"#,
        "[\"1\", \"2\"] [] [\"a\", \"b\"] 0\n",
    ),
];

#[test]
fn what_rustc_accepts_is_accepted() {
    let mut wrong = Vec::new();
    for (name, src, want) in ACCEPTED {
        match run(src) {
            Ok(out) if out == *want => {}
            Ok(out) => wrong.push(format!("{name}: printed {out:?}, want {want:?}")),
            Err(e) => wrong.push(format!("{name}: {e}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
