//! Memory given back (docs/MEMORY.md step 3): a `Vec` or `String` frees its
//! buffer when it's dropped, and a growing one is grown where it is. Under
//! the per-call arena, the last block given out is reused, so a loop that
//! allocates and drops stays in the same memory. Each program allocates
//! far more than the 64 MiB a call may have, all told.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints, or why it failed.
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
    let rt = Runtime::new(RuntimeConfig {
        fuel_per_instance: 2_000_000_000,
        ..Default::default()
    })
    .unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    let result = instance.call("main", &[]);
    let mut out = String::new();
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
        }
    }
    if let Err(e) = result {
        out.push_str(&format!("error: {e}\n"));
    }
    out
}

/// 64 KiB and 4 KiB each turn, 2,000 times: 136 MiB, in one block's room.
#[test]
fn dropped_buffers_are_reused() {
    let out = run(r#"
fn main() {
    let mut total = 0;
    for i in 0..2000 {
        let mut v: Vec<u64> = Vec::with_capacity(8192);
        v.push(i);
        let mut s = String::with_capacity(4096);
        s.push('x');
        total += v.len() + s.len();
    }
    println!("{total}");
}
"#);
    assert_eq!(out, "4000\n");
}

/// A `Vec` built by pushing grows where it is: no buffer is left behind
/// each time it doubles (without that, each turn would leave 512 KiB).
#[test]
fn a_growing_vec_grows_in_place() {
    let out = run(r#"
fn main() {
    let mut total = 0;
    for i in 0..140 {
        let mut v: Vec<u64> = Vec::new();
        let mut j = 0;
        while j < 30000 {
            v.push(i);
            j += 1;
        }
        total += v.len();
    }
    println!("{total}");
}
"#);
    assert_eq!(out, "4200000\n");
}

/// A box gives its block back once what it holds is dropped: 16 KiB a
/// turn, 5,000 times.
#[test]
fn a_dropped_box_is_reused() {
    let out = run(r#"
struct Big {
    data: [u64; 2048],
}
fn main() {
    let mut total = 0;
    for i in 0..5000 {
        let b = Box::new(Big { data: [i; 2048] });
        total += b.data[2047];
    }
    println!("{total}");
}
"#);
    assert_eq!(out, "12497500\n");
}

/// What `main` prints, compiled with the free-list allocator.
fn run_free_list(src: &str) -> String {
    let options = oxeon_compiler::Options {
        free_list: true,
        ..Default::default()
    };
    let compiled = oxeon_compiler::compile_with_options(src, "", &options)
        .unwrap_or_else(|e| panic!("{e:#?}"));
    let rt = Runtime::new(RuntimeConfig {
        fuel_per_instance: 2_000_000_000,
        ..Default::default()
    })
    .unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    assert!(instance.keeps_heap(), "it exports its allocator");
    let result = instance.call("main", &[]);
    let mut out = String::new();
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
        }
    }
    if let Err(e) = result {
        out.push_str(&format!("error: {e}\n"));
    }
    out
}

/// The free-list allocator reuses blocks freed in any order: a `String`'s
/// buffer before its box's block, text `format!` makes (which the host puts
/// in blocks from the allocator), and lists that grow by being copied.
/// Under the arena, each of these runs out of memory.
#[test]
fn the_free_list_reuses_blocks_freed_in_any_order() {
    let src = r#"
fn main() {
    let mut total = 0u64;
    for i in 0..3000u64 {
        let b = Box::new(String::with_capacity(30000));
        let mut s = String::with_capacity(20000);
        s.push_str(&format!("{i}:"));
        let mut v: Vec<Vec<u8>> = Vec::new();
        let mut inner: Vec<u8> = Vec::with_capacity(10000);
        inner.push(1);
        v.push(inner);
        total += b.capacity() as u64 + s.len() as u64 + v[0].capacity() as u64;
    }
    println!("{total}");
}
"#;
    assert_eq!(run_free_list(src), "120013890\n");
    assert!(run(src).contains("memory allocation"));
}
