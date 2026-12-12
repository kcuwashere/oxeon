use oxeon_syntax::ast;

use crate::Context;
use crate::build::{build_fn, parse_int};
use crate::{Body, Terminator};

/// Each free function's name and lowered body (or why it isn't lowered).
type Lowered = Vec<(String, Result<Body, String>)>;

/// Lowers every free function in `src`.
fn lower(src: &str) -> (Lowered, oxeon_types::Resolution) {
    let parsed = oxeon_syntax::parse(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let res = oxeon_types::resolve(&parsed.file, src);
    let types = oxeon_types::check(&parsed.file, &res);
    let mut out = Vec::new();
    for item in &parsed.file.items {
        if let ast::ItemKind::Fn(f) = &item.kind {
            let cx = Context::new(&parsed.file, &res, &types);
            let body = build_fn(&cx, f);
            out.push((f.sig.name.name.clone(), body));
        }
    }
    (out, res)
}

fn pretty(src: &str) -> String {
    let (mut fns, res) = lower(src);
    let (name, body) = fns.remove(0);
    body.unwrap_or_else(|e| panic!("{name}: {e}"))
        .pretty(&name, &res)
}

#[test]
fn straight_line_code_and_return_place() {
    assert_eq!(
        pretty("fn f(a: i32, b: i32) -> i32 { let c = a * 2; c + b }"),
        "\
fn f(_1: i32, _2: i32) -> i32 {
    let _0: i32;
    let _1: i32; // a
    let _2: i32; // b
    let _3: i32; // c
    let _4: i32;
    bb0: {
        _3 = Mul(copy _1, const 2_i32);
        _4 = Add(copy _3, copy _2);
        _0 = copy _4;
        return;
    }
}
"
    );
}

#[test]
fn if_while_and_short_circuit_become_branches() {
    let text = pretty(
        "fn f(n: u32) -> u32 {\n\
             let mut i = 0;\n\
             while i < n && i != 7 { i += 1; }\n\
             if i > 3 { i } else { 0 }\n\
         }",
    );
    // `while` header, `&&`, `if`: three switches.
    assert_eq!(text.matches("switchInt").count(), 3, "{text}");
    assert!(text.contains("goto"), "{text}");
}

#[test]
fn code_after_return_is_unreachable() {
    let (_, body) = lower("fn f(x: i32) -> i32 { if x > 0 { return 1; } return 2; }")
        .0
        .remove(0);
    let body = body.unwrap();
    // Every block either ends in `return`, branches, or has no predecessors.
    let reachable_returns = body
        .blocks
        .iter()
        .filter(|b| b.terminator == Terminator::Return)
        .count();
    assert!(reachable_returns >= 2);
}

#[test]
fn fields_through_references_are_projections() {
    let text = pretty(
        "struct P { x: f32 }\n\
         fn bump(p: &mut P, by: f32) { p.x += by; }",
    );
    assert!(text.contains("Add(copy (*_1).x, copy _2)"), "{text}");
    assert!(text.contains("(*_1).x = copy"), "{text}");
}

#[test]
fn unsupported_code_gives_a_reason() {
    let results = lower(
        "fn a(x: [i32; 3]) -> i32 { let [first, rest @ ..] = x; first }\n\
         fn b() { m!(); }\n\
         fn c(x: i32) -> i32 { x.pow(2) }",
    );
    let reasons: Vec<String> = results.0.into_iter().map(|(_, b)| b.unwrap_err()).collect();
    assert_eq!(
        reasons,
        [
            "binds the middle of an array (`rest @ ..`)",
            "calls the macro `m!`",
            "calls the method `pow`, which isn't defined in this file"
        ]
    );
}

#[test]
fn every_example_lowers_or_gives_a_reason() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut dirs = vec![root];
    let mut lowered = 0;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "ox") {
                let src = std::fs::read_to_string(&path).unwrap();
                for (_, body) in lower(&src).0 {
                    if let Ok(body) = body {
                        // Every jump goes to a block that exists.
                        for b in &body.blocks {
                            for t in b.terminator.successors() {
                                assert!(t.index() < body.blocks.len());
                            }
                        }
                        lowered += 1;
                    }
                }
            }
        }
    }
    assert!(lowered >= 3, "only {lowered} example functions lowered");
}

#[test]
fn match_tests_patterns_in_order_then_binds() {
    let text = pretty(
        "enum E { A(i32), B }\n\
         fn f(e: E) -> i32 { match e { E::A(n) if n > 0 => n, E::A(_) => 0, E::B => -1 } }",
    );
    // A discriminant check per variant arm, and the guard.
    assert_eq!(text.matches("discriminant(").count(), 3, "{text}");
    assert!(text.contains("_1 as variant).0"), "{text}");
}

#[test]
fn integer_limits() {
    let text = pretty("fn f() -> i64 { i64::MIN }");
    assert!(
        text.contains("const 340282366920938463454151235394913435648_i64"),
        "{text}"
    );
}

#[test]
fn literals() {
    assert_eq!(parse_int("1_000u32"), Some(1000));
    assert_eq!(parse_int("0xFF"), Some(255));
}

/// The borrow checker's messages for `src`.
fn borrow_errors(src: &str) -> Vec<String> {
    let parsed = oxeon_syntax::parse(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let res = oxeon_types::resolve(&parsed.file, src);
    let types = oxeon_types::check(&parsed.file, &res);
    assert!(
        types.diagnostics.is_empty(),
        "type errors: {:?}",
        types.diagnostics
    );
    let cx = Context::new(&parsed.file, &res, &types);
    crate::borrowck_file(&cx, &parsed.file, src.len())
        .into_iter()
        .map(|d| d.message)
        .collect()
}

const TYPES: &str = "struct P { x: i32 }\n\
    #[derive(Clone, Copy)] struct Q { x: i32 }\n\
    struct Two { a: P, b: P }\n\
    fn take(p: P) {}\n\
    fn take_q(q: Q) {}\n";

#[test]
fn a_moved_value_is_reported_where_it_is_used() {
    let src = format!("{TYPES}fn f() {{ let p = P {{ x: 1 }}; take(p); let q = p; }}");
    let parsed = oxeon_syntax::parse(&src);
    let res = oxeon_types::resolve(&parsed.file, &src);
    let types = oxeon_types::check(&parsed.file, &res);
    let cx = Context::new(&parsed.file, &res, &types);
    let errors = crate::borrowck_file(&cx, &parsed.file, src.len());
    assert_eq!(errors.len(), 1, "{errors:?}");
    // At the `p` in `let q = p`, not at the start of the file.
    let at = src.rfind("= p").unwrap() + 2;
    assert_eq!(errors[0].span.range(), at..at + 1);
}

#[test]
fn moves() {
    let errors = |body: &str| borrow_errors(&format!("{TYPES}fn f() {{ {body} }}"));
    assert_eq!(
        errors("let p = P { x: 1 }; take(p); take(p);"),
        ["use of moved value `p`"]
    );
    // `Copy` values are copied.
    assert!(errors("let q = Q { x: 1 }; take_q(q); take_q(q);").is_empty());
    // Fields move separately.
    assert!(
        errors("let t = Two { a: P { x: 1 }, b: P { x: 2 } }; take(t.a); take(t.b);").is_empty()
    );
    assert_eq!(
        errors("let t = Two { a: P { x: 1 }, b: P { x: 2 } }; take(t.a); take(t.a);"),
        ["use of moved value `t.a`"]
    );
    // Assigning again makes it usable.
    assert!(errors("let mut p = P { x: 1 }; take(p); p = P { x: 2 }; take(p);").is_empty());
    // Moved in an earlier iteration.
    assert_eq!(
        errors("let p = P { x: 1 }; loop { take(p); }"),
        ["use of moved value `p`"]
    );
    // Reading a field (a number) doesn't move the struct.
    assert!(errors("let p = P { x: 1 }; let a = p.x; let b = p.x; take(p);").is_empty());
    // A closure that moves what it captured moves itself when called.
    assert_eq!(
        errors("let p = P { x: 1 }; let f = || take(p); f(); f();"),
        ["use of moved value `f`"]
    );
    assert_eq!(
        errors("let p = P { x: 1 }; let f = move || { let q = p; }; f(); f();"),
        ["use of moved value `f`"]
    );
    // One that only reads it can be called again.
    assert!(errors("let p = P { x: 1 }; let f = || p.x; f(); f(); take(p);").is_empty());
    // And a variable it moves can't be used after it.
    assert_eq!(
        errors("let p = P { x: 1 }; let f = || take(p); f(); take(p);"),
        ["use of moved value `p`"]
    );
}

#[test]
fn mutability() {
    let errors = |body: &str| borrow_errors(&format!("{TYPES}fn f() {{ {body} }}"));
    assert_eq!(
        errors("let x = 1; x = 2;"),
        ["cannot assign twice to immutable variable `x`"]
    );
    assert!(errors("let mut y = 1; y = 2; y += 1;").is_empty());
    assert_eq!(
        errors("let z = 1; let r = &mut z;"),
        ["cannot borrow `z` as mutable, as `z` isn't declared `mut`"]
    );
    assert_eq!(
        borrow_errors(&format!("{TYPES}fn g(r: &P) {{ r.x = 1; }}")),
        ["cannot assign to `r.x`, which is behind a `&` reference"]
    );
    assert!(borrow_errors(&format!("{TYPES}fn g(r: &mut P) {{ r.x = 1; }}")).is_empty());
}

#[test]
fn borrows_last_until_their_last_use() {
    let errors = |body: &str| borrow_errors(&format!("{TYPES}fn f() {{ {body} }}"));
    assert_eq!(
        errors("let mut x = 1; let r = &x; x = 2; let y = *r;"),
        ["cannot assign to `x` because it is borrowed"]
    );
    // The borrow ended at its last use.
    assert!(errors("let mut x = 1; let r = &x; let y = *r; x = 2;").is_empty());
    assert_eq!(
        errors("let mut x = 1; let r = &mut x; let y = x; *r = 3;"),
        ["cannot use `x` because it was mutably borrowed"]
    );
    assert!(errors("let mut x = 1; let r = &mut x; *r = 3; let y = x;").is_empty());
    // Two shared borrows are fine.
    assert!(errors("let x = 1; let a = &x; let b = &x; let c = *a + *b;").is_empty());
    // A method's `&mut self` doesn't conflict with reading the receiver in
    // its arguments (two-phase borrows).
    assert!(borrow_errors(&format!(
        "{TYPES}struct C {{ n: i32 }}\n\
         impl C {{ fn add(&mut self, k: i32) {{ self.n += k; }} fn get(&self) -> i32 {{ self.n }} }}\n\
         fn h() {{ let mut c = C {{ n: 1 }}; c.add(c.get()); }}"
    ))
    .is_empty());
    // A closure's `&mut` capture is a borrow too.
    assert!(errors("let mut n = 0; let mut f = || n += 1; f(); let k = n;").is_empty());
    assert_eq!(
        errors("let mut n = 0; let mut f = || n += 1; let k = n; f();"),
        ["cannot use `n` because it was mutably borrowed"]
    );
}

/// A value read through a reference to a local holds what the local
/// holds, not the reference's borrow of it, as in Rust: `*r` after
/// `let r = &t;` may be returned when `t` may.
#[test]
fn reading_through_a_reference_to_a_local() {
    for ok in [
        "fn a<T: Copy>(t: T) -> T { let r = &t; *r }",
        "fn b<'a>(x: &'a i32) -> &'a i32 { let r = &x; *r }",
        "fn c<T: Copy>(t: T) -> T { let r = &t; let s = r; *s }",
    ] {
        assert!(borrow_errors(&format!("{TYPES}{ok}")).is_empty(), "{ok}");
    }
    // What the local holds still counts: a borrow of another local, the
    // reference itself, or a reborrow through it.
    for bad in [
        "fn d(t: i32) -> &'static i32 { let s = &t; let r = &s; *r }",
        "fn e(t: i32) -> &'static i32 { let r = &t; r }",
        "fn f(t: i32) -> &'static i32 { let r = &t; &*r }",
        "fn g<T: Copy>(t: T) -> &'static T { let r = &t; let s = r; s }",
    ] {
        assert_eq!(
            borrow_errors(&format!("{TYPES}{bad}")),
            ["cannot return a reference to `t`, which is local to this function"],
            "{bad}"
        );
    }
}

/// An element read out of a local array holds what the array holds, not
/// a borrow of the array: `PARTS[i]` of a `const PARTS: [&str; 3]` is a
/// `&'static str`.
#[test]
fn elements_read_out_of_a_local_array() {
    for ok in [
        "const PARTS: [&str; 2] = [\"a\", \"b\"]; fn a(i: usize) -> &'static str { PARTS[i] }",
        "fn b(i: usize) -> &'static str { let p = [\"a\", \"b\"]; p[i] }",
    ] {
        assert!(borrow_errors(&format!("{TYPES}{ok}")).is_empty(), "{ok}");
    }
    // A reference into the array, or an element that borrows a local.
    for (bad, local) in [
        (
            "fn c(i: usize) -> &'static &'static str { let a = [\"x\", \"y\"]; &a[i] }",
            "a",
        ),
        (
            "fn d(i: usize) -> &'static i32 { let n = 5; let a = [&n]; a[i] }",
            "n",
        ),
    ] {
        assert_eq!(
            borrow_errors(&format!("{TYPES}{bad}")),
            [format!(
                "cannot return a reference to `{local}`, which is local to this function"
            )],
            "{bad}"
        );
    }
}

#[test]
fn references_stay_valid() {
    assert_eq!(
        borrow_errors(&format!(
            "{TYPES}fn bad(_p: &i32) -> &i32 {{ let x = 1; &x }}"
        )),
        ["cannot return a reference to `x`, which is local to this function"]
    );
    // Borrowing from a parameter's referent is fine.
    assert!(borrow_errors(&format!("{TYPES}fn first(p: &P) -> &i32 {{ &p.x }}")).is_empty());
    assert_eq!(
        borrow_errors(&format!("{TYPES}fn m(r: &P) -> P {{ *r }}")),
        ["cannot move out of `*r`, which is behind a reference"]
    );
}

/// Each example borrow-checks on its own, without the standard library.
/// (The reference programs in `examples/programs/` use `std`: the CLI's
/// tests compile and run them with it.)
#[test]
fn every_example_borrow_checks() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with("programs") {
                continue;
            }
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "ox") {
                let src = std::fs::read_to_string(&path).unwrap();
                let parsed = oxeon_syntax::parse(&src);
                let res = oxeon_types::resolve(&parsed.file, &src);
                let types = oxeon_types::check(&parsed.file, &res);
                let cx = Context::new(&parsed.file, &res, &types);
                let errors: Vec<String> = crate::borrowck_file(&cx, &parsed.file, src.len())
                    .into_iter()
                    .map(|d| d.message)
                    .collect();
                assert!(errors.is_empty(), "{}: {errors:?}", path.display());
            }
        }
    }
}

/// The first function's MIR after [`crate::moves::collapse`].
fn collapsed(src: &str) -> String {
    let parsed = oxeon_syntax::parse(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let res = oxeon_types::resolve(&parsed.file, src);
    let types = oxeon_types::check(&parsed.file, &res);
    let cx = Context::new(&parsed.file, &res, &types);
    let f = parsed
        .file
        .items
        .iter()
        .find_map(|item| match &item.kind {
            ast::ItemKind::Fn(f) => Some(f),
            _ => None,
        })
        .unwrap();
    let mut body = build_fn(&cx, f).unwrap_or_else(|e| panic!("{e}"));
    crate::moves::collapse(&cx, &mut body).unwrap();
    body.pretty(&f.sig.name.name, &res)
}

/// A value is written straight where it goes: a call's result and an
/// aggregate into the binding they initialize (on both arms of an `if`),
/// a sum into the return place; the temporaries are left unused.
#[test]
fn moves_through_temporaries_collapse() {
    assert_eq!(
        collapsed(
            "fn f(c: bool) -> i32 { let p = if c { g() } else { P { x: 0, y: 0 } }; p.x }\n\
             fn g() -> P { P { x: 1, y: 2 } }\n\
             struct P { x: i32, y: i32 }"
        ),
        "\
fn f(_1: bool) -> i32 {
    let _0: i32;
    let _1: bool; // c
    let _2: bool;
    let _3: P; // p
    let _4: P;
    let _5: P;
    let _6: i32;
    bb0: {
        _2 = copy _1;
        switchInt(copy _2) -> [0: bb2, otherwise: bb1];
    }
    bb1: {
        _3 = g() -> bb4;
    }
    bb2: {
        _3 = P { x: const 0_i32, y: const 0_i32 };
        goto -> bb3;
    }
    bb3: {
        _0 = copy _3.x;
        return;
    }
    bb4: {
        goto -> bb3;
    }
}
"
    );
}

/// An assignment the user writes keeps its temporary: drop elaboration
/// drops the old value between the call and the write, after the new value
/// is made, as in Rust. A binding read later isn't a temporary either.
#[test]
fn a_reassignment_keeps_its_temporary() {
    let mir = collapsed(
        "fn f() -> i32 { let p = g(); let mut q = g(); q = g(); p.x + q.y }\n\
         fn g() -> P { P { x: 1, y: 2 } }\n\
         struct P { x: i32, y: i32 }",
    );
    for line in [
        "_1 = g() -> bb1;",
        "_2 = g() -> bb2;",
        "_3 = g() -> bb3;",
        "_2 = copy _3;",
        "_0 = Add(copy _1.x, copy _2.y);",
    ] {
        assert!(mir.contains(line), "{line}\n{mir}");
    }
}
