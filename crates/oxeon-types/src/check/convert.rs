//! Conversions (`From`, `Into`, `TryFrom`) and `?`.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    /// The `from` (or `try_from`) functions of a type (or primitive): its
    /// `From` (or `TryFrom`) impls.
    pub(super) fn conversion_fns(&self, owner: DefId, name: &str) -> Vec<(DefId, Ty)> {
        self.t
            .methods_of
            .get(&owner)
            .into_iter()
            .flatten()
            .filter(|d| {
                let def = self.t.res.def(**d);
                def.kind == DefKind::Method && def.name == name
            })
            .filter_map(|d| Some((*d, self.t.signature(*d)?.0.first()?.clone())))
            .collect()
    }

    /// Which of the type's `from` functions takes `arg` (and, when it's
    /// known, gives a `target`): the one for exactly its type, then (for a
    /// number literal) `i32`'s or `f64`'s, as Rust defaults them, then a
    /// generic one whose bounds `arg` meets (`impl<E: Error> From<E> for
    /// Box<dyn Error>`) before one without bounds (`impl<T> From<T> for
    /// Box<T>`).
    pub(super) fn select_from(
        &self,
        owner: DefId,
        arg: &Ty,
        name: &str,
        target: Option<&Ty>,
    ) -> Option<DefId> {
        let arg = self.deep(arg);
        let candidates = self.candidate_froms(owner, &arg, name, target);
        let scalar = |t: &Ty| matches!(t, Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char);
        let bounded = |p: &Ty| matches!(p, Ty::Param(g) if self.t.trait_bounds.get(g).is_some_and(|b| !b.is_empty()));
        let passes = |p: &Ty| {
            !(scalar(&arg) && scalar(p))
                && self.could_pass(&arg, p)
                && match p {
                    Ty::Param(g) if arg.is_known() => self.meets_bounds(&arg, *g, 0),
                    _ => true,
                }
        };
        candidates
            .iter()
            .find(|(_, p)| *p == arg)
            .or_else(|| match arg {
                Ty::Infer(v) => {
                    let default = match self.vars[v as usize].0 {
                        VarKind::Int => Ty::Int(IntTy::I32),
                        VarKind::Float => Ty::Float(FloatTy::F64),
                        VarKind::General => return None,
                    };
                    candidates.iter().find(|(_, p)| *p == default)
                }
                _ => None,
            })
            .or_else(|| {
                candidates
                    .iter()
                    .find(|(_, p)| !matches!(p, Ty::Param(_)) && passes(p))
            })
            // A bound is only met by a type that's known.
            .or_else(|| {
                candidates
                    .iter()
                    .find(|(_, p)| arg.is_known() && bounded(p) && passes(p))
            })
            .or_else(|| candidates.iter().find(|(_, p)| !bounded(p) && passes(p)))
            .or_else(|| candidates.iter().find(|(_, p)| passes(p)))
            .map(|(d, _)| *d)
    }

    /// The type's `from` (or `try_from`) functions that give `target` (when
    /// it's known: `Box<T>`'s for a `Box<i32>`, not `Box<dyn Error>`'s),
    /// with what each takes once the target decides the impl's parameters,
    /// and only those that can take `arg`.
    pub(super) fn candidate_froms(
        &self,
        owner: DefId,
        arg: &Ty,
        name: &str,
        target: Option<&Ty>,
    ) -> Vec<(DefId, Ty)> {
        self.conversion_fns(owner, name)
            .into_iter()
            .filter_map(|(d, p)| {
                let Some(target) = target.filter(|t| t.is_known()) else {
                    return Some((d, p));
                };
                let (_, ret, _, _) = self.t.signature(d)?;
                let ret = match (name, ret) {
                    // `try_from` gives a `Result<Self, _>`.
                    ("try_from", Ty::Adt(_, args)) if !args.is_empty() => args[0].clone(),
                    (_, ret) => ret,
                };
                let mut map = HashMap::default();
                if !super::match_ty(&ret, target, &mut map) {
                    return None;
                }
                let p = p.subst(&map);
                (p == *arg || !p.is_known() || self.could_pass(arg, &p)).then_some((d, p))
            })
            .collect()
    }

    /// How a `src` becomes a `target`, for `x.into()` and `?`: `Ok(None)`
    /// if it already is one, `Ok(Some(..))` through the target's `from`,
    /// `Err(())` if there's no `From`; `None` while a type isn't known.
    #[allow(clippy::type_complexity)]
    pub(super) fn conversion(
        &self,
        src: &Ty,
        target: &Ty,
    ) -> Option<Result<Option<(DefId, Vec<Ty>)>, ()>> {
        let (src, target) = (self.finalize(src), self.finalize(target));
        if !target.is_known() || !src.is_known() {
            return None;
        }
        if src == target {
            return Some(Ok(None));
        }
        let owner = self.conversion_owner(&target);
        let Some(def) = owner.and_then(|o| self.select_from(o, &src, "from", Some(&target))) else {
            return Some(Err(()));
        };
        let generics = self.t.signature(def).map(|s| s.3).unwrap_or_default();
        let type_args = match &target {
            Ty::Adt(_, args) if args.len() == generics.len() => args.clone(),
            // `impl<E: Error> From<E> for Box<dyn Error>`: `E` from what's
            // converted.
            _ if !generics.is_empty() => {
                let mut map = HashMap::default();
                if let Some(param) = self.t.signature(def).and_then(|s| s.0.first().cloned()) {
                    super::match_ty(&param, &src, &mut map);
                }
                generics
                    .iter()
                    .map(|g| map.get(g).cloned().unwrap_or(Ty::Unknown))
                    .collect()
            }
            _ => Vec::new(),
        };
        Some(Ok(Some((def, type_args))))
    }

    /// Where a conversion into `target` looks for its `from`s: the type's
    /// definition (`Box`'s for `Box<dyn Error>`), or the primitive's.
    pub(super) fn conversion_owner(&self, target: &Ty) -> Option<DefId> {
        match target {
            Ty::Adt(d, _) => Some(*d),
            Ty::Box(_) => self.t.res.lang(LangItem::Box),
            t => self.t.primitive(t),
        }
    }

    /// The targets of a type parameter's `Into<X>` bounds, when they're
    /// all known (`None` for other types, whose bounds aren't read here).
    pub(super) fn bound_into_targets(&self, src: &Ty) -> Option<Vec<Ty>> {
        let Ty::Param(g) = src else {
            return None;
        };
        let mut out = Vec::new();
        for tr in self.t.trait_bounds.get(g)? {
            if self.t.res.def(*tr).name != "Into" {
                continue;
            }
            let to = self.t.bound_args.get(&(*g, *tr))?.first()?;
            let to = self.finalize(&self.t.lower(to, &self.self_ty, &self.allowed));
            if !to.is_known() {
                return None;
            }
            out.push(to);
        }
        (!out.is_empty()).then_some(out)
    }

    /// For `x.into()` on a value of a generic type (`T: Into<i64>`, or an
    /// associated type), into a known type: the target's `from`s that take
    /// a value of a known, non-generic type, one of which each instance
    /// calls (none when the target has no `from`: an instance converts its
    /// own type, as `impl<T> From<T> for T`). `None` otherwise.
    pub(super) fn generic_from(&self, src: &Ty, target: &Ty) -> Option<Vec<(DefId, Ty, Vec<Ty>)>> {
        let (src, target) = (self.finalize(src), self.finalize(target));
        fn generic(t: &Ty) -> bool {
            match t {
                Ty::Param(_) | Ty::Assoc(..) => true,
                Ty::Ref(_, t) => generic(t),
                Ty::Adt(_, args) => args.iter().any(generic),
                _ => false,
            }
        }
        if !generic(&src) || generic(&target) || !target.is_known() {
            return None;
        }
        let owner = match &target {
            Ty::Adt(d, _) => *d,
            t => self.t.primitive(t)?,
        };
        // With the impl's parameters the target decides (`u8` for an
        // `Option<u8>` from `impl<T> From<T> for Option<T>`), and the type
        // arguments of its `from` for them.
        let from: Vec<(DefId, Ty, Vec<Ty>)> = self
            .conversion_fns(owner, "from")
            .into_iter()
            .filter_map(|(d, p)| {
                let (_, ret, _, generics) = self.t.signature(d)?;
                let mut map = HashMap::default();
                if !super::match_ty(&ret, &target, &mut map) {
                    return None;
                }
                let p = p.subst(&map);
                let args: Option<Vec<Ty>> = generics.iter().map(|g| map.get(g).cloned()).collect();
                (p.is_known() && !generic(&p)).then_some((d, p, args?))
            })
            .collect();
        Some(from)
    }

    /// The target's `try_from` for a `src`, for `x.try_into()`: `Err(())`
    /// if there's no `TryFrom`; `None` while a type isn't known.
    #[allow(clippy::type_complexity)]
    pub(super) fn try_conversion(
        &self,
        src: &Ty,
        target: &Ty,
    ) -> Option<Result<(DefId, Vec<Ty>), ()>> {
        let (src, target) = (self.finalize(src), self.finalize(target));
        if !target.is_known() || !src.is_known() {
            return None;
        }
        let owner = match &target {
            Ty::Adt(d, _) => Some(*d),
            t => self.t.primitive(t),
        };
        let Some(def) = owner.and_then(|o| self.select_from(o, &src, "try_from", Some(&target)))
        else {
            return Some(Err(()));
        };
        let generics = self.t.signature(def).map(|s| s.3).unwrap_or_default();
        let type_args = match &target {
            Ty::Adt(_, args) if args.len() == generics.len() => args.clone(),
            _ => Vec::new(),
        };
        Some(Ok((def, type_args)))
    }

    /// A `String` and a `str` (either way round), which compare as text.
    pub(super) fn is_text_pair(&self, a: &Ty, b: &Ty) -> bool {
        let string =
            |t: &Ty| matches!(self.shallow(t), Ty::Adt(d, _) if Some(d) == self.t.string_def);
        let text = |t: &Ty| matches!(self.shallow(t), Ty::Str);
        (string(a) && text(b)) || (text(a) && string(b))
    }

    pub(super) fn could_pass(&self, arg: &Ty, param: &Ty) -> bool {
        match (self.shallow(arg), param) {
            (_, Ty::Param(_) | Ty::Unknown) | (Ty::Unknown, _) => true,
            (Ty::Infer(v), p) => match self.vars[v as usize].0 {
                VarKind::Int => matches!(p, Ty::Int(_)),
                VarKind::Float => matches!(p, Ty::Float(_)),
                VarKind::General => true,
            },
            (Ty::Adt(a, _), Ty::Adt(b, _)) => a == *b,
            // `&String` where `&str` is expected.
            (Ty::Ref(_, a), Ty::Ref(_, b))
                if matches!(**b, Ty::Str)
                    && matches!(self.shallow(&a), Ty::Adt(d, _) if Some(d) == self.t.string_def) =>
            {
                true
            }
            (Ty::Ref(_, a), Ty::Ref(_, b)) => self.could_pass(&a, b),
            (a, b) => {
                std::mem::discriminant(&a) == std::mem::discriminant(b)
                    && !matches!(a, Ty::Adt(..) | Ty::Ref(..))
            }
        }
    }

    /// `value?`: the success value of an `Option` or `Result`. The function
    /// must return the same kind, its error type the same or one with a
    /// `From` for this one.
    pub(super) fn try_expr(&mut self, value: &Ty, span: Span) -> Ty {
        let value = self.deep(value);
        let Ty::Adt(d, args) = &value else {
            return Ty::Unknown;
        };
        let is_option = Some(*d) == self.t.option_def();
        if !(is_option || Some(*d) == self.t.result_def()) || args.is_empty() {
            return Ty::Unknown;
        }
        let ret = self.deep(&self.ret.clone());
        self.try_against(&value, &ret, span);
        args[0].clone()
    }

    /// `?` on `value` (an `Option` or `Result`) where the function (or
    /// closure) returns `ret`: the same type, its error converted.
    fn try_against(&mut self, value: &Ty, ret: &Ty, span: Span) {
        let Ty::Adt(d, args) = value else {
            return;
        };
        let name = self.t.res.def(*d).name.clone();
        match ret {
            Ty::Adt(r, rargs) if r == d => {
                // `Result<_, E>`: the same error type, or one the function's
                // error type has a `From` for (`?` converts it).
                if let (Some(e1), Some(e2)) = (args.get(1), rargs.get(1)) {
                    let (e1, e2) = (self.deep(e1), self.deep(e2));
                    // (An error type still being worked out, like `parse()`'s
                    // `F::Err`, is decided later; a plain unknown is this
                    // function's.)
                    if !matches!(e1, Ty::Infer(_)) && e2.is_known() && e1 != e2 {
                        self.try_checks.push((span, e1, e2));
                    } else if !self.unify(&e2, &e1) {
                        self.mismatch(&e2, &e1, span);
                    }
                }
            }
            // A closure's return type, not known yet (`.map(|p| { let n:
            // i64 = p.parse()?; Ok(n) })`): once the function says what it
            // is.
            Ty::Infer(_) => self.later_tries.push((span, value.clone(), ret.clone())),
            Ty::Unknown => {}
            _ => {
                let what = self.describe(ret);
                self.diagnostics.push(
                    Diagnostic::error(
                        format!("`?` can only be used in a function that returns `{name}`; this one returns `{what}`"),
                        span,
                    )
                    .with_code("E0277"),
                );
            }
        }
    }

    /// [`Self::try_against`] for the `?`s in closures, at the end of the
    /// function.
    pub(super) fn check_later_tries(&mut self) {
        for (span, value, ret) in std::mem::take(&mut self.later_tries) {
            let (value, ret) = (self.deep(&value), self.deep(&ret));
            if !matches!(ret, Ty::Infer(_)) {
                self.try_against(&value, &ret, span);
            }
        }
    }
}
