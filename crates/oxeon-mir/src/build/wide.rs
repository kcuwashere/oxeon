//! 128-bit integers: WebAssembly has no number that wide, so a `u128` or
//! `i128` is two `u64`s in memory, and an operator on one is a call of the
//! library's method for it (`a + b` is `a.__u128_add(b)`, `x as f64` is
//! `x.__u128_to_f64()`; see `library/core/wide.ox`). A float's `%` is a
//! call too (`a.__f64_rem(b)`, in `library/core/libm.ox`).

use super::*;
use crate::place_ty_in;

fn is_wide(ty: &Ty) -> bool {
    matches!(ty, Ty::Int(IntTy::I128 | IntTy::U128))
}

/// The prefix of the library's methods for a 128-bit type.
fn prefix(ty: &Ty) -> &'static str {
    match ty {
        Ty::Int(IntTy::I128) => "__i128_",
        _ => "__u128_",
    }
}

fn is_signed(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Int(IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64 | IntTy::Isize | IntTy::I128)
    )
}

impl Builder<'_> {
    pub(super) fn operand_type(&self, op: &Operand) -> Ty {
        match op {
            Operand::Copy(p) => place_ty_in(&self.locals, p),
            Operand::Const(c) => c.ty.clone(),
        }
    }

    /// The value `rvalue` gives when it's an operation on a 128-bit
    /// integer (or makes one): the result of the library's method for it.
    pub(super) fn wide_operation(&mut self, place: &Place, rvalue: &Rvalue) -> Option<Operand> {
        let dest = place_ty_in(&self.locals, place);
        match rvalue {
            Rvalue::Binary(op, a, b) => {
                let (ta, tb) = (self.operand_type(a), self.operand_type(b));
                // A float's `%`, which WebAssembly has no instruction for:
                // the library's `fmod`.
                if let (BinaryOp::Rem, Ty::Float(f)) = (op, &ta) {
                    let name = match f {
                        oxeon_types::FloatTy::F32 => "__f32_rem",
                        oxeon_types::FloatTy::F64 => "__f64_rem",
                    };
                    return Some(self.library_method_call(name, vec![a.clone(), b.clone()], dest));
                }
                if !is_wide(&ta) && !is_wide(&tb) {
                    return None;
                }
                let shift = matches!(op, BinaryOp::Shl | BinaryOp::Shr);
                let u32_ty = Ty::Int(IntTy::U32);
                // `x << n` with a 128-bit `n`: the amount, narrowed.
                if !is_wide(&ta) {
                    let n = self.wide_narrow(b, &tb, &u32_ty);
                    return Some(self.rvalue_temp(dest, Rvalue::Binary(*op, a.clone(), n)));
                }
                // `x << n`: inline once the amount is a `u32`.
                if shift {
                    if tb == u32_ty {
                        return None;
                    }
                    let n = self.wide_narrow(b, &tb, &u32_ty);
                    return Some(self.rvalue_temp(dest, Rvalue::Binary(*op, a.clone(), n)));
                }
                let name = match op {
                    // Done inline by code generation (`emit/wide.rs`).
                    BinaryOp::Add
                    | BinaryOp::Mul
                    | BinaryOp::Shl
                    | BinaryOp::Shr
                    | BinaryOp::Sub
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
                    | BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge => return None,
                    BinaryOp::Div => "div",
                    BinaryOp::Rem => "rem",
                    BinaryOp::And | BinaryOp::Or => return None,
                };
                Some(self.wide_call(&ta, name, vec![a.clone(), b.clone()], dest))
            }
            // `-x` and `!x` are done inline by code generation, as above.
            Rvalue::Cast(a, to) => {
                let from = self.operand_type(a);
                if !is_wide(&from) && !is_wide(to) {
                    return None;
                }
                // Between integers, inline (`emit/wide.rs`); a float's is
                // the library's.
                if !matches!(from, Ty::Float(_)) && !matches!(to, Ty::Float(_)) {
                    return None;
                }
                Some(self.wide_cast(a, &from, to))
            }
            _ => None,
        }
    }

    /// `a as to`, where one of them is 128 bits wide.
    fn wide_cast(&mut self, a: &Operand, from: &Ty, to: &Ty) -> Operand {
        let (u64_ty, i64_ty, f64_ty) = (
            Ty::Int(IntTy::U64),
            Ty::Int(IntTy::I64),
            Ty::Float(oxeon_types::FloatTy::F64),
        );
        if is_wide(from) {
            return match to {
                t if t == from => a.clone(),
                t if is_wide(t) => {
                    let name = if matches!(to, Ty::Int(IntTy::I128)) {
                        "to_i128"
                    } else {
                        "to_u128"
                    };
                    self.wide_call(from, name, vec![a.clone()], to.clone())
                }
                Ty::Float(oxeon_types::FloatTy::F32) => {
                    self.wide_call(from, "to_f32", vec![a.clone()], to.clone())
                }
                Ty::Float(_) => self.wide_call(from, "to_f64", vec![a.clone()], to.clone()),
                _ => self.wide_narrow(a, from, to),
            };
        }
        // Into a 128-bit integer.
        match from {
            Ty::Float(f) => {
                let x = if *f == oxeon_types::FloatTy::F64 {
                    a.clone()
                } else {
                    self.rvalue_temp(f64_ty.clone(), Rvalue::Cast(a.clone(), f64_ty))
                };
                self.wide_call(to, "from_f64", vec![x], to.clone())
            }
            t if is_signed(t) => {
                let x = if *t == i64_ty {
                    a.clone()
                } else {
                    self.rvalue_temp(i64_ty.clone(), Rvalue::Cast(a.clone(), i64_ty))
                };
                self.wide_call(to, "from_i64", vec![x], to.clone())
            }
            t => {
                let x = if *t == u64_ty {
                    a.clone()
                } else {
                    self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(a.clone(), u64_ty))
                };
                self.wide_call(to, "from_u64", vec![x], to.clone())
            }
        }
    }

    /// `a` (of type `from`) as the narrower integer `to`: a 128-bit one's
    /// low half, cast.
    fn wide_narrow(&mut self, a: &Operand, from: &Ty, to: &Ty) -> Operand {
        if from == to {
            return a.clone();
        }
        if !is_wide(from) {
            return self.rvalue_temp(to.clone(), Rvalue::Cast(a.clone(), to.clone()));
        }
        let u64_ty = Ty::Int(IntTy::U64);
        let lo = self.wide_call(from, "lo", vec![a.clone()], u64_ty.clone());
        if *to == u64_ty {
            lo
        } else {
            self.rvalue_temp(to.clone(), Rvalue::Cast(lo, to.clone()))
        }
    }

    /// A call of the library's method `name` for the 128-bit type `ty`.
    /// Whether `a * b` overflows, for 128-bit `a` and `b` of type `ty`.
    pub(super) fn wide_mul_overflows(&mut self, ty: &Ty, a: Operand, b: Operand) -> Operand {
        self.wide_call(ty, "mul_overflows", vec![a, b], Ty::Bool)
    }

    fn wide_call(&mut self, ty: &Ty, name: &str, args: Vec<Operand>, ret: Ty) -> Operand {
        let full = format!("{}{name}", prefix(ty));
        self.library_method_call(&full, args, ret)
    }

    /// A call of the library's method `full`, which the compiler calls
    /// for an operator.
    fn library_method_call(&mut self, full: &str, args: Vec<Operand>, ret: Ty) -> Operand {
        let def = self
            .res
            .defs
            .iter()
            .position(|d| d.name == full && d.kind == DefKind::Method)
            .map(|i| DefId(i as u32))
            .unwrap_or_else(|| panic!("the library has `{full}`"));
        self.call_with(def, Vec::new(), args, ret)
    }
}
