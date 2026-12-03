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

use oxeon_types::fast::HashSet;
use std::cell::RefCell;
use std::rc::Rc;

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
    let addressed: HashSet<usize> = body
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
    // Parameters that are borrowed are copied into the frame on entry.
    let mut spills = Vec::new();
    for local in body.args() {
        let i = local.index();
        if !addressed.contains(&i) {
            continue;
        }
        if let (Repr::Value(w), Class::Scalar(s)) = (&e.reprs[i], lcx.class(&body.locals[i].ty)?) {
            let w = *w;
            let offset = e.alloc(&*lcx.layout(&body.locals[i].ty)?);
            spills.push((w, offset, s));
            e.reprs[i] = Repr::Memory { base: e.fp, offset };
        }
    }
    for (i, decl) in body.locals.iter().enumerate() {
        if (1..=body.arg_count).contains(&i) || (i == 0 && ret == RetRepr::Memory) {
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
    // Prologue: sp -= frame; fp = sp.
    e.emit(I::GlobalGet(SP));
    e.frame_patches.push(e.code.len());
    e.emit(I::I32Const(0));
    e.emit(I::I32Sub);
    e.emit(I::LocalTee(e.fp));
    e.emit(I::GlobalSet(SP));
    for (w, offset, s) in spills {
        e.emit(I::LocalGet(e.fp));
        e.emit(I::LocalGet(w));
        e.store(s, offset);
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
            let len = if n == 0 { 5 } else { 4 };
            e.code[at - 1..at - 1 + len].fill(I::Nop);
        } else {
            e.code[at] = I::I32Const(frame);
        }
    }
    e.code.retain(|i| !matches!(i, I::Nop));
    Ok(Emitted {
        locals: e.local_types,
        code: e.code,
    })
}

/// A compiled function body. Calls use provisional indices (see
/// [`Emitted::finish`]) because imports, which come first in WebAssembly's
/// numbering, are only known once every function is compiled.
pub(crate) struct Emitted {
    locals: Vec<ValType>,
    code: Vec<I<'static>>,
}

/// Provisional indices at and above this are imports.
pub(crate) const IMPORT_BASE: u32 = 1 << 30;

impl Emitted {
    /// The final function, given how many imports the module has and the
    /// real indices of the indirect calls' types.
    pub fn finish(&self, imports: u32, indirect_types: &[u32]) -> Function {
        let mut f = Function::new_with_locals_types(self.locals.clone());
        let charges = fuel_charges(&self.code);
        let mut next_charge = charges.iter().peekable();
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
                I::Unreachable,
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
            match i {
                I::Call(x) if *x >= IMPORT_BASE => f.instruction(&I::Call(x - IMPORT_BASE)),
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
        f
    }
}

/// An arm of an `if` with fewer instructions than this is charged with the
/// code around it (as if it always ran); a longer one charges on its own,
/// when it runs.
const OWN_CHARGE_MIN: u64 = 16;

/// Where fuel is charged, and how much: after the instruction at the index
/// given (`None`: at the function's start), in order. Each stretch of code
/// charges its instructions when it starts: the function's body, each
/// loop's body (on each turn), and each arm of an `if` that's long enough
/// ([`OWN_CHARGE_MIN`]). A stretch doesn't count a nested one that charges
/// on its own; short arms count with what's around them, both of them, so
/// the fuel is an upper bound of the instructions run, close to it. Code
/// after a loop or an `if` is the enclosing stretch's, charged once.
pub(crate) fn fuel_charges(code: &[I<'static>]) -> Vec<(Option<usize>, u64)> {
    struct Stretch {
        at: Option<usize>,
        parent: usize,
        cost: u64,
        /// A loop's body or the function's: charged on its own however
        /// short.
        always: bool,
    }
    let mut stretches = vec![Stretch {
        at: None,
        parent: 0,
        cost: 0,
        always: true,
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
                    let parent = stretches[arm].parent;
                    open.push(start(&mut stretches, false, parent));
                }
            }
            I::Block(_) => open.push(None),
            I::End => {
                open.pop();
            }
            _ => {}
        }
    }
    // Short arms join their stretch, innermost first.
    let mut own = vec![true; stretches.len()];
    for s in (1..stretches.len()).rev() {
        if !stretches[s].always && stretches[s].cost < OWN_CHARGE_MIN {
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

    fn new_local(&mut self, s: Scalar) -> u32 {
        self.local_types.push(s.val_type());
        self.next_local += 1;
        self.next_local - 1
    }

    /// Reserves a frame slot; returns its offset from the frame pointer.
    fn alloc(&mut self, layout: &TyLayout) -> u32 {
        let offset = align_to(self.frame_size, layout.align.max(1));
        self.frame_size = offset + layout.size;
        offset
    }

    /// Pops the frame: sp = fp + frame.
    fn epilogue(&mut self) {
        self.emit(I::LocalGet(self.fp));
        self.frame_patches.push(self.code.len());
        self.emit(I::I32Const(0));
        self.emit(I::I32Add);
        self.emit(I::GlobalSet(SP));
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
        let mut stack = vec![(BasicBlock::ENTRY, 0usize)];
        visited[0] = true;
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
        for Statement::Assign(place, rvalue) in &block.statements {
            self.assign(place, rvalue)?;
        }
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
                    HostFn::Insert(component) => {
                        let index = self.calls.borrow_mut().component(component)?;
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
                    HostFn::Write(message) | HostFn::InsertResource(message) => {
                        let index = self.calls.borrow_mut().component(message)?;
                        let name = match func {
                            HostFn::Write(_) => "write",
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
                    HostFn::Despawn => {
                        let import = self.calls.borrow_mut().import("despawn");
                        self.operand(&args[0])?;
                        self.emit(I::Call(import));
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

    /// Calls function `index` with `args`, storing its result in `dest`.
    fn call(&mut self, index: u32, args: &[Operand], dest: &Place) -> Result<()> {
        let dest_class = self.class(&self.body.place_ty(dest))?;
        if let Class::Memory(_) = dest_class {
            // The callee writes the result through a pointer.
            let Access::Memory { base, offset, .. } = self.access(dest)? else {
                return Err("returns a struct into a place it can't address".to_owned());
            };
            self.push_address(base, offset);
        }
        for a in args {
            self.argument(a)?;
        }
        self.emit(I::Call(index));
        if let Class::Scalar(s) = dest_class {
            self.store_result(dest, s)?;
        }
        Ok(())
    }

    /// A closure's body called with the closure itself, by its address
    /// (as Rust's `&self` or `&mut self`), not a copy: what a `FnMut`
    /// changes in it stays changed.
    fn call_closure(&mut self, index: u32, args: &[Operand], dest: &Place) -> Result<()> {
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
        if let Class::Memory(_) = dest_class {
            let Access::Memory { base, offset, .. } = self.access(dest)? else {
                return Err("returns a struct into a place it can't address".to_owned());
            };
            self.push_address(base, offset);
        }
        self.push_address(base, offset);
        for a in rest {
            self.argument(a)?;
        }
        self.emit(I::Call(index));
        if let Class::Scalar(s) = dest_class {
            self.store_result(dest, s)?;
        }
        Ok(())
    }

    /// The prelude's memory operations.
    fn intrinsic(&mut self, kind: &Intrinsic, args: &[Operand], dest: &Place) -> Result<()> {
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
                self.emit_size_class(old, align, k_old);
                self.emit_size_class(size, align, k_new);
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
                let (_, results) = crate::wasi_signature(name).ok_or_else(|| {
                    format!("uses the WASI function `{name}`, which Oxeon doesn't know")
                })?;
                let import = self
                    .calls
                    .borrow_mut()
                    .import(crate::wasi_import_name(name));
                for a in args {
                    self.operand(a)?;
                }
                self.emit(I::Call(import));
                if results.is_empty() {
                    Ok(())
                } else {
                    self.store_result(
                        dest,
                        Scalar::I32 {
                            signed: true,
                            bits: 32,
                        },
                    )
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
                self.argument(&args[0])?;
                self.emit(I::Call(import));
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
            Intrinsic::Copy => {
                for a in args {
                    self.operand(a)?;
                }
                self.emit(I::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });
                Ok(())
            }
            Intrinsic::Opaque => Err("uses something that isn't defined in this file".to_owned()),
            Intrinsic::ElementRef(t) => {
                let size = self.lcx.layout(t)?.size;
                self.operand(&args[0])?;
                self.operand(&args[1])?;
                self.emit(I::I32Const(size as i32));
                self.emit(I::I32Mul);
                self.emit(I::I32Add);
                self.store_result(dest, POINTER)
            }
        }
    }

    /// Calls method slot `method` of the `&dyn Trait` in `args[0]`: its data
    /// pointer is the `self` argument, and its method table says which
    /// function to call.
    fn call_dyn(&mut self, method: usize, args: &[Operand], dest: &Place) -> Result<()> {
        let Operand::Copy(receiver) = &args[0] else {
            return Err("calls a `dyn` method on a constant".to_owned());
        };
        let Access::Memory {
            base: fat,
            offset: fat_offset,
            ..
        } = self.access(receiver)?
        else {
            return Err("calls a `dyn` method on something that isn't a `&dyn`".to_owned());
        };
        let mut params = Vec::new();
        let dest_class = self.class(&self.body.place_ty(dest))?;
        if let Class::Memory(_) = dest_class {
            let Access::Memory { base, offset, .. } = self.access(dest)? else {
                return Err("returns a struct into a place it can't address".to_owned());
            };
            self.push_address(base, offset);
            params.push(ValType::I32);
        }
        // `self`: the data pointer.
        self.emit(I::LocalGet(fat));
        self.load(POINTER, fat_offset);
        params.push(ValType::I32);
        for a in &args[1..] {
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
        // (Slot 0 drops a boxed one; the methods follow.)
        let slot = if method == oxeon_mir::DYN_DROP {
            0
        } else {
            method + 1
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
        Ok(())
    }

    /// Calls the function whose table slot is the `fn` pointer `func`.
    fn call_pointer(&mut self, func: &Operand, args: &[Operand], dest: &Place) -> Result<()> {
        let mut params = Vec::new();
        let dest_class = self.class(&self.body.place_ty(dest))?;
        if let Class::Memory(_) = dest_class {
            let Access::Memory { base, offset, .. } = self.access(dest)? else {
                return Err("returns a struct into a place it can't address".to_owned());
            };
            self.push_address(base, offset);
            params.push(ValType::I32);
        }
        for a in args {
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
        Ok(())
    }

    /// Stores the number a call left on the stack into `dest`.
    fn store_result(&mut self, dest: &Place, s: Scalar) -> Result<()> {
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

    fn class(&self, ty: &Ty) -> Result<Class> {
        self.lcx.class(ty)
    }

    fn scalar_of(&self, ty: &Ty) -> Result<Option<Scalar>> {
        Ok(match self.class(ty)? {
            Class::Scalar(s) => Some(s),
            Class::None => None,
            Class::Memory(_) => return Err("does arithmetic on a struct".to_owned()),
        })
    }

    /// Finds where a place lives. May emit loads (into fresh locals) to
    /// follow pointers stored in memory, so call it before pushing the
    /// operation's other operands.
    fn access(&mut self, place: &Place) -> Result<Access> {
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
                    let fields = layout
                        .fields(variant)
                        .ok_or("reads a field of something without fields")?;
                    let slot = fields
                        .iter()
                        .find(|f| f.name == *name)
                        .ok_or("reads an unknown field")?;
                    mem = Some((base, offset + slot.offset));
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

    fn push_address(&mut self, base: u32, offset: u32) {
        self.emit(I::LocalGet(base));
        if offset != 0 {
            self.emit(I::I32Const(offset as i32));
            self.emit(I::I32Add);
        }
    }

    /// Copies `size` bytes; the destination and source addresses are on
    /// the stack.
    fn copy_bytes(&mut self, size: u32) {
        self.emit(I::I32Const(size as i32));
        self.emit(I::MemoryCopy {
            src_mem: 0,
            dst_mem: 0,
        });
    }

    /// Copies the operand (a struct, enum or tuple) to `dst` + `offset`.
    fn copy_operand_to(&mut self, op: &Operand, dst: u32, offset: u32) -> Result<()> {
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
        self.push_address(dst, offset);
        self.push_address(base, src);
        self.copy_bytes(layout.size);
        Ok(())
    }

    fn assign(&mut self, place: &Place, rvalue: &Rvalue) -> Result<()> {
        let ty = self.body.place_ty(place);
        match self.access(place)? {
            Access::None => Ok(()),
            Access::Local(w) => {
                self.rvalue(rvalue, &ty)?;
                self.emit(I::LocalSet(w));
                Ok(())
            }
            Access::Scalar { base, offset, s } => {
                self.emit(I::LocalGet(base));
                self.rvalue(rvalue, &ty)?;
                self.store(s, offset);
                Ok(())
            }
            Access::Memory {
                base,
                offset,
                layout,
            } => match rvalue {
                Rvalue::Use(op) => self.copy_operand_to(op, base, offset),
                // A string literal: its address in the module's memory, and
                // its length.
                Rvalue::StrLit(text) => {
                    let addr = self.calls.borrow_mut().intern_str(text);
                    self.emit(I::LocalGet(base));
                    self.emit(I::I32Const(addr as i32));
                    self.store(POINTER, offset);
                    self.emit(I::LocalGet(base));
                    self.emit(I::I32Const(text.len() as i32));
                    self.store(POINTER, offset + 4);
                    Ok(())
                }
                Rvalue::Duplicate(place) => {
                    self.copy_operand_to(&Operand::Copy(place.clone()), base, offset)
                }
                Rvalue::Aggregate(kind, fields) => {
                    self.aggregate(*kind, fields, base, offset, &layout)
                }
                // `&dyn Trait`: the pointer, then the type's method table.
                Rvalue::MakeDyn {
                    value,
                    ty,
                    trait_def,
                } => {
                    let vtable = self.calls.borrow_mut().vtable(*trait_def, ty)?;
                    self.emit(I::LocalGet(base));
                    self.operand(value)?;
                    self.store(POINTER, offset);
                    self.emit(I::LocalGet(base));
                    self.emit(I::I32Const(vtable as i32));
                    self.store(POINTER, offset + 4);
                    Ok(())
                }
                // `&*b` for a `b: Box<dyn Trait>` (or a `&dyn Trait`): the
                // same pointer and method table.
                Rvalue::Ref(_, p) if p.projection.last() == Some(&Projection::Deref) => {
                    let prefix = Place {
                        local: p.local,
                        projection: p.projection[..p.projection.len() - 1].to_vec(),
                    };
                    self.copy_operand_to(&Operand::Copy(prefix), base, offset)
                }
                // `&(*p).inner` for a `p: &Path`, a struct that only wraps
                // an unsized value: the same address and length.
                Rvalue::Ref(_, p)
                    if p.projection.len() >= 2
                        && matches!(
                            p.projection[p.projection.len() - 2..],
                            [Projection::Deref, Projection::Field { .. }]
                        )
                        && {
                            let prefix = Place {
                                local: p.local,
                                projection: p.projection[..p.projection.len() - 2].to_vec(),
                            };
                            match self.body.place_ty(&prefix) {
                                Ty::Ref(_, inner) | Ty::Box(inner) => {
                                    self.lcx.unsized_core(&inner).is_some()
                                        && matches!(*inner, Ty::Adt(..))
                                }
                                _ => false,
                            }
                        } =>
                {
                    let prefix = Place {
                        local: p.local,
                        projection: p.projection[..p.projection.len() - 2].to_vec(),
                    };
                    self.copy_operand_to(&Operand::Copy(prefix), base, offset)
                }
                _ => Err("computes a struct in a way it can't compile yet".to_owned()),
            },
        }
    }

    /// `size` bytes from the arena, aligned to `align` (locals), their
    /// address in local `p`: the heap's top moves past them, and memory
    /// grows to fit (past the limit, the host is told, then it traps).
    fn emit_alloc(&mut self, size: u32, align: u32, p: u32) {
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
    /// (locals), into local `k`: the power of two it's rounded up to (at
    /// least 16, room for the list's link), as its exponent.
    fn emit_size_class(&mut self, size: u32, align: u32, k: u32) {
        let n = self.new_local(POINTER);
        self.emit(I::LocalGet(size));
        self.emit(I::LocalSet(n));
        for floor in [None, Some(16)] {
            match floor {
                None => {
                    self.emit(I::LocalGet(n));
                    self.emit(I::LocalGet(align));
                    self.emit(I::I32LtU);
                    self.emit(I::If(BlockType::Empty));
                    self.emit(I::LocalGet(align));
                    self.emit(I::LocalSet(n));
                    self.emit(I::End);
                }
                Some(f) => {
                    self.emit(I::LocalGet(n));
                    self.emit(I::I32Const(f));
                    self.emit(I::I32LtU);
                    self.emit(I::If(BlockType::Empty));
                    self.emit(I::I32Const(f));
                    self.emit(I::LocalSet(n));
                    self.emit(I::End);
                }
            }
        }
        // 32 - clz(n - 1): the exponent of the power of two at or above n.
        self.emit(I::I32Const(32));
        self.emit(I::LocalGet(n));
        self.emit(I::I32Const(1));
        self.emit(I::I32Sub);
        self.emit(I::I32Clz);
        self.emit(I::I32Sub);
        self.emit(I::LocalSet(k));
    }

    /// The address of class `k`'s list head (local), into local `slot`,
    /// making the table (32 heads, all empty) from the heap the first time.
    fn emit_free_list_slot(&mut self, k: u32, slot: u32) {
        self.emit(I::GlobalGet(FREE_LISTS));
        self.emit(I::I32Eqz);
        self.emit(I::If(BlockType::Empty));
        let (size, align, t) = (
            self.new_local(POINTER),
            self.new_local(POINTER),
            self.new_local(POINTER),
        );
        self.emit(I::I32Const(128));
        self.emit(I::LocalSet(size));
        self.emit(I::I32Const(4));
        self.emit(I::LocalSet(align));
        self.emit_alloc(size, align, t);
        self.emit(I::LocalGet(t));
        self.emit(I::I32Const(0));
        self.emit(I::I32Const(128));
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
    fn emit_fl_alloc(&mut self, size: u32, align: u32, p: u32) {
        let (k, slot) = (self.new_local(POINTER), self.new_local(POINTER));
        self.emit_size_class(size, align, k);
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
        let (bsize, balign) = (self.new_local(POINTER), self.new_local(POINTER));
        self.emit(I::I32Const(1));
        self.emit(I::LocalGet(k));
        self.emit(I::I32Shl);
        self.emit(I::LocalTee(bsize));
        self.emit(I::LocalSet(balign));
        self.emit(I::LocalGet(balign));
        self.emit(I::I32Const(16));
        self.emit(I::I32GtU);
        self.emit(I::If(BlockType::Empty));
        self.emit(I::I32Const(16));
        self.emit(I::LocalSet(balign));
        self.emit(I::End);
        self.emit_alloc(bsize, balign, p);
        self.emit(I::End);
    }

    /// Puts the block at `ptr` (locals: from `alloc(size, align)`) on its
    /// class's list.
    fn emit_fl_free(&mut self, ptr: u32, size: u32, align: u32) {
        let (k, slot) = (self.new_local(POINTER), self.new_local(POINTER));
        self.emit_size_class(size, align, k);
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

    /// Builds a struct, variant or tuple at `base` + `offset`.
    fn aggregate(
        &mut self,
        kind: AggregateKind,
        fields: &[(String, Operand)],
        base: u32,
        offset: u32,
        layout: &TyLayout,
    ) -> Result<()> {
        let variant = match kind {
            AggregateKind::Variant(_, index) => {
                self.emit(I::LocalGet(base));
                self.emit(I::I32Const(index as i32));
                self.store(
                    Scalar::I32 {
                        signed: false,
                        bits: 32,
                    },
                    offset,
                );
                Some(index)
            }
            _ => None,
        };
        let slots = layout
            .fields_at(variant)
            .ok_or("builds a value whose layout doesn't match")?
            .to_vec();
        for (name, op) in fields {
            let slot = slots
                .iter()
                .find(|f| f.name == *name)
                .ok_or("builds a value with an unknown field")?;
            match self.class(&slot.ty)? {
                Class::None => {}
                Class::Scalar(s) => {
                    self.emit(I::LocalGet(base));
                    self.operand(op)?;
                    self.store(s, offset + slot.offset);
                }
                Class::Memory(_) => self.copy_operand_to(op, base, offset + slot.offset)?,
            }
        }
        Ok(())
    }

    fn operand_scalar(&self, op: &Operand) -> Result<Option<Scalar>> {
        self.scalar_of(&self.body.operand_ty(op))
    }

    /// Pushes a number-like operand's value.
    /// Sends one log argument to the host: its kind, and its 64 bits.
    fn log_arg(&mut self, a: &Operand, kind: oxeon_syntax::format::ArgKind) -> Result<()> {
        use oxeon_syntax::format::ArgKind as K;
        let arg = self.calls.borrow_mut().import("log_arg");
        self.emit(I::I32Const(kind.code() as i32));
        self.operand(a)?;
        match kind {
            K::I64 | K::U64 | K::Entity | K::Str | K::TextBytes => {}
            // Pointer-sized integers are 32 bits here.
            K::Isize => self.emit(I::I64ExtendI32S),
            K::F32 => {
                self.emit(I::I32ReinterpretF32);
                self.emit(I::I64ExtendI32U);
            }
            K::F64 => self.emit(I::I64ReinterpretF64),
            _ => self.emit(I::I64ExtendI32U),
        }
        self.emit(I::Call(arg));
        Ok(())
    }

    fn operand(&mut self, op: &Operand) -> Result<()> {
        match op {
            Operand::Copy(place) => match self.access(place)? {
                Access::None => {}
                Access::Local(w) => self.emit(I::LocalGet(w)),
                Access::Scalar { base, offset, s } => {
                    self.emit(I::LocalGet(base));
                    self.load(s, offset);
                }
                Access::Memory { .. } => {
                    return Err("uses a struct where a number is expected".to_owned());
                }
            },
            Operand::Const(c) => {
                let Some(s) = self.scalar_of(&c.ty)? else {
                    return Ok(());
                };
                match c.value {
                    ConstValue::Int(v) => self.int_const(s, v),
                    ConstValue::Float(v) => match s {
                        Scalar::F32 => self.emit(I::F32Const((v as f32).into())),
                        Scalar::F64 => self.emit(I::F64Const(v.into())),
                        _ => return Err("uses a float literal as an integer".to_owned()),
                    },
                    ConstValue::Unit => {}
                }
            }
        }
        Ok(())
    }

    /// Pushes a call argument: its value, or for a struct, enum or tuple the
    /// address of a fresh copy.
    fn argument(&mut self, op: &Operand) -> Result<()> {
        match self.class(&self.body.operand_ty(op))? {
            Class::Memory(layout) => {
                let slot = self.alloc(&layout);
                self.copy_operand_to(op, self.fp, slot)?;
                self.push_address(self.fp, slot);
                Ok(())
            }
            _ => self.operand(op),
        }
    }

    fn int_const(&mut self, s: Scalar, v: u128) {
        match s {
            Scalar::I32 { .. } => self.emit(I::I32Const(v as u32 as i32)),
            Scalar::I64 { .. } => self.emit(I::I64Const(v as u64 as i64)),
            Scalar::F32 => self.emit(I::F32Const((v as f32).into())),
            Scalar::F64 => self.emit(I::F64Const((v as f64).into())),
        }
    }

    /// Pushes the rvalue's value, of the number-like type `ty`.
    fn rvalue(&mut self, rvalue: &Rvalue, ty: &Ty) -> Result<()> {
        match rvalue {
            Rvalue::Use(op) => self.operand(op),
            Rvalue::Duplicate(place) => self.operand(&Operand::Copy(place.clone())),
            Rvalue::StrLit(_) => Err("uses a string literal as a number".to_owned()),
            // `b"hi"`: the address of its bytes.
            Rvalue::BytesLit(bytes) => {
                let addr = self.calls.borrow_mut().intern_bytes(bytes);
                self.emit(I::I32Const(addr as i32));
                Ok(())
            }
            Rvalue::FnPointer(f) => {
                let slot = self.calls.borrow_mut().fn_pointer(f)?;
                self.emit(I::I32Const(slot as i32));
                Ok(())
            }
            Rvalue::Binary(op, a, b) => {
                let s = self.operand_scalar(a)?.ok_or("does arithmetic on `()`")?;
                let rhs = self.operand_scalar(b)?;
                self.operand(a)?;
                self.operand(b)?;
                self.arith(*op, s, rhs)
            }
            Rvalue::Unary(op, a) => {
                let s = self.operand_scalar(a)?.ok_or("negates `()`")?;
                match op {
                    UnaryOp::Neg => match s {
                        Scalar::F32 => {
                            self.operand(a)?;
                            self.emit(I::F32Neg);
                        }
                        Scalar::F64 => {
                            self.operand(a)?;
                            self.emit(I::F64Neg);
                        }
                        Scalar::I32 { .. } => {
                            self.emit(I::I32Const(0));
                            self.operand(a)?;
                            self.emit(I::I32Sub);
                            self.normalize(s);
                        }
                        Scalar::I64 { .. } => {
                            self.emit(I::I64Const(0));
                            self.operand(a)?;
                            self.emit(I::I64Sub);
                        }
                    },
                    UnaryOp::Not => {
                        self.operand(a)?;
                        match s {
                            Scalar::I32 { bits: 1, .. } => self.emit(I::I32Eqz),
                            Scalar::I32 { .. } => {
                                self.emit(I::I32Const(-1));
                                self.emit(I::I32Xor);
                                self.normalize(s);
                            }
                            Scalar::I64 { .. } => {
                                self.emit(I::I64Const(-1));
                                self.emit(I::I64Xor);
                            }
                            _ => return Err("uses `!` on a float".to_owned()),
                        }
                    }
                    UnaryOp::Deref => return Err("dereferences a pointer".to_owned()),
                }
                Ok(())
            }
            Rvalue::Cast(op, to) => {
                let from = self.operand_scalar(op)?.ok_or("casts `()`")?;
                let to = self.scalar_of(to)?.ok_or("casts to `()`")?;
                self.operand(op)?;
                self.cast(from, to);
                Ok(())
            }
            Rvalue::Ref(_, place) => match self.access(place)? {
                Access::Scalar { base, offset, .. } | Access::Memory { base, offset, .. } => {
                    self.push_address(base, offset);
                    Ok(())
                }
                Access::Local(_) => Err("takes a reference to a local number".to_owned()),
                // A reference to a value of no size (`()`, a function item):
                // any address does, as nothing is read through it.
                Access::None => {
                    self.emit(I::I32Const(1));
                    Ok(())
                }
            },
            Rvalue::Discriminant(place) => match self.access(place)? {
                Access::Memory { base, offset, .. } => {
                    self.emit(I::LocalGet(base));
                    self.load(
                        Scalar::I32 {
                            signed: false,
                            bits: 32,
                        },
                        offset,
                    );
                    Ok(())
                }
                _ => Err("matches on something that isn't an enum".to_owned()),
            },
            Rvalue::Aggregate(..) | Rvalue::MakeDyn { .. } => {
                Err("builds a struct in a number context".to_owned())
            }
            Rvalue::QueryLen(q) => {
                let Repr::Query { count, .. } = self.reprs[q.index()] else {
                    return Err("uses a query that isn't a parameter".to_owned());
                };
                self.emit(I::LocalGet(count));
                Ok(())
            }
            Rvalue::QueryItem { query, index, item } => {
                let Repr::Query {
                    rows, query: ref q, ..
                } = self.reprs[query.index()]
                else {
                    return Err("uses a query that isn't a parameter".to_owned());
                };
                let (row_size, offset) = (q.row_size, q.offsets[*item]);
                self.emit(I::LocalGet(rows));
                self.operand(index)?;
                self.emit(I::I32Const(row_size as i32));
                self.emit(I::I32Mul);
                self.emit(I::I32Add);
                if offset != 0 {
                    self.emit(I::I32Const(offset as i32));
                    self.emit(I::I32Add);
                }
                debug_assert!(matches!(ty, Ty::Ref(..)));
                Ok(())
            }
        }
    }

    // ---- Instructions ------------------------------------------------------------

    /// The operator for two operands on the stack, both of type `s` (the
    /// right side of a shift may differ, as `rhs`).
    fn arith(&mut self, op: BinaryOp, s: Scalar, rhs: Option<Scalar>) -> Result<()> {
        use BinaryOp::*;
        if matches!(op, Shl | Shr)
            && let Some(r) = rhs
            && r.val_type() != s.val_type()
        {
            match (s.val_type(), r.val_type()) {
                (ValType::I64, ValType::I32) => self.emit(I::I64ExtendI32U),
                (ValType::I32, ValType::I64) => self.emit(I::I32WrapI64),
                _ => return Err("shifts by a float".to_owned()),
            }
        }
        let signed = s.signed();
        let pick = |s_op: I<'static>, u_op: I<'static>| if signed { s_op } else { u_op };
        let i = match (s, op) {
            (Scalar::I32 { .. }, Add) => I::I32Add,
            (Scalar::I32 { .. }, Sub) => I::I32Sub,
            (Scalar::I32 { .. }, Mul) => I::I32Mul,
            (Scalar::I32 { .. }, Div) => pick(I::I32DivS, I::I32DivU),
            (Scalar::I32 { .. }, Rem) => pick(I::I32RemS, I::I32RemU),
            (Scalar::I32 { .. }, BitAnd) => I::I32And,
            (Scalar::I32 { .. }, BitOr) => I::I32Or,
            (Scalar::I32 { .. }, BitXor) => I::I32Xor,
            (Scalar::I32 { .. }, Shl) => I::I32Shl,
            (Scalar::I32 { .. }, Shr) => pick(I::I32ShrS, I::I32ShrU),
            (Scalar::I32 { .. }, Eq) => I::I32Eq,
            (Scalar::I32 { .. }, Ne) => I::I32Ne,
            (Scalar::I32 { .. }, Lt) => pick(I::I32LtS, I::I32LtU),
            (Scalar::I32 { .. }, Le) => pick(I::I32LeS, I::I32LeU),
            (Scalar::I32 { .. }, Gt) => pick(I::I32GtS, I::I32GtU),
            (Scalar::I32 { .. }, Ge) => pick(I::I32GeS, I::I32GeU),
            (Scalar::I64 { .. }, Add) => I::I64Add,
            (Scalar::I64 { .. }, Sub) => I::I64Sub,
            (Scalar::I64 { .. }, Mul) => I::I64Mul,
            (Scalar::I64 { .. }, Div) => pick(I::I64DivS, I::I64DivU),
            (Scalar::I64 { .. }, Rem) => pick(I::I64RemS, I::I64RemU),
            (Scalar::I64 { .. }, BitAnd) => I::I64And,
            (Scalar::I64 { .. }, BitOr) => I::I64Or,
            (Scalar::I64 { .. }, BitXor) => I::I64Xor,
            (Scalar::I64 { .. }, Shl) => I::I64Shl,
            (Scalar::I64 { .. }, Shr) => pick(I::I64ShrS, I::I64ShrU),
            (Scalar::I64 { .. }, Eq) => I::I64Eq,
            (Scalar::I64 { .. }, Ne) => I::I64Ne,
            (Scalar::I64 { .. }, Lt) => pick(I::I64LtS, I::I64LtU),
            (Scalar::I64 { .. }, Le) => pick(I::I64LeS, I::I64LeU),
            (Scalar::I64 { .. }, Gt) => pick(I::I64GtS, I::I64GtU),
            (Scalar::I64 { .. }, Ge) => pick(I::I64GeS, I::I64GeU),
            (Scalar::F32, Add) => I::F32Add,
            (Scalar::F32, Sub) => I::F32Sub,
            (Scalar::F32, Mul) => I::F32Mul,
            (Scalar::F32, Div) => I::F32Div,
            (Scalar::F32, Eq) => I::F32Eq,
            (Scalar::F32, Ne) => I::F32Ne,
            (Scalar::F32, Lt) => I::F32Lt,
            (Scalar::F32, Le) => I::F32Le,
            (Scalar::F32, Gt) => I::F32Gt,
            (Scalar::F32, Ge) => I::F32Ge,
            (Scalar::F64, Add) => I::F64Add,
            (Scalar::F64, Sub) => I::F64Sub,
            (Scalar::F64, Mul) => I::F64Mul,
            (Scalar::F64, Div) => I::F64Div,
            (Scalar::F64, Eq) => I::F64Eq,
            (Scalar::F64, Ne) => I::F64Ne,
            (Scalar::F64, Lt) => I::F64Lt,
            (Scalar::F64, Le) => I::F64Le,
            (Scalar::F64, Gt) => I::F64Gt,
            (Scalar::F64, Ge) => I::F64Ge,
            _ => {
                return Err(format!(
                    "uses an operator on `{}` it can't compile yet",
                    scalar_name(s)
                ));
            }
        };
        self.emit(i);
        if matches!(op, Add | Sub | Mul | Shl) {
            self.normalize(s);
        }
        Ok(())
    }

    /// Keeps 8- and 16-bit integers in range after arithmetic: they live in
    /// 32-bit WebAssembly values and wrap like Rust's release builds.
    fn normalize(&mut self, s: Scalar) {
        match s {
            Scalar::I32 {
                signed: true,
                bits: 8,
            } => self.emit(I::I32Extend8S),
            Scalar::I32 {
                signed: true,
                bits: 16,
            } => self.emit(I::I32Extend16S),
            Scalar::I32 {
                signed: false,
                bits: 8,
            } => {
                self.emit(I::I32Const(0xFF));
                self.emit(I::I32And);
            }
            Scalar::I32 {
                signed: false,
                bits: 16,
            } => {
                self.emit(I::I32Const(0xFFFF));
                self.emit(I::I32And);
            }
            _ => {}
        }
    }

    /// `as` conversions; floats to integers saturate, like Rust's.
    fn cast(&mut self, from: Scalar, to: Scalar) {
        use Scalar::*;
        match (from, to) {
            (I32 { .. }, I32 { .. }) => {}
            (I64 { .. }, I64 { .. }) | (F32, F32) | (F64, F64) => {}
            (I32 { signed, .. }, I64 { .. }) => self.emit(if signed {
                I::I64ExtendI32S
            } else {
                I::I64ExtendI32U
            }),
            (I64 { .. }, I32 { .. }) => self.emit(I::I32WrapI64),
            (I32 { signed, .. }, F32) => self.emit(if signed {
                I::F32ConvertI32S
            } else {
                I::F32ConvertI32U
            }),
            (I32 { signed, .. }, F64) => self.emit(if signed {
                I::F64ConvertI32S
            } else {
                I::F64ConvertI32U
            }),
            (I64 { signed }, F32) => self.emit(if signed {
                I::F32ConvertI64S
            } else {
                I::F32ConvertI64U
            }),
            (I64 { signed }, F64) => self.emit(if signed {
                I::F64ConvertI64S
            } else {
                I::F64ConvertI64U
            }),
            (F32, I32 { signed, .. }) => self.emit(if signed {
                I::I32TruncSatF32S
            } else {
                I::I32TruncSatF32U
            }),
            (F64, I32 { signed, .. }) => self.emit(if signed {
                I::I32TruncSatF64S
            } else {
                I::I32TruncSatF64U
            }),
            (F32, I64 { signed }) => self.emit(if signed {
                I::I64TruncSatF32S
            } else {
                I::I64TruncSatF32U
            }),
            (F64, I64 { signed }) => self.emit(if signed {
                I::I64TruncSatF64S
            } else {
                I::I64TruncSatF64U
            }),
            (F32, F64) => self.emit(I::F64PromoteF32),
            (F64, F32) => self.emit(I::F32DemoteF64),
        }
        if matches!(to, I32 { bits: 8 | 16, .. }) {
            self.normalize(to);
        }
    }

    fn mem_arg(s: Scalar, offset: u32) -> MemArg {
        MemArg {
            offset: u64::from(offset),
            align: s.size().trailing_zeros(),
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        }
    }

    /// Replaces the pointer on the stack with the value at `pointer + offset`.
    fn load(&mut self, s: Scalar, offset: u32) {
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
    fn store(&mut self, s: Scalar, offset: u32) {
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
