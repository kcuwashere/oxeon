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

/// Large values never alive together share their room in the frame, as
/// rustc's stack slots do: two arrays of 560 KB used one after the other
/// fit the 1 MiB stack (each had room of its own, 1.12 MB together).
#[test]
fn values_not_alive_together_share_the_frame() {
    let (mut instance, sites) = instance(
        r#"
fn main() {
    let a = [3u64; 70_000];
    let s1 = a[0] + a[69_999];
    let b = [4u64; 70_000];
    let s2 = b[0] + b[69_999];
    println!("{s1} {s2}");
}
"#,
    );
    instance.call("main", &[]).unwrap();
    assert_eq!(printed(&mut instance, &sites), "6 8\n");
}

/// What shares the frame keeps its value while anything can still reach
/// it: a reference, an iterator, a closure, a `Vec` of references, across
/// loops, `match` arms and early returns. Also Rust, printing what rustc's
/// build prints.
#[test]
fn shared_frame_slots_keep_what_is_reachable() {
    let (mut instance, sites) = instance(
        r#"#[derive(Clone, Copy)]
struct Big {
    a: [u32; 300],
    b: [u32; 300],
}

fn make(seed: u32) -> Big {
    let mut a = [0u32; 300];
    let mut b = [0u32; 300];
    for i in 0..300 {
        a[i] = seed + i as u32;
        b[i] = seed * 2 + i as u32;
    }
    Big { a, b }
}

fn sum(x: &[u32]) -> u64 {
    x.iter().map(|&v| v as u64).sum()
}

fn pick(flag: bool) -> [u32; 300] {
    if flag {
        let t = make(1);
        return t.a;
    }
    let u = make(2);
    u.b
}

fn main() {
    // A reference to one array kept while others are made.
    let first = [7u32; 300];
    let r = &first;
    let second = [8u32; 300];
    let third = make(3);
    println!("{} {} {} {}", r[299], second[0], third.a[5], sum(r));
    // An iterator over an array alive across another's making.
    let mut it = first.iter();
    let later = make(4);
    let mut acc = 0u64;
    while let Some(v) = it.next() {
        acc += *v as u64 + later.b[0] as u64;
    }
    println!("{acc}");
    // A closure holding a reference.
    let held = make(5);
    let f = |i: usize| held.a[i] + held.b[i];
    let other = make(6);
    println!("{} {}", f(10), other.a[10]);
    // Arrays made in a loop, each kept in a Vec of references... by value.
    let mut kept: Vec<[u32; 300]> = Vec::new();
    for k in 0..4 {
        let tmp = make(k);
        let doubled = {
            let mut d = tmp.a;
            for x in d.iter_mut() {
                *x *= 2;
            }
            d
        };
        kept.push(doubled);
    }
    println!("{} {}", kept.len(), kept[3][299]);
    // References into arrays stored in a Vec.
    let x = [1u32; 300];
    let y = [2u32; 300];
    let refs: Vec<&[u32; 300]> = vec![&x, &y];
    let z = make(9);
    println!("{} {}", refs[0][0] + refs[1][299], z.b[1]);
    // Early return and match arms with their own arrays.
    let p = pick(true);
    let q = pick(false);
    let m = match p[0] {
        1 => { let w = make(10); w.a[0] }
        _ => { let w = make(11); w.b[0] }
    };
    println!("{} {} {}", p[0], q[0], m);
    // Values swapped through a temporary.
    let mut s1 = make(20);
    let mut s2 = make(30);
    std::mem::swap(&mut s1, &mut s2);
    println!("{} {}", s1.a[0], s2.a[0]);
}
"#,
    );
    instance.call("main", &[]).unwrap();
    assert_eq!(
        printed(&mut instance, &sites),
        "7 8 8 2100\n4500\n35 16\n4 604\n3 19\n1 4 10\n30 20\n"
    );
}

/// A struct built from large temporaries doesn't share room with them: its
/// fields are written one by one, so a temporary under a field written
/// first would be lost before it's read.
#[test]
fn a_value_doesnt_share_with_what_it_is_built_from() {
    let (mut instance, sites) = instance(
        r#"#[derive(Clone, Copy)]
struct Triple {
    x: [u32; 50],
    a: [u32; 100],
    b: [u32; 100],
}
fn fill(v: u32) -> [u32; 100] {
    let mut x = [0u32; 100];
    for i in 0..100 {
        x[i] = v * 1000 + i as u32;
    }
    x
}
fn small(v: u32) -> [u32; 50] {
    [v; 50]
}
fn main() {
    let t = Triple { x: small(9), a: fill(1), b: fill(2) };
    println!("{} {} {} {} {}", t.x[0], t.a[0], t.a[99], t.b[0], t.b[99]);
}
"#,
    );
    instance.call("main", &[]).unwrap();
    assert_eq!(printed(&mut instance, &sites), "9 1000 1099 2000 2099\n");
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
