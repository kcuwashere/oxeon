//! Which of a function's reference parameters its result can borrow from:
//! the lifetimes in its signature, with Rust's elision rules where they're
//! left out. The borrow checker follows a call's loans by it.

use super::*;

/// A lifetime as written: its name, or `None` where it's elided (`&T`,
/// `'_`, or a struct's lifetime parameter left out).
type Lifetime = Option<String>;

/// Whether `l`, or a lifetime it outlives, transitively (`'a: 'b`), is
/// among `output`'s.
fn reaches_output(l: &str, output: &[Lifetime], outlives: &[(String, String)]) -> bool {
    let mut seen = vec![l.to_owned()];
    let mut i = 0;
    while i < seen.len() {
        for (a, b) in outlives {
            if *a == seen[i] && !seen.contains(b) {
                seen.push(b.clone());
            }
        }
        i += 1;
    }
    seen.iter()
        .any(|m| output.iter().any(|o| o.as_deref() == Some(m.as_str())))
}

impl Tables<'_> {
    /// For each of `sig`'s parameters (`self` first), whether the
    /// function's result may hold the borrow the argument is: true unless
    /// the parameter is a reference (`&T`, `&self`) whose lifetime isn't in
    /// the result's type, written or by elision. (A parameter that isn't a
    /// reference may pass on what it holds, which the borrow checker keeps.)
    /// `impl_self` is the type of the impl the function is in, which a
    /// `Self` in the result's type is (`-> Self` for `Lexer<'a>` borrows
    /// what `'a` does).
    pub(super) fn result_borrows(
        &self,
        sig: &ast::FnSig,
        impl_self: Option<&ast::Ty>,
    ) -> Vec<bool> {
        let (output, outlives) = self.output_lifetimes(sig, impl_self);
        // Each parameter's own lifetime, if it's a reference.
        let mut inputs: Vec<Option<Lifetime>> = Vec::new();
        let mut self_ref = false;
        if let Some(sp) = &sig.self_param {
            inputs.push(match &sp.kind {
                ast::SelfKind::Ref(l, _) => {
                    self_ref = true;
                    Some(name(l.as_ref()))
                }
                _ => None,
            });
        }
        for p in &sig.params {
            inputs.push(match &p.ty.kind {
                TyKind::Ref { lifetime, .. } => Some(name(lifetime.as_ref())),
                _ => None,
            });
        }
        // Where an elided output lifetime comes from: `&self`, or the only
        // lifetime among the parameters.
        let mut in_positions = Vec::new();
        for p in &sig.params {
            self.lifetimes(&p.ty, &mut in_positions);
        }
        let single = !self_ref && in_positions.len() == 1;
        inputs
            .iter()
            .enumerate()
            .map(|(i, input)| match input {
                None => true,
                // A `'static` borrow can go anywhere.
                Some(Some(l)) if l == "'static" => true,
                // `'a`, or a lifetime it outlives (`'a: 'b`).
                Some(Some(l)) => reaches_output(l, &output, &outlives),
                Some(None) => {
                    let is_self = self_ref && i == 0;
                    output.iter().any(Option::is_none) && (is_self || single)
                }
            })
            .collect()
    }

    /// The lifetimes the result's type names (`None` for an elided one),
    /// and what each of the signature's lifetimes outlives (`<'a: 'b>`,
    /// `where 'a: 'b`).
    fn output_lifetimes(
        &self,
        sig: &ast::FnSig,
        impl_self: Option<&ast::Ty>,
    ) -> (Vec<Lifetime>, Vec<(String, String)>) {
        let mut output = Vec::new();
        if let Some(ret) = &sig.ret {
            match impl_self {
                Some(s) => self.lifetimes(&replace_self(ret, s), &mut output),
                None => self.lifetimes(ret, &mut output),
            }
            output.extend(bound_lifetimes(sig, ret).into_iter().map(Some));
        }
        let mut outlives: Vec<(String, String)> = Vec::new();
        for p in &sig.generics.params {
            if let ast::GenericParam::Lifetime { lifetime, bounds } = p {
                outlives.extend(
                    bounds
                        .iter()
                        .map(|b| (lifetime.name.clone(), b.name.clone())),
                );
            }
        }
        for w in &sig.generics.where_clause {
            if let ast::WherePredicate::Lifetime {
                lifetime, bounds, ..
            } = w
            {
                outlives.extend(
                    bounds
                        .iter()
                        .map(|b| (lifetime.name.clone(), b.name.clone())),
                );
            }
        }
        (output, outlives)
    }

    /// [`TypeckResults::result_fields`]: for each argument whose borrow the
    /// result doesn't hold (`borrows`, from [`Self::result_borrows`]) and
    /// that is a reference to a struct with only lifetime parameters, all
    /// written (`&self` in `impl<'a, 'b> L<'a, 'b>`, `l: &L<'a, 'b>`), the
    /// fields whose lifetimes reach the result: `None` when nothing is
    /// left out.
    pub(super) fn result_fields(
        &self,
        sig: &ast::FnSig,
        impl_self: Option<&ast::Ty>,
        borrows: &[bool],
    ) -> Option<Vec<Option<Vec<String>>>> {
        let (output, outlives) = self.output_lifetimes(sig, impl_self);
        let mut pointees: Vec<Option<&ast::Ty>> = Vec::new();
        if let Some(sp) = &sig.self_param {
            pointees.push(match &sp.kind {
                ast::SelfKind::Ref(..) => impl_self,
                _ => None,
            });
        }
        for p in &sig.params {
            pointees.push(match &p.ty.kind {
                TyKind::Ref { ty, .. } => Some(&**ty),
                _ => None,
            });
        }
        let out: Vec<Option<Vec<String>>> = pointees
            .iter()
            .zip(borrows)
            .map(|(ty, &borrowed)| {
                if borrowed {
                    return None;
                }
                let TyKind::Path(path) = &(*ty)?.kind else {
                    return None;
                };
                let def = self.path_def(path)?;
                let params = self.adt_lifetime_params.get(&def)?;
                let fields = self.adt_field_lifetimes.get(&def)?;
                // The struct's lifetime arguments, all named.
                let mut args = Vec::new();
                self.path_lifetimes(path, &mut args);
                if args.len() != params.len() || args.iter().any(Option::is_none) {
                    return None;
                }
                // The struct's own names for the lifetimes that reach the
                // result.
                let reaching: Vec<&String> = (params.iter().zip(&args))
                    .filter(|(_, a)| {
                        let a = a.as_deref().expect("named");
                        a == "'static" || reaches_output(a, &output, &outlives)
                    })
                    .map(|(p, _)| p)
                    .collect();
                let kept: Vec<String> = (fields.iter())
                    .filter(|(_, ls)| ls.iter().any(|l| l == "'static" || reaching.contains(&l)))
                    .map(|(f, _)| f.clone())
                    .collect();
                (kept.len() < fields.len()).then_some(kept)
            })
            .collect();
        out.iter().any(Option::is_some).then_some(out)
    }

    /// For a function with a reference parameter (`self` first): whether
    /// each parameter's value may be stored through it (`v.push(x)`, or
    /// `c.set(x)` through a `&Cell<T>`). Not a reference with a lifetime of
    /// its own (`fn feed(&mut self, s: &str)`: `s` lives only for the
    /// call).
    pub(super) fn stores_into(&self, sig: &ast::FnSig) -> Option<Vec<bool>> {
        let is_ref = |ty: &ast::Ty| matches!(&ty.kind, TyKind::Ref { .. });
        let self_ref = sig
            .self_param
            .as_ref()
            .is_some_and(|sp| matches!(sp.kind, ast::SelfKind::Ref(..)));
        if !self_ref && !sig.params.iter().any(|p| is_ref(&p.ty)) {
            return None;
        }
        let mut out = Vec::new();
        if sig.self_param.is_some() {
            out.push(true);
        }
        for p in &sig.params {
            out.push(!matches!(&p.ty.kind, TyKind::Ref { lifetime, .. } if name(lifetime.as_ref()).is_none()));
        }
        Some(out)
    }

    /// Where a result's elided lifetime has nothing to come from (E0106):
    /// `fn f(a: &str, b: &str) -> &str`, or `fn g() -> &str`. The span of
    /// the return type.
    pub(super) fn missing_lifetime(&self, sig: &ast::FnSig) -> Option<Span> {
        let ret = sig.ret.as_ref()?;
        let mut output = Vec::new();
        self.lifetimes(ret, &mut output);
        if !output.iter().any(Option::is_none) {
            return None;
        }
        let self_ref = sig
            .self_param
            .as_ref()
            .is_some_and(|sp| matches!(sp.kind, ast::SelfKind::Ref(..)));
        let mut inputs = Vec::new();
        for p in &sig.params {
            self.lifetimes(&p.ty, &mut inputs);
        }
        (!self_ref && inputs.len() != 1).then_some(ret.span)
    }

    /// The lifetimes in a type, in order.
    pub(super) fn lifetimes(&self, ty: &ast::Ty, out: &mut Vec<Lifetime>) {
        match &ty.kind {
            TyKind::Ref { lifetime, ty, .. } => {
                out.push(name(lifetime.as_ref()));
                self.lifetimes(ty, out);
            }
            TyKind::Ptr { ty, .. } | TyKind::Slice(ty) | TyKind::Array { elem: ty, .. } => {
                self.lifetimes(ty, out)
            }
            TyKind::Tuple(ts) => ts.iter().for_each(|t| self.lifetimes(t, out)),
            TyKind::Path(path) => self.path_lifetimes(path, out),
            // `<T as Mk<'a>>::Out`: what the trait's lifetimes give too.
            TyKind::QualifiedPath {
                self_ty, trait_ref, ..
            } => {
                self.lifetimes(self_ty, out);
                if let Some(t) = trait_ref {
                    self.path_lifetimes(t, out);
                }
            }
            TyKind::ImplTrait(bounds) | TyKind::DynTrait(bounds) => {
                for b in bounds {
                    match b {
                        ast::GenericBound::Lifetime(l) => out.push(name(Some(l))),
                        ast::GenericBound::Trait { path, .. } => self.path_lifetimes(path, out),
                    }
                }
            }
            TyKind::FnPtr { .. } | TyKind::Never | TyKind::Infer | TyKind::MacroCall(_) => {}
        }
    }

    fn path_lifetimes(&self, path: &ast::Path, out: &mut Vec<Lifetime>) {
        let mut written = false;
        for seg in &path.segments {
            if let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &seg.args {
                for a in args {
                    match a {
                        ast::GenericArg::Lifetime(l) => {
                            written = true;
                            out.push(name(Some(l)));
                        }
                        ast::GenericArg::Type(t) | ast::GenericArg::Binding { ty: t, .. } => {
                            self.lifetimes(t, out)
                        }
                        _ => {}
                    }
                }
            }
        }
        // `View` for `struct View<'a>`: its lifetime, elided.
        if !written
            && let Some(d) = self.path_def(path)
            && self.adt_lifetimes.contains(&d)
        {
            out.push(None);
        }
    }
}

/// Which of `sig`'s parameters (`self` first) are a `&T`.
pub(super) fn shared_params(sig: &ast::FnSig) -> Vec<bool> {
    let shared = |ty: &ast::Ty| matches!(&ty.kind, TyKind::Ref { mutability, .. } if *mutability != ast::Mutability::Mut);
    let this = sig.self_param.as_ref().map(|sp| match &sp.kind {
        ast::SelfKind::Ref(_, m) => *m != ast::Mutability::Mut,
        ast::SelfKind::Explicit(_, ty) => shared(ty),
        _ => false,
    });
    this.into_iter()
        .chain(sig.params.iter().map(|p| shared(&p.ty)))
        .collect()
}

/// The lifetimes a result's type parameters and associated types get
/// from bounds, beside those written in it: `'a` for a result `T` with `T:
/// From<&'a str>` or `T: Extend<&'a i32>`, for `Vec<U>` with `F: Fn(&'a T)
/// -> U`, and for `T::Out` with `T: Mk<'a>` (a bound makes the value from
/// a borrow with that lifetime, as rustc's lifetimes say it may hold it).
/// `Self::Out` (in a trait, or an impl of one) may get any named lifetime
/// of the parameters'. Not a bound's own (`for<'x>`, `Fn(&T)`'s elided
/// ones) nor `'static`.
fn bound_lifetimes(sig: &ast::FnSig, ret: &ast::Ty) -> Vec<String> {
    let mut names = Vec::new();
    mentions(ret, &mut names, &mut false);
    let mut out = Vec::new();
    // The named lifetimes in a type (not `bound`'s).
    fn push(l: &ast::Lifetime, bound: &[ast::Lifetime], out: &mut Vec<String>) {
        if counts(l, bound, true) && !out.contains(&l.name) {
            out.push(l.name.clone());
        }
    }
    fn named(ty: &ast::Ty, bound: &[ast::Lifetime], out: &mut Vec<String>) {
        match &ty.kind {
            TyKind::Ref { lifetime, ty, .. } => {
                if let Some(l) = lifetime {
                    push(l, bound, out);
                }
                named(ty, bound, out);
            }
            TyKind::Ptr { ty, .. } | TyKind::Slice(ty) | TyKind::Array { elem: ty, .. } => {
                named(ty, bound, out)
            }
            TyKind::Tuple(ts) => ts.iter().for_each(|t| named(t, bound, out)),
            TyKind::Path(p) => named_path(p, bound, out),
            TyKind::QualifiedPath {
                self_ty, trait_ref, ..
            } => {
                named(self_ty, bound, out);
                if let Some(t) = trait_ref {
                    named_path(t, bound, out);
                }
            }
            TyKind::ImplTrait(bs) | TyKind::DynTrait(bs) => {
                for b in bs {
                    match b {
                        ast::GenericBound::Lifetime(l) => push(l, bound, out),
                        ast::GenericBound::Trait { path, .. } => named_path(path, bound, out),
                    }
                }
            }
            TyKind::FnPtr { .. } | TyKind::Never | TyKind::Infer | TyKind::MacroCall(_) => {}
        }
    }
    fn named_path(p: &ast::Path, bound: &[ast::Lifetime], out: &mut Vec<String>) {
        for seg in &p.segments {
            match &seg.args {
                Some(ast::GenericArgs::AngleBracketed { args, .. }) => {
                    for a in args {
                        match a {
                            ast::GenericArg::Lifetime(l) => push(l, bound, out),
                            ast::GenericArg::Type(t) => named(t, bound, out),
                            // (An associated type's binding is an output.)
                            ast::GenericArg::Binding { .. } | ast::GenericArg::Const(_) => {}
                        }
                    }
                }
                Some(ast::GenericArgs::Parenthesized { inputs, .. }) => {
                    inputs.iter().for_each(|t| named(t, bound, out))
                }
                None => {}
            }
        }
    }
    let mut predicate = |bounded: Vec<String>, bounds: &[ast::GenericBound]| {
        for b in bounds {
            let ast::GenericBound::Trait {
                path,
                for_lifetimes,
                ..
            } = b
            else {
                continue;
            };
            // What the bound gives: the bounded type, its associated types'
            // bindings, an `Fn`'s result.
            let mut given = bounded.clone();
            for seg in &path.segments {
                match &seg.args {
                    Some(ast::GenericArgs::AngleBracketed { args, .. }) => {
                        for a in args {
                            if let ast::GenericArg::Binding { ty, .. } = a {
                                mentions(ty, &mut given, &mut false);
                            }
                        }
                    }
                    Some(ast::GenericArgs::Parenthesized {
                        output: Some(o), ..
                    }) => mentions(o, &mut given, &mut false),
                    _ => {}
                }
            }
            if given.iter().any(|g| names.contains(g)) {
                named_path(path, for_lifetimes, &mut out);
            }
        }
    };
    for p in &sig.generics.params {
        if let ast::GenericParam::Type { name, bounds, .. } = p {
            predicate(vec![name.name.clone()], bounds);
        }
    }
    for w in &sig.generics.where_clause {
        if let ast::WherePredicate::Bound { ty, bounds, .. } = w {
            let mut bounded = Vec::new();
            mentions(ty, &mut bounded, &mut false);
            predicate(bounded, bounds);
        }
    }
    // `Self::Out`: from any of the parameters' named lifetimes.
    let self_projection = |ty: &ast::Ty| {
        matches!(&ty.kind, TyKind::Path(p)
            if p.segments.len() > 1 && p.segments[0].ident.name == "Self")
    };
    let mut projections = false;
    walk_types(ret, &mut |t| projections |= self_projection(t));
    if projections {
        for p in &sig.params {
            named(&p.ty, &[], &mut out);
        }
    }
    out
}

/// Calls `f` on `ty` and each type in it.
fn walk_types(ty: &ast::Ty, f: &mut dyn FnMut(&ast::Ty)) {
    f(ty);
    match &ty.kind {
        TyKind::Ref { ty, .. }
        | TyKind::Ptr { ty, .. }
        | TyKind::Slice(ty)
        | TyKind::Array { elem: ty, .. } => walk_types(ty, f),
        TyKind::Tuple(ts) => ts.iter().for_each(|t| walk_types(t, f)),
        TyKind::Path(p) => {
            for seg in &p.segments {
                if let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &seg.args {
                    for a in args {
                        if let ast::GenericArg::Type(t) | ast::GenericArg::Binding { ty: t, .. } = a
                        {
                            walk_types(t, f);
                        }
                    }
                }
            }
        }
        TyKind::QualifiedPath { self_ty, .. } => walk_types(self_ty, f),
        _ => {}
    }
}

fn name(l: Option<&ast::Lifetime>) -> Lifetime {
    l.map(|l| l.name.clone()).filter(|n| n != "'_")
}

/// The names a type mentions (each path segment, and what its arguments
/// mention), and whether it names a lifetime outside `Fn(..)` sugar (whose
/// elided lifetimes are the closure's own).
fn mentions(ty: &ast::Ty, names: &mut Vec<String>, lifetime: &mut bool) {
    match &ty.kind {
        TyKind::Path(p) => path_mentions(p, names, lifetime),
        TyKind::QualifiedPath {
            self_ty,
            trait_ref,
            rest,
        } => {
            mentions(self_ty, names, lifetime);
            if let Some(t) = trait_ref {
                path_mentions(t, names, lifetime);
            }
            for s in rest {
                names.push(s.ident.name.clone());
            }
        }
        TyKind::Ref { ty, .. } => {
            *lifetime = true;
            mentions(ty, names, lifetime);
        }
        TyKind::Ptr { ty, .. } | TyKind::Slice(ty) | TyKind::Array { elem: ty, .. } => {
            mentions(ty, names, lifetime)
        }
        TyKind::Tuple(ts) => {
            for t in ts {
                mentions(t, names, lifetime);
            }
        }
        TyKind::FnPtr { inputs, output, .. } => {
            for t in inputs {
                mentions(t, names, &mut false);
            }
            if let Some(o) = output {
                mentions(o, names, &mut false);
            }
        }
        TyKind::ImplTrait(bounds) | TyKind::DynTrait(bounds) => {
            bound_mentions(bounds, names, lifetime)
        }
        TyKind::Never | TyKind::Infer | TyKind::MacroCall(_) => {}
    }
}

fn path_mentions(p: &ast::Path, names: &mut Vec<String>, lifetime: &mut bool) {
    for s in &p.segments {
        names.push(s.ident.name.clone());
        match &s.args {
            Some(ast::GenericArgs::AngleBracketed { args, .. }) => {
                for a in args {
                    match a {
                        ast::GenericArg::Lifetime(_) => *lifetime = true,
                        ast::GenericArg::Type(t) | ast::GenericArg::Binding { ty: t, .. } => {
                            mentions(t, names, lifetime)
                        }
                        ast::GenericArg::Const(_) => {}
                    }
                }
            }
            // `Fn(&T) -> U`: only its result can give what it holds (its
            // arguments are given to it), and its elided lifetimes are its
            // own.
            Some(ast::GenericArgs::Parenthesized {
                output: Some(o), ..
            }) => mentions(o, names, &mut false),
            Some(ast::GenericArgs::Parenthesized { output: None, .. }) | None => {}
        }
    }
}

fn bound_mentions(bounds: &[ast::GenericBound], names: &mut Vec<String>, lifetime: &mut bool) {
    for b in bounds {
        match b {
            ast::GenericBound::Trait { path, .. } => path_mentions(path, names, lifetime),
            ast::GenericBound::Lifetime(_) => *lifetime = true,
        }
    }
}

impl Tables<'_> {
    /// For each of `sig`'s parameters (`self` first), what the result may
    /// get the argument's borrows through, as indexes into `generics` (the
    /// impl's and the function's type parameters, as a call's type
    /// arguments are): `None` for anything, `Some(list)` for an argument of
    /// a type parameter that isn't in the result's type, whose bounds name
    /// no lifetime: only through the type parameters its bounds share with
    /// the result (`f: F` with `F: FnOnce() -> E`, in `ok_or_else`'s
    /// `Result<T, E>`, through `E`; none, if it shares none).
    pub(super) fn result_via(
        &self,
        sig: &ast::FnSig,
        generics: &[String],
    ) -> Vec<Option<Vec<usize>>> {
        let mut out_names = Vec::new();
        if let Some(ret) = &sig.ret {
            mentions(ret, &mut out_names, &mut false);
        }
        self.via_into(sig, generics, |_| out_names.clone())
    }

    /// As [`Self::result_via`], for what an argument may be stored into
    /// through the others (`&mut self`, `&mut Vec<T>`): through the type
    /// parameters its bounds share with them.
    pub(super) fn store_via(
        &self,
        sig: &ast::FnSig,
        generics: &[String],
    ) -> Vec<Option<Vec<usize>>> {
        // Each parameter's names (`self` first, as `Self`).
        let mut each: Vec<Vec<String>> = Vec::new();
        if let Some(sp) = &sig.self_param {
            // `Self` may hold any of the impl's or trait's type parameters
            // (`Vec<T>` in `impl<T> Extend<T> for Vec<T>`).
            let own: Vec<&str> = sig
                .generics
                .params
                .iter()
                .filter_map(|p| match p {
                    ast::GenericParam::Type { name, .. } => Some(name.name.as_str()),
                    _ => None,
                })
                .collect();
            let mut names = vec!["Self".to_owned()];
            names.extend(
                generics
                    .iter()
                    .filter(|g| !own.contains(&g.as_str()))
                    .cloned(),
            );
            if let ast::SelfKind::Explicit(_, ty) = &sp.kind {
                mentions(ty, &mut names, &mut false);
            }
            each.push(names);
        }
        for p in &sig.params {
            let mut names = Vec::new();
            mentions(&p.ty, &mut names, &mut false);
            each.push(names);
        }
        self.via_into(sig, generics, |i| {
            each.iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .flat_map(|(_, n)| n.iter().cloned())
                .collect()
        })
    }

    /// For each parameter (`self` first, as index 0), what it may reach a
    /// place whose type mentions the names `targets` gives for it through
    /// ([`Self::result_via`]).
    fn via_into(
        &self,
        sig: &ast::FnSig,
        generics: &[String],
        targets: impl Fn(usize) -> Vec<String>,
    ) -> Vec<Option<Vec<usize>>> {
        // Each type parameter's bounds, inline and in `where`.
        let bounds_of = |name: &str| -> Vec<&ast::GenericBound> {
            let mut out: Vec<&ast::GenericBound> = Vec::new();
            for p in &sig.generics.params {
                if let ast::GenericParam::Type {
                    name: n, bounds, ..
                } = p
                    && n.name == name
                {
                    out.extend(bounds.iter());
                }
            }
            for w in &sig.generics.where_clause {
                if let ast::WherePredicate::Bound { ty, bounds, .. } = w
                    && let TyKind::Path(p) = &ty.kind
                    && let [seg] = p.segments.as_slice()
                    && seg.args.is_none()
                    && seg.ident.name == name
                {
                    out.extend(bounds.iter());
                }
            }
            out
        };
        let own: Vec<&str> = sig
            .generics
            .params
            .iter()
            .filter_map(|p| match p {
                ast::GenericParam::Type { name, .. } => Some(name.name.as_str()),
                _ => None,
            })
            .collect();
        let mut via = Vec::new();
        if sig.self_param.is_some() {
            via.push(None);
        }
        for p in &sig.params {
            let index = via.len();
            let out_names = targets(index);
            let param = match &p.ty.kind {
                TyKind::Path(path)
                    if let [seg] = path.segments.as_slice()
                        && seg.args.is_none()
                        && own.contains(&seg.ident.name.as_str())
                        && !out_names.contains(&seg.ident.name) =>
                {
                    Some(seg.ident.name.as_str())
                }
                _ => None,
            };
            via.push(param.and_then(|name| {
                let mut names = Vec::new();
                let mut lifetime = false;
                let bounds: Vec<ast::GenericBound> = bounds_of(name).into_iter().cloned().collect();
                bound_mentions(&bounds, &mut names, &mut lifetime);
                if lifetime {
                    return None;
                }
                Some(
                    generics
                        .iter()
                        .enumerate()
                        .filter(|(_, g)| names.contains(g) && out_names.contains(g))
                        .map(|(i, _)| i)
                        .collect(),
                )
            }));
        }
        via
    }
}

/// `ty` with `Self` as `with` (`Option<Self>` in `impl<'a> Lexer<'a>` is
/// `Option<Lexer<'a>>`).
fn replace_self(ty: &ast::Ty, with: &ast::Ty) -> ast::Ty {
    let r = |t: &ast::Ty| replace_self(t, with);
    let kind = match &ty.kind {
        TyKind::Path(p) if p.segments.len() == 1 && p.segments[0].ident.name == "Self" => {
            return with.clone();
        }
        TyKind::Path(p) => {
            let mut p = p.clone();
            for seg in &mut p.segments {
                if let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &mut seg.args {
                    for a in args {
                        if let ast::GenericArg::Type(t) = a {
                            *t = r(t);
                        }
                    }
                }
            }
            TyKind::Path(p)
        }
        TyKind::Ref {
            lifetime,
            mutability,
            ty,
        } => TyKind::Ref {
            lifetime: lifetime.clone(),
            mutability: *mutability,
            ty: Box::new(r(ty)),
        },
        TyKind::Tuple(ts) => TyKind::Tuple(ts.iter().map(r).collect()),
        TyKind::Slice(t) => TyKind::Slice(Box::new(r(t))),
        TyKind::Array { elem, len } => TyKind::Array {
            elem: Box::new(r(elem)),
            len: len.clone(),
        },
        k => k.clone(),
    };
    ast::Ty { kind, ..ty.clone() }
}

impl Tables<'_> {
    /// Records the type parameters of `generics` that a bound can make a
    /// value of from a borrow a body makes: an output of a trait whose
    /// inputs have a lifetime such a borrow can have. `T` in `T:
    /// From<&'a mut i32>` and `T: Extend<&'a i32>` (the bounded type is an
    /// input's output), `T` in `F: FnOnce(&'a mut i32) -> T` (the result)
    /// and in `X: Index<&'a K, Output = T>` (an associated type). Not in
    /// `F: FnOnce(&mut i32) -> T`, whose elided lifetime is the bound's own
    /// (as are `for<'x>`'s), nor in `I: Iterator<Item = &'a T>`: nothing
    /// there takes a borrow in. `'static` isn't a body's borrow's.
    pub(super) fn record_borrow_params(&mut self, generics: &ast::Generics) {
        let mut found: Vec<DefId> = Vec::new();
        let mut predicate = |this: &Self,
                             bounded: &ast::Ty,
                             own: Option<DefId>,
                             bounds: &[ast::GenericBound]| {
            let mut self_lifetime = false;
            let mut self_params = Vec::new();
            this.borrow_walk(bounded, &[], false, &mut self_params, &mut self_lifetime);
            self_params.extend(own);
            for b in bounds {
                let ast::GenericBound::Trait {
                    path,
                    for_lifetimes,
                    ..
                } = b
                else {
                    continue;
                };
                let mut lifetime = self_lifetime;
                let mut inputs = Vec::new();
                let mut outputs = Vec::new();
                for seg in &path.segments {
                    match &seg.args {
                        Some(ast::GenericArgs::AngleBracketed { args, .. }) => {
                            for a in args {
                                match a {
                                    ast::GenericArg::Lifetime(l) => {
                                        lifetime |= counts(l, for_lifetimes, false)
                                    }
                                    ast::GenericArg::Type(t) => this.borrow_walk(
                                        t,
                                        for_lifetimes,
                                        false,
                                        &mut inputs,
                                        &mut lifetime,
                                    ),
                                    ast::GenericArg::Binding { ty, .. } => this.borrow_walk(
                                        ty,
                                        for_lifetimes,
                                        false,
                                        &mut outputs,
                                        &mut false,
                                    ),
                                    ast::GenericArg::Const(_) => {}
                                }
                            }
                        }
                        Some(ast::GenericArgs::Parenthesized {
                            inputs: ins,
                            output,
                            ..
                        }) => {
                            for t in ins {
                                this.borrow_walk(
                                    t,
                                    for_lifetimes,
                                    true,
                                    &mut inputs,
                                    &mut lifetime,
                                );
                            }
                            if let Some(o) = output {
                                this.borrow_walk(o, for_lifetimes, true, &mut outputs, &mut false);
                            }
                        }
                        None => {}
                    }
                }
                if lifetime {
                    found.extend(self_params.iter().copied());
                    found.extend(outputs);
                }
            }
        };
        for p in &generics.params {
            if let ast::GenericParam::Type { name, bounds, .. } = p
                && let Some(def) = self.named(name)
            {
                let unit = ast::Ty {
                    kind: TyKind::Tuple(Vec::new()),
                    span: name.span,
                };
                predicate(self, &unit, Some(def), bounds);
            }
        }
        for w in &generics.where_clause {
            if let ast::WherePredicate::Bound { ty, bounds, .. } = w {
                predicate(self, ty, None, bounds);
            }
        }
        self.borrow_params.extend(found);
    }

    /// The type parameters `ty` names (into `params`), and whether it has a
    /// lifetime a body's borrow can have (`lifetime`). In a function's
    /// arguments (`in_fn`), an elided lifetime is the function's own.
    fn borrow_walk(
        &self,
        ty: &ast::Ty,
        bound: &[ast::Lifetime],
        in_fn: bool,
        params: &mut Vec<DefId>,
        lifetime: &mut bool,
    ) {
        match &ty.kind {
            TyKind::Ref {
                lifetime: l, ty, ..
            } => {
                *lifetime |= match l {
                    Some(l) => counts(l, bound, in_fn),
                    None => !in_fn,
                };
                self.borrow_walk(ty, bound, in_fn, params, lifetime);
            }
            TyKind::Ptr { ty, .. } | TyKind::Slice(ty) | TyKind::Array { elem: ty, .. } => {
                self.borrow_walk(ty, bound, in_fn, params, lifetime)
            }
            TyKind::Tuple(ts) => {
                for t in ts {
                    self.borrow_walk(t, bound, in_fn, params, lifetime);
                }
            }
            TyKind::Path(path) => self.borrow_walk_path(path, bound, in_fn, params, lifetime),
            TyKind::QualifiedPath {
                self_ty, trait_ref, ..
            } => {
                self.borrow_walk(self_ty, bound, in_fn, params, lifetime);
                if let Some(t) = trait_ref {
                    self.borrow_walk_path(t, bound, in_fn, params, lifetime);
                }
            }
            TyKind::FnPtr { inputs, output, .. } => {
                for t in inputs {
                    self.borrow_walk(t, bound, true, params, lifetime);
                }
                if let Some(o) = output {
                    self.borrow_walk(o, bound, true, params, lifetime);
                }
            }
            TyKind::ImplTrait(bounds) | TyKind::DynTrait(bounds) => {
                for b in bounds {
                    match b {
                        ast::GenericBound::Trait { path, .. } => {
                            self.borrow_walk_path(path, bound, in_fn, params, lifetime)
                        }
                        ast::GenericBound::Lifetime(l) => *lifetime |= counts(l, bound, in_fn),
                    }
                }
            }
            TyKind::Never | TyKind::Infer | TyKind::MacroCall(_) => {}
        }
    }

    fn borrow_walk_path(
        &self,
        path: &ast::Path,
        bound: &[ast::Lifetime],
        in_fn: bool,
        params: &mut Vec<DefId>,
        lifetime: &mut bool,
    ) {
        if let Some(first) = path.segments.first()
            && let Some(def) = self.res.use_at(first.ident.span.start)
            && self.res.def(def).kind == DefKind::GenericParam
        {
            params.push(def);
        }
        for seg in &path.segments {
            match &seg.args {
                Some(ast::GenericArgs::AngleBracketed { args, .. }) => {
                    for a in args {
                        match a {
                            ast::GenericArg::Lifetime(l) => *lifetime |= counts(l, bound, in_fn),
                            ast::GenericArg::Type(t) | ast::GenericArg::Binding { ty: t, .. } => {
                                self.borrow_walk(t, bound, in_fn, params, lifetime)
                            }
                            ast::GenericArg::Const(_) => {}
                        }
                    }
                }
                Some(ast::GenericArgs::Parenthesized { inputs, output, .. }) => {
                    for t in inputs {
                        self.borrow_walk(t, bound, true, params, lifetime);
                    }
                    if let Some(o) = output {
                        self.borrow_walk(o, bound, true, params, lifetime);
                    }
                }
                None => {}
            }
        }
        // A struct's lifetime left out (`View` for `View<'a>`), elided.
        if !in_fn
            && let Some(d) = self.path_def(path)
            && self.adt_lifetimes.contains(&d)
            && !path.segments.iter().any(|s| {
                matches!(&s.args, Some(ast::GenericArgs::AngleBracketed { args, .. })
                    if args.iter().any(|a| matches!(a, ast::GenericArg::Lifetime(_))))
            })
        {
            *lifetime = true;
        }
    }
}

/// Whether a body's borrow can have lifetime `l`: not `'static`, nor one
/// of a `for<..>`, nor one elided in a function's arguments.
fn counts(l: &ast::Lifetime, bound: &[ast::Lifetime], in_fn: bool) -> bool {
    l.name != "'static" && !bound.iter().any(|b| b.name == l.name) && !(in_fn && l.name == "'_")
}
