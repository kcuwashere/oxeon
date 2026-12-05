//! `HashMap` and `HashSet`: entries, lookups (`String` keys by `&str`),
//! growing, removing, `retain`, iteration (`for (k, v) in &map`), `{:?}`,
//! keys of every kind, and keys that can't hash.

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
fn maps_and_sets() {
    let out = run(r#"
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Color { Red, Green }

#[derive(Debug, PartialEq, Eq, Hash)]
struct Pos { x: i32, y: i32 }

pub fn main() {
    let mut counts: HashMap<String, u32> = HashMap::new();
    for w in "the cat and the hat and the bat".split_whitespace() {
        *counts.entry(String::from(w)).or_insert(0) += 1;
    }
    println!("{} {:?} {:?} {}", counts.len(), counts.get("the"), counts.get("dog"), counts.contains_key("cat"));
    let mut keys: Vec<&String> = counts.keys().collect();
    keys.sort();
    println!("{:?}", keys);
    let mut total = 0;
    for (_, n) in &counts {
        total += n;
    }
    println!("{total}");
    let mut grid: HashMap<Pos, Color> = HashMap::new();
    grid.insert(Pos { x: 1, y: 2 }, Color::Red);
    grid.insert(Pos { x: 3, y: 4 }, Color::Green);
    let old = grid.insert(Pos { x: 1, y: 2 }, Color::Green);
    println!("{:?} {:?} {}", old, grid.get(&Pos { x: 1, y: 2 }), grid.len());
    println!("{:?} {}", grid.remove(&Pos { x: 3, y: 4 }), grid.len());
    let mut seen = HashSet::new();
    for n in [3, 1, 3, 2, 1] {
        if !seen.insert(n) {
            println!("again {n}");
        }
    }
    println!("{} {}", seen.len(), seen.contains(&2));
    let mut big: HashMap<u32, u32> = HashMap::new();
    for i in 0..1000 {
        big.insert(i, i * i);
    }
    big.retain(|k, _| k % 2 == 0);
    for (_, v) in &mut big {
        *v += 1;
    }
    println!("{} {:?} {:?}", big.len(), big.get(&10), big.get(&11));
    let small: HashMap<Color, i32> = HashMap::new();
    println!("{:?}", small);
    let mut one = HashMap::new();
    one.insert((1, 'a'), vec![1, 2]);
    println!("{:?}", one);
}
"#);
    assert_eq!(
        out,
        "5 Some(3) None true\n[\"and\", \"bat\", \"cat\", \"hat\", \"the\"]\n8\nSome(Red) Some(Green) 2\nSome(Green) 1\nagain 3\nagain 1\n3 true\n500 Some(101) None\n{}\n{(1, 'a'): [1, 2]}\n"
    );
}

#[test]
fn keys_must_hash() {
    assert_eq!(
        errors(
            "use std::collections::HashMap;\nstruct P { x: i32 }\npub fn f() { let mut a: HashMap<f32, i32> = HashMap::new(); a.insert(1.0, 2); let mut b: HashMap<P, i32> = HashMap::new(); b.insert(P { x: 1 }, 2); }"
        ),
        [
            "the trait `Hash` isn't implemented for `f32`, so it can't be a key",
            "the trait `Hash` isn't implemented for `P`, so it can't be a key",
        ]
    );
}

/// `HashSet`'s set operations, `VecDeque`, `BinaryHeap` (largest first),
/// `BTreeMap` (in key order, with `entry`) and `BTreeSet`, printed as Rust
/// prints them.
#[test]
fn more_collections() {
    let out = run(r#"
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashSet, VecDeque};
fn main() {
    let a: HashSet<i32> = vec![1, 2, 3].into_iter().collect();
    let b: HashSet<i32> = vec![2, 3, 4].into_iter().collect();
    let mut u: Vec<i32> = a.union(&b).copied().collect();
    u.sort();
    let mut i: Vec<&i32> = a.intersection(&b).collect();
    i.sort();
    println!("{:?} {:?} {} {} {}", u, i, a.difference(&b).count(), a.is_subset(&b), a.symmetric_difference(&b).count());
    let mut q = VecDeque::new();
    q.push_back(1); q.push_back(2); q.push_front(0);
    let f = q.pop_front();
    println!("{:?} {:?} {:?} {}", f, q, q.back(), q.len());
    let mut h = BinaryHeap::new();
    for x in [5, 1, 8, 3, 9, 2] { h.push(x); }
    let mut out = Vec::new();
    while let Some(x) = h.pop() { out.push(x); }
    println!("{:?} {:?}", out, BinaryHeap::from(vec![4, 7, 1]).peek());
    let mut m = BTreeMap::new();
    for w in ["pear", "apple", "fig", "apple"] { *m.entry(w).or_insert(0) += 1; }
    m.insert("kiwi", 5);
    println!("{:?} {:?} {:?}", m, m.get(&"apple"), m.first_key_value());
    let keys: Vec<&&str> = m.keys().collect();
    println!("{:?} {}", keys, m.values().sum::<i32>());
    let s: BTreeSet<i32> = vec![5, 1, 3, 1].into_iter().collect();
    println!("{:?} {:?} {:?} {}", s, s.first(), s.last(), s.contains(&3));
}
"#);
    assert_eq!(
        out,
        "[1, 2, 3, 4] [2, 3] 1 false 2\n\
         Some(0) [1, 2] Some(2) 2\n\
         [9, 8, 5, 3, 2, 1] Some(7)\n\
         {\"apple\": 2, \"fig\": 1, \"kiwi\": 5, \"pear\": 1} Some(2) Some((\"apple\", 2))\n\
         [\"apple\", \"fig\", \"kiwi\", \"pear\"] 9\n\
         {1, 3, 5} Some(1) Some(5) true\n"
    );
}

/// A number literal looked up in a map or set takes the key's type, as
/// Rust infers it: `m.get(&(1 << 40))` with `u64` keys finds the key (it
/// was an `i32`, which overflowed, and missed).
#[test]
fn literal_keys_take_the_key_type() {
    assert_eq!(
        run(
            r#"use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn main() {
    let mut m: HashMap<u64, &str> = HashMap::new();
    m.insert(1 << 40, "big");
    m.insert(3_000_000_000, "three billion");
    m.insert(7, "seven");
    println!("{:?} {:?} {:?}", m.get(&(1 << 40)), m.get(&3_000_000_000), m.get(&7));
    println!("{} {:?}", m.contains_key(&(1 << 40)), m.remove(&3_000_000_000));
    if let Some(v) = m.get_mut(&7) {
        *v = "SEVEN";
    }
    println!("{:?} {}", m.get(&7), m.len());
    let mut s: HashSet<i64> = HashSet::new();
    s.insert(-5_000_000_000);
    println!("{} {}", s.contains(&-5_000_000_000), s.contains(&5));
    let mut b: BTreeMap<u128, char> = BTreeMap::new();
    b.insert(1 << 100, 'x');
    println!("{:?}", b.get(&(1 << 100)));
    let mut t: BTreeSet<u8> = BTreeSet::new();
    t.insert(200);
    println!("{} {}", t.contains(&200), t.remove(&200));
    let names: HashMap<String, u32> = [(String::from("a"), 1)].into_iter().collect();
    println!("{:?}", names.get("a"));
}
"#
        ),
        r#"Some("big") Some("three billion") Some("seven")
true Some("three billion")
Some("SEVEN") 2
true false
Some('x')
true true
Some(1)
"#
    );
}

/// `HashMap::from`, `BTreeMap::from`, `HashSet::from` and `BTreeSet::from`
/// an array (a later entry with the same key replacing an earlier one).
#[test]
fn collections_from_arrays() {
    assert_eq!(
        run(
            r#"use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn main() {
    let ages = HashMap::from([("ann", 31), ("bo", 25), ("ann", 32)]);
    let mut keys: Vec<_> = ages.iter().map(|(k, v)| format!("{}={}", k, v)).collect();
    keys.sort();
    println!("{:?} {}", keys, ages.len());
    let ordered = BTreeMap::from([(3, 'c'), (1, 'a'), (2, 'b')]);
    println!("{:?}", ordered);
    let seen = HashSet::from([1, 2, 2, 3]);
    let mut s: Vec<i32> = seen.iter().copied().collect();
    s.sort();
    println!("{:?}", s);
    let names = BTreeSet::from([String::from("cy"), String::from("al")]);
    println!("{:?}", names);
    let m: HashMap<u64, Vec<String>> = HashMap::from([(1 << 40, vec![String::from("x")])]);
    println!("{:?}", m.get(&(1 << 40)));
}
"#
        ),
        r#"["ann=32", "bo=25"] 2
{1: 'a', 2: 'b', 3: 'c'}
[1, 2, 3]
{"al", "cy"}
Some(["x"])
"#
    );
}

/// A `HashSet`'s values themselves: `set.into_iter()` and `for x in set`.
#[test]
fn a_set_into_its_values() {
    assert_eq!(
        run(r#"use std::collections::HashSet;

fn main() {
    let mut seen = HashSet::new();
    seen.insert(3);
    seen.insert(1);
    seen.insert(3);
    let mut s: Vec<_> = seen.into_iter().collect();
    s.sort();
    println!("{:?}", s);
    let words: HashSet<String> = ["b", "a", "b"].iter().map(|w| w.to_string()).collect();
    let mut total = 0;
    for w in words {
        total += w.len();
    }
    let names = HashSet::from([String::from("x"), String::from("yz")]);
    let mut lens: Vec<usize> = names.into_iter().map(|n| n.len()).collect();
    lens.sort();
    println!("{} {:?}", total, lens);
}
"#),
        r#"[1, 3]
2 [1, 2]
"#
    );
}

/// Slices as keys: `&[T]` hashes its elements (it had no hash).
#[test]
fn slice_keys() {
    let out = run(r#"
use std::collections::HashMap;
fn main() {
    let data = [1u8, 2, 3, 4, 1, 2];
    let mut counts: HashMap<&[u8], u32> = HashMap::new();
    for w in data.windows(2) {
        *counts.entry(w).or_insert(0) += 1;
    }
    let mut v: Vec<_> = counts.into_iter().collect();
    v.sort();
    println!("{:?}", v);
}
"#);
    assert_eq!(
        out,
        "[([1, 2], 2), ([2, 3], 1), ([3, 4], 1), ([4, 1], 1)]\n"
    );
}

/// `entry` as Rust's, for `HashMap` and `BTreeMap`: `or_default`,
/// `or_insert_with_key`, `and_modify`, and the `Entry` enum matched
/// (`Occupied` with `get_mut`, `insert`, `remove_entry`; `Vacant` with
/// `insert`).
#[test]
fn entries_as_in_rust() {
    let out = run(r#"
use std::collections::btree_map;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};

fn main() {
    let text = "the cat and the hat and the bat";
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for w in text.split(' ') {
        *counts.entry(w).or_default() += 1;
    }
    let mut pairs: Vec<_> = counts.iter().collect();
    pairs.sort();
    println!("{pairs:?}");

    let mut groups: HashMap<usize, Vec<String>> = HashMap::new();
    for w in text.split(' ') {
        groups.entry(w.len()).or_default().push(w.to_uppercase());
    }
    let mut lens: Vec<_> = groups.keys().copied().collect();
    lens.sort();
    println!("{lens:?} {:?}", groups[&3].len());

    let mut seen: HashMap<String, u32> = HashMap::new();
    for name in ["ann", "bob", "ann"] {
        match seen.entry(name.to_string()) {
            Entry::Occupied(mut e) => {
                *e.get_mut() += 1;
                println!("again {} -> {}", e.key(), e.get());
            }
            Entry::Vacant(e) => {
                println!("new {}", e.key());
                e.insert(1);
            }
        }
    }
    let lens2 = seen.entry("carol".into()).or_insert_with_key(|k| k.len() as u32);
    println!("{lens2}");
    seen.entry("bob".into()).and_modify(|v| *v += 10).or_insert(0);
    if let Entry::Occupied(e) = seen.entry("ann".into()) {
        let (k, v) = e.remove_entry();
        println!("removed {k} {v}");
    }
    let mut keys: Vec<_> = seen.iter().collect();
    keys.sort();
    println!("{keys:?}");

    let mut tree: BTreeMap<char, Vec<u8>> = BTreeMap::new();
    for (i, c) in "banana".chars().enumerate() {
        tree.entry(c).or_default().push(i as u8);
    }
    match tree.entry('z') {
        btree_map::Entry::Vacant(v) => {
            v.insert(vec![99]);
        }
        btree_map::Entry::Occupied(_) => unreachable!(),
    }
    if let btree_map::Entry::Occupied(mut o) = tree.entry('n') {
        let old = o.insert(vec![]);
        println!("n was {old:?}");
    }
    println!("{tree:?}");
}
"#);
    assert_eq!(
        out,
        "[(\"and\", 2), (\"bat\", 1), (\"cat\", 1), (\"hat\", 1), (\"the\", 3)]\n[3] 8\nnew ann\nnew bob\nagain ann -> 2\n5\nremoved ann 2\n[(\"bob\", 11), (\"carol\", 5)]\nn was [2, 4]\n{'a': [1, 3, 5], 'b': [0], 'n': [], 'z': [99]}\n"
    );
}
