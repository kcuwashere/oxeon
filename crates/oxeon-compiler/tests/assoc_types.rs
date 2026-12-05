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

fn run_source(source: &str, function: &str) -> Value {
    let compiled = match oxeon_compiler::compile(source) {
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

#[test]
fn custom_iterators_work_in_for_loops() {
    let src = r#"
pub struct Counter { n: i32, end: i32 }

impl Iterator for Counter {
    type Item = i32;
    fn next(&mut self) -> Option<i32> {
        if self.n < self.end {
            let n = self.n;
            self.n += 1;
            Some(n)
        } else {
            None
        }
    }
}

pub fn sum() -> i32 {
    let mut total = 0;
    let mut counter = Counter { n: 1, end: 5 };
    for n in counter {
        total += n;
    }
    total
}
"#;
    assert_eq!(run_source(src, "sum"), Value::I32(10));
}

#[test]
fn generic_iterator_bounds_work_in_for_loops() {
    let src = r#"
pub struct Counter { n: i32, end: i32 }

impl Iterator for Counter {
    type Item = i32;
    fn next(&mut self) -> Option<i32> {
        if self.n < self.end {
            let n = self.n;
            self.n += 1;
            Some(n)
        } else {
            None
        }
    }
}

fn sum<I: Iterator<Item = i32>>(mut it: I) -> i32 {
    let mut total = 0;
    for n in it {
        total += n;
    }
    total
}

pub fn run_sum() -> i32 {
    sum(Counter { n: 2, end: 6 })
}
"#;
    assert_eq!(run_source(src, "run_sum"), Value::I32(14));
}

#[test]
fn generic_iterator_types_and_mutable_references_work() {
    let src = r#"
pub struct Counter<T> { n: i32, end: i32, value: T }

impl<T> Iterator for Counter<T> {
    type Item = i32;
    fn next(&mut self) -> Option<i32> {
        if self.n < self.end {
            let n = self.n;
            self.n += 1;
            Some(n)
        } else {
            None
        }
    }
}

pub fn sum() -> i32 {
    let mut counter = Counter::<i32> { n: 1, end: 5, value: 99 };
    let mut total = 0;
    for n in &mut counter {
        total += n;
    }
    total
}
"#;
    assert_eq!(run_source(src, "sum"), Value::I32(10));
}

#[test]
fn iterator_default_count_and_last_run() {
    let src = r#"
pub struct Counter { n: i32, end: i32 }

impl Iterator for Counter {
    type Item = i32;
    fn next(&mut self) -> Option<i32> {
        if self.n < self.end {
            let n = self.n;
            self.n += 1;
            Some(n)
        } else {
            None
        }
    }
}

pub fn count() -> usize {
    Counter { n: 1, end: 4 }.count()
}

pub fn last() -> i32 {
    Counter { n: 1, end: 4 }.last().unwrap()
}
"#;
    assert_eq!(run_source(src, "count"), Value::I32(3));
    assert_eq!(run_source(src, "last"), Value::I32(3));
}

#[test]
fn iterator_adapters_chain() {
    let src = r#"
pub struct Counter { n: i32, end: i32 }

impl Iterator for Counter {
    type Item = i32;
    fn next(&mut self) -> Option<i32> {
        if self.n < self.end {
            let n = self.n;
            self.n += 1;
            Some(n)
        } else {
            None
        }
    }
}

pub fn mapped() -> i32 {
    Counter { n: 1, end: 5 }.map(|x| x * 10).last().unwrap()
}

pub fn filtered() -> usize {
    Counter { n: 1, end: 6 }.filter(|x| x % 2 == 0).count()
}

pub fn taken() -> usize {
    Counter { n: 3, end: 10 }.take(2).count()
}

pub fn enumerated() -> usize {
    Counter { n: 1, end: 6 }.enumerate().take(2).count()
}

pub fn into_iterated() -> usize {
    Counter { n: 1, end: 6 }.into_iter().count()
}

pub fn collected() -> usize {
    Counter { n: 1, end: 6 }.filter(|x| x % 2 == 0).collect::<Vec<_>>().len()
}
"#;
    assert_eq!(run_source(src, "mapped"), Value::I32(40));
    assert_eq!(run_source(src, "filtered"), Value::I32(2));
    assert_eq!(run_source(src, "taken"), Value::I32(2));
    assert_eq!(run_source(src, "enumerated"), Value::I32(2));
    assert_eq!(run_source(src, "into_iterated"), Value::I32(5));
    assert_eq!(run_source(src, "collected"), Value::I32(2));
}

/// A struct's field, an enum's variant and a function's parameter typed
/// by an associated type (`I::Item`), as Rust's `Peekable` is written.
#[test]
fn fields_variants_and_parameters_hold_associated_types() {
    let src = r#"
struct Peek<I: Iterator> {
    iter: I,
    peeked: Option<Option<I::Item>>,
}

impl<I: Iterator> Peek<I> {
    fn new(iter: I) -> Self {
        Peek { iter, peeked: None }
    }

    fn peek(&mut self) -> Option<&I::Item> {
        if self.peeked.is_none() {
            self.peeked = Some(self.iter.next());
        }
        match &self.peeked {
            Some(Some(v)) => Some(v),
            _ => None,
        }
    }
}

impl<I: Iterator> Iterator for Peek<I> {
    type Item = I::Item;
    fn next(&mut self) -> Option<I::Item> {
        match self.peeked.take() {
            Some(v) => v,
            None => self.iter.next(),
        }
    }
}

enum Step<I: Iterator> {
    One(I::Item),
    Rest(I),
}

fn prepend<I: Iterator>(first: I::Item, rest: I) -> Vec<I::Item> {
    let mut v = vec![first];
    v.extend(rest);
    v
}

pub fn peeked() -> i32 {
    let mut p = Peek::new(vec![String::from("ab"), String::from("cde")].into_iter());
    let first = p.peek().map_or(0, |s| s.len());
    let lens: Vec<usize> = p.map(|s| s.len()).collect();
    (first * 100 + lens[0] * 10 + lens[1]) as i32
}

pub fn variants() -> i32 {
    let steps: Vec<Step<std::vec::IntoIter<i32>>> =
        vec![Step::One(4), Step::Rest(vec![1, 2].into_iter())];
    let mut total = 0;
    for s in steps {
        total += match s {
            Step::One(n) => n * 10,
            Step::Rest(r) => r.sum(),
        };
    }
    total
}

pub fn prepended() -> i32 {
    let v = prepend(4, vec![1, 2].into_iter());
    v[0] * 100 + v[1] * 10 + v[2]
}
"#;
    assert_eq!(run_source(src, "peeked"), Value::I32(223));
    assert_eq!(run_source(src, "variants"), Value::I32(43));
    assert_eq!(run_source(src, "prepended"), Value::I32(412));
}

/// What's compared with an associated type still to be inferred is
/// compared once it is: a mismatch is still an error.
#[test]
fn an_argument_for_an_associated_type_is_checked() {
    let errors: Vec<String> = oxeon_compiler::compile(
        r#"
fn prepend<I: Iterator>(first: I::Item, rest: I) -> Vec<I::Item> {
    let mut v = vec![first];
    v.extend(rest);
    v
}

pub fn wrong() -> usize {
    prepend("a", vec![1, 2].into_iter()).len()
}
"#,
    )
    .err()
    .expect("an error")
    .into_iter()
    .map(|d| d.message)
    .collect();
    assert!(
        errors.iter().any(|e| e.starts_with("mismatched types")),
        "{errors:#?}"
    );
}

/// An impl's parameter that only a bound decides (`T` in `impl<'a, I:
/// Iterator<Item = &'a T>, T> Iterator for Cp<I>`), as Rust's `Copied` is
/// written: found from the type's arguments, at calls and in the
/// iterator's default methods.
#[test]
fn a_bound_decides_an_impls_parameter() {
    let src = r#"
struct Cp<I> {
    iter: I,
}

impl<'a, I: Iterator<Item = &'a T>, T: 'a + Copy> Iterator for Cp<I> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.iter.next().copied()
    }
}

fn total(c: Cp<std::slice::Iter<'_, i32>>) -> i32 {
    c.sum()
}

pub fn summed() -> i32 {
    let v = vec![1, 2, 3];
    total(Cp { iter: v.iter() })
}

pub fn first() -> i32 {
    let v: Vec<i32> = vec![7, 8];
    let mut c = Cp { iter: v.iter() };
    c.next().unwrap() * 10 + c.next().unwrap().pow(1)
}
"#;
    assert_eq!(run_source(src, "summed"), Value::I32(6));
    assert_eq!(run_source(src, "first"), Value::I32(78));
}
