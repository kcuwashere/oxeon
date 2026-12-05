//! `macro_rules!`: programs' own macros, expanded before they're
//! compiled. The outputs are `rustc`'s for the same programs.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints, and its panic's message if it panics.
fn run(src: &str) -> String {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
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

/// The errors compiling `src` gives: each message and the text it points at.
fn errors(src: &str) -> Vec<(String, String)> {
    let Err(errors) = oxeon_compiler::compile(src) else {
        panic!("it compiles")
    };
    errors
        .into_iter()
        .map(|e| (e.message, src[e.span.range()].to_owned()))
        .collect()
}

/// Expressions, blocks, repetitions with separators (and a trailing one),
/// recursion, items, `tt` munching and macros calling macros.
#[test]
fn macros_expand_as_in_rust() {
    assert_eq!(
        run(r#"macro_rules! add {
    ($a:expr, $b:expr) => {
        $a + $b
    };
}

macro_rules! square {
    ($x:expr) => {{
        let v = $x;
        v * v
    }};
}

macro_rules! my_vec {
    () => { Vec::new() };
    ($($x:expr),+ $(,)?) => {{
        let mut v = Vec::new();
        $(v.push($x);)+
        v
    }};
}

macro_rules! max {
    ($x:expr) => { $x };
    ($x:expr, $($rest:expr),+) => {{
        let a = $x;
        let b = max!($($rest),+);
        if a > b { a } else { b }
    }};
}

macro_rules! point {
    ($name:ident { $($field:ident: $ty:ty),* }) => {
        #[derive(Debug)]
        struct $name { $($field: $ty),* }
    };
}

point!(Pos { x: i32, y: i32 });

macro_rules! hashmap {
    ($($k:expr => $v:expr),* $(,)?) => {{
        let mut m = std::collections::HashMap::new();
        $(m.insert($k, $v);)*
        m
    }};
}

macro_rules! count {
    () => { 0usize };
    ($head:tt $($tail:tt)*) => { 1usize + count!($($tail)*) };
}

macro_rules! show {
    ($($arg:tt)*) => { println!("[show] {}", format!($($arg)*)) };
}

fn main() {
    println!("{}", 2 * add!(1, 2));
    println!("{}", square!(1 + 2));
    let v: Vec<i32> = my_vec![1, 2, 3,];
    let e: Vec<i32> = my_vec![];
    println!("{:?} {:?}", v, e);
    println!("{}", max!(3, 9, 4));
    let p = Pos { x: 1, y: -2 };
    println!("{:?}", p);
    let m = hashmap! { "a" => 1, "b" => 2 };
    let mut keys: Vec<_> = m.keys().collect();
    keys.sort();
    println!("{:?}", keys);
    println!("{}", count!(a b c d));
    show!("{} and {}", 1, "two");
    match 5 {
        x if x > add!(1, 1) => println!("big {}", x),
        _ => println!("small"),
    }
}
"#),
        "6\n9\n[1, 2, 3] []\n9\nPos { x: 1, y: -2 }\n[\"a\", \"b\"]\n4\n[show] 1 and two\nbig 5\n"
    );
}

/// Macros that write `impl` blocks and methods, nested repetitions,
/// `$crate`, rules chosen by a keyword, a macro defined in a function
/// (and one defined again, which shadows it).
#[test]
fn macros_write_items_and_shadow() {
    assert_eq!(
        run(r#"use std::fmt;

macro_rules! impl_area {
    ($($t:ident => $e:expr),* $(,)?) => {
        $(
            impl $t {
                fn area(&self) -> f64 {
                    let s = self;
                    $e(s)
                }
            }
        )*
    };
}

struct Square(f64);
struct Circle(f64);

impl_area! {
    Square => |s: &Square| s.0 * s.0,
    Circle => |c: &Circle| 3.0 * c.0 * c.0,
}

macro_rules! getters {
    ($name:ident { $($field:ident : $ty:ty),* }) => {
        struct $name { $($field: $ty),* }
        impl $name {
            $(fn $field(&self) -> $ty { self.$field.clone() })*
        }
    };
}

getters!(User { name: String, age: u32 });

macro_rules! matrix {
    ($([$($x:expr),*]),*) => {
        vec![$(vec![$($x),*]),*]
    };
}

macro_rules! helper_call {
    ($x:expr) => { $crate::double($x) };
}

fn double(x: i32) -> i32 { x * 2 }

macro_rules! op {
    (add $a:expr, $b:expr) => { $a + $b };
    (mul $a:expr, $b:expr) => { $a * $b };
    (neg $a:expr) => { -$a };
}

macro_rules! sum_tt {
    () => { 0 };
    ($x:literal $($rest:tt)*) => { $x + sum_tt!($($rest)*) };
}

struct Wrapper(Vec<i32>);
impl fmt::Display for Wrapper {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        macro_rules! w { ($($t:tt)*) => { write!(f, $($t)*)? }; }
        w!("[");
        for (i, x) in self.0.iter().enumerate() {
            if i > 0 { w!(", "); }
            w!("{}", x);
        }
        w!("]");
        Ok(())
    }
}

fn main() {
    println!("{} {}", Square(2.0).area(), Circle(1.0).area());
    let u = User { name: String::from("ana"), age: 30 };
    println!("{} {}", u.name(), u.age());
    let m: Vec<Vec<i32>> = matrix![[1, 2], [3, 4], [5, 6]];
    println!("{:?}", m);
    println!("{}", helper_call!(21));
    println!("{} {} {}", op!(add 1, 2), op!(mul 3, 4), op!(neg 5));
    println!("{}", sum_tt!(1 2 3 4));
    println!("{}", Wrapper(vec![1, 2, 3]));
    macro_rules! local { () => { "first" }; }
    print!("{} ", local!());
    macro_rules! local { () => { "second" }; }
    println!("{}", local!());
}
"#),
        "4 3\nana 30\n[[1, 2], [3, 4], [5, 6]]\n42\n3 12 -5\n10\n[1, 2, 3]\nfirst second\n"
    );
}

/// A panic in an expansion is where the macro was called.
#[test]
fn a_panic_in_an_expansion_is_at_the_call() {
    let src = "macro_rules! at {\n    ($v:expr, $i:expr) => {\n        $v[$i]\n    };\n}\nfn main() {\n    let v: Vec<i32> = Vec::new();\n    println!(\"{}\", at!(v, 3));\n}\n";
    assert_eq!(
        run(src),
        "panicked at 8:20: index out of bounds: the len is 0 but the index is 3"
    );
}

/// What's wrong in an expansion is said at the call; what's wrong with the
/// macro or the call, where it is.
#[test]
fn errors_are_at_the_call() {
    let add = "macro_rules! add {\n    ($a:expr, $b:expr) => {\n        $a + $b\n    };\n}\n";
    assert_eq!(
        errors(&format!(
            "{add}fn main() {{\n    let x: i32 = add!(1, \"two\");\n    println!(\"{{x}}\");\n}}\n"
        )),
        [(
            "mismatched types: expected `{integer}`, found `str`".to_owned(),
            "add!(1, \"two\")".to_owned()
        )]
    );
    assert_eq!(
        errors(&format!(
            "{add}fn main() {{\n    println!(\"{{}}\", add!(1));\n}}\n"
        )),
        [(
            "no rules of `add!` match this call".to_owned(),
            "add!(1)".to_owned()
        )]
    );
    // After the expansion, places are where they were.
    assert_eq!(
        errors(&format!(
            "{add}fn main() {{\n    let a = add!(1, 2);\n    let b: bool = a;\n}}\n"
        )),
        [(
            "mismatched types: expected `bool`, found `{integer}`".to_owned(),
            "a".to_owned()
        )]
    );
}
