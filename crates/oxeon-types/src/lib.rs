//! Name resolution, type checking and trait solving.
//!
//! Pipeline position: **AST → typed HIR**. See `docs/ROADMAP.md`, milestone M2.
//!
//! Done so far: name resolution ([`resolve`]) and a first slice of type
//! checking ([`check`]).
//!
//! Generics are monomorphized by default; `dyn Trait` gives shared code.
//! Types visible to mods also come from the host's Bevy `TypeRegistry`
//! (via generated bindings), so the checker must treat host types as
//! external, opaque-layout declarations.

pub mod check;
pub mod features;
pub mod prelude;
pub mod resolve;

pub use check::{
    ArrayFn, AssocValue, CheckedLibrary, FloatTy, IntTy, QueryFilter, SliceFrom, TraitImpl, Ty,
    TypeckResults, arg_kind, check, check_library, check_on, check_with, dyn_text_method,
    fmt_method, is_entity, is_glam, normalize_with,
};
pub use resolve::{
    Completion, Def, DefId, DefKind, ImplInfo, IntrinsicFn, LangItem, LibraryResolution, ParamInfo,
    Reference, Resolution, complete_at, is_primitive, resolve, resolve_library, resolve_on,
};

/// The compiler's hash maps and sets: with a fast hash (foldhash), since
/// names and spans are hashed for nearly every lookup. Not resistant to
/// crafted collisions; nothing a program contains can make that worse
/// than slow.
pub mod fast {
    pub type HashMap<K, V> = std::collections::HashMap<K, V, foldhash::fast::RandomState>;
    pub type HashSet<K> = std::collections::HashSet<K, foldhash::fast::RandomState>;
}
