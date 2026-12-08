//! The layouts the host copies values in and out by: the same offsets as
//! compiled code's, for structs, enums and `Option`s.

/// An enum crosses as its tag and its variant's fields, at code
/// generation's offsets; an `Option` of what crosses is laid out by its
/// name. Generic types that hold an address in the mod's memory (`Vec`,
/// `String`) don't cross as plain bytes, so a struct with one has no layout.
/// A field's name, type and offset.
type Field = (String, String, u32);

#[test]
fn host_layouts_of_enums_and_options() {
    let src = "struct V { x: f32, y: f32 }\n\
               enum Tint { Plain, Rgb(f32, f32, f32), Named { id: u8, at: V } }\n\
               struct T { tint: Tint, size: Option<V>, n: Option<u64> }\n\
               struct Text { s: String }\n\
               struct Many { v: Vec<u32> }\n\
               struct Wrapped { t: Text }";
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
    let tint = get("Tint").unwrap_or_else(|| panic!("Tint is laid out for T: {names:?}"));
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
            ("Named", vec![field("id", "u8", 4), field("at", "V", 8)]),
        ]
    );
    assert_eq!((tint.size, tint.align), (16, 4));
    let option_v = get("Option<V>").expect("Option<V> is laid out for T");
    assert_eq!(
        option_v
            .variants
            .iter()
            .map(|v| (v.name.as_str(), fields(&v.fields)))
            .collect::<Vec<_>>(),
        [("None", vec![]), ("Some", vec![field("0", "V", 4)])]
    );
    let option_u64 = get("Option<u64>").expect("Option<u64> too");
    assert_eq!((option_u64.size, option_u64.align), (16, 8));
    let t = get("T").expect("T");
    assert_eq!(
        fields(&t.fields),
        [
            field("tint", "Tint", 0),
            field("size", "Option<V>", 16),
            field("n", "Option<u64>", 32)
        ]
    );
    assert_eq!((t.size, t.align), (48, 8));
    for name in ["Text", "Many", "Wrapped", "String"] {
        assert!(get(name).is_none(), "{name} has no host layout");
    }
}
