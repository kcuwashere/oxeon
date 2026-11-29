use super::*;
use wasmtime::{Engine, Instance, Store, WasmParams, WasmResults};

/// Compiles `src` (which must type-check cleanly) and validates the module.
fn build(src: &str) -> Output {
    let parsed = oxeon_syntax::parse(src);
    assert!(
        parsed.diagnostics.is_empty(),
        "parse errors: {:?}",
        parsed.diagnostics
    );
    let res = oxeon_types::resolve(&parsed.file, src);
    let types = oxeon_types::check(&parsed.file, &res);
    assert!(
        types.diagnostics.is_empty(),
        "type errors: {:?}",
        types.diagnostics
    );
    let out = generate(&parsed.file, &res, &types);
    wasmparser::Validator::new()
        .validate_all(&out.wasm)
        .expect("generated module is valid");
    out
}

struct Run {
    store: Store<()>,
    instance: Instance,
}

impl Run {
    fn new(src: &str) -> Self {
        let out = build(src);
        let engine = Engine::default();
        let module = wasmtime::Module::new(&engine, &out.wasm).expect("module compiles");
        let mut store = Store::new(&engine, ());
        let instance = Instance::new(&mut store, &module, &[]).expect("module instantiates");
        Run { store, instance }
    }

    fn call<P: WasmParams, R: WasmResults>(&mut self, name: &str, args: P) -> R {
        let f = self
            .instance
            .get_typed_func::<P, R>(&mut self.store, name)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        f.call(&mut self.store, args)
            .unwrap_or_else(|e| panic!("{name} trapped: {e}"))
    }
}

#[test]
fn loops_locals_and_wide_integers() {
    let mut r = Run::new(
        "fn fib(n: u32) -> u64 {\n\
             let mut a = 0;\n\
             let mut b = 1;\n\
             let mut i = 0;\n\
             while i < n {\n\
                 let next = a + b;\n\
                 a = b;\n\
                 b = next;\n\
                 i += 1;\n\
             }\n\
             a\n\
         }",
    );
    assert_eq!(r.call::<u32, u64>("fib", 10), 55);
    assert_eq!(r.call::<u32, u64>("fib", 50), 12_586_269_025);
}

#[test]
fn recursion_and_early_return() {
    let mut r = Run::new(
        "fn gcd(a: u32, b: u32) -> u32 {\n\
             if b == 0 { return a; }\n\
             gcd(b, a % b)\n\
         }\n\
         fn first_even(limit: i32) -> i32 {\n\
             let mut n = 1;\n\
             while n < limit {\n\
                 if n % 2 == 0 { return n; }\n\
                 n += 1;\n\
             }\n\
             return -1;\n\
         }",
    );
    assert_eq!(r.call::<(u32, u32), u32>("gcd", (48, 18)), 6);
    assert_eq!(r.call::<i32, i32>("first_even", 5), 2);
    assert_eq!(r.call::<i32, i32>("first_even", 1), -1);
}

#[test]
fn loop_with_break_value_and_if_expressions() {
    let mut r = Run::new(
        "fn collatz_steps(start: u64) -> u32 {\n\
             let mut n = start;\n\
             let mut steps = 0;\n\
             loop {\n\
                 if n == 1 { break steps; }\n\
                 n = if n % 2 == 0 { n / 2 } else { 3 * n + 1 };\n\
                 steps += 1;\n\
             }\n\
         }",
    );
    assert_eq!(r.call::<u64, u32>("collatz_steps", 27), 111);
}

#[test]
fn for_ranges_continue_and_labels() {
    let mut r = Run::new(
        "fn sum_odd(n: i32) -> i32 {\n\
             let mut s = 0;\n\
             for i in 0..n {\n\
                 if i % 2 == 0 { continue; }\n\
                 s += i;\n\
             }\n\
             s\n\
         }\n\
         fn sum_to(n: u32) -> u32 {\n\
             let mut s = 0;\n\
             for i in 1..=n { s += i; }\n\
             s\n\
         }\n\
         fn first_pair(limit: i32) -> i32 {\n\
             let mut found = 0;\n\
             'outer: for a in 1..limit {\n\
                 for b in 1..limit {\n\
                     if a * b == 12 && a < b { found = a * 100 + b; break 'outer; }\n\
                 }\n\
             }\n\
             found\n\
         }",
    );
    assert_eq!(r.call::<i32, i32>("sum_odd", 10), 25);
    assert_eq!(r.call::<u32, u32>("sum_to", 100), 5050);
    assert_eq!(r.call::<i32, i32>("first_pair", 20), 112);
}

#[test]
fn floats_casts_and_signed_division() {
    let mut r = Run::new(
        "fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }\n\
         fn area(r: f64) -> f64 { 3.0 * r * r }\n\
         fn half(x: i32) -> f32 { x as f32 / 2.0 }\n\
         fn trunc(x: f64) -> i32 { x as i32 }\n\
         fn div(a: i32, b: i32) -> i32 { a / b }\n\
         fn low_byte(x: u32) -> u8 { x as u8 }\n\
         fn wrap_add(a: u8, b: u8) -> u8 { a + b }\n\
         fn neg(x: i64) -> i64 { -x }",
    );
    assert_eq!(
        r.call::<(f32, f32, f32), f32>("lerp", (0.0, 10.0, 0.25)),
        2.5
    );
    assert_eq!(r.call::<f64, f64>("area", 2.0), 12.0);
    assert_eq!(r.call::<i32, f32>("half", 7), 3.5);
    assert_eq!(r.call::<f64, i32>("trunc", -3.7), -3);
    assert_eq!(
        r.call::<f64, i32>("trunc", 1e20),
        i32::MAX,
        "saturates like Rust"
    );
    assert_eq!(r.call::<(i32, i32), i32>("div", (-7, 2)), -3);
    assert_eq!(r.call::<u32, u32>("low_byte", 300), 44);
    assert_eq!(
        r.call::<(u32, u32), u32>("wrap_add", (200, 100)),
        44,
        "u8 wraps"
    );
    assert_eq!(r.call::<i64, i64>("neg", 5), -5);
}

#[test]
fn short_circuit_bools_and_chars() {
    let mut r = Run::new(
        "fn safe_ratio_above_one(a: i32, b: i32) -> bool { b != 0 && a / b > 1 }\n\
         fn either(a: bool, b: bool) -> bool { a || b }\n\
         fn not(a: bool) -> bool { !a }\n\
         fn is_letter_a(c: char) -> bool { c == 'a' || c == '\\u{41}' }",
    );
    // With `b == 0`, `a / b` would trap; short-circuiting avoids it.
    assert_eq!(r.call::<(i32, i32), i32>("safe_ratio_above_one", (5, 0)), 0);
    assert_eq!(r.call::<(i32, i32), i32>("safe_ratio_above_one", (5, 2)), 1);
    assert_eq!(r.call::<(i32, i32), i32>("either", (0, 1)), 1);
    assert_eq!(r.call::<i32, i32>("not", 1), 0);
    assert_eq!(r.call::<u32, i32>("is_letter_a", 'A' as u32), 1);
}

#[test]
fn constants_and_modules() {
    let mut r = Run::new(
        "const LIMIT: i32 = 10;\n\
         mod math { pub fn double(x: i32) -> i32 { x * 2 } }\n\
         fn limit() -> i32 { math::double(LIMIT) + 0x10 }",
    );
    assert_eq!(r.call::<(), i32>("limit", ()), 36);
    assert_eq!(r.call::<i32, i32>("math::double", 4), 8);
}

#[test]
fn unsupported_functions_are_skipped_with_a_note() {
    let out = build(
        "struct P { x: f32 }\n\
         fn read(p: P) -> f32 { p.x }\n\
         fn helper(a: f32) -> f32 { a + 1.0 }\n\
         fn calls_method(a: f32) -> f32 { a.sqrt() }\n\
         fn calls_skipped(a: f32) -> f32 { calls_method(a) }",
    );
    assert_eq!(out.exports, ["helper"]);
    let notes: Vec<&str> = out.notes.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(
        notes,
        [
            "`read` isn't compiled to WebAssembly yet: it uses `P`",
            "`calls_method` isn't compiled to WebAssembly yet: it calls the method `sqrt`, which isn't defined in this file",
            "`calls_skipped` isn't compiled to WebAssembly yet: it calls `calls_method`, which isn't compiled yet",
        ]
    );
}

#[test]
fn every_example_produces_a_valid_module() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut dirs = vec![root];
    let mut compiled = 0;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "ox") {
                let src = std::fs::read_to_string(&path).unwrap();
                let parsed = oxeon_syntax::parse(&src);
                let res = oxeon_types::resolve(&parsed.file, &src);
                let types = oxeon_types::check(&parsed.file, &res);
                let out = generate(&parsed.file, &res, &types);
                wasmparser::Validator::new()
                    .validate_all(&out.wasm)
                    .unwrap_or_else(|e| panic!("{}: invalid module: {e}", path.display()));
                compiled += out.exports.len();
            }
        }
    }
    // Some example functions are plain arithmetic (`add`, `fib`, ...).
    assert!(compiled >= 3, "only {compiled} example functions compiled");
}

impl Run {
    fn memory(&mut self) -> wasmtime::Memory {
        self.instance
            .get_memory(&mut self.store, "memory")
            .expect("exported memory")
    }

    fn write_f32(&mut self, at: usize, v: f32) {
        let mem = self.memory();
        mem.write(&mut self.store, at, &v.to_le_bytes()).unwrap();
    }

    fn read_f32(&mut self, at: usize) -> f32 {
        let mem = self.memory();
        let mut b = [0u8; 4];
        mem.read(&self.store, at, &mut b).unwrap();
        f32::from_le_bytes(b)
    }
}

#[test]
fn struct_layouts_fields_and_methods() {
    let src = "struct Vec2 { x: f32, y: f32 }\n\
               struct Mixed { flag: bool, count: u16, big: u64, ratio: f32 }\n\
               impl Vec2 {\n\
                   fn length_squared(&self) -> f32 { self.x * self.x + self.y * self.y }\n\
                   fn scale(&mut self, k: f32) { self.x *= k; self.y = self.y * k; }\n\
               }";
    let out = build(src);
    let vec2 = out.layouts.iter().find(|l| l.name == "Vec2").unwrap();
    assert_eq!((vec2.size, vec2.align), (8, 4));
    // Fields keep their order, each aligned to its own size.
    let mixed = out.layouts.iter().find(|l| l.name == "Mixed").unwrap();
    let offsets: Vec<(&str, u32)> = mixed
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.offset))
        .collect();
    assert_eq!(
        offsets,
        [("flag", 0), ("count", 2), ("big", 8), ("ratio", 16)]
    );
    assert_eq!((mixed.size, mixed.align), (24, 8));

    let mut r = Run::new(src);
    r.write_f32(64, 3.0);
    r.write_f32(68, 4.0);
    assert_eq!(r.call::<i32, f32>("Vec2::length_squared", 64), 25.0);
    r.call::<(i32, f32), ()>("Vec2::scale", (64, 2.0));
    assert_eq!((r.read_f32(64), r.read_f32(68)), (6.0, 8.0));
}

const REGEN: &str = "struct Health(f32);\n\
    struct Regen { per_sec: f32 }\n\
    struct Time { delta: f32, elapsed: f32 }\n\
    impl Time { fn delta_secs(&self) -> f32 { self.delta } }\n\
    fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {\n\
        for (mut hp, regen) in &mut q {\n\
            hp.0 += regen.per_sec * time.delta_secs();\n\
        }\n\
    }\n\
    fn report(q: Query<&Health>) {}\n\
    pub fn plugin(app: &mut App) {\n\
        app.add_systems(Update, regen);\n\
    }";

#[test]
fn systems_are_described_for_the_host() {
    let out = build(REGEN);
    let regen = out
        .systems
        .iter()
        .find(|s| s.name == "regen")
        .expect("regen is a system");
    assert_eq!(regen.schedule.as_deref(), Some("Update"));
    assert_eq!(
        regen.params,
        [
            SystemParam::Res {
                ty: "Time".into(),
                mutable: false
            },
            SystemParam::Query {
                row_size: 8,
                components: vec![
                    QueryComponent {
                        ty: "Health".into(),
                        mutable: true,
                        offset: 0
                    },
                    QueryComponent {
                        ty: "Regen".into(),
                        mutable: false,
                        offset: 4
                    },
                ],
            },
        ]
    );
    // `report` is a system, but `plugin` doesn't add it anywhere.
    let report = out.systems.iter().find(|s| s.name == "report").unwrap();
    assert_eq!(report.schedule, None);
    assert!(out.notes.iter().any(|n| {
        n.message
            .contains("`report` is a system, but `plugin` doesn't add it")
    }));
}

#[test]
fn running_a_system_the_way_the_host_does() {
    let mut r = Run::new(REGEN);
    // Time at 0: delta 0.5 s.
    r.write_f32(0, 0.5);
    r.write_f32(4, 10.0);
    // Three rows of (Health, Regen) from 16: health 10/20/30, regen 2/4/6 per second.
    for (i, (hp, rate)) in [(10.0, 2.0), (20.0, 4.0), (30.0, 6.0)]
        .into_iter()
        .enumerate()
    {
        r.write_f32(16 + i * 8, hp);
        r.write_f32(16 + i * 8 + 4, rate);
    }
    r.call::<(i32, i32, i32), ()>("regen", (0, 16, 3));
    let healths: Vec<f32> = (0..3).map(|i| r.read_f32(16 + i * 8)).collect();
    assert_eq!(healths, [11.0, 22.0, 33.0]);
    // Regen (read-only in the query) is untouched.
    assert_eq!(r.read_f32(16 + 4), 2.0);
}

/// Control flow that stresses rebuilding structured WebAssembly from the
/// MIR's graph: nested loops, labeled `break`/`continue`, `break` values,
/// returns from deep inside loops, and dead code. Each function is checked
/// against the same logic in Rust.
#[test]
fn tangled_control_flow() {
    let mut run = Run::new(
        "fn nested(n: i32) -> i32 {\n\
             let mut total = 0;\n\
             'outer: for i in 0..n {\n\
                 let mut j = 0;\n\
                 while j < n {\n\
                     j += 1;\n\
                     if j == i { continue 'outer; }\n\
                     if i * j > 20 { break 'outer; }\n\
                     if (i + j) % 3 == 0 || j == 2 { continue; }\n\
                     total += i * j;\n\
                 }\n\
             }\n\
             total\n\
         }\n\
         fn find(limit: i32) -> i32 {\n\
             let found = 'search: loop {\n\
                 let mut a = 1;\n\
                 loop {\n\
                     let mut b = a;\n\
                     while b < limit {\n\
                         if a * a + b * b == 25 * 25 { break 'search a * 100 + b; }\n\
                         b += 1;\n\
                     }\n\
                     a += 1;\n\
                     if a >= limit { break 'search -1; }\n\
                 }\n\
             };\n\
             found\n\
         }\n\
         fn early(n: i32) -> i32 {\n\
             let mut i = 0;\n\
             loop {\n\
                 if i > 3 {\n\
                     for k in 0..10 { if k * i > n { return k; } }\n\
                     return -1;\n\
                 }\n\
                 i += 1;\n\
             }\n\
         }\n\
         fn dead(x: i32) -> i32 { if x > 0 { return 1; } else { return 2; } }\n\
         fn grade(score: u32) -> u32 {\n\
             if score >= 90 { 4 } else if score >= 80 { 3 } else if score >= 70 { 2 } else if score >= 60 { 1 } else { 0 }\n\
         }",
    );
    let nested = |n: i32| {
        let mut total = 0;
        'outer: for i in 0..n {
            let mut j = 0;
            while j < n {
                j += 1;
                if j == i {
                    continue 'outer;
                }
                if i * j > 20 {
                    break 'outer;
                }
                if (i + j) % 3 == 0 || j == 2 {
                    continue;
                }
                total += i * j;
            }
        }
        total
    };
    for n in [0, 1, 2, 5, 9, 30] {
        assert_eq!(run.call::<i32, i32>("nested", n), nested(n), "nested({n})");
    }
    assert_eq!(run.call::<i32, i32>("find", 30), 7 * 100 + 24);
    assert_eq!(run.call::<i32, i32>("find", 10), -1);
    let early = |n: i32| (0..10).find(|k| k * 4 > n).unwrap_or(-1);
    for n in [0, 5, 13, 50] {
        assert_eq!(run.call::<i32, i32>("early", n), early(n), "early({n})");
    }
    assert_eq!(run.call::<i32, i32>("dead", 5), 1);
    assert_eq!(run.call::<i32, i32>("dead", -5), 2);
    let grades: Vec<u32> = [95, 85, 75, 65, 10]
        .into_iter()
        .map(|s| run.call::<u32, u32>("grade", s))
        .collect();
    assert_eq!(grades, [4, 3, 2, 1, 0]);
}
