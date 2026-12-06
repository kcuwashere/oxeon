//! `Option`'s and `Result`'s methods, as Rust's.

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

#[test]
fn option_methods() {
    let out = run(r#"
fn main() {
    let o = Some(3);
    let none: Option<i32> = None;
    println!("{:?} {:?} {:?}", o.filter(|x| *x > 5), o.or(Some(9)), none.or(Some(9)));
    println!("{:?} {:?} {:?}", o.xor(none), o.xor(Some(1)), o.and(Some('a')));
    println!("{:?} {:?}", o.zip(Some("b")), o.zip(None::<u8>));
    println!("{} {}", o.map_or_else(|| -1, |x| x * 2), none.map_or_else(|| -1, |x| x * 2));
    println!("{} {}", none.is_none_or(|x| x > 100), o.is_none_or(|x| x > 100));
    let mut m = Some(1);
    if let Some(x) = m.as_mut() {
        *x += 10;
    }
    let old = m.replace(5);
    println!("{:?} {:?}", old, m);
    let mut e: Option<i32> = None;
    *e.get_or_insert_with(|| 7) += 1;
    *e.get_or_insert(100) += 1;
    let i = *m.insert(2) * 10;
    println!("{:?} {}", e, i);
    let nested: Option<Option<i32>> = Some(None);
    println!("{:?} {:?}", nested.flatten(), Some(Some(4)).flatten());
    let s = String::from("hi");
    let r: Option<&String> = Some(&s);
    println!("{:?} {:?}", r.cloned(), Some(&5).copied());
    let t: Option<Result<i32, String>> = Some(Ok(3));
    println!("{:?}", t.transpose());
    let mut seen = 0;
    let back = o.inspect(|x| seen = *x);
    println!("{seen} {back:?} {}", o.expect("present"));
    let sum: i32 = o.iter().sum::<i32>() + none.into_iter().count() as i32;
    for x in o {
        println!("for {x}");
    }
    println!("{sum} {}", o.iter().rev().len());
}
"#);
    assert_eq!(
        out,
        "None Some(3) Some(9)\nSome(3) None Some('a')\nSome((3, \"b\")) None\n6 -1\ntrue false\nSome(11) Some(5)\nSome(9) 20\nNone Some(4)\nSome(\"hi\") Some(5)\nOk(Some(3))\n3 Some(3) 3\nfor 3\n3 1\n"
    );
}

#[test]
fn result_methods() {
    let out = run(r#"
fn half(x: i32) -> Result<i32, String> {
    if x % 2 == 0 { Ok(x / 2) } else { Err(format!("{x} is odd")) }
}

fn main() {
    let ok = half(4);
    let err = half(3);
    println!("{} {} {} {}", ok.clone().is_ok_and(|x| x == 2), err.clone().is_err_and(|e| e.len() > 3), ok.clone().map_or(0, |x| x + 1), err.clone().map_or_else(|e| e.len() as i32, |x| x));
    println!("{:?} {:?}", ok.as_ref().map(|x| *x * 10), err.as_ref().err());
    println!("{:?} {:?}", ok.clone().and(half(8)), err.clone().or(half(6)));
    println!("{:?}", err.clone().or_else(|e| half(e.len() as i32)));
    let mut logged = String::new();
    let _ = err.clone().inspect_err(|e| logged.push_str(e)).inspect(|_| logged.push('!'));
    println!("{logged} {}", ok.iter().count() + err.iter().count());
    let r: Result<Option<i32>, String> = Ok(None);
    println!("{:?}", r.transpose());
    let five = 5;
    let rr: Result<&i32, String> = Ok(&five);
    println!("{:?}", rr.copied());
    println!("{}", ok.expect("halves"));
    err.expect("half of 3");
}
"#);
    assert_eq!(
        out,
        "true true 3 8\nOk(20) Some(\"3 is odd\")\nOk(4) Ok(3)\nOk(4)\n3 is odd 1\nNone\nOk(5)\n2\npanicked at 22:9: half of 3: \"3 is odd\""
    );
}

/// The prelude's types meet `Debug` and `Display` bounds, as Rust's do.
#[test]
fn prelude_types_meet_formatting_bounds() {
    let out = run(r#"
use std::fmt::{Debug, Display};

fn show<T: Debug>(x: T) -> String {
    format!("{x:?}")
}

fn say<T: Display>(x: T) -> String {
    format!("<{x}>")
}

fn main() {
    println!("{} {} {}", show(String::from("a")), show(vec![1, 2]), show(Some(3)));
    println!("{} {}", say(String::from("b")), say(5));
}
"#);
    assert_eq!(out, "\"a\" [1, 2] Some(3)\n<b> <5>\n");
}
