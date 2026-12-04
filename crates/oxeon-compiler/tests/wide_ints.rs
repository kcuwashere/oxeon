//! 128-bit integers (`u128`, `i128`): two `u64`s in WebAssembly, their
//! operators calls of the library's functions. Each program is also Rust,
//! and prints what it prints under rustc.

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
    let config = RuntimeConfig {
        fuel_per_instance: 100_000_000,
        ..RuntimeConfig::default()
    };
    let rt = Runtime::new(config).unwrap();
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

/// Operators, casts to and from narrower integers and floats, shifts, a
/// `match` on a 128-bit value, and the edges: `MAX`, `MIN`, wrapping.
#[test]
fn arithmetic_casts_and_matching() {
    let src = r##"fn show(x: u128) -> (u64, u64) {
    ((x >> 64) as u64, x as u64)
}

fn main() {
    let a: u128 = 1 << 70;
    let b = a * 3 + 7;
    println!("{:?}", show(b));
    println!("{:?}", show(b / 1000));
    println!("{:?}", show(b % 1000));
    let big: u128 = 340282366920938463463374607431768211455;
    println!("{:?} {}", show(big), big == u128::MAX);
    println!("{:?}", show(big.wrapping_add(2)));
    let x: i128 = -5;
    let y = x * 1_000_000_000_000_000_000_000;
    println!("{} {}", (y >> 64) as i64, y as u64);
    println!("{} {}", (y / 7) as i64, (y % 7) as i64);
    println!("{} {}", x < 3, (y as f64));
    let z = (12345678901234567890u64 as u128).wrapping_mul(98765432109876543210u128);
    println!("{:?} {}", show(z), z as f64);
    let s: u128 = (0..10u32).map(|i| (i as u128) << (i * 12)).fold(0, |a, b| a | b);
    println!("{:?} {}", show(s), s > 1 << 100);
    match b {
        0 => println!("zero"),
        3541774862152233910279 => println!("found"),
        _ => println!("other"),
    }
    let mut c: u128 = 1;
    for _ in 0..80 {
        c *= 3;
    }
    println!("{:?} {}", show(c), c.leading_zeros());
    println!("{} {}", i128::MIN as f64, (-1i128) as u128 == u128::MAX);
    println!("{}", (1e30f64 as u128 / 1_000_000_000_000) as u64);
}
"##;
    assert_eq!(
        run(src),
        r##"(192, 7)
(0, 3541774862152233910)
(0, 279)
(18446744073709551615, 18446744073709551615) true
(0, 1)
-272 17514388048998039552
5137304588958227310 -2
true -5000000000000000000000
(10759579566687691682, 1331246629686034420) 198479210607402540000000000000000000000
(158364041479680, 5765733629133066240) true
found
(8012732698178659004, 4389419161382147137) 1
-170141183460469230000000000000000000000 true
1000000000000000019
"##
    );
}

/// `{}` and `{:?}` with widths, alignment, `+` and zero padding, `format!`,
/// `to_string`, and `Duration::as_millis`, `as_micros` and `as_nanos`.
#[test]
fn printing_and_durations() {
    let src = r##"use std::time::Duration;

fn main() {
    let a: u128 = 1 << 100;
    let b: i128 = -170141183460469231731687303715884105728;
    println!("{} {:?} {}", a, b, u128::MAX);
    println!("[{:>45}] [{:<12}] [{:^9}] [{:+}] [{:05}] [{:06}]", u128::MAX, 7u128, 42u128, 3i128, -42i128, 9u128);
    let parts = vec![1u128, 2, 3];
    println!("{:?} {}", parts, a.to_string().len());
    let s = format!("{}-{}", 10u128.pow(30), i128::MAX);
    println!("{s}");
    let d = Duration::from_millis(1500) + Duration::from_nanos(7);
    println!("{} {} {}", d.as_millis(), d.as_micros(), d.as_nanos());
    let t = (0u128, -1i128);
    println!("{:?}", t);
}
"##;
    assert_eq!(
        run(src),
        r##"1267650600228229401496703205376 -170141183460469231731687303715884105728 340282366920938463463374607431768211455
[      340282366920938463463374607431768211455] [7           ] [   42    ] [+3] [-0042] [000009]
[1, 2, 3] 31
1000000000000000000000000000000-170141183460469231731687303715884105727
1500 1500000 1500000007
(0, -1)
"##
    );
}

/// Sorting, sums, `HashMap` keys, derives, `parse`, `From`, `TryFrom`,
/// ranges and the methods.
#[test]
fn the_standard_library_on_128_bit_integers() {
    let src = r##"use std::collections::HashMap;
use std::convert::TryFrom;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Id(u128);

fn main() {
    let mut v: Vec<u128> = vec![1 << 90, 5, 1 << 64, 3];
    v.sort();
    println!("{:?}", v);
    let total: u128 = v.iter().sum();
    let product: i128 = (1..=30i128).product();
    println!("{} {}", total, product);
    let mut seen: HashMap<u128, &str> = HashMap::new();
    seen.insert(1 << 100, "big");
    seen.insert(7, "small");
    println!("{:?} {:?}", seen.get(&(1u128 << 100)), seen.get(&8));
    let mut ids = vec![Id(9), Id(1 << 80), Id(2)];
    ids.sort();
    println!("{:?} {}", ids, Id(2) == Id(2));
    println!("{:?}", "340282366920938463463374607431768211455".parse::<u128>());
    println!("{}", "340282366920938463463374607431768211456".parse::<u128>().is_err());
    println!("{:?}", "-12345678901234567890123".parse::<i128>());
    let w: u128 = 42u64.into();
    let n = i128::from(-7i32);
    println!("{} {}", w, n);
    println!("{:?} {:?}", u64::try_from(1u128 << 64).is_err(), u64::try_from(99u128));
    println!("{:?}", i128::try_from(u128::MAX).is_err());
    let r: Vec<u128> = (10u128..14).collect();
    println!("{:?}", r);
    let big = (1u128 << 127).checked_add(1u128 << 127);
    println!("{:?} {:?}", big, 10u128.checked_sub(11));
    println!("{} {}", u128::MAX.count_ones(), (1u128 << 100).trailing_zeros());
    println!("{} {}", (-9i128).abs(), (-9i128).signum());
    println!("{:?}", 258u128.to_le_bytes());
    println!("{}", u128::from_le_bytes([1; 16]));
    println!("{} {}", 7u128.max(9), (-3i128).min(2));
    println!("{}", 2u128.saturating_sub(5));
}
"##;
    assert_eq!(
        run(src),
        r##"[3, 5, 18446744073709551616, 1237940039285380274899124224]
1237940057732124348608675848 265252859812191058636308480000000
Some("big") None
[Id(2), Id(9), Id(1208925819614629174706176)] true
Ok(340282366920938463463374607431768211455)
true
Ok(-12345678901234567890123)
42 -7
true Ok(99)
true
[10, 11, 12, 13]
None None
128 100
9 -1
[2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
1334440654591915542993625911497130241
9 -3
0
"##
    );
}

/// Division of numbers of every size, signed and unsigned, against `q * d +
/// r == n`; and the results, which rustc's match.
#[test]
fn division_agrees_with_multiplication() {
    let src = r##"fn next(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

fn main() {
    let mut s: u64 = 88172645463325252;
    let mut sum: u128 = 0;
    let mut bad = 0;
    for i in 0..3000u32 {
        let a = ((next(&mut s) as u128) << 64) | next(&mut s) as u128;
        let b = ((next(&mut s) as u128) << 64) | next(&mut s) as u128;
        let n = a >> (i % 128);
        let d = b >> ((i / 128) % 128);
        if d == 0 {
            continue;
        }
        let q = n / d;
        let r = n % d;
        if r >= d || q.wrapping_mul(d).wrapping_add(r) != n {
            bad += 1;
        }
        sum = sum.wrapping_mul(31).wrapping_add(q ^ (r << 3));
        let (x, y) = (n as i128, d as i128);
        if y != 0 && !(x == i128::MIN && y == -1) {
            sum = sum.wrapping_add((x / y) as u128 ^ (x % y) as u128);
        }
    }
    println!("{} {}", bad, sum);
    println!("{}", u128::MAX / 3);
    println!("{}", u128::MAX % 10_000_000_000_000_000_000);
    println!("{}", (u128::MAX - 5) / (u128::MAX - 7));
    println!("{}", 0xFFFF_FFFF_FFFF_FFFF_0000_0000_0000_0001u128 / 0xFFFF_FFFF_0000_0001u128);
}
"##;
    assert_eq!(
        run(src),
        r##"0 331501191488709064881941872093664777298
113427455640312821154458202477256070485
3374607431768211455
1
18446744078004518910
"##
    );
}

/// Dividing by zero panics as Rust's does.
#[test]
fn dividing_by_zero_panics() {
    let src = r#"
fn main() {
    let d: u128 = "0".parse().unwrap();
    println!("{}", (1u128 << 100) / d);
}
"#;
    assert!(
        run(src).contains("attempt to divide by zero"),
        "{}",
        run(src)
    );
}

/// `{:x}`, `{:X}`, `{:o}` and `{:b}`, with `#`, widths, alignment, `+`
/// and zeros after the prefix; an `i128` as its two's complement bits.
#[test]
fn hexadecimal_octal_and_binary() {
    let src = r##"fn main() {
    let a: u128 = 0xDEAD_BEEF_0123_4567_89AB_CDEF_FEDC_BA98;
    let b: i128 = -42;
    println!("{:x} {:X} {:o}", a, a, a);
    println!("{:b}", 5u128 << 70);
    println!("{:x} {:#x} {:#b}", b, b, -1i128);
    println!("[{:#034x}] [{:>40x}] [{:<8X}] [{:^9o}] [{:+x}]", 255u128, a, 3u128, 8u128, 10u128);
    println!("{:x} {:o} {:b} {:#X}", 0u128, 0u128, 0u128, 0u128);
    println!("{:032x}", u128::MAX);
    println!("{:?}", format!("{:x}-{:#o}", 1u128 << 127, 1i128 << 126));
    let h: u128 = (0..16u32).fold(0, |acc, i| (acc << 8) | (i * 17) as u128);
    println!("{:032x}", h);
}
"##;
    assert_eq!(
        run(src),
        r##"deadbeef0123456789abcdeffedcba98 DEADBEEF0123456789ABCDEFFEDCBA98 3365333735700221505317046536336777667135230
1010000000000000000000000000000000000000000000000000000000000000000000000
ffffffffffffffffffffffffffffffd6 0xffffffffffffffffffffffffffffffd6 0b11111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111
[0x000000000000000000000000000000ff] [        deadbeef0123456789abcdeffedcba98] [3       ] [   10    ] [+a]
0 0 0 0x0
ffffffffffffffffffffffffffffffff
"80000000000000000000000000000000-0o1000000000000000000000000000000000000000000"
00112233445566778899aabbccddeeff
"##
    );
}

/// Shifts by every amount, signed and unsigned, multiplication, the bit
/// operators and comparisons (inline in WebAssembly), against rustc's.
#[test]
fn shifts_and_products_agree_with_rustc() {
    let src = r##"fn next(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

fn main() {
    let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut acc: u128 = 0;
    let mut sacc: i128 = 0;
    for round in 0..40u32 {
        let a = ((next(&mut s) as u128) << 64) | next(&mut s) as u128;
        let b = ((next(&mut s) as u128) << 64) | next(&mut s) as u128;
        let x = a as i128;
        for n in 0..128u32 {
            acc = acc.wrapping_add((a << n) ^ (b >> n)).rotate_left(1);
            sacc = sacc.wrapping_add(x >> n) ^ ((x << n) as i128);
        }
        acc = acc.wrapping_add(a.wrapping_mul(b)) ^ (a & b) ^ (a | !b);
        sacc = sacc.wrapping_sub(x.wrapping_mul(-(b as i128)));
        if a < b || x <= -5 || a >= b && x > 0 {
            acc = acc.wrapping_add(round as u128);
        }
        let k: u8 = (round * 3) as u8;
        acc ^= a << k;
        sacc ^= x >> (k as u64);
    }
    println!("{} {}", acc, sacc);
    println!("{} {}", u128::MAX.wrapping_mul(u128::MAX), (-7i128).wrapping_mul(i128::MIN + 3));
    println!("{} {} {}", 1u128 << 127 >> 127, -1i128 >> 100, (i128::MIN >> 64) as i64);
    println!("{} {}", 0u128.wrapping_sub(1) == u128::MAX, -(5i128) + 3);
}
"##;
    assert_eq!(
        run(src),
        r##"180003249115921016004050165243811304569 -82845252473340791904493600066995402988
1 170141183460469231731687303715884105707
1 -1 -9223372036854775808
true -2
"##
    );
}

/// The operators are inline rather than calls: 100,000 rounds of a
/// multiply, add, shifts and a comparison take 56 million fuel (as calls
/// of the library's functions, 362 million; on `u64`, 9.5 million).
#[test]
fn operators_are_inline() {
    let src = r##"fn main() {
    let mut x: u128 = 12345;
    let mut acc: u128 = 0;
    for i in 0..100_000u32 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(i as u128);
        acc ^= (x >> 17) & (x << 3) | (x - 1);
        if acc < x { acc += 1; }
    }
    println!("{}", acc % 1000);
}
"##;
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let fuel = 1_000_000_000;
    let rt = Runtime::new(RuntimeConfig {
        fuel_per_instance: fuel,
        ..RuntimeConfig::default()
    })
    .unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    assert!(instance.call("main", &[]).is_ok());
    let used = fuel - instance.remaining_fuel();
    assert!(used < 100_000_000, "{used}");
}
