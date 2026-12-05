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

/// A value is built where it goes: a struct literal's array field in the
/// struct, a function's result in the caller's memory (through a struct it
/// returns too), so a 600 KB array takes its size of the 1 MiB stack once
/// (it took it twice, and overflowed). Not when something alive overlaps
/// it: a value copied twice, read again, or built while what it goes into
/// is still read. Also Rust, printing what rustc's build prints.
#[test]
fn values_are_built_where_they_go() {
    let (mut instance, sites) = instance(
        r#"
#[derive(Clone, Copy)]
struct Big { a: [u8; 600_000], n: u32 }
#[derive(Clone, Copy, Debug, PartialEq)]
struct W { a: [u32; 32], b: [u32; 32] }
fn array() -> [u8; 600_000] { [2; 600_000] }
fn big(n: u32) -> Big { Big { a: [n as u8; 600_000], n } }
fn swap(w: &W) -> W { W { a: w.b, b: w.a } }
fn main() {
    let s = Big { a: [1; 600_000], n: 3 };
    println!("{} {}", s.a[599_999], s.n);
    let a = array();
    println!("{}", a[599_999]);
    let b = big(4);
    println!("{} {}", b.a[0], b.n);
    // Built in place only when nothing alive overlaps.
    let x = [1u32; 32];
    let both = W { a: x, b: x };
    let y = [2u32; 32];
    let mut v = W { a: y, b: [3; 32] };
    let z = y;
    v.b = [4; 32];
    let mut acc = W { a: [0; 32], b: [0; 32] };
    for i in 1..4 {
        let prev = acc;
        let t = [i; 32];
        acc = W { a: t, b: prev.a };
    }
    let mut late = W { a: [0; 32], b: [0; 32] };
    for i in 1..4 {
        let t = [i * 10; 32];
        let prev = late;
        late = W { a: t, b: prev.a };
    }
    let mut w = W { a: [5; 32], b: [6; 32] };
    w = swap(&w);
    println!("{} {} {} {} {:?} {:?} {:?}", both.a[0] + both.b[31], v.a[0], v.b[0], z[31], (acc.a[0], acc.b[0]), (late.a[0], late.b[0]), (w.a[0], w.b[0]));
}
"#,
    );
    instance.call("main", &[]).unwrap();
    assert_eq!(
        printed(&mut instance, &sites),
        "1 3\n2\n4 4\n2 2 4 2 (3, 2) (30, 20) (6, 5)\n"
    );
}

/// `Box::new(value)` builds the value in the box when it can't panic: a
/// 2 MB array, a struct with a 1.5 MB array field, a tuple. They went
/// through the 1 MiB stack, and overflowed. A value that may panic (an
/// index) is built first, as before, and a panic in it leaves no box. A
/// boxed array is indexed through the box (`b[i]`, `b[i] = x`, also a
/// boxed `Vec`). Also Rust, printing what rustc's build prints.
#[test]
fn boxed_values_are_built_in_the_box() {
    let (mut instance, sites) = instance(
        r#"
struct Big { buf: [u8; 1_500_000], len: usize, tag: (u32, [u16; 4]) }
#[derive(Debug, Clone, Copy, PartialEq)]
struct S { buf: [u8; 100], n: u32, pair: (u16, [u8; 3]) }
fn make(n: u32) -> S { S { buf: [n as u8; 100], n, pair: (n as u16, [1, 2, 3]) } }
fn boxed<T>(x: T) -> Box<T> { Box::new(x) }
trait Area { fn area(&self) -> u32; }
impl Area for S { fn area(&self) -> u32 { self.n * 2 } }
fn main() {
    let mut b = Box::new([3u8; 2_000_000]);
    b[1_999_999] = 4;
    println!("{} {} {}", b.len(), b[0], b[1_999_999]);
    drop(b);
    let s = Box::new(Big { buf: [7; 1_500_000], len: 9, tag: (1, [2; 4]) });
    println!("{} {} {}", s.buf[1_499_999], s.len, s.tag.1[3]);
    drop(s);
    let t = Box::new((5u64, [1u32; 200_000]));
    let mut v = Box::new(vec![1u8, 2]);
    v[1] += 3;
    println!("{} {} {}", t.0, t.1[199_999], v[1]);
    let w = vec![1u8, 2, 3];
    let a = Box::new([w[2]; 50]);
    let m = Box::new(make(4));
    let mut total = 0u32;
    let mut boxes = Vec::new();
    for i in 0..5u32 {
        let x = Box::new(S { buf: [i as u8; 100], n: i, pair: (7, [i as u8; 3]) });
        total += x.n + x.buf[99] as u32 + x.pair.1[2] as u32;
        boxes.push(x);
    }
    let named = [9u8; 100];
    let c = Box::new(S { buf: named, n: 1, pair: (2, [3; 3]) });
    let d = Box::new({ let k = 6u8; [k; 64] });
    let e = Box::new(if total > 10 { [1u16; 40] } else { [2u16; 40] });
    let f = boxed([5u32; 20]);
    let mut stopped = 0;
    loop {
        let g = Box::new([if stopped > 2 { break } else { stopped }; 8]);
        stopped = g[7] + 1;
    }
    let h: Box<dyn Area> = Box::new(S { buf: [0; 100], n: 21, pair: (0, [0; 3]) });
    println!("{} {} {} {} {} {} {} {} {} {} {}", a[49], m.n, m.pair.1[1], total, boxes.len(), c.buf[0] + c.pair.1[2], d[63], e[39], f[19], stopped, h.area());
    let r = std::panic::catch_unwind(|| { let i = 7; let w = vec![1u8]; Box::new([w[i]; 10]) });
    println!("{}", r.is_err());
}
"#,
    );
    instance.call("main", &[]).unwrap();
    assert_eq!(
        printed(&mut instance, &sites),
        "2000000 3 4\n7 9 2\n5 1 5\n3 4 2 30 5 12 6 1 5 3 42\n\
         panicked at 43:83: index out of bounds: the len is 1 but the index is 7true\n"
    );
}

/// Values that need dropping share their room too: each is alive, for
/// the frame, wherever its drop flag may be set, so a panic's cleanup
/// still finds what it drops. Eight 300 KB values (2.4 MB) in one
/// function, one alive at a time, fit; a panic in each of their scopes,
/// and in a loop, drops what's there, as Rust's does (it overflowed).
#[test]
fn values_that_need_dropping_share_the_frame() {
    let (mut instance, sites) = instance(
        r#"use std::panic;
struct Big {
    name: String,
    data: [u8; 300_000],
}
impl Drop for Big {
    fn drop(&mut self) {
        println!("drop {} {}", self.name, self.data[11]);
    }
}
fn make(n: u8) -> Big {
    Big { name: format!("big{}", n), data: [n; 300_000] }
}
fn consume(b: Big) -> usize {
    b.name.len()
}
fn run(fail_at: u8) -> u64 {
    let mut total = 0u64;
    {
        let a = make(1);
        total += a.data[0] as u64;
        if fail_at == 1 {
            panic!("at {}", a.name);
        }
    }
    {
        let b = make(2);
        total += consume(b) as u64;
        let c = make(3);
        if fail_at == 3 {
            panic!("at {}", c.name);
        }
        total += c.data[5] as u64;
    }
    for i in 4..7u8 {
        let d = make(i);
        if i == fail_at {
            let v: Vec<u8> = Vec::new();
            total += v[d.data[0] as usize] as u64;
        }
        total += d.data[299_999] as u64;
    }
    total
}
fn main() {
    for fail_at in [0u8, 1, 3, 5] {
        let r = panic::catch_unwind(|| run(fail_at));
        println!("fail_at {} -> {:?}", fail_at, r.is_ok());
        if let Ok(t) = r {
            println!("total {}", t);
        }
    }
}
"#,
    );
    let _ = instance.call("main", &[]);
    // (Without the panics' messages, which go to standard error.)
    let mut out = printed(&mut instance, &sites);
    while let Some(at) = out.find("panicked at") {
        let end = ["drop ", "fail_at "]
            .iter()
            .filter_map(|w| out[at..].find(w))
            .min()
            .expect("output after a panic");
        out.replace_range(at..at + end, "");
    }
    assert_eq!(
        out,
        "drop big1 1\ndrop big2 2\ndrop big3 3\ndrop big4 4\ndrop big5 5\ndrop big6 6\nfail_at 0 -> true\ntotal 23\ndrop big1 1\nfail_at 1 -> false\ndrop big1 1\ndrop big2 2\ndrop big3 3\nfail_at 3 -> false\ndrop big1 1\ndrop big2 2\ndrop big3 3\ndrop big4 4\ndrop big5 5\nfail_at 5 -> false\n"
    );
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
