//! A module compiled ahead of time keeps what the host needs in a custom
//! section, and loads with it for the bindings it was compiled against.

use std::path::Path;

use oxeon_compiler::metadata::{embed, load};

fn assets() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxeon/examples/assets")
}

#[test]
fn a_module_carries_its_metadata() {
    let file = std::fs::read_to_string(assets().join("oxeon-bindings.ox")).unwrap();
    let source = std::fs::read_to_string(assets().join("mods/regen.ox")).unwrap();
    // As `oxeon build --bindings oxeon-bindings.ox` compiles it: the file,
    // header and all.
    let cli_host = format!("{}{file}", oxeon_compiler::bevy_prelude());
    let compiled = oxeon_compiler::compile_with_prelude(&source, &cli_host).unwrap();
    let module = embed(&compiled, &cli_host);
    // As the game has its bindings: the declarations, without the header.
    let declarations: String = file
        .lines()
        .skip_while(|l| l.starts_with("//") && !l.starts_with("///") || l.is_empty())
        .map(|l| format!("{l}\n"))
        .collect();
    let game_host = format!("{}{declarations}", oxeon_compiler::bevy_prelude());
    let loaded = load(&module, &game_host).unwrap();
    assert_eq!(loaded.functions, compiled.functions);
    assert_eq!(loaded.systems, compiled.systems);
    assert_eq!(loaded.layouts, compiled.layouts);
    assert_eq!(loaded.command_components, compiled.command_components);
    assert_eq!(loaded.log_sites, compiled.log_sites);
    assert_eq!(loaded.types, compiled.types);
    assert!(!loaded.systems.is_empty());
    // The code is the module's, which still validates and runs.
    let rt = oxeon_runtime::Runtime::new(oxeon_runtime::RuntimeConfig::default()).unwrap();
    rt.load(&loaded.wasm).unwrap();
}

#[test]
fn what_doesnt_fit_isnt_loaded() {
    let compiled = oxeon_compiler::compile("fn main() {}\n").unwrap();
    let module = embed(&compiled, "");
    assert!(load(&module, "").is_ok());
    // Other bindings.
    let err = load(&module, "struct Health { current: f32 }")
        .err()
        .unwrap();
    assert!(err.contains("other game bindings"), "{err}");
    // A module without the section.
    let err = load(&compiled.wasm, "").err().unwrap();
    assert!(err.contains("no Oxeon metadata"), "{err}");
    // Damaged metadata.
    let mut bad = compiled.wasm.clone();
    bad.extend_from_slice(&[0, 7, 5, b'o', b'x', b'e', b'o', b'n', 1]);
    let err = load(&bad, "").err().unwrap();
    assert!(
        err.contains("damaged") || err.contains("another version"),
        "{err}"
    );
}

/// Metadata that doesn't add up (a field past its struct's end) is
/// refused, so the host never reads past a row.
#[test]
fn inconsistent_metadata_is_refused() {
    let mut compiled =
        oxeon_compiler::compile("#[derive(Debug)]\nstruct P { x: i32 }\nfn main() { let p = P { x: 1 }; println!(\"{:?}\", p.x); }\n")
            .unwrap();
    compiled.layouts.push(oxeon_compiler::Layout {
        name: "Bad".to_owned(),
        size: 4,
        align: 4,
        fields: vec![oxeon_compiler::FieldLayout {
            name: "far".to_owned(),
            ty: "u64".to_owned(),
            offset: 8,
        }],
        ..Default::default()
    });
    let err = load(&embed(&compiled, ""), "").err().unwrap();
    assert!(err.contains("inconsistent"), "{err}");
}

/// A layout that contains itself (made up: the compiler never writes one),
/// or nests too deep, is refused: the host walks layouts recursively.
#[test]
fn layouts_that_contain_themselves_are_refused() {
    let mut compiled = oxeon_compiler::compile("fn main() {}\n").unwrap();
    let field = |ty: &str| oxeon_compiler::FieldLayout {
        name: "inner".to_owned(),
        ty: ty.to_owned(),
        offset: 0,
    };
    compiled.layouts.push(oxeon_compiler::Layout {
        name: "Loop".to_owned(),
        size: 4,
        align: 4,
        fields: vec![field("Loop")],
        ..Default::default()
    });
    let err = load(&embed(&compiled, ""), "").err().unwrap();
    assert!(err.contains("`Loop` contains itself"), "{err}");

    let mut compiled = oxeon_compiler::compile("fn main() {}\n").unwrap();
    for i in 0..40 {
        compiled.layouts.push(oxeon_compiler::Layout {
            name: format!("L{i}"),
            size: 4,
            align: 4,
            fields: vec![field(&format!("L{}", i + 1))],
            ..Default::default()
        });
    }
    compiled.layouts.push(oxeon_compiler::Layout {
        name: "L40".to_owned(),
        size: 4,
        align: 4,
        fields: Vec::new(),
        ..Default::default()
    });
    let err = load(&embed(&compiled, ""), "").err().unwrap();
    assert!(err.contains("nests more than"), "{err}");

    // Two layouts with one name: the host would keep one, and checking the
    // other would miss its loop.
    let mut compiled = oxeon_compiler::compile("fn main() {}\n").unwrap();
    let a = |fields| oxeon_compiler::Layout {
        name: "A".to_owned(),
        size: 4,
        align: 4,
        fields,
        ..Default::default()
    };
    compiled.layouts.push(a(vec![field("A")]));
    compiled.types.push(oxeon_compiler::TypeInfo {
        path: "A".to_owned(),
        derives: Vec::new(),
        doc: None,
        field_docs: Vec::new(),
        field_aliases: Vec::new(),
        layout: a(Vec::new()),
    });
    let err = load(&embed(&compiled, ""), "").err().unwrap();
    assert!(err.contains("two different layouts"), "{err}");
}

/// Layouts that nest wide (each with many fields of the next) are checked
/// quickly: checking every path through them would never finish.
#[test]
fn wide_nesting_loads_quickly() {
    let mut compiled = oxeon_compiler::compile("fn main() {}\n").unwrap();
    for i in 0..16 {
        compiled.layouts.push(oxeon_compiler::Layout {
            name: format!("L{i}"),
            size: 4,
            align: 4,
            fields: (0..8)
                .map(|k| oxeon_compiler::FieldLayout {
                    name: format!("f{k}"),
                    ty: format!("L{}", i + 1),
                    offset: 0,
                })
                .collect(),
            ..Default::default()
        });
    }
    compiled.layouts.push(oxeon_compiler::Layout {
        name: "L16".to_owned(),
        size: 4,
        align: 4,
        fields: Vec::new(),
        ..Default::default()
    });
    let start = std::time::Instant::now();
    load(&embed(&compiled, ""), "").unwrap();
    assert!(start.elapsed().as_secs() < 5);
}

/// Enums' layouts (their variants and their fields) come back as they
/// were written.
#[test]
fn enum_layouts_round_trip() {
    let compiled = oxeon_compiler::compile(
        "enum Mode { Idle, Run(f32), Jump { height: f32, twice: bool } }\n\
         struct Player { mode: Mode, target: Option<u32> }\n\
         fn main() {}\n",
    )
    .unwrap();
    let mode = compiled
        .layouts
        .iter()
        .find(|l| l.name == "crate::Mode")
        .unwrap();
    assert_eq!(mode.variants.len(), 3);
    assert!(compiled.layouts.iter().any(|l| l.name == "Option<u32>"));
    let loaded = load(&embed(&compiled, ""), "").unwrap();
    assert_eq!(loaded.layouts, compiled.layouts);
}

/// A module's own types go by their path from `crate::`: metadata that
/// names one otherwise (made up: the compiler never writes it), as a game
/// type's name or under another path, is refused.
#[test]
fn own_types_outside_their_path_are_refused() {
    let compile = || {
        oxeon_compiler::compile("mod mine { pub struct Health { pub hp: f32 } }\nfn main() {}\n")
            .unwrap()
    };
    let compiled = compile();
    let own = compiled
        .types
        .iter()
        .find(|t| t.path == "mine::Health")
        .expect("mine::Health");
    assert_eq!(own.layout.name, "crate::mine::Health");
    load(&embed(&compiled, ""), "").expect("loads as compiled");
    for (path, name) in [
        // The game's `Health`.
        ("Health", "Health"),
        ("mine::Health", "Health"),
        ("mine::Health", "mine::Health"),
        ("mine::Health", "crate::other::Health"),
    ] {
        let mut forged = compile();
        let t = forged
            .types
            .iter_mut()
            .find(|t| t.path == "mine::Health")
            .unwrap();
        t.path = path.to_owned();
        t.layout.name = name.to_owned();
        let err = load(&embed(&forged, ""), "").err().unwrap();
        assert!(
            err.contains(&format!("its own type `{path}` is laid out as `{name}`")),
            "{err}"
        );
    }
}

/// A module whose metadata format isn't this one's says so.
#[test]
fn another_metadata_format_is_refused() {
    let compiled = oxeon_compiler::compile("fn main() {}\n").unwrap();
    let mut module = embed(&compiled, "");
    // The section's data starts with the format, a little-endian u32,
    // right after the section's name.
    let name = oxeon_compiler::metadata::SECTION.as_bytes();
    let at = module
        .windows(name.len())
        .rposition(|w| w == name)
        .expect("the section")
        + name.len();
    module[at..at + 4].copy_from_slice(&3u32.to_le_bytes());
    let err = load(&module, "").err().unwrap();
    assert_eq!(
        err,
        "the module was compiled by another version of Oxeon (metadata format 3, this one reads 11): compile it again"
    );
}
