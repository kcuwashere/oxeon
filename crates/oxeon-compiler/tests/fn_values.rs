//! Functions as values: function items passed where an `Fn` is expected
//! (`fold(f64::MIN, f64::max)`, `map(i32::abs)`, `map(Shape::area)`), and
//! `fn` pointers.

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
fn functions_where_closures_go() {
    let out = run(r#"
fn double(x: i32) -> i32 { x * 2 }
fn apply<F: Fn(i32) -> i32>(f: F, x: i32) -> i32 { f(x) }
fn first<T: Copy>(v: &[T]) -> T { v[0] }

#[derive(Debug)]
struct Wrap(i32);

fn main() {
    let highest = vec![1.5, -3.0, 2.0].into_iter().fold(f64::MIN, f64::max);
    let abs: Vec<i32> = vec![-1, 2, -3].into_iter().map(i32::abs).collect();
    println!("{highest} {abs:?} {}", apply(double, 4));
    let f = double;
    let g = first::<u8>;
    println!("{} {} {:?}", f(5), g(&[9, 8]), Some(3).map(double));
    let wrapped: Vec<Wrap> = vec![1, 2].into_iter().map(Wrap).collect();
    let somes: Vec<Option<i32>> = vec![1, 2].into_iter().map(Some).collect();
    let words = vec![String::from("ab"), String::from("c")];
    let lens: Vec<usize> = words.iter().map(String::len).collect();
    println!("{wrapped:?} {somes:?} {lens:?}");
}
"#);
    assert_eq!(
        out,
        "2 [1, 2, 3] 8\n10 9 Some(6)\n[Wrap(1), Wrap(2)] [Some(1), Some(2)] [2, 1]\n"
    );
}

#[test]
fn fn_pointers() {
    let out = run(r#"
struct Op {
    name: &'static str,
    run: fn(i32, i32) -> i32,
}

fn add(a: i32, b: i32) -> i32 { a + b }
fn mul(a: i32, b: i32) -> i32 { a * b }
fn pick(big: bool) -> fn(i32, i32) -> i32 { if big { mul } else { add } }

fn main() {
    let ops = [Op { name: "add", run: add }, Op { name: "mul", run: mul }];
    for op in &ops {
        println!("{} {}", op.name, (op.run)(6, 7));
    }
    println!("{}", pick(true)(3, 4));
    let table: Vec<fn(i32, i32) -> i32> = vec![add, mul, |a, b| a - b];
    let results: Vec<i32> = table.iter().map(|f| f(10, 2)).collect();
    println!("{results:?}");
    let inc: fn(i32) -> i32 = |x| x + 1;
    let p: fn(i32, i32) -> i32 = add;
    println!("{} {}", inc(6), p == (add as fn(i32, i32) -> i32));
}
"#);
    assert_eq!(out, "add 13\nmul 42\n12\n[12, 20, 8]\n7 true\n");
}

#[test]
fn trait_methods() {
    let out = run(r#"
trait Shape {
    fn area(&self) -> f64;
    fn name() -> &'static str;
}
struct Square(f64);
impl Shape for Square {
    fn area(&self) -> f64 { self.0 * self.0 }
    fn name() -> &'static str { "square" }
}
fn main() {
    let shapes = vec![Square(2.0), Square(3.0)];
    let areas: Vec<f64> = shapes.iter().map(Shape::area).collect();
    let same: Vec<f64> = shapes.iter().map(Square::area).collect();
    let f: fn(&Square) -> f64 = Shape::area;
    let name: fn() -> &'static str = Square::name;
    println!("{areas:?} {same:?} {} {}", f(&Square(4.0)), name());
}
"#);
    assert_eq!(out, "[4.0, 9.0] [4.0, 9.0] 16 square\n");
}

#[test]
fn the_compilers_own_traits() {
    let out = run(r#"
#[derive(Clone, Debug)]
struct P(i32);
fn main() {
    let ps = vec![P(1), P(2)];
    let copies: Vec<P> = ps.iter().map(Clone::clone).collect();
    let texts: Vec<String> = vec![1, 2].iter().map(ToString::to_string).collect();
    let owned: Vec<String> = vec!["a", "b"].into_iter().map(String::from).collect();
    let more: Vec<String> = vec!["c"].into_iter().map(str::to_owned).collect();
    let wide: Vec<i64> = vec![1_i32, 2].into_iter().map(Into::into).collect();
    let wider: Vec<i64> = vec![3_i32].into_iter().map(i64::from).collect();
    let f: fn(&str) -> String = String::from;
    println!("{copies:?} {texts:?} {owned:?} {more:?} {wide:?} {wider:?} {}", f("ptr"));
}
"#);
    assert_eq!(
        out,
        "[P(1), P(2)] [\"1\", \"2\"] [\"a\", \"b\"] [\"c\"] [1, 2] [3] ptr\n"
    );
}

#[test]
fn mismatched_functions() {
    let errs = errors(
        r#"
fn add(a: i32, b: i32) -> i32 { a + b }
fn half(x: f64) -> f64 { x / 2.0 }
fn main() {
    let n = 3;
    let v: Vec<i32> = vec![1, 2].into_iter().map(add).collect();
    let w: Vec<i32> = vec![1, 2].into_iter().map(half).collect();
    let p: fn(i32) -> i32 = |x| x + n;
}
"#,
    );
    assert_eq!(
        errs,
        [
            "function is expected to take 1 argument, but it takes 2 arguments",
            "type mismatch in function arguments",
            "closures can only be coerced to `fn` types if they do not capture any variables",
        ]
    );
}

/// `dyn Fn`, `dyn FnMut` and `dyn FnOnce` values are called through their
/// method table, behind a `Box` or a reference: a returned one (`f()()`),
/// in a `Vec`, a field or a `HashMap`.
#[test]
fn dyn_fn_values_are_called() {
    assert_eq!(
        run(r#"
use std::collections::HashMap;
fn adder(n: i32) -> Box<dyn Fn(i32) -> i32> { Box::new(move |x| x + n) }
fn apply(f: &dyn Fn(i32) -> i32, x: i32) -> i32 { f(x) }
fn twice(f: &mut dyn FnMut()) { f(); f(); }
struct Button { label: String, on_click: Box<dyn Fn(&str) -> String> }
fn main() {
    println!("{}", adder(2)(3));
    let fs: Vec<Box<dyn Fn(i32) -> i32>> = vec![adder(1), Box::new(|x| x * 10), adder(-5)];
    let total: i32 = fs.iter().map(|f| f(4)).sum();
    println!("{} {}", total, fs[1](2));
    let k = 7;
    println!("{}", apply(&|x| x * k, 3));
    let mut count = 0;
    twice(&mut || count += 1);
    println!("{}", count);
    let mut c = 0;
    let mut inc: Box<dyn FnMut() -> i32> = Box::new(move || { c += 1; c });
    inc();
    println!("{}", inc());
    let b = Button { label: String::from("ok"), on_click: Box::new(|who| format!("clicked by {}", who)) };
    println!("{}: {}", b.label, (b.on_click)("me"));
    let mut ops: HashMap<&str, Box<dyn Fn(f64, f64) -> f64>> = HashMap::new();
    ops.insert("add", Box::new(|a, b| a + b));
    ops.insert("mul", Box::new(|a, b| a * b));
    println!("{} {}", ops["add"](2.0, 3.0), ops.get("mul").unwrap()(2.0, 3.0));
    let once: Box<dyn FnOnce() -> String> = Box::new(|| String::from("once"));
    println!("{}", once());
}
"#),
        concat!(
            "5\n",
            "44 20\n",
            "21\n",
            "2\n",
            "2\n",
            "ok: clicked by me\n",
            "5 6\n",
            "once\n",
        )
    );
    let e = errors("fn main() { let f: Box<dyn Fn(i32) -> i32> = Box::new(|x: u8| x); }\n");
    assert!(e.iter().any(|m| m.contains("mismatched types")), "{e:?}");
}
