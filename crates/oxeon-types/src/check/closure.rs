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
