//! Mid-level IR: each function body as a control-flow graph of basic blocks.
//!
//! Pipeline position: **typed AST → MIR → WebAssembly**. The MIR is where
//! control flow is explicit, so it's what borrow checking (non-lexical
//! lifetimes), drop elaboration and optimizations will work on. Code
//! generation reads it and rebuilds WebAssembly's structured control flow.
//!
//! The shape follows rustc's MIR:
//! - a body has numbered locals: `_0` is the return place, then the
//!   parameters, then variables and temporaries;
//! - a block is a list of statements (`place = rvalue`) ending in one
//!   [`Terminator`] (`goto`, `switchInt`, `call`, `return`, ...);
//! - a [`Place`] is a local plus projections (`(*_1).x`).
//!
//! Lowering ([`build`]) covers the language that code generation supports.
//! For anything else it returns the reason, which code generation reports
//! as "isn't compiled to WebAssembly yet: it ...".

pub mod adt;
pub mod borrowck;
pub mod build;
pub mod drops;
mod moves;
pub use moves::used_locals;
pub mod passes;
mod pretty;

pub use adt::AdtTable;
pub use build::{
    Param, build, build_closure, build_fallible_system, build_fn, build_static, collect_consts,
    fn_param,
};

use oxeon_types::fast::{HashMap, HashSet};

use oxeon_syntax::ast;
use oxeon_types::{Resolution, TypeckResults};

/// Pairs of a closure's capture fields `(into, from)`: what its body may
/// store through `into` from `from`.
pub type CaptureStores = Vec<(String, String)>;

/// What lowering needs to know about the file a function is in.
pub struct Context<'a> {
    pub res: &'a Resolution,
    pub types: &'a TypeckResults,
    /// The values of the file's constants, inlined where they're used.
    pub consts: HashMap<DefId, &'a ast::Expr>,
    pub adts: AdtTable,
    /// The program's closure expressions, by the start of their span (their
    /// id, as in `Ty::Closure`); the library's are in `library`
    /// ([`Context::closure`] finds either).
    pub closures: HashMap<u32, ast::Closure>,
    /// The library's parts, collected once ([`Context::with_library`]).
    pub library: Option<&'a LibraryParts>,
    /// Each trait's methods in declaration order: a `dyn` method table's
    /// slots.
    pub traits: HashMap<DefId, Vec<DefId>>,
    /// How each method takes `self`: `Some(mutable)` for `&self` /
    /// `&mut self`, `None` by value. From the syntax, so trait method
    /// declarations (which have no checked body) are included.
    pub self_refs: HashMap<DefId, Option<bool>>,
    /// The methods that take `self: Box<Self>`: their receiver is the box,
    /// not what's in it.
    pub box_selves: HashSet<DefId>,
    /// The methods of impls on references (`impl Q for &i32`): how many
    /// references their `Self` is (here 1). Those impls belong with the
    /// type behind the references, but their `Self` isn't that type.
    pub impl_refs: HashMap<DefId, usize>,
    /// Whether each closure, for its generic arguments, consumes itself
    /// when called ([`drops::closure_consumes`]), once worked out.
    pub consumes: std::sync::Mutex<HashMap<(u32, Vec<Ty>), bool>>,
    /// Whether each closure's body moves anything (not only what needs
    /// dropping) out of what it captured ([`drops::closure_moves_out`]):
    /// a second call is then a use of a moved value.
    pub moves_out: std::sync::Mutex<HashMap<(u32, Vec<Ty>), bool>>,
    /// What each closure's body may store through one capture from
    /// another, by field (`(into, from)`; [`borrowck::closure_stores`]).
    pub env_stores: std::sync::Mutex<HashMap<(u32, Vec<Ty>), CaptureStores>>,
    /// Integer arithmetic that overflows panics, as in Rust's debug builds
    /// (`attempt to add with overflow`), in the program's own code (the
    /// file's first `own_len` bytes) and in the library's functions marked
    /// `#[inherit_overflow_checks]` (`abs`, `pow`, `sum`, ...). Elsewhere,
    /// and when it's off, it wraps, as in release builds. Set by the
    /// compiler; off by default.
    pub overflow_checks: bool,
    pub own_len: u32,
    /// The library's functions that check overflow when the program does.
    pub inherit_overflow: Vec<oxeon_diagnostics::Span>,
}

impl<'a> Context<'a> {
    pub fn new(file: &'a ast::SourceFile, res: &'a Resolution, types: &'a TypeckResults) -> Self {
        let mut adts = AdtTable::new(&file.items, res);
        adts.add_projections(types);
        Context {
            res,
            types,
            consts: collect_consts(&file.items, res),
            adts,
            closures: collect_closures(&file.items),
            library: None,
            traits: collect_traits(&file.items, res),
            self_refs: collect_self_refs(&file.items, res),
            box_selves: collect_box_selves(&file.items, res),
            impl_refs: collect_impl_refs(&file.items, res),
            consumes: Default::default(),
            moves_out: Default::default(),
            env_stores: Default::default(),
            overflow_checks: false,
            own_len: u32::MAX,
            inherit_overflow: collect_inherit_overflow(&file.items),
        }
    }

    /// The context for `file`, whose library module's structs, enums and
    /// closures are taken from `library` instead of collected again.
    pub fn with_library(
        file: &'a ast::SourceFile,
        res: &'a Resolution,
        types: &'a TypeckResults,
        library: &'a LibraryParts,
    ) -> Self {
        let (before, after) = match file.items.iter().position(is_library) {
            Some(i) => (&file.items[..i], &file.items[i + 1..]),
            None => (&file.items[..], &[][..]),
        };
        let mut adts = AdtTable::default();
        adts.collect(before, res);
        adts.collect(after, res);
        adts.extend(&library.adts);
        adts.add_projections(types);
        let mut closures = collect_closures(before);
        closures.extend(collect_closures(after));
        Context {
            res,
            types,
            consts: collect_consts(&file.items, res),
            adts,
            closures,
            library: Some(library),
            traits: collect_traits(&file.items, res),
            self_refs: collect_self_refs(&file.items, res),
            box_selves: collect_box_selves(&file.items, res),
            impl_refs: collect_impl_refs(&file.items, res),
            consumes: Default::default(),
            moves_out: Default::default(),
            env_stores: Default::default(),
            overflow_checks: false,
            own_len: u32::MAX,
            inherit_overflow: library.inherit_overflow.clone(),
        }
    }

    /// The closure expression `id` (the start of its span).
    pub fn closure(&self, id: u32) -> Option<&ast::Closure> {
        self.closures
            .get(&id)
            .or_else(|| self.library?.closures.get(&id))
    }
}

/// The library's structs, enums and closures, collected once for every
/// program put with it ([`Context::with_library`]).
pub struct LibraryParts {
    adts: AdtTable,
    closures: HashMap<u32, ast::Closure>,
    inherit_overflow: Vec<oxeon_diagnostics::Span>,
}

/// Collects the library's parts: `items` are its module, resolved as
/// `res` (the library's own resolution, whose definitions are numbered as
/// in every program's).
pub fn library_parts(items: &[ast::Item], res: &Resolution) -> LibraryParts {
    LibraryParts {
        adts: AdtTable::new(items, res),
        closures: collect_closures(items),
        inherit_overflow: collect_inherit_overflow(items),
    }
}

/// The functions marked `#[inherit_overflow_checks]` in `items`: where
/// they are.
fn collect_inherit_overflow(items: &[ast::Item]) -> Vec<oxeon_diagnostics::Span> {
    let marked = |attrs: &[ast::Attribute]| {
        attrs.iter().any(|a| {
            a.path
                .segments
                .last()
                .is_some_and(|s| s.ident.name == "inherit_overflow_checks")
        })
    };
    let mut out = Vec::new();
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(_) if marked(&item.attrs) => out.push(item.span),
            ast::ItemKind::Impl(ast::ImplItem { items, .. })
            | ast::ItemKind::Trait(ast::TraitItem { items, .. }) => {
                out.extend(items.iter().filter(|a| marked(&a.attrs)).map(|a| a.span));
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    out.extend(collect_inherit_overflow(items));
                }
            }
            _ => {}
        }
    }
    out
}

/// The standard library's module (`#[oxeon_library]`).
fn is_library(item: &ast::Item) -> bool {
    item.attrs.iter().any(|a| {
        a.path
            .segments
            .last()
            .is_some_and(|s| s.ident.name == "oxeon_library")
    })
}

/// Borrow-checks every function and closure in the file's first `own_len`
/// bytes (the mod's own code, not the prelude after it) that lowers to MIR.
/// The rest is reported by code generation as not compiled yet.
pub fn borrowck_file(
    cx: &Context,
    file: &ast::SourceFile,
    own_len: usize,
) -> Vec<oxeon_diagnostics::Diagnostic> {
    borrowck_file_except(cx, file, own_len, &[])
}

/// [`borrowck_file`], but not for the functions (and their closures) with
/// an error at one of `errors`: what type-checked is borrow-checked, though
/// another function has a type error, as rustc's per-function stages do.
pub fn borrowck_file_except(
    cx: &Context,
    file: &ast::SourceFile,
    own_len: usize,
    errors: &[oxeon_diagnostics::Span],
) -> Vec<oxeon_diagnostics::Diagnostic> {
    let failed: Vec<oxeon_diagnostics::Span> = errors.to_vec();
    let clean = |span: oxeon_diagnostics::Span| {
        !failed
            .iter()
            .any(|e| e.start >= span.start && e.start < span.end)
    };
    fn fns<'a>(items: &'a [ast::Item], out: &mut Vec<&'a ast::FnItem>) {
        for item in items {
            match &item.kind {
                ast::ItemKind::Fn(f) => out.push(f),
                ast::ItemKind::Impl(i) => {
                    out.extend(i.items.iter().filter_map(|a| match &a.kind {
                        ast::AssocItemKind::Fn(f) => Some(f),
                        _ => None,
                    }))
                }
                ast::ItemKind::Trait(t) => {
                    out.extend(t.items.iter().filter_map(|a| match &a.kind {
                        ast::AssocItemKind::Fn(f) => Some(f),
                        _ => None,
                    }))
                }
                ast::ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        fns(items, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut items = Vec::new();
    fns(&file.items, &mut items);
    // Built to be checked: what the file doesn't define is opaque.
    let _checking = build::checking();
    let mut errors = Vec::new();
    // The bodies with a type error, whose closures are skipped too.
    let mut skipped: Vec<oxeon_diagnostics::Span> = Vec::new();
    for f in items {
        if f.body.is_none() || f.sig.name.span.start as usize >= own_len {
            continue;
        }
        // The whole function, its signature's errors (E0106) included.
        let span = f.body.as_ref().map_or(f.sig.name.span, |b| {
            oxeon_diagnostics::Span::new(f.sig.name.span.start, b.span.end)
        });
        if !clean(span) {
            skipped.push(span);
            continue;
        }
        if let Ok(body) = build_fn(cx, f) {
            errors.extend(passes::analyze(cx, &body));
        }
    }
    let mut closures: Vec<u32> = cx
        .closures
        .keys()
        .copied()
        .filter(|&id| (id as usize) < own_len)
        .filter(|&id| !skipped.iter().any(|s| id >= s.start && id < s.end))
        .collect();
    closures.sort();
    for id in closures {
        if let Ok(body) = build_closure(cx, id, &HashMap::default()) {
            errors.extend(passes::analyze(cx, &body));
        }
    }
    errors.sort_by_key(|d| d.span.start);
    errors
}

/// How each method takes `self`.
/// The items declared in a function's body (`fn main() { struct S; impl
/// S { .. } }`).
fn body_items(f: &ast::FnItem) -> impl Iterator<Item = &ast::Item> {
    f.body
        .iter()
        .flat_map(|b| b.stmts.iter())
        .filter_map(|s| match &s.kind {
            ast::StmtKind::Item(i) => Some(&**i),
            _ => None,
        })
}

/// What `collect` finds in the items declared in `items`' function and
/// method bodies, at any depth.
fn in_bodies<T>(
    items: &[ast::Item],
    collect: &dyn Fn(&[ast::Item]) -> T,
    out: &mut impl Extend<T>,
) {
    for item in items {
        let fns: Vec<&ast::FnItem> = match &item.kind {
            ast::ItemKind::Fn(f) => vec![f],
            ast::ItemKind::Impl(i) => i
                .items
                .iter()
                .filter_map(|a| match &a.kind {
                    ast::AssocItemKind::Fn(f) => Some(f),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        for f in fns {
            for nested in body_items(f) {
                out.extend(std::iter::once(collect(std::slice::from_ref(nested))));
            }
        }
    }
}

fn collect_self_refs(items: &[ast::Item], res: &Resolution) -> HashMap<DefId, Option<bool>> {
    collect_self_kinds(items, res, &|kind| {
        Some(match kind {
            ast::SelfKind::Ref(_, m) => Some(*m == ast::Mutability::Mut),
            ast::SelfKind::Value(_) | ast::SelfKind::Explicit(..) => None,
        })
    })
}

fn collect_box_selves(items: &[ast::Item], res: &Resolution) -> HashSet<DefId> {
    collect_self_kinds(items, res, &|kind| match kind {
        ast::SelfKind::Explicit(_, ty) if build::is_box_self(ty) => Some(()),
        _ => None,
    })
    .into_keys()
    .collect()
}

/// Each method's `pick(how it takes self)`, where that's `Some`.
fn collect_self_kinds<V>(
    items: &[ast::Item],
    res: &Resolution,
    pick: &dyn Fn(&ast::SelfKind) -> Option<V>,
) -> HashMap<DefId, V> {
    let add = |f: &ast::FnItem, out: &mut HashMap<DefId, V>| {
        if let (Some(sp), Some(def)) = (&f.sig.self_param, build::def_named(res, &f.sig.name))
            && let Some(v) = pick(&sp.kind)
        {
            out.insert(def, v);
        }
    };
    let mut out = HashMap::default();
    for item in items {
        let assoc = match &item.kind {
            ast::ItemKind::Impl(i) => &i.items,
            ast::ItemKind::Trait(t) => &t.items,
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    out.extend(collect_self_kinds(items, res, pick));
                }
                continue;
            }
            _ => continue,
        };
        for a in assoc {
            if let ast::AssocItemKind::Fn(f) = &a.kind {
                add(f, &mut out);
            }
        }
    }
    let mut nested = Vec::new();
    in_bodies(items, &|i| collect_self_kinds(i, res, pick), &mut nested);
    out.extend(nested.into_iter().flatten());
    out
}

/// The methods of impls whose `Self` is a reference, with how many
/// references it is.
fn collect_impl_refs(items: &[ast::Item], res: &Resolution) -> HashMap<DefId, usize> {
    let mut out = HashMap::default();
    for item in items {
        match &item.kind {
            ast::ItemKind::Impl(i) => {
                let mut refs = 0;
                let mut ty = &i.self_ty;
                while let ast::TyKind::Ref { ty: inner, .. } = &ty.kind {
                    refs += 1;
                    ty = inner;
                }
                if refs == 0 {
                    continue;
                }
                for a in &i.items {
                    if let ast::AssocItemKind::Fn(f) = &a.kind
                        && let Some(def) = build::def_named(res, &f.sig.name)
                    {
                        out.insert(def, refs);
                    }
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    out.extend(collect_impl_refs(items, res));
                }
            }
            _ => {}
        }
    }
    let mut nested = Vec::new();
    in_bodies(items, &|i| collect_impl_refs(i, res), &mut nested);
    out.extend(nested.into_iter().flatten());
    out
}

/// Each trait's methods, in order.
fn collect_traits(items: &[ast::Item], res: &Resolution) -> HashMap<DefId, Vec<DefId>> {
    let mut out = HashMap::default();
    for item in items {
        match &item.kind {
            ast::ItemKind::Trait(t) => {
                if let Some(def) = build::def_named(res, &t.name) {
                    let mut methods: Vec<DefId> = t
                        .items
                        .iter()
                        .filter_map(|a| match &a.kind {
                            ast::AssocItemKind::Fn(f) => build::def_named(res, &f.sig.name),
                            _ => None,
                        })
                        .collect();
                    methods.extend(text_methods_of_supertraits(t, res, &methods));
                    out.insert(def, methods);
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    out.extend(collect_traits(items, res));
                }
            }
            _ => {}
        }
    }
    let mut nested = Vec::new();
    in_bodies(items, &|i| collect_traits(i, res), &mut nested);
    out.extend(nested.into_iter().flatten());
    out
}

/// For `trait Shape: Display` (or `Debug`), the slots that print a `dyn
/// Shape`: `Display`'s `__display` (`Debug`'s `__debug` and
/// `__debug_pretty`), which a method table fills with the type's text as
/// its supertrait's (Rust's method tables hold the supertraits' methods
/// too). A trait that has its own (`Error`) keeps those.
fn text_methods_of_supertraits(t: &ast::TraitItem, res: &Resolution, own: &[DefId]) -> Vec<DefId> {
    let text = [oxeon_types::LangItem::Display, oxeon_types::LangItem::Debug]
        .into_iter()
        .filter_map(|item| res.lang(item))
        .collect::<Vec<_>>();
    let mut out = Vec::new();
    for bound in &t.supertraits {
        let ast::GenericBound::Trait {
            path, maybe: false, ..
        } = bound
        else {
            continue;
        };
        let Some(last) = path.segments.last() else {
            continue;
        };
        let Some(sup) = res
            .use_at(last.ident.span.start)
            .filter(|d| text.contains(d))
        else {
            continue;
        };
        for (i, d) in res.defs.iter().enumerate() {
            let named = |m: &DefId| res.def(*m).name == d.name;
            if d.kind == oxeon_types::DefKind::Method
                && d.parent == Some(sup)
                && d.name.starts_with("__")
                && !own.iter().any(named)
                && !out.iter().any(named)
            {
                out.push(DefId(i as u32));
            }
        }
    }
    out
}

/// The closure expressions in a file (copied out of the syntax tree).
fn collect_closures(items: &[ast::Item]) -> HashMap<u32, ast::Closure> {
    use oxeon_syntax::visit::{self, Visitor};
    struct Find(HashMap<u32, ast::Closure>);
    impl Visitor for Find {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ast::ExprKind::Closure(c) = &e.kind {
                self.0.insert(e.span.start, c.clone());
            }
            visit::walk_expr(self, e);
        }
    }
    let mut find = Find(HashMap::default());
    for item in items {
        find.visit_item(item);
    }
    find.0
}

use oxeon_diagnostics::Span;
use oxeon_syntax::ast::{BinaryOp, UnaryOp};
use oxeon_types::{DefId, Ty};

/// A local variable or temporary. `Local(0)` is the return place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Local(pub u32);

impl Local {
    pub const RETURN: Local = Local(0);
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A basic block. `BasicBlock(0)` is the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BasicBlock(pub u32);

impl BasicBlock {
    pub const ENTRY: BasicBlock = BasicBlock(0);
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One function body.
#[derive(Debug, Clone)]
pub struct Body {
    /// `_0` is the return place; `_1..=arg_count` are the parameters.
    pub locals: Vec<LocalDecl>,
    pub arg_count: usize,
    pub blocks: Vec<BlockData>,
    /// Where each variable declared without a value (`let x;`) starts out
    /// uninitialized: its block, and the statement it comes before. Its
    /// first assignment initializes it.
    pub uninit: Vec<(Local, BasicBlock, usize)>,
    /// Where each variable's scope ends (its block's end): its block, the
    /// statement it comes before, and the end's span. A borrow of it can't
    /// be used after (E0597).
    pub dead: Vec<(Local, BasicBlock, usize, Span)>,
    /// The function this is the body of, when it's a named one.
    pub def: Option<DefId>,
    /// Where a panic unwinding through this function goes: blocks that drop
    /// what the function still holds, then [`Terminator::Resume`]. Drop
    /// elaboration adds them.
    pub cleanup: Option<BasicBlock>,
    /// A closure's body: the parameter that is the closure value (its
    /// captures).
    pub env: Option<Local>,
    /// A closure's body called as a `dyn FnOnce`: it owns the closure value,
    /// and drops what's left of its captures as it ends, even when nothing
    /// in it moves out of them ([`drops::closure_consumes`]).
    pub owns_env: bool,
}

#[derive(Debug, Clone)]
pub struct LocalDecl {
    pub ty: Ty,
    /// The variable's name; `None` for temporaries.
    pub name: Option<String>,
    /// Declared `mut` (temporaries are always mutable).
    pub mutable: bool,
    /// Where the variable is declared (for diagnostics).
    pub span: Option<Span>,
}

#[derive(Debug, Clone)]
pub struct BlockData {
    pub statements: Vec<Statement>,
    /// Where each statement comes from, and why it's there.
    pub info: Vec<StatementInfo>,
    pub terminator: Terminator,
    pub terminator_span: Span,
}

/// The source of a statement, for the borrow checker's diagnostics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatementInfo {
    pub span: Span,
    pub kind: StatementKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    /// Made up by lowering (temporaries, loop counters, ...).
    Temp,
    /// Initializes a variable: `let`, a pattern binding, a parameter.
    Binding,
    /// An assignment the user wrote: `x = ..`, `x += ..`.
    User,
    /// The implicit `&mut` of a method call's receiver. Like Rust's
    /// two-phase borrows, it only conflicts with reads once the call runs.
    TwoPhaseBorrow,
    /// A reference to a `Vec` lowering made to view an array's or a slice's
    /// elements (`v.iter()` on a `&[T]`): no loan of its own; it holds what
    /// the view's fields hold.
    View,
    /// The `&mut` of a whole local lowering made to fill it element by
    /// element (`each_ref`'s array): as an assignment's, its old value ends
    /// there, which the borrow checker's liveness needs to know.
    Fill,
    /// A closure's capture of a `&mut` reference it changes only through
    /// (Rust's unique borrow): the variable needn't be declared `mut`.
    UniqueCapture,
    /// The borrow of a query parameter a `for` loop over it or a
    /// `get`/`get_mut` takes, as Rust's `&q`/`&mut q` (`get_mut(&mut
    /// self)`): only the borrow checker sees it; a lowering pass removes it
    /// before code generation (a query has no address).
    QueryBorrow,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    Assign(Place, Rvalue),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub local: Local,
    pub projection: Vec<Projection>,
}

impl Place {
    pub fn local(local: Local) -> Place {
        Place {
            local,
            projection: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Projection {
    /// `*place`
    Deref,
    /// `place.name`, where `name` is the field name or tuple index, and `ty`
    /// the field's type.
    Field { name: String, ty: Ty },
    /// Views an enum as one of its variants, so a following `Field` names
    /// that variant's field. Only valid after checking the discriminant.
    Downcast(DefId),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    Copy(Place),
    Const(Constant),
}

impl Operand {
    pub fn unit() -> Operand {
        Operand::Const(Constant {
            ty: Ty::Unit,
            value: ConstValue::Unit,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Constant {
    pub ty: Ty,
    pub value: ConstValue,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConstValue {
    /// Integers, `bool` (0 or 1) and `char` (its code point).
    Int(u128),
    Float(f64),
    Unit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Rvalue {
    Use(Operand),
    /// Arithmetic, bitwise and comparison operators (never `&&` or `||`,
    /// which become control flow).
    Binary(BinaryOp, Operand, Operand),
    /// `-x` or `!x`.
    Unary(UnaryOp, Operand),
    /// `operand as ty`
    Cast(Operand, Ty),
    /// `&place` or `&mut place`
    Ref(bool, Place),
    /// The number of items a Bevy query parameter matched.
    QueryLen(Local),
    /// A reference to component `item` of the query's row `index`.
    /// `borrow` is the reference a `for` loop over the query or a
    /// `get`/`get_mut` borrowed it with (a [`StatementKind::QueryBorrow`]):
    /// the item holds its loan, for the borrow checker only.
    QueryItem {
        query: Local,
        index: Operand,
        item: usize,
        borrow: Option<Local>,
    },
    /// Builds a struct, enum variant or tuple from its fields (by name, or
    /// index for tuples and tuple structs).
    Aggregate(AggregateKind, Vec<(String, Operand)>),
    /// The variant index of the enum in `place`.
    Discriminant(Place),
    /// A copy of the value in `place` that leaves it where it is: `clone`
    /// of a value that owns nothing (unlike `Use`, never a move).
    Duplicate(Place),
    /// A string literal: a `&str` to this text, which code generation puts
    /// in the module's memory.
    StrLit(String),
    /// A byte-string literal: the address of its bytes (`&[u8; N]`).
    BytesLit(Vec<u8>),
    /// A `&dyn Trait` for the reference `value`, to a `ty` (which
    /// implements `trait_def`).
    MakeDyn {
        value: Operand,
        ty: Ty,
        trait_def: DefId,
    },
    /// A function (a `Ty::FnDef`) or a closure that captures nothing (a
    /// `Ty::Closure`) as a `fn` pointer: its index in the function table.
    FnPointer(Ty),
}

/// The instructions behind the primitive types' methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Popcnt,
    Clz,
    Ctz,
    Rotl,
    Rotr,
    Sqrt,
    Abs,
    Floor,
    Ceil,
    Trunc,
    Nearest,
    Min,
    Max,
    Copysign,
}

/// What [`Intrinsic::Atomic`] does. The read-modify-writes return the value
/// they replaced, as Rust's `fetch_*` do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicOp {
    /// `(addr) -> T`.
    Load,
    /// `(addr, value)`.
    Store,
    /// `(addr, value) -> T`, for the rest.
    Swap,
    Add,
    Sub,
    And,
    Or,
    Xor,
    /// `(addr, expected, new) -> T`: the value it found; `new` is stored
    /// if that's `expected`.
    Cmpxchg,
    /// `()`: orders memory around it (every atomic is sequentially
    /// consistent in WebAssembly, so this is `atomic.fence`).
    Fence,
}

/// Operations code generation emits directly: memory operations behind the
/// prelude's `Vec` (and indexing), whose addresses are `usize`s in the mod's
/// memory, and the instructions behind the primitive types' methods.
#[derive(Debug, Clone, PartialEq)]
pub enum Intrinsic {
    /// `__alloc(size, align)`: fresh memory from the call's arena.
    Alloc,
    /// `__free(ptr, size, align)`: gives the block back (under the arena,
    /// only the last block is reused).
    Free,
    /// `__realloc(ptr, old, new, align)`: the block made `new` bytes,
    /// perhaps moved (its first `old` bytes kept): its address.
    Realloc,
    /// `__random()`: 64 random bits from the host (`oxeon.random`).
    Random,
    /// `__exit(code)`: ends the program (`oxeon.exit`), then traps.
    Exit,
    /// `__abort()`: ends the program abnormally (`oxeon.abort`), then
    /// traps.
    Abort,
    /// `__catch(f)`: calls the closure `f` (of this type) through the host
    /// (`oxeon.catch`), which catches a panic in it: `false` if it panicked.
    Catch(Ty),
    /// `__panic_message()`: the message of the panic `__catch` caught, put
    /// on the heap by the host (`oxeon.panic_message`): its address, its
    /// length shifted 32, and the top bit if it was formatted (a `String`
    /// in Rust, not a `&'static str`).
    PanicMessage,
    /// A WASI function (`wasi_snapshot_preview1.<name>`), with the call's
    /// arguments: programs' operating system.
    Wasi(String),
    SizeOf(Ty),
    AlignOf(Ty),
    /// `__size_of_val::<T>(r)` and `__align_of_val`: for a `T` that's a
    /// `dyn Trait` or a struct ending in one, from `r`'s method table.
    SizeOfVal(Ty),
    AlignOfVal(Ty),
    /// One WebAssembly instruction on values of this type (`u32`, `u64`,
    /// `f32` or `f64`): `i32.popcnt`, `f32.sqrt`, ...
    Op(Op, Ty),
    /// The same bits as the second type (`f32.reinterpret_i32`, ...).
    Reinterpret(Ty, Ty),
    /// `__array_bytes::<T>(count)`: the size of `count` values of this
    /// type. A size too large to address traps instead of wrapping around.
    ArrayBytes(Ty),
    /// `__array_len::<[T; N]>()`: `N`.
    ArrayLen(Ty),
    /// `__write(addr, value)`: stores a value of this type.
    Write(Ty),
    /// `__read(addr)`: loads (moves out) a value of this type.
    Read(Ty),
    /// `__ref(addr)` / `__mut(addr)`: a reference to the value there.
    Ref(Ty),
    /// `__copy(dst, src, len)`.
    Copy,
    /// `__fill(dst, byte, len)`.
    Fill,
    /// A reference to element `index` of an array of this type starting at
    /// `base` (args: base, index).
    ElementRef(Ty),
    /// An atomic operation on a value of this type (a whole number of 8,
    /// 16, 32 or 64 bits) at an address (`std::sync::atomic`): a real
    /// atomic instruction in a module whose memory threads share, a plain
    /// load and store otherwise (nothing else can see it in between).
    Atomic(AtomicOp, Ty),
    /// Waits while the `u32` at an address is a value, for at most a time
    /// (`oxeon.wait`): 0 woken, 1 not that value, 2 timed out.
    Wait,
    /// Wakes threads waiting at an address (`oxeon.notify`).
    Notify,
    /// A reference to a `static` (no arguments): its value has a place of
    /// its own in memory, set by its initializer the first time it's used.
    Static(DefId),
    /// A `&` of a constant expression (`&5`, `&[1, 2]`, `&mut []`),
    /// promoted to a `'static` as in Rust: the value (the argument) is
    /// written to a place of its own in memory, not the frame, and the
    /// result (a reference) points there. It borrows no local, so it lives
    /// as long as anything holds it (`fn f() -> &'static i32 { &5 }`).
    Promoted,
    /// Whether a panic is unwinding.
    Panicking,
    /// Something the file doesn't define (a name from the game, a method
    /// that isn't known): its arguments are used, and its result may hold
    /// what they do. Only in MIR built for the borrow checker
    /// ([`build::checking`]), which checks the rest of the function.
    Opaque,
}

/// What a mod asks the host to do. Commands are queued and applied after
/// the system returns, like Bevy's.
#[derive(Debug, Clone, PartialEq)]
pub enum HostFn {
    /// `commands.spawn(..)`: a new entity; returns its (provisional) bits.
    Spawn,
    /// Adds a component of this type (args: entity bits, the component);
    /// `true` when it goes in with the insert before it, as one bundle
    /// (the rest of a tuple).
    Insert(Ty, bool),
    /// `commands.entity(e).despawn()` (args: entity bits).
    Despawn,
    /// `commands.entity(e).observe(f)`: runs the function `f` as an
    /// observer of the events targeting the entity (args: entity bits).
    Observe(DefId),
    /// `commands.entity(e).observe(move |ev: On<E>, ..| ..)`: runs the
    /// closure with this id as an observer of the events targeting the
    /// entity, with its own copy of what it captures (args: entity bits,
    /// the closure value).
    ObserveClosure(u32),
    /// `app.add_systems(Update, move || ..)` in `plugin`: the closure with
    /// this id runs as a system, with its own copy of what it captures
    /// (args: the closure value), which the host keeps between runs.
    SystemClosure(u32),
    /// `writer.write(message)`: sends a message of this type (args: the
    /// message).
    Write(Ty),
    /// `commands.trigger(event)`: triggers an event of this type (args:
    /// the event).
    Trigger(Ty),
    /// `asset_server.load::<A>(path)`: starts loading the asset at the
    /// path, as an `A` (args: the path's address and length); returns the
    /// handle's id.
    LoadAsset(Ty),
    /// `HostTable.call::<A, R>(name, &args)`: calls the game's method
    /// `name` (args: the address of its arguments, an `A`); returns an
    /// `R`.
    Method {
        name: String,
        args: Ty,
        ret: Ty,
    },
    /// `app.init_resource::<R>()`: adds the mod's resource `R`, all zeros,
    /// unless it exists.
    InitResource(Ty),
    /// `app.insert_resource(value)`: adds or replaces the mod's resource of
    /// this type (args: the value).
    InsertResource(Ty),
    /// `info!(..)` and the other logging macros: fills in `site` with the
    /// args (numbers, `bool`s and `char`s of these kinds, one per
    /// placeholder).
    Log {
        site: oxeon_syntax::format::Site,
        kinds: Vec<oxeon_syntax::format::ArgKind>,
    },
    /// One argument for the next `Log`, of this kind, sent ahead of it
    /// (args: the value): for an enum's `{:?}`, which sends what it holds
    /// only in the branch for its variant.
    LogArg(oxeon_syntax::format::ArgKind),
    /// Sets aside the arguments sent so far for a message, while your
    /// `fmt` (`impl Display`) formats a value of it with messages of its
    /// own; `LogRestore` brings them back.
    LogSave,
    LogRestore,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AggregateKind {
    Tuple,
    /// A closure value: its captures, as fields `0`, `1`, ...
    Closure(u32),
    Struct(DefId),
    /// A variant, and its index in the enum.
    Variant(DefId, usize),
}

/// The method number of a [`Terminator::CallDyn`] that drops a
/// `Box<dyn Trait>`'s value and frees its block.
pub const DYN_DROP: usize = usize::MAX;
/// The method number of a [`Terminator::CallDyn`] that drops the value
/// where it is (an `Rc<dyn Trait>`'s, whose block the `Rc` frees).
pub const DYN_DROP_IN_PLACE: usize = usize::MAX - 1;
/// The method number of a [`Terminator::CallDyn`] that frees the block of a
/// `Box<dyn FnOnce()>` whose value its call took, dropping nothing.
pub const DYN_FREE: usize = usize::MAX - 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Terminator {
    Goto(BasicBlock),
    /// Jumps to the target whose value equals `discr`, or to `otherwise`.
    /// `if` is `switchInt(cond) [0: else] otherwise: then`.
    SwitchInt {
        discr: Operand,
        targets: Vec<(u128, BasicBlock)>,
        otherwise: BasicBlock,
    },
    /// Calls method number `method` of `trait_def` through a `&dyn Trait`
    /// (the first argument): the slot `method` of its method table, or,
    /// for [`DYN_DROP`], what drops the value and frees its box. Calling a
    /// `Box<dyn FnOnce()>`, the first argument is the `dyn FnOnce()` itself
    /// (`*b`), moved out of its box: the body drops it.
    CallDyn {
        trait_def: DefId,
        method: usize,
        args: Vec<Operand>,
        dest: Place,
        target: BasicBlock,
    },
    /// A memory operation code generation does directly (see
    /// [`Intrinsic`]), then continues at `target`.
    Intrinsic {
        kind: Intrinsic,
        args: Vec<Operand>,
        dest: Place,
        target: BasicBlock,
    },
    /// Calls the body of the closure with this id, for these generic
    /// arguments of the function it's in (see `Ty::Closure`). The first
    /// argument is the closure value (its captures).
    CallClosure {
        closure: u32,
        generics: Vec<Ty>,
        args: Vec<Operand>,
        dest: Place,
        target: BasicBlock,
    },
    /// Calls the function a `fn` pointer (`func`) points to.
    CallPointer {
        func: Operand,
        args: Vec<Operand>,
        dest: Place,
        target: BasicBlock,
    },
    /// Calls a function of this file, stores the result in `dest`, then
    /// continues at `target`. `None` for functions that never return.
    Call {
        func: DefId,
        /// Type arguments, for a generic function or method.
        type_args: Vec<Ty>,
        args: Vec<Operand>,
        dest: Place,
        target: Option<BasicBlock>,
    },
    /// Asks the host to do something (see [`HostFn`]), then continues at
    /// `target`.
    HostCall {
        func: HostFn,
        args: Vec<Operand>,
        dest: Place,
        target: BasicBlock,
    },
    /// Drops the value in `place` (a local) if it holds one, then goes on
    /// to `target`. Lowering puts one where a value goes out of scope; drop
    /// elaboration ([`drops::elaborate`]) turns each into a check of the
    /// value's drop flag and a call of `drop_in_place`, before code
    /// generation.
    Drop {
        place: Place,
        target: BasicBlock,
    },
    /// Returns the value in `_0`.
    Return,
    Unreachable,
    /// Goes on unwinding the panic that reached the function's cleanup.
    Resume,
}

impl Terminator {
    /// Where a call puts its result.
    pub fn dest(&self) -> Option<&Place> {
        match self {
            Terminator::CallDyn { dest, .. }
            | Terminator::Intrinsic { dest, .. }
            | Terminator::CallClosure { dest, .. }
            | Terminator::CallPointer { dest, .. }
            | Terminator::Call { dest, .. }
            | Terminator::HostCall { dest, .. } => Some(dest),
            _ => None,
        }
    }

    pub fn successors(&self) -> Vec<BasicBlock> {
        match self {
            Terminator::Goto(t) => vec![*t],
            Terminator::SwitchInt {
                targets, otherwise, ..
            } => targets
                .iter()
                .map(|(_, t)| *t)
                .chain(std::iter::once(*otherwise))
                .collect(),
            Terminator::Call { target, .. } => target.iter().copied().collect(),
            Terminator::HostCall { target, .. }
            | Terminator::Intrinsic { target, .. }
            | Terminator::CallClosure { target, .. }
            | Terminator::CallPointer { target, .. }
            | Terminator::CallDyn { target, .. } => {
                vec![*target]
            }
            Terminator::Drop { target, .. } => vec![*target],
            Terminator::Return | Terminator::Unreachable | Terminator::Resume => Vec::new(),
        }
    }
}

/// The type of a place in a function with these locals, following its
/// projections.
pub fn place_ty_in(locals: &[LocalDecl], place: &Place) -> Ty {
    let mut ty = locals[place.local.index()].ty.clone();
    for p in &place.projection {
        ty = match p {
            Projection::Deref => match ty {
                Ty::Ref(_, inner) | Ty::Box(inner) => *inner,
                _ => Ty::Unknown,
            },
            Projection::Field { ty, .. } => ty.clone(),
            Projection::Downcast(_) => ty,
        };
    }
    ty
}

impl Body {
    pub fn local_ty(&self, local: Local) -> &Ty {
        &self.locals[local.index()].ty
    }

    /// The type of a place, following its projections.
    pub fn place_ty(&self, place: &Place) -> Ty {
        place_ty_in(&self.locals, place)
    }

    pub fn operand_ty(&self, op: &Operand) -> Ty {
        match op {
            Operand::Copy(place) => self.place_ty(place),
            Operand::Const(c) => c.ty.clone(),
        }
    }

    /// The parameters, as locals.
    pub fn args(&self) -> impl Iterator<Item = Local> {
        (1..=self.arg_count as u32).map(Local)
    }
}

#[cfg(test)]
mod tests;
