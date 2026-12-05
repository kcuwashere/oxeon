//! Arrays' own functions: `a.map(f)`, `a.each_ref()`, `a.each_mut()` and
//! `std::array::from_fn(f)`. Rust's are generic over the length (`const N:
//! usize`), which the library can't say: the type checker gives the
//! result its length, and MIR builds it (`Vec::__array_map`,
//! `Vec::__array_from_fn`).

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    /// `a.map(f)`, `a.each_ref()` or `a.each_mut()` on an array of `n`
    /// `elem`s: the array it gives. `None` for the other methods.
    #[inline(never)]
    pub(super) fn array_fn(
        &mut self,
        span: Span,
        method: &ast::Ident,
        args: &[ast::Expr],
        elem: &Ty,
        n: u64,
    ) -> Option<Ty> {
        match (method.name.as_str(), args.len()) {
            ("each_ref" | "each_mut", 0) => {
                let mutable = method.name == "each_mut";
                self.array_fns.push((span, ArrayFn::EachRef(mutable)));
                let item = Ty::Ref(mutable, Box::new(elem.clone()));
                Some(Ty::Array(Box::new(item), n))
            }
            // `f` is checked as the argument of a `Vec`'s method that takes
            // the elements and gives a `Vec<U>`; the array is `[U; n]`.
            ("map", 1) => {
                let v = self.t.vec_def?;
                let m = self.t.method(v, "__array_map_type")?;
                self.member_refs.push(Reference {
                    span: method.span,
                    def: m,
                });
                let recv = Ty::Ref(false, Box::new(Ty::Adt(v, vec![elem.clone()])));
                let ret = self.call(m, args, Some(&recv), span);
                let item = match self.shallow(&ret) {
                    Ty::Adt(_, targs) => targs.first().cloned().unwrap_or(Ty::Unknown),
                    _ => Ty::Unknown,
                };
                self.array_fns.push((span, ArrayFn::Map));
                Some(Ty::Array(Box::new(item), n))
            }
            _ => None,
        }
    }

    /// `std::array::from_fn(f)`, whose declared result is `[T; 0]`: `[T;
    /// N]` for the array type expected where it's called (a `let` with its
    /// type, an argument, a result), as rustc infers `N`. Without one, it's
    /// E0284.
    #[inline(never)]
    pub(super) fn array_from_fn_type(&mut self, ret: Ty, span: Span) -> Ty {
        let Ty::Array(elem, _) = &ret else {
            return ret;
        };
        let expected = match &self.call_expected {
            Some((at, t)) if *at == span => Some(self.shallow(t)),
            _ => None,
        };
        match expected {
            Some(Ty::Array(want, n)) => {
                self.unify(elem, &want);
                self.array_fns.push((span, ArrayFn::FromFn));
                Ty::Array(elem.clone(), n)
            }
            _ => {
                let elem = self.describe(&self.finalize(elem));
                self.diagnostics.push(
                    Diagnostic::error(format!("type annotations needed for `[{elem}; _]`"), span)
                        .with_code("E0284")
                        .with_help(
                            "say its length where it goes: `let a: [u32; 4] = std::array::from_fn(..)`",
                        ),
                );
                Ty::Unknown
            }
        }
    }
}
