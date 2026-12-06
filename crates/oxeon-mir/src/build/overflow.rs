//! Integer overflow, checked as Rust's debug builds check it: `+`, `-`,
//! `*`, `-x` and the shifts panic (`attempt to add with overflow`) where
//! the program's arithmetic overflows (see `Context::overflow_checks`), and
//! wrap where it isn't checked, as release builds do. `MIN / -1` and
//! `MIN % -1` panic either way, as in Rust.

use super::*;

/// How many bits an integer type has, and whether it's signed.
fn int_info(it: IntTy) -> (u32, bool) {
    match it {
        IntTy::I8 => (8, true),
        IntTy::I16 => (16, true),
        IntTy::I32 | IntTy::Isize => (32, true),
        IntTy::I64 => (64, true),
        IntTy::I128 => (128, true),
        IntTy::U8 => (8, false),
        IntTy::U16 => (16, false),
        IntTy::U32 | IntTy::Usize => (32, false),
        IntTy::U64 => (64, false),
        IntTy::U128 => (128, false),
    }
}

/// The smallest value of a signed type of `bits` bits, as constants hold
/// it (sign-extended).
fn signed_min(bits: u32) -> u128 {
    if bits == 128 {
        i128::MIN as u128
    } else {
        (-(1i128 << (bits - 1))) as u128
    }
}

/// An integer constant's value.
fn const_int(o: &Operand) -> Option<u128> {
    match o {
        Operand::Const(Constant {
            value: ConstValue::Int(v),
            ..
        }) => Some(*v),
        _ => None,
    }
}

/// What the panic says when `op` overflows.
fn message(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "attempt to add with overflow",
        BinaryOp::Sub => "attempt to subtract with overflow",
        BinaryOp::Mul => "attempt to multiply with overflow",
        BinaryOp::Div => "attempt to divide with overflow",
        BinaryOp::Rem => "attempt to calculate the remainder with overflow",
        BinaryOp::Shl => "attempt to shift left with overflow",
        _ => "attempt to shift right with overflow",
    }
}

impl Builder<'_> {
    /// Whether arithmetic written at `span` panics on overflow.
    fn checks_overflow(&self, span: Span) -> bool {
        match self.overflow {
            None => false,
            Some((own, inherit)) => {
                span.start < own
                    || inherit
                        .iter()
                        .any(|s| s.start <= span.start && span.end <= s.end)
            }
        }
    }

    fn bool_temp(&mut self, op: BinaryOp, a: Operand, b: Operand) -> Operand {
        self.rvalue_temp(Ty::Bool, Rvalue::Binary(op, a, b))
    }

    /// The program's `a op b` (at `span`), of type `ty`: for integers,
    /// checked for overflow as Rust checks it.
    pub(super) fn arith_op(
        &mut self,
        op: BinaryOp,
        a: Operand,
        b: Operand,
        ty: Ty,
        span: Span,
    ) -> Operand {
        let Ty::Int(it) = ty else {
            return self.rvalue_temp(ty, Rvalue::Binary(op, a, b));
        };
        let (bits, signed) = int_info(it);
        let checked = self.checks_overflow(span);
        let int = |v: u128| Self::int_const(ty.clone(), v);
        match op {
            // `MIN / -1` and `MIN % -1`, checked or not (dividing by zero
            // traps, which the host reports as Rust's panic).
            // A constant divisor other than -1 can't overflow (`n % 2`).
            BinaryOp::Div | BinaryOp::Rem
                if signed
                    && !const_int(&b)
                        .is_some_and(|v| v != u128::MAX && v != (1u128 << bits.min(127)) - 1) =>
            {
                let not_minus_one = self.bool_temp(BinaryOp::Ne, b.clone(), int(u128::MAX));
                let not_min = self.bool_temp(BinaryOp::Ne, a.clone(), int(signed_min(bits)));
                let ok = self.bool_temp(BinaryOp::BitOr, not_minus_one, not_min);
                self.check_or_panic(ok, &[message(op)], Vec::new(), span);
                self.rvalue_temp(ty, Rvalue::Binary(op, a, b))
            }
            BinaryOp::Shl | BinaryOp::Shr => {
                let tb = self.operand_type(&b);
                let Ty::Int(bt) = tb else {
                    return self.rvalue_temp(ty, Rvalue::Binary(op, a, b));
                };
                let (_, b_signed) = int_info(bt);
                let limit = Self::int_const(tb.clone(), bits as u128);
                if checked && const_int(&b).is_some_and(|v| v < bits as u128) {
                    // A constant amount in range (`x << 3`).
                    self.rvalue_temp(ty, Rvalue::Binary(op, a, b))
                } else if checked {
                    let below = self.bool_temp(BinaryOp::Lt, b.clone(), limit);
                    let ok = if b_signed {
                        let zero = Self::int_const(tb.clone(), 0);
                        let not_negative = self.bool_temp(BinaryOp::Ge, b.clone(), zero);
                        self.bool_temp(BinaryOp::BitAnd, below, not_negative)
                    } else {
                        below
                    };
                    self.check_or_panic(ok, &[message(op)], Vec::new(), span);
                    self.rvalue_temp(ty, Rvalue::Binary(op, a, b))
                } else if bits < 32 {
                    // Unchecked, by the amount's low bits, as Rust's release
                    // builds shift (WebAssembly masks only to 32 or 64).
                    let mask = Self::int_const(tb.clone(), (bits - 1) as u128);
                    let n = self.rvalue_temp(tb, Rvalue::Binary(BinaryOp::BitAnd, b, mask));
                    self.rvalue_temp(ty, Rvalue::Binary(op, a, n))
                } else {
                    self.rvalue_temp(ty, Rvalue::Binary(op, a, b))
                }
            }
            BinaryOp::Add | BinaryOp::Sub if checked => {
                let r = self.rvalue_temp(ty.clone(), Rvalue::Binary(op, a.clone(), b.clone()));
                let ok = match (op, signed) {
                    // Unsigned: the sum is at least what was added to.
                    (BinaryOp::Add, false) => self.bool_temp(BinaryOp::Ge, r.clone(), a),
                    (_, false) => self.bool_temp(BinaryOp::Ge, a, b),
                    // Signed: the result moved from `a` the way `b`'s sign
                    // says.
                    (_, true) => {
                        let moved = if op == BinaryOp::Add {
                            self.bool_temp(BinaryOp::Lt, r.clone(), a)
                        } else {
                            self.bool_temp(BinaryOp::Gt, r.clone(), a)
                        };
                        let negative = self.bool_temp(BinaryOp::Lt, b, int(0));
                        self.bool_temp(BinaryOp::Eq, moved, negative)
                    }
                };
                self.check_or_panic(ok, &[message(op)], Vec::new(), span);
                r
            }
            BinaryOp::Mul if checked && bits == 128 => {
                let overflows = self.wide_mul_overflows(&ty, a.clone(), b.clone());
                let ok = self.rvalue_temp(Ty::Bool, Rvalue::Unary(UnaryOp::Not, overflows));
                self.check_or_panic(ok, &[message(op)], Vec::new(), span);
                self.rvalue_temp(ty, Rvalue::Binary(op, a, b))
            }
            // In twice the width, where it can't overflow: the product must
            // come back the same from the narrow type.
            BinaryOp::Mul if checked => {
                let wide = Ty::Int(match (bits, signed) {
                    (64, true) => IntTy::I128,
                    (64, false) => IntTy::U128,
                    (_, true) => IntTy::I64,
                    (_, false) => IntTy::U64,
                });
                let wa = self.rvalue_temp(wide.clone(), Rvalue::Cast(a, wide.clone()));
                let wb = self.rvalue_temp(wide.clone(), Rvalue::Cast(b, wide.clone()));
                let p = self.rvalue_temp(wide.clone(), Rvalue::Binary(BinaryOp::Mul, wa, wb));
                let r = self.rvalue_temp(ty.clone(), Rvalue::Cast(p.clone(), ty));
                let back = self.rvalue_temp(wide.clone(), Rvalue::Cast(r.clone(), wide));
                let ok = self.bool_temp(BinaryOp::Eq, back, p);
                self.check_or_panic(ok, &[message(op)], Vec::new(), span);
                r
            }
            _ => self.rvalue_temp(ty, Rvalue::Binary(op, a, b)),
        }
    }

    /// The program's `-a` (at `span`) of type `ty`: `-MIN` overflows. A
    /// negated literal (`-128i8`) is a value of its own, as in Rust.
    pub(super) fn neg_op(&mut self, a: Operand, ty: Ty, span: Span, literal: bool) -> Operand {
        if let Ty::Int(it) = ty
            && !literal
            && self.checks_overflow(span)
        {
            let (bits, signed) = int_info(it);
            if signed {
                let min = Self::int_const(ty.clone(), signed_min(bits));
                let ok = self.bool_temp(BinaryOp::Ne, a.clone(), min);
                self.check_or_panic(ok, &["attempt to negate with overflow"], Vec::new(), span);
            }
        }
        self.rvalue_temp(ty, Rvalue::Unary(UnaryOp::Neg, a))
    }
}
