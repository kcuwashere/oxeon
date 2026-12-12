//! Inference variables and unification.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    pub(super) fn fresh(&mut self, kind: VarKind) -> Ty {
        self.vars.push((kind, None));
        Ty::Infer(self.vars.len() as u32 - 1)
    }

    /// Fresh inference variables for generic parameters, for one use of a
    /// generic type or function.
    pub(super) fn instantiate(&mut self, generics: &[DefId]) -> HashMap<DefId, Ty> {
        generics
            .iter()
            .map(|g| (*g, self.fresh(VarKind::General)))
            .collect()
    }

    /// A struct's or variant's owner type, instantiated, unified with
    /// `expected`, and the substitution for its field types.
    pub(super) fn instantiate_owner(
        &mut self,
        def: DefId,
        expected: Option<&Ty>,
    ) -> Option<(Ty, HashMap<DefId, Ty>)> {
        let info = self.t.adts.get(&def)?;
        let (owner, generics) = (info.owner.clone(), info.generics.clone());
        let map = self.instantiate(&generics);
        let owner = owner.subst(&map);
        if let Some(e) = expected {
            self.unify(&owner, e);
        }
        Some((owner, map))
    }

    pub(super) fn shallow(&self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        while let Ty::Infer(v) = ty {
            match &self.vars[v as usize].1 {
                Some(t) => ty = t.clone(),
                None => break,
            }
        }
        ty
    }

    pub(super) fn deep(&self, ty: &Ty) -> Ty {
        let ty = match self.shallow(ty) {
            Ty::Assoc(t, d) => return self.t.normalize(&Ty::Assoc(Box::new(self.deep(&t)), d)),
            t => t,
        };
        match ty {
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.deep(t)).collect()),
            Ty::Adt(d, ts) => Ty::Adt(d, ts.iter().map(|t| self.deep(t)).collect()),
            Ty::Ref(m, t) => Ty::Ref(m, Box::new(self.deep(&t))),
            Ty::Box(t) => Ty::Box(Box::new(self.deep(&t))),
            Ty::Array(t, n) => Ty::Array(Box::new(self.deep(&t)), n),
            Ty::Slice(t) => Ty::Slice(Box::new(self.deep(&t))),
            Ty::Range(t) => Ty::Range(Box::new(self.deep(&t))),
            Ty::Query(items, filters) => Ty::Query(
                items.iter().map(|(m, t)| (*m, self.deep(t))).collect(),
                filters.iter().map(|(f, t)| (*f, self.deep(t))).collect(),
            ),
            Ty::FnDef(d, ts) => Ty::FnDef(d, ts.iter().map(|t| self.deep(t)).collect()),
            Ty::FnPtr(ps, r) => Ty::FnPtr(
                ps.iter().map(|t| self.deep(t)).collect(),
                Box::new(self.deep(&r)),
            ),
            Ty::Dyn(d, ts, a) => Ty::Dyn(d, ts.iter().map(|t| self.deep(t)).collect(), a),
            // A closure's generic arguments (`wrap::<u8>`'s closure).
            Ty::Closure(id, ts) => Ty::Closure(id, ts.iter().map(|t| self.deep(t)).collect()),
            t => t,
        }
    }

    /// The final type: integer and float variables default like Rust's.
    pub(super) fn finalize(&self, ty: &Ty) -> Ty {
        match self.deep(ty) {
            Ty::Infer(v) => match self.vars[v as usize].0 {
                VarKind::Int => Ty::Int(IntTy::I32),
                VarKind::Float => Ty::Float(FloatTy::F64),
                VarKind::General => Ty::Unknown,
            },
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.finalize(t)).collect()),
            Ty::Adt(d, ts) => Ty::Adt(d, ts.iter().map(|t| self.finalize(t)).collect()),
            Ty::Ref(m, t) => Ty::Ref(m, Box::new(self.finalize(&t))),
            Ty::Box(t) => Ty::Box(Box::new(self.finalize(&t))),
            Ty::Array(t, n) => Ty::Array(Box::new(self.finalize(&t)), n),
            Ty::Slice(t) => Ty::Slice(Box::new(self.finalize(&t))),
            Ty::Range(t) => Ty::Range(Box::new(self.finalize(&t))),
            Ty::Query(items, filters) => Ty::Query(
                items.iter().map(|(m, t)| (*m, self.finalize(t))).collect(),
                filters
                    .iter()
                    .map(|(f, t)| (*f, self.finalize(t)))
                    .collect(),
            ),
            Ty::Assoc(t, d) => self.t.normalize(&Ty::Assoc(Box::new(self.finalize(&t)), d)),
            Ty::FnDef(d, ts) => Ty::FnDef(d, ts.iter().map(|t| self.finalize(t)).collect()),
            Ty::FnPtr(ps, r) => Ty::FnPtr(
                ps.iter().map(|t| self.finalize(t)).collect(),
                Box::new(self.finalize(&r)),
            ),
            Ty::Dyn(d, ts, a) => Ty::Dyn(d, ts.iter().map(|t| self.finalize(t)).collect(), a),
            Ty::Closure(id, ts) => Ty::Closure(id, ts.iter().map(|t| self.finalize(t)).collect()),
            t => t,
        }
    }

    pub(super) fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (mut a, mut b) = (self.shallow(a), self.shallow(b));
        // `I::Item` once `I` is known.
        if let Ty::Assoc(..) = a {
            a = self.deep(&a);
        }
        if let Ty::Assoc(..) = b {
            b = self.deep(&b);
        }
        // `I::Item` while `I` is still to be inferred (`f(4, v.into_iter())`
        // for `fn f<I: Iterator>(first: I::Item, rest: I)`): compared once
        // `I` is known ([`Self::retry_deferred`]). A variable that may be
        // anything is the associated type, as before.
        let waiting = |t: &Ty| matches!(t, Ty::Assoc(base, _) if !base.is_known());
        let open = |t: &Ty, vars: &[(VarKind, Option<Ty>)]| match t {
            Ty::Infer(v) => vars[*v as usize].0 == VarKind::General,
            Ty::Unknown | Ty::Never | Ty::Assoc(..) => true,
            _ => false,
        };
        if (waiting(&a) && !open(&b, &self.vars)) || (waiting(&b) && !open(&a, &self.vars)) {
            self.deferred.push((a, b, None));
            return true;
        }
        match (&a, &b) {
            (Ty::Unknown, _) | (_, Ty::Unknown) | (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Infer(x), Ty::Infer(y)) => {
                if x == y {
                    return true;
                }
                let (kx, ky) = (self.vars[*x as usize].0, self.vars[*y as usize].0);
                let kind = match (kx, ky) {
                    (VarKind::General, k) | (k, VarKind::General) => k,
                    (k1, k2) if k1 == k2 => k1,
                    _ => return false,
                };
                self.vars[*y as usize].0 = kind;
                self.vars[*x as usize].1 = Some(b.clone());
                true
            }
            (Ty::Infer(v), t) | (t, Ty::Infer(v)) => {
                let ok = match self.vars[*v as usize].0 {
                    VarKind::General => true,
                    VarKind::Int => matches!(t, Ty::Int(_)),
                    VarKind::Float => matches!(t, Ty::Float(_)),
                };
                if ok {
                    self.vars[*v as usize].1 = Some(t.clone());
                }
                ok
            }
            (Ty::Int(x), Ty::Int(y)) => x == y,
            (Ty::Float(x), Ty::Float(y)) => x == y,
            (Ty::Bool, Ty::Bool)
            | (Ty::Char, Ty::Char)
            | (Ty::Str, Ty::Str)
            | (Ty::Unit, Ty::Unit) => true,
            (Ty::Adt(x, xs), Ty::Adt(y, ys)) => {
                x == y
                    && xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(a, b)| self.unify(a, b))
            }
            (Ty::Param(x), Ty::Param(y)) => x == y,
            (Ty::FnDef(x, xs), Ty::FnDef(y, ys)) => {
                x == y
                    && xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(a, b)| self.unify(a, b))
            }
            (Ty::FnPtr(xs, a), Ty::FnPtr(ys, b)) => {
                xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(x, y)| self.unify(x, y))
                    && self.unify(a, b)
            }
            (Ty::Closure(x, _), Ty::Closure(y, _)) => x == y,
            (Ty::Dyn(x, xs, _), Ty::Dyn(y, ys, _)) => {
                x == y
                    && (xs.is_empty()
                        || ys.is_empty()
                        || (xs.len() == ys.len()
                            && xs
                                .clone()
                                .iter()
                                .zip(ys.clone().iter())
                                .all(|(a, b)| self.unify(a, b))))
            }
            (Ty::Assoc(x, d1), Ty::Assoc(y, d2)) => d1 == d2 && self.unify(x, y),
            (Ty::Ref(m1, x), Ty::Ref(m2, y)) => m1 == m2 && self.unify(x, y),
            (Ty::Box(x), Ty::Box(y)) => self.unify(x, y),
            (Ty::Tuple(xs), Ty::Tuple(ys)) => {
                xs.len() == ys.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|(x, y)| self.unify(x, y))
            }
            (Ty::Array(x, a), Ty::Array(y, b)) => lengths_match(*a, *b) && self.unify(x, y),
            (Ty::Slice(x), Ty::Slice(y)) | (Ty::Range(x), Ty::Range(y)) => self.unify(x, y),
            (Ty::Query(xs, fx), Ty::Query(ys, fy)) => {
                xs.len() == ys.len()
                    && fx.len() == fy.len()
                    && xs
                        .clone()
                        .iter()
                        .zip(ys.clone().iter())
                        .all(|((m1, x), (m2, y))| m1 == m2 && self.unify(x, y))
                    && fx
                        .clone()
                        .iter()
                        .zip(fy.clone().iter())
                        .all(|((f1, x), (f2, y))| f1 == f2 && self.unify(x, y))
            }
            _ => false,
        }
    }

    pub(super) fn walk_ty(&self, ty: &Ty, f: &mut impl FnMut(&Ty)) {
        f(ty);
        match ty {
            Ty::Tuple(ts) | Ty::Adt(_, ts) | Ty::Dyn(_, ts, _) => {
                ts.iter().for_each(|t| self.walk_ty(t, f))
            }
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                self.walk_ty(t, f)
            }
            _ => {}
        }
    }

    /// Like [`Ty::display`], but unsolved literals show as `{integer}`.
    pub(super) fn describe(&self, ty: &Ty) -> String {
        match self.deep(ty) {
            Ty::Infer(v) => match self.vars[v as usize].0 {
                VarKind::Int => "{integer}".to_owned(),
                VarKind::Float => "{float}".to_owned(),
                VarKind::General => "_".to_owned(),
            },
            Ty::Ref(m, t) => format!("&{}{}", if m { "mut " } else { "" }, self.describe(&t)),
            t => t.display(self.t.res),
        }
    }

    /// The fix for a common mismatch, where one edit makes it right.
    fn mismatch_fix(&self, d: Diagnostic, expected: &Ty, actual: &Ty, span: Span) -> Diagnostic {
        let string = |t: &Ty| matches!(t, Ty::Adt(d, _) if Some(*d) == self.t.string_def);
        let str_ref = |t: &Ty| matches!(t, Ty::Ref(false, inner) if **inner == Ty::Str);
        let simple = self.simple.contains(&span);
        let at_end = Span::new(span.end, span.end);
        let at_start = Span::new(span.start, span.start);
        match (expected, actual) {
            // `"a"` where a `String` is expected.
            (e, a) if string(e) && str_ref(a) && simple => d
                .with_help("convert it with `.to_string()`")
                .with_fix("Add `.to_string()`", at_end, ".to_string()".to_owned()),
            // A `String` where a `&str` is expected.
            (e, a) if str_ref(e) && string(a) && simple => d
                .with_help("borrow it: `&s` is a `&str`")
                .with_fix("Borrow it", at_start, "&".to_owned()),
            // `2` where a float is expected.
            (Ty::Float(_), Ty::Infer(_)) if self.int_literals.contains(&span) => d
                .with_help("write a float literal: `2.0`")
                .with_fix("Make it a float", at_end, ".0".to_owned()),
            _ => d,
        }
    }

    pub(super) fn mismatch(&mut self, expected: &Ty, actual: &Ty, span: Span) {
        let (e, a) = (self.deep(expected), self.deep(actual));
        // Only report what's certain: both sides fully known.
        let certain = |t: &Ty, cx: &Self| {
            let mut ok = true;
            cx.walk_ty(t, &mut |t| match t {
                Ty::Unknown => ok = false,
                Ty::Infer(v) if cx.vars[*v as usize].0 == VarKind::General => ok = false,
                _ => {}
            });
            ok
        };
        if certain(&e, self) && certain(&a, self) {
            let (es, as_) = (self.describe(&e), self.describe(&a));
            let mut d = Diagnostic::error(
                format!("mismatched types: expected `{es}`, found `{as_}`"),
                span,
            )
            .with_code("E0308");
            if let Some((at, text)) = self.cause.clone() {
                d = d.with_label(at, text);
            }
            d = self.mismatch_fix(d, &e, &a, span);
            self.diagnostics.push(d);
        }
    }
}
