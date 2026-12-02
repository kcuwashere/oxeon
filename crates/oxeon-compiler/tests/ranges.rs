//! Open-ended ranges (`start..`) as iterators.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints.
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
    instance.call("main", &[]).unwrap();
    let mut out = String::new();
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
        }
    }
    out
}

#[test]
fn ranges_without_an_end() {
    let src = "fn main() {\n\
                   let mut n = 0;\n\
                   for i in 5.. { if i > 8 { break; } n += i; }\n\
                   let firsts: Vec<i32> = (1..).take(3).collect();\n\
                   let evens: Vec<u64> = (0u64..).step_by(2).take(3).collect();\n\
                   let found = (10..).find(|x| x % 7 == 0);\n\
                   println!(\"{} {:?} {:?} {:?}\", n, firsts, evens, found);\n\
               }\n";
    assert_eq!(run(src), "26 [1, 2, 3] [0, 2, 4] Some(14)\n");
}

/// `rev()` on `step_by` (over an exact-size iterator) and on `peekable`,
/// fresh or partly used, as Rust's.
#[test]
fn rev_on_step_by_and_peekable() {
    let src = "fn main() {\n\
                   let a: Vec<i32> = (0..10).step_by(3).rev().collect();\n\
                   let b: Vec<i32> = vec![1, 2, 3].into_iter().peekable().rev().collect();\n\
                   let c: Vec<i32> = (0..=9).step_by(4).rev().collect();\n\
                   let mut s = (0..10).step_by(3);\n\
                   let first = s.next();\n\
                   let back: Vec<i32> = s.rev().collect();\n\
                   let mut p = vec![4, 5].into_iter().peekable();\n\
                   let seen = p.peek().copied();\n\
                   let r: Vec<i32> = p.rev().collect();\n\
                   println!(\"{:?} {:?} {:?} {:?} {:?} {:?} {:?}\", a, b, c, first, back, seen, r);\n\
               }\n";
    assert_eq!(
        run(src),
        "[9, 6, 3, 0] [3, 2, 1] [8, 4, 0] Some(0) [9, 6, 3] Some(4) [5, 4]\n"
    );
}
