//! `rev` on any iterator that gives values from both ends
//! (`DoubleEndedIterator`), and `collect` into any `FromIterator`.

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

fn errors(src: &str) -> Vec<String> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| d.message)
        .collect()
}

#[test]
fn rev_from_both_ends() {
    let out = run(r#"
fn main() {
    let v = vec![1, 2, 3];
    let backwards: Vec<&i32> = v.iter().rev().collect();
    let tens: Vec<i32> = v.iter().map(|x| x * 10).rev().collect();
    let owned: Vec<i32> = v.clone().into_iter().rev().collect();
    let squares: Vec<i32> = (0..4).map(|x| x * x).rev().collect();
    println!("{backwards:?} {tens:?} {owned:?} {squares:?}");
    let word: String = "héllo".chars().rev().collect();
    let bytes: Vec<u8> = "ab".bytes().rev().collect();
    println!("{word} {bytes:?}");
    for x in v.iter().rev() {
        print!("{x} ");
    }
    println!();
    // Both ends of one iterator meet in the middle.
    let mut it = v.iter();
    let a = it.next().map(|x| *x);
    let b = it.next_back().map(|x| *x);
    let c = it.next().map(|x| *x);
    let d = it.next_back().map(|x| *x);
    println!("{a:?} {b:?} {c:?} {d:?}");
}
"#);
    assert_eq!(
        out,
        "[3, 2, 1] [30, 20, 10] [3, 2, 1] [9, 4, 1, 0]\nolléh [98, 97]\n3 2 1 \nSome(1) Some(3) Some(2) None\n"
    );
}

#[test]
fn collect_into_collections() {
    let out = run(r#"
use std::collections::{HashMap, HashSet};

fn main() {
    let words = vec!["a", "bb", "ccc"];
    let joined: String = words.iter().copied().collect();
    let upper = "abc".chars().map(|c| c.to_ascii_uppercase()).collect::<String>();
    let owned: String = words.iter().map(|w| w.to_string()).collect();
    println!("{joined} {upper} {owned}");
    let lengths: HashMap<&str, usize> = words.iter().map(|w| (*w, w.len())).collect();
    let unique: HashSet<i32> = vec![1, 1, 2].into_iter().collect();
    println!("{:?} {}", lengths.get("bb"), unique.len());
    let refs = words.iter().collect::<Vec<_>>();
    let plus: Vec<_> = vec![1, 2].iter().map(|x| x + 1).collect();
    println!("{} {plus:?}", refs.len());
}
"#);
    assert_eq!(out, "abbccc ABC abbccc\nSome(2) 2\n3 [2, 3]\n");
}

#[test]
fn collect_needs_a_type() {
    let errs = errors(
        r#"
fn main() {
    let v = vec![1, 2, 3];
    let a = v.iter().collect();
}
"#,
    );
    assert_eq!(errs, ["type annotations needed"]);
}
