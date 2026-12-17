//! Places in linear memory, loads and stores, and the allocator.

use super::*;

impl Emitter<'_, '_> {
    pub(super) fn class(&self, ty: &Ty) -> Result<Class> {
        self.lcx.class(ty)
    }

    pub(super) fn scalar_of(&self, ty: &Ty) -> Result<Option<Scalar>> {
        Ok(match self.class(ty)? {
            Class::Scalar(s) => Some(s),
            Class::None => None,
            Class::Memory(_) => return Err("does arithmetic on a struct".to_owned()),
        })
    }

    /// Finds where a place lives. May emit loads (into fresh locals) to
    /// follow pointers stored in memory, so call it before pushing the
    /// operation's other operands.
    pub(super) fn access(&mut self, place: &Place) -> Result<Access> {
        let mut ty = self.body.local_ty(place.local).clone();
        // Either a value in a local, or memory at base + offset.
        let mut local: Option<u32> = None;
        let mut mem: Option<(u32, u32)> = None;
        match &self.reprs[place.local.index()] {
            Repr::None => {
                if place.projection.is_empty() {
                    return Ok(Access::None);
                }
                return Err("uses a field of `()`".to_owned());
            }
            Repr::Value(w) => local = Some(*w),
            Repr::Memory { base, offset } => mem = Some((*base, *offset)),
            Repr::Query { .. } => return Err("uses a query as a value".to_owned()),
        }
        let mut variant: Option<DefId> = None;
        for p in &place.projection {
            match p {
                Projection::Deref => {
                    let (Ty::Ref(_, inner) | Ty::Box(inner)) = ty else {
                        return Err("dereferences something that isn't a reference".to_owned());
                    };
                    let pointer = match (local, mem) {
                        (Some(w), _) => w,
                        (None, Some((base, offset))) => {
                            // A reference stored in memory: load it first.
                            let w = self.new_local(POINTER);
                            self.emit(I::LocalGet(base));
                            self.load(POINTER, offset);
                            self.emit(I::LocalSet(w));
                            w
                        }
                        (None, None) => unreachable!(),
                    };
                    local = None;
                    mem = Some((pointer, 0));
                    ty = *inner;
                }
                Projection::Downcast(v) => variant = Some(*v),
                Projection::Field { name, ty: field_ty } => {
                    let Some((base, offset)) = mem else {
                        return Err("reads a field of a value it can't address".to_owned());
                    };
                    let layout = self.lcx.layout(&ty)?;
                    let (at, _) = layout
                        .field(variant, name)
                        .ok_or("reads an unknown field")?;
                    mem = Some((base, offset + at));
                    ty = field_ty.clone();
                    variant = None;
                }
            }
        }
        if let Some(w) = local {
            return Ok(Access::Local(w));
        }
        let (base, offset) = mem.expect("one of the two");
        Ok(match self.class(&ty)? {
            Class::None => Access::None,
            Class::Scalar(s) => Access::Scalar { base, offset, s },
            Class::Memory(layout) => Access::Memory {
                base,
                offset,
                layout,
            },
        })
    }

    pub(super) fn push_address(&mut self, base: u32, offset: u32) {
        self.emit(I::LocalGet(base));
        if offset != 0 {
            self.emit(I::I32Const(offset as i32));
            self.emit(I::I32Add);
        }
    }

    /// Copies `size` bytes; the destination and source addresses are on
    /// the stack. A small copy is loads and stores, which is several times
    /// faster than `memory.copy` (a call into the engine, in Wasmtime): all
    /// the loads first, so the copy is right even when the two overlap.
    pub(super) fn copy_bytes(&mut self, size: u32) {
        if size <= SMALL_COPY_MAX {
            return self.copy_small(size);
        }
        self.emit(I::I32Const(size as i32));
        self.emit(I::MemoryCopy {
            src_mem: 0,
            dst_mem: 0,
        });
        if size >= BULK_CHARGE_MIN {
            self.emit(I::GlobalGet(FUEL));
            self.emit(I::I64Const(i64::from(size / BULK_BYTES_PER_FUEL)));
            self.emit(I::I64Sub);
            self.emit(I::GlobalSet(FUEL));
        }
    }

    /// The address the code ends with (before `end`), when it's a local
    /// plus a constant (`local.get b` or `local.get b; i32.const k;
    /// i32.add`): where that code starts, `b` and `k`. Code another part
    /// of the emitter patches or may take out later isn't one.
    fn simple_address(&self, end: usize) -> Option<(usize, u32, u32)> {
        let (start, base, offset) = match self.code.get(end.checked_sub(3)?..end)? {
            [I::LocalGet(b), I::I32Const(k), I::I32Add] if *k >= 0 => (end - 3, *b, *k as u32),
            [.., I::LocalGet(b)] => (end - 1, *b, 0),
            _ => return None,
        };
        let touched = |at: usize| at >= start && at < end;
        if self.slot_at.is_some_and(touched)
            || self.frame_patches.iter().any(|&at| touched(at))
            || self.registering.iter().any(|&(a, b)| a < end && start < b)
        {
            return None;
        }
        Some((start, base, offset))
    }

    fn copy_small(&mut self, size: u32) {
        let mut chunks = Vec::new();
        let mut at = 0;
        for width in [8, 4, 2, 1] {
            while size - at >= width {
                chunks.push((at, width));
                at += width;
            }
        }
        // Both addresses a local plus a constant (a frame slot, a field
        // behind a reference): the constants become the loads' and
        // stores' offsets, and nothing is kept in locals but what's read
        // ahead of overlapping stores.
        let end = self.code.len();
        if let Some((s_start, src, s_off)) = self.simple_address(end)
            && let Some((d_start, dst, d_off)) = self.simple_address(s_start)
            && s_off.checked_add(size).is_some()
            && d_off.checked_add(size).is_some()
        {
            self.code[d_start..end].fill(I::Nop);
            // In one go when nothing stored can be read after: one chunk,
            // or two places at a known distance that don't overlap (or
            // are the same).
            let apart =
                src == dst && (s_off == d_off || s_off + size <= d_off || d_off + size <= s_off);
            if chunks.len() == 1 || apart {
                for &(at, width) in &chunks {
                    self.emit(I::LocalGet(dst));
                    self.emit(I::LocalGet(src));
                    self.emit(Self::small_load(width, s_off + at));
                    self.emit(Self::small_store(width, d_off + at));
                }
                return;
            }
            let mut held = Vec::new();
            let (mut wide, mut narrow) = (0, 0);
            for &(at, width) in &chunks {
                let local = if width == 8 {
                    wide += 1;
                    self.copy_local(true, wide - 1)
                } else {
                    narrow += 1;
                    self.copy_local(false, narrow - 1)
                };
                self.emit(I::LocalGet(src));
                self.emit(Self::small_load(width, s_off + at));
                self.emit(I::LocalSet(local));
                held.push(local);
            }
            for (&(at, width), local) in chunks.iter().zip(held) {
                self.emit(I::LocalGet(dst));
                self.emit(I::LocalGet(local));
                self.emit(Self::small_store(width, d_off + at));
            }
            return;
        }
        let (dst, src) = match self.copy_locals.addrs {
            Some(a) => a,
            None => {
                let a = (self.new_local(POINTER), self.new_local(POINTER));
                self.copy_locals.addrs = Some(a);
                a
            }
        };
        self.emit(I::LocalSet(src));
        self.emit(I::LocalSet(dst));
        let (mut wide, mut narrow) = (0, 0);
        let mut held = Vec::new();
        for &(at, width) in &chunks {
            let local = if width == 8 {
                wide += 1;
                self.copy_local(true, wide - 1)
            } else {
                narrow += 1;
                self.copy_local(false, narrow - 1)
            };
            let m = MemArg {
                offset: u64::from(at),
                align: 0,
                target: wasm_encoder::MemArgTarget::Memory(0),
                ordering: None,
            };
            self.emit(I::LocalGet(src));
            self.emit(match width {
                8 => I::I64Load(m),
                4 => I::I32Load(m),
                2 => I::I32Load16U(m),
                _ => I::I32Load8U(m),
            });
            self.emit(I::LocalSet(local));
            held.push(local);
        }
        for (&(at, width), local) in chunks.iter().zip(held) {
            let m = MemArg {
                offset: u64::from(at),
                align: 0,
                target: wasm_encoder::MemArgTarget::Memory(0),
                ordering: None,
            };
            self.emit(I::LocalGet(dst));
            self.emit(I::LocalGet(local));
            self.emit(match width {
                8 => I::I64Store(m),
                4 => I::I32Store(m),
                2 => I::I32Store16(m),
                _ => I::I32Store8(m),
            });
        }
    }

    /// A small copy's load of `width` bytes at `offset`.
    fn small_load(width: u32, offset: u32) -> I<'static> {
        let m = MemArg {
            offset: u64::from(offset),
            align: 0,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        };
        match width {
            8 => I::I64Load(m),
            4 => I::I32Load(m),
            2 => I::I32Load16U(m),
            _ => I::I32Load8U(m),
        }
    }

    /// A small copy's store of `width` bytes at `offset`.
    fn small_store(width: u32, offset: u32) -> I<'static> {
        let m = MemArg {
            offset: u64::from(offset),
            align: 0,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        };
        match width {
            8 => I::I64Store(m),
            4 => I::I32Store(m),
            2 => I::I32Store16(m),
            _ => I::I32Store8(m),
        }
    }

    /// The `n`th local a small copy holds bytes in, an `i64` or an `i32`.
    fn copy_local(&mut self, wide: bool, n: usize) -> u32 {
        let pool = if wide {
            &self.copy_locals.i64s
        } else {
            &self.copy_locals.i32s
        };
        if let Some(&l) = pool.get(n) {
            return l;
        }
        let l = self.new_local(if wide {
            Scalar::I64 { signed: false }
        } else {
            POINTER
        });
        if wide {
            self.copy_locals.i64s.push(l);
        } else {
            self.copy_locals.i32s.push(l);
        }
        l
    }

    /// Charges a `memory.copy` or `memory.fill` of `len` bytes (a local),
    /// one fuel for each [`BULK_BYTES_PER_FUEL`], after it. The next charge
    /// point (a function's start, a loop's turn) checks what's left.
    pub(super) fn charge_bytes(&mut self, len: u32) {
        for i in [
            I::GlobalGet(FUEL),
            I::LocalGet(len),
            I::I64ExtendI32U,
            I::I64Const(i64::from(BULK_BYTES_PER_FUEL.trailing_zeros())),
            I::I64ShrU,
            I::I64Sub,
            I::GlobalSet(FUEL),
        ] {
            self.emit(i);
        }
    }

    /// Copies the operand (a struct, enum or tuple) to `dst` + `offset`.
    pub(super) fn copy_operand_to(&mut self, op: &Operand, dst: u32, offset: u32) -> Result<()> {
        // A 128-bit integer constant: its two halves.
        if let Operand::Const(c) = op
            && let ConstValue::Int(v) = c.value
            && matches!(
                c.ty,
                Ty::Int(oxeon_types::IntTy::I128 | oxeon_types::IntTy::U128)
            )
        {
            for (half, at) in [(v as u64, 0), ((v >> 64) as u64, 8)] {
                self.push_address(dst, offset + at);
                self.emit(I::I64Const(half as i64));
                self.store(Scalar::I64 { signed: false }, 0);
            }
            return Ok(());
        }
        // A lent query: its rows and count (a closure capturing it).
        if self.lent_query(op).is_some() || self.held_query(op).is_some() {
            return self.store_query(op, dst, offset);
        }
        // Find the source first: it may need loads into locals.
        let Operand::Copy(place) = op else {
            return Err("uses a constant struct".to_owned());
        };
        let Access::Memory {
            base,
            offset: src,
            layout,
        } = self.access(place)?
        else {
            return Err("copies a value it can't address".to_owned());
        };
        // A value built where it's copied to (`frame`): nothing to copy.
        if base == dst && src == offset {
            return Ok(());
        }
        self.push_address(dst, offset);
        self.push_address(base, src);
        self.copy_bytes(layout.size);
        Ok(())
    }

    /// `size` bytes from the arena, aligned to `align` (locals), their
    /// address in local `p`: the heap's top moves past them, and memory
    /// grows to fit (past the limit, the host is told, then it traps).
    pub(super) fn emit_alloc(&mut self, size: u32, align: u32, p: u32) {
        let end = self.new_local(Scalar::I32 {
            signed: false,
            bits: 32,
        });
        // p = (heap + align - 1) & -align
        self.emit(I::GlobalGet(HEAP));
        self.emit(I::LocalGet(align));
        self.emit(I::I32Add);
        self.emit(I::I32Const(1));
        self.emit(I::I32Sub);
        self.emit(I::I32Const(0));
        self.emit(I::LocalGet(align));
        self.emit(I::I32Sub);
        self.emit(I::I32And);
        self.emit(I::LocalTee(p));
        self.emit(I::LocalGet(size));
        self.emit(I::I32Add);
        self.emit(I::LocalTee(end));
        // A size that wraps around would reach the stack: trap,
        // telling the host why.
        let out_of_memory = self.calls.borrow_mut().import("out_of_memory");
        self.emit(I::LocalGet(p));
        self.emit(I::I32LtU);
        self.emit(I::If(BlockType::Empty));
        self.emit(I::LocalGet(size));
        self.emit(I::Call(out_of_memory));
        self.emit(I::Unreachable);
        self.emit(I::End);
        // Grow memory to fit (past the limit, growing traps).
        self.emit(I::LocalGet(end));
        self.emit(I::MemorySize(0));
        self.emit(I::I32Const(16));
        self.emit(I::I32Shl);
        self.emit(I::I32GtU);
        self.emit(I::If(BlockType::Empty));
        self.emit(I::LocalGet(end));
        self.emit(I::MemorySize(0));
        self.emit(I::I32Const(16));
        self.emit(I::I32Shl);
        self.emit(I::I32Sub);
        self.emit(I::I32Const(0xFFFF));
        self.emit(I::I32Add);
        self.emit(I::I32Const(16));
        self.emit(I::I32ShrU);
        self.emit(I::MemoryGrow(0));
        self.emit(I::I32Const(-1));
        self.emit(I::I32Eq);
        self.emit(I::If(BlockType::Empty));
        self.emit(I::LocalGet(size));
        self.emit(I::Call(out_of_memory));
        self.emit(I::Unreachable);
        self.emit(I::End);
        self.emit(I::End);
        self.emit(I::LocalGet(end));
        self.emit(I::GlobalSet(HEAP));
    }

    /// The size class of a block of `size` bytes aligned to `align`
    /// (locals), into local `k`, and its block's size into `bsize`
    /// ([`crate::threads::CLASSES`]).
    pub(super) fn emit_size_class(&mut self, size: u32, align: u32, k: u32, bsize: u32) {
        let scratch = [
            self.new_local(POINTER),
            self.new_local(POINTER),
            self.new_local(POINTER),
        ];
        for i in crate::threads::size_class_code(size, align, scratch, k, bsize) {
            self.emit(i);
        }
    }

    /// The address of class `k`'s list head (local), into local `slot`,
    /// making the table (a head for each class, all empty) from the heap
    /// the first time.
    pub(super) fn emit_free_list_slot(&mut self, k: u32, slot: u32) {
        self.emit(I::GlobalGet(FREE_LISTS));
        self.emit(I::I32Eqz);
        self.emit(I::If(BlockType::Empty));
        let (size, align, t) = (
            self.new_local(POINTER),
            self.new_local(POINTER),
            self.new_local(POINTER),
        );
        self.emit(I::I32Const(crate::threads::CLASSES as i32 * 4));
        self.emit(I::LocalSet(size));
        self.emit(I::I32Const(4));
        self.emit(I::LocalSet(align));
        self.emit_alloc(size, align, t);
        self.emit(I::LocalGet(t));
        self.emit(I::I32Const(0));
        self.emit(I::I32Const(crate::threads::CLASSES as i32 * 4));
        self.emit(I::MemoryFill(0));
        self.emit(I::LocalGet(t));
        self.emit(I::GlobalSet(FREE_LISTS));
        self.emit(I::End);
        self.emit(I::GlobalGet(FREE_LISTS));
        self.emit(I::LocalGet(k));
        self.emit(I::I32Const(2));
        self.emit(I::I32Shl);
        self.emit(I::I32Add);
        self.emit(I::LocalSet(slot));
    }

    /// A block for `size` bytes aligned to `align` (locals) from the
    /// free-list allocator, its address in local `p`: the first one on its
    /// class's list, or a new one from the heap (aligned to its size, up to
    /// 16).
    pub(super) fn emit_fl_alloc(&mut self, size: u32, align: u32, p: u32) {
        // Threads share the allocator's state: a function of its own,
        // behind a lock (`crate::threads`).
        if self.calls.borrow().threads {
            self.emit(I::LocalGet(size));
            self.emit(I::LocalGet(align));
            self.emit(I::Call(super::ALLOC_FN));
            self.emit(I::LocalSet(p));
            return;
        }
        let (k, slot) = (self.new_local(POINTER), self.new_local(POINTER));
        let (bsize, balign) = (self.new_local(POINTER), self.new_local(POINTER));
        self.emit_size_class(size, align, k, bsize);
        // Past 2 GiB there's no class (and no memory for it).
        let out_of_memory = self.calls.borrow_mut().import("out_of_memory");
        self.emit(I::LocalGet(k));
        self.emit(I::I32Const(crate::threads::CLASSES as i32 - 1));
        self.emit(I::I32GtU);
        self.emit(I::If(BlockType::Empty));
        self.emit(I::LocalGet(size));
        self.emit(I::Call(out_of_memory));
        self.emit(I::Unreachable);
        self.emit(I::End);
        self.emit_free_list_slot(k, slot);
        self.emit(I::LocalGet(slot));
        self.load(POINTER, 0);
        self.emit(I::LocalTee(p));
        self.emit(I::If(BlockType::Empty));
        // Take it off the list: the head becomes its link.
        self.emit(I::LocalGet(slot));
        self.emit(I::LocalGet(p));
        self.load(POINTER, 0);
        self.store(POINTER, 0);
        self.emit(I::Else);
        // A new block of its class's size, aligned to 16.
        self.emit(I::I32Const(16));
        self.emit(I::LocalSet(balign));
        self.emit_alloc(bsize, balign, p);
        self.emit(I::End);
    }

    /// Puts the block at `ptr` (locals: from `alloc(size, align)`) on its
    /// class's list.
    pub(super) fn emit_fl_free(&mut self, ptr: u32, size: u32, align: u32) {
        if self.calls.borrow().threads {
            self.emit(I::LocalGet(ptr));
            self.emit(I::LocalGet(size));
            self.emit(I::LocalGet(align));
            self.emit(I::Call(super::FREE_FN));
            return;
        }
        let (k, slot, bsize) = (
            self.new_local(POINTER),
            self.new_local(POINTER),
            self.new_local(POINTER),
        );
        self.emit_size_class(size, align, k, bsize);
        self.emit_free_list_slot(k, slot);
        // Its link is the old head; it's the new one.
        self.emit(I::LocalGet(ptr));
        self.emit(I::LocalGet(slot));
        self.load(POINTER, 0);
        self.store(POINTER, 0);
        self.emit(I::LocalGet(slot));
        self.emit(I::LocalGet(ptr));
        self.store(POINTER, 0);
    }

    pub(super) fn mem_arg(s: Scalar, offset: u32) -> MemArg {
        MemArg {
            offset: u64::from(offset),
            align: s.size().trailing_zeros(),
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        }
    }

    /// Replaces the pointer on the stack with the value at `pointer + offset`.
    pub(super) fn load(&mut self, s: Scalar, offset: u32) {
        let m = Self::mem_arg(s, offset);
        self.emit(match s {
            Scalar::I32 { bits: 1, .. } => I::I32Load8U(m),
            Scalar::I32 {
                signed: true,
                bits: 8,
            } => I::I32Load8S(m),
            Scalar::I32 {
                signed: false,
                bits: 8,
            } => I::I32Load8U(m),
            Scalar::I32 {
                signed: true,
                bits: 16,
            } => I::I32Load16S(m),
            Scalar::I32 {
                signed: false,
                bits: 16,
            } => I::I32Load16U(m),
            Scalar::I32 { .. } => I::I32Load(m),
            Scalar::I64 { .. } => I::I64Load(m),
            Scalar::F32 => I::F32Load(m),
            Scalar::F64 => I::F64Load(m),
        });
    }

    /// Stores the value on the stack at `pointer + offset` (pointer below it).
    pub(super) fn store(&mut self, s: Scalar, offset: u32) {
        let m = Self::mem_arg(s, offset);
        self.emit(match s {
            Scalar::I32 { bits: 1 | 8, .. } => I::I32Store8(m),
            Scalar::I32 { bits: 16, .. } => I::I32Store16(m),
            Scalar::I32 { .. } => I::I32Store(m),
            Scalar::I64 { .. } => I::I64Store(m),
            Scalar::F32 => I::F32Store(m),
            Scalar::F64 => I::F64Store(m),
        });
    }
}

/// Bulk memory work (`memory.copy`, `memory.fill`) costs one fuel for this
/// many bytes, besides its instruction. Wasmtime's own fuel, the backstop
/// at 16 times the budget, charges one for each byte; so the program's
/// count, which this keeps an upper bound of the work, runs out first.
pub(crate) const BULK_BYTES_PER_FUEL: u32 = 16;

/// The largest copy of a known size made with loads and stores rather than
/// `memory.copy`.
const SMALL_COPY_MAX: u32 = 64;

/// A copy of a value this large (or larger) is charged by its bytes; a
/// smaller one only as the instruction it is.
const BULK_CHARGE_MIN: u32 = 256;
