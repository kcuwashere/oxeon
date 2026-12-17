//! Calls and paths to functions.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    /// Checks a call. `receiver` is the receiver's type for method calls.
    pub(super) fn call(
        &mut self,
        def: DefId,
        args: &[ast::Expr],
        receiver: Option<&Ty>,
        span: Span,
    ) -> Ty {
        self.check_unsafe_call(def, span);
        // Explicit type arguments (`f::<T>`), and `Self` for `T::f(..)`,
        // are for this call only.
        let explicit = std::mem::take(&mut self.explicit_type_args);
        let explicit_self = self.explicit_self.take();
        let explicit_trait_args = std::mem::take(&mut self.explicit_trait_args);
        let explicit_owner = self.explicit_owner.take();
        let raw_params = self.t.signature(def).map(|s| s.0).unwrap_or_default();
        let is_method = receiver.is_some();
        let Some((params, ret, has_self, generics)) = self.t.signature(def) else {
            for a in args {
                self.expr(a);
            }
            return Ty::Unknown;
        };
        // Each call has its own type arguments; `f::<T>` gives the last ones.
        let map = self.instantiate(&generics);
        if let Some(first) = generics.first()
            && self.t.res.def(*first).kind == DefKind::Trait
        {
            if let Some(st) = explicit_self {
                let v = map[first].clone();
                self.unify(&v, &st);
            }
            // Then the trait's own parameters (`AsRef::<str>::as_ref(&s)`
            // gives them without `Self`, which the arguments decide).
            for (g, t) in generics[1..].iter().zip(&explicit_trait_args) {
                let v = map[g].clone();
                self.unify(&v, t);
            }
        }
        // `W::<u8>::make()`: the impl is for `W<u8>`.
        if let (Some(owner), Some(info)) = (&explicit_owner, self.t.fns.get(&def)) {
            let st = info.self_ty.subst(&map);
            self.unify(&st, owner);
        }
        // The function's own parameters, in order (after the impl's).
        let own_count = self
            .t
            .fns
            .get(&def)
            .map_or(generics.len(), |i| self.t.generics(&i.sig.generics).len());
        // `it.collect::<Vec<_>>()`: the prelude's `collect` has no type
        // parameter of its own (it makes a `Vec`); the turbofish names that.
        let names_result = own_count == 0
            && explicit.len() == 1
            && self.t.res.def(def).name == "collect"
            && self.t.res.def(def).parent == self.t.iterator_trait();
        if explicit.len() <= own_count {
            let own = &generics[generics.len() - own_count..];
            for (g, t) in own.iter().zip(&explicit) {
                let v = map[g].clone();
                self.unify(&v, t);
            }
        }
        if !generics.is_empty() {
            let args = generics.iter().map(|g| map[g].clone()).collect();
            self.call_type_args.push((span, args));
        }
        let d = self.t.res.def(def);
        if let (Some(parent), Some(r)) = (d.parent, generics.last())
            && self.t.res.lang(LangItem::App) == Some(parent)
            && matches!(d.name.as_str(), "init_resource" | "insert_resource")
        {
            let at = args.first().map_or(span, |a| a.span);
            let init = d.name == "init_resource";
            self.resource_checks.push((at, map[r].clone(), init));
        }
        let params: Vec<Ty> = params.iter().map(|p| p.subst(&map)).collect();
        let ret = ret.subst(&map);
        // `std::array::from_fn(f)`: as long as the array expected.
        let ret = if self.t.res.lang(LangItem::ArrayFromFn) == Some(def) {
            self.array_from_fn_type(ret, span)
        } else {
            ret
        };
        // `Box::new(|x| ..)` where a `Box<dyn Fn(A) -> R>` is expected: the
        // closure takes `A`, as Rust infers it from what's expected.
        let boxed_fn = match &self.call_expected {
            Some((at, expected))
                if *at == span
                    && args.len() == 1
                    && self.t.res.def(def).name == "new"
                    && self.t.res.def(def).parent == self.t.res.lang(LangItem::Box) =>
            {
                self.dyn_fn_signature(&expected.clone())
            }
            _ => None,
        };
        // `Err(Box::new(e))` where a `Result<_, Box<dyn Error>>` is
        // expected: the `dyn` pointer is what the argument becomes.
        if let Some((at, expected)) = self.call_expected.take() {
            // (`rand::random_range` takes any range, not the `Range<T>` it
            // declares: what it gives says nothing about its argument.)
            if at == span && self.t.res.lang(LangItem::RandomRange) != Some(def) {
                self.expect_result(&ret, &expected);
            } else {
                self.call_expected = Some((at, expected));
            }
        }
        if names_result {
            self.unify(&ret, &explicit[0]);
        }
        // A method call's receiver is the `self` argument; matching it
        // decides the impl's type arguments (`Wrapper<i32>`).
        if let (Some(recv), true) = (receiver, has_self) {
            // `r.map(f)` on an `r: &mut I`: `Iterator`'s methods that take
            // `self` are `&mut I`'s, which is an iterator too, so `r` isn't
            // moved out of (Rust's `impl Iterator for &mut I`).
            // So are a `Box<dyn Iterator>`'s (`Box<I>` is an iterator).
            let by_ref_iterator = !matches!(params[0], Ty::Ref(..))
                && self.t.res.def(def).parent == self.t.iterator_trait()
                && match self.deep(recv) {
                    Ty::Ref(true, inner) => !matches!(
                        self.deep(&inner),
                        Ty::Param(_) | Ty::Infer(_) | Ty::Unknown | Ty::Ref(..)
                    ),
                    Ty::Box(inner) => matches!(self.deep(&inner), Ty::Dyn(..)),
                    _ => false,
                };
            let recv = if by_ref_iterator {
                self.deep(recv)
            } else {
                self.deep(recv).strip_refs().clone()
            };
            let self_param = params[0].strip_refs().clone();
            self.unify(&self_param, &recv);
        }
        // A parameter decided by another's bound: in `impl<'a, I:
        // Iterator<Item = &'a T>, T> Iterator for Copied<I>`, `T` is what
        // `I`'s items refer to.
        // (Only for a parameter no parameter's type has: what the call
        // gives decides the others. Not in a trait's methods, whose bounds
        // name `Self`'s associated types.)
        let in_trait = self
            .t
            .res
            .def(def)
            .parent
            .is_some_and(|p| self.t.res.def(p).kind == DefKind::Trait);
        if !in_trait && let Some(info) = self.t.fns.get(&def) {
            let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
            let self_ty = info.self_ty.clone();
            let mut in_params: HashSet<DefId> = HashSet::default();
            for p in &raw_params {
                self.walk_ty(p, &mut |t| {
                    if let Ty::Param(q) = t {
                        in_params.insert(*q);
                    }
                });
            }
            for g in &generics {
                let (Some(arg), Some(bounds)) = (map.get(g), self.t.assoc_bounds_of.get(g)) else {
                    continue;
                };
                for (decl, bound) in bounds {
                    let lowered = self.t.lower(bound, &self_ty, &allowed);
                    let mut decides = false;
                    self.walk_ty(&lowered, &mut |t| {
                        decides |= matches!(t, Ty::Param(q) if generics.contains(q) && !in_params.contains(q));
                    });
                    if decides {
                        let assoc = Ty::Assoc(Box::new(arg.clone()), *decl);
                        let fixed = lowered.subst(&map);
                        let resolved = self.deep(&assoc);
                        if !resolved.mentions_assoc()
                            && !matches!(resolved, Ty::Infer(_) | Ty::Unknown)
                        {
                            self.unify(&resolved, &fixed);
                        } else {
                            self.decided_by_bounds.push((assoc, fixed));
                        }
                    }
                }
            }
        }
        let params = if is_method && has_self {
            &params[1..]
        } else {
            &params[..]
        };
        let wrong_count = params.len() != args.len();
        let defined = self.t.res.def(def).name_span;
        let ours = defined.start < self.t.own_len;
        if wrong_count {
            let n = params.len();
            let mut d = Diagnostic::error(
                format!(
                    "this {} takes {n} argument{} but {} {} supplied",
                    if is_method { "method" } else { "function" },
                    if n == 1 { "" } else { "s" },
                    args.len(),
                    if args.len() == 1 { "was" } else { "were" }
                ),
                span,
            )
            .with_code("E0061");
            if ours {
                d = d.with_label(
                    defined,
                    format!("`{}` is defined here", self.t.res.def(def).name),
                );
            }
            self.diagnostics.push(d);
        }
        // Each parameter as written, for a label at it.
        let param_spans: Vec<Span> = self
            .t
            .fns
            .get(&def)
            .map(|i| i.sig.params.iter().map(|p| p.ty.span).collect())
            .unwrap_or_default();
        // Parameters whose type is a generic with an `Fn` bound: a closure
        // argument gets the bound's signature.
        let skip = usize::from(is_method && has_self);
        let bound_of = |cx: &mut Self, i: usize| -> Option<(Vec<Ty>, Ty)> {
            // (`f: F`, or `f: &mut F` for a `&mut |x| ..`.)
            let g = match raw_params.get(i + skip)? {
                Ty::Param(g) => g,
                Ty::Ref(_, inner) => match inner.as_ref() {
                    Ty::Param(g) => g,
                    _ => return None,
                },
                _ => return None,
            };
            let (inputs, output) = cx.t.fn_bounds.get(g)?.clone();
            let info = cx.t.fns.get(&def)?;
            let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
            let self_ty = info.self_ty.clone();
            // With what's known of the type arguments, and associated types
            // resolved (`&Self::Item` for `find` on a slice's iterator is
            // `&&T`), so a closure's patterns see through its references.
            let params = inputs
                .iter()
                .map(|t| {
                    let t = cx.deep(&cx.t.lower(t, &self_ty, &allowed).subst(&map));
                    cx.t.normalize(&t)
                })
                .collect();
            let ret = output.as_ref().map_or(Ty::Unit, |t| {
                let t = cx.deep(&cx.t.lower(t, &self_ty, &allowed).subst(&map));
                cx.t.normalize(&t)
            });
            Some((params, ret))
        };
        for (i, arg) in args.iter().enumerate() {
            let bound = bound_of(self, i).or_else(|| boxed_fn.clone());
            // Only a closure written right there takes the expected
            // signature, not one nested inside the argument.
            let closure = match &arg.kind {
                ExprKind::Ref { expr, .. } => &expr.kind,
                k => k,
            };
            if matches!(closure, ExprKind::Closure(_)) {
                self.expected_closure = bound.clone();
            }
            // (Not a library generic's unknown type, which says nothing
            // yet, so `array_as_bounded_slice` can still make it a slice.)
            if let Some(p) = params.get(i)
                && (ours
                    || !matches!(raw_params.get(i + skip), Some(Ty::Param(_)))
                    || !matches!(self.deep(p), Ty::Infer(_)))
            {
                self.expected = Some(p.clone());
            }
            let mut t = self.expr(arg);
            self.expected_closure = None;
            // (With the wrong number of arguments, which is which isn't
            // known: that error says enough.)
            if let Some(p) = params.get(i)
                && !wrong_count
            {
                self.cause = param_spans
                    .get(i)
                    .filter(|s| ours && s.start < self.t.own_len)
                    .map(|s| (*s, "the parameter's type".to_owned()));
                t = self.array_as_into_iterator(def, raw_params.get(i + skip), t, arg.span);
                if !ours {
                    t = self.array_as_bounded_slice(def, raw_params.get(i + skip), t, arg.span);
                }
                self.coerce(&t, p, arg.span);
                self.cause = None;
            }
            if let Ty::Closure(id, _) = self.deep(&t)
                && let Some(Ty::Param(g)) = raw_params.get(i + skip)
                && self.t.fn_bounds.contains_key(g)
                && !self.t.fn_once_params.contains(g)
            {
                let given = (!matches!(arg.kind, ExprKind::Closure(_))).then_some(arg.span);
                self.repeated_closures
                    .push((id, self.t.fn_mut_params.contains(g), given));
            }
            // The closure's signature decides the bound's types (`U` in
            // `map<U, F: FnOnce(T) -> U>`).
            if let (Some((bparams, bret)), Ty::Closure(id, cargs)) = (&bound, self.deep(&t))
                && let Some((cparams, cret)) = self.closure_signature(id, &cargs)
            {
                for (a, b) in cparams.iter().zip(bparams) {
                    self.unify(a, b);
                }
                self.unify(&cret, bret);
            }
            // So does a function's, or a function pointer's: `map(i32::abs)`.
            if let Some((bparams, bret)) = &bound {
                let f = self.deep(&t);
                let sig = match &f {
                    Ty::FnPtr(ps, r) => Some((ps.clone(), (**r).clone())),
                    Ty::FnDef(..) => self.fn_like_signature(&f),
                    _ => None,
                };
                if let Some((fparams, fret)) = sig {
                    self.fn_bound(&f, &fparams, &fret, bparams, bret, arg.span);
                }
            }
        }
        self.infer_from_impls(def, &generics, &map);
        if generics
            .iter()
            .any(|g| !self.bounds_for(def, *g).is_empty())
        {
            self.bounded_calls.push(BoundedCall {
                def,
                generics: generics.clone(),
                map: map.clone(),
                span,
            });
        }
        self.check_trait_bounds(def, &generics, &map, span);
        self.check_self_bounds(def, &generics, &map, span);
        ret
    }

    /// A call of a closure or `Fn`-bounded value with this signature.
    pub(super) fn call_with(
        &mut self,
        params: &[Ty],
        ret: Ty,
        args: &[ast::Expr],
        span: Span,
    ) -> Ty {
        if params.len() != args.len() {
            let n = params.len();
            self.diagnostics.push(
                Diagnostic::error(
                    format!(
                        "this closure takes {n} argument{} but {} {} supplied",
                        if n == 1 { "" } else { "s" },
                        args.len(),
                        if args.len() == 1 { "was" } else { "were" }
                    ),
                    span,
                )
                .with_code("E0061"),
            );
        }
        for (i, arg) in args.iter().enumerate() {
            let t = self.expr(arg);
            if let Some(p) = params.get(i) {
                self.coerce(&t, p, arg.span);
            }
        }
        ret
    }

    /// An `unsafe fn` is called only in `unsafe` code (E0133), as in Rust.
    fn check_unsafe_call(&mut self, def: DefId, span: Span) {
        if self.unsafe_depth > 0 || !self.t.fns.get(&def).is_some_and(|f| f.sig.is_unsafe) {
            return;
        }
        let d = self.t.res.def(def);
        let name = match d.parent.map(|p| self.t.res.def(p)) {
            Some(owner) if d.kind == DefKind::Method => format!("{}::{}", owner.name, d.name),
            _ => d.name.clone(),
        };
        self.diagnostics.push(
            Diagnostic::error(
                format!("call to unsafe function `{name}` is unsafe and requires unsafe function or block"),
                span,
            )
            .with_code("E0133")
            .with_label(span, "call to unsafe function")
            .with_note(
                "consult the function's documentation for information on how to avoid undefined behavior",
            ),
        );
    }

    /// A `static mut` is used only in `unsafe` code (E0133), as in Rust.
    pub(super) fn check_static_mut(&mut self, path: &ast::Path, span: Span) {
        if self.unsafe_depth > 0 {
            return;
        }
        let Some(def) = self.t.path_def(path) else {
            return;
        };
        let d = self.t.res.def(def);
        if d.kind == DefKind::Static && d.mutable {
            self.diagnostics.push(
                Diagnostic::error(
                    "use of mutable static is unsafe and requires unsafe function or block",
                    span,
                )
                .with_code("E0133")
                .with_label(span, "use of mutable static")
                .with_note(
                    "mutable statics can be mutated by multiple threads: aliasing violations or data races will cause undefined behavior",
                ),
            );
        }
    }

    pub(super) fn path_value(&mut self, path: &ast::Path) -> Ty {
        // `u8::MAX`, `i32::MIN`: the type's limits.
        if let [ty, name] = path.segments.as_slice()
            && matches!(name.ident.name.as_str(), "MAX" | "MIN")
            && let Some(int) = IntTy::from_name(&ty.ident.name)
        {
            return Ty::Int(int);
        }
        // `T::SIDES` for `T: Shape` with `const SIDES: u32;`: the constant's
        // type, from the trait (which constant is each instance's).
        if let [first, name] = path.segments.as_slice()
            && self.t.path_def(path).is_none()
            && let Some(p) = self.t.res.use_at(first.ident.span.start)
            && self.t.res.def(p).kind == DefKind::GenericParam
            && let Some(c) = self.t.bounds_of(&Ty::Param(p)).into_iter().find_map(|tr| {
                self.t.res.defs.iter().position(|d| {
                    d.kind == DefKind::AssocConst
                        && d.parent == Some(tr)
                        && d.name == name.ident.name
                })
            })
            && let Some((ty, _)) = self.t.consts.get(&DefId(c as u32))
        {
            return self.t.lower(ty, &Ty::Param(p), &HashSet::default());
        }
        let Some(def) = self.t.path_def(path) else {
            return Ty::Unknown;
        };
        let d = self.t.res.def(def);
        match d.kind {
            DefKind::Local | DefKind::Param => {
                self.locals.get(&def).cloned().unwrap_or(Ty::Unknown)
            }
            DefKind::Const | DefKind::Static | DefKind::AssocConst => match self.t.consts.get(&def)
            {
                Some((ty, self_ty)) => self.t.lower(ty, self_ty, &HashSet::default()),
                None => Ty::Unknown,
            },
            DefKind::Function | DefKind::Method => Ty::FnDef(def, Vec::new()),
            DefKind::Struct | DefKind::Variant => match self.t.adts.get(&def).map(|a| &a.fields) {
                Some(Fields::Tuple(_)) => Ty::FnDef(def, Vec::new()),
                Some(_) => {
                    let Some((owner, _)) = self.instantiate_owner(def, None) else {
                        return Ty::Unknown;
                    };
                    // `None::<u8>` (or `Option::<u8>::None`): the type
                    // arguments written.
                    let written = path.segments.iter().rev().find_map(|s| match &s.args {
                        Some(ast::GenericArgs::AngleBracketed { args, .. }) => Some(args),
                        _ => None,
                    });
                    if let (Some(written), Ty::Adt(_, targs)) = (written, &owner) {
                        let tys: Vec<Ty> = written
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(self.lower(t)),
                                _ => None,
                            })
                            .collect();
                        for (t, w) in targs.clone().iter().zip(&tys) {
                            self.unify(t, w);
                        }
                    }
                    owner
                }
                None => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// A function named as a value (not called): its type, with fresh
    /// variables for its generic arguments, which its uses decide.
    pub(super) fn fn_item_value(&mut self, def: DefId) -> Ty {
        let generics = self
            .t
            .signature(def)
            .map(|(_, _, _, g)| g)
            .unwrap_or_default();
        let map = self.instantiate(&generics);
        Ty::FnDef(def, generics.iter().map(|g| map[g].clone()).collect())
    }

    /// `T::name` where `T` is a generic parameter: the method `name` of one
    /// of `T`'s trait bounds, and `T`. Records the method's use.
    pub(super) fn param_assoc_fn(&mut self, path: &ast::Path) -> Option<(DefId, Ty)> {
        let [param, name] = path.segments.as_slice() else {
            return None;
        };
        // `Self::name()` in a trait's default method: the trait's function,
        // for the type it's called for.
        if param.ident.name == "Self"
            && let Ty::Param(tr) = self.self_ty.clone()
            && self.t.res.def(tr).kind == DefKind::Trait
            && let Some(m) = self.t.method(tr, &name.ident.name)
        {
            self.member_refs.push(Reference {
                span: name.ident.span,
                def: m,
            });
            return Some((m, Ty::Param(tr)));
        }
        let g = self.t.res.use_at(param.ident.span.start)?;
        if self.t.res.def(g).kind != DefKind::GenericParam {
            return None;
        }
        let (tr, m) = self
            .t
            .trait_bounds
            .get(&g)?
            .iter()
            .find_map(|tr| Some((*tr, self.t.method(*tr, &name.ident.name)?)))?;
        self.member_refs.push(Reference {
            span: name.ident.span,
            def: m,
        });
        // `S: Sum<Self::Item>`: the trait's arguments for this call.
        self.explicit_trait_args = self
            .t
            .bound_args
            .get(&(g, tr))
            .map(|ts| ts.iter().map(|t| self.lower(t)).collect())
            .unwrap_or_default();
        Some((m, Ty::Param(g)))
    }

    /// The items of `ty` if it's an iterator: its `Iterator::Item`, for a
    /// type implementing the prelude's `Iterator` or a parameter bounded by
    /// it.
    pub(super) fn iterator_item(&self, ty: &Ty) -> Option<Ty> {
        let tr = self.t.iterator_trait()?;
        let decl = self.t.trait_assoc(tr, "Item")?;
        let implements = match ty {
            Ty::Adt(d, _) => self
                .t
                .res
                .impls
                .iter()
                .any(|i| i.self_ty == Some(*d) && i.trait_ == Some(tr)),
            Ty::Param(g) => self.t.trait_bounds.get(g).is_some_and(|b| b.contains(&tr)),
            // `I::IntoIter`, bounded by `Iterator` in its trait.
            Ty::Assoc(..) => self.t.bounds_of(ty).contains(&tr),
            // `Box<dyn Iterator<Item = T>>` (`impl Iterator for Box<I>`).
            Ty::Box(inner) => matches!(self.deep(inner), Ty::Dyn(d, ..) if d == tr),
            _ => false,
        };
        // `deep`, not `finalize`: `for i in 0..n` keeps `i`'s integer type
        // open, for later uses (`v[i]`: `usize`) to decide, as in Rust.
        implements.then(|| {
            let item = self.deep(&Ty::Assoc(Box::new(ty.clone()), decl));
            match item {
                Ty::Assoc(..) => self.t.normalize(&item),
                item => item,
            }
        })
    }

    /// Whether a value of type `arg` could be passed where `param` is
    /// expected, without inferring anything (to choose between impls such
    /// as `Mul<f32>` and `Mul<Vec3>`).
    /// The items of the iterator a struct's method `name` (`iter`,
    /// `iter_mut`, `into_iter`) gives, for a `for` loop over it; records
    /// the method for the loop at `span`.
    pub(super) fn loop_item_by_method(&mut self, ty: &Ty, name: &str, span: Span) -> Option<Ty> {
        let Ty::Adt(d, args) = self.deep(ty) else {
            return None;
        };
        let m = self.t.method(d, name)?;
        let (_, ret, _, generics) = self.t.signature(m)?;
        // (The impl's parameters, `impl<K, V> HashMap<K, V>`, in the
        // type's order.)
        if generics.len() != args.len() {
            return None;
        }
        let map: HashMap<DefId, Ty> = generics.iter().copied().zip(args.iter().cloned()).collect();
        let ret = self.t.normalize(&ret.subst(&map));
        let item = self.iterator_item(&ret)?;
        let type_args = generics
            .iter()
            .map(|g| map.get(g).cloned().unwrap_or(Ty::Unknown))
            .collect();
        self.for_iter_methods.push((span, m, type_args, ret));
        Some(item)
    }

    /// Whether the struct `ty`'s `into_iter` is an `impl IntoIterator for
    /// &S` (`&mut S` when `mutable`): it takes the reference as `self`.
    pub(super) fn ref_into_iter(&self, ty: &Ty, mutable: bool) -> bool {
        let Ty::Adt(d, _) = self.deep(ty) else {
            return false;
        };
        self.t
            .method(d, "into_iter")
            .and_then(|m| self.t.signature(m))
            .is_some_and(
                |(params, ..)| matches!(params.first(), Some(Ty::Ref(m, _)) if *m == mutable),
            )
    }

    /// The items of a generic `I: IntoIterator` for a `for` loop over it:
    /// its `IntoIterator::into_iter` (recorded for the loop at `span`), whose
    /// `IntoIter` gives the bound's `Item`.
    pub(super) fn loop_item_by_into_iterator(&mut self, ty: &Ty, span: Span) -> Option<Ty> {
        if !matches!(ty, Ty::Param(_) | Ty::Assoc(..)) {
            return None;
        }
        let tr = self
            .t
            .bounds_of(ty)
            .into_iter()
            .find(|tr| self.t.res.def(*tr).name == "IntoIterator")?;
        let m = self.t.method(tr, "into_iter")?;
        let decl = self.t.trait_assoc(tr, "IntoIter")?;
        let ret = self.t.normalize(&Ty::Assoc(Box::new(ty.clone()), decl));
        let item = self.iterator_item(&ret)?;
        self.for_iter_methods.push((span, m, vec![ty.clone()], ret));
        Some(item)
    }

    /// For a path like `W::<u8>::make` whose type segment has type
    /// arguments, the type it names (`W<u8>`).
    pub(super) fn path_owner_with_args(&mut self, p: &ast::Path) -> Option<Ty> {
        let [.., ty_seg, _] = p.segments.as_slice() else {
            return None;
        };
        if !matches!(ty_seg.args, Some(ast::GenericArgs::AngleBracketed { .. })) {
            return None;
        }
        let owner = self.t.res.use_at(ty_seg.ident.span.start)?;
        if !matches!(self.t.res.def(owner).kind, DefKind::Struct | DefKind::Enum) {
            return None;
        }
        let n = p.segments.len() - 1;
        let ty = ast::Ty {
            kind: ast::TyKind::Path(ast::Path {
                global: p.global,
                segments: p.segments[..n].to_vec(),
                span: p.span,
                qself: None,
            }),
            span: p.span,
        };
        Some(self.lower(&ty))
    }

    /// An array given for a type parameter bounded by `IntoIterator`
    /// (`summarize([1, 2])`, `v.extend(&[1, 2])`, `.chain([x])`): Rust's
    /// library implements it for arrays of every length, which Oxeon's
    /// can't say. By value, a `Vec` of its elements (moved); by reference,
    /// the slice. Either gives the same items.
    #[inline(never)]
    fn array_as_into_iterator(
        &mut self,
        def: DefId,
        param: Option<&Ty>,
        arg: Ty,
        span: Span,
    ) -> Ty {
        let Some(Ty::Param(g)) = param else {
            return arg;
        };
        let bounds: Vec<String> = self
            .bounds_for(def, *g)
            .into_iter()
            .map(|tr| self.t.res.def(tr).name.clone())
            .collect();
        // `s.split(['.', '!'])`: an array of characters as a `Pattern`, as
        // the `Vec` the library has one for.
        if bounds.iter().any(|b| b == "Pattern")
            && let Ty::Array(elem, _) = self.deep(&arg)
            && matches!(self.deep(&elem), Ty::Char)
            && let Some(v) = self.t.vec_def
        {
            self.array_into_vec.push(span);
            return Ty::Adt(v, vec![Ty::Char]);
        }
        if !bounds.iter().any(|b| b == "IntoIterator") {
            return arg;
        }
        match self.deep(&arg) {
            Ty::Array(elem, _) => match self.t.vec_def {
                Some(v) => {
                    self.array_into_vec.push(span);
                    Ty::Adt(v, vec![*elem])
                }
                None => arg,
            },
            Ty::Ref(m, inner) => match *inner {
                Ty::Array(elem, _) => {
                    let slice = Ty::Ref(m, Box::new(Ty::Slice(elem)));
                    self.coerce(&arg, &slice, span);
                    slice
                }
                _ => arg,
            },
            _ => arg,
        }
    }

    /// `fs::write(path, b"ab")`: a `&[T; N]` given for a library
    /// function's type parameter whose bounds `&[T]` meets and the array
    /// doesn't (`C: FsBytes`), as the slice. Rust's library implements its
    /// traits for arrays of every length (`AsRef<[u8]> for [u8; N]`),
    /// which Oxeon's can't say; the slice gives what those impls do.
    #[inline(never)]
    fn array_as_bounded_slice(
        &mut self,
        def: DefId,
        param: Option<&Ty>,
        arg: Ty,
        span: Span,
    ) -> Ty {
        let Some(Ty::Param(g)) = param else {
            return arg;
        };
        let Ty::Ref(m, inner) = self.deep(&arg) else {
            return arg;
        };
        let Ty::Array(elem, _) = *inner else {
            return arg;
        };
        let bounds = self.bounds_for(def, *g);
        let slice = Ty::Ref(m, Box::new(Ty::Slice(elem)));
        // (An impl for `&[T]` itself, which `implements` doesn't look for.)
        let met = |cx: &Self, t: &Ty| {
            bounds.iter().all(|tr| {
                cx.implements(t, *tr, 0)
                    || cx.t.trait_impls.iter().any(|imp| {
                        imp.trait_ == *tr
                            && super::match_ty(&imp.self_ty, t, &mut HashMap::default())
                    })
            })
        };
        if bounds.is_empty() || met(self, &arg) || !met(self, &slice) {
            return arg;
        }
        self.coerce(&arg, &slice, span);
        slice
    }
}
