//! `Ord`'s provided methods on types that derive or implement it:
//! `a.max(b)`, `a.min(b)`, `v.clamp(lo, hi)`, and by path, `P::max(a, b)`.
//! Numbers have their own; for other types the call is to the library's
//! `std::cmp::max` and `min`, and `std::cmp::__clamp`
//! ([`TypeckResults::call_overrides`]).

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    /// The library's function for `Ord`'s method `name` taking `n`
    /// arguments besides `self`.
    fn ord_fn(&self, name: &str, n: usize) -> Option<DefId> {
        let item = match (name, n) {
            ("max", 1) => LangItem::CmpMax,
            ("min", 1) => LangItem::CmpMin,
            ("clamp", 2) => LangItem::CmpClamp,
            _ => return None,
        };
        self.t.res.lang(item)
    }

    /// Whether `x.name(..)` with `n` arguments, on a value of type `ty`
    /// that has no such method of its own, is `Ord`'s.
    pub(super) fn is_ord_method(&self, name: &str, n: usize, ty: &Ty) -> bool {
        let base = self.deep(ty).strip_refs().clone();
        // `a.max(b)` on an integer whose type comes later (`Ord`'s, as
        // in Rust).
        if let Ty::Infer(v) = base {
            return self.ord_fn(name, n).is_some() && self.vars[v as usize].0 == VarKind::Int;
        }
        self.ord_fn(name, n).is_some()
            && !matches!(base, Ty::Unknown)
            && self.comparable(&base, true)
    }

    /// `x.max(y)` (or `min`, `clamp`), with `x` of type `recv`: the
    /// library's function, called with `x` and the arguments, which are
    /// of `x`'s type. With no `recv`, `P::max(x, y)`: `x` is the first
    /// argument.
    #[inline(never)]
    pub(super) fn ord_method(
        &mut self,
        span: Span,
        name: &str,
        recv: Option<Ty>,
        args: &[ast::Expr],
    ) -> Ty {
        let (t, rest) = match recv {
            Some(t) => (t, args),
            None => (self.expr(&args[0]), &args[1..]),
        };
        let Some(def) = self.ord_fn(name, rest.len()) else {
            return Ty::Unknown;
        };
        for a in rest {
            let at = self.expr(a);
            self.coerce(&at, &t, a.span);
        }
        self.call_type_args.push((span, vec![t.clone()]));
        self.call_overrides.push((span, def));
        t
    }
}
