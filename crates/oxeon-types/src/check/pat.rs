//! Patterns.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    /// Binds the variables in `pat`, matched against a value of `expected`.
    /// `by_ref` is set once matching goes through a reference (Rust's
    /// default binding modes): the variables then hold references.
    pub(super) fn pat(&mut self, pat: &ast::Pat, expected: &Ty, by_ref: Option<bool>) {
        // Structural patterns look through references.
        let mut expected = self.shallow_normalized(expected);
        let mut by_ref = by_ref;
        if !matches!(
            pat.kind,
            PatKind::Ident { .. } | PatKind::Wild | PatKind::Ref { .. } | PatKind::Rest
        ) {
            while let Ty::Ref(m, inner) = expected {
                by_ref = Some(by_ref.map_or(m, |b| b && m));
                expected = self.shallow_normalized(&inner);
            }
        }
        match &pat.kind {
            PatKind::Wild | PatKind::Rest | PatKind::MacroCall(_) => {}
            PatKind::Ident {
                name,
                sub,
                by_ref: explicit_ref,
                mutability,
            } => {
                if let Some(def) = self.t.named(name)
                    && matches!(self.t.res.def(def).kind, DefKind::Local | DefKind::Param)
                {
                    // `ref x` and `ref mut x` borrow what they match, as in
                    // Rust; otherwise the default binding mode decides.
                    let ty = if *explicit_ref {
                        Ty::Ref(
                            *mutability == ast::Mutability::Mut,
                            Box::new(expected.clone()),
                        )
                    } else {
                        match by_ref {
                            Some(m) => Ty::Ref(m, Box::new(expected.clone())),
                            None => expected.clone(),
                        }
                    };
                    self.locals.insert(def, ty);
                }
                if let Some(s) = sub {
                    self.pat(s, &expected, by_ref);
                }
            }
            PatKind::Ref { pat, .. } => {
                let inner = match expected {
                    Ty::Ref(_, t) => *t,
                    _ => Ty::Unknown,
                };
                self.pat(pat, &inner, None);
            }
            PatKind::Paren(p) => self.pat(p, &expected, by_ref),
            PatKind::Or(ps) => {
                for p in ps {
                    self.pat(p, &expected, by_ref);
                }
            }
            PatKind::Tuple(ps) => {
                let tys = match &expected {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => Vec::new(),
                };
                self.sequence(ps, &tys, by_ref);
            }
            PatKind::Slice(ps) => {
                let elem = match &expected {
                    Ty::Array(t, _) | Ty::Slice(t) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                for p in ps {
                    // `rest @ ..` on a slice: the elements between, as a slice.
                    let rest = matches!(&p.kind, PatKind::Ident { sub: Some(s), .. } if matches!(s.kind, PatKind::Rest));
                    if rest && matches!(expected, Ty::Slice(_)) {
                        self.pat(p, &Ty::Slice(Box::new(elem.clone())), by_ref);
                    } else {
                        self.pat(p, &elem, by_ref);
                    }
                }
            }
            PatKind::TupleStruct { path, elems } => {
                let def = self.t.path_def(path);
                let tys = match def.and_then(|d| self.t.signature(d).map(|s| (d, s))) {
                    Some((d, (params, ..))) => {
                        let map = self
                            .instantiate_owner(d, Some(&expected))
                            .map(|(_, m)| m)
                            .unwrap_or_default();
                        params.iter().map(|p| p.subst(&map)).collect()
                    }
                    None => Vec::new(),
                };
                self.sequence(elems, &tys, by_ref);
            }
            PatKind::Struct { path, fields, .. } => {
                let owner = self.t.path_def(path);
                let map = owner
                    .and_then(|d| self.instantiate_owner(d, Some(&expected)))
                    .map(|(_, m)| m)
                    .unwrap_or_default();
                for f in fields {
                    let ty = owner
                        .and_then(|d| self.t.field(d, &f.name.name))
                        .map_or(Ty::Unknown, |(_, t)| t.subst(&map));
                    match &f.pat {
                        Some(p) => self.pat(p, &ty, by_ref),
                        None => {
                            // Shorthand `Point { x }` binds `x`.
                            if let Some(def) = self
                                .t
                                .shorthands
                                .get(&f.name.span.start)
                                .filter(|d| self.t.res.def(**d).name_span == f.name.span)
                                .map(|d| d.0 as usize)
                            {
                                let ty = match by_ref {
                                    Some(m) => Ty::Ref(m, Box::new(ty)),
                                    None => ty,
                                };
                                self.locals.insert(DefId(def as u32), ty);
                            }
                        }
                    }
                }
            }
            PatKind::Lit(e) => {
                let t = self.expr(e);
                let t = self.shallow(&t).strip_refs().clone();
                let e2 = expected.strip_refs().clone();
                self.unify(&t, &e2);
            }
            PatKind::Range { start, end, .. } => {
                for part in [start, end].into_iter().flatten() {
                    let t = self.expr(part);
                    self.unify(&t, &expected);
                }
            }
            PatKind::Path(path) => {
                if let Some(d) = self.t.path_def(path) {
                    self.instantiate_owner(d, Some(&expected));
                }
            }
        }
    }
}

impl FnCx<'_, '_> {
    /// The type's outer layer, with an associated type normalized
    /// (`Some(&(i, c))` against `peek()`'s `Option<&I::Item>`).
    fn shallow_normalized(&self, ty: &Ty) -> Ty {
        match self.shallow(ty) {
            t @ Ty::Assoc(..) => self.deep(&t),
            t => t,
        }
    }
}
