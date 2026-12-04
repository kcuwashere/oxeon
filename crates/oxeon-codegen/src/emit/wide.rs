//! 128-bit integers' operators, inline: `+`, `-`, `*`, `&`, `|`, `^`,
//! `<<`, `>>`, `!`, `-x` and the comparisons, on the two `u64` halves a
//! `u128` or `i128` is in memory. (Dividing is a call of the library's
//! function: see `oxeon-mir`'s `build/wide.rs`.)

use super::*;

const I64: Scalar = Scalar::I64 { signed: false };

pub(super) fn is_wide(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Int(oxeon_types::IntTy::I128 | oxeon_types::IntTy::U128)
    )
}

impl Emitter<'_, '_> {
    /// Pushes the low (or high) `u64` half of a 128-bit operand.
    fn wide_half(&mut self, op: &Operand, high: bool) -> Result<()> {
        match op {
            Operand::Const(c) => {
                let ConstValue::Int(v) = c.value else {
                    return Err("uses a 128-bit constant that isn't a number".to_owned());
                };
                let half = if high { (v >> 64) as u64 } else { v as u64 };
                self.emit(I::I64Const(half as i64));
                Ok(())
            }
            Operand::Copy(place) => match self.access(place)? {
                Access::Memory { base, offset, .. } => {
                    self.emit(I::LocalGet(base));
                    self.load(I64, offset + if high { 8 } else { 0 });
                    Ok(())
                }
                _ => Err("reads a 128-bit integer that isn't in memory".to_owned()),
            },
        }
    }

    /// `a op b` (or `op a`) on 128-bit integers into `base` + `offset`,
    /// when it's one done inline; `false` (and nothing emitted) if not.
    pub(super) fn wide_assign(&mut self, rvalue: &Rvalue, base: u32, offset: u32) -> Result<bool> {
        let (lo, hi) = (self.new_local(I64), self.new_local(I64));
        match rvalue {
            Rvalue::Binary(op @ (BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor), a, b)
                if is_wide(&self.body.operand_ty(a)) =>
            {
                let instr = match op {
                    BinaryOp::BitAnd => I::I64And,
                    BinaryOp::BitOr => I::I64Or,
                    _ => I::I64Xor,
                };
                for (high, local) in [(false, lo), (true, hi)] {
                    self.wide_half(a, high)?;
                    self.wide_half(b, high)?;
                    self.emit(instr.clone());
                    self.emit(I::LocalSet(local));
                }
            }
            // lo = a0 + b0; hi = a1 + b1 + (lo < a0)
            Rvalue::Binary(BinaryOp::Add, a, b) if is_wide(&self.body.operand_ty(a)) => {
                self.wide_half(a, false)?;
                self.wide_half(b, false)?;
                self.emit(I::I64Add);
                self.emit(I::LocalTee(lo));
                self.wide_half(a, false)?;
                self.emit(I::I64LtU);
                self.emit(I::I64ExtendI32U);
                self.wide_half(a, true)?;
                self.emit(I::I64Add);
                self.wide_half(b, true)?;
                self.emit(I::I64Add);
                self.emit(I::LocalSet(hi));
            }
            // lo = a0 - b0; hi = a1 - b1 - (a0 < b0)
            Rvalue::Binary(BinaryOp::Sub, a, b) if is_wide(&self.body.operand_ty(a)) => {
                self.wide_half(a, true)?;
                self.wide_half(b, true)?;
                self.emit(I::I64Sub);
                self.wide_half(a, false)?;
                self.wide_half(b, false)?;
                self.emit(I::I64LtU);
                self.emit(I::I64ExtendI32U);
                self.emit(I::I64Sub);
                self.emit(I::LocalSet(hi));
                self.wide_half(a, false)?;
                self.wide_half(b, false)?;
                self.emit(I::I64Sub);
                self.emit(I::LocalSet(lo));
            }
            Rvalue::Binary(BinaryOp::Mul, a, b) if is_wide(&self.body.operand_ty(a)) => {
                self.wide_mul(a, b, lo, hi)?;
            }
            Rvalue::Binary(op @ (BinaryOp::Shl | BinaryOp::Shr), a, b)
                if is_wide(&self.body.operand_ty(a)) =>
            {
                let signed = matches!(self.body.operand_ty(a), Ty::Int(oxeon_types::IntTy::I128));
                self.wide_shift(*op == BinaryOp::Shl, signed, a, b, lo, hi)?;
            }
            // `x as u128`: the value, and its sign (or zeros) above it.
            Rvalue::Cast(a, to) if is_wide(to) => {
                let from = self.body.operand_ty(a);
                if is_wide(&from) {
                    for (high, local) in [(false, lo), (true, hi)] {
                        self.wide_half(a, high)?;
                        self.emit(I::LocalSet(local));
                    }
                } else {
                    let s = self.scalar_of(&from)?.ok_or("casts `()`")?;
                    let signed = matches!(
                        s,
                        Scalar::I32 { signed: true, .. } | Scalar::I64 { signed: true }
                    );
                    self.operand(a)?;
                    self.cast(s, Scalar::I64 { signed });
                    self.emit(I::LocalTee(lo));
                    if signed {
                        self.emit(I::I64Const(63));
                        self.emit(I::I64ShrS);
                    } else {
                        self.emit(I::Drop);
                        self.emit(I::I64Const(0));
                    }
                    self.emit(I::LocalSet(hi));
                }
            }
            Rvalue::Unary(UnaryOp::Not, a) if is_wide(&self.body.operand_ty(a)) => {
                for (high, local) in [(false, lo), (true, hi)] {
                    self.wide_half(a, high)?;
                    self.emit(I::I64Const(-1));
                    self.emit(I::I64Xor);
                    self.emit(I::LocalSet(local));
                }
            }
            // lo = 0 - a0; hi = 0 - a1 - (a0 != 0)
            Rvalue::Unary(UnaryOp::Neg, a) if is_wide(&self.body.operand_ty(a)) => {
                self.emit(I::I64Const(0));
                self.wide_half(a, true)?;
                self.emit(I::I64Sub);
                self.wide_half(a, false)?;
                self.emit(I::I64Const(0));
                self.emit(I::I64Ne);
                self.emit(I::I64ExtendI32U);
                self.emit(I::I64Sub);
                self.emit(I::LocalSet(hi));
                self.emit(I::I64Const(0));
                self.wide_half(a, false)?;
                self.emit(I::I64Sub);
                self.emit(I::LocalSet(lo));
            }
            _ => return Ok(false),
        }
        // Both halves are worked out before either is stored: the result
        // may be where an operand was (`x = x + y`).
        for (local, at) in [(lo, 0), (hi, 8)] {
            self.emit(I::LocalGet(base));
            self.emit(I::LocalGet(local));
            self.store(I64, offset + at);
        }
        Ok(true)
    }

    /// `a * b` (wrapping) into locals `lo` and `hi`: the low halves' full
    /// product, from their 32-bit halves, and the cross products in the
    /// high half.
    fn wide_mul(&mut self, a: &Operand, b: &Operand, lo: u32, hi: u32) -> Result<()> {
        let mask = I::I64Const(0xFFFF_FFFF);
        let [al, ah, bl, bh, ll, lh, hl, mid] = [(); 8].map(|_| self.new_local(I64));
        self.wide_half(a, false)?;
        self.emit(I::LocalTee(al));
        self.emit(I::I64Const(32));
        self.emit(I::I64ShrU);
        self.emit(I::LocalSet(ah));
        self.emit(I::LocalGet(al));
        self.emit(mask.clone());
        self.emit(I::I64And);
        self.emit(I::LocalSet(al));
        self.wide_half(b, false)?;
        self.emit(I::LocalTee(bl));
        self.emit(I::I64Const(32));
        self.emit(I::I64ShrU);
        self.emit(I::LocalSet(bh));
        self.emit(I::LocalGet(bl));
        self.emit(mask.clone());
        self.emit(I::I64And);
        self.emit(I::LocalSet(bl));
        for (x, y, into) in [(al, bl, ll), (al, bh, lh), (ah, bl, hl)] {
            self.emit(I::LocalGet(x));
            self.emit(I::LocalGet(y));
            self.emit(I::I64Mul);
            self.emit(I::LocalSet(into));
        }
        // mid = (ll >> 32) + (lh & M) + (hl & M)
        self.emit(I::LocalGet(ll));
        self.emit(I::I64Const(32));
        self.emit(I::I64ShrU);
        self.emit(I::LocalGet(lh));
        self.emit(mask.clone());
        self.emit(I::I64And);
        self.emit(I::I64Add);
        self.emit(I::LocalGet(hl));
        self.emit(mask.clone());
        self.emit(I::I64And);
        self.emit(I::I64Add);
        self.emit(I::LocalSet(mid));
        // hi = ah*bh + (lh >> 32) + (hl >> 32) + (mid >> 32) + a0*b1 + a1*b0
        self.emit(I::LocalGet(ah));
        self.emit(I::LocalGet(bh));
        self.emit(I::I64Mul);
        for x in [lh, hl, mid] {
            self.emit(I::LocalGet(x));
            self.emit(I::I64Const(32));
            self.emit(I::I64ShrU);
            self.emit(I::I64Add);
        }
        for (x, y) in [((a, false), (b, true)), ((a, true), (b, false))] {
            self.wide_half(x.0, x.1)?;
            self.wide_half(y.0, y.1)?;
            self.emit(I::I64Mul);
            self.emit(I::I64Add);
        }
        self.emit(I::LocalSet(hi));
        // lo = (ll & M) | (mid << 32)
        self.emit(I::LocalGet(ll));
        self.emit(mask);
        self.emit(I::I64And);
        self.emit(I::LocalGet(mid));
        self.emit(I::I64Const(32));
        self.emit(I::I64Shl);
        self.emit(I::I64Or);
        self.emit(I::LocalSet(lo));
        Ok(())
    }

    /// `a << n` or `a >> n` (`n` a `u32`, taken modulo 128; `>>` keeps the
    /// sign of an `i128`) into locals `lo` and `hi`: both cases, an amount
    /// under 64 and one of 64 or more, then `select`. (WebAssembly's `i64`
    /// shifts take their amount modulo 64; `(x >> 1) >> (63 - n)` is
    /// `x >> (64 - n)` without shifting by 64 when `n` is 0.)
    fn wide_shift(
        &mut self,
        left: bool,
        signed: bool,
        a: &Operand,
        b: &Operand,
        lo: u32,
        hi: u32,
    ) -> Result<()> {
        let (n, a0, a1) = (
            self.new_local(I64),
            self.new_local(I64),
            self.new_local(I64),
        );
        let small = self.new_local(Scalar::I32 {
            signed: false,
            bits: 1,
        });
        self.operand(b)?;
        self.emit(I::I64ExtendI32U);
        self.emit(I::I64Const(127));
        self.emit(I::I64And);
        self.emit(I::LocalTee(n));
        self.emit(I::I64Const(64));
        self.emit(I::I64LtU);
        self.emit(I::LocalSet(small));
        self.wide_half(a, false)?;
        self.emit(I::LocalSet(a0));
        self.wide_half(a, true)?;
        self.emit(I::LocalSet(a1));
        let get = I::LocalGet;
        let seq: Vec<I<'static>> = if left {
            vec![
                // lo = small ? a0 << n : 0
                get(a0),
                get(n),
                I::I64Shl,
                I::I64Const(0),
                get(small),
                I::Select,
                I::LocalSet(lo),
                // hi = small ? (a1 << n) | ((a0 >> 1) >> (63 - n)) : a0 << n
                get(a1),
                get(n),
                I::I64Shl,
                get(a0),
                I::I64Const(1),
                I::I64ShrU,
                I::I64Const(63),
                get(n),
                I::I64Sub,
                I::I64ShrU,
                I::I64Or,
                get(a0),
                get(n),
                I::I64Shl,
                get(small),
                I::Select,
                I::LocalSet(hi),
            ]
        } else {
            let shr = if signed { I::I64ShrS } else { I::I64ShrU };
            vec![
                // lo = small ? (a0 >> n) | ((a1 << 1) << (63 - n)) : a1 >> n
                get(a0),
                get(n),
                I::I64ShrU,
                get(a1),
                I::I64Const(1),
                I::I64Shl,
                I::I64Const(63),
                get(n),
                I::I64Sub,
                I::I64Shl,
                I::I64Or,
                get(a1),
                get(n),
                shr.clone(),
                get(small),
                I::Select,
                I::LocalSet(lo),
                // hi = small ? a1 >> n : (sign ? a1 >> 63 : 0)
                get(a1),
                get(n),
                shr.clone(),
                if signed { get(a1) } else { I::I64Const(0) },
                if signed { I::I64Const(63) } else { I::Nop },
                if signed { shr } else { I::Nop },
                get(small),
                I::Select,
                I::LocalSet(hi),
            ]
        };
        for i in seq {
            if !matches!(i, I::Nop) {
                self.emit(i);
            }
        }
        Ok(())
    }

    /// Pushes `a as to` for a 128-bit `a` and a narrower integer `to`: its
    /// low half, cut down.
    pub(super) fn wide_narrow(&mut self, a: &Operand, to: &Ty) -> Result<bool> {
        if !is_wide(&self.body.operand_ty(a)) {
            return Ok(false);
        }
        let to = self.scalar_of(to)?.ok_or("casts to `()`")?;
        self.wide_half(a, false)?;
        self.cast(I64, to);
        Ok(true)
    }

    /// Pushes `a op b` (a comparison) on 128-bit integers, as a `bool`,
    /// when `a` is one; `false` (and nothing emitted) if not.
    pub(super) fn wide_compare(&mut self, op: BinaryOp, a: &Operand, b: &Operand) -> Result<bool> {
        let ty = self.body.operand_ty(a);
        if !is_wide(&ty) {
            return Ok(false);
        }
        let signed = matches!(ty, Ty::Int(oxeon_types::IntTy::I128));
        match op {
            BinaryOp::Eq | BinaryOp::Ne => {
                let (each, join) = if op == BinaryOp::Eq {
                    (I::I64Eq, I::I32And)
                } else {
                    (I::I64Ne, I::I32Or)
                };
                for high in [false, true] {
                    self.wide_half(a, high)?;
                    self.wide_half(b, high)?;
                    self.emit(each.clone());
                }
                self.emit(join);
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                // `a > b` is `b < a`, and `a >= b` is `b <= a`.
                let (x, y) = if matches!(op, BinaryOp::Lt | BinaryOp::Le) {
                    (a, b)
                } else {
                    (b, a)
                };
                let or_equal = matches!(op, BinaryOp::Le | BinaryOp::Ge);
                // x1 < y1 || (x1 == y1 && x0 < y0) (or <= for the low half)
                self.wide_half(x, true)?;
                self.wide_half(y, true)?;
                self.emit(if signed { I::I64LtS } else { I::I64LtU });
                self.wide_half(x, true)?;
                self.wide_half(y, true)?;
                self.emit(I::I64Eq);
                self.wide_half(x, false)?;
                self.wide_half(y, false)?;
                self.emit(if or_equal { I::I64LeU } else { I::I64LtU });
                self.emit(I::I32And);
                self.emit(I::I32Or);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
