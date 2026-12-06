//! Arrays: `[a, b]` and `[x; N]` (with a constant `N`, of any length),
//! indexing with a bounds check, `for` loops, `Vec`'s methods on arrays,
//! patterns, printing, comparing, cloning and dropping.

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
fn arrays() {
    let out = run(r#"
        const SIZE: usize = 2 * 3;

        #[derive(Debug, Clone, Copy, PartialEq)]
        struct Cell { alive: bool, age: u8 }

        fn total(xs: &[i32; 4]) -> i32 {
            let mut t = 0;
            for x in xs {
                t += x;
            }
            t
        }

        pub fn main() {
            let mut a = [3, 1, 4, 1];
            println!("{} {} {}", a[0], a.len(), total(&a));
            a[1] = 10;
            for x in &mut a {
                *x *= 2;
            }
            println!("{a:?}");
            let zeros = [0u8; SIZE];
            println!("{:?} {}", zeros, zeros.len());
            let mut sum = 0;
            for v in [7i64; 100] {
                sum += v;
            }
            println!("{sum}");
            let grid = [[1, 2], [3, 4]];
            println!("{} {:?}", grid[1][0], grid);
            let cells = [Cell { alive: true, age: 3 }; 3];
            println!("{:?}", cells[2]);
            a.sort();
            println!("{a:?} {} {}", a.contains(&8), a.iter().map(|x| x * 10).sum::<i32>());
            let [first, .., last] = a;
            println!("{first} {last}");
            match a {
                [2, second, _, _] => println!("starts with 2, then {second}"),
                _ => println!("other"),
            }
            let b = a;
            println!("{} {}", a == b, [1, 2] < [1, 3]);
            println!("{} {}", a.to_vec().len(), cells.clone() == cells);
            println!("{}", a[7]);
        }
    "#);
    assert_eq!(
        out,
        "3 4 9\n[6, 20, 8, 2]\n[0, 0, 0, 0, 0, 0] 6\n700\n3 [[1, 2], [3, 4]]\n\
         Cell { alive: true, age: 3 }\n[2, 6, 8, 20] true 360\n2 20\n\
         starts with 2, then 6\ntrue true\n4 true\n\
         panicked at 45:28: index out of bounds: the len is 4 but the index is 7"
    );
}

#[test]
fn array_errors() {
    let errors = |src: &str| -> Vec<String> {
        match oxeon_compiler::compile(src) {
            Ok(_) => Vec::new(),
            Err(e) => e.into_iter().map(|d| d.message).collect(),
        }
    };
    assert_eq!(
        errors("pub fn f() { let x: [i32; 3] = [1, 2]; }"),
        ["mismatched types: expected `[i32; 3]`, found `[_; 2]`"]
    );
    assert_eq!(
        errors("pub fn f() { let mut x = [1, 2]; x.push(3); }"),
        ["no method named `push` found for `[_; 2]`"]
    );
    assert_eq!(
        errors("pub fn f(n: usize) { let x = [0; n]; }"),
        ["an array's length must be a number or a constant"]
    );
    assert_eq!(
        errors("pub fn f() { let x = [vec![1]; 2]; }"),
        ["`[value; n]` copies the value, but `Vec<i32>` isn't `Copy`"]
    );
}

/// `[..].into_iter()` gives the elements themselves (Rust 2021), `String`s
/// included, and an array is `IntoIterator` for `extend`.
#[test]
fn array_into_iter() {
    let out = run(r#"
use std::collections::HashSet;
fn main() {
    let a: HashSet<i32> = [1, 2, 3].into_iter().collect();
    let total: i32 = [4, 5].into_iter().map(|x| x * 2).sum();
    let names = [String::from("a"), String::from("b")];
    let joined: Vec<String> = names.into_iter().map(|s| s + "!").collect();
    let mut v = vec![0];
    v.extend([7, 8]);
    println!("{} {} {:?} {:?}", a.len(), total, joined, v);
}
"#);
    assert_eq!(out, "3 18 [\"a!\", \"b!\"] [0, 7, 8]\n");
}

/// Arrays of any length (`[u8; 100_000]`): laid out by a stride, not one
/// field per element; long ones compared, hashed, cloned and printed in
/// loops; a match on one looks only at the elements its arms name. Also
/// Rust, printing what it prints under rustc.
#[test]
fn arrays_of_any_length() {
    let out = run(r#"
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
struct Samples {
    values: [u32; 1_000],
    name: &'static str,
}

fn ramp(step: u32) -> [u32; 70_000] {
    let mut a = [0; 70_000];
    a[69_999] = step * 69_999;
    a
}

fn kind(a: &[u8; 100_000]) -> &'static str {
    match a {
        [0, ..] => "starts with 0",
        [_, .., 0] => "ends with 0",
        [_, ..] => "other",
    }
}

fn main() {
    let mut a = [1u8; 100_000];
    a[0] = 0;
    a[99_999] = 7;
    let b = a;
    println!("{} {} {}", a.len(), a == b, a[99_999]);
    let [first, second, .., last] = a;
    println!("{first} {second} {last} {}", kind(&a));
    a[0] = 5;
    a[99_999] = 0;
    println!("{}", kind(&a));
    let r = ramp(3);
    println!("{} {}", r[69_999], r.len());
    println!("{}", [(); 100_000].len());

    let mut x = [2u16; 1_000];
    let y = x;
    x[999] = 3;
    println!("{} {} {} {}", x == y, x != y, x < y, y < x);
    let mut seen = HashSet::new();
    seen.insert(y);
    println!("{} {}", seen.contains(&y), seen.contains(&x));
    let s = Samples { values: [7; 1_000], name: "s" };
    let mut t = s.clone();
    println!("{}", s == t);
    t.values[999] = 8;
    println!("{} {}", s == t, s.name);
    println!("{:?}", [7u16; 20]);
    let text = format!("{:?}", [3u32; 300]);
    println!("{} {}", text.len(), &text[..9]);
    println!("{:?}", [[0u8; 2]; 17]);
}
"#);
    assert_eq!(
        out,
        "100000 true 7\n\
         0 1 7 starts with 0\n\
         ends with 0\n\
         209997 70000\n\
         100000\n\
         false true false true\n\
         true false\n\
         true\n\
         false s\n\
         [7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7]\n\
         900 [3, 3, 3,\n\
         [[0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [0, 0]]\n"
    );
}

/// `let a = [x; N]` is filled where it is: a 1 MB array fits the 1 MiB
/// stack (a copy made first wouldn't).
#[test]
fn long_array_filled_in_place() {
    let out = run(r#"
fn megabyte(at: usize) -> u8 {
    let a = [9u8; 1_000_000];
    a[at]
}
fn main() {
    println!("{}", megabyte(999_999));
}
"#);
    assert_eq!(out, "9\n");
}

/// An array's elements are dropped with it, once: not when they're moved
/// out (destructured, `for x in arr`, `into_iter`, passed by value), and
/// what a pattern leaves is dropped at the scope's end. As rustc prints.
#[test]
fn array_elements_dropped() {
    let out = run(r#"
struct Loud(&'static str);
impl Drop for Loud {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
struct Holder {
    items: [Loud; 2],
}
fn take(a: [Loud; 2]) -> usize {
    a.len()
}
fn make() -> [Loud; 2] {
    [Loud("m0"), Loud("m1")]
}
fn main() {
    {
        let [a, b] = [Loud("a"), Loud("b")];
        println!("destructured {} {}", a.0, b.0);
    }
    {
        let arr = [Loud("p0"), Loud("p1"), Loud("p2")];
        let [first, ..] = arr;
        println!("partial {}", first.0);
    }
    {
        let arr = [Loud("f0"), Loud("f1")];
        for x in arr {
            println!("loop {}", x.0);
        }
        println!("after loop");
    }
    {
        let arr = [Loud("i0"), Loud("i1")];
        let v: Vec<Loud> = arr.into_iter().collect();
        println!("collected {}", v.len());
    }
    {
        let arr = [Loud("t0"), Loud("t1")];
        println!("took {}", take(arr));
    }
    {
        let h = Holder { items: [Loud("h0"), Loud("h1")] };
        println!("holder {}", h.items[1].0);
    }
    {
        let m = make();
        match m {
            [x, _] => println!("matched {}", x.0),
        }
        println!("after match");
    }
    {
        let mut arr = [Loud("r0"), Loud("r1")];
        arr[0] = Loud("r2");
        println!("replaced");
    }
    {
        let many = [Loud("n0"), Loud("n1"), Loud("n2"), Loud("n3"), Loud("n4"), Loud("n5"), Loud("n6"), Loud("n7"), Loud("n8"), Loud("n9"), Loud("n10"), Loud("n11"), Loud("n12"), Loud("n13"), Loud("n14"), Loud("n15"), Loud("n16"), Loud("n17"), Loud("n18"), Loud("n19")];
        println!("many {} {}", many.len(), many[19].0);
    }
    println!("end");
}
"#);
    assert_eq!(
        out,
        "destructured a b\n\
         drop b\n\
         drop a\n\
         partial p0\n\
         drop p0\n\
         drop p1\n\
         drop p2\n\
         loop f0\n\
         drop f0\n\
         loop f1\n\
         drop f1\n\
         after loop\n\
         collected 2\n\
         drop i0\n\
         drop i1\n\
         drop t0\n\
         drop t1\n\
         took 2\n\
         holder h1\n\
         drop h0\n\
         drop h1\n\
         matched m0\n\
         drop m0\n\
         after match\n\
         drop m1\n\
         drop r0\n\
         replaced\n\
         drop r2\n\
         drop r1\n\
         many 20 n19\n\
         drop n0\n\
         drop n1\n\
         drop n2\n\
         drop n3\n\
         drop n4\n\
         drop n5\n\
         drop n6\n\
         drop n7\n\
         drop n8\n\
         drop n9\n\
         drop n10\n\
         drop n11\n\
         drop n12\n\
         drop n13\n\
         drop n14\n\
         drop n15\n\
         drop n16\n\
         drop n17\n\
         drop n18\n\
         drop n19\n\
         end\n"
    );
}

/// The witness for a long array names only its ends, as rustc's does.
#[test]
fn long_array_exhaustiveness() {
    let errors = |src: &str| -> Vec<String> {
        match oxeon_compiler::compile(src) {
            Ok(_) => Vec::new(),
            Err(e) => e.into_iter().map(|d| d.message).collect(),
        }
    };
    assert_eq!(
        errors("pub fn f(a: [u8; 100_000]) -> u8 { match a { [0, .., 9] => 1, [1, ..] => 2 } }"),
        ["non-exhaustive patterns: `[2..=u8::MAX, ..]` not covered"]
    );
}

/// `Default` for arrays (`[T; N]`, nested, long, by `<[T; N] as Default>`
/// too), `[CONST; N]` of a type that isn't `Copy` (each element the
/// constant made again), and `cmp`/`partial_cmp` on arrays. None of them
/// compiled. Also Rust, printing what rustc's build prints.
#[test]
fn array_defaults_constants_and_ordering() {
    let out = run(r#"
const EMPTY: String = String::new();
const NONE: Option<Vec<u8>> = None;

#[derive(Debug, Default, Clone, PartialEq)]
struct Cell {
    n: u8,
    tag: String,
}

fn main() {
    let a: [u8; 4] = Default::default();
    let s: [String; 3] = Default::default();
    let b = <[bool; 2] as Default>::default();
    let nested: [[u16; 2]; 3] = Default::default();
    let cells: [Cell; 20] = Default::default();
    println!("{:?} {:?} {:?} {:?} {}", a, s, b, nested, cells[19] == Cell::default());
    let mut names = [EMPTY; 3];
    names[1].push_str("bee");
    names[2] = String::from("sea");
    let mut lists = [NONE; 18];
    lists[0] = Some(vec![1]);
    lists[17].get_or_insert_with(Vec::new).push(9);
    println!("{:?} {:?} {:?} {}", names, lists[0], lists[17], lists[5].is_none());
    let x = [1, 2, 3];
    let y = [1, 3, 0];
    println!("{:?} {:?} {:?}", x.cmp(&y), y.partial_cmp(&x), x.cmp(&x));
}
"#);
    assert_eq!(
        out,
        "[0, 0, 0, 0] [\"\", \"\", \"\"] [false, false] [[0, 0], [0, 0], [0, 0]] true\n[\"\", \"bee\", \"sea\"] Some([1]) Some([9]) true\nLess Some(Greater) Equal\n"
    );
}

/// `std::array::from_fn` (its length from where the array goes), and
/// arrays' own `map`, `each_ref` and `each_mut`, as Rust's.
#[test]
fn array_from_fn_map_and_each_ref() {
    let out = run(r#"
use std::array;
#[derive(Debug, Clone, PartialEq)]
struct P { name: String, n: u32 }
fn squares() -> [u64; 6] { array::from_fn(|i| (i * i) as u64) }
fn total(a: [u32; 3]) -> u32 { a.iter().sum() }
pub fn main() {
    let a: [u32; 5] = std::array::from_fn(|i| i as u32 * 10);
    let b = a.map(|x| x + 1);
    let s = b.map(|x| x.to_string());
    let lens = s.clone().map(|t| t.len());
    let base = 100;
    let c: [i64; 4] = core::array::from_fn(|i| base + i as i64);
    let names = ["ann", "bo", "cy"].map(String::from);
    let ps = names.clone().map(|name| P { n: name.len() as u32, name });
    let r = ps.each_ref();
    let longest = r.iter().map(|p| p.n).max();
    let mut m = [1, 2, 3];
    for x in m.each_mut() { *x *= 7; }
    let t = total(array::from_fn(|i| i as u32 + 1));
    let big: [u8; 10_000] = array::from_fn(|i| (i % 251) as u8);
    let bsum: u64 = big.map(|x| x as u64).iter().sum();
    let mut count = 0;
    let counted: [usize; 3] = array::from_fn(|_| { count += 1; count });
    println!("{:?} {:?} {:?} {:?} {:?}", a, b, s, lens, c);
    println!("{:?} {:?} {:?} {:?} {} {:?}", names, ps[2], longest, m, t, squares());
    println!("{} {:?} {}", bsum, counted, count);
}
"#);
    assert_eq!(
        out,
        "[0, 10, 20, 30, 40] [1, 11, 21, 31, 41] [\"1\", \"11\", \"21\", \"31\", \"41\"] [1, 2, 2, 2, 2] [100, 101, 102, 103]\n\
         [\"ann\", \"bo\", \"cy\"] P { name: \"cy\", n: 2 } Some(3) [7, 14, 21] 6 [0, 1, 4, 9, 16, 25]\n\
         1245780 [1, 2, 3] 3\n"
    );
    // Generic element types; `map` moves each element out of the array it
    // takes, which is dropped as it goes.
    let out = run(r#"
use std::ops::Add;
fn double<T: Copy + Add<Output = T>>(a: [T; 3]) -> [T; 3] { a.map(|x| x + x) }
fn firsts<T: Clone>(a: &[Vec<T>; 2]) -> [T; 2] { a.each_ref().map(|v| v[0].clone()) }
struct Noisy(u32);
impl Drop for Noisy { fn drop(&mut self) { println!("drop {}", self.0); } }
pub fn main() {
    println!("{:?} {:?}", double([1, 2, 3]), double([0.5, 1.5, 2.0]));
    println!("{:?}", firsts(&[vec!["a".to_string()], vec!["b".to_string()]]));
    let ns = [Noisy(1), Noisy(2)];
    let ms = ns.map(|n| Noisy(n.0 * 10));
    println!("mapped");
    let total: u32 = ms.each_ref().map(|n| n.0).iter().sum();
    println!("{}", total);
}
"#);
    assert_eq!(
        out,
        "[2, 4, 6] [1.0, 3.0, 4.0]\n[\"a\", \"b\"]\ndrop 1\ndrop 2\nmapped\n30\ndrop 10\ndrop 20\n"
    );
}

/// `from_fn` needs the array's length from where it goes, as in Rust.
#[test]
fn array_from_fn_needs_its_length() {
    let errors: Vec<String> = oxeon_compiler::compile(
        "pub fn main() { let a = std::array::from_fn(|i| i); println!(\"{:?}\", a); }",
    )
    .err()
    .expect("an error")
    .into_iter()
    .map(|d| d.message)
    .collect();
    assert_eq!(errors, ["type annotations needed for `[_; _]`"]);
}

/// Arrays as `IntoIterator` by value and by reference, of any length:
/// `.flatten()` over arrays of arrays and `.flat_map` to arrays. Elements
/// moved out are dropped once, by whoever has them.
#[test]
fn arrays_flattened() {
    let out = run(r#"
struct Noisy(u32);
impl Drop for Noisy { fn drop(&mut self) { println!("drop {}", self.0); } }
fn total<I: IntoIterator<Item = u32>>(i: I) -> u32 { i.into_iter().sum() }
pub fn main() {
    let v: Vec<i32> = [[1, 2], [3, 4]].into_iter().flatten().collect();
    println!("{:?}", v);
    let grid = [[1u8, 2, 3], [4, 5, 6]];
    let s: u32 = grid.iter().flatten().map(|&x| x as u32).sum();
    println!("{}", s);
    let w: Vec<i32> = vec![[1, 2], [3, 4]].into_iter().flatten().collect();
    let f: Vec<i32> = vec![1, 2].into_iter().flat_map(|x| [x, x * 10]).collect();
    println!("{:?} {:?}", w, f);
    let mut g = [[1, 2], [3, 4]];
    for x in g.iter_mut().flatten() { *x *= 10; }
    println!("{:?}", g);
    println!("{}", total([[1u32, 2], [3, 4]].into_iter().flatten()));
    let empty: Vec<u8> = [[0u8; 0]; 3].into_iter().flatten().collect();
    let units: Vec<()> = [[(), ()], [(), ()]].into_iter().flatten().collect();
    println!("{:?} {}", empty, units.len());
    let noisy = [[Noisy(1), Noisy(2)], [Noisy(3), Noisy(4)]];
    let kept: Vec<Noisy> = noisy.into_iter().flatten().take(3).collect();
    println!("kept {}", kept.len());
}
"#);
    assert_eq!(
        out,
        "[1, 2, 3, 4]\n21\n[1, 2, 3, 4] [1, 10, 2, 20]\n[[10, 20], [30, 40]]\n10\n[] 4\n\
         drop 4\nkept 3\ndrop 1\ndrop 2\ndrop 3\n"
    );
}

/// `[T; _]` in a `let`'s type: the length is the value's.
#[test]
fn array_length_inferred() {
    let out = run(r#"
pub fn main() {
    let a: [i32; _] = [1, 2, 3];
    let g: [[u8; _]; _] = [[1, 2], [3, 4], [5, 6]];
    let v: Vec<[u8; _]> = vec![[7, 8, 9]];
    let r: &[char; _] = &['x', 'y'];
    println!("{:?} {} {:?} {} {:?} {}", a, a.len(), g, g.len(), v, r.len());
}
"#);
    assert_eq!(
        out,
        "[1, 2, 3] 3 [[1, 2], [3, 4], [5, 6]] 3 [[7, 8, 9]] 2\n"
    );
}
