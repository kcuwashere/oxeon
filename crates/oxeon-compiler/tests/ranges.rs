//! Open-ended ranges (`start..`) as iterators.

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
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
        }
    }
    out
}

#[test]
fn ranges_without_an_end() {
    let src = "fn main() {\n\
                   let mut n = 0;\n\
                   for i in 5.. { if i > 8 { break; } n += i; }\n\
                   let firsts: Vec<i32> = (1..).take(3).collect();\n\
                   let evens: Vec<u64> = (0u64..).step_by(2).take(3).collect();\n\
                   let found = (10..).find(|x| x % 7 == 0);\n\
                   println!(\"{} {:?} {:?} {:?}\", n, firsts, evens, found);\n\
               }\n";
    assert_eq!(run(src), "26 [1, 2, 3] [0, 2, 4] Some(14)\n");
}
