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
                .with_code("no_operator_impl"),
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
                if !self.unify(&l, &r) {
                    self.mismatch(&l, &r, rhs.span);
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

    /// Whether an operator on these operands is a method call: one of them
    /// is a struct or enum (`Vec3 + Vec3`, or `f32 * Vec3`).
    pub(super) fn has_operator_impls(&self, l: &Ty, r: &Ty) -> bool {
        matches!(self.shallow(l), Ty::Adt(..)) || matches!(self.shallow(r), Ty::Adt(..))
    }

    /// The type an operator method may be on, for a left-hand operand of
    /// type `ty`: its struct or enum, or its primitive type (a float
    /// literal could be either float type).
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
