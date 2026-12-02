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
