//! Which of a function's reference parameters its result can borrow from:
//! the lifetimes in its signature, with Rust's elision rules where they're
//! left out. The borrow checker follows a call's loans by it.

use super::*;

/// A lifetime as written: its name, or `None` where it's elided (`&T`,
/// `'_`, or a struct's lifetime parameter left out).
type Lifetime = Option<String>;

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
        let mut output = Vec::new();
        if let Some(ret) = &sig.ret {
            match impl_self {
                Some(s) => self.lifetimes(&replace_self(ret, s), &mut output),
                None => self.lifetimes(ret, &mut output),
            }
        }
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
        // What each lifetime outlives, from `<'a: 'b>` and `where 'a: 'b`.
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
        // `l` and every lifetime it outlives, transitively.
        let outlived = |l: &str| -> Vec<String> {
            let mut out = vec![l.to_owned()];
            let mut i = 0;
            while i < out.len() {
                for (a, b) in &outlives {
                    if *a == out[i] && !out.contains(b) {
                        out.push(b.clone());
                    }
                }
                i += 1;
            }
            out
        };
        inputs
            .iter()
            .enumerate()
            .map(|(i, input)| match input {
                None => true,
                // A `'static` borrow can go anywhere.
                Some(Some(l)) if l == "'static" => true,
                // `'a`, or a lifetime it outlives (`'a: 'b`).
                Some(Some(l)) => outlived(l)
                    .iter()
                    .any(|m| output.iter().any(|o| o.as_deref() == Some(m.as_str()))),
                Some(None) => {
                    let is_self = self_ref && i == 0;
                    output.iter().any(Option::is_none) && (is_self || single)
                }
            })
            .collect()
    }

    /// For a function with a `&mut` parameter (`self` first): whether each
    /// parameter's value may be stored through it (`v.push(x)`). Not a
    /// reference with a lifetime of its own (`fn feed(&mut self, s: &str)`:
    /// `s` lives only for the call).
    pub(super) fn stores_into(&self, sig: &ast::FnSig) -> Option<Vec<bool>> {
        let mut_ref = |ty: &ast::Ty| matches!(&ty.kind, TyKind::Ref { mutability, .. } if *mutability == ast::Mutability::Mut);
        let self_mut = sig
            .self_param
            .as_ref()
            .is_some_and(|sp| matches!(sp.kind, ast::SelfKind::Ref(_, ast::Mutability::Mut)));
        if !self_mut && !sig.params.iter().any(|p| mut_ref(&p.ty)) {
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
    fn lifetimes(&self, ty: &ast::Ty, out: &mut Vec<Lifetime>) {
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
            TyKind::QualifiedPath { self_ty, .. } => self.lifetimes(self_ty, out),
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
            let mut names = vec!["Self".to_owned()];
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
