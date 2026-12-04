//! `std::sync::atomic`: atomic instructions in a module whose memory
//! threads share, plain loads and stores in one that has one thread.

use super::*;
use oxeon_mir::AtomicOp;

impl Emitter<'_, '_> {
    /// [`Intrinsic::Atomic`]: `op` on the `ty` at the address in `args[0]`.
    pub(super) fn atomic(
        &mut self,
        op: AtomicOp,
        ty: &Ty,
        args: &[Operand],
        dest: &Place,
    ) -> Result<()> {
        if op == AtomicOp::Fence {
            if self.calls.borrow().threads {
                self.emit(I::AtomicFence(wasm_encoder::Ordering::SeqCst));
            }
            return Ok(());
        }
        let s = self
            .scalar_of(ty)?
            .filter(|s| matches!(s, Scalar::I32 { .. } | Scalar::I64 { .. }))
            .ok_or("uses an atomic operation on a value that isn't a whole number")?;
        let addr = self.new_local(POINTER);
        self.operand(&args[0])?;
        self.emit(I::LocalSet(addr));
        if self.calls.borrow().threads {
            self.atomic_shared(op, s, addr, args, dest)
        } else {
            self.atomic_plain(op, s, addr, args, dest)
        }
    }

    /// With one thread, an atomic operation is a load and a store: nothing
    /// can come in between.
    fn atomic_plain(
        &mut self,
        op: AtomicOp,
        s: Scalar,
        addr: u32,
        args: &[Operand],
        dest: &Place,
    ) -> Result<()> {
        let wide = matches!(s, Scalar::I64 { .. });
        match op {
            AtomicOp::Fence => Ok(()),
            AtomicOp::Load => {
                self.emit(I::LocalGet(addr));
                self.load(s, 0);
                self.store_result(dest, s)
            }
            AtomicOp::Store => {
                self.emit(I::LocalGet(addr));
                self.operand(&args[1])?;
                self.store(s, 0);
                Ok(())
            }
            AtomicOp::Cmpxchg => {
                let old = self.new_local(s);
                self.emit(I::LocalGet(addr));
                self.load(s, 0);
                self.emit(I::LocalTee(old));
                self.operand(&args[1])?;
                self.emit(if wide { I::I64Eq } else { I::I32Eq });
                self.emit(I::If(BlockType::Empty));
                self.emit(I::LocalGet(addr));
                self.operand(&args[2])?;
                self.store(s, 0);
                self.emit(I::End);
                self.emit(I::LocalGet(old));
                self.store_result(dest, s)
            }
            _ => {
                let old = self.new_local(s);
                self.emit(I::LocalGet(addr));
                self.load(s, 0);
                self.emit(I::LocalSet(old));
                self.emit(I::LocalGet(addr));
                if op != AtomicOp::Swap {
                    self.emit(I::LocalGet(old));
                }
                self.operand(&args[1])?;
                let combine = match (op, wide) {
                    (AtomicOp::Swap, _) => None,
                    (AtomicOp::Add, false) => Some(I::I32Add),
                    (AtomicOp::Add, true) => Some(I::I64Add),
                    (AtomicOp::Sub, false) => Some(I::I32Sub),
                    (AtomicOp::Sub, true) => Some(I::I64Sub),
                    (AtomicOp::And, false) => Some(I::I32And),
                    (AtomicOp::And, true) => Some(I::I64And),
                    (AtomicOp::Or, false) => Some(I::I32Or),
                    (AtomicOp::Or, true) => Some(I::I64Or),
                    (AtomicOp::Xor, false) => Some(I::I32Xor),
                    (AtomicOp::Xor, true) => Some(I::I64Xor),
                    _ => unreachable!("handled above"),
                };
                if let Some(i) = combine {
                    self.emit(i);
                }
                self.store(s, 0);
                self.emit(I::LocalGet(old));
                self.store_result(dest, s)
            }
        }
    }

    /// Real atomic instructions, on a shared memory. A narrow value is
    /// read zero-extended, so a signed one is extended again, and the
    /// value a compare-exchange expects is compared by its own bits.
    fn atomic_shared(
        &mut self,
        op: AtomicOp,
        s: Scalar,
        addr: u32,
        args: &[Operand],
        dest: &Place,
    ) -> Result<()> {
        let m = Self::mem_arg(s, 0);
        let (bits, signed) = match s {
            Scalar::I32 { bits, signed } => (bits, signed),
            Scalar::I64 { signed } => (64, signed),
            _ => unreachable!("checked by the caller"),
        };
        let width = match bits {
            1 | 8 => 8,
            16 => 16,
            32 => 32,
            _ => 64,
        };
        self.emit(I::LocalGet(addr));
        let instr = match op {
            AtomicOp::Load => match width {
                8 => I::I32AtomicLoad8U(m),
                16 => I::I32AtomicLoad16U(m),
                32 => I::I32AtomicLoad(m),
                _ => I::I64AtomicLoad(m),
            },
            AtomicOp::Store => {
                self.operand(&args[1])?;
                self.emit(match width {
                    8 => I::I32AtomicStore8(m),
                    16 => I::I32AtomicStore16(m),
                    32 => I::I32AtomicStore(m),
                    _ => I::I64AtomicStore(m),
                });
                return Ok(());
            }
            AtomicOp::Cmpxchg => {
                self.operand(&args[1])?;
                if width < 32 {
                    self.emit(I::I32Const((1i32 << width) - 1));
                    self.emit(I::I32And);
                }
                self.operand(&args[2])?;
                match width {
                    8 => I::I32AtomicRmw8CmpxchgU(m),
                    16 => I::I32AtomicRmw16CmpxchgU(m),
                    32 => I::I32AtomicRmwCmpxchg(m),
                    _ => I::I64AtomicRmwCmpxchg(m),
                }
            }
            AtomicOp::Fence => unreachable!("handled by the caller"),
            _ => {
                self.operand(&args[1])?;
                macro_rules! rmw {
                    ($b8:ident, $b16:ident, $b32:ident, $b64:ident) => {
                        match width {
                            8 => I::$b8(m),
                            16 => I::$b16(m),
                            32 => I::$b32(m),
                            _ => I::$b64(m),
                        }
                    };
                }
                match op {
                    AtomicOp::Swap => rmw!(
                        I32AtomicRmw8XchgU,
                        I32AtomicRmw16XchgU,
                        I32AtomicRmwXchg,
                        I64AtomicRmwXchg
                    ),
                    AtomicOp::Add => rmw!(
                        I32AtomicRmw8AddU,
                        I32AtomicRmw16AddU,
                        I32AtomicRmwAdd,
                        I64AtomicRmwAdd
                    ),
                    AtomicOp::Sub => rmw!(
                        I32AtomicRmw8SubU,
                        I32AtomicRmw16SubU,
                        I32AtomicRmwSub,
                        I64AtomicRmwSub
                    ),
                    AtomicOp::And => rmw!(
                        I32AtomicRmw8AndU,
                        I32AtomicRmw16AndU,
                        I32AtomicRmwAnd,
                        I64AtomicRmwAnd
                    ),
                    AtomicOp::Or => rmw!(
                        I32AtomicRmw8OrU,
                        I32AtomicRmw16OrU,
                        I32AtomicRmwOr,
                        I64AtomicRmwOr
                    ),
                    _ => rmw!(
                        I32AtomicRmw8XorU,
                        I32AtomicRmw16XorU,
                        I32AtomicRmwXor,
                        I64AtomicRmwXor
                    ),
                }
            }
        };
        self.emit(instr);
        if signed && width == 8 {
            self.emit(I::I32Extend8S);
        } else if signed && width == 16 {
            self.emit(I::I32Extend16S);
        }
        self.store_result(dest, s)
    }
}
