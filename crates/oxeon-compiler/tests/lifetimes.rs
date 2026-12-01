//! Lifetimes in signatures, a variable's scope (E0597), and variables
//! declared without a value (`let x;`, E0381).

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
    for call in instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[site as usize].pieces, &args));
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

/// What a function returns borrows only what its signature says: written
/// lifetimes, or Rust's elision rules.
#[test]
fn results_borrow_what_signatures_say() {
    let src = "fn longest<'a>(a: &'a str, b: &'a str) -> &'a str { if a.len() > b.len() { a } else { b } }\n\
               fn first_word(s: &str) -> &str { s.split(' ').next().unwrap_or(\"\") }\n\
               fn pick<'a, 'b>(a: &'a str, _b: &'b str) -> &'a str { a }\n\
               struct View<'a> { text: &'a str }\n\
               impl<'a> View<'a> { fn get(&self) -> &'a str { self.text } }\n\
               fn main() {\n\
                   let s = String::from(\"hello world\");\n\
                   let w = first_word(&s);\n\
                   let l = longest(w, \"hi\");\n\
                   let v = View { text: &s };\n\
                   let r;\n\
                   { let b = String::from(\"y\"); r = pick(&s, &b); }\n\
                   println!(\"{} {} {} {}\", w, l, v.get(), r);\n\
               }\n";
    assert_eq!(run(src), "hello hello hello world hello world\n");
}

#[test]
fn a_borrow_cant_outlive_its_variable() {
    let e = errors(
        "fn first_word(s: &str) -> &str { s.split(' ').next().unwrap_or(\"\") }\n\
         fn main() { let w; { let s = String::from(\"a b\"); w = first_word(&s); } println!(\"{}\", w); }\n",
    );
    assert_eq!(e, ["`s` does not live long enough"]);
    let e = errors("fn main() { let w: &i32; { let s = 5; w = &s; } println!(\"{}\", w); }\n");
    assert_eq!(e, ["`s` does not live long enough"]);
}

/// `let x;` then one assignment on each path initializes it; a second one,
/// or a use before one, is an error.
#[test]
fn variables_declared_without_a_value() {
    let src = "fn main() {\n\
                   let mut t = 0;\n\
                   for i in 0..3 { let x; x = i * 2; t += x; }\n\
                   let y;\n\
                   if t > 2 { y = 1; } else { y = 2; }\n\
                   let z; { z = 5; }\n\
                   println!(\"{} {} {}\", t, y, z);\n\
               }\n";
    assert_eq!(run(src), "6 1 5\n");
    assert_eq!(
        errors("fn main() { let r; r = 5; r = 6; println!(\"{}\", r); }\n"),
        ["cannot assign twice to immutable variable `r`"]
    );
    assert_eq!(
        errors("fn main() { let x: i32; let c = true; if c { x = 1; } println!(\"{}\", x); }\n"),
        ["used binding `x` is possibly-uninitialized"]
    );
}
