//! `Vec` and slice methods (`drain`, `split_off`, `resize`, `fill`,
//! `rotate_*`, `retain_mut`, `chunks_exact`, `starts_with`, `repeat`,
//! `concat`, `join`, ...), ranges as values (`..2`, `1..`, `..`), and trait
//! impls for references (`impl Concat for &str`). Each program is also
//! Rust, and prints what it prints under rustc.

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
fn vec_methods() {
    let out = run(r#"
fn main() {
    let mut v = vec![1, 2, 3, 4, 5];
    let d: Vec<i32> = v.drain(..2).collect();
    let e: Vec<i32> = v.drain(1..).collect();
    println!("{:?} {:?} {:?}", d, e, v);
    let mut w = vec![1, 2, 3, 4, 5, 6];
    let x: Vec<i32> = w.drain(1..=2).collect();
    let all: Vec<i32> = w.drain(..).collect();
    println!("{:?} {:?} {:?}", x, all, w);
    let mut a = vec![1, 2, 3];
    let b = a.split_off(1);
    a.resize(4, 9);
    a.extend_from_slice(&[7, 8]);
    println!("{:?} {:?}", a, b);
    let mut r = vec![1, 2, 3, 4, 5];
    r.rotate_left(2);
    let mut q = r.clone();
    q.rotate_right(1);
    println!("{:?} {:?}", r, q);
    let mut f = vec![0; 3];
    f.fill(7);
    let mut n = 0;
    let mut g = vec![0; 3];
    g.fill_with(|| { n += 1; n });
    println!("{:?} {:?}", f, g);
    let mut m = vec![1, 2, 3, 4];
    m.retain_mut(|x| { *x *= 10; *x > 15 });
    println!("{:?} {}", m, vec![1, 2, 3, 4, 5].chunks_exact(2).count());
    let s = vec![1, 2, 3];
    println!("{} {} {} {:?}", s.starts_with(&[1, 2]), s.ends_with(&[3]), s.starts_with(&[2]), s.repeat(2));
    let mut k = vec![10, 11, 20, 21, 30];
    k.dedup_by_key(|x| *x / 10);
    println!("{:?} {:?} {:?}", k, s.split_first(), s.split_last());
    let mut c = vec![0, 0, 0];
    c.copy_from_slice(&[4, 5, 6]);
    let sorted = vec![1, 3, 5, 7];
    println!("{:?} {:?} {:?} {:?}", c, sorted.binary_search_by(|x| x.cmp(&5)), sorted.binary_search_by_key(&4, |x| *x), {let mut z = vec![1,2,3]; z.resize_with(5, || 0); z});
}
"#);
    assert_eq!(
        out,
        "[1, 2] [4, 5] [3]\n[2, 3] [1, 4, 5, 6] []\n[1, 9, 9, 9, 7, 8] [2, 3]\n[3, 4, 5, 1, 2] [2, 3, 4, 5, 1]\n[7, 7, 7] [1, 2, 3]\n[20, 30, 40] 2\ntrue true false [1, 2, 3, 1, 2, 3]\n[10, 20, 30] Some((1, [2, 3])) Some((3, [1, 2]))\n[4, 5, 6] Ok(2) Err(2) [1, 2, 3, 0, 0]\n"
    );
}

#[test]
fn concat_and_join() {
    let out = run(r#"
fn main() {
    let words = vec!["a", "b", "c"];
    let owned = vec![String::from("x"), String::from("y")];
    let lists = vec![vec![1], vec![2, 3], vec![]];
    println!("{} {} {} {}", words.join(", "), owned.join("-"), words.concat(), owned.concat());
    let empty: Vec<&str> = Vec::new();
    println!("{:?} {:?}", lists.concat(), empty.join(","));
}
"#);
    assert_eq!(out, "a, b, c x-y abc xy\n[1, 2, 3] \"\"\n");
}

#[test]
fn ranges_as_values_and_impls_for_references() {
    let out = run(r#"
use std::ops::RangeBounds;

fn takes<R: RangeBounds<usize>>(v: &mut Vec<i32>, r: R) -> Vec<i32> {
    v.drain(r).collect()
}

trait Shout {
    fn shout(&self) -> String;
}

impl<'a> Shout for &'a str {
    fn shout(&self) -> String {
        let mut s = self.to_string();
        s.push('!');
        s
    }
}

fn main() {
    let mut v = vec![1, 2, 3, 4, 5];
    let a = takes(&mut v, ..=1);
    let b = takes(&mut v, 1..);
    println!("{:?} {:?} {:?}", a, b, v);
    let e = Vec::<i32>::new();
    println!("{} {}", e.len(), "hi".shout());
}
"#);
    assert_eq!(out, "[1, 2] [4, 5] [3]\n0 hi!\n");
}

/// A method of an impl on a reference gets a reference to that reference
/// as its `&self`, called directly, by value or through a generic
/// parameter (`T = &String`). It used to get the reference itself, and read
/// the wrong memory.
#[test]
fn methods_of_impls_on_references_get_their_self() {
    let out = run(r#"
trait Q {
    fn q(&self) -> i32;
    fn v(self) -> i32;
}
impl<'a> Q for &'a i32 {
    fn q(&self) -> i32 { **self }
    fn v(self) -> i32 { *self }
}
trait L {
    fn l(&self) -> usize;
}
impl<'a> L for &'a String {
    fn l(&self) -> usize { self.as_str().len() }
}
impl<'a> L for &'a Vec<i32> {
    fn l(&self) -> usize { self.len() }
}
struct W { n: i32 }
impl<'a> Q for &'a W {
    fn q(&self) -> i32 { self.n }
    fn v(self) -> i32 { self.n }
}
fn take<T: Q>(t: T) -> i32 { t.q() + t.v() }
fn take_ref<T: Q>(t: &T) -> i32 { t.q() }
fn len<T: L>(t: T) -> usize { t.l() }

fn main() {
    let x: i32 = 7;
    let s = "hello".to_string();
    let v = vec![1, 2, 3];
    let w = W { n: 9 };
    let r = &x;
    println!("{} {} {} {} {}", r.q(), r.v(), (&s).l(), (&v).l(), (&w).q());
    println!("{} {} {} {}", take(&x), take_ref(&&x), take(&w), len(&s));
}
"#);
    assert_eq!(out, "7 7 5 3 9\n14 7 18 5\n");
}

#[test]
fn drain_checks_its_range_as_rust_does() {
    let out = run(r#"
fn main() {
    let mut v = vec![1, 2, 3];
    let _ = v.drain(2..5);
}
"#);
    assert!(
        out.contains("range end index 5 out of range for slice of length 3"),
        "{out}"
    );
}

/// A method's `where` bound on its impl's parameter (`concat`'s `T:
/// Concat`) isn't asked of calls of the impl's other methods.
#[test]
fn a_methods_where_bound_stays_with_it() {
    let out = run(r#"
fn main() {
    let v = Vec::<i32>::new();
    let w: Vec<f64> = vec![2.0, 1.0];
    println!("{} {}", v.len(), w.contains(&1.0));
}
"#);
    assert_eq!(out, "0 true\n");
}

/// An index is read, whatever is done with the place it picks: in
/// `v[w[0]] = x`, `w` is only read (it needn't be `mut`, and may be behind
/// a `&`).
#[test]
fn indexes_are_read_when_assigning() {
    let out = run(r#"fn main() {
    let w = vec![1usize, 0];
    let mut v = vec![10, 20];
    v[w[0]] = 1;
    let r = &w;
    v[r[1]] += 5;
    let s: &[usize] = &w;
    v[s[0]] *= 3;
    let mut a = [0u8; 3];
    a[w[0] + 1] = 7;
    let mut grid = vec![vec![0, 0], vec![0, 0]];
    grid[w[1]][w[0]] = 9;
    println!("{:?} {:?} {:?} {:?}", v, w, a, grid);
}
"#);
    assert_eq!(out, "[15, 3] [1, 0] [0, 0, 7] [[0, 9], [0, 0]]\n");
}

/// What `main` prints, with `fuel` (roughly, instructions) for it, and the
/// fuel it used.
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

/// `resize`, `fill` and `vec![value; n]` of `Copy` elements copy bytes
/// (`memory.fill`, and `memory.copy`s that double), not an element at a
/// time: about 20 MB, charged a fuel for each 16 bytes, in three million
/// fuel (an element at a time took 400 million). Elements of other types
/// are still cloned, as in Rust.
#[test]
fn copy_elements_are_spread_in_bulk() {
    let src = r#"#[derive(Clone, Copy, Debug, PartialEq)]
struct P {
    x: i16,
    y: u8,
}

fn main() {
    let mut a: Vec<u8> = vec![1, 2];
    a.resize(2_000_000, 7);
    let mut b: Vec<u32> = Vec::new();
    b.resize(1_000_001, 0xDEAD_BEEF);
    let mut c = vec![P { x: -1, y: 2 }; 3];
    c.resize(500_000, P { x: 300, y: 9 });
    let mut d = vec![[1u8, 2, 3]; 700_001];
    d.fill([4, 5, 6]);
    let e = vec![(1.5f64, 'z'); 300_000];
    let mut f = vec![(); 5];
    f.resize(1_000_000, ());
    let mut g: Vec<u64> = Vec::new();
    g.fill(3);
    g.resize(1, 8);
    println!("{} {} {} {} {}", a.len(), a[0], a[1], a[2], a[1_999_999]);
    println!("{} {:x} {:x}", b.len(), b[0], b[1_000_000]);
    println!("{:?} {:?} {:?}", c[2], c[3], c[499_999]);
    println!("{:?} {:?} {}", d[0], d[700_000], d.len());
    println!("{:?} {} {} {:?}", e[299_999], e.len(), f.len(), g);
    b.fill(1);
    a.resize(3, 0);
    println!("{:?} {} {}", a, b[0], b[1_000_000]);
    let mut s = vec![String::from("x"); 2];
    s.resize(4, String::from("y"));
    s.fill(String::from("z"));
    println!("{:?}", s);
}
"#;
    let (out, used) = run_with_fuel(src, 3_000_000);
    // The bytes are charged: about 20 MB, a fuel for each 16.
    assert!(used > 1_250_000, "{used}");
    assert_eq!(
        out,
        "2000000 1 2 7 7\n1000001 deadbeef deadbeef\n\
         P { x: -1, y: 2 } P { x: 300, y: 9 } P { x: 300, y: 9 }\n\
         [4, 5, 6] [4, 5, 6] 700001\n(1.5, 'z') 300000 1000000 [8]\n\
         [1, 2, 7] 1 1\n[\"z\", \"z\", \"z\", \"z\"]\n"
    );
}

/// `split_at_mut` on a `Vec`, a `&mut [T]` and an array: two parts that
/// don't overlap, each to change.
#[test]
fn split_at_mut_gives_two_parts_to_change() {
    let src = r#"fn bump(part: &mut [i32]) {
    for x in part.iter_mut() {
        *x += 100;
    }
}

fn main() {
    let mut v = vec![1, 2, 3, 4, 5];
    let (a, b) = v.split_at_mut(2);
    a[0] = 10;
    b[0] = 30;
    a.swap(0, 1);
    println!("{:?} {:?}", a, b);
    bump(b);
    println!("{:?}", v);
    let s: &mut [i32] = &mut v[1..];
    let (left, right) = s.split_at_mut(3);
    left[2] += right[0];
    println!("{:?} {:?}", left, right);
    let mut arr = [1u8, 2, 3];
    let (x, y) = arr.split_at_mut(1);
    x[0] = y[1];
    println!("{:?}", arr);
}
"#;
    assert_eq!(
        run(src),
        "[2, 10] [30, 4, 5]\n[2, 10, 130, 104, 105]\n[10, 130, 209] [105]\n[3, 2, 3]\n"
    );
}

/// `clone`, `to_vec` and `extend_from_slice` copy `Copy` elements all at
/// once, and clone the others one by one; both as Rust's do.
#[test]
fn clone_and_extend_copy_in_bulk() {
    assert_eq!(
        run(r#"#[derive(Debug, Clone, Copy, PartialEq)]
struct P { x: f32, y: u8 }

fn main() {
    let a: Vec<u16> = vec![1, 2, 3];
    let mut b = a.clone();
    b.push(4);
    b.extend_from_slice(&a[1..]);
    b.extend_from_slice(&[]);
    println!("{:?} {:?} {}", a, b, b.capacity() >= b.len());
    let ps = vec![P { x: 1.5, y: 2 }, P { x: -0.5, y: 9 }];
    let mut qs = ps.to_vec();
    qs[0].y = 7;
    qs.extend_from_slice(&ps);
    println!("{:?} {:?}", ps, qs);
    let names = vec![String::from("a"), String::from("bc")];
    let mut more = names.clone();
    more.extend_from_slice(&names[..1]);
    more[0].push('!');
    println!("{:?} {:?}", names, more);
    let empty: Vec<(u8, char)> = Vec::new();
    let e2 = empty.clone();
    let s = String::from("héllo");
    let mut t = s.clone();
    t.push_str(" wörld");
    println!("{} {} {} {}", e2.len(), s, t, [1u64, 2].to_vec().len());
    let tuples = vec![(1u8, 'x'), (2, 'y')];
    let mut grown: Vec<(u8, char)> = Vec::with_capacity(1);
    for _ in 0..3 {
        grown.extend_from_slice(&tuples);
    }
    println!("{:?}", grown);
}
"#),
        r#"[1, 2, 3] [1, 2, 3, 4, 2, 3] true
[P { x: 1.5, y: 2 }, P { x: -0.5, y: 9 }] [P { x: 1.5, y: 7 }, P { x: -0.5, y: 9 }, P { x: 1.5, y: 2 }, P { x: -0.5, y: 9 }]
["a", "bc"] ["a!", "bc", "a"]
0 héllo héllo wörld 2
[(1, 'x'), (2, 'y'), (1, 'x'), (2, 'y'), (1, 'x'), (2, 'y')]
"#
    );
}

/// `Vec::from` an array (its elements moved, dropped once), a slice (cloned),
/// `&str` or `String` (the bytes), and `array.into()`.
#[test]
fn vec_from_arrays_slices_and_text() {
    assert_eq!(
        run(r#"struct Loud(u8);
impl Drop for Loud {
    fn drop(&mut self) { println!("drop {}", self.0); }
}

fn main() {
    let a = Vec::from([1, 2, 3]);
    let s: &[u8] = &[4, 5];
    let b = Vec::from(s);
    let c: Vec<u8> = Vec::from("hi");
    let d: Vec<i32> = [7, 8].into();
    let e = Vec::from(String::from("xy"));
    let f: Vec<char> = Vec::from(&['a', 'b'][..]);
    println!("{:?} {:?} {:?} {:?} {:?} {:?}", a, b, c, d, e, f);
    let names = Vec::from([String::from("ann"), String::from("bo")]);
    let mut more: Vec<String> = [String::from("cy")].into();
    more.extend(names);
    println!("{:?}", more);
    let louds = Vec::from([Loud(1), Loud(2)]);
    println!("{}", louds.len());
    drop(louds);
    let words = ["x", "yz"];
    let w = Vec::from(words);
    println!("{:?} {:?}", w, words);
    println!("end");
}
"#),
        r#"[1, 2, 3] [4, 5] [104, 105] [7, 8] [120, 121] ['a', 'b']
["cy", "ann", "bo"]
2
drop 1
drop 2
["x", "yz"] ["x", "yz"]
end
"#
    );
}

/// `sort_by_cached_key`, `partition_point`, `select_nth_unstable`,
/// `dedup_by`, `is_sorted` (false with a NaN, as Rust's, the iterator's
/// too) and `is_sorted_by_key`, `rchunks`, `chunk_by` and `split`, on
/// lists, arrays and slices.
#[test]
fn more_slice_methods() {
    let src = r#"pub fn main() {
    let mut words = vec!["banana", "Apple", "cherry", "apple", "Banana"];
    words.sort_by_cached_key(|w| w.to_lowercase());
    println!("{:?}", words);
    let mut owned: Vec<String> = vec!["bb".into(), "a".into(), "ccc".into(), "dd".into()];
    owned.sort_by_cached_key(|s| s.len());
    println!("{:?}", owned);
    let v = [1, 2, 3, 3, 5, 6, 7];
    println!("{} {} {}", v.partition_point(|&x| x < 5), v.partition_point(|_| true), [0u8; 0].partition_point(|_| false));
    let mut w = vec![5, 1, 4, 2, 3];
    let (lo, mid, hi) = w.select_nth_unstable(2);
    println!("{} {} {}", lo.iter().all(|x| x <= mid), *mid, hi.iter().all(|x| x >= mid));
    let mut d = vec!["foo".to_string(), "FOO".into(), "bar".into(), "Bar".into(), "baz".into()];
    d.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    println!("{:?}", d);
    println!("{} {} {} {}", [1, 2, 2, 9].is_sorted(), vec![3, 1].is_sorted(), ["aa", "b", "cccc"].is_sorted_by_key(|s| s.len()), [1.0, f64::NAN].is_sorted());
    println!("{} {}", [1.0, f64::NAN].iter().is_sorted(), [1, 2, 2].iter().is_sorted());
    let r: Vec<&[i32]> = [1, 2, 3, 4, 5].rchunks(2).collect();
    let g: Vec<&[i32]> = [1, 1, 2, 3, 3, 3, 1].chunk_by(|a, b| a == b).collect();
    let up: Vec<&[i32]> = [1, 2, 3, 2, 5, 1].chunk_by(|a, b| a < b).collect();
    println!("{:?} {:?} {:?}", r, g, up);
    let parts: Vec<&[i32]> = [10, 0, 20, 30, 0, 0, 40].split(|x| *x == 0).collect();
    let empty: Vec<&[i32]> = [0].split(|x| *x == 0).collect();
    let sl: &[i32] = &[7, 8, 9];
    println!("{:?} {:?} {}", parts, empty, sl.partition_point(|&x| x < 9));
}
"#;
    assert_eq!(
        run(src),
        "[\"Apple\", \"apple\", \"banana\", \"Banana\", \"cherry\"]\n[\"a\", \"bb\", \"dd\", \"ccc\"]\n4 7 0\ntrue 3 true\n[\"foo\", \"bar\", \"baz\"]\ntrue false false false\nfalse true\n[[4, 5], [2, 3], [1]] [[1, 1], [2], [3, 3, 3], [1]] [[1, 2, 3], [2, 5], [1]]\n[[10], [20, 30], [], [40]] [[], []] 2\n"
    );
}

/// `chunks_exact(n).remainder()`: what's left after the whole pieces,
/// and `std::slice::ChunksExact` as a type.
#[test]
fn chunks_exact_remainder() {
    let src = r#"pub fn main() { let data = [1, 2, 3, 4, 5, 6, 7]; let chunks = data.chunks_exact(3); let rem = chunks.remainder().to_vec(); let sums: Vec<i32> = chunks.map(|c| c.iter().sum()).collect(); let e: std::slice::ChunksExact<u8> = [1u8, 2].chunks_exact(2); println!("{:?} {:?} {:?} {:?}", sums, rem, e.remainder(), [0u8; 0].chunks_exact(4).remainder()); }
"#;
    assert_eq!(run(src), "[6, 15] [7] [] []\n");
}

/// `chunks_mut`, `split_first_mut` and `split_last_mut`: pieces to change.
#[test]
fn chunks_mut_and_split_first_last_mut() {
    let src = r#"fn main() {
    let mut v = [1, 2, 3, 4, 5];
    for c in v.chunks_mut(2) {
        c[0] *= 10;
    }
    println!("{:?}", v);
    if let Some((first, rest)) = v.split_first_mut() {
        *first += 1;
        rest[0] += 2;
    }
    if let Some((last, rest)) = v.split_last_mut() {
        *last += 3;
        rest[0] += 4;
    }
    println!("{:?}", v);
    let mut e: [i32; 0] = [];
    println!("{:?}", e.split_first_mut().is_none());
}
"#;
    assert_eq!(run(src), "[10, 2, 30, 4, 50]\n[15, 4, 30, 4, 53]\ntrue\n");
}

/// `vec![&s]` where a `Vec<&str>` is expected (`s` a `String`), and
/// `vec![&mut a]` as a `Vec<&mut [u8]>`: each element coerces.
#[test]
fn vec_macro_elements_coerce_to_str_and_slices() {
    let src = r#"struct S<'a> { v: Vec<&'a str> }
fn take(v: Vec<&str>) -> usize { v.len() }
fn main() {
    let t = String::from("q");
    let v: Vec<&str> = vec![&t];
    let mut a = [0u8; 4];
    let w: Vec<&mut [u8]> = vec![&mut a];
    let s = S { v: vec![&t, "r"] };
    println!("{:?} {} {:?} {}", v, w.len(), s.v, take(vec![&t]));
}
"#;
    assert_eq!(run(src), "[\"q\"] 1 [\"q\", \"r\"] 1\n");
}
