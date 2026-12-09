//! Calls of the library's intrinsics: the functions it declares with
//! `#[intrinsic]` and no body, which become MIR here rather than calls.

use oxeon_syntax::ast;
use oxeon_types::{IntTy, IntrinsicFn, LangItem, Ty};

use super::{Builder, Result};
use crate::{AggregateKind, AtomicOp, Intrinsic, Op, Operand, Place, Rvalue, Terminator};

impl Builder<'_> {
    /// Lowers a call of `intrinsic` with `args`, whose result is a `ty`.
    pub(super) fn call_intrinsic(
        &mut self,
        intrinsic: IntrinsicFn,
        args: &[ast::Expr],
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Result<Operand> {
        use IntrinsicFn as I;
        let kind = match intrinsic {
            // A `&str` is its address and length, side by side.
            I::StrPtr | I::StrLen => {
                let field = if intrinsic == I::StrPtr { "ptr" } else { "len" };
                let s = self.expr(&args[0])?;
                let t = self.temp(Ty::Ref(false, Box::new(Ty::Str)));
                self.assign(Place::local(t), Rvalue::Use(s));
                return Ok(Operand::Copy(Self::field_place(
                    &Place::local(t),
                    field,
                    Ty::Int(IntTy::Usize),
                )));
            }
            // A `&dyn Trait` is its value's address and its method table
            // (a reference to a struct ending in one too); any other
            // reference, the address.
            I::DynData => {
                let r = self.expr(&args[0])?;
                let pointee = self.first_type_arg(span);
                if self.adts.dyn_tail(&pointee).is_none() {
                    let usize_ty = Ty::Int(IntTy::Usize);
                    return Ok(self.rvalue_temp(usize_ty.clone(), Rvalue::Cast(r, usize_ty)));
                }
                let t = self.temp(Ty::Ref(false, Box::new(pointee)));
                self.assign(Place::local(t), Rvalue::Use(r));
                return Ok(Operand::Copy(Self::field_place(
                    &Place::local(t),
                    "data",
                    Ty::Int(IntTy::Usize),
                )));
            }
            // `T::default()` for a type without an impl of its own.
            I::Default => {
                let t = self.first_type_arg(span);
                return self.default_value(&t);
            }
            // `TypeId::of::<T>()`: a hash of the type, as this instance has
            // it (FNV-1a, so the same in every build).
            I::TypeId => {
                let t = self.first_type_arg(span);
                let id = format!("{t:?}")
                    .bytes()
                    .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
                    });
                return Ok(Operand::Const(crate::Constant {
                    ty: Ty::Int(IntTy::U64),
                    value: crate::ConstValue::Int(u128::from(id)),
                }));
            }
            I::StrFrom | I::SliceFrom | I::SliceFromMut => {
                let ptr = self.expr(&args[0])?;
                let len = self.expr(&args[1])?;
                return Ok(self.rvalue_temp(
                    ty,
                    Rvalue::Aggregate(
                        AggregateKind::Tuple,
                        vec![("ptr".to_owned(), ptr), ("len".to_owned(), len)],
                    ),
                ));
            }
            // `drop_in_place::<T>`'s body: `T`'s drop, then its fields'.
            I::DropGlue => {
                let p = self.expr(&args[0])?;
                let t = self
                    .type_arg(span, 0)
                    .ok_or("drops a value of unknown type")?;
                return self.drop_glue(p, &t);
            }
            // `mem::forget`: the value is moved in, and nothing drops it.
            I::Forget => {
                let v = self.expr(&args[0])?;
                if let Operand::Copy(place) = &v {
                    let t = crate::place_ty_in(&self.locals, place);
                    let kept = self.new_local_unscoped(t, None);
                    self.assign(Place::local(kept), Rvalue::Use(v));
                }
                return Ok(Operand::unit());
            }
            // A `HashMap` key's hash, from its fields.
            I::Hash => {
                let (place, ty) = self.arg_place(&args[0])?;
                return self.hash_place(place, &ty);
            }
            // A key equal to the one looked up (a `String` to a `&str`, too).
            I::KeyEq => {
                let (a, at) = self.arg_place(&args[0])?;
                let (b, bt) = self.arg_place(&args[1])?;
                return self.key_eq(a, &at, b, &bt);
            }
            // How a key orders against the one looked up, the same way.
            I::KeyCmp => {
                let (a, at) = self.arg_place(&args[0])?;
                let (b, bt) = self.arg_place(&args[1])?;
                return self.key_cmp(a, &at, b, &bt);
            }
            I::Alloc => Intrinsic::Alloc,
            I::Free => Intrinsic::Free,
            I::Realloc => Intrinsic::Realloc,
            I::Random => Intrinsic::Random,
            I::PanicMessage => Intrinsic::PanicMessage,
            I::Exit => Intrinsic::Exit,
            I::Abort => Intrinsic::Abort,
            I::Copy => Intrinsic::Copy,
            I::Fill => Intrinsic::Fill,
            I::Catch => Intrinsic::Catch(self.first_type_arg(span)),
            I::Wait => Intrinsic::Wait,
            I::Notify => Intrinsic::Notify,
            I::Panicking => Intrinsic::Panicking,
            I::SizeOf => Intrinsic::SizeOf(self.first_type_arg(span)),
            I::SizeOfVal => Intrinsic::SizeOfVal(self.first_type_arg(span)),
            I::AlignOfVal => Intrinsic::AlignOfVal(self.first_type_arg(span)),
            // Known now: the function is built for its type arguments.
            I::NeedsDrop => {
                let t = self.first_type_arg(span);
                let needs = self.drop_cx().needs_drop(&t, self.checking);
                return Ok(Self::int_const(Ty::Bool, u128::from(needs)));
            }
            I::OverflowChecks => {
                return Ok(Self::int_const(
                    Ty::Bool,
                    u128::from(self.overflow.is_some()),
                ));
            }
            I::IsCopy => {
                let t = self.first_type_arg(span);
                return Ok(Self::int_const(Ty::Bool, u128::from(self.plainly_copy(&t))));
            }
            I::AlignOf => Intrinsic::AlignOf(self.first_type_arg(span)),
            I::ArrayBytes => Intrinsic::ArrayBytes(self.first_type_arg(span)),
            I::ArrayLen => Intrinsic::ArrayLen(self.first_type_arg(span)),
            I::Write => Intrinsic::Write(self.first_type_arg(span)),
            I::Read => Intrinsic::Read(self.first_type_arg(span)),
            I::Ref | I::Mut | I::Box => Intrinsic::Ref(self.first_type_arg(span)),
            I::Reinterpret => {
                let (Some(from), Some(to)) = (self.type_arg(span, 0), self.type_arg(span, 1))
                else {
                    return Err("reinterprets a value of unknown type".to_owned());
                };
                Intrinsic::Reinterpret(from, to)
            }
            I::Popcnt => self.op(Op::Popcnt, span),
            I::Clz => self.op(Op::Clz, span),
            I::Ctz => self.op(Op::Ctz, span),
            I::Rotl => self.op(Op::Rotl, span),
            I::Rotr => self.op(Op::Rotr, span),
            I::Sqrt => self.op(Op::Sqrt, span),
            I::Fabs => self.op(Op::Abs, span),
            I::Floor => self.op(Op::Floor, span),
            I::Ceil => self.op(Op::Ceil, span),
            I::Trunc => self.op(Op::Trunc, span),
            I::Nearest => self.op(Op::Nearest, span),
            I::Fmin => self.op(Op::Min, span),
            I::Fmax => self.op(Op::Max, span),
            I::Copysign => self.op(Op::Copysign, span),
            I::AtomicLoad => Intrinsic::Atomic(AtomicOp::Load, self.first_type_arg(span)),
            I::AtomicStore => Intrinsic::Atomic(AtomicOp::Store, self.first_type_arg(span)),
            I::AtomicSwap => Intrinsic::Atomic(AtomicOp::Swap, self.first_type_arg(span)),
            I::AtomicAdd => Intrinsic::Atomic(AtomicOp::Add, self.first_type_arg(span)),
            I::AtomicSub => Intrinsic::Atomic(AtomicOp::Sub, self.first_type_arg(span)),
            I::AtomicAnd => Intrinsic::Atomic(AtomicOp::And, self.first_type_arg(span)),
            I::AtomicOr => Intrinsic::Atomic(AtomicOp::Or, self.first_type_arg(span)),
            I::AtomicXor => Intrinsic::Atomic(AtomicOp::Xor, self.first_type_arg(span)),
            I::AtomicCmpxchg => Intrinsic::Atomic(AtomicOp::Cmpxchg, self.first_type_arg(span)),
            I::AtomicFence => Intrinsic::Atomic(AtomicOp::Fence, self.first_type_arg(span)),
        };
        let mut operands = Vec::new();
        for a in args {
            operands.push(self.expr(a)?);
        }
        Ok(self.intrinsic_call(kind, operands, ty))
    }

    /// One WebAssembly instruction on the call's type argument.
    fn op(&self, op: Op, span: oxeon_diagnostics::Span) -> Intrinsic {
        Intrinsic::Op(op, self.first_type_arg(span))
    }

    /// The call's first type argument (`Ty::Unknown` if it has none).
    fn first_type_arg(&self, span: oxeon_diagnostics::Span) -> Ty {
        self.type_arg(span, 0).unwrap_or(Ty::Unknown)
    }

    /// The call's type argument `i`, in this instance of the function.
    fn type_arg(&self, span: oxeon_diagnostics::Span, i: usize) -> Option<Ty> {
        let t = self.types.call_type_args.get(&span)?.get(i)?;
        Some(self.types.normalize(&t.subst(&self.subst)))
    }

    /// A call of intrinsic `kind` with `args`, whose result is a `ty`.
    pub(super) fn intrinsic_call(
        &mut self,
        kind: Intrinsic,
        args: Vec<Operand>,
        ty: Ty,
    ) -> Operand {
        let dest = self.temp(ty);
        let target = self.new_block();
        self.terminate(Terminator::Intrinsic {
            kind,
            args,
            dest: Place::local(dest),
            target,
        });
        self.current = target;
        Operand::Copy(Place::local(dest))
    }
}

impl Builder<'_> {
    /// The default value of `ty`, a type without a `Default` impl of its
    /// own: zero, `false`, `'\0'`, `()`, a tuple or array of defaults, or
    /// what `#[derive(Default)]` gives (each field's default, or the enum's
    /// `#[default]` variant).
    fn default_value(&mut self, ty: &Ty) -> Result<Operand> {
        match ty {
            Ty::Int(_) | Ty::Bool | Ty::Char => Ok(Self::int_const(ty.clone(), 0)),
            Ty::Float(_) => Ok(Operand::Const(crate::Constant {
                ty: ty.clone(),
                value: crate::ConstValue::Float(0.0),
            })),
            Ty::Unit => Ok(Operand::unit()),
            Ty::Tuple(ts) => {
                let mut fields = Vec::new();
                for (i, t) in ts.iter().enumerate() {
                    fields.push((i.to_string(), self.default_of(t)?));
                }
                Ok(self.rvalue_temp(ty.clone(), Rvalue::Aggregate(AggregateKind::Tuple, fields)))
            }
            Ty::Adt(d, args) if self.res.default_types.contains(d) => {
                if let Some(variants) = self.adts.enums.get(d).cloned() {
                    let v =
                        self.res.default_variants.get(d).copied().ok_or(
                            "derives `Default` for an enum without a `#[default]` variant",
                        )?;
                    let index = variants
                        .iter()
                        .position(|(vd, _)| *vd == v)
                        .ok_or("uses a variant it can't find")?;
                    return Ok(self.rvalue_temp(
                        ty.clone(),
                        Rvalue::Aggregate(AggregateKind::Variant(*d, index), Vec::new()),
                    ));
                }
                let field_list = self
                    .adts
                    .fields_in(*d, args)
                    .ok_or("derives `Default` for a type it can't take apart")?;
                let mut fields = Vec::new();
                for (name, t) in field_list.iter() {
                    fields.push((name.clone(), self.default_of(t)?));
                }
                Ok(self.rvalue_temp(
                    ty.clone(),
                    Rvalue::Aggregate(AggregateKind::Struct(*d), fields),
                ))
            }
            _ => Err(format!(
                "uses the default of `{}`, which has none",
                ty.display(self.res)
            )),
        }
    }

    /// `Default::default()` for `ty`: its impl, or the built-in default.
    fn default_of(&mut self, ty: &Ty) -> Result<Operand> {
        let default = self
            .res
            .lang(LangItem::Default)
            .ok_or("uses `Default`, which is missing")?;
        let method = self.method_of(default, "default")?;
        let v = self.call_with(method, vec![ty.clone()], Vec::new(), ty.clone());
        Ok(self.rvalue_temp(ty.clone(), Rvalue::Use(v)))
    }
}
