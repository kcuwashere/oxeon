//! `Default`, `std::mem`, `cmp::Reverse` and `std::time::Duration`, as Rust's.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints.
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
    instance.call("main", &[]).unwrap();
    let mut out = String::new();
    for call in &instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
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

/// `#[derive(Default)]`, `T::default()` through a bound, `Default::default()`, the library's defaults; `mem::swap`, `take` and `replace`; `unwrap_or_default`; sorting with `Reverse`.
#[test]
fn defaults_mem_and_reverse() {
    let out = run(r#"
use std::mem;
use std::cmp::Reverse;
#[derive(Default, Debug, Clone, PartialEq)]
struct Cfg { n: i32, name: String, on: bool, v: Vec<u8> }
fn make<T: Default>() -> T { T::default() }
fn main() {
    let c: Cfg = Default::default();
    let d = Cfg::default();
    let x: i32 = make();
    println!("{:?} {} {}", c, d == c, x);
    let mut a = 1; let mut b = 2;
    mem::swap(&mut a, &mut b);
    let mut s = String::from("hi");
    let t = mem::take(&mut s);
    let old = mem::replace(&mut a, 10);
    println!("{a} {b} {s:?} {t} {old}");
    let o: Option<String> = None;
    println!("{:?}", o.unwrap_or_default());
    let mut v = vec![3, 1, 2];
    v.sort_by_key(|x| Reverse(*x));
    println!("{:?} {}", v, Reverse(1) < Reverse(2));
    let e: Vec<i32> = Vec::default();
    let tu: (i32, bool) = Default::default();
    println!("{:?} {:?}", e, tu);
}
"#);
    assert_eq!(
        out,
        "Cfg { n: 0, name: \"\", on: false, v: [] } true 0\n10 1 \"\" hi 2\n\"\"\n[3, 2, 1] false\n[] (0, false)\n"
    );
}

/// `Duration`'s arithmetic and Rust's `Debug` for it; an enum's `#[default]` variant; a type's own `impl Default`; `mem::take` on a `Vec`.
#[test]
fn durations_and_derived_enums() {
    let out = run(r#"
use std::time::Duration;
#[derive(Default, Debug, PartialEq)]
enum Mode { Walk, #[default] Idle, Run }
#[derive(Default, Debug)]
struct S { m: Mode, t: (u8, f32), o: Option<i32> }
struct P { x: i32 }
impl Default for P { fn default() -> P { P { x: 7 } } }
fn main() {
    let a = Duration::from_millis(1500);
    let b = Duration::from_secs(2) + Duration::from_micros(3);
    println!("{:?} {:?} {:?} {:?} {:?}", a, b, Duration::from_millis(250), Duration::from_nanos(3500), Duration::ZERO);
    println!("{} {} {:?} {}", a.as_secs_f32(), (b - a).subsec_millis(), a * 3, a < b);
    println!("{:?} {:?}", a.checked_sub(b), Duration::from_secs_f64(0.25));
    println!("{:?} {}", S::default(), P::default().x);
    let mut v = vec![1, 2];
    let old = std::mem::take(&mut v);
    println!("{:?} {:?} {:?}", v, old, Mode::default() == Mode::Idle);
}
"#);
    assert_eq!(
        out,
        "1.5s 2.000003s 250ms 3.5µs 0ns\n1.5 500 4.5s true\nNone 250ms\nS { m: Idle, t: (0, 0.0), o: None } 7\n[] [1, 2] true\n"
    );
}

/// A type with no default doesn't meet `T: Default`, and has no `default`.
#[test]
fn no_default() {
    assert_eq!(
        errors(
            "struct N;\n\
             fn make<T: Default>() -> T { T::default() }\n\
             fn main() { let n: N = make(); let m = N::default(); }\n"
        ),
        [
            "the trait `Default` isn't implemented for `N`",
            "no function or associated item named `default` found for `N`"
        ]
    );
}

/// `Pair::<u8>::default()` and `<Pair<String>>::default()` with a derived
/// `Default` (the type's arguments were lost), and `Self::name()` in a
/// trait's default method (it wasn't compiled).
#[test]
fn type_arguments_in_paths_and_self_functions() {
    let src = r#"#[derive(Debug, Default, Clone, PartialEq)]
struct Pair<T> { a: T, b: T }
trait Shape { const SIDES: u32; fn name() -> &'static str; fn describe(&self) -> String { format!("{} with {} sides", Self::name(), Self::SIDES) } fn twice() -> String { format!("{0}{0}", Self::name()) } }
struct Tri;
impl Shape for Tri { const SIDES: u32 = 3; fn name() -> &'static str { "tri" } }
pub fn main() {
    let p = Pair::<u8>::default();
    let q = <Pair<String>>::default();
    let r: Pair<i64> = Pair { a: 1, ..Default::default() };
    println!("{:?} {:?} {:?} {}", p, q, r, p == Pair::<u8>::default());
    println!("{} {}", Tri.describe(), Tri::twice());
}
"#;
    assert_eq!(
        run(src),
        "Pair { a: 0, b: 0 } Pair { a: \"\", b: \"\" } Pair { a: 1, b: 0 } true\ntri with 3 sides tritri\n"
    );
}

/// A game's type deriving `Default` (in the bindings mods are compiled
/// with), built by a constructor of the game's with `..Default::default()`,
/// whose fields' types have their own `impl Default`: those are compiled
/// too, though only the derived impl calls them (as Bevy's
/// `Sprite::from_color` needs `SpriteImageMode`'s and `Color`'s).
#[test]
fn a_game_types_derived_default_uses_its_fields_own_defaults() {
    let bindings = r#"
#[derive(Debug)]
pub enum Tint { Red, Blue(u32) }
impl Default for Tint { fn default() -> Tint { Tint::Blue(7) } }
#[derive(Debug)]
pub struct Coat { pub layers: u32 }
impl Default for Coat { fn default() -> Coat { Coat { layers: 2 } } }
#[derive(Debug)]
pub enum Finish { Matte(Coat), Gloss }
impl Default for Finish { fn default() -> Finish { Finish::Matte(Coat::default()) } }
#[derive(Debug, Default)]
pub struct Paint { pub tint: Tint, pub finish: Finish, pub spare: Option<Tint>, pub n: u32 }
impl Paint {
    pub fn with(n: u32) -> Paint { Paint { n, ..Default::default() } }
}
"#;
    let prelude = format!("{}{bindings}", oxeon_compiler::bevy_prelude());
    let source = "use bevy::prelude::*;\n\
                  pub fn f() -> i32 { let p = Paint::with(100); info!(\"{p:?}\"); p.n as i32 }\n";
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        ..Default::default()
    };
    let compiled = match oxeon_compiler::compile_with_options(source, &prelude, &options) {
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
    assert_eq!(instance.call_i32("f").unwrap(), 100);
    let logs: Vec<String> = instance
        .take_host_calls()
        .iter()
        .filter_map(|call| match call {
            HostCall::Log { site, args } => {
                Some(render(&compiled.log_sites[*site as usize].pieces, args))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        logs,
        ["Paint { tint: Blue(7), finish: Matte(Coat { layers: 2 }), spare: None, n: 100 }"]
    );
}
