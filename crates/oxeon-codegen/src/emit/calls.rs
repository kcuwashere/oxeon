//! Calls: direct, to closures, through `dyn` and function pointers, and the
//! intrinsics.

use super::*;

impl Emitter<'_, '_> {
    /// Calls function `index` with `args`, storing its result in `dest`.
    pub(super) fn call(&mut self, index: u32, args: &[Operand], dest: &Place) -> Result<()> {
        let dest_class = self.class(&self.body.place_ty(dest))?;
        // The callee writes the result through a pointer.
        let result = match dest_class {
            Class::Memory(_) => self.push_result_address(dest)?,
            _ => None,
        };
        for a in args {
            self.argument(a)?;
        }
        self.emit(I::Call(index));
        if let Class::Scalar(s) = dest_class {
            self.store_result(dest, s)?;
        }
        self.load_result(dest, result);
        Ok(())
    }

    /// A closure's body called with the closure itself, by its address
    /// (as Rust's `&self` or `&mut self`), not a copy: what a `FnMut`
    /// changes in it stays changed.
    pub(super) fn call_closure(
        &mut self,
        index: u32,
        args: &[Operand],
        dest: &Place,
    ) -> Result<()> {
        let Some((Operand::Copy(closure), rest)) = args.split_first() else {
            return self.call(index, args, dest);
        };
        let Class::Memory(_) = self.class(&self.body.place_ty(closure))? else {
            return self.call(index, args, dest);
        };
        let Access::Memory { base, offset, .. } = self.access(closure)? else {
            return self.call(index, args, dest);
        };
        let dest_class = self.class(&self.body.place_ty(dest))?;
        let result = match dest_class {
            Class::Memory(_) => self.push_result_address(dest)?,
            _ => None,
        };
        self.push_address(base, offset);
        for a in rest {
            self.argument(a)?;
        }
        self.emit(I::Call(index));
        if let Class::Scalar(s) = dest_class {
            self.store_result(dest, s)?;
        }
        self.load_result(dest, result);
        Ok(())
    }

    /// The prelude's memory operations.
    /// [`Intrinsic::Static`]: the address of the `static` `def`, after
    /// running its initializer into it if this is its first use (in this
    /// run of a module without threads; ever, with threads, where one
    /// thread runs it and the others wait for it).
    fn static_ref(&mut self, def: DefId, dest: &Place) -> Result<()> {
        let u32_s = Scalar::I32 {
            signed: false,
            bits: 32,
        };
        let Ty::Ref(_, ty) = self.body.place_ty(dest) else {
            return Err("refers to a `static` through something else".to_owned());
        };
        let layout = self.lcx.layout(&ty)?;
        let class = self.lcx.class(&ty)?;
        let (state, slot) =
            self.calls
                .borrow_mut()
                .static_slot(def, layout.size, layout.align.max(1));
        let init = self.calls.borrow_mut().static_init(def)?;
        let (state, slot) = (state as i32, slot as i32);
        let word = MemArg {
            offset: 0,
            align: 2,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        };
        // The initializer's value into its place.
        let run = |e: &mut Self| match class {
            Class::None => e.emit(I::Call(init)),
            Class::Scalar(s) => {
                e.emit(I::I32Const(slot));
                e.emit(I::Call(init));
                e.store(s, 0);
            }
            Class::Memory(_) => {
                e.emit(I::I32Const(slot));
                e.emit(I::Call(init));
            }
        };
        if self.calls.borrow().threads {
            let wait = self.calls.borrow_mut().import("wait");
            let notify = self.calls.borrow_mut().import("notify");
            // 0: not set; 1: a thread is setting it; 2: set.
            self.emit(I::Block(BlockType::Empty));
            self.emit(I::Loop(BlockType::Empty));
            self.emit(I::I32Const(state));
            self.emit(I::I32AtomicLoad(word));
            self.emit(I::I32Const(2));
            self.emit(I::I32Eq);
            self.emit(I::BrIf(1));
            self.emit(I::I32Const(state));
            self.emit(I::I32Const(0));
            self.emit(I::I32Const(1));
            self.emit(I::I32AtomicRmwCmpxchg(word));
            self.emit(I::I32Eqz);
            self.emit(I::If(BlockType::Empty));
            run(self);
            self.emit(I::I32Const(state));
            self.emit(I::I32Const(2));
            self.emit(I::I32AtomicStore(word));
            self.emit(I::I32Const(state));
            self.emit(I::I32Const(-1));
            self.emit(I::Call(notify));
            self.emit(I::Drop);
            self.emit(I::Br(2));
            self.emit(I::End);
            // Another thread is setting it: wait until it has.
            self.emit(I::I32Const(state));
            self.emit(I::I32Const(1));
            self.emit(I::I64Const(-1));
            self.emit(I::Call(wait));
            self.emit(I::Drop);
            self.emit(I::Br(0));
            self.emit(I::End);
            self.emit(I::End);
        } else {
            self.emit(I::Block(BlockType::Empty));
            self.emit(I::I32Const(state));
            self.emit(I::I32Load(word));
            self.emit(I::GlobalGet(super::STATICS_EPOCH));
            self.emit(I::I32Eq);
            self.emit(I::BrIf(0));
            run(self);
            self.emit(I::I32Const(state));
            self.emit(I::GlobalGet(super::STATICS_EPOCH));
            self.emit(I::I32Store(word));
            self.emit(I::End);
        }
        self.emit(I::I32Const(slot));
        self.store_result(dest, u32_s)
    }

    pub(super) fn intrinsic(
        &mut self,
        kind: &Intrinsic,
        args: &[Operand],
        dest: &Place,
    ) -> Result<()> {
        let u32_s = Scalar::I32 {
            signed: false,
            bits: 32,
        };
        // An argument kept in a local, to use more than once.
        let local_of = |e: &mut Self, op: &Operand| -> Result<u32> {
            let w = e.new_local(u32_s);
            e.operand(op)?;
            e.emit(I::LocalSet(w));
            Ok(w)
        };
        match kind {
            // Under the arena, the last block given out is taken back: the
            // heap's top moves down to it. Any other is freed when the call
            // ends.
            Intrinsic::Free if self.calls.borrow().free_list => {
                let ptr = local_of(self, &args[0])?;
                let size = local_of(self, &args[1])?;
                let align = local_of(self, &args[2])?;
                self.emit_fl_free(ptr, size, align);
                Ok(())
            }
            Intrinsic::Free => {
                let ptr = local_of(self, &args[0])?;
                let size = local_of(self, &args[1])?;
                self.emit(I::LocalGet(ptr));
                self.emit(I::LocalGet(size));
                self.emit(I::I32Add);
                self.emit(I::GlobalGet(HEAP));
                self.emit(I::I32Eq);
                self.emit(I::If(BlockType::Empty));
                self.emit(I::LocalGet(ptr));
                self.emit(I::GlobalSet(HEAP));
                self.emit(I::End);
                Ok(())
            }
            Intrinsic::Alloc => {
                let size = local_of(self, &args[0])?;
                let align = local_of(self, &args[1])?;
                let p = self.new_local(u32_s);
                if self.calls.borrow().free_list {
                    self.emit_fl_alloc(size, align, p);
                } else {
                    self.emit_alloc(size, align, p);
                }
                self.emit(I::LocalGet(p));
                self.store_result(dest, u32_s)
            }
            // `__realloc(ptr, old, new, align)`: under the arena, the last
            // block grows where it is (the top moves back to it, and the
            // new block starts there); any other is copied to a new one.
            // With the free-list allocator: the same block if the new size
            // is in its class, or a new one the old is copied to.
            Intrinsic::Realloc if self.calls.borrow().free_list => {
                let ptr = local_of(self, &args[0])?;
                let old = local_of(self, &args[1])?;
                let size = local_of(self, &args[2])?;
                let align = local_of(self, &args[3])?;
                let p = self.new_local(u32_s);
                let (k_old, k_new) = (self.new_local(u32_s), self.new_local(u32_s));
                let bsize = self.new_local(u32_s);
                self.emit_size_class(old, align, k_old, bsize);
                self.emit_size_class(size, align, k_new, bsize);
                self.emit(I::LocalGet(ptr));
                self.emit(I::LocalSet(p));
                self.emit(I::LocalGet(k_old));
                self.emit(I::LocalGet(k_new));
                self.emit(I::I32Ne);
                self.emit(I::If(BlockType::Empty));
                self.emit_fl_alloc(size, align, p);
                self.emit(I::LocalGet(p));
                self.emit(I::LocalGet(ptr));
                self.emit(I::LocalGet(old));
                self.emit(I::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });
                self.charge_bytes(old);
                self.emit_fl_free(ptr, old, align);
                self.emit(I::End);
                self.emit(I::LocalGet(p));
                self.store_result(dest, u32_s)
            }
            Intrinsic::Realloc => {
                let ptr = local_of(self, &args[0])?;
                let old = local_of(self, &args[1])?;
                let size = local_of(self, &args[2])?;
                let align = local_of(self, &args[3])?;
                let p = self.new_local(u32_s);
                self.emit(I::LocalGet(ptr));
                self.emit(I::LocalGet(old));
                self.emit(I::I32Add);
                self.emit(I::GlobalGet(HEAP));
                self.emit(I::I32Eq);
                self.emit(I::If(BlockType::Empty));
                self.emit(I::LocalGet(ptr));
                self.emit(I::GlobalSet(HEAP));
                self.emit(I::End);
                self.emit_alloc(size, align, p);
                self.emit(I::LocalGet(p));
                self.emit(I::LocalGet(ptr));
                self.emit(I::I32Ne);
                self.emit(I::If(BlockType::Empty));
                self.emit(I::LocalGet(p));
                self.emit(I::LocalGet(ptr));
                self.emit(I::LocalGet(old));
                self.emit(I::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });
                self.charge_bytes(old);
                self.emit(I::End);
                self.emit(I::LocalGet(p));
                self.store_result(dest, u32_s)
            }
            Intrinsic::SizeOf(t) | Intrinsic::AlignOf(t) => {
                let layout = self.lcx.layout(t)?;
                let v = if matches!(kind, Intrinsic::SizeOf(_)) {
                    layout.size
                } else {
                    layout.align.max(1)
                };
                self.emit(I::I32Const(v as i32));
                self.store_result(dest, u32_s)
            }
            Intrinsic::SizeOfVal(t) | Intrinsic::AlignOfVal(t) => {
                let want_size = matches!(kind, Intrinsic::SizeOfVal(_));
                if self.lcx.adts.dyn_tail(t).is_none() {
                    let layout = self.lcx.layout(t)?;
                    let v = if want_size {
                        layout.size
                    } else {
                        layout.align.max(1)
                    };
                    self.emit(I::I32Const(v as i32));
                    return self.store_result(dest, u32_s);
                }
                self.size_of_dyn(t, &args[0], want_size)?;
                self.store_result(dest, u32_s)
            }
            Intrinsic::Atomic(op, t) => self.atomic(*op, t, args, dest),
            Intrinsic::Op(op, t) => {
                let s = self
                    .scalar_of(t)?
                    .ok_or("uses an instruction on a value that isn't a number")?;
                for a in args {
                    self.operand(a)?;
                }
                use oxeon_mir::Op as O;
                let instr = match (s, op) {
                    (Scalar::I32 { .. }, O::Popcnt) => I::I32Popcnt,
                    (Scalar::I32 { .. }, O::Clz) => I::I32Clz,
                    (Scalar::I32 { .. }, O::Ctz) => I::I32Ctz,
                    (Scalar::I32 { .. }, O::Rotl) => I::I32Rotl,
                    (Scalar::I32 { .. }, O::Rotr) => I::I32Rotr,
                    (Scalar::I64 { .. }, O::Popcnt) => I::I64Popcnt,
                    (Scalar::I64 { .. }, O::Clz) => I::I64Clz,
                    (Scalar::I64 { .. }, O::Ctz) => I::I64Ctz,
                    (Scalar::I64 { .. }, O::Rotl) => I::I64Rotl,
                    (Scalar::I64 { .. }, O::Rotr) => I::I64Rotr,
                    (Scalar::F32, O::Sqrt) => I::F32Sqrt,
                    (Scalar::F32, O::Abs) => I::F32Abs,
                    (Scalar::F32, O::Floor) => I::F32Floor,
                    (Scalar::F32, O::Ceil) => I::F32Ceil,
                    (Scalar::F32, O::Trunc) => I::F32Trunc,
                    (Scalar::F32, O::Nearest) => I::F32Nearest,
                    (Scalar::F32, O::Min) => I::F32Min,
                    (Scalar::F32, O::Max) => I::F32Max,
                    (Scalar::F32, O::Copysign) => I::F32Copysign,
                    (Scalar::F64, O::Sqrt) => I::F64Sqrt,
                    (Scalar::F64, O::Abs) => I::F64Abs,
                    (Scalar::F64, O::Floor) => I::F64Floor,
                    (Scalar::F64, O::Ceil) => I::F64Ceil,
                    (Scalar::F64, O::Trunc) => I::F64Trunc,
                    (Scalar::F64, O::Nearest) => I::F64Nearest,
                    (Scalar::F64, O::Min) => I::F64Min,
                    (Scalar::F64, O::Max) => I::F64Max,
                    (Scalar::F64, O::Copysign) => I::F64Copysign,
                    _ => return Err(format!("uses `{op:?}` on a type it doesn't apply to")),
                };
                self.emit(instr);
                self.store_result(dest, s)
            }
            Intrinsic::Reinterpret(from, to) => {
                // Values in memory of one size (`&str` as `&Path`): the
                // same bytes.
                if let (Class::Memory(a), Class::Memory(b)) = (self.class(from)?, self.class(to)?) {
                    if a.size != b.size {
                        return Err("reinterprets between types of different sizes".to_owned());
                    }
                    let Access::Memory { base, offset, .. } = self.access(dest)? else {
                        return Err("reinterprets into a place it can't address".to_owned());
                    };
                    return self.copy_operand_to(&args[0], base, offset);
                }
                let (Some(a), Some(b)) = (self.scalar_of(from)?, self.scalar_of(to)?) else {
                    return Err("reinterprets a value that isn't a number".to_owned());
                };
                self.operand(&args[0])?;
                let instr = match (a, b) {
                    (Scalar::F32, Scalar::I32 { .. }) => Some(I::I32ReinterpretF32),
                    (Scalar::I32 { .. }, Scalar::F32) => Some(I::F32ReinterpretI32),
                    (Scalar::F64, Scalar::I64 { .. }) => Some(I::I64ReinterpretF64),
                    (Scalar::I64 { .. }, Scalar::F64) => Some(I::F64ReinterpretI64),
                    // A pointer as an address (the prelude's `Option::take`).
                    (Scalar::I32 { .. }, Scalar::I32 { .. })
                    | (Scalar::I64 { .. }, Scalar::I64 { .. }) => None,
                    _ => return Err("reinterprets between types of different sizes".to_owned()),
                };
                if let Some(instr) = instr {
                    self.emit(instr);
                }
                self.store_result(dest, b)
            }
            Intrinsic::ArrayLen(t) => {
                let n = match t {
                    Ty::Array(_, n) if *n != oxeon_types::check::ARRAY_LEN_UNKNOWN => *n,
                    _ => return Err("uses `__array_len` on a type that isn't an array".to_owned()),
                };
                self.emit(I::I32Const(n as i32));
                self.store_result(dest, u32_s)
            }
            Intrinsic::ArrayBytes(t) => {
                let size = self.lcx.layout(t)?.size;
                // Values of size 0 take no memory, however many there are.
                if let Some(max) = u32::MAX.checked_div(size) {
                    let count = local_of(self, &args[0])?;
                    // More than fits in the address space: trap.
                    self.emit(I::LocalGet(count));
                    self.emit(I::I32Const(max as i32));
                    self.emit(I::I32GtU);
                    self.emit(I::If(BlockType::Empty));
                    self.emit(I::Unreachable);
                    self.emit(I::End);
                    self.emit(I::LocalGet(count));
                    self.emit(I::I32Const(size as i32));
                    self.emit(I::I32Mul);
                } else {
                    self.emit(I::I32Const(0));
                }
                self.store_result(dest, u32_s)
            }
            Intrinsic::Write(t) => {
                let addr = local_of(self, &args[0])?;
                match self.class(t)? {
                    Class::None => Ok(()),
                    Class::Scalar(s) => {
                        self.emit(I::LocalGet(addr));
                        self.operand(&args[1])?;
                        self.store(s, 0);
                        Ok(())
                    }
                    Class::Memory(_) => self.copy_operand_to(&args[1], addr, 0),
                }
            }
            Intrinsic::Read(t) => {
                let addr = local_of(self, &args[0])?;
                match self.class(t)? {
                    Class::None => Ok(()),
                    Class::Scalar(s) => {
                        self.emit(I::LocalGet(addr));
                        self.load(s, 0);
                        self.store_result(dest, s)
                    }
                    Class::Memory(layout) => {
                        let Access::Memory { base, offset, .. } = self.access(dest)? else {
                            return Err("reads a struct into a place it can't address".to_owned());
                        };
                        self.push_address(base, offset);
                        self.emit(I::LocalGet(addr));
                        self.copy_bytes(layout.size);
                        Ok(())
                    }
                }
            }
            Intrinsic::Ref(_) => {
                self.operand(&args[0])?;
                self.store_result(dest, POINTER)
            }
            Intrinsic::Random => {
                let import = self.calls.borrow_mut().import("random");
                self.emit(I::Call(import));
                self.store_result(dest, Scalar::I64 { signed: false })
            }
            // A WASI function: its arguments, then the call; its result (an
            // error number), if it has one.
            Intrinsic::Wasi(name) => {
                let results = match crate::wasi_signature(name) {
                    Some((_, results)) => results,
                    // An extension's function (`oxeon_ext_test/add`): its
                    // declaration's signature, of integers.
                    None if name
                        .split_once('/')
                        .is_some_and(|(m, _)| oxeon_host::extension_of(m).is_some()) =>
                    {
                        let int = |s: Option<Scalar>| match s {
                            Some(s @ (Scalar::I32 { .. } | Scalar::I64 { .. })) => Ok(s.val_type()),
                            _ => Err(format!(
                                "calls the extension function `{name}` with a value that isn't an integer: an extension's functions take and give `i32`s and `i64`s"
                            )),
                        };
                        let params = args
                            .iter()
                            .map(|a| int(self.operand_scalar(a)?))
                            .collect::<Result<Vec<_>>>()?;
                        let result_ty = self.body.place_ty(dest);
                        let results = if matches!(result_ty, oxeon_types::Ty::Tuple(ref t) if t.is_empty())
                        {
                            Vec::new()
                        } else {
                            vec![int(self.scalar_of(&result_ty)?)?]
                        };
                        let key = crate::wasi_import_name(name);
                        let mut calls = self.calls.borrow_mut();
                        match calls.ext_signatures.get(key) {
                            // Two declarations of one function must agree:
                            // the module imports it once.
                            Some((p, r)) if (p, r) != (&params, &results) => {
                                return Err(format!(
                                    "declares the extension function `{name}` with another signature than elsewhere"
                                ));
                            }
                            _ => {
                                calls.ext_signatures.insert(key, (params, results.clone()));
                            }
                        }
                        results
                    }
                    None => {
                        return Err(format!(
                            "uses the WASI function `{name}`, which Oxeon doesn't know"
                        ));
                    }
                };
                let import = self
                    .calls
                    .borrow_mut()
                    .import(crate::wasi_import_name(name));
                for a in args {
                    self.operand(a)?;
                }
                self.emit(I::Call(import));
                match results.first() {
                    None => Ok(()),
                    Some(ValType::I64) => self.store_result(dest, Scalar::I64 { signed: false }),
                    Some(_) => self.store_result(
                        dest,
                        Scalar::I32 {
                            signed: true,
                            bits: 32,
                        },
                    ),
                }
            }
            Intrinsic::PanicMessage => {
                let import = self.calls.borrow_mut().import("panic_message");
                self.emit(I::Call(import));
                self.store_result(dest, Scalar::I64 { signed: false })
            }
            Intrinsic::Exit => {
                let import = self.calls.borrow_mut().import("exit");
                self.operand(&args[0])?;
                self.emit(I::Call(import));
                self.emit(I::Unreachable);
                Ok(())
            }
            Intrinsic::Abort => {
                let import = self.calls.borrow_mut().import("abort");
                self.emit(I::Call(import));
                self.emit(I::Unreachable);
                Ok(())
            }
            Intrinsic::Catch(f) => {
                let Ty::Closure(id, generics) = f else {
                    return Err("catches a panic in something other than a closure".to_owned());
                };
                // The host calls the closure's body through the table (the
                // module's `oxeon_call`), with its environment.
                let index = self.calls.borrow_mut().closure(*id, generics)?;
                let slot = self.calls.borrow_mut().table_slot(index);
                let import = self.calls.borrow_mut().import("catch");
                let sp = self.new_local(u32_s);
                self.emit(I::GlobalGet(SP));
                self.emit(I::LocalSet(sp));
                self.emit(I::I32Const(slot as i32));
                // Its environment: by address, or a 32-bit value.
                let env = self.class(&self.body.operand_ty(&args[0]))?;
                let passed = match env {
                    Class::Memory(_) => true,
                    Class::Scalar(s) => s.val_type() == ValType::I32,
                    _ => false,
                };
                if !passed {
                    return Err("catches a panic in a closure it can't pass to the host".to_owned());
                }
                // A panic in the closure unwinds what's in it, not what's
                // around: the list of cleanups starts afresh.
                let unwind = self.new_local(u32_s);
                self.emit(I::GlobalGet(UNWIND));
                self.emit(I::LocalSet(unwind));
                self.emit(I::I32Const(0));
                self.emit(I::GlobalSet(UNWIND));
                self.argument(&args[0])?;
                self.emit(I::Call(import));
                self.emit(I::LocalGet(unwind));
                self.emit(I::GlobalSet(UNWIND));
                self.emit(I::I32Const(0));
                self.emit(I::GlobalSet(UNWINDING));
                // A panic left the stack where it was: back to this frame's.
                let caught = self.new_local(u32_s);
                self.emit(I::LocalSet(caught));
                self.emit(I::LocalGet(sp));
                self.emit(I::GlobalSet(SP));
                self.emit(I::LocalGet(caught));
                self.store_result(
                    dest,
                    Scalar::I32 {
                        signed: false,
                        bits: 1,
                    },
                )
            }
            Intrinsic::Wait => {
                let import = self.calls.borrow_mut().import("wait");
                for a in args {
                    self.operand(a)?;
                }
                self.emit(I::Call(import));
                self.store_result(
                    dest,
                    Scalar::I32 {
                        signed: false,
                        bits: 32,
                    },
                )
            }
            Intrinsic::Static(def) => self.static_ref(*def, dest),
            // The constant's value into its place, at each use (the same
            // value each time), then the place's address.
            Intrinsic::Promoted => {
                let Ty::Ref(_, ty) = self.body.place_ty(dest) else {
                    return Err(
                        "promotes a constant to something other than a reference".to_owned()
                    );
                };
                let layout = self.lcx.layout(&ty)?;
                let slot =
                    self.calls
                        .borrow_mut()
                        .promoted_slot(layout.size, layout.align.max(1)) as i32;
                match self.lcx.class(&ty)? {
                    Class::None => {}
                    Class::Scalar(s) => {
                        self.emit(I::I32Const(slot));
                        self.operand(&args[0])?;
                        self.store(s, 0);
                    }
                    Class::Memory(layout) => {
                        let Operand::Copy(place) = &args[0] else {
                            return Err("promotes a constant struct".to_owned());
                        };
                        let Access::Memory { base, offset, .. } = self.access(place)? else {
                            return Err("promotes a value it can't address".to_owned());
                        };
                        self.emit(I::I32Const(slot));
                        self.push_address(base, offset);
                        self.copy_bytes(layout.size);
                    }
                }
                self.emit(I::I32Const(slot));
                self.store_result(dest, u32_s)
            }
            Intrinsic::Notify => {
                let import = self.calls.borrow_mut().import("notify");
                for a in args {
                    self.operand(a)?;
                }
                self.emit(I::Call(import));
                self.store_result(
                    dest,
                    Scalar::I32 {
                        signed: false,
                        bits: 32,
                    },
                )
            }
            Intrinsic::Panicking => {
                self.emit(I::GlobalGet(UNWINDING));
                self.store_result(
                    dest,
                    Scalar::I32 {
                        signed: false,
                        bits: 1,
                    },
                )
            }
            Intrinsic::Copy | Intrinsic::Fill => {
                let len = local_of(self, &args[2])?;
                self.operand(&args[0])?;
                self.operand(&args[1])?;
                self.emit(I::LocalGet(len));
                self.emit(if matches!(kind, Intrinsic::Fill) {
                    I::MemoryFill(0)
                } else {
                    I::MemoryCopy {
                        src_mem: 0,
                        dst_mem: 0,
                    }
                });
                self.charge_bytes(len);
                Ok(())
            }
            Intrinsic::Opaque => Err("uses something that isn't defined in this file".to_owned()),
            Intrinsic::ElementRef(t) => {
                let size = self.lcx.layout(t)?.size;
                self.operand(&args[0])?;
                self.operand(&args[1])?;
                if size != 1 {
                    self.emit(I::I32Const(size as i32));
                    self.emit(I::I32Mul);
                }
                self.emit(I::I32Add);
                self.store_result(dest, POINTER)
            }
        }
    }

    /// Calls method slot `method` of the `&dyn Trait` in `args[0]`: its data
    /// pointer is the `self` argument, and its method table says which
    /// function to call.
    pub(super) fn call_dyn(&mut self, method: usize, args: &[Operand], dest: &Place) -> Result<()> {
        let Operand::Copy(receiver) = &args[0] else {
            return Err("calls a `dyn` method on a constant".to_owned());
        };
        // A `dyn FnOnce` moved out of its box (`*b`): the box is laid out as
        // a reference to it. (Only that: a `self: Box<Self>` method of
        // another trait would take the value's address for its box.)
        let mut receiver = receiver.clone();
        if let Ty::Dyn(d, ..) = self.body.place_ty(&receiver) {
            if self.lcx.res.def(d).name != "FnOnce" {
                return Err("calls a `self: Box<Self>` method of a `dyn` trait".to_owned());
            }
            receiver.projection.pop();
        }
        let Access::Memory {
            base: fat,
            offset: fat_offset,
            ..
        } = self.access(&receiver)?
        else {
            return Err("calls a `dyn` method on something that isn't a `&dyn`".to_owned());
        };
        let mut params = Vec::new();
        let dest_class = self.class(&self.body.place_ty(dest))?;
        let result = match dest_class {
            Class::Memory(_) => {
                params.push(ValType::I32);
                self.push_result_address(dest)?
            }
            _ => None,
        };
        // `self`: the data pointer.
        self.emit(I::LocalGet(fat));
        self.load(POINTER, fat_offset);
        params.push(ValType::I32);
        for a in &args[1..] {
            // A lent query: its rows and count, as every function taking
            // its type has them (`ParamRepr::Query`).
            if self.lent_query(a).is_some() {
                params.extend([ValType::I32, ValType::I32]);
                self.argument(a)?;
                continue;
            }
            params.push(match self.class(&self.body.operand_ty(a))? {
                Class::Scalar(s) => s.val_type(),
                Class::Memory(_) => ValType::I32,
                Class::None => continue,
            });
            self.argument(a)?;
        }
        let results = match dest_class {
            Class::Scalar(s) => vec![s.val_type()],
            _ => Vec::new(),
        };
        // The slot: the table's start for this type, plus the method.
        self.emit(I::LocalGet(fat));
        self.load(POINTER, fat_offset + 4);
        // (Slot 0 drops a boxed one, slot 1 one where it is; the methods
        // follow the table's header.)
        let slot = match method {
            oxeon_mir::DYN_DROP => 0,
            oxeon_mir::DYN_DROP_IN_PLACE => 1,
            oxeon_mir::DYN_FREE => crate::instances::DYN_HEADER + 1,
            _ => method + crate::instances::DYN_HEADER,
        };
        self.emit(I::I32Const(slot as i32));
        self.emit(I::I32Add);
        let type_index = self.calls.borrow_mut().indirect_type(params, results);
        self.emit(I::CallIndirect {
            type_index,
            table_index: 0,
        });
        if let Class::Scalar(s) = dest_class {
            self.store_result(dest, s)?;
        }
        self.load_result(dest, result);
        Ok(())
    }

    /// Pushes the size (or the alignment) of the `t` that `r`, a wide
    /// reference, points to: a `dyn Trait`'s from its method table, then
    /// the structs around it (`RcBox<RefCell<dyn Shape>>`) laid out as
    /// they would be around that type.
    fn size_of_dyn(&mut self, t: &Ty, r: &Operand, want_size: bool) -> Result<()> {
        let u32_s = Scalar::I32 {
            signed: false,
            bits: 32,
        };
        // Each struct on the way: its last field's offset, and the
        // alignment of the fields before it.
        let mut levels = Vec::new();
        let mut cur = t.clone();
        while let Ty::Adt(..) = cur {
            let layout = self.lcx.layout(&cur)?;
            let crate::layout::Shape::Struct(fields) = &layout.shape else {
                return Err("takes the size of an enum that isn't sized".to_owned());
            };
            let Some((last, rest)) = fields.split_last() else {
                return Err("takes the size of an empty struct".to_owned());
            };
            let mut prefix_align = 1;
            for f in rest {
                prefix_align = prefix_align.max(self.lcx.layout(&f.ty)?.align);
            }
            levels.push((last.offset, prefix_align));
            cur = last.ty.clone();
        }
        let Operand::Copy(place) = r else {
            return Err("takes the size of a constant".to_owned());
        };
        let Access::Memory { base, offset, .. } = self.access(place)? else {
            return Err("takes the size of something that isn't a wide reference".to_owned());
        };
        // The `dyn`'s size and alignment, from slots 2 and 3.
        let slot = |e: &mut Self, n: u32| {
            let w = e.new_local(u32_s);
            e.emit(I::LocalGet(base));
            e.load(POINTER, offset);
            e.emit(I::LocalGet(base));
            e.load(POINTER, offset + 4);
            e.emit(I::I32Const(n as i32));
            e.emit(I::I32Add);
            let type_index = e
                .calls
                .borrow_mut()
                .indirect_type(vec![ValType::I32], vec![ValType::I32]);
            e.emit(I::CallIndirect {
                type_index,
                table_index: 0,
            });
            e.emit(I::LocalSet(w));
            w
        };
        let size = slot(self, crate::instances::DYN_SIZE_SLOT);
        let align = slot(self, crate::instances::DYN_ALIGN_SLOT);
        for &(at, prefix_align) in levels.iter().rev() {
            // align = max(align, prefix_align)
            self.emit(I::LocalGet(align));
            self.emit(I::I32Const(prefix_align as i32));
            self.emit(I::LocalGet(align));
            self.emit(I::I32Const(prefix_align as i32));
            self.emit(I::I32GtU);
            self.emit(I::Select);
            self.emit(I::LocalSet(align));
            // size = (at + size + align - 1) & -align
            self.emit(I::LocalGet(size));
            self.emit(I::I32Const(at as i32 - 1));
            self.emit(I::I32Add);
            self.emit(I::LocalGet(align));
            self.emit(I::I32Add);
            self.emit(I::I32Const(0));
            self.emit(I::LocalGet(align));
            self.emit(I::I32Sub);
            self.emit(I::I32And);
            self.emit(I::LocalSet(size));
        }
        self.emit(I::LocalGet(if want_size { size } else { align }));
        Ok(())
    }

    /// Calls the function whose table slot is the `fn` pointer `func`.
    pub(super) fn call_pointer(
        &mut self,
        func: &Operand,
        args: &[Operand],
        dest: &Place,
    ) -> Result<()> {
        let mut params = Vec::new();
        let dest_class = self.class(&self.body.place_ty(dest))?;
        let result = match dest_class {
            Class::Memory(_) => {
                params.push(ValType::I32);
                self.push_result_address(dest)?
            }
            _ => None,
        };
        for a in args {
            // A lent query: its rows and count, as every function taking
            // its type has them (`ParamRepr::Query`).
            if self.lent_query(a).is_some() {
                params.extend([ValType::I32, ValType::I32]);
                self.argument(a)?;
                continue;
            }
            params.push(match self.class(&self.body.operand_ty(a))? {
                Class::Scalar(s) => s.val_type(),
                Class::Memory(_) => ValType::I32,
                Class::None => continue,
            });
            self.argument(a)?;
        }
        let results = match dest_class {
            Class::Scalar(s) => vec![s.val_type()],
            _ => Vec::new(),
        };
        self.operand(func)?;
        let type_index = self.calls.borrow_mut().indirect_type(params, results);
        self.emit(I::CallIndirect {
            type_index,
            table_index: 0,
        });
        if let Class::Scalar(s) = dest_class {
            self.store_result(dest, s)?;
        }
        self.load_result(dest, result);
        Ok(())
    }

    /// Stores the number a call left on the stack into `dest`.
    pub(super) fn store_result(&mut self, dest: &Place, s: Scalar) -> Result<()> {
        // Park it while finding where it goes.
        let parked = self.new_local(s);
        self.emit(I::LocalSet(parked));
        match self.access(dest)? {
            Access::Local(w) => {
                self.emit(I::LocalGet(parked));
                self.emit(I::LocalSet(w));
            }
            Access::Scalar { base, offset, s } => {
                self.emit(I::LocalGet(base));
                self.emit(I::LocalGet(parked));
                self.store(s, offset);
            }
            _ => {}
        }
        Ok(())
    }
}
