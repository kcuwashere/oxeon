//! Checking function bodies: the walk over items, a function's context, and what's left to check once its body is typed.

use super::*;

impl Visitor for Bodies<'_, '_> {
    fn visit_item(&mut self, item: &ast::Item) {
        match &item.kind {
            ast::ItemKind::Impl(i) => {
                let self_ty = impl_self(self.tables, i);
                self.check_supertraits(i, &self_ty);
                self.check_drop_impl(i, &self_ty);
                self.check_copy_impl(i, &self_ty);
                self.check_coerce_unsized_impl(i);
                self.ctx.push(Ctx {
                    self_ty,
                    generics: self.tables.generics(&i.generics),
                });
                visit::walk_item(self, item);
                self.ctx.pop();
            }
            ast::ItemKind::Trait(t) => {
                let self_ty = self.tables.named(&t.name).map_or(Ty::Unknown, Ty::Param);
                self.ctx.push(Ctx {
                    self_ty,
                    generics: self.tables.generics(&t.generics),
                });
                visit::walk_item(self, item);
                self.ctx.pop();
            }
            ast::ItemKind::Const(c) => self.check_const(&c.ty, c.value.as_ref()),
            ast::ItemKind::Static(s) => {
                if let Some(def) = self.tables.named(&s.name) {
                    let self_ty = self.ctx.last().map_or(Ty::Unknown, |c| c.self_ty.clone());
                    let ty = self.tables.lower(&s.ty, &self_ty, &HashSet::default());
                    if self
                        .tables
                        .changes_through_shared(&ty, &mut HashSet::default())
                    {
                        self.out.statics_changing.insert(def);
                    }
                    self.out.static_types.insert(def, ty);
                }
                self.check_const(&s.ty, s.value.as_ref());
            }
            _ => visit::walk_item(self, item),
        }
    }

    fn visit_assoc_item(&mut self, item: &ast::AssocItem) {
        if let ast::AssocItemKind::Const { ty, value, .. } = &item.kind {
            self.check_const(ty, value.as_ref());
            return;
        }
        visit::walk_assoc_item(self, item);
    }

    fn visit_fn(&mut self, f: &ast::FnItem) {
        // The prelude's functions are checked as they're used (its consts,
        // which code generation reads, always are).
        if self.own_len.is_some_and(|n| f.sig.name.span.start >= n) {
            return;
        }
        if self.only_opaque && !super::returns_impl_trait(&f.sig) {
            return;
        }
        if let Some(body) = &f.body {
            let ctx = self.ctx.last().cloned().unwrap_or(Ctx {
                self_ty: Ty::Unknown,
                generics: Vec::new(),
            });
            let mut allowed: HashSet<DefId> = ctx.generics.iter().copied().collect();
            allowed.extend(self.tables.generics(&f.sig.generics));
            let mut cx = FnCx::new(self.tables, ctx.self_ty.clone(), allowed);
            cx.check_fn(f, body);
            if self.own_len.is_some() {
                let used = cx.uses();
                self.uses.defs.extend(used.defs);
                self.uses.owners.extend(used.owners);
                // What the body names, from the resolver.
                self.uses.defs.extend(
                    self.tables
                        .res
                        .references
                        .iter()
                        .filter(|r| body.span.start <= r.span.start && r.span.start < body.span.end)
                        .map(|r| r.def),
                );
            }
            cx.finish(Code::Block(body), self.out);
        }
        // Items nested in the body (functions in blocks) are checked on
        // their own.
        if let Some(body) = &f.body {
            let mut nested = NestedItems { bodies: self };
            nested.visit_block(body);
        }
    }
}

impl Bodies<'_, '_> {
    /// An `impl Drop`: not for a `Copy` type (E0184), for every instance of
    /// a generic type (E0366), and with no bounds the type doesn't have
    /// (E0367).
    fn check_drop_impl(&mut self, i: &ast::ImplItem, self_ty: &Ty) {
        let res = self.tables.res;
        let (Some(tr), Ty::Adt(d, args)) = (
            i.trait_ref.as_ref().and_then(|t| self.tables.path_def(t)),
            self_ty,
        ) else {
            return;
        };
        if res.lang(LangItem::Drop) != Some(tr) {
            return;
        }
        let name = res.def(*d).name.clone();
        if res.copy_types.contains(d) {
            self.out.diagnostics.push(
                Diagnostic::error(
                    format!("`{name}` can't be both `Copy` and `Drop`"),
                    i.self_ty.span,
                )
                .with_code("E0184")
                .with_note("copying a value with a destructor would run it twice")
                .with_help(format!("remove `Copy` from `{name}`'s `#[derive(..)]`")),
            );
        }
        // Each argument one of the impl's own parameters, each once.
        let mut seen = Vec::new();
        let generic = args.iter().all(|a| match a {
            Ty::Param(g) if !seen.contains(g) => {
                seen.push(*g);
                true
            }
            _ => false,
        });
        if !generic {
            self.out.diagnostics.push(
                Diagnostic::error(
                    "a `Drop` impl can't be for only some of a generic type's instances",
                    i.self_ty.span,
                )
                .with_code("E0366")
                .with_help(format!(
                    "implement `Drop` for every `{name}`: `impl<T> Drop for {name}<T>`"
                )),
            );
            return;
        }
        let impl_params = param_bounds(self.tables, &i.generics);
        let own: Vec<DefId> = self.tables.generics(&i.generics);
        let type_bounds = self
            .tables
            .adt_param_bounds
            .get(d)
            .cloned()
            .unwrap_or_default();
        for (pos, a) in args.iter().enumerate() {
            let Ty::Param(g) = a else { continue };
            let Some(k) = own.iter().position(|o| o == g) else {
                continue;
            };
            let has = type_bounds.get(pos).cloned().unwrap_or_default();
            if let Some(extra) = impl_params
                .get(k)
                .into_iter()
                .flatten()
                .find(|b| !has.contains(b))
            {
                let bound = res.def(*extra).name.clone();
                self.out.diagnostics.push(
                    Diagnostic::error(
                        format!("a `Drop` impl can't add the bound `{bound}`, which `{name}` doesn't have"),
                        i.self_ty.span,
                    )
                    .with_code("E0367")
                    .with_help(format!("put the bound on `{name}` itself, or remove it from the impl")),
                );
            }
        }
    }

    /// `impl Copy for S {}` needs each of `S`'s fields to be `Copy`
    /// (E0204), as `#[derive(Copy)]` does: a copy of a `String` would
    /// free it twice.
    fn check_copy_impl(&mut self, i: &ast::ImplItem, self_ty: &Ty) {
        let Ty::Adt(d, args) = self_ty else { return };
        let is_copy = i.trait_ref.as_ref().is_some_and(|t| {
            t.segments.last().is_some_and(|s| s.ident.name == "Copy")
                && self.tables.path_def(t).is_none()
        });
        if !is_copy {
            return;
        }
        let tables = self.tables;
        let cx = FnCx::new(tables, self_ty.clone(), HashSet::default());
        // The struct, or each of the enum's variants.
        let mut owners: Vec<DefId> = tables
            .adts
            .iter()
            .filter(|(v, info)| {
                **v == *d || matches!(&info.owner, Ty::Adt(o, _) if o == d && **v != *d)
            })
            .map(|(v, _)| *v)
            .collect();
        owners.sort_unstable();
        for owner in owners {
            let Some(tys) = tables.struct_fields(owner, args) else {
                continue;
            };
            let spans: Vec<Span> = match &tables.adts[&owner].fields {
                Fields::Named(fields) => fields.iter().map(|f| f.2.span).collect(),
                Fields::Tuple(tys) => tys.iter().map(|t| t.span).collect(),
                Fields::Unit => Vec::new(),
            };
            for (ty, field_span) in tys.iter().zip(spans) {
                if !cx.is_copy(ty) {
                    self.out.diagnostics.push(
                        Diagnostic::error(
                            "the trait `Copy` cannot be implemented for this type",
                            i.self_ty.span,
                        )
                        .with_code("E0204")
                        .with_label(field_span, "this field does not implement `Copy`"),
                    );
                    return;
                }
            }
        }
    }

    /// `__CoerceUnsized` (Rust's `CoerceUnsized`) is the library's own:
    /// code generation copies only a pointer's first field when it
    /// unsizes one, which holds for `Rc` and `Arc` and nothing else.
    fn check_coerce_unsized_impl(&mut self, i: &ast::ImplItem) {
        let res = self.tables.res;
        let Some(tr) = i.trait_ref.as_ref().and_then(|t| self.tables.path_def(t)) else {
            return;
        };
        if res.lang(LangItem::CoerceUnsized) != Some(tr)
            || !self.own_len.is_some_and(|n| i.self_ty.span.start < n)
        {
            return;
        }
        self.out.diagnostics.push(
            Diagnostic::error(
                "use of unstable library feature `coerce_unsized`",
                i.trait_ref.as_ref().map_or(i.self_ty.span, |t| t.span),
            )
            .with_code("E0658")
            .with_note("only the standard library's `Rc` and `Arc` implement it"),
        );
    }

    /// `impl Greeter for P` needs `P: Named` when `trait Greeter: Named`
    /// (E0277).
    fn check_supertraits(&mut self, i: &ast::ImplItem, self_ty: &Ty) {
        let (Some(tr), Ty::Adt(d, _)) = (
            i.trait_ref.as_ref().and_then(|t| self.tables.path_def(t)),
            self_ty,
        ) else {
            return;
        };
        let res = self.tables.res;
        for s in self.tables.all_supertraits(tr) {
            let implemented = res
                .impls
                .iter()
                .any(|imp| imp.self_ty == Some(*d) && imp.trait_ == Some(s))
                || (Some(s) == self.tables.debug_def && res.debug_types.contains(d))
                // A blanket impl (`impl<T: 'static> Any for T`), or what
                // the compiler formats (`Vec<T>`'s `Debug`, for `T: Debug`).
                || FnCx::new(self.tables, self_ty.clone(), HashSet::default())
                    .implements(self_ty, s, 0);
            if !implemented {
                let (ty, name, sub) = (&res.def(*d).name, &res.def(s).name, &res.def(tr).name);
                let span = i.trait_ref.as_ref().map_or(i.self_ty.span, |t| t.span);
                self.out.diagnostics.push(
                    Diagnostic::error(
                        format!("the trait `{name}` isn't implemented for `{ty}`"),
                        span,
                    )
                    .with_code("E0277")
                    .with_note(format!("`{sub}` needs `{name}`: `trait {sub}: {name}`"))
                    .with_help(format!("add `impl {name} for {ty} {{ ... }}`")),
                );
            }
        }
    }

    pub(super) fn check_const(&mut self, ty: &ast::Ty, value: Option<&ast::Expr>) {
        let Some(value) = value else { return };
        let self_ty = self.ctx.last().map_or(Ty::Unknown, |c| c.self_ty.clone());
        let mut cx = FnCx::new(self.tables, self_ty.clone(), HashSet::default());
        let expected = self.tables.lower(ty, &self_ty, &HashSet::default());
        // As a `let`'s: `LazyLock::new(|| ..)` where a `LazyLock<T>` (whose
        // `F` is `fn() -> T`) is wanted takes the closure as a `fn` pointer.
        cx.expected = Some(expected.clone());
        let actual = cx.expr(value);
        cx.coerce(&actual, &expected, value.span);
        // A program's constant uses the library as its functions do
        // (`const TICK: Duration = Duration::from_millis(150);`).
        if self.own_len.is_some_and(|n| value.span.start < n) {
            let used = cx.uses();
            self.uses.defs.extend(used.defs);
            self.uses.owners.extend(used.owners);
            self.uses.defs.extend(
                self.tables
                    .res
                    .references
                    .iter()
                    .filter(|r| value.span.start <= r.span.start && r.span.start < value.span.end)
                    .map(|r| r.def),
            );
        }
        cx.finish(Code::Expr(value), self.out);
    }
}

impl Visitor for NestedItems<'_, '_, '_> {
    fn visit_item(&mut self, item: &ast::Item) {
        // Items inside a function don't see the enclosing impl's `Self`.
        let saved = std::mem::take(&mut self.bodies.ctx);
        self.bodies.visit_item(item);
        self.bodies.ctx = saved;
    }
}

impl<'t, 'a> FnCx<'t, 'a> {
    pub(super) fn new(t: &'t Tables<'a>, self_ty: Ty, allowed: HashSet<DefId>) -> Self {
        Self {
            t,
            self_ty,
            allowed,
            vars: Vec::new(),
            locals: HashMap::default(),
            expr_types: Vec::new(),
            member_refs: Vec::new(),
            call_type_args: Vec::new(),
            operator_methods: Vec::new(),
            index_muts: Vec::new(),
            param_pats: Vec::new(),
            eq_methods: Vec::new(),
            dyn_fn_calls: Vec::new(),
            overloaded_derefs: Vec::new(),
            callee_derefs: Vec::new(),
            io_writes: Vec::new(),
            makes_text: false,
            unsafe_depth: 0,
            never_fallbacks: Vec::new(),
            deferred: Vec::new(),
            decided_by_bounds: Vec::new(),
            later_bounds: Vec::new(),
            later_tries: Vec::new(),
            fn_returns: Vec::new(),
            closures: HashMap::default(),
            dyn_coercions: Vec::new(),
            deref_coercions: Vec::new(),
            copy_checks: Vec::new(),
            vec_clone_checks: Vec::new(),
            format_checks: Vec::new(),
            pat_checks: Vec::new(),
            resource_checks: Vec::new(),
            compare_checks: Vec::new(),
            clone_checks: Vec::new(),
            display_strings: Vec::new(),
            builtin_cmps: Vec::new(),
            builtin_ops: Vec::new(),
            call_overrides: Vec::new(),
            for_iter_methods: Vec::new(),
            key_checks: Vec::new(),
            into_checks: Vec::new(),
            key_lookups: Vec::new(),
            try_into_checks: Vec::new(),
            try_checks: Vec::new(),
            cmp_checks: Vec::new(),
            later_casts: Vec::new(),
            clones: Vec::new(),
            array_methods: Vec::new(),
            unsized_receivers: Vec::new(),
            array_fns: Vec::new(),
            array_into_vec: Vec::new(),
            string_derefs: Vec::new(),
            deref_target_coercions: Vec::new(),
            fn_pointers: Vec::new(),
            closure_pointers: Vec::new(),
            repeated_closures: Vec::new(),
            later_auto_traits: Vec::new(),
            later_closure_traits: Vec::new(),
            captures_known: false,
            bounded_calls: Vec::new(),
            callee_path: false,
            string_methods: Vec::new(),
            slice_coercions: Vec::new(),
            expected: None,
            tuple_expected: None,
            branches: None,
            call_expected: None,
            explicit_type_args: Vec::new(),
            explicit_self: None,
            explicit_trait_args: Vec::new(),
            explicit_owner: None,
            vec_elements: None,
            expected_closure: None,
            closure_unexpected: false,
            diagnostics: Vec::new(),
            ret: Ty::Unknown,
            ret_span: None,
            cause: None,
            simple: HashSet::default(),
            int_literals: HashSet::default(),
            literal_values: Vec::new(),
            value_wanted: false,
            loops: Vec::new(),
            diverges: false,
        }
    }

    /// A written type, with a fresh inference variable for each `_`
    /// (`Vec<_>`), as Rust infers them.
    pub(super) fn lower(&mut self, ty: &ast::Ty) -> Ty {
        let lowered = self.t.lower(ty, &self.self_ty, &self.allowed);
        self.fill_holes(ty, lowered)
    }

    /// `ty` (lowered from `ast`) with the `Unknown` where `ast` has `_`
    /// replaced by fresh variables.
    pub(super) fn fill_holes(&mut self, ast: &ast::Ty, ty: Ty) -> Ty {
        // An alias (`Result<Vec<_>>` for `type Result<T> = ..`): its
        // arguments' holes, then what it stands for.
        if let TyKind::Path(path) = &ast.kind
            && let Some(d) = self.t.path_def(path)
            && self.t.res.def(d).kind == DefKind::TypeAlias
            && let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
                path.segments.last().and_then(|s| s.args.as_ref())
            && args
                .iter()
                .any(|a| matches!(a, ast::GenericArg::Type(t) if has_hole(t)))
        {
            let given: Vec<Ty> = args
                .iter()
                .filter_map(|a| match a {
                    ast::GenericArg::Type(t) => Some(self.lower(t)),
                    _ => None,
                })
                .collect();
            return self.t.expand_alias(d, given, &self.self_ty);
        }
        match (&ast.kind, ty) {
            (TyKind::Infer, Ty::Unknown) => self.fresh(VarKind::General),
            (TyKind::Ref { ty: a, .. }, Ty::Ref(m, t)) => {
                Ty::Ref(m, Box::new(self.fill_holes(a, *t)))
            }
            (TyKind::Slice(a), Ty::Slice(t)) => Ty::Slice(Box::new(self.fill_holes(a, *t))),
            (TyKind::Array { elem, .. }, Ty::Array(t, n)) => {
                Ty::Array(Box::new(self.fill_holes(elem, *t)), n)
            }
            (TyKind::Tuple(asts), Ty::Tuple(ts)) if asts.len() == ts.len() => Ty::Tuple(
                asts.iter()
                    .zip(ts)
                    .map(|(a, t)| self.fill_holes(a, t))
                    .collect(),
            ),
            (TyKind::Path(path), ty @ (Ty::Adt(..) | Ty::Box(_))) => {
                let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
                    path.segments.last().and_then(|s| s.args.as_ref())
                else {
                    return ty;
                };
                let asts: Vec<&ast::Ty> = args
                    .iter()
                    .filter_map(|a| match a {
                        ast::GenericArg::Type(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                match ty {
                    Ty::Box(t) if asts.len() == 1 => {
                        Ty::Box(Box::new(self.fill_holes(asts[0], *t)))
                    }
                    Ty::Adt(d, ts) if asts.len() == ts.len() => Ty::Adt(
                        d,
                        asts.iter()
                            .zip(ts)
                            .map(|(a, t)| self.fill_holes(a, t))
                            .collect(),
                    ),
                    ty => ty,
                }
            }
            (_, ty) => ty,
        }
    }

    /// The label at the return type, for a value that doesn't match it.
    pub(super) fn return_cause(&self) -> Option<(Span, String)> {
        let span = self.ret_span?;
        (span.start < self.t.own_len).then(|| {
            (
                span,
                format!(
                    "expected `{}` because of the return type",
                    self.describe(&self.ret)
                ),
            )
        })
    }

    /// A system's `Local<T>` (written `ast_ty`, lowered to `ty`, a
    /// `&mut T`) needs `T: Default`, which its first value comes from
    /// (Bevy's `FromWorld`, which `Default` gives): E0277 otherwise.
    fn check_local_default(&mut self, ast_ty: &ast::Ty, ty: &Ty) {
        let ast::TyKind::Path(path) = &ast_ty.kind else {
            return;
        };
        let (Some(last), Ty::Ref(true, inner)) = (path.segments.last(), ty) else {
            return;
        };
        if last.ident.name != "Local" || matches!(inner.as_ref(), Ty::Param(_) | Ty::Unknown) {
            return;
        }
        let Some(default) = self.t.res.lang(crate::LangItem::Default) else {
            return;
        };
        if self.implements(inner, default, 0) {
            return;
        }
        let name = inner.display(self.t.res);
        let mut d = Diagnostic::error(
            format!("the trait bound `{name}: Default` is not satisfied"),
            ast_ty.span,
        )
        .with_code("E0277")
        .with_note("a system's `Local<T>` starts from `T::default()` (Bevy's `FromWorld`)");
        if let Ty::Adt(..) = inner.as_ref() {
            d = d.with_help(format!("add `#[derive(Default)]` to `{name}`"));
        }
        self.diagnostics.push(d);
    }

    pub(super) fn check_fn(&mut self, f: &ast::FnItem, body: &ast::Block) {
        self.unsafe_depth = u32::from(f.sig.is_unsafe);
        if let Some(span) = self.t.missing_lifetime(&f.sig) {
            let what = if f.sig.params.is_empty() && f.sig.self_param.is_none() {
                "this function's return type has a borrowed value, but there's no value for it to be borrowed from"
            } else {
                "this function's return type has a borrowed value, but the signature doesn't say which parameter it's borrowed from"
            };
            self.diagnostics.push(
                Diagnostic::error("missing lifetime specifier", span)
                    .with_code("E0106")
                    .with_note(what)
                    .with_help("name a lifetime: `fn f<'a>(x: &'a str, y: &str) -> &'a str`, or `&'static str` for text in the program"),
            );
        }
        if let Some(sp) = &f.sig.self_param {
            let ty = match &sp.kind {
                ast::SelfKind::Value(_) => self.self_ty.clone(),
                ast::SelfKind::Ref(_, m) => {
                    Ty::Ref(*m == Mutability::Mut, Box::new(self.self_ty.clone()))
                }
                ast::SelfKind::Explicit(_, ty) => self.lower(ty),
            };
            let self_def = self
                .t
                .self_params
                .range(sp.span.start..=sp.span.end)
                .map(|(_, d)| *d)
                .find(|d| self.t.res.def(*d).name_span.end <= sp.span.end);
            if let Some(def) = self_def {
                self.locals.insert(def, ty);
            }
        }
        for p in &f.sig.params {
            let ty = self.lower(&p.ty);
            self.check_local_default(&p.ty, &ty);
            if !matches!(p.pat.kind, ast::PatKind::Ident { sub: None, .. }) {
                self.param_pats.push((p.pat.span, ty.clone()));
            }
            self.pat(&p.pat, &ty, None);
        }
        self.ret = if f.sig.is_async {
            Ty::Unknown
        } else if super::returns_impl_trait(&f.sig) {
            // `-> impl Trait`: what the body returns.
            self.fresh(VarKind::General)
        } else {
            f.sig.ret.as_ref().map_or(Ty::Unit, |r| self.lower(r))
        };
        let ret = self.ret.clone();
        if let Some(def) = self.t.named(&f.sig.name) {
            self.fn_returns.push((def, ret.clone()));
        }
        self.expected = Some(ret.clone());
        self.ret_span = f.sig.ret.as_ref().map(|r| r.span);
        let body_ty = self.block(body);
        let span = body.tail().map_or(body.span, |e| e.span);
        self.cause = self.return_cause();
        self.coerce(&body_ty, &ret, span);
        self.cause = None;
        // `-> impl Fn(i32) -> i32` returning a closure: its signature is that.
        if let Some(ast::Ty {
            kind: ast::TyKind::ImplTrait(bounds),
            ..
        }) = &f.sig.ret
        {
            self.fit_fn_bounds(&ret, bounds);
            // `-> impl Fn()` (`FnMut`) may be called again: a closure
            // returned can't move out of what it captured. Written as the
            // tail, rustc's E0507; held by a variable, E0525 (from the
            // return type).
            if let Ty::Closure(id, _) = self.deep(&ret)
                && let Some(changes) = bounds.iter().find_map(|b| match b {
                    ast::GenericBound::Trait { path, .. } => {
                        match path.segments.last()?.ident.name.as_str() {
                            "Fn" => Some(false),
                            "FnMut" => Some(true),
                            _ => None,
                        }
                    }
                    _ => None,
                })
            {
                let written = body
                    .tail()
                    .is_some_and(|e| matches!(e.kind, ast::ExprKind::Closure(_)));
                self.repeated_closures.push((
                    id,
                    changes,
                    (!written).then_some(self.ret_span.unwrap_or(span)),
                ));
            }
        }
        for ret in std::mem::take(&mut self.never_fallbacks) {
            if matches!(self.shallow(&ret), Ty::Infer(_)) {
                self.unify(&ret, &Ty::Unit);
            }
        }
        self.retry_deferred(true);
        self.check_later_casts();
        self.check_later_bounds();
        self.check_later_tries();
        self.settle_into_literals();
    }

    /// (Before what the body uses is collected.)
    fn settle_into_literals(&mut self) {
        // `map.get(&(1 << 40))` with `u64` keys: the literal is a `u64`.
        for (key, span) in std::mem::take(&mut self.key_lookups) {
            let Some(arg) = self
                .expr_types
                .iter()
                .find(|(s, _)| *s == span)
                .map(|(_, t)| t.clone())
            else {
                continue;
            };
            let Ty::Ref(_, inner) = self.deep(&arg) else {
                continue;
            };
            let (Ty::Infer(v), key) = (self.deep(&inner), self.deep(&key)) else {
                continue;
            };
            let fits = match self.vars[v as usize].0 {
                VarKind::Int => matches!(key, Ty::Int(_)),
                VarKind::Float => matches!(key, Ty::Float(_)),
                VarKind::General => false,
            };
            if fits {
                self.unify(&inner, &key);
            }
        }
        // `let o: Option<u32> = 3.into();`: a number literal takes the type
        // the target's only `From` for that kind of number takes, as Rust
        // infers it (`impl<T> From<T> for Option<T>`).
        for (_, src, target) in self.into_checks.clone() {
            let Ty::Infer(v) = self.deep(&src) else {
                continue;
            };
            let kind = self.vars[v as usize].0;
            let target = self.deep(&target);
            let Some(owner) = self.conversion_owner(&target).filter(|_| target.is_known()) else {
                continue;
            };
            let takes: Vec<Ty> = self
                .candidate_froms(owner, &src, "from", Some(&target))
                .into_iter()
                .map(|(_, p)| p)
                .filter(|p| match kind {
                    VarKind::Int => matches!(p, Ty::Int(_)),
                    VarKind::Float => matches!(p, Ty::Float(_)),
                    VarKind::General => false,
                })
                .collect();
            if let [p] = takes.as_slice() {
                self.unify(&src, p);
            }
        }
        // `let h: BinaryHeap<(u8, String)> = vec![(2, "b".into())].into();`:
        // a source known only in part (`Vec<(_, _)>`) takes the argument of
        // the target's only `from` it can be, which tells the inner `into()`
        // its target.
        for (_, src, target) in self.into_checks.clone() {
            let src = self.deep(&src);
            if src.is_known() || matches!(src, Ty::Infer(_)) {
                continue;
            }
            let target = self.deep(&target);
            let Some(owner) = self.conversion_owner(&target).filter(|_| target.is_known()) else {
                continue;
            };
            let takes: Vec<Ty> = self
                .candidate_froms(owner, &src, "from", Some(&target))
                .into_iter()
                .map(|(_, p)| p)
                .filter(Ty::is_known)
                .collect();
            if let [p] = takes.as_slice() {
                self.unify(&src, p);
            }
        }
    }

    pub(super) fn block(&mut self, block: &ast::Block) -> Ty {
        // An expectation is for the block's value: its tail.
        let tail_expected = self.expected.take();
        let saved = self.diverges;
        self.diverges = false;
        let mut ty = Ty::Unit;
        for (i, stmt) in block.stmts.iter().enumerate() {
            let last = i + 1 == block.stmts.len();
            match &stmt.kind {
                StmtKind::Let(l) => {
                    let mut declared = match &l.ty {
                        Some(t) => self.lower(t),
                        None => self.fresh(VarKind::General),
                    };
                    if let Some(init) = &l.init {
                        let first_call = self.bounded_calls.len();
                        self.closure_unexpected =
                            l.ty.is_none() && matches!(init.kind, ExprKind::Closure(_));
                        let t = self.expr_expecting(init, &declared);
                        self.closure_unexpected = false;
                        // `let a: u8 = "text";`: the annotation says so.
                        self.cause =
                            l.ty.as_ref()
                                .map(|t| (t.span, "expected due to this".to_owned()));
                        self.coerce(&t, &declared, init.span);
                        self.cause = None;
                        // `let a: [i32; _] = [1, 2, 3];`: the length the
                        // value has.
                        if l.ty.is_some() {
                            declared =
                                super::fill_array_lengths(&self.deep(&declared), &self.deep(&t));
                        }
                        // `let v: Vec<_> = it.collect();`: the annotation
                        // decides the call's result now, and its bounds
                        // what's in it (`FromIterator<Item>`), before the
                        // statements after use it (`for h in v { h.join() }`).
                        if l.ty.is_some() {
                            for i in first_call..self.bounded_calls.len() {
                                let call = &self.bounded_calls[i];
                                let (def, generics, map) =
                                    (call.def, call.generics.clone(), call.map.clone());
                                self.infer_from_impls(def, &generics, &map);
                            }
                        }
                    }
                    if let Some(e) = &l.else_block {
                        self.block(e);
                    }
                    self.pat(&l.pat, &declared, None);
                    if l.else_block.is_none() {
                        self.pat_checks.push(exhaustive::PatCheck {
                            span: l.pat.span,
                            ty: declared.clone(),
                            arms: vec![(l.pat.clone(), false)],
                            is_let: true,
                            insert_at: None,
                        });
                    }
                }
                StmtKind::Expr { expr, semi } => {
                    if last && !semi {
                        self.expected = tail_expected.clone();
                    }
                    let t = self.expr(expr);
                    if matches!(self.shallow(&t), Ty::Never) {
                        self.diverges = true;
                    }
                    if last && !semi {
                        ty = t;
                    }
                }
                StmtKind::Item(_) | StmtKind::Empty => {}
            }
        }
        let has_tail = block.tail().is_some();
        let result = if !has_tail && self.diverges {
            Ty::Never
        } else {
            ty
        };
        self.diverges = saved || self.diverges;
        result
    }

    /// Element patterns against element types; `..` skips the middle.
    pub(super) fn sequence(&mut self, pats: &[ast::Pat], tys: &[Ty], by_ref: Option<bool>) {
        let rest = pats.iter().position(|p| matches!(p.kind, PatKind::Rest));
        for (i, p) in pats.iter().enumerate() {
            let ty = match rest {
                Some(r) if i > r => tys
                    .len()
                    .checked_sub(pats.len() - i)
                    .and_then(|j| tys.get(j)),
                _ => tys.get(i),
            };
            let ty = ty.cloned().unwrap_or(Ty::Unknown);
            self.pat(p, &ty, by_ref);
        }
    }

    /// What this body uses: the definitions its member and operator calls
    /// went to, and the owners of its values' types.
    pub(super) fn uses(&self) -> Uses {
        let mut u = Uses::default();
        u.defs.extend(self.member_refs.iter().map(|r| r.def));
        u.defs.extend(self.operator_methods.iter().map(|(_, d)| *d));
        u.defs.extend(self.index_muts.iter().map(|(_, d, _)| *d));
        u.defs.extend(self.call_overrides.iter().map(|(_, d)| *d));
        u.defs
            .extend(self.for_iter_methods.iter().map(|(_, d, ..)| *d));
        for (_, src, target) in self.into_checks.iter().chain(&self.try_checks) {
            if let Some(Ok(Some((def, _)))) = self.conversion(src, target) {
                u.defs.push(def);
            }
        }
        for (_, src, target, _) in &self.try_into_checks {
            if let Some(Ok((def, _))) = self.try_conversion(src, target) {
                u.defs.push(def);
            }
        }
        // Arrays' own functions: the library's functions that fill them.
        for (_, f) in &self.array_fns {
            let name = match f {
                ArrayFn::Map => "__array_map",
                ArrayFn::FromFn => "__array_from_fn",
                ArrayFn::EachRef(_) => continue,
            };
            u.defs
                .extend(self.t.vec_def.and_then(|v| self.t.method(v, name)));
        }
        // A `dyn` value printed: the text method its method table holds
        // (`Error`'s `__display`, or `Display`'s for `trait Shape:
        // Display`), which code generation calls.
        for (_, ty, kind) in &self.format_checks {
            let mut ty = self.deep(ty);
            while let Ty::Ref(_, inner) | Ty::Box(inner) = ty {
                ty = *inner;
            }
            if let Ty::Dyn(tr, _, _) = ty {
                u.defs
                    .extend(self.t.method(tr, super::fmt::dyn_text_method(*kind)));
            }
        }
        // `format!`, `print!` and `write!` make their text in a `String`.
        if self.makes_text {
            u.owners.extend(self.t.string_def);
        }
        // `write!` into an `io::Write`: the text's bytes, written whole.
        if !self.io_writes.is_empty() {
            u.defs.extend(
                self.t
                    .primitive(&Ty::Str)
                    .and_then(|p| self.t.method(p, "as_bytes")),
            );
            u.defs.extend(
                self.t
                    .res
                    .lang(LangItem::IoWrite)
                    .and_then(|w| self.t.method(w, "write_all")),
            );
        }
        // `{:?}`: a struct or enum printed inside itself (`Tree { kids:
        // Vec<Tree> }`) is printed by a call of `Debug::__debug`.
        if self
            .format_checks
            .iter()
            .any(|(_, _, kind)| *kind == format::Kind::Debug)
            && let Some(debug) = self.t.res.lang(LangItem::Debug)
        {
            u.defs.extend(self.t.method(debug, "__debug"));
            u.defs.extend(self.t.method(debug, "__debug_pretty"));
        }
        // A value made a `dyn Trait`: its method table holds all the
        // trait's methods (`type_id` for `dyn Any`).
        for (_, _, tr, _) in &self.dyn_coercions {
            u.defs
                .extend(self.t.methods_of.get(tr).into_iter().flatten().copied());
        }
        // Any of the target's `from`s may be the one, once `T` is known.
        for (_, src, target) in &self.into_checks {
            u.defs.extend(
                self.generic_from(src, target)
                    .into_iter()
                    .flatten()
                    .map(|(d, ..)| d),
            );
        }
        let mut walk_types: Vec<Ty> = self
            .expr_types
            .iter()
            .map(|(_, t)| self.finalize(t))
            .collect();
        walk_types.extend(self.locals.values().map(|t| self.finalize(t)));
        // An array of values that may need dropping, which code generation
        // moves into a `Vec` to hand out by value (`for x in arr`,
        // `arr.into_iter()`).
        let mut array_of_values = false;
        while let Some(t) = walk_types.pop() {
            if let Ty::Array(elem, _) = &t
                && !matches!(
                    **elem,
                    Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Ref(..) | Ty::Unit
                )
            {
                array_of_values = true;
            }
            match t {
                Ty::Adt(d, args) => {
                    u.owners.push(d);
                    walk_types.extend(args);
                }
                Ty::Str => u.owners.extend(self.t.primitive(&Ty::Str)),
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char => {
                    u.owners.extend(self.t.primitive(&t))
                }
                Ty::Tuple(ts) => walk_types.extend(ts),
                // A box's own methods (its `clone`, `eq`, `fmt` for a type that
                // holds itself), and what it holds.
                Ty::Box(t) => {
                    u.owners.extend(self.t.res.lang(LangItem::Box));
                    walk_types.push(*t)
                }
                Ty::Ref(_, t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                    walk_types.push(*t)
                }
                Ty::Closure(_, args) => walk_types.extend(args),
                Ty::Assoc(t, _) => walk_types.push(*t),
                Ty::FnDef(d, args) => {
                    u.defs.push(d);
                    walk_types.extend(args);
                }
                Ty::FnPtr(ps, r) => {
                    walk_types.extend(ps);
                    walk_types.push(*r);
                }
                _ => {}
            }
        }
        if array_of_values {
            u.owners.extend(self.t.vec_def);
            let into_iterator = self
                .t
                .res
                .defs
                .iter()
                .position(|d| d.kind == DefKind::Trait && d.name == "IntoIterator");
            u.defs
                .extend(into_iterator.and_then(|t| self.t.method(DefId(t as u32), "into_iter")));
        }
        u
    }

    pub(super) fn finish(mut self, code: Code, out: &mut TypeckResults) {
        out.diagnostics.extend(self.literal_overflows());
        // `x.try_into()`: now that the target is known, its `try_from` for
        // the receiver says what the error is.
        for (span, src, target, error) in std::mem::take(&mut self.try_into_checks) {
            match self.try_conversion(&src, &target) {
                Some(Ok((def, type_args))) => {
                    if let Some((_, ret, _, generics)) = self.t.signature(def) {
                        let map: HashMap<DefId, Ty> =
                            generics.iter().copied().zip(type_args.clone()).collect();
                        if let Ty::Adt(_, args) = self.deep(&ret.subst(&map))
                            && let Some(e) = args.get(1)
                        {
                            self.unify(&error, e);
                        }
                    }
                }
                None if matches!(self.deep(&target), Ty::Infer(_)) => {
                    out.diagnostics.push(
                        Diagnostic::error(
                            "type annotations needed: what `try_into()` makes isn't known",
                            span,
                        )
                        .with_code("E0282")
                        .with_help("say the type: `let x: Result<Target, _> = value.try_into();`"),
                    );
                }
                Some(Err(())) => {
                    let (src, target) = (self.finalize(&src), self.finalize(&target));
                    out.diagnostics.push(
                        Diagnostic::error(
                            format!(
                                "the trait `TryFrom<{}>` isn't implemented for `{}`",
                                src.display(self.t.res),
                                target.display(self.t.res)
                            ),
                            span,
                        )
                        .with_code("E0277")
                        .with_help(format!(
                            "`try_into()` needs `impl TryFrom<{}> for {}`",
                            src.display(self.t.res),
                            target.display(self.t.res)
                        )),
                    );
                }
                _ => {}
            }
            self.try_into_checks.push((span, src, target, error));
        }
        // `let v: Vec<_> = it.collect();`: the annotation came after the
        // call. Then what's still unknown needs saying.
        // (Every call's impls first: a later one can decide an earlier one,
        // as `collect`'s `FromIterator` does the `parse` in its closure:
        // `take(s.split(' ').map(|t| t.parse().unwrap()).collect())`.)
        let calls = std::mem::take(&mut self.bounded_calls);
        let unsolved = |cx: &Self| {
            calls
                .iter()
                .flat_map(|c| c.generics.iter().map(move |g| cx.deep(&c.map[g])))
                .filter(|t| !t.is_known())
                .count()
        };
        let mut left = usize::MAX;
        for _ in 0..4 {
            let now = unsolved(&self);
            if now == 0 || now == left {
                break;
            }
            left = now;
            for c in &calls {
                self.infer_from_impls(c.def, &c.generics, &c.map);
            }
        }
        for BoundedCall {
            def,
            generics,
            map,
            span,
        } in calls
        {
            let unknown = generics.iter().any(|g| {
                !self.bounds_for(def, *g).is_empty()
                    && matches!(self.deep(&map[g]), Ty::Infer(v) if self.vars[v as usize].0 == VarKind::General)
            });
            if unknown {
                let help = match self.t.res.def(def).name.as_str() {
                    "collect" => {
                        "say what to collect into: `let v: Vec<_> = it.collect();` or `it.collect::<Vec<_>>()`"
                    }
                    "sum" | "product" => {
                        "say the type: `let total: i32 = it.sum();` or `it.sum::<i32>()`"
                    }
                    _ => "say the type arguments: `f::<Type>(..)`",
                };
                out.diagnostics.push(
                    Diagnostic::error("type annotations needed", span)
                        .with_code("E0282")
                        .with_help(help),
                );
            }
        }
        for (span, ty) in &self.expr_types {
            out.expr_types.insert(*span, self.finalize(ty));
        }
        for (def, ty) in &self.locals {
            out.binding_types.insert(*def, self.finalize(ty));
        }
        for (id, info) in &self.closures {
            let info = ClosureInfo {
                generics: info.generics.clone(),
                params: info.params.iter().map(|t| self.finalize(t)).collect(),
                ret: self.finalize(&info.ret),
                // (Below, once everything else is known.)
                captures: Vec::new(),
                changes: false,
                own_lifetimes: info.own_lifetimes.clone(),
                own_ref: info.own_ref.clone(),
                untyped: info.untyped.clone(),
            };
            out.closures.insert(*id, info);
        }
        out.deref_coercions
            .extend(self.deref_coercions.iter().copied());
        for (span, ty, tr, auto) in &self.dyn_coercions {
            out.dyn_coercions
                .insert(*span, (self.finalize(ty), *tr, *auto));
        }
        out.operator_methods
            .extend(self.operator_methods.iter().copied());
        for (span, ty) in &self.param_pats {
            out.param_types.insert(*span, self.finalize(ty));
        }
        for (span, def, args) in &self.index_muts {
            let args = args.iter().map(|t| self.finalize(t)).collect();
            out.index_mut_methods.insert(*span, (*def, args));
        }
        out.eq_methods.extend(self.eq_methods.iter().copied());
        out.dyn_fn_calls.extend(self.dyn_fn_calls.iter().copied());
        for (span, ty) in &self.io_writes {
            out.io_writes.insert(*span, self.finalize(ty));
        }
        for (span, steps) in &self.overloaded_derefs {
            let steps = steps.iter().map(|t| self.finalize(t)).collect();
            out.overloaded_derefs.insert(*span, steps);
        }
        for (span, steps) in &self.callee_derefs {
            let steps = steps.iter().map(|t| self.finalize(t)).collect();
            out.callee_derefs.insert(*span, steps);
        }
        for (def, ty) in &self.fn_returns {
            out.fn_returns.insert(*def, self.finalize(ty));
        }
        for (span, args) in &self.call_type_args {
            let args = args.iter().map(|t| self.finalize(t)).collect();
            out.call_type_args.insert(*span, args);
        }
        for (span, ty, init) in &self.resource_checks {
            let ty = self.finalize(ty);
            if let Some(mut problem) = self.t.resource_problem(&ty, *init) {
                problem.span = *span;
                out.diagnostics.push(problem);
            }
        }
        for (span, ty, kind) in &self.format_checks {
            let ty = self.finalize(ty);
            if let Err(problem) = self.t.printable(&ty, *kind) {
                out.diagnostics.push(problem.diagnostic(*span));
            }
        }
        for check in &self.pat_checks {
            self.check_patterns(check, out);
        }
        for (span, ty, op) in &self.compare_checks {
            let ty = self.finalize(ty);
            let ordered = !matches!(op, BinaryOp::Eq | BinaryOp::Ne);
            if !self.comparable(&ty, ordered) {
                let derive = if ordered {
                    "PartialEq, PartialOrd"
                } else {
                    "PartialEq"
                };
                let mut d = Diagnostic::error(
                    format!(
                        "binary operation `{}` cannot be applied to type `{}`",
                        op.symbol(),
                        ty.display(self.t.res)
                    ),
                    *span,
                )
                .with_code("E0369");
                if let Ty::Adt(..) = ty {
                    d = d.with_help(format!(
                        "add `#[derive({derive})]` to the type, to compare its values field by field"
                    ));
                }
                out.diagnostics.push(d);
            }
        }
        for (span, ty, partial) in &self.cmp_checks {
            let ty = self.finalize(ty);
            let name = if *partial { "partial_cmp" } else { "cmp" };
            if !*partial && matches!(ty, Ty::Float(_)) {
                out.diagnostics.push(
                    Diagnostic::error(
                        format!("`{}` doesn't implement `Ord`", ty.display(self.t.res)),
                        *span,
                    )
                    .with_code("E0277")
                    .with_help("floats compare with `partial_cmp` (`NaN` compares with nothing), or `total_cmp`"),
                );
            } else if !self.comparable(&ty, true) {
                let mut d = Diagnostic::error(
                    format!(
                        "no method named `{name}` found for `{}`: it doesn't implement `{}`",
                        ty.display(self.t.res),
                        if *partial { "PartialOrd" } else { "Ord" }
                    ),
                    *span,
                )
                .with_code("E0599");
                if let Ty::Adt(..) = ty {
                    d = d.with_help("add `#[derive(PartialEq, PartialOrd)]` to the type to compare its values field by field, or implement `PartialOrd` yourself");
                }
                out.diagnostics.push(d);
            }
        }
        let mut reported: HashSet<String> = HashSet::default();
        for (span, k) in &self.key_checks {
            let k = self.finalize(k);
            let name = k.display(self.t.res);
            let missing = if !self.hashable(&k) {
                "Hash"
            } else if !self.comparable(&k, false) {
                "PartialEq"
            } else {
                continue;
            };
            if !reported.insert(name.clone()) {
                continue;
            }
            let mut d = Diagnostic::error(
                format!(
                    "the trait `{missing}` isn't implemented for `{name}`, so it can't be a key"
                ),
                *span,
            )
            .with_code("E0277");
            d = match (&k, missing) {
                (Ty::Float(_), _) => d.with_help("floats aren't `Hash` (NaN isn't equal to itself): use integers, or the float's `to_bits()`"),
                (Ty::Adt(..), _) => d.with_help("add `#[derive(PartialEq, Eq, Hash)]` to the type"),
                _ => d,
            };
            out.diagnostics.push(d);
        }
        for (span, src, target) in &self.into_checks {
            // `T: Into<i64>` vouches for it; each instance picks its `from`.
            // `T: Into<B>` makes a `B`: anything else expected is E0308.
            let (bounded, other) = {
                let src = self.finalize(src);
                let to = self.finalize(target);
                let has_into = self
                    .t
                    .bounds_of(&src)
                    .iter()
                    .any(|tr| self.t.res.def(*tr).name == "Into");
                let tos = self.bound_into_targets(&src);
                let fits = tos.as_ref().is_none_or(|t| t.contains(&to));
                let other = match tos.as_deref() {
                    Some([made]) if !fits && to.is_known() => Some(made.clone()),
                    _ => None,
                };
                (
                    has_into && fits && self.generic_from(&src, target).is_some(),
                    other,
                )
            };
            if let Some(made) = other {
                out.diagnostics.push(
                    Diagnostic::error(
                        format!(
                            "mismatched types: expected `{}`, found `{}`",
                            self.finalize(target).display(self.t.res),
                            made.display(self.t.res)
                        ),
                        *span,
                    )
                    .with_code("E0308"),
                );
                continue;
            }
            match self.conversion(src, target) {
                Some(Err(())) if bounded => {}
                // (An unknown type, from outside the program, isn't one.)
                None if matches!(self.deep(target), Ty::Infer(_)) => {
                    out.diagnostics.push(
                        Diagnostic::error(
                            "type annotations needed: what `into()` makes isn't known",
                            *span,
                        )
                        .with_code("E0282")
                        .with_help("say the type: `let x: Target = value.into();`"),
                    );
                }
                Some(Err(())) => {
                    let (src, target) = (self.finalize(src), self.finalize(target));
                    out.diagnostics.push(
                        Diagnostic::error(
                            format!(
                                "the trait `From<{}>` isn't implemented for `{}`",
                                src.display(self.t.res),
                                target.display(self.t.res)
                            ),
                            *span,
                        )
                        .with_code("E0277")
                        .with_help(format!(
                            "`into()` needs `impl From<{}> for {}`",
                            src.display(self.t.res),
                            target.display(self.t.res)
                        )),
                    );
                }
                _ => {}
            }
        }
        for (span, e1, e2) in &self.try_checks {
            if self.conversion(e1, e2).is_none() {
                out.diagnostics.push(
                    Diagnostic::error(
                        "type annotations needed: the error type of `?` isn't known",
                        *span,
                    )
                    .with_code("E0282"),
                );
            }
            if let Some(Err(())) = self.conversion(e1, e2) {
                let (e1, e2) = (self.finalize(e1), self.finalize(e2));
                out.diagnostics.push(
                    Diagnostic::error(
                        format!(
                            "`?` couldn't convert the error to `{}`",
                            e2.display(self.t.res)
                        ),
                        *span,
                    )
                    .with_code("E0277")
                    .with_note(format!(
                        "the trait `From<{}>` isn't implemented for `{}`",
                        e1.display(self.t.res),
                        e2.display(self.t.res)
                    ))
                    .with_help(format!(
                        "add `impl From<{}> for {}`, or convert the error with `map_err`",
                        e1.display(self.t.res),
                        e2.display(self.t.res)
                    )),
                );
            }
        }
        out.clones.extend(self.clones.iter().copied());
        out.display_strings
            .extend(self.display_strings.iter().copied());
        out.builtin_cmps.extend(self.builtin_cmps.iter().copied());
        out.builtin_ops.extend(self.builtin_ops.iter().copied());
        out.call_overrides
            .extend(self.call_overrides.iter().copied());
        for (span, def, args, ret) in &self.for_iter_methods {
            out.for_iter_methods.insert(
                *span,
                (
                    *def,
                    args.iter().map(|t| self.finalize(t)).collect(),
                    self.finalize(ret),
                ),
            );
        }
        for (span, src, target) in &self.into_checks {
            if let Some(Ok(conv)) = self.conversion(src, target) {
                out.into_calls.insert(*span, conv);
            } else if let Some(from) = self.generic_from(src, target) {
                out.generic_into.insert(*span, from);
            }
        }
        for (span, src, target, _) in &self.try_into_checks {
            if let Some(Ok(conv)) = self.try_conversion(src, target) {
                out.into_calls.insert(*span, Some(conv));
            }
        }
        for (span, e1, e2) in &self.try_checks {
            if let Some(Ok(Some(conv))) = self.conversion(e1, e2) {
                out.try_conversions.insert(*span, conv);
            }
        }
        out.array_methods.extend(self.array_methods.iter().copied());
        out.unsized_receivers
            .extend(self.unsized_receivers.iter().copied());
        out.array_fns.extend(self.array_fns.iter().copied());
        out.array_into_vec
            .extend(self.array_into_vec.iter().copied());
        out.string_derefs.extend(self.string_derefs.iter().copied());
        for (span, steps) in &self.deref_target_coercions {
            let steps = steps.iter().map(|t| self.finalize(t)).collect();
            out.deref_target_coercions.insert(*span, steps);
        }
        out.fn_pointers.extend(self.fn_pointers.iter().copied());
        out.string_methods
            .extend(self.string_methods.iter().copied());
        out.slice_coercions
            .extend(self.slice_coercions.iter().copied());
        self.analyze_captures(code, out);
        // `Copy`/`Clone` checks wait for captures: a closure (or a type
        // holding one) is `Copy`/`Clone` when what it captures is; if not,
        // E0277 naming the capture, as rustc does.
        let mut later = Vec::new();
        for (span, ty) in &self.copy_checks {
            let ty = self.finalize(ty);
            if self.holds_closure(&ty) {
                later.push((ty, true, *span));
            } else if !self.is_copy(&ty) {
                self.diagnostics_for_copy(&ty, *span, out);
            }
        }
        for (span, ty) in &self.vec_clone_checks {
            let ty = self.finalize(ty);
            // `Copy`, `#[derive(Clone)]`, or a `clone` method of its own
            // (`String`, `Vec`, `Option`, ..).
            let has_clone = |t: &Ty| match t {
                Ty::Adt(d, _) => self.t.method(*d, "clone").is_some(),
                _ => false,
            };
            if self.holds_closure(&ty) {
                later.push((ty, false, *span));
            } else if !self.is_copy(&ty) && !self.cloneable(&ty) && !has_clone(&ty) {
                let name = ty.display(self.t.res);
                let mut d = Diagnostic::error(
                    format!("the trait bound `{name}: Clone` is not satisfied"),
                    *span,
                )
                .with_code("E0277")
                .with_note("`vec![value; n]` clones the value");
                if let Ty::Adt(..) = ty {
                    d = d.with_help("add `#[derive(Clone)]` to the type");
                }
                out.diagnostics.push(d);
            }
        }
        for (span, ty) in std::mem::take(&mut self.clone_checks) {
            let ty = self.finalize(&ty);
            // `c.clone()` of a closure: `Clone` if what it captures is.
            if self.holds_closure(&ty) {
                later.push((ty, false, span));
                continue;
            }
            let span = &span;
            if !self.cloneable(&ty) {
                let mut d = Diagnostic::error(
                    format!(
                        "no method named `clone` found for `{}`",
                        ty.display(self.t.res)
                    ),
                    *span,
                )
                .with_code("E0599");
                if let Ty::Adt(..) = ty {
                    d = d.with_help("add `#[derive(Clone)]` to the type");
                }
                out.diagnostics.push(d);
            }
        }
        for (ty, copy, span) in later {
            self.report_closure_trait(&ty, copy, span);
        }
        out.member_refs.extend(self.member_refs);
        out.diagnostics.extend(self.diagnostics);
    }
}

/// Whether a written type has a `_` in it.
fn has_hole(ty: &ast::Ty) -> bool {
    match &ty.kind {
        TyKind::Infer => true,
        TyKind::Ref { ty, .. } | TyKind::Slice(ty) => has_hole(ty),
        TyKind::Array { elem, .. } => has_hole(elem),
        TyKind::Tuple(ts) => ts.iter().any(has_hole),
        TyKind::Path(path) => path.segments.iter().any(|s| match &s.args {
            Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                .iter()
                .any(|a| matches!(a, ast::GenericArg::Type(t) if has_hole(t))),
            _ => false,
        }),
        _ => false,
    }
}
