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
use oxeon_types::{DefId, DefKind, IntTy, Resolution, SliceFrom, Ty, TypeckResults};

use oxeon_diagnostics::Span;

use crate::adt::{AdtTable, FieldList, lower_ty};
use crate::{
    AggregateKind, BasicBlock, BlockData, Body, ConstValue, Constant, Context, HostFn, Intrinsic,
    Local, LocalDecl, Op, Operand, Place, Projection, Rvalue, Statement, StatementInfo,
    StatementKind, Terminator,
};

type Result<T> = std::result::Result<T, String>;

/// Lowers a function body. `params` are the parameters in order (including
/// `self`) with their types, and `ret` is the return type. For an instance
/// of a generic function, `subst` gives its type arguments: every type in
/// the body is substituted with them.
pub fn build(
    cx: &Context,
    body: &ast::Block,
    params: &[(DefId, Ty)],
    ret: Ty,
    subst: &HashMap<DefId, Ty>,
) -> Result<Body> {
    let mut b = Builder::new(cx, ret.clone(), subst);
    for (def, ty) in params {
        let local = b.new_var(ty.clone(), *def);
        b.vars.insert(*def, local);
    }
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
    params: &[(DefId, Ty)],
    ret: Ty,
    subst: &HashMap<DefId, Ty>,
    debug: bool,
) -> Result<Body> {
    let Ty::Adt(result_def, args) = &ret else {
        return Err("returns something other than a `Result`".to_owned());
    };
    let err_ty = args
        .get(1)
        .cloned()
        .ok_or("returns a `Result` without an error type")?;
    let mut b = Builder::new(cx, Ty::Unit, subst);
    for (def, ty) in params {
        let local = b.new_var(ty.clone(), *def);
        b.vars.insert(*def, local);
    }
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
        .find(|(_, (v, _))| b.res.def(*v).name == "Err")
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
    let site = format::Site {
        level: format::Level::Failure,
        pieces: out.pieces,
        span: None,
    };
    let kinds = out.kinds;
    b.host_call(HostFn::Log { site, kinds }, out.operands, Ty::Unit);
    b.goto(done);
    b.current = done;
    Ok(b.finish(Operand::unit(), &Ty::Unit, params.len()))
}

/// Lowers the body of the closure with this id as a function: its first
/// parameter is the closure value (its captures, by value), then the
/// closure's own parameters.
pub fn build_closure(cx: &Context, id: u32, subst: &HashMap<DefId, Ty>) -> Result<Body> {
    let closure = cx.closures.get(&id).ok_or("has a closure it can't find")?;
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
    for (i, capture) in info.captures.iter().enumerate() {
        let mut place = Place::local(env);
        place.projection.push(Projection::Field {
            name: i.to_string(),
            ty: cx.types.normalize(&capture.stored_ty().subst(subst)),
        });
        // A capture by reference is used through it.
        if capture.mode != oxeon_types::check::CaptureMode::Value {
            place.projection.push(Projection::Deref);
        }
        b.captured.insert(capture.def, place);
    }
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
    for (arg, ty, pat) in patterns {
        b.bind_pat(pat, Place::local(arg), ty)?;
    }
    let value = b.expr(&closure.body)?;
    Ok(b.finish(value, &ret, 1 + closure.params.len()))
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
        params.push((def, ty.clone()));
    }
    for p in &f.sig.params {
        let PatKind::Ident {
            name, sub: None, ..
        } = &p.pat.kind
        else {
            return Err("takes a parameter pattern".to_owned());
        };
        let def = def_named(res, name).ok_or("has an unresolved parameter")?;
        let ty = types
            .binding_types
            .get(&def)
            .ok_or("has an untyped parameter")?;
        params.push((def, ty.clone()));
    }
    let ret = return_type(f, res, types);
    build(cx, body, &params, ret, &HashMap::default())
}

/// A function's return type: as written, or as the type checker lowered it
/// when only it knows (`-> Self::Output` in an impl).
pub fn return_type(f: &ast::FnItem, res: &Resolution, types: &TypeckResults) -> Ty {
    let written = f.sig.ret.as_ref().map_or(Ty::Unit, |t| lower_ty(t, res));
    if written.is_known() {
        return written;
    }
    def_named(res, &f.sig.name)
        .and_then(|d| types.fn_returns.get(&d).cloned())
        .unwrap_or(written)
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
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    out.extend(collect_consts(items, res));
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
}

struct Builder<'a> {
    res: &'a Resolution,
    types: &'a TypeckResults,
    consts: &'a HashMap<DefId, &'a ast::Expr>,
    adts: &'a AdtTable,
    traits: &'a HashMap<DefId, Vec<DefId>>,
    self_refs: &'a HashMap<DefId, Option<bool>>,
    locals: Vec<LocalDecl>,
    blocks: Vec<PartialBlock>,
    current: BasicBlock,
    vars: HashMap<DefId, Local>,
    loops: Vec<LoopScope>,
    /// Constants being inlined, to stop runaway recursion.
    inlining: HashSet<DefId>,
    /// Type arguments of the instance being lowered.
    subst: HashMap<DefId, Ty>,
    /// In a closure body: the closure value, and where each captured
    /// variable is in it.
    env: Option<Local>,
    captured: HashMap<DefId, Place>,
    /// The source of the statements being made.
    span: Span,
    /// The place being lowered is written to (for `v[i] = ..`).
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
            res: cx.res,
            subst: subst.clone(),
            types: cx.types,
            consts: &cx.consts,
            adts: &cx.adts,
            traits: &cx.traits,
            self_refs: &cx.self_refs,
            locals: vec![LocalDecl {
                ty: ret,
                name: None,
                mutable: true,
                span: None,
            }],
            blocks: vec![PartialBlock::default()],
            current: BasicBlock::ENTRY,
            vars: HashMap::default(),
            loops: Vec::new(),
            inlining: HashSet::default(),
            env: None,
            captured: HashMap::default(),
            span: Span::default(),
            writing: false,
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
    fn new_local_unscoped(&mut self, ty: Ty, name: Option<String>) -> Local {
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

    fn drop_cx(&self) -> crate::drops::DropCx<'_> {
        crate::drops::DropCx {
            res: self.res,
            types: self.types,
            adts: self.adts,
        }
    }

    // ---- Drops -------------------------------------------------------------------

    /// Drops `local` (if it holds a value then), continuing after it.
    fn emit_drop(&mut self, local: Local) {
        let next = self.new_block();
        self.terminate(Terminator::Drop {
            place: Place::local(local),
            target: next,
        });
        self.current = next;
    }

    /// Drops what the scopes from `depth` on hold, innermost first, without
    /// closing them (for `break`, `continue` and `return`).
    fn drop_scopes_from(&mut self, depth: usize) {
        let locals: Vec<Local> = self.drop_scopes[depth.min(self.drop_scopes.len())..]
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev().copied())
            .collect();
        for local in locals {
            self.emit_drop(local);
        }
    }

    /// Closes the innermost scope, dropping what it holds in reverse order.
    fn pop_scope(&mut self) {
        let scope = self.drop_scopes.pop().unwrap_or_default();
        for local in scope.into_iter().rev() {
            self.emit_drop(local);
        }
    }

    /// Moves a value out of the scope about to close, into a new local
    /// (given to the enclosing scope once it's closed), so it isn't dropped
    /// with the scope.
    fn escape(&mut self, value: Operand) -> (Operand, Option<Local>) {
        let Operand::Copy(place) = &value else {
            return (value, None);
        };
        let ty = crate::place_ty_in(&self.locals, place);
        if !self.drop_cx().needs_drop(&ty, true) {
            return (value, None);
        }
        let t = self.new_local_unscoped(ty, None);
        self.assign(Place::local(t), Rvalue::Use(value));
        (Operand::Copy(Place::local(t)), Some(t))
    }

    /// Hands an escaped value to the innermost open scope.
    fn adopt(&mut self, local: Option<Local>) {
        if let (Some(local), Some(scope)) = (local, self.drop_scopes.last_mut()) {
            scope.push(local);
        }
    }

    /// A variable: mutable only if declared `mut`.
    fn new_var(&mut self, ty: Ty, def: DefId) -> Local {
        let d = self.res.def(def);
        let local = self.new_local(ty, Some(d.name.clone()));
        let decl = &mut self.locals[local.index()];
        decl.mutable = d.mutable;
        decl.span = Some(d.name_span);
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
        self.types
            .expr_types
            .get(&e.span)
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

    // ---- Blocks and statements ---------------------------------------------------

    /// Lowers the block's statements and returns its value.
    fn block(&mut self, b: &ast::Block) -> Result<Operand> {
        let tail = b.tail().map(|e| e.span);
        let mut value = Operand::unit();
        self.drop_scopes.push(Vec::new());
        for stmt in &b.stmts {
            // Statements made for it (like a `let` binding reading its
            // value) point at it.
            let saved = std::mem::replace(&mut self.span, stmt.span);
            // An expression statement's temporaries are dropped at its end;
            // a `let`'s live to the end of the block (as Rust extends those
            // a reference in it holds).
            let own_scope = !matches!(stmt.kind, StmtKind::Let(_));
            if own_scope {
                self.drop_scopes.push(Vec::new());
            }
            let r = self.stmt(stmt, tail, &mut value);
            if own_scope {
                let (v, escaped) = self.escape(std::mem::replace(&mut value, Operand::unit()));
                value = v;
                self.pop_scope();
                self.adopt(escaped);
            }
            self.span = saved;
            r?;
        }
        let (value, escaped) = self.escape(value);
        self.pop_scope();
        self.adopt(escaped);
        Ok(value)
    }

    fn stmt(
        &mut self,
        stmt: &ast::Stmt,
        tail: Option<oxeon_diagnostics::Span>,
        value: &mut Operand,
    ) -> Result<()> {
        {
            match &stmt.kind {
                StmtKind::Let(l) => self.let_stmt(l)?,
                StmtKind::Expr { expr, .. } if Some(expr.span) == tail => {
                    *value = self.expr(expr)?;
                }
                StmtKind::Expr { expr, .. } => {
                    self.expr(expr)?;
                }
                StmtKind::Item(_) | StmtKind::Empty => {}
            }
        }
        Ok(())
    }

    fn let_stmt(&mut self, l: &ast::LetStmt) -> Result<()> {
        match &l.pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } if l.else_block.is_none() => {
                // The initializer can't see the new variable, so lower it first.
                let init = match &l.init {
                    Some(init) => Some(self.expr(init)?),
                    None => None,
                };
                let local = self.bind(name)?;
                if let Some(init) = init {
                    // Reading the value happens here: point at it.
                    if let Some(e) = &l.init {
                        self.span = e.span;
                    }
                    self.assign_as(
                        Place::local(local),
                        Rvalue::Use(init),
                        StatementKind::Binding,
                    );
                }
                Ok(())
            }
            PatKind::Wild if l.else_block.is_none() => {
                if let Some(init) = &l.init {
                    self.expr(init)?;
                }
                Ok(())
            }
            _ => {
                let init = l
                    .init
                    .as_ref()
                    .ok_or("declares a pattern without a value")?;
                let ty = self.ty(init)?;
                let place = self.place_or_temp(init)?;
                // `let PAT = value else { diverge };`: the `else` runs when
                // the pattern doesn't match. Without `else` the pattern can't
                // fail (the type checker accepted it).
                let fail = self.new_block();
                self.test(&l.pat, place.clone(), ty.clone(), fail)?;
                let matched = self.current;
                self.current = fail;
                if let Some(else_block) = &l.else_block {
                    self.block(else_block)?;
                }
                self.terminate(Terminator::Unreachable);
                self.current = matched;
                self.bind_pat(&l.pat, place, ty)
            }
        }
    }

    // ---- Expressions -------------------------------------------------------------

    /// Lowers an expression; where the type checker recorded a coercion to
    /// `&dyn Trait`, the value becomes a fat pointer.
    fn expr(&mut self, e: &ast::Expr) -> Result<Operand> {
        // Statements made for this expression point at it.
        let saved = std::mem::replace(&mut self.span, e.span);
        let value = self.expr_value(e);
        self.span = saved;
        let mut value = value?;
        // A function, or a closure capturing nothing, as a `fn` pointer.
        if self.types.fn_pointers.contains(&e.span) {
            let f = self.ty(e)?;
            return Ok(self.rvalue_temp(
                Ty::FnPtr(Vec::new(), Box::new(Ty::Unit)),
                Rvalue::FnPointer(f),
            ));
        }
        // `&res` passed as `&T`: look through the outer references.
        if let Some(&n) = self.types.deref_coercions.get(&e.span) {
            let mut ty = self.ty(e)?;
            for _ in 0..n {
                let Ty::Ref(mutable, inner) = ty else {
                    return Err("looks through something that isn't a reference".to_owned());
                };
                let t = self.temp(Ty::Ref(mutable, inner.clone()));
                self.assign(Place::local(t), Rvalue::Use(value));
                let mut place = Place::local(t);
                place.projection.push(Projection::Deref);
                // `&Box<T>` as `&T`: borrow what the box holds (`&**t`),
                // rather than copying the box out from behind the reference.
                if let Ty::Box(held) = *inner {
                    place.projection.push(Projection::Deref);
                    let r = self.temp(Ty::Ref(mutable, held.clone()));
                    self.assign(Place::local(r), Rvalue::Ref(mutable, place));
                    value = Operand::Copy(Place::local(r));
                    ty = Ty::Ref(mutable, held);
                    continue;
                }
                value = Operand::Copy(place);
                ty = *inner;
            }
        }
        // `&String` passed as `&str`: its text.
        if self.types.string_derefs.contains(&e.span) {
            value = self.as_str(value)?;
        }
        // `&Vec<T>` or `&[T; N]` passed as `&[T]`: its address and length.
        if let Some(&from) = self.types.slice_coercions.get(&e.span) {
            let Ty::Ref(m, inner) = self.ty(e)? else {
                return Err("takes a slice of something that isn't a reference".to_owned());
            };
            let r = self.temp(Ty::Ref(m, inner.clone()));
            self.assign(Place::local(r), Rvalue::Use(value));
            let usize_ty = Ty::Int(IntTy::Usize);
            let (ptr, len, elem) = match (from, *inner) {
                (SliceFrom::Vec, Ty::Adt(_, args)) if args.len() == 1 => {
                    let mut p = Place::local(r);
                    p.projection.push(Projection::Deref);
                    (
                        Operand::Copy(Self::field_place(&p, "ptr", usize_ty.clone())),
                        Operand::Copy(Self::field_place(&p, "len", usize_ty)),
                        args[0].clone(),
                    )
                }
                (SliceFrom::Array(n), Ty::Array(t, _)) => (
                    Operand::Copy(Place::local(r)),
                    Self::int_const(usize_ty, n as u128),
                    *t,
                ),
                _ => return Err("takes a slice of something it can't".to_owned()),
            };
            value = self.slice_value(ptr, len, elem, m);
        }
        let Some((ty, trait_def)) = self.types.dyn_coercions.get(&e.span).cloned() else {
            return Ok(value);
        };
        let ty = self.types.normalize(&ty.subst(&self.subst));
        // A `Box<T>` becomes a `Box<dyn Trait>`; a reference a `&dyn Trait`.
        let dyn_ty = match self.ty(e)? {
            Ty::Box(_) => Ty::Box(Box::new(Ty::Dyn(trait_def))),
            _ => Ty::Ref(false, Box::new(Ty::Dyn(trait_def))),
        };
        Ok(self.rvalue_temp(
            dyn_ty,
            Rvalue::MakeDyn {
                value,
                ty,
                trait_def,
            },
        ))
    }

    fn expr_value(&mut self, e: &ast::Expr) -> Result<Operand> {
        let ty = self.ty(e)?;
        match &e.kind {
            ExprKind::Lit(lit) if lit.kind == LitKind::Str => {
                let text = oxeon_syntax::lit::unescape_str(&lit.text)
                    .ok_or("uses a string literal it can't read")?;
                Ok(self.rvalue_temp(ty, Rvalue::StrLit(text)))
            }
            ExprKind::Lit(lit) => self.lit(lit, ty),
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Path(path) => self.path(path, &ty),
            ExprKind::Unary {
                op: UnaryOp::Deref, ..
            }
            | ExprKind::Field { .. } => Ok(Operand::Copy(self.place(e)?)),
            // `-v` on a struct: `Neg::neg(v)`.
            ExprKind::Unary { expr, .. } if self.types.operator_methods.contains_key(&e.span) => {
                let def = self.types.operator_methods[&e.span];
                let v = self.expr(expr)?;
                Ok(self.call(def, vec![v], ty, e.span))
            }
            ExprKind::Unary { op, expr } => {
                let v = self.expr(expr)?;
                Ok(self.rvalue_temp(ty, Rvalue::Unary(*op, v)))
            }
            // `a + b` on a struct: `Add::add(a, b)`.
            ExprKind::Binary { lhs, rhs, .. }
                if self.types.operator_methods.contains_key(&e.span) =>
            {
                let def = self.types.operator_methods[&e.span];
                let a = self.expr(lhs)?;
                let b = self.expr(rhs)?;
                Ok(self.call(def, vec![a, b], ty, e.span))
            }
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinaryOp::And | BinaryOp::Or => self.short_circuit(*op, lhs, rhs),
                // `==` and `<` on structs, enums, tuples and lists: field
                // by field, as `#[derive(PartialEq, PartialOrd)]` does.
                BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Le
                | BinaryOp::Gt
                | BinaryOp::Ge
                    if !Self::is_scalar(strip_refs(&self.ty(lhs)?)) =>
                {
                    self.compare(*op, lhs, rhs)
                }
                _ => {
                    let a = self.scalar_operand(lhs)?;
                    let b = self.scalar_operand(rhs)?;
                    Ok(self.rvalue_temp(ty, Rvalue::Binary(*op, a, b)))
                }
            },
            ExprKind::Assign { lhs, rhs } => {
                let v = self.expr(rhs)?;
                let place = self.place_for_write(lhs)?;
                self.assign_as(place, Rvalue::Use(v), StatementKind::User);
                Ok(Operand::unit())
            }
            // `a += b` on a struct: `AddAssign::add_assign(&mut a, b)`.
            ExprKind::AssignOp { lhs, rhs, .. }
                if self.types.operator_methods.contains_key(&e.span) =>
            {
                let def = self.types.operator_methods[&e.span];
                let v = self.expr(rhs)?;
                let place = self.place_for_write(lhs)?;
                let target = Ty::Ref(true, Box::new(self.ty(lhs)?));
                let r = self.temp(target);
                self.assign_as(
                    Place::local(r),
                    Rvalue::Ref(true, place),
                    StatementKind::TwoPhaseBorrow,
                );
                self.call(
                    def,
                    vec![Operand::Copy(Place::local(r)), v],
                    Ty::Unit,
                    e.span,
                );
                Ok(Operand::unit())
            }
            ExprKind::AssignOp { op, lhs, rhs } => {
                let v = self.scalar_operand(rhs)?;
                let place = self.place_for_write(lhs)?;
                let place_ty = self.ty(lhs)?;
                let combined = self.rvalue_temp(
                    place_ty,
                    Rvalue::Binary(*op, Operand::Copy(place.clone()), v),
                );
                self.assign_as(place, Rvalue::Use(combined), StatementKind::User);
                Ok(Operand::unit())
            }
            // `f as fn(..)`: the operand is already the pointer.
            ExprKind::Cast { expr, .. } if matches!(ty, Ty::FnPtr(..)) => self.expr(expr),
            ExprKind::Cast { expr, .. } => {
                let v = self.expr(expr)?;
                Ok(self.rvalue_temp(ty.clone(), Rvalue::Cast(v, ty)))
            }
            ExprKind::Call { func, args } if matches!(self.ty(func)?, Ty::Closure(..)) => {
                let Ty::Closure(id, generics) = self.ty(func)? else {
                    unreachable!("matched above")
                };
                let closure = self.place_or_temp(func)?;
                let mut operands = vec![Operand::Copy(closure)];
                for a in args {
                    operands.push(self.expr(a)?);
                }
                let dest = self.temp(ty);
                let target = self.new_block();
                self.terminate(Terminator::CallClosure {
                    closure: id,
                    generics,
                    args: operands,
                    dest: Place::local(dest),
                    target,
                });
                self.current = target;
                Ok(Operand::Copy(Place::local(dest)))
            }
            // A call through a `fn` pointer (or a reference to one).
            ExprKind::Call { func, args }
                if matches!(strip_refs(&self.ty(func)?), Ty::FnPtr(..)) =>
            {
                let mut f = self.expr(func)?;
                let mut fty = self.ty(func)?;
                while let Ty::Ref(_, inner) = fty {
                    let mut place = Place::local(self.temp_of(Ty::Ref(false, inner.clone()), f));
                    place.projection.push(Projection::Deref);
                    f = Operand::Copy(place);
                    fty = *inner;
                }
                let mut operands = Vec::new();
                for a in args {
                    operands.push(self.expr(a)?);
                }
                let dest = self.temp(ty);
                let target = self.new_block();
                self.terminate(Terminator::CallPointer {
                    func: f,
                    args: operands,
                    dest: Place::local(dest),
                    target,
                });
                self.current = target;
                Ok(Operand::Copy(Place::local(dest)))
            }
            // A function held in a variable (`f(x)` for an `f: F` that is
            // `i32::abs`): a direct call of that function.
            ExprKind::Call { func, args }
                if matches!(strip_refs(&self.ty(func)?), Ty::FnDef(..))
                    && !self.names_function(func) =>
            {
                let Ty::FnDef(def, type_args) = strip_refs(&self.ty(func)?).clone() else {
                    unreachable!("matched above")
                };
                self.expr(func)?;
                if let Some(kind) = self.constructor(def) {
                    let mut fields = Vec::new();
                    for (i, a) in args.iter().enumerate() {
                        fields.push((i.to_string(), self.expr(a)?));
                    }
                    return Ok(self.rvalue_temp(ty, Rvalue::Aggregate(kind, fields)));
                }
                let args = args
                    .iter()
                    .map(|a| self.expr(a))
                    .collect::<Result<Vec<_>>>()?;
                Ok(self.call_with(def, type_args, args, ty))
            }
            ExprKind::Call { func, args } => {
                let ExprKind::Path(path) = &func.kind else {
                    return Err("calls something that isn't a function name".to_owned());
                };
                // `T::make(..)` on a generic parameter: the checker found
                // the bound's method.
                let assoc = || {
                    let last = path.segments.last()?;
                    self.types
                        .member_refs
                        .iter()
                        .find(|r| r.span == last.ident.span)
                        .map(|r| r.def)
                };
                // `i64::from(x)`: the `From` impl the checker picked for `x`.
                let def = self
                    .types
                    .call_overrides
                    .get(&e.span)
                    .copied()
                    .or_else(|| self.path_def(path))
                    .or_else(assoc)
                    .ok_or("calls a function that isn't defined in this file")?;
                if let Some(op) = self.random_range(def, args, ty.clone(), e.span) {
                    return op;
                }
                // A `&str` is its address and length, side by side.
                match (self.res.def(def).parent, self.res.def(def).name.as_str()) {
                    (None, "__str_ptr" | "__str_len") => {
                        let field = if self.res.def(def).name == "__str_ptr" {
                            "ptr"
                        } else {
                            "len"
                        };
                        let s = self.expr(&args[0])?;
                        let t = self.temp(Ty::Ref(false, Box::new(Ty::Str)));
                        self.assign(Place::local(t), Rvalue::Use(s));
                        return Ok(Operand::Copy(Self::field_place(
                            &Place::local(t),
                            field,
                            Ty::Int(IntTy::Usize),
                        )));
                    }
                    // `drop_in_place::<T>`'s body: `T`'s drop, then its
                    // fields'.
                    (None, "__drop_glue") => {
                        let p = self.expr(&args[0])?;
                        let t = self
                            .types
                            .call_type_args
                            .get(&e.span)
                            .and_then(|a| a.first())
                            .map(|t| self.types.normalize(&t.subst(&self.subst)))
                            .ok_or("drops a value of unknown type")?;
                        return self.drop_glue(p, &t);
                    }
                    // `mem::forget`: the value is moved in, and nothing
                    // drops it.
                    (None, "__forget") => {
                        let v = self.expr(&args[0])?;
                        if let Operand::Copy(place) = &v {
                            let t = crate::place_ty_in(&self.locals, place);
                            let kept = self.new_local_unscoped(t, None);
                            self.assign(Place::local(kept), Rvalue::Use(v));
                        }
                        return Ok(Operand::unit());
                    }
                    // A `HashMap` key's hash, from its fields.
                    (None, "__hash") => {
                        let (place, ty) = self.arg_place(&args[0])?;
                        return self.hash_place(place, &ty);
                    }
                    // A key equal to the one looked up (a `String` to a
                    // `&str`, too).
                    (None, "__key_eq") => {
                        let (a, at) = self.arg_place(&args[0])?;
                        let (b, bt) = self.arg_place(&args[1])?;
                        return self.key_eq(a, &at, b, &bt);
                    }
                    (None, "__str_from" | "__slice_from" | "__slice_from_mut") => {
                        let ptr = self.expr(&args[0])?;
                        let len = self.expr(&args[1])?;
                        return Ok(self.rvalue_temp(
                            ty,
                            Rvalue::Aggregate(
                                AggregateKind::Tuple,
                                vec![("ptr".to_owned(), ptr), ("len".to_owned(), len)],
                            ),
                        ));
                    }
                    _ => {}
                }
                if let Some(kind) = self.intrinsic(def, e.span) {
                    let mut operands = Vec::new();
                    for a in args {
                        operands.push(self.expr(a)?);
                    }
                    return Ok(self.intrinsic_call(kind, operands, ty));
                }
                if let Some(kind) = self.constructor(def) {
                    // `Point(1, 2)`, `Shape::Circle(r)`
                    let mut fields = Vec::new();
                    for (i, a) in args.iter().enumerate() {
                        fields.push((i.to_string(), self.expr(a)?));
                    }
                    return Ok(self.rvalue_temp(ty, Rvalue::Aggregate(kind, fields)));
                }
                let args = args
                    .iter()
                    .map(|a| self.expr(a))
                    .collect::<Result<Vec<_>>>()?;
                Ok(self.call(def, args, ty, e.span))
            }
            // `str`'s method on a `String`: on its text.
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } if self.types.string_methods.contains(&e.span) => {
                let mut place = self.place_or_temp(receiver)?;
                let mut rty = self.ty(receiver)?;
                while let Ty::Ref(_, inner) = rty {
                    place.projection.push(Projection::Deref);
                    rty = *inner;
                }
                let r = self.rvalue_temp(Ty::Ref(false, Box::new(rty)), Rvalue::Ref(false, place));
                let text = self.as_str(r)?;
                let def = self
                    .types
                    .member_refs
                    .iter()
                    .find(|r| r.span == method.span)
                    .map(|r| r.def)
                    .ok_or("calls a `str` method it can't find")?;
                let mut ops = vec![text];
                for a in args {
                    ops.push(self.expr(a)?);
                }
                Ok(self.call(def, ops, ty, e.span))
            }
            // A method of an array: `Vec`'s, on a copy of it.
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } if self.types.array_methods.contains(&e.span) => {
                self.array_method(receiver, method, args, ty, e.span)
            }
            // `x.into()`: the target's `from`, or `x` itself.
            ExprKind::MethodCall { receiver, .. }
                if self.types.into_calls.contains_key(&e.span) =>
            {
                let value = self.expr(receiver)?;
                match self.types.into_calls[&e.span].clone() {
                    None => Ok(value),
                    Some((from, type_args)) => {
                        let type_args = type_args
                            .iter()
                            .map(|t| self.types.normalize(&t.subst(&self.subst)))
                            .collect();
                        Ok(self.call_with(from, type_args, vec![value], ty))
                    }
                }
            }
            // `p.to_string()` with `impl fmt::Display for P`.
            ExprKind::MethodCall { receiver, .. }
                if self.types.display_strings.contains(&e.span) =>
            {
                let mut place = self.place_or_temp(receiver)?;
                let mut rty = self.ty(receiver)?;
                while let Ty::Ref(_, inner) = rty {
                    place.projection.push(Projection::Deref);
                    rty = *inner;
                }
                self.fmt_text(&place, &rty, false, &format::Spec::default())?
                    .ok_or_else(|| "calls `to_string` on a type without `Display`".to_owned())
            }
            // `a.cmp(&b)`, `a.partial_cmp(&b)`: as `<` compares.
            ExprKind::MethodCall { receiver, args, .. }
                if self.types.builtin_cmps.contains_key(&e.span) =>
            {
                let partial = self.types.builtin_cmps[&e.span];
                let mut a = self.place_or_temp(receiver)?;
                let mut rty = self.ty(receiver)?;
                while let Ty::Ref(_, inner) = rty.clone()
                    && !matches!(*inner, Ty::Str | Ty::Slice(_))
                {
                    a.projection.push(Projection::Deref);
                    rty = *inner;
                }
                // `&b` (or `&&b`, ..): down to the same type as `a`.
                let other = self.expr(&args[0])?;
                let mut other_ty = self.ty(&args[0])?;
                let mut b = Place::local(self.temp_of(other_ty.clone(), other));
                while other_ty != rty {
                    let Ty::Ref(_, inner) = other_ty else { break };
                    b.projection.push(Projection::Deref);
                    other_ty = *inner;
                }
                let c = self.cmp_places(a, b, &rty)?;
                let helper = self.cmp_helper(if partial {
                    "partial_ordering_from_sign"
                } else {
                    "ordering_from_sign"
                })?;
                Ok(self.call_with(helper, Vec::new(), vec![c], ty))
            }
            // `x.clone()` of a type without a `clone` method: a copy, as
            // `#[derive(Clone)]` makes.
            ExprKind::MethodCall { receiver, .. } if self.types.clones.contains(&e.span) => {
                let mut place = self.place_or_temp(receiver)?;
                let mut rty = self.ty(receiver)?;
                while rty != ty {
                    let Ty::Ref(_, inner) = rty else { break };
                    place.projection.push(Projection::Deref);
                    rty = *inner;
                }
                self.clone_place(place, &ty)
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                let def = self
                    .types
                    .member_refs
                    .iter()
                    .find(|r| r.span == method.span)
                    .map(|r| r.def)
                    .ok_or_else(|| {
                        format!(
                            "calls the method `{}`, which isn't defined in this file",
                            method.name
                        )
                    })?;
                if let Some(host) = self.host_method(def) {
                    return self.host_command(host, receiver, args, ty, e.span);
                }
                // The receiver's references and boxes, outermost first, down
                // to the value the method is on (or a `dyn Trait`).
                let receiver_ty = self.ty(receiver)?;
                let mut layers = Vec::new();
                let mut target = receiver_ty.clone();
                while let Ty::Ref(_, inner) | Ty::Box(inner) = &target {
                    layers.push(target.clone());
                    target = (**inner).clone();
                }
                // `&self`/`&mut self` (with `Some(mutable)`), or `self`.
                let by_ref = match self.self_ty(def) {
                    Some(Ty::Ref(m, _)) => Some(m),
                    _ => None,
                };
                // Through exactly one reference: the receiver is that
                // reference. Otherwise borrow the value behind the layers
                // (`&**b`), which for a `dyn Trait` is the same fat pointer;
                // or, for `self`, read it from there.
                let receiver_op = match (layers.as_slice(), by_ref) {
                    // `x.f()` with `&self` on a `&T`: the reference itself.
                    // (With `self`, the value is read from behind it, below.)
                    ([Ty::Ref(..)], Some(_)) => self.expr(receiver)?,
                    ([], None) => self.expr(receiver)?,
                    (_, by_ref) => {
                        let mut place = self.place_or_temp(receiver)?;
                        for _ in &layers {
                            place.projection.push(Projection::Deref);
                        }
                        match by_ref {
                            Some(m) => {
                                let r = self.temp(Ty::Ref(m, Box::new(target.clone())));
                                let kind = if m {
                                    StatementKind::TwoPhaseBorrow
                                } else {
                                    StatementKind::Temp
                                };
                                self.assign_as(Place::local(r), Rvalue::Ref(m, place), kind);
                                Operand::Copy(Place::local(r))
                            }
                            None => Operand::Copy(place),
                        }
                    }
                };
                let mut operands = vec![receiver_op];
                for a in args {
                    operands.push(self.expr(a)?);
                }
                // A method of a `dyn Trait`: through its method table.
                if let Ty::Dyn(trait_def) = target {
                    let method = self
                        .traits
                        .get(&trait_def)
                        .and_then(|ms| ms.iter().position(|m| *m == def))
                        .ok_or("calls a `dyn` method it can't find")?;
                    let dest = self.temp(ty);
                    let target = self.new_block();
                    self.terminate(Terminator::CallDyn {
                        trait_def,
                        method,
                        args: operands,
                        dest: Place::local(dest),
                        target,
                    });
                    self.current = target;
                    return Ok(Operand::Copy(Place::local(dest)));
                }
                Ok(self.call(def, operands, ty, e.span))
            }
            ExprKind::Block { label: None, block }
            | ExprKind::Unsafe(block)
            | ExprKind::Const(block) => self.block(block),
            ExprKind::If { cond, then, else_ } => {
                if let ExprKind::Let { pat, expr } = &cond.kind {
                    return self.if_let(pat, expr, then, else_.as_deref(), ty);
                }
                self.if_expr(cond, then, else_.as_deref(), ty)
            }
            ExprKind::While { label, cond, body } => {
                if let ExprKind::Let { pat, expr } = &cond.kind {
                    return self.while_let(label.as_ref(), pat, expr, body);
                }
                self.while_loop(label.as_ref(), cond, body)
            }
            ExprKind::Loop { label, body } => self.loop_expr(label.as_ref(), body, ty),
            ExprKind::For {
                label,
                pat,
                iter,
                body,
            } => match self.query_of(iter) {
                Some(q) => self.for_query(label.as_ref(), pat, q, body),
                // `for i in a..b`: a counting loop, not `Range::next` calls.
                None if matches!(
                    iter.kind,
                    ExprKind::Range {
                        start: Some(_),
                        end: Some(_),
                        ..
                    }
                ) =>
                {
                    self.for_range(label.as_ref(), pat, iter, body)
                }
                None if self.types.for_iter_methods.contains_key(&iter.span) => {
                    self.for_into_iter(label.as_ref(), pat, iter, body)
                }
                None if self.vec_elem(&self.ty(iter)?).is_some() => {
                    self.for_vec(label.as_ref(), pat, iter, body)
                }
                None if matches!(strip_refs(&self.ty(iter)?), Ty::Array(..)) => {
                    self.for_array(label.as_ref(), pat, iter, body)
                }
                None if matches!(strip_refs(&self.ty(iter)?), Ty::Slice(_)) => {
                    let mutable = matches!(self.ty(iter)?, Ty::Ref(true, _));
                    let (ptr, len, elem) = self.seq_parts(iter, mutable)?;
                    self.for_elements(label.as_ref(), pat, ptr, len, elem, Some(mutable), body)
                }
                None if self.iterator_of(iter).is_some() => {
                    self.for_iterator(label.as_ref(), pat, iter, body)
                }
                None => self.for_range(label.as_ref(), pat, iter, body),
            },
            ExprKind::Break { label, value } => {
                let frame = self.frame(label.as_ref())?;
                if let Some(v) = value {
                    let v = self.expr(v)?;
                    if let Some(result) = self.loops[frame].result {
                        self.assign(Place::local(result), Rvalue::Use(v));
                    }
                }
                let target = self.loops[frame].break_to;
                let depth = self.loops[frame].depth;
                self.drop_scopes_from(depth);
                self.goto(target);
                self.unreachable_continuation();
                Ok(Operand::unit())
            }
            ExprKind::Continue { label } => {
                let frame = self.frame(label.as_ref())?;
                let target = self.loops[frame].continue_to;
                let depth = self.loops[frame].depth;
                self.drop_scopes_from(depth);
                self.goto(target);
                self.unreachable_continuation();
                Ok(Operand::unit())
            }
            ExprKind::Return(value) => {
                if let Some(v) = value {
                    let v = self.expr(v)?;
                    if has_value(&self.locals[self.ret_local.index()].ty) {
                        self.assign(Place::local(self.ret_local), Rvalue::Use(v));
                    }
                }
                self.drop_scopes_from(0);
                self.terminate(Terminator::Return);
                self.unreachable_continuation();
                Ok(Operand::unit())
            }
            ExprKind::Block { label: Some(_), .. } => Err("uses a labeled block".to_owned()),
            ExprKind::Struct { path, fields, base } => {
                if base.is_some() {
                    return Err("uses `..` in a struct expression".to_owned());
                }
                let def = self
                    .path_def(path)
                    .ok_or("builds a struct that isn't defined in this file")?;
                let kind = self
                    .constructor(def)
                    .ok_or("builds a struct it can't lay out")?;
                let mut values = Vec::new();
                for f in fields {
                    let v = match &f.value {
                        Some(v) => self.expr(v)?,
                        // Shorthand `Point { x }` uses the variable `x`.
                        None => {
                            let var = self
                                .res
                                .def_at(f.name.span.start)
                                .and_then(|d| self.vars.get(&d).copied())
                                .ok_or("uses a shorthand field it can't resolve")?;
                            Operand::Copy(Place::local(var))
                        }
                    };
                    values.push((f.name.name.clone(), v));
                }
                Ok(self.rvalue_temp(ty, Rvalue::Aggregate(kind, values)))
            }
            ExprKind::Index { .. } => Ok(Operand::Copy(self.place(e)?)),
            ExprKind::Ref { mutability, expr } => {
                let m = *mutability == ast::Mutability::Mut;
                // `&v[a..b]`: a slice.
                if let ExprKind::Index { expr: base, index } = &expr.kind
                    && matches!(index.kind, ExprKind::Range { .. })
                {
                    let saved = std::mem::replace(&mut self.writing, m);
                    let r = self.range_slice(base, index, m, ty);
                    self.writing = saved;
                    return r;
                }
                let saved = std::mem::replace(&mut self.writing, m);
                let place = self.place_or_temp(expr);
                self.writing = saved;
                let place = place?;
                Ok(self.rvalue_temp(ty, Rvalue::Ref(m, place)))
            }
            ExprKind::Match { scrutinee, arms } => self.match_expr(scrutinee, arms, ty),
            ExprKind::Closure(_) => {
                let id = e.span.start;
                let info = self
                    .types
                    .closures
                    .get(&id)
                    .ok_or("has an untyped closure")?
                    .clone();
                let mut fields = Vec::new();
                for (i, capture) in info.captures.iter().enumerate() {
                    let place = match (self.vars.get(&capture.def), self.captured.get(&capture.def))
                    {
                        (Some(&local), _) => Place::local(local),
                        (None, Some(place)) => place.clone(),
                        (None, None) => return Err("captures a variable it can't find".to_owned()),
                    };
                    use oxeon_types::check::CaptureMode;
                    let value = match capture.mode {
                        CaptureMode::Value => Operand::Copy(place),
                        mode => {
                            let m = mode == CaptureMode::Mut;
                            let ty = self
                                .types
                                .normalize(&capture.stored_ty().subst(&self.subst));
                            self.rvalue_temp(ty, Rvalue::Ref(m, place))
                        }
                    };
                    fields.push((i.to_string(), value));
                }
                Ok(self.rvalue_temp(ty, Rvalue::Aggregate(AggregateKind::Closure(id), fields)))
            }
            // Panicking stops the program: the host gets the message, then
            // the call traps.
            ExprKind::MacroCall(ast::MacroCall {
                path,
                args: Some(ast::MacroArgs::Format(f)),
                ..
            }) if f.level == format::Level::Panic => {
                let name = path.segments.last().map_or("", |s| s.ident.name.as_str());
                let prefix = match name {
                    "unreachable" => "internal error: entered unreachable code",
                    "todo" => "not yet implemented",
                    "unimplemented" => "not implemented",
                    _ if f.pieces.is_empty() => "explicit panic",
                    _ => "",
                };
                let mut out = LogArgs::default();
                out.text(prefix);
                if !prefix.is_empty() && !f.pieces.is_empty() {
                    out.text(": ");
                }
                self.format_pieces(&f.pieces, &f.args, &mut out)?;
                self.panic(out, e.span);
                Ok(Operand::unit())
            }
            // `assert!(cond, ..)`: panics with the message unless `cond`.
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(ast::MacroArgs::Format(f)),
                ..
            }) if f.level == format::Level::Assert => {
                let (cond, args) = f
                    .args
                    .split_last()
                    .ok_or("uses `assert!` without a condition")?;
                let ok = self.expr(cond)?;
                let good = self.new_block();
                let bad = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: ok,
                    targets: vec![(0, bad)],
                    otherwise: good,
                });
                self.current = bad;
                let mut out = LogArgs::default();
                self.format_pieces(&f.pieces, args, &mut out)?;
                self.panic(out, e.span);
                self.current = good;
                Ok(Operand::unit())
            }
            // `assert_eq!(a, b, ..)` and `assert_ne!`: compares them once, and
            // panics with both, as `{:?}`, as Rust does.
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(ast::MacroArgs::Format(f)),
                ..
            }) if matches!(f.level, format::Level::AssertEq | format::Level::AssertNe) => {
                let n = f.args.len();
                if n < 2 {
                    return Err("uses `assert_eq!` without two values".to_owned());
                }
                let (message_args, operands) = f.args.split_at(n - 2);
                let mut sides = Vec::new();
                for side in operands {
                    let mut place = self.place_or_temp(side)?;
                    let mut ty = self.ty(side)?;
                    // Down to a `&str` (text compares through it), or a value.
                    while let Ty::Ref(_, inner) = ty.clone()
                        && !matches!(*inner, Ty::Str | Ty::Slice(_))
                    {
                        place.projection.push(Projection::Deref);
                        ty = *inner;
                    }
                    sides.push((place, ty));
                }
                let (mut a, mut ty) = sides[0].clone();
                let (mut b, bty) = sides[1].clone();
                // `assert_eq!(name, "bob")`: a `String` with text.
                if self.text_pair(&ty, &bty) {
                    a = self.text_place(a, &ty)?;
                    b = self.text_place(b, &bty)?;
                    ty = Ty::Ref(false, Box::new(Ty::Str));
                }
                let equal = self.eq_places(a.clone(), b.clone(), &ty)?;
                let eq = f.level == format::Level::AssertEq;
                let good = self.new_block();
                let bad = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: equal,
                    targets: vec![(u128::from(eq), good)],
                    otherwise: bad,
                });
                self.current = bad;
                let mut out = LogArgs::default();
                out.text(if eq {
                    "assertion `left == right` failed"
                } else {
                    "assertion `left != right` failed"
                });
                if !f.pieces.is_empty() {
                    out.text(": ");
                    self.format_pieces(&f.pieces, message_args, &mut out)?;
                }
                let debug = format::Spec {
                    kind: format::Kind::Debug,
                    ..format::Spec::default()
                };
                out.text("\n  left: ");
                self.log_value(a, &ty, &debug, 0, &mut out)?;
                out.text("\n right: ");
                self.log_value(b, &ty, &debug, 0, &mut out)?;
                self.panic(out, e.span);
                self.current = good;
                Ok(Operand::unit())
            }
            // `write!(f, ..)`: the text, as `format!` makes it, written to
            // the `Formatter` (the macro's last argument).
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(ast::MacroArgs::Format(f)),
                ..
            }) if f.level == format::Level::Write => {
                let (dest, args) = f
                    .args
                    .split_last()
                    .ok_or("uses `write!` without a destination")?;
                let text = self.format_string(&f.pieces, args)?;
                let string_ty = self.locals[match &text {
                    Operand::Copy(p) => p.local.index(),
                    _ => return Err("uses `write!` without `String`".to_owned()),
                }]
                .ty
                .clone();
                let Operand::Copy(text_place) = text else {
                    unreachable!("checked above")
                };
                let r = self.rvalue_temp(
                    Ty::Ref(false, Box::new(string_ty)),
                    Rvalue::Ref(false, text_place),
                );
                let s = self.as_str(r)?;
                let formatter = self.std_item("fmt", "Formatter", DefKind::Struct)?;
                let dest_ty = self.ty(dest)?;
                let mut inner = &dest_ty;
                while let Ty::Ref(_, t) = inner {
                    inner = t;
                }
                let owner = match inner {
                    Ty::Adt(d, _) => *d,
                    _ => {
                        return Err(
                            "uses `write!` into something that isn't a `fmt::Write`".to_owned()
                        );
                    }
                };
                if owner == formatter {
                    let dest = self.expr(dest)?;
                    let write_str = self.method_of(formatter, "write_str")?;
                    return Ok(self.call_with(write_str, Vec::new(), vec![dest, s], ty));
                }
                // `write!(s, ..)` on a `String`: its `fmt::Write::write_str`,
                // with `&mut s` as Rust's method call takes it.
                let dest = if matches!(dest_ty, Ty::Ref(..)) {
                    self.expr(dest)?
                } else {
                    let place = self.place(dest)?;
                    self.rvalue_temp(
                        Ty::Ref(true, Box::new(dest_ty.clone())),
                        Rvalue::Ref(true, place),
                    )
                };
                let write_str = self.method_of(owner, "write_str")?;
                Ok(self.call_with(write_str, Vec::new(), vec![dest, s], ty))
            }
            // `format!`: the host fills in the message and puts the text on
            // the heap; it becomes a `String`.
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(ast::MacroArgs::Format(f)),
                ..
            }) if f.level == format::Level::Format => {
                let mut out = LogArgs::default();
                self.format_pieces(&f.pieces, &f.args, &mut out)?;
                let site = format::Site {
                    level: format::Level::Format,
                    pieces: out.pieces,
                    span: None,
                };
                let kinds = out.kinds;
                let bits = self.host_call(
                    HostFn::Log { site, kinds },
                    out.operands,
                    Ty::Int(IntTy::U64),
                );
                let Ty::Adt(string_def, _) = &ty else {
                    return Err("uses `format!` without `String`".to_owned());
                };
                let from = self.method_of(*string_def, "from_host_text")?;
                Ok(self.call_with(from, Vec::new(), vec![bits], ty))
            }
            ExprKind::MacroCall(ast::MacroCall {
                path,
                args: Some(ast::MacroArgs::Format(f)),
                ..
            }) => {
                // `println!` ends its line; `print!` doesn't.
                let name = path.segments.last().map_or("", |s| s.ident.name.as_str());
                let line = matches!(name, "println" | "eprintln");
                self.log_macro(f.level, &f.pieces, &f.args, line)
            }
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(args), ..
            }) => self.vec_macro(e, args),
            ExprKind::MacroCall(m) => Err(format!(
                "calls the macro `{}!`",
                m.path.segments.last().map_or("", |s| s.ident.name.as_str())
            )),
            ExprKind::Tuple(es) if !es.is_empty() => {
                let mut fields = Vec::new();
                for (i, e) in es.iter().enumerate() {
                    fields.push((i.to_string(), self.expr(e)?));
                }
                Ok(self.rvalue_temp(ty, Rvalue::Aggregate(AggregateKind::Tuple, fields)))
            }
            ExprKind::Tuple(_) => Ok(Operand::unit()),
            // `[a, b, c]`: laid out like a tuple.
            ExprKind::Array(es) => {
                let mut fields = Vec::new();
                for (i, e) in es.iter().enumerate() {
                    fields.push((i.to_string(), self.expr(e)?));
                }
                Ok(self.rvalue_temp(ty, Rvalue::Aggregate(AggregateKind::Tuple, fields)))
            }
            // `[x; n]`: `n` copies of `x`.
            ExprKind::ArrayRepeat { value, .. } => {
                let Ty::Array(elem, n) = ty.clone() else {
                    return Err("builds an array of an unknown type".to_owned());
                };
                let n = Self::array_len(n)?;
                let v = self.expr(value)?;
                let x = self.temp((*elem).clone());
                self.assign(Place::local(x), Rvalue::Use(v));
                if n <= 16 {
                    let fields = (0..n)
                        .map(|i| (i.to_string(), Operand::Copy(Place::local(x))))
                        .collect();
                    return Ok(
                        self.rvalue_temp(ty, Rvalue::Aggregate(AggregateKind::Tuple, fields))
                    );
                }
                // A loop storing `x` in each element.
                let arr = self.temp(ty.clone());
                let usize_ty = Ty::Int(IntTy::Usize);
                let base = self.rvalue_temp(
                    Ty::Ref(true, Box::new(ty)),
                    Rvalue::Ref(true, Place::local(arr)),
                );
                self.count_loop(n, |b, i| {
                    let r = b.intrinsic_call(
                        Intrinsic::ElementRef((*elem).clone()),
                        vec![base.clone(), i],
                        Ty::Ref(true, elem.clone()),
                    );
                    let r_local = b.temp(Ty::Ref(true, elem.clone()));
                    b.assign(Place::local(r_local), Rvalue::Use(r));
                    let mut target = Place::local(r_local);
                    target.projection.push(Projection::Deref);
                    b.assign(target, Rvalue::Use(Operand::Copy(Place::local(x))));
                    Ok(())
                })?;
                let _ = usize_ty;
                Ok(Operand::Copy(Place::local(arr)))
            }
            // A range as a value: the prelude's `Range`, `RangeInclusive`,
            // `RangeFrom`, `RangeTo`, `RangeToInclusive` or `RangeFull`.
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let Ty::Adt(def, _) = ty.clone() else {
                    return Err("uses a range outside a `for` loop".to_owned());
                };
                let mut fields = Vec::new();
                if let Some(start) = start {
                    fields.push(("start".to_owned(), self.expr(start)?));
                }
                if let Some(end) = end {
                    fields.push(("end".to_owned(), self.expr(end)?));
                }
                if *inclusive && start.is_some() && end.is_some() {
                    fields.push(("exhausted".to_owned(), Self::int_const(Ty::Bool, 0)));
                }
                Ok(self.rvalue_temp(ty, Rvalue::Aggregate(AggregateKind::Struct(def), fields)))
            }
            ExprKind::Let { .. } => Err("uses `let` in a condition".to_owned()),
            ExprKind::Try(inner) => self.try_expr(inner, e.span),
            ExprKind::Await(_) | ExprKind::Async { .. } => Err("uses `async`".to_owned()),
        }
    }

    /// Whether a callee names a function (or constructor) itself, rather
    /// than a variable holding one.
    fn names_function(&self, func: &ast::Expr) -> bool {
        let ExprKind::Path(path) = &func.kind else {
            return false;
        };
        !matches!(
            self.path_def(path).map(|d| self.res.def(d).kind),
            Some(DefKind::Local | DefKind::Param)
        )
    }

    /// A call; `span` is the call expression's (for its type arguments).
    fn call(
        &mut self,
        func: DefId,
        args: Vec<Operand>,
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Operand {
        let type_args = self
            .types
            .call_type_args
            .get(&span)
            .map(|args| {
                args.iter()
                    .map(|t| self.types.normalize(&t.subst(&self.subst)))
                    .collect()
            })
            .unwrap_or_default();
        self.call_with(func, type_args, args, ty)
    }

    /// A call with these type arguments.
    fn call_with(
        &mut self,
        func: DefId,
        type_args: Vec<Ty>,
        args: Vec<Operand>,
        ty: Ty,
    ) -> Operand {
        let never = ty == Ty::Never;
        let dest = self.temp(ty);
        let target = (!never).then(|| self.new_block());
        self.terminate(Terminator::Call {
            func,
            type_args,
            args,
            dest: Place::local(dest),
            target,
        });
        match target {
            Some(t) => self.current = t,
            None => self.unreachable_continuation(),
        }
        Operand::Copy(Place::local(dest))
    }

    /// What dropping the value `to_drop` (a `&mut T`) points to does: its
    /// `Drop::drop`, then `drop_in_place` on each field that needs it (the
    /// variant's, for an enum), in order.
    fn drop_glue(&mut self, to_drop: Operand, ty: &Ty) -> Result<Operand> {
        let Operand::Copy(ptr) = to_drop else {
            return Err("drops through something that isn't a reference".to_owned());
        };
        let mut value = ptr.clone();
        value.projection.push(Projection::Deref);
        if let Ty::Adt(d, _) = ty
            && crate::drops::has_drop_impl(self.res, self.types, *d)
        {
            let drop = crate::drops::drop_method(self.res)
                .ok_or("needs `Drop::drop`, which is missing")?;
            self.call_with(
                drop,
                vec![ty.clone()],
                vec![Operand::Copy(ptr.clone())],
                Ty::Unit,
            );
        }
        let drop_in_place = crate::drops::drop_in_place(self.res)
            .ok_or("needs `drop_in_place`, which is missing")?;
        // `drop_in_place::<F>(&mut place)` for a part that needs it.
        let drop_part = |b: &mut Self, place: Place, fty: Ty| {
            if b.drop_cx().needs_drop(&fty, false) {
                let r = b.rvalue_temp(
                    Ty::Ref(true, Box::new(fty.clone())),
                    Rvalue::Ref(true, place),
                );
                b.call_with(drop_in_place, vec![fty], vec![r], Ty::Unit);
            }
        };
        match ty {
            Ty::Adt(d, args) => {
                if let Some(variants) = self.adts.enums.get(d).cloned() {
                    let u32_ty = Ty::Int(IntTy::U32);
                    let discr = self.rvalue_temp(u32_ty, Rvalue::Discriminant(value.clone()));
                    let join = self.new_block();
                    let blocks: Vec<BasicBlock> =
                        variants.iter().map(|_| self.new_block()).collect();
                    self.terminate(Terminator::SwitchInt {
                        discr,
                        targets: blocks
                            .iter()
                            .enumerate()
                            .map(|(i, bb)| (i as u128, *bb))
                            .collect(),
                        otherwise: join,
                    });
                    for ((v, _), bb) in variants.iter().zip(blocks) {
                        self.current = bb;
                        let mut variant = value.clone();
                        variant.projection.push(Projection::Downcast(*v));
                        for (name, fty) in self.adts.fields_in(*v, args).unwrap_or_default() {
                            drop_part(self, Self::field_place(&variant, &name, fty.clone()), fty);
                        }
                        self.goto(join);
                    }
                    self.current = join;
                } else {
                    for (name, fty) in self.adts.fields_in(*d, args).unwrap_or_default() {
                        drop_part(self, Self::field_place(&value, &name, fty.clone()), fty);
                    }
                }
            }
            Ty::Tuple(ts) => {
                for (i, fty) in ts.iter().enumerate() {
                    drop_part(
                        self,
                        Self::field_place(&value, &i.to_string(), fty.clone()),
                        fty.clone(),
                    );
                }
            }
            Ty::Box(inner) => {
                let mut boxed = value.clone();
                boxed.projection.push(Projection::Deref);
                drop_part(self, boxed, (**inner).clone());
            }
            _ => {}
        }
        Ok(Operand::unit())
    }

    fn lit(&mut self, lit: &ast::Lit, ty: Ty) -> Result<Operand> {
        let value = match lit.kind {
            LitKind::Bool => ConstValue::Int(u128::from(lit.text == "true")),
            LitKind::Char => ConstValue::Int(u128::from(
                unescape_char(&lit.text).ok_or("uses a character literal it can't read")? as u32,
            )),
            LitKind::Byte => ConstValue::Int(u128::from(
                unescape_char(lit.text.trim_start_matches('b'))
                    .ok_or("uses a byte literal it can't read")? as u32,
            )),
            LitKind::Int => ConstValue::Int(
                parse_int(&lit.text).ok_or("uses an integer literal it can't read")?,
            ),
            LitKind::Float => {
                let digits: String = lit
                    .text
                    .trim_end_matches("f32")
                    .trim_end_matches("f64")
                    .replace('_', "");
                ConstValue::Float(
                    digits
                        .parse()
                        .map_err(|_| "uses a float literal it can't read")?,
                )
            }
            LitKind::Str | LitKind::ByteStr => return Err("uses a string".to_owned()),
        };
        Ok(Operand::Const(Constant { ty, value }))
    }

    fn path(&mut self, path: &ast::Path, ty: &Ty) -> Result<Operand> {
        if let Some(c) = int_limit(path) {
            return Ok(Operand::Const(c));
        }
        // A function as a value has no runtime value: its type says which
        // function it is.
        if let Ty::FnDef(..) = ty
            && !matches!(
                self.path_def(path).map(|d| self.res.def(d).kind),
                Some(DefKind::Local | DefKind::Param)
            )
        {
            return Ok(Operand::Const(Constant {
                ty: ty.clone(),
                value: ConstValue::Unit,
            }));
        }
        let def = self
            .path_def(path)
            .ok_or("uses a name from outside this file")?;
        match self.res.def(def).kind {
            DefKind::Local | DefKind::Param => {
                if let Some(place) = self.captured.get(&def) {
                    return Ok(Operand::Copy(place.clone()));
                }
                let local = *self
                    .vars
                    .get(&def)
                    .ok_or("uses a variable it can't store")?;
                Ok(Operand::Copy(Place::local(local)))
            }
            DefKind::Const | DefKind::AssocConst => {
                let value = *self
                    .consts
                    .get(&def)
                    .ok_or("uses a constant without a value")?;
                if !self.inlining.insert(def) {
                    return Err("uses a constant that refers to itself".to_owned());
                }
                let result = self.expr(value);
                self.inlining.remove(&def);
                result
            }
            DefKind::Struct | DefKind::Variant
                if self.adts.fields_of(def).is_some_and(|f| f.is_empty()) =>
            {
                let kind = self.constructor(def).expect("has fields");
                Ok(self.rvalue_temp(ty.clone(), Rvalue::Aggregate(kind, Vec::new())))
            }
            _ => Err(format!("uses `{}` as a value", self.res.def(def).name)),
        }
    }

    /// `value?` on an `Option` or `Result`: the success value, or an early
    /// return of `None` / `Err(e)`.
    fn try_expr(&mut self, inner: &ast::Expr, span: oxeon_diagnostics::Span) -> Result<Operand> {
        let inner_ty = self.ty(inner)?;
        let Ty::Adt(d, args) = &inner_ty else {
            return Err("uses `?` on something that isn't an `Option` or `Result`".to_owned());
        };
        let (success, failure) = match self.res.def(*d).name.as_str() {
            "Option" => ("Some", "None"),
            "Result" => ("Ok", "Err"),
            _ => return Err("uses `?` on something that isn't an `Option` or `Result`".to_owned()),
        };
        let variants = self
            .adts
            .enums
            .get(d)
            .ok_or("uses `?` on a type it can't lay out")?;
        let find = |name: &str| {
            variants
                .iter()
                .enumerate()
                .find(|(_, (v, _))| self.res.def(*v).name == name)
                .map(|(i, (v, _))| (*v, i))
        };
        let (ok_def, ok_index) = find(success).ok_or("uses `?` on an unusual `Option`")?;
        let (fail_def, fail_index) = find(failure).ok_or("uses `?` on an unusual `Option`")?;
        let place = self.place_or_temp(inner)?;
        let discr = self.rvalue_temp(Ty::Int(IntTy::U32), Rvalue::Discriminant(place.clone()));
        let ok_bb = self.new_block();
        let fail_bb = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr,
            targets: vec![(ok_index as u128, ok_bb)],
            otherwise: fail_bb,
        });
        // The failure is returned as the function's own `None` or `Err`.
        self.current = fail_bb;
        let mut fields = Vec::new();
        if let Some(err_ty) = args.get(1) {
            let mut e = place.clone();
            e.projection.push(Projection::Downcast(fail_def));
            e.projection.push(Projection::Field {
                name: "0".to_owned(),
                ty: err_ty.clone(),
            });
            // `?` converts the error with the function's error type's `From`.
            let error = match self.types.try_conversions.get(&span).cloned() {
                Some((from, type_args)) => {
                    let type_args = type_args
                        .iter()
                        .map(|t| self.types.normalize(&t.subst(&self.subst)))
                        .collect();
                    let ret = self.locals[self.ret_local.index()].ty.clone();
                    let Ty::Adt(_, rargs) = ret else {
                        return Err(
                            "uses `?` in a function that doesn't return a `Result`".to_owned()
                        );
                    };
                    let target = rargs.get(1).cloned().unwrap_or(Ty::Unknown);
                    self.call_with(from, type_args, vec![Operand::Copy(e)], target)
                }
                None => Operand::Copy(e),
            };
            fields.push(("0".to_owned(), error));
        }
        self.assign(
            Place::local(self.ret_local),
            Rvalue::Aggregate(AggregateKind::Variant(fail_def, fail_index), fields),
        );
        self.drop_scopes_from(0);
        self.terminate(Terminator::Return);
        self.current = ok_bb;
        let mut value = place;
        value.projection.push(Projection::Downcast(ok_def));
        value.projection.push(Projection::Field {
            name: "0".to_owned(),
            ty: args.first().cloned().unwrap_or(Ty::Unknown),
        });
        Ok(Operand::Copy(value))
    }

    /// `Commands::spawn`, `EntityCommands::insert`,
    /// `EntityCommands::despawn`, `MessageWriter::write` and `App`'s
    /// methods: done by the host, not compiled.
    fn host_method(&self, def: DefId) -> Option<&'static str> {
        let d = self.res.def(def);
        let owner = self.res.def(d.parent?).name.as_str();
        match (owner, d.name.as_str()) {
            ("Commands", "spawn") => Some("spawn"),
            ("EntityCommands", "insert") => Some("insert"),
            ("EntityCommands", "despawn") => Some("despawn"),
            ("MessageWriter", "write") => Some("write"),
            ("App", "add_systems" | "add_message") => Some("app"),
            ("App", "init_resource") => Some("init_resource"),
            ("App", "insert_resource") => Some("insert_resource"),
            _ => None,
        }
    }

    fn host_call(&mut self, func: HostFn, args: Vec<Operand>, ty: Ty) -> Operand {
        let dest = self.temp(ty);
        let target = self.new_block();
        self.terminate(Terminator::HostCall {
            func,
            args,
            dest: Place::local(dest),
            target,
        });
        self.current = target;
        Operand::Copy(Place::local(dest))
    }

    /// Asks the host to add each component of `bundle` (one component, or a
    /// tuple of them) to the entity `bits`.
    fn insert_bundle(&mut self, bits: &Operand, bundle: &ast::Expr) -> Result<()> {
        let bundle_ty = self.ty(bundle)?;
        let place = self.place_or_temp(bundle)?;
        let components: Vec<(Place, Ty)> = match &bundle_ty {
            Ty::Tuple(ts) => ts
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    (
                        Self::field_place(&place, &i.to_string(), t.clone()),
                        t.clone(),
                    )
                })
                .collect(),
            t @ Ty::Adt(..) => vec![(place, t.clone())],
            _ => {
                return Err("spawns something that isn't a component or a tuple of them".to_owned());
            }
        };
        for (p, t) in components {
            self.host_call(
                HostFn::Insert(t),
                vec![bits.clone(), Operand::Copy(p)],
                Ty::Unit,
            );
        }
        Ok(())
    }

    fn host_command(
        &mut self,
        host: &str,
        receiver: &ast::Expr,
        args: &[ast::Expr],
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Result<Operand> {
        let u64_ty = Ty::Int(IntTy::U64);
        match host {
            // `App`'s methods return the app, so calls chain.
            "app" => {
                // Systems are read from the source, not run here.
                self.expr(receiver)
            }
            "init_resource" => {
                let app = self.expr(receiver)?;
                let resource = self
                    .types
                    .call_type_args
                    .get(&span)
                    .and_then(|a| a.last())
                    .map(|t| self.types.normalize(&t.subst(&self.subst)))
                    .ok_or("adds a resource of an unknown type")?;
                self.host_call(HostFn::InitResource(resource), Vec::new(), Ty::Unit);
                Ok(app)
            }
            "insert_resource" => {
                let app = self.expr(receiver)?;
                let value = args.first().ok_or("inserts no resource")?;
                let ty = self.ty(value)?;
                let place = self.place_or_temp(value)?;
                self.host_call(
                    HostFn::InsertResource(ty),
                    vec![Operand::Copy(place)],
                    Ty::Unit,
                );
                Ok(app)
            }
            "spawn" => {
                let bundle = args.first().ok_or("spawns nothing")?;
                let bits = self.host_call(HostFn::Spawn, Vec::new(), u64_ty);
                self.insert_bundle(&bits, bundle)?;
                // `EntityCommands { entity: Entity { bits } }`
                let Ty::Adt(ec_def, _) = ty else {
                    return Err("spawns with an unusual `EntityCommands`".to_owned());
                };
                let entity_ty = self
                    .adts
                    .fields_of(ec_def)
                    .and_then(|f| f.first())
                    .map(|(_, t)| t.clone())
                    .ok_or("spawns with an unusual `EntityCommands`")?;
                let Ty::Adt(entity_def, _) = entity_ty else {
                    return Err("spawns with an unusual `Entity`".to_owned());
                };
                let entity = self.rvalue_temp(
                    entity_ty,
                    Rvalue::Aggregate(
                        AggregateKind::Struct(entity_def),
                        vec![("bits".to_owned(), bits)],
                    ),
                );
                Ok(self.rvalue_temp(
                    ty,
                    Rvalue::Aggregate(
                        AggregateKind::Struct(ec_def),
                        vec![("entity".to_owned(), entity)],
                    ),
                ))
            }
            "insert" | "despawn" => {
                let receiver_ty = self.ty(receiver)?;
                let ec = self.place_or_temp(receiver)?;
                let entity_ty = match &receiver_ty {
                    Ty::Adt(d, _) => self
                        .adts
                        .fields_of(*d)
                        .and_then(|f| f.first())
                        .map(|(_, t)| t.clone()),
                    _ => None,
                }
                .ok_or("uses an unusual `EntityCommands`")?;
                let entity = Self::field_place(&ec, "entity", entity_ty);
                let bits = Operand::Copy(Self::field_place(&entity, "bits", u64_ty));
                if host == "despawn" {
                    self.host_call(HostFn::Despawn, vec![bits], Ty::Unit);
                    Ok(Operand::unit())
                } else {
                    let bundle = args.first().ok_or("inserts nothing")?;
                    self.insert_bundle(&bits, bundle)?;
                    Ok(Operand::Copy(ec))
                }
            }
            "write" => {
                let message = args.first().ok_or("writes no message")?;
                let ty = self.ty(message)?;
                let place = self.place_or_temp(message)?;
                self.host_call(HostFn::Write(ty), vec![Operand::Copy(place)], Ty::Unit);
                Ok(Operand::unit())
            }
            _ => unreachable!("host_method only returns these"),
        }
    }

    /// `rand::random_range(low..high)` (or `low..=high`): ranges are only
    /// values in `for` loops so far, so the call takes the range apart and
    /// calls `rand::sample_between(low, high, inclusive)`.
    fn random_range(
        &mut self,
        def: DefId,
        args: &[ast::Expr],
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Option<Result<Operand>> {
        let d = self.res.def(def);
        let parent = d.parent?;
        if d.name != "random_range" || self.res.def(parent).name != "rand" {
            return None;
        }
        let sample = self
            .res
            .defs
            .iter()
            .position(|s| s.parent == Some(parent) && s.name == "sample_between")
            .map(|i| DefId(i as u32))?;
        Some((|| {
            let [arg] = args else {
                return Err("calls `random_range` without a range".to_owned());
            };
            let ExprKind::Range {
                start: Some(low),
                end: Some(high),
                inclusive,
            } = &arg.kind
            else {
                return Err(
                    "passes `random_range` a range that isn't written in the call (`random_range(a..b)`)"
                        .to_owned(),
                );
            };
            let low = self.expr(low)?;
            let high = self.expr(high)?;
            let inclusive = Self::int_const(Ty::Bool, u128::from(*inclusive));
            Ok(self.call(sample, vec![low, high, inclusive], ty, span))
        })())
    }

    /// A call of one of the prelude's memory intrinsics, by name.
    fn intrinsic(&self, def: DefId, span: oxeon_diagnostics::Span) -> Option<Intrinsic> {
        let d = self.res.def(def);
        if d.parent.is_some() || !d.name.starts_with("__") {
            return None;
        }
        let ty_arg = || {
            self.types
                .call_type_args
                .get(&span)
                .and_then(|a| a.first())
                .map(|t| self.types.normalize(&t.subst(&self.subst)))
                .unwrap_or(Ty::Unknown)
        };
        Some(match d.name.as_str() {
            "__alloc" => Intrinsic::Alloc,
            "__random" => Intrinsic::Random,
            "__catch" => Intrinsic::Catch(ty_arg()),
            "__exit" => Intrinsic::Exit,
            "__size_of" => Intrinsic::SizeOf(ty_arg()),
            "__align_of" => Intrinsic::AlignOf(ty_arg()),
            "__array_bytes" => Intrinsic::ArrayBytes(ty_arg()),
            "__copy" => Intrinsic::Copy,
            "__write" => Intrinsic::Write(ty_arg()),
            "__read" => Intrinsic::Read(ty_arg()),
            "__ref" | "__mut" | "__box" => Intrinsic::Ref(ty_arg()),
            "__reinterpret" => {
                let args = self.types.call_type_args.get(&span)?;
                let [from, to] = args.as_slice() else {
                    return None;
                };
                Intrinsic::Reinterpret(
                    self.types.normalize(&from.subst(&self.subst)),
                    self.types.normalize(&to.subst(&self.subst)),
                )
            }
            name => {
                let op = match name {
                    "__popcnt" => Op::Popcnt,
                    "__clz" => Op::Clz,
                    "__ctz" => Op::Ctz,
                    "__rotl" => Op::Rotl,
                    "__rotr" => Op::Rotr,
                    "__sqrt" => Op::Sqrt,
                    "__fabs" => Op::Abs,
                    "__floor" => Op::Floor,
                    "__ceil" => Op::Ceil,
                    "__trunc" => Op::Trunc,
                    "__nearest" => Op::Nearest,
                    "__fmin" => Op::Min,
                    "__fmax" => Op::Max,
                    "__copysign" => Op::Copysign,
                    _ => return None,
                };
                Intrinsic::Op(op, ty_arg())
            }
        })
    }

    fn intrinsic_call(&mut self, kind: Intrinsic, args: Vec<Operand>, ty: Ty) -> Operand {
        let dest = self.temp(ty);
        let target = self.new_block();
        self.terminate(Terminator::Intrinsic {
            kind,
            args,
            dest: Place::local(dest),
            target,
        });
        self.current = target;
        Operand::Copy(Place::local(dest))
    }

    /// `vec![a, b]` (a `Vec` with room for them, and a `push` of each) and
    /// `vec![x; n]` (`x` is `Copy`, which the type checker checks: `n`
    /// pushes of it).
    /// A logging macro: asks the host to fill in the format string. Each
    /// argument is evaluated once; structs and tuples are taken apart into
    /// the numbers in them, with their names and punctuation as text.
    fn log_macro(
        &mut self,
        level: format::Level,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        newline: bool,
    ) -> Result<Operand> {
        let mut out = LogArgs::default();
        self.format_pieces(pieces, args, &mut out)?;
        if newline {
            out.text("\n");
        }
        let site = format::Site {
            level,
            pieces: out.pieces,
            span: None,
        };
        let kinds = out.kinds;
        self.host_call(HostFn::Log { site, kinds }, out.operands, Ty::Unit);
        Ok(Operand::unit())
    }

    /// Stops the program with the message in `out`: the host is told,
    /// then the call traps. What follows is unreachable.
    fn panic(&mut self, out: LogArgs, span: oxeon_diagnostics::Span) {
        let site = format::Site {
            level: format::Level::Panic,
            pieces: out.pieces,
            span: Some(span),
        };
        let kinds = out.kinds;
        self.host_call(HostFn::Log { site, kinds }, out.operands, Ty::Unit);
        self.terminate(Terminator::Unreachable);
        self.unreachable_continuation();
    }

    /// A format string's pieces and arguments, added to `out`.
    fn format_pieces(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        out: &mut LogArgs,
    ) -> Result<()> {
        let mut places = Vec::new();
        for e in args {
            places.push((self.place_or_temp(e)?, self.ty(e)?));
        }
        for piece in pieces {
            match piece {
                ast::FormatPiece::Text(t) => out.text(t),
                ast::FormatPiece::Arg { index, spec, .. } => {
                    let (place, ty) = places
                        .get(*index)
                        .ok_or("logs an argument it wasn't given")?;
                    self.log_value(place.clone(), ty, spec, 0, out)?;
                }
            }
        }
        Ok(())
    }

    /// Adds `place` (of type `ty`) to a log message. `indent` is how deep
    /// in a pretty-printed (`{:#?}`) value it is.
    fn log_value(
        &mut self,
        place: Place,
        ty: &Ty,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        // `impl fmt::Display` (or `fmt::Debug`): the text its `fmt` writes.
        if let Ty::Adt(..) = ty
            && let Some(text) = self.fmt_text(&place, ty, spec.kind == format::Kind::Debug, spec)?
        {
            let Operand::Copy(text) = text else {
                unreachable!("temps are places")
            };
            let string_ty = self.locals[text.local.index()].ty.clone();
            return self.log_value(text, &string_ty, &format::Spec::default(), indent, out);
        }
        if let Some(kind) = oxeon_types::arg_kind(ty) {
            out.pieces.push(format::Piece::Arg(*spec));
            out.operands.push(Operand::Copy(place));
            out.kinds.push(kind);
            return Ok(());
        }
        if oxeon_types::is_entity(ty, self.res) {
            // Its bits; the host prints it as Bevy does.
            out.pieces.push(format::Piece::Arg(*spec));
            out.operands.push(Operand::Copy(Self::field_place(
                &place,
                "bits",
                Ty::Int(IntTy::U64),
            )));
            out.kinds.push(format::ArgKind::Entity);
            return Ok(());
        }
        // Text: its address and length, which the runtime turns into the
        // text itself.
        let text = match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Str) => Some(place.clone()),
            Ty::Adt(d, _) if self.res.def(*d).name == "String" => {
                let string_ty = ty.clone();
                let r = self.rvalue_temp(
                    Ty::Ref(false, Box::new(string_ty)),
                    Rvalue::Ref(false, place.clone()),
                );
                let s = self.as_str(r)?;
                let t = self.temp(Ty::Ref(false, Box::new(Ty::Str)));
                self.assign(Place::local(t), Rvalue::Use(s));
                Some(Place::local(t))
            }
            _ => None,
        };
        if let Some(s) = text {
            let u64_ty = Ty::Int(IntTy::U64);
            let field =
                |name: &str| Operand::Copy(Self::field_place(&s, name, Ty::Int(IntTy::Usize)));
            let ptr = self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(field("ptr"), u64_ty.clone()));
            let len = self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(field("len"), u64_ty.clone()));
            let high = self.rvalue_temp(
                u64_ty.clone(),
                Rvalue::Binary(BinaryOp::Shl, len, Self::int_const(u64_ty.clone(), 32)),
            );
            let bits = self.rvalue_temp(u64_ty, Rvalue::Binary(BinaryOp::BitOr, ptr, high));
            out.pieces.push(format::Piece::Arg(*spec));
            out.operands.push(bits);
            out.kinds.push(format::ArgKind::Str);
            return Ok(());
        }
        let (name, fields, named) = match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Slice(_)) => {
                let Ty::Slice(elem) = &**inner else {
                    unreachable!()
                };
                let elem = (**elem).clone();
                return self.log_vec(place, &elem, spec, indent, out);
            }
            Ty::Ref(_, inner) => {
                let mut p = place;
                p.projection.push(Projection::Deref);
                return self.log_value(p, inner, spec, indent, out);
            }
            Ty::Unit => {
                out.text("()");
                return Ok(());
            }
            Ty::Tuple(ts) => {
                let fields = ts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i.to_string(), t.clone()));
                (String::new(), fields.collect::<Vec<_>>(), false)
            }
            // `[1, 2, 3]`, as Rust's `Debug` writes arrays.
            Ty::Array(elem, n) => {
                let n = Self::array_len(*n)?;
                if n > 256 {
                    return Err("logs an array of more than 256 elements".to_owned());
                }
                let spec = format::Spec {
                    kind: format::Kind::Debug,
                    ..*spec
                };
                let inner = "    ".repeat(indent + 1);
                out.text("[");
                for i in 0..n {
                    if spec.alternate {
                        out.text(&format!("\n{inner}"));
                    } else if i > 0 {
                        out.text(", ");
                    }
                    let p = Self::field_place(&place, &i.to_string(), (**elem).clone());
                    self.log_value(p, elem, &spec, indent + 1, out)?;
                    if spec.alternate {
                        out.text(",");
                    }
                }
                if spec.alternate && n > 0 {
                    out.text(&format!("\n{}", "    ".repeat(indent)));
                }
                out.text("]");
                return Ok(());
            }
            Ty::Adt(d, targs) if self.res.def(*d).name == "Vec" && targs.len() == 1 => {
                return self.log_vec(place, &targs[0], spec, indent, out);
            }
            Ty::Adt(d, targs) if self.adts.enums.contains_key(d) => {
                return self.log_enum(place, *d, targs, spec, indent, out);
            }
            Ty::Adt(d, targs) => {
                let fields = self
                    .adts
                    .fields_in(*d, targs)
                    .ok_or("logs a value it can't take apart")?;
                if oxeon_types::is_glam(self.res, *d) && spec.kind == format::Kind::Display {
                    // glam's `Display`: `[1, 2, 3]`.
                    out.text("[");
                    for (i, (field, t)) in fields.iter().enumerate() {
                        if i > 0 {
                            out.text(", ");
                        }
                        let p = Self::field_place(&place, field, t.clone());
                        self.log_value(p, t, spec, indent, out)?;
                    }
                    out.text("]");
                    return Ok(());
                }
                let named = fields
                    .first()
                    .is_some_and(|(n, _)| n.parse::<usize>().is_err())
                    && !oxeon_types::is_glam(self.res, *d);
                (self.res.def(*d).name.clone(), fields, named)
            }
            _ => {
                return Err(format!(
                    "logs a value of type `{}`, which it can't print",
                    ty.display(self.res)
                ));
            }
        };
        self.log_fields(place, &name, &fields, named, spec, indent, out)
    }

    /// An enum, with `{:?}`: its variant's name and fields. What follows
    /// depends on the variant, so the arguments so far are sent first, then
    /// the variant's index, then (in a branch for each variant) its fields.
    fn log_enum(
        &mut self,
        place: Place,
        enum_def: DefId,
        targs: &[Ty],
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        self.send_log_args(out);
        let u32_ty = Ty::Int(IntTy::U32);
        let d = self.rvalue_temp(u32_ty.clone(), Rvalue::Discriminant(place.clone()));
        self.host_call(
            HostFn::LogArg(format::ArgKind::U32),
            vec![d.clone()],
            Ty::Unit,
        );
        let variants: Vec<DefId> = self.adts.enums[&enum_def].iter().map(|(v, _)| *v).collect();
        let join = self.new_block();
        let blocks: Vec<BasicBlock> = variants.iter().map(|_| self.new_block()).collect();
        self.terminate(Terminator::SwitchInt {
            discr: d,
            targets: blocks
                .iter()
                .enumerate()
                .map(|(i, bb)| (i as u128, *bb))
                .collect(),
            otherwise: join,
        });
        let mut choices = Vec::new();
        for (v, bb) in variants.into_iter().zip(blocks) {
            self.current = bb;
            let fields = self.adts.fields_in(v, targs).unwrap_or_default();
            let named = fields
                .first()
                .is_some_and(|(n, _)| n.parse::<usize>().is_err());
            let mut variant = place.clone();
            variant.projection.push(Projection::Downcast(v));
            let mut branch = LogArgs::default();
            let name = self.res.def(v).name.clone();
            self.log_fields(variant, &name, &fields, named, spec, indent, &mut branch)?;
            self.send_log_args(&mut branch);
            choices.push(branch.pieces);
            self.goto(join);
        }
        self.current = join;
        out.pieces.push(format::Piece::Choice(choices));
        Ok(())
    }

    /// A `Vec`, with `{:?}`: `[1, 2, 3]`. The arguments so far are sent
    /// first, then the length, then each element's, in a loop.
    fn log_vec(
        &mut self,
        place: Place,
        elem: &Ty,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        self.send_log_args(out);
        let usize_ty = Ty::Int(IntTy::Usize);
        let len = Operand::Copy(Self::field_place(&place, "len", usize_ty.clone()));
        let n = self.temp(usize_ty.clone());
        self.assign(Place::local(n), Rvalue::Use(len));
        self.host_call(
            HostFn::LogArg(format::ArgKind::Usize),
            vec![Operand::Copy(Place::local(n))],
            Ty::Unit,
        );
        let ptr = Operand::Copy(Self::field_place(&place, "ptr", usize_ty.clone()));
        let i = self.temp(usize_ty.clone());
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(
                BinaryOp::Lt,
                Operand::Copy(Place::local(i)),
                Operand::Copy(Place::local(n)),
            ),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body,
        });
        self.current = body;
        let r_ty = Ty::Ref(false, Box::new(elem.clone()));
        let element = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![ptr, Operand::Copy(Place::local(i))],
            r_ty.clone(),
        );
        let r = self.temp(r_ty);
        self.assign(Place::local(r), Rvalue::Use(element));
        let mut e = Place::local(r);
        e.projection.push(Projection::Deref);
        let spec = format::Spec {
            kind: format::Kind::Debug,
            ..*spec
        };
        let mut item = LogArgs::default();
        self.log_value(e, elem, &spec, indent + 1, &mut item)?;
        self.send_log_args(&mut item);
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty, 1),
            ),
        );
        self.goto(header);
        self.current = exit;
        let (before, after, between, end) = if spec.alternate {
            (
                format!("\n{}", "    ".repeat(indent + 1)),
                ",".to_owned(),
                String::new(),
                format!("\n{}", "    ".repeat(indent)),
            )
        } else {
            (String::new(), String::new(), ", ".to_owned(), String::new())
        };
        out.text("[");
        out.pieces.push(format::Piece::Each {
            item: item.pieces,
            before,
            after,
            between,
            end,
        });
        out.text("]");
        Ok(())
    }

    /// Sends the arguments collected so far to the host, in order.
    fn send_log_args(&mut self, out: &mut LogArgs) {
        let operands = std::mem::take(&mut out.operands);
        let kinds = std::mem::take(&mut out.kinds);
        for (op, kind) in operands.into_iter().zip(kinds) {
            self.host_call(HostFn::LogArg(kind), vec![op], Ty::Unit);
        }
    }

    /// A struct, variant or tuple, as `#[derive(Debug)]` writes it.
    #[allow(clippy::too_many_arguments)]
    fn log_fields(
        &mut self,
        place: Place,
        name: &str,
        fields: &[(String, Ty)],
        named: bool,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        // `Debug`, as `#[derive(Debug)]` writes it.
        let spec = format::Spec {
            kind: format::Kind::Debug,
            ..*spec
        };
        let pretty = spec.alternate;
        let inner = "    ".repeat(indent + 1);
        let (open, close) = if named { (" {", "}") } else { ("(", ")") };
        if fields.is_empty() {
            out.text(if name.is_empty() { "()" } else { name });
            return Ok(());
        }
        out.text(name);
        out.text(open);
        for (i, (field, t)) in fields.iter().enumerate() {
            match (pretty, i) {
                (true, _) => out.text(&format!("\n{inner}")),
                (false, 0) if named => out.text(" "),
                (false, 0) => {}
                (false, _) => out.text(", "),
            }
            if named {
                out.text(&format!("{field}: "));
            }
            let p = Self::field_place(&place, field, t.clone());
            self.log_value(p, t, &spec, indent + 1, out)?;
            if pretty {
                out.text(",");
            }
        }
        if pretty {
            out.text(&format!("\n{}", "    ".repeat(indent)));
        } else if named {
            out.text(" ");
        } else if fields.len() == 1 && name.is_empty() {
            // A one-element tuple: `(1,)`.
            out.text(",");
        }
        out.text(close);
        Ok(())
    }

    fn vec_macro(&mut self, e: &ast::Expr, args: &ast::MacroArgs) -> Result<Operand> {
        let vec_ty = self.ty(e)?;
        let Ty::Adt(vec_def, targs) = &vec_ty else {
            return Err("builds a `Vec` without knowing its type".to_owned());
        };
        let (vec_def, elem) = (*vec_def, targs[0].clone());
        let method = |name: &str| {
            self.res
                .defs
                .iter()
                .position(|d| d.parent == Some(vec_def) && d.name == name)
                .map(|i| DefId(i as u32))
                .ok_or_else(|| format!("builds a `Vec`, but `Vec::{name}` is missing"))
        };
        let (with_capacity, push) = (method("with_capacity")?, method("push")?);
        let usize_ty = Ty::Int(IntTy::Usize);
        let v = self.temp(vec_ty.clone());
        let push_value = |b: &mut Self, value: Operand| {
            let r = b.rvalue_temp(
                Ty::Ref(true, Box::new(vec_ty.clone())),
                Rvalue::Ref(true, Place::local(v)),
            );
            b.call_with(push, vec![elem.clone()], vec![r, value], Ty::Unit);
        };
        match args {
            ast::MacroArgs::List(es) => {
                let cap = Self::int_const(usize_ty, es.len() as u128);
                let new =
                    self.call_with(with_capacity, vec![elem.clone()], vec![cap], vec_ty.clone());
                self.assign(Place::local(v), Rvalue::Use(new));
                for e in es {
                    let value = self.expr(e)?;
                    push_value(self, value);
                }
            }
            ast::MacroArgs::Format(_) => unreachable!("lowered by `log_macro`"),
            ast::MacroArgs::Repeat { value, count } => {
                let value = self.expr(value)?;
                let x = self.temp(elem.clone());
                self.assign(Place::local(x), Rvalue::Use(value));
                let count = self.expr(count)?;
                let n = self.temp(usize_ty.clone());
                self.assign(Place::local(n), Rvalue::Use(count));
                let new = self.call_with(
                    with_capacity,
                    vec![elem.clone()],
                    vec![Operand::Copy(Place::local(n))],
                    vec_ty.clone(),
                );
                self.assign(Place::local(v), Rvalue::Use(new));
                let i = self.temp(usize_ty.clone());
                self.assign(
                    Place::local(i),
                    Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
                );
                let header = self.new_block();
                let body = self.new_block();
                let exit = self.new_block();
                self.goto(header);
                self.current = header;
                let more = self.rvalue_temp(
                    Ty::Bool,
                    Rvalue::Binary(
                        BinaryOp::Lt,
                        Operand::Copy(Place::local(i)),
                        Operand::Copy(Place::local(n)),
                    ),
                );
                self.terminate(Terminator::SwitchInt {
                    discr: more,
                    targets: vec![(0, exit)],
                    otherwise: body,
                });
                self.current = body;
                push_value(self, Operand::Copy(Place::local(x)));
                self.assign(
                    Place::local(i),
                    Rvalue::Binary(
                        BinaryOp::Add,
                        Operand::Copy(Place::local(i)),
                        Self::int_const(usize_ty, 1),
                    ),
                );
                self.goto(header);
                self.current = exit;
            }
        }
        Ok(Operand::Copy(Place::local(v)))
    }

    /// A type whose `==` and `<` are WebAssembly's.
    fn is_scalar(ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Int(_)
                | Ty::Float(_)
                | Ty::Bool
                | Ty::Char
                | Ty::Unit
                | Ty::Never
                | Ty::FnDef(..)
                | Ty::FnPtr(..)
                | Ty::Unknown
        )
    }

    /// `a == b`, `a < b` and friends on values that aren't numbers.
    fn compare(&mut self, op: BinaryOp, lhs: &ast::Expr, rhs: &ast::Expr) -> Result<Operand> {
        let operand = |b: &mut Self, e: &ast::Expr| -> Result<(Place, Ty)> {
            // An array compared with a slice: as a slice.
            if b.types.slice_coercions.contains_key(&e.span) {
                let v = b.expr(e)?;
                let Operand::Copy(place) = v else {
                    return Err("compares a slice it can't find".to_owned());
                };
                let ty = b.locals[place.local.index()].ty.clone();
                return Ok((place, ty));
            }
            let mut place = b.place_or_temp(e)?;
            let mut ty = b.ty(e)?;
            // Down to a `&str` (text is compared through it), or a value.
            while let Ty::Ref(_, inner) = ty.clone()
                && !matches!(*inner, Ty::Str | Ty::Slice(_))
            {
                place.projection.push(Projection::Deref);
                ty = *inner;
            }
            Ok((place, ty))
        };
        let (a, ty) = operand(self, lhs)?;
        let (b, rty) = operand(self, rhs)?;
        // `name == "bob"`: a `String` with text, as text.
        let (a, b, ty, rty) = if self.text_pair(&ty, &rty) {
            let a = self.text_place(a, &ty)?;
            let b = self.text_place(b, &rty)?;
            let text = Ty::Ref(false, Box::new(Ty::Str));
            (a, b, text.clone(), text)
        } else {
            (a, b, ty, rty)
        };
        // The slice's type, if one side was an array made a slice.
        let ty = if matches!(rty, Ty::Ref(_, ref t) if matches!(**t, Ty::Slice(_))) {
            rty
        } else {
            ty
        };
        Ok(match op {
            BinaryOp::Eq => self.eq_places(a, b, &ty)?,
            BinaryOp::Ne => {
                let eq = self.eq_places(a, b, &ty)?;
                self.rvalue_temp(Ty::Bool, Rvalue::Unary(UnaryOp::Not, eq))
            }
            // `impl PartialOrd` by hand: values that don't compare (`None`)
            // are neither `<`, `>` nor equal.
            _ if self.own_method(&ty, "partial_cmp").is_some() => {
                let m = self.own_method(&ty, "partial_cmp").expect("checked");
                let (_, option) = self.ordering_tys()?;
                let o = self.own_compare(m, a, b, &ty, option);
                let code = match op {
                    BinaryOp::Lt => 0,
                    BinaryOp::Le => 1,
                    BinaryOp::Gt => 2,
                    _ => 3,
                };
                let holds = self.cmp_helper("partial_ordering_holds")?;
                self.call_with(
                    holds,
                    Vec::new(),
                    vec![o, Self::int_const(Ty::Int(IntTy::U32), code)],
                    Ty::Bool,
                )
            }
            _ => {
                let c = self.cmp_places(a, b, &ty)?;
                let zero = Self::int_const(Ty::Int(IntTy::I32), 0);
                self.rvalue_temp(Ty::Bool, Rvalue::Binary(op, c, zero))
            }
        })
    }

    /// The fields of a struct or tuple of type `ty`, as places in `place`.
    fn fields_of(&self, place: &Place, ty: &Ty) -> Result<Vec<(Place, Ty)>> {
        let fields: Vec<(String, Ty)> = match ty {
            Ty::Tuple(_) | Ty::Array(..) => Self::tuple_fields(ty),
            Ty::Adt(d, args) => self
                .adts
                .fields_in(*d, args)
                .ok_or("compares or clones a value it can't take apart")?,
            _ => return Err("compares or clones a value it can't take apart".to_owned()),
        };
        Ok(fields
            .into_iter()
            .map(|(name, t)| (Self::field_place(place, &name, t.clone()), t))
            .collect())
    }

    /// An enum's variants with their fields, for values of type `ty`.
    fn variants_of(&self, ty: &Ty) -> Option<Vec<(DefId, FieldList)>> {
        let Ty::Adt(d, args) = ty else { return None };
        let variants = self.adts.enums.get(d)?;
        Some(
            variants
                .iter()
                .map(|(v, _)| (*v, self.adts.fields_in(*v, args).unwrap_or_default()))
                .collect(),
        )
    }

    /// A prelude method of `Vec` (`elements_eq`, `elements_cmp`, `clone`).
    fn vec_method(&self, vec_def: DefId, name: &str) -> Result<DefId> {
        self.res
            .defs
            .iter()
            .position(|d| d.parent == Some(vec_def) && d.name == name)
            .map(|i| DefId(i as u32))
            .ok_or_else(|| format!("uses `Vec::{name}`, which is missing"))
    }

    /// Calls `Vec::name(&a, &b)` (or `(&a)` with no `b`) on lists of type `ty`.
    fn vec_call(
        &mut self,
        name: &str,
        a: Place,
        b: Option<Place>,
        ty: &Ty,
        ret: Ty,
    ) -> Result<Operand> {
        let Ty::Adt(vec_def, args) = ty else {
            return Err("uses a list it can't take apart".to_owned());
        };
        let def = self.vec_method(*vec_def, name)?;
        let r = Ty::Ref(false, Box::new(ty.clone()));
        let mut ops = vec![self.rvalue_temp(r.clone(), Rvalue::Ref(false, a))];
        if let Some(b) = b {
            ops.push(self.rvalue_temp(r, Rvalue::Ref(false, b)));
        }
        Ok(self.call_with(def, args.clone(), ops, ret))
    }

    /// Whether `a == b` for the values of type `ty` in two places.
    fn eq_places(&mut self, a: Place, b: Place, ty: &Ty) -> Result<Operand> {
        // `impl PartialEq` by hand.
        if let Some(eq) = self.own_method(ty, "eq") {
            return Ok(self.own_compare(eq, a, b, ty, Ty::Bool));
        }
        match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Str) => {
                self.str_call("eq_str", a, b, Ty::Bool)
            }
            Ty::Ref(_, inner) if matches!(**inner, Ty::Slice(_)) => {
                let Ty::Slice(elem) = &**inner else {
                    unreachable!()
                };
                self.slice_call("elements_eq", a, b, elem, Ty::Bool)
            }
            t if Self::is_scalar(t) => {
                if matches!(t, Ty::Unit | Ty::Never) {
                    return Ok(Self::int_const(Ty::Bool, 1));
                }
                Ok(self.rvalue_temp(
                    Ty::Bool,
                    Rvalue::Binary(BinaryOp::Eq, Operand::Copy(a), Operand::Copy(b)),
                ))
            }
            Ty::Ref(_, inner) | Ty::Box(inner) => {
                let (mut a, mut b) = (a, b);
                a.projection.push(Projection::Deref);
                b.projection.push(Projection::Deref);
                self.eq_places(a, b, inner)
            }
            Ty::Adt(d, _) if self.res.def(*d).name == "Vec" => {
                self.vec_call("elements_eq", a, Some(b), ty, Ty::Bool)
            }
            Ty::Adt(d, _) if self.adts.enums.contains_key(d) => {
                let variants = self.variants_of(ty).ok_or("compares an unknown enum")?;
                let u32_ty = Ty::Int(IntTy::U32);
                let da = self.rvalue_temp(u32_ty.clone(), Rvalue::Discriminant(a.clone()));
                let db = self.rvalue_temp(u32_ty, Rvalue::Discriminant(b.clone()));
                let r = self.temp(Ty::Bool);
                self.assign(Place::local(r), Rvalue::Use(Self::int_const(Ty::Bool, 0)));
                let same = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Eq, da.clone(), db));
                let join = self.new_block();
                let each = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: same,
                    targets: vec![(0, join)],
                    otherwise: each,
                });
                self.current = each;
                let blocks: Vec<BasicBlock> = variants.iter().map(|_| self.new_block()).collect();
                self.terminate(Terminator::SwitchInt {
                    discr: da,
                    targets: blocks
                        .iter()
                        .enumerate()
                        .map(|(i, bb)| (i as u128, *bb))
                        .collect(),
                    otherwise: join,
                });
                for ((v, fields), bb) in variants.into_iter().zip(blocks) {
                    self.current = bb;
                    let mut all = Self::int_const(Ty::Bool, 1);
                    for (name, t) in fields {
                        let (mut fa, mut fb) = (a.clone(), b.clone());
                        fa.projection.push(Projection::Downcast(v));
                        fb.projection.push(Projection::Downcast(v));
                        let fa = Self::field_place(&fa, &name, t.clone());
                        let fb = Self::field_place(&fb, &name, t.clone());
                        let e = self.eq_places(fa, fb, &t)?;
                        all = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::BitAnd, all, e));
                    }
                    self.assign(Place::local(r), Rvalue::Use(all));
                    self.goto(join);
                }
                self.current = join;
                Ok(Operand::Copy(Place::local(r)))
            }
            Ty::Adt(..) | Ty::Tuple(_) | Ty::Array(..) => {
                let mut all = Self::int_const(Ty::Bool, 1);
                for (fa, t) in self.fields_of(&a, ty)? {
                    let fb = Place {
                        local: b.local,
                        projection: {
                            let mut p = b.projection.clone();
                            p.extend(fa.projection[a.projection.len()..].iter().cloned());
                            p
                        },
                    };
                    let e = self.eq_places(fa, fb, &t)?;
                    all = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::BitAnd, all, e));
                }
                Ok(all)
            }
            other => Err(format!(
                "compares values of type `{}`",
                other.display(self.res)
            )),
        }
    }

    /// -1, 0 or 1 as the value in `a` is before, equal to or after the one
    /// in `b`: field by field, and an enum's variants in order.
    fn cmp_places(&mut self, a: Place, b: Place, ty: &Ty) -> Result<Operand> {
        let i32_ty = Ty::Int(IntTy::I32);
        // `impl PartialOrd` (or `Ord`) by hand: its ordering, as -1, 0 or 1.
        for (name, partial) in [("partial_cmp", true), ("cmp", false)] {
            if let Some(m) = self.own_method(ty, name) {
                let (ordering, option) = self.ordering_tys()?;
                let o = self.own_compare(m, a, b, ty, if partial { option } else { ordering });
                let sign = self.cmp_helper(if partial {
                    "sign_of_partial_ordering"
                } else {
                    "sign_of_ordering"
                })?;
                return Ok(self.call_with(sign, Vec::new(), vec![o], i32_ty));
            }
        }
        match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Str) => {
                self.str_call("cmp_str", a, b, i32_ty)
            }
            Ty::Ref(_, inner) if matches!(**inner, Ty::Slice(_)) => {
                let Ty::Slice(elem) = &**inner else {
                    unreachable!()
                };
                self.slice_call("elements_cmp", a, b, elem, i32_ty)
            }
            t if Self::is_scalar(t) => {
                if matches!(t, Ty::Unit | Ty::Never) {
                    return Ok(Self::int_const(i32_ty, 0));
                }
                Ok(self.cmp_scalars(Operand::Copy(a), Operand::Copy(b)))
            }
            Ty::Ref(_, inner) | Ty::Box(inner) => {
                let (mut a, mut b) = (a, b);
                a.projection.push(Projection::Deref);
                b.projection.push(Projection::Deref);
                self.cmp_places(a, b, inner)
            }
            Ty::Adt(d, _) if self.res.def(*d).name == "Vec" => {
                self.vec_call("elements_cmp", a, Some(b), ty, i32_ty)
            }
            Ty::Adt(d, _) if self.adts.enums.contains_key(d) => {
                let variants = self.variants_of(ty).ok_or("compares an unknown enum")?;
                let u32_ty = Ty::Int(IntTy::U32);
                let da = self.rvalue_temp(u32_ty.clone(), Rvalue::Discriminant(a.clone()));
                let db = self.rvalue_temp(u32_ty, Rvalue::Discriminant(b.clone()));
                let r = self.temp(i32_ty.clone());
                let c = self.cmp_scalars(da.clone(), db);
                self.assign(Place::local(r), Rvalue::Use(c.clone()));
                let join = self.new_block();
                let each = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: c,
                    targets: vec![(0, each)],
                    otherwise: join,
                });
                self.current = each;
                let blocks: Vec<BasicBlock> = variants.iter().map(|_| self.new_block()).collect();
                self.terminate(Terminator::SwitchInt {
                    discr: da,
                    targets: blocks
                        .iter()
                        .enumerate()
                        .map(|(i, bb)| (i as u128, *bb))
                        .collect(),
                    otherwise: join,
                });
                for ((v, fields), bb) in variants.into_iter().zip(blocks) {
                    self.current = bb;
                    let pairs: Vec<(Place, Place, Ty)> = fields
                        .into_iter()
                        .map(|(name, t)| {
                            let (mut fa, mut fb) = (a.clone(), b.clone());
                            fa.projection.push(Projection::Downcast(v));
                            fb.projection.push(Projection::Downcast(v));
                            (
                                Self::field_place(&fa, &name, t.clone()),
                                Self::field_place(&fb, &name, t.clone()),
                                t,
                            )
                        })
                        .collect();
                    self.cmp_in_order(pairs, r, join)?;
                }
                self.current = join;
                Ok(Operand::Copy(Place::local(r)))
            }
            Ty::Adt(..) | Ty::Tuple(_) | Ty::Array(..) => {
                let pairs: Vec<(Place, Place, Ty)> = self
                    .fields_of(&a, ty)?
                    .into_iter()
                    .map(|(fa, t)| {
                        let mut pb = b.projection.clone();
                        pb.extend(fa.projection[a.projection.len()..].iter().cloned());
                        let fb = Place {
                            local: b.local,
                            projection: pb,
                        };
                        (fa, fb, t)
                    })
                    .collect();
                let r = self.temp(i32_ty.clone());
                self.assign(Place::local(r), Rvalue::Use(Self::int_const(i32_ty, 0)));
                let join = self.new_block();
                self.cmp_in_order(pairs, r, join)?;
                self.current = join;
                Ok(Operand::Copy(Place::local(r)))
            }
            other => Err(format!(
                "compares values of type `{}`",
                other.display(self.res)
            )),
        }
    }

    /// Compares pairs in order into `r`, stopping at the first that differ,
    /// then goes to `join`.
    fn cmp_in_order(
        &mut self,
        pairs: Vec<(Place, Place, Ty)>,
        r: Local,
        join: BasicBlock,
    ) -> Result<()> {
        let i32_ty = Ty::Int(IntTy::I32);
        self.assign(Place::local(r), Rvalue::Use(Self::int_const(i32_ty, 0)));
        for (fa, fb, t) in pairs {
            let c = self.cmp_places(fa, fb, &t)?;
            self.assign(Place::local(r), Rvalue::Use(c.clone()));
            let next = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: c,
                targets: vec![(0, next)],
                otherwise: join,
            });
            self.current = next;
        }
        self.goto(join);
        Ok(())
    }

    /// -1, 0 or 1 for two numbers (0 when either is NaN).
    fn cmp_scalars(&mut self, a: Operand, b: Operand) -> Operand {
        let i32_ty = Ty::Int(IntTy::I32);
        let lt = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Lt, a.clone(), b.clone()));
        let gt = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Gt, a, b));
        let lt = self.rvalue_temp(i32_ty.clone(), Rvalue::Cast(lt, i32_ty.clone()));
        let gt = self.rvalue_temp(i32_ty.clone(), Rvalue::Cast(gt, i32_ty.clone()));
        self.rvalue_temp(i32_ty, Rvalue::Binary(BinaryOp::Sub, gt, lt))
    }

    /// Whether a value of `ty` owns nothing on the heap, so a copy of its
    /// bytes is a clone.
    fn owns_nothing(&self, ty: &Ty, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        match ty {
            t if Self::is_scalar(t) => true,
            Ty::Ref(false, _) | Ty::Closure(..) => true,
            Ty::Tuple(ts) => ts.iter().all(|t| self.owns_nothing(t, depth + 1)),
            Ty::Range(t) | Ty::Array(t, _) => self.owns_nothing(t, depth + 1),
            Ty::Adt(d, _) if self.res.def(*d).name == "Vec" => false,
            Ty::Adt(d, args) => match self.variants_of(ty) {
                Some(variants) => variants
                    .iter()
                    .all(|(_, fs)| fs.iter().all(|(_, t)| self.owns_nothing(t, depth + 1))),
                None => self
                    .adts
                    .fields_in(*d, args)
                    .is_some_and(|fs| fs.iter().all(|(_, t)| self.owns_nothing(t, depth + 1))),
            },
            _ => false,
        }
    }

    /// A clone of the value of type `ty` in `place`.
    fn clone_place(&mut self, place: Place, ty: &Ty) -> Result<Operand> {
        if self.owns_nothing(ty, 0) {
            return Ok(self.rvalue_temp(ty.clone(), Rvalue::Duplicate(place)));
        }
        match ty {
            Ty::Adt(d, _) if self.res.def(*d).name == "Vec" => {
                self.vec_call("clone", place, None, ty, ty.clone())
            }
            Ty::Adt(d, _) if self.adts.enums.contains_key(d) => {
                let variants = self.variants_of(ty).ok_or("clones an unknown enum")?;
                let r = self.temp(ty.clone());
                let d0 = self.rvalue_temp(Ty::Int(IntTy::U32), Rvalue::Discriminant(place.clone()));
                let join = self.new_block();
                let blocks: Vec<BasicBlock> = variants.iter().map(|_| self.new_block()).collect();
                self.terminate(Terminator::SwitchInt {
                    discr: d0,
                    targets: blocks
                        .iter()
                        .enumerate()
                        .map(|(i, bb)| (i as u128, *bb))
                        .collect(),
                    otherwise: join,
                });
                for (index, ((v, fields), bb)) in variants.into_iter().zip(blocks).enumerate() {
                    self.current = bb;
                    let mut ops = Vec::new();
                    for (name, t) in fields {
                        let mut f = place.clone();
                        f.projection.push(Projection::Downcast(v));
                        let f = Self::field_place(&f, &name, t.clone());
                        ops.push((name, self.clone_place(f, &t)?));
                    }
                    self.assign(
                        Place::local(r),
                        Rvalue::Aggregate(AggregateKind::Variant(v, index), ops),
                    );
                    self.goto(join);
                }
                self.current = join;
                Ok(Operand::Copy(Place::local(r)))
            }
            Ty::Adt(..) | Ty::Tuple(_) | Ty::Array(..)
                if matches!(ty, Ty::Tuple(_) | Ty::Array(..))
                    || matches!(ty, Ty::Adt(d, _) if self.adts.structs.contains_key(d)) =>
            {
                let kind = match ty {
                    Ty::Adt(d, _) => AggregateKind::Struct(*d),
                    _ => AggregateKind::Tuple,
                };
                let mut ops = Vec::new();
                for (f, t) in self.fields_of(&place, ty)? {
                    let name = match f.projection.last() {
                        Some(Projection::Field { name, .. }) => name.clone(),
                        _ => unreachable!("fields_of gives fields"),
                    };
                    ops.push((name, self.clone_place(f, &t)?));
                }
                Ok(self.rvalue_temp(ty.clone(), Rvalue::Aggregate(kind, ops)))
            }
            other => Err(format!(
                "clones a value of type `{}`",
                other.display(self.res)
            )),
        }
    }

    /// A method of the prelude's struct `owner`, by name.
    fn method_of(&self, owner: DefId, name: &str) -> Result<DefId> {
        self.res
            .defs
            .iter()
            .position(|d| d.parent == Some(owner) && d.name == name)
            .map(|i| DefId(i as u32))
            .ok_or_else(|| {
                format!(
                    "uses `{}::{name}`, which is missing",
                    self.res.def(owner).name
                )
            })
    }

    /// The value a `&T` argument points at: its place and `T` (for text,
    /// the `&str` itself).
    fn arg_place(&mut self, arg: &ast::Expr) -> Result<(Place, Ty)> {
        let ty = self.ty(arg)?;
        let value = self.expr(arg)?;
        let r = self.temp_of(ty.clone(), value);
        match ty {
            Ty::Ref(_, inner) if matches!(*inner, Ty::Str) => {
                Ok((Place::local(r), Ty::Ref(false, inner)))
            }
            Ty::Ref(_, inner) => {
                let mut p = Place::local(r);
                p.projection.push(Projection::Deref);
                Ok((p, *inner))
            }
            other => Ok((Place::local(r), other)),
        }
    }

    /// A function of the prelude's `std::collections` (hashing).
    fn collections_fn(&self, name: &str) -> Result<DefId> {
        self.res
            .defs
            .iter()
            .rposition(|d| {
                d.kind == DefKind::Function
                    && d.name == name
                    && d.parent
                        .is_some_and(|p| self.res.def(p).name == "collections")
            })
            .map(|i| DefId(i as u32))
            .ok_or_else(|| format!("uses `std::collections::{name}`, which is missing"))
    }

    /// The hash of the value of type `ty` in `place`, as `#[derive(Hash)]`
    /// would make it: its fields', mixed (and an enum's variant).
    fn hash_place(&mut self, place: Place, ty: &Ty) -> Result<Operand> {
        let u64_ty = Ty::Int(IntTy::U64);
        let mix = self.collections_fn("hash_mix")?;
        let mix_in = |b: &mut Self, h: Operand, x: Operand| {
            b.call_with(mix, Vec::new(), vec![h, x], u64_ty.clone())
        };
        match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Str) => {
                let hash_str = self.collections_fn("hash_str")?;
                Ok(self.call_with(hash_str, Vec::new(), vec![Operand::Copy(place)], u64_ty))
            }
            Ty::Adt(d, _) if Some(*d) == oxeon_types::prelude_struct(self.res, "String") => {
                let r = self.rvalue_temp(
                    Ty::Ref(false, Box::new(ty.clone())),
                    Rvalue::Ref(false, place),
                );
                let text = self.as_str(r)?;
                let hash_str = self.collections_fn("hash_str")?;
                Ok(self.call_with(hash_str, Vec::new(), vec![text], u64_ty))
            }
            Ty::Int(_) | Ty::Bool | Ty::Char => {
                let x = self.rvalue_temp(
                    u64_ty.clone(),
                    Rvalue::Cast(Operand::Copy(place), u64_ty.clone()),
                );
                Ok(mix_in(self, Self::int_const(u64_ty.clone(), 0), x))
            }
            Ty::Unit => Ok(Self::int_const(u64_ty, 0)),
            Ty::Float(_) => Err("hashes a float, which has no `Hash` (as in Rust)".to_owned()),
            Ty::Ref(_, inner) | Ty::Box(inner) => {
                let mut p = place;
                p.projection.push(Projection::Deref);
                self.hash_place(p, inner)
            }
            Ty::Adt(d, _) if self.res.def(*d).name == "Vec" => {
                self.vec_call("hash_elements", place, None, ty, u64_ty)
            }
            Ty::Adt(d, _) if self.adts.enums.contains_key(d) => {
                let variants = self.variants_of(ty).ok_or("hashes an unknown enum")?;
                let u32_ty = Ty::Int(IntTy::U32);
                let tag = self.rvalue_temp(u32_ty, Rvalue::Discriminant(place.clone()));
                let tag64 =
                    self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(tag.clone(), u64_ty.clone()));
                let h = self.temp(u64_ty.clone());
                let start = mix_in(self, Self::int_const(u64_ty.clone(), 0), tag64);
                self.assign(Place::local(h), Rvalue::Use(start));
                let join = self.new_block();
                let blocks: Vec<BasicBlock> = variants.iter().map(|_| self.new_block()).collect();
                self.terminate(Terminator::SwitchInt {
                    discr: tag,
                    targets: blocks
                        .iter()
                        .enumerate()
                        .map(|(i, bb)| (i as u128, *bb))
                        .collect(),
                    otherwise: join,
                });
                for ((v, fields), bb) in variants.into_iter().zip(blocks) {
                    self.current = bb;
                    for (name, t) in fields {
                        let mut f = place.clone();
                        f.projection.push(Projection::Downcast(v));
                        let f = Self::field_place(&f, &name, t.clone());
                        let fh = self.hash_place(f, &t)?;
                        let next = mix_in(self, Operand::Copy(Place::local(h)), fh);
                        self.assign(Place::local(h), Rvalue::Use(next));
                    }
                    self.goto(join);
                }
                self.current = join;
                Ok(Operand::Copy(Place::local(h)))
            }
            Ty::Adt(..) | Ty::Tuple(_) | Ty::Array(..) => {
                let mut h = Self::int_const(u64_ty.clone(), 0);
                for (f, t) in self.fields_of(&place, ty)? {
                    let fh = self.hash_place(f, &t)?;
                    h = mix_in(self, h, fh);
                }
                Ok(h)
            }
            other => Err(format!(
                "hashes a value of type `{}`",
                other.display(self.res)
            )),
        }
    }

    /// Whether a map's key (of type `at`) equals the one looked up (of type
    /// `bt`): the same type, or text (`String` and `&str`).
    fn key_eq(&mut self, a: Place, at: &Ty, b: Place, bt: &Ty) -> Result<Operand> {
        if at == bt {
            return self.eq_places(a, b, at);
        }
        // `map.get(&10)` for `u32` keys: the literal is an `i32` (Rust infers
        // `u32`); integers compare by value.
        if let (Ty::Int(_), Ty::Int(_)) = (at, bt) {
            let u64_ty = Ty::Int(IntTy::U64);
            let x = self.rvalue_temp(
                u64_ty.clone(),
                Rvalue::Cast(Operand::Copy(a), u64_ty.clone()),
            );
            let y = self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(Operand::Copy(b), u64_ty));
            return Ok(self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Eq, x, y)));
        }
        let a = self.text_place(a, at)?;
        let b = self.text_place(b, bt)?;
        self.eq_places(a, b, &Ty::Ref(false, Box::new(Ty::Str)))
    }

    /// A place holding the `&str` of the text of type `ty` in `place` (a
    /// `String`, or a reference to text).
    fn text_place(&mut self, place: Place, ty: &Ty) -> Result<Place> {
        let mut place = place;
        let mut ty = ty.clone();
        loop {
            match ty {
                Ty::Ref(_, inner) if matches!(*inner, Ty::Str) => return Ok(place),
                Ty::Ref(_, inner) => {
                    place.projection.push(Projection::Deref);
                    ty = *inner;
                }
                Ty::Adt(d, _) if Some(d) == oxeon_types::prelude_struct(self.res, "String") => {
                    let r = self.rvalue_temp(
                        Ty::Ref(false, Box::new(ty.clone())),
                        Rvalue::Ref(false, place),
                    );
                    let t = self.as_str(r)?;
                    let Operand::Copy(p) = t else {
                        unreachable!("calls give places")
                    };
                    return Ok(p);
                }
                other => {
                    return Err(format!(
                        "compares a `{}` with text",
                        other.display(self.res)
                    ));
                }
            }
        }
    }

    /// Whether one of two types is a `String` and the other `&str`.
    fn text_pair(&self, a: &Ty, b: &Ty) -> bool {
        let string = |t: &Ty| matches!(t, Ty::Adt(d, _) if Some(*d) == oxeon_types::prelude_struct(self.res, "String"));
        let text = |t: &Ty| matches!(t, Ty::Ref(_, inner) if matches!(**inner, Ty::Str));
        (string(a) && text(b)) || (text(a) && string(b))
    }

    /// The prelude's `std::{module}::{name}`.
    fn std_item(&self, module: &str, name: &str, kind: DefKind) -> Result<DefId> {
        oxeon_types::std_item(self.res, module, name, kind)
            .ok_or_else(|| format!("uses `std::{module}::{name}`, which is missing"))
    }

    /// A function of the prelude's `std::cmp` that turns comparisons into
    /// `Ordering`s and back.
    fn cmp_helper(&self, name: &str) -> Result<DefId> {
        self.res
            .defs
            .iter()
            .rposition(|d| {
                d.kind == DefKind::Function
                    && d.name == name
                    && d.parent.is_some_and(|p| self.res.def(p).name == "cmp")
            })
            .map(|i| DefId(i as u32))
            .ok_or_else(|| format!("uses `std::cmp::{name}`, which is missing"))
    }

    /// The text `format!(..)` with these pieces and arguments makes, as a
    /// `String` (in a temporary).
    fn format_string(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
    ) -> Result<Operand> {
        let mut out = LogArgs::default();
        self.format_pieces(pieces, args, &mut out)?;
        let site = format::Site {
            level: format::Level::Format,
            pieces: out.pieces,
            span: None,
        };
        let kinds = out.kinds;
        let bits = self.host_call(
            HostFn::Log { site, kinds },
            out.operands,
            Ty::Int(IntTy::U64),
        );
        self.string_from_host(bits)
    }

    /// The `String` of text the host put on the heap (`ptr | len << 32`).
    fn string_from_host(&mut self, bits: Operand) -> Result<Operand> {
        let string_def = oxeon_types::prelude_struct(self.res, "String")
            .ok_or("uses `String`, which is missing")?;
        let ty = Ty::Adt(string_def, Vec::new());
        let from = self.method_of(string_def, "from_host_text")?;
        let s = self.call_with(from, Vec::new(), vec![bits], ty.clone());
        Ok(self.rvalue_temp(ty, Rvalue::Use(s)))
    }

    /// The type arguments a method of the impl `imp` takes for values of
    /// `ty` (the impl's parameters, matched against `ty`'s arguments).
    fn impl_type_args(imp: &oxeon_types::TraitImpl, ty: &Ty) -> Vec<Ty> {
        let (Ty::Adt(_, pattern), Ty::Adt(_, actual)) = (&imp.self_ty, ty) else {
            return Vec::new();
        };
        imp.generics
            .iter()
            .map(|g| {
                pattern
                    .iter()
                    .position(|p| *p == Ty::Param(*g))
                    .and_then(|i| actual.get(i).cloned())
                    .unwrap_or(Ty::Unknown)
            })
            .collect()
    }

    /// The text the type's `impl fmt::Display` (or `fmt::Debug`) writes for
    /// the value in `place`, as a `String`; `None` without such an impl.
    fn fmt_text(
        &mut self,
        place: &Place,
        ty: &Ty,
        debug: bool,
        spec: &format::Spec,
    ) -> Result<Option<Operand>> {
        let trait_ = oxeon_types::std_item(
            self.res,
            "fmt",
            if debug { "Debug" } else { "Display" },
            DefKind::Trait,
        );
        let Some(fmt) = oxeon_types::fmt_method(&self.types.trait_impls, trait_, ty) else {
            return Ok(None);
        };
        let imp = self
            .types
            .trait_impls
            .iter()
            .find(|i| i.methods.iter().any(|(_, m)| *m == fmt))
            .expect("the impl of its method");
        let type_args = Self::impl_type_args(imp, ty);
        let formatter = self.std_item("fmt", "Formatter", DefKind::Struct)?;
        let f_ty = Ty::Adt(formatter, Vec::new());
        // The placeholder's spec, for `f.width()`, `f.pad(..)` and the like.
        let with_spec = self.method_of(formatter, "with_spec")?;
        let usize_ty = Ty::Int(IntTy::Usize);
        let none = u64::MAX as u128;
        let align = match spec.align {
            None => 0,
            Some(format::Align::Left) => 1,
            Some(format::Align::Center) => 2,
            Some(format::Align::Right) => 3,
        };
        let spec_args = vec![
            Self::int_const(usize_ty.clone(), spec.width.map_or(none, |w| w as u128)),
            Self::int_const(usize_ty, spec.precision.map_or(none, |p| p as u128)),
            Self::int_const(Ty::Char, spec.fill as u128),
            Self::int_const(Ty::Int(IntTy::U8), align),
            Self::int_const(Ty::Bool, u128::from(spec.alternate)),
            Self::int_const(Ty::Bool, u128::from(spec.plus)),
        ];
        let f = self.call_with(with_spec, Vec::new(), spec_args, f_ty.clone());
        let f = self.temp_of(f_ty.clone(), f);
        let f_ref = self.rvalue_temp(
            Ty::Ref(true, Box::new(f_ty.clone())),
            Rvalue::Ref(true, Place::local(f)),
        );
        let v_ref = self.rvalue_temp(
            Ty::Ref(false, Box::new(ty.clone())),
            Rvalue::Ref(false, place.clone()),
        );
        let result_ty = self
            .types
            .fn_returns
            .get(&fmt)
            .cloned()
            .unwrap_or(Ty::Unknown);
        // Its own `write!`s are messages of their own: what the message being
        // formatted has sent so far waits meanwhile.
        self.host_call(HostFn::LogSave, Vec::new(), Ty::Unit);
        self.call_with(fmt, type_args, vec![v_ref, f_ref], result_ty);
        self.host_call(HostFn::LogRestore, Vec::new(), Ty::Unit);
        let into_text = self.method_of(formatter, "into_text")?;
        let string_def = oxeon_types::prelude_struct(self.res, "String")
            .ok_or("uses `String`, which is missing")?;
        let string_ty = Ty::Adt(string_def, Vec::new());
        let text = self.call_with(
            into_text,
            Vec::new(),
            vec![Operand::Copy(Place::local(f))],
            string_ty.clone(),
        );
        Ok(Some(self.rvalue_temp(string_ty, Rvalue::Use(text))))
    }

    /// `value` in a new temporary of type `ty`.
    fn temp_of(&mut self, ty: Ty, value: Operand) -> Local {
        let t = self.temp(ty);
        self.assign(Place::local(t), Rvalue::Use(value));
        t
    }

    /// The type's own method `name` (from an `impl PartialEq` or `impl
    /// PartialOrd` written by hand), if it has one.
    fn own_method(&self, ty: &Ty, name: &str) -> Option<DefId> {
        let Ty::Adt(d, _) = ty else { return None };
        self.method_of(*d, name).ok()
    }

    /// Calls the type's own comparison method `m` (`eq`, `partial_cmp`,
    /// `cmp`) on the values in `a` and `b`.
    fn own_compare(&mut self, m: DefId, a: Place, b: Place, ty: &Ty, ret: Ty) -> Operand {
        let r = Ty::Ref(false, Box::new(ty.clone()));
        let ra = self.rvalue_temp(r.clone(), Rvalue::Ref(false, a));
        let rb = self.rvalue_temp(r, Rvalue::Ref(false, b));
        let type_args = match ty {
            Ty::Adt(_, args) => args.clone(),
            _ => Vec::new(),
        };
        self.call_with(m, type_args, vec![ra, rb], ret)
    }

    /// The prelude's `Ordering`, and `Option<Ordering>`.
    fn ordering_tys(&self) -> Result<(Ty, Ty)> {
        let ordering = Ty::Adt(self.std_item("cmp", "Ordering", DefKind::Enum)?, Vec::new());
        let option = self
            .res
            .defs
            .iter()
            .rposition(|d| d.kind == DefKind::Enum && d.parent.is_none() && d.name == "Option")
            .map(|i| DefId(i as u32))
            .ok_or("uses `Option`, which is missing")?;
        Ok((ordering.clone(), Ty::Adt(option, vec![ordering])))
    }

    /// The `&str` of the `&String` in `value` (`as_str()`).
    fn as_str(&mut self, value: Operand) -> Result<Operand> {
        let string_def = self
            .res
            .defs
            .iter()
            .rposition(|d| d.kind == DefKind::Struct && d.parent.is_none() && d.name == "String")
            .map(|i| DefId(i as u32))
            .ok_or("uses `String`, which is missing")?;
        let as_str = self.method_of(string_def, "as_str")?;
        Ok(self.call_with(
            as_str,
            Vec::new(),
            vec![value],
            Ty::Ref(false, Box::new(Ty::Str)),
        ))
    }

    /// `a.name(b)` for the `&str`s in two places (`eq_str`, `cmp_str`).
    fn str_call(&mut self, name: &str, a: Place, b: Place, ret: Ty) -> Result<Operand> {
        let str_def = self
            .res
            .defs
            .iter()
            .position(|d| d.kind == DefKind::Primitive && d.name == "str")
            .map(|i| DefId(i as u32))
            .ok_or("uses `str`'s methods, which are missing")?;
        let def = self.method_of(str_def, name)?;
        Ok(self.call_with(
            def,
            Vec::new(),
            vec![Operand::Copy(a), Operand::Copy(b)],
            ret,
        ))
    }

    /// An array's length, when it's known.
    fn array_len(n: u64) -> Result<u64> {
        if n == oxeon_types::check::ARRAY_LEN_UNKNOWN {
            return Err("uses an array whose length isn't known".to_owned());
        }
        if n > 1 << 16 {
            return Err("uses an array of more than 65536 elements".to_owned());
        }
        Ok(n)
    }

    /// `x @ ..` in a slice pattern.
    fn is_rest_binding(p: &ast::Pat) -> bool {
        matches!(&p.kind, PatKind::Ident { sub: Some(s), .. } if matches!(s.kind, PatKind::Rest))
    }

    /// Runs `body` with `i` from 0 to `n - 1` (a `usize` operand).
    fn count_loop(
        &mut self,
        n: u64,
        mut body: impl FnMut(&mut Self, Operand) -> Result<()>,
    ) -> Result<()> {
        let usize_ty = Ty::Int(IntTy::Usize);
        let i = self.temp(usize_ty.clone());
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body_bb = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(
                BinaryOp::Lt,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty.clone(), n as u128),
            ),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body_bb,
        });
        self.current = body_bb;
        body(self, Operand::Copy(Place::local(i)))?;
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty, 1),
            ),
        );
        self.goto(header);
        self.current = exit;
        Ok(())
    }

    /// The array `arr` evaluates to, as a place, behind any references, and
    /// whether it was behind a reference.
    fn array_place(&mut self, arr: &ast::Expr) -> Result<(Place, Ty, u64, bool)> {
        let mut place = self.place_or_temp(arr)?;
        let mut ty = self.ty(arr)?;
        let mut through_ref = false;
        while let Ty::Ref(_, inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
            through_ref = true;
        }
        let Ty::Array(elem, n) = ty else {
            return Err("uses something that isn't an array as one".to_owned());
        };
        Ok((place, *elem, Self::array_len(n)?, through_ref))
    }

    /// `a[i]` on an array: checks `i` (out of range panics), then the
    /// element, behind a reference.
    fn array_index_place(
        &mut self,
        arr: &ast::Expr,
        index: &ast::Expr,
        elem: &Ty,
        n: u64,
    ) -> Result<Place> {
        let n = Self::array_len(n)?;
        let mutable = self.writing;
        let (place, _, _, _) = self.array_place(arr)?;
        let arr_ty = Ty::Array(Box::new(elem.clone()), n);
        let base = self.rvalue_temp(
            Ty::Ref(mutable, Box::new(arr_ty)),
            Rvalue::Ref(mutable, place),
        );
        let i = self.expr(index)?;
        let len = Self::int_const(Ty::Int(IntTy::Usize), n as u128);
        let ok = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, i.clone(), len.clone()),
        );
        let in_range = self.new_block();
        let out_of_range = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: ok,
            targets: vec![(0, out_of_range)],
            otherwise: in_range,
        });
        self.current = out_of_range;
        let mut out = LogArgs::default();
        out.text("index out of bounds: the len is ");
        out.pieces.push(format::Piece::Arg(format::Spec::default()));
        out.operands.push(len);
        out.kinds.push(format::ArgKind::Usize);
        out.text(" but the index is ");
        out.pieces.push(format::Piece::Arg(format::Spec::default()));
        out.operands.push(i.clone());
        out.kinds.push(format::ArgKind::Usize);
        self.panic(out, arr.span.to(index.span));
        self.current = in_range;
        let r_ty = Ty::Ref(mutable, Box::new(elem.clone()));
        let element = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![base, i],
            r_ty.clone(),
        );
        let r = self.temp(r_ty);
        self.assign(Place::local(r), Rvalue::Use(element));
        let mut p = Place::local(r);
        p.projection.push(Projection::Deref);
        Ok(p)
    }

    /// `for x in arr`, `&arr` or `&mut arr`: the elements, or references to
    /// them.
    fn for_array(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let iter_ty = self.ty(iter)?;
        let by_ref = match &iter_ty {
            Ty::Ref(m, _) => Some(*m),
            _ => None,
        };
        let (place, elem, n, _) = self.array_place(iter)?;
        let mutable = by_ref == Some(true);
        let arr_ty = Ty::Array(Box::new(elem.clone()), n);
        let base = self.rvalue_temp(
            Ty::Ref(mutable, Box::new(arr_ty)),
            Rvalue::Ref(mutable, place),
        );
        let len = Self::int_const(Ty::Int(IntTy::Usize), n as u128);
        self.for_elements(label, pat, base, len, elem, by_ref, body)
    }

    /// A loop over the `len` elements at `base`: references to them
    /// (`by_ref`), or copies.
    #[allow(clippy::too_many_arguments)]
    fn for_elements(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        base: Operand,
        len: Operand,
        elem: Ty,
        by_ref: Option<bool>,
        body: &ast::Block,
    ) -> Result<Operand> {
        let mutable = by_ref == Some(true);
        let usize_ty = Ty::Int(IntTy::Usize);
        let base = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(base));
        let len = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(len));
        let i = self.temp(usize_ty.clone());
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, Operand::Copy(Place::local(i)), len),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body_bb,
        });
        self.current = body_bb;
        let r_ty = Ty::Ref(mutable, Box::new(elem.clone()));
        let element = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![base, Operand::Copy(Place::local(i))],
            r_ty.clone(),
        );
        let r = self.temp(r_ty.clone());
        self.assign(Place::local(r), Rvalue::Use(element));
        match by_ref {
            // References to the elements.
            Some(_) => self.bind_pat(pat, Place::local(r), r_ty)?,
            // The elements themselves (copied out; the array is used up).
            None => {
                let mut p = Place::local(r);
                p.projection.push(Projection::Deref);
                let v = self.temp(elem.clone());
                self.assign(Place::local(v), Rvalue::Duplicate(p));
                self.bind_pat(pat, Place::local(v), elem)?;
            }
        }
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty, 1),
            ),
        );
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    /// `arr.method(..)` or `s.method(..)` on a slice: `Vec`'s method, on a
    /// `Vec` that shares the elements (never grown, nor dropped).
    fn array_method(
        &mut self,
        receiver: &ast::Expr,
        method: &ast::Ident,
        args: &[ast::Expr],
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Result<Operand> {
        let mutable = matches!(
            method.name.as_str(),
            "sort"
                | "sort_unstable"
                | "sort_by_key"
                | "reverse"
                | "swap"
                | "iter_mut"
                | "first_mut"
                | "last_mut"
                | "get_mut"
        );
        let (ptr, len, elem) = self.seq_parts(receiver, mutable)?;
        let view = self.vec_view(ptr, len, &elem, mutable)?;
        if method.name == "to_vec" {
            let def = self.vec_method(self.vec_def()?, "to_vec")?;
            return Ok(self.call_with(def, vec![elem], vec![view], ty));
        }
        let def = self
            .types
            .member_refs
            .iter()
            .find(|r| r.span == method.span)
            .map(|r| r.def)
            .ok_or("calls an array method it can't find")?;
        let mut ops = vec![view];
        for a in args {
            ops.push(self.expr(a)?);
        }
        Ok(self.call(def, ops, ty, span))
    }

    /// The prelude's `Vec`.
    fn vec_def(&self) -> Result<DefId> {
        self.res
            .defs
            .iter()
            .position(|d| d.kind == DefKind::Struct && d.name == "Vec")
            .map(|i| DefId(i as u32))
            .ok_or_else(|| "uses a `Vec`, which is missing".to_owned())
    }

    /// A reference to a `Vec` of the `len` elements at `ptr`, which it
    /// doesn't own: `Vec`'s methods on an array or a slice.
    fn vec_view(
        &mut self,
        ptr: Operand,
        len: Operand,
        elem: &Ty,
        mutable: bool,
    ) -> Result<Operand> {
        let vec_def = self.vec_def()?;
        let vec_ty = Ty::Adt(vec_def, vec![elem.clone()]);
        let v = self.temp(vec_ty.clone());
        self.assign(
            Place::local(v),
            Rvalue::Aggregate(
                AggregateKind::Struct(vec_def),
                vec![
                    ("ptr".to_owned(), ptr),
                    ("len".to_owned(), len.clone()),
                    ("cap".to_owned(), len),
                ],
            ),
        );
        Ok(self.rvalue_temp(
            Ty::Ref(mutable, Box::new(vec_ty)),
            Rvalue::Ref(mutable, Place::local(v)),
        ))
    }

    /// A `&[T]` (or `&mut [T]`) of the `len` elements at `ptr`.
    fn slice_value(&mut self, ptr: Operand, len: Operand, elem: Ty, mutable: bool) -> Operand {
        self.rvalue_temp(
            Ty::Ref(mutable, Box::new(Ty::Slice(Box::new(elem)))),
            Rvalue::Aggregate(
                AggregateKind::Tuple,
                vec![("ptr".to_owned(), ptr), ("len".to_owned(), len)],
            ),
        )
    }

    /// The address and length of the elements `e` evaluates to (a `Vec`,
    /// an array, a slice, a `String` or text) through any references, and
    /// their type (`u8` for text).
    fn seq_parts(&mut self, e: &ast::Expr, mutable: bool) -> Result<(Operand, Operand, Ty)> {
        let usize_ty = Ty::Int(IntTy::Usize);
        let fields = |p: &Place| {
            (
                Operand::Copy(Self::field_place(p, "ptr", usize_ty.clone())),
                Operand::Copy(Self::field_place(p, "len", usize_ty.clone())),
            )
        };
        let mut ty = self.ty(e)?;
        // `v[a..b].len()`: the slice first.
        let mut place = match &e.kind {
            ExprKind::Index { expr: base, index }
                if matches!(index.kind, ExprKind::Range { .. }) =>
            {
                ty = Ty::Ref(mutable, Box::new(ty));
                let r = self.range_slice(base, index, mutable, ty.clone())?;
                let t = self.temp(ty.clone());
                self.assign(Place::local(t), Rvalue::Use(r));
                Place::local(t)
            }
            _ => self.place_or_temp(e)?,
        };
        loop {
            match ty {
                // A `&[T]` or `&str` is its own address and length.
                Ty::Ref(_, inner) if matches!(*inner, Ty::Slice(_) | Ty::Str) => {
                    let elem = match *inner {
                        Ty::Slice(t) => *t,
                        _ => Ty::Int(IntTy::U8),
                    };
                    let (ptr, len) = fields(&place);
                    return Ok((ptr, len, elem));
                }
                Ty::Ref(_, inner) | Ty::Box(inner) => {
                    place.projection.push(Projection::Deref);
                    ty = *inner;
                }
                _ => break,
            }
        }
        match ty {
            Ty::Array(elem, n) => {
                let n = Self::array_len(n)?;
                let arr_ty = Ty::Array(elem.clone(), n);
                let r = self.rvalue_temp(
                    Ty::Ref(mutable, Box::new(arr_ty)),
                    Rvalue::Ref(mutable, place),
                );
                Ok((r, Self::int_const(usize_ty, n as u128), *elem))
            }
            Ty::Adt(d, _) if self.res.def(d).name == "String" => {
                let bytes = Ty::Adt(self.vec_def()?, vec![Ty::Int(IntTy::U8)]);
                let (ptr, len) = fields(&Self::field_place(&place, "vec", bytes));
                Ok((ptr, len, Ty::Int(IntTy::U8)))
            }
            Ty::Adt(d, args) if self.res.def(d).name == "Vec" && args.len() == 1 => {
                let (ptr, len) = fields(&place);
                Ok((ptr, len, args[0].clone()))
            }
            other => Err(format!("takes a slice of `{}`", other.display(self.res))),
        }
    }

    /// Goes on when `ok`; otherwise panics with `texts` around `values`
    /// (`usize`s).
    fn check_or_panic(
        &mut self,
        ok: Operand,
        texts: &[&str],
        values: Vec<Operand>,
        span: oxeon_diagnostics::Span,
    ) {
        let good = self.new_block();
        let bad = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: ok,
            targets: vec![(0, bad)],
            otherwise: good,
        });
        self.current = bad;
        let mut out = LogArgs::default();
        let mut values = values.into_iter();
        for t in texts {
            out.text(t);
            if let Some(v) = values.next() {
                out.pieces.push(format::Piece::Arg(format::Spec::default()));
                out.operands.push(v);
                out.kinds.push(format::ArgKind::Usize);
            }
        }
        self.panic(out, span);
        self.current = good;
    }

    /// `&v[a..b]`, `&s[..n]`: the elements (or text) from `a` up to `b`,
    /// which must be in range (and, in text, between characters).
    fn range_slice(
        &mut self,
        base: &ast::Expr,
        range: &ast::Expr,
        mutable: bool,
        ty: Ty,
    ) -> Result<Operand> {
        let ExprKind::Range {
            start,
            end,
            inclusive,
        } = &range.kind
        else {
            return Err("slices with something that isn't a range".to_owned());
        };
        let span = base.span.to(range.span);
        let text = matches!(strip_refs(&ty), Ty::Str);
        let (ptr, len, elem) = self.seq_parts(base, mutable)?;
        let usize_ty = Ty::Int(IntTy::Usize);
        let ptr = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(ptr));
        let len = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(len));
        let a = match start {
            Some(s) => self.expr(s)?,
            None => Self::int_const(usize_ty.clone(), 0),
        };
        let a = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(a));
        let b = match end {
            Some(e) if *inclusive => {
                let b = self.expr(e)?;
                let one = Self::int_const(usize_ty.clone(), 1);
                self.rvalue_temp(usize_ty.clone(), Rvalue::Binary(BinaryOp::Add, b, one))
            }
            Some(e) => self.expr(e)?,
            None => len.clone(),
        };
        let b = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(b));
        let what = if text { "text" } else { "slice" };
        let ok = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Le, b.clone(), len.clone()),
        );
        let end_msg = format!(" out of range for {what} of length ");
        self.check_or_panic(
            ok,
            &["range end index ", &end_msg],
            vec![b.clone(), len.clone()],
            span,
        );
        let ok = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Le, a.clone(), b.clone()));
        let start_msg = format!("{what} index starts at ");
        self.check_or_panic(
            ok,
            &[&start_msg, " but ends at "],
            vec![a.clone(), b.clone()],
            span,
        );
        if text {
            for at in [a.clone(), b.clone()] {
                self.char_boundary_check(ptr.clone(), len.clone(), at, span);
            }
        }
        let first = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![ptr, a.clone()],
            usize_ty.clone(),
        );
        let n = self.rvalue_temp(usize_ty, Rvalue::Binary(BinaryOp::Sub, b, a));
        Ok(self.rvalue_temp(
            ty,
            Rvalue::Aggregate(
                AggregateKind::Tuple,
                vec![("ptr".to_owned(), first), ("len".to_owned(), n)],
            ),
        ))
    }

    /// Panics unless byte `at` of the text at `ptr` starts a character (or
    /// is its end).
    fn char_boundary_check(
        &mut self,
        ptr: Operand,
        len: Operand,
        at: Operand,
        span: oxeon_diagnostics::Span,
    ) {
        let u8_ty = Ty::Int(IntTy::U8);
        let inside = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Lt, at.clone(), len));
        let look = self.new_block();
        let done = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: inside,
            targets: vec![(0, done)],
            otherwise: look,
        });
        self.current = look;
        let r = self.intrinsic_call(
            Intrinsic::ElementRef(u8_ty.clone()),
            vec![ptr, at.clone()],
            Ty::Ref(false, Box::new(u8_ty.clone())),
        );
        let Operand::Copy(mut p) = r else {
            unreachable!("intrinsic results are places")
        };
        p.projection.push(Projection::Deref);
        let top = self.rvalue_temp(
            u8_ty.clone(),
            Rvalue::Binary(
                BinaryOp::BitAnd,
                Operand::Copy(p),
                Self::int_const(u8_ty.clone(), 0xC0),
            ),
        );
        let ok = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Ne, top, Self::int_const(u8_ty, 0x80)),
        );
        self.check_or_panic(
            ok,
            &["byte index ", " is not a char boundary"],
            vec![at],
            span,
        );
        self.goto(done);
        self.current = done;
    }

    /// Calls `Vec::name(&a, &b)` on the elements of the slices in `a` and
    /// `b` (`elements_eq`, `elements_cmp`).
    fn slice_call(
        &mut self,
        name: &str,
        a: Place,
        b: Place,
        elem: &Ty,
        ret: Ty,
    ) -> Result<Operand> {
        let usize_ty = Ty::Int(IntTy::Usize);
        let mut views = Vec::new();
        for p in [a, b] {
            let ptr = Operand::Copy(Self::field_place(&p, "ptr", usize_ty.clone()));
            let len = Operand::Copy(Self::field_place(&p, "len", usize_ty.clone()));
            views.push(self.vec_view(ptr, len, elem, false)?);
        }
        let def = self.vec_method(self.vec_def()?, name)?;
        Ok(self.call_with(def, vec![elem.clone()], views, ret))
    }

    /// The place of the `&[T]` a `[T]` place is behind.
    fn fat_place(place: &Place) -> Result<Place> {
        let mut fat = place.clone();
        match fat.projection.pop() {
            Some(Projection::Deref) => Ok(fat),
            _ => Err("matches a slice that isn't behind a reference".to_owned()),
        }
    }

    /// The elements a slice pattern names, with their positions in a slice
    /// of `len` elements, and the place of the `rest @ ..` slice if any.
    #[allow(clippy::type_complexity)]
    fn slice_pattern_places<'p>(
        &mut self,
        pats: &'p [ast::Pat],
        fat: &Place,
        elem: &Ty,
    ) -> Result<(Vec<(&'p ast::Pat, Place)>, Option<(&'p ast::Pat, Place)>)> {
        let usize_ty = Ty::Int(IntTy::Usize);
        let ptr = Operand::Copy(Self::field_place(fat, "ptr", usize_ty.clone()));
        let len = Operand::Copy(Self::field_place(fat, "len", usize_ty.clone()));
        let is_rest = |p: &ast::Pat| matches!(p.kind, PatKind::Rest) || Self::is_rest_binding(p);
        let rest = pats.iter().position(is_rest);
        let mut out = Vec::new();
        let mut rest_place = None;
        for (i, p) in pats.iter().enumerate() {
            if Some(i) == rest {
                if Self::is_rest_binding(p) {
                    let after = (pats.len() - i - 1) as u128;
                    let n = self.rvalue_temp(
                        usize_ty.clone(),
                        Rvalue::Binary(
                            BinaryOp::Sub,
                            len.clone(),
                            Self::int_const(usize_ty.clone(), after + i as u128),
                        ),
                    );
                    let first = self.intrinsic_call(
                        Intrinsic::ElementRef(elem.clone()),
                        vec![ptr.clone(), Self::int_const(usize_ty.clone(), i as u128)],
                        usize_ty.clone(),
                    );
                    let s = self.slice_value(first, n, elem.clone(), false);
                    let Operand::Copy(sp) = s else {
                        unreachable!("temps are places")
                    };
                    rest_place = Some((p, sp));
                }
                continue;
            }
            let at = match rest {
                Some(r) if i > r => self.rvalue_temp(
                    usize_ty.clone(),
                    Rvalue::Binary(
                        BinaryOp::Sub,
                        len.clone(),
                        Self::int_const(usize_ty.clone(), (pats.len() - i) as u128),
                    ),
                ),
                _ => Self::int_const(usize_ty.clone(), i as u128),
            };
            let r = self.intrinsic_call(
                Intrinsic::ElementRef(elem.clone()),
                vec![ptr.clone(), at],
                Ty::Ref(false, Box::new(elem.clone())),
            );
            let Operand::Copy(mut place) = r else {
                unreachable!("intrinsic results are places")
            };
            place.projection.push(Projection::Deref);
            out.push((p, place));
        }
        Ok((out, rest_place))
    }

    /// `T` for a `Vec<T>` or a reference to one.
    fn vec_elem(&self, ty: &Ty) -> Option<Ty> {
        let mut ty = ty;
        while let Ty::Ref(_, inner) = ty {
            ty = inner;
        }
        match ty {
            Ty::Adt(d, args) if self.res.def(*d).name == "Vec" => args.first().cloned(),
            _ => None,
        }
    }

    /// A field of the `Vec` behind the reference in `vec_ref`.
    fn vec_field(vec_ref: Local, name: &str) -> Operand {
        let mut p = Place::local(vec_ref);
        p.projection.push(Projection::Deref);
        p.projection.push(Projection::Field {
            name: name.to_owned(),
            ty: Ty::Int(IntTy::Usize),
        });
        Operand::Copy(p)
    }

    /// `v[i]` on a `Vec`: borrows `v` (mutably when assigned through),
    /// checks `i` (out of range traps, like Rust's panic), and is the
    /// element behind a reference.
    fn index_place(&mut self, vec: &ast::Expr, index: &ast::Expr) -> Result<Place> {
        let vec_ty = self.ty(vec)?;
        if let Ty::Array(elem, n) = strip_refs(&vec_ty).clone() {
            return self.array_index_place(vec, index, &elem, n);
        }
        if matches!(strip_refs(&vec_ty), Ty::Slice(_)) {
            let mutable = self.writing;
            let (ptr, len, elem) = self.seq_parts(vec, mutable)?;
            let len = self.rvalue_temp(Ty::Int(IntTy::Usize), Rvalue::Use(len));
            let i = self.expr(index)?;
            let ok = self.rvalue_temp(
                Ty::Bool,
                Rvalue::Binary(BinaryOp::Lt, i.clone(), len.clone()),
            );
            self.check_or_panic(
                ok,
                &["index out of bounds: the len is ", " but the index is "],
                vec![len, i.clone()],
                vec.span.to(index.span),
            );
            let element = self.intrinsic_call(
                Intrinsic::ElementRef(elem.clone()),
                vec![ptr, i],
                Ty::Ref(mutable, Box::new(elem)),
            );
            let Operand::Copy(mut p) = element else {
                unreachable!("intrinsic results are places")
            };
            p.projection.push(Projection::Deref);
            return Ok(p);
        }
        if let Ty::Adt(d, targs) = strip_refs(&vec_ty)
            && self.res.def(*d).name == "HashMap"
            && targs.len() == 2
        {
            return self.map_index_place(vec, index, *d, targs.clone());
        }
        let elem = self
            .vec_elem(&vec_ty)
            .ok_or("indexes something that isn't a `Vec`")?;
        let mutable = self.writing;
        // The `Vec` itself, through however many references.
        let mut place = self.place_or_temp(vec)?;
        let mut ty = vec_ty;
        while let Ty::Ref(_, inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        let ref_ty = Ty::Ref(mutable, Box::new(ty));
        let r = self.temp(ref_ty);
        self.assign(Place::local(r), Rvalue::Ref(mutable, place));
        let i = self.expr(index)?;
        let len = Self::vec_field(r, "len");
        let ok = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, i.clone(), len.clone()),
        );
        let in_range = self.new_block();
        let out_of_range = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: ok,
            targets: vec![(0, out_of_range)],
            otherwise: in_range,
        });
        self.current = out_of_range;
        let mut out = LogArgs::default();
        let usize_arg = |out: &mut LogArgs, value: Operand| {
            out.pieces.push(format::Piece::Arg(format::Spec::default()));
            out.operands.push(value);
            out.kinds.push(format::ArgKind::Usize);
        };
        out.text("index out of bounds: the len is ");
        usize_arg(&mut out, len);
        out.text(" but the index is ");
        usize_arg(&mut out, i.clone());
        self.panic(out, vec.span.to(index.span));
        self.current = in_range;
        let element = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![Self::vec_field(r, "ptr"), i],
            Ty::Ref(mutable, Box::new(elem)),
        );
        let Operand::Copy(mut p) = element else {
            unreachable!("intrinsic results are places")
        };
        p.projection.push(Projection::Deref);
        Ok(p)
    }

    /// `map[&key]`: `HashMap::index(&map, &key)`, which panics when the
    /// key isn't there, then the value it refers to.
    fn map_index_place(
        &mut self,
        map: &ast::Expr,
        index: &ast::Expr,
        map_def: DefId,
        targs: Vec<Ty>,
    ) -> Result<Place> {
        if self.writing {
            return Err("changes a value through `map[key]`".to_owned());
        }
        let index_fn = self
            .res
            .defs
            .iter()
            .position(|d| d.parent == Some(map_def) && d.name == "index")
            .map(|i| DefId(i as u32))
            .ok_or("indexes a `HashMap`, but `HashMap::index` is missing")?;
        let Ty::Ref(_, key) = self.ty(index)? else {
            return Err("indexes a map with a key that isn't a reference".to_owned());
        };
        let mut place = self.place_or_temp(map)?;
        let mut ty = self.ty(map)?;
        while let Ty::Ref(_, inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        let r = self.rvalue_temp(Ty::Ref(false, Box::new(ty)), Rvalue::Ref(false, place));
        let k = self.expr(index)?;
        let value = targs[1].clone();
        let mut type_args = targs;
        type_args.push(*key);
        let found = self.call_with(
            index_fn,
            type_args,
            vec![r, k],
            Ty::Ref(false, Box::new(value)),
        );
        let Operand::Copy(mut p) = found else {
            unreachable!("call results are places")
        };
        p.projection.push(Projection::Deref);
        Ok(p)
    }

    /// `for x in &v` / `&mut v` (or `v.iter()`): a reference to each element.
    fn for_vec(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let PatKind::Ident {
            name, sub: None, ..
        } = &pat.kind
        else {
            return Err("uses a pattern in a `for` loop over a `Vec`".to_owned());
        };
        let iter_ty = self.ty(iter)?;
        let elem = self.vec_elem(&iter_ty).expect("checked by the caller");
        let mutable = matches!(iter_ty, Ty::Ref(true, _));
        let v = self.expr(iter)?;
        let r = self.temp(iter_ty);
        self.assign(Place::local(r), Rvalue::Use(v));
        let usize_ty = Ty::Int(IntTy::Usize);
        let i = self.temp(usize_ty.clone());
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(
                BinaryOp::Lt,
                Operand::Copy(Place::local(i)),
                Self::vec_field(r, "len"),
            ),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body_bb,
        });
        self.current = body_bb;
        let x = self.bind(name)?;
        let element = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![Self::vec_field(r, "ptr"), Operand::Copy(Place::local(i))],
            Ty::Ref(mutable, Box::new(elem)),
        );
        self.assign_as(
            Place::local(x),
            Rvalue::Use(element),
            StatementKind::Binding,
        );
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty, 1),
            ),
        );
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    /// How to build a value of the struct or variant `def`.
    fn constructor(&self, def: DefId) -> Option<AggregateKind> {
        if self.adts.structs.contains_key(&def) {
            return Some(AggregateKind::Struct(def));
        }
        let (_, index) = self.adts.variants.get(&def)?;
        Some(AggregateKind::Variant(def, *index))
    }

    /// The type of a method's `self` parameter.
    fn self_ty(&self, method: DefId) -> Option<Ty> {
        // From the signature: `&self`, `&mut self` or `self`.
        match self.self_refs.get(&method)? {
            Some(m) => Some(Ty::Ref(*m, Box::new(Ty::Unknown))),
            None => Some(Ty::Unknown),
        }
    }

    /// The place an assignment writes to (an indexed `Vec` is borrowed
    /// mutably for it).
    fn place_for_write(&mut self, e: &ast::Expr) -> Result<Place> {
        let saved = std::mem::replace(&mut self.writing, true);
        let place = self.place(e);
        self.writing = saved;
        place
    }

    /// The place an expression denotes: a variable, `(*p).field`, `*p`.
    fn place(&mut self, e: &ast::Expr) -> Result<Place> {
        match &e.kind {
            ExprKind::Paren(inner) => self.place(inner),
            ExprKind::Path(path) => {
                if let Some(def) = self.path_def(path) {
                    if let Some(&local) = self.vars.get(&def) {
                        return Ok(Place::local(local));
                    }
                    if let Some(place) = self.captured.get(&def) {
                        return Ok(place.clone());
                    }
                }
                Err("assigns to something other than a variable".to_owned())
            }
            ExprKind::Field { expr, name } => {
                let mut place = self.place_or_temp(expr)?;
                // Auto-deref: `p.x` on a `&P` (or a `Box<P>`) is `(*p).x`.
                let mut base = self.ty(expr)?;
                while let Ty::Ref(_, inner) | Ty::Box(inner) = base {
                    place.projection.push(Projection::Deref);
                    base = *inner;
                }
                place.projection.push(Projection::Field {
                    name: name.name.clone(),
                    ty: self.ty(e)?,
                });
                Ok(place)
            }
            ExprKind::Index { expr, index } => self.index_place(expr, index),
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => {
                let mut place = self.place_or_temp(expr)?;
                place.projection.push(Projection::Deref);
                Ok(place)
            }
            _ => Err("assigns to something other than a variable".to_owned()),
        }
    }

    /// The place for `e`, or a temporary holding its value.
    fn place_or_temp(&mut self, e: &ast::Expr) -> Result<Place> {
        let is_place = match &e.kind {
            ExprKind::Path(path) => self
                .path_def(path)
                .is_some_and(|d| self.vars.contains_key(&d) || self.captured.contains_key(&d)),
            ExprKind::Paren(inner) => return self.place_or_temp(inner),
            ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref, ..
            } => true,
            _ => false,
        };
        if is_place {
            return self.place(e);
        }
        let ty = self.ty(e)?;
        let v = self.expr(e)?;
        let t = self.temp(ty);
        self.assign(Place::local(t), Rvalue::Use(v));
        Ok(Place::local(t))
    }

    /// `a && b` and `a || b`: `b` only runs when it decides the result.
    fn short_circuit(&mut self, op: BinaryOp, lhs: &ast::Expr, rhs: &ast::Expr) -> Result<Operand> {
        let result = self.temp(Ty::Bool);
        let a = self.expr(lhs)?;
        let eval_rhs = self.new_block();
        let shortcut = self.new_block();
        let join = self.new_block();
        // `&&`: false skips the right side; `||`: true does.
        let (on_false, on_true) = if op == BinaryOp::And {
            (shortcut, eval_rhs)
        } else {
            (eval_rhs, shortcut)
        };
        self.terminate(Terminator::SwitchInt {
            discr: a,
            targets: vec![(0, on_false)],
            otherwise: on_true,
        });
        self.current = shortcut;
        let decided = u128::from(op == BinaryOp::Or);
        self.assign(
            Place::local(result),
            Rvalue::Use(Self::int_const(Ty::Bool, decided)),
        );
        self.goto(join);
        self.current = eval_rhs;
        let b = self.expr(rhs)?;
        self.assign(Place::local(result), Rvalue::Use(b));
        self.goto(join);
        self.current = join;
        Ok(Operand::Copy(Place::local(result)))
    }

    fn if_expr(
        &mut self,
        cond: &ast::Expr,
        then: &ast::Block,
        else_: Option<&ast::Expr>,
        ty: Ty,
    ) -> Result<Operand> {
        let c = self.expr(cond)?;
        let result = has_value(&ty).then(|| self.temp(ty));
        let then_bb = self.new_block();
        let else_bb = self.new_block();
        let join = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: c,
            targets: vec![(0, else_bb)],
            otherwise: then_bb,
        });
        self.current = then_bb;
        let v = self.block(then)?;
        if let Some(r) = result {
            self.assign(Place::local(r), Rvalue::Use(v));
        }
        self.goto(join);
        self.current = else_bb;
        if let Some(else_) = else_ {
            let v = self.expr(else_)?;
            if let Some(r) = result {
                self.assign(Place::local(r), Rvalue::Use(v));
            }
        }
        self.goto(join);
        self.current = join;
        Ok(result.map_or_else(Operand::unit, |r| Operand::Copy(Place::local(r))))
    }

    fn while_loop(
        &mut self,
        label: Option<&ast::Lifetime>,
        cond: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let header = self.new_block();
        let body_bb = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let c = self.expr(cond)?;
        self.terminate(Terminator::SwitchInt {
            discr: c,
            targets: vec![(0, exit)],
            otherwise: body_bb,
        });
        self.current = body_bb;
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: header,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    fn loop_expr(
        &mut self,
        label: Option<&ast::Lifetime>,
        body: &ast::Block,
        ty: Ty,
    ) -> Result<Operand> {
        let header = self.new_block();
        let exit = self.new_block();
        let result = has_value(&ty).then(|| self.temp(ty));
        self.goto(header);
        self.current = header;
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: header,
            result,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(header);
        self.current = exit;
        Ok(result.map_or_else(Operand::unit, |r| Operand::Copy(Place::local(r))))
    }

    fn frame(&self, label: Option<&ast::Lifetime>) -> Result<usize> {
        match label {
            Some(l) => self
                .loops
                .iter()
                .rposition(|f| f.label.as_deref() == Some(l.name.as_str())),
            None => self.loops.len().checked_sub(1),
        }
        .ok_or_else(|| "breaks out of something that isn't a loop".to_owned())
    }

    /// The query a `for` loop iterates: `&q`, `&mut q`, `q.iter()`, `q.iter_mut()`.
    fn query_of(&self, iter: &ast::Expr) -> Option<Local> {
        let path = match &iter.kind {
            ExprKind::Ref { expr, .. } => expr,
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } if args.is_empty()
                && matches!(method.name.as_str(), "iter" | "iter_mut" | "read") =>
            {
                receiver
            }
            ExprKind::Paren(inner) => return self.query_of(inner),
            _ => return None,
        };
        let ExprKind::Path(p) = &path.kind else {
            return None;
        };
        let local = *self.vars.get(&self.path_def(p)?)?;
        matches!(self.locals[local.index()].ty, Ty::Query(_)).then_some(local)
    }

    fn iterator_of(&self, iter: &ast::Expr) -> Option<(DefId, Ty, Ty)> {
        self.iterator_of_ty(self.ty(iter).ok()?)
    }

    /// [`Builder::iterator_of`], for a value of type `iter_ty`.
    fn iterator_of_ty(&self, iter_ty: Ty) -> Option<(DefId, Ty, Ty)> {
        let (owner, args) = match &iter_ty {
            Ty::Adt(owner, args) => (*owner, args.clone()),
            Ty::Ref(_, inner) => match &**inner {
                Ty::Adt(owner, args) => (*owner, args.clone()),
                _ => return None,
            },
            _ => return None,
        };
        let trait_def = self.res.defs.iter().enumerate().find_map(|(i, def)| {
            (def.kind == DefKind::Trait && def.name == "Iterator").then_some(DefId(i as u32))
        })?;
        if !self
            .res
            .impls
            .iter()
            .any(|i| i.self_ty == Some(owner) && i.trait_ == Some(trait_def))
        {
            return None;
        }
        let next = self
            .res
            .defs
            .iter()
            .enumerate()
            .find_map(|(i, def)| {
                (def.kind == DefKind::Method && def.parent == Some(owner) && def.name == "next")
                    .then_some(DefId(i as u32))
            })
            .or_else(|| {
                self.res.defs.iter().enumerate().find_map(|(i, def)| {
                    (def.kind == DefKind::Method
                        && def.parent == Some(trait_def)
                        && def.name == "next")
                        .then_some(DefId(i as u32))
                })
            })?;
        let assoc = self.res.defs.iter().enumerate().find_map(|(i, def)| {
            (def.kind == DefKind::AssocType && def.parent == Some(trait_def) && def.name == "Item")
                .then_some(DefId(i as u32))
        })?;
        let elem = self
            .types
            .normalize(&Ty::Assoc(Box::new(Ty::Adt(owner, args.clone())), assoc));
        Some((next, iter_ty, elem))
    }

    fn for_iterator(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let found = self
            .iterator_of(iter)
            .ok_or_else(|| "uses a `for` loop over a type that isn't an iterator".to_owned())?;
        let value = self.expr(iter)?;
        self.for_iterator_value(label, pat, value, found, body)
    }

    /// `for x in v` over a `v` that isn't an iterator itself: the iterator
    /// its `iter()`, `iter_mut()` or `into_iter()` gives, as Rust's
    /// `IntoIterator` does (`for (k, v) in &map`).
    fn for_into_iter(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let (method, type_args, ret) = self.types.for_iter_methods[&iter.span].clone();
        let type_args: Vec<Ty> = type_args
            .iter()
            .map(|t| self.types.normalize(&t.subst(&self.subst)))
            .collect();
        let ret = self.types.normalize(&ret.subst(&self.subst));
        let receiver = self.expr(iter)?;
        let value = self.call_with(method, type_args, vec![receiver], ret.clone());
        let found = self
            .iterator_of_ty(ret)
            .ok_or_else(|| "uses a `for` loop over a type that isn't an iterator".to_owned())?;
        self.for_iterator_value(label, pat, value, found, body)
    }

    /// The loop over the iterator `value`: `next()` until `None`.
    fn for_iterator_value(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        value: Operand,
        (next, iter_ty, elem): (DefId, Ty, Ty),
        body: &ast::Block,
    ) -> Result<Operand> {
        let iterator = self.temp(iter_ty.clone());
        self.assign(Place::local(iterator), Rvalue::Use(value));

        let (owner, args) = match &iter_ty {
            Ty::Adt(owner, args) => (*owner, args.clone()),
            Ty::Ref(_, inner) => match &**inner {
                Ty::Adt(owner, args) => (*owner, args.clone()),
                _ => return Err("uses a `for` loop over a type that isn't an iterator".to_owned()),
            },
            _ => return Err("uses a `for` loop over a type that isn't an iterator".to_owned()),
        };
        let option = self
            .res
            .defs
            .iter()
            .enumerate()
            .find_map(|(i, def)| {
                (def.kind == DefKind::Enum && def.name == "Option").then_some(DefId(i as u32))
            })
            .ok_or_else(|| "uses an iterator without `Option`".to_owned())?;
        let next_ty = Ty::Adt(option, vec![elem.clone()]);
        let some = self
            .res
            .defs
            .iter()
            .enumerate()
            .find_map(|(i, def)| {
                (def.kind == DefKind::Variant && def.parent == Some(option) && def.name == "Some")
                    .then_some(DefId(i as u32))
            })
            .ok_or_else(|| "uses an iterator with an unusual `Option`".to_owned())?;
        let some_index = self.adts.variants.get(&some).map(|(_, i)| *i).unwrap_or(1);

        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;

        let receiver = match &iter_ty {
            Ty::Ref(mutable, _) => {
                if !mutable {
                    return Err("calls `next` on an iterator behind a shared reference".to_owned());
                }
                iterator
            }
            Ty::Adt(_, _) => {
                let receiver = self.temp(Ty::Ref(true, Box::new(Ty::Adt(owner, args.clone()))));
                self.assign_as(
                    Place::local(receiver),
                    Rvalue::Ref(true, Place::local(iterator)),
                    StatementKind::TwoPhaseBorrow,
                );
                receiver
            }
            _ => unreachable!("iterator_of validated the iterator type"),
        };
        let result = self.temp(next_ty.clone());
        let call_target = self.new_block();
        self.terminate(Terminator::Call {
            func: next,
            type_args: args,
            args: vec![Operand::Copy(Place::local(receiver))],
            dest: Place::local(result),
            target: Some(call_target),
        });
        self.current = call_target;
        let discr = self.rvalue_temp(
            Ty::Int(IntTy::U32),
            Rvalue::Discriminant(Place::local(result)),
        );
        self.terminate(Terminator::SwitchInt {
            discr,
            targets: vec![(some_index as u128, body_bb)],
            otherwise: exit,
        });
        self.current = body_bb;
        let mut item = Place::local(result);
        item.projection.push(Projection::Downcast(some));
        item.projection.push(Projection::Field {
            name: "0".to_owned(),
            ty: elem.clone(),
        });
        self.bind_pat(pat, item, elem)?;
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    /// `for (a, b) in &mut q`: visits each row; each binding is a reference
    /// to that row's component.
    fn for_query(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        q: Local,
        body: &ast::Block,
    ) -> Result<Operand> {
        let Ty::Query(items) = self.locals[q.index()].ty.clone() else {
            unreachable!("query_of checks the type");
        };
        let names: Vec<Option<&ast::Ident>> = match (&pat.kind, items.len()) {
            (PatKind::Tuple(ps), n) if ps.len() == n && n > 1 => ps
                .iter()
                .map(|p| match &p.kind {
                    PatKind::Ident {
                        name, sub: None, ..
                    } => Ok(Some(name)),
                    PatKind::Wild => Ok(None),
                    _ => Err("uses a nested pattern in a query loop".to_owned()),
                })
                .collect::<Result<_>>()?,
            (
                PatKind::Ident {
                    name, sub: None, ..
                },
                1,
            ) => vec![Some(name)],
            (PatKind::Wild, n) => vec![None; n],
            _ => return Err("uses a pattern that doesn't match the query's items".to_owned()),
        };
        let usize_ty = Ty::Int(IntTy::Usize);
        let len = self.rvalue_temp(usize_ty.clone(), Rvalue::QueryLen(q));
        let i = self.new_local(usize_ty.clone(), None);
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, Operand::Copy(Place::local(i)), len),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body_bb,
        });
        self.current = body_bb;
        for (item, name) in names.iter().enumerate() {
            if let Some(name) = name {
                let local = self.bind(name)?;
                let query_item = Rvalue::QueryItem {
                    query: q,
                    index: Operand::Copy(Place::local(i)),
                    item,
                };
                if oxeon_types::is_entity(&items[item].1, self.res) {
                    // `Entity` items are copied out of the row.
                    let ty = items[item].1.clone();
                    let r = self.temp(Ty::Ref(false, Box::new(ty)));
                    self.assign(Place::local(r), query_item);
                    let mut row = Place::local(r);
                    row.projection.push(Projection::Deref);
                    self.assign_as(
                        Place::local(local),
                        Rvalue::Use(Operand::Copy(row)),
                        StatementKind::Binding,
                    );
                } else {
                    self.assign_as(Place::local(local), query_item, StatementKind::Binding);
                }
            }
        }
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty, 1),
            ),
        );
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    /// `for i in a..b` and `for i in a..=b` over integers.
    fn for_range(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let ExprKind::Range {
            start: Some(start),
            end: Some(end),
            inclusive,
        } = &iter.kind
        else {
            return Err("uses a `for` loop over something other than a range".to_owned());
        };
        // `for i in ..`, or `for _ in ..` (a counter no one reads).
        let name = match &pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } => Some(name),
            PatKind::Wild => None,
            _ => return Err("uses a pattern in a `for` loop".to_owned()),
        };
        let counter_ty = self.ty(start)?;
        let start = self.expr(start)?;
        let end = self.expr(end)?;
        let i = match name {
            Some(name) => self.bind(name)?,
            None => self.temp(counter_ty),
        };
        let ty = self.locals[i.index()].ty.clone();
        if !matches!(ty, Ty::Int(_)) {
            return Err("loops over something other than integers".to_owned());
        }
        self.assign_as(Place::local(i), Rvalue::Use(start), StatementKind::Binding);
        let limit = self.temp(ty.clone());
        self.assign(Place::local(limit), Rvalue::Use(end));
        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let past_end = if *inclusive {
            BinaryOp::Gt
        } else {
            BinaryOp::Ge
        };
        let done = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(
                past_end,
                Operand::Copy(Place::local(i)),
                Operand::Copy(Place::local(limit)),
            ),
        );
        self.terminate(Terminator::SwitchInt {
            discr: done,
            targets: vec![(0, body_bb)],
            otherwise: exit,
        });
        self.current = body_bb;
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
        // An inclusive range stops before stepping past its end, so
        // `0..=u32::MAX` doesn't wrap around forever.
        if *inclusive {
            let at_end = self.rvalue_temp(
                Ty::Bool,
                Rvalue::Binary(
                    BinaryOp::Eq,
                    Operand::Copy(Place::local(i)),
                    Operand::Copy(Place::local(limit)),
                ),
            );
            let step = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: at_end,
                targets: vec![(0, step)],
                otherwise: exit,
            });
            self.current = step;
        }
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(ty, 1),
            ),
        );
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }
}

/// Pattern matching. A pattern is lowered in two passes: [`Builder::test`]
/// emits the checks (branching to a failure block when one fails), then
/// [`Builder::bind_pat`] assigns the variables once the whole pattern has
/// matched. Arms are tried in order.
impl Builder<'_> {
    fn match_expr(
        &mut self,
        scrutinee: &ast::Expr,
        arms: &[ast::MatchArm],
        ty: Ty,
    ) -> Result<Operand> {
        let scrutinee_ty = self.ty(scrutinee)?;
        let place = self.place_or_temp(scrutinee)?;
        let result = has_value(&ty).then(|| self.temp(ty));
        let join = self.new_block();
        for arm in arms {
            let next = self.new_block();
            self.test(&arm.pat, place.clone(), scrutinee_ty.clone(), next)?;
            self.bind_pat(&arm.pat, place.clone(), scrutinee_ty.clone())?;
            if let Some(guard) = &arm.guard {
                let c = self.expr(guard)?;
                let body = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: c,
                    targets: vec![(0, next)],
                    otherwise: body,
                });
                self.current = body;
            }
            let v = self.expr(&arm.body)?;
            if let Some(r) = result {
                self.assign(Place::local(r), Rvalue::Use(v));
            }
            self.goto(join);
            self.current = next;
        }
        // No arm matched: the type checker makes sure that can't happen.
        self.terminate(Terminator::Unreachable);
        self.current = join;
        Ok(result.map_or_else(Operand::unit, |r| Operand::Copy(Place::local(r))))
    }

    fn if_let(
        &mut self,
        pat: &ast::Pat,
        value: &ast::Expr,
        then: &ast::Block,
        else_: Option<&ast::Expr>,
        ty: Ty,
    ) -> Result<Operand> {
        let value_ty = self.ty(value)?;
        let place = self.place_or_temp(value)?;
        let result = has_value(&ty).then(|| self.temp(ty));
        let else_bb = self.new_block();
        let join = self.new_block();
        self.test(pat, place.clone(), value_ty.clone(), else_bb)?;
        self.bind_pat(pat, place, value_ty)?;
        let v = self.block(then)?;
        if let Some(r) = result {
            self.assign(Place::local(r), Rvalue::Use(v));
        }
        self.goto(join);
        self.current = else_bb;
        if let Some(else_) = else_ {
            let v = self.expr(else_)?;
            if let Some(r) = result {
                self.assign(Place::local(r), Rvalue::Use(v));
            }
        }
        self.goto(join);
        self.current = join;
        Ok(result.map_or_else(Operand::unit, |r| Operand::Copy(Place::local(r))))
    }

    fn while_let(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        value: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let header = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let value_ty = self.ty(value)?;
        let place = self.place_or_temp(value)?;
        self.test(pat, place.clone(), value_ty.clone(), exit)?;
        self.bind_pat(pat, place, value_ty)?;
        self.loops.push(LoopScope {
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: header,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    /// Structural patterns look through references: matching `Some(x)`
    /// against a `&Option<T>` matches `*place`.
    fn auto_deref(pat: &ast::Pat, mut place: Place, mut ty: Ty) -> (Place, Ty) {
        if !matches!(
            pat.kind,
            PatKind::Ident { .. } | PatKind::Wild | PatKind::Ref { .. } | PatKind::Rest
        ) {
            while let Ty::Ref(_, inner) = ty {
                place.projection.push(Projection::Deref);
                ty = *inner;
            }
        }
        (place, ty)
    }

    /// The definition a bare name in a pattern refers to when it isn't a new
    /// variable: a unit variant, unit struct or constant.
    fn pattern_name_def(&self, name: &ast::Ident) -> Option<DefId> {
        if def_named(self.res, name).is_some() {
            return None;
        }
        let def = self.res.def_at(name.span.start)?;
        matches!(
            self.res.def(def).kind,
            DefKind::Variant | DefKind::Struct | DefKind::Const
        )
        .then_some(def)
    }

    fn field_place(place: &Place, name: &str, ty: Ty) -> Place {
        let mut p = place.clone();
        p.projection.push(Projection::Field {
            name: name.to_owned(),
            ty,
        });
        p
    }

    /// The struct or variant fields a pattern refers to, and the place they
    /// live in (downcast for variants). Checks the discriminant for variants.
    fn enter(
        &mut self,
        def: DefId,
        place: &Place,
        ty: &Ty,
        fail: BasicBlock,
    ) -> Result<(Place, Vec<(String, Ty)>)> {
        let fields = self
            .adts
            .fields_in(def, type_args(ty))
            .ok_or("matches a type it can't lay out")?;
        let Some(&(_, index)) = self.adts.variants.get(&def) else {
            return Ok((place.clone(), fields));
        };
        let d = self.rvalue_temp(Ty::Int(IntTy::U32), Rvalue::Discriminant(place.clone()));
        let next = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: d,
            targets: vec![(index as u128, next)],
            otherwise: fail,
        });
        self.current = next;
        let mut inner = place.clone();
        inner.projection.push(Projection::Downcast(def));
        Ok((inner, fields))
    }

    /// Element patterns with their field names; `..` skips the middle.
    fn sequence<'p>(
        pats: &'p [ast::Pat],
        fields: &[(String, Ty)],
    ) -> Result<Vec<(&'p ast::Pat, String, Ty)>> {
        let rest = pats.iter().position(|p| matches!(p.kind, PatKind::Rest));
        let mut out = Vec::new();
        for (i, p) in pats.iter().enumerate() {
            if matches!(p.kind, PatKind::Rest) {
                continue;
            }
            let j = match rest {
                Some(r) if i > r => fields.len().checked_sub(pats.len() - i),
                _ => Some(i),
            };
            let (name, ty) = j
                .and_then(|j| fields.get(j))
                .ok_or("uses a pattern with the wrong number of fields")?;
            out.push((p, name.clone(), ty.clone()));
        }
        Ok(out)
    }

    fn tuple_fields(ty: &Ty) -> Vec<(String, Ty)> {
        match ty {
            Ty::Tuple(ts) => ts
                .iter()
                .enumerate()
                .map(|(i, t)| (i.to_string(), t.clone()))
                .collect(),
            Ty::Array(t, n) if *n <= 1 << 16 => {
                (0..*n).map(|i| (i.to_string(), (**t).clone())).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Jumps to `fail` unless the value in `place` matches.
    fn test(&mut self, pat: &ast::Pat, place: Place, ty: Ty, fail: BasicBlock) -> Result<()> {
        // `"text"` against a `&str` (through any references): the same text.
        if let PatKind::Lit(e) = &pat.kind
            && let ExprKind::Lit(lit) = &e.kind
            && lit.kind == LitKind::Str
        {
            let (mut place, mut ty) = (place, ty);
            // Already looked through (by an `|` pattern): back to the `&str`.
            if matches!(ty, Ty::Str) && place.projection.last() == Some(&Projection::Deref) {
                place.projection.pop();
                ty = Ty::Ref(false, Box::new(Ty::Str));
            }
            while let Ty::Ref(_, inner) = ty.clone()
                && matches!(*inner, Ty::Ref(..))
            {
                place.projection.push(Projection::Deref);
                ty = *inner;
            }
            let _ = &ty;
            let text = self.expr(e)?;
            let t = self.temp(Ty::Ref(false, Box::new(Ty::Str)));
            self.assign(Place::local(t), Rvalue::Use(text));
            let same = self.str_call("eq_str", place, Place::local(t), Ty::Bool)?;
            let next = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: same,
                targets: vec![(0, fail)],
                otherwise: next,
            });
            self.current = next;
            return Ok(());
        }
        let (place, ty) = Self::auto_deref(pat, place, ty);
        match &pat.kind {
            PatKind::Wild | PatKind::Rest => Ok(()),
            PatKind::Ident { name, sub, .. } => {
                if let Some(def) = self.pattern_name_def(name) {
                    return self.test_path_def(def, place, ty, fail);
                }
                match sub {
                    Some(sub) => self.test(sub, place, ty, fail),
                    None => Ok(()),
                }
            }
            PatKind::Paren(p) => self.test(p, place, ty, fail),
            PatKind::Ref { pat, .. } => {
                let inner = match ty {
                    Ty::Ref(_, t) => *t,
                    _ => return Err("uses a `&` pattern on a value".to_owned()),
                };
                let mut p = place;
                p.projection.push(Projection::Deref);
                self.test(pat, p, inner, fail)
            }
            PatKind::Lit(e) => {
                let v = self.expr(e)?;
                self.test_compare(BinaryOp::Eq, place, v, fail)
            }
            PatKind::Range {
                start,
                end,
                inclusive,
            } => {
                if let Some(start) = start {
                    let v = self.expr(start)?;
                    self.test_compare(BinaryOp::Ge, place.clone(), v, fail)?;
                }
                if let Some(end) = end {
                    let v = self.expr(end)?;
                    let op = if *inclusive {
                        BinaryOp::Le
                    } else {
                        BinaryOp::Lt
                    };
                    self.test_compare(op, place, v, fail)?;
                }
                Ok(())
            }
            PatKind::Path(path) => {
                let def = self
                    .path_def(path)
                    .ok_or("matches a name that isn't defined in this file")?;
                self.test_path_def(def, place, ty, fail)
            }
            PatKind::TupleStruct { path, elems } => {
                let def = self
                    .path_def(path)
                    .ok_or("matches a variant that isn't defined in this file")?;
                let (inner, fields) = self.enter(def, &place, &ty, fail)?;
                for (p, name, fty) in Self::sequence(elems, &fields)? {
                    self.test(p, Self::field_place(&inner, &name, fty.clone()), fty, fail)?;
                }
                Ok(())
            }
            PatKind::Struct { path, fields, .. } => {
                let def = self
                    .path_def(path)
                    .ok_or("matches a struct that isn't defined in this file")?;
                let (inner, decl) = self.enter(def, &place, &ty, fail)?;
                for f in fields {
                    let Some(p) = &f.pat else { continue };
                    let fty = decl
                        .iter()
                        .find(|(n, _)| *n == f.name.name)
                        .map(|(_, t)| t.clone())
                        .ok_or("matches an unknown field")?;
                    self.test(
                        p,
                        Self::field_place(&inner, &f.name.name, fty.clone()),
                        fty,
                        fail,
                    )?;
                }
                Ok(())
            }
            PatKind::Tuple(ps) => {
                let fields = Self::tuple_fields(&ty);
                for (p, name, fty) in Self::sequence(ps, &fields)? {
                    self.test(p, Self::field_place(&place, &name, fty.clone()), fty, fail)?;
                }
                Ok(())
            }
            PatKind::Or(alts) => {
                let matched = self.new_block();
                for (i, alt) in alts.iter().enumerate() {
                    let next = if i + 1 == alts.len() {
                        fail
                    } else {
                        self.new_block()
                    };
                    self.test(alt, place.clone(), ty.clone(), next)?;
                    self.goto(matched);
                    self.current = next;
                }
                self.current = matched;
                Ok(())
            }
            // `[a, b, ..]` on an array: by position, as a tuple.
            PatKind::Slice(ps) if matches!(ty, Ty::Array(..)) => {
                if ps.iter().any(Self::is_rest_binding) {
                    return Err("binds the middle of an array (`rest @ ..`)".to_owned());
                }
                let fields = Self::tuple_fields(&ty);
                for (p, name, fty) in Self::sequence(ps, &fields)? {
                    self.test(p, Self::field_place(&place, &name, fty.clone()), fty, fail)?;
                }
                Ok(())
            }
            // `[a, .., z]` on a slice: its length, then the elements.
            PatKind::Slice(ps) if matches!(ty, Ty::Slice(_)) => {
                let Ty::Slice(elem) = ty.clone() else {
                    unreachable!()
                };
                let fat = Self::fat_place(&place)?;
                let usize_ty = Ty::Int(IntTy::Usize);
                let len = Operand::Copy(Self::field_place(&fat, "len", usize_ty.clone()));
                let rest = ps
                    .iter()
                    .any(|p| matches!(p.kind, PatKind::Rest) || Self::is_rest_binding(p));
                let fixed = ps.len() - usize::from(rest);
                let op = if rest { BinaryOp::Ge } else { BinaryOp::Eq };
                let ok = self.rvalue_temp(
                    Ty::Bool,
                    Rvalue::Binary(op, len, Self::int_const(usize_ty, fixed as u128)),
                );
                let next = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: ok,
                    targets: vec![(0, fail)],
                    otherwise: next,
                });
                self.current = next;
                let (elems, _) = self.slice_pattern_places(ps, &fat, &elem)?;
                for (p, place) in elems {
                    self.test(p, place, (*elem).clone(), fail)?;
                }
                Ok(())
            }
            PatKind::Slice(_) => Err("uses a slice pattern".to_owned()),
            PatKind::MacroCall(_) => Err("uses a macro in a pattern".to_owned()),
        }
    }

    /// A unit variant, unit struct or constant used as a pattern.
    fn test_path_def(
        &mut self,
        def: DefId,
        mut place: Place,
        mut ty: Ty,
        fail: BasicBlock,
    ) -> Result<()> {
        // A bare name (`None`) skipped auto-deref, which only structural
        // patterns get; a unit variant or constant still matches through
        // references.
        while let Ty::Ref(_, inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        match self.res.def(def).kind {
            DefKind::Variant | DefKind::Struct => self.enter(def, &place, &ty, fail).map(|_| ()),
            DefKind::Const | DefKind::AssocConst => {
                let path_value = *self
                    .consts
                    .get(&def)
                    .ok_or("matches a constant without a value")?;
                let v = self.expr(path_value)?;
                self.test_compare(BinaryOp::Eq, place, v, fail)
            }
            _ => Err(format!("matches `{}`", self.res.def(def).name)),
        }
    }

    /// Continues only when `place op value` holds.
    fn test_compare(
        &mut self,
        op: BinaryOp,
        place: Place,
        value: Operand,
        fail: BasicBlock,
    ) -> Result<()> {
        let c = self.rvalue_temp(Ty::Bool, Rvalue::Binary(op, Operand::Copy(place), value));
        let next = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: c,
            targets: vec![(0, fail)],
            otherwise: next,
        });
        self.current = next;
        Ok(())
    }

    /// Assigns the pattern's variables (after [`Builder::test`] succeeded).
    fn bind_pat(&mut self, pat: &ast::Pat, place: Place, ty: Ty) -> Result<()> {
        let (place, ty) = Self::auto_deref(pat, place, ty);
        match &pat.kind {
            PatKind::Ident { name, sub, .. } => {
                if self.pattern_name_def(name).is_some() {
                    return Ok(());
                }
                let def = def_named(self.res, name).ok_or("has an unresolved variable")?;
                self.bind_def(def, name.name.clone(), place.clone(), &ty)?;
                match sub {
                    Some(sub) => self.bind_pat(sub, place, ty),
                    None => Ok(()),
                }
            }
            PatKind::Paren(p) => self.bind_pat(p, place, ty),
            PatKind::Ref { pat, .. } => {
                let Ty::Ref(_, inner) = ty else {
                    return Err("uses a `&` pattern on a value".to_owned());
                };
                let mut p = place;
                p.projection.push(Projection::Deref);
                self.bind_pat(pat, p, *inner)
            }
            PatKind::TupleStruct { path, elems } => {
                let def = self.path_def(path).ok_or("matches an unknown variant")?;
                let (inner, fields) = self.downcast_place(def, &place, &ty)?;
                for (p, name, fty) in Self::sequence(elems, &fields)? {
                    self.bind_pat(p, Self::field_place(&inner, &name, fty.clone()), fty)?;
                }
                Ok(())
            }
            PatKind::Struct { path, fields, .. } => {
                let def = self.path_def(path).ok_or("matches an unknown struct")?;
                let (inner, decl) = self.downcast_place(def, &place, &ty)?;
                for f in fields {
                    let fty = decl
                        .iter()
                        .find(|(n, _)| *n == f.name.name)
                        .map(|(_, t)| t.clone())
                        .ok_or("matches an unknown field")?;
                    let fplace = Self::field_place(&inner, &f.name.name, fty.clone());
                    match &f.pat {
                        Some(p) => self.bind_pat(p, fplace, fty)?,
                        None => {
                            // Shorthand `Point { x }` binds `x`.
                            let def = self
                                .res
                                .defs
                                .iter()
                                .position(|d| d.shorthand && d.name_span == f.name.span)
                                .map(|i| DefId(i as u32))
                                .ok_or("has an unresolved shorthand field")?;
                            self.bind_def(def, f.name.name.clone(), fplace, &fty)?;
                        }
                    }
                }
                Ok(())
            }
            PatKind::Tuple(ps) => {
                let fields = Self::tuple_fields(&ty);
                for (p, name, fty) in Self::sequence(ps, &fields)? {
                    self.bind_pat(p, Self::field_place(&place, &name, fty.clone()), fty)?;
                }
                Ok(())
            }
            PatKind::Slice(ps) if matches!(ty, Ty::Array(..)) => {
                if ps.iter().any(Self::is_rest_binding) {
                    return Err("binds the middle of an array (`rest @ ..`)".to_owned());
                }
                let fields = Self::tuple_fields(&ty);
                for (p, name, fty) in Self::sequence(ps, &fields)? {
                    self.bind_pat(p, Self::field_place(&place, &name, fty.clone()), fty)?;
                }
                Ok(())
            }
            PatKind::Slice(ps) if matches!(ty, Ty::Slice(_)) => {
                let Ty::Slice(elem) = ty.clone() else {
                    unreachable!()
                };
                let fat = Self::fat_place(&place)?;
                let (elems, rest) = self.slice_pattern_places(ps, &fat, &elem)?;
                for (p, place) in elems {
                    self.bind_pat(p, place, (*elem).clone())?;
                }
                if let Some((p, place)) = rest {
                    self.bind_pat(p, place, Ty::Ref(false, Box::new(Ty::Slice(elem))))?;
                }
                Ok(())
            }
            PatKind::Or(alts) => {
                if alts.iter().any(|a| self.binds_variables(a)) {
                    return Err("binds variables in an `|` pattern".to_owned());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Whether a pattern declares variables.
    fn binds_variables(&self, pat: &ast::Pat) -> bool {
        match &pat.kind {
            PatKind::Ident { name, sub, .. } => {
                self.pattern_name_def(name).is_none()
                    || sub.as_ref().is_some_and(|s| self.binds_variables(s))
            }
            PatKind::Paren(p) | PatKind::Ref { pat: p, .. } => self.binds_variables(p),
            PatKind::TupleStruct { elems, .. } | PatKind::Tuple(elems) | PatKind::Slice(elems) => {
                elems.iter().any(|p| self.binds_variables(p))
            }
            PatKind::Struct { fields, .. } => fields
                .iter()
                .any(|f| f.pat.as_ref().is_none_or(|p| self.binds_variables(p))),
            PatKind::Or(alts) => alts.iter().any(|p| self.binds_variables(p)),
            _ => false,
        }
    }

    /// The place of a struct's or variant's fields (without checking the
    /// discriminant again).
    fn downcast_place(
        &self,
        def: DefId,
        place: &Place,
        ty: &Ty,
    ) -> Result<(Place, Vec<(String, Ty)>)> {
        let fields = self
            .adts
            .fields_in(def, type_args(ty))
            .ok_or("matches a type it can't lay out")?;
        let mut inner = place.clone();
        if self.adts.variants.contains_key(&def) {
            inner.projection.push(Projection::Downcast(def));
        }
        Ok((inner, fields))
    }

    /// Declares the pattern variable `def` and fills it from `place`: a copy,
    /// or a reference when the variable binds by reference.
    fn bind_def(&mut self, def: DefId, name: String, place: Place, place_ty: &Ty) -> Result<()> {
        let ty = self.binding_ty(def)?;
        let _ = name;
        let local = self.new_var(ty.clone(), def);
        self.vars.insert(def, local);
        let rvalue = match &ty {
            t if t == place_ty => Rvalue::Use(Operand::Copy(place)),
            Ty::Ref(m, inner) if inner.as_ref() == place_ty => Rvalue::Ref(*m, place),
            _ => return Err("binds a pattern variable of a type it can't handle".to_owned()),
        };
        self.assign_as(Place::local(local), rvalue, StatementKind::Binding);
        Ok(())
    }
}

/// The type arguments of a struct or enum type (none for others).
fn type_args(ty: &Ty) -> &[Ty] {
    match ty {
        Ty::Adt(_, args) => args,
        _ => &[],
    }
}

/// `i32::MIN`, `u8::MAX` and the other integer limits.
fn int_limit(path: &ast::Path) -> Option<Constant> {
    let [ty, name] = path.segments.as_slice() else {
        return None;
    };
    let int = IntTy::from_name(&ty.ident.name)?;
    let bits: u32 = match int {
        IntTy::I8 | IntTy::U8 => 8,
        IntTy::I16 | IntTy::U16 => 16,
        IntTy::I32 | IntTy::U32 | IntTy::Isize | IntTy::Usize => 32,
        IntTy::I64 | IntTy::U64 => 64,
        IntTy::I128 | IntTy::U128 => 128,
    };
    let signed = matches!(
        int,
        IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64 | IntTy::I128 | IntTy::Isize
    );
    // Two's complement bit patterns, truncated to the type's width by codegen.
    let value = match (name.ident.name.as_str(), signed) {
        ("MAX", false) => u128::MAX >> (128 - bits),
        ("MAX", true) => u128::MAX >> (128 - bits + 1),
        ("MIN", false) => 0,
        ("MIN", true) => 1u128 << (bits - 1) | !(u128::MAX >> (128 - bits)),
        _ => return None,
    };
    Some(Constant {
        ty: Ty::Int(int),
        value: ConstValue::Int(value),
    })
}

pub use oxeon_syntax::lit::{parse_int, unescape_char};

/// A log message being built: its pieces, and the scalars that fill them.
#[derive(Default)]
struct LogArgs {
    pieces: Vec<format::Piece>,
    operands: Vec<Operand>,
    kinds: Vec<format::ArgKind>,
}

impl LogArgs {
    fn text(&mut self, t: &str) {
        if t.is_empty() {
            return;
        }
        match self.pieces.last_mut() {
            Some(format::Piece::Text(last)) => last.push_str(t),
            _ => self.pieces.push(format::Piece::Text(t.to_owned())),
        }
    }
}

/// The type behind any references.
fn strip_refs(ty: &Ty) -> &Ty {
    match ty {
        Ty::Ref(_, inner) => strip_refs(inner),
        t => t,
    }
}
