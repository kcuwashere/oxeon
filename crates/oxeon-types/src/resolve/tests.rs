use super::*;
use oxeon_syntax::parse;

struct Fixture {
    src: String,
    res: Resolution,
}

fn fixture(src: &str) -> Fixture {
    let parsed = parse(src);
    assert!(
        parsed.diagnostics.is_empty(),
        "parse errors: {:?}",
        parsed.diagnostics
    );
    Fixture {
        src: src.to_owned(),
        res: resolve(&parsed.file, src),
    }
}

impl Fixture {
    /// Byte offset of the `n`th (0-based) occurrence of `needle` as a whole
    /// word: `n` doesn't match inside `fn`.
    fn at(&self, needle: &str, n: usize) -> u32 {
        let is_ident = |c: char| c.is_alphanumeric() || c == '_';
        self.src
            .match_indices(needle)
            .filter(|(i, _)| {
                let before = self.src[..*i].chars().next_back();
                let after = self.src[i + needle.len()..].chars().next();
                !before.is_some_and(is_ident)
                    && !(needle.ends_with(is_ident) && after.is_some_and(is_ident))
            })
            .nth(n)
            .unwrap_or_else(|| panic!("no occurrence {n} of {needle:?}"))
            .0 as u32
    }

    /// The definition the `n`th occurrence of `needle` refers to.
    fn def_of(&self, needle: &str, n: usize) -> Option<&Def> {
        self.res
            .def_at(self.at(needle, n))
            .map(|id| self.res.def(id))
    }

    /// Asserts that occurrence `use_n` of `name` resolves to the definition
    /// whose name is occurrence `def_n`.
    fn assert_links(&self, name: &str, use_n: usize, def_n: usize) {
        let def = self
            .def_of(name, use_n)
            .unwrap_or_else(|| panic!("occurrence {use_n} of {name:?} is unresolved"));
        assert_eq!(
            def.name_span.start,
            self.at(name, def_n),
            "occurrence {use_n} of {name:?} resolved to the wrong definition ({:?})",
            def.kind
        );
    }

    fn unresolved(&self, name: &str, n: usize) {
        let offset = self.at(name, n);
        assert!(
            !self
                .res
                .references
                .iter()
                .any(|r| r.span.start <= offset && offset < r.span.end),
            "occurrence {n} of {name:?} should not resolve"
        );
    }

    fn messages(&self, severity: oxeon_diagnostics::Severity) -> Vec<&str> {
        self.res
            .diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .map(|d| d.message.as_str())
            .collect()
    }

    fn errors(&self) -> Vec<&str> {
        self.messages(oxeon_diagnostics::Severity::Error)
    }

    fn warnings(&self) -> Vec<&str> {
        self.messages(oxeon_diagnostics::Severity::Warning)
    }
}

#[test]
fn items_and_locals() {
    let f = fixture(
        "fn helper(n: i32) -> i32 { n }\n\
         fn main() { let total = helper(1); let total = total + 1; total; }",
    );
    f.assert_links("helper", 1, 0);
    f.assert_links("n", 1, 0);
    // `total + 1` uses the first binding; the last `total` uses the shadowing one.
    f.assert_links("total", 2, 0);
    f.assert_links("total", 3, 1);
    assert!(f.errors().is_empty());
}

#[test]
fn let_binding_is_not_visible_in_its_own_initializer() {
    let f = fixture("fn f(x: i32) { let x = x + 1; x; }");
    f.assert_links("x", 2, 0); // initializer: the parameter
    f.assert_links("x", 3, 1); // afterwards: the new binding
}

#[test]
fn type_and_value_namespaces_are_separate() {
    let f = fixture("struct Thing { a: i32 }\nfn Thing() {}\nfn g(t: Thing) { Thing(); }");
    assert_eq!(f.def_of("Thing", 2).unwrap().kind, DefKind::Struct);
    assert_eq!(f.def_of("Thing", 3).unwrap().kind, DefKind::Function);
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn modules_and_use() {
    let f = fixture(
        "mod combat {\n\
             pub mod damage { pub fn apply() {} }\n\
             pub use damage::apply;\n\
         }\n\
         use combat::damage::{self, apply as hit};\n\
         use crate::combat::*;\n\
         fn f() { hit(); damage::apply(); combat::apply(); apply(); }",
    );
    // `hit()` goes to the function itself, not to the `as` rename.
    f.assert_links("apply", 0, 0);
    assert_eq!(
        f.def_of("hit", 1).unwrap().name_span.start,
        f.at("apply", 0)
    );
    f.assert_links("damage", 3, 0); // `damage::apply()` via `{self}`
    f.assert_links("apply", 3, 0);
    f.assert_links("apply", 4, 0); // re-export through `pub use`
    f.assert_links("apply", 5, 0); // glob import
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn super_and_self_paths() {
    let f = fixture("fn top() {}\nmod m { fn g() { super::top(); self::h(); } fn h() {} }");
    f.assert_links("top", 1, 0);
    f.assert_links("h", 0, 1);
}

#[test]
fn enums_variants_and_patterns() {
    let f = fixture(
        "enum Shape { Circle { radius: f32 }, Empty }\n\
         use Shape::*;\n\
         fn area(s: Shape) -> f32 {\n\
             match s {\n\
                 Shape::Circle { radius } => radius,\n\
                 Empty => 0.0,\n\
             }\n\
         }",
    );
    f.assert_links("Circle", 1, 0);
    // The shorthand `radius` is the new variable (what rename and go to
    // definition should use), and it still links to the field.
    assert_eq!(f.def_of("radius", 1).unwrap().kind, DefKind::Local);
    let shorthand = f.at("radius", 1);
    assert!(
        f.res
            .references
            .iter()
            .any(|r| r.span.start == shorthand && f.res.def(r.def).kind == DefKind::Field)
    );
    f.assert_links("radius", 2, 1); // the use in the arm body
    // `Empty` alone is the unit variant (via the glob), not a new variable.
    f.assert_links("Empty", 1, 0);
}

#[test]
fn match_arms_have_their_own_scope() {
    let f = fixture("fn f(o: Option<i32>) { match o { Some(v) => v, None => 0 }; }");
    f.assert_links("v", 1, 0);
    f.unresolved("Some", 0); // from outside the file
}

#[test]
fn if_let_and_closures() {
    let f = fixture(
        "fn f(o: Option<i32>) {\n\
             if let Some(inner) = o { inner; }\n\
             let add = |a: i32, b| a + b;\n\
         }",
    );
    f.assert_links("inner", 1, 0);
    f.assert_links("a", 1, 0);
}

#[test]
fn impl_items_self_and_struct_fields() {
    let f = fixture(
        "/// A point.\nstruct Vec2 { x: f32, y: f32 }\n\
         impl Vec2 {\n\
             const ZERO: Vec2 = Vec2 { x: 0.0, y: 0.0 };\n\
             fn new(x: f32, y: f32) -> Self { Self { x, y } }\n\
         }\n\
         fn g() { let v = Vec2::new(1.0, 2.0); let z = Vec2::ZERO; }",
    );
    f.assert_links("new", 1, 0);
    f.assert_links("ZERO", 1, 0);
    // Both `Self`s (return type and struct literal) are `Vec2`.
    for n in 0..2 {
        assert_eq!(
            f.def_of("Self", n).unwrap().name_span.start,
            f.at("Vec2", 0)
        );
    }
    // `Self { x, y }`: field names link to the fields, values to the params.
    let shorthand_x = f.at("x, y }", 0);
    let ids: Vec<_> = f
        .res
        .references
        .iter()
        .filter(|r| r.span.start == shorthand_x)
        .map(|r| f.res.def(r.def).kind)
        .collect();
    assert!(
        ids.contains(&DefKind::Field) && ids.contains(&DefKind::Param),
        "{ids:?}"
    );
    assert_eq!(f.def_of("Vec2", 0).unwrap().docs, [" A point."]);
}

#[test]
fn generic_parameters() {
    let f = fixture("fn largest<T: PartialOrd>(values: &[T]) -> T { values[0] }");
    f.assert_links("T", 1, 0);
    f.assert_links("T", 2, 0);
}

#[test]
fn block_items_are_visible_throughout_the_block() {
    let f = fixture("fn f() { early(); fn early() {} }");
    f.assert_links("early", 0, 1);
}

#[test]
fn external_names_are_not_errors() {
    let f = fixture(
        "use bevy::prelude::*;\nfn f(q: Query<&Transform>, t: Res<Time>) { Vec::new(); helper(); }",
    );
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn duplicate_definitions() {
    let f = fixture("struct S;\nfn f() {}\nstruct S;\nfn f() {}\nstruct P { a: i32, a: u8 }");
    assert_eq!(
        f.errors(),
        [
            "the name `S` is defined multiple times",
            "the name `f` is defined multiple times",
            "the field `a` is defined multiple times",
        ]
    );
    let d = &f.res.diagnostics[0];
    assert_eq!(d.labels[0].span.start, f.at("S", 0));
    // rustc's E0428, its label and note.
    assert_eq!(d.code, Some("E0428"));
    assert_eq!(
        d.labels[0].message,
        "previous definition of the type `S` here"
    );
    assert_eq!(
        d.notes,
        ["`S` must be defined only once in the type namespace of this module"]
    );
    assert_eq!(
        f.res.diagnostics[1].labels[0].message,
        "previous definition of the value `f` here"
    );
}

#[test]
fn an_import_beside_an_item_of_its_name_is_e0255() {
    let f = fixture(
        "mod a { pub struct X; pub fn g() {} pub struct T { pub n: u8 } }\n\
         use a::X;\nstruct X;\n\
         use a::g;\nfn g() {}\n\
         mod m { use self::Y; pub struct Y; }\n\
         use a::T;\nfn T() {}\n\
         use a::g as _;\nfn _x() {}",
    );
    assert_eq!(
        f.errors(),
        [
            "the name `X` is defined multiple times",
            "the name `g` is defined multiple times",
            "the name `Y` is defined multiple times",
        ]
    );
    let d = &f.res.diagnostics[0];
    assert_eq!(d.code, Some("E0255"));
    assert_eq!(d.span.start, f.at("X", 2));
    assert_eq!(d.labels[0].message, "previous import of the type `X` here");
    assert_eq!(
        f.res.diagnostics[1].labels[0].message,
        "previous import of the value `g` here"
    );
}

#[test]
fn a_macro_rules_beside_an_import_of_its_name_is_textual() {
    // rustc: `use std::vec; macro_rules! vec {..}` builds (the macro is in
    // textual scope); with `#[macro_export]` it's in the root: E0255.
    let f = fixture(
        "mod a { macro_rules! m { () => {} } pub(crate) use m; \
         macro_rules! n { () => {} } pub(crate) use n; }\n\
         use a::m;\nmacro_rules! m { () => {} }\n\
         use a::n;\n#[macro_export]\nmacro_rules! n { () => {} }",
    );
    assert_eq!(f.errors(), ["the name `n` is defined multiple times"]);
}

#[test]
fn a_local_item_shadows_a_glob_import() {
    let f =
        fixture("mod a { pub struct X(pub u8); }\nuse a::*;\nstruct X(u32);\nfn f() -> X { X(1) }");
    assert!(f.errors().is_empty(), "{:?}", f.errors());
    f.assert_links("X", 2, 1);
    f.assert_links("X", 3, 1);
}

#[test]
fn wrong_variants_and_local_paths_are_errors() {
    let f = fixture(
        "enum Shape { Circle }\nmod m { pub fn g() {} }\n\
         use crate::m::nope;\n\
         fn f() { Shape::Circel; m::gg(); crate::missing(); }",
    );
    assert_eq!(
        f.errors(),
        [
            "unresolved import `crate::m::nope`",
            "no variant or associated item named `Circel` found for enum `Shape`",
            "cannot find `gg` in module `m`",
            "cannot find `missing` in the crate root",
        ]
    );
}

#[test]
fn self_outside_impls_is_an_error() {
    let f = fixture("fn f() -> Self { todo!() }");
    assert_eq!(
        f.errors(),
        ["`Self` is only available in impls, traits, and type definitions"]
    );
}

#[test]
fn declarations_for_hover() {
    let f = fixture(
        "/// Docs.\n#[derive(Debug)]\npub struct Health(pub f32);\n\
         const MAX: u32 = 10;\n\
         fn f(rate: f32) { let total: f32 = rate; }",
    );
    let decl = |name: &str| {
        let d = f.def_of(name, 0).unwrap();
        &f.src[d.decl.range()]
    };
    assert_eq!(decl("Health"), "pub struct Health(pub f32)");
    assert_eq!(decl("MAX"), "const MAX: u32");
    assert_eq!(decl("rate"), "rate: f32");
    assert_eq!(decl("total"), "let total: f32");
    assert_eq!(decl("f("), "fn f(rate: f32)");
}

#[test]
fn every_example_resolves_without_errors() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut files = Vec::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            // The reference programs use the standard library, which this
            // check leaves out: without its prelude, `Some(x) | None` binds
            // a variable named `None` in one alternative only (E0408), as it
            // would in Rust. `oxeon-cli`'s `tests/programs.rs` compiles them
            // with it.
            if path.ends_with("examples/programs") {
                continue;
            }
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "ox") {
                files.push(path);
            }
        }
    }
    assert!(files.len() >= 15);
    for file in files {
        let src = std::fs::read_to_string(&file).unwrap();
        let parsed = parse(&src);
        let res = resolve(&parsed.file, &src);
        // The examples demonstrate syntax, so unused-variable warnings are
        // expected; errors are not.
        let errors: Vec<_> = res
            .diagnostics
            .iter()
            .filter(|d| d.severity == oxeon_diagnostics::Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{}: {errors:?}", file.display());
        assert!(
            !res.references.is_empty(),
            "{} resolved nothing",
            file.display()
        );
    }
}

#[test]
fn suggestions_for_likely_typos() {
    let f = fixture(
        "enum Shape { Circle, Square }\nmod util { pub fn clamp01() {} }\nfn f() { Shape::Sqare; util::clmap01(); Shape::Triangle; }",
    );
    let notes: Vec<Vec<&str>> = f
        .res
        .diagnostics
        .iter()
        .map(|d| d.help.iter().map(String::as_str).collect())
        .collect();
    assert_eq!(
        notes,
        [
            vec!["a similar name exists: `Square`"],
            vec!["a similar name exists: `clamp01`"],
            vec![], // nothing close to `Triangle`
        ]
    );
}

#[test]
fn edit_distances() {
    assert_eq!(edit_distance("kitten", "sitting", 9), Some(3));
    assert_eq!(edit_distance("kitten", "sitting", 2), None);
    assert_eq!(edit_distance("", "abc", 9), Some(3));
    assert_eq!(edit_distance("same", "same", 0), Some(0));
    // A swap of two letters is one edit, as in rustc's.
    assert_eq!(edit_distance("cuont", "count", 1), Some(1));
    // Methods: a name the typo contains scores better than one a letter or
    // two away (`len` for `lenght`, as rustc suggests).
    assert_eq!(
        best_match("lenght", ["len_at", "len", "length2"], true),
        Some("len")
    );
    // Case first, then the same words in another order.
    assert_eq!(
        best_match("Count", ["counter", "count"], false),
        Some("count")
    );
    assert_eq!(
        best_match("len_max", ["max_len", "other"], false),
        Some("max_len")
    );
    // The library's own (`__`) are never suggested.
    assert_eq!(best_match("__x", ["__y"], false), None);
    assert_eq!(
        similar_name("Sqare", &["Square".into(), "Circle".into()]),
        Some("Square")
    );
    assert_eq!(similar_name("ab", &["xy".into()]), None);
}

#[test]
fn unused_variables() {
    let f = fixture(
        "fn f(used: i32, unused_param: i32, _ignored: i32) {\n\
             let unused = used;\n\
             let shown = 1;\n\
             println!(\"{shown}\");\n\
             let Point { x, y: _ } = p;\n\
         }\n\
         trait T { fn decl(&self, arg: i32); }",
    );
    assert_eq!(
        f.warnings(),
        [
            "unused variable: `unused_param`",
            "unused variable: `unused`",
            "unused variable: `x`"
        ]
    );
    let fixes: Vec<_> = f
        .res
        .diagnostics
        .iter()
        .map(|d| d.fixes[0].edits[0].text.as_str())
        .collect();
    // The shorthand pattern keeps the field name.
    assert_eq!(fixes, ["_unused_param", "_unused", "x: _x"]);
}

#[test]
fn params_mutability_and_impls() {
    let f = fixture(
        "struct Pair(i32, u8);\n\
         trait Describe { fn describe(&self) -> u8; }\n\
         struct Lamp;\n\
         impl Lamp { fn on(&mut self, mut level: u8, (a, b): (u8, u8)) {} }\n\
         impl Describe for Lamp { fn describe(&self) -> u8 { 0 } }\n\
         fn g(mut counter: u8) { counter += 1; }",
    );
    let on = f.def_of("on", 0).unwrap();
    let names: Vec<_> = on.params.iter().map(|p| p.name.as_deref()).collect();
    assert_eq!(names, [Some("self"), Some("level"), None]);
    assert_eq!(f.def_of("Pair", 0).unwrap().params.len(), 2);

    assert!(f.def_of("counter", 0).unwrap().mutable);
    assert_eq!(f.def_of("counter", 0).unwrap().kind, DefKind::Param);
    assert!(!f.def_of("a", 0).unwrap().mutable);

    let lamp = f.res.def_at(f.at("Lamp", 0)).unwrap();
    let impls: Vec<_> = f
        .res
        .implementations(lamp)
        .iter()
        .map(|s| &f.src[s.range()])
        .collect();
    assert_eq!(impls, ["impl Lamp", "impl Describe for Lamp"]);
    let describe = f.res.def_at(f.at("Describe", 0)).unwrap();
    let impls: Vec<_> = f
        .res
        .implementations(describe)
        .iter()
        .map(|s| &f.src[s.range()])
        .collect();
    assert_eq!(impls, ["impl Describe for Lamp"]);
}

fn complete(src_with_cursor: &str) -> Completion {
    let offset = src_with_cursor.find('$').expect("cursor") as u32;
    let src = src_with_cursor.replace('$', "zz");
    let parsed = parse(&src);
    complete_at(&parsed.file, &src, offset)
        .1
        .expect("a completion context")
}

fn names(c: &Completion) -> Vec<&str> {
    c.candidates.iter().map(|(n, _)| n.as_str()).collect()
}

#[test]
fn completion_lists_visible_names() {
    let c = complete(
        "use crate::util::*;\n\
         mod util { pub fn clamp01() {} }\n\
         fn helper() {}\n\
         fn f<T>(param: i32) { let local = 1; $ }",
    );
    assert!(!c.qualified);
    let n = names(&c);
    for expected in ["T", "clamp01", "f", "helper", "local", "param", "util"] {
        assert!(n.contains(&expected), "{expected} missing from {n:?}");
    }
}

#[test]
fn completion_after_path() {
    let c = complete(
        "enum Shape { Circle, Square }\nimpl Shape { fn area(&self) {} }\nfn f() { Shape::$ }",
    );
    assert!(c.qualified);
    assert_eq!(names(&c), ["Circle", "Square", "area"]);

    let c = complete("mod util { pub fn clamp01() {} pub struct Cfg; }\nfn f() { util::$ }");
    assert_eq!(names(&c), ["Cfg", "clamp01"]);

    let c = complete("struct Health;\nfn f(h: $) {}");
    assert!(c.in_type_position);
}

/// `#[lang = ".."]` marks the items the compiler relies on; the library's
/// (after the program) is the one kept.
#[test]
fn lang_items() {
    let f = fixture(
        "#[lang = \"option\"] struct Mine;\n\
         #[lang = \"nothing\"] struct Other;\n\
         #[lang = \"option\"] enum Option<T> { #[lang = \"none\"] None, #[lang = \"some\"] Some(T) }",
    );
    assert_eq!(
        f.errors(),
        [
            "the lang item `option` is defined more than once",
            "`nothing` isn't a lang item",
        ]
    );
    let option = f.res.lang(LangItem::Option).unwrap();
    assert_eq!(f.res.def(option).name, "Option");
    let some = f.res.lang(LangItem::Some).unwrap();
    assert_eq!(f.res.def(some).name, "Some");
}

/// `#[intrinsic]` declares a function code generation emits; it has no
/// body, and a free function without a body must be one.
#[test]
fn intrinsics() {
    let f = fixture(
        "fn missing() -> u8;\n\
         #[intrinsic] fn __nothing();\n\
         #[intrinsic] fn __random() -> u64 { 4 }\n\
         #[intrinsic] fn __alloc(size: usize, align: usize) -> usize;\n\
         #[intrinsic] fn __size_of<T>() -> usize;",
    );
    assert_eq!(
        f.errors(),
        [
            "`missing` has no body",
            "`__nothing` isn't an intrinsic",
            "the intrinsic `__random` can't have a body",
        ]
    );
    let alloc = f.res.def_at(f.at("__alloc", 0)).unwrap();
    assert_eq!(f.res.intrinsic(alloc), Some(IntrinsicFn::Alloc));
    assert_eq!(f.res.intrinsics.len(), 2);
}

/// Every alternative of a `|` pattern binds the same variables (E0408);
/// constants and unit variants aren't variables.
#[test]
fn or_patterns_bind_the_same_names() {
    let f = fixture(
        "enum E { A(u8), B(u8, u8), C }\n\
         const K: u8 = 3;\n\
         fn f(e: E) -> u8 {\n\
             match e {\n\
                 E::A(n) | E::C => n,\n\
                 E::B(x, K) | E::B(K, x) => x,\n\
                 E::B(a, b) | E::B(b, c) => a,\n\
                 _ => 0,\n\
             }\n\
         }",
    );
    assert_eq!(
        f.errors(),
        [
            "variable `n` is not bound in all patterns",
            "variable `a` is not bound in all patterns",
            "variable `c` is not bound in all patterns",
        ]
    );
}
