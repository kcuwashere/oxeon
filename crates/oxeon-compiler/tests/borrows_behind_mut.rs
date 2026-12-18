//! Borrows of places behind a `&mut` (`&mut self.v`, `&mut *r`, `r` passed
//! to a call) are loans, checked against other uses of those places as
//! borrows of a local are. Each program is also Rust: the codes, the places
//! named and the output are rustc's.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// The types the programs use.
const TYPES: &str = r#"use std::collections::HashMap;
struct T { k: i32, names: Vec<String> }
struct S { n: i32, v: Vec<i32>, t: T, b: Box<T>, o: Option<String>, m: HashMap<i32, String> }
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
fn run(src: &str) -> String {
    let compiled = match oxeon_compiler::compile(&source(src)) {
        Ok(c) => c,
        Err(e) => panic!("{e:#?}"),
    };
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .filter(|m| m.contains("compiled"))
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

/// What rustc refuses: (what it shows, code, the place named, program).
const REFUSED: &[(&str, &str, &str, &str)] = &[
    (
        "a_field_used_while_borrowed",
        "E0503",
        "s.n",
        r#"fn f(s: &mut S) { let r = &mut s.n; s.n += 1; *r += 1; }"#,
    ),
    (
        "a_field_assigned_while_borrowed",
        "E0506",
        "s.n",
        r#"fn f(s: &mut S) { let r = &mut s.n; s.n = 1; *r += 1; }"#,
    ),
    (
        "a_field_assigned_while_shared",
        "E0506",
        "s.n",
        r#"fn f(s: &mut S) -> i32 { let r = &s.n; s.n = 1; *r }"#,
    ),
    (
        "self_pushed_in_for_each",
        "E0500",
        "self.v",
        r#"impl S { fn f(&mut self) { self.v.iter().for_each(|i| self.v.push(*i)); } }"#,
    ),
    (
        "self_pushed_in_for",
        "E0502",
        "self.v",
        r#"impl S { fn f(&mut self) { for i in &self.v { self.v.push(*i); } } }"#,
    ),
    (
        "self_pushed_in_iter_for",
        "E0502",
        "self.v",
        r#"impl S { fn f(&mut self) { for i in self.v.iter() { self.v.push(*i); } } }"#,
    ),
    (
        "an_element_after_clear",
        "E0499",
        "s.v",
        r#"fn f(s: &mut S) { let a = &mut s.v[0]; s.v.clear(); *a = 1; }"#,
    ),
    (
        "a_shared_element_after_push",
        "E0502",
        "s.v",
        r#"fn f(s: &mut S) -> i32 { let a = &s.v[0]; s.v.push(1); *a }"#,
    ),
    (
        "retain_reading_the_vec",
        "E0502",
        "*v",
        r#"fn f(v: &mut Vec<usize>) { v.retain(|i| v.len() > *i); }"#,
    ),
    (
        "two_reborrows",
        "E0499",
        "*r",
        r#"fn f(r: &mut i32) { let a = &mut *r; let b = &mut *r; *a = 1; *b = 2; }"#,
    ),
    (
        "the_reference_used_while_reborrowed",
        "E0506",
        "*r",
        r#"fn f(r: &mut i32) { let a = &mut *r; *r = 3; *a = 1; }"#,
    ),
    (
        "nested_fields",
        "E0499",
        "s.t.names",
        r#"fn f(s: &mut S) { let a = &mut s.t.names; s.t.names.push(String::new()); a.clear(); }"#,
    ),
    (
        "the_whole_while_a_nested_field",
        "E0499",
        "s.t",
        r#"fn f(s: &mut S) { let a = &mut s.t.names; let t = &mut s.t; a.clear(); t.k = 1; }"#,
    ),
    (
        "a_nested_field_while_the_whole",
        "E0506",
        "s.t.k",
        r#"fn f(s: &mut S) { let t = &mut s.t; s.t.k = 2; t.k = 1; }"#,
    ),
    (
        "through_two_references",
        "E0499",
        "**r",
        r#"fn f(r: &mut &mut Vec<i32>) { let a = &mut r[0]; r.push(1); *a = 2; }"#,
    ),
    (
        "through_two_references_by_field",
        "E0506",
        "r.n",
        r#"fn f(r: &mut &mut S) { let a = &mut r.n; r.n = 4; *a = 2; }"#,
    ),
    (
        "through_a_box",
        "E0506",
        "s.b.k",
        r#"fn f(s: &mut S) { let a = &mut s.b.k; s.b.k = 1; *a = 2; }"#,
    ),
    (
        "a_box_replaced",
        "E0506",
        "s.b",
        r#"fn f(s: &mut S) -> i32 { let a = &s.b.k; s.b = Box::new(T { k: 1, names: vec![] }); *a }"#,
    ),
    (
        "in_a_loop",
        "E0499",
        "s.n",
        r#"fn f(s: &mut S) { let mut keep: Vec<&mut i32> = Vec::new(); for _ in 0..2 { keep.push(&mut s.n); } *keep[0] = 1; }"#,
    ),
    (
        "if_let_binding",
        "E0506",
        "s.o",
        r#"fn f(s: &mut S) { if let Some(x) = &mut s.o { s.o = None; x.push('a'); } }"#,
    ),
    (
        "if_let_shared_binding",
        "E0506",
        "s.o",
        r#"fn f(s: &mut S) { if let Some(x) = &s.o { s.o = None; println!("{x}"); } }"#,
    ),
    (
        "match_binding",
        "E0499",
        "s.o",
        r#"fn f(s: &mut S) { match &mut s.o { Some(x) => { s.o.take(); x.push('a'); } None => {} } }"#,
    ),
    (
        "match_ref_mut_binding",
        "E0499",
        "s.o",
        r#"fn f(s: &mut S) { match s.o { Some(ref mut x) => { s.o.take(); x.push('a'); } None => {} } }"#,
    ),
    (
        "an_iterator_over_a_change",
        "E0502",
        "s.v",
        r#"fn f(s: &mut S) -> usize { let it = s.v.iter(); s.v.push(1); it.count() }"#,
    ),
    (
        "an_adapter_over_a_change",
        "E0502",
        "s.v",
        r#"fn f(s: &mut S) -> i32 { let it = s.v.iter().map(|x| x + 1); s.v.clear(); it.sum() }"#,
    ),
    (
        "iter_mut_over_a_read",
        "E0502",
        "s.v",
        r#"fn f(s: &mut S) -> usize { let mut it = s.v.iter_mut(); let n = s.v.len(); *it.next().unwrap() = 1; n }"#,
    ),
    (
        "chars_over_a_change",
        "E0502",
        "s.t.names",
        r#"fn f(s: &mut S) { let mut c = s.t.names[0].chars(); s.t.names.clear(); c.next(); }"#,
    ),
    (
        "an_entry_over_a_use",
        "E0499",
        "s.m",
        r#"fn f(s: &mut S) { let e = s.m.entry(1).or_default(); s.m.clear(); e.push('a'); }"#,
    ),
    (
        "an_entry_itself_over_a_use",
        "E0499",
        "s.m",
        r#"fn f(s: &mut S) { let e = s.m.entry(1); s.m.remove(&2); e.or_default(); }"#,
    ),
    (
        "a_value_got_over_an_insert",
        "E0502",
        "s.m",
        r#"fn f(s: &mut S) { let g = s.m.get(&1); s.m.insert(2, String::new()); println!("{g:?}"); }"#,
    ),
    (
        "the_callers_returned_reference",
        "E0499",
        "self.v",
        r#"impl S { fn first(&mut self) -> &mut i32 { &mut self.v[0] } fn f(&mut self) { let a = self.first(); self.v.clear(); *a = 1; } }"#,
    ),
    (
        "the_callers_returned_reference_then_a_method",
        "E0499",
        "*self",
        r#"impl S { fn first(&mut self) -> &mut i32 { &mut self.v[0] } fn f(&mut self) { let a = self.first(); self.first(); *a = 1; } }"#,
    ),
    (
        "a_shared_getter_then_a_change",
        "E0502",
        "*self",
        r#"impl S { fn name(&self) -> &str { &self.t.names[0] } fn reset(&mut self) {} fn f(&mut self) { let a = self.name(); self.reset(); println!("{a}"); } }"#,
    ),
    (
        "a_shared_getter_then_a_field",
        "E0506",
        "self.n",
        r#"impl S { fn k(&self) -> &i32 { &self.t.k } fn f(&mut self) -> i32 { let a = self.k(); self.n = 2; *a } }"#,
    ),
    (
        "a_slice_over_a_push",
        "E0502",
        "s.v",
        r#"fn f(s: &mut S) -> i32 { let p = &s.v[1..]; s.v.push(1); p[0] }"#,
    ),
    (
        "split_halves_over_a_use",
        "E0499",
        "s.v",
        r#"fn f(s: &mut S) { let (a, b) = s.v.split_at_mut(1); s.v.push(1); a[0] = b[0]; }"#,
    ),
    (
        "passed_twice",
        "E0499",
        "*s",
        r#"fn two(a: &mut S, b: &mut S) { a.n = b.n; } fn f(s: &mut S) { two(s, s); }"#,
    ),
    (
        "passed_with_a_field",
        "E0499",
        "*s",
        r#"fn two(a: &mut i32, b: &mut S) { *a = b.n; } fn f(s: &mut S) { two(&mut s.n, s); }"#,
    ),
    (
        "a_vec_grown_with_its_element",
        "E0502",
        "*v",
        r#"fn f(v: &mut Vec<String>) { let a = &v[0]; v.push(String::new()); println!("{a}"); }"#,
    ),
    (
        "extended_from_itself",
        "E0502",
        "s.v",
        r#"fn f(s: &mut S) { s.v.extend(s.v.iter()); }"#,
    ),
    (
        "a_string_over_a_push",
        "E0502",
        "*s",
        r#"fn f(s: &mut String) -> usize { let a = s.as_str(); s.push('a'); a.len() }"#,
    ),
    (
        "a_struct_holding_it",
        "E0506",
        "s.n",
        r#"struct H<'a> { r: &'a mut i32 } fn f(s: &mut S) { let h = H { r: &mut s.n }; s.n = 2; *h.r = 1; }"#,
    ),
    (
        "stored_in_a_local_vec",
        "E0506",
        "s.n",
        r#"fn f(s: &mut S) { let mut v = Vec::new(); v.push(&mut s.n); s.n = 2; *v[0] = 1; }"#,
    ),
    (
        "stored_in_a_passed_vec",
        "E0506",
        "s.n",
        r#"fn f<'a>(s: &'a mut S, v: &mut Vec<&'a mut i32>) { v.push(&mut s.n); s.n = 2; *v[0] = 1; }"#,
    ),
    (
        "boxed",
        "E0505",
        "n",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(n: &mut N) -> i32 { let a = &mut n.next; let b = n; *a = None; b.k }"#,
    ),
    (
        "a_cursor_and_the_list",
        "E0506",
        "n.k",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(n: &mut N) { let mut c = &mut *n; while c.next.is_some() { c = c.next.as_mut().unwrap(); n.k = 1; } c.k = 2; }"#,
    ),
    (
        "a_variable_s_reference",
        "E0506",
        "*r",
        r#"fn f() { let mut x = 1; let mut r = &mut x; let p = &mut r; *r = 2; **p = 3; }"#,
    ),
    (
        "captured_by_a_closure",
        "E0506",
        "s.n",
        r#"fn f(s: &mut S) { let mut g = || s.n += 1; s.n = 3; g(); }"#,
    ),
    (
        "in_a_closure",
        "E0499",
        "s.v",
        r#"fn f(s: &mut S) { let mut g = || { let a = &mut s.v[0]; s.v.clear(); *a = 1; }; g(); }"#,
    ),
    (
        "peeked_over_next",
        "E0499",
        "*i",
        r#"fn f(i: &mut std::iter::Peekable<std::str::Chars>) -> char { let p = i.peek().unwrap(); i.next(); *p }"#,
    ),
    (
        "a_generic_getter_over_a_change",
        "E0502",
        "self.items",
        r#"struct Bag<T> { items: Vec<T> } impl<T: Clone> Bag<T> { fn first(&self) -> Option<&T> { self.items.first() } fn f(&mut self) -> Option<T> { let x = self.first(); self.items.clear(); x.cloned() } }"#,
    ),
    // A loan stored through `p` (`&mut c`, or `&mut &mut c`) is held by
    // everything `*p` outlives: `c` and the references to it.
    (
        "stored_through_a_reference_used_later",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let p = &mut c; p.push(&a); a += 1; println!("{}", p.len()); }"#,
    ),
    (
        "stored_through_a_reference_container_used_later",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let p = &mut c; p.push(&a); a += 1; println!("{}", c.len()); }"#,
    ),
    (
        "stored_through_a_mut_variable_reference",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut pp = &mut c; pp.push(&a); a += 1; println!("{}", pp.len()); }"#,
    ),
    (
        "stored_through_a_reference_to_a_reference",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut pp = &mut c; let ppp = &mut pp; ppp.push(&a); a += 1; println!("{}", ppp.len()); }"#,
    ),
    (
        "stored_through_a_reference_to_a_reference_container_used_later",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut pp = &mut c; let ppp = &mut pp; ppp.push(&a); a += 1; println!("{}", c.len()); }"#,
    ),
    (
        "stored_through_a_reference_after_another_container",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut o: Vec<&i32> = vec![]; o.push(&a); let p = &mut c; p.push(&a); drop(o); a += 1; println!("{}", p.len()); }"#,
    ),
    // What's stored through a `&mut` held in a struct, tuple or array, or
    // by a closure that captured it, is held as if stored through it.
    (
        "stored_by_a_closure_capturing_the_container",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut f = || { c.push(&a); }; f(); a += 1; println!("{}", c.len()); }"#,
    ),
    (
        "stored_by_a_closure_through_its_own_reference",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut f = || { let p = &mut c; p.push(&a); }; f(); a += 1; println!("{}", c.len()); }"#,
    ),
    (
        "stored_through_a_struct_field_used_later",
        "E0506",
        "a",
        r#"struct W<'a, 'b> { v: &'a mut Vec<&'b i32> } fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let w = W { v: &mut c }; w.v.push(&a); a += 1; println!("{}", w.v.len()); }"#,
    ),
    (
        "stored_through_a_struct_field_container_used_later",
        "E0506",
        "a",
        r#"struct W<'a, 'b> { v: &'a mut Vec<&'b i32> } fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; { let w = W { v: &mut c }; w.v.push(&a); } a += 1; println!("{}", c.len()); }"#,
    ),
    (
        "stored_through_an_array_element",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut arr = [&mut c]; arr[0].push(&a); a += 1; println!("{}", arr.len()); }"#,
    ),
    (
        "stored_through_a_tuple_field",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let p = &mut c; let t = (p, 1); t.0.push(&a); a += 1; println!("{}", t.0.len()); }"#,
    ),
    (
        "stored_through_a_tuple_field_container_used_later",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let t = (&mut c, 1); t.0.push(&a); a += 1; println!("{}", c.len()); }"#,
    ),
    // A reference to a value holding a borrow holds it while it's used.
    (
        "reference_to_a_container_used_later",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let c: Vec<&i32> = vec![&a]; let r = &c; a += 1; println!("{}", r.len()); }"#,
    ),
    (
        "mut_reference_to_a_container_used_later",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![&a]; let p = &mut c; p.clear(); a += 1; p.push(&b); println!("{}{}", p.len(), a); }"#,
    ),
    (
        "a_closure_passed_to_a_generic_fn_stores",
        "E0506",
        "a",
        r#"fn run<F: FnMut()>(mut f: F) { f(); f(); }
fn main() { let mut a = 5; let mut c: Vec<&i32> = vec![]; run(|| c.push(&a)); a += 1; println!("{:?} {}", c, a); }"#,
    ),
    (
        "a_closure_stored_then_passed_stores",
        "E0506",
        "a",
        r#"fn run<F: FnMut()>(mut f: F) { f(); }
fn main() { let mut a = 5; let mut c: Vec<&i32> = vec![]; let f = || c.push(&a); run(f); a += 1; println!("{:?} {}", c, a); }"#,
    ),
    (
        "a_closure_passed_by_mut_reference_stores",
        "E0506",
        "a",
        r#"fn run<F: FnMut()>(f: &mut F) { f(); }
fn main() { let mut a = 5; let mut c: Vec<&i32> = vec![]; let mut f = || c.push(&a); run(&mut f); a += 1; println!("{:?} {}", c, a); }"#,
    ),
    (
        "a_closure_stores_its_parameter_from_an_iterator",
        "E0502",
        "words",
        r#"fn main() { let mut out: Vec<&str> = vec![]; let mut words = vec![String::from("a"), String::from("b")]; words.iter().for_each(|w| out.push(w.as_str())); words.push(String::new()); println!("{:?}", out); }"#,
    ),
    (
        "a_closure_stores_its_parameter_after_an_adaptor",
        "E0502",
        "words",
        r#"fn main() { let mut out: Vec<&String> = vec![]; let mut words = vec![String::from("a")]; words.iter().filter(|w| !w.is_empty()).for_each(|w| out.push(w)); words.push(String::new()); println!("{:?}", out); }"#,
    ),
    (
        "a_closure_stores_a_map_key",
        "E0502",
        "m",
        r#"fn main() { let mut m: HashMap<String, i32> = HashMap::new(); m.insert("a".into(), 1); let mut keys: Vec<&String> = vec![]; m.iter().for_each(|(k, _)| keys.push(k)); m.insert("b".into(), 2); println!("{:?}", keys); }"#,
    ),
    (
        "a_closure_stores_what_its_parameter_points_to",
        "E0506",
        "x",
        r#"fn main() { let mut x = 1; let mut out: Vec<&i32> = vec![]; { let v = vec![&x]; v.iter().for_each(|r| out.push(*r)); } x += 1; println!("{:?} {}", out, x); }"#,
    ),
    (
        "fields_sharing_a_lifetime_share_stores",
        "E0506",
        "b",
        r#"struct P<'a, 'b> { x: &'a mut Vec<&'b i32>, y: &'a mut Vec<&'b i32> }
fn main() { let mut a = 1; let mut b = 1; let mut c = vec![]; let mut d = vec![]; let p = P { x: &mut c, y: &mut d }; p.x.push(&a); p.y.push(&b); b = 2; println!("{:?} {}", c, b); }"#,
    ),
    (
        "a_mut_borrow_tied_to_its_elements_lifetime",
        "E0502",
        "c",
        r#"struct W<'a> { v: &'a mut Vec<&'a i32> }
fn main() { let a = 1; let mut c = vec![]; let w = W { v: &mut c }; w.v.push(&a); println!("{:?}", c.len()); }"#,
    ),
    (
        "a_mut_borrow_tied_to_its_elements_lifetime_unused",
        "E0499",
        "c",
        r#"struct W<'a> { v: &'a mut Vec<&'a i32> }
fn main() { let mut c = vec![]; { let w = W { v: &mut c }; let _ = w.v.len(); } c.clear(); }"#,
    ),
    (
        "a_method_stores_its_argument_through_self",
        "E0502",
        "s",
        r#"struct Ctx<'a, 'b> { out: &'a mut Vec<&'b str> }
impl<'a, 'b> Ctx<'a, 'b> { fn emit(&mut self, s: &'b str) { self.out.push(s); } }
fn main() { let mut o = vec![]; let mut c = Ctx { out: &mut o }; let mut s = String::from("a"); c.emit(&s); s.push('b'); println!("{:?}", o); }"#,
    ),
    (
        "a_method_stores_its_argument_then_is_called_again",
        "E0502",
        "s",
        r#"struct Ctx<'a, 'b> { out: &'a mut Vec<&'b str> }
impl<'a, 'b> Ctx<'a, 'b> { fn emit(&mut self, s: &'b str) { self.out.push(s); } }
fn main() { let mut o = vec![]; let mut s = String::from("a"); let mut c = Ctx { out: &mut o }; c.emit(&s); s.push('b'); c.emit("x"); println!("{:?}", o.len()); }"#,
    ),
    (
        "a_closure_stores_into_its_parameter_given_by_the_call",
        "E0505",
        "a",
        r#"fn call<'a, F: FnOnce(&mut Vec<&'a String>)>(f: F, v: &mut Vec<&'a String>) { f(v) }
fn main() { let mut v: Vec<&String> = vec![]; let a = String::from("a"); call(|v| v.push(&a), &mut v); drop(a); println!("{}", v.len()); }"#,
    ),
    (
        "for_each_stores_into_each_element",
        "E0505",
        "a",
        r#"fn main() { let mut vs: Vec<Vec<&String>> = vec![vec![], vec![]]; let a = String::from("a"); vs.iter_mut().for_each(|x| x.push(&a)); drop(a); println!("{}", vs.len()); }"#,
    ),
    (
        "or_insert_with_returns_a_borrow",
        "E0505",
        "a",
        r#"fn main() { let mut m: HashMap<&str, &str> = HashMap::new(); let a = String::from("a"); m.entry("y").or_insert_with(|| &a); drop(a); println!("{}", m.len()); }"#,
    ),
    (
        "get_or_insert_with_returns_a_borrow",
        "E0505",
        "a",
        r#"fn main() { let mut o: Option<&String> = None; let a = String::from("a"); o.get_or_insert_with(|| &a); drop(a); println!("{}", o.is_some()); }"#,
    ),
    (
        "a_value_read_through_an_element_keeps_its_own_borrow",
        "E0505",
        "s",
        r#"fn main() { let s = String::from("s"); let mut out: Vec<&String> = vec![]; let words = vec![&s]; let w = words.iter().next().unwrap(); out.push(*w); drop(s); println!("{:?}", out); }"#,
    ), // A closure's parameter annotated with a reference inside a reference
    // (`|x: &mut Vec<&str>|`), where no `Fn` bound gives its signature, has
    // lifetimes of its own (rustc's late-bound regions): what the body
    // stores there from outside must be borrowed for `'static`.
    (
        "a_closure_stores_a_capture_into_its_annotated_parameter",
        "E0597",
        "s",
        r#"fn main() { let s = String::from("a b"); let mut out: Vec<&str> = Vec::new(); let f = |x: &mut Vec<&str>| { x.push(&s); }; f(&mut out); f(&mut out); println!("{:?}", out); }"#,
    ),
    (
        "a_closure_extends_its_annotated_parameter_from_a_capture",
        "E0597",
        "t",
        r#"fn main() { let mut s = String::from("a b"); let mut out: Vec<&str> = Vec::new(); let t = s.clone(); let f = |o: &mut Vec<&str>| { o.extend(t.split(' ')); }; f(&mut out); s.push('c'); println!("{:?} {}", out, s); }"#,
    ),
    (
        "a_closure_stores_through_an_annotated_mut_reference",
        "E0597",
        "s",
        r#"fn main() { let s = String::from("a"); let mut out: Vec<&str> = Vec::new(); let f = |r: &mut &str| { *r = &s; }; let mut t: &str = "x"; f(&mut t); out.push(t); println!("{:?}", out); }"#,
    ),
    (
        "a_move_closure_stores_a_captured_reference_into_its_parameter",
        "E0597",
        "s",
        r#"fn main() { let s = String::from("a"); let r: &str = &s; let mut out: Vec<&str> = Vec::new(); let f = move |o: &mut Vec<&str>| o.push(r); f(&mut out); println!("{:?}", out); }"#,
    ),
    (
        "a_closure_stores_its_other_parameter_into_an_annotated_one",
        "E0597",
        "n",
        r#"fn main() { let mut n = 1; let mut out: Vec<&i32> = Vec::new(); let f = |x: &mut Vec<&i32>, y| { x.push(y); }; f(&mut out, &n); n = 2; println!("{:?}", out); }"#,
    ),
    (
        "a_closure_stores_its_other_parameter_used_before_the_change",
        "E0597",
        "n",
        r#"fn main() { let mut n = 1; let mut out: Vec<&i32> = Vec::new(); let f = |x: &mut Vec<&i32>, y| { x.push(y); }; f(&mut out, &n); println!("{:?}", out); n = 2; println!("{}", n); }"#,
    ),
    // Without a lifetime of its own (`Vec<_>`): a store from one parameter
    // into another, where the closure is called.
    (
        "a_closure_stores_one_parameter_into_another",
        "E0506",
        "n",
        r#"fn main() { let mut n = 1; let mut out: Vec<&i32> = Vec::new(); let f = |x: &mut Vec<_>, y| { x.push(y); }; f(&mut out, &n); n = 2; println!("{:?} {}", out, n); }"#,
    ),
    // What a parameter's type borrows has a lifetime its caller chose,
    // which outlives the call: a borrow of the function's own value stored
    // there would dangle once it returns.
    (
        "a_local_pushed_into_a_mut_parameter",
        "E0597",
        "s",
        r#"fn g(x: &mut Vec<&i32>) { let s = 5; x.push(&s); }"#,
    ),
    (
        "a_local_pushed_into_a_mut_parameter_then_popped",
        "E0597",
        "s",
        r#"fn g(x: &mut Vec<&i32>) { let s = 5; x.push(&s); x.pop(); }"#,
    ),
    (
        "a_by_value_parameter_pushed_into_a_mut_parameter",
        "E0597",
        "y",
        r#"fn g(x: &mut Vec<&i32>, y: i32) { x.push(&y); }"#,
    ),
    (
        "a_local_assigned_behind_a_mut_parameter",
        "E0597",
        "s",
        r#"fn g(x: &mut Option<&i32>) { let s = 5; *x = Some(&s); }"#,
    ),
    (
        "a_local_assigned_through_a_mut_reference_parameter",
        "E0597",
        "s",
        r#"fn g(x: &mut &i32) { let s = 5; *x = &s; }"#,
    ),
    (
        "a_local_pushed_through_a_reborrowed_parameter",
        "E0597",
        "s",
        r#"fn g(x: &mut Vec<&i32>) { let s = 5; let r = &s; let y = &mut *x; y.push(r); }"#,
    ),
    (
        "a_local_assigned_to_a_reference_parameter",
        "E0597",
        "l",
        r#"fn g(mut x: &mut Vec<i32>) { let mut l = vec![]; x = &mut l; x.push(1); }"#,
    ),
    (
        "a_temporary_pushed_into_a_mut_parameter",
        "E0716",
        "",
        r#"fn g(x: &mut Vec<&String>) { x.push(&String::new()); }"#,
    ),
    (
        "a_closure_pushes_its_local_into_its_annotated_parameter",
        "E0597",
        "s",
        r#"fn main() { let g = |x: &mut Vec<&str>| { let s = String::from("a"); x.push(&s); }; let mut v = vec![]; g(&mut v); }"#,
    ),
    (
        "a_local_vec_s_borrow_pushed_into_a_mut_parameter_of_borrows",
        "E0597",
        "l",
        r#"fn g<'a>(x: &mut Vec<&'a Vec<&'a i32>>, p: &'a i32) { let l = vec![p]; x.push(&l); }"#,
    ),
    // A borrow made in a closure's body of what lives only as long as one
    // call (its own values, a capture moved into it, or what a captured
    // `&mut` points to, reborrowed through the closure) stored into what a
    // capture points to, which outlives the call.
    (
        "a_move_closure_pushes_a_borrow_of_its_own_copy_into_a_captured_vec",
        "E0521",
        "",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let p = &mut c; let f = move || { p.push(&a); }; let mut f = f; f(); a += 1; println!("{}", c.len()); }"#,
    ),
    (
        "a_closure_stores_a_mut_borrow_of_a_capture_into_a_captured_reference",
        "E0521",
        "",
        r#"fn main() { let mut x = 1; let mut y = 2; let mut r = &mut x; let mut f = || { r = &mut y; }; f(); *r += 1; println!("{}", y); }"#,
    ),
    (
        "a_closure_pushes_a_mut_borrow_of_a_capture",
        "E0521",
        "",
        r#"fn main() { let mut y = 2; let mut c: Vec<&mut i32> = vec![]; let p = &mut c; let mut f = || { p.push(&mut y); }; f(); println!("{}", c.len()); }"#,
    ),
    (
        "a_move_closure_pushes_a_reborrow_of_a_captured_mut",
        "E0521",
        "",
        r#"fn main() { let mut z = 3; let q = &mut z; let mut c: Vec<&i32> = vec![]; let p = &mut c; let mut f = move || { p.push(&*q); }; f(); println!("{}", c.len()); }"#,
    ),
    (
        "a_closure_pushes_its_local_into_a_captured_vec",
        "E0597",
        "s",
        r#"fn main() { let mut c: Vec<&String> = vec![]; let p = &mut c; let mut f = || { let s = String::new(); p.push(&s); }; f(); println!("{}", c.len()); }"#,
    ),
    (
        "a_closure_pushes_its_parameter_into_a_captured_vec",
        "E0597",
        "x",
        r#"fn main() { let mut c: Vec<&i32> = vec![]; let p = &mut c; let mut f = |x: i32| { p.push(&x); }; f(1); println!("{}", c.len()); }"#,
    ),
    // `&mut T` is invariant in `T`: every value of `p` points to the same
    // type, so what was pushed through the first is in the second's too.
    (
        "pushed_through_a_reference_then_pointed_elsewhere",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; let mut p = &mut c; p.push(&a); p = &mut d; a += 1; p.push(&0); println!("{}", d.len()); }"#,
    ),
    (
        "pushed_then_pointed_elsewhere_only_the_new_vec_used",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; let mut p = &mut c; p.push(&a); p = &mut d; a += 1; println!("{}", d.len()); }"#,
    ),
    (
        "pushed_then_assigned_before_pointing_elsewhere",
        "E0506",
        "a",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; let mut p = &mut c; p.push(&a); a += 1; p = &mut d; p.push(&0); println!("{}", d.len()); }"#,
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

/// What rustc accepts: (what it shows, program).
const ACCEPTED: &[(&str, &str)] = &[
    (
        "disjoint_fields",
        r#"fn f(s: &mut S) { let a = &mut s.n; let b = &mut s.v; b.push(*a); *a = 1; }"#,
    ),
    (
        "disjoint_nested_fields",
        r#"fn f(s: &mut S) { let a = &mut s.t.k; let b = &mut s.t.names; b.clear(); *a = 1; s.n = 2; }"#,
    ),
    (
        "split_borrows",
        r#"fn f(s: &mut S) { let (a, b) = s.v.split_at_mut(1); a[0] = b[0]; s.v.push(1); }"#,
    ),
    (
        "reborrow_in_a_loop",
        r#"fn f(r: &mut Vec<i32>) { for i in 0..3 { let a = &mut *r; a.push(i); } r.push(9); }"#,
    ),
    (
        "reborrow_passed_in_a_loop",
        r#"fn add(v: &mut Vec<i32>, x: i32) { v.push(x) } fn f(r: &mut Vec<i32>) { for i in 0..3 { add(r, i); } add(r, 4); r.push(1); }"#,
    ),
    (
        "linked_list_cursor",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(n: &mut N) { let mut c = n; while let Some(nx) = c.next.as_mut() { c = nx; } c.k = 2; }"#,
    ),
    (
        "linked_list_cursor_match",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(n: &mut N) { let mut c = &mut n.next; while let Some(x) = c { x.k += 1; c = &mut x.next; } *c = None; }"#,
    ),
    (
        "linked_list_cursor_unwrap",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(n: &mut N) { let mut c = &mut *n; while c.next.is_some() { c = c.next.as_mut().unwrap(); } c.k = 2; n.k = 1; }"#,
    ),
    (
        "linked_list_push_back",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(mut c: &mut Option<Box<N>>, k: i32) { while let Some(n) = c { c = &mut n.next; } *c = Some(Box::new(N { next: None, k })); }"#,
    ),
    (
        "as_mut_and_take",
        r#"fn f(s: &mut S) { if let Some(x) = s.o.as_mut() { x.push('a'); } let t = s.o.take(); s.o = t; if let Some(x) = &mut s.o { x.push('b'); } s.o = None; }"#,
    ),
    (
        "mem_replace",
        r#"fn f(s: &mut S) -> Vec<i32> { let old = std::mem::replace(&mut s.v, Vec::new()); s.v.push(old.len() as i32); std::mem::take(&mut s.v) }"#,
    ),
    (
        "mem_swap_fields",
        r#"fn f(s: &mut S) { std::mem::swap(&mut s.n, &mut s.t.k); }"#,
    ),
    (
        "get_or_insert_valid",
        r#"fn f(s: &mut S, k: i32) -> &mut String { if !s.m.contains_key(&k) { s.m.insert(k, String::new()); } s.m.get_mut(&k).unwrap() }"#,
    ),
    (
        "entry_valid",
        r#"fn f(s: &mut S) { s.m.entry(1).or_default().push('a'); let e = s.m.entry(2).or_insert_with(String::new); e.push('b'); s.m.clear(); }"#,
    ),
    (
        "methods_in_sequence",
        r#"impl S { fn inc(&mut self) { self.n += 1; } fn push(&mut self, x: i32) { self.v.push(x); } fn f(&mut self) { self.inc(); self.push(1); self.inc(); let n = self.n; self.push(n); } }"#,
    ),
    (
        "builder",
        r#"struct B { v: Vec<i32> } impl B { fn add(&mut self, x: i32) -> &mut Self { self.v.push(x); self } } fn f(b: &mut B) { b.add(1).add(2); b.add(3); let r = b.add(4); r.add(5); b.v.clear(); }"#,
    ),
    (
        "result_holding_no_borrow",
        r#"impl S { fn f(&mut self) { let n = self.v.len(); self.v.push(n as i32); let l = self.v.iter().count(); self.n = l as i32; let c = self.v.iter().copied().max(); self.v.push(c.unwrap_or(0)); } }"#,
    ),
    (
        "two_phase_receivers",
        r#"impl S { fn f(&mut self) { self.v.push(self.v.len() as i32); self.v.push(self.n); self.v.insert(0, self.v[0]); } }"#,
    ),
    (
        "two_phase_on_a_reference",
        r#"fn f(r: &mut Vec<usize>) { r.push(r.len()); r.truncate(r.len() - 1); }"#,
    ),
    (
        "struct_field_holding_mut",
        r#"struct H<'a> { r: &'a mut Vec<i32> } impl H<'_> { fn f(&mut self) { self.r.push(1); let n = self.r.len(); self.r.push(n as i32); let a = &mut self.r[0]; *a = 2; self.r.clear(); } }"#,
    ),
    (
        "explicit_lifetimes",
        r#"fn first<'a, T>(v: &'a mut Vec<T>, _k: &T) -> &'a mut T { &mut v[0] } fn f(s: &mut S) { let k = 1; let a = first(&mut s.v, &k); *a = 2; s.v.push(k); }"#,
    ),
    (
        "result_not_borrowing_second",
        r#"fn pick<'a>(v: &'a mut Vec<i32>, _w: &mut Vec<i32>) -> &'a mut i32 { &mut v[0] } fn f(s: &mut S, w: &mut Vec<i32>) { let a = pick(&mut s.v, w); w.push(1); *a = 2; }"#,
    ),
    (
        "static_result",
        r#"fn name(_s: &mut S) -> &'static str { "x" } fn f(s: &mut S) { let n = name(s); s.n = 1; println!("{n}"); }"#,
    ),
    (
        "iter_mut_disjoint",
        r#"fn f(s: &mut S) { for x in s.v.iter_mut() { *x += s.n; s.t.k += 1; } }"#,
    ),
    (
        "iter_mut_disjoint_vecs",
        r#"struct P { a: Vec<i32>, b: Vec<i32> } fn f(p: &mut P) { for (x, y) in p.a.iter_mut().zip(p.b.iter()) { *x += *y; } p.a.push(1); }"#,
    ),
    (
        "refcell_guards",
        r#"use std::cell::RefCell; struct C { c: RefCell<Vec<i32>> } fn f(c: &mut C) { c.c.borrow_mut().push(1); let n = c.c.borrow().len(); c.c.borrow_mut().push(n as i32); c.c.get_mut().push(2); }"#,
    ),
    (
        "mutex_guards",
        r#"use std::sync::Mutex; fn f(m: &mut Mutex<Vec<i32>>) { m.lock().unwrap().push(1); let n = m.lock().unwrap().len(); m.get_mut().unwrap().push(n as i32); }"#,
    ),
    (
        "iterator_then_change",
        r#"fn f(s: &mut S) { let c = s.v.iter().filter(|x| **x > 0).count(); s.v.push(c as i32); let w: Vec<i32> = s.v.iter().map(|x| x * 2).collect(); s.v = w; }"#,
    ),
    (
        "for_then_push",
        r#"impl S { fn f(&mut self) { let mut add = Vec::new(); for i in &self.v { add.push(*i); } self.v.extend(add); for i in self.v.iter_mut() { *i += 1; } self.v.push(0); } }"#,
    ),
    (
        "retain_with_field",
        r#"impl S { fn f(&mut self) { let n = self.n; self.v.retain(|i| *i > n); self.v.retain(|i| *i > 0); let t = &self.t; self.v.retain(|i| *i > t.k); } }"#,
    ),
    (
        "sort_by_key_field",
        r#"impl S { fn f(&mut self) { let k = &self.t.k; self.v.sort_by_key(|x| x - k); } }"#,
    ),
    (
        "shared_getter_then_read",
        r#"impl S { fn name(&self) -> &str { &self.t.names[0] } fn f(&mut self) -> usize { let a = self.name(); let b = self.name(); let n = self.n; a.len() + b.len() + n as usize } }"#,
    ),
    (
        "getter_ends_before_change",
        r#"impl S { fn first(&mut self) -> &mut i32 { &mut self.v[0] } fn f(&mut self) { *self.first() = 1; let a = self.first(); *a += 1; self.v.clear(); } }"#,
    ),
    (
        "nll_conditional",
        r#"fn f(s: &mut S) -> i32 { let a = &mut s.n; if *a > 0 { *a += 1; return 1; } s.n = 2; 0 }"#,
    ),
    (
        "reborrow_then_reference",
        r#"fn f(r: &mut i32) { let a = &mut *r; *a = 1; *r = 2; let b = &*r; let c = &*r; println!("{b}{c}"); }"#,
    ),
    (
        "match_on_mut_field",
        r#"fn f(s: &mut S) { match &mut s.o { Some(x) => x.push('a'), None => s.o = Some(String::new()) } match s.o { Some(ref mut x) => x.clear(), None => {} } s.o = None; }"#,
    ),
    (
        "if_let_then_else_assign",
        r#"fn f(s: &mut S) { if let Some(x) = s.o.as_mut() { x.push('a'); } else { s.o = Some(String::new()); } }"#,
    ),
    (
        "nested_method_args",
        r#"fn f(s: &mut S) { s.v.push(s.t.k); s.t.names.push(s.n.to_string()); s.m.insert(s.n, s.t.names[0].clone()); }"#,
    ),
    (
        "index_assign_with_len",
        r#"fn f(s: &mut S) { let l = s.v.len(); s.v[l - 1] = s.v[0]; s.v[0] += 1; }"#,
    ),
    (
        "swap_elements",
        r#"fn f(s: &mut S) { s.v.swap(0, 1); let x = s.v[0]; s.v[1] = x; }"#,
    ),
    (
        "option_map_closure",
        r#"fn f(s: &mut S) -> Option<usize> { s.o.as_mut().map(|x| { x.push('a'); x.len() }) }"#,
    ),
    (
        "returned_mut_from_field",
        r#"impl S { fn names(&mut self) -> &mut Vec<String> { &mut self.t.names } fn f(&mut self) { self.names().push(String::new()); let n = self.names(); n.clear(); self.n = 1; } }"#,
    ),
    (
        "get_mut_or_insert_return",
        r#"fn f(m: &mut std::collections::HashMap<i32, i32>) -> &mut i32 { if m.contains_key(&1) { return m.get_mut(&1).unwrap(); } m.insert(1, 0); m.get_mut(&1).unwrap() }"#,
    ),
    (
        "boxed_fields",
        r#"fn f(s: &mut S) { let a = &mut s.b.k; let c = &mut s.n; *a = 1; *c = 2; s.b.names.clear(); }"#,
    ),
    (
        "moved_reference",
        r#"fn take(v: &mut Vec<i32>) { v.push(1) } fn f(v: &mut Vec<i32>) { let w = v; take(w); w.push(2); }"#,
    ),
    (
        "reborrow_stored_then_reassigned",
        r#"fn f(a: &mut i32, b: &mut i32) { let mut r = &mut *a; *r = 1; r = &mut *b; *a = 2; *r = 3; }"#,
    ),
    (
        "two_vec_refs_extend",
        r#"fn f(a: &mut Vec<i32>, b: &Vec<i32>) { a.extend(b.iter()); a.extend_from_slice(&b[..]); }"#,
    ),
    (
        "chars_collect_then_change",
        r#"fn f(s: &mut String) { let c: Vec<char> = s.chars().collect(); s.clear(); s.extend(c); let up = s.to_uppercase(); *s = up; }"#,
    ),
    (
        "split_whitespace_owned",
        r#"fn f(s: &mut S) { let w: Vec<String> = s.t.names[0].split(' ').map(String::from).collect(); s.t.names = w; }"#,
    ),
    (
        "string_find_then_change",
        r#"fn f(s: &mut String) { if let Some(i) = s.find('a') { s.insert(i, 'b'); } let t = s.trim().to_string(); *s = t; }"#,
    ),
    (
        "peek_then_next",
        r#"fn f(i: &mut std::iter::Peekable<std::str::Chars>) -> Option<char> { if i.peek() == Some(&'a') { i.next(); } let c = *i.peek()?; i.next(); Some(c) }"#,
    ),
    (
        "iterator_struct_next",
        r#"struct It<'a> { v: &'a [i32], i: usize } impl<'a> Iterator for It<'a> { type Item = &'a i32; fn next(&mut self) -> Option<&'a i32> { let x = self.v.get(self.i)?; self.i += 1; Some(x) } } fn f(it: &mut It) -> i32 { let a = it.next().unwrap(); let b = it.next().unwrap(); a + b }"#,
    ),
    (
        "lexer_shape",
        r#"struct L<'a> { s: &'a str, p: usize } impl<'a> L<'a> { fn word(&mut self) -> &'a str { let w = &self.s[self.p..]; self.p = self.s.len(); w } } fn f(l: &mut L) -> usize { let a = l.word(); let b = l.word(); l.p = 0; a.len() + b.len() }"#,
    ),
    (
        "vec_of_refs_field",
        r#"struct W<'a> { v: Vec<&'a str> } impl<'a> W<'a> { fn f(&mut self) { let first = self.v[0]; self.v.push(first); let l = self.v.last().copied(); self.v.clear(); println!("{l:?}"); } }"#,
    ),
    (
        "closure_then_use",
        r#"fn f(s: &mut S) { let mut g = || s.n += 1; g(); g(); s.n = 3; let h = || s.v.len(); let k = h(); s.v.push(k as i32); }"#,
    ),
    (
        "generic_t",
        r#"fn f<T: Clone>(v: &mut Vec<T>) { let x = v[0].clone(); v.push(x); if let Some(l) = v.last().cloned() { v.push(l); } }"#,
    ),
    (
        "generic_with_lifetime_bound",
        r#"struct G<'a, T> { r: &'a mut Vec<T> } impl<'a, T: Clone> G<'a, T> { fn get(&mut self) -> &mut T { &mut self.r[0] } fn f(&mut self) { let x = self.get().clone(); self.r.push(x); } }"#,
    ),
    (
        "vecdeque_and_option",
        r#"use std::collections::VecDeque; fn f(q: &mut VecDeque<i32>) { while let Some(x) = q.pop_front() { if x > 0 { q.push_back(x - 1); } } if let Some(b) = q.back_mut() { *b = 1; } q.clear(); }"#,
    ),
    (
        "hashmap_values_mut_then_insert",
        r#"fn f(m: &mut std::collections::HashMap<i32, i32>) { for v in m.values_mut() { *v += 1; } let n = m.len() as i32; m.insert(n, 0); if let Some(x) = m.get_mut(&n) { *x = 2; } m.remove(&0); }"#,
    ),
    (
        "slice_param",
        r#"fn f(v: &mut [i32]) { let n = v.len(); v[0] = n as i32; v.sort(); let (a, b) = v.split_at_mut(1); a[0] = b[0]; v[0] = 2; }"#,
    ),
    (
        "nested_reference_param",
        r#"fn f(r: &mut &mut Vec<i32>) { r.push(1); let n = r.len(); r[0] = n as i32; let a = &mut r[0]; *a = 3; r.push(2); }"#,
    ),
    (
        "struct_update_through_ref",
        r#"fn f(s: &mut S) { s.t = T { k: s.t.k + 1, names: std::mem::take(&mut s.t.names) }; }"#,
    ),
    (
        "while_let_pop",
        r#"fn f(s: &mut S) { while let Some(x) = s.v.pop() { if x > 5 { s.v.push(x / 2); } s.n += x; } }"#,
    ),
    (
        "sum_of_fields_in_loop",
        r#"fn f(s: &mut S) { for i in 0..s.v.len() { s.v[i] += s.n; s.n = s.v[i]; } }"#,
    ),
    (
        "vec_of_structs",
        r#"struct E { k: i32 } fn f(v: &mut Vec<E>) { for e in v.iter_mut() { e.k += 1; } let n = v.len(); v[0].k = n as i32; if let Some(e) = v.iter_mut().find(|e| e.k > 2) { e.k = 0; } v.push(E { k: 1 }); }"#,
    ),
    (
        "find_index_then_mutate",
        r#"fn f(v: &mut Vec<i32>) { if let Some(i) = v.iter().position(|x| *x == 3) { v.remove(i); } let m = *v.iter().max().unwrap_or(&0); v.push(m); }"#,
    ),
    (
        "fmt_write",
        r#"use std::fmt::Write; fn f(s: &mut String, t: &S) { write!(s, "{}", t.n).unwrap(); s.push_str(&t.t.names[0]); }"#,
    ),
    (
        "returning_reborrow_of_param",
        r#"fn f(s: &mut S) -> &mut i32 { s.n += 1; &mut s.n }"#,
    ),
    (
        "returning_from_loop",
        r#"fn f(v: &mut Vec<i32>) -> Option<&mut i32> { for x in v.iter_mut() { if *x > 0 { return Some(x); } } None }"#,
    ),
    (
        "unwrap_or_else_on_field",
        r#"fn f(s: &mut S) -> usize { let o = s.o.as_ref().map(|x| x.len()).unwrap_or(0); s.o = None; o }"#,
    ),
    (
        "early_return_get",
        r#"fn f(m: &mut std::collections::HashMap<i32, String>, k: i32) -> usize { if let Some(v) = m.get(&k) { return v.len(); } m.insert(k, String::new()); 0 }"#,
    ),
    (
        "get_mut_else_insert",
        r#"fn f(m: &mut std::collections::HashMap<i32, i32>, k: i32) { if let Some(x) = m.get_mut(&k) { *x += 1; } else { m.insert(k, 1); } }"#,
    ),
    (
        "match_get_else_insert",
        r#"fn f(m: &mut std::collections::HashMap<i32, String>, k: i32) -> String { match m.get(&k) { Some(v) => v.clone(), None => { m.insert(k, String::new()); String::new() } } }"#,
    ),
    (
        "disjoint_tuple_refs",
        r#"fn f(s: &mut S) { let (a, b) = (&mut s.n, &mut s.t.k); std::mem::swap(a, b); }"#,
    ),
    (
        "enumerate_with_field",
        r#"impl S { fn f(&mut self) { for (i, x) in self.v.iter().enumerate() { self.n += *x * i as i32; } } }"#,
    ),
    (
        "map_capturing_field",
        r#"impl S { fn f(&mut self) -> Vec<i32> { self.v.iter().map(|x| x + self.n).collect() } }"#,
    ),
    (
        "for_each_mut_capturing_field",
        r#"impl S { fn f(&mut self) { self.v.iter_mut().for_each(|x| *x += self.n); } }"#,
    ),
    (
        "reborrow_self_whole",
        r#"impl S { fn f(&mut self) { let s = &mut *self; s.n = 1; self.n = 2; } }"#,
    ),
    (
        "destructure_self",
        r#"impl S { fn f(&mut self) { let S { v, n, .. } = self; v.push(*n); *n = 1; self.n = 3; } }"#,
    ),
    (
        "helper_with_two_fields",
        r#"fn h(v: &mut Vec<i32>, t: &T) { v.push(t.k); } impl S { fn f(&mut self) { h(&mut self.v, &self.t); self.n = 1; } }"#,
    ),
    (
        "take_into_iter_for_each",
        r#"impl S { fn f(&mut self) { std::mem::take(&mut self.v).into_iter().for_each(|x| self.n += x); } }"#,
    ),
    (
        "last_in_loop",
        r#"fn f(s: &mut S) -> i32 { let mut last = &0; for i in 0..3 { s.v.push(i); last = &s.v[0]; } *last }"#,
    ),
    (
        "while_let_last_pop",
        r#"fn f(s: &mut S) { while let Some(top) = s.v.last() { if *top > 0 { s.v.pop(); } else { break; } } }"#,
    ),
    (
        "index_with_len",
        r#"fn f(s: &mut S) { let len = s.v.len(); let last = &mut s.v[len - 1]; *last = 1; s.v.push(2); }"#,
    ),
    (
        "dedup_with_field",
        r#"impl S { fn f(&mut self) { self.v.dedup_by_key(|x| *x / self.n); } }"#,
    ),
    (
        "as_deref_then_field",
        r#"fn f(s: &mut S) { if let Some(x) = s.o.as_deref() { s.n = x.len() as i32; } }"#,
    ),
    (
        "vec_of_mut_refs",
        r#"fn f(s: &mut S) { let mut refs: Vec<&mut i32> = s.v.iter_mut().collect(); *refs[0] = 1; s.n = 2; *refs[0] += 1; }"#,
    ),
    (
        "string_word_then_push",
        r#"fn f(s: &mut String) { let w = s.split(' ').next().unwrap().to_string(); s.push_str(&w); let c = s.chars().next(); s.clear(); println!("{c:?}"); }"#,
    ),
    (
        "ctx_with_mut_field",
        r#"struct Ctx<'a> { out: &'a mut String, n: usize } impl Ctx<'_> { fn w(&mut self, s: &str) { self.out.push_str(s); self.n += 1; } fn f(&mut self) { let o = &mut *self.out; o.push('a'); self.out.push('b'); self.w("c"); let n = self.out.len(); self.n = n; } }"#,
    ),
    (
        "set_from_get",
        r#"impl S { fn get(&self) -> i32 { self.n } fn set(&mut self, x: i32) { self.n = x; } fn f(&mut self) { self.set(self.get()); self.v.push(self.get()); self.set(self.v.len() as i32); self.set(self.v[0]); } }"#,
    ),
    (
        "returning_impl_iterator",
        r#"impl S { fn evens(&self) -> impl Iterator<Item = &i32> + '_ { self.v.iter().filter(|x| **x % 2 == 0) } fn f(&mut self) { let c = self.evens().count(); self.n = c as i32; let w: Vec<i32> = self.evens().copied().collect(); self.v = w; } }"#,
    ),
    (
        "call_boxed_closure_field",
        r#"struct K { cb: Box<dyn FnMut(i32)>, n: i32 } fn f(k: &mut K) { (k.cb)(k.n); k.n = 2; }"#,
    ),
    (
        "option_insert_get",
        r#"fn f(s: &mut S) -> &mut String { if s.o.is_none() { s.o = Some(String::new()); } s.o.as_mut().unwrap() }"#,
    ),
    (
        "get_or_insert_with",
        r#"fn f(s: &mut S) { let x = s.o.get_or_insert_with(String::new); x.push('a'); s.n = 1; s.o = None; }"#,
    ),
    (
        "parser_peek_tied_ok",
        r#"struct P<'a> { t: &'a [i32], pos: usize } impl<'a> P<'a> { fn peek(&self) -> Option<&'a i32> { self.t.get(self.pos) } fn bump(&mut self) { self.pos += 1; } fn f(&mut self) -> i32 { let a = self.peek().unwrap(); self.bump(); let b = self.peek().unwrap(); self.pos = 0; a + b } }"#,
    ),
    (
        "vec_retain_mut",
        r#"fn f(v: &mut Vec<i32>, n: &mut i32) { v.retain_mut(|x| { *x += 1; *n += 1; *x > 2 }); v.push(*n); }"#,
    ),
    (
        "iterator_param",
        r#"fn f(it: &mut std::slice::Iter<i32>) -> i32 { let a = it.next().unwrap(); let b = it.next().unwrap(); a + b }"#,
    ),
    (
        "chars_param",
        r#"fn f(it: &mut std::str::Chars) -> Option<(char, char)> { let a = it.next()?; let b = it.next()?; Some((a, b)) }"#,
    ),
    (
        "by_ref_take",
        r#"fn f(it: &mut std::vec::IntoIter<String>) -> Vec<String> { let head: Vec<String> = it.by_ref().take(2).collect(); let rest: Vec<String> = it.collect(); [head, rest].concat() }"#,
    ),
    (
        "sort_then_binary_search",
        r#"fn f(v: &mut Vec<i32>) -> usize { v.sort(); match v.binary_search(&3) { Ok(i) => i, Err(i) => { v.insert(i, 3); i } } }"#,
    ),
    (
        "btree_entry_and_iter",
        r#"fn f(m: &mut std::collections::BTreeMap<String, usize>, w: &str) { *m.entry(w.to_string()).or_insert(0) += 1; let total: usize = m.values().sum(); m.insert("total".into(), total); }"#,
    ),
    (
        "nested_vec_index",
        r#"fn f(g: &mut Vec<Vec<i32>>) { let w = g[0].len(); g[0][w - 1] = 1; g[1][0] = g[0][0]; let r = &mut g[1]; r.push(2); g.push(vec![]); }"#,
    ),
    (
        "grid_swap_rows",
        r#"fn f(g: &mut Vec<Vec<i32>>) { let row = g[0].clone(); g[1] = row; g.swap(0, 1); }"#,
    ),
    (
        "string_field_extend",
        r#"fn f(s: &mut S) { let n = s.t.names.len(); s.t.names[0].push_str(&n.to_string()); let first = s.t.names[0].clone(); s.t.names.push(first); }"#,
    ),
    (
        "option_box_take_chain",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(head: &mut Option<Box<N>>) { let mut cur = head.take(); while let Some(mut n) = cur { cur = n.next.take(); n.k += 1; } }"#,
    ),
    (
        "reverse_list",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(head: &mut Option<Box<N>>) { let mut prev = None; let mut cur = head.take(); while let Some(mut n) = cur { cur = n.next.take(); n.next = prev; prev = Some(n); } *head = prev; }"#,
    ),
    (
        "list_remove_after",
        r#"struct N { next: Option<Box<N>>, k: i32 } fn f(n: &mut N) { if let Some(mut x) = n.next.take() { n.next = x.next.take(); n.k += x.k; } }"#,
    ),
    (
        "tree_insert",
        r#"struct Tr { l: Option<Box<Tr>>, r: Option<Box<Tr>>, k: i32 } fn ins(t: &mut Tr, k: i32) { let side = if k < t.k { &mut t.l } else { &mut t.r }; match side { Some(c) => ins(c, k), None => *side = Some(Box::new(Tr { l: None, r: None, k })) } }"#,
    ),
    (
        "tree_insert_loop",
        r#"struct Tr { l: Option<Box<Tr>>, r: Option<Box<Tr>>, k: i32 } fn ins(mut t: &mut Tr, k: i32) { loop { let side = if k < t.k { &mut t.l } else { &mut t.r }; if side.is_none() { *side = Some(Box::new(Tr { l: None, r: None, k })); return; } t = side.as_mut().unwrap(); } }"#,
    ),
    (
        "counter_struct_mut",
        r#"struct Cn<'a> { m: &'a mut std::collections::HashMap<char, usize> } impl Cn<'_> { fn add(&mut self, c: char) { *self.m.entry(c).or_insert(0) += 1; let n = self.m.len(); self.m.insert('#', n); } }"#,
    ),
    (
        "swap_remove_loop",
        r#"fn f(v: &mut Vec<i32>) { let mut i = 0; while i < v.len() { if v[i] < 0 { v.swap_remove(i); } else { i += 1; } } }"#,
    ),
    (
        "drain_collect",
        r#"fn f(s: &mut S) { let d: Vec<i32> = s.v.drain(..).collect(); s.v.extend(d); }"#,
    ),
    (
        "extend_from_clone",
        r#"fn f(s: &mut S) { let c = s.v.clone(); s.v.extend(c.iter()); s.v.extend_from_slice(&c); }"#,
    ),
    (
        "windows_then_push",
        r#"fn f(s: &mut S) { let inc = s.v.windows(2).all(|w| w[0] < w[1]); if inc { s.v.push(0); } }"#,
    ),
    (
        "max_by_key_clone",
        r#"fn f(s: &mut S) { let best = s.t.names.iter().max_by_key(|n| n.len()).cloned(); if let Some(b) = best { s.t.names.push(b); } }"#,
    ),
    (
        "position_then_remove_field",
        r#"impl S { fn f(&mut self, x: i32) { if let Some(i) = self.v.iter().position(|y| *y == x) { self.v.remove(i); self.n -= 1; } } }"#,
    ),
    (
        "map_entry_and_modify",
        r#"fn f(m: &mut std::collections::HashMap<String, Vec<i32>>, k: &str) { m.entry(k.to_string()).and_modify(|v| v.push(1)).or_insert_with(Vec::new); let l = m[k].len(); m.get_mut(k).unwrap().push(l as i32); }"#,
    ),
    (
        "generic_container",
        r#"struct Bag<T> { items: Vec<T>, count: usize } impl<T: Clone> Bag<T> { fn first(&self) -> Option<&T> { self.items.first() } fn add(&mut self, t: T) { self.items.push(t); self.count += 1; } fn dup(&mut self) { if let Some(x) = self.first().cloned() { self.add(x); } } }"#,
    ),
    (
        "trait_method_mut",
        r#"trait Sh { fn grow(&mut self, by: i32); fn size(&self) -> i32; } struct Q { s: i32 } impl Sh for Q { fn grow(&mut self, by: i32) { self.s += by; } fn size(&self) -> i32 { self.s } } fn f(q: &mut dyn Sh) { q.grow(q.size()); let n = q.size(); q.grow(n); } fn g<X: Sh>(x: &mut X) { x.grow(x.size()); }"#,
    ),
    (
        "generic_element_clone_pushed",
        r#"fn f<T: Clone>(v: &mut Vec<T>) { let x = &v[0]; v.push(x.clone()); }"#,
    ),
    (
        "stored_through_a_reference_used_before_the_change",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let p = &mut c; p.push(&a); println!("{}", p.len()); a += 1; println!("{a}"); }"#,
    ),
    (
        "another_stored_through_a_reference",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let p = &mut c; p.push(&b); a += 1; println!("{} {a}", p.len()); }"#,
    ),
    (
        "container_refilled_after_its_reference",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let p = &mut c; p.push(&b); a += 1; c.push(&a); println!("{}", c.len()); }"#,
    ),
    (
        "other_container_dropped_before_the_change",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let mut o: Vec<&i32> = vec![]; o.push(&a); let p = &mut c; p.push(&b); drop(o); a += 1; println!("{} {a}", p.len()); }"#,
    ),
    (
        "another_stored_through_a_reference_to_a_reference",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let mut pp = &mut c; let ppp = &mut pp; ppp.push(&b); a += 1; println!("{} {a}", ppp.len()); }"#,
    ),
    (
        "reference_to_a_reference_gone_before_the_change",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; { let mut pp = &mut c; let ppp = &mut pp; ppp.push(&a); println!("{}", ppp.len()); } a += 1; println!("{a}"); }"#,
    ),
    (
        "stored_through_a_new_reference_each_turn",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; for _ in 0..2 { let p = &mut c; p.clear(); p.push(&a); println!("{}", p.len()); } a += 1; println!("{a}"); }"#,
    ),
    (
        "a_borrow_passed_beside_a_reference_to_owned_lines",
        r#"struct Line { text: String } fn one(c: &str, field: Option<&str>, lines: &mut Vec<Line>) { lines.push(Line { text: format!("{c}{:?}", field) }); } fn all(c: &str, field: Option<&str>, lines: &mut Vec<Line>) { for i in 0..2 { let path = format!("{}.{}", field.unwrap_or(""), i); one(c, Some(path.as_str()), lines); } one(c, field, lines); }"#,
    ),
    (
        "stored_through_a_reference_last_used_before_the_change",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let p = &mut c; p.push(&a); let n = p.len(); a += 1; println!("{n} {a}"); }"#,
    ),
    (
        "closure_storing_nothing_through_its_capture",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut f = || { c.clear(); println!("{a}"); }; f(); a += 1; println!("{} {a}", c.len()); }"#,
    ),
    (
        "closure_storing_another_borrow",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let mut f = || { c.push(&b); println!("{a}"); }; f(); a += 1; println!("{} {a}", c.len()); }"#,
    ),
    (
        "closure_store_last_used_before_the_change",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut f = || { c.push(&a); }; f(); println!("{}", c.len()); a += 1; println!("{a}"); }"#,
    ),
    (
        "struct_field_last_used_before_the_change",
        r#"struct W<'a, 'b> { v: &'a mut Vec<&'b i32> } fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let w = W { v: &mut c }; w.v.push(&a); println!("{}", w.v.len()); a += 1; println!("{a}"); }"#,
    ),
    (
        "stored_through_another_struct_field",
        r#"struct W2<'a, 'b, 'c> { v: &'a mut Vec<&'b i32>, u: &'a mut Vec<&'c i32> } fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; let w = W2 { v: &mut c, u: &mut d }; w.v.push(&a); w.u.push(&0); a += 1; println!("{} {a}", d.len()); }"#,
    ),
    (
        "another_stored_through_an_array_element",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let mut arr = [&mut c]; arr[0].push(&b); a += 1; println!("{} {a}", arr.len()); }"#,
    ),
    (
        "tuple_field_last_used_before_the_change",
        r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let t = (&mut c, 1); t.0.push(&a); println!("{}", t.0.len()); a += 1; println!("{a}"); }"#,
    ),
    (
        "stored_through_another_tuple_field",
        r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; let t = (&mut c, &mut d); t.0.push(&a); t.1.push(&b); a += 1; println!("{} {a}", d.len()); }"#,
    ),
    (
        "reference_to_a_container_last_used_before_the_change",
        r#"fn main() { let mut a = 1; let c: Vec<&i32> = vec![&a]; let r = &c; println!("{}", r.len()); a += 1; println!("{a}"); }"#,
    ),
    (
        "reference_to_a_container_of_other_borrows",
        r#"fn main() { let mut a = 1; let b = 2; let c: Vec<&i32> = vec![&b]; let r = &c; a += 1; println!("{} {a}", r.len()); }"#,
    ),
    (
        "reference_to_a_container_of_copies",
        r#"fn main() { let mut a = 1; let c: Vec<i32> = vec![a]; let r = &c; a += 1; println!("{} {a}", r.len()); }"#,
    ),
    (
        "reference_to_a_field_without_the_borrow",
        r#"fn main() { let mut a = 1; let c: (i32, &i32) = (0, &a); let r = &c.0; a += 1; println!("{} {a}", r); }"#,
    ),
    (
        "for_each_adding_to_a_capture",
        r#"fn main() { let mut v = vec![1, 2, 3]; let mut sum = 0; v.iter().for_each(|x| sum += *x); v.push(4); println!("{} {:?}", sum, v); }"#,
    ),
    (
        "map_reading_lengths",
        r#"fn main() { let mut words = vec![String::from("ab"), String::from("c")]; let lens: Vec<usize> = words.iter().map(|w| w.len()).collect(); words.push(String::new()); println!("{:?} {:?}", lens, words); }"#,
    ),
    (
        "fn_mut_in_a_generic_fn_without_stores",
        r#"fn run<F: FnMut()>(mut f: F) { f(); f(); }
fn main() { let mut n = 0; let mut a = 5; run(|| n += a); a += 1; println!("{} {}", n, a); }"#,
    ),
    (
        "for_each_pushing_clones",
        r#"fn main() { let mut words = vec![String::from("a"), String::from("b")]; let mut out: Vec<String> = vec![]; words.iter().for_each(|w| out.push(w.clone())); words.push(String::new()); println!("{:?} {:?}", out, words); }"#,
    ),
    (
        "for_each_pushing_a_capture_not_the_iterated",
        r#"fn main() { let a = 5; let mut c: Vec<&i32> = vec![]; let v = vec![1, 2]; v.iter().for_each(|_| c.push(&a)); println!("{:?} {:?}", c, v); }"#,
    ),
    (
        "filter_reading_a_capture",
        r#"fn main() { let mut v = vec![3, 1, 2]; let k = 2; let n = v.iter().filter(|x| **x > k).count(); v.sort(); println!("{} {:?}", n, v); }"#,
    ),
    (
        "a_closure_by_reference_reading_a_capture",
        r#"fn apply<F: Fn(i32) -> i32>(f: &F, x: i32) -> i32 { f(x) }
fn main() { let mut a = 5; let r = { let f = |x| x + a; apply(&f, 1) }; a += 1; println!("{} {}", r, a); }"#,
    ),
    (
        "for_each_storing_until_last_use",
        r#"fn main() { let mut words = vec![String::from("a"), String::from("b")]; let mut out: Vec<&str> = vec![]; words.iter().for_each(|w| out.push(w.as_str())); println!("{:?}", out); words.push(String::new()); println!("{:?}", words); }"#,
    ),
    (
        "fields_with_lifetimes_of_their_own",
        r#"struct P<'a, 'b, 'c> { x: &'a mut Vec<&'b i32>, y: &'a mut Vec<&'c i32> }
fn main() { let a = 1; let mut b = 1; let mut c = vec![]; let mut d = vec![]; let p = P { x: &mut c, y: &mut d }; p.x.push(&a); p.y.push(&b); b = 2; println!("{:?} {}", c, b); }"#,
    ),
    (
        "a_closure_reading_a_capture_and_its_parameter",
        r#"fn main() { let mut a = 5; let mut c: Vec<&i32> = vec![]; let mut f = |x: &i32| c.len() + *x as usize; let n = f(&a); a += 1; println!("{} {} {:?}", n, a, c); }"#,
    ),
    (
        "retain_into_a_set_of_values",
        r#"fn main() { let mut v = vec![1, 2, 3]; let mut seen = std::collections::HashSet::new(); v.retain(|x| seen.insert(*x)); v.push(9); println!("{:?} {}", v, seen.len()); }"#,
    ),
    (
        "a_closure_by_mut_reference_to_for_each",
        r#"fn main() { let mut v = vec![String::from("x")]; let mut total = 0; let mut f = |s: &String| total += s.len(); v.iter().for_each(&mut f); v.push(String::new()); println!("{} {:?}", total, v); }"#,
    ),
    (
        "a_struct_with_two_lifetimes_stores",
        r#"struct W<'a, 'b> { v: &'a mut Vec<&'b i32> }
fn main() { let a = 1; let mut c = vec![]; let w = W { v: &mut c }; w.v.push(&a); println!("{:?}", c.len()); }"#,
    ),
    (
        "a_method_storing_a_literal",
        r#"struct Ctx<'a, 'b> { out: &'a mut Vec<&'b str> }
impl<'a, 'b> Ctx<'a, 'b> { fn emit(&mut self, s: &'b str) { self.out.push(s); } }
fn main() { let mut o = vec![]; let mut s = String::from("a"); { let mut c = Ctx { out: &mut o }; c.emit("lit"); } s.push('b'); println!("{:?} {}", o, s); }"#,
    ),
    (
        "a_method_not_storing_its_argument",
        r#"struct Ctx<'a> { n: &'a mut usize }
impl<'a> Ctx<'a> { fn bump(&mut self, s: &str) { *self.n += s.len(); } }
fn main() { let mut n = 0; let mut s = String::from("a"); let mut c = Ctx { n: &mut n }; c.bump(&s); s.push('b'); c.bump(&s); println!("{} {}", n, s); }"#,
    ),
    (
        "a_tied_borrow_dropped_with_its_scope",
        r#"struct W<'a> { v: &'a mut Vec<&'a i32> }
fn main() { let a = 1; let mut c = vec![]; { let w = W { v: &mut c }; w.v.push(&a); } }"#,
    ),
    (
        "a_tied_borrow_used_through_its_struct",
        r#"struct W<'a> { v: &'a mut Vec<&'a i32> }
fn main() { let a = 1; let mut c = vec![]; let w = W { v: &mut c }; w.v.push(&a); println!("{}", w.v.len()); }"#,
    ),
    (
        "a_shared_borrow_tied_to_its_elements",
        r#"struct W<'a> { v: &'a Vec<&'a i32> }
fn main() { let a = 1; let c = vec![&a]; let w = W { v: &c }; println!("{} {}", w.v.len(), c.len()); }"#,
    ),
    (
        "for_each_copying_out_elements",
        r#"fn main() { let mut out: Vec<&str> = vec![]; let mut words = vec!["a", "b"]; words.iter().for_each(|w| out.push(*w)); words.push("c"); println!("{:?} {:?}", out, words); }"#,
    ),
    (
        "retain_into_a_set_of_str",
        r#"fn main() { let mut v = vec!["a", "b", "a"]; let mut seen = std::collections::HashSet::new(); v.retain(|x| seen.insert(*x)); v.push("z"); println!("{:?} {}", v, seen.len()); }"#,
    ),
    (
        "for_each_copying_out_behind_self",
        r#"struct Items<'a> { items: Vec<&'a str> }
impl<'a> Items<'a> { fn f(&mut self) -> usize { let mut out: Vec<&str> = vec![]; self.items.iter().for_each(|x| out.push(*x)); self.items.push("z"); out.len() } }
fn main() { let mut s = Items { items: vec!["a"] }; println!("{}", s.f()); }"#,
    ),
    (
        "map_after_a_loop_storing",
        r#"fn main() { let mut out: Vec<&str> = vec![]; let mut words = vec![String::from("a")]; for w in &words { out.push(w); } let n: Vec<usize> = words.iter().map(|w| w.len()).collect(); words.push(String::new()); println!("{:?}", n); }"#,
    ),
    (
        "a_closure_stores_owned_values_into_its_parameter",
        r#"fn call<F: FnOnce(&mut Vec<String>)>(f: F, v: &mut Vec<String>) { f(v) }
fn main() { let mut v: Vec<String> = vec![]; let a = String::from("a"); call(|v| v.push(a.clone()), &mut v); drop(a); println!("{}", v.len()); }"#,
    ),
    (
        "a_closure_given_a_mut_returns_an_owned_value",
        r#"fn call<F: FnOnce(&mut Vec<usize>) -> usize>(f: F, v: &mut Vec<usize>) -> usize { f(v) }
fn main() { let mut v: Vec<usize> = vec![]; let a = String::from("a"); let n = call(|v| { v.push(a.len()); v.len() }, &mut v); drop(a); println!("{} {:?}", n, v); }"#,
    ),
    (
        "or_insert_with_returns_owned_values",
        r#"fn main() { let mut m: HashMap<&str, usize> = HashMap::new(); let a = String::from("abc"); m.entry("y").or_insert_with(|| a.len()); drop(a); let mut n: HashMap<&str, &str> = HashMap::new(); let b = String::from("b"); n.entry("y").or_insert_with(|| { let _ = b.len(); "lit" }); drop(b); println!("{} {:?}", m["y"], n); }"#,
    ),
    (
        "or_insert_with_returns_a_borrow_of_another_value",
        r#"fn main() { let b = String::from("b"); let mut m: HashMap<&str, &String> = HashMap::new(); let a = String::from("a"); m.entry("y").or_insert_with(|| &b); drop(a); let mut vs: Vec<Vec<&String>> = vec![vec![]]; vs.iter_mut().for_each(|x| x.push(&b)); println!("{} {}", m["y"], vs[0].len()); }"#,
    ),
    (
        "get_or_insert_with_clones",
        r#"fn main() { let mut o: Option<String> = None; let s = String::from("s"); o.get_or_insert_with(|| s.clone()); drop(s); println!("{:?}", o); }"#,
    ),
    (
        "retain_and_a_kept_map_closure_capture_a_borrow",
        r#"fn main() { let mut v: Vec<&str> = vec!["a", "bbbb"]; let a = String::from("abc"); v.retain(|x| x.len() < a.len()); drop(a); let mut w: Vec<usize> = vec![1, 2]; let b = String::from("xy"); let lens: Vec<usize> = w.iter_mut().map(|x| { *x += 1; b.len() }).collect(); drop(b); println!("{:?} {:?} {:?}", v, w, lens); }"#,
    ),
    (
        "a_value_read_through_an_element_doesnt_hold_its_borrow",
        r#"fn main() { let mut out: Vec<&str> = vec![]; let mut words = vec!["a", "b"]; let w = words.iter().next().unwrap(); out.push(*w); words.push("c"); println!("{:?} {:?}", out, words); }"#,
    ),
    (
        "for_each_storing_cleared_before_the_change",
        r#"fn main() { let mut out: Vec<&str> = vec![]; let mut words = vec![String::from("a")]; words.iter().for_each(|w| out.push(w.as_str())); println!("{:?}", out); out.clear(); words.push(String::new()); }"#,
    ),
    (
        "copied_values_of_a_local_extend_a_mut_parameter",
        r#"fn f(out: &mut Vec<i32>) { let v = vec![1]; out.extend(v.iter().copied()); }"#,
    ),
    (
        "a_value_read_through_a_local_borrow_pushed_into_a_mut_parameter",
        r#"fn f(out: &mut Vec<i32>) { let v = vec![1]; let r = &v[0]; out.push(*r); }"#,
    ),
    (
        "a_clone_of_a_local_pushed_into_a_mut_parameter",
        r#"fn f(out: &mut Vec<String>) { let s = String::from("a"); out.push(s.clone()); }"#,
    ),
    (
        "a_literal_pushed_into_a_mut_parameter",
        r#"fn f(out: &mut Vec<&str>) { out.push("lit"); } fn g(x: &mut Vec<&i32>) { x.push(&5); }"#,
    ),
    (
        "a_parameter_with_the_same_lifetime_pushed_into_another",
        r#"fn h<'a>(x: &mut Vec<&'a i32>, y: &'a i32) { x.push(y) } fn k<'a>(x: &mut Vec<&'a str>, s: &'a String) { let t = s.as_str(); x.push(t); x.push(&s[1..]); }"#,
    ),
    (
        "a_local_string_appended_to_a_mut_parameter",
        r#"fn g(x: &mut String) { let s = String::from("a"); x.push_str(&s); }"#,
    ),
    (
        "a_local_measured_into_a_mut_parameter",
        r#"fn f(x: &mut Vec<usize>) { let s = String::new(); let r = &s; x.push(r.len()); }"#,
    ),
    (
        "a_field_read_through_a_mut_parameter_passed_beside_a_local_borrow",
        r#"trait P { fn pos(&self, n: usize) -> (usize, usize); } struct W<T> { v: Vec<T>, len: usize } impl<T> W<T> { fn f<R: P>(&mut self, range: R) -> usize { let (a, b) = range.pos(self.len); a + b } }"#,
    ),
    (
        "a_mut_parameter_swapped_with_a_local",
        r#"fn f(x: &mut Vec<&i32>) -> usize { let mut t = Vec::new(); std::mem::swap(x, &mut t); let u = std::mem::take(x); t.len() + u.len() }"#,
    ),
    // The references a local holds have the lifetime of what they point
    // to, not of the local: copies of them may go into a parameter.
    (
        "references_copied_out_of_a_local_vec_extend_a_mut_parameter",
        r#"fn e<'a>(x: &mut Vec<&'a i32>, p: &'a Vec<i32>) { let l: Vec<&i32> = p.iter().collect(); x.extend(l.iter().copied()); x.extend(&l); }"#,
    ),
    (
        "references_copied_out_of_a_local_into_a_reassigned_parameter",
        r#"fn f<'a, 'b>(mut x: &'b mut Vec<&'a i32>, y: &'b mut Vec<&'a i32>, p: &'a Vec<i32>) { if p.len() > 5 { x = y; } let l: Vec<&i32> = p.iter().collect(); x.extend(l.iter().copied()); }"#,
    ),
    (
        "split_pieces_of_a_local_vec_extend_a_mut_parameter",
        r#"fn s<'a>(x: &mut Vec<&'a str>, p: &'a str) { let l: Vec<&str> = p.split(',').collect(); x.extend(l.iter()); x.extend(l.iter().cloned()); let m = l.iter().map(|s| *s); x.extend(m); l.iter().for_each(|s| x.push(s)); for s in &l { x.push(*s); } }"#,
    ),
    (
        "closures_store_static_owned_and_outer_data_through_captures",
        r#"fn main() {
    let mut z = 3;
    let q = &mut z;
    let mut c: Vec<&mut i32> = vec![];
    let p = &mut c;
    let s0 = String::new();
    let f = move || { p.push(&mut *q); drop(s0); };
    f();
    let a = 1; let r = &a; let mut d: Vec<&i32> = vec![]; let p2 = &mut d;
    let mut g = move || { p2.push(r); p2.push(&*r); p2.push(&7); };
    g();
    let z2 = 3; let mut c2: Vec<&i32> = vec![]; let p3 = &mut c2;
    let mut g2 = || { let q = &z2; p3.push(q); p3.push(&*q); };
    g2();
    let mut e: Vec<String> = vec![]; let pe = &mut e; let mut h = || { let s = String::from("x"); pe.push(s.clone()); pe.push(s); }; h();
    let mut n = 0; let mut inc = || n += 1; inc(); inc();
    let outer = 4; let mut v: Vec<&i32> = vec![]; let mut push = |x| v.push(x); push(&outer);
    let mut w: Vec<&str> = vec![]; let pw = &mut w; let mut k = || pw.push("lit"); k();
    let mut u: Vec<i32> = vec![]; let pu = &mut u; let mut m = || { let s = 5; pu.push(s); }; m();
    println!("{} {} {} {} {n} {} {} {:?}", c.len(), d.len(), c2.len(), e.len(), v.len(), w.len(), u);
}"#,
    ),
];

#[test]
fn what_rustc_accepts_is_accepted() {
    let mut wrong = Vec::new();
    for (name, src) in ACCEPTED {
        match oxeon_compiler::compile(&source(src)) {
            Ok(c) => {
                let notes: Vec<_> = c
                    .warnings
                    .iter()
                    .filter(|w| w.message.contains("compiled"))
                    .map(|w| &w.message)
                    .collect();
                if !notes.is_empty() {
                    wrong.push(format!("{name}: {notes:?}"));
                }
            }
            Err(e) => wrong.push(format!(
                "{name}: {:?}",
                e.iter().map(|d| &d.message).collect::<Vec<_>>()
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Closures with reference parameters that rustc accepts: given their
/// signature by a call's `Fn` bound, storing `'static` or owned values,
/// storing into captures, or with inferred (`_`) lifetimes.
#[test]
fn closures_with_reference_parameters() {
    let src = r#"fn call<'a, F: FnOnce(&mut Vec<&'a str>)>(f: F, v: &mut Vec<&'a str>) { f(v) }
fn main() {
    let s = String::from("s");
    let t = String::from("a b");
    let mut n = 1;
    let mut out: Vec<&str> = Vec::new();
    let lit = |o: &mut Vec<&str>| o.push("lit");
    lit(&mut out);
    let owned = |o: &mut Vec<String>| o.push(t.clone());
    let mut strings = Vec::new();
    owned(&mut strings);
    call(|o: &mut Vec<&str>| o.push(&s), &mut out);
    call(|o| o.extend(t.split(' ')), &mut out);
    let mut nums: Vec<&i32> = Vec::new();
    let g = |x: &mut Vec<_>, y| x.push(y);
    g(&mut nums, &n);
    println!("{:?} {:?} {:?}", out, strings, nums);
    n = 2;
    let v = vec![3, 1, 2];
    let mut refs: Vec<&i32> = Vec::new();
    v.iter().for_each(|x| refs.push(x));
    let mut w = v.clone();
    w.sort_by(|a, b| b.cmp(a));
    w.retain(|x| *x > 1);
    let doubled: Vec<i32> = v.iter().map(|x| x * 2).collect();
    let mut kept: Vec<&i32> = Vec::new();
    let keep = |x: &i32| if *x > 1 { kept.len() } else { 0 };
    let k = keep(&n);
    let mut store = || kept.push(&v[0]);
    store();
    let mut vs: Vec<Vec<&String>> = vec![vec![]];
    vs.iter_mut().for_each(|x: &mut Vec<&String>| x.push(&s));
    let first = |o: &Vec<&str>| o.len();
    println!("{:?} {:?} {:?} {:?} {} {:?} {} {:?} {}", refs, w, doubled, kept, k, vs, n, first(&out), lit_len(&out));
}
fn lit_len(o: &Vec<&str>) -> usize { o.len() }"#;
    assert_eq!(
        run(src),
        "[\"lit\", \"s\", \"a\", \"b\"] [\"a b\"] [1]\n[3, 1, 2] [3, 2] [6, 2, 4] [3] 0 [[\"s\"]] 2 4 4\n"
    );
    // What it stores from a `'static` capture or from behind its own
    // parameter needs nothing more.
    let src = r#"fn main() {
    let lit: &'static str = "a";
    let s = String::from("b c");
    let mut out: Vec<&str> = Vec::new();
    let f = |o: &mut Vec<&str>| { o.push(lit); let y = o[0]; o.push(y); let z = *o.last().unwrap(); o.push(z); };
    f(&mut out);
    let g = |o: &mut Vec<&str>, t: &String| o.len() + t.len();
    let n = g(&mut out, &s);
    println!("{:?} {}", out, n);
}"#;
    assert_eq!(run(src), "[\"a\", \"a\", \"a\"] 6\n");
    // What it copies out from behind another annotated parameter
    // (`k.iter().copied()`) is that parameter's elements, not a borrow of
    // its argument (a temporary here).
    let src = r#"static A: i32 = 1;
fn main() {
    let mut out: Vec<&str> = Vec::new();
    let f = |x: &mut Vec<&str>, k: &Vec<&'static str>| { x.extend(k.iter().copied()); };
    f(&mut out, &vec!["p"]);
    let g = |x: &mut Vec<_>, k: &Vec<&'static str>| { x.extend(k.iter().copied()); };
    g(&mut out, &vec!["q"]);
    let mut nums: Vec<&i32> = Vec::new();
    let h = |x: &mut Vec<_>, k: &Vec<&'static i32>| { x.extend(k.iter().copied()); };
    h(&mut nums, &vec![&A]);
    println!("{:?} {:?}", out, nums);
}"#;
    assert_eq!(run(src), "[\"p\", \"q\"] [1]\n");
}

/// A cursor down a list: `cur = &mut n.next` lets go of what it pointed to.
#[test]
fn cursors_move_down_a_list() {
    let src = r#"struct Node { k: i32, next: Option<Box<Node>> }
fn push_back(mut cur: &mut Option<Box<Node>>, k: i32) {
    while let Some(n) = cur {
        cur = &mut n.next;
    }
    *cur = Some(Box::new(Node { k, next: None }));
}
fn last(n: &mut Node) -> &mut Node {
    let mut c = n;
    while c.next.is_some() {
        c = c.next.as_mut().unwrap();
    }
    c
}
fn main() {
    let mut head = None;
    for k in 1..4 {
        push_back(&mut head, k);
    }
    let h = head.as_mut().unwrap();
    last(h).k *= 10;
    h.k += 100;
    let mut c = &head;
    while let Some(n) = c {
        print!("{} ", n.k);
        c = &n.next;
    }
    println!();
}"#;
    assert_eq!(run(src), "101 2 30 \n");
}

/// Builders, get-or-insert written validly, two-phase receivers, and
/// `v[n - 1] = v[0]`.
#[test]
fn methods_on_self_in_sequence() {
    let src = r#"struct Counter { v: Vec<usize>, counts: HashMap<String, usize>, total: usize }
impl Counter {
    fn add(&mut self, w: &str) -> &mut Self {
        self.v.push(self.v.len());
        if let Some(c) = self.counts.get_mut(w) {
            *c += 1;
        } else {
            self.counts.insert(w.to_string(), 1);
        }
        self.total += self.v[self.v.len() - 1];
        self
    }
    fn get(&mut self, w: &str) -> &mut usize {
        if !self.counts.contains_key(w) {
            self.counts.insert(w.to_string(), 0);
        }
        self.counts.get_mut(w).unwrap()
    }
}
fn main() {
    let mut c = Counter { v: Vec::new(), counts: HashMap::new(), total: 0 };
    c.add("a").add("b").add("a");
    *c.get("z") += 5;
    let n = c.v.len();
    c.v[n - 1] = c.v[0];
    c.v.push(c.v.len());
    let mut keys: Vec<_> = c.counts.iter().collect();
    keys.sort();
    println!("{:?} {:?} {}", c.v, keys, c.total);
}"#;
    assert_eq!(
        run(src),
        "[0, 1, 0, 3] [(\"a\", 2), (\"b\", 1), (\"z\", 5)] 3\n"
    );
}

/// Stores through captures and fields run as in Rust (rustc's output).
#[test]
fn stores_through_captures_and_fields_run() {
    let closure = r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let mut f = || { c.push(&b); println!("{a}"); }; f(); a += 1; println!("{} {a}", c.len()); }"#;
    assert_eq!(run(closure), "1\n1 2\n");
    let tuple = r#"fn main() { let mut a = 1; let b = 2; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; let t = (&mut c, &mut d); t.0.push(&a); t.1.push(&b); a += 1; println!("{} {a}", d.len()); }"#;
    assert_eq!(run(tuple), "1 2\n");
}

/// Closures storing through captures from their parameters run as in Rust
/// (rustc's output).
#[test]
fn closures_storing_their_parameters_run() {
    let iter = r#"fn main() { let mut words = vec![String::from("a"), String::from("b")]; let mut out: Vec<&str> = vec![]; words.iter().for_each(|w| out.push(w.as_str())); println!("{:?}", out); words.push(String::new()); println!("{:?}", words); }"#;
    assert_eq!(run(iter), "[\"a\", \"b\"]\n[\"a\", \"b\", \"\"]\n");
    let copied = r#"fn main() { let mut out: Vec<&str> = vec![]; let mut words = vec!["a", "b"]; words.iter().for_each(|w| out.push(*w)); words.push("c"); println!("{:?} {:?}", out, words); }"#;
    assert_eq!(run(copied), "[\"a\", \"b\"] [\"a\", \"b\", \"c\"]\n");
}

/// References copied out of a local `Vec` into a `&mut` parameter run as
/// in Rust (rustc's output).
#[test]
fn references_copied_out_of_a_local_into_a_parameter_run() {
    let src = r#"fn e<'a>(x: &mut Vec<&'a i32>, p: &'a Vec<i32>) { let l: Vec<&i32> = p.iter().collect(); x.extend(l.iter().copied()); x.extend(&l); }
fn s<'a>(x: &mut Vec<&'a str>, p: &'a str) { let l: Vec<&str> = p.split(',').collect(); x.extend(l.iter()); x.extend(l.iter().cloned()); let m = l.iter().map(|s| *s); x.extend(m); l.iter().for_each(|s| x.push(s)); for s in &l { x.push(*s); } }
fn main() { let v = vec![1, 2]; let mut i = vec![]; e(&mut i, &v); let mut w = vec![]; s(&mut w, "a,b"); println!("{:?} {:?}", i, w); }"#;
    assert_eq!(
        run(src),
        "[1, 2, 1, 2] [\"a\", \"b\", \"a\", \"b\", \"a\", \"b\", \"a\", \"b\", \"a\", \"b\"]\n"
    );
}

/// Closures passed with `&mut` arguments, `or_insert_with` and values read
/// through an element run as in Rust (rustc's output).
#[test]
fn closures_passed_with_mut_arguments_run() {
    let owned = r#"fn call<F: FnOnce(&mut Vec<usize>) -> usize>(f: F, v: &mut Vec<usize>) -> usize { f(v) }
fn main() { let mut v: Vec<usize> = vec![]; let a = String::from("a"); let n = call(|v| { v.push(a.len()); v.len() }, &mut v); drop(a); let mut o: Option<String> = None; let s = String::from("s"); o.get_or_insert_with(|| s.clone()); drop(s); println!("{} {:?} {:?}", n, v, o); }"#;
    assert_eq!(run(owned), "1 [1] Some(\"s\")\n");
    let entry = r#"fn main() { let b = String::from("b"); let mut m: HashMap<&str, &String> = HashMap::new(); let a = String::from("a"); m.entry("y").or_insert_with(|| &b); drop(a); let mut vs: Vec<Vec<&String>> = vec![vec![]]; vs.iter_mut().for_each(|x| x.push(&b)); println!("{} {}", m["y"], vs[0].len()); }"#;
    assert_eq!(run(entry), "b 1\n");
    let read = r#"fn main() { let mut out: Vec<&str> = vec![]; let mut words = vec!["a", "b"]; let w = words.iter().next().unwrap(); out.push(*w); words.push("c"); println!("{:?} {:?}", out, words); }"#;
    assert_eq!(run(read), "[\"a\"] [\"a\", \"b\", \"c\"]\n");
}

/// Two references to two `Vec`s, each in a variable of its own, and one
/// pointed elsewhere but not used after, run as in Rust (rustc's output).
#[test]
fn a_reference_pointed_elsewhere_lets_go_when_unused() {
    let own = r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; { let p = &mut c; p.push(&a); } let p = &mut d; a += 1; p.push(&0); println!("{} {}", d.len(), a); }"#;
    assert_eq!(run(own), "1 2\n");
    let unused = r#"fn main() { let mut a = 1; let mut c: Vec<&i32> = vec![]; let mut d: Vec<&i32> = vec![]; let mut p = &mut c; p.push(&a); p = &mut d; p.push(&0); a += 1; println!("{}", a); }"#;
    assert_eq!(run(unused), "2\n");
}
