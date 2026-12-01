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

use crate::resolve::{DefId, DefKind, Reference, Resolution};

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
    /// Bevy's `Query<(&mut A, &B)>`: the components each item borrows,
    /// with whether each is mutable.
    Query(Vec<(bool, Ty)>),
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
    /// type implementing the trait, plus that type's method table.
    Dyn(DefId),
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

/// The length of an array whose length isn't known (see [`Ty::Array`]).
pub const ARRAY_LEN_UNKNOWN: u64 = u64::MAX;

impl Ty {
    /// Whether the type contains no [`Ty::Unknown`] or unsolved variables.
    pub fn is_known(&self) -> bool {
        match self {
            Ty::Unknown | Ty::Infer(_) => false,
            Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().all(Ty::is_known),
            Ty::Query(items) => items.iter().all(|(_, t)| t.is_known()),
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                t.is_known()
            }
            Ty::Assoc(t, _) => t.is_known(),
            Ty::FnDef(_, ts) => ts.iter().all(Ty::is_known),
            Ty::FnPtr(ps, r) => ps.iter().all(Ty::is_known) && r.is_known(),
            _ => true,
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
            Ty::Query(items) => {
                let items: Vec<String> = items
                    .iter()
                    .map(|(m, t)| format!("&{}{}", if *m { "mut " } else { "" }, t.display(res)))
                    .collect();
                if items.len() == 1 {
                    format!("Query<{}>", items[0])
                } else {
                    format!("Query<({})>", items.join(", "))
                }
            }
            Ty::Closure(..) => "{closure}".to_owned(),
            Ty::Dyn(t) => format!("dyn {}", res.def(*t).name),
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
            Ty::Query(items) => Ty::Query(items.iter().map(|(m, t)| (*m, t.subst(map))).collect()),
            Ty::Assoc(t, d) => Ty::Assoc(Box::new(t.subst(map)), *d),
            Ty::Closure(id, args) => Ty::Closure(*id, args.iter().map(|t| t.subst(map)).collect()),
            Ty::FnDef(d, args) => Ty::FnDef(*d, args.iter().map(|t| t.subst(map)).collect()),
            Ty::FnPtr(ps, r) => Ty::FnPtr(
                ps.iter().map(|t| t.subst(map)).collect(),
                Box::new(r.subst(map)),
            ),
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

/// Finds the variables a closure body uses that are declared outside it.
struct Captures<'t, 'a> {
    t: &'t Tables<'a>,
    /// The closure's span: variables declared inside it aren't captures.
    span: Span,
    found: Vec<DefId>,
    /// Captured variables the closure changes: assigned, borrowed `&mut`,
    /// or (if declared `mut`) used as a method receiver.
    changed: HashSet<DefId>,
}

impl Captures<'_, '_> {
    /// The variable at the root of a place expression (`p` in `p.x.y`).
    fn root(&self, e: &ast::Expr) -> Option<DefId> {
        match &e.kind {
            ExprKind::Path(p) => self.t.path_def(p),
            ExprKind::Field { expr, .. }
            | ExprKind::Paren(expr)
            | ExprKind::Index { expr, .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => self.root(expr),
            _ => None,
        }
    }
}

impl Visitor for Captures<'_, '_> {
    fn visit_expr(&mut self, e: &ast::Expr) {
        let changed = match &e.kind {
            ExprKind::Assign { lhs, .. } | ExprKind::AssignOp { lhs, .. } => self.root(lhs),
            ExprKind::Ref {
                mutability: Mutability::Mut,
                expr,
            } => self.root(expr),
            ExprKind::MethodCall { receiver, .. } => {
                self.root(receiver).filter(|d| self.t.res.def(*d).mutable)
            }
            _ => None,
        };
        if let Some(def) = changed {
            self.changed.insert(def);
        }
        if let ExprKind::Path(p) = &e.kind
            && let Some(def) = self.t.path_def(p)
            && matches!(self.t.res.def(def).kind, DefKind::Local | DefKind::Param)
        {
            let at = self.t.res.def(def).name_span.start;
            let inside = self.span.start <= at && at < self.span.end;
            if !inside && !self.found.contains(&def) {
                self.found.push(def);
            }
        }
        visit::walk_expr(self, e);
    }
}

/// Whether `ty` is Bevy's `Entity` (from the host bindings), which queries
/// yield by value rather than by reference.
pub fn is_entity(ty: &Ty, res: &Resolution) -> bool {
    matches!(ty, Ty::Adt(d, _) if res.def(*d).name == "Entity")
}

/// A closure's parameter and return types, and the variables it captures
/// with their types, in order of first use.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosureInfo {
    /// The generic parameters of the function the closure is in, in a fixed
    /// order (by id): what [`Ty::Closure`]'s arguments stand for.
    pub generics: Vec<DefId>,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub captures: Vec<Capture>,
}

/// A variable a closure uses from outside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub def: DefId,
    pub ty: Ty,
    pub mode: CaptureMode,
}

impl Capture {
    /// The type the closure stores: the value, or a reference to it.
    pub fn stored_ty(&self) -> Ty {
        match self.mode {
            CaptureMode::Value => self.ty.clone(),
            CaptureMode::Ref => Ty::Ref(false, Box::new(self.ty.clone())),
            CaptureMode::Mut => Ty::Ref(true, Box::new(self.ty.clone())),
        }
    }
}

/// How a closure captures a variable, as in Rust: by reference, by mutable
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
}

/// `ty` with the associated types of known types replaced by their impls'
/// (`Counter::Item` is `i32`).
pub fn normalize_with(values: &[AssocValue], ty: &Ty) -> Ty {
    let n = |t: &Ty| normalize_with(values, t);
    match ty {
        Ty::Assoc(t, decl) => {
            let t = n(t);
            for v in values.iter().filter(|v| v.decl == *decl) {
                let mut map = HashMap::default();
                if match_ty(&v.self_ty, &t, &mut map) {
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
        Ty::Query(items) => Ty::Query(items.iter().map(|(m, t)| (*m, n(t))).collect()),
        Ty::FnDef(d, args) => Ty::FnDef(*d, args.iter().map(n).collect()),
        Ty::FnPtr(ps, r) => Ty::FnPtr(ps.iter().map(n).collect(), Box::new(n(r))),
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
#[derive(Debug, Default)]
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
    /// the referenced type and the trait.
    pub dyn_coercions: HashMap<Span, (Ty, DefId)>,
    /// Where a reference to a reference is passed as the inner reference
    /// (`&arena` as `&Arena` when `arena: Res<Arena>`), by the expression's
    /// span: how many references to look through.
    pub deref_coercions: HashMap<Span, u32>,
    /// Operators on structs and enums (`a + b`, `-a`, `a += b`), by the
    /// expression's span: the method they call (`Add::add` of the type's
    /// impl). Its type arguments are in [`TypeckResults::call_type_args`].
    pub operator_methods: HashMap<Span, DefId>,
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
    /// Calls of `T::from(x)` for a type with several `From` impls, by the
    /// call's span: the impl's `from` that takes `x`'s type. Its type
    /// arguments are in [`TypeckResults::call_type_args`].
    pub call_overrides: HashMap<Span, DefId>,
    /// `for x in &map` over a type that isn't an iterator, by the loop
    /// expression's span: the `iter` (or `iter_mut`, `into_iter`) method
    /// that gives one, its type arguments, and its iterator's type.
    pub for_iter_methods: HashMap<Span, (DefId, Vec<Ty>, Ty)>,
    /// `x.into()`, by the call's span: the target type's `from` (with its
    /// type arguments), or `None` when `x` already has the target type.
    pub into_calls: HashMap<Span, Option<(DefId, Vec<Ty>)>>,
    /// `x?` whose error the function's error type is made `From`, by the
    /// `?` expression's span: that `from`, and its type arguments.
    pub try_conversions: HashMap<Span, (DefId, Vec<Ty>)>,
    /// Method calls on arrays (`a.len()`, `a.sort()`), by the call's span:
    /// `Vec`'s method, called on a copy of the array as a `Vec` (and, for
    /// `sort`, `reverse` and `swap`, copied back). `a.to_vec()` is in it too,
    /// with no method.
    pub array_methods: HashSet<Span>,
    /// `&String`s passed as `&str`, by the expression's span: `as_str()`.
    pub string_derefs: HashSet<Span>,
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
    /// Generic parameters bounded by `Copy`: their values are copied.
    pub copy_params: HashSet<DefId>,
    /// How many type parameters each trait has (`Sum<A>`: 1). A trait
    /// method's type arguments are `Self`, these, then its own.
    pub trait_generics: HashMap<DefId, usize>,
    /// Every impl of a trait.
    pub trait_impls: Vec<TraitImpl>,
    /// The prelude's functions that were checked, because the program uses
    /// them: only those can be compiled (the program's own are all
    /// checked).
    pub checked_fns: HashSet<DefId>,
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
    };
    collect.visit_file(file);
    let mut out = TypeckResults {
        assoc_values: tables.assoc_values.clone(),
        trait_generics: tables.trait_generics.clone(),
        trait_impls: tables.trait_impls.clone(),
        copy_params: tables.copy_params.clone(),
        ..TypeckResults::default()
    };
    let mut bodies = Bodies {
        tables: &tables,
        out: &mut out,
        ctx: Vec::new(),
        own_len,
        uses: Uses::default(),
    };
    bodies.visit_file(file);
    if let Some(own_len) = own_len {
        let uses = std::mem::take(&mut bodies.uses);
        check_used_prelude(file, &tables, &mut out, own_len, uses);
    }
    out.diagnostics.sort_by_key(|d| d.span.start);
    out
}

/// What checked code uses: definitions it names or calls, and the types of
/// its values (their owners: structs, enums, traits and primitives).
#[derive(Default)]
struct Uses {
    defs: Vec<DefId>,
    owners: Vec<DefId>,
}

/// A prelude function, checked if the program uses it.
struct Pending<'f> {
    f: &'f ast::FnItem,
    ctx: Ctx,
    /// The type its `impl` is for (a struct, enum or primitive).
    owner: Option<DefId>,
    /// It's in an `impl Trait for Type`.
    in_trait_impl: bool,
}

/// The prelude's functions (from `own_len` on), and their consts, which
/// are checked anyway.
fn collect_pending<'f>(
    items: &'f [ast::Item],
    tables: &Tables,
    own_len: u32,
    out: &mut Vec<Pending<'f>>,
) {
    let no_ctx = || Ctx {
        self_ty: Ty::Unknown,
        generics: Vec::new(),
    };
    for item in items {
        if item.span.end <= own_len {
            continue;
        }
        match &item.kind {
            ast::ItemKind::Fn(f) if f.body.is_some() => out.push(Pending {
                f,
                ctx: no_ctx(),
                owner: None,
                in_trait_impl: false,
            }),
            ast::ItemKind::Impl(i) => {
                let self_ty = impl_self(tables, i);
                // (`impl Concat for &str` belongs with `str`.)
                let owner = match self_ty.strip_refs() {
                    Ty::Adt(d, _) => Some(*d),
                    t => tables.primitive(t),
                };
                let ctx = Ctx {
                    self_ty,
                    generics: tables.generics(&i.generics),
                };
                for a in &i.items {
                    if let ast::AssocItemKind::Fn(f) = &a.kind
                        && f.body.is_some()
                    {
                        out.push(Pending {
                            f,
                            ctx: ctx.clone(),
                            owner,
                            in_trait_impl: i.trait_ref.is_some(),
                        });
                    }
                }
            }
            ast::ItemKind::Trait(t) => {
                let ctx = Ctx {
                    self_ty: tables.named(&t.name).map_or(Ty::Unknown, Ty::Param),
                    generics: tables.generics(&t.generics),
                };
                for a in &t.items {
                    if let ast::AssocItemKind::Fn(f) = &a.kind
                        && f.body.is_some()
                    {
                        out.push(Pending {
                            f,
                            ctx: ctx.clone(),
                            owner: None,
                            in_trait_impl: false,
                        });
                    }
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_pending(items, tables, own_len, out);
                }
            }
            _ => {}
        }
    }
}

/// Checks the prelude functions the program uses, until nothing new is
/// used: a function or method it names or calls; every method of a
/// prelude struct or enum one of its values has (code generation calls
/// some without them being named: `next` in a `for` loop, `as_str` for a
/// `&String` passed as `&str`); and every impl's method of a trait method
/// it calls (`S::sum`, through a bound, is an impl's `sum`). Primitive
/// types' methods are checked one by one, as they're named, except
/// `str`'s.
/// Prelude methods code generation calls on the types a program has,
/// without the program naming them: `next` for `for` loops, `as_str` for a
/// `&String` passed as `&str`, `from_host_text` for `format!`, comparisons,
/// clones, hashes, a `Formatter`'s for `impl Display`, and a `HashMap`'s
/// `index` for `map[&key]`.
const CALLED_BY_CODEGEN: &[&str] = &[
    "next",
    "index",
    "as_str",
    "from_host_text",
    "clone",
    "to_vec",
    "elements_eq",
    "elements_cmp",
    "eq_str",
    "cmp_str",
    "hash_elements",
    "new",
    "with_spec",
    "write_str",
    "into_text",
    "fmt",
];

fn check_used_prelude(
    file: &ast::SourceFile,
    tables: &Tables,
    out: &mut TypeckResults,
    own_len: u32,
    uses: Uses,
) {
    let mut pending = Vec::new();
    collect_pending(&file.items, tables, own_len, &mut pending);
    let res = tables.res;
    let mut by_def: HashMap<DefId, usize> = HashMap::default();
    let mut by_owner: HashMap<DefId, Vec<usize>> = HashMap::default();
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::default();
    for (i, p) in pending.iter().enumerate() {
        if let Some(d) = tables.named(&p.f.sig.name) {
            by_def.insert(d, i);
        }
        if let Some(o) = p.owner {
            by_owner.entry(o).or_default().push(i);
        }
        by_name
            .entry(p.f.sig.name.name.as_str())
            .or_default()
            .push(i);
    }
    let mut queue: Vec<usize> = Vec::new();
    // Comparisons with `Ordering`, which code generation calls for `cmp`,
    // `partial_cmp` and impls of `PartialOrd`, even in generic code.
    for name in [
        "ordering_from_sign",
        "partial_ordering_from_sign",
        "sign_of_ordering",
        "sign_of_partial_ordering",
        "partial_ordering_holds",
        "hash_mix",
        "hash_str",
        // What a value going out of scope calls.
        "drop_in_place",
    ] {
        queue.extend(by_name.get(name).into_iter().flatten().copied());
    }
    // The resolver's references, by where they start: what each body names.
    let mut refs: Vec<(u32, DefId)> = res
        .references
        .iter()
        .map(|r| (r.span.start, r.def))
        .collect();
    refs.sort_unstable_by_key(|r| r.0);
    let mut done = vec![false; pending.len()];
    let mut seen_defs: HashSet<DefId> = HashSet::default();
    let mut seen_owners: HashSet<DefId> = HashSet::default();
    // Trait methods the program calls, whose impls are checked for each
    // type it has.
    let mut called: HashSet<&str> = HashSet::default();
    let mut defs = uses.defs;
    let mut owners = uses.owners;
    loop {
        for d in defs.drain(..) {
            if !seen_defs.insert(d) {
                continue;
            }
            if let Some(&i) = by_def.get(&d) {
                queue.push(i);
            }
            let def = res.def(d);
            // `rand::random_range(..)` becomes a call of `rand::sample_between`.
            if def.name == "random_range" {
                queue.extend(by_name.get("sample_between").into_iter().flatten().copied());
            }
            match def.kind {
                DefKind::Struct | DefKind::Enum => owners.push(d),
                DefKind::Variant => owners.extend(def.parent),
                // A trait's method: its default, and the impls' for the
                // types the program has (and those it gets later).
                DefKind::Method
                    if def
                        .parent
                        .is_some_and(|p| res.def(p).kind == DefKind::Trait) =>
                {
                    called.insert(def.name.as_str());
                    queue.extend(
                        by_name
                            .get(def.name.as_str())
                            .into_iter()
                            .flatten()
                            .copied()
                            .filter(|&i| {
                                pending[i].owner.is_some_and(|o| seen_owners.contains(&o))
                                    || tables.named(&pending[i].f.sig.name) == Some(d)
                            }),
                    );
                }
                _ => {}
            }
        }
        for o in owners.drain(..) {
            if !seen_owners.insert(o) {
                continue;
            }
            // The type's methods code generation calls without the program
            // naming them, and its impls of trait methods the program calls.
            queue.extend(
                by_owner
                    .get(&o)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&i| {
                        let name = pending[i].f.sig.name.name.as_str();
                        CALLED_BY_CODEGEN.contains(&name)
                            || (pending[i].in_trait_impl && called.contains(name))
                    }),
            );
        }
        let Some(i) = queue.pop() else { break };
        if std::mem::replace(&mut done[i], true) {
            continue;
        }
        let p = &pending[i];
        let Some(body) = &p.f.body else { continue };
        if let Some(d) = tables.named(&p.f.sig.name) {
            out.checked_fns.insert(d);
        }
        let mut allowed: HashSet<DefId> = p.ctx.generics.iter().copied().collect();
        allowed.extend(tables.generics(&p.f.sig.generics));
        let mut cx = FnCx::new(tables, p.ctx.self_ty.clone(), allowed);
        cx.check_fn(p.f, body);
        let used = cx.uses();
        defs.extend(used.defs);
        owners.extend(used.owners);
        cx.finish(out);
        // What its body names.
        let span = body.span;
        let from = refs.partition_point(|r| r.0 < span.start);
        defs.extend(
            refs[from..]
                .iter()
                .take_while(|r| r.0 < span.end)
                .map(|r| r.1),
        );
    }
}

fn adt_generics(items: &[ast::Item], tables: &mut Tables) {
    for item in items {
        let (name, generics) = match &item.kind {
            ast::ItemKind::Struct(s) => (&s.name, &s.generics),
            ast::ItemKind::Enum(e) => (&e.name, &e.generics),
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    adt_generics(items, tables);
                }
                continue;
            }
            _ => continue,
        };
        if let Some(def) = tables.named(name) {
            let g = tables.generics(generics);
            tables.adt_generics.insert(def, g);
        }
    }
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
}

/// What `Self` means and which generic parameters are in scope.
#[derive(Clone)]
struct Ctx {
    self_ty: Ty,
    generics: Vec<DefId>,
}

struct Tables<'a> {
    res: &'a Resolution,
    /// Definitions by the start of their name.
    def_named: HashMap<u32, DefId>,
    fns: HashMap<DefId, FnInfo>,
    adts: HashMap<DefId, AdtInfo>,
    /// The generic parameters of each struct and enum.
    adt_generics: HashMap<DefId, Vec<DefId>>,
    /// Generic parameters bounded by `Fn(A, B) -> C` (or `FnMut`,
    /// `FnOnce`): the argument and result types.
    fn_bounds: HashMap<DefId, (Vec<ast::Ty>, Option<ast::Ty>)>,
    /// The traits (defined in the file) each generic parameter is bounded by.
    trait_bounds: HashMap<DefId, Vec<DefId>>,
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
    consts: HashMap<DefId, (ast::Ty, Ty)>,
    /// `type Name<T> = ..;`: what it stands for, and its generic parameters.
    type_aliases: HashMap<DefId, (ast::Ty, Vec<DefId>)>,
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
    /// Every generic parameter, for lowering those bounds.
    all_generics: HashSet<DefId>,
    /// See [`TypeckResults::trait_generics`].
    trait_generics: HashMap<DefId, usize>,
    /// See [`TypeckResults::trait_impls`].
    trait_impls: Vec<TraitImpl>,
    /// See [`TypeckResults::copy_params`].
    copy_params: HashSet<DefId>,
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

impl<'a> Tables<'a> {
    fn new(res: &'a Resolution) -> Self {
        let def_named = res
            .defs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.name_span.start, DefId(i as u32)))
            .collect();
        let mut methods_of: HashMap<DefId, Vec<DefId>> = HashMap::default();
        let mut primitives = HashMap::default();
        let mut self_params = std::collections::BTreeMap::new();
        let mut shorthands = HashMap::default();
        for (i, d) in res.defs.iter().enumerate() {
            let def = DefId(i as u32);
            match d.kind {
                DefKind::Method | DefKind::Function => {
                    if let Some(p) = d.parent {
                        methods_of.entry(p).or_default().push(def);
                    }
                }
                DefKind::Primitive => {
                    primitives.insert(d.name.clone(), def);
                }
                DefKind::Param if d.name == "self" => {
                    self_params.insert(d.name_span.start, def);
                }
                _ => {}
            }
            if d.shorthand {
                shorthands.insert(d.name_span.start, def);
            }
        }
        let mut traits_of: HashMap<DefId, Vec<DefId>> = HashMap::default();
        for imp in &res.impls {
            if let (Some(ty), Some(tr)) = (imp.self_ty, imp.trait_) {
                traits_of.entry(ty).or_default().push(tr);
            }
        }
        Self {
            res,
            def_named,
            methods_of,
            traits_of,
            primitives,
            self_params,
            shorthands,
            fns: HashMap::default(),
            adts: HashMap::default(),
            adt_generics: HashMap::default(),
            fn_bounds: HashMap::default(),
            trait_bounds: HashMap::default(),
            method_where: HashMap::default(),
            own_bounds: HashSet::default(),
            self_bounds: HashMap::default(),
            consts: HashMap::default(),
            type_aliases: HashMap::default(),
            const_values: HashMap::default(),
            assoc_types: HashMap::default(),
            assoc_values: Vec::new(),
            assoc_bounds: HashMap::default(),
            trait_generics: HashMap::default(),
            trait_impls: Vec::new(),
            copy_params: HashSet::default(),
            bound_args: HashMap::default(),
            all_generics: res
                .defs
                .iter()
                .enumerate()
                .filter(|(_, d)| d.kind == DefKind::GenericParam)
                .map(|(i, _)| DefId(i as u32))
                .collect(),
            vec_def: prelude_struct(res, "Vec"),
            string_def: prelude_struct(res, "String"),
            box_def: prelude_struct(res, "Box"),
            display_def: std_item(res, "fmt", "Display", DefKind::Trait),
            debug_def: std_item(res, "fmt", "Debug", DefKind::Trait),
            fmt_error_def: std_item(res, "fmt", "Error", DefKind::Struct),
            ordering_def: std_item(res, "cmp", "Ordering", DefKind::Enum),
        }
    }

    /// The prelude's `Option`.
    fn option_def(&self) -> Option<DefId> {
        prelude_enum(self.res, "Option")
    }

    /// The prelude's `Result`.
    fn result_def(&self) -> Option<DefId> {
        prelude_enum(self.res, "Result")
    }

    fn named(&self, ident: &ast::Ident) -> Option<DefId> {
        self.def_named
            .get(&ident.span.start)
            .copied()
            .filter(|d| self.res.def(*d).name == ident.name)
    }

    /// The value of a whole-number constant expression: literals,
    /// constants, `+ - * / %` and casts. For array lengths.
    fn const_int(&self, e: &ast::Expr) -> Option<u64> {
        match &e.kind {
            ExprKind::Lit(l) if l.kind == ast::LitKind::Int => {
                oxeon_syntax::lit::parse_int(&l.text).and_then(|v| u64::try_from(v).ok())
            }
            ExprKind::Paren(inner) | ExprKind::Cast { expr: inner, .. } => self.const_int(inner),
            ExprKind::Path(p) => self
                .path_def(p)
                .and_then(|d| self.const_values.get(&d).copied()),
            ExprKind::Binary { op, lhs, rhs } => {
                let (a, b) = (self.const_int(lhs)?, self.const_int(rhs)?);
                match op {
                    BinaryOp::Add => a.checked_add(b),
                    BinaryOp::Sub => a.checked_sub(b),
                    BinaryOp::Mul => a.checked_mul(b),
                    BinaryOp::Div => a.checked_div(b),
                    BinaryOp::Rem => a.checked_rem(b),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What a path refers to, from the name resolver.
    fn path_def(&self, path: &ast::Path) -> Option<DefId> {
        let last = path.segments.last()?;
        self.res.use_at(last.ident.span.start)
    }

    /// Records a method's `where Self: Trait` bounds.
    fn record_self_bounds(&mut self, def: DefId, generics: &ast::Generics) {
        for w in &generics.where_clause {
            if let ast::WherePredicate::Bound { ty, bounds, .. } = w
                && let TyKind::Path(path) = &ty.kind
                && let [seg] = path.segments.as_slice()
                && seg.ident.name == "Self"
            {
                for b in bounds {
                    if let ast::GenericBound::Trait { path, .. } = b
                        && let Some(tr) = self.path_def(path)
                        && self.res.def(tr).kind == DefKind::Trait
                    {
                        self.self_bounds.entry(def).or_default().push(tr);
                    }
                }
            }
        }
    }

    /// Records the bounds of generic parameters (inline, and in `where`):
    /// traits, `Fn(..) -> ..`, and associated types they fix.
    fn record_fn_bounds(&mut self, generics: &ast::Generics, method: Option<DefId>) {
        let mut pairs: Vec<(DefId, &[ast::GenericBound])> = Vec::new();
        let mut own: Vec<DefId> = Vec::new();
        for p in &generics.params {
            if let ast::GenericParam::Type { name, bounds, .. } = p
                && let Some(def) = self.named(name)
            {
                pairs.push((def, bounds));
                own.push(def);
            }
        }
        for w in &generics.where_clause {
            if let ast::WherePredicate::Bound { ty, bounds, .. } = w
                && let TyKind::Path(path) = &ty.kind
                && let [seg] = path.segments.as_slice()
                && let Some(def) = self.res.use_at(seg.ident.span.start)
                && self.res.def(def).kind == DefKind::GenericParam
            {
                pairs.push((def, bounds));
            }
        }
        for (def, bounds) in pairs {
            for b in bounds {
                let ast::GenericBound::Trait { path, .. } = b else {
                    continue;
                };
                if let Some(tr) = self.path_def(path)
                    && self.res.def(tr).kind == DefKind::Trait
                {
                    let list = self.trait_bounds.entry(def).or_default();
                    if !list.contains(&tr) {
                        list.push(tr);
                    }
                    match method {
                        Some(m) if !own.contains(&def) => {
                            self.method_where.entry((def, tr)).or_default().push(m);
                        }
                        _ => {
                            self.own_bounds.insert((def, tr));
                        }
                    }
                    // `Iterator<Item = u32>`, and `Sum<A>`'s `A`.
                    if let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
                        path.segments.last().and_then(|s| s.args.as_ref())
                    {
                        let types: Vec<ast::Ty> = args
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(t.clone()),
                                _ => None,
                            })
                            .collect();
                        if !types.is_empty() {
                            self.bound_args.insert((def, tr), types);
                        }
                        for a in args {
                            if let ast::GenericArg::Binding { name, ty } = a
                                && let Some(decl) = self.trait_assoc(tr, &name.name)
                            {
                                self.assoc_bounds.insert((def, decl), ty.clone());
                            }
                        }
                    }
                }
                let Some(last) = path.segments.last() else {
                    continue;
                };
                if last.ident.name == "Copy" {
                    self.copy_params.insert(def);
                }
                if let (
                    "Fn" | "FnMut" | "FnOnce",
                    Some(ast::GenericArgs::Parenthesized { inputs, output, .. }),
                ) = (last.ident.name.as_str(), &last.args)
                {
                    self.fn_bounds
                        .insert(def, (inputs.clone(), output.as_deref().cloned()));
                }
            }
        }
    }

    /// The prelude's `Range` (or `RangeInclusive`).
    fn range_def(&self, inclusive: bool) -> Option<DefId> {
        prelude_struct(self.res, if inclusive { "RangeInclusive" } else { "Range" })
    }

    /// The prelude's range struct for a range written with or without a
    /// start and an end: `Range`, `RangeFrom`, `RangeTo`, ...
    fn range_struct(&self, start: bool, end: bool, inclusive: bool) -> Option<DefId> {
        let name = match (start, end, inclusive) {
            (true, true, false) => "Range",
            (true, true, true) => "RangeInclusive",
            (true, false, _) => "RangeFrom",
            (false, true, false) => "RangeTo",
            (false, true, true) => "RangeToInclusive",
            (false, false, _) => "RangeFull",
        };
        prelude_struct(self.res, name)
    }

    /// Whether `d` is one of the prelude's range structs.
    fn is_range_struct(&self, d: DefId) -> bool {
        [
            "Range",
            "RangeInclusive",
            "RangeFrom",
            "RangeTo",
            "RangeToInclusive",
            "RangeFull",
        ]
        .iter()
        .any(|n| prelude_struct(self.res, n) == Some(d))
    }

    /// The prelude's `Iterator` trait.
    fn iterator_trait(&self) -> Option<DefId> {
        self.res
            .defs
            .iter()
            .rposition(|d| d.kind == DefKind::Trait && d.name == "Iterator")
            .map(|i| DefId(i as u32))
    }

    /// The associated type `name` that trait `tr` declares.
    fn trait_assoc(&self, tr: DefId, name: &str) -> Option<DefId> {
        self.res
            .defs
            .iter()
            .position(|d| d.kind == DefKind::AssocType && d.parent == Some(tr) && d.name == name)
            .map(|i| DefId(i as u32))
    }

    /// `ty` with associated types resolved: by an impl, for a known type,
    /// or by a bound (`I: Iterator<Item = u32>`), for a parameter.
    fn normalize(&self, ty: &Ty) -> Ty {
        let ty = normalize_with(&self.assoc_values, ty);
        self.normalize_bounds(&ty)
    }

    fn normalize_bounds(&self, ty: &Ty) -> Ty {
        let n = |t: &Ty| self.normalize_bounds(t);
        match ty {
            Ty::Assoc(t, decl) => {
                if let Ty::Param(p) = **t
                    && let Some(bound) = self.assoc_bounds.get(&(p, *decl))
                {
                    let lowered = self.lower(bound, &Ty::Unknown, &self.all_generics);
                    return self.normalize(&lowered);
                }
                Ty::Assoc(Box::new(n(t)), *decl)
            }
            Ty::Adt(d, args) => Ty::Adt(*d, args.iter().map(n).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(n).collect()),
            Ty::Ref(m, t) => Ty::Ref(*m, Box::new(n(t))),
            Ty::Box(t) => Ty::Box(Box::new(n(t))),
            Ty::Array(t, len) => Ty::Array(Box::new(n(t)), *len),
            Ty::Slice(t) => Ty::Slice(Box::new(n(t))),
            Ty::Range(t) => Ty::Range(Box::new(n(t))),
            t => t.clone(),
        }
    }

    fn generics(&self, generics: &ast::Generics) -> Vec<DefId> {
        generics
            .params
            .iter()
            .filter_map(|p| match p {
                ast::GenericParam::Type { name, .. } | ast::GenericParam::Const { name, .. } => {
                    self.named(name)
                }
                ast::GenericParam::Lifetime { .. } => None,
            })
            .collect()
    }

    /// Converts a written type. Generic parameters outside `allowed` (seen
    /// from outside their function) become unknown.
    fn lower(&self, ty: &ast::Ty, self_ty: &Ty, allowed: &HashSet<DefId>) -> Ty {
        match &ty.kind {
            TyKind::Path(path) => {
                if let [seg] = path.segments.as_slice()
                    && seg.ident.name == "Self"
                {
                    return self_ty.clone();
                }
                if let [seg] = path.segments.as_slice()
                    && seg.args.is_none()
                    && self.path_def(path).is_none()
                {
                    let name = seg.ident.name.as_str();
                    if let Some(i) = IntTy::from_name(name) {
                        return Ty::Int(i);
                    }
                    return match name {
                        "f32" => Ty::Float(FloatTy::F32),
                        "f64" => Ty::Float(FloatTy::F64),
                        "bool" => Ty::Bool,
                        "char" => Ty::Char,
                        "str" => Ty::Str,
                        "Self" => self_ty.clone(),
                        _ => Ty::Unknown,
                    };
                }
                // `Range<T>` (and `std::ops::Range<T>`, `RangeInclusive<T>`).
                if self.path_def(path).is_none()
                    && let Some(last) = path.segments.last()
                    && matches!(last.ident.name.as_str(), "Range" | "RangeInclusive")
                    && let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &last.args
                    && let [ast::GenericArg::Type(t)] = args.as_slice()
                {
                    let inclusive = last.ident.name == "RangeInclusive";
                    let elem = self.lower(t, self_ty, allowed);
                    return match self.range_def(inclusive) {
                        Some(d) => Ty::Adt(d, vec![elem]),
                        None => Ty::Range(Box::new(elem)),
                    };
                }
                if self.path_def(path).is_none()
                    && let Some(bevy) = self.lower_bevy(path, self_ty, allowed)
                {
                    return bevy;
                }
                // `I::Item` for a parameter bounded by a trait declaring `Item`.
                if let [first, second] = path.segments.as_slice()
                    && let Some(p) = self.res.use_at(first.ident.span.start)
                    && self.res.def(p).kind == DefKind::GenericParam
                    && allowed.contains(&p)
                    && let Some(decl) = self
                        .trait_bounds
                        .get(&p)
                        .into_iter()
                        .flatten()
                        .find_map(|tr| self.trait_assoc(*tr, &second.ident.name))
                {
                    return self.normalize(&Ty::Assoc(Box::new(Ty::Param(p)), decl));
                }
                match self.path_def(path) {
                    Some(d) => match self.res.def(d).kind {
                        DefKind::Struct | DefKind::Enum => {
                            let n = self.adt_generics.get(&d).map_or(0, Vec::len);
                            let given: Vec<Ty> =
                                match path.segments.last().and_then(|s| s.args.as_ref()) {
                                    Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                                        .iter()
                                        .filter_map(|a| match a {
                                            ast::GenericArg::Type(t) => {
                                                Some(self.lower(t, self_ty, allowed))
                                            }
                                            _ => None,
                                        })
                                        .collect(),
                                    _ => Vec::new(),
                                };
                            let args = if given.len() == n {
                                given
                            } else {
                                vec![Ty::Unknown; n]
                            };
                            match args.as_slice() {
                                [t] if Some(d) == self.box_def => Ty::Box(Box::new(t.clone())),
                                _ => Ty::Adt(d, args),
                            }
                        }
                        DefKind::GenericParam if allowed.contains(&d) => Ty::Param(d),
                        // `type Res<T> = Result<T, Error>;`: what it stands
                        // for, with the given arguments.
                        DefKind::TypeAlias => match self.type_aliases.get(&d) {
                            Some((ty, generics)) => {
                                let own: HashSet<DefId> = generics.iter().copied().collect();
                                let target = self.lower(ty, self_ty, &own);
                                let given: Vec<Ty> =
                                    match path.segments.last().and_then(|s| s.args.as_ref()) {
                                        Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                                            .iter()
                                            .filter_map(|a| match a {
                                                ast::GenericArg::Type(t) => {
                                                    Some(self.lower(t, self_ty, allowed))
                                                }
                                                _ => None,
                                            })
                                            .collect(),
                                        _ => Vec::new(),
                                    };
                                let map: HashMap<DefId, Ty> = generics
                                    .iter()
                                    .copied()
                                    .zip(given.into_iter().chain(std::iter::repeat(Ty::Unknown)))
                                    .collect();
                                target.subst(&map)
                            }
                            None => Ty::Unknown,
                        },
                        // `Self::Output` in an impl that says `type Output = Vec3;`.
                        DefKind::AssocType => match self.assoc_types.get(&d) {
                            Some((ty, self_ty, allowed)) => self.lower(ty, self_ty, allowed),
                            // `Self::Item` in a trait (or for a type the
                            // impl's `Self` stands for).
                            None if self
                                .res
                                .def(d)
                                .parent
                                .is_some_and(|p| self.res.def(p).kind == DefKind::Trait) =>
                            {
                                self.normalize(&Ty::Assoc(Box::new(self_ty.clone()), d))
                            }
                            None => Ty::Unknown,
                        },
                        _ => Ty::Unknown,
                    },
                    None if path.segments.len() == 1 && path.segments[0].ident.name == "Self" => {
                        self_ty.clone()
                    }
                    None => Ty::Unknown,
                }
            }
            TyKind::Ref { mutability, ty, .. } => Ty::Ref(
                *mutability == Mutability::Mut,
                Box::new(self.lower(ty, self_ty, allowed)),
            ),
            TyKind::Tuple(ts) if ts.is_empty() => Ty::Unit,
            TyKind::Tuple(ts) => {
                Ty::Tuple(ts.iter().map(|t| self.lower(t, self_ty, allowed)).collect())
            }
            TyKind::Array { elem, len } => Ty::Array(
                Box::new(self.lower(elem, self_ty, allowed)),
                self.const_int(len).unwrap_or(ARRAY_LEN_UNKNOWN),
            ),
            TyKind::Slice(t) => Ty::Slice(Box::new(self.lower(t, self_ty, allowed))),
            TyKind::Never => Ty::Never,
            TyKind::FnPtr { inputs, output, .. } => Ty::FnPtr(
                inputs
                    .iter()
                    .map(|t| self.lower(t, self_ty, allowed))
                    .collect(),
                Box::new(
                    output
                        .as_ref()
                        .map_or(Ty::Unit, |t| self.lower(t, self_ty, allowed)),
                ),
            ),
            // `dyn Trait` for a trait in the file.
            TyKind::DynTrait(bounds) => bounds
                .iter()
                .find_map(|b| match b {
                    ast::GenericBound::Trait { path, .. } => self
                        .path_def(path)
                        .filter(|d| self.res.def(*d).kind == DefKind::Trait),
                    _ => None,
                })
                .map_or(Ty::Unknown, Ty::Dyn),
            _ => Ty::Unknown,
        }
    }

    /// Bevy's system parameter types, which the language knows about:
    /// `Res<T>` and `ResMut<T>` are references to the resource, and
    /// `Query<D, F>` lists the components each item borrows.
    fn lower_bevy(&self, path: &ast::Path, self_ty: &Ty, allowed: &HashSet<DefId>) -> Option<Ty> {
        let last = path.segments.last()?;
        let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &last.args else {
            return None;
        };
        let first = args.iter().find_map(|a| match a {
            ast::GenericArg::Type(t) => Some(t),
            _ => None,
        })?;
        match last.ident.name.as_str() {
            "Res" => Some(Ty::Ref(
                false,
                Box::new(self.lower(first, self_ty, allowed)),
            )),
            "ResMut" => Some(Ty::Ref(true, Box::new(self.lower(first, self_ty, allowed)))),
            // A reader is a read-only query over the messages sent since the
            // system last ran: `for hit in reader.read()`.
            "MessageReader" => Some(Ty::Query(vec![(
                false,
                self.lower(first, self_ty, allowed),
            )])),
            "Query" => {
                let items = match &first.kind {
                    TyKind::Tuple(ts) => ts.iter().collect(),
                    _ => vec![first],
                };
                Some(Ty::Query(
                    items
                        .into_iter()
                        .map(|t| match &t.kind {
                            TyKind::Ref { mutability, ty, .. } => (
                                *mutability == Mutability::Mut,
                                self.lower(ty, self_ty, allowed),
                            ),
                            // `Entity` is yielded by value; it's the only
                            // non-reference item mods can query so far.
                            _ => (false, self.lower(t, self_ty, allowed)),
                        })
                        .collect(),
                ))
            }
            _ => None,
        }
    }

    /// Parameter and return types of something callable. `None` when it
    /// isn't defined in the file.
    /// A function's or tuple constructor's parameter types, result type,
    /// whether it takes `self`, and the generic parameters its types use
    /// (to be instantiated at each use).
    fn signature(&self, def: DefId) -> Option<(Vec<Ty>, Ty, bool, Vec<DefId>)> {
        if let Some(info) = self.fns.get(&def) {
            let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
            let mut params = Vec::new();
            let has_self = info.sig.self_param.is_some();
            if let Some(sp) = &info.sig.self_param {
                params.push(match &sp.kind {
                    ast::SelfKind::Value(_) => info.self_ty.clone(),
                    ast::SelfKind::Ref(_, m) => {
                        Ty::Ref(*m == Mutability::Mut, Box::new(info.self_ty.clone()))
                    }
                    ast::SelfKind::Explicit(_, ty) => self.lower(ty, &info.self_ty, &allowed),
                });
            }
            params.extend(
                info.sig
                    .params
                    .iter()
                    .map(|p| self.lower(&p.ty, &info.self_ty, &allowed)),
            );
            let ret = if info.is_async {
                Ty::Unknown
            } else {
                info.sig
                    .ret
                    .as_ref()
                    .map_or(Ty::Unit, |r| self.lower(r, &info.self_ty, &allowed))
            };
            return Some((params, ret, has_self, info.generics.clone()));
        }
        let adt = self.adts.get(&def)?;
        let allowed: HashSet<DefId> = adt.generics.iter().copied().collect();
        match &adt.fields {
            Fields::Tuple(tys) => Some((
                tys.iter()
                    .map(|t| self.lower(t, &adt.owner, &allowed))
                    .collect(),
                adt.owner.clone(),
                false,
                adt.generics.clone(),
            )),
            _ => None,
        }
    }

    /// A field's definition and type, in terms of the type's own generic
    /// parameters.
    fn field(&self, owner: DefId, name: &str) -> Option<(Option<DefId>, Ty)> {
        let adt = self.adts.get(&owner)?;
        let none: HashSet<DefId> = adt.generics.iter().copied().collect();
        match &adt.fields {
            Fields::Named(fields) => fields
                .iter()
                .find(|(n, ..)| n == name)
                .map(|(_, def, ty)| (*def, self.lower(ty, &adt.owner, &none))),
            Fields::Tuple(tys) => {
                let i: usize = name.parse().ok()?;
                tys.get(i).map(|t| (None, self.lower(t, &adt.owner, &none)))
            }
            Fields::Unit => None,
        }
    }

    /// The types of a struct's fields, in order, with `args` for its
    /// generic parameters. `None` for enums.
    pub(crate) fn struct_fields(&self, def: DefId, args: &[Ty]) -> Option<Vec<Ty>> {
        if !matches!(self.res.def(def).kind, DefKind::Struct | DefKind::Variant) {
            return None;
        }
        let adt = self.adts.get(&def)?;
        let none: HashSet<DefId> = adt.generics.iter().copied().collect();
        let map: HashMap<DefId, Ty> = adt
            .generics
            .iter()
            .copied()
            .zip(args.iter().cloned())
            .collect();
        let lower = |t: &ast::Ty| self.lower(t, &adt.owner, &none).subst(&map);
        Some(match &adt.fields {
            Fields::Named(fields) => fields.iter().map(|(_, _, t)| lower(t)).collect(),
            Fields::Tuple(tys) => tys.iter().map(lower).collect(),
            Fields::Unit => Vec::new(),
        })
    }

    /// Whether a logging macro can format a value of type `ty` with `kind`
    /// (`{}`, `{:?}`, `{:x}`, ..): numbers, `bool` and `char`, and for
    /// `{:?}` tuples and structs that derive `Debug` (and glam's vectors for
    /// `{}`), all through references.
    fn printable(&self, ty: &Ty, kind: format::Kind) -> Result<(), NotPrintable> {
        let scalar = |k: format::ArgKind| {
            if k.supports(kind) {
                Ok(())
            } else {
                Err(NotPrintable::Trait(ty.display(self.res), kind))
            }
        };
        match ty {
            Ty::Ref(_, t) => self.printable(t, kind),
            Ty::Int(IntTy::I128 | IntTy::U128) => Err(NotPrintable::Unsupported(
                "logging 128-bit integers isn't supported yet",
            )),
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char => {
                scalar(arg_kind(ty).expect("a scalar"))
            }
            Ty::Unknown | Ty::Never => Ok(()),
            Ty::Str => scalar(format::ArgKind::Str),
            Ty::Unit | Ty::Tuple(_) if kind != format::Kind::Debug => {
                Err(NotPrintable::Trait(ty.display(self.res), kind))
            }
            Ty::Unit => Ok(()),
            Ty::Tuple(ts) => ts.iter().try_for_each(|t| self.printable(t, kind)),
            Ty::Array(_, _) | Ty::Slice(_) if kind != format::Kind::Debug => {
                Err(NotPrintable::Trait(ty.display(self.res), kind))
            }
            Ty::Array(t, _) | Ty::Slice(t) => self.printable(t, format::Kind::Debug),
            Ty::Adt(..) if is_entity(ty, self.res) => scalar(format::ArgKind::Entity),
            Ty::Adt(d, _) if Some(*d) == prelude_struct(self.res, "String") => {
                scalar(format::ArgKind::Str)
            }
            // A list: its elements, `[1, 2, 3]`.
            Ty::Adt(d, args) if Some(*d) == prelude_struct(self.res, "Vec") => {
                if kind != format::Kind::Debug {
                    return Err(NotPrintable::Trait(ty.display(self.res), kind));
                }
                args.iter()
                    .try_for_each(|t| self.printable(t, format::Kind::Debug))
            }
            // `T: fmt::Display` (or `fmt::Debug`).
            Ty::Param(g)
                if self.trait_bounds.get(g).is_some_and(|bounds| {
                    let want = if kind == format::Kind::Debug {
                        self.debug_def
                    } else {
                        self.display_def
                    };
                    want.is_some_and(|w| bounds.contains(&w))
                }) =>
            {
                Ok(())
            }
            // `impl fmt::Display` (or `fmt::Debug`): its `fmt` writes it.
            Ty::Adt(..)
                if fmt_method(
                    &self.trait_impls,
                    if kind == format::Kind::Debug {
                        self.debug_def
                    } else {
                        self.display_def
                    },
                    ty,
                )
                .is_some() =>
            {
                Ok(())
            }
            Ty::Adt(d, args) => {
                let glam = is_glam(self.res, *d);
                let traits_ok = match kind {
                    format::Kind::Debug => self.res.debug_types.contains(d),
                    format::Kind::Display => glam,
                    _ => false,
                };
                if !traits_ok {
                    return Err(NotPrintable::Trait(ty.display(self.res), kind));
                }
                // An enum: each variant's fields.
                if self.res.def(*d).kind == DefKind::Enum {
                    if kind != format::Kind::Debug {
                        return Err(NotPrintable::Trait(ty.display(self.res), kind));
                    }
                    let variants = self
                        .res
                        .defs
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| v.kind == DefKind::Variant && v.parent == Some(*d));
                    for (i, _) in variants {
                        let fields = self
                            .struct_fields(DefId(i as u32), args)
                            .unwrap_or_default();
                        fields
                            .iter()
                            .try_for_each(|t| self.printable(t, format::Kind::Debug))?;
                    }
                    return Ok(());
                }
                let Some(fields) = self.struct_fields(*d, args) else {
                    return Err(NotPrintable::Trait(ty.display(self.res), kind));
                };
                let field_kind = if glam { kind } else { format::Kind::Debug };
                fields
                    .iter()
                    .try_for_each(|t| self.printable(t, field_kind))
            }
            _ => Err(NotPrintable::Trait(ty.display(self.res), kind)),
        }
    }

    /// Why `ty` can't be added as a resource by a mod (with `init_resource`
    /// if `init`): it must be a struct that derives `Resource`, and
    /// `Default` for `init_resource`. The span is set by the caller.
    fn resource_problem(&self, ty: &Ty, init: bool) -> Option<Diagnostic> {
        let at = Span::new(0, 0);
        let Ty::Adt(d, _) = ty else {
            return match ty {
                Ty::Unknown | Ty::Infer(_) => None,
                _ => Some(
                    Diagnostic::error(format!("`{}` isn't a resource", ty.display(self.res)), at)
                        .with_help("resources are structs with `#[derive(Resource)]`"),
                ),
            };
        };
        let name = &self.res.def(*d).name;
        if !self.res.resource_types.contains(d) {
            return Some(
                Diagnostic::error(format!("`{name}` isn't a resource"), at)
                    .with_help(format!("add `#[derive(Resource)]` to `{name}`"))
                    .with_note("a mod adds its own resources; the game adds the game's"),
            );
        }
        if init && !self.res.default_types.contains(d) {
            return Some(
                Diagnostic::error(format!("`{name}` doesn't implement `Default`"), at)
                    .with_help(format!(
                        "add `#[derive(Default)]` to `{name}`, or give it a starting value with `app.insert_resource({name} {{ .. }})`"
                    )),
            );
        }
        None
    }

    /// The definition the prelude's `impl u32 { .. }` gives a primitive type.
    fn primitive(&self, ty: &Ty) -> Option<DefId> {
        let name = match ty {
            Ty::Int(i) => i.name(),
            Ty::Float(FloatTy::F32) => "f32",
            Ty::Float(FloatTy::F64) => "f64",
            Ty::Bool => "bool",
            Ty::Char => "char",
            Ty::Str => "str",
            _ => return None,
        };
        self.primitives.get(name).copied()
    }

    /// A method on a type: from its impls, or from traits it implements.
    /// The names of the methods on `owner`, its own and its traits'.
    fn method_names(&self, owner: DefId) -> Vec<&str> {
        std::iter::once(owner)
            .chain(self.traits_of.get(&owner).into_iter().flatten().copied())
            .flat_map(|p| self.methods_of.get(&p).into_iter().flatten())
            .map(|d| self.res.def(*d).name.as_str())
            .collect()
    }

    fn method(&self, owner: DefId, name: &str) -> Option<DefId> {
        let find = |parent: DefId| {
            self.methods_of.get(&parent)?.iter().copied().find(|d| {
                let def = self.res.def(*d);
                def.kind == DefKind::Method && def.name == name
            })
        };
        find(owner).or_else(|| {
            self.traits_of
                .get(&owner)
                .into_iter()
                .flatten()
                .find_map(|tr| find(*tr))
        })
    }
}

/// Records signatures, fields and constants before bodies are checked.
struct Collect<'t, 'a> {
    tables: &'t mut Tables<'a>,
    ctx: Vec<Ctx>,
}

impl Collect<'_, '_> {
    fn self_ty(&self) -> Ty {
        self.ctx.last().map_or(Ty::Unknown, |c| c.self_ty.clone())
    }

    fn fields(&self, data: &ast::VariantData, owner: DefId) -> Fields {
        match data {
            ast::VariantData::Named(fields) => Fields::Named(
                fields
                    .iter()
                    .filter_map(|f| {
                        let name = f.name.as_ref()?;
                        let def = self
                            .tables
                            .named(name)
                            .filter(|d| self.tables.res.def(*d).parent == Some(owner));
                        Some((name.name.clone(), def, f.ty.clone()))
                    })
                    .collect(),
            ),
            ast::VariantData::Tuple(fields) => {
                Fields::Tuple(fields.iter().map(|f| f.ty.clone()).collect())
            }
            ast::VariantData::Unit => Fields::Unit,
        }
    }

    fn record_fn(&mut self, f: &ast::FnItem) {
        if let Some(def) = self.tables.named(&f.sig.name) {
            let mut generics = self
                .ctx
                .last()
                .map_or_else(Vec::new, |c| c.generics.clone());
            generics.extend(self.tables.generics(&f.sig.generics));
            self.tables.record_fn_bounds(&f.sig.generics, Some(def));
            self.tables.record_self_bounds(def, &f.sig.generics);
            let info = FnInfo {
                sig: f.sig.clone(),
                self_ty: self.self_ty(),
                is_async: f.sig.is_async,
                generics,
            };
            self.tables.fns.insert(def, info);
        }
    }
}

/// `Self` for an impl block: the implementing type, if it's in the file,
/// with the impl's generic parameters (`impl<T> Wrapper<T>`).
/// A struct the prelude defines. The prelude comes after the file, so it's
/// the last top-level struct with that name.
/// Whether `def` is one of the prelude's glam types (`Vec2`, `Vec3`,
/// `Vec4`, `Quat`), which print like glam's: `[1, 2, 3]` with `{}`,
/// `Vec3(1.0, 2.0, 3.0)` with `{:?}`.
pub fn is_glam(res: &Resolution, def: DefId) -> bool {
    ["Vec2", "Vec3", "Vec4", "Quat"]
        .iter()
        .any(|name| res.def(def).name == *name && prelude_struct(res, name) == Some(def))
}

/// How a logging macro sends a value of this type to the host, if it's a
/// number (up to 64 bits), `bool` or `char`.
pub fn arg_kind(ty: &Ty) -> Option<format::ArgKind> {
    use format::ArgKind as K;
    Some(match ty {
        Ty::Int(IntTy::I8) => K::I8,
        Ty::Int(IntTy::I16) => K::I16,
        Ty::Int(IntTy::I32) => K::I32,
        Ty::Int(IntTy::I64) => K::I64,
        Ty::Int(IntTy::Isize) => K::Isize,
        Ty::Int(IntTy::U8) => K::U8,
        Ty::Int(IntTy::U16) => K::U16,
        Ty::Int(IntTy::U32) => K::U32,
        Ty::Int(IntTy::U64) => K::U64,
        Ty::Int(IntTy::Usize) => K::Usize,
        Ty::Float(FloatTy::F32) => K::F32,
        Ty::Float(FloatTy::F64) => K::F64,
        Ty::Bool => K::Bool,
        Ty::Char => K::Char,
        _ => return None,
    })
}

/// Why a logging macro can't format a value.
enum NotPrintable {
    /// The type doesn't implement the formatting trait.
    Trait(String, format::Kind),
    Unsupported(&'static str),
}

impl NotPrintable {
    fn diagnostic(self, span: Span) -> Diagnostic {
        match self {
            NotPrintable::Trait(ty, kind) => {
                let d = Diagnostic::error(
                    format!("`{ty}` doesn't implement `{}`", kind.trait_name()),
                    span,
                )
                .with_code("not_printable");
                match kind {
                    format::Kind::Display => d.with_help(format!(
                        "use `{{:?}}` to print it with `Debug`{}",
                        if ty.starts_with(['(', '&'])
                            || ty.chars().next().is_some_and(char::is_lowercase)
                        {
                            ""
                        } else {
                            ", after adding `#[derive(Debug)]` to it, or implement `fmt::Display` for it"
                        }
                    )),
                    format::Kind::Debug => {
                        d.with_help("add `#[derive(Debug)]` to it, or log its fields")
                    }
                    _ => d,
                }
            }
            NotPrintable::Unsupported(what) => {
                Diagnostic::error(what, span).with_code("not_printable")
            }
        }
    }
}

/// The prelude's `std::{module}::{name}`.
pub fn std_item(res: &Resolution, module: &str, name: &str, kind: DefKind) -> Option<DefId> {
    res.defs
        .iter()
        .rposition(|d| {
            d.kind == kind
                && d.name == name
                && d.parent.is_some_and(|p| {
                    let m = res.def(p);
                    m.kind == DefKind::Module
                        && m.name == module
                        && m.parent.is_some_and(|s| res.def(s).name == "std")
                })
        })
        .map(|i| DefId(i as u32))
}

/// The `fmt` method of the type's `impl fmt::Display` (or `impl
/// fmt::Debug`), if it has one.
pub fn fmt_method(impls: &[TraitImpl], trait_: Option<DefId>, ty: &Ty) -> Option<DefId> {
    let trait_ = trait_?;
    let Ty::Adt(d, _) = ty else { return None };
    impls
        .iter()
        .filter(|i| i.trait_ == trait_ && matches!(&i.self_ty, Ty::Adt(o, _) if o == d))
        .find_map(|i| i.methods.iter().find(|(n, _)| n == "fmt").map(|(_, m)| *m))
}

fn prelude_enum(res: &Resolution, name: &str) -> Option<DefId> {
    res.defs
        .iter()
        .rposition(|d| d.kind == DefKind::Enum && d.parent.is_none() && d.name == name)
        .map(|i| DefId(i as u32))
}

pub fn prelude_struct(res: &Resolution, name: &str) -> Option<DefId> {
    res.defs
        .iter()
        .rposition(|d| d.kind == DefKind::Struct && d.parent.is_none() && d.name == name)
        .map(|i| DefId(i as u32))
}

fn impl_self(tables: &Tables, item: &ast::ImplItem) -> Ty {
    let allowed: HashSet<DefId> = tables.generics(&item.generics).into_iter().collect();
    match tables.lower(&item.self_ty, &Ty::Unknown, &allowed) {
        t @ (Ty::Adt(..)
        | Ty::Box(_)
        | Ty::Int(_)
        | Ty::Float(_)
        | Ty::Bool
        | Ty::Char
        | Ty::Str) => t,
        // `impl Concat for &str`: a reference to one of those.
        Ty::Ref(m, inner)
            if matches!(
                *inner,
                Ty::Adt(..) | Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str
            ) =>
        {
            Ty::Ref(m, inner)
        }
        _ => Ty::Unknown,
    }
}

impl Visitor for Collect<'_, '_> {
    fn visit_item(&mut self, item: &ast::Item) {
        match &item.kind {
            ast::ItemKind::Fn(f) => self.record_fn(f),
            ast::ItemKind::Struct(s) => {
                if let Some(def) = self.tables.named(&s.name) {
                    let fields = self.fields(&s.fields, def);
                    let generics = self.tables.generics(&s.generics);
                    self.tables.adts.insert(
                        def,
                        AdtInfo {
                            fields,
                            owner: Ty::Adt(def, generics.iter().map(|g| Ty::Param(*g)).collect()),
                            generics,
                        },
                    );
                }
            }
            ast::ItemKind::Enum(e) => {
                if let Some(def) = self.tables.named(&e.name) {
                    let generics = self.tables.generics(&e.generics);
                    for v in &e.variants {
                        if let Some(vdef) = self.tables.named(&v.name) {
                            let fields = self.fields(&v.fields, vdef);
                            self.tables.adts.insert(
                                vdef,
                                AdtInfo {
                                    fields,
                                    owner: Ty::Adt(
                                        def,
                                        generics.iter().map(|g| Ty::Param(*g)).collect(),
                                    ),
                                    generics: generics.clone(),
                                },
                            );
                        }
                    }
                }
            }
            ast::ItemKind::TypeAlias(t) => {
                if let (Some(def), Some(ty)) = (self.tables.named(&t.name), &t.ty) {
                    let generics = self.tables.generics(&t.generics);
                    self.tables.type_aliases.insert(def, (ty.clone(), generics));
                }
            }
            ast::ItemKind::Const(c) => {
                if let Some(def) = c.name.as_ref().and_then(|n| self.tables.named(n)) {
                    self.tables
                        .consts
                        .insert(def, (c.ty.clone(), self.self_ty()));
                    if let Some(v) = c.value.as_ref().and_then(|e| self.tables.const_int(e)) {
                        self.tables.const_values.insert(def, v);
                    }
                }
            }
            ast::ItemKind::Static(s) => {
                if let Some(def) = self.tables.named(&s.name) {
                    self.tables
                        .consts
                        .insert(def, (s.ty.clone(), self.self_ty()));
                }
            }
            ast::ItemKind::Impl(i) => {
                self.tables.record_fn_bounds(&i.generics, None);
                let ctx = Ctx {
                    self_ty: impl_self(self.tables, i),
                    generics: self.tables.generics(&i.generics),
                };
                let trait_def = i
                    .trait_ref
                    .as_ref()
                    .and_then(|t| self.tables.path_def(t))
                    .filter(|d| self.tables.res.def(*d).kind == DefKind::Trait);
                if let (Some(tr), Some(tref)) = (trait_def, &i.trait_ref) {
                    let allowed: HashSet<DefId> = ctx.generics.iter().copied().collect();
                    let trait_args = match tref.segments.last().and_then(|s| s.args.as_ref()) {
                        Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => {
                                    Some(self.tables.lower(t, &ctx.self_ty, &allowed))
                                }
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    let methods = i
                        .items
                        .iter()
                        .filter_map(|a| match &a.kind {
                            ast::AssocItemKind::Fn(f) => {
                                Some((f.sig.name.name.clone(), self.tables.named(&f.sig.name)?))
                            }
                            _ => None,
                        })
                        .collect();
                    self.tables.trait_impls.push(TraitImpl {
                        trait_: tr,
                        trait_args,
                        self_ty: ctx.self_ty.clone(),
                        generics: ctx.generics.clone(),
                        methods,
                    });
                }
                for assoc in &i.items {
                    if let ast::AssocItemKind::Type {
                        name, ty: Some(ty), ..
                    } = &assoc.kind
                        && let Some(def) = self.tables.named(name)
                    {
                        let allowed: HashSet<DefId> = ctx.generics.iter().copied().collect();
                        if let Some(decl) =
                            trait_def.and_then(|tr| self.tables.trait_assoc(tr, &name.name))
                        {
                            let value = self.tables.lower(ty, &ctx.self_ty, &allowed);
                            self.tables.assoc_values.push(AssocValue {
                                decl,
                                self_ty: ctx.self_ty.clone(),
                                value,
                            });
                        }
                        self.tables
                            .assoc_types
                            .insert(def, (ty.clone(), ctx.self_ty.clone(), allowed));
                    }
                }
                self.ctx.push(ctx);
                visit::walk_item(self, item);
                self.ctx.pop();
                return;
            }
            ast::ItemKind::Trait(t) => {
                let trait_def = self.tables.named(&t.name);
                let self_ty = trait_def.map_or(Ty::Unknown, Ty::Param);
                // `Self` is a generic parameter of the trait's methods: each
                // call says which type it's for (`describe::<Circle>`).
                let mut generics: Vec<DefId> = trait_def.into_iter().collect();
                let own = self.tables.generics(&t.generics);
                if let Some(tr) = trait_def {
                    self.tables.trait_generics.insert(tr, own.len());
                }
                generics.extend(own);
                self.ctx.push(Ctx { self_ty, generics });
                visit::walk_item(self, item);
                self.ctx.pop();
                return;
            }
            _ => {}
        }
        visit::walk_item(self, item);
    }

    fn visit_assoc_item(&mut self, item: &ast::AssocItem) {
        match &item.kind {
            ast::AssocItemKind::Fn(f) => self.record_fn(f),
            ast::AssocItemKind::Const { name, ty, .. } => {
                if let Some(def) = self.tables.named(name) {
                    self.tables.consts.insert(def, (ty.clone(), self.self_ty()));
                }
            }
            _ => {}
        }
        visit::walk_assoc_item(self, item);
    }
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
}

impl Visitor for Bodies<'_, '_> {
    fn visit_item(&mut self, item: &ast::Item) {
        match &item.kind {
            ast::ItemKind::Impl(i) => {
                self.ctx.push(Ctx {
                    self_ty: impl_self(self.tables, i),
                    generics: self.tables.generics(&i.generics),
                });
                visit::walk_item(self, item);
                self.ctx.pop();
            }
            ast::ItemKind::Trait(t) => {
                let self_ty = self.tables.named(&t.name).map_or(Ty::Unknown, Ty::Param);
                self.ctx.push(Ctx {
                    self_ty,
                    generics: self.tables.generics(&t.generics),
                });
                visit::walk_item(self, item);
                self.ctx.pop();
            }
            ast::ItemKind::Const(c) => self.check_const(&c.ty, c.value.as_ref()),
            ast::ItemKind::Static(s) => self.check_const(&s.ty, s.value.as_ref()),
            _ => visit::walk_item(self, item),
        }
    }

    fn visit_assoc_item(&mut self, item: &ast::AssocItem) {
        if let ast::AssocItemKind::Const { ty, value, .. } = &item.kind {
            self.check_const(ty, value.as_ref());
            return;
        }
        visit::walk_assoc_item(self, item);
    }

    fn visit_fn(&mut self, f: &ast::FnItem) {
        // The prelude's functions are checked as they're used (its consts,
        // which code generation reads, always are).
        if self.own_len.is_some_and(|n| f.sig.name.span.start >= n) {
            return;
        }
        if let Some(body) = &f.body {
            let ctx = self.ctx.last().cloned().unwrap_or(Ctx {
                self_ty: Ty::Unknown,
                generics: Vec::new(),
            });
            let mut allowed: HashSet<DefId> = ctx.generics.iter().copied().collect();
            allowed.extend(self.tables.generics(&f.sig.generics));
            let mut cx = FnCx::new(self.tables, ctx.self_ty.clone(), allowed);
            cx.check_fn(f, body);
            if self.own_len.is_some() {
                let used = cx.uses();
                self.uses.defs.extend(used.defs);
                self.uses.owners.extend(used.owners);
                // What the body names, from the resolver.
                self.uses.defs.extend(
                    self.tables
                        .res
                        .references
                        .iter()
                        .filter(|r| body.span.start <= r.span.start && r.span.start < body.span.end)
                        .map(|r| r.def),
                );
            }
            cx.finish(self.out);
        }
        // Items nested in the body (functions in blocks) are checked on
        // their own.
        if let Some(body) = &f.body {
            let mut nested = NestedItems { bodies: self };
            nested.visit_block(body);
        }
    }
}

impl Bodies<'_, '_> {
    fn check_const(&mut self, ty: &ast::Ty, value: Option<&ast::Expr>) {
        let Some(value) = value else { return };
        let self_ty = self.ctx.last().map_or(Ty::Unknown, |c| c.self_ty.clone());
        let mut cx = FnCx::new(self.tables, self_ty.clone(), HashSet::default());
        let expected = self.tables.lower(ty, &self_ty, &HashSet::default());
        let actual = cx.expr(value);
        cx.coerce(&actual, &expected, value.span);
        cx.finish(self.out);
    }
}

/// Walks a function body only to find the items declared inside it.
struct NestedItems<'b, 't, 'a> {
    bodies: &'b mut Bodies<'t, 'a>,
}

impl Visitor for NestedItems<'_, '_, '_> {
    fn visit_item(&mut self, item: &ast::Item) {
        // Items inside a function don't see the enclosing impl's `Self`.
        let saved = std::mem::take(&mut self.bodies.ctx);
        self.bodies.visit_item(item);
        self.bodies.ctx = saved;
    }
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
    fn_returns: Vec<(DefId, Ty)>,
    closures: HashMap<u32, ClosureInfo>,
    dyn_coercions: Vec<(Span, Ty, DefId)>,
    deref_coercions: Vec<(Span, u32)>,
    /// The type the next expression is expected to have (a function's
    /// result, an annotated `let`, a parameter), when it's a `Box<dyn Trait>`
    /// or `&dyn Trait`: branches of `if` and `match` are each coerced to it,
    /// as in Rust, so they can hold different types.
    expected: Option<Ty>,
    /// The expectation of the expression being checked, for its branches.
    branches: Option<Ty>,
    /// Values `vec![value; n]` copies, checked to be `Copy` once their
    /// types are known.
    copy_checks: Vec<(Span, Ty)>,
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
    call_overrides: Vec<(Span, DefId)>,
    for_iter_methods: Vec<(Span, DefId, Vec<Ty>, Ty)>,
    /// A `HashMap`'s or `HashSet`'s key type, used at this method call: it
    /// must be `Hash` and `PartialEq`.
    key_checks: Vec<(Span, Ty)>,
    /// `x.into()`: the call, `x`'s type and the target type, which the rest
    /// of the function decides.
    into_checks: Vec<(Span, Ty, Ty)>,
    /// `x.try_into()`: the receiver, the target and the error type.
    try_into_checks: Vec<(Span, Ty, Ty, Ty)>,
    /// `x?` with a different error type than the function's: the `?`, the
    /// error type, and the function's.
    try_checks: Vec<(Span, Ty, Ty)>,
    /// `a.cmp(&b)`: the type must be comparable (`Ord` unless `partial`).
    cmp_checks: Vec<(Span, Ty, bool)>,
    array_methods: Vec<Span>,
    string_derefs: Vec<Span>,
    fn_pointers: Vec<Span>,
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
    /// The expected element type of the `vec![..]` being checked, when it's
    /// a pointer to a trait object.
    vec_elements: Option<Ty>,
    /// The signature a closure argument is expected to have, from the
    /// callee's `Fn` bound (so `|v| v + 1` gets its parameter types).
    expected_closure: Option<(Vec<Ty>, Ty)>,
    diagnostics: Vec<Diagnostic>,
    ret: Ty,
    loops: Vec<LoopCx>,
    diverges: bool,
}

impl<'t, 'a> FnCx<'t, 'a> {
    fn new(t: &'t Tables<'a>, self_ty: Ty, allowed: HashSet<DefId>) -> Self {
        Self {
            t,
            self_ty,
            allowed,
            vars: Vec::new(),
            locals: HashMap::default(),
            expr_types: Vec::new(),
            member_refs: Vec::new(),
            call_type_args: Vec::new(),
            operator_methods: Vec::new(),
            fn_returns: Vec::new(),
            closures: HashMap::default(),
            dyn_coercions: Vec::new(),
            deref_coercions: Vec::new(),
            copy_checks: Vec::new(),
            format_checks: Vec::new(),
            pat_checks: Vec::new(),
            resource_checks: Vec::new(),
            compare_checks: Vec::new(),
            clone_checks: Vec::new(),
            display_strings: Vec::new(),
            builtin_cmps: Vec::new(),
            call_overrides: Vec::new(),
            for_iter_methods: Vec::new(),
            key_checks: Vec::new(),
            into_checks: Vec::new(),
            try_into_checks: Vec::new(),
            try_checks: Vec::new(),
            cmp_checks: Vec::new(),
            clones: Vec::new(),
            array_methods: Vec::new(),
            string_derefs: Vec::new(),
            fn_pointers: Vec::new(),
            bounded_calls: Vec::new(),
            callee_path: false,
            string_methods: Vec::new(),
            slice_coercions: Vec::new(),
            expected: None,
            branches: None,
            explicit_type_args: Vec::new(),
            explicit_self: None,
            explicit_trait_args: Vec::new(),
            vec_elements: None,
            expected_closure: None,
            diagnostics: Vec::new(),
            ret: Ty::Unknown,
            loops: Vec::new(),
            diverges: false,
        }
    }

    /// A written type, with a fresh inference variable for each `_`
    /// (`Vec<_>`), as Rust infers them.
    fn lower(&mut self, ty: &ast::Ty) -> Ty {
        let lowered = self.t.lower(ty, &self.self_ty, &self.allowed);
        self.fill_holes(ty, lowered)
    }

    /// `ty` (lowered from `ast`) with the `Unknown` where `ast` has `_`
    /// replaced by fresh variables.
    fn fill_holes(&mut self, ast: &ast::Ty, ty: Ty) -> Ty {
        match (&ast.kind, ty) {
            (TyKind::Infer, Ty::Unknown) => self.fresh(VarKind::General),
            (TyKind::Ref { ty: a, .. }, Ty::Ref(m, t)) => {
                Ty::Ref(m, Box::new(self.fill_holes(a, *t)))
            }
            (TyKind::Slice(a), Ty::Slice(t)) => Ty::Slice(Box::new(self.fill_holes(a, *t))),
            (TyKind::Array { elem, .. }, Ty::Array(t, n)) => {
                Ty::Array(Box::new(self.fill_holes(elem, *t)), n)
            }
            (TyKind::Tuple(asts), Ty::Tuple(ts)) if asts.len() == ts.len() => Ty::Tuple(
                asts.iter()
                    .zip(ts)
                    .map(|(a, t)| self.fill_holes(a, t))
                    .collect(),
            ),
            (TyKind::Path(path), ty @ (Ty::Adt(..) | Ty::Box(_))) => {
                let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
                    path.segments.last().and_then(|s| s.args.as_ref())
                else {
                    return ty;
                };
                let asts: Vec<&ast::Ty> = args
                    .iter()
                    .filter_map(|a| match a {
                        ast::GenericArg::Type(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                match ty {
                    Ty::Box(t) if asts.len() == 1 => {
                        Ty::Box(Box::new(self.fill_holes(asts[0], *t)))
                    }
                    Ty::Adt(d, ts) if asts.len() == ts.len() => Ty::Adt(
                        d,
                        asts.iter()
                            .zip(ts)
                            .map(|(a, t)| self.fill_holes(a, t))
                            .collect(),
                    ),
                    ty => ty,
                }
            }
            (_, ty) => ty,
        }
    }

    // ---- Inference ---------------------------------------------------------

    fn fresh(&mut self, kind: VarKind) -> Ty {
        self.vars.push((kind, None));
        Ty::Infer(self.vars.len() as u32 - 1)
    }

    /// Fresh inference variables for generic parameters, for one use of a
    /// generic type or function.
    fn instantiate(&mut self, generics: &[DefId]) -> HashMap<DefId, Ty> {
        generics
            .iter()
            .map(|g| (*g, self.fresh(VarKind::General)))
            .collect()
    }

    /// A struct's or variant's owner type, instantiated, unified with
    /// `expected`, and the substitution for its field types.
    fn instantiate_owner(
        &mut self,
        def: DefId,
        expected: Option<&Ty>,
    ) -> Option<(Ty, HashMap<DefId, Ty>)> {
        let info = self.t.adts.get(&def)?;
        let (owner, generics) = (info.owner.clone(), info.generics.clone());
        let map = self.instantiate(&generics);
        let owner = owner.subst(&map);
        if let Some(e) = expected {
            self.unify(&owner, e);
        }
        Some((owner, map))
    }

    fn shallow(&self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        while let Ty::Infer(v) = ty {
            match &self.vars[v as usize].1 {
                Some(t) => ty = t.clone(),
                None => break,
            }
        }
        ty
    }

    fn deep(&self, ty: &Ty) -> Ty {
        let ty = match self.shallow(ty) {
            Ty::Assoc(t, d) => return self.t.normalize(&Ty::Assoc(Box::new(self.deep(&t)), d)),
            t => t,
        };
        match ty {
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.deep(t)).collect()),
            Ty::Adt(d, ts) => Ty::Adt(d, ts.iter().map(|t| self.deep(t)).collect()),
            Ty::Ref(m, t) => Ty::Ref(m, Box::new(self.deep(&t))),
            Ty::Box(t) => Ty::Box(Box::new(self.deep(&t))),
            Ty::Array(t, n) => Ty::Array(Box::new(self.deep(&t)), n),
            Ty::Slice(t) => Ty::Slice(Box::new(self.deep(&t))),
            Ty::Range(t) => Ty::Range(Box::new(self.deep(&t))),
            Ty::Query(items) => Ty::Query(items.iter().map(|(m, t)| (*m, self.deep(t))).collect()),
            Ty::FnDef(d, ts) => Ty::FnDef(d, ts.iter().map(|t| self.deep(t)).collect()),
            Ty::FnPtr(ps, r) => Ty::FnPtr(
                ps.iter().map(|t| self.deep(t)).collect(),
                Box::new(self.deep(&r)),
            ),
            t => t,
        }
    }

    /// The final type: integer and float variables default like Rust's.
    fn finalize(&self, ty: &Ty) -> Ty {
        match self.deep(ty) {
            Ty::Infer(v) => match self.vars[v as usize].0 {
                VarKind::Int => Ty::Int(IntTy::I32),
                VarKind::Float => Ty::Float(FloatTy::F64),
                VarKind::General => Ty::Unknown,
            },
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.finalize(t)).collect()),
            Ty::Adt(d, ts) => Ty::Adt(d, ts.iter().map(|t| self.finalize(t)).collect()),
            Ty::Ref(m, t) => Ty::Ref(m, Box::new(self.finalize(&t))),
            Ty::Box(t) => Ty::Box(Box::new(self.finalize(&t))),
            Ty::Array(t, n) => Ty::Array(Box::new(self.finalize(&t)), n),
            Ty::Slice(t) => Ty::Slice(Box::new(self.finalize(&t))),
            Ty::Range(t) => Ty::Range(Box::new(self.finalize(&t))),
            Ty::Query(items) => {
                Ty::Query(items.iter().map(|(m, t)| (*m, self.finalize(t))).collect())
            }
            Ty::Assoc(t, d) => self.t.normalize(&Ty::Assoc(Box::new(self.finalize(&t)), d)),
            Ty::FnDef(d, ts) => Ty::FnDef(d, ts.iter().map(|t| self.finalize(t)).collect()),
            Ty::FnPtr(ps, r) => Ty::FnPtr(
                ps.iter().map(|t| self.finalize(t)).collect(),
                Box::new(self.finalize(&r)),
            ),
            t => t,
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (mut a, mut b) = (self.shallow(a), self.shallow(b));
        // `I::Item` once `I` is known.
        if let Ty::Assoc(..) = a {
            a = self.deep(&a);
        }
        if let Ty::Assoc(..) = b {
            b = self.deep(&b);
        }
        match (&a, &b) {
            (Ty::Unknown, _) | (_, Ty::Unknown) | (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Infer(x), Ty::Infer(y)) => {
                if x == y {
                    return true;
                }
                let (kx, ky) = (self.vars[*x as usize].0, self.vars[*y as usize].0);
                let kind = match (kx, ky) {
                    (VarKind::General, k) | (k, VarKind::General) => k,
                    (k1, k2) if k1 == k2 => k1,
                    _ => return false,
                };
                self.vars[*y as usize].0 = kind;
                self.vars[*x as usize].1 = Some(b.clone());
                true
            }
            (Ty::Infer(v), t) | (t, Ty::Infer(v)) => {
                let ok = match self.vars[*v as usize].0 {
                    VarKind::General => true,
                    VarKind::Int => matches!(t, Ty::Int(_)),
                    VarKind::Float => matches!(t, Ty::Float(_)),
                };
                if ok {
                    self.vars[*v as usize].1 = Some(t.clone());
                }
                ok
            }
            (Ty::Int(x), Ty::Int(y)) => x == y,
            (Ty::Float(x), Ty::Float(y)) => x == y,
            (Ty::Bool, Ty::Bool)
            | (Ty::Char, Ty::Char)
            | (Ty::Str, Ty::Str)
            | (Ty::Unit, Ty::Unit) => true,
            (Ty::Adt(x, xs), Ty::Adt(y, ys)) => {
                x == y
                    && xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(a, b)| self.unify(a, b))
            }
            (Ty::Param(x), Ty::Param(y)) => x == y,
            (Ty::FnDef(x, xs), Ty::FnDef(y, ys)) => {
                x == y
                    && xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(a, b)| self.unify(a, b))
            }
            (Ty::FnPtr(xs, a), Ty::FnPtr(ys, b)) => {
                xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(x, y)| self.unify(x, y))
                    && self.unify(a, b)
            }
            (Ty::Closure(x, _), Ty::Closure(y, _)) => x == y,
            (Ty::Dyn(x), Ty::Dyn(y)) => x == y,
            (Ty::Assoc(x, d1), Ty::Assoc(y, d2)) => d1 == d2 && self.unify(x, y),
            (Ty::Ref(m1, x), Ty::Ref(m2, y)) => m1 == m2 && self.unify(x, y),
            (Ty::Box(x), Ty::Box(y)) => self.unify(x, y),
            (Ty::Tuple(xs), Ty::Tuple(ys)) => {
                xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(x, y)| self.unify(x, y))
            }
            (Ty::Array(x, a), Ty::Array(y, b)) => lengths_match(*a, *b) && self.unify(x, y),
            (Ty::Slice(x), Ty::Slice(y)) | (Ty::Range(x), Ty::Range(y)) => self.unify(x, y),
            (Ty::Query(xs), Ty::Query(ys)) => {
                xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|((m1, x), (m2, y))| m1 == m2 && self.unify(x, y))
            }
            _ => false,
        }
    }

    /// A pointer to `ai` becoming a pointer to `ei`, a `dyn Trait`: checks
    /// that the type implements the trait and records where it happens.
    fn dyn_coercion(&mut self, ai: &Ty, ei: &Ty, span: Span) -> bool {
        let Ty::Dyn(tr) = self.shallow(ei) else {
            unreachable!()
        };
        let inner = self.deep(ai);
        if let Ty::Adt(d, _) = inner {
            let implemented = self
                .t
                .res
                .impls
                .iter()
                .any(|i| i.self_ty == Some(d) && i.trait_ == Some(tr));
            if !implemented {
                let ty = self.t.res.def(d).name.clone();
                let trait_name = self.t.res.def(tr).name.clone();
                self.diagnostics.push(
                            Diagnostic::error(
                                format!("`{ty}` doesn't implement `{trait_name}`, so it can't be used as `dyn {trait_name}`"),
                                span,
                            )
                            .with_code("trait_not_implemented"),
                        );
            }
        }
        self.dyn_coercions.push((span, inner, tr));
        true
    }

    /// Checks that a value of type `actual` can be used where `expected` is
    /// needed, allowing Rust's simple coercions.
    fn coerce(&mut self, actual: &Ty, expected: &Ty, span: Span) {
        let (mut a, e) = (self.shallow(actual), self.shallow(expected));
        // Deref coercion: `&&T` (or `&mut &mut T`) where `&T` (`&mut T`)
        // is expected, as with `&res` for a `Res<T>`.
        if let Ty::Ref(m2, ei) = &e
            && !matches!(
                self.shallow(ei),
                Ty::Ref(..) | Ty::Infer(_) | Ty::Unknown | Ty::Dyn(_)
            )
        {
            let mut derefs = 0;
            // `&Box<T>` where `&T` is expected, too: a box is laid out like
            // a reference, so it's the same deref.
            while let Ty::Ref(m1, ai) = &a
                && let Some((m3, inner)) = match self.shallow(ai) {
                    Ty::Ref(m3, inner) => Some((m3, inner)),
                    Ty::Box(inner) => Some((*m1, inner)),
                    _ => None,
                }
                && (!*m2 || (*m1 && m3))
            {
                a = Ty::Ref(m3, inner);
                derefs += 1;
            }
            if derefs > 0 {
                self.deref_coercions.push((span, derefs));
            }
        }
        // `&String` where `&str` is expected: its text.
        if let (Ty::Ref(m1, ai), Ty::Ref(false, ei)) = (&a, &e)
            && matches!(self.shallow(ei), Ty::Str)
            && matches!(self.shallow(ai), Ty::Adt(d, _) if Some(d) == self.t.string_def)
        {
            let _ = m1;
            self.string_derefs.push(span);
            a = Ty::Ref(false, Box::new(Ty::Str));
        }
        // `&Vec<T>` or `&[T; N]` where `&[T]` is expected: a slice of it.
        if let (Ty::Ref(m1, ai), Ty::Ref(m2, ei)) = (&a, &e)
            && (*m1 || !*m2)
            && let Ty::Slice(elem) = self.shallow(ei)
        {
            let from = match self.shallow(ai) {
                Ty::Adt(d, args) if Some(d) == self.t.vec_def && args.len() == 1 => {
                    self.unify(&args[0], &elem);
                    Some(SliceFrom::Vec)
                }
                Ty::Array(t, n) if n != ARRAY_LEN_UNKNOWN => {
                    self.unify(&t, &elem);
                    Some(SliceFrom::Array(n))
                }
                _ => None,
            };
            if let Some(from) = from {
                self.slice_coercions.push((span, from));
                return;
            }
        }
        let ok = match (&a, &e) {
            // `&T` (or `&mut T`) where `&dyn Trait` is expected, for a type
            // that implements the trait.
            (Ty::Ref(m1, ai), Ty::Ref(m2, ei))
                if (*m1 || !*m2)
                    && matches!(self.shallow(ei), Ty::Dyn(_))
                    && !matches!(self.shallow(ai), Ty::Dyn(_)) =>
            {
                self.dyn_coercion(ai, ei, span)
            }
            // `Box<T>` where `Box<dyn Trait>` is expected.
            (Ty::Box(ai), Ty::Box(ei))
                if matches!(self.shallow(ei), Ty::Dyn(_))
                    && !matches!(self.shallow(ai), Ty::Dyn(_)) =>
            {
                self.dyn_coercion(ai, ei, span)
            }
            // A function, or a closure that captures nothing, where a
            // `fn` pointer is expected.
            (Ty::FnDef(..) | Ty::Closure(..), Ty::FnPtr(ps, r)) => self.fn_pointer(&a, ps, r, span),
            // `&mut T` where `&T` is expected.
            (Ty::Ref(true, ai), Ty::Ref(false, ei)) => self.unify(ai, ei),
            // `&[T; N]` where `&[T]` is expected.
            (Ty::Ref(_, ai), Ty::Ref(_, ei)) => match (self.shallow(ai), self.shallow(ei)) {
                (Ty::Array(x, _), Ty::Slice(y)) => self.unify(&x, &y),
                _ => self.unify(&e, &a),
            },
            _ => self.unify(&e, &a),
        };
        if !ok {
            self.mismatch(&e, &a, span);
        }
    }

    /// A function item's or closure's parameter and return types, for its
    /// generic arguments.
    fn fn_like_signature(&self, ty: &Ty) -> Option<(Vec<Ty>, Ty)> {
        match ty {
            Ty::FnDef(d, args) => {
                let (params, ret, _, generics) = self.t.signature(*d)?;
                let map: HashMap<DefId, Ty> =
                    generics.iter().copied().zip(args.iter().cloned()).collect();
                if map.len() != generics.len() {
                    return None;
                }
                Some((
                    params.iter().map(|t| t.subst(&map)).collect(),
                    ret.subst(&map),
                ))
            }
            Ty::Closure(id, _) => {
                let info = self.closures.get(id)?;
                Some((info.params.clone(), info.ret.clone()))
            }
            _ => None,
        }
    }

    /// `f` (a function or a closure) as a `fn(ps) -> r`.
    fn fn_pointer(&mut self, f: &Ty, ps: &[Ty], r: &Ty, span: Span) -> bool {
        if let Ty::Closure(id, _) = f
            && self
                .closures
                .get(id)
                .is_some_and(|c| !c.captures.is_empty())
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "closures can only be coerced to `fn` types if they do not capture any variables",
                    span,
                )
                .with_code("E0308"),
            );
            return true;
        }
        let Some((params, ret)) = self.fn_like_signature(f) else {
            return true;
        };
        let ok = params.len() == ps.len()
            && params.iter().zip(ps).all(|(a, b)| self.unify(a, b))
            && self.unify(&ret, r);
        if ok {
            self.fn_pointers.push(span);
        }
        ok
    }

    fn mismatch(&mut self, expected: &Ty, actual: &Ty, span: Span) {
        let (e, a) = (self.deep(expected), self.deep(actual));
        // Only report what's certain: both sides fully known.
        let certain = |t: &Ty, cx: &Self| {
            let mut ok = true;
            cx.walk_ty(t, &mut |t| match t {
                Ty::Unknown => ok = false,
                Ty::Infer(v) if cx.vars[*v as usize].0 == VarKind::General => ok = false,
                _ => {}
            });
            ok
        };
        if certain(&e, self) && certain(&a, self) {
            let (es, as_) = (self.describe(&e), self.describe(&a));
            self.diagnostics.push(
                Diagnostic::error(
                    format!("mismatched types: expected `{es}`, found `{as_}`"),
                    span,
                )
                .with_code("mismatched_types"),
            );
        }
    }

    fn walk_ty(&self, ty: &Ty, f: &mut impl FnMut(&Ty)) {
        f(ty);
        match ty {
            Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().for_each(|t| self.walk_ty(t, f)),
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                self.walk_ty(t, f)
            }
            _ => {}
        }
    }

    /// Like [`Ty::display`], but unsolved literals show as `{integer}`.
    fn describe(&self, ty: &Ty) -> String {
        match self.deep(ty) {
            Ty::Infer(v) => match self.vars[v as usize].0 {
                VarKind::Int => "{integer}".to_owned(),
                VarKind::Float => "{float}".to_owned(),
                VarKind::General => "_".to_owned(),
            },
            Ty::Ref(m, t) => format!("&{}{}", if m { "mut " } else { "" }, self.describe(&t)),
            t => t.display(self.t.res),
        }
    }

    /// `vec![a, b]` and `vec![x; n]` are a `Vec`, logging macros are `()`
    /// and `panic!` and friends `!`; other macros aren't typed.
    fn macro_call(&mut self, m: &ast::MacroCall) -> Ty {
        if let Some(ast::MacroArgs::Format(f)) = &m.args {
            let (pieces, args) = (&f.pieces, &f.args);
            let tys: Vec<Ty> = args.iter().map(|e| self.expr(e)).collect();
            for piece in pieces {
                if let ast::FormatPiece::Arg { index, spec, .. } = piece
                    && let (Some(e), Some(ty)) = (args.get(*index), tys.get(*index))
                {
                    self.format_checks.push((e.span, ty.clone(), spec.kind));
                }
            }
            // `assert!(cond)`: a `bool`. `assert_eq!(a, b)`: values that
            // compare, and print with `{:?}` when they differ.
            match f.level {
                format::Level::Assert => {
                    if let (Some(e), Some(t)) = (args.last(), tys.last()) {
                        self.coerce(t, &Ty::Bool, e.span);
                    }
                }
                format::Level::AssertEq | format::Level::AssertNe if args.len() >= 2 => {
                    let n = args.len();
                    let (a, b) = (&tys[n - 2], &tys[n - 1]);
                    let (l, r) = (
                        self.shallow(a).strip_refs().clone(),
                        self.shallow(b).strip_refs().clone(),
                    );
                    if !self.is_text_pair(&l, &r) && !self.unify(&l, &r) {
                        self.mismatch(&l, &r, args[n - 1].span);
                    }
                    self.compare_checks.push((
                        args[n - 2].span.to(args[n - 1].span),
                        l,
                        BinaryOp::Eq,
                    ));
                    self.format_checks
                        .push((args[n - 2].span, a.clone(), format::Kind::Debug));
                    self.format_checks
                        .push((args[n - 1].span, b.clone(), format::Kind::Debug));
                }
                _ => {}
            }
            // `panic!` and friends don't return; `format!` makes a `String`.
            return match f.level {
                format::Level::Panic => Ty::Never,
                // `write!(f, ..)`: `fmt::Result`.
                format::Level::Write => match (self.t.result_def(), self.t.fmt_error_def) {
                    (Some(result), Some(error)) => {
                        Ty::Adt(result, vec![Ty::Unit, Ty::Adt(error, Vec::new())])
                    }
                    _ => Ty::Unknown,
                },
                format::Level::Format => self
                    .t
                    .string_def
                    .map_or(Ty::Unknown, |d| Ty::Adt(d, Vec::new())),
                _ => Ty::Unit,
            };
        }
        let (Some(args), Some(vec)) = (&m.args, self.t.vec_def) else {
            return Ty::Unknown;
        };
        let expected_elem = self.vec_elements.take();
        let elem = self.fresh(VarKind::General);
        match args {
            ast::MacroArgs::List(es) => {
                if let Some(expected) = &expected_elem {
                    self.unify(&elem, expected);
                }
                for e in es {
                    let t = match &expected_elem {
                        Some(expected) => self.expr_expecting(e, expected),
                        None => self.expr(e),
                    };
                    self.coerce(&t, &elem, e.span);
                }
            }
            ast::MacroArgs::Repeat { value, count } => {
                let t = self.expr(value);
                self.coerce(&t, &elem, value.span);
                let c = self.expr(count);
                self.coerce(&c, &Ty::Int(IntTy::Usize), count.span);
                self.copy_checks.push((value.span, elem.clone()));
            }
            ast::MacroArgs::Format(_) => unreachable!("handled above"),
        }
        Ty::Adt(vec, vec![elem])
    }

    /// Whether an operator on these operands is a method call: one of them
    /// is a struct or enum (`Vec3 + Vec3`, or `f32 * Vec3`).
    fn has_operator_impls(&self, l: &Ty, r: &Ty) -> bool {
        matches!(self.shallow(l), Ty::Adt(..)) || matches!(self.shallow(r), Ty::Adt(..))
    }

    /// The type an operator method may be on, for a left-hand operand of
    /// type `ty`: its struct or enum, or its primitive type (a float
    /// literal could be either float type).
    fn operator_owners(&self, ty: &Ty) -> Vec<DefId> {
        match self.shallow(ty) {
            Ty::Adt(d, _) => vec![d],
            Ty::Ref(_, inner) => self.operator_owners(&inner),
            Ty::Infer(v) if self.vars[v as usize].0 == VarKind::Float => {
                [FloatTy::F32, FloatTy::F64]
                    .iter()
                    .filter_map(|f| self.t.primitive(&Ty::Float(*f)))
                    .collect()
            }
            t => self.t.primitive(&t).into_iter().collect(),
        }
    }

    /// Whether a value of type `arg` could be passed where `param` is
    /// expected, without inferring anything (to choose between impls such
    /// as `Mul<f32>` and `Mul<Vec3>`).
    /// The items of the iterator a struct's method `name` (`iter`,
    /// `iter_mut`, `into_iter`) gives, for a `for` loop over it; records
    /// the method for the loop at `span`.
    fn loop_item_by_method(&mut self, ty: &Ty, name: &str, span: Span) -> Option<Ty> {
        let Ty::Adt(d, args) = self.deep(ty) else {
            return None;
        };
        if Some(d) == self.t.vec_def {
            return None;
        }
        let m = self.t.method(d, name)?;
        let (_, ret, _, generics) = self.t.signature(m)?;
        // (The impl's parameters, `impl<K, V> HashMap<K, V>`, in the
        // type's order.)
        if generics.len() != args.len() {
            return None;
        }
        let map: HashMap<DefId, Ty> = generics.iter().copied().zip(args.iter().cloned()).collect();
        let ret = self.t.normalize(&ret.subst(&map));
        let item = self.iterator_item(&ret)?;
        let type_args = generics
            .iter()
            .map(|g| map.get(g).cloned().unwrap_or(Ty::Unknown))
            .collect();
        self.for_iter_methods.push((span, m, type_args, ret));
        Some(item)
    }

    /// The `from` (or `try_from`) functions of a type (or primitive): its
    /// `From` (or `TryFrom`) impls.
    fn conversion_fns(&self, owner: DefId, name: &str) -> Vec<(DefId, Ty)> {
        self.t
            .methods_of
            .get(&owner)
            .into_iter()
            .flatten()
            .filter(|d| {
                let def = self.t.res.def(**d);
                def.kind == DefKind::Method && def.name == name
            })
            .filter_map(|d| Some((*d, self.t.signature(*d)?.0.first()?.clone())))
            .collect()
    }

    /// Which of the type's `from` functions takes `arg`: the one for exactly
    /// its type, then (for a number literal) `i32`'s or `f64`'s, as Rust
    /// defaults them.
    fn select_from(&self, owner: DefId, arg: &Ty, name: &str) -> Option<DefId> {
        let candidates = self.conversion_fns(owner, name);
        let arg = self.deep(arg);
        let scalar = |t: &Ty| matches!(t, Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char);
        candidates
            .iter()
            .find(|(_, p)| *p == arg)
            .or_else(|| match arg {
                Ty::Infer(v) => {
                    let default = match self.vars[v as usize].0 {
                        VarKind::Int => Ty::Int(IntTy::I32),
                        VarKind::Float => Ty::Float(FloatTy::F64),
                        VarKind::General => return None,
                    };
                    candidates.iter().find(|(_, p)| *p == default)
                }
                _ => None,
            })
            .or_else(|| {
                candidates
                    .iter()
                    .find(|(_, p)| !(scalar(&arg) && scalar(p)) && self.could_pass(&arg, p))
            })
            .map(|(d, _)| *d)
    }

    /// How a `src` becomes a `target`, for `x.into()` and `?`: `Ok(None)`
    /// if it already is one, `Ok(Some(..))` through the target's `from`,
    /// `Err(())` if there's no `From`; `None` while a type isn't known.
    #[allow(clippy::type_complexity)]
    fn conversion(&self, src: &Ty, target: &Ty) -> Option<Result<Option<(DefId, Vec<Ty>)>, ()>> {
        let (src, target) = (self.finalize(src), self.finalize(target));
        if !target.is_known() || !src.is_known() {
            return None;
        }
        if src == target {
            return Some(Ok(None));
        }
        let owner = match &target {
            Ty::Adt(d, _) => Some(*d),
            t => self.t.primitive(t),
        };
        let Some(def) = owner.and_then(|o| self.select_from(o, &src, "from")) else {
            return Some(Err(()));
        };
        let generics = self.t.signature(def).map(|s| s.3).unwrap_or_default();
        let type_args = match &target {
            Ty::Adt(_, args) if args.len() == generics.len() => args.clone(),
            _ => Vec::new(),
        };
        Some(Ok(Some((def, type_args))))
    }

    /// The target's `try_from` for a `src`, for `x.try_into()`: `Err(())`
    /// if there's no `TryFrom`; `None` while a type isn't known.
    #[allow(clippy::type_complexity)]
    fn try_conversion(&self, src: &Ty, target: &Ty) -> Option<Result<(DefId, Vec<Ty>), ()>> {
        let (src, target) = (self.finalize(src), self.finalize(target));
        if !target.is_known() || !src.is_known() {
            return None;
        }
        let owner = match &target {
            Ty::Adt(d, _) => Some(*d),
            t => self.t.primitive(t),
        };
        let Some(def) = owner.and_then(|o| self.select_from(o, &src, "try_from")) else {
            return Some(Err(()));
        };
        let generics = self.t.signature(def).map(|s| s.3).unwrap_or_default();
        let type_args = match &target {
            Ty::Adt(_, args) if args.len() == generics.len() => args.clone(),
            _ => Vec::new(),
        };
        Some(Ok((def, type_args)))
    }

    /// A `String` and a `str` (either way round), which compare as text.
    fn is_text_pair(&self, a: &Ty, b: &Ty) -> bool {
        let string =
            |t: &Ty| matches!(self.shallow(t), Ty::Adt(d, _) if Some(d) == self.t.string_def);
        let text = |t: &Ty| matches!(self.shallow(t), Ty::Str);
        (string(a) && text(b)) || (text(a) && string(b))
    }

    fn could_pass(&self, arg: &Ty, param: &Ty) -> bool {
        match (self.shallow(arg), param) {
            (_, Ty::Param(_) | Ty::Unknown) | (Ty::Unknown, _) => true,
            (Ty::Infer(v), p) => match self.vars[v as usize].0 {
                VarKind::Int => matches!(p, Ty::Int(_)),
                VarKind::Float => matches!(p, Ty::Float(_)),
                VarKind::General => true,
            },
            (Ty::Adt(a, _), Ty::Adt(b, _)) => a == *b,
            // `&String` where `&str` is expected.
            (Ty::Ref(_, a), Ty::Ref(_, b))
                if matches!(**b, Ty::Str)
                    && matches!(self.shallow(&a), Ty::Adt(d, _) if Some(d) == self.t.string_def) =>
            {
                true
            }
            (Ty::Ref(_, a), Ty::Ref(_, b)) => self.could_pass(&a, b),
            (a, b) => {
                std::mem::discriminant(&a) == std::mem::discriminant(b)
                    && !matches!(a, Ty::Adt(..) | Ty::Ref(..))
            }
        }
    }

    /// An operator on a struct or enum: a call of its method `name`
    /// (`add`, `add_assign`, `neg`, ...), chosen among the impls by the
    /// other operand's type. `operands` are the method's arguments, `self`
    /// first.
    fn operator(&mut self, name: &str, symbol: &str, operands: &[(Ty, Span)], span: Span) -> Ty {
        let self_ty = match &operands[0].0 {
            Ty::Ref(true, inner) => (**inner).clone(),
            t => t.clone(),
        };
        let found = self
            .operator_owners(&self_ty)
            .into_iter()
            .find_map(|owner| {
                let methods = self.t.methods_of.get(&owner)?;
                methods.iter().find_map(|&def| {
                    let d = self.t.res.def(def);
                    if d.kind != DefKind::Method || d.name != name {
                        return None;
                    }
                    let (params, ..) = self.t.signature(def)?;
                    let fits = operands
                        .iter()
                        .skip(1)
                        .zip(params.iter().skip(1))
                        .all(|((arg, _), p)| self.could_pass(arg, p));
                    fits.then_some(def)
                })
            });
        let Some(def) = found else {
            let other = operands
                .get(1)
                .map(|(t, _)| format!(" and `{}`", self.describe(t)))
                .unwrap_or_default();
            self.diagnostics.push(
                Diagnostic::error(
                    format!("no `{symbol}` for `{}`{other}", self.describe(&self_ty)),
                    span,
                )
                .with_note(format!(
                    "implement the operator's trait for the type: `impl {} for {} {{ fn {name}(..) }}`",
                    operator_trait(name),
                    self.describe(&self_ty)
                ))
                .with_code("no_operator_impl"),
            );
            return Ty::Unknown;
        };
        let Some((params, ret, _, generics)) = self.t.signature(def) else {
            return Ty::Unknown;
        };
        let map = self.instantiate(&generics);
        for ((arg, arg_span), param) in operands.iter().zip(&params) {
            self.coerce(arg, &param.subst(&map), *arg_span);
        }
        self.call_type_args
            .push((span, generics.iter().map(|g| map[g].clone()).collect()));
        self.member_refs.push(Reference { span, def });
        self.operator_methods.push((span, def));
        ret.subst(&map)
    }

    /// What this body uses: the definitions its member and operator calls
    /// went to, and the owners of its values' types.
    fn uses(&self) -> Uses {
        let mut u = Uses::default();
        u.defs.extend(self.member_refs.iter().map(|r| r.def));
        u.defs.extend(self.operator_methods.iter().map(|(_, d)| *d));
        u.defs.extend(self.call_overrides.iter().map(|(_, d)| *d));
        u.defs
            .extend(self.for_iter_methods.iter().map(|(_, d, ..)| *d));
        for (_, src, target) in self.into_checks.iter().chain(&self.try_checks) {
            if let Some(Ok(Some((def, _)))) = self.conversion(src, target) {
                u.defs.push(def);
            }
        }
        for (_, src, target, _) in &self.try_into_checks {
            if let Some(Ok((def, _))) = self.try_conversion(src, target) {
                u.defs.push(def);
            }
        }
        let mut walk_types: Vec<Ty> = self
            .expr_types
            .iter()
            .map(|(_, t)| self.finalize(t))
            .collect();
        walk_types.extend(self.locals.values().map(|t| self.finalize(t)));
        while let Some(t) = walk_types.pop() {
            match t {
                Ty::Adt(d, args) => {
                    u.owners.push(d);
                    walk_types.extend(args);
                }
                Ty::Str => u.owners.extend(self.t.primitive(&Ty::Str)),
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char => {
                    u.owners.extend(self.t.primitive(&t))
                }
                Ty::Tuple(ts) => walk_types.extend(ts),
                Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                    walk_types.push(*t)
                }
                Ty::Closure(_, args) => walk_types.extend(args),
                Ty::Assoc(t, _) => walk_types.push(*t),
                Ty::FnDef(d, args) => {
                    u.defs.push(d);
                    walk_types.extend(args);
                }
                Ty::FnPtr(ps, r) => {
                    walk_types.extend(ps);
                    walk_types.push(*r);
                }
                _ => {}
            }
        }
        u
    }

    fn finish(mut self, out: &mut TypeckResults) {
        // `x.try_into()`: now that the target is known, its `try_from` for
        // the receiver says what the error is.
        for (span, src, target, error) in std::mem::take(&mut self.try_into_checks) {
            match self.try_conversion(&src, &target) {
                Some(Ok((def, type_args))) => {
                    if let Some((_, ret, _, generics)) = self.t.signature(def) {
                        let map: HashMap<DefId, Ty> =
                            generics.iter().copied().zip(type_args.clone()).collect();
                        if let Ty::Adt(_, args) = self.deep(&ret.subst(&map))
                            && let Some(e) = args.get(1)
                        {
                            self.unify(&error, e);
                        }
                    }
                }
                None if matches!(self.deep(&target), Ty::Infer(_)) => {
                    out.diagnostics.push(
                        Diagnostic::error(
                            "type annotations needed: what `try_into()` makes isn't known",
                            span,
                        )
                        .with_code("E0282")
                        .with_help("say the type: `let x: Result<Target, _> = value.try_into();`"),
                    );
                }
                Some(Err(())) => {
                    let (src, target) = (self.finalize(&src), self.finalize(&target));
                    out.diagnostics.push(
                        Diagnostic::error(
                            format!(
                                "the trait `TryFrom<{}>` isn't implemented for `{}`",
                                src.display(self.t.res),
                                target.display(self.t.res)
                            ),
                            span,
                        )
                        .with_code("E0277")
                        .with_help(format!(
                            "`try_into()` needs `impl TryFrom<{}> for {}`",
                            src.display(self.t.res),
                            target.display(self.t.res)
                        )),
                    );
                }
                _ => {}
            }
            self.try_into_checks.push((span, src, target, error));
        }
        // `let v: Vec<_> = it.collect();`: the annotation came after the
        // call. Then what's still unknown needs saying.
        for BoundedCall {
            def,
            generics,
            map,
            span,
        } in std::mem::take(&mut self.bounded_calls)
        {
            self.infer_from_impls(def, &generics, &map);
            let unknown = generics.iter().any(|g| {
                !self.bounds_for(def, *g).is_empty()
                    && matches!(self.deep(&map[g]), Ty::Infer(v) if self.vars[v as usize].0 == VarKind::General)
            });
            if unknown {
                let help = match self.t.res.def(def).name.as_str() {
                    "collect" => {
                        "say what to collect into: `let v: Vec<_> = it.collect();` or `it.collect::<Vec<_>>()`"
                    }
                    "sum" | "product" => {
                        "say the type: `let total: i32 = it.sum();` or `it.sum::<i32>()`"
                    }
                    _ => "say the type arguments: `f::<Type>(..)`",
                };
                out.diagnostics.push(
                    Diagnostic::error("type annotations needed", span)
                        .with_code("E0282")
                        .with_help(help),
                );
            }
        }
        for (span, ty) in &self.expr_types {
            out.expr_types.insert(*span, self.finalize(ty));
        }
        for (def, ty) in &self.locals {
            out.binding_types.insert(*def, self.finalize(ty));
        }
        for (id, info) in &self.closures {
            let info = ClosureInfo {
                generics: info.generics.clone(),
                params: info.params.iter().map(|t| self.finalize(t)).collect(),
                ret: self.finalize(&info.ret),
                captures: info
                    .captures
                    .iter()
                    .map(|c| Capture {
                        ty: self.finalize(&c.ty),
                        ..c.clone()
                    })
                    .collect(),
            };
            out.closures.insert(*id, info);
        }
        out.deref_coercions
            .extend(self.deref_coercions.iter().copied());
        for (span, ty, tr) in &self.dyn_coercions {
            out.dyn_coercions.insert(*span, (self.finalize(ty), *tr));
        }
        out.operator_methods
            .extend(self.operator_methods.iter().copied());
        for (def, ty) in &self.fn_returns {
            out.fn_returns.insert(*def, self.finalize(ty));
        }
        for (span, args) in &self.call_type_args {
            let args = args.iter().map(|t| self.finalize(t)).collect();
            out.call_type_args.insert(*span, args);
        }
        for (span, ty) in &self.copy_checks {
            let ty = self.finalize(ty);
            if !self.is_copy(&ty) {
                self.diagnostics_for_copy(&ty, *span, out);
            }
        }
        for (span, ty, init) in &self.resource_checks {
            let ty = self.finalize(ty);
            if let Some(mut problem) = self.t.resource_problem(&ty, *init) {
                problem.span = *span;
                out.diagnostics.push(problem);
            }
        }
        for (span, ty, kind) in &self.format_checks {
            let ty = self.finalize(ty);
            if let Err(problem) = self.t.printable(&ty, *kind) {
                out.diagnostics.push(problem.diagnostic(*span));
            }
        }
        for check in &self.pat_checks {
            self.check_patterns(check, out);
        }
        for (span, ty, op) in &self.compare_checks {
            let ty = self.finalize(ty);
            let ordered = !matches!(op, BinaryOp::Eq | BinaryOp::Ne);
            if !self.comparable(&ty, ordered) {
                let derive = if ordered {
                    "PartialEq, PartialOrd"
                } else {
                    "PartialEq"
                };
                let mut d = Diagnostic::error(
                    format!(
                        "binary operation `{}` cannot be applied to type `{}`",
                        op.symbol(),
                        ty.display(self.t.res)
                    ),
                    *span,
                )
                .with_code("E0369");
                if let Ty::Adt(..) = ty {
                    d = d.with_help(format!(
                        "add `#[derive({derive})]` to the type, to compare its values field by field"
                    ));
                }
                out.diagnostics.push(d);
            }
        }
        for (span, ty, partial) in &self.cmp_checks {
            let ty = self.finalize(ty);
            let name = if *partial { "partial_cmp" } else { "cmp" };
            if !*partial && matches!(ty, Ty::Float(_)) {
                out.diagnostics.push(
                    Diagnostic::error(
                        format!("`{}` doesn't implement `Ord`", ty.display(self.t.res)),
                        *span,
                    )
                    .with_code("E0277")
                    .with_help("floats compare with `partial_cmp` (`NaN` compares with nothing), or `total_cmp`"),
                );
            } else if !self.comparable(&ty, true) {
                let mut d = Diagnostic::error(
                    format!(
                        "no method named `{name}` found for `{}`: it doesn't implement `{}`",
                        ty.display(self.t.res),
                        if *partial { "PartialOrd" } else { "Ord" }
                    ),
                    *span,
                )
                .with_code("E0599");
                if let Ty::Adt(..) = ty {
                    d = d.with_help("add `#[derive(PartialEq, PartialOrd)]` to the type to compare its values field by field, or implement `PartialOrd` yourself");
                }
                out.diagnostics.push(d);
            }
        }
        let mut reported: HashSet<String> = HashSet::default();
        for (span, k) in &self.key_checks {
            let k = self.finalize(k);
            let name = k.display(self.t.res);
            let missing = if !self.hashable(&k) {
                "Hash"
            } else if !self.comparable(&k, false) {
                "PartialEq"
            } else {
                continue;
            };
            if !reported.insert(name.clone()) {
                continue;
            }
            let mut d = Diagnostic::error(
                format!(
                    "the trait `{missing}` isn't implemented for `{name}`, so it can't be a key"
                ),
                *span,
            )
            .with_code("E0277");
            d = match (&k, missing) {
                (Ty::Float(_), _) => d.with_help("floats aren't `Hash` (NaN isn't equal to itself): use integers, or the float's `to_bits()`"),
                (Ty::Adt(..), _) => d.with_help("add `#[derive(PartialEq, Eq, Hash)]` to the type"),
                _ => d,
            };
            out.diagnostics.push(d);
        }
        for (span, src, target) in &self.into_checks {
            match self.conversion(src, target) {
                // (An unknown type, from outside the program, isn't one.)
                None if matches!(self.deep(target), Ty::Infer(_)) => {
                    out.diagnostics.push(
                        Diagnostic::error(
                            "type annotations needed: what `into()` makes isn't known",
                            *span,
                        )
                        .with_code("E0282")
                        .with_help("say the type: `let x: Target = value.into();`"),
                    );
                }
                Some(Err(())) => {
                    let (src, target) = (self.finalize(src), self.finalize(target));
                    out.diagnostics.push(
                        Diagnostic::error(
                            format!(
                                "the trait `From<{}>` isn't implemented for `{}`",
                                src.display(self.t.res),
                                target.display(self.t.res)
                            ),
                            *span,
                        )
                        .with_code("E0277")
                        .with_help(format!(
                            "`into()` needs `impl From<{}> for {}`",
                            src.display(self.t.res),
                            target.display(self.t.res)
                        )),
                    );
                }
                _ => {}
            }
        }
        for (span, e1, e2) in &self.try_checks {
            if self.conversion(e1, e2).is_none() {
                out.diagnostics.push(
                    Diagnostic::error(
                        "type annotations needed: the error type of `?` isn't known",
                        *span,
                    )
                    .with_code("E0282"),
                );
            }
            if let Some(Err(())) = self.conversion(e1, e2) {
                let (e1, e2) = (self.finalize(e1), self.finalize(e2));
                out.diagnostics.push(
                    Diagnostic::error(
                        format!(
                            "`?` couldn't convert the error to `{}`",
                            e2.display(self.t.res)
                        ),
                        *span,
                    )
                    .with_code("E0277")
                    .with_note(format!(
                        "the trait `From<{}>` isn't implemented for `{}`",
                        e1.display(self.t.res),
                        e2.display(self.t.res)
                    ))
                    .with_help(format!(
                        "add `impl From<{}> for {}`, or convert the error with `map_err`",
                        e1.display(self.t.res),
                        e2.display(self.t.res)
                    )),
                );
            }
        }
        for (span, ty) in &self.clone_checks {
            let ty = self.finalize(ty);
            if !self.cloneable(&ty) {
                let mut d = Diagnostic::error(
                    format!(
                        "no method named `clone` found for `{}`",
                        ty.display(self.t.res)
                    ),
                    *span,
                )
                .with_code("E0599");
                if let Ty::Adt(..) = ty {
                    d = d.with_help("add `#[derive(Clone)]` to the type");
                }
                out.diagnostics.push(d);
            }
        }
        out.clones.extend(self.clones.iter().copied());
        out.display_strings
            .extend(self.display_strings.iter().copied());
        out.builtin_cmps.extend(self.builtin_cmps.iter().copied());
        out.call_overrides
            .extend(self.call_overrides.iter().copied());
        for (span, def, args, ret) in &self.for_iter_methods {
            out.for_iter_methods.insert(
                *span,
                (
                    *def,
                    args.iter().map(|t| self.finalize(t)).collect(),
                    self.finalize(ret),
                ),
            );
        }
        for (span, src, target) in &self.into_checks {
            if let Some(Ok(conv)) = self.conversion(src, target) {
                out.into_calls.insert(*span, conv);
            }
        }
        for (span, src, target, _) in &self.try_into_checks {
            if let Some(Ok(conv)) = self.try_conversion(src, target) {
                out.into_calls.insert(*span, Some(conv));
            }
        }
        for (span, e1, e2) in &self.try_checks {
            if let Some(Ok(Some(conv))) = self.conversion(e1, e2) {
                out.try_conversions.insert(*span, conv);
            }
        }
        out.array_methods.extend(self.array_methods.iter().copied());
        out.string_derefs.extend(self.string_derefs.iter().copied());
        out.fn_pointers.extend(self.fn_pointers.iter().copied());
        out.string_methods
            .extend(self.string_methods.iter().copied());
        out.slice_coercions
            .extend(self.slice_coercions.iter().copied());
        out.member_refs.extend(self.member_refs);
        out.diagnostics.extend(self.diagnostics);
    }

    /// Whether `==` (and, if `ordered`, `<` and friends) can compare values
    /// of `ty`: numbers, `bool`, `char`, and what's made of them whose types
    /// derive `PartialEq` (`PartialOrd`).
    fn comparable(&self, ty: &Ty, ordered: bool) -> bool {
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
            Ty::Param(_) | Ty::Unknown | Ty::Infer(_) | Ty::Str | Ty::FnPtr(..) => true,
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) => {
                self.comparable(t, ordered)
            }
            Ty::Tuple(ts) => ts.iter().all(|t| self.comparable(t, ordered)),
            // `impl PartialEq` / `impl PartialOrd` (or `Ord`) by hand.
            Ty::Adt(d, _)
                if if ordered {
                    self.t.method(*d, "partial_cmp").is_some() || self.t.method(*d, "cmp").is_some()
                } else {
                    self.t.method(*d, "eq").is_some()
                } =>
            {
                true
            }
            Ty::Adt(d, args) => {
                let derived = Some(*d) == self.t.vec_def
                    || if ordered {
                        self.t.res.ord_types.contains(d)
                    } else {
                        self.t.res.eq_types.contains(d)
                    };
                derived && args.iter().all(|t| self.comparable(t, ordered))
            }
            Ty::Assoc(..) => match self.t.normalize(ty) {
                Ty::Assoc(..) => true,
                t => self.comparable(&t, ordered),
            },
            _ => false,
        }
    }

    /// Whether a value of `ty` can be a `HashMap` key: what `__hash` takes
    /// apart (numbers but floats, text, `bool`, `char`, tuples, arrays,
    /// `Option`, `Result`, `Vec`, and types that derive `Hash`).
    fn hashable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Str | Ty::Unit | Ty::Never => true,
            Ty::Param(_) | Ty::Unknown => true,
            Ty::Infer(v) => self.vars[*v as usize].0 != VarKind::Float,
            Ty::Float(_) => false,
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) => self.hashable(t),
            Ty::Tuple(ts) => ts.iter().all(|t| self.hashable(t)),
            Ty::Adt(d, args) => {
                let def = self.t.res.def(*d);
                let built_in = def.parent.is_none()
                    && matches!(def.name.as_str(), "String" | "Vec" | "Option" | "Result");
                (built_in || self.t.res.hash_types.contains(d))
                    && args.iter().all(|t| self.hashable(t))
            }
            _ => false,
        }
    }

    /// Whether `x.clone()` can copy a value of `ty` without a `clone`
    /// method of its own.
    fn cloneable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
            Ty::Param(_) | Ty::Unknown | Ty::Infer(_) | Ty::FnDef(..) | Ty::FnPtr(..) => true,
            Ty::Ref(mutable, _) => !mutable,
            Ty::Tuple(ts) => ts.iter().all(|t| self.cloneable(t)),
            Ty::Range(t) | Ty::Array(t, _) => self.cloneable(t),
            Ty::Adt(d, args) => {
                self.t.res.clone_types.contains(d) && args.iter().all(|t| self.cloneable(t))
            }
            Ty::Assoc(..) => match self.t.normalize(ty) {
                Ty::Assoc(..) => true,
                t => self.cloneable(&t),
            },
            _ => false,
        }
    }

    /// Whether values of `ty` are copied rather than moved. Unlike the borrow
    /// checker's, `&mut T` isn't: copying one would alias it.
    fn is_copy(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
            Ty::FnDef(..) | Ty::FnPtr(..) | Ty::Unknown | Ty::Infer(_) => true,
            Ty::Ref(mutable, _) => !mutable,
            Ty::Tuple(ts) => ts.iter().all(|t| self.is_copy(t)),
            Ty::Array(t, _) | Ty::Range(t) => self.is_copy(t),
            Ty::Adt(d, args) => {
                self.t.res.copy_types.contains(d) && args.iter().all(|t| self.is_copy(t))
            }
            Ty::Param(p) => self.t.copy_params.contains(p),
            Ty::Str | Ty::Slice(_) | Ty::Query(_) | Ty::Dyn(_) | Ty::Box(_) => false,
            Ty::Closure(..) => false,
            // Known once the type is: `vec![x; n]` of an `I::Item`.
            Ty::Assoc(..) => match self.t.normalize(ty) {
                Ty::Assoc(..) => false,
                t => self.is_copy(&t),
            },
        }
    }

    fn diagnostics_for_copy(&self, ty: &Ty, span: Span, out: &mut TypeckResults) {
        out.diagnostics.push(
            Diagnostic::error(
                format!(
                    "`[value; n]` and `vec![value; n]` copy the value, but `{}` isn't `Copy`",
                    ty.display(self.t.res)
                ),
                span,
            )
            .with_note("build the list with `push` in a loop instead")
            .with_code("vec_repeat_not_copy"),
        );
    }

    // ---- Functions -------------------------------------------------------------

    fn check_fn(&mut self, f: &ast::FnItem, body: &ast::Block) {
        if let Some(sp) = &f.sig.self_param {
            let ty = match &sp.kind {
                ast::SelfKind::Value(_) => self.self_ty.clone(),
                ast::SelfKind::Ref(_, m) => {
                    Ty::Ref(*m == Mutability::Mut, Box::new(self.self_ty.clone()))
                }
                ast::SelfKind::Explicit(_, ty) => self.lower(ty),
            };
            let self_def = self
                .t
                .self_params
                .range(sp.span.start..=sp.span.end)
                .map(|(_, d)| *d)
                .find(|d| self.t.res.def(*d).name_span.end <= sp.span.end);
            if let Some(def) = self_def {
                self.locals.insert(def, ty);
            }
        }
        for p in &f.sig.params {
            let ty = self.lower(&p.ty);
            self.pat(&p.pat, &ty, None);
        }
        self.ret = if f.sig.is_async {
            Ty::Unknown
        } else {
            f.sig.ret.as_ref().map_or(Ty::Unit, |r| self.lower(r))
        };
        let ret = self.ret.clone();
        if let Some(def) = self.t.named(&f.sig.name) {
            self.fn_returns.push((def, ret.clone()));
        }
        self.expected = Some(ret.clone());
        let body_ty = self.block(body);
        let span = body.tail().map_or(body.span, |e| e.span);
        self.coerce(&body_ty, &ret, span);
    }

    // ---- Statements --------------------------------------------------------

    fn block(&mut self, block: &ast::Block) -> Ty {
        // An expectation is for the block's value: its tail.
        let tail_expected = self.expected.take();
        let saved = self.diverges;
        self.diverges = false;
        let mut ty = Ty::Unit;
        for (i, stmt) in block.stmts.iter().enumerate() {
            let last = i + 1 == block.stmts.len();
            match &stmt.kind {
                StmtKind::Let(l) => {
                    let declared = match &l.ty {
                        Some(t) => self.lower(t),
                        None => self.fresh(VarKind::General),
                    };
                    if let Some(init) = &l.init {
                        let t = self.expr_expecting(init, &declared);
                        self.coerce(&t, &declared, init.span);
                    }
                    if let Some(e) = &l.else_block {
                        self.block(e);
                    }
                    self.pat(&l.pat, &declared, None);
                    if l.else_block.is_none() {
                        self.pat_checks.push(exhaustive::PatCheck {
                            span: l.pat.span,
                            ty: declared.clone(),
                            arms: vec![(l.pat.clone(), false)],
                            is_let: true,
                        });
                    }
                }
                StmtKind::Expr { expr, semi } => {
                    if last && !semi {
                        self.expected = tail_expected.clone();
                    }
                    let t = self.expr(expr);
                    if matches!(self.shallow(&t), Ty::Never) {
                        self.diverges = true;
                    }
                    if last && !semi {
                        ty = t;
                    }
                }
                StmtKind::Item(_) | StmtKind::Empty => {}
            }
        }
        let has_tail = block.tail().is_some();
        let result = if !has_tail && self.diverges {
            Ty::Never
        } else {
            ty
        };
        self.diverges = saved || self.diverges;
        result
    }

    // ---- Expressions -------------------------------------------------------

    fn expr(&mut self, e: &ast::Expr) -> Ty {
        let expected = self.expected.take();
        // `vec![..]` where a `Vec<Box<dyn Trait>>` is expected: each element
        // is expected to be a `Box<dyn Trait>`.
        self.vec_elements = match expected.as_ref().map(|t| self.shallow(t)) {
            Some(Ty::Adt(d, args)) if Some(d) == self.t.vec_def && args.len() == 1 => {
                Some(args[0].clone()).filter(|t| self.is_coercion_target(t))
            }
            _ => None,
        };
        // A closure where a `fn` pointer is expected takes its signature.
        if matches!(e.kind, ExprKind::Closure(_))
            && let Some(Ty::FnPtr(ps, r)) = expected.as_ref().map(|t| self.shallow(t))
        {
            self.expected_closure = Some((ps, *r));
        }
        self.branches = expected.filter(|t| self.is_coercion_target(t));
        let ty = self.expr_inner(e);
        self.expr_types.push((e.span, ty.clone()));
        ty
    }

    /// `expr` with an expected type (see [`FnCx::expected`]).
    fn expr_expecting(&mut self, e: &ast::Expr, expected: &Ty) -> Ty {
        self.expected = Some(expected.clone());
        self.expr(e)
    }

    /// `Box<dyn Trait>`, or a reference to a `dyn Trait`.
    fn is_dyn_pointer(&self, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Box(t) | Ty::Ref(_, t) => matches!(self.shallow(&t), Ty::Dyn(_)),
            _ => false,
        }
    }

    /// A type that branches and elements are each coerced to, rather than
    /// unified with: a `dyn` pointer, or a `fn` pointer.
    fn is_coercion_target(&self, ty: &Ty) -> bool {
        self.is_dyn_pointer(ty) || matches!(self.shallow(ty), Ty::FnPtr(..))
    }

    /// Two different functions (or closures) where one type is needed:
    /// the `fn` pointer both become, as in Rust.
    fn fn_lub(&self, a: &Ty, b: &Ty) -> Option<Ty> {
        let (a, b) = (self.deep(a), self.deep(b));
        let same = match (&a, &b) {
            (Ty::FnDef(x, _), Ty::FnDef(y, _)) => x == y,
            (Ty::Closure(x, _), Ty::Closure(y, _)) => x == y,
            (Ty::FnDef(..) | Ty::Closure(..), Ty::FnDef(..) | Ty::Closure(..)) => false,
            _ => return None,
        };
        if same {
            return None;
        }
        let (params, ret) = self.fn_like_signature(&a)?;
        Some(Ty::FnPtr(params, Box::new(ret)))
    }

    fn expr_inner(&mut self, e: &ast::Expr) -> Ty {
        let branches = self.branches.take();
        match &e.kind {
            ExprKind::Lit(lit) => self.lit(lit),
            ExprKind::Path(path) => {
                let callee = std::mem::take(&mut self.callee_path);
                let ty = self.path_value(path);
                match ty {
                    Ty::FnDef(def, _) if !callee => self.fn_item_value(def),
                    ty => ty,
                }
            }
            ExprKind::Paren(inner) => match &branches {
                Some(t) => self.expr_expecting(inner, t),
                None => self.expr(inner),
            },
            ExprKind::Unary { op, expr } => {
                let t = self.expr(expr);
                match op {
                    UnaryOp::Deref => match self.shallow(&t) {
                        Ty::Ref(_, inner) | Ty::Box(inner) => *inner,
                        _ => Ty::Unknown,
                    },
                    UnaryOp::Neg | UnaryOp::Not if self.has_operator_impls(&t, &Ty::Unit) => {
                        let (name, symbol) = if *op == UnaryOp::Neg {
                            ("neg", "-")
                        } else {
                            ("not", "!")
                        };
                        self.operator(name, symbol, &[(t, expr.span)], e.span)
                    }
                    UnaryOp::Not => {
                        let t = self.shallow(&t);
                        if matches!(t, Ty::Ref(..)) {
                            Ty::Unknown
                        } else {
                            t
                        }
                    }
                    UnaryOp::Neg => self.shallow(&t).strip_refs().clone(),
                }
            }
            ExprKind::Ref { mutability, expr } => {
                Ty::Ref(*mutability == Mutability::Mut, Box::new(self.expr(expr)))
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e.span),
            ExprKind::Assign { lhs, rhs } => {
                let l = self.expr(lhs);
                self.map_index_write(lhs);
                let r = self.expr(rhs);
                self.coerce(&r, &l, rhs.span);
                Ty::Unit
            }
            ExprKind::AssignOp { op, lhs, rhs } => {
                let l = self.expr(lhs);
                self.map_index_write(lhs);
                let r = self.expr(rhs);
                if self.has_operator_impls(&l, &r) {
                    // `a += b` is `AddAssign::add_assign(&mut a, b)`.
                    let name = operator_name(*op)
                        .map(|n| format!("{n}_assign"))
                        .unwrap_or_default();
                    let symbol = format!("{}=", op.symbol());
                    let target = Ty::Ref(true, Box::new(l));
                    self.operator(&name, &symbol, &[(target, lhs.span), (r, rhs.span)], e.span);
                    return Ty::Unit;
                }
                if !matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                    let (l, r) = (
                        self.shallow(&l).strip_refs().clone(),
                        self.shallow(&r).strip_refs().clone(),
                    );
                    if !self.unify(&l, &r) {
                        self.mismatch(&l, &r, rhs.span);
                    }
                }
                Ty::Unit
            }
            ExprKind::Cast { expr, ty } => {
                let t = self.expr(expr);
                let target = self.lower(ty);
                // `add as fn(i32, i32) -> i32`
                if matches!(target, Ty::FnPtr(..)) {
                    self.coerce(&t, &target, expr.span);
                }
                target
            }
            ExprKind::Call { func, args } => {
                // `T::make(..)` on a generic parameter: its bound's method,
                // with `T` as `Self`.
                if let ExprKind::Path(p) = &func.kind
                    && let Some((m, self_ty)) = self.param_assoc_fn(p)
                {
                    self.expr_types.push((func.span, Ty::FnDef(m, Vec::new())));
                    self.explicit_self = Some(self_ty);
                    return self.call(m, args, None, e.span);
                }
                self.callee_path = matches!(func.kind, ExprKind::Path(_));
                let callee = self.expr(func);
                self.callee_path = false;
                // `f::<T>(..)`: explicit type arguments.
                let explicit: Vec<Ty> = match &func.kind {
                    ExprKind::Path(p) => match p.segments.last().and_then(|s| s.args.as_ref()) {
                        Some(ast::GenericArgs::AngleBracketed { args: targs, .. }) => targs
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(self.lower(t)),
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                // `f(x)` for an `f: &fn(i32) -> i32` calls what it points to.
                let mut callee = self.shallow(&callee);
                while let Ty::Ref(_, inner) = &callee
                    && matches!(
                        self.shallow(inner),
                        Ty::FnPtr(..) | Ty::FnDef(..) | Ty::Ref(..)
                    )
                {
                    callee = self.shallow(inner);
                }
                match callee {
                    // `i64::from(x)`, `AppError::from(e)`: the type's `From`
                    // impl for `x`'s type.
                    Ty::FnDef(def, _)
                        if args.len() == 1
                            && matches!(self.t.res.def(def).name.as_str(), "from" | "try_from")
                            && self.t.res.def(def).kind == DefKind::Method
                            && self.t.res.def(def).parent.is_some_and(|o| {
                                self.conversion_fns(o, &self.t.res.def(def).name).len() > 1
                            }) =>
                    {
                        let owner = self.t.res.def(def).parent.expect("checked");
                        let name = self.t.res.def(def).name.clone();
                        let arg = self.expr(&args[0]);
                        let chosen = self.select_from(owner, &arg, &name).unwrap_or(def);
                        let Some((params, ret, _, generics)) = self.t.signature(chosen) else {
                            return Ty::Unknown;
                        };
                        let map = self.instantiate(&generics);
                        if let Some(p) = params.first() {
                            self.coerce(&arg, &p.subst(&map), args[0].span);
                        }
                        self.call_type_args
                            .push((e.span, generics.iter().map(|g| map[g].clone()).collect()));
                        self.call_overrides.push((e.span, chosen));
                        ret.subst(&map)
                    }
                    Ty::FnDef(def, fargs) if fargs.is_empty() => {
                        self.explicit_type_args = explicit;
                        self.call(def, args, None, e.span)
                    }
                    // A generic function stored in a variable: its own
                    // type arguments.
                    f @ Ty::FnDef(..) => match self.fn_like_signature(&f) {
                        Some((params, ret)) => self.call_with(&params, ret, args, e.span),
                        None => {
                            for a in args {
                                self.expr(a);
                            }
                            Ty::Unknown
                        }
                    },
                    Ty::FnPtr(params, ret) => self.call_with(&params, *ret, args, e.span),
                    Ty::Closure(id, _) => {
                        let (params, ret) = match self.closures.get(&id) {
                            Some(info) => (info.params.clone(), info.ret.clone()),
                            None => (Vec::new(), Ty::Unknown),
                        };
                        self.call_with(&params, ret, args, e.span)
                    }
                    Ty::Param(g) if self.t.fn_bounds.contains_key(&g) => {
                        let (inputs, output) = self.t.fn_bounds[&g].clone();
                        let params: Vec<Ty> = inputs.iter().map(|t| self.lower(t)).collect();
                        let ret = output.as_ref().map_or(Ty::Unit, |t| self.lower(t));
                        self.call_with(&params, ret, args, e.span)
                    }
                    _ => {
                        // `Vec3::neww(..)`: a type without that function.
                        if let ExprKind::Path(p) = &func.kind
                            && let [.., ty_seg, name] = p.segments.as_slice()
                            && self.t.res.use_at(name.ident.span.start).is_none()
                            && let Some(owner) = self.t.res.use_at(ty_seg.ident.span.start)
                            && matches!(
                                self.t.res.def(owner).kind,
                                DefKind::Struct | DefKind::Enum | DefKind::Primitive
                            )
                        {
                            let ty = &self.t.res.def(owner).name;
                            let mut d = Diagnostic::error(
                                format!(
                                    "no function or associated item named `{}` found for `{ty}`",
                                    name.ident.name
                                ),
                                name.ident.span,
                            )
                            .with_code("E0599");
                            let names = self.t.method_names(owner);
                            if let Some(similar) = similar(&name.ident.name, names) {
                                d = d.with_help(format!("there is an associated function with a similar name: `{similar}`"));
                            }
                            self.diagnostics.push(d);
                        }
                        for a in args {
                            self.expr(a);
                        }
                        Ty::Unknown
                    }
                }
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                turbofish,
            } => {
                let recv = self.expr(receiver);
                // `42.to_string()`, `1.5.clone()`: Rust's are trait methods, so
                // an unsuffixed number gets its default type (`i32`, `f64`)
                // rather than being ambiguous.
                if matches!(method.name.as_str(), "to_string" | "clone")
                    && let Ty::Infer(v) = self.deep(&recv).strip_refs().clone()
                {
                    match self.vars[v as usize].0 {
                        VarKind::Int => {
                            self.unify(&Ty::Infer(v), &Ty::Int(IntTy::I32));
                        }
                        VarKind::Float => {
                            self.unify(&Ty::Infer(v), &Ty::Float(FloatTy::F64));
                        }
                        VarKind::General => {}
                    }
                }
                let base = self.deep(&recv).strip_refs().clone();
                // `q.iter()` / `q.iter_mut()` on a query iterate like `&q` /
                // `&mut q`, and so does `reader.read()` on a message reader.
                if let Ty::Query(_) = base
                    && matches!(method.name.as_str(), "iter" | "iter_mut" | "read")
                    && args.is_empty()
                {
                    return Ty::Ref(method.name == "iter_mut", Box::new(base));
                }
                // Methods on arrays and slices: `Vec`'s, on a `Vec` that
                // points at their elements.
                if let Ty::Array(elem, _) | Ty::Slice(elem) = &base {
                    let elem = (**elem).clone();
                    let vec = self.t.vec_def.map(|v| Ty::Adt(v, vec![elem.clone()]));
                    if method.name == "to_vec" && args.is_empty() {
                        self.array_methods.push(e.span);
                        return vec.unwrap_or(Ty::Unknown);
                    }
                    let name = method.name.as_str();
                    let allowed = matches!(
                        name,
                        "len"
                            | "is_empty"
                            | "iter"
                            | "iter_mut"
                            | "contains"
                            | "first"
                            | "last"
                            | "first_mut"
                            | "last_mut"
                            | "get"
                            | "get_mut"
                            | "binary_search"
                            | "sort"
                            | "sort_unstable"
                            | "sort_by_key"
                            | "reverse"
                            | "swap"
                            | "split_at"
                            | "windows"
                            | "chunks"
                    );
                    // Changing the elements of a `&[T]`.
                    let changes = matches!(
                        name,
                        "iter_mut"
                            | "first_mut"
                            | "last_mut"
                            | "get_mut"
                            | "sort"
                            | "sort_unstable"
                            | "sort_by_key"
                            | "reverse"
                            | "swap"
                    );
                    if changes
                        && matches!(base, Ty::Slice(_))
                        && matches!(self.deep(&recv), Ty::Ref(false, _))
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                format!(
                                    "cannot borrow the elements of a `&{}` as mutable",
                                    base.display(self.t.res)
                                ),
                                receiver.span,
                            )
                            .with_code("E0596")
                            .with_help(format!("`{name}` changes the elements: take a `&mut [T]`")),
                        );
                    }
                    if let (true, Some(vec_ty), Some(v)) = (allowed, vec, self.t.vec_def)
                        && let Some(m) = self.t.method(v, name)
                    {
                        self.array_methods.push(e.span);
                        self.member_refs.push(Reference {
                            span: method.span,
                            def: m,
                        });
                        let recv = Ty::Ref(true, Box::new(vec_ty));
                        return self.call(m, args, Some(&recv), e.span);
                    }
                    // Without the prelude (some tests) there's no `Vec`.
                    if name != "clone" && self.t.vec_def.is_some() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                format!(
                                    "no method named `{name}` found for `{}`",
                                    base.display(self.t.res)
                                ),
                                method.span,
                            )
                            .with_code("E0599")
                            .with_help("arrays and slices have `len`, `iter`, `contains`, `sort`, `reverse`, `swap`, `windows` and the like; `to_vec()` gives a `Vec` with all its methods"),
                        );
                        for a in args {
                            self.expr(a);
                        }
                        return Ty::Unknown;
                    }
                }
                // `str`'s methods on a `String`: on its text.
                if let Ty::Adt(d, _) = base
                    && Some(d) == self.t.string_def
                    && self.t.method(d, &method.name).is_none()
                    && let Some(m) = self
                        .t
                        .primitive(&Ty::Str)
                        .and_then(|p| self.t.method(p, &method.name))
                {
                    self.string_methods.push(e.span);
                    self.member_refs.push(Reference {
                        span: method.span,
                        def: m,
                    });
                    if let Some(ast::GenericArgs::AngleBracketed { args: targs, .. }) = turbofish {
                        self.explicit_type_args = targs
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(self.lower(t)),
                                _ => None,
                            })
                            .collect();
                    }
                    let recv = Ty::Ref(false, Box::new(Ty::Str));
                    return self.call(m, args, Some(&recv), e.span);
                }
                let found = match base {
                    Ty::Adt(d, _) => self.t.method(d, &method.name),
                    Ty::Dyn(tr) => self.t.method(tr, &method.name),
                    // `x.count_ones()`: the prelude's `impl u32 { .. }`.
                    Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str => self
                        .t
                        .primitive(&base)
                        .and_then(|p| self.t.method(p, &method.name)),
                    Ty::Param(tr) if self.t.res.def(tr).kind == DefKind::Trait => {
                        self.t.method(tr, &method.name)
                    }
                    // `s.area()` on `T: Shape`: the bound's method.
                    Ty::Param(g) => self
                        .t
                        .trait_bounds
                        .get(&g)
                        .into_iter()
                        .flatten()
                        .find_map(|tr| self.t.method(*tr, &method.name)),
                    _ => None,
                };
                match found {
                    Some(m) => {
                        // A map's or set's keys must hash and compare.
                        if let Ty::Adt(d, targs) = &base
                            && matches!(self.t.res.def(*d).name.as_str(), "HashMap" | "HashSet")
                            && self
                                .t
                                .res
                                .def(*d)
                                .parent
                                .is_some_and(|p| self.t.res.def(p).name == "collections")
                            && let Some(k) = targs.first()
                        {
                            self.key_checks.push((method.span, k.clone()));
                        }
                        self.member_refs.push(Reference {
                            span: method.span,
                            def: m,
                        });
                        // `x.f::<T>(..)`: explicit type arguments.
                        if let Some(ast::GenericArgs::AngleBracketed { args: targs, .. }) =
                            turbofish
                        {
                            self.explicit_type_args = targs
                                .iter()
                                .filter_map(|a| match a {
                                    ast::GenericArg::Type(t) => Some(self.lower(t)),
                                    _ => None,
                                })
                                .collect();
                        }
                        let ret = self.call(m, args, Some(&recv), e.span);
                        // `it.copied()`, `it.cloned()`: of what the iterator's
                        // references point at.
                        if matches!(method.name.as_str(), "copied" | "cloned")
                            && let Ty::Adt(_, targs) = self.shallow(&ret)
                            && let Some(t) = targs.get(1)
                            && let Some(Ty::Ref(_, inner)) =
                                self.iterator_item(&base).map(|i| self.deep(&i))
                        {
                            let t = t.clone();
                            self.unify(&t, &inner);
                        }
                        ret
                    }
                    // `x.clone()`: a copy, as `#[derive(Clone)]` makes (and
                    // Rust's numbers and tuples have).
                    None if method.name == "clone" && args.is_empty() => {
                        self.clone_checks.push((method.span, base.clone()));
                        self.clones.push(e.span);
                        base
                    }
                    // `p.to_string()` with `impl fmt::Display for P`.
                    None if method.name == "to_string"
                        && args.is_empty()
                        && fmt_method(&self.t.trait_impls, self.t.display_def, &base).is_some() =>
                    {
                        self.display_strings.push(e.span);
                        self.t
                            .string_def
                            .map_or(Ty::Unknown, |d| Ty::Adt(d, Vec::new()))
                    }
                    // `x.into()`: the target type's `From`, once the rest of
                    // the function says what the target is.
                    None if method.name == "into"
                        && args.is_empty()
                        && self.t.string_def.is_some() =>
                    {
                        let target = self.fresh(VarKind::General);
                        self.into_checks
                            .push((e.span, recv.clone(), target.clone()));
                        target
                    }
                    // `x.try_into()`: the target type's `TryFrom`, once the
                    // rest of the function says what the target is; the
                    // error type is that impl's.
                    None if method.name == "try_into"
                        && args.is_empty()
                        && let Some(result) = self.t.result_def() =>
                    {
                        let target = self.fresh(VarKind::General);
                        let error = self.fresh(VarKind::General);
                        self.try_into_checks.push((
                            e.span,
                            recv.clone(),
                            target.clone(),
                            error.clone(),
                        ));
                        Ty::Adt(result, vec![target, error])
                    }
                    // `a.cmp(&b)` and `a.partial_cmp(&b)`: as `<` compares.
                    None if matches!(method.name.as_str(), "cmp" | "partial_cmp")
                        && args.len() == 1
                        && self.t.ordering_def.is_some() =>
                    {
                        let partial = method.name == "partial_cmp";
                        // `x.cmp(&y)`; on a reference (`a.cmp(b)` with
                        // `a: &T`), one of the same type, as in Rust.
                        let want = match self.shallow(&recv) {
                            Ty::Ref(_, inner) => Ty::Ref(false, inner),
                            _ => Ty::Ref(false, Box::new(base.clone())),
                        };
                        let t = self.expr(&args[0]);
                        self.coerce(&t, &want, args[0].span);
                        self.builtin_cmps.push((e.span, partial));
                        self.cmp_checks.push((method.span, base.clone(), partial));
                        let ordering = Ty::Adt(self.t.ordering_def.expect("checked"), Vec::new());
                        match (partial, self.t.option_def()) {
                            (true, Some(option)) => Ty::Adt(option, vec![ordering]),
                            _ => ordering,
                        }
                    }
                    None => {
                        // `let x = 2.0; x.cos()`: the number's type isn't
                        // known yet, so neither is its method (as in Rust).
                        if let Ty::Infer(v) = base
                            && matches!(self.vars[v as usize].0, VarKind::Int | VarKind::Float)
                        {
                            let (what, example) = if self.vars[v as usize].0 == VarKind::Float {
                                ("{float}", "`2.0_f32`, or `let x: f32`")
                            } else {
                                ("{integer}", "`2_u32`, or `let x: u32`")
                            };
                            self.diagnostics.push(
                                Diagnostic::error(
                                    format!(
                                        "can't call method `{}` on ambiguous numeric type `{what}`",
                                        method.name
                                    ),
                                    method.span,
                                )
                                .with_code("E0689")
                                .with_help(format!("give the number a type: {example}")),
                            );
                        }
                        // A method the type doesn't have (`t.rotate_zz()`),
                        // as in Rust: otherwise the function would quietly
                        // not compile.
                        let owner = match &base {
                            // `Reflect`'s methods (`field`, `reflect_ref`, ..)
                            // aren't modeled yet: no error for those types.
                            Ty::Adt(d, _) if self.t.res.reflect_types.contains(d) => None,
                            Ty::Adt(d, _) => Some(*d),
                            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char => {
                                self.t.primitive(&base)
                            }
                            _ => None,
                        };
                        if let Some(owner) = owner {
                            let ty = base.display(self.t.res);
                            let mut d = Diagnostic::error(
                                format!("no method named `{}` found for `{ty}`", method.name),
                                method.span,
                            )
                            .with_code("E0599");
                            if let Some(similar) = similar(&method.name, self.t.method_names(owner))
                            {
                                d = d.with_help(format!(
                                    "there is a method with a similar name: `{similar}`"
                                ));
                            }
                            self.diagnostics.push(d);
                        }
                        for a in args {
                            self.expr(a);
                        }
                        Ty::Unknown
                    }
                }
            }
            ExprKind::Field { expr, name } => {
                let recv = self.expr(expr);
                let base = self.deep(&recv).strip_refs().clone();
                self.field(&base, name)
            }
            ExprKind::Index { expr, index } => {
                let base = self.expr(expr);
                let idx = self.expr(index);
                let base = self.deep(&base).strip_refs().clone();
                let is_range = match self.shallow(&idx) {
                    Ty::Range(_) => true,
                    Ty::Adt(d, _) => self.t.is_range_struct(d),
                    _ => false,
                };
                // A range of positions is of `usize`s.
                if is_range {
                    match self.shallow(&idx) {
                        Ty::Range(t) => {
                            self.unify(&t, &Ty::Int(IntTy::Usize));
                        }
                        Ty::Adt(_, args) => {
                            if let Some(t) = args.first() {
                                self.unify(t, &Ty::Int(IntTy::Usize));
                            }
                        }
                        _ => {}
                    }
                }
                match base {
                    Ty::Array(t, _) | Ty::Slice(t) if is_range => Ty::Slice(t),
                    // `&v[1..3]`, `&s[..4]`: a slice of a list, or of text.
                    Ty::Adt(d, targs)
                        if is_range && Some(d) == self.t.vec_def && !targs.is_empty() =>
                    {
                        Ty::Slice(Box::new(targs[0].clone()))
                    }
                    Ty::Str if is_range => Ty::Str,
                    Ty::Adt(d, _) if is_range && Some(d) == self.t.string_def => Ty::Str,
                    // `map[&key]` on a `HashMap<K, V>`: `*map.get(&key).unwrap()`.
                    Ty::Adt(d, targs) if self.is_hash_map(d) && targs.len() == 2 => {
                        let key = self.deep(&idx);
                        let maybe_ref = match key {
                            Ty::Ref(..) | Ty::Unknown => true,
                            Ty::Infer(v) => self.vars[v as usize].0 == VarKind::General,
                            _ => false,
                        };
                        if !maybe_ref {
                            let map = self.describe(&Ty::Adt(d, targs.clone()));
                            let key = self.describe(&key);
                            self.diagnostics.push(
                                Diagnostic::error(
                                    format!("the type `{map}` can't be indexed by `{key}`"),
                                    index.span,
                                )
                                .with_code("E0277")
                                .with_help("index a map with a reference to the key: `map[&key]`"),
                            );
                        }
                        targs[1].clone()
                    }
                    // `v[i]` on a `Vec<T>`.
                    Ty::Adt(d, targs) if self.t.res.def(d).name == "Vec" && !targs.is_empty() => {
                        if let Ty::Infer(v) = self.shallow(&idx)
                            && self.vars[v as usize].0 == VarKind::Int
                        {
                            self.unify(&idx, &Ty::Int(IntTy::Usize));
                        }
                        targs[0].clone()
                    }
                    Ty::Array(t, _) | Ty::Slice(t) => {
                        // Integer literals used as indexes are `usize`.
                        if let Ty::Infer(v) = self.shallow(&idx)
                            && self.vars[v as usize].0 == VarKind::Int
                        {
                            self.unify(&idx, &Ty::Int(IntTy::Usize));
                        }
                        *t
                    }
                    _ => Ty::Unknown,
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let elem = self.fresh(VarKind::General);
                for part in [start, end].into_iter().flatten() {
                    let t = self.expr(part);
                    self.coerce(&t, &elem, part.span);
                }
                // The prelude's `Range`, `RangeInclusive` (iterators),
                // `RangeFrom`, `RangeTo`, `RangeToInclusive` and `RangeFull`.
                match self
                    .t
                    .range_struct(start.is_some(), end.is_some(), *inclusive)
                {
                    Some(d) if start.is_none() && end.is_none() => Ty::Adt(d, Vec::new()),
                    Some(d) => Ty::Adt(d, vec![elem]),
                    None => Ty::Range(Box::new(elem)),
                }
            }
            ExprKind::Tuple(es) if es.is_empty() => Ty::Unit,
            ExprKind::Tuple(es) => Ty::Tuple(es.iter().map(|e| self.expr(e)).collect()),
            ExprKind::Array(es) => {
                let elem = self.fresh(VarKind::General);
                for e in es {
                    let t = self.expr(e);
                    self.coerce(&t, &elem, e.span);
                }
                Ty::Array(Box::new(elem), es.len() as u64)
            }
            ExprKind::ArrayRepeat { value, count } => {
                let t = self.expr(value);
                let c = self.expr(count);
                if let Ty::Infer(_) = self.shallow(&c) {
                    self.unify(&c, &Ty::Int(IntTy::Usize));
                }
                // `[x; n]` copies `x`.
                self.copy_checks.push((value.span, t.clone()));
                let n = match self.t.const_int(count) {
                    Some(n) => n,
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "an array's length must be a number or a constant",
                                count.span,
                            )
                            .with_code("E0435")
                            .with_help("for a length known only when the program runs, use `vec![value; n]`"),
                        );
                        ARRAY_LEN_UNKNOWN
                    }
                };
                Ty::Array(Box::new(t), n)
            }
            ExprKind::Struct { path, fields, base } => {
                self.struct_lit(path, fields, base.as_deref(), e.span)
            }
            ExprKind::Block { label, block } => match label {
                // A labeled block can `break 'label value`.
                Some(l) => {
                    let break_ty = self.fresh(VarKind::General);
                    self.loops.push(LoopCx {
                        label: Some(l.name.clone()),
                        is_loop: true,
                        break_ty: break_ty.clone(),
                        broke: false,
                    });
                    let t = self.block(block);
                    self.loops.pop();
                    self.coerce(&t, &break_ty, block.span);
                    break_ty
                }
                None => {
                    self.expected = branches.clone();
                    self.block(block)
                }
            },
            ExprKind::Unsafe(b) | ExprKind::Const(b) => self.block(b),
            ExprKind::Async { block, .. } => {
                let saved = std::mem::replace(&mut self.ret, Ty::Unknown);
                self.block(block);
                self.ret = saved;
                Ty::Unknown
            }
            ExprKind::If { cond, then, else_ } => {
                let c = self.expr(cond);
                self.coerce(&c, &Ty::Bool, cond.span);
                if let (Some(expected), Some(else_)) = (&branches, else_) {
                    // Each branch becomes the expected `dyn` pointer.
                    self.expected = Some(expected.clone());
                    let then_ty = self.block(then);
                    let span = then.tail().map_or(then.span, |t| t.span);
                    self.coerce(&then_ty, expected, span);
                    let else_ty = self.expr_expecting(else_, expected);
                    self.coerce(&else_ty, expected, else_.span);
                    return expected.clone();
                }
                let then_ty = self.block(then);
                match else_ {
                    Some(else_) => {
                        let else_ty = self.expr(else_);
                        let span = else_.span;
                        // `if c { add } else { mul }`: a `fn` pointer.
                        if let Some(ptr) = self.fn_lub(&then_ty, &else_ty) {
                            let then_span = then.tail().map_or(then.span, |t| t.span);
                            self.coerce(&then_ty, &ptr, then_span);
                            self.coerce(&else_ty, &ptr, span);
                            return ptr;
                        }
                        // The branch that finishes decides the type.
                        if matches!(self.shallow(&then_ty), Ty::Never) {
                            else_ty
                        } else {
                            self.coerce(&else_ty, &then_ty, span);
                            then_ty
                        }
                    }
                    None => {
                        let span = then.tail().map_or(then.span, |t| t.span);
                        self.coerce(&then_ty, &Ty::Unit, span);
                        Ty::Unit
                    }
                }
            }
            ExprKind::Let { pat, expr } => {
                let t = self.expr(expr);
                self.pat(pat, &t, None);
                Ty::Bool
            }
            ExprKind::Match { scrutinee, arms } => {
                let s = self.expr(scrutinee);
                // Each arm becomes the expected `dyn` pointer, if there is one.
                let result = branches
                    .clone()
                    .unwrap_or_else(|| self.fresh(VarKind::General));
                self.pat_checks.push(exhaustive::PatCheck {
                    span: scrutinee.span,
                    ty: s.clone(),
                    arms: arms
                        .iter()
                        .map(|a| (a.pat.clone(), a.guard.is_some()))
                        .collect(),
                    is_let: false,
                });
                for arm in arms {
                    self.pat(&arm.pat, &s, None);
                    if let Some(g) = &arm.guard {
                        let t = self.expr(g);
                        self.coerce(&t, &Ty::Bool, g.span);
                    }
                    self.expected = branches.clone();
                    let t = self.expr(&arm.body);
                    self.coerce(&t, &result, arm.body.span);
                }
                if arms.is_empty() { Ty::Never } else { result }
            }
            ExprKind::While { label, cond, body } => {
                let c = self.expr(cond);
                self.coerce(&c, &Ty::Bool, cond.span);
                self.in_loop(label.as_ref(), false, |cx| {
                    cx.block(body);
                });
                Ty::Unit
            }
            ExprKind::Loop { label, body } => {
                let (broke, ty) = self.in_loop(label.as_ref(), true, |cx| {
                    cx.block(body);
                });
                if broke { ty } else { Ty::Never }
            }
            ExprKind::For {
                label,
                pat,
                iter,
                body,
            } => {
                let it = self.expr(iter);
                let elem = match self.deep(&it) {
                    // `&mut q` / `q.iter_mut()`: each item borrows its
                    // components; `&q` / `q.iter()` only reads them.
                    Ty::Ref(m, q) if matches!(*q, Ty::Query(_)) => {
                        let Ty::Query(items) = *q else { unreachable!() };
                        let res = self.t.res;
                        let mut refs: Vec<Ty> = items
                            .into_iter()
                            .map(|(im, t)| {
                                if is_entity(&t, res) {
                                    t
                                } else {
                                    Ty::Ref(im && m, Box::new(t))
                                }
                            })
                            .collect();
                        if refs.len() == 1 {
                            refs.remove(0)
                        } else {
                            Ty::Tuple(refs)
                        }
                    }
                    Ty::Range(t) | Ty::Array(t, _) => *t,
                    // `for x in &v` / `&mut v` on a `Vec<T>`: references to
                    // its elements.
                    Ty::Ref(m, t) if matches!(&*t, Ty::Adt(d, a) if self.t.res.def(*d).name == "Vec" && !a.is_empty()) =>
                    {
                        let Ty::Adt(_, a) = *t else { unreachable!() };
                        Ty::Ref(m, Box::new(a[0].clone()))
                    }
                    // `for (k, v) in &map`: the iterator its `iter()` (or
                    // `iter_mut()`) gives, as Rust's `IntoIterator` does.
                    Ty::Ref(m, t)
                        if self.iterator_item(&t).is_none()
                            && let Some(item) = self.loop_item_by_method(
                                &t,
                                if m { "iter_mut" } else { "iter" },
                                iter.span,
                            ) =>
                    {
                        item
                    }
                    Ty::Ref(m, t) => match *t {
                        Ty::Array(e, _) | Ty::Slice(e) => Ty::Ref(m, e),
                        // `for x in &mut counter` where `Counter: Iterator`.
                        inner if m => self.iterator_item(&inner).unwrap_or(Ty::Unknown),
                        _ => Ty::Unknown,
                    },
                    // `for x in counter`: any iterator, or what
                    // `into_iter()` gives.
                    other => self.iterator_item(&other).unwrap_or_else(|| {
                        self.loop_item_by_method(&other, "into_iter", iter.span)
                            .unwrap_or(Ty::Unknown)
                    }),
                };
                self.pat(pat, &elem, None);
                self.in_loop(label.as_ref(), false, |cx| {
                    cx.block(body);
                });
                Ty::Unit
            }
            ExprKind::Break { label, value } => {
                let t = match value {
                    Some(v) => self.expr(v),
                    None => Ty::Unit,
                };
                let target = match label {
                    Some(l) => self
                        .loops
                        .iter()
                        .rposition(|lp| lp.label.as_deref() == Some(l.name.as_str())),
                    None => self
                        .loops
                        .iter()
                        .rposition(|lp| lp.label.is_none() || lp.is_loop),
                };
                if let Some(i) = target {
                    self.loops[i].broke = true;
                    if self.loops[i].is_loop {
                        let break_ty = self.loops[i].break_ty.clone();
                        self.coerce(
                            &t,
                            &break_ty,
                            value.as_ref().map_or(Span::default(), |v| v.span),
                        );
                    }
                }
                Ty::Never
            }
            ExprKind::Continue { .. } => Ty::Never,
            ExprKind::Return(value) => {
                let ret = self.ret.clone();
                let t = match value {
                    Some(v) => self.expr_expecting(v, &ret),
                    None => Ty::Unit,
                };
                self.coerce(&t, &ret, value.as_ref().map_or(Span::default(), |v| v.span));
                Ty::Never
            }
            ExprKind::Closure(c) => self.closure(c, e.span),
            ExprKind::Try(inner) => {
                let t = self.expr(inner);
                self.try_expr(&t, e.span)
            }
            ExprKind::Await(inner) => {
                self.expr(inner);
                Ty::Unknown
            }
            ExprKind::MacroCall(m) => self.macro_call(m),
        }
    }

    /// Runs `body` inside a loop context; returns whether it broke out, and
    /// the type of its `break` values.
    fn in_loop(
        &mut self,
        label: Option<&ast::Lifetime>,
        is_loop: bool,
        body: impl FnOnce(&mut Self),
    ) -> (bool, Ty) {
        let break_ty = self.fresh(VarKind::General);
        self.loops.push(LoopCx {
            label: label.map(|l| l.name.clone()),
            is_loop,
            break_ty: break_ty.clone(),
            broke: false,
        });
        let saved = self.diverges;
        body(self);
        self.diverges = saved;
        let lp = self.loops.pop().expect("pushed above");
        (lp.broke, if lp.broke { lp.break_ty } else { Ty::Unit })
    }

    fn lit(&mut self, lit: &ast::Lit) -> Ty {
        match lit.kind {
            LitKind::Int => INT_NAMES
                .iter()
                .find(|(_, n)| lit.text.ends_with(n))
                .map_or_else(|| self.fresh(VarKind::Int), |(t, _)| Ty::Int(*t)),
            LitKind::Float => {
                if lit.text.ends_with("f32") {
                    Ty::Float(FloatTy::F32)
                } else if lit.text.ends_with("f64") {
                    Ty::Float(FloatTy::F64)
                } else {
                    self.fresh(VarKind::Float)
                }
            }
            LitKind::Bool => Ty::Bool,
            LitKind::Char => Ty::Char,
            LitKind::Byte => Ty::Int(IntTy::U8),
            LitKind::Str => Ty::Ref(false, Box::new(Ty::Str)),
            LitKind::ByteStr => Ty::Unknown,
        }
    }

    /// `T::name` where `T` is a generic parameter: the method `name` of one
    /// of `T`'s trait bounds, and `T`. Records the method's use.
    fn param_assoc_fn(&mut self, path: &ast::Path) -> Option<(DefId, Ty)> {
        let [param, name] = path.segments.as_slice() else {
            return None;
        };
        let g = self.t.res.use_at(param.ident.span.start)?;
        if self.t.res.def(g).kind != DefKind::GenericParam {
            return None;
        }
        let (tr, m) = self
            .t
            .trait_bounds
            .get(&g)?
            .iter()
            .find_map(|tr| Some((*tr, self.t.method(*tr, &name.ident.name)?)))?;
        self.member_refs.push(Reference {
            span: name.ident.span,
            def: m,
        });
        // `S: Sum<Self::Item>`: the trait's arguments for this call.
        self.explicit_trait_args = self
            .t
            .bound_args
            .get(&(g, tr))
            .map(|ts| ts.iter().map(|t| self.lower(t)).collect())
            .unwrap_or_default();
        Some((m, Ty::Param(g)))
    }

    /// A function named as a value (not called): its type, with fresh
    /// variables for its generic arguments, which its uses decide.
    fn fn_item_value(&mut self, def: DefId) -> Ty {
        let generics = self
            .t
            .signature(def)
            .map(|(_, _, _, g)| g)
            .unwrap_or_default();
        let map = self.instantiate(&generics);
        Ty::FnDef(def, generics.iter().map(|g| map[g].clone()).collect())
    }

    fn path_value(&mut self, path: &ast::Path) -> Ty {
        // `u8::MAX`, `i32::MIN`: the type's limits.
        if let [ty, name] = path.segments.as_slice()
            && matches!(name.ident.name.as_str(), "MAX" | "MIN")
            && let Some(int) = IntTy::from_name(&ty.ident.name)
        {
            return Ty::Int(int);
        }
        let Some(def) = self.t.path_def(path) else {
            return Ty::Unknown;
        };
        let d = self.t.res.def(def);
        match d.kind {
            DefKind::Local | DefKind::Param => {
                self.locals.get(&def).cloned().unwrap_or(Ty::Unknown)
            }
            DefKind::Const | DefKind::Static | DefKind::AssocConst => match self.t.consts.get(&def)
            {
                Some((ty, self_ty)) => self.t.lower(ty, self_ty, &HashSet::default()),
                None => Ty::Unknown,
            },
            DefKind::Function | DefKind::Method => Ty::FnDef(def, Vec::new()),
            DefKind::Struct | DefKind::Variant => match self.t.adts.get(&def).map(|a| &a.fields) {
                Some(Fields::Tuple(_)) => Ty::FnDef(def, Vec::new()),
                Some(_) => {
                    let Some((owner, _)) = self.instantiate_owner(def, None) else {
                        return Ty::Unknown;
                    };
                    // `None::<u8>` (or `Option::<u8>::None`): the type
                    // arguments written.
                    let written = path.segments.iter().rev().find_map(|s| match &s.args {
                        Some(ast::GenericArgs::AngleBracketed { args, .. }) => Some(args),
                        _ => None,
                    });
                    if let (Some(written), Ty::Adt(_, targs)) = (written, &owner) {
                        let tys: Vec<Ty> = written
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(self.lower(t)),
                                _ => None,
                            })
                            .collect();
                        for (t, w) in targs.clone().iter().zip(&tys) {
                            self.unify(t, w);
                        }
                    }
                    owner
                }
                None => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// `value?`: the success value of an `Option` or `Result`. The function
    /// must return the same kind, with the same error type (there's no
    /// `From` conversion yet).
    fn try_expr(&mut self, value: &Ty, span: Span) -> Ty {
        let value = self.deep(value);
        let Ty::Adt(d, args) = &value else {
            return Ty::Unknown;
        };
        let name = self.t.res.def(*d).name.as_str();
        if !matches!(name, "Option" | "Result") || args.is_empty() {
            return Ty::Unknown;
        }
        let ret = self.deep(&self.ret.clone());
        match &ret {
            Ty::Adt(r, rargs) if r == d => {
                // `Result<_, E>`: the same error type, or one the function's
                // error type has a `From` for (`?` converts it).
                if let (Some(e1), Some(e2)) = (args.get(1), rargs.get(1)) {
                    let (e1, e2) = (self.deep(e1), self.deep(e2));
                    // (An error type still being worked out, like `parse()`'s
                    // `F::Err`, is decided later; a plain unknown is this
                    // function's.)
                    if !matches!(e1, Ty::Infer(_)) && e2.is_known() && e1 != e2 {
                        self.try_checks.push((span, e1, e2));
                    } else if !self.unify(&e2, &e1) {
                        self.mismatch(&e2, &e1, span);
                    }
                }
            }
            Ty::Unknown | Ty::Infer(_) => {}
            _ => {
                let what = self.describe(&ret);
                self.diagnostics.push(
                    Diagnostic::error(
                        format!("`?` can only be used in a function that returns `{name}`; this one returns `{what}`"),
                        span,
                    )
                    .with_code("try_in_wrong_function"),
                );
            }
        }
        args[0].clone()
    }

    /// The items of `ty` if it's an iterator: its `Iterator::Item`, for a
    /// type implementing the prelude's `Iterator` or a parameter bounded by
    /// it.
    fn iterator_item(&self, ty: &Ty) -> Option<Ty> {
        let tr = self.t.iterator_trait()?;
        let decl = self.t.trait_assoc(tr, "Item")?;
        let implements = match ty {
            Ty::Adt(d, _) => self
                .t
                .res
                .impls
                .iter()
                .any(|i| i.self_ty == Some(*d) && i.trait_ == Some(tr)),
            Ty::Param(g) => self.t.trait_bounds.get(g).is_some_and(|b| b.contains(&tr)),
            _ => false,
        };
        // `deep`, not `finalize`: `for i in 0..n` keeps `i`'s integer type
        // open, for later uses (`v[i]`: `usize`) to decide, as in Rust.
        implements.then(|| self.deep(&Ty::Assoc(Box::new(ty.clone()), decl)))
    }

    /// Checks a call. `receiver` is the receiver's type for method calls.
    fn call(&mut self, def: DefId, args: &[ast::Expr], receiver: Option<&Ty>, span: Span) -> Ty {
        // Explicit type arguments (`f::<T>`), and `Self` for `T::f(..)`,
        // are for this call only.
        let explicit = std::mem::take(&mut self.explicit_type_args);
        let explicit_self = self.explicit_self.take();
        let explicit_trait_args = std::mem::take(&mut self.explicit_trait_args);
        let raw_params = self.t.signature(def).map(|s| s.0).unwrap_or_default();
        let is_method = receiver.is_some();
        let Some((params, ret, has_self, generics)) = self.t.signature(def) else {
            for a in args {
                self.expr(a);
            }
            return Ty::Unknown;
        };
        // Each call has its own type arguments; `f::<T>` gives the last ones.
        let map = self.instantiate(&generics);
        if let (Some(st), Some(first)) = (explicit_self, generics.first())
            && self.t.res.def(*first).kind == DefKind::Trait
        {
            let v = map[first].clone();
            self.unify(&v, &st);
            // Then the trait's own parameters.
            for (g, t) in generics[1..].iter().zip(&explicit_trait_args) {
                let v = map[g].clone();
                self.unify(&v, t);
            }
        }
        // The function's own parameters, in order (after the impl's).
        let own_count = self
            .t
            .fns
            .get(&def)
            .map_or(generics.len(), |i| self.t.generics(&i.sig.generics).len());
        // `it.collect::<Vec<_>>()`: the prelude's `collect` has no type
        // parameter of its own (it makes a `Vec`); the turbofish names that.
        let names_result = own_count == 0
            && explicit.len() == 1
            && self.t.res.def(def).name == "collect"
            && self.t.res.def(def).parent == self.t.iterator_trait();
        if explicit.len() <= own_count {
            let own = &generics[generics.len() - own_count..];
            for (g, t) in own.iter().zip(&explicit) {
                let v = map[g].clone();
                self.unify(&v, t);
            }
        }
        if !generics.is_empty() {
            let args = generics.iter().map(|g| map[g].clone()).collect();
            self.call_type_args.push((span, args));
        }
        let d = self.t.res.def(def);
        if let (Some(parent), Some(r)) = (d.parent, generics.last())
            && self.t.res.def(parent).name == "App"
            && matches!(d.name.as_str(), "init_resource" | "insert_resource")
        {
            let at = args.first().map_or(span, |a| a.span);
            let init = d.name == "init_resource";
            self.resource_checks.push((at, map[r].clone(), init));
        }
        let params: Vec<Ty> = params.iter().map(|p| p.subst(&map)).collect();
        let ret = ret.subst(&map);
        if names_result {
            self.unify(&ret, &explicit[0]);
        }
        // A method call's receiver is the `self` argument; matching it
        // decides the impl's type arguments (`Wrapper<i32>`).
        if let (Some(recv), true) = (receiver, has_self) {
            let recv = self.deep(recv).strip_refs().clone();
            let self_param = params[0].strip_refs().clone();
            self.unify(&self_param, &recv);
        }
        let params = if is_method && has_self {
            &params[1..]
        } else {
            &params[..]
        };
        if params.len() != args.len() {
            let n = params.len();
            self.diagnostics.push(
                Diagnostic::error(
                    format!(
                        "this {} takes {n} argument{} but {} {} supplied",
                        if is_method { "method" } else { "function" },
                        if n == 1 { "" } else { "s" },
                        args.len(),
                        if args.len() == 1 { "was" } else { "were" }
                    ),
                    span,
                )
                .with_code("wrong_argument_count"),
            );
        }
        // Parameters whose type is a generic with an `Fn` bound: a closure
        // argument gets the bound's signature.
        let skip = usize::from(is_method && has_self);
        let bound_of = |cx: &mut Self, i: usize| -> Option<(Vec<Ty>, Ty)> {
            let Ty::Param(g) = raw_params.get(i + skip)? else {
                return None;
            };
            let (inputs, output) = cx.t.fn_bounds.get(g)?.clone();
            let info = cx.t.fns.get(&def)?;
            let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
            let self_ty = info.self_ty.clone();
            let params = inputs
                .iter()
                .map(|t| cx.t.lower(t, &self_ty, &allowed).subst(&map))
                .collect();
            let ret = output
                .as_ref()
                .map_or(Ty::Unit, |t| cx.t.lower(t, &self_ty, &allowed).subst(&map));
            Some((params, ret))
        };
        for (i, arg) in args.iter().enumerate() {
            let bound = bound_of(self, i);
            // Only a closure written right there takes the expected
            // signature, not one nested inside the argument.
            if matches!(arg.kind, ExprKind::Closure(_)) {
                self.expected_closure = bound.clone();
            }
            if let Some(p) = params.get(i) {
                self.expected = Some(p.clone());
            }
            let t = self.expr(arg);
            self.expected_closure = None;
            if let Some(p) = params.get(i) {
                self.coerce(&t, p, arg.span);
            }
            // The closure's signature decides the bound's types (`U` in
            // `map<U, F: FnOnce(T) -> U>`).
            if let (Some((bparams, bret)), Ty::Closure(id, _)) = (&bound, self.deep(&t))
                && let Some(info) = self.closures.get(&id).cloned()
            {
                for (a, b) in info.params.iter().zip(bparams) {
                    self.unify(a, b);
                }
                self.unify(&info.ret, bret);
            }
            // So does a function's, or a function pointer's: `map(i32::abs)`.
            if let Some((bparams, bret)) = &bound {
                let f = self.deep(&t);
                let sig = match &f {
                    Ty::FnPtr(ps, r) => Some((ps.clone(), (**r).clone())),
                    Ty::FnDef(..) => self.fn_like_signature(&f),
                    _ => None,
                };
                if let Some((fparams, fret)) = sig {
                    self.fn_bound(&f, &fparams, &fret, bparams, bret, arg.span);
                }
            }
        }
        self.infer_from_impls(def, &generics, &map);
        if generics
            .iter()
            .any(|g| !self.bounds_for(def, *g).is_empty())
        {
            self.bounded_calls.push(BoundedCall {
                def,
                generics: generics.clone(),
                map: map.clone(),
                span,
            });
        }
        self.check_trait_bounds(def, &generics, &map, span);
        self.check_self_bounds(def, &generics, &map, span);
        ret
    }

    /// The prelude's `HashMap`.
    fn is_hash_map(&self, d: DefId) -> bool {
        let def = self.t.res.def(d);
        def.name == "HashMap" && def.kind == DefKind::Struct
    }

    /// `map[&key] = value`, which Rust refuses: a map's `Index` gives
    /// only a shared reference.
    fn map_index_write(&mut self, lhs: &ast::Expr) {
        let ExprKind::Index { expr, .. } = &lhs.kind else {
            return;
        };
        let found = self
            .expr_types
            .iter()
            .rev()
            .find(|(sp, _)| *sp == expr.span);
        let Some(base) = found.map(|(_, t)| t.clone()) else {
            return;
        };
        let base = self.deep(&base);
        if let Ty::Adt(d, _) = base.strip_refs()
            && self.is_hash_map(*d)
        {
            let shown = base.strip_refs().display(self.t.res);
            self.diagnostics.push(
                Diagnostic::error(
                    format!("cannot assign to data in an index of `{shown}`"),
                    lhs.span,
                )
                .with_code("E0594")
                .with_help("use `insert`, or change the value through `get_mut`"),
            );
        }
    }

    /// A method's `where Self: Trait`, for the type it's called on: `rev()`
    /// on an iterator that can't give values from the back.
    fn check_self_bounds(
        &mut self,
        def: DefId,
        generics: &[DefId],
        map: &HashMap<DefId, Ty>,
        span: Span,
    ) {
        let Some(traits) = self.t.self_bounds.get(&def).cloned() else {
            return;
        };
        let Some(Ty::Adt(d, _)) = generics
            .first()
            .filter(|g| self.t.res.def(**g).kind == DefKind::Trait)
            .and_then(|g| map.get(g))
            .map(|t| self.deep(t))
        else {
            return;
        };
        for tr in traits {
            let implemented = self
                .t
                .res
                .impls
                .iter()
                .any(|i| i.self_ty == Some(d) && i.trait_ == Some(tr));
            if !implemented {
                let res = self.t.res;
                let (ty, trait_name) = (&res.def(d).name, &res.def(tr).name);
                let name = &res.def(def).name;
                self.diagnostics.push(
                    Diagnostic::error(
                        format!("the trait `{trait_name}` isn't implemented for `{ty}`"),
                        span,
                    )
                    .with_code("E0277")
                    .with_note(format!("`{name}` needs `{trait_name}`")),
                );
            }
        }
    }

    /// A type argument with unsolved parts and a bound only one impl fits:
    /// the impl decides them, as in Rust. `collect::<Vec<_>>()` on `&i32`s
    /// is a `Vec<&i32>`, from `impl<T> FromIterator<T> for Vec<T>`.
    fn infer_from_impls(&mut self, def: DefId, generics: &[DefId], map: &HashMap<DefId, Ty>) {
        let Some(info) = self.t.fns.get(&def) else {
            return;
        };
        let (self_ty, allowed): (Ty, HashSet<DefId>) = (
            info.self_ty.clone(),
            info.generics.iter().copied().collect(),
        );
        for g in generics {
            let ty = self.deep(&map[g]);
            let traits = self.bounds_for(def, *g);
            for tr in traits {
                let bound_args: Vec<Ty> = self
                    .t
                    .bound_args
                    .get(&(*g, tr))
                    .map(|ts| {
                        ts.iter()
                            .map(|t| self.t.lower(t, &self_ty, &allowed).subst(map))
                            .collect()
                    })
                    .unwrap_or_default();
                self.infer_impl(&ty, tr, &bound_args, 0);
            }
        }
    }

    /// [`infer_from_impls`](Self::infer_from_impls) for `ty: tr<bound_args>`;
    /// then the same for the impl's own bounds, so `Option<Vec<_>>` from
    /// `Option<i32>`s finds `Vec<i32>`.
    fn infer_impl(&mut self, ty: &Ty, tr: DefId, bound_args: &[Ty], depth: u32) {
        let ty = self.deep(ty);
        let Ty::Adt(head, _) = &ty else {
            return;
        };
        let fits: Vec<TraitImpl> = self
            .t
            .trait_impls
            .iter()
            .filter(|i| i.trait_ == tr && matches!(&i.self_ty, Ty::Adt(d, _) if d == head))
            .cloned()
            .collect();
        let [imp] = fits.as_slice() else {
            return;
        };
        // Something left to decide, on either side.
        let mut unsolved = false;
        for t in std::iter::once(&ty).chain(bound_args) {
            let t = self.deep(t);
            self.walk_ty(&t, &mut |t| unsolved |= matches!(t, Ty::Infer(_)));
        }
        if !unsolved || depth > 4 {
            return;
        }
        let fresh = self.instantiate(&imp.generics);
        let imp_self = imp.self_ty.subst(&fresh);
        self.unify(&imp_self, &ty);
        for (a, b) in imp.trait_args.iter().zip(bound_args) {
            let a = a.subst(&fresh);
            let b = self.deep(b);
            self.unify(&a, &b);
        }
        let allowed: HashSet<DefId> = imp.generics.iter().copied().collect();
        for g in &imp.generics {
            for inner in self.t.trait_bounds.get(g).cloned().unwrap_or_default() {
                let args: Vec<Ty> = self
                    .t
                    .bound_args
                    .get(&(*g, inner))
                    .map(|ts| {
                        ts.iter()
                            .map(|t| self.t.lower(t, &imp.self_ty, &allowed).subst(&fresh))
                            .collect()
                    })
                    .unwrap_or_default();
                self.infer_impl(&fresh[g], inner, &args, depth + 1);
            }
        }
    }

    /// A function passed where an `Fn(bparams) -> bret` is expected: its
    /// signature has to be the bound's.
    fn fn_bound(
        &mut self,
        f: &Ty,
        fparams: &[Ty],
        fret: &Ty,
        bparams: &[Ty],
        bret: &Ty,
        span: Span,
    ) {
        if fparams.len() != bparams.len() {
            let plural = |n: usize| if n == 1 { "" } else { "s" };
            self.diagnostics.push(
                Diagnostic::error(
                    format!(
                        "function is expected to take {} argument{}, but it takes {} argument{}",
                        bparams.len(),
                        plural(bparams.len()),
                        fparams.len(),
                        plural(fparams.len()),
                    ),
                    span,
                )
                .with_code("E0593"),
            );
            return;
        }
        let params_ok = fparams.iter().zip(bparams).all(|(a, b)| self.unify(a, b));
        // A wrong parameter is the error; its return type would only add
        // a confusing second one.
        let ret_ok = params_ok && self.unify(fret, bret);
        if !ret_ok {
            let show = |cx: &Self, ps: &[Ty]| {
                ps.iter()
                    .map(|t| cx.describe(t))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let name = match f {
                Ty::FnDef(d, _) => format!("`{}`", self.t.res.def(*d).name),
                _ => "the function".to_owned(),
            };
            self.diagnostics.push(
                Diagnostic::error("type mismatch in function arguments", span)
                    .with_code("E0631")
                    .with_help(format!(
                        "expected a function taking `({})`, but {name} takes `({})`",
                        show(self, bparams),
                        show(self, fparams),
                    )),
            );
        }
    }

    /// Reports type arguments that don't implement a bound's trait. Only
    /// the file's own types are checked (others may have impls elsewhere).
    /// Whether calling `def` needs `g: tr`: not when it's another method's
    /// `where` bound on the impl's parameter.
    fn bound_applies(&self, def: DefId, g: DefId, tr: DefId) -> bool {
        self.t.own_bounds.contains(&(g, tr))
            || self
                .t
                .method_where
                .get(&(g, tr))
                .is_none_or(|ms| ms.contains(&def))
    }

    /// The bounds calling `def` needs on `g`.
    fn bounds_for(&self, def: DefId, g: DefId) -> Vec<DefId> {
        self.t
            .trait_bounds
            .get(&g)
            .into_iter()
            .flatten()
            .copied()
            .filter(|tr| self.bound_applies(def, g, *tr))
            .collect()
    }

    fn check_trait_bounds(
        &mut self,
        def: DefId,
        generics: &[DefId],
        map: &HashMap<DefId, Ty>,
        span: Span,
    ) {
        // `I: Iterator<Item = i32>`: the type's `Item` must be `i32`.
        let fixed: Vec<((DefId, DefId), ast::Ty)> = self
            .t
            .assoc_bounds
            .iter()
            .filter(|((g, _), _)| generics.contains(g))
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        for ((g, decl), bound) in fixed {
            let ty = self.deep(&map[&g]);
            if matches!(ty, Ty::Param(_) | Ty::Infer(_) | Ty::Unknown) {
                continue;
            }
            let actual = self.t.normalize(&Ty::Assoc(Box::new(ty.clone()), decl));
            if matches!(actual, Ty::Assoc(..)) {
                continue;
            }
            // `Self` in a trait method's bound is the trait's parameter.
            let self_ty = generics
                .first()
                .filter(|d| self.t.res.def(**d).kind == DefKind::Trait)
                .map_or(Ty::Unknown, |d| Ty::Param(*d));
            let expected = self
                .t
                .lower(&bound, &self_ty, &self.t.all_generics)
                .subst(map);
            let expected = self.deep(&expected);
            if !expected.is_known() {
                continue;
            }
            if !self.unify(&actual, &expected) {
                let res = self.t.res;
                self.diagnostics.push(
                    Diagnostic::error(
                        format!(
                            "type mismatch resolving `{}::{} == {}`: it's `{}`",
                            ty.display(res),
                            res.def(decl).name,
                            self.deep(&expected).display(res),
                            actual.display(res)
                        ),
                        span,
                    )
                    .with_code("E0271"),
                );
            }
        }
        for g in generics {
            let Some(traits) = self.t.trait_bounds.get(g).cloned() else {
                continue;
            };
            let ty = self.deep(&map[g]);
            let Ty::Adt(d, _) = ty else {
                continue;
            };
            for tr in traits {
                // Another method's `where` bound on the impl's parameter.
                if !self.bound_applies(def, *g, tr) {
                    continue;
                }
                // `T: fmt::Debug` (`Display`): what `{:?}` (`{}`) prints, the
                // prelude's types included, though their `fmt` is built in.
                let fmt_kind = if Some(tr) == self.t.debug_def {
                    Some(format::Kind::Debug)
                } else if Some(tr) == self.t.display_def {
                    Some(format::Kind::Display)
                } else {
                    None
                };
                let implemented = match fmt_kind {
                    // (Unsolved parts, an integer literal's type, as they'll
                    // be settled.)
                    Some(kind) => self.t.printable(&self.finalize(&ty), kind).is_ok(),
                    None => self
                        .t
                        .res
                        .impls
                        .iter()
                        .any(|i| i.self_ty == Some(d) && i.trait_ == Some(tr)),
                };
                if !implemented {
                    let ty = self.t.res.def(d).name.clone();
                    let trait_name = self.t.res.def(tr).name.clone();
                    self.diagnostics.push(
                        Diagnostic::error(
                            format!("the trait `{trait_name}` isn't implemented for `{ty}`"),
                            span,
                        )
                        .with_code("trait_not_implemented")
                        .with_help(format!("add `impl {trait_name} for {ty} {{ ... }}`")),
                    );
                }
            }
        }
    }

    /// A call of a closure or `Fn`-bounded value with this signature.
    fn call_with(&mut self, params: &[Ty], ret: Ty, args: &[ast::Expr], span: Span) -> Ty {
        if params.len() != args.len() {
            let n = params.len();
            self.diagnostics.push(
                Diagnostic::error(
                    format!(
                        "this closure takes {n} argument{} but {} {} supplied",
                        if n == 1 { "" } else { "s" },
                        args.len(),
                        if args.len() == 1 { "was" } else { "were" }
                    ),
                    span,
                )
                .with_code("wrong_argument_count"),
            );
        }
        for (i, arg) in args.iter().enumerate() {
            let t = self.expr(arg);
            if let Some(p) = params.get(i) {
                self.coerce(&t, p, arg.span);
            }
        }
        ret
    }

    /// A closure expression: its own type, with the signature its
    /// parameters, body and the expected `Fn` bound give it.
    fn closure(&mut self, c: &ast::Closure, span: Span) -> Ty {
        let id = span.start;
        let expected = self.expected_closure.take();
        let mut params = Vec::new();
        for (i, p) in c.params.iter().enumerate() {
            let ty = match (&p.ty, &expected) {
                (Some(t), _) => self.lower(t),
                (None, Some((ps, _))) if i < ps.len() => ps[i].clone(),
                _ => self.fresh(VarKind::General),
            };
            // `|(a, b)|` on a `Zip`'s items: resolve `Item` before
            // matching its parts.
            let ty = match self.shallow(&ty) {
                Ty::Assoc(..) => self.deep(&ty),
                _ => ty,
            };
            self.pat(&p.pat, &ty, None);
            params.push(ty);
        }
        let ret = match (&c.ret, &expected) {
            (Some(t), _) => self.lower(t),
            (None, Some((_, r))) => r.clone(),
            _ => self.fresh(VarKind::General),
        };
        // Recorded before the body, so a recursive use sees the signature.
        self.closures.insert(
            id,
            ClosureInfo {
                generics: self.closure_generics(),
                params: params.clone(),
                ret: ret.clone(),
                captures: Vec::new(),
            },
        );
        // `return` and `break` inside belong to the closure.
        let saved_ret = std::mem::replace(&mut self.ret, ret.clone());
        let saved_loops = std::mem::take(&mut self.loops);
        let body = self.expr(&c.body);
        self.coerce(&body, &ret, c.body.span);
        self.ret = saved_ret;
        self.loops = saved_loops;
        // Captures: variables used inside that are declared outside.
        let mut finder = Captures {
            t: self.t,
            span,
            found: Vec::new(),
            changed: HashSet::default(),
        };
        finder.visit_expr(&c.body);
        let captures = finder
            .found
            .iter()
            .map(|&def| Capture {
                def,
                ty: self.locals.get(&def).cloned().unwrap_or(Ty::Unknown),
                mode: if c.is_move {
                    CaptureMode::Value
                } else if finder.changed.contains(&def) {
                    CaptureMode::Mut
                } else {
                    CaptureMode::Ref
                },
            })
            .collect();
        if let Some(info) = self.closures.get_mut(&id) {
            info.captures = captures;
        }
        Ty::Closure(
            id,
            self.closure_generics().into_iter().map(Ty::Param).collect(),
        )
    }

    /// The generic parameters a closure here can use, in a fixed order.
    fn closure_generics(&self) -> Vec<DefId> {
        let mut generics: Vec<DefId> = self.allowed.iter().copied().collect();
        generics.sort();
        generics
    }

    fn field(&mut self, base: &Ty, name: &ast::Ident) -> Ty {
        match base {
            Ty::Tuple(ts) => name
                .name
                .parse::<usize>()
                .ok()
                .and_then(|i| ts.get(i).cloned())
                .unwrap_or(Ty::Unknown),
            Ty::Adt(d, args) => match self.t.field(*d, &name.name) {
                Some((def, ty)) => {
                    let generics = self
                        .t
                        .adts
                        .get(d)
                        .map(|a| a.generics.clone())
                        .unwrap_or_default();
                    let map: HashMap<DefId, Ty> =
                        generics.into_iter().zip(args.iter().cloned()).collect();
                    let ty = ty.subst(&map);
                    if let Some(def) = def {
                        self.member_refs.push(Reference {
                            span: name.span,
                            def,
                        });
                    }
                    ty
                }
                None => {
                    if let Some(Fields::Named(fields)) = self.t.adts.get(d).map(|a| &a.fields) {
                        let names: Vec<String> = fields.iter().map(|(n, ..)| n.clone()).collect();
                        let ty_name = self.t.res.def(*d).name.clone();
                        let mut diag = Diagnostic::error(
                            format!("no field `{}` on type `{ty_name}`", name.name),
                            name.span,
                        )
                        .with_code("unknown_field");
                        if let Some(similar) = crate::resolve::similar_name(&name.name, &names) {
                            diag = diag
                                .with_help(format!(
                                    "a field with a similar name exists: `{similar}`"
                                ))
                                .with_fix(format!("Replace with `{similar}`"), name.span, similar);
                        }
                        self.diagnostics.push(diag);
                    }
                    Ty::Unknown
                }
            },
            _ => Ty::Unknown,
        }
    }

    fn struct_lit(
        &mut self,
        path: &ast::Path,
        fields: &[ast::FieldInit],
        base: Option<&ast::Expr>,
        span: Span,
    ) -> Ty {
        let info = self
            .t
            .path_def(path)
            .and_then(|d| self.t.adts.get(&d).map(|a| (d, a.clone())));
        let Some((def, info)) = info else {
            for f in fields {
                if let Some(v) = &f.value {
                    self.expr(v);
                }
            }
            if let Some(b) = base {
                self.expr(b);
            }
            return Ty::Unknown;
        };
        let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
        let (owner, map) = self
            .instantiate_owner(def, None)
            .unwrap_or((info.owner.clone(), HashMap::default()));
        let declared: Vec<(String, Ty)> = match &info.fields {
            Fields::Named(fs) => fs
                .iter()
                .map(|(n, _, t)| {
                    (
                        n.clone(),
                        self.t.lower(t, &info.owner, &allowed).subst(&map),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        let type_name = self.t.res.def(def).name.clone();
        let mut given = HashSet::default();
        for f in fields {
            let value_ty = match &f.value {
                Some(v) => self.expr(v),
                // Shorthand `Point { x }`: the variable `x`.
                None => match self.t.res.def_at(f.name.span.start) {
                    Some(d)
                        if matches!(self.t.res.def(d).kind, DefKind::Local | DefKind::Param) =>
                    {
                        self.locals.get(&d).cloned().unwrap_or(Ty::Unknown)
                    }
                    _ => Ty::Unknown,
                },
            };
            given.insert(f.name.name.clone());
            match declared.iter().find(|(n, _)| *n == f.name.name) {
                Some((_, ty)) => {
                    let ty = ty.clone();
                    self.coerce(
                        &value_ty,
                        &ty,
                        f.value.as_ref().map_or(f.name.span, |v| v.span),
                    );
                }
                None if matches!(info.fields, Fields::Named(_)) => {
                    let names: Vec<String> = declared.iter().map(|(n, _)| n.clone()).collect();
                    let mut diag = Diagnostic::error(
                        format!("`{type_name}` has no field named `{}`", f.name.name),
                        f.name.span,
                    )
                    .with_code("unknown_field");
                    if let Some(similar) = crate::resolve::similar_name(&f.name.name, &names) {
                        diag = diag
                            .with_help(format!("a field with a similar name exists: `{similar}`"))
                            .with_fix(format!("Replace with `{similar}`"), f.name.span, similar);
                    }
                    self.diagnostics.push(diag);
                }
                None => {}
            }
        }
        match base {
            Some(b) => {
                let t = self.expr(b);
                self.coerce(&t, &owner, b.span);
            }
            None => {
                let missing: Vec<String> = declared
                    .iter()
                    .filter(|(n, _)| !given.contains(n))
                    .map(|(n, _)| format!("`{n}`"))
                    .collect();
                if !missing.is_empty() {
                    let list = match missing.as_slice() {
                        [one] => format!("field {one}"),
                        [init @ .., last] => format!("fields {} and {last}", init.join(", ")),
                        [] => unreachable!(),
                    };
                    // `name: todo!()` for each, after the last field written.
                    let filled: Vec<String> = declared
                        .iter()
                        .filter(|(n, _)| !given.contains(n))
                        .map(|(n, _)| format!("{n}: todo!()"))
                        .collect();
                    let (at, text) = match fields.last() {
                        Some(f) => (f.span.end, format!(", {}", filled.join(", "))),
                        None => (
                            span.end.saturating_sub(1),
                            format!(" {} ", filled.join(", ")),
                        ),
                    };
                    self.diagnostics.push(
                        Diagnostic::error(
                            format!("missing {list} in initializer of `{type_name}`"),
                            span,
                        )
                        .with_code("missing_fields")
                        .with_fix(
                            "Add the missing fields",
                            Span::new(at, at),
                            text,
                        ),
                    );
                }
            }
        }
        owner
    }

    fn binary(&mut self, op: BinaryOp, lhs: &ast::Expr, rhs: &ast::Expr, span: Span) -> Ty {
        let l = self.expr(lhs);
        let r = self.expr(rhs);
        match op {
            BinaryOp::And | BinaryOp::Or => {
                self.coerce(&l, &Ty::Bool, lhs.span);
                self.coerce(&r, &Ty::Bool, rhs.span);
                Ty::Bool
            }
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge => {
                // `s == &[1, 2]`: the array (or `Vec`) as a slice.
                for (a, b, side) in [(&l, &r, rhs), (&r, &l, lhs)] {
                    let (a, b) = (self.shallow(a), self.shallow(b));
                    if let (Ty::Ref(_, ai), Ty::Ref(..)) = (&a, &b)
                        && let Ty::Slice(elem) = self.shallow(ai)
                        && matches!(self.shallow(b.strip_refs()), Ty::Array(..) | Ty::Adt(..))
                        && matches!(b, Ty::Ref(_, ref bi) if !matches!(**bi, Ty::Ref(..)))
                    {
                        let want = Ty::Ref(false, Box::new(Ty::Slice(elem)));
                        self.coerce(&b, &want, side.span);
                    }
                }
                let (l, r) = (
                    self.shallow(&l).strip_refs().clone(),
                    self.shallow(&r).strip_refs().clone(),
                );
                let r = if let (Ty::Slice(_), Ty::Array(t, _)) = (&l, &r) {
                    Ty::Slice(t.clone())
                } else {
                    r
                };
                let l = if let (Ty::Array(t, _), Ty::Slice(_)) = (&l, &r) {
                    Ty::Slice(t.clone())
                } else {
                    l
                };
                // `name == "bob"`: a `String` compares with text.
                if self.is_text_pair(&l, &r) {
                    self.compare_checks.push((span, Ty::Str, op));
                    return Ty::Bool;
                }
                if !self.unify(&l, &r) {
                    self.mismatch(&l, &r, rhs.span);
                }
                self.compare_checks.push((span, l, op));
                Ty::Bool
            }
            _ if self.has_operator_impls(&l, &r) => {
                let name = operator_name(op).unwrap_or("");
                self.operator(name, op.symbol(), &[(l, lhs.span), (r, rhs.span)], span)
            }
            BinaryOp::Shl | BinaryOp::Shr => self.shallow(&l).strip_refs().clone(),
            _ => {
                // Arithmetic and bit operators: both sides the same numeric
                // type (Rust also allows references to numbers).
                let (l, r) = (
                    self.shallow(&l).strip_refs().clone(),
                    self.shallow(&r).strip_refs().clone(),
                );
                if !self.unify(&l, &r) {
                    self.mismatch(&l, &r, span);
                    return Ty::Unknown;
                }
                match self.shallow(&l) {
                    Ty::Unknown => r,
                    l => l,
                }
            }
        }
    }

    // ---- Patterns ------------------------------------------------------------

    /// Binds the variables in `pat`, matched against a value of `expected`.
    /// `by_ref` is set once matching goes through a reference (Rust's
    /// default binding modes): the variables then hold references.
    fn pat(&mut self, pat: &ast::Pat, expected: &Ty, by_ref: Option<bool>) {
        // Structural patterns look through references.
        let mut expected = self.shallow(expected);
        let mut by_ref = by_ref;
        if !matches!(
            pat.kind,
            PatKind::Ident { .. } | PatKind::Wild | PatKind::Ref { .. } | PatKind::Rest
        ) {
            while let Ty::Ref(m, inner) = expected {
                by_ref = Some(by_ref.map_or(m, |b| b && m));
                expected = self.shallow(&inner);
            }
        }
        match &pat.kind {
            PatKind::Wild | PatKind::Rest | PatKind::MacroCall(_) => {}
            PatKind::Ident {
                name,
                sub,
                by_ref: explicit_ref,
                mutability,
            } => {
                if let Some(def) = self.t.named(name)
                    && matches!(self.t.res.def(def).kind, DefKind::Local | DefKind::Param)
                {
                    // `ref x` and `ref mut x` borrow what they match, as in
                    // Rust; otherwise the default binding mode decides.
                    let ty = if *explicit_ref {
                        Ty::Ref(
                            *mutability == ast::Mutability::Mut,
                            Box::new(expected.clone()),
                        )
                    } else {
                        match by_ref {
                            Some(m) => Ty::Ref(m, Box::new(expected.clone())),
                            None => expected.clone(),
                        }
                    };
                    self.locals.insert(def, ty);
                }
                if let Some(s) = sub {
                    self.pat(s, &expected, by_ref);
                }
            }
            PatKind::Ref { pat, .. } => {
                let inner = match expected {
                    Ty::Ref(_, t) => *t,
                    _ => Ty::Unknown,
                };
                self.pat(pat, &inner, None);
            }
            PatKind::Paren(p) => self.pat(p, &expected, by_ref),
            PatKind::Or(ps) => {
                for p in ps {
                    self.pat(p, &expected, by_ref);
                }
            }
            PatKind::Tuple(ps) => {
                let tys = match &expected {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => Vec::new(),
                };
                self.sequence(ps, &tys, by_ref);
            }
            PatKind::Slice(ps) => {
                let elem = match &expected {
                    Ty::Array(t, _) | Ty::Slice(t) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                for p in ps {
                    // `rest @ ..` on a slice: the elements between, as a slice.
                    let rest = matches!(&p.kind, PatKind::Ident { sub: Some(s), .. } if matches!(s.kind, PatKind::Rest));
                    if rest && matches!(expected, Ty::Slice(_)) {
                        self.pat(p, &Ty::Slice(Box::new(elem.clone())), by_ref);
                    } else {
                        self.pat(p, &elem, by_ref);
                    }
                }
            }
            PatKind::TupleStruct { path, elems } => {
                let def = self.t.path_def(path);
                let tys = match def.and_then(|d| self.t.signature(d).map(|s| (d, s))) {
                    Some((d, (params, ..))) => {
                        let map = self
                            .instantiate_owner(d, Some(&expected))
                            .map(|(_, m)| m)
                            .unwrap_or_default();
                        params.iter().map(|p| p.subst(&map)).collect()
                    }
                    None => Vec::new(),
                };
                self.sequence(elems, &tys, by_ref);
            }
            PatKind::Struct { path, fields, .. } => {
                let owner = self.t.path_def(path);
                let map = owner
                    .and_then(|d| self.instantiate_owner(d, Some(&expected)))
                    .map(|(_, m)| m)
                    .unwrap_or_default();
                for f in fields {
                    let ty = owner
                        .and_then(|d| self.t.field(d, &f.name.name))
                        .map_or(Ty::Unknown, |(_, t)| t.subst(&map));
                    match &f.pat {
                        Some(p) => self.pat(p, &ty, by_ref),
                        None => {
                            // Shorthand `Point { x }` binds `x`.
                            if let Some(def) = self
                                .t
                                .shorthands
                                .get(&f.name.span.start)
                                .filter(|d| self.t.res.def(**d).name_span == f.name.span)
                                .map(|d| d.0 as usize)
                            {
                                let ty = match by_ref {
                                    Some(m) => Ty::Ref(m, Box::new(ty)),
                                    None => ty,
                                };
                                self.locals.insert(DefId(def as u32), ty);
                            }
                        }
                    }
                }
            }
            PatKind::Lit(e) => {
                let t = self.expr(e);
                let t = self.shallow(&t).strip_refs().clone();
                let e2 = expected.strip_refs().clone();
                self.unify(&t, &e2);
            }
            PatKind::Range { start, end, .. } => {
                for part in [start, end].into_iter().flatten() {
                    let t = self.expr(part);
                    self.unify(&t, &expected);
                }
            }
            PatKind::Path(path) => {
                if let Some(d) = self.t.path_def(path) {
                    self.instantiate_owner(d, Some(&expected));
                }
            }
        }
    }

    /// Element patterns against element types; `..` skips the middle.
    fn sequence(&mut self, pats: &[ast::Pat], tys: &[Ty], by_ref: Option<bool>) {
        let rest = pats.iter().position(|p| matches!(p.kind, PatKind::Rest));
        for (i, p) in pats.iter().enumerate() {
            let ty = match rest {
                Some(r) if i > r => tys
                    .len()
                    .checked_sub(pats.len() - i)
                    .and_then(|j| tys.get(j)),
                _ => tys.get(i),
            };
            let ty = ty.cloned().unwrap_or(Ty::Unknown);
            self.pat(p, &ty, by_ref);
        }
    }
}

mod exhaustive;

#[cfg(test)]
mod tests;

/// The method a binary operator calls on a struct or enum (`+` is
/// `Add::add`).
fn operator_name(op: BinaryOp) -> Option<&'static str> {
    Some(match op {
        BinaryOp::Add => "add",
        BinaryOp::Sub => "sub",
        BinaryOp::Mul => "mul",
        BinaryOp::Div => "div",
        BinaryOp::Rem => "rem",
        BinaryOp::BitAnd => "bitand",
        BinaryOp::BitOr => "bitor",
        BinaryOp::BitXor => "bitxor",
        BinaryOp::Shl => "shl",
        BinaryOp::Shr => "shr",
        _ => return None,
    })
}

/// The trait of an operator method (`add` is `Add`, `add_assign` is
/// `AddAssign`).
fn operator_trait(method: &str) -> String {
    let (base, assign) = match method.strip_suffix("_assign") {
        Some(b) => (b, "Assign"),
        None => (method, ""),
    };
    let base = match base {
        "bitand" => "BitAnd".to_owned(),
        "bitor" => "BitOr".to_owned(),
        "bitxor" => "BitXor".to_owned(),
        b => {
            let mut c = b.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        }
    };
    format!("{base}{assign}")
}

/// The name in `names` closest to `name` (by edit distance), if it's close.
fn similar<'n>(name: &str, names: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    fn distance(a: &str, b: &str) -> usize {
        let b: Vec<char> = b.chars().collect();
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.chars().enumerate() {
            let mut prev = row[0];
            row[0] = i + 1;
            for (j, cb) in b.iter().enumerate() {
                let cur = row[j + 1];
                row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
                prev = cur;
            }
        }
        row[b.len()]
    }
    let limit = (name.len() / 3).max(1);
    names
        .into_iter()
        .filter(|n| !n.starts_with("__"))
        .map(|n| (distance(name, n), n))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n)
}
