//! Rust's paths for the standard library (`std::vec::Vec`,
//! `core::option::Option`, `alloc::collections::HashMap`), `use` and items
//! inside function bodies, and an error for what `std` doesn't have.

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

fn errors(src: &str) -> Vec<String> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| d.message)
        .collect()
}

#[test]
fn rusts_paths_reach_the_prelude() {
    let out = run(r#"
use alloc::collections::HashMap;
use core::cmp::Ordering;
use std::iter::{FromIterator, Iterator};
use std::ops::Add;

fn total(v: &std::vec::Vec<i32>) -> core::option::Option<i32> {
    Some(v.iter().sum())
}

fn twice<T: Add<Output = T> + Copy>(x: T) -> T {
    x + x
}

fn main() {
    let mut m: HashMap<&str, i32> = HashMap::new();
    m.insert("a", 1);
    let v: Vec<i32> = Vec::from_iter((1..4).map(|x| x * 2));
    let r: std::result::Result<i32, std::string::String> = Ok(twice(3));
    let b: std::boxed::Box<i32> = Box::new(5);
    println!("{:?} {} {:?} {:?} {} {}", total(&v), m.len(), r, 1.cmp(&2) == Ordering::Less, *b, "7".parse::<i32>().unwrap());
}
"#);
    assert_eq!(out, "Some(12) 1 Ok(6) true 5 7\n");
}

#[test]
fn use_and_types_inside_functions() {
    let out = run(r#"
fn main() {
    use std::collections::HashSet;
    #[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
    struct P(i32);
    enum Shape { Dot, Line(i32) }
    let s: HashSet<i32> = vec![1, 2, 2].into_iter().collect();
    let a = P(1);
    let b = a;
    let len = match Shape::Line(4) { Shape::Dot => 0, Shape::Line(n) => n };
    println!("{} {} {:?} {}", s.len(), a < P(2), b, len);
}
"#);
    assert_eq!(out, "2 true P(1) 4\n");
}

#[test]
fn what_std_does_not_have_is_an_error() {
    assert_eq!(
        errors("use std::mem::transmute;\nfn main() {}\n"),
        ["unresolved import `std::mem::transmute`"]
    );
    assert_eq!(
        errors("use std::collections::LinkedList;\nfn main() {}\n"),
        ["unresolved import `std::collections::LinkedList`"]
    );
    // What the compiler knows by name is fine.
    assert!(
        oxeon_compiler::compile(
            "use std::cmp::PartialEq;\nuse std::marker::Copy;\nuse std::fmt::Display;\nfn main() {}\n"
        )
        .is_ok()
    );
}

/// The library is a crate of its own: a program's items may take its names
/// (as in Rust, where they shadow the prelude's), and the library keeps
/// using its own.
#[test]
fn a_program_shadows_the_library() {
    let src = "struct String { n: i32 }\n\
               fn drop(n: i32) -> i32 { n * 2 }\n\
               fn main() {\n\
                   let s = String { n: 3 };\n\
                   let d = drop(s.n);\n\
                   let v: Vec<i32> = vec![1, 2];\n\
                   let t = std::string::String::from(\"ab\");\n\
                   println!(\"{} {} {}\", d, v.len(), t.len());\n\
               }\n";
    assert_eq!(run(src), "6 2 2\n");
}
