//! Benchmarks for Oxeon: how long compiling takes, how fast compiled code
//! runs next to the same code in native Rust, and what a mod system costs
//! per frame next to a native Bevy system. The numbers are on
//! oxeon.dev/docs/latest/benchmarks/.
//!
//! ```sh
//! cargo run --release -p oxeon --example bench
//! ```
//!
//! Each number is the median of several runs, after a warm-up run.

use std::hint::black_box;
use std::time::{Duration, Instant};

use bevy_app::{App, TaskPoolPlugin, Update};
use bevy_asset::AssetPlugin;
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_time::TimePlugin;
use oxeon::prelude::*;
use oxeon_runtime::{Runtime, RuntimeConfig, Value};

/// The median of `runs` timings of `f`, after one warm-up run.
fn median(runs: usize, mut f: impl FnMut()) -> Duration {
    f();
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .collect();
    times.sort();
    times[runs / 2]
}

fn ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1e3)
}

fn us(d: Duration) -> String {
    format!("{:.1} µs", d.as_secs_f64() * 1e6)
}

// ---- Compiling ----

fn compile_times() {
    println!("## Compiling (with the Bevy prelude, as a game compiles mods)\n");
    println!("| Source | Lines | Time |");
    println!("|---|---|---|");
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let prelude = oxeon_compiler::bevy_prelude();
    let mut files: Vec<String> = Vec::new();
    for dir in [
        "crates/oxeon/examples/assets/mods/docs",
        "crates/oxeon/examples/assets/mods",
        "crates/oxeon/tests/mods",
    ] {
        let mut found: Vec<_> = std::fs::read_dir(format!("{root}/{dir}"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "ox"))
            .collect();
        found.sort();
        files.extend(found.iter().map(|p| p.to_string_lossy().into_owned()));
    }
    for path in files {
        let source = std::fs::read_to_string(&path).unwrap();
        if oxeon_compiler::compile_with_prelude(&source, prelude).is_err() {
            continue; // the test suite's deliberately broken mod
        }
        let time = median(15, || {
            black_box(oxeon_compiler::compile_with_prelude(&source, prelude).ok());
        });
        // `docs/regen.ox` and `mods/regen.ox` are different mods.
        let mut parts = path.rsplit('/');
        let (file, dir) = (parts.next().unwrap(), parts.next().unwrap());
        let name = format!("{dir}/{file}");
        println!("| `{name}` | {} | {} |", source.lines().count(), ms(time));
    }
    println!();
}

// ---- Running: the sandbox against native Rust ----

const PROGRAMS: &str = r#"
pub fn fib(n: u32) -> u32 { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }

pub fn primes(limit: u32) -> u32 {
    let mut count = 0;
    let mut n = 2;
    while n < limit {
        let mut d = 2;
        let mut prime = true;
        while d * d <= n {
            if n % d == 0 { prime = false; break; }
            d += 1;
        }
        if prime { count += 1; }
        n += 1;
    }
    count
}

pub fn waves(steps: u32) -> f32 {
    let mut sum = 0.0f32;
    let mut i = 0;
    while i < steps {
        let x = i as f32 * 0.001;
        sum += x.sin() * x.cos() + (x * 0.5).sqrt();
        i += 1;
    }
    sum
}

pub fn vectors(n: u32) -> u32 {
    let mut v = Vec::new();
    let mut i = 0;
    while i < n { v.push(i * 3 % 7); i += 1; }
    let mut total = 0;
    for x in &v { total += *x; }
    total
}
"#;

fn fib(n: u32) -> u32 {
    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
}

fn primes(limit: u32) -> u32 {
    let mut count = 0;
    for n in 2..limit {
        let mut d = 2;
        let mut prime = true;
        while d * d <= n {
            if n % d == 0 {
                prime = false;
                break;
            }
            d += 1;
        }
        if prime {
            count += 1;
        }
    }
    count
}

fn waves(steps: u32) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..steps {
        let x = i as f32 * 0.001;
        sum += x.sin() * x.cos() + (x * 0.5).sqrt();
    }
    sum
}

fn vectors(n: u32) -> u32 {
    let v: Vec<u32> = (0..n).map(|i| i * 3 % 7).collect();
    v.iter().sum()
}

/// A benchmark: its label, its argument, and the native version.
type Case = (&'static str, u32, Box<dyn Fn(u32)>);

fn run_times() {
    println!("## Running: the sandbox (Wasmtime) against native Rust\n");
    println!("| Function | Oxeon | Native Rust | Ratio |");
    println!("|---|---|---|---|");
    let compiled = oxeon_compiler::compile(PROGRAMS).unwrap();
    let runtime = Runtime::new(RuntimeConfig {
        fuel_per_instance: u64::MAX / 32,
        ..Default::default()
    })
    .unwrap();
    let module = runtime.load(&compiled.wasm).unwrap();
    let mut instance = runtime.instantiate(&module).unwrap();
    // Where the heap starts, past the program's data, to start it there again.
    let heap = instance.global_i32("oxeon_heap").unwrap();
    let cases: [Case; 4] = [
        (
            "fib(27)",
            27,
            Box::new(|n| {
                black_box(fib(black_box(n)));
            }),
        ),
        (
            "primes below 100,000",
            100_000,
            Box::new(|n| {
                black_box(primes(black_box(n)));
            }),
        ),
        (
            "waves(1,000,000): sin, cos, sqrt",
            1_000_000,
            Box::new(|n| {
                black_box(waves(black_box(n)));
            }),
        ),
        (
            "vectors(1,000,000): push, then sum",
            1_000_000,
            Box::new(|n| {
                black_box(vectors(black_box(n)));
            }),
        ),
    ];
    for (label, arg, native) in cases {
        let name = label.split('(').next().unwrap().split(' ').next().unwrap();
        let oxeon = median(9, || {
            instance.refuel().unwrap();
            instance.reset_heap(heap);
            black_box(instance.call(name, &[Value::I32(arg as i32)]).unwrap());
        });
        let rust = median(9, || native(arg));
        println!(
            "| `{label}` | {} | {} | {:.1}× |",
            ms(oxeon),
            ms(rust),
            oxeon.as_secs_f64() / rust.as_secs_f64()
        );
    }
    println!();
}

// ---- A system per frame: a mod's against a native one ----

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Mover {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
}

fn native_move(mut q: Query<&mut Mover>) {
    for mut m in &mut q {
        m.x += m.vx * 0.016;
        m.y += m.vy * 0.016;
        if m.x > 100.0 || m.x < -100.0 {
            m.vx = -m.vx;
        }
    }
}

const MOD_SYSTEM: &str = r#"
fn step(mut q: Query<&mut Mover>) {
    for mut m in &mut q {
        m.x += m.vx * 0.016;
        m.y += m.vy * 0.016;
        if m.x > 100.0 || m.x < -100.0 {
            m.vx = -m.vx;
        }
    }
}
pub fn plugin(app: &mut App) { app.add_systems(Update, step); }
"#;

fn app_with(entities: usize, with_mod: bool) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .expose_to_mods::<Mover>();
    if !with_mod {
        app.add_systems(Update, native_move);
    }
    app.finish();
    app.cleanup();
    for i in 0..entities {
        app.world_mut().spawn(Mover {
            x: i as f32 % 50.0,
            y: 0.0,
            vx: 1.0,
            vy: 0.5,
        });
    }
    if with_mod {
        app.world_mut().write_message(LoadModSource {
            name: "bench.ox".to_owned(),
            source: MOD_SYSTEM.to_owned(),
        });
        for _ in 0..3 {
            app.update();
        }
    }
    app
}

fn frame_times() {
    println!("## A system each frame: a mod against native Bevy\n");
    println!(
        "Each frame, the system moves every entity's `Mover` (four `f32` fields). The mod's frame includes copying the query's rows into the sandbox and the changed ones back.\n"
    );
    println!("| Entities | Mod system | Native system | Empty frame |");
    println!("|---|---|---|---|");
    let empty = {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            TimePlugin,
            AssetPlugin::default(),
            OxeonPlugin::default(),
        ));
        app.finish();
        app.cleanup();
        median(51, || app.update())
    };
    for entities in [100, 1_000, 10_000] {
        let mut modded = app_with(entities, true);
        let mut native = app_with(entities, false);
        let m = median(51, || modded.update());
        let n = median(51, || native.update());
        println!("| {entities} | {} | {} | {} |", us(m), us(n), us(empty));
    }
    println!();
}

fn main() {
    println!("# Oxeon benchmarks\n");
    println!(
        "Machine: {}; {}.\n",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    compile_times();
    run_times();
    frame_times();
}
