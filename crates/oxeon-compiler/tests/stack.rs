//! The stack: 1 MiB, as Rust's on wasm32, and what an overflow says.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, ModInstance, Runtime, RuntimeConfig, RuntimeError};

/// An instance of `src`, compiled with nothing left out.
fn instance(src: &str) -> (ModInstance, Vec<oxeon_compiler::format::Site>) {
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
    (rt.instantiate(&module).unwrap(), compiled.log_sites)
}

/// What the calls so far printed.
fn printed(instance: &mut ModInstance, sites: &[oxeon_compiler::format::Site]) -> String {
    let mut out = String::new();
    for call in &instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&sites[*site as usize].pieces, args));
        }
    }
    out
}

#[test]
fn values_bigger_than_64_kib_fit() {
    let (mut instance, sites) = instance(
        r#"
fn sum(a: [u64; 4096]) -> u64 {
    let mut t = 0;
    for x in a.iter() { t += *x; }
    t
}
fn main() {
    let mut a = [0u64; 4096];
    for i in 0..4096 { a[i] = i as u64; }
    println!("{}", sum(a));
    let b = [7u64; 16384];
    println!("{} {}", b.len(), b[16383]);
}
"#,
    );
    instance.call("main", &[]).unwrap();
    assert_eq!(printed(&mut instance, &sites), "8386560\n16384 7\n");
}

#[test]
fn an_overflow_is_named_and_not_caught() {
    let (mut instance, sites) = instance(
        r#"
use std::panic;
fn f(n: u64) -> u64 {
    let a = [n; 64];
    if n == 0 { 0 } else { a[3] + f(n - 1) }
}
pub fn small() -> u64 {
    f(10)
}
fn main() {
    println!("{}", f(100));
    let r = panic::catch_unwind(|| f(1000000));
    println!("caught {}", r.is_err());
}
"#,
    );
    match instance.call("main", &[]) {
        Err(RuntimeError::Trap(message)) => assert_eq!(
            message,
            "stack overflow: the calls go too deep, or their values are too big"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(printed(&mut instance, &sites), "5050\n");
    // The stack is back where it was, for the next call.
    for _ in 0..3 {
        let _ = instance.call("main", &[]);
    }
    assert_eq!(
        instance.call("small", &[]).unwrap(),
        vec![oxeon_runtime::Value::I64(55)]
    );
}
