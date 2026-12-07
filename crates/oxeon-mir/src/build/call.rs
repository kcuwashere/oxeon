//! Calls: functions, methods and the library's collections' methods.

use super::*;

impl Builder<'_> {
    /// A call; `span` is the call expression's (for its type arguments).
    pub(super) fn call(
        &mut self,
        func: DefId,
        args: Vec<Operand>,
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Operand {
        let type_args = self
            .types
            .call_type_args
            .get(&span)
            .map(|args| {
                args.iter()
                    .map(|t| self.types.normalize(&t.subst(&self.subst)))
                    .collect()
            })
            .unwrap_or_default();
        // A method call is made at its name (where a panic in a
        // `#[track_caller]` method points).
        let Some(name) = self.method_names.get(&span) else {
            return self.call_with(func, type_args, args, ty);
        };
        let at = oxeon_diagnostics::Span::new(name.start, span.end);
        let saved = std::mem::replace(&mut self.span, at);
        let r = self.call_with(func, type_args, args, ty);
        self.span = saved;
        r
    }

    /// A call with these type arguments.
    pub(super) fn call_with(
        &mut self,
        func: DefId,
        type_args: Vec<Ty>,
        args: Vec<Operand>,
        ty: Ty,
    ) -> Operand {
        let never = ty == Ty::Never;
        let dest = self.temp(ty);
        let target = (!never).then(|| self.new_block());
        self.terminate(Terminator::Call {
            func,
            type_args,
            args,
            dest: Place::local(dest),
            target,
        });
        match target {
            Some(t) => self.current = t,
            None => self.unreachable_continuation(),
        }
        Operand::Copy(Place::local(dest))
    }

    /// A method of the prelude's struct `owner`, by name.
    pub(super) fn method_of(&self, owner: DefId, name: &str) -> Result<DefId> {
        self.res
            .defs
            .iter()
            .position(|d| d.parent == Some(owner) && d.name == name)
            .map(|i| DefId(i as u32))
            .ok_or_else(|| {
                format!(
                    "uses `{}::{name}`, which is missing",
                    self.res.def(owner).name
                )
            })
    }

    /// The type's own method `name` (from an `impl PartialEq` or `impl
    /// PartialOrd` written by hand), if it has one.
    pub(super) fn own_method(&self, ty: &Ty, name: &str) -> Option<DefId> {
        match ty {
            Ty::Adt(d, _) => self.method_of(*d, name).ok(),
            // A box of a struct or enum: the library's impl for `Box` (its
            // `clone`, `eq`), which a type that holds itself is cloned and
            // compared through, call by call.
            Ty::Box(inner) if matches!(**inner, Ty::Adt(..)) => {
                self.method_of(self.res.lang(LangItem::Box)?, name).ok()
            }
            _ => None,
        }
    }

    /// The type arguments a method of the impl `imp` takes for values of
    /// `ty` (the impl's parameters, matched against `ty`'s arguments).
    pub(super) fn impl_type_args(imp: &oxeon_types::TraitImpl, ty: &Ty) -> Vec<Ty> {
        let mut map = oxeon_types::fast::HashMap::default();
        if !oxeon_types::check::match_ty(&imp.self_ty, ty, &mut map) {
            return Vec::new();
        }
        imp.generics
            .iter()
            .map(|g| map.get(g).cloned().unwrap_or(Ty::Unknown))
            .collect()
    }

    /// `rand::random_range(low..high)` (or `low..=high`): ranges are only
    /// values in `for` loops so far, so the call takes the range apart and
    /// calls `rand::sample_between(low, high, inclusive)`.
    pub(super) fn random_range(
        &mut self,
        def: DefId,
        args: &[ast::Expr],
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Option<Result<Operand>> {
        if self.res.lang(LangItem::RandomRange) != Some(def) {
            return None;
        }
        let sample = self.res.lang(LangItem::SampleBetween)?;
        Some((|| {
            let [arg] = args else {
                return Err("calls `random_range` without a range".to_owned());
            };
            let ExprKind::Range {
                start: Some(low),
                end: Some(high),
                inclusive,
            } = &arg.kind
            else {
                return Err(
                    "passes `random_range` a range that isn't written in the call (`random_range(a..b)`)"
                        .to_owned(),
                );
            };
            let low = self.expr(low)?;
            let high = self.expr(high)?;
            let inclusive = Self::int_const(Ty::Bool, u128::from(*inclusive));
            Ok(self.call(sample, vec![low, high, inclusive], ty, span))
        })())
    }

    /// A prelude method of `Vec` (`elements_eq`, `elements_cmp`, `clone`).
    pub(super) fn vec_method(&self, vec_def: DefId, name: &str) -> Result<DefId> {
        self.res
            .defs
            .iter()
            .position(|d| d.parent == Some(vec_def) && d.name == name)
            .map(|i| DefId(i as u32))
            .ok_or_else(|| format!("uses `Vec::{name}`, which is missing"))
    }

    /// Calls `Vec::name(&a, &b)` (or `(&a)` with no `b`) on lists of type `ty`.
    pub(super) fn vec_call(
        &mut self,
        name: &str,
        a: Place,
        b: Option<Place>,
        ty: &Ty,
        ret: Ty,
    ) -> Result<Operand> {
        let Ty::Adt(vec_def, args) = ty else {
            return Err("uses a list it can't take apart".to_owned());
        };
        let def = self.vec_method(*vec_def, name)?;
        let r = Ty::Ref(false, Box::new(ty.clone()));
        let mut ops = vec![self.rvalue_temp(r.clone(), Rvalue::Ref(false, a))];
        if let Some(b) = b {
            ops.push(self.rvalue_temp(r, Rvalue::Ref(false, b)));
        }
        Ok(self.call_with(def, args.clone(), ops, ret))
    }

    /// `str`'s method `name`.
    pub(super) fn str_method(&self, name: &str) -> Result<DefId> {
        let str_def = self
            .res
            .defs
            .iter()
            .position(|d| d.kind == DefKind::Primitive && d.name == "str")
            .map(|i| DefId(i as u32))
            .ok_or("uses `str`'s methods, which are missing")?;
        self.method_of(str_def, name)
    }

    /// `a.name(b)` for the `&str`s in two places (`eq_str`, `cmp_str`).
    pub(super) fn str_call(&mut self, name: &str, a: Place, b: Place, ret: Ty) -> Result<Operand> {
        let def = self.str_method(name)?;
        Ok(self.call_with(
            def,
            Vec::new(),
            vec![Operand::Copy(a), Operand::Copy(b)],
            ret,
        ))
    }

    /// Calls `Vec::name(&a, &b)` on the elements of the slices in `a` and
    /// `b` (`elements_eq`, `elements_cmp`).
    pub(super) fn slice_call(
        &mut self,
        name: &str,
        a: Place,
        b: Place,
        elem: &Ty,
        ret: Ty,
    ) -> Result<Operand> {
        let usize_ty = Ty::Int(IntTy::Usize);
        let mut views = Vec::new();
        for p in [a, b] {
            let ptr = Operand::Copy(Self::field_place(&p, "ptr", usize_ty.clone()));
            let len = Operand::Copy(Self::field_place(&p, "len", usize_ty.clone()));
            views.push(self.vec_view(ptr, len, elem, false)?);
        }
        let def = self.vec_method(self.vec_def()?, name)?;
        Ok(self.call_with(def, vec![elem.clone()], views, ret))
    }

    /// `arr.method(..)` or `s.method(..)` on a slice: `Vec`'s method, on a
    /// `Vec` that shares the elements (never grown, nor dropped).
    pub(super) fn array_method(
        &mut self,
        receiver: &ast::Expr,
        method: &ast::Ident,
        args: &[ast::Expr],
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Result<Operand> {
        let mutable = matches!(
            method.name.as_str(),
            "sort"
                | "sort_unstable"
                | "sort_by_key"
                | "reverse"
                | "swap"
                | "iter_mut"
                | "first_mut"
                | "last_mut"
                | "get_mut"
                | "get_unchecked_mut"
                | "sort_by"
                | "sort_unstable_by"
                | "sort_unstable_by_key"
                | "fill"
                | "fill_with"
                | "copy_from_slice"
                | "rotate_left"
                | "rotate_right"
                | "sort_by_cached_key"
                | "select_nth_unstable"
        );
        // `arr.into_iter()`: the array moved into a `Vec` of its own, which
        // hands its elements out, as Rust's takes the array by value. (So
        // the array doesn't drop them too, and what they borrow is all they
        // borrow: a view of the array would borrow it.)
        if method.name == "into_iter"
            && let Ty::Array(..) = self.ty(receiver)?
        {
            let arr_ty = self.ty(receiver)?;
            let arr = self.expr(receiver)?;
            let vec = self.array_value_to_vec(arr, arr_ty)?;
            let def = self
                .types
                .member_refs
                .iter()
                .find(|r| r.span == method.span)
                .map(|r| r.def)
                .ok_or("calls an array method it can't find")?;
            return Ok(self.call(def, vec![vec], ty, span));
        }
        // `c.len()` on a `Cow<[T]>`: the slice it dereferences to.
        let (ptr, len, elem) = match self.deref_steps(method.span) {
            Some(steps) => self.seq_parts_through(receiver, &steps, mutable)?,
            None => self.seq_parts(receiver, mutable)?,
        };
        // `into_iter` takes the `Vec` itself.
        let view = if method.name == "into_iter" {
            self.vec_value(ptr, len, &elem)?
        } else {
            self.vec_view(ptr, len, &elem, mutable)?
        };
        if method.name == "to_vec" || method.name == "to_owned" {
            let def = self.vec_method(self.vec_def()?, "to_vec")?;
            return Ok(self.call_with(def, vec![elem], vec![view], ty));
        }
        let def = self
            .types
            .member_refs
            .iter()
            .find(|r| r.span == method.span)
            .map(|r| r.def)
            .ok_or("calls an array method it can't find")?;
        let mut ops = vec![view];
        for a in args {
            ops.push(self.expr(a)?);
        }
        Ok(self.call(def, ops, ty, span))
    }
}
