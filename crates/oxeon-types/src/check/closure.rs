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

    /// `e`, whose value is taken: a variable it is (or a block, `if` or
    /// `match` gives) is moved, unless its type is `Copy`.
    pub(super) fn value_use(&mut self, e: &ast::Expr) {
        match &e.kind {
            ExprKind::Path(p) => {
                if let Some(def) = self.t.path_def(p) {
                    self.moved.push((def, e.span));
                }
            }
            ExprKind::Paren(x) => self.value_use(x),
            ExprKind::Block { block, .. } | ExprKind::Unsafe(block) => {
                if let Some(t) = block.tail() {
                    self.value_use(t);
                }
            }
            ExprKind::If { then, else_, .. } => {
                if let Some(t) = then.tail() {
                    self.value_use(t);
                }
                if let Some(e) = else_ {
                    self.value_use(e);
                }
            }
            ExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.value_use(&arm.body);
                }
            }
            _ => {}
        }
    }
}

impl Visitor for Captures<'_, '_> {
    fn visit_stmt(&mut self, s: &ast::Stmt) {
        // `let n = name;` moves `name` (`let _ = name;` doesn't).
        if let ast::StmtKind::Let(l) = &s.kind
            && let Some(init) = &l.init
            && !matches!(
                l.pat.kind,
                ast::PatKind::Wild | ast::PatKind::Ident { by_ref: true, .. }
            )
        {
            self.value_use(init);
        }
        visit::walk_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &ast::Expr) {
        match &e.kind {
            ExprKind::Call { args, .. } => args.iter().for_each(|a| self.value_use(a)),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                args.iter().for_each(|a| self.value_use(a));
                let mut r = &**receiver;
                while let ExprKind::Paren(x) = &r.kind {
                    r = x;
                }
                if let ExprKind::Path(p) = &r.kind
                    && let Some(def) = self.t.path_def(p)
                {
                    self.receivers.push((def, method.span));
                }
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => es.iter().for_each(|x| self.value_use(x)),
            ExprKind::Struct { fields, .. } => {
                for f in fields {
                    match &f.value {
                        Some(v) => self.value_use(v),
                        // `Job { name }` uses the variable `name`.
                        None => {
                            if let Some(def) = self.t.res.use_at(f.name.span.start) {
                                self.use_var(def);
                                self.moved.push((def, f.name.span));
                            }
                        }
                    }
                }
            }
            ExprKind::Assign { rhs, .. } => self.value_use(rhs),
            ExprKind::Return(Some(x)) | ExprKind::Break { value: Some(x), .. } => self.value_use(x),
            ExprKind::For { iter, .. } => self.value_use(iter),
            // `name + "!"` on a `String` takes it.
            ExprKind::Binary {
                op:
                    ast::BinaryOp::Add
                    | ast::BinaryOp::Sub
                    | ast::BinaryOp::Mul
                    | ast::BinaryOp::Div
                    | ast::BinaryOp::Rem,
                lhs,
                ..
            } => self.value_use(lhs),
            _ => {}
        }
        let changed = match &e.kind {
            ExprKind::Assign { lhs, .. } | ExprKind::AssignOp { lhs, .. } => Some(&**lhs),
            ExprKind::Ref {
                mutability: Mutability::Mut,
                expr,
            } => Some(&**expr),
            _ => None,
        };
        if let Some(place) = changed
            && let Some(def) = self.root(place)
        {
            self.changed.insert(def);
            if Self::bare(place) {
                self.direct.insert(def);
            }
        }
        if let ExprKind::MethodCall {
            receiver, method, ..
        } = &e.kind
            && let Some(def) = self.root(receiver)
        {
            if self.t.res.def(def).mutable {
                self.changed.insert(def);
                if Self::bare(receiver) {
                    self.direct.insert(def);
                }
            } else {
                // Changes what a `&mut` it holds points at, if the method
                // takes `&mut self`: decided once the types are known.
                self.ref_receivers.push((def, method.span));
            }
        }
        if let ExprKind::Call { func, .. } = &e.kind
            && let ExprKind::Path(p) = &func.kind
            && let Some(def) = self.t.path_def(p)
        {
            self.called.insert(def);
        }
        if let ExprKind::Path(p) = &e.kind
            && let Some(def) = self.t.path_def(p)
        {
            self.use_var(def);
        }
        visit::walk_expr(self, e);
    }
}

impl Captures<'_, '_> {
    /// Whether `e` is a variable itself (`r`, `(r)`), not a place in it or
    /// behind it (`r.v`, `*r`).
    fn bare(e: &ast::Expr) -> bool {
        match &e.kind {
            ExprKind::Path(_) => true,
            ExprKind::Paren(x) => Self::bare(x),
            _ => false,
        }
    }

    /// A use of `def`: a capture if it's a variable declared outside.
    fn use_var(&mut self, def: DefId) {
        if !matches!(self.t.res.def(def).kind, DefKind::Local | DefKind::Param) {
            return;
        }
        let at = self.t.res.def(def).name_span.start;
        let inside = self.span.start <= at && at < self.span.end;
        if !inside && !self.found.contains(&def) {
            self.found.push(def);
        }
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
            direct: HashSet::default(),
            ref_receivers: Vec::new(),
            called: HashSet::default(),
            moved: Vec::new(),
            receivers: Vec::new(),
        };
        // The body's value is the closure's result: `|| name` moves it.
        finder.value_use(&c.body);
        finder.visit_expr(&c.body);
        // A non-`move` closure takes a variable by value when it moves it,
        // as Rust's does: used as a value, or as the `self` of a method that
        // takes `self`, when its type isn't `Copy`.
        let mut moves: HashSet<DefId> = HashSet::default();
        let not_copy = |cx: &Self, def: DefId| {
            let ty = cx.locals.get(&def).cloned().unwrap_or(Ty::Unknown);
            !cx.is_copy(&cx.deep(&ty))
        };
        for &(def, _) in &finder.moved {
            if not_copy(self, def) {
                moves.insert(def);
            }
        }
        for &(def, span) in &finder.receivers {
            let by_value = self
                .member_refs
                .iter()
                .rev()
                .find(|r| r.span == span)
                .and_then(|r| self.t.signature(r.def))
                .is_some_and(|(params, _, has_self, _)| {
                    has_self && !matches!(params.first(), Some(Ty::Ref(..)))
                });
            if by_value && not_copy(self, def) {
                moves.insert(def);
            }
        }
        // A method taking `&mut self`, called on a place behind a `&mut`
        // that isn't declared `mut` (`r.v.pop()`, `self.chars.next()`),
        // changes it through the reference.
        let is_mut_ref = |cx: &Self, def: DefId| {
            let ty = cx.locals.get(&def).cloned().unwrap_or(Ty::Unknown);
            matches!(cx.deep(&ty), Ty::Ref(true, _))
        };
        for &(def, span) in &finder.ref_receivers {
            let takes_mut = self
                .member_refs
                .iter()
                .rev()
                .find(|r| r.span == span)
                .and_then(|r| self.t.signature(r.def))
                .is_some_and(|(params, _, has_self, _)| {
                    has_self && matches!(params.first(), Some(Ty::Ref(true, _)))
                });
            if takes_mut && is_mut_ref(self, def) {
                finder.changed.insert(def);
            }
        }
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
            .map(|(def, ty, consumed)| {
                let mode = if c.is_move || consumed || moves.contains(&def) {
                    CaptureMode::Value
                } else if finder.changed.contains(&def) {
                    CaptureMode::Mut
                } else {
                    CaptureMode::Ref
                };
                let unique = mode == CaptureMode::Mut
                    && !self.t.res.def(def).mutable
                    && !finder.direct.contains(&def)
                    && matches!(self.deep(&ty), Ty::Ref(true, _));
                Capture {
                    def,
                    ty,
                    mode,
                    unique,
                }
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
