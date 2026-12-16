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
//! A struct or tuple moved out of in part (`let a = s.field;`) gets a flag
//! for each of its fields that needs dropping instead (and for each field of
//! those moved out of in part themselves): what's left of it is dropped
//! field by field, in order, as in Rust. So does a box whose value is moved
//! out (`*b`, `b.field`), with a flag for its block, which is still freed.

use oxeon_types::check::{IntTy, Ty, TypeckResults};
use oxeon_types::fast::{HashMap, HashSet};
use oxeon_types::resolve::{DefId, LangItem, Resolution};

use crate::adt::AdtTable;
use crate::{
    BasicBlock, BlockData, Body, ConstValue, Constant, Context, Local, LocalDecl, Operand, Place,
    Projection, Rvalue, Statement, StatementInfo, StatementKind, Terminator,
};

/// The library's `Drop` trait.
fn drop_trait(res: &Resolution) -> Option<DefId> {
    res.lang(LangItem::Drop)
}

/// The library's `drop_in_place`.
/// The longest array whose elements get a drop flag each when some are
/// moved out (`let [a, ..] = arr;`), so the others are dropped.
const PARTLY_MOVED_ARRAY: u64 = 64;

pub(crate) fn drop_in_place(res: &Resolution) -> Option<DefId> {
    res.lang(LangItem::DropInPlace)
}

/// `Drop::drop`, the trait's method.
pub(crate) fn drop_method(res: &Resolution) -> Option<DefId> {
    res.lang(LangItem::DropMethod)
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
        // A type with a part that isn't known (`Box<dyn FnMut()>`, which
        // lowering doesn't type yet) can't be dropped: it's left, as before.
        if !ty.is_known() {
            return false;
        }
        match ty {
            Ty::Param(_) => maybe,
            // A box frees its block, whatever it holds; a `dyn Trait` may
            // be anything.
            Ty::Box(_) | Ty::Dyn(..) => true,
            // A closure, by what it holds by value.
            Ty::Closure(id, generics) => closure_fields(self.types, *id, generics)
                .iter()
                .any(|(_, t)| self.needs(t, maybe, seen)),
            Ty::Array(t, _) => self.needs(t, maybe, seen),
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

/// The fields of a closure value (its captures, `0`, `1`, ...) as the
/// closure with this id stores them for these generic arguments: a
/// capture by reference as a reference.
pub(crate) fn closure_fields(types: &TypeckResults, id: u32, generics: &[Ty]) -> Vec<(String, Ty)> {
    let Some(info) = types.closures.get(&id) else {
        return Vec::new();
    };
    let map: HashMap<DefId, Ty> = info
        .generics
        .iter()
        .copied()
        .zip(generics.iter().cloned())
        .collect();
    info.captures
        .iter()
        .enumerate()
        .map(|(i, c)| (i.to_string(), types.normalize(&c.stored_ty().subst(&map))))
        .collect()
}

/// Whether calling the closure with this id (for these generic arguments)
/// consumes it: its body moves something out of what it captured, so it
/// owns its captures and drops what's left of them as it ends (Rust's
/// `FnOnce`). Otherwise a call only uses them, and the closure value's
/// owner drops them (`Fn`, `FnMut`).
pub fn closure_consumes(cx: &Context, id: u32, generics: &[Ty]) -> bool {
    let key = (id, generics.to_vec());
    if let Some(&known) = cx
        .consumes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return known;
    }
    // (Not while it's worked out: a closure inside it is worked out too.)
    let consumes = cx.types.closures.get(&id).is_some_and(|info| {
        let subst: HashMap<DefId, Ty> = info
            .generics
            .iter()
            .copied()
            .zip(generics.iter().cloned())
            .collect();
        crate::build_closure(cx, id, &subst).is_ok_and(|body| moves_out_of_env(cx, &body))
    });
    cx.consumes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, consumes);
    consumes
}

/// Whether calling the closure with this id (for these generic arguments)
/// moves anything that isn't `Copy` out of what it captured: Rust's
/// `FnOnce`, which can't be called twice. (A move of what doesn't need
/// dropping doesn't change who drops it: see [`closure_consumes`].)
pub fn closure_moves_out(cx: &Context, id: u32, generics: &[Ty]) -> bool {
    let key = (id, generics.to_vec());
    if let Some(&known) = cx
        .moves_out
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return known;
    }
    let moves = closure_consumes(cx, id, generics)
        || cx.types.closures.get(&id).is_some_and(|info| {
            let subst: HashMap<DefId, Ty> = info
                .generics
                .iter()
                .copied()
                .zip(generics.iter().cloned())
                .collect();
            crate::build_closure(cx, id, &subst).is_ok_and(|body| {
                env_moves(cx, &body, &|t| {
                    !crate::borrowck::is_copy(cx.res, cx.types, t)
                })
            })
        });
    cx.moves_out
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, moves);
    moves
}

/// Whether a closure's body moves something that needs dropping out of
/// its captures.
fn moves_out_of_env(cx: &Context, body: &Body) -> bool {
    let dcx = DropCx {
        res: cx.res,
        types: cx.types,
        adts: &cx.adts,
    };
    env_moves(cx, body, &|t| dcx.needs_drop(t, false))
}

/// Whether a closure's body moves a value of a type `counts` out of its
/// captures.
fn env_moves(cx: &Context, body: &Body, counts: &dyn Fn(&Ty) -> bool) -> bool {
    let Some(env) = body.env else {
        return false;
    };
    let moves = |op: &Operand| {
        matches!(op, Operand::Copy(p)
            if p.local == env
                && matches!(p.projection.first(), Some(Projection::Field { .. }))
                && owned_path(&cx.adts, &body.locals, p).is_some()
                && counts(&body.place_ty(p)))
    };
    body.blocks.iter().any(|b| {
        b.statements
            .iter()
            .flat_map(|Statement::Assign(_, rv)| rvalue_operands(rv))
            .chain(moved_operands(cx, &b.terminator))
            .any(moves)
    })
}

/// The operands a terminator moves (or reads): all it reads, but a closure
/// it calls (or `catch` calls) only if the call consumes it.
fn moved_operands<'t>(cx: &Context, t: &'t Terminator) -> Vec<&'t Operand> {
    let skip_first = match t {
        Terminator::CallClosure {
            closure, generics, ..
        } => !closure_consumes(cx, *closure, generics),
        Terminator::Intrinsic {
            kind: crate::Intrinsic::Catch(Ty::Closure(id, generics)),
            ..
        } => !closure_consumes(cx, *id, generics),
        _ => false,
    };
    terminator_operands(t)
        .into_iter()
        .skip(usize::from(skip_first))
        .collect()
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

/// The statements after one that needs a drop first, what to drop, with
/// flags (none when it's always there to drop), and whether that's a whole
/// local.
type Split = (
    Vec<(Statement, StatementInfo)>,
    Vec<(Left, Option<Local>)>,
    bool,
);

/// What a local moved out of in part has left to let go.
#[derive(Clone)]
enum Left {
    /// The value in this place, to drop.
    Value(Place),
    /// The block of the box in this place, whose value went before: what
    /// it held, and the function that frees it.
    Block(Place, Ty, DefId),
}

/// A part of a local that's moved out of in part (`p.a`, `p.b.c`, `*b`),
/// with a drop flag of its own.
struct Part {
    /// The way to it, as [`owned_path`] says it.
    path: Vec<String>,
    what: Left,
    flag: Local,
}

/// Whether `variant` is all its enum has: its fields are always there, as a
/// struct's are.
fn only_variant(adts: &AdtTable, variant: DefId) -> bool {
    adts.variants
        .get(&variant)
        .and_then(|(owner, _)| adts.enums.get(owner))
        .is_some_and(|v| v.len() == 1)
}

/// The fields (and `*` for what a box holds) that lead to `place` in its
/// local, up to the first in one variant of several. `None` if it's behind a reference:
/// the local doesn't own it.
fn owned_path(adts: &AdtTable, locals: &[LocalDecl], place: &Place) -> Option<Vec<String>> {
    let mut path = Vec::new();
    let mut ty = &locals[place.local.index()].ty;
    let mut in_variant = false;
    for p in &place.projection {
        let name = match p {
            Projection::Deref => match ty {
                Ty::Box(inner) => {
                    ty = inner;
                    "*"
                }
                _ => return None,
            },
            Projection::Field { name, ty: field } => {
                ty = field;
                name
            }
            Projection::Downcast(v) => {
                in_variant |= !only_variant(adts, *v);
                continue;
            }
        };
        if !in_variant {
            path.push(name.to_owned());
        }
    }
    Some(path)
}

/// The parts of `place` (of this type, at `path`) to let go on their own,
/// as `moves` move out of it: its fields, and those of each field moved out
/// of in part itself. `false` if it's a type that isn't split.
fn split_parts(
    cx: &Context,
    dcx: &DropCx,
    (mut place, ty): (Place, Ty),
    path: &mut Vec<String>,
    moves: &[Vec<String>],
    out: &mut Vec<(Vec<String>, Left)>,
) -> bool {
    let fields: Vec<(String, Ty)> = match &ty {
        Ty::Adt(d, args) if !has_drop_impl(dcx.res, dcx.types, *d) => {
            let fields_of = match dcx.adts.enums.get(d).map(Vec::as_slice) {
                Some([(only, _)]) => {
                    place.projection.push(Projection::Downcast(*only));
                    *only
                }
                _ => *d,
            };
            dcx.adts.fields_in(fields_of, args).unwrap_or_default()
        }
        Ty::Tuple(ts) => ts
            .iter()
            .enumerate()
            .map(|(i, t)| (i.to_string(), t.clone()))
            .collect(),
        Ty::Closure(id, generics) => closure_fields(dcx.types, *id, generics),
        // An array, by its elements (a flag each: only for a short one;
        // what a long one has left isn't dropped).
        Ty::Array(t, n) if *n <= PARTLY_MOVED_ARRAY => {
            (0..*n).map(|i| (i.to_string(), (**t).clone())).collect()
        }
        Ty::Box(held) => vec![("*".to_owned(), (**held).clone())],
        _ => return false,
    };
    for (name, ty) in fields {
        if !dcx.needs_drop(&ty, false) {
            continue;
        }
        let mut part = place.clone();
        part.projection.push(match name.as_str() {
            "*" => Projection::Deref,
            _ => Projection::Field {
                name: name.clone(),
                ty: ty.clone(),
            },
        });
        path.push(name);
        let in_part = moves
            .iter()
            .any(|m| m.len() > path.len() && m.starts_with(path));
        if !(in_part && split_parts(cx, dcx, (part.clone(), ty), path, moves, out)) {
            out.push((path.clone(), Left::Value(part)));
        }
        path.pop();
    }
    if let Ty::Box(held) = ty
        && let Some(free) = cx.res.lang(LangItem::BoxFree)
    {
        out.push((path.clone(), Left::Block(place, *held, free)));
    }
    true
}

/// Turns a function's [`Terminator::Drop`]s into drop flags and calls of
/// `drop_in_place`. Its types must all be known (an instance, not generic
/// code).
pub fn elaborate(cx: &Context, body: &mut Body) -> Result<(), String> {
    let dcx = DropCx {
        res: cx.res,
        types: cx.types,
        adts: &cx.adts,
    };
    // A closure that doesn't consume itself leaves its captures to the
    // closure value's owner.
    if let Some(env) = body.env
        && !body.owns_env
        && !moves_out_of_env(cx, body)
    {
        for b in &mut body.blocks {
            if let Terminator::Drop { place, target } = &b.terminator
                && place.local == env
            {
                b.terminator = Terminator::Goto(*target);
            }
        }
    }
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
    // `*r = x` (and `v[i] = x`), written by the user: the old value is
    // always there, and dropped first. So is a closure's capture's
    // (`captured.f = x` in its body, the environment a parameter without
    // a drop flag): one moved out of has a flag, and goes the flagged way.
    let through_ref = |body: &Body, place: &Place, sinfo: &StatementInfo| {
        sinfo.kind == StatementKind::User
            && (place.projection.contains(&Projection::Deref)
                || (Some(place.local) == body.env && !place.projection.is_empty()))
            && dcx.needs_drop(&body.place_ty(place), false)
    };
    let assigns_through_ref = body.blocks.iter().any(|b| {
        b.statements
            .iter()
            .zip(&b.info)
            .any(|(Statement::Assign(p, _), i)| through_ref(body, p, i))
    });
    if flags.is_empty() && !assigns_through_ref {
        return Ok(());
    }
    let drop_in_place = drop_in_place(cx.res).ok_or("needs `drop_in_place`, which is missing")?;
    // A local moved out of (in whole or in part): its flag is cleared.
    let moved = |body: &Body, op: &Operand| -> Option<Local> {
        let Operand::Copy(place) = op else {
            return None;
        };
        flags.get(&place.local)?;
        owned_path(&cx.adts, &body.locals, place)?;
        dcx.needs_drop(&body.place_ty(place), false)
            .then_some(place.local)
    };
    // Locals moved out of in part: a flag for each part that needs dropping.
    let mut parts: HashMap<Local, Vec<Part>> = HashMap::default();
    let mut partial: HashMap<Local, Vec<Vec<String>>> = HashMap::default();
    for block in &body.blocks {
        let ops = block
            .statements
            .iter()
            .flat_map(|Statement::Assign(_, rv)| rvalue_operands(rv))
            .chain(moved_operands(cx, &block.terminator));
        for op in ops {
            if let Some(local) = moved(body, op)
                && let Operand::Copy(place) = op
                && let Some(path) = owned_path(&cx.adts, &body.locals, place)
                && !path.is_empty()
            {
                partial.entry(local).or_default().push(path);
            }
        }
    }
    let mut partial: Vec<(Local, Vec<Vec<String>>)> = partial.into_iter().collect();
    partial.sort();
    for (local, moves) in partial {
        let mut places = Vec::new();
        let whole = (Place::local(local), body.local_ty(local).clone());
        if !split_parts(cx, &dcx, whole, &mut Vec::new(), &moves, &mut places) {
            continue;
        }
        let list = places
            .into_iter()
            .map(|(path, what)| {
                body.locals.push(LocalDecl {
                    ty: Ty::Bool,
                    name: None,
                    mutable: true,
                    span: None,
                });
                Part {
                    path,
                    what,
                    flag: Local(body.locals.len() as u32 - 1),
                }
            })
            .collect();
        parts.insert(local, list);
    }
    // The parts of a split local `place` is in, or that are in it. (A box's
    // block isn't in what it holds.)
    let parts_at = |body: &Body, place: &Place| -> Vec<&Part> {
        let Some(path) = owned_path(&cx.adts, &body.locals, place) else {
            return Vec::new();
        };
        parts
            .get(&place.local)
            .into_iter()
            .flatten()
            .filter(|p| {
                p.path.iter().zip(&path).all(|(a, b)| a == b)
                    && (matches!(p.what, Left::Value(_)) || p.path.len() >= path.len())
            })
            .collect()
    };
    // The flags a move of `op` clears: those of the parts it takes, and the
    // whole local's if it takes that.
    let clears = |body: &Body, op: &Operand, local: Local| -> Vec<Local> {
        let Operand::Copy(place) = op else {
            return Vec::new();
        };
        if !parts.contains_key(&local) {
            return vec![flags[&local]];
        }
        let whole = owned_path(&cx.adts, &body.locals, place)
            .is_none_or(|p| p.is_empty())
            .then(|| flags[&local]);
        whole
            .into_iter()
            .chain(parts_at(body, place).into_iter().map(|p| p.flag))
            .collect()
    };
    // The flags assigning the whole local sets.
    let sets = |local: Local| -> Vec<Local> {
        std::iter::once(flags[&local])
            .chain(parts.get(&local).into_iter().flatten().map(|p| p.flag))
            .collect()
    };
    // What a write to a split local, or a place in one (`s.f`), replaces:
    // the parts in it, or the place itself where it's in one, each with its
    // flag.
    let replaced = |body: &Body, place: &Place| -> Vec<(Left, Option<Local>)> {
        let path = owned_path(&cx.adts, &body.locals, place).unwrap_or_default();
        parts_at(body, place)
            .into_iter()
            .map(|p| {
                let what = match p.path.len() >= path.len() {
                    true => p.what.clone(),
                    false => Left::Value(place.clone()),
                };
                (what, Some(p.flag))
            })
            .collect()
    };
    let span0 = body.blocks[0].terminator_span;
    // Where a panic unwinding through the function goes: a drop of each
    // flagged local, the last declared first, then on unwinding. Elaborated
    // below like any other drop.
    let mut unwinding: Vec<Local> = flags.keys().copied().collect();
    unwinding.sort();
    if !unwinding.is_empty() {
        body.blocks.push(BlockData {
            statements: Vec::new(),
            info: Vec::new(),
            terminator: Terminator::Resume,
            terminator_span: span0,
        });
        let mut then = BasicBlock(body.blocks.len() as u32 - 1);
        // (Built from its end: the first declared drops last.)
        for local in unwinding {
            body.blocks.push(BlockData {
                statements: Vec::new(),
                info: Vec::new(),
                terminator: Terminator::Drop {
                    place: Place::local(local),
                    target: then,
                },
                terminator_span: span0,
            });
            then = BasicBlock(body.blocks.len() as u32 - 1);
        }
        body.cleanup = Some(then);
    }
    // Flags start clear, but parameters', which hold their arguments.
    let mut start: Vec<Statement> = Vec::new();
    let mut start_info = Vec::new();
    let mut ordered: Vec<(&Local, &Local)> = flags.iter().collect();
    ordered.sort_by_key(|(l, _)| l.0);
    for (local, _) in ordered {
        let is_param = local.0 >= 1 && local.0 as usize <= body.arg_count;
        for flag in sets(*local) {
            start.push(set_flag(flag, is_param));
            start_info.push(info(span0));
        }
    }
    // A drop of `place` when `flag` (its local's) is set (or always, with
    // none), then on to `then`: the blocks it takes, added to the body.
    // With `clear`, the flag is cleared: what's dropped is gone, for the
    // cleanup too (a whole local, or a field of what's left of one).
    // Dropping a field's old value (`s.f = x`) keeps it.
    let add_drop = |body: &mut Body,
                    what: Left,
                    flag: Option<Local>,
                    then: BasicBlock,
                    span: oxeon_diagnostics::Span,
                    clear: bool|
     -> Terminator {
        // `drop_in_place(&mut place)`, or for a box emptied before,
        // `__box_free(address)`.
        // (`Err`: through the method table of the `dyn` in the box.)
        let (func, ty, arg_ty, arg) = match what {
            Left::Value(place) => {
                let ty = body.place_ty(&place);
                let arg_ty = Ty::Ref(true, Box::new(ty.clone()));
                (Ok(drop_in_place), ty, arg_ty, Rvalue::Ref(true, place))
            }
            // A `Box<dyn FnOnce()>` that was called: its method table knows
            // the block's size.
            Left::Block(mut place, held @ Ty::Dyn(trait_def, ..), _) => {
                place.projection.push(Projection::Deref);
                let arg_ty = Ty::Ref(true, Box::new(held.clone()));
                (Err(trait_def), held, arg_ty, Rvalue::Ref(true, place))
            }
            Left::Block(place, held, free) => {
                let usize_ty = Ty::Int(IntTy::Usize);
                let addr = Rvalue::Cast(Operand::Copy(place), usize_ty.clone());
                (Ok(free), held, usize_ty, addr)
            }
        };
        body.locals.push(LocalDecl {
            ty: arg_ty,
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
        if clear && let Some(flag) = flag {
            statements.push(set_flag(flag, false));
        }
        statements.push(Statement::Assign(Place::local(r), arg));
        let infos = statements.iter().map(|_| info(span)).collect();
        let args = vec![Operand::Copy(Place::local(r))];
        let dest = Place::local(unit);
        body.blocks.push(BlockData {
            statements,
            info: infos,
            terminator: match func {
                Ok(func) => Terminator::Call {
                    func,
                    type_args: vec![ty],
                    args,
                    dest,
                    target: Some(then),
                },
                Err(trait_def) => Terminator::CallDyn {
                    trait_def,
                    method: crate::DYN_FREE,
                    args,
                    dest,
                    target: then,
                },
            },
            terminator_span: span,
        });
        let dropping = BasicBlock(body.blocks.len() as u32 - 1);
        match flag {
            Some(flag) => Terminator::SwitchInt {
                discr: Operand::Copy(Place::local(flag)),
                targets: vec![(0, then)],
                otherwise: dropping,
            },
            None => Terminator::Goto(dropping),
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
                    for flag in clears(body, op, local) {
                        out.push(set_flag(flag, false));
                        out_info.push(info(sinfo.span));
                    }
                }
            }
            // (A split local's parts have their own flags.)
            let parts = replaced(body, place);
            let whole_flag = flags.get(&place.local).copied();
            let drops = match whole_flag {
                _ if !parts.is_empty() => parts.clone(),
                Some(flag) if !place.projection.contains(&Projection::Deref) => {
                    vec![(Left::Value(place.clone()), Some(flag))]
                }
                _ => Vec::new(),
            };
            // `x = y` and `s.f = y`, written by the user: the old value is
            // dropped first.
            if !drops.is_empty()
                && sinfo.kind == StatementKind::User
                && dcx.needs_drop(&body.place_ty(place), false)
            {
                let mut tail: Vec<(Statement, StatementInfo)> = vec![(stmt.clone(), sinfo)];
                tail.extend(rest.by_ref());
                split = Some((tail, drops, place.projection.is_empty()));
                break;
            }
            if through_ref(body, place, &sinfo) {
                let mut tail: Vec<(Statement, StatementInfo)> = vec![(stmt.clone(), sinfo)];
                tail.extend(rest.by_ref());
                split = Some((tail, vec![(Left::Value(place.clone()), None)], false));
                break;
            }
            let whole = place.projection.is_empty();
            out.push(stmt.clone());
            out_info.push(sinfo);
            let set: Vec<Local> = if whole && whole_flag.is_some() {
                sets(place.local)
            } else {
                parts.into_iter().filter_map(|(_, f)| f).collect()
            };
            for flag in set {
                out.push(set_flag(flag, true));
                out_info.push(info(sinfo.span));
            }
        }
        if let Some((tail, drops, whole)) = split {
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
            terminator = Terminator::Goto(cont);
            for (what, flag) in drops.into_iter().rev() {
                let then = match terminator {
                    Terminator::Goto(then) => then,
                    t => {
                        body.blocks.push(BlockData {
                            statements: Vec::new(),
                            info: Vec::new(),
                            terminator: t,
                            terminator_span: span,
                        });
                        BasicBlock(body.blocks.len() as u32 - 1)
                    }
                };
                terminator = add_drop(body, what, flag, then, span, whole);
            }
            body.blocks[i] = BlockData {
                statements: out,
                info: out_info,
                terminator,
                terminator_span,
            };
            i += 1;
            continue;
        }
        for op in moved_operands(cx, &terminator) {
            if let Some(local) = moved(body, op) {
                for flag in clears(body, op, local) {
                    out.push(set_flag(flag, false));
                    out_info.push(info(terminator_span));
                }
            }
        }
        // A call that writes a whole flagged local: set its flag where it
        // goes next.
        if let Some((dest, target)) = terminator_dest(&mut terminator)
            && dest.projection.is_empty()
            && flags.contains_key(&dest.local)
        {
            let statements: Vec<Statement> = sets(dest.local)
                .into_iter()
                .map(|f| set_flag(f, true))
                .collect();
            let infos = statements.iter().map(|_| info(terminator_span)).collect();
            body.blocks.push(BlockData {
                statements,
                info: infos,
                terminator: Terminator::Goto(*target),
                terminator_span,
            });
            *target = BasicBlock(body.blocks.len() as u32 - 1);
        }
        if let Terminator::Drop { place, target } = &terminator {
            let (place, target) = (place.clone(), *target);
            terminator = match (parts.get(&place.local), flags.get(&place.local)) {
                // What's left of a value moved out of in part: each part
                // still there, in order.
                (Some(list), _) if place.projection.is_empty() => {
                    let mut then = target;
                    for part in list.iter().rev() {
                        let (what, flag) = (part.what.clone(), Some(part.flag));
                        let t = add_drop(body, what, flag, then, terminator_span, true);
                        body.blocks.push(BlockData {
                            statements: Vec::new(),
                            info: Vec::new(),
                            terminator: t,
                            terminator_span,
                        });
                        then = BasicBlock(body.blocks.len() as u32 - 1);
                    }
                    Terminator::Goto(then)
                }
                (_, Some(&flag)) => {
                    let whole = place.projection.is_empty();
                    let what = Left::Value(place);
                    add_drop(body, what, Some(flag), target, terminator_span, whole)
                }
                (_, None) => Terminator::Goto(target),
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
