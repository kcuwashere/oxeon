//! Text: the `Pattern` trait (`char`, `&str`, `&String`) and `str`'s
//! searches with it (`split`, `split_once`, `strip_prefix`, `trim_matches`,
//! `matches`, `rfind`, ...), `char_indices`, `get`, `as_bytes`, `lines`,
//! `String`'s `insert`, `remove`, `retain`, `split_off`, `replace_range`
//! and `from_utf8`, `std::str::from_utf8`, and `write!` into a `String` (`fmt::Write`). Each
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

/// `std::str::from_utf8` checks bytes as Rust does: ASCII, two- to
/// four-byte sequences, and where each kind of bad one stops it (a stray
/// continuation byte, a surrogate, an overlong form, past `U+10FFFF`, the
/// end in the middle of one), inside the blocks it checks at once and
/// after them.
#[test]
fn str_from_utf8_checks_as_rust_does() {
    let src = r#"use std::str;

fn show(bytes: &[u8]) {
    match str::from_utf8(bytes) {
        Ok(s) => println!("ok {:?} ({} chars)", s, s.chars().count()),
        Err(e) => println!("err at {} len {:?}: {}", e.valid_up_to(), e.error_len(), e),
    }
}

fn main() {
    show(b"plain ascii text, long enough for a block");
    show("naïve café 日本語 🦀 and more ascii after it".as_bytes());
    show(b"abcdefgh\xffijklmnop");
    show(b"abc\xe6\x97\xa5\xe6\x9c");
    show(b"abcdefghij\xed\xa0\x80xyzw");
    show(b"abcdefghij\xe0\x80\xafxyzw");
    show(b"abcdefghij\xf4\x90\x80\x80xyz");
    show(b"abcdefghij\xf0\x9f\xa6\x80");
    show(b"abcdefghij\xc0\xafxyzwvuts");
    show(b"\xc3\xa9\xc3");
    let owned = String::from_utf8(vec![0xe6, 0x97, 0xa5, 0x41, 0x80, 0x41, 0x41, 0x41, 0x41]);
    match owned {
        Ok(s) => println!("{s}"),
        Err(e) => println!("{} {:?}", e, e.utf8_error().error_len()),
    }
    let mut big = String::new();
    for i in 0..300 {
        big.push(if i % 7 == 0 { 'é' } else if i % 11 == 0 { '日' } else if i % 13 == 0 { '🦀' } else { 'a' });
    }
    let mut bytes = big.clone().into_bytes();
    println!("{}", str::from_utf8(&bytes).unwrap() == big.as_str());
    bytes[250] = 0xA0;
    show(&bytes[240..]);
}
"#;
    assert_eq!(
        run(src),
        r#"ok "plain ascii text, long enough for a block" (41 chars)
ok "naïve café 日本語 🦀 and more ascii after it" (40 chars)
err at 8 len Some(1): invalid utf-8 sequence of 1 bytes from index 8
err at 6 len None: incomplete utf-8 byte sequence from index 6
err at 10 len Some(1): invalid utf-8 sequence of 1 bytes from index 10
err at 10 len Some(1): invalid utf-8 sequence of 1 bytes from index 10
err at 10 len Some(1): invalid utf-8 sequence of 1 bytes from index 10
ok "abcdefghij🦀" (11 chars)
err at 10 len Some(1): invalid utf-8 sequence of 1 bytes from index 10
err at 2 len None: incomplete utf-8 byte sequence from index 2
invalid utf-8 sequence of 1 bytes from index 4 Some(1)
true
err at 10 len Some(1): invalid utf-8 sequence of 1 bytes from index 10
"#
    );
}

/// What `main` prints, and the fuel it used.
fn run_with_fuel(src: &str, fuel: u64) -> (String, u64) {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let rt = Runtime::new(RuntimeConfig {
        fuel_per_instance: fuel,
        ..RuntimeConfig::default()
    })
    .unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    let result = instance.call("main", &[]);
    assert!(result.is_ok(), "{result:?}");
    let used = fuel - instance.remaining_fuel();
    let mut out = String::new();
    for call in &instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
    }
    (out, used)
}

/// UTF-8 is checked 32 ASCII bytes at a time, and a sequence of two to
/// four bytes at once: 3 fuel a byte for English, 36 for text with an
/// accent or a CJK character every few letters (a byte at a time, they
/// took 53 and 75). Here, 1.4 MB of each four times: 332 million fuel
/// (1,030 million a byte at a time).
#[test]
fn utf8_is_checked_a_word_at_a_time() {
    let src = r#"fn main() {
    let english = "the quick brown fox jumps over the lazy dog\n".repeat(1 << 15).into_bytes();
    let mixed = "naïve café, déjà vu: the quick brown fox jumps over 日本語\n".repeat(1 << 15).into_bytes();
    let mut total = 0;
    for _ in 0..4 {
        total += std::str::from_utf8(&english).unwrap().len();
        total += std::str::from_utf8(&mixed).unwrap().len();
    }
    let english = String::from_utf8(english).unwrap();
    println!("{} {}", total, english.len());
}
"#;
    let (out, used) = run_with_fuel(src, 2_000_000_000);
    assert_eq!(out, "14417920 1441792\n");
    assert!(used < 500_000_000, "{used}");
}

/// A `String`'s `clone` copies its bytes at once, costing fuel by the 16
/// bytes: ten clones of 1 MB take about 2 million fuel (844 million when
/// they were cloned a byte at a time).
#[test]
fn cloning_text_copies_it_at_once() {
    let src = r#"
fn main() {
    let text = "lorem ipsum dolor sit amet ".repeat(40_000);
    let mut total = 0;
    for _ in 0..10 {
        let s = text.clone();
        total += s.len();
    }
    println!("{}", total);
}
"#;
    let (out, used) = run_with_fuel(src, 2_000_000_000);
    assert_eq!(out, "10800000\n");
    assert!(used < 20_000_000, "{used}");
}

/// Unicode's letters, numbers, whitespace and case, as Rust's `char` has
/// them (the tables come from it): `str`'s case mappings (`ß` as `SS`, a
/// word-final `Σ` as `ς`), `char::to_uppercase` as an iterator that
/// prints and collects, and `Chars::as_str`.
#[test]
fn unicode_characters_as_in_rust() {
    let out = run(r#"
fn main() {
    let text = "Grüße, Ζεύς! ÉCOLE straße İstanbul 中文 ½ ٣ ΣΊΣΥΦΟΣ ΌΣΟΣ";
    println!("{}", text.to_uppercase());
    println!("{}", text.to_lowercase());
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let numbers: String = text.chars().filter(|c| c.is_numeric()).collect();
    let upper = text.chars().filter(|c| c.is_uppercase()).count();
    let lower = text.chars().filter(|c| c.is_lowercase()).count();
    println!("{letters} {numbers} {upper} {lower}");
    println!("{} {} {}", 'ß'.to_uppercase(), 'İ'.to_lowercase().count(), 'é'.to_uppercase().next().unwrap());
    let caps: String = "über élan".split(' ').map(|w| {
        let mut c = w.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => String::new(),
        }
    }).collect::<Vec<_>>().join(" ");
    println!("{caps}");
    println!("{} {} {}", '\u{3000}'.is_whitespace(), '\u{a0}'.is_whitespace(), 'a'.is_control());
    let mut it = "héllo".chars();
    it.next();
    it.next();
    println!("{:?} {}", it.as_str(), 'ǅ'.is_uppercase());
}
"#);
    assert_eq!(
        out,
        "GRÜSSE, ΖΕΎΣ! ÉCOLE STRASSE İSTANBUL 中文 ½ ٣ ΣΊΣΥΦΟΣ ΌΣΟΣ\ngrüße, ζεύς! école straße i̇stanbul 中文 ½ ٣ σίσυφος όσος\n41 ½٣ 19 20\nSS 2 É\nÜber Élan\ntrue true false\n\"llo\" false\n"
    );
}

/// Text processing as in Rust: words through a function returning `impl
/// Iterator<Item = &'a str> + 'a`, counts sorted and tabled with a width
/// from an argument, `fmt::Write` into a `String`, `strip_prefix`,
/// `split_terminator` with an array of characters, and `{:+.2e}`.
#[test]
fn text_processing_as_in_rust() {
    let out = run(r#"
use std::collections::HashMap;
use std::fmt::Write as _;

fn words<'a>(text: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.trim_matches('\''))
        .filter(|w| !w.is_empty())
}

fn longest<'a>(a: &'a str, b: &'a str) -> &'a str { if b.len() > a.len() { b } else { a } }

fn main() {
    let text = "The cat's hat; the CAT sat. 'Twas the hat that sat on the mat!\nNew line: the end.";
    let mut freq: HashMap<String, usize> = HashMap::new();
    for w in words(text) {
        *freq.entry(w.to_lowercase()).or_insert(0) += 1;
    }
    let mut rows: Vec<(&String, &usize)> = freq.iter().collect();
    rows.sort_unstable_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let width = rows.iter().map(|(w, _)| w.len()).max().unwrap_or(0);
    let mut out = String::with_capacity(256);
    for (w, n) in rows.iter().take(5) {
        writeln!(out, "{:<width$} | {:>3}", w, n, width = width).unwrap();
    }
    write!(&mut out, "{} distinct", rows.len()).unwrap();
    println!("{out}");
    let longest_word = words(text).fold("", longest);
    println!("{longest_word} {}", text.lines().count());
    for (i, line) in text.lines().enumerate() {
        let stripped = line.strip_prefix("New ").unwrap_or(line);
        println!("{i}: {} ... {}", &stripped[..stripped.len().min(10)], line.chars().rev().take(4).collect::<String>());
    }
    let caps = text.chars().filter(char::is_ascii_uppercase).count();
    let vowels = text.to_lowercase().chars().filter(|c| "aeiou".contains(*c)).count();
    let sentences: Vec<&str> = text.split_terminator(['.', '!']).map(str::trim).filter(|s| !s.is_empty()).collect();
    println!("{caps} {vowels} {} {:?}", sentences.len(), sentences.last());
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<&str> = words(text).filter(|w| seen.insert(w.to_lowercase())).collect();
    println!("{}", unique.join(" "));
    let mut letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).map(|c| c.to_ascii_lowercase()).collect();
    letters.sort_unstable();
    letters.dedup();
    let s: String = letters.into_iter().collect();
    println!("{s} {}", s.len());
    let padded = format!("[{:^9}] [{:*>6}] [{:#06x}] [{:+.2e}]", "mid", 42, 255, 12345.678);
    println!("{padded}");
}
"#);
    assert_eq!(
        out,
        "the   |   5\nhat   |   2\nsat   |   2\ncat   |   1\ncat's |   1\n12 distinct\ncat's 2\n0: The cat's  ... !tam\n1: line: the  ... .dne\n6 19 3 Some(\"New line: the end\")\nThe cat's hat CAT sat Twas that on mat New line end\nacdehilmnostw 13\n[   mid   ] [****42] [0x00ff] [+1.23e4]\n"
    );
}
