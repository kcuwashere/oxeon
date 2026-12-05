//! Rust's paths for the standard library (`std::vec::Vec`,
//! `core::option::Option`, `alloc::collections::HashMap`), `use` and items
//! inside function bodies, and an error for what `std` doesn't have.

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
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
        }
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
fn rusts_paths_reach_the_prelude() {
    let out = run(r#"
use alloc::collections::HashMap;
use core::cmp::Ordering;
use std::iter::{FromIterator, Iterator};
use std::ops::Add;

fn total(v: &std::vec::Vec<i32>) -> core::option::Option<i32> {
    Some(v.iter().sum())
}

fn twice<T: Add<Output = T> + Copy>(x: T) -> T {
    x + x
}

fn main() {
    let mut m: HashMap<&str, i32> = HashMap::new();
    m.insert("a", 1);
    let v: Vec<i32> = Vec::from_iter((1..4).map(|x| x * 2));
    let r: std::result::Result<i32, std::string::String> = Ok(twice(3));
    let b: std::boxed::Box<i32> = Box::new(5);
    println!("{:?} {} {:?} {:?} {} {}", total(&v), m.len(), r, 1.cmp(&2) == Ordering::Less, *b, "7".parse::<i32>().unwrap());
}
"#);
    assert_eq!(out, "Some(12) 1 Ok(6) true 5 7\n");
}

#[test]
fn use_and_types_inside_functions() {
    let out = run(r#"
fn main() {
    use std::collections::HashSet;
    #[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
    struct P(i32);
    enum Shape { Dot, Line(i32) }
    let s: HashSet<i32> = vec![1, 2, 2].into_iter().collect();
    let a = P(1);
    let b = a;
    let len = match Shape::Line(4) { Shape::Dot => 0, Shape::Line(n) => n };
    println!("{} {} {:?} {}", s.len(), a < P(2), b, len);
}
"#);
    assert_eq!(out, "2 true P(1) 4\n");
}

#[test]
fn what_std_does_not_have_is_an_error() {
    assert_eq!(
        errors("use std::mem::transmute;\nfn main() {}\n"),
        ["unresolved import `std::mem::transmute`"]
    );
    assert_eq!(
        errors("use std::collections::LinkedList;\nfn main() {}\n"),
        ["unresolved import `std::collections::LinkedList`"]
    );
    // What the compiler knows by name is fine.
    assert!(
        oxeon_compiler::compile(
            "use std::cmp::PartialEq;\nuse std::marker::Copy;\nuse std::fmt::Display;\nfn main() {}\n"
        )
        .is_ok()
    );
}

/// The library is a crate of its own: a program's items may take its names
/// (as in Rust, where they shadow the prelude's), and the library keeps
/// using its own.
#[test]
fn a_program_shadows_the_library() {
    let src = "struct String { n: i32 }\n\
               fn drop(n: i32) -> i32 { n * 2 }\n\
               fn main() {\n\
                   let s = String { n: 3 };\n\
                   let d = drop(s.n);\n\
                   let v: Vec<i32> = vec![1, 2];\n\
                   let t = std::string::String::from(\"ab\");\n\
                   println!(\"{} {} {}\", d, v.len(), t.len());\n\
               }\n";
    assert_eq!(run(src), "6 2 2\n");
}

/// `==` between different types: an `impl PartialEq<B> for A`, of the
/// library (`OsStr` with `str`) or the program's, as Rust's `PartialEq<Rhs>`.
#[test]
fn eq_between_different_types() {
    let out = run(r#"
use std::ffi::{OsStr, OsString};
use std::path::Path;

#[derive(Debug, Clone, Copy)]
struct Meters(f64);
#[derive(Debug, Clone, Copy)]
struct Feet(f64);

impl PartialEq<Feet> for Meters {
    fn eq(&self, other: &Feet) -> bool {
        (self.0 - other.0 * 0.3048).abs() < 1e-9
    }
}

impl PartialEq for Meters {
    fn eq(&self, other: &Meters) -> bool {
        self.0 == other.0
    }
}

impl PartialEq<i32> for Meters {
    fn eq(&self, other: &i32) -> bool {
        self.0 == *other as f64
    }
}

fn main() {
    let ext = Path::new("notes/a.txt").extension().unwrap();
    let owned = OsString::from("md");
    println!("{} {} {} {}", ext == "txt", ext != "md", "txt" == ext, owned == *"md");
    println!("{} {}", ext == OsStr::new("txt"), ext == OsStr::new("md"));
    let m = Meters(0.3048);
    println!("{} {} {}", m == Feet(1.0), m != Feet(2.0), m == Meters(0.3048));
    println!("{} {}", Meters(3.0) == 3, Meters(3.0) != 4);
}
"#);
    assert_eq!(
        out,
        "true true true true\ntrue false\ntrue true true\ntrue true\n"
    );
}

/// Iterator types at Rust's paths, in fields and signatures: a lexer over
/// a `Peekable<Chars>`, `slice::Iter`, `str::SplitWhitespace`,
/// `hash_map::Keys`, `btree_map::Iter`; and `VecDeque`'s rotations.
#[test]
fn iterator_types_have_rusts_paths() {
    let out = run(r#"
use std::collections::{btree_map, hash_map, BTreeMap, HashMap, VecDeque};
use std::iter::Peekable;
use std::str::Chars;

struct Lexer<'a> {
    chars: Peekable<Chars<'a>>,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        Lexer { chars: text.chars().peekable() }
    }

    fn number(&mut self) -> Option<u32> {
        while self.chars.next_if(|c| c.is_whitespace()).is_some() {}
        let mut n = None;
        while let Some(d) = self.chars.peek().and_then(|c| c.to_digit(10)) {
            n = Some(n.unwrap_or(0) * 10 + d);
            self.chars.next();
        }
        n
    }
}

fn evens(v: &[i32]) -> std::iter::StepBy<std::slice::Iter<'_, i32>> {
    v.iter().step_by(2)
}

fn words(s: &str) -> std::str::SplitWhitespace<'_> {
    s.split_whitespace()
}

fn keys(m: &HashMap<u8, u8>) -> hash_map::Keys<'_, u8, u8> {
    m.keys()
}

fn first(m: &BTreeMap<u8, char>) -> Option<(&u8, &char)> {
    let mut it: btree_map::Iter<'_, u8, char> = m.iter();
    it.next()
}

fn main() {
    let mut lexer = Lexer::new("12  345 6");
    let mut found = Vec::new();
    while let Some(n) = lexer.number() {
        found.push(n);
    }
    println!("{found:?}");
    println!("{:?}", evens(&[1, 2, 3, 4, 5]).collect::<Vec<_>>());
    println!("{}", words("a b  c").count());
    let m: HashMap<u8, u8> = HashMap::from([(7, 1)]);
    println!("{:?}", keys(&m).collect::<Vec<_>>());
    let b: BTreeMap<u8, char> = BTreeMap::from([(2, 'b'), (1, 'a')]);
    println!("{:?}", first(&b));
    let mut q: VecDeque<i32> = (1..=5).collect();
    q.rotate_left(2);
    q.insert(1, 9);
    let front = q.remove(0);
    println!("{:?} {:?}", q, front);
    println!("{:?} {:?}", std::char::from_u32(0x41), std::char::from_digit(7, 10));
}
"#);
    assert_eq!(
        out,
        "[12, 345, 6]\n[1, 3, 5]\n3\n[7]\nSome((1, 'a'))\n[9, 4, 5, 1, 2] Some(3)\nSome('A') Some('7')\n"
    );
}

/// `Copied` and `Cloned` with Rust's one parameter, named in a struct's
/// fields.
#[test]
fn copied_and_cloned_have_rusts_parameters() {
    let out = run(r#"
use std::iter::{Cloned, Copied};
use std::slice::Iter;

struct Scores<'a> {
    values: Copied<Iter<'a, u32>>,
    names: Cloned<Iter<'a, String>>,
}

fn main() {
    let v = vec![3u32, 1, 4];
    let names = vec![String::from("ann"), String::from("bo")];
    let mut s = Scores { values: v.iter().copied(), names: names.iter().cloned() };
    let first = s.values.next();
    let rest: u32 = s.values.sum();
    let all: Vec<String> = s.names.collect();
    println!("{:?} {} {:?}", first, rest, all);
    let back: Vec<u32> = v.iter().copied().rev().collect();
    println!("{:?} {}", back, v.iter().cloned().len());
    let m = v.iter().copied().max().unwrap().pow(2);
    println!("{m}");
}
"#);
    assert_eq!(out, "Some(3) 5 [\"ann\", \"bo\"]\n[4, 1, 3] 3\n16\n");
}
