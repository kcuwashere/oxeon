//! Iterator adapters and consumers (`flat_map`, `flatten`, `scan`,
//! `map_while`, `fuse`, `reduce`, `find_map`, `partition`, `is_sorted`),
//! `std::iter`'s constructors, `Vec::iter_mut()` as an iterator, and
//! ranges' `contains`, `is_empty`, `start` and `end`.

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
fn adapters_and_consumers() {
    let out = run(r#"
fn main() {
    let fm: Vec<u32> = (1..4u32).flat_map(|n| 0..n).collect();
    let fl: Vec<i32> = vec![1..3, 5..7].into_iter().flatten().collect();
    let sc: Vec<i32> = (1..5).scan(0, |acc, x| { *acc += x; Some(*acc) }).collect();
    let mw: Vec<i32> = (1..10).map_while(|x| if x < 4 { Some(x * 10) } else { None }).collect();
    let fu: Vec<i32> = (1..4).fuse().collect();
    println!("{fm:?} {fl:?} {sc:?} {mw:?} {fu:?}");
    let r = (1..5).reduce(|a, b| a * b);
    let none = (0..0).reduce(|a: i32, b| a + b);
    let fmap = (1..10).find_map(|x| if x * x > 20 { Some(x) } else { None });
    let (even, odd): (Vec<i32>, Vec<i32>) = (1..7).partition(|x| x % 2 == 0);
    println!("{r:?} {none:?} {fmap:?} {even:?} {odd:?}");
    println!("{} {}", (1..4).is_sorted(), vec![3, 1].into_iter().is_sorted());
}
"#);
    assert_eq!(
        out,
        "[0, 0, 1, 0, 1, 2] [1, 2, 5, 6] [1, 3, 6, 10] [10, 20, 30] [1, 2, 3]\nSome(24) None Some(5) [2, 4, 6] [1, 3, 5]\ntrue false\n"
    );
}

#[test]
fn constructors_and_ranges() {
    let out = run(r#"
use std::iter;

fn main() {
    let once: Vec<i32> = iter::once(7).chain(iter::empty::<i32>()).collect();
    let rep: Vec<char> = iter::repeat('x').take(3).collect();
    let mut n = 0;
    let rw: Vec<i32> = iter::repeat_with(|| { n += 1; n }).take(3).collect();
    let mut k = 0;
    let ff: Vec<i32> = iter::from_fn(|| { k += 1; if k < 4 { Some(k) } else { None } }).collect();
    let su: Vec<u32> = iter::successors(Some(1u32), |x| if *x < 100 { Some(x * 10) } else { None }).collect();
    println!("{once:?} {rep:?} {rw:?} {ff:?} {su:?}");
    let r = 1..5;
    let ri = 1..=5;
    println!("{} {} {} {} {} {}", r.contains(&3), r.contains(&5), r.is_empty(), (5..1).is_empty(), ri.contains(&5), *ri.start() + *ri.end());
}
"#);
    assert_eq!(
        out,
        "[7] ['x', 'x', 'x'] [1, 2, 3] [1, 2, 3] [1, 10, 100]\ntrue false false true true 6\n"
    );
}

#[test]
fn iter_mut_is_an_iterator() {
    let out = run(r#"
fn main() {
    let mut v = vec![1, 2, 3];
    for x in v.iter_mut() {
        *x *= 2;
    }
    v.iter_mut().for_each(|x| *x += 1);
    for x in v.iter_mut().rev().take(1) {
        *x = 0;
    }
    let n = v.iter_mut().len();
    let mut w = vec![String::from("a")];
    for s in w.iter_mut() {
        s.push_str("!");
    }
    println!("{v:?} {n} {w:?}");
}
"#);
    assert_eq!(out, "[3, 5, 0] 3 [\"a!\"]\n");
    // It holds the list's borrow: the list can't change while it's iterated.
    let errs = errors(
        "fn main() {\n    let mut v = vec![1];\n    let it = v.iter_mut();\n    v.push(2);\n    it.count();\n}\n",
    );
    assert!(
        errs.iter()
            .any(|e| e.contains("cannot borrow `v` as mutable")),
        "{errs:?}"
    );
}

/// `unzip` (its pairs' types from the iterator's items), `cycle`,
/// `rposition`, `eq` and `ne`.
#[test]
fn unzip_cycle_rposition_eq() {
    let out = run(r#"
fn main() {
    let v = vec![(1, 'a'), (2, 'b')];
    let (n, c): (Vec<i32>, Vec<char>) = v.into_iter().unzip();
    println!("{:?} {:?}", n, c);
    let cyc: Vec<i32> = (1..4).cycle().take(7).collect();
    println!("{:?} {:?}", cyc, (1..4).rposition(|x| x < 3));
    println!("{} {} {}", (1..4).eq(1..4), (1..4).eq(1..5), vec![1, 2].iter().ne([1, 3].iter()));
    let w = vec![1, 2, 3, 2];
    println!("{:?}", w.iter().rposition(|&x| x == 2));
}
"#);
    assert_eq!(
        out,
        "[1, 2] ['a', 'b']\n[1, 2, 3, 1, 2, 3, 1] Some(1)\ntrue false true\nSome(3)\n"
    );
}

/// `IntoIterator`: `extend`, `zip` and `chain` take collections and
/// `Option`s, as well as iterators; `for` over an `Option`.
#[test]
fn into_iterator_arguments() {
    let out = run(r#"
use std::collections::HashMap;
fn main() {
    let mut v = vec![1, 2];
    v.extend(vec![3, 4]);
    v.extend(5..7);
    v.extend(Some(9));
    let mut m: HashMap<i32, i32> = HashMap::new();
    m.extend(vec![(1, 2), (3, 4)]);
    let z: Vec<(i32, char)> = (1..3).zip(vec!['a', 'b']).collect();
    let c: Vec<i32> = (1..3).chain(vec![7, 8]).collect();
    let total: i32 = vec![1, 2, 3].into_iter().sum();
    for x in Some(5) { print!("{x} "); }
    let mut ks: Vec<i32> = Vec::new();
    for (k, _) in m.iter() { ks.push(*k); }
    ks.sort();
    println!("{:?} {:?} {:?} {:?} {}", v, ks, z, c, total);
}
"#);
    assert_eq!(
        out,
        "5 [1, 2, 3, 4, 5, 6, 9] [1, 3] [(1, 'a'), (2, 'b')] [1, 2, 7, 8] 6\n"
    );
}

/// `flatten` and `flat_map` over anything `IntoIterator`: `Vec`s, `Option`s,
/// ranges and other iterators.
#[test]
fn flatten_into_iterators() {
    let out = run(r#"
fn main() {
    let a: Vec<i32> = vec![vec![1], vec![2, 3]].into_iter().flatten().collect();
    let b: Vec<i32> = (1..4).flat_map(|n| vec![n; n as usize]).collect();
    let c: Vec<i32> = vec![Some(1), None, Some(3)].into_iter().flatten().collect();
    let d: Vec<char> = vec!["ab", "c"].iter().flat_map(|s| s.chars()).collect();
    let e: Vec<i32> = vec![(0..2), (5..7)].into_iter().flatten().collect();
    println!("{:?} {:?} {:?} {:?} {:?}", a, b, c, d, e);
}
"#);
    assert_eq!(
        out,
        "[1, 2, 3] [1, 2, 2, 3, 3, 3] [1, 3] ['a', 'b', 'c'] [0, 1, 5, 6]\n"
    );
}

/// A function bounded by a trait like `IntoIterator`: its associated
/// iterator type's items, through the trait's `Iterator<Item = Self::Item>`
/// bound, in a `for` loop; the blanket impl for iterators and a type's own.
#[test]
fn associated_iterator_types() {
    let out = run(r#"
trait IntoIter2 { type Item; type IntoIter: Iterator<Item = Self::Item>; fn into_it(self) -> Self::IntoIter; }
impl<I: Iterator> IntoIter2 for I { type Item = I::Item; type IntoIter = I; fn into_it(self) -> I { self } }
impl<T> IntoIter2 for Vec<T> { type Item = T; type IntoIter = std::vec::IntoIter<T>; fn into_it(self) -> std::vec::IntoIter<T> { self.into_iter() } }
fn total<I: IntoIter2<Item = i32>>(x: I) -> i32 { let mut s = 0; for v in x.into_it() { s += v; } s }
fn main() { println!("{} {}", total(vec![1, 2]), total(1..4)); }
"#);
    assert_eq!(out, "3 6\n");
}

/// `chain`'s `Item = Self::Item` bound decides `iter::empty()`'s items.
#[test]
fn empty_item_from_its_chain() {
    let out = run(r#"
fn main() {
    let n = std::iter::once(1).chain(std::iter::empty()).count();
    let v: Vec<i32> = vec![2].into_iter().chain(std::iter::empty()).collect();
    println!("{n} {:?}", v);
}
"#);
    assert_eq!(out, "1 [2]\n");
}

/// `IntoIterator` for references to collections, as in Rust: `&Vec<T>`,
/// `&mut Vec<T>`, `&[T]`, `&HashMap`, `&BTreeMap`, `&HashSet`,
/// `&VecDeque`, so `.flatten()` over `&Vec`s, `zip(&v)` and generic
/// `IntoIterator<Item = &T>` parameters take them; and a `String` from
/// `&char`s.
#[test]
fn references_to_collections_are_into_iterators() {
    let out = run(r#"
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

fn total<I: IntoIterator<Item = i32>>(it: I) -> i32 {
    it.into_iter().sum()
}

fn count_refs<'a, I: IntoIterator<Item = &'a i32>>(it: I) -> usize {
    it.into_iter().count()
}

fn main() {
    let nested = vec![vec![1, 2], vec![3], vec![]];
    let flat: Vec<i32> = nested.iter().flatten().copied().collect();
    println!("{flat:?}");
    let mut v = vec![10, 20];
    v.extend(flat.clone());
    println!("{v:?} {}", count_refs(&v));
    for x in &mut v {
        *x += 1;
    }
    let s: &[i32] = &v[1..];
    println!("{:?} {}", s.into_iter().max(), total(v.clone()));
    let words: Vec<Vec<char>> = vec!["ab".chars().collect(), "c".chars().collect()];
    let all: String = words.iter().flatten().collect();
    println!("{all}");
    let m: HashMap<&str, i32> = HashMap::from([("a", 1)]);
    let b: BTreeMap<i32, char> = BTreeMap::from([(2, 'x'), (1, 'y')]);
    let h: HashSet<u8> = HashSet::from([3]);
    let q: VecDeque<i32> = VecDeque::from(vec![4, 5]);
    println!("{:?} {:?} {:?} {:?}", (&m).into_iter().count(), (&b).into_iter().next(), (&h).into_iter().next(), (&q).into_iter().last());
    let cs: Vec<char> = all.chars().collect();
    let zipped: Vec<(&i32, &char)> = flat.iter().zip(&cs).collect();
    println!("{zipped:?}");
}
"#);
    assert_eq!(
        out,
        "[1, 2, 3]\n[10, 20, 1, 2, 3] 5\nSome(21) 41\nabc\n1 Some((1, 'y')) Some(3) Some(5)\n[(1, 'a'), (2, 'b'), (3, 'c')]\n"
    );
}

/// `collect` into a type without a `FromIterator` for the items is
/// E0277, as in Rust (it compiled, and read the items as the wrong type).
#[test]
fn collecting_needs_a_from_iterator_for_the_items() {
    let errs = errors(
        r#"
fn main() {
    let s: String = vec![1u8, 2].into_iter().collect();
    println!("{s}");
}
"#,
    );
    assert!(
        errs.iter().any(|e| e
            == "a value of type `String` cannot be built from an iterator over elements of type `u8`"),
        "{errs:#?}"
    );
}

/// `extend` from references to `Copy` values (Rust's `Extend<&T>`), for
/// `Vec`, `VecDeque`, `HashSet`, `BTreeSet` and `BinaryHeap`; integer
/// literals taking the elements' type (`Vec<u8>`); arrays; and `for` over
/// `cloned()` and `copied()` iterators.
#[test]
fn extending_from_references() {
    let out = run(r#"
use std::collections::{BTreeSet, BinaryHeap, HashSet, VecDeque};

fn main() {
    let mut a: Vec<u8> = vec![1];
    a.extend(vec![2, 3]);
    a.extend([4, 5]);
    a.extend(6..8);
    let other = vec![9u8, 10];
    a.extend(&other);
    a.extend(other.iter());
    a.extend(other.iter().map(|x| x * 2));
    println!("{a:?}");
    let mut s: Vec<String> = vec![];
    s.extend(vec![String::from("x")]);
    let names = vec![String::from("y")];
    s.extend(names.iter().cloned());
    println!("{s:?}");
    let mut r: Vec<&i32> = vec![];
    let n = vec![1, 2];
    r.extend(&n);
    println!("{r:?}");
    let mut q: VecDeque<i32> = VecDeque::new();
    q.extend(&n);
    let mut h: HashSet<i32> = HashSet::new();
    h.extend(n.iter());
    let mut b: BTreeSet<i32> = BTreeSet::new();
    b.extend(&n);
    let mut heap: BinaryHeap<i32> = BinaryHeap::new();
    heap.extend(&n);
    println!("{:?} {} {:?} {:?}", q, h.len(), b, heap.peek());
    let mut total = 0;
    for x in n.iter().copied() {
        total += x;
    }
    for w in names.iter().cloned() {
        total += w.len() as i32;
    }
    println!("{total}");
}
"#);
    assert_eq!(
        out,
        "[1, 2, 3, 4, 5, 6, 7, 9, 10, 9, 10, 18, 20]\n[\"x\", \"y\"]\n[1, 2]\n[1, 2] 2 {1, 2} Some(2)\n4\n"
    );
}

/// Arrays where an `IntoIterator` goes in generic code: `summarize([1, 2])`,
/// `total(&[4, 5])`, `v.extend(&[..])`, `.chain([..])`, `.zip([..])`, and
/// `HashSet::from_iter([..])` (whose `from_iter` takes an `IntoIterator`,
/// as Rust's).
#[test]
fn arrays_are_into_iterators_in_generic_code() {
    let out = run(r#"
use std::collections::{BTreeSet, HashSet};
use std::fmt::Display;

fn summarize<T: Display, I: IntoIterator<Item = T>>(items: I) -> String {
    items.into_iter().map(|t| t.to_string()).collect::<Vec<_>>().join("+")
}

fn total<'a, I: IntoIterator<Item = &'a i32>>(items: I) -> i32 {
    items.into_iter().sum()
}

fn main() {
    println!("{} {}", summarize([1, 2, 3]), summarize(["a", "b"]));
    println!("{}", total(&[4, 5]));
    let mut v = vec![1.5];
    v.extend(&[2.5, 3.5]);
    v.extend([4.5]);
    println!("{v:?}");
    let chained: Vec<i32> = (1..3).chain([10, 20]).collect();
    let zipped: Vec<(char, u8)> = "ab".chars().zip([7, 8]).collect();
    println!("{chained:?} {zipped:?}");
    let set: HashSet<i32> = HashSet::from_iter([3, 1, 3]);
    let tree: BTreeSet<&str> = ["b", "a"].into_iter().collect();
    let mut sorted: Vec<_> = set.into_iter().collect();
    sorted.sort();
    println!("{sorted:?} {tree:?}");
    let words: Vec<String> = ["x", "y"].iter().map(|s| s.to_uppercase()).collect();
    let flat: Vec<i32> = [vec![1, 2], vec![3, 4]].into_iter().flatten().collect();
    println!("{words:?} {flat:?}");
}
"#);
    assert_eq!(
        out,
        "1+2+3 a+b\n9\n[1.5, 2.5, 3.5, 4.5]\n[1, 2, 10, 20] [('a', 7), ('b', 8)]\n[1, 3] {\"a\", \"b\"}\n[\"X\", \"Y\"] [1, 2, 3, 4]\n"
    );
}

/// A slice's iterator returned from where it was made (`s.into_iter()` in
/// generic code, `fn evens(v: &[i32]) -> StepBy<slice::Iter<i32>>`) and
/// used up there by `sum`, `last` and `max`: it pointed at a view of the
/// slice made in the frame it left (`sum` gave 4, `last` 0).
#[test]
fn slice_iterators_outlive_the_call_that_made_them() {
    let out = run(r#"
fn sum_<'a, I: IntoIterator<Item = &'a i32>>(i: I) -> i32 { i.into_iter().sum() }
fn last_<'a, I: IntoIterator<Item = &'a i32>>(i: I) -> i32 { *i.into_iter().last().unwrap() }
fn max_<'a, I: IntoIterator<Item = &'a i32>>(i: I) -> i32 { *i.into_iter().max().unwrap() }
fn evens(v: &[i32]) -> std::iter::StepBy<std::slice::Iter<'_, i32>> { v.iter().step_by(2) }

fn main() {
    let s: &[i32] = &[4, 5, 6];
    println!("{} {} {}", sum_(s), last_(s), max_(s));
    println!("{:?}", evens(&[1, 2, 3, 4, 5]).map(|x| x * 10).collect::<Vec<_>>());
}
"#);
    assert_eq!(out, "15 6 6\n[10, 30, 50]\n");
}

/// `for x in items` over a generic `I: IntoIterator`: its `into_iter()`,
/// for `&Vec`s, arrays, ranges, `Vec`s and maps' references, and patterns
/// (`(k, v)`).
#[test]
fn for_loops_over_a_generic_into_iterator() {
    let out = run(r#"
use std::collections::HashMap;
use std::fmt::Display;

fn total<'a, I: IntoIterator<Item = &'a i32>>(items: I) -> i32 {
    let mut t = 0;
    for x in items {
        t += *x;
    }
    t
}

fn joined<T: Display, I: IntoIterator<Item = T>>(items: I) -> String {
    let mut s = String::new();
    for (i, x) in items.into_iter().enumerate() {
        if i > 0 {
            s.push('-');
        }
        s.push_str(&x.to_string());
    }
    s
}

fn names<T: Display, I: IntoIterator<Item = T>>(items: I) -> String {
    let mut s = String::new();
    for x in items {
        s.push_str(&x.to_string());
    }
    s
}

fn count_pairs<'a, I>(pairs: I) -> usize
where
    I: IntoIterator<Item = (&'a String, &'a u32)>,
{
    let mut n = 0;
    for (k, v) in pairs {
        n += k.len() + *v as usize;
    }
    n
}

fn main() {
    let v = vec![1, 2, 3];
    let m: HashMap<String, u32> = HashMap::from([(String::from("ab"), 3)]);
    println!("{} {} {}", total(&v), total(&[4, 5]), names(vec!['a', 'b']));
    println!("{} {} {}", joined(1..4), joined(["x", "y"]), count_pairs(&m));
}
"#);
    assert_eq!(out, "6 9 ab\n1-2-3 x-y 5\n");
}
