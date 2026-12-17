//! Oxeon declarations for the game's types, generated from Bevy's type
//! registry. Mods are compiled together with them, so they see the game's
//! components as if they had declared them.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

use bevy_asset::{ReflectHandle, UntypedHandle};
use bevy_ecs::prelude::*;
use bevy_ecs::reflect::ReflectComponent;
use bevy_reflect::enums::{VariantInfo, VariantType};
use bevy_reflect::std_traits::ReflectDefault;
use bevy_reflect::{PartialReflect, ReflectRef, TypeInfo, TypeRegistry};

use crate::methods::{ModMethod, ret_name};

/// Field types a binding can use as they are (structs of them are declared
/// too): those with a fixed memory layout.
const PRIMITIVES: &[&str] = &[
    "f32", "f64", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "isize", "usize", "bool",
    "char",
];

/// The declarations mods are compiled with, and the types behind them.
#[derive(Resource, Default, Clone)]
pub struct OxeonBindings {
    /// Oxeon source mods are compiled with: Bevy's types, then
    /// [`OxeonBindings::declarations`].
    pub prelude: String,
    /// Oxeon declarations for the game's exposed types only, as written to
    /// the bindings file editors read (see `OxeonPlugin::bindings_file`).
    pub declarations: String,
    /// Exposed component types by their name in Oxeon.
    pub components: HashMap<String, TypeId>,
    /// Exposed message types by their name in Oxeon.
    pub messages: HashMap<String, TypeId>,
    /// Exposed event types (for mods' observers) by their name in Oxeon.
    pub events: HashMap<String, TypeId>,
    /// Asset types the exposed types hold handles to, by their name in
    /// Oxeon: what `AssetServer::load` may load.
    pub assets: HashMap<String, TypeId>,
    /// The game's methods mods may call, by their name in modules
    /// (`ButtonInput<KeyCode>::pressed`).
    pub(crate) methods: HashMap<String, Arc<ModMethod>>,
    /// Handles every mod is given (Bevy's constant handles that
    /// built-ins' defaults hold: `ImageNode`'s transparent image), by
    /// index: the declarations name each by `handles::given_id`.
    pub(crate) given: Vec<UntypedHandle>,
}

/// The types declared for mods so far, by name: structs and enums used as
/// fields (`Vec3` in `Transform`) with their type paths, and asset types.
#[derive(Clone, Default)]
struct Declared {
    types: HashMap<String, &'static str>,
    assets: HashMap<String, TypeId>,
}

/// Types the game opted in with [`crate::OxeonAppExt::expose_to_mods`].
#[derive(Resource, Default)]
pub(crate) struct ExposedTypes(pub Vec<TypeId>);

/// Message types the game opted in with
/// [`crate::OxeonAppExt::expose_message_to_mods`].
#[derive(Resource, Default)]
pub(crate) struct ExposedMessages(pub Vec<TypeId>);

/// Event types the game opted in with
/// [`crate::OxeonAppExt::expose_event_to_mods`].
#[derive(Resource, Default)]
pub(crate) struct ExposedEvents(pub Vec<TypeId>);

/// What an exposed type is for.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Data,
    Message,
    Event,
}

/// Builds bindings for `exposed` types. Returns problems with types that
/// can't be exposed (they're left out).
pub(crate) fn generate(
    registry: &TypeRegistry,
    exposed: &[TypeId],
    messages: &[TypeId],
    events: &[TypeId],
    methods: &[Arc<ModMethod>],
) -> (OxeonBindings, Vec<String>) {
    let mut bindings = OxeonBindings {
        prelude: oxeon_compiler::bevy_prelude().to_owned(),
        declarations: String::new(),
        components: HashMap::new(),
        messages: HashMap::new(),
        events: HashMap::new(),
        assets: HashMap::new(),
        methods: HashMap::new(),
        given: Vec::new(),
    };
    let mut problems = Vec::new();
    let mut declared = Declared::default();
    let kinds = exposed
        .iter()
        .map(|id| (id, Kind::Data))
        .chain(messages.iter().map(|id| (id, Kind::Message)))
        .chain(events.iter().map(|id| (id, Kind::Event)));
    for (id, kind) in kinds {
        let Some(registration) = registry.get(*id) else {
            continue;
        };
        let info = registration.type_info();
        let name = info.type_path_table().short_path().to_owned();
        if kind == Kind::Data && registration.data::<ReflectComponent>().is_none() {
            problems.push(format!(
                "`{name}` is exposed to mods but isn't reflected as a component; add `#[reflect(Component)]`"
            ));
            continue;
        }
        if matches!(info, TypeInfo::Enum(_)) {
            problems.push(format!(
                "`{name}` can't be exposed to mods yet: it's an enum (an enum can be a field of an exposed struct)"
            ));
            continue;
        }
        let mut nested = String::new();
        // A type that can't be exposed declares nothing, nested types included.
        let before = declared.clone();
        let declaration = declare(info, &mut declared, &mut nested);
        if declaration.is_err() {
            declared = before;
        }
        match declaration {
            Ok(text) => {
                let declaration = format!("{nested}/// The game's `{name}`.\n{text}");
                bindings.prelude.push_str(&declaration);
                bindings.declarations.push_str(&declaration);
                match kind {
                    Kind::Message => bindings.messages.insert(name, *id),
                    Kind::Event => bindings.events.insert(name, *id),
                    Kind::Data => bindings.components.insert(name, *id),
                };
            }
            Err(why) => problems.push(format!("`{name}` can't be exposed to mods yet: {why}")),
        }
    }
    let mut paths: Vec<&str> = declared.types.values().copied().collect();
    paths.extend(
        bindings
            .components
            .values()
            .filter_map(|id| registry.get(*id))
            .map(|r| r.type_info().type_path()),
    );
    match bevy_defaults(registry, &paths, &mut bindings.given) {
        Ok(text) => {
            bindings.prelude.push_str(&text);
            bindings.declarations.push_str(&text);
        }
        Err(why) => problems.push(why),
    }
    declare_methods(
        registry,
        methods,
        &mut declared,
        &mut bindings,
        &mut problems,
    );
    bindings.assets = declared.assets;
    (bindings, problems)
}

/// Whether `name` can name a method or an argument in Oxeon.
fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name != "_"
        && !KEYWORDS.contains(&name)
}

/// Rust's keywords, which can't name a method or an argument.
const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
    "where", "while", "abstract", "become", "box", "do", "final", "gen", "macro", "override",
    "priv", "try", "typeof", "unsized", "virtual", "yield",
];

/// `ButtonInput<KeyCode>` and `just_pressed` as `ButtonInputKeyCodeJustPressed`.
fn camel(parts: &[&str]) -> String {
    let mut out = String::new();
    for part in parts {
        for word in part.split(|c: char| !c.is_ascii_alphanumeric()) {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.extend(chars);
            }
        }
    }
    out
}

/// Declares the game's methods for mods: each resource they're on (unless
/// it's exposed already), the types their arguments use, and an `impl`
/// with each method, whose body calls the host with a struct of its
/// arguments.
fn declare_methods(
    registry: &TypeRegistry,
    methods: &[Arc<ModMethod>],
    declared: &mut Declared,
    bindings: &mut OxeonBindings,
    problems: &mut Vec<String>,
) {
    // A method given twice (by `expose_bevy_to_mods` and by the game):
    // the later one is used.
    let mut given: Vec<&Arc<ModMethod>> = Vec::new();
    for m in methods {
        if let Some(i) = given.iter().position(|g| g.full_name() == m.full_name()) {
            problems.push(format!(
                "`{}` is given to mods twice; they call the one given last",
                m.full_name()
            ));
            given.remove(i);
        }
        given.push(m);
    }
    // By resource, in the order the game gave them.
    let mut receivers: Vec<(&str, Vec<&Arc<ModMethod>>)> = Vec::new();
    for m in given {
        match receivers.iter_mut().find(|(r, _)| *r == m.receiver) {
            Some((_, ms)) => ms.push(m),
            None => receivers.push((&m.receiver, vec![m])),
        }
    }
    // Generic resources' types (`ButtonInput<T>`), declared once.
    let mut generic_bases: HashMap<String, &'static str> = HashMap::new();
    for (receiver, ms) in receivers {
        let mut nested = String::new();
        let before = declared.clone();
        let declaration = (|| -> Result<String, String> {
            let info = ms[0].receiver_info;
            let mut text = String::new();
            if !bindings.components.contains_key(receiver) {
                let table = info.type_path_table();
                let ident = table.ident().ok_or("it has no name")?;
                // (`Time` and `AssetServer` are the library's, with theirs.)
                let library = oxeon_compiler::bevy_prelude();
                if library.contains(&format!("pub struct {ident} "))
                    || library.contains(&format!("pub struct {ident}<"))
                    || library.contains(&format!("pub struct {ident};"))
                {
                    return Err(format!("mods' library declares `{ident}` itself"));
                }
                let generics: Vec<_> = info.generics().iter().collect();
                if generics.is_empty() {
                    if declared.types.contains_key(ident) || declared.assets.contains_key(ident) {
                        return Err("it has the same name as another type mods see".to_owned());
                    }
                    declared.types.insert(ident.to_owned(), info.type_path());
                    text.push_str(&format!(
                        "/// The game's resource `{ident}`: mods call its methods.\npub struct {ident} {{ unused: u8 }}\n"
                    ));
                } else {
                    // Its arguments' names, as mods name them.
                    let mut args = Vec::new();
                    let mut params = Vec::new();
                    for g in &generics {
                        let bevy_reflect::GenericInfo::Type(t) = g else {
                            return Err("it has a constant parameter".to_owned());
                        };
                        let arg = registry.get_type_info(t.ty().id()).ok_or_else(|| {
                            format!("its type argument `{}` isn't registered", t.ty().path())
                        })?;
                        args.push(field_ty(arg.type_path(), Some(arg), declared, &mut nested)?);
                        params.push(t.name().to_string());
                    }
                    let base = table.module_path().unwrap_or_default();
                    match generic_bases.get(ident) {
                        Some(b) if *b == base => {}
                        Some(_) => return Err(format!("another `{ident}` has methods for mods")),
                        None => {
                            if declared.types.contains_key(ident) {
                                return Err(
                                    "it has the same name as another type mods see".to_owned()
                                );
                            }
                            generic_bases.insert(ident.to_owned(), base);
                            let markers: Vec<String> = params
                                .iter()
                                .map(|p| format!("core::marker::PhantomData<{p}>"))
                                .collect();
                            text.push_str(&format!(
                                "/// The game's resource `{ident}`: mods call its methods.\npub struct {ident}<{}>({});\n",
                                params.join(", "),
                                markers.join(", ")
                            ));
                        }
                    }
                    let named = format!("{ident}<{}>", args.join(", "));
                    if named != receiver {
                        return Err(format!("mods would name it `{named}`"));
                    }
                }
            }
            let mut fns = String::new();
            for m in &ms {
                let full = m.full_name();
                let declared_fn = (|| -> Result<(String, String), String> {
                    if !is_ident(&m.name) {
                        return Err("its name isn't an Oxeon name".to_owned());
                    }
                    let ret = ret_name(m.ret).ok_or_else(|| {
                        format!(
                            "it returns `{}`: methods give back only numbers, `bool`, `char` and `()` yet",
                            m.ret.type_path()
                        )
                    })?;
                    let mut params = Vec::new();
                    for (name, info) in &m.params {
                        if !is_ident(name) {
                            return Err(format!("its argument name `{name}` isn't an Oxeon name"));
                        }
                        let ty = field_ty(info.type_path(), Some(info), declared, &mut nested)?;
                        params.push((name.as_str(), ty));
                    }
                    let ret = if ret == "()" {
                        String::new()
                    } else {
                        format!(" -> {ret}")
                    };
                    let signature: Vec<String> =
                        params.iter().map(|(n, t)| format!(", {n}: {t}")).collect();
                    let (args_decl, args) = if params.is_empty() {
                        (String::new(), "()".to_owned())
                    } else {
                        let args_ty = camel(&[receiver, &m.name, "args"]);
                        let fields: String = params
                            .iter()
                            .map(|(n, t)| format!("    pub {n}: {t},\n"))
                            .collect();
                        let names: Vec<&str> = params.iter().map(|(n, _)| *n).collect();
                        (
                            format!("#[doc(hidden)]\npub struct {args_ty} {{\n{fields}}}\n"),
                            format!("{args_ty} {{ {} }}", names.join(", ")),
                        )
                    };
                    Ok((
                        args_decl,
                        format!(
                            "    /// The game's `{full}`.\n    pub fn {}(&self{}){ret} {{\n        HostTable.call(\"{full}\", &{args})\n    }}\n",
                            m.name,
                            signature.concat()
                        ),
                    ))
                })();
                match declared_fn {
                    Ok((args_decl, f)) => {
                        nested.push_str(&args_decl);
                        fns.push_str(&f);
                        bindings.methods.insert(full, Arc::clone(m));
                    }
                    Err(why) => {
                        problems.push(format!("`{full}` can't be given to mods yet: {why}"))
                    }
                }
            }
            if !fns.is_empty() {
                text.push_str(&format!("impl {receiver} {{\n{fns}}}\n"));
            }
            Ok(text)
        })();
        match declaration {
            Ok(text) => {
                let text = format!("{nested}{text}");
                bindings.prelude.push_str(&text);
                bindings.declarations.push_str(&text);
            }
            Err(why) => {
                *declared = before;
                for m in ms {
                    bindings.methods.remove(&m.full_name());
                }
                problems.push(format!(
                    "`{receiver}`'s methods can't be given to mods yet: {why}"
                ));
            }
        }
    }
}

/// The Oxeon declaration of an exposed type: a struct whose fields are
/// numbers, `bool`, `char`, `String`s, structs and enums of those, and
/// `Option`s and `Vec`s of any of them, or an enum like that. The structs and enums its fields use
/// are declared in `nested` (each once).
fn declare(
    info: &'static TypeInfo,
    declared: &mut Declared,
    nested: &mut String,
) -> Result<String, String> {
    let name = info.type_path_table().short_path();
    let mut field_ty = |type_path: &str, info: Option<&'static TypeInfo>| {
        field_ty(type_path, info, declared, nested)
    };
    // Bevy's types derive what they do in Rust; mods can log every type of
    // the game's.
    let (derive, extras, hidden, vis) = match builtin(info.type_path()) {
        Some(b) => (
            format!("#[derive({})]\n", b.derives),
            b.methods,
            b.hidden,
            if b.private { "" } else { "pub " },
        ),
        None => ("#[derive(Debug)]\n".to_owned(), "", &[][..], "pub "),
    };
    let declaration = match info {
        TypeInfo::Struct(s) if s.field_len() == 0 => Ok(format!("pub struct {name};\n")),
        TypeInfo::Struct(s) => s
            .iter()
            .filter(|f| !hidden.contains(&f.name()))
            .map(|f| {
                field_ty(f.type_path(), f.type_info())
                    .map(|ty| format!("    {vis}{}: {ty},\n", f.name()))
            })
            .collect::<Result<String, String>>()
            .map(|fields| format!("pub struct {name} {{\n{fields}}}\n")),
        TypeInfo::TupleStruct(s) => s
            .iter()
            .map(|f| field_ty(f.type_path(), f.type_info()).map(|ty| format!("{vis}{ty}")))
            .collect::<Result<Vec<String>, String>>()
            .map(|fields| format!("pub struct {name}({});\n", fields.join(", "))),
        TypeInfo::Enum(e) => e
            .iter()
            .filter(|v| !hidden.contains(&v.name()))
            .map(|v| match v {
                VariantInfo::Unit(v) => Ok(format!("    {},\n", v.name())),
                VariantInfo::Tuple(v) => v
                    .iter()
                    .map(|f| field_ty(f.type_path(), f.type_info()))
                    .collect::<Result<Vec<String>, String>>()
                    .map(|fields| format!("    {}({}),\n", v.name(), fields.join(", "))),
                VariantInfo::Struct(v) => v
                    .iter()
                    .map(|f| {
                        field_ty(f.type_path(), f.type_info())
                            .map(|ty| format!("{}: {ty}", f.name()))
                    })
                    .collect::<Result<Vec<String>, String>>()
                    .map(|fields| format!("    {} {{ {} }},\n", v.name(), fields.join(", "))),
            })
            .collect::<Result<String, String>>()
            .map(|variants| format!("pub enum {name} {{\n{variants}}}\n")),
        _ => Err("it isn't a struct or an enum".to_owned()),
    }?;
    Ok(format!("{derive}{declaration}{extras}"))
}

/// A field's type in Oxeon, declaring the structs and enums it uses (into
/// `nested`, each once).
fn field_ty(
    type_path: &str,
    info: Option<&'static TypeInfo>,
    declared: &mut Declared,
    nested: &mut String,
) -> Result<String, String> {
    if let Ok(p) = primitive(type_path) {
        return Ok(p.to_owned());
    }
    let unsupported = || {
        format!(
            "its field of type `{type_path}` isn't a number, `bool`, `char`, `String`, a `Handle`, or a struct, enum, `Option` or `Vec` of those"
        )
    };
    // (`SmolStr`, Bevy's font names, crosses as a `String`.)
    if type_path == "alloc::string::String" || type_path == SMOL_STR {
        return Ok("String".to_owned());
    }
    // (Its bits; a mod's new entities are resolved when commands apply.)
    if type_path == "bevy_ecs::entity::Entity" {
        return Ok("Entity".to_owned());
    }
    // (`NonZero` integers cross as their integer, a zero refused.)
    if let Some(int) = non_zero(type_path) {
        return Ok(int.to_owned());
    }
    // `Vec<T>`, of a type that crosses (and `SmallVec`, Bevy's grid
    // tracks', as a `Vec`).
    if let Some(TypeInfo::List(list)) = info
        && matches!(
            (
                list.type_path_table().module_path(),
                list.type_path_table().ident()
            ),
            (Some("alloc::vec"), Some("Vec")) | (Some("smallvec"), Some("SmallVec"))
        )
    {
        let item = list.item_ty();
        let inner = field_ty(item.path(), list.item_info(), declared, nested)?;
        return Ok(format!("Vec<{inner}>"));
    }
    // `Option<T>`, of a type that crosses.
    if let Some(TypeInfo::Enum(e)) = info
        && e.type_path_table().module_path() == Some("core::option")
        && e.type_path_table().ident() == Some("Option")
    {
        let Some(VariantInfo::Tuple(some)) = e.variant("Some") else {
            return Err(unsupported());
        };
        let inner = some.field_at(0).ok_or_else(unsupported)?;
        let inner = field_ty(inner.type_path(), inner.type_info(), declared, nested)?;
        return Ok(format!("Option<{inner}>"));
    }
    // `Handle<A>`: the asset type `A` is declared (once) for mods.
    if let Some(TypeInfo::Enum(e)) = info
        && e.type_path_table().module_path() == Some("bevy_asset::handle")
        && e.type_path_table().ident() == Some("Handle")
    {
        let asset = e.generics().get_named("A").ok_or_else(unsupported)?.ty();
        let short = asset.short_path().to_owned();
        if let Some(id) = declared.assets.get(&short) {
            if *id != asset.id() {
                return Err(format!(
                    "its field of type `{type_path}` holds an asset type with the same name as another one"
                ));
            }
        } else if let Some(path) = declared.types.get(&short) {
            return Err(format!(
                "its field of type `{type_path}` holds an asset type with the same name as `{path}`"
            ));
        } else {
            declared.assets.insert(short.clone(), asset.id());
            nested.push_str(&format!(
                "/// The game's asset type `{short}`: mods hold handles to it.\npub struct {short} {{ unused: u8 }}\nimpl Asset for {short} {{}}\n"
            ));
        }
        return Ok(format!("Handle<{short}>"));
    }
    let Some(info @ (TypeInfo::Struct(_) | TypeInfo::TupleStruct(_) | TypeInfo::Enum(_))) = info
    else {
        return Err(unsupported());
    };
    if info.generics().iter().next().is_some() {
        return Err(format!("its field of type `{type_path}` is generic"));
    }
    let short = info.type_path_table().short_path().to_owned();
    // Bevy's math types are in the prelude, with their methods.
    if PRELUDE_TYPES.contains(&info.type_path()) {
        return Ok(short);
    }
    if declared.assets.contains_key(&short) {
        return Err(format!(
            "its field of type `{type_path}` has the same name as an asset type"
        ));
    }
    match declared.types.get(&short) {
        Some(path) if *path == info.type_path() => {}
        Some(path) => {
            return Err(format!(
                "its field of type `{type_path}` has the same name as `{path}`, which is exposed too"
            ));
        }
        None => {
            declared.types.insert(short.clone(), info.type_path());
            let text = declare(info, declared, nested)?;
            nested.push_str(&format!("/// The game's `{short}`.\n{text}"));
        }
    }
    Ok(short)
}

/// `SmolStr`'s type path: Bevy's short strings (font names), which mods
/// hold as `String`s.
pub(crate) const SMOL_STR: &str = "smol_str::SmolStr";

/// Bevy's math types, which the prelude declares with glam's methods.
const PRELUDE_TYPES: &[&str] = &["glam::Vec2", "glam::Vec3", "glam::Vec4", "glam::Quat"];

/// One of Bevy's types, as mods see it: the traits it derives in Rust, and
/// its constructors and methods (Oxeon source in the library).
struct Builtin {
    path: &'static str,
    derives: &'static str,
    methods: &'static str,
    /// Fields mods don't see (their types can't cross yet). A value a mod
    /// builds gets Bevy's default for them: the type reflects `Default`, so
    /// `FromReflect` starts from it. For an enum, variants mods don't see:
    /// a game's value of one fails the call it would cross into.
    hidden: &'static [&'static str],
    /// Whether its fields are private, as Bevy's are (`Children`'s): mods
    /// read them through its methods, and can't build one with others.
    private: bool,
    /// Whether its `impl Default` is generated from Bevy's own default
    /// value (`ReflectDefault`), field by field, so the two can't differ.
    bevy_default: bool,
}

/// Bevy's types mods use (what `expose_bevy_to_mods` exposes, and the
/// types their fields and methods use), by type path. The game's own types
/// derive `Debug` only: their derives can't be read from the registry.
const BUILTINS: &[Builtin] = {
    use oxeon_compiler::bevy_builtins as lib;
    const fn b(path: &'static str, derives: &'static str, methods: &'static str) -> Builtin {
        Builtin {
            path,
            derives,
            methods,
            hidden: &[],
            private: false,
            bevy_default: false,
        }
    }
    /// Bevy UI's types: `Default` as Bevy's value.
    const fn ui(path: &'static str, derives: &'static str, methods: &'static str) -> Builtin {
        Builtin {
            path,
            derives,
            methods,
            hidden: &[],
            private: false,
            bevy_default: true,
        }
    }
    const UI: &str = "Clone, Copy, Debug, PartialEq";
    const EQ: &str = "Clone, Copy, Debug, PartialEq, Eq";
    const COLOR: &str = "Clone, Copy, Debug, PartialEq";
    &[
        b(
            "bevy_transform::components::transform::Transform",
            "Clone, Copy, Debug, PartialEq",
            oxeon_compiler::TRANSFORM_METHODS,
        ),
        b("bevy_color::color::Color", COLOR, lib::COLOR),
        b("bevy_color::srgba::Srgba", COLOR, ""),
        b("bevy_color::linear_rgba::LinearRgba", COLOR, ""),
        b("bevy_color::hsla::Hsla", COLOR, ""),
        b("bevy_color::hsva::Hsva", COLOR, ""),
        b("bevy_color::hwba::Hwba", COLOR, ""),
        b("bevy_color::laba::Laba", COLOR, ""),
        b("bevy_color::lcha::Lcha", COLOR, ""),
        b("bevy_color::oklaba::Oklaba", COLOR, ""),
        b("bevy_color::oklcha::Oklcha", COLOR, ""),
        b("bevy_color::xyza::Xyza", COLOR, ""),
        b("bevy_color::okhsla::Okhsla", COLOR, ""),
        b("bevy_color::okhsva::Okhsva", COLOR, ""),
        b("bevy_color::okhwba::Okhwba", COLOR, ""),
        b(
            "bevy_sprite::sprite::Sprite",
            "Clone, Debug, Default, PartialEq",
            lib::SPRITE,
        ),
        b(
            "bevy_sprite::sprite::SpriteImageMode",
            "Clone, Debug, PartialEq",
            "",
        ),
        b(
            "bevy_sprite::sprite::SpriteAlphaMode",
            "Clone, Copy, Debug, PartialEq",
            "",
        ),
        b(
            "bevy_sprite::sprite::SpriteScalingMode",
            "Clone, Copy, Debug, PartialEq",
            "",
        ),
        b(
            "bevy_sprite::texture_slice::slicer::TextureSlicer",
            "Clone, Debug, PartialEq",
            "",
        ),
        b(
            "bevy_sprite::texture_slice::slicer::SliceScaleMode",
            "Clone, Copy, Debug, PartialEq",
            "",
        ),
        b(
            "bevy_sprite::texture_slice::border_rect::BorderRect",
            "Clone, Copy, Debug, Default, PartialEq",
            "",
        ),
        b(
            "bevy_image::texture_atlas::TextureAtlas",
            "Clone, Debug, Default, PartialEq, Eq",
            "",
        ),
        b(
            "bevy_math::rects::rect::Rect",
            "Clone, Copy, Debug, Default, PartialEq",
            "",
        ),
        b(
            "bevy_sprite::text2d::Text2d",
            "Clone, Debug, Default",
            lib::TEXT2D,
        ),
        b(
            "bevy_text::text::TextColor",
            "Clone, Copy, Debug, PartialEq",
            lib::TEXT_COLOR,
        ),
        b("bevy_camera::components::Camera2d", "Clone, Default", ""),
        // Bevy UI: `Node`, `Text`, the colors, and the types their fields
        // use.
        ui("bevy_ui::ui_node::Node", "Clone, Debug, PartialEq", ""),
        ui("bevy_ui::ui_node::Display", EQ, ""),
        ui("bevy_ui::ui_node::BoxSizing", EQ, ""),
        ui("bevy_ui::ui_node::PositionType", EQ, ""),
        ui("bevy_ui::ui_node::Overflow", EQ, ""),
        ui("bevy_ui::ui_node::OverflowAxis", EQ, ""),
        ui("bevy_ui::ui_node::OverflowClipMargin", UI, ""),
        ui("bevy_ui::ui_node::VisualBox", EQ, ""),
        ui("bevy_ui::ui_node::AlignItems", EQ, ""),
        ui("bevy_ui::ui_node::JustifyItems", EQ, ""),
        ui("bevy_ui::ui_node::AlignSelf", EQ, ""),
        ui("bevy_ui::ui_node::JustifySelf", EQ, ""),
        ui("bevy_ui::ui_node::AlignContent", EQ, ""),
        ui("bevy_ui::ui_node::JustifyContent", EQ, ""),
        ui("bevy_ui::ui_node::InlineDirection", EQ, ""),
        ui("bevy_ui::ui_node::FlexDirection", EQ, ""),
        ui("bevy_ui::ui_node::FlexWrap", EQ, ""),
        ui("bevy_ui::ui_node::GridAutoFlow", EQ, ""),
        // (The grid's types keep their fields private, as Bevy does: mods
        // build them with Bevy's constructors.)
        Builtin {
            private: true,
            ..ui("bevy_ui::ui_node::GridTrack", UI, lib::GRID_TRACK)
        },
        Builtin {
            private: true,
            ..ui(
                "bevy_ui::ui_node::RepeatedGridTrack",
                "Clone, Debug, PartialEq",
                lib::REPEATED_GRID_TRACK,
            )
        },
        Builtin {
            private: true,
            ..ui("bevy_ui::ui_node::GridPlacement", EQ, lib::GRID_PLACEMENT)
        },
        ui("bevy_ui::ui_node::GridTrackRepetition", UI, ""),
        ui("bevy_ui::ui_node::MinTrackSizingFunction", UI, ""),
        ui("bevy_ui::ui_node::MaxTrackSizingFunction", UI, ""),
        ui("bevy_ui::ui_node::BorderRadius", UI, lib::BORDER_RADIUS),
        // (`PartialEq` by hand, as Bevy's: zero lengths are equal.)
        ui("bevy_ui::geometry::Val", "Clone, Copy, Debug", lib::VAL),
        ui("bevy_ui::geometry::UiRect", UI, lib::UI_RECT),
        ui(
            "bevy_ui::geometry::CornerRadius",
            "Clone, Copy, Debug",
            lib::CORNER_RADIUS,
        ),
        ui(
            "bevy_ui::ui_node::BackgroundColor",
            UI,
            lib::BACKGROUND_COLOR,
        ),
        ui("bevy_ui::ui_node::BorderColor", UI, lib::BORDER_COLOR),
        b(
            "bevy_ui::widget::text::Text",
            "Clone, Debug, Default, PartialEq",
            lib::TEXT,
        ),
        b(
            "bevy_ecs::hierarchy::ChildOf",
            "Clone, Debug, PartialEq, Eq",
            lib::CHILD_OF,
        ),
        // (Its entities private, as in Bevy: they change with `ChildOf`s.
        // `ChildOf`'s methods give it `children!`'s `Children::spawn`.)
        Builtin {
            private: true,
            ..ui("bevy_ecs::hierarchy::Children", "Debug, PartialEq, Eq", "")
        },
        // `TextFont`: its font (a handle, family names or a generic
        // family), size and weight (the rest hidden: Bevy's defaults).
        Builtin {
            hidden: &[
                "width",
                "style",
                "font_smoothing",
                "font_features",
                "font_variations",
            ],
            ..ui(
                "bevy_text::text::TextFont",
                "Clone, Debug, PartialEq",
                lib::TEXT_FONT,
            )
        },
        // (Neither reflects `Default`: theirs are in the library. `List`
        // holds `FontSource`s: layouts the host walks can't contain
        // themselves, so mods don't see it.)
        Builtin {
            hidden: &["List"],
            ..b(
                "bevy_text::text::FontSource",
                "Clone, Debug, PartialEq",
                lib::FONT_SOURCE,
            )
        },
        b(
            "bevy_text::text::GenericFontFamily",
            "Clone, Copy, Debug, PartialEq, Eq, Hash",
            "",
        ),
        // `ImageNode`: its default image is Bevy UI's transparent one, a
        // handle every mod is given (`OxeonBindings::given`).
        ui(
            "bevy_ui::widget::image::ImageNode",
            "Clone, Debug",
            lib::IMAGE_NODE,
        ),
        ui(
            "bevy_ui::widget::image::NodeImageMode",
            "Clone, Debug, PartialEq",
            "",
        ),
        // (`PartialEq` by hand, as Bevy's; `FontWeight`'s constants and
        // `Default` with it.)
        b(
            "bevy_text::text::FontSize",
            "Clone, Copy, Debug",
            lib::FONT_SIZE,
        ),
        b(
            "bevy_text::text::FontWeight",
            "Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash",
            "",
        ),
        // (Without the `ui` feature these two rows are never read: only
        // registered types are declared to mods, and `expose_bevy_to_mods`
        // registers them only with it.)
        b(
            "bevy_ui_widgets::button::Button",
            "Clone, Copy, Debug, Default",
            "",
        ),
        b(
            "bevy_ui_widgets::Activate",
            "Clone, Copy, Debug, PartialEq",
            "",
        ),
        b(
            "bevy_input::keyboard::KeyCode",
            "Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash",
            "",
        ),
        b(
            "bevy_input::keyboard::NativeKeyCode",
            "Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash",
            "",
        ),
        b(
            "bevy_input::mouse::MouseButton",
            "Clone, Copy, Debug, PartialEq, Eq, Hash",
            "",
        ),
    ]
};

/// The components `expose_bevy_to_mods` exposes, when the game has them
/// (Bevy's plugins register them), in this order.
pub(crate) const BEVY_COMPONENTS: &[&str] = &[
    "bevy_transform::components::transform::Transform",
    "bevy_sprite::sprite::Sprite",
    "bevy_camera::components::Camera2d",
    "bevy_sprite::text2d::Text2d",
    "bevy_text::text::TextColor",
    "bevy_ui::ui_node::Node",
    "bevy_ui::widget::text::Text",
    "bevy_ui::ui_node::BackgroundColor",
    "bevy_ui::ui_node::BorderColor",
    "bevy_ecs::hierarchy::ChildOf",
    "bevy_ecs::hierarchy::Children",
    "bevy_text::text::TextFont",
    "bevy_ui::widget::image::ImageNode",
    "bevy_ui_widgets::button::Button",
];

/// Of [`BEVY_COMPONENTS`], those that aren't Bevy UI's:
/// `expose_bevy_ui_to_mods` leaves them out.
const BEVY_WORLD_COMPONENTS: &[&str] = &[
    "bevy_transform::components::transform::Transform",
    "bevy_sprite::sprite::Sprite",
    "bevy_camera::components::Camera2d",
    "bevy_sprite::text2d::Text2d",
];

/// Set by [`crate::OxeonAppExt::expose_bevy_to_mods`] (`world`) and
/// [`crate::OxeonAppExt::expose_bevy_ui_to_mods`] (not `world`: Bevy UI's
/// components alone, see [`BEVY_WORLD_COMPONENTS`]).
#[derive(Resource)]
pub(crate) struct ExposeBevy {
    pub(crate) world: bool,
}

/// `exposed` with Bevy's components the registry has put first (each
/// once), as `expose_bevy_to_mods` exposes them (`world`), or
/// `expose_bevy_ui_to_mods`.
pub(crate) fn with_bevy_components(
    registry: &TypeRegistry,
    exposed: Vec<TypeId>,
    world: bool,
) -> Vec<TypeId> {
    let mut out: Vec<TypeId> = BEVY_COMPONENTS
        .iter()
        .filter(|path| world || !BEVY_WORLD_COMPONENTS.contains(path))
        .filter_map(|path| registry.get_with_type_path(path))
        .map(|r| r.type_id())
        .collect();
    for id in exposed {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// `impl Default` for each of `declared` (type paths) that's a built-in
/// with Bevy's default: Bevy's own value (`ReflectDefault`), written out
/// field by field.
fn bevy_defaults(
    registry: &TypeRegistry,
    declared: &[&str],
    given: &mut Vec<UntypedHandle>,
) -> Result<String, String> {
    let mut cx = Written { registry, given };
    let mut out = String::new();
    for b in BUILTINS.iter().filter(|b| b.bevy_default) {
        if !declared.contains(&b.path) {
            continue;
        }
        let registration = registry
            .get_with_type_path(b.path)
            .ok_or_else(|| format!("`{}` isn't registered", b.path))?;
        let default = registration
            .data::<ReflectDefault>()
            .ok_or_else(|| format!("`{}` doesn't reflect `Default`", b.path))?
            .default();
        let name = registration.type_info().type_path_table().short_path();
        let value = expression(default.as_partial_reflect(), &mut cx)
            .map_err(|e| format!("`{name}`'s default: {e}"))?;
        out.push_str(&format!(
            "impl Default for {name} {{\n    /// Bevy's default.\n    fn default() -> {name} {{ {value} }}\n}}\n"
        ));
    }
    Ok(out)
}

/// What writing values out needs: the registry (handles' `ReflectHandle`),
/// and the handles every mod is given, which a value's handles join.
struct Written<'a> {
    registry: &'a TypeRegistry,
    given: &'a mut Vec<UntypedHandle>,
}

/// A value as an Oxeon expression (of its declared fields: a built-in's
/// hidden ones are left out). A handle other than the default one is one
/// every mod is given (`cx.given`).
fn expression(v: &dyn PartialReflect, cx: &mut Written<'_>) -> Result<String, String> {
    if let Some(x) = v.try_downcast_ref::<f32>() {
        return Ok(float(f64::from(*x), "f32", format!("{x:?}")));
    }
    if let Some(x) = v.try_downcast_ref::<f64>() {
        return Ok(float(*x, "f64", format!("{x:?}")));
    }
    if let Some(x) = v.try_downcast_ref::<String>() {
        return Ok(format!("String::from({x:?})"));
    }
    if let Some(x) = v.try_downcast_ref::<smol_str::SmolStr>() {
        return Ok(format!("String::from({:?})", x.as_str()));
    }
    let info = v
        .get_represented_type_info()
        .ok_or("a value has no type information")?;
    if let Some(handle) = v.try_as_reflect().and_then(|v| {
        cx.registry
            .get_type_data::<ReflectHandle>(v.reflect_type_info().type_id())?
            .downcast_handle_untyped(v.as_any())
    }) {
        if handle == UntypedHandle::default_for_type(handle.type_id()) {
            return Ok("Handle::default()".to_owned());
        }
        let index = match cx.given.iter().position(|h| *h == handle) {
            Some(i) => i,
            None => {
                cx.given.push(handle);
                cx.given.len() - 1
            }
        };
        return Ok(format!(
            "Handle::__given({})",
            crate::handles::given_id(index)
        ));
    }
    if info.type_path_table().module_path() == Some("bevy_asset::handle") {
        return Err(format!("`{}` isn't registered", info.type_path()));
    }
    if PRIMITIVES.contains(&info.type_path()) || non_zero(info.type_path()).is_some() {
        return Ok(format!("{v:?}"));
    }
    let name = info.type_path_table().short_path();
    let fields = |values: &mut dyn Iterator<Item = &dyn PartialReflect>, cx: &mut Written<'_>| {
        values
            .map(|v| expression(v, cx))
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(match v.reflect_ref() {
        ReflectRef::Struct(s) => {
            let hidden = builtin(info.type_path()).map_or(&[][..], |b| b.hidden);
            let mut out = Vec::new();
            for i in 0..s.field_len() {
                let field = s.name_at(i).expect("in range");
                if !hidden.contains(&field) {
                    out.push(format!(
                        "{field}: {}",
                        expression(s.field_at(i).expect("in range"), cx)?
                    ));
                }
            }
            if out.is_empty() {
                name.to_owned()
            } else {
                format!("{name} {{ {} }}", out.join(", "))
            }
        }
        ReflectRef::TupleStruct(t) => {
            format!("{name}({})", fields(&mut t.iter_fields(), cx)?.join(", "))
        }
        ReflectRef::Enum(e) => {
            let variant = e.variant_name();
            let prefix = if info.type_path_table().module_path() == Some("core::option") {
                String::new()
            } else {
                format!("{name}::")
            };
            match e.variant_type() {
                VariantType::Unit => format!("{prefix}{variant}"),
                VariantType::Tuple => format!(
                    "{prefix}{variant}({})",
                    fields(&mut e.iter_fields().map(|f| f.value()), cx)?.join(", ")
                ),
                VariantType::Struct => {
                    let out = e
                        .iter_fields()
                        .map(|f| {
                            Ok(format!(
                                "{}: {}",
                                f.name().unwrap_or_default(),
                                expression(f.value(), cx)?
                            ))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    format!("{prefix}{variant} {{ {} }}", out.join(", "))
                }
            }
        }
        ReflectRef::List(l) if l.is_empty() => "Vec::new()".to_owned(),
        ReflectRef::List(l) => format!("vec![{}]", fields(&mut l.iter(), cx)?.join(", ")),
        _ => return Err(format!("a `{}` can't be written out", info.type_path())),
    })
}

/// A float as an Oxeon expression (`f32::INFINITY` for an infinity).
fn float(x: f64, ty: &str, debug: String) -> String {
    if x.is_nan() {
        format!("{ty}::NAN")
    } else if x == f64::INFINITY {
        format!("{ty}::INFINITY")
    } else if x == f64::NEG_INFINITY {
        format!("{ty}::NEG_INFINITY")
    } else {
        debug
    }
}

/// The integer type a `core::num::NonZero` integer crosses as.
pub(crate) fn non_zero(type_path: &str) -> Option<&'static str> {
    Some(match type_path {
        "core::num::NonZeroU8" => "u8",
        "core::num::NonZeroI8" => "i8",
        "core::num::NonZeroU16" => "u16",
        "core::num::NonZeroI16" => "i16",
        "core::num::NonZeroU32" => "u32",
        "core::num::NonZeroI32" => "i32",
        "core::num::NonZeroU64" => "u64",
        "core::num::NonZeroI64" => "i64",
        _ => return None,
    })
}

fn builtin(type_path: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.path == type_path)
}

fn primitive(type_path: &str) -> Result<&str, String> {
    PRIMITIVES
        .iter()
        .find(|p| **p == type_path)
        .copied()
        .ok_or_else(|| format!("its field of type `{type_path}` isn't a number, `bool` or `char`"))
}

#[cfg(test)]
mod tests {
    use bevy_ecs::prelude::*;
    use bevy_reflect::{Reflect, TypeRegistry};

    #[derive(Reflect)]
    struct Line {
        words: Vec<String>,
    }

    #[derive(Component, Reflect)]
    #[reflect(Component)]
    struct Book {
        title: String,
        lines: Vec<Line>,
        pages: Vec<Vec<u8>>,
        note: Option<String>,
    }

    #[derive(Component, Reflect)]
    #[reflect(Component)]
    struct Queue {
        q: std::collections::VecDeque<u32>,
    }

    /// `String`s and `Vec`s are declared as they are; other collections
    /// (a `VecDeque`, which Bevy reflects as a list too) can't be exposed.
    #[test]
    fn strings_and_vecs_are_declared() {
        let mut registry = TypeRegistry::new();
        registry.register::<Book>();
        registry.register::<Queue>();
        let ids = [
            std::any::TypeId::of::<Book>(),
            std::any::TypeId::of::<Queue>(),
        ];
        let (bindings, problems) = super::generate(&registry, &ids, &[], &[], &[]);
        assert!(
            bindings.declarations.contains(
                "pub struct Book {\n    pub title: String,\n    pub lines: Vec<Line>,\n    pub pages: Vec<Vec<u8>>,\n    pub note: Option<String>,\n}"
            ),
            "{}",
            bindings.declarations
        );
        assert!(
            bindings
                .declarations
                .contains("pub struct Line {\n    pub words: Vec<String>,\n}"),
            "{}",
            bindings.declarations
        );
        assert!(!bindings.declarations.contains("Queue"));
        assert!(
            problems.len() == 1
                && problems[0].starts_with("`Queue` can't be exposed to mods yet: its field of type `alloc::collections::VecDeque<u32>`"),
            "{problems:?}"
        );
    }
}
