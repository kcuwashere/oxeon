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
    pub(super) fn result_borrows(&self, sig: &ast::FnSig) -> Vec<bool> {
        let mut output = Vec::new();
        if let Some(ret) = &sig.ret {
            self.lifetimes(ret, &mut output);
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

fn name(l: Option<&ast::Lifetime>) -> Lifetime {
    l.map(|l| l.name.clone()).filter(|n| n != "'_")
}
