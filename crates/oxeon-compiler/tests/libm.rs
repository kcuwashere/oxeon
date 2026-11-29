//! The math functions WebAssembly has no instructions for (`sin`, `exp`,
//! `ln`, ...), written in Oxeon, against Rust's own.

use oxeon_runtime::{Runtime, RuntimeConfig, Value};
/// A Rust math function to compare with.
type Unary = fn(f64) -> f64;
type Binary = fn(f64, f64) -> f64;

fn ulps(a: f64, b: f64) -> u64 {
    if a.is_nan() && b.is_nan() {
        return 0;
    }
    if a == b {
        return 0;
    }
    if a.is_nan() || b.is_nan() || a.is_infinite() || b.is_infinite() {
        return u64::MAX;
    }
    let (x, y) = (a.to_bits() as i64, b.to_bits() as i64);
    let (x, y) = (
        if x < 0 { i64::MIN - x } else { x },
        if y < 0 { i64::MIN - y } else { y },
    );
    (x - y).unsigned_abs()
}
fn ulps32(a: f32, b: f32) -> u64 {
    if a.is_nan() && b.is_nan() {
        return 0;
    }
    if a == b {
        return 0;
    }
    if a.is_nan() || b.is_nan() || a.is_infinite() || b.is_infinite() {
        return u64::MAX;
    }
    let (x, y) = (a.to_bits() as i32 as i64, b.to_bits() as i32 as i64);
    let (x, y) = (
        if x < 0 { i32::MIN as i64 - x } else { x },
        if y < 0 { i32::MIN as i64 - y } else { y },
    );
    (x - y).unsigned_abs()
}
/// Each function, on a few thousand inputs (and the special values), within
/// 2 ULP of Rust's `f64` result, and exactly Rust's `f32` result. `powf` in
/// `f64` is within a relative 1e-12: it's `exp(y * ln(x))`, which loses
/// about `|y ln x|` ULP.
#[test]
fn math_functions_match_rust() {
    let unary = [
        "sin", "cos", "tan", "asin", "acos", "atan", "exp", "exp2", "exp_m1", "ln", "log2",
        "log10", "ln_1p", "cbrt", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh",
    ];
    let mut src = String::new();
    for f in unary {
        src += &format!(
            "pub fn d_{f}(x: f64) -> f64 {{ x.{f}() }}\npub fn s_{f}(x: f32) -> f32 {{ x.{f}() }}\n"
        );
    }
    for f in ["atan2", "powf", "hypot"] {
        src += &format!(
            "pub fn d_{f}(x: f64, y: f64) -> f64 {{ x.{f}(y) }}\npub fn s_{f}(x: f32, y: f32) -> f32 {{ x.{f}(y) }}\n"
        );
    }
    let compiled = oxeon_compiler::compile(&src).unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let m = rt.load(&compiled.wasm).unwrap();
    let mut inst = rt.instantiate(&m).unwrap();
    let mut inputs: Vec<f64> = Vec::new();
    let mut seed: u64 = 12345;
    for i in 0..3000 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let u = (seed >> 11) as f64 / (1u64 << 53) as f64;
        let scale = [1e-8, 1e-3, 0.5, 1.0, 3.0, 10.0, 100.0, 1e4, 1e6][i % 9];
        inputs.push((u * 2.0 - 1.0) * scale);
    }
    inputs.extend([
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.5,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        1e-310,
        700.0,
        -700.0,
        709.0,
        std::f64::consts::PI,
        std::f64::consts::FRAC_PI_2,
    ]);
    let std_d: Vec<(&str, Unary)> = vec![
        ("sin", f64::sin),
        ("cos", f64::cos),
        ("tan", f64::tan),
        ("asin", f64::asin),
        ("acos", f64::acos),
        ("atan", f64::atan),
        ("exp", f64::exp),
        ("exp2", f64::exp2),
        ("exp_m1", f64::exp_m1),
        ("ln", f64::ln),
        ("log2", f64::log2),
        ("log10", f64::log10),
        ("ln_1p", f64::ln_1p),
        ("cbrt", f64::cbrt),
        ("sinh", f64::sinh),
        ("cosh", f64::cosh),
        ("tanh", f64::tanh),
        ("asinh", f64::asinh),
        ("acosh", f64::acosh),
        ("atanh", f64::atanh),
    ];
    for (name, f) in &std_d {
        let (mut worst, mut at, mut worst32, mut at32) = (0u64, 0.0, 0u64, 0.0);
        for &x in &inputs {
            let x = if name.starts_with('a') && matches!(*name, "asin" | "acos" | "atanh") {
                x.clamp(-1.0, 1.0) * if x.abs() > 1.0 { 0.999 } else { 1.0 }
            } else if *name == "acosh" {
                1.0 + x.abs()
            } else if *name == "ln_1p" {
                x.max(-0.9999)
            } else if matches!(*name, "ln" | "log2" | "log10") {
                x.abs()
            } else {
                x
            };
            inst.refuel().unwrap();
            let got = match inst.call(&format!("d_{name}"), &[Value::F64(x)]).unwrap()[0] {
                Value::F64(v) => v,
                _ => panic!(),
            };
            let u = ulps(got, f(x));
            if u > worst {
                worst = u;
                at = x;
            }
            let x32 = x as f32;
            inst.refuel().unwrap();
            let got32 = match inst.call(&format!("s_{name}"), &[Value::F32(x32)]).unwrap()[0] {
                Value::F32(v) => v,
                _ => panic!(),
            };
            let want32 = (f(x32 as f64)) as f32;
            let u32_ = ulps32(got32, want32);
            if u32_ > worst32 {
                worst32 = u32_;
                at32 = x;
            }
        }
        assert!(
            worst <= 2,
            "{name}: {worst} ULP off Rust's f64 result at {at:?}"
        );
        assert_eq!(worst32, 0, "{name}: off Rust's f32 result at {at32:?}");
    }
    let std_b: Vec<(&str, Binary)> = vec![
        ("atan2", f64::atan2),
        ("powf", f64::powf),
        ("hypot", f64::hypot),
    ];
    for (name, f) in &std_b {
        let (mut worst, mut at, mut worst32, mut worst_relative) = (0u64, (0.0, 0.0), 0u64, 0.0f64);
        for (i, &x) in inputs.iter().enumerate() {
            let y = inputs[(i * 7 + 3) % inputs.len()];
            let (x, y) = if *name == "powf" {
                (x.abs().min(1e3), (y / 50.0).clamp(-30.0, 30.0))
            } else {
                (x, y)
            };
            inst.refuel().unwrap();
            let got = match inst
                .call(&format!("d_{name}"), &[Value::F64(x), Value::F64(y)])
                .unwrap()[0]
            {
                Value::F64(v) => v,
                _ => panic!(),
            };
            let want = f(x, y);
            let u = ulps(got, want);
            if u > worst {
                worst = u;
                at = (x, y);
            }
            if want.is_finite() && want != 0.0 {
                worst_relative = worst_relative.max(((got - want) / want).abs());
            } else if u != 0 {
                worst_relative = f64::INFINITY;
            }
            inst.refuel().unwrap();
            let got32 = match inst
                .call(
                    &format!("s_{name}"),
                    &[Value::F32(x as f32), Value::F32(y as f32)],
                )
                .unwrap()[0]
            {
                Value::F32(v) => v,
                _ => panic!(),
            };
            let u32_ = ulps32(got32, f(x as f32 as f64, y as f32 as f64) as f32);
            if u32_ > worst32 {
                worst32 = u32_;
            }
        }
        if *name == "powf" {
            assert!(
                worst_relative <= 1e-12,
                "powf: relative error {worst_relative} at {at:?}"
            );
        } else {
            assert!(
                worst <= 2,
                "{name}: {worst} ULP off Rust's f64 result at {at:?}"
            );
        }
        assert_eq!(worst32, 0, "{name}: off Rust's f32 result");
    }
}
