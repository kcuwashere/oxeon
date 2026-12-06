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

/// `format!` makes its text in the module, so text of any length comes out
/// whole, and `{:?}` of text escapes as Rust does (ignoring the width).
#[test]
fn format_makes_long_text_whole() {
    let out = run(r#"
fn main() {
    let s = "x".repeat(20000);
    let t = format!("[{}]", s);
    let d = format!("{:?}", "a\"b".repeat(3000));
    let w = format!("{:>9000}|{:.3}", "hi", "abcdef");
    let v: Vec<String> = vec![s.clone(), "y".repeat(9000)];
    let l = format!("{:?}", v);
    println!("{} {} {} {} {}", t.len(), d.len(), w.len(), &w[8990..], l.len());
    println!("[{:>10?}] [{:05}] [{:.2?}] [{:^7.2}] [{:*<6}]", "a", "ab", "abc", "abcdef", "é");
    println!("{:?}", "é\u{301}\0\x7f'\"\t\x1b\u{200b}x");
    println!("[{:>8?}] [{:8?}]", 'a', "ab".to_string());
    let n: Option<&str> = None;
    println!("{:?} {:?} {:#?}", Some("q\n"), n, vec!["a", "b"]);
}
"#);
    assert_eq!(
        out,
        "20002 12002 9004         hi|abc 29008\n\
         [\"a\"] [ab   ] [\"abc\"] [  ab   ] [é*****]\n\
         \"é\\u{301}\\0\\u{7f}'\\\"\\t\\u{1b}\\u{200b}x\"\n\
         ['a'] [\"ab\"]\n\
         Some(\"q\\n\") None [\n    \"a\",\n    \"b\",\n]\n"
    );
}

/// `print!` sends text of any length, in parts the host takes.
#[test]
fn print_sends_long_text_whole() {
    let out = run(r#"
fn main() {
    let s = "é".repeat(10000);
    print!("{}", s);
    println!("|{}", 1);
}
"#);
    assert_eq!(out, format!("{}|1\n", "é".repeat(10000)));
}

/// What the host can't take in one message (a long list, long text in an
/// enum or a struct) is made in the module, as Rust makes it.
#[test]
fn format_makes_long_lists_and_fields_whole() {
    let out = run(r#"
#[derive(Debug)]
struct Doc { id: u32, body: String }
#[derive(Debug)]
enum Msg { Text(String), Num(i64) }
fn main() {
    let v: Vec<u32> = (0..5000).collect();
    let a = format!("{:?}", v);
    let o = Some("z".repeat(9000));
    let b = format!("{:?}", o);
    let d = Doc { id: 7, body: "w".repeat(10000) };
    let c = format!("{:?}", d);
    let m = vec![Msg::Text("hi".to_string()), Msg::Num(-3)];
    println!("{} {} {} {} {:?}", a.len(), &a[a.len() - 12..], b.len(), c.len(), m);
    println!("{:#?}", Doc { id: 1, body: "x\ty".to_string() });
}
"#);
    assert_eq!(
        out,
        "28890  4998, 4999] 9008 10023 [Text(\"hi\"), Num(-3)]\n\
         Doc {\n    id: 1,\n    body: \"x\\ty\",\n}\n"
    );
}

/// Lock and cell guards print what they guard, with `{}` and `{:?}`.
#[test]
fn guards_print_what_they_guard() {
    assert_eq!(
        run(r#"use std::cell::RefCell;
use std::sync::{Mutex, RwLock};

fn main() {
    let m = Mutex::new(5);
    let l = RwLock::new(String::from("text"));
    let c = RefCell::new(vec![1, 2]);
    println!("{}", m.lock().unwrap());
    println!("{:?}", m.lock().unwrap());
    println!("{}", l.read().unwrap());
    println!("{:?}", l.read().unwrap());
    {
        let mut w = l.write().unwrap();
        w.push('!');
        println!("{} [{}]", w, w);
    }
    println!("{:?}", l.write().unwrap());
    println!("{:?}", c.borrow());
    println!("{:?}", c.borrow_mut());
}
"#),
        r#"5
5
text
"text"
text! [text!]
"text!"
[1, 2]
[1, 2]
"#
    );
}

/// Splitting and matching from the end (`rsplit`, `rsplitn`,
/// `rsplit_terminator`, `rmatches`, `rmatch_indices`), `split_inclusive`,
/// `split_ascii_whitespace`, `split_at` (and `_checked`), `char_indices`
/// from both ends, and `escape_default`, as Rust's.
#[test]
fn from_the_end_and_more() {
    let src = r#"fn v<'a>(it: impl Iterator<Item = &'a str>) -> String { it.map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" ") }
pub fn main() {
    println!("{}", v("a,b,,c,".rsplit(',')));
    println!("{}", v("a,b,,c,".rsplit_terminator(',')));
    println!("{}", v(",a,b".rsplit_terminator(',')));
    println!("{}", v("a::b::c".rsplit("::")));
    println!("{}", v("lion tiger leopard".rsplitn(2, ' ')));
    println!("{}", v("x".rsplitn(3, ',')));
    println!("{}", v("".rsplit(',')));
    println!("{}", v("Mary had\na little\nlamb\n".split_inclusive('\n')));
    println!("{}", v("a\nb".split_inclusive('\n')));
    println!("{}", v("abcXXabcYYabc".rmatches("abc")));
    println!("{:?}", "abcXXabcYYabc".rmatch_indices("abc").collect::<Vec<_>>());
    println!("{:?}", "1abc2".rmatch_indices(char::is_numeric).collect::<Vec<_>>());
    println!("{}", v(" a\tb \u{a0}c  ".split_ascii_whitespace()));
    println!("{:?} {:?} {:?}", "héllo".split_at(3), "héllo".split_at_checked(2), "ab".split_at_checked(5));
    println!("{:?}", "héllo wörld".char_indices().rev().take(3).collect::<Vec<_>>());
    let mut ci = "aé😀b".char_indices();
    println!("{:?} {:?} {:?} {:?} {:?}", ci.next(), ci.next_back(), ci.next_back(), ci.next(), ci.next());
    println!("{}", "tab\there \"q\" 'a' \\ é😀\n".escape_default());
}
"#;
    assert_eq!(
        run(src),
        "\"\" \"c\" \"\" \"b\" \"a\"\n\"c\" \"\" \"b\" \"a\"\n\"b\" \"a\" \"\"\n\"c\" \"b\" \"a\"\n\"leopard\" \"lion tiger\"\n\"x\"\n\"\"\n\"Mary had\\n\" \"a little\\n\" \"lamb\\n\"\n\"a\\n\" \"b\"\n\"abc\" \"abc\" \"abc\"\n[(10, \"abc\"), (5, \"abc\"), (0, \"abc\")]\n[(4, \"2\"), (0, \"1\")]\n\"a\" \"b\" \"\\u{a0}c\"\n(\"hé\", \"llo\") None None\n[(12, 'd'), (11, 'l'), (10, 'r')]\nSome((0, 'a')) Some((7, 'b')) Some((3, '😀')) Some((1, 'é')) None\ntab\\there \\\"q\\\" \\'a\\' \\\\ \\u{e9}\\u{1f600}\\n\n"
    );
    assert!(
        run("pub fn main() { let s = \"h\u{e9}llo\"; println!(\"{:?}\", s.split_at(2)); }")
            .contains("byte index 2 is not a char boundary")
    );
}

/// `split` (and `split_terminator`) from the back, and from both ends at
/// once: `s.split(' ').rev()`.
#[test]
fn split_from_the_back() {
    let src = r#"fn v<'a>(it: impl Iterator<Item = &'a str>) -> String { it.map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" ") }
pub fn main() {
    println!("{}", v("a b c".split(' ').rev()));
    println!("{}", v("a,b,,c,".split(',').rev()));
    println!("{}", v("a,b,c,".split_terminator(',').rev()));
    println!("{}", v("a,b,c".split_terminator(',').rev()));
    println!("{}", v(",".split(',').rev()));
    println!("{}", v("".split(',').rev()));
    let mut s = "1 2 3 4 5".split(' ');
    println!("{:?} {:?} {:?} {:?} {:?} {:?}", s.next(), s.next_back(), s.next(), s.next_back(), s.next(), s.next());
    let mut t = "a,b".split(',');
    println!("{:?} {:?} {:?}", t.next_back(), t.next_back(), t.next_back());
    let last_two: Vec<&str> = "p/q/r/s".split('/').rev().take(2).collect();
    println!("{:?} {:?}", last_two, "héé,ü".split(',').rev().collect::<Vec<_>>());
}
"#;
    assert_eq!(
        run(src),
        "\"c\" \"b\" \"a\"\n\"\" \"c\" \"\" \"b\" \"a\"\n\"c\" \"b\" \"a\"\n\"c\" \"b\" \"a\"\n\"\" \"\"\n\"\"\nSome(\"1\") Some(\"5\") Some(\"2\") Some(\"4\") Some(\"3\") None\nSome(\"b\") Some(\"a\") None\n[\"s\", \"r\"] [\"ü\", \"héé\"]\n"
    );
}
