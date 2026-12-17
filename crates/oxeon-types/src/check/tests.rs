use super::*;
use oxeon_syntax::parse;

struct Fixture {
    res: Resolution,
    tc: TypeckResults,
}

fn fixture(src: &str) -> Fixture {
    let parsed = parse(src);
    assert!(
        parsed.diagnostics.is_empty(),
        "parse errors: {:?}",
        parsed.diagnostics
    );
    let res = crate::resolve(&parsed.file, src);
    let tc = check(&parsed.file, &res);
    Fixture { res, tc }
}

impl Fixture {
    /// The inferred type of the variable whose `n`th declaration is `name`.
    fn ty(&self, name: &str) -> String {
        let def = self
            .res
            .defs
            .iter()
            .position(|d| d.name == name && matches!(d.kind, DefKind::Local | DefKind::Param))
            .unwrap_or_else(|| panic!("no variable {name}"));
        let ty = self
            .tc
            .binding_types
            .get(&DefId(def as u32))
            .unwrap_or_else(|| panic!("{name} has no type"));
        ty.display(&self.res)
    }

    fn errors(&self) -> Vec<&str> {
        self.tc
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect()
    }
}

#[test]
fn literals_and_inference() {
    let f = fixture(
        "fn f() {\n\
             let a = 1;\n\
             let b = 2.5;\n\
             let c: u64 = 3;\n\
             let d = c + 1;\n\
             let e = 1.0f32 * 2.0;\n\
             let s = \"hi\";\n\
             let t = (true, 'x');\n\
             let arr = [1u8; 4];\n\
             let first = arr[0];\n\
         }",
    );
    assert_eq!(f.ty("a"), "i32");
    assert_eq!(f.ty("b"), "f64");
    assert_eq!(f.ty("d"), "u64");
    assert_eq!(f.ty("e"), "f32");
    assert_eq!(f.ty("s"), "&str");
    assert_eq!(f.ty("t"), "(bool, char)");
    assert_eq!(f.ty("arr"), "[u8; 4]");
    assert_eq!(f.ty("first"), "u8");
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn structs_methods_and_fields() {
    let f = fixture(
        "struct Vec2 { x: f32, y: f32 }\n\
         impl Vec2 {\n\
             fn new(x: f32, y: f32) -> Self { Self { x, y } }\n\
             fn length(&self) -> f32 { self.x * self.x + self.y * self.y }\n\
             fn scale(&mut self, k: f32) { self.x *= k; }\n\
         }\n\
         fn g() {\n\
             let mut v = Vec2::new(1.0, 2.0);\n\
             let len = v.length();\n\
             let x = v.x;\n\
             v.scale(2.0);\n\
             let r = &v;\n\
             let ry = r.y;\n\
         }",
    );
    assert_eq!(f.ty("v"), "Vec2");
    assert_eq!(f.ty("len"), "f32");
    assert_eq!(f.ty("x"), "f32");
    assert_eq!(f.ty("r"), "&Vec2");
    assert_eq!(f.ty("ry"), "f32", "auto-deref through the reference");
    assert!(f.errors().is_empty(), "{:?}", f.errors());
    // `.length()` and `.x` are linked to their definitions.
    let linked: Vec<&str> =
        f.tc.member_refs
            .iter()
            .map(|r| f.res.def(r.def).name.as_str())
            .collect();
    for name in ["length", "x", "scale", "y"] {
        assert!(linked.contains(&name), "{name} not linked: {linked:?}");
    }
}

#[test]
fn enums_match_and_binding_modes() {
    let f = fixture(
        "enum Shape { Circle { radius: f32 }, Square(f32), Empty }\n\
         fn area(s: &Shape) -> f32 {\n\
             match s {\n\
                 Shape::Circle { radius } => 3.14 * radius * radius,\n\
                 Shape::Square(side) => side * side,\n\
                 Shape::Empty => 0.0,\n\
             }\n\
         }\n\
         fn make() -> Shape { Shape::Square(2.0) }",
    );
    // Matching through `&Shape` binds by reference.
    assert_eq!(f.ty("radius"), "&f32");
    assert_eq!(f.ty("side"), "&f32");
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn loops_and_control_flow() {
    let f = fixture(
        "fn f(n: u32) -> u64 {\n\
             let mut total = 0;\n\
             for i in 0..n { total += 1; }\n\
             let found = loop { break 5u8; };\n\
             let mut a = 0;\n\
             while a < 10 { a += 1; }\n\
             let pick = if n > 1 { 1.5 } else { 2.5f32 };\n\
             total\n\
         }",
    );
    assert_eq!(f.ty("i"), "u32");
    assert_eq!(f.ty("total"), "u64", "inferred from the return type");
    assert_eq!(f.ty("found"), "u8");
    assert_eq!(f.ty("pick"), "f32");
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn generic_bodies() {
    let f = fixture(
        "fn largest<T: PartialOrd>(values: &[T]) -> T {\n\
             let mut best = values[0];\n\
             for &v in values { if v > best { best = v; } }\n\
             best\n\
         }",
    );
    assert_eq!(f.ty("best"), "T");
    assert_eq!(f.ty("v"), "T");
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn external_types_never_cause_errors() {
    let f = fixture(
        "struct Regen { per_sec: f32 }\n\
         fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {\n\
             for (mut hp, regen) in &mut q {\n\
                 hp.0 += regen.per_sec * time.delta_secs();\n\
                 let v: Vec<u8> = Vec::new();\n\
                 let s = format!(\"{}\", 1);\n\
             }\n\
         }",
    );
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn mismatches_and_arity() {
    let f = fixture(
        "struct P { x: f32 }\n\
         fn takes(a: u8, b: bool) {}\n\
         fn f() -> bool {\n\
             let a: f32 = 1;\n\
             let b: u8 = true;\n\
             takes(1);\n\
             takes(1, 2);\n\
             let p = P { x: 1 };\n\
             if true { 1 }\n\
             3\n\
         }",
    );
    assert_eq!(
        f.errors(),
        [
            "mismatched types: expected `f32`, found `{integer}`",
            "mismatched types: expected `u8`, found `bool`",
            "this function takes 2 arguments but 1 was supplied",
            "mismatched types: expected `bool`, found `{integer}`",
            "mismatched types: expected `f32`, found `{integer}`",
            "mismatched types: expected `()`, found `{integer}`",
            "mismatched types: expected `bool`, found `{integer}`",
        ]
    );
}

#[test]
fn field_errors_with_suggestions() {
    let f = fixture(
        "struct Vec2 { x: f32, y: f32 }\n\
         fn f(v: Vec2) {\n\
             let a = v.z;\n\
             let b = v.xx;\n\
             let c = Vec2 { x: 1.0 };\n\
             let d = Vec2 { x: 1.0, y: 2.0, w: 3.0 };\n\
             let e = Vec2 { x: 1.0, ..v };\n\
         }",
    );
    assert_eq!(
        f.errors(),
        [
            "no field `z` on type `Vec2`",
            "no field `xx` on type `Vec2`",
            "missing field `y` in initializer of `Vec2`",
            "`Vec2` has no field named `w`",
        ]
    );
    let help: Vec<&str> = f.tc.diagnostics[1]
        .help
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(help, ["a field with a similar name exists: `x`"]);
    assert_eq!(f.tc.diagnostics[1].fixes[0].edits[0].text, "x");
}

#[test]
fn trait_default_methods_and_self() {
    let f = fixture(
        "trait Damageable {\n\
             fn health(&self) -> f32;\n\
             fn is_dead(&self) -> bool { self.health() <= 0.0 }\n\
         }\n\
         struct Ork { hp: f32 }\n\
         impl Damageable for Ork { fn health(&self) -> f32 { self.hp } }\n\
         fn check(o: Ork) { let dead = o.is_dead(); }",
    );
    assert_eq!(
        f.ty("dead"),
        "bool",
        "method from the trait the type implements"
    );
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

#[test]
fn every_example_type_checks_without_errors() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut dirs = vec![root];
    let mut checked = 0;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            // The reference programs use the standard library (`to_string`
            // on a `Display` type comes from `alloc`), which this check
            // leaves out: `oxeon-cli`'s `tests/programs.rs` compiles them
            // with it, and runs them against rustc's builds.
            if path.ends_with("examples/programs") {
                continue;
            }
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "ox") {
                let src = std::fs::read_to_string(&path).unwrap();
                let parsed = parse(&src);
                let res = crate::resolve(&parsed.file, &src);
                let tc = check(&parsed.file, &res);
                assert!(
                    tc.diagnostics.is_empty(),
                    "{}: {:?}",
                    path.display(),
                    tc.diagnostics
                );
                checked += 1;
            }
        }
    }
    assert!(checked >= 15);
}

#[test]
fn bevy_system_parameters() {
    let f = fixture(
        "struct Health(f32);\n\
         struct Regen { per_sec: f32 }\n\
         struct Time { delta: f32 }\n\
         impl Time { fn delta_secs(&self) -> f32 { self.delta } }\n\
         fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {\n\
             for (mut hp, regen) in &mut q {\n\
                 hp.0 += regen.per_sec * time.delta_secs();\n\
             }\n\
             for h in q.iter() { let read = h.0; }\n\
         }\n\
         fn single(q: Query<&Health>) { for one in &q { let v = one.0; } }",
    );
    assert_eq!(f.ty("time"), "&Time");
    assert_eq!(f.ty("q"), "Query<'_, '_, (&mut Health, &Regen)>");
    assert_eq!(f.ty("hp"), "&mut Health");
    assert_eq!(f.ty("regen"), "&Regen");
    assert_eq!(f.ty("h"), "(&Health, &Regen)", "`iter()` only reads");
    assert_eq!(
        f.ty("one"),
        "&Health",
        "a single-component query yields the component"
    );
    assert_eq!(f.ty("v"), "f32");
    assert!(f.errors().is_empty(), "{:?}", f.errors());
}

const OPTION: &str = "\n\
    #[lang = \"option\"] enum Option<T> { #[lang = \"none\"] None, #[lang = \"some\"] Some(T) }\n\
    #[lang = \"result\"] enum Result<T, E> { #[lang = \"ok\"] Ok(T), #[lang = \"err\"] Err(E) }\n\
    use Option::{None, Some};\n\
    use Result::{Ok, Err};\n";

#[test]
fn generic_enums_are_instantiated_per_use() {
    let f = fixture(&format!(
        "struct Pair<A, B> {{ a: A, b: B }}\n\
         fn f(flag: bool) {{\n\
             let x = Some(3u8);\n\
             let y = if flag {{ None }} else {{ Some(2.5) }};\n\
             let p = Pair {{ a: 1u16, b: 'c' }};\n\
             let pa = p.a;\n\
             let n = match x {{ Some(v) => v, None => 0 }};\n\
             let r: Result<u32, bool> = Ok(1);\n\
             if let Err(e) = r {{ let ee = e; }}\n\
         }}{OPTION}"
    ));
    assert_eq!(f.errors(), Vec::<&str>::new());
    assert_eq!(f.ty("x"), "Option<u8>");
    assert_eq!(f.ty("y"), "Option<f64>");
    assert_eq!(f.ty("p"), "Pair<u16, char>");
    assert_eq!(f.ty("pa"), "u16");
    assert_eq!(f.ty("n"), "u8");
    assert_eq!(f.ty("ee"), "bool");
}

#[test]
fn generic_mismatches_are_errors() {
    let f = fixture(&format!(
        "fn f() {{\n\
             let a: Option<u8> = Some(true);\n\
             let b: Option<u8> = Some(1);\n\
             let c: Option<bool> = b;\n\
         }}{OPTION}"
    ));
    assert_eq!(
        f.errors(),
        [
            // At the argument, as Rust says it: the annotation is what
            // `Some(..)` is expected to give.
            "mismatched types: expected `u8`, found `bool`",
            "mismatched types: expected `Option<bool>`, found `Option<u8>`",
        ]
    );
}

#[test]
fn question_mark() {
    let f = fixture(&format!(
        "fn parse(x: i32) -> Result<i32, bool> {{ if x > 0 {{ Ok(x) }} else {{ Err(false) }} }}\n\
         fn twice(x: i32) -> Result<i32, bool> {{ let v = parse(x)?; Ok(v * 2) }}\n\
         fn first(o: Option<u8>) -> Option<u8> {{ let v = o?; Some(v + 1) }}\n\
         fn wrong(x: i32) -> i32 {{ let v = parse(x)?; v }}\n\
         fn wrong_error(x: i32) -> Result<i32, u8> {{ let v = parse(x)?; Ok(v) }}{OPTION}"
    ));
    assert_eq!(f.ty("v"), "i32");
    assert_eq!(
        f.errors(),
        [
            "`?` can only be used in a function that returns `Result`; this one returns `i32`",
            "`?` couldn't convert the error to `u8`",
        ]
    );
}

#[test]
fn closures_and_fn_bounds() {
    let f = fixture(&format!(
        "fn apply<T, U, F: FnOnce(T) -> U>(value: T, f: F) -> U {{ f(value) }}\n\
         fn twice<F: Fn(i32) -> i32>(f: F, x: i32) -> i32 {{ f(f(x)) }}\n\
         fn g(base: u8) {{\n\
             let add = |a: u8, b: u8| a + b + base;\n\
             let sum = add(1, 2);\n\
             let doubled = apply(3u16, |v| v * 2);\n\
             let label = apply(7, |v| v > 3);\n\
             let four = twice(|x| x + 1, 2);\n\
             let wrong = add(1);\n\
         }}{OPTION}"
    ));
    assert_eq!(f.ty("sum"), "u8");
    assert_eq!(f.ty("doubled"), "u16");
    assert_eq!(f.ty("label"), "bool");
    assert_eq!(f.ty("four"), "i32");
    // The closure parameter `v` got its type from the bound.
    assert_eq!(
        f.errors(),
        ["this closure takes 2 arguments but 1 was supplied"]
    );
    let add =
        f.tc.closures
            .values()
            .find(|c| c.params.len() == 2)
            .expect("the add closure");
    assert_eq!(add.captures.len(), 1, "captures `base`");
    assert_eq!(add.captures[0].ty, Ty::Int(IntTy::U8));
    assert_eq!(add.captures[0].mode, crate::check::CaptureMode::Ref);
}

#[test]
fn traits_bounds_and_default_methods() {
    let f = fixture(
        "trait Shape {\n\
             fn area(&self) -> f32;\n\
             fn twice(&self) -> f32 { self.area() * 2.0 }\n\
         }\n\
         struct Circle { r: f32 }\n\
         struct Blob;\n\
         impl Shape for Circle { fn area(&self) -> f32 { self.r * self.r * 3.0 } }\n\
         fn total<T: Shape>(a: &T, b: &T) -> f32 { a.area() + b.twice() }\n\
         fn f() {\n\
             let c = Circle { r: 1.0 };\n\
             let t = total(&c, &c);\n\
             let d = c.twice();\n\
             let direct = c.area();\n\
             let bad = total(&Blob, &Blob);\n\
         }",
    );
    assert_eq!(f.ty("t"), "f32");
    assert_eq!(f.ty("d"), "f32");
    assert_eq!(f.ty("direct"), "f32");
    assert_eq!(
        f.errors(),
        ["the trait `Shape` isn't implemented for `Blob`"]
    );
}

#[test]
fn logged_values_must_be_printable() {
    let f = fixture(
        "#[derive(Debug)]\n\
         struct Shown { a: u32, b: (f32, bool) }\n\
         struct Hidden { a: u32 }\n\
         #[derive(Debug)]\n\
         struct HasHidden { h: Hidden }\n\
         #[derive(Debug)]\n\
         enum E { A, B(u32, Option<bool>) }\n\
         enum F { A }\n\
         #[derive(Debug)]\n\
         enum G { A(Hidden) }\n\
         fn f(s: &Shown, h: Hidden, hh: HasHidden, e: E, ff: F, g: G) {\n\
             let x = 1;\n\
             info!(\"{x} {x:x} {:?} {:?} {:e}\", s, (1u8, 'c'), 2.5);\n\
             info!(\"{}\", s);\n\
             info!(\"{:?}\", h);\n\
             info!(\"{:?}\", hh);\n\
             info!(\"{:x}\", 1.5);\n\
             info!(\"{:?} {:#?}\", e, Some(e));\n\
             info!(\"{}\", e);\n\
             info!(\"{:?}\", ff);\n\
             info!(\"{:?}\", g);\n\
             info!(\"{}\", 1u128);\n\
             info!(\"{:e}\", 1u128);\n\
             info!(\"{}\", \"text\");\n\
         }",
    );
    assert_eq!(
        f.errors(),
        [
            "`Shown` doesn't implement `Display`",
            "`Hidden` doesn't implement `Debug`",
            "`Hidden` doesn't implement `Debug`",
            "`f64` doesn't implement `LowerHex`",
            "`E` doesn't implement `Display`",
            "`F` doesn't implement `Debug`",
            "`Hidden` doesn't implement `Debug`",
            "formatting 128-bit integers with `{:e}` isn't supported yet",
        ]
    );
}

#[test]
fn methods_on_numbers_of_unknown_type_are_errors() {
    let f = fixture(
        "fn f() { let x = 2.0; let y = x.cos(); let n = 3; let m = n.pow(2); let ok = 2.0f32; }",
    );
    assert_eq!(
        f.errors(),
        [
            "can't call method `cos` on ambiguous numeric type `{float}`",
            "can't call method `pow` on ambiguous numeric type `{integer}`",
        ]
    );
}

/// Calling a method or associated function a type doesn't have is an error
/// (as in Rust), with a suggestion when a name is close. (No prelude here:
/// numbers' methods are tested with it, in oxeon-compiler.)
#[test]
fn unknown_methods_are_errors() {
    let f = fixture(
        "struct P { x: f32 }\n\
         impl P { fn len(&self) -> f32 { self.x } fn new(x: f32) -> P { P { x } } }\n\
         fn f() { let q = P::neww(1.0); let p = P::new(1.0); let a = p.lenn(); }",
    );
    assert_eq!(
        f.errors(),
        [
            "no function or associated item named `neww` found for `P`",
            "no method named `lenn` found for `P`",
        ]
    );
    let helps: Vec<&str> =
        f.tc.diagnostics
            .iter()
            .flat_map(|d| d.help.iter().map(String::as_str))
            .collect();
    assert!(
        helps.contains(&"there is an associated function with a similar name: `new`"),
        "{helps:?}"
    );
    assert!(
        helps.contains(&"there is a method with a similar name: `len`"),
        "{helps:?}"
    );
}

/// The errors of a function body checked for exhaustiveness, with `E`,
/// `Opt` and `Shape` declared.
fn match_errors(body: &str) -> Vec<String> {
    let src = format!(
        "enum E {{ A, B(i32), C {{ x: i32 }} }}\n\
         enum Opt<T> {{ Some(T), None }}\n\
         enum Shape {{ Circle {{ r: f32 }}, Square {{ side: f32, filled: bool }} }}\n\
         enum Never {{}}\n\
         const K: i32 = 3;\n\
         fn f(e: E, o: Opt<bool>, s: &Shape, b: bool, n: u8, i: i32, c: char, f: f32, \
              u: usize, v: &[i32], nothing: Never) {{\n{body}\n}}"
    );
    fixture(&src)
        .errors()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn exhaustive_matches_are_accepted() {
    for body in [
        "match e { E::A => {} E::B(_) => {} E::C { .. } => {} }",
        "match e { E::A | E::B(_) => {} E::C { x } => {} }",
        "match o { Opt::Some(true) => {} Opt::Some(false) => {} Opt::None => {} }",
        "match s { Shape::Circle { .. } => {} Shape::Square { filled: true, .. } => {} Shape::Square { .. } => {} }",
        "match (b, b) { (true, _) => {} (false, true) => {} (false, false) => {} }",
        "match n { 0..=100 => {} 101.. => {} }",
        "match i { i32::MIN..=-1 => {} 0 => {} 1..=i32::MAX => {} }",
        "match c { 'a'..='z' => {} _ => {} }",
        "match f { x => {} }",
        "match i { K => {} _ => {} }",
        "match v { [] => {} [x] => {} [first, .., last] => {} }",
        "match nothing {}",
        "match o { Opt::Some(x) if x => {} Opt::Some(_) => {} Opt::None => {} }",
        "let (x, y) = (1, 2);",
        "let Opt::Some(x) = o else { return; };",
    ] {
        assert_eq!(match_errors(body), Vec::<String>::new(), "{body}");
    }
}

#[test]
fn missing_cases_are_errors() {
    for (body, error) in [
        (
            "match e { E::A => {} }",
            "non-exhaustive patterns: `E::B(_)` and `E::C { .. }` not covered",
        ),
        (
            "match o { Opt::Some(true) => {} Opt::None => {} }",
            "non-exhaustive patterns: `Opt::Some(false)` not covered",
        ),
        (
            "match s { Shape::Circle { .. } => {} Shape::Square { filled: true, .. } => {} }",
            "non-exhaustive patterns: `Shape::Square { filled: false, .. }` not covered",
        ),
        (
            "match (b, b) { (true, _) => {} (false, true) => {} }",
            "non-exhaustive patterns: `(false, false)` not covered",
        ),
        (
            "match n { 0..=100 => {} 200..=255 => {} }",
            "non-exhaustive patterns: `101..=199` not covered",
        ),
        (
            "match i { 0 => {} }",
            "non-exhaustive patterns: `i32::MIN..=-1` and `1..=i32::MAX` not covered",
        ),
        (
            "match f { 1.0 => {} }",
            "non-exhaustive patterns: `_` not covered",
        ),
        (
            "match u { 0 => {} 1.. => {} }",
            "non-exhaustive patterns: `_` not covered",
        ),
        (
            "match v { [] => {} [x, y] => {} }",
            "non-exhaustive patterns: `[_]` and `[_, _, _, ..]` not covered",
        ),
        (
            "match o { Opt::Some(x) if x => {} Opt::None => {} }",
            "non-exhaustive patterns: `Opt::Some(_)` not covered",
        ),
        (
            "let Opt::Some(x) = o;",
            "refutable pattern in local binding: `Opt::None` not covered",
        ),
    ] {
        assert_eq!(match_errors(body), vec![error.to_owned()], "{body}");
    }
}

/// A query as a query of other components isn't a coercion (E0605, as in
/// rustc); it read the items as the other components' before.
#[test]
fn casting_a_query_to_another_is_refused() {
    let f = fixture(
        "struct A(u32);\n\
         struct B(u64);\n\
         fn s(q: Query<&A>) { let r = &q as &Query<(&B,)>; let same = &q as &Query<&A>; }",
    );
    assert_eq!(
        f.errors(),
        ["non-primitive cast: `&Query<'_, '_, &A>` as `&Query<'_, '_, &B>`"]
    );
}
