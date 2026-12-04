//! What a module whose memory threads share has of its own
//! ([`crate::CodegenOptions::threads`]): the free-list allocator as two
//! functions over state in memory, behind a lock, and the function that
//! sets the memory up once.
//!
//! Each thread is an instance of the module, with its own globals, so
//! what every thread must see lives in memory, in a block after the
//! string literals ([`STATE_SIZE`] bytes at the state's address):
//!
//! - `+0`: the heap's top, where new blocks come from;
//! - `+4`: the lock: 0 free, 1 held, 2 held with threads waiting;
//! - `+8`: whether a second thread was ever started: until then the one
//!   thread doesn't take the lock (the host sets it, `oxeon_threads_on`,
//!   while it's still the only thread running, before the new one starts);
//! - `+16`: the free lists' heads, one per size class (32 of them).

use wasm_encoder::{BlockType, Function, Instruction as I, MemArg, ValType};

/// The bytes of the allocator's state.
pub(crate) const STATE_SIZE: u32 = 144;
const HEAP_TOP: u64 = 0;
const LOCK: u64 = 4;
const THREADED: u64 = 8;
const LISTS: u64 = 16;

fn arg(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 2,
        target: wasm_encoder::MemArgTarget::Memory(0),
        ordering: None,
    }
}

/// Takes the lock at `state + 4`, once threads were started (whether
/// they were goes in local `locked`, for [`unlock`]): a compare-exchange
/// from 0 to 1 when no one has it; otherwise it's marked contended (2), and
/// the thread waits until it's given back, as a futex-based mutex does.
fn lock(f: &mut Function, state: u32, locked: u32) {
    for i in [
        I::Block(BlockType::Empty),
        I::I32Const(state as i32),
        I::I32Load(arg(THREADED)),
        I::LocalTee(locked),
        I::I32Eqz,
        I::BrIf(0),
        I::I32Const(state as i32),
        I::I32Const(0),
        I::I32Const(1),
        I::I32AtomicRmwCmpxchg(arg(LOCK)),
        I::I32Eqz,
        I::BrIf(0),
        I::Loop(BlockType::Empty),
        I::I32Const(state as i32),
        I::I32Const(2),
        I::I32AtomicRmwXchg(arg(LOCK)),
        I::I32Eqz,
        I::BrIf(1),
        I::I32Const(state as i32),
        I::I32Const(2),
        I::I64Const(-1),
        I::MemoryAtomicWait32(arg(LOCK)),
        I::Drop,
        I::Br(0),
        I::End,
        I::End,
    ] {
        f.instruction(&i);
    }
}

/// Gives the lock back (if [`lock`] took it), waking a waiting thread if
/// there's one.
fn unlock(f: &mut Function, state: u32, locked: u32) {
    for i in [
        I::LocalGet(locked),
        I::If(BlockType::Empty),
        I::I32Const(state as i32),
        I::I32Const(0),
        I::I32AtomicRmwXchg(arg(LOCK)),
        I::I32Const(2),
        I::I32Eq,
        I::If(BlockType::Empty),
        I::I32Const(state as i32),
        I::I32Const(1),
        I::MemoryAtomicNotify(arg(LOCK)),
        I::Drop,
        I::End,
        I::End,
    ] {
        f.instruction(&i);
    }
}

/// The size class of the block for `size` bytes aligned to `align`
/// (locals) into local `k`: the exponent of the power of two at or above
/// both, and 16 (as [`crate::emit`]'s allocator rounds).
fn size_class(f: &mut Function, size: u32, align: u32, k: u32) {
    for i in [
        I::LocalGet(size),
        I::LocalGet(align),
        I::LocalGet(size),
        I::LocalGet(align),
        I::I32GtU,
        I::Select,
        I::LocalTee(k),
        I::I32Const(16),
        I::LocalGet(k),
        I::I32Const(16),
        I::I32GtU,
        I::Select,
        I::I32Const(1),
        I::I32Sub,
        I::I32Clz,
        I::LocalSet(k),
        I::I32Const(32),
        I::LocalGet(k),
        I::I32Sub,
        I::LocalSet(k),
    ] {
        f.instruction(&i);
    }
}

/// `alloc(size, align) -> address`: the first block on its class's list,
/// or a new one from the heap (aligned to its size, up to 16), growing
/// memory to fit. Out of memory, it tells the host (`out_of_memory`, the
/// import at `out_of_memory`) and traps, after giving the lock back.
pub(crate) fn alloc_fn(state: u32, out_of_memory: u32) -> Function {
    // Locals after the parameters (size 0, align 1): k, slot, p, block
    // size, block alignment, end, whether it's locked.
    let (size, align, k, slot, p, bsize, balign, end, locked) = (0, 1, 2, 3, 4, 5, 6, 7, 8);
    let mut f = Function::new([(7, ValType::I32)]);
    let fail = |f: &mut Function| {
        unlock(f, state, locked);
        f.instruction(&I::LocalGet(size));
        f.instruction(&I::Call(out_of_memory));
        f.instruction(&I::Unreachable);
    };
    size_class(&mut f, size, align, k);
    // Past 2 GiB there's no class (and no memory for it).
    f.instruction(&I::LocalGet(k));
    f.instruction(&I::I32Const(31));
    f.instruction(&I::I32GtU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(size));
    f.instruction(&I::Call(out_of_memory));
    f.instruction(&I::Unreachable);
    f.instruction(&I::End);
    for i in [
        I::I32Const(state as i32 + LISTS as i32),
        I::LocalGet(k),
        I::I32Const(2),
        I::I32Shl,
        I::I32Add,
        I::LocalSet(slot),
    ] {
        f.instruction(&i);
    }
    lock(&mut f, state, locked);
    for i in [
        I::LocalGet(slot),
        I::I32Load(arg(0)),
        I::LocalTee(p),
        I::If(BlockType::Empty),
        // Off the list: its head becomes the block's link.
        I::LocalGet(slot),
        I::LocalGet(p),
        I::I32Load(arg(0)),
        I::I32Store(arg(0)),
        I::Else,
        // A new block: 1 << k bytes (at least 16), aligned to 16.
        I::I32Const(1),
        I::LocalGet(k),
        I::I32Shl,
        I::LocalSet(bsize),
        I::I32Const(16),
        I::LocalSet(balign),
        // p = (top + balign - 1) & -balign; end = p + bsize
        I::I32Const(state as i32),
        I::I32Load(arg(HEAP_TOP)),
        I::LocalGet(balign),
        I::I32Add,
        I::I32Const(1),
        I::I32Sub,
        I::I32Const(0),
        I::LocalGet(balign),
        I::I32Sub,
        I::I32And,
        I::LocalTee(p),
        I::LocalGet(bsize),
        I::I32Add,
        I::LocalTee(end),
        I::LocalGet(p),
        I::I32LtU,
        I::If(BlockType::Empty),
    ] {
        f.instruction(&i);
    }
    fail(&mut f);
    for i in [
        I::End,
        // Grow memory to fit.
        I::LocalGet(end),
        I::MemorySize(0),
        I::I32Const(16),
        I::I32Shl,
        I::I32GtU,
        I::If(BlockType::Empty),
        I::LocalGet(end),
        I::MemorySize(0),
        I::I32Const(16),
        I::I32Shl,
        I::I32Sub,
        I::I32Const(0xFFFF),
        I::I32Add,
        I::I32Const(16),
        I::I32ShrU,
        I::MemoryGrow(0),
        I::I32Const(-1),
        I::I32Eq,
        I::If(BlockType::Empty),
    ] {
        f.instruction(&i);
    }
    fail(&mut f);
    for i in [
        I::End,
        I::End,
        I::I32Const(state as i32),
        I::LocalGet(end),
        I::I32Store(arg(HEAP_TOP)),
        I::End,
    ] {
        f.instruction(&i);
    }
    unlock(&mut f, state, locked);
    f.instruction(&I::LocalGet(p));
    f.instruction(&I::End);
    f
}

/// `free(ptr, size, align)`: the block goes on its class's list.
pub(crate) fn free_fn(state: u32) -> Function {
    let (ptr, size, align, k, slot, locked) = (0, 1, 2, 3, 4, 5);
    let mut f = Function::new([(3, ValType::I32)]);
    size_class(&mut f, size, align, k);
    for i in [
        I::I32Const(state as i32 + LISTS as i32),
        I::LocalGet(k),
        I::I32Const(2),
        I::I32Shl,
        I::I32Add,
        I::LocalSet(slot),
    ] {
        f.instruction(&i);
    }
    lock(&mut f, state, locked);
    // Its link is the old head; it's the new one.
    for i in [
        I::LocalGet(ptr),
        I::LocalGet(slot),
        I::I32Load(arg(0)),
        I::I32Store(arg(0)),
        I::LocalGet(slot),
        I::LocalGet(ptr),
        I::I32Store(arg(0)),
    ] {
        f.instruction(&i);
    }
    unlock(&mut f, state, locked);
    f.instruction(&I::End);
    f
}

/// `oxeon_threads_on()`: from now on, the allocator takes its lock. The
/// host calls it before it starts a second thread, while the one calling
/// is the only one running.
pub(crate) fn threads_on_fn(state: u32) -> Function {
    let mut f = Function::new([]);
    for i in [
        I::I32Const(state as i32),
        I::I32Const(1),
        I::I32AtomicStore(arg(THREADED)),
        I::End,
    ] {
        f.instruction(&i);
    }
    f
}

/// `oxeon_init()`, which the host calls once, before any thread runs:
/// copies the string literals (`strings` bytes, the passive segment 0)
/// to `at`, and starts the heap at `heap`.
pub(crate) fn init_fn(at: u32, strings: u32, state: u32, heap: u32) -> Function {
    let mut f = Function::new([]);
    if strings > 0 {
        for i in [
            I::I32Const(at as i32),
            I::I32Const(0),
            I::I32Const(strings as i32),
            I::MemoryInit {
                mem: 0,
                data_index: 0,
            },
            I::DataDrop(0),
        ] {
            f.instruction(&i);
        }
    }
    for i in [
        I::I32Const(state as i32),
        I::I32Const(heap as i32),
        I::I32Store(arg(HEAP_TOP)),
        I::End,
    ] {
        f.instruction(&i);
    }
    f
}
