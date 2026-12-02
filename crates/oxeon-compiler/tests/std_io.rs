//! `std::io`'s memory-only parts: `Read`, `Write`, `BufRead`, `Cursor` and
//! `io::Error`, as Rust's.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints, and why it failed if it did.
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

/// Lines through `BufRead` (on a `Cursor` over a `String` and over bytes),
/// `read_to_string`, `Write` for `Vec<u8>`, `read_exact` running out, and
/// `io::Error`'s `Display` and `Debug`, with `?` into `Box<dyn Error>`.
#[test]
fn read_write_cursor() {
    let out = run(r#"
use std::io::{self, BufRead, Cursor, Read, Write};
fn count_words<R: BufRead>(r: R) -> io::Result<usize> {
    let mut n = 0;
    for line in r.lines() {
        n += line?.split_whitespace().count();
    }
    Ok(n)
}
fn parse(s: &str) -> io::Result<i32> {
    s.trim().parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("not a number: {s}")))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let text = String::from("one two\nthree\r\nfour five six\n");
    println!("{}", count_words(Cursor::new(text.clone()))?);
    let mut c = Cursor::new(text.into_bytes());
    let mut first = String::new();
    c.read_line(&mut first)?;
    let mut rest = String::new();
    c.read_to_string(&mut rest)?;
    println!("{:?} {:?} {}", first, rest, c.position());
    let mut out: Vec<u8> = Vec::new();
    out.write_all("hi ".as_bytes())?;
    out.write_all("there".as_bytes())?;
    println!("{}", String::from_utf8(out)?);
    let mut buf = [0u8; 3];
    let mut src = Cursor::new(vec![1u8, 2]);
    let e = src.read_exact(&mut buf).unwrap_err();
    println!("{} {:?} | {:?} {}", e, e.kind(), parse("x"), io::Error::from(io::ErrorKind::NotFound));
    let n = parse("12")?;
    println!("{n}");
    Ok(())
}
"#);
    assert_eq!(
        out,
        "6\n\"one two\\n\" \"three\\r\\nfour five six\\n\" 29\nhi there\nfailed to fill whole buffer UnexpectedEof | Err(Custom { kind: InvalidData, error: \"not a number: x\" }) entity not found\n12\n"
    );
}
