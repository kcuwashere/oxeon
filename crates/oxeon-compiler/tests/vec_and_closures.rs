//! `Vec`'s methods for changing lists (insert, remove, sort, ...), closures
//! inside generic functions, and `print!` without a newline.

use oxeon_compiler::format::{Level, render};
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig, Value};

fn compile(src: &str) -> oxeon_compiler::Compiled {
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
    compiled
}

/// Calls `function`: its result, and what it printed (or why it failed).
fn run(compiled: &oxeon_compiler::Compiled, function: &str) -> (Option<Value>, String) {
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    let result = instance.call(function, &[]);
    let calls = instance.take_host_calls();
    let mut out = String::new();
    for call in &calls {
        if let HostCall::Log { site, args } = call {
            let site = &compiled.log_sites[*site as usize];
            assert!(matches!(site.level, Level::Print), "{site:?}");
            out.push_str(&render(&site.pieces, args));
        }
    }
    match result {
        Ok(v) => (v.first().copied(), out),
        Err(e) => {
            let message = match HostCall::panic_in(&calls) {
                Some((site, args)) => render(&compiled.log_sites[site as usize].pieces, args),
                None => e.to_string(),
            };
            (None, format!("{out}error: {message}"))
        }
    }
}

const VEC: &str = r#"
fn show(v: &Vec<i32>) {
    for x in v {
        print!("{x} ");
    }
    println!("|");
}

pub fn changes() {
    let mut v = vec![5, 3, 8, 1];
    v.insert(0, 7);
    v.insert(5, 2);
    show(&v);
    let removed = v.remove(1);
    println!("{removed}");
    v.swap(0, 4);
    show(&v);
    let last = v.swap_remove(0);
    println!("{last}");
    show(&v);
    v.reverse();
    show(&v);
    v.truncate(2);
    show(&v);
    v.extend(10..13);
    let mut more = vec![100];
    v.append(&mut more);
    show(&v);
    println!("{}", more.len());
    *v.first_mut().unwrap() += 1;
    *v.last_mut().unwrap() += 1;
    show(&v);
}

pub fn sorting() {
    let mut v = vec![5, 3, 8, 1, 9, 2, 8, 3];
    v.sort();
    show(&v);
    v.dedup();
    show(&v);
    println!("{} {}", v.contains(&9), v.contains(&4));
    match v.binary_search(&8) {
        Ok(i) => println!("found {i}"),
        Err(i) => println!("not found {i}"),
    }
    match v.binary_search(&4) {
        Ok(i) => println!("found {i}"),
        Err(i) => println!("not found {i}"),
    }
    v.retain(|x| x % 2 == 1);
    show(&v);
    // Stable: equal keys keep their order.
    let mut pairs = vec![(3, 1), (1, 2), (3, 0), (2, 5)];
    pairs.sort_by_key(|p| p.0);
    for p in &pairs {
        print!("{}{} ", p.0, p.1);
    }
    println!();
    let mut big = Vec::new();
    let mut x: u32 = 7;
    for _ in 0..200 {
        x = (x.wrapping_mul(1103515245).wrapping_add(12345)) % 1000;
        big.push(x);
    }
    big.sort_unstable();
    let mut sorted = true;
    for i in 1..big.len() {
        if big[i - 1] > big[i] {
            sorted = false;
        }
    }
    println!("{sorted} {}", big.len());
}

pub fn bad_remove() {
    let mut v = vec![1, 2, 3];
    v.remove(5);
}

pub fn bad_insert() {
    let mut v = vec![1];
    v.insert(3, 0);
}
"#;

#[test]
fn vec_changes() {
    let c = compile(VEC);
    assert_eq!(
        run(&c, "changes").1,
        "7 5 3 8 1 2 |\n5\n2 3 8 1 7 |\n2\n7 3 8 1 |\n1 8 3 7 |\n1 8 |\n1 8 10 11 12 100 |\n0\n2 8 10 11 12 101 |\n"
    );
}

#[test]
fn vec_sorting_and_searching() {
    let c = compile(VEC);
    assert_eq!(
        run(&c, "sorting").1,
        "1 2 3 3 5 8 8 9 |\n1 2 3 5 8 9 |\ntrue false\nfound 4\nnot found 3\n1 3 5 9 |\n12 25 31 30 \ntrue 200\n"
    );
}

#[test]
fn bad_indices_panic_as_in_rust() {
    let c = compile(VEC);
    assert_eq!(
        run(&c, "bad_remove").1,
        "error: panicked at 77:7: removal index (is 5) should be < len (is 3)"
    );
    assert_eq!(
        run(&c, "bad_insert").1,
        "error: panicked at 82:7: insertion index (is 3) should be <= len (is 1)"
    );
}

#[test]
fn closures_in_generic_functions() {
    let c = compile(
        r#"
        fn apply<F: FnMut(&i32, &i32) -> bool>(mut less: F) -> bool {
            less(&1, &2)
        }
        // A closure that captures a generic closure, called from another
        // generic function.
        fn by_key<K: Ord, F: FnMut(&i32) -> K>(mut f: F) -> bool {
            apply(|a: &i32, b: &i32| f(a) < f(b))
        }
        // A closure whose parameters are of a generic type.
        fn largest<T: Copy + PartialOrd>(v: &Vec<T>) -> T {
            let mut best = v[0];
            v.iter().for_each(|x| {
                if *x > best {
                    best = *x;
                }
            });
            best
        }
        pub fn keyed() -> bool {
            by_key(|x| *x * 2) && !by_key(|x| -*x)
        }
        pub fn biggest() -> f32 {
            let a = largest(&vec![3, 9, 4]);
            let b = largest(&vec![1.5, 0.5]);
            a as f32 + b
        }
        "#,
    );
    assert_eq!(run(&c, "keyed").0, Some(Value::I32(1)));
    assert_eq!(run(&c, "biggest").0, Some(Value::F32(10.5)));
}

#[test]
fn print_has_no_newline() {
    let c = compile(
        r#"
        pub fn f() {
            print!("a");
            print!("b{}", 1);
            println!();
            println!("c");
        }
        "#,
    );
    assert_eq!(run(&c, "f").1, "ab1\nc\n");
}

const DERIVES: &str = r#"
#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct P {
    x: i32,
    y: i32,
}

#[derive(Clone, PartialEq, PartialOrd)]
enum Shape {
    Dot,
    Circle(f32),
    Rect { w: f32, h: f32 },
}

#[derive(Clone, PartialEq)]
struct Team {
    id: u32,
    scores: Vec<i32>,
    lead: Option<P>,
}

pub fn compare() {
    let a = P { x: 1, y: 2 };
    let b = P { x: 1, y: 3 };
    println!("{} {} {} {}", a == b, a != b, a < b, a >= b);
    let s = vec![Shape::Rect { w: 1.0, h: 2.0 }, Shape::Dot, Shape::Circle(2.0), Shape::Circle(1.0)];
    println!("{} {}", s[0] == Shape::Rect { w: 1.0, h: 2.0 }, s[2] == s[3]);
    println!("{} {} {}", Shape::Dot < Shape::Circle(0.0), s[3] < s[2], s[0] > s[2]);
    println!("{} {}", Some(3) == Some(3), Some(1) < None::<i32>);
    println!("{}", (1, 'a', true) < (1, 'b', false));
    let vs = vec![vec![1, 2], vec![1]];
    println!("{} {}", vs[1] < vs[0], vs.contains(&vec![1]));
    let mut ps = vec![b, a, P { x: 0, y: 9 }];
    ps.sort();
    for p in &ps {
        print!("({},{}) ", p.x, p.y);
    }
    println!();
}

pub fn clone() {
    let t = Team { id: 7, scores: vec![1, 2, 3], lead: Some(P { x: 1, y: 2 }) };
    let mut u = t.clone();
    u.scores.push(4);
    println!("{} {} {}", t == u, t.scores.len(), u.scores.len());
    println!("{}", t == t.clone());
    let r = &u;
    let c = r.clone();
    println!("{} {}", c.id, 5.clone());
    let shapes = vec![Shape::Circle(1.0), Shape::Dot];
    let copy = shapes.clone();
    println!("{}", copy == shapes);
}
"#;

#[test]
fn derived_comparisons() {
    let c = compile(DERIVES);
    assert_eq!(
        run(&c, "compare").1,
        "false true true false\ntrue false\ntrue true true\ntrue false\ntrue\ntrue true\n(0,9) (1,2) (1,3) \n"
    );
}

#[test]
fn derived_clone_copies_deeply() {
    let c = compile(DERIVES);
    assert_eq!(run(&c, "clone").1, "false 3 4\ntrue\n7 5\ntrue\n");
}

#[test]
fn comparing_or_cloning_without_the_derive_is_an_error() {
    let errors = match oxeon_compiler::compile(
        "struct Q { x: i32 }\n\
         pub fn f() -> bool { let a = Q { x: 1 }; let b = Q { x: 2 }; let c = a.clone(); a < b }",
    ) {
        Ok(_) => panic!("compiled"),
        Err(e) => e,
    };
    let messages: Vec<&str> = errors.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "no method named `clone` found for `Q`",
            "binary operation `<` cannot be applied to type `Q`",
        ]
    );
    assert_eq!(
        errors[1].help,
        [
            "add `#[derive(PartialEq, PartialOrd)]` to the type, to compare its values field by field"
        ]
    );
}

#[test]
fn enums_print_with_debug() {
    let c = compile(
        r#"
        #[derive(Debug, Clone, Copy)]
        struct P { x: i32, y: i32 }

        #[derive(Debug)]
        enum Shape { Dot, Circle(f32), Rect { w: f32, h: f32 }, At(P, Option<i32>) }

        pub fn f() {
            let shapes = vec![
                Shape::Dot,
                Shape::Circle(1.5),
                Shape::Rect { w: 2.0, h: 3.0 },
                Shape::At(P { x: 1, y: 2 }, Some(7)),
            ];
            for s in &shapes {
                println!("{s:?}");
            }
            let r: Result<u32, bool> = Err(true);
            println!("{:?} {:?} {:?} {:?}", Some(3), None::<u8>, r, Ok::<u32, bool>(5));
            println!("a {:?} b {}", Some(Some(1)), 42);
            println!("{:#?}", shapes[3]);
        }
        "#,
    );
    assert_eq!(
        run(&c, "f").1,
        "Dot\nCircle(1.5)\nRect { w: 2.0, h: 3.0 }\nAt(P { x: 1, y: 2 }, Some(7))\n\
         Some(3) None Err(true) Ok(5)\na Some(Some(1)) b 42\n\
         At(\n    P {\n        x: 1,\n        y: 2,\n    },\n    Some(\n        7,\n    ),\n)\n"
    );
}

fn errors(src: &str) -> Vec<String> {
    oxeon_compiler::compile(src)
        .err()
        .expect("an error")
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// `for x in v` on a `Vec<T>` by value, in generic code too, moves the
/// elements out through `into_iter`, and moves `v`, as in Rust.
#[test]
fn for_over_a_vec_by_value() {
    let (_, out) = run(
        &compile(
            r#"
struct Bag<T> { items: Vec<T> }
impl<T> From<Vec<T>> for Bag<T> {
    fn from(v: Vec<T>) -> Bag<T> {
        let mut items = Vec::new();
        for x in v { items.push(x); }
        Bag { items }
    }
}
fn take<T>(v: Vec<T>) -> usize { let mut n = 0; for _x in v { n += 1; } n }
fn main() {
    let b = Bag::from(vec![1, 2, 3]);
    println!("{} {}", b.items.len(), take(vec!['a']));
}
"#,
        ),
        "main",
    );
    assert_eq!(out, "3 1\n");
    assert_eq!(
        errors(
            "fn main() {\n\
                 let v = vec![String::from(\"a\")];\n\
                 for s in v { println!(\"{s}\"); }\n\
                 println!(\"{}\", v.len());\n\
             }\n"
        ),
        ["borrow of moved value `v`"]
    );
}

/// `vec![value; n]` clones the value, as Rust's: `n - 1` clones, then the
/// value itself (none, and it's dropped, for 0), so `String`s, lists and
/// your own types with `impl Clone` work, and generic code reaches your
/// `clone`. What rustc's build prints.
#[test]
fn vec_repeat_clones() {
    let (_, out) = run(
        &compile(
            r#"struct Noisy(u32);

impl Clone for Noisy {
    fn clone(&self) -> Noisy {
        println!("clone {}", self.0);
        Noisy(self.0 + 10)
    }
}

impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

#[derive(Clone, Debug)]
struct Point {
    x: i32,
    label: String,
}

fn main() {
    let n = 3;
    let mut names = vec![String::new(); n];
    names[1].push_str("b");
    println!("{:?}", names);
    let grid = vec![vec![0u8; 2]; 3];
    println!("{:?}", grid);
    let maybe = vec![Some(String::from("x")); 2];
    println!("{:?}", maybe);
    let points = vec![Point { x: 1, label: String::from("p") }; 2];
    println!("{:?}", points);
    let noisy = vec![Noisy(1); 3];
    println!("made {}", noisy.len());
    let none = vec![Noisy(2); 0];
    println!("made {}", none.len());
    drop(noisy);
    println!("end");
}
"#,
        ),
        "main",
    );
    assert_eq!(
        out,
        r#"["", "b", ""]
[[0, 0], [0, 0], [0, 0]]
[Some("x"), Some("x")]
[Point { x: 1, label: "p" }, Point { x: 1, label: "p" }]
clone 1
clone 1
made 3
drop 2
made 0
drop 11
drop 11
drop 1
end
"#
    );
}

/// A closure without `move` takes a variable by value when it moves it
/// (`let n = name;`, `drop(s)`, `for w in words`, a method taking `self`,
/// the result, `s + "!"`), and by reference otherwise, as Rust's does.
#[test]
fn closures_take_what_they_move() {
    let compiled = compile(
        r#"#[derive(Debug)]
struct Job { name: String, n: u32 }

fn take(s: String) -> usize { s.len() }

fn run<F: FnOnce() -> usize>(f: F) -> usize { f() }

fn main() {
    let name = String::from("job");
    let v = vec![1, 2, 3];
    let f = || {
        let n = name;
        println!("{} {}", n, v.len());
    };
    f();
    println!("{:?}", v);

    let s = String::from("abc");
    let count = 5;
    println!("{}", run(|| take(s) + count));
    println!("{}", count);

    let words = vec![String::from("a"), String::from("bb")];
    let g = || {
        let mut total = 0;
        for w in words {
            total += w.len();
        }
        total
    };
    println!("{}", g());

    let text = String::from("xyz");
    let h = || text.into_bytes().len();
    println!("{}", h());

    let job = Job { name: String::from("j"), n: 2 };
    let k = || job;
    println!("{:?}", k());

    let label = String::from("l");
    let m = || {
        let shown = &label;
        println!("{} {}", shown, label.len());
    };
    m();
    m();
    println!("{}", label);

    let greeting = String::from("hi");
    let p = || greeting + "!";
    println!("{}", p());

    let o: Option<String> = Some(String::from("o"));
    let q = || { if true { o } else { None } };
    println!("{:?}", q());
}
"#,
    );
    assert_eq!(
        run(&compiled, "main").1,
        r#"job 3
[1, 2, 3]
8
5
3
3
Job { name: "j", n: 2 }
l 1
l 1
l
hi!
Some("o")
"#
    );
}

/// `Job { name }` in a closure captures `name` (by value: it moves it).
#[test]
fn closures_capture_shorthand_fields() {
    let compiled = compile(
        r#"#[derive(Debug)]
struct Job { name: String, n: u32 }
fn main() {
    let name = String::from("j");
    let n = 3;
    let k = || Job { name, n };
    println!("{:?} {}", k(), n);
    let tag = String::from("t");
    let show = || format!("{} {}", tag, tag.len());
    println!("{} {} {}", show(), show(), tag);
}
"#,
    );
    assert_eq!(
        run(&compiled, "main").1,
        r#"Job { name: "j", n: 3 } 3
t 1 t 1 t
"#
    );
}
