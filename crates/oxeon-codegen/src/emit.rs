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

use std::collections::HashMap;

use oxeon_mir::{
    BasicBlock, Body, ConstValue, Operand, Place, Projection, Rvalue, Statement, Terminator,
};
use oxeon_syntax::ast::{BinaryOp, UnaryOp};
use oxeon_types::{DefId, Resolution, Ty};
use wasm_encoder::{BlockType, Function, Instruction as I, MemArg, ValType};

use crate::{Layouts, POINTER, QueryLocal, Result, Scalar, primitive_scalar, scalar, scalar_name};

/// How a MIR local is stored.
#[derive(Clone)]
enum Repr {
    /// `()` and `!`: nothing.
    None,
    Value(u32, Scalar),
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
    /// At `offset` from the pointer in a local.
    Memory {
        base: u32,
        offset: u32,
        s: Scalar,
    },
}

pub(crate) struct Emitter<'g> {
    body: &'g Body,
    res: &'g Resolution,
    layouts: &'g Layouts,
    index: &'g HashMap<DefId, u32>,
    reprs: Vec<Repr>,
    local_types: Vec<ValType>,
    next_local: u32,
    code: Vec<I<'static>>,
    ctx: Vec<Ctx>,
    // Control-flow graph facts, by block index.
    rpo: Vec<Option<usize>>,
    dom_children: Vec<Vec<BasicBlock>>,
    merge: Vec<bool>,
    loop_header: Vec<bool>,
}

/// Compiles a body whose parameters arrive as `params` (in order).
pub(crate) fn function(
    body: &Body,
    params: &[crate::ParamRepr],
    res: &Resolution,
    layouts: &Layouts,
    index: &HashMap<DefId, u32>,
) -> Result<Function> {
    let mut e = Emitter {
        body,
        res,
        layouts,
        index,
        reprs: vec![Repr::None; body.locals.len()],
        local_types: Vec::new(),
        next_local: 0,
        code: Vec::new(),
        ctx: Vec::new(),
        rpo: Vec::new(),
        dom_children: Vec::new(),
        merge: Vec::new(),
        loop_header: Vec::new(),
    };
    // Parameters first, in WebAssembly's numbering.
    for (local, param) in body.args().zip(params) {
        e.reprs[local.index()] = match param {
            crate::ParamRepr::Value(s) => {
                e.next_local += 1;
                Repr::Value(e.next_local - 1, *s)
            }
            crate::ParamRepr::Query(q) => {
                e.next_local += 2;
                Repr::Query {
                    rows: e.next_local - 2,
                    count: e.next_local - 1,
                    query: q.clone(),
                }
            }
        };
    }
    for (i, decl) in body.locals.iter().enumerate() {
        if (1..=body.arg_count).contains(&i) {
            continue;
        }
        if let Some(s) = scalar(&decl.ty, res, layouts)? {
            let w = e.new_local(s);
            e.reprs[i] = Repr::Value(w, s);
        }
    }
    e.analyze();
    e.do_tree(BasicBlock::ENTRY)?;
    // Every path ends in `return` or a branch, but the validator still
    // needs to know the end of the function isn't reached.
    e.emit(I::Unreachable);
    let mut f = Function::new_with_locals_types(e.local_types.clone());
    for instruction in &e.code {
        f.instruction(instruction);
    }
    f.instruction(&I::End);
    Ok(f)
}

impl Emitter<'_> {
    fn emit(&mut self, i: I<'static>) {
        self.code.push(i);
    }

    fn new_local(&mut self, s: Scalar) -> u32 {
        self.local_types.push(s.val_type());
        self.next_local += 1;
        self.next_local - 1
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
            self.node_within(x, &merges)?;
            self.ctx.pop();
            self.emit(I::End);
        } else {
            self.node_within(x, &merges)?;
        }
        Ok(())
    }

    fn node_within(&mut self, x: BasicBlock, merges: &[BasicBlock]) -> Result<()> {
        if let Some((&y, rest)) = merges.split_first() {
            self.emit(I::Block(BlockType::Empty));
            self.ctx.push(Ctx::BlockFollowedBy(y));
            self.node_within(x, rest)?;
            self.ctx.pop();
            self.emit(I::End);
            return self.do_tree(y);
        }
        let block = &self.body.blocks[x.index()];
        for Statement::Assign(place, rvalue) in &block.statements {
            self.assign(place, rvalue)?;
        }
        match &block.terminator {
            Terminator::Goto(t) => self.branch(x, *t)?,
            Terminator::SwitchInt {
                discr,
                targets,
                otherwise,
            } => self.switch(x, discr, targets, *otherwise)?,
            Terminator::Return => {
                if let Repr::Value(w, _) = self.reprs[0] {
                    self.emit(I::LocalGet(w));
                }
                self.emit(I::Return);
            }
            Terminator::Unreachable => self.emit(I::Unreachable),
            Terminator::Call {
                func,
                args,
                dest,
                target,
            } => {
                let Some(&index) = self.index.get(func) else {
                    return Err(format!(
                        "calls `{}`, which isn't compiled yet",
                        self.res.def(*func).name
                    ));
                };
                for a in args {
                    self.operand(a)?;
                }
                self.emit(I::Call(index));
                let returns = scalar(&self.body.place_ty(dest), self.res, self.layouts)?;
                if returns.is_some() {
                    self.store_to(dest, |_| Ok(()))?;
                }
                match target {
                    Some(t) => self.branch(x, *t)?,
                    None => self.emit(I::Unreachable),
                }
            }
        }
        Ok(())
    }

    /// Jumps from `from` to `to`: a `br` to an enclosing construct, or the
    /// target's code inline when only `from` leads there.
    fn branch(&mut self, from: BasicBlock, to: BasicBlock) -> Result<()> {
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
            Ok(())
        } else {
            self.do_tree(to)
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

    fn access(&self, place: &Place) -> Result<Access> {
        let repr = &self.reprs[place.local.index()];
        match place.projection.as_slice() {
            [] => Ok(match repr {
                Repr::None => Access::None,
                Repr::Value(w, _) => Access::Local(*w),
                Repr::Query { .. } => return Err("uses a query as a value".to_owned()),
            }),
            [Projection::Deref, Projection::Field { name, .. }] => {
                let Repr::Value(base, _) = repr else {
                    return Err("reads a field of something other than a struct".to_owned());
                };
                let Ty::Ref(_, inner) = self.body.local_ty(place.local) else {
                    return Err("reads a field of something other than a struct".to_owned());
                };
                let Ty::Adt(d) = inner.as_ref() else {
                    return Err("reads a field of something other than a struct".to_owned());
                };
                let layout = self
                    .layouts
                    .get(d)
                    .ok_or("reads a field of a struct without a memory layout")?;
                let field = layout
                    .fields
                    .iter()
                    .find(|f| f.name == *name)
                    .ok_or("reads an unknown field")?;
                let s =
                    primitive_scalar(&field.ty).ok_or("reads a field of an unsupported type")?;
                Ok(Access::Memory {
                    base: *base,
                    offset: field.offset,
                    s,
                })
            }
            [Projection::Field { .. }, ..] => {
                Err("reads a field of a struct value (only through references so far)".to_owned())
            }
            [Projection::Deref] => Err("dereferences a pointer".to_owned()),
            _ => Err("uses a nested field".to_owned()),
        }
    }

    /// Stores into `place` the value `value` pushes.
    fn store_to(
        &mut self,
        place: &Place,
        value: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        match self.access(place)? {
            Access::None => value(self),
            Access::Local(w) => {
                value(self)?;
                self.emit(I::LocalSet(w));
                Ok(())
            }
            Access::Memory { base, offset, s } => {
                // The value is on top of the stack already when it comes
                // from a call, so park it while pushing the pointer.
                let parked = self.new_local(s);
                value(self)?;
                self.emit(I::LocalSet(parked));
                self.emit(I::LocalGet(base));
                self.emit(I::LocalGet(parked));
                self.store(s, offset);
                Ok(())
            }
        }
    }

    fn assign(&mut self, place: &Place, rvalue: &Rvalue) -> Result<()> {
        let ty = self.body.place_ty(place);
        if scalar(&ty, self.res, self.layouts)?.is_none() && matches!(rvalue, Rvalue::Use(_)) {
            return Ok(());
        }
        match self.access(place)? {
            Access::None => Ok(()),
            Access::Local(w) => {
                self.rvalue(rvalue, &ty)?;
                self.emit(I::LocalSet(w));
                Ok(())
            }
            Access::Memory { base, offset, s } => {
                self.emit(I::LocalGet(base));
                self.rvalue(rvalue, &ty)?;
                self.store(s, offset);
                Ok(())
            }
        }
    }

    fn operand_scalar(&self, op: &Operand) -> Result<Option<Scalar>> {
        scalar(&self.body.operand_ty(op), self.res, self.layouts)
    }

    fn operand(&mut self, op: &Operand) -> Result<()> {
        match op {
            Operand::Copy(place) => match self.access(place)? {
                Access::None => {}
                Access::Local(w) => self.emit(I::LocalGet(w)),
                Access::Memory { base, offset, s } => {
                    self.emit(I::LocalGet(base));
                    self.load(s, offset);
                }
            },
            Operand::Const(c) => {
                let Some(s) = scalar(&c.ty, self.res, self.layouts)? else {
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

    fn int_const(&mut self, s: Scalar, v: u128) {
        match s {
            Scalar::I32 { .. } => self.emit(I::I32Const(v as u32 as i32)),
            Scalar::I64 { .. } => self.emit(I::I64Const(v as u64 as i64)),
            Scalar::F32 => self.emit(I::F32Const((v as f32).into())),
            Scalar::F64 => self.emit(I::F64Const((v as f64).into())),
        }
    }

    /// Pushes the rvalue's value, of type `ty`.
    fn rvalue(&mut self, rvalue: &Rvalue, ty: &Ty) -> Result<()> {
        match rvalue {
            Rvalue::Use(op) => self.operand(op),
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
                let to = scalar(to, self.res, self.layouts)?.ok_or("casts to `()`")?;
                self.operand(op)?;
                self.cast(from, to);
                Ok(())
            }
            Rvalue::Ref(_, place) => match place.projection.as_slice() {
                // A reborrow, `&mut *p`: the same pointer.
                [Projection::Deref] => match self.reprs[place.local.index()] {
                    Repr::Value(w, POINTER) => {
                        self.emit(I::LocalGet(w));
                        Ok(())
                    }
                    _ => Err("takes a reference".to_owned()),
                },
                _ => Err("takes a reference".to_owned()),
            },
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
