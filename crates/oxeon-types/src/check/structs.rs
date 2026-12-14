//! Fields, struct literals and map indexing.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    pub(super) fn field(&mut self, base: &Ty, name: &ast::Ident) -> Ty {
        match base {
            Ty::Tuple(ts) => name
                .name
                .parse::<usize>()
                .ok()
                .and_then(|i| ts.get(i).cloned())
                .unwrap_or(Ty::Unknown),
            Ty::Adt(d, args) => match self.t.field(*d, &name.name) {
                Some((def, ty)) => {
                    let generics = self
                        .t
                        .adts
                        .get(d)
                        .map(|a| a.generics.clone())
                        .unwrap_or_default();
                    let map: HashMap<DefId, Ty> =
                        generics.into_iter().zip(args.iter().cloned()).collect();
                    let ty = ty.subst(&map);
                    if !self.t.res.field_visible_at(*d, &name.name, name.span.start) {
                        self.private_field(*d, name);
                    }
                    if let Some(def) = def {
                        self.member_refs.push(Reference {
                            span: name.span,
                            def,
                        });
                    }
                    ty
                }
                None => {
                    if let Some(Fields::Named(fields)) = self.t.adts.get(d).map(|a| &a.fields) {
                        let names: Vec<String> = fields.iter().map(|(n, ..)| n.clone()).collect();
                        let ty_name = self.t.res.def(*d).name.clone();
                        let mut diag = Diagnostic::error(
                            format!("no field `{}` on type `{ty_name}`", name.name),
                            name.span,
                        )
                        .with_code("E0609");
                        if let Some(similar) = crate::resolve::similar_name(&name.name, &names) {
                            diag = diag
                                .with_help(format!(
                                    "a field with a similar name exists: `{similar}`"
                                ))
                                .with_fix(format!("Replace with `{similar}`"), name.span, similar);
                        }
                        self.diagnostics.push(diag);
                    }
                    Ty::Unknown
                }
            },
            _ => Ty::Unknown,
        }
    }

    /// E0616: reading or writing a field that's private here.
    fn private_field(&mut self, owner: DefId, name: &ast::Ident) {
        let mut d = Diagnostic::error(
            format!(
                "field `{}` of struct `{}` is private",
                name.name,
                self.t.res.def(owner).name
            ),
            name.span,
        )
        .with_code("E0616")
        .with_label(name.span, "private field");
        if self.t.method(owner, &name.name).is_some() {
            d = d.with_help(format!(
                "a method `{}` also exists, call it with parentheses",
                name.name
            ));
        }
        self.diagnostics.push(d);
    }

    pub(super) fn struct_lit(
        &mut self,
        path: &ast::Path,
        fields: &[ast::FieldInit],
        base: Option<&ast::Expr>,
        span: Span,
    ) -> Ty {
        let info = self
            .t
            .path_def(path)
            .and_then(|d| self.t.adts.get(&d).map(|a| (d, a.clone())));
        let Some((def, info)) = info else {
            for f in fields {
                if let Some(v) = &f.value {
                    self.expr(v);
                }
            }
            if let Some(b) = base {
                self.expr(b);
            }
            return Ty::Unknown;
        };
        let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
        let (owner, map) = self
            .instantiate_owner(def, None)
            .unwrap_or((info.owner.clone(), HashMap::default()));
        // With a type expected (`let l: L<i32> = L { .. }`), the literal's
        // type arguments are that type's first, so each field's value is
        // checked against its type with them (`f: Some(|| 3)` for an
        // `Option<fn() -> T>` field becomes an `Option<fn() -> i32>`).
        if let Some((at, expected)) = self.call_expected.take()
            && at == span
        {
            self.expect_result(&owner, &expected);
        }
        let declared: Vec<(String, Ty)> = match &info.fields {
            Fields::Named(fs) => fs
                .iter()
                .map(|(n, _, t)| {
                    (
                        n.clone(),
                        self.t.lower(t, &info.owner, &allowed).subst(&map),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        let type_name = self.t.res.def(def).name.clone();
        let mut given = HashSet::default();
        for f in fields {
            let value_ty = match &f.value {
                // With the field's type expected (`stages: vec![Box::new(|x|
                // ..)]` for a `Vec<Box<dyn Fn(u32) -> u32>>`).
                Some(v) => match declared.iter().find(|(n, _)| *n == f.name.name) {
                    Some((_, ty)) => {
                        let ty = ty.clone();
                        self.expr_expecting(v, &ty)
                    }
                    None => self.expr(v),
                },
                // Shorthand `Point { x }`: the variable `x`.
                None => match self.t.res.def_at(f.name.span.start) {
                    Some(d)
                        if matches!(self.t.res.def(d).kind, DefKind::Local | DefKind::Param) =>
                    {
                        let ty = self.locals.get(&d).cloned().unwrap_or(Ty::Unknown);
                        // Its type, where a coercion of it is lowered.
                        self.expr_types.push((f.name.span, ty.clone()));
                        ty
                    }
                    _ => Ty::Unknown,
                },
            };
            given.insert(f.name.name.clone());
            match declared.iter().find(|(n, _)| *n == f.name.name) {
                Some((_, ty)) => {
                    let ty = ty.clone();
                    // A label at the field's declaration, if it's ours.
                    self.cause = self
                        .t
                        .res
                        .defs
                        .iter()
                        .find(|d| {
                            d.kind == DefKind::Field
                                && d.parent == Some(def)
                                && d.name == f.name.name
                        })
                        .map(|d| d.decl)
                        .filter(|s| s.start < self.t.own_len)
                        .map(|s| (s, format!("`{}` is declared here", f.name.name)));
                    self.coerce(
                        &value_ty,
                        &ty,
                        f.value.as_ref().map_or(f.name.span, |v| v.span),
                    );
                    self.cause = None;
                }
                None if matches!(info.fields, Fields::Named(_)) => {
                    let names: Vec<String> = declared.iter().map(|(n, _)| n.clone()).collect();
                    let mut diag = Diagnostic::error(
                        format!("`{type_name}` has no field named `{}`", f.name.name),
                        f.name.span,
                    )
                    .with_code("E0560");
                    if let Some(similar) = crate::resolve::similar_name(&f.name.name, &names) {
                        diag = diag
                            .with_help(format!("a field with a similar name exists: `{similar}`"))
                            .with_fix(format!("Replace with `{similar}`"), f.name.span, similar);
                    }
                    self.diagnostics.push(diag);
                }
                None => {}
            }
        }
        match base {
            Some(b) => {
                let t = self.expr(b);
                self.coerce(&t, &owner, b.span);
            }
            None => {
                let missing: Vec<String> = declared
                    .iter()
                    .filter(|(n, _)| !given.contains(n))
                    .map(|(n, _)| format!("`{n}`"))
                    .collect();
                if !missing.is_empty() {
                    let list = match missing.as_slice() {
                        [one] => format!("field {one}"),
                        [init @ .., last] => format!("fields {} and {last}", init.join(", ")),
                        [] => unreachable!(),
                    };
                    // `name: todo!()` for each, after the last field written.
                    let filled: Vec<String> = declared
                        .iter()
                        .filter(|(n, _)| !given.contains(n))
                        .map(|(n, _)| format!("{n}: todo!()"))
                        .collect();
                    let (at, text) = match fields.last() {
                        Some(f) => (f.span.end, format!(", {}", filled.join(", "))),
                        None => (
                            span.end.saturating_sub(1),
                            format!(" {} ", filled.join(", ")),
                        ),
                    };
                    self.diagnostics.push(
                        Diagnostic::error(
                            format!("missing {list} in initializer of `{type_name}`"),
                            span,
                        )
                        .with_code("E0063")
                        .with_fix(
                            "Add the missing fields",
                            Span::new(at, at),
                            text,
                        ),
                    );
                }
            }
        }
        owner
    }

    /// The prelude's `HashMap`.
    pub(super) fn is_hash_map(&self, d: DefId) -> bool {
        Some(d) == self.t.res.lang(LangItem::HashMap)
    }

    /// `map[&key] = value`, which Rust refuses: a map's `Index` gives
    /// only a shared reference.
    pub(super) fn map_index_write(&mut self, lhs: &ast::Expr) {
        let ExprKind::Index { expr, .. } = &lhs.kind else {
            return;
        };
        let found = self
            .expr_types
            .iter()
            .rev()
            .find(|(sp, _)| *sp == expr.span);
        let Some(base) = found.map(|(_, t)| t.clone()) else {
            return;
        };
        let base = self.deep(&base);
        if let Ty::Adt(d, _) = base.strip_refs()
            && self.is_hash_map(*d)
        {
            let shown = base.strip_refs().display(self.t.res);
            self.diagnostics.push(
                Diagnostic::error(
                    format!("cannot assign to data in an index of `{shown}`"),
                    lhs.span,
                )
                .with_code("E0594")
                .with_help("use `insert`, or change the value through `get_mut`"),
            );
            return;
        }
        // `grid[i] = x` through `Index` alone.
        let through_index = self.operator_methods.iter().any(|(sp, _)| *sp == lhs.span);
        if through_index && !self.index_muts.iter().any(|(sp, ..)| *sp == lhs.span) {
            let shown = base.strip_refs().display(self.t.res);
            self.diagnostics.push(
                Diagnostic::error(
                    format!("cannot assign to data in an index of `{shown}`"),
                    lhs.span,
                )
                .with_code("E0594")
                .with_help(format!("implement `IndexMut` for `{shown}`, which `Index` gives only a shared reference")),
            );
        }
    }
}
