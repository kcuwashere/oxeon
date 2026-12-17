//! Expressions.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    pub(super) fn expr(&mut self, e: &ast::Expr) -> Ty {
        let expected = self.expected.take();
        // `vec![..]` where a `Vec<Box<dyn Trait>>` is expected: each element
        // is expected to be a `Box<dyn Trait>` (and where a `Vec<(&str,
        // u8)>` is, each tuple's parts their types).
        self.vec_elements = match expected.as_ref().map(|t| self.shallow(t)) {
            Some(Ty::Adt(d, args)) if Some(d) == self.t.vec_def && args.len() == 1 => {
                // (And `&str` or `&mut [u8]`: `vec![&s]` for a `String`
                // `s`, `vec![&mut a]` for an array `a`.)
                Some(args[0].clone()).filter(|t| {
                    self.is_coercion_target(t)
                        || matches!(self.shallow(t), Ty::Tuple(_))
                        || matches!(self.shallow(t), Ty::Ref(_, s)
                            if matches!(self.shallow(&s), Ty::Str | Ty::Slice(_)))
                })
            }
            _ => None,
        };
        // A closure where a `fn` pointer is expected takes its signature.
        if matches!(e.kind, ExprKind::Closure(_))
            && let Some(Ty::FnPtr(ps, r)) = expected.as_ref().map(|t| self.shallow(t))
        {
            self.expected_closure = Some((ps, *r));
        }
        // A closure (or `&mut` one) where a `dyn FnMut(..)` behind a
        // reference or box is expected: the `dyn`'s signature.
        let closure = match &e.kind {
            ExprKind::Ref { expr, .. } => &expr.kind,
            k => k,
        };
        if matches!(closure, ExprKind::Closure(_))
            && self.expected_closure.is_none()
            && let Some(sig) = expected.as_ref().and_then(|t| self.dyn_fn_signature(t))
        {
            self.expected_closure = Some(sig);
        }
        self.value_wanted = expected
            .as_ref()
            .is_some_and(|t| !matches!(self.shallow(t), Ty::Unit));
        if matches!(
            e.kind,
            ExprKind::Call { .. } | ExprKind::MethodCall { .. } | ExprKind::Struct { .. }
        ) {
            self.call_expected = expected.as_ref().map(|t| (e.span, t.clone()));
        }
        self.tuple_expected = match (&e.kind, expected.as_ref().map(|t| self.shallow(t))) {
            (ExprKind::Tuple(es), Some(Ty::Tuple(ts)))
                if ts.len() == es.len() && !es.is_empty() =>
            {
                Some(ts)
            }
            _ => None,
        };
        self.branches =
            expected.filter(|t| self.is_coercion_target(t) || self.holds_coercion_target(t));
        if matches!(
            e.kind,
            ExprKind::Lit(_)
                | ExprKind::Path(_)
                | ExprKind::Call { .. }
                | ExprKind::MethodCall { .. }
                | ExprKind::Field { .. }
                | ExprKind::Paren(_)
        ) {
            self.simple.insert(e.span);
        }
        if let ExprKind::Lit(l) = &e.kind
            && l.kind == LitKind::Int
            && l.text.bytes().all(|b| b.is_ascii_digit() || b == b'_')
        {
            self.int_literals.insert(e.span);
        }
        // Integer literals, and negated ones (`-129`), to check they fit.
        let negated = matches!(
            &e.kind,
            ExprKind::Unary {
                op: UnaryOp::Neg,
                ..
            }
        );
        let literal = match &e.kind {
            ExprKind::Lit(l) => Some((e.span, l)),
            ExprKind::Unary {
                op: UnaryOp::Neg,
                expr,
            } => match &expr.kind {
                ExprKind::Lit(l) => Some((expr.span, l)),
                _ => None,
            },
            _ => None,
        };
        if let Some((span, l)) = literal
            && l.kind == LitKind::Int
            && let Some(v) = oxeon_syntax::lit::parse_int(&l.text)
            // (The literal itself, after its `-`: already recorded.)
            && !self.literal_values.iter().any(|(s, _, n)| *s == span && *n)
        {
            self.literal_values.retain(|(s, ..)| *s != span);
            self.literal_values.push((span, v, negated));
        }
        let ty = self.expr_inner(e);
        self.expr_types.push((e.span, ty.clone()));
        ty
    }

    /// `expr` with an expected type (see [`FnCx::expected`]).
    pub(super) fn expr_expecting(&mut self, e: &ast::Expr, expected: &Ty) -> Ty {
        self.expected = Some(expected.clone());
        self.expr(e)
    }

    pub(super) fn expr_inner(&mut self, e: &ast::Expr) -> Ty {
        let branches = self.branches.take();
        match &e.kind {
            ExprKind::Lit(lit) => self.lit(lit),
            ExprKind::Path(path) => {
                let callee = std::mem::take(&mut self.callee_path);
                self.check_static_mut(path, e.span);
                let ty = self.path_value(path);
                match ty {
                    Ty::FnDef(def, _) if !callee => {
                        let value = self.fn_item_value(def);
                        // `<u32 as Clone>::clone` as a value: the trait's
                        // `Self` (its first parameter) is the type.
                        if let Some(qself) = &path.qself
                            && let Ty::FnDef(_, args) = &value
                            && let Some(first) = self
                                .t
                                .signature(def)
                                .and_then(|(_, _, _, generics)| generics.first().copied())
                            && self.t.res.def(first).kind == DefKind::Trait
                        {
                            let st = self.lower(qself);
                            let v = args[0].clone();
                            self.unify(&v, &st);
                        }
                        // `show::<T>` as a value: its own type arguments
                        // (the last ones, after its impl's).
                        let written = match path.segments.last().and_then(|s| s.args.as_ref()) {
                            Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                                .iter()
                                .filter_map(|a| match a {
                                    ast::GenericArg::Type(t) => Some(self.lower(t)),
                                    _ => None,
                                })
                                .collect(),
                            _ => Vec::new(),
                        };
                        if let Ty::FnDef(_, args) = &value
                            && !written.is_empty()
                            && written.len() <= args.len()
                        {
                            let own = &args[args.len() - written.len()..];
                            for (v, t) in own.to_vec().iter().zip(&written) {
                                self.unify(v, t);
                            }
                        }
                        value
                    }
                    ty => ty,
                }
            }
            ExprKind::Paren(inner) => match &branches {
                Some(t) => self.expr_expecting(inner, t),
                None => self.expr(inner),
            },
            ExprKind::Unary { op, expr } => {
                let t = self.expr(expr);
                match op {
                    UnaryOp::Deref => match self.shallow(&t) {
                        Ty::Ref(_, inner) | Ty::Box(inner) => *inner,
                        // `*rc`: `*Deref::deref(&rc)`.
                        other => match self.deref_target(&other) {
                            Some(target) => {
                                self.overloaded_derefs
                                    .push((e.span, vec![other, target.clone()]));
                                target
                            }
                            None => Ty::Unknown,
                        },
                    },
                    UnaryOp::Neg | UnaryOp::Not if self.has_operator_impls(&t, &Ty::Unit) => {
                        let (name, symbol) = if *op == UnaryOp::Neg {
                            ("neg", "-")
                        } else {
                            ("not", "!")
                        };
                        self.operator(name, symbol, &[(t, expr.span)], e.span)
                    }
                    UnaryOp::Not => {
                        let t = self.shallow(&t);
                        if matches!(t, Ty::Ref(..)) {
                            Ty::Unknown
                        } else {
                            t
                        }
                    }
                    UnaryOp::Neg => self.shallow(&t).strip_refs().clone(),
                }
            }
            ExprKind::Ref { mutability, expr } => {
                // `&[Box::new(|x| ..), ..]` for a `&[Box<dyn Fn(u32) -> u32>]`:
                // what it refers to is expected to be the slice.
                let inner = match branches.as_ref().map(|t| self.shallow(t)) {
                    Some(Ty::Ref(_, t))
                        if matches!(self.shallow(&t), Ty::Slice(_) | Ty::Array(..)) =>
                    {
                        self.expr_expecting(expr, &t)
                    }
                    _ => self.expr(expr),
                };
                Ty::Ref(*mutability == Mutability::Mut, Box::new(inner))
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e.span),
            ExprKind::Assign { lhs, rhs } => {
                let l = self.expr(lhs);
                self.map_index_write(lhs);
                // `a = Some(Box::new(|x| ..))` with `a: Option<Box<dyn
                // FnMut(i32)>>`: the place's type is expected, as a `let`'s.
                let r = self.expr_expecting(rhs, &l);
                self.coerce(&r, &l, rhs.span);
                Ty::Unit
            }
            ExprKind::AssignOp { op, lhs, rhs } => {
                let l = self.expr(lhs);
                self.map_index_write(lhs);
                let r = self.expr(rhs);
                if self.has_operator_impls(&l, &r) {
                    // `a += b` is `AddAssign::add_assign(&mut a, b)`.
                    let name = operator_name(*op)
                        .map(|n| format!("{n}_assign"))
                        .unwrap_or_default();
                    let symbol = format!("{}=", op.symbol());
                    let target = Ty::Ref(true, Box::new(l));
                    self.operator(&name, &symbol, &[(target, lhs.span), (r, rhs.span)], e.span);
                    return Ty::Unit;
                }
                if !matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                    let (l, r) = (
                        self.shallow(&l).strip_refs().clone(),
                        self.shallow(&r).strip_refs().clone(),
                    );
                    if !self.unify(&l, &r) {
                        self.mismatch(&l, &r, rhs.span);
                    }
                }
                Ty::Unit
            }
            ExprKind::Cast { expr, ty } => {
                let t = self.expr(expr);
                let target = self.lower(ty);
                // `add as fn(i32, i32) -> i32`, `&p as &dyn Shape`,
                // `Box::new(p) as Box<dyn Shape>`, `rc as Rc<dyn Shape>`: the
                // coercion, written.
                // `65 as char`: the literal is a `u8`, as rustc types a
                // literal cast to `char`.
                let mut operand = &**expr;
                while let ExprKind::Paren(inner) = &operand.kind {
                    operand = inner;
                }
                if matches!(operand.kind, ExprKind::Lit(_))
                    && matches!(self.shallow(&t), Ty::Infer(v) if self.vars[v as usize].0 == VarKind::Int)
                    && matches!(self.shallow(&target), Ty::Char)
                {
                    self.unify(&t, &Ty::Int(IntTy::U8));
                }
                // A coercion or one of Rust's primitive casts.
                self.cast(&t, &target, expr.span, e.span);
                target
            }
            ExprKind::Call { func, args } => {
                // `T::make(..)` on a generic parameter: its bound's method,
                // with `T` as `Self`.
                if let ExprKind::Path(p) = &func.kind
                    && let Some((m, self_ty)) = self.param_assoc_fn(p)
                {
                    self.expr_types.push((func.span, Ty::FnDef(m, Vec::new())));
                    self.explicit_self = Some(self_ty);
                    return self.call(m, args, None, e.span);
                }
                // `Cfg::default()`: a function of a trait the type has
                // through a blanket impl (`impl<T> Default for T`).
                if let ExprKind::Path(p) = &func.kind
                    && let Some((m, self_ty)) = self.blanket_assoc_fn(p)
                {
                    self.expr_types.push((func.span, Ty::FnDef(m, Vec::new())));
                    if let Some(name) = p.segments.last() {
                        self.member_refs.push(Reference {
                            span: name.ident.span,
                            def: m,
                        });
                    }
                    self.explicit_self = Some(self_ty);
                    return self.call(m, args, None, e.span);
                }
                // `W::<u8>::make()`: the type, with the arguments given.
                let owner = match &func.kind {
                    ExprKind::Path(p) => self.path_owner_with_args(p),
                    _ => None,
                };
                self.callee_path = matches!(func.kind, ExprKind::Path(_));
                let callee = self.expr(func);
                self.callee_path = false;
                // `f::<T>(..)`: explicit type arguments.
                let explicit: Vec<Ty> = match &func.kind {
                    ExprKind::Path(p) => match p.segments.last().and_then(|s| s.args.as_ref()) {
                        Some(ast::GenericArgs::AngleBracketed { args: targs, .. }) => targs
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(self.lower(t)),
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                // `f(x)` for an `f: &fn(i32) -> i32` calls what it points to.
                let mut callee = self.shallow(&callee);
                while let Ty::Ref(_, inner) = &callee
                    && match self.shallow(inner) {
                        Ty::FnPtr(..) | Ty::FnDef(..) | Ty::Ref(..) | Ty::Closure(..) => true,
                        // `self(c)` on a `&F` with `F: Fn(char) -> bool`.
                        Ty::Param(g) => self.t.fn_bounds.contains_key(&g),
                        _ => false,
                    }
                {
                    callee = self.shallow(inner);
                }
                match callee {
                    // `HashMap::from([(1, "a")])`: the collection's `from`
                    // of a `Vec`, given the array's elements moved into one
                    // (Rust's `From<[T; N]>`).
                    Ty::FnDef(def, _)
                        if args.len() == 1
                            && self.t.res.def(def).name == "from"
                            && self.t.res.def(def).kind == DefKind::Method
                            && self.t.res.def(def).parent.is_some_and(|o| {
                                matches!(
                                    self.t.res.def(o).name.as_str(),
                                    "HashMap"
                                        | "HashSet"
                                        | "BTreeMap"
                                        | "BTreeSet"
                                        | "VecDeque"
                                        | "BinaryHeap"
                                )
                            }) =>
                    {
                        let arg = self.expr(&args[0]);
                        let Some((params, ret, _, generics)) = self.t.signature(def) else {
                            return Ty::Unknown;
                        };
                        let map = self.instantiate(&generics);
                        let param = params.first().map_or(Ty::Unknown, |p| p.subst(&map));
                        match (self.shallow(&arg), self.t.vec_def) {
                            (Ty::Array(elem, _), Some(v)) => {
                                self.coerce(&Ty::Adt(v, vec![*elem]), &param, args[0].span);
                                self.array_into_vec.push(args[0].span);
                            }
                            _ => self.coerce(&arg, &param, args[0].span),
                        }
                        self.call_type_args
                            .push((e.span, generics.iter().map(|g| map[g].clone()).collect()));
                        ret.subst(&map)
                    }
                    // `i64::from(x)`, `AppError::from(e)`: the type's `From`
                    // impl for `x`'s type.
                    Ty::FnDef(def, _)
                        if args.len() == 1
                            && matches!(self.t.res.def(def).name.as_str(), "from" | "try_from")
                            && self.t.res.def(def).kind == DefKind::Method
                            && self.t.res.def(def).parent.is_some_and(|o| {
                                self.conversion_fns(o, &self.t.res.def(def).name).len() > 1
                            }) =>
                    {
                        let owner = self.t.res.def(def).parent.expect("checked");
                        let name = self.t.res.def(def).name.clone();
                        let arg = self.expr(&args[0]);
                        // `Vec::from([1, 2])`: the array's elements, moved
                        // into a `Vec` (Rust's `From<[T; N]>`).
                        if Some(owner) == self.t.vec_def
                            && name == "from"
                            && let Ty::Array(elem, _) = self.shallow(&arg)
                        {
                            self.array_into_vec.push(e.span);
                            return Ty::Adt(owner, vec![*elem]);
                        }
                        let chosen = self.select_from(owner, &arg, &name, None).unwrap_or(def);
                        let Some((params, ret, _, generics)) = self.t.signature(chosen) else {
                            return Ty::Unknown;
                        };
                        let map = self.instantiate(&generics);
                        if let Some(p) = params.first() {
                            self.coerce(&arg, &p.subst(&map), args[0].span);
                        }
                        self.call_type_args
                            .push((e.span, generics.iter().map(|g| map[g].clone()).collect()));
                        self.call_overrides.push((e.span, chosen));
                        ret.subst(&map)
                    }
                    Ty::FnDef(def, fargs) if fargs.is_empty() => {
                        self.explicit_type_args = explicit;
                        self.explicit_owner = owner;
                        // `<T as Trait<A>>::f(..)`: `T` is the trait's `Self`,
                        // and `A` its arguments.
                        if let ExprKind::Path(p) = &func.kind
                            && let Some(qself) = &p.qself
                        {
                            self.explicit_self = Some(self.lower(qself));
                            self.explicit_trait_args = match p
                                .segments
                                .iter()
                                .rev()
                                .nth(1)
                                .and_then(|s| s.args.as_ref())
                            {
                                Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                                    .iter()
                                    .filter_map(|a| match a {
                                        ast::GenericArg::Type(t) => Some(self.lower(t)),
                                        _ => None,
                                    })
                                    .collect(),
                                _ => Vec::new(),
                            };
                            self.explicit_owner = None;
                        } else if let ExprKind::Path(p) = &func.kind {
                            // `AsRef::<str>::as_ref(&s)`: the trait's
                            // arguments, with `Self` from the arguments.
                            self.explicit_trait_args = self.written_trait_args(p);
                        }
                        self.call(def, args, None, e.span)
                    }
                    // A generic function stored in a variable: its own
                    // type arguments.
                    f @ Ty::FnDef(..) => match self.fn_like_signature(&f) {
                        Some((params, ret)) => self.call_with(&params, ret, args, e.span),
                        None => {
                            for a in args {
                                self.expr(a);
                            }
                            Ty::Unknown
                        }
                    },
                    Ty::FnPtr(params, ret) => self.call_with(&params, *ret, args, e.span),
                    // `f(x)` on a `Box<dyn Fn(A) -> R>` or a `&dyn Fn(A) -> R`:
                    // through its method table.
                    t if self.dyn_fn_signature(&t).is_some() => {
                        let (params, ret) = self.dyn_fn_signature(&t).expect("checked");
                        self.dyn_fn_calls.push(e.span);
                        self.call_with(&params, ret, args, e.span)
                    }
                    Ty::Closure(id, cargs) => {
                        let (params, ret) = self
                            .closure_signature(id, &cargs)
                            .unwrap_or((Vec::new(), Ty::Unknown));
                        self.call_with(&params, ret, args, e.span)
                    }
                    Ty::Param(g) if self.t.fn_bounds.contains_key(&g) => {
                        let (inputs, output) = self.t.fn_bounds[&g].clone();
                        let params: Vec<Ty> = inputs.iter().map(|t| self.lower(t)).collect();
                        let ret = output.as_ref().map_or(Ty::Unit, |t| self.lower(t));
                        self.call_with(&params, ret, args, e.span)
                    }
                    // `(u.f)()` on an `Rc<dyn Fn()>` or an `Rc<F>`: its `Deref`
                    // target, called through a shared reference (rustc's
                    // autoderef of the callee).
                    t if let Some(steps) = self.callee_through_deref(&t) => {
                        let (base, target) = (steps[0].clone(), steps[1].clone());
                        self.callee_derefs.push((func.span, steps));
                        match target {
                            Ty::Closure(id, cargs) => {
                                let (params, ret) = self
                                    .closure_signature(id, &cargs)
                                    .unwrap_or((Vec::new(), Ty::Unknown));
                                self.call_with(&params, ret, args, e.span)
                            }
                            Ty::FnPtr(params, ret) => self.call_with(&params, *ret, args, e.span),
                            target => {
                                if let Ty::Dyn(tr, ..) = &target {
                                    self.dyn_call_through_deref(*tr, &base, func.span);
                                }
                                let (params, ret) =
                                    self.dyn_fn_signature(&target).expect("checked");
                                self.call_with(&params, ret, args, e.span)
                            }
                        }
                    }
                    // `let b = 5; b();`: calling what isn't a function (E0618).
                    t if self.not_a_function(&t) => {
                        let shown = self.describe(&self.finalize(&t));
                        self.diagnostics.push(
                            Diagnostic::error(
                                format!("expected function, found `{shown}`"),
                                func.span,
                            )
                            .with_code("E0618")
                            .with_note(
                                "only functions, closures and function pointers can be called",
                            ),
                        );
                        for a in args {
                            self.expr(a);
                        }
                        Ty::Unknown
                    }
                    // `P::max(p, q)` (`min`, `clamp`): `Ord`'s, for a type
                    // without its own.
                    _ if let ExprKind::Path(p) = &func.kind
                        && let [.., ty_seg, name] = p.segments.as_slice()
                        && !args.is_empty()
                        && self.t.res.use_at(name.ident.span.start).is_none()
                        && let Some(owner) = self.t.res.use_at(ty_seg.ident.span.start)
                        && matches!(
                            self.t.res.def(owner).kind,
                            DefKind::Struct | DefKind::Enum
                        )
                        && self.is_ord_method(
                            &name.ident.name,
                            args.len() - 1,
                            &Ty::Adt(owner, Vec::new()),
                        ) =>
                    {
                        self.ord_method(e.span, &name.ident.name, None, args)
                    }
                    _ => {
                        // `Vec3::neww(..)`: a type without that function.
                        if let ExprKind::Path(p) = &func.kind
                            && let [.., ty_seg, name] = p.segments.as_slice()
                            && self.t.res.use_at(name.ident.span.start).is_none()
                            && let Some(owner) = self.t.res.use_at(ty_seg.ident.span.start)
                            && matches!(
                                self.t.res.def(owner).kind,
                                DefKind::Struct | DefKind::Enum | DefKind::Primitive
                            )
                        {
                            let ty = &self.t.res.def(owner).name;
                            let mut d = Diagnostic::error(
                                format!(
                                    "no function or associated item named `{}` found for `{ty}`",
                                    name.ident.name
                                ),
                                name.ident.span,
                            )
                            .with_code("E0599");
                            let names = self.t.method_names(owner);
                            if let Some(similar) = similar(&name.ident.name, names) {
                                d = d.with_help(format!("there is an associated function with a similar name: `{similar}`"));
                            }
                            self.diagnostics.push(d);
                        }
                        for a in args {
                            self.expr(a);
                        }
                        Ty::Unknown
                    }
                }
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                turbofish,
            } => {
                let recv = self.expr(receiver);
                // `42.to_string()`, `1.5.clone()`: Rust's are trait methods, so
                // an unsuffixed number gets its default type (`i32`, `f64`)
                // rather than being ambiguous. So do the compiler's traits'
                // methods called by path (`Ord::max(3, 9)`), which the parser
                // makes method calls.
                // So does a blanket impl's (`impl<T: Debug> Describe for T`:
                // `3.describe()`), as it's a trait's method too.
                let literal = match self.deep(&recv).strip_refs().clone() {
                    Ty::Infer(v) => match self.vars[v as usize].0 {
                        VarKind::Int => Some((v, Ty::Int(IntTy::I32))),
                        VarKind::Float => Some((v, Ty::Float(FloatTy::F64))),
                        VarKind::General => None,
                    },
                    _ => None,
                };
                let blanket = literal
                    .as_ref()
                    .is_some_and(|(_, d)| self.blanket_method(d, &method.name).is_some());
                // (A comparison, `a.cmp(&b)` or an integer's `a.max(b)`,
                // leaves the number's type to what comes later, as `a < b`
                // does. A float's `max` is its own, as in Rust, which
                // wants its type first; it gets `f64`.)
                let float_ord = literal
                    .as_ref()
                    .is_some_and(|(_, d)| matches!(d, Ty::Float(_)))
                    && matches!(method.name.as_str(), "max" | "min" | "clamp");
                // `i.to_string()` on a number whose type comes later
                // (`(0..3).map(|i| (i, i.to_string()))` collected into a
                // `Vec<(u8, String)>`): text, the number left to the rest of
                // the function (`i32` if nothing says), as in Rust.
                if method.name == "to_string"
                    && args.is_empty()
                    && !blanket
                    && literal.is_some()
                    && let Some(string) = self.t.string_def
                {
                    self.display_strings.push(e.span);
                    return Ty::Adt(string, Vec::new());
                }
                if (blanket || float_ord || matches!(method.name.as_str(), "to_string" | "clone"))
                    && let Ty::Infer(v) = self.deep(&recv).strip_refs().clone()
                {
                    match self.vars[v as usize].0 {
                        VarKind::Int => {
                            self.unify(&Ty::Infer(v), &Ty::Int(IntTy::I32));
                        }
                        VarKind::Float => {
                            self.unify(&Ty::Infer(v), &Ty::Float(FloatTy::F64));
                        }
                        VarKind::General => {}
                    }
                }
                // `a.max(b)` on a `&u8`: `Ord`'s for `&u8`, which gives a
                // reference, before the number's own found through it, as in
                // Rust.
                if let Ty::Ref(_, inner) = self.deep(&recv)
                    && matches!(*inner, Ty::Int(_))
                    && self.is_ord_method(&method.name, args.len(), &recv)
                {
                    return self.ord_method(e.span, &method.name, Some(recv.clone()), args);
                }
                // `b.as_ref()` on a `Box<T>`: `Box`'s own methods come first,
                // then `T`'s, as in Rust.
                let mut boxed = self.deep(&recv);
                while let Ty::Ref(_, inner) = boxed {
                    boxed = *inner;
                }
                if let Ty::Box(_) = boxed
                    && let Some(box_def) = self.t.res.lang(LangItem::Box)
                    && let Some(m) = self.t.method(box_def, &method.name)
                    && self
                        .t
                        .fns
                        .get(&m)
                        .is_some_and(|i| i.sig.self_param.is_some())
                {
                    self.member_refs.push(Reference {
                        span: method.span,
                        def: m,
                    });
                    // `b.downcast::<T>()`: explicit type arguments.
                    if let Some(ast::GenericArgs::AngleBracketed { args: targs, .. }) = turbofish {
                        self.explicit_type_args = targs
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(self.lower(t)),
                                _ => None,
                            })
                            .collect();
                    }
                    return self.call(m, args, Some(&recv), e.span);
                }
                let mut base = self.deep(&recv).strip_refs().clone();
                let mut recv = recv;
                // `c.len()` on a `Cow<[T]>`: the method of
                // the slice it dereferences to, through `Deref`. Not `into`
                // (`try_into`): a `Vec`'s is its own, by the target's `From`
                // (`let d: VecDeque<u8> = v.into()`).
                if let Ty::Adt(d, _) = &base
                    && !matches!(method.name.as_str(), "into" | "try_into")
                    && self.t.method(*d, &method.name).is_none()
                    && self.blanket_method(&base, &method.name).is_none()
                    && let Some((steps, target)) = self.slice_through_deref(&base, &method.name)
                {
                    let mut steps = steps;
                    steps.push(target.clone());
                    self.overloaded_derefs.push((method.span, steps));
                    recv = Ty::Ref(false, Box::new(target.clone()));
                    base = target;
                }
                // `q.iter()` / `q.iter_mut()` on a query iterate like `&q` /
                // `&mut q`, and so does `reader.read()` on a message reader.
                if let Ty::Query(..) = base
                    && matches!(method.name.as_str(), "iter" | "iter_mut" | "read")
                    && args.is_empty()
                {
                    return Ty::Ref(method.name == "iter_mut", Box::new(base));
                }
                // `q.get(entity)` / `q.get_mut(entity)`: the entity's row,
                // as Bevy's `Result<Item, QueryEntityError>` (`get`'s items
                // read-only, `Entity` by value).
                if let Ty::Query(items, _) = &base
                    && matches!(method.name.as_str(), "get" | "get_mut")
                    && let [arg] = args.as_slice()
                    && let (Some(result), Some(entity), Some(error)) = (
                        self.t.result_def(),
                        self.t.res.lang(LangItem::Entity),
                        self.t.res.lang(LangItem::QueryEntityError),
                    )
                {
                    let entity = Ty::Adt(entity, vec![]);
                    let arg_ty = self.expr_expecting(arg, &entity);
                    self.coerce(&arg_ty, &entity, arg.span);
                    let writes = method.name == "get_mut";
                    let mut row: Vec<Ty> = items
                        .iter()
                        .map(|(m, t)| {
                            if is_entity(t, self.t.res) {
                                t.clone()
                            } else {
                                Ty::Ref(*m && writes, Box::new(t.clone()))
                            }
                        })
                        .collect();
                    let item = if row.len() == 1 {
                        row.pop().expect("one item")
                    } else {
                        Ty::Tuple(row)
                    };
                    return Ty::Adt(result, vec![item, Ty::Adt(error, vec![])]);
                }
                // An array's own: `a.map(f)`, `a.each_ref()`.
                if let Ty::Array(elem, n) = &base
                    && let Some(t) = self.array_fn(e.span, method, args, elem, *n)
                {
                    return t;
                }
                // `Ord`'s `a.max(b)` on arrays and slices (`Vec` has none).
                if let Ty::Array(..) | Ty::Slice(_) = &base
                    && self.is_ord_method(&method.name, args.len(), &recv)
                {
                    return self.ord_method(e.span, &method.name, Some(recv.clone()), args);
                }
                // `xs.total()` with the program's own `impl Total for
                // [i32]`: the trait's method (below), not `Vec`'s.
                let own_impl = matches!(base, Ty::Array(..) | Ty::Slice(_))
                    && self
                        .shaped_or_unsized(&base, &method.name)
                        .is_some_and(|(m, _)| self.t.res.def(m).name_span.start < self.t.own_len);
                // Methods on arrays and slices: `Vec`'s, on a `Vec` that
                // points at their elements.
                if let Ty::Array(elem, _) | Ty::Slice(elem) = &base
                    && !own_impl
                {
                    let elem = (**elem).clone();
                    let vec = self.t.vec_def.map(|v| Ty::Adt(v, vec![elem.clone()]));
                    // `s.to_owned()` on a slice is `ToOwned`'s: a `Vec` too.
                    let to_owned = method.name == "to_owned" && matches!(base, Ty::Slice(_));
                    if (method.name == "to_vec" || to_owned) && args.is_empty() {
                        self.array_methods.push(e.span);
                        return vec.unwrap_or(Ty::Unknown);
                    }
                    // `[1, 2].into()`: a `Vec` of its elements, moved (the
                    // `From` for an array Rust's code uses most).
                    if method.name == "into"
                        && args.is_empty()
                        && matches!(self.deep(&recv), Ty::Array(..))
                    {
                        self.array_into_vec.push(e.span);
                        return vec.unwrap_or(Ty::Unknown);
                    }
                    // `[1, 2, 3].into_iter()`: the elements themselves, as
                    // a `Vec`'s (Rust 2021's array `IntoIterator`).
                    if method.name == "into_iter"
                        && args.is_empty()
                        && matches!(self.deep(&recv), Ty::Array(..))
                        && let (Some(vec_ty), Some(v)) = (vec.clone(), self.t.vec_def)
                        && let Some(m) = self.t.method(v, "into_iter")
                    {
                        self.array_methods.push(e.span);
                        self.member_refs.push(Reference {
                            span: method.span,
                            def: m,
                        });
                        return self.call(m, args, Some(&vec_ty), e.span);
                    }
                    // `s.into_iter()` on a `&[T]` (`&mut [T]`): its `iter()`
                    // (`iter_mut()`), what `IntoIterator for &[T]` gives.
                    let name = match (method.name.as_str(), self.deep(&recv)) {
                        ("into_iter", Ty::Ref(true, _)) if args.is_empty() => "iter_mut",
                        ("into_iter", Ty::Ref(false, _)) if args.is_empty() => "iter",
                        (name, _) => self.range_method(name, args).unwrap_or(name),
                    };
                    let allowed = matches!(
                        name,
                        "len"
                            | "as_ptr"
                            | "as_mut_ptr"
                            | "is_empty"
                            | "iter"
                            | "iter_mut"
                            | "contains"
                            | "first"
                            | "last"
                            | "first_mut"
                            | "last_mut"
                            | "get"
                            | "get_mut"
                            | "get_unchecked"
                            | "get_unchecked_mut"
                            | "__get_range"
                            | "__get_range_mut"
                            | "__get_unchecked_range"
                            | "__get_unchecked_range_mut"
                            | "binary_search"
                            | "sort"
                            | "sort_unstable"
                            | "sort_by_key"
                            | "reverse"
                            | "swap"
                            | "split_at"
                            | "split_at_mut"
                            | "windows"
                            | "chunks"
                            | "chunks_mut"
                            | "chunks_exact"
                            | "starts_with"
                            | "ends_with"
                            | "split_first"
                            | "split_last"
                            | "split_first_mut"
                            | "split_last_mut"
                            | "binary_search_by"
                            | "binary_search_by_key"
                            | "sort_by"
                            | "sort_unstable_by"
                            | "sort_unstable_by_key"
                            | "concat"
                            | "join"
                            | "repeat"
                            | "fill"
                            | "fill_with"
                            | "copy_from_slice"
                            | "rotate_left"
                            | "rotate_right"
                            | "sort_by_cached_key"
                            | "select_nth_unstable"
                            | "partition_point"
                            | "is_sorted"
                            | "is_sorted_by_key"
                            | "rchunks"
                            | "chunk_by"
                            | "split"
                            | "__addr"
                    );
                    // Changing the elements of a `&[T]`.
                    let changes = matches!(
                        name,
                        "iter_mut"
                            | "as_mut_ptr"
                            | "first_mut"
                            | "last_mut"
                            | "get_mut"
                            | "get_unchecked_mut"
                            | "__get_range_mut"
                            | "__get_unchecked_range_mut"
                            | "sort"
                            | "sort_unstable"
                            | "sort_by_key"
                            | "reverse"
                            | "swap"
                            | "split_at_mut"
                            | "chunks_mut"
                            | "split_first_mut"
                            | "split_last_mut"
                            | "sort_by"
                            | "sort_unstable_by"
                            | "sort_unstable_by_key"
                            | "fill"
                            | "fill_with"
                            | "copy_from_slice"
                            | "rotate_left"
                            | "rotate_right"
                            | "sort_by_cached_key"
                            | "select_nth_unstable"
                    );
                    if changes
                        && matches!(base, Ty::Slice(_))
                        && matches!(self.deep(&recv), Ty::Ref(false, _))
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                format!(
                                    "cannot borrow the elements of a `&{}` as mutable",
                                    base.display(self.t.res)
                                ),
                                receiver.span,
                            )
                            .with_code("E0596")
                            .with_help(format!("`{name}` changes the elements: take a `&mut [T]`")),
                        );
                    }
                    if let (true, Some(vec_ty), Some(v)) = (allowed, vec, self.t.vec_def)
                        && let Some(m) = self.t.method(v, name)
                    {
                        self.array_methods.push(e.span);
                        self.member_refs.push(Reference {
                            span: method.span,
                            def: m,
                        });
                        let recv = Ty::Ref(true, Box::new(vec_ty));
                        return self.call(m, args, Some(&recv), e.span);
                    }
                    // Without the prelude (some tests) there's no `Vec`.
                    // `cmp` and `partial_cmp` are the comparisons' own.
                    if !matches!(name, "clone" | "cmp" | "partial_cmp") && self.t.vec_def.is_some()
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                format!(
                                    "no method named `{name}` found for `{}`",
                                    base.display(self.t.res)
                                ),
                                method.span,
                            )
                            .with_code("E0599")
                            .with_help("arrays and slices have `len`, `iter`, `contains`, `sort`, `reverse`, `swap`, `windows` and the like; `to_vec()` gives a `Vec` with all its methods"),
                        );
                        for a in args {
                            self.expr(a);
                        }
                        return Ty::Unknown;
                    }
                }
                // `str`'s methods on a `String`: on its text.
                if let Ty::Adt(d, _) = base
                    && Some(d) == self.t.string_def
                    && self.t.method(d, &method.name).is_none()
                    && let Some(m) = self
                        .t
                        .primitive(&Ty::Str)
                        .and_then(|p| self.t.method(p, &method.name))
                {
                    self.string_methods.push(e.span);
                    self.member_refs.push(Reference {
                        span: method.span,
                        def: m,
                    });
                    if let Some(ast::GenericArgs::AngleBracketed { args: targs, .. }) = turbofish {
                        self.explicit_type_args = targs
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(self.lower(t)),
                                _ => None,
                            })
                            .collect();
                    }
                    let recv = Ty::Ref(false, Box::new(Ty::Str));
                    return self.call(m, args, Some(&recv), e.span);
                }
                // `map.get(&(1 << 40))`: the key's type for a literal.
                if let [arg] = args.as_slice()
                    && matches!(
                        method.name.as_str(),
                        "get"
                            | "get_mut"
                            | "contains_key"
                            | "remove"
                            | "contains"
                            | "get_key_value"
                    )
                    && let Ty::Adt(d, targs) = &base
                    && matches!(
                        self.t.res.def(*d).name.as_str(),
                        "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet"
                    )
                    && let Some(key) = targs.first()
                {
                    self.key_lookups.push((key.clone(), arg.span));
                }
                // The trait a type parameter's bound gave the method.
                let mut via_bound: Option<DefId> = None;
                let as_slice = std::cell::Cell::new(false);
                let found = match base {
                    // (`v.get(1..)`: the range's.)
                    Ty::Adt(d, _) if Some(d) == self.t.vec_def => {
                        let name = self
                            .range_method(&method.name, args)
                            .unwrap_or(&method.name);
                        self.method_for_receiver(d, name, &recv)
                    }
                    // (`method_for_receiver` skips associated functions
                    // without `self`: `l.get(k)` on a `LazyLock` is its
                    // value's `get`, not `LazyLock::get(this)`.)
                    Ty::Adt(d, _) => self.method_for_receiver(d, &method.name, &recv),
                    // A trait's method, or `impl dyn Any`'s.
                    Ty::Dyn(tr, _, _) => self.t.method(tr, &method.name).or_else(|| {
                        let owner = self.t.res.dyn_owners.get(&tr)?;
                        self.t.method(*owner, &method.name)
                    }),
                    // `(1, 2).describe()` with `impl Describe for (i32,
                    // i32)`: the impl for that tuple, or the only one for
                    // tuples as long that has the method (its types then
                    // say what the tuple's literals are).
                    Ty::Tuple(ref ts) => {
                        let deep = self.deep(&base);
                        let with = |exact: bool| {
                            let found: Vec<DefId> = self
                                .t
                                .trait_impls
                                .iter()
                                .filter(|i| match &i.self_ty {
                                    Ty::Tuple(its) if its.len() == ts.len() => {
                                        !exact || {
                                            let mut map = HashMap::default();
                                            match_ty(&i.self_ty, &deep, &mut map)
                                        }
                                    }
                                    _ => false,
                                })
                                .filter_map(|i| {
                                    i.methods
                                        .iter()
                                        .find(|(n, _)| *n == method.name)
                                        .map(|(_, d)| *d)
                                })
                                .collect();
                            found
                        };
                        let exact = with(true);
                        match exact.first() {
                            Some(m) => Some(*m),
                            None => match with(false).as_slice() {
                                [only] => Some(*only),
                                _ => None,
                            },
                        }
                    }
                    // `x.count_ones()`: the prelude's `impl u32 { .. }`.
                    Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str => self
                        .t
                        .primitive(&base)
                        .and_then(|p| self.t.method(p, &method.name)),
                    Ty::Param(tr) if self.t.res.def(tr).kind == DefKind::Trait => {
                        self.t.method(tr, &method.name)
                    }
                    // `x.into()` on `T: Into<i64>`: a conversion, picked for
                    // each instance (below).
                    Ty::Param(_) | Ty::Assoc(..) if method.name == "into" && args.is_empty() => {
                        None
                    }
                    // `s.area()` on `T: Shape`, or on `I::Item` bounded by
                    // `Shape`: the bound's method. With `S: AsRef<str>`,
                    // the bound's arguments are the trait's (below).
                    Ty::Param(_) | Ty::Assoc(..) => {
                        self.t.bounds_of(&base).into_iter().find_map(|tr| {
                            let m = self.t.method(tr, &method.name)?;
                            via_bound = Some(tr);
                            Some(m)
                        })
                    }
                    _ => None,
                }
                // `xs.total()` with `impl Total for [i32]` (an array as a
                // slice, the receiver unsized).
                .or_else(|| {
                    let (m, unsize) = self.shaped_or_unsized(&base, &method.name)?;
                    as_slice.set(unsize);
                    Some(m)
                })
                // `5.shout()` with `impl<T: Display> Shout for T`.
                .or_else(|| self.blanket_method(&base, &method.name))
                // `e.to_string()` on a `dyn Error`: its `Display` text.
                .or_else(|| match &base {
                    Ty::Dyn(tr, _, _) if method.name == "to_string" && args.is_empty() => {
                        self.t.method(*tr, "__display")
                    }
                    _ => None,
                });
                // `rc.len()` on an `Rc<String>`: the method of what it
                // dereferences to, through `Deref`.
                let (found, base, recv) = match found {
                    Some(m) => (Some(m), base, recv),
                    None => match self.method_through_deref(&base, &method.name) {
                        Some((m, mut steps, target)) => {
                            steps.push(target.clone());
                            self.overloaded_derefs.push((method.span, steps));
                            let recv = Ty::Ref(false, Box::new(target.clone()));
                            (Some(m), target, recv)
                        }
                        None => (None, base, recv),
                    },
                };
                match found {
                    Some(m) => {
                        // `x.drop()`: only scopes call destructors (E0040).
                        if method.name == "drop"
                            && args.is_empty()
                            && (self.t.res.lang(LangItem::DropMethod) == Some(m)
                                || self.t.trait_impls.iter().any(|i| {
                                    Some(i.trait_) == self.t.res.lang(LangItem::Drop)
                                        && i.methods.iter().any(|(_, d)| *d == m)
                                }))
                        {
                            self.diagnostics.push(
                                Diagnostic::error("explicit use of destructor method", method.span)
                                    .with_code("E0040")
                                    .with_note(
                                        "a value's `drop` runs once, when it goes out of scope",
                                    )
                                    .with_help("to drop it now, call `drop(x)`"),
                            );
                        }
                        // A map's or set's keys must hash and compare.
                        if let Ty::Adt(d, targs) = &base
                            && [LangItem::HashMap, LangItem::HashSet]
                                .iter()
                                .any(|l| self.t.res.lang(*l) == Some(*d))
                            && let Some(k) = targs.first()
                        {
                            self.key_checks.push((method.span, k.clone()));
                        }
                        self.member_refs.push(Reference {
                            span: method.span,
                            def: m,
                        });
                        if as_slice.get() {
                            self.unsized_receivers.push(method.span);
                        }
                        // `x.f::<T>(..)`: explicit type arguments.
                        if let Some(ast::GenericArgs::AngleBracketed { args: targs, .. }) =
                            turbofish
                        {
                            self.explicit_type_args = targs
                                .iter()
                                .filter_map(|a| match a {
                                    ast::GenericArg::Type(t) => Some(self.lower(t)),
                                    _ => None,
                                })
                                .collect();
                        }
                        // `s.as_ref()` on `S: AsRef<str>`: the trait's
                        // arguments are the bound's, as `<S as AsRef<str>>`.
                        if let (Ty::Param(g), Some(tr)) = (&base, via_bound)
                            && self.explicit_trait_args.is_empty()
                            && let Some(bound) = self.t.bound_args.get(&(*g, tr)).cloned()
                            && !bound.is_empty()
                        {
                            self.explicit_self = Some(base.clone());
                            self.explicit_trait_args =
                                bound.iter().map(|t| self.lower(t)).collect();
                        }
                        // (An array called as a slice: `[T]` is `Self`.)
                        let recv = if as_slice.get() {
                            fn unsize(t: Ty) -> Ty {
                                match t {
                                    Ty::Ref(m, inner) => Ty::Ref(m, Box::new(unsize(*inner))),
                                    Ty::Array(elem, _) => Ty::Slice(elem),
                                    t => t,
                                }
                            }
                            unsize(self.deep(&recv))
                        } else {
                            recv
                        };
                        let ret = self.call(m, args, Some(&recv), e.span);
                        // `it.copied()`, `it.cloned()`: of what the iterator's
                        // references point at.
                        if matches!(method.name.as_str(), "copied" | "cloned")
                            && let Ty::Adt(_, targs) = self.shallow(&ret)
                            && let Some(t) = targs.get(1)
                            && let Some(Ty::Ref(_, inner)) =
                                self.iterator_item(&base).map(|i| self.deep(&i))
                        {
                            let t = t.clone();
                            self.unify(&t, &inner);
                        }
                        ret
                    }
                    // `x.clone()`: a copy, as `#[derive(Clone)]` makes (and
                    // Rust's numbers and tuples have).
                    None if method.name == "clone" && args.is_empty() => {
                        // `cell.borrow().clone()`: a guard can't be cloned,
                        // but what it dereferences to can (Rust's method
                        // lookup goes through `Deref`).
                        if let Some((steps, target)) = self.clone_through_deref(&base) {
                            self.overloaded_derefs.push((method.span, steps));
                            self.clone_checks.push((method.span, target.clone()));
                            self.clones.push(e.span);
                            return target;
                        }
                        self.clone_checks.push((method.span, base.clone()));
                        self.clones.push(e.span);
                        base
                    }
                    // `p.to_string()` with `impl fmt::Display for P`.
                    // A generic `T: Display` (`I::Item: Display`) likewise, as
                    // Rust's `impl<T: Display> ToString for T`: the type it
                    // is in each instance prints.
                    None if method.name == "to_string"
                        && args.is_empty()
                        && (fmt_method(&self.t.trait_impls, self.t.display_def, &base)
                            .is_some()
                            || (matches!(base, Ty::Param(_) | Ty::Assoc(..))
                                && self
                                    .t
                                    .display_def
                                    .is_some_and(|d| self.t.bounds_of(&base).contains(&d)))) =>
                    {
                        self.display_strings.push(e.span);
                        self.t
                            .string_def
                            .map_or(Ty::Unknown, |d| Ty::Adt(d, Vec::new()))
                    }
                    // `x.into()`: the target type's `From`, once the rest of
                    // the function says what the target is.
                    None if method.name == "into"
                        && args.is_empty()
                        && self.t.string_def.is_some() =>
                    {
                        let target = self.fresh(VarKind::General);
                        // `T: Into<i64>` says what it becomes.
                        if let Ty::Param(g) = &base
                            && let Some(into) = self
                                .t
                                .bounds_of(&base)
                                .into_iter()
                                .find(|tr| self.t.res.def(*tr).name == "Into")
                            && let Some([to]) =
                                self.t.bound_args.get(&(*g, into)).map(Vec::as_slice)
                        {
                            let to = self.lower(to);
                            self.unify(&target, &to);
                        }
                        // `Into::<u64>::into(x)`, which the parser makes
                        // `x.into()` with the trait's argument.
                        self.unify_written_target(&target, turbofish.as_ref());
                        self.into_checks
                            .push((e.span, recv.clone(), target.clone()));
                        target
                    }
                    // `x.try_into()`: the target type's `TryFrom`, once the
                    // rest of the function says what the target is; the
                    // error type is that impl's.
                    None if method.name == "try_into"
                        && args.is_empty()
                        && let Some(result) = self.t.result_def() =>
                    {
                        let target = self.fresh(VarKind::General);
                        self.unify_written_target(&target, turbofish.as_ref());
                        let error = self.fresh(VarKind::General);
                        self.try_into_checks.push((
                            e.span,
                            recv.clone(),
                            target.clone(),
                            error.clone(),
                        ));
                        Ty::Adt(result, vec![target, error])
                    }
                    // `a.eq(&b)`, `a.lt(&b)` and the like (`PartialEq`'s and
                    // `PartialOrd`'s): the comparison, `a == b`, `a < b`.
                    None if matches!(
                        method.name.as_str(),
                        "eq" | "ne" | "lt" | "le" | "gt" | "ge"
                    ) && args.len() == 1 =>
                    {
                        self.builtin_op(e.span, method, &args[0], &recv, &base)
                    }
                    // `a.cmp(&b)` and `a.partial_cmp(&b)`: as `<` compares.
                    None if matches!(method.name.as_str(), "cmp" | "partial_cmp")
                        && args.len() == 1
                        && self.t.ordering_def.is_some() =>
                    {
                        let partial = method.name == "partial_cmp";
                        // `x.cmp(&y)`; on a reference (`a.cmp(b)` with
                        // `a: &T`), one of the same type, as in Rust.
                        let want = match self.shallow(&recv) {
                            Ty::Ref(_, inner) => Ty::Ref(false, inner),
                            _ => Ty::Ref(false, Box::new(base.clone())),
                        };
                        let t = self.expr(&args[0]);
                        self.coerce(&t, &want, args[0].span);
                        self.builtin_cmps.push((e.span, partial));
                        self.cmp_checks.push((method.span, base.clone(), partial));
                        let ordering = Ty::Adt(self.t.ordering_def.expect("checked"), Vec::new());
                        match (partial, self.t.option_def()) {
                            (true, Some(option)) => Ty::Adt(option, vec![ordering]),
                            _ => ordering,
                        }
                    }
                    // `p.max(q)`, `p.min(q)`, `v.clamp(lo, hi)`: `Ord`'s.
                    None if self.is_ord_method(&method.name, args.len(), &recv) => {
                        self.ord_method(e.span, &method.name, Some(recv.clone()), args)
                    }
                    None => {
                        // `let x = 2.0; x.cos()`: the number's type isn't
                        // known yet, so neither is its method (as in Rust).
                        if let Ty::Infer(v) = base
                            && matches!(self.vars[v as usize].0, VarKind::Int | VarKind::Float)
                        {
                            let (what, example) = if self.vars[v as usize].0 == VarKind::Float {
                                ("{float}", "`2.0_f32`, or `let x: f32`")
                            } else {
                                ("{integer}", "`2_u32`, or `let x: u32`")
                            };
                            self.diagnostics.push(
                                Diagnostic::error(
                                    format!(
                                        "can't call method `{}` on ambiguous numeric type `{what}`",
                                        method.name
                                    ),
                                    method.span,
                                )
                                .with_code("E0689")
                                .with_help(format!("give the number a type: {example}")),
                            );
                        }
                        // A method the type doesn't have (`t.rotate_zz()`),
                        // as in Rust: otherwise the function would quietly
                        // not compile.
                        let owner = match &base {
                            // `Reflect`'s methods (`field`, `reflect_ref`, ..)
                            // aren't modeled yet: no error for those types.
                            Ty::Adt(d, _) if self.t.res.reflect_types.contains(d) => None,
                            Ty::Adt(d, _) => Some(*d),
                            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str => {
                                self.t.primitive(&base)
                            }
                            _ => None,
                        };
                        if let Some(owner) = owner {
                            let ty = base.display(self.t.res);
                            let mut d = Diagnostic::error(
                                format!("no method named `{}` found for `{ty}`", method.name),
                                method.span,
                            )
                            .with_code("E0599");
                            if let Some(similar) = similar(&method.name, self.t.method_names(owner))
                            {
                                d = d.with_help(format!(
                                    "there is a method with a similar name: `{similar}`"
                                ));
                            }
                            self.diagnostics.push(d);
                        } else if let Ty::Tuple(ts) = &base
                            && self.t.vec_def.is_some()
                            && !ts.iter().any(|t| {
                                matches!(
                                    self.deep(t),
                                    Ty::FnDef(..) | Ty::FnPtr(..) | Ty::Closure(..) | Ty::Tuple(_)
                                )
                            })
                        {
                            // A tuple's methods are its traits' impls (a
                            // tuple of systems' `chain`, `before`, .. are
                            // Bevy's, not modeled: no error for those).
                            self.diagnostics.push(
                                Diagnostic::error(
                                    format!(
                                        "no method named `{}` found for `{}`",
                                        method.name,
                                        base.display(self.t.res)
                                    ),
                                    method.span,
                                )
                                .with_code("E0599"),
                            );
                        }
                        for a in args {
                            self.expr(a);
                        }
                        Ty::Unknown
                    }
                }
            }
            ExprKind::Field { expr, name } => {
                let recv = self.expr(expr);
                let mut base = self.deep(&recv).strip_refs().clone();
                // `rc.0` on an `Rc<Pair>`: the field of what it dereferences
                // to, through `Deref`; on a `T: Deref<Target = Pair>`, its
                // bound's target (a parameter has no fields of its own).
                let mut steps = Vec::new();
                while match &base {
                    Ty::Adt(d, _) => self.t.field(*d, &name.name).is_none(),
                    Ty::Param(_) => true,
                    _ => false,
                } && steps.len() < 4
                    && let Some(next) = self.deref_target(&base)
                {
                    steps.push(base);
                    base = self.deep(&next).strip_refs().clone();
                }
                if !steps.is_empty() {
                    steps.push(base.clone());
                    self.overloaded_derefs.push((name.span, steps));
                }
                self.field(&base, name)
            }
            ExprKind::Index { expr, index } => {
                let base = self.expr(expr);
                let idx = self.expr(index);
                let mut base = self.deep(&base).strip_refs().clone();
                let is_range = match self.shallow(&idx) {
                    Ty::Range(_) => true,
                    Ty::Adt(d, _) => self.t.is_range_struct(d),
                    _ => false,
                };
                // `cell.borrow()[0]` on a `Ref<Vec<T>>`: what it dereferences
                // to, through `Deref`, is indexed.
                if !is_range {
                    let mut steps = Vec::new();
                    while let Ty::Adt(d, _) = &base
                        && Some(*d) != self.t.vec_def
                        && !self.is_hash_map(*d)
                        && steps.len() < 4
                        && let Some(next) = self.deref_target(&base)
                    {
                        steps.push(base);
                        base = self.deep(&next).strip_refs().clone();
                    }
                    if !steps.is_empty() {
                        steps.push(base.clone());
                        self.overloaded_derefs.push((e.span, steps));
                    }
                }
                // A range of positions is of `usize`s.
                if is_range {
                    match self.shallow(&idx) {
                        Ty::Range(t) => {
                            self.unify(&t, &Ty::Int(IntTy::Usize));
                        }
                        Ty::Adt(_, args) => {
                            if let Some(t) = args.first() {
                                self.unify(t, &Ty::Int(IntTy::Usize));
                            }
                        }
                        _ => {}
                    }
                }
                // `grid[(x, y)]` on a type with `Index`.
                if let Ty::Adt(d, _) = &base
                    && Some(*d) != self.t.vec_def
                    && Some(*d) != self.t.string_def
                    && !self.is_hash_map(*d)
                    && let Some(out) = self.index_op(&base, &idx, e.span, index.span)
                {
                    return out;
                }
                match base {
                    Ty::Array(t, _) | Ty::Slice(t) if is_range => Ty::Slice(t),
                    // `&v[1..3]`, `&s[..4]`: a slice of a list, or of text.
                    Ty::Adt(d, targs)
                        if is_range && Some(d) == self.t.vec_def && !targs.is_empty() =>
                    {
                        Ty::Slice(Box::new(targs[0].clone()))
                    }
                    Ty::Str if is_range => Ty::Str,
                    Ty::Adt(d, _) if is_range && Some(d) == self.t.string_def => Ty::Str,
                    // `map[&key]` on a `HashMap<K, V>`: `*map.get(&key).unwrap()`.
                    Ty::Adt(d, targs) if self.is_hash_map(d) && targs.len() == 2 => {
                        let key = self.deep(&idx);
                        let maybe_ref = match key {
                            Ty::Ref(..) | Ty::Unknown => true,
                            Ty::Infer(v) => self.vars[v as usize].0 == VarKind::General,
                            _ => false,
                        };
                        if !maybe_ref {
                            let map = self.describe(&Ty::Adt(d, targs.clone()));
                            let key = self.describe(&key);
                            self.diagnostics.push(
                                Diagnostic::error(
                                    format!("the type `{map}` can't be indexed by `{key}`"),
                                    index.span,
                                )
                                .with_code("E0277")
                                .with_help("index a map with a reference to the key: `map[&key]`"),
                            );
                        }
                        targs[1].clone()
                    }
                    // `v[i]` on a `Vec<T>`.
                    Ty::Adt(d, targs) if Some(d) == self.t.vec_def && !targs.is_empty() => {
                        if let Ty::Infer(v) = self.shallow(&idx)
                            && self.vars[v as usize].0 == VarKind::Int
                        {
                            self.unify(&idx, &Ty::Int(IntTy::Usize));
                        }
                        targs[0].clone()
                    }
                    Ty::Array(t, _) | Ty::Slice(t) => {
                        // Integer literals used as indexes are `usize`.
                        if let Ty::Infer(v) = self.shallow(&idx)
                            && self.vars[v as usize].0 == VarKind::Int
                        {
                            self.unify(&idx, &Ty::Int(IntTy::Usize));
                        }
                        *t
                    }
                    _ => Ty::Unknown,
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let elem = self.fresh(VarKind::General);
                for part in [start, end].into_iter().flatten() {
                    let t = self.expr(part);
                    self.coerce(&t, &elem, part.span);
                }
                // The prelude's `Range`, `RangeInclusive` (iterators),
                // `RangeFrom`, `RangeTo`, `RangeToInclusive` and `RangeFull`.
                match self
                    .t
                    .range_struct(start.is_some(), end.is_some(), *inclusive)
                {
                    Some(d) if start.is_none() && end.is_none() => Ty::Adt(d, Vec::new()),
                    Some(d) => Ty::Adt(d, vec![elem]),
                    None => Ty::Range(Box::new(elem)),
                }
            }
            ExprKind::Tuple(es) if es.is_empty() => Ty::Unit,
            // `(n, Box::new(Sq(1.0)))` where a `(u32, Box<dyn Shape>)` is
            // expected, `(w, 1)` (`w: &&str`) where a `(&str, usize)` is: each
            // part becomes its expected type.
            ExprKind::Tuple(es)
                if let Some(ts) = self.tuple_expected.take().or_else(|| {
                    match branches.as_ref().map(|t| self.shallow(t)) {
                        Some(Ty::Tuple(ts)) if ts.len() == es.len() => Some(ts),
                        _ => None,
                    }
                }) =>
            {
                for (e, t) in es.iter().zip(&ts) {
                    let got = self.expr_expecting(e, t);
                    self.coerce(&got, t, e.span);
                }
                Ty::Tuple(ts)
            }
            ExprKind::Tuple(es) => Ty::Tuple(es.iter().map(|e| self.expr(e)).collect()),
            ExprKind::Array(es) => {
                // `let fs: [Box<dyn Fn(u32) -> u32>; 2] = [Box::new(..), ..]`:
                // each element made the type expected (a `dyn` pointer).
                let wanted = match branches.as_ref().map(|t| self.shallow(t)) {
                    Some(Ty::Array(e, _) | Ty::Slice(e)) => Some(*e),
                    _ => None,
                };
                let elem = wanted
                    .clone()
                    .unwrap_or_else(|| self.fresh(VarKind::General));
                for e in es {
                    let t = match &wanted {
                        Some(w) => self.expr_expecting(e, w),
                        None => self.expr(e),
                    };
                    self.coerce(&t, &elem, e.span);
                }
                Ty::Array(Box::new(elem), es.len() as u64)
            }
            ExprKind::ArrayRepeat { value, count } => {
                let t = self.expr(value);
                let c = self.expr(count);
                if let Ty::Infer(_) = self.shallow(&c) {
                    self.unify(&c, &Ty::Int(IntTy::Usize));
                }
                // `[x; n]` copies `x`, but for a constant (`[EMPTY; 3]`),
                // which is made again for each element.
                let constant = matches!(&value.kind, ExprKind::Path(p)
                    if self.t.path_def(p).is_some_and(|d| self.t.res.def(d).kind == DefKind::Const));
                if !constant {
                    self.copy_checks.push((value.span, t.clone()));
                }
                let n = match self.t.const_int(count) {
                    Some(n) => n,
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "an array's length must be a number or a constant",
                                count.span,
                            )
                            .with_code("E0435")
                            .with_help("for a length known only when the program runs, use `vec![value; n]`"),
                        );
                        ARRAY_LEN_UNKNOWN
                    }
                };
                Ty::Array(Box::new(t), n)
            }
            ExprKind::Struct { path, fields, base } => {
                self.struct_lit(path, fields, base.as_deref(), e.span)
            }
            ExprKind::Block { label, block } => match label {
                // A labeled block can `break 'label value`.
                Some(l) => {
                    let break_ty = self.fresh(VarKind::General);
                    self.loops.push(LoopCx {
                        label: Some(l.name.clone()),
                        is_loop: true,
                        break_ty: break_ty.clone(),
                        broke: false,
                    });
                    let t = self.block(block);
                    self.loops.pop();
                    self.coerce(&t, &break_ty, block.span);
                    break_ty
                }
                None => {
                    self.expected = branches.clone();
                    self.block(block)
                }
            },
            ExprKind::Unsafe(b) => {
                self.unsafe_depth += 1;
                let t = self.block(b);
                self.unsafe_depth -= 1;
                t
            }
            ExprKind::Const(b) => self.block(b),
            ExprKind::Async { block, .. } => {
                let saved = std::mem::replace(&mut self.ret, Ty::Unknown);
                self.block(block);
                self.ret = saved;
                Ty::Unknown
            }
            ExprKind::If { cond, then, else_ } => {
                let value_wanted = self.value_wanted;
                let c = self.expr(cond);
                self.coerce(&c, &Ty::Bool, cond.span);
                if let (Some(expected), Some(else_)) = (&branches, else_) {
                    // Each branch becomes the expected `dyn` pointer.
                    self.expected = Some(expected.clone());
                    let then_ty = self.block(then);
                    let span = then.tail().map_or(then.span, |t| t.span);
                    self.coerce(&then_ty, expected, span);
                    let else_ty = self.expr_expecting(else_, expected);
                    self.coerce(&else_ty, expected, else_.span);
                    return expected.clone();
                }
                let then_ty = self.block(then);
                match else_ {
                    Some(else_) => {
                        let else_ty = self.expr(else_);
                        let span = else_.span;
                        // `if c { add } else { mul }`: a `fn` pointer.
                        if let Some(ptr) = self.fn_lub(&then_ty, &else_ty) {
                            let then_span = then.tail().map_or(then.span, |t| t.span);
                            self.coerce(&then_ty, &ptr, then_span);
                            self.coerce(&else_ty, &ptr, span);
                            return ptr;
                        }
                        // The branch that finishes decides the type.
                        if matches!(self.shallow(&then_ty), Ty::Never) {
                            else_ty
                        } else {
                            // `if c { 1 } else { "a" }`: the first branch
                            // said which type.
                            let first = then.tail().map_or(then.span, |t| t.span);
                            self.cause = Some((first, "expected because of this".to_owned()));
                            self.coerce(&else_ty, &then_ty, span);
                            self.cause = None;
                            then_ty
                        }
                    }
                    None => {
                        let span = then.tail().map_or(then.span, |t| t.span);
                        // `let x = if c { 1 };`: a value, but none when `c`
                        // is false (E0317).
                        let found = self.shallow(&then_ty);
                        if value_wanted
                            && !matches!(found, Ty::Unit | Ty::Never | Ty::Unknown)
                            && !(matches!(found, Ty::Infer(v) if self.vars[v as usize].0 == VarKind::General))
                        {
                            self.diagnostics.push(
                                Diagnostic::error("`if` may be missing an `else` clause", e.span)
                                    .with_code("E0317")
                                    .with_label(span, "this is the `if`'s value")
                                    .with_note("an `if` without `else` has no value when its condition is false")
                                    .with_help("add an `else` with a value of the same type"),
                            );
                            return Ty::Unknown;
                        }
                        self.coerce(&then_ty, &Ty::Unit, span);
                        Ty::Unit
                    }
                }
            }
            ExprKind::Let { pat, expr } => {
                let t = self.expr(expr);
                self.pat(pat, &t, None);
                Ty::Bool
            }
            ExprKind::Match { scrutinee, arms } => {
                let s = self.expr(scrutinee);
                // Each arm becomes the expected `dyn` pointer, if there is one.
                let result = branches
                    .clone()
                    .unwrap_or_else(|| self.fresh(VarKind::General));
                self.pat_checks.push(exhaustive::PatCheck {
                    span: scrutinee.span,
                    ty: s.clone(),
                    arms: arms
                        .iter()
                        .map(|a| (a.pat.clone(), a.guard.is_some()))
                        .collect(),
                    is_let: false,
                    insert_at: arms.last().map(|a| a.span.end),
                });
                for arm in arms {
                    self.pat(&arm.pat, &s, None);
                    if let Some(g) = &arm.guard {
                        let t = self.expr(g);
                        self.coerce(&t, &Ty::Bool, g.span);
                    }
                    self.expected = branches.clone();
                    let t = self.expr(&arm.body);
                    self.coerce(&t, &result, arm.body.span);
                }
                if arms.is_empty() { Ty::Never } else { result }
            }
            ExprKind::While { label, cond, body } => {
                let c = self.expr(cond);
                self.coerce(&c, &Ty::Bool, cond.span);
                self.in_loop(label.as_ref(), false, |cx| {
                    cx.block(body);
                });
                Ty::Unit
            }
            ExprKind::Loop { label, body } => {
                let (broke, ty) = self.in_loop(label.as_ref(), true, |cx| {
                    cx.block(body);
                });
                if broke { ty } else { Ty::Never }
            }
            ExprKind::For {
                label,
                pat,
                iter,
                body,
            } => {
                let it = self.expr(iter);
                let elem = match self.deep(&it) {
                    // `&mut q` / `q.iter_mut()`: each item borrows its
                    // components; `&q` / `q.iter()` only reads them.
                    Ty::Ref(m, q) if matches!(*q, Ty::Query(..)) => {
                        let Ty::Query(items, _) = *q else {
                            unreachable!()
                        };
                        let res = self.t.res;
                        let mut refs: Vec<Ty> = items
                            .into_iter()
                            .map(|(im, t)| {
                                if is_entity(&t, res) {
                                    t
                                } else {
                                    Ty::Ref(im && m, Box::new(t))
                                }
                            })
                            .collect();
                        if refs.len() == 1 {
                            refs.remove(0)
                        } else {
                            Ty::Tuple(refs)
                        }
                    }
                    Ty::Range(t) | Ty::Array(t, _) => *t,
                    // `for x in v` on a `Vec<T>`: its elements, through its
                    // `into_iter()`.
                    Ty::Adt(d, a) if Some(d) == self.t.vec_def && a.len() == 1 => {
                        let it = Ty::Adt(d, a.clone());
                        self.loop_item_by_method(&it, "into_iter", iter.span)
                            .unwrap_or_else(|| a[0].clone())
                    }
                    // `for x in &v` / `&mut v` on a `Vec<T>`: references to
                    // its elements.
                    Ty::Ref(m, t) if matches!(&*t, Ty::Adt(d, a) if Some(*d) == self.t.vec_def && !a.is_empty()) =>
                    {
                        let Ty::Adt(_, a) = *t else { unreachable!() };
                        Ty::Ref(m, Box::new(a[0].clone()))
                    }
                    // `for (k, v) in &map`: the iterator its `iter()` (or
                    // `iter_mut()`) gives, as Rust's `IntoIterator` does.
                    Ty::Ref(m, t)
                        if self.iterator_item(&t).is_none()
                            && let Some(item) = self.loop_item_by_method(
                                &t,
                                if m { "iter_mut" } else { "iter" },
                                iter.span,
                            ) =>
                    {
                        item
                    }
                    // `for x in &s` over an `impl IntoIterator for &S`: its
                    // `into_iter()`, which takes the reference.
                    Ty::Ref(m, t)
                        if matches!(&*t, Ty::Adt(..))
                            && self.ref_into_iter(&t, m)
                            && let Some(item) =
                                self.loop_item_by_method(&t, "into_iter", iter.span) =>
                    {
                        item
                    }
                    Ty::Ref(m, t) => match *t {
                        Ty::Array(e, _) | Ty::Slice(e) => Ty::Ref(m, e),
                        // `for x in &mut counter` where `Counter: Iterator`.
                        inner if m => self.iterator_item(&inner).unwrap_or(Ty::Unknown),
                        _ => Ty::Unknown,
                    },
                    // `for x in counter`: any iterator, or what
                    // `into_iter()` gives.
                    other => self.iterator_item(&other).unwrap_or_else(|| {
                        self.loop_item_by_method(&other, "into_iter", iter.span)
                            .or_else(|| self.loop_item_by_into_iterator(&other, iter.span))
                            .unwrap_or(Ty::Unknown)
                    }),
                };
                self.pat(pat, &elem, None);
                self.in_loop(label.as_ref(), false, |cx| {
                    cx.block(body);
                });
                Ty::Unit
            }
            ExprKind::Break { label, value } => {
                let t = match value {
                    Some(v) => self.expr(v),
                    None => Ty::Unit,
                };
                let target = match label {
                    Some(l) => self
                        .loops
                        .iter()
                        .rposition(|lp| lp.label.as_deref() == Some(l.name.as_str())),
                    None => self
                        .loops
                        .iter()
                        .rposition(|lp| lp.label.is_none() || lp.is_loop),
                };
                if let Some(i) = target {
                    self.loops[i].broke = true;
                    if self.loops[i].is_loop {
                        let break_ty = self.loops[i].break_ty.clone();
                        self.coerce(
                            &t,
                            &break_ty,
                            value.as_ref().map_or(Span::default(), |v| v.span),
                        );
                    }
                }
                Ty::Never
            }
            ExprKind::Continue { .. } => Ty::Never,
            ExprKind::Return(value) => {
                let ret = self.ret.clone();
                let t = match value {
                    Some(v) => self.expr_expecting(v, &ret),
                    None => Ty::Unit,
                };
                self.cause = self.return_cause();
                self.coerce(&t, &ret, value.as_ref().map_or(Span::default(), |v| v.span));
                self.cause = None;
                Ty::Never
            }
            ExprKind::Closure(c) => self.closure(c, e.span),
            ExprKind::Try(inner) => {
                let t = self.expr(inner);
                self.try_expr(&t, e.span)
            }
            ExprKind::Await(inner) => {
                self.expr(inner);
                Ty::Unknown
            }
            ExprKind::MacroCall(m) => self.macro_call(m),
        }
    }

    /// Runs `body` inside a loop context; returns whether it broke out, and
    /// the type of its `break` values.
    pub(super) fn in_loop(
        &mut self,
        label: Option<&ast::Lifetime>,
        is_loop: bool,
        body: impl FnOnce(&mut Self),
    ) -> (bool, Ty) {
        let break_ty = self.fresh(VarKind::General);
        self.loops.push(LoopCx {
            label: label.map(|l| l.name.clone()),
            is_loop,
            break_ty: break_ty.clone(),
            broke: false,
        });
        let saved = self.diverges;
        body(self);
        self.diverges = saved;
        let lp = self.loops.pop().expect("pushed above");
        (lp.broke, if lp.broke { lp.break_ty } else { Ty::Unit })
    }

    /// A value that can't be called: a number, `bool`, `char`, text, a
    /// tuple, an array, a struct or enum value.
    /// A `dyn FnMut` or `dyn FnOnce` called through `base`'s `Deref`: it
    /// needs `DerefMut` or a move out, which rustc refuses (E0596, E0507).
    fn dyn_call_through_deref(&mut self, tr: DefId, base: &Ty, span: Span) {
        let Ty::Adt(adt, _) = base else { return };
        let wrapper = self.t.res.def(*adt).name.clone();
        let shown = self.describe(&self.finalize(base));
        let d = match self.t.res.def(tr).name.as_str() {
            "FnMut" => Diagnostic::error(
                format!("cannot borrow data in an `{wrapper}` as mutable"),
                span,
            )
            .with_code("E0596")
            .with_help(format!(
                "trait `DerefMut` is required to modify through a dereference, \
                 but it is not implemented for `{shown}`"
            )),
            "FnOnce" => Diagnostic::error(format!("cannot move out of an `{wrapper}`"), span)
                .with_code("E0507"),
            _ => return,
        };
        self.diagnostics.push(d);
    }

    /// For a callee that isn't callable but dereferences through `Deref`
    /// (behind references and boxes) to a closure, a `fn` pointer or a
    /// `dyn Fn*`: the type dereferenced, then its target.
    fn callee_through_deref(&self, t: &Ty) -> Option<Vec<Ty>> {
        let mut base = self.shallow(t);
        while let Ty::Ref(_, inner) | Ty::Box(inner) = base {
            base = self.shallow(&inner);
        }
        if !matches!(base, Ty::Adt(..)) {
            return None;
        }
        let target = self.shallow(&self.deref_target(&base)?);
        let callable = match &target {
            Ty::Closure(..) | Ty::FnPtr(..) => true,
            Ty::Dyn(..) => self.dyn_fn_signature(&target).is_some(),
            _ => false,
        };
        callable.then(|| vec![base, target])
    }

    fn not_a_function(&self, t: &Ty) -> bool {
        match t {
            Ty::Int(_)
            | Ty::Float(_)
            | Ty::Bool
            | Ty::Char
            | Ty::Str
            | Ty::Tuple(_)
            | Ty::Array(..)
            | Ty::Adt(..) => true,
            Ty::Infer(v) => matches!(self.vars[*v as usize].0, VarKind::Int | VarKind::Float),
            _ => false,
        }
    }

    /// Integer literals that don't fit their type (Rust's deny-by-default
    /// `overflowing_literals`): `let d: u8 = 300;`, `-129i8`.
    pub(super) fn literal_overflows(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        for (span, value, negated) in &self.literal_values {
            let Some((_, ty)) = self.expr_types.iter().find(|(s, _)| s == span) else {
                continue;
            };
            // Only a type something decided, not the `i32` a literal
            // defaults to (it may go to what isn't known).
            let Ty::Int(t) = self.deep(ty) else {
                continue;
            };
            let bits = match t {
                IntTy::I8 | IntTy::U8 => 8,
                IntTy::I16 | IntTy::U16 => 16,
                IntTy::I32 | IntTy::U32 | IntTy::Isize | IntTy::Usize => 32,
                IntTy::I64 | IntTy::U64 => 64,
                IntTy::I128 | IntTy::U128 => 128,
            };
            let signed = matches!(
                t,
                IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64 | IntTy::I128 | IntTy::Isize
            );
            let (min, max): (i128, u128) = if signed {
                (i128::MIN >> (128 - bits), (1u128 << (bits - 1)) - 1)
            } else {
                (
                    0,
                    if bits == 128 {
                        u128::MAX
                    } else {
                        (1u128 << bits) - 1
                    },
                )
            };
            let fits = if *negated {
                signed && *value <= (min.unsigned_abs())
            } else {
                *value <= max
            };
            if !fits {
                let name = Ty::Int(t).display(self.t.res);
                let shown = if *negated {
                    format!("-{value}")
                } else {
                    value.to_string()
                };
                out.push(
                    Diagnostic::error(format!("literal out of range for `{name}`"), *span)
                        .with_code("overflowing_literals")
                        .with_note(format!(
                            "the literal `{shown}` doesn't fit into the type `{name}`, whose range is `{min}..={max}`"
                        ))
                        .with_help("use a wider type, or a value in range"),
                );
            }
        }
        out
    }

    pub(super) fn lit(&mut self, lit: &ast::Lit) -> Ty {
        match lit.kind {
            LitKind::Int => INT_NAMES
                .iter()
                .find(|(_, n)| lit.text.ends_with(n))
                .map_or_else(|| self.fresh(VarKind::Int), |(t, _)| Ty::Int(*t)),
            LitKind::Float => {
                if lit.text.ends_with("f32") {
                    Ty::Float(FloatTy::F32)
                } else if lit.text.ends_with("f64") {
                    Ty::Float(FloatTy::F64)
                } else {
                    self.fresh(VarKind::Float)
                }
            }
            LitKind::Bool => Ty::Bool,
            LitKind::Char => Ty::Char,
            LitKind::Byte => Ty::Int(IntTy::U8),
            LitKind::Str => Ty::Ref(false, Box::new(Ty::Str)),
            // `b"hi"`: a `&[u8; 2]`.
            LitKind::ByteStr => match oxeon_syntax::lit::unescape_bytes(&lit.text) {
                Some(bytes) => Ty::Ref(
                    false,
                    Box::new(Ty::Array(Box::new(Ty::Int(IntTy::U8)), bytes.len() as u64)),
                ),
                None => Ty::Unknown,
            },
        }
    }
}

impl FnCx<'_, '_> {
    /// `a.eq(&b)`, `a.lt(&b)` and the like (`PartialEq`'s and
    /// `PartialOrd`'s) for a type without such a method of its own: the
    /// comparison, `a == b`, `a < b`. (A function of its own, so the large,
    /// recursive `expr_inner` doesn't grow its frame.)
    /// `Trait::<A>::f`: the trait's arguments as written, when the segment
    /// before the function's name is a trait.
    #[inline(never)]
    fn written_trait_args(&mut self, p: &ast::Path) -> Vec<Ty> {
        let Some(seg) = p.segments.iter().rev().nth(1) else {
            return Vec::new();
        };
        let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &seg.args else {
            return Vec::new();
        };
        let is_trait = self
            .t
            .res
            .use_at(seg.ident.span.start)
            .is_some_and(|d| self.t.res.def(d).kind == DefKind::Trait);
        if !is_trait {
            return Vec::new();
        }
        args.iter()
            .filter_map(|a| match a {
                ast::GenericArg::Type(t) => Some(self.lower(t)),
                _ => None,
            })
            .collect()
    }

    /// `x.into()` with a target written (`Into::<u64>::into(x)`): the
    /// target. (Apart from `expr_inner`, whose frame is large already.)
    #[inline(never)]
    fn unify_written_target(&mut self, target: &Ty, written: Option<&ast::GenericArgs>) {
        if let Some(ast::GenericArgs::AngleBracketed { args, .. }) = written
            && let [ast::GenericArg::Type(t)] = args.as_slice()
        {
            let to = self.lower(t);
            self.unify(target, &to);
        }
    }

    #[inline(never)]
    fn builtin_op(
        &mut self,
        span: Span,
        method: &ast::Ident,
        arg: &ast::Expr,
        recv: &Ty,
        base: &Ty,
    ) -> Ty {
        use oxeon_syntax::ast::BinaryOp as B;
        let op = match method.name.as_str() {
            "eq" => B::Eq,
            "ne" => B::Ne,
            "lt" => B::Lt,
            "le" => B::Le,
            "gt" => B::Gt,
            _ => B::Ge,
        };
        let want = match self.shallow(recv) {
            Ty::Ref(_, inner) => Ty::Ref(false, inner),
            _ => Ty::Ref(false, Box::new(base.clone())),
        };
        let t = self.expr(arg);
        self.coerce(&t, &want, arg.span);
        if !matches!(op, B::Eq | B::Ne) {
            self.cmp_checks.push((method.span, base.clone(), true));
        }
        self.builtin_ops.push((span, op));
        Ty::Bool
    }
}

/// What a type is to `as` (rustc's `CastTy`): the types a primitive cast
/// converts between.
#[derive(Clone, PartialEq)]
enum CastTy {
    /// An integer other than `u8` (or an integer literal's variable).
    Int,
    U8,
    Bool,
    Char,
    /// An enum whose variants hold no data.
    Enum,
    Float,
    /// `*const T` (`false`) or `*mut T`, and what it points to.
    Ptr(bool, Ty),
    /// A function pointer, or a function item (made one by the cast).
    FnPtr,
}

impl CastTy {
    /// An integer, `bool`, `char` or fieldless enum (rustc's `Int(_)`).
    fn int_like(&self) -> bool {
        matches!(
            self,
            CastTy::Int | CastTy::U8 | CastTy::Bool | CastTy::Char | CastTy::Enum
        )
    }
}

impl FnCx<'_, '_> {
    /// `e as T`, `from` the operand's type: a coercion or one of Rust's
    /// primitive casts, as rustc's `check_cast` decides. A cast whose
    /// operand or target is still to be inferred (`x as _`) is checked once
    /// the function's body is ([`Self::check_later_casts`]), as rustc
    /// defers it. `inner` is the operand's span, where a coercion is
    /// recorded.
    pub(super) fn cast(&mut self, from: &Ty, to: &Ty, inner: Span, span: Span) {
        let general = |cx: &Self, t: &Ty| matches!(cx.shallow(t), Ty::Infer(v) if cx.vars[v as usize].0 == VarKind::General);
        // (`(1, 2) as (u8, u8)` too: rustc compares the tuple once its
        // literals are `i32`s.)
        let literals = !Self::coercion_target(&self.deep(to))
            && self.cast_ty(&self.deep(to)).is_none()
            && self.has_literal_var(&self.deep(from));
        if general(self, from) || general(self, to) || literals {
            self.later_casts
                .push((from.clone(), to.clone(), inner, span));
            return;
        }
        self.cast_check(from, to, inner, span);
    }

    /// Whether an integer or float literal's type, still to be decided, is
    /// part of `ty`.
    fn has_literal_var(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Infer(v) => self.vars[*v as usize].0 != VarKind::General,
            Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().any(|t| self.has_literal_var(t)),
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                self.has_literal_var(t)
            }
            _ => false,
        }
    }

    /// The casts [`Self::cast`] left for the end of the body: what isn't
    /// known by then isn't refused, and neither is what would be a
    /// coercion.
    pub(super) fn check_later_casts(&mut self) {
        for (from, to, inner, span) in std::mem::take(&mut self.later_casts) {
            self.cast_check(&from, &to, inner, span);
        }
    }

    /// Whether a coercion can make a `ty` of another type: a reference, a
    /// `Box`, a `fn` pointer, or a struct (`Rc<dyn Trait>`).
    fn coercion_target(ty: &Ty) -> bool {
        matches!(ty, Ty::Ref(..) | Ty::Box(_) | Ty::FnPtr(..) | Ty::Adt(..))
    }

    fn cast_ty(&self, ty: &Ty) -> Option<CastTy> {
        Some(match ty {
            Ty::Int(IntTy::U8) => CastTy::U8,
            Ty::Int(_) => CastTy::Int,
            Ty::Float(_) => CastTy::Float,
            Ty::Infer(v) => match self.vars[*v as usize].0 {
                VarKind::Int => CastTy::Int,
                VarKind::Float => CastTy::Float,
                VarKind::General => return None,
            },
            Ty::Bool => CastTy::Bool,
            Ty::Char => CastTy::Char,
            Ty::FnPtr(..) | Ty::FnDef(..) => CastTy::FnPtr,
            Ty::Adt(d, args) if args.len() == 1 && self.t.res.copy_whatever_args(*d) => {
                let res = self.t.res;
                if Some(*d) == res.lang(LangItem::MutPtr) {
                    CastTy::Ptr(true, args[0].clone())
                } else if Some(*d) == res.lang(LangItem::ConstPtr) {
                    CastTy::Ptr(false, args[0].clone())
                } else {
                    return None;
                }
            }
            Ty::Adt(d, _) if self.t.res.def(*d).kind == DefKind::Enum && !self.has_fields(*d) => {
                CastTy::Enum
            }
            _ => return None,
        })
    }

    /// Whether any of the enum `d`'s variants holds data.
    fn has_fields(&self, d: DefId) -> bool {
        self.t.res.defs.iter().enumerate().any(|(i, v)| {
            v.kind == DefKind::Variant
                && v.parent == Some(d)
                && self
                    .t
                    .adts
                    .get(&DefId(i as u32))
                    .is_some_and(|a| match &a.fields {
                        Fields::Unit => false,
                        Fields::Named(fs) => !fs.is_empty(),
                        Fields::Tuple(fs) => !fs.is_empty(),
                    })
        })
    }

    /// Whether a pointer to `ty` is wide (holds a length or a method table).
    fn wide_pointee(&self, ty: &Ty) -> bool {
        matches!(self.shallow(ty), Ty::Slice(_) | Ty::Str | Ty::Dyn(..))
    }

    /// Whether a pointer to the sized `a` becomes a pointer to the unsized
    /// `b` by an unsizing (`[T; N]` to `[T]`, a `T: Trait` to `dyn Trait`),
    /// as `&s as *const dyn Trait` and `*mut [T; N] as *mut [T]` are.
    fn ptr_unsizes(&mut self, a: &Ty, b: &Ty, span: Span) -> bool {
        let (a, b) = (self.deep(a), self.deep(b));
        match (&a, &b) {
            (Ty::Array(e, _), Ty::Slice(t)) => self.unify(e, t),
            (a, Ty::Dyn(..)) if !self.wide_pointee(a) => {
                // Its checks (E0277 for a type without the trait), but
                // not the `&dyn` a coercion builds: the pointer stays raw.
                let before = self.dyn_coercions.len();
                self.dyn_coercion(a, &b, span);
                self.dyn_coercions.truncate(before);
                true
            }
            _ => false,
        }
    }

    /// [`Self::cast`]'s check. `inner`: the operand's span, where a
    /// coercion is recorded.
    fn cast_check(&mut self, from: &Ty, to: &Ty, inner: Span, span: Span) {
        let (f, t) = (self.deep(from), self.deep(to));
        let unknown = |t: &Ty| matches!(t, Ty::Unknown | Ty::Never | Ty::Assoc(..));
        if unknown(&f) || unknown(&t) || f == t {
            return;
        }
        let (fk, tk) = (self.cast_ty(&f), self.cast_ty(&t));
        let shown = |cx: &Self| {
            (
                cx.finalize(&f).display(cx.t.res),
                cx.finalize(&t).display(cx.t.res),
            )
        };
        let non_primitive = |cx: &mut Self| {
            let (fs, ts) = shown(cx);
            cx.diagnostics.push(
                Diagnostic::error(format!("non-primitive cast: `{fs}` as `{ts}`"), span)
                    .with_code("E0605"),
            );
        };
        let invalid = |cx: &mut Self| {
            let (fs, ts) = shown(cx);
            cx.diagnostics.push(
                Diagnostic::error(format!("casting `{fs}` as `{ts}` is invalid"), span)
                    .with_code("E0606"),
            );
        };
        // A target `as` doesn't convert to: only a coercion (`&mut T` as
        // `&T`, `&[T; N]` as `&[T]`, `Box<T>` as `Box<dyn Trait>`, a
        // function as a `fn` pointer).
        if tk.is_none() || tk == Some(CastTy::FnPtr) {
            // What no coercion makes (`(1, 2) as (u8, u8)`): the same type,
            // its literals' types decided.
            if !Self::coercion_target(&t) {
                let (fl, tl) = (self.finalize(&f), self.finalize(&t));
                if fl != tl && fl.is_known() && tl.is_known() {
                    non_primitive(self);
                }
                return;
            }
            if matches!(t, Ty::FnPtr(..)) {
                if matches!(f, Ty::FnDef(..) | Ty::Closure(..) | Ty::FnPtr(..)) {
                    self.coerce(&f, &t, inner);
                } else {
                    non_primitive(self);
                }
                return;
            }
            if self.is_dyn_pointer(&t) {
                self.coerce(&f, &t, inner);
                return;
            }
            // Tried as a coercion: what it reports becomes E0605.
            let before = self.diagnostics.len();
            self.coerce(&f, &t, inner);
            if self.diagnostics.len() > before {
                self.diagnostics.truncate(before);
                non_primitive(self);
            }
            return;
        }
        // The library's own casts go beyond Rust's (`u32 as char` in
        // `char::from_u32`, after its checks).
        let in_library = self.t.library
            || span.start >= self.t.own_len
            || self
                .t
                .library_span
                .is_some_and(|l| l.start <= span.start && span.end <= l.end);
        if in_library {
            return;
        }
        let tk = tk.expect("a cast type");
        // `&x as *const T` (a coercion), `&arr as *const T` for an array of
        // `T`; nothing else from a reference.
        if let Ty::Ref(m, pointee) = &f {
            let ok = match &tk {
                CastTy::Ptr(pm, target) => {
                    (*m || !*pm)
                        && (self.unify(pointee, target)
                            || matches!(self.deep(pointee), Ty::Array(e, _) if self.unify(&e, target))
                            || self.ptr_unsizes(pointee, target, inner))
                }
                _ => false,
            };
            if !ok {
                invalid(self);
                if matches!(tk, CastTy::Int | CastTy::U8 | CastTy::Float)
                    && self
                        .cast_ty(&self.deep(pointee))
                        .is_some_and(|k| matches!(k, CastTy::Int | CastTy::U8 | CastTy::Float))
                    && let Some(d) = self.diagnostics.last_mut()
                {
                    *d = d.clone().with_help("dereference the expression: `*`");
                }
            }
            return;
        }
        let Some(fk) = fk else {
            non_primitive(self);
            if matches!(f, Ty::Adt(d, _) if self.t.res.def(d).kind == DefKind::Enum)
                && let Some(d) = self.diagnostics.last_mut()
            {
                *d = d.clone().with_help(
                    "only an enum whose variants have no fields can be cast to a number",
                );
            }
            return;
        };
        use CastTy as K;
        match (&fk, &tk) {
            (K::Bool | K::Enum | K::Char, K::Float)
            | (K::Bool | K::Enum | K::Char | K::Float, K::Ptr(..))
            | (K::Ptr(..) | K::FnPtr, K::Float) => invalid(self),
            (_, K::Bool) => {
                let (fs, _) = shown(self);
                self.diagnostics.push(
                    Diagnostic::error(format!("cannot cast `{fs}` as `bool`"), span)
                        .with_code("E0054")
                        .with_help("compare with zero instead: `!= 0`"),
                );
            }
            (K::U8, K::Char) => {}
            (_, K::Char) => {
                let (fs, _) = shown(self);
                self.diagnostics.push(
                    Diagnostic::error(format!("only `u8` can be cast as `char`, not `{fs}`"), span)
                        .with_code("E0604"),
                );
            }
            (K::Ptr(_, a), K::Ptr(_, b)) => {
                let (a, b) = (self.deep(a), self.deep(b));
                if self.wide_pointee(&a) && self.wide_pointee(&b) {
                    // Both wide: the same kind of metadata (a length, or
                    // the same trait's method table).
                    let note = match (&a, &b) {
                        (Ty::Dyn(x, ..), Ty::Dyn(y, ..)) => {
                            (x != y).then_some("the trait objects may have different vtables")
                        }
                        (Ty::Slice(_) | Ty::Str, Ty::Dyn(..)) => {
                            let at = self.finalize(&a).display(self.t.res);
                            self.diagnostics.push(
                                Diagnostic::error(
                                    format!("the size for values of type `{at}` cannot be known at compilation time"),
                                    span,
                                )
                                .with_code("E0277"),
                            );
                            None
                        }
                        (Ty::Dyn(..), _) => Some("the pointers have different metadata"),
                        _ => None,
                    };
                    if let Some(note) = note {
                        invalid(self);
                        if let Some(d) = self.diagnostics.last_mut() {
                            *d = d.clone().with_note(note);
                        }
                    }
                } else if !self.wide_pointee(&a)
                    && self.wide_pointee(&b)
                    && !self.ptr_unsizes(&a, &b, inner)
                {
                    let (fs, ts) = shown(self);
                    self.diagnostics.push(
                        Diagnostic::error(
                            format!("cannot cast thin pointer `{fs}` to wide pointer `{ts}`"),
                            span,
                        )
                        .with_code("E0607"),
                    );
                }
            }
            (K::Ptr(_, a), k) if k.int_like() => {
                if self.wide_pointee(a) {
                    invalid(self);
                }
            }
            (K::FnPtr, k) if k.int_like() => {}
            (K::Int | K::U8, K::Ptr(_, b)) | (K::FnPtr, K::Ptr(_, b)) => {
                if self.wide_pointee(b) {
                    invalid(self);
                }
            }
            (k, K::Int | K::U8 | K::Float) if k.int_like() || *k == K::Float => {}
            _ => invalid(self),
        }
    }
}

impl FnCx<'_, '_> {
    /// `v.get(1..)`, `s.get_mut(..2)`, `v.get(r)` for a `r: Range<usize>`:
    /// the library's method for a range in place of `get`'s index (Rust's
    /// `get` takes either, as a `SliceIndex`).
    fn range_method(&self, name: &str, args: &[ast::Expr]) -> Option<&'static str> {
        let [arg] = args else { return None };
        let mut arg = arg;
        while let ExprKind::Paren(inner) = &arg.kind {
            arg = inner;
        }
        let range = match &arg.kind {
            ExprKind::Range { .. } => true,
            ExprKind::Path(path) => self.t.path_def(path).is_some_and(|def| {
                matches!(self.t.res.def(def).kind, DefKind::Local | DefKind::Param)
                    && self
                        .locals
                        .get(&def)
                        .is_some_and(|t| self.is_range_ty(&self.deep(t)))
            }),
            _ => false,
        };
        if !range {
            return None;
        }
        Some(match name {
            "get" => "__get_range",
            "get_mut" => "__get_range_mut",
            "get_unchecked" => "__get_unchecked_range",
            "get_unchecked_mut" => "__get_unchecked_range_mut",
            _ => return None,
        })
    }

    /// Whether `ty` is one of the prelude's ranges (`1..3`, `..=2`, `..`).
    fn is_range_ty(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Range(_) => true,
            Ty::Adt(d, _) => self.t.is_range_struct(*d),
            _ => false,
        }
    }
}
