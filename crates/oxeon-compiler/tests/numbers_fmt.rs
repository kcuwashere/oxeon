//! Float constants and `std::f64::consts`, a `Formatter`'s spec with
//! `pad`, and `Iterator::copied` and `cloned`.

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

#[test]
fn constants_and_padding() {
    let out = run(r##"
use std::f32::consts::PI;
use std::fmt;

struct Name(&'static str);
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(self.0)
    }
}
struct Plain(i32);
impl fmt::Display for Plain {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if f.alternate() { write!(f, "#{}", self.0) } else { write!(f, "{}", self.0) }
    }
}
struct Dist(f64);
impl fmt::Display for Dist {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match f.precision() {
            Some(p) => write!(f, "{} m to {} places", self.0, p),
            None => write!(f, "{} m", self.0),
        }
    }
}

pub fn main() {
    println!("[{:>6}] [{:<6}] [{:^7}] [{:*>5}] [{:.2}]", Name("ab"), Name("ab"), Name("ab"), Name("x"), Name("hello"));
    println!("{} {:#} {:?}", Plain(3), Plain(3), Name("q").to_string());
    println!("{:.3} {}", PI, std::f64::consts::E);
    println!("{} {} {} {}", f64::MAX, f32::MIN, f64::EPSILON, f32::MIN_POSITIVE);
    println!("{} {} {} {}", f64::INFINITY, f32::NEG_INFINITY, f64::NAN.is_nan(), (1.0_f64 / 3.0) < f64::INFINITY);
    println!("{:.1} {}", Dist(2.5), Dist(1.0));
    let tau = std::f64::consts::TAU;
    println!("{:.4}", tau / 2.0);
}
"##);
    assert_eq!(
        out,
        "[    ab] [ab    ] [  ab   ] [****x] [he]\n3 #3 \"q\"\n3.142 2.718281828459045\n"
            .to_owned()
            + "179769313486231570000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000 -340282350000000000000000000000000000000 0.0000000000000002220446049250313 0.000000000000000000000000000000000000011754944\n"
            + "inf -inf true true\n2.5 m to 1 places 1 m\n3.1416\n"
    );
}

#[test]
fn copied_and_cloned() {
    let out = run(r#"
pub fn main() {
    let v = vec![3, 1, 4];
    let w: Vec<i32> = v.iter().copied().collect();
    let m = v.iter().copied().max();
    let total: i32 = v.iter().copied().map(|x| x * 2).sum();
    let names = vec![String::from("a"), String::from("b")];
    let owned: Vec<String> = names.iter().cloned().collect();
    let xs = [2.5, -1.0, 7.25];
    let top = xs.iter().copied().fold(f64::MIN, |a, b| a.max(b));
    println!("{:?} {:?} {} {:?} {}", w, m, total, owned, top);
}
"#);
    assert_eq!(out, "[3, 1, 4] Some(4) 16 [\"a\", \"b\"] 7.25\n");
}

/// Widths and precisions from arguments: `{:1$}`, `{:w$}`, `{:.*}` (the
/// precision, then the value), `{:.p$}`, and named ones.
#[test]
fn widths_and_precisions_from_arguments() {
    let src = "fn main() {\n\
                   let w = 6;\n\
                   let p = 2;\n\
                   println!(\"[{:1$}]\", 42, 5);\n\
                   println!(\"[{:.*}]\", 3, 1.5);\n\
                   println!(\"[{:w$}] [{:>w$.p$}]\", 7, 2.25);\n\
                   println!(\"[{:>width$}]\", \"ab\", width = 4);\n\
               }\n";
    assert_eq!(run(src), "[   42]\n[1.500]\n[     7] [  2.25]\n[  ab]\n");
}
