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
