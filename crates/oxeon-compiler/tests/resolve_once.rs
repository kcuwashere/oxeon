//! Resolving a program on top of the library resolved once
//! (`resolve_on`) gives what resolving them together does (`resolve`):
//! the same names, linked to the same definitions, with the same
//! diagnostics. Definitions are numbered differently, so they're compared
//! by where they are.

use std::path::Path;

use oxeon_types::prelude::{bevy_prelude, core_prelude};
use oxeon_types::{Resolution, resolve, resolve_library, resolve_on};

/// A definition by what it is and where: (name, kind, name's place).
fn key(res: &Resolution, def: oxeon_types::DefId) -> String {
    let d = res.def(def);
    format!("{}:{:?}@{}", d.name, d.kind, d.name_span.start)
}

fn summary(res: &Resolution) -> Vec<String> {
    let mut out = Vec::new();
    for (i, d) in res.defs.iter().enumerate() {
        let parent = d.parent.map(|p| key(res, p)).unwrap_or_default();
        out.push(format!(
            "def {} in {parent} decl {:?}",
            key(res, oxeon_types::DefId(i as u32)),
            d.decl
        ));
    }
    for r in &res.references {
        out.push(format!("ref {:?} -> {}", r.span, key(res, r.def)));
    }
    for d in &res.diagnostics {
        out.push(format!("diag {:?} {:?} {}", d.severity, d.span, d.message));
    }
    for i in &res.impls {
        out.push(format!(
            "impl {:?} {:?} {:?}",
            i.self_ty.map(|d| key(res, d)),
            i.trait_.map(|d| key(res, d)),
            i.span
        ));
    }
    for (item, def) in &res.lang_items {
        out.push(format!("lang {item:?} {}", key(res, *def)));
    }
    for (def, i) in &res.intrinsics {
        out.push(format!("intrinsic {i:?} {}", key(res, *def)));
    }
    for (what, set) in [
        ("copy", &res.copy_types),
        ("debug", &res.debug_types),
        ("default", &res.default_types),
        ("eq", &res.eq_types),
        ("hash", &res.hash_types),
        ("ord", &res.ord_types),
        ("clone", &res.clone_types),
        ("resource", &res.resource_types),
    ] {
        for def in set {
            out.push(format!("{what} {}", key(res, *def)));
        }
    }
    out.sort();
    out
}

/// Resolves `program` with `host` after the library both ways, and compares.
fn same_both_ways(program: &str, host: &str) {
    let base = (program.len() + 1).next_power_of_two().max(4096);
    let text = format!(
        "{program}\n{}{}{host}",
        " ".repeat(base - program.len() - 1),
        core_prelude()
    );
    let parsed = oxeon_syntax::parse(&text);
    let together = resolve(&parsed.file, &text);
    let at = parsed
        .file
        .items
        .iter()
        .position(|i| {
            i.attrs.iter().any(|a| {
                a.path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident.name == "oxeon_library")
            })
        })
        .expect("the library's module");
    let library = resolve_library(&parsed.file.items[at..=at], &text);
    let on_top = resolve_on(&library, &parsed.file.items, &text);
    let (a, b) = (summary(&together), summary(&on_top));
    if a != b {
        let only_a: Vec<_> = a.iter().filter(|x| !b.contains(x)).take(10).collect();
        let only_b: Vec<_> = b.iter().filter(|x| !a.contains(x)).take(10).collect();
        panic!("resolved together only: {only_a:#?}\non top only: {only_b:#?}");
    }
}

#[test]
fn programs_resolve_the_same_on_the_library() {
    same_both_ways("fn main() {}", "");
    same_both_ways(
        "use std::collections::HashMap;\nuse std::mem::swap;\nstruct String { n: i32 }\n\
         fn drop(n: i32) -> i32 { n }\n\
         #[derive(Clone, Copy, PartialEq, Debug)] struct P { x: i32 }\n\
         struct Counter { n: i32 }\n\
         impl Iterator for Counter { type Item = i32; fn next(&mut self) -> Option<i32> { None } }\n\
         fn main() { let mut m: HashMap<i32, P> = HashMap::new(); m.insert(1, P { x: 2 });\n\
         let v: Vec<i32> = Counter { n: 0 }.map(|x| x + 1).collect(); let unused = 3;\n\
         println!(\"{} {}\", v.len(), rand::random::<u8>()); }\n",
        "",
    );
}

#[test]
fn the_example_mods_resolve_the_same_on_the_library() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxeon/examples/assets");
    let bindings = std::fs::read_to_string(assets.join("oxeon-bindings.ox")).unwrap();
    let host = format!("{}{bindings}", bevy_prelude());
    let mut n = 0;
    for entry in std::fs::read_dir(assets.join("mods")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "ox") {
            same_both_ways(&std::fs::read_to_string(&path).unwrap(), &host);
            n += 1;
        }
    }
    assert!(n >= 5);
}
