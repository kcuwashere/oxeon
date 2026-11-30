//! Iterators: the prelude's `Iterator` with its adapters and consumers,
//! ranges as values, `Vec::iter` and `into_iter`, and `for` over any
//! iterator.

use oxeon_runtime::{Runtime, RuntimeConfig, Value};

fn compile(src: &str) -> oxeon_compiler::Compiled {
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
    compiled
}

fn run(compiled: &oxeon_compiler::Compiled, function: &str) -> Value {
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    match instance.call(function, &[]) {
        Ok(v) => v[0],
        Err(e) => panic!("{function}: {e}"),
    }
}

const ADAPTERS: &str = r#"
pub struct Counter {
    n: i32,
    end: i32,
}

impl Iterator for Counter {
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

fn c(n: i32, end: i32) -> Counter {
    Counter { n: n, end: end }
}

pub fn t_map_sum() -> i32 {
    c(1, 5).map(|x| x * 10).sum()
}
pub fn t_filter() -> i32 {
    c(1, 10).filter(|x| *x % 3 == 0).sum::<i32>()
}
pub fn t_filter_map() -> i32 {
    c(1, 6).filter_map(|x| if x % 2 == 1 { Some(x * 100) } else { None }).sum()
}
pub fn t_enumerate() -> usize {
    let mut total = 0;
    for (i, x) in c(5, 8).enumerate() {
        total += i * x as usize;
    }
    total
}
pub fn t_skip_take() -> i32 {
    c(0, 100).skip(10).take(3).sum()
}
pub fn t_step_by() -> i32 {
    c(0, 10).step_by(3).sum()
}
pub fn t_zip() -> i32 {
    let mut total = 0;
    for (a, b) in c(1, 4).zip(c(10, 100)) {
        total += a * b;
    }
    total
}
pub fn t_chain() -> usize {
    c(0, 3).chain(c(10, 12)).count()
}
pub fn t_take_while() -> i32 {
    c(1, 100).take_while(|x| *x < 5).sum()
}
pub fn t_skip_while() -> i32 {
    c(1, 8).skip_while(|x| *x < 5).sum()
}
pub fn t_peek() -> i32 {
    let mut p = c(7, 9).peekable();
    let first = *p.peek().unwrap();
    let again = p.next().unwrap();
    first * 100 + again
}
pub fn t_fold() -> i32 {
    c(1, 5).fold(1, |acc, x| acc * x)
}
pub fn t_product() -> i32 {
    c(1, 6).product()
}
pub fn t_any_all() -> i32 {
    let a = c(1, 5).any(|x| x == 3);
    let b = c(1, 5).all(|x| x < 5);
    let d = c(1, 5).all(|x| x < 3);
    (a as i32) * 100 + (b as i32) * 10 + d as i32
}
pub fn t_find_position() -> i32 {
    let f = c(1, 10).find(|x| *x * *x > 20).unwrap();
    let p = c(1, 10).position(|x| x == 7).unwrap() as i32;
    f * 100 + p
}
pub fn t_min_max() -> i32 {
    let mut v = Vec::new();
    v.push(5);
    v.push(2);
    v.push(9);
    let a = c(3, 9).min().unwrap();
    let b = c(3, 9).max().unwrap();
    a * 100 + b
}
pub fn t_nth_last() -> i32 {
    let mut it = c(10, 20);
    let n = it.nth(2).unwrap();
    n * 100 + it.last().unwrap()
}
pub fn t_collect() -> i32 {
    let v: Vec<i32> = c(1, 5).map(|x| x * x).collect();
    v[3]
}
pub fn t_collect_turbofish() -> usize {
    c(1, 5).collect::<Vec<_>>().len()
}
pub fn t_for_each() -> i32 {
    let mut total = 0;
    c(1, 4).for_each(|x| total += x);
    total
}
pub fn t_inspect() -> i32 {
    let mut seen = 0;
    let s: i32 = c(1, 4).inspect(|x| seen += *x).sum();
    s * 100 + seen
}
"#;

const RANGES: &str = r#"
pub fn r_sum() -> i32 {
    (1..5).sum()
}
pub fn r_incl() -> i32 {
    (1..=5).map(|x| x * x).sum()
}
pub fn r_rev() -> i32 {
    let mut out = 0;
    for x in (1..4).rev() {
        out = out * 10 + x;
    }
    out
}
pub fn r_rev_incl() -> i32 {
    let mut out = 0;
    for x in (1..=3).rev() {
        out = out * 10 + x;
    }
    out
}
pub fn r_value() -> usize {
    let r = 0..7;
    r.filter(|x| x % 2 == 0).count()
}
pub fn r_u8_full() -> usize {
    (0u8..=255).count()
}
pub fn r_loop() -> i32 {
    let mut s = 0;
    for i in 0..10 {
        s += i;
    }
    s
}
pub fn r_loop_var() -> i32 {
    let r = 3..6;
    let mut s = 0;
    for i in r {
        s += i;
    }
    s
}
pub fn r_empty() -> usize {
    (5..2).count() + (5..=4).count()
}
pub fn r_product() -> i64 {
    (1..=10i64).product()
}
pub fn r_floats() -> f32 {
    (1..4).map(|x| x as f32 * 0.5).sum()
}
"#;

const VECS: &str = r#"
fn list() -> Vec<i32> {
    let mut v = Vec::new();
    v.push(4);
    v.push(9);
    v.push(2);
    v.push(7);
    v
}
pub fn v_iter_sum() -> i32 {
    list().iter().sum()
}
pub fn v_for_iter() -> i32 {
    let v = list();
    let mut s = 0;
    for x in v.iter() {
        s += *x;
    }
    s
}
pub fn v_max() -> i32 {
    let v = list();
    *v.iter().max().unwrap()
}
pub fn v_into_map() -> i32 {
    let doubled: Vec<i32> = list().into_iter().map(|x| x * 2).collect();
    doubled[1]
}
pub fn v_for_into() -> i32 {
    let mut s = 0;
    for x in list().into_iter().filter(|x| *x > 3) {
        s += x;
    }
    s
}
pub fn v_enumerate() -> usize {
    let v = list();
    let mut best = 0;
    for (i, x) in v.iter().enumerate() {
        if *x == 2 {
            best = i;
        }
    }
    best
}
pub fn v_position() -> usize {
    list().iter().position(|x| *x == 7).unwrap()
}
pub fn v_for_ref() -> i32 {
    let v = list();
    let mut s = 0;
    for x in &v {
        s += x;
    }
    s
}
pub fn v_count_after() -> usize {
    let v = list();
    let n = v.iter().filter(|x| **x > 3).count();
    n + v.len()
}
"#;

#[test]
fn adapters_and_consumers() {
    let compiled = compile(ADAPTERS);
    assert_eq!(run(&compiled, "t_map_sum"), Value::I32(100), "t_map_sum");
    assert_eq!(run(&compiled, "t_filter"), Value::I32(18), "t_filter");
    assert_eq!(
        run(&compiled, "t_filter_map"),
        Value::I32(900),
        "t_filter_map"
    );
    assert_eq!(run(&compiled, "t_enumerate"), Value::I32(20), "t_enumerate");
    assert_eq!(run(&compiled, "t_skip_take"), Value::I32(33), "t_skip_take");
    assert_eq!(run(&compiled, "t_step_by"), Value::I32(18), "t_step_by");
    assert_eq!(run(&compiled, "t_zip"), Value::I32(68), "t_zip");
    assert_eq!(run(&compiled, "t_chain"), Value::I32(5), "t_chain");
    assert_eq!(
        run(&compiled, "t_take_while"),
        Value::I32(10),
        "t_take_while"
    );
    assert_eq!(
        run(&compiled, "t_skip_while"),
        Value::I32(18),
        "t_skip_while"
    );
    assert_eq!(run(&compiled, "t_peek"), Value::I32(707), "t_peek");
    assert_eq!(run(&compiled, "t_fold"), Value::I32(24), "t_fold");
    assert_eq!(run(&compiled, "t_product"), Value::I32(120), "t_product");
    assert_eq!(run(&compiled, "t_any_all"), Value::I32(110), "t_any_all");
    assert_eq!(
        run(&compiled, "t_find_position"),
        Value::I32(506),
        "t_find_position"
    );
    assert_eq!(run(&compiled, "t_min_max"), Value::I32(308), "t_min_max");
    assert_eq!(run(&compiled, "t_nth_last"), Value::I32(1219), "t_nth_last");
    assert_eq!(run(&compiled, "t_collect"), Value::I32(16), "t_collect");
    assert_eq!(
        run(&compiled, "t_collect_turbofish"),
        Value::I32(4),
        "t_collect_turbofish"
    );
    assert_eq!(run(&compiled, "t_for_each"), Value::I32(6), "t_for_each");
    assert_eq!(run(&compiled, "t_inspect"), Value::I32(606), "t_inspect");
}

#[test]
fn ranges_are_iterators() {
    let compiled = compile(RANGES);
    assert_eq!(run(&compiled, "r_sum"), Value::I32(10), "r_sum");
    assert_eq!(run(&compiled, "r_incl"), Value::I32(55), "r_incl");
    assert_eq!(run(&compiled, "r_rev"), Value::I32(321), "r_rev");
    assert_eq!(run(&compiled, "r_rev_incl"), Value::I32(321), "r_rev_incl");
    assert_eq!(run(&compiled, "r_value"), Value::I32(4), "r_value");
    assert_eq!(run(&compiled, "r_u8_full"), Value::I32(256), "r_u8_full");
    assert_eq!(run(&compiled, "r_loop"), Value::I32(45), "r_loop");
    assert_eq!(run(&compiled, "r_loop_var"), Value::I32(12), "r_loop_var");
    assert_eq!(run(&compiled, "r_empty"), Value::I32(0), "r_empty");
    assert_eq!(
        run(&compiled, "r_product"),
        Value::I64(3628800),
        "r_product"
    );
    assert_eq!(run(&compiled, "r_floats"), Value::F32(3.0), "r_floats");
}

#[test]
fn vec_iterators() {
    let compiled = compile(VECS);
    assert_eq!(run(&compiled, "v_iter_sum"), Value::I32(22), "v_iter_sum");
    assert_eq!(run(&compiled, "v_for_iter"), Value::I32(22), "v_for_iter");
    assert_eq!(run(&compiled, "v_max"), Value::I32(9), "v_max");
    assert_eq!(run(&compiled, "v_into_map"), Value::I32(18), "v_into_map");
    assert_eq!(run(&compiled, "v_for_into"), Value::I32(20), "v_for_into");
    assert_eq!(run(&compiled, "v_enumerate"), Value::I32(2), "v_enumerate");
    assert_eq!(run(&compiled, "v_position"), Value::I32(3), "v_position");
    assert_eq!(run(&compiled, "v_for_ref"), Value::I32(22), "v_for_ref");
    assert_eq!(
        run(&compiled, "v_count_after"),
        Value::I32(7),
        "v_count_after"
    );
}

#[test]
fn item_types_are_checked() {
    let src = "fn total<I: Iterator<Item = i32>>(it: I) -> i32 {
    it.sum()
}

pub fn wrong() -> i32 {
    let mut v: Vec<i32> = Vec::new();
    v.push(1);
    total(v.iter())
}
";
    let Err(errors) = oxeon_compiler::compile(src) else {
        panic!("compiled");
    };
    assert_eq!(errors[0].code, Some("E0271"));
    assert_eq!(
        errors[0].message,
        "type mismatch resolving `Iter<i32>::Item == i32`: it's `&i32`"
    );
}

#[test]
fn a_program_can_name_its_own_filter() {
    let src = "pub struct Filter {
    level: i32,
}

pub fn f() -> i32 {
    Filter { level: 3 }.level
}
";
    let compiled = compile(src);
    assert_eq!(run(&compiled, "f"), Value::I32(3));
}
