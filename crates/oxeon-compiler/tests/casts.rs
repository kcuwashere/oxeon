//! `as`: a coercion or one of Rust's primitive casts, and nothing else.
//! Expected output and errors come from `rustc --edition 2021`.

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

/// The errors' codes and messages.
fn errors(body: &str) -> Vec<(String, String)> {
    let src = format!("fn main() {{ {body} }}\n");
    match oxeon_compiler::compile(&src) {
        Ok(_) => Vec::new(),
        Err(e) => e
            .into_iter()
            .map(|d| (d.code.unwrap_or_default().to_string(), d.message))
            .collect(),
    }
}

fn error(body: &str) -> (String, String) {
    let found = errors(body);
    assert_eq!(found.len(), 1, "{body}: {found:?}");
    found.into_iter().next().unwrap()
}

#[test]
fn primitive_casts_and_coercions() {
    assert_eq!(
        run("#[derive(Clone, Copy)]\n\
             enum Level { Low, High = 5 }\n\
             fn add(a: i32, b: i32) -> i32 { a + b }\n\
             fn main() {\n\
                 let x: u32 = 300;\n\
                 println!(\"{} {} {} {}\", x as u8, x as i64, x as f32, -1i32 as u32);\n\
                 println!(\"{} {} {}\", 3.9f64 as i32, -1.5f32 as u8, 1e10f64 as i32);\n\
                 println!(\"{} {} {}\", true as i32, 'a' as u32, 97u8 as char);\n\
                 println!(\"{} {}\", Level::Low as i32, Level::High as u8);\n\
                 let f = add as fn(i32, i32) -> i32;\n\
                 println!(\"{}\", f(1, 2));\n\
                 let w: u16 = 7;\n\
                 let v: u64 = w as _;\n\
                 let z = 1 as u8;\n\
                 println!(\"{} {}\", v, z);\n\
                 let mut y = 5u32;\n\
                 let r = &mut y;\n\
                 let shared = r as &u32;\n\
                 println!(\"{}\", shared);\n\
                 let arr = [1, 2, 3];\n\
                 let s = &arr as &[i32];\n\
                 let t: (u8, u8) = (1, 2);\n\
                 println!(\"{:?} {:?} {}\", s, t as (u8, u8), x as u32);\n\
             }\n"),
        "44 300 300 4294967295\n3 0 2147483647\n1 97 a\n0 5\n3\n7 1\n5\n[1, 2, 3] (1, 2) 300\n"
    );
}

/// Raw pointer casts rustc accepts (checked only: what they point to isn't
/// read here).
#[test]
fn raw_pointer_casts() {
    assert_eq!(
        errors(
            "let mut x = 1u32; let p = &x as *const u32; let a = [1u8; 3]; \
             let e = &a as *const u8; let m = &mut x as *mut u32; let c = m as *const u32; \
             let back = c as *mut u32; let wider = c as *const u64; let n = c as usize; \
             let q = n as *const u8; let s: &[u8] = &a; let sp = s as *const [u8]; \
             let thin = sp as *const u8; fn f() {} let fa = f as usize; let fp = f as *const (); \
             let lit = 3 as *const u8; let _ = (p, e, back, wider, q, thin, fa, fp, lit);"
        ),
        []
    );
}

#[test]
fn reference_to_another_type_is_refused() {
    // It read the `u32`'s memory as a `u64`.
    assert_eq!(
        error("let x: u32 = 1; let y = &x as &u64; let _ = y;"),
        (
            "E0605".into(),
            "non-primitive cast: `&u32` as `&u64`".into()
        )
    );
    assert_eq!(
        error("let x = 1u8; let r = &x; let y = r as u32; let _ = y;"),
        ("E0606".into(), "casting `&u8` as `u32` is invalid".into())
    );
    assert_eq!(
        error("let x = 1u32; let p = &x as *const u64; let _ = p;"),
        (
            "E0606".into(),
            "casting `&u32` as `*const u64` is invalid".into()
        )
    );
    assert_eq!(
        error("let x = 1u32; let p = &x as *mut u32; let _ = p;"),
        (
            "E0606".into(),
            "casting `&u32` as `*mut u32` is invalid".into()
        )
    );
}

#[test]
fn non_primitive_casts() {
    assert_eq!(
        error("let s = String::new(); let n = s as u32; let _ = n;"),
        (
            "E0605".into(),
            "non-primitive cast: `String` as `u32`".into()
        )
    );
    assert_eq!(
        error("let x = 1i32; let y = x as Option<i32>; let _ = y;"),
        (
            "E0605".into(),
            "non-primitive cast: `i32` as `Option<i32>`".into()
        )
    );
    assert_eq!(
        error("let t = (1, 2); let u = t as (u8, u8); let _ = u;"),
        (
            "E0605".into(),
            "non-primitive cast: `(i32, i32)` as `(u8, u8)`".into()
        )
    );
    assert_eq!(
        error("let c = |x: u8| x; let n = c as usize; let _ = n;").0,
        "E0605"
    );
}

#[test]
fn char_and_bool_targets() {
    assert_eq!(
        error("let x = 5u32; let c = x as char; let _ = c;"),
        (
            "E0604".into(),
            "only `u8` can be cast as `char`, not `u32`".into()
        )
    );
    assert_eq!(
        error("let c = 1.5f32 as char; let _ = c;"),
        (
            "E0604".into(),
            "only `u8` can be cast as `char`, not `f32`".into()
        )
    );
    assert_eq!(
        error("let x = 5i32; let b = x as bool; let _ = b;"),
        ("E0054".into(), "cannot cast `i32` as `bool`".into())
    );
    assert_eq!(
        error("let b = true; let f = b as f32; let _ = f;"),
        ("E0606".into(), "casting `bool` as `f32` is invalid".into())
    );
}

#[test]
fn pointer_casts_that_lose_or_invent_a_length() {
    assert_eq!(
        error("let p = &1u8 as *const u8; let q = p as *const [u8]; let _ = q;"),
        (
            "E0607".into(),
            "cannot cast thin pointer `*const u8` to wide pointer `*const [u8]`".into()
        )
    );
    assert_eq!(
        error("let s: &[u8] = &[1]; let p = s as *const [u8]; let n = p as usize; let _ = n;"),
        (
            "E0606".into(),
            "casting `*const [u8]` as `usize` is invalid".into()
        )
    );
    assert_eq!(
        error("let m = 1.0f32 as *const u8; let _ = m;"),
        (
            "E0606".into(),
            "casting `f32` as `*const u8` is invalid".into()
        )
    );
}

/// A literal cast to `char` is a `u8` (rustc types it so); a variable
/// holding one is an `i32`.
#[test]
fn literals_cast_to_char() {
    assert_eq!(
        run("fn main() { let c = 65 as char; println!(\"{}\", c); }\n"),
        "A\n"
    );
    assert_eq!(
        error("let x = 65; let c = x as char; let _ = c;"),
        (
            "E0604".into(),
            "only `u8` can be cast as `char`, not `i32`".into()
        )
    );
}

/// A pointer becomes a wide pointer by an unsizing (`[T; N]` to `[T]`, a
/// `T: Trait` to `dyn Trait`); two wide pointers need the same metadata.
#[test]
fn unsizing_pointer_casts() {
    let items = "trait Tr {}\ntrait U {}\nstruct S;\nimpl Tr for S {}\n";
    let errors = |body: &str| errors(&format!("}}\n{items}fn f() {{ {body}"));
    for ok in [
        "let s = S; let _p = &s as *const dyn Tr;",
        "let s = S; let _p = &s as *const S as *const dyn Tr;",
        "let a = [1i32, 2, 3]; let _q = &a as *const [i32];",
        "let mut a = [1i32, 2, 3]; let _q = &mut a as *mut [i32];",
        "let mut a = [1i32, 2, 3]; let p = &mut a as *mut [i32; 3]; let _q = p as *mut [i32];",
        "let s = S; let p = &s as *const S; let _q = p as *const dyn Tr;",
        "let s = S; let p = &s as *const dyn Tr; let _q = p as *mut dyn Tr;",
        "let a = [1u8]; let p = &a[..] as *const [u8]; let _q = p as *const [i8];",
    ] {
        assert_eq!(errors(ok), Vec::new(), "{ok}");
    }
    assert_eq!(
        errors("let a = [1i32]; let p = &a[..] as *const [i32]; let _q = p as *const dyn Tr;"),
        vec![(
            "E0277".into(),
            "the size for values of type `[i32]` cannot be known at compilation time".into()
        )]
    );
    assert_eq!(
        errors("let s = S; let p = &s as *const dyn Tr; let _q = p as *const [i32];"),
        vec![(
            "E0606".into(),
            "casting `*const dyn Tr` as `*const [i32]` is invalid".into()
        )]
    );
    assert_eq!(
        errors("let s = S; let p = &s as *const dyn Tr; let _q = p as *const dyn U;"),
        vec![(
            "E0606".into(),
            "casting `*const dyn Tr` as `*const dyn U` is invalid".into()
        )]
    );
}
