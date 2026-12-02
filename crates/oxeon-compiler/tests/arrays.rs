//! Arrays: `[a, b]` and `[x; N]` (with a constant `N`), indexing with a
//! bounds check, `for` loops, `Vec`'s methods on arrays, patterns,
//! printing, comparing and cloning.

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
fn arrays() {
    let out = run(r#"
        const SIZE: usize = 2 * 3;

        #[derive(Debug, Clone, Copy, PartialEq)]
        struct Cell { alive: bool, age: u8 }

        fn total(xs: &[i32; 4]) -> i32 {
            let mut t = 0;
            for x in xs {
                t += x;
            }
            t
        }

        pub fn main() {
            let mut a = [3, 1, 4, 1];
            println!("{} {} {}", a[0], a.len(), total(&a));
            a[1] = 10;
            for x in &mut a {
                *x *= 2;
            }
            println!("{a:?}");
            let zeros = [0u8; SIZE];
            println!("{:?} {}", zeros, zeros.len());
            let mut sum = 0;
            for v in [7i64; 100] {
                sum += v;
            }
            println!("{sum}");
            let grid = [[1, 2], [3, 4]];
            println!("{} {:?}", grid[1][0], grid);
            let cells = [Cell { alive: true, age: 3 }; 3];
            println!("{:?}", cells[2]);
            a.sort();
            println!("{a:?} {} {}", a.contains(&8), a.iter().map(|x| x * 10).sum::<i32>());
            let [first, .., last] = a;
            println!("{first} {last}");
            match a {
                [2, second, _, _] => println!("starts with 2, then {second}"),
                _ => println!("other"),
            }
            let b = a;
            println!("{} {}", a == b, [1, 2] < [1, 3]);
            println!("{} {}", a.to_vec().len(), cells.clone() == cells);
            println!("{}", a[7]);
        }
    "#);
    assert_eq!(
        out,
        "3 4 9\n[6, 20, 8, 2]\n[0, 0, 0, 0, 0, 0] 6\n700\n3 [[1, 2], [3, 4]]\n\
         Cell { alive: true, age: 3 }\n[2, 6, 8, 20] true 360\n2 20\n\
         starts with 2, then 6\ntrue true\n4 true\n\
         panicked at 45:28: index out of bounds: the len is 4 but the index is 7"
    );
}

#[test]
fn array_errors() {
    let errors = |src: &str| -> Vec<String> {
        match oxeon_compiler::compile(src) {
            Ok(_) => Vec::new(),
            Err(e) => e.into_iter().map(|d| d.message).collect(),
        }
    };
    assert_eq!(
        errors("pub fn f() { let x: [i32; 3] = [1, 2]; }"),
        ["mismatched types: expected `[i32; 3]`, found `[_; 2]`"]
    );
    assert_eq!(
        errors("pub fn f() { let mut x = [1, 2]; x.push(3); }"),
        ["no method named `push` found for `[_; 2]`"]
    );
    assert_eq!(
        errors("pub fn f(n: usize) { let x = [0; n]; }"),
        ["an array's length must be a number or a constant"]
    );
    assert_eq!(
        errors("pub fn f() { let x = [vec![1]; 2]; }"),
        ["`[value; n]` and `vec![value; n]` copy the value, but `Vec<i32>` isn't `Copy`"]
    );
}

/// `[..].into_iter()` gives the elements themselves (Rust 2021), `String`s
/// included, and an array is `IntoIterator` for `extend`.
#[test]
fn array_into_iter() {
    let out = run(r#"
use std::collections::HashSet;
fn main() {
    let a: HashSet<i32> = [1, 2, 3].into_iter().collect();
    let total: i32 = [4, 5].into_iter().map(|x| x * 2).sum();
    let names = [String::from("a"), String::from("b")];
    let joined: Vec<String> = names.into_iter().map(|s| s + "!").collect();
    let mut v = vec![0];
    v.extend([7, 8]);
    println!("{} {} {:?} {:?}", a.len(), total, joined, v);
}
"#);
    assert_eq!(out, "3 18 [\"a!\", \"b!\"] [0, 7, 8]\n");
}
