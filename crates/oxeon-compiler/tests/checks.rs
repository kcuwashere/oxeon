//! Mistakes that are errors, as in Rust: an unknown method on the
//! library's types, calling what isn't a function (E0618), a literal out
//! of its type's range (`overflowing_literals`), and an `if` without `else`
//! used as a value (E0317), and casting an enum with fields (E0605) or
//! to a float (E0606).

fn errors(src: &str) -> Vec<String> {
    match oxeon_compiler::compile(src) {
        Ok(_) => Vec::new(),
        Err(e) => e.into_iter().map(|d| d.message).collect(),
    }
}

#[test]
fn unknown_methods_on_text_are_errors() {
    assert_eq!(
        errors("fn main() { let n = \"a\".foo(); }\n"),
        ["no method named `foo` found for `str`"]
    );
    assert!(errors("fn main() { let s = \"a\".to_string(); let n: i32 = \"5\".parse().unwrap(); println!(\"{} {}\", s, n); }\n").is_empty());
}

#[test]
fn calling_what_isnt_a_function() {
    assert_eq!(
        errors("fn main() { let b = 5; b(); }\n"),
        ["expected function, found `i32`"]
    );
}

#[test]
fn literals_out_of_range() {
    assert_eq!(
        errors(
            "fn main() { let d: u8 = 300; let e: i8 = -129; let f = 256u8; println!(\"{} {} {}\", d, e, f); }\n"
        ),
        [
            "literal out of range for `u8`",
            "literal out of range for `i8`",
            "literal out of range for `u8`"
        ]
    );
    assert!(errors("fn main() { let a: i8 = -128; let b: u8 = 255; let c = 4_000_000_000u32; let h: u32 = 0x9E37_79B9; println!(\"{} {} {} {}\", a, b, c, h); }\n").is_empty());
}

#[test]
fn an_if_without_else_used_as_a_value() {
    assert_eq!(
        errors("fn main() { let c = true; let x: i32 = if c { 1 }; }\n"),
        ["`if` may be missing an `else` clause"]
    );
    // As a statement, it's a value where `()` is expected.
    assert_eq!(
        errors("fn main() { if true { 1 } let y = 2; }\n"),
        ["mismatched types: expected `()`, found `{integer}`"]
    );
}

#[test]
fn enum_casts_need_fieldless_enums_and_integers() {
    assert_eq!(
        errors(
            "enum Shape { Dot, Line(u32) }\nenum Dir { N, S }\nfn main() { let s = Shape::Dot; let d = Dir::N; println!(\"{} {}\", s as u8, d as f32); }\n"
        ),
        [
            "non-primitive cast: `Shape` as `u8`",
            "casting `Dir` as `f32` is invalid"
        ]
    );
}

/// A slice of other elements isn't one: a `[&Sq; 2]` where a
/// `&[&dyn Area]` is expected (whose elements are twice the size), or a
/// `Vec<u32>` where `&[u64]` is, is E0308, as in Rust. They were accepted
/// and read the elements wrong.
#[test]
fn slices_of_other_elements_are_refused() {
    assert_eq!(
        errors(
            "trait Area { fn area(&self) -> f64; }\nstruct Sq(f64);\nimpl Area for Sq { fn area(&self) -> f64 { self.0 } }\nfn total(xs: &[&dyn Area]) -> f64 { xs.iter().map(|x| x.area()).sum() }\nfn sum(xs: &[u64]) -> u64 { xs.iter().sum() }\nfn main() { let a = Sq(2.0); let arr = [&a, &a]; let v: Vec<u32> = vec![1]; println!(\"{} {}\", total(&arr), sum(&v)); }\n"
        ),
        [
            "mismatched types: expected `&[&dyn Area]`, found `&[&Sq; 2]`",
            "mismatched types: expected `&[u64]`, found `&Vec<u32>`"
        ]
    );
}
