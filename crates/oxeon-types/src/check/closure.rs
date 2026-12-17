//! Closures: their types. What they capture is in `captures.rs`.

use super::*;

impl Capture {
    /// The place captured, as the program writes it: `p`, `p.a`.
    pub fn name(&self, res: &Resolution) -> String {
        let mut text = res.def(self.def).name.clone();
        for (i, step) in self.path.iter().enumerate() {
            match step {
                // `p.a` reaches through a reference by itself.
                CaptureStep::Deref
                    if matches!(
                        self.path.get(i + 1),
                        Some(CaptureStep::Field { .. } | CaptureStep::Variant(_))
                    ) => {}
                CaptureStep::Deref => text = format!("*{text}"),
                CaptureStep::Field { name, .. } => text = format!("{text}.{name}"),
                CaptureStep::Variant(_) => {}
            }
        }
        text
    }

    /// The type the closure stores: the value, or a reference to it.
    pub fn stored_ty(&self) -> Ty {
        match self.mode {
            CaptureMode::Value => self.ty.clone(),
            CaptureMode::Ref => Ty::Ref(false, Box::new(self.ty.clone())),
            CaptureMode::Mut => Ty::Ref(true, Box::new(self.ty.clone())),
        }
    }
}

impl<'t, 'a> FnCx<'t, 'a> {
    /// A closure expression: its own type, with the signature its
    /// parameters, body and the expected `Fn` bound give it.
    pub(super) fn closure(&mut self, c: &ast::Closure, span: Span) -> Ty {
        let id = span.start;
        let expected = self.expected_closure.take();
        let unexpected = std::mem::take(&mut self.closure_unexpected) && expected.is_none();
        let own_lifetimes = c
            .params
            .iter()
            .map(|p| unexpected && p.ty.as_ref().is_some_and(own_lifetimes))
            .collect();
        let own_ref = c
            .params
            .iter()
            .map(|p| {
                unexpected
                    && p.ty.as_ref().is_some_and(|t| {
                        matches!(&t.kind, ast::TyKind::Ref { lifetime, .. }
                            if lifetime.as_ref().is_none_or(|l| l.name == "'_"))
                    })
            })
            .collect();
        let untyped = c.params.iter().map(|p| p.ty.is_none()).collect();
        let mut params = Vec::new();
        for (i, p) in c.params.iter().enumerate() {
            let ty = match (&p.ty, &expected) {
                (Some(t), _) => self.lower(t),
                (None, Some((ps, _))) if i < ps.len() => ps[i].clone(),
                _ => self.fresh(VarKind::General),
            };
            // `|(a, b)|` on a `Zip`'s items: resolve `Item` before
            // matching its parts.
            let ty = match self.shallow(&ty) {
                Ty::Assoc(..) => self.deep(&ty),
                _ => ty,
            };
            self.pat(&p.pat, &ty, None);
            params.push(ty);
        }
        let ret = match (&c.ret, &expected) {
            (Some(t), _) => self.lower(t),
            (None, Some((_, r))) => r.clone(),
            _ => self.fresh(VarKind::General),
        };
        // Recorded before the body, so a recursive use sees the signature.
        self.closures.insert(
            id,
            ClosureInfo {
                generics: self.closure_generics(),
                params: params.clone(),
                ret: ret.clone(),
                captures: Vec::new(),
                changes: false,
                own_lifetimes,
                own_ref,
                untyped,
            },
        );
        // `return` and `break` inside belong to the closure.
        let saved_ret = std::mem::replace(&mut self.ret, ret.clone());
        let saved_loops = std::mem::take(&mut self.loops);
        let body = self.expr(&c.body);
        self.coerce(&body, &ret, c.body.span);
        // `|| { panic!("x"); }`: a body that never finishes returns `()`
        // if nothing else in the function says what (Rust's never-type
        // fallback), decided once the function is checked.
        if matches!(self.shallow(&body), Ty::Never) && matches!(self.shallow(&ret), Ty::Infer(_)) {
            self.never_fallbacks.push(ret.clone());
        }
        self.ret = saved_ret;
        self.loops = saved_loops;
        // (What it captures: once the whole function's types are known, in
        // `captures.rs`.)
        Ty::Closure(
            id,
            self.closure_generics().into_iter().map(Ty::Param).collect(),
        )
    }

    /// The generic parameters a closure here can use, in a fixed order.
    pub(super) fn closure_generics(&self) -> Vec<DefId> {
        let mut generics: Vec<DefId> = self.allowed.iter().copied().collect();
        // In a trait's default method, `Self` (the trait, as a parameter):
        // each instance of the method has its own.
        if let Ty::Param(d) = self.self_ty
            && self.t.res.def(d).kind == DefKind::Trait
            && !generics.contains(&d)
        {
            generics.push(d);
        }
        generics.sort();
        generics
    }
}

/// Whether a closure parameter's type, as written, has a reference without
/// a lifetime (`&str`, `&'_ str`) inside the reference it is
/// (`&mut Vec<&str>`, `&mut &str`), and no `_` anywhere, whose lifetimes
/// are inferred instead: in a closure no `Fn` bound gives a signature,
/// such a lifetime is the closure's own (rustc's late-bound region).
fn own_lifetimes(t: &ast::Ty) -> bool {
    /// (`None` for a `_`, or a type it can't see into.)
    fn elided(t: &ast::Ty) -> Option<bool> {
        let any = |ts: &mut dyn Iterator<Item = &ast::Ty>| -> Option<bool> {
            let mut found = false;
            for t in ts {
                found |= elided(t)?;
            }
            Some(found)
        };
        match &t.kind {
            ast::TyKind::Ref { lifetime, ty, .. } => {
                let inner = elided(ty)?;
                Some(inner || lifetime.as_ref().is_none_or(|l| l.name == "'_"))
            }
            ast::TyKind::Path(path) => {
                let mut found = false;
                for seg in &path.segments {
                    match &seg.args {
                        Some(ast::GenericArgs::AngleBracketed { args, .. }) => {
                            for a in args {
                                found |= match a {
                                    ast::GenericArg::Lifetime(l) => l.name == "'_",
                                    ast::GenericArg::Type(t)
                                    | ast::GenericArg::Binding { ty: t, .. } => elided(t)?,
                                    ast::GenericArg::Const(_) => false,
                                };
                            }
                        }
                        // (`Fn(&str)`'s lifetimes are its own.)
                        Some(ast::GenericArgs::Parenthesized { .. }) | None => {}
                    }
                }
                Some(found)
            }
            ast::TyKind::Tuple(ts) => any(&mut ts.iter()),
            ast::TyKind::Array { elem, .. } | ast::TyKind::Slice(elem) => elided(elem),
            ast::TyKind::Ptr { ty, .. } => elided(ty),
            // (Their lifetimes are their own, or `'static`.)
            ast::TyKind::FnPtr { .. }
            | ast::TyKind::ImplTrait(_)
            | ast::TyKind::DynTrait(_)
            | ast::TyKind::Never => Some(false),
            ast::TyKind::Infer | ast::TyKind::QualifiedPath { .. } | ast::TyKind::MacroCall(_) => {
                None
            }
        }
    }
    match &t.kind {
        ast::TyKind::Ref { ty, .. } => elided(ty) == Some(true),
        _ => false,
    }
}
