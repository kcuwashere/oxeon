//! Slices: `&[T]` parameters taking a `Vec` or an array, `&v[a..b]` and
//! `&s[a..b]` with their checks, indexing, `for` loops, methods,
//! `split_at`, `windows` and `chunks`, patterns, printing and comparing.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints, and why it failed if it did.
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
    let result = instance.call("main", &[]);
    let calls = instance.take_host_calls();
    let mut out = String::new();
    for call in &calls {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
    }
    if result.is_err() {
        let (site, args) = HostCall::panic_in(&calls).expect("a panic");
        out.push_str(&render(&compiled.log_sites[site as usize].pieces, args));
    }
    out
}

#[test]
fn slices() {
    let out = run(r#"
        fn sum(xs: &[i32]) -> i32 {
            let mut t = 0;
            for x in xs {
                t += x;
            }
            t
        }

        fn double(xs: &mut [i32]) {
            for x in xs.iter_mut() {
                *x *= 2;
            }
        }

        fn describe(xs: &[i32]) -> String {
            match xs {
                [] => String::from("empty"),
                [one] => format!("one: {}", one),
                [first, .., last] => format!("{} to {}", first, last),
            }
        }

        fn tail(xs: &[i32]) -> &[i32] {
            match xs {
                [_, rest @ ..] => rest,
                [] => xs,
            }
        }

        pub fn main() {
            let v = vec![5, 3, 8, 1, 9];
            let a = [1, 2, 3];
            println!("{} {} {}", sum(&v), sum(&a), sum(&v[1..3]));
            let s: &[i32] = &v[..2];
            println!("{:?} {} {} {:?}", s, s.len(), s[1], &v[3..]);
            println!("{} {} {}", describe(&[]), describe(&v[..1]), describe(&v));
            println!("{:?} {:?}", tail(&a), tail(&v[4..]));
            let mut w = vec![1, 2, 3];
            double(&mut w);
            double(&mut w[1..]);
            println!("{:?}", w);
            let (l, r) = v.split_at(2);
            println!("{:?} {:?}", l, r);
            for p in v.windows(2) {
                print!("{} ", p[0] + p[1]);
            }
            println!();
            for c in v.chunks(2) {
                print!("{:?} ", c);
            }
            println!();
            println!("{} {} {:?} {:?}", s.contains(&3), s.is_empty(), s.first(), s.iter().max());
            println!("{} {}", &v[..2] == &[5, 3], &v[1..2] < &v[2..3]);
            let mut b = [4, 2, 9, 1];
            b.sort();
            let t = s.to_vec();
            println!("{:?} {:?} {}", b, t, &v[1..=2].len());
            let text = "héllo";
            println!("{} {}", &text[..1], &text[3..]);
        }
    "#);
    assert_eq!(
        out,
        "26 6 11\n[5, 3] 2 3 [1, 9]\nempty one: 5 5 to 9\n[2, 3] []\n[2, 8, 12]\n[5, 3] [8, 1, 9]\n8 11 9 10 \n[5, 3] [8, 1] [9] \ntrue false Some(5) Some(5)\ntrue true\n[1, 2, 4, 9] [5, 3] 2\nh llo\n"
    );
}

#[test]
fn slice_panics() {
    for (src, msg) in [
        (
            "let v = vec![1, 2]; let _s = &v[1..5];",
            "range end index 5 out of range for slice of length 2",
        ),
        (
            "let v = vec![1, 2]; let i = 2; let _s = &v[i..1];",
            "slice index starts at 2 but ends at 1",
        ),
        (
            "let v = vec![1, 2]; let s = &v[..]; let _x = s[2];",
            "index out of bounds: the len is 2 but the index is 2",
        ),
        (
            "let t = \"é\"; let _s = &t[1..];",
            "byte index 1 is not a char boundary",
        ),
        (
            "let v = vec![1, 2]; let _w = v.windows(0);",
            "window size must be non-zero",
        ),
    ] {
        let out = run(&format!("pub fn main() {{ {src} }}"));
        assert!(out.ends_with(msg), "{src}: {out}");
    }
}

#[test]
fn changing_a_shared_slice_is_an_error() {
    let errors = oxeon_compiler::compile("fn f(s: &[i32]) { s.sort(); }")
        .err()
        .expect("an error");
    assert_eq!(
        errors[0].message,
        "cannot borrow the elements of a `&[i32]` as mutable"
    );
}
