//! Drops: which types need one, and drop elaboration.
//!
//! Lowering puts a [`Terminator::Drop`] wherever a value goes out of scope
//! (block ends, `break`, `return`, ...), as rustc's MIR does. Before code
//! generation, [`elaborate`] turns them into code, for a function whose
//! types are all known:
//!
//! - each local that's dropped somewhere gets a drop flag, a `bool` that
//!   says whether it holds a value now: set where it's assigned, cleared
//!   where it's moved from;
//! - each `Drop` checks the flag, and if it's set calls
//!   `drop_in_place::<T>(&mut place)` (whose body is made for `T`:
//!   [`crate::build`]'s `__drop_glue`);
//! - assigning a whole local, or a field the user writes to, drops the old
//!   value first, as in Rust.
//!
//! A value moved out of in part (`let a = s.field;`) counts as moved: the
//! rest of it isn't dropped.

use oxeon_types::check::{Ty, TypeckResults};
use oxeon_types::fast::{HashMap, HashSet};
use oxeon_types::resolve::{DefId, DefKind, Resolution};

use crate::adt::AdtTable;
use crate::{
    BasicBlock, BlockData, Body, ConstValue, Constant, Context, Local, LocalDecl, Operand, Place,
    Projection, Rvalue, Statement, StatementInfo, StatementKind, Terminator,
};

/// The prelude's `Drop` trait.
fn drop_trait(res: &Resolution) -> Option<DefId> {
    res.defs
        .iter()
        .rposition(|d| d.kind == DefKind::Trait && d.parent.is_none() && d.name == "Drop")
        .map(|i| DefId(i as u32))
}

/// The prelude's `drop_in_place`.
pub(crate) fn drop_in_place(res: &Resolution) -> Option<DefId> {
    res.defs
        .iter()
        .rposition(|d| {
            d.kind == DefKind::Function && d.parent.is_none() && d.name == "drop_in_place"
        })
        .map(|i| DefId(i as u32))
}

/// `Drop::drop`, the trait's method.
pub(crate) fn drop_method(res: &Resolution) -> Option<DefId> {
    let tr = drop_trait(res)?;
    res.defs
        .iter()
        .position(|d| d.parent == Some(tr) && d.name == "drop")
        .map(|i| DefId(i as u32))
}

/// Whether the type has an `impl Drop`.
pub(crate) fn has_drop_impl(res: &Resolution, types: &TypeckResults, def: DefId) -> bool {
    let Some(tr) = drop_trait(res) else {
        return false;
    };
    types
        .trait_impls
        .iter()
        .any(|i| i.trait_ == tr && matches!(&i.self_ty, Ty::Adt(d, _) if *d == def))
}

/// What deciding whether a type needs drop looks at.
pub(crate) struct DropCx<'a> {
    pub res: &'a Resolution,
    pub types: &'a TypeckResults,
    pub adts: &'a AdtTable,
}

impl DropCx<'_> {
    /// Whether dropping a value of the type does anything: it, or something
    /// it holds, has an `impl Drop`. With `maybe`, a generic parameter
    /// might (for code lowered before its type arguments are known).
    pub fn needs_drop(&self, ty: &Ty, maybe: bool) -> bool {
        self.needs(ty, maybe, &mut HashSet::default())
    }

    fn needs(&self, ty: &Ty, maybe: bool, seen: &mut HashSet<Ty>) -> bool {
        match ty {
            Ty::Param(_) => maybe,
            Ty::Box(t) | Ty::Array(t, _) => self.needs(t, maybe, seen),
            Ty::Tuple(ts) => ts.iter().any(|t| self.needs(t, maybe, seen)),
            Ty::Adt(d, args) => {
                if has_drop_impl(self.res, self.types, *d) {
                    return true;
                }
                // A type that holds itself (through a `Box`) adds nothing new
                // the second time.
                if !seen.insert(ty.clone()) {
                    return false;
                }
                let fields: Vec<Ty> = if let Some(variants) = self.adts.enums.get(d) {
                    variants
                        .iter()
                        .flat_map(|(v, _)| self.adts.fields_in(*v, args).unwrap_or_default())
                        .map(|(_, t)| t)
                        .collect()
                } else {
                    self.adts
                        .fields_in(*d, args)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(_, t)| t)
                        .collect()
                };
                fields.iter().any(|t| self.needs(t, maybe, seen))
            }
            _ => false,
        }
    }
}

fn bool_const(v: bool) -> Operand {
    Operand::Const(Constant {
        ty: Ty::Bool,
        value: ConstValue::Int(u128::from(v)),
    })
}

fn set_flag(flag: Local, v: bool) -> Statement {
    Statement::Assign(Place::local(flag), Rvalue::Use(bool_const(v)))
}

fn info(span: oxeon_diagnostics::Span) -> StatementInfo {
    StatementInfo {
        span,
        kind: StatementKind::Temp,
    }
}

/// The operands an rvalue reads.
fn rvalue_operands(rv: &Rvalue) -> Vec<&Operand> {
    match rv {
        Rvalue::Use(o) | Rvalue::Unary(_, o) | Rvalue::Cast(o, _) => vec![o],
        Rvalue::Binary(_, a, b) => vec![a, b],
        Rvalue::Aggregate(_, fields) => fields.iter().map(|(_, o)| o).collect(),
        Rvalue::MakeDyn { value, .. } => vec![value],
        _ => Vec::new(),
    }
}

/// The operands a terminator reads.
fn terminator_operands(t: &Terminator) -> Vec<&Operand> {
    match t {
        Terminator::Call { args, .. }
        | Terminator::HostCall { args, .. }
        | Terminator::Intrinsic { args, .. }
        | Terminator::CallClosure { args, .. }
        | Terminator::CallDyn { args, .. } => args.iter().collect(),
        Terminator::CallPointer { func, args, .. } => std::iter::once(func).chain(args).collect(),
        Terminator::SwitchInt { discr, .. } => vec![discr],
        _ => Vec::new(),
    }
}

/// Where a terminator writes its result, and where it goes next.
fn terminator_dest(t: &mut Terminator) -> Option<(&Place, &mut BasicBlock)> {
    match t {
        Terminator::Call {
            dest,
            target: Some(target),
            ..
        }
        | Terminator::HostCall { dest, target, .. }
        | Terminator::Intrinsic { dest, target, .. }
        | Terminator::CallClosure { dest, target, .. }
        | Terminator::CallPointer { dest, target, .. }
        | Terminator::CallDyn { dest, target, .. } => Some((dest, target)),
        _ => None,
    }
}

/// The statements after one that needs a drop first, the place to drop,
/// and its flag.
type Split = (Vec<(Statement, StatementInfo)>, Place, Local);

/// Turns a function's [`Terminator::Drop`]s into drop flags and calls of
/// `drop_in_place`. Its types must all be known (an instance, not generic
/// code).
pub fn elaborate(cx: &Context, body: &mut Body) -> Result<(), String> {
    let dcx = DropCx {
        res: cx.res,
        types: cx.types,
        adts: &cx.adts,
    };
    // The locals some `Drop` drops, whose type needs it: each gets a flag.
    let mut flags: HashMap<Local, Local> = HashMap::default();
    for i in 0..body.blocks.len() {
        if let Terminator::Drop { place, target } = &body.blocks[i].terminator {
            let ty = body.place_ty(place);
            if dcx.needs_drop(&ty, false) {
                let next = Local(body.locals.len() as u32);
                if let std::collections::hash_map::Entry::Vacant(slot) = flags.entry(place.local) {
                    body.locals.push(LocalDecl {
                        ty: Ty::Bool,
                        name: None,
                        mutable: true,
                        span: None,
                    });
                    slot.insert(next);
                }
            } else {
                body.blocks[i].terminator = Terminator::Goto(*target);
            }
        }
    }
    if flags.is_empty() {
        return Ok(());
    }
    let drop_in_place = drop_in_place(cx.res).ok_or("needs `drop_in_place`, which is missing")?;
    // A local moved out of (in whole or in part): its flag is cleared.
    let moved = |body: &Body, op: &Operand| -> Option<Local> {
        let Operand::Copy(place) = op else {
            return None;
        };
        flags.get(&place.local)?;
        if place.projection.contains(&Projection::Deref) {
            return None;
        }
        dcx.needs_drop(&body.place_ty(place), false)
            .then_some(place.local)
    };
    let span0 = body.blocks[0].terminator_span;
    // Flags start clear, but parameters', which hold their arguments.
    let mut start: Vec<Statement> = Vec::new();
    let mut start_info = Vec::new();
    let mut ordered: Vec<(&Local, &Local)> = flags.iter().collect();
    ordered.sort_by_key(|(l, _)| l.0);
    for (local, flag) in ordered {
        let is_param = local.0 >= 1 && local.0 as usize <= body.arg_count;
        start.push(set_flag(*flag, is_param));
        start_info.push(info(span0));
    }
    // A drop of `place` when `flag` (its local's) is set, then on to
    // `then`: the blocks it takes, added to the body. Dropping the whole
    // local clears the flag; dropping a field's old value doesn't.
    let add_drop = |body: &mut Body,
                    place: Place,
                    flag: Local,
                    then: BasicBlock,
                    span: oxeon_diagnostics::Span|
     -> Terminator {
        let whole = place.projection.is_empty();
        let ty = body.place_ty(&place);
        body.locals.push(LocalDecl {
            ty: Ty::Ref(true, Box::new(ty.clone())),
            name: None,
            mutable: true,
            span: None,
        });
        let r = Local(body.locals.len() as u32 - 1);
        body.locals.push(LocalDecl {
            ty: Ty::Unit,
            name: None,
            mutable: true,
            span: None,
        });
        let unit = Local(body.locals.len() as u32 - 1);
        let mut statements = Vec::new();
        if whole {
            statements.push(set_flag(flag, false));
        }
        statements.push(Statement::Assign(Place::local(r), Rvalue::Ref(true, place)));
        let infos = statements.iter().map(|_| info(span)).collect();
        body.blocks.push(BlockData {
            statements,
            info: infos,
            terminator: Terminator::Call {
                func: drop_in_place,
                type_args: vec![ty],
                args: vec![Operand::Copy(Place::local(r))],
                dest: Place::local(unit),
                target: Some(then),
            },
            terminator_span: span,
        });
        let dropping = BasicBlock(body.blocks.len() as u32 - 1);
        Terminator::SwitchInt {
            discr: Operand::Copy(Place::local(flag)),
            targets: vec![(0, then)],
            otherwise: dropping,
        }
    };
    let mut i = 0;
    while i < body.blocks.len() {
        let block = std::mem::replace(
            &mut body.blocks[i],
            BlockData {
                statements: Vec::new(),
                info: Vec::new(),
                terminator: Terminator::Unreachable,
                terminator_span: span0,
            },
        );
        let BlockData {
            statements,
            info: infos,
            mut terminator,
            terminator_span,
        } = block;
        let mut out: Vec<Statement> = Vec::new();
        let mut out_info: Vec<StatementInfo> = Vec::new();
        if i == 0 {
            out.append(&mut start);
            out_info.append(&mut start_info);
        }
        let mut rest = statements.into_iter().zip(infos).peekable();
        // Set when a statement before the end needs a drop first: the
        // statements after it go on in a new block.
        let mut split: Option<Split> = None;
        while let Some((stmt, sinfo)) = rest.next() {
            let Statement::Assign(place, rv) = &stmt;
            for op in rvalue_operands(rv) {
                if let Some(local) = moved(body, op) {
                    out.push(set_flag(flags[&local], false));
                    out_info.push(info(sinfo.span));
                }
            }
            let flagged = flags.get(&place.local).copied();
            // `x = y` and `s.f = y`, written by the user: the old value is
            // dropped first.
            if let Some(flag) = flagged
                && sinfo.kind == StatementKind::User
                && !place.projection.contains(&Projection::Deref)
                && dcx.needs_drop(&body.place_ty(place), false)
            {
                let mut tail: Vec<(Statement, StatementInfo)> = vec![(stmt.clone(), sinfo)];
                tail.extend(rest.by_ref());
                split = Some((tail, place.clone(), flag));
                break;
            }
            let whole = place.projection.is_empty();
            out.push(stmt.clone());
            out_info.push(sinfo);
            if let Some(flag) = flagged
                && whole
            {
                out.push(set_flag(flag, true));
                out_info.push(info(sinfo.span));
            }
        }
        if let Some((tail, place, flag)) = split {
            // The block ends with the drop; the rest goes on in a new one,
            // whose first statement (the assignment) is then handled as if
            // it weren't the user's.
            // (Processed in its turn: an assignment to the whole local sets
            // its flag again then.)
            let (stmts, mut infos): (Vec<Statement>, Vec<StatementInfo>) = tail.into_iter().unzip();
            infos[0].kind = StatementKind::Temp;
            body.blocks.push(BlockData {
                statements: stmts,
                info: infos,
                terminator,
                terminator_span,
            });
            let cont = BasicBlock(body.blocks.len() as u32 - 1);
            let span = out_info.last().map_or(terminator_span, |s| s.span);
            terminator = add_drop(body, place, flag, cont, span);
            body.blocks[i] = BlockData {
                statements: out,
                info: out_info,
                terminator,
                terminator_span,
            };
            i += 1;
            continue;
        }
        for op in terminator_operands(&terminator) {
            if let Some(local) = moved(body, op) {
                out.push(set_flag(flags[&local], false));
                out_info.push(info(terminator_span));
            }
        }
        // A call that writes a whole flagged local: set its flag where it
        // goes next.
        if let Some((dest, target)) = terminator_dest(&mut terminator)
            && dest.projection.is_empty()
            && let Some(&flag) = flags.get(&dest.local)
        {
            body.blocks.push(BlockData {
                statements: vec![set_flag(flag, true)],
                info: vec![info(terminator_span)],
                terminator: Terminator::Goto(*target),
                terminator_span,
            });
            *target = BasicBlock(body.blocks.len() as u32 - 1);
        }
        if let Terminator::Drop { place, target } = &terminator {
            let (place, target) = (place.clone(), *target);
            terminator = match flags.get(&place.local) {
                Some(&flag) => add_drop(body, place, flag, target, terminator_span),
                None => Terminator::Goto(target),
            };
        }
        body.blocks[i] = BlockData {
            statements: out,
            info: out_info,
            terminator,
            terminator_span,
        };
        i += 1;
    }
    Ok(())
}
