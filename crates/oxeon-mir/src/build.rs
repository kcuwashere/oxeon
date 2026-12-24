//! Lowering a type-checked function body to MIR.
//!
//! Expressions are lowered to [`Operand`]s, creating temporaries as needed.
//! Control-flow expressions (`if`, `loop`, `&&`, ...) write their value into
//! a temporary from each branch. After a terminator that never falls
//! through (`return`, `break`, ...), lowering continues in a fresh block
//! with no predecessors; code generation skips such unreachable blocks.

use oxeon_types::fast::{HashMap, HashSet};

use oxeon_syntax::ast::{self, BinaryOp, ExprKind, LitKind, PatKind, StmtKind, UnaryOp};
use oxeon_syntax::format;
use oxeon_types::{DefId, DefKind, IntTy, LangItem, Resolution, SliceFrom, Ty, TypeckResults};

use oxeon_diagnostics::Span;

mod array;
mod boxed;
mod call;
mod captures;
mod control;
mod derive;
mod ecs;
mod expr;
mod fmt;
mod for_loop;
mod intrinsics;
mod overflow;
mod pat;
mod place;
mod scope;
mod wide;

use fmt::LogArgs;
use place::int_limit;

use crate::adt::{AdtTable, FieldList, lower_ty};
use crate::{
    AggregateKind, BasicBlock, BlockData, Body, ConstValue, Constant, Context, HostFn, Intrinsic,
    Local, LocalDecl, Operand, Place, Projection, Rvalue, Statement, StatementInfo, StatementKind,
    Terminator,
};

type Result<T> = std::result::Result<T, String>;

thread_local! {
    /// Building MIR for the borrow checker ([`checking`]).
    static CHECKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Building a `#[track_caller]` function for one call site
    /// ([`for_caller`]).
    static CALLER: std::cell::Cell<Option<Span>> = const { std::cell::Cell::new(None) };
}

/// Builds `f()`'s MIR for a `#[track_caller]` function called at `at`: its
/// panics say they're there.
pub fn for_caller<R>(at: Option<Span>, f: impl FnOnce() -> R) -> R {
    let saved = CALLER.with(|c| c.replace(at));
    let r = f();
    CALLER.with(|c| c.set(saved));
    r
}

/// While the returned guard lives, MIR is built for the borrow checker on
/// this thread: what the file doesn't define becomes [`Intrinsic::Opaque`]
/// instead of failing the function, so the rest of it is checked.
pub fn checking() -> CheckingGuard {
    CHECKING.with(|c| c.set(true));
    CheckingGuard
}

/// Ends [`checking`] when dropped.
pub struct CheckingGuard;

impl Drop for CheckingGuard {
    fn drop(&mut self) {
        CHECKING.with(|c| c.set(false));
    }
}

/// A function's parameter: a variable, or a pattern its argument is bound
/// to (`(x, y): (usize, usize)`).
#[derive(Debug, Clone, Copy)]
pub enum Param<'a> {
    Var(DefId),
    Pat(&'a ast::Pat),
}

/// Lowers a function body. `params` are the parameters in order (including
/// `self`) with their types, and `ret` is the return type. For an instance
/// of a generic function, `subst` gives its type arguments: every type in
/// the body is substituted with them.
pub fn build(
    cx: &Context,
    body: &ast::Block,
    params: &[(Param, Ty)],
    ret: Ty,
    subst: &HashMap<DefId, Ty>,
) -> Result<Body> {
    let mut b = Builder::new(cx, ret.clone(), subst);
    b.bind_params(params)?;
    let value = b.block(body)?;
    Ok(b.finish(value, &ret, params.len()))
}

/// Lowers a system that returns `Result<(), E>` (`ret`) as one that returns
/// nothing: an `Err` is reported to the host with its `Display` text (its
/// `Debug` text with `debug`, as a program's `main` gives it), as a
/// [`format::Level::Failure`] message.
pub fn build_fallible_system(
    cx: &Context,
    body: &ast::Block,
    params: &[(Param, Ty)],
    ret: Ty,
    subst: &HashMap<DefId, Ty>,
    debug: bool,
) -> Result<Body> {
    let Ty::Adt(result_def, args) = &ret else {
        return Err("returns something other than a `Result`".to_owned());
    };
    // `fn main() -> ExitCode`: ends the program with its status.
    if cx.res.lang(LangItem::ExitCode) == Some(*result_def) {
        let report = cx
            .res
            .lang(LangItem::ExitCodeReport)
            .ok_or("returns an `ExitCode` without the library's `__report_exit_code`")?;
        let mut b = Builder::new(cx, Ty::Unit, subst);
        b.bind_params(params)?;
        let code = b.temp(ret.clone());
        b.ret_local = code;
        let value = b.block(body)?;
        b.assign(Place::local(code), Rvalue::Use(value));
        let report_block = b.new_block();
        b.goto(report_block);
        for block in &mut b.blocks {
            if matches!(block.terminator, Some(Terminator::Return)) {
                block.terminator = Some(Terminator::Goto(report_block));
            }
        }
        b.current = report_block;
        b.call_with(
            report,
            Vec::new(),
            vec![Operand::Copy(Place::local(code))],
            Ty::Unit,
        );
        return Ok(b.finish(Operand::unit(), &Ty::Unit, params.len()));
    }
    let err_ty = args
        .get(1)
        .cloned()
        .ok_or("returns a `Result` without an error type")?;
    let mut b = Builder::new(cx, Ty::Unit, subst);
    b.bind_params(params)?;
    let result = b.temp(ret.clone());
    b.ret_local = result;
    let value = b.block(body)?;
    b.assign(Place::local(result), Rvalue::Use(value));
    // Every way out of the body (the end, `return`, `?`) goes through the
    // check.
    let check = b.new_block();
    b.goto(check);
    for block in &mut b.blocks {
        if matches!(block.terminator, Some(Terminator::Return)) {
            block.terminator = Some(Terminator::Goto(check));
        }
    }
    b.current = check;
    let variants = b
        .adts
        .enums
        .get(result_def)
        .ok_or("returns a `Result` it can't lay out")?;
    let (err_def, err_index) = variants
        .iter()
        .enumerate()
        .find(|(_, (v, _))| Some(*v) == b.res.lang(LangItem::Err))
        .map(|(i, (v, _))| (*v, i))
        .ok_or("returns an unusual `Result`")?;
    let discr = b.rvalue_temp(
        Ty::Int(IntTy::U32),
        Rvalue::Discriminant(Place::local(result)),
    );
    let failed = b.new_block();
    let done = b.new_block();
    b.terminate(Terminator::SwitchInt {
        discr,
        targets: vec![(err_index as u128, failed)],
        otherwise: done,
    });
    b.current = failed;
    let mut error = Place::local(result);
    error.projection.push(Projection::Downcast(err_def));
    error.projection.push(Projection::Field {
        name: "0".to_owned(),
        ty: err_ty.clone(),
    });
    let mut out = LogArgs::default();
    let spec = format::Spec {
        kind: if debug {
            format::Kind::Debug
        } else {
            format::Spec::default().kind
        },
        ..format::Spec::default()
    };
    b.log_value(error, &err_ty, &spec, 0, &mut out)?;
    b.host_log(format::Level::Failure, None, out, Ty::Unit);
    b.goto(done);
    b.current = done;
    Ok(b.finish(Operand::unit(), &Ty::Unit, params.len()))
}

/// Lowers the initializer of the `static` `def` as a function of no
/// parameters that returns its value.
pub fn build_static(cx: &Context, def: DefId) -> Result<Body> {
    let value = *cx
        .consts
        .get(&def)
        .ok_or("uses a `static` without a value")?;
    let subst = HashMap::default();
    // Its declared type, which the initializer is coerced to.
    let ty = cx
        .types
        .static_types
        .get(&def)
        .or_else(|| cx.types.expr_types.get(&value.span))
        .cloned()
        .ok_or("uses a `static` whose type isn't known")?;
    let ty = cx.types.normalize(&ty);
    let mut b = Builder::new(cx, ty.clone(), &subst);
    let v = b.expr(value)?;
    Ok(b.finish(v, &ty, 0))
}

/// Lowers the body of the closure with this id as a function: its first
/// parameter is the closure value (its captures, by value), then the
/// closure's own parameters.
pub fn build_closure(cx: &Context, id: u32, subst: &HashMap<DefId, Ty>) -> Result<Body> {
    let closure = cx.closure(id).ok_or("has a closure it can't find")?;
    let info = cx.types.closures.get(&id).ok_or("has an untyped closure")?;
    let ret = cx.types.normalize(&info.ret.subst(subst));
    let mut b = Builder::new(cx, ret.clone(), subst);
    let generics = info
        .generics
        .iter()
        .map(|g| subst.get(g).cloned().unwrap_or(Ty::Param(*g)))
        .collect();
    let env = b.new_local(Ty::Closure(id, generics), Some("env".to_owned()));
    // A `move` closure may change its own copies.
    b.locals[env.index()].mutable = true;
    b.env = Some(env);
    b.declare_captures(env, &info.captures)?;
    // `|x|` binds `x`; `|(a, b)|` takes the argument, then its parts.
    let mut patterns = Vec::new();
    for (i, p) in closure.params.iter().enumerate() {
        match &p.pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } => {
                b.bind(name)?;
            }
            _ => {
                let ty = info
                    .params
                    .get(i)
                    .map(|t| cx.types.normalize(&t.subst(subst)))
                    .ok_or("takes a closure parameter of unknown type")?;
                let arg = b.new_local(ty.clone(), None);
                patterns.push((arg, ty, &p.pat));
            }
        }
    }
    b.capture_queries(env, &info.captures);
    for (arg, ty, pat) in patterns {
        b.bind_pat(pat, Place::local(arg), ty)?;
    }
    let value = b.expr(&closure.body)?;
    let captures = std::mem::take(&mut b.captures);
    let mut body = b.finish(value, &ret, 1 + closure.params.len());
    captures::resolve_captures(&mut body, env, &captures)?;
    body.env = Some(env);
    Ok(body)
}

/// Lowers a function item: finds its parameters (including `self`) and
/// return type, then calls [`build`].
pub fn build_fn(cx: &Context, f: &ast::FnItem) -> Result<Body> {
    let (res, types) = (cx.res, cx.types);
    let body = f.body.as_ref().ok_or("has no body")?;
    let mut params = Vec::new();
    if let Some(sp) = &f.sig.self_param {
        let def = self_param(res, sp).ok_or("has an unresolved `self`")?;
        let ty = types
            .binding_types
            .get(&def)
            .ok_or("has an untyped `self`")?;
        params.push((Param::Var(def), ty.clone()));
    }
    for p in &f.sig.params {
        let (param, ty) = fn_param(res, types, p)?;
        params.push((param, ty));
    }
    let ret = return_type(f, res, types);
    let mut body = build(cx, body, &params, ret, &HashMap::default())?;
    body.def = def_named(res, &f.sig.name);
    Ok(body)
}

/// A parameter of a function item, with its type (as the type checker
/// lowered it, generic parameters and all).
pub fn fn_param<'a>(
    res: &Resolution,
    types: &TypeckResults,
    p: &'a ast::Param,
) -> Result<(Param<'a>, Ty)> {
    if let PatKind::Ident {
        name, sub: None, ..
    } = &p.pat.kind
    {
        let def = def_named(res, name).ok_or("has an unresolved parameter")?;
        let ty = types
            .binding_types
            .get(&def)
            .ok_or("has an untyped parameter")?;
        return Ok((Param::Var(def), ty.clone()));
    }
    let ty = types
        .param_types
        .get(&p.pat.span)
        .ok_or("has an untyped parameter")?;
    Ok((Param::Pat(&p.pat), ty.clone()))
}

/// A function's return type: as written, or as the type checker lowered it
/// when only it knows (`-> Self::Output` in an impl).
pub fn return_type(f: &ast::FnItem, res: &Resolution, types: &TypeckResults) -> Ty {
    let written = f.sig.ret.as_ref().map_or(Ty::Unit, |t| lower_ty(t, res));
    // `-> Self` in `impl<T> Wrap<T>` is `Wrap<T>`, which only the checker
    // knows: written, it's `Wrap` with no arguments.
    if written.is_known() && !f.sig.ret.as_ref().is_some_and(names_self) {
        return written;
    }
    def_named(res, &f.sig.name)
        .and_then(|d| types.fn_returns.get(&d).cloned())
        .unwrap_or(written)
}

/// Whether a written type says `Self` (`Self`, `Option<Self>`, `&Self`).
fn names_self(ty: &ast::Ty) -> bool {
    struct Finds(bool);
    impl oxeon_syntax::visit::Visitor for Finds {
        fn visit_path(&mut self, path: &ast::Path) {
            self.0 |= path
                .segments
                .first()
                .is_some_and(|s| s.ident.name == "Self");
            oxeon_syntax::visit::walk_path(self, path);
        }
    }
    let mut finds = Finds(false);
    oxeon_syntax::visit::Visitor::visit_ty(&mut finds, ty);
    finds.0
}

/// The definition of a function's `self` parameter.
pub fn self_param(res: &Resolution, sp: &ast::SelfParam) -> Option<DefId> {
    res.defs
        .iter()
        .position(|d| {
            d.kind == DefKind::Param
                && d.name == "self"
                && sp.span.start <= d.name_span.start
                && d.name_span.end <= sp.span.end
        })
        .map(|i| DefId(i as u32))
}

/// The values of the constants in `items` (and in inline modules).
pub fn collect_consts<'a>(
    items: &'a [ast::Item],
    res: &Resolution,
) -> HashMap<DefId, &'a ast::Expr> {
    let mut out = HashMap::default();
    for item in items {
        match &item.kind {
            ast::ItemKind::Const(c) => {
                if let (Some(name), Some(value)) = (&c.name, &c.value)
                    && let Some(def) = def_named(res, name)
                {
                    out.insert(def, value);
                }
            }
            // A `static`'s initializer, which its first use runs.
            ast::ItemKind::Static(s) => {
                if let Some(value) = &s.value
                    && let Some(def) = def_named(res, &s.name)
                {
                    out.insert(def, value);
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    out.extend(collect_consts(items, res));
                }
            }
            // `trait Shape { const NAME: &str = "shape"; }`: the default an
            // impl that doesn't say gets.
            ast::ItemKind::Trait(t) => {
                for assoc in &t.items {
                    if let ast::AssocItemKind::Const {
                        name,
                        value: Some(value),
                        ..
                    } = &assoc.kind
                        && let Some(def) = def_named(res, name)
                    {
                        out.insert(def, value);
                    }
                }
            }
            // `impl Vec3 { pub const ZERO: Vec3 = ..; }`
            ast::ItemKind::Impl(i) => {
                for assoc in &i.items {
                    if let ast::AssocItemKind::Const {
                        name,
                        value: Some(value),
                        ..
                    } = &assoc.kind
                        && let Some(def) = def_named(res, name)
                    {
                        out.insert(def, value);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The definition whose name is `ident` (at that position).
/// `self: Box<Self>` (written with `Box`, as `std` names it).
pub fn is_box_self(ty: &ast::Ty) -> bool {
    matches!(&ty.kind, ast::TyKind::Path(p)
        if p.segments.last().is_some_and(|s| s.ident.name == "Box"))
}

pub fn def_named(res: &Resolution, ident: &ast::Ident) -> Option<DefId> {
    res.def_named(&ident.name, ident.span)
}

/// Whether values of the type exist at runtime (`()` and `!` don't).
pub fn has_value(ty: &Ty) -> bool {
    !matches!(ty, Ty::Unit | Ty::Never)
}

#[derive(Default)]
struct PartialBlock {
    statements: Vec<Statement>,
    info: Vec<StatementInfo>,
    terminator: Option<Terminator>,
    terminator_span: Span,
}

struct LoopScope {
    label: Option<String>,
    break_to: BasicBlock,
    continue_to: BasicBlock,
    /// Where `break value` stores the value.
    result: Option<Local>,
    /// How many drop scopes were open where the loop starts: `break` and
    /// `continue` drop what the scopes after them hold.
    depth: usize,
    /// A labeled block (`'a: { .. }`), which only `break 'a` leaves: an
    /// unlabeled `break` is the enclosing loop's.
    block: bool,
}

struct Builder<'a> {
    res: &'a Resolution,
    /// Where arithmetic panics on overflow: code before this offset, and in
    /// these spans (see `Context::overflow_checks`); `None` when it's off.
    overflow: Option<(u32, &'a [Span])>,
    types: &'a TypeckResults,
    consts: &'a HashMap<DefId, &'a ast::Expr>,
    adts: &'a AdtTable,
    traits: &'a HashMap<DefId, Vec<DefId>>,
    self_refs: &'a HashMap<DefId, Option<bool>>,
    box_selves: &'a HashSet<DefId>,
    impl_refs: &'a HashMap<DefId, usize>,
    locals: Vec<LocalDecl>,
    blocks: Vec<PartialBlock>,
    current: BasicBlock,
    /// Built for the borrow checker ([`checking`]).
    checking: bool,
    /// The `String` text made in the module goes into, while nothing has
    /// been put in it yet: the first text the host formats becomes it,
    /// without a copy (see `fmt::LogArgs::module`).
    unset_text: Option<Local>,
    /// For a `#[track_caller]` function: where it was called ([`for_caller`]).
    caller: Option<Span>,
    /// Method calls' method names, by the call's span: a `#[track_caller]`
    /// method reports where its name is, as in Rust (`o.unwrap()` at
    /// `unwrap`).
    method_names: HashMap<Span, Span>,
    /// Variables declared without a value, and where ([`Body::uninit`]).
    uninit: Vec<(Local, BasicBlock, usize)>,
    /// The variables declared in each open scope, alongside `drop_scopes`.
    live_scopes: Vec<Vec<Local>>,
    /// The temporaries a `&mut` of a value borrows (`v.push(&mut 0)`):
    /// never promoted (but `&mut []`), so they end with their statement.
    mut_ref_temps: Vec<Local>,
    /// The expressions in a `let`'s initializer whose temporaries live as
    /// long as its variable (`let r = &make();`), and the drop scope they
    /// go in ([`Builder::extend_temporaries`]).
    extended: HashMap<Span, usize>,
    /// Where variables' scopes ended ([`Body::dead`]).
    dead: Vec<(Local, BasicBlock, usize, Span)>,
    vars: HashMap<DefId, Local>,
    loops: Vec<LoopScope>,
    /// Constants being inlined, to stop runaway recursion.
    inlining: HashSet<DefId>,
    /// Type arguments of the instance being lowered.
    subst: HashMap<DefId, Ty>,
    /// In a closure body: the closure value, and what it captured.
    env: Option<Local>,
    captures: Vec<captures::Captured>,
    /// In a closure body: the captured queries (`&Query`), each copied
    /// into a local of its own at the start, as the place its variable
    /// stands for (`*q`, or `q` for a captured `&Query`): a query is
    /// used through a local ([`Builder::query_local`]).
    query_captures: HashMap<DefId, Place>,
    /// In a closure body: the queries it holds by value, each as its
    /// field of the env, the place an inner `move` closure moves it from
    /// (so a second move is E0382, as rustc's).
    held_queries: HashMap<DefId, Place>,
    /// The source of the statements being made.
    span: Span,
    /// The place being lowered is written to (for `v[i] = ..`).
    /// Binding a pattern for a match guard ([`Builder::bind_def`]).
    guard_bindings: bool,
    /// Binding a later alternative of an `|` pattern: its variables are
    /// the first alternative's, already declared.
    or_rebind: bool,
    /// The structs and enums being printed with `{:?}`, outermost first:
    /// one met again inside itself (`Tree { kids: Vec<Tree> }`) is printed
    /// by a call, its `Debug::__debug`, so a type that holds itself is
    /// printed call by call.
    debug_stack: Vec<Ty>,
    writing: bool,
    /// Where `return` and `?` put the function's value: its return place,
    /// or for a system returning a `Result`, a local the host never sees.
    ret_local: Local,
    /// The values each open scope (the function's, then blocks' and
    /// statements') drops when it ends, in the order they were made.
    drop_scopes: Vec<Vec<Local>>,
}

impl<'a> Builder<'a> {
    fn new(cx: &'a Context, ret: Ty, subst: &HashMap<DefId, Ty>) -> Self {
        Builder {
            checking: CHECKING.with(|c| c.get()),
            unset_text: None,
            caller: CALLER.with(|c| c.get()),
            method_names: HashMap::default(),
            res: cx.res,
            overflow: cx
                .overflow_checks
                .then_some((cx.own_len, &cx.inherit_overflow[..])),
            subst: subst.clone(),
            types: cx.types,
            consts: &cx.consts,
            adts: &cx.adts,
            traits: &cx.traits,
            self_refs: &cx.self_refs,
            box_selves: &cx.box_selves,
            impl_refs: &cx.impl_refs,
            locals: vec![LocalDecl {
                ty: ret,
                name: None,
                mutable: true,
                span: None,
            }],
            blocks: vec![PartialBlock::default()],
            current: BasicBlock::ENTRY,
            uninit: Vec::new(),
            live_scopes: vec![Vec::new()],
            mut_ref_temps: Vec::new(),
            extended: HashMap::default(),
            dead: Vec::new(),
            vars: HashMap::default(),
            loops: Vec::new(),
            inlining: HashSet::default(),
            env: None,
            query_captures: HashMap::default(),
            held_queries: HashMap::default(),
            captures: Vec::new(),
            span: Span::default(),
            writing: false,
            guard_bindings: false,
            or_rebind: false,
            debug_stack: Vec::new(),
            ret_local: Local::RETURN,
            drop_scopes: vec![Vec::new()],
        }
    }

    /// Returns `value` and ends the body: the value goes to the return
    /// place, then what's still in scope (parameters included) is dropped.
    fn finish(mut self, value: Operand, ret: &Ty, arg_count: usize) -> Body {
        if has_value(ret) {
            self.assign(Place::local(Local::RETURN), Rvalue::Use(value));
        }
        self.drop_scopes_from(0);
        self.terminate(Terminator::Return);
        Body {
            locals: self.locals,
            arg_count,
            uninit: self.uninit,
            def: None,
            cleanup: None,
            env: None,
            owns_env: false,
            dead: self.dead,
            blocks: self
                .blocks
                .into_iter()
                .map(|p| BlockData {
                    statements: p.statements,
                    info: p.info,
                    terminator: p.terminator.unwrap_or(Terminator::Unreachable),
                    terminator_span: p.terminator_span,
                })
                .collect(),
        }
    }
}

impl Builder<'_> {
    // ---- Building blocks -------------------------------------------------------

    fn new_local(&mut self, ty: Ty, name: Option<String>) -> Local {
        let needs_drop = self.drop_cx().needs_drop(&ty, true);
        let local = self.new_local_unscoped(ty, name);
        // A value that may need dropping is dropped where its scope ends.
        if needs_drop && let Some(scope) = self.drop_scopes.last_mut() {
            scope.push(local);
        }
        local
    }

    /// A local no scope drops (yet).
    pub(super) fn new_local_unscoped(&mut self, ty: Ty, name: Option<String>) -> Local {
        // Temporaries are mutable; variables say (see `new_var`).
        let mutable = name.is_none();
        self.locals.push(LocalDecl {
            ty,
            name,
            mutable,
            span: None,
        });
        Local(self.locals.len() as u32 - 1)
    }

    /// The library's struct for a raw pointer type (`*const T`, `*mut T`),
    /// if `ty` is one.
    fn raw_ptr(&self, ty: &Ty) -> Option<DefId> {
        match ty {
            Ty::Adt(d, _)
                if Some(*d) == self.res.lang(LangItem::ConstPtr)
                    || Some(*d) == self.res.lang(LangItem::MutPtr) =>
            {
                Some(*d)
            }
            _ => None,
        }
    }

    /// A variable: mutable only if declared `mut`.
    /// A function's parameters, in order: a variable each, or the argument
    /// bound to its pattern once they're all there.
    fn bind_params(&mut self, params: &[(Param, Ty)]) -> Result<()> {
        let mut patterns = Vec::new();
        for (param, ty) in params {
            match param {
                Param::Var(def) => {
                    let local = self.new_var(ty.clone(), *def);
                    self.vars.insert(*def, local);
                }
                Param::Pat(pat) => {
                    let arg = self.new_local(ty.clone(), None);
                    patterns.push((arg, ty.clone(), *pat));
                }
            }
        }
        for (arg, ty, pat) in patterns {
            self.bind_pat(pat, Place::local(arg), ty)?;
        }
        Ok(())
    }

    fn new_var(&mut self, ty: Ty, def: DefId) -> Local {
        let d = self.res.def(def);
        let local = self.new_local(ty, Some(d.name.clone()));
        let decl = &mut self.locals[local.index()];
        decl.mutable = d.mutable;
        decl.span = Some(d.name_span);
        if let Some(scope) = self.live_scopes.last_mut() {
            scope.push(local);
        }
        local
    }

    fn temp(&mut self, ty: Ty) -> Local {
        self.new_local(ty, None)
    }

    fn new_block(&mut self) -> BasicBlock {
        self.blocks.push(PartialBlock::default());
        BasicBlock(self.blocks.len() as u32 - 1)
    }

    fn assign(&mut self, place: Place, rvalue: Rvalue) {
        self.assign_as(place, rvalue, StatementKind::Temp);
    }

    fn assign_as(&mut self, place: Place, rvalue: Rvalue, kind: StatementKind) {
        // An operation on a 128-bit integer: a call (see `wide.rs`).
        if self.blocks[self.current.index()].terminator.is_none()
            && let Some(value) = self.wide_operation(&place, &rvalue)
        {
            self.assign_as(place, Rvalue::Use(value), kind);
            return;
        }
        let span = self.span;
        let block = &mut self.blocks[self.current.index()];
        if block.terminator.is_none() {
            block.statements.push(Statement::Assign(place, rvalue));
            block.info.push(StatementInfo { span, kind });
        }
    }

    /// Ends the current block. Code after it (if any) goes into a new block
    /// that nothing jumps to.
    fn terminate(&mut self, t: Terminator) {
        let span = self.span;
        let block = &mut self.blocks[self.current.index()];
        if block.terminator.is_none() {
            block.terminator = Some(t);
            block.terminator_span = span;
        }
    }

    fn goto(&mut self, target: BasicBlock) {
        self.terminate(Terminator::Goto(target));
    }

    /// Continues in a fresh block that nothing jumps to (after `return`,
    /// `break`, ...).
    fn unreachable_continuation(&mut self) {
        self.current = self.new_block();
    }

    /// Stores an rvalue in a new temporary and returns it as an operand.
    fn rvalue_temp(&mut self, ty: Ty, rvalue: Rvalue) -> Operand {
        let t = self.temp(ty);
        self.assign(Place::local(t), rvalue);
        Operand::Copy(Place::local(t))
    }

    /// An operand of a built-in operator: a number, `bool` or `char`, read
    /// through any references to it (`x % 2` with `x: &i32`, as in Rust).
    fn scalar_operand(&mut self, e: &ast::Expr) -> Result<Operand> {
        let mut ty = self.ty(e)?;
        if !matches!(ty, Ty::Ref(..)) {
            return self.expr(e);
        }
        let mut place = self.place_or_temp(e)?;
        while let Ty::Ref(_, inner) = ty {
            if !matches!(
                *inner,
                Ty::Ref(..) | Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char
            ) {
                // A pointer compared as itself (not a number behind it).
                return Ok(Operand::Copy(place));
            }
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        Ok(Operand::Copy(place))
    }

    fn int_const(ty: Ty, v: u128) -> Operand {
        Operand::Const(Constant {
            ty,
            value: ConstValue::Int(v),
        })
    }

    // ---- Types and names -------------------------------------------------------

    fn ty(&self, e: &ast::Expr) -> Result<Ty> {
        self.ty_at(e.span)
    }

    /// The type of the expression at `span`.
    fn ty_at(&self, span: Span) -> Result<Ty> {
        self.types
            .expr_types
            .get(&span)
            .map(|t| self.types.normalize(&t.subst(&self.subst)))
            .ok_or_else(|| "has an expression without a type".to_owned())
    }

    fn binding_ty(&self, def: DefId) -> Result<Ty> {
        self.types
            .binding_types
            .get(&def)
            .map(|t| self.types.normalize(&t.subst(&self.subst)))
            .ok_or_else(|| "has an untyped variable".to_owned())
    }

    /// The definition a path refers to, if it's defined in this file.
    fn path_def(&self, path: &ast::Path) -> Option<DefId> {
        let last = path.segments.last()?;
        self.res.use_at(last.ident.span.start)
    }

    /// Declares a variable bound by a simple pattern.
    fn bind(&mut self, name: &ast::Ident) -> Result<Local> {
        let def = def_named(self.res, name).ok_or("has an unresolved variable")?;
        let ty = self.binding_ty(def)?;
        let local = self.new_var(ty, def);
        self.vars.insert(def, local);
        Ok(local)
    }
}

/// The type arguments of a struct or enum type (none for others).
fn type_args(ty: &Ty) -> &[Ty] {
    match ty {
        Ty::Adt(_, args) => args,
        _ => &[],
    }
}

pub use oxeon_syntax::lit::{parse_int, unescape_char};

/// Whether the type behind any references and boxes is one `is` holds for.
fn behind_pointers(ty: &Ty, is: impl Fn(&Ty) -> bool) -> bool {
    let mut t = ty;
    while let Ty::Ref(_, inner) | Ty::Box(inner) = t {
        t = inner;
    }
    is(t)
}

/// The type behind any references.
fn strip_refs(ty: &Ty) -> &Ty {
    match ty {
        Ty::Ref(_, inner) => strip_refs(inner),
        t => t,
    }
}
