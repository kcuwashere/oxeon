//! `std::any`: `Any`, `TypeId` and downcasting, and `impl dyn Trait`.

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

/// Values of different types as `dyn Any`, told apart with `downcast_ref`; `downcast_mut`, `is` and `TypeId`.
#[test]
fn downcasting() {
    let out = run(r#"
use std::any::{Any, TypeId};
struct P { x: i32 }
fn describe(v: &dyn Any) -> String {
    if let Some(n) = v.downcast_ref::<i32>() {
        format!("i32 {n}")
    } else if let Some(s) = v.downcast_ref::<String>() {
        format!("String {s}")
    } else if let Some(p) = v.downcast_ref::<P>() {
        format!("P {}", p.x)
    } else {
        String::from("something else")
    }
}
fn main() {
    let items: Vec<Box<dyn Any>> = vec![Box::new(5), Box::new(String::from("hi")), Box::new(P { x: 7 }), Box::new(2.5)];
    for it in &items {
        println!("{}", describe(&**it));
    }
    let mut b: Box<dyn Any> = Box::new(10i32);
    if let Some(n) = b.downcast_mut::<i32>() { *n += 1; }
    println!("{} {} {}", b.is::<i32>(), b.is::<u32>(), b.downcast_ref::<i32>().unwrap());
    println!("{}", TypeId::of::<i32>() == TypeId::of::<i32>() && TypeId::of::<i32>() != TypeId::of::<u32>());
    println!("{}", 5u8.type_id() == TypeId::of::<u8>());
}
"#);
    assert_eq!(
        out,
        "i32 5\nString hi\nP 7\nsomething else\ntrue false 11\ntrue\ntrue\n"
    );
}

/// `Box<dyn Any + Send>`, a caught panic's payload type.
#[test]
fn dyn_any_send() {
    let out = run(r#"
use std::any::Any;
fn main() {
    let b: Box<dyn Any + Send> = Box::new(3u8);
    println!("{:?}", b.downcast_ref::<u8>());
}
"#);
    assert_eq!(out, "Some(3)\n");
}

/// A program's own `impl dyn Trait`: methods on the trait object, calling the trait's through the method table.
#[test]
fn impl_dyn_trait() {
    let out = run(r#"
use std::any::TypeId;
trait Tr { fn id(&self) -> u64; }
impl Tr for i32 { fn id(&self) -> u64 { 7 } }
impl dyn Tr {
    fn twice(&self) -> u64 { self.id() * 2 }
    fn is<T: Tr>(&self) -> bool { self.id() == 7 }
    fn data<T: Tr>(&self) -> usize { 3 }
}
fn main() {
    let r: &dyn Tr = &5;
    println!("{} {} {}", r.twice(), r.is::<i32>(), r.data::<i32>());
    println!("{}", TypeId::of::<i32>() == TypeId::of::<i32>());
}
"#);
    assert_eq!(out, "14 true 3\ntrue\n");
}

/// A caught panic's payload is its message, as Rust's: a `&str` for a
/// message without arguments (and a trap's), a `String` for one with them;
/// `resume_unwind` passes it on. (Each caught panic is logged, too.)
#[test]
fn panic_payloads() {
    let out = run(r#"
use std::panic;
fn describe(r: Result<i32, Box<dyn std::any::Any + Send>>) -> String {
    match r {
        Ok(v) => format!("ok {v}"),
        Err(e) => {
            if let Some(s) = e.downcast_ref::<&str>() {
                format!("str: {s}")
            } else if let Some(s) = e.downcast_ref::<String>() {
                format!("String: {s}")
            } else {
                String::from("other")
            }
        }
    }
}
fn main() {
    println!("{}", describe(panic::catch_unwind(|| { if true { panic!("boom"); } 1 })));
    let n = 7;
    println!("{}", describe(panic::catch_unwind(|| { if n > 0 { panic!("bad {}", n); } 1 })));
    let v: Vec<i32> = Vec::new();
    println!("{}", describe(panic::catch_unwind(|| v[3])));
    let o: Option<i32> = None;
    println!("{}", describe(panic::catch_unwind(|| o.unwrap())));
    println!("{}", describe(panic::catch_unwind(|| 5)));
    let z = n - 7;
    println!("{}", describe(panic::catch_unwind(|| 10 / z)));
    let r = panic::catch_unwind(|| { let p = panic::catch_unwind(|| -> i32 { panic!("inner {}", 1) }); panic::resume_unwind(p.unwrap_err()) });
    println!("{}", describe(r));
}
"#);
    assert_eq!(
        out,
        "panicked at 18:64: boomstr: boom\n\
         panicked at 20:65: bad 7String: bad 7\n\
         panicked at 22:53: index out of bounds: the len is 0 but the index is 3String: index out of bounds: the len is 0 but the index is 3\n\
         panicked at 24:54: called `Option::unwrap()` on a `None` valuestr: called `Option::unwrap()` on a `None` value\n\
         ok 5\n\
         str: attempt to divide by zero\n\
         panicked at 28:78: inner 1panicked: inner 1String: inner 1\n"
    );
}

/// A closure whose body never finishes (`|| { panic!(..); }`) returns
/// `()`, as Rust's never-type fallback gives it.
#[test]
fn diverging_closures_return_unit() {
    let out = run(r#"
fn call<F: FnOnce() -> R, R>(f: F) -> Option<R> { if false { Some(f()) } else { None } }
fn main() {
    let a = call(|| { panic!("x"); });
    let b = call(|| { let n = 1; if n > 0 { return; } });
    println!("{:?} {:?}", a, b);
    let r = std::panic::catch_unwind(|| { panic!("boom"); });
    println!("{}", r.is_err());
}
"#);
    assert_eq!(out, "None None\npanicked at 7:43: boomtrue\n");
}
