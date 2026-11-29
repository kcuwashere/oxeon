//! Lowering a type-checked function body to MIR.
//!
//! Expressions are lowered to [`Operand`]s, creating temporaries as needed.
//! Control-flow expressions (`if`, `loop`, `&&`, ...) write their value into
//! a temporary from each branch. After a terminator that never falls
//! through (`return`, `break`, ...), lowering continues in a fresh block
//! with no predecessors; code generation skips such unreachable blocks.

use std::collections::{HashMap, HashSet};

use oxeon_syntax::ast::{self, BinaryOp, ExprKind, LitKind, PatKind, StmtKind, UnaryOp};
use oxeon_types::{DefId, DefKind, IntTy, Resolution, Ty, TypeckResults};

use crate::{
    BasicBlock, BlockData, Body, ConstValue, Constant, Local, LocalDecl, Operand, Place,
    Projection, Rvalue, Statement, Terminator,
};

type Result<T> = std::result::Result<T, String>;

/// Lowers a function body. `params` are the parameters in order (including
/// `self`) with their types, and `ret` is the return type. `consts` holds
/// the values of the file's constants, which are inlined where used.
pub fn build(
    body: &ast::Block,
    params: &[(DefId, Ty)],
    ret: Ty,
    res: &Resolution,
    types: &TypeckResults,
    consts: &HashMap<DefId, &ast::Expr>,
) -> Result<Body> {
    let mut b = Builder {
        res,
        types,
        consts,
        locals: vec![LocalDecl {
            ty: ret.clone(),
            name: None,
        }],
        blocks: vec![PartialBlock::default()],
        current: BasicBlock::ENTRY,
        vars: HashMap::new(),
        loops: Vec::new(),
        inlining: HashSet::new(),
    };
    for (def, ty) in params {
        let local = b.new_local(ty.clone(), Some(res.def(*def).name.clone()));
        b.vars.insert(*def, local);
    }
    let value = b.block(body)?;
    if has_value(&ret) {
        b.assign(Place::local(Local::RETURN), Rvalue::Use(value));
    }
    b.terminate(Terminator::Return);
    Ok(Body {
        locals: b.locals,
        arg_count: params.len(),
        blocks: b
            .blocks
            .into_iter()
            .map(|p| BlockData {
                statements: p.statements,
                terminator: p.terminator.unwrap_or(Terminator::Unreachable),
            })
            .collect(),
    })
}

/// Lowers a function item: finds its parameters (including `self`) and
/// return type, then calls [`build`].
pub fn build_fn(
    f: &ast::FnItem,
    res: &Resolution,
    types: &TypeckResults,
    consts: &HashMap<DefId, &ast::Expr>,
) -> Result<Body> {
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
    let ret = f.sig.ret.as_ref().map_or(Ty::Unit, written_type);
    build(body, &params, ret, res, types, consts)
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

/// A written primitive type (`u32`, `bool`, `()`, ...); [`Ty::Unknown`]
/// for anything else.
pub fn written_type(ty: &ast::Ty) -> Ty {
    use oxeon_types::FloatTy;
    match &ty.kind {
        ast::TyKind::Tuple(ts) if ts.is_empty() => Ty::Unit,
        ast::TyKind::Never => Ty::Never,
        ast::TyKind::Path(p) if p.segments.len() == 1 && p.segments[0].args.is_none() => {
            match p.segments[0].ident.name.as_str() {
                "i8" => Ty::Int(IntTy::I8),
                "i16" => Ty::Int(IntTy::I16),
                "i32" => Ty::Int(IntTy::I32),
                "i64" => Ty::Int(IntTy::I64),
                "i128" => Ty::Int(IntTy::I128),
                "isize" => Ty::Int(IntTy::Isize),
                "u8" => Ty::Int(IntTy::U8),
                "u16" => Ty::Int(IntTy::U16),
                "u32" => Ty::Int(IntTy::U32),
                "u64" => Ty::Int(IntTy::U64),
                "u128" => Ty::Int(IntTy::U128),
                "usize" => Ty::Int(IntTy::Usize),
                "f32" => Ty::Float(FloatTy::F32),
                "f64" => Ty::Float(FloatTy::F64),
                "bool" => Ty::Bool,
                "char" => Ty::Char,
                _ => Ty::Unknown,
            }
        }
        _ => Ty::Unknown,
    }
}

/// The values of the constants in `items` (and in inline modules).
pub fn collect_consts<'a>(
    items: &'a [ast::Item],
    res: &Resolution,
) -> HashMap<DefId, &'a ast::Expr> {
    let mut out = HashMap::new();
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
            _ => {}
        }
    }
    out
}

/// The definition whose name is `ident` (at that position).
pub fn def_named(res: &Resolution, ident: &ast::Ident) -> Option<DefId> {
    res.defs
        .iter()
        .position(|d| d.name_span == ident.span && d.name == ident.name)
        .map(|i| DefId(i as u32))
}

/// Whether values of the type exist at runtime (`()` and `!` don't).
pub fn has_value(ty: &Ty) -> bool {
    !matches!(ty, Ty::Unit | Ty::Never)
}

#[derive(Default)]
struct PartialBlock {
    statements: Vec<Statement>,
    terminator: Option<Terminator>,
}

struct LoopScope {
    label: Option<String>,
    break_to: BasicBlock,
    continue_to: BasicBlock,
    /// Where `break value` stores the value.
    result: Option<Local>,
}

struct Builder<'a> {
    res: &'a Resolution,
    types: &'a TypeckResults,
    consts: &'a HashMap<DefId, &'a ast::Expr>,
    locals: Vec<LocalDecl>,
    blocks: Vec<PartialBlock>,
    current: BasicBlock,
    vars: HashMap<DefId, Local>,
    loops: Vec<LoopScope>,
    /// Constants being inlined, to stop runaway recursion.
    inlining: HashSet<DefId>,
}

impl Builder<'_> {
    // ---- Building blocks -------------------------------------------------------

    fn new_local(&mut self, ty: Ty, name: Option<String>) -> Local {
        self.locals.push(LocalDecl { ty, name });
        Local(self.locals.len() as u32 - 1)
    }

    fn temp(&mut self, ty: Ty) -> Local {
        self.new_local(ty, None)
    }

    fn new_block(&mut self) -> BasicBlock {
        self.blocks.push(PartialBlock::default());
        BasicBlock(self.blocks.len() as u32 - 1)
    }

    fn assign(&mut self, place: Place, rvalue: Rvalue) {
        let block = &mut self.blocks[self.current.index()];
        if block.terminator.is_none() {
            block.statements.push(Statement::Assign(place, rvalue));
        }
    }

    /// Ends the current block. Code after it (if any) goes into a new block
    /// that nothing jumps to.
    fn terminate(&mut self, t: Terminator) {
        let block = &mut self.blocks[self.current.index()];
        if block.terminator.is_none() {
            block.terminator = Some(t);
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
            .cloned()
            .ok_or_else(|| "has an expression without a type".to_owned())
    }

    fn binding_ty(&self, def: DefId) -> Result<Ty> {
        self.types
            .binding_types
            .get(&def)
            .cloned()
            .ok_or_else(|| "has an untyped variable".to_owned())
    }

    /// The definition a path refers to, if it's defined in this file.
    fn path_def(&self, path: &ast::Path) -> Option<DefId> {
        let last = path.segments.last()?;
        let def = self.res.def_at(last.ident.span.start)?;
        self.res
            .references
            .iter()
            .any(|r| r.span.start == last.ident.span.start && r.def == def)
            .then_some(def)
    }

    /// Declares a variable bound by a simple pattern.
    fn bind(&mut self, name: &ast::Ident) -> Result<Local> {
        let def = def_named(self.res, name).ok_or("has an unresolved variable")?;
        let ty = self.binding_ty(def)?;
        let local = self.new_local(ty, Some(name.name.clone()));
        self.vars.insert(def, local);
        Ok(local)
    }

    // ---- Blocks and statements ---------------------------------------------------

    /// Lowers the block's statements and returns its value.
    fn block(&mut self, b: &ast::Block) -> Result<Operand> {
        let tail = b.tail().map(|e| e.span);
        let mut value = Operand::unit();
        for stmt in &b.stmts {
            match &stmt.kind {
                StmtKind::Let(l) => self.let_stmt(l)?,
                StmtKind::Expr { expr, .. } if Some(expr.span) == tail => {
                    value = self.expr(expr)?;
                }
                StmtKind::Expr { expr, .. } => {
                    self.expr(expr)?;
                }
                StmtKind::Item(_) | StmtKind::Empty => {}
            }
        }
        Ok(value)
    }

    fn let_stmt(&mut self, l: &ast::LetStmt) -> Result<()> {
        if l.else_block.is_some() {
            return Err("uses `let ... else`".to_owned());
        }
        match &l.pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } => {
                // The initializer can't see the new variable, so lower it first.
                let init = match &l.init {
                    Some(init) => Some(self.expr(init)?),
                    None => None,
                };
                let local = self.bind(name)?;
                if let Some(init) = init {
                    self.assign(Place::local(local), Rvalue::Use(init));
                }
                Ok(())
            }
            PatKind::Wild => {
                if let Some(init) = &l.init {
                    self.expr(init)?;
                }
                Ok(())
            }
            _ => Err("uses a `let` pattern".to_owned()),
        }
    }

    // ---- Expressions -------------------------------------------------------------

    fn expr(&mut self, e: &ast::Expr) -> Result<Operand> {
        let ty = self.ty(e)?;
        match &e.kind {
            ExprKind::Lit(lit) => self.lit(lit, ty),
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Path(path) => self.path(path),
            ExprKind::Unary {
                op: UnaryOp::Deref, ..
            }
            | ExprKind::Field { .. } => Ok(Operand::Copy(self.place(e)?)),
            ExprKind::Unary { op, expr } => {
                let v = self.expr(expr)?;
                Ok(self.rvalue_temp(ty, Rvalue::Unary(*op, v)))
            }
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinaryOp::And | BinaryOp::Or => self.short_circuit(*op, lhs, rhs),
                _ => {
                    let a = self.expr(lhs)?;
                    let b = self.expr(rhs)?;
                    Ok(self.rvalue_temp(ty, Rvalue::Binary(*op, a, b)))
                }
            },
            ExprKind::Assign { lhs, rhs } => {
                let v = self.expr(rhs)?;
                let place = self.place(lhs)?;
                self.assign(place, Rvalue::Use(v));
                Ok(Operand::unit())
            }
            ExprKind::AssignOp { op, lhs, rhs } => {
                let v = self.expr(rhs)?;
                let place = self.place(lhs)?;
                let place_ty = self.ty(lhs)?;
                let combined = self.rvalue_temp(
                    place_ty,
                    Rvalue::Binary(*op, Operand::Copy(place.clone()), v),
                );
                self.assign(place, Rvalue::Use(combined));
                Ok(Operand::unit())
            }
            ExprKind::Cast { expr, .. } => {
                let v = self.expr(expr)?;
                Ok(self.rvalue_temp(ty.clone(), Rvalue::Cast(v, ty)))
            }
            ExprKind::Call { func, args } => {
                let ExprKind::Path(path) = &func.kind else {
                    return Err("calls something that isn't a function name".to_owned());
                };
                let def = self
                    .path_def(path)
                    .ok_or("calls a function that isn't defined in this file")?;
                let args = args
                    .iter()
                    .map(|a| self.expr(a))
                    .collect::<Result<Vec<_>>>()?;
                Ok(self.call(def, args, ty))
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
                // Methods take `&self` / `&mut self`; the receiver must
                // already be a reference.
                if !matches!(self.ty(receiver)?, Ty::Ref(..)) {
                    return Err("calls a method on a struct value".to_owned());
                }
                let mut operands = vec![self.expr(receiver)?];
                for a in args {
                    operands.push(self.expr(a)?);
                }
                Ok(self.call(def, operands, ty))
            }
            ExprKind::Block { label: None, block }
            | ExprKind::Unsafe(block)
            | ExprKind::Const(block) => self.block(block),
            ExprKind::If { cond, then, else_ } => {
                if matches!(cond.kind, ExprKind::Let { .. }) {
                    return Err("uses `if let`".to_owned());
                }
                self.if_expr(cond, then, else_.as_deref(), ty)
            }
            ExprKind::While { label, cond, body } => {
                if matches!(cond.kind, ExprKind::Let { .. }) {
                    return Err("uses `while let`".to_owned());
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
                self.goto(target);
                self.unreachable_continuation();
                Ok(Operand::unit())
            }
            ExprKind::Continue { label } => {
                let frame = self.frame(label.as_ref())?;
                let target = self.loops[frame].continue_to;
                self.goto(target);
                self.unreachable_continuation();
                Ok(Operand::unit())
            }
            ExprKind::Return(value) => {
                if let Some(v) = value {
                    let v = self.expr(v)?;
                    if has_value(&self.locals[0].ty) {
                        self.assign(Place::local(Local::RETURN), Rvalue::Use(v));
                    }
                }
                self.terminate(Terminator::Return);
                self.unreachable_continuation();
                Ok(Operand::unit())
            }
            ExprKind::Block { label: Some(_), .. } => Err("uses a labeled block".to_owned()),
            ExprKind::Struct { .. } => Err("builds a struct".to_owned()),
            ExprKind::Index { .. } => Err("indexes an array or slice".to_owned()),
            ExprKind::Ref { .. } => Err("takes a reference".to_owned()),
            ExprKind::Match { .. } => Err("uses `match`".to_owned()),
            ExprKind::Closure(_) => Err("uses a closure".to_owned()),
            ExprKind::MacroCall(m) => Err(format!(
                "calls the macro `{}!`",
                m.path.segments.last().map_or("", |s| s.ident.name.as_str())
            )),
            ExprKind::Tuple(_) | ExprKind::Array(_) | ExprKind::ArrayRepeat { .. } => {
                Err("builds a tuple or array".to_owned())
            }
            ExprKind::Range { .. } => Err("uses a range outside a `for` loop".to_owned()),
            ExprKind::Let { .. } => Err("uses `let` in a condition".to_owned()),
            ExprKind::Try(_) => Err("uses `?`".to_owned()),
            ExprKind::Await(_) | ExprKind::Async { .. } => Err("uses `async`".to_owned()),
        }
    }

    fn call(&mut self, func: DefId, args: Vec<Operand>, ty: Ty) -> Operand {
        let never = ty == Ty::Never;
        let dest = self.temp(ty);
        let target = (!never).then(|| self.new_block());
        self.terminate(Terminator::Call {
            func,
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

    fn path(&mut self, path: &ast::Path) -> Result<Operand> {
        let def = self
            .path_def(path)
            .ok_or("uses a name from outside this file")?;
        match self.res.def(def).kind {
            DefKind::Local | DefKind::Param => {
                let local = *self
                    .vars
                    .get(&def)
                    .ok_or("uses a variable it can't store")?;
                Ok(Operand::Copy(Place::local(local)))
            }
            DefKind::Const => {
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
            _ => Err(format!("uses `{}` as a value", self.res.def(def).name)),
        }
    }

    /// The place an expression denotes: a variable, `(*p).field`, `*p`.
    fn place(&mut self, e: &ast::Expr) -> Result<Place> {
        match &e.kind {
            ExprKind::Paren(inner) => self.place(inner),
            ExprKind::Path(path) => {
                if let Some(def) = self.path_def(path)
                    && let Some(&local) = self.vars.get(&def)
                {
                    return Ok(Place::local(local));
                }
                Err("assigns to something other than a variable".to_owned())
            }
            ExprKind::Field { expr, name } => {
                let mut place = self.place_or_temp(expr)?;
                // Auto-deref: `p.x` on a `&P` is `(*p).x`.
                let mut base = self.ty(expr)?;
                while let Ty::Ref(_, inner) = base {
                    place.projection.push(Projection::Deref);
                    base = *inner;
                }
                place.projection.push(Projection::Field {
                    name: name.name.clone(),
                    ty: self.ty(e)?,
                });
                Ok(place)
            }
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
                .is_some_and(|d| self.vars.contains_key(&d)),
            ExprKind::Paren(inner) => return self.place_or_temp(inner),
            ExprKind::Field { .. }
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
            } if args.is_empty() && matches!(method.name.as_str(), "iter" | "iter_mut") => receiver,
            ExprKind::Paren(inner) => return self.query_of(inner),
            _ => return None,
        };
        let ExprKind::Path(p) = &path.kind else {
            return None;
        };
        let local = *self.vars.get(&self.path_def(p)?)?;
        matches!(self.locals[local.index()].ty, Ty::Query(_)).then_some(local)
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
                self.assign(
                    Place::local(local),
                    Rvalue::QueryItem {
                        query: q,
                        index: Operand::Copy(Place::local(i)),
                        item,
                    },
                );
            }
        }
        self.loops.push(LoopScope {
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
        let PatKind::Ident {
            name, sub: None, ..
        } = &pat.kind
        else {
            return Err("uses a pattern in a `for` loop".to_owned());
        };
        let start = self.expr(start)?;
        let end = self.expr(end)?;
        let i = self.bind(name)?;
        let ty = self.locals[i.index()].ty.clone();
        if !matches!(ty, Ty::Int(_)) {
            return Err("loops over something other than integers".to_owned());
        }
        self.assign(Place::local(i), Rvalue::Use(start));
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

/// Parses an integer literal: underscores, `0x`/`0o`/`0b` prefixes and a
/// type suffix are allowed.
pub fn parse_int(text: &str) -> Option<u128> {
    let text = text.replace('_', "");
    let (digits, radix) = match text.get(..2) {
        Some("0x") => (&text[2..], 16),
        Some("0o") => (&text[2..], 8),
        Some("0b") => (&text[2..], 2),
        _ => (&text[..], 10),
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    u128::from_str_radix(&digits[..end], radix).ok()
}

/// The value of a character literal like `'a'`, `'\n'` or `'\u{1F600}'`.
pub fn unescape_char(text: &str) -> Option<char> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    let mut chars = inner.chars();
    match chars.next()? {
        '\\' => match chars.next()? {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            '0' => Some('\0'),
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '"' => Some('"'),
            'x' => u32::from_str_radix(chars.as_str(), 16)
                .ok()
                .and_then(char::from_u32),
            'u' => {
                let hex = chars.as_str().strip_prefix('{')?.strip_suffix('}')?;
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            }
            _ => None,
        },
        c => Some(c),
    }
}
