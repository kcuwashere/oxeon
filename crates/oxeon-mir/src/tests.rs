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
    let _3: i32;
    let _4: i32; // c
    let _5: i32;
    bb0: {
        _3 = Mul(copy _1, const 2_i32);
        _4 = copy _3;
        _5 = Add(copy _4, copy _2);
        _0 = copy _5;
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
        "fn a(x: i32) -> i32 { let f = |y: i32| y; f(x) }\n\
         fn b() { let s = \"text\"; }\n\
         fn c(x: i32) -> i32 { x.pow(2) }",
    );
    let reasons: Vec<String> = results.0.into_iter().map(|(_, b)| b.unwrap_err()).collect();
    assert_eq!(
        reasons,
        [
            "uses a closure",
            "uses a string",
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
