//! `rev` on any iterator that gives values from both ends
//! (`DoubleEndedIterator`), `len` on one that knows how many it has
//! (`ExactSizeIterator`), `collect` into any `FromIterator`, and
//! `map[&key]`.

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
fn rev_from_both_ends() {
    let out = run(r#"
fn main() {
    let v = vec![1, 2, 3];
    let backwards: Vec<&i32> = v.iter().rev().collect();
    let tens: Vec<i32> = v.iter().map(|x| x * 10).rev().collect();
    let owned: Vec<i32> = v.clone().into_iter().rev().collect();
    let squares: Vec<i32> = (0..4).map(|x| x * x).rev().collect();
    println!("{backwards:?} {tens:?} {owned:?} {squares:?}");
    let word: String = "héllo".chars().rev().collect();
    let bytes: Vec<u8> = "ab".bytes().rev().collect();
    println!("{word} {bytes:?}");
    for x in v.iter().rev() {
        print!("{x} ");
    }
    println!();
    // Both ends of one iterator meet in the middle.
    let mut it = v.iter();
    let a = it.next().map(|x| *x);
    let b = it.next_back().map(|x| *x);
    let c = it.next().map(|x| *x);
    let d = it.next_back().map(|x| *x);
    println!("{a:?} {b:?} {c:?} {d:?}");
}
"#);
    assert_eq!(
        out,
        "[3, 2, 1] [30, 20, 10] [3, 2, 1] [9, 4, 1, 0]\nolléh [98, 97]\n3 2 1 \nSome(1) Some(3) Some(2) None\n"
    );
}

#[test]
fn collect_into_collections() {
    let out = run(r#"
use std::collections::{HashMap, HashSet};

fn main() {
    let words = vec!["a", "bb", "ccc"];
    let joined: String = words.iter().copied().collect();
    let upper = "abc".chars().map(|c| c.to_ascii_uppercase()).collect::<String>();
    let owned: String = words.iter().map(|w| w.to_string()).collect();
    println!("{joined} {upper} {owned}");
    let lengths: HashMap<&str, usize> = words.iter().map(|w| (*w, w.len())).collect();
    let unique: HashSet<i32> = vec![1, 1, 2].into_iter().collect();
    println!("{:?} {}", lengths.get("bb"), unique.len());
    let refs = words.iter().collect::<Vec<_>>();
    let plus: Vec<_> = vec![1, 2].iter().map(|x| x + 1).collect();
    println!("{} {plus:?}", refs.len());
}
"#);
    assert_eq!(out, "abbccc ABC abbccc\nSome(2) 2\n3 [2, 3]\n");
}

#[test]
fn collect_needs_a_type() {
    let errs = errors(
        r#"
fn main() {
    let v = vec![1, 2, 3];
    let a = v.iter().collect();
}
"#,
    );
    assert_eq!(errs, ["type annotations needed"]);
}

#[test]
fn rev_on_adapters() {
    let out = run(r#"
fn main() {
    let v = vec![1, 2, 3, 4, 5, 6];
    let evens: Vec<i32> = v.iter().filter(|x| **x % 2 == 0).copied().rev().collect();
    let big: Vec<i32> = v.iter().filter_map(|x| if *x > 3 { Some(x * 10) } else { None }).rev().collect();
    println!("{evens:?} {big:?}");
    for (i, x) in v.iter().enumerate().rev().take(2) {
        print!("{i}:{x} ");
    }
    println!();
    // `zip` drops the longer one's extra values first, as in Rust.
    let pairs: Vec<(i32, char)> = v.iter().cloned().zip(vec!['a', 'b'].into_iter()).rev().collect();
    let take: Vec<i32> = (0..10).take(3).rev().collect();
    let skip: Vec<i32> = (0..10).skip(8).rev().collect();
    let chain: Vec<i32> = (0..2).chain(5..=6).rev().collect();
    let twice: Vec<i32> = (0..3).rev().rev().collect();
    println!("{pairs:?} {take:?} {skip:?} {chain:?} {twice:?}");
    println!("{} {} {} {}", v.iter().len(), (1..=4).len(), (0..10).skip(3).len(), v.iter().zip(0..2).len());
}
"#);
    assert_eq!(
        out,
        "[6, 4, 2] [60, 50, 40]\n5:6 4:5 \n[(2, 'b'), (1, 'a')] [2, 1, 0] [9, 8] [6, 5, 1, 0] [0, 1, 2]\n6 4 7 2\n"
    );
}

#[test]
fn rev_needs_double_ended() {
    let errs = errors(
        r#"
fn main() {
    let v: Vec<i32> = (1..9).take_while(|x| *x < 3).rev().collect();
}
"#,
    );
    assert_eq!(
        errs,
        ["the trait `DoubleEndedIterator` isn't implemented for `TakeWhile`"]
    );
}

#[test]
fn collect_into_option_and_result() {
    let out = run(r#"
fn half(x: i32) -> Result<i32, String> {
    if x % 2 == 0 { Ok(x / 2) } else { Err(format!("{x} is odd")) }
}

fn halves(v: &[i32]) -> Result<Vec<i32>, String> {
    let h = v.iter().map(|x| half(*x)).collect::<Result<Vec<_>, _>>()?;
    Ok(h)
}

fn main() {
    let v = vec![2, 4, 6];
    let all: Option<Vec<i32>> = v.iter().map(|x| if *x > 0 { Some(*x) } else { None }).collect();
    let some = v.iter().map(|x| if *x > 3 { Some(*x) } else { None }).collect::<Option<Vec<_>>>();
    let text: Option<String> = vec![Some('o'), Some('k')].into_iter().collect();
    println!("{all:?} {some:?} {text:?}");
    println!("{:?} {:?}", halves(&v), halves(&[2, 3, 5]));
}
"#);
    assert_eq!(
        out,
        "Some([2, 4, 6]) None Some(\"ok\")\nOk([1, 2, 3]) Err(\"3 is odd\")\n"
    );
}

#[test]
fn index_a_map() {
    let out = run(r#"
use std::collections::HashMap;

fn total(scores: &HashMap<String, i32>, name: &str) -> i32 {
    scores[name] * 2
}

fn main() {
    let mut scores = HashMap::new();
    scores.insert(String::from("ann"), 3);
    scores.insert(String::from("bo"), 5);
    let ann = String::from("ann");
    println!("{} {} {}", scores[&ann], scores["bo"], total(&scores, "ann"));
    let mut lists: HashMap<&str, Vec<i32>> = HashMap::new();
    lists.insert("a", vec![1, 2]);
    println!("{} {:?}", lists["a"].len(), lists[&"a"]);
    println!("{}", scores["cy"]);
}
"#);
    assert_eq!(
        out,
        "3 5 6\n2 [1, 2]\npanicked at 17:26: no entry found for key"
    );
}

#[test]
fn map_index_errors() {
    let errs = errors(
        r#"
use std::collections::HashMap;

fn main() {
    let mut m: HashMap<i32, i32> = HashMap::new();
    let a = m[1];
    m[&1] = 5;
}
"#,
    );
    assert_eq!(
        errs,
        [
            "the type `HashMap<i32, i32>` can't be indexed by `{integer}`",
            "cannot assign to data in an index of `HashMap<i32, i32>`",
        ]
    );
}

/// `let v: Vec<_> = it.collect();`: the annotation decides what's in the
/// `Vec` (through `FromIterator<Item>`) right away, so the statements after
/// it can call the elements' methods (`job.finish()`, `names[0]`).
#[test]
fn an_annotated_collect_decides_its_elements_at_once() {
    let src = r#"struct Job {
    id: u32,
}

impl Job {
    fn finish(self) -> Option<u32> {
        Some(self.id * 10)
    }
}

fn main() {
    let jobs: Vec<_> = (0..3).map(|id| Job { id }).collect();
    let mut total = 0;
    for job in jobs {
        total += job.finish().unwrap();
    }
    println!("{total}");
    let names: Vec<_> = ["ab", "c"].iter().map(|s| s.to_string()).collect();
    let lens: Vec<usize> = names.iter().map(|n| n.len()).collect();
    println!("{:?} {}", lens, names[0].to_uppercase());
    let pairs: Vec<_> = (1..4).map(|i| (i, Some(i * 2))).collect();
    let doubled: u32 = pairs.iter().map(|p| p.1.unwrap()).sum();
    println!("{doubled}");
}
"#;
    assert_eq!(run(src), "30\n[2, 1] AB\n12\n");
}

/// `flatten` and `flat_map` from the back (`rev`, `next_back`), and from
/// both ends at once: each side finishes what the other started.
#[test]
fn flatten_from_the_back() {
    let src = r#"pub fn main() {
    let rev: Vec<i32> = [[1, 2], [3, 4]].iter().flatten().rev().copied().collect();
    println!("{:?}", rev);
    let v = vec![vec![1, 2, 3], vec![], vec![4, 5]];
    let mut it = v.iter().flatten();
    println!("{:?} {:?} {:?}", it.next(), it.next_back(), it.next());
    let rest: Vec<&i32> = it.collect();
    println!("{:?}", rest);
    let mut both = v.iter().flatten();
    let mut out = Vec::new();
    loop {
        match (both.next(), both.next_back()) {
            (Some(a), Some(b)) => { out.push(*a); out.push(*b); }
            (Some(a), None) | (None, Some(a)) => { out.push(*a); break; }
            (None, None) => break,
        }
    }
    println!("{:?}", out);
    let fm: Vec<i32> = (1..4).flat_map(|x| vec![x, x * 10]).rev().collect();
    println!("{:?}", fm);
    let words = vec!["ab", "cd"];
    let s: String = words.iter().flat_map(|w| w.chars()).rev().collect();
    println!("{}", s);
    let last = vec![vec!["x".to_string()], vec!["y".to_string(), "z".to_string()]].into_iter().flatten().next_back();
    println!("{:?}", last);
    let opts = vec![Some(1), None, Some(3)];
    let back: Vec<i32> = opts.into_iter().flatten().rev().collect();
    println!("{:?}", back);
}
"#;
    assert_eq!(
        run(src),
        "[4, 3, 2, 1]\nSome(1) Some(5) Some(2)\n[3, 4]\n[1, 5, 2, 4, 3]\n[30, 3, 20, 2, 10, 1]\ndcba\nSome(\"z\")\n[3, 1]\n"
    );
}
