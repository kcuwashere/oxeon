//! Drop scopes: what goes out of scope where, and the drops it needs.

use super::*;

impl Builder<'_> {
    pub(super) fn drop_cx(&self) -> crate::drops::DropCx<'_> {
        crate::drops::DropCx {
            res: self.res,
            types: self.types,
            adts: self.adts,
        }
    }

    /// Drops `local` (if it holds a value then), continuing after it.
    pub(super) fn emit_drop(&mut self, local: Local) {
        let next = self.new_block();
        self.terminate(Terminator::Drop {
            place: Place::local(local),
            target: next,
        });
        self.current = next;
    }

    /// Drops what the scopes from `depth` on hold, innermost first, without
    /// closing them (for `break`, `continue` and `return`).
    pub(super) fn drop_scopes_from(&mut self, depth: usize) {
        let locals: Vec<Local> = self.drop_scopes[depth.min(self.drop_scopes.len())..]
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev().copied())
            .collect();
        for local in locals {
            self.emit_drop(local);
        }
    }

    /// Opens a scope.
    pub(super) fn push_scope(&mut self) {
        self.drop_scopes.push(Vec::new());
        self.live_scopes.push(Vec::new());
    }

    /// Closes the innermost scope, dropping what it holds in reverse order;
    /// its variables' lives end there.
    pub(super) fn pop_scope(&mut self) {
        let scope = self.drop_scopes.pop().unwrap_or_default();
        for local in scope.into_iter().rev() {
            self.emit_drop(local);
        }
        let at = self.blocks[self.current.index()].statements.len();
        for local in self.live_scopes.pop().unwrap_or_default() {
            self.dead.push((local, self.current, at, self.span));
        }
    }

    /// Moves a value out of the scope about to close, into a new local
    /// (given to the enclosing scope once it's closed), so it isn't dropped
    /// with the scope.
    pub(super) fn escape(&mut self, value: Operand) -> (Operand, Option<Local>) {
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
    pub(super) fn adopt(&mut self, local: Option<Local>) {
        if let (Some(local), Some(scope)) = (local, self.drop_scopes.last_mut()) {
            scope.push(local);
        }
    }

    /// What dropping the value `to_drop` (a `&mut T`) points to does: its
    /// `Drop::drop`, then `drop_in_place` on each field that needs it (the
    /// variant's, for an enum), in order.
    pub(super) fn drop_glue(&mut self, to_drop: Operand, ty: &Ty) -> Result<Operand> {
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
            // An array: each element, in a loop.
            Ty::Array(elem, n) if self.drop_cx().needs_drop(elem, false) => {
                let n = Self::array_len(*n)?;
                self.each_element(value.clone(), elem, n, true, |b, element, _| {
                    drop_part(b, element, (**elem).clone());
                    Ok(())
                })?;
            }
            // A closure: what it captured by value.
            Ty::Closure(id, generics) => {
                for (name, fty) in crate::drops::closure_fields(self.types, *id, generics) {
                    drop_part(self, Self::field_place(&value, &name, fty.clone()), fty);
                }
            }
            // A `Box<dyn Trait>`: through its method table, which knows the
            // type behind it.
            Ty::Box(inner) if matches!(**inner, Ty::Dyn(..)) => {
                let Ty::Dyn(trait_def, _, _) = **inner else {
                    unreachable!("matched above")
                };
                let mut boxed = value.clone();
                boxed.projection.push(Projection::Deref);
                let r = self.rvalue_temp(Ty::Ref(true, inner.clone()), Rvalue::Ref(true, boxed));
                let dest = self.temp(Ty::Unit);
                let target = self.new_block();
                self.terminate(Terminator::CallDyn {
                    trait_def,
                    method: crate::DYN_DROP,
                    args: vec![r],
                    dest: Place::local(dest),
                    target,
                });
                self.current = target;
            }
            // A `dyn Trait` where it is (an `Rc<dyn Trait>`'s value):
            // through its method table too.
            Ty::Dyn(trait_def, _, _) => {
                let dest = self.temp(Ty::Unit);
                let target = self.new_block();
                self.terminate(Terminator::CallDyn {
                    trait_def: *trait_def,
                    method: crate::DYN_DROP_IN_PLACE,
                    args: vec![Operand::Copy(ptr.clone())],
                    dest: Place::local(dest),
                    target,
                });
                self.current = target;
            }
            Ty::Box(inner) => {
                let mut boxed = value.clone();
                boxed.projection.push(Projection::Deref);
                drop_part(self, boxed, (**inner).clone());
                // Then its block (one of `dyn Trait`, whose size isn't
                // known here, is left to the call's end).
                if !matches!(**inner, Ty::Dyn(..))
                    && let Some(free) = self.res.lang(LangItem::BoxFree)
                {
                    // The box's own address (a box is laid out as one).
                    let usize_ty = Ty::Int(IntTy::Usize);
                    let addr = self.rvalue_temp(
                        usize_ty.clone(),
                        Rvalue::Cast(Operand::Copy(value.clone()), usize_ty),
                    );
                    self.call_with(free, vec![(**inner).clone()], vec![addr], Ty::Unit);
                }
            }
            _ => {}
        }
        Ok(Operand::unit())
    }
}
