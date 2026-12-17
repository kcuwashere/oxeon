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
    VecDeque,
    BinaryHeap,
    BTreeMap,
    BTreeSet,
    Cell,
    RefCell,
    Rc,
    Arc,
    SyncWeak,
    Mutex,
    RwLock,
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
    /// What calls a `fn` pointer or a boxed `dyn Fn` as a `dyn Fn*` with
    /// this many arguments (`once`: as a `dyn FnOnce`).
    DynCall {
        once: bool,
        arity: u8,
    },
    /// The method table's other slots: what drops a `dyn`'s value where
    /// it is (an `Rc<dyn Trait>`'s), and its size and alignment.
    DynDropInPlace,
    /// `__local_default`: writes a `Local<T>`'s first value, `T::default()`.
    LocalDefault,
    DynSizeOf,
    DynAlignOf,
    /// The pointers whose pointee can become a `dyn Trait` (`Rc<T>` to
    /// `Rc<dyn Trait>`), as Rust's `CoerceUnsized`.
    CoerceUnsized,
    HostAlloc,
    SampleBetween,
    RandomRange,
    ArrayFromFn,
    PanicHook,
    CmpMax,
    CmpMin,
    CmpClamp,
    Vec2,
    Vec3,
    Vec4,
    Quat,
    Entity,
    /// Bevy's `QueryEntityError`: what `Query::get` gives for an entity
    /// the query doesn't match.
    QueryEntityError,
    Handle,
    OrderingFromSign,
    PartialOrderingFromSign,
    SignOfOrdering,
    SignOfPartialOrdering,
    PartialOrderingHolds,
    HashMix,
    HashStr,
    App,
    /// Bevy's `Plugin`: `app.add_plugins(MyPlugin)` runs its `build`.
    Plugin,
    /// `std::process::ExitCode`, and `__report_exit_code` (what `main`
    /// returning one does with it).
    ExitCode,
    ExitCodeReport,
    /// The auto traits `Send` and `Sync`.
    Send,
    Sync,
    /// Raw pointers, `*const T` and `*mut T`: what the types are.
    ConstPtr,
    MutPtr,
    /// Bevy's lifecycle events (`Add<B>`, ..), which `On<..>` observes
    /// as Bevy's own, not as a game's event.
    LifecycleAdd,
    LifecycleInsert,
    LifecycleDiscard,
    LifecycleRemove,
    LifecycleDespawn,
    /// Bevy's `SpawnRelatedBundle` (`children!`): spawns children when
    /// it's inserted.
    SpawnRelatedBundle,
    /// Bevy's `Spawn`: one bundle of a `SpawnRelatedBundle`'s list.
    BevySpawn,
    /// Bevy's query filters (`Query<D, With<T>>`): what the checker reads
    /// as a filter, so a mod's own `struct With<T>` isn't one.
    QueryWith,
    QueryWithout,
    QueryChanged,
    QueryAdded,
    /// Bevy's `Or<..>`, which mods can't filter by yet.
    QueryOr,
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
        ("vec_deque", LangItem::VecDeque),
        ("binary_heap", LangItem::BinaryHeap),
        ("btree_map", LangItem::BTreeMap),
        ("btree_set", LangItem::BTreeSet),
        ("cell", LangItem::Cell),
        ("ref_cell", LangItem::RefCell),
        ("rc", LangItem::Rc),
        ("arc", LangItem::Arc),
        ("sync_weak", LangItem::SyncWeak),
        ("mutex", LangItem::Mutex),
        ("rw_lock", LangItem::RwLock),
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
        (
            "dyn_call_mut_0",
            LangItem::DynCall {
                once: false,
                arity: 0,
            },
        ),
        (
            "dyn_call_once_0",
            LangItem::DynCall {
                once: true,
                arity: 0,
            },
        ),
        (
            "dyn_call_mut_1",
            LangItem::DynCall {
                once: false,
                arity: 1,
            },
        ),
        (
            "dyn_call_once_1",
            LangItem::DynCall {
                once: true,
                arity: 1,
            },
        ),
        (
            "dyn_call_mut_2",
            LangItem::DynCall {
                once: false,
                arity: 2,
            },
        ),
        (
            "dyn_call_once_2",
            LangItem::DynCall {
                once: true,
                arity: 2,
            },
        ),
        (
            "dyn_call_mut_3",
            LangItem::DynCall {
                once: false,
                arity: 3,
            },
        ),
        (
            "dyn_call_once_3",
            LangItem::DynCall {
                once: true,
                arity: 3,
            },
        ),
        ("dyn_drop_in_place", LangItem::DynDropInPlace),
        ("local_default", LangItem::LocalDefault),
        ("dyn_size_of", LangItem::DynSizeOf),
        ("dyn_align_of", LangItem::DynAlignOf),
        ("coerce_unsized", LangItem::CoerceUnsized),
        ("host_alloc", LangItem::HostAlloc),
        ("sample_between", LangItem::SampleBetween),
        ("random_range", LangItem::RandomRange),
        ("array_from_fn", LangItem::ArrayFromFn),
        ("panic_hook", LangItem::PanicHook),
        ("cmp_max", LangItem::CmpMax),
        ("cmp_min", LangItem::CmpMin),
        ("cmp_clamp", LangItem::CmpClamp),
        ("vec2", LangItem::Vec2),
        ("vec3", LangItem::Vec3),
        ("vec4", LangItem::Vec4),
        ("quat", LangItem::Quat),
        ("entity", LangItem::Entity),
        ("query_entity_error", LangItem::QueryEntityError),
        ("handle", LangItem::Handle),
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
        ("plugin", LangItem::Plugin),
        ("exit_code", LangItem::ExitCode),
        ("exit_code_report", LangItem::ExitCodeReport),
        ("send", LangItem::Send),
        ("sync", LangItem::Sync),
        ("const_ptr", LangItem::ConstPtr),
        ("mut_ptr", LangItem::MutPtr),
        ("lifecycle_add", LangItem::LifecycleAdd),
        ("lifecycle_insert", LangItem::LifecycleInsert),
        ("lifecycle_discard", LangItem::LifecycleDiscard),
        ("lifecycle_remove", LangItem::LifecycleRemove),
        ("lifecycle_despawn", LangItem::LifecycleDespawn),
        ("spawn_related_bundle", LangItem::SpawnRelatedBundle),
        ("bevy_spawn", LangItem::BevySpawn),
        ("query_with", LangItem::QueryWith),
        ("query_without", LangItem::QueryWithout),
        ("query_changed", LangItem::QueryChanged),
        ("query_added", LangItem::QueryAdded),
        ("query_or", LangItem::QueryOr),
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
    KeyCmp,
    Alloc,
    Free,
    Realloc,
    Random,
    Catch,
    PanicMessage,
    Exit,
    Abort,
    SizeOf,
    /// `size_of_val` and `align_of_val`: the size of what a reference
    /// points to, from its method table for a `dyn Trait` (or a struct
    /// ending in one).
    SizeOfVal,
    AlignOfVal,
    NeedsDrop,
    IsCopy,
    OverflowChecks,
    AlignOf,
    ArrayBytes,
    ArrayLen,
    Copy,
    Fill,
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
    AtomicLoad,
    AtomicStore,
    AtomicSwap,
    AtomicAdd,
    AtomicSub,
    AtomicAnd,
    AtomicOr,
    AtomicXor,
    AtomicCmpxchg,
    AtomicFence,
    Wait,
    Notify,
    Panicking,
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
        ("key_cmp", IntrinsicFn::KeyCmp),
        ("alloc", IntrinsicFn::Alloc),
        ("free", IntrinsicFn::Free),
        ("realloc", IntrinsicFn::Realloc),
        ("random", IntrinsicFn::Random),
        ("catch", IntrinsicFn::Catch),
        ("panic_message", IntrinsicFn::PanicMessage),
        ("exit", IntrinsicFn::Exit),
        ("abort", IntrinsicFn::Abort),
        ("size_of", IntrinsicFn::SizeOf),
        ("size_of_val", IntrinsicFn::SizeOfVal),
        ("align_of_val", IntrinsicFn::AlignOfVal),
        ("needs_drop", IntrinsicFn::NeedsDrop),
        ("is_copy", IntrinsicFn::IsCopy),
        ("overflow_checks", IntrinsicFn::OverflowChecks),
        ("align_of", IntrinsicFn::AlignOf),
        ("array_bytes", IntrinsicFn::ArrayBytes),
        ("array_len", IntrinsicFn::ArrayLen),
        ("copy", IntrinsicFn::Copy),
        ("fill", IntrinsicFn::Fill),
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
        ("atomic_load", IntrinsicFn::AtomicLoad),
        ("atomic_store", IntrinsicFn::AtomicStore),
        ("atomic_swap", IntrinsicFn::AtomicSwap),
        ("atomic_add", IntrinsicFn::AtomicAdd),
        ("atomic_sub", IntrinsicFn::AtomicSub),
        ("atomic_and", IntrinsicFn::AtomicAnd),
        ("atomic_or", IntrinsicFn::AtomicOr),
        ("atomic_xor", IntrinsicFn::AtomicXor),
        ("atomic_cmpxchg", IntrinsicFn::AtomicCmpxchg),
        ("atomic_fence", IntrinsicFn::AtomicFence),
        ("wait", IntrinsicFn::Wait),
        ("notify", IntrinsicFn::Notify),
        ("panicking", IntrinsicFn::Panicking),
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
    /// Of those, the ones copied whatever their type arguments are: an
    /// `impl<T> Copy for Id<T> {}` without a `T: Copy` bound.
    pub copy_any_args: std::collections::HashSet<DefId>,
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
    /// The structs and enums that derive `Component`.
    pub component_types: std::collections::HashSet<DefId>,
    /// The structs and enums that derive `Message`, `Event` or
    /// `EntityEvent`.
    pub sent_types: std::collections::HashSet<DefId>,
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
    /// Field privacy: each private field (by its struct and name, `"0"`
    /// for a tuple struct's first) and the module it's visible in, with
    /// that module's children.
    field_scopes: std::collections::HashMap<(DefId, String), u32>,
    /// Each module's parent.
    module_parents: Vec<Option<u32>>,
    /// The module each field access (`a.b`, by where `b` starts) is in.
    access_modules: std::collections::HashMap<u32, u32>,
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
    r.after_library = false;
    r.walk_items(&file.items, root);
    r.report_unused();
    collect_derives(&file.items, source, &mut r.out);
    r.finish_privacy();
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
    r.after_library = false;
    r.walk_items(items, root);
    r.report_unused();
    collect_derives(items, source, &mut r.out);
    r.finish_privacy();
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
    r.after_library = false;
    for (part, host) in [(before, false), (after, true)] {
        r.walking_host = host;
        r.walk_items(part, root);
    }
    r.walking_host = false;
    r.report_unused();
    for part in [before, after] {
        collect_derives(part, source, &mut r.out);
    }
    r.finish_privacy();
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
                    // (`#[wasi]` and `#[net]` declarations: see
                    // `collect_wasi`.)
                    let wasi = item.attrs.iter().any(|a| {
                        a.path.segments.last().is_some_and(|s| {
                            matches!(
                                s.ident.name.as_str(),
                                "wasi" | "net" | "thread" | "process" | "term" | "editor" | "ext"
                            )
                        })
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

/// Records the library's imports from the operating system: body-less
/// functions marked `#[wasi]`, named `__wasi_<function>`, and `#[net]`,
/// named `__net_<function>` (Oxeon's own, imported from `oxeon_net`, and
/// recorded as `oxeon_net/<function>`), and `#[thread]`, `#[process]` and
/// `#[term]`, the same way from `oxeon_thread`, `oxeon_process` and
/// `oxeon_term`.
fn collect_wasi(items: &[Item], out: &mut Resolution) {
    for item in items {
        // `#[ext = "test"] fn add(a: i32, b: i32) -> i32;`: a host
        // extension's function, imported from its module as
        // `oxeon_ext_test/add`.
        if let ItemKind::Fn(f) = &item.kind
            && f.body.is_none()
            && let Some(attr) = item.attrs.iter().find(|a| {
                a.path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident.name == "ext")
            })
        {
            let ext = match &attr.args {
                AttrArgs::Eq(e) => match &e.kind {
                    ExprKind::Lit(l) => Some(l.text.trim_matches('"').to_owned()),
                    _ => None,
                },
                _ => None,
            };
            match ext.filter(|n| oxeon_host::is_extension_name(n)) {
                Some(ext) => {
                    let name = &f.sig.name;
                    if let Some(def) = out.def_named(&name.name, name.span) {
                        out.wasi_fns.insert(
                            def,
                            format!("{}/{}", oxeon_host::extension_module(&ext), name.name),
                        );
                    }
                }
                None => out.diagnostics.push(Diagnostic::error(
                    "an extension's function says whose it is: `#[ext = \"name\"]`, a name of lowercase letters, digits and `_`",
                    attr.span,
                )),
            }
            continue;
        }
        let marked = |name: &str| {
            item.attrs
                .iter()
                .any(|a| a.path.segments.last().is_some_and(|s| s.ident.name == name))
        };
        match &item.kind {
            ItemKind::Fn(f)
                if f.body.is_none()
                    && (marked("wasi")
                        || marked("net")
                        || marked("thread")
                        || marked("process")
                        || marked("term")
                        || marked("editor")) =>
            {
                let name = &f.sig.name;
                if let Some(def) = out.def_named(&name.name, name.span) {
                    let import = if let Some(net) = name.name.strip_prefix("__net_") {
                        format!("oxeon_net/{net}")
                    } else if let Some(thread) = name.name.strip_prefix("__thread_") {
                        format!("oxeon_thread/{thread}")
                    } else if let Some(process) = name.name.strip_prefix("__process_") {
                        format!("oxeon_process/{process}")
                    } else if let Some(term) = name.name.strip_prefix("__term_") {
                        format!("oxeon_term/{term}")
                    } else if let Some(call) = name.name.strip_prefix("__editor_") {
                        // The editor's calls, for its plugins: given only by
                        // the editor's app (docs/EDITOR.md).
                        format!("oxeon_editor/{call}")
                    } else {
                        name.name.trim_start_matches("__wasi_").to_owned()
                    };
                    out.wasi_fns.insert(def, import);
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
    /// Whether the field `name` of the struct `owner` can be used by the
    /// field access whose name starts at `at`, as in Rust: a public field
    /// anywhere, a private one in its module and that module's children.
    pub fn field_visible_at(&self, owner: DefId, name: &str, at: u32) -> bool {
        match self.access_modules.get(&at) {
            Some(&from) => self.field_visible_from(owner, name, from),
            None => true,
        }
    }

    fn field_visible_from(&self, owner: DefId, name: &str, from: u32) -> bool {
        let Some(&scope) = self.field_scopes.get(&(owner, name.to_string())) else {
            return true;
        };
        let mut m = Some(from);
        while let Some(id) = m {
            if id == scope {
                return true;
            }
            m = self.module_parents.get(id as usize).copied().flatten();
        }
        false
    }

    /// Whether values of the struct or enum `d` are copied whatever its
    /// type arguments are: raw pointers (`*const T` is `Copy` for any `T`,
    /// as in Rust), where a derived `Copy` needs the arguments to be.
    pub fn copy_whatever_args(&self, d: DefId) -> bool {
        Some(d) == self.lang(LangItem::ConstPtr)
            || Some(d) == self.lang(LangItem::MutPtr)
            || self.copy_any_args.contains(&d)
    }

    /// The library's lang item `item`, if the library has it.
    pub fn lang(&self, item: LangItem) -> Option<DefId> {
        self.lang_items.get(&item).copied()
    }

    /// How many variants the enum `variant` is in has.
    pub fn variant_count(&self, variant: DefId) -> usize {
        let parent = self.def(variant).parent;
        self.defs
            .iter()
            .filter(|d| d.kind == DefKind::Variant && d.parent == parent)
            .count()
    }

    /// Whether `def` is an auto trait, `Send` or `Sync`: one a type has by
    /// what it's made of, unless an impl says otherwise.
    pub fn is_auto_trait(&self, def: DefId) -> bool {
        self.lang(LangItem::Send) == Some(def) || self.lang(LangItem::Sync) == Some(def)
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
        ("Component", &mut out.component_types),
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
        (
            &["Message", "Event", "EntityEvent"][..],
            &mut out.sent_types,
        ),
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
    /// The game's items a mod sees without importing them: `host`'s, but
    /// those only `bevy::` has (`#[oxeon_host_only]`). They're collected
    /// and walked in this module, so the game's code means the game's
    /// types; the root looks here last, after its own items, imports and
    /// globs, so a mod's own `Health` shadows the game's, as a module's
    /// item shadows a glob import in Rust.
    game: Option<ModId>,
    /// Collecting the root's items after the library's module.
    after_library: bool,
    /// Collecting a game item only `bevy::` has (`#[oxeon_host_only]`):
    /// Bevy's `Result`, which a mod gets from `use bevy::prelude::*`.
    host_only: bool,
    /// Walking the game's items: for privacy, they're in `host`.
    walking_host: bool,
    /// Primitive types with methods, by name.
    primitives: HashMap<String, DefId>,
    /// Variants, fields and associated items of a type or trait.
    members: HashMap<DefId, Names>,
    impls: Vec<PendingImpl<'a>>,
    /// Each type alias's type, and the module it's written in: an impl
    /// for an alias (`impl Ext for Result<T>`, with `Result` an alias) is
    /// the aliased type's.
    alias_targets: HashMap<DefId, (&'a oxeon_syntax::ast::Ty, ModId)>,
    /// `#[macro_export]` macros: in the crate root's macro namespace, so
    /// an import of their name there is E0255. Others are textual.
    exported_macros: HashSet<DefId>,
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

mod collect;
mod paths;
mod report;
mod walk;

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
    best_match(name, candidates.iter().map(String::as_str), false)
}

/// The candidate closest to `name`, as rustc's `find_best_match_for_name`
/// picks it: one that differs only in case; else the nearest by edit
/// distance (a swap of two letters counting one), within a third of the
/// name's length; else one with the same words in another order
/// (`max_len` for `len_max`). With `substrings` (methods, as rustc's),
/// a candidate the name contains or extends scores better (`len` for
/// `lenght`). Ties go to the first by name. Names starting with `__` (the
/// library's own) are never suggested.
pub(crate) fn best_match<'c>(
    name: &str,
    candidates: impl IntoIterator<Item = &'c str>,
    substrings: bool,
) -> Option<&'c str> {
    let mut candidates: Vec<&str> = candidates
        .into_iter()
        .filter(|c| !c.starts_with("__") && *c != name)
        .collect();
    candidates.sort_unstable();
    candidates.dedup();
    let upper = name.to_uppercase();
    if let Some(c) = candidates.iter().find(|c| c.to_uppercase() == upper) {
        return Some(c);
    }
    let limit = name.chars().count().max(3) / 3;
    let score = |c: &str| {
        if substrings {
            distance_with_substrings(name, c, limit)
        } else {
            edit_distance(name, c, limit)
        }
    };
    let best = candidates
        .iter()
        .filter_map(|c| Some((score(c)?, *c)))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c);
    if best.is_some() {
        return best;
    }
    let words = |s: &str| {
        let mut w: Vec<String> = s.split('_').map(str::to_lowercase).collect();
        w.sort();
        w
    };
    let mine = words(name);
    candidates.into_iter().find(|c| words(c) == mine)
}

/// The edit distance between `a` and `b` (Damerau's: inserting, deleting
/// or changing a char, or swapping two next to each other), if it's at
/// most `limit`. Counted in chars.
fn edit_distance(a: &str, b: &str, limit: usize) -> Option<usize> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    (d[n][m] <= limit).then_some(d[n][m])
}

/// rustc's `edit_distance_with_substrings`: the distance less the
/// difference in length, so that one name inside the other scores well,
/// unless one is less than half as long as the other.
fn distance_with_substrings(a: &str, b: &str, limit: usize) -> Option<usize> {
    let (n, m) = (a.chars().count(), b.chars().count());
    let big_difference = n * 2 < m || m * 2 < n;
    let difference = n.abs_diff(m);
    let distance = edit_distance(a, b, limit + difference)?;
    let score = distance - difference;
    let score = if score == 0 && difference > 0 && !big_difference {
        1
    } else if !big_difference {
        score + difference.div_ceil(2)
    } else {
        score + difference
    };
    (score <= limit).then_some(score)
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
const BUILTIN_CRATES: &[&str] = &["rand", "native_tls", "crossterm"];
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

/// Bevy's names the compiler knows without the game's items declaring
/// them: system parameters and schedules (see `check::items::lower_bevy`;
/// query filters are the library's, `library/bevy/types.ox`). Known wherever the game's items are (a
/// mod's, a game's), bare or under `bevy::`.
const BEVY_KNOWN: &[&str] = &[
    "Res",
    "ResMut",
    "Local",
    "Query",
    "MessageReader",
    "Startup",
    "PreUpdate",
    "Update",
    "PostUpdate",
    "FixedPreUpdate",
    "FixedUpdate",
    "FixedPostUpdate",
    "Last",
];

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
