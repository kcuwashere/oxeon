//! Control flow: `?`, `&&`/`||`, `if`, loops and `match`.

use super::*;

impl Builder<'_> {
    /// `value?` on an `Option` or `Result`: the success value, or an early
    /// return of `None` / `Err(e)`.
    pub(super) fn try_expr(
        &mut self,
        inner: &ast::Expr,
        span: oxeon_diagnostics::Span,
    ) -> Result<Operand> {
        let inner_ty = self.ty(inner)?;
        let Ty::Adt(d, args) = &inner_ty else {
            return Err("uses `?` on something that isn't an `Option` or `Result`".to_owned());
        };
        let (success, failure) = if Some(*d) == self.res.lang(LangItem::Option) {
            (LangItem::Some, LangItem::None)
        } else if Some(*d) == self.res.lang(LangItem::Result) {
            (LangItem::Ok, LangItem::Err)
        } else {
            return Err("uses `?` on something that isn't an `Option` or `Result`".to_owned());
        };
        let variants = self
            .adts
            .enums
            .get(d)
            .ok_or("uses `?` on a type it can't lay out")?;
        let find = |item: LangItem| {
            let lang = self.res.lang(item)?;
            variants
                .iter()
                .enumerate()
                .find(|(_, (v, _))| *v == lang)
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

    /// `a && b` and `a || b`: `b` only runs when it decides the result.
    pub(super) fn short_circuit(
        &mut self,
        op: BinaryOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
    ) -> Result<Operand> {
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

    /// An `if`'s or `while`'s condition: its temporaries are dropped
    /// before the branch is taken, as in Rust (`if *c.borrow() == 1 {
    /// *c.borrow_mut() = 2; }` gives the `Ref` back first).
    fn condition(&mut self, cond: &ast::Expr) -> Result<Operand> {
        let value = self.temp(Ty::Bool);
        self.push_scope();
        let c = self.expr(cond)?;
        self.assign(Place::local(value), Rvalue::Use(c));
        self.pop_scope();
        Ok(Operand::Copy(Place::local(value)))
    }

    pub(super) fn if_expr(
        &mut self,
        cond: &ast::Expr,
        then: &ast::Block,
        else_: Option<&ast::Expr>,
        ty: Ty,
    ) -> Result<Operand> {
        let c = self.condition(cond)?;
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

    pub(super) fn while_loop(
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
        let c = self.condition(cond)?;
        self.terminate(Terminator::SwitchInt {
            discr: c,
            targets: vec![(0, exit)],
            otherwise: body_bb,
        });
        self.current = body_bb;
        self.loops.push(LoopScope {
            block: false,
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

    pub(super) fn loop_expr(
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
            block: false,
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
}

impl Builder<'_> {
    pub(super) fn match_expr(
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
            // A guard sees the bindings without them moving out of the
            // value (the next arm may still take it): copies that aren't
            // dropped. Once it passes, the arm binds them for real.
            let guarded = arm.guard.is_some() && self.binds_variables(&arm.pat);
            self.guard_bindings = guarded;
            let bound = self.bind_pat(&arm.pat, place.clone(), scrutinee_ty.clone());
            self.guard_bindings = false;
            bound?;
            if let Some(guard) = &arm.guard {
                let c = self.expr(guard)?;
                let body = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: c,
                    targets: vec![(0, next)],
                    otherwise: body,
                });
                self.current = body;
                if guarded {
                    self.bind_pat(&arm.pat, place.clone(), scrutinee_ty.clone())?;
                }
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

    pub(super) fn if_let(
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

    pub(super) fn while_let(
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
        // What the pattern binds is the turn's own: dropped at its end (or
        // by `break` and `continue`), as in Rust.
        self.loops.push(LoopScope {
            block: false,
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: header,
            result: None,
        });
        self.push_scope();
        self.bind_pat(pat, place, value_ty)?;
        self.block(body)?;
        self.pop_scope();
        self.loops.pop();
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }
}

impl Builder<'_> {
    /// A condition that may hold `let`s (`let Some(x) = a && x > 0 && let
    /// Ok(y) = f(x)`): each part in turn, going to `fail` at the first that
    /// doesn't hold. Bindings stay for what follows.
    fn cond_chain(&mut self, cond: &ast::Expr, fail: BasicBlock) -> Result<()> {
        match &cond.kind {
            ast::ExprKind::Let { pat, expr } => {
                let value_ty = self.ty(expr)?;
                let place = self.place_or_temp(expr)?;
                self.test(pat, place.clone(), value_ty.clone(), fail)?;
                self.bind_pat(pat, place, value_ty)
            }
            ast::ExprKind::Binary {
                op: ast::BinaryOp::And,
                lhs,
                rhs,
            } if has_let(cond) => {
                self.cond_chain(lhs, fail)?;
                self.cond_chain(rhs, fail)
            }
            _ => {
                let c = self.expr(cond)?;
                let next = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: c,
                    targets: vec![(0, fail)],
                    otherwise: next,
                });
                self.current = next;
                Ok(())
            }
        }
    }

    /// `if let A = a && b { .. } else { .. }`.
    pub(super) fn if_chain(
        &mut self,
        cond: &ast::Expr,
        then: &ast::Block,
        else_: Option<&ast::Expr>,
        ty: Ty,
    ) -> Result<Operand> {
        let result = has_value(&ty).then(|| self.temp(ty));
        let else_bb = self.new_block();
        let join = self.new_block();
        self.cond_chain(cond, else_bb)?;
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

    /// `while let A = a && b { .. }`.
    pub(super) fn while_chain(
        &mut self,
        label: Option<&ast::Lifetime>,
        cond: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let header = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        // What the condition binds is the turn's own: dropped at its end, by
        // `break` and `continue`, and when a later part of the condition
        // fails (what it bound so far), as in Rust.
        let depth = self.drop_scopes.len();
        self.push_scope();
        let fail = self.new_block();
        self.cond_chain(cond, fail)?;
        self.loops.push(LoopScope {
            block: false,
            depth,
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: header,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        let bound: Vec<Local> = self.drop_scopes.last().cloned().unwrap_or_default();
        self.pop_scope();
        self.goto(header);
        self.current = fail;
        for local in bound.into_iter().rev() {
            self.emit_drop(local);
        }
        self.goto(exit);
        self.current = exit;
        Ok(Operand::unit())
    }
}

/// Whether a condition has a `let` in it (a let chain).
pub(super) fn has_let(cond: &ast::Expr) -> bool {
    match &cond.kind {
        ast::ExprKind::Let { .. } => true,
        ast::ExprKind::Binary {
            op: ast::BinaryOp::And,
            lhs,
            rhs,
        } => has_let(lhs) || has_let(rhs),
        _ => false,
    }
}

impl Builder<'_> {
    /// Runs `body` with `i` from 0 to `n - 1` (a `usize` operand).
    pub(super) fn count_loop(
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

    /// Goes on when `ok`; otherwise panics with `texts` around `values`
    /// (`usize`s).
    pub(super) fn check_or_panic(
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
}
