//! Associated types: `type Item;` in traits, `type Item = T;` in impls,
//! and `Self::Item` / `I::Item` in generic code, resolved for each type.

use oxeon_runtime::{Runtime, RuntimeConfig, Value};

/// A small iterator library: a trait with an associated type, default
/// methods returning `Self::Item`, an adapter taking a closure bounded by
/// `FnMut(I::Item) -> B`, and an impl for a concrete type.
const LIB: &str = r#"
pub trait Iter {
    type Item;
    fn next(&mut self) -> Option<Self::Item>;

    fn map<B, F: FnMut(Self::Item) -> B>(self, f: F) -> Map<Self, F, B> {
        Map { iter: self, f: f, out: None }
    }

    fn count(mut self) -> i32 {
        let mut n = 0;
        while let Some(_) = self.next() {
            n += 1;
        }
        n
    }

    fn last(mut self) -> Option<Self::Item> {
        let mut last = None;
        while let Some(x) = self.next() {
            last = Some(x);
        }
        last
    }
}

pub struct Map<I, F, B> {
    iter: I,
    f: F,
    out: Option<B>,
}

impl<I: Iter, F: FnMut(I::Item) -> B, B> Iter for Map<I, F, B> {
    type Item = B;
    fn next(&mut self) -> Option<B> {
        match self.iter.next() {
            Some(x) => Some((self.f)(x)),
            None => None,
        }
    }
}

pub struct Counter {
    n: i32,
    end: i32,
}

impl Iter for Counter {
    type Item = i32;
    fn next(&mut self) -> Option<i32> {
        if self.n < self.end {
            self.n += 1;
            Some(self.n - 1)
        } else {
            None
        }
    }
}

pub fn mapped_last() -> i32 {
    Counter { n: 0, end: 5 }.map(|x| x * 10).last().unwrap()
}

pub fn chained_count() -> i32 {
    Counter { n: 0, end: 4 }.map(|x| x + 1).map(|x| x > 2).count()
}

pub fn chained_last() -> bool {
    Counter { n: 0, end: 4 }.map(|x| x + 1).map(|x| x > 2).last().unwrap()
}

pub fn captured() -> i32 {
    let k = 3;
    Counter { n: 0, end: 3 }.map(|x| x * k).last().unwrap()
}

fn sum_all<I: Iter<Item = i32>>(mut it: I) -> i32 {
    let mut s = 0;
    while let Some(x) = it.next() {
        s += x;
    }
    s
}

pub fn bounded() -> i32 {
    sum_all(Counter { n: 0, end: 5 })
}

fn firsts<I>(mut a: I, mut b: I) -> i32
where
    I: Iter<Item = i32>,
{
    a.next().unwrap() + b.next().unwrap() * 100
}

pub fn where_clause() -> i32 {
    firsts(Counter { n: 3, end: 9 }, Counter { n: 5, end: 9 })
}
"#;

fn run(function: &str) -> Value {
    let compiled = match oxeon_compiler::compile(LIB) {
        Ok(c) => c,
        Err(e) => panic!("{e:#?}"),
    };
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    match instance.call(function, &[]) {
        Ok(v) => v[0],
        Err(e) => panic!("{function}: {e}"),
    }
}

#[test]
fn generic_code_over_associated_types_runs() {
    assert_eq!(run("mapped_last"), Value::I32(40));
    assert_eq!(run("chained_count"), Value::I32(4));
    assert_eq!(run("chained_last"), Value::I32(1));
    assert_eq!(run("captured"), Value::I32(6));
    assert_eq!(run("bounded"), Value::I32(10));
    assert_eq!(run("where_clause"), Value::I32(503));
}

#[test]
fn everything_is_compiled() {
    let compiled = oxeon_compiler::compile(LIB).unwrap();
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(notes.is_empty(), "{notes:#?}");
}

#[test]
fn an_unknown_item_type_is_its_own_type() {
    let src = "pub trait Iter {
    type Item;
    fn next(&mut self) -> Option<Self::Item>;
}

fn first<I: Iter>(mut it: I) -> i32 {
    it.next().unwrap()
}
";
    let Err(errors) = oxeon_compiler::compile(src) else {
        panic!("compiled");
    };
    assert_eq!(
        errors[0].message,
        "mismatched types: expected `i32`, found `I::Item`"
    );
}

#[test]
fn a_bound_can_name_a_parameter_declared_after_it() {
    let src = "pub struct M<F, B> {
    f: F,
    out: Option<B>,
}

impl<F: FnMut(i32) -> B, B> M<F, B> {
    fn go(&mut self) -> B {
        (self.f)(4)
    }
}

pub fn twelve() -> i32 {
    let mut m = M { f: |x: i32| x * 3, out: None };
    m.go()
}
";
    let compiled = oxeon_compiler::compile(src).unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    assert_eq!(instance.call("twelve", &[]).unwrap(), [Value::I32(12)]);
}
