//! Coercions that need the prelude (`Vec`, `Box`), run in the sandbox.

use oxeon_runtime::{Runtime, RuntimeConfig, Value};

fn call_u32(source: &str, function: &str) -> u32 {
    let compiled = oxeon_compiler::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        compiled
            .warnings
            .iter()
            .all(|w| w.severity != oxeon_diagnostics::Severity::Note),
        "{:?}",
        compiled.warnings
    );
    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = runtime.load(&compiled.wasm).unwrap();
    let mut instance = runtime.instantiate(&module).unwrap();
    match instance.call(function, &[]).unwrap()[..] {
        [Value::I32(v)] => v as u32,
        ref other => panic!("{other:?}"),
    }
}

/// `vec![..]` where a `Vec<Box<dyn Trait>>` is expected: each element
/// becomes a `Box<dyn Trait>`, as in Rust.
#[test]
fn vec_elements_coerce_to_the_expected_trait_object() {
    let total = call_u32(
        "trait Area { fn area(&self) -> u32; }\n\
         struct Sq { s: u32 }\n\
         struct Rect { w: u32, h: u32 }\n\
         impl Area for Sq { fn area(&self) -> u32 { self.s * self.s } }\n\
         impl Area for Rect { fn area(&self) -> u32 { self.w * self.h } }\n\
         pub fn total() -> u32 {\n\
             let list: Vec<Box<dyn Area>> = vec![Box::new(Sq { s: 3 }), Box::new(Rect { w: 2, h: 5 })];\n\
             let mut sum = 0;\n\
             for a in &list { sum += a.area(); }\n\
             sum\n\
         }",
        "total",
    );
    assert_eq!(total, 19);
}

/// `&Arc<P<u8>>` where a generic function takes `&P<T>`: dereferenced
/// through `Deref`, its type arguments inferred, as in Rust. (The address
/// of the `Arc` itself was passed, so the function read the `Arc`'s pointer
/// as the value.)
#[test]
fn deref_to_a_generic_struct() {
    let src = r#"
use std::rc::Rc;
use std::sync::Arc;
struct P<T> { a: u32, b: T }
fn show<T: Copy + Into<u32>>(p: &P<T>, _extra: T) -> u32 { p.a * 10 + p.b.into() }
fn total<T>(p: &P<T>) -> u32 { p.a }
pub fn run() -> u32 {
    let a = Arc::new(P { a: 3, b: 4u8 });
    let r = Rc::new(P { a: 5, b: "x" });
    let b = Box::new(P { a: 6, b: 1u16 });
    show(&a, 1u8) * 1000 + total(&r) * 100 + total(&b) * 10 + show(&*a, 0) % 10
}
"#;
    assert_eq!(call_u32(src, "run"), 34_564);
}

/// `as` casts to a `dyn` type are the coercion, written: `&s as &dyn
/// Shape`, `Box::new(r) as Box<dyn Shape>`, in a `vec!` too. They weren't
/// compiled.
#[test]
fn as_casts_to_trait_objects() {
    let src = "trait Shape {\n\
                   fn area(&self) -> u32;\n\
                   fn name(&self) -> String { String::from(\"shape\") }\n\
               }\n\
               struct Sq(u32);\n\
               struct Rect(u32, u32);\n\
               impl Shape for Sq {\n\
                   fn area(&self) -> u32 { self.0 * self.0 }\n\
                   fn name(&self) -> String { String::from(\"square\") }\n\
               }\n\
               impl Shape for Rect { fn area(&self) -> u32 { self.0 * self.1 } }\n\
               pub fn f() -> u32 {\n\
                   let s = Sq(3);\n\
                   let r = &s as &dyn Shape;\n\
                   let b = Box::new(Rect(2, 5)) as Box<dyn Shape>;\n\
                   let all = vec![Box::new(Sq(1)) as Box<dyn Shape>, Box::new(Rect(1, 4)) as Box<dyn Shape>];\n\
                   let total: u32 = all.iter().map(|x| x.area()).sum();\n\
                   r.area() * 10000 + b.area() * 100 + total + (r.name().len() + b.name().len()) as u32 * 1000000\n\
               }";
    assert_eq!(call_u32(src, "f"), 11_091_005);
}
