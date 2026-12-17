//! Assignments, operands and rvalues: arithmetic, normalization and casts.

use super::*;

impl Emitter<'_, '_> {
    pub(super) fn assign(&mut self, place: &Place, rvalue: &Rvalue) -> Result<()> {
        let ty = self.body.place_ty(place);
        match self.access(place)? {
            Access::None => Ok(()),
            Access::Local(w) => {
                self.rvalue(rvalue, &ty)?;
                self.emit(I::LocalSet(w));
                Ok(())
            }
            Access::Scalar { base, offset, s } => {
                self.emit(I::LocalGet(base));
                self.rvalue(rvalue, &ty)?;
                self.store(s, offset);
                Ok(())
            }
            Access::Memory {
                base,
                offset,
                layout,
            } => match rvalue {
                // `a + b` and the like on 128-bit integers, inline.
                Rvalue::Binary(..) | Rvalue::Unary(..) | Rvalue::Cast(..)
                    if self.wide_assign(rvalue, base, offset)? =>
                {
                    Ok(())
                }
                Rvalue::Use(op) => self.copy_operand_to(op, base, offset),
                // A string literal: its address in the module's memory, and
                // its length.
                Rvalue::StrLit(text) => {
                    let addr = self.calls.borrow_mut().intern_str(text);
                    self.emit(I::LocalGet(base));
                    self.emit(I::I32Const(addr as i32));
                    self.store(POINTER, offset);
                    self.emit(I::LocalGet(base));
                    self.emit(I::I32Const(text.len() as i32));
                    self.store(POINTER, offset + 4);
                    Ok(())
                }
                Rvalue::Duplicate(place) => {
                    self.copy_operand_to(&Operand::Copy(place.clone()), base, offset)
                }
                Rvalue::Aggregate(kind, fields) => {
                    self.aggregate(*kind, fields, base, offset, &layout)
                }
                // `&dyn Trait`: the pointer, then the type's method table.
                Rvalue::MakeDyn {
                    value,
                    ty,
                    trait_def,
                } => {
                    let vtable = self.calls.borrow_mut().vtable(*trait_def, ty)?;
                    self.emit(I::LocalGet(base));
                    // An `Rc<T>` becoming an `Rc<dyn Trait>`: the pointer
                    // it holds (its only field).
                    if let Operand::Copy(place) = value
                        && let Access::Memory {
                            base: from,
                            offset: at,
                            ..
                        } = self.access(place)?
                    {
                        self.emit(I::LocalGet(from));
                        self.load(POINTER, at);
                    } else {
                        self.operand(value)?;
                    }
                    self.store(POINTER, offset);
                    self.emit(I::LocalGet(base));
                    self.emit(I::I32Const(vtable as i32));
                    self.store(POINTER, offset + 4);
                    Ok(())
                }
                // `&*b` for a `b: Box<dyn Trait>` (or a `&dyn Trait`): the
                // same pointer and method table.
                Rvalue::Ref(_, p) if p.projection.last() == Some(&Projection::Deref) => {
                    let prefix = Place {
                        local: p.local,
                        projection: p.projection[..p.projection.len() - 1].to_vec(),
                    };
                    self.copy_operand_to(&Operand::Copy(prefix), base, offset)
                }
                // `&(*p).inner` for a `p: &Path`, a struct that only wraps
                // an unsized value: the same address and length. Or
                // `&(*b).value` for a `b: &RcBox<dyn Trait>`, a struct
                // ending in one: the field's address, the same method table.
                Rvalue::Ref(_, p)
                    if p.projection.len() >= 2
                        && matches!(
                            p.projection[p.projection.len() - 2..],
                            [Projection::Deref, Projection::Field { .. }]
                        )
                        && {
                            let prefix = Place {
                                local: p.local,
                                projection: p.projection[..p.projection.len() - 2].to_vec(),
                            };
                            match self.body.place_ty(&prefix) {
                                Ty::Ref(_, inner) | Ty::Box(inner) => {
                                    self.lcx.unsized_core(&inner).is_some()
                                        && matches!(*inner, Ty::Adt(..))
                                }
                                _ => false,
                            }
                        } =>
                {
                    let prefix = Place {
                        local: p.local,
                        projection: p.projection[..p.projection.len() - 2].to_vec(),
                    };
                    let (Ty::Ref(_, inner) | Ty::Box(inner)) = self.body.place_ty(&prefix) else {
                        unreachable!("matched above")
                    };
                    let Some(Projection::Field { name, .. }) = p.projection.last() else {
                        unreachable!("matched above")
                    };
                    // (A struct only wrapping a `str` holds it at 0.)
                    let at = match self.lcx.adts.dyn_tail(&inner) {
                        Some(_) => {
                            self.lcx
                                .layout(&inner)?
                                .field(None, name)
                                .ok_or("reads an unknown field")?
                                .0
                        }
                        None => 0,
                    };
                    self.copy_operand_to(&Operand::Copy(prefix), base, offset)?;
                    if at != 0 {
                        self.emit(I::LocalGet(base));
                        self.emit(I::LocalGet(base));
                        self.load(POINTER, offset);
                        self.emit(I::I32Const(at as i32));
                        self.emit(I::I32Add);
                        self.store(POINTER, offset);
                    }
                    Ok(())
                }
                _ => Err("computes a struct in a way it can't compile yet".to_owned()),
            },
        }
    }

    /// Builds a struct, variant or tuple at `base` + `offset`.
    pub(super) fn aggregate(
        &mut self,
        kind: AggregateKind,
        fields: &[(String, Operand)],
        base: u32,
        offset: u32,
        layout: &TyLayout,
    ) -> Result<()> {
        let variant = match kind {
            AggregateKind::Variant(_, index) => {
                self.emit(I::LocalGet(base));
                self.emit(I::I32Const(index as i32));
                self.store(
                    Scalar::I32 {
                        signed: false,
                        bits: 32,
                    },
                    offset,
                );
                Some(index)
            }
            _ => None,
        };
        for (name, op) in fields {
            let (at, ty) = layout
                .field_at(variant, name)
                .ok_or("builds a value with an unknown field")?;
            match self.class(&ty)? {
                Class::None => {}
                Class::Scalar(s) => {
                    self.emit(I::LocalGet(base));
                    self.operand(op)?;
                    self.store(s, offset + at);
                }
                Class::Memory(_) => self.copy_operand_to(op, base, offset + at)?,
            }
        }
        Ok(())
    }

    pub(super) fn operand_scalar(&self, op: &Operand) -> Result<Option<Scalar>> {
        self.scalar_of(&self.body.operand_ty(op))
    }

    /// Pushes a number-like operand's value.
    /// Sends one log argument to the host: its kind, and its 64 bits.
    pub(super) fn log_arg(
        &mut self,
        a: &Operand,
        kind: oxeon_syntax::format::ArgKind,
    ) -> Result<()> {
        use oxeon_syntax::format::ArgKind as K;
        let arg = self.calls.borrow_mut().import("log_arg");
        self.emit(I::I32Const(kind.code() as i32));
        self.operand(a)?;
        match kind {
            K::I64 | K::U64 | K::Entity | K::Str | K::TextBytes => {}
            // Pointer-sized integers are 32 bits here.
            K::Isize => self.emit(I::I64ExtendI32S),
            K::F32 => {
                self.emit(I::I32ReinterpretF32);
                self.emit(I::I64ExtendI32U);
            }
            K::F64 => self.emit(I::I64ReinterpretF64),
            _ => self.emit(I::I64ExtendI32U),
        }
        self.emit(I::Call(arg));
        Ok(())
    }

    pub(super) fn operand(&mut self, op: &Operand) -> Result<()> {
        match op {
            Operand::Copy(place) => match self.access(place)? {
                Access::None => {}
                Access::Local(w) => self.emit(I::LocalGet(w)),
                Access::Scalar { base, offset, s } => {
                    self.emit(I::LocalGet(base));
                    self.load(s, offset);
                }
                Access::Memory { .. } => {
                    return Err("uses a struct where a number is expected".to_owned());
                }
            },
            Operand::Const(c) => {
                let Some(s) = self.scalar_of(&c.ty)? else {
                    return Ok(());
                };
                match c.value {
                    ConstValue::Int(v) => self.int_const(s, v),
                    ConstValue::Float(v) => match s {
                        Scalar::F32 => self.emit(I::F32Const((v as f32).into())),
                        Scalar::F64 => self.emit(I::F64Const(v.into())),
                        _ => return Err("uses a float literal as an integer".to_owned()),
                    },
                    ConstValue::Unit => {}
                }
            }
        }
        Ok(())
    }

    /// Pushes a call argument: its value, or for a struct, enum or tuple the
    /// address of a fresh copy.
    pub(super) fn argument(&mut self, op: &Operand) -> Result<()> {
        // A lent query: its rows and count ([`ParamRepr::Query`]), laid
        // out as the parameter's type says, or the callee would read the
        // wrong columns or past a row.
        if let Some((rows, count)) = self.lent_query(op) {
            self.check_lent(op)?;
            self.emit(I::LocalGet(rows));
            self.emit(I::LocalGet(count));
            return Ok(());
        }
        match self.class(&self.body.operand_ty(op))? {
            Class::Memory(layout) => {
                let slot = self.alloc(&layout);
                self.copy_operand_to(op, self.fp, slot)?;
                self.push_address(self.fp, slot);
                Ok(())
            }
            _ => self.operand(op),
        }
    }

    /// Loads the rows and count of the `&Query` in memory `rvalue` names
    /// (`&*env.0`, [`super::lend_queries`]) into `local`'s.
    pub(super) fn load_query(&mut self, local: usize, rvalue: &Rvalue) -> Result<()> {
        let Repr::Query { rows, count, .. } = self.reprs[local] else {
            unreachable!("a loaded query has a query's repr")
        };
        let mut place = match rvalue {
            Rvalue::Ref(_, p) | Rvalue::Use(Operand::Copy(p)) => p.clone(),
            _ => unreachable!("a loaded query is a reborrow or a copy"),
        };
        // (`&*env.0` names the `&Query` in memory by its `*`; `&env.0`, a
        // query a `move` closure holds, by itself.)
        if matches!(rvalue, Rvalue::Ref(..)) && place.projection.last() == Some(&Projection::Deref)
        {
            place.projection.pop();
        }
        let Access::Memory { base, offset, .. } = self.access(&place)? else {
            return Err("lends a query it can't address".to_owned());
        };
        for (w, at) in [(rows, 0), (count, 4)] {
            self.emit(I::LocalGet(base));
            self.load(POINTER, offset + at);
            self.emit(I::LocalSet(w));
        }
        Ok(())
    }

    /// Writes `&Query` local `local`'s own locals ([`super::lend_queries`])
    /// from the lent query `rvalue` names: another's locals (`&*q`, `copy
    /// q`, `&q`) or a `&Query` in memory, checked against `local`'s type.
    pub(super) fn copy_query(&mut self, local: usize, rvalue: &Rvalue) -> Result<()> {
        let Repr::Query {
            rows, count, query, ..
        } = self.reprs[local].clone()
        else {
            unreachable!("an owned query has a query's repr")
        };
        let src = match rvalue {
            Rvalue::Ref(_, p) | Rvalue::Use(Operand::Copy(p)) => p,
            _ => return Err("assigns a lent query it can't follow (an internal error)".to_owned()),
        };
        let unlaid = || {
            format!(
                "lends a query whose rows aren't laid out as `{}`'s (an internal error)",
                self.body.locals[local].ty.display(self.lcx.res)
            )
        };
        if (src.projection.is_empty() || src.projection == [Projection::Deref])
            && let Repr::Query {
                rows: r,
                count: c,
                query: q,
            } = &self.reprs[src.local.index()]
        {
            if !crate::candidates::same_rows(q, &query) {
                return Err(unlaid());
            }
            let (r, c) = (*r, *c);
            for (from, to) in [(r, rows), (c, count)] {
                self.emit(I::LocalGet(from));
                self.emit(I::LocalSet(to));
            }
            return Ok(());
        }
        let Some(stored) = super::stored_query(self.body, rvalue) else {
            return Err("assigns a lent query it can't follow (an internal error)".to_owned());
        };
        match crate::candidates::lent_query(self.lcx, &stored) {
            Some(Ok(source)) if crate::candidates::same_rows(&source, &query) => {}
            Some(Err(e)) => return Err(e),
            _ => return Err(unlaid()),
        }
        self.load_query(local, rvalue)
    }

    /// The lent query `rvalue` borrows (`&*q`, `&q`) into `place`, a
    /// `&Query` in memory (a function's result, a field), if it does.
    pub(super) fn lent_source(&self, place: &Place, rvalue: &Rvalue) -> Option<Operand> {
        let Rvalue::Ref(_, p) = rvalue else {
            return None;
        };
        if !(p.projection.is_empty() || p.projection == [Projection::Deref])
            || !matches!(self.reprs[p.local.index()], Repr::Query { .. })
            || crate::candidates::lent_query(self.lcx, &self.body.place_ty(place)).is_none()
        {
            return None;
        }
        Some(Operand::Copy(Place {
            local: p.local,
            projection: Vec::new(),
        }))
    }

    /// Stores the lent query `op` into `place` in memory, checked against
    /// `place`'s type as well as `op`'s.
    pub(super) fn store_query_at(&mut self, place: &Place, op: &Operand) -> Result<()> {
        let Operand::Copy(p) = op else {
            unreachable!("a lent query is a place")
        };
        let Repr::Query { query, .. } = &self.reprs[p.local.index()] else {
            unreachable!("a lent query has a query's repr")
        };
        let ty = self.body.place_ty(place);
        match crate::candidates::lent_query(self.lcx, &ty) {
            Some(Ok(lent)) if crate::candidates::same_rows(query, &lent) => {}
            Some(Err(e)) => return Err(e),
            _ => {
                return Err(format!(
                    "lends a query whose rows aren't laid out as `{}`'s (an internal error)",
                    ty.display(self.lcx.res)
                ));
            }
        }
        let Access::Memory { base, offset, .. } = self.access(place)? else {
            return Err("stores a lent query where it can't address".to_owned());
        };
        self.store_query(op, base, offset)
    }

    /// Pushes the address a call writes its result in memory to: `dest`'s,
    /// or for a lent query's own locals a frame slot, returned, which
    /// [`Self::load_result`] loads them from after the call.
    pub(super) fn push_result_address(&mut self, dest: &Place) -> Result<Option<u32>> {
        if dest.projection.is_empty()
            && matches!(self.reprs[dest.local.index()], Repr::Query { .. })
        {
            let slot = self.alloc_bytes(8, 4);
            self.push_address(self.fp, slot);
            return Ok(Some(slot));
        }
        let Access::Memory { base, offset, .. } = self.access(dest)? else {
            return Err("returns a struct into a place it can't address".to_owned());
        };
        self.push_address(base, offset);
        Ok(None)
    }

    /// Loads a lent query a call returned into `dest`'s own locals, from
    /// the slot [`Self::push_result_address`] gave. (The callee checked
    /// its rows against its result's type, which is `dest`'s.)
    pub(super) fn load_result(&mut self, dest: &Place, slot: Option<u32>) {
        let Some(slot) = slot else {
            return;
        };
        let Repr::Query { rows, count, .. } = self.reprs[dest.local.index()] else {
            unreachable!("a query result has a query's repr")
        };
        for (w, at) in [(rows, 0), (count, 4)] {
            self.emit(I::LocalGet(self.fp));
            self.load(POINTER, slot + at);
            self.emit(I::LocalSet(w));
        }
    }

    /// Stores a lent query's rows and count (a `&Query` operand, or the
    /// system's own query a `move` closure takes) at `offset` from `dst`:
    /// a closure capturing it.
    pub(super) fn store_query(&mut self, op: &Operand, dst: u32, offset: u32) -> Result<()> {
        let (rows, count) = self
            .lent_query(op)
            .or_else(|| self.held_query(op))
            .expect("a lent query");
        self.check_lent(op)?;
        for (w, at) in [(rows, 0), (count, 4)] {
            self.emit(I::LocalGet(dst));
            self.emit(I::LocalGet(w));
            self.store(POINTER, offset + at);
        }
        Ok(())
    }

    /// Checks that the lent query `op`'s rows are laid out as its type's
    /// ([`crate::candidates::lent_query`]): whoever reads them by that
    /// type can't read the wrong columns or past a row.
    fn check_lent(&self, op: &Operand) -> Result<()> {
        let Operand::Copy(p) = op else {
            unreachable!("a lent query is a place")
        };
        let Repr::Query { query, .. } = &self.reprs[p.local.index()] else {
            unreachable!("a lent query has a query's repr")
        };
        // (A query by value is checked as a `&Query`, as it's held.)
        let ty = match self.body.operand_ty(op) {
            ty @ Ty::Query(..) => Ty::Ref(false, Box::new(ty)),
            ty => ty,
        };
        let expected = crate::candidates::lent_query(self.lcx, &ty);
        match expected {
            Some(Ok(lent)) if crate::candidates::same_rows(query, &lent) => Ok(()),
            Some(Err(e)) => Err(e),
            _ => Err(format!(
                "lends a query whose rows aren't laid out as `{}`'s (an internal error)",
                self.body.operand_ty(op).display(self.lcx.res)
            )),
        }
    }

    /// The rows and count locals of a query operand by value (the
    /// system's own, moved into a closure, which holds it as a `&Query`;
    /// or one a `move` closure holds, `*q`, moved on into another).
    pub(super) fn held_query(&self, op: &Operand) -> Option<(u32, u32)> {
        let Operand::Copy(p) = op else {
            return None;
        };
        if !(p.projection.is_empty() || p.projection == [Projection::Deref])
            || !matches!(self.body.place_ty(p), Ty::Query(..))
        {
            return None;
        }
        match &self.reprs[p.local.index()] {
            Repr::Query { rows, count, .. } => Some((*rows, *count)),
            _ => None,
        }
    }

    /// The rows and count locals of a `&Query` operand
    /// ([`crate::candidates::lent_query`]).
    pub(super) fn lent_query(&self, op: &Operand) -> Option<(u32, u32)> {
        let Operand::Copy(p) = op else {
            return None;
        };
        match (&self.reprs[p.local.index()], p.projection.is_empty()) {
            (Repr::Query { rows, count, .. }, true)
                if matches!(self.body.locals[p.local.index()].ty, Ty::Ref(..)) =>
            {
                Some((*rows, *count))
            }
            _ => None,
        }
    }

    pub(super) fn int_const(&mut self, s: Scalar, v: u128) {
        match s {
            Scalar::I32 { .. } => self.emit(I::I32Const(v as u32 as i32)),
            Scalar::I64 { .. } => self.emit(I::I64Const(v as u64 as i64)),
            Scalar::F32 => self.emit(I::F32Const((v as f32).into())),
            Scalar::F64 => self.emit(I::F64Const((v as f64).into())),
        }
    }

    /// Pushes the rvalue's value, of the number-like type `ty`.
    pub(super) fn rvalue(&mut self, rvalue: &Rvalue, ty: &Ty) -> Result<()> {
        match rvalue {
            Rvalue::Use(op) => self.operand(op),
            Rvalue::Duplicate(place) => self.operand(&Operand::Copy(place.clone())),
            Rvalue::StrLit(_) => Err("uses a string literal as a number".to_owned()),
            // `b"hi"`: the address of its bytes.
            Rvalue::BytesLit(bytes) => {
                let addr = self.calls.borrow_mut().intern_bytes(bytes);
                self.emit(I::I32Const(addr as i32));
                Ok(())
            }
            Rvalue::FnPointer(f) => {
                let slot = self.calls.borrow_mut().fn_pointer(f)?;
                self.emit(I::I32Const(slot as i32));
                Ok(())
            }
            // `a < b` on 128-bit integers, inline.
            Rvalue::Binary(op, a, b) if self.wide_compare(*op, a, b)? => Ok(()),
            Rvalue::Binary(op, a, b) => {
                let s = self.operand_scalar(a)?.ok_or("does arithmetic on `()`")?;
                let rhs = self.operand_scalar(b)?;
                self.operand(a)?;
                self.operand(b)?;
                self.arith(*op, s, rhs)
            }
            Rvalue::Unary(op, a) => {
                let s = self.operand_scalar(a)?.ok_or("negates `()`")?;
                match op {
                    UnaryOp::Neg => match s {
                        Scalar::F32 => {
                            self.operand(a)?;
                            self.emit(I::F32Neg);
                        }
                        Scalar::F64 => {
                            self.operand(a)?;
                            self.emit(I::F64Neg);
                        }
                        Scalar::I32 { .. } => {
                            self.emit(I::I32Const(0));
                            self.operand(a)?;
                            self.emit(I::I32Sub);
                            self.normalize(s);
                        }
                        Scalar::I64 { .. } => {
                            self.emit(I::I64Const(0));
                            self.operand(a)?;
                            self.emit(I::I64Sub);
                        }
                    },
                    UnaryOp::Not => {
                        self.operand(a)?;
                        match s {
                            Scalar::I32 { bits: 1, .. } => self.emit(I::I32Eqz),
                            Scalar::I32 { .. } => {
                                self.emit(I::I32Const(-1));
                                self.emit(I::I32Xor);
                                self.normalize(s);
                            }
                            Scalar::I64 { .. } => {
                                self.emit(I::I64Const(-1));
                                self.emit(I::I64Xor);
                            }
                            _ => return Err("uses `!` on a float".to_owned()),
                        }
                    }
                    UnaryOp::Deref => return Err("dereferences a pointer".to_owned()),
                }
                Ok(())
            }
            // `x as u64` for a 128-bit `x`: its low half.
            Rvalue::Cast(op, to) if self.wide_narrow(op, to)? => Ok(()),
            Rvalue::Cast(op, to) => {
                let from = self.operand_scalar(op)?.ok_or("casts `()`")?;
                let to = self.scalar_of(to)?.ok_or("casts to `()`")?;
                self.operand(op)?;
                self.cast(from, to);
                Ok(())
            }
            Rvalue::Ref(_, place) => match self.access(place)? {
                Access::Scalar { base, offset, .. } | Access::Memory { base, offset, .. } => {
                    self.push_address(base, offset);
                    Ok(())
                }
                Access::Local(_) => Err("takes a reference to a local number".to_owned()),
                // A reference to a value of no size (`()`, a function item):
                // any address does, as nothing is read through it.
                Access::None => {
                    self.emit(I::I32Const(1));
                    Ok(())
                }
            },
            Rvalue::Discriminant(place) => match self.access(place)? {
                Access::Memory { base, offset, .. } => {
                    self.emit(I::LocalGet(base));
                    self.load(
                        Scalar::I32 {
                            signed: false,
                            bits: 32,
                        },
                        offset,
                    );
                    Ok(())
                }
                _ => Err("matches on something that isn't an enum".to_owned()),
            },
            Rvalue::Aggregate(..) | Rvalue::MakeDyn { .. } => {
                Err("builds a struct in a number context".to_owned())
            }
            Rvalue::QueryLen(q) => {
                let Repr::Query { count, .. } = self.reprs[q.index()] else {
                    return Err("uses a query that isn't a parameter".to_owned());
                };
                self.emit(I::LocalGet(count));
                Ok(())
            }
            Rvalue::QueryItem {
                query, index, item, ..
            } => {
                let Repr::Query {
                    rows, query: ref q, ..
                } = self.reprs[query.index()]
                else {
                    return Err("uses a query that isn't a parameter".to_owned());
                };
                let (row_size, offset) = (q.row_size, q.offsets[*item]);
                self.emit(I::LocalGet(rows));
                self.operand(index)?;
                self.emit(I::I32Const(row_size as i32));
                self.emit(I::I32Mul);
                self.emit(I::I32Add);
                if offset != 0 {
                    self.emit(I::I32Const(offset as i32));
                    self.emit(I::I32Add);
                }
                debug_assert!(matches!(ty, Ty::Ref(..)));
                Ok(())
            }
        }
    }

    // ---- Instructions ------------------------------------------------------------

    /// The operator for two operands on the stack, both of type `s` (the
    /// right side of a shift may differ, as `rhs`).
    pub(super) fn arith(&mut self, op: BinaryOp, s: Scalar, rhs: Option<Scalar>) -> Result<()> {
        use BinaryOp::*;
        if matches!(op, Shl | Shr)
            && let Some(r) = rhs
            && r.val_type() != s.val_type()
        {
            match (s.val_type(), r.val_type()) {
                (ValType::I64, ValType::I32) => self.emit(I::I64ExtendI32U),
                (ValType::I32, ValType::I64) => self.emit(I::I32WrapI64),
                _ => return Err("shifts by a float".to_owned()),
            }
        }
        let signed = s.signed();
        let pick = |s_op: I<'static>, u_op: I<'static>| if signed { s_op } else { u_op };
        let i = match (s, op) {
            (Scalar::I32 { .. }, Add) => I::I32Add,
            (Scalar::I32 { .. }, Sub) => I::I32Sub,
            (Scalar::I32 { .. }, Mul) => I::I32Mul,
            (Scalar::I32 { .. }, Div) => pick(I::I32DivS, I::I32DivU),
            (Scalar::I32 { .. }, Rem) => pick(I::I32RemS, I::I32RemU),
            (Scalar::I32 { .. }, BitAnd) => I::I32And,
            (Scalar::I32 { .. }, BitOr) => I::I32Or,
            (Scalar::I32 { .. }, BitXor) => I::I32Xor,
            (Scalar::I32 { .. }, Shl) => I::I32Shl,
            (Scalar::I32 { .. }, Shr) => pick(I::I32ShrS, I::I32ShrU),
            (Scalar::I32 { .. }, Eq) => I::I32Eq,
            (Scalar::I32 { .. }, Ne) => I::I32Ne,
            (Scalar::I32 { .. }, Lt) => pick(I::I32LtS, I::I32LtU),
            (Scalar::I32 { .. }, Le) => pick(I::I32LeS, I::I32LeU),
            (Scalar::I32 { .. }, Gt) => pick(I::I32GtS, I::I32GtU),
            (Scalar::I32 { .. }, Ge) => pick(I::I32GeS, I::I32GeU),
            (Scalar::I64 { .. }, Add) => I::I64Add,
            (Scalar::I64 { .. }, Sub) => I::I64Sub,
            (Scalar::I64 { .. }, Mul) => I::I64Mul,
            (Scalar::I64 { .. }, Div) => pick(I::I64DivS, I::I64DivU),
            (Scalar::I64 { .. }, Rem) => pick(I::I64RemS, I::I64RemU),
            (Scalar::I64 { .. }, BitAnd) => I::I64And,
            (Scalar::I64 { .. }, BitOr) => I::I64Or,
            (Scalar::I64 { .. }, BitXor) => I::I64Xor,
            (Scalar::I64 { .. }, Shl) => I::I64Shl,
            (Scalar::I64 { .. }, Shr) => pick(I::I64ShrS, I::I64ShrU),
            (Scalar::I64 { .. }, Eq) => I::I64Eq,
            (Scalar::I64 { .. }, Ne) => I::I64Ne,
            (Scalar::I64 { .. }, Lt) => pick(I::I64LtS, I::I64LtU),
            (Scalar::I64 { .. }, Le) => pick(I::I64LeS, I::I64LeU),
            (Scalar::I64 { .. }, Gt) => pick(I::I64GtS, I::I64GtU),
            (Scalar::I64 { .. }, Ge) => pick(I::I64GeS, I::I64GeU),
            (Scalar::F32, Add) => I::F32Add,
            (Scalar::F32, Sub) => I::F32Sub,
            (Scalar::F32, Mul) => I::F32Mul,
            (Scalar::F32, Div) => I::F32Div,
            (Scalar::F32, Eq) => I::F32Eq,
            (Scalar::F32, Ne) => I::F32Ne,
            (Scalar::F32, Lt) => I::F32Lt,
            (Scalar::F32, Le) => I::F32Le,
            (Scalar::F32, Gt) => I::F32Gt,
            (Scalar::F32, Ge) => I::F32Ge,
            (Scalar::F64, Add) => I::F64Add,
            (Scalar::F64, Sub) => I::F64Sub,
            (Scalar::F64, Mul) => I::F64Mul,
            (Scalar::F64, Div) => I::F64Div,
            (Scalar::F64, Eq) => I::F64Eq,
            (Scalar::F64, Ne) => I::F64Ne,
            (Scalar::F64, Lt) => I::F64Lt,
            (Scalar::F64, Le) => I::F64Le,
            (Scalar::F64, Gt) => I::F64Gt,
            (Scalar::F64, Ge) => I::F64Ge,
            _ => {
                return Err(format!(
                    "uses an operator on `{}` it can't compile yet",
                    scalar_name(s)
                ));
            }
        };
        self.emit(i);
        if matches!(op, Add | Sub | Mul | Shl) {
            self.normalize(s);
        }
        Ok(())
    }

    /// Keeps 8- and 16-bit integers in range after arithmetic: they live in
    /// 32-bit WebAssembly values and wrap like Rust's release builds.
    pub(super) fn normalize(&mut self, s: Scalar) {
        match s {
            Scalar::I32 {
                signed: true,
                bits: 8,
            } => self.emit(I::I32Extend8S),
            Scalar::I32 {
                signed: true,
                bits: 16,
            } => self.emit(I::I32Extend16S),
            Scalar::I32 {
                signed: false,
                bits: 8,
            } => {
                self.emit(I::I32Const(0xFF));
                self.emit(I::I32And);
            }
            Scalar::I32 {
                signed: false,
                bits: 16,
            } => {
                self.emit(I::I32Const(0xFFFF));
                self.emit(I::I32And);
            }
            _ => {}
        }
    }

    /// `as` conversions; floats to integers saturate, like Rust's.
    pub(super) fn cast(&mut self, from: Scalar, to: Scalar) {
        use Scalar::*;
        match (from, to) {
            (I32 { .. }, I32 { .. }) => {}
            (I64 { .. }, I64 { .. }) | (F32, F32) | (F64, F64) => {}
            (I32 { signed, .. }, I64 { .. }) => self.emit(if signed {
                I::I64ExtendI32S
            } else {
                I::I64ExtendI32U
            }),
            (I64 { .. }, I32 { .. }) => self.emit(I::I32WrapI64),
            (I32 { signed, .. }, F32) => self.emit(if signed {
                I::F32ConvertI32S
            } else {
                I::F32ConvertI32U
            }),
            (I32 { signed, .. }, F64) => self.emit(if signed {
                I::F64ConvertI32S
            } else {
                I::F64ConvertI32U
            }),
            (I64 { signed }, F32) => self.emit(if signed {
                I::F32ConvertI64S
            } else {
                I::F32ConvertI64U
            }),
            (I64 { signed }, F64) => self.emit(if signed {
                I::F64ConvertI64S
            } else {
                I::F64ConvertI64U
            }),
            (F32, I32 { signed, .. }) => self.emit(if signed {
                I::I32TruncSatF32S
            } else {
                I::I32TruncSatF32U
            }),
            (F64, I32 { signed, .. }) => self.emit(if signed {
                I::I32TruncSatF64S
            } else {
                I::I32TruncSatF64U
            }),
            (F32, I64 { signed }) => self.emit(if signed {
                I::I64TruncSatF32S
            } else {
                I::I64TruncSatF32U
            }),
            (F64, I64 { signed }) => self.emit(if signed {
                I::I64TruncSatF64S
            } else {
                I::I64TruncSatF64U
            }),
            (F32, F64) => self.emit(I::F64PromoteF32),
            (F64, F32) => self.emit(I::F32DemoteF64),
        }
        if matches!(to, I32 { bits: 8 | 16, .. }) {
            self.normalize(to);
        }
    }
}
