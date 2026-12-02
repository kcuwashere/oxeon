//! Traits in bounds: supertraits, bounds on associated types (in `where`
//! clauses and in the trait), and `<T as Trait>::Item`.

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

/// A supertrait's methods are there through a bound on the subtrait, in
/// the subtrait's default methods, and where the supertrait is required.
#[test]
fn supertraits() {
    let src = "trait Named { fn name(&self) -> String; }\n\
               trait Greeter: Named { fn greet(&self) -> String { format!(\"hi {}\", self.name()) } }\n\
               trait Loud: Greeter { fn shout(&self) -> String { self.greet().to_uppercase() } }\n\
               struct P;\n\
               impl Named for P { fn name(&self) -> String { \"p\".to_string() } }\n\
               impl Greeter for P {}\n\
               impl Loud for P {}\n\
               fn only_named<N: Named>(n: &N) -> String { n.name() }\n\
               fn hello<L: Loud>(l: &L) -> String { format!(\"{} {} {}\", l.shout(), l.greet(), only_named(l)) }\n\
               fn main() { println!(\"{}\", hello(&P)); }\n";
    assert_eq!(run(src), "HI P hi p p\n");
}

#[test]
fn an_impl_needs_its_supertraits() {
    assert_eq!(
        errors(
            "trait Named { fn name(&self) -> String; }\n\
             trait Greeter: Named {}\n\
             struct P;\n\
             impl Greeter for P {}\n\
             fn main() {}\n"
        ),
        ["the trait `Named` isn't implemented for `P`"]
    );
}

/// `<I as Iterator>::Item`, as a return type.
#[test]
fn qualified_associated_types() {
    let src = "fn first<I: Iterator>(mut it: I) -> Option<<I as Iterator>::Item> { it.next() }\n\
               fn main() { let v = vec![4, 5]; println!(\"{:?}\", first(v.iter())); }\n";
    assert_eq!(run(src), "Some(4)\n");
}

/// Bounds on associated types: in a `where` clause, with the trait named
/// or not, and in the trait itself.
#[test]
fn bounds_on_associated_types() {
    let src = "trait Named { fn name(&self) -> String; }\n\
               impl Named for i32 { fn name(&self) -> String { format!(\"#{}\", self) } }\n\
               fn names<I: Iterator>(it: I) -> String where I::Item: Named {\n\
                   let mut s = String::new(); for x in it { s.push_str(&x.name()); } s }\n\
               fn shown<I: Iterator>(mut it: I) -> String where <I as Iterator>::Item: std::fmt::Display {\n\
                   match it.next() { Some(x) => format!(\"[{}]\", x), None => String::new() } }\n\
               trait Shape { type Unit: Copy + std::fmt::Display; fn area(&self) -> Self::Unit; }\n\
               struct Sq(i32);\n\
               impl Shape for Sq { type Unit = i32; fn area(&self) -> i32 { self.0 * self.0 } }\n\
               fn show<S: Shape>(s: &S) -> String { format!(\"{}\", s.area()) }\n\
               fn main() { println!(\"{} {} {}\", names(vec![1, 2].into_iter()), shown(vec![7].into_iter()), show(&Sq(3))); }\n";
    assert_eq!(run(src), "#1#2 [7] 9\n");
}
