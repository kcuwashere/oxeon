//! Blocks, statements and expressions.

use super::*;

impl Builder<'_> {
    /// Lowers the block's statements and returns its value.
    pub(super) fn block(&mut self, b: &ast::Block) -> Result<Operand> {
        let tail = b.tail().map(|e| e.span);
        let mut value = Operand::unit();
        self.push_scope();
        for stmt in &b.stmts {
            // Statements made for it (like a `let` binding reading its
            // value) point at it.
            let saved = std::mem::replace(&mut self.span, stmt.span);
            // An expression statement's temporaries are dropped at its end;
            // a `let`'s live to the end of the block (as Rust extends those
            // a reference in it holds).
            let own_scope = !matches!(stmt.kind, StmtKind::Let(_));
            if own_scope {
                self.push_scope();
            }
            let first = (self.locals.len(), self.current.index());
            let r = self.stmt(stmt, tail, &mut value);
            if own_scope {
                let (v, escaped) = self.escape(std::mem::replace(&mut value, Operand::unit()));
                value = v;
                // Its temporaries can't be borrowed after it (E0716:
                // `r = &Vec::new();`, `r = &s.len();`). Not the block's tail:
                // its temporaries live as long as the enclosing statement's,
                // or longer (`let r = { &f() };`).
                let is_tail =
                    matches!(&stmt.kind, StmtKind::Expr { expr, .. } if Some(expr.span) == tail);
                if !is_tail {
                    let mut temps = self.drop_scopes.last().cloned().unwrap_or_default();
                    temps.extend(self.computed_temps(first, &value));
                    if let Some(live) = self.live_scopes.last_mut() {
                        live.extend(temps);
                    }
                }
                self.pop_scope();
                self.adopt(escaped);
            }
            self.span = saved;
            r?;
        }
        let (value, escaped) = self.escape(value);
        // The value is read before the block's variables end (`doubled[1]`,
        // `*v.iter().max().unwrap()`), as Rust computes it first.
        let value = match value {
            // A variable nothing drops is the same after the `}` (and may
            // be large: `let mut a = [0; N]; ..; a`), so it's read there.
            Operand::Copy(place)
                if place.projection.is_empty()
                    && !self
                        .drop_cx()
                        .needs_drop(&self.locals[place.local.index()].ty, true) =>
            {
                Operand::Copy(place)
            }
            Operand::Copy(place)
                if escaped.is_none()
                    && (!place.projection.is_empty()
                        || self
                            .live_scopes
                            .last()
                            .is_some_and(|s| s.contains(&place.local))) =>
            {
                let ty = crate::place_ty_in(&self.locals, &place);
                let t = self.new_local_unscoped(ty, None);
                self.assign(Place::local(t), Rvalue::Use(Operand::Copy(place)));
                Operand::Copy(Place::local(t))
            }
            v => v,
        };
        // The block's own variables end at its `}`.
        let saved = std::mem::replace(
            &mut self.span,
            Span::new(b.span.end.saturating_sub(1), b.span.end),
        );
        self.pop_scope();
        self.span = saved;
        self.adopt(escaped);
        Ok(value)
    }

    /// The temporaries made since `first` (locals, block) that hold a call's
    /// result, or a copy of one, and that nothing drops: they end with the
    /// statement too, as do those a `&mut` borrows (`v.push(&mut 0)`).
    /// (Not a promoted constant's: `&5` borrows no temporary.)
    fn computed_temps(&self, first: (usize, usize), value: &Operand) -> Vec<Local> {
        let (locals, block) = first;
        let ours = |l: Local| {
            l.index() >= locals
                && self.locals[l.index()].name.is_none()
                && !matches!(value, Operand::Copy(p) if p.local == l)
                && !self.drop_scopes.iter().flatten().any(|d| *d == l)
        };
        let blocks = &self.blocks[block.min(self.blocks.len())..];
        let mut out: Vec<Local> = blocks
            .iter()
            .filter_map(|b| match b.terminator.as_ref()? {
                Terminator::Call { dest, .. }
                | Terminator::CallClosure { dest, .. }
                | Terminator::CallDyn { dest, .. }
                | Terminator::CallPointer { dest, .. }
                    if dest.projection.is_empty() && ours(dest.local) =>
                {
                    Some(dest.local)
                }
                _ => None,
            })
            .collect();
        out.extend(self.mut_ref_temps.iter().copied().filter(|&l| ours(l)));
        for b in blocks {
            for Statement::Assign(dest, rvalue) in &b.statements {
                if let Rvalue::Use(Operand::Copy(from)) = rvalue
                    && dest.projection.is_empty()
                    && from.projection.is_empty()
                    && out.contains(&from.local)
                    && ours(dest.local)
                    && !out.contains(&dest.local)
                {
                    out.push(dest.local);
                }
            }
        }
        out
    }

    pub(super) fn stmt(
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

    /// A `let`: its initializer's temporaries are dropped at the
    /// statement's end, but those Rust extends, which are dropped with the
    /// variable ([`Builder::extend_temporaries`]).
    pub(super) fn let_stmt(&mut self, l: &ast::LetStmt) -> Result<()> {
        let depth = self.drop_scopes.len().saturating_sub(1);
        let mut marked = Vec::new();
        if let Some(init) = &l.init {
            if binds_by_ref(&l.pat) {
                // `let (ref a, _) = make();`: the whole value lives on.
                marked.push(strip_parens(init).span);
            }
            extend_temporaries(self, init, &mut marked);
        }
        for span in &marked {
            self.extended.insert(*span, depth);
        }
        self.push_scope();
        let r = self.let_stmt_in(l);
        // The variables it declares belong to the enclosing scope.
        let vars = self
            .live_scopes
            .last_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        if let Some(inner) = self.drop_scopes.last_mut() {
            let (moved, kept): (Vec<Local>, Vec<Local>) =
                inner.drain(..).partition(|l| vars.contains(l));
            // The temporaries dropped here can't be borrowed after (E0716).
            if let Some(live) = self.live_scopes.last_mut() {
                live.extend(kept.iter().copied());
            }
            *inner = kept;
            if let Some(outer) = self.drop_scopes.get_mut(depth) {
                outer.extend(moved);
            }
        }
        if let Some(outer) = self.live_scopes.get_mut(depth) {
            outer.extend(vars);
        }
        // (At its `;`.)
        let end = self.span.end;
        let saved = std::mem::replace(&mut self.span, Span::new(end.saturating_sub(1), end));
        self.pop_scope();
        self.span = saved;
        for span in &marked {
            self.extended.remove(span);
        }
        r
    }

    fn let_stmt_in(&mut self, l: &ast::LetStmt) -> Result<()> {
        match &l.pat.kind {
            // (`let ref x = p.a;` borrows its place, as other patterns do.)
            PatKind::Ident {
                name,
                sub: None,
                by_ref: false,
                ..
            } if l.else_block.is_none() => {
                // The initializer can't see the new variable, so lower it first.
                let start = self.mark();
                let init = match &l.init {
                    Some(init) => Some(self.expr(init)?),
                    None => None,
                };
                // A value made for it (`[0; N]`, a call's result) becomes the
                // variable, rather than being copied into it.
                if let Some(Operand::Copy(p)) = &init
                    && p.projection.is_empty()
                    && self.temp_as_var(name, p.local, start)?
                {
                    return Ok(());
                }
                let local = self.bind(name)?;
                if init.is_none() {
                    let at = self.blocks[self.current.index()].statements.len();
                    self.uninit.push((local, self.current, at));
                }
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

    /// Something the file doesn't define, for the borrow checker: `args`
    /// are used, and the result may hold what they do.
    pub(super) fn opaque<'e>(
        &mut self,
        args: impl Iterator<Item = &'e ast::Expr>,
        ty: Ty,
    ) -> Result<Operand> {
        let mut operands = Vec::new();
        for a in args {
            operands.push(self.expr(a)?);
        }
        Ok(self.intrinsic_call(Intrinsic::Opaque, operands, ty))
    }

    /// Lowers an expression; where the type checker recorded a coercion to
    /// `&dyn Trait`, the value becomes a fat pointer.
    pub(super) fn expr(&mut self, e: &ast::Expr) -> Result<Operand> {
        if let ExprKind::MethodCall { method, .. } = &e.kind {
            self.method_names.insert(e.span, method.span);
        }
        // Statements made for this expression point at it.
        let saved = std::mem::replace(&mut self.span, e.span);
        let value = self.expr_value(e);
        self.span = saved;
        let value = value?;
        let call = matches!(e.kind, ExprKind::Call { .. } | ExprKind::MethodCall { .. });
        self.coerced(e.span, value, call)
    }

    /// Whether `e` names a variable (`r`). (Not a field: `&mut *w.v`
    /// would hold all of `w`'s loans, where `w.v` holds its field's.)
    pub(super) fn is_place_path(e: &ast::Expr) -> bool {
        matches!(strip_parens(e).kind, ExprKind::Path(_))
    }

    /// A call's argument; a `&mut` variable followed by more arguments
    /// (`g(r, { r.push(2); 0 })`) is reborrowed (`&mut *r`) before they
    /// are evaluated, as rustc does, so a mutable borrow of `*r` in them is
    /// E0499 (a read is fine: the reborrow is two-phase).
    pub(super) fn mut_ref_arg(&mut self, a: &ast::Expr, later: bool) -> Result<Operand> {
        if !later || !Self::is_place_path(a) {
            return self.expr(a);
        }
        let Ty::Ref(true, inner) = self.ty(a)? else {
            return self.expr(a);
        };
        let saved = std::mem::replace(&mut self.span, a.span);
        let place = self.place_or_temp(a).map(|mut p| {
            p.projection.push(Projection::Deref);
            let r = self.temp(Ty::Ref(true, inner));
            // Two-phase, as the receiver's: later arguments may read `*r`
            // (`g(r, r.len())`), not borrow it mutably.
            self.assign_as(
                Place::local(r),
                Rvalue::Ref(true, p),
                StatementKind::TwoPhaseBorrow,
            );
            Operand::Copy(Place::local(r))
        });
        self.span = saved;
        self.coerced(a.span, place?, false)
    }

    /// `value`, the expression at `span`, with the coercion the checker
    /// found for it applied (`&Vec<T>` as `&[T]`, `Box<T>` as `Box<dyn
    /// Trait>`, ...). `call`: whether it's a call, which converts an array
    /// into a `Vec` itself.
    fn coerced(&mut self, span: Span, value: Operand, call: bool) -> Result<Operand> {
        let mut value = value;
        // An array passed where a `Vec` is taken (`HashMap::from([..])`):
        // a `Vec` of its elements.
        if self.types.array_into_vec.contains(&span) && !call {
            let arr_ty = self.ty_at(span)?;
            return self.array_value_to_vec(value, arr_ty);
        }
        // A function, or a closure capturing nothing, as a `fn` pointer.
        if self.types.fn_pointers.contains(&span) {
            let f = self.ty_at(span)?;
            return Ok(self.rvalue_temp(
                Ty::FnPtr(Vec::new(), Box::new(Ty::Unit)),
                Rvalue::FnPointer(f),
            ));
        }
        // `&res` passed as `&T`: look through the outer references.
        if let Some(&n) = self.types.deref_coercions.get(&span) {
            let mut ty = self.ty_at(span)?;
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
        if self.types.string_derefs.contains(&span) {
            value = self.as_str(value)?;
        }
        // `&PathBuf` passed as `&Path`: `&*Deref::deref(&x)`, step by step.
        if let Some(steps) = self.types.deref_target_coercions.get(&span) {
            let steps: Vec<Ty> = steps
                .iter()
                .map(|t| self.types.normalize(&t.subst(&self.subst)))
                .collect();
            let first = steps.first().cloned().ok_or("dereferences nothing")?;
            let target = steps.last().cloned().ok_or("dereferences nothing")?;
            let r = self.temp(Ty::Ref(false, Box::new(first)));
            self.assign(Place::local(r), Rvalue::Use(value));
            let mut place = Place::local(r);
            place.projection.push(Projection::Deref);
            let place = self.deref_through(place, &steps, false)?;
            let out = self.temp(Ty::Ref(false, Box::new(target)));
            self.assign(Place::local(out), Rvalue::Ref(false, place));
            value = Operand::Copy(Place::local(out));
        }
        // `&Vec<T>` or `&[T; N]` passed as `&[T]`: its address and length.
        if let Some(&from) = self.types.slice_coercions.get(&span) {
            let Ty::Ref(m, inner) = self.ty_at(span)? else {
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
        let Some((ty, trait_def, auto)) = self.types.dyn_coercions.get(&span).cloned() else {
            return Ok(value);
        };
        let ty = self.types.normalize(&ty.subst(&self.subst));
        // A `Box<T>` becomes a `Box<dyn Trait>`; a reference a `&dyn Trait`.
        let dyn_ty = match self.ty_at(span)? {
            Ty::Box(_) => Ty::Box(Box::new(Ty::Dyn(trait_def, Vec::new(), auto))),
            // An `Rc<T>` an `Rc<dyn Trait>`, an `Rc<RefCell<T>>` an
            // `Rc<RefCell<dyn Trait>>`: the same type with `T` (at the end
            // of its last type arguments) the `dyn Trait`.
            adt @ Ty::Adt(..) => {
                fn unsize(t: &Ty, from: &Ty, dyn_ty: &Ty) -> Ty {
                    match t {
                        _ if t == from => dyn_ty.clone(),
                        Ty::Adt(d, args) if !args.is_empty() => {
                            let mut args = args.clone();
                            let last = args.pop().expect("not empty");
                            args.push(unsize(&last, from, dyn_ty));
                            Ty::Adt(*d, args)
                        }
                        _ => t.clone(),
                    }
                }
                let adt = self.types.normalize(&adt.subst(&self.subst));
                let dyn_ty = Ty::Dyn(trait_def, Vec::new(), Default::default());
                unsize(&adt, &ty, &dyn_ty)
            }
            _ => Ty::Ref(
                false,
                Box::new(Ty::Dyn(trait_def, Vec::new(), Default::default())),
            ),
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

    pub(super) fn expr_value(&mut self, e: &ast::Expr) -> Result<Operand> {
        let ty = self.ty(e)?;
        match &e.kind {
            ExprKind::Lit(lit) if lit.kind == LitKind::Str => {
                let text = oxeon_syntax::lit::unescape_str(&lit.text)
                    .ok_or("uses a string literal it can't read")?;
                Ok(self.rvalue_temp(ty, Rvalue::StrLit(text)))
            }
            ExprKind::Lit(lit) if lit.kind == LitKind::ByteStr => {
                let bytes = oxeon_syntax::lit::unescape_bytes(&lit.text)
                    .ok_or("uses a byte string it can't read")?;
                Ok(self.rvalue_temp(ty, Rvalue::BytesLit(bytes)))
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
            ExprKind::Unary {
                op: UnaryOp::Neg,
                expr,
            } => {
                let v = self.expr(expr)?;
                let mut inner = &**expr;
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                let literal = matches!(inner.kind, ExprKind::Lit(_));
                Ok(self.neg_op(v, ty, e.span, literal))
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
                // `a == b` with an `eq` the type checker chose (`impl
                // PartialEq<B> for A`).
                BinaryOp::Eq | BinaryOp::Ne if self.types.eq_methods.contains_key(&e.span) => {
                    let def = self.types.eq_methods[&e.span];
                    self.call_eq(def, *op, lhs, rhs)
                }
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
                    Ok(self.arith_op(*op, a, b, ty, e.span))
                }
            },
            ExprKind::Assign { lhs, rhs } => {
                let v = self.expr(rhs)?;
                // Read first (`v[1] = v[0]`, `*v.last_mut().unwrap() = v[0]`):
                // Rust evaluates the right side before the place, and
                // indexing or a call on the left side borrows what the right
                // side may be read through.
                let v = if borrows_on_the_way(lhs) {
                    self.read_now(v)
                } else {
                    v
                };
                let place = self.place_for_write(lhs)?;
                self.assign_as(place, Rvalue::Use(v), StatementKind::User);
                Ok(Operand::unit())
            }
            // `a += b` on a struct: `AddAssign::add_assign(&mut a, b)`.
            ExprKind::AssignOp { lhs, rhs, .. }
                if self.types.operator_methods.contains_key(&e.span) =>
            {
                // The place first, then the right side, as rustc does for
                // an overloaded operator.
                let def = self.types.operator_methods[&e.span];
                let place = self.place_for_write(lhs)?;
                let target = Ty::Ref(true, Box::new(self.ty(lhs)?));
                let r = self.temp(target);
                self.assign_as(
                    Place::local(r),
                    Rvalue::Ref(true, place),
                    StatementKind::TwoPhaseBorrow,
                );
                let v = self.expr(rhs)?;
                self.call(
                    def,
                    vec![Operand::Copy(Place::local(r)), v],
                    Ty::Unit,
                    e.span,
                );
                Ok(Operand::unit())
            }
            ExprKind::AssignOp { op, lhs, rhs } => {
                // Read first (`a[1] += a[0]`): Rust evaluates a built-in
                // operator's right side before the place it changes.
                let v = self.scalar_operand(rhs)?;
                let v = self.read_now(v);
                let place = self.place_for_write(lhs)?;
                let place_ty = self.ty(lhs)?;
                let combined =
                    self.arith_op(*op, Operand::Copy(place.clone()), v, place_ty, e.span);
                self.assign_as(place, Rvalue::Use(combined), StatementKind::User);
                Ok(Operand::unit())
            }
            // `t as (u8, u8)` for a `t: (u8, u8)`: the value itself.
            ExprKind::Cast { expr, .. } if self.ty(expr)? == ty => self.expr(expr),
            // `f as fn(..)`, `&p as &dyn Shape`, `rc as Rc<dyn Shape>`,
            // `&arr as &[i32]`: the operand is already the pointer (the
            // coercion is the operand's; the checker allows a cast to a
            // reference only as one).
            ExprKind::Cast { expr, .. }
                if matches!(&ty, Ty::FnPtr(..) | Ty::Ref(..))
                    || matches!(&ty, Ty::Box(inner) if matches!(**inner, Ty::Dyn(..)))
                    || (matches!(&ty, Ty::Adt(..))
                        && self.types.dyn_coercions.contains_key(&expr.span)) =>
            {
                self.expr(expr)
            }
            // `p as usize`, `p as *const U`: a raw pointer's address, as a
            // number or another pointer.
            ExprKind::Cast { expr, .. } if self.raw_ptr(&self.ty(expr)?).is_some() => {
                let mut place = self.place_or_temp(expr)?;
                place.projection.push(Projection::Field {
                    name: "__addr".to_owned(),
                    ty: Ty::Int(IntTy::Usize),
                });
                let addr = Operand::Copy(place);
                match self.raw_ptr(&ty) {
                    Some(d) => Ok(self.rvalue_temp(
                        ty.clone(),
                        Rvalue::Aggregate(
                            AggregateKind::Struct(d),
                            vec![("__addr".to_owned(), addr)],
                        ),
                    )),
                    None => Ok(self.rvalue_temp(ty.clone(), Rvalue::Cast(addr, ty))),
                }
            }
            // `suit as usize`: the variant's discriminant.
            ExprKind::Cast { expr, .. } if self.variants_of(&self.ty(expr)?).is_some() => {
                let from = self.ty(expr)?;
                self.enum_as_int(expr, &from, ty)
            }
            ExprKind::Cast { expr, .. } => {
                let v = self.expr(expr)?;
                Ok(self.rvalue_temp(ty.clone(), Rvalue::Cast(v, ty)))
            }
            // A `dyn Fn` (behind a `Box` or a reference): through slot 0 of
            // its method table, with a reference to it as `self`. A `Box<dyn
            // FnOnce>` is moved into the call: the closure's body drops what
            // it captured, then only the box's block is left to free.
            // `(u.f)()` on an `Rc<dyn Fn()>` or an `Rc<F>`: the callee's
            // `Deref` target, through a shared reference.
            ExprKind::Call { func, args } if self.types.callee_derefs.contains_key(&func.span) => {
                let steps: Vec<Ty> = self.types.callee_derefs[&func.span]
                    .iter()
                    .map(|t| self.types.normalize(&t.subst(&self.subst)))
                    .collect();
                let mut place = self.place_or_temp(func)?;
                let mut t = self.ty(func)?;
                while let Ty::Ref(_, inner) | Ty::Box(inner) = t {
                    place.projection.push(Projection::Deref);
                    t = *inner;
                }
                let place = self.deref_through(place, &steps, false)?;
                let target = steps.last().cloned().ok_or("calls through no `Deref`")?;
                let mut operands = Vec::new();
                let callee = match &target {
                    Ty::Dyn(..) => {
                        let r = self.temp(Ty::Ref(false, Box::new(target.clone())));
                        self.assign(Place::local(r), Rvalue::Ref(false, place));
                        Operand::Copy(Place::local(r))
                    }
                    _ => Operand::Copy(place),
                };
                if !matches!(target, Ty::FnPtr(..)) {
                    operands.push(callee.clone());
                }
                for a in args {
                    operands.push(self.expr(a)?);
                }
                let dest = self.temp(ty);
                let next = self.new_block();
                let dest_place = Place::local(dest);
                let call = match target {
                    Ty::Dyn(trait_def, ..) => Terminator::CallDyn {
                        trait_def,
                        method: 0,
                        args: operands,
                        dest: dest_place,
                        target: next,
                    },
                    Ty::Closure(closure, generics) => Terminator::CallClosure {
                        closure,
                        generics,
                        args: operands,
                        dest: dest_place,
                        target: next,
                    },
                    Ty::FnPtr(..) => Terminator::CallPointer {
                        func: callee,
                        args: operands,
                        dest: dest_place,
                        target: next,
                    },
                    _ => return Err("calls through `Deref` what isn't a function".to_owned()),
                };
                self.terminate(call);
                self.current = next;
                Ok(Operand::Copy(Place::local(dest)))
            }
            ExprKind::Call { func, args }
                if self.types.dyn_fn_calls.contains(&e.span)
                    || behind_pointers(&self.ty(func)?, |t| matches!(t, Ty::Dyn(..))) =>
            {
                let mut t = self.ty(func)?;
                let once = behind_pointers(
                    &t,
                    |t| matches!(t, Ty::Dyn(d, ..) if self.res.def(*d).name == "FnOnce"),
                );
                let mut place = self.place_or_temp(func)?;
                if once {
                    while let Ty::Ref(_, inner) = t {
                        place.projection.push(Projection::Deref);
                        t = *inner;
                    }
                    if matches!(t, Ty::Box(_)) {
                        place = Place::local(self.temp_of(t.clone(), Operand::Copy(place)));
                    }
                }
                while let Ty::Ref(_, inner) | Ty::Box(inner) = t {
                    place.projection.push(Projection::Deref);
                    t = *inner;
                }
                let Ty::Dyn(trait_def, _, _) = t else {
                    return Err("calls a `dyn Fn` that isn't one".to_owned());
                };
                let callee = match once {
                    true => place,
                    false => {
                        let m = self.res.def(trait_def).name == "FnMut";
                        let r = self.temp(Ty::Ref(m, Box::new(t)));
                        self.assign(Place::local(r), Rvalue::Ref(m, place));
                        Place::local(r)
                    }
                };
                let mut operands = vec![Operand::Copy(callee)];
                for a in args {
                    operands.push(self.expr(a)?);
                }
                let dest = self.temp(ty);
                let target = self.new_block();
                self.terminate(Terminator::CallDyn {
                    trait_def,
                    method: 0,
                    args: operands,
                    dest: Place::local(dest),
                    target,
                });
                self.current = target;
                Ok(Operand::Copy(Place::local(dest)))
            }
            // A closure (or a reference to one: `self(c)` on a `&F`).
            ExprKind::Call { func, args }
                if matches!(strip_refs(&self.ty(func)?), Ty::Closure(..)) =>
            {
                let fty = self.ty(func)?;
                let Ty::Closure(id, generics) = strip_refs(&fty).clone() else {
                    unreachable!("matched above")
                };
                let mut closure = self.place_or_temp(func)?;
                let mut t = fty;
                while let Ty::Ref(_, inner) = t {
                    closure.projection.push(Projection::Deref);
                    t = *inner;
                }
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
            // `Vec::from(array)`, `array.into()`: a `Vec` of its elements.
            ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. }
                if self.types.array_into_vec.contains(&e.span) =>
            {
                let array = match &e.kind {
                    ExprKind::MethodCall { receiver, .. } => &**receiver,
                    _ => &args[0],
                };
                let arr_ty = self.ty(array)?;
                let value = self.expr(array)?;
                self.array_value_to_vec(value, arr_ty)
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
                    .or_else(assoc);
                let Some(def) = def else {
                    if self.checking {
                        return self.opaque(args.iter(), ty);
                    }
                    return Err("calls a function that isn't defined in this file".to_owned());
                };
                if let Some(op) = self.random_range(def, args, ty.clone(), e.span) {
                    return op;
                }
                if let Some(op) = self.array_from_fn(def, args, &ty) {
                    return op;
                }
                if let Some(op) = self.box_in_place(def, args, &ty, e.span) {
                    return op;
                }
                if let Some(intrinsic) = self.res.intrinsic(def) {
                    return self.call_intrinsic(intrinsic, args, ty, e.span);
                }
                // A WASI function: imported, called with the arguments.
                if let Some(name) = self.res.wasi_fns.get(&def).cloned() {
                    let mut operands = Vec::new();
                    for a in args {
                        operands.push(self.expr(a)?);
                    }
                    return Ok(self.intrinsic_call(Intrinsic::Wasi(name), operands, ty));
                }
                if let Some(kind) = self.constructor(def) {
                    // `Point(1, 2)`, `Shape::Circle(r)`
                    let mut fields = Vec::new();
                    for (i, a) in args.iter().enumerate() {
                        fields.push((i.to_string(), self.expr(a)?));
                    }
                    return Ok(self.rvalue_temp(ty, Rvalue::Aggregate(kind, fields)));
                }
                // `Default::default()` for an array: each element's.
                if args.is_empty() && matches!(ty, Ty::Array(..)) && self.is_default_fn(def) {
                    return self.array_default(def, &ty);
                }
                let args = args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| self.mut_ref_arg(a, i + 1 < args.len()))
                    .collect::<Result<Vec<_>>>()?;
                Ok(self.call(def, args, ty, e.span))
            }
            // `q.get(entity)` / `q.get_mut(entity)` on a query parameter.
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } if matches!(method.name.as_str(), "get" | "get_mut")
                && args.len() == 1
                && self.query_local(receiver).is_some() =>
            {
                let q = self.query_local(receiver).expect("checked");
                let mutable = method.name == "get_mut";
                self.query_get(q, receiver, mutable, &args[0], ty)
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
            // A method the checker made a call of a function, given the
            // receiver first: `Ord`'s `p.max(q)`.
            ExprKind::MethodCall { receiver, args, .. }
                if self.types.call_overrides.contains_key(&e.span) =>
            {
                let def = self.types.call_overrides[&e.span];
                let mut ops = vec![self.expr(receiver)?];
                for a in args {
                    ops.push(self.expr(a)?);
                }
                Ok(self.call(def, ops, ty, e.span))
            }
            // An array's own: `a.map(f)`, `a.each_ref()`.
            ExprKind::MethodCall { receiver, args, .. }
                if self.types.array_fns.contains_key(&e.span) =>
            {
                self.array_fn(receiver, args, ty, e.span)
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
            // `x.into()` in generic code: for this instance's type, the
            // target's `from` that takes it, or `x` itself.
            ExprKind::MethodCall { receiver, .. }
                if self.types.generic_into.contains_key(&e.span) =>
            {
                let src = self.ty(receiver)?;
                let value = self.expr(receiver)?;
                if src == ty {
                    return Ok(value);
                }
                let (from, type_args) = self.types.generic_into[&e.span]
                    .iter()
                    .find(|(_, takes, _)| *takes == src)
                    .map(|(d, _, args)| (*d, args.clone()))
                    .ok_or_else(|| {
                        format!(
                            "converts a `{}` with `into()`, which the target has no `From` for",
                            src.display(self.res)
                        )
                    })?;
                Ok(self.call_with(from, type_args, vec![value], ty))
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
                let mut rty = self.ty(receiver)?;
                while let Ty::Ref(_, inner) = rty {
                    rty = *inner;
                }
                // A type without its own `fmt` (a generic `T: Display`, here
                // a number or text): `format!("{}", p)`.
                let trait_ = self.res.lang(LangItem::Display);
                if oxeon_types::fmt_method(&self.types.trait_impls, trait_, &rty).is_none() {
                    let piece = ast::FormatPiece::Arg {
                        index: 0,
                        spec: format::Spec::default(),
                        span: receiver.span,
                    };
                    return self.format_string(&[piece], std::slice::from_ref(&**receiver));
                }
                let mut place = self.place_or_temp(receiver)?;
                let mut rty = self.ty(receiver)?;
                while let Ty::Ref(_, inner) = rty {
                    place.projection.push(Projection::Deref);
                    rty = *inner;
                }
                self.fmt_text(&place, &rty, false, &format::Spec::default())?
                    .ok_or_else(|| "calls `to_string` on a type without `Display`".to_owned())
            }
            // `a.eq(&b)`, `a.lt(&b)`: the comparison.
            ExprKind::MethodCall { receiver, args, .. }
                if self.types.builtin_ops.contains_key(&e.span) =>
            {
                let op = self.types.builtin_ops[&e.span];
                self.builtin_op(op, receiver, &args[0])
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
                    LangItem::PartialOrderingFromSign
                } else {
                    LangItem::OrderingFromSign
                })?;
                Ok(self.call_with(helper, Vec::new(), vec![c], ty))
            }
            // `x.clone()` of a type without a `clone` method: a copy, as
            // `#[derive(Clone)]` makes.
            ExprKind::MethodCall {
                receiver, method, ..
            } if self.types.clones.contains(&e.span) => {
                let mut place = self.place_or_temp(receiver)?;
                let mut rty = self.ty(receiver)?;
                while rty != ty {
                    let Ty::Ref(_, inner) = rty else { break };
                    place.projection.push(Projection::Deref);
                    rty = *inner;
                }
                // `cell.borrow().clone()`: what the guard dereferences to.
                if let Some(steps) = self.deref_steps(method.span) {
                    place = self.deref_through(place, &steps, false)?;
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
                    .map(|r| r.def);
                let Some(def) = def else {
                    if self.checking {
                        return self.opaque(std::iter::once(&**receiver).chain(args.iter()), ty);
                    }
                    // `q.get(e)` on a query that isn't a variable (a
                    // system's parameter or a helper's `&Query`): `(*q)`,
                    // a field.
                    if matches!(method.name.as_str(), "get" | "get_mut")
                        && let Ok(mut recv) = self.ty(receiver)
                    {
                        while let Ty::Ref(_, inner) = recv {
                            recv = *inner;
                        }
                        if matches!(recv, Ty::Query(..)) {
                            return Err(format!(
                                "calls `{}` on a query that isn't a variable, which isn't \
                                 supported yet: call it on the system's query parameter, or \
                                 on the `&Query` a function is given",
                                method.name
                            ));
                        }
                    }
                    return Err(format!(
                        "calls the method `{}`, which isn't defined in this file",
                        method.name
                    ));
                };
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
                // `b.as_ref()`: a method of `Box` itself is on the box, not
                // on what's in it; so is a trait's method whose `Self` is a
                // box here (`v.deref()` on a `&T`, `T = Box<N>`).
                if (self.res.def(def).parent == self.res.lang(LangItem::Box)
                    || self.trait_self_is_box(def, e.span)
                    || self.box_selves.contains(&def))
                    && let Some(i) = layers.iter().rposition(|l| matches!(l, Ty::Box(_)))
                {
                    target = layers[i].clone();
                    layers.truncate(i);
                }
                // `impl Q for &i32`, or a trait's method where `Self` is
                // `&i32` (`t.q()` with `T = &i32`): the method's `Self` is a
                // reference, so the receiver keeps that many of its own.
                let keep = match self.impl_refs.get(&def) {
                    Some(&keep) => keep,
                    None => self.trait_self_refs(def, e.span),
                };
                if keep > 0 {
                    if keep > layers.len() {
                        return Err(format!(
                            "calls `{}` on a value with fewer references than its impl's `Self`",
                            method.name
                        ));
                    }
                    target = layers[layers.len() - keep].clone();
                    layers.truncate(layers.len() - keep);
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
                // `rc.len()`: the receiver dereferenced through `Deref`
                // first (`deref_mut` for a `&mut self` method).
                let through = self.deref_steps(method.span);
                let receiver_op = if self.types.unsized_receivers.contains(&method.span)
                    && let Ty::Array(elem, n) = &target
                    && let Some(m) = by_ref
                {
                    // `a.total()` with `impl Total for [i32]`: the array as
                    // a slice (`&a[..]`, `&mut a[..]`).
                    let (elem, n) = ((**elem).clone(), Self::array_len(*n)?);
                    let mut place = self.receiver_place(receiver, m)?;
                    for _ in &layers {
                        place.projection.push(Projection::Deref);
                    }
                    // (Not two-phase: rustc's unsizing autoref isn't, so
                    // `a.swap(0, a.len() - 1)` is E0502.)
                    let arr = Ty::Ref(m, Box::new(target.clone()));
                    let r = self.temp(arr);
                    self.assign(Place::local(r), Rvalue::Ref(m, place));
                    let len = Self::int_const(Ty::Int(IntTy::Usize), n as u128);
                    target = Ty::Slice(Box::new(elem.clone()));
                    self.slice_value(Operand::Copy(Place::local(r)), len, elem, m)
                } else if let Some(steps) = through
                    && let Some(last) = steps.last().cloned()
                {
                    let mut place = self.receiver_place(receiver, by_ref == Some(true))?;
                    for _ in &layers {
                        place.projection.push(Projection::Deref);
                    }
                    let place = self.deref_through(place, &steps, by_ref == Some(true))?;
                    target = last;
                    match by_ref {
                        Some(m) => {
                            let r = self.temp(Ty::Ref(m, Box::new(target.clone())));
                            self.assign(Place::local(r), Rvalue::Ref(m, place));
                            Operand::Copy(Place::local(r))
                        }
                        None => Operand::Copy(place),
                    }
                } else {
                    // A slice's `&mut self` method on a `Vec` (`v.swap(..)`)
                    // is reached in Rust through `DerefMut::deref_mut`, a
                    // call: its receiver isn't a two-phase borrow, so
                    // `v.swap(0, v.len() - 1)` is E0502, as in rustc.
                    let through_deref_mut =
                        by_ref == Some(true) && self.slice_method_on_vec(def, &target);
                    // `r.push({ r.push(1); 2 })` with `r: &mut Vec<i32>`:
                    // rustc reborrows a `&mut` receiver (`&mut *r`) in two
                    // phases, so a `&mut` borrow of `*r` in the arguments is
                    // E0499 while a read (`r.push(r.len())`) isn't. A
                    // `&self` method on it takes `&*r`, a shared reborrow
                    // (`q.grow(q.size())` on a `q: &mut dyn Sh` reads it).
                    let reborrow = matches!(layers.as_slice(), [Ty::Ref(true, _)])
                        && Self::is_place_path(receiver)
                        && match by_ref {
                            Some(true) => !args.is_empty(),
                            Some(false) => true,
                            None => false,
                        };
                    match (layers.as_slice(), by_ref) {
                        // `x.f()` with `&self` on a `&T`: the reference itself.
                        // (With `self`, the value is read from behind it, below.)
                        ([Ty::Ref(..)], Some(_)) if !through_deref_mut && !reborrow => {
                            self.expr(receiver)?
                        }
                        ([], None) => self.expr(receiver)?,
                        (_, by_ref) => {
                            let mut place = self.receiver_place(receiver, by_ref == Some(true))?;
                            for _ in &layers {
                                place.projection.push(Projection::Deref);
                            }
                            match by_ref {
                                Some(m) => {
                                    let r = self.temp(Ty::Ref(m, Box::new(target.clone())));
                                    let kind = if m && !through_deref_mut {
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
                    }
                };
                let mut operands = vec![receiver_op];
                for a in args {
                    operands.push(self.expr(a)?);
                }
                // A method of a `dyn Trait`: through its method table (not
                // one of `impl dyn Any`'s, which is called as any other).
                // (`self: Box<Self>`: the box is the receiver.)
                let dyn_target = match &target {
                    Ty::Box(inner) if self.box_selves.contains(&def) => &**inner,
                    t => t,
                };
                if let Ty::Dyn(trait_def, _, _) = *dyn_target
                    && let Some(method) = self
                        .traits
                        .get(&trait_def)
                        .and_then(|ms| ms.iter().position(|m| *m == def))
                {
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
                if control::has_let(cond) {
                    return self.if_chain(cond, then, else_.as_deref(), ty);
                }
                self.if_expr(cond, then, else_.as_deref(), ty)
            }
            ExprKind::While { label, cond, body } => {
                if let ExprKind::Let { pat, expr } = &cond.kind {
                    return self.while_let(label.as_ref(), pat, expr, body);
                }
                if control::has_let(cond) {
                    return self.while_chain(label.as_ref(), cond, body);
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
                Some(q) => self.for_query(label.as_ref(), pat, q, iter, body),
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
            // `'a: { .. break 'a v; .. }`: a block `break 'a` leaves early,
            // with its value.
            ExprKind::Block {
                label: Some(label),
                block,
            } => {
                let exit = self.new_block();
                let result = has_value(&ty).then(|| self.temp(ty.clone()));
                self.loops.push(LoopScope {
                    block: true,
                    depth: self.drop_scopes.len(),
                    label: Some(label.name.clone()),
                    break_to: exit,
                    continue_to: exit,
                    result,
                });
                let value = self.block(block);
                self.loops.pop();
                let value = value?;
                if let Some(r) = result {
                    self.assign(Place::local(r), Rvalue::Use(value));
                }
                self.goto(exit);
                self.current = exit;
                Ok(result.map_or_else(Operand::unit, |r| Operand::Copy(Place::local(r))))
            }
            ExprKind::Struct { path, fields, base } => {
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
                        // (In a closure, `x` may be a capture.)
                        None => {
                            let def = self.res.def_at(f.name.span.start);
                            let v = match def.and_then(|d| self.captured(d)) {
                                Some(place) => Operand::Copy(place),
                                None => {
                                    let var = def
                                        .and_then(|d| self.vars.get(&d).copied())
                                        .ok_or("uses a shorthand field it can't resolve")?;
                                    Operand::Copy(Place::local(var))
                                }
                            };
                            // (`Row { values }` for a `values: &Vec<T>`
                            // and a field of `&[T]`: coerced, as the
                            // value of `values: values` would be.)
                            self.coerced(f.name.span, v, false)?
                        }
                    };
                    values.push((f.name.name.clone(), v));
                }
                // `..base`: the fields not given, moved (or copied) out of
                // `base`, evaluated after the others, as in Rust. What's
                // left of a temporary base is dropped with it.
                if let Some(base) = base {
                    let place = self.place_or_temp(base)?;
                    let Ty::Adt(_, args) = &ty else {
                        return Err(
                            "uses `..` in a struct expression of an unknown type".to_owned()
                        );
                    };
                    let all = self
                        .adts
                        .fields_in(def, args)
                        .ok_or("builds a struct it can't lay out")?;
                    for (name, field_ty) in all {
                        if values.iter().any(|(n, _)| *n == name) {
                            continue;
                        }
                        let mut p = place.clone();
                        p.projection.push(Projection::Field {
                            name: name.clone(),
                            ty: field_ty,
                        });
                        values.push((name, Operand::Copy(p)));
                    }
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
                // `&5`, `&(K * 2)`, `&mut []`: promoted to a `'static`.
                if self.promotable_ref(m, expr) {
                    let saved = std::mem::replace(&mut self.writing, false);
                    let v = self.expr(expr);
                    self.writing = saved;
                    let mut v = v?;
                    // A constant codegen keeps in memory (an `i128`) is
                    // given a place to copy it from.
                    if let Operand::Const(c) = &v
                        && !matches!(
                            c.ty,
                            Ty::Float(_)
                                | Ty::Bool
                                | Ty::Char
                                | Ty::Unit
                                | Ty::Int(
                                    IntTy::I8
                                        | IntTy::I16
                                        | IntTy::I32
                                        | IntTy::I64
                                        | IntTy::Isize
                                        | IntTy::U8
                                        | IntTy::U16
                                        | IntTy::U32
                                        | IntTy::U64
                                        | IntTy::Usize
                                )
                        )
                    {
                        let vty = self.ty(expr)?;
                        v = self.rvalue_temp(vty, Rvalue::Use(v));
                    }
                    let r = self.temp(ty);
                    let target = self.new_block();
                    self.terminate(Terminator::Intrinsic {
                        kind: crate::Intrinsic::Promoted,
                        args: vec![v],
                        dest: Place::local(r),
                        target,
                    });
                    self.current = target;
                    return Ok(Operand::Copy(Place::local(r)));
                }
                let before = self.locals.len();
                let saved = std::mem::replace(&mut self.writing, m);
                let place = self.place_or_temp(expr);
                self.writing = saved;
                let place = place?;
                if m && place.projection.is_empty()
                    && place.local.index() >= before
                    && !self.extended.contains_key(&strip_parens(expr).span)
                {
                    self.mut_ref_temps.push(place.local);
                }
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
                    let place = self.capture_place(capture)?;
                    use oxeon_types::check::CaptureMode;
                    let value = match capture.mode {
                        // A query this closure holds, moved on: from its
                        // field, so the borrow checker sees the move.
                        CaptureMode::Value => {
                            Operand::Copy(match self.held_queries.get(&capture.def) {
                                Some(field) if capture.path.is_empty() => field.clone(),
                                _ => place,
                            })
                        }
                        mode => {
                            let m = mode == CaptureMode::Mut;
                            let ty = self
                                .types
                                .normalize(&capture.stored_ty().subst(&self.subst));
                            if capture.unique {
                                let t = self.temp(ty);
                                self.assign_as(
                                    Place::local(t),
                                    Rvalue::Ref(true, place),
                                    StatementKind::UniqueCapture,
                                );
                                Operand::Copy(Place::local(t))
                            } else {
                                self.rvalue_temp(ty, Rvalue::Ref(m, place))
                            }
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
                // Into an `io::Write`: its `write_all` of the text's bytes.
                if let Some(w) = self.types.io_writes.get(&dest.span).cloned() {
                    let w = self.types.normalize(&w.subst(&self.subst));
                    let dest_ty = self.ty(dest)?;
                    let dest = if matches!(dest_ty, Ty::Ref(..)) {
                        let mut place = self.place_or_temp(dest)?;
                        let mut t = dest_ty;
                        while let Ty::Ref(_, inner) = t {
                            place.projection.push(Projection::Deref);
                            t = *inner;
                        }
                        self.rvalue_temp(
                            Ty::Ref(true, Box::new(w.clone())),
                            Rvalue::Ref(true, place),
                        )
                    } else {
                        let place = self.place(dest)?;
                        self.rvalue_temp(
                            Ty::Ref(true, Box::new(w.clone())),
                            Rvalue::Ref(true, place),
                        )
                    };
                    let u8s = Ty::Ref(false, Box::new(Ty::Slice(Box::new(Ty::Int(IntTy::U8)))));
                    let str_def = self
                        .res
                        .defs
                        .iter()
                        .position(|d| d.kind == DefKind::Primitive && d.name == "str")
                        .map(|i| DefId(i as u32))
                        .ok_or("uses `str`, which is missing")?;
                    let as_bytes = self.method_of(str_def, "as_bytes")?;
                    let bytes = self.call_with(as_bytes, Vec::new(), vec![s], u8s);
                    let io_write = self.lang(LangItem::IoWrite, "io::Write")?;
                    let write_all = self.method_of(io_write, "write_all")?;
                    return Ok(self.call_with(write_all, vec![w], vec![dest, bytes], ty));
                }
                let formatter = self.lang(LangItem::Formatter, "fmt::Formatter")?;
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
            // `format!`: the text, made in the module, as a `String`.
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(ast::MacroArgs::Format(f)),
                ..
            }) if f.level == format::Level::Format => self.format_string(&f.pieces, &f.args),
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
                args: Some(ast::MacroArgs::Matches { value, pat, guard }),
                ..
            }) => self.matches_macro(value, pat, guard.as_deref()),
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(ast::MacroArgs::Expansion(expansion)),
                ..
            }) => self.expr(expansion),
            ExprKind::MacroCall(ast::MacroCall {
                args: Some(args), ..
            }) => self.vec_macro(e, args),
            ExprKind::MacroCall(m)
                if m.path.segments.last().is_some_and(|s| {
                    matches!(s.ident.name.as_str(), "include_str" | "include_bytes")
                }) =>
            {
                Err("includes a file, which only a program loaded from its files can".to_owned())
            }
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
                // `[EMPTY; 3]` of a constant that needs dropping (a
                // `String`): the constant made again for each element.
                if self.drop_cx().needs_drop(&elem, true) {
                    return self.repeat_made_again(value, &ty, &elem, n);
                }
                let v = self.expr(value)?;
                let x = self.temp((*elem).clone());
                self.assign(Place::local(x), Rvalue::Use(v));
                if n <= Self::UNROLLED_ARRAY {
                    let fields = (0..n)
                        .map(|i| (i.to_string(), Operand::Copy(Place::local(x))))
                        .collect();
                    return Ok(
                        self.rvalue_temp(ty, Rvalue::Aggregate(AggregateKind::Tuple, fields))
                    );
                }
                let arr = self.temp(ty.clone());
                self.spread(arr, &ty, &elem, x, n);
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
    pub(super) fn names_function(&self, func: &ast::Expr) -> bool {
        let ExprKind::Path(path) = &func.kind else {
            return false;
        };
        !matches!(
            self.path_def(path).map(|d| self.res.def(d).kind),
            Some(DefKind::Local | DefKind::Param)
        )
    }

    pub(super) fn lit(&mut self, lit: &ast::Lit, ty: Ty) -> Result<Operand> {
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

    pub(super) fn path(&mut self, path: &ast::Path, ty: &Ty) -> Result<Operand> {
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
        // `T::SIDES` for a type parameter `T: Shape`: the constant of `T`'s
        // type in this instance, which the resolver can't know.
        let def = match self.path_def(path) {
            Some(def) => Some(def),
            None => self.param_const(path),
        };
        let Some(def) = def else {
            if self.checking {
                return self.opaque(std::iter::empty(), ty.clone());
            }
            return Err("uses a name from outside this file".to_owned());
        };
        match self.res.def(def).kind {
            DefKind::Local | DefKind::Param => {
                if let Some(place) = self.captured(def) {
                    return Ok(Operand::Copy(place));
                }
                let local = *self
                    .vars
                    .get(&def)
                    .ok_or("uses a variable it can't store")?;
                Ok(Operand::Copy(Place::local(local)))
            }
            // A `static`'s value: read from its place (a `Copy` one; anything
            // else would move out of it, which the borrow checker refuses).
            DefKind::Static => {
                let place = self.static_place(def, ty.clone());
                Ok(Operand::Copy(place))
            }
            DefKind::Const | DefKind::AssocConst => {
                // `Self::LEGS` (`T::LEGS`) with `const LEGS: u32;` in a trait:
                // the impl's, for the type this instance has.
                let def = self.impl_const(def, path).unwrap_or(def);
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

    /// How to build a value of the struct or variant `def`.
    pub(super) fn constructor(&self, def: DefId) -> Option<AggregateKind> {
        if self.adts.structs.contains_key(&def) {
            return Some(AggregateKind::Struct(def));
        }
        let (_, index) = self.adts.variants.get(&def)?;
        Some(AggregateKind::Variant(def, *index))
    }

    /// The type of a method's `self` parameter.
    /// For a call of a trait's method, how many references its `Self` is
    /// (the call's first type argument): `t.q()` with `T = &i32` is 1.
    /// `T::SIDES` for a type parameter `T`: the constant `SIDES` of `T`'s
    /// type in this instance, its impl's or else its trait's default.
    fn param_const(&self, path: &ast::Path) -> Option<DefId> {
        let [first, second] = path.segments.as_slice() else {
            return None;
        };
        let param = self.res.use_at(first.ident.span.start)?;
        if self.res.def(param).kind != DefKind::GenericParam {
            return None;
        }
        let owner = self.const_owner(self.subst.get(&param)?)?;
        let name = &second.ident.name;
        let own = self.res.defs.iter().position(|d| {
            d.kind == DefKind::AssocConst && d.parent == Some(owner) && d.name == *name
        });
        if let Some(i) = own {
            return Some(DefId(i as u32));
        }
        // The trait's default, for a trait the type implements.
        self.res
            .defs
            .iter()
            .enumerate()
            .filter(|(_, d)| d.kind == DefKind::AssocConst && d.name == *name)
            .map(|(i, d)| (DefId(i as u32), d.parent))
            .find(|(def, tr)| {
                tr.is_some_and(|tr| {
                    self.res.def(tr).kind == DefKind::Trait
                        && self
                            .res
                            .impls
                            .iter()
                            .any(|i| i.self_ty == Some(owner) && i.trait_ == Some(tr))
                }) && self.consts.contains_key(def)
            })
            .map(|(def, _)| def)
    }

    /// The definition a type's associated items hang on: its struct or
    /// enum, or its primitive type's.
    fn const_owner(&self, ty: &Ty) -> Option<DefId> {
        match ty {
            Ty::Adt(d, _) => Some(*d),
            t @ (Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char) => {
                let name = t.display(self.res);
                self.res
                    .defs
                    .iter()
                    .position(|d| d.kind == DefKind::Primitive && d.name == name)
                    .map(|i| DefId(i as u32))
            }
            _ => None,
        }
    }

    /// A trait's associated constant named by `path` (`Self::LEGS`,
    /// `T::LEGS`) in generic code: the constant of the same name in the impl
    /// for the type `Self` (or `T`) is in this instance, if it has one.
    fn impl_const(&self, decl: DefId, path: &ast::Path) -> Option<DefId> {
        let tr = self.res.def(decl).parent?;
        if self.res.def(tr).kind != DefKind::Trait {
            return None;
        }
        // `<Sq as Shape>::SIDES`: the type written; `Self::SIDES`, `T::SIDES`:
        // the parameter's type in this instance.
        let ty = match &path.qself {
            Some(q) => crate::adt::lower_ty(q, self.res).subst(&self.subst),
            None => {
                let [first, _] = path.segments.as_slice() else {
                    return None;
                };
                let param = if first.ident.name == "Self" {
                    tr
                } else {
                    self.res.use_at(first.ident.span.start)?
                };
                self.subst.get(&param)?.clone()
            }
        };
        let owner = self.const_owner(&ty)?;
        let name = &self.res.def(decl).name;
        self.res
            .defs
            .iter()
            .position(|d| {
                d.kind == DefKind::AssocConst && d.parent == Some(owner) && d.name == *name
            })
            .map(|i| DefId(i as u32))
    }

    /// Whether a trait's method called at `call` has a `Box` as its `Self`
    /// in this instance.
    fn trait_self_is_box(&self, method: DefId, call: oxeon_diagnostics::Span) -> bool {
        let in_trait = self
            .res
            .def(method)
            .parent
            .is_some_and(|p| self.res.def(p).kind == DefKind::Trait);
        let Some(self_ty) = in_trait
            .then(|| self.types.call_type_args.get(&call)?.first())
            .flatten()
        else {
            return false;
        };
        let mut ty = self.types.normalize(&self_ty.subst(&self.subst));
        while let Ty::Ref(_, inner) = ty {
            ty = *inner;
        }
        matches!(ty, Ty::Box(_))
    }

    /// Whether `method`, called on a `target`, is one of `Vec`'s methods
    /// that Rust defines on `[T]` (`swap`, `split_at_mut`): the library
    /// has them on `Vec`, which a slice is a view of. `Vec`'s own `&mut
    /// self` methods in Rust are listed; the library's helpers (`__..`)
    /// count as its own.
    fn slice_method_on_vec(&self, method: DefId, target: &Ty) -> bool {
        const VEC_OWN: &[&str] = &[
            "extend",
            "reserve",
            "reserve_exact",
            "try_reserve",
            "try_reserve_exact",
            "shrink_to_fit",
            "shrink_to",
            "truncate",
            "as_mut_slice",
            "as_mut_ptr",
            "set_len",
            "swap_remove",
            "insert",
            "remove",
            "retain",
            "retain_mut",
            "dedup_by_key",
            "dedup_by",
            "dedup",
            "push",
            "push_within_capacity",
            "pop",
            "pop_if",
            "append",
            "drain",
            "clear",
            "split_off",
            "resize_with",
            "resize",
            "spare_capacity_mut",
            "extend_from_slice",
            "extend_from_within",
            "splice",
            "extract_if",
            "peek_mut",
        ];
        let vec = self.res.lang(LangItem::Vec);
        let def = self.res.def(method);
        vec.is_some()
            && def.parent == vec
            && matches!(target, Ty::Adt(id, _) if Some(*id) == vec)
            && !def.name.starts_with("__")
            && !VEC_OWN.contains(&def.name.as_str())
    }

    fn trait_self_refs(&self, method: DefId, call: oxeon_diagnostics::Span) -> usize {
        let in_trait = self
            .res
            .def(method)
            .parent
            .is_some_and(|p| self.res.def(p).kind == DefKind::Trait);
        let Some(self_ty) = in_trait
            .then(|| self.types.call_type_args.get(&call)?.first())
            .flatten()
        else {
            return 0;
        };
        let mut ty = self.types.normalize(&self_ty.subst(&self.subst));
        let mut refs = 0;
        while let Ty::Ref(_, inner) = ty {
            refs += 1;
            ty = *inner;
        }
        refs
    }

    pub(super) fn self_ty(&self, method: DefId) -> Option<Ty> {
        // From the signature: `&self`, `&mut self` or `self`.
        match self.self_refs.get(&method)? {
            Some(m) => Some(Ty::Ref(*m, Box::new(Ty::Unknown))),
            None => Some(Ty::Unknown),
        }
    }

    /// `matches!(value, pattern if guard)`: `true` if the value matches
    /// (and the guard holds, seeing the pattern's variables as a match
    /// guard does, without moving out of the value).
    pub(super) fn matches_macro(
        &mut self,
        value: &ast::Expr,
        pat: &ast::Pat,
        guard: Option<&ast::Expr>,
    ) -> Result<Operand> {
        let ty = self.ty(value)?;
        let place = self.place_or_temp(value)?;
        let result = self.temp(Ty::Bool);
        let no = self.new_block();
        let join = self.new_block();
        self.test(pat, place.clone(), ty.clone(), no)?;
        if let Some(g) = guard {
            self.guard_bindings = true;
            let bound = self.bind_pat(pat, place, ty);
            self.guard_bindings = false;
            bound?;
            let c = self.expr(g)?;
            let yes = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: c,
                targets: vec![(0, no)],
                otherwise: yes,
            });
            self.current = yes;
        }
        let bool_const = |v: bool| {
            Operand::Const(Constant {
                ty: Ty::Bool,
                value: ConstValue::Int(u128::from(v)),
            })
        };
        self.assign(Place::local(result), Rvalue::Use(bool_const(true)));
        self.goto(join);
        self.current = no;
        self.assign(Place::local(result), Rvalue::Use(bool_const(false)));
        self.goto(join);
        self.current = join;
        Ok(Operand::Copy(Place::local(result)))
    }

    /// Whether values of `ty` are certainly `Copy`, as `vec![value; n]`
    /// copies them (a type parameter isn't known to be).
    pub(super) fn plainly_copy(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit => true,
            Ty::Ref(mutable, _) => !mutable,
            Ty::Tuple(ts) => ts.iter().all(|t| self.plainly_copy(t)),
            Ty::Array(t, _) => self.plainly_copy(t),
            Ty::Adt(d, args) => {
                self.res.copy_types.contains(d)
                    && (self.res.copy_whatever_args(*d)
                        || args.iter().all(|t| self.plainly_copy(t)))
            }
            _ => false,
        }
    }

    pub(super) fn vec_macro(&mut self, e: &ast::Expr, args: &ast::MacroArgs) -> Result<Operand> {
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
        let from_elem = method("__from_elem");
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
            ast::MacroArgs::Matches { .. } => unreachable!("lowered by `matches_macro`"),
            ast::MacroArgs::Expansion(_) => unreachable!("lowered as its expansion"),
            // `vec![value; n]` of a type that isn't plainly `Copy`: the
            // library's `Vec::__from_elem`, which clones it as Rust does.
            ast::MacroArgs::Repeat { value, count } if !self.plainly_copy(&elem) => {
                let value = self.expr(value)?;
                let count = self.expr(count)?;
                let made = self.call_with(
                    from_elem?,
                    vec![elem.clone()],
                    vec![value, count],
                    vec_ty.clone(),
                );
                self.assign(Place::local(v), Rvalue::Use(made));
            }
            // `vec![value; n]` of a `Copy` type: `Vec::__from_copy`, which
            // copies its bytes (`memory.fill` and `memory.copy`).
            ast::MacroArgs::Repeat { value, count } => {
                let value = self.expr(value)?;
                let count = self.expr(count)?;
                let made = self.call_with(
                    method("__from_copy")?,
                    vec![elem.clone()],
                    vec![value, count],
                    vec_ty.clone(),
                );
                self.assign(Place::local(v), Rvalue::Use(made));
            }
        }
        Ok(Operand::Copy(Place::local(v)))
    }
}

/// Whether a pattern binds anything by reference (`ref x`).
fn binds_by_ref(p: &ast::Pat) -> bool {
    match &p.kind {
        PatKind::Ident { by_ref, sub, .. } => *by_ref || sub.as_deref().is_some_and(binds_by_ref),
        PatKind::TupleStruct { elems, .. } | PatKind::Tuple(elems) | PatKind::Slice(elems) => {
            elems.iter().any(binds_by_ref)
        }
        PatKind::Or(ps) => ps.iter().any(binds_by_ref),
        PatKind::Struct { fields, .. } => fields
            .iter()
            .any(|f| f.pat.as_ref().is_some_and(binds_by_ref)),
        PatKind::Ref { pat, .. } | PatKind::Paren(pat) => binds_by_ref(pat),
        _ => false,
    }
}

impl Builder<'_> {
    /// Whether `&e` (`&mut e` when `m`) is one rustc promotes to a
    /// `'static` (constant promotion): `&mut` only of an empty array (of any type), `&`
    /// of a literal, a `const` (or a primitive type's, `i32::MAX`), and
    /// unary and binary operators, casts, tuples and arrays of those, on
    /// types without interior mutability or drop glue (primitives, `&str`
    /// and tuples and arrays of them, before generic arguments are put in:
    /// a `T` could be anything). Not `&&`/`||` (branches), and `/`/`%`
    /// only by a nonzero literal, as rustc; struct literals, blocks and
    /// calls aren't promoted here (rustc promotes some: a false refusal,
    /// never a false acceptance).
    fn promotable_ref(&self, m: bool, e: &ast::Expr) -> bool {
        let e = strip_parens(e);
        // An empty array of any type (rustc's qualifs are the elements').
        if matches!(&e.kind, ExprKind::Array(elems) if elems.is_empty()) {
            return true;
        }
        !m && self.promotable(e)
    }

    fn promotable(&self, e: &ast::Expr) -> bool {
        // Unsubstituted: a type parameter isn't plain.
        let plain_ty = |span: Span| self.types.expr_types.get(&span).is_some_and(plain);
        let e = strip_parens(e);
        if !plain_ty(e.span) {
            return false;
        }
        match &e.kind {
            ExprKind::Lit(_) => true,
            ExprKind::Path(path) if int_limit(path).is_some() => true,
            ExprKind::Path(path) => {
                let Some(def) = self.path_def(path) else {
                    return false;
                };
                match self.res.def(def).kind {
                    DefKind::Const => true,
                    // `i32::MAX`, not `T::MAX` or `Self::MAX`.
                    DefKind::AssocConst => {
                        path.qself.is_none()
                            && path.segments.len() == 2
                            && PRIMITIVES.contains(&path.segments[0].ident.name.as_str())
                    }
                    _ => false,
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Neg | UnaryOp::Not,
                expr,
            } => !self.types.operator_methods.contains_key(&e.span) && self.promotable(expr),
            ExprKind::Binary { op, lhs, rhs } => {
                let divisor_ok = match op {
                    BinaryOp::And | BinaryOp::Or => false,
                    BinaryOp::Div | BinaryOp::Rem => matches!(
                        &strip_parens(rhs).kind,
                        ExprKind::Lit(lit) if lit.kind == LitKind::Int
                            && oxeon_syntax::lit::parse_int(&lit.text).is_some_and(|n| n != 0)
                    ),
                    _ => true,
                };
                divisor_ok
                    && !self.types.operator_methods.contains_key(&e.span)
                    && self.promotable(lhs)
                    && self.promotable(rhs)
            }
            ExprKind::Cast { expr, .. } => {
                let scalar = |t: Option<&Ty>| {
                    matches!(t, Some(Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char))
                };
                scalar(self.types.expr_types.get(&e.span))
                    && scalar(self.types.expr_types.get(&strip_parens(expr).span))
                    && self.promotable(expr)
            }
            ExprKind::Tuple(elems) | ExprKind::Array(elems) => {
                elems.iter().all(|x| self.promotable(x))
            }
            ExprKind::ArrayRepeat { value, .. } => self.promotable(value),
            _ => false,
        }
    }
}

/// The primitive types whose associated constants (`i32::MAX`) a promoted
/// `&` may name.
const PRIMITIVES: &[&str] = &[
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32",
    "f64", "bool", "char",
];

/// A type a promoted constant may have: no interior mutability, no drop
/// glue, no type parameter.
fn plain(t: &Ty) -> bool {
    match t {
        Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit => true,
        Ty::Ref(false, inner) => matches!(&**inner, Ty::Str),
        Ty::Tuple(elems) => elems.iter().all(plain),
        Ty::Array(elem, _) => plain(elem),
        _ => false,
    }
}

pub(super) fn strip_parens(mut e: &ast::Expr) -> &ast::Expr {
    while let ExprKind::Paren(inner) = &e.kind {
        e = inner;
    }
    e
}

/// The expressions in `e`, an extending expression of a `let`'s
/// initializer, whose temporaries Rust keeps as long as the variable: the
/// operand of a `&` (and what it takes a field of), through tuples,
/// arrays, struct literals, tuple-struct and variant constructors, casts,
/// blocks' and `if`/`match` arms' values (as rustc does).
fn extend_temporaries(b: &Builder<'_>, e: &ast::Expr, out: &mut Vec<Span>) {
    let e = strip_parens(e);
    match &e.kind {
        ExprKind::Ref { expr, .. } => {
            let mut operand = strip_parens(expr);
            out.push(operand.span);
            // `&make().0`, `&make()[..]`: what the field (or element) is
            // taken of.
            while let ExprKind::Field { expr, .. }
            | ExprKind::Index { expr, .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } = &operand.kind
            {
                operand = strip_parens(expr);
                out.push(operand.span);
            }
            extend_temporaries(b, expr, out);
        }
        ExprKind::Tuple(es) | ExprKind::Array(es) => {
            for e in es {
                extend_temporaries(b, e, out);
            }
        }
        ExprKind::Struct { fields, .. } => {
            for f in fields {
                if let Some(v) = &f.value {
                    extend_temporaries(b, v, out);
                }
            }
        }
        ExprKind::Call { func, args } => {
            if let ExprKind::Path(path) = &func.kind
                && b.path_def(path).is_some_and(|d| b.constructor(d).is_some())
            {
                for a in args {
                    extend_temporaries(b, a, out);
                }
            }
        }
        ExprKind::Cast { expr, .. } => extend_temporaries(b, expr, out),
        ExprKind::Block { block, .. } | ExprKind::Unsafe(block) => {
            if let Some(t) = block.tail() {
                extend_temporaries(b, t, out);
            }
        }
        ExprKind::If { then, else_, .. } => {
            if let Some(t) = then.tail() {
                extend_temporaries(b, t, out);
            }
            if let Some(e) = else_ {
                extend_temporaries(b, e, out);
            }
        }
        ExprKind::Match { arms, .. } => {
            for arm in arms {
                extend_temporaries(b, &arm.body, out);
            }
        }
        _ => {}
    }
}

impl Builder<'_> {
    /// Where lowering is: the next local, block and statement, for
    /// [`Self::temp_as_var`].
    pub(super) fn mark(&self) -> (usize, usize, usize, usize) {
        let current = self.current.index();
        (
            self.locals.len(),
            self.blocks.len(),
            current,
            self.blocks[current].statements.len(),
        )
    }

    /// Makes the temporary `t`, which lowering made since `start` for the
    /// value of `let name = ..`, the variable `name`: so a long array or a
    /// call's result is in the frame once, not also copied into the
    /// variable. Only for a value that needs no drop (a temporary that does
    /// is dropped with its statement), of the variable's type, and, when the
    /// variable isn't `mut`, that lowering didn't take `&mut` of but to fill
    /// it. Whether it did.
    fn temp_as_var(
        &mut self,
        name: &ast::Ident,
        t: Local,
        start: (usize, usize, usize, usize),
    ) -> Result<bool> {
        let (locals, blocks, first_block, first_stmt) = start;
        if t.index() < locals || self.locals[t.index()].name.is_some() {
            return Ok(false);
        }
        let def = def_named(self.res, name).ok_or("has an unresolved variable")?;
        let ty = self.binding_ty(def)?;
        if self.locals[t.index()].ty != ty || self.drop_cx().needs_drop(&ty, true) {
            return Ok(false);
        }
        let d = self.res.def(def);
        if !d.mutable {
            let since = std::iter::once((first_block, first_stmt))
                .chain((blocks..self.blocks.len()).map(|b| (b, 0)));
            for (b, from) in since {
                let block = &self.blocks[b];
                for (i, Statement::Assign(_, rvalue)) in
                    block.statements.iter().enumerate().skip(from)
                {
                    if let Rvalue::Ref(true, p) = rvalue
                        && p.local == t
                        && block.info[i].kind != StatementKind::Binding
                    {
                        return Ok(false);
                    }
                }
            }
        }
        let decl = &mut self.locals[t.index()];
        decl.name = Some(d.name.clone());
        decl.mutable = d.mutable;
        decl.span = Some(d.name_span);
        if let Some(scope) = self.live_scopes.last_mut() {
            scope.push(t);
        }
        self.vars.insert(def, t);
        Ok(true)
    }

    /// `[x; n]` into the array `arr` (of type `arr_ty`, `n` `elem`s, which
    /// are `Copy`): `x` in the first element, then copies that double what's
    /// filled (`memory.copy`), as `Vec::resize` does, so it takes about as
    /// long as a `memset`.
    fn spread(&mut self, arr: Local, arr_ty: &Ty, elem: &Ty, x: Local, n: u64) {
        let usize_ty = Ty::Int(IntTy::Usize);
        // Filling it, not changing it: `arr` may be a variable that isn't
        // `mut` (`let a = [0; N]`), and what it held before is gone.
        let arr_ref = Ty::Ref(true, Box::new(arr_ty.clone()));
        let base = self.temp(arr_ref);
        self.assign_as(
            Place::local(base),
            Rvalue::Ref(true, Place::local(arr)),
            StatementKind::Fill,
        );
        let base_ref = Operand::Copy(Place::local(base));
        let r_ty = Ty::Ref(true, Box::new(elem.clone()));
        let first = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![base_ref.clone(), Self::int_const(usize_ty.clone(), 0)],
            r_ty.clone(),
        );
        let r = self.temp_of(r_ty, first);
        let mut target = Place::local(r);
        target.projection.push(Projection::Deref);
        self.assign(target, Rvalue::Use(Operand::Copy(Place::local(x))));
        let base = self.rvalue_temp(usize_ty.clone(), Rvalue::Cast(base_ref, usize_ty.clone()));
        let size = self.intrinsic_call(
            Intrinsic::SizeOf(elem.clone()),
            Vec::new(),
            usize_ty.clone(),
        );
        let total = self.intrinsic_call(
            Intrinsic::ArrayBytes(elem.clone()),
            vec![Self::int_const(usize_ty.clone(), n as u128)],
            usize_ty.clone(),
        );
        let done = self.temp_of(usize_ty.clone(), size);
        let done_op = Operand::Copy(Place::local(done));
        let header = self.new_block();
        let body = self.new_block();
        let full = self.new_block();
        let last = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        // While some is left (none, for an element of no size).
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, done_op.clone(), total.clone()),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body,
        });
        self.current = body;
        let rest = self.rvalue_temp(
            usize_ty.clone(),
            Rvalue::Binary(BinaryOp::Sub, total, done_op.clone()),
        );
        let to = self.rvalue_temp(
            usize_ty.clone(),
            Rvalue::Binary(BinaryOp::Add, base.clone(), done_op.clone()),
        );
        let short = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, rest.clone(), done_op.clone()),
        );
        self.terminate(Terminator::SwitchInt {
            discr: short,
            targets: vec![(0, full)],
            otherwise: last,
        });
        // All that's filled again, after it.
        self.current = full;
        self.intrinsic_call(
            Intrinsic::Copy,
            vec![to.clone(), base.clone(), done_op.clone()],
            Ty::Unit,
        );
        self.assign(
            Place::local(done),
            Rvalue::Binary(BinaryOp::Add, done_op.clone(), done_op),
        );
        self.goto(header);
        // What's left, at the end.
        self.current = last;
        self.intrinsic_call(Intrinsic::Copy, vec![to, base, rest], Ty::Unit);
        self.goto(exit);
        self.current = exit;
    }

    /// A `Vec` of the elements of `value`, an array (of type `arr_ty`),
    /// moved: into a temporary no scope drops, then copied byte for byte
    /// into the `Vec`, which owns them now.
    pub(super) fn array_value_to_vec(&mut self, value: Operand, arr_ty: Ty) -> Result<Operand> {
        let Ty::Array(elem, n) = arr_ty.clone() else {
            return Err("makes a `Vec` from what isn't an array".to_owned());
        };
        let n = Self::array_len(n)?;
        let t = self.new_local_unscoped(arr_ty.clone(), None);
        self.assign(Place::local(t), Rvalue::Use(value));
        let r = self.rvalue_temp(
            Ty::Ref(false, Box::new(arr_ty)),
            Rvalue::Ref(false, Place::local(t)),
        );
        let elements = self.slice_value(
            r,
            Self::int_const(Ty::Int(IntTy::Usize), n as u128),
            (*elem).clone(),
            false,
        );
        let vec_def = self.vec_def()?;
        let def = self.vec_method(vec_def, "__from_moved")?;
        let vec_ty = Ty::Adt(vec_def, vec![(*elem).clone()]);
        Ok(self.call_with(def, vec![*elem], vec![elements], vec_ty))
    }
}

impl Builder<'_> {
    /// `[EMPTY; n]` of a constant that needs dropping: the constant made
    /// again for each element. (A function of its own, so the large,
    /// recursive `expr` doesn't grow its frame.)
    #[inline(never)]
    fn repeat_made_again(
        &mut self,
        value: &ast::Expr,
        ty: &Ty,
        elem: &Ty,
        n: u64,
    ) -> Result<Operand> {
        let arr = self.new_local_unscoped(ty.clone(), None);
        self.fill_elements(arr, elem, n, |b, target, _| {
            let v = b.expr(value)?;
            b.assign(target, Rvalue::Use(v));
            Ok(())
        })?;
        Ok(Operand::Copy(Place::local(arr)))
    }

    /// Whether `def` is `Default::default`.
    fn is_default_fn(&self, def: DefId) -> bool {
        let d = self.res.def(def);
        d.name == "default"
            && d.parent.is_some_and(|t| {
                let t = self.res.def(t);
                t.kind == DefKind::Trait && t.name == "Default"
            })
    }

    /// `Default::default()` (`def`) for the array type `ty`: each element
    /// its type's default, as Rust's `impl Default for [T; N]` makes it.
    #[inline(never)]
    fn array_default(&mut self, def: DefId, ty: &Ty) -> Result<Operand> {
        let Ty::Array(elem, n) = ty else {
            return Ok(self.call_with(def, vec![ty.clone()], Vec::new(), ty.clone()));
        };
        let n = Self::array_len(*n)?;
        let arr = self.new_local_unscoped(ty.clone(), None);
        self.fill_elements(arr, elem, n, |b, target, _| {
            let v = b.array_default(def, elem)?;
            b.assign(target, Rvalue::Use(v));
            Ok(())
        })?;
        Ok(Operand::Copy(Place::local(arr)))
    }
}

impl Builder<'_> {
    /// `a.eq(&b)`, `a.lt(&b)` and the like: the comparison. (A function of
    /// its own, so the large, recursive `expr` doesn't grow its frame.)
    #[inline(never)]
    fn builtin_op(
        &mut self,
        op: BinaryOp,
        receiver: &ast::Expr,
        arg: &ast::Expr,
    ) -> Result<Operand> {
        let mut a = self.place_or_temp(receiver)?;
        let mut rty = self.ty(receiver)?;
        while let Ty::Ref(_, inner) = rty.clone()
            && !matches!(*inner, Ty::Str | Ty::Slice(_))
        {
            a.projection.push(Projection::Deref);
            rty = *inner;
        }
        // `&b` (or `&&b`, ..): down to the same type as `a`.
        let other = self.expr(arg)?;
        let mut other_ty = self.ty(arg)?;
        let mut b = Place::local(self.temp_of(other_ty.clone(), other));
        while other_ty != rty {
            let Ty::Ref(_, inner) = other_ty else { break };
            b.projection.push(Projection::Deref);
            other_ty = *inner;
        }
        if Self::is_scalar(&rty) {
            return Ok(self.rvalue_temp(
                Ty::Bool,
                Rvalue::Binary(op, Operand::Copy(a), Operand::Copy(b)),
            ));
        }
        if matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
            let eq = self.eq_places(a, b, &rty)?;
            return Ok(if op == BinaryOp::Ne {
                self.rvalue_temp(Ty::Bool, Rvalue::Unary(UnaryOp::Not, eq))
            } else {
                eq
            });
        }
        let c = self.cmp_places(a, b, &rty)?;
        let zero = Self::int_const(Ty::Int(IntTy::I32), 0);
        Ok(self.rvalue_temp(Ty::Bool, Rvalue::Binary(op, c, zero)))
    }
}

impl Builder<'_> {
    /// `e as T` for an enum `e` whose variants have no fields: its
    /// variant's index, or the value the enum gives that variant (`A = 5`)
    /// when it gives any.
    fn enum_as_int(&mut self, expr: &ast::Expr, from: &Ty, ty: Ty) -> Result<Operand> {
        let variants = self
            .variants_of(from)
            .ok_or("casts something that isn't an enum")?;
        let values: Vec<Option<i128>> = variants
            .iter()
            .map(|(v, _)| self.types.discriminants.get(v).copied())
            .collect();
        let place = self.place_or_temp(expr)?;
        let index = self.rvalue_temp(Ty::Int(IntTy::U32), Rvalue::Discriminant(place));
        if values.iter().all(Option::is_none) {
            return Ok(self.rvalue_temp(ty.clone(), Rvalue::Cast(index, ty)));
        }
        // The variant's value, as an `i64` cast to `T` (which wraps `-1`
        // to `255` for a `u8`, as Rust does).
        let i64_ty = Ty::Int(IntTy::I64);
        let value = self.temp(i64_ty.clone());
        let entry = self.current;
        let join = self.new_block();
        let mut targets = Vec::new();
        for (i, v) in values.iter().enumerate() {
            let v = v.ok_or("casts an enum whose discriminants aren't all numbers or constants")?;
            let bb = self.new_block();
            targets.push((i as u128, bb));
            self.current = bb;
            self.assign(
                Place::local(value),
                Rvalue::Use(Self::int_const(i64_ty.clone(), v as u128)),
            );
            self.goto(join);
        }
        let (_, otherwise) = targets.pop().ok_or("casts an enum with no variants")?;
        self.current = entry;
        self.terminate(Terminator::SwitchInt {
            discr: index,
            targets,
            otherwise,
        });
        self.current = join;
        Ok(self.rvalue_temp(
            ty.clone(),
            Rvalue::Cast(Operand::Copy(Place::local(value)), ty),
        ))
    }
}

/// Whether evaluating a place expression may borrow: it indexes (`v[i]`,
/// `s.v[i].x`) or calls (`*v.last_mut().unwrap()`).
fn borrows_on_the_way(e: &ast::Expr) -> bool {
    match &e.kind {
        ExprKind::Index { .. } | ExprKind::Call { .. } | ExprKind::MethodCall { .. } => true,
        ExprKind::Paren(inner) | ExprKind::Field { expr: inner, .. } => borrows_on_the_way(inner),
        ExprKind::Unary {
            op: UnaryOp::Deref,
            expr,
        } => borrows_on_the_way(expr),
        _ => false,
    }
}
