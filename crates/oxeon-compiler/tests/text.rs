//! Text: the `Pattern` trait (`char`, `&str`, `&String`) and `str`'s
//! searches with it (`split`, `split_once`, `strip_prefix`, `trim_matches`,
//! `matches`, `rfind`, ...), `char_indices`, `get`, `as_bytes`, `lines`,
//! `String`'s `insert`, `remove`, `retain`, `split_off`, `replace_range`
//! and `from_utf8`, and `write!` into a `String` (`fmt::Write`). Each
//! program is also Rust, and prints what it prints under rustc.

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
fn str_and_string_methods() {
    let out = run(r#"
fn main() {
    let s = "a,b,,c";
    let parts: Vec<&str> = s.split(',').collect();
    let by_str: Vec<&str> = "a--b--c".split("--").collect();
    let empty: Vec<&str> = "ab".split("").collect();
    let term: Vec<&str> = "a,b,".split_terminator(',').collect();
    let n: Vec<&str> = "a-b-c".splitn(2, '-').collect();
    println!("{:?} {:?} {:?} {:?} {:?}", parts, by_str, empty, term, n);
    println!("{:?} {:?} {:?}", "k=v=w".split_once('='), "k=v=w".rsplit_once('='), "kv".split_once("="));
    println!("{:?} {:?} {:?} {:?}", "abc".strip_prefix("a"), "abc".strip_prefix('b'), "abc".strip_suffix("bc"), "abc".strip_suffix('x'));
    println!("[{}] [{}] [{}] [{}]", "  x  ".trim_matches(' '), "xxaxx".trim_matches('x'), "--a".trim_start_matches("-"), "a!!".trim_end_matches('!'));
    println!("{:?} {:?} {:?} {:?}", "abcabc".find('c'), "abcabc".rfind('c'), "abcabc".find("ca"), "abcabc".rfind("ab"));
    println!("{} {} {} {}", "abc".contains('b'), "abc".contains("bc"), "abc".starts_with('a'), "abc".ends_with("bc"));
    let ms: Vec<&str> = "aXbXc".matches('X').collect();
    let mi: Vec<(usize, &str)> = "a,b,c".match_indices(',').collect();
    println!("{:?} {:?} {}", ms, mi, "banana".matches("an").count());
    let ci: Vec<(usize, char)> = "héllo".char_indices().collect();
    println!("{:?} {} {} {}", ci, "héllo".is_char_boundary(1), "héllo".is_char_boundary(2), "héllo".is_char_boundary(3));
    println!("{} {:?} {:?} {:?} {:?}", "abc".as_bytes().len(), "abc".get(0..1), "héllo".get(1..2), "abc".get(..5), "abc".get(1..));
    println!("{} {}", "AbC".eq_ignore_ascii_case("abc"), "AbC".eq_ignore_ascii_case("abd"));
    let lines: Vec<&str> = "a\nb\r\nc\n".lines().collect();
    println!("{:?} {} {} {}", lines, "a-b-c".replace('-', "+"), "aaa".replacen("a", "b", 2), "ab".replace("", "-"));
    let mut t = String::from("hello");
    t.insert(0, 'H');
    t.insert_str(1, "ey ");
    let r = t.remove(4);
    println!("{} {}", t, r);
    let mut u = String::from("a1b2c3");
    u.retain(|c| c.is_ascii_digit());
    let mut v = String::from("hello world");
    let w = v.split_off(5);
    v.replace_range(0..1, "J");
    println!("{} [{}] [{}] {:?}", u, v, w, String::from("hi").into_bytes());
    println!("{:?}", String::from_utf8(vec![104, 105]));
    let bad = String::from_utf8(vec![104, 255, 105]);
    println!("{:?}", bad);
    let e = bad.unwrap_err();
    println!("{} {:?} {:?}", e.utf8_error().valid_up_to(), e.utf8_error().error_len(), String::from_utf8(vec![104, 0xE2, 0x82]).unwrap_err().utf8_error().error_len());
    let owned = String::from("b");
    println!("{} {:?}", "abc".contains(&owned), "a b c".split(' ').map(|p| p.len()).sum::<usize>());
}
"#);
    assert_eq!(
        out,
        "[\"a\", \"b\", \"\", \"c\"] [\"a\", \"b\", \"c\"] [\"\", \"a\", \"b\", \"\"] [\"a\", \"b\"] [\"a\", \"b-c\"]\nSome((\"k\", \"v=w\")) Some((\"k=v\", \"w\")) None\nSome(\"bc\") None Some(\"a\") None\n[x] [a] [a] [a]\nSome(2) Some(5) Some(2) Some(3)\ntrue true true true\n[\"X\", \"X\"] [(1, \",\"), (3, \",\")] 2\n[(0, 'h'), (1, 'é'), (3, 'l'), (4, 'l'), (5, 'o')] true false true\n3 Some(\"a\") None None Some(\"bc\")\ntrue false\n[\"a\", \"b\", \"c\"] a+b+c bba -a-b-\nHey ello h\n123 [Jello] [ world] [104, 105]\nOk(\"hi\")\nErr(FromUtf8Error { bytes: [104, 255, 105], error: Utf8Error { valid_up_to: 1, error_len: Some(1) } })\n1 Some(1) None\ntrue 3\n"
    );
}

#[test]
fn write_into_a_string() {
    let out = run(r#"
use std::fmt::Write;

fn main() {
    let mut s = String::new();
    write!(s, "{} and {:?}", 1, "x").unwrap();
    writeln!(s, "!").unwrap();
    s.write_str("tail").unwrap();
    s.write_char('.').unwrap();
    println!("{:?}", s);
}
"#);
    assert_eq!(out, "\"1 and \\\"x\\\"!\\ntail.\"\n");
}

/// Removing at a position inside a character panics, as in Rust.
#[test]
fn string_positions_must_be_char_boundaries() {
    let out = run(r#"
fn main() {
    let mut s = String::from("héllo");
    s.insert(2, 'x');
}
"#);
    assert!(
        out.contains("assertion failed: self.is_char_boundary(idx)"),
        "{out}"
    );
}

/// Closures and functions as patterns (`|c: char| c == ','`,
/// `char::is_numeric`), and a slice of characters, in `str`'s searches.
#[test]
fn closures_as_patterns() {
    let out = run(r#"
fn main() {
    let s = "a1,b22;c";
    let parts: Vec<&str> = s.split(|c: char| c == ',' || c == ';').collect();
    let digits: Vec<&str> = s.split(char::is_numeric).collect();
    println!("{:?} {:?}", parts, digits);
    println!("{:?} {:?}", s.find(|c: char| c.is_ascii_digit()), s.rfind(char::is_numeric));
    println!("{} {}", "123abc456".trim_matches(char::is_numeric), "xxhixx".trim_start_matches(|c| c == 'x'));
    let seps: &[char] = &[',', ';'];
    let p2: Vec<&str> = s.split(seps).collect();
    println!("{:?} {}", p2, s.contains(|c: char| c == 'b'));
}
"#);
    assert_eq!(
        out,
        "[\"a1\", \"b22\", \"c\"] [\"a\", \",b\", \"\", \";c\"]\nSome(1) Some(5)\nabc hixx\n[\"a1\", \"b22\", \"c\"] true\n"
    );
}
