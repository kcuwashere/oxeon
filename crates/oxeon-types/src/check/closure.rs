//! Closures and what they capture.

use super::*;

impl Captures<'_, '_> {
    /// The variable at the root of a place expression (`p` in `p.x.y`).
    pub(super) fn root(&self, e: &ast::Expr) -> Option<DefId> {
        match &e.kind {
            ExprKind::Path(p) => self.t.path_def(p),
            ExprKind::Field { expr, .. }
            | ExprKind::Paren(expr)
            | ExprKind::Index { expr, .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => self.root(expr),
            _ => None,
        }
    }
}

impl Visitor for Captures<'_, '_> {
    fn visit_expr(&mut self, e: &ast::Expr) {
        let changed = match &e.kind {
            ExprKind::Assign { lhs, .. } | ExprKind::AssignOp { lhs, .. } => self.root(lhs),
            ExprKind::Ref {
                mutability: Mutability::Mut,
                expr,
            } => self.root(expr),
            ExprKind::MethodCall { receiver, .. } => {
                self.root(receiver).filter(|d| self.t.res.def(*d).mutable)
            }
            _ => None,
        };
        if let Some(def) = changed {
            self.changed.insert(def);
        }
        if let ExprKind::Call { func, .. } = &e.kind
            && let ExprKind::Path(p) = &func.kind
            && let Some(def) = self.t.path_def(p)
        {
            self.called.insert(def);
        }
        if let ExprKind::Path(p) = &e.kind
            && let Some(def) = self.t.path_def(p)
            && matches!(self.t.res.def(def).kind, DefKind::Local | DefKind::Param)
        {
            let at = self.t.res.def(def).name_span.start;
            let inside = self.span.start <= at && at < self.span.end;
            if !inside && !self.found.contains(&def) {
                self.found.push(def);
            }
        }
        visit::walk_expr(self, e);
    }
}

impl Capture {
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
        // Captures: variables used inside that are declared outside.
        let mut finder = Captures {
            t: self.t,
            span,
            found: Vec::new(),
            changed: HashSet::default(),
            called: HashSet::default(),
        };
        finder.visit_expr(&c.body);
        let captures = finder
            .found
            .iter()
            .map(|&def| {
                let ty = self.locals.get(&def).cloned().unwrap_or(Ty::Unknown);
                // Calling an `F: FnOnce` moves it, so it's taken by value.
                let consumed = finder.called.contains(&def)
                    && matches!(self.shallow(&ty), Ty::Param(p) if self.t.fn_once_params.contains(&p));
                (def, ty, consumed)
            })
            .map(|(def, ty, consumed)| Capture {
                def,
                ty,
                mode: if c.is_move || consumed {
                    CaptureMode::Value
                } else if finder.changed.contains(&def) {
                    CaptureMode::Mut
                } else {
                    CaptureMode::Ref
                },
            })
            .collect();
        if let Some(info) = self.closures.get_mut(&id) {
            info.captures = captures;
        }
        Ty::Closure(
            id,
            self.closure_generics().into_iter().map(Ty::Param).collect(),
        )
    }

    /// The generic parameters a closure here can use, in a fixed order.
    pub(super) fn closure_generics(&self) -> Vec<DefId> {
        let mut generics: Vec<DefId> = self.allowed.iter().copied().collect();
        generics.sort();
        generics
    }
}
