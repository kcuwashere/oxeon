//! Text: string literals and `&str`, `String`, `str`'s and `char`'s methods,
//! `format!` and `to_string`, `parse`, printing, comparing, and matching on
//! text.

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
    if let Err(e) = result {
        match HostCall::panic_in(&calls) {
            Some((site, args)) => {
                out.push_str(&render(&compiled.log_sites[site as usize].pieces, args))
            }
            None => out.push_str(&e.to_string()),
        }
    }
    out
}

#[test]
fn literals_and_printing() {
    assert_eq!(
        run(r#"
            pub fn main() {
                let s = "hello";
                println!("{s} {} {:?} [{:>8}] [{:.2}] [{:-<7}]", s.len(), s, s, s, s);
                println!("{:?}", "tab\t\"quote\" é\u{1F600}");
                let empty = "";
                println!("[{empty}] {}", empty.is_empty());
            }
        "#),
        "hello 5 \"hello\" [   hello] [he] [hello--]\n\"tab\\t\\\"quote\\\" é😀\"\n[] true\n"
    );
}

#[test]
fn strings_grow() {
    assert_eq!(
        run(r#"
            fn shout(s: &str) -> String {
                s.to_uppercase() + "!"
            }
            pub fn main() {
                let name = String::from("Ada");
                let mut g = String::new();
                g += "hi ";
                g += &name;
                g.push('!');
                g.push('é');
                println!("{g} {} {}", g.len(), shout(&name));
                let last = g.pop();
                println!("{:?} {g}", last);
                let copy = g.clone();
                g.clear();
                println!("[{g}] {copy}");
            }
        "#),
        "hi Ada!é 9 ADA!\nSome('é') hi Ada!\n[] hi Ada!\n"
    );
}

#[test]
fn format_and_to_string() {
    assert_eq!(
        run(r#"
            pub fn main() {
                let n = 42;
                let s = format!("n = {n:>5}, {:.2}, {:?}", 3.14159, Some("x"));
                println!("[{s}] {}", s.len());
                let parts = format!("{}{}{}", 7i32.to_string(), true.to_string(), 'c'.to_string());
                println!("{parts} {}", 2.5f32.to_string());
                let mut many = String::new();
                for i in 0..3 {
                    many += &format!("{i},");
                }
                println!("{many}");
            }
        "#),
        "[n =    42, 3.14, Some(\"x\")] 26\n7truec 2.5\n0,1,2,\n"
    );
}

#[test]
fn methods() {
    assert_eq!(
        run(r#"
            pub fn main() {
                let line = "  alpha, beta,gamma  ";
                let parts: Vec<&str> = line.trim().split(',').map(|p| p.trim()).collect();
                println!("{:?} {}", parts, parts.len());
                let words: Vec<String> = "b  a c".split_whitespace().map(|w| w.to_string()).collect();
                let mut sorted = words.clone();
                sorted.sort();
                println!("{sorted:?} {}", words == sorted);
                let s = String::from("hello world");
                println!("{} {} {} {:?} {:?}", s.contains("lo w"), s.starts_with("he"), s.ends_with("x"), s.find("o"), s.find("z"));
                println!("{} {}", "ab".repeat(3), "a-b-c".replace("-", "+"));
                let word = "héllo";
                println!("{} {}", word.len(), word.chars().count());
                for (i, c) in "ab".chars().enumerate() {
                    print!("{i}{c} ");
                }
                println!("{}", "x\ny".lines().count());
                let total: u32 = "a1b2c3".chars().filter_map(|c| c.to_digit(10)).sum();
                let letters = "a1B 9!".chars().filter(|c| c.is_alphabetic()).count();
                println!("{total} {letters} {:?} {}", char::from_digit(11, 16), 'q'.to_ascii_uppercase());
            }
        "#),
        "[\"alpha\", \"beta\", \"gamma\"] 3\n[\"a\", \"b\", \"c\"] false\n\
         true true false Some(4) None\nababab a+b+c\n6 5\n0a 1b 2\n6 2 Some('b') Q\n"
    );
}

#[test]
fn parse() {
    assert_eq!(
        run(r#"
            pub fn main() {
                let n: i32 = "-123".parse().unwrap();
                println!("{} {:?} {:?} {:?}", n + 1, "12x".parse::<u8>(), "300".parse::<u8>(), "-129".parse::<i8>());
                println!("{:?} {:?} {:?}", "".parse::<u32>(), "-128".parse::<i8>(), "true".parse::<bool>());
            }
        "#),
        "-122 Err(ParseIntError { kind: InvalidDigit }) Err(ParseIntError { kind: PosOverflow }) Err(ParseIntError { kind: NegOverflow })\nErr(ParseIntError { kind: Empty }) Ok(-128) Ok(true)\n"
    );
}

#[test]
fn comparing_and_matching() {
    assert_eq!(
        run(r#"
            #[derive(Debug, Clone, PartialEq)]
            struct Player { name: String, tag: &'static str }

            fn kind(s: &str) -> u32 {
                match s {
                    "a" | "b" => 1,
                    "long" => 2,
                    _ => 0,
                }
            }

            pub fn main() {
                let a = "abc";
                let b = String::from("abc");
                println!("{} {} {} {}", a == "abc", a < "abd", b == String::from("abc"), b.as_str() != "x");
                let o = String::from("long");
                println!("{} {} {}", kind("b"), kind(&o), kind("z"));
                let mut team = vec![
                    Player { name: String::from("Zed"), tag: "z" },
                    Player { name: "Amy".to_string(), tag: "a" },
                ];
                team.sort_by_key(|p| p.name.clone());
                println!("{:?}", team);
                println!("{}", team[0] == team[0].clone());
            }
        "#),
        "true true true true\n1 2 0\n\
         [Player { name: \"Amy\", tag: \"a\" }, Player { name: \"Zed\", tag: \"z\" }]\ntrue\n"
    );
}

/// Byte strings: `b"hi\n"` (a `&[u8; N]`), raw `br"..."`, any byte with
/// `\xNN`, and as an `io::Write`'s input.
#[test]
fn byte_strings() {
    let out = run(r#"
use std::io::Write;
fn main() {
    let a = b"hi\n";
    let raw = br"a\b";
    let bin: &[u8] = b"\xff\x00A";
    let mut out: Vec<u8> = Vec::new();
    out.write_all(b"ok ").unwrap();
    out.write_all(a).unwrap();
    println!("{:?} {} {:?} {:?} {}", a, a.len(), raw, bin, String::from_utf8(out).unwrap());
    println!("{}", b"abc" == b"abc");
}
"#);
    assert_eq!(
        out,
        "[104, 105, 10] 3 [97, 92, 98] [255, 0, 65] ok hi\n\ntrue\n"
    );
}
