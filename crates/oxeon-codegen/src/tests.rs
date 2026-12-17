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
    let out = generate(&parsed.file, &res, &types, src.len());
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
        // A panic (an overflow check's) traps.
        let mut linker = wasmtime::Linker::new(&engine);
        linker
            .define_unknown_imports_as_traps(&module)
            .expect("imports defined");
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("module instantiates");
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
        "fn helper(a: f32) -> f32 { a + 1.0 }\n\
         fn calls_method(a: f32) -> f32 { a.sqrt() }\n\
         fn calls_skipped(a: f32) -> f32 { calls_method(a) }",
    );
    assert_eq!(out.exports, ["helper"]);
    let notes: Vec<&str> = out.notes.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(
        notes,
        [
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
                let out = generate(&parsed.file, &res, &types, src.len());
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
    let vec2 = out
        .layouts
        .iter()
        .find(|l| l.name == "crate::Vec2")
        .unwrap();
    assert_eq!((vec2.size, vec2.align), (8, 4));
    // Fields keep their order, each aligned to its own size.
    let mixed = out
        .layouts
        .iter()
        .find(|l| l.name == "crate::Mixed")
        .unwrap();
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
                ty: "crate::Time".into(),
                mutable: false
            },
            SystemParam::Query {
                row_size: 8,
                components: vec![
                    QueryComponent {
                        ty: "crate::Health".into(),
                        mutable: true,
                        offset: 0
                    },
                    QueryComponent {
                        ty: "crate::Regen".into(),
                        mutable: false,
                        offset: 4
                    },
                ],
                with: vec![],
                without: vec![],
                changed: vec![],
                added: vec![],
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

/// `Commands` parameters, `Entity` in queries and query filters, and the
/// host imports a module uses only when it needs them.
#[test]
fn commands_entities_and_filters() {
    let src = "struct Health(f32);\n\
         struct Regen { per_sec: f32 }\n\
         struct Boss;\n\
         #[derive(Clone, Copy)] #[lang = \"entity\"] struct Entity { bits: u64 }\n\
         struct Commands { unused: u8 }\n\
         struct EntityCommands { entity: Entity }\n\
         impl Commands {\n\
             fn spawn<B>(&mut self, bundle: B) -> EntityCommands { panic!() }\n\
             fn entity(&mut self, entity: Entity) -> EntityCommands { EntityCommands { entity } }\n\
         }\n\
         impl EntityCommands {\n\
             fn insert<B>(self, bundle: B) -> EntityCommands { panic!() }\n\
             fn despawn(self) { panic!() }\n\
         }\n\
         fn wave(mut commands: Commands) { commands.spawn((Health(1.0), Regen { per_sec: 2.0 })).insert(Boss); }\n\
         fn reap(mut commands: Commands, q: Query<(Entity, &Health), (With<Regen>, Without<Boss>)>) {\n\
             for (e, hp) in &q { if hp.0 <= 0.0 { commands.entity(e).despawn(); } }\n\
         }\n\
         fn plain(x: i32) -> i32 { x }";
    let out = build(src);
    assert!(
        out.notes.is_empty(),
        "{:?}",
        out.notes.iter().map(|n| &n.message).collect::<Vec<_>>()
    );
    assert_eq!(
        out.command_components,
        ["crate::Health", "crate::Regen", "crate::Boss"]
    );
    let reap = out.systems.iter().find(|s| s.name == "reap").unwrap();
    assert_eq!(
        reap.params,
        [
            SystemParam::Commands,
            SystemParam::Query {
                row_size: 16,
                components: vec![
                    QueryComponent {
                        ty: "crate::Entity".into(),
                        mutable: false,
                        offset: 0
                    },
                    QueryComponent {
                        ty: "crate::Health".into(),
                        mutable: false,
                        offset: 8
                    },
                ],
                with: vec!["crate::Regen".into()],
                without: vec!["crate::Boss".into()],
                changed: vec![],
                added: vec![],
            },
        ]
    );
    // The module imports exactly the host functions it calls (`panic` for
    // the stubs' `panic!()`).
    let module = wasmtime::Module::new(&Engine::default(), &out.wasm).unwrap();
    let imports: Vec<String> = module.imports().map(|i| i.name().to_owned()).collect();
    assert_eq!(imports, ["panic", "spawn", "insert", "despawn"]);
    // A module without commands imports nothing, so it runs without a host.
    let mut run = Run::new("fn plain(x: i32) -> i32 { x * 2 }");
    assert_eq!(run.call::<i32, i32>("plain", 4), 8);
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

/// Enums, `match`, patterns, and structs and tuples by value: built on the
/// stack, passed to and returned from functions, matched and destructured.
#[test]
fn enums_match_and_values() {
    let mut run = Run::new(
        "#[derive(Clone, Copy)]\n\
         struct Point { x: i32, y: i32 }\n\
         enum Shape { Dot, Circle(i32), Rect { w: i32, h: i32 }, Line(Point, Point) }\n\
         enum Op { Push(i32), Add, Mul, Neg, Halt }\n\
         impl Point {\n\
             fn new(x: i32, y: i32) -> Point { Point { x, y } }\n\
             fn manhattan(&self) -> i32 { abs(self.x) + abs(self.y) }\n\
             fn shifted(self, by: i32) -> Point { Point { x: self.x + by, y: self.y + by } }\n\
         }\n\
         fn abs(v: i32) -> i32 { if v < 0 { -v } else { v } }\n\
         fn area(s: Shape) -> i32 {\n\
             match s {\n\
                 Shape::Dot => 0,\n\
                 Shape::Circle(r) if r > 100 => -1,\n\
                 Shape::Circle(r) => 3 * r * r,\n\
                 Shape::Rect { w, h: 0 } => w,\n\
                 Shape::Rect { w, h } => w * h,\n\
                 Shape::Line(a, Point { x, .. }) => abs(x - a.x),\n\
             }\n\
         }\n\
         fn make(kind: i32, n: i32) -> Shape {\n\
             match kind {\n\
                 0 => Shape::Dot,\n\
                 1 => Shape::Circle(n),\n\
                 2 | 3 => Shape::Rect { w: n, h: kind - 2 },\n\
                 _ => Shape::Line(Point::new(1, 1), Point::new(n, 0).shifted(1)),\n\
             }\n\
         }\n\
         fn shape_area(kind: i32, n: i32) -> i32 { area(make(kind, n)) }\n\
         fn classify(n: i32) -> i32 {\n\
             match n { i32::MIN..=-1 => -1, 0 => 0, 1..=9 => 1, 10 | 20 | 30 => 2, _ => 3 }\n\
         }\n\
         fn swap_sum(a: i32, b: i32) -> i32 {\n\
             let pair = (a, b);\n\
             let (x, y) = flip(pair);\n\
             x * 10 + y\n\
         }\n\
         fn flip(p: (i32, i32)) -> (i32, i32) { (p.1, p.0) }\n\
         fn step(op: &Op, acc: i32, top: i32) -> i32 {\n\
             match op { Op::Push(v) => *v, Op::Add => acc + top, Op::Mul => acc * top, Op::Neg => -top, Op::Halt => top }\n\
         }\n\
         fn run_ops(a: i32, b: i32) -> i32 {\n\
             let ops = (Op::Push(a), Op::Push(b), Op::Add, Op::Neg);\n\
             let mut top = 0;\n\
             let mut acc = 0;\n\
             acc = step(&ops.0, acc, top); top = acc;\n\
             let second = step(&ops.1, acc, top);\n\
             top = step(&ops.2, acc, second);\n\
             step(&ops.3, acc, top)\n\
         }\n\
         fn if_let(kind: i32, n: i32) -> i32 {\n\
             let s = make(kind, n);\n\
             if let Shape::Circle(r) = s { r } else if let Shape::Rect { w, .. } = s { w * 100 } else { -7 }\n\
         }\n\
         fn countdown(n: i32) -> i32 {\n\
             let mut s = Shape::Circle(n);\n\
             let mut steps = 0;\n\
             while let Shape::Circle(r) = s {\n\
                 s = if r > 0 { Shape::Circle(r - 1) } else { Shape::Dot };\n\
                 steps += 1;\n\
             }\n\
             steps\n\
         }\n\
         fn let_else(kind: i32) -> i32 {\n\
             let Shape::Circle(r) = make(kind, 5) else { return -1; };\n\
             r\n\
         }\n\
         fn dist(x: i32, y: i32) -> i32 { let p = Point::new(x, y); p.manhattan() }",
    );
    let area = |kind: i32, n: i32| -> i32 {
        match kind {
            0 => 0,
            1 if n > 100 => -1,
            1 => 3 * n * n,
            2 => n,
            3 => n,
            _ => (n + 1 - 1).abs(),
        }
    };
    for (kind, n) in [(0, 4), (1, 5), (1, 500), (2, 7), (3, 7), (4, 9)] {
        assert_eq!(
            run.call::<(i32, i32), i32>("shape_area", (kind, n)),
            area(kind, n),
            "shape_area({kind}, {n})"
        );
    }
    let classes: Vec<i32> = [-5, 0, 7, 20, 25]
        .into_iter()
        .map(|n| run.call::<i32, i32>("classify", n))
        .collect();
    assert_eq!(classes, [-1, 0, 1, 2, 3]);
    assert_eq!(run.call::<(i32, i32), i32>("swap_sum", (3, 4)), 43);
    assert_eq!(run.call::<(i32, i32), i32>("run_ops", (6, 7)), -13);
    assert_eq!(run.call::<(i32, i32), i32>("if_let", (1, 9)), 9);
    assert_eq!(run.call::<(i32, i32), i32>("if_let", (2, 9)), 900);
    assert_eq!(run.call::<(i32, i32), i32>("if_let", (0, 9)), -7);
    assert_eq!(run.call::<i32, i32>("countdown", 3), 4);
    assert_eq!(run.call::<i32, i32>("let_else", 1), 5);
    assert_eq!(run.call::<i32, i32>("let_else", 0), -1);
    assert_eq!(run.call::<(i32, i32), i32>("dist", (-3, 4)), 7);
}

/// Each call with a struct or tuple local takes a stack frame. Running out
/// of stack traps (the stack pointer wraps below zero, out of bounds)
/// instead of overwriting the host's data above the stack.
#[test]
fn stack_overflow_traps() {
    let mut run = Run::new(
        "fn deep(n: i32) -> i32 {\n\
             let p = (n, 1);\n\
             if n == 0 { 0 } else { deep(n - 1) + p.1 }\n\
         }",
    );
    assert_eq!(run.call::<i32, i32>("deep", 1000), 1000);
    let f = run
        .instance
        .get_typed_func::<i32, i32>(&mut run.store, "deep")
        .unwrap();
    assert!(
        f.call(&mut run.store, 1_000_000).is_err(),
        "runaway recursion traps"
    );
}

/// Generic enums and structs, one layout per instantiation, and `?`.
#[test]
fn generic_enums_and_question_mark() {
    let mut run = Run::new(
        "#[lang = \"option\"] enum Option<T> { #[lang = \"none\"] None, #[lang = \"some\"] Some(T) }\n\
         #[lang = \"result\"] enum Result<T, E> { #[lang = \"ok\"] Ok(T), #[lang = \"err\"] Err(E) }\n\
         use Option::{None, Some};\n\
         use Result::{Ok, Err};\n\
         struct Pair<A, B> { a: A, b: B }\n\
         struct Point { x: i64, y: i64 }\n\
         fn half(x: i32) -> Option<i32> { if x % 2 == 0 { Some(x / 2) } else { None } }\n\
         fn quarter(x: i32) -> Option<i32> { let h = half(x)?; half(h) }\n\
         fn or(o: Option<i32>, d: i32) -> i32 { match o { Some(v) => v, None => d } }\n\
         fn quarter_or(x: i32) -> i32 { or(quarter(x), -1) }\n\
         fn checked_div(a: i64, b: i64) -> Result<i64, u8> { if b == 0 { Err(7) } else { Ok(a / b) } }\n\
         fn ratio(a: i64, b: i64, c: i64) -> Result<i64, u8> { let x = checked_div(a, b)?; let y = checked_div(x, c)?; Ok(y + 1) }\n\
         fn ratio_code(a: i64, b: i64, c: i64) -> i64 {\n\
             match ratio(a, b, c) { Ok(v) => v, Err(code) => -(code as i64) }\n\
         }\n\
         fn find(limit: i64) -> Option<Point> {\n\
             let mut x = 0;\n\
             while x < limit { if x * x > 50 { return Some(Point { x, y: x * 2 }); } x += 1; }\n\
             None\n\
         }\n\
         fn found_y(limit: i64) -> i64 { if let Some(p) = find(limit) { p.y } else { 0 } }\n\
         fn pair_sum(n: u8) -> u32 {\n\
             let p = Pair { a: n, b: Pair { a: n as u32 * 1000, b: Some(true) } };\n\
             let bonus = match p.b.b { Some(true) => 1, _ => 0 };\n\
             p.a as u32 + p.b.a + bonus\n\
         }",
    );
    let q = |x: i32| if x % 4 == 0 { x / 4 } else { -1 };
    for x in [8, 6, 7, 0, -12] {
        assert_eq!(
            run.call::<i32, i32>("quarter_or", x),
            q(x),
            "quarter_or({x})"
        );
    }
    assert_eq!(
        run.call::<(i64, i64, i64), i64>("ratio_code", (100, 5, 2)),
        11
    );
    assert_eq!(
        run.call::<(i64, i64, i64), i64>("ratio_code", (100, 0, 2)),
        -7
    );
    assert_eq!(
        run.call::<(i64, i64, i64), i64>("ratio_code", (100, 5, 0)),
        -7
    );
    assert_eq!(run.call::<i64, i64>("found_y", 100), 16);
    assert_eq!(run.call::<i64, i64>("found_y", 5), 0);
    assert_eq!(run.call::<u32, u32>("pair_sum", 3), 3004);
}

/// Generic functions and methods are compiled once per set of type
/// arguments they're called with.
#[test]
fn generic_functions_are_monomorphized() {
    let src = "#[lang = \"option\"] enum Option<T> { #[lang = \"none\"] None, #[lang = \"some\"] Some(T) }\n\
         use Option::{None, Some};\n\
         struct Pair<A, B> { a: A, b: B }\n\
         struct Stack<T> { top: T, below: Option<T>, len: u32 }\n\
         fn larger<T>(a: T, b: T) -> T { if a > b { a } else { b } }\n\
         fn swap<A, B>(p: Pair<A, B>) -> Pair<B, A> { Pair { a: p.b, b: p.a } }\n\
         fn first_some<T>(a: Option<T>, b: Option<T>) -> Option<T> {\n\
             match a { Some(v) => Some(v), None => b }\n\
         }\n\
         fn or_else<T>(o: Option<T>, d: T) -> T { match first_some(o, None) { Some(v) => v, None => d } }\n\
         impl<T> Stack<T> {\n\
             fn new(top: T) -> Stack<T> { Stack { top, below: None, len: 1 } }\n\
             fn push(self, v: T) -> Stack<T> { Stack { top: v, below: Some(self.top), len: self.len + 1 } }\n\
             fn peek(&self) -> &T { &self.top }\n\
             fn size(&self) -> u32 { self.len }\n\
         }\n\
         fn larger_i32(a: i32, b: i32) -> i32 { larger(a, b) }\n\
         fn larger_f64(a: f64, b: f64) -> f64 { larger(a, b) }\n\
         fn larger_u8(a: u32, b: u32) -> u32 { larger(a as u8, b as u8) as u32 }\n\
         fn swapped(x: i64, y: bool) -> i64 { let p = swap(Pair { a: x, b: y }); if p.a { p.b } else { -p.b } }\n\
         fn defaults(x: i32, have: bool) -> i32 {\n\
             let o = if have { Some(x) } else { None };\n\
             or_else(o, -1) + or_else(Some(1.5), 0.0) as i32\n\
         }\n\
         fn stack(a: i32, b: i32) -> i32 {\n\
             let s = Stack::new(a).push(b);\n\
             let below = match s.below { Some(v) => v, None => 0 };\n\
             *s.peek() * 100 + below * 10 + s.size() as i32\n\
         }";
    let out = build(src);
    // One instance per set of type arguments used, none exported.
    assert!(
        out.exports.iter().all(|e| !e.contains("::<")),
        "{:?}",
        out.exports
    );
    assert!(
        out.notes.is_empty(),
        "{:?}",
        out.notes.iter().map(|n| &n.message).collect::<Vec<_>>()
    );
    let mut run = Run::new(src);
    assert_eq!(run.call::<(i32, i32), i32>("larger_i32", (-3, 2)), 2);
    assert_eq!(run.call::<(f64, f64), f64>("larger_f64", (2.5, -1.0)), 2.5);
    assert_eq!(run.call::<(u32, u32), u32>("larger_u8", (200, 300)), 200);
    assert_eq!(run.call::<(i64, i32), i64>("swapped", (9, 1)), 9);
    assert_eq!(run.call::<(i64, i32), i64>("swapped", (9, 0)), -9);
    assert_eq!(run.call::<(i32, i32), i32>("defaults", (5, 1)), 6);
    assert_eq!(run.call::<(i32, i32), i32>("defaults", (5, 0)), 0);
    assert_eq!(run.call::<(i32, i32), i32>("stack", (3, 7)), 732);
}

/// `MessageReader<M>` is passed like a query's rows; `MessageWriter<M>`
/// writes through the `oxeon.write` import.
#[test]
fn message_readers_and_writers() {
    let src = "struct Hit { damage: f32, crit: bool }\n\
         struct Killed { points: u32 }\n\
         struct MessageWriter<M> { unused: u8 }\n\
         impl<M> MessageWriter<M> { fn write(&mut self, message: M) { panic!() } }\n\
         fn react(mut hits: MessageReader<Hit>, mut out: MessageWriter<Killed>) {\n\
             for hit in hits.read() { if hit.crit { out.write(Killed { points: hit.damage as u32 }); } }\n\
         }";
    let out = build(src);
    assert!(
        out.notes.is_empty(),
        "{:?}",
        out.notes.iter().map(|n| &n.message).collect::<Vec<_>>()
    );
    let react = out.systems.iter().find(|s| s.name == "react").unwrap();
    assert_eq!(
        react.params,
        [
            SystemParam::Messages {
                ty: "crate::Hit".into(),
                row_size: 8
            },
            SystemParam::MessageWriter {
                ty: "crate::Killed".into()
            },
        ]
    );
    assert_eq!(out.command_components, ["crate::Killed"]);
    let module = wasmtime::Module::new(&Engine::default(), &out.wasm).unwrap();
    let imports: Vec<String> = module.imports().map(|i| i.name().to_owned()).collect();
    assert_eq!(imports, ["write"]);
}

/// A function taking `On<E>` first, which `plugin` adds with
/// `app.add_observer`, is an observer: its event is passed as a pointer,
/// and it's in no schedule (nor in the ambiguity check).
#[test]
fn observers() {
    let src = "struct Hit { damage: f32 }\n\
         struct Health { hp: f32 }\n\
         struct App { unused: u8 }\n\
         impl App { fn add_observer<S>(&mut self, s: S) -> &mut App { self } }\n\
         struct On<E> { event: E }\n\
         impl<E> On<E> { fn event(&self) -> &E { &self.event } }\n\
         fn on_hit(hit: On<Hit>, mut q: Query<&mut Health>) {\n\
             for mut h in &mut q { h.hp -= hit.event().damage; }\n\
         }\n\
         fn also(hit: On<Hit>, mut q: Query<&mut Health>) {\n\
             for mut h in &mut q { h.hp += hit.event().damage; }\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_observer(on_hit); app.add_observer(also); }";
    let out = build(src);
    assert!(
        out.notes.is_empty(),
        "{:?}",
        out.notes.iter().map(|n| &n.message).collect::<Vec<_>>()
    );
    let on_hit = out.systems.iter().find(|s| s.name == "on_hit").unwrap();
    assert_eq!(on_hit.schedule.as_deref(), Some(OBSERVER));
    assert_eq!(
        on_hit.params[0],
        SystemParam::On {
            ty: "crate::Hit".into(),
            lifecycle: false
        }
    );
}

/// A function a system observes an entity with
/// (`commands.entity(e).observe(on_hit)`) is an observer the host adds
/// when the command applies: [`ENTITY_OBSERVER`], in no schedule, named
/// in `observed` by the index the `observe` import gets.
#[test]
fn entity_observers() {
    let src = "struct Hit { damage: f32 }\n\
         struct Health { hp: f32 }\n\
         struct Entity { bits: u64 }\n\
         struct Commands { unused: u8 }\n\
         struct EntityCommands { entity: Entity }\n\
         impl Commands { fn entity(&mut self, entity: Entity) -> EntityCommands { EntityCommands { entity } } }\n\
         impl EntityCommands { fn observe<S>(self, observer: S) -> EntityCommands { self } }\n\
         struct On<E> { event: E }\n\
         impl<E> On<E> { fn event(&self) -> &E { &self.event } }\n\
         fn on_hit(hit: On<Hit>, mut q: Query<&mut Health>) {\n\
             for mut h in &mut q { h.hp -= hit.event().damage; }\n\
         }\n\
         fn watch(mut commands: Commands) { commands.entity(Entity { bits: 7 }).observe(on_hit); }";
    let out = build(src);
    assert!(
        out.notes.is_empty(),
        "{:?}",
        out.notes.iter().map(|n| &n.message).collect::<Vec<_>>()
    );
    let on_hit: Vec<_> = out.systems.iter().filter(|s| s.name == "on_hit").collect();
    assert_eq!(on_hit.len(), 1);
    assert_eq!(on_hit[0].schedule.as_deref(), Some(ENTITY_OBSERVER));
    let watch = out.systems.iter().find(|s| s.name == "watch").unwrap();
    assert_eq!(watch.schedule.as_deref(), Some("Update"));
    assert_eq!(out.observed, vec!["on_hit".to_owned()]);
}

/// A closure a system observes an entity with is compiled again as the
/// observer: its captures ([`SystemParam::Captures`], the closure value's
/// size) first, then its parameters as a system's.
#[test]
fn closure_entity_observers() {
    let src = "struct Hit { damage: f32 }\n\
         struct Health { hp: f32 }\n\
         struct Entity { bits: u64 }\n\
         struct Commands { unused: u8 }\n\
         struct EntityCommands { entity: Entity }\n\
         impl Commands { fn entity(&mut self, entity: Entity) -> EntityCommands { EntityCommands { entity } } }\n\
         impl EntityCommands { fn observe<S>(self, observer: S) -> EntityCommands { self } }\n\
         struct On<E> { event: E }\n\
         impl<E> On<E> { fn event(&self) -> &E { &self.event } }\n\
         fn watch(mut commands: Commands) {\n\
             let mut hits = 0u32;\n\
             let scale = 2.0f32;\n\
             commands.entity(Entity { bits: 7 }).observe(move |hit: On<Hit>, mut q: Query<&mut Health>| {\n\
                 hits += 1;\n\
                 for mut h in &mut q { h.hp -= hit.event().damage * scale; }\n\
             });\n\
         }";
    let out = build(src);
    assert!(
        out.notes.is_empty(),
        "{:?}",
        out.notes.iter().map(|n| &n.message).collect::<Vec<_>>()
    );
    assert_eq!(out.observed.len(), 1);
    let observer: Vec<_> = out
        .systems
        .iter()
        .filter(|s| s.name == out.observed[0])
        .collect();
    assert_eq!(observer.len(), 1, "{:?}", out.systems);
    assert_eq!(observer[0].schedule.as_deref(), Some(ENTITY_OBSERVER));
    assert_eq!(
        observer[0].params[0],
        SystemParam::Captures {
            size: 8,
            heap: crate::HeapShape::default(),
            drop: None
        }
    );
    assert!(matches!(&observer[0].params[1], SystemParam::On { ty, .. } if ty == "crate::Hit"));
    assert!(matches!(&observer[0].params[2], SystemParam::Query { .. }));
}

/// Numbers whose address is taken live in the stack frame, so `&x` works
/// for them too, including parameters.
#[test]
fn references_to_local_numbers() {
    let mut run = Run::new(
        "fn bump(x: &mut i32, by: i32) { *x += by; }\n\
         fn read(x: &i32) -> i32 { *x }\n\
         fn twice(start: i32) -> i32 {\n\
             let mut n = start;\n\
             bump(&mut n, 5);\n\
             bump(&mut n, read(&n));\n\
             n\n\
         }\n\
         fn param(mut p: i64) -> i64 { let r = &mut p; *r = *r * 3; p }",
    );
    assert_eq!(run.call::<i32, i32>("twice", 1), 12);
    assert_eq!(run.call::<i64, i64>("param", 7), 21);
}

/// A `&mut self` method called on a value changes that value (the receiver
/// is borrowed, not copied).
#[test]
fn methods_borrow_their_receiver() {
    let mut run = Run::new(
        "struct Counter { n: i32 }\n\
         impl Counter {\n\
             fn add(&mut self, k: i32) { self.n += k; }\n\
             fn get(&self) -> i32 { self.n }\n\
         }\n\
         fn count(start: i32) -> i32 {\n\
             let mut c = Counter { n: start };\n\
             c.add(5);\n\
             c.add(c.get());\n\
             c.n\n\
         }",
    );
    assert_eq!(run.call::<i32, i32>("count", 1), 12);
}

/// The host copies values in and out at its layouts' offsets; compiled code
/// reads them at its own. They must agree, nested structs included.
#[test]
fn host_layouts_match_compiled_layouts() {
    let src = "struct V { x: f32, y: f64 }\n\
               struct T { a: u8, v: V, b: u16, w: V }";
    let out = build(src);
    let t = out
        .layouts
        .iter()
        .find(|l| l.name == "crate::T")
        .expect("a layout for T");
    let fields: Vec<(&str, &str, u32)> = t
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.ty.as_str(), f.offset))
        .collect();
    assert_eq!(
        fields,
        [
            ("a", "u8", 0),
            ("v", "crate::V", 8),
            ("b", "u16", 24),
            ("w", "crate::V", 32)
        ]
    );
    assert_eq!((t.size, t.align), (48, 8));
    // The same offsets as code generation's own layout.
    let parsed = oxeon_syntax::parse(src);
    let res = oxeon_types::resolve(&parsed.file, src);
    let types = oxeon_types::check(&parsed.file, &res);
    let cx = oxeon_mir::Context::new(&parsed.file, &res, &types);
    let lcx = LayoutCx::new(&res, &cx.adts, &types.closures);
    let def = res
        .defs
        .iter()
        .position(|d| d.name == "T")
        .map(|i| DefId(i as u32))
        .unwrap();
    let layout = lcx.layout(&Ty::Adt(def, Vec::new())).unwrap();
    let compiled: Vec<(String, u32)> = layout
        .fields(None)
        .unwrap()
        .iter()
        .map(|f| (f.name.clone(), f.offset))
        .collect();
    let host: Vec<(String, u32)> = t
        .fields
        .iter()
        .map(|f| (f.name.clone(), f.offset))
        .collect();
    assert_eq!(compiled, host);
    assert_eq!((layout.size, layout.align), (t.size, t.align));
}

/// The function's body and each loop body charge their own instructions;
/// structure is free, and a nested loop's body isn't its parent's.
#[test]
fn fuel_costs_count_each_stretch() {
    use wasm_encoder::{BlockType, Instruction as I};
    let code = [
        I::I32Const(1),            // function: 1
        I::Loop(BlockType::Empty), // free; starts loop 1
        I::I32Const(2),            // loop 1: 1
        I::If(BlockType::Empty),   // loop 1: 2 (both arms count)
        I::Loop(BlockType::Empty), // free; starts loop 2
        I::I32Const(3),            // loop 2: 1
        I::Drop,                   // free
        I::End,                    // ends loop 2
        I::Else,
        I::Nop,
        I::End,         // ends the `if`
        I::Br(0),       // loop 1: 3
        I::End,         // ends loop 1
        I::I32Const(4), // function: 2
        I::Drop,
    ];
    assert_eq!(
        emit::fuel_charges(&code),
        [(None, 2), (Some(1), 3), (Some(4), 1)]
    );
}

/// A long arm of an `if` charges on its own, when it runs: a loop's way
/// out isn't charged on each turn.
#[test]
fn fuel_charges_long_arms_on_their_own() {
    use wasm_encoder::{BlockType, Instruction as I};
    let mut code = vec![
        I::Loop(BlockType::Empty), // starts the loop
        I::I32Const(1),            // loop: 1
        I::If(BlockType::Empty),   // loop: 2; starts the arm
        I::Br(1),                  // arm: 1 (short: the loop's)
        I::Else,                   // starts the other arm
    ];
    // A long way out of the loop: 20 instructions.
    for _ in 0..10 {
        code.push(I::I32Const(0));
        code.push(I::LocalSet(0));
    }
    code.extend([I::End, I::End]);
    assert_eq!(
        emit::fuel_charges(&code),
        [(None, 0), (Some(0), 3), (Some(4), 20)]
    );
}

/// An arm ending in `unreachable` (a panic's path) charges on its own,
/// when it runs, however short: a loop's turn that doesn't panic doesn't
/// pay for it. (Joined to the loop, the turn cost 5.)
#[test]
fn fuel_charges_panic_arms_when_they_run() {
    use wasm_encoder::{BlockType, Instruction as I};
    let code = [
        I::Loop(BlockType::Empty), // starts the loop
        I::I32Const(1),            // loop: 1
        I::If(BlockType::Empty),   // loop: 2; starts the arm
        I::I32Const(7),            // arm: 1
        I::Call(0),                // arm: 2
        I::Unreachable,            // free; the arm is a panic's
        I::End,                    // ends the `if`
        I::Br(0),                  // loop: 3
        I::End,                    // ends the loop
    ];
    assert_eq!(
        emit::fuel_charges(&code),
        [(None, 0), (Some(0), 3), (Some(2), 2)]
    );
}

/// A panic's arm with a loop and an `if` of its own in it (formatting the
/// message): the arm charges its code and its short nested arms when it
/// runs, its loop each turn, and the outer loop's turn none of it.
#[test]
fn fuel_charges_panic_arms_with_loops_and_ifs() {
    use wasm_encoder::{BlockType, Instruction as I};
    let code = [
        I::Loop(BlockType::Empty), // starts the outer loop
        I::I32Const(1),            // loop: 1
        I::If(BlockType::Empty),   // loop: 2; starts the panic's arm
        I::I32Const(7),            // arm: 1
        I::Loop(BlockType::Empty), // free; starts the arm's loop
        I::LocalGet(0),            // inner loop: 1
        I::BrIf(0),                // inner loop: 2
        I::End,                    // ends the inner loop
        I::I32Const(0),            // arm: 2
        I::If(BlockType::Empty),   // arm: 3
        I::Nop,                    // free
        I::Else,
        I::I32Const(1), // short: the arm's (4)
        I::Drop,        // free
        I::End,         // ends the nested `if`
        I::Call(0),     // arm: 5
        I::Unreachable, // free; the arm is a panic's
        I::End,         // ends the arm
        I::Br(0),       // loop: 3
        I::End,         // ends the outer loop
    ];
    assert_eq!(
        emit::fuel_charges(&code),
        [(None, 0), (Some(0), 3), (Some(2), 5), (Some(4), 2)]
    );
}

/// `local.set n; local.get n` leaves the value on the stack: both go when
/// that is the only read of `n`, `local.tee n` when there are others; code
/// in the ranges kept stays.
#[test]
fn values_set_and_read_at_once_stay_on_the_stack() {
    use wasm_encoder::Instruction as I;
    let mut code = vec![
        I::I32Const(1),
        I::LocalSet(0),
        I::LocalGet(0), // the only read of 0
        I::Drop,
        I::I32Const(2),
        I::LocalSet(1),
        I::LocalGet(1),
        I::LocalGet(1), // 1 is read again
        I::I32Add,
        I::LocalSet(2),
        I::LocalGet(2), // kept
        I::Drop,
    ];
    emit::forward_locals(&mut code, &[(9, 11)]);
    let want = [
        I::I32Const(1),
        I::Nop,
        I::Nop,
        I::Drop,
        I::I32Const(2),
        I::LocalTee(1),
        I::Nop,
        I::LocalGet(1),
        I::I32Add,
        I::LocalSet(2),
        I::LocalGet(2),
        I::Drop,
    ];
    assert_eq!(format!("{code:?}"), format!("{want:?}"));
}

/// `T::make(..)`: a trait's associated function through a generic bound,
/// for structs and primitive types.
#[test]
fn associated_functions_through_bounds() {
    let mut r = Run::new(
        "trait Make { fn make(n: u32) -> Self; fn size(&self) -> u32; }\n\
         struct Pair { a: u32, b: u32 }\n\
         impl Make for Pair { fn make(n: u32) -> Pair { Pair { a: n, b: n * 2 } } fn size(&self) -> u32 { self.a + self.b } }\n\
         impl Make for u32 { fn make(n: u32) -> u32 { n + 100 } fn size(&self) -> u32 { *self } }\n\
         fn build<T: Make>(n: u32) -> T { T::make(n) }\n\
         fn total<T: Make>(n: u32) -> u32 { let t: T = build(n); t.size() }\n\
         pub fn pair(n: u32) -> u32 { total::<Pair>(n) }\n\
         pub fn number(n: u32) -> u32 { build::<u32>(n) }",
    );
    assert_eq!(r.call::<u32, u32>("pair", 5), 15);
    assert_eq!(r.call::<u32, u32>("number", 5), 105);
}

/// `&r` where `r: &T` passes as `&T`, and `&mut m` where `m: &mut T` as
/// `&mut T`: Rust's deref coercion, as with `&res` for a `Res<T>`.
#[test]
fn references_to_references_coerce() {
    let mut r = Run::new(
        "struct Count { n: u32 }\n\
         fn read(c: &Count) -> u32 { c.n }\n\
         fn bump(c: &mut Count) { c.n += 1; }\n\
         fn through(c: &mut Count) -> u32 { bump(&mut c); bump(&mut c); read(&c) }\n\
         pub fn run() -> u32 { let mut c = Count { n: 40 }; through(&mut c) }",
    );
    assert_eq!(r.call::<(), u32>("run", ()), 42);
}

/// [`build`] for a module whose memory threads share.
fn build_threads(src: &str) -> Output {
    let parsed = oxeon_syntax::parse(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let res = oxeon_types::resolve(&parsed.file, src);
    let types = oxeon_types::check(&parsed.file, &res);
    assert!(types.diagnostics.is_empty(), "{:?}", types.diagnostics);
    let cx = oxeon_mir::Context::new(&parsed.file, &res, &types);
    let options = CodegenOptions {
        threads: true,
        ..CodegenOptions::default()
    };
    let out = generate_with_options(&cx, &parsed.file, &res, &types, src.len(), options);
    let mut features = wasmparser::WasmFeatures::default();
    features.insert(wasmparser::WasmFeatures::THREADS);
    wasmparser::Validator::new_with_features(features)
        .validate_all(&out.wasm)
        .expect("generated module is valid");
    out
}

/// What the threads tests' host functions saw.
#[derive(Default)]
struct ThreadsHost {
    refuels: u32,
    overflowed: bool,
}

/// A threads module's instances, each on its own store, sharing a memory.
struct Shared {
    engine: Engine,
    module: wasmtime::Module,
    memory: wasmtime::SharedMemory,
    linker: wasmtime::Linker<ThreadsHost>,
}

impl Shared {
    fn new(out: &Output) -> Self {
        let mut config = wasmtime::Config::new();
        config.wasm_threads(true).shared_memory(true);
        let engine = Engine::new(&config).unwrap();
        let module = wasmtime::Module::new(&engine, &out.wasm).expect("module compiles");
        let memory =
            wasmtime::SharedMemory::new(&engine, wasmtime::MemoryType::shared(32, 1024).unwrap())
                .expect("a shared memory");
        let mut linker = wasmtime::Linker::new(&engine);
        linker.define_unknown_imports_as_traps(&module).unwrap();
        linker.allow_shadowing(true);
        linker
            .func_wrap("oxeon", "out_of_memory", |_: u32| -> wasmtime::Result<()> {
                Err(wasmtime::Error::msg("out of memory"))
            })
            .unwrap();
        linker
            .func_wrap(
                "oxeon",
                "refuel",
                |mut caller: wasmtime::Caller<'_, ThreadsHost>| -> wasmtime::Result<()> {
                    caller.data_mut().refuels += 1;
                    let fuel = caller
                        .get_export("oxeon_fuel")
                        .unwrap()
                        .into_global()
                        .unwrap();
                    fuel.set(&mut caller, wasmtime::Val::I64(1_000))?;
                    Ok(())
                },
            )
            .unwrap();
        linker
            .func_wrap(
                "oxeon",
                "stack_overflow",
                |mut caller: wasmtime::Caller<'_, ThreadsHost>| {
                    caller.data_mut().overflowed = true;
                },
            )
            .unwrap();
        Shared {
            engine,
            module,
            memory,
            linker,
        }
    }

    fn instance(&self) -> (Store<ThreadsHost>, Instance) {
        let mut store = Store::new(&self.engine, ThreadsHost::default());
        let mut linker = self.linker.clone();
        linker
            .define(&store, "env", "memory", self.memory.clone())
            .unwrap();
        let instance = linker
            .instantiate(&mut store, &self.module)
            .expect("module instantiates");
        (store, instance)
    }
}

const THREAD_INTRINSICS: &str = "#[intrinsic] fn __alloc(size: usize, align: usize) -> usize;\n\
     #[intrinsic] fn __free(ptr: usize, size: usize, align: usize);\n\
     #[intrinsic] fn __atomic_add<T>(addr: usize, value: T) -> T;\n\
     #[intrinsic] fn __atomic_load<T>(addr: usize) -> T;\n\
     #[intrinsic] fn __atomic_cmpxchg<T>(addr: usize, expected: T, new: T) -> T;\n\
     #[intrinsic] fn __write<T>(addr: usize, value: T);\n\
     #[intrinsic] fn __read<T>(addr: usize) -> T;\n";

/// Threads allocate and free at once from one heap, and count with an
/// atomic add: no block is handed to two threads, and no count is lost.
#[test]
fn threads_share_the_allocator_and_atomics() {
    let src = format!(
        "{THREAD_INTRINSICS}\
         fn counter() -> usize {{ let p = __alloc(8, 8); __write::<u64>(p, 0); p }}\n\
         fn count(p: usize) -> u64 {{ __atomic_load::<u64>(p) }}\n\
         fn churn(p: usize, n: u32, tag: u32) -> u32 {{\n\
             let mut bad = 0;\n\
             let mut i = 0;\n\
             while i < n {{\n\
                 let size = 16 << (i % 6) as usize;\n\
                 let a = __alloc(size, 8);\n\
                 let b = __alloc(24, 4);\n\
                 __write::<u32>(a, tag);\n\
                 __write::<u32>(a + size - 4, tag);\n\
                 __write::<u32>(b, tag + 1);\n\
                 __atomic_add::<u64>(p, 1);\n\
                 if __read::<u32>(a) != tag || __read::<u32>(a + size - 4) != tag || __read::<u32>(b) != tag + 1 {{ bad += 1; }}\n\
                 __free(b, 24, 4);\n\
                 __free(a, size, 8);\n\
                 i += 1;\n\
             }}\n\
             bad\n\
         }}\n\
         fn swap_in(p: usize, old: u32, new: u32) -> u32 {{ __atomic_cmpxchg::<u32>(p, old, new) }}"
    );
    let out = build_threads(&src);
    let shared = std::sync::Arc::new(Shared::new(&out));
    let (mut store, main) = shared.instance();
    for setup in ["oxeon_init", "oxeon_threads_on"] {
        main.get_typed_func::<(), ()>(&mut store, setup)
            .unwrap()
            .call(&mut store, ())
            .unwrap();
    }
    let counter = main
        .get_typed_func::<(), u32>(&mut store, "counter")
        .unwrap()
        .call(&mut store, ())
        .unwrap();
    const TURNS: u32 = 20_000;
    let threads: Vec<_> = (0..4u32)
        .map(|t| {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let (mut store, instance) = shared.instance();
                instance
                    .get_typed_func::<(u32, u32, u32), u32>(&mut store, "churn")
                    .unwrap()
                    .call(&mut store, (counter, TURNS, t * 16))
                    .unwrap()
            })
        })
        .collect();
    for t in threads {
        assert_eq!(t.join().unwrap(), 0, "a block was handed out twice");
    }
    let count = main
        .get_typed_func::<u32, u64>(&mut store, "count")
        .unwrap()
        .call(&mut store, counter)
        .unwrap();
    assert_eq!(count, 4 * u64::from(TURNS));
    // A compare-exchange: replaced only when the value is the one expected.
    let swap = main
        .get_typed_func::<(u32, u32, u32), u32>(&mut store, "swap_in")
        .unwrap();
    assert_eq!(swap.call(&mut store, (counter, 1, 7)).unwrap(), 80_000);
    assert_eq!(swap.call(&mut store, (counter, 80_000, 7)).unwrap(), 80_000);
    assert_eq!(swap.call(&mut store, (counter, 80_000, 9)).unwrap(), 7);
}

/// A thread's frames are checked against its stack's limit: past it, the
/// host is told of the overflow, then it traps.
#[test]
fn threads_stacks_have_limits() {
    let out = build_threads(
        "fn deep(n: i32) -> i32 {\n\
             let p = (n, 1);\n\
             if n == 0 { 0 } else { deep(n - 1) + p.1 }\n\
         }",
    );
    let shared = Shared::new(&out);
    let (mut store, instance) = shared.instance();
    let deep = instance
        .get_typed_func::<i32, i32>(&mut store, "deep")
        .unwrap();
    assert_eq!(deep.call(&mut store, 100).unwrap(), 100);
    let limit = instance
        .get_global(&mut store, "oxeon_stack_limit")
        .unwrap();
    let top = instance.get_global(&mut store, "oxeon_stack").unwrap();
    let sp = top.get(&mut store).i32().unwrap();
    limit
        .set(&mut store, wasmtime::Val::I32(sp - 4096))
        .unwrap();
    assert_eq!(deep.call(&mut store, 10).unwrap(), 10);
    assert!(!store.data().overflowed);
    assert!(deep.call(&mut store, 1000).is_err());
    assert!(store.data().overflowed, "the host is told");
}

/// Out of fuel, a threads module asks the host for more instead of
/// trapping.
#[test]
fn threads_refuel() {
    let out = build_threads(
        "fn sum(n: u64) -> u64 {\n\
             let mut s = 0;\n\
             let mut i = 0;\n\
             while i < n { s += i; i += 1; }\n\
             s\n\
         }",
    );
    let shared = Shared::new(&out);
    let (mut store, instance) = shared.instance();
    let fuel = instance.get_global(&mut store, "oxeon_fuel").unwrap();
    fuel.set(&mut store, wasmtime::Val::I64(10)).unwrap();
    let sum = instance
        .get_typed_func::<u64, u64>(&mut store, "sum")
        .unwrap();
    assert_eq!(sum.call(&mut store, 10_000).unwrap(), 49_995_000);
    assert!(store.data().refuels > 10, "{}", store.data().refuels);
}

/// A system's name, schedule and the systems it runs after.
type Planned = (String, Option<String>, Vec<String>);

/// What `plugin` adds, read with [`build`]: each system's schedules and the
/// systems it runs after, and the notes' messages.
fn plan_of(src: &str) -> (Vec<Planned>, Vec<String>) {
    let out = build(src);
    let mut systems: Vec<_> = out
        .systems
        .iter()
        .map(|s| (s.name.clone(), s.schedule.clone(), s.after.clone()))
        .collect();
    systems.sort();
    // (Without the library, `plugin` and its helpers aren't compiled.)
    let notes = out
        .notes
        .iter()
        .map(|n| n.message.clone())
        .filter(|n| {
            !n.ends_with("isn't compiled to WebAssembly yet: it uses a type that isn't known yet")
        })
        .collect();
    (systems, notes)
}

const HEALTH: &str = "struct Health(f32);\n";

/// A generic `a::tick` can't run as a system: `add_systems(Update,
/// a::tick)` says so, and doesn't schedule the root's unrelated `tick`.
#[test]
fn a_system_that_wont_run_is_not_another_of_its_name() {
    let (systems, notes) = plan_of(&format!(
        "{HEALTH}mod a {{\n    use super::*;\n    pub fn tick<T>(q: Query<&Health>) {{}}\n}}\n\
         fn tick(mut q: Query<&mut Health>) {{}}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Update, a::tick::<i32>); }}"
    ));
    assert_eq!(systems, [("tick".into(), None, vec![])], "{notes:?}");
    assert!(
        notes
            .iter()
            .any(|n| n.starts_with("`a::tick` is added to `Update` but won't run")),
        "{notes:?}"
    );
}

/// A system added to two schedules runs in both, as in Bevy.
#[test]
fn a_system_in_two_schedules_runs_in_both() {
    let (systems, notes) = plan_of(&format!(
        "{HEALTH}fn f(mut q: Query<&mut Health>) {{}}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Startup, f); app.add_systems(Update, f); }}"
    ));
    assert_eq!(
        systems,
        [
            ("f".into(), Some("Startup".into()), vec![]),
            ("f".into(), Some("Update".into()), vec![]),
        ],
        "{notes:?}"
    );
}

/// Helpers that call each other with the `App` are each followed once.
#[test]
fn helpers_calling_each_other_are_followed_once() {
    let (systems, notes) = plan_of(&format!(
        "{HEALTH}fn x(q: Query<&Health>) {{}}\nfn y(q: Query<&Health>) {{}}\n\
         fn a(app: &mut App) {{ app.add_systems(Update, x); b(app); }}\n\
         fn b(app: &mut App) {{ app.add_systems(Startup, y); a(app); }}\n\
         pub fn plugin(app: &mut App) {{ a(app); }}"
    ));
    assert_eq!(
        systems,
        [
            ("x".into(), Some("Update".into()), vec![]),
            ("y".into(), Some("Startup".into()), vec![]),
        ],
        "{notes:?}"
    );
}

/// `pub use s::tick;` then `add_systems(Update, tick)`: the `tick` in `s`.
#[test]
fn a_reexported_system() {
    let (systems, notes) = plan_of(&format!(
        "{HEALTH}mod s {{\n    use super::*;\n    pub fn tick(mut q: Query<&mut Health>) {{}}\n}}\n\
         pub use s::tick;\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Update, tick); }}"
    ));
    assert_eq!(
        systems,
        [("s::tick".into(), Some("Update".into()), vec![])],
        "{notes:?}"
    );
}

/// An order given in a helper names a system `plugin` adds itself.
#[test]
fn an_order_across_a_helper() {
    let (systems, notes) = plan_of(&format!(
        "{HEALTH}fn first(mut q: Query<&mut Health>) {{}}\n\
         fn then(mut q: Query<&mut Health>) {{}}\n\
         fn more(app: &mut App) {{ app.add_systems(Update, then.after(first)); }}\n\
         pub fn plugin(app: &mut App) {{ more(app); app.add_systems(Update, first); }}"
    ));
    assert_eq!(
        systems,
        [
            ("first".into(), Some("Update".into()), vec![]),
            ("then".into(), Some("Update".into()), vec!["first".into()]),
        ],
        "{notes:?}"
    );
    assert!(notes.is_empty(), "{notes:?}");
}

/// A system named by any path is the function the path names, scheduled
/// as a bare name would be: a module path, `self::`, `crate::`, `super::`
/// (from a helper in a module), a `use`d name under another name, and
/// tuples of these, ordered with `before`/`after` by the same paths.
#[test]
fn systems_added_by_any_path() {
    let (systems, notes) = plan_of(&format!(
        "{HEALTH}mod s {{\n    use super::*;\n\
         pub fn a(mut q: Query<&mut Health>) {{}}\n\
         pub fn b(mut q: Query<&mut Health>) {{}}\n\
         pub mod inner {{\n        use super::super::*;\n\
         pub fn c(mut q: Query<&mut Health>) {{}}\n\
         pub fn setup(app: &mut App) {{ app.add_systems(Update, super::super::e.after(super::b)); }}\n    }}\n}}\n\
         fn d(mut q: Query<&mut Health>) {{}}\n\
         fn e(mut q: Query<&mut Health>) {{}}\n\
         fn f(mut q: Query<&mut Health>) {{}}\n\
         use s::inner::c as renamed;\n\
         pub fn plugin(app: &mut App) {{\n\
         app.add_systems(Update, (s::a, self::s::b.after(crate::s::a)));\n\
         app.add_systems(Startup, (renamed, crate::d, self::f));\n\
         s::inner::setup(app);\n\
         }}"
    ));
    assert_eq!(
        systems,
        [
            ("d".into(), Some("Startup".into()), vec![]),
            ("e".into(), Some("Update".into()), vec!["s::b".into()]),
            ("f".into(), Some("Startup".into()), vec![]),
            ("s::a".into(), Some("Update".into()), vec![]),
            ("s::b".into(), Some("Update".into()), vec!["s::a".into()]),
            ("s::inner::c".into(), Some("Startup".into()), vec![]),
        ],
        "{notes:?}"
    );
    assert!(notes.is_empty(), "{notes:?}");
}

/// Names `use`d in `plugin`'s body, a module brought in by `use`, and a
/// group of names from one `use`, as Rust resolves them.
#[test]
fn systems_added_by_names_used_in_plugin() {
    let (systems, notes) = plan_of(&format!(
        "{HEALTH}mod s {{\n    use super::*;\n\
         pub fn a(mut q: Query<&mut Health>) {{}}\n\
         pub mod inner {{\n        use super::super::*;\n\
         pub fn b(mut q: Query<&mut Health>) {{}}\n\
         pub fn c(mut q: Query<&mut Health>) {{}}\n    }}\n}}\n\
         use s::inner;\n\
         use crate::s::inner::{{c as last}};\n\
         pub fn plugin(app: &mut App) {{\n\
         use s::a;\n\
         app.add_systems(Update, (a, inner::b, last).chain());\n\
         }}"
    ));
    assert_eq!(
        systems,
        [
            ("s::a".into(), Some("Update".into()), vec![]),
            (
                "s::inner::b".into(),
                Some("Update".into()),
                vec!["s::a".into()]
            ),
            (
                "s::inner::c".into(),
                Some("Update".into()),
                vec!["s::inner::b".into()]
            ),
        ],
        "{notes:?}"
    );
    assert!(notes.is_empty(), "{notes:?}");
}

/// Types declared in function bodies are named by the function's path, as
/// rustc's `type_name` does, so two functions' `Mark` are two types; a
/// module's own of that path keep it.
#[test]
fn types_in_function_bodies_have_their_own_paths() {
    let src = "struct Health(f32);\n\
         fn a() { struct Mark; fn sa(q: Query<&Health, With<Mark>>) {} }\n\
         fn b() { struct Mark; fn sb(q: Query<&Health, With<Mark>>) {} }\n\
         struct Game;\n\
         impl Game { fn tick() { struct Mark; fn st(q: Query<&Health, With<Mark>>) {} } }\n\
         mod a { pub struct Mark; }\n\
         fn sm(q: Query<&Health, With<a::Mark>>) {}";
    let out = build(src);
    let with = |name: &str| {
        let s = out.systems.iter().find(|s| s.name == name);
        match s.map(|s| &s.params[..]) {
            Some([SystemParam::Query { with, .. }]) => with.clone(),
            _ => panic!("{name}: {:?}", out.systems),
        }
    };
    // (`mod a`'s keeps `crate::a::Mark`.)
    assert_eq!(with("a::sa"), ["crate::a::Mark#2"]);
    assert_eq!(with("b::sb"), ["crate::b::Mark"]);
    assert_eq!(with("tick::st"), ["crate::<impl Game>::tick::Mark"]);
    assert_eq!(with("sm"), ["crate::a::Mark"]);
}

/// A query filter through a type alias filters by the aliased type.
#[test]
fn query_filters_through_aliases() {
    let src = "struct Health(f32);\n\
         struct Boss;\n\
         mod m { pub struct Regen; pub type R = Regen; }\n\
         type B = Boss;\n\
         type B2 = B;\n\
         fn reap(q: Query<&Health, (With<B2>, Without<m::R>)>) {}";
    let out = build(src);
    let reap = out.systems.iter().find(|s| s.name == "reap").unwrap();
    let SystemParam::Query { with, without, .. } = &reap.params[0] else {
        panic!("{:?}", reap.params);
    };
    assert_eq!(with, &["crate::Boss"]);
    assert_eq!(without, &["crate::m::Regen"]);
}

/// A query's filters written as a type alias (a tuple of them, an alias
/// of an alias, a generic alias) are the filters written out, and so is
/// its data: without them, two `&mut` queries of one component would
/// conflict (Bevy's B0001) and the game would panic.
#[test]
fn query_filter_aliases_keep_their_filters() {
    let src = "struct Health(f32);\n\
         struct Boss;\n\
         struct Regen;\n\
         type Not<T> = Without<T>;\n\
         type Plain = (Not<Boss>, Without<Regen>);\n\
         type Minion = Plain;\n\
         type Row<'a> = (&'a mut Health, &'a Regen);\n\
         fn heal(mut bosses: Query<&mut Health, (With<Boss>, Changed<Regen>)>, mut rest: Query<&mut Health, Minion>, mut regen: Query<Row, (Not<Boss>, Added<Regen>)>) {}";
    let out = build(src);
    let heal = out.systems.iter().find(|s| s.name == "heal").unwrap();
    let filters = |i: usize| {
        let SystemParam::Query {
            with,
            without,
            changed,
            added,
            components,
            ..
        } = &heal.params[i]
        else {
            panic!("{:?}", heal.params);
        };
        let comps: Vec<(String, bool)> = components
            .iter()
            .map(|c| (c.ty.clone(), c.mutable))
            .collect();
        (
            with.clone(),
            without.clone(),
            changed.clone(),
            added.clone(),
            comps,
        )
    };
    let health = ("crate::Health".to_owned(), true);
    let (with, without, changed, _, _) = filters(0);
    assert_eq!(
        (with, without, changed),
        (
            vec!["crate::Boss".to_owned()],
            vec![],
            vec!["crate::Regen".to_owned()]
        )
    );
    let (with, without, _, _, comps) = filters(1);
    assert!(with.is_empty());
    assert_eq!(without, ["crate::Boss", "crate::Regen"]);
    assert_eq!(comps, std::slice::from_ref(&health));
    let (_, without, _, added, comps) = filters(2);
    assert_eq!(without, ["crate::Boss"]);
    assert_eq!(added, ["crate::Regen"]);
    assert_eq!(comps, [health, ("crate::Regen".to_owned(), false)]);
}

/// A query filter mods can't use yet (here a struct that isn't one) is
/// never dropped: the system isn't compiled, and a note says why.
#[test]
fn unknown_query_filters_refuse_the_system() {
    let src = "struct Health(f32);\n\
         struct Score;\n\
         type F = (Without<Score>, Score);\n\
         fn heal(mut q: Query<&mut Health, Score>) {}\n\
         fn regen(mut q: Query<&mut Health, F>) {}\n\
         fn fine(mut q: Query<&mut Health, Without<Score>>) {}";
    let out = build(src);
    let systems: Vec<&str> = out.systems.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(systems, ["fine"]);
    let notes: Vec<&str> = out.notes.iter().map(|d| d.message.as_str()).collect();
    let refused = "filters its query by `Score`, which mods can't use yet (they can use `With`, `Without`, `Changed` and `Added` of a component, or a tuple of them)";
    assert_eq!(
        notes,
        [
            format!("`heal` isn't compiled to WebAssembly yet: it {refused}"),
            format!("`regen` isn't compiled to WebAssembly yet: it {refused}"),
        ]
    );
}

/// A shape from a tampered module whose map has slots of no bytes naming
/// a node is refused: the host would walk a value per slot taking no room.
#[test]
fn heap_shape_refuses_a_map_of_empty_slots_holding_pointers() {
    let slots = |size, elem| Slots {
        size,
        align: 1,
        elem,
    };
    let shape = |key, value| HeapShape {
        nodes: vec![HeapNode::Table { key, value }, HeapNode::Fields(Vec::new())],
    };
    let e = shape(slots(0, Some(1)), slots(4, None))
        .check()
        .unwrap_err();
    assert!(e.contains("no bytes"), "{e}");
    assert!(shape(slots(4, None), slots(0, Some(1))).check().is_err());
    shape(slots(0, None), slots(0, None)).check().unwrap();
    shape(slots(4, Some(1)), slots(0, None)).check().unwrap();
}
