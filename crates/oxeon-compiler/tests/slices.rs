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
            "start byte index 1 is not a char boundary; it is inside 'é' (bytes 0..2 of string)",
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

/// Indexing, slicing and the library's range and boundary checks panic with
/// Rust's message, at the place Rust names: `[` for what `Index` does (a
/// `Vec`, a range, a map), a `#[track_caller]` method's name. Each line
/// is what rustc's build printed.
#[test]
fn index_panics_are_rusts() {
    for (src, panic) in [
        (
            "let v = vec![1]; let i = std::hint::black_box(5); let _s = &v[i..];",
            "panicked at 1:78: range start index 5 out of range for slice of length 1",
        ),
        (
            "let v = vec![1, 2, 3]; let i = std::hint::black_box(3); let _s = &v[i..=1];",
            "panicked at 1:84: slice index starts at 3 but ends at 2",
        ),
        (
            "let v = vec![1]; let i = std::hint::black_box(1); let _s = &v[..=i];",
            "panicked at 1:78: range end index 1 out of range for slice of length 1",
        ),
        (
            "let a = [1, 2]; let i = std::hint::black_box(3); let _s = &a[i..];",
            "panicked at 1:77: range start index 3 out of range for slice of length 2",
        ),
        (
            "let t = \"ab\"; let i = std::hint::black_box(3); let _s = &t[i..];",
            "panicked at 1:75: start byte index 3 is out of bounds for string of length 2",
        ),
        (
            "let t = String::from(\"éa\"); let i = std::hint::black_box(9); let _s = &t[1..i];",
            "panicked at 1:89: end byte index 9 is out of bounds for string of length 3",
        ),
        (
            "let t = \"aé\"; let i = std::hint::black_box(2); let _s = &t[i..1];",
            "panicked at 1:75: byte range starts at 2 but ends at 1",
        ),
        (
            "let t = \"aé\"; let i = std::hint::black_box(2); let _s = &t[..i];",
            "panicked at 1:75: end byte index 2 is not a char boundary; it is inside 'é' (bytes 1..3 of string)",
        ),
        (
            "let t = \"aé\"; let i = std::hint::black_box(1); let _s = &t[..=i];",
            "panicked at 1:75: end byte index 2 is not a char boundary; it is inside 'é' (bytes 1..3 of string)",
        ),
        (
            "let mut v = vec![1]; let i = std::hint::black_box(5); v.drain(i..3);",
            "panicked: range end index 3 out of range for slice of length 1",
        ),
        (
            "let mut v = vec![1]; let i = std::hint::black_box(1); v.drain(..=i);",
            "panicked: range end index 1 out of range for slice of length 1",
        ),
        (
            "let mut v = vec![1, 2, 3]; v.copy_within(1.., 2);",
            "panicked at 1:46: dest is out of bounds",
        ),
        (
            "let mut s = String::from(\"aé\"); s.truncate(2);",
            "panicked at 1:51: assertion failed: self.is_char_boundary(new_len)",
        ),
        (
            "let mut s = String::from(\"aé\"); s.remove(2);",
            "panicked at 1:51: start byte index 2 is not a char boundary; it is inside 'é' (bytes 1..3 of string)",
        ),
        (
            "let mut s = String::from(\"aé\"); s.drain(2..);",
            "panicked at 1:51: assertion failed: self.is_char_boundary(start)",
        ),
        (
            "let v: Vec<u8> = Vec::new(); let x: Option<&u8> = v.first(); x.copied().unwrap();",
            "panicked at 1:89: called `Option::unwrap()` on a `None` value",
        ),
        (
            "let d: std::collections::VecDeque<i32> = std::collections::VecDeque::new(); let _x = d[2];",
            "panicked at 1:103: out of bounds access",
        ),
        (
            "let m: std::collections::BTreeMap<&str, i32> = std::collections::BTreeMap::new(); let _x = m[\"k\"];",
            "panicked at 1:109: no entry found for key",
        ),
        (
            "let m: std::collections::HashMap<&str, i32> = std::collections::HashMap::new(); let _x = m[\"k\"];",
            "panicked at 1:107: no entry found for key",
        ),
        (
            "let v = vec![vec![1]]; let i = std::hint::black_box(3); let _x = v[0][i];",
            "panicked at 1:86: index out of bounds: the len is 1 but the index is 3",
        ),
        (
            "let s = \"aé\"; let i = std::hint::black_box(2); let _ = s.split_at(i);",
            "panicked: end byte index 2 is not a char boundary; it is inside 'é' (bytes 1..3 of string)",
        ),
        (
            "let mut v = vec![1]; let i = std::hint::black_box(3); v.insert(i, 0);",
            "panicked at 1:73: insertion index (is 3) should be <= len (is 1)",
        ),
        (
            "let mut s = String::from(\"ab\"); let i = std::hint::black_box(5); s.insert(i, 0 as char);",
            "panicked at 1:84: assertion failed: self.is_char_boundary(idx)",
        ),
    ] {
        let out = run(&format!("pub fn main() {{ {src} }}"));
        assert_eq!(out, panic, "{src}");
    }
}
