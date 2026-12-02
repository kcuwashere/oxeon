//! Let chains: `if let A = a && b && let C = c`, as Rust 2024's.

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
    for call in &instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
    }
    out
}

/// `if` and `while` with `let`s and conditions chained by `&&`: each part
/// in turn, bindings visible to the parts after them and to the body.
#[test]
fn if_and_while() {
    let out = run(r#"
fn parse(s: &str) -> Option<i32> { s.parse().ok() }
fn first_even(v: &[&str]) -> Option<i32> {
    for s in v {
        if let Some(n) = parse(s) && n % 2 == 0 {
            return Some(n);
        }
    }
    None
}
fn main() {
    let a = Some(3);
    let b: Result<i32, String> = Ok(4);
    if let Some(x) = a && let Ok(y) = b && x < y {
        println!("both {x} {y}");
    } else {
        println!("no");
    }
    let label = if let Some(x) = a && x > 5 { "big" } else { "small" };
    println!("{label} {:?}", first_even(&["a", "3", "8", "10"]));
    let mut stack = vec![1, 2, 3, 4];
    while let Some(top) = stack.pop() && top > 2 {
        println!("pop {top}");
    }
    let name = String::from("x");
    let o = Some(name);
    if let Some(n) = &o && n.len() == 1 && let Some(c) = n.chars().next() {
        println!("char {c}");
    }
    println!("{:?} {:?}", stack, o);
}
"#);
    assert_eq!(
        out,
        "both 3 4\nsmall Some(8)\npop 4\npop 3\nchar x\n[1] Some(\"x\")\n"
    );
}
