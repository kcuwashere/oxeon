//! Resolving a program on top of the library resolved once
//! (`resolve_on`) gives what resolving them together does (`resolve`):
//! the same names, linked to the same definitions, with the same
//! diagnostics. Definitions are numbered differently, so they're compared
//! by where they are. And checking it with the library's signatures
//! collected once (`check_on`) gives what collecting them together does
//! (`check_with`).

use std::path::Path;

use oxeon_types::prelude::{bevy_prelude, core_prelude};
use oxeon_types::{
    Resolution, check_library, check_on, check_with, resolve, resolve_library, resolve_on,
};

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

/// The library, resolved, checked and with its MIR parts, as the compiler
/// keeps it.
struct Library {
    names: oxeon_types::LibraryResolution,
    checked: oxeon_types::CheckedLibrary,
    parts: oxeon_mir::LibraryParts,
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
    // One library for each place it's put, shared by the programs put
    // there (in this test thread), as the compiler shares it: its bodies,
    // checked for one program, are reused for the next.
    thread_local! {
        static LIBRARIES: std::cell::RefCell<std::collections::HashMap<usize, std::rc::Rc<Library>>> =
            Default::default();
    }
    let shared = LIBRARIES.with(|l| {
        l.borrow_mut()
            .entry(base)
            .or_insert_with(|| {
                let library = resolve_library(&parsed.file.items[at..=at], &text);
                let checked = check_library(&parsed.file.items[at..=at], library.resolution());
                let parts =
                    oxeon_mir::library_parts(&parsed.file.items[at..=at], library.resolution());
                std::rc::Rc::new(Library {
                    names: library,
                    checked,
                    parts,
                })
            })
            .clone()
    });
    let (library, checked, parts) = (&shared.names, &shared.checked, &shared.parts);
    let on_top = resolve_on(library, &parsed.file.items, &text);
    // Checked with the library's signatures and bodies kept, or not.
    let own = Some(program.len() as u32);
    let (with, on) = (
        check_with(&parsed.file, &on_top, own),
        check_on(checked, &parsed.file, &on_top, own),
    );
    let diff = differences(&with, &on);
    assert!(
        diff.is_empty(),
        "checked differently: {:#?}",
        &diff[..diff.len().min(20)]
    );
    // And MIR's context, with the library's parts collected once or not.
    let fresh = oxeon_mir::Context::new(&parsed.file, &on_top, &on);
    let kept = oxeon_mir::Context::with_library(&parsed.file, &on_top, &on, parts);
    assert_eq!(fresh.adts.structs, kept.adts.structs);
    assert_eq!(fresh.adts.enums, kept.adts.enums);
    assert_eq!(fresh.adts.variants, kept.adts.variants);
    assert_eq!(fresh.adts.generics, kept.adts.generics);
    for id in on.closures.keys() {
        assert_eq!(fresh.closure(*id), kept.closure(*id), "closure {id}");
    }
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

/// Where two checks of a file differ.
fn differences(a: &oxeon_types::TypeckResults, b: &oxeon_types::TypeckResults) -> Vec<String> {
    let mut out = Vec::new();
    for (key, v) in &a.expr_types {
        if b.expr_types.get(key) != Some(v) {
            out.push(format!(
                "expr_types: {key:?}: {v:?} vs {:?}",
                b.expr_types.get(key)
            ));
        }
    }
    for key in b.expr_types.keys() {
        if !a.expr_types.contains_key(key) {
            out.push(format!("expr_types: {key:?} only on top"));
        }
    }
    for (key, v) in &a.binding_types {
        if b.binding_types.get(key) != Some(v) {
            out.push(format!(
                "binding_types: {key:?}: {v:?} vs {:?}",
                b.binding_types.get(key)
            ));
        }
    }
    for key in b.binding_types.keys() {
        if !a.binding_types.contains_key(key) {
            out.push(format!("binding_types: {key:?} only on top"));
        }
    }
    // Uses of members, found as bodies are checked: the order the library's
    // functions are checked in may differ, and doesn't matter.
    let sorted = |r: &[oxeon_types::Reference]| {
        let mut v: Vec<_> = r
            .iter()
            .map(|r| (r.span.start, r.span.end, r.def))
            .collect();
        v.sort();
        v
    };
    if sorted(&a.member_refs) != sorted(&b.member_refs) {
        out.push("member_refs differ".to_owned());
    }
    for (key, v) in &a.call_type_args {
        if b.call_type_args.get(key) != Some(v) {
            out.push(format!(
                "call_type_args: {key:?}: {v:?} vs {:?}",
                b.call_type_args.get(key)
            ));
        }
    }
    for key in b.call_type_args.keys() {
        if !a.call_type_args.contains_key(key) {
            out.push(format!("call_type_args: {key:?} only on top"));
        }
    }
    for (key, v) in &a.closures {
        if b.closures.get(key) != Some(v) {
            out.push(format!(
                "closures: {key:?}: {v:?} vs {:?}",
                b.closures.get(key)
            ));
        }
    }
    for key in b.closures.keys() {
        if !a.closures.contains_key(key) {
            out.push(format!("closures: {key:?} only on top"));
        }
    }
    for (key, v) in &a.dyn_coercions {
        if b.dyn_coercions.get(key) != Some(v) {
            out.push(format!(
                "dyn_coercions: {key:?}: {v:?} vs {:?}",
                b.dyn_coercions.get(key)
            ));
        }
    }
    for key in b.dyn_coercions.keys() {
        if !a.dyn_coercions.contains_key(key) {
            out.push(format!("dyn_coercions: {key:?} only on top"));
        }
    }
    for (key, v) in &a.deref_coercions {
        if b.deref_coercions.get(key) != Some(v) {
            out.push(format!(
                "deref_coercions: {key:?}: {v:?} vs {:?}",
                b.deref_coercions.get(key)
            ));
        }
    }
    for key in b.deref_coercions.keys() {
        if !a.deref_coercions.contains_key(key) {
            out.push(format!("deref_coercions: {key:?} only on top"));
        }
    }
    for (key, v) in &a.operator_methods {
        if b.operator_methods.get(key) != Some(v) {
            out.push(format!(
                "operator_methods: {key:?}: {v:?} vs {:?}",
                b.operator_methods.get(key)
            ));
        }
    }
    for key in b.operator_methods.keys() {
        if !a.operator_methods.contains_key(key) {
            out.push(format!("operator_methods: {key:?} only on top"));
        }
    }
    for key in a.clones.symmetric_difference(&b.clones) {
        out.push(format!("clones: {key:?} in one only"));
    }
    for key in a.display_strings.symmetric_difference(&b.display_strings) {
        out.push(format!("display_strings: {key:?} in one only"));
    }
    for (key, v) in &a.builtin_cmps {
        if b.builtin_cmps.get(key) != Some(v) {
            out.push(format!(
                "builtin_cmps: {key:?}: {v:?} vs {:?}",
                b.builtin_cmps.get(key)
            ));
        }
    }
    for key in b.builtin_cmps.keys() {
        if !a.builtin_cmps.contains_key(key) {
            out.push(format!("builtin_cmps: {key:?} only on top"));
        }
    }
    for (key, v) in &a.call_overrides {
        if b.call_overrides.get(key) != Some(v) {
            out.push(format!(
                "call_overrides: {key:?}: {v:?} vs {:?}",
                b.call_overrides.get(key)
            ));
        }
    }
    for key in b.call_overrides.keys() {
        if !a.call_overrides.contains_key(key) {
            out.push(format!("call_overrides: {key:?} only on top"));
        }
    }
    for (key, v) in &a.for_iter_methods {
        if b.for_iter_methods.get(key) != Some(v) {
            out.push(format!(
                "for_iter_methods: {key:?}: {v:?} vs {:?}",
                b.for_iter_methods.get(key)
            ));
        }
    }
    for key in b.for_iter_methods.keys() {
        if !a.for_iter_methods.contains_key(key) {
            out.push(format!("for_iter_methods: {key:?} only on top"));
        }
    }
    for (key, v) in &a.into_calls {
        if b.into_calls.get(key) != Some(v) {
            out.push(format!(
                "into_calls: {key:?}: {v:?} vs {:?}",
                b.into_calls.get(key)
            ));
        }
    }
    for key in b.into_calls.keys() {
        if !a.into_calls.contains_key(key) {
            out.push(format!("into_calls: {key:?} only on top"));
        }
    }
    for (key, v) in &a.generic_into {
        if b.generic_into.get(key) != Some(v) {
            out.push(format!("generic_into: {key:?}"));
        }
    }
    if a.generic_into.len() != b.generic_into.len() {
        out.push("generic_into differ".to_owned());
    }
    for (key, v) in &a.try_conversions {
        if b.try_conversions.get(key) != Some(v) {
            out.push(format!(
                "try_conversions: {key:?}: {v:?} vs {:?}",
                b.try_conversions.get(key)
            ));
        }
    }
    for key in b.try_conversions.keys() {
        if !a.try_conversions.contains_key(key) {
            out.push(format!("try_conversions: {key:?} only on top"));
        }
    }
    for key in a.array_methods.symmetric_difference(&b.array_methods) {
        out.push(format!("array_methods: {key:?} in one only"));
    }
    for key in a.string_derefs.symmetric_difference(&b.string_derefs) {
        out.push(format!("string_derefs: {key:?} in one only"));
    }
    for key in a.fn_pointers.symmetric_difference(&b.fn_pointers) {
        out.push(format!("fn_pointers: {key:?} in one only"));
    }
    for key in a.string_methods.symmetric_difference(&b.string_methods) {
        out.push(format!("string_methods: {key:?} in one only"));
    }
    for (key, v) in &a.slice_coercions {
        if b.slice_coercions.get(key) != Some(v) {
            out.push(format!(
                "slice_coercions: {key:?}: {v:?} vs {:?}",
                b.slice_coercions.get(key)
            ));
        }
    }
    for key in b.slice_coercions.keys() {
        if !a.slice_coercions.contains_key(key) {
            out.push(format!("slice_coercions: {key:?} only on top"));
        }
    }
    for (key, v) in &a.fn_returns {
        if b.fn_returns.get(key) != Some(v) {
            out.push(format!(
                "fn_returns: {key:?}: {v:?} vs {:?}",
                b.fn_returns.get(key)
            ));
        }
    }
    for key in b.fn_returns.keys() {
        if !a.fn_returns.contains_key(key) {
            out.push(format!("fn_returns: {key:?} only on top"));
        }
    }
    if a.assoc_values != b.assoc_values {
        out.push(format!(
            "assoc_values: {} vs {} entries, first differing {:?}",
            a.assoc_values.len(),
            b.assoc_values.len(),
            a.assoc_values
                .iter()
                .zip(&b.assoc_values)
                .find(|(x, y)| x != y)
        ));
    }
    for key in a.copy_params.symmetric_difference(&b.copy_params) {
        out.push(format!("copy_params: {key:?} in one only"));
    }
    for (key, v) in &a.trait_generics {
        if b.trait_generics.get(key) != Some(v) {
            out.push(format!(
                "trait_generics: {key:?}: {v:?} vs {:?}",
                b.trait_generics.get(key)
            ));
        }
    }
    for key in b.trait_generics.keys() {
        if !a.trait_generics.contains_key(key) {
            out.push(format!("trait_generics: {key:?} only on top"));
        }
    }
    if a.trait_impls != b.trait_impls {
        out.push(format!(
            "trait_impls: {} vs {} entries, first differing {:?}",
            a.trait_impls.len(),
            b.trait_impls.len(),
            a.trait_impls
                .iter()
                .zip(&b.trait_impls)
                .find(|(x, y)| x != y)
        ));
    }
    for key in a.checked_fns.symmetric_difference(&b.checked_fns) {
        out.push(format!("checked_fns: {key:?} in one only"));
    }
    if a.diagnostics != b.diagnostics {
        out.push(format!(
            "diagnostics: {} vs {} entries, first differing {:?}",
            a.diagnostics.len(),
            b.diagnostics.len(),
            a.diagnostics
                .iter()
                .zip(&b.diagnostics)
                .find(|(x, y)| x != y)
        ));
    }
    out
}
