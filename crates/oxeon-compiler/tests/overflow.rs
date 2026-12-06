//! Integer overflow, as Rust's debug builds check it: `+`, `-`, `*`, `-x`,
//! the compound assignments and the shifts panic with Rust's messages, and
//! so do `abs`, `pow`, `sum` and `product`. With `overflow_wraps`
//! (`[profile] overflow-checks = false`) they wrap, as release builds do.
//! `MIN / -1` and `MIN % -1` panic either way. Each case's message is the
//! one rustc's debug build gives.

use oxeon_compiler::Options;
use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig, RuntimeError};

/// What `main` prints, and why it failed if it did.
fn run(src: &str, wraps: bool) -> String {
    let options = Options {
        overflow_wraps: wraps,
        ..Options::default()
    };
    let compiled = oxeon_compiler::compile_with_options(src, "", &options)
        .unwrap_or_else(|e| panic!("{e:#?}"));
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
    match (result, HostCall::panic_in(&calls)) {
        (Ok(_), _) => {}
        (Err(_), Some((site, args))) => {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, args))
        }
        // Dividing by zero traps; the host says it as Rust's panic does.
        (Err(RuntimeError::Trap(message)), None) => out.push_str(&message),
        (Err(e), None) => panic!("{e:?}\n{src}"),
    }
    out
}

/// `main` printing `expr`, whose operands come through a function so
/// they're values, not constants.
fn program(expr: &str) -> String {
    format!(
        "fn id<T>(x: T) -> T {{ x }}\nfn main() {{\n    let v = {expr};\n    println!(\"{{}}\", v);\n}}\n"
    )
}

/// Each case: the expression, what it gives checked (a value, or the
/// panic's message) and what it gives wrapping.
const CASES: &[(&str, &str, &str)] = &[
    ("id(255u8) + id(1u8)", "attempt to add with overflow", "0"),
    ("id(254u8) + id(1u8)", "255", "255"),
    (
        "id(127i8) + id(1i8)",
        "attempt to add with overflow",
        "-128",
    ),
    (
        "id(-128i8) + id(-1i8)",
        "attempt to add with overflow",
        "127",
    ),
    (
        "id(i32::MAX) + id(1)",
        "attempt to add with overflow",
        "-2147483648",
    ),
    ("id(i32::MAX) + id(-1)", "2147483646", "2147483646"),
    (
        "id(0u32) - id(1u32)",
        "attempt to subtract with overflow",
        "4294967295",
    ),
    (
        "id(i32::MIN) - id(1)",
        "attempt to subtract with overflow",
        "2147483647",
    ),
    ("id(i32::MIN) - id(-1)", "-2147483647", "-2147483647"),
    (
        "id(i64::MIN) - id(1i64)",
        "attempt to subtract with overflow",
        "9223372036854775807",
    ),
    (
        "id(u64::MAX) + id(1u64)",
        "attempt to add with overflow",
        "0",
    ),
    (
        "id(0usize) - id(1usize)",
        "attempt to subtract with overflow",
        "4294967295",
    ),
    (
        "id(16u8) * id(16u8)",
        "attempt to multiply with overflow",
        "0",
    ),
    ("id(-256i16) * id(128i16)", "-32768", "-32768"),
    (
        "id(-256i16) * id(129i16)",
        "attempt to multiply with overflow",
        "32512",
    ),
    (
        "id(65536) * id(65536)",
        "attempt to multiply with overflow",
        "0",
    ),
    (
        "id(1u64 << 32) * id(1u64 << 32)",
        "attempt to multiply with overflow",
        "0",
    ),
    (
        "id(i64::MIN) * id(-1i64)",
        "attempt to multiply with overflow",
        "-9223372036854775808",
    ),
    (
        "id(-3037000499i64) * id(3037000499i64)",
        "-9223372030926249001",
        "-9223372030926249001",
    ),
    (
        "id(1u128 << 64) * id(1u128 << 64)",
        "attempt to multiply with overflow",
        "0",
    ),
    (
        "id(i128::MIN) * id(-1i128)",
        "attempt to multiply with overflow",
        "-170141183460469231731687303715884105728",
    ),
    ("id(3i128) * id(-5i128)", "-15", "-15"),
    (
        "id(i128::MAX) + id(1i128)",
        "attempt to add with overflow",
        "-170141183460469231731687303715884105728",
    ),
    (
        "-id(i32::MIN)",
        "attempt to negate with overflow",
        "-2147483648",
    ),
    ("-128i8", "-128", "-128"),
    ("-(5i64)", "-5", "-5"),
    (
        "id(1u8) << id(8u32)",
        "attempt to shift left with overflow",
        "1",
    ),
    (
        "id(1u8) << id(9u32)",
        "attempt to shift left with overflow",
        "2",
    ),
    ("id(1u8) << id(7u32)", "128", "128"),
    (
        "id(1i32) >> id(32)",
        "attempt to shift right with overflow",
        "1",
    ),
    (
        "id(1i64) << id(-1i32)",
        "attempt to shift left with overflow",
        "-9223372036854775808",
    ),
    (
        "id(i32::MIN) / id(-1)",
        "attempt to divide with overflow",
        "attempt to divide with overflow",
    ),
    (
        "id(i32::MIN) % id(-1)",
        "attempt to calculate the remainder with overflow",
        "attempt to calculate the remainder with overflow",
    ),
    (
        "id(i8::MIN) / id(-1i8)",
        "attempt to divide with overflow",
        "attempt to divide with overflow",
    ),
    (
        "id(i64::MIN) % id(-1i64)",
        "attempt to calculate the remainder with overflow",
        "attempt to calculate the remainder with overflow",
    ),
    (
        "id(i128::MIN) / id(-1i128)",
        "attempt to divide with overflow",
        "attempt to divide with overflow",
    ),
    ("id(-7) / id(2)", "-3", "-3"),
    (
        "id(5) / id(0)",
        "attempt to divide by zero",
        "attempt to divide by zero",
    ),
    (
        "{ let mut x = id(250u8); x += id(10u8); x }",
        "attempt to add with overflow",
        "4",
    ),
    (
        "{ let mut x = id(i32::MAX); x *= id(2); x }",
        "attempt to multiply with overflow",
        "-2",
    ),
    (
        "{ let mut x = id(1u16); x <<= id(16u32); x }",
        "attempt to shift left with overflow",
        "1",
    ),
    ("id(255u8).wrapping_add(1)", "0", "0"),
    (
        "id(i32::MIN).abs()",
        "attempt to negate with overflow",
        "-2147483648",
    ),
    ("id(-5i32).abs()", "5", "5"),
    (
        "id(3i32).pow(id(40))",
        "attempt to exponentiate with overflow",
        "689956897",
    ),
    ("id(3i32).pow(id(4))", "81", "81"),
    (
        "[i32::MAX, 1].iter().sum::<i32>()",
        "attempt to add with overflow",
        "-2147483648",
    ),
    ("vec![1u8, 2, 3].into_iter().sum::<u8>()", "6", "6"),
    (
        "[200u8, 2].iter().product::<u8>()",
        "attempt to multiply with overflow",
        "144",
    ),
];

#[test]
fn overflow_panics_as_in_rust_debug_builds() {
    for (expr, checked, _) in CASES {
        let out = run(&program(expr), false);
        let expected = if checked.starts_with("attempt") {
            checked.to_string()
        } else {
            format!("{checked}\n")
        };
        assert!(
            out.ends_with(&expected),
            "`{expr}`: {out:?}, not {expected:?}"
        );
        if checked.starts_with("attempt") && !checked.ends_with("by zero") {
            // At the operator; a library method's (`abs`) is in the library.
            let at = if expr.contains(").") {
                "panicked"
            } else {
                "panicked at 3:"
            };
            assert!(out.starts_with(at), "`{expr}`: {out:?}");
        }
    }
}

#[test]
fn overflow_wraps_as_in_release_builds() {
    for (expr, _, wraps) in CASES {
        let out = run(&program(expr), true);
        let expected = if wraps.starts_with("attempt") {
            wraps.to_string()
        } else {
            format!("{wraps}\n")
        };
        assert!(
            out.ends_with(&expected),
            "`{expr}` wrapping: {out:?}, not {expected:?}"
        );
    }
}

/// The library's own arithmetic wraps where it means to (hashing, random
/// numbers), whatever the program's setting.
#[test]
fn the_library_keeps_its_own_arithmetic() {
    let src = r#"
use std::collections::HashMap;
fn main() {
    let mut m = HashMap::new();
    for i in 0..1000u64 {
        m.insert(i.wrapping_mul(0x9E37_79B9_7F4A_7C15), i);
    }
    let r: u64 = rand::random();
    let _ = r;
    println!("{}", m.len());
}
"#;
    assert_eq!(run(src, false), "1000\n");
}
