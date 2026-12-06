//! Integers' checked, saturating, overflowing and wrapping arithmetic,
//! their bytes, `from_str_radix`, `TryFrom` and `TryInto`, and floats'
//! `total_cmp` and `mul_add`. Each program is also Rust, and prints what
//! it prints under rustc.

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
fn checked_saturating_overflowing_and_bytes() {
    let out = run(r#"
fn main() {
    println!("{:?} {:?} {:?}", 250u8.checked_add(5), 250u8.checked_add(6), 7i32.checked_div(0));
    println!("{:?} {:?} {:?}", i32::MIN.checked_neg(), 2u32.checked_pow(31), 2u32.checked_pow(32));
    println!("{} {} {}", 5u8.saturating_sub(10), 250u8.saturating_add(10), (-100i8).saturating_mul(2));
    println!("{:?} {:?}", 255u8.overflowing_add(1), i32::MAX.overflowing_mul(2));
    println!("{} {} {}", i32::MIN.wrapping_neg(), i8::MIN.wrapping_abs(), i8::MIN.unsigned_abs());
    println!("{} {} {} {}", 3u32.abs_diff(10), (-5i32).abs_diff(5), 1000u32.ilog2(), 1000u32.ilog10());
    println!("{} {} {} {}", (-7i32).rem_euclid(3), (-7i32).div_euclid(3), 7i32.rem_euclid(-3), 1u32.wrapping_shl(33));
    println!("{} {:?} {:?}", 17u32.next_power_of_two(), 17u32.checked_next_power_of_two(), (u32::MAX).checked_next_power_of_two());
    println!("{:?} {:?} {}", 0x1234u16.to_le_bytes(), 0x1234u16.to_be_bytes(), u32::from_be_bytes([0, 0, 1, 0]));
    println!("{} {}", i32::from_le_bytes((-2i32).to_le_bytes()), u64::from_ne_bytes(7u64.to_ne_bytes()));
}
"#);
    assert_eq!(
        out,
        "Some(255) None None\nNone Some(2147483648) None\n0 255 -128\n(0, true) (-2, true)\n-2147483648 -128 128\n7 10 9 3\n2 -3 1 2\n32 Some(32) None\n[52, 18] [18, 52] 256\n-2 7\n"
    );
}

#[test]
fn from_str_radix() {
    let out = run(r#"
fn main() {
    println!("{:?} {:?} {:?}", i64::from_str_radix("ff", 16), i32::from_str_radix("-101", 2), u8::from_str_radix("Zz", 36).is_err());
    println!("{:?} {:?} {:?}", u32::from_str_radix("zz", 36), "42".parse::<u8>(), "".parse::<i32>().is_err());
}
"#);
    assert_eq!(out, "Ok(255) Ok(-5) true\nOk(1295) Ok(42) true\n");
}

#[test]
fn try_from_and_try_into() {
    let out = run(r#"
use std::convert::TryFrom;
use std::convert::TryInto;

#[derive(Debug)]
struct Even(u32);

impl TryFrom<u32> for Even {
    type Error = String;
    fn try_from(v: u32) -> Result<Even, String> {
        if v % 2 == 0 { Ok(Even(v)) } else { Err(format!("{v} is odd")) }
    }
}

fn main() {
    println!("{:?} {:?}", u8::try_from(300i32), u8::try_from(200i32));
    let c: Result<i8, _> = (-129i64).try_into();
    let d: u16 = 70000u32.try_into().unwrap_or(0);
    let e: Result<u32, std::num::TryFromIntError> = (-1i32).try_into();
    println!("{:?} {} {:?} {} {}", c, d, e, i64::try_from(u64::MAX).is_err(), u64::try_from(-0i8).unwrap());
    let a: Result<Even, _> = 4u32.try_into();
    println!("{:?} {:?}", a, Even::try_from(3));
}
"#);
    assert_eq!(
        out,
        "Err(TryFromIntError(PosOverflow)) Ok(200)\nErr(TryFromIntError(NegOverflow)) 0 Err(TryFromIntError(NegOverflow)) true 0\nOk(Even(4)) Err(\"3 is odd\")\n"
    );
}

#[test]
fn total_cmp_fract_and_mul_add() {
    let out = run(r#"
fn main() {
    let mut v = vec![2.5f64, -0.0, f64::NAN, 0.0, -1.0, f64::INFINITY, f64::NEG_INFINITY];
    v.sort_by(|a, b| a.total_cmp(b));
    println!("{:?}", v);
    println!("{:?} {:?}", (-0.0f32).total_cmp(&0.0), 1.0f32.total_cmp(&1.0));
    println!("{} {} {}", 3.75f64.fract(), 3.7f64.mul_add(2.0, 1.0), 0.1f64.mul_add(10.0, -1.0));
}
"#);
    assert_eq!(
        out,
        "[-inf, -1.0, -0.0, 0.0, 2.5, inf, NaN]\nLess Equal\n0.75 8.4 0.00000000000000005551115123125783\n"
    );
}

#[test]
fn try_into_needs_a_try_from() {
    let errs = errors("fn main() { let s: Result<String, ()> = 5i32.try_into(); let _ = s; }");
    assert!(
        errs.iter()
            .any(|e| e == "the trait `TryFrom<i32>` isn't implemented for `String`"),
        "{errs:#?}"
    );
}

/// Bits and bytes in the other order, the integer square root and
/// logarithms that can fail, and unsigned `div_ceil` and `midpoint`, as
/// Rust's, at the edges (`u64::MAX.isqrt()`, `0u64.midpoint(u64::MAX)`).
#[test]
fn reverse_swap_isqrt_div_ceil() {
    let src = r#"pub fn main() {
    println!("{} {} {} {}", 0b1011_0000u8.reverse_bits(), (-2i8).reverse_bits(), 1u32.reverse_bits(), 0x1234u16.reverse_bits());
    println!("{:#x} {:#x} {} {}", 0x12345678u32.swap_bytes(), 0x0102u16.to_be(), 0x0102u16.to_le(), u16::from_be(0x0201));
    println!("{} {:#x}", i64::from_le(-5), (-2i32).swap_bytes());
    println!("{:?} {:?} {:?} {:?}", 0u32.checked_ilog2(), 1024u32.checked_ilog2(), (-5i32).checked_ilog10(), 999u64.checked_ilog10());
    for v in [0u64, 1, 2, 3, 4, 15, 16, 17, 99, 1_000_000, u64::MAX, u64::MAX - 1, (1u64 << 62) - 1] { print!("{} ", v.isqrt()); }
    println!();
    for v in [0i32, 1, 8, 9, 10, i32::MAX] { print!("{} ", v.isqrt()); }
    println!("{} {}", u8::MAX.isqrt(), 255u8.isqrt());
    println!("{} {} {} {}", 7u32.div_ceil(2), 8u32.div_ceil(2), 0usize.div_ceil(3), u8::MAX.div_ceil(7));
    println!("{} {} {}", 3u8.midpoint(8), u32::MAX.midpoint(u32::MAX - 2), 0u64.midpoint(u64::MAX));
}
"#;
    assert_eq!(
        run(src),
        "13 127 2147483648 11336\n0x78563412 0x201 258 258\n-5 0xfeffffff\nNone Some(10) None Some(2)\n0 1 1 1 2 3 4 4 9 1000 4294967295 4294967295 2147483647 \n0 1 2 3 3 46340 15 15\n4 4 0 37\n5 4294967294 9223372036854775807\n"
    );
    assert!(
        run("pub fn main() { let n = -4i32; println!(\"{}\", n.isqrt()); }")
            .contains("argument of integer square root cannot be negative")
    );
}
