//! The game's types, read from its Rust source: editors know what mods can
//! use without running the game.
//!
//! The game's crate is the nearest folder above a mod with a `Cargo.toml`.
//! Its Rust files are parsed (with `syn`) for `expose_to_mods::<T>()`,
//! `expose_message_to_mods::<M>()`, `expose_event_to_mods::<E>()` and
//! `add_mod_source(..)`, and for the definitions of those types. From them come the same Oxeon declarations
//! the game generates at startup (see `oxeon::bindings`), with the Rust
//! doc comments added, so hover shows them. A game that calls
//! `expose_bevy_to_mods()`, or exposes one of Bevy's components itself
//! (`expose_to_mods::<Sprite>()`), gets Bevy's built-ins' declarations
//! (`oxeon_compiler::bevy_builtins::DECLARATIONS`) too.
//!
//! Results are cached per crate and rebuilt when a Rust file changes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use syn::visit::Visit;

/// Bevy's math types: the prelude declares them, with their methods.
const PRELUDE_TYPES: &[&str] = &["Vec2", "Vec3", "Vec4", "Quat"];
const PRIMITIVES: &[&str] = &[
    "f32", "f64", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "isize", "usize", "bool",
    "char",
];

/// A crate's bindings, with when its newest Rust file changed and how many
/// there were.
type Cached = (SystemTime, usize, Option<String>);

/// The declarations for the game whose crate contains `mod_path`, if one
/// is found and it exposes anything.
pub fn bindings_for(mod_path: &Path) -> Option<String> {
    let root = crate_root(mod_path)?;
    let files = rust_files(&root);
    let stamp = files
        .iter()
        .filter_map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok())
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    static CACHE: Mutex<Option<HashMap<PathBuf, Cached>>> = Mutex::new(None);
    let mut cache = CACHE.lock().ok()?;
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((s, n, text)) = cache.get(&root)
        && *s == stamp
        && *n == files.len()
    {
        return text.clone();
    }
    let text = generate(&files);
    cache.insert(root, (stamp, files.len(), text.clone()));
    text
}

/// When the game's Rust sources last changed, for choosing between them
/// and a bindings file.
pub fn sources_modified(mod_path: &Path) -> Option<SystemTime> {
    let root = crate_root(mod_path)?;
    rust_files(&root)
        .iter()
        .filter_map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok())
        .max()
}

/// The nearest folder above `path` with a `Cargo.toml`.
fn crate_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// The Rust files under `root`, without build output and dependencies.
fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                if !matches!(name.as_ref(), "target" | "node_modules" | ".git" | "dist")
                    && !name.starts_with('.')
                {
                    stack.push(path);
                }
            } else if name.ends_with(".rs") {
                out.push(path);
            }
            // Very large workspaces: stop scanning rather than stall.
            if out.len() > 5000 {
                return out;
            }
        }
    }
    out.sort();
    out
}

/// A struct the game defines.
struct Struct {
    doc: Option<String>,
    fields: Fields,
}

/// An enum the game defines: its variants, with their fields.
struct Enum {
    doc: Option<String>,
    variants: Vec<(String, Fields)>,
}

enum Fields {
    Named(Vec<(String, String, Option<String>)>),
    Tuple(Vec<String>),
    Unit,
}

/// Oxeon code the game adds: its text, or a constant's name.
enum Source {
    Text(String),
    Const(String),
}

#[derive(Default)]
struct Scan {
    structs: HashMap<String, Struct>,
    enums: HashMap<String, Enum>,
    exposed: Vec<String>,
    /// Whether the game calls `expose_bevy_to_mods`.
    bevy: bool,
    sources: Vec<Source>,
    /// String constants (`const API: &str = include_str!(..)`), by name.
    consts: HashMap<String, String>,
    /// The file being visited, for `include_str!`.
    file: PathBuf,
}

fn doc(attrs: &[syn::Attribute]) -> Option<String> {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(nv) => match &nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        })
        .map(|l| l.strip_prefix(' ').unwrap_or(&l).to_owned())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The last name of a path type (`bevy::math::Vec3` is `Vec3`), and
/// whether it has generic arguments.
fn type_name(ty: &syn::Type) -> Option<(String, bool)> {
    match ty {
        syn::Type::Path(p) if p.qself.is_none() => {
            let last = p.path.segments.last()?;
            Some((last.ident.to_string(), !last.arguments.is_none()))
        }
        _ => None,
    }
}

/// A field's type as the bindings would name it: its last name
/// (`bevy::math::Vec3` is `Vec3`), `Option<..>` of one, or `?` for a type
/// that can't cross (any other generic type).
fn field_type(ty: &syn::Type) -> String {
    let syn::Type::Path(p) = ty else {
        return "?".to_owned();
    };
    let Some(last) = p.path.segments.last().filter(|_| p.qself.is_none()) else {
        return "?".to_owned();
    };
    match &last.arguments {
        syn::PathArguments::None => last.ident.to_string(),
        syn::PathArguments::AngleBracketed(args)
            if last.ident == "Option" || last.ident == "Vec" || last.ident == "Handle" =>
        {
            match args.args.iter().collect::<Vec<_>>().as_slice() {
                [syn::GenericArgument::Type(inner)] => {
                    format!("{}<{}>", last.ident, field_type(inner))
                }
                _ => "?".to_owned(),
            }
        }
        _ => "?".to_owned(),
    }
}

fn fields(fields: &syn::Fields) -> Fields {
    match fields {
        syn::Fields::Named(f) => Fields::Named(
            f.named
                .iter()
                .map(|f| {
                    (
                        f.ident.as_ref().map(|i| i.to_string()).unwrap_or_default(),
                        field_type(&f.ty),
                        doc(&f.attrs),
                    )
                })
                .collect(),
        ),
        syn::Fields::Unnamed(f) => {
            Fields::Tuple(f.unnamed.iter().map(|f| field_type(&f.ty)).collect())
        }
        syn::Fields::Unit => Fields::Unit,
    }
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_item_struct(&mut self, s: &'ast syn::ItemStruct) {
        if s.generics.params.is_empty() {
            self.structs.entry(s.ident.to_string()).or_insert(Struct {
                doc: doc(&s.attrs),
                fields: fields(&s.fields),
            });
        }
        syn::visit::visit_item_struct(self, s);
    }

    fn visit_item_enum(&mut self, e: &'ast syn::ItemEnum) {
        if e.generics.params.is_empty() {
            self.enums.entry(e.ident.to_string()).or_insert(Enum {
                doc: doc(&e.attrs),
                variants: e
                    .variants
                    .iter()
                    .map(|v| (v.ident.to_string(), fields(&v.fields)))
                    .collect(),
            });
        }
        syn::visit::visit_item_enum(self, e);
    }

    fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
        if let Some(text) = self.string(&c.expr) {
            self.consts.insert(c.ident.to_string(), text);
        }
        syn::visit::visit_item_const(self, c);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let method = call.method.to_string();
        if method == "expose_bevy_to_mods" {
            self.bevy = true;
        }
        if matches!(
            method.as_str(),
            "expose_to_mods" | "expose_message_to_mods" | "expose_event_to_mods"
        ) && let Some(turbofish) = &call.turbofish
            && let Some(syn::GenericArgument::Type(ty)) = turbofish.args.first()
            && let Some((name, _)) = type_name(ty)
            && !self.exposed.contains(&name)
        {
            self.exposed.push(name);
        }
        if method == "add_mod_source"
            && let Some(arg) = call.args.first()
        {
            if let Some(text) = self.string(arg) {
                self.sources.push(Source::Text(text));
            } else if let syn::Expr::Path(p) = arg
                && let Some(last) = p.path.segments.last()
            {
                self.sources.push(Source::Const(last.ident.to_string()));
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

impl Scan {
    /// A string argument's text: a literal, or `include_str!("file")`.
    fn string(&self, e: &syn::Expr) -> Option<String> {
        match e {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => Some(s.value()),
            syn::Expr::Macro(m) if m.mac.path.is_ident("include_str") => {
                let lit: syn::LitStr = m.mac.parse_body().ok()?;
                std::fs::read_to_string(self.file.parent()?.join(lit.value())).ok()
            }
            syn::Expr::Reference(r) => self.string(&r.expr),
            _ => None,
        }
    }
}

/// The Oxeon declarations for what the game in `files` exposes.
fn generate(files: &[PathBuf]) -> Option<String> {
    let mut scan = Scan::default();
    for f in files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        // Only files that could matter.
        if !text.contains("struct")
            && !text.contains("enum")
            && !text.contains("expose_")
            && !text.contains("add_mod_source")
        {
            continue;
        }
        let Ok(file) = syn::parse_file(&text) else {
            continue;
        };
        scan.file = f.clone();
        scan.visit_file(&file);
    }
    if scan.exposed.is_empty() && scan.sources.is_empty() && !scan.bevy {
        return None;
    }
    let mut out =
        String::from("// The game's types, read from its Rust source by the language server.\n\n");
    let mut declared: HashSet<String> = HashSet::new();
    // Bevy's built-ins, when the game gives them: all of them, as editors
    // can't tell which ones Bevy's plugins register. A component the game
    // exposes on its own (`Transform` alone gets its methods below) brings
    // them in too, unless the game defines a type of that name.
    let builtins = scan.bevy
        || scan.exposed.iter().any(|name| {
            name != "Transform"
                && oxeon_compiler::bevy_builtins::COMPONENTS.contains(&name.as_str())
                && !scan.structs.contains_key(name)
        });
    if builtins {
        let text = oxeon_compiler::bevy_builtins::DECLARATIONS;
        declared.extend(declared_names(text));
        out.push_str(text);
        out.push('\n');
    }
    for name in &scan.exposed {
        // The game exposes structs; an enum is declared as a field's type.
        if !scan.structs.contains_key(name) && scan.enums.contains_key(name) {
            continue;
        }
        let mut nested = String::new();
        if let Some(text) = declare(name, &scan, &mut declared, &mut nested) {
            out.push_str(&nested);
            out.push_str(&text);
        }
    }
    for source in &scan.sources {
        let text = match source {
            Source::Text(t) => Some(t),
            Source::Const(name) => scan.consts.get(name),
        };
        if let Some(text) = text {
            out.push('\n');
            out.push_str(text);
            out.push('\n');
        }
    }
    Some(out)
}

/// The types, enums and traits `text` declares at its top level.
fn declared_names(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().filter_map(|line| {
        let rest = line.strip_prefix("pub ")?;
        let rest = ["struct ", "enum ", "trait "]
            .iter()
            .find_map(|kw| rest.strip_prefix(kw))?;
        let end = rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        Some(rest[..end].to_owned())
    })
}

/// One exposed type's declaration (structs its fields use go to
/// `nested`), or `None` if it can't be exposed, as the game would skip it.
fn declare(
    name: &str,
    scan: &Scan,
    declared: &mut HashSet<String>,
    nested: &mut String,
) -> Option<String> {
    if name == "Transform" {
        if !declared.insert(name.to_owned()) {
            return Some(String::new());
        }
        return Some(format!(
            "/// The game's `Transform`.\n#[derive(Clone, Copy, Debug, PartialEq)]\npub struct Transform {{\n    pub translation: Vec3,\n    pub rotation: Quat,\n    pub scale: Vec3,\n}}\n{}",
            oxeon_types::prelude::TRANSFORM_METHODS
        ));
    }
    if !scan.structs.contains_key(name)
        && let Some(e) = scan.enums.get(name)
    {
        if !declared.insert(name.to_owned()) {
            return Some(String::new());
        }
        let mut variants = String::new();
        for (variant, fields) in &e.variants {
            let line = match fields {
                Fields::Unit => format!("    {variant},\n"),
                Fields::Tuple(tys) => {
                    let tys: Option<Vec<String>> = tys
                        .iter()
                        .map(|t| field_ty(t, scan, declared, nested))
                        .collect();
                    format!("    {variant}({}),\n", tys?.join(", "))
                }
                Fields::Named(named) => {
                    let named: Option<Vec<String>> = named
                        .iter()
                        .map(|(f, t, _)| {
                            Some(format!("{f}: {}", field_ty(t, scan, declared, nested)?))
                        })
                        .collect();
                    format!("    {variant} {{ {} }},\n", named?.join(", "))
                }
            };
            variants.push_str(&line);
        }
        let doc = match &e.doc {
            Some(d) => d.lines().map(|l| format!("/// {l}\n")).collect::<String>(),
            None => format!("/// The game's `{name}`.\n"),
        };
        return Some(format!(
            "{doc}#[derive(Debug)]\npub enum {name} {{\n{variants}}}\n"
        ));
    }
    let s = scan.structs.get(name)?;
    if !declared.insert(name.to_owned()) {
        return Some(String::new());
    }
    let mut field_ty = |ty: &str| field_ty(ty, scan, declared, nested);
    let body = match &s.fields {
        Fields::Unit => format!("pub struct {name};\n"),
        Fields::Named(fields) => {
            let mut lines = String::new();
            for (field, ty, doc) in fields {
                let ty = field_ty(ty)?;
                if let Some(doc) = doc {
                    for l in doc.lines() {
                        lines.push_str(&format!("    /// {l}\n"));
                    }
                }
                lines.push_str(&format!("    pub {field}: {ty},\n"));
            }
            format!("pub struct {name} {{\n{lines}}}\n")
        }
        Fields::Tuple(fields) => {
            let tys: Option<Vec<String>> = fields
                .iter()
                .map(|t| field_ty(t).map(|t| format!("pub {t}")))
                .collect();
            format!("pub struct {name}({});\n", tys?.join(", "))
        }
    };
    let doc = match &s.doc {
        Some(d) => d.lines().map(|l| format!("/// {l}\n")).collect::<String>(),
        None => format!("/// The game's `{name}`.\n"),
    };
    Some(format!("{doc}#[derive(Debug)]\n{body}"))
}

/// A field's type in the bindings, declaring the structs and enums it uses
/// (into `nested`); `None` if it can't cross.
fn field_ty(
    ty: &str,
    scan: &Scan,
    declared: &mut HashSet<String>,
    nested: &mut String,
) -> Option<String> {
    for generic in ["Option", "Vec"] {
        if let Some(inner) = ty
            .strip_prefix(generic)
            .and_then(|t| t.strip_prefix('<'))
            .and_then(|t| t.strip_suffix('>'))
        {
            return Some(format!(
                "{generic}<{}>",
                field_ty(inner, scan, declared, nested)?
            ));
        }
    }
    if ty == "String" {
        return Some(ty.to_owned());
    }
    // A handle: its asset type is declared as one (as the game does).
    if let Some(asset) = ty.strip_prefix("Handle<").and_then(|t| t.strip_suffix('>')) {
        if asset.contains(['<', '?']) {
            return None;
        }
        if declared.insert(asset.to_owned()) {
            nested.push_str(&format!(
                "/// The game's asset type `{asset}`: mods hold handles to it.\npub struct {asset} {{ unused: u8 }}\nimpl Asset for {asset} {{}}\n"
            ));
        }
        return Some(ty.to_owned());
    }
    if PRIMITIVES.contains(&ty) || PRELUDE_TYPES.contains(&ty) || declared.contains(ty) {
        return Some(ty.to_owned());
    }
    let text = declare(ty, scan, declared, nested)?;
    nested.push_str(&text);
    Some(ty.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game crate in a temporary folder, with a mod in `assets/mods/`.
    fn game(source: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "oxeon-host-{}-{}",
            std::process::id(),
            source.len()
        ));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("assets/mods")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"game\"\n").unwrap();
        std::fs::write(dir.join("src/main.rs"), source).unwrap();
        std::fs::write(dir.join("src/api.ox"), "pub const LIVES: u32 = 3;").unwrap();
        dir.join("assets/mods/a.ox")
    }

    #[test]
    fn reads_exposed_types_from_the_game() {
        let mod_path = game(
            r#"
            use bevy::prelude::*;
            /// How healthy something is.
            #[derive(Component, Reflect)]
            #[reflect(Component)]
            struct Health {
                /// Hit points.
                current: f32,
                max: f32,
                regen: Regen,
            }
            #[derive(Reflect)]
            struct Regen(f32);
            #[derive(Component, Reflect)]
            struct Name { text: String }
            /// What a unit is doing.
            #[derive(Reflect)]
            enum Mode { Idle, Walk(f32), Jump { height: f32, at: Option<Vec2> } }
            #[derive(Component, Reflect)]
            #[reflect(Component)]
            struct Unit { mode: Mode, target: Option<Vec3>, tags: Vec<u32> }
            #[derive(Component, Reflect)]
            #[reflect(Component)]
            struct Plan { mode: Mode, next: Option<Mode> }
            #[derive(Component, Reflect)]
            #[reflect(Component)]
            struct Boxed { b: Box<u32> }
            #[derive(Asset, TypePath)]
            struct Picture;
            #[derive(Component, Reflect)]
            #[reflect(Component)]
            struct Badge { picture: Handle<Picture>, all: Vec<Handle<Image>> }
            #[derive(Message, Reflect, Clone)]
            struct Hit { damage: f32, at: Vec3 }
            fn main() {
                App::new()
                    .expose_to_mods::<Health>()
                    .expose_to_mods::<Name>()
                    .expose_to_mods::<Unit>()
                    .expose_to_mods::<Plan>()
                    .expose_to_mods::<Boxed>()
                    .expose_to_mods::<Badge>()
                    .expose_to_mods::<Mode>()
                    .expose_to_mods::<Transform>()
                    .expose_message_to_mods::<Hit>()
                    .add_mod_source("impl Health { pub fn low(&self) -> bool { self.current < 1.0 } }")
                    .add_mod_source(include_str!("api.ox"));
            }
            "#,
        );
        let text = bindings_for(&mod_path).expect("bindings");
        assert!(text.contains("/// How healthy something is.\n#[derive(Debug)]\npub struct Health {\n    /// Hit points.\n    pub current: f32,\n    pub max: f32,\n    pub regen: Regen,\n}"), "{text}");
        assert!(text.contains("pub struct Regen(pub f32);"), "{text}");
        assert!(
            text.contains("pub struct Hit {\n    pub damage: f32,\n    pub at: Vec3,\n}"),
            "{text}"
        );
        assert!(
            text.contains("#[derive(Clone, Copy, Debug, PartialEq)]\npub struct Transform"),
            "{text}"
        );
        // `String`s, `Vec`s, enums and `Option`s can be fields; a `Box`
        // can't: the game skips `Boxed`, and so do editors.
        assert!(
            text.contains("pub struct Name {\n    pub text: String,\n}"),
            "{text}"
        );
        assert!(
            text.contains("pub struct Unit {\n    pub mode: Mode,\n    pub target: Option<Vec3>,\n    pub tags: Vec<u32>,\n}"),
            "{text}"
        );
        assert!(!text.contains("struct Boxed"), "{text}");
        // Handles, with their asset types declared as the game declares
        // them.
        assert!(
            text.contains("pub struct Badge {\n    pub picture: Handle<Picture>,\n    pub all: Vec<Handle<Image>>,\n}"),
            "{text}"
        );
        assert!(
            text.contains("pub struct Picture { unused: u8 }\nimpl Asset for Picture {}"),
            "{text}"
        );
        assert!(
            text.contains("pub struct Image { unused: u8 }\nimpl Asset for Image {}"),
            "{text}"
        );
        assert!(
            text.contains("/// What a unit is doing.\n#[derive(Debug)]\npub enum Mode {\n    Idle,\n    Walk(f32),\n    Jump { height: f32, at: Option<Vec2> },\n}"),
            "{text}"
        );
        assert!(
            text.contains("pub struct Plan {\n    pub mode: Mode,\n    pub next: Option<Mode>,\n}"),
            "{text}"
        );
        assert_eq!(text.matches("pub enum Mode").count(), 1, "{text}");
        assert!(text.contains("pub fn low(&self)"), "{text}");
        assert!(text.contains("pub const LIVES: u32 = 3;"), "{text}");
        // It checks with the prelude: an Oxeon file using them compiles.
        let full = format!(
            "fn f(h: &Health, t: &Transform) -> f32 {{ if h.low() {{ 0.0 }} else {{ h.current + t.translation.x }} }}\n{}{}{text}",
            oxeon_types::prelude::core_prelude(),
            oxeon_types::prelude::bevy_prelude()
        );
        let parse = oxeon_syntax::parse(&full);
        assert!(parse.diagnostics.is_empty(), "{:?}", parse.diagnostics);
        let res = oxeon_types::resolve(&parse.file, &full);
        let types = oxeon_types::check(&parse.file, &res);
        let errors: Vec<&str> = res
            .diagnostics
            .iter()
            .chain(&types.diagnostics)
            .filter(|d| d.severity == oxeon_diagnostics::Severity::Error)
            .map(|d| d.message.as_str())
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The errors checking `source` against the preludes and `bindings`.
    fn check_errors(source: &str, bindings: &str) -> Vec<String> {
        let full = format!(
            "{source}\n{}{}{bindings}",
            oxeon_types::prelude::core_prelude(),
            oxeon_types::prelude::bevy_prelude()
        );
        let parse = oxeon_syntax::parse(&full);
        let res = oxeon_types::resolve(&parse.file, &full);
        let types = oxeon_types::check(&parse.file, &res);
        parse
            .diagnostics
            .iter()
            .chain(&res.diagnostics)
            .chain(&types.diagnostics)
            .filter(|d| d.severity == oxeon_diagnostics::Severity::Error)
            .map(|d| format!("{}: {}", d.span.start, d.message))
            .collect()
    }

    /// A game that calls `expose_bevy_to_mods`, or exposes one of Bevy's
    /// components itself, gives editors Bevy's built-ins, declared once
    /// beside the game's own types that use them.
    #[test]
    fn a_game_giving_bevy_builtins_gets_their_declarations() {
        let declarations = oxeon_compiler::bevy_builtins::DECLARATIONS;
        let mod_source = r#"
use bevy::prelude::*;
fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
    commands.spawn((
        Sprite::from_color(Color::srgb(0.2, 0.6, 1.0), Vec2::new(40.0, 20.0)),
        Transform::from_xyz(0.0, -200.0, 0.0),
    ));
    commands.spawn((Text2d::new("Score: 0"), TextColor(Srgba::RED.into())));
}
fn steer(keys: Res<ButtonInput<KeyCode>>, mut sprites: Query<(&mut Transform, &mut Sprite)>) {
    for (mut transform, mut sprite) in &mut sprites {
        if keys.pressed(KeyCode::ArrowLeft) {
            transform.translation.x -= 10.0;
            sprite.color = Color::WHITE.with_alpha(0.5);
        }
    }
}
"#;
        // Through `expose_bevy_to_mods`, with a type of the game's whose
        // fields are Bevy's.
        let mod_path = game(
            r#"
            use bevy::prelude::*;
            #[derive(Component, Reflect)]
            #[reflect(Component)]
            struct Paddle { tint: Color, picture: Handle<Image>, at: Transform }
            fn main() {
                App::new()
                    .add_plugins(DefaultPlugins)
                    .expose_bevy_to_mods()
                    .expose_to_mods::<Paddle>()
                    .expose_to_mods::<Transform>();
            }
            "#,
        );
        let text = bindings_for(&mod_path).expect("bindings");
        assert!(text.contains(declarations), "{text}");
        assert!(
            text.contains("pub struct Paddle {\n    pub tint: Color,\n    pub picture: Handle<Image>,\n    pub at: Transform,\n}"),
            "{text}"
        );
        for once in [
            "pub struct Image ",
            "pub struct Transform ",
            "pub enum Color ",
        ] {
            assert_eq!(text.matches(once).count(), 1, "{once}: {text}");
        }
        let paddle =
            "fn tint(paddles: Query<&Paddle>) { for p in &paddles { let _c: Color = p.tint; } }";
        let errors = check_errors(&format!("{mod_source}{paddle}"), &text);
        assert!(errors.is_empty(), "{errors:?}");

        // Through exposing `Sprite` alone.
        let mod_path = game(
            r#"
            use bevy::prelude::*;
            fn main() {
                App::new().add_plugins(DefaultPlugins).expose_to_mods::<Sprite>();
            }
            "#,
        );
        let text = bindings_for(&mod_path).expect("bindings");
        assert!(text.contains(declarations), "{text}");
        let errors = check_errors(mod_source, &text);
        assert!(errors.is_empty(), "{errors:?}");

        // A game exposing only `Transform` gets it, without the others.
        let mod_path = game(
            r#"
            use bevy::prelude::*;
            fn main() { App::new().expose_to_mods::<Transform>(); }
            "#,
        );
        let text = bindings_for(&mod_path).expect("bindings");
        assert!(text.contains("pub struct Transform {"), "{text}");
        assert!(!text.contains("pub struct Sprite"), "{text}");
    }

    /// The playground's game, read from its source: every template checks
    /// cleanly against it, as it does against the bindings the game makes.
    #[test]
    fn the_playground_templates_check_against_the_games_source() {
        let templates = concat!(env!("CARGO_MANIFEST_DIR"), "/../../playground/templates");
        let bindings = bindings_for(&Path::new(templates).join("ship.ox")).expect("bindings");
        // The game's own Oxeon code, through a constant and include_str!.
        assert!(bindings.contains("pub enum Key"), "{bindings}");
        assert!(
            bindings.contains("pub fn circle(diameter: f32)"),
            "{bindings}"
        );
        for entry in std::fs::read_dir(templates).unwrap().flatten() {
            let source = std::fs::read_to_string(entry.path()).unwrap();
            let full = format!(
                "{source}\n{}{}{bindings}",
                oxeon_types::prelude::core_prelude(),
                oxeon_types::prelude::bevy_prelude()
            );
            let parse = oxeon_syntax::parse(&full);
            let res = oxeon_types::resolve(&parse.file, &full);
            let types = oxeon_types::check(&parse.file, &res);
            let errors: Vec<String> = parse
                .diagnostics
                .iter()
                .chain(&res.diagnostics)
                .chain(&types.diagnostics)
                .filter(|d| d.severity == oxeon_diagnostics::Severity::Error)
                .map(|d| format!("{}: {}", d.span.start, d.message))
                .collect();
            assert!(errors.is_empty(), "{}: {errors:?}", entry.path().display());
        }
    }
}
