//! Trait bounds: recording them, inferring impls, and checking calls against them.

use super::*;

impl<'a> Tables<'a> {
    /// Records a method's `where Self: Trait` bounds.
    pub(super) fn record_self_bounds(&mut self, def: DefId, generics: &ast::Generics) {
        for w in &generics.where_clause {
            // `where I::Item: Named` (or `<I as Iterator>::Item: Named`).
            if let ast::WherePredicate::Bound { ty, bounds, .. } = w
                && let Some((g, name, named)) = self.projection_of(ty)
            {
                let traits = self.bound_traits(bounds);
                self.pending_proj.push((g, name, named, traits));
                continue;
            }
            if let ast::WherePredicate::Bound { ty, bounds, .. } = w
                && let TyKind::Path(path) = &ty.kind
                && let [seg] = path.segments.as_slice()
                && seg.ident.name == "Self"
            {
                for b in bounds {
                    if let ast::GenericBound::Trait { path, .. } = b
                        && let Some(tr) = self.path_def(path)
                        && self.res.def(tr).kind == DefKind::Trait
                    {
                        self.self_bounds.entry(def).or_default().push(tr);
                        // `Iterator<Item = (A, B)>`: what it fixes.
                        if let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
                            path.segments.last().and_then(|s| s.args.as_ref())
                        {
                            for a in args {
                                if let ast::GenericArg::Binding { name, ty } = a
                                    && let Some(decl) = self.assoc_in(tr, &name.name)
                                {
                                    self.self_assoc
                                        .entry(def)
                                        .or_default()
                                        .push((decl, ty.clone()));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Records the bounds of generic parameters (inline, and in `where`):
    /// traits, `Fn(..) -> ..`, and associated types they fix.
    /// `I::Item` or `<I as Iterator>::Item` for a generic parameter `I`:
    /// the parameter, the associated type's name, and the trait if named.
    fn projection_of(&self, ty: &ast::Ty) -> Option<(DefId, String, Option<DefId>)> {
        let param = |path: &ast::Path| {
            let [seg] = path.segments.as_slice() else {
                return None;
            };
            let g = self.res.use_at(seg.ident.span.start)?;
            (self.res.def(g).kind == DefKind::GenericParam).then_some(g)
        };
        match &ty.kind {
            TyKind::Path(path) => {
                let [first, second] = path.segments.as_slice() else {
                    return None;
                };
                let g = self.res.use_at(first.ident.span.start)?;
                (self.res.def(g).kind == DefKind::GenericParam)
                    .then(|| (g, second.ident.name.clone(), None))
            }
            TyKind::QualifiedPath {
                self_ty,
                trait_ref: Some(tr),
                rest,
            } if rest.len() == 1 => {
                let TyKind::Path(p) = &self_ty.kind else {
                    return None;
                };
                let tr = self.path_def(tr)?;
                Some((param(p)?, rest[0].ident.name.clone(), Some(tr)))
            }
            _ => None,
        }
    }

    pub(super) fn record_fn_bounds(&mut self, generics: &ast::Generics, method: Option<DefId>) {
        self.record_borrow_params(generics);
        let mut pairs: Vec<(DefId, &[ast::GenericBound])> = Vec::new();
        let mut own: Vec<DefId> = Vec::new();
        for p in &generics.params {
            if let ast::GenericParam::Type { name, bounds, .. } = p
                && let Some(def) = self.named(name)
            {
                pairs.push((def, bounds));
                own.push(def);
            }
        }
        for w in &generics.where_clause {
            if let ast::WherePredicate::Bound { ty, bounds, .. } = w
                && let TyKind::Path(path) = &ty.kind
                && let [seg] = path.segments.as_slice()
                && let Some(def) = self.res.use_at(seg.ident.span.start)
                && self.res.def(def).kind == DefKind::GenericParam
            {
                pairs.push((def, bounds));
            }
        }
        for (def, bounds) in pairs {
            for b in bounds {
                let ast::GenericBound::Trait { path, .. } = b else {
                    continue;
                };
                if let Some(tr) = self.path_def(path)
                    && self.res.def(tr).kind == DefKind::Trait
                {
                    let list = self.trait_bounds.entry(def).or_default();
                    if !list.contains(&tr) {
                        list.push(tr);
                    }
                    match method {
                        Some(m) if !own.contains(&def) => {
                            self.method_where.entry((def, tr)).or_default().push(m);
                        }
                        _ => {
                            self.own_bounds.insert((def, tr));
                        }
                    }
                    // `Iterator<Item = u32>`, and `Sum<A>`'s `A`.
                    if let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
                        path.segments.last().and_then(|s| s.args.as_ref())
                    {
                        let types: Vec<ast::Ty> = args
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => Some(t.clone()),
                                _ => None,
                            })
                            .collect();
                        if !types.is_empty() {
                            self.bound_args.insert((def, tr), types);
                        }
                        for a in args {
                            if let ast::GenericArg::Binding { name, ty } = a {
                                match self.assoc_in(tr, &name.name) {
                                    Some(decl) => {
                                        self.assoc_bounds.insert((def, decl), ty.clone());
                                    }
                                    None => self.assoc_bounds_super.entry(def).or_default().push((
                                        tr,
                                        name.name.clone(),
                                        ty.clone(),
                                    )),
                                }
                            }
                        }
                    }
                }
                let Some(last) = path.segments.last() else {
                    continue;
                };
                if last.ident.name == "Copy" {
                    self.copy_params.insert(def);
                }
                // Which functions' calls need it: all of them, or the
                // methods whose `where` says it (`fn repeat(..) where T:
                // Copy` in `impl<T> Vec<T>`).
                if let name @ ("Copy" | "Clone") = last.ident.name.as_str() {
                    let entry = self
                        .copy_clone_bounds
                        .entry((def, name == "Copy"))
                        .or_insert_with(|| Some(Vec::new()));
                    match method {
                        Some(m) if !own.contains(&def) => {
                            if let Some(ms) = entry {
                                ms.push(m);
                            }
                        }
                        _ => *entry = None,
                    }
                }
                if let (
                    "Fn" | "FnMut" | "FnOnce",
                    Some(ast::GenericArgs::Parenthesized { inputs, output, .. }),
                ) = (last.ident.name.as_str(), &last.args)
                {
                    self.fn_bounds
                        .insert(def, (inputs.clone(), output.as_deref().cloned()));
                    if last.ident.name == "FnOnce" {
                        self.fn_once_params.insert(def);
                    }
                    if last.ident.name == "FnMut" {
                        self.fn_mut_params.insert(def);
                    }
                }
            }
        }
    }

    pub(super) fn normalize_bounds(&self, ty: &Ty) -> Ty {
        let n = |t: &Ty| self.normalize_bounds(t);
        match ty {
            Ty::Assoc(t, written) => {
                let mut decl = written;
                while let Some(root) = self.assoc_root.get(decl)
                    && root != decl
                {
                    decl = root;
                }
                if let Ty::Param(p) = **t
                    && let Some(bound) = self
                        .assoc_bounds
                        .get(&(p, *written))
                        .or_else(|| self.assoc_bounds.get(&(p, *decl)))
                        .or_else(|| {
                            self.assoc_bounds_super
                                .get(&p)?
                                .iter()
                                .find(|(tr, name, _)| {
                                    self.assoc_in(*tr, name)
                                        .is_some_and(|d| d == *written || d == *decl)
                                })
                                .map(|(_, _, ty)| ty)
                        })
                {
                    let mut lowered = self.lower(bound, &Ty::Unknown, &self.all_generics);
                    // `Item = Self` on a trait's method (`fn concat<I:
                    // IntoIterator<Item = Self>>`): `Self` is the trait, as a
                    // parameter, which each instance gives a type.
                    if !lowered.is_known()
                        && let Some(tr) = self.trait_of_method_param(p)
                    {
                        lowered = self.lower(bound, &Ty::Param(tr), &self.all_generics);
                    }
                    return self.normalize(&lowered);
                }
                let inner = n(t);
                // `I::IntoIter::Item`, where the trait says `type IntoIter:
                // Iterator<Item = Self::Item>`: `I::Item`.
                if let Ty::Assoc(base, outer) = &inner
                    && let Some(fixed) = self.assoc_type_fixed.get(&(*outer, *decl))
                {
                    let lowered = self.lower(fixed, base, &self.all_generics);
                    return self.normalize(&lowered);
                }
                Ty::Assoc(Box::new(inner), *decl)
            }
            Ty::Adt(d, args) => Ty::Adt(*d, args.iter().map(n).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(n).collect()),
            Ty::Ref(m, t) => Ty::Ref(*m, Box::new(n(t))),
            Ty::Box(t) => Ty::Box(Box::new(n(t))),
            Ty::Array(t, len) => Ty::Array(Box::new(n(t)), *len),
            Ty::Slice(t) => Ty::Slice(Box::new(n(t))),
            Ty::Range(t) => Ty::Range(Box::new(n(t))),
            t => t.clone(),
        }
    }

    /// The trait whose method declares generic parameter `p`, if one does.
    fn trait_of_method_param(&self, p: DefId) -> Option<DefId> {
        let at = self.res.def(p).name_span;
        self.res
            .defs
            .iter()
            .find(|d| {
                d.kind == DefKind::Method
                    && d.decl.start <= at.start
                    && at.end <= d.decl.end
                    && d.parent
                        .is_some_and(|t| self.res.def(t).kind == DefKind::Trait)
            })
            .and_then(|d| d.parent)
    }

    /// The associated type `name` of trait `tr`: its own, or a
    /// supertrait's (`DerefMut<Target = N>` fixes `Deref`'s `Target`).
    pub(super) fn assoc_in(&self, tr: DefId, name: &str) -> Option<DefId> {
        self.trait_assoc(tr, name).or_else(|| {
            self.all_supertraits(tr)
                .into_iter()
                .find_map(|s| self.trait_assoc(s, name))
        })
    }

    /// The associated type `name` that trait `tr` declares.
    pub(super) fn trait_assoc(&self, tr: DefId, name: &str) -> Option<DefId> {
        self.res
            .defs
            .iter()
            .position(|d| d.kind == DefKind::AssocType && d.parent == Some(tr) && d.name == name)
            .map(|i| DefId(i as u32))
    }
}

impl<'t, 'a> FnCx<'t, 'a> {
    /// `ty` as the primitive type its bounds are checked for: a number,
    /// `bool`, `char` or `str` (behind references too), with an integer
    /// (float) literal not yet settled as `i32` (`f64`).
    fn primitive_for_bounds(&self, ty: &Ty) -> Option<Ty> {
        match self.deep(ty) {
            t @ (Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char) => Some(t),
            Ty::Infer(v) => match self.vars[v as usize].0 {
                VarKind::Int => Some(Ty::Int(IntTy::I32)),
                VarKind::Float => Some(Ty::Float(FloatTy::F64)),
                VarKind::General => None,
            },
            Ty::Ref(m, inner) => match self.deep(&inner) {
                Ty::Str => Some(Ty::Ref(m, Box::new(Ty::Str))),
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char => Some(Ty::Ref(m, inner)),
                _ => None,
            },
            _ => None,
        }
    }

    /// What `*x` gives through `Deref` for an `x` of type `ty` (a type, not
    /// a reference): its `Target`, if it implements `Deref`.
    pub(super) fn deref_target(&self, ty: &Ty) -> Option<Ty> {
        let deref = self.t.res.lang(LangItem::Deref)?;
        let ty = self.deep(ty);
        if !matches!(ty, Ty::Adt(..) | Ty::Param(_)) {
            return None;
        }
        if !self.implements(&ty, deref, 0) {
            return None;
        }
        let decl = self.t.trait_assoc(deref, "Target")?;
        let target = self.t.normalize(&Ty::Assoc(Box::new(ty), decl));
        (!matches!(target, Ty::Assoc(..))).then_some(target)
    }

    /// For `x.clone()` on a type that can't be cloned but dereferences
    /// (through `Deref`, once or more) to one that can: the types
    /// dereferenced, the target last, and the target.
    pub(super) fn clone_through_deref(&self, base: &Ty) -> Option<(Vec<Ty>, Ty)> {
        let mut cur = self.deep(base);
        if !matches!(cur, Ty::Adt(..)) || self.cloneable(&cur) {
            return None;
        }
        let mut steps = Vec::new();
        for _ in 0..4 {
            let next = self.deep(&self.deref_target(&cur)?);
            steps.push(cur);
            if self.cloneable(&next) {
                steps.push(next.clone());
                return Some((steps, next));
            }
            cur = next;
        }
        None
    }

    /// A method `name` on what `base` dereferences to through `Deref`
    /// (once or more): the method, the types dereferenced, and the type it's
    /// on.
    /// The slice or array a type dereferences to through `Deref` (`[T]`
    /// for a `Cow<[T]>`), with the types on the way, when no type on the
    /// way has the method `name` (a `RefMut<Vec<T>>`'s `push` is `Vec`'s).
    pub(super) fn slice_through_deref(&self, base: &Ty, name: &str) -> Option<(Vec<Ty>, Ty)> {
        let mut steps = Vec::new();
        let mut cur = self.deep(base);
        for _ in 0..4 {
            let next = self.deep(&self.deref_target(&cur)?);
            steps.push(cur);
            match next {
                Ty::Slice(_) | Ty::Array(..) => return Some((steps, next)),
                Ty::Adt(d, _)
                    if self.t.method(d, name).is_none()
                        && self.blanket_method(&next, name).is_none() =>
                {
                    cur = next
                }
                _ => return None,
            }
        }
        None
    }

    pub(super) fn method_through_deref(
        &self,
        base: &Ty,
        name: &str,
    ) -> Option<(DefId, Vec<Ty>, Ty)> {
        let mut steps = Vec::new();
        let mut cur = self.deep(base);
        for _ in 0..4 {
            let next = self.deref_target(&cur)?;
            steps.push(cur);
            let next = self.deep(&next);
            let found = match &next {
                Ty::Adt(d, _) => self.t.method(*d, name),
                Ty::Dyn(tr, _, _) => self.t.method(*tr, name),
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str => {
                    self.t.primitive(&next).and_then(|p| self.t.method(p, name))
                }
                _ => None,
            }
            .or_else(|| self.blanket_method(&next, name));
            if let Some(m) = found {
                return Some((m, steps, next));
            }
            cur = next;
        }
        None
    }

    /// `Cfg::default` where `Cfg` has no `default` of its own: the trait
    /// function a blanket impl gives it (`impl<T> Default for T`), if the
    /// type has the trait, with the type as `Self`.
    pub(super) fn blanket_assoc_fn(&mut self, p: &ast::Path) -> Option<(DefId, Ty)> {
        // `<Pair<i32>>::default()`: the type written before the path.
        if let (Some(q), [name]) = (&p.qself, p.segments.as_slice())
            && self.t.res.use_at(name.ident.span.start).is_none()
        {
            let self_ty = self.lower(q);
            if let Ty::Adt(..) = self_ty {
                let blanket = self.t.trait_impls.iter().find_map(|imp| {
                    let Ty::Param(g) = &imp.self_ty else {
                        return None;
                    };
                    if !imp.generics.contains(g) {
                        return None;
                    }
                    let m = self.t.method(imp.trait_, &name.ident.name)?;
                    Some((imp.trait_, m))
                });
                if let Some((tr, m)) = blanket
                    && self.implements(&self_ty, tr, 0)
                {
                    return Some((m, self_ty));
                }
            }
            return None;
        }
        let [.., ty_seg, name] = p.segments.as_slice() else {
            return None;
        };
        if self.t.res.use_at(name.ident.span.start).is_some() {
            return None;
        }
        let owner = self.t.res.use_at(ty_seg.ident.span.start)?;
        let self_ty = match self.t.res.def(owner).kind {
            DefKind::Struct | DefKind::Enum => {
                // `Pair::<i32>::default()`: the arguments written, the rest
                // to infer.
                let written: Vec<Ty> = match &ty_seg.args {
                    Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                        .iter()
                        .filter_map(|a| match a {
                            ast::GenericArg::Type(t) => Some(self.lower(t)),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let n = self.t.adt_generics.get(&owner).map_or(0, Vec::len);
                let args = (0..n)
                    .map(|i| {
                        written
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| self.fresh(VarKind::General))
                    })
                    .collect();
                Ty::Adt(owner, args)
            }
            DefKind::Primitive => {
                let name = self.t.res.def(owner).name.as_str();
                match name {
                    "f32" => Ty::Float(FloatTy::F32),
                    "f64" => Ty::Float(FloatTy::F64),
                    "bool" => Ty::Bool,
                    "char" => Ty::Char,
                    n => Ty::Int(IntTy::from_name(n)?),
                }
            }
            _ => return None,
        };
        let blanket = self.t.trait_impls.iter().find_map(|imp| {
            let Ty::Param(g) = &imp.self_ty else {
                return None;
            };
            if !imp.generics.contains(g) {
                return None;
            }
            let m = self.t.method(imp.trait_, &name.ident.name)?;
            Some((imp.trait_, m))
        });
        if let Some((tr, m)) = blanket
            && self.implements(&self_ty, tr, 0)
        {
            return Some((m, self_ty));
        }
        // `Sq::name(&sq)` for a default method of a trait `Sq` implements
        // (`<Sq as Shape>::name`).
        let m = self.t.trait_impls.iter().find_map(|imp| {
            let same = match (&imp.self_ty, &self_ty) {
                (Ty::Adt(a, _), Ty::Adt(b, _)) => a == b,
                (a, b) => a == b,
            };
            if !same || imp.negative {
                return None;
            }
            self.t.method(imp.trait_, &name.ident.name)
        })?;
        Some((m, self_ty))
    }

    /// Whether `ty` has a default: numbers, `bool`, `char`, `()`, tuples of
    /// them, types that derive `Default` or implement it, and generic types
    /// bounded by it.
    pub(super) fn defaultable(&self, ty: &Ty) -> bool {
        let default = self.t.res.lang(LangItem::Default);
        match self.deep(ty) {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit => true,
            Ty::Infer(_) | Ty::Unknown | Ty::Never => true,
            Ty::Tuple(ts) => ts.iter().all(|t| self.defaultable(t)),
            Ty::Adt(d, _) => {
                self.t.res.default_types.contains(&d)
                    || self
                        .t
                        .res
                        .impls
                        .iter()
                        .any(|i| i.self_ty == Some(d) && i.trait_.is_some() && i.trait_ == default)
            }
            t @ (Ty::Param(_) | Ty::Assoc(..)) => {
                default.is_some_and(|d| self.t.bounds_of(&t).contains(&d))
            }
            _ => false,
        }
    }

    /// The method `name` of a blanket impl (`impl<T: Display> Shout for
    /// T`) whose bounds `ty` meets.
    pub(super) fn blanket_method(&self, ty: &Ty, name: &str) -> Option<DefId> {
        if matches!(ty, Ty::Param(_) | Ty::Infer(_) | Ty::Unknown) {
            return None;
        }
        self.t.trait_impls.iter().find_map(|imp| {
            let Ty::Param(g) = &imp.self_ty else {
                return None;
            };
            // The impl's method, or the trait's default.
            let m = imp
                .methods
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, m)| *m)
                .or_else(|| self.t.method(imp.trait_, name))?;
            (imp.generics.contains(g) && self.meets_bounds(ty, *g, 0)).then_some(m)
        })
    }

    /// `xs.total()` with `impl Total for [i32]`, `a.first2()` with `impl
    /// First for [u8; 3]`, `x.twice()` with `impl Twice for i64`: a
    /// trait's method for a slice, an array or a number, from the impl for
    /// its type (an impl's parameters match any, as in `impl<T: Ord> Top
    /// for [T]`). One whose literals' types aren't known yet (`[1, 2, 3]`,
    /// `let x = 21`) takes the only impl of its shape with the method, as
    /// Rust does; its literals then have that impl's types.
    pub(super) fn shaped_method(&self, ty: &Ty, name: &str) -> Option<DefId> {
        let ty = self.deep(ty);
        let number = |t: &Ty| match t {
            Ty::Infer(v) => Some(self.vars[*v as usize].0),
            _ => None,
        };
        let same_shape = |of: &Ty| match (&ty, of) {
            (Ty::Array(_, a), Ty::Array(_, b)) => lengths_match(*a, *b),
            (Ty::Slice(_), Ty::Slice(_)) => true,
            (t, Ty::Int(_)) => number(t) == Some(VarKind::Int),
            (t, Ty::Float(_)) => number(t) == Some(VarKind::Float),
            _ => false,
        };
        // Whether the type has a literal whose type isn't known yet.
        let unknown = match &ty {
            Ty::Array(e, _) | Ty::Slice(e) => number(e).is_some(),
            t => number(t).is_some(),
        };
        let mut exact = Vec::new();
        let mut shaped = Vec::new();
        for imp in &self.t.trait_impls {
            if imp.negative || !same_shape(&imp.self_ty) {
                continue;
            }
            let Some(m) = imp
                .methods
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, m)| *m)
                .or_else(|| self.t.method(imp.trait_, name))
            else {
                continue;
            };
            let mut map = HashMap::default();
            if match_ty(&imp.self_ty, &ty, &mut map) {
                exact.push(m);
            } else {
                shaped.push(m);
            }
        }
        match (exact.as_slice(), shaped.as_slice()) {
            ([m, ..], _) => Some(*m),
            ([], [only]) if unknown => Some(*only),
            _ => None,
        }
    }

    /// [`Self::shaped_method`], and for an array without one, a slice's
    /// (`a.total()` with `impl Total for [i32]`), as Rust's lookup unsizes
    /// the array after trying it as it is. With whether it's the slice's.
    pub(super) fn shaped_or_unsized(&self, ty: &Ty, name: &str) -> Option<(DefId, bool)> {
        if let Some(m) = self.shaped_method(ty, name) {
            return Some((m, false));
        }
        match self.deep(ty) {
            Ty::Array(elem, _) => self
                .shaped_method(&Ty::Slice(elem), name)
                .map(|m| (m, true)),
            _ => None,
        }
    }

    /// Whether `ty` meets the bounds on the impl parameter `g`.
    pub(super) fn meets_bounds(&self, ty: &Ty, g: DefId, depth: u32) -> bool {
        // `F: Fn(char) -> bool`: something that can be called.
        if self.t.fn_bounds.contains_key(&g) {
            let callable = match self.deep(ty) {
                Ty::Closure(..) | Ty::FnDef(..) | Ty::FnPtr(..) | Ty::Infer(_) | Ty::Unknown => {
                    true
                }
                Ty::Param(p) => self.t.fn_bounds.contains_key(&p),
                _ => false,
            };
            if !callable {
                return false;
            }
        }
        self.t
            .trait_bounds
            .get(&g)
            .into_iter()
            .flatten()
            .all(|tr| self.implements(ty, *tr, depth))
    }

    /// Whether `ty` implements the trait `tr`: an impl of it for `ty`'s
    /// type, a bound saying so, `Debug`/`Display` by what prints, or a
    /// blanket impl whose bounds it meets.
    pub(super) fn implements(&self, ty: &Ty, tr: DefId, depth: u32) -> bool {
        if depth > 4 {
            return false;
        }
        let ty = self.deep(ty);
        // `Send` and `Sync`: by what the type is made of.
        if self.t.res.is_auto_trait(tr) {
            let sync = self.t.res.lang(LangItem::Sync) == Some(tr);
            return self.auto_trait_culprit(&ty, sync).is_none();
        }
        // `Default`: what has a default (the library's blanket impl gives
        // the built-in ones, but not to every type).
        if self.t.res.lang(LangItem::Default) == Some(tr) {
            return self.defaultable(&ty);
        }
        let kind = if Some(tr) == self.t.debug_def {
            Some(format::Kind::Debug)
        } else if Some(tr) == self.t.display_def {
            Some(format::Kind::Display)
        } else {
            None
        };
        if let Some(kind) = kind {
            return self.t.printable(&ty, kind).is_ok();
        }
        if matches!(ty, Ty::Closure(..) | Ty::FnDef(..) | Ty::FnPtr(..))
            && matches!(self.t.res.def(tr).name.as_str(), "Fn" | "FnMut" | "FnOnce")
        {
            return true;
        }
        let owner = match &ty {
            Ty::Adt(d, _) => Some(*d),
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str => self.t.primitive(&ty),
            Ty::Ref(_, inner) => return self.implements(inner, tr, depth),
            Ty::Param(_) | Ty::Assoc(..) => return self.t.bounds_of(&ty).contains(&tr),
            _ => None,
        };
        // `i32: Into<i64>` from `impl From<i32> for i64`.
        if self.t.res.def(tr).name == "Into"
            && self.t.trait_impls.iter().any(|i| {
                self.t.res.def(i.trait_).name == "From"
                    && i.trait_args.first().is_some_and(|a| {
                        // (`impl<E: Error> From<E> for Box<dyn Error>`: if
                        // `ty` meets the bounds.)
                        let mut map = HashMap::default();
                        super::match_ty(a, &ty, &mut map)
                            && map.iter().all(|(g, t)| {
                                !i.generics.contains(g) || self.meets_bounds(t, *g, depth + 1)
                            })
                    })
            })
        {
            return true;
        }
        if let Some(o) = owner
            && self
                .t
                .res
                .impls
                .iter()
                .any(|i| i.self_ty == Some(o) && i.trait_ == Some(tr))
        {
            return true;
        }
        self.t.trait_impls.iter().any(|imp| {
            imp.trait_ == tr
                && matches!(&imp.self_ty, Ty::Param(g) if imp.generics.contains(g) && self.meets_bounds(&ty, *g, depth + 1))
        })
    }

    /// A method's `where Self: Trait`, for the type it's called on: `rev()`
    /// on an iterator that can't give values from the back.
    pub(super) fn check_self_bounds(
        &mut self,
        def: DefId,
        generics: &[DefId],
        map: &HashMap<DefId, Ty>,
        span: Span,
    ) {
        // `unzip`'s `where Self: Iterator<Item = (A, B)>`: the receiver's
        // `Item` decides `A` and `B`.
        let self_ty = generics
            .first()
            .filter(|g| self.t.res.def(**g).kind == DefKind::Trait)
            .and_then(|g| map.get(g))
            .map(|t| self.deep(t));
        if let Some(self_ty) = &self_ty
            && let Some(fixed) = self.t.self_assoc.get(&def).cloned()
        {
            for (decl, ty) in fixed {
                let actual = self
                    .t
                    .normalize(&Ty::Assoc(Box::new(self_ty.clone()), decl));
                if matches!(actual, Ty::Assoc(..)) {
                    continue;
                }
                let expected = self.t.lower(&ty, self_ty, &self.t.all_generics).subst(map);
                self.unify(&actual, &expected);
            }
        }
        let Some(traits) = self.t.self_bounds.get(&def).cloned() else {
            return;
        };
        let Some(Ty::Adt(d, _)) = generics
            .first()
            .filter(|g| self.t.res.def(**g).kind == DefKind::Trait)
            .and_then(|g| map.get(g))
            .map(|t| self.deep(t))
        else {
            return;
        };
        for tr in traits {
            let implemented = self
                .t
                .res
                .impls
                .iter()
                .any(|i| i.self_ty == Some(d) && i.trait_ == Some(tr));
            if !implemented {
                let res = self.t.res;
                let (ty, trait_name) = (&res.def(d).name, &res.def(tr).name);
                let name = &res.def(def).name;
                self.diagnostics.push(
                    Diagnostic::error(
                        format!("the trait `{trait_name}` isn't implemented for `{ty}`"),
                        span,
                    )
                    .with_code("E0277")
                    .with_note(format!("`{name}` needs `{trait_name}`")),
                );
            }
        }
    }

    /// A type argument with unsolved parts and a bound only one impl fits:
    /// the impl decides them, as in Rust. `collect::<Vec<_>>()` on `&i32`s
    /// is a `Vec<&i32>`, from `impl<T> FromIterator<T> for Vec<T>`.
    pub(super) fn infer_from_impls(
        &mut self,
        def: DefId,
        generics: &[DefId],
        map: &HashMap<DefId, Ty>,
    ) {
        let Some(info) = self.t.fns.get(&def) else {
            return;
        };
        let (self_ty, allowed): (Ty, HashSet<DefId>) = (
            info.self_ty.clone(),
            info.generics.iter().copied().collect(),
        );
        for g in generics {
            let ty = self.deep(&map[g]);
            let traits = self.bounds_for(def, *g);
            for tr in traits {
                let bound_args: Vec<Ty> = self
                    .t
                    .bound_args
                    .get(&(*g, tr))
                    .map(|ts| {
                        ts.iter()
                            .map(|t| self.t.lower(t, &self_ty, &allowed).subst(map))
                            .collect()
                    })
                    .unwrap_or_default();
                self.infer_impl(&ty, tr, &bound_args, 0);
            }
        }
    }

    /// [`infer_from_impls`](Self::infer_from_impls) for `ty: tr<bound_args>`;
    /// then the same for the impl's own bounds, so `Option<Vec<_>>` from
    /// `Option<i32>`s finds `Vec<i32>`.
    ///
    /// A tuple or a reference is matched against each impl's type: the
    /// integer in `("localhost", 8080)` is a `u16` when the only impl it
    /// could be is `ToSocketAddrs for (&str, u16)`.
    pub(super) fn infer_impl(&mut self, ty: &Ty, tr: DefId, bound_args: &[Ty], depth: u32) {
        let ty = self.deep(ty);
        // Something left to decide, on either side.
        let mut unsolved = false;
        for t in std::iter::once(&ty).chain(bound_args) {
            let t = self.deep(t);
            self.walk_ty(&t, &mut |t| unsolved |= matches!(t, Ty::Infer(_)));
        }
        if !unsolved || depth > 4 {
            return;
        }
        // `T: Into<Option<u8>>` given a `None`: Rust's `impl<T> From<T> for
        // T` makes an `Option<_>` the target itself.
        if self.t.res.def(tr).name == "Into"
            && let [target] = bound_args
            && let (Ty::Adt(a, _), Ty::Adt(b, _)) = (&ty, &self.deep(target))
            && a == b
        {
            let target = target.clone();
            self.unify(&ty, &target);
            return;
        }
        // An integer (float) literal not yet settled: the one impl whose
        // type, with the bound's arguments, is a number of its kind decides
        // it. `v.extend(vec![1, 2])` on a `Vec<u8>` (`A: ExtendItem<u8>`,
        // with impls for `u8` and `&u8`) takes `u8`s, and `row.get(0)`
        // (`I: RowIndex`, with impls for `usize` and `&str`) a `usize`.
        if let Ty::Infer(v) = ty
            && self.vars[v as usize].0 != VarKind::General
        {
            let kind = self.vars[v as usize].0;
            let args: Vec<Ty> = bound_args.iter().map(|a| self.deep(a)).collect();
            // A bound without arguments that a blanket impl could meet
            // (`impl<T: Display> ToString for T`) leaves the literal to its
            // default, as Rust does.
            let blanket = |cx: &Self| {
                cx.t.trait_impls.iter().any(|i| {
                    i.trait_ == tr
                        && !i.negative
                        && matches!(i.self_ty, Ty::Param(_) | Ty::Infer(_))
                })
            };
            if args.is_empty() && blanket(self) {
                return;
            }
            let mut found: Vec<Ty> = Vec::new();
            for imp in self
                .t
                .trait_impls
                .iter()
                .filter(|i| i.trait_ == tr && !i.negative)
            {
                let mut map = HashMap::default();
                if imp.trait_args.len() != args.len()
                    || !imp
                        .trait_args
                        .iter()
                        .zip(&args)
                        .all(|(p, a)| super::match_ty(p, a, &mut map))
                {
                    continue;
                }
                let self_ty = imp.self_ty.subst(&map);
                let fits = matches!(
                    (kind, &self_ty),
                    (VarKind::Int, Ty::Int(_)) | (VarKind::Float, Ty::Float(_))
                );
                if fits && !found.contains(&self_ty) {
                    found.push(self_ty);
                }
            }
            // `T: Into<FontSize>` given `24.0`: Rust's `impl<T, U: From<T>>
            // Into<U> for T` makes it the one `From` impl of the target
            // for a number of its kind (`From<f32> for FontSize`).
            if found.is_empty()
                && self.t.res.def(tr).name == "Into"
                && let [target] = args.as_slice()
                && matches!(target, Ty::Adt(..))
            {
                for imp in self.t.trait_impls.iter().filter(|i| {
                    !i.negative
                        && i.trait_args.len() == 1
                        && self.t.res.def(i.trait_).name == "From"
                }) {
                    let mut map = HashMap::default();
                    if !super::match_ty(&imp.self_ty, target, &mut map) {
                        continue;
                    }
                    let from = imp.trait_args[0].subst(&map);
                    let fits = matches!(
                        (kind, &from),
                        (VarKind::Int, Ty::Int(_)) | (VarKind::Float, Ty::Float(_))
                    );
                    if fits && !found.contains(&from) {
                        found.push(from);
                    }
                }
            }
            if let [only] = found.as_slice() {
                let only = only.clone();
                self.unify(&ty, &only);
            }
            return;
        }
        // The impls `ty` could be, of those `keep` lets through.
        let could = |cx: &mut Self, keep: &dyn Fn(&TraitImpl) -> bool| -> Vec<TraitImpl> {
            let candidates: Vec<TraitImpl> =
                cx.t.trait_impls
                    .iter()
                    .filter(|i| i.trait_ == tr && !i.negative && keep(i))
                    .cloned()
                    .collect();
            candidates
                .into_iter()
                .filter(|i| cx.could_be(&ty, bound_args, i))
                .collect()
        };
        let fits: Vec<TraitImpl> = match &ty {
            Ty::Adt(head, _) => {
                let own: Vec<TraitImpl> = self
                    .t
                    .trait_impls
                    .iter()
                    .filter(|i| i.trait_ == tr && matches!(&i.self_ty, Ty::Adt(d, _) if d == head))
                    .cloned()
                    .collect();
                if own.is_empty() {
                    // Only a blanket impl (`impl<T> ExtendItem<T> for T`:
                    // `v.extend([String::new()])` on a `Vec<_>`).
                    could(self, &|i| matches!(i.self_ty, Ty::Param(_)))
                } else {
                    own
                }
            }
            // A known number, `bool` or `char` (`v.extend([1u8])` on a
            // `Vec<_>`): the one impl it could be, as rustc picks it.
            Ty::Tuple(_)
            | Ty::Ref(..)
            | Ty::Array(..)
            | Ty::Slice(_)
            | Ty::Int(_)
            | Ty::Float(_)
            | Ty::Bool
            | Ty::Char => could(self, &|_| true),
            _ => return,
        };
        let [imp] = fits.as_slice() else {
            return;
        };
        let fresh = self.instantiate(&imp.generics);
        let imp_self = imp.self_ty.subst(&fresh);
        self.unify(&imp_self, &ty);
        for (a, b) in imp.trait_args.iter().zip(bound_args) {
            let a = a.subst(&fresh);
            let b = self.deep(b);
            self.unify(&a, &b);
        }
        let allowed: HashSet<DefId> = imp.generics.iter().copied().collect();
        for g in &imp.generics {
            for inner in self.t.trait_bounds.get(g).cloned().unwrap_or_default() {
                let args: Vec<Ty> = self
                    .t
                    .bound_args
                    .get(&(*g, inner))
                    .map(|ts| {
                        ts.iter()
                            .map(|t| self.t.lower(t, &imp.self_ty, &allowed).subst(&fresh))
                            .collect()
                    })
                    .unwrap_or_default();
                self.infer_impl(&fresh[g], inner, &args, depth + 1);
            }
        }
    }

    /// Whether `ty` could be `imp`'s type, and the bound's arguments its
    /// trait's, their unsolved parts as they may yet be decided: tried,
    /// then undone. (`(1..=5).product::<u64>()`: of `Product<u64>` and
    /// `Product<&u64>` for `u64`, only the first takes an integer.)
    fn could_be(&mut self, ty: &Ty, bound_args: &[Ty], imp: &TraitImpl) -> bool {
        let saved = self.vars.clone();
        let deferred = self.deferred.len();
        let fresh = self.instantiate(&imp.generics);
        let mut fits = self.unify(&imp.self_ty.subst(&fresh), ty);
        if fits && imp.trait_args.len() == bound_args.len() {
            for (a, b) in imp.trait_args.iter().zip(bound_args) {
                let b = self.deep(b);
                if !self.unify(&a.subst(&fresh), &b) {
                    fits = false;
                    break;
                }
            }
        }
        self.vars = saved;
        self.deferred.truncate(deferred);
        fits
    }

    /// A function passed where an `Fn(bparams) -> bret` is expected: its
    /// signature has to be the bound's.
    pub(super) fn fn_bound(
        &mut self,
        f: &Ty,
        fparams: &[Ty],
        fret: &Ty,
        bparams: &[Ty],
        bret: &Ty,
        span: Span,
    ) {
        if fparams.len() != bparams.len() {
            let plural = |n: usize| if n == 1 { "" } else { "s" };
            self.diagnostics.push(
                Diagnostic::error(
                    format!(
                        "function is expected to take {} argument{}, but it takes {} argument{}",
                        bparams.len(),
                        plural(bparams.len()),
                        fparams.len(),
                        plural(fparams.len()),
                    ),
                    span,
                )
                .with_code("E0593"),
            );
            return;
        }
        let params_ok = fparams.iter().zip(bparams).all(|(a, b)| self.unify(a, b));
        // A wrong parameter is the error; its return type would only add
        // a confusing second one.
        let ret_ok = params_ok && self.unify(fret, bret);
        if !ret_ok {
            let show = |cx: &Self, ps: &[Ty]| {
                ps.iter()
                    .map(|t| cx.describe(t))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let name = match f {
                Ty::FnDef(d, _) => format!("`{}`", self.t.res.def(*d).name),
                _ => "the function".to_owned(),
            };
            self.diagnostics.push(
                Diagnostic::error("type mismatch in function arguments", span)
                    .with_code("E0631")
                    .with_help(format!(
                        "expected a function taking `({})`, but {name} takes `({})`",
                        show(self, bparams),
                        show(self, fparams),
                    )),
            );
        }
    }

    /// Reports type arguments that don't implement a bound's trait. Only
    /// the file's own types are checked (others may have impls elsewhere).
    /// Whether calling `def` needs `g: tr`: not when it's another method's
    /// `where` bound on the impl's parameter.
    pub(super) fn bound_applies(&self, def: DefId, g: DefId, tr: DefId) -> bool {
        self.t.own_bounds.contains(&(g, tr))
            || self
                .t
                .method_where
                .get(&(g, tr))
                .is_none_or(|ms| ms.contains(&def))
    }

    /// The bounds calling `def` needs on `g`.
    pub(super) fn bounds_for(&self, def: DefId, g: DefId) -> Vec<DefId> {
        self.t
            .trait_bounds
            .get(&g)
            .into_iter()
            .flatten()
            .copied()
            .filter(|tr| self.bound_applies(def, g, *tr))
            .collect()
    }

    /// The target of `g: Into<Target>` in `def`'s bounds, for a call whose
    /// type arguments are `map`, when it's known.
    fn bound_into_target(
        &self,
        def: DefId,
        g: DefId,
        tr: DefId,
        map: &HashMap<DefId, Ty>,
    ) -> Option<Ty> {
        if self.t.res.def(tr).name != "Into" {
            return None;
        }
        let info = self.t.fns.get(&def)?;
        let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
        let to = self.t.bound_args.get(&(g, tr))?.first()?;
        let to = self.deep(&self.t.lower(to, &info.self_ty, &allowed).subst(map));
        (to.is_known() && !matches!(to, Ty::Param(_))).then_some(to)
    }

    /// `B: FromIterator<u8>` with `B = String`: an impl with those
    /// arguments, not just any (`FromIterator<char>`), once they're known.
    fn check_bound_args(
        &mut self,
        def: DefId,
        g: DefId,
        tr: DefId,
        map: &HashMap<DefId, Ty>,
        span: Span,
    ) {
        let ty = self.deep(&map[&g]);
        if !matches!(ty, Ty::Adt(..)) || !ty.is_known() {
            return;
        }
        let Some(args) = self.bound_trait_args(def, g, tr, map) else {
            return;
        };
        if self.has_impl_with_args(&ty, tr, &args) {
            return;
        }
        let shown = ty.display(self.t.res);
        let trait_name = self.t.res.def(tr).name.clone();
        let shown_args: Vec<String> = args.iter().map(|a| a.display(self.t.res)).collect();
        let message = match (trait_name.as_str(), shown_args.as_slice()) {
            ("FromIterator", [item]) => format!(
                "a value of type `{shown}` cannot be built from an iterator over elements of type `{item}`"
            ),
            _ => format!(
                "the trait `{trait_name}<{}>` isn't implemented for `{shown}`",
                shown_args.join(", ")
            ),
        };
        self.diagnostics
            .push(Diagnostic::error(message, span).with_code("E0277"));
    }

    /// [`Self::check_bound_args`] for the bounds whose type wasn't known
    /// at the call.
    pub(super) fn check_later_bounds(&mut self) {
        for b in std::mem::take(&mut self.later_bounds) {
            self.check_bound_args(b.def, b.param, b.trait_, &b.map, b.span);
        }
    }

    /// A bound's trait arguments (`A` in `B: FromIterator<A>`) for this
    /// call, when they're all known types.
    fn bound_trait_args(
        &self,
        def: DefId,
        g: DefId,
        tr: DefId,
        map: &HashMap<DefId, Ty>,
    ) -> Option<Vec<Ty>> {
        let info = self.t.fns.get(&def)?;
        let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
        let args: Vec<Ty> = self
            .t
            .bound_args
            .get(&(g, tr))?
            .iter()
            .map(|t| self.deep(&self.t.lower(t, &info.self_ty, &allowed).subst(map)))
            .collect();
        let mut settled = !args.is_empty();
        for a in &args {
            settled &= a.is_known() && !a.mentions_assoc();
            self.walk_ty(a, &mut |t| {
                settled &= !matches!(t, Ty::Param(_) | Ty::Dyn(..))
            });
        }
        settled.then_some(args)
    }

    /// Whether an impl of `tr` for `ty` has the arguments `args`.
    fn has_impl_with_args(&self, ty: &Ty, tr: DefId, args: &[Ty]) -> bool {
        self.t.trait_impls.iter().any(|imp| {
            let mut map = HashMap::default();
            if imp.trait_ != tr
                || imp.negative
                || !imp.match_self(ty, &self.t.assoc_values, &mut map)
            {
                return false;
            }
            // An argument the impl leaves out is the trait's default, which
            // for `std`'s traits is `Self` (`impl Sum for Money` is
            // `Sum<Money>`, as `Add<Rhs = Self>` and `PartialEq<Rhs = Self>`).
            let given = imp.trait_args.len();
            given <= args.len()
                && args.iter().enumerate().all(|(i, a)| {
                    let p = imp.trait_args.get(i).unwrap_or(&imp.self_ty);
                    super::match_ty(p, a, &mut map)
                })
        })
    }

    /// Whether `ty: Into<target>` (for the trait `tr`, `Into`): the
    /// target's `from` for `ty`, as `ty.into()` finds it and Rust's blanket
    /// impl gives (`impl<T> From<T> for Option<T>` makes a `T` an
    /// `Option<T>`, not anything else). While a type isn't known, any
    /// `From` for `ty` (or a bound saying so) will do.
    pub(super) fn converts_into(&self, ty: &Ty, target: &Ty, tr: DefId) -> bool {
        match self.conversion(ty, target) {
            Some(result) => result.is_ok(),
            None => self.implements(ty, tr, 0),
        }
    }

    pub(super) fn check_trait_bounds(
        &mut self,
        def: DefId,
        generics: &[DefId],
        map: &HashMap<DefId, Ty>,
        span: Span,
    ) {
        // `I: Iterator<Item = i32>`: the type's `Item` must be `i32`.
        let fixed: Vec<((DefId, DefId), ast::Ty)> = self
            .t
            .assoc_bounds
            .iter()
            .filter(|((g, _), _)| generics.contains(g))
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        for ((g, decl), bound) in fixed {
            let ty = self.deep(&map[&g]);
            if matches!(ty, Ty::Param(_) | Ty::Infer(_) | Ty::Unknown) {
                continue;
            }
            let actual = self.t.normalize(&Ty::Assoc(Box::new(ty.clone()), decl));
            if matches!(actual, Ty::Assoc(..)) {
                continue;
            }
            // `Self` in a trait method's bound is the trait's parameter.
            let self_ty = generics
                .first()
                .filter(|d| self.t.res.def(**d).kind == DefKind::Trait)
                .map_or(Ty::Unknown, |d| Ty::Param(*d));
            let expected = self
                .t
                .lower(&bound, &self_ty, &self.t.all_generics)
                .subst(map);
            // (`Self::Item`, for this call's `Self`: what it is.)
            let expected = self.t.normalize(&self.deep(&expected));
            if matches!(expected, Ty::Assoc(..) | Ty::Unknown) {
                continue;
            }
            if !self.unify(&actual, &expected) {
                let res = self.t.res;
                self.diagnostics.push(
                    Diagnostic::error(
                        format!(
                            "type mismatch resolving `{}::{} == {}`: it's `{}`",
                            ty.display(res),
                            res.def(decl).name,
                            self.deep(&expected).display(res),
                            actual.display(res)
                        ),
                        span,
                    )
                    .with_code("E0271"),
                );
            }
        }
        for g in generics {
            let ty = self.deep(&map[g]);
            // `F: Copy`, `F: Clone` for a closure: by what it captures, once
            // that's known.
            // (Neither is a library trait: the bounds are recorded by name.)
            if let Ty::Closure(..) = ty {
                let applies = |copy: bool| {
                    self.t
                        .copy_clone_bounds
                        .get(&(*g, copy))
                        .is_some_and(|ms| ms.as_ref().is_none_or(|ms| ms.contains(&def)))
                };
                if applies(true) {
                    self.later_closure_traits.push((ty.clone(), true, span));
                } else if applies(false) {
                    self.later_closure_traits.push((ty.clone(), false, span));
                }
            }
            let Some(mut traits) = self.t.trait_bounds.get(g).cloned() else {
                continue;
            };
            // `F: Send`, `T: Sync`: checked for any type, closures too.
            let res = self.t.res;
            for tr in traits.iter().filter(|tr| res.is_auto_trait(**tr)) {
                if self.bound_applies(def, *g, *tr) {
                    let auto = AutoTraits(if res.lang(LangItem::Sync) == Some(*tr) {
                        AutoTraits::SYNC
                    } else {
                        AutoTraits::SEND
                    });
                    self.check_auto_traits(&ty, auto, span);
                }
            }
            traits.retain(|tr| !res.is_auto_trait(*tr));
            // A number, `bool`, `char` or text (or a reference to one): its
            // impls, the operators the language gives numbers, and what
            // prints; an integer literal not yet settled is checked as an
            // `i32` (a float one as an `f64`), as Rust defaults them.
            if let Some(prim) = self.primitive_for_bounds(&ty) {
                for tr in traits {
                    let into = self.bound_into_target(def, *g, tr, map);
                    if !self.bound_applies(def, *g, tr)
                        || into.as_ref().map_or(self.implements(&prim, tr, 0), |to| {
                            // (A literal not yet settled as Rust
                            // defaults it.)
                            self.converts_into(&self.finalize(&ty), to, tr)
                        })
                        || builtin_operator(&prim, &self.t.res.def(tr).name)
                    {
                        continue;
                    }
                    let shown = self.finalize(&ty).display(self.t.res);
                    let trait_name = self.t.res.def(tr).name.clone();
                    self.diagnostics.push(
                        Diagnostic::error(
                            format!("the trait `{trait_name}` isn't implemented for `{shown}`"),
                            span,
                        )
                        .with_code("E0277"),
                    );
                }
                continue;
            }
            let Ty::Adt(d, _) = ty else {
                if matches!(ty, Ty::Infer(_)) {
                    for tr in traits {
                        if self.t.bound_args.contains_key(&(*g, tr))
                            && self.bound_applies(def, *g, tr)
                        {
                            self.later_bounds.push(LaterBound {
                                def,
                                param: *g,
                                trait_: tr,
                                map: map.clone(),
                                span,
                            });
                        }
                    }
                }
                continue;
            };
            for tr in traits {
                // Another method's `where` bound on the impl's parameter.
                if !self.bound_applies(def, *g, tr) {
                    continue;
                }
                // `T: Into<i64>`: an `impl From<T> for i64`, not just any
                // `From<T>`.
                if let Some(to) = self.bound_into_target(def, *g, tr, map) {
                    if !self.converts_into(&ty, &to, tr) {
                        let shown = ty.display(self.t.res);
                        let to = to.display(self.t.res);
                        self.diagnostics.push(
                            Diagnostic::error(
                                format!("the trait `Into<{to}>` isn't implemented for `{shown}`"),
                                span,
                            )
                            .with_code("E0277")
                            .with_help(format!("add `impl From<{shown}> for {to} {{ ... }}`")),
                        );
                    }
                    continue;
                }
                // `T: fmt::Debug` (`Display`): what `{:?}` (`{}`) prints, the
                // prelude's types included, though their `fmt` is built in.
                let fmt_kind = if Some(tr) == self.t.debug_def {
                    Some(format::Kind::Debug)
                } else if Some(tr) == self.t.display_def {
                    Some(format::Kind::Display)
                } else {
                    None
                };
                let implemented = match fmt_kind {
                    // (Unsolved parts, an integer literal's type, as they'll
                    // be settled.)
                    Some(kind) => self.t.printable(&self.finalize(&ty), kind).is_ok(),
                    None => {
                        self.t
                            .res
                            .impls
                            .iter()
                            .any(|i| i.self_ty == Some(d) && i.trait_ == Some(tr))
                            // `C: Into<i64>` from `impl From<C> for i64`, as
                            // Rust's blanket impl gives.
                            || (self.t.res.def(tr).name == "Into"
                                && self.t.trait_impls.iter().any(|i| {
                                    self.t.res.def(i.trait_).name == "From"
                                        && matches!(i.trait_args.first(), Some(Ty::Adt(a, _)) if *a == d)
                                }))
                            // `impl<T: Display> Shout for T`.
                            || self.implements(&ty, tr, 0)
                    }
                };
                if !implemented {
                    let ty = self.t.res.def(d).name.clone();
                    let trait_name = self.t.res.def(tr).name.clone();
                    self.diagnostics.push(
                        Diagnostic::error(
                            format!("the trait `{trait_name}` isn't implemented for `{ty}`"),
                            span,
                        )
                        .with_code("E0277")
                        .with_help(format!("add `impl {trait_name} for {ty} {{ ... }}`")),
                    );
                } else {
                    self.check_bound_args(def, *g, tr, map, span);
                }
            }
        }
    }

    /// Reports where `ty` isn't one of the auto traits in `auto` (E0277),
    /// as rustc does: the type inside it that isn't, and the captured
    /// variable it came through.
    pub(super) fn check_auto_traits(&mut self, ty: &Ty, auto: AutoTraits, span: Span) {
        let mut holds_closure = false;
        self.walk_ty(&self.deep(ty), &mut |t| {
            holds_closure |= matches!(t, Ty::Closure(..));
        });
        if holds_closure {
            self.later_auto_traits.push((ty.clone(), auto, span));
        } else {
            self.report_auto_traits(ty, auto, span);
        }
    }

    /// A closure that must be `Copy` (or `Clone`): E0277 for the first
    /// capture that isn't, as rustc reports it.
    pub(super) fn report_closure_trait(&mut self, ty: &Ty, copy: bool, span: Span) {
        let Some((culprit, var, closure)) = self.closure_trait_culprit(ty, copy, 0) else {
            return;
        };
        let res = self.t.res;
        let trait_name = if copy { "Copy" } else { "Clone" };
        let mut d = Diagnostic::error(
            format!(
                "the trait bound `{}: {trait_name}` is not satisfied in `{}`",
                self.finalize(&culprit).display(res),
                closure.as_ref().unwrap_or(ty).display(res)
            ),
            span,
        )
        .with_code("E0277");
        if let Some(v) = var {
            d = d.with_note(format!(
                "required because `{}` is used within this closure",
                res.def(v).name
            ));
        }
        self.diagnostics.push(d);
    }

    /// Whether `ty` has a closure in it.
    pub(super) fn holds_closure(&self, ty: &Ty) -> bool {
        let mut found = false;
        self.walk_ty(&self.deep(ty), &mut |t| {
            found |= matches!(t, Ty::Closure(..))
        });
        found
    }

    /// Whether a closure is `Copy` (`Clone`): known once its captures are,
    /// when each captured value (or reference) is.
    fn closure_is(&self, ty: &Ty, copy: bool) -> bool {
        let Ty::Closure(id, _) = ty else {
            return false;
        };
        self.captures_known
            && self.closures.contains_key(id)
            && self.closure_trait_culprit(ty, copy, 0).is_none()
    }

    /// The type a closure captures that isn't `Copy` (`Clone`), and the
    /// variable it captures it through.
    fn closure_trait_culprit(
        &self,
        ty: &Ty,
        copy: bool,
        depth: u32,
    ) -> Option<(Ty, Option<DefId>, Option<Ty>)> {
        let Ty::Closure(id, args) = self.deep(ty) else {
            let ok = if copy {
                self.is_copy(ty)
            } else {
                self.is_copy(ty)
                    || self.cloneable(ty)
                    || matches!(ty, Ty::Adt(d, _) if self.t.method(*d, "clone").is_some())
            };
            if ok {
                return None;
            }
            // `Option<{closure}>`, `W<{closure}>`, `[{closure}; 2]`: the
            // closure inside it that isn't, and what it captures (rustc
            // names that).
            let inner: Vec<Ty> = match self.deep(ty) {
                Ty::Adt(_, args) | Ty::Tuple(args) => args,
                Ty::Array(t, _) => vec![*t],
                _ => Vec::new(),
            };
            // A part holding a closure the checker didn't see made (one
            // returned as `impl Fn() + Clone` from another function) isn't
            // judged here, as a bare one isn't: the wrapper is refused only
            // for a part that is known not to be `Copy` (`Clone`).
            let mut any_closure = false;
            let mut other_fails = false;
            if depth <= 8 {
                for t in inner {
                    let mut holds_closure = false;
                    self.walk_ty(&t, &mut |t| holds_closure |= matches!(t, Ty::Closure(..)));
                    if !holds_closure {
                        let part_ok = if copy {
                            self.is_copy(&t)
                        } else {
                            self.is_copy(&t)
                                || self.cloneable(&t)
                                || matches!(self.deep(&t), Ty::Adt(d, _) if self.t.method(d, "clone").is_some())
                        };
                        other_fails |= !part_ok;
                        continue;
                    }
                    any_closure = true;
                    if let Some(found) = self.closure_trait_culprit(&t, copy, depth + 1) {
                        return Some(found);
                    }
                }
            }
            if any_closure && !other_fails {
                return None;
            }
            return Some((ty.clone(), None, None));
        };
        if depth > 8 {
            return None;
        }
        let info = self.closures.get(&id)?;
        let map: HashMap<DefId, Ty> = info
            .generics
            .iter()
            .copied()
            .zip(args.iter().cloned())
            .collect();
        info.captures.iter().find_map(|c| {
            let t = self.deep(&c.stored_ty().subst(&map));
            self.closure_trait_culprit(&t, copy, depth + 1)
                // (The outermost closure is the one named.)
                .map(|(culprit, var, _)| {
                    (
                        culprit,
                        var.or(Some(c.def)),
                        Some(Ty::Closure(id, args.clone())),
                    )
                })
        })
    }

    /// [`Self::check_auto_traits`], once closures' captures are known.
    pub(super) fn report_auto_traits(&mut self, ty: &Ty, auto: AutoTraits, span: Span) {
        for sync in [false, true] {
            if (sync && !auto.sync()) || (!sync && !auto.send()) {
                continue;
            }
            let Some((culprit, through, sync)) = self.auto_trait_culprit(ty, sync) else {
                continue;
            };
            let res = self.t.res;
            let shown = self.finalize(&culprit).display(res);
            let (what, trait_name) = if sync {
                ("shared between threads safely", "Sync")
            } else {
                ("sent between threads safely", "Send")
            };
            let mut d = Diagnostic::error(format!("`{shown}` cannot be {what}"), span)
                .with_code("E0277")
                .with_help(format!(
                    "the trait `{trait_name}` is not implemented for `{shown}`"
                ));
            if let Some(var) = through {
                d = d.with_note(format!(
                    "required because `{}` is used within this closure",
                    res.def(var).name
                ));
            }
            self.diagnostics.push(d);
        }
    }

    /// Why `ty` isn't `Send` (or `Sync`, if `sync`): the type inside it
    /// that isn't, and the variable a closure captured it through. `None`
    /// when it is, or can't be told yet (unsolved types, a trait's `Self`).
    ///
    /// As Rust's auto traits: numbers, text and functions are both; `&T`
    /// is `Send` if `T` is `Sync`, `&mut T` if `T` is `Send`; tuples,
    /// arrays and closures (by their captures) are if what they hold is; a
    /// `dyn` type if it lists the trait. A struct or enum is if an impl
    /// says so (`unsafe impl<T: Send> Send for Mutex<T>`, whose bounds it
    /// must meet), isn't if a negative one does (`impl !Send for Rc<T>`),
    /// and otherwise is if its fields and its type arguments are: the
    /// library's collections hold their elements by address, so their
    /// arguments stand for what they own.
    pub(super) fn auto_trait_culprit(&self, ty: &Ty, sync: bool) -> Option<Culprit> {
        let mut seen = Vec::new();
        self.auto_walk(ty, sync, &mut seen)
    }

    fn auto_walk(&self, ty: &Ty, sync: bool, seen: &mut Vec<(Ty, bool)>) -> Option<Culprit> {
        let ty = self.deep(ty);
        // A type that holds itself (`Option<Box<Node>>` in `Node`) is
        // what its other parts make it; and a limit for runaway nesting.
        if seen.len() > 64 || seen.contains(&(ty.clone(), sync)) {
            return None;
        }
        let res = self.t.res;
        let tr = res.lang(if sync { LangItem::Sync } else { LangItem::Send })?;
        let fail = Some((ty.clone(), None, sync));
        seen.push((ty.clone(), sync));
        let found = match &ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str | Ty::Unit | Ty::Never => {
                None
            }
            Ty::FnDef(..) | Ty::FnPtr(..) | Ty::Infer(_) | Ty::Unknown | Ty::Query(..) => None,
            // `&T` is `Send` only if `T` is `Sync`; `&mut T` is like `T`.
            Ty::Ref(mutable, inner) => self.auto_walk(inner, sync || !*mutable, seen),
            Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                self.auto_walk(t, sync, seen)
            }
            Ty::Tuple(ts) => ts.iter().find_map(|t| self.auto_walk(t, sync, seen)),
            Ty::Dyn(_, _, auto) => {
                if (sync && auto.sync()) || (!sync && auto.send()) {
                    None
                } else {
                    fail
                }
            }
            // A trait's `Self`: what implements it decides, later.
            Ty::Param(g) if res.def(*g).kind == DefKind::Trait => None,
            Ty::Param(_) => {
                if self.t.bounds_of(&ty).contains(&tr) {
                    None
                } else {
                    fail
                }
            }
            Ty::Assoc(..) => match self.t.normalize(&ty) {
                Ty::Assoc(..) => None,
                t => self.auto_walk(&t, sync, seen),
            },
            Ty::Closure(id, args) => {
                let info = self.closures.get(id);
                match info {
                    None => None,
                    Some(info) => {
                        let map: HashMap<DefId, Ty> = info
                            .generics
                            .iter()
                            .copied()
                            .zip(args.iter().cloned())
                            .collect();
                        let captures = info.captures.clone();
                        captures.iter().find_map(|c| {
                            let t = c.ty.subst(&map);
                            let t = match c.mode {
                                CaptureMode::Value => t,
                                CaptureMode::Ref => Ty::Ref(false, Box::new(t)),
                                CaptureMode::Mut => Ty::Ref(true, Box::new(t)),
                            };
                            self.auto_walk(&t, sync, seen)
                                .map(|(culprit, through, s)| (culprit, through.or(Some(c.def)), s))
                        })
                    }
                }
            }
            Ty::Adt(d, args) => self.auto_adt(&ty, *d, args, tr, sync, seen),
        };
        seen.pop();
        found
    }

    /// [`Self::auto_walk`] for a struct or enum.
    fn auto_adt(
        &self,
        ty: &Ty,
        d: DefId,
        args: &[Ty],
        tr: DefId,
        sync: bool,
        seen: &mut Vec<(Ty, bool)>,
    ) -> Option<Culprit> {
        let res = self.t.res;
        // An impl for the type decides.
        for imp in &self.t.trait_impls {
            if imp.trait_ != tr || !matches!(&imp.self_ty, Ty::Adt(o, _) if *o == d) {
                continue;
            }
            let mut map = HashMap::default();
            if !super::match_ty(&imp.self_ty, ty, &mut map) {
                continue;
            }
            if imp.negative {
                return Some((ty.clone(), None, sync));
            }
            // `unsafe impl<T: Send> Sync for Mutex<T>`: its bounds, for
            // this type's arguments; an auto bound names the type inside
            // that isn't.
            for g in &imp.generics {
                let Some(t) = map.get(g) else { continue };
                for b in self.t.trait_bounds.get(g).into_iter().flatten() {
                    if res.is_auto_trait(*b) {
                        let b_sync = res.lang(LangItem::Sync) == Some(*b);
                        if let Some(found) = self.auto_walk(t, b_sync, seen) {
                            return Some(found);
                        }
                    } else if !self.implements(t, *b, 1) {
                        return Some((ty.clone(), None, sync));
                    }
                }
            }
            return None;
        }
        // Otherwise, what it's made of: its type arguments, then each
        // field (each variant's, for an enum).
        if let Some(found) = args.iter().find_map(|t| self.auto_walk(t, sync, seen)) {
            return Some(found);
        }
        let fields: Vec<Ty> = if res.def(d).kind == DefKind::Enum {
            res.defs
                .iter()
                .enumerate()
                .filter(|(_, v)| v.kind == DefKind::Variant && v.parent == Some(d))
                .flat_map(|(i, _)| {
                    self.t
                        .struct_fields(DefId(i as u32), args)
                        .unwrap_or_default()
                })
                .collect()
        } else {
            self.t.struct_fields(d, args).unwrap_or_default()
        };
        fields.iter().find_map(|t| self.auto_walk(t, sync, seen))
    }

    /// Whether `==` (and, if `ordered`, `<` and friends) can compare values
    /// of `ty`: numbers, `bool`, `char`, and what's made of them whose types
    /// derive `PartialEq` (`PartialOrd`).
    pub(super) fn comparable(&self, ty: &Ty, ordered: bool) -> bool {
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
            Ty::Param(_) | Ty::Unknown | Ty::Infer(_) | Ty::Str | Ty::FnPtr(..) => true,
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) => {
                self.comparable(t, ordered)
            }
            Ty::Tuple(ts) => ts.iter().all(|t| self.comparable(t, ordered)),
            // `impl PartialEq` / `impl PartialOrd` (or `Ord`) by hand.
            Ty::Adt(d, _)
                if if ordered {
                    self.t.method(*d, "partial_cmp").is_some() || self.t.method(*d, "cmp").is_some()
                } else {
                    self.t.method(*d, "eq").is_some()
                } =>
            {
                true
            }
            Ty::Adt(d, args) => {
                let derived = Some(*d) == self.t.vec_def
                    || if ordered {
                        self.t.res.ord_types.contains(d)
                    } else {
                        self.t.res.eq_types.contains(d)
                    };
                derived && args.iter().all(|t| self.comparable(t, ordered))
            }
            Ty::Assoc(..) => match self.t.normalize(ty) {
                Ty::Assoc(..) => true,
                t => self.comparable(&t, ordered),
            },
            _ => false,
        }
    }

    /// Whether a value of `ty` can be a `HashMap` key: what `__hash` takes
    /// apart (numbers but floats, text, `bool`, `char`, tuples, arrays,
    /// `Option`, `Result`, `Vec`, and types that derive `Hash`).
    pub(super) fn hashable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Str | Ty::Unit | Ty::Never => true,
            Ty::Param(_) | Ty::Unknown => true,
            Ty::Infer(v) => self.vars[*v as usize].0 != VarKind::Float,
            Ty::Float(_) => false,
            Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) => self.hashable(t),
            Ty::Tuple(ts) => ts.iter().all(|t| self.hashable(t)),
            Ty::Adt(d, args) => {
                let built_in = [
                    LangItem::String,
                    LangItem::Vec,
                    LangItem::Option,
                    LangItem::Result,
                ]
                .iter()
                .any(|l| self.t.res.lang(*l) == Some(*d));
                (built_in || self.t.res.hash_types.contains(d))
                    && args.iter().all(|t| self.hashable(t))
            }
            _ => false,
        }
    }

    /// Whether `x.clone()` can copy a value of `ty` without a `clone`
    /// method of its own.
    pub(super) fn cloneable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
            Ty::Param(_) | Ty::Unknown | Ty::Infer(_) | Ty::FnDef(..) | Ty::FnPtr(..) => true,
            Ty::Ref(mutable, _) => !mutable,
            Ty::Closure(..) => self.closure_is(ty, false),
            Ty::Tuple(ts) => ts.iter().all(|t| self.cloneable(t)),
            Ty::Range(t) | Ty::Array(t, _) => self.cloneable(t),
            Ty::Adt(d, args) => {
                self.t.res.clone_types.contains(d) && args.iter().all(|t| self.cloneable(t))
            }
            Ty::Assoc(..) => match self.t.normalize(ty) {
                Ty::Assoc(..) => true,
                t => self.cloneable(&t),
            },
            _ => false,
        }
    }

    /// Whether values of `ty` are copied rather than moved. Unlike the borrow
    /// checker's, `&mut T` isn't: copying one would alias it.
    pub(super) fn is_copy(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
            Ty::FnDef(..) | Ty::FnPtr(..) | Ty::Unknown | Ty::Infer(_) => true,
            Ty::Ref(mutable, _) => !mutable,
            Ty::Tuple(ts) => ts.iter().all(|t| self.is_copy(t)),
            Ty::Array(t, _) | Ty::Range(t) => self.is_copy(t),
            Ty::Adt(d, args) => {
                self.t.res.copy_types.contains(d)
                    && (self.t.res.copy_whatever_args(*d) || args.iter().all(|t| self.is_copy(t)))
            }
            Ty::Param(p) => self.t.copy_params.contains(p),
            // Bevy's `Query` is `Copy` when read-only.
            Ty::Query(..) => !ty.is_writing_query(),
            Ty::Str | Ty::Slice(_) | Ty::Dyn(..) | Ty::Box(_) => false,
            Ty::Closure(..) => self.closure_is(ty, true),
            // Known once the type is: `vec![x; n]` of an `I::Item`.
            Ty::Assoc(..) => match self.t.normalize(ty) {
                Ty::Assoc(..) => false,
                t => self.is_copy(&t),
            },
        }
    }

    pub(super) fn diagnostics_for_copy(&self, ty: &Ty, span: Span, out: &mut TypeckResults) {
        out.diagnostics.push(
            Diagnostic::error(
                format!(
                    "`[value; n]` copies the value, but `{}` isn't `Copy`",
                    ty.display(self.t.res)
                ),
                span,
            )
            .with_note("use `vec![value; n]` to clone it, or build it in a loop")
            .with_code("E0277"),
        );
    }
}

/// Why a type isn't `Send` or `Sync`: the type inside it that isn't, the
/// variable a closure captured it through, and whether it's `Sync` it
/// lacks (`&Cell<i32>` isn't `Send` because `Cell<i32>` isn't `Sync`).
pub(super) type Culprit = (Ty, Option<DefId>, bool);

/// Whether the language gives `ty` (a primitive, or a reference to one)
/// the operator trait `name`: arithmetic for numbers, bitwise operators
/// for integers and `bool`, shifts for integers.
fn builtin_operator(ty: &Ty, name: &str) -> bool {
    let ty = ty.strip_refs();
    let arith = matches!(
        name,
        "Add"
            | "Sub"
            | "Mul"
            | "Div"
            | "Rem"
            | "AddAssign"
            | "SubAssign"
            | "MulAssign"
            | "DivAssign"
            | "RemAssign"
    );
    let bits = matches!(
        name,
        "BitAnd" | "BitOr" | "BitXor" | "BitAndAssign" | "BitOrAssign" | "BitXorAssign"
    );
    let shifts = matches!(name, "Shl" | "Shr" | "ShlAssign" | "ShrAssign");
    match ty {
        Ty::Int(i) => {
            arith || bits || shifts || name == "Not" || (name == "Neg" && i.name().starts_with('i'))
        }
        Ty::Float(_) => arith || name == "Neg",
        Ty::Bool => bits || name == "Not",
        _ => false,
    }
}
