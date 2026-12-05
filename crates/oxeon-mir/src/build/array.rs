//! Arrays' own functions (`oxeon_types::ArrayFn`): `a.map(f)`,
//! `a.each_ref()`, `a.each_mut()` and `std::array::from_fn(f)`. The type
//! checker gave each its array type; the new array is filled where it is,
//! through its address (`map` and `from_fn` by the library's
//! `Vec::__array_map` and `Vec::__array_from_fn`, generic over the
//! closure), and isn't dropped until it's whole.

use oxeon_types::ArrayFn;

use super::*;

impl Builder<'_> {
    /// `std::array::from_fn(f)`, if `def` is it.
    #[inline(never)]
    pub(super) fn array_from_fn(
        &mut self,
        def: DefId,
        args: &[ast::Expr],
        ty: &Ty,
    ) -> Option<Result<Operand>> {
        if self.res.lang(LangItem::ArrayFromFn) != Some(def) {
            return None;
        }
        Some(self.fill_from_fn(args, ty))
    }

    fn fill_from_fn(&mut self, args: &[ast::Expr], ty: &Ty) -> Result<Operand> {
        let (Ty::Array(elem, n), [f]) = (ty, args) else {
            return Err("builds an array of unknown length with `from_fn`".to_owned());
        };
        let n = Self::array_len(*n)?;
        let f_ty = self.ty(f)?;
        let f = self.expr(f)?;
        let (arr, addr) = self.array_out(ty);
        let def = self.vec_method(self.vec_def()?, "__array_from_fn")?;
        let len = Self::int_const(Ty::Int(IntTy::Usize), n as u128);
        self.call_with(
            def,
            vec![(**elem).clone(), f_ty],
            vec![f, addr, len],
            Ty::Unit,
        );
        Ok(Operand::Copy(Place::local(arr)))
    }

    /// `a.map(f)`, `a.each_ref()` or `a.each_mut()`.
    #[inline(never)]
    pub(super) fn array_fn(
        &mut self,
        receiver: &ast::Expr,
        args: &[ast::Expr],
        ty: Ty,
        span: Span,
    ) -> Result<Operand> {
        match self.types.array_fns.get(&span).copied() {
            Some(ArrayFn::Map) => self.array_map(receiver, args, ty),
            Some(ArrayFn::EachRef(mutable)) => self.each_ref(receiver, mutable, ty),
            _ => Err("calls an array function it doesn't know".to_owned()),
        }
    }

    /// `a.map(f)`: `a` moved into a temporary nothing drops, its elements
    /// moved out one by one into `f`, and what it gives written into the
    /// new array.
    fn array_map(&mut self, receiver: &ast::Expr, args: &[ast::Expr], ty: Ty) -> Result<Operand> {
        let (Ty::Array(out_elem, n), [f]) = (&ty, args) else {
            return Err("maps an array into what isn't one".to_owned());
        };
        // (`(&a).map(f)` copies the array, as Rust's does for `Copy` ones.)
        let mut place = self.place_or_temp(receiver)?;
        let mut arr_ty = self.ty(receiver)?;
        while let Ty::Ref(_, inner) = arr_ty {
            place.projection.push(Projection::Deref);
            arr_ty = *inner;
        }
        let Ty::Array(elem, _) = arr_ty.clone() else {
            return Err("maps what isn't an array".to_owned());
        };
        let n = Self::array_len(*n)?;
        let moved = self.new_local_unscoped(arr_ty.clone(), None);
        self.assign(Place::local(moved), Rvalue::Use(Operand::Copy(place)));
        let r = self.rvalue_temp(
            Ty::Ref(false, Box::new(arr_ty)),
            Rvalue::Ref(false, Place::local(moved)),
        );
        let elements = self.slice_value(
            r,
            Self::int_const(Ty::Int(IntTy::Usize), n as u128),
            (*elem).clone(),
            false,
        );
        let f_ty = self.ty(f)?;
        let f = self.expr(f)?;
        let (out, addr) = self.array_out(&ty);
        let def = self.vec_method(self.vec_def()?, "__array_map")?;
        self.call_with(
            def,
            vec![*elem, (**out_elem).clone(), f_ty],
            vec![elements, f, addr],
            Ty::Unit,
        );
        Ok(Operand::Copy(Place::local(out)))
    }

    /// `a.each_ref()` (`each_mut`): a reference to each element, borrowed
    /// from `a` as `&a[i]` is.
    fn each_ref(&mut self, receiver: &ast::Expr, mutable: bool, ty: Ty) -> Result<Operand> {
        let (place, elem, n, _) = self.array_place(receiver)?;
        let arr_ty = Ty::Array(Box::new(elem.clone()), n);
        let src = self.rvalue_temp(
            Ty::Ref(mutable, Box::new(arr_ty)),
            Rvalue::Ref(mutable, place),
        );
        let out = self.new_local_unscoped(ty, None);
        let r_ty = Ty::Ref(mutable, Box::new(elem.clone()));
        self.fill_elements(out, &r_ty, n, |b, target, i| {
            let r = b.intrinsic_call(
                Intrinsic::ElementRef(elem.clone()),
                vec![src.clone(), i],
                r_ty.clone(),
            );
            b.assign(target, Rvalue::Use(r));
            Ok(())
        })?;
        Ok(Operand::Copy(Place::local(out)))
    }

    /// A new array of type `ty`, which nothing drops until it's filled,
    /// and its address.
    fn array_out(&mut self, ty: &Ty) -> (Local, Operand) {
        let arr = self.new_local_unscoped(ty.clone(), None);
        let r = self.rvalue_temp(
            Ty::Ref(true, Box::new(ty.clone())),
            Rvalue::Ref(true, Place::local(arr)),
        );
        let usize_ty = Ty::Int(IntTy::Usize);
        let addr = self.rvalue_temp(usize_ty.clone(), Rvalue::Cast(r, usize_ty));
        (arr, addr)
    }
}
