//! `#[cfg(..)]` on items, as rustc decides it for a program built for
//! `wasm32-wasip1` (what Oxeon builds), with `oxeon` set: `not`, `all`,
//! `any`, names and `key = "value"`. A name Oxeon doesn't know doesn't
//! hold, as in rustc.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints.
fn run(src: &str) -> String {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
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

/// Each item kept or left out as its predicate says, in modules, impls and
/// traits too; two items of one name, one for each side, don't clash.
#[test]
fn cfg_keeps_what_holds() {
    let src = r#"
#[cfg(oxeon)]
fn which() -> &'static str { "oxeon" }
#[cfg(not(oxeon))]
fn which() -> &'static str { "rustc" }

#[cfg(all(target_os = "wasi", target_arch = "wasm32", not(unix), not(windows)))]
fn target() -> &'static str { "wasi" }
#[cfg(not(all(target_os = "wasi", target_arch = "wasm32", not(unix), not(windows))))]
fn target() -> &'static str { "other" }

#[cfg(any(feature = "fast", target_pointer_width = "32"))]
const WIDTH: u32 = 32;
#[cfg(not(any(feature = "fast", target_pointer_width = "32")))]
const WIDTH: u32 = 64;

mod inner {
    #[cfg(debug_assertions)]
    pub fn checks() -> bool { true }
    #[cfg(not(debug_assertions))]
    pub fn checks() -> bool { false }
}

struct S;
impl S {
    #[cfg(feature = "x")]
    fn f(&self) -> i32 { 1 }
    #[cfg(not(feature = "x"))]
    fn f(&self) -> i32 { 2 }
}

trait T {
    #[cfg(unix)]
    fn g(&self) -> i32 { 1 }
    #[cfg(not(unix))]
    fn g(&self) -> i32 { 3 }
}
impl T for S {}

#[cfg(test)]
fn only_in_tests() {}

fn main() {
    println!("{} {} {} {} {} {}", which(), target(), WIDTH, inner::checks(), S.f(), S.g());
}
"#;
    assert_eq!(run(src), "oxeon wasi 32 true 2 3\n");
}
