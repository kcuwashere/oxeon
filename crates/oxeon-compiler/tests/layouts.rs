//! The layouts the host copies values in and out by: the same offsets as
//! compiled code's, for structs, enums and `Option`s.

/// An enum crosses as its tag and its variant's fields, at code
/// generation's offsets; an `Option` of what crosses is laid out by its
/// name; `String` and `Vec` fields are the host's own kinds.
/// A field's name, type and offset.
type Field = (String, String, u32);

#[test]
fn host_layouts_of_enums_and_options() {
    let src = "struct V { x: f32, y: f32 }\n\
               enum Tint { Plain, Rgb(f32, f32, f32), Named { id: u8, at: V } }\n\
               struct T { tint: Tint, size: Option<V>, n: Option<u64> }\n\
               struct Text { s: String }\n\
               struct Many { v: Vec<u32> }\n\
               struct Wrapped { t: Text }\n\
               struct Boxed { b: Box<u32> }\n\
               struct Nested { names: Vec<String>, grid: Vec<Vec<V>> }";
    let out = oxeon_compiler::compile(&format!("{src}\nfn main() {{}}\n")).expect("compiles");
    let get = |name: &str| out.layouts.iter().find(|l| l.name == name);
    let fields = |fields: &[oxeon_compiler::FieldLayout]| -> Vec<Field> {
        fields
            .iter()
            .map(|f| (f.name.clone(), f.ty.clone(), f.offset))
            .collect()
    };
    let field = |name: &str, ty: &str, offset| (name.to_owned(), ty.to_owned(), offset);
    let names: Vec<&str> = out.layouts.iter().map(|l| l.name.as_str()).collect();
    let tint = get("crate::Tint")
        .unwrap_or_else(|| panic!("crate::Tint is laid out for crate::T: {names:?}"));
    assert!(tint.fields.is_empty());
    let variants: Vec<(&str, Vec<Field>)> = tint
        .variants
        .iter()
        .map(|v| (v.name.as_str(), fields(&v.fields)))
        .collect();
    assert_eq!(
        variants,
        [
            ("Plain", vec![]),
            (
                "Rgb",
                vec![
                    field("0", "f32", 4),
                    field("1", "f32", 8),
                    field("2", "f32", 12)
                ]
            ),
            (
                "Named",
                vec![field("id", "u8", 4), field("at", "crate::V", 8)]
            ),
        ]
    );
    assert_eq!((tint.size, tint.align), (16, 4));
    let option_v = get("Option<crate::V>").expect("Option<crate::V> is laid out for crate::T");
    assert_eq!(
        option_v
            .variants
            .iter()
            .map(|v| (v.name.as_str(), fields(&v.fields)))
            .collect::<Vec<_>>(),
        [("None", vec![]), ("Some", vec![field("0", "crate::V", 4)])]
    );
    let option_u64 = get("Option<u64>").expect("Option<u64> too");
    assert_eq!((option_u64.size, option_u64.align), (16, 8));
    let t = get("crate::T").expect("crate::T");
    assert_eq!(
        fields(&t.fields),
        [
            field("tint", "crate::Tint", 0),
            field("size", "Option<crate::V>", 16),
            field("n", "Option<u64>", 32)
        ]
    );
    assert_eq!((t.size, t.align), (48, 8));
    // `String` and `Vec` cross as themselves: their address, length and
    // capacity, whose contents the host copies.
    assert_eq!(
        fields(&get("crate::Text").expect("crate::Text").fields),
        [field("s", "String", 0)]
    );
    assert_eq!(
        fields(&get("crate::Many").expect("crate::Many").fields),
        [field("v", "Vec<u32>", 0)]
    );
    assert_eq!(get("crate::Many").unwrap().size, 12);
    assert_eq!(
        fields(&get("crate::Wrapped").expect("crate::Wrapped").fields),
        [field("t", "crate::Text", 0)]
    );
    assert_eq!(
        fields(&get("crate::Nested").expect("crate::Nested").fields),
        [
            field("names", "Vec<String>", 0),
            field("grid", "Vec<Vec<crate::V>>", 12)
        ]
    );
    assert!(get("String").is_none(), "`String` is no struct to the host");
    // A box is an address the host doesn't follow.
    assert!(get("crate::Boxed").is_none());
}

/// A handle crosses as its id (a `u64`), with its asset type by name (Bevy's
/// types are in mods' prelude).
#[test]
fn host_layouts_of_handles() {
    let src = "struct Picture { unused: u8 }\n\
               impl Asset for Picture {}\n\
               struct Badge { n: u8, picture: Handle<Picture>, all: Vec<Handle<Picture>> }";
    let out = oxeon_compiler::compile_with_prelude(
        &format!("{src}\nfn main() {{}}\n"),
        oxeon_compiler::bevy_prelude(),
    )
    .expect("compiles");
    let get = |name: &str| out.layouts.iter().find(|l| l.name == name);
    let fields = |fields: &[oxeon_compiler::FieldLayout]| -> Vec<Field> {
        fields
            .iter()
            .map(|f| (f.name.clone(), f.ty.clone(), f.offset))
            .collect()
    };
    let field = |name: &str, ty: &str, offset| (name.to_owned(), ty.to_owned(), offset);
    let badge = get("crate::Badge").expect("crate::Badge");
    assert_eq!(
        fields(&badge.fields),
        [
            field("n", "u8", 0),
            field("picture", "Handle<crate::Picture>", 8),
            field("all", "Vec<Handle<crate::Picture>>", 16)
        ]
    );
    assert!(get("Handle<Picture>").is_none(), "no struct to the host");
}

/// A call of the game's method (`HostTable.call`, as the bindings write
/// it) lists the method with the struct of its arguments and its result,
/// once however often it's called; the list survives a module's metadata.
/// A result the host can't give back yet, or arguments that aren't a
/// struct, aren't compiled.
#[test]
fn methods_the_module_calls_are_listed() {
    // The game's resource and its methods, as the bindings declare them.
    let bindings = r#"
pub struct Board { unused: u8 }
#[doc(hidden)]
pub struct BoardCellArgs { pub x: u32, pub y: u32 }
impl Board {
    pub fn cell(&self, x: u32, y: u32) -> u8 { HostTable.call("Board::cell", &BoardCellArgs { x, y }) }
    pub fn len(&self) -> f32 { HostTable.call("Board::len", &()) }
    pub fn spot(&self) -> Vec2 { HostTable.call("Board::spot", &()) }
    pub fn odd(&self, n: u32) -> u32 { HostTable.call("Board::odd", &n) }
}
"#;
    let src = r#"
fn look(board: Res<Board>) {
    let a = board.cell(1, 2) as f32 + board.len();
    let b = board.cell(0, 0) as f32 + board.len();
    info!("{a} {b}");
}
fn far(board: Res<Board>) { info!("{}", board.spot().x); }
fn other(board: Res<Board>) { info!("{}", board.odd(3)); }
pub fn plugin(app: &mut App) { app.add_systems(Update, (look, far, other)); }
"#;
    let prelude = format!("{}{bindings}", oxeon_compiler::bevy_prelude());
    let out = oxeon_compiler::compile_with_prelude(src, &prelude).expect("compiles");
    let method = |name: &str, args: Option<&str>, ret: &str| oxeon_compiler::MethodUse {
        name: name.to_owned(),
        args: args.map(str::to_owned),
        ret: ret.to_owned(),
    };
    assert_eq!(
        out.methods,
        [
            method("Board::cell", Some("BoardCellArgs"), "u8"),
            method("Board::len", None, "f32"),
        ]
    );
    assert!(out.layouts.iter().any(|l| l.name == "BoardCellArgs"));
    let notes: Vec<String> = out.warnings.iter().map(|w| w.message.clone()).collect();
    // (The bindings' methods are the library's: the note is on the
    // caller.)
    for (caller, method) in [("far", "spot"), ("other", "odd")] {
        let note = format!("`{caller}` isn't compiled to WebAssembly yet: it calls `{method}`");
        assert!(notes.iter().any(|n| n.contains(&note)), "{notes:?}");
    }
    let wasm = oxeon_compiler::metadata::embed(&out, &prelude);
    let back = oxeon_compiler::metadata::load(&wasm, &prelude).unwrap();
    assert_eq!(back.methods, out.methods);
}
