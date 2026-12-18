//! Coercions: references to `dyn`, function items to pointers, and the common type of branches.

use super::*;

/// [`FnCx::unsizing`]'s answer: the type arguments to unify, the type that
/// becomes a `dyn`, and the `dyn Trait`.
type Unsizing = (Vec<(Ty, Ty)>, Ty, Ty);

impl<'t, 'a> FnCx<'t, 'a> {
    /// A pointer to `ai` becoming a pointer to `ei`, a `dyn Trait`: checks
    /// that the type implements the trait and records where it happens.
    pub(super) fn dyn_coercion(&mut self, ai: &Ty, ei: &Ty, span: Span) -> bool {
        let Ty::Dyn(tr, args, auto) = self.shallow(ei) else {
            unreachable!()
        };
        let inner = self.deep(ai);
        // A closure as a `dyn Fn(A) -> R`: its signature is that.
        if let (Some((params, ret)), [Ty::Tuple(ps), r]) =
            (self.fn_like_signature(&inner), args.as_slice())
        {
            let ok = params.len() == ps.len()
                && params.iter().zip(ps).all(|(a, b)| self.unify(a, b))
                && self.unify(&ret, r);
            if !ok {
                self.mismatch(&Ty::Dyn(tr, args.clone(), auto), &inner, span);
            }
        }
        // A `Box<dyn Fn*>`, `&dyn Fn`, `&mut dyn FnMut` as a `dyn Fn*`: by
        // the standard library's impls (`Box<F>` is what `F` is, `&F` is
        // `Fn` if `F` is, `&mut F` is `FnMut` if `F` is).
        self.check_fn_object_as_dyn(&inner, tr, &args, auto, span);
        // A closure as a `dyn Fn` or `dyn FnMut` may be called again: it
        // can't move out of what it captured (written here, rustc's E0507;
        // held by a variable, E0525).
        if let Ty::Closure(id, _) = inner {
            let name = self.t.res.def(tr).name.as_str();
            if matches!(name, "Fn" | "FnMut") {
                let written_here = span.start <= id && id < span.end;
                self.repeated_closures
                    .push((id, name == "FnMut", (!written_here).then_some(span)));
            }
        }
        // `dyn Display` (`dyn Debug`): what prints with `{}` (`{:?}`), whose
        // formatting may be the compiler's (`Vec`'s `Debug`).
        let printable = [
            (LangItem::Display, format::Kind::Display),
            (LangItem::Debug, format::Kind::Debug),
        ]
        .into_iter()
        .any(|(item, kind)| {
            self.t.res.lang(item) == Some(tr) && self.t.printable(&inner, kind).is_ok()
        });
        if let Ty::Adt(d, _) = inner
            && !printable
        {
            // Its own impl, or a blanket one (`impl<T: 'static> Any for T`).
            if !self.implements(&inner, tr, 0) {
                let ty = self.t.res.def(d).name.clone();
                let trait_name = self.t.res.def(tr).name.clone();
                self.diagnostics.push(
                            Diagnostic::error(
                                format!("`{ty}` doesn't implement `{trait_name}`, so it can't be used as `dyn {trait_name}`"),
                                span,
                            )
                            .with_code("E0277"),
                        );
            }
        }
        // `dyn Trait + Send`: the value must be.
        self.check_auto_traits(&inner, auto, span);
        self.dyn_coercions.push((span, inner, tr, auto));
        true
    }

    /// A pointer to a `dyn Fn*` becoming a `dyn Fn*` itself
    /// ([`Self::dyn_coercion`]): E0277 unless it implements the trait, as
    /// rustc reports it; the signatures must agree.
    fn check_fn_object_as_dyn(
        &mut self,
        inner: &Ty,
        tr: DefId,
        args: &[Ty],
        auto: AutoTraits,
        span: Span,
    ) {
        // Fn = 0, FnMut = 1, FnOnce = 2: a trait implies the ones after it.
        let rank = |name: &str| match name {
            "Fn" => Some(0u8),
            "FnMut" => Some(1),
            "FnOnce" => Some(2),
            _ => None,
        };
        let Some(want) = rank(&self.t.res.def(tr).name) else {
            return;
        };
        let (mutable, pointee) = match inner {
            Ty::Box(t) => (None, self.shallow(t)),
            Ty::Ref(m, t) => (Some(*m), self.shallow(t)),
            _ => return,
        };
        let Ty::Dyn(src_tr, src_args, _) = &pointee else {
            return;
        };
        let Some(has) = rank(&self.t.res.def(*src_tr).name) else {
            return;
        };
        // Whether it implements the trait wanted; if not, the type rustc
        // names, what that implements, and what it must.
        let refused = match mutable {
            None => (has > want).then_some((false, has, want)),
            Some(false) => (has != 0).then_some((true, has, 0)),
            Some(true) if has == 2 => Some((false, 2, 1)),
            Some(true) => (want == 0).then_some((true, 1, 0)),
        };
        if let Some((outer, has, needed)) = refused {
            let res = self.t.res;
            let names = ["Fn", "FnMut", "FnOnce"];
            let target = Ty::Dyn(tr, args.to_vec(), AutoTraits::default()).display(res);
            let target = target.strip_prefix("dyn ").unwrap_or(&target).to_string();
            let found = if outer { inner } else { &pointee }.display(res);
            // (`&dyn FnMut()`'s note names the `dyn`.)
            let implementor = if outer && mutable == Some(true) {
                found.clone()
            } else {
                pointee.display(res)
            };
            self.diagnostics.push(
                Diagnostic::error(
                    format!("expected an `{target}` closure, found `{found}`"),
                    span,
                )
                .with_code("E0277")
                .with_note(format!(
                    "`{implementor}` implements `{}`, but it must implement `{}`, which is more general",
                    names[has as usize], names[needed as usize]
                )),
            );
            return;
        }
        if let ([Ty::Tuple(ps), r], [Ty::Tuple(qs), q]) = (args, src_args.as_slice()) {
            let ok = ps.len() == qs.len()
                && ps.iter().zip(qs).all(|(a, b)| self.unify(a, b))
                && self.unify(r, q);
            if !ok {
                self.mismatch(&Ty::Dyn(tr, args.to_vec(), auto), inner, span);
            }
        }
    }

    /// Checks that a value of type `actual` can be used where `expected` is
    /// needed, allowing Rust's simple coercions.
    pub(super) fn coerce(&mut self, actual: &Ty, expected: &Ty, span: Span) {
        let deferred = self.deferred.len();
        self.coerce_now(actual, expected, span);
        for d in &mut self.deferred[deferred..] {
            d.2.get_or_insert(span);
        }
        self.retry_deferred(false);
    }

    /// Compares again what was compared with an associated type of a type
    /// still to be inferred, now that it may be known; at the end of the
    /// function (`last`), whatever it is, reporting a mismatch.
    pub(super) fn retry_deferred(&mut self, last: bool) {
        // A bound deciding a type argument, once its associated type is a
        // type (not, in generic code, a parameter's).
        if !self.decided_by_bounds.is_empty() {
            for (assoc, fixed) in std::mem::take(&mut self.decided_by_bounds) {
                let resolved = self.deep(&assoc);
                if resolved.mentions_assoc() || matches!(resolved, Ty::Infer(_) | Ty::Unknown) {
                    if !last {
                        self.decided_by_bounds.push((assoc, fixed));
                    } else if let Ty::Infer(v) = self.shallow(&fixed)
                        && self.vars[v as usize].0 == VarKind::General
                        && resolved.is_known()
                    {
                        // Generic code (`I::Item`): what nothing else
                        // decided is the associated type itself.
                        self.unify(&fixed, &resolved);
                    }
                    continue;
                }
                self.unify(&resolved, &fixed);
            }
        }
        if self.deferred.is_empty() {
            return;
        }
        for (a, b, span) in std::mem::take(&mut self.deferred) {
            let (a, b) = (self.deep(&a), self.deep(&b));
            let waiting = |t: &Ty| matches!(t, Ty::Assoc(base, _) if !base.is_known());
            if !last && (waiting(&a) || waiting(&b)) {
                self.deferred.push((a, b, span));
                continue;
            }
            let before = self.deferred.len();
            if !self.unify(&a, &b)
                && let Some(span) = span
            {
                self.mismatch(&a, &b, span);
            }
            if last {
                self.deferred.truncate(before);
            }
        }
    }

    fn coerce_now(&mut self, actual: &Ty, expected: &Ty, span: Span) {
        let (mut a, e) = (self.shallow(actual), self.shallow(expected));
        // Deref coercion: `&&T` (or `&mut &mut T`) where `&T` (`&mut T`)
        // is expected, as with `&res` for a `Res<T>`.
        if let Ty::Ref(m2, ei) = &e
            && !matches!(
                self.shallow(ei),
                Ty::Ref(..) | Ty::Infer(_) | Ty::Unknown | Ty::Dyn(..)
            )
        {
            let mut derefs = 0;
            // `&Box<T>` where `&T` is expected, too: a box is laid out like
            // a reference, so it's the same deref.
            // (Not past what's expected: `&b` for a `&Box<dyn Fn()>` stays
            // the box.)
            while let Ty::Ref(m1, ai) = &a
                && self.deep(ai) != self.deep(ei)
                && let Some((m3, inner)) = match self.shallow(ai) {
                    Ty::Ref(m3, inner) => Some((m3, inner)),
                    Ty::Box(inner) => Some((*m1, inner)),
                    _ => None,
                }
                && (!*m2 || (*m1 && m3))
            {
                a = Ty::Ref(m3, inner);
                derefs += 1;
            }
            if derefs > 0 {
                self.deref_coercions.push((span, derefs));
            }
        }
        // `&String` where `&str` is expected: its text.
        if let (Ty::Ref(m1, ai), Ty::Ref(false, ei)) = (&a, &e)
            && matches!(self.shallow(ei), Ty::Str)
            && matches!(self.shallow(ai), Ty::Adt(d, _) if Some(d) == self.t.string_def)
        {
            let _ = m1;
            self.string_derefs.push(span);
            a = Ty::Ref(false, Box::new(Ty::Str));
        }
        // `&PathBuf` where `&Path` is expected: what it dereferences to
        // through `Deref`, as in Rust (to a type that's known, or a struct
        // or enum whose arguments are still to be inferred: `&Arc<P<u8>>`
        // for a `&P<T>`).
        if let (Ty::Ref(_, ai), Ty::Ref(false, ei)) = (&a, &e)
            && let Ty::Adt(from, _) = self.shallow(ai)
            && let target = self.deep(ei)
            && (target.is_known() || matches!(&target, Ty::Adt(d, _) if *d != from))
            && self.deep(ai) != target
            && !matches!(target, Ty::Dyn(..) | Ty::Slice(_))
        {
            let mut steps = vec![self.deep(ai)];
            let mut cur = self.deep(ai);
            for _ in 0..4 {
                let Some(next) = self.deref_target(&cur) else {
                    break;
                };
                let next = self.deep(&next);
                let same_adt = !target.is_known()
                    && matches!((&next, &target), (Ty::Adt(x, _), Ty::Adt(y, _)) if x == y);
                if same_adt {
                    self.unify(&next, &target);
                }
                let next = self.deep(&next);
                steps.push(next.clone());
                if same_adt || next == target {
                    self.deref_target_coercions.push((span, steps));
                    a = Ty::Ref(false, Box::new(next));
                    break;
                }
                cur = next;
            }
        }
        // `&Vec<T>` or `&[T; N]` where `&[T]` is expected: a slice of it.
        if let (Ty::Ref(m1, ai), Ty::Ref(m2, ei)) = (&a, &e)
            && (*m1 || !*m2)
            && let Ty::Slice(elem) = self.shallow(ei)
        {
            // (The elements must be of the slice's type: a `[&Sq; 2]` isn't
            // a `[&dyn Area]`, whose elements are twice the size.)
            let from = match self.shallow(ai) {
                Ty::Adt(d, args) if Some(d) == self.t.vec_def && args.len() == 1 => {
                    Some((self.unify(&args[0], &elem), SliceFrom::Vec))
                }
                Ty::Array(t, n) if n != ARRAY_LEN_UNKNOWN => {
                    Some((self.unify(&t, &elem), SliceFrom::Array(n)))
                }
                _ => None,
            };
            if let Some((same, from)) = from {
                if same {
                    self.slice_coercions.push((span, from));
                } else {
                    self.mismatch(&e, &a, span);
                }
                return;
            }
        }
        let ok = match (&a, &e) {
            // `&T` (or `&mut T`) where `&dyn Trait` is expected, for a type
            // that implements the trait.
            (Ty::Ref(m1, ai), Ty::Ref(m2, ei))
                if (*m1 || !*m2)
                    && matches!(self.shallow(ei), Ty::Dyn(..))
                    && !matches!(self.shallow(ai), Ty::Dyn(..)) =>
            {
                self.dyn_coercion(ai, ei, span)
            }
            // `Box<T>` where `Box<dyn Trait>` is expected.
            (Ty::Box(ai), Ty::Box(ei))
                if matches!(self.shallow(ei), Ty::Dyn(..))
                    && !matches!(self.shallow(ai), Ty::Dyn(..)) =>
            {
                self.dyn_coercion(ai, ei, span)
            }
            // `Rc<T>` where `Rc<dyn Trait>` is expected, or `Rc<RefCell<T>>`
            // where `Rc<RefCell<dyn Trait>>` is (Rust's `CoerceUnsized`).
            (Ty::Adt(..), Ty::Adt(..))
                if let Some((pairs, inner, dyn_ty)) = self.unsizing(&a, &e) =>
            {
                pairs.iter().all(|(x, y)| self.unify(x, y))
                    && self.dyn_coercion(&inner, &dyn_ty, span)
            }
            // A function, or a closure that captures nothing, where a
            // `fn` pointer is expected.
            (Ty::FnDef(..) | Ty::Closure(..), Ty::FnPtr(ps, r)) => self.fn_pointer(&a, ps, r, span),
            // `&[T; N]` where `&[T]` is expected (`&mut` to `&mut` or `&`,
            // never `&` to `&mut`).
            (Ty::Ref(am, ai), Ty::Ref(em, ei))
                if (*am || !*em)
                    && let (Ty::Array(x, _), Ty::Slice(y)) =
                        (self.shallow(ai), self.shallow(ei)) =>
            {
                self.unify(&x, &y)
            }
            // `&mut T` where `&T` is expected.
            (Ty::Ref(true, ai), Ty::Ref(false, ei)) => self.unify(ai, ei),
            _ => self.unify(&e, &a),
        };
        if !ok {
            // `Rc<W<dyn Trait>>` for a `struct W<T>`: the type is what's
            // wrong (rustc's E0277).
            if let Some((d, dyn_ty)) = self.sized_dyn_pointee(&e) {
                let res = self.t.res;
                let (name, param) = (
                    &res.def(d).name,
                    self.t.adts[&d]
                        .generics
                        .last()
                        .map_or("T", |g| &res.def(*g).name),
                );
                self.diagnostics.push(
                    Diagnostic::error(
                        format!(
                            "the size for values of type `{}` cannot be known at compilation time",
                            dyn_ty.display(res)
                        ),
                        span,
                    )
                    .with_code("E0277")
                    .with_note(format!("`{name}`'s `{param}` must be `Sized`"))
                    .with_help(format!(
                        "write `{param}: ?Sized` in `struct {name}` to allow it"
                    )),
                );
                return;
            }
            self.mismatch(&e, &a, span);
        }
    }

    /// A function item's or closure's parameter and return types, for its
    /// generic arguments.
    pub(super) fn fn_like_signature(&self, ty: &Ty) -> Option<(Vec<Ty>, Ty)> {
        match ty {
            Ty::FnDef(d, args) => {
                let (params, ret, _, generics) = self.t.signature(*d)?;
                let map: HashMap<DefId, Ty> =
                    generics.iter().copied().zip(args.iter().cloned()).collect();
                if map.len() != generics.len() {
                    return None;
                }
                Some((
                    params.iter().map(|t| t.subst(&map)).collect(),
                    ret.subst(&map),
                ))
            }
            Ty::Closure(id, args) => self.closure_signature(*id, args),
            _ => None,
        }
    }

    /// `f` (a function or a closure) as a `fn(ps) -> r`.
    pub(super) fn fn_pointer(&mut self, f: &Ty, ps: &[Ty], r: &Ty, span: Span) -> bool {
        if let Ty::Closure(id, _) = f {
            self.closure_pointers.push((*id, span));
        }
        let Some((params, ret)) = self.fn_like_signature(f) else {
            return true;
        };
        let ok = params.len() == ps.len()
            && params.iter().zip(ps).all(|(a, b)| self.unify(a, b))
            && self.unify(&ret, r);
        if ok {
            self.fn_pointers.push(span);
        }
        ok
    }

    /// `Box<dyn Trait>`, a reference to a `dyn Trait`, or an `Rc<dyn
    /// Trait>` (`Rc<RefCell<dyn Trait>>`): a pointer a value becomes.
    pub(super) fn is_dyn_pointer(&self, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Box(t) | Ty::Ref(_, t) => matches!(self.shallow(&t), Ty::Dyn(..)),
            Ty::Adt(d, args) => {
                self.coerce_unsized(d) && args.last().is_some_and(|t| self.dyn_tailed(t))
            }
            _ => false,
        }
    }

    /// Whether `d` is a pointer that can point to an unsized value (`Rc`,
    /// `Arc`: it implements `__CoerceUnsized`, the library's Rust's
    /// `CoerceUnsized`).
    fn coerce_unsized(&self, d: DefId) -> bool {
        let Some(cu) = self.t.res.lang(LangItem::CoerceUnsized) else {
            return false;
        };
        self.t
            .res
            .impls
            .iter()
            .any(|i| i.self_ty == Some(d) && i.trait_ == Some(cu))
    }

    /// Whether a struct's last field is its last type parameter
    /// (`RefCell<T>`'s `value: T`), and that parameter `?Sized`, so that it
    /// can end in a `dyn Trait`. (Code generation lays out only the
    /// structs with a `?Sized` parameter for that: a `struct W<T>` can't
    /// be one, as in Rust.)
    fn unsized_tail_param(&self, d: DefId) -> bool {
        self.tail_param(d)
            && self
                .t
                .adts
                .get(&d)
                .is_some_and(|info| info.tail_maybe_unsized)
    }

    /// Whether a struct's last field is its last type parameter, `?Sized`
    /// or not.
    fn tail_param(&self, d: DefId) -> bool {
        let Some(info) = self.t.adts.get(&d) else {
            return false;
        };
        let Some(&last) = info.generics.last() else {
            return false;
        };
        let ty = match &info.fields {
            Fields::Named(fields) => fields.last().map(|f| &f.2),
            Fields::Tuple(fields) => fields.last(),
            Fields::Unit => None,
        };
        let name = &self.t.res.def(last).name;
        matches!(ty, Some(ast::Ty { kind: ast::TyKind::Path(p), .. })
            if p.segments.len() == 1 && p.segments[0].args.is_none() && &p.segments[0].ident.name == name)
    }

    /// A `dyn Trait`, or a struct ending in one (`RefCell<dyn Trait>`): an
    /// unsized type.
    pub(super) fn dyn_tailed(&self, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Dyn(..) => true,
            Ty::Adt(d, args) => {
                self.unsized_tail_param(d) && args.last().is_some_and(|t| self.dyn_tailed(t))
            }
            _ => false,
        }
    }

    /// In a type written as a struct ending in a `dyn Trait` (`W<dyn
    /// Trait>`), the first struct whose last parameter is `Sized` (`struct
    /// W<T>`), and the `dyn Trait`: a type that can't exist (E0277).
    fn sized_dyn_tail(&self, ty: &Ty) -> Option<(DefId, Ty)> {
        let Ty::Adt(d, args) = self.shallow(ty) else {
            return None;
        };
        if !self.tail_param(d) {
            return None;
        }
        let last = args.last()?;
        if self.unsized_tail_param(d) {
            self.sized_dyn_tail(last)
        } else {
            self.dyn_tail_of(last).map(|t| (d, t))
        }
    }

    /// The `dyn Trait` that `ty` is, or ends in through structs' last
    /// fields, `?Sized` or not.
    fn dyn_tail_of(&self, ty: &Ty) -> Option<Ty> {
        match self.shallow(ty) {
            Ty::Dyn(..) => Some(ty.clone()),
            Ty::Adt(d, args) if self.tail_param(d) => self.dyn_tail_of(args.last()?),
            _ => None,
        }
    }

    /// The pointer's pointee in `ty` (`Rc<W<dyn Trait>>`'s `W<dyn
    /// Trait>`), if it is one that can't exist: see
    /// [`Self::sized_dyn_tail`].
    fn sized_dyn_pointee(&self, ty: &Ty) -> Option<(DefId, Ty)> {
        match self.shallow(ty) {
            Ty::Adt(d, args) if self.coerce_unsized(d) => self.sized_dyn_tail(args.last()?),
            Ty::Box(t) | Ty::Ref(_, t) => self.sized_dyn_tail(&t),
            _ => None,
        }
    }

    /// `Rc<T>` (`actual`) becoming an `Rc<dyn Trait>` (`expected`), or
    /// `Rc<RefCell<T>>` an `Rc<RefCell<dyn Trait>>`: the other type
    /// arguments, which must be the same, `T` and the `dyn Trait`.
    fn unsizing(&self, actual: &Ty, expected: &Ty) -> Option<Unsizing> {
        let (Ty::Adt(d, xs), Ty::Adt(d2, ys)) = (self.shallow(actual), self.shallow(expected))
        else {
            return None;
        };
        if d != d2 || xs.len() != ys.len() || !self.coerce_unsized(d) {
            return None;
        }
        let mut pairs = Vec::new();
        let (mut xs, mut ys) = (xs, ys);
        loop {
            let (x, y) = (xs.pop()?, ys.pop()?);
            pairs.extend(xs.into_iter().zip(ys));
            match (self.shallow(&x), self.shallow(&y)) {
                // (A number whose type is still open is one: `Rc::new(1)`.)
                (Ty::Infer(v), _) if self.vars[v as usize].0 == VarKind::General => return None,
                (Ty::Dyn(..) | Ty::Unknown, _) => return None,
                (inner, Ty::Dyn(..)) => return Some((pairs, inner, y)),
                (Ty::Adt(p, pa), Ty::Adt(q, qa)) if p == q && self.unsized_tail_param(p) => {
                    (xs, ys) = (pa, qa);
                }
                _ => return None,
            }
        }
    }

    /// A type that branches and elements are each coerced to, rather than
    /// unified with: a `dyn` pointer, or a `fn` pointer.
    /// A call's result type, `ret`, where `expected` is wanted (Rust's
    /// expectation): each of its unknowns where `expected` is known becomes
    /// that, so the arguments that decide it are checked against it:
    /// `Err(Box::new(e))` coerces to `Box<dyn Error>`, and `Err(s.into())`
    /// knows its target.
    pub(super) fn expect_result(&mut self, ret: &Ty, expected: &Ty) {
        match (self.shallow(ret), self.shallow(expected)) {
            // (Not to an unsized type: `Rc::new(L)` where an `Rc<dyn
            // Trait>` is expected makes an `Rc<L>`, which then becomes it.)
            (r @ Ty::Infer(v), x)
                if self.vars[v as usize].0 == VarKind::General
                    && self.deep(&x).is_known()
                    && self.dyn_tail_of(&x).is_none() =>
            {
                self.unify(&r, &x);
            }
            (Ty::Adt(a, ra), Ty::Adt(b, xa)) if a == b && ra.len() == xa.len() => {
                for (r, x) in ra.iter().zip(&xa) {
                    self.expect_result(r, x);
                }
            }
            (Ty::Tuple(ra), Ty::Tuple(xa)) if ra.len() == xa.len() => {
                for (r, x) in ra.iter().zip(&xa) {
                    self.expect_result(r, x);
                }
            }
            _ => {}
        }
    }

    pub(super) fn is_coercion_target(&self, ty: &Ty) -> bool {
        self.is_dyn_pointer(ty) || matches!(self.shallow(ty), Ty::FnPtr(..))
    }

    /// Whether `ty` holds a `dyn` pointer in its type arguments (`Result<u32,
    /// Box<dyn Error>>`, `Option<Box<dyn Shape>>`): an `if` or `match` with
    /// that type gives each branch it as its expected type, so that a
    /// `Box::new(..)` inside one (`Err(Box::new(e))`) becomes it, as in Rust.
    pub(super) fn holds_coercion_target(&self, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Adt(_, args) | Ty::Tuple(args) => args
                .iter()
                .any(|t| self.is_dyn_pointer(t) || self.holds_coercion_target(t)),
            // `[Box<dyn Fn()>; 2]`, `&[Box<dyn Fn()>]`, and `&[&[f64]]`: its
            // elements' arrays (`&[&[1.0], &[2.0, 3.0]]`) become slices.
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Ref(_, t) => {
                self.is_dyn_pointer(&t)
                    || matches!(self.shallow(&t), Ty::Ref(_, s) if matches!(self.shallow(&s), Ty::Slice(_)))
                    || self.holds_coercion_target(&t)
            }
            _ => false,
        }
    }

    /// Two different functions (or closures) where one type is needed:
    /// the `fn` pointer both become, as in Rust.
    pub(super) fn fn_lub(&self, a: &Ty, b: &Ty) -> Option<Ty> {
        let (a, b) = (self.deep(a), self.deep(b));
        let same = match (&a, &b) {
            (Ty::FnDef(x, _), Ty::FnDef(y, _)) => x == y,
            (Ty::Closure(x, _), Ty::Closure(y, _)) => x == y,
            (Ty::FnDef(..) | Ty::Closure(..), Ty::FnDef(..) | Ty::Closure(..)) => false,
            _ => return None,
        };
        if same {
            return None;
        }
        let (params, ret) = self.fn_like_signature(&a)?;
        Some(Ty::FnPtr(params, Box::new(ret)))
    }

    /// For a `dyn Fn(A) -> R` behind references and boxes, `[A]` and `R`.
    pub(super) fn dyn_fn_signature(&self, ty: &Ty) -> Option<(Vec<Ty>, Ty)> {
        let mut ty = self.shallow(ty);
        while let Ty::Ref(_, inner) | Ty::Box(inner) = ty {
            ty = self.shallow(&inner);
        }
        let Ty::Dyn(tr, args, _) = ty else {
            return None;
        };
        if !matches!(self.t.res.def(tr).name.as_str(), "Fn" | "FnMut" | "FnOnce") {
            return None;
        }
        match args.as_slice() {
            [Ty::Tuple(ps), r] => Some((ps.clone(), r.clone())),
            _ => None,
        }
    }

    /// A closure's parameter and result types: one in this body, or one a
    /// function returning `impl Fn` returns (for its generic arguments).
    pub(super) fn closure_signature(&self, id: u32, args: &[Ty]) -> Option<(Vec<Ty>, Ty)> {
        if let Some(info) = self.closures.get(&id) {
            return Some((info.params.clone(), info.ret.clone()));
        }
        let opaque = self.t.opaque.lock().unwrap_or_else(|e| e.into_inner());
        let info = opaque.closures.get(&id)?;
        let map: HashMap<DefId, Ty> = info
            .generics
            .iter()
            .copied()
            .zip(args.iter().cloned())
            .collect();
        Some((
            info.params.iter().map(|t| t.subst(&map)).collect(),
            info.ret.subst(&map),
        ))
    }

    /// A closure returned as `impl Fn(A) -> R`: its signature is that.
    pub(super) fn fit_fn_bounds(&mut self, ret: &Ty, bounds: &[ast::GenericBound]) {
        let ty = self.deep(ret);
        let Some((params, result)) = self.fn_like_signature(&ty) else {
            return;
        };
        for b in bounds {
            let ast::GenericBound::Trait { path, .. } = b else {
                continue;
            };
            let Some(seg) = path.segments.last() else {
                continue;
            };
            if let Some(ast::GenericArgs::Parenthesized { inputs, output, .. }) = &seg.args
                && matches!(seg.ident.name.as_str(), "Fn" | "FnMut" | "FnOnce")
                && inputs.len() == params.len()
            {
                for (p, t) in params.iter().zip(inputs) {
                    let t = self.lower(t);
                    self.unify(p, &t);
                }
                let r = output.as_ref().map_or(Ty::Unit, |t| self.lower(t));
                self.unify(&result, &r);
            }
        }
    }
}
