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

/// A generic function as a `fn` pointer takes its type arguments from the
/// turbofish (`show::<String>`), also inside generic code (`show::<T>`),
/// where its arguments say nothing of them.
#[test]
fn turbofish_on_a_function_pointer() {
    let out = run(r#"
fn show<T: std::fmt::Debug + Default>(n: usize) {
    println!("{} {:?}", n, T::default());
}
fn pick<T: std::fmt::Debug + Default>() -> fn(usize) {
    let f: fn(usize) = show::<T>;
    f
}
fn main() {
    let f = pick::<u8>();
    f(3);
    let g: fn(usize) = show::<String>;
    g(4);
}
"#);
    assert_eq!(out, "3 0\n4 \"\"\n");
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

/// `impl Trait` in a parameter is a type parameter of its own, bounded by
/// the trait (`impl Display`, `impl Fn(i32) -> i32`, `&mut impl FnMut(u8)`,
/// `impl Iterator<Item = u32>`, `&[impl AsRef<str>]`), in functions, methods
/// and traits.
#[test]
fn impl_trait_parameters() {
    assert_eq!(
        run(r#"
use std::fmt::Display;
fn show(x: impl Display) -> String { format!("<{}>", x) }
fn both(a: impl Display, b: impl Display) -> String { format!("{} {}", a, b) }
fn ap(f: impl Fn(i32) -> i32) -> i32 { f(1) }
fn each(f: &mut impl FnMut(u8)) { f(1); f(2); }
fn total(items: impl Iterator<Item = u32>) -> u32 { items.sum() }
fn lens(v: &[impl AsRef<str>]) -> usize { v.iter().map(|s| s.as_ref().len()).sum() }
struct P;
impl P { fn tell(&self, x: impl Display) -> String { format!("P {}", x) } }
fn main() {
    println!("{} {} {}", show(3), show("s"), both(1.5, 'c'));
    let k = 10;
    println!("{}", ap(|x| x + k));
    let mut seen = Vec::new();
    each(&mut |x| seen.push(x));
    println!("{:?}", seen);
    println!("{}", total(vec![1u32, 2, 3].into_iter()));
    println!("{}", total((1..4).map(|x| x * 2)));
    println!("{}", lens(&["ab", "c"]));
    println!("{}", P.tell(7));
}
"#),
        concat!(
            "<3> <s> 1.5 c\n",
            "11\n",
            "[1, 2]\n",
            "6\n",
            "12\n",
            "3\n",
            "P 7\n",
        )
    );
    assert_eq!(
        run(r#"
use std::fmt::Display;
trait Log { fn log(&self, x: impl Display) -> String; fn twice(&self, a: impl Display, b: impl Display) -> String { format!("{}{}", self.log(a), self.log(b)) } }
struct L;
impl Log for L { fn log(&self, x: impl Display) -> String { format!("[{}]", x) } }
fn main() { println!("{}", L.twice(1, "two")); }
"#),
        "[1][two]\n"
    );
    let e = errors(
        "use std::fmt::Display;\nstruct V;\nfn show(x: impl Display) -> String { format!(\"{}\", x) }\nfn main() { show(V); }\n",
    );
    assert_eq!(e, ["the trait `Display` isn't implemented for `V`"]);
}

/// `-> impl Trait` is the type the body returns: a closure (`impl Fn`,
/// `impl FnMut` keeping its state), an iterator chain, one built on
/// another, generic, and from a method. A `FnMut` closure changes itself,
/// not a copy.
#[test]
fn impl_trait_returns() {
    assert_eq!(
        run(r#"
use std::fmt::Display;
fn adder(n: i32) -> impl Fn(i32) -> i32 { move |x| x + n }
fn shout(s: &str) -> impl Display { s.to_uppercase() }
fn evens(limit: u32) -> impl Iterator<Item = u32> { (0..limit).filter(|x| x % 2 == 0) }
fn doubled(limit: u32) -> impl Iterator<Item = u32> { evens(limit).map(|x| x * 2) }
fn counter() -> impl FnMut() -> u32 { let mut c = 0; move || { c += 1; c } }
fn pick<T: Clone>(v: &[T]) -> impl Iterator<Item = T> + '_ { v.iter().cloned() }
struct Bag { items: Vec<String> }
impl Bag { fn names(&self) -> impl Iterator<Item = &String> { self.items.iter() } }
fn main() {
    println!("{}", adder(2)(3));
    let f = adder(10);
    println!("{} {}", f(1), f(2));
    println!("{}", shout("hey"));
    println!("{:?}", evens(10).collect::<Vec<_>>());
    println!("{}", doubled(10).sum::<u32>());
    let mut c = counter();
    c();
    println!("{}", c());
    let v: Vec<String> = pick(&[String::from("a"), String::from("b")]).collect();
    println!("{:?}", v);
    let b = Bag { items: vec![String::from("x"), String::from("y")] };
    for n in b.names() { print!("{} ", n); }
    println!();
    println!("{}", evens(7).count());
}
"#),
        concat!(
            "5\n",
            "11 12\n",
            "HEY\n",
            "[0, 2, 4, 6, 8]\n",
            "40\n",
            "2\n",
            "[\"a\", \"b\"]\n",
            "x y \n",
            "4\n",
        )
    );
    assert_eq!(
        run(
            "fn main() { let mut c = 0; let mut inc = move || { c += 1; c }; inc(); println!(\"{} {}\", inc(), c); }\n"
        ),
        "2 0\n"
    );
}

/// `Box::new(|x| ..)` where a `Box<dyn Fn(A) -> R>` is expected: the
/// closure's parameter is an `A`, as Rust infers it (its methods work).
#[test]
fn boxed_closures_take_their_parameters_from_the_box() {
    assert_eq!(
        run(r#"fn main() {
    let sq: Box<dyn Fn(&u32) -> u32> = Box::new(|x| x.pow(2));
    let fs: Vec<Box<dyn Fn(i64) -> i64>> = vec![Box::new(|n| n.abs()), Box::new(|n| n.signum())];
    println!("{} {:?}", sq(&7), fs.iter().map(|f| f(-3)).collect::<Vec<_>>());
}
"#),
        "49 [3, -1]\n"
    );
}

/// A struct or variant literal with a type expected (`let q: Q<i32> = Q {
/// .. }`) takes its type arguments from it first, so a closure in a field
/// that holds an `Option<fn() -> T>` becomes an `fn() -> i32`, nested
/// literals included (rustc's output).
#[test]
fn struct_literals_pass_their_expected_type_to_fields() {
    assert_eq!(
        run(r#"struct Q<T> { f: Option<fn() -> T> }
enum E<T> { V { f: Option<fn() -> T> }, W }
struct Wrap<T>(Q<T>);
struct N<T> { q: Q<T>, n: u8 }
fn main() {
    let q: Q<i32> = Q { f: Some(|| 1) };
    println!("{}", (q.f.unwrap())());
    let e: E<i32> = E::V { f: Some(|| 2) };
    if let E::V { f: Some(f) } = e { println!("{}", f()); }
    let w: Wrap<i32> = Wrap(Q { f: Some(|| 3) });
    println!("{}", (w.0.f.unwrap())());
    let n: N<u64> = N { q: Q { f: Some(|| 4) }, n: 5 };
    println!("{} {}", (n.q.f.unwrap())(), n.n);
    let o: Option<Q<i32>> = Some(Q { f: Some(|| 6) });
    println!("{}", (o.unwrap().f.unwrap())());
    let _ = E::<i32>::W;
}
"#),
        "1\n2\n3\n4 5\n6\n"
    );
    assert_eq!(
        errors(
            "struct Q<T> { f: Option<fn() -> T> }\nfn main() { let q: Q<i32> = Q { f: Some(|| \"x\") }; let _ = q; }\n"
        ),
        vec!["mismatched types: expected `i32`, found `&str`".to_string()]
    );
}

/// The type an assignment's place has is expected of its value, as a
/// `let`'s: `a = Some(Box::new(|x| ..))` with `a: Option<Box<dyn FnMut(i32)>>`.
#[test]
fn assignment_expects_the_places_type() {
    assert_eq!(
        run(r#"fn main() {
    let mut a: Option<Box<dyn FnMut(i32)>> = None;
    a = Some(Box::new(|x| println!("a {}", x)));
    if let Some(f) = a.as_mut() { f(1); }
    let mut v: Vec<Box<dyn Fn() -> i32>> = Vec::new();
    v.push(Box::new(|| 1));
    let mut b: Box<dyn Fn() -> i32> = Box::new(|| 2);
    b = Box::new(|| 3);
    println!("{} {}", v[0](), b());
    let mut r: Result<Box<dyn Fn() -> i32>, ()> = Err(());
    r = Ok(Box::new(|| 5));
    if let Ok(f) = r { println!("{}", f()); }
}
"#),
        "a 1\n1 3\n5\n"
    );
    assert_eq!(
        run(
            r#"fn mk(n: i32) -> Option<Box<dyn Fn(i32) -> i32>> { if n > 0 { return Some(Box::new(move |x| x + n)); } Some(Box::new(|x| x)) }
struct W { cb: Option<Box<dyn FnMut(i32)>> }
impl W { fn set(&mut self) { self.cb = Some(Box::new(|x| println!("cb {}", x))); } }
fn main() {
    println!("{} {}", mk(2).unwrap()(1), mk(0).unwrap()(1));
    let mut w = W { cb: None }; w.set(); if let Some(c) = &mut w.cb { c(9); }
    let mut v: Vec<Option<Box<dyn Fn() -> i32>>> = vec![None];
    v[0] = Some(Box::new(|| 4));
    println!("{}", v[0].as_ref().unwrap()());
}
"#
        ),
        "3 1\ncb 9\n4\n"
    );
}

/// `fn` pointers, and `Box<dyn Fn>`s, as a `dyn Fn`, `dyn FnMut` or `dyn
/// FnOnce`.
#[test]
fn fn_pointers_and_boxed_fns_as_dyn() {
    assert_eq!(
        run(r#"struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
fn add(a: i32, b: i32) -> i32 { a + b }
fn run(f: Box<dyn FnOnce(i32) -> i32>) -> i32 { f(5) }
fn main() {
    let p: fn(i32, i32) -> i32 = add;
    let g: &dyn Fn(i32, i32) -> i32 = &p;
    println!("{}", g(1, 2));
    let mut v: Vec<Box<dyn Fn(i32, i32) -> i32>> = vec![Box::new(p), Box::new(|a, b| a * b)];
    v.push(Box::new(add as fn(i32, i32) -> i32));
    for f in &v { println!("{}", f(3, 4)); }
    let d = D("inner");
    let inner: Box<dyn Fn(i32) -> i32> = Box::new(move |x| { let _ = &d; x + 1 });
    println!("{}", run(Box::new(inner)));
    println!("after run");
    let d2 = D("unused");
    let inner2: Box<dyn Fn(i32) -> i32> = Box::new(move |x| { let _ = &d2; x });
    let o: Box<dyn FnOnce(i32) -> i32> = Box::new(inner2);
    drop(o);
    println!("after drop");
    let mut n = 0;
    { let mut m: Box<dyn FnMut() -> i32> = Box::new(move || { n += 1; n }); let r: &mut dyn FnMut() -> i32 = &mut m; r(); r(); }
    println!("n {}", n);
    let s = String::from("hi");
    let fo: Box<dyn FnOnce() -> String> = Box::new(move || s);
    let fo2: Box<dyn FnOnce() -> String> = Box::new(fo);
    println!("{}", fo2());
}
"#),
        "3\n7\n12\n7\ndrop inner\n6\nafter run\ndrop unused\nafter drop\nn 0\nhi\n"
    );
    assert_eq!(
        run(r#"fn f() { println!("f"); }
fn main() { let g: &dyn Fn() = &f; g(); let p: fn() = f; let h: &dyn Fn() = &p; h(); let bp: Box<dyn FnMut()> = Box::new(p); let mut bp = bp; bp(); }
"#),
        "f\nf\nf\n"
    );
}

/// A `Box<dyn Fn*>`, `&dyn Fn` or `&mut dyn FnMut` is a `dyn Fn*` only as
/// the standard library's impls say: a `Box<dyn FnOnce()>` isn't `Fn`
/// (E0277, as rustc says), so it can't be called twice through one.
#[test]
fn boxed_fn_traits_keep_their_kind() {
    let refused = |src: &str| -> Vec<(String, String)> {
        oxeon_compiler::compile(src)
            .err()
            .expect("an error")
            .into_iter()
            .map(|d| (d.code.unwrap_or_default().to_string(), d.message))
            .collect()
    };
    let e = |m: &str| vec![("E0277".to_string(), m.to_string())];
    assert_eq!(
        refused(
            r#"struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
fn main() {
    let d = D("a");
    let b: Box<dyn FnOnce()> = Box::new(move || { let x = d; println!("took {}", x.0); });
    let f: &dyn Fn() = &b; f(); f(); println!("end");
}
"#
        ),
        e("expected an `Fn()` closure, found `dyn FnOnce()`")
    );
    assert_eq!(
        refused(
            r#"fn main() { let b: Box<dyn FnMut()> = Box::new(|| ()); let f: &dyn Fn() = &b; f(); }"#
        ),
        e("expected an `Fn()` closure, found `dyn FnMut()`")
    );
    assert_eq!(
        refused(
            r#"fn main() { let b: Box<dyn FnOnce()> = Box::new(|| ()); let mut f: Box<dyn FnMut()> = Box::new(b); f(); }"#
        ),
        e("expected an `FnMut()` closure, found `dyn FnOnce()`")
    );
    assert_eq!(
        refused(r#"fn main() { let c: &dyn FnMut() = &|| (); let g: &dyn FnOnce() = &c; }"#),
        e("expected an `FnOnce()` closure, found `&dyn FnMut()`")
    );
    assert_eq!(
        refused(
            r#"fn main() { let mut h = || (); let d: &mut dyn Fn() = &mut h; let k: &dyn Fn() = &d; }"#
        ),
        e("expected an `Fn()` closure, found `&mut dyn Fn()`")
    );
    // What the impls allow: `Box<dyn FnMut>` as `dyn FnOnce`, `&mut dyn
    // FnMut` as `dyn FnMut`, `&dyn Fn` as all three.
    assert_eq!(
        run(r#"fn main() {
    let mut n = 0;
    let b: Box<dyn FnMut()> = Box::new(move || { n += 1; println!("m {}", n); });
    let o: Box<dyn FnOnce()> = Box::new(b); o();
    let mut c = || println!("c");
    { let r: &mut dyn FnMut() = &mut c; let m: &mut dyn FnMut() = &mut &mut *r; m(); m(); }
    let f = || println!("f");
    let r: &dyn Fn() = &f;
    let a: &dyn Fn() = &r; a();
    let m: &mut dyn FnMut() = &mut &*r; m();
    let fb: Box<dyn Fn()> = Box::new(|| println!("b"));
    let _g: &dyn FnMut() = &fb;
}
"#),
        "m 1\nc\nc\nf\nf\n"
    );
}
