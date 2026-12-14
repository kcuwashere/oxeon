//! Operators and the traits behind them.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    /// An operator on a struct or enum: a call of its method `name`
    /// (`add`, `add_assign`, `neg`, ...), chosen among the impls by the
    /// other operand's type. `operands` are the method's arguments, `self`
    /// first.
    pub(super) fn operator(
        &mut self,
        name: &str,
        symbol: &str,
        operands: &[(Ty, Span)],
        span: Span,
    ) -> Ty {
        let self_ty = match &operands[0].0 {
            Ty::Ref(true, inner) => (**inner).clone(),
            t => t.clone(),
        };
        let found = self
            .operator_owners(&self_ty)
            .into_iter()
            .find_map(|owner| {
                let methods = self.t.methods_of.get(&owner)?;
                methods.iter().find_map(|&def| {
                    let d = self.t.res.def(def);
                    if d.kind != DefKind::Method || d.name != name {
                        return None;
                    }
                    let (params, ..) = self.t.signature(def)?;
                    let fits = operands
                        .iter()
                        .skip(1)
                        .zip(params.iter().skip(1))
                        .all(|((arg, _), p)| self.could_pass(arg, p));
                    fits.then_some(def)
                })
            });
        let Some(def) = found else {
            let other = operands
                .get(1)
                .map(|(t, _)| format!(" and `{}`", self.describe(t)))
                .unwrap_or_default();
            self.diagnostics.push(
                Diagnostic::error(
                    format!("no `{symbol}` for `{}`{other}", self.describe(&self_ty)),
                    span,
                )
                .with_note(format!(
                    "implement the operator's trait for the type: `impl {} for {} {{ fn {name}(..) }}`",
                    operator_trait(name),
                    self.describe(&self_ty)
                ))
                .with_code("E0369"),
            );
            return Ty::Unknown;
        };
        let Some((params, ret, _, generics)) = self.t.signature(def) else {
            return Ty::Unknown;
        };
        let map = self.instantiate(&generics);
        for ((arg, arg_span), param) in operands.iter().zip(&params) {
            self.coerce(arg, &param.subst(&map), *arg_span);
        }
        self.call_type_args
            .push((span, generics.iter().map(|g| map[g].clone()).collect()));
        self.member_refs.push(Reference { span, def });
        self.operator_methods.push((span, def));
        ret.subst(&map)
    }

    pub(super) fn binary(
        &mut self,
        op: BinaryOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        span: Span,
    ) -> Ty {
        let l = self.expr(lhs);
        let r = self.expr(rhs);
        match op {
            BinaryOp::And | BinaryOp::Or => {
                self.coerce(&l, &Ty::Bool, lhs.span);
                self.coerce(&r, &Ty::Bool, rhs.span);
                Ty::Bool
            }
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge => {
                // `s == &[1, 2]`: the array (or `Vec`) as a slice.
                for (a, b, side) in [(&l, &r, rhs), (&r, &l, lhs)] {
                    let (a, b) = (self.shallow(a), self.shallow(b));
                    if let (Ty::Ref(_, ai), Ty::Ref(..)) = (&a, &b)
                        && let Ty::Slice(elem) = self.shallow(ai)
                        && matches!(self.shallow(b.strip_refs()), Ty::Array(..) | Ty::Adt(..))
                        && matches!(b, Ty::Ref(_, ref bi) if !matches!(**bi, Ty::Ref(..)))
                    {
                        let want = Ty::Ref(false, Box::new(Ty::Slice(elem)));
                        self.coerce(&b, &want, side.span);
                    }
                }
                let (l, r) = (
                    self.shallow(&l).strip_refs().clone(),
                    self.shallow(&r).strip_refs().clone(),
                );
                let r = if let (Ty::Slice(_), Ty::Array(t, _)) = (&l, &r) {
                    Ty::Slice(t.clone())
                } else {
                    r
                };
                let l = if let (Ty::Array(t, _), Ty::Slice(_)) = (&l, &r) {
                    Ty::Slice(t.clone())
                } else {
                    l
                };
                // `name == "bob"`: a `String` compares with text.
                if self.is_text_pair(&l, &r) {
                    self.compare_checks.push((span, Ty::Str, op));
                    return Ty::Bool;
                }
                // `os_str == "txt"`: an `impl PartialEq<str> for OsStr`.
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne)
                    && !self.could_pass(&r, &l)
                    && let Some((def, other)) = self.eq_method(&l, &r)
                {
                    self.unify(&r, &other);
                    self.member_refs.push(Reference { span, def });
                    self.eq_methods.push((span, def));
                    return Ty::Bool;
                }
                if !self.unify(&l, &r) {
                    self.mismatch(&l, &r, rhs.span);
                }
                // A type with more than one `eq` (`PartialEq` and
                // `PartialEq<str>`): the one for its own type.
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne)
                    && self.eq_methods_of(&l).len() > 1
                    && let Some((def, _)) = self.eq_method(&l, &l)
                {
                    self.member_refs.push(Reference { span, def });
                    self.eq_methods.push((span, def));
                    return Ty::Bool;
                }
                self.compare_checks.push((span, l, op));
                Ty::Bool
            }
            _ if self.has_operator_impls(&l, &r) => {
                let name = operator_name(op).unwrap_or("");
                self.operator(name, op.symbol(), &[(l, lhs.span), (r, rhs.span)], span)
            }
            BinaryOp::Shl | BinaryOp::Shr => self.shallow(&l).strip_refs().clone(),
            _ => {
                // Arithmetic and bit operators: both sides the same numeric
                // type (Rust also allows references to numbers).
                let (l, r) = (
                    self.shallow(&l).strip_refs().clone(),
                    self.shallow(&r).strip_refs().clone(),
                );
                if !self.unify(&l, &r) {
                    self.mismatch(&l, &r, span);
                    return Ty::Unknown;
                }
                match self.shallow(&l) {
                    Ty::Unknown => r,
                    l => l,
                }
            }
        }
    }

    /// The `eq` methods of `ty`'s type (its `impl PartialEq`s).
    fn eq_methods_of(&self, ty: &Ty) -> Vec<DefId> {
        self.operator_owners(ty)
            .into_iter()
            .flat_map(|owner| self.t.methods_of.get(&owner).cloned().unwrap_or_default())
            .filter(|&def| {
                let d = self.t.res.def(def);
                d.kind == DefKind::Method && d.name == "eq"
            })
            .collect()
    }

    /// The `eq` of `l`'s type that compares with an `r` (from an
    /// `impl PartialEq<R> for L`), and the type its `other` points to: one
    /// for `r`'s very type first, else one `r` could be (an integer
    /// literal for `i32`).
    fn eq_method(&self, l: &Ty, r: &Ty) -> Option<(DefId, Ty)> {
        let r = self.shallow(r);
        let candidates: Vec<(DefId, Ty)> = self
            .eq_methods_of(l)
            .into_iter()
            .filter_map(|def| {
                let (params, ..) = self.t.signature(def)?;
                let Ty::Ref(_, other) = params.get(1)? else {
                    return None;
                };
                Some((def, (**other).clone()))
            })
            .collect();
        let deep = self.deep(&r);
        candidates
            .iter()
            .find(|(_, other)| *other == deep)
            .or_else(|| {
                let fits: Vec<_> = candidates
                    .iter()
                    .filter(|(_, other)| self.could_pass(&r, other))
                    .collect();
                // (Only if it's the one.)
                match fits[..] {
                    [one] => Some(one),
                    _ => None,
                }
            })
            .cloned()
    }

    /// Whether an operator on these operands is a method call: one of them
    /// is a struct or enum (`Vec3 + Vec3`, or `f32 * Vec3`).
    pub(super) fn has_operator_impls(&self, l: &Ty, r: &Ty) -> bool {
        // (Through references too: `&a + &b` with `impl Add<&V> for &V`.)
        let adt = |t: &Ty| matches!(self.deep(t).strip_refs(), Ty::Adt(..));
        adt(l) || adt(r)
    }

    /// The type an operator method may be on, for a left-hand operand of
    /// type `ty`: its struct or enum, or its primitive type (a float
    /// literal could be either float type).
    /// `c[i]` on a struct or enum with `Index`: `*Index::index(&c, i)`, the
    /// impl chosen by the index's type (`Index<usize>` and `Index<(usize,
    /// usize)>` side by side). Its `IndexMut::index_mut`, if it has one, is
    /// what a written place calls. `None` without an `index`.
    pub(super) fn index_op(
        &mut self,
        base: &Ty,
        idx: &Ty,
        span: Span,
        idx_span: Span,
    ) -> Option<Ty> {
        let find = |cx: &Self, name: &str| {
            cx.operator_owners(base).into_iter().find_map(|owner| {
                cx.t.methods_of.get(&owner)?.iter().copied().find(|&def| {
                    let d = cx.t.res.def(def);
                    d.kind == DefKind::Method
                        && d.name == name
                        && cx.t.signature(def).is_some_and(|(params, ..)| {
                            params.len() == 2 && cx.could_pass(idx, &params[1])
                        })
                })
            })
        };
        let index = find(self, "index")?;
        let mutable = find(self, "index_mut");
        let mut out = Ty::Unknown;
        for (def, m) in std::iter::once((index, false)).chain(mutable.map(|d| (d, true))) {
            let (params, ret, _, generics) = self.t.signature(def)?;
            let map = self.instantiate(&generics);
            let receiver = Ty::Ref(m, Box::new(base.clone()));
            self.coerce(&receiver, &params[0].subst(&map), span);
            self.coerce(idx, &params[1].subst(&map), idx_span);
            let args: Vec<Ty> = generics.iter().map(|g| map[g].clone()).collect();
            if m {
                self.index_muts.push((span, def, args));
            } else {
                self.call_type_args.push((span, args));
                self.operator_methods.push((span, def));
                out = match self.deep(&ret.subst(&map)) {
                    Ty::Ref(_, inner) => *inner,
                    _ => Ty::Unknown,
                };
            }
        }
        Some(out)
    }

    /// The method `name` of `owner`'s values, for a call on `recv`: with
    /// impls for both the type and a reference to it (`IntoIterator for
    /// HashMap` and `for &HashMap`), the one whose `Self` is the receiver's
    /// type, as Rust's method lookup finds it: `(&map).into_iter()` gives
    /// references, `map.into_iter()` the entries.
    pub(super) fn method_for_receiver(&self, owner: DefId, name: &str, recv: &Ty) -> Option<DefId> {
        // (Only methods taking `self`: a method call doesn't see an
        // associated function without it.)
        let first = self.t.method_with_self(owner, name)?;
        let mut candidates: Vec<DefId> = self
            .t
            .methods_of
            .get(&owner)
            .into_iter()
            .flatten()
            .copied()
            .filter(|d| {
                let def = self.t.res.def(*d);
                def.kind == DefKind::Method && def.name == name && self.t.has_self(*d)
            })
            .collect();
        // Impls for different instances of the type (`impl Input<Key>` and
        // `impl Input<Mouse>`, each with `pressed`): the one whose `Self`
        // the receiver is, once its type is known that far.
        let deref = |mut t: Ty| {
            while let Ty::Ref(_, inner) = t {
                t = *inner;
            }
            t
        };
        let recv_base = deref(self.deep(recv));
        let fitting: Vec<DefId> = candidates
            .iter()
            .copied()
            .filter(|d| {
                self.t.fns.get(d).is_some_and(|i| {
                    crate::check::match_ty(
                        &deref(i.self_ty.clone()),
                        &recv_base,
                        &mut HashMap::default(),
                    )
                })
            })
            .collect();
        if !fitting.is_empty() && fitting.len() < candidates.len() {
            candidates = fitting;
        }
        let first = match candidates.first() {
            Some(&c) if !candidates.contains(&first) => c,
            _ => first,
        };
        if candidates.len() < 2 {
            return Some(first);
        }
        let impl_ref = |d: &DefId| match self.t.fns.get(d).map(|i| &i.self_ty) {
            Some(Ty::Ref(m, _)) => Some(*m),
            _ => None,
        };
        let want = match self.deep(recv) {
            Ty::Ref(m, _) => Some(m),
            _ => None,
        };
        candidates
            .into_iter()
            .find(|d| impl_ref(d) == want)
            .or(Some(first))
    }

    pub(super) fn operator_owners(&self, ty: &Ty) -> Vec<DefId> {
        match self.shallow(ty) {
            Ty::Adt(d, _) => vec![d],
            Ty::Ref(_, inner) => self.operator_owners(&inner),
            Ty::Infer(v) if self.vars[v as usize].0 == VarKind::Float => {
                [FloatTy::F32, FloatTy::F64]
                    .iter()
                    .filter_map(|f| self.t.primitive(&Ty::Float(*f)))
                    .collect()
            }
            t => self.t.primitive(&t).into_iter().collect(),
        }
    }
}

/// The method a binary operator calls on a struct or enum (`+` is
/// `Add::add`).
pub(super) fn operator_name(op: BinaryOp) -> Option<&'static str> {
    Some(match op {
        BinaryOp::Add => "add",
        BinaryOp::Sub => "sub",
        BinaryOp::Mul => "mul",
        BinaryOp::Div => "div",
        BinaryOp::Rem => "rem",
        BinaryOp::BitAnd => "bitand",
        BinaryOp::BitOr => "bitor",
        BinaryOp::BitXor => "bitxor",
        BinaryOp::Shl => "shl",
        BinaryOp::Shr => "shr",
        _ => return None,
    })
}

/// The trait of an operator method (`add` is `Add`, `add_assign` is
/// `AddAssign`).
pub(super) fn operator_trait(method: &str) -> String {
    let (base, assign) = match method.strip_suffix("_assign") {
        Some(b) => (b, "Assign"),
        None => (method, ""),
    };
    let base = match base {
        "bitand" => "BitAnd".to_owned(),
        "bitor" => "BitOr".to_owned(),
        "bitxor" => "BitXor".to_owned(),
        b => {
            let mut c = b.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        }
    };
    format!("{base}{assign}")
}
