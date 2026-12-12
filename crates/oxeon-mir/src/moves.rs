//! Collapsing moves through temporaries, before drop elaboration.
//!
//! Lowering puts each expression's value in a temporary and then moves it
//! where it goes (`_1 = V { .. }; _2 = copy _1; drop(_1)`), as rustc's MIR
//! does before its optimizations. Each such move costs a copy of the value
//! in code generation, and each temporary that needs dropping a drop flag
//! set, cleared and checked, though the drop never runs: a plugin pays fuel
//! for all of it. [`collapse`] writes the value straight where it goes
//! instead, when nothing else could tell the difference:
//!
//! - `_a = rv; dest = copy _a` in one block, `_a` a temporary mentioned
//!   nowhere else but in drops of the whole of it: `dest = rv`;
//! - `_a = f(..) -> bb; bb: dest = copy _a ..`, `bb` reached only from
//!   there, `dest` a whole local: the call writes `dest` itself.
//!
//! The drops of `_a` drop nothing (it's moved out right after it's set,
//! with nothing that can unwind between), so they go; then a block that
//! only goes on to a block nothing else reaches takes that block's code,
//! and chains across blocks collapse in turn.

use oxeon_types::fast::HashSet;

use crate::{
    BasicBlock, Body, Context, Local, Operand, Place, Projection, Rvalue, Statement, StatementKind,
    Terminator,
};

/// The lowering pass: see the module's documentation.
pub(crate) fn collapse(_: &Context, body: &mut Body) -> Result<(), String> {
    loop {
        let mut gone: HashSet<Local> = HashSet::default();
        let counts = mentions(body);
        let borrowed = borrowed_locals(body);
        let fixed = |a: Local| a.index() > body.arg_count && Some(a) != body.env;
        // `_a = rv; dest = copy _a`.
        for b in 0..body.blocks.len() {
            let mut i = 0;
            while i + 1 < body.blocks[b].statements.len() {
                let block = &body.blocks[b];
                let (Statement::Assign(def, rv), Statement::Assign(dest, used)) =
                    (&block.statements[i], &block.statements[i + 1]);
                let a = def.local;
                let collapses = def.projection.is_empty()
                    && fixed(a)
                    && counts[a.index()] == 2
                    && block.info[i].kind == StatementKind::Temp
                    && matches!(
                        block.info[i + 1].kind,
                        StatementKind::Temp | StatementKind::Binding
                    )
                    && *used == Rvalue::Use(Operand::Copy(Place::local(a)))
                    && dest.local != a
                    && !dest.projection.contains(&Projection::Deref)
                    && !rvalue_locals(rv).contains(&dest.local)
                    && (block.info[i + 1].kind == StatementKind::Binding
                        || !borrowed.contains(&dest.local))
                    && body.locals[a.index()].ty == body.place_ty(dest);
                if !collapses {
                    i += 1;
                    continue;
                }
                let dest = dest.clone();
                let block = &mut body.blocks[b];
                let Statement::Assign(def, _) = &mut block.statements[i];
                *def = dest;
                block.info[i].kind = block.info[i + 1].kind;
                block.statements.remove(i + 1);
                block.info.remove(i + 1);
                gone.insert(a);
                // (The same statement again: a chain collapses whole.)
            }
        }
        // `_a = f(..) -> bb; bb: dest = copy _a`.
        let preds = predecessors(body);
        for b in 0..body.blocks.len() {
            let Some(dest_a) = body.blocks[b].terminator.dest() else {
                continue;
            };
            let a = dest_a.local;
            let Some(&next) = body.blocks[b].terminator.successors().first() else {
                continue;
            };
            let n = next.0 as usize;
            if !dest_a.projection.is_empty()
                || !fixed(a)
                || counts[a.index()] != 2
                || preds[n] != 1
                || n == b
                || Some(next) == body.cleanup
            {
                continue;
            }
            let Some(Statement::Assign(dest, used)) = body.blocks[n].statements.first() else {
                continue;
            };
            if *used != Rvalue::Use(Operand::Copy(Place::local(a)))
                || !matches!(
                    body.blocks[n].info[0].kind,
                    StatementKind::Temp | StatementKind::Binding
                )
                || dest.local == a
                || !dest.projection.is_empty()
                || terminator_locals(&body.blocks[b].terminator).contains(&dest.local)
                || (body.blocks[n].info[0].kind != StatementKind::Binding
                    && borrowed.contains(&dest.local))
                || body.locals[a.index()].ty != body.place_ty(dest)
            {
                continue;
            }
            let dest = dest.clone();
            body.blocks[n].statements.remove(0);
            body.blocks[n].info.remove(0);
            if let Some(d) = dest_mut(&mut body.blocks[b].terminator) {
                *d = dest;
            }
            gone.insert(a);
        }
        if gone.is_empty() {
            return Ok(());
        }
        for block in &mut body.blocks {
            if let Terminator::Drop { place, target } = &block.terminator
                && place.projection.is_empty()
                && gone.contains(&place.local)
            {
                block.terminator = Terminator::Goto(*target);
            }
        }
        merge_blocks(body);
    }
}

/// Appends to each block ending in `goto t` the code of `t` when nothing
/// else reaches `t`; `t` is left unreachable and empty.
fn merge_blocks(body: &mut Body) {
    let mut preds = predecessors(body);
    for b in 0..body.blocks.len() {
        while let Terminator::Goto(t) = body.blocks[b].terminator {
            let n = t.0 as usize;
            if n == b || preds[n] != 1 || t == BasicBlock::ENTRY || Some(t) == body.cleanup {
                break;
            }
            let span = body.blocks[b].terminator_span;
            let next = std::mem::replace(
                &mut body.blocks[n],
                crate::BlockData {
                    statements: Vec::new(),
                    info: Vec::new(),
                    terminator: Terminator::Unreachable,
                    terminator_span: span,
                },
            );
            preds[n] = 0;
            let block = &mut body.blocks[b];
            block.statements.extend(next.statements);
            block.info.extend(next.info);
            block.terminator = next.terminator;
            block.terminator_span = next.terminator_span;
        }
    }
}

/// How many blocks go to each block (a block going to another twice, a
/// `match` with arms alike, counts twice).
fn predecessors(body: &Body) -> Vec<usize> {
    let mut preds = vec![0; body.blocks.len()];
    for block in &body.blocks {
        for s in block.terminator.successors() {
            preds[s.0 as usize] += 1;
        }
    }
    if let Some(c) = body.cleanup {
        preds[c.0 as usize] += 1;
    }
    preds
}

/// Whether each local is mentioned anywhere (a local the passes left
/// unused needs no room in the frame).
pub fn used_locals(body: &Body) -> Vec<bool> {
    let mut used = vec![false; body.locals.len()];
    for block in &body.blocks {
        for Statement::Assign(place, rv) in &block.statements {
            used[place.local.index()] = true;
            for l in rvalue_locals(rv) {
                used[l.index()] = true;
            }
        }
        for l in terminator_locals(&block.terminator) {
            used[l.index()] = true;
        }
    }
    used
}

/// The locals whose address is taken anywhere (`&x`, `&x.f`): a value
/// written straight into one could be read through a reference while it's
/// being built (`x = f(&x)`, `x = S { a: r.b, .. }` with `r = &x`), so a
/// temporary's destination mustn't be one. A user's `x = ..` never
/// collapses, and a `let` needn't be checked: it starts a variable nothing
/// can borrow yet (in a loop, the last turn's loans ended with its scope),
/// and checking it costs fuel (`let mut s = ..; s.push(..)` borrows `s`).
fn borrowed_locals(body: &Body) -> HashSet<Local> {
    let mut out = HashSet::default();
    for block in &body.blocks {
        for Statement::Assign(_, rv) in &block.statements {
            if let Rvalue::Ref(_, p) = rv {
                out.insert(p.local);
            }
        }
    }
    out
}

/// How many times each local is mentioned, but for whole-local drops.
fn mentions(body: &Body) -> Vec<usize> {
    let mut counts = vec![0; body.locals.len()];
    for block in &body.blocks {
        for Statement::Assign(place, rv) in &block.statements {
            counts[place.local.index()] += 1;
            for l in place_index_locals(place).chain(rvalue_locals(rv)) {
                counts[l.index()] += 1;
            }
        }
        match &block.terminator {
            Terminator::Drop { place, .. } if place.projection.is_empty() => {}
            t => {
                for l in terminator_locals(t) {
                    counts[l.index()] += 1;
                }
            }
        }
    }
    counts
}

/// Locals a place's projections read (none: fields and derefs only).
fn place_index_locals(_: &Place) -> impl Iterator<Item = Local> {
    std::iter::empty()
}

fn operand_local(op: &Operand) -> Option<Local> {
    match op {
        Operand::Copy(p) => Some(p.local),
        Operand::Const(_) => None,
    }
}

/// The locals an rvalue reads.
fn rvalue_locals(rv: &Rvalue) -> Vec<Local> {
    match rv {
        Rvalue::Use(op) | Rvalue::Unary(_, op) | Rvalue::Cast(op, _) => {
            operand_local(op).into_iter().collect()
        }
        Rvalue::MakeDyn { value, .. } => operand_local(value).into_iter().collect(),
        Rvalue::Binary(_, a, b) => operand_local(a)
            .into_iter()
            .chain(operand_local(b))
            .collect(),
        Rvalue::Ref(_, p) | Rvalue::Discriminant(p) | Rvalue::Duplicate(p) => vec![p.local],
        Rvalue::QueryLen(q) => vec![*q],
        Rvalue::QueryItem {
            query,
            index,
            borrow,
            ..
        } => std::iter::once(*query)
            .chain(operand_local(index))
            .chain(*borrow)
            .collect(),
        Rvalue::Aggregate(_, fields) => fields
            .iter()
            .filter_map(|(_, op)| operand_local(op))
            .collect(),
        Rvalue::StrLit(_) | Rvalue::BytesLit(_) | Rvalue::FnPointer(_) => Vec::new(),
    }
}

/// The locals a terminator reads or writes.
fn terminator_locals(t: &Terminator) -> Vec<Local> {
    let mut out = Vec::new();
    match t {
        Terminator::Goto(_) | Terminator::Return | Terminator::Unreachable | Terminator::Resume => {
        }
        Terminator::SwitchInt { discr, .. } => out.extend(operand_local(discr)),
        Terminator::Drop { place, .. } => out.push(place.local),
        Terminator::CallPointer {
            func, args, dest, ..
        } => {
            out.extend(operand_local(func));
            out.extend(args.iter().filter_map(operand_local));
            out.push(dest.local);
        }
        Terminator::CallDyn { args, dest, .. }
        | Terminator::Intrinsic { args, dest, .. }
        | Terminator::CallClosure { args, dest, .. }
        | Terminator::Call { args, dest, .. }
        | Terminator::HostCall { args, dest, .. } => {
            out.extend(args.iter().filter_map(operand_local));
            out.push(dest.local);
        }
    }
    out
}

fn dest_mut(t: &mut Terminator) -> Option<&mut Place> {
    match t {
        Terminator::CallDyn { dest, .. }
        | Terminator::Intrinsic { dest, .. }
        | Terminator::CallClosure { dest, .. }
        | Terminator::CallPointer { dest, .. }
        | Terminator::Call { dest, .. }
        | Terminator::HostCall { dest, .. } => Some(dest),
        _ => None,
    }
}
