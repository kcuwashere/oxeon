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
