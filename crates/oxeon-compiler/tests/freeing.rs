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

/// `Option::take` gives the value and leaves `None` without dropping what
/// it gave: the buffer of the `String` it returns isn't freed (it was, so
/// the next allocation of its size wrote over it).
#[test]
fn take_keeps_the_value_it_gives() {
    let src = r#"
fn main() {
    let mut o: Option<String> = None;
    o = Some(String::from("hello there"));
    let s = o.take().unwrap();
    let t = String::from("XXXXXXXXXXX");
    println!("{s} {t} {}", o.is_none());
    let mut slot = Some(vec![1, 2, 3]);
    let v = slot.replace(vec![4]).unwrap();
    let w = vec![9, 9, 9];
    println!("{v:?} {slot:?} {w:?}");
}
"#;
    let expected = "hello there XXXXXXXXXXX true\n[1, 2, 3] Some([4]) [9, 9, 9]\n";
    assert_eq!(run_free_list(src), expected);
    assert_eq!(run(src), expected);
}

/// What `main` prints and the heap's top after it, with the free-list
/// allocator, for a program whose loop runs `turns` times (`TURNS` in
/// `src`).
fn heap_after(src: &str, turns: u32) -> (String, i32) {
    let src = src.replace("TURNS", &turns.to_string());
    let options = oxeon_compiler::Options {
        free_list: true,
        ..Default::default()
    };
    let compiled = oxeon_compiler::compile_with_options(&src, "", &options)
        .unwrap_or_else(|e| panic!("{e:#?}"));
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
    (out, instance.global_i32("oxeon_heap").unwrap())
}

/// The heap's top is the same after 10 turns as after 5,000: what each
/// turn allocates is all given back.
fn stays_flat(src: &str, expect: impl Fn(u32) -> String) {
    let (out, few) = heap_after(src, 10);
    assert_eq!(out, expect(10));
    let (out, many) = heap_after(src, 5000);
    assert_eq!(out, expect(5000));
    assert_eq!(few, many, "the heap grew from {few} to {many}");
}

/// An `Rc` gives its block back with its last reference, clones and all,
/// and so does an `Arc`: the loop doesn't grow memory.
#[test]
fn rc_and_arc_free_their_block() {
    stays_flat(
        r#"
use std::rc::Rc;
use std::sync::Arc;
struct Big {
    data: [u64; 512],
}
fn main() {
    let mut total = 0u64;
    for i in 0..TURNS {
        let a = Rc::new(Big { data: [i as u64; 512] });
        let b = Rc::clone(&a);
        let c = b.clone();
        total += c.data[511] + Rc::strong_count(&a) as u64;
        drop(a);
        drop(b);
        let d = Arc::new(String::from("shared"));
        let e = Arc::clone(&d);
        total += e.len() as u64;
    }
    println!("{total}");
}
"#,
        |n| {
            let n = n as u64;
            format!("{}\n", n * (n - 1) / 2 + 9 * n)
        },
    );
}

/// `Rc<RefCell<..>>` holding a growing `Vec` and a `String`: the value's
/// memory and the `Rc`'s block are both given back.
#[test]
fn rc_refcell_frees_what_it_holds() {
    stays_flat(
        r#"
use std::cell::RefCell;
use std::rc::Rc;
struct State {
    items: Vec<String>,
}
fn main() {
    let mut total = 0;
    for i in 0..TURNS {
        let state = Rc::new(RefCell::new(State { items: Vec::new() }));
        let other = Rc::clone(&state);
        for j in 0..20 {
            other.borrow_mut().items.push(format!("item {i} {j}"));
        }
        total += state.borrow().items.len();
    }
    println!("{total}");
}
"#,
        |n| format!("{}\n", 20 * n),
    );
}

/// A `Weak` keeps the block (not the value) alive: the value is dropped
/// with the last `Rc`, the block freed with the last `Weak`, and
/// `upgrade` then gives `None`. A parent and children linked both ways,
/// as Rust's trees are, give everything back.
#[test]
fn weak_frees_the_block_last() {
    stays_flat(
        r#"
use std::cell::RefCell;
use std::rc::{Rc, Weak};
struct Node {
    name: String,
    parent: RefCell<Weak<Node>>,
    children: RefCell<Vec<Rc<Node>>>,
}
fn main() {
    let mut total = 0;
    for i in 0..TURNS {
        let root = Rc::new(Node {
            name: format!("root {i}"),
            parent: RefCell::new(Weak::new()),
            children: RefCell::new(Vec::new()),
        });
        for j in 0..4 {
            let child = Rc::new(Node {
                name: format!("child {j}"),
                parent: RefCell::new(Weak::new()),
                children: RefCell::new(Vec::new()),
            });
            *child.parent.borrow_mut() = Rc::downgrade(&root);
            root.children.borrow_mut().push(child);
        }
        let first = Rc::clone(&root.children.borrow()[0]);
        let up = first.parent.borrow().upgrade().unwrap();
        total += up.name.len() - i.to_string().len() + Rc::weak_count(&root);
        drop(up);
        let w = Rc::downgrade(&root);
        let w2 = w.clone();
        drop(root);
        if w.upgrade().is_none() && w2.strong_count() == 0 {
            total += 1;
        }
        if first.parent.borrow().upgrade().is_none() {
            total += 1;
        }
    }
    println!("{total}");
}
"#,
        |n| format!("{}\n", 11 * n),
    );
}

/// `Rc::try_unwrap` and `into_inner` take the value out and free the
/// block; `make_mut` clones only when the value is shared.
#[test]
fn rc_unwrap_and_make_mut() {
    stays_flat(
        r#"
use std::rc::Rc;
fn main() {
    let mut total = 0;
    for i in 0..TURNS {
        let a = Rc::new(vec![i; 100]);
        let b = Rc::clone(&a);
        let a = match Rc::try_unwrap(a) {
            Ok(_) => panic!("shared"),
            Err(a) => a,
        };
        drop(b);
        let v = Rc::try_unwrap(a).unwrap();
        total += v.len();
        let mut c = Rc::new(String::from("x"));
        let d = c.clone();
        Rc::make_mut(&mut c).push('y');
        total += c.len() + d.len() + Rc::into_inner(d).unwrap().len();
        let e = Rc::new(String::from("e"));
        let f = Rc::clone(&e);
        if Rc::into_inner(e).is_none() {
            total += Rc::unwrap_or_clone(f).len();
        }
    }
    println!("{total}");
}
"#,
        |n| format!("{}\n", 105 * n),
    );
}

/// A caught panic gives back what the frames it left held: a loop that
/// panics and catches it doesn't grow memory.
#[test]
fn caught_panics_give_back_what_they_held() {
    let src = r#"
fn work(n: u32) -> usize {
    let buffer = vec![0u8; 4096];
    let text = String::with_capacity(100);
    if n % 2 == 0 {
        panic!("even");
    }
    buffer.len() + text.capacity()
}

fn main() {
    let mut caught = 0;
    for i in 0..TURNS {
        if std::panic::catch_unwind(|| work(i)).is_err() {
            caught += 1;
        }
    }
    println!("{caught}");
}
"#;
    stays_flat(src, |turns| {
        let mut out = "panicked at 6:9: even".repeat(turns.div_ceil(2) as usize);
        out.push_str(&format!("{}\n", turns.div_ceil(2)));
        out
    });
}

/// Calling a `Box<dyn FnOnce()>` gives its block back, whether the body
/// moves what it captured or not, in a box of a box, and when a panic
/// unwinds through the call or past it.
#[test]
fn a_called_boxed_fn_once_frees_its_block() {
    stays_flat(
        r#"
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
fn turn(i: usize, panics: bool) -> usize {
    let big = [i; 100];
    let looks: Box<dyn FnOnce() -> usize> = Box::new(move || big[7]);
    let nested: Box<Box<dyn FnOnce() -> usize>> =
        Box::new(Box::new(move || big[9]) as Box<dyn FnOnce() -> usize>);
    let v = vec![i; 100];
    let takes: Box<dyn FnOnce() -> usize> = Box::new(move || {
        let v = v;
        v.len()
    });
    let last: Box<dyn FnOnce(bool) -> usize> = Box::new(move |p| {
        if p {
            resume_unwind(Box::new(1));
        }
        big[0]
    });
    looks() + nested() + takes() + last(panics) - 3 * i
}
fn main() {
    let mut total = 0;
    for i in 0..TURNS {
        total += turn(i, false);
        total += catch_unwind(AssertUnwindSafe(|| turn(i, true))).unwrap_or(1);
    }
    println!("{total}");
}
"#,
        |turns| {
            let mut out = "panicked: a caught panic, resumed".repeat(turns as usize);
            out.push_str(&format!("{}\n", turns * 101));
            out
        },
    );
}
