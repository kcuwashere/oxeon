//! The fixes offered for common mistakes: each, applied, gives a program
//! that compiles.

/// `src` with the first fix of its only error applied.
fn fixed(src: &str) -> String {
    let errs = oxeon_compiler::compile(src).err().expect("an error");
    assert_eq!(errs.len(), 1, "{errs:#?}");
    let fix = errs[0].fixes.first().expect("a fix");
    let mut text = src.to_owned();
    for e in fix.edits.iter().rev() {
        text.replace_range(e.span.range(), &e.text);
    }
    text
}

fn compiles(src: &str) {
    if let Err(e) = oxeon_compiler::compile(src) {
        panic!("{src}\n{e:#?}");
    }
}

#[test]
fn fixes_make_it_compile() {
    for (src, want) in [
        (
            "fn f() -> String { \"a\" }\nfn main() {}\n",
            "fn f() -> String { \"a\".to_string() }\nfn main() {}\n",
        ),
        (
            "fn takes(s: &str) -> usize { s.len() }\nfn main() { let s = String::from(\"a\"); takes(s); }\n",
            "fn takes(s: &str) -> usize { s.len() }\nfn main() { let s = String::from(\"a\"); takes(&s); }\n",
        ),
        (
            "fn g(x: f32) -> f32 { x }\nfn main() { g(2); }\n",
            "fn g(x: f32) -> f32 { x }\nfn main() { g(2.0); }\n",
        ),
        (
            "fn main() { let s = String::from(\"a\"); let t = s; println!(\"{} {}\", s, t); }\n",
            "fn main() { let s = String::from(\"a\"); let t = s.clone(); println!(\"{} {}\", s, t); }\n",
        ),
        (
            "enum E { A, B, C }\nfn h(e: E) -> i32 { match e { E::A => 1 } }\nfn main() { h(E::A); }\n",
            "enum E { A, B, C }\nfn h(e: E) -> i32 { match e { E::A => 1, E::B => todo!(), E::C => todo!() } }\nfn main() { h(E::A); }\n",
        ),
        (
            "fn main() { let v: Vec<i32> = Vec::new(); v.push(3); }\n",
            "fn main() { let mut v: Vec<i32> = Vec::new(); v.push(3); }\n",
        ),
    ] {
        let text = fixed(src);
        assert_eq!(text, want);
        compiles(&text);
    }
}

/// Advice that can't be followed isn't given: a `String` can't derive
/// anything, and a move inside a call has no one place to clone.
#[test]
fn no_advice_that_cant_be_followed() {
    let errs = oxeon_compiler::compile(
        "struct Ship { fuel: u32 }\nfn launch(ship: Ship) -> u32 { ship.fuel }\nfn main() { let ship = Ship { fuel: 1 }; launch(ship); println!(\"{}\", ship.fuel); }\n",
    )
    .err()
    .expect("an error");
    assert_eq!(
        errs[0].help,
        [
            "borrow it instead: `&ship`",
            "or derive `Clone` on `Ship` and clone it"
        ]
    );
    assert!(errs[0].fixes.is_empty());
    let errs = oxeon_compiler::compile(
        "fn main() { let s = String::from(\"a\"); let t = s; println!(\"{} {}\", s, t); }\n",
    )
    .err()
    .expect("an error");
    assert!(
        errs[0].help.iter().all(|h| !h.contains("derive")),
        "{:?}",
        errs[0].help
    );
}
