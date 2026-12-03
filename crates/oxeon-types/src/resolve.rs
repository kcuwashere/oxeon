//! Name resolution for a single source file.
//!
//! Builds the module tree, records every definition, and links each name
//! used in the file to the definition it refers to. Follows Rust's rules:
//! separate type and value namespaces, items visible throughout their
//! module or block, `use` imports (including globs and renames), lexical
//! scopes with shadowing for locals.
//!
//! Not resolved yet, because they need types or more input: fields and
//! methods reached with `.`, names inside macro invocations, items in
//! `mod name;` files, and names from outside the file (the game's bindings,
//! `std`, other crates). Unknown plain names are therefore *not* errors;
//! the resolver only reports problems it can be sure about.

use crate::fast::{HashMap, HashSet};

use oxeon_diagnostics::{Diagnostic, Span};
use std::borrow::Borrow;

use oxeon_syntax::ast::*;

/// Index of a definition in [`Resolution::defs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DefId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefKind {
    Module,
    Function,
    Struct,
    Enum,
    Variant,
    Trait,
    TypeAlias,
    Const,
    Static,
    Macro,
    /// A function inside an `impl` or `trait`.
    Method,
    AssocConst,
    AssocType,
    Field,
    GenericParam,
    /// A variable: function or closure parameter, `let`, `match`, `for`, ...
    Local,
    /// A function or closure parameter, including `self`.
    Param,
    /// A primitive type (`u32`, `f32`, ...) that the prelude gives methods
    /// with `impl u32 { .. }`.
    Primitive,
}

impl DefKind {
    pub fn describe(self) -> &'static str {
        match self {
            DefKind::Module => "module",
            DefKind::Function => "function",
            DefKind::Struct => "struct",
            DefKind::Enum => "enum",
            DefKind::Variant => "variant",
            DefKind::Trait => "trait",
            DefKind::TypeAlias => "type alias",
            DefKind::Const => "constant",
            DefKind::Static => "static",
            DefKind::Macro => "macro",
            DefKind::Method => "method",
            DefKind::AssocConst => "associated constant",
            DefKind::AssocType => "associated type",
            DefKind::Field => "field",
            DefKind::GenericParam => "generic parameter",
            DefKind::Local => "variable",
            DefKind::Param => "parameter",
            DefKind::Primitive => "primitive type",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Def {
    pub kind: DefKind,
    pub name: String,
    pub name_span: Span,
    /// The declaration to show for this definition, e.g. a function's
    /// signature or `let x: u32`.
    pub decl: Span,
    /// Doc comment lines, without the `///` markers.
    pub docs: Vec<String>,
    /// The item, enum or trait this belongs to, if any.
    pub parent: Option<DefId>,
    /// A `mut` binding.
    pub mutable: bool,
    /// A variable bound by a shorthand field pattern, like `x` in
    /// `Point { x }`: renaming it must keep the field name.
    pub shorthand: bool,
    /// For functions, methods, tuple structs and tuple variants: what a call
    /// takes, in order (including `self`).
    pub params: Vec<ParamInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamInfo {
    /// The whole parameter, e.g. `rate: f32`.
    pub span: Span,
    /// The parameter's name, when it's a plain binding (or `self`).
    pub name: Option<String>,
}

/// An `impl` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplInfo {
    /// The implementing type, when it's defined in this file.
    pub self_ty: Option<DefId>,
    /// The implemented trait, when it's defined in this file.
    pub trait_: Option<DefId>,
    /// The header, e.g. `impl Describe for Lantern`.
    pub span: Span,
}

/// What name completion offers at a position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// After `path::` rather than a plain name.
    pub qualified: bool,
    /// Whether the position expects a type (rather than a value).
    pub in_type_position: bool,
    pub candidates: Vec<(String, DefId)>,
}

/// A use of a name, linked to its definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub span: Span,
    pub def: DefId,
}

/// A library item the compiler relies on: the library marks it with
/// `#[lang = "name"]`, and the compiler asks for it by this, never by the
/// item's own name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LangItem {
    /// `Default`.
    Default,
    /// `std::io::Write` and `std::io::Error`.
    IoWrite,
    IoError,
    /// `Deref` and `DerefMut`.
    Deref,
    DerefMut,
    Option,
    Some,
    None,
    Result,
    Ok,
    Err,
    Vec,
    String,
    Box,
    HashMap,
    HashSet,
    Ordering,
    Formatter,
    FmtError,
    Debug,
    Display,
    Iterator,
    Range,
    RangeInclusive,
    RangeFrom,
    RangeTo,
    RangeToInclusive,
    RangeFull,
    Drop,
    DropMethod,
    DropInPlace,
    BoxFree,
    DynBoxDrop,
    HostAlloc,
    SampleBetween,
    RandomRange,
    Vec2,
    Vec3,
    Vec4,
    Quat,
    Entity,
    OrderingFromSign,
    PartialOrderingFromSign,
    SignOfOrdering,
    SignOfPartialOrdering,
    PartialOrderingHolds,
    HashMix,
    HashStr,
    App,
}

impl LangItem {
    /// Each lang item and the name the library gives it in `#[lang = ".."]`.
    pub const ALL: &[(&'static str, LangItem)] = &[
        ("default", LangItem::Default),
        ("io_write", LangItem::IoWrite),
        ("io_error", LangItem::IoError),
        ("deref", LangItem::Deref),
        ("deref_mut", LangItem::DerefMut),
        ("option", LangItem::Option),
        ("some", LangItem::Some),
        ("none", LangItem::None),
        ("result", LangItem::Result),
        ("ok", LangItem::Ok),
        ("err", LangItem::Err),
        ("vec", LangItem::Vec),
        ("string", LangItem::String),
        ("box", LangItem::Box),
        ("hash_map", LangItem::HashMap),
        ("hash_set", LangItem::HashSet),
        ("ordering", LangItem::Ordering),
        ("formatter", LangItem::Formatter),
        ("fmt_error", LangItem::FmtError),
        ("debug", LangItem::Debug),
        ("display", LangItem::Display),
        ("iterator", LangItem::Iterator),
        ("range", LangItem::Range),
        ("range_inclusive", LangItem::RangeInclusive),
        ("range_from", LangItem::RangeFrom),
        ("range_to", LangItem::RangeTo),
        ("range_to_inclusive", LangItem::RangeToInclusive),
        ("range_full", LangItem::RangeFull),
        ("drop", LangItem::Drop),
        ("drop_method", LangItem::DropMethod),
        ("drop_in_place", LangItem::DropInPlace),
        ("box_free", LangItem::BoxFree),
        ("dyn_box_drop", LangItem::DynBoxDrop),
        ("host_alloc", LangItem::HostAlloc),
        ("sample_between", LangItem::SampleBetween),
        ("random_range", LangItem::RandomRange),
        ("vec2", LangItem::Vec2),
        ("vec3", LangItem::Vec3),
        ("vec4", LangItem::Vec4),
        ("quat", LangItem::Quat),
        ("entity", LangItem::Entity),
        ("ordering_from_sign", LangItem::OrderingFromSign),
        (
            "partial_ordering_from_sign",
            LangItem::PartialOrderingFromSign,
        ),
        ("sign_of_ordering", LangItem::SignOfOrdering),
        ("sign_of_partial_ordering", LangItem::SignOfPartialOrdering),
        ("partial_ordering_holds", LangItem::PartialOrderingHolds),
        ("hash_mix", LangItem::HashMix),
        ("hash_str", LangItem::HashStr),
        ("app", LangItem::App),
    ];

    pub fn from_name(name: &str) -> Option<LangItem> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|(_, l)| *l)
    }

    pub fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, l)| *l == self)
            .map_or("?", |(n, _)| n)
    }
}

/// A function code generation emits itself: the library declares it with
/// `#[intrinsic]` and no body (`#[intrinsic] pub fn __alloc(size: usize,
/// align: usize) -> usize;`), and the compiler knows it by this, matched
/// once by the resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntrinsicFn {
    StrPtr,
    StrLen,
    DynData,
    Default,
    TypeId,
    StrFrom,
    SliceFrom,
    SliceFromMut,
    DropGlue,
    Forget,
    Hash,
    KeyEq,
    Alloc,
    Free,
    Realloc,
    Random,
    Catch,
    PanicMessage,
    Exit,
    SizeOf,
    NeedsDrop,
    AlignOf,
    ArrayBytes,
    Copy,
    Write,
    Read,
    Ref,
    Mut,
    Box,
    Reinterpret,
    Popcnt,
    Clz,
    Ctz,
    Rotl,
    Rotr,
    Sqrt,
    Fabs,
    Floor,
    Ceil,
    Trunc,
    Nearest,
    Fmin,
    Fmax,
    Copysign,
}

impl IntrinsicFn {
    /// Each intrinsic by its declaration's name, without the `__`.
    pub const ALL: &[(&str, IntrinsicFn)] = &[
        ("str_ptr", IntrinsicFn::StrPtr),
        ("str_len", IntrinsicFn::StrLen),
        ("dyn_data", IntrinsicFn::DynData),
        ("default", IntrinsicFn::Default),
        ("type_id", IntrinsicFn::TypeId),
        ("str_from", IntrinsicFn::StrFrom),
        ("slice_from", IntrinsicFn::SliceFrom),
        ("slice_from_mut", IntrinsicFn::SliceFromMut),
        ("drop_glue", IntrinsicFn::DropGlue),
        ("forget", IntrinsicFn::Forget),
        ("hash", IntrinsicFn::Hash),
        ("key_eq", IntrinsicFn::KeyEq),
        ("alloc", IntrinsicFn::Alloc),
        ("free", IntrinsicFn::Free),
        ("realloc", IntrinsicFn::Realloc),
        ("random", IntrinsicFn::Random),
        ("catch", IntrinsicFn::Catch),
        ("panic_message", IntrinsicFn::PanicMessage),
        ("exit", IntrinsicFn::Exit),
        ("size_of", IntrinsicFn::SizeOf),
        ("needs_drop", IntrinsicFn::NeedsDrop),
        ("align_of", IntrinsicFn::AlignOf),
        ("array_bytes", IntrinsicFn::ArrayBytes),
        ("copy", IntrinsicFn::Copy),
        ("write", IntrinsicFn::Write),
        ("read", IntrinsicFn::Read),
        ("ref", IntrinsicFn::Ref),
        ("mut", IntrinsicFn::Mut),
        ("box", IntrinsicFn::Box),
        ("reinterpret", IntrinsicFn::Reinterpret),
        ("popcnt", IntrinsicFn::Popcnt),
        ("clz", IntrinsicFn::Clz),
        ("ctz", IntrinsicFn::Ctz),
        ("rotl", IntrinsicFn::Rotl),
        ("rotr", IntrinsicFn::Rotr),
        ("sqrt", IntrinsicFn::Sqrt),
        ("fabs", IntrinsicFn::Fabs),
        ("floor", IntrinsicFn::Floor),
        ("ceil", IntrinsicFn::Ceil),
        ("trunc", IntrinsicFn::Trunc),
        ("nearest", IntrinsicFn::Nearest),
        ("fmin", IntrinsicFn::Fmin),
        ("fmax", IntrinsicFn::Fmax),
        ("copysign", IntrinsicFn::Copysign),
    ];

    pub fn from_name(name: &str) -> Option<IntrinsicFn> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|(_, i)| *i)
    }
}

#[derive(Debug, Default, Clone)]
pub struct Resolution {
    pub defs: Vec<Def>,
    pub references: Vec<Reference>,
    pub diagnostics: Vec<Diagnostic>,
    pub impls: Vec<ImplInfo>,
    /// Shorthand field initializers like `x` in `Point { x }`: the name is
    /// both the field and a variable.
    pub shorthand_fields: Vec<Span>,
    /// Structs and enums with `#[derive(Copy)]`: their values are copied,
    /// not moved.
    pub copy_types: std::collections::HashSet<DefId>,
    /// The structs and enums that derive `Debug`, so mods can log them.
    pub debug_types: std::collections::HashSet<DefId>,
    /// The structs that derive `Default`.
    pub default_types: std::collections::HashSet<DefId>,
    /// Each enum's `#[default]` variant (what `#[derive(Default)]` gives).
    pub default_variants: std::collections::HashMap<DefId, DefId>,
    /// The structs and enums that derive `PartialEq` (or `Eq`): `==` and
    /// `!=` compare them field by field.
    pub eq_types: std::collections::HashSet<DefId>,
    /// Types that derive `Hash`: `HashMap` keys.
    pub hash_types: std::collections::HashSet<DefId>,
    /// The structs and enums that derive `PartialOrd` (or `Ord`): `<` and
    /// friends compare them field by field, and variants in order.
    pub ord_types: std::collections::HashSet<DefId>,
    /// The structs and enums that derive `Clone` (or `Copy`): `.clone()`
    /// copies them, and clones what they hold.
    pub clone_types: std::collections::HashSet<DefId>,
    /// The structs that derive `Resource`.
    pub resource_types: std::collections::HashSet<DefId>,
    /// The structs and enums that derive `Reflect`: they have Bevy's
    /// reflection methods, which Oxeon doesn't model yet.
    pub reflect_types: std::collections::HashSet<DefId>,
    /// The library's lang items (`#[lang = ".."]`).
    pub lang_items: std::collections::HashMap<LangItem, DefId>,
    /// The library's intrinsics (`#[intrinsic]`), by their declarations.
    pub intrinsics: std::collections::HashMap<DefId, IntrinsicFn>,
    /// Functions marked `#[track_caller]`: a panic in one says where it was
    /// called from.
    pub track_caller: std::collections::HashSet<DefId>,
    /// The library's WASI imports (`#[wasi] fn __wasi_fd_write(..);`): the
    /// function each declares, by name (`fd_write`).
    pub wasi_fns: std::collections::HashMap<DefId, String>,
    /// `impl dyn Any { .. }`: the definition holding a trait object's own
    /// methods, by the trait's.
    pub dyn_owners: std::collections::HashMap<DefId, DefId>,
    /// Indexes into `references` by where each starts, and into `defs` by
    /// where each name starts, as resolved (references added afterwards,
    /// like the type checker's member uses, aren't in it).
    /// (start, index), sorted.
    uses_by_start: Vec<(u32, u32)>,
    defs_by_start: Vec<(u32, u32)>,
}

impl Resolution {
    fn index(&mut self) {
        self.uses_by_start = (self.references.iter().enumerate())
            .map(|(i, r)| (r.span.start, i as u32))
            .collect();
        self.uses_by_start.sort_unstable();
        self.defs_by_start = (self.defs.iter().enumerate())
            .map(|(i, d)| (d.name_span.start, i as u32))
            .collect();
        self.defs_by_start.sort_unstable();
    }

    /// The indexes in a sorted (start, index) list that start at `offset`.
    fn starting_at(list: &[(u32, u32)], offset: u32) -> impl Iterator<Item = u32> + '_ {
        let from = list.partition_point(|&(s, _)| s < offset);
        list[from..]
            .iter()
            .take_while(move |&&(s, _)| s == offset)
            .map(|&(_, i)| i)
    }

    /// What the name starting at `offset` refers to, as resolved: the
    /// shortest reference starting there.
    pub fn use_at(&self, offset: u32) -> Option<DefId> {
        Self::starting_at(&self.uses_by_start, offset)
            .map(|i| self.references[i as usize])
            .min_by_key(|r| (r.span.len(), self.def(r.def).kind == DefKind::Field))
            .map(|r| r.def)
    }

    /// The definition whose name is `name` at `span`.
    pub fn def_named(&self, name: &str, span: Span) -> Option<DefId> {
        Self::starting_at(&self.defs_by_start, span.start)
            .map(DefId)
            .find(|&d| self.def(d).name_span == span && self.def(d).name == name)
    }

    pub fn def(&self, id: DefId) -> &Def {
        &self.defs[id.0 as usize]
    }

    /// The `impl` blocks for a type, or implementing a trait.
    pub fn implementations(&self, def: DefId) -> Vec<Span> {
        self.impls
            .iter()
            .filter(|i| i.self_ty == Some(def) || i.trait_ == Some(def))
            .map(|i| i.span)
            .collect()
    }

    /// The definition named at `offset`: either a use of a name or a
    /// definition's own name.
    ///
    /// In shorthand like `Point { x }`, `x` names both the field and a
    /// variable; this returns the variable, as rust-analyzer does.
    pub fn def_at(&self, offset: u32) -> Option<DefId> {
        let hits = |span: Span| span.start <= offset && offset <= span.end;
        let uses = self
            .references
            .iter()
            .filter(|r| hits(r.span))
            .map(|r| (r.span, r.def));
        let declarations = self
            .defs
            .iter()
            .enumerate()
            .filter(|(_, d)| hits(d.name_span))
            .map(|(i, d)| (d.name_span, DefId(i as u32)));
        uses.chain(declarations)
            .min_by_key(|(span, def)| (span.len(), self.def(*def).kind == DefKind::Field))
            .map(|(_, def)| def)
    }

    /// Every use of `def`, in source order. Doesn't include the definition.
    pub fn references_to(&self, def: DefId) -> Vec<Span> {
        let mut spans: Vec<Span> = self
            .references
            .iter()
            .filter(|r| r.def == def)
            .map(|r| r.span)
            .collect();
        spans.sort_by_key(|s| s.start);
        spans.dedup();
        spans
    }
}

/// Resolves the names in one parsed file.
pub fn resolve(file: &SourceFile, source: &str) -> Resolution {
    run(file, source, None).0
}

/// Resolves the file and reports which names are visible for the path
/// segment at `offset`, for completion. `None` if `offset` isn't in a path.
pub fn complete_at(
    file: &SourceFile,
    source: &str,
    offset: u32,
) -> (Resolution, Option<Completion>) {
    run(file, source, Some(offset))
}

fn run(file: &SourceFile, source: &str, probe: Option<u32>) -> (Resolution, Option<Completion>) {
    let mut r = Resolver::new(source);
    r.probe = probe;
    let root = r.new_module(None, None, false);
    r.collect_items(&file.items, root);
    r.link_externs();
    r.attach_impls();
    r.check_imports();
    r.walk_items(&file.items, root);
    r.report_unused();
    collect_derives(&file.items, source, &mut r.out);
    r.out.index();
    collect_lang_items(&file.items, &mut r.out);
    collect_intrinsics(&file.items, &mut r.out);
    collect_wasi(&file.items, &mut r.out);
    collect_track_caller(&file.items, &mut r.out);
    r.out.diagnostics.sort_by_key(|d| d.span.start);
    (r.out, r.completion)
}

/// The library resolved on its own, once: programs are resolved on top of
/// a copy of it ([`resolve_on`]) instead of resolving it again each time.
/// Its definitions come first, so they're the same for every program.
#[derive(Clone)]
pub struct LibraryResolution {
    out: Resolution,
    modules: Vec<Module>,
    module_of_def: HashMap<DefId, ModId>,
    library: Option<ModId>,
    primitives: HashMap<String, DefId>,
    members: HashMap<DefId, Names>,
    ignore_unused: HashSet<DefId>,
    macro_words: HashSet<String>,
    std_modules: HashSet<ModId>,
}

impl LibraryResolution {
    /// The library's own resolution, without a program: its definitions
    /// are numbered as in every program resolved on top of it.
    pub fn resolution(&self) -> &Resolution {
        &self.out
    }
}

/// Resolves the library: `items` are its `#[oxeon_library]` module (and
/// nothing else), at the place in `source` they'll have in every program
/// resolved on top of it.
pub fn resolve_library(items: &[Item], source: &str) -> LibraryResolution {
    let mut r = Resolver::new(source);
    let root = r.new_module(None, None, false);
    r.collect_items(items, root);
    r.link_externs();
    r.attach_impls();
    r.check_imports();
    r.walk_items(items, root);
    r.report_unused();
    collect_derives(items, source, &mut r.out);
    r.out.index();
    collect_lang_items(items, &mut r.out);
    collect_intrinsics(items, &mut r.out);
    collect_wasi(items, &mut r.out);
    collect_track_caller(items, &mut r.out);
    LibraryResolution {
        out: r.out,
        modules: r.modules,
        module_of_def: r.module_of_def,
        library: r.library,
        primitives: r.primitives,
        members: r.members,
        ignore_unused: r.ignore_unused,
        macro_words: r.macro_words,
        std_modules: r.std_modules,
    }
}

/// Resolves a program's `items` on top of `library`: the same as
/// [`resolve`], except that the library's definitions come first. The
/// library's own module among `items` (if there) is skipped: it's already
/// resolved.
pub fn resolve_on(library: &LibraryResolution, items: &[Item], source: &str) -> Resolution {
    // The program's items, and the game's bindings after the library.
    let (before, after) = match items.iter().position(is_library) {
        Some(i) => (&items[..i], &items[i + 1..]),
        None => (items, &[][..]),
    };
    let mut r = Resolver::new(source);
    let lib = library.clone();
    r.first_module = lib.modules.len();
    r.first_def = lib.out.defs.len();
    r.out = lib.out;
    r.modules = lib.modules;
    r.module_of_def = lib.module_of_def;
    r.library = lib.library;
    r.primitives = lib.primitives;
    r.members = lib.members;
    r.ignore_unused = lib.ignore_unused;
    r.macro_words = lib.macro_words;
    r.std_modules = lib.std_modules;
    let root = 0;
    r.collect_items(before, root);
    r.after_library = true;
    r.collect_items(after, root);
    r.link_externs();
    r.attach_impls();
    r.check_imports();
    for part in [before, after] {
        r.walk_items(part, root);
    }
    r.report_unused();
    for part in [before, after] {
        collect_derives(part, source, &mut r.out);
    }
    r.out.index();
    for part in [before, after] {
        collect_lang_items(part, &mut r.out);
        collect_intrinsics(part, &mut r.out);
        collect_wasi(part, &mut r.out);
        collect_track_caller(part, &mut r.out);
    }
    r.out.diagnostics.sort_by_key(|d| d.span.start);
    r.out
}

/// Records the functions marked `#[track_caller]`, methods included.
fn collect_track_caller(items: &[Item], out: &mut Resolution) {
    let marked = |attrs: &[Attribute]| {
        attrs.iter().any(|a| {
            a.path
                .segments
                .last()
                .is_some_and(|s| s.ident.name == "track_caller")
        })
    };
    for item in items {
        match &item.kind {
            ItemKind::Fn(f) if marked(&item.attrs) => {
                if let Some(d) = out.def_named(&f.sig.name.name, f.sig.name.span) {
                    out.track_caller.insert(d);
                }
            }
            ItemKind::Impl(i) => {
                for a in &i.items {
                    if let AssocItemKind::Fn(f) = &a.kind
                        && marked(&a.attrs)
                        && let Some(d) = out.def_named(&f.sig.name.name, f.sig.name.span)
                    {
                        out.track_caller.insert(d);
                    }
                }
            }
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_track_caller(items, out);
                }
            }
            _ => {}
        }
    }
}

/// The `#[lang = ".."]` among an item's attributes.
fn lang_attr(attrs: &[Attribute]) -> Option<(String, Span)> {
    attrs.iter().find_map(|a| {
        let name = a.path.segments.last()?.ident.name.as_str();
        if name != "lang" {
            return None;
        }
        match &a.args {
            AttrArgs::Eq(e) => match &e.kind {
                ExprKind::Lit(l) => Some((l.text.trim_matches('"').to_owned(), a.span)),
                _ => None,
            },
            _ => None,
        }
    })
}

/// Records the library's lang items: each `#[lang = ".."]` on an item, a
/// variant or an associated function, by the definition it marks.
fn collect_lang_items(items: &[Item], out: &mut Resolution) {
    let mut found: Vec<(String, Span, &Ident)> = Vec::new();
    fn walk<'i>(items: &'i [Item], found: &mut Vec<(String, Span, &'i Ident)>) {
        for item in items {
            let name = match &item.kind {
                ItemKind::Struct(s) => Some(&s.name),
                ItemKind::Enum(e) => {
                    for v in &e.variants {
                        if let Some((l, span)) = lang_attr(&v.attrs) {
                            found.push((l, span, &v.name));
                        }
                    }
                    Some(&e.name)
                }
                ItemKind::Trait(t) => {
                    for a in &t.items {
                        if let AssocItemKind::Fn(f) = &a.kind
                            && let Some((l, span)) = lang_attr(&a.attrs)
                        {
                            found.push((l, span, &f.sig.name));
                        }
                    }
                    Some(&t.name)
                }
                ItemKind::Fn(f) => Some(&f.sig.name),
                ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        walk(items, found);
                    }
                    None
                }
                _ => None,
            };
            if let Some(name) = name
                && let Some((l, span)) = lang_attr(&item.attrs)
            {
                found.push((l, span, name));
            }
        }
    }
    walk(items, &mut found);
    // The library comes after the program, so its definitions are taken
    // first and a program that marks its own item is the one reported.
    for (lang, span, name) in found.into_iter().rev() {
        let Some(item) = LangItem::from_name(&lang) else {
            out.diagnostics.push(Diagnostic::error(
                format!("`{lang}` isn't a lang item"),
                span,
            ));
            continue;
        };
        let Some(def) = out.def_named(&name.name, name.span) else {
            continue;
        };
        if let Some(&previous) = out.lang_items.get(&item) {
            if previous != def {
                out.diagnostics.push(Diagnostic::error(
                    format!("the lang item `{lang}` is defined more than once"),
                    span,
                ));
            }
            continue;
        }
        out.lang_items.insert(item, def);
    }
}

/// Records the library's intrinsics: the functions marked `#[intrinsic]`,
/// which have no body. A free function without a body that isn't one is an
/// error, as in Rust.
fn collect_intrinsics(items: &[Item], out: &mut Resolution) {
    let mut found: Vec<(&FnItem, Option<Span>)> = Vec::new();
    fn walk<'i>(items: &'i [Item], found: &mut Vec<(&'i FnItem, Option<Span>)>) {
        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let attr = item.attrs.iter().find(|a| {
                        a.path
                            .segments
                            .last()
                            .is_some_and(|s| s.ident.name == "intrinsic")
                    });
                    // (`#[wasi]` declarations: see `collect_wasi`.)
                    let wasi = item.attrs.iter().any(|a| {
                        a.path
                            .segments
                            .last()
                            .is_some_and(|s| s.ident.name == "wasi")
                    });
                    if !wasi && (attr.is_some() || f.body.is_none()) {
                        found.push((f, attr.map(|a| a.span)));
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        walk(items, found);
                    }
                }
                _ => {}
            }
        }
    }
    walk(items, &mut found);
    // The library's, when a program is resolved on top of it.
    let mut seen: std::collections::HashSet<IntrinsicFn> =
        out.intrinsics.values().copied().collect();
    // The library comes after the program: its declarations are taken first.
    for (f, attr) in found.into_iter().rev() {
        let name = &f.sig.name;
        let Some(attr) = attr else {
            out.diagnostics.push(Diagnostic::error(
                format!("`{}` has no body", name.name),
                name.span,
            ));
            continue;
        };
        if f.body.is_some() {
            out.diagnostics.push(Diagnostic::error(
                format!("the intrinsic `{}` can't have a body", name.name),
                name.span,
            ));
            continue;
        }
        let Some(intrinsic) = IntrinsicFn::from_name(name.name.trim_start_matches("__")) else {
            out.diagnostics.push(Diagnostic::error(
                format!("`{}` isn't an intrinsic", name.name),
                attr,
            ));
            continue;
        };
        if !seen.insert(intrinsic) {
            out.diagnostics.push(Diagnostic::error(
                format!("the intrinsic `{}` is declared more than once", name.name),
                name.span,
            ));
            continue;
        }
        if let Some(def) = out.def_named(&name.name, name.span) {
            out.intrinsics.insert(def, intrinsic);
        }
    }
}

/// Records the library's WASI imports: body-less functions marked
/// `#[wasi]`, named `__wasi_<function>`.
fn collect_wasi(items: &[Item], out: &mut Resolution) {
    for item in items {
        match &item.kind {
            ItemKind::Fn(f)
                if f.body.is_none()
                    && item.attrs.iter().any(|a| {
                        a.path
                            .segments
                            .last()
                            .is_some_and(|s| s.ident.name == "wasi")
                    }) =>
            {
                let name = &f.sig.name;
                if let Some(def) = out.def_named(&name.name, name.span) {
                    let wasi = name.name.trim_start_matches("__wasi_").to_owned();
                    out.wasi_fns.insert(def, wasi);
                }
            }
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_wasi(items, out);
                }
            }
            _ => {}
        }
    }
}

impl Resolution {
    /// The library's lang item `item`, if the library has it.
    pub fn lang(&self, item: LangItem) -> Option<DefId> {
        self.lang_items.get(&item).copied()
    }

    /// The intrinsic `def` declares, if it's one.
    pub fn intrinsic(&self, def: DefId) -> Option<IntrinsicFn> {
        self.intrinsics.get(&def).copied()
    }
}

/// Records the structs and enums that derive `Copy`, `Debug`, `Default`
/// and `Resource`.
fn collect_derives(items: &[Item], source: &str, out: &mut Resolution) {
    for item in items {
        match &item.kind {
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_derives(items, source, out);
                }
            }
            // Types declared in function bodies are recorded as the
            // bodies are walked (`walk_stmt`).
            ItemKind::Fn(_) | ItemKind::Impl(_) | ItemKind::Trait(_) => {}
            _ => record_derives(item, source, out),
        }
    }
}

/// Records what a struct or enum derives.
fn record_derives(item: &Item, source: &str, out: &mut Resolution) {
    let name = match &item.kind {
        ItemKind::Struct(s) => &s.name,
        ItemKind::Enum(e) => &e.name,
        _ => return,
    };
    let derives = |name: &str| {
        item.attrs.iter().any(|a| {
            a.path
                .segments
                .last()
                .is_some_and(|s| s.ident.name == "derive")
                && source.get(a.span.range()).is_some_and(|text| {
                    text.split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|word| word == name)
                })
        })
    };
    let Some(def) = out
        .defs
        .iter()
        .position(|d| d.name_span == name.span && d.name == name.name)
        .map(|i| DefId(i as u32))
    else {
        return;
    };
    for (derive, set) in [
        ("Copy", &mut out.copy_types),
        ("Debug", &mut out.debug_types),
        ("Hash", &mut out.hash_types),
        ("Default", &mut out.default_types),
        ("Resource", &mut out.resource_types),
        ("Reflect", &mut out.reflect_types),
    ] {
        if derives(derive) {
            set.insert(def);
        }
    }
    // Each also counts for what it implies (`Copy` is `Clone`, `Eq` is
    // `PartialEq`).
    for (names, set) in [
        (&["Clone", "Copy"][..], &mut out.clone_types),
        (&["PartialEq", "Eq"][..], &mut out.eq_types),
        (&["PartialOrd", "Ord"][..], &mut out.ord_types),
    ] {
        if names.iter().any(|n| derives(n)) {
            set.insert(def);
        }
    }
    // `#[default] Idle`: the variant `Default::default()` gives.
    if let ItemKind::Enum(e) = &item.kind
        && let Some(v) = e.variants.iter().find(|v| {
            v.attrs.iter().any(|a| {
                a.path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident.name == "default")
            })
        })
        && let Some(vdef) = out
            .defs
            .iter()
            .position(|d| d.name_span == v.name.span && d.kind == DefKind::Variant)
    {
        out.default_variants.insert(def, DefId(vdef as u32));
    }
}

// ---------------------------------------------------------------------------
// Internal model
// ---------------------------------------------------------------------------

type ModId = usize;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ns {
    Type,
    Value,
    Macro,
}

#[derive(Default, Clone)]
struct Names {
    types: HashMap<String, DefId>,
    values: HashMap<String, DefId>,
    macros: HashMap<String, DefId>,
}

impl Names {
    fn get(&self, ns: Ns, name: &str) -> Option<DefId> {
        match ns {
            Ns::Type => self.types.get(name),
            Ns::Value => self.values.get(name),
            Ns::Macro => self.macros.get(name),
        }
        .copied()
    }
}

#[derive(Clone)]
struct Import {
    /// The name the import binds: last segment, or the `as` rename.
    name: String,
    global: bool,
    segments: Vec<Ident>,
    span: Span,
}

#[derive(Clone)]
struct GlobImport {
    global: bool,
    segments: Vec<Ident>,
}

#[derive(Clone)]
struct Module {
    def: Option<DefId>,
    parent: Option<ModId>,
    names: Names,
    imports: Vec<Import>,
    globs: Vec<GlobImport>,
    /// Declared as `mod name;`: its contents live in another file.
    external_file: bool,
    /// The root of the crate it's in: what `crate::` means here. The file's
    /// root module, or a dependency's (see `oxeon_compiler::sources`).
    crate_root: ModId,
    /// For a crate's root: the crates it depends on, by the names its
    /// modules use for them.
    externs: Vec<(String, ModId)>,
}

/// Where a path segment led.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Res {
    Def(DefId),
    Module(ModId),
    /// Outside this file (another crate, std, the game's bindings).
    External,
    NotFound,
}

struct PendingImpl<'a> {
    module: ModId,
    item: &'a ImplItem,
    defs: Vec<(String, Ns, DefId)>,
    header: Span,
}

/// One level of lexical scope inside a body.
#[derive(Default)]
struct Frame {
    names: Names,
    /// Items declared in a block live in an anonymous module.
    module: Option<ModId>,
    /// What `Self` means here.
    self_ty: Option<Res>,
}

struct Resolver<'a> {
    source: &'a str,
    out: Resolution,
    modules: Vec<Module>,
    module_of_def: HashMap<DefId, ModId>,
    /// Crates' dependencies from their attributes, linked once every
    /// module is known: the crate's root, the name, the module's name, and
    /// the module it's in.
    pending_externs: Vec<(ModId, String, String, ModId)>,
    /// Every crate and name the program can use is known (it's a package,
    /// loaded with `oxeon_compiler::sources`): an unknown one before this
    /// offset (the program's own code, not the prelude after it) is an
    /// error. A mod's game provides names the file can't see, so there
    /// they're allowed.
    closed_until: u32,
    /// The standard library's root (`#[oxeon_library] mod`): a crate of its
    /// own, whose root items every module sees, as Rust's prelude.
    library: Option<ModId>,
    /// The first module and definition that aren't the library's, when a
    /// program is resolved on top of it ([`resolve_on`]): the passes over
    /// every module or definition skip the library's.
    first_module: usize,
    first_def: usize,
    /// The game's items (the root's after the library: the Bevy prelude and
    /// the game's bindings), as a module of their own, which `bevy` names:
    /// `bevy::prelude::Transform`, `bevy::math::Vec3::ZERO`.
    host: Option<ModId>,
    /// Collecting the root's items after the library's module.
    after_library: bool,
    /// Collecting a game item only `bevy::` has (`#[oxeon_host_only]`):
    /// Bevy's `Result`, which a mod gets from `use bevy::prelude::*`.
    host_only: bool,
    /// Primitive types with methods, by name.
    primitives: HashMap<String, DefId>,
    /// Variants, fields and associated items of a type or trait.
    members: HashMap<DefId, Names>,
    impls: Vec<PendingImpl<'a>>,
    frames: Vec<Frame>,
    /// The module whose items are visible in the body being walked.
    current_module: ModId,
    /// How many of `impls` have been attached to their types.
    attached_impls: usize,
    /// The kind new bindings get: parameters or other locals.
    binding_kind: DefKind,
    /// Parameters of functions without a body (trait declarations).
    ignore_unused: HashSet<DefId>,
    /// Identifier-like words inside macro invocations, which aren't parsed
    /// yet: a variable named there counts as used.
    macro_words: HashSet<String>,
    /// The prelude's `std` module and those in it: Rust's paths for what the
    /// prelude has. A name they don't have is another crate's (`std::collections::HashMap`).
    std_modules: HashSet<ModId>,
    /// Completion request: the offset of the path segment being typed.
    probe: Option<u32>,
    completion: Option<Completion>,
}

/// The names of Rust's primitive types.
pub fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
            | "str"
    )
}

fn docs(attrs: &[Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter_map(|a| a.doc_text())
        .map(str::to_owned)
        .collect()
}

impl<'a> Resolver<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            out: Resolution::default(),
            modules: Vec::new(),
            module_of_def: HashMap::default(),
            primitives: HashMap::default(),
            members: HashMap::default(),
            impls: Vec::new(),
            pending_externs: Vec::new(),
            closed_until: 0,
            library: None,
            first_module: 0,
            first_def: 0,
            host: None,
            after_library: false,
            host_only: false,
            frames: Vec::new(),
            current_module: 0,
            attached_impls: 0,
            binding_kind: DefKind::Local,
            ignore_unused: HashSet::default(),
            macro_words: HashSet::default(),
            std_modules: HashSet::default(),
            probe: None,
            completion: None,
        }
    }

    fn new_module(
        &mut self,
        def: Option<DefId>,
        parent: Option<ModId>,
        external_file: bool,
    ) -> ModId {
        let id = self.modules.len();
        self.modules.push(Module {
            def,
            parent,
            names: Names::default(),
            imports: Vec::new(),
            globs: Vec::new(),
            external_file,
            crate_root: parent.map_or(id, |p| self.modules[p].crate_root),
            externs: Vec::new(),
        });
        if let Some(def) = def {
            self.module_of_def.insert(def, id);
        }
        id
    }

    fn new_def(
        &mut self,
        kind: DefKind,
        name: &Ident,
        decl: Span,
        docs: Vec<String>,
        parent: Option<DefId>,
    ) -> DefId {
        self.out.defs.push(Def {
            kind,
            name: name.name.clone(),
            name_span: name.span,
            decl,
            docs,
            parent,
            mutable: false,
            shorthand: false,
            params: Vec::new(),
        });
        DefId(self.out.defs.len() as u32 - 1)
    }

    /// `res` for the first segment `name` of a path; when nothing in scope
    /// has that name and more segments follow (`f32::from_bits`), the
    /// primitive type's definition. A primitive on its own stays a built-in
    /// type.
    fn or_primitive(&self, name: &str, more: bool, res: Res) -> Res {
        match self.primitives.get(name) {
            // A glob import from a crate that isn't known (`use
            // bevy::prelude::*;` in a mod) might hold anything: it doesn't
            // hide the primitive types, which the prelude's code names too.
            Some(&def) if more && matches!(res, Res::NotFound | Res::External) => Res::Def(def),
            _ => self.as_module(res),
        }
    }

    /// The definition standing for a primitive type, created by its first
    /// `impl`.
    fn primitive(&mut self, name: &Ident, decl: Span) -> DefId {
        if let Some(&def) = self.primitives.get(&name.name) {
            return def;
        }
        let def = self.new_def(DefKind::Primitive, name, decl, Vec::new(), None);
        self.primitives.insert(name.name.clone(), def);
        def
    }

    /// The definition holding `dyn Trait`'s own methods.
    fn dyn_owner(&mut self, tr: DefId, decl: Span) -> DefId {
        if let Some(&def) = self.out.dyn_owners.get(&tr) {
            return def;
        }
        let name = Ident {
            name: format!("dyn {}", self.out.defs[tr.0 as usize].name),
            span: decl,
        };
        let def = self.new_def(DefKind::Primitive, &name, decl, Vec::new(), None);
        self.out.dyn_owners.insert(tr, def);
        def
    }

    fn refer(&mut self, span: Span, def: DefId) {
        self.out.references.push(Reference { span, def });
    }

    /// Adds `def` to a namespace, reporting a clash with an earlier one.
    fn declare(
        names: &mut Names,
        ns: Ns,
        def: DefId,
        defs: &[Def],
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let d = &defs[def.0 as usize];
        let map = match ns {
            Ns::Type => &mut names.types,
            Ns::Value => &mut names.values,
            Ns::Macro => &mut names.macros,
        };
        if let Some(&previous) = map.get(&d.name) {
            let p = &defs[previous.0 as usize];
            let what = if d.kind == DefKind::Field {
                "field"
            } else {
                "name"
            };
            diagnostics.push(
                Diagnostic::error(
                    format!("the {what} `{}` is defined multiple times", d.name),
                    d.name_span,
                )
                .with_label(
                    p.name_span,
                    format!("previous definition of `{}` here", d.name),
                ),
            );
            return;
        }
        map.insert(d.name.clone(), def);
    }

    fn declare_in_module(&mut self, module: ModId, ns: Ns, def: DefId) {
        if !(self.host_only && module == 0) {
            Self::declare(
                &mut self.modules[module].names,
                ns,
                def,
                &self.out.defs,
                &mut self.out.diagnostics,
            );
        }
        // The game's items are in `bevy` too.
        if module == 0 && self.after_library {
            let host = match self.host {
                Some(h) => h,
                None => {
                    let h = self.new_module(None, None, false);
                    self.host = Some(h);
                    h
                }
            };
            let names = &mut self.modules[host].names;
            let map = match ns {
                Ns::Type => &mut names.types,
                Ns::Value => &mut names.values,
                Ns::Macro => &mut names.macros,
            };
            map.entry(self.out.defs[def.0 as usize].name.clone())
                .or_insert(def);
        }
    }

    fn declare_member(&mut self, owner: DefId, ns: Ns, def: DefId) {
        let names = self.members.entry(owner).or_default();
        Self::declare(names, ns, def, &self.out.defs, &mut self.out.diagnostics);
    }

    /// The declaration header of an item: from its first keyword up to its
    /// body (`{`), terminator (`;`) or initializer (`=`).
    fn header(
        &self,
        item_span: Span,
        attrs: &[Attribute],
        name_end: u32,
        stop_at_eq: bool,
    ) -> Span {
        let after_attrs = attrs
            .iter()
            .map(|a| a.span.end)
            .max()
            .unwrap_or(item_span.start);
        let text = &self.source[after_attrs as usize..item_span.end as usize];
        let start = after_attrs + (text.len() - text.trim_start().len()) as u32;
        let tail = &self.source[name_end as usize..item_span.end as usize];
        let mut depth = 0i32;
        let mut end = item_span.end;
        for (i, c) in tail.char_indices() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                '{' | ';' if depth <= 0 => {
                    end = name_end + i as u32;
                    break;
                }
                '=' if stop_at_eq && depth <= 0 && !tail[i..].starts_with("=>") => {
                    end = name_end + i as u32;
                    break;
                }
                _ => {}
            }
        }
        let header = &self.source[start as usize..end as usize];
        Span::new(start, start + header.trim_end().len() as u32)
    }

    // ---- Collection ----------------------------------------------------------

    fn collect_items(&mut self, items: &'a [Item], module: ModId) {
        for item in items {
            self.host_only = module == 0 && self.after_library && has_attr(item, HOST_ONLY_ATTR);
            self.collect_item(item, module);
            self.host_only = false;
            if module == 0 && is_library(item) {
                self.after_library = true;
            }
        }
    }

    fn collect_item(&mut self, item: &'a Item, module: ModId) {
        let parent = self.modules[module].def;
        let doc = docs(&item.attrs);
        match &item.kind {
            ItemKind::Fn(f) => {
                let decl = self.header(item.span, &item.attrs, f.sig.name.span.end, false);
                let def = self.new_def(DefKind::Function, &f.sig.name, decl, doc, parent);
                self.out.defs[def.0 as usize].params = params_of(&f.sig);
                self.declare_in_module(module, Ns::Value, def);
            }
            ItemKind::Struct(s) => {
                let decl = self.header(item.span, &item.attrs, s.name.span.end, false);
                let def = self.new_def(DefKind::Struct, &s.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                if !matches!(s.fields, VariantData::Named(_)) {
                    // Tuple and unit structs are also constructors. A clash
                    // there was already reported in the type namespace.
                    self.modules[module]
                        .names
                        .values
                        .entry(s.name.name.clone())
                        .or_insert(def);
                }
                self.out.defs[def.0 as usize].params = tuple_params(&s.fields);
                self.collect_fields(&s.fields, def);
            }
            ItemKind::Enum(e) => {
                let decl = self.header(item.span, &item.attrs, e.name.span.end, false);
                let def = self.new_def(DefKind::Enum, &e.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                for v in &e.variants {
                    let vdef =
                        self.new_def(DefKind::Variant, &v.name, v.span, docs(&v.attrs), Some(def));
                    self.declare_member(def, Ns::Type, vdef);
                    self.members
                        .entry(def)
                        .or_default()
                        .values
                        .insert(v.name.name.clone(), vdef);
                    self.out.defs[vdef.0 as usize].params = tuple_params(&v.fields);
                    self.collect_fields(&v.fields, vdef);
                }
            }
            ItemKind::Trait(t) => {
                let decl = self.header(item.span, &item.attrs, t.name.span.end, false);
                let def = self.new_def(DefKind::Trait, &t.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                for assoc in &t.items {
                    if let Some((ns, adef)) = self.collect_assoc(assoc, Some(def)) {
                        self.declare_member(def, ns, adef);
                    }
                }
            }
            ItemKind::Impl(i) => {
                // Members are attached to the type once all types are known.
                let mut defs = Vec::new();
                for assoc in &i.items {
                    if let Some((ns, adef)) = self.collect_assoc(assoc, None) {
                        defs.push((self.out.defs[adef.0 as usize].name.clone(), ns, adef));
                    }
                }
                let header = self.header(item.span, &item.attrs, i.self_ty.span.end, false);
                self.impls.push(PendingImpl {
                    module,
                    item: i,
                    defs,
                    header,
                });
            }
            ItemKind::Mod(m) => {
                let decl = self.header(item.span, &item.attrs, m.name.span.end, false);
                let def = self.new_def(DefKind::Module, &m.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                let in_std = (KNOWN_EXTERNAL.contains(&m.name.name.as_str())
                    && (self.modules[module].parent.is_none() || self.library == Some(module)))
                    || self.std_modules.contains(&module);
                let child = self.new_module(Some(def), Some(module), m.items.is_none());
                if in_std {
                    self.std_modules.insert(child);
                }
                if item.attrs.iter().any(|a| {
                    a.path
                        .segments
                        .last()
                        .is_some_and(|s| s.ident.name == LIBRARY_ATTR)
                }) {
                    self.modules[child].crate_root = child;
                    self.library = Some(child);
                }
                for attr in &item.attrs {
                    let name = attr.path.segments.last().map(|s| s.ident.name.as_str());
                    let crate_root = match name {
                        // The module holding the dependencies: its
                        // attribute lists the crate's own.
                        Some(EXTERN_ATTR) => {
                            self.closed_until = item.span.end;
                            self.modules[module].crate_root
                        }
                        // A dependency's root.
                        Some(CRATE_ATTR) => {
                            self.modules[child].crate_root = child;
                            child
                        }
                        _ => continue,
                    };
                    let text = self.source.get(attr.span.range()).unwrap_or("");
                    // Its dependencies are the root's own, or siblings.
                    let siblings = if name == Some(EXTERN_ATTR) {
                        child
                    } else {
                        module
                    };
                    for (alias, target) in attr_pairs(text) {
                        self.pending_externs
                            .push((crate_root, alias, target, siblings));
                    }
                }
                if let Some(items) = &m.items {
                    self.collect_items(items, child);
                }
            }
            ItemKind::Const(c) => {
                if let Some(name) = &c.name {
                    let decl = self.header(item.span, &item.attrs, name.span.end, true);
                    let def = self.new_def(DefKind::Const, name, decl, doc, parent);
                    self.declare_in_module(module, Ns::Value, def);
                }
            }
            ItemKind::Static(s) => {
                let decl = self.header(item.span, &item.attrs, s.name.span.end, true);
                let def = self.new_def(DefKind::Static, &s.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Value, def);
            }
            ItemKind::TypeAlias(t) => {
                let decl = self.header(item.span, &item.attrs, t.name.span.end, false);
                let def = self.new_def(DefKind::TypeAlias, &t.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
            }
            ItemKind::MacroRules { name, .. } => {
                let after_attrs = item
                    .attrs
                    .iter()
                    .map(|a| a.span.end)
                    .max()
                    .unwrap_or(item.span.start);
                let decl = self.trimmed(Span::new(after_attrs, name.span.end));
                let def = self.new_def(DefKind::Macro, name, decl, doc, parent);
                self.declare_in_module(module, Ns::Macro, def);
            }
            ItemKind::Use(tree) => self.collect_use(tree, module, &[], false),
            ItemKind::MacroCall(_) => {}
        }
    }

    fn trimmed(&self, span: Span) -> Span {
        let text = &self.source[span.range()];
        let start = span.start + (text.len() - text.trim_start().len()) as u32;
        Span::new(start, span.end)
    }

    fn collect_fields(&mut self, fields: &'a VariantData, owner: DefId) {
        if let VariantData::Named(fields) = fields {
            for field in fields {
                if let Some(name) = &field.name {
                    let def = self.new_def(
                        DefKind::Field,
                        name,
                        field.span,
                        docs(&field.attrs),
                        Some(owner),
                    );
                    self.declare_member(owner, Ns::Value, def);
                }
            }
        }
    }

    fn collect_assoc(&mut self, assoc: &'a AssocItem, owner: Option<DefId>) -> Option<(Ns, DefId)> {
        let doc = docs(&assoc.attrs);
        Some(match &assoc.kind {
            AssocItemKind::Fn(f) => {
                let decl = self.header(assoc.span, &assoc.attrs, f.sig.name.span.end, false);
                let def = self.new_def(DefKind::Method, &f.sig.name, decl, doc, owner);
                self.out.defs[def.0 as usize].params = params_of(&f.sig);
                (Ns::Value, def)
            }
            AssocItemKind::Const { name, .. } => {
                let decl = self.header(assoc.span, &assoc.attrs, name.span.end, true);
                (
                    Ns::Value,
                    self.new_def(DefKind::AssocConst, name, decl, doc, owner),
                )
            }
            AssocItemKind::Type { name, .. } => {
                let decl = self.header(assoc.span, &assoc.attrs, name.span.end, true);
                (
                    Ns::Type,
                    self.new_def(DefKind::AssocType, name, decl, doc, owner),
                )
            }
            AssocItemKind::MacroCall(_) => return None,
        })
    }

    fn collect_use(
        &mut self,
        tree: &'a UseTree,
        module: ModId,
        prefix: &[&'a Ident],
        prefix_global: bool,
    ) {
        let extend = |path: &'a Path| -> (Vec<&'a Ident>, bool) {
            let mut segments = prefix.to_vec();
            segments.extend(path.segments.iter().map(|s| &s.ident));
            (segments, prefix_global || path.global)
        };
        match &tree.kind {
            UseTreeKind::Simple { path, rename } => {
                let (mut segments, global) = extend(path);
                // `use a::b::{self}` imports `b` itself.
                if segments.len() > 1 && segments.last().is_some_and(|s| s.name == "self") {
                    segments.pop();
                }
                let Some(last) = segments.last() else { return };
                let name = rename
                    .as_ref()
                    .map_or(last.name.clone(), |r| r.name.clone());
                if name == "_" {
                    return;
                }
                self.modules[module].imports.push(Import {
                    name,
                    global,
                    segments: segments.into_iter().cloned().collect(),
                    span: tree.span,
                });
            }
            UseTreeKind::Glob { prefix: p } => {
                let (segments, global) = extend(p);
                self.modules[module].globs.push(GlobImport {
                    global,
                    segments: segments.into_iter().cloned().collect(),
                });
            }
            UseTreeKind::Nested { prefix: p, trees } => {
                let (segments, global) = extend(p);
                for t in trees {
                    self.collect_use(t, module, &segments, global);
                }
            }
        }
    }

    /// Attaches the items of each `impl` block to the type it implements.
    fn attach_impls(&mut self) {
        let impls = std::mem::take(&mut self.impls);
        for imp in &impls[self.attached_impls..] {
            let trait_ = imp.item.trait_ref.as_ref().and_then(|t| {
                match self.resolve_path_in_module(imp.module, t, Ns::Type, &mut HashSet::default())
                {
                    Res::Def(d) => Some(d),
                    _ => None,
                }
            });
            // `impl Shout for &str`: its methods belong with `str`.
            let mut self_ty = &imp.item.self_ty;
            while let TyKind::Ref { ty, .. } = &self_ty.kind {
                self_ty = ty;
            }
            let owner = match &self_ty.kind {
                TyKind::Path(path) => {
                    match self.resolve_path_in_module(
                        imp.module,
                        path,
                        Ns::Type,
                        &mut HashSet::default(),
                    ) {
                        Res::Def(d) => Some(d),
                        // `impl u32 { .. }` (only the prelude may write
                        // that), or `impl Mul<Vec3> for f32`.
                        _ => path
                            .as_ident()
                            .filter(|i| is_primitive(&i.name))
                            .map(|i| self.primitive(i, imp.header)),
                    }
                }
                // `impl dyn Any { .. }`: the trait object's own methods.
                TyKind::DynTrait(bounds) => bounds
                    .iter()
                    .find_map(|b| match b {
                        GenericBound::Trait {
                            path, maybe: false, ..
                        } => match self.resolve_path_in_module(
                            imp.module,
                            path,
                            Ns::Type,
                            &mut HashSet::default(),
                        ) {
                            Res::Def(d) if self.out.defs[d.0 as usize].kind == DefKind::Trait => {
                                Some(d)
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .map(|tr| self.dyn_owner(tr, imp.header)),
                _ => None,
            };
            if owner.is_some() || trait_.is_some() {
                self.out.impls.push(ImplInfo {
                    self_ty: owner,
                    trait_,
                    span: imp.header,
                });
            }
            let Some(owner) = owner else {
                continue;
            };
            for (name, ns, def) in &imp.defs {
                self.out.defs[def.0 as usize].parent = Some(owner);
                let names = self.members.entry(owner).or_default();
                let map = if *ns == Ns::Type {
                    &mut names.types
                } else {
                    &mut names.values
                };
                // Inherent and trait impls may legitimately repeat names
                // (e.g. `new` in both); keep the first.
                map.entry(name.clone()).or_insert(*def);
            }
        }
        self.attached_impls = impls.len();
        self.impls = impls;
    }

    // ---- Lookup ----------------------------------------------------------------

    /// Looks `name` up as an item of `module`, following imports and globs.
    fn lookup_in_module(
        &self,
        module: ModId,
        name: &str,
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        let m = &self.modules[module];
        if let Some(def) = m.names.get(ns, name) {
            return Res::Def(def);
        }
        if !visiting.insert((module, name.to_owned())) {
            return Res::NotFound; // import cycle
        }
        let mut result = Res::NotFound;
        for import in m.imports.iter().filter(|i| i.name == name) {
            match self.resolve_segments(module, import.global, &import.segments, ns, visiting) {
                Res::NotFound => {}
                found => {
                    result = found;
                    break;
                }
            }
        }
        if result == Res::NotFound {
            for glob in &m.globs {
                match self.resolve_segments(module, glob.global, &glob.segments, Ns::Type, visiting)
                {
                    Res::Module(target) => {
                        let found = self.lookup_in_module(target, name, ns, visiting);
                        if found != Res::NotFound {
                            result = found;
                            break;
                        }
                    }
                    Res::Def(owner) => {
                        if let Some(def) = self.members.get(&owner).and_then(|n| n.get(ns, name)) {
                            result = Res::Def(def);
                            break;
                        }
                    }
                    Res::External => result = Res::External,
                    Res::NotFound => {}
                }
            }
        }
        if result == Res::NotFound && m.external_file {
            result = Res::External;
        }
        visiting.remove(&(module, name.to_owned()));
        match result {
            Res::Def(def)
                if self.out.defs[def.0 as usize].kind == DefKind::Module && ns == Ns::Type =>
            {
                Res::Module(self.module_of_def[&def])
            }
            other => other,
        }
    }

    fn as_module(&self, res: Res) -> Res {
        match res {
            Res::Def(def) => self
                .module_of_def
                .get(&def)
                .map_or(res, |&m| Res::Module(m)),
            other => other,
        }
    }

    /// Resolves an item path (as in `use`) relative to `module`.
    fn resolve_segments<S: Borrow<Ident>>(
        &self,
        module: ModId,
        global: bool,
        segments: &[S],
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        let Some((first, rest)) = segments.split_first() else {
            return Res::NotFound;
        };
        let first: &Ident = first.borrow();
        let mut current = if global {
            Res::External // `::name` is always another crate
        } else {
            match first.name.as_str() {
                "crate" => Res::Module(self.modules[module].crate_root),
                "self" => Res::Module(module),
                "super" => self.modules[module]
                    .parent
                    .map_or(Res::NotFound, Res::Module),
                name => {
                    let ns_here = if rest.is_empty() { ns } else { Ns::Type };
                    match self.lookup_in_module(module, name, ns_here, visiting) {
                        Res::NotFound if let Some(c) = self.extern_crate(module, name, ns_here) => {
                            Res::Module(c)
                        }
                        // `std`, `core` and `alloc` (and Rust's prelude) from
                        // any module, a block's included, as Rust's extern
                        // prelude.
                        // With the library a crate of its own, any of its
                        // root items.
                        Res::NotFound
                            if (KNOWN_EXTERNAL.contains(&name) || self.library.is_some())
                                && self.lookup_prelude(name, ns_here) != Res::NotFound =>
                        {
                            self.lookup_prelude(name, ns_here)
                        }
                        // An unknown first segment names another crate.
                        Res::NotFound if !rest.is_empty() && self.primitives.contains_key(name) => {
                            Res::Def(self.primitives[name])
                        }
                        // (Unless every crate is known.)
                        Res::NotFound
                            if (!rest.is_empty() || ns == Ns::Type)
                                && (!self.closed_at(first.span)
                                    || KNOWN_EXTERNAL.contains(&name)) =>
                        {
                            Res::External
                        }
                        res => self.as_module(res),
                    }
                }
            }
        };
        for (i, seg) in rest.iter().enumerate() {
            let ns_here = if i + 1 == rest.len() { ns } else { Ns::Type };
            current = self.step(current, &seg.borrow().name, ns_here, visiting);
        }
        current
    }

    /// Goes from `current` to its member `name`.
    fn step(
        &self,
        current: Res,
        name: &str,
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        match current {
            Res::Module(m) => match name {
                "super" => self.modules[m].parent.map_or(Res::NotFound, Res::Module),
                "self" => Res::Module(m),
                _ => match self.lookup_in_module(m, name, ns, visiting) {
                    // In `bevy`, a module's name (`prelude`, `math`) leads to
                    // the same items, and what the game doesn't have stays
                    // Bevy's (`Query`, `Update`), known to the compiler.
                    Res::NotFound if Some(m) == self.host => {
                        if ns == Ns::Type && name.starts_with(|c: char| c.is_ascii_lowercase()) {
                            Res::Module(m)
                        } else {
                            Res::External
                        }
                    }
                    // In `std`, `core` and `alloc`, what the compiler knows by
                    // name (`std::cmp::PartialEq`, `std::marker::Copy`) isn't
                    // declared; anything else missing is an error, naming it.
                    Res::NotFound
                        if self.std_modules.contains(&m)
                            && (RUST_PRELUDE.contains(&name) || COMPILER_KNOWN.contains(&name)) =>
                    {
                        Res::External
                    }
                    res => self.as_module(res),
                },
            },
            Res::Def(owner) => match self.members.get(&owner).and_then(|n| n.get(ns, name)) {
                Some(def) => Res::Def(def),
                // Traits implemented elsewhere (derives, std) may add members.
                // (A function a trait gives it, `Mode::default`, may be
                // anything lowercase: the type checker looks.)
                None if self.out.defs[owner.0 as usize].kind == DefKind::Enum
                    && !name.starts_with(|c: char| c.is_ascii_lowercase()) =>
                {
                    Res::NotFound
                }
                None => Res::External,
            },
            Res::External | Res::NotFound => current,
        }
    }

    fn resolve_path_in_module(
        &self,
        module: ModId,
        path: &Path,
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        let segments: Vec<&Ident> = path.segments.iter().map(|s| &s.ident).collect();
        self.resolve_segments(module, path.global, &segments, ns, visiting)
    }

    /// Reports `use` items that point into this file but name nothing.
    fn check_imports(&mut self) {
        let mut problems = Vec::new();
        let mut refs = Vec::new();
        for module in (0..self.modules.len()).filter(|&m| m == 0 || m >= self.first_module) {
            for import in &self.modules[module].imports {
                let found = [Ns::Type, Ns::Value, Ns::Macro]
                    .into_iter()
                    .map(|ns| {
                        self.resolve_segments(
                            module,
                            import.global,
                            &import.segments,
                            ns,
                            &mut HashSet::default(),
                        )
                    })
                    .find(|r| *r != Res::NotFound);
                match found {
                    None if self.points_into_file(module, import.global, &import.segments) => {
                        problems.push((
                            import.span,
                            import
                                .segments
                                .iter()
                                .map(|s| s.name.as_str())
                                .collect::<Vec<_>>()
                                .join("::"),
                        ));
                    }
                    _ => {}
                }
                // Link each segment that names something in this file.
                self.link_segments(module, import.global, &import.segments, &mut refs);
            }
            for glob in &self.modules[module].globs {
                self.link_segments(module, glob.global, &glob.segments, &mut refs);
            }
        }
        for (span, path) in problems {
            self.out.diagnostics.push(Diagnostic::error(
                format!("unresolved import `{path}`"),
                span,
            ));
        }
        // Imports point at a whole `use` tree; a "did you mean" needs the
        // missing segment, which the path walk in bodies reports instead.
        for (span, def) in refs {
            self.refer(span, def);
        }
    }

    /// Whether a path can only refer to items in this file.
    fn points_into_file<S: Borrow<Ident>>(
        &self,
        module: ModId,
        global: bool,
        segments: &[S],
    ) -> bool {
        if global || segments.is_empty() {
            return false;
        }
        let first = segments[0].borrow().name.as_str();
        matches!(first, "crate" | "self" | "super")
            || matches!(
                self.lookup_in_module(module, first, Ns::Type, &mut HashSet::default()),
                Res::Def(_) | Res::Module(_)
            )
            || self.extern_crate(module, first, Ns::Type).is_some()
            // Into the library (`std::mem`), which is in the file too.
            || (self.library.is_some()
                && matches!(
                    self.lookup_prelude(first, Ns::Type),
                    Res::Def(_) | Res::Module(_)
                ))
            || (self.closed_at(segments[0].borrow().span) && !KNOWN_EXTERNAL.contains(&first))
    }

    fn link_segments<S: Borrow<Ident>>(
        &self,
        module: ModId,
        global: bool,
        segments: &[S],
        refs: &mut Vec<(Span, DefId)>,
    ) {
        for i in 0..segments.len() {
            if matches!(
                segments[i].borrow().name.as_str(),
                "crate" | "self" | "super"
            ) {
                continue;
            }
            for ns in [Ns::Type, Ns::Value, Ns::Macro] {
                if let Some(def) = self.def_of(self.resolve_segments(
                    module,
                    global,
                    &segments[..=i],
                    ns,
                    &mut HashSet::default(),
                )) {
                    refs.push((segments[i].borrow().span, def));
                    break;
                }
            }
        }
    }

    fn def_of(&self, res: Res) -> Option<DefId> {
        match res {
            Res::Def(def) => Some(def),
            Res::Module(m) => self.modules[m].def,
            _ => None,
        }
    }

    // ---- Bodies ----------------------------------------------------------------

    fn walk_items(&mut self, items: &'a [Item], module: ModId) {
        let saved = self.current_module;
        self.current_module = module;
        for item in items {
            self.walk_item(item);
        }
        self.current_module = saved;
    }

    /// The module an inline `mod` item opened during collection.
    fn module_for(&self, name: &Ident) -> Option<ModId> {
        self.out
            .defs
            .iter()
            .position(|d| d.kind == DefKind::Module && d.name_span == name.span)
            .and_then(|i| self.module_of_def.get(&DefId(i as u32)).copied())
    }

    fn def_named(&self, name: &Ident) -> Option<DefId> {
        self.out
            .defs
            .iter()
            .position(|d| d.name_span == name.span)
            .map(|i| DefId(i as u32))
    }

    fn walk_item(&mut self, item: &'a Item) {
        match &item.kind {
            ItemKind::Fn(f) => self.walk_fn(f),
            ItemKind::Struct(s) => {
                let self_ty = self.def_named(&s.name).map(Res::Def);
                self.with_frame(
                    Frame {
                        self_ty,
                        ..Frame::default()
                    },
                    |r| {
                        r.bind_generics(&s.generics);
                        r.walk_variant_data(&s.fields);
                    },
                );
            }
            ItemKind::Enum(e) => {
                let self_ty = self.def_named(&e.name).map(Res::Def);
                self.with_frame(
                    Frame {
                        self_ty,
                        ..Frame::default()
                    },
                    |r| {
                        r.bind_generics(&e.generics);
                        for v in &e.variants {
                            r.walk_variant_data(&v.fields);
                            if let Some(d) = &v.discriminant {
                                r.walk_expr(d);
                            }
                        }
                    },
                );
            }
            ItemKind::Trait(t) => {
                let self_ty = self.def_named(&t.name).map(Res::Def);
                self.with_frame(
                    Frame {
                        self_ty,
                        ..Frame::default()
                    },
                    |r| {
                        r.bind_generics(&t.generics);
                        r.walk_bounds(&t.supertraits);
                        for assoc in &t.items {
                            r.walk_assoc(assoc);
                        }
                    },
                );
            }
            ItemKind::Impl(i) => {
                self.with_frame(Frame::default(), |r| {
                    r.bind_generics(&i.generics);
                    if let Some(trait_ref) = &i.trait_ref {
                        r.resolve_path(trait_ref, Ns::Type);
                    }
                    r.walk_ty(&i.self_ty);
                    let self_ty = match &i.self_ty.kind {
                        TyKind::Path(p) => Some(r.lookup_path(p, Ns::Type)),
                        _ => None,
                    };
                    r.frames.last_mut().expect("frame").self_ty = self_ty;
                    for assoc in &i.items {
                        r.walk_assoc(assoc);
                    }
                });
            }
            ItemKind::Mod(m) => {
                if let (Some(items), Some(module)) = (&m.items, self.module_for(&m.name)) {
                    // Items in a module don't see the enclosing body's locals.
                    let frames = std::mem::take(&mut self.frames);
                    self.walk_items(items, module);
                    self.frames = frames;
                }
            }
            ItemKind::Const(c) => {
                self.walk_ty(&c.ty);
                if let Some(v) = &c.value {
                    self.walk_expr(v);
                }
            }
            ItemKind::Static(s) => {
                self.walk_ty(&s.ty);
                if let Some(v) = &s.value {
                    self.walk_expr(v);
                }
            }
            ItemKind::TypeAlias(t) => {
                self.with_frame(Frame::default(), |r| {
                    r.bind_generics(&t.generics);
                    if let Some(ty) = &t.ty {
                        r.walk_ty(ty);
                    }
                });
            }
            ItemKind::MacroCall(m) => self.resolve_macro(m),
            ItemKind::Use(_) | ItemKind::MacroRules { .. } => {}
        }
    }

    fn walk_assoc(&mut self, assoc: &'a AssocItem) {
        match &assoc.kind {
            AssocItemKind::Fn(f) => self.walk_fn(f),
            AssocItemKind::Const { ty, value, .. } => {
                self.walk_ty(ty);
                if let Some(v) = value {
                    self.walk_expr(v);
                }
            }
            AssocItemKind::Type {
                generics,
                bounds,
                ty,
                ..
            } => {
                self.with_frame(Frame::default(), |r| {
                    r.bind_generics(generics);
                    r.walk_bounds(bounds);
                    if let Some(ty) = ty {
                        r.walk_ty(ty);
                    }
                });
            }
            AssocItemKind::MacroCall(m) => self.resolve_macro(m),
        }
    }

    fn walk_fn(&mut self, f: &'a FnItem) {
        self.with_frame(Frame::default(), |r| {
            r.bind_generics(&f.sig.generics);
            if let Some(sp) = &f.sig.self_param {
                if let SelfKind::Explicit(_, ty) = &sp.kind {
                    r.walk_ty(ty);
                }
                let ident = Ident {
                    name: "self".to_owned(),
                    span: sp.span,
                };
                let def = r.new_def(DefKind::Param, &ident, sp.span, Vec::new(), None);
                r.out.defs[def.0 as usize].name_span = self_keyword_span(r.source, sp.span);
                r.out.defs[def.0 as usize].mutable = matches!(
                    sp.kind,
                    SelfKind::Value(Mutability::Mut) | SelfKind::Explicit(Mutability::Mut, _)
                );
                r.frames
                    .last_mut()
                    .expect("frame")
                    .names
                    .values
                    .insert("self".to_owned(), def);
            }
            let first_param = r.out.defs.len();
            r.binding_kind = DefKind::Param;
            for param in &f.sig.params {
                r.walk_ty(&param.ty);
                r.bind_pat(&param.pat, param.span);
            }
            r.binding_kind = DefKind::Local;
            if f.body.is_none() {
                // `fn f(x: i32);` in a trait: nothing could use `x`.
                r.ignore_unused
                    .extend((first_param..r.out.defs.len()).map(|i| DefId(i as u32)));
            }
            if let Some(ret) = &f.sig.ret {
                r.walk_ty(ret);
            }
            if let Some(body) = &f.body {
                r.walk_block(body);
            }
        });
    }

    fn walk_variant_data(&mut self, data: &'a VariantData) {
        match data {
            VariantData::Named(fields) | VariantData::Tuple(fields) => {
                for f in fields {
                    self.walk_ty(&f.ty);
                }
            }
            VariantData::Unit => {}
        }
    }

    fn with_frame<R>(&mut self, mut frame: Frame, f: impl FnOnce(&mut Self) -> R) -> R {
        if frame.self_ty.is_none() {
            frame.self_ty = self.frames.last().and_then(|f| f.self_ty);
        }
        self.frames.push(frame);
        let result = f(self);
        self.frames.pop();
        result
    }

    fn bind_generics(&mut self, generics: &'a Generics) {
        // Every parameter first: a bound may name one declared after it
        // (`impl<F: Fn(i32) -> B, B>`), as in Rust.
        for param in &generics.params {
            match param {
                GenericParam::Type { name, .. } => {
                    let def =
                        self.new_def(DefKind::GenericParam, name, name.span, Vec::new(), None);
                    self.frames
                        .last_mut()
                        .expect("frame")
                        .names
                        .types
                        .insert(name.name.clone(), def);
                }
                GenericParam::Const { name, .. } => {
                    let def =
                        self.new_def(DefKind::GenericParam, name, name.span, Vec::new(), None);
                    let frame = self.frames.last_mut().expect("frame");
                    frame.names.values.insert(name.name.clone(), def);
                    frame.names.types.insert(name.name.clone(), def);
                }
                GenericParam::Lifetime { .. } => {}
            }
        }
        for param in &generics.params {
            match param {
                GenericParam::Type {
                    bounds, default, ..
                } => {
                    self.walk_bounds(bounds);
                    if let Some(d) = default {
                        self.walk_ty(d);
                    }
                }
                GenericParam::Const { ty, default, .. } => {
                    self.walk_ty(ty);
                    if let Some(d) = default {
                        self.walk_expr(d);
                    }
                }
                GenericParam::Lifetime { .. } => {}
            }
        }
        for predicate in &generics.where_clause {
            if let WherePredicate::Bound { ty, bounds, .. } = predicate {
                self.walk_ty(ty);
                self.walk_bounds(bounds);
            }
        }
    }

    fn walk_bounds(&mut self, bounds: &'a [GenericBound]) {
        for b in bounds {
            if let GenericBound::Trait { path, .. } = b {
                self.resolve_path(path, Ns::Type);
            }
        }
    }

    fn walk_ty(&mut self, ty: &'a Ty) {
        match &ty.kind {
            TyKind::Path(p) => self.resolve_path(p, Ns::Type),
            TyKind::QualifiedPath {
                self_ty,
                trait_ref,
                rest,
            } => {
                self.walk_ty(self_ty);
                if let Some(t) = trait_ref {
                    self.resolve_path(t, Ns::Type);
                }
                for seg in rest {
                    self.walk_generic_args(seg.args.as_ref());
                }
            }
            TyKind::Ref { ty, .. } | TyKind::Ptr { ty, .. } | TyKind::Slice(ty) => self.walk_ty(ty),
            TyKind::Array { elem, len } => {
                self.walk_ty(elem);
                self.walk_expr(len);
            }
            TyKind::Tuple(tys) => tys.iter().for_each(|t| self.walk_ty(t)),
            TyKind::FnPtr { inputs, output, .. } => {
                inputs.iter().for_each(|t| self.walk_ty(t));
                if let Some(o) = output {
                    self.walk_ty(o);
                }
            }
            TyKind::ImplTrait(b) | TyKind::DynTrait(b) => self.walk_bounds(b),
            TyKind::MacroCall(m) => self.resolve_macro(m),
            TyKind::Never | TyKind::Infer => {}
        }
    }

    fn walk_generic_args(&mut self, args: Option<&'a GenericArgs>) {
        match args {
            Some(GenericArgs::AngleBracketed { args, .. }) => {
                for arg in args {
                    match arg {
                        GenericArg::Type(t) => self.walk_ty(t),
                        GenericArg::Const(e) => self.walk_expr(e),
                        GenericArg::Binding { ty, .. } => self.walk_ty(ty),
                        GenericArg::Lifetime(_) => {}
                    }
                }
            }
            Some(GenericArgs::Parenthesized { inputs, output, .. }) => {
                inputs.iter().for_each(|t| self.walk_ty(t));
                if let Some(o) = output {
                    self.walk_ty(o);
                }
            }
            None => {}
        }
    }

    fn walk_block(&mut self, block: &'a Block) {
        // Items declared in a block are visible throughout it.
        let has_items = block
            .stmts
            .iter()
            .any(|s| matches!(s.kind, StmtKind::Item(_)));
        let module = has_items.then(|| {
            let parent = self.innermost_module();
            let m = self.new_module(None, Some(parent), false);
            for stmt in &block.stmts {
                if let StmtKind::Item(item) = &stmt.kind {
                    self.collect_item(item, m);
                }
            }
            self.attach_impls();
            m
        });
        self.with_frame(
            Frame {
                module,
                ..Frame::default()
            },
            |r| {
                for stmt in &block.stmts {
                    r.walk_stmt(stmt);
                }
            },
        );
    }

    fn innermost_module(&self) -> ModId {
        self.frames
            .iter()
            .rev()
            .find_map(|f| f.module)
            .unwrap_or(self.current_module)
    }

    fn walk_stmt(&mut self, stmt: &'a Stmt) {
        match &stmt.kind {
            StmtKind::Let(l) => {
                if let Some(ty) = &l.ty {
                    self.walk_ty(ty);
                }
                if let Some(init) = &l.init {
                    self.walk_expr(init);
                }
                if let Some(else_block) = &l.else_block {
                    self.walk_block(else_block);
                }
                // The new bindings are visible after the statement, not in
                // its own initializer.
                let end = l.ty.as_ref().map_or(l.pat.span.end, |t| t.span.end);
                self.bind_pat(&l.pat, Span::new(stmt.span.start, end));
            }
            StmtKind::Item(item) => {
                // A struct or enum declared in a body: its derives.
                record_derives(item, self.source, &mut self.out);
                let module = self.innermost_module();
                let frames = std::mem::take(&mut self.frames);
                let saved = self.current_module;
                self.current_module = module;
                self.walk_item(item);
                self.current_module = saved;
                self.frames = frames;
            }
            StmtKind::Expr { expr, .. } => self.walk_expr(expr),
            StmtKind::Empty => {}
        }
    }

    fn walk_expr(&mut self, expr: &'a Expr) {
        match &expr.kind {
            ExprKind::Lit(_) => {}
            ExprKind::Path(p) => self.resolve_path(p, Ns::Value),
            ExprKind::Unary { expr, .. }
            | ExprKind::Ref { expr, .. }
            | ExprKind::Try(expr)
            | ExprKind::Await(expr)
            | ExprKind::Paren(expr)
            | ExprKind::Field { expr, .. } => self.walk_expr(expr),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Assign { lhs, rhs }
            | ExprKind::AssignOp { lhs, rhs, .. } => {
                self.walk_expr(lhs);
                self.walk_expr(rhs);
            }
            ExprKind::Cast { expr, ty } => {
                self.walk_expr(expr);
                self.walk_ty(ty);
            }
            ExprKind::Call { func, args } => {
                self.walk_expr(func);
                args.iter().for_each(|a| self.walk_expr(a));
            }
            ExprKind::MethodCall {
                receiver,
                turbofish,
                args,
                ..
            } => {
                self.walk_expr(receiver);
                self.walk_generic_args(turbofish.as_ref());
                args.iter().for_each(|a| self.walk_expr(a));
            }
            ExprKind::Index { expr, index } => {
                self.walk_expr(expr);
                self.walk_expr(index);
            }
            ExprKind::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.walk_expr(s);
                }
                if let Some(e) = end {
                    self.walk_expr(e);
                }
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => es.iter().for_each(|e| self.walk_expr(e)),
            ExprKind::ArrayRepeat { value, count } => {
                self.walk_expr(value);
                self.walk_expr(count);
            }
            ExprKind::Struct { path, fields, base } => {
                let owner = self.resolve_path_res(path, Ns::Type);
                for field in fields {
                    self.link_field(owner, &field.name);
                    match &field.value {
                        Some(v) => self.walk_expr(v),
                        // Shorthand `Point { x }` also uses the local `x`.
                        None => {
                            self.out.shorthand_fields.push(field.name.span);
                            if let Some(def) =
                                self.lookup_local_or_item(&field.name.name, Ns::Value)
                            {
                                self.refer(field.name.span, def);
                            }
                        }
                    }
                }
                if let Some(b) = base {
                    self.walk_expr(b);
                }
            }
            ExprKind::Block { block, .. }
            | ExprKind::Unsafe(block)
            | ExprKind::Const(block)
            | ExprKind::Async { block, .. }
            | ExprKind::Loop { body: block, .. } => self.walk_block(block),
            ExprKind::If { cond, then, else_ } => {
                // `if let` bindings are visible in the `then` block only.
                self.with_frame(Frame::default(), |r| {
                    r.walk_expr(cond);
                    r.walk_block(then);
                });
                if let Some(e) = else_ {
                    self.walk_expr(e);
                }
            }
            ExprKind::Let { pat, expr } => {
                self.walk_expr(expr);
                self.bind_pat(pat, pat.span);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee);
                for arm in arms {
                    self.with_frame(Frame::default(), |r| {
                        r.bind_pat(&arm.pat, arm.pat.span);
                        if let Some(g) = &arm.guard {
                            r.walk_expr(g);
                        }
                        r.walk_expr(&arm.body);
                    });
                }
            }
            ExprKind::While { cond, body, .. } => {
                self.with_frame(Frame::default(), |r| {
                    r.walk_expr(cond);
                    r.walk_block(body);
                });
            }
            ExprKind::For {
                pat, iter, body, ..
            } => {
                self.walk_expr(iter);
                self.with_frame(Frame::default(), |r| {
                    r.bind_pat(pat, pat.span);
                    r.walk_block(body);
                });
            }
            ExprKind::Break { value, .. } => {
                if let Some(v) = value {
                    self.walk_expr(v);
                }
            }
            ExprKind::Return(value) => {
                if let Some(v) = value {
                    self.walk_expr(v);
                }
            }
            ExprKind::Continue { .. } => {}
            ExprKind::Closure(c) => {
                self.with_frame(Frame::default(), |r| {
                    for p in &c.params {
                        if let Some(t) = &p.ty {
                            r.walk_ty(t);
                        }
                        r.binding_kind = DefKind::Param;
                        r.bind_pat(&p.pat, p.span);
                        r.binding_kind = DefKind::Local;
                    }
                    if let Some(ret) = &c.ret {
                        r.walk_ty(ret);
                    }
                    r.walk_expr(&c.body);
                });
            }
            ExprKind::MacroCall(m) => self.resolve_macro(m),
        }
    }

    fn link_field(&mut self, owner: Res, name: &Ident) {
        if let Res::Def(owner) = owner
            && let Some(field) = self
                .members
                .get(&owner)
                .and_then(|n| n.values.get(&name.name))
                .copied()
            && self.out.defs[field.0 as usize].kind == DefKind::Field
        {
            self.refer(name.span, field);
        }
    }

    /// Declares the bindings a pattern introduces in the innermost frame.
    /// `decl` is the declaration shown for each new variable.
    fn bind_pat(&mut self, pat: &'a Pat, decl: Span) {
        match &pat.kind {
            PatKind::Ident {
                name,
                sub,
                mutability,
                ..
            } => {
                // A lone name matching a constant, static, unit struct or
                // unit variant refers to it instead of binding a variable.
                if sub.is_none()
                    && let Some(def) = self.lookup_local_or_item(&name.name, Ns::Value)
                    && self.is_pattern_constant(def)
                {
                    self.refer(name.span, def);
                    return;
                }
                let def = self.new_def(self.binding_kind, name, decl, Vec::new(), None);
                self.out.defs[def.0 as usize].mutable = *mutability == Mutability::Mut;
                self.frames
                    .last_mut()
                    .expect("frame")
                    .names
                    .values
                    .insert(name.name.clone(), def);
                if let Some(sub) = sub {
                    self.bind_pat(sub, sub.span);
                }
            }
            PatKind::Path(p) => self.resolve_path(p, Ns::Value),
            PatKind::TupleStruct { path, elems } => {
                self.resolve_path(path, Ns::Value);
                elems.iter().for_each(|e| self.bind_pat(e, e.span));
            }
            PatKind::Struct { path, fields, .. } => {
                let owner = self.resolve_path_res(path, Ns::Type);
                for field in fields {
                    self.link_field(owner, &field.name);
                    match &field.pat {
                        Some(p) => self.bind_pat(p, p.span),
                        None => {
                            let def = self.new_def(
                                self.binding_kind,
                                &field.name,
                                field.span,
                                Vec::new(),
                                None,
                            );
                            self.out.defs[def.0 as usize].shorthand = true;
                            self.frames
                                .last_mut()
                                .expect("frame")
                                .names
                                .values
                                .insert(field.name.name.clone(), def);
                        }
                    }
                }
            }
            PatKind::Tuple(ps) | PatKind::Slice(ps) => {
                ps.iter().for_each(|p| self.bind_pat(p, p.span))
            }
            // Every alternative binds the same names; the first defines them.
            PatKind::Or(ps) => {
                if let Some((first, rest)) = ps.split_first() {
                    self.bind_pat(first, first.span);
                    for p in rest {
                        self.link_or_alternative(p);
                    }
                }
            }
            PatKind::Ref { pat, .. } | PatKind::Paren(pat) => self.bind_pat(pat, decl),
            PatKind::Lit(e) => self.walk_expr(e),
            PatKind::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.walk_expr(s);
                }
                if let Some(e) = end {
                    self.walk_expr(e);
                }
            }
            PatKind::MacroCall(m) => self.resolve_macro(m),
            PatKind::Wild | PatKind::Rest => {}
        }
    }

    /// In `A(x) | B(x)`, the later `x` refers to the variable the first
    /// alternative bound.
    fn link_or_alternative(&mut self, pat: &'a Pat) {
        match &pat.kind {
            PatKind::Ident { name, sub, .. } => {
                if let Some(def) = self.lookup_local_or_item(&name.name, Ns::Value) {
                    self.refer(name.span, def);
                }
                if let Some(s) = sub {
                    self.link_or_alternative(s);
                }
            }
            PatKind::TupleStruct { path, elems } => {
                self.resolve_path(path, Ns::Value);
                elems.iter().for_each(|e| self.link_or_alternative(e));
            }
            PatKind::Tuple(ps) | PatKind::Slice(ps) | PatKind::Or(ps) => {
                ps.iter().for_each(|p| self.link_or_alternative(p))
            }
            PatKind::Ref { pat, .. } | PatKind::Paren(pat) => self.link_or_alternative(pat),
            PatKind::Path(p) => self.resolve_path(p, Ns::Value),
            _ => {}
        }
    }

    fn is_pattern_constant(&self, def: DefId) -> bool {
        let d = &self.out.defs[def.0 as usize];
        match d.kind {
            DefKind::Const | DefKind::Static | DefKind::AssocConst => true,
            // Only unit-like structs and variants: a tuple struct's name
            // alone can't be a pattern.
            DefKind::Struct | DefKind::Variant => {
                !self.members.contains_key(&def) || self.is_unit(def)
            }
            _ => false,
        }
    }

    fn is_unit(&self, def: DefId) -> bool {
        self.members
            .get(&def)
            .is_none_or(|n| n.values.is_empty() && n.types.is_empty())
    }

    /// Looks a single name up through the local scopes, then the items
    /// visible from here.
    fn lookup_local_or_item(&self, name: &str, ns: Ns) -> Option<DefId> {
        match self.lookup_name(name, ns) {
            Res::Def(d) => Some(d),
            Res::Module(m) => self.modules[m].def,
            _ => None,
        }
    }

    fn lookup_name(&self, name: &str, ns: Ns) -> Res {
        if name == "Self" && ns == Ns::Type {
            return self
                .frames
                .iter()
                .rev()
                .find_map(|f| f.self_ty)
                .unwrap_or(Res::NotFound);
        }
        for frame in self.frames.iter().rev() {
            if let Some(def) = frame.names.get(ns, name) {
                return Res::Def(def);
            }
            if let Some(m) = frame.module {
                match self.lookup_in_module(m, name, ns, &mut HashSet::default()) {
                    Res::NotFound => {}
                    found => return found,
                }
            }
        }
        match self.lookup_in_module(self.current_module, name, ns, &mut HashSet::default()) {
            Res::NotFound => self
                .extern_crate(self.current_module, name, ns)
                .map(Res::Module)
                .unwrap_or_else(|| self.lookup_prelude(name, ns)),
            found => found,
        }
    }

    /// An item of the prelude (after the program, at the root), which
    /// every module of a package sees, as in Rust.
    fn lookup_prelude(&self, name: &str, ns: Ns) -> Res {
        // The library's root items, from any module.
        if let Some(library) = self.library {
            let found = self.lookup_in_module(library, name, ns, &mut HashSet::default());
            if found != Res::NotFound {
                return self.as_module(found);
            }
        }
        let rust_prelude = KNOWN_EXTERNAL.contains(&name) || RUST_PRELUDE.contains(&name);
        let found = match self.modules[0].names.get(ns, name) {
            Some(def) => Res::Def(def),
            // `Some` and `Ok` are imported at the root.
            None if rust_prelude => self.lookup_in_module(0, name, ns, &mut HashSet::default()),
            None => Res::NotFound,
        };
        let from_prelude = match found {
            Res::Def(def) if self.closed_until > 0 => {
                self.out.defs[def.0 as usize].name_span.start >= self.closed_until
            }
            // In a single file, where the prelude starts isn't known: Rust's
            // prelude (`Option`, `Some`, `Vec`, ..) and `std` are seen from
            // every module, as in Rust.
            Res::Def(_) => rust_prelude,
            _ => false,
        };
        if from_prelude {
            self.as_module(found)
        } else {
            Res::NotFound
        }
    }

    /// The crate `name` names in `module`: one of its crate's
    /// dependencies, or a built-in one (`rand`, in the prelude).
    fn extern_crate(&self, module: ModId, name: &str, ns: Ns) -> Option<ModId> {
        if ns != Ns::Type {
            return None;
        }
        let root = self.modules[module].crate_root;
        if let Some(&(_, m)) = self.modules[root].externs.iter().find(|(a, _)| a == name) {
            return Some(m);
        }
        // `bevy::..`: the game's items.
        if name == "bevy"
            && let Some(host) = self.host
        {
            return Some(host);
        }
        if BUILTIN_CRATES.contains(&name)
            && let Some(def) = self.modules[self.library.unwrap_or(0)]
                .names
                .get(Ns::Type, name)
        {
            return self.module_of_def.get(&def).copied();
        }
        None
    }

    /// Gives each crate root the crates its attribute lists.
    fn link_externs(&mut self) {
        for (owner, alias, target, siblings) in std::mem::take(&mut self.pending_externs) {
            let found = self.modules[siblings]
                .names
                .get(Ns::Type, &target)
                .and_then(|def| self.module_of_def.get(&def).copied());
            if let Some(m) = found {
                self.modules[owner].externs.push((alias, m));
            }
        }
    }

    fn lookup_path(&self, path: &Path, ns: Ns) -> Res {
        let Some((first, rest)) = path.segments.split_first() else {
            return Res::NotFound;
        };
        if path.global {
            return Res::External;
        }
        let module = self.innermost_module();
        let first_ns = if rest.is_empty() { ns } else { Ns::Type };
        let mut current = match first.ident.name.as_str() {
            "crate" => Res::Module(self.modules[module].crate_root),
            "self" if !rest.is_empty() => Res::Module(module),
            "super" => self.modules[module]
                .parent
                .map_or(Res::NotFound, Res::Module),
            name => self.or_primitive(name, !rest.is_empty(), self.lookup_name(name, first_ns)),
        };
        for (i, seg) in rest.iter().enumerate() {
            let ns_here = if i + 1 == rest.len() { ns } else { Ns::Type };
            current = self.step(current, &seg.ident.name, ns_here, &mut HashSet::default());
        }
        current
    }

    fn resolve_path(&mut self, path: &'a Path, ns: Ns) {
        self.resolve_path_res(path, ns);
    }

    /// Resolves a path used in a body or signature: links every segment it
    /// can, reports the errors it's sure about, and returns the result.
    fn resolve_path_res(&mut self, path: &'a Path, ns: Ns) -> Res {
        if let (Some(probe), None, Some(last)) =
            (self.probe, &self.completion, path.segments.last())
            && last.ident.span.start <= probe
            && probe <= last.ident.span.end
        {
            self.completion = Some(self.complete_path(path, ns));
        }
        for seg in &path.segments {
            self.walk_generic_args(seg.args.as_ref());
        }
        if path.global {
            return Res::External;
        }
        let module = self.innermost_module();
        let mut current = Res::NotFound;
        let count = path.segments.len();
        for (i, seg) in path.segments.iter().enumerate() {
            let last = i + 1 == count;
            let ns_here = if last { ns } else { Ns::Type };
            let name = seg.ident.name.as_str();
            let next = if i == 0 {
                match name {
                    "crate" => Res::Module(self.modules[module].crate_root),
                    "self" if !last => Res::Module(module),
                    "super" => self.modules[module]
                        .parent
                        .map_or(Res::NotFound, Res::Module),
                    "Self" => {
                        let res = self.lookup_name("Self", Ns::Type);
                        if res == Res::NotFound {
                            self.out.diagnostics.push(Diagnostic::error(
                                "`Self` is only available in impls, traits, and type definitions",
                                seg.ident.span,
                            ));
                        }
                        res
                    }
                    _ => {
                        let mut res = self.lookup_name(name, ns_here);
                        // `Struct { .. }` may also name a variant through a
                        // glob or `Self`; a value path may name a tuple struct.
                        if res == Res::NotFound && last && ns == Ns::Type {
                            res = self.lookup_name(name, Ns::Value);
                        }
                        let res = self.or_primitive(name, !last, res);
                        if !last && matches!(res, Res::NotFound | Res::External) {
                            self.report_unknown_crate(&seg.ident);
                        } else if last && res == Res::NotFound {
                            self.report_unknown_name(&seg.ident, ns);
                        }
                        res
                    }
                }
            } else {
                let res = self.step(current, name, ns_here, &mut HashSet::default());
                let res = if res == Res::NotFound && last && ns == Ns::Type {
                    // `Enum::Variant { .. }` is a value-namespace member.
                    self.step(current, name, Ns::Value, &mut HashSet::default())
                } else {
                    res
                };
                if res == Res::NotFound {
                    self.report_missing_member(current, &seg.ident);
                }
                res
            };
            if let Some(def) = self.def_of(next) {
                // `Self` refers to the type, but the link belongs to the keyword.
                self.refer(seg.ident.span, def);
            }
            current = next;
            if matches!(current, Res::External | Res::NotFound) {
                break;
            }
        }
        current
    }

    /// Whether every name at `span` must be known.
    fn closed_at(&self, span: Span) -> bool {
        span.start < self.closed_until
    }

    /// In a program whose crates are all known, a name that isn't defined.
    fn report_unknown_name(&mut self, name: &Ident, ns: Ns) {
        if !self.closed_at(name.span)
            || is_primitive(&name.name)
            || ns == Ns::Macro
            || RUST_PRELUDE.contains(&name.name.as_str())
        {
            return;
        }
        if self.modules[self.innermost_module()].external_file {
            return;
        }
        // What's in scope, for a suggestion.
        let pick = |names: &Names| -> Vec<String> {
            match ns {
                Ns::Type => names.types.keys().cloned().collect(),
                _ => names.values.keys().cloned().collect(),
            }
        };
        let mut candidates: Vec<String> = Vec::new();
        for frame in &self.frames {
            candidates.extend(pick(&frame.names));
            if let Some(m) = frame.module {
                candidates.extend(pick(&self.modules[m].names));
            }
        }
        candidates.extend(pick(&self.modules[self.current_module].names));
        if let Some(library) = self.library {
            candidates.extend(pick(&self.modules[library].names));
        }
        candidates.extend(RUST_PRELUDE.iter().map(|n| n.to_string()));
        candidates.retain(|c| !c.starts_with("__oxeon"));
        let (what, code) = match ns {
            Ns::Type => ("type", "E0412"),
            _ => ("value", "E0425"),
        };
        let mut d = Diagnostic::error(
            format!("cannot find {what} `{}` in this scope", name.name),
            name.span,
        )
        .with_code(code);
        if let Some(similar) = similar_name(&name.name, &candidates) {
            d = d
                .with_help(format!("a similar name exists: `{similar}`"))
                .with_fix(format!("Replace with `{similar}`"), name.span, similar);
        }
        self.out.diagnostics.push(d);
    }

    /// In a program whose crates are all known, `name::..` naming none of
    /// them.
    fn report_unknown_crate(&mut self, name: &Ident) {
        if !self.closed_at(name.span) || KNOWN_EXTERNAL.contains(&name.name.as_str()) {
            return;
        }
        let module = self.innermost_module();
        if self.modules[module].external_file {
            return;
        }
        self.out.diagnostics.push(
            Diagnostic::error(
                format!(
                    "failed to resolve: use of undeclared crate or module `{}`",
                    name.name
                ),
                name.span,
            )
            .with_code("E0433")
            .with_help(format!(
                "to use a crate named `{}`, add it to `[dependencies]` in Oxeon.toml",
                name.name
            )),
        );
    }

    fn report_missing_member(&mut self, owner: Res, name: &Ident) {
        let candidates: Vec<String> = match owner {
            Res::Module(m) => {
                let n = &self.modules[m].names;
                n.types.keys().chain(n.values.keys()).cloned().collect()
            }
            Res::Def(def) => self.members.get(&def).map_or_else(Vec::new, |n| {
                n.types.keys().chain(n.values.keys()).cloned().collect()
            }),
            _ => Vec::new(),
        };
        let suggestion = similar_name(&name.name, &candidates);
        let message = match owner {
            Res::Module(m) => {
                if self.modules[m].external_file {
                    return;
                }
                let module_name = self.modules[m].def.map_or("crate".to_owned(), |d| {
                    format!("`{}`", self.out.defs[d.0 as usize].name)
                });
                format!(
                    "cannot find `{}` in {}",
                    name.name,
                    if self.modules[m].crate_root == m {
                        "the crate root".to_owned()
                    } else {
                        format!("module {module_name}")
                    }
                )
            }
            Res::Def(def) => {
                let d = &self.out.defs[def.0 as usize];
                format!(
                    "no variant or associated item named `{}` found for enum `{}`",
                    name.name, d.name
                )
            }
            _ => return,
        };
        let mut diagnostic = Diagnostic::error(message, name.span);
        if let Some(similar) = suggestion {
            diagnostic = diagnostic
                .with_help(format!("a similar name exists: `{similar}`"))
                .with_fix(format!("Replace with `{similar}`"), name.span, similar);
        }
        self.out.diagnostics.push(diagnostic);
    }

    // ---- Completion ------------------------------------------------------------

    fn complete_path(&self, path: &Path, ns: Ns) -> Completion {
        let in_type_position = ns == Ns::Type;
        if path.segments.len() == 1 && !path.global {
            return Completion {
                qualified: false,
                in_type_position,
                candidates: self.visible_names(),
            };
        }
        let qualifier = Path {
            global: path.global,
            segments: path.segments[..path.segments.len() - 1].to_vec(),
            span: path.span,
        };
        let owner = self.lookup_path(&qualifier, Ns::Type);
        let mut candidates = Vec::new();
        let mut seen = HashSet::default();
        self.member_names(owner, &mut seen, &mut candidates, 0);
        // Variants live in both namespaces; list each definition once.
        candidates.sort();
        candidates.dedup();
        Completion {
            qualified: true,
            in_type_position,
            candidates,
        }
    }

    /// Every name visible at the current point of the walk: locals and
    /// generic parameters (innermost first), block items, then module items.
    fn visible_names(&self) -> Vec<(String, DefId)> {
        let mut seen = HashSet::default();
        let mut out = Vec::new();
        for frame in self.frames.iter().rev() {
            Self::names_into(&frame.names, &mut seen, &mut out);
            if let Some(m) = frame.module {
                self.module_names(m, &mut seen, &mut out, 0);
            }
        }
        self.module_names(self.current_module, &mut seen, &mut out, 0);
        // The library's, which every module sees.
        if let Some(library) = self.library {
            self.module_names(library, &mut seen, &mut out, 0);
        }
        out.retain(|(name, _)| !name.starts_with("__oxeon"));
        out.sort();
        out.dedup();
        out
    }

    fn names_into(names: &Names, seen: &mut HashSet<(u8, String)>, out: &mut Vec<(String, DefId)>) {
        for (tag, map) in [(0u8, &names.types), (1, &names.values), (2, &names.macros)] {
            for (name, &def) in map {
                if seen.insert((tag, name.clone())) {
                    out.push((name.clone(), def));
                }
            }
        }
    }

    /// A module's items, imports and glob imports.
    fn module_names(
        &self,
        m: ModId,
        seen: &mut HashSet<(u8, String)>,
        out: &mut Vec<(String, DefId)>,
        depth: u8,
    ) {
        if depth > 4 {
            return; // glob cycles
        }
        let module = &self.modules[m];
        Self::names_into(&module.names, seen, out);
        for import in &module.imports {
            for (tag, ns) in [(0u8, Ns::Type), (1, Ns::Value), (2, Ns::Macro)] {
                let res = self.resolve_segments(
                    m,
                    import.global,
                    &import.segments,
                    ns,
                    &mut HashSet::default(),
                );
                if let Some(def) = self.def_of(res)
                    && seen.insert((tag, import.name.clone()))
                {
                    out.push((import.name.clone(), def));
                }
            }
        }
        for glob in &module.globs {
            let res = self.resolve_segments(
                m,
                glob.global,
                &glob.segments,
                Ns::Type,
                &mut HashSet::default(),
            );
            self.member_names(res, seen, out, depth + 1);
        }
    }

    /// What can follow `owner::`.
    fn member_names(
        &self,
        owner: Res,
        seen: &mut HashSet<(u8, String)>,
        out: &mut Vec<(String, DefId)>,
        depth: u8,
    ) {
        match owner {
            Res::Module(m) => self.module_names(m, seen, out, depth),
            Res::Def(def) => {
                if let Some(members) = self.members.get(&def) {
                    let mut all = Vec::new();
                    Self::names_into(members, seen, &mut all);
                    // Fields are reached with `.`, not `::`.
                    out.extend(
                        all.into_iter()
                            .filter(|(_, d)| self.out.defs[d.0 as usize].kind != DefKind::Field),
                    );
                }
            }
            Res::External | Res::NotFound => {}
        }
    }

    // ---- Lints -------------------------------------------------------------------

    /// Warns about variables that are never used.
    fn report_unused(&mut self) {
        let used: HashSet<DefId> = self.out.references.iter().map(|r| r.def).collect();
        let mut warnings = Vec::new();
        for (i, d) in self.out.defs.iter().enumerate().skip(self.first_def) {
            let id = DefId(i as u32);
            if !matches!(d.kind, DefKind::Local | DefKind::Param)
                || used.contains(&id)
                || self.ignore_unused.contains(&id)
                || d.name.starts_with('_')
                || d.name == "self"
                || self.macro_words.contains(&d.name)
            {
                continue;
            }
            // In `Point { x }` the name is both the field and the variable,
            // so the fix has to keep the field name.
            let replacement = if d.shorthand {
                format!("{0}: _{0}", d.name)
            } else {
                format!("_{}", d.name)
            };
            warnings.push(
                Diagnostic::warning(format!("unused variable: `{}`", d.name), d.name_span)
                    .with_code("unused_variables")
                    .with_help(format!(
                        "if this is intentional, prefix it with an underscore: `_{}`",
                        d.name
                    ))
                    .with_fix(format!("Rename to `_{}`", d.name), d.name_span, replacement),
            );
        }
        self.out.diagnostics.extend(warnings);
    }

    fn resolve_macro(&mut self, mac: &'a MacroCall) {
        match &mac.args {
            Some(MacroArgs::List(es)) => es.iter().for_each(|e| self.walk_expr(e)),
            Some(MacroArgs::Format(f)) => f.args.iter().for_each(|e| self.walk_expr(e)),
            Some(MacroArgs::Repeat { value, count }) => {
                self.walk_expr(value);
                self.walk_expr(count);
            }
            // The pattern's variables are seen by its guard alone.
            Some(MacroArgs::Matches { value, pat, guard }) => {
                self.walk_expr(value);
                self.with_frame(Frame::default(), |r| {
                    r.bind_pat(pat, pat.span);
                    if let Some(g) = guard {
                        r.walk_expr(g);
                    }
                });
            }
            None => self.remember_macro_words(mac),
        }
        let path = &mac.path;
        if let [seg] = path.segments.as_slice()
            && let Some(def) = self.lookup_local_or_item(&seg.ident.name, Ns::Macro)
        {
            self.refer(seg.ident.span, def);
        }
    }

    /// Macro bodies aren't parsed; remember the words in them so the
    /// variables they mention don't count as unused.
    fn remember_macro_words(&mut self, mac: &MacroCall) {
        let body = &self.source[mac.body.span.range()];
        for word in body.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if !word.is_empty() {
                self.macro_words.insert(word.to_owned());
            }
        }
    }
}

fn params_of(sig: &FnSig) -> Vec<ParamInfo> {
    let mut params = Vec::new();
    if let Some(sp) = &sig.self_param {
        params.push(ParamInfo {
            span: sp.span,
            name: Some("self".to_owned()),
        });
    }
    for p in &sig.params {
        let name = match &p.pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } => Some(name.name.clone()),
            _ => None,
        };
        params.push(ParamInfo { span: p.span, name });
    }
    params
}

fn tuple_params(fields: &VariantData) -> Vec<ParamInfo> {
    match fields {
        VariantData::Tuple(fields) => fields
            .iter()
            .map(|f| ParamInfo {
                span: f.span,
                name: None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The candidate closest to `name`, if it's close enough to be a likely typo:
/// at most one edit for short names, two for longer ones.
pub(crate) fn similar_name<'c>(name: &str, candidates: &'c [String]) -> Option<&'c str> {
    let limit = if name.chars().count() <= 4 { 1 } else { 2 };
    candidates
        .iter()
        .map(|c| (edit_distance(&name.to_lowercase(), &c.to_lowercase()), c))
        .filter(|(d, _)| *d <= limit)
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)))
        .map(|(_, c)| c.as_str())
}

/// Levenshtein distance between two strings, counted in chars.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substitute = previous + usize::from(ca != *cb);
            previous = row[j + 1];
            row[j + 1] = substitute.min(row[j] + 1).min(previous + 1);
        }
    }
    row[b.len()]
}

/// The span of the `self` keyword inside a self parameter like `&mut self`.
fn self_keyword_span(source: &str, param: Span) -> Span {
    let text = &source[param.range()];
    match text.find("self") {
        Some(i) => Span::new(param.start + i as u32, param.start + i as u32 + 4),
        None => param,
    }
}

#[cfg(test)]
mod tests;

/// The module holding a program's dependencies; its attribute lists the
/// program's (see `oxeon_compiler::sources`).
const EXTERN_ATTR: &str = "oxeon_extern";
/// The attribute on a dependency's root module, listing its dependencies.
const CRATE_ATTR: &str = "oxeon_crate";
/// The attribute on the standard library's root module (see
/// `prelude::core_prelude`).
const LIBRARY_ATTR: &str = "oxeon_library";

/// The attribute on a game item only `bevy::` has, not the mod's root
/// (see `prelude::bevy_prelude`).
const HOST_ONLY_ATTR: &str = "oxeon_host_only";

/// Whether `item` is the standard library's module.
fn is_library(item: &Item) -> bool {
    has_attr(item, LIBRARY_ATTR)
}

/// Whether `item` has the attribute `name`.
fn has_attr(item: &Item, name: &str) -> bool {
    item.attrs
        .iter()
        .any(|a| a.path.segments.last().is_some_and(|s| s.ident.name == name))
}

/// Crates in the prelude, which every module sees by name.
const BUILTIN_CRATES: &[&str] = &["rand"];
/// Names in Rust's prelude, which the type checker knows without a
/// definition (`FnOnce`, `Copy`) or which the prelude defines.
const RUST_PRELUDE: &[&str] = &[
    "Copy",
    "Send",
    "Sized",
    "Sync",
    "Unpin",
    "Fn",
    "FnMut",
    "FnOnce",
    "drop",
    "Box",
    "ToOwned",
    "Clone",
    "PartialEq",
    "PartialOrd",
    "Eq",
    "Ord",
    "AsRef",
    "AsMut",
    "Into",
    "From",
    "Default",
    "Iterator",
    "Extend",
    "IntoIterator",
    "DoubleEndedIterator",
    "ExactSizeIterator",
    "Option",
    "Some",
    "None",
    "Result",
    "Ok",
    "Err",
    "String",
    "ToString",
    "Vec",
    "TryFrom",
    "TryInto",
    "FromIterator",
];
/// Crates whose paths the type checker knows by name (`std::ops::Add`).
const KNOWN_EXTERNAL: &[&str] = &["std", "core", "alloc"];

/// Names in `std` the compiler knows without the prelude declaring them,
/// besides Rust's prelude ([`RUST_PRELUDE`]): traits it derives or treats
/// specially, and the modules Rust has them in.
const COMPILER_KNOWN: &[&str] = &[
    "marker",
    "clone",
    "default",
    "hash",
    // `core::arch::wasm32`, for SIMD (planned).
    "arch",
    "Hash",
    "Hasher",
    "Debug",
    "Display",
    "Deref",
    "DerefMut",
    "Index",
    "IndexMut",
    "PhantomData",
    "Borrow",
];

/// `alias = "module"` pairs in an attribute's text.
fn attr_pairs(text: &str) -> Vec<(String, String)> {
    let inner = text
        .split_once('(')
        .and_then(|(_, rest)| rest.rsplit_once(')'))
        .map_or("", |(inner, _)| inner);
    inner
        .split(',')
        .filter_map(|pair| {
            let (alias, target) = pair.split_once('=')?;
            Some((
                alias.trim().to_owned(),
                target.trim().trim_matches('"').to_owned(),
            ))
        })
        .collect()
}
