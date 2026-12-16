//! Patterns: testing a value against one, and binding its variables.
//!
//! Pattern matching. A pattern is lowered in two passes: [`Builder::test`]
//! emits the checks (branching to a failure block when one fails), then
//! [`Builder::bind_pat`] assigns the variables once the whole pattern has
//! matched. Arms are tried in order.

use super::*;

impl Builder<'_> {
    /// The definition a bare name in a pattern refers to when it isn't a new
    /// variable: a unit variant, unit struct or constant.
    pub(super) fn pattern_name_def(&self, name: &ast::Ident) -> Option<DefId> {
        if def_named(self.res, name).is_some() {
            return None;
        }
        let def = self.res.def_at(name.span.start)?;
        matches!(
            self.res.def(def).kind,
            DefKind::Variant | DefKind::Struct | DefKind::Const
        )
        .then_some(def)
    }

    /// The struct or variant fields a pattern refers to, and the place they
    /// live in (downcast for variants). Checks the discriminant for variants.
    pub(super) fn enter(
        &mut self,
        def: DefId,
        place: &Place,
        ty: &Ty,
        fail: BasicBlock,
    ) -> Result<(Place, Vec<(String, Ty)>)> {
        let fields = self
            .adts
            .fields_in(def, type_args(ty))
            .ok_or("matches a type it can't lay out")?;
        let Some(&(owner, index)) = self.adts.variants.get(&def) else {
            return Ok((place.clone(), fields));
        };
        // An enum's only variant needs no look: the pattern reads only what
        // it names of it (as a closure captures it).
        if self.adts.enums.get(&owner).is_none_or(|v| v.len() > 1) {
            let d = self.rvalue_temp(Ty::Int(IntTy::U32), Rvalue::Discriminant(place.clone()));
            let next = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: d,
                targets: vec![(index as u128, next)],
                otherwise: fail,
            });
            self.current = next;
        }
        let mut inner = place.clone();
        inner.projection.push(Projection::Downcast(def));
        Ok((inner, fields))
    }

    /// Element patterns with their field names; `..` skips the middle.
    pub(super) fn sequence<'p>(
        pats: &'p [ast::Pat],
        fields: &[(String, Ty)],
    ) -> Result<Vec<(&'p ast::Pat, String, Ty)>> {
        Ok(Self::positions(pats, fields.len() as u64)?
            .into_iter()
            .map(|(p, j)| {
                let (name, ty) = &fields[j as usize];
                (p, name.clone(), ty.clone())
            })
            .collect())
    }

    /// Which of `len` fields each pattern of a sequence (`(a, .., z)`,
    /// `[a, .., z]`) matches: those after a `..` count from the end.
    fn positions(pats: &[ast::Pat], len: u64) -> Result<Vec<(&ast::Pat, u64)>> {
        let rest = pats.iter().position(|p| matches!(p.kind, PatKind::Rest));
        let mut out = Vec::new();
        for (i, p) in pats.iter().enumerate() {
            if matches!(p.kind, PatKind::Rest) {
                continue;
            }
            let j = match rest {
                Some(r) if i > r => len.checked_sub((pats.len() - i) as u64),
                _ => Some(i as u64),
            };
            let j = j
                .filter(|j| *j < len)
                .ok_or("uses a pattern with the wrong number of fields")?;
            out.push((p, j));
        }
        Ok(out)
    }

    /// `[a, .., z]` on an array of type `ty`: each pattern with its element
    /// (the field named by its index), without listing the others.
    pub(super) fn array_sequence<'p>(
        pats: &'p [ast::Pat],
        ty: &Ty,
    ) -> Result<Vec<(&'p ast::Pat, String, Ty)>> {
        let Ty::Array(elem, n) = ty else {
            return Err("matches an array pattern against something else".to_owned());
        };
        Ok(Self::positions(pats, Self::array_len(*n)?)?
            .into_iter()
            .map(|(p, j)| (p, j.to_string(), (**elem).clone()))
            .collect())
    }

    pub(super) fn tuple_fields(ty: &Ty) -> Vec<(String, Ty)> {
        match ty {
            Ty::Tuple(ts) => ts
                .iter()
                .enumerate()
                .map(|(i, t)| (i.to_string(), t.clone()))
                .collect(),
            Ty::Array(t, n) => (0..*n).map(|i| (i.to_string(), (**t).clone())).collect(),
            _ => Vec::new(),
        }
    }

    /// Jumps to `fail` unless the value in `place` matches.
    pub(super) fn test(
        &mut self,
        pat: &ast::Pat,
        place: Place,
        ty: Ty,
        fail: BasicBlock,
    ) -> Result<()> {
        // `"text"` against a `&str` (through any references): the same text.
        if let PatKind::Lit(e) = &pat.kind
            && let ExprKind::Lit(lit) = &e.kind
            && lit.kind == LitKind::Str
        {
            let (mut place, mut ty) = (place, ty);
            // Already looked through (by an `|` pattern): back to the `&str`.
            if matches!(ty, Ty::Str) && place.projection.last() == Some(&Projection::Deref) {
                place.projection.pop();
                ty = Ty::Ref(false, Box::new(Ty::Str));
            }
            while let Ty::Ref(_, inner) = ty.clone()
                && matches!(*inner, Ty::Ref(..))
            {
                place.projection.push(Projection::Deref);
                ty = *inner;
            }
            let _ = &ty;
            let text = self.expr(e)?;
            let t = self.temp(Ty::Ref(false, Box::new(Ty::Str)));
            self.assign(Place::local(t), Rvalue::Use(text));
            let same = self.str_call("eq_str", place, Place::local(t), Ty::Bool)?;
            let next = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: same,
                targets: vec![(0, fail)],
                otherwise: next,
            });
            self.current = next;
            return Ok(());
        }
        let (place, ty) = Self::auto_deref(pat, place, ty);
        match &pat.kind {
            PatKind::Wild | PatKind::Rest => Ok(()),
            PatKind::Ident { name, sub, .. } => {
                if let Some(def) = self.pattern_name_def(name) {
                    return self.test_path_def(def, place, ty, fail);
                }
                match sub {
                    Some(sub) => self.test(sub, place, ty, fail),
                    None => Ok(()),
                }
            }
            PatKind::Paren(p) => self.test(p, place, ty, fail),
            PatKind::Ref { pat, .. } => {
                let inner = match ty {
                    Ty::Ref(_, t) => *t,
                    _ => return Err("uses a `&` pattern on a value".to_owned()),
                };
                let mut p = place;
                p.projection.push(Projection::Deref);
                self.test(pat, p, inner, fail)
            }
            PatKind::Lit(e) => {
                let v = self.expr(e)?;
                self.test_compare(BinaryOp::Eq, place, v, fail)
            }
            PatKind::Range {
                start,
                end,
                inclusive,
            } => {
                if let Some(start) = start {
                    let v = self.expr(start)?;
                    self.test_compare(BinaryOp::Ge, place.clone(), v, fail)?;
                }
                if let Some(end) = end {
                    let v = self.expr(end)?;
                    let op = if *inclusive {
                        BinaryOp::Le
                    } else {
                        BinaryOp::Lt
                    };
                    self.test_compare(op, place, v, fail)?;
                }
                Ok(())
            }
            PatKind::Path(path) => {
                let def = self
                    .path_def(path)
                    .ok_or("matches a name that isn't defined in this file")?;
                self.test_path_def(def, place, ty, fail)
            }
            PatKind::TupleStruct { path, elems } => {
                let def = self
                    .path_def(path)
                    .ok_or("matches a variant that isn't defined in this file")?;
                let (inner, fields) = self.enter(def, &place, &ty, fail)?;
                for (p, name, fty) in Self::sequence(elems, &fields)? {
                    self.test(p, Self::field_place(&inner, &name, fty.clone()), fty, fail)?;
                }
                Ok(())
            }
            PatKind::Struct { path, fields, .. } => {
                let def = self
                    .path_def(path)
                    .ok_or("matches a struct that isn't defined in this file")?;
                let (inner, decl) = self.enter(def, &place, &ty, fail)?;
                for f in fields {
                    let Some(p) = &f.pat else { continue };
                    let fty = decl
                        .iter()
                        .find(|(n, _)| *n == f.name.name)
                        .map(|(_, t)| t.clone())
                        .ok_or("matches an unknown field")?;
                    self.test(
                        p,
                        Self::field_place(&inner, &f.name.name, fty.clone()),
                        fty,
                        fail,
                    )?;
                }
                Ok(())
            }
            PatKind::Tuple(ps) => {
                let fields = Self::tuple_fields(&ty);
                for (p, name, fty) in Self::sequence(ps, &fields)? {
                    self.test(p, Self::field_place(&place, &name, fty.clone()), fty, fail)?;
                }
                Ok(())
            }
            PatKind::Or(alts) => {
                let matched = self.new_block();
                for (i, alt) in alts.iter().enumerate() {
                    let next = if i + 1 == alts.len() {
                        fail
                    } else {
                        self.new_block()
                    };
                    self.test(alt, place.clone(), ty.clone(), next)?;
                    self.goto(matched);
                    self.current = next;
                }
                self.current = matched;
                Ok(())
            }
            // `[a, b, ..]` on an array: by position, as a tuple.
            PatKind::Slice(ps) if matches!(ty, Ty::Array(..)) => {
                if ps.iter().any(Self::is_rest_binding) {
                    return Err("binds the middle of an array (`rest @ ..`)".to_owned());
                }
                for (p, name, fty) in Self::array_sequence(ps, &ty)? {
                    self.test(p, Self::field_place(&place, &name, fty.clone()), fty, fail)?;
                }
                Ok(())
            }
            // `[a, .., z]` on a slice: its length, then the elements.
            PatKind::Slice(ps) if matches!(ty, Ty::Slice(_)) => {
                let Ty::Slice(elem) = ty.clone() else {
                    unreachable!()
                };
                let fat = Self::fat_place(&place)?;
                let usize_ty = Ty::Int(IntTy::Usize);
                let len = Operand::Copy(Self::field_place(&fat, "len", usize_ty.clone()));
                let rest = ps
                    .iter()
                    .any(|p| matches!(p.kind, PatKind::Rest) || Self::is_rest_binding(p));
                let fixed = ps.len() - usize::from(rest);
                let op = if rest { BinaryOp::Ge } else { BinaryOp::Eq };
                let ok = self.rvalue_temp(
                    Ty::Bool,
                    Rvalue::Binary(op, len, Self::int_const(usize_ty, fixed as u128)),
                );
                let next = self.new_block();
                self.terminate(Terminator::SwitchInt {
                    discr: ok,
                    targets: vec![(0, fail)],
                    otherwise: next,
                });
                self.current = next;
                let (elems, _) = self.slice_pattern_places(ps, &fat, &elem)?;
                for (p, place) in elems {
                    self.test(p, place, (*elem).clone(), fail)?;
                }
                Ok(())
            }
            PatKind::Slice(_) => Err("uses a slice pattern".to_owned()),
            PatKind::MacroCall(_) => Err("uses a macro in a pattern".to_owned()),
        }
    }

    /// A unit variant, unit struct or constant used as a pattern.
    pub(super) fn test_path_def(
        &mut self,
        def: DefId,
        mut place: Place,
        mut ty: Ty,
        fail: BasicBlock,
    ) -> Result<()> {
        // A bare name (`None`) skipped auto-deref, which only structural
        // patterns get; a unit variant or constant still matches through
        // references.
        while let Ty::Ref(_, inner) = ty {
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        match self.res.def(def).kind {
            DefKind::Variant | DefKind::Struct => self.enter(def, &place, &ty, fail).map(|_| ()),
            DefKind::Const | DefKind::AssocConst => {
                let path_value = *self
                    .consts
                    .get(&def)
                    .ok_or("matches a constant without a value")?;
                let v = self.expr(path_value)?;
                self.test_compare(BinaryOp::Eq, place, v, fail)
            }
            _ => Err(format!("matches `{}`", self.res.def(def).name)),
        }
    }

    /// Continues only when `place op value` holds.
    pub(super) fn test_compare(
        &mut self,
        op: BinaryOp,
        place: Place,
        value: Operand,
        fail: BasicBlock,
    ) -> Result<()> {
        let c = self.rvalue_temp(Ty::Bool, Rvalue::Binary(op, Operand::Copy(place), value));
        let next = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: c,
            targets: vec![(0, fail)],
            otherwise: next,
        });
        self.current = next;
        Ok(())
    }

    /// Assigns the pattern's variables (after [`Builder::test`] succeeded).
    pub(super) fn bind_pat(&mut self, pat: &ast::Pat, place: Place, ty: Ty) -> Result<()> {
        let (place, ty) = Self::auto_deref(pat, place, ty);
        match &pat.kind {
            PatKind::Ident { name, sub, .. } => {
                if self.pattern_name_def(name).is_some() {
                    return Ok(());
                }
                // In a later alternative of an `|` pattern, the name refers
                // to the first alternative's variable.
                let def = def_named(self.res, name)
                    .or_else(|| {
                        self.or_rebind
                            .then(|| self.res.def_at(name.span.start))
                            .flatten()
                    })
                    .ok_or("has an unresolved variable")?;
                self.bind_def(def, name.name.clone(), place.clone(), &ty)?;
                match sub {
                    Some(sub) => self.bind_pat(sub, place, ty),
                    None => Ok(()),
                }
            }
            PatKind::Paren(p) => self.bind_pat(p, place, ty),
            PatKind::Ref { pat, .. } => {
                let Ty::Ref(_, inner) = ty else {
                    return Err("uses a `&` pattern on a value".to_owned());
                };
                let mut p = place;
                p.projection.push(Projection::Deref);
                self.bind_pat(pat, p, *inner)
            }
            PatKind::TupleStruct { path, elems } => {
                let def = self.path_def(path).ok_or("matches an unknown variant")?;
                let (inner, fields) = self.downcast_place(def, &place, &ty)?;
                for (p, name, fty) in Self::sequence(elems, &fields)? {
                    self.bind_pat(p, Self::field_place(&inner, &name, fty.clone()), fty)?;
                }
                Ok(())
            }
            PatKind::Struct { path, fields, .. } => {
                let def = self.path_def(path).ok_or("matches an unknown struct")?;
                let (inner, decl) = self.downcast_place(def, &place, &ty)?;
                for f in fields {
                    let fty = decl
                        .iter()
                        .find(|(n, _)| *n == f.name.name)
                        .map(|(_, t)| t.clone())
                        .ok_or("matches an unknown field")?;
                    let fplace = Self::field_place(&inner, &f.name.name, fty.clone());
                    match &f.pat {
                        Some(p) => self.bind_pat(p, fplace, fty)?,
                        None => {
                            // Shorthand `Point { x }` binds `x`.
                            let def = self
                                .res
                                .defs
                                .iter()
                                .position(|d| d.shorthand && d.name_span == f.name.span)
                                .map(|i| DefId(i as u32))
                                .ok_or("has an unresolved shorthand field")?;
                            self.bind_def(def, f.name.name.clone(), fplace, &fty)?;
                        }
                    }
                }
                Ok(())
            }
            PatKind::Tuple(ps) => {
                let fields = Self::tuple_fields(&ty);
                for (p, name, fty) in Self::sequence(ps, &fields)? {
                    self.bind_pat(p, Self::field_place(&place, &name, fty.clone()), fty)?;
                }
                Ok(())
            }
            PatKind::Slice(ps) if matches!(ty, Ty::Array(..)) => {
                if ps.iter().any(Self::is_rest_binding) {
                    return Err("binds the middle of an array (`rest @ ..`)".to_owned());
                }
                for (p, name, fty) in Self::array_sequence(ps, &ty)? {
                    self.bind_pat(p, Self::field_place(&place, &name, fty.clone()), fty)?;
                }
                Ok(())
            }
            PatKind::Slice(ps) if matches!(ty, Ty::Slice(_)) => {
                let Ty::Slice(elem) = ty.clone() else {
                    unreachable!()
                };
                let fat = Self::fat_place(&place)?;
                let (elems, rest) = self.slice_pattern_places(ps, &fat, &elem)?;
                for (p, place) in elems {
                    self.bind_pat(p, place, (*elem).clone())?;
                }
                if let Some((p, place)) = rest {
                    self.bind_pat(p, place, Ty::Ref(false, Box::new(Ty::Slice(elem))))?;
                }
                Ok(())
            }
            // `A(x) | B(x)`: the alternatives are tested again, in order,
            // and the first that matches binds the variables (the whole
            // pattern has matched, so the last one needn't be tested).
            PatKind::Or(alts) => {
                if !alts.iter().any(|a| self.binds_variables(a)) {
                    return Ok(());
                }
                let done = self.new_block();
                for (i, alt) in alts.iter().enumerate() {
                    let next = (i + 1 < alts.len()).then(|| self.new_block());
                    if let Some(next) = next {
                        self.test(alt, place.clone(), ty.clone(), next)?;
                    }
                    let rebind = self.or_rebind || i > 0;
                    let outer = std::mem::replace(&mut self.or_rebind, rebind);
                    let bound = self.bind_pat(alt, place.clone(), ty.clone());
                    self.or_rebind = outer;
                    bound?;
                    self.goto(done);
                    if let Some(next) = next {
                        self.current = next;
                    }
                }
                self.current = done;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Whether a pattern declares variables.
    pub(super) fn binds_variables(&self, pat: &ast::Pat) -> bool {
        match &pat.kind {
            PatKind::Ident { name, sub, .. } => {
                self.pattern_name_def(name).is_none()
                    || sub.as_ref().is_some_and(|s| self.binds_variables(s))
            }
            PatKind::Paren(p) | PatKind::Ref { pat: p, .. } => self.binds_variables(p),
            PatKind::TupleStruct { elems, .. } | PatKind::Tuple(elems) | PatKind::Slice(elems) => {
                elems.iter().any(|p| self.binds_variables(p))
            }
            PatKind::Struct { fields, .. } => fields
                .iter()
                .any(|f| f.pat.as_ref().is_none_or(|p| self.binds_variables(p))),
            PatKind::Or(alts) => alts.iter().any(|p| self.binds_variables(p)),
            _ => false,
        }
    }

    /// Declares the pattern variable `def` and fills it from `place`: a copy,
    /// or a reference when the variable binds by reference.
    pub(super) fn bind_def(
        &mut self,
        def: DefId,
        name: String,
        place: Place,
        place_ty: &Ty,
    ) -> Result<()> {
        let ty = self.binding_ty(def)?;
        let _ = name;
        // For a match guard: a copy that leaves the value where it is, in a
        // variable that's never dropped (the arm binds it again, for real,
        // once the guard passes).
        let local = if self.or_rebind
            && let Some(&local) = self.vars.get(&def)
        {
            local
        } else if self.guard_bindings {
            let d = self.res.def(def);
            let local = self.new_local_unscoped(ty.clone(), Some(d.name.clone()));
            self.locals[local.index()].span = Some(d.name_span);
            local
        } else {
            self.new_var(ty.clone(), def)
        };
        self.vars.insert(def, local);
        let rvalue = match &ty {
            t if t == place_ty && self.guard_bindings => Rvalue::Duplicate(place),
            t if t == place_ty => Rvalue::Use(Operand::Copy(place)),
            Ty::Ref(m, inner) if inner.as_ref() == place_ty => Rvalue::Ref(*m, place),
            _ => return Err("binds a pattern variable of a type it can't handle".to_owned()),
        };
        self.assign_as(Place::local(local), rvalue, StatementKind::Binding);
        Ok(())
    }
}

impl Builder<'_> {
    /// The elements a slice pattern names, with their positions in a slice
    /// of `len` elements, and the place of the `rest @ ..` slice if any.
    #[allow(clippy::type_complexity)]
    pub(super) fn slice_pattern_places<'p>(
        &mut self,
        pats: &'p [ast::Pat],
        fat: &Place,
        elem: &Ty,
    ) -> Result<(Vec<(&'p ast::Pat, Place)>, Option<(&'p ast::Pat, Place)>)> {
        let usize_ty = Ty::Int(IntTy::Usize);
        let ptr = Operand::Copy(Self::field_place(fat, "ptr", usize_ty.clone()));
        let len = Operand::Copy(Self::field_place(fat, "len", usize_ty.clone()));
        let is_rest = |p: &ast::Pat| matches!(p.kind, PatKind::Rest) || Self::is_rest_binding(p);
        let rest = pats.iter().position(is_rest);
        let mut out = Vec::new();
        let mut rest_place = None;
        for (i, p) in pats.iter().enumerate() {
            if Some(i) == rest {
                if Self::is_rest_binding(p) {
                    let after = (pats.len() - i - 1) as u128;
                    let n = self.rvalue_temp(
                        usize_ty.clone(),
                        Rvalue::Binary(
                            BinaryOp::Sub,
                            len.clone(),
                            Self::int_const(usize_ty.clone(), after + i as u128),
                        ),
                    );
                    let first = self.intrinsic_call(
                        Intrinsic::ElementRef(elem.clone()),
                        vec![ptr.clone(), Self::int_const(usize_ty.clone(), i as u128)],
                        usize_ty.clone(),
                    );
                    let s = self.slice_value(first, n, elem.clone(), false);
                    let Operand::Copy(sp) = s else {
                        unreachable!("temps are places")
                    };
                    rest_place = Some((p, sp));
                }
                continue;
            }
            let at = match rest {
                Some(r) if i > r => self.rvalue_temp(
                    usize_ty.clone(),
                    Rvalue::Binary(
                        BinaryOp::Sub,
                        len.clone(),
                        Self::int_const(usize_ty.clone(), (pats.len() - i) as u128),
                    ),
                ),
                _ => Self::int_const(usize_ty.clone(), i as u128),
            };
            let r = self.intrinsic_call(
                Intrinsic::ElementRef(elem.clone()),
                vec![ptr.clone(), at],
                Ty::Ref(false, Box::new(elem.clone())),
            );
            let Operand::Copy(mut place) = r else {
                unreachable!("intrinsic results are places")
            };
            place.projection.push(Projection::Deref);
            out.push((p, place));
        }
        Ok((out, rest_place))
    }

    /// `x @ ..` in a slice pattern.
    pub(super) fn is_rest_binding(p: &ast::Pat) -> bool {
        matches!(&p.kind, PatKind::Ident { sub: Some(s), .. } if matches!(s.kind, PatKind::Rest))
    }
}
