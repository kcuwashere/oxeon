//! A mismatch points at what said which type was expected: the return
//! type, a `let`'s annotation, a parameter, a field's declaration; a call
//! with the wrong number of arguments, at the function.

/// Each error's message, with its labels: (the source they point at,
/// what they say).
fn labelled(src: &str) -> Vec<(String, Vec<(String, String)>)> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| {
            let labels = d
                .labels
                .iter()
                .map(|l| (src[l.span.range()].to_owned(), l.message.clone()))
                .collect();
            (d.message, labels)
        })
        .collect()
}

#[test]
fn mismatches_point_at_the_cause() {
    let src = "struct P { x: i32 }\n\
               fn half(x: i32) -> i32 { x / 2 }\n\
               fn ret() -> i32 { \"no\" }\n\
               fn early(b: bool) -> u8 { if b { return \"x\"; } 1 }\n\
               fn main() {\n\
                   let a: u8 = \"text\";\n\
                   let c = half(\"y\");\n\
                   let p = P { x: \"q\" };\n\
                   println!(\"{} {} {}\", a, c, p.x);\n\
               }\n";
    let errs = labelled(src);
    let labels: Vec<Vec<(String, String)>> = errs.iter().map(|(_, l)| l.clone()).collect();
    assert_eq!(
        labels,
        [
            vec![(
                "i32".to_owned(),
                "expected `i32` because of the return type".to_owned()
            )],
            vec![(
                "u8".to_owned(),
                "expected `u8` because of the return type".to_owned()
            )],
            vec![("u8".to_owned(), "expected due to this".to_owned())],
            vec![("i32".to_owned(), "the parameter's type".to_owned())],
            vec![("x: i32".to_owned(), "`x` is declared here".to_owned())],
        ]
    );
}

/// The wrong number of arguments is one error, at the call, pointing at the
/// function; not also one per argument.
#[test]
fn a_wrong_argument_count_points_at_the_function() {
    let errs =
        labelled("fn half(x: i32) -> i32 { x / 2 }\nfn main() { let b = half(\"x\", 2); }\n");
    assert_eq!(
        errs,
        [(
            "this function takes 1 argument but 2 were supplied".to_owned(),
            vec![("half".to_owned(), "`half` is defined here".to_owned())]
        )]
    );
}

/// An `if`'s branches: the first says which type; a borrow conflict: where
/// it's borrowed and where the borrow is used later (a macro's argument,
/// not the whole macro, as rustc points at it).
#[test]
fn branches_and_borrows() {
    let errs = labelled("fn main() { let x = if true { 1 } else { \"a\" }; }\n");
    assert_eq!(
        errs[0].1,
        [("1".to_owned(), "expected because of this".to_owned())]
    );
    let errs = labelled(
        "fn main() {\n    let mut v = vec![1];\n    let r = &v;\n    v.push(2);\n    println!(\"{:?}\", r);\n}\n",
    );
    assert_eq!(
        errs[0].1,
        [
            ("&v".to_owned(), "`v` is borrowed here".to_owned()),
            ("r".to_owned(), "the borrow is used later here".to_owned()),
        ]
    );
}
