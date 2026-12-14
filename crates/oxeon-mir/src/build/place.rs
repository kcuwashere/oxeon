//! Places: fields, indexing, slices and dereferences.

use super::*;

impl Builder<'_> {
    /// The place an assignment writes to (an indexed `Vec` is borrowed
    /// mutably for it).
    pub(super) fn place_for_write(&mut self, e: &ast::Expr) -> Result<Place> {
        let saved = std::mem::replace(&mut self.writing, true);
        let place = self.place(e);
        self.writing = saved;
        place
    }

    /// The place an expression denotes: a variable, `(*p).field`, `*p`.
    pub(super) fn place(&mut self, e: &ast::Expr) -> Result<Place> {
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
                    if self.res.def(def).kind == DefKind::Static {
                        let ty = self.ty(e)?;
                        return Ok(self.static_place(def, ty));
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
                // `rc.0`: through `Deref` first. A generic `t.v` (`T:
                // Deref<Target = N>`) whose `T` is a reference or a box here
                // was dereferenced above already.
                if let Some(mut steps) = self.deref_steps(name.span) {
                    while steps.len() > 1 && matches!(steps[0], Ty::Ref(..) | Ty::Box(_)) {
                        steps.remove(0);
                    }
                    let mutable = self.writing;
                    place = self.deref_through(place, &steps, mutable)?;
                }
                place.projection.push(Projection::Field {
                    name: name.name.clone(),
                    ty: self.ty(e)?,
                });
                Ok(place)
            }
            // `grid[(x, y)]` on a type with `Index`.
            ExprKind::Index { expr, index }
                if self.types.operator_methods.contains_key(&e.span) =>
            {
                self.index_trait_place(e, expr, index)
            }
            // `s[..n]` as a place (`s[..n].trim()` borrows it): the slice
            // behind a reference to it.
            ExprKind::Index { expr, index }
                if matches!(index.kind, ExprKind::Range { .. })
                    && self.deref_steps(e.span).is_none() =>
            {
                let mutable = self.writing;
                let ty = Ty::Ref(mutable, Box::new(self.ty(e)?));
                let r = self.range_slice(expr, index, mutable, ty.clone())?;
                let t = self.temp(ty);
                self.assign(Place::local(t), Rvalue::Use(r));
                let mut place = Place::local(t);
                place.projection.push(Projection::Deref);
                Ok(place)
            }
            ExprKind::Index { expr, index } => match self.deref_steps(e.span) {
                // `cell.borrow()[0]`: the `Vec` it dereferences to.
                Some(steps) => self.deref_index_place(expr, index, &steps),
                None => self.index_place(expr, index),
            },
            // `*rc`: `*Deref::deref(&rc)` (`deref_mut` where it's changed).
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } if self.types.overloaded_derefs.contains_key(&e.span) => {
                let steps = self.deref_steps(e.span).expect("checked above");
                let place = self.place_or_temp(expr)?;
                let mutable = self.writing;
                self.deref_through(place, &steps, mutable)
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

    /// The types a dereference through `Deref` at `span` goes through, in
    /// this instance of the function.
    pub(super) fn deref_steps(&self, span: oxeon_diagnostics::Span) -> Option<Vec<Ty>> {
        let steps = self.types.overloaded_derefs.get(&span)?;
        Some(
            steps
                .iter()
                .map(|t| self.types.normalize(&t.subst(&self.subst)))
                .collect(),
        )
    }

    /// `place` dereferenced through `Deref` (or `DerefMut`, if `mutable`)
    /// along `steps`: each type, then what dereferencing it gives.
    pub(super) fn deref_through(
        &mut self,
        mut place: Place,
        steps: &[Ty],
        mutable: bool,
    ) -> Result<Place> {
        let (lang, name) = if mutable {
            (LangItem::DerefMut, "deref_mut")
        } else {
            (LangItem::Deref, "deref")
        };
        let tr = self
            .res
            .lang(lang)
            .ok_or("uses `Deref`, which is missing")?;
        let method = self.method_of(tr, name)?;
        for pair in steps.windows(2) {
            let (from, to) = (&pair[0], &pair[1]);
            let arg = self.temp(Ty::Ref(mutable, Box::new(from.clone())));
            self.assign(Place::local(arg), Rvalue::Ref(mutable, place));
            let ref_ty = Ty::Ref(mutable, Box::new(to.clone()));
            let r = self.call_with(
                method,
                vec![from.clone()],
                vec![Operand::Copy(Place::local(arg))],
                ref_ty.clone(),
            );
            let t = self.temp(ref_ty);
            self.assign(Place::local(t), Rvalue::Use(r));
            place = Place::local(t);
            place.projection.push(Projection::Deref);
        }
        Ok(place)
    }

    /// The place a method's receiver is at: for a `&mut self` method
    /// (`mutable`), what it's reached through is borrowed mutably too
    /// (`cell.borrow_mut().items.push(x)` goes through `deref_mut`).
    pub(super) fn receiver_place(&mut self, receiver: &ast::Expr, mutable: bool) -> Result<Place> {
        let is_place = matches!(
            super::expr::strip_parens(receiver).kind,
            ExprKind::Field { .. }
                | ExprKind::Index { .. }
                | ExprKind::Unary {
                    op: UnaryOp::Deref,
                    ..
                }
        );
        if !(mutable && is_place) {
            return self.place_or_temp(receiver);
        }
        let saved = std::mem::replace(&mut self.writing, true);
        let place = self.place_or_temp(receiver);
        self.writing = saved;
        place
    }

    /// An index's value (`w[0]` in `v[w[0]] = x`): read, whatever is done
    /// with the place it picks, into a temporary when it's behind a
    /// reference (`a[a[0]] += 1`),
    /// as Rust's MIR does, so the borrow it's read through ends before what
    /// is indexed is borrowed mutably.
    pub(super) fn index_value(&mut self, index: &ast::Expr) -> Result<Operand> {
        let saved = std::mem::replace(&mut self.writing, false);
        let i = self.expr(index);
        self.writing = saved;
        Ok(self.read_now(i?))
    }

    /// `v` read into a temporary, when it's a place reached through a
    /// projection (`*r`, `s.x`), so a later borrow of where it's read from
    /// doesn't conflict with reading it.
    pub(super) fn read_now(&mut self, v: Operand) -> Operand {
        match v {
            Operand::Copy(p) if !p.projection.is_empty() => {
                let ty = self.operand_type(&Operand::Copy(p.clone()));
                Operand::Copy(Place::local(self.temp_of(ty, Operand::Copy(p))))
            }
            v => v,
        }
    }

    /// The place for `e`, or a temporary holding its value.
    pub(super) fn place_or_temp(&mut self, e: &ast::Expr) -> Result<Place> {
        let is_place = match &e.kind {
            ExprKind::Path(path) => self.path_def(path).is_some_and(|d| {
                self.vars.contains_key(&d)
                    || self.captured.contains_key(&d)
                    || self.res.def(d).kind == DefKind::Static
            }),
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
        // A value made here isn't written through, whatever is done with
        // its place (`*c.borrow_mut() = x` borrows `c` shared).
        let saved = std::mem::replace(&mut self.writing, false);
        let v = self.expr(e);
        self.writing = saved;
        let v = v?;
        let t = match self.extended.get(&e.span) {
            // Dropped with the `let`'s variable, not at the statement's end.
            Some(&depth) => {
                let t = self.new_local_unscoped(ty.clone(), None);
                if self.drop_cx().needs_drop(&ty, true)
                    && let Some(scope) = self.drop_scopes.get_mut(depth)
                {
                    scope.push(t);
                }
                t
            }
            None => self.temp(ty),
        };
        self.assign(Place::local(t), Rvalue::Use(v));
        Ok(Place::local(t))
    }

    /// Arrays up to this long are compared, cloned, hashed and printed
    /// element by element, inline; longer ones in a loop (or through the
    /// library's functions on slices), so the code doesn't grow with them.
    pub(super) const UNROLLED_ARRAY: u64 = 16;

    /// An array's length, when it's known.
    pub(super) fn array_len(n: u64) -> Result<u64> {
        if n == oxeon_types::check::ARRAY_LEN_UNKNOWN {
            return Err("uses an array whose length isn't known".to_owned());
        }
        Ok(n)
    }

    /// A place holding a `&[T]` of the `n` elements of the array in
    /// `place`.
    pub(super) fn array_as_slice(&mut self, place: Place, elem: &Ty, n: u64) -> Place {
        let arr_ty = Ty::Array(Box::new(elem.clone()), n);
        let r = self.rvalue_temp(Ty::Ref(false, Box::new(arr_ty)), Rvalue::Ref(false, place));
        let len = Self::int_const(Ty::Int(IntTy::Usize), n as u128);
        let Operand::Copy(slice) = self.slice_value(r, len, elem.clone(), false) else {
            unreachable!("temps are places")
        };
        slice
    }

    /// A loop over the elements of the array in `place` (of `n` `elem`s):
    /// `body` gets the place of each, behind a reference (`&mut` when
    /// `mutable`), and its index.
    pub(super) fn each_element(
        &mut self,
        place: Place,
        elem: &Ty,
        n: u64,
        mutable: bool,
        body: impl FnMut(&mut Self, Place, Operand) -> Result<()>,
    ) -> Result<()> {
        let kind = StatementKind::Temp;
        self.elements_as(place, elem, n, mutable, kind, body)
    }

    /// A loop that fills the new array `arr` (of `n` `elem`s): `body` gets
    /// each element's place, behind a `&mut`, and its index. What `arr` held
    /// before (in an earlier turn of a loop) is gone from its start, which
    /// the borrow checker needs to know when the elements are references.
    pub(super) fn fill_elements(
        &mut self,
        arr: Local,
        elem: &Ty,
        n: u64,
        body: impl FnMut(&mut Self, Place, Operand) -> Result<()>,
    ) -> Result<()> {
        let place = Place::local(arr);
        self.elements_as(place, elem, n, true, StatementKind::Fill, body)
    }

    fn elements_as(
        &mut self,
        place: Place,
        elem: &Ty,
        n: u64,
        mutable: bool,
        kind: StatementKind,
        mut body: impl FnMut(&mut Self, Place, Operand) -> Result<()>,
    ) -> Result<()> {
        let arr_ty = Ty::Array(Box::new(elem.clone()), n);
        let base = self.temp(Ty::Ref(mutable, Box::new(arr_ty)));
        self.assign_as(Place::local(base), Rvalue::Ref(mutable, place), kind);
        let base = Operand::Copy(Place::local(base));
        let r_ty = Ty::Ref(mutable, Box::new(elem.clone()));
        self.count_loop(n, |b, i| {
            let r = b.intrinsic_call(
                Intrinsic::ElementRef(elem.clone()),
                vec![base.clone(), i.clone()],
                r_ty.clone(),
            );
            let r_local = b.temp(r_ty.clone());
            b.assign(Place::local(r_local), Rvalue::Use(r));
            let mut element = Place::local(r_local);
            element.projection.push(Projection::Deref);
            body(b, element, i)
        })
    }

    /// The array `arr` evaluates to, as a place, behind any references, and
    /// whether it was behind a reference.
    pub(super) fn array_place(&mut self, arr: &ast::Expr) -> Result<(Place, Ty, u64, bool)> {
        let mut place = self.place_or_temp(arr)?;
        let mut ty = self.ty(arr)?;
        let mut through_ref = false;
        // (Through a box too: `b[i]` on a `Box<[u8; N]>`.)
        loop {
            ty = match ty {
                Ty::Ref(_, inner) => {
                    through_ref = true;
                    *inner
                }
                Ty::Box(inner) => *inner,
                _ => break,
            };
            place.projection.push(Projection::Deref);
        }
        let Ty::Array(elem, n) = ty else {
            return Err("uses something that isn't an array as one".to_owned());
        };
        Ok((place, *elem, Self::array_len(n)?, through_ref))
    }

    /// `a[i]` on an array: checks `i` (out of range panics), then the
    /// element, behind a reference.
    pub(super) fn array_index_place(
        &mut self,
        arr: &ast::Expr,
        index: &ast::Expr,
        elem: &Ty,
        n: u64,
    ) -> Result<Place> {
        let n = Self::array_len(n)?;
        let mutable = self.writing;
        let (place, _, _, _) = self.array_place(arr)?;
        // The index before the array is borrowed (`a[a[0]] += 1`): Rust's
        // built-in indexing borrows only the element, after the index.
        let i = self.index_value(index)?;
        let arr_ty = Ty::Array(Box::new(elem.clone()), n);
        let base = self.rvalue_temp(
            Ty::Ref(mutable, Box::new(arr_ty)),
            Rvalue::Ref(mutable, place),
        );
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

    /// The prelude's `Vec`.
    pub(super) fn vec_def(&self) -> Result<DefId> {
        self.lang(LangItem::Vec, "Vec")
    }

    /// The library's lang item `item` (`what` in Rust's words, for the
    /// error when it's missing).
    pub(super) fn lang(&self, item: LangItem, what: &str) -> Result<DefId> {
        self.res.lang(item).ok_or_else(|| {
            format!(
                "uses `{what}`, which the library doesn't have (lang item `{}`)",
                item.name()
            )
        })
    }

    /// A reference to a `Vec` of the `len` elements at `ptr`, which it
    /// doesn't own: `Vec`'s methods on an array or a slice.
    pub(super) fn vec_view(
        &mut self,
        ptr: Operand,
        len: Operand,
        elem: &Ty,
        mutable: bool,
    ) -> Result<Operand> {
        let vec_ty = Ty::Adt(self.vec_def()?, vec![elem.clone()]);
        let Operand::Copy(v) = self.vec_value(ptr, len, elem)? else {
            unreachable!("temps are places")
        };
        let r = self.temp(Ty::Ref(mutable, Box::new(vec_ty)));
        self.assign_as(
            Place::local(r),
            Rvalue::Ref(mutable, v),
            StatementKind::View,
        );
        Ok(Operand::Copy(Place::local(r)))
    }

    /// The place of the `static` `def` (of type `ty`): behind the reference
    /// to it [`Intrinsic::Static`] gives, so it can't be moved out of or
    /// changed but through what it holds (`NEXT.fetch_add(1, ..)`), as in
    /// Rust. A `static mut`'s is a `&mut`, so `unsafe` code changes it.
    pub(super) fn static_place(&mut self, def: DefId, ty: Ty) -> Place {
        // Named for the borrow checker's errors (`cannot move out of
        // `NAMES``): see `borrowck`'s `describe`.
        let name = format!("static {}", self.res.def(def).name);
        let mutable = self.res.def(def).mutable;
        let r = self.new_local_unscoped(Ty::Ref(mutable, Box::new(ty)), Some(name));
        // (Set at each use, a loop's too: not a `let` binding.)
        self.locals[r.index()].mutable = true;
        let target = self.new_block();
        self.terminate(Terminator::Intrinsic {
            kind: crate::Intrinsic::Static(def),
            args: Vec::new(),
            dest: Place::local(r),
            target,
        });
        self.current = target;
        let mut place = Place::local(r);
        place.projection.push(Projection::Deref);
        place
    }

    /// A `Vec` of the `len` elements at `ptr` that doesn't own them: its
    /// `cap` is 0, so dropping it frees nothing (and no scope drops it).
    pub(super) fn vec_value(&mut self, ptr: Operand, len: Operand, elem: &Ty) -> Result<Operand> {
        let vec_def = self.vec_def()?;
        let vec_ty = Ty::Adt(vec_def, vec![elem.clone()]);
        let v = self.new_local_unscoped(vec_ty.clone(), None);
        self.assign(
            Place::local(v),
            Rvalue::Aggregate(
                AggregateKind::Struct(vec_def),
                vec![
                    ("ptr".to_owned(), ptr),
                    ("len".to_owned(), len),
                    ("cap".to_owned(), Self::int_const(Ty::Int(IntTy::Usize), 0)),
                ],
            ),
        );
        Ok(Operand::Copy(Place::local(v)))
    }

    /// A `&[T]` (or `&mut [T]`) of the `len` elements at `ptr`.
    pub(super) fn slice_value(
        &mut self,
        ptr: Operand,
        len: Operand,
        elem: Ty,
        mutable: bool,
    ) -> Operand {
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
    /// [`Self::seq_parts`] of what `e` dereferences to through `Deref`,
    /// along `steps` (a `Cow<[T]>`'s slice).
    pub(super) fn seq_parts_through(
        &mut self,
        e: &ast::Expr,
        steps: &[Ty],
        mutable: bool,
    ) -> Result<(Operand, Operand, Ty)> {
        let mut place = self.place_or_temp(e)?;
        // `children.len()` on a `&Children`: through the references first,
        // to what `Deref` takes.
        let mut ty = self.ty(e)?;
        while let Ty::Ref(_, inner) = ty.clone()
            && steps.first() != Some(&ty)
        {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        let place = self.deref_through(place, steps, mutable)?;
        let ty = steps
            .last()
            .cloned()
            .ok_or("dereferences through nothing")?;
        self.seq_parts_of(place, ty, mutable)
    }

    pub(super) fn seq_parts(
        &mut self,
        e: &ast::Expr,
        mutable: bool,
    ) -> Result<(Operand, Operand, Ty)> {
        let mut ty = self.ty(e)?;
        // `v[a..b].len()`: the slice first.
        let place = match &e.kind {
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
        self.seq_parts_of(place, ty, mutable)
    }

    /// The address, length and element type of the sequence of type `ty`
    /// in `place`.
    fn seq_parts_of(
        &mut self,
        mut place: Place,
        mut ty: Ty,
        mutable: bool,
    ) -> Result<(Operand, Operand, Ty)> {
        let usize_ty = Ty::Int(IntTy::Usize);
        let fields = |p: &Place| {
            (
                Operand::Copy(Self::field_place(p, "ptr", usize_ty.clone())),
                Operand::Copy(Self::field_place(p, "len", usize_ty.clone())),
            )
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
                // `*r` of a `&[T]` (what `Index` gave, `grid[y][x]`): the
                // reference is the address and length.
                Ty::Slice(_) | Ty::Str if place.projection.last() == Some(&Projection::Deref) => {
                    place.projection.pop();
                    let elem = match ty {
                        Ty::Slice(t) => *t,
                        _ => Ty::Int(IntTy::U8),
                    };
                    let (ptr, len) = fields(&place);
                    return Ok((ptr, len, elem));
                }
                _ => break,
            }
        }
        // A `Vec`'s or `String`'s fields are read through a reference to
        // it, so what's made of them (`&v[a..b]`) borrows it, as in Rust.
        let borrowed = |b: &mut Self, place: Place, ty: &Ty| {
            let r = b.rvalue_temp(
                Ty::Ref(mutable, Box::new(ty.clone())),
                Rvalue::Ref(mutable, place),
            );
            let Operand::Copy(mut p) = r else {
                unreachable!("temps are places")
            };
            p.projection.push(Projection::Deref);
            p
        };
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
            Ty::Adt(d, _) if Some(d) == self.res.lang(LangItem::String) => {
                let place = borrowed(self, place, &ty);
                let bytes = Ty::Adt(self.vec_def()?, vec![Ty::Int(IntTy::U8)]);
                let (ptr, len) = fields(&Self::field_place(&place, "vec", bytes));
                Ok((ptr, len, Ty::Int(IntTy::U8)))
            }
            Ty::Adt(d, ref args) if Some(d) == self.res.lang(LangItem::Vec) && args.len() == 1 => {
                let elem = args[0].clone();
                let place = borrowed(self, place, &ty);
                let (ptr, len) = fields(&place);
                Ok((ptr, len, elem))
            }
            other => Err(format!("takes a slice of `{}`", other.display(self.res))),
        }
    }

    /// `&v[a..b]`, `&s[..n]`: the elements (or text) from `a` up to `b`,
    /// which must be in range (and, in text, between characters).
    pub(super) fn range_slice(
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
        // Rust's range indexing is `Index::index`: a panic points at `[`.
        let span = Self::bracket(base, range);
        let text = matches!(strip_refs(&ty), Ty::Str);
        let (parts_ptr, len, elem) = self.seq_parts(base, mutable)?;
        let usize_ty = Ty::Int(IntTy::Usize);
        let ptr = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(parts_ptr.clone()));
        let len = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(len));
        let a = match start {
            Some(s) => self.expr(s)?,
            None => Self::int_const(usize_ty.clone(), 0),
        };
        let a = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(a));
        // The end as written, and the end past the last element (`b + 1`
        // for `..=b`, which can't be past `usize::MAX`: `wraps` says so).
        let written = match end {
            Some(e) => self.expr(e)?,
            None => len.clone(),
        };
        let written = self.rvalue_temp(usize_ty.clone(), Rvalue::Use(written));
        let inclusive = *inclusive && end.is_some();
        let (b, wraps) = if inclusive {
            let one = Self::int_const(usize_ty.clone(), 1);
            let b = self.rvalue_temp(
                usize_ty.clone(),
                Rvalue::Binary(BinaryOp::Add, written.clone(), one),
            );
            let max = Self::int_const(usize_ty.clone(), u32::MAX as u128);
            let wraps =
                self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Eq, written.clone(), max));
            (b, Some(wraps))
        } else {
            (written.clone(), None)
        };
        let le = |this: &mut Self, x: &Operand, y: &Operand| {
            this.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Le, x.clone(), y.clone()))
        };
        let and = |this: &mut Self, x: Operand, y: Operand| {
            this.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::BitAnd, x, y))
        };
        let not = |this: &mut Self, x: Operand| {
            this.rvalue_temp(
                Ty::Bool,
                Rvalue::Binary(BinaryOp::Eq, x, Self::int_const(Ty::Bool, false as u128)),
            )
        };
        if text {
            // In range and on character boundaries, or Rust's message, from
            // `str::__slice_fail` (which says which check failed).
            let in_len = le(self, &b, &len);
            let ordered = le(self, &a, &b);
            let mut ok = and(self, in_len, ordered);
            if let Some(w) = wraps.clone() {
                let fits = not(self, w);
                ok = and(self, ok, fits);
            }
            let boundaries = self.new_block();
            let fail = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: ok,
                targets: vec![(0, fail)],
                otherwise: boundaries,
            });
            self.current = boundaries;
            let at_a = self.is_char_boundary(ptr.clone(), len.clone(), a.clone());
            let at_b = self.is_char_boundary(ptr.clone(), len.clone(), b.clone());
            let ok = and(self, at_a, at_b);
            let good = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: ok,
                targets: vec![(0, fail)],
                otherwise: good,
            });
            self.current = fail;
            let fail_fn = self.str_method("__slice_fail")?;
            let whole = self.rvalue_temp(
                Ty::Ref(false, Box::new(Ty::Str)),
                Rvalue::Aggregate(
                    AggregateKind::Tuple,
                    vec![
                        ("ptr".to_owned(), ptr.clone()),
                        ("len".to_owned(), len.clone()),
                    ],
                ),
            );
            let saved = std::mem::replace(&mut self.span, span);
            self.call_with(
                fail_fn,
                Vec::new(),
                vec![
                    whole,
                    a.clone(),
                    written,
                    Self::int_const(Ty::Bool, inclusive as u128),
                ],
                Ty::Never,
            );
            self.span = saved;
            self.current = good;
        } else {
            // Rust's order: the start, then start against end, then the end.
            let ok = le(self, &a, &len);
            self.check_or_panic(
                ok,
                &["range start index ", " out of range for slice of length "],
                vec![a.clone(), len.clone()],
                span,
            );
            let mut ok = le(self, &a, &b);
            if let Some(w) = wraps.clone() {
                ok = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::BitOr, ok, w));
            }
            self.check_or_panic(
                ok,
                &["slice index starts at ", " but ends at "],
                vec![a.clone(), b.clone()],
                span,
            );
            let mut ok = le(self, &b, &len);
            if let Some(w) = wraps {
                let fits = not(self, w);
                ok = and(self, ok, fits);
            }
            self.check_or_panic(
                ok,
                &["range end index ", " out of range for slice of length "],
                vec![written, len.clone()],
                span,
            );
        }
        // (From the address as read through the reference to what's
        // sliced, which the slice borrows.)
        let first = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![parts_ptr, a.clone()],
            Ty::Ref(mutable, Box::new(elem.clone())),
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

    /// Whether byte `at` of the text at `ptr` starts a character (or is
    /// its end, or past it: the caller checks that).
    pub(super) fn is_char_boundary(&mut self, ptr: Operand, len: Operand, at: Operand) -> Operand {
        let u8_ty = Ty::Int(IntTy::U8);
        let result = self.temp(Ty::Bool);
        self.assign(
            Place::local(result),
            Rvalue::Use(Self::int_const(Ty::Bool, true as u128)),
        );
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
            vec![ptr, at],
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
        self.assign(
            Place::local(result),
            Rvalue::Binary(BinaryOp::Ne, top, Self::int_const(u8_ty, 0x80)),
        );
        self.goto(done);
        self.current = done;
        Operand::Copy(Place::local(result))
    }

    /// The place of the `&[T]` a `[T]` place is behind.
    pub(super) fn fat_place(place: &Place) -> Result<Place> {
        let mut fat = place.clone();
        match fat.projection.pop() {
            Some(Projection::Deref) => Ok(fat),
            _ => Err("matches a slice that isn't behind a reference".to_owned()),
        }
    }

    /// `T` for a `Vec<T>` or a reference to one.
    pub(super) fn vec_elem(&self, ty: &Ty) -> Option<Ty> {
        let mut ty = ty;
        while let Ty::Ref(_, inner) = ty {
            ty = inner;
        }
        match ty {
            Ty::Adt(d, args) if Some(*d) == self.res.lang(LangItem::Vec) => args.first().cloned(),
            _ => None,
        }
    }

    /// A field of the `Vec` behind the reference in `vec_ref`.
    pub(super) fn vec_field(vec_ref: Local, name: &str) -> Operand {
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
    pub(super) fn index_place(&mut self, vec: &ast::Expr, index: &ast::Expr) -> Result<Place> {
        let vec_ty = self.ty(vec)?;
        if let Ty::Array(elem, n) = strip_pointers(&vec_ty).clone() {
            return self.array_index_place(vec, index, &elem, n);
        }
        if matches!(strip_refs(&vec_ty), Ty::Slice(_)) {
            let mutable = self.writing;
            let (ptr, len, elem) = self.seq_parts(vec, mutable)?;
            let len = self.rvalue_temp(Ty::Int(IntTy::Usize), Rvalue::Use(len));
            let i = self.index_value(index)?;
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
            && Some(*d) == self.res.lang(LangItem::HashMap)
            && targs.len() == 2
        {
            return self.map_index_place(vec, index, *d, targs.clone());
        }
        // The `Vec` itself, through however many references (or boxes).
        let mut place = self.place_or_temp(vec)?;
        let mut ty = vec_ty;
        while let Ty::Ref(_, inner) | Ty::Box(inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        self.vec_index_place(place, ty, vec, index)
    }

    /// `c[i]` through `Index`: `*Index::index(&c, i)`, or
    /// `*IndexMut::index_mut(&mut c, i)` where it's written.
    fn index_trait_place(
        &mut self,
        e: &ast::Expr,
        base: &ast::Expr,
        index: &ast::Expr,
    ) -> Result<Place> {
        let mutable = self.writing;
        let (def, args) = if mutable {
            self.types
                .index_mut_methods
                .get(&e.span)
                .cloned()
                .ok_or("changes what it indexes, which has `Index` but not `IndexMut`")?
        } else {
            let def = self.types.operator_methods[&e.span];
            let args = self
                .types
                .call_type_args
                .get(&e.span)
                .cloned()
                .unwrap_or_default();
            (def, args)
        };
        let args: Vec<Ty> = args
            .iter()
            .map(|t| self.types.normalize(&t.subst(&self.subst)))
            .collect();
        let mut place = self.place_or_temp(base)?;
        let mut ty = self.ty(base)?;
        while let Ty::Ref(_, inner) | Ty::Box(inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        let i = self.index_value(index)?;
        let arg = self.temp(Ty::Ref(mutable, Box::new(ty)));
        self.assign(Place::local(arg), Rvalue::Ref(mutable, place));
        let ref_ty = Ty::Ref(mutable, Box::new(self.ty(e)?));
        // A panic in `index` points at `[`, as in Rust.
        let saved = std::mem::replace(&mut self.span, Self::bracket(base, index));
        let r = self.call_with(
            def,
            args,
            vec![Operand::Copy(Place::local(arg)), i],
            ref_ty.clone(),
        );
        self.span = saved;
        let t = self.temp(ref_ty);
        self.assign(Place::local(t), Rvalue::Use(r));
        let mut place = Place::local(t);
        place.projection.push(Projection::Deref);
        Ok(place)
    }

    /// `v[i]` where `v` dereferences through `Deref` to a `Vec` along
    /// `steps` (`cell.borrow()[0]`; `deref_mut` when assigned through).
    fn deref_index_place(
        &mut self,
        vec: &ast::Expr,
        index: &ast::Expr,
        steps: &[Ty],
    ) -> Result<Place> {
        let target = steps.last().cloned().ok_or("indexes through `Deref`")?;
        // `TABLE["one"]` on a `LazyLock<HashMap<..>>`: the map it
        // dereferences to.
        if let Ty::Adt(d, targs) = &target
            && Some(*d) == self.res.lang(LangItem::HashMap)
            && targs.len() == 2
            && !self.writing
        {
            let (d, targs) = (*d, targs.clone());
            let index_fn = (self.res.defs.iter())
                .position(|x| x.parent == Some(d) && x.name == "index")
                .map(|i| DefId(i as u32))
                .ok_or("indexes a `HashMap`, but `HashMap::index` is missing")?;
            let mut place = self.place_or_temp(vec)?;
            let mut ty = self.ty(vec)?;
            while let Ty::Ref(_, inner) | Ty::Box(inner) = ty {
                place.projection.push(Projection::Deref);
                ty = *inner;
            }
            let place = self.deref_through(place, steps, false)?;
            return self.map_index_at(place, target, vec, index, index_fn, targs);
        }
        if self.vec_elem(&target).is_none() {
            return Err("indexes something other than a `Vec` through `Deref`".to_owned());
        }
        let mut place = self.place_or_temp(vec)?;
        let mut ty = self.ty(vec)?;
        while let Ty::Ref(_, inner) | Ty::Box(inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        let mutable = self.writing;
        let place = self.deref_through(place, steps, mutable)?;
        self.vec_index_place(place, target, vec, index)
    }

    /// `v[i]` on the `Vec` (of type `ty`) at `place`, borrowed mutably
    /// when assigned through.
    fn vec_index_place(
        &mut self,
        place: Place,
        ty: Ty,
        vec: &ast::Expr,
        index: &ast::Expr,
    ) -> Result<Place> {
        let elem = self
            .vec_elem(&ty)
            .ok_or("indexes something that isn't a `Vec`")?;
        let mutable = self.writing;
        let ref_ty = Ty::Ref(mutable, Box::new(ty));
        let r = self.temp(ref_ty);
        self.assign(Place::local(r), Rvalue::Ref(mutable, place));
        let i = self.index_value(index)?;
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
        // `Vec`'s indexing is `Index::index`: Rust points at `[`.
        self.panic(out, Self::bracket(vec, index));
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
    pub(super) fn map_index_place(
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
        let mut place = self.place_or_temp(map)?;
        let mut ty = self.ty(map)?;
        while let Ty::Ref(_, inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        self.map_index_at(place, ty, map, index, index_fn, targs)
    }

    /// `map[key]` on the map (of type `ty`) at `place`, with `HashMap`'s
    /// `index` (`index_fn`).
    fn map_index_at(
        &mut self,
        place: Place,
        ty: Ty,
        map: &ast::Expr,
        index: &ast::Expr,
        index_fn: DefId,
        targs: Vec<Ty>,
    ) -> Result<Place> {
        let Ty::Ref(_, key) = self.ty(index)? else {
            return Err("indexes a map with a key that isn't a reference".to_owned());
        };
        let r = self.rvalue_temp(Ty::Ref(false, Box::new(ty)), Rvalue::Ref(false, place));
        let k = self.index_value(index)?;
        let value = targs[1].clone();
        let mut type_args = targs;
        type_args.push(*key);
        let saved = std::mem::replace(&mut self.span, Self::bracket(map, index));
        let found = self.call_with(
            index_fn,
            type_args,
            vec![r, k],
            Ty::Ref(false, Box::new(value)),
        );
        self.span = saved;
        let Operand::Copy(mut p) = found else {
            unreachable!("call results are places")
        };
        p.projection.push(Projection::Deref);
        Ok(p)
    }

    /// `[index]` after `base`: where Rust's overloaded indexing panics.
    fn bracket(base: &ast::Expr, index: &ast::Expr) -> oxeon_diagnostics::Span {
        oxeon_diagnostics::Span::new(base.span.end, index.span.end.max(base.span.end))
    }

    /// The `&str` of the `&String` in `value` (`as_str()`).
    pub(super) fn as_str(&mut self, value: Operand) -> Result<Operand> {
        let string_def = self.lang(LangItem::String, "String")?;
        let as_str = self.method_of(string_def, "as_str")?;
        Ok(self.call_with(
            as_str,
            Vec::new(),
            vec![value],
            Ty::Ref(false, Box::new(Ty::Str)),
        ))
    }
}

impl Builder<'_> {
    /// Structural patterns look through references: matching `Some(x)`
    /// against a `&Option<T>` matches `*place`.
    pub(super) fn auto_deref(pat: &ast::Pat, mut place: Place, mut ty: Ty) -> (Place, Ty) {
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

    pub(super) fn field_place(place: &Place, name: &str, ty: Ty) -> Place {
        let mut p = place.clone();
        p.projection.push(Projection::Field {
            name: name.to_owned(),
            ty,
        });
        p
    }

    /// The place of a struct's or variant's fields (without checking the
    /// discriminant again).
    pub(super) fn downcast_place(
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
}

/// `i32::MIN`, `u8::MAX` and the other integer limits.
pub(super) fn int_limit(path: &ast::Path) -> Option<Constant> {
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

/// `ty` through its references and boxes: what `v[i]` indexes.
fn strip_pointers(ty: &Ty) -> &Ty {
    match ty {
        Ty::Ref(_, inner) | Ty::Box(inner) => strip_pointers(inner),
        t => t,
    }
}
