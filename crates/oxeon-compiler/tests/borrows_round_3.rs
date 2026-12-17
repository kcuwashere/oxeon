//! Borrows the borrow checker kept too long or lost (round 3): what's left
//! of a value whose drop uses borrows after a part moves out, results a
//! bound makes from an argument's borrow (`T: From<&'a Vec<i32>>`, `T::Out`
//! for `T: Mk<'a>`), a `Vec` passed as a slice, loans stored through a
//! cell's borrow or a shared owner (`Rc`), loans a loop keeps from an
//! earlier turn, a `&mut` a call returns (`v.iter_mut().next()`), which
//! keeps its receiver's borrow while it's live, and, the other way, a
//! variable assigned anew, which lets go of what it held. Each program is
//! also Rust: the codes, the places named and the output are rustc's.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// The types the programs use.
const TYPES: &str = r#"use std::cell::RefCell;
use std::rc::Rc;
struct H<'a>(&'a Vec<i32>);
impl Drop for H<'_> { fn drop(&mut self) { println!("drop {}", self.0.len()); } }
struct P<'a>(&'a Vec<i32>);
struct G<'a> { v: &'a mut Vec<i32> }
impl Drop for G<'_> { fn drop(&mut self) { self.v.push(9); } }
struct F<'a> { v: &'a mut Vec<i32> }
trait Mk<'a> { type Out; fn mk(v: &'a Vec<i32>) -> Self::Out; }
struct M;
impl<'a> Mk<'a> for M { type Out = &'a i32; fn mk(v: &'a Vec<i32>) -> &'a i32 { &v[0] } }
struct N;
impl<'a> Mk<'a> for N { type Out = usize; fn mk(v: &'a Vec<i32>) -> usize { v.len() } }
fn conv<'a, T: From<&'a str>>(s: &'a str) -> T { T::from(s) }
fn go<'a, T: From<&'a Vec<i32>>>(v: &'a Vec<i32>) -> T { T::from(v) }
fn ext<'a, T: Extend<&'a i32> + Default>(v: &'a Vec<i32>) -> T { let mut t = T::default(); t.extend(v.iter()); t }
fn map<'a, T, U, F2: Fn(&'a T) -> U>(v: &'a [T], f: F2) -> Vec<U> { let mut o = Vec::new(); for x in v { o.push(f(x)); } o }
fn first<'a>(s: &'a [i32]) -> &'a i32 { &s[0] }
fn make<'a, T: Mk<'a>>(v: &'a Vec<i32>) -> T::Out { T::mk(v) }
fn add<T>(c: Rc<RefCell<Vec<T>>>, t: T) { c.borrow_mut().push(t); }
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
    (
        "an_overloaded_op_assigns_place_before_its_value",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![String::from("a"), String::from("b")]; *v.last_mut().unwrap() += &v[0]; println!("{:?}", v); }"#,
    ),
    (
        "a_borrow_made_while_a_two_phase_borrow_waits_for_its_call",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; v.extend(&v); println!("{:?}", v); }"#,
    ),
    (
        "a_slice_method_s_receiver_through_vec_s_deref_mut",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; v.swap(0, v.len() - 1); println!("{:?}", v); }"#,
    ),
    (
        "a_slice_method_s_receiver_through_a_reference_and_deref_mut",
        "E0502",
        "*r",
        r#"fn main() { let mut v = vec![1, 2]; let r = &mut v; r.swap(0, r.len() - 1); println!("{:?}", v); }"#,
    ),
    (
        "a_slice_method_s_receiver_through_a_box_and_deref_mut",
        "E0502",
        "*b",
        r#"fn main() { let mut b = Box::new(vec![1, 2]); b.swap(0, b.len() - 1); println!("{:?}", b); }"#,
    ),
    (
        "a_slice_method_s_receiver_unsized_from_an_array",
        "E0502",
        "a",
        r#"fn main() { let mut a = [1, 2, 3]; a.swap(0, a.len() - 1); println!("{:?}", a); }"#,
    ),
    (
        "a_slice_method_splitting_at_the_receiver_s_length",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; let (a, b) = v.split_at_mut(v.len() / 2); a[0] = b[0]; println!("{:?}", v); }"#,
    ),
    (
        "a_method_on_a_call_made_slice_reading_its_owner",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; v.as_mut_slice().swap(0, v.len() - 1); println!("{:?}", v); }"#,
    ),
    (
        "a_mut_from_a_call_made_slice_live_across_a_read_of_its_owner",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; let s = v.as_mut_slice(); let f = s.first_mut().unwrap(); println!("{}", v.len()); *f = 1; }"#,
    ),
    (
        "a_str_argument_borrowing_the_receiver",
        "E0502",
        "s",
        r#"fn main() { let mut s = String::from("a"); s.push_str(&s); println!("{}", s); }"#,
    ),
    (
        "an_overloaded_op_assign_borrowing_its_place",
        "E0502",
        "s",
        r#"fn main() { let mut s = String::from("abc"); s += &s; println!("{:?}", s); }"#,
    ),
    (
        "an_overloaded_op_assign_on_an_index_mut_place",
        "E0502",
        "w",
        r#"#[derive(Debug, Clone, Copy)] struct Acc(i32);
impl std::ops::AddAssign<i32> for Acc { fn add_assign(&mut self, o: i32) { self.0 += o; } }
fn main() { let mut w = vec![Acc(1), Acc(2)]; w[0] += w.len() as i32; println!("{:?}", w); }"#,
    ),
    (
        "a_read_while_a_call_made_mut_waits_for_an_assignment",
        "E0502",
        "v",
        r#"fn main() { let mut v: Vec<usize> = vec![1, 2]; let r = v.last_mut().unwrap(); *r = v[0]; println!("{:?}", v); }"#,
    ),
    (
        "a_part_moved_out_leaves_the_rest_to_drop",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let t = (H(&v), String::from("a")); let s = t.1; v.push(1); println!("{}", s); }"#,
    ),
    (
        "every_part_moved_out_still_drops",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let t = (H(&v), H(&v)); let (a, b) = t; drop(a); drop(b); v.push(1); }"#,
    ),
    (
        "a_field_moved_out_of_a_struct",
        "E0502",
        "v",
        r#"struct W<'a> { h: H<'a>, n: i32 } fn main() { let mut v = vec![1]; let w = W { h: H(&v), n: 1 }; let W { h, n } = w; drop(h); v.push(n); }"#,
    ),
    (
        "a_variant_moved_out",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let o = Some(H(&v)); if let Some(h) = o { drop(h); } v.push(1); }"#,
    ),
    (
        "a_result_a_from_bound_makes_from_a_borrow",
        "E0502",
        "x",
        r#"fn main() { let mut x = vec![1]; let t: &Vec<i32> = go(&x); x.push(1); println!("{:?}", t); }"#,
    ),
    (
        "a_result_an_extend_bound_fills_with_borrows",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let t: Vec<&i32> = ext(&v); v.push(2); println!("{:?}", t); }"#,
    ),
    (
        "a_closure_bound_result_in_a_vec",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; let o = map(&v, |x| x); v.push(3); println!("{:?}", o); }"#,
    ),
    (
        "a_vec_passed_as_a_slice_lends_its_borrow",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; let r = first(&v); v.push(3); println!("{}", r); }"#,
    ),
    (
        "an_associated_type_tied_to_a_lifetime",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let a = make::<M>(&v); v.push(2); println!("{}", a); }"#,
    ),
    (
        "a_trait_method_returning_its_associated_type",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let a = <M as Mk>::mk(&v); v.push(2); println!("{}", a); }"#,
    ),
    (
        "an_associated_type_kept_in_the_body",
        "E0499",
        "*v",
        r#"trait Get<'a> { type Out; fn get(&self, v: &'a mut Vec<i32>) -> Self::Out; } fn run<'a, T: Get<'a>>(t: &T, v: &'a mut Vec<i32>) -> T::Out { let o = t.get(&mut *v); v.clear(); o }"#,
    ),
    (
        "an_associated_type_dropped_in_the_body",
        "E0502",
        "*v",
        r#"fn g<'a, T: Mk<'a>>(v: &'a mut Vec<i32>) -> usize { let _o = T::mk(v); v.push(1); 0 }"#,
    ),
    (
        "a_cell_keeps_what_its_borrow_stores",
        "E0502",
        "x",
        r#"fn main() { let c = RefCell::new(Vec::<&Vec<i32>>::new()); let mut x = vec![1]; c.borrow_mut().push(&x); x.push(1); println!("{}", c.borrow().len()); }"#,
    ),
    (
        "a_cell_borrowed_before_the_store",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let c: RefCell<Vec<&Vec<i32>>> = RefCell::new(vec![]); let r = &c; r.borrow_mut().push(&v); v.push(1); println!("{}", c.borrow().len()); }"#,
    ),
    (
        "an_rc_clone_shares_what_is_stored",
        "E0502",
        "x",
        r#"fn main() { let c = Rc::new(RefCell::new(Vec::<&Vec<i32>>::new())); let c2 = Rc::clone(&c); let mut x = vec![1]; c2.borrow_mut().push(&x); x.push(1); println!("{}", c.borrow().len()); }"#,
    ),
    (
        "an_rc_passed_by_value_keeps_what_is_passed",
        "E0502",
        "x",
        r#"fn main() { let c = Rc::new(RefCell::new(Vec::new())); let mut x = vec![1]; add(Rc::clone(&c), &x); x.push(1); println!("{}", c.borrow().len()); }"#,
    ),
    (
        "a_loop_pushing_mutable_borrows",
        "E0499",
        "v",
        r#"fn main() { let mut v = vec![1]; let mut gs = Vec::new(); for _ in 0..2 { gs.push(&mut v); } println!("{}", gs.len()); }"#,
    ),
    (
        "a_loop_pushing_structs_of_mutable_borrows",
        "E0499",
        "v",
        r#"fn main() { let mut v = vec![1]; let mut gs = Vec::new(); for _ in 0..2 { gs.push(F { v: &mut v }); } println!("{}", gs.len()); }"#,
    ),
    (
        "a_loop_overwriting_what_drops",
        "E0499",
        "v",
        r#"fn main() { let mut v = vec![1]; let mut o = None; for _ in 0..2 { o = Some(G { v: &mut v }); } println!("{}", o.is_some()); }"#,
    ),
    (
        "a_loop_pushing_what_drops",
        "E0499",
        "v",
        r#"fn main() { let mut v = vec![1]; let mut gs = Vec::new(); for _ in 0..2 { gs.push(G { v: &mut v }); } }"#,
    ),
    (
        "a_value_overwritten_after_the_change",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let w = vec![2]; let mut h = H(&v); v.push(1); h = H(&w); println!("{}", h.0.len()); }"#,
    ),
    (
        "a_copy_still_holds_the_borrow",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1]; let w = vec![2]; let mut r = &v; let s = r; r = &w; v.push(1); println!("{} {}", r.len(), s.len()); }"#,
    ),
    (
        "a_temporary_borrowed_by_an_assignment",
        "E0716",
        "",
        r#"fn main() { let v = vec![1]; let mut r = &v; println!("{}", r.len()); r = &Vec::new(); println!("{}", r.len()); }"#,
    ),
    (
        "a_call_result_borrowed_by_an_assignment",
        "E0716",
        "",
        r#"fn main() { let r; r = &String::from("a").len(); println!("{}", r); }"#,
    ),
    (
        "a_loan_swapped_into_another_option",
        "E0502",
        "a",
        r#"fn main() { let mut a = vec![1]; let b = vec![2]; let mut h = Some(&a); let mut c = Some(&b); std::mem::swap(&mut h, &mut c); h = None; a.push(1); println!("{:?} {:?}", c, h); }"#,
    ),
    (
        "a_loan_swapped_into_another_reference",
        "E0502",
        "a",
        r#"fn main() { let mut a = vec![1]; let b = vec![2]; let mut r = &a; let mut s = &b; std::mem::swap(&mut r, &mut s); a.push(1); println!("{} {}", s[0], r[0]); }"#,
    ),
    (
        "a_loan_swapped_by_a_function_of_the_program",
        "E0502",
        "a",
        r#"fn sw<'a>(x: &mut Option<&'a Vec<i32>>, y: &mut Option<&'a Vec<i32>>) { std::mem::swap(x, y); } fn main() { let mut a = vec![1]; let b = vec![2]; let mut h = Some(&a); let mut c = Some(&b); sw(&mut h, &mut c); h = None; a.push(1); println!("{:?} {:?}", c, h); }"#,
    ),
    (
        "a_loan_swapped_out_of_a_vec",
        "E0502",
        "a",
        r#"fn main() { let mut a = vec![1]; let b = vec![2]; let h = &a; let mut c = &b; let mut x = vec![h]; std::mem::swap(&mut c, &mut x[0]); x = vec![&b]; a.push(1); println!("{} {}", c.len(), x.len()); }"#,
    ),
    (
        "a_loan_replaced_and_taken_back",
        "E0502",
        "a",
        r#"fn main() { let mut a = vec![1]; let b = vec![2]; let mut h = Some(&a); let mut c = Some(&b); h.replace(c.take().unwrap()); c = std::mem::replace(&mut h, None); a.push(1); println!("{:?} {:?}", c, h); }"#,
    ),
    (
        "a_vec_cleared_in_a_loop_keeps_its_borrows",
        "E0499",
        "a",
        r#"fn main() { let mut a = 1; let mut v: Vec<&mut i32> = vec![]; for _ in 0..2 { v.clear(); v.push(&mut a); } println!("{}", v.len()); }"#,
    ),
    (
        "a_read_while_iter_mut_next_is_live",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2, 3, 4]; let a = v.iter_mut().next().unwrap(); println!("{}", v.len()); *a = 1; }"#,
    ),
    (
        "a_read_while_a_chunk_mut_is_live",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2, 3, 4]; let a = v.chunks_mut(2).next().unwrap(); println!("{}", v.len()); a[0] = 1; }"#,
    ),
    (
        "a_read_while_first_mut_is_live",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; let a = v.first_mut(); println!("{:?}", v); if let Some(a) = a { *a = 1; } }"#,
    ),
    (
        "a_read_while_iter_mut_is_live",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; let mut it = v.iter_mut(); let n = v.len(); it.next(); println!("{}", n); }"#,
    ),
    (
        "a_read_in_a_loop_over_iter_mut",
        "E0502",
        "v",
        r#"fn main() { let mut v = vec![1, 2]; for x in v.iter_mut() { println!("{}", v.len()); *x += 1; } }"#,
    ),
    (
        "a_use_while_a_call_made_mut_is_live",
        "E0503",
        "x",
        r#"fn main() { let mut x = 5; let a = std::convert::identity(&mut x); let y = x; *a = 1; println!("{}", y); }"#,
    ),
    (
        "a_mut_reference_receiver_borrowed_again_in_its_arguments",
        "E0499",
        "*r",
        r#"fn f(r: &mut Vec<i32>) { r.push({ r.push(1); 2 }); }"#,
    ),
    (
        "a_mut_reference_argument_borrowed_again_in_a_later_one",
        "E0499",
        "*r",
        r#"fn g(r: &mut Vec<i32>, x: i32) { r.push(x); }
fn f(r: &mut Vec<i32>) { g(r, { r.push(2); 0 }); }"#,
    ),
    (
        "a_use_beside_a_reborrow_through_a_mut_mut",
        "E0503",
        "*r",
        r#"fn main() { let mut x = 1; let mut r = &mut x; let mut c: Vec<&mut i32> = Vec::new(); let rr = &mut r; c.push(&mut **rr); *r += 1; println!("{}", c.len()); }"#,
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
        "a_mut_reference_argument_read_in_a_later_one",
        r#"fn g(a: &mut Vec<i32>, n: i32) { a.push(n) }
fn main() { let mut v = vec![1]; let r = &mut v; g(r, r.len() as i32); g(r, r[0]); let w = &mut v; g(w, w.iter().sum()); println!("{:?}", v); }"#,
        "[1, 1, 1, 3]\n",
    ),
    (
        "two_phase_receivers_of_vec_s_own_methods_and_of_slices",
        r#"fn main() { let mut b = Box::new(vec![1, 2]); b.push(b.len()); let mut v = vec![1usize]; let r = &mut v; r.push(r.len()); let mut w = vec![3, 1, 2]; let s = w.as_mut_slice(); s.swap(0, s.len() - 1); let n = w.len(); w.swap(0, n - 1); w.truncate(w.len() - 1); w.insert(w.len(), 7); w.extend(0..w.len()); println!("{:?} {:?} {:?}", b, v, w); }"#,
        "[1, 2, 2] [1, 1] [3, 1, 7, 0, 1, 2]\n",
    ),
    (
        "mut_reference_receivers_and_arguments_reborrowed",
        r#"fn g(r: &mut Vec<usize>, x: usize) { r.push(x); }
fn f(r: &mut Vec<usize>) { r.push(r.len()); g(r, 7); r.push({ let n = r.len(); n * 2 }); }
fn main() { let mut v = vec![0]; f(&mut v); let mut x = 1; let mut r = &mut x; let mut c: Vec<&mut i32> = Vec::new(); { let rr = &mut r; c.push(&mut **rr); } *c[0] += 1; *r += 1; println!("{:?} {}", v, x); }"#,
        "[0, 1, 7, 6] 3\n",
    ),
    (
        "a_whole_value_moved_out",
        r#"fn main() { let mut v = vec![1]; let t = (H(&v), String::from("a")); drop(t); v.push(1); println!("{}", v.len()); }"#,
        "drop 1\n2\n",
    ),
    (
        "parts_moved_out_of_what_drops_nothing",
        r#"fn main() { let mut v = vec![1]; let t = (P(&v), P(&v)); let (a, b) = t; println!("{} {}", a.0.len(), b.0.len()); v.push(1); println!("{}", v.len()); }"#,
        "1 1\n2\n",
    ),
    (
        "unwrap_moves_the_whole_option",
        r#"fn main() { let mut v = vec![1]; let o = Some(H(&v)); let h = o.unwrap(); drop(h); v.push(1); println!("{}", v.len()); }"#,
        "drop 1\n2\n",
    ),
    (
        "a_from_bound_result_that_owns_its_text",
        r#"fn main() { let mut s = String::from("x"); let t: String = conv(s.as_str()); s.push('y'); println!("{} {}", t, s); }"#,
        "x xy\n",
    ),
    (
        "a_closure_bound_result_by_value",
        r#"fn main() { let mut v = vec![1, 2]; let o = map(&v, |x| *x + 1); v.push(3); println!("{:?} {:?}", o, v); }"#,
        "[2, 3] [1, 2, 3]\n",
    ),
    (
        "an_element_copied_out_of_a_slice",
        r#"fn main() { let mut v = vec!["a"]; let s: &[&str] = &v; let x = s[0]; v.push("b"); println!("{} {}", x, v.len()); }"#,
        "a 2\n",
    ),
    (
        "an_associated_type_that_holds_nothing",
        r#"fn main() { let mut v = vec![1]; let a = make::<N>(&v); v.push(2); println!("{} {}", a, v.len()); }"#,
        "1 2\n",
    ),
    (
        "an_rc_clone_storing_values",
        r#"fn main() { let c = Rc::new(RefCell::new(Vec::new())); let c2 = Rc::clone(&c); let mut x = vec![1]; c2.borrow_mut().push(x.len()); add(Rc::clone(&c), x.len() + 1); x.push(1); println!("{:?} {:?}", c.borrow(), x); }"#,
        "[1, 2] [1, 1]\n",
    ),
    (
        "a_loop_overwriting_what_drops_nothing",
        r#"fn main() { let mut v = vec![1]; let mut o = None; for _ in 0..2 { o = Some(F { v: &mut v }); } if let Some(g) = o { g.v.push(3); } println!("{:?}", v); }"#,
        "[1, 3]\n",
    ),
    (
        "a_loop_borrowing_anew_each_turn",
        r#"fn main() { let mut v = vec![1]; let mut last = None; for _ in 0..3 { last = Some(&mut v); } if let Some(l) = last { l.push(2); } println!("{:?}", v); }"#,
        "[1, 2]\n",
    ),
    (
        "a_loop_pushing_shared_borrows",
        r#"fn main() { let v = vec![1]; let mut gs = Vec::new(); for _ in 0..2 { gs.push(&v); } println!("{}", gs.len()); }"#,
        "2\n",
    ),
    (
        "an_option_overwritten_before_the_change",
        r#"fn main() { let mut v = vec![1]; let mut h = Some(H(&v)); h = None; v.push(2); println!("{} {}", v.len(), h.is_none()); }"#,
        "drop 1\n2 true\n",
    ),
    (
        "a_value_overwritten_with_another_borrow",
        r#"fn main() { let mut v = vec![1]; let w = vec![2, 3]; let mut h = H(&v); h = H(&w); v.push(2); println!("{}", h.0.len()); }"#,
        "drop 1\n2\ndrop 2\n",
    ),
    (
        "a_reference_pointed_elsewhere",
        r#"fn main() { let mut v = vec![1]; let w = vec![2]; let mut r = &v; println!("{}", r.len()); r = &w; v.push(2); println!("{} {}", r.len(), v.len()); }"#,
        "1\n1 2\n",
    ),
    (
        "a_promoted_constant_borrowed_by_an_assignment",
        r#"fn main() { let r = &5; let s; s = &0; println!("{} {}", r, s); }"#,
        "5 0\n",
    ),
    (
        "a_swap_beside_a_value_that_holds_no_reference",
        r#"fn bump(n: &mut i32, h: &mut Option<&Vec<i32>>) { *n += 1; if n == &mut 5 { *h = None; } } fn main() { let mut a = vec![1]; let mut n = 0; let mut h = Some(&a); bump(&mut n, &mut h); a.push(2); println!("{} {}", n, a.len()); }"#,
        "1 2\n",
    ),
    (
        "a_swap_of_values_that_hold_no_loan",
        r#"fn main() { let mut a = vec![1]; let mut x = vec![1]; let mut y = vec![2]; let h = Some(&a); std::mem::swap(&mut x, &mut y); println!("{:?}", h); a.push(1); println!("{:?} {:?} {}", x, y, a.len()); }"#,
        "Some([1])\n[2] [1] 2\n",
    ),
    (
        "both_swapped_options_cleared",
        r#"fn main() { let mut a = vec![1]; let b = vec![2]; let mut h = Some(&a); let mut c = Some(&b); std::mem::swap(&mut h, &mut c); h = None; c = None; a.push(1); println!("{:?} {:?} {}", c, h, a.len()); }"#,
        "None None 2\n",
    ),
    (
        "a_vec_made_anew_in_a_loop",
        r#"fn main() { let mut a = 1; let mut v: Vec<&mut i32> = vec![]; for _ in 0..2 { v = Vec::new(); v.push(&mut a); } println!("{}", v.len()); }"#,
        "1\n",
    ),
    (
        "a_vec_made_anew_by_vec_in_a_loop",
        r#"fn main() { let mut a = 1; let mut v: Vec<&mut i32> = vec![]; for _ in 0..2 { v = vec![]; v.push(&mut a); } println!("{}", v.len()); }"#,
        "1\n",
    ),
    (
        "a_vec_made_anew_then_filled_through_a_reference",
        r#"fn main() { let mut a = 1; let mut v: Vec<&mut i32> = vec![]; for _ in 0..2 { v = vec![]; { let w = &mut v; w.push(&mut a); } } println!("{}", v.len()); }"#,
        "1\n",
    ),
    (
        "a_vec_filled_in_a_loop_then_moved",
        r#"fn main() { let mut a = vec![1]; let mut v: Vec<&mut Vec<i32>> = vec![]; for _ in 0..2 { let mut w = vec![]; w.push(&mut a); v = w; } println!("{}", v.len()); }"#,
        "1\n",
    ),
    (
        "an_option_of_a_reference_cleared",
        r#"fn main() { let mut v = vec![1]; let mut h = Some(P(&v)); println!("{}", h.is_some()); h = None; v.push(2); println!("{} {}", v.len(), h.is_none()); }"#,
        "true\n2 true\n",
    ),
    (
        "a_blocks_tail_temporary_borrowed_by_a_let",
        r#"fn f() -> i32 { 3 } fn main() { let r = { &f() }; let s = { let n = 2; &(f() + n) }; println!("{} {}", r, s); }"#,
        "3 5\n",
    ),
    (
        "a_read_after_a_call_made_muts_last_use",
        r#"fn main() { let mut v = vec![1, 2, 3, 4]; let a = v.iter_mut().next().unwrap(); *a = 7; println!("{}", v.len()); let c = v.chunks_mut(2).next().unwrap(); c[1] = 8; println!("{:?}", v); }"#,
        "4\n[7, 8, 3, 4]\n",
    ),
    (
        "a_receivers_read_before_its_call",
        r#"fn main() { let mut v = vec![1usize]; v.push(v.len()); for _ in 0..2 { v.push(v.len()); let a = v.first_mut().unwrap(); *a += 1; } println!("{:?}", v); }"#,
        "[3, 1, 2, 3]\n",
    ),
    (
        "a_value_read_before_a_call_made_place",
        r#"fn main() { let mut v: Vec<usize> = vec![1, 2, 3]; *v.last_mut().unwrap() = v[0]; *v.first_mut().unwrap() += v.len(); *v.iter_mut().nth(1).unwrap() = v[2] + v.len(); println!("{:?}", v); }"#,
        "[4, 4, 1]\n",
    ),
    (
        "an_argument_read_through_the_receivers_index",
        r#"fn main() { let mut v = vec![1, 2]; v.push(v[0]); v.push(v.len()); let mut s = String::from("a"); s.push_str(&s.clone()); s.insert(s.len(), 'x'); println!("{:?} {}", v, s); }"#,
        "[1, 2, 1, 3] aax\n",
    ),
    (
        "assignments_evaluate_in_rustcs_order",
        r#"#[derive(Debug)] struct Acc(i32);
impl std::ops::AddAssign<i32> for Acc { fn add_assign(&mut self, o: i32) { self.0 += o; } }
fn p(s: &str, n: usize) -> usize { println!("{}", s); n }
fn slot<'a>(v: &'a mut Vec<usize>, s: &str) -> &'a mut usize { println!("{}", s); v.last_mut().unwrap() }
fn acc<'a>(v: &'a mut Vec<Acc>) -> &'a mut Acc { println!("acc place"); v.last_mut().unwrap() }
fn main() { let mut v = vec![1, 2]; *slot(&mut v, "place") = p("value", 5); *slot(&mut v, "place2") += p("value2", 1); let mut w = vec![Acc(1)]; *acc(&mut w) += p("acc value", 3) as i32; let mut s = String::from("ab"); s += &s.clone(); let mut t = Acc(1); t += t.0; println!("{:?} {:?} {} {:?}", v, w, s, t); }"#,
        "value\nplace\nvalue2\nplace2\nacc place\nacc value\n[1, 6] [Acc(4)] abab Acc(2)\n",
    ),
    (
        "call_made_results_that_hold_no_borrow",
        r#"fn main() { let mut v = vec![1, 2]; let n = v.iter_mut().count(); let m = v.first_mut().map(|x| *x); println!("{} {:?} {}", n, m, v.len()); }"#,
        "2 Some(1) 2\n",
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
