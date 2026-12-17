//! Comparisons, clones and hashes of values, field by field.

use super::*;

impl Builder<'_> {
    /// A type whose `==` and `<` are WebAssembly's.
    pub(super) fn is_scalar(ty: &Ty) -> bool {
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

    /// `a == b` (or `!=`) through the `eq` method `def`, of `a`'s type,
    /// which takes `&a` and `&b` (behind their references).
    pub(super) fn call_eq(
        &mut self,
        def: DefId,
        op: BinaryOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
    ) -> Result<Operand> {
        let mut sides = Vec::new();
        for e in [lhs, rhs] {
            let mut place = self.place_or_temp(e)?;
            let mut ty = self.ty(e)?;
            while let Ty::Ref(_, inner) = ty.clone() {
                place.projection.push(Projection::Deref);
                ty = *inner;
            }
            let r = self.rvalue_temp(
                Ty::Ref(false, Box::new(ty.clone())),
                Rvalue::Ref(false, place),
            );
            sides.push((r, ty));
        }
        let type_args = match &sides[0].1 {
            Ty::Adt(_, args) => args.clone(),
            _ => Vec::new(),
        };
        let args = sides.into_iter().map(|(r, _)| r).collect();
        let eq = self.call_with(def, type_args, args, Ty::Bool);
        Ok(match op {
            BinaryOp::Ne => self.rvalue_temp(Ty::Bool, Rvalue::Unary(UnaryOp::Not, eq)),
            _ => eq,
        })
    }

    /// `a == b`, `a < b` and friends on values that aren't numbers.
    pub(super) fn compare(
        &mut self,
        op: BinaryOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
    ) -> Result<Operand> {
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
                let holds = self.cmp_helper(LangItem::PartialOrderingHolds)?;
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
    pub(super) fn fields_of(&self, place: &Place, ty: &Ty) -> Result<Vec<(Place, Ty)>> {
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
    pub(super) fn variants_of(&self, ty: &Ty) -> Option<Vec<(DefId, FieldList)>> {
        let Ty::Adt(d, args) = ty else { return None };
        let variants = self.adts.enums.get(d)?;
        Some(
            variants
                .iter()
                .map(|(v, _)| (*v, self.adts.fields_in(*v, args).unwrap_or_default()))
                .collect(),
        )
    }

    /// Whether `a == b` for the values of type `ty` in two places.
    pub(super) fn eq_places(&mut self, a: Place, b: Place, ty: &Ty) -> Result<Operand> {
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
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::Vec) => {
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
            // A long array as a slice, in a loop.
            Ty::Array(elem, n) if *n > Self::UNROLLED_ARRAY => {
                let a = self.array_as_slice(a, elem, *n);
                let b = self.array_as_slice(b, elem, *n);
                self.eq_places(a, b, &Ty::Ref(false, Box::new(Ty::Slice(elem.clone()))))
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
    pub(super) fn cmp_places(&mut self, a: Place, b: Place, ty: &Ty) -> Result<Operand> {
        let i32_ty = Ty::Int(IntTy::I32);
        // `impl PartialOrd` (or `Ord`) by hand: its ordering, as -1, 0 or 1.
        for (name, partial) in [("partial_cmp", true), ("cmp", false)] {
            if let Some(m) = self.own_method(ty, name) {
                let (ordering, option) = self.ordering_tys()?;
                let o = self.own_compare(m, a, b, ty, if partial { option } else { ordering });
                let sign = self.cmp_helper(if partial {
                    LangItem::SignOfPartialOrdering
                } else {
                    LangItem::SignOfOrdering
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
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::Vec) => {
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
            Ty::Array(elem, n) if *n > Self::UNROLLED_ARRAY => {
                let a = self.array_as_slice(a, elem, *n);
                let b = self.array_as_slice(b, elem, *n);
                self.cmp_places(a, b, &Ty::Ref(false, Box::new(Ty::Slice(elem.clone()))))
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
    pub(super) fn cmp_in_order(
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
    pub(super) fn cmp_scalars(&mut self, a: Operand, b: Operand) -> Operand {
        let i32_ty = Ty::Int(IntTy::I32);
        let lt = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Lt, a.clone(), b.clone()));
        let gt = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Gt, a, b));
        let lt = self.rvalue_temp(i32_ty.clone(), Rvalue::Cast(lt, i32_ty.clone()));
        let gt = self.rvalue_temp(i32_ty.clone(), Rvalue::Cast(gt, i32_ty.clone()));
        self.rvalue_temp(i32_ty, Rvalue::Binary(BinaryOp::Sub, gt, lt))
    }

    /// The types of what a closure value holds, in field order.
    pub(super) fn closure_captures(&self, ty: &Ty) -> Option<Vec<Ty>> {
        let Ty::Closure(id, args) = ty else {
            return None;
        };
        let info = self.types.closures.get(id)?;
        let map: HashMap<DefId, Ty> = info
            .generics
            .iter()
            .copied()
            .zip(args.iter().cloned())
            .collect();
        Some(
            info.captures
                .iter()
                .map(|c| {
                    self.types
                        .normalize(&c.stored_ty().subst(&map).subst(&self.subst))
                })
                .collect(),
        )
    }

    /// Whether a value of `ty` owns nothing on the heap, so a copy of its
    /// bytes is a clone.
    pub(super) fn owns_nothing(&self, ty: &Ty, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        match ty {
            t if Self::is_scalar(t) => true,
            Ty::Ref(false, _) => true,
            Ty::Closure(..) => self
                .closure_captures(ty)
                .is_some_and(|cs| cs.iter().all(|t| self.owns_nothing(t, depth + 1))),
            Ty::Tuple(ts) => ts.iter().all(|t| self.owns_nothing(t, depth + 1)),
            Ty::Range(t) | Ty::Array(t, _) => self.owns_nothing(t, depth + 1),
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::Vec) => false,
            // A type with a `clone` or a `drop` of its own (`Rc`, whose
            // fields are an address) isn't copied by its bytes.
            Ty::Adt(d, _)
                if crate::drops::has_drop_impl(self.res, self.types, *d)
                    || self.res.defs.iter().any(|m| {
                        m.kind == oxeon_types::resolve::DefKind::Method
                            && m.parent == Some(*d)
                            && m.name == "clone"
                    }) =>
            {
                false
            }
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

    /// A clone of the value of type `ty` in `place`: its own `clone` if it
    /// has one (`impl Clone for T`, which generic code reaches too), or a
    /// field-by-field one, as `#[derive(Clone)]` makes.
    pub(super) fn clone_place(&mut self, place: Place, ty: &Ty) -> Result<Operand> {
        // A box of a struct or enum: `Box`'s `clone`, a call (so a type that
        // holds itself is cloned call by call).
        if let Ty::Box(inner) = ty
            && let Some(m) = self.own_method(ty, "clone")
        {
            let r = self.rvalue_temp(
                Ty::Ref(false, Box::new(ty.clone())),
                Rvalue::Ref(false, place),
            );
            return Ok(self.call_with(m, vec![(**inner).clone()], vec![r], ty.clone()));
        }
        if let Ty::Adt(d, args) = ty
            && Some(*d) != self.res.lang(LangItem::Vec)
            && let Some(m) = self.res.defs.iter().position(|m| {
                m.kind == oxeon_types::resolve::DefKind::Method
                    && m.parent == Some(*d)
                    && m.name == "clone"
            })
        {
            let r = self.rvalue_temp(
                Ty::Ref(false, Box::new(ty.clone())),
                Rvalue::Ref(false, place),
            );
            return Ok(self.call_with(DefId(m as u32), args.clone(), vec![r], ty.clone()));
        }
        if self.owns_nothing(ty, 0) {
            return Ok(self.rvalue_temp(ty.clone(), Rvalue::Duplicate(place)));
        }
        match ty {
            // Bevy's read-only `Query` is `Copy`: its rows and count.
            Ty::Query(..) if !ty.is_writing_query() => Ok(Operand::Copy(place)),
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::Vec) => {
                self.vec_call("clone", place, None, ty, ty.clone())
            }
            Ty::Adt(d, _) if self.adts.enums.contains_key(d) => {
                let variants = self.variants_of(ty).ok_or("clones an unknown enum")?;
                let r = self.temp(ty.clone());
                let d0 = self.rvalue_temp(Ty::Int(IntTy::U32), Rvalue::Discriminant(place.clone()));
                let join = self.new_block();
                let blocks: Vec<BasicBlock> = variants.iter().map(|_| self.new_block()).collect();
                // No discriminant is past the variants: the way there isn't
                // one to `join`, where `r` would be unset (or, in a loop,
                // the value the last time round moved).
                let none = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: d0,
                    targets: blocks
                        .iter()
                        .enumerate()
                        .map(|(i, bb)| (i as u128, *bb))
                        .collect(),
                    otherwise: none,
                });
                self.current = none;
                self.terminate(Terminator::Unreachable);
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
            // A long array: element by element, in a loop, into a temporary
            // no scope drops (a `clone` that panics leaves the rest unset).
            Ty::Array(elem, n) if *n > Self::UNROLLED_ARRAY => {
                let src = self.rvalue_temp(
                    Ty::Ref(false, Box::new(ty.clone())),
                    Rvalue::Ref(false, place),
                );
                let out = self.new_local_unscoped(ty.clone(), None);
                let r_ty = Ty::Ref(false, elem.clone());
                self.fill_elements(out, elem, *n, |b, target, i| {
                    let r = b.intrinsic_call(
                        Intrinsic::ElementRef((**elem).clone()),
                        vec![src.clone(), i],
                        r_ty.clone(),
                    );
                    let r_local = b.temp(r_ty.clone());
                    b.assign(Place::local(r_local), Rvalue::Use(r));
                    let mut from = Place::local(r_local);
                    from.projection.push(Projection::Deref);
                    let c = b.clone_place(from, elem)?;
                    b.assign(target, Rvalue::Use(c));
                    Ok(())
                })?;
                Ok(Operand::Copy(Place::local(out)))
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
            // A closure: capture by capture (rustc's `Clone` for closures).
            Ty::Closure(id, _) => {
                let captures = self
                    .closure_captures(ty)
                    .ok_or("clones an untyped closure")?;
                let mut ops = Vec::new();
                for (i, t) in captures.into_iter().enumerate() {
                    let name = i.to_string();
                    let f = Self::field_place(&place, &name, t.clone());
                    ops.push((name, self.clone_place(f, &t)?));
                }
                Ok(self.rvalue_temp(
                    ty.clone(),
                    Rvalue::Aggregate(AggregateKind::Closure(*id), ops),
                ))
            }
            other => Err(format!(
                "clones a value of type `{}`",
                other.display(self.res)
            )),
        }
    }

    /// The value a `&T` argument points at: its place and `T` (for text,
    /// the `&str` itself).
    pub(super) fn arg_place(&mut self, arg: &ast::Expr) -> Result<(Place, Ty)> {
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

    /// The hash of the value of type `ty` in `place`, as `#[derive(Hash)]`
    /// would make it: its fields', mixed (and an enum's variant).
    pub(super) fn hash_place(&mut self, place: Place, ty: &Ty) -> Result<Operand> {
        let u64_ty = Ty::Int(IntTy::U64);
        let mix = self.lang(LangItem::HashMix, "std::collections::hash_mix")?;
        let mix_in = |b: &mut Self, h: Operand, x: Operand| {
            b.call_with(mix, Vec::new(), vec![h, x], u64_ty.clone())
        };
        match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Str) => {
                let hash_str = self.lang(LangItem::HashStr, "std::collections::hash_str")?;
                Ok(self.call_with(hash_str, Vec::new(), vec![Operand::Copy(place)], u64_ty))
            }
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::String) => {
                let r = self.rvalue_temp(
                    Ty::Ref(false, Box::new(ty.clone())),
                    Rvalue::Ref(false, place),
                );
                let text = self.as_str(r)?;
                let hash_str = self.lang(LangItem::HashStr, "std::collections::hash_str")?;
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
            // A slice (and a long array, as one): by the library's loop.
            Ty::Ref(_, inner) if matches!(**inner, Ty::Slice(_)) => {
                let Ty::Slice(elem) = &**inner else {
                    unreachable!()
                };
                let usize_ty = Ty::Int(IntTy::Usize);
                let ptr = Operand::Copy(Self::field_place(&place, "ptr", usize_ty.clone()));
                let len = Operand::Copy(Self::field_place(&place, "len", usize_ty));
                let Operand::Copy(mut view) = self.vec_view(ptr, len, elem, false)? else {
                    unreachable!("temps are places")
                };
                view.projection.push(Projection::Deref);
                let vec_ty = Ty::Adt(self.vec_def()?, vec![(**elem).clone()]);
                self.vec_call("hash_elements", view, None, &vec_ty, u64_ty)
            }
            // A box of a struct or enum: the library's `__hash_boxed`, a call
            // (so a type that holds itself is hashed call by call).
            Ty::Box(inner)
                if matches!(**inner, Ty::Adt(..))
                    && let Some(f) = self.own_method(ty, "__hash_boxed") =>
            {
                let r = self.rvalue_temp(
                    Ty::Ref(false, Box::new(ty.clone())),
                    Rvalue::Ref(false, place),
                );
                Ok(self.call_with(f, vec![(**inner).clone()], vec![r], u64_ty))
            }
            Ty::Ref(_, inner) | Ty::Box(inner) => {
                let mut p = place;
                p.projection.push(Projection::Deref);
                self.hash_place(p, inner)
            }
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::Vec) => {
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
            Ty::Array(elem, n) if *n > Self::UNROLLED_ARRAY => {
                let slice = self.array_as_slice(place, elem, *n);
                self.hash_place(slice, &Ty::Ref(false, Box::new(Ty::Slice(elem.clone()))))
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
    pub(super) fn key_eq(&mut self, a: Place, at: &Ty, b: Place, bt: &Ty) -> Result<Operand> {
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

    /// How a map's key (of type `at`) orders against the one looked up (of
    /// type `bt`), as -1, 0 or 1: the same type, integers by value, or text
    /// (`String` and `&str`).
    pub(super) fn key_cmp(&mut self, a: Place, at: &Ty, b: Place, bt: &Ty) -> Result<Operand> {
        if at == bt {
            return self.cmp_places(a, b, at);
        }
        if let (Ty::Int(_), Ty::Int(_)) = (at, bt) {
            let wide = Ty::Int(IntTy::I128);
            let x = self.rvalue_temp(wide.clone(), Rvalue::Cast(Operand::Copy(a), wide.clone()));
            let y = self.rvalue_temp(wide.clone(), Rvalue::Cast(Operand::Copy(b), wide.clone()));
            let x = self.temp_of(wide.clone(), x);
            let y = self.temp_of(wide.clone(), y);
            return self.cmp_places(Place::local(x), Place::local(y), &wide);
        }
        let a = self.text_place(a, at)?;
        let b = self.text_place(b, bt)?;
        self.cmp_places(a, b, &Ty::Ref(false, Box::new(Ty::Str)))
    }

    /// A place holding the `&str` of the text of type `ty` in `place` (a
    /// `String`, or a reference to text).
    pub(super) fn text_place(&mut self, place: Place, ty: &Ty) -> Result<Place> {
        let mut place = place;
        let mut ty = ty.clone();
        loop {
            match ty {
                Ty::Ref(_, inner) if matches!(*inner, Ty::Str) => return Ok(place),
                // The text itself (a `str` looked up as `&str`): a
                // reference to it.
                Ty::Str => {
                    let r = self
                        .rvalue_temp(Ty::Ref(false, Box::new(Ty::Str)), Rvalue::Ref(false, place));
                    let Operand::Copy(p) = r else {
                        unreachable!("temporaries are places")
                    };
                    return Ok(p);
                }
                Ty::Ref(_, inner) => {
                    place.projection.push(Projection::Deref);
                    ty = *inner;
                }
                Ty::Adt(d, _) if Some(d) == self.res.lang(LangItem::String) => {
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
    pub(super) fn text_pair(&self, a: &Ty, b: &Ty) -> bool {
        let string =
            |t: &Ty| matches!(t, Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::String));
        let text = |t: &Ty| matches!(t, Ty::Ref(_, inner) if matches!(**inner, Ty::Str));
        (string(a) && text(b)) || (text(a) && string(b))
    }

    /// A function of the prelude's `std::cmp` that turns comparisons into
    /// `Ordering`s and back.
    pub(super) fn cmp_helper(&self, item: LangItem) -> Result<DefId> {
        self.lang(item, item.name())
    }

    /// `value` in a new temporary of type `ty`.
    pub(super) fn temp_of(&mut self, ty: Ty, value: Operand) -> Local {
        let t = self.temp(ty);
        self.assign(Place::local(t), Rvalue::Use(value));
        t
    }

    /// Calls the type's own comparison method `m` (`eq`, `partial_cmp`,
    /// `cmp`) on the values in `a` and `b`.
    pub(super) fn own_compare(
        &mut self,
        m: DefId,
        a: Place,
        b: Place,
        ty: &Ty,
        ret: Ty,
    ) -> Operand {
        let r = Ty::Ref(false, Box::new(ty.clone()));
        let ra = self.rvalue_temp(r.clone(), Rvalue::Ref(false, a));
        let rb = self.rvalue_temp(r, Rvalue::Ref(false, b));
        let type_args = match ty {
            Ty::Adt(_, args) => args.clone(),
            Ty::Box(inner) => vec![(**inner).clone()],
            _ => Vec::new(),
        };
        self.call_with(m, type_args, vec![ra, rb], ret)
    }

    /// The prelude's `Ordering`, and `Option<Ordering>`.
    pub(super) fn ordering_tys(&self) -> Result<(Ty, Ty)> {
        let ordering = Ty::Adt(self.lang(LangItem::Ordering, "cmp::Ordering")?, Vec::new());
        let option = self.lang(LangItem::Option, "Option")?;
        Ok((ordering.clone(), Ty::Adt(option, vec![ordering])))
    }
}
