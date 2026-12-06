//! The math functions WebAssembly has no instructions for (`sin`, `exp`,
//! `ln`, ...), written in Oxeon, against the `libm` crate: the same
//! algorithms in Rust, so the results are the same on every platform.

use oxeon_runtime::{Runtime, RuntimeConfig, Value};
/// A `libm` function to compare with.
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
/// Each function, on a few thousand inputs (and the special values), gives
/// exactly the `libm` crate's `f64` result, and its `f64` result rounded for
/// `f32`. The reference is `libm`, the pure-Rust port of the same
/// algorithms, not `f64::sin` and the rest: those call the platform's C
/// library, whose results differ between platforms by a few ULP.
///
/// `exp2` and `cbrt` may be 1 ULP off: `libm`'s use a 256-entry table and
/// fused multiply-add, which Oxeon doesn't compile yet (arrays) or
/// WebAssembly doesn't have (`fma`).
#[test]
fn math_functions_match_libm() {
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
        ("sin", libm::sin),
        ("cos", libm::cos),
        ("tan", libm::tan),
        ("asin", libm::asin),
        ("acos", libm::acos),
        ("atan", libm::atan),
        ("exp", libm::exp),
        ("exp2", libm::exp2),
        ("exp_m1", libm::expm1),
        ("ln", libm::log),
        ("log2", libm::log2),
        ("log10", libm::log10),
        ("ln_1p", libm::log1p),
        ("cbrt", libm::cbrt),
        ("sinh", libm::sinh),
        ("cosh", libm::cosh),
        ("tanh", libm::tanh),
        ("asinh", libm::asinh),
        ("acosh", libm::acosh),
        ("atanh", libm::atanh),
    ];
    // Every function is checked, and all that are off are reported together.
    let mut failures = Vec::new();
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
        eprintln!("{name}: f64 {worst} ULP (at {at:?}), f32 {worst32} ULP (at {at32:?})");
        if worst > allowed(name) {
            failures.push(format!(
                "{name}: {worst} ULP off libm's f64 result at {at:?}"
            ));
        }
        if worst32 != 0 {
            failures.push(format!(
                "{name}: {worst32} ULP off libm's f32 result at {at32:?}"
            ));
        }
    }
    let std_b: Vec<(&str, Binary)> = vec![
        ("atan2", libm::atan2),
        ("powf", libm::pow),
        ("hypot", libm::hypot),
    ];
    for (name, f) in &std_b {
        let (mut worst, mut at, mut worst32) = (0u64, (0.0, 0.0), 0u64);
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
        eprintln!("{name}: f64 {worst} ULP (at {at:?}), f32 {worst32} ULP");
        if worst > allowed(name) {
            failures.push(format!(
                "{name}: {worst} ULP off libm's f64 result at {at:?}"
            ));
        }
        if worst32 != 0 {
            failures.push(format!("{name}: {worst32} ULP off libm's f32 result"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// How many ULP a function's `f64` result may be off `libm`'s.
fn allowed(name: &str) -> u64 {
    if matches!(name, "exp2" | "cbrt") {
        1
    } else {
        0
    }
}

/// A mod's `use bevy::prelude::*;` (a crate the compiler doesn't know)
/// didn't hide `f64` from the prelude's own `f64::kernel_cos(..)` calls, so
/// `cos` and `sin` weren't compiled in such mods.
#[test]
fn an_unknown_glob_import_does_not_hide_the_primitive_types() {
    let source = "use bevy::prelude::*;\npub fn f(t: f32) -> f32 { t.cos() + t.sin() + (t as f64).cos() as f32 }\n";
    let compiled = oxeon_compiler::compile_with_prelude(source, oxeon_compiler::bevy_prelude())
        .expect("compiles");
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(notes.is_empty(), "{notes:#?}");
}

/// `mul_add` rounds once, as `libm`'s `fma` and `fmaf` do, and large
/// arguments of `sin`, `cos` and `tan` are reduced as precisely as `libm`
/// reduces them: the same bits, on thousands of inputs.
#[test]
fn fused_multiply_add_and_large_trigonometric_arguments() {
    let src = "pub fn fma(x: f64, y: f64, z: f64) -> f64 { x.mul_add(y, z) }\n\
               pub fn fma32(x: f32, y: f32, z: f32) -> f32 { x.mul_add(y, z) }\n\
               pub fn sin(x: f64) -> f64 { x.sin() }\n\
               pub fn cos(x: f64) -> f64 { x.cos() }\n\
               pub fn tan(x: f64) -> f64 { x.tan() }\n";
    let compiled = oxeon_compiler::compile(src).unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let m = rt.load(&compiled.wasm).unwrap();
    let mut inst = rt.instantiate(&m).unwrap();
    let mut seed: u64 = 987654321;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed
    };
    let same = |a: f64, b: f64| a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan());
    let mut failures = Vec::new();
    for i in 0..4000 {
        // Values of every size, some products that nearly cancel.
        let pick = |r: u64| {
            let mant = (r >> 12) as f64 / (1u64 << 52) as f64 + 1.0;
            let exp = ((r & 0x7ff) as i32 % 300) - 150;
            let v = mant * 2f64.powi(exp);
            if r & 0x800 != 0 { -v } else { v }
        };
        let (x, y) = (pick(next()), pick(next()));
        let z = if i % 3 == 0 { -(x * y) } else { pick(next()) };
        inst.refuel().unwrap();
        let got = match inst
            .call("fma", &[Value::F64(x), Value::F64(y), Value::F64(z)])
            .unwrap()[0]
        {
            Value::F64(v) => v,
            _ => panic!(),
        };
        if !same(got, libm::fma(x, y, z)) {
            failures.push(format!(
                "fma({x:e}, {y:e}, {z:e}): {got:e}, libm {:e}",
                libm::fma(x, y, z)
            ));
        }
        let (a, b, c) = (
            x as f32,
            y as f32,
            if i % 3 == 0 {
                -(x as f32 * y as f32)
            } else {
                z as f32
            },
        );
        inst.refuel().unwrap();
        let got = match inst
            .call("fma32", &[Value::F32(a), Value::F32(b), Value::F32(c)])
            .unwrap()[0]
        {
            Value::F32(v) => v,
            _ => panic!(),
        };
        let want = libm::fmaf(a, b, c);
        if !(got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan())) {
            failures.push(format!("fmaf({a:e}, {b:e}, {c:e}): {got:e}, libm {want:e}"));
        }
        // Large arguments, up to 1e300.
        let r = next();
        let big = ((r >> 11) as f64 / (1u64 << 53) as f64 + 1.0) * 10f64.powi((r % 300) as i32 + 6);
        let big = if r & 1 == 0 { big } else { -big };
        for (name, f) in [
            ("sin", libm::sin as fn(f64) -> f64),
            ("cos", libm::cos),
            ("tan", libm::tan),
        ] {
            inst.refuel().unwrap();
            let got = match inst.call(name, &[Value::F64(big)]).unwrap()[0] {
                Value::F64(v) => v,
                _ => panic!(),
            };
            if !same(got, f(big)) {
                failures.push(format!("{name}({big:e}): {got:e}, libm {:e}", f(big)));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} differ, first: {:#?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );
}

/// `%` on floats, which WebAssembly has no instruction for, gives exactly
/// Rust's result (C's `fmod`) bit for bit: on random bit patterns, values of
/// ordinary size, and the special ones (zeros, infinities, NaN, subnormals).
#[test]
fn float_remainder_is_exact() {
    let src = "pub fn d_rem(x: f64, y: f64) -> f64 { x % y }\npub fn s_rem(x: f32, y: f32) -> f32 { let mut r = x; r %= y; r }\n";
    let compiled = oxeon_compiler::compile(src).unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let m = rt.load(&compiled.wasm).unwrap();
    let mut inst = rt.instantiate(&m).unwrap();
    let special = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        7.5,
        -2.0,
        0.1,
        3.0,
        1e300,
        f64::MAX,
        f64::MIN_POSITIVE,
        5e-324,
        1e-310,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ];
    let mut pairs: Vec<(f64, f64)> = Vec::new();
    for &a in &special {
        for &b in &special {
            pairs.push((a, b));
        }
    }
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..10_000 {
        pairs.push((f64::from_bits(next()), f64::from_bits(next())));
        let a = (next() % 100_000) as f64 / 7.0 - 5000.0;
        let b = (next() % 1000) as f64 / 13.0 - 30.0;
        pairs.push((a, b));
    }
    let same64 = |a: f64, b: f64| a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan();
    let same32 = |a: f32, b: f32| a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan();
    let mut failures = Vec::new();
    for (x, y) in pairs {
        inst.refuel().unwrap();
        let Value::F64(got) = inst.call("d_rem", &[Value::F64(x), Value::F64(y)]).unwrap()[0]
        else {
            panic!("an f64")
        };
        if !same64(got, x % y) {
            failures.push(format!("{x:e} % {y:e}: {got:e}, not {:e}", x % y));
        }
        let (xs, ys) = (x as f32, y as f32);
        let Value::F32(got) = inst
            .call("s_rem", &[Value::F32(xs), Value::F32(ys)])
            .unwrap()[0]
        else {
            panic!("an f32")
        };
        if !same32(got, xs % ys) {
            failures.push(format!("{xs:e} % {ys:e} (f32): {got:e}, not {:e}", xs % ys));
        }
    }
    assert!(
        failures.is_empty(),
        "{} off: {:#?}",
        failures.len(),
        &failures[..failures.len().min(10)]
    );
}
