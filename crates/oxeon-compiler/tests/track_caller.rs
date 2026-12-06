//! `#[track_caller]`: a panic says where the function was called from.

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
    let result = instance.call("main", &[]);
    let calls = instance.take_host_calls();
    let mut out = String::new();
    for call in &calls {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
    }
    if result.is_err() {
        let (site, args) = HostCall::panic_in(&calls).expect("a panic");
        out.push_str(&render(&compiled.log_sites[site as usize].pieces, args));
    }
    out
}

/// The library's `unwrap`, and a program's own `#[track_caller]` function,
/// which passes its caller on to the `unwrap` inside it.
#[test]
fn panics_say_where_they_were_called() {
    let src = "#[track_caller]\n\
               fn first(v: &Vec<i32>) -> i32 { v.first().copied().unwrap() }\n\
               fn main() {\n\
                   let v: Vec<i32> = Vec::new();\n\
                   let n = first(&v);\n\
                   println!(\"{}\", n);\n\
               }\n";
    assert_eq!(
        run(src),
        "panicked at 5:9: called `Option::unwrap()` on a `None` value"
    );
}

/// `Result::unwrap` says what the error was, with its `Debug` text, and
/// `unwrap_err` what the value was, as Rust does.
#[test]
fn result_unwraps_say_what_they_got() {
    let src = "fn parse(t: &str) -> Result<u8, String> {\n\
                   if t.is_empty() { Err(String::from(\"empty\")) } else { Ok(1) }\n\
               }\n\
               fn main() {\n\
                   let n = parse(\"\").unwrap();\n\
                   println!(\"{}\", n);\n\
               }\n";
    assert_eq!(
        run(src),
        "panicked at 5:19: called `Result::unwrap()` on an `Err` value: \"empty\""
    );
    let src = "fn main() {\n\
                   let r: Result<(u8, bool), u8> = Ok((3, true));\n\
                   let e = r.unwrap_err();\n\
                   println!(\"{}\", e);\n\
               }\n";
    assert_eq!(
        run(src),
        "panicked at 3:11: called `Result::unwrap_err()` on an `Ok` value: (3, true)"
    );
}
