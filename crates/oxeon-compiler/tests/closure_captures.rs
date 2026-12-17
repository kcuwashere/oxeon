//! Closures capture the places they use (`p.a`), not whole variables, as
//! Rust's do since edition 2021 (RFC 2229). Each program is also Rust, and
//! the output and error codes here are rustc's.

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
        .filter(|m| m.contains("compiled"))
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

/// The codes and messages of the errors compiling `src` gives.
fn errors(src: &str) -> Vec<(String, String)> {
    match oxeon_compiler::compile(src) {
        Ok(_) => Vec::new(),
        Err(e) => e
            .into_iter()
            .map(|d| (d.code.unwrap_or_default().to_string(), d.message))
            .collect(),
    }
}

/// A field moved by the closure: the variable's others stay usable.
#[test]
fn a_moved_field_leaves_the_others() {
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
fn main() {
    let p = P {
        a: N("a"),
        b: N("b"),
        n: 1,
    };
    let f = || drop(p.a);
    f();
    println!("{:?} {}", p.b, p.n);
}
"##),
        "\
drop a\n\
N(\"b\") 1\n\
drop b\n\
"
    );
}

#[test]
fn a_move_closure_takes_only_the_fields_it_uses() {
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
fn main() {
    let p = P {
        a: N("a"),
        b: N("b"),
        n: 1,
    };
    {
        let f = move || {
            let _x = &p.a;
            println!("in");
        };
        f();
        println!("f done");
    }
    println!("{:?}", p.b);
}
"##),
        "\
in\n\
f done\n\
drop a\n\
N(\"b\")\n\
drop b\n\
"
    );
}

/// `let _ = p;` uses nothing of `p`, in a `move` closure too.
#[test]
fn a_wildcard_captures_nothing() {
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
fn main() {
    let p = P {
        a: N("a"),
        b: N("b"),
        n: 1,
    };
    let f = move || {
        let _ = p;
        println!("in");
    };
    f();
    println!("{}", p.n);
}
"##),
        "\
in\n\
1\n\
drop a\n\
drop b\n\
"
    );
}

#[test]
fn a_changed_field_leaves_the_others() {
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
fn main() {
    let mut p = P {
        a: N("a"),
        b: N("b"),
        n: 1,
    };
    let mut f = || p.n += 1;
    println!("{:?}", p.a);
    f();
    println!("{}", p.n);
}
"##),
        "\
N(\"a\")\n\
2\n\
drop a\n\
drop b\n\
"
    );
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
fn main() {
    let mut p = P {
        a: N("a"),
        b: N("b"),
        n: 1,
    };
    let r = &mut p.n;
    let f = || println!("{:?}", p.a);
    *r += 1;
    f();
    println!("{}", p.n);
}
"##),
        "\
N(\"a\")\n\
2\n\
drop a\n\
drop b\n\
"
    );
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
fn main() {
    let mut t = (N("a"), N("b"));
    let f = || println!("{:?}", t.0);
    t.1 = N("c");
    f();
    println!("end");
}
"##),
        "\
drop b\n\
N(\"a\")\n\
end\n\
drop a\n\
drop c\n\
"
    );
}

/// A `move` closure takes the reference (or the box), not what it points at.
#[test]
fn data_behind_a_reference_is_captured_by_it() {
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
struct R<'a> {
    s: &'a P,
}
fn main() {
    let p = P {
        a: N("a"),
        b: N("b"),
        n: 1,
    };
    let r = R { s: &p };
    let f = move || println!("{}", r.s.n);
    f();
    println!("{:?}", r.s.b);
}
"##),
        "\
1\n\
N(\"b\")\n\
drop a\n\
drop b\n\
"
    );
    assert_eq!(
        run(r##"
#[derive(Debug)]
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[derive(Debug)]
struct P {
    a: N,
    b: N,
    n: i32,
}
fn main() {
    let p = Box::new(P {
        a: N("a"),
        b: N("b"),
        n: 1,
    });
    let f = move || println!("{:?}", p.a);
    f();
    println!("end");
}
"##),
        "\
N(\"a\")\n\
end\n\
drop a\n\
drop b\n\
"
    );
}

/// The variable itself drops where its scope ends.
#[test]
fn a_copied_field_of_a_drop_type_is_captured_alone() {
    assert_eq!(
        run(r##"
struct D(i32, String);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {} {}", self.0, self.1);
    }
}
fn main() {
    let mut f = {
        let mut x = D(1, "x".to_string());
        let g = move || {
            x.0 += 1;
            println!("in {}", x.0);
        };
        println!("scope end");
        g
    };
    f();
    f();
    println!("end");
}
"##),
        "\
scope end\n\
drop 1 x\n\
in 2\n\
in 3\n\
end\n\
"
    );
}

/// `self.a` in a closure while `self.b` is iterated or changed.
#[test]
fn methods_use_one_field_beside_another() {
    assert_eq!(
        run(r##"
use std::collections::HashMap;
struct Item {
    id: u32,
    n: i32,
}
struct S {
    items: Vec<i32>,
    scale: i32,
    all: Vec<Item>,
    skip: u32,
    cache: HashMap<String, i32>,
    seed: i32,
    count: u32,
    log: Vec<String>,
}
impl S {
    fn scaled(&self) -> Vec<i32> {
        self.items.iter().map(|i| i * self.scale).collect()
    }
    fn prune(&mut self) {
        self.all.retain(|x| x.id != self.skip);
    }
    fn get(&mut self, k: &str) -> i32 {
        *self.cache.entry(k.to_string()).or_insert_with(|| self.seed)
    }
    fn counted(&mut self) -> i32 {
        let mut bump = || self.count += 1;
        bump();
        let n = self.items.len();
        bump();
        n as i32 + self.seed
    }
    fn each(&mut self) {
        self.items
            .iter()
            .for_each(|i| self.log.push(format!("item {i}")));
        self.all.iter_mut().for_each(|x| {
            x.n += self.scale;
            self.count += 1;
        });
        for i in &self.items {
            let mut add = |s: &str| self.log.push(s.to_string());
            add("x");
            if *i > 2 {
                add("big");
            }
        }
    }
    fn sorted(&mut self) {
        let seed = &self.seed;
        self.items.sort_by_key(|i| (i - self.scale).abs() + *seed);
    }
}
fn main() {
    let mut s = S {
        items: vec![1, 5, 3],
        scale: 3,
        all: vec![Item { id: 1, n: 1 }, Item { id: 2, n: 2 }],
        skip: 1,
        cache: HashMap::new(),
        seed: 9,
        count: 0,
        log: vec![],
    };
    println!("{:?}", s.scaled());
    println!("{}", s.get("a"));
    s.seed = 4;
    println!("{} {}", s.get("a"), s.get("b"));
    println!("{}", s.counted());
    s.each();
    s.prune();
    s.sorted();
    println!(
        "{:?} {} {:?} {} {}",
        s.items,
        s.count,
        s.log,
        s.all.len(),
        s.all[0].n
    );
}
"##),
        "\
[3, 15, 9]\n\
9\n\
9 4\n\
7\n\
[3, 1, 5] 4 [\"item 1\", \"item 5\", \"item 3\", \"x\", \"x\", \"big\", \"x\", \"big\"] 1 5\n\
"
    );
    assert_eq!(
        run(r##"
struct R {
    h: Vec<(String, String)>,
}
impl R {
    fn header(&self, name: &str) -> Option<&str> {
        self.h
            .iter()
            .find(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}
fn main() {
    let r = R {
        h: vec![("a".into(), "b".into())],
    };
    println!("{:?}", r.header("a"));
}
"##),
        "\
Some(\"b\")\n\
"
    );
}

/// Captures drop by variable in the order they're first used, then in the
/// order the fields are declared; paths that overlap are captured once, as
/// the one the others are in.
#[test]
fn nested_closures_and_drop_order() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: N,
    c: (N, N),
    n: i32,
}
fn p() -> P {
    P {
        a: N("a"),
        b: N("b"),
        c: (N("c0"), N("c1")),
        n: 7,
    }
}
fn main() {
    {
        let p = p();
        let f = move || {
            let g = move || drop(p.c.1);
            g();
            println!("in {}", p.a.0);
        };
        println!("made {}", p.b.0);
        f();
        println!("called");
    }
    println!("--");
    {
        let mut p = p();
        let mut f = || {
            let mut g = || p.n += 1;
            g();
            g();
        };
        f();
        println!("{}", p.b.0);
        f();
        println!("{}", p.n);
    }
    println!("--");
    {
        let p = p();
        let f = || {
            let g = || println!("{} {}", p.c.0.0, p.n);
            g();
            drop(p.b);
        };
        f();
        println!("{}", p.a.0);
    }
    println!("--");
    {
        let p = p();
        let f = move || {
            let _z = &p.n;
            let _c = &p.c.1;
            let _b = &p.b;
            let _a = &p.a;
        };
        println!("{}", p.n);
        f();
        drop(f);
        println!("dropped");
    }
    println!("--");
    {
        let p = p();
        let f = move || {
            let _a = &p.c.0;
            let _b = &p.c;
        };
        f();
        println!("f {}", p.a.0);
    }
    println!("--");
    {
        let p = p();
        let f = move || {
            let _b = &p.c;
            let _a = &p.c.0;
            let _d = &p;
        };
        f();
        println!("f");
    }
    println!("end");
}
"##),
        "\
made b\n\
drop c1\n\
in a\n\
called\n\
drop a\n\
drop b\n\
drop c0\n\
--\n\
b\n\
11\n\
drop a\n\
drop b\n\
drop c0\n\
drop c1\n\
--\n\
c0 7\n\
drop b\n\
a\n\
drop a\n\
drop c0\n\
drop c1\n\
--\n\
7\n\
drop a\n\
drop b\n\
drop c1\n\
dropped\n\
drop c0\n\
--\n\
f a\n\
drop c0\n\
drop c1\n\
drop a\n\
drop b\n\
--\n\
f\n\
drop a\n\
drop b\n\
drop c0\n\
drop c1\n\
end\n\
"
    );
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: N,
    c: N,
}
fn main() {
    let x = N("x");
    let y = N("y");
    let p = P {
        a: N("a"),
        b: N("b"),
        c: N("c"),
    };
    let t = (N("t0"), N("t1"));
    {
        let f = move || {
            let _t = &t.1;
            let _ = &p.c;
            let _ = &y;
            let _ = &p.a;
            let _ = &t.0;
            let _ = &x;
        };
        f();
    }
    println!("--");
    // mention order vs use order
    let mut u = N("u");
    let v = N("v");
    {
        let mut f = move || {
            u = v;
        };
        println!("mk");
        drop(f)
    }
    println!("--");
    let mut u = N("u");
    let v = N("v");
    let w = N("w");
    {
        let f = move || {
            let _ = u;
            let _b = &v;
            let _a = &w;
            let _c = &u;
        };
        drop(f)
    }
    println!("-- nested");
    let u = N("u");
    let v = N("v");
    let w = N("w");
    {
        let f = move || {
            let g = || {
                let _a = &w;
                let _b = &v;
            };
            let _c = &u;
            g()
        };
        drop(f)
    }
    println!("-- match arms after");
    let u = (N("u"), 1);
    let v = N("v");
    {
        let f = move || match u {
            (ref _a, 1) => {
                let _ = &v;
            }
            _ => {}
        };
        drop(f)
    }
    println!("end");
}
"##),
        "\
drop t0\n\
drop t1\n\
drop a\n\
drop c\n\
drop y\n\
drop x\n\
--\n\
mk\n\
drop u\n\
drop v\n\
--\n\
drop v\n\
drop w\n\
drop u\n\
-- nested\n\
drop w\n\
drop v\n\
drop u\n\
-- match arms after\n\
drop u\n\
drop v\n\
end\n\
drop b\n\
"
    );
}

#[test]
fn patterns_capture_what_they_read_or_bind() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
enum E {
    A(N, i32),
    B { x: N, y: N },
    C,
}
struct S {
    e: E,
    t: (i32, N),
    o: Option<N>,
    k: i32,
}
fn s(e: E) -> S {
    S {
        e,
        t: (3, N("t")),
        o: Some(N("o")),
        k: 2,
    }
}
fn main() {
    {
        let s = s(E::A(N("a"), 4));
        let f = || match &s.e {
            E::A(n, i) => println!("{} {i}", n.0),
            E::B { x, .. } => println!("{}", x.0),
            E::C => {}
        };
        f();
        drop(s.o);
        f();
    }
    println!("--");
    {
        let s = s(E::B {
            x: N("x"),
            y: N("y"),
        });
        let f = move || match s.e {
            E::B { ref x, .. } => println!("{}", x.0),
            _ => {}
        };
        println!("{}", s.k);
        f();
        drop(s.t);
    }
    println!("--");
    {
        let s = s(E::C);
        let f = move || {
            let S { t: (i, _), .. } = s;
            println!("{i}");
        };
        f();
        println!("{}", s.t.1.0);
    }
    println!("--");
    {
        let s = s(E::C);
        let f = || {
            let (a, b) = &s.t;
            println!("{a} {}", b.0);
            let (k, _) = (s.k, 0);
            println!("{k}");
        };
        f();
        println!("{}", s.o.is_some());
    }
    println!("--");
    {
        let mut s = s(E::C);
        let mut f = || {
            if let Some(n) = &mut s.o {
                n.0 = "o2";
            }
            let (ref mut i, _) = s.t;
            *i += 1;
        };
        println!("{}", s.k);
        f();
        println!("{}", s.t.0);
    }
    println!("--");
    {
        let s = s(E::C);
        let f = move || match s.o {
            None => println!("none"),
            Some(x) => println!("{}", x.0),
        };
        f();
        println!("{}", s.k);
    }
    println!("--");
    {
        let s = s(E::C);
        let f = move || {
            match s.k {
                1 => println!("one"),
                n if n > 1 => println!("many {n}"),
                _ => {}
            }
            matches!(s.t, (3, _))
        };
        println!("{}", f());
        println!("{}", s.t.1.0);
    }
    println!("--");
    {
        let s = s(E::C);
        let f = move || {
            let _ = s;
            let _ = s.o;
            let _ = &s.t.0;
            match s.e {
                _ => println!("w"),
            }
        };
        f();
        println!("{}", s.k);
    }
    println!("end");
}
"##),
        "\
a 4\n\
drop o\n\
a 4\n\
drop a\n\
drop t\n\
--\n\
2\n\
x\n\
drop t\n\
drop x\n\
drop y\n\
drop o\n\
--\n\
3\n\
t\n\
drop t\n\
drop o\n\
--\n\
3 t\n\
2\n\
true\n\
drop t\n\
drop o\n\
--\n\
2\n\
4\n\
drop t\n\
drop o2\n\
--\n\
o\n\
drop o\n\
2\n\
drop t\n\
--\n\
many 2\n\
true\n\
t\n\
drop t\n\
drop o\n\
--\n\
w\n\
2\n\
drop t\n\
drop o\n\
end\n\
"
    );
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
enum One {
    A(N, N),
}
enum Two {
    A(N, N),
    B,
}
struct S {
    a: N,
    b: N,
    k: i32,
}
fn main() {
    let mut o = One::A(N("1"), N("2"));
    {
        let f = move || {
            let One::A(ref x, _) = o;
            println!("one {}", x.0);
        };
        f();
        println!("one f done");
    }
    println!("after one");
    let two = Two::A(N("3"), N("4"));
    {
        let f = move || {
            if let Two::A(ref x, _) = two {
                println!("two {}", x.0);
            }
        };
        f();
        println!("two f done");
    }
    println!("after two");
    let s = S {
        a: N("sa"),
        b: N("sb"),
        k: 1,
    };
    {
        let f = move || match s {
            S { k: 1, ref a, .. } => println!("{}", a.0),
            _ => {}
        };
        f();
        println!("s f done");
    }
    println!("after s");
    let arr = [N("r0"), N("r1")];
    {
        let f = move || {
            let [ref a, _] = arr;
            println!("{}", a.0);
        };
        f();
        println!("arr done");
    }
    println!("after arr");
    let arr = [N("r0"), N("r1")];
    {
        let f = move || {
            let [..] = arr;
            println!("x");
        };
        f();
        println!("arr done");
    }
    println!("after arr2");
    let t = (N("t0"), (N("t1"), N("t2")));
    {
        let f = move || {
            let (_, (_, x)) = t;
            println!("{}", x.0);
        };
        f();
        println!("t done");
    }
    println!("after t");
    let t = (N("m0"), N("m1"));
    {
        let f = move || match t {
            _ => println!("wild"),
        };
        f();
        println!("t done");
    }
    println!("after m");
}
"##),
        "\
one 1\n\
one f done\n\
drop 1\n\
after one\n\
two 3\n\
two f done\n\
drop 3\n\
drop 4\n\
after two\n\
sa\n\
s f done\n\
drop sa\n\
after s\n\
r0\n\
arr done\n\
drop r0\n\
drop r1\n\
after arr\n\
x\n\
arr done\n\
after arr2\n\
t2\n\
drop t2\n\
t done\n\
after t\n\
wild\n\
t done\n\
after m\n\
drop m0\n\
drop m1\n\
drop t0\n\
drop t1\n\
drop r0\n\
drop r1\n\
drop sb\n\
drop 2\n\
"
    );
}

/// Closures returned with one field (or borrowing through a parameter's
/// reference), in generic methods, and `Copy` or `Clone` by what they hold.
#[test]
fn returned_generic_and_copied_closures() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: String,
    n: i32,
}
fn holds() -> impl Fn() -> i32 {
    let p = P {
        a: N("a"),
        b: "text".to_string(),
        n: 3,
    };
    println!("{}", p.a.0);
    move || p.b.len() as i32 + p.n
}
fn by_ref<'a>(p: &'a P) -> impl Fn() -> usize + 'a {
    || p.b.len()
}
fn by_mut<'a>(p: &'a mut P) -> impl FnMut() -> i32 + 'a {
    || {
        p.n += 1;
        p.n
    }
}
fn push<'a>(v: &'a mut Vec<i32>) -> impl FnMut(i32) + 'a {
    |x| v.push(x)
}
struct W<T> {
    v: Vec<T>,
    tag: String,
    n: usize,
}
impl<T: Clone + std::fmt::Debug> W<T> {
    fn all<F: Fn(&T) -> bool>(&mut self, f: F) -> usize {
        let k = self.v.iter().filter(|x| f(x) && self.tag.len() > 1).count();
        self.n += k;
        k
    }
    fn taken(self) -> impl FnOnce() -> Vec<T> {
        let W { v, .. } = self;
        move || v
    }
    fn field(self) -> impl FnOnce() -> Vec<T> {
        move || self.v
    }
    fn gen2<U: Copy>(&mut self, u: U, mut f: impl FnMut(&mut T, U)) {
        let mut g = || {
            for x in self.v.iter_mut() {
                f(x, u);
            }
        };
        g();
        self.n += 1;
        g();
    }
}
fn copy<T: Copy>(_: T) {}
fn cl<T: Clone>(t: &T) -> T {
    t.clone()
}
fn main() {
    let f = holds();
    println!("{}", f());
    println!("{}", f());
    let mut p = P {
        a: N("z"),
        b: "abc".into(),
        n: 1,
    };
    println!("{}", by_ref(&p)());
    {
        let mut g = by_mut(&mut p);
        g();
        println!("{}", g());
    }
    let mut v = vec![];
    {
        let mut g = push(&mut v);
        g(1);
        g(2);
    }
    println!("{v:?}");
    let mut w = W {
        v: vec![1, 2, 3],
        tag: "xy".into(),
        n: 0,
    };
    println!("{:?}", w.all(|x| *x > 1));
    w.gen2(10, |x, u| *x += u);
    println!("{} {:?}", w.n, w.v);
    println!("{:?}", w.field()());
    println!(
        "{:?}",
        W {
            v: vec!["q"],
            tag: String::new(),
            n: 0
        }
        .taken()()
    );
    let q = (5, N("q"));
    let c = move || q.0 + 1;
    copy(c);
    copy(c);
    println!("{} {}", c(), q.1.0);
    let st = (String::from("s"), N("r"));
    let d = move || st.0.len();
    let e = cl(&d);
    println!("{} {}", d(), e());
    println!("{}", st.1.0);
}
"##),
        "\
a\n\
drop a\n\
7\n\
7\n\
3\n\
3\n\
[1, 2]\n\
2\n\
3 [21, 22, 23]\n\
[21, 22, 23]\n\
[\"q\"]\n\
6 q\n\
1 1\n\
r\n\
drop r\n\
drop q\n\
drop z\n\
"
    );
}

/// Types with `impl Drop`, boxes, arrays and `Vec`s end a captured path.
#[test]
fn through_drops_boxes_and_elements() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct D {
    n: i32,
    s: String,
    p: (i32, i32),
}
impl Drop for D {
    fn drop(&mut self) {
        println!("drop D {} {}", self.n, self.s);
    }
}
struct H {
    d: D,
    b: Box<(N, i32)>,
    v: Vec<N>,
    arr: [i32; 3],
}
fn h() -> H {
    H {
        d: D {
            n: 1,
            s: "s".into(),
            p: (4, 5),
        },
        b: Box::new((N("b"), 2)),
        v: vec![N("v0"), N("v1")],
        arr: [1, 2, 3],
    }
}
fn main() {
    {
        let h = h();
        let f = move || h.d.n + h.d.p.1;
        println!("{}", f());
        println!("{}", h.d.s);
    }
    println!("--");
    {
        let h = h();
        let f = move || h.d.s.len();
        println!("{}", f());
        println!("{}", h.arr[0]);
    }
    println!("--");
    {
        let h = h();
        let f = move || h.b.0.0;
        println!("{}", f());
        println!("{}", h.v.len());
    }
    println!("--");
    {
        let mut h = h();
        let mut f = || {
            h.b.1 += 1;
            h.arr[1] = 9;
        };
        println!("{}", h.v[0].0);
        f();
        println!("{} {:?}", h.b.1, h.arr);
    }
    println!("--");
    {
        let mut h = h();
        let mut f = || h.v[1] = N("new");
        println!("{}", h.arr[0]);
        f();
        println!("{}", h.v[1].0);
    }
    println!("--");
    {
        let mut h = h();
        let mut f = move || {
            h.arr[0] += 1;
            h.arr[0]
        };
        println!("{} {}", f(), f());
        println!("{} {}", h.arr[0], h.v.len());
    }
    println!("--");
    {
        let mut h = h();
        let r = &mut h;
        let mut f = || r.arr[2] += 1;
        f();
        println!("{}", r.v.len());
        f();
        let mut g = || drop(std::mem::take(&mut r.v));
        g();
        println!("{}", r.arr[2]);
    }
    println!("end");
}
"##),
        "\
6\n\
s\n\
drop D 1 s\n\
drop b\n\
drop v0\n\
drop v1\n\
--\n\
1\n\
1\n\
drop D 1 s\n\
drop b\n\
drop v0\n\
drop v1\n\
--\n\
b\n\
2\n\
drop b\n\
drop D 1 s\n\
drop v0\n\
drop v1\n\
--\n\
v0\n\
3 [1, 9, 3]\n\
drop D 1 s\n\
drop b\n\
drop v0\n\
drop v1\n\
--\n\
1\n\
drop v1\n\
new\n\
drop D 1 s\n\
drop b\n\
drop v0\n\
drop new\n\
--\n\
2 3\n\
1 2\n\
drop D 1 s\n\
drop b\n\
drop v0\n\
drop v1\n\
--\n\
2\n\
drop v0\n\
drop v1\n\
5\n\
drop D 1 s\n\
drop b\n\
end\n\
"
    );
}

/// Each field once: the moved ones where the closure (or what it gave them
/// to) ends, the rest at the variable's scope end.
#[test]
fn what_a_closure_leaves_drops_once() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct In {
    a: N,
    b: N,
    n: i32,
}
struct Out {
    i: In,
    c: N,
    t: (N, N),
}
fn mk(s: &'static str) -> Out {
    println!("mk {s}");
    Out {
        i: In {
            a: N("a"),
            b: N("b"),
            n: 3,
        },
        c: N("c"),
        t: (N("t0"), N("t1")),
    }
}
fn main() {
    {
        let o = mk("1");
        let f = move || drop(o.i.a);
        f();
        println!("called {}", o.i.n);
        let _ = &o.i.b;
    }
    {
        let o = mk("2");
        let f = move || drop(o.i.a);
        drop(f);
        println!("not called");
    }
    {
        let o = mk("3");
        let f = || {
            let x = o.t.1;
            let _y = &o.i.b;
            println!("{}", x.0);
        };
        f();
        println!("{}", o.t.0.0);
    }
    {
        let o = mk("4");
        let f = move || {
            let _x = &o.t.1;
            let _y = &o.i.b;
            let _z = &o.i.a;
        };
        f();
        f();
        println!("drop f");
        drop(f);
        println!("f gone");
    }
    {
        let o = mk("5");
        if o.i.n > 2 {
            let g = move || drop(o.c);
            g();
        }
        println!("cond");
    }
    {
        for k in 0..2 {
            let o = mk("6");
            if k == 0 {
                let g = move || o.t;
                let t = g();
                println!("{}", t.0.0);
            }
            println!("loop {k}");
        }
    }
    {
        let o = mk("7");
        let g = move || {
            let h = move || drop(o.t.0);
            h();
            println!("{}", o.t.1.0);
        };
        g();
        println!("{}", o.c.0);
    }
    println!("end");
}
"##),
        "\
mk 1\n\
drop a\n\
called 3\n\
drop b\n\
drop c\n\
drop t0\n\
drop t1\n\
mk 2\n\
drop a\n\
not called\n\
drop b\n\
drop c\n\
drop t0\n\
drop t1\n\
mk 3\n\
t1\n\
drop t1\n\
t0\n\
drop a\n\
drop b\n\
drop c\n\
drop t0\n\
mk 4\n\
drop f\n\
drop a\n\
drop b\n\
drop t1\n\
f gone\n\
drop c\n\
drop t0\n\
mk 5\n\
drop c\n\
cond\n\
drop a\n\
drop b\n\
drop t0\n\
drop t1\n\
mk 6\n\
t0\n\
drop t0\n\
drop t1\n\
loop 0\n\
drop a\n\
drop b\n\
drop c\n\
mk 6\n\
loop 1\n\
drop a\n\
drop b\n\
drop c\n\
drop t0\n\
drop t1\n\
mk 7\n\
drop t0\n\
t1\n\
c\n\
drop a\n\
drop b\n\
drop c\n\
drop t1\n\
end\n\
"
    );
}

/// Without closures too: `*b` and `b.a` moved out of a box dropped twice,
/// and what was left beside a nested field (`o.i.b`) never.
#[test]
fn parts_of_boxes_and_nested_fields_drop_once() {
    assert_eq!(
        run(r##"
struct N(&'static str); impl Drop for N { fn drop(&mut self){ println!("drop {}", self.0);} }
struct In{a:N,b:N} struct Out{i:In,c:N}
fn main(){ { let t=(N("t0"),(N("t1"),N("t2"))); let x=t.1.1; println!("got {}",x.0); }
 println!("--"); { let o=Out{i:In{a:N("a"),b:N("b")},c:N("c")}; let x=o.i.b; println!("got {}",x.0); let _=&o.c; let _=&o.i.a; } println!("end"); }
"##),
        "\
got t2\n\
drop t2\n\
drop t0\n\
drop t1\n\
--\n\
got b\n\
drop b\n\
drop a\n\
drop c\n\
end\n\
"
    );
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: N,
}
fn main() {
    {
        let b = Box::new(P {
            a: N("a"),
            b: N("b"),
        });
        let x = b.a;
        println!("got {}", x.0);
        let _ = &b.b;
        println!("after");
    }
    println!("--");
    {
        let b = Box::new(P {
            a: N("a"),
            b: N("b"),
        });
        let f = || {
            let x = b.a;
            println!("got {}", x.0);
        };
        f();
        println!("after");
    }
    println!("--");
    {
        let mut t = (N("x"), (N("y"), N("z")));
        let y = t.1.0;
        println!("{}", y.0);
        t.1 = (N("y2"), N("z2"));
        println!("set");
        t.1.0 = N("y3");
        println!("set2");
    }
    println!("end");
}
"##),
        "\
got a\n\
after\n\
drop a\n\
drop b\n\
--\n\
got a\n\
drop a\n\
drop b\n\
after\n\
--\n\
y\n\
drop z\n\
set\n\
drop y2\n\
set2\n\
drop y\n\
drop x\n\
drop y3\n\
drop z2\n\
end\n\
"
    );
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
fn main() {
    {
        let b = Box::new(N("a"));
        let x = *b;
        println!("got {}", x.0);
    }
    println!("--");
    {
        let b = Box::new((N("a"), N("b")));
        let (x, _) = *b;
        println!("got {}", x.0);
    }
    println!("--");
    {
        let b = Box::new((N("a"), N("b")));
        let f = || {
            let x = *b;
            println!("got {}", x.0.0);
        };
        f();
    }
    println!("end");
}
"##),
        "\
got a\n\
drop a\n\
--\n\
got a\n\
drop a\n\
drop b\n\
--\n\
got a\n\
drop a\n\
drop b\n\
end\n\
"
    );
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: N,
}
struct Q {
    p: Box<P>,
    c: N,
}
fn p(a: &'static str, b: &'static str) -> P {
    P { a: N(a), b: N(b) }
}
fn cond(k: i32) -> Option<N> {
    let b = Box::new(p("ca", "cb"));
    if k > 0 {
        let x = b.a;
        if k > 1 {
            return Some(x);
        }
        println!("k1");
    }
    println!("rest");
    None
}
fn main() {
    {
        let mut v = p("a", "b");
        drop(v.a);
        v.a = N("a2");
        println!("reset");
    }
    {
        let mut v = p("a", "b");
        drop(v.a);
        v = p("c", "d");
        println!("whole {}", v.b.0);
    }
    {
        let mut b = Box::new(p("a", "b"));
        drop(b.a);
        b.a = N("a3");
        println!("x {}", b.b.0);
    }
    {
        let mut b = Box::new(N("a"));
        drop(*b);
        *b = N("new");
        println!("y {}", b.0);
    }
    {
        let mut b = Box::new(N("a"));
        drop(*b);
        b = Box::new(N("new"));
        println!("z {}", b.0);
    }
    {
        let q = Q {
            p: Box::new(p("a", "b")),
            c: N("c"),
        };
        let x = q.p.b;
        println!("w {}", x.0);
    }
    {
        let q = Q {
            p: Box::new(p("a", "b")),
            c: N("c"),
        };
        let f = || drop(q.p.b);
        f();
        println!("w2 {}", q.c.0);
    }
    println!("{}", cond(0).is_some());
    println!("{}", cond(1).is_some());
    println!("{}", cond(2).is_some());
    for i in 0..3 {
        let b = Box::new(p("la", "lb"));
        if i == 1 {
            continue;
        }
        let x = *b;
        if i == 2 {
            break;
        }
        println!("{}", x.a.0);
    }
    let b: Box<Option<N>> = Box::new(Some(N("o")));
    if let Some(x) = *b {
        println!("{}", x.0);
    }
    let b = Box::new(5);
    let x = *b;
    println!("{x} {b}");
    println!("end");
}
"##),
        "\
drop a\n\
reset\n\
drop a2\n\
drop b\n\
drop a\n\
drop b\n\
whole d\n\
drop c\n\
drop d\n\
drop a\n\
x b\n\
drop a3\n\
drop b\n\
drop a\n\
y new\n\
drop new\n\
drop a\n\
z new\n\
drop new\n\
w b\n\
drop b\n\
drop a\n\
drop c\n\
drop b\n\
drop a\n\
w2 c\n\
drop c\n\
rest\n\
drop ca\n\
drop cb\n\
false\n\
k1\n\
drop ca\n\
rest\n\
drop cb\n\
false\n\
drop cb\n\
true\n\
drop ca\n\
la\n\
drop la\n\
drop lb\n\
drop la\n\
drop lb\n\
drop la\n\
drop lb\n\
o\n\
drop o\n\
5 5\n\
end\n\
"
    );
}

/// What rustc still refuses: the same place used while it's borrowed, or
/// after it moved. The messages name the place.
#[test]
fn uses_of_a_captured_place_are_refused() {
    let p = r#"
#[derive(Debug)]
struct P { a: String, b: String, n: i32, v: Vec<i32> }
fn p() -> P { P { a: "a".into(), b: "b".into(), n: 1, v: vec![1] } }
"#;
    for (code, place, main) in [
        (
            "E0502",
            "`p.n`",
            r#"fn main() { let mut p = p(); let mut f = || p.n += 1; println!("{}", p.n); f(); }"#,
        ),
        (
            "E0503",
            "`p.n`",
            r#"fn main() { let mut p = p(); let mut f = || p.n += 1; p.n += 2; f(); }"#,
        ),
        (
            "E0499",
            "`p.n`",
            r#"fn main() { let mut p = p(); let mut f = || p.n += 1; let mut g = || p.n += 1; f(); g(); }"#,
        ),
        (
            "E0506",
            "`p.a`",
            r#"fn main() { let mut p = p(); let f = || println!("{}", p.a); p.a = String::new(); f(); }"#,
        ),
        (
            "E0506",
            "`p.n`",
            r#"fn main() { let mut p = p(); let f = || println!("{:?}", p); p.n = 3; f(); }"#,
        ),
        (
            "E0382",
            "`p.a`",
            r#"fn main() { let p = p(); let f = move || drop(p.a); f(); println!("{}", p.a); }"#,
        ),
        (
            "E0382",
            "`p.a`",
            r#"fn main() { let p = p(); let f = move || drop(p.a); f(); println!("{:?}", p); }"#,
        ),
        (
            "E0382",
            "`f`",
            r#"fn main() { let p = p(); let f = || drop(p.a); f(); f(); }"#,
        ),
        (
            "E0509",
            "`D`",
            r#"struct D(i32, String); impl Drop for D { fn drop(&mut self) {} } fn main() { let d = D(1, "x".into()); let f = || drop(d.1); f(); }"#,
        ),
        (
            "E0277",
            "`Rc<i32>`",
            r#"fn main() { let t = (std::rc::Rc::new(1), 2); std::thread::spawn(move || println!("{}", t.0)).join().unwrap(); }"#,
        ),
        (
            "E0507",
            "`p.a`",
            r#"fn run(mut f: impl FnMut()) { f() } fn main() { let p = p(); run(|| drop(p.a)); }"#,
        ),
        // Given by a variable, the closure is already `FnOnce`: rustc's E0525.
        (
            "E0525",
            "the `Fn` trait",
            r#"fn call<F: Fn() -> G, G: Fn() -> usize>(f: F) -> usize { f()() } fn main() { let p = p(); let outer = move || move || p.a.len(); println!("{}", call(outer)); }"#,
        ),
        (
            "E0505",
            "`p`",
            r#"fn main() { let p = p(); let r = &p; let f = move || { let P { a, .. } = r; println!("{a}"); }; drop(p); f(); }"#,
        ),
        (
            "E0308",
            "",
            r#"fn main() { let p = p(); let f: fn() -> i32 = || p.n; println!("{}", f()); }"#,
        ),
        (
            "E0502",
            "`b.a`",
            r#"fn main() { let mut b = Box::new(p()); let f = || println!("{}", b.a); b.a.push('x'); f(); }"#,
        ),
        (
            "E0502",
            "`v`",
            r#"fn main() { let mut v = vec![(1, 2)]; let f = || v[0].0; v[0].1 = 3; println!("{}", f()); }"#,
        ),
        (
            "E0503",
            "`self.n`",
            r#"impl P { fn go(&mut self) { let mut f = || self.n += 1; self.n += 1; f(); } } fn main() { p().go(); }"#,
        ),
        (
            "E0502",
            "`self.v`",
            r#"impl P { fn go(&mut self) { let f = || self.v.len(); self.v.push(1); f(); } } fn main() { p().go(); }"#,
        ),
        (
            "E0506",
            "`self.n`",
            r#"impl P { fn go<'a>(&'a mut self) -> impl FnMut() + 'a { let f = || self.n += 1; self.n = 3; f } } fn main() { p().go()(); }"#,
        ),
    ] {
        let errors = errors(&format!("{p}{main}"));
        assert!(
            errors.iter().any(|(c, m)| c == code && m.contains(place)),
            "{main}: {errors:?}"
        );
    }
}

/// Calling a `Box<dyn FnOnce()>` takes the box: its body drops what it
/// captured, moved out or only looked at, and nothing drops it again (what
/// it moved out was dropped twice, what it looked at only with the box).
#[test]
fn a_boxed_fn_once_call_takes_the_box() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct S {
    f: Option<Box<dyn FnOnce()>>,
    g: Box<dyn FnOnce(i32) -> String>,
    n: N,
}
fn mk(s: &'static str, takes: bool) -> Box<dyn FnOnce()> {
    let a = N(s);
    if takes {
        Box::new(move || {
            let _b = a;
            println!("takes {s}");
        })
    } else {
        Box::new(move || {
            let r = &a;
            println!("looks at {}", r.0);
        })
    }
}
fn parameter(f: Box<dyn FnOnce()>) {
    f();
    println!("parameter called");
}
fn sometimes(f: Box<dyn FnOnce()>, call: bool) {
    if call {
        f();
        println!("called");
    }
    println!("sometimes ends");
}
fn generic<F: FnOnce()>(f: F) {
    f();
    println!("generic called");
}
fn main() {
    for t in [true, false] {
        let g = N("g");
        let mut s = S {
            f: Some(mk("field", t)),
            g: Box::new(move |i| {
                let r = &g;
                format!("{}{i}", r.0)
            }),
            n: N("n"),
        };
        if let Some(f) = s.f.take() {
            f();
            println!("field called");
        }
        println!("{}", (s.g)(3));
        println!("{} is left", s.n.0);
        let mut v = vec![mk("v0", t), mk("v1", t), mk("v2", t)];
        v.pop().unwrap()();
        println!("popped");
        for f in v {
            f();
            println!("looped");
        }
        for f in vec![mk("w0", t), mk("w1", t)].into_iter().rev() {
            f();
            println!("looped");
        }
        parameter(mk("parameter", t));
        sometimes(mk("sometimes", t), t);
        sometimes(mk("not now", t), !t);
        generic(mk("generic", t));
        mk("temporary", t)();
        println!("temporary called");
        let nested: Box<Box<dyn FnOnce()>> = Box::new(mk("nested", t));
        nested();
        println!("nested called");
        let outer = mk("inner", t);
        let outer: Box<dyn FnOnce()> = Box::new(move || {
            outer();
            println!("inner called");
        });
        outer();
        let _uncalled = mk("uncalled", t);
        println!("turn ends");
    }
    let nothing: Box<dyn FnOnce() -> u8> = Box::new(|| 7);
    println!("{}", nothing());
    let function: Box<dyn FnOnce(f64) -> f64> = Box::new(f64::sqrt);
    println!("{}", function(16.0));
    let held = N("held");
    let f: Box<dyn FnOnce(N, (i32, String)) -> N> = Box::new(move |x, (i, s)| {
        let r = &held;
        println!("{} {i} {s} {}", x.0, r.0);
        x
    });
    let r = f(N("given"), (1, "s".to_string()));
    println!("got {}", r.0);
}
"##),
        r##"takes field
drop field
field called
drop g
g3
n is left
takes v2
drop v2
popped
takes v0
drop v0
looped
takes v1
drop v1
looped
takes w1
drop w1
looped
takes w0
drop w0
looped
takes parameter
drop parameter
parameter called
takes sometimes
drop sometimes
called
sometimes ends
sometimes ends
drop not now
takes generic
drop generic
generic called
takes temporary
drop temporary
temporary called
takes nested
drop nested
nested called
takes inner
drop inner
inner called
turn ends
drop uncalled
drop n
looks at field
drop field
field called
drop g
g3
n is left
looks at v2
drop v2
popped
looks at v0
drop v0
looped
looks at v1
drop v1
looped
looks at w1
drop w1
looped
looks at w0
drop w0
looped
looks at parameter
drop parameter
parameter called
sometimes ends
drop sometimes
looks at not now
drop not now
called
sometimes ends
looks at generic
drop generic
generic called
looks at temporary
drop temporary
temporary called
looks at nested
drop nested
nested called
looks at inner
drop inner
inner called
turn ends
drop uncalled
drop n
7
4
given 1 s held
drop held
got given
drop given
"##
    );
}

/// `Box<dyn Fn()>` and `Box<dyn FnMut()>` keep what they hold from call to
/// call.
#[test]
fn boxed_fn_and_fn_mut_are_called_again() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
fn main() {
    let a = N("a");
    let f: Box<dyn Fn()> = Box::new(move || {
        let r = &a;
        println!("{}", r.0);
    });
    f();
    f();
    let (b, mut n) = (N("b"), 0);
    let mut g: Box<dyn FnMut() -> i32> = Box::new(move || {
        let _r = &b;
        n += 1;
        n
    });
    println!("{} {}", g(), g());
    println!("end");
}
"##),
        r##"a
a
1 2
end
drop b
drop a
"##
    );
}

/// A panic in the closure's body, in an argument (the box is whole then) and
/// after the call: each capture is dropped once, and so is what's left of a
/// box moved out of in part (its cleanup read the box from the wrong place).
#[test]
fn a_panic_in_a_boxed_fn_once_drops_once() {
    assert_eq!(
        run(r##"
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
fn boom(n: i32) -> i32 {
    if n > 0 {
        resume_unwind(Box::new(n));
    }
    n
}
fn main() {
    for t in 0..5 {
        let r = catch_unwind(AssertUnwindSafe(move || {
            let (a, b, _c) = (N("a"), N("b"), N("c"));
            let f: Box<dyn FnOnce(i32) -> i32> = if t % 2 == 0 {
                Box::new(move |n| {
                    drop(a);
                    let _r = &b;
                    boom(n)
                })
            } else {
                Box::new(move |n| {
                    let _r = (&a, &b);
                    boom(n)
                })
            };
            match t {
                0 | 1 => f(1),
                2 => f(boom(1)),
                _ => {
                    let f: Box<Box<dyn FnOnce(i32) -> i32>> = Box::new(f);
                    f(0) + boom(1)
                }
            }
        }));
        println!("{t} {}", r.is_err());
    }
    let r = catch_unwind(AssertUnwindSafe(|| {
        let _z = N("z");
        let b = Box::new((N("b0"), N("b1")));
        let _x = b.0;
        boom(1)
    }));
    println!("{}", r.is_err());
}
"##)
        // (The panic's message, which rustc doesn't print.)
        .replace("panicked: a caught panic, resumed", ""),
        r##"drop a
drop b
drop c
0 true
drop a
drop b
drop c
1 true
drop a
drop b
drop c
2 true
drop a
drop b
drop c
3 true
drop a
drop b
drop c
4 true
drop b0
drop b1
drop z
true
"##
    );
}

/// `ref` and `ref mut` borrow the place they bind, in a plain `let` too
/// (`let ref r = p.a` moved it), nested and in `match` arms; a closure
/// captures it by reference.
#[test]
fn ref_bindings_borrow() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: N,
    c: (N, N),
}
fn p() -> P {
    P { a: N("a"), b: N("b"), c: (N("c0"), N("c1")) }
}
enum E {
    A(N, i32),
    B,
}
fn twice(f: impl Fn()) {
    f();
    f();
}
fn main() {
    let mut p = p();
    let v = vec![N("v")];
    let arr = [N("x"), N("y")];
    twice(|| {
        let ref r = p.a;
        let ref s: N = p.b;
        let ref e = v[0];
        let [ref x, _] = arr;
        let (ref c, _) = p.c;
        let P { b: ref q, .. } = p;
        println!("{} {} {} {} {} {}", r.0, s.0, e.0, x.0, c.0, q.0);
    });
    let e = [E::A(N("e"), 3), E::A(N("f"), 1), E::B];
    twice(|| {
        for i in 0..3 {
            match e[i] {
                E::A(ref n, k) if k > 2 => println!("{} {k}", n.0),
                E::A(ref n, _) => println!("{}", n.0),
                E::B => println!("b"),
            }
        }
        match p.a {
            ref whole => println!("{}", whole.0),
        }
    });
    let mut change = || {
        let ref mut r = p.a;
        r.0 = "a2";
        let (_, ref mut c) = p.c;
        c.0 = "c2";
    };
    change();
    change();
    println!("{} {}", p.a.0, p.c.1.0);
    {
        let ref mut r = p.b;
        r.0 = "b2";
    }
    let ref whole = p;
    println!("{}", whole.b.0);
    let ref t = N("temporary");
    println!("{}", t.0);
    let mut list = vec![1];
    let x = &mut list;
    let len = || {
        let ref r: &mut Vec<i32> = x;
        r.len()
    };
    println!("{}", len() + len());
}
"##),
        r##"a b v x c0 b
a b v x c0 b
e 3
f
b
a
e 3
f
b
a
a2 c2
b2
temporary
2
drop temporary
drop e
drop f
drop x
drop y
drop v
drop a2
drop b2
drop c0
drop c2
"##
    );
}

/// A closure that changes what it captured is called through a `mut`
/// variable, a temporary or a `&mut`; one that consumes itself or changes
/// only its own variables needs no `mut`.
#[test]
fn closures_that_change_captures_are_called_through_mut() {
    assert_eq!(
        run(r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: N,
    c: (N, N),
}
fn p() -> P {
    P { a: N("a"), b: N("b"), c: (N("c0"), N("c1")) }
}
struct S<F> {
    f: F,
}
fn counts(mut n: i32) -> impl FnMut() -> i32 {
    move || {
        n += 1;
        n
    }
}
fn main() {
    let mut n = 0;
    let mut s = S { f: || n += 1 };
    (s.f)();
    {
        let t = (1, &mut s);
        (t.1.f)();
    }
    let mut c = || n += 2;
    c();
    let r = &mut c;
    r();
    (*r)();
    (&mut c)();
    (|| n += 1)();
    counts(1)();
    let mut k = counts(5);
    println!("{} {}", k(), k());
    let a = N("a");
    let once = || {
        n += 1;
        drop(a);
    };
    once();
    let own = |x: i32| {
        let mut y = x;
        y += 1;
        y
    };
    println!("{} {}", own(1), own(2));
    let mut list = vec![1];
    let l = &mut list;
    let mut push = move |i| l.push(i);
    push(2);
    push(3);
    println!("{n} {list:?}");
}
"##),
        r##"6 7
drop a
2 3
12 [1, 2, 3]
"##
    );
}

/// A `Box<dyn FnOnce()>` is called once, and a closure that changes what it
/// captured needs a `mut` variable: rustc's codes, and the place each names.
#[test]
fn calls_that_move_or_change_a_closure_are_refused() {
    let p = r##"
struct N(&'static str);
impl Drop for N {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct P {
    a: N,
    b: N,
    c: (N, N),
}
fn p() -> P {
    P { a: N("a"), b: N("b"), c: (N("c0"), N("c1")) }
}
"##;
    for (code, place, main) in [
        (
            "E0382",
            "`f`",
            r#"fn main() { let a = N("a"); let f: Box<dyn FnOnce()> = Box::new(move || drop(a)); f(); f(); }"#,
        ),
        (
            "E0382",
            "`f`",
            r#"fn main() { let f: Box<dyn FnOnce()> = Box::new(|| ()); f(); let g = f; g(); }"#,
        ),
        (
            "E0382",
            "`f`",
            r#"fn main() { let f: Box<dyn FnOnce()> = Box::new(|| ()); for _ in 0..2 { f(); } }"#,
        ),
        (
            "E0382",
            "`f`",
            r#"fn main() { let f: Box<Box<dyn FnOnce()>> = Box::new(Box::new(|| ()) as Box<dyn FnOnce()>); f(); f(); }"#,
        ),
        (
            "E0507",
            "`s.f`",
            r#"struct S { f: Box<dyn FnOnce()> } fn go(s: &mut S) { (s.f)(); } fn main() { go(&mut S { f: Box::new(|| ()) }); }"#,
        ),
        (
            "E0507",
            "`*f`",
            r#"fn go(f: &mut Box<dyn FnOnce()>) { f(); } fn main() { go(&mut (Box::new(|| ()) as Box<dyn FnOnce()>)); }"#,
        ),
        (
            "E0596",
            "`c`",
            r#"fn main() { let mut p = p(); let c = move || { p.a = N("a2"); let _x = &p.a; }; c(); }"#,
        ),
        (
            "E0596",
            "`c`",
            r#"fn main() { let mut p = p(); let c = || std::mem::replace(&mut p.a, N("r")); let _o = c(); }"#,
        ),
        (
            "E0596",
            "`c`",
            r#"fn main() { let mut v = vec![1]; let r = &mut v; let c = || r.push(1); c(); }"#,
        ),
        (
            "E0596",
            "`c`",
            r#"fn main() { let mut n = 0; let c = || n += 1; let mut d = || c(); d(); }"#,
        ),
        (
            "E0596",
            "`c`",
            r#"fn main() { let mut n = 0; let c = || n += 1; let mut d = move || c(); d(); }"#,
        ),
        (
            "E0596",
            "`*r`",
            r#"fn main() { let mut n = 0; let c = || n += 1; let r = &c; r(); }"#,
        ),
        (
            "E0596",
            "`s.f`",
            r#"struct S<F> { f: F } fn main() { let mut n = 0; let s = S { f: || n += 1 }; (s.f)(); }"#,
        ),
        (
            "E0596",
            "`c`",
            r#"fn main() { let mut n = 0; for c in [|| n += 1] { c(); } }"#,
        ),
        (
            "E0596",
            "`v`",
            r#"fn main() { let v = vec![1]; let mut d = move || v.push(1); d(); }"#,
        ),
        (
            "E0594",
            "`n`",
            r#"fn main() { let n = 1; let mut d = move || { n += 1; n }; d(); }"#,
        ),
        (
            "E0502",
            "`c`",
            r#"fn main() { let mut n = 0; let mut c = || n += 1; let r = &c; c(); let _q = r; }"#,
        ),
        (
            "E0502",
            "`p.a`",
            r#"fn main() { let mut p = p(); let mut c = || { let ref mut r = p.a; r.0 = "z"; }; let y = &p.a; c(); println!("{}", y.0); }"#,
        ),
    ] {
        let errors = errors(&format!("{p}{main}"));
        assert!(
            errors.iter().any(|(c, m)| c == code && m.contains(place)),
            "{main}: {errors:?}"
        );
    }
}

/// A `self: Box<Self>` method of a `dyn` trait: the box is moved into the
/// call, and the method gets it (not a copy of what's in it).
#[test]
fn a_boxed_self_method_of_a_dyn_trait_runs() {
    for (sig, body, call, want) in [
        (
            "fn go(self: Box<Self>)",
            "println!(\"go {}\", self.0);",
            "b.go();",
            "go 4\n",
        ),
        (
            "fn go(self: Box<Self>) -> i32",
            "self.0",
            "println!(\"{}\", b.go());",
            "4\n",
        ),
    ] {
        let src = format!(
            "trait T {{ {sig}; }} struct A(i32); impl T for A {{ {sig} {{ {body} }} }} \
             fn main() {{ let b: Box<dyn T> = Box::new(A(4)); {call} }}"
        );
        assert_eq!(run(&src), want, "{src}");
    }
}

/// A closure is `Copy` and `Clone` when what it captures is: copied,
/// cloned capture by capture, and checked against `F: Copy`/`F: Clone`.
#[test]
fn closures_are_copy_and_clone_by_their_captures() {
    assert_eq!(
        run(
            r#"fn twice<F: Copy + Fn(i32) -> i32>(f: F) -> i32 { let g = f; f(1) + g(2) }
fn cl<F: Clone + Fn() -> String>(f: F) -> String { let g = f.clone(); g() + &f() }
fn main() {
    let n = 5;
    let f = move |x: i32| x + n;
    let g = f.clone();
    let h = f;
    println!("{} {} {}", f(1), g(2), h(3));
    println!("{}", twice(f));
    let r = &n;
    let k = move |x: i32| x * *r;
    println!("{}", twice(k));
    let s = String::from("s");
    let c = move || s.clone();
    let c2 = c.clone();
    println!("{} {}", c(), c2());
    println!("{}", cl(c));
    let t = String::from("t");
    let byref = || t.len() as i32;
    let b2 = byref;
    println!("{} {}", byref(), b2());
}
"#
        ),
        "6 7 8\n13\n15\ns s\nss\n1 1\n"
    );
    assert_eq!(
        errors(
            r#"fn twice<F: Copy + Fn(i32) -> i32>(f: F) -> i32 { let g = f; f(1) + g(2) }
fn main() {
    let n = 5;
    println!("{}", twice(move |x| x + n));
    let s = String::from("s");
    println!("{}", twice(move |x| x + s.len() as i32));
}
"#
        ),
        vec![(
            "E0277".to_string(),
            "the trait bound `String: Copy` is not satisfied in `{closure}`".to_string()
        )]
    );
    assert_eq!(
        errors(
            r#"fn cl<F: Clone + FnMut()>(f: F) { let _g = f.clone(); }
fn main() {
    let mut n = 5;
    cl(|| n += 1);
}
"#
        ),
        vec![(
            "E0277".to_string(),
            "the trait bound `&mut i32: Clone` is not satisfied in `{closure}`".to_string()
        )]
    );
    assert_eq!(
        errors(
            r#"fn main() { let mut n = 1; let mut c = || n += 1; let mut d = c.clone(); d(); c(); }
"#
        ),
        vec![(
            "E0277".to_string(),
            "the trait bound `&mut i32: Clone` is not satisfied in `{closure}`".to_string()
        )]
    );
}

/// `F: Copy` (`F: Clone`) for a closure is checked at the call whatever
/// else bounds `F` and whether the body uses it (E0277, as rustc says);
/// a method's own `where T: Copy` (`Vec::repeat`) asks nothing of others
/// (`v.push(c.clone())` with `c` capturing an `Rc`).
#[test]
fn copy_and_clone_bounds_on_closures_at_the_call() {
    let not_copy = vec![(
        "E0277".to_string(),
        "the trait bound `String: Copy` is not satisfied in `{closure}`".to_string(),
    )];
    let not_clone = vec![(
        "E0277".to_string(),
        "the trait bound `&mut i32: Clone` is not satisfied in `{closure}`".to_string(),
    )];
    assert_eq!(
        errors(
            r#"fn need<F: Copy>(_f: F) {}
fn main() { let s = String::new(); need(move || s.len()); println!("ok"); }
"#
        ),
        not_copy
    );
    assert_eq!(
        errors(
            r#"fn need<F: Copy>(_f: F) -> i32 { 1 }
fn main() { let s = String::new(); let n = need(move || s.len()); println!("ok {}", n); }
"#
        ),
        not_copy
    );
    assert_eq!(
        errors(
            r#"fn need<F: Copy>(f: F) { let _a = f; let _b = f; }
fn main() { let s = String::new(); need(move || s.len()); println!("ok"); }
"#
        ),
        not_copy
    );
    assert_eq!(
        errors(
            r#"fn need<F: Clone>(_f: F) {}
fn main() { let mut n = 0; need(|| n += 1); }
"#
        ),
        not_clone
    );
    assert_eq!(
        errors(
            r#"fn need<F: Clone>(f: F) { let _g = f.clone(); }
fn main() { let mut n = 0; need(|| n += 1); println!("ok"); }
"#
        ),
        not_clone
    );
    assert_eq!(
        errors(
            r#"fn need<F: Copy>(_f: F) {}
fn main() { let mut n = 0; need(|| n += 1); }
"#
        ),
        vec![(
            "E0277".to_string(),
            "the trait bound `&mut i32: Copy` is not satisfied in `{closure}`".to_string(),
        )]
    );
    assert_eq!(
        run(r#"use std::rc::Rc;
fn main() {
    let r = Rc::new(String::from("rc"));
    let mut cs = Vec::new();
    let c = { let r = Rc::clone(&r); move || r.len() };
    for _ in 0..4 { cs.push(c.clone()); }
    println!("{}", Rc::strong_count(&r));
    cs.truncate(2);
    println!("{}", Rc::strong_count(&r));
    let t: usize = cs.iter().map(|f| f()).sum();
    println!("{}", t);
    drop(cs); drop(c);
    println!("{}", Rc::strong_count(&r));
    let s = String::from("q"); let d = move || s.clone();
    let mut v = Vec::new(); v.push(d.clone()); v.push(d);
    println!("{} {}", v.len(), v[0]());
}
"#),
        "6\n4\n4\n1\n2 q\n"
    );
}

/// A type holding a closure is `Copy`/`Clone` as its closure is:
/// `Option<{closure}>`, a derived `Clone` over a closure field, `[c; n]` and
/// `vec![c; n]` (rustc's output).
#[test]
fn types_holding_closures_are_copy_and_clone_by_their_captures() {
    assert_eq!(
        run(r#"#[derive(Clone)]
struct W<F>(F);
fn main() {
    let s = String::from("q");
    let c = move || s.clone();
    let o = Some(c);
    let p = o.clone();
    println!("{:?} {:?}", o.map(|f| f()), p.map(|f| f()));
    let t = String::from("ab");
    let w = W(move || t.len());
    let w2 = w.clone();
    println!("{} {}", (w.0)(), (w2.0)());
    let x = 3;
    let k = move |a: i32| a + x;
    let arr = [k; 3];
    let v = vec![k; 2];
    let ko = Some(k);
    let kp = ko;
    println!("{} {} {:?} {:?}", arr.iter().map(|f| f(1)).sum::<i32>(), v.len(), ko.map(|f| f(0)), kp.map(|f| f(1)));
    let b: Box<dyn Fn() -> i32> = Box::new(move || x * 2);
    let r: &Box<dyn Fn() -> i32> = &b;
    println!("{}", r());
}
"#),
        "Some(\"q\") Some(\"q\")\n2 2\n12 2 Some(3) Some(4)\n6\n"
    );
    // Closures made in another function (`impl Fn + Clone`/`Copy`) inside
    // a wrapper: judged as a bare one is, not refused.
    assert_eq!(
        run(r#"#[derive(Clone)]
struct W<F>(F);
fn mk(x: i32) -> impl Fn() -> i32 + Clone { move || x }
fn mk2() -> impl Fn() -> i32 + Copy { || 1 }
fn main() {
    let w = W(mk(1));
    let w2 = w.clone();
    let o = Some(mk(2)).clone();
    let v = vec![W(mk2()); 2];
    let a = [Some(mk2()); 2];
    let p = Some(mk2());
    let q = p;
    println!("{} {} {:?} {} {} {:?} {:?}", (w.0)(), (w2.0)(), o.map(|f| f()), v.len(), a.len(), p.map(|f| f()), q.map(|f| f()));
}
"#),
        "1 1 Some(2) 2 2 Some(1) Some(1)\n"
    );
    let e = |code: &str, msg: &str| vec![(code.to_string(), msg.to_string())];
    assert_eq!(
        errors(
            "fn main() { let s = String::new(); let c = move || s.len(); let a = [c; 2]; println!(\"{}\", a.len()); }\n"
        ),
        e(
            "E0277",
            "the trait bound `String: Copy` is not satisfied in `{closure}`"
        )
    );
    assert_eq!(
        errors(
            "fn main() { let mut n = 0; let c = || n += 1; let v = vec![c; 2]; println!(\"{}\", v.len()); }\n"
        ),
        e(
            "E0277",
            "the trait bound `&mut i32: Clone` is not satisfied in `{closure}`"
        )
    );
    assert_eq!(
        errors(
            "fn main() { let mut n = 0; let c = || n += 1; let o = Some(c); let p = o.clone(); println!(\"{}\", p.is_some()); }\n"
        ),
        e(
            "E0277",
            "the trait bound `&mut i32: Clone` is not satisfied in `{closure}`"
        )
    );
    assert_eq!(
        errors(
            "fn main() { let s = String::new(); let c = move || s.len(); let o = Some(c); let p = o; println!(\"{} {}\", o.is_some(), p.is_some()); }\n"
        )
        .into_iter()
        .map(|(c, _)| c)
        .collect::<Vec<_>>(),
        vec!["E0382".to_string()]
    );
}

/// A closure moving a capture out is `FnOnce` wherever its type must be
/// `Fn` or `FnMut`, not only given to a bounded parameter: returned as
/// `impl Fn`, made a `Box<dyn Fn>` or a `&dyn Fn`, put in a field typed
/// `Box<dyn FnMut()>` (it would be called again, dropping what it moved
/// twice). rustc's E0525 for a variable holding one, E0507 for one written
/// there.
#[test]
fn a_fn_once_closure_is_refused_where_fn_is_required() {
    const BODY: &str = r#"move || { let t = s; println!("{t}"); }"#;
    for (code, bound, src) in [
        (
            "E0525",
            "`Fn`",
            "fn mk(s: String) -> impl Fn() { let f = BODY; f } fn main() { let g = mk(\"a\".into()); g(); g(); }",
        ),
        (
            "E0525",
            "`FnMut`",
            "fn mk(s: String) -> impl FnMut() { let f = BODY; f } fn main() { let mut g = mk(\"a\".into()); g(); }",
        ),
        (
            "E0525",
            "`Fn`",
            "fn mk(s: String) -> Box<dyn Fn()> { let f = BODY; Box::new(f) } fn main() { let g = mk(\"a\".into()); g(); g(); }",
        ),
        (
            "E0525",
            "`Fn`",
            "fn main() { let s = String::from(\"a\"); let f = BODY; let g: Box<dyn Fn()> = Box::new(f); g(); g(); }",
        ),
        (
            "E0525",
            "`Fn`",
            "fn main() { let s = String::from(\"a\"); let f = BODY; let g = &f as &dyn Fn(); g(); g(); }",
        ),
        (
            "E0525",
            "`FnMut`",
            "struct S { f: Box<dyn FnMut()> } fn main() { let s = String::from(\"a\"); let f = BODY; let mut x = S { f: Box::new(f) }; (x.f)(); (x.f)(); }",
        ),
        (
            "E0525",
            "`Fn`",
            "fn main() { let s = String::from(\"a\"); let f = BODY; let g: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(f); g(); g(); }",
        ),
        (
            "E0507",
            "`Fn`",
            "fn mk(s: String) -> impl Fn() { BODY } fn main() { let g = mk(\"a\".into()); g(); g(); }",
        ),
        (
            "E0507",
            "`FnMut`",
            "fn mk(s: String) -> Box<dyn FnMut()> { Box::new(BODY) } fn main() { let mut g = mk(\"a\".into()); g(); g(); }",
        ),
        (
            "E0507",
            "`Fn`",
            "fn main() { let s = String::from(\"a\"); let g: Box<dyn Fn()> = Box::new(BODY); g(); g(); }",
        ),
    ] {
        let src = src.replace("BODY", BODY);
        let errors = errors(&src);
        assert!(
            errors.iter().any(|(c, m)| c == code && m.contains(bound)),
            "{src}: {errors:?}"
        );
    }
}

/// What may be called only once is still accepted as `FnOnce`, and what
/// only clones, borrows or copies its captures as `Fn` (rustc's output).
#[test]
fn closures_returned_as_their_kind_are_accepted() {
    assert_eq!(
        run(r#"
fn once(s: String) -> impl FnOnce() { let f = move || { let t = s; println!("{t}"); }; f }
fn once_box(s: String) -> Box<dyn FnOnce()> { let f = move || { let t = s; println!("{t}"); }; Box::new(f) }
fn once_inline(s: String) -> Box<dyn FnOnce()> { Box::new(move || { let t = s; println!("{t}"); }) }
fn borrows(s: String) -> impl Fn() { let f = move || { let t = s.clone(); println!("{t} {}", s.len()); }; f }
fn boxed_fn(s: String) -> Box<dyn Fn()> { let f = move || println!("{s}"); Box::new(f) }
fn copies(n: i32) -> impl Fn() -> i32 { let f = move || { let m = n; m + 1 }; f }
struct S { f: Box<dyn FnMut() -> i32> }
fn counter() -> S { let mut c = 0; let f = move || { c += 1; c }; S { f: Box::new(f) } }
fn main() {
    once("a".into())();
    once_box("b".into())();
    once_inline("c".into())();
    let g = borrows("d".into()); g(); g();
    let h = boxed_fn("e".into()); h(); h();
    let k = copies(4); println!("{} {}", k(), k());
    let mut s = counter(); println!("{} {}", (s.f)(), (s.f)());
    let v = String::from("f"); let r = move || { let t = v; t }; let d: &dyn Fn() -> i32 = &|| 1; println!("{} {}", r(), d());
}
"#),
        "a\nb\nc\nd 1\nd 1\ne\ne\n5 5\n1 2\nf 1\n"
    );
}
