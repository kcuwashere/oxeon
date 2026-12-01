//! Per-function stages: a function that type-checked is borrow-checked,
//! whatever errors other functions have, and so is one with something the
//! file doesn't define.

fn errors(src: &str) -> Vec<String> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| d.message)
        .collect()
}

#[test]
fn a_type_error_doesnt_hide_borrow_errors() {
    assert_eq!(
        errors(
            "fn bad() -> i32 { \"x\" }\n\
             fn moves() { let v = vec![1]; let w = v; println!(\"{:?} {:?}\", v, w); }\n\
             fn notmut() { let v: Vec<i32> = Vec::new(); v.push(3); }\n\
             fn main() {}\n"
        ),
        [
            "mismatched types: expected `i32`, found `&str`",
            "borrow of moved value `v`",
            "cannot borrow `v` as mutable, as `v` isn't declared `mut`",
        ]
    );
}

/// A name the file doesn't define (the game's, in a mod) is only a note,
/// but the rest of the function is still borrow-checked.
#[test]
fn what_isnt_defined_doesnt_hide_borrow_errors() {
    assert_eq!(
        errors(
            "fn f() { let v = vec![1]; let w = v; let n = undefined_thing(3); println!(\"{:?} {} {:?}\", v, n, w); }\n\
             fn main() {}\n"
        ),
        ["borrow of moved value `v`"]
    );
}
