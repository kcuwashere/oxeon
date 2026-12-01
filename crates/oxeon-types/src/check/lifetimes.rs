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
        inputs
            .iter()
            .enumerate()
            .map(|(i, input)| match input {
                None => true,
                Some(Some(l)) if l == "'static" => {
                    output.iter().any(|o| o.as_deref() == Some("'static"))
                }
                Some(Some(l)) => output.iter().any(|o| o.as_deref() == Some(l.as_str())),
                Some(None) => {
                    let is_self = self_ref && i == 0;
                    output.iter().any(Option::is_none) && (is_self || single)
                }
            })
            .collect()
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
