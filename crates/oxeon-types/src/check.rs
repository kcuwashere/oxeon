//! Type checking, first slice.
//!
//! Infers and checks types inside function bodies for the core language:
//! primitives, structs, enums, tuples, references, arrays and slices,
//! functions and methods on types defined in the file, `let`, operators,
//! `if`/`match`/loops, struct literals and field access.
//!
//! Anything defined outside the file (the game's bindings, `std`, other
//! crates) gets [`Ty::Unknown`], which is compatible with every type. So,
//! like the name resolver, the checker only reports what it can be sure
//! about; unknown types never cause errors.
//!
//! Not yet: generic instantiation (generic parameters seen from outside a
//! function are unknown), traits beyond method lookup, closures (their
//! bodies are checked, their types are unknown), and the borrow checker.

use crate::fast::{HashMap, HashSet};

use oxeon_diagnostics::{Diagnostic, Span};
use oxeon_syntax::ast::{
    self, BinaryOp, ExprKind, LitKind, Mutability, PatKind, StmtKind, TyKind, UnaryOp,
};
use oxeon_syntax::format;
use oxeon_syntax::visit::{self, Visitor};

use crate::resolve::{DefId, DefKind, LangItem, Reference, Resolution};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntTy {
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
}

const INT_NAMES: &[(IntTy, &str)] = &[
    (IntTy::I8, "i8"),
    (IntTy::I16, "i16"),
    (IntTy::I32, "i32"),
    (IntTy::I64, "i64"),
    (IntTy::I128, "i128"),
    (IntTy::Isize, "isize"),
    (IntTy::U8, "u8"),
    (IntTy::U16, "u16"),
    (IntTy::U32, "u32"),
    (IntTy::U64, "u64"),
    (IntTy::U128, "u128"),
    (IntTy::Usize, "usize"),
];

impl IntTy {
    pub fn name(self) -> &'static str {
        INT_NAMES
            .iter()
            .find(|(t, _)| *t == self)
            .map(|(_, n)| *n)
            .expect("every int type is named")
    }

    pub fn from_name(name: &str) -> Option<Self> {
        INT_NAMES.iter().find(|(_, n)| *n == name).map(|(t, _)| *t)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FloatTy {
    F32,
    F64,
}

/// A query filter the language knows: `With<T>`, `Without<T>`,
/// `Changed<T>`, `Added<T>`; or [`Other`](Self::Other), any other type
/// written as a filter (kept as written, so code generation refuses the
/// system rather than run it unfiltered).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueryFilter {
    With,
    Without,
    Changed,
    Added,
    Other,
    /// Not a filter: marks a `MessageReader<T>` (lowered as a query over
    /// its messages), which isn't `Copy` (copies would share its cursor).
    Reader,
    /// Not a filter: marks a query with an item not known to be read-only
    /// (anything but `&T`, `Entity`, `Option` and tuples of those), which
    /// isn't `Copy`, as Bevy's isn't unless its data is `ReadOnlyQueryData`.
    NotCopy,
}

impl QueryFilter {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "With" => Self::With,
            "Without" => Self::Without,
            "Changed" => Self::Changed,
            "Added" => Self::Added,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::With => "With",
            Self::Without => "Without",
            Self::Changed => "Changed",
            Self::Added => "Added",
            Self::Other | Self::Reader | Self::NotCopy => "",
        }
    }

    /// Whether it marks the query rather than filtering its rows.
    pub fn is_marker(self) -> bool {
        matches!(self, Self::Reader | Self::NotCopy)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Int(IntTy),
    Float(FloatTy),
    Bool,
    Char,
    Str,
    Unit,
    /// The type of expressions that never finish: `return`, `break`, ...
    Never,
    /// A struct or enum defined in the file, with its type arguments
    /// (`Option<i32>` is `Adt(Option, [i32])`).
    Adt(DefId, Vec<Ty>),
    Tuple(Vec<Ty>),
    Ref(bool, Box<Ty>),
    /// `[T; N]`: `N` values of type `T` in a row, laid out like a tuple.
    /// The length is [`ARRAY_LEN_UNKNOWN`] when it isn't a number the
    /// compiler can work out (code using it isn't compiled).
    Array(Box<Ty>, u64),
    Slice(Box<Ty>),
    /// `a..b` and friends, with their element type.
    Range(Box<Ty>),
    /// A function, method or tuple constructor, as a value: a type of its
    /// own, with no runtime value, so calling it is a direct call. Its
    /// generic arguments are in [`TypeckResults::signature`]'s order
    /// (empty for a callee, whose arguments are the call's).
    FnDef(DefId, Vec<Ty>),
    /// `fn(i32) -> i32`: a pointer to any function with that signature
    /// (an index into the module's function table).
    FnPtr(Vec<Ty>, Box<Ty>),
    /// Bevy's `Query<(&mut A, &B), F>`: the components each item borrows,
    /// with whether each is mutable, and its filters `F` in order (none
    /// for `()`). Filters are part of the type, as in rustc: a
    /// `Query<&A, With<B>>` isn't a `Query<&A>`.
    Query(Vec<(bool, Ty)>, Vec<(QueryFilter, Ty)>),
    /// A generic parameter, or `Self` inside a trait.
    Param(DefId),
    /// The type of one closure expression, by the start of its span, with
    /// the generic arguments of the function it's in (one for each of
    /// [`ClosureInfo::generics`]; none outside generic code). Its signature
    /// and captures are in [`TypeckResults::closures`], in terms of those
    /// generics: each instance of a generic function has its own closure
    /// type.
    Closure(u32, Vec<Ty>),
    /// The prelude's `Box<T>`: a pointer that owns its value. It's laid out
    /// like a reference (`Box<dyn Trait>` like `&dyn Trait`), but moved, not
    /// copied.
    Box(Box<Ty>),
    /// `dyn Trait`, behind a reference: `&dyn Shape` is a pointer to some
    /// type implementing the trait, plus that type's method table. With the
    /// trait's arguments: for `dyn Fn(A, B) -> R`, the tuple `(A, B)` and
    /// `R` (as Rust's `Fn<(A, B), Output = R>`). And the auto traits it
    /// lists (`dyn Fn() + Send`).
    Dyn(DefId, Vec<Ty>, AutoTraits),
    /// An associated type of a type: `I::Item` or `Self::Item`, with the
    /// trait's declaration of it. It stands for itself inside generic code,
    /// and becomes the impl's type once the type is known
    /// ([`TypeckResults::normalize`]).
    Assoc(Box<Ty>, DefId),
    /// An inference variable (only during checking).
    Infer(u32),
    /// Defined outside the file, or not inferable yet. Compatible with
    /// everything.
    Unknown,
}

/// A type alias: what it stands for, its parameters, and their defaults.
type AliasDef = (ast::Ty, Vec<DefId>, Vec<Option<ast::Ty>>);

/// A call of a function with bounded type parameters: the function, its
/// generics, their variables at this call, and the call's span.
struct BoundedCall {
    def: DefId,
    generics: Vec<DefId>,
    map: HashMap<DefId, Ty>,
    span: Span,
}

/// Whether two array lengths can be the same type's (an unknown length
/// matches any).
fn lengths_match(a: u64, b: u64) -> bool {
    a == b || a == ARRAY_LEN_UNKNOWN || b == ARRAY_LEN_UNKNOWN
}

/// The auto traits a `dyn` type lists: `Send` and `Sync` (`dyn Fn() +
/// Send`). They don't make another type: equality and hashing ignore them,
/// as code generation does, and the checker checks them where a value is
/// made into a `dyn` and where a bound asks for one.
/// An array's own function ([`TypeckResults::array_fns`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayFn {
    /// `a.map(f)`.
    Map,
    /// `a.each_ref()`, or `a.each_mut()` if `true`.
    EachRef(bool),
    /// `std::array::from_fn(f)`.
    FromFn,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AutoTraits(pub u8);

impl AutoTraits {
    pub const SEND: u8 = 1;
    pub const SYNC: u8 = 2;
    /// A lifetime bound other than `'static` (`dyn FnMut(i32) + 'a`,
    /// `+ '_`): the value may hold borrows that live that long. Without
    /// one, a `Box<dyn Trait>` is `'static`.
    pub const BORROWS: u8 = 4;
    pub fn send(self) -> bool {
        self.0 & Self::SEND != 0
    }
    pub fn sync(self) -> bool {
        self.0 & Self::SYNC != 0
    }
    pub fn borrows(self) -> bool {
        self.0 & Self::BORROWS != 0
    }
}

impl PartialEq for AutoTraits {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for AutoTraits {}

impl std::hash::Hash for AutoTraits {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

/// The length of an array whose length isn't known (see [`Ty::Array`]).
pub const ARRAY_LEN_UNKNOWN: u64 = u64::MAX;

/// `declared` with the array lengths it leaves to infer (`[T; _]`) taken
/// from `actual`, where the two have the same shape.
pub(crate) fn fill_array_lengths(declared: &Ty, actual: &Ty) -> Ty {
    let all = |xs: &[Ty], ys: &[Ty]| -> Option<Vec<Ty>> {
        (xs.len() == ys.len()).then(|| {
            xs.iter()
                .zip(ys)
                .map(|(x, y)| fill_array_lengths(x, y))
                .collect()
        })
    };
    match (declared, actual) {
        (Ty::Array(x, n), Ty::Array(y, m)) => {
            let n = if *n == ARRAY_LEN_UNKNOWN { *m } else { *n };
            Ty::Array(Box::new(fill_array_lengths(x, y)), n)
        }
        (Ty::Ref(a, x), Ty::Ref(_, y)) => Ty::Ref(*a, Box::new(fill_array_lengths(x, y))),
        (Ty::Box(x), Ty::Box(y)) => Ty::Box(Box::new(fill_array_lengths(x, y))),
        (Ty::Slice(x), Ty::Slice(y)) => Ty::Slice(Box::new(fill_array_lengths(x, y))),
        (Ty::Tuple(xs), Ty::Tuple(ys)) => all(xs, ys).map_or_else(|| declared.clone(), Ty::Tuple),
        (Ty::Adt(d, xs), Ty::Adt(e, ys)) if d == e => {
            all(xs, ys).map_or_else(|| declared.clone(), |ts| Ty::Adt(*d, ts))
        }
        _ => declared.clone(),
    }
}

impl Ty {
    /// Whether a query by value moves rather than copies: Bevy's `Query`
    /// is `Copy` only when its data is read-only (copies of one that
    /// writes would both write its rows), and a `MessageReader` never is
    /// (copies would share its cursor). Conservative: an item not known to
    /// be read-only counts as writing.
    pub fn query_moves(&self) -> bool {
        matches!(self, Ty::Query(items, filters)
            if items.iter().any(|(m, _)| *m)
                || filters.iter().any(|(f, _)| f.is_marker()))
    }

    /// Whether the type contains no [`Ty::Unknown`] or unsolved variables.
    pub fn is_known(&self) -> bool {
        match self {
            Ty::Unknown | Ty::Infer(_) => false,
            Ty::Tuple(ts) | Ty::Adt(_, ts) | Ty::Dyn(_, ts, _) | Ty::Closure(_, ts) => {
                ts.iter().all(Ty::is_known)
            }
            Ty::Query(items, filters) => {
                items.iter().all(|(_, t)| t.is_known()) && filters.iter().all(|(_, t)| t.is_known())
            }
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                t.is_known()
            }
            Ty::Assoc(t, _) => t.is_known(),
            Ty::FnDef(_, ts) => ts.iter().all(Ty::is_known),
            Ty::FnPtr(ps, r) => ps.iter().all(Ty::is_known) && r.is_known(),
            _ => true,
        }
    }

    /// Whether the type contains an associated type not yet resolved
    /// (`I::Item`).
    pub fn mentions_assoc(&self) -> bool {
        match self {
            Ty::Assoc(..) => true,
            Ty::Tuple(ts)
            | Ty::Adt(_, ts)
            | Ty::Dyn(_, ts, _)
            | Ty::Closure(_, ts)
            | Ty::FnDef(_, ts) => ts.iter().any(Ty::mentions_assoc),
            Ty::Query(items, filters) => {
                items.iter().any(|(_, t)| t.mentions_assoc())
                    || filters.iter().any(|(_, t)| t.mentions_assoc())
            }
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                t.mentions_assoc()
            }
            Ty::FnPtr(ps, r) => ps.iter().any(Ty::mentions_assoc) || r.mentions_assoc(),
            _ => false,
        }
    }

    pub fn display(&self, res: &Resolution) -> String {
        match self {
            Ty::Int(i) => i.name().to_owned(),
            Ty::Float(FloatTy::F32) => "f32".to_owned(),
            Ty::Float(FloatTy::F64) => "f64".to_owned(),
            Ty::Bool => "bool".to_owned(),
            Ty::Char => "char".to_owned(),
            Ty::Str => "str".to_owned(),
            Ty::Unit => "()".to_owned(),
            Ty::Never => "!".to_owned(),
            // The library's structs for raw pointers, as Rust writes them.
            Ty::Adt(d, args)
                if args.len() == 1
                    && (Some(*d) == res.lang(LangItem::ConstPtr)
                        || Some(*d) == res.lang(LangItem::MutPtr)) =>
            {
                let m = if Some(*d) == res.lang(LangItem::MutPtr) {
                    "mut"
                } else {
                    "const"
                };
                format!("*{m} {}", args[0].display(res))
            }
            Ty::Adt(d, args) if !args.is_empty() => format!(
                "{}<{}>",
                res.def(*d).name,
                args.iter()
                    .map(|t| t.display(res))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ty::Adt(d, _) | Ty::Param(d) => res.def(*d).name.clone(),
            Ty::FnDef(d, _) => format!("fn {}", res.def(*d).name),
            Ty::FnPtr(ps, r) => {
                let ps: Vec<String> = ps.iter().map(|t| t.display(res)).collect();
                match r.as_ref() {
                    Ty::Unit => format!("fn({})", ps.join(", ")),
                    r => format!("fn({}) -> {}", ps.join(", "), r.display(res)),
                }
            }
            Ty::Tuple(ts) if ts.len() == 1 => format!("({},)", ts[0].display(res)),
            Ty::Tuple(ts) => format!(
                "({})",
                ts.iter()
                    .map(|t| t.display(res))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ty::Ref(true, t) => format!("&mut {}", t.display(res)),
            Ty::Ref(false, t) => format!("&{}", t.display(res)),
            Ty::Box(t) => format!("Box<{}>", t.display(res)),
            Ty::Array(t, n) if *n == ARRAY_LEN_UNKNOWN => format!("[{}; _]", t.display(res)),
            Ty::Array(t, n) => format!("[{}; {n}]", t.display(res)),
            Ty::Slice(t) => format!("[{}]", t.display(res)),
            Ty::Range(t) => format!("Range<{}>", t.display(res)),
            // As rustc shows it: `Query<'_, '_, &A, With<B>>`.
            // A reader as Bevy's: `MessageReader<'_, '_, Hit>`.
            Ty::Query(items, filters) if filters.iter().any(|(f, _)| *f == QueryFilter::Reader) => {
                let msg = items.first().map_or(String::new(), |(_, t)| t.display(res));
                format!("MessageReader<'_, '_, {msg}>")
            }
            Ty::Query(items, filters) => {
                let items: Vec<String> = items
                    .iter()
                    .map(|(m, t)| {
                        // `Entity` and `Option<&T>` are items by value.
                        if is_entity(t, res)
                            || matches!(t, Ty::Adt(d, _) if res.lang(LangItem::Option) == Some(*d))
                        {
                            t.display(res)
                        } else {
                            format!("&{}{}", if *m { "mut " } else { "" }, t.display(res))
                        }
                    })
                    .collect();
                let filters: Vec<String> = filters
                    .iter()
                    .filter(|(f, _)| !f.is_marker())
                    .map(|(f, t)| match f {
                        QueryFilter::Other => t.display(res),
                        f => format!("{}<{}>", f.name(), t.display(res)),
                    })
                    .collect();
                let one_or_tuple = |xs: &[String]| {
                    if xs.len() == 1 {
                        xs[0].clone()
                    } else {
                        format!("({})", xs.join(", "))
                    }
                };
                if filters.is_empty() {
                    format!("Query<'_, '_, {}>", one_or_tuple(&items))
                } else {
                    format!(
                        "Query<'_, '_, {}, {}>",
                        one_or_tuple(&items),
                        one_or_tuple(&filters)
                    )
                }
            }
            Ty::Closure(..) => "{closure}".to_owned(),
            Ty::Dyn(t, args, auto) => {
                let principal = match args.as_slice() {
                    [Ty::Tuple(ps), r] => {
                        let ps: Vec<String> = ps.iter().map(|p| p.display(res)).collect();
                        let r = match r {
                            Ty::Unit => String::new(),
                            r => format!(" -> {}", r.display(res)),
                        };
                        format!("dyn {}({}){r}", res.def(*t).name, ps.join(", "))
                    }
                    _ => format!("dyn {}", res.def(*t).name),
                };
                let send = if auto.send() { " + Send" } else { "" };
                let sync = if auto.sync() { " + Sync" } else { "" };
                format!("{principal}{send}{sync}")
            }
            Ty::Assoc(t, d) => format!("{}::{}", t.display(res), res.def(*d).name),
            Ty::Infer(_) | Ty::Unknown => "_".to_owned(),
        }
    }

    /// Replaces generic parameters with the types in `map`.
    pub fn subst(&self, map: &HashMap<DefId, Ty>) -> Ty {
        if map.is_empty() {
            return self.clone();
        }
        match self {
            Ty::Param(d) => map.get(d).cloned().unwrap_or(Ty::Param(*d)),
            Ty::Adt(d, args) => Ty::Adt(*d, args.iter().map(|t| t.subst(map)).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| t.subst(map)).collect()),
            Ty::Ref(m, t) => Ty::Ref(*m, Box::new(t.subst(map))),
            Ty::Box(t) => Ty::Box(Box::new(t.subst(map))),
            Ty::Array(t, n) => Ty::Array(Box::new(t.subst(map)), *n),
            Ty::Slice(t) => Ty::Slice(Box::new(t.subst(map))),
            Ty::Range(t) => Ty::Range(Box::new(t.subst(map))),
            Ty::Query(items, filters) => Ty::Query(
                items.iter().map(|(m, t)| (*m, t.subst(map))).collect(),
                filters.iter().map(|(f, t)| (*f, t.subst(map))).collect(),
            ),
            Ty::Assoc(t, d) => Ty::Assoc(Box::new(t.subst(map)), *d),
            Ty::Closure(id, args) => Ty::Closure(*id, args.iter().map(|t| t.subst(map)).collect()),
            Ty::FnDef(d, args) => Ty::FnDef(*d, args.iter().map(|t| t.subst(map)).collect()),
            Ty::FnPtr(ps, r) => Ty::FnPtr(
                ps.iter().map(|t| t.subst(map)).collect(),
                Box::new(r.subst(map)),
            ),
            Ty::Dyn(d, args, auto) => {
                Ty::Dyn(*d, args.iter().map(|t| t.subst(map)).collect(), *auto)
            }
            t => t.clone(),
        }
    }

    /// The type behind any references and boxes (auto-deref).
    fn strip_refs(&self) -> &Ty {
        match self {
            Ty::Ref(_, t) | Ty::Box(t) => t.strip_refs(),
            t => t,
        }
    }
}

/// Whether `ty` is Bevy's `Entity` (from the host bindings), which queries
/// yield by value rather than by reference.
pub fn is_entity(ty: &Ty, res: &Resolution) -> bool {
    matches!(ty, Ty::Adt(d, _) if res.lang(LangItem::Entity) == Some(*d))
}

/// A closure's parameter and return types, and the places it captures with
/// their types: by variable, in the order they're first used, then in the
/// order the fields are declared, which is the order they drop in.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosureInfo {
    /// The generic parameters of the function the closure is in, in a fixed
    /// order (by id): what [`Ty::Closure`]'s arguments stand for.
    pub generics: Vec<DefId>,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub captures: Vec<Capture>,
    /// Calling it changes what it captured (Rust's `FnMut`), so its variable
    /// must be `mut`. Known with the captures.
    pub changes: bool,
    /// For each parameter: whether what it points to has lifetimes of the
    /// closure's own, which only `'static` outlives (rustc's late-bound
    /// regions): a reference written without a lifetime inside the
    /// reference the parameter is (`|x: &mut Vec<&str>|`), in a closure no
    /// `Fn` bound gives a signature (`let f = |..| ..;`).
    pub own_lifetimes: Vec<bool>,
    /// For each parameter: whether it is a reference written without a
    /// lifetime (`|k: &Vec<&'static str>|`) in such a closure: its own
    /// lifetime too, so its argument's borrow goes into no other parameter
    /// (only what's behind it may, `x.extend(k.iter().copied())`).
    pub own_ref: Vec<bool>,
    /// For each parameter: whether its type was left out (`|x|`), so its
    /// lifetimes are the caller's.
    pub untyped: Vec<bool>,
}

/// A place a closure uses from outside it: a variable, or a part of one
/// (`p.a`). A closure may capture several parts of a variable, none of them
/// in another.
#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    /// The variable.
    pub def: DefId,
    /// The way from the variable to the place: empty for all of it.
    pub path: Vec<CaptureStep>,
    /// The place's type.
    pub ty: Ty,
    pub mode: CaptureMode,
    /// A `Mut` capture of a `&mut` reference not declared `mut`, changed
    /// only through it (`r.v.push(1)`, `r.n += 1`): Rust's unique borrow,
    /// which doesn't need the variable to be `mut`.
    pub unique: bool,
}

/// A step from a variable to a part of it ([`Capture::path`]).
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureStep {
    /// What a reference or a box points at.
    Deref,
    /// A struct's or tuple's field, its position in the declaration and its
    /// type.
    Field { name: String, index: usize, ty: Ty },
    /// An enum with one variant, seen as that variant (a field follows).
    Variant(DefId),
}

/// How a closure captures a place, as in Rust: by reference, by mutable
/// reference when it changes it, or by value for a `move` closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Ref,
    Mut,
    Value,
}

/// An impl's associated type: in `impl Iterator for Counter { type Item =
/// i32; }`, the trait's `Item`, `Counter`, and `i32`. Generic impls have
/// their parameters in `self_ty` and `value`.
#[derive(Debug, Clone, PartialEq)]
pub struct AssocValue {
    /// The trait's declaration (`type Item;`).
    pub decl: DefId,
    pub self_ty: Ty,
    pub value: Ty,
    /// The impl's bounds fixing a parameter's associated type, which
    /// decide parameters `self_ty` doesn't have: in `impl<'a, I:
    /// Iterator<Item = &'a T>, T> Iterator for Copied<I>`, `(I, Item, &T)`.
    pub wheres: Vec<(DefId, DefId, Ty)>,
}

/// `ty` with the associated types of known types replaced by their impls'
/// (`Counter::Item` is `i32`).
pub fn normalize_with(values: &[AssocValue], ty: &Ty) -> Ty {
    let n = |t: &Ty| normalize_with(values, t);
    match ty {
        Ty::Assoc(t, decl) => {
            let t = n(t);
            // A type's own impl first; a blanket impl's (`impl<I: Iterator>
            // IntoIterator for I`) only for a type that's known, as a
            // generic parameter's may come from another impl.
            let blanket = |v: &&AssocValue| matches!(v.self_ty, Ty::Param(_));
            let known = !matches!(t, Ty::Param(_) | Ty::Assoc(..) | Ty::Infer(_) | Ty::Unknown);
            let values: Vec<&AssocValue> = values.iter().filter(|v| v.decl == *decl).collect();
            let own = values.iter().filter(|v| !blanket(v));
            let blankets = values.iter().filter(|v| known && blanket(v));
            for v in own.chain(blankets) {
                let mut map = HashMap::default();
                if match_ty(&v.self_ty, &t, &mut map) {
                    for (p, decl, fixed) in &v.wheres {
                        if let Some(arg) = map.get(p).cloned() {
                            let actual = n(&Ty::Assoc(Box::new(arg), *decl));
                            match_ty(fixed, &actual, &mut map);
                        }
                    }
                    return n(&v.value.subst(&map));
                }
            }
            Ty::Assoc(Box::new(t), *decl)
        }
        Ty::Adt(d, args) => Ty::Adt(*d, args.iter().map(n).collect()),
        Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(n).collect()),
        Ty::Ref(m, t) => Ty::Ref(*m, Box::new(n(t))),
        Ty::Box(t) => Ty::Box(Box::new(n(t))),
        Ty::Array(t, len) => Ty::Array(Box::new(n(t)), *len),
        Ty::Slice(t) => Ty::Slice(Box::new(n(t))),
        Ty::Range(t) => Ty::Range(Box::new(n(t))),
        Ty::Query(items, filters) => Ty::Query(
            items.iter().map(|(m, t)| (*m, n(t))).collect(),
            filters.iter().map(|(f, t)| (*f, n(t))).collect(),
        ),
        Ty::FnDef(d, args) => Ty::FnDef(*d, args.iter().map(n).collect()),
        Ty::FnPtr(ps, r) => Ty::FnPtr(ps.iter().map(n).collect(), Box::new(n(r))),
        Ty::Dyn(d, args, auto) => Ty::Dyn(*d, args.iter().map(n).collect(), *auto),
        t => t.clone(),
    }
}

/// Whether `ty` is an instance of `pattern`, whose generic parameters are
/// bound in `map`.
pub fn match_ty(pattern: &Ty, ty: &Ty, map: &mut HashMap<DefId, Ty>) -> bool {
    match (pattern, ty) {
        (Ty::Param(p), t) => match map.get(p) {
            Some(bound) => bound == t,
            None => {
                map.insert(*p, t.clone());
                true
            }
        },
        (Ty::Adt(a, xs), Ty::Adt(b, ys)) => {
            a == b && xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| match_ty(x, y, map))
        }
        (Ty::Tuple(xs), Ty::Tuple(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| match_ty(x, y, map))
        }
        (Ty::Dyn(a, xs, _), Ty::Dyn(b, ys, _)) => {
            a == b && xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| match_ty(x, y, map))
        }
        (Ty::Ref(m1, x), Ty::Ref(m2, y)) => m1 == m2 && match_ty(x, y, map),
        (Ty::Array(x, a), Ty::Array(y, b)) => lengths_match(*a, *b) && match_ty(x, y, map),
        (Ty::Box(x), Ty::Box(y)) | (Ty::Slice(x), Ty::Slice(y)) | (Ty::Range(x), Ty::Range(y)) => {
            match_ty(x, y, map)
        }
        (Ty::FnPtr(xs, a), Ty::FnPtr(ys, b)) => {
            xs.len() == ys.len()
                && xs.iter().zip(ys).all(|(x, y)| match_ty(x, y, map))
                && match_ty(a, b, map)
        }
        (a, b) => a == b,
    }
}

/// An impl of a trait: which trait, with which arguments, for which type,
/// and its methods. Code generation picks the impl a call of a trait method
/// is for by matching these against the call's types.
#[derive(Debug, Clone, PartialEq)]
pub struct TraitImpl {
    pub trait_: DefId,
    /// The trait's arguments (`i32` in `impl Sum<i32> for i32`), in terms
    /// of the impl's parameters.
    pub trait_args: Vec<Ty>,
    pub self_ty: Ty,
    /// The impl's type parameters, in order.
    pub generics: Vec<DefId>,
    /// Its methods, by name.
    pub methods: Vec<(String, DefId)>,
    /// `impl !Send for Rc<T>`: the type doesn't implement it.
    pub negative: bool,
    /// Its bounds deciding parameters `self_ty` doesn't have, as in
    /// [`AssocValue::wheres`].
    pub wheres: Vec<(DefId, DefId, Ty)>,
}

impl TraitImpl {
    /// Matches the impl to `self_ty` (into `map`), then its other
    /// parameters through its bounds (`T` from `I: Iterator<Item = &'a T>`).
    pub fn match_self(
        &self,
        self_ty: &Ty,
        values: &[AssocValue],
        map: &mut HashMap<DefId, Ty>,
    ) -> bool {
        if !match_ty(&self.self_ty, self_ty, map) {
            return false;
        }
        for (p, decl, fixed) in &self.wheres {
            if let Some(arg) = map.get(p).cloned() {
                let actual = normalize_with(values, &Ty::Assoc(Box::new(arg), *decl));
                match_ty(fixed, &actual, map);
            }
        }
        true
    }
}

/// What a slice was made from, where the checker found a coercion to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceFrom {
    /// `&v` for a `v: Vec<T>` (`as_slice()`).
    Vec,
    /// `&a` for an `a: [T; N]`: its address, and `N`.
    Array(u64),
}

/// What the checker learned about a file.
#[derive(Debug, Default, PartialEq)]
pub struct TypeckResults {
    /// The type of each expression, by span.
    pub expr_types: HashMap<Span, Ty>,
    /// The type of each variable and parameter.
    pub binding_types: HashMap<DefId, Ty>,
    /// Field accesses and method calls (`.name`) linked to their definitions.
    pub member_refs: Vec<Reference>,
    /// The type arguments of each call to a generic function or method, by
    /// the call expression's span, in the order of the callee's generic
    /// parameters (the impl's, then its own).
    pub call_type_args: HashMap<Span, Vec<Ty>>,
    /// Each closure's signature and the variables it captures (by value).
    pub closures: HashMap<u32, ClosureInfo>,
    /// Where a reference becomes a `&dyn Trait` (by the expression's span):
    /// the referenced type, the trait and the `dyn`'s auto traits and
    /// lifetime bound ([`AutoTraits::borrows`]).
    pub dyn_coercions: HashMap<Span, (Ty, DefId, AutoTraits)>,
    /// Where a reference to a reference is passed as the inner reference
    /// (`&arena` as `&Arena` when `arena: Res<Arena>`), by the expression's
    /// span: how many references to look through.
    pub deref_coercions: HashMap<Span, u32>,
    /// Operators on structs and enums (`a + b`, `-a`, `a += b`), by the
    /// expression's span: the method they call (`Add::add` of the type's
    /// impl). Its type arguments are in [`TypeckResults::call_type_args`].
    pub operator_methods: HashMap<Span, DefId>,
    /// `g[i]` on a type with `IndexMut`, by the expression's span: its
    /// `index_mut` and that call's type arguments, for where the place is
    /// written (its `index` is in `operator_methods`).
    pub index_mut_methods: HashMap<Span, (DefId, Vec<Ty>)>,
    /// The types of a function's parameters that are patterns (`(x, y):
    /// (usize, usize)`), by the pattern's span.
    pub param_types: HashMap<Span, Ty>,
    /// The structs and enums with a lifetime parameter (`Iter<'a, T>`):
    /// they may hold a borrow, whatever their fields are.
    pub adt_lifetimes: HashSet<DefId>,
    /// Each such struct's fields with the lifetime parameters their types
    /// name (`x: &'a mut Vec<&'b i32>`: `x` with `'a` and `'b`): what's
    /// stored through one field may be kept by another naming one of them.
    pub adt_field_lifetimes: HashMap<DefId, Vec<(String, Vec<String>)>>,
    /// `a == b` and `a != b` that call an `eq` of `a`'s type, by the
    /// expression's span: an `impl PartialEq<B> for A` (`os_str == "txt"`),
    /// or the one of several that takes `a`'s own type. It takes `&a` and
    /// `&b`, behind their references.
    pub eq_methods: HashMap<Span, DefId>,
    /// Calls of a `dyn Fn` value (`f(x)` on a `Box<dyn Fn(i32) -> i32>`),
    /// through its method table.
    pub dyn_fn_calls: HashSet<Span>,
    /// Dereferences through `Deref` (`*rc`, or a method called on a
    /// `RefMut<T>` that's `T`'s), by the `*x` expression's span or the
    /// method name's: the types from the outermost to what the last step
    /// gives (`[Rc<String>, String]`).
    pub overloaded_derefs: HashMap<Span, Vec<Ty>>,
    /// Callees called through `Deref` (`(u.f)()` on an `Rc<dyn Fn()>`), by
    /// the callee's span: the type behind its references and boxes, then
    /// its `Deref` target, which is called.
    pub callee_derefs: HashMap<Span, Vec<Ty>>,
    /// `write!(w, ..)` into an `io::Write`, by `w`'s span: its type (behind
    /// references), whose `write_all` takes the text's bytes.
    pub io_writes: HashMap<Span, Ty>,
    /// `x.clone()` calls that copy the value as `#[derive(Clone)]` would
    /// (numbers, tuples, and types that derive `Clone`), by the call's
    /// span. The call's type is the clone's.
    pub clones: HashSet<Span>,
    /// `x.to_string()` on a type with an `impl fmt::Display`, by the call's
    /// span: its `fmt`, into a `String`.
    pub display_strings: HashSet<Span>,
    /// `a.cmp(&b)` (`false`) and `a.partial_cmp(&b)` (`true`) for a type
    /// without such a method of its own (numbers, text, types that derive
    /// `Ord` or `PartialOrd`), by the call's span: compared as `<` compares.
    pub builtin_cmps: HashMap<Span, bool>,
    /// `a.eq(&b)`, `a.lt(&b)` and the like for a type without such a method
    /// of its own, by the call's span: the comparison (`a == b`, `a < b`).
    pub builtin_ops: HashMap<Span, oxeon_syntax::ast::BinaryOp>,
    /// Calls of `T::from(x)` for a type with several `From` impls, by the
    /// call's span: the impl's `from` that takes `x`'s type. Also `Ord`'s
    /// `p.max(q)`, `p.min(q)` and `v.clamp(lo, hi)` (and `P::max(p, q)`):
    /// the library's function, given the receiver first. Their type
    /// arguments are in [`TypeckResults::call_type_args`].
    pub call_overrides: HashMap<Span, DefId>,
    /// `for x in &map` over a type that isn't an iterator, by the loop
    /// expression's span: the `iter` (or `iter_mut`, `into_iter`) method
    /// that gives one, its type arguments, and its iterator's type.
    pub for_iter_methods: HashMap<Span, (DefId, Vec<Ty>, Ty)>,
    /// `x.into()`, by the call's span: the target type's `from` (with its
    /// type arguments), or `None` when `x` already has the target type.
    pub into_calls: HashMap<Span, Option<(DefId, Vec<Ty>)>>,
    /// `x.into()` in generic code, where `x`'s type is a parameter
    /// (`T: Into<i64>`): the target's `from` functions, with the type each
    /// takes and the type arguments it's called with, for each instance to
    /// pick from once `T` is known.
    pub generic_into: HashMap<Span, Vec<(DefId, Ty, Vec<Ty>)>>,
    /// For each function with reference parameters, which of its arguments'
    /// borrows (`self` first) its result may hold, from its signature's
    /// lifetimes; the borrow checker follows a call's loans by it.
    pub result_borrows: HashMap<DefId, Vec<bool>>,
    /// For a function whose result doesn't hold a reference argument's
    /// borrow ([`TypeckResults::result_borrows`]) to a struct with
    /// lifetime parameters (`&self` of `L<'a, 'b>`): by argument (`self`
    /// first), the struct's fields whose lifetimes the result may name
    /// (`first(&self) -> &'a str`: `a`, not `b`), or `None` for all.
    pub result_fields: HashMap<DefId, Vec<Option<Vec<String>>>>,
    /// For each generic function: what each argument's borrows (`self`
    /// first) may reach its result through, as indexes into a call's type
    /// arguments: `None` for anything, `Some(list)` only through those (and
    /// not at all if none of them may hold a reference).
    pub result_via: HashMap<DefId, Vec<Option<Vec<usize>>>>,
    /// As [`TypeckResults::result_via`], for what each argument may be
    /// stored into through a `&mut` argument.
    pub store_via: HashMap<DefId, Vec<Option<Vec<usize>>>>,
    /// For each function with a `&mut` parameter: which of its arguments
    /// (`self` first) may be stored through one (`v.push(&x)`).
    pub stores_into: HashMap<DefId, Vec<bool>>,
    /// For each function with a `&T` parameter: which parameters (`self`
    /// first) are one, so that a `&mut` passed to it is only read through.
    pub shared_params: HashMap<DefId, Vec<bool>>,
    /// The type parameters a bound can make a value of from a borrow made
    /// in a body (`T` in `T: From<&'a mut i32>` or `F: FnOnce(&'a mut i32)
    /// -> T`): a value of one may hold such a borrow.
    pub borrow_params: HashSet<DefId>,
    /// `x?` whose error the function's error type is made `From`, by the
    /// `?` expression's span: that `from`, and its type arguments.
    pub try_conversions: HashMap<Span, (DefId, Vec<Ty>)>,
    /// Method calls on arrays (`a.len()`, `a.sort()`), by the call's span:
    /// `Vec`'s method, called on a copy of the array as a `Vec` (and, for
    /// `sort`, `reverse` and `swap`, copied back). `a.to_vec()` is in it too,
    /// with no method.
    pub array_methods: HashSet<Span>,
    /// Trait methods for a slice called on an array (`a.total()` with
    /// `impl Total for [i32]`), by the method name's span: the array is
    /// passed as a slice, as Rust's method lookup unsizes it.
    pub unsized_receivers: HashSet<Span>,
    /// Arrays' own functions, by the call's span: `a.map(f)`,
    /// `a.each_ref()`, `a.each_mut()` and `std::array::from_fn(f)`, which
    /// the compiler builds (the array's length is the type checker's).
    pub array_fns: HashMap<Span, ArrayFn>,
    /// Each `static`'s declared type, which its initializer is coerced to
    /// (`static B: &[u8] = b"ab";` holds a slice, not the `&[u8; 2]`).
    pub static_types: HashMap<DefId, Ty>,
    /// The `static`s whose values can change through a shared reference
    /// (an atomic, a `Mutex`, a `OnceLock`, ...: see
    /// `Tables::changes_through_shared`), which mods refuse.
    pub statics_changing: HashSet<DefId>,
    /// `Vec::from(array)` and `array.into()`, by the call's span: a `Vec`
    /// of the array's elements, moved.
    pub array_into_vec: HashSet<Span>,
    /// `&String`s passed as `&str`, by the expression's span: `as_str()`.
    pub string_derefs: HashSet<Span>,
    /// References passed as references to what they dereference to through
    /// `Deref` (`&PathBuf` as `&Path`), by the expression's span: the types
    /// from the referenced one to the target, as in `overloaded_derefs`.
    pub deref_target_coercions: HashMap<Span, Vec<Ty>>,
    /// Functions and closures used as `fn` pointers, by the expression's
    /// span: the function's index in the table.
    pub fn_pointers: HashSet<Span>,
    /// `str`'s methods called on a `String` (`s.contains("x")`), by the
    /// call's span: on `s.as_str()`.
    pub string_methods: HashSet<Span>,
    /// `&Vec<T>` and `&[T; N]` passed as `&[T]`, by the expression's span.
    pub slice_coercions: HashMap<Span, SliceFrom>,
    /// Each function's return type, as the checker lowered it (it knows
    /// `Self::Output` in an impl).
    pub fn_returns: HashMap<DefId, Ty>,
    /// Impls' associated types, for [`TypeckResults::normalize`].
    pub assoc_values: Vec<AssocValue>,
    /// The field types of structs and enum variants whose fields use
    /// associated types (`peeked: Option<I::Item>`), by the struct's or
    /// variant's definition, in terms of its generic parameters.
    pub projected_fields: HashMap<DefId, Vec<Ty>>,
    /// Generic parameters bounded by `Copy`: their values are copied.
    pub copy_params: HashSet<DefId>,
    /// How many type parameters each trait has (`Sum<A>`: 1). A trait
    /// method's type arguments are `Self`, these, then its own.
    pub trait_generics: HashMap<DefId, usize>,
    /// The value of each variant of an enum that sets one (`A = 1`) or
    /// follows one that does, as `as` gives it. Others are their index.
    pub discriminants: HashMap<DefId, i128>,
    /// Every impl of a trait.
    pub trait_impls: Vec<TraitImpl>,
    /// The prelude's functions that were checked, because the program uses
    /// them: only those can be compiled (the program's own are all
    /// checked). Unused when [`Self::all_checked`].
    pub checked_fns: HashSet<DefId>,
    /// Every function was checked, the library's too ([`check`], for an
    /// editor), not only those a program uses.
    pub all_checked: bool,
    pub diagnostics: Vec<Diagnostic>,
}

impl TypeckResults {
    /// `ty` with associated types of known types resolved: after generic
    /// code's parameters are replaced, `I::Item` with `I = Counter` is
    /// `Counter`'s `type Item`.
    pub fn normalize(&self, ty: &Ty) -> Ty {
        normalize_with(&self.assoc_values, ty)
    }
}

/// Type-checks every function body in the file.
pub fn check(file: &ast::SourceFile, res: &Resolution) -> TypeckResults {
    check_with(file, res, None)
}

/// [`check`], for compiling a program whose first `own_len` bytes are its
/// own: its own functions are all checked, and the prelude's (what follows)
/// only when the program uses them, directly or through other prelude
/// functions. The prelude is large (the math library alone is a third of
/// it), and a program uses little of it.
pub fn check_with(file: &ast::SourceFile, res: &Resolution, own_len: Option<u32>) -> TypeckResults {
    let mut tables = Tables::new(res);
    // Generic parameter lists first: lowering a type needs them, and an
    // `impl` may come before the type it's for.
    adt_generics(&file.items, &mut tables);
    let mut collect = Collect {
        tables: &mut tables,
        ctx: Vec::new(),
        impl_self: Vec::new(),
    };
    collect.visit_file(file);
    tables.close_bounds();
    tables.own_len = own_len.unwrap_or(u32::MAX);
    tables.library_span = file
        .items
        .iter()
        .find(|item| {
            item.attrs.iter().any(|a| {
                a.path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident.name == "oxeon_library")
            })
        })
        .map(|item| item.span);
    check_bodies(file, &tables, own_len, None)
}

/// Checks the bodies of `file` with its signatures in `tables`: the
/// program's, then the library's it uses.
fn check_bodies(
    file: &ast::SourceFile,
    tables: &Tables,
    own_len: Option<u32>,
    library: Option<&CheckedLibrary>,
) -> TypeckResults {
    let mut out = TypeckResults {
        assoc_values: tables.assoc_values.clone(),
        trait_generics: tables.trait_generics.clone(),
        discriminants: tables.discriminants.clone(),
        trait_impls: tables.trait_impls.clone(),
        copy_params: tables.copy_params.clone(),
        result_borrows: tables.result_borrows.clone(),
        result_fields: tables.result_fields.clone(),
        result_via: tables.result_via.clone(),
        store_via: tables.store_via.clone(),
        stores_into: tables.stores_into.clone(),
        shared_params: tables.shared_params.clone(),
        borrow_params: tables.borrow_params.clone(),
        adt_lifetimes: tables.adt_lifetimes.clone(),
        adt_field_lifetimes: tables.adt_field_lifetimes.clone(),
        all_checked: own_len.is_none(),
        ..TypeckResults::default()
    };
    out.projected_fields = projected_fields(tables);
    find_opaque_returns(file, tables, own_len);
    let mut bodies = Bodies {
        tables,
        out: &mut out,
        ctx: Vec::new(),
        own_len,
        uses: Uses::default(),
        only_opaque: false,
    };
    bodies.visit_file(file);
    if let Some(own_len) = own_len {
        let uses = std::mem::take(&mut bodies.uses);
        check_used_prelude(file, tables, &mut out, own_len, uses, library);
    }
    out.diagnostics.extend(tables.component_problems(own_len));
    out.diagnostics.extend(tables.generic_count_problems(file));
    out.diagnostics.sort_by_key(|d| d.span.start);
    out
}

/// [`TypeckResults::projected_fields`].
fn projected_fields(tables: &Tables) -> HashMap<DefId, Vec<Ty>> {
    tables
        .adts
        .iter()
        .filter_map(|(def, adt)| {
            let generics: HashSet<DefId> = adt.generics.iter().copied().collect();
            let lower = |t: &ast::Ty| tables.lower(t, &adt.owner, &generics);
            let tys: Vec<Ty> = match &adt.fields {
                Fields::Named(fields) => fields.iter().map(|(_, _, t)| lower(t)).collect(),
                Fields::Tuple(tys) => tys.iter().map(lower).collect(),
                Fields::Unit => return None,
            };
            tys.iter().any(Ty::mentions_assoc).then_some((*def, tys))
        })
        .collect()
}

/// Whether a function returns `impl Trait`.
fn returns_impl_trait(sig: &ast::FnSig) -> bool {
    matches!(
        sig.ret.as_ref().map(|t| &t.kind),
        Some(ast::TyKind::ImplTrait(_))
    )
}

/// Checks the bodies of the functions that return `impl Trait` first, for
/// the types behind them, which their callers need ([`Opaque`]). Again
/// while that finds more (one such function returning another's).
fn find_opaque_returns(file: &ast::SourceFile, tables: &Tables, own_len: Option<u32>) {
    let any = tables
        .fns
        .values()
        .any(|f| returns_impl_trait(&f.sig) && own_len.is_none_or(|n| f.sig.name.span.start < n));
    if !any {
        return;
    }
    for _ in 0..4 {
        let mut scratch = TypeckResults::default();
        let mut pre = Bodies {
            tables,
            out: &mut scratch,
            ctx: Vec::new(),
            own_len,
            uses: Uses::default(),
            only_opaque: true,
        };
        pre.visit_file(file);
        let mut opaque = tables.opaque.lock().unwrap_or_else(|e| e.into_inner());
        let before = opaque.returns.clone();
        for (def, ty) in scratch.fn_returns {
            if tables
                .fns
                .get(&def)
                .is_some_and(|f| returns_impl_trait(&f.sig))
                && ty.is_known()
            {
                opaque.returns.insert(def, ty);
            }
        }
        opaque.closures.extend(scratch.closures);
        if opaque.returns == before {
            break;
        }
    }
}

/// The library's signatures, collected once ([`check_library`]): programs
/// are checked on top of them ([`check_on`]) instead of collecting them
/// again each time. What the library's bodies need is still checked with
/// each program, lazily.
#[derive(Clone, Default)]
pub struct CheckedLibrary {
    /// The library's own resolution, to check its bodies with.
    res: std::sync::Arc<Resolution>,
    /// Its resolver's references, sorted by where they start.
    refs: std::sync::Arc<Vec<(u32, DefId)>>,
    /// Its function bodies, each checked once, when a program first uses
    /// it.
    bodies: std::sync::Arc<std::sync::Mutex<lazy::CheckedBodies>>,
    fns: HashMap<DefId, std::sync::Arc<FnInfo>>,
    adts: HashMap<DefId, AdtInfo>,
    adt_generics: HashMap<DefId, Vec<DefId>>,
    adt_defaults: HashMap<DefId, Vec<Option<ast::Ty>>>,
    fn_bounds: HashMap<DefId, (Vec<ast::Ty>, Option<ast::Ty>)>,
    trait_bounds: HashMap<DefId, Vec<DefId>>,
    method_where: HashMap<(DefId, DefId), Vec<DefId>>,
    own_bounds: HashSet<(DefId, DefId)>,
    self_bounds: HashMap<DefId, Vec<DefId>>,
    /// A method's `where Self: Iterator<Item = (A, B)>`: each associated
    /// type it fixes, and what to.
    self_assoc: HashMap<DefId, Vec<(DefId, ast::Ty)>>,
    consts: HashMap<DefId, (ast::Ty, Ty)>,
    type_aliases: HashMap<DefId, AliasDef>,
    const_values: HashMap<DefId, u64>,
    assoc_types: HashMap<DefId, (ast::Ty, Ty, HashSet<DefId>)>,
    assoc_values: Vec<AssocValue>,
    assoc_bounds: HashMap<(DefId, DefId), ast::Ty>,
    assoc_bounds_super: HashMap<DefId, Vec<(DefId, String, ast::Ty)>>,
    trait_generics: HashMap<DefId, usize>,
    discriminants: HashMap<DefId, i128>,
    trait_impls: Vec<TraitImpl>,
    copy_params: HashSet<DefId>,
    copy_clone_bounds: HashMap<(DefId, bool), Option<Vec<DefId>>>,
    /// Generic parameters bounded by `FnOnce` (not `Fn` or `FnMut`): a
    /// call moves the value, so a closure that calls one captures it by
    /// value.
    fn_once_params: HashSet<DefId>,
    /// Generic parameters bounded by `FnMut`: a call changes the value.
    fn_mut_params: HashSet<DefId>,
    bound_args: HashMap<(DefId, DefId), Vec<ast::Ty>>,
    supertraits: HashMap<DefId, Vec<DefId>>,
    proj_bounds: HashMap<(DefId, DefId), Vec<DefId>>,
    assoc_type_bounds: HashMap<DefId, Vec<DefId>>,
    /// `type IntoIter: Iterator<Item = Self::Item>` in a trait: what the
    /// associated type's own associated type is, by both declarations.
    assoc_type_fixed: HashMap<(DefId, DefId), ast::Ty>,
    assoc_root: HashMap<DefId, DefId>,
    assoc_bounds_of: HashMap<DefId, Vec<(DefId, ast::Ty)>>,
    adt_lifetimes: HashSet<DefId>,
    adt_field_lifetimes: HashMap<DefId, Vec<(String, Vec<String>)>>,
    adt_lifetime_params: HashMap<DefId, Vec<String>>,
    result_borrows: HashMap<DefId, Vec<bool>>,
    result_fields: HashMap<DefId, Vec<Option<Vec<String>>>>,
    result_via: HashMap<DefId, Vec<Option<Vec<usize>>>>,
    store_via: HashMap<DefId, Vec<Option<Vec<usize>>>>,
    stores_into: HashMap<DefId, Vec<bool>>,
    shared_params: HashMap<DefId, Vec<bool>>,
    borrow_params: HashSet<DefId>,
}

/// Collects the signatures of the library's module (`items`), resolved as
/// `res` (the library's own resolution: its definitions are the same in
/// every program resolved on top of it).
pub fn check_library(items: &[ast::Item], res: &Resolution) -> CheckedLibrary {
    let mut tables = Tables::new(res);
    adt_generics(items, &mut tables);
    let mut collect = Collect {
        tables: &mut tables,
        ctx: Vec::new(),
        impl_self: Vec::new(),
    };
    for item in items {
        collect.visit_item(item);
    }
    tables.close_bounds();
    let mut refs: Vec<(u32, DefId)> = res
        .references
        .iter()
        .map(|r| (r.span.start, r.def))
        .collect();
    refs.sort_unstable_by_key(|r| r.0);
    CheckedLibrary {
        res: std::sync::Arc::new(res.clone()),
        refs: std::sync::Arc::new(refs),
        bodies: Default::default(),
        fns: tables.fns.clone(),
        adts: tables.adts.clone(),
        adt_generics: tables.adt_generics.clone(),
        adt_defaults: tables.adt_defaults.clone(),
        fn_bounds: tables.fn_bounds.clone(),
        trait_bounds: tables.trait_bounds.clone(),
        method_where: tables.method_where.clone(),
        own_bounds: tables.own_bounds.clone(),
        self_bounds: tables.self_bounds.clone(),
        self_assoc: tables.self_assoc.clone(),
        consts: tables.consts.clone(),
        type_aliases: tables.type_aliases.clone(),
        const_values: tables.const_values.clone(),
        assoc_types: tables.assoc_types.clone(),
        assoc_values: tables.assoc_values.clone(),
        assoc_bounds: tables.assoc_bounds.clone(),
        assoc_bounds_super: tables.assoc_bounds_super.clone(),
        trait_generics: tables.trait_generics.clone(),
        discriminants: tables.discriminants.clone(),
        trait_impls: tables.trait_impls.clone(),
        copy_params: tables.copy_params.clone(),
        copy_clone_bounds: tables.copy_clone_bounds.clone(),
        fn_once_params: tables.fn_once_params.clone(),
        fn_mut_params: tables.fn_mut_params.clone(),
        bound_args: tables.bound_args.clone(),
        supertraits: tables.supertraits.clone(),
        proj_bounds: tables.proj_bounds.clone(),
        assoc_type_bounds: tables.assoc_type_bounds.clone(),
        assoc_type_fixed: tables.assoc_type_fixed.clone(),
        assoc_root: tables.assoc_root.clone(),
        assoc_bounds_of: tables.assoc_bounds_of.clone(),
        adt_lifetimes: tables.adt_lifetimes.clone(),
        adt_field_lifetimes: tables.adt_field_lifetimes.clone(),
        adt_lifetime_params: tables.adt_lifetime_params.clone(),
        result_borrows: tables.result_borrows.clone(),
        result_fields: tables.result_fields.clone(),
        result_via: tables.result_via.clone(),
        store_via: tables.store_via.clone(),
        stores_into: tables.stores_into.clone(),
        shared_params: tables.shared_params.clone(),
        borrow_params: tables.borrow_params.clone(),
    }
}

impl CheckedLibrary {
    /// The library's own tables: its resolution and signatures, without a
    /// program's.
    fn tables(&self) -> Tables<'_> {
        let mut tables = Tables::new(&self.res);
        tables.adt_generics = self.adt_generics.clone();
        tables.adt_defaults = self.adt_defaults.clone();
        tables.add_library(self);
        tables.library = true;
        tables
    }
}

impl Tables<'_> {
    /// Adds the library's signatures, in the order they'd be collected
    /// together: after the program's, before the game's bindings.
    fn add_library(&mut self, lib: &CheckedLibrary) {
        self.fns
            .extend(lib.fns.iter().map(|(k, v)| (*k, v.clone())));
        self.adts
            .extend(lib.adts.iter().map(|(k, v)| (*k, v.clone())));
        self.fn_bounds
            .extend(lib.fn_bounds.iter().map(|(k, v)| (*k, v.clone())));
        self.trait_bounds
            .extend(lib.trait_bounds.iter().map(|(k, v)| (*k, v.clone())));
        self.method_where
            .extend(lib.method_where.iter().map(|(k, v)| (*k, v.clone())));
        self.own_bounds.extend(lib.own_bounds.iter().cloned());
        self.self_bounds
            .extend(lib.self_bounds.iter().map(|(k, v)| (*k, v.clone())));
        self.self_assoc
            .extend(lib.self_assoc.iter().map(|(k, v)| (*k, v.clone())));
        self.consts
            .extend(lib.consts.iter().map(|(k, v)| (*k, v.clone())));
        self.type_aliases
            .extend(lib.type_aliases.iter().map(|(k, v)| (*k, v.clone())));
        self.const_values
            .extend(lib.const_values.iter().map(|(k, v)| (*k, *v)));
        self.assoc_types
            .extend(lib.assoc_types.iter().map(|(k, v)| (*k, v.clone())));
        self.assoc_values.extend(lib.assoc_values.iter().cloned());
        self.assoc_bounds
            .extend(lib.assoc_bounds.iter().map(|(k, v)| (*k, v.clone())));
        for (k, v) in &lib.assoc_bounds_super {
            self.assoc_bounds_super
                .entry(*k)
                .or_default()
                .extend(v.iter().cloned());
        }
        self.trait_generics
            .extend(lib.trait_generics.iter().map(|(k, v)| (*k, *v)));
        self.discriminants
            .extend(lib.discriminants.iter().map(|(k, v)| (*k, *v)));
        self.trait_impls.extend(lib.trait_impls.iter().cloned());
        self.copy_params.extend(lib.copy_params.iter().cloned());
        self.copy_clone_bounds
            .extend(lib.copy_clone_bounds.iter().map(|(k, v)| (*k, v.clone())));
        self.fn_once_params
            .extend(lib.fn_once_params.iter().cloned());
        self.fn_mut_params.extend(lib.fn_mut_params.iter().cloned());
        self.bound_args
            .extend(lib.bound_args.iter().map(|(k, v)| (*k, v.clone())));
        self.supertraits
            .extend(lib.supertraits.iter().map(|(k, v)| (*k, v.clone())));
        self.proj_bounds
            .extend(lib.proj_bounds.iter().map(|(k, v)| (*k, v.clone())));
        self.assoc_type_bounds
            .extend(lib.assoc_type_bounds.iter().map(|(k, v)| (*k, v.clone())));
        self.assoc_type_fixed
            .extend(lib.assoc_type_fixed.iter().map(|(k, v)| (*k, v.clone())));
        self.assoc_root
            .extend(lib.assoc_root.iter().map(|(k, v)| (*k, *v)));
        self.assoc_bounds_of
            .extend(lib.assoc_bounds_of.iter().map(|(k, v)| (*k, v.clone())));
        self.result_borrows
            .extend(lib.result_borrows.iter().map(|(k, v)| (*k, v.clone())));
        self.result_fields
            .extend(lib.result_fields.iter().map(|(k, v)| (*k, v.clone())));
        self.result_via
            .extend(lib.result_via.iter().map(|(k, v)| (*k, v.clone())));
        self.store_via
            .extend(lib.store_via.iter().map(|(k, v)| (*k, v.clone())));
        self.stores_into
            .extend(lib.stores_into.iter().map(|(k, v)| (*k, v.clone())));
        self.shared_params
            .extend(lib.shared_params.iter().map(|(k, v)| (*k, v.clone())));
        self.borrow_params.extend(lib.borrow_params.iter().copied());
    }
}

/// Checks `file` (a program with the library's module among its items),
/// resolved as `res` on top of the library ([`crate::resolve_on`]), with the
/// library's signatures from `library`: the same as [`check_with`].
pub fn check_on(
    library: &CheckedLibrary,
    file: &ast::SourceFile,
    res: &Resolution,
    own_len: Option<u32>,
) -> TypeckResults {
    let is_library = |item: &ast::Item| {
        item.attrs.iter().any(|a| {
            a.path
                .segments
                .last()
                .is_some_and(|s| s.ident.name == "oxeon_library")
        })
    };
    // The program's items, and the game's bindings after the library.
    let (before, after) = match file.items.iter().position(is_library) {
        Some(i) => (&file.items[..i], &file.items[i + 1..]),
        None => (&file.items[..], &[][..]),
    };
    let mut tables = Tables::new(res);
    tables.adt_generics = library.adt_generics.clone();
    tables.adt_defaults = library.adt_defaults.clone();
    tables.adt_lifetimes = library.adt_lifetimes.clone();
    tables.adt_field_lifetimes = library.adt_field_lifetimes.clone();
    tables.adt_lifetime_params = library.adt_lifetime_params.clone();
    adt_generics(before, &mut tables);
    adt_generics(after, &mut tables);
    let mut collect = Collect {
        tables: &mut tables,
        ctx: Vec::new(),
        impl_self: Vec::new(),
    };
    for item in before {
        collect.visit_item(item);
    }
    collect.tables.add_library(library);
    for item in after {
        collect.visit_item(item);
    }
    tables.close_bounds();
    tables.own_len = own_len.unwrap_or(u32::MAX);
    check_bodies(file, &tables, own_len, Some(library))
}

// ---------------------------------------------------------------------------
// Signatures
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FnInfo {
    sig: ast::FnSig,
    /// `Self` in the signature.
    self_ty: Ty,
    is_async: bool,
    /// The generic parameters in scope: the impl's, then the function's.
    /// Each call instantiates them afresh.
    generics: Vec<DefId>,
}

#[derive(Clone)]
enum Fields {
    Named(Vec<(String, Option<DefId>, ast::Ty)>),
    Tuple(Vec<ast::Ty>),
    Unit,
}

#[derive(Clone)]
struct AdtInfo {
    fields: Fields,
    /// What a constructor produces: the struct, or the variant's enum, with
    /// its generic parameters as arguments (`Option<T>`).
    owner: Ty,
    /// The struct's or enum's generic parameters.
    generics: Vec<DefId>,
    /// Whether the last of them is `?Sized` (`struct W<T: ?Sized>`), so
    /// that a `W<dyn Trait>` can exist.
    tail_maybe_unsized: bool,
}

/// A bound checked at the end of the function ([`FnCx::later_bounds`]).
struct LaterBound {
    /// The function called, and its parameter the bound is on.
    def: DefId,
    param: DefId,
    trait_: DefId,
    /// The call's type arguments.
    map: HashMap<DefId, Ty>,
    span: Span,
}

/// What `Self` means and which generic parameters are in scope.
#[derive(Clone)]
struct Ctx {
    self_ty: Ty,
    generics: Vec<DefId>,
}

/// What the bodies of functions returning `impl Trait` say, found before
/// the other bodies are checked: each one's type, in terms of its own
/// generic parameters, and the signatures of the closures in them.
#[derive(Default)]
struct Opaque {
    returns: HashMap<DefId, Ty>,
    closures: HashMap<u32, ClosureInfo>,
}

struct Tables<'a> {
    /// `-> impl Trait`: the types behind them ([`Opaque`]).
    opaque: std::sync::Mutex<Opaque>,
    res: &'a Resolution,
    /// Definitions by the start of their name.
    def_named: HashMap<u32, DefId>,
    fns: HashMap<DefId, std::sync::Arc<FnInfo>>,
    adts: HashMap<DefId, AdtInfo>,
    /// The generic parameters of each struct and enum.
    adt_generics: HashMap<DefId, Vec<DefId>>,
    /// Their type parameters' defaults (`struct LazyLock<T, F = fn() -> T>`),
    /// for each struct or enum that has one.
    adt_defaults: HashMap<DefId, Vec<Option<ast::Ty>>>,
    /// Generic parameters bounded by `Fn(A, B) -> C` (or `FnMut`,
    /// `FnOnce`): the argument and result types.
    fn_bounds: HashMap<DefId, (Vec<ast::Ty>, Option<ast::Ty>)>,
    /// Where the program's own code ends: labels only point into it.
    own_len: u32,
    /// Whether these are the library's own tables, for checking its
    /// bodies once for every program ([`CheckedLibrary::tables`]).
    library: bool,
    /// Where the library's module (`#[oxeon_library]`) is in the file,
    /// when it's checked with the program ([`check_with`]).
    library_span: Option<Span>,
    /// The traits (defined in the file) each generic parameter is bounded by,
    /// with their supertraits ([`Tables::close_bounds`]).
    trait_bounds: HashMap<DefId, Vec<DefId>>,
    /// Each trait's supertraits (`trait Greeter: Named`), as written.
    supertraits: HashMap<DefId, Vec<DefId>>,
    /// The structs and enums with lifetime parameters (`struct View<'a>`).
    adt_lifetimes: HashSet<DefId>,
    /// Those structs' fields, with the lifetimes their types name.
    adt_field_lifetimes: HashMap<DefId, Vec<(String, Vec<String>)>>,
    /// Those structs' lifetime parameters in order, when they have no type
    /// parameters (whose fields could hold any borrow).
    adt_lifetime_params: HashMap<DefId, Vec<String>>,
    /// The traits each struct's or enum's type parameters are bounded by,
    /// in order (for `Drop` impls, which can't add bounds: E0367).
    adt_param_bounds: HashMap<DefId, Vec<Vec<DefId>>>,
    /// [`TypeckResults::result_borrows`].
    result_borrows: HashMap<DefId, Vec<bool>>,
    /// [`TypeckResults::result_fields`].
    result_fields: HashMap<DefId, Vec<Option<Vec<String>>>>,
    /// [`TypeckResults::result_via`].
    result_via: HashMap<DefId, Vec<Option<Vec<usize>>>>,
    /// [`TypeckResults::store_via`].
    store_via: HashMap<DefId, Vec<Option<Vec<usize>>>>,
    /// [`TypeckResults::stores_into`].
    stores_into: HashMap<DefId, Vec<bool>>,
    /// [`TypeckResults::shared_params`].
    shared_params: HashMap<DefId, Vec<bool>>,
    /// [`TypeckResults::borrow_params`].
    borrow_params: HashSet<DefId>,
    /// Bounds on a parameter's associated type, from a `where` clause
    /// (`where I::Item: Named`), by (parameter, associated type).
    proj_bounds: HashMap<(DefId, DefId), Vec<DefId>>,
    /// Bounds on an associated type in its trait (`type Unit: Display`).
    assoc_type_bounds: HashMap<DefId, Vec<DefId>>,
    /// `type IntoIter: Iterator<Item = Self::Item>` in a trait: what the
    /// associated type's own associated type is, by both declarations.
    assoc_type_fixed: HashMap<(DefId, DefId), ast::Ty>,
    /// An associated type a trait declares again, though its supertrait
    /// has it (`DoubleEndedIterator`'s `Item`): the supertrait's, which is
    /// the same type.
    /// Each generic parameter's bounds fixing its associated types
    /// (`I: Iterator<Item = &'a T>`: `(Item, &'a T)`), from `assoc_bounds`.
    assoc_bounds_of: HashMap<DefId, Vec<(DefId, ast::Ty)>>,
    assoc_root: HashMap<DefId, DefId>,
    /// `where I::Item: Named` as written, until the bounds on `I` are all
    /// known: (parameter, associated type's name, the trait if named, the
    /// bounds).
    pending_proj: Vec<(DefId, String, Option<DefId>, Vec<DefId>)>,
    /// Bounds a method's `where` puts on its impl's parameters (`impl<T>
    /// Vec<T> { fn concat(&self) where T: Concat }`), by (parameter,
    /// trait): the methods that need them. Calls of the impl's other
    /// methods don't.
    method_where: HashMap<(DefId, DefId), Vec<DefId>>,
    /// Bounds the impl or function itself puts on its parameters.
    own_bounds: HashSet<(DefId, DefId)>,
    /// The traits a method's `where Self: ..` asks of the type it's called
    /// on (`Iterator::rev` needs `DoubleEndedIterator`).
    self_bounds: HashMap<DefId, Vec<DefId>>,
    /// A method's `where Self: Iterator<Item = (A, B)>`: each associated
    /// type it fixes, and what to.
    self_assoc: HashMap<DefId, Vec<(DefId, ast::Ty)>>,
    consts: HashMap<DefId, (ast::Ty, Ty)>,
    /// `type Name<T> = ..;`: what it stands for, and its generic parameters.
    type_aliases: HashMap<DefId, AliasDef>,
    /// The constants that are whole numbers the compiler can work out
    /// (`const SIZE: usize = 4 * 4;`), for array lengths.
    const_values: HashMap<DefId, u64>,
    /// The prelude's `Vec`, which `vec![..]` builds. The prelude comes after
    /// the file, so it's the last top-level `Vec`.
    vec_def: Option<DefId>,
    /// The prelude's `String`.
    string_def: Option<DefId>,
    /// The prelude's `Box`, which is [`Ty::Box`].
    box_def: Option<DefId>,
    /// `std::fmt`'s `Display`, `Debug` and `Error`, and
    /// `std::cmp::Ordering`, from the prelude.
    pub display_def: Option<DefId>,
    pub debug_def: Option<DefId>,
    pub fmt_error_def: Option<DefId>,
    pub ordering_def: Option<DefId>,
    /// Associated types an impl defines (`type Output = Vec3;`), with the
    /// impl's `Self` and generic parameters.
    assoc_types: HashMap<DefId, (ast::Ty, Ty, HashSet<DefId>)>,
    /// The same, by the trait's declaration, for normalizing.
    assoc_values: Vec<AssocValue>,
    /// Associated types a bound fixes: `I: Iterator<Item = u32>` makes
    /// `I::Item` `u32`. By the parameter and the trait's declaration.
    assoc_bounds: HashMap<(DefId, DefId), ast::Ty>,
    /// Bounds fixing a supertrait's associated type through a subtrait
    /// (`T: DerefMut<Target = N>`), by parameter: the trait, the name, the
    /// type. Matched when normalizing, once the library's supertraits are
    /// known (the program's bounds are recorded before them).
    assoc_bounds_super: HashMap<DefId, Vec<(DefId, String, ast::Ty)>>,
    /// Every generic parameter, for lowering those bounds.
    all_generics: HashSet<DefId>,
    /// See [`TypeckResults::trait_generics`].
    trait_generics: HashMap<DefId, usize>,
    /// See [`TypeckResults::discriminants`].
    discriminants: HashMap<DefId, i128>,
    /// See [`TypeckResults::trait_impls`].
    trait_impls: Vec<TraitImpl>,
    /// See [`TypeckResults::copy_params`].
    copy_params: HashSet<DefId>,
    /// `T: Copy` (`true`) and `T: Clone` bounds: for every call (`None`),
    /// or only those of the methods whose `where` clause says it.
    copy_clone_bounds: HashMap<(DefId, bool), Option<Vec<DefId>>>,
    /// See `Tables::fn_once_params`.
    fn_once_params: HashSet<DefId>,
    /// Generic parameters bounded by `FnMut`: a call changes the value.
    fn_mut_params: HashSet<DefId>,
    /// A bound's trait arguments: `Self::Item` in `S: Sum<Self::Item>`, by
    /// the parameter and the trait.
    bound_args: HashMap<(DefId, DefId), Vec<ast::Ty>>,
    /// The methods of each type, trait or primitive, by its definition (so
    /// looking one up doesn't go through every definition).
    methods_of: HashMap<DefId, Vec<DefId>>,
    /// Each type's traits, from its impls.
    traits_of: HashMap<DefId, Vec<DefId>>,
    /// The primitive types with methods (`impl u32`), by name.
    primitives: HashMap<String, DefId>,
    /// `self` parameters, by where their name starts.
    self_params: std::collections::BTreeMap<u32, DefId>,
    /// Variables bound by shorthand field patterns, by where they start.
    shorthands: HashMap<u32, DefId>,
}

/// Records signatures, fields and constants before bodies are checked.
struct Collect<'t, 'a> {
    tables: &'t mut Tables<'a>,
    ctx: Vec<Ctx>,
    /// The written type of each impl around (`Lexer<'a>`), for the
    /// lifetimes `Self` has in its signatures.
    impl_self: Vec<ast::Ty>,
}

// ---------------------------------------------------------------------------
// Bodies
// ---------------------------------------------------------------------------

/// Finds every function body and checks it.
struct Bodies<'t, 'a> {
    tables: &'t Tables<'a>,
    out: &'t mut TypeckResults,
    ctx: Vec<Ctx>,
    /// With [`check_with`]: the prelude starts here, and is checked
    /// separately, as it's used.
    own_len: Option<u32>,
    /// What the program's own code uses.
    uses: Uses,
    /// Check only the functions that return `impl Trait`, for their types.
    only_opaque: bool,
}

/// Walks a function body only to find the items declared inside it.
struct NestedItems<'b, 't, 'a> {
    bodies: &'b mut Bodies<'t, 'a>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VarKind {
    General,
    Int,
    Float,
}

struct LoopCx {
    label: Option<String>,
    /// `loop` (which can produce a value with `break`), not `while`/`for`.
    is_loop: bool,
    break_ty: Ty,
    broke: bool,
}

/// Checks one function body (or constant initializer).
struct FnCx<'t, 'a> {
    t: &'t Tables<'a>,
    self_ty: Ty,
    allowed: HashSet<DefId>,
    vars: Vec<(VarKind, Option<Ty>)>,
    locals: HashMap<DefId, Ty>,
    expr_types: Vec<(Span, Ty)>,
    member_refs: Vec<Reference>,
    call_type_args: Vec<(Span, Vec<Ty>)>,
    operator_methods: Vec<(Span, DefId)>,
    index_muts: Vec<(Span, DefId, Vec<Ty>)>,
    param_pats: Vec<(Span, Ty)>,
    eq_methods: Vec<(Span, DefId)>,
    dyn_fn_calls: Vec<Span>,
    overloaded_derefs: Vec<(Span, Vec<Ty>)>,
    callee_derefs: Vec<(Span, Vec<Ty>)>,
    io_writes: Vec<(Span, Ty)>,
    /// It makes text in the module (`format!`, `print!`, `write!`), in a
    /// `String`, whose methods code generation calls.
    makes_text: bool,
    /// How many `unsafe` blocks (or an `unsafe fn`'s body) the expression
    /// being checked is in: a `static mut` is used only there (E0133).
    unsafe_depth: u32,
    /// What closures whose bodies never finish return: `()`, unless the
    /// rest of the function decides it.
    never_fallbacks: Vec<Ty>,
    /// Types compared with an associated type of one still to be inferred
    /// (`I::Item` before `I` is known): compared again once it is, and
    /// where (from `coerce`), to report a mismatch.
    deferred: Vec<(Ty, Ty, Option<Span>)>,
    /// A call's type arguments a bound decides (`T` from `I: Iterator<Item
    /// = &'a T>`): the associated type, and what the bound says it is;
    /// compared once the associated type is a type of its own.
    decided_by_bounds: Vec<(Ty, Ty)>,
    /// Bounds with trait arguments on a type not known at the call
    /// (`collect`'s `B: FromIterator<Self::Item>` before `let s: String`
    /// says): the function, its parameter, the trait, the call's type
    /// arguments and where, checked at the end of the function.
    later_bounds: Vec<LaterBound>,
    /// `?` in a closure whose return type isn't known yet: where, the
    /// value's type and the closure's return type, checked (and the error
    /// converted) at the end of the function.
    later_tries: Vec<(Span, Ty, Ty)>,
    fn_returns: Vec<(DefId, Ty)>,
    closures: HashMap<u32, ClosureInfo>,
    dyn_coercions: Vec<(Span, Ty, DefId, AutoTraits)>,
    deref_coercions: Vec<(Span, u32)>,
    /// The type the next expression is expected to have (a function's
    /// result, an annotated `let`, a parameter), when it's a `Box<dyn Trait>`
    /// or `&dyn Trait`: branches of `if` and `match` are each coerced to it,
    /// as in Rust, so they can hold different types.
    expected: Option<Ty>,
    /// The field types a tuple expression is expected to have (`(w, 1)`
    /// where a `(&str, usize)` is), each a coercion site of its own.
    tuple_expected: Option<Vec<Ty>>,
    /// The expectation of the expression being checked, for its branches.
    branches: Option<Ty>,
    /// What a call expression is expected to give (where it is), for its
    /// arguments: `Err(Box::new(e))` for a `Result<_, Box<dyn Error>>`
    /// coerces, and `Err(s.into())` knows its target.
    call_expected: Option<(Span, Ty)>,
    /// Values `vec![value; n]` copies, checked to be `Copy` once their
    /// types are known.
    copy_checks: Vec<(Span, Ty)>,
    /// `vec![value; n]`'s values: their type must be `Clone`.
    vec_clone_checks: Vec<(Span, Ty)>,
    /// Arguments of logging macros and how they're formatted, checked to
    /// be printable once their types are known.
    format_checks: Vec<(Span, Ty, format::Kind)>,
    /// `match`es and `let`s, checked to cover every value once types are
    /// known.
    pat_checks: Vec<exhaustive::PatCheck>,
    /// Types given to `App::init_resource` (true) and `insert_resource`,
    /// checked to be the mod's resources once known.
    resource_checks: Vec<(Span, Ty, bool)>,
    /// Comparisons (`==`, `<`, ...), checked to be of types that can be
    /// compared once known.
    compare_checks: Vec<(Span, Ty, BinaryOp)>,
    /// `x.clone()` of types without a `clone` method, checked to be
    /// cloneable once known.
    clone_checks: Vec<(Span, Ty)>,
    clones: Vec<Span>,
    display_strings: Vec<Span>,
    builtin_cmps: Vec<(Span, bool)>,
    builtin_ops: Vec<(Span, oxeon_syntax::ast::BinaryOp)>,
    call_overrides: Vec<(Span, DefId)>,
    for_iter_methods: Vec<(Span, DefId, Vec<Ty>, Ty)>,
    /// A `HashMap`'s or `HashSet`'s key type, used at this method call: it
    /// must be `Hash` and `PartialEq`.
    key_checks: Vec<(Span, Ty)>,
    /// `x.into()`: the call, `x`'s type and the target type, which the rest
    /// of the function decides.
    into_checks: Vec<(Span, Ty, Ty)>,
    /// Lookups in a map or set (`map.get(&k)`): its key type, and the
    /// argument's span. A number literal there takes the key's type, as
    /// Rust infers it through `K: Borrow<Q>`.
    key_lookups: Vec<(Ty, Span)>,
    /// `x.try_into()`: the receiver, the target and the error type.
    try_into_checks: Vec<(Span, Ty, Ty, Ty)>,
    /// `x?` with a different error type than the function's: the `?`, the
    /// error type, and the function's.
    try_checks: Vec<(Span, Ty, Ty)>,
    /// `a.cmp(&b)`: the type must be comparable (`Ord` unless `partial`).
    cmp_checks: Vec<(Span, Ty, bool)>,
    /// `e as T` with a side still to be inferred: the operand's type, the
    /// target, the operand's span and the cast's, checked at the end of
    /// the body.
    later_casts: Vec<(Ty, Ty, Span, Span)>,
    array_methods: Vec<Span>,
    unsized_receivers: Vec<Span>,
    array_fns: Vec<(Span, ArrayFn)>,
    array_into_vec: Vec<Span>,
    string_derefs: Vec<Span>,
    deref_target_coercions: Vec<(Span, Vec<Ty>)>,
    fn_pointers: Vec<Span>,
    /// Closures made `fn` pointers, and where: they can't capture anything.
    closure_pointers: Vec<(u32, Span)>,
    /// Closures that must be `Fn` or `FnMut` (`true`): given to a parameter
    /// so bounded, returned as `impl Fn*`, made a `dyn Fn*`. They may be
    /// called more than once, so can't move out of what they captured. With the argument's span when it isn't the closure
    /// expression itself (a variable holding one: rustc's E0525, not E0507).
    repeated_closures: Vec<(u32, bool, Option<Span>)>,
    /// Types with a closure in them that must be `Send` or `Sync`: checked
    /// once what it captures is known.
    later_auto_traits: Vec<(Ty, AutoTraits, Span)>,
    /// Closures that must be `Copy` (`true`) or `Clone` (`F: Copy`,
    /// `c.clone()`): checked once what they capture is known.
    later_closure_traits: Vec<(Ty, bool, Span)>,
    /// Set once `analyze_captures` knows what closures capture: from then on
    /// `is_copy`/`cloneable` answer for a closure by its captures (rustc's
    /// rule), before that a closure is neither.
    captures_known: bool,
    /// Calls with bounded type arguments, for [`FnCx::infer_from_impls`]
    /// again once the whole function is checked, and E0282 if they're
    /// unknown.
    bounded_calls: Vec<BoundedCall>,
    /// Set while checking a call's callee when it's a path: a function
    /// named there takes the call's type arguments, not its own.
    callee_path: bool,
    string_methods: Vec<Span>,
    slice_coercions: Vec<(Span, SliceFrom)>,
    /// Explicit type arguments of the call being checked (`f::<T>()`).
    explicit_type_args: Vec<Ty>,
    /// The `Self` type of a trait method called as `T::f(..)`.
    explicit_self: Option<Ty>,
    /// The trait's arguments for a `T::f(..)` call through a bound.
    explicit_trait_args: Vec<Ty>,
    /// `W::<u8>::make()`: the type the path names, with its arguments,
    /// which the impl's `Self` must be. For this call only.
    explicit_owner: Option<Ty>,
    /// The expected element type of the `vec![..]` being checked, when it's
    /// a pointer to a trait object.
    vec_elements: Option<Ty>,
    /// The signature a closure argument is expected to have, from the
    /// callee's `Fn` bound (so `|v| v + 1` gets its parameter types).
    expected_closure: Option<(Vec<Ty>, Ty)>,
    /// The closure being checked is a `let`'s whole value, with no type
    /// written for it (`let f = |x: &mut Vec<&str>| ..;`): nothing gives
    /// it a signature but its own parameters.
    closure_unexpected: bool,
    diagnostics: Vec<Diagnostic>,
    ret: Ty,
    /// The return type as written, for a label at it.
    ret_span: Option<Span>,
    /// Expressions a fix can put a suffix after or a prefix before without
    /// changing what they mean (`x`, `f(y)`, `s.len()`, `"a"`), and those
    /// that are integer literals without a suffix (`2`).
    simple: HashSet<Span>,
    int_literals: HashSet<Span>,
    /// Every integer literal's value, and whether it's negated (`-129`),
    /// to check it fits its type.
    literal_values: Vec<(Span, u128, bool)>,
    /// The expression being checked has an expected type (not `()`): an
    /// `if` without `else` then has no value when false (E0317).
    value_wanted: bool,
    /// What set the type a value is being compared with: a label at it
    /// for a mismatch (the return type, a `let`'s annotation, a parameter).
    cause: Option<(Span, String)>,
    loops: Vec<LoopCx>,
    diverges: bool,
}

mod array;
mod body;
mod call;
mod captures;
mod closure;
mod coerce;
mod convert;
mod exhaustive;
mod expr;
mod fmt;
mod infer;
mod items;
mod lazy;
mod lifetimes;
mod ops;
mod ord;
mod pat;
mod structs;
mod traits;

use captures::Code;
pub use fmt::{arg_kind, dyn_text_method, fmt_method, is_glam};
use items::{adt_generics, impl_self, param_bounds};
use lazy::{Uses, check_used_prelude};
use ops::operator_name;

#[cfg(test)]
mod tests;

/// The method or associated item in `names` closest to `name`, as rustc
/// finds one (see [`crate::resolve::best_match`]).
fn similar<'n>(name: &str, names: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    crate::resolve::best_match(name, names, true)
}
