//! Backtraces: with `RuntimeConfig::backtraces` (`RUST_BACKTRACE=1`), a
//! panic records where it happened, each frame by its function's name and
//! its place in the program, from the module's `name` and `oxeon.lines`
//! sections.

use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// The backtrace `main`'s panic recorded, with backtraces on or off.
fn backtrace(src: &str, on: bool) -> Option<String> {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(notes.is_empty(), "{notes:#?}");
    let rt = Runtime::new(RuntimeConfig {
        backtraces: on,
        ..RuntimeConfig::default()
    })
    .unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    assert!(instance.call("main", &[]).is_err(), "it panics");
    let calls = instance.take_host_calls();
    HostCall::backtrace_in(&calls).map(str::to_owned)
}

const NESTED: &str = "struct Stack {\n    items: Vec<i32>,\n}\n\
impl Stack {\n    fn top(&self) -> i32 {\n        self.items[3]\n    }\n}\n\
fn helper(s: &Stack) -> i32 {\n    s.top() + 1\n}\n\
fn main() {\n    let s = Stack { items: vec![1, 2] };\n    let apply = |s: &Stack| helper(s);\n    println!(\"{}\", apply(&s));\n}\n";

/// Each frame, innermost first: a method, a function, a closure (named by
/// the function it's in, as Rust names it) and `main`, each with the line
/// and column it's at.
#[test]
fn a_panic_shows_each_frame_and_where_it_is() {
    assert_eq!(
        backtrace(NESTED, true).as_deref(),
        Some(
            "stack backtrace:\n   0: Stack::top\n             at 6:19\n   1: helper\n             at 10:7\n   2: main::{{closure}}\n             at 14:29\n   3: main\n             at 15:20"
        )
    );
    // Off unless asked for, as in Rust.
    assert_eq!(backtrace(NESTED, false), None);
}

/// A trap Rust panics on (dividing by zero) has one too, and the library's
/// functions are named, without a place of their own.
#[test]
fn traps_and_the_library_have_frames() {
    let divide = "fn divide(a: i32, b: i32) -> i32 {\n    a / b\n}\n\
                  fn main() {\n    let zero = \"\".len() as i32;\n    println!(\"{}\", divide(1, zero));\n}\n";
    assert_eq!(
        backtrace(divide, true).as_deref(),
        Some(
            "stack backtrace:\n   0: divide\n             at 2:5\n   1: main\n             at 6:20"
        )
    );
    let unwrap = "fn first<T: Copy>(items: &[T]) -> T {\n    *items.get(5).unwrap()\n}\n\
                  fn main() {\n    println!(\"{}\", first(&[1, 2, 3]));\n}\n";
    let trace = backtrace(unwrap, true).unwrap();
    assert!(
        trace.starts_with("stack backtrace:\n   0: Option::unwrap::<&i32>\n   1: first::<i32>\n             at 2:19\n"),
        "{trace}"
    );
}

/// A caught panic's backtrace isn't kept for the one that stops `main`.
#[test]
fn a_caught_panic_leaves_no_backtrace() {
    let src = "fn main() {\n    let caught = std::panic::catch_unwind(|| {\n        let v: Vec<u8> = Vec::new();\n        v[1]\n    });\n    println!(\"{}\", caught.is_err());\n    let n: Option<u8> = None;\n    n.expect(\"second\");\n}\n";
    let trace = backtrace(src, true).unwrap();
    assert!(!trace.contains("{{closure}}"), "{trace}");
    assert!(trace.contains("   1: main\n             at 8:7"), "{trace}");
}
