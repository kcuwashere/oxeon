//! `Send` and `Sync`: Rust's auto traits, checked where a bound asks for
//! one and where a value becomes a `dyn Trait + Send`. Each verdict and
//! message is rustc's for the same program.

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

const PRELUDE: &str = r#"fn needs_send<T: Send>(_t: T) {}
fn needs_sync<T: Sync>(_t: &T) {}
#[allow(unused_imports)] use std::rc::Rc;
#[allow(unused_imports)] use std::cell::{Cell, RefCell};
#[allow(unused_imports)] use std::sync::Arc;
"#;

/// What `main` prints.
fn run(main: &str) -> String {
    let src = format!("{PRELUDE}{main}");
    let compiled = match oxeon_compiler::compile(&src) {
        Ok(c) => c,
        Err(e) => panic!("{e:#?}"),
    };
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    instance.call("main", &[]).unwrap();
    let mut out = String::new();
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
        }
    }
    out
}

/// The one error, and its notes.
fn error(main: &str) -> (String, Vec<String>) {
    let src = format!("{PRELUDE}{main}");
    let errors = oxeon_compiler::compile(&src).err().expect("an error");
    assert_eq!(errors.len(), 1, "{errors:#?}");
    let e = &errors[0];
    assert_eq!(e.code, Some("E0277"));
    (e.message.clone(), e.notes.clone())
}

/// What's made of `Send` parts is `Send`: numbers, `String`, `Vec`, `Arc`
/// of what's `Send` and `Sync`, closures capturing them, recursive types,
/// enums, `dyn Fn() + Send`, and a type with `unsafe impl Send`.
#[test]
fn what_is_send() {
    assert_eq!(
        run(r#"struct Node { v: String, next: Option<Box<Node>> }
enum E { A(String), B(Vec<u8>) }
struct W(Rc<u8>);
unsafe impl Send for W {}
fn pass<T: Send>(t: T) { needs_send(t) }
fn main() {
    let n = 1;
    needs_send(Arc::new(String::from("x")));
    needs_send(vec![String::new()]);
    let f: Box<dyn Fn() -> i32 + Send> = Box::new(|| 3);
    needs_send(f);
    needs_send(|| n + 1);
    needs_send(Node { v: String::new(), next: None });
    needs_send(E::A(String::new()));
    needs_send(E::B(Vec::new()));
    needs_send(W(Rc::new(1)));
    pass(5u8);
    needs_sync(&Arc::new(5));
    needs_sync(&Cell::new(1).get());
    println!("ok");
}"#),
        "ok\n"
    );
}

#[test]
fn an_rc_moved_into_a_closure() {
    let (message, notes) =
        error(r#"fn main() { let r = Rc::new(5); needs_send(move || println!("{}", r)); }"#);
    assert_eq!(message, "`Rc<i32>` cannot be sent between threads safely");
    assert!(
        notes
            .iter()
            .any(|n| n == "required because `r` is used within this closure"),
        "{notes:?}"
    );
}

#[test]
fn an_arc_of_a_refcell() {
    let (message, _) = error(r#"fn main() { let a = Arc::new(RefCell::new(1)); needs_send(a); }"#);
    assert_eq!(
        message,
        "`RefCell<i32>` cannot be shared between threads safely"
    );
}

#[test]
fn a_cell_borrowed_by_a_closure() {
    let (message, notes) = error(r#"fn main() { let c = Cell::new(1); needs_send(|| c.get()); }"#);
    assert_eq!(
        message,
        "`Cell<i32>` cannot be shared between threads safely"
    );
    assert!(
        notes
            .iter()
            .any(|n| n == "required because `c` is used within this closure"),
        "{notes:?}"
    );
}

#[test]
fn a_vec_of_rcs() {
    let (message, _) = error(r#"fn main() { needs_send(vec![Rc::new(String::new())]); }"#);
    assert_eq!(
        message,
        "`Rc<String>` cannot be sent between threads safely"
    );
}

#[test]
fn a_struct_holding_an_rc() {
    let (message, _) =
        error(r#"struct S { r: Rc<u8> } fn main() { needs_send(S { r: Rc::new(1) }); }"#);
    assert_eq!(message, "`Rc<u8>` cannot be sent between threads safely");
}

#[test]
fn a_parameter_without_the_bound() {
    let (message, _) = error(r#"fn f<T>(t: T) { needs_send(t) } fn main() { f(1); }"#);
    assert_eq!(message, "`T` cannot be sent between threads safely");
}

#[test]
fn into_a_dyn_that_is_send() {
    let (message, _) = error(
        r#"fn main() { let r = Rc::new(1); let b: Box<dyn Fn() + Send> = Box::new(move || println!("{}", r)); b(); }"#,
    );
    assert_eq!(message, "`Rc<i32>` cannot be sent between threads safely");
}

#[test]
fn a_dyn_that_isnt_send() {
    let (message, _) =
        error(r#"fn main() { let b: Box<dyn Fn()> = Box::new(|| {}); needs_send(b); }"#);
    assert_eq!(message, "`dyn Fn()` cannot be sent between threads safely");
}

#[test]
fn a_refcell_shared() {
    let (message, _) = error(r#"fn main() { let c = RefCell::new(1); needs_sync(&c); }"#);
    assert_eq!(
        message,
        "`RefCell<i32>` cannot be shared between threads safely"
    );
}
