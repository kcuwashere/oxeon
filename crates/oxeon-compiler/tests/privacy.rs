//! Field privacy, as in Rust: outside the module that declares a struct
//! (and its children), a private field can't be named in a struct literal
//! (E0451), read or written (E0616), or matched in a struct pattern
//! (E0451). The library's types and the game's (Bevy's `Commands`) count
//! as another crate's. Messages and places are rustc's.

fn errors_with(src: &str, prelude: Option<&str>) -> Vec<String> {
    let result = match prelude {
        Some(p) => oxeon_compiler::compile_with_prelude(src, p),
        None => oxeon_compiler::compile(src),
    };
    match result {
        Ok(_) => Vec::new(),
        Err(e) => e
            .into_iter()
            .map(|d| {
                let at = src
                    .get(d.span.start as usize..d.span.end as usize)
                    .unwrap_or("?");
                format!("{}: {} [{at}]", d.code.unwrap_or("-"), d.message)
            })
            .collect(),
    }
}

fn errors(src: &str) -> Vec<String> {
    errors_with(src, None)
}

const SHAPES: &str = "mod shapes {
    pub struct Point { pub x: i32, y: i32 }
    pub struct Wrap(pub i32, i32);
    impl Point {
        pub fn new(x: i32, y: i32) -> Point { Point { x, y } }
        pub fn y(&self) -> i32 { self.y }
    }
    pub fn wrap() -> Wrap { Wrap(1, 2) }
    pub mod inner {
        pub fn peek(p: &super::Point) -> i32 { p.y }
        pub fn make() -> super::Point { super::Point { x: 0, y: 1 } }
    }
}
";

#[test]
fn a_literal_naming_a_private_field_is_refused() {
    let src = format!(
        "{SHAPES}fn main() {{ let p = shapes::Point {{ x: 1, y: 2 }}; println!(\"{{}}\", p.x); }}\n"
    );
    assert_eq!(
        errors(&src),
        ["E0451: field `y` of struct `Point` is private [y]"]
    );
}

#[test]
fn a_literal_filling_a_private_field_from_a_base_is_refused() {
    let src = format!(
        "{SHAPES}fn main() {{ let s = shapes::Point::new(1, 2); let t = shapes::Point {{ x: 5, ..s }}; println!(\"{{}}\", t.x); }}\n"
    );
    assert_eq!(
        errors(&src),
        ["E0451: field `y` of struct `Point` is private [s]"]
    );
}

#[test]
fn reading_a_private_field_is_refused() {
    let src = format!(
        "{SHAPES}fn main() {{ let q = shapes::Point::new(1, 2); println!(\"{{}}\", q.y); let w = shapes::wrap(); println!(\"{{}}\", w.1); }}\n"
    );
    assert_eq!(
        errors(&src),
        [
            "E0616: field `y` of struct `Point` is private [y]",
            "E0616: field `1` of struct `Wrap` is private [1]",
        ]
    );
}

#[test]
fn a_pattern_naming_a_private_field_is_refused() {
    let src = format!(
        "{SHAPES}fn main() {{ let shapes::Point {{ x, y }} = shapes::Point::new(1, 2); println!(\"{{x}} {{y}}\"); }}\n"
    );
    assert_eq!(
        errors(&src),
        ["E0451: field `y` of struct `Point` is private [y]"]
    );
}

/// The declaring module and its children see private fields; public
/// fields and `..` patterns are fine anywhere; a struct declared in a
/// function is its module's.
#[test]
fn private_fields_are_visible_where_rust_allows() {
    let src = format!(
        "{SHAPES}mod other {{
    pub(crate) struct Inner {{ pub(crate) a: i32, pub(super) b: i32 }}
}}
fn main() {{
    struct Local {{ v: i32 }}
    let l = Local {{ v: 3 }};
    let p = shapes::Point::new(1, 2);
    let shapes::Point {{ x, .. }} = shapes::Point::new(3, 4);
    let i = other::Inner {{ a: 1, b: 2 }};
    let w = shapes::wrap();
    println!(\"{{}} {{}} {{}} {{}} {{}} {{}} {{}} {{}}\", l.v, p.x, p.y(), x, shapes::inner::peek(&p), shapes::inner::make().x, i.a + i.b, w.0);
}}\n"
    );
    assert_eq!(errors(&src), Vec::<String>::new());
}

/// A tuple struct with a private field has a private constructor
/// (E0603): calling it or matching it outside the field's module is
/// refused; inside, and through a function of that module, it isn't.
#[test]
fn a_tuple_structs_private_constructor_is_refused() {
    let call =
        format!("{SHAPES}fn main() {{ let w = shapes::Wrap(1, 2); println!(\"{{}}\", w.0); }}\n");
    assert_eq!(
        errors(&call),
        ["E0603: tuple struct constructor `Wrap` is private [Wrap]"]
    );
    let pat = format!(
        "{SHAPES}fn main() {{ let shapes::Wrap(a, _) = shapes::wrap(); println!(\"{{a}}\"); }}\n"
    );
    assert_eq!(
        errors(&pat),
        ["E0603: tuple struct constructor `Wrap` is private [Wrap]"]
    );
    let used = format!(
        "{SHAPES}use shapes::Wrap;\nfn main() {{ let Wrap(a, _) = Wrap(1, 2); println!(\"{{a}}\"); }}\n"
    );
    let mut used = errors(&used);
    used.sort();
    assert_eq!(
        used,
        [
            "E0423: cannot initialize a tuple struct which contains private fields [Wrap]",
            "E0532: cannot match against a tuple struct which contains private fields [Wrap]",
        ]
    );
    let inside = "mod shapes {
    pub struct Wrap(pub i32, i32);
    pub fn swap(w: Wrap) -> Wrap { let Wrap(a, b) = w; Wrap(b, a) }
    pub mod inner { pub fn make() -> super::Wrap { super::Wrap(3, 4) } }
}
pub struct Open(pub i32);
fn main() { let w = shapes::swap(shapes::inner::make()); let o = Open(w.0); let Open(v) = o; println!(\"{v}\"); }\n";
    assert_eq!(errors(inside), Vec::<String>::new());
}

#[test]
fn the_librarys_private_fields_are_refused() {
    let src = "fn main() { let v: Vec<i32> = Vec::new(); println!(\"{}\", v.len); }\n";
    assert_eq!(
        errors(src),
        ["E0616: field `len` of struct `Vec` is private [len]"]
    );
}

/// Found on PR #448: a mod built Bevy's `Commands` with a literal.
#[test]
fn a_mod_cant_build_commands() {
    let src = "use bevy::prelude::*;\n\
               fn make() -> Commands { Commands { unused: 0 } }\n\
               pub fn plugin(app: &mut App) { let _ = make; }\n";
    assert_eq!(
        errors_with(src, Some(oxeon_types::prelude::bevy_prelude())),
        ["E0451: field `unused` of struct `Commands` is private [unused]"]
    );
}

/// A type alias names the struct it aliases: its private fields stay
/// private in literals, bases and patterns; `Self` in a mod's impl too.
#[test]
fn aliases_and_self_dont_reach_private_fields() {
    let prelude = Some(oxeon_types::prelude::bevy_prelude());
    for (src, at) in [
        (
            "type C = Commands;\nfn make() -> C { C { unused: 0 } }\n",
            "unused",
        ),
        (
            "type C = Commands;\ntype D = C;\nfn make() -> D { D { unused: 0 } }\n",
            "unused",
        ),
        (
            "type C = Commands;\nfn take(c: C) -> u8 { let C { unused } = c; unused }\n",
            "unused",
        ),
        (
            "trait Make { fn make() -> Self; }\nimpl Make for Commands { fn make() -> Self { Self { unused: 0 } } }\n",
            "unused",
        ),
    ] {
        let src = format!("use bevy::prelude::*;\n{src}pub fn plugin(app: &mut App) {{}}\n");
        assert_eq!(
            errors_with(&src, prelude),
            [format!(
                "E0451: field `unused` of struct `Commands` is private [{at}]"
            )],
            "{src}"
        );
    }
    let src = "mod shapes { pub struct Point { pub x: i32, y: i32 } pub fn origin() -> Point { Point { x: 0, y: 0 } } }\n\
               type P = shapes::Point;\n\
               fn main() { let p = P { x: 1, ..shapes::origin() }; println!(\"{}\", p.x); }\n";
    assert_eq!(
        errors(src),
        ["E0451: field `y` of struct `Point` is private [shapes::origin()]"]
    );
}
