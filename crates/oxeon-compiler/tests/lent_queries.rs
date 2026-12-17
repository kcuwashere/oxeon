//! Lent queries' own locals in the emitted code: what the texts of
//! `crates/oxeon/tests/mods/picked.ox` can't show, since its queries
//! see the same rows.

use std::path::Path;
use wasmparser::{Operator, Parser, Payload};

fn host() -> String {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxeon/examples/assets");
    let bindings = std::fs::read_to_string(assets.join("oxeon-bindings.ox")).unwrap();
    format!("{}{bindings}", oxeon_types::prelude::bevy_prelude())
}

/// The local gets and sets and calls of every function body of `src`
/// compiled as a mod, as `get 2 set 6 call 1`.
fn bodies(src: &str) -> Vec<String> {
    let c = oxeon_compiler::compile_with_prelude(src, &host()).unwrap_or_else(|e| panic!("{e:#?}"));
    let mut out = Vec::new();
    for payload in Parser::new(0).parse_all(&c.wasm) {
        if let Payload::CodeSectionEntry(body) = payload.unwrap() {
            let mut ops = Vec::new();
            let mut reader = body.get_operators_reader().unwrap();
            while !reader.eof() {
                match reader.read().unwrap() {
                    Operator::LocalGet { local_index } => ops.push(format!("get {local_index}")),
                    Operator::LocalSet { local_index } => ops.push(format!("set {local_index}")),
                    Operator::Call { function_index } => ops.push(format!("call {function_index}")),
                    _ => {}
                }
            }
            out.push(ops.join(" "));
        }
    }
    out
}

/// A lent query's variable has locals of its own: `cur = b` writes them
/// from `b`'s, and `c`, a copy made before `a = b`, still reads `a`'s
/// old rows. (In a game both queries see the same rows, so the texts of
/// `picked.ox` can't tell.)
#[test]
fn a_lent_queries_variable_has_its_own_locals() {
    let src = "use bevy::prelude::*;\n\
        #[derive(Component)] struct Score(u32);\n\
        fn sum(q: &Query<&Score>) -> u32 { let mut n = 0; for s in q { n += s.0; } n }\n\
        fn reassign(a: &Query<&Score>, b: &Query<&Score>) -> u32 { let mut cur = a; cur = b; sum(cur) }\n\
        fn keep(a: &Query<&Score>, b: &Query<&Score>) -> u32 { let mut a = a; let c = a; a = b; sum(c) + sum(a) }\n\
        fn sys(a: Query<&Score>, b: Query<&Score>) { let _ = reassign(&a, &b) + keep(&a, &b); }\n\
        pub fn plugin(app: &mut App) { app.add_systems(Update, sys); }\n";
    let bodies = bodies(src);
    // `reassign`: `cur` (locals 6, 7) from `a` (0, 1), then from `b` (2, 3),
    // and `sum` gets `cur`'s.
    let reassign = &bodies[1];
    assert!(
        reassign.contains("get 0 set 6 get 1 set 7 get 2 set 6 get 3 set 7 get 6 get 7 call 1"),
        "{reassign}"
    );
    // `keep`: `a`'s locals (10, 11) from the parameter, `c`'s (12, 13) from
    // them, `a`'s again from `b`; `sum(c)` gets `c`'s, `sum(a)` gets `a`'s.
    let keep = &bodies[2];
    assert!(
        keep.contains(
            "get 0 set 10 get 1 set 11 get 10 set 12 get 11 set 13 get 2 set 10 get 3 set 11 \
             get 12 get 13 call 1"
        ) && keep.contains("get 10 get 11 call 1"),
        "{keep}"
    );
}
