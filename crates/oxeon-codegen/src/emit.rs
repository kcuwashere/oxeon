//! WebAssembly for one MIR body.
//!
//! WebAssembly has no `goto`: control flow is nested `block`s (which a
//! branch exits), `loop`s (which a branch restarts) and `if`s. The MIR's
//! control-flow graph is turned back into that shape with the algorithm
//! from Norman Ramsey's "Beyond Relooper" (ICFP 2022):
//!
//! - walk the dominator tree, visiting blocks in reverse postorder;
//! - a block reached by a back edge is a loop header and gets a `loop`;
//! - a block with several forward predecessors (a merge point) is emitted
//!   after a `block` that wraps the code jumping to it, so jumping there is
//!   `br` out of that `block`;
//! - any other block has a single predecessor and is emitted inline where
//!   it's jumped to.
//!
//! This works for every reducible graph, which is all that lowering
//! structured source code produces. Values cross blocks only through
//! locals, so every `block`, `loop` and `if` has an empty block type.
//!
//! # Values in memory
//!
//! Numbers, `bool`, `char` and references live in WebAssembly locals.
//! Structs, enums and tuples live in linear memory: each such local gets a
//! slot in the function's stack frame, which is carved out of a shadow
//! stack (global 0, the stack pointer, growing down). Such values are
//! passed as a pointer to a copy the callee owns, and returned by writing
//! through a hidden first parameter.

mod atomics;
mod calls;
mod memory;
mod values;
mod wide;

use oxeon_types::fast::HashSet;
use std::cell::RefCell;
use std::rc::Rc;

use oxeon_diagnostics::Span;
use oxeon_mir::{
    AggregateKind, BasicBlock, Body, ConstValue, HostFn, Intrinsic, Operand, Place, Projection,
    Rvalue, Statement, Terminator,
};
use oxeon_syntax::ast::{BinaryOp, UnaryOp};
use oxeon_types::{DefId, Ty};
use wasm_encoder::{BlockType, Function, Instruction as I, MemArg, ValType};

use crate::layout::{Class, LayoutCx, TyLayout};
use crate::{
    Instances, POINTER, ParamRepr, QueryLocal, Result, RetRepr, Scalar, align_to, scalar_name,
};

/// The stack pointer global.
const SP: u32 = 0;
/// The heap pointer global (the next free byte of the call's arena).
const HEAP: u32 = 2;
/// The fuel global (`oxeon_fuel`, an `i64`): what's left of the call's
/// budget. Functions charge it on entry and loops on each iteration, and a
/// mod that runs out traps, in any WebAssembly engine.
pub(crate) const FUEL: u32 = 3;
/// The free-list allocator's table (an `i32` address, 0 until it's made):
/// a list head for each size class, a power of two.
pub(crate) const FREE_LISTS: u32 = 4;
/// The innermost registered cleanup (`oxeon_unwind`): the address of an
/// entry in a frame, `(next: i32, cleanup's table slot: i32)`, or 0.
pub(crate) const UNWIND: u32 = 5;
/// Whether a panic is unwinding now (a panic in a cleanup doesn't unwind).
pub(crate) const UNWINDING: u32 = 6;
/// Provisional index of the function that unwinds (calls the registered
/// cleanups), in calls.
pub(crate) const UNWIND_FN: u32 = IMPORT_BASE - 1;
/// Provisional indices of a threads module's allocator functions
/// ([`crate::threads`]).
pub(crate) const FREE_FN: u32 = IMPORT_BASE - 2;
pub(crate) const ALLOC_FN: u32 = IMPORT_BASE - 3;
/// In a threads module, the lowest address this instance's stack may
/// reach (`oxeon_stack_limit`): its frames are checked against it.
pub(crate) const STACK_LIMIT: u32 = 7;
/// In a module without threads, the current run of its `static`s
/// (`oxeon_statics_epoch`): one whose state word differs is initialized
/// again on its next use.
pub(crate) const STATICS_EPOCH: u32 = 7;

/// How a MIR local is stored.
#[derive(Clone)]
enum Repr {
    /// `()` and `!`: nothing.
    None,
    Value(u32),
    /// In memory, at `offset` from the address held in local `base` (the
    /// frame pointer for the function's own values, a parameter for values
    /// passed in).
    Memory {
        base: u32,
        offset: u32,
    },
    /// A Bevy query parameter: rows pointer and row count.
    Query {
        rows: u32,
        count: u32,
        query: QueryLocal,
    },
}

/// Gives each `&Query`/`&mut Query` local made from a query (`&q`, `&mut
/// q`, `&*q`, a copy of a lent one) its source's rows and count: a query
/// has no address, so lending one passes those two locals
/// ([`crate::candidates::lent_query`]). The rows must be laid out as a
/// lent query's of that type, which `system_param` sees to for the
/// queries a system lends.
///
/// A local given its query by one assignment, from a local never written
/// again, shares its source's locals: the assignment emits no code (or
/// loads it, [`Emitter::load_query`]). Any other (assigned again, as
/// `cur = b` or an `if`'s arms; a call's result; a lent parameter
/// assigned; one copied from such a local) has locals of its own, written
/// at each assignment ([`Emitter::copy_query`]), checked against its type
/// as every store of a lent query is. A function returning one writes it
/// to the caller's memory as [`Emitter::store_query`] does; the caller
/// loads it from there into its own locals.
fn lend_queries(e: &mut Emitter, body: &Body, lcx: &LayoutCx) -> Result<()> {
    // The assignments giving a local its query, by block and statement.
    let mut giving = HashSet::<(usize, usize)>::default();
    let statements = || {
        body.blocks.iter().enumerate().flat_map(|(b, block)| {
            block
                .statements
                .iter()
                .enumerate()
                .map(move |(k, s)| ((b, k), s))
        })
    };
    // The locals written more than once, or by a call (owned): each has
    // locals of its own. (A lent parameter is one already.)
    let mut writes = vec![0usize; body.locals.len()];
    for (_, Statement::Assign(dest, rvalue)) in statements() {
        if dest.projection.is_empty() {
            let simple = matches!(rvalue, Rvalue::Ref(..) | Rvalue::Use(Operand::Copy(_)));
            writes[dest.local.index()] += if simple { 1 } else { 2 };
        }
    }
    for block in &body.blocks {
        if let Some(dest) = block.terminator.dest()
            && dest.projection.is_empty()
        {
            writes[dest.local.index()] += 2;
        }
    }
    for (d, &n) in writes.iter().enumerate().skip(1) {
        let param = (1..=body.arg_count).contains(&d);
        if param && n > 0 && matches!(e.reprs[d], Repr::Query { .. }) {
            e.owned_queries.insert(d);
        } else if !param && n > 1 {
            own_query(e, body, lcx, d)?;
        }
    }
    loop {
        let mut changed = false;
        for (at, Statement::Assign(dest, rvalue)) in statements() {
            let d = dest.local.index();
            if d == 0 || !dest.projection.is_empty() || matches!(e.reprs[d], Repr::Query { .. }) {
                continue;
            }
            let src = match rvalue {
                Rvalue::Ref(_, p) | Rvalue::Use(Operand::Copy(p)) => p,
                _ => continue,
            };
            let Some(lent) = crate::candidates::lent_query(lcx, &body.locals[d].ty) else {
                continue;
            };
            // A `&Query` in memory (a closure's capture, `&*env.0`): its
            // rows and count loaded into locals of its own there
            // ([`Emitter::load_query`]).
            if let Some(stored) = stored_query(body, rvalue) {
                let Some(source) = crate::candidates::lent_query(lcx, &stored) else {
                    continue;
                };
                let query = lent?;
                if !crate::candidates::same_rows(&source?, &query) {
                    return Err(format!(
                        "lends a query whose rows aren't laid out as `{}`'s (an internal error)",
                        body.locals[d].ty.display(lcx.res)
                    ));
                }
                let rows = e.new_local(POINTER);
                let count = e.new_local(POINTER);
                e.reprs[d] = Repr::Query { rows, count, query };
                e.loaded_queries.insert(d);
                giving.insert(at);
                changed = true;
                continue;
            }
            if !(src.projection.is_empty() || src.projection == [Projection::Deref]) {
                continue;
            }
            let s = src.local.index();
            let Repr::Query { query, .. } = &e.reprs[s] else {
                continue;
            };
            if !crate::candidates::same_rows(query, &lent?) {
                return Err(
                    "lends a query other than by `&q` or `&mut q` in a call, which isn't \
                     supported yet"
                        .to_owned(),
                );
            }
            // A source written again: copied, as sharing its locals would
            // see the later query.
            if e.owned_queries.contains(&s) {
                own_query(e, body, lcx, d)?;
            } else {
                e.reprs[d] = e.reprs[s].clone();
                giving.insert(at);
            }
            changed = true;
        }
        if !changed {
            break;
        }
    }
    for (at, Statement::Assign(dest, _)) in statements() {
        if dest.projection.is_empty()
            && matches!(e.reprs[dest.local.index()], Repr::Query { .. })
            && !giving.contains(&at)
            && !e.owned_queries.contains(&dest.local.index())
        {
            return Err(
                "assigns a lent query (`&Query`) it can't follow (an internal error)".to_owned(),
            );
        }
    }
    Ok(())
}

/// Gives `&Query` local `d` locals of its own, written at each of its
/// assignments ([`Emitter::copy_query`]) and call results.
fn own_query(e: &mut Emitter, body: &Body, lcx: &LayoutCx, d: usize) -> Result<()> {
    let Some(lent) = crate::candidates::lent_query(lcx, &body.locals[d].ty) else {
        return Ok(());
    };
    let query = lent?;
    let rows = e.new_local(POINTER);
    let count = e.new_local(POINTER);
    e.reprs[d] = Repr::Query { rows, count, query };
    e.owned_queries.insert(d);
    Ok(())
}

/// The type of the `&Query` in memory that `rvalue` reborrows or copies
/// (`&*env.0`, `copy env.0`), if it does: not a lent query's own locals.
fn stored_query(body: &Body, rvalue: &Rvalue) -> Option<Ty> {
    // A query a `move` closure holds (`&env.0`, a field, not a lent
    // query's `&*q`), laid out as a `&Query`.
    if let Rvalue::Ref(_, p) = rvalue
        && matches!(p.projection.last(), Some(Projection::Field { .. }))
        && let ty @ Ty::Query(..) = body.place_ty(p)
    {
        return Some(Ty::Ref(false, Box::new(ty)));
    }
    let place = match rvalue {
        Rvalue::Ref(_, p) if p.projection.last() == Some(&Projection::Deref) => {
            let mut p = p.clone();
            p.projection.pop();
            p
        }
        Rvalue::Use(Operand::Copy(p)) => p.clone(),
        _ => return None,
    };
    // (A bare local is one a lent query is copied to, given its
    // source's locals, never one in memory.)
    if place.projection.is_empty() {
        return None;
    }
    let ty = body.place_ty(&place);
    match &ty {
        Ty::Ref(_, inner) if matches!(**inner, Ty::Query(..)) => Some(ty),
        _ => None,
    }
}

/// What an enclosing WebAssembly construct is, for computing branch depths.
#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    /// A `block` whose end is followed by this block's code.
    BlockFollowedBy(BasicBlock),
    /// A `loop` that starts with this block's code.
    LoopHeadedBy(BasicBlock),
    IfThenElse,
}

/// Where a place's value lives.
enum Access {
    None,
    Local(u32),
    /// A number at `offset` from the address in local `base`.
    Scalar {
        base: u32,
        offset: u32,
        s: Scalar,
    },
    /// A struct, enum or tuple at `offset` from the address in local `base`.
    Memory {
        base: u32,
        offset: u32,
        layout: Rc<TyLayout>,
    },
}

pub(crate) struct Emitter<'g, 'r> {
    /// For a `#[track_caller]` instance: its call site, which the
    /// `#[track_caller]` functions it calls report too.
    caller: Option<oxeon_diagnostics::Span>,
    body: &'g Body,
    lcx: &'g LayoutCx<'g>,
    calls: &'g RefCell<Instances<'r>>,
    reprs: Vec<Repr>,
    local_types: Vec<ValType>,
    next_local: u32,
    code: Vec<I<'static>>,
    ctx: Vec<Ctx>,
    /// The frame pointer local, and the frame's size so far.
    fp: u32,
    frame_size: u32,
    /// Where the frame size goes in the prologue and each epilogue, once known.
    frame_patches: Vec<usize>,
    // Control-flow graph facts, by block index.
    rpo: Vec<Option<usize>>,
    dom_children: Vec<Vec<BasicBlock>>,
    merge: Vec<bool>,
    loop_header: Vec<bool>,
    /// Where the tree starts (the entry, or the cleanup's first block).
    root: BasicBlock,
    /// The frame offset of the function's entry in the list of cleanups,
    /// when it registers one.
    unwind_entry: Option<u32>,
    /// Whether it panics itself.
    panics: bool,
    /// Code ranges that register and unregister the cleanup.
    registering: Vec<(usize, usize)>,
    /// Where each statement's and terminator's code starts, and its span:
    /// the function's line table (see [`Emitted::finish`]).
    lines: Vec<(usize, Span)>,
    /// Drop flags (in locals) the cleanup reads, and where in the frame
    /// each is copied when it's written.
    mirrors: Vec<(usize, u32)>,
    /// `&Query` locals loaded from memory where they're assigned (a
    /// closure's captured query, [`lend_queries`]).
    loaded_queries: HashSet<usize>,
    /// `&Query` locals with locals of their own, written at each
    /// assignment ([`lend_queries`], [`Emitter::copy_query`]).
    owned_queries: HashSet<usize>,
    /// Where the code registering the cleanup has its table slot.
    slot_at: Option<usize>,
    /// Locals a small copy reuses: its two addresses, and the `i64`s and
    /// `i32`s it holds the bytes in.
    copy_locals: CopyLocals,
}

/// See [`Emitter::copy_bytes`].
#[derive(Default)]
struct CopyLocals {
    addrs: Option<(u32, u32)>,
    i64s: Vec<u32>,
    i32s: Vec<u32>,
}

/// Compiles a body whose parameters arrive as `params` (in order) and whose
/// result is returned as `ret`.
pub(crate) fn function<'r>(
    body: &Body,
    params: &[ParamRepr],
    ret: RetRepr,
    lcx: &LayoutCx,
    calls: &RefCell<Instances<'r>>,
    caller: Option<oxeon_diagnostics::Span>,
) -> Result<Emitted> {
    let mut e = Emitter {
        caller,
        body,
        lcx,
        calls,
        reprs: vec![Repr::None; body.locals.len()],
        local_types: Vec::new(),
        next_local: 0,
        code: Vec::new(),
        ctx: Vec::new(),
        fp: 0,
        frame_size: 0,
        frame_patches: Vec::new(),
        rpo: Vec::new(),
        dom_children: Vec::new(),
        merge: Vec::new(),
        loop_header: Vec::new(),
        root: BasicBlock::ENTRY,
        unwind_entry: None,
        panics: false,
        registering: Vec::new(),
        lines: Vec::new(),
        mirrors: Vec::new(),
        loaded_queries: HashSet::default(),
        owned_queries: HashSet::default(),
        slot_at: None,
        copy_locals: CopyLocals::default(),
    };
    // Parameters first, in WebAssembly's numbering: the result pointer (if
    // any), then each parameter.
    if ret == RetRepr::Memory {
        e.reprs[0] = Repr::Memory { base: 0, offset: 0 };
        e.next_local = 1;
    }
    for (local, param) in body.args().zip(params) {
        e.reprs[local.index()] = match param {
            ParamRepr::None => Repr::None,
            ParamRepr::Value(_) => {
                e.next_local += 1;
                Repr::Value(e.next_local - 1)
            }
            ParamRepr::Memory => {
                e.next_local += 1;
                Repr::Memory {
                    base: e.next_local - 1,
                    offset: 0,
                }
            }
            ParamRepr::Query(q) => {
                e.next_local += 2;
                Repr::Query {
                    rows: e.next_local - 2,
                    count: e.next_local - 1,
                    query: q.clone(),
                }
            }
        };
    }
    e.fp = e.new_local(POINTER);
    // Locals whose address is taken (`&x`, or captured by a closure) live in
    // the frame: a WebAssembly local has no address.
    let mut addressed: HashSet<usize> = body
        .blocks
        .iter()
        .flat_map(|b| &b.statements)
        .filter_map(|Statement::Assign(_, rvalue)| match rvalue {
            Rvalue::Ref(_, p) if p.projection.first() != Some(&Projection::Deref) => {
                Some(p.local.index())
            }
            _ => None,
        })
        .collect();
    // What the cleanup reads of the function's locals (the drop flags,
    // what it drops) it reads from the frame.
    let cleanup_blocks = cleanup_blocks(body);
    // A box whose value was moved out (its block is left to free), or that
    // holds something to drop by itself: the cleanup reads the pointer.
    let statements = || {
        cleanup_blocks
            .iter()
            .flat_map(|b| &body.blocks[b.index()].statements)
    };
    let made: HashSet<usize> = statements()
        .map(|Statement::Assign(p, _)| p.local.index())
        .collect();
    addressed.extend(
        statements()
            .filter_map(|Statement::Assign(_, rvalue)| match rvalue {
                Rvalue::Ref(_, p) | Rvalue::Cast(Operand::Copy(p), _) => Some(p.local.index()),
                _ => None,
            })
            .filter(|l| !made.contains(l)),
    );
    let mut flags: Vec<usize> = Vec::new();
    for b in &cleanup_blocks {
        let block = &body.blocks[b.index()];
        if let Terminator::SwitchInt {
            discr: Operand::Copy(p),
            ..
        } = &block.terminator
            && !addressed.contains(&p.local.index())
            && !flags.contains(&p.local.index())
        {
            flags.push(p.local.index());
        }
    }
    let dropped: HashSet<usize> = cleanup_blocks
        .iter()
        .flat_map(|b| &body.blocks[b.index()].statements)
        .filter_map(|Statement::Assign(_, rvalue)| match rvalue {
            Rvalue::Ref(_, p) | Rvalue::Cast(Operand::Copy(p), _) => Some(p.local.index()),
            _ => None,
        })
        .collect();
    // Parameters that are borrowed are copied into the frame on entry.
    let mut spills = Vec::new();
    for local in body.args() {
        let i = local.index();
        if !addressed.contains(&i) {
            continue;
        }
        if let Repr::Value(w) = e.reprs[i]
            && let Class::Scalar(s) = lcx.class(&body.locals[i].ty)?
        {
            let offset = e.alloc(&*lcx.layout(&body.locals[i].ty)?);
            spills.push((w, offset, s));
            e.reprs[i] = Repr::Memory { base: e.fp, offset };
        }
    }
    // Large values that are never alive together share their slots
    // (`frame`): one region of the frame holds them all.
    // (A local nothing mentions, a temporary the MIR passes did without,
    // takes no room.)
    let used = oxeon_mir::used_locals(body);
    let mut sizes = Vec::with_capacity(body.locals.len());
    for (i, decl) in body.locals.iter().enumerate() {
        let own = !(1..=body.arg_count).contains(&i)
            && !(i == 0 && ret == RetRepr::Memory)
            && (used[i] || i == 0);
        sizes.push(match own.then(|| lcx.class(&decl.ty)) {
            Some(Ok(Class::Memory(layout))) => Some((layout.size, layout.align)),
            _ => None,
        });
    }
    let cleanup: Vec<usize> = cleanup_blocks.iter().map(|b| b.index()).collect();
    let result = match ret {
        RetRepr::Memory => Some(lcx.layout(&body.locals[0].ty)?.size),
        _ => None,
    };
    let shared = crate::frame::share(body, lcx, &sizes, &cleanup, result);
    let region = if shared.size > 0 {
        e.alloc_bytes(shared.size, shared.align)
    } else {
        0
    };
    for (i, decl) in body.locals.iter().enumerate() {
        if (1..=body.arg_count).contains(&i) || (i == 0 && ret == RetRepr::Memory) {
            continue;
        }
        if !used[i] && i != 0 {
            e.reprs[i] = Repr::None;
            continue;
        }
        if let Some(at) = shared.offset(i) {
            e.reprs[i] = Repr::Memory {
                base: e.fp,
                offset: region + at,
            };
            continue;
        }
        // Built in the result: the caller's memory, whose address is the
        // first parameter.
        if let Some(at) = shared.offset_in_result(i) {
            e.reprs[i] = Repr::Memory {
                base: 0,
                offset: at,
            };
            continue;
        }
        e.reprs[i] = match lcx.class(&decl.ty)? {
            Class::None => Repr::None,
            Class::Scalar(_) if addressed.contains(&i) => {
                let offset = e.alloc(&*lcx.layout(&decl.ty)?);
                Repr::Memory { base: e.fp, offset }
            }
            Class::Scalar(s) => Repr::Value(e.new_local(s)),
            Class::Memory(layout) => {
                let offset = e.alloc(&layout);
                Repr::Memory { base: e.fp, offset }
            }
        };
    }
    lend_queries(&mut e, body, lcx)?;
    // A cleanup reaches what's passed by address (a parameter's copy)
    // through the address, kept in the frame.
    let mut by_address = Vec::new();
    if body.cleanup.is_some() {
        for local in body.args() {
            let i = local.index();
            if let Repr::Memory { base, .. } = e.reprs[i]
                && base != e.fp
                && dropped.contains(&i)
            {
                let slot = e.alloc_bytes(4, 4);
                by_address.push((i, base, slot));
            }
        }
        e.unwind_entry = Some(e.alloc_bytes(8, 4));
        for &f in &flags {
            let slot = e.alloc_bytes(1, 1);
            e.mirrors.push((f, slot));
        }
    }
    // Prologue: sp -= frame; fp = sp.
    e.emit(I::GlobalGet(SP));
    e.frame_patches.push(e.code.len());
    e.emit(I::I32Const(0));
    e.emit(I::I32Sub);
    e.emit(I::LocalTee(e.fp));
    e.emit(I::GlobalSet(SP));
    e.stack_check();
    for (w, offset, s) in spills {
        e.emit(I::LocalGet(e.fp));
        e.emit(I::LocalGet(w));
        e.store(s, offset);
    }
    // Registers the cleanup: entry = (next, slot); the list starts there.
    if let Some(at) = e.unwind_entry {
        let start = e.code.len();
        for &(_, base, slot) in &by_address {
            e.emit(I::LocalGet(e.fp));
            e.emit(I::LocalGet(base));
            e.store(POINTER, slot);
        }
        e.emit(I::LocalGet(e.fp));
        e.emit(I::GlobalGet(UNWIND));
        e.store(POINTER, at);
        e.emit(I::LocalGet(e.fp));
        // (The slot, once known: see `Emitted::finish`.)
        e.slot_at = Some(e.code.len());
        e.emit(I::I32Const(0));
        e.store(POINTER, at + 4);
        e.push_address(e.fp, at);
        e.emit(I::GlobalSet(UNWIND));
        e.registering.push((start, e.code.len()));
    }
    e.analyze();
    e.do_tree(BasicBlock::ENTRY)?;
    // Every path ends in `return` or a branch, but the validator still
    // needs to know the end of the function isn't reached.
    e.emit(I::Unreachable);
    let frame = align_to(e.frame_size, 8) as i32;
    for (n, &at) in e.frame_patches.iter().enumerate() {
        if frame == 0 {
            // No frame: drop the prologue (five instructions) and the
            // epilogues (four) around this constant, their second one.
            let len = if n == 0 { e.prologue_len() } else { 4 };
            e.code[at - 1..at - 1 + len].fill(I::Nop);
        } else {
            e.code[at] = I::I32Const(frame);
        }
    }
    forward_locals(&mut e.code, &e.registering);
    // (Positions after the `nop`s go.)
    let kept = kept_positions(&e.code);
    e.code.retain(|i| !matches!(i, I::Nop));
    let registering = e
        .registering
        .iter()
        .map(|&(a, b)| (kept[a], kept[b]))
        .collect();
    let slot_at = e.slot_at.map(|at| kept[at]);
    let lines = remap_lines(&e.lines, &kept);
    let cleanup = match (body.cleanup, e.unwind_entry) {
        (Some(root), Some(at)) => Some(Box::new(cleanup_function(
            body,
            lcx,
            calls,
            caller,
            &e.reprs,
            e.fp,
            at,
            &by_address,
            &e.mirrors,
            root,
        )?)),
        _ => None,
    };
    let refuel = e.refuel();
    Ok(Emitted {
        locals: e.local_types,
        code: e.code,
        panics: e.panics,
        registering,
        lines,
        slot_at,
        cleanup,
        refuel,
    })
}

/// The blocks of the body's cleanup.
fn cleanup_blocks(body: &Body) -> Vec<BasicBlock> {
    let Some(root) = body.cleanup else {
        return Vec::new();
    };
    let mut seen = vec![false; body.blocks.len()];
    let mut stack = vec![root];
    let mut out = Vec::new();
    while let Some(b) = stack.pop() {
        if std::mem::replace(&mut seen[b.index()], true) {
            continue;
        }
        out.push(b);
        stack.extend(body.blocks[b.index()].terminator.successors());
    }
    out
}

/// A function's cleanup, as a function of its own that a panic calls (with
/// the address of the function's entry in the list): it drops, from the
/// function's frame, what the function still holds.
#[allow(clippy::too_many_arguments)]
fn cleanup_function<'r>(
    body: &Body,
    lcx: &LayoutCx,
    calls: &RefCell<Instances<'r>>,
    caller: Option<oxeon_diagnostics::Span>,
    parent: &[Repr],
    parent_fp: u32,
    entry: u32,
    by_address: &[(usize, u32, u32)],
    mirrors: &[(usize, u32)],
    root: BasicBlock,
) -> Result<Emitted> {
    let mut e = Emitter {
        caller,
        body,
        lcx,
        calls,
        reprs: vec![Repr::None; body.locals.len()],
        local_types: Vec::new(),
        next_local: 1,
        code: Vec::new(),
        ctx: Vec::new(),
        fp: 0,
        frame_size: 0,
        frame_patches: Vec::new(),
        rpo: Vec::new(),
        dom_children: Vec::new(),
        merge: Vec::new(),
        loop_header: Vec::new(),
        root,
        unwind_entry: None,
        panics: false,
        registering: Vec::new(),
        lines: Vec::new(),
        mirrors: Vec::new(),
        loaded_queries: HashSet::default(),
        owned_queries: HashSet::default(),
        slot_at: None,
        copy_locals: CopyLocals::default(),
    };
    // The function's frame.
    let frame = e.new_local(POINTER);
    let mut loads = Vec::new();
    for (i, r) in parent.iter().enumerate() {
        e.reprs[i] = match r {
            Repr::Memory { base, offset } if *base == parent_fp => Repr::Memory {
                base: frame,
                offset: *offset,
            },
            Repr::Memory { offset, .. } => match by_address.iter().find(|b| b.0 == i) {
                Some(&(_, _, slot)) => {
                    let w = e.new_local(POINTER);
                    loads.push((w, slot));
                    Repr::Memory {
                        base: w,
                        offset: *offset,
                    }
                }
                None => Repr::None,
            },
            // A drop flag: its copy in the frame.
            Repr::Value(_) => match mirrors.iter().find(|m| m.0 == i) {
                Some(&(_, offset)) => Repr::Memory {
                    base: frame,
                    offset,
                },
                None => match lcx.class(&body.locals[i].ty)? {
                    Class::Scalar(s) => Repr::Value(e.new_local(s)),
                    _ => Repr::None,
                },
            },
            _ => Repr::None,
        };
    }
    e.fp = e.new_local(POINTER);
    e.emit(I::LocalGet(0));
    e.emit(I::I32Const(entry as i32));
    e.emit(I::I32Sub);
    e.emit(I::LocalSet(frame));
    for (w, slot) in loads {
        e.emit(I::LocalGet(frame));
        e.load(POINTER, slot);
        e.emit(I::LocalSet(w));
    }
    e.emit(I::GlobalGet(SP));
    e.frame_patches.push(e.code.len());
    e.emit(I::I32Const(0));
    e.emit(I::I32Sub);
    e.emit(I::LocalTee(e.fp));
    e.emit(I::GlobalSet(SP));
    e.stack_check();
    e.analyze();
    e.do_tree(root)?;
    e.emit(I::Unreachable);
    let size = align_to(e.frame_size, 8) as i32;
    for (n, &at) in e.frame_patches.iter().enumerate() {
        if size == 0 {
            // As in `function`: the prologue's five instructions, each
            // epilogue's four.
            let len = if n == 0 { e.prologue_len() } else { 4 };
            e.code[at - 1..at - 1 + len].fill(I::Nop);
        } else {
            e.code[at] = I::I32Const(size);
        }
    }
    forward_locals(&mut e.code, &[]);
    e.code.retain(|i| !matches!(i, I::Nop));
    let refuel = e.refuel();
    Ok(Emitted {
        locals: e.local_types,
        code: e.code,
        panics: false,
        registering: Vec::new(),
        lines: Vec::new(),
        slot_at: None,
        cleanup: None,
        refuel,
    })
}

/// A compiled function body. Calls use provisional indices (see
/// [`Emitted::finish`]) because imports, which come first in WebAssembly's
/// numbering, are only known once every function is compiled.
pub(crate) struct Emitted {
    locals: Vec<ValType>,
    code: Vec<I<'static>>,
    /// Whether it panics itself.
    panics: bool,
    /// Where it registers and unregisters its cleanup.
    registering: Vec<(usize, usize)>,
    /// Its line table: where each statement's code starts, and its span.
    lines: Vec<(usize, Span)>,
    /// The `i32.const` that is its cleanup's table slot.
    slot_at: Option<usize>,
    /// Its cleanup, a function of its own.
    pub cleanup: Option<Box<Emitted>>,
    /// In a threads module, the import running out of fuel calls
    /// (`oxeon.refuel`, provisional), instead of trapping.
    refuel: Option<u32>,
}

impl Emitted {
    /// Whether it may panic itself (not counting what it calls), and the
    /// functions it calls directly (provisional indices).
    pub fn throws_and_calls(&self) -> (bool, Vec<u32>) {
        let mut throws = self.panics;
        let mut calls = Vec::new();
        for i in &self.code {
            match i {
                // (What a `dyn` or a `fn` pointer calls isn't known.)
                I::CallIndirect { .. } => throws = true,
                // Traps Rust panics on (dividing by zero, `MIN / -1`): the
                // host unwinds after catching one.
                I::I32DivS
                | I::I32DivU
                | I::I32RemS
                | I::I32RemU
                | I::I64DivS
                | I::I64DivU
                | I::I64RemS
                | I::I64RemU => throws = true,
                I::Call(x) if *x < ALLOC_FN => calls.push(*x),
                _ => {}
            }
        }
        (throws, calls)
    }

    /// A function that can't panic doesn't need its cleanup: takes it
    /// away, with the code registering it.
    pub fn without_cleanup(&mut self) {
        for &(a, b) in &self.registering {
            self.code[a..b].fill(I::Nop);
        }
        let kept = kept_positions(&self.code);
        self.lines = remap_lines(&self.lines, &kept);
        self.code.retain(|i| !matches!(i, I::Nop));
        self.registering.clear();
        self.slot_at = None;
        self.cleanup = None;
    }
}

/// Provisional indices at and above this are imports.
pub(crate) const IMPORT_BASE: u32 = 1 << 30;

impl Emitted {
    /// The final function, given how many imports the module has and the
    /// real indices of the indirect calls' types.
    pub fn finish(
        &self,
        imports: u32,
        indirect_types: &[u32],
        unwind_fn: Option<u32>,
        cleanup_slot: u32,
        alloc_free: Option<(u32, u32)>,
    ) -> (Function, Vec<(u32, Span)>) {
        let mut f = Function::new_with_locals_types(self.locals.clone());
        let mut lines = Vec::with_capacity(self.lines.len());
        let mut next_line = self.lines.iter().peekable();
        let charges = fuel_charges(&self.code);
        let mut next_charge = charges.iter().peekable();
        // Out of fuel, a threads module asks the host for more from the
        // program's budget; the host traps when there's none.
        let out = match self.refuel {
            Some(import) => I::Call(import - IMPORT_BASE),
            None => I::Unreachable,
        };
        let charge = |f: &mut Function, cost: u64| {
            for i in [
                I::GlobalGet(FUEL),
                I::I64Const(cost as i64),
                I::I64Sub,
                I::GlobalSet(FUEL),
                I::GlobalGet(FUEL),
                I::I64Const(0),
                I::I64LtS,
                I::If(BlockType::Empty),
                out.clone(),
                I::End,
            ] {
                f.instruction(&i);
            }
        };
        if let Some(&&(None, cost)) = next_charge.peek() {
            charge(&mut f, cost);
            next_charge.next();
        }
        for (at, i) in self.code.iter().enumerate() {
            while let Some(&&(line_at, span)) = next_line.peek()
                && line_at <= at
            {
                lines.push((f.byte_len() as u32, span));
                next_line.next();
            }
            match i {
                I::Call(UNWIND_FN) => match unwind_fn {
                    Some(index) => f.instruction(&I::Call(index)),
                    // Nothing registers a cleanup.
                    None => f.instruction(&I::Nop),
                },
                I::I32Const(_) if Some(at) == self.slot_at => {
                    f.instruction(&I::I32Const(cleanup_slot as i32))
                }
                I::Call(x) if *x >= IMPORT_BASE => f.instruction(&I::Call(x - IMPORT_BASE)),
                I::Call(ALLOC_FN) => {
                    f.instruction(&I::Call(alloc_free.expect("a threads module").0))
                }
                I::Call(FREE_FN) => {
                    f.instruction(&I::Call(alloc_free.expect("a threads module").1))
                }
                I::Call(x) => f.instruction(&I::Call(x + imports)),
                I::CallIndirect {
                    type_index,
                    table_index,
                } => f.instruction(&I::CallIndirect {
                    type_index: indirect_types[*type_index as usize],
                    table_index: *table_index,
                }),
                i => f.instruction(i),
            };
            if let Some(&&(Some(after), cost)) = next_charge.peek()
                && after == at
            {
                charge(&mut f, cost);
                next_charge.next();
            }
        }
        f.instruction(&I::End);
        (f, lines)
    }
}

/// Leaves a value on the stack instead of passing it through a local:
/// `local.set n; local.get n` goes (two `nop`s) when that `local.get` is
/// the only one of `n` in the function, and becomes `local.tee n`
/// otherwise. Code emitted from MIR does this at nearly every statement (a
/// result set, then read right away), and fuel counts each instruction.
/// The code in `keep` (ranges, the cleanup's registering, which
/// [`Emitted::without_cleanup`] may take out) stays as it is.
pub(crate) fn forward_locals(code: &mut [I<'static>], keep: &[(usize, usize)]) {
    let mut gets: Vec<u32> = Vec::new();
    for i in code.iter() {
        if let I::LocalGet(n) = i {
            let n = *n as usize;
            if gets.len() <= n {
                gets.resize(n + 1, 0);
            }
            gets[n] += 1;
        }
    }
    let kept = |at: usize| keep.iter().any(|&(a, b)| at >= a && at < b);
    let mut at = 0;
    while at + 1 < code.len() {
        if let (I::LocalSet(n), I::LocalGet(m)) = (&code[at], &code[at + 1])
            && n == m
            && !kept(at)
            && !kept(at + 1)
        {
            let n = *n;
            if gets[n as usize] == 1 {
                code[at] = I::Nop;
            } else {
                code[at] = I::LocalTee(n);
                gets[n as usize] -= 1;
            }
            code[at + 1] = I::Nop;
            at += 2;
            continue;
        }
        at += 1;
    }
}

/// Where each instruction of `code` is once its `nop`s are taken out (and
/// where the end is).
fn kept_positions(code: &[I<'static>]) -> Vec<usize> {
    let mut kept = Vec::with_capacity(code.len() + 1);
    let mut n = 0;
    for i in code {
        kept.push(n);
        n += usize::from(!matches!(i, I::Nop));
    }
    kept.push(n);
    kept
}

/// A line table's positions once `nop`s are taken out (`kept`, from
/// [`kept_positions`]); of entries now at one position, the last stays.
fn remap_lines(lines: &[(usize, Span)], kept: &[usize]) -> Vec<(usize, Span)> {
    let mut out: Vec<(usize, Span)> = Vec::with_capacity(lines.len());
    for &(at, span) in lines {
        let at = kept[at];
        match out.last_mut() {
            Some(last) if last.0 == at => last.1 = span,
            _ => out.push((at, span)),
        }
    }
    out
}

/// An arm of an `if` with fewer instructions than this is charged with the
/// code around it (as if it always ran); a longer one charges on its own,
/// when it runs.
const OWN_CHARGE_MIN: u64 = 16;

/// Where fuel is charged, and how much: after the instruction at the index
/// given (`None`: at the function's start), in order. Each stretch of code
/// charges its instructions when it starts: the function's body, each
/// loop's body (on each turn), each arm of an `if` that's long enough
/// ([`OWN_CHARGE_MIN`]), and each arm ending in `unreachable` (a panic's
/// path, which a turn that doesn't fail shouldn't pay for). A stretch
/// doesn't count a nested one that charges on its own; short arms count
/// with what's around them, both of them, so the fuel is an upper bound of
/// the instructions run, close to it. Code after a loop or an `if` is the
/// enclosing stretch's, charged once.
pub(crate) fn fuel_charges(code: &[I<'static>]) -> Vec<(Option<usize>, u64)> {
    struct Stretch {
        at: Option<usize>,
        parent: usize,
        cost: u64,
        /// A loop's body or the function's: charged on its own however
        /// short.
        always: bool,
        /// An arm that ends in `unreachable` (a panic's or a trap's):
        /// charged on its own, so code that doesn't fail doesn't pay for
        /// it.
        cold: bool,
    }
    let mut stretches = vec![Stretch {
        at: None,
        parent: 0,
        cost: 0,
        always: true,
        cold: false,
    }];
    // For each open construct: the stretch it opened, if it opened one.
    let mut open: Vec<Option<usize>> = Vec::new();
    let current = |open: &[Option<usize>]| open.iter().rev().find_map(|s| *s).unwrap_or(0);
    for (at, i) in code.iter().enumerate() {
        // Like Wasmtime's fuel: structure costs nothing.
        let free = matches!(
            i,
            I::Nop
                | I::Drop
                | I::Block(_)
                | I::Loop(_)
                | I::Else
                | I::End
                | I::Unreachable
                | I::Return
        );
        let here = current(&open);
        stretches[here].cost += u64::from(!free);
        let start = |stretches: &mut Vec<Stretch>, always: bool, parent: usize| {
            stretches.push(Stretch {
                at: Some(at),
                parent,
                cost: 0,
                always,
                cold: false,
            });
            Some(stretches.len() - 1)
        };
        match i {
            I::Loop(_) => open.push(start(&mut stretches, true, here)),
            I::If(_) => open.push(start(&mut stretches, false, here)),
            I::Else => {
                // The `if`'s arm ends; the `else` arm starts, in the same
                // stretch the `if` is in.
                if let Some(Some(arm)) = open.pop() {
                    stretches[arm].cold = at > 0 && matches!(code[at - 1], I::Unreachable);
                    let parent = stretches[arm].parent;
                    open.push(start(&mut stretches, false, parent));
                }
            }
            I::Block(_) => open.push(None),
            I::End => {
                if let Some(Some(arm)) = open.pop()
                    && !stretches[arm].always
                {
                    stretches[arm].cold = at > 0 && matches!(code[at - 1], I::Unreachable);
                }
            }
            _ => {}
        }
    }
    // Short arms join their stretch, innermost first.
    let mut own = vec![true; stretches.len()];
    for s in (1..stretches.len()).rev() {
        let short = stretches[s].cost < OWN_CHARGE_MIN;
        if !stretches[s].always && short && (!stretches[s].cold || stretches[s].cost == 0) {
            own[s] = false;
            let parent = stretches[s].parent;
            stretches[parent].cost += stretches[s].cost;
        }
    }
    stretches
        .iter()
        .zip(own)
        .filter(|(_, own)| *own)
        .map(|(s, _)| (s.at, s.cost))
        .collect()
}

impl Emitter<'_, '_> {
    fn emit(&mut self, i: I<'static>) {
        self.code.push(i);
    }

    /// The code from here on is `span`'s (for the line table), if it's a
    /// span of its own.
    fn mark(&mut self, span: Span) {
        if span.end <= span.start {
            return;
        }
        match self.lines.last_mut() {
            Some(last) if last.1 == span => {}
            Some(last) if last.0 == self.code.len() => last.1 = span,
            _ => self.lines.push((self.code.len(), span)),
        }
    }

    fn new_local(&mut self, s: Scalar) -> u32 {
        self.local_types.push(s.val_type());
        self.next_local += 1;
        self.next_local - 1
    }

    /// Reserves a frame slot; returns its offset from the frame pointer.
    fn alloc(&mut self, layout: &TyLayout) -> u32 {
        self.alloc_bytes(layout.size, layout.align)
    }

    fn alloc_bytes(&mut self, size: u32, align: u32) -> u32 {
        let offset = align_to(self.frame_size, align.max(1));
        self.frame_size = offset + size;
        offset
    }

    /// Pops the frame: sp = fp + frame.
    fn epilogue(&mut self) {
        if let Some(at) = self.unwind_entry {
            let start = self.code.len();
            self.emit(I::LocalGet(self.fp));
            self.load(POINTER, at);
            self.emit(I::GlobalSet(UNWIND));
            self.registering.push((start, self.code.len()));
        }
        self.emit(I::LocalGet(self.fp));
        self.frame_patches.push(self.code.len());
        self.emit(I::I32Const(0));
        self.emit(I::I32Add);
        self.emit(I::GlobalSet(SP));
    }

    /// Whether the module's memory is shared by threads.
    fn threads(&self) -> bool {
        self.calls.borrow().threads
    }

    /// In a threads module, the host function running out of fuel calls.
    fn refuel(&self) -> Option<u32> {
        self.threads()
            .then(|| self.calls.borrow_mut().import("refuel"))
    }

    /// In a threads module, after the prologue: a frame below this
    /// thread's stack (`oxeon_stack_limit`) is a stack overflow, which the
    /// host is told of before the trap (the stacks of threads other than
    /// the first are in the heap, where nothing else would stop them).
    fn stack_check(&mut self) {
        if !self.threads() {
            return;
        }
        let overflow = self.calls.borrow_mut().import("stack_overflow");
        for i in [
            I::LocalGet(self.fp),
            I::GlobalGet(STACK_LIMIT),
            I::I32LtU,
            I::If(BlockType::Empty),
            I::Call(overflow),
            I::Unreachable,
            I::End,
        ] {
            self.emit(i);
        }
    }

    /// The prologue's length: `sp -= frame; fp = sp`, and the stack check.
    fn prologue_len(&self) -> usize {
        if self.threads() { 12 } else { 5 }
    }

    // ---- Control-flow graph ----------------------------------------------------

    /// Computes reverse postorder, dominators, merge points and loop headers.
    fn analyze(&mut self) {
        let n = self.body.blocks.len();
        let succs: Vec<Vec<BasicBlock>> = self
            .body
            .blocks
            .iter()
            .map(|b| b.terminator.successors())
            .collect();

        // Postorder by an iterative depth-first search from the entry.
        let mut post = Vec::with_capacity(n);
        let mut visited = vec![false; n];
        let mut stack = vec![(self.root, 0usize)];
        visited[self.root.index()] = true;
        while let Some((b, next)) = stack.last_mut() {
            let b = *b;
            if let Some(&s) = succs[b.index()].get(*next) {
                *next += 1;
                if !visited[s.index()] {
                    visited[s.index()] = true;
                    stack.push((s, 0));
                }
            } else {
                post.push(b);
                stack.pop();
            }
        }
        let order: Vec<BasicBlock> = post.into_iter().rev().collect();
        self.rpo = vec![None; n];
        for (i, b) in order.iter().enumerate() {
            self.rpo[b.index()] = Some(i);
        }

        let mut preds: Vec<Vec<BasicBlock>> = vec![Vec::new(); n];
        for &b in &order {
            for &s in &succs[b.index()] {
                preds[s.index()].push(b);
            }
        }

        // Immediate dominators (Cooper, Harvey and Kennedy, "A Simple, Fast
        // Dominance Algorithm"), over reverse postorder numbers.
        let rpo_of = |b: BasicBlock| self.rpo[b.index()].expect("reachable");
        let mut idom: Vec<Option<usize>> = vec![None; order.len()];
        idom[0] = Some(0);
        let mut changed = true;
        while changed {
            changed = false;
            for (i, &b) in order.iter().enumerate().skip(1) {
                let mut new: Option<usize> = None;
                for &p in &preds[b.index()] {
                    let p = rpo_of(p);
                    if idom[p].is_none() {
                        continue;
                    }
                    new = Some(match new {
                        None => p,
                        Some(mut a) => {
                            let mut c = p;
                            while a != c {
                                while a > c {
                                    a = idom[a].expect("processed");
                                }
                                while c > a {
                                    c = idom[c].expect("processed");
                                }
                            }
                            a
                        }
                    });
                }
                if new != idom[i] {
                    idom[i] = new;
                    changed = true;
                }
            }
        }

        self.dom_children = vec![Vec::new(); n];
        for (i, &b) in order.iter().enumerate().skip(1) {
            let parent = order[idom[i].expect("reachable blocks have dominators")];
            self.dom_children[parent.index()].push(b);
        }

        // A back edge goes to a block at or before its source in reverse
        // postorder; in a reducible graph its target is a loop header. Other
        // edges are forward, and two or more make a merge point.
        self.merge = vec![false; n];
        self.loop_header = vec![false; n];
        for &b in &order {
            let mut forward = 0;
            for &p in &preds[b.index()] {
                if rpo_of(b) <= rpo_of(p) {
                    self.loop_header[b.index()] = true;
                } else {
                    forward += 1;
                }
            }
            self.merge[b.index()] = forward >= 2;
        }
    }

    fn is_backward(&self, from: BasicBlock, to: BasicBlock) -> bool {
        self.rpo[to.index()] <= self.rpo[from.index()]
    }

    /// The code for `x` and the blocks it dominates.
    fn do_tree(&mut self, x: BasicBlock) -> Result<()> {
        // A tree continues into the next one (code that only it leads to,
        // or that follows a merge point) in this loop, not by recursion, so
        // a long function's straight-line code doesn't nest calls.
        let mut next = Some(x);
        while let Some(x) = next {
            next = self.tree_step(x)?;
        }
        Ok(())
    }

    /// The code for `x` and the blocks it dominates, but for the tree to
    /// continue with after it, which it returns.
    fn tree_step(&mut self, x: BasicBlock) -> Result<Option<BasicBlock>> {
        let mut merges: Vec<BasicBlock> = self.dom_children[x.index()]
            .iter()
            .copied()
            .filter(|c| self.merge[c.index()])
            .collect();
        // The merge point that comes last gets the outermost `block`.
        merges.sort_by_key(|b| std::cmp::Reverse(self.rpo[b.index()]));
        if self.loop_header[x.index()] {
            self.emit(I::Loop(BlockType::Empty));
            self.ctx.push(Ctx::LoopHeadedBy(x));
            self.within(x, &merges)?;
            self.ctx.pop();
            self.emit(I::End);
            Ok(None)
        } else {
            self.node_within(x, &merges)
        }
    }

    /// `node_within`, and the trees it continues with.
    fn within(&mut self, x: BasicBlock, merges: &[BasicBlock]) -> Result<()> {
        let mut next = self.node_within(x, merges)?;
        while let Some(b) = next {
            next = self.tree_step(b)?;
        }
        Ok(())
    }

    /// The code for `x` inside `block`s for its merge points, which follow
    /// them; returns the tree to continue with.
    fn node_within(&mut self, x: BasicBlock, merges: &[BasicBlock]) -> Result<Option<BasicBlock>> {
        if let Some((&y, rest)) = merges.split_first() {
            self.emit(I::Block(BlockType::Empty));
            self.ctx.push(Ctx::BlockFollowedBy(y));
            self.within(x, rest)?;
            self.ctx.pop();
            self.emit(I::End);
            return Ok(Some(y));
        }
        let mut next = None;
        let block = &self.body.blocks[x.index()];
        for (k, Statement::Assign(place, rvalue)) in block.statements.iter().enumerate() {
            if let Some(info) = block.info.get(k) {
                self.mark(info.span);
            }
            // A lent query ([`lend_queries`]) is its source's locals, or
            // loaded from memory.
            if place.projection.is_empty()
                && matches!(self.reprs[place.local.index()], Repr::Query { .. })
            {
                if self.owned_queries.contains(&place.local.index()) {
                    self.copy_query(place.local.index(), rvalue)?;
                } else if self.loaded_queries.contains(&place.local.index()) {
                    self.load_query(place.local.index(), rvalue)?;
                }
                continue;
            }
            // A lent query stored (`_0 = &*q`, returned): its rows and
            // count, checked as every store of one.
            if let Some(src) = self.lent_source(place, rvalue) {
                self.store_query_at(place, &src)?;
                continue;
            }
            self.assign(place, rvalue)?;
            if let Some(&(_, slot)) = self.mirrors.iter().find(|m| m.0 == place.local.index())
                && let Repr::Value(w) = self.reprs[place.local.index()]
            {
                let start = self.code.len();
                self.emit(I::LocalGet(self.fp));
                self.emit(I::LocalGet(w));
                self.store(
                    Scalar::I32 {
                        signed: false,
                        bits: 1,
                    },
                    slot,
                );
                self.registering.push((start, self.code.len()));
            }
        }
        self.mark(block.terminator_span);
        match &block.terminator {
            Terminator::Goto(t) => next = self.tail_branch(x, *t)?,
            Terminator::SwitchInt {
                discr,
                targets,
                otherwise,
            } => self.switch(x, discr, targets, *otherwise)?,
            Terminator::Return => {
                self.epilogue();
                if let Repr::Value(w) = self.reprs[0] {
                    self.emit(I::LocalGet(w));
                }
                self.emit(I::Return);
            }
            Terminator::Unreachable => self.emit(I::Unreachable),
            // The end of a cleanup.
            Terminator::Resume => {
                self.epilogue();
                self.emit(I::Return);
            }
            Terminator::Drop { .. } => {
                return Err("has a drop that wasn't elaborated".to_owned());
            }
            Terminator::Intrinsic {
                kind,
                args,
                dest,
                target,
            } => {
                self.intrinsic(kind, args, dest)?;
                next = self.tail_branch(x, *target)?;
            }
            Terminator::CallDyn {
                method,
                args,
                dest,
                target,
                ..
            } => {
                self.call_dyn(*method, args, dest)?;
                next = self.tail_branch(x, *target)?;
            }
            Terminator::CallPointer {
                func,
                args,
                dest,
                target,
            } => {
                self.call_pointer(func, args, dest)?;
                next = self.tail_branch(x, *target)?;
            }
            Terminator::CallClosure {
                closure,
                generics,
                args,
                dest,
                target,
            } => {
                let index = self.calls.borrow_mut().closure(*closure, generics)?;
                self.call_closure(index, args, dest)?;
                next = self.tail_branch(x, *target)?;
            }
            Terminator::HostCall {
                func,
                args,
                dest,
                target,
            } => {
                match func {
                    HostFn::Spawn => {
                        let import = self.calls.borrow_mut().import("spawn");
                        self.emit(I::Call(import));
                        self.store_result(dest, Scalar::I64 { signed: false })?;
                    }
                    HostFn::Insert(component, joins) => {
                        let mut index = self.calls.borrow_mut().component(component)?;
                        if *joins {
                            index |= oxeon_host::JOINS_BUNDLE;
                        }
                        let import = self.calls.borrow_mut().import("insert");
                        // (entity, component index, address, size)
                        self.operand(&args[0])?;
                        let Operand::Copy(place) = &args[1] else {
                            return Err("inserts a constant component".to_owned());
                        };
                        let Access::Memory {
                            base,
                            offset,
                            layout,
                        } = self.access(place)?
                        else {
                            return Err("inserts a component it can't address".to_owned());
                        };
                        self.emit(I::I32Const(index as i32));
                        self.push_address(base, offset);
                        self.emit(I::I32Const(layout.size as i32));
                        self.emit(I::Call(import));
                    }
                    HostFn::InitResource(resource) => {
                        let index = self.calls.borrow_mut().component(resource)?;
                        let import = self.calls.borrow_mut().import("init_resource");
                        self.emit(I::I32Const(index as i32));
                        self.emit(I::Call(import));
                    }
                    HostFn::Write(message)
                    | HostFn::Trigger(message)
                    | HostFn::InsertResource(message) => {
                        let index = self.calls.borrow_mut().component(message)?;
                        let name = match func {
                            HostFn::Write(_) => "write",
                            HostFn::Trigger(_) => "trigger",
                            _ => "insert_resource",
                        };
                        let import = self.calls.borrow_mut().import(name);
                        // (type index, address, size)
                        let Operand::Copy(place) = &args[0] else {
                            return Err("writes a constant message".to_owned());
                        };
                        let Access::Memory {
                            base,
                            offset,
                            layout,
                        } = self.access(place)?
                        else {
                            return Err("writes a message it can't address".to_owned());
                        };
                        self.emit(I::I32Const(index as i32));
                        self.push_address(base, offset);
                        self.emit(I::I32Const(layout.size as i32));
                        self.emit(I::Call(import));
                    }
                    HostFn::LoadAsset(asset) => {
                        let index = self.calls.borrow_mut().asset(asset)?;
                        let import = self.calls.borrow_mut().import("load_asset");
                        // (asset type index, the path's address, its length)
                        self.emit(I::I32Const(index as i32));
                        self.operand(&args[0])?;
                        self.operand(&args[1])?;
                        self.emit(I::Call(import));
                        self.store_result(dest, Scalar::I64 { signed: false })?;
                    }
                    HostFn::Method {
                        name,
                        args: args_ty,
                        ret,
                    } => {
                        let index = self.calls.borrow_mut().method(name, args_ty, ret)?;
                        let import = self.calls.borrow_mut().import("call_method");
                        // (method index, the arguments' address, where a
                        // larger result goes: none yet)
                        self.emit(I::I32Const(index as i32));
                        self.operand(&args[0])?;
                        self.emit(I::I32Const(0));
                        self.emit(I::Call(import));
                        match self.scalar_of(ret)? {
                            None => self.emit(I::Drop),
                            Some(s) => {
                                // The result's bits, in the low end of
                                // the `i64`.
                                match s {
                                    Scalar::I64 { .. } => {}
                                    Scalar::I32 { .. } => self.emit(I::I32WrapI64),
                                    Scalar::F32 => {
                                        self.emit(I::I32WrapI64);
                                        self.emit(I::F32ReinterpretI32);
                                    }
                                    Scalar::F64 => self.emit(I::F64ReinterpretI64),
                                }
                                self.store_result(dest, s)?;
                            }
                        }
                    }
                    HostFn::Despawn => {
                        let import = self.calls.borrow_mut().import("despawn");
                        self.operand(&args[0])?;
                        self.emit(I::Call(import));
                    }
                    HostFn::Observe(observer) => {
                        let index = self
                            .calls
                            .borrow_mut()
                            .observed(crate::instances::Observed::Fn(*observer));
                        let import = self.calls.borrow_mut().import("observe");
                        // (entity, the observer's index, no captures)
                        self.operand(&args[0])?;
                        self.emit(I::I32Const(index as i32));
                        self.emit(I::I32Const(0));
                        self.emit(I::I32Const(0));
                        self.emit(I::Call(import));
                    }
                    HostFn::ObserveClosure(id) => {
                        let index = {
                            let mut calls = self.calls.borrow_mut();
                            calls.observer_closure(*id);
                            calls.observed(crate::instances::Observed::Closure(*id))
                        };
                        let import = self.calls.borrow_mut().import("observe");
                        // (entity, the observer's index, the address and
                        // size of the closure value: its captures, which
                        // the host copies)
                        self.operand(&args[0])?;
                        self.emit(I::I32Const(index as i32));
                        let place = match &args[1] {
                            Operand::Copy(p) => Some(p),
                            _ => None,
                        };
                        match place.map(|p| self.access(p)).transpose()? {
                            Some(Access::Memory {
                                base,
                                offset,
                                layout,
                            }) => {
                                self.push_address(base, offset);
                                self.emit(I::I32Const(layout.size as i32));
                            }
                            // Nothing captured.
                            _ => {
                                self.emit(I::I32Const(0));
                                self.emit(I::I32Const(0));
                            }
                        }
                        self.emit(I::Call(import));
                    }
                    HostFn::SystemClosure(id) => {
                        // The closure value (its captures) into its slot,
                        // and the slot marked written, for the host to
                        // copy once `plugin` returns.
                        let place = match &args[0] {
                            Operand::Copy(p) => Some(p),
                            _ => None,
                        };
                        let value = match place.map(|p| self.access(p)).transpose()? {
                            Some(Access::Memory {
                                base,
                                offset,
                                layout,
                            }) => Some((base, offset, layout.size)),
                            // Nothing captured.
                            _ => None,
                        };
                        let size = value.map_or(0, |(_, _, s)| s);
                        let (state, slot) = self.calls.borrow_mut().system_slot(*id, size);
                        if let Some((base, offset, size)) = value {
                            self.emit(I::I32Const(slot as i32));
                            self.push_address(base, offset);
                            self.copy_bytes(size);
                        }
                        self.emit(I::I32Const(state as i32));
                        self.emit(I::I32Const(1));
                        self.emit(I::I32Store(wasm_encoder::MemArg {
                            offset: 0,
                            align: 2,
                            target: wasm_encoder::MemArgTarget::Memory(0),
                            ordering: None,
                        }));
                    }
                    HostFn::LogSave | HostFn::LogRestore => {
                        let name = if matches!(func, HostFn::LogSave) {
                            "log_save"
                        } else {
                            "log_restore"
                        };
                        let import = self.calls.borrow_mut().import(name);
                        self.emit(I::Call(import));
                    }
                    HostFn::LogArg(kind) => {
                        let a = args.first().ok_or("logs an argument without a value")?;
                        self.log_arg(a, *kind)?;
                    }
                    HostFn::Log { site, kinds } => {
                        // Each argument as (kind, 64 bits), then the site.
                        for (a, kind) in args.iter().zip(kinds) {
                            self.log_arg(a, *kind)?;
                        }
                        let index = self.calls.borrow_mut().log_site(site);
                        let name = match site.level {
                            oxeon_syntax::format::Level::Panic
                            | oxeon_syntax::format::Level::Failure => "panic",
                            oxeon_syntax::format::Level::Format => "format",
                            _ => "log",
                        };
                        let log = self.calls.borrow_mut().import(name);
                        self.emit(I::I32Const(index as i32));
                        self.emit(I::Call(log));
                        if site.level == oxeon_syntax::format::Level::Format {
                            self.store_result(dest, Scalar::I64 { signed: false })?;
                        }
                        if name == "panic" {
                            self.panics = true;
                            self.emit(I::Call(UNWIND_FN));
                        }
                    }
                }
                next = self.tail_branch(x, *target)?;
            }
            Terminator::Call {
                func,
                type_args,
                args,
                dest,
                target,
            } => {
                // The call site a `#[track_caller]` function reports: this
                // one in the program, or the one this instance was called at.
                let site = block.terminator_span;
                let at = self.caller.or_else(|| {
                    ((site.start as usize) < self.calls.borrow().own_len && site.end > site.start)
                        .then_some(site)
                });
                let index = self.calls.borrow_mut().callee(*func, type_args, at)?;
                self.call(index, args, dest)?;
                match target {
                    Some(t) => next = self.tail_branch(x, *t)?,
                    None => self.emit(I::Unreachable),
                }
            }
        }
        Ok(next)
    }

    /// Jumps from `from` to `to`: a `br` to an enclosing construct, or the
    /// target's code inline when only `from` leads there.
    fn branch(&mut self, from: BasicBlock, to: BasicBlock) -> Result<()> {
        match self.tail_branch(from, to)? {
            Some(to) => self.do_tree(to),
            None => Ok(()),
        }
    }

    /// [`Self::branch`] as the last thing a block does: the target's tree,
    /// to continue with, if its code goes here.
    fn tail_branch(&mut self, from: BasicBlock, to: BasicBlock) -> Result<Option<BasicBlock>> {
        if self.is_backward(from, to) || self.merge[to.index()] {
            let wanted = if self.is_backward(from, to) {
                Ctx::LoopHeadedBy(to)
            } else {
                Ctx::BlockFollowedBy(to)
            };
            let depth = self
                .ctx
                .iter()
                .rev()
                .position(|c| *c == wanted)
                .expect("the branch target encloses the branch");
            self.emit(I::Br(depth as u32));
            Ok(None)
        } else {
            Ok(Some(to))
        }
    }

    fn switch(
        &mut self,
        from: BasicBlock,
        discr: &Operand,
        targets: &[(u128, BasicBlock)],
        otherwise: BasicBlock,
    ) -> Result<()> {
        let s = self.operand_scalar(discr)?.ok_or("switches on `()`")?;
        if let [(0, zero)] = targets
            && matches!(s, Scalar::I32 { .. })
        {
            // `if discr { otherwise } else { zero }`
            self.operand(discr)?;
            self.emit(I::If(BlockType::Empty));
            self.ctx.push(Ctx::IfThenElse);
            self.branch(from, otherwise)?;
            self.emit(I::Else);
            self.branch(from, *zero)?;
            self.ctx.pop();
            self.emit(I::End);
            return Ok(());
        }
        // A chain of comparisons for anything else.
        let scratch = self.new_local(s);
        self.operand(discr)?;
        self.emit(I::LocalSet(scratch));
        let mut opened = 0;
        for &(value, target) in targets {
            self.emit(I::LocalGet(scratch));
            self.int_const(s, value);
            self.arith(BinaryOp::Eq, s, None)?;
            self.emit(I::If(BlockType::Empty));
            self.ctx.push(Ctx::IfThenElse);
            self.branch(from, target)?;
            self.emit(I::Else);
            opened += 1;
        }
        self.branch(from, otherwise)?;
        for _ in 0..opened {
            self.ctx.pop();
            self.emit(I::End);
        }
        Ok(())
    }

    // ---- Places, operands and rvalues ------------------------------------------
}
