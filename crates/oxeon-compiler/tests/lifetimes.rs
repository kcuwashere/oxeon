//! Lifetimes in signatures, a variable's scope (E0597), and variables
//! declared without a value (`let x;`, E0381).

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

fn errors(src: &str) -> Vec<String> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// What a function returns borrows only what its signature says: written
/// lifetimes, or Rust's elision rules.
#[test]
fn results_borrow_what_signatures_say() {
    let src = "fn longest<'a>(a: &'a str, b: &'a str) -> &'a str { if a.len() > b.len() { a } else { b } }\n\
               fn first_word(s: &str) -> &str { s.split(' ').next().unwrap_or(\"\") }\n\
               fn pick<'a, 'b>(a: &'a str, _b: &'b str) -> &'a str { a }\n\
               struct View<'a> { text: &'a str }\n\
               impl<'a> View<'a> { fn get(&self) -> &'a str { self.text } }\n\
               fn main() {\n\
                   let s = String::from(\"hello world\");\n\
                   let w = first_word(&s);\n\
                   let l = longest(w, \"hi\");\n\
                   let v = View { text: &s };\n\
                   let r;\n\
                   { let b = String::from(\"y\"); r = pick(&s, &b); }\n\
                   println!(\"{} {} {} {}\", w, l, v.get(), r);\n\
               }\n";
    assert_eq!(run(src), "hello hello hello world hello world\n");
}

#[test]
fn a_borrow_cant_outlive_its_variable() {
    let e = errors(
        "fn first_word(s: &str) -> &str { s.split(' ').next().unwrap_or(\"\") }\n\
         fn main() { let w; { let s = String::from(\"a b\"); w = first_word(&s); } println!(\"{}\", w); }\n",
    );
    assert_eq!(e, ["`s` does not live long enough"]);
    let e = errors("fn main() { let w: &i32; { let s = 5; w = &s; } println!(\"{}\", w); }\n");
    assert_eq!(e, ["`s` does not live long enough"]);
}

/// A type without a lifetime parameter holds only `'static` references:
/// one built or changed from a borrow of a variable is rustc's E0597
/// ("this usage requires that `x` is borrowed for `'static`"). A borrowed
/// constant (`&5`) and a generic field (`Wrap<&i32>`) can hold others.
#[test]
fn a_type_without_lifetimes_holds_only_static_borrows() {
    let decls = "struct Plain { n: &'static i32 }\n\
                 enum Held { Ref(&'static str), Empty }\n\
                 struct Wrap<T>(T);\n";
    for main in [
        "fn main() { let x = 1; let p = Plain { n: &x }; println!(\"{}\", p.n); }",
        "fn main() { let s = String::from(\"a\"); let h = Held::Ref(s.as_str()); \
         if let Held::Ref(r) = h { println!(\"{r}\"); } }",
        "fn main() { let mut p = Plain { n: &1 }; let y = 2; p.n = &y; println!(\"{}\", p.n); }",
    ] {
        let e = errors(&format!("{decls}{main}\n"));
        assert_eq!(e.len(), 1, "{main}: {e:?}");
        assert!(e[0].ends_with("does not live long enough"), "{main}: {e:?}");
    }
    let src = format!(
        "{decls}fn main() {{ let p = Plain {{ n: &5 }}; let x = 3; let w = Wrap(&x); \
         let h = Held::Ref(\"lit\"); let _e = Held::Empty; \
         if let Held::Ref(r) = h {{ println!(\"{{}} {{}} {{r}}\", p.n, w.0); }} }}\n"
    );
    assert_eq!(run(&src), "5 3 lit\n");
}

/// A `Box<dyn Trait + 'a>` may hold borrows that live as long as `'a`
/// (a plain `Box<dyn Trait>` is `'static`): it holds them as any value
/// does, so it can't outlive what it borrows.
#[test]
fn a_dyn_with_a_lifetime_holds_borrows() {
    let src = "struct W<'a> { f: Box<dyn FnMut(i32) + 'a> }\n\
               fn main() { let mut v = vec![]; \
               { let mut w = W { f: Box::new(|x| v.push(x)) }; (w.f)(1); (w.f)(2); } \
               println!(\"{:?}\", v); \
               let y = 3; let g: Box<dyn Fn() -> i32 + '_> = Box::new(|| y + 1); \
               println!(\"{}\", g()); }\n";
    // rustc's output.
    assert_eq!(run(src), "[1, 2]\n4\n");
    for (main, error) in [
        // The box outlives `v` (rustc: `v` does not live long enough).
        (
            "fn main() { let mut w; { let mut v = vec![]; w = W { f: Box::new(|x| v.push(x)) }; \
             (w.f)(1); } (w.f)(2); }",
            "`v` does not live long enough",
        ),
        // Through a function's result.
        (
            "fn mk<'a>(y: &'a i32) -> Box<dyn Fn() + 'a> { Box::new(move || println!(\"{y}\")) }\n\
             fn main() { let f; { let y = 1; f = mk(&y); } f(); }",
            "`y` does not live long enough",
        ),
        // Stored in a `Vec` through a `&mut`.
        (
            "fn keep<'a>(s: &mut Vec<Box<dyn Fn() + 'a>>, x: &'a i32) { s.push(Box::new(move || println!(\"{x}\"))); }\n\
             fn main() { let mut s = Vec::new(); { let x = 3; keep(&mut s, &x); } for f in &s { f(); } }",
            "`x` does not live long enough",
        ),
    ] {
        let e = errors(&format!(
            "struct W<'a> {{ f: Box<dyn FnMut(i32) + 'a> }}\n{main}\n"
        ));
        assert_eq!(e, [error], "{main}");
    }
}

/// A method returning a field's lifetime (`first(&self) -> &'a str` of
/// `L<'a, 'b>`) borrows only what the fields naming it hold, as rustc's
/// lifetimes say: the result may outlive what `'b`'s field borrows.
#[test]
fn a_result_borrows_only_the_fields_its_lifetime_names() {
    let decls = "struct L<'a, 'b> { a: &'a str, b: &'b str }\n\
                 impl<'a, 'b> L<'a, 'b> {\n\
                     fn first(&self) -> &'a str { self.a }\n\
                     fn second(&self) -> &'b str { self.b }\n\
                 }\n\
                 fn by_ref<'p, 'q>(l: &L<'p, 'q>) -> &'p str { l.a }\n\
                 struct O<'a, 'b> { inner: L<'a, 'b>, z: u8 }\n";
    let src = format!(
        "{decls}fn main() {{ let a = String::from(\"A\"); let r; let s; \
         {{ let b = String::from(\"B\"); let l = L {{ a: &a, b: &b }}; \
         r = l.first(); s = by_ref(&l); println!(\"{{}}\", l.second()); }} \
         println!(\"{{r}} {{s}}\"); }}\n"
    );
    // rustc's output.
    assert_eq!(run(&src), "B\nA A\n");
    // rustc: `b` does not live long enough, each.
    for main in [
        // The other field's lifetime.
        "r = l.second(); println!(\"{}\", l.first());",
        // The field was changed after the struct was made.
        "let mut l = L { a: &a, b: &a }; l.a = &b; r = l.first();",
        // A free function's argument, its fields the other way round.
        "let l = L { a: &b, b: &a }; r = by_ref(&l);",
        // A struct inside a larger value: the rule is for the whole
        // struct only.
        "let o = O { inner: L { a: &b, b: &a }, z: 0 }; r = o.inner.first();",
        "let arr = [L { a: &b, b: &a }]; r = arr[0].first();",
        "let t = (L { a: &b, b: &a }, 0); r = t.0.first();",
        // Struct update syntax.
        "let base = L { a: &b, b: &a }; let l = L { b: &a, ..base }; r = l.first();",
    ] {
        let src = format!(
            "{decls}fn main() {{ let a = String::from(\"A\"); let r; \
             {{ let b = String::from(\"B\"); let l = L {{ a: &a, b: &b }}; {main} }} \
             println!(\"{{r}}\"); }}\n"
        );
        let e = errors(&src);
        assert_eq!(e, ["`b` does not live long enough"], "{main}");
    }
}

/// What rustc promotes to `'static` (borrowed constants: arrays, tuples,
/// unit structs, `const` items, `Some(&5)`), and a generic field beside a
/// `'static` one, can be kept in a type without a lifetime parameter.
#[test]
fn promoted_constants_and_generic_fields_beside_static_ones() {
    let src = "struct P { n: &'static [i32] }\n\
               struct T { t: &'static (i32, i32) }\n\
               struct U;\n\
               struct H { u: &'static U }\n\
               const C: [i32; 2] = [3, 4];\n\
               struct O { o: Option<&'static i32> }\n\
               struct G<X> { s: &'static str, t: X }\n\
               enum E<X> { Both(&'static str, X) }\n\
               fn main() {\n\
                   let a = P { n: &[1, 2] };\n\
                   let b = T { t: &(1, 2) };\n\
                   let c = H { u: &U };\n\
                   let d = P { n: &C };\n\
                   let e = O { o: Some(&5) };\n\
                   let x = 7;\n\
                   let g = G { s: \"a\", t: &x };\n\
                   let E::Both(s, t) = E::Both(\"b\", &x);\n\
                   let _ = c.u;\n\
                   println!(\"{:?} {:?} {:?} {:?} {} {} {} {}\", a.n, b.t, d.n, e.o, g.s, g.t, s, t);\n\
               }\n";
    // rustc's output.
    assert_eq!(run(src), "[1, 2] (1, 2) [3, 4] Some(5) a 7 b 7\n");
}

/// A `let`'s temporaries are dropped at its end, so a borrow of one
/// can't outlive the statement (E0716); `&make()` and the like are kept
/// as long as the variable, as Rust keeps them.
#[test]
fn a_borrow_cant_outlive_a_temporary() {
    let e = errors("fn main() { let x = String::from(\"abc\").as_str(); println!(\"{}\", x); }\n");
    assert_eq!(e, ["temporary value dropped while borrowed"]);
    let src = "fn main() {\n\
                   let a: &str = &String::from(\"a\");\n\
                   let b = &String::from(\"bc\")[1..];\n\
                   let c = (&String::from(\"c\"), 1);\n\
                   let d = Some(&String::from(\"d\"));\n\
                   let e = if a.len() > 0 { &String::from(\"e\") } else { &String::from(\"f\") };\n\
                   let n = String::from(\"xyz\").as_str().len();\n\
                   println!(\"{} {} {} {:?} {} {}\", a, b, c.0, d, e, n);\n\
               }\n";
    assert_eq!(run(src), "a c c Some(\"d\") e 3\n");
}

/// A `&` of a constant expression is promoted to a `'static` place, as
/// rustc's constant promotion does: it borrows no temporary, so a loop
/// storing it doesn't overwrite a borrowed value (was E0506), and it can be
/// returned (was E0515). A value rustc doesn't promote (a call's result, a
/// cell, a `&mut` but of `[]`) still ends with its statement (E0716).
#[test]
fn constant_borrows_are_promoted() {
    let src = r#"
const K: i32 = 4;
fn five() -> &'static i32 { &5 }
fn sums() -> &'static i32 { &(K * 2 + -1) }
fn pair() -> &'static ((i32, u8), [bool; 2]) { &((1, 2), [true, false]) }
fn halves() -> &'static [i32; 3] { &[9 / 2, 9 % 2, (K as u8) as i32] }
fn max() -> &'static i32 { &i32::MAX }
fn none() -> &'static mut [String; 0] { &mut [] }
fn main() {
    let mut c: Vec<&i32> = Vec::new();
    let p = &mut c;
    for _ in 0..2 { p.push(&0); }
    println!("{:?}", c);
    let r: &'static i32 = &(1 + 2);
    let s: &'static str = *&"hi";
    let mut v: Vec<&mut [i32; 0]> = Vec::new();
    v.push(&mut []);
    println!("{} {} {} {} {:?} {:?} {} {} {}", r, s, five(), sums(), pair(), halves(), max(), none().len(), v.len());
}
"#;
    // rustc's output.
    assert_eq!(
        run(src),
        "[0, 0]\n3 hi 5 7 ((1, 2), [true, false]) [4, 1, 4] 2147483647 0 1\n"
    );
    for (value, ty) in [
        ("String::new()", "String"),
        ("std::cell::Cell::new(0)", "std::cell::Cell<i32>"),
        ("vec![1]", "Vec<i32>"),
        ("mut 0", "&mut i32"),
    ] {
        let ty = if ty.starts_with('&') {
            ty.to_owned()
        } else {
            format!("&{ty}")
        };
        let src = format!(
            "fn main() {{ let mut v: Vec<{ty}> = Vec::new(); v.push(&{value}); println!(\"{{}}\", v.len()); }}\n"
        );
        assert_eq!(
            errors(&src),
            ["temporary value dropped while borrowed"],
            "{value}"
        );
    }
}

/// `let x;` then one assignment on each path initializes it; a second one,
/// or a use before one, is an error.
#[test]
fn variables_declared_without_a_value() {
    let src = "fn main() {\n\
                   let mut t = 0;\n\
                   for i in 0..3 { let x; x = i * 2; t += x; }\n\
                   let y;\n\
                   if t > 2 { y = 1; } else { y = 2; }\n\
                   let z; { z = 5; }\n\
                   println!(\"{} {} {}\", t, y, z);\n\
               }\n";
    assert_eq!(run(src), "6 1 5\n");
    assert_eq!(
        errors("fn main() { let r; r = 5; r = 6; println!(\"{}\", r); }\n"),
        ["cannot assign twice to immutable variable `r`"]
    );
    assert_eq!(
        errors("fn main() { let x: i32; let c = true; if c { x = 1; } println!(\"{}\", x); }\n"),
        ["used binding `x` is possibly-uninitialized"]
    );
}

/// A function's body is checked against its signature: a result can only
/// borrow the parameters its lifetime names.
#[test]
fn bodies_keep_to_their_lifetimes() {
    assert_eq!(
        errors(
            "fn pick<'a, 'b>(a: &'a str, b: &'b str) -> &'a str { if a.len() > 1 { a } else { b } }\nfn main() {}\n"
        ),
        ["the result borrows `b`, but the signature doesn't say it can"]
    );
    // What a parameter points to has its own lifetime; `'static` goes
    // anywhere; using a parameter without returning it is fine.
    let src = "struct View<'a> { text: &'a str }\n\
               impl<'a> View<'a> { fn get(&self) -> &'a str { self.text } }\n\
               struct Noisy(&'static str);\n\
               fn make(name: &'static str) -> Noisy { Noisy(name) }\n\
               fn longer<'a, 'b>(a: &'a str, b: &'b str) -> &'a str { if b.len() > 0 { a } else { &a[1..] } }\n\
               fn main() {\n\
                   let s = String::from(\"abc\");\n\
                   let v = View { text: &s };\n\
                   println!(\"{} {} {}\", v.get(), make(\"n\").0, longer(&s, \"x\"));\n\
               }\n";
    assert_eq!(run(src), "abc n abc\n");
}

#[test]
fn a_result_needs_something_to_borrow() {
    assert_eq!(
        errors(
            "fn none() -> &str { \"x\" }\nfn both(a: &str, b: &str) -> &str { a }\nfn main() {}\n"
        ),
        ["missing lifetime specifier", "missing lifetime specifier"]
    );
}

/// A borrow stored through a `&mut` argument (`v.push(&s)`) lasts as long
/// as what it's stored in; one the signature gives a lifetime of its own
/// (`fn feed(&mut self, s: &str)`) only lasts the call.
#[test]
fn borrows_stored_through_mut_references() {
    assert_eq!(
        errors(
            "fn main() { let mut v: Vec<&String> = Vec::new(); { let s = String::from(\"a\"); v.push(&s); } println!(\"{}\", v.len()); }\n"
        ),
        ["`s` does not live long enough"]
    );
    let src = "struct P<'a> { last: &'a str }\n\
               impl<'a> P<'a> { fn feed(&mut self, s: &str) -> usize { s.len() } }\n\
               fn main() {\n\
                   let t = String::from(\"q\");\n\
                   let mut p = P { last: &t };\n\
                   let n;\n\
                   { let line = String::from(\"ab\"); n = p.feed(&line); }\n\
                   println!(\"{} {}\", p.last, n);\n\
               }\n";
    assert_eq!(run(src), "q 2\n");
}

/// `'a: 'b` (in the parameters or `where`) lets a result of lifetime `'b`
/// borrow a parameter of lifetime `'a`; then a caller's borrow passed for
/// `'a` lasts as long as the result.
#[test]
fn outlives_bounds() {
    let src = "fn f<'a: 'b, 'b>(a: &'a str, _b: &'b str) -> &'b str { a }\n\
               fn g<'a, 'b>(a: &'a str, _b: &'b str) -> &'b str where 'a: 'b { a }\n\
               fn main() { println!(\"{} {}\", f(\"x\", \"y\"), g(\"p\", \"q\")); }\n";
    assert_eq!(run(src), "x p\n");
    assert_eq!(
        errors("fn h<'a, 'b>(a: &'a str, _b: &'b str) -> &'b str { a }\nfn main() {}\n"),
        ["the result borrows `a`, but the signature doesn't say it can"]
    );
    assert_eq!(
        errors(
            "fn f<'a: 'b, 'b>(a: &'a str, _b: &'b str) -> &'b str { a }\n\
             fn main() { let r; { let s = String::from(\"x\"); r = f(&s, \"y\"); } println!(\"{}\", r); }\n"
        ),
        ["`s` does not live long enough"]
    );
}

/// A reference stored through another (`*p = &a[1]`, and `each_ref`, which
/// fills its array so) borrows what it points to for as long as where it
/// was stored is used (E0506).
#[test]
fn references_stored_through_references_borrow() {
    assert_eq!(
        errors(
            "fn main() { let mut a = [1, 2, 3]; let r = a.each_ref(); a[0] = 5; println!(\"{:?}\", r); }\n"
        ),
        ["cannot borrow `a` as mutable because it is also borrowed"]
    );
    assert_eq!(
        errors(
            "fn main() { let mut a = [1, 2, 3]; let mut r = [&0, &0]; let p = &mut r[0]; *p = &a[1]; a[0] = 5; println!(\"{:?}\", r); }\n"
        ),
        ["cannot borrow `a` as mutable because it is also borrowed"]
    );
    let src = "fn main() { let mut a = [1, 2, 3]; let r = a.each_ref(); println!(\"{:?}\", r); a[0] = 5; println!(\"{:?}\", a); }\n";
    assert_eq!(run(src), "[1, 2, 3]\n[5, 2, 3]\n");
    // An array filled anew in each turn of a loop (by `each_ref`, `[x; N]`
    // or a long array's `clone`) holds only that turn's borrows.
    let src = "#[derive(Clone)]\n\
               struct W<'a>([&'a i32; 40]);\n\
               fn main() {\n\
                   let mut t = 0;\n\
                   for k in 0..3 {\n\
                       let b = [k, k + 1];\n\
                       let r = b.each_ref();\n\
                       let w = W([&b[0]; 40]);\n\
                       let c = w.clone();\n\
                       t += *r[1] + *c.0[39];\n\
                   }\n\
                   println!(\"{}\", t);\n\
               }\n";
    assert_eq!(run(src), "9\n");
}

/// `&v[i]` borrows `v`, as in Rust: pushing to `v` while it's used is an
/// error (E0502), since the push may move the elements. An element read
/// out of it (`parts[i]`, a `&str`) borrows what `v` holds, not `v`.
#[test]
fn an_element_of_a_vec_borrows_the_vec() {
    assert_eq!(
        errors(
            "fn main() { let mut v = vec![1, 2]; let first = &v[0]; v.push(3); println!(\"{}\", first); }\n"
        ),
        ["cannot borrow `v` as mutable because it is also borrowed"]
    );
    let src = "fn first<'a>(text: &'a str) -> &'a str { let parts: Vec<&str> = text.split(' ').collect(); parts[0] }\n\
               fn main() { let mut v = vec![1, 2]; let a = v[0]; v.push(a); let r = &mut v[1]; *r += 1; println!(\"{:?} {}\", v, first(\"x y\")); }\n";
    assert_eq!(run(src), "[1, 3, 1] x\n");
}

/// `a[1] += a[0]`: a built-in compound assignment reads its right side
/// first, and built-in indexing (arrays, slices) reads the index before it
/// borrows the element, so neither conflicts with the place changed (as in
/// Rust). A `Vec`'s index is read after `index_mut` borrows it: an error
/// (E0502), as in Rust. Expected output from rustc.
#[test]
fn compound_assignment_reads_before_it_borrows() {
    let src = r#"struct P { x: i32 }
fn main() {
    let mut a = [1, 2, 3];
    a[1] += a[0];
    a[a[0]] += 1;
    let i = 2;
    a[i] *= a[i - 1];
    a[a.len() - 1] += 1;
    println!("{:?}", a);
    let mut v = vec![1, 2, 3];
    v[1] += v[0];
    println!("{:?}", v);
    let s: &mut [i32] = &mut [5, 6, 7];
    s[2] -= s[0];
    s[s[0] as usize - 5] += 1;
    println!("{:?}", s);
    let mut ps = [P { x: 1 }, P { x: 10 }];
    let (i, j) = (0, 1);
    ps[i].x += ps[j].x;
    let mut vs = vec![P { x: 1 }, P { x: 10 }];
    vs[i].x += vs[j].x;
    println!("{} {}", ps[0].x, vs[0].x);
    let mut m = [[1, 2], [3, 4]];
    m[1][0] += m[0][1];
    let mut w = [1u128, 2];
    w[1] += w[0];
    println!("{:?} {:?}", m, w);
}
"#;
    assert_eq!(
        run(src),
        "[1, 4, 13]\n[1, 3, 3]\n[6, 6, 2]\n11 11\n[[1, 2], [5, 4]] [1, 3]\n"
    );
    assert_eq!(
        errors("fn main() { let mut v = vec![1usize, 2, 3]; v[v[0]] += 1; }\n"),
        ["cannot use `v` because it was mutably borrowed"]
    );
}

/// `&v[a..b]` of a `Vec` or a `String` borrows it, as in Rust: changing
/// it while the slice is used is an error (E0502), and so is returning a
/// slice of a local one (E0515). Slices through references, of slices,
/// and returned from what they borrow, work as before.
#[test]
fn a_slice_of_a_vec_borrows_the_vec() {
    assert_eq!(
        errors(
            "fn main() { let mut v = vec![1, 2, 3]; let s = &v[0..2]; v.push(4); println!(\"{:?}\", s); }\n"
        ),
        ["cannot borrow `v` as mutable because it is also borrowed"]
    );
    assert_eq!(
        errors(
            "fn main() { let mut st = String::from(\"hello\"); let s = &st[0..2]; st.push('x'); println!(\"{}\", s); }\n"
        ),
        ["cannot borrow `st` as mutable because it is also borrowed"]
    );
    assert_eq!(
        errors(
            "fn local() -> &'static [i32] { let v = vec![1, 2, 3]; &v[..2] }\nfn main() { println!(\"{:?}\", local()); }\n"
        ),
        ["cannot return a reference to `v`, which is local to this function"]
    );
    let src = r#"fn first_two(v: &Vec<i32>) -> &[i32] { &v[..2] }
fn tail(v: &mut Vec<i32>) -> &mut [i32] { &mut v[1..] }
fn word(s: &String) -> &str { &s[..3] }
fn main() {
    let mut v = vec![1, 2, 3, 4];
    let s = &v[..];
    let t = &s[1..3];
    println!("{:?} {:?} {:?}", first_two(&v), t, &t[1..]);
    tail(&mut v)[0] = 7;
    let st = String::from("hello");
    let w = word(&st);
    let parts: Vec<&str> = st.split('l').collect();
    let p = &parts[1..];
    println!("{:?} {} {:?}", v, w, p);
}
"#;
    assert_eq!(
        run(src),
        "[1, 2] [2, 3] [3]\n[1, 7, 3, 4] hel [\"\", \"o\"]\n"
    );
}

/// A format string's arguments are borrowed together until the text is
/// made, as Rust's `format_args!` holds them: a later argument can't
/// borrow what an earlier one borrows (E0499, E0502), and arguments that
/// don't conflict still compile.
#[test]
fn format_arguments_are_borrowed_together() {
    let conflicts = [
        "let mut it = vec![1, 2].into_iter().peekable(); println!(\"{:?} {:?}\", it.peek(), it.next());",
        "let mut v = vec![1, 2, 3]; let first = &v[0]; println!(\"{} {:?}\", first, v.pop());",
        "let mut v = vec![1, 2, 3]; let r = &mut v; println!(\"{:?} {}\", r, v.len());",
        "let mut v = vec![1, 2, 3]; let s = format!(\"{:?} {:?}\", v.first(), v.pop()); println!(\"{s}\");",
    ];
    for body in conflicts {
        let src = format!("fn main() {{ {body} }}");
        let errs = errors(&src);
        assert!(
            errs.iter()
                .any(|e| e.contains("borrow") || e.contains("borrowed")),
            "{body}: {errs:#?}"
        );
    }
    let out = run(r#"
fn main() {
    let mut it = vec![1, 2, 3].into_iter();
    println!("{} {}", it.next().unwrap(), it.next().unwrap());
    let mut v = vec![String::from("a")];
    println!("{} {:?} {}", v.len(), v.first(), v[0]);
    let r = &mut v;
    r.push(String::from("b"));
    println!("{:?} {}", v.pop(), v.len());
}
"#);
    assert_eq!(out, "1 2\n1 Some(\"a\") a\nSome(\"b\") 1\n");
}

/// An iterator borrows what it iterates (a type with a lifetime holds a
/// borrow, as in Rust): changing the list while one is in use is an error
/// (`iter`, `iter_mut`, `windows`, and adapters of them), and one used up
/// first isn't.
#[test]
fn iterators_borrow_what_they_iterate() {
    for body in [
        "let mut it = v.iter(); v.push(3); println!(\"{:?}\", it.next());",
        "let m = v.iter_mut(); v.push(3); m.count();",
        "let w = v.windows(2); v.push(3); println!(\"{}\", w.count());",
        "let it = v.iter().map(|x| x * 2); v.push(3); println!(\"{}\", it.count());",
    ] {
        let src = format!("fn main() {{ let mut v = vec![1, 2]; {body} }}");
        let errs = errors(&src);
        assert!(
            errs.iter().any(|e| e.contains("borrow")),
            "{body}: {errs:#?}"
        );
    }
    let out = run(
        "fn main() { let mut v = vec![1, 2]; let n = v.iter().count(); v.push(3); println!(\"{n} {}\", v.len()); }",
    );
    assert_eq!(out, "2 3\n");
}

/// A reference in a struct's or enum's field needs a lifetime (E0106),
/// as in Rust; one in a `fn(&str)` field's parameters doesn't.
#[test]
fn reference_fields_need_lifetimes() {
    assert_eq!(
        errors(
            "struct S { r: &str, v: Vec<&u8> }\nenum E { A(&'static str), B(fn(&str) -> usize) }\nfn main() { let _ = E::A(\"x\"); }\n"
        ),
        ["missing lifetime specifier", "missing lifetime specifier"]
    );
}

/// A struct or enum without a lifetime parameter holds no borrow but
/// through its type arguments: its references are `'static`. An error of
/// such a type returned by `?` doesn't keep what the call borrowed (it
/// was E0515); one with a lifetime, or a type argument that borrows,
/// still does.
#[test]
fn static_fields_hold_no_borrow() {
    let src = r#"
use std::collections::HashMap;
#[derive(Debug)]
enum ConfigError { Missing(&'static str) }
fn get_len(text: &str) -> Result<usize, ConfigError> {
    let map: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).collect();
    let get = |k: &'static str| map.get(k).copied().ok_or(ConfigError::Missing(k));
    let v = get("a")?;
    Ok(v.len())
}
pub fn main() { println!("{:?} {:?}", get_len("a=xyz"), get_len("b=1")); }
"#;
    assert_eq!(run(src), "Ok(3) Err(Missing(\"a\"))\n");
    let errs = errors(
        "struct H<'a> { r: &'a str }\nstruct W<T> { t: T }\nfn bad1() -> H<'static> { let s = String::from(\"x\"); H { r: &s } }\nfn bad2() -> W<&'static str> { let s = String::from(\"y\"); W { t: s.as_str() } }\nfn main() { let _ = (bad1().r, bad2().t); }\n",
    );
    assert_eq!(
        errs,
        [
            "cannot return a reference to `s`, which is local to this function",
            "cannot return a reference to `s`, which is local to this function"
        ]
    );
}
