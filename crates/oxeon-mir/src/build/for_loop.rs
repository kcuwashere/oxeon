//! `for` loops over arrays, `Vec`s, ranges and iterators.

use super::*;

impl Builder<'_> {
    /// `for x in arr`, `&arr` or `&mut arr`: the elements, or references to
    /// them.
    pub(super) fn for_array(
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
        // Elements to drop, taken by value: moved into a `Vec`, whose
        // iterator hands them out and drops what a `break` leaves, as
        // Rust's array iterator does.
        if by_ref.is_none() && self.drop_cx().needs_drop(&elem, true) {
            let vec = self.array_value_to_vec(Operand::Copy(place), arr_ty)?;
            let (value, found) = self.vec_into_iter(vec, &elem)?;
            return self.for_iterator_value(label, pat, value, found, body);
        }
        let base = self.rvalue_temp(
            Ty::Ref(mutable, Box::new(arr_ty)),
            Rvalue::Ref(mutable, place),
        );
        let len = Self::int_const(Ty::Int(IntTy::Usize), n as u128);
        self.for_elements(label, pat, base, len, elem, by_ref, body)
    }

    /// `vec.into_iter()` for a `Vec<elem>`: the iterator, and its `next`,
    /// type and item, for [`Self::for_iterator_value`].
    pub(super) fn vec_into_iter(
        &mut self,
        vec: Operand,
        elem: &Ty,
    ) -> Result<(Operand, (DefId, Ty, Ty))> {
        let vec_def = self.vec_def()?;
        let into_iter = self.vec_method(vec_def, "into_iter")?;
        let iter_def = self
            .res
            .defs
            .iter()
            .position(|d| {
                d.kind == DefKind::Struct
                    && d.name == "IntoIter"
                    && d.parent.is_some_and(|m| self.res.def(m).name == "iter")
            })
            .map(|i| DefId(i as u32))
            .ok_or("uses `Vec`'s `IntoIter`, which is missing")?;
        let iter_ty = Ty::Adt(iter_def, vec![elem.clone()]);
        let value = self.call_with(into_iter, vec![elem.clone()], vec![vec], iter_ty.clone());
        let found = self
            .iterator_of_ty(iter_ty)
            .ok_or("uses `Vec`'s `IntoIter`, which isn't an iterator")?;
        Ok((value, found))
    }

    /// A loop over the `len` elements at `base`: references to them
    /// (`by_ref`), or copies.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn for_elements(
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
            block: false,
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

    /// `for x in &v` / `&mut v` (or `v.iter()`): a reference to each element.
    pub(super) fn for_vec(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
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
        let r_ty = Ty::Ref(mutable, Box::new(elem.clone()));
        let element = self.intrinsic_call(
            Intrinsic::ElementRef(elem),
            vec![Self::vec_field(r, "ptr"), Operand::Copy(Place::local(i))],
            r_ty.clone(),
        );
        match &pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } => {
                let x = self.bind(name)?;
                self.assign_as(
                    Place::local(x),
                    Rvalue::Use(element),
                    StatementKind::Binding,
                );
            }
            // `for (name, list) in &pairs`: the pattern, through the
            // reference (its bindings are references too).
            _ => {
                let e = self.temp(r_ty.clone());
                self.assign(Place::local(e), Rvalue::Use(element));
                self.bind_pat(pat, Place::local(e), r_ty)?;
            }
        }
        self.loops.push(LoopScope {
            block: false,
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

    pub(super) fn iterator_of(&self, iter: &ast::Expr) -> Option<(DefId, Ty, Ty)> {
        self.iterator_of_ty(self.ty(iter).ok()?)
    }

    /// [`Builder::iterator_of`], for a value of type `iter_ty`.
    /// The type arguments of the impl whose `next` this is, for the
    /// iterator type `owner<args>`: its own arguments, in the impl's
    /// order, and those a bound
    /// decides (`T` in `impl<'a, I: Iterator<Item = &'a T>, T> .. for
    /// Copied<I>`).
    fn next_type_args(&self, next: DefId, owner: DefId, args: Vec<Ty>) -> Vec<Ty> {
        let ty = Ty::Adt(owner, args.clone());
        let imp = self
            .types
            .trait_impls
            .iter()
            .find(|i| i.methods.iter().any(|(_, m)| *m == next));
        // (By the impl's parameters, which may be in another order than
        // the type's: `impl<T, F> Iterator for MappedRows<F, T>`.)
        let Some(imp) = imp else {
            return args;
        };
        let mut map = HashMap::default();
        if !imp.match_self(&ty, &self.types.assoc_values, &mut map) {
            return args;
        }
        imp.generics
            .iter()
            .map(|g| map.get(g).cloned().unwrap_or(Ty::Unknown))
            .collect()
    }

    pub(super) fn iterator_of_ty(&self, iter_ty: Ty) -> Option<(DefId, Ty, Ty)> {
        // A boxed iterator (`Box<dyn Iterator<Item = T>>`): `Iterator`'s
        // `next`, for the box (whose impl calls through the method table).
        if let Ty::Box(_) = &iter_ty {
            let trait_def = self.res.lang(LangItem::Iterator)?;
            let next = self.method_of(trait_def, "next").ok()?;
            let assoc = self.res.defs.iter().enumerate().find_map(|(i, def)| {
                (def.kind == DefKind::AssocType
                    && def.parent == Some(trait_def)
                    && def.name == "Item")
                    .then_some(DefId(i as u32))
            })?;
            let elem = self
                .types
                .normalize(&Ty::Assoc(Box::new(iter_ty.clone()), assoc));
            return Some((next, iter_ty, elem));
        }
        let (owner, args) = match &iter_ty {
            Ty::Adt(owner, args) => (*owner, args.clone()),
            Ty::Ref(_, inner) => match &**inner {
                Ty::Adt(owner, args) => (*owner, args.clone()),
                _ => return None,
            },
            _ => return None,
        };
        let trait_def = self.res.lang(LangItem::Iterator)?;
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

    pub(super) fn for_iterator(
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
    pub(super) fn for_into_iter(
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
    pub(super) fn for_iterator_value(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        value: Operand,
        (next, iter_ty, elem): (DefId, Ty, Ty),
        body: &ast::Block,
    ) -> Result<Operand> {
        let iterator = self.temp(iter_ty.clone());
        self.assign(Place::local(iterator), Rvalue::Use(value));
        if let Ty::Box(_) = &iter_ty {
            return self.for_boxed_iterator(label, pat, iterator, next, iter_ty, elem, body);
        }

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
            .lang(LangItem::Option)
            .ok_or_else(|| "uses an iterator without `Option`".to_owned())?;
        let next_ty = Ty::Adt(option, vec![elem.clone()]);
        let some = self
            .res
            .lang(LangItem::Some)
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
        let type_args = self.next_type_args(next, owner, args);
        self.terminate(Terminator::Call {
            func: next,
            type_args,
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
        // The item is the turn's own: dropped at its end (or by `break` and
        // `continue`, which leave the scope), as each of Rust's is.
        self.loops.push(LoopScope {
            block: false,
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.push_scope();
        self.bind_pat(pat, item, elem)?;
        self.block(body)?;
        self.pop_scope();
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    /// The loop over a boxed iterator in `iterator`: `Iterator::next`
    /// for the box, until `None`.
    #[allow(clippy::too_many_arguments)]
    fn for_boxed_iterator(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iterator: Local,
        next: DefId,
        iter_ty: Ty,
        elem: Ty,
        body: &ast::Block,
    ) -> Result<Operand> {
        let option = self.lang(LangItem::Option, "Option")?;
        let some = self.lang(LangItem::Some, "Some")?;
        let some_index = self.adts.variants.get(&some).map(|(_, i)| *i).unwrap_or(1);
        let next_ty = Ty::Adt(option, vec![elem.clone()]);
        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let receiver = self.temp(Ty::Ref(true, Box::new(iter_ty.clone())));
        self.assign_as(
            Place::local(receiver),
            Rvalue::Ref(true, Place::local(iterator)),
            StatementKind::TwoPhaseBorrow,
        );
        let result = self.temp(next_ty);
        let call_target = self.new_block();
        self.terminate(Terminator::Call {
            func: next,
            type_args: vec![iter_ty],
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
        self.loops.push(LoopScope {
            block: false,
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.push_scope();
        self.bind_pat(pat, item, elem)?;
        self.block(body)?;
        self.pop_scope();
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
        self.goto(header);
        self.current = exit;
        Ok(Operand::unit())
    }

    /// `for i in a..b` and `for i in a..=b` over integers.
    pub(super) fn for_range(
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
            block: false,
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
