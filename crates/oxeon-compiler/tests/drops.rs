//! Drops, as in Rust: `Drop` impls run where a value goes out of scope
//! (in reverse order, before its fields), not after it's moved, when it's
//! reassigned, at `break`, `return` and `?`, for temporaries at the end of
//! their statement, and through `Box` and enums; `drop` and
//! `mem::forget`. Each program is also Rust, and prints what it prints
//! under rustc.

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

/// What `main` prints, without the messages of the panics it catches
/// (Rust writes those to stderr).
fn printed(src: &str) -> String {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    let result = instance.call("main", &[]);
    assert!(result.is_ok(), "{result:?}");
    let mut out = String::new();
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            let site = &compiled.log_sites[site as usize];
            if site.level != oxeon_syntax::format::Level::Panic {
                out.push_str(&render(&site.pieces, &args));
            }
        }
    }
    out
}

#[test]
fn drops_run_where_rust_runs_them() {
    let out = run(r#"
struct Noisy(&'static str);

impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

struct Pair {
    a: Noisy,
    b: Noisy,
}

impl Drop for Pair {
    fn drop(&mut self) {
        println!("drop pair");
    }
}

fn make(name: &'static str) -> Noisy {
    Noisy(name)
}

fn take(n: Noisy) {
    println!("took {}", n.0);
}

fn main() {
    let _a = Noisy("a");
    {
        let _b = Noisy("b");
        let _c = Noisy("c");
        println!("inner end");
    }
    let d = Noisy("d");
    take(d);
    let e = Noisy("e");
    if true {
        take(e);
    }
    let mut f = Noisy("f1");
    f = Noisy("f2");
    println!("reassigned {}", f.0);
    let _p = Pair { a: Noisy("pa"), b: Noisy("pb") };
    for i in 0..2 {
        let _l = Noisy(if i == 0 { "loop0" } else { "loop1" });
        if i == 1 {
            break;
        }
        println!("loop body {}", i);
    }
    let g = { let inner = make("g"); inner };
    println!("got {}", g.0);
    make("temp");
    println!("after temp");
    drop(Noisy("explicit"));
    std::mem::forget(Noisy("forgotten"));
    let o: Option<Noisy> = Some(Noisy("some"));
    let t = (Noisy("t0"), 5, Noisy("t1"));
    println!("end {} {}", o.is_some(), t.1);
}
"#);
    assert_eq!(
        out,
        "inner end\ndrop c\ndrop b\ntook d\ndrop d\ntook e\ndrop e\ndrop f1\nreassigned f2\nloop body 0\ndrop loop0\ndrop loop1\ngot g\ndrop temp\nafter temp\ndrop explicit\nend true 5\ndrop t0\ndrop t1\ndrop some\ndrop g\ndrop pair\ndrop pa\ndrop pb\ndrop f2\ndrop a\n"
    );
}

#[test]
fn drops_on_every_way_out() {
    let out = run(r#"
struct Noisy(&'static str);

impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

struct Holder {
    first: Noisy,
    second: Noisy,
}

enum List {
    Cons(Noisy, Box<List>),
    Nil,
}

fn early(stop: bool) -> u32 {
    let _x = Noisy("early x");
    if stop {
        let _y = Noisy("early y");
        return 1;
    }
    let _z = Noisy("early z");
    2
}

fn question(fail: bool) -> Result<u32, String> {
    let _q = Noisy("q");
    let r: Result<u32, String> = if fail { Err(String::from("bad")) } else { Ok(3) };
    let v = r?;
    println!("question got {}", v);
    Ok(v)
}

fn generic<T>(value: T) -> u32 {
    let _held = value;
    println!("generic body");
    7
}

fn pick(o: Option<Noisy>) {
    match o {
        Some(n) => println!("picked {}", n.0),
        None => println!("none"),
    }
    println!("after match");
}

fn main() {
    println!("{}", early(true));
    println!("{}", early(false));
    println!("{:?}", question(true));
    println!("{:?}", question(false));
    println!("{}", generic(Noisy("g")));
    println!("{}", generic(5));
    pick(Some(Noisy("p")));
    pick(None);
    let mut h = Holder { first: Noisy("h1"), second: Noisy("h2") };
    h.first = Noisy("h1 new");
    println!("holder {} {}", h.first.0, h.second.0);
    let boxed = Box::new(Noisy("boxed"));
    println!("box {}", boxed.0);
    let list = List::Cons(Noisy("l1"), Box::new(List::Cons(Noisy("l2"), Box::new(List::Nil))));
    if let List::Cons(ref n, _) = list {
        println!("head {}", n.0);
    }
    println!("main end");
}
"#);
    assert_eq!(
        out,
        "drop early y\ndrop early x\n1\ndrop early z\ndrop early x\n2\ndrop q\nErr(\"bad\")\nquestion got 3\ndrop q\nOk(3)\ngeneric body\ndrop g\n7\ngeneric body\n7\npicked p\ndrop p\nafter match\nnone\nafter match\ndrop h1\nholder h1 new h2\nbox boxed\nhead l1\nmain end\ndrop l1\ndrop l2\ndrop boxed\ndrop h1 new\ndrop h2\n"
    );
}

/// A type named `Drop` (a game's raindrop) shadows the prelude's trait,
/// as Rust's prelude names are shadowed.
#[test]
fn a_type_named_drop_is_allowed() {
    let out = run(r#"
struct Drop {
    size: u32,
}

fn main() {
    let d = Drop { size: 3 };
    println!("{}", d.size);
}
"#);
    assert_eq!(out, "3\n");
}

/// What's left of a value moved out of in part is dropped, field by field
/// in order, with what was put back in its place.
#[test]
fn the_rest_of_a_partly_moved_value_is_dropped() {
    let src = "struct N(&'static str);\n\
               impl Drop for N { fn drop(&mut self) { println!(\"drop {}\", self.0); } }\n\
               struct Pair { a: N, b: N, c: N }\n\
               fn main() {\n\
                   let t = (N(\"t0\"), N(\"t1\"));\n\
                   let first = t.0;\n\
                   let mut p = Pair { a: N(\"a\"), b: N(\"b\"), c: N(\"c\") };\n\
                   let x = p.b;\n\
                   p.b = N(\"b2\");\n\
                   let y = p.a;\n\
                   println!(\"moved {} {} {}\", first.0, x.0, y.0);\n\
               }\n";
    assert_eq!(
        run(src),
        "moved t0 b a\ndrop a\ndrop b\ndrop b2\ndrop c\ndrop t0\ndrop t1\n"
    );
}

/// A `Vec` drops its elements with it, and `truncate`, `clear`,
/// `retain`, `drain`, `dedup`, `resize`, `IntoIter` and the rest drop
/// exactly what they don't hand out; `v[i] = x` and `*r = x` drop the old
/// value.
#[test]
fn vec_drops_its_elements() {
    let out = run(r#"
struct D(&'static str);
impl Drop for D {
    fn drop(&mut self) { println!("drop {}", self.0); }
}
fn main() {
    {
        let v = vec![D("a"), D("b")];
        println!("scope end {}", v.len());
    }
    let mut v = vec![D("c"), D("d"), D("e"), D("f")];
    v.truncate(2);
    println!("truncated");
    let last = v.pop();
    println!("popped");
    drop(last);
    v.clear();
    println!("cleared");
    let mut w = vec![D("g"), D("h"), D("i")];
    let d: Vec<D> = w.drain(..2).collect();
    println!("drained {}", d.len());
    drop(d);
    w.retain(|x| x.0 != "i");
    println!("retained {}", w.len());
    let mut it = vec![D("j"), D("k"), D("l")].into_iter();
    let j = it.next();
    println!("took one");
    drop(it);
    println!("iter dropped");
    drop(j);
    let mut x = vec![D("m"), D("n")];
    x[0] = D("o");
    println!("assigned");
    x.remove(0);
    println!("removed");
    x.insert(0, D("p"));
    x.swap_remove(1);
    println!("swap removed");
    let mut y = vec![D("q"), D("r"), D("s")];
    y.dedup_by_key(|_| 1);
    println!("deduped {}", y.len());
    y.resize_with(3, || D("t"));
    y.resize_with(1, || D("u"));
    println!("resized");
    let mut z = vec![D("v")];
    z.extend(vec![D("w")]);
    z[0] = D("x");
    println!("assigned again");
    let mut s = D("y");
    let r = &mut s;
    *r = D("z");
    println!("through a reference");
    println!("end");
}
"#);
    assert_eq!(
        out,
        concat!(
            "scope end 2\n",
            "drop a\n",
            "drop b\n",
            "drop e\n",
            "drop f\n",
            "truncated\n",
            "popped\n",
            "drop d\n",
            "drop c\n",
            "cleared\n",
            "drained 2\n",
            "drop g\n",
            "drop h\n",
            "drop i\n",
            "retained 0\n",
            "took one\n",
            "drop k\n",
            "drop l\n",
            "iter dropped\n",
            "drop j\n",
            "drop m\n",
            "assigned\n",
            "drop o\n",
            "removed\n",
            "drop n\n",
            "swap removed\n",
            "drop r\n",
            "drop s\n",
            "deduped 1\n",
            "drop t\n",
            "drop t\n",
            "resized\n",
            "drop v\n",
            "assigned again\n",
            "drop y\n",
            "through a reference\n",
            "end\n",
            "drop z\n",
            "drop x\n",
            "drop w\n",
            "drop q\n",
            "drop p\n",
        )
    );
}

/// `HashMap` and `HashSet` drop their entries with them, and `insert`,
/// `remove`, `clear`, `retain`, `entry` and `into_iter` drop what they
/// don't keep or hand out, in Rust's order.
#[test]
fn hash_map_drops_its_entries() {
    let out = run(r#"
use std::collections::{HashMap, HashSet};
#[derive(Hash, PartialEq, Eq)]
struct K(&'static str);
impl Drop for K {
    fn drop(&mut self) { println!("drop key {}", self.0); }
}
struct D(&'static str);
impl Drop for D {
    fn drop(&mut self) { println!("drop {}", self.0); }
}
fn main() {
    {
        let mut m = HashMap::new();
        m.insert(K("1"), D("a"));
        let old = m.insert(K("1"), D("b"));
        println!("replaced");
        drop(old);
        let k1 = K("1");
        let v = m.remove(&k1);
        drop(k1);
        println!("removed");
        drop(v);
        m.insert(K("2"), D("c"));
        println!("scope end");
    }
    println!("map done");
    {
        let mut m = HashMap::new();
        m.insert(K("3"), D("d"));
        m.clear();
        println!("cleared {}", m.len());
        m.insert(K("4"), D("e"));
        m.retain(|_, _| false);
        println!("retained {}", m.len());
        m.insert(K("5"), D("f"));
        *m.entry(K("5")).or_insert(D("g")) = D("h");
        println!("entry");
    }
    {
        let mut m = HashMap::new();
        m.insert(K("6"), D("i"));
        let mut it = m.into_iter();
        let one = it.next();
        println!("took");
        drop(it);
        drop(one);
        println!("into_iter done");
    }
    {
        let mut s = HashSet::new();
        s.insert(K("7"));
        s.insert(K("7"));
        println!("set inserted");
        s.remove(&K("7"));
        println!("set removed");
        s.insert(K("8"));
    }
    {
        let mut m: HashMap<u32, String> = HashMap::new();
        for i in 0..100 { m.insert(i, i.to_string()); }
        let n: usize = m.values().map(|s| s.len()).sum();
        println!("grew {} {}", m.len(), n);
    }
    println!("end");
}
"#);
    assert_eq!(
        out,
        concat!(
            "drop key 1\n",
            "replaced\n",
            "drop a\n",
            "drop key 1\n",
            "drop key 1\n",
            "removed\n",
            "drop b\n",
            "scope end\n",
            "drop key 2\n",
            "drop c\n",
            "map done\n",
            "drop key 3\n",
            "drop d\n",
            "cleared 0\n",
            "drop key 4\n",
            "drop e\n",
            "retained 0\n",
            "drop key 5\n",
            "drop g\n",
            "drop f\n",
            "entry\n",
            "drop key 5\n",
            "drop h\n",
            "took\n",
            "drop key 6\n",
            "drop i\n",
            "into_iter done\n",
            "drop key 7\n",
            "set inserted\n",
            "drop key 7\n",
            "drop key 7\n",
            "set removed\n",
            "drop key 8\n",
            "grew 100 190\n",
            "end\n",
        )
    );
}

/// Rust's errors for `Drop`.
#[test]
fn drop_errors() {
    let errs = |src: &str| -> Vec<String> {
        oxeon_compiler::compile(src)
            .err()
            .expect("an error")
            .into_iter()
            .map(|d| d.message)
            .collect()
    };
    assert_eq!(
        errs(
            "struct N;\nimpl Drop for N { fn drop(&mut self) {} }\nfn main() { let mut n = N; n.drop(); }\n"
        ),
        ["explicit use of destructor method"]
    );
    assert_eq!(
        errs(
            "#[derive(Clone, Copy)]\nstruct C;\nimpl Drop for C { fn drop(&mut self) {} }\nfn main() {}\n"
        ),
        ["`C` can't be both `Copy` and `Drop`"]
    );
    assert_eq!(
        errs("struct G<T>(T);\nimpl Drop for G<i32> { fn drop(&mut self) {} }\nfn main() {}\n"),
        ["a `Drop` impl can't be for only some of a generic type's instances"]
    );
    assert_eq!(
        errs(
            "trait Named {}\nstruct G<T>(T);\nimpl<T: Named> Drop for G<T> { fn drop(&mut self) {} }\nfn main() {}\n"
        ),
        ["a `Drop` impl can't add the bound `Named`, which `G` doesn't have"]
    );
    assert_eq!(
        errs(
            "struct N(String);\nimpl Drop for N { fn drop(&mut self) {} }\nfn main() { let n = N(String::from(\"a\")); let s = n.0; println!(\"{}\", s); }\n"
        ),
        ["cannot move out of `n.0`: `N` implements the `Drop` trait"]
    );
}

/// A `let`'s temporaries are dropped at the statement's end (so
/// `let n = cell.borrow().len();` lets go of the borrow), but for those
/// Rust keeps as long as the variable: what `&` borrows, through tuples,
/// arrays, constructors, blocks, `if` and `match`, and a `ref` pattern's
/// value.
#[test]
fn let_temporaries_end_with_the_statement() {
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
fn mk(s: &'static str) -> (D, D) { (D(s), D("pair2")) }
fn len(d: &D) -> usize { d.0.len() }
fn main() {
    let (_a, _) = (D("a1"), D("a2"));
    println!("1");
    let (ref _b, _) = mk("b");
    println!("2");
    let _ = D("wild");
    println!("3");
    let _ = &D("wildref");
    println!("4");
    let n = len(&D("arg"));
    println!("5 {n}");
    let Some(_c) = Some(len(&D("else"))) else { return };
    println!("6");
    let _t = (D("t1"), len(&D("t2")));
    println!("end");
}
"#),
        concat!(
            "drop a2\n",
            "1\n",
            "2\n",
            "drop wild\n",
            "3\n",
            "4\n",
            "drop arg\n",
            "5 3\n",
            "drop else\n",
            "6\n",
            "drop t2\n",
            "end\n",
            "drop t1\n",
            "drop wildref\n",
            "drop b\n",
            "drop pair2\n",
            "drop a1\n",
        )
    );
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
fn id<T>(x: T) -> T { x }
struct W<'a>(&'a D);
fn main() {
    let c = true;
    let _a = &D("ref");
    let _b = (&D("tuple"), 1);
    let _c = Some(&D("some"));
    let _d = W(&D("tuplestruct"));
    let _e = if c { &D("if") } else { &D("else") };
    let _f = { &D("block") };
    let _g = match c { true => &D("match"), false => &D("m2") };
    let _h = id(&D("call")).0.len();
    let _i = [&D("array")];
    let _j = &D("refident").0;
    let _k = &id(D("callref"));
    println!("end");
}
"#),
        concat!(
            "drop call\n",
            "end\n",
            "drop callref\n",
            "drop refident\n",
            "drop array\n",
            "drop match\n",
            "drop block\n",
            "drop if\n",
            "drop tuplestruct\n",
            "drop some\n",
            "drop tuple\n",
            "drop ref\n",
        )
    );
    assert_eq!(
        run(r#"
use std::cell::RefCell;
fn main() {
    let c = RefCell::new(vec![1, 2]);
    let n = c.borrow().len();
    c.borrow_mut().push(3);
    println!("{} {}", n, c.borrow().len());
}
"#),
        "2 3\n"
    );
}

/// A `Box<dyn Trait>` drops its value and frees its block, through slot 0
/// of its method table (`Box<dyn Error>` too, after printing it).
#[test]
fn a_boxed_dyn_value_is_dropped() {
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
trait T { fn hi(&self); }
impl T for D { fn hi(&self) { println!("hi {}", self.0); } }
struct Pair(D, D);
impl T for Pair { fn hi(&self) { println!("pair {} {}", self.0 .0, self.1 .0); } }
fn make(n: u8) -> Box<dyn T> { if n == 0 { Box::new(D("zero")) } else { Box::new(Pair(D("p1"), D("p2"))) } }
fn main() {
    let f: Box<dyn Fn()> = Box::new(|| println!("cap"));
    f();
    drop(f);
    println!("after");
    let t: Box<dyn T> = Box::new(D("obj"));
    t.hi();
    drop(t);
    {
        let v: Vec<Box<dyn T>> = vec![make(0), make(1)];
        for x in &v { x.hi(); }
        let r: &dyn T = &*v[0];
        r.hi();
        println!("vec end");
    }
    let mut s = String::new();
    for i in 0..1000 {
        let b: Box<dyn Fn() -> String> = Box::new(move || format!("{}", i));
        s = b();
    }
    println!("{} end", s);
}
"#),
        concat!(
            "cap\n",
            "after\n",
            "hi obj\n",
            "drop obj\n",
            "hi zero\n",
            "pair p1 p2\n",
            "hi zero\n",
            "vec end\n",
            "drop zero\n",
            "drop p1\n",
            "drop p2\n",
            "999 end\n",
        )
    );
    assert_eq!(
        run(r#"
use std::error::Error;
use std::fmt;
#[derive(Debug)]
struct MyErr(String);
impl fmt::Display for MyErr { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "my {}", self.0) } }
impl Error for MyErr {}
impl Drop for MyErr { fn drop(&mut self) { println!("drop err {}", self.0); } }
fn a(n: i32) -> Result<i32, Box<dyn Error>> { if n > 0 { return Err(Box::new(MyErr(n.to_string()))); } Ok(1) }
fn b(s: &str) -> Result<i32, Box<dyn Error>> { let v: i32 = s.parse()?; Ok(v) }
fn c() -> Result<(), Box<dyn Error>> { Err("plain text".into()) }
fn main() {
    match a(3) { Err(e) => println!("{}", e), Ok(_) => {} }
    println!("after a");
    println!("{:?}", b("x").is_err());
    if let Err(e) = c() { println!("{}", e); }
    for i in 0..3 { let _ = a(i); }
    println!("end");
}
"#),
        concat!(
            "my 3\n",
            "drop err 3\n",
            "after a\n",
            "true\n",
            "plain text\n",
            "drop err 1\n",
            "drop err 2\n",
            "end\n",
        )
    );
}

/// A panic unwinds: the frames it leaves drop what they hold (locals, a
/// `Vec`'s elements, a by-value parameter, a closure's captures, what's
/// left of a value moved out of in part), innermost first, up to the
/// `catch_unwind` that catches it, and nothing outside it. Dividing by
/// zero and a `RefCell` borrowed twice unwind the same way.
#[test]
fn a_panic_drops_what_the_frames_it_leaves_hold() {
    let out = printed(
        r#"
use std::cell::RefCell;
use std::panic;

struct Noisy(&'static str);

impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

struct Pair {
    a: Noisy,
    b: Noisy,
}

fn inner(n: i32) -> i32 {
    let _c = Noisy("c");
    if n > 2 {
        panic!("too big: {}", n);
    }
    n
}

fn middle(n: i32) -> i32 {
    let _b = Noisy("b");
    let v = vec![Noisy("v1"), Noisy("v2")];
    let r = inner(n);
    println!("middle got {} with {}", r, v.len());
    r
}

fn owned(s: String, n: i32) -> usize {
    let _o = Noisy("owned");
    inner(n);
    s.len()
}

fn partly(n: i32) -> i32 {
    {
        let gone = Pair { a: Noisy("ga"), b: Noisy("gb") };
        let a = gone.a;
        println!("kept {}", a.0);
    }
    let p = Pair { a: Noisy("pa"), b: Noisy("pb") };
    let a = p.a;
    println!("kept {}", a.0);
    inner(n)
}

fn divide(a: i32, b: i32) -> i32 {
    let _d = Noisy("in divide");
    a / b
}

fn main() {
    let _outside = Noisy("outside");
    println!("first {}", panic::catch_unwind(|| middle(1)).is_ok());
    println!("second {}", panic::catch_unwind(|| middle(5)).is_ok());
    let moved = Noisy("moved");
    let third = panic::catch_unwind(move || {
        let m = moved;
        inner(9) + m.0.len() as i32
    });
    println!("third {}", third.is_ok());
    let s = String::from("text");
    println!("owned {}", panic::catch_unwind(move || owned(s, 7)).is_ok());
    println!("partly {}", panic::catch_unwind(|| partly(3)).is_ok());
    let nested = panic::catch_unwind(|| {
        let _n = Noisy("nested outer");
        let r = panic::catch_unwind(|| middle(4));
        println!("inner caught {}", r.is_err());
        middle(6)
    });
    println!("nested {}", nested.is_ok());
    let cell = RefCell::new(1);
    let twice = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        let _g = cell.borrow_mut();
        let _t = Noisy("borrowed");
        *cell.borrow_mut() += 1;
    }));
    println!("twice {} {}", twice.is_err(), cell.borrow());
    println!("divide {}", panic::catch_unwind(|| divide(1, 0)).is_ok());
    let v = vec![1, 2, 3];
    let index = panic::catch_unwind(|| {
        let _i = Noisy("indexing");
        v[7]
    });
    println!("index {}", index.is_ok());
}
"#,
    );
    // What rustc's build prints (the caught panics' messages go to
    // stderr there).
    assert_eq!(
        out,
        "\
drop c
middle got 1 with 2
drop v1
drop v2
drop b
first true
drop c
drop v1
drop v2
drop b
second false
drop c
drop moved
third false
drop c
drop owned
owned false
kept ga
drop ga
drop gb
kept pa
drop c
drop pa
drop pb
partly false
drop c
drop v1
drop v2
drop b
inner caught true
drop c
drop v1
drop v2
drop b
drop nested outer
nested false
drop borrowed
twice true 1
drop in divide
divide false
drop indexing
index false
drop outside
"
    );
}

/// A panic in a `Drop` while a panic unwinds isn't caught: Rust aborts
/// then.
#[test]
fn a_panic_while_unwinding_isnt_caught() {
    let out = run(r#"
struct Bad;

impl Drop for Bad {
    fn drop(&mut self) {
        panic!("in drop");
    }
}

fn f() {
    let _b = Bad;
    panic!("first");
}

fn main() {
    let r = std::panic::catch_unwind(|| f());
    println!("caught {}", r.is_err());
}
"#);
    // The call fails with the first panic.
    assert_eq!(out, "panicked at 12:5: first");
}

/// A closure drops what it captured by value, as Rust's: one that moves a
/// capture out (`FnOnce`) drops the rest when it's called, even by a
/// panic; one that only uses them (`Fn`, `FnMut`) leaves them to whoever
/// owns it, who drops them with it, called or not. A closure that calls
/// an `F: FnOnce` it captured takes it by value. (They used to be left:
/// an `Rc` moved into a closure was never released.)
#[test]
fn closures_drop_what_they_capture() {
    let src = r#"
use std::rc::Rc;

struct Noisy(&'static str);
impl Drop for Noisy {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

fn call_once<F: FnOnce()>(f: F) {
    f()
}
fn call_twice<F: Fn()>(f: F) {
    f();
    f();
}
fn wrapped<F: FnOnce() -> usize>(f: F) -> usize {
    let g = || f() + 1;
    g()
}

fn main() {
    let rc = Rc::new(0);
    let a = rc.clone();
    call_once(move || println!("once {}", a));
    println!("count {}", Rc::strong_count(&rc));
    let b = rc.clone();
    call_twice(move || println!("twice {}", b));
    println!("count {}", Rc::strong_count(&rc));
    let c = rc.clone();
    let unused = move || println!("{}", c);
    println!("count {}", Rc::strong_count(&rc));
    drop(unused);
    println!("count {}", Rc::strong_count(&rc));
    let d = rc.clone();
    let n = Noisy("taken");
    call_once(move || {
        let kept = n;
        println!("moved out {} {}", kept.0, d);
    });
    println!("count {}", Rc::strong_count(&rc));
    let e = rc.clone();
    println!("{}", wrapped(move || Rc::strong_count(&e)));
    println!("count {}", Rc::strong_count(&rc));
    let f = rc.clone();
    let caught = std::panic::catch_unwind(move || {
        let _held = Noisy("unwound");
        if Rc::strong_count(&f) > 1 {
            panic!("boom");
        }
    });
    println!("count {} {}", Rc::strong_count(&rc), caught.is_err());
    {
        let _scoped = move || drop(Noisy("never"));
    }
    println!("end");
}
"#;
    assert_eq!(
        printed(src),
        "once 0\ncount 1\ntwice 0\ntwice 0\ncount 1\ncount 2\ncount 1\nmoved out taken 0\ndrop taken\ncount 1\n3\ncount 1\ndrop unwound\ncount 1 true\nend\n"
    );
}

/// A closure assigning to (a field of) what it captured drops the old
/// value first, as Rust does (it was left: a capture's `Option<Box<T>>`
/// set on each call never dropped the one before). Expected output from
/// rustc.
#[test]
fn closures_drop_a_captures_old_value_on_assignment() {
    let src = r#"
struct Noisy(String);
impl Drop for Noisy {
    fn drop(&mut self) { println!("drop {}", self.0); }
}
struct Kept { last: Option<Box<Noisy>>, n: u32 }
fn main() {
    let mut kept = Kept { last: None, n: 0 };
    let mut whole = Noisy("first".to_string());
    let mut f = move || {
        kept.n += 1;
        kept.last = Some(Box::new(Noisy(format!("last {}", kept.n))));
        whole = Noisy(format!("whole {}", kept.n));
        println!("set {}", kept.n);
    };
    f();
    f();
    drop(f);
    println!("end");
}
"#;
    assert_eq!(
        printed(src),
        "drop first\nset 1\ndrop last 1\ndrop whole 1\nset 2\ndrop last 2\ndrop whole 2\nend\n"
    );
}

/// A `for` loop's item and what `while let` binds are each turn's own:
/// dropped at the turn's end, at `break`, `continue`, `return` and `?`
/// (they were dropped once, after the loop, so all but the last leaked).
#[test]
fn loop_items_dropped_each_turn() {
    let out = run(r#"
struct Loud(String);
impl Drop for Loud {
    fn drop(&mut self) { println!("drop {}", self.0); }
}
fn l(s: &str) -> Loud { Loud(s.to_string()) }

fn early(v: Vec<Loud>) -> usize {
    for x in v {
        if x.0 == "e1" {
            return 1;
        }
        println!("saw {}", x.0);
    }
    0
}

fn question(v: Vec<Loud>) -> Result<(), String> {
    for x in v {
        let n: u32 = x.0.parse().map_err(|_| format!("bad {}", x.0))?;
        println!("num {n}");
    }
    Ok(())
}

fn main() {
    for x in vec![l("b0"), l("b1"), l("b2")] {
        if x.0 == "b1" { break; }
        println!("b {}", x.0);
    }
    println!("--");
    for x in vec![l("c0"), l("c1"), l("c2")] {
        if x.0 == "c1" { continue; }
        println!("c {}", x.0);
    }
    println!("--");
    println!("early {}", early(vec![l("e0"), l("e1"), l("e2")]));
    println!("--");
    println!("{:?}", question(vec![l("1"), l("x"), l("3")]));
    println!("--");
    for (a, b) in vec![(l("p0"), l("q0")), (l("p1"), l("q1"))] {
        println!("pair {} {}", a.0, b.0);
    }
    println!("--");
    let mut it = vec![l("w0"), l("w1")].into_iter();
    while let Some(x) = it.next() {
        println!("w {}", x.0);
    }
    println!("--");
    for x in [l("a0"), l("a1"), l("a2"), l("a3")] {
        if x.0 == "a2" { break; }
        println!("a {}", x.0);
    }
    println!("--");
    let arr = [l("k0"), l("k1")];
    for x in &arr {
        println!("ref {}", x.0);
    }
    let collected: Vec<String> = [l("m0"), l("m1")].into_iter().map(|x| x.0.clone()).collect();
    println!("{:?}", collected);
    println!("end");
}
"#);
    assert_eq!(
        out,
        "b b0\n\
         drop b0\n\
         drop b1\n\
         drop b2\n\
         --\n\
         c c0\n\
         drop c0\n\
         drop c1\n\
         c c2\n\
         drop c2\n\
         --\n\
         saw e0\n\
         drop e0\n\
         drop e1\n\
         drop e2\n\
         early 1\n\
         --\n\
         num 1\n\
         drop 1\n\
         drop x\n\
         drop 3\n\
         Err(\"bad x\")\n\
         --\n\
         pair p0 q0\n\
         drop q0\n\
         drop p0\n\
         pair p1 q1\n\
         drop q1\n\
         drop p1\n\
         --\n\
         w w0\n\
         drop w0\n\
         w w1\n\
         drop w1\n\
         --\n\
         a a0\n\
         drop a0\n\
         a a1\n\
         drop a1\n\
         drop a2\n\
         drop a3\n\
         --\n\
         ref k0\n\
         ref k1\n\
         drop m0\n\
         drop m1\n\
         [\"m0\", \"m1\"]\n\
         end\n\
         drop k0\n\
         drop k1\n"
    );
}

/// A `while let` chain's bindings are each turn's own too: dropped at the
/// turn's end, at `break` and `continue`, and when a later part of the
/// chain fails (what it had bound). All but the last leaked.
#[test]
fn while_let_chains_drop_each_turn() {
    let out = run(r#"
struct Loud(u32);
impl Drop for Loud {
    fn drop(&mut self) { println!("drop {}", self.0); }
}
fn main() {
    let mut it = vec![Loud(1), Loud(2), Loud(3), Loud(4)].into_iter();
    while let Some(x) = it.next() && x.0 < 3 {
        println!("got {}", x.0);
    }
    println!("--");
    let mut it = vec![Loud(10), Loud(11), Loud(12), Loud(13)].into_iter();
    while let Some(x) = it.next() && let Some(y) = it.next() {
        if x.0 == 12 {
            println!("break at {} {}", x.0, y.0);
            break;
        }
        println!("pair {} {}", x.0, y.0);
    }
    println!("--");
    let mut it = vec![Loud(20), Loud(21), Loud(22)].into_iter();
    while let Some(x) = it.next() && x.0 != 0 {
        if x.0 == 21 {
            continue;
        }
        println!("kept {}", x.0);
    }
    println!("end");
}
"#);
    assert_eq!(
        out,
        "got 1\ndrop 1\ngot 2\ndrop 2\ndrop 3\n--\npair 10 11\ndrop 11\ndrop 10\nbreak at 12 13\ndrop 13\ndrop 12\n--\nkept 20\ndrop 20\ndrop 21\nkept 22\ndrop 22\nend\ndrop 4\n"
    );
}

/// An `if`'s or `while`'s condition drops its temporaries before the branch
/// runs, as in Rust: `if c.borrow().len() < 5 { c.borrow_mut().push(3); }`
/// panicked (`RefCell already borrowed`), and a value made in the
/// condition is dropped before the block, each turn of a loop.
#[test]
fn condition_temporaries_dropped_before_the_branch() {
    let src = r#"use std::cell::RefCell;
struct Guard(&'static str);
impl Drop for Guard { fn drop(&mut self) { println!("drop {}", self.0); } }
fn check(g: &Guard) -> bool { g.0.len() > 1 }
pub fn main() {
    let c = RefCell::new(vec![1, 2]);
    if c.borrow().len() < 5 { c.borrow_mut().push(3); }
    while c.borrow().len() < 6 { c.borrow_mut().push(0); }
    if !c.borrow().is_empty() && c.borrow()[0] == 1 { c.borrow_mut()[0] = 10; } else { println!("no"); }
    println!("{:?}", c.borrow());
    if check(&Guard("cond")) { println!("in then"); }
    let mut n = 0;
    while check(&Guard("loop")) && n < 2 { println!("body {n}"); n += 1; }
}
"#;
    assert_eq!(
        run(src),
        "[10, 2, 3, 0, 0, 0]\ndrop cond\nin then\ndrop loop\nbody 0\ndrop loop\nbody 1\ndrop loop\n"
    );
}

/// Values written straight where they go (MIR's moves through temporaries
/// collapsed, before drop elaboration) drop as in Rust: temporaries moved
/// into bindings, fields and tuples; a reassigned binding's old value
/// after the new one is made; drop flags of values moved on one path;
/// what's left of a partly moved struct; and what was built before a
/// panic mid-construction, also into a binding that held a value. A value
/// read through a reference while it's replaced keeps its old fields, and
/// `String::from` builds its copy in place. (rustc prints the same.)
#[test]
fn values_moved_through_temporaries_drop_as_in_rust() {
    let src = r#"use std::panic;

struct D(&'static str);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}

struct S {
    x: D,
    y: D,
}

fn make(n: &'static str) -> D {
    println!("make {}", n);
    D(n)
}
fn boom(n: &'static str) -> D {
    println!("boom {}", n);
    panic!("boom")
}
fn pair(a: &'static str, b: &'static str) -> S {
    S { x: make(a), y: make(b) }
}

#[derive(Clone, Copy, Debug)]
struct P {
    x: i32,
    y: i32,
}
fn swap(p: &P) -> P {
    P { x: p.y, y: p.x }
}

fn temps() {
    let a = make("a");
    let s = S { x: make("x"), y: D("y") };
    let t = (D("t0"), make("t1"));
    let b = {
        let inner = make("inner");
        inner
    };
    println!("end of temps {} {} {} {}", a.0, s.x.0, t.1.0, b.0);
}

fn reassign() {
    let mut x = make("1");
    println!("holds {}", x.0);
    x = make("2");
    let mut s = pair("s1", "s2");
    println!("holds {}", s.x.0);
    s = pair("s3", "s4");
    s.x = make("s5");
    println!("end of reassign {} {}", x.0, s.y.0);
}

fn flags(c: bool) {
    let a = make("flag");
    if c {
        drop(a);
        println!("moved");
    }
    let v = vec![make("v0"), make("v1")];
    let w = if c { v } else { Vec::new() };
    println!("end of flags {} {}", c, w.len());
}

fn partial() {
    let s = pair("px", "py");
    let x = s.x;
    println!("took {}", x.0);
    drop(x);
    println!("end of partial");
}

fn mid_construction() {
    let r = panic::catch_unwind(|| {
        let _s = S { x: make("mx"), y: boom("my") };
    });
    println!("caught {}", r.is_err());
    let r = panic::catch_unwind(|| {
        let a = make("ma");
        let _t = (make("mt"), boom("mu"), make("never"));
        drop(a);
    });
    println!("caught {}", r.is_err());
    let r = panic::catch_unwind(|| {
        let mut x = make("old");
        println!("holds {}", x.0);
        x = boom("new");
        println!("{}", x.0);
    });
    println!("caught {}", r.is_err());
    let r = panic::catch_unwind(|| {
        let v = vec![pair("e0", "e1"), S { x: make("e2"), y: boom("e3") }];
        println!("{}", v.len());
    });
    println!("caught {}", r.is_err());
}

fn aliasing() {
    let mut p = P { x: 1, y: 2 };
    p = swap(&p);
    println!("{:?}", p);
    let r = &p;
    p = P { x: r.y, y: r.x };
    println!("{:?}", p);
    let q = {
        let t = P { x: p.y, y: p.x };
        t
    };
    println!("{:?} {:?}", p, q);
}

fn strings() {
    let e = String::from("");
    let s = String::from("héllo");
    println!("{} {} {} {}", e.len(), e.capacity(), s.len(), s.capacity());
    let mut t = String::from("ab");
    t.push('c');
    println!("{} {}", t, s);
}

fn main() {
    panic::set_hook(Box::new(|_| {}));
    temps();
    reassign();
    flags(true);
    flags(false);
    partial();
    mid_construction();
    aliasing();
    strings();
}
"#;
    assert_eq!(
        printed(src),
        r#"make a
make x
make t1
make inner
end of temps a x t1 inner
drop inner
drop t0
drop t1
drop x
drop y
drop a
make 1
holds 1
make 2
drop 1
make s1
make s2
holds s1
make s3
make s4
drop s1
drop s2
make s5
drop s3
end of reassign 2 s4
drop s5
drop s4
drop 2
make flag
drop flag
moved
make v0
make v1
end of flags true 2
drop v0
drop v1
make flag
make v0
make v1
end of flags false 0
drop v0
drop v1
drop flag
make px
make py
took px
drop px
end of partial
drop py
make mx
boom my
drop mx
caught true
make ma
make mt
boom mu
drop mt
drop ma
caught true
make old
holds old
boom new
drop old
caught true
make e0
make e1
make e2
boom e3
drop e2
drop e0
drop e1
caught true
P { x: 2, y: 1 }
P { x: 1, y: 2 }
P { x: 1, y: 2 } P { x: 2, y: 1 }
0 0 6 6
abc héllo
"#
    );
}

/// A value built straight into its destination (moves.rs's collapse) never
/// overwrites what it's built from: `x = f(&x)` with a result returned in
/// memory, a struct literal read through `r = &x`, `if`/`match`/block
/// results, loop bindings and elements, as rustc prints.
#[test]
fn values_built_in_place_read_their_inputs_first() {
    let src = r#"#[derive(Debug, Clone)]
struct Big { a: u64, b: u64, c: u64, d: u64 }
fn f(p: &Big) -> Big { Big { a: p.d, b: p.c, c: p.b, d: p.a } }
#[derive(Debug, Clone)]
struct Named { name: String, a: u64, b: u64 }
fn g(p: &Named) -> Named { Named { name: format!("{}!", p.name), a: p.b, b: p.a } }
impl std::ops::AddAssign<&Big> for Big {
    fn add_assign(&mut self, o: &Big) { self.a += o.d; self.d += o.a; }
}
fn first() {

    let mut x = Big { a: 1, b: 2, c: 3, d: 4 };
    x = f(&x);
    println!("{:?}", x);
    let r = &x;
    x = Big { a: r.d, b: r.c, c: r.b, d: r.a };
    println!("{:?}", x);
    let r = &x;
    let r2 = r;
    x = f(r2);
    println!("{:?}", x);
    let mut n = Named { name: String::from("n"), a: 1, b: 2 };
    n = g(&n);
    println!("{:?}", n);
    n = h(&n);
    println!("{:?}", n);
    let r = &n;
    n = Named { name: r.name.clone(), a: r.b, b: r.a };
    println!("{:?}", n);
    let mut s = String::from("s");
    s = format!("{}{}", s, s);
    s = s.clone() + &s;
    println!("{}", s);
}

fn h(p: &Named) -> Named {
    Named { name: p.name.clone(), a: p.b + p.a, b: p.a }
}

fn main() {
    first();
    let mut x = Big { a: 1, b: 2, c: 3, d: 4 };
    let c = x.a == 1;
    x = if c { f(&x) } else { Big { a: 0, b: 0, c: 0, d: 0 } };
    println!("{:?}", x);
    x = match x.a { 4 => f(&x), _ => x.clone() };
    println!("{:?}", x);
    x = { let t = f(&x); t };
    println!("{:?}", x);
    let y = x.clone();
    x += &y;
    println!("{:?}", x);
    let mut prev = Big { a: 1, b: 2, c: 3, d: 4 };
    for _ in 0..3 {
        let next = f(&prev);
        prev = Big { a: next.a + prev.a, ..next };
    }
    println!("{:?}", prev);
    let mut n = Named { name: String::from("n"), a: 1, b: 2 };
    for _ in 0..2 {
        n = if c { g(&n) } else { n.clone() };
    }
    println!("{:?}", n);
    let mut v = vec![Big { a: 1, b: 2, c: 3, d: 4 }];
    v[0] = f(&v[0]);
    println!("{:?}", v);
    let mut arr = [Big { a: 1, b: 2, c: 3, d: 4 }, Big { a: 5, b: 6, c: 7, d: 8 }];
    arr[1] = f(&arr[0]);
    arr[0] = f(&arr[0]);
    println!("{:?}", arr);
    let mut t = (Big { a: 1, b: 2, c: 3, d: 4 }, 5u64);
    t.0 = f(&t.0);
    println!("{:?}", t);
}
"#;
    assert_eq!(
        printed(src),
        r#"Big { a: 4, b: 3, c: 2, d: 1 }
Big { a: 1, b: 2, c: 3, d: 4 }
Big { a: 4, b: 3, c: 2, d: 1 }
Named { name: "n!", a: 2, b: 1 }
Named { name: "n!", a: 3, b: 2 }
Named { name: "n!", a: 2, b: 3 }
ssss
Big { a: 4, b: 3, c: 2, d: 1 }
Big { a: 1, b: 2, c: 3, d: 4 }
Big { a: 4, b: 3, c: 2, d: 1 }
Big { a: 5, b: 3, c: 2, d: 5 }
Big { a: 11, b: 3, c: 2, d: 6 }
Named { name: "n!!", a: 1, b: 2 }
[Big { a: 4, b: 3, c: 2, d: 1 }]
[Big { a: 4, b: 3, c: 2, d: 1 }, Big { a: 4, b: 3, c: 2, d: 1 }]
(Big { a: 4, b: 3, c: 2, d: 1 }, 5)
"#
    );
}

/// What's left of an enum moved out of in one variant (`if let`, a `match`
/// arm, a function's parameter) is dropped where the enum is, as in Rust:
/// the variant's other fields, or the whole value when it's in another.
#[test]
fn what_is_left_of_an_enum_moved_out_of_in_part_is_dropped() {
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
enum E { A(D, D), B(D) }
fn main() {
    let e = E::A(D("x"), D("y"));
    if let E::A(a, _) = e { println!("took {}", a.0); }
    println!("end");
}
"#),
        "took x\ndrop x\nend\ndrop y\n"
    );
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
enum E { A(D, D), B(D), C }
fn f(e: E) {
    match e {
        E::A(a, _) => println!("A took {}", a.0),
        E::B(_) => println!("B nothing"),
        E::C => println!("C"),
    }
    println!("f end");
}
fn main() {
    f(E::A(D("a1"), D("a2")));
    f(E::B(D("b1")));
    f(E::C);
    println!("end");
}
"#),
        "A took a1\ndrop a1\nf end\ndrop a2\nB nothing\nf end\ndrop b1\nC\nf end\nend\n"
    );
}

/// The same for an enum in a struct's field and in a box.
#[test]
fn an_enum_in_a_field_or_a_box_moved_out_of_in_part_drops_the_rest() {
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
enum E { A(D, D), B(D) }
struct S { first: D, e: E, last: D }
fn main() {
    let s = S { first: D("first"), e: E::A(D("x"), D("y")), last: D("last") };
    if let E::A(_, b) = s.e { println!("took {}", b.0); }
    println!("mid");
    let t = S { first: D("f2"), e: E::B(D("z")), last: D("l2") };
    if let E::A(_, b) = t.e { println!("took {}", b.0); }
    println!("end");
}
"#),
        "took y\ndrop y\nmid\nend\ndrop f2\ndrop z\ndrop l2\ndrop first\ndrop x\ndrop last\n"
    );
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
enum E { A(D, D), B(D) }
fn main() {
    let b: Box<E> = Box::new(E::A(D("x"), D("y")));
    if let E::A(a, _) = *b { println!("took {}", a.0); }
    println!("mid");
    let c: Box<E> = Box::new(E::B(D("z")));
    match *c { E::A(a, _) => println!("took {}", a.0), E::B(ref d) => println!("saw {}", d.0) }
    println!("end");
}
"#),
        "took x\ndrop x\nmid\nsaw z\nend\ndrop z\ndrop y\n"
    );
}

/// The same for an enum in an enum's variant, `let`-`else`, `Option` and
/// `Result`, and an enum assigned again after a move out of it (what was
/// left is dropped first).
#[test]
fn nested_and_reassigned_enums_moved_out_of_in_part_drop_the_rest() {
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
enum Inner { X(D, D), Y }
enum E { A(Inner, D), B(D) }
fn pick(n: u32) -> E { if n == 0 { E::A(Inner::X(D("ix"), D("iy")), D("a1")) } else if n == 1 { E::A(Inner::Y, D("a2")) } else { E::B(D("b")) } }
fn main() {
    for n in 0..3 {
        let e = pick(n);
        match e {
            E::A(Inner::X(p, _), _) => println!("took {}", p.0),
            E::A(_, q) => println!("took q {}", q.0),
            E::B(_) => println!("B"),
        }
        println!("loop {}", n);
    }
    let e = E::A(Inner::X(D("m"), D("n")), D("o"));
    let E::A(Inner::X(_, n), _) = e else { panic!() };
    println!("got {}", n.0);
    println!("end");
}
"#),
        "took ix\ndrop ix\nloop 0\ndrop iy\ndrop a1\ntook q a2\ndrop a2\nloop 1\nB\nloop 2\ndrop b\ngot n\nend\ndrop n\ndrop m\ndrop o\n"
    );
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
enum E { A(D, D), B { x: D, y: D } }
fn main() {
    let mut e = E::B { x: D("bx"), y: D("by") };
    if let E::B { y, .. } = e { println!("took {}", y.0); }
    e = E::A(D("p"), D("q"));
    if let E::A(_, q) = e { println!("took {}", q.0); }
    println!("end");
    let o: Option<(D, D)> = Some((D("o1"), D("o2")));
    if let Some((a, _)) = o { println!("took {}", a.0); }
    let r: Result<D, (D, D)> = Err((D("r1"), D("r2")));
    match r { Ok(v) => println!("ok {}", v.0), Err((_, b)) => println!("err {}", b.0) }
    println!("end2");
}
"#),
        "took by\ndrop by\ndrop bx\ntook q\ndrop q\nend\ntook o1\ndrop o1\nerr r2\ndrop r2\nend2\ndrop r1\ndrop o2\ndrop p\n"
    );
}

/// Parts of an enum of several variants left after moves in a loop, the
/// enum assigned again each turn, and dropped by a panic's unwinding.
#[test]
fn an_enum_moved_out_of_in_part_in_a_loop_drops_the_rest_when_unwinding() {
    assert_eq!(
        run(r#"
struct D(&'static str);
impl Drop for D { fn drop(&mut self) { println!("drop {}", self.0); } }
enum E { A(D, D), B(D) }
fn g(n: u32) -> E { if n > 0 { E::A(D("x"), D("y")) } else { E::B(D("b")) } }
fn main() {
    let mut e = g(1);
    let mut kept = Vec::new();
    for i in 0..2 {
        if let E::A(a, _) = e { kept.push(a); }
        e = g(i);
    }
    println!("kept {}", kept.len());
    if let E::A(_, y) = e { drop(y); }
    let v: Vec<u32> = Vec::new();
    println!("{}", v[3]);
}
"#),
        "drop y\ndrop b\nkept 1\ndrop y\ndrop x\ndrop x\npanicked at 16:21: index out of bounds: the len is 0 but the index is 3"
    );
}
