//! `std::error::Error` and `Box<dyn Error>`, as Rust's.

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

/// `?` into `Box<dyn Error>` from the library's errors and a program's own; text with `into()`; `Err(Box::new(e))`; `{}` and `{:?}` print the error's own `Display` and `Debug`.
#[test]
fn box_dyn_error() {
    let out = run(r#"
use std::error::Error;
use std::fmt;
#[derive(Debug)]
struct Mine { code: i32 }
impl fmt::Display for Mine { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "mine {}", self.code) } }
impl Error for Mine {}
fn parse(s: &str) -> Result<i32, Box<dyn Error>> {
    let n: i32 = s.parse()?;
    if n < 0 { return Err("negative".into()); }
    if n == 0 { return Err(Box::new(Mine { code: 7 })); }
    if n > 100 { Err(Mine { code: n })? }
    Ok(n * 2)
}
fn main() {
    for s in ["4", "x", "-1", "0", "200"] {
        match parse(s) {
            Ok(v) => println!("ok {v}"),
            Err(e) => println!("err {} / {:?}", e, e),
        }
    }
    let b: Box<dyn Error> = String::from("text").into();
    println!("{}", b.to_string());
}
"#);
    assert_eq!(
        out,
        "ok 8\nerr invalid digit found in string / ParseIntError { kind: InvalidDigit }\nerr negative / \"negative\"\nerr mine 7 / Mine { code: 7 }\nerr mine 200 / Mine { code: 200 }\ntext\n"
    );
}

/// The library's errors print Rust's messages, and `Debug` as Rust's does.
#[test]
fn library_errors_display() {
    let out = run(r#"
use std::error::Error;
fn main() {
    let e = "12x".parse::<i32>().unwrap_err();
    println!("{} | {:?}", e, e);
    println!("{}", "maybe".parse::<bool>().unwrap_err());
}
"#);
    assert_eq!(
        out,
        "invalid digit found in string | ParseIntError { kind: InvalidDigit }\nprovided string was not `true` or `false`\n"
    );
}
