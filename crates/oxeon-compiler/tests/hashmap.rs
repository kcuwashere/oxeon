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
