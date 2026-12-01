//! `assert!`, `assert_eq!` and `assert_ne!`, with Rust's messages, and a
//! `String` compared with text.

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
fn assertions_that_hold() {
    let out = run(r#"
        #[derive(Debug, PartialEq)]
        struct P { x: i32 }

        pub fn main() {
            let x = 3;
            let name = String::from("bob");
            assert!(x > 1);
            assert!(x > 1, "x is {x}");
            assert_eq!(x + 1, 4);
            assert_eq!(vec![1, 2], vec![1, 2], "lists");
            assert_ne!(P { x: 1 }, P { x: 2 });
            assert_eq!(name, "bob");
            assert_eq!(&name, "bob");
            debug_assert!(name != "al");
            println!("{} {} {}", name == "bob", "a" < name, name.as_str() == "bob");
        }
    "#);
    assert_eq!(out, "true true true\n");
}

#[test]
fn assertion_messages() {
    for (body, message) in [
        (
            "let v = vec![1]; assert!(v.len() > 5);",
            "assertion failed: v.len() > 5",
        ),
        ("let x = 2; assert!(x == 3, \"x was {x}\");", "x was 2"),
        (
            "assert_eq!(vec![1, 2], vec![1, 3]);",
            "assertion `left == right` failed\n  left: [1, 2]\n right: [1, 3]",
        ),
        (
            "assert_eq!(\"hi\", \"ho\", \"words differ: {}\", 7);",
            "assertion `left == right` failed: words differ: 7\n  left: \"hi\"\n right: \"ho\"",
        ),
        (
            "assert_ne!(Some(1), Some(1));",
            "assertion `left != right` failed\n  left: Some(1)\n right: Some(1)",
        ),
    ] {
        let out = run(&format!("pub fn main() {{ {body} }}"));
        assert!(out.ends_with(message), "{body}: {out}");
    }
}
