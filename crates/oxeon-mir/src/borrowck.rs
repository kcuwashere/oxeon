//! The borrow checker: Rust's ownership rules, checked on the MIR.
//!
//! - **Mutability:** assigning to a variable, or borrowing it `&mut`, needs
//!   it to be declared `mut`; nothing is changed through a `&` reference.
//! - **Moves:** a value that isn't `Copy` can't be used after it's moved,
//!   on any path, until it's assigned again. Parts of a value (fields,
//!   variant payloads) move separately. Nothing moves out of a reference.
//! - **Borrows** (non-lexical lifetimes): a loan (`&x`, `&mut x`) lasts as
//!   long as some reference holding it may still be used. While it does,
//!   `x` can't be changed, moved or borrowed `&mut`, and after `&mut x` it
//!   can't be used at all except through the loan. A method call's implicit
//!   `&mut` receiver only starts conflicting with reads at the call (Rust's
//!   two-phase borrows).
//! - **Dangling references:** a reference to a local can't be returned.
//!
//! Where a loan goes is tracked through copies of references, values that
//! contain them, and calls (a call's result may hold any of its arguments'
//! loans, as with Rust's lifetime elision). A borrow of a place behind a
//! `&mut` (`&mut self.v`, `&mut *r`, `r` passed to a call) is a loan of that
//! place too, checked against other uses of it while what holds it may be
//! used (`behind.rs`). Behind a `&`, nothing can change: no loan is needed.

mod behind;
mod env_stores;
mod holding;
mod types;

pub use env_stores::closure_stores;

/// What a closure (by id and generic arguments) may store through one of
/// its captures from another, by field: `(into, from)`.
pub type EnvStores<'a> = dyn Fn(u32, &[Ty]) -> Vec<(String, String)> + 'a;

use oxeon_types::fast::{HashMap, HashSet};

use oxeon_diagnostics::{Diagnostic, Span};
use oxeon_types::{Resolution, Ty, TypeckResults};

use crate::{
    BasicBlock, Body, Local, Operand, Place, Projection, Rvalue, Statement, StatementKind,
    Terminator,
};

/// Checks a body; returns the errors. `consumes` says whether calling a
/// closure (by its id and generic arguments) consumes it.
pub fn check(
    body: &Body,
    res: &Resolution,
    types: &TypeckResults,
    adts: &crate::adt::AdtTable,
    consumes: &dyn Fn(u32, &[Ty]) -> bool,
    env_stores: &EnvStores<'_>,
) -> Vec<Diagnostic> {
    let cx = Checker {
        body,
        res,
        types,
        adts,
        consumes,
        env_stores,
        errors: Vec::new(),
        reported: HashSet::default(),
    };
    cx.run()
}

/// Whether values of `ty` are copied rather than moved, for the borrow
/// checker.
pub(crate) fn is_copy(res: &Resolution, types: &TypeckResults, ty: &Ty) -> bool {
    match ty {
        Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
        Ty::FnDef(..) | Ty::FnPtr(..) | Ty::Str | Ty::Query(..) | Ty::Unknown | Ty::Infer(_) => {
            true
        }
        // `&mut T` isn't `Copy` in Rust, but passing one reborrows it
        // implicitly; treating it as `Copy` gives the same answers here.
        Ty::Ref(..) => true,
        Ty::Tuple(ts) => ts.iter().all(|t| is_copy(res, types, t)),
        Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => is_copy(res, types, t),
        Ty::Adt(d, args) => {
            res.copy_types.contains(d)
                && (res.copy_whatever_args(*d) || args.iter().all(|t| is_copy(res, types, t)))
        }
        Ty::Closure(id, args) => types.closures.get(id).is_none_or(|c| {
            let map = c
                .generics
                .iter()
                .copied()
                .zip(args.iter().cloned())
                .collect();
            // A query that writes, held by value (a system's own, moved
            // in), isn't `Copy`: two copies would both write its rows.
            // Bevy's read-only `Query` is.
            c.captures.iter().all(|cap| {
                let ty = cap.stored_ty().subst(&map);
                !ty.query_moves() && is_copy(res, types, &ty)
            })
        }),
        // A box owns its value: moved, like Rust's.
        Ty::Param(p) => types.copy_params.contains(p),
        Ty::Dyn(..) | Ty::Box(_) => false,
        // `I::Item` in generic code: moved, unless it's known.
        Ty::Assoc(..) => match types.normalize(ty) {
            Ty::Assoc(..) => false,
            t => is_copy(res, types, &t),
        },
    }
}

/// How a statement touches a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessKind {
    Read,
    Move,
    Write,
    Borrow { mutable: bool, two_phase: bool },
}

#[derive(Debug, Clone)]
struct Access {
    place: Place,
    kind: AccessKind,
    span: Span,
    /// Checked for mutability: an assignment the user wrote, or a `&mut`
    /// but the one lowering takes to fill a variable in place (`let a =
    /// [0; N]`, which needn't be `mut`).
    user: bool,
}

/// A position: a block and a statement index (the terminator is at
/// `statements.len()`).
type Loc = (usize, usize);

struct Loan {
    place: Place,
    mutable: bool,
    two_phase: bool,
    span: Span,
    at: Loc,
    /// The local the reference is stored in.
    dest: Local,
}

struct Checker<'a> {
    body: &'a Body,
    res: &'a Resolution,
    types: &'a TypeckResults,
    adts: &'a crate::adt::AdtTable,
    /// Whether calling a closure consumes it (Rust's `FnOnce`): its body
    /// moves out of what it captured.
    consumes: &'a dyn Fn(u32, &[Ty]) -> bool,
    /// What a closure's body may store through one capture from another
    /// ([`closure_stores`]).
    env_stores: &'a EnvStores<'a>,
    errors: Vec<Diagnostic>,
    /// (message, span) already reported, so loops don't repeat errors.
    reported: HashSet<(String, u32)>,
}

impl Checker<'_> {
    fn run(mut self) -> Vec<Diagnostic> {
        let reachable = self.reachable();
        let accesses = self.all_accesses(&reachable);
        self.check_mutability(&reachable, &accesses);
        self.check_drop_moves(&accesses);
        self.check_initialized(&reachable, &accesses);
        self.check_moves(&reachable, &accesses);
        let mut live = None;
        self.check_borrows(&reachable, &accesses, &mut live);
        self.check_closure_escapes();
        self.check_behind_mut(&reachable, &accesses, &mut live);
        self.check_lifetimes(&reachable);
        self.check_observers(&reachable);
        self.errors
    }

    fn error(&mut self, diagnostic: Diagnostic) {
        if self
            .reported
            .insert((diagnostic.message.clone(), diagnostic.span.start))
        {
            self.errors.push(diagnostic);
        }
    }

    // ---- Facts -----------------------------------------------------------------

    fn reachable(&self) -> Vec<bool> {
        let mut seen = vec![false; self.body.blocks.len()];
        let mut stack = vec![BasicBlock::ENTRY];
        while let Some(b) = stack.pop() {
            if std::mem::replace(&mut seen[b.index()], true) {
                continue;
            }
            stack.extend(self.body.blocks[b.index()].terminator.successors());
        }
        seen
    }

    fn is_copy(&self, ty: &Ty) -> bool {
        is_copy(self.res, self.types, ty)
    }

    fn operand_access(&self, op: &Operand, span: Span, accesses: &mut Vec<Access>) {
        if let Operand::Copy(place) = op {
            // A query that writes, by value (the system's own, moved into
            // a closure, or one a closure's env or a tuple holds), moves:
            // Bevy's `Query` is `Copy` only when read-only, so a use after
            // is rustc's E0382. (A lent query read through its `&Query`, a
            // place ending in a deref, copies that.)
            let ty = self.body.place_ty(place);
            let moved_query =
                ty.query_moves() && !matches!(place.projection.last(), Some(Projection::Deref));
            let kind = if self.is_copy(&ty) && !moved_query {
                AccessKind::Read
            } else {
                AccessKind::Move
            };
            accesses.push(Access {
                place: place.clone(),
                kind,
                span,
                user: false,
            });
        }
    }

    fn read(place: &Place, span: Span, accesses: &mut Vec<Access>) {
        accesses.push(Access {
            place: place.clone(),
            kind: AccessKind::Read,
            span,
            user: false,
        });
    }

    /// Reads an operand without moving it (operators take their operands
    /// by reference).
    fn read_operand(op: &Operand, span: Span, accesses: &mut Vec<Access>) {
        if let Operand::Copy(place) = op {
            Self::read(place, span, accesses);
        }
    }

    /// What each statement and terminator does to places, in order: reads
    /// and moves first, then the write.
    fn all_accesses(&self, reachable: &[bool]) -> HashMap<Loc, Vec<Access>> {
        let mut out = HashMap::default();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for (i, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate() {
                let info = block.info[i];
                let span = info.span;
                let mut acc = Vec::new();
                match rvalue {
                    Rvalue::Use(op) => self.operand_access(op, span, &mut acc),
                    Rvalue::Binary(_, a, c) => {
                        Self::read_operand(a, span, &mut acc);
                        Self::read_operand(c, span, &mut acc);
                    }
                    Rvalue::Unary(_, a) | Rvalue::Cast(a, _) => {
                        Self::read_operand(a, span, &mut acc)
                    }
                    Rvalue::Ref(mutable, place) => acc.push(Access {
                        place: place.clone(),
                        kind: AccessKind::Borrow {
                            mutable: *mutable,
                            two_phase: info.kind == StatementKind::TwoPhaseBorrow,
                        },
                        span,
                        user: !matches!(
                            info.kind,
                            StatementKind::Binding
                                | StatementKind::Fill
                                | StatementKind::UniqueCapture
                        ),
                    }),
                    Rvalue::QueryLen(_) => {}
                    Rvalue::QueryItem { index, borrow, .. } => {
                        Self::read_operand(index, span, &mut acc);
                        // The loop's or `get`'s borrow of the query is
                        // used as long as its items are taken.
                        if let Some(r) = borrow {
                            Self::read(&Place::local(*r), span, &mut acc);
                        }
                    }
                    Rvalue::Aggregate(_, fields) => {
                        for (_, op) in fields {
                            self.operand_access(op, span, &mut acc);
                        }
                    }
                    Rvalue::Discriminant(place) | Rvalue::Duplicate(place) => {
                        Self::read(place, span, &mut acc)
                    }
                    Rvalue::StrLit(_) | Rvalue::BytesLit(_) | Rvalue::FnPointer(_) => {}
                    Rvalue::MakeDyn { value, .. } => Self::read_operand(value, span, &mut acc),
                }
                acc.push(Access {
                    place: dest.clone(),
                    kind: AccessKind::Write,
                    span,
                    user: info.kind == StatementKind::User,
                });
                out.insert((b, i), acc);
            }
            let span = block.terminator_span;
            let mut acc = Vec::new();
            let mut dest = None;
            match &block.terminator {
                Terminator::SwitchInt { discr, .. } => Self::read_operand(discr, span, &mut acc),
                Terminator::Call { args, dest: d, .. } => {
                    for a in args {
                        self.operand_access(a, span, &mut acc);
                    }
                    dest = Some(d);
                }
                Terminator::CallClosure {
                    closure,
                    generics,
                    args,
                    dest: d,
                    ..
                } if (self.consumes)(*closure, generics) => {
                    // A call that consumes the closure moves it.
                    for a in args {
                        self.operand_access(a, span, &mut acc);
                    }
                    dest = Some(d);
                }
                Terminator::CallDyn { args, dest: d, .. }
                    if args.first().is_some_and(|f| {
                        matches!(self.body.operand_ty(f), Ty::Dyn(..) | Ty::Box(_))
                    }) =>
                {
                    // As does a call of a `Box<dyn FnOnce()>`, and a
                    // `self: Box<Self>` method's on a `Box<dyn Trait>`.
                    for a in args {
                        self.operand_access(a, span, &mut acc);
                    }
                    dest = Some(d);
                }
                Terminator::CallClosure { args, dest: d, .. }
                | Terminator::CallDyn { args, dest: d, .. } => {
                    // The closure or `&dyn` itself is only used: borrowed
                    // mutably by a call of a closure that changes what it
                    // captured (Rust's `FnMut`).
                    let changes = matches!(&block.terminator,
                        Terminator::CallClosure { closure, .. }
                            if self.types.closures.get(closure).is_some_and(|c| c.changes));
                    match args.first() {
                        Some(Operand::Copy(place)) if changes => acc.push(Access {
                            place: place.clone(),
                            kind: AccessKind::Borrow {
                                mutable: true,
                                two_phase: false,
                            },
                            span,
                            user: true,
                        }),
                        Some(first) => Self::read_operand(first, span, &mut acc),
                        None => {}
                    }
                    for a in &args[1.min(args.len())..] {
                        self.operand_access(a, span, &mut acc);
                    }
                    dest = Some(d);
                }
                Terminator::CallPointer {
                    func,
                    args,
                    dest: d,
                    ..
                } => {
                    Self::read_operand(func, span, &mut acc);
                    for a in args {
                        self.operand_access(a, span, &mut acc);
                    }
                    dest = Some(d);
                }
                Terminator::Intrinsic { args, dest: d, .. } => {
                    for a in args {
                        self.operand_access(a, span, &mut acc);
                    }
                    dest = Some(d);
                }
                Terminator::HostCall { args, dest: d, .. } => {
                    for a in args {
                        Self::read_operand(a, span, &mut acc);
                    }
                    dest = Some(d);
                }
                Terminator::Return => Self::read(&Place::local(Local::RETURN), span, &mut acc),
                // Whether a value is still there to drop is the drop flag's
                // business, after borrow checking.
                Terminator::Goto(_)
                | Terminator::Drop { .. }
                | Terminator::Unreachable
                | Terminator::Resume => {}
            }
            if let Some(d) = dest {
                acc.push(Access {
                    place: d.clone(),
                    kind: AccessKind::Write,
                    span,
                    user: false,
                });
            }
            out.insert((b, block.statements.len()), acc);
        }
        out
    }

    // ---- Names -------------------------------------------------------------------

    /// The name of the `static` a place is in, when the reference it's
    /// behind is the static's own (`X.f`, not what a reference in `X`
    /// points at).
    fn static_item(&self, place: &Place) -> Option<String> {
        let name = self.body.locals[place.local.index()].name.as_ref()?;
        let name = name.strip_prefix("static ")?;
        let (reference, _) = self.through_reference(place)?;
        (reference.local == place.local && reference.projection.is_empty()).then(|| name.to_owned())
    }

    /// In a closure's body, the capture `place` is (in).
    fn capture_at(&self, place: &Place) -> Option<&oxeon_types::check::Capture> {
        let Ty::Closure(id, _) = self.body.local_ty(place.local) else {
            return None;
        };
        let Some(Projection::Field { name, .. }) = place.projection.first() else {
            return None;
        };
        if Some(place.local) != self.body.env {
            return None;
        }
        let i: usize = name.parse().ok()?;
        self.types.closures.get(id)?.captures.get(i)
    }

    /// How the user would write a place: `p.x`, `*r`, or `value` for a
    /// temporary.
    fn describe(&self, place: &Place) -> String {
        let Some(name) = &self.body.locals[place.local.index()].name else {
            return "value".to_owned();
        };
        // A `static` is behind the reference its use takes: `*static X`
        // is `X`.
        if let Some(name) = name.strip_prefix("static ") {
            let mut text = name.to_owned();
            for p in place.projection.iter().skip(1) {
                if let Projection::Field { name, .. } = p {
                    text = format!("{text}.{name}");
                }
            }
            return text;
        }
        // Captured places in a closure body are `env.N`: name them.
        let mut text = name.clone();
        let mut skip = 0;
        if let Some(c) = self.capture_at(place) {
            text = c.name(self.res);
            let by_ref = c.mode != oxeon_types::check::CaptureMode::Value;
            skip = if by_ref && place.projection.get(1) == Some(&Projection::Deref) {
                2
            } else {
                1
            };
        }
        for (i, p) in place.projection.iter().enumerate().skip(skip) {
            // `p.x` reaches through a reference or box by itself: `(*p).x`
            // is written `p.x`.
            // (So is `(**r).x`: `r.x`.)
            let before_field = matches!(
                place.projection[i + 1..]
                    .iter()
                    .find(|p| **p != Projection::Deref),
                Some(Projection::Field { .. })
            );
            text = match p {
                Projection::Deref if before_field => text,
                Projection::Deref => format!("*{text}"),
                Projection::Field { name, .. } => format!("{text}.{name}"),
                Projection::Downcast(_) => text,
            };
        }
        text
    }

    /// The part of `place` before its first dereference of a reference, and
    /// the type of that reference (if any). A box's value is owned by the
    /// box, so `*b` is like a field of `b`, not behind a reference.
    /// Whether borrowing `place` reborrows its local's own reference
    /// (`&*b`, `&(*self).items`): the last reference dereferenced is the
    /// local, reached through dereferences alone. Through a reference held
    /// in a field (`&(*(*self).bag).items` for `bag: &'a Bag`), the borrow
    /// is of that reference, with its own lifetime.
    fn reborrows_own(&self, place: &Place) -> bool {
        let Some((prefix, _)) = self.last_reference(place) else {
            return false;
        };
        prefix.projection.iter().all(|p| *p == Projection::Deref)
    }

    /// The last reference (not a `Box`) `place` goes through, and its type.
    fn last_reference(&self, place: &Place) -> Option<(Place, Ty)> {
        let mut last = None;
        for (i, p) in place.projection.iter().enumerate() {
            if *p != Projection::Deref {
                continue;
            }
            let prefix = Place {
                local: place.local,
                projection: place.projection[..i].to_vec(),
            };
            let ty = self.body.place_ty(&prefix);
            if !matches!(ty, Ty::Box(_)) {
                last = Some((prefix, ty));
            }
        }
        last
    }

    fn through_reference(&self, place: &Place) -> Option<(Place, Ty)> {
        for (i, p) in place.projection.iter().enumerate() {
            if *p != Projection::Deref {
                continue;
            }
            let prefix = Place {
                local: place.local,
                projection: place.projection[..i].to_vec(),
            };
            let ty = self.body.place_ty(&prefix);
            if !matches!(ty, Ty::Box(_)) {
                return Some((prefix, ty));
            }
        }
        None
    }

    // ---- Mutability --------------------------------------------------------------

    /// The assignments to a variable that may already hold a value: those
    /// after its first, on some path. (`let x;` then `x = 1;` initializes
    /// it; a second assignment changes it.)
    fn reassignments(
        &self,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
    ) -> HashSet<(Loc, Local)> {
        let n = self.body.blocks.len();
        let preds = self.predecessors(reachable);
        // Per block: the variables that may hold a value on entry.
        let mut entry: Vec<Option<HashSet<Local>>> = vec![None; n];
        let params: HashSet<Local> = (1..=self.body.arg_count).map(|i| Local(i as u32)).collect();
        entry[0] = Some(params);
        let mut out = HashSet::default();
        // Runs block `b` from `state`, noting reassignments.
        let run = |b: usize, mut state: HashSet<Local>, out: &mut HashSet<(Loc, Local)>| {
            let len = self.body.blocks[b].statements.len();
            for i in 0..=len {
                for (l, _, _) in self
                    .body
                    .uninit
                    .iter()
                    .filter(|(_, bb, at)| bb.index() == b && *at == i)
                {
                    state.remove(l);
                }
                for a in accesses.get(&(b, i)).into_iter().flatten() {
                    if a.kind == AccessKind::Write
                        && a.place.projection.is_empty()
                        && !state.insert(a.place.local)
                    {
                        out.insert(((b, i), a.place.local));
                    }
                }
            }
            state
        };
        let mut changed = true;
        while changed {
            changed = false;
            for b in 0..n {
                if !reachable[b] {
                    continue;
                }
                let mut state: HashSet<Local> = entry[b].clone().unwrap_or_default();
                for p in &preds[b] {
                    if let Some(e) = &entry[*p] {
                        let exit = run(*p, e.clone(), &mut HashSet::default());
                        state.extend(exit);
                    }
                }
                if entry[b].as_ref() != Some(&state) {
                    entry[b] = Some(state);
                    changed = true;
                }
            }
        }
        for (b, e) in entry.iter().enumerate() {
            if let Some(e) = e.clone() {
                run(b, e, &mut out);
            }
        }
        out
    }

    /// A field can't be moved out of a value whose type implements `Drop`
    /// (E0509): its `drop` needs the whole value.
    fn check_drop_moves(&mut self, accesses: &HashMap<Loc, Vec<Access>>) {
        let mut moves: Vec<&Access> = accesses
            .values()
            .flatten()
            .filter(|a| a.kind == AccessKind::Move)
            .collect();
        moves.sort_by_key(|a| a.span.start);
        for a in moves {
            for (k, proj) in a.place.projection.iter().enumerate() {
                if !matches!(proj, Projection::Field { .. }) {
                    continue;
                }
                let base = Place {
                    local: a.place.local,
                    projection: a.place.projection[..k].to_vec(),
                };
                if let Ty::Adt(d, _) = self.body.place_ty(&base)
                    && crate::drops::has_drop_impl(self.res, self.types, d)
                {
                    let name = self.res.def(d).name.clone();
                    let what = self.describe(&a.place);
                    self.error(
                        Diagnostic::error(
                            format!("cannot move out of `{what}`: `{name}` implements the `Drop` trait"),
                            a.span,
                        )
                        .with_code("E0509")
                        .with_note(format!("`{name}`'s `drop` runs on the whole value, so no part of it can be moved out"))
                        .with_help("borrow the field instead (`&x.field`), or take it with `std::mem::replace`"),
                    );
                    break;
                }
            }
        }
    }

    /// A variable declared without a value (`let x;`) can't be used on a
    /// path where it isn't assigned yet (E0381).
    fn check_initialized(&mut self, reachable: &[bool], accesses: &HashMap<Loc, Vec<Access>>) {
        if self.body.uninit.is_empty() {
            return;
        }
        let n = self.body.blocks.len();
        let preds = self.predecessors(reachable);
        // Runs block `b` from `state` (the variables that may be
        // uninitialized), calling `used` for each use of one.
        let run = |b: usize, mut state: HashSet<Local>, used: &mut dyn FnMut(&Access)| {
            let len = self.body.blocks[b].statements.len();
            for i in 0..=len {
                for (l, _, _) in self
                    .body
                    .uninit
                    .iter()
                    .filter(|(_, bb, at)| bb.index() == b && *at == i)
                {
                    state.insert(*l);
                }
                for a in accesses.get(&(b, i)).into_iter().flatten() {
                    if a.kind == AccessKind::Write && a.place.projection.is_empty() {
                        state.remove(&a.place.local);
                    } else if a.kind != AccessKind::Write && state.contains(&a.place.local) {
                        used(a);
                    }
                }
            }
            state
        };
        let mut entry: Vec<Option<HashSet<Local>>> = vec![None; n];
        entry[0] = Some(HashSet::default());
        let mut changed = true;
        while changed {
            changed = false;
            for b in 0..n {
                if !reachable[b] {
                    continue;
                }
                let mut state: HashSet<Local> = entry[b].clone().unwrap_or_default();
                for p in &preds[b] {
                    if let Some(e) = &entry[*p] {
                        state.extend(run(*p, e.clone(), &mut |_| {}));
                    }
                }
                if entry[b].as_ref() != Some(&state) {
                    entry[b] = Some(state);
                    changed = true;
                }
            }
        }
        let mut uses: Vec<(Local, Span)> = Vec::new();
        for (b, e) in entry.iter().enumerate() {
            if let Some(e) = e {
                run(b, e.clone(), &mut |a| uses.push((a.place.local, a.span)));
            }
        }
        for (local, span) in uses {
            let name = self.body.locals[local.index()]
                .name
                .clone()
                .unwrap_or_default();
            self.error(
                Diagnostic::error(
                    format!("used binding `{name}` is possibly-uninitialized"),
                    span,
                )
                .with_code("E0381")
                .with_help(format!(
                    "assign `{name}` a value on every path before it's used"
                )),
            );
        }
    }

    fn check_mutability(&mut self, reachable: &[bool], accesses: &HashMap<Loc, Vec<Access>>) {
        let reassigned = self.reassignments(reachable, accesses);
        let mut all: Vec<(&Loc, &Access)> = accesses
            .iter()
            .flat_map(|(loc, v)| v.iter().map(move |a| (loc, a)))
            .collect();
        all.sort_by_key(|(_, a)| a.span.start);
        for (loc, a) in all {
            let changes = match a.kind {
                AccessKind::Write => a.user,
                AccessKind::Borrow { mutable: true, .. } => a.user,
                _ => false,
            };
            if !changes {
                continue;
            }
            let what = self.describe(&a.place);
            if let Some((reference, ty)) = self.through_reference(&a.place) {
                if let Ty::Ref(false, _) = ty
                    && let Some(item) = self.static_item(&a.place)
                {
                    // As rustc says it (E0594, E0596).
                    let (message, code) = match (a.kind == AccessKind::Write, what == item) {
                        (true, true) => (
                            format!("cannot assign to immutable static item `{item}`"),
                            "E0594",
                        ),
                        (true, false) => (
                            format!(
                                "cannot assign to `{what}`, as `{item}` is an immutable static item"
                            ),
                            "E0594",
                        ),
                        (false, true) => (
                            format!("cannot borrow immutable static item `{item}` as mutable"),
                            "E0596",
                        ),
                        (false, false) => (
                            format!(
                                "cannot borrow `{what}` as mutable, as `{item}` is an immutable static item"
                            ),
                            "E0596",
                        ),
                    };
                    self.error(Diagnostic::error(message, a.span).with_code(code));
                } else if let Ty::Ref(false, _) = ty {
                    // As rustc says it: E0594 for an assignment, E0596 for
                    // a borrow.
                    let (message, code) = if a.kind == AccessKind::Write {
                        (
                            format!("cannot assign to `{what}`, which is behind a `&` reference"),
                            "E0594",
                        )
                    } else {
                        (
                            format!(
                                "cannot borrow `{what}` as mutable, as it is behind a `&` reference"
                            ),
                            "E0596",
                        )
                    };
                    let behind = self.describe(&reference);
                    self.error(
                        Diagnostic::error(message, a.span)
                            .with_code(code)
                            .with_help(format!("`{behind}` would need to be a `&mut` reference")),
                    );
                }
                continue;
            }
            let decl = &self.body.locals[a.place.local.index()];
            // A `move` closure's own copy of a variable is `mut` if the
            // variable is.
            let captured = self
                .capture_at(&a.place)
                .map(|c| self.res.def(c.def))
                .filter(|d| !d.mutable);
            if decl.mutable && captured.is_none() {
                continue;
            }
            // The first assignment of `let x;` initializes it.
            if a.kind == AccessKind::Write
                && a.place.projection.is_empty()
                && !reassigned.contains(&(*loc, a.place.local))
            {
                continue;
            }
            let (name, decl_span) = match captured {
                Some(d) => (d.name.clone(), Some(d.name_span)),
                None => (decl.name.clone().unwrap_or_default(), decl.span),
            };
            let (code, message) = match a.kind {
                AccessKind::Write if a.place.projection.is_empty() => (
                    "E0384",
                    format!("cannot assign twice to immutable variable `{name}`"),
                ),
                AccessKind::Write => (
                    "E0594",
                    format!("cannot assign to `{what}`, as `{name}` isn't declared `mut`"),
                ),
                _ => (
                    "E0596",
                    format!("cannot borrow `{what}` as mutable, as `{name}` isn't declared `mut`"),
                ),
            };
            let mut d = Diagnostic::error(message, a.span).with_code(code);
            if let Some(decl_span) = decl_span {
                d = d.with_help(format!("declare it `mut {name}`")).with_fix(
                    format!("Make `{name}` mutable"),
                    Span::new(decl_span.start, decl_span.start),
                    "mut ".to_owned(),
                );
            }
            self.error(d);
        }
    }

    // ---- Moves -------------------------------------------------------------------

    fn check_moves(&mut self, reachable: &[bool], accesses: &HashMap<Loc, Vec<Access>>) {
        let n = self.body.blocks.len();
        // Per block: the paths that may have been moved on entry, with
        // where.
        let mut entry: Vec<Option<Vec<(Place, Span)>>> = vec![None; n];
        entry[0] = Some(Vec::new());
        let preds = self.predecessors(reachable);
        let mut changed = true;
        let mut first = true;
        while changed {
            changed = false;
            for b in 0..n {
                if !reachable[b] {
                    continue;
                }
                let mut state = match b {
                    0 => Vec::new(),
                    _ => {
                        let mut joined: Vec<(Place, Span)> = Vec::new();
                        for p in &preds[b] {
                            if let Some(out) = self.exit_state(*p, &entry, accesses, false) {
                                for m in out {
                                    if !joined.contains(&m) {
                                        joined.push(m);
                                    }
                                }
                            }
                        }
                        joined
                    }
                };
                state.sort_by_key(|(p, s)| (p.local, s.start));
                if entry[b].as_ref() != Some(&state) {
                    entry[b] = Some(state);
                    changed = true;
                }
            }
            if first {
                first = false;
                changed = true;
            }
        }
        // Report with the final states.
        for (b, _) in reachable.iter().enumerate().filter(|(_, r)| **r) {
            self.exit_state(b, &entry, accesses, true);
        }
    }

    fn predecessors(&self, reachable: &[bool]) -> Vec<Vec<usize>> {
        let mut preds = vec![Vec::new(); self.body.blocks.len()];
        for (b, block) in self.body.blocks.iter().enumerate() {
            if reachable[b] {
                for s in block.terminator.successors() {
                    preds[s.index()].push(b);
                }
            }
        }
        preds
    }

    /// Runs a block's moves from its entry state; reports uses of moved
    /// values when `report` is set.
    fn exit_state(
        &mut self,
        b: usize,
        entry: &[Option<Vec<(Place, Span)>>],
        accesses: &HashMap<Loc, Vec<Access>>,
        report: bool,
    ) -> Option<Vec<(Place, Span)>> {
        let mut moved = entry[b].clone()?;
        for i in 0..=self.body.blocks[b].statements.len() {
            for a in accesses.get(&(b, i)).into_iter().flatten() {
                match a.kind {
                    AccessKind::Write => {
                        // Assigning makes the place (and its parts) usable again.
                        moved.retain(|(m, _)| !is_prefix(&a.place, m));
                    }
                    _ => {
                        if report
                            && let Some((m, at)) = moved.iter().find(|(m, _)| overlaps(m, &a.place))
                        {
                            let what = self.describe(m);
                            let verb = match a.kind {
                                AccessKind::Borrow { .. } => "borrow of",
                                _ => "use of",
                            };
                            let ty = self.body.place_ty(m);
                            let d =
                                Diagnostic::error(format!("{verb} moved value `{what}`"), a.span)
                                    .with_code("E0382")
                                    .with_label(*at, "value moved here");
                            let mut d = if matches!(ty, Ty::Closure(..)) {
                                d.with_note(
                                    "calling it moves it: its body moves something out of \
                                     what it captured (Rust's `FnOnce`)",
                                )
                                .with_help("call it once, or have it clone what it moves out")
                            } else {
                                d.with_note("it isn't `Copy`, so using it moves it")
                                    .with_help(format!("borrow it instead: `&{what}`"))
                            };
                            if matches!(ty, Ty::Closure(..)) {
                            } else if self.cloneable(&ty) {
                                d = d.with_help(format!(
                                    "or clone it where it moves: `{what}.clone()`"
                                ));
                                // Only where the move is that name alone.
                                if (at.end - at.start) as usize == what.len() {
                                    d = d.with_fix(
                                        "Clone it",
                                        Span::new(at.end, at.end),
                                        ".clone()".to_owned(),
                                    );
                                }
                            } else if let Ty::Adt(def, _) = &ty
                                && !self.in_library(*def)
                            {
                                let name = self.res.def(*def).name.clone();
                                d = d.with_help(format!(
                                    "or derive `Clone` on `{name}` and clone it"
                                ));
                            }
                            self.error(d);
                        }
                        if a.kind == AccessKind::Move {
                            if report && let Some(item) = self.static_item(&a.place) {
                                self.error(
                                    Diagnostic::error(
                                        format!("cannot move out of static item `{item}`"),
                                        a.span,
                                    )
                                    .with_code("E0507")
                                    .with_note("borrow it instead, or clone it"),
                                );
                            } else if report && self.through_reference(&a.place).is_some() {
                                let what = self.describe(&a.place);
                                self.error(
                                    Diagnostic::error(
                                        format!("cannot move out of `{what}`, which is behind a reference"),
                                        a.span,
                                    )
                                    .with_code("E0507")
                                    .with_note("borrow it instead, or derive `Clone, Copy` on its type (in a closure: capture it with `move`)"),
                                );
                            }
                            if self.through_reference(&a.place).is_none() {
                                moved.push((a.place.clone(), a.span));
                            }
                        }
                    }
                }
            }
        }
        Some(moved)
    }

    // ---- Borrows -----------------------------------------------------------------

    fn check_borrows(
        &mut self,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
        live: &mut Option<HashMap<Loc, HashSet<Local>>>,
    ) {
        // Loans: `dest = &place` (not through a reference).
        let mut loans = Vec::new();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for (i, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate() {
                if let Rvalue::Ref(mutable, place) = rvalue
                    && self.through_reference(place).is_none()
                    && dest.projection.is_empty()
                    && block.info[i].kind != StatementKind::View
                {
                    loans.push(Loan {
                        place: place.clone(),
                        mutable: *mutable,
                        two_phase: block.info[i].kind == StatementKind::TwoPhaseBorrow,
                        span: block.info[i].span,
                        at: (b, i),
                        dest: dest.local,
                    });
                }
            }
        }
        if loans.is_empty() {
            return;
        }
        let carriers = self.carriers(&loans, reachable);
        let live = live.get_or_insert_with(|| self.liveness(reachable, accesses));
        // A loan only matters where its borrow may have happened before.
        let after_block = self.blocks_after();
        let reaches =
            |at: Loc, loc: Loc| (at.0 == loc.0 && loc.1 > at.1) || after_block[at.0][loc.0];

        // `Box<dyn Trait>` (and `Rc`'s, `Arc`'s) is `'static`: what's made
        // one mustn't hold a borrow of a local (Rust's E0597).
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for (i, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate() {
                let Rvalue::MakeDyn {
                    value: Operand::Copy(from),
                    ..
                } = rvalue
                else {
                    continue;
                };
                // `&dyn Trait` lives as long as its reference; `Box<dyn
                // Trait + 'a>` as long as `'a`: the loans it carries are
                // followed as any other value's.
                match self.body.place_ty(dest) {
                    Ty::Ref(..) => continue,
                    Ty::Box(t) if matches!(&*t, Ty::Dyn(_, _, auto) if auto.borrows()) => {
                        continue;
                    }
                    _ => {}
                }
                for (l, loan) in loans.iter().enumerate() {
                    if carriers[l].contains(&from.local) {
                        let what = self.describe(&loan.place);
                        let d = Diagnostic::error(
                            format!("`{what}` does not live long enough"),
                            loan.span,
                        )
                        .with_code("E0597")
                        .with_label(block.info[i].span, "made a `dyn` value here, which can't hold a borrow (it's `'static`)")
                        .with_note("a `Box<dyn Trait>` holds only what it owns: move the value in, or clone it");
                        self.error(d);
                    }
                }
            }
        }
        // A type without a lifetime parameter holds only `'static`
        // references (a reference field needs a lifetime, E0106): one made
        // or changed from a borrow of a local (a system's query's row, `t`
        // in `keep.0 = Some(t)`) would outlive it (rustc's E0597).
        // (rustc promotes a borrowed constant to `'static`: `&5`, `&[1, 2]`,
        // `&(1, 2)`, `&Unit`: a temporary made of constants only.)
        let constant = self.constants();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for (i, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate() {
                // What's stored in `'static` references: the whole value
                // assigned to such a field, or a struct's or variant's
                // operands for the fields declared with a reference in them
                // (not a generic one beside them, `t` in `G { s: "a", t: &x }`).
                let from: Vec<&Operand> = if self.static_field_in(dest) {
                    match rvalue {
                        Rvalue::Use(op) | Rvalue::Cast(op, _) => vec![op],
                        Rvalue::Aggregate(_, fields) => fields.iter().map(|(_, op)| op).collect(),
                        _ => Vec::new(),
                    }
                } else if let Rvalue::Aggregate(kind, fields) = rvalue {
                    let names = self.static_ref_fields(kind);
                    fields
                        .iter()
                        .filter(|(n, _)| names.contains(&n))
                        .map(|(_, op)| op)
                        .collect()
                } else {
                    continue;
                };
                let usage =
                    if matches!(rvalue, Rvalue::Aggregate(..)) && !self.static_field_in(dest) {
                        "this usage"
                    } else {
                        "assignment"
                    };
                let from: Vec<Local> = from
                    .into_iter()
                    .filter_map(|op| match op {
                        Operand::Copy(p) => Some(p.local),
                        Operand::Const(_) => None,
                    })
                    .collect();
                for (l, loan) in loans.iter().enumerate() {
                    if loan.place.projection.contains(&Projection::Deref)
                        || constant[loan.place.local.index()]
                        || !from.iter().any(|f| carriers[l].contains(f))
                    {
                        continue;
                    }
                    let what = self.describe(&loan.place);
                    let d =
                        Diagnostic::error(format!("`{what}` does not live long enough"), loan.span)
                            .with_code("E0597")
                            .with_label(
                                block.info[i].span,
                                format!("{usage} requires that `{what}` is borrowed for `'static`"),
                            );
                    self.error(d);
                }
            }
        }
        // A closure kept by the host (an observer's, a system's) is
        // `'static`: a borrow of a local it holds (`move || r.len()` with
        // `r = &s`) would outlive it, as rustc's E0597 says.
        for (b, block) in self.body.blocks.iter().enumerate() {
            let Terminator::HostCall {
                func: crate::HostFn::ObserveClosure(_) | crate::HostFn::SystemClosure(_),
                args,
                ..
            } = &block.terminator
            else {
                continue;
            };
            let Some(Operand::Copy(closure)) = args.last() else {
                continue;
            };
            if !reachable[b] {
                continue;
            }
            for (l, loan) in loans.iter().enumerate() {
                if loan.place.projection.contains(&Projection::Deref)
                    || constant[loan.place.local.index()]
                    || !carriers[l].contains(&closure.local)
                {
                    continue;
                }
                let what = self.describe(&loan.place);
                self.error(
                    Diagnostic::error(format!("`{what}` does not live long enough"), loan.span)
                        .with_code("E0597")
                        .with_label(
                            block.terminator_span,
                            format!("argument requires that `{what}` is borrowed for `'static`"),
                        ),
                );
            }
        }
        self.check_own_lifetimes(&loans, &carriers, &constant, reachable);
        for (l, loan) in loans.iter().enumerate() {
            // A reference to a local mustn't outlive the function.
            if carriers[l].contains(&Local::RETURN)
                && loan.place.local != Local::RETURN
                && self.may_hold_reference(self.body.local_ty(Local::RETURN))
            {
                let what = self.describe(&loan.place);
                let d = Diagnostic::error(
                    format!(
                        "cannot return a reference to `{what}`, which is local to this function"
                    ),
                    loan.span,
                )
                .with_code("E0515")
                .with_note(
                    "the value is gone once the function returns; return it by value instead",
                );
                self.error(d);
            }
        }
        self.check_stores_into_params(&loans, &carriers, &constant);

        // Every use of a local, by where it is: where a borrow is used later.
        let mut uses: Vec<(Span, Local)> = accesses
            .values()
            .flatten()
            .filter(|a| a.kind != AccessKind::Write)
            .map(|a| (a.span, a.place.local))
            .collect();
        uses.sort_by_key(|(s, _)| s.start);
        let used_later = |after: Span, holders: &HashSet<Local>| -> Option<Span> {
            uses.iter()
                .find(|(s, l)| s.start >= after.end && holders.contains(l))
                .map(|(s, _)| *s)
        };
        // What each local may point into: the places of the loans it carries.
        let mut points_into: HashMap<Local, Vec<Local>> = HashMap::default();
        for (l, loan) in loans.iter().enumerate() {
            for c in &carriers[l] {
                points_into.entry(*c).or_default().push(loan.place.local);
            }
        }
        let mut holding: Vec<Option<HashMap<Loc, [HashSet<Local>; 2]>>> =
            (0..loans.len()).map(|_| None).collect();
        // The loans what they borrow holds itself (`W { v: &mut c }` for
        // `v: &'a mut Vec<&'a i32>`): any use of it conflicts.
        let tied: Vec<bool> = loans
            .iter()
            .map(|l| l.mutable && self.ties_own_borrow(l.dest))
            .collect();
        let mut locs: Vec<&Loc> = accesses.keys().collect();
        locs.sort();
        for loc in locs {
            let after = &live[loc];
            for a in &accesses[loc] {
                // Accesses through a reference reach what it points to.
                let through = self.through_reference(&a.place).is_some();
                for (l, loan) in loans.iter().enumerate() {
                    // (At the borrow itself, only what holds the loan from
                    // a loop's earlier turn: `for _ in 0..2 { gs.push(&mut
                    // v); }`.)
                    let again = loan.at == *loc;
                    if through
                        || (again && !after_block[loc.0][loc.0])
                        || !overlaps(&loan.place, &a.place)
                        || (!again && !reaches(loan.at, *loc))
                    {
                        continue;
                    }
                    // Using the loan's own reference isn't a conflict (but
                    // using what holds its own borrow is).
                    let own = tied[l] && !again && a.place.local == loan.place.local;
                    if carriers[l].contains(&a.place.local) && !own {
                        continue;
                    }
                    if !own && !carriers[l].iter().any(|c| after.contains(c)) {
                        continue;
                    }
                    // Not if the carriers used later have let go of it.
                    let held = holding[l].get_or_insert_with(|| {
                        self.holding(loan, &carriers[l], &points_into, reachable, accesses, live)
                    });
                    // A receiver's two-phase borrow only reads until its
                    // call: reads then conflict only with what else holds the
                    // loan (`v.iter_mut()`'s result), not with the receiver.
                    let reserved = loan.two_phase
                        && matches!(
                            a.kind,
                            AccessKind::Read | AccessKind::Borrow { mutable: false, .. }
                        );
                    let holds = |[before, after_it]: &[HashSet<Local>; 2]| {
                        if own {
                            before.contains(&loan.place.local)
                        } else if again {
                            before.iter().any(|c| *c != loan.dest && after.contains(c))
                        } else {
                            after_it
                                .iter()
                                .any(|c| !(reserved && *c == loan.dest) && after.contains(c))
                        }
                    };
                    if !held.get(loc).is_some_and(holds) {
                        continue;
                    }
                    let what = match a.kind {
                        AccessKind::Write if is_prefix(&loan.place, &a.place) => {
                            self.describe(&a.place)
                        }
                        _ => self.describe(&loan.place),
                    };
                    let (code, message) = match a.kind {
                        AccessKind::Write => (
                            "E0506",
                            format!("cannot assign to `{what}` because it is borrowed"),
                        ),
                        AccessKind::Move => (
                            "E0505",
                            format!("cannot move out of `{what}` because it is borrowed"),
                        ),
                        AccessKind::Borrow { mutable: true, .. } => (
                            if loan.mutable { "E0499" } else { "E0502" },
                            format!(
                                "cannot borrow `{what}` as mutable because it is also borrowed"
                            ),
                        ),
                        AccessKind::Read | AccessKind::Borrow { mutable: false, .. } => {
                            if !loan.mutable || (loan.two_phase && (own || again)) {
                                continue;
                            }
                            let code = if a.kind == AccessKind::Read {
                                "E0503"
                            } else {
                                "E0502"
                            };
                            (
                                code,
                                format!("cannot use `{what}` because it was mutably borrowed"),
                            )
                        }
                    };
                    let mut d = Diagnostic::error(message, a.span)
                        .with_code(code)
                        .with_label(loan.span, format!("`{what}` is borrowed here"))
                        .with_note("the borrow lasts until the reference's last use");
                    if let Some(later) = used_later(a.span, &carriers[l]) {
                        d = d.with_label(later, "the borrow is used later here");
                    }
                    self.error(d);
                }
            }
        }

        // A two-phase borrow is activated where its reference is used
        // (the call): a borrow of the same place made after the
        // reservation and still held there conflicts (`v.extend(&v)`,
        // `s += &s`: E0502), as in rustc.
        for (l, loan) in loans.iter().enumerate() {
            if !loan.two_phase || !loan.mutable {
                continue;
            }
            let mut locs: Vec<&Loc> = accesses
                .iter()
                .filter(|(loc, acc)| {
                    **loc != loan.at
                        && reaches(loan.at, **loc)
                        && acc.iter().any(|a| a.place.local == loan.dest)
                })
                .map(|(loc, _)| loc)
                .collect();
            locs.sort();
            'act: for act in locs {
                // (A value read through a reference there, `v.push(v[0])`'s
                // `*Index::index(&v, 0)`, was read before the call starts.)
                let used: HashSet<Local> = accesses[act]
                    .iter()
                    .filter(|a| a.kind != AccessKind::Read || a.place.projection.is_empty())
                    .map(|a| a.place.local)
                    .chain(live[act].iter().copied())
                    .collect();
                for (m, other) in loans.iter().enumerate() {
                    if m == l
                        || other.at == loan.at
                        || !reaches(loan.at, other.at)
                        || !reaches(other.at, *act)
                        || !overlaps(&loan.place, &other.place)
                        || !carriers[m]
                            .iter()
                            .any(|c| *c != loan.dest && used.contains(c))
                    {
                        continue;
                    }
                    let what = self.describe(&loan.place);
                    let (code, message) = if other.mutable {
                        (
                            "E0499",
                            format!("cannot borrow `{what}` as mutable more than once at a time"),
                        )
                    } else {
                        (
                            "E0502",
                            format!(
                                "cannot borrow `{what}` as mutable because it is also borrowed as immutable"
                            ),
                        )
                    };
                    self.error(
                        Diagnostic::error(message, loan.span)
                            .with_code(code)
                            .with_label(other.span, format!("`{what}` is also borrowed here"))
                            .with_note("the mutable borrow starts at the call, after this borrow"),
                    );
                    break 'act;
                }
            }
        }

        // A variable's borrow used after its scope ends (E0597).
        for (local, block, at, end) in &self.body.dead {
            let b = block.index();
            if !reachable.get(b).copied().unwrap_or(false) {
                continue;
            }
            // What's live just before its end: after the statement before
            // it, or at the block's start what its first statement uses too.
            let live_before: HashSet<Local> = if *at > 0 {
                live.get(&(b, at - 1)).cloned().unwrap_or_default()
            } else {
                let mut l = live.get(&(b, 0)).cloned().unwrap_or_default();
                l.extend(
                    accesses
                        .get(&(b, 0))
                        .into_iter()
                        .flatten()
                        .map(|a| a.place.local),
                );
                l
            };
            for (l, loan) in loans.iter().enumerate() {
                // (Returning it is reported as such.)
                if loan.place.local != *local
                    || !reaches(loan.at, (b, *at))
                    || carriers[l].contains(local)
                    || carriers[l].contains(&Local::RETURN)
                    || self
                        .escapes_into_param(loan, &carriers[l], &constant)
                        .is_some()
                    || !carriers[l].iter().any(|c| live_before.contains(c))
                {
                    continue;
                }
                let later = used_later(*end, &carriers[l]);
                // A `let`'s temporary, dropped at its end.
                if self.body.locals[local.index()].name.is_none() {
                    let mut d =
                        Diagnostic::error("temporary value dropped while borrowed", loan.span)
                            .with_code("E0716")
                            .with_label(
                                loan.span,
                                "creates a temporary value which is freed while still in use",
                            )
                            .with_label(
                                *end,
                                "temporary value is freed at the end of this statement",
                            );
                    if let Some(later) = later {
                        d = d.with_label(later, "borrow later used here");
                    }
                    self.error(d.with_help(
                        "consider using a `let` binding to create a longer lived value",
                    ));
                    continue;
                }
                let what = self.describe(&Place::local(*local));
                let mut d =
                    Diagnostic::error(format!("`{what}` does not live long enough"), loan.span);
                if let Some(later) = later {
                    d = d.with_label(later, "the borrow is used later here");
                }
                self.error(
                    d
                        .with_code("E0597")
                        .with_label(*end, format!("`{what}` is dropped here, while still borrowed"))
                        .with_note(format!("the borrow is used later, after the end of the block `{what}` is declared in"))
                        .with_help(format!("declare `{what}` in the outer block, so it lives as long as the borrow")),
                );
            }
        }
    }

    /// A closure observing an entity (`commands.entity(e).observe(..)`)
    /// or added as a system (`app.add_systems(Update, || ..)`) outlives
    /// the call, as Bevy's observers and systems are `'static`: one that
    /// borrows a local is refused, as rustc refuses it.
    fn check_observers(&mut self, reachable: &[bool]) {
        for (b, block) in self.body.blocks.iter().enumerate() {
            let Terminator::HostCall {
                func: crate::HostFn::ObserveClosure(id) | crate::HostFn::SystemClosure(id),
                ..
            } = &block.terminator
            else {
                continue;
            };
            if !reachable[b] {
                continue;
            }
            let Some(info) = self.types.closures.get(id) else {
                continue;
            };
            // An observer runs for each event, a system each frame: Bevy
            // takes an `FnMut`.
            if (self.consumes)(*id, &[]) {
                self.error(
                    Diagnostic::error(
                        "expected a closure that implements the `FnMut` trait, but this closure only implements `FnOnce`",
                        Span::new(*id, *id + 1),
                    )
                    .with_code("E0525")
                    .with_label(
                        Span::new(*id, *id + 1),
                        "this closure implements `FnOnce`, not `FnMut`",
                    ),
                );
                continue;
            }
            let Some(capture) = info
                .captures
                .iter()
                .find(|c| c.mode != oxeon_types::check::CaptureMode::Value)
            else {
                continue;
            };
            let name = capture.name(self.res);
            self.error(
                Diagnostic::error(
                    format!(
                        "closure may outlive the current function, but it borrows `{name}`, which is owned by the current function"
                    ),
                    Span::new(*id, *id + 1),
                )
                .with_code("E0373")
                .with_label(self.res.def(capture.def).name_span, format!("`{name}` is declared here"))
                .with_help(format!(
                    "to force the closure to take ownership of `{name}` (and any other referenced variables), use the `move` keyword"
                )),
            );
        }
    }

    /// A reference parameter the signature doesn't tie to the result
    /// (`b` in `fn pick<'a, 'b>(a: &'a str, b: &'b str) -> &'a str`) can't
    /// be returned, or anything borrowed through it.
    fn check_lifetimes(&mut self, reachable: &[bool]) {
        let Some(borrows) = self
            .body
            .def
            .and_then(|d| self.types.result_borrows.get(&d))
        else {
            return;
        };
        if !self.may_hold_reference(self.body.local_ty(Local::RETURN)) {
            return;
        }
        // How the parameter's own borrow moves: through copies of the
        // reference, reborrows (`&*b`, `&b.x`), and calls whose result
        // borrows that argument. A reference read from behind it (`self.text`)
        // has its own, inner lifetime.
        let outer = |op: &Operand| match op {
            Operand::Copy(p) if !p.projection.contains(&Projection::Deref) => Some(p.local),
            _ => None,
        };
        let mut flows: Vec<(Local, Vec<Local>)> = Vec::new();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for Statement::Assign(dest, rvalue) in &block.statements {
                let from: Vec<Local> = match rvalue {
                    Rvalue::Use(op) | Rvalue::Cast(op, _) => outer(op).into_iter().collect(),
                    Rvalue::MakeDyn { value, .. } => outer(value).into_iter().collect(),
                    Rvalue::Aggregate(_, fields) => {
                        fields.iter().filter_map(|(_, op)| outer(op)).collect()
                    }
                    Rvalue::Ref(_, place) if self.reborrows_own(place) => vec![place.local],
                    _ => Vec::new(),
                };
                if !from.is_empty() {
                    flows.push((dest.local, from));
                }
            }
            match &block.terminator {
                Terminator::Call {
                    func,
                    type_args,
                    args,
                    dest,
                    ..
                } => {
                    let tied = self.types.result_borrows.get(func);
                    // `opt.cloned()`, `it.copied()`: the values behind the
                    // references, never the references themselves (what
                    // they hold is their own, `Tok<'a>`'s `'a`).
                    let copies = matches!(self.res.def(*func).name.as_str(), "cloned" | "copied");
                    let from = args
                        .iter()
                        .enumerate()
                        .filter(|_| !copies)
                        .filter(|(i, _)| tied.is_none_or(|t| t.get(*i).copied().unwrap_or(true)))
                        .filter(|(i, _)| self.reaches_result(func, type_args, *i))
                        .filter_map(|(_, a)| outer(a))
                        .collect();
                    flows.push((dest.local, from));
                }
                Terminator::CallClosure { args, dest, .. }
                | Terminator::CallDyn { args, dest, .. }
                | Terminator::Intrinsic { args, dest, .. } => {
                    flows.push((dest.local, args.iter().filter_map(outer).collect()));
                }
                _ => {}
            }
        }
        // (Only a value that can hold a reference holds a borrow.)
        flows.retain(|(dest, _)| self.may_hold_reference(self.body.local_ty(*dest)));
        for (i, tied) in borrows.clone().into_iter().enumerate() {
            let param = Local(i as u32 + 1);
            let Ty::Ref(_, referent) = self.body.local_ty(param) else {
                continue;
            };
            // (`self.v.iter().map(|w| *w).collect()` as a `Vec<&'a str>`
            // holds what `self.v` holds, never a reference into `self`.)
            let result = Self::erase_params(self.body.local_ty(Local::RETURN));
            if tied || !self.may_point_into(&result, referent) {
                continue;
            }
            let mut holders: HashSet<Local> = HashSet::from_iter([param]);
            let mut changed = true;
            while changed {
                changed = false;
                for (dest, from) in &flows {
                    if !holders.contains(dest) && from.iter().any(|f| holders.contains(f)) {
                        holders.insert(*dest);
                        changed = true;
                    }
                }
            }
            if holders.contains(&Local::RETURN) {
                let name = self.body.locals[param.index()]
                    .name
                    .clone()
                    .unwrap_or_default();
                let span = self.body.locals[param.index()].span.unwrap_or_default();
                self.error(
                    Diagnostic::error(
                        format!("the result borrows `{name}`, but the signature doesn't say it can"),
                        span,
                    )
                    .with_code("lifetime_mismatch")
                    .with_note(format!("`{name}`'s lifetime isn't in the return type, so callers may drop what it borrows while the result is still used"))
                    .with_help(format!("give `{name}` the return type's lifetime (`&'a`), or return something else")),
                );
            }
        }
    }

    /// Whether argument `i` of a call of `func` may reach its result: an
    /// argument of a type parameter missing from the result only does
    /// through the type arguments its bounds share with the result
    /// (`ok_or_else`'s closure, through `E`), if they may hold a reference.
    fn reaches_result(&self, func: &oxeon_types::DefId, type_args: &[Ty], i: usize) -> bool {
        match self.types.result_via.get(func).and_then(|v| v.get(i)) {
            Some(Some(list)) => list
                .iter()
                .any(|&g| type_args.get(g).is_none_or(|t| self.may_hold_reference(t))),
            _ => true,
        }
    }

    /// The temporaries made of constants only, which rustc promotes to
    /// `'static` when borrowed (`&5`, `&[1, 2]`, `&(1, 2)`, `&Unit`).
    fn constants(&self) -> Vec<bool> {
        let mut constant: Vec<bool> = self.body.locals.iter().map(|l| l.name.is_none()).collect();
        for block in &self.body.blocks {
            if let Some(dest) = block.terminator.dest() {
                constant[dest.local.index()] = false;
            }
        }
        loop {
            let mut changed = false;
            for Statement::Assign(dest, rvalue) in
                self.body.blocks.iter().flat_map(|b| &b.statements)
            {
                let d = dest.local.index();
                if !constant[d] {
                    continue;
                }
                let of_constants = |op: &Operand| match op {
                    Operand::Const(_) => true,
                    Operand::Copy(p) => constant[p.local.index()],
                };
                let ok = dest.projection.is_empty()
                    && match rvalue {
                        Rvalue::Use(op) => of_constants(op),
                        Rvalue::Aggregate(_, fields) => {
                            fields.iter().all(|(_, op)| of_constants(op))
                        }
                        _ => false,
                    };
                if !ok {
                    constant[d] = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        constant
    }

    /// For each loan, the locals that may hold it.
    fn carriers(&self, loans: &[Loan], reachable: &[bool]) -> Vec<HashSet<Local>> {
        let mut carriers: Vec<HashSet<Local>> =
            loans.iter().map(|l| HashSet::from_iter([l.dest])).collect();
        // Each statement: the locals its result may get loans from.
        let mut flows: Vec<(Local, Vec<Local>)> = Vec::new();
        // The same for calls, whose results hold only what their types can
        // (see `may_point_into`).
        let mut calls: Vec<(Local, Vec<Local>)> = Vec::new();
        // A value read from behind a reference not known to point at a
        // local (`*w` for `w = words.iter().next().unwrap()`): it holds
        // only the reference's loans its type can (the type read), not its
        // borrow of what it points into.
        let mut reads: Vec<(Local, Vec<Local>, Ty)> = Vec::new();
        // Stores through a reference not known to point at a local: into
        // the places of the loans it holds (only those that are cells, when
        // it is known).
        let mut blind: Vec<(Local, Vec<Local>, bool)> = Vec::new();
        // Two references passed to one call (`mem::swap(&mut h, &mut c)`):
        // what the second points to may be moved behind the first.
        let mut exchange: Vec<(Local, Local)> = Vec::new();
        // Stores from behind a closure's parameters, by the values holding
        // them and the arguments of the call the closure was passed to.
        let mut behind_params: Vec<(Vec<Local>, Vec<Local>)> = Vec::new();
        // Stores a closure passed to a call makes into its parameters or
        // returns to the call (`call(|v| v.push(&a), &mut v)`,
        // `m.entry(k).or_insert_with(|| &a)`): what's stored, and the
        // call's other arguments it may go behind (once `calls` is known).
        let mut arg_stores: Vec<(Vec<Local>, Vec<Local>)> = Vec::new();
        // References made once, by `&x` of a local, or by reborrowing one
        // (`&*r`, as a deref coercion does): the local each points into.
        let mut pointee: HashMap<Local, Local> = HashMap::default();
        let mut reborrows: Vec<(Local, Local)> = Vec::new();
        // The references among those that point to the whole of their
        // local (`&x`, `&*r` or a copy of `r` for such an `r`), not into
        // a part of it (`&x.f`, `&x[0]`).
        let mut whole: HashSet<Local> = HashSet::default();
        let mut whole_reborrows: Vec<(Local, Local)> = Vec::new();
        // The locals put whole into a struct's, tuple's, array's or
        // closure's fields (`W { v: p }`, `[p]`, a closure capturing `p`),
        // by field, and whole copies of such values (`let g = f;`).
        let mut fields_of: HashMap<Local, Vec<(String, Local)>> = HashMap::default();
        let mut copies: Vec<(Local, Local)> = Vec::new();
        let mut assigned: HashMap<Local, usize> = HashMap::default();
        // `Vec` views of what a reference points to (a slice's elements,
        // `{ ptr: r, len, cap: 0 }`): a method's `&mut view` holds the
        // reference's loans (`v.as_mut_slice().swap(..)`, `a.swap(..)`).
        let mut views: HashSet<Local> = HashSet::default();
        // Each value put together whole (`L { a: &a, b: &b }`), with its
        // fields, and the locals borrowed `&mut` (in part or whole): a
        // struct assigned once that way and never changed holds in each
        // field only what was put there.
        let mut aggregates: HashMap<Local, Vec<(String, Operand)>> = HashMap::default();
        let mut mut_borrowed: HashSet<Local> = HashSet::default();
        for block in &self.body.blocks {
            for Statement::Assign(dest, rvalue) in &block.statements {
                if let Rvalue::Ref(true, place) = rvalue {
                    mut_borrowed.insert(place.local);
                }
                if let Rvalue::Aggregate(_, fields) = rvalue
                    && dest.projection.is_empty()
                {
                    aggregates.insert(dest.local, fields.clone());
                    for (name, op) in fields {
                        if let Operand::Copy(p) = op
                            && p.projection.is_empty()
                        {
                            fields_of
                                .entry(dest.local)
                                .or_default()
                                .push((name.clone(), p.local));
                        }
                    }
                }
                if let Rvalue::Use(Operand::Copy(src)) = rvalue
                    && dest.projection.is_empty()
                    && src.projection.is_empty()
                    && !matches!(self.body.local_ty(src.local), Ty::Ref(..))
                {
                    copies.push((dest.local, src.local));
                }
                // (A store through it, `*r = ..`, doesn't change where `r`
                // points.)
                if dest.projection.first() != Some(&Projection::Deref) {
                    *assigned.entry(dest.local).or_default() += 1;
                }
                if let Rvalue::Ref(_, place) = rvalue
                    && dest.projection.is_empty()
                {
                    if self.through_reference(place).is_none() {
                        pointee.insert(dest.local, place.local);
                        if place.projection.is_empty() {
                            whole.insert(dest.local);
                        }
                    } else if place.projection.first() == Some(&Projection::Deref) {
                        reborrows.push((dest.local, place.local));
                        if place.projection.len() == 1 {
                            whole_reborrows.push((dest.local, place.local));
                        }
                    }
                }
                // A slice (or a `Vec` view) made of a reference's address
                // and a length (`&arr` as `&[T]`) points where it does.
                if let Rvalue::Aggregate(_, fields) = rvalue
                    && dest.projection.is_empty()
                    && let Some((_, Operand::Copy(ptr))) =
                        fields.iter().find(|(name, _)| name == "ptr")
                    && (ptr.projection.is_empty()
                        // (`&v` as `&[T]`: `(*r).ptr`, into what `r` points
                        // to.)
                        || ptr.projection.first() == Some(&Projection::Deref))
                    && matches!(self.body.local_ty(ptr.local), Ty::Ref(..))
                {
                    reborrows.push((dest.local, ptr.local));
                }
                if let Rvalue::Aggregate(_, fields) = rvalue
                    && dest.projection.is_empty()
                    && let Some((_, Operand::Copy(ptr))) =
                        fields.iter().find(|(name, _)| name == "ptr")
                    && matches!(self.body.local_ty(ptr.local), Ty::Ref(..))
                {
                    views.insert(dest.local);
                }
                // A copy of a reference (`let r = &t;` copies the borrow's
                // temporary) points where it does.
                if let Rvalue::Use(Operand::Copy(place)) = rvalue
                    && dest.projection.is_empty()
                    && place.projection.is_empty()
                    && matches!(self.body.local_ty(place.local), Ty::Ref(..))
                {
                    reborrows.push((dest.local, place.local));
                    whole_reborrows.push((dest.local, place.local));
                }
            }
            if let Some(d) = block.terminator.dest() {
                *assigned.entry(d.local).or_default() += 1;
            }
        }
        pointee.retain(|r, _| assigned.get(r) == Some(&1));
        // A call returning a reference that borrows one argument
        // (`as_str(&s)`, by elision) points where that argument does.
        for block in &self.body.blocks {
            if let Terminator::Call {
                func, args, dest, ..
            } = &block.terminator
                && dest.projection.is_empty()
                && matches!(self.body.local_ty(dest.local), Ty::Ref(..))
            {
                let borrows = self.types.result_borrows.get(func);
                let from: Vec<Local> = args
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| borrows.is_none_or(|b| b.get(*i).copied().unwrap_or(true)))
                    .filter_map(|(_, a)| match a {
                        Operand::Copy(p) if p.projection.is_empty() => Some(p.local),
                        _ => None,
                    })
                    .filter(|l| matches!(self.body.local_ty(*l), Ty::Ref(..)))
                    .collect();
                if let [one] = from.as_slice() {
                    reborrows.push((dest.local, *one));
                }
            }
            // A reference to an element of an array (`&a[i]`, and `a[i]`
            // read through it) points into the array: what's read through it
            // holds what the array holds, not the array's borrow.
            if let Terminator::Intrinsic {
                kind: crate::Intrinsic::ElementRef(_),
                args,
                dest,
                ..
            } = &block.terminator
                && dest.projection.is_empty()
                && let Some(Operand::Copy(base)) = args.first()
                && (base.projection.is_empty()
                    || base.projection.first() == Some(&Projection::Deref)
                    // `s.ptr`, a slice's elements (`[a, b] = v[..]`).
                    || matches!(base.projection.as_slice(), [Projection::Field { name, .. }] if name == "ptr"))
                && matches!(self.body.local_ty(base.local), Ty::Ref(..))
            {
                // (`(*r).ptr`, a `Vec`'s buffer through a reference to it:
                // into what `r` points to as well.)
                reborrows.push((dest.local, base.local));
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            for (dest, src) in &copies {
                let add: Vec<(String, Local)> = fields_of.get(src).cloned().unwrap_or_default();
                let into = fields_of.entry(*dest).or_default();
                for f in add {
                    if !into.contains(&f) {
                        into.push(f);
                        changed = true;
                    }
                }
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            for (dest, from) in &reborrows {
                if assigned.get(dest) == Some(&1)
                    && !pointee.contains_key(dest)
                    && let Some(p) = pointee.get(from).copied()
                {
                    pointee.insert(*dest, p);
                    if whole.contains(from) && whole_reborrows.contains(&(*dest, *from)) {
                        whole.insert(*dest);
                    }
                    changed = true;
                }
            }
        }
        // A reference through which a store into `*r` happens, and the
        // references it was made from (`r = &mut *p`) or points to (`*r`
        // being `pp`, a `&mut Vec`): what's stored is in each of their
        // referents' types.
        // (Only where what's stored can be kept: `&mut Vec<&i32>`, not
        // `&mut Vec<String>`.)
        let opens = |x: Local| {
            let ty = self.body.local_ty(x);
            matches!(ty, Ty::Ref(_, inner)
                if self.stores_through(ty) && self.may_hold_reference(inner))
        };
        // A store through a reference held in a value's field (`w.v.push(&a)`
        // for `w = W { v: p }`; `field` when the place names it, or any of
        // an array's or a closure's) is in that value too, and outlives the
        // references put there as a store through them does.
        let outlived_by_store = |r: Local, field: Option<&str>| -> Vec<Local> {
            let mut seen: Vec<Local> = Vec::new();
            let mut todo = vec![r];
            if !opens(r)
                && let Some(fields) = fields_of.get(&r)
            {
                if self.may_hold_reference(self.body.local_ty(r)) {
                    seen.push(r);
                }
                todo = fields
                    .iter()
                    .filter(|(name, _)| {
                        field.is_none_or(|f| {
                            f == name || self.fields_share(self.body.local_ty(r), f, name)
                        })
                    })
                    .map(|(_, l)| *l)
                    .filter(|l| opens(*l))
                    .collect();
            }
            while let Some(x) = todo.pop() {
                if seen.contains(&x) {
                    continue;
                }
                if opens(x) {
                    todo.extend(reborrows.iter().filter(|(d, _)| *d == x).map(|(_, f)| *f));
                    todo.extend(pointee.get(&x).copied());
                } else if x == r || !self.may_hold_reference(self.body.local_ty(x)) {
                    continue;
                } else if let Some(fields) = fields_of.get(&x) {
                    // A value put together here, stored into through a
                    // reference to it (`c.emit(&s)` for `c = Ctx { out:
                    // &mut o }`): through the references in its fields too.
                    todo.extend(fields.iter().map(|(_, l)| *l).filter(|l| opens(*l)));
                }
                seen.push(x);
            }
            seen
        };
        // The locals each operand's value may hold loans from. A value read
        // through a reference known to point at a local (`*r` after
        // `let r = &t;`) holds what that local holds, not the reference's
        // own borrow of it.
        let roots = |ops: &mut dyn Iterator<Item = &Operand>| -> Vec<Local> {
            ops.filter_map(|op| match op {
                Operand::Copy(p)
                    if p.projection.first() == Some(&Projection::Deref)
                        && self.through_reference(p).is_some() =>
                {
                    Some(pointee.get(&p.local).copied().unwrap_or(p.local))
                }
                Operand::Copy(p) => Some(p.local),
                Operand::Const(_) => None,
            })
            .collect()
        };
        let behind = |op: &Operand| -> Option<(Local, Ty)> {
            match op {
                Operand::Copy(p)
                    if p.projection.first() == Some(&Projection::Deref)
                        && !pointee.contains_key(&p.local)
                        && matches!(self.body.local_ty(p.local), Ty::Ref(..)) =>
                {
                    Some((p.local, self.body.place_ty(p)))
                }
                _ => None,
            }
        };
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for (Statement::Assign(dest, rvalue), info) in block.statements.iter().zip(&block.info)
            {
                if let Rvalue::Use(op) = rvalue
                    && let Some((r, ty)) = behind(op)
                {
                    if dest.projection.first() == Some(&Projection::Deref)
                        && let Some(p) = pointee.get(&dest.local).copied()
                    {
                        reads.push((p, vec![r], ty.clone()));
                    }
                    reads.push((dest.local, vec![r], ty));
                    continue;
                }
                let from: Vec<Local> = match rvalue {
                    // A view of elements: what its fields hold.
                    Rvalue::Ref(_, place) if info.kind == StatementKind::View => vec![place.local],
                    Rvalue::Use(op) | Rvalue::Cast(op, _) => roots(&mut std::iter::once(op)),
                    Rvalue::MakeDyn { value, .. } => roots(&mut std::iter::once(value)),
                    Rvalue::Duplicate(place) => {
                        roots(&mut std::iter::once(&Operand::Copy(place.clone())))
                    }
                    Rvalue::Aggregate(_, fields) => {
                        let mut from = roots(&mut fields.iter().map(|(_, op)| op));
                        // A slice of what a reference points to (`&v` as
                        // `&[T]`: `{ ptr: (*r).ptr, len: (*r).len }`) points
                        // where the reference does: it holds its borrow.
                        if let Some((_, Operand::Copy(ptr))) =
                            fields.iter().find(|(name, _)| name == "ptr")
                            && ptr.projection.first() == Some(&Projection::Deref)
                            && matches!(self.body.local_ty(ptr.local), Ty::Ref(..))
                        {
                            from.push(ptr.local);
                        }
                        from
                    }
                    // A query's item holds the loop's or `get`'s borrow of
                    // the query.
                    Rvalue::QueryItem {
                        borrow: Some(r), ..
                    } => vec![*r],
                    // A reborrow (`&*r`, `&r.x` for a reference `r`) holds
                    // `r`'s loans.
                    Rvalue::Ref(_, place) if self.through_reference(place).is_some() => {
                        vec![place.local]
                    }
                    // A reference to a value that may hold borrows (`&mut c`
                    // for `c: Vec<&i32>`) holds them as long as it's used:
                    // its type names their lifetime.
                    Rvalue::Ref(_, place)
                        if self.may_hold_reference(&self.body.place_ty(place))
                            || (place.projection.is_empty() && views.contains(&place.local)) =>
                    {
                        vec![place.local]
                    }
                    _ => Vec::new(),
                };
                // A shared owner moved or copied (`let c2 = rc;`) is the
                // same value: what's stored through the new one is in the
                // old one's too.
                if let Rvalue::Use(Operand::Copy(src)) = rvalue
                    && !src.projection.contains(&Projection::Deref)
                    && self.has_shared_owner(&self.body.place_ty(dest))
                {
                    flows.push((src.local, vec![dest.local]));
                }
                if !from.is_empty() {
                    // A store through a reference known to point at a local
                    // (`*r = &x`; an array's element as it's filled, as
                    // `each_ref` does) puts the loans in that local too.
                    if dest.projection.first() == Some(&Projection::Deref)
                        && let Some(p) = pointee.get(&dest.local).copied()
                    {
                        flows.push((p, from.clone()));
                    }
                    flows.push((dest.local, from));
                }
            }
            match &block.terminator {
                // A reference argument whose lifetime isn't in the result's
                // type (`next(&mut self) -> Option<Self::Item>`): the result
                // holds what it points to holds, not the borrow itself.
                Terminator::Call {
                    func,
                    type_args,
                    args,
                    dest,
                    ..
                } if let Some(borrows) = self.types.result_borrows.get(func) => {
                    let mut from = Vec::new();
                    for (i, a) in args.iter().enumerate() {
                        if !self.reaches_result(func, type_args, i) {
                            continue;
                        }
                        if borrows.get(i).copied().unwrap_or(true) {
                            // The borrow, and what's behind it: `head` in
                            // `it.by_ref().take(2).collect()` holds what `it`
                            // holds (`v`'s elements, for `v.iter()`).
                            let held = roots(&mut std::iter::once(a));
                            from.extend(held.iter().filter_map(|l| pointee.get(l)).copied());
                            from.extend(held);
                        } else if let Some(local) = roots(&mut std::iter::once(a)).first() {
                            // A struct whose lifetimes the result names only
                            // some of (`first(&self) -> &'a str` of `L<'a,
                            // 'b>`): what those fields hold, when the struct
                            // holds only what it was put together with.
                            let fields = (self.types.result_fields.get(func))
                                .and_then(|f| f.get(i)?.as_ref());
                            // Only for a reference to the whole struct (`&l`),
                            // not to a part of a larger value (`&o.inner`,
                            // `&arr[0]`, `&t.0`): `aggregates` has the
                            // outer value's fields.
                            let parts = pointee.get(local).and_then(|p| {
                                let fields = fields?;
                                let built = aggregates.get(p)?;
                                let is_whole = whole.contains(local)
                                    && matches!(self.body.local_ty(*local),
                                        Ty::Ref(_, t) if **t == *self.body.local_ty(*p));
                                (is_whole
                                    && assigned.get(p) == Some(&1)
                                    && !mut_borrowed.contains(p)
                                    && !self.interior_mut(&self.body.local_ty(*p)))
                                .then(|| {
                                    built
                                        .iter()
                                        .filter(|(name, _)| fields.contains(name))
                                        .map(|(_, op)| op)
                                        .collect::<Vec<_>>()
                                })
                            });
                            if let Some(ops) = parts {
                                let held = roots(&mut ops.into_iter());
                                from.extend(held.iter().filter_map(|l| pointee.get(l)).copied());
                                from.extend(held);
                                continue;
                            }
                            match pointee.get(local) {
                                Some(p) => from.push(*p),
                                // Not known: what it holds, as before.
                                None => from.push(*local),
                            }
                        }
                    }
                    calls.push((dest.local, from));
                }
                Terminator::Call {
                    func,
                    type_args,
                    args,
                    dest,
                    ..
                } => {
                    // A closure held in a variable of a type parameter
                    // (`f(&row)` for `F: FnOnce(&Row) -> Option<T>`): its
                    // arguments' lifetimes are the bound's own, so the
                    // result holds one only where the bound's return type
                    // has a reference, not through `T`, which is fixed
                    // outside it.
                    let value = matches!(
                        self.res.def(*func).kind,
                        oxeon_types::DefKind::Local | oxeon_types::DefKind::Param
                    );
                    let bound =
                        value && !self.may_hold_reference_besides_params(&self.body.place_ty(dest));
                    // (With what's behind a reference argument, as above.)
                    let held: Vec<Local> = args
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !bound && self.reaches_result(func, type_args, *i))
                        .flat_map(|(_, a)| roots(&mut std::iter::once(a)))
                        .collect();
                    let mut from: Vec<Local> = held
                        .iter()
                        .filter_map(|l| pointee.get(l))
                        .copied()
                        .collect();
                    from.extend(held);
                    calls.push((dest.local, from));
                }
                // A reference to an element of what a reference points to
                // (`&v[0]`: an element of the buffer `(*r).ptr` is the
                // address of) borrows through that reference, as Rust's
                // `&v[0]` borrows `v`.
                Terminator::Intrinsic {
                    kind: crate::Intrinsic::ElementRef(_),
                    args,
                    dest,
                    ..
                } => {
                    let mut from = roots(&mut args.iter());
                    if let Some(Operand::Copy(p)) = args.first()
                        && p.projection.first() == Some(&Projection::Deref)
                    {
                        from.push(p.local);
                    }
                    flows.push((dest.local, from));
                }
                Terminator::CallClosure { args, dest, .. }
                | Terminator::CallDyn { args, dest, .. }
                | Terminator::Intrinsic { args, dest, .. } => {
                    flows.push((dest.local, roots(&mut args.iter())));
                }
                _ => {}
            }
            // `v.push(&x)`: what's passed may be stored in what a `&mut`
            // argument points to (unless its signature gives it a lifetime
            // of its own).
            if let Terminator::Call {
                func,
                type_args,
                args,
                ..
            } = &block.terminator
                && let Some(stores) = self.types.stores_into.get(func)
            {
                // Argument `j` may be stored only through the type
                // arguments its bounds share with the others.
                let storable = |j: usize| -> bool {
                    match self.types.store_via.get(func).and_then(|v| v.get(j)) {
                        Some(Some(list)) => list
                            .iter()
                            .any(|&g| type_args.get(g).is_none_or(|t| self.may_hold_reference(t))),
                        _ => true,
                    }
                };
                // What a reference argument through which stores may happen
                // points to, when that may hold a reference.
                // (A value whose type holds no reference, `self.len` or an
                // `Entity` read out of a borrowed row, passes no reference
                // to store through, nor one to store.)
                let plain_value = |a: &Operand| {
                    matches!(a, Operand::Copy(p)
                        if !self.may_hold_reference(&self.body.place_ty(p)))
                };
                let open = |a: &Operand| -> Option<Local> {
                    if plain_value(a) {
                        return None;
                    }
                    let r = roots(&mut std::iter::once(a)).first().copied()?;
                    let ty = self.body.local_ty(r);
                    (self.stores_through(ty)
                        && matches!(ty, Ty::Ref(_, inner) if self.may_hold_reference(inner)))
                    .then_some(r)
                };
                for (i, a) in args.iter().enumerate() {
                    if plain_value(a) {
                        continue;
                    }
                    let Some(r) = roots(&mut std::iter::once(a)).first().copied() else {
                        continue;
                    };
                    // (Or a reference in a field of a value put together
                    // here, `w.v` or `arr[0]`.)
                    let held = !opens(r)
                        && fields_of.contains_key(&r)
                        && matches!(a, Operand::Copy(p) if {
                            let ty = self.body.place_ty(p);
                            matches!(&ty, Ty::Ref(_, inner)
                                if self.stores_through(&ty) && self.may_hold_reference(inner))
                        });
                    if !held && !self.stores_through(self.body.local_ty(r)) {
                        continue;
                    }
                    let field = match a {
                        Operand::Copy(p) if p.local == r => match p.projection.first() {
                            Some(Projection::Field { name, .. }) => Some(name.as_str()),
                            _ => None,
                        },
                        _ => None,
                    };
                    // `mem::swap(&mut h, &mut c)`, `a.swap_with(&mut b)`:
                    // what's behind another such argument may be moved
                    // behind this one, whatever the references' own
                    // lifetimes say.
                    if open(a).is_some() {
                        for (j, b) in args.iter().enumerate() {
                            if j != i
                                && storable(j)
                                && let Some(s) = open(b)
                            {
                                exchange.push((r, s));
                            }
                        }
                    }
                    let stored: Vec<&Operand> = args
                        .iter()
                        .enumerate()
                        .filter(|(j, b)| {
                            *j != i
                                && stores.get(*j).copied().unwrap_or(true)
                                && storable(*j)
                                && !plain_value(b)
                        })
                        .map(|(_, a)| a)
                        .collect();
                    let from: Vec<Local> = roots(&mut stored.iter().copied());
                    if from.is_empty() {
                        continue;
                    }
                    // (A value read from behind a reference, `out.push(*w)`,
                    // brings only what its type can hold.)
                    let read: Vec<(Local, Ty)> = stored.iter().filter_map(|a| behind(a)).collect();
                    let plain: Vec<Local> =
                        roots(&mut stored.iter().copied().filter(|a| behind(a).is_none()));
                    let mut into = |h: Local, flows: &mut Vec<(Local, Vec<Local>)>| {
                        if !plain.is_empty() {
                            flows.push((h, plain.clone()));
                        }
                        for (w, ty) in &read {
                            reads.push((h, vec![*w], ty.clone()));
                        }
                    };
                    // `*r` outlives what's stored into it: so do the
                    // references `r` was made from and those it points
                    // through (`p` and `pp` for `&mut **ppp`), which hold it
                    // as long as they're used (`&mut T` is invariant in `T`).
                    for h in outlived_by_store(r, field) {
                        into(h, &mut flows);
                    }
                    if held {
                        continue;
                    }
                    match pointee.get(&r).copied() {
                        // (And into a cell the reference's loans borrow:
                        // `c.borrow_mut().push(&x)` stores into `c`.)
                        Some(target) => {
                            into(target, &mut flows);
                            blind.push((r, from, true));
                        }
                        // A reference made by a call: into what its loans
                        // borrow.
                        None => blind.push((r, from, false)),
                    }
                }
            }
            // A closure's call stores what it may through its captures
            // (`|| c.push(&a)`, capturing `&mut c` and `&a`): as such a store
            // where the closure was made from them. A closure passed to a
            // call (`run(|| c.push(&a))`, by value or reference) may be
            // called there: so is that call. What it stores from its
            // parameters (`it.for_each(|w| out.push(w.as_str()))`) may come
            // from any of the call's other arguments; what it reads from
            // behind them (`|x: &&str| out.push(*x)`), from what those
            // arguments point to (`behind_params`, once `calls` is known).
            // (With whether the closure is passed to the call and not kept
            // in its result.)
            type Called = (Local, u32, Vec<Ty>, Vec<Local>, bool);
            let mut called: Vec<Called> = Vec::new();
            let others = |args: &[Operand], i: usize| -> Vec<Local> {
                roots(
                    &mut args
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i)
                        .map(|(_, a)| a),
                )
            };
            let closure_root = |a: &Operand| -> Option<Local> {
                let f = roots(&mut std::iter::once(a)).first().copied()?;
                Some(pointee.get(&f).copied().unwrap_or(f))
            };
            if let Terminator::CallClosure {
                closure,
                generics,
                args,
                ..
            } = &block.terminator
                && let Some(f) = args.first().and_then(closure_root)
            {
                called.push((f, *closure, generics.clone(), others(args, 0), false));
                // Called right here, what it stores from one parameter into
                // another (`|x: &mut Vec<_>, y| x.push(y)`) goes from that
                // argument behind the other.
                for (into, what) in (self.env_stores)(*closure, generics) {
                    if let (Some(i), Some(j)) = (
                        env_stores::param_index(&into),
                        env_stores::param_index(&what),
                    ) {
                        let arg = |k: usize| roots(&mut args.get(k + 1).into_iter());
                        arg_stores.push((arg(j), arg(i)));
                    }
                }
            }
            let args: &[Operand] = match &block.terminator {
                Terminator::Call { args, .. }
                | Terminator::CallDyn { args, .. }
                | Terminator::CallPointer { args, .. }
                | Terminator::CallClosure { args, .. } => args,
                _ => &[],
            };
            for (i, a) in args.iter().enumerate() {
                if i == 0 && matches!(block.terminator, Terminator::CallClosure { .. }) {
                    continue;
                }
                let Operand::Copy(p) = a else { continue };
                let mut ty = self.body.place_ty(p);
                while let Ty::Ref(_, inner) = ty {
                    ty = *inner;
                }
                if let Ty::Closure(id, generics) = ty
                    && let Some(f) = closure_root(a)
                {
                    // (`it.map(|x| &a)` keeps the closure: what it returns
                    // goes to the adapter's consumer.)
                    let kept = block
                        .terminator
                        .dest()
                        .is_some_and(|d| mentions_closure(&self.body.place_ty(d), id));
                    called.push((f, id, generics, others(args, i), !kept));
                }
            }
            for (f, closure, generics, params, passed) in called {
                let captured = |name: &str| -> Vec<Local> {
                    fields_of
                        .get(&f)
                        .into_iter()
                        .flatten()
                        .filter(|(n, _)| n == name)
                        .map(|(_, l)| *l)
                        .collect()
                };
                for (into, what) in (self.env_stores)(closure, &generics) {
                    if what == env_stores::PARAM_TARGET {
                        if captured(&into).is_empty() {
                            continue;
                        }
                        behind_params.push((outlived_by_store(f, Some(&into)), params.clone()));
                        continue;
                    }
                    let from = if what == env_stores::PARAM {
                        params.clone()
                    } else if let Some(name) = what.strip_prefix('*') {
                        // (What a capture by reference holds, not its
                        // borrow: `names.push(*n)` for `n: &str`.)
                        captured(name)
                            .into_iter()
                            .map(|l| pointee.get(&l).copied().unwrap_or(l))
                            .collect()
                    } else {
                        captured(&what)
                    };
                    if from.is_empty() {
                        continue;
                    }
                    // Into a parameter: into what the call's other
                    // arguments may give it, conservatively (and what it
                    // returns, where the call may store it).
                    if into == env_stores::PARAM || (into == env_stores::RETURN && passed) {
                        arg_stores.push((from, params.clone()));
                        continue;
                    }
                    if captured(&into).is_empty() {
                        continue;
                    }
                    for h in outlived_by_store(f, Some(&into)) {
                        flows.push((h, from.clone()));
                    }
                }
            }
            if let Terminator::Call { args, dest, .. } = &block.terminator {
                // A shared owner made from a reference to one (`Rc::clone(&c)`,
                // `Rc::downgrade(&c)`, `w.upgrade()`) is the same value: what's
                // stored in either is in both.
                if self.has_shared_owner(&self.body.place_ty(dest)) {
                    for a in args {
                        if let Operand::Copy(p) = a
                            && p.projection.is_empty()
                            && let Ty::Ref(_, inner) = self.body.local_ty(p.local)
                            && self.has_shared_owner(inner)
                            && let Some(src) = pointee.get(&p.local).copied()
                        {
                            flows.push((dest.local, vec![src]));
                            flows.push((src, vec![dest.local]));
                        }
                    }
                }
                // A shared owner of a cell passed by value (`add(Rc::clone(&c),
                // &x)`) may keep what's passed beside it.
                for (i, a) in args.iter().enumerate() {
                    if let Operand::Copy(p) = a
                        && p.projection.is_empty()
                        && {
                            let ty = self.body.local_ty(p.local);
                            self.has_shared_owner(ty) && self.interior_mut(ty)
                        }
                    {
                        let from: Vec<Local> = args
                            .iter()
                            .enumerate()
                            .filter(|(j, _)| *j != i)
                            .flat_map(|(_, a)| roots(&mut std::iter::once(a)))
                            .collect();
                        if !from.is_empty() {
                            flows.push((p.local, from));
                        }
                    }
                }
            }
        }
        // A `&'a mut` put in a struct's field whose referent's type names
        // `'a` too (`v: &'a mut Vec<&'a i32>`): the borrow lasts as long as
        // what it points to is used, as rustc's lifetimes say.
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for Statement::Assign(dest, rvalue) in &block.statements {
                if let Rvalue::Aggregate(_, fields) = rvalue {
                    let ty = self.body.place_ty(dest);
                    for (name, op) in fields {
                        if let Operand::Copy(p) = op
                            && p.projection.is_empty()
                            && let Some(target) = pointee.get(&p.local)
                            && self.field_ties_borrow(&ty, name)
                        {
                            flows.push((*target, vec![p.local]));
                        }
                    }
                }
            }
        }
        // Stores into a call's arguments by a closure passed to it: through
        // each `&mut` argument, or the `&mut` references an argument was
        // made from by calls (`m.entry(k)` for `or_insert_with`'s `Entry`).
        for (from, args) in arg_stores {
            let mut seen: Vec<Local> = Vec::new();
            let mut todo = args;
            while let Some(x) = todo.pop() {
                if seen.contains(&x) || !self.may_hold_reference(self.body.local_ty(x)) {
                    continue;
                }
                seen.push(x);
                if opens(x) {
                    for h in outlived_by_store(x, None) {
                        flows.push((h, from.clone()));
                    }
                } else if !matches!(self.body.local_ty(x), Ty::Ref(..)) {
                    todo.extend(
                        calls
                            .iter()
                            .filter(|(d, _)| *d == x)
                            .flat_map(|(_, f)| f.iter().copied()),
                    );
                }
            }
        }
        // What the values a closure's parameters may be given point to: the
        // locals the call's other arguments were borrowed or made from
        // (`words` for `words.iter()`), not their borrows.
        for (holders, params) in behind_params {
            let mut from: Vec<Local> = Vec::new();
            let mut seen: Vec<Local> = Vec::new();
            let mut todo = params;
            while let Some(x) = todo.pop() {
                if seen.contains(&x) {
                    continue;
                }
                seen.push(x);
                if let Some(p) = pointee.get(&x) {
                    from.push(*p);
                    continue;
                }
                let before = todo.len();
                todo.extend(reborrows.iter().filter(|(d, _)| *d == x).map(|(_, r)| *r));
                todo.extend(
                    calls
                        .iter()
                        .filter(|(d, _)| *d == x)
                        .flat_map(|(_, f)| f.iter().copied()),
                );
                if todo.len() == before {
                    from.push(x);
                }
            }
            if !from.is_empty() {
                for h in holders {
                    flows.push((h, from.clone()));
                }
            }
        }
        // A loan can only be held by a value whose type can contain a
        // reference (`describe(&sq)` returning `i32` holds nothing).
        // (Or a `Vec` view, which holds its reference's.)
        flows.retain(|(dest, _)| {
            self.may_hold_reference(self.body.local_ty(*dest)) || views.contains(dest)
        });
        calls.retain(|(dest, _)| self.may_hold_reference(self.body.local_ty(*dest)));
        reads.retain(|(dest, _, _)| self.may_hold_reference(self.body.local_ty(*dest)));
        // Whether each call's result may hold each loan.
        let targets: Vec<Ty> = loans.iter().map(|l| self.body.place_ty(&l.place)).collect();
        let holds: Vec<Vec<bool>> = calls
            .iter()
            .map(|(dest, _)| {
                let ty = self.body.local_ty(*dest);
                targets.iter().map(|t| self.may_point_into(ty, t)).collect()
            })
            .collect();
        let read_holds: Vec<Vec<bool>> = reads
            .iter()
            .map(|(_, _, ty)| targets.iter().map(|t| self.may_point_into(ty, t)).collect())
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (l, set) in carriers.iter_mut().enumerate() {
                let typed = calls
                    .iter()
                    .zip(&holds)
                    .filter(|(_, holds)| holds[l])
                    .map(|(flow, _)| flow);
                let read = reads
                    .iter()
                    .zip(&read_holds)
                    .filter(|(_, holds)| holds[l])
                    .map(|((dest, from, _), _)| (*dest, from));
                for (dest, from) in flows.iter().chain(typed).map(|(d, f)| (*d, f)).chain(read) {
                    if !set.contains(&dest) && from.iter().any(|f| set.contains(f)) {
                        set.insert(dest);
                        changed = true;
                    }
                }
            }
            for (r, from, cells) in &blind {
                let targets: Vec<Local> = loans
                    .iter()
                    .zip(&carriers)
                    .filter(|(_, set)| set.contains(r))
                    .map(|(loan, _)| loan.place.local)
                    .filter(|t| {
                        let ty = self.body.local_ty(*t);
                        self.may_hold_reference(ty) && (!cells || self.interior_mut(ty))
                    })
                    .collect();
                for set in carriers.iter_mut() {
                    if from.iter().any(|f| set.contains(f)) {
                        for t in &targets {
                            changed |= set.insert(*t);
                        }
                    }
                }
            }
            // What a reference points to: the local it was made from, or
            // else the places of the loans it holds.
            let behind = |r: Local, carriers: &[HashSet<Local>]| -> Vec<Local> {
                match pointee.get(&r) {
                    Some(p) => vec![*p],
                    None => loans
                        .iter()
                        .zip(carriers)
                        .filter(|(_, set)| set.contains(&r))
                        .map(|(loan, _)| loan.place.local)
                        .filter(|t| self.may_hold_reference(self.body.local_ty(*t)))
                        .collect(),
                }
            };
            for (r, s) in &exchange {
                let into = behind(*r, &carriers);
                let from = behind(*s, &carriers);
                for (set, target) in carriers.iter_mut().zip(&targets) {
                    if from.iter().any(|f| set.contains(f)) {
                        for t in &into {
                            if self.may_point_into(self.body.local_ty(*t), target) {
                                changed |= set.insert(*t);
                            }
                        }
                    }
                }
            }
        }
        carriers
    }

    /// Whether `.clone()` works on a value of this type: the library's
    /// collections and text, and types deriving `Clone`.
    fn cloneable(&self, ty: &Ty) -> bool {
        use oxeon_types::LangItem;
        match ty {
            Ty::Adt(d, args) => {
                ([
                    LangItem::String,
                    LangItem::Vec,
                    LangItem::Box,
                    LangItem::HashMap,
                    LangItem::HashSet,
                    LangItem::Option,
                    LangItem::Result,
                ]
                .iter()
                .any(|l| self.res.lang(*l) == Some(*d))
                    && args
                        .iter()
                        .all(|a| self.cloneable(a) || self.is_copy_like(a)))
                    || self.res.clone_types.contains(d)
            }
            Ty::Tuple(ts) => ts.iter().all(|t| self.cloneable(t) || self.is_copy_like(t)),
            _ => false,
        }
    }

    /// Whether `def` is the standard library's (a program can't derive
    /// on it).
    fn in_library(&self, def: oxeon_types::DefId) -> bool {
        let mut at = Some(def);
        while let Some(d) = at {
            if self.res.def(d).name == "__oxeon_lib" {
                return true;
            }
            at = self.res.def(d).parent;
        }
        false
    }

    /// Numbers, `bool`, `char` and shared references, which copy.
    fn is_copy_like(&self, ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Ref(false, _)
        )
    }

    /// Whether what's passed beside an argument of type `ty` may be stored
    /// through it: a `&mut`, or a `&` to a cell that may hold a borrow
    /// (`&Cell<Option<&mut String>>`).
    fn stores_through(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Ref(true, _) => true,
            Ty::Ref(false, inner) => self.interior_mut(inner) && self.may_hold_reference(inner),
            _ => false,
        }
    }

    /// Whether a type may hold a reference other than through a type
    /// parameter: what a closure bound's return type (`Option<T>`) can
    /// borrow from the bound's arguments, whose lifetimes `T` can't name
    /// (unless a bound gives `T` from a borrow: `F: FnOnce(&'a mut i32) ->
    /// T`).
    fn may_hold_reference_besides_params(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Param(d) => self.types.borrow_params.contains(d),
            Ty::Tuple(ts) => ts.iter().any(|t| self.may_hold_reference_besides_params(t)),
            Ty::Adt(d, ts) => {
                self.types.adt_lifetimes.contains(d)
                    || ts.iter().any(|t| self.may_hold_reference_besides_params(t))
                    || self.fields_hold_reference(*d, &mut HashSet::default())
            }
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) | Ty::Box(t) => {
                self.may_hold_reference_besides_params(t)
            }
            other => self.may_hold_reference(other),
        }
    }

    /// Whether a value of this type can contain a reference.
    fn may_hold_reference(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Ref(..) | Ty::Param(_) | Ty::Unknown | Ty::Infer(_) => true,
            // `dyn Trait` behind a `Box` (or `Rc`, `Arc`) is `'static`: it
            // holds no borrow (making one checks that), unless it names a
            // lifetime (`dyn FnMut() + 'a`). Behind a reference, the
            // reference holds it.
            Ty::Dyn(_, _, auto) => auto.borrows(),
            Ty::Tuple(ts) => ts.iter().any(|t| self.may_hold_reference(t)),
            // A lifetime parameter (`Iter<'a, T>`, `Windows<'a, T>`, which
            // hold only an address), its type arguments, and fields of its
            // own that are references.
            Ty::Adt(d, ts) => {
                self.types.adt_lifetimes.contains(d)
                    || ts.iter().any(|t| self.may_hold_reference(t))
                    || self.fields_hold_reference(*d, &mut HashSet::default())
            }
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) | Ty::Box(t) => {
                self.may_hold_reference(t)
            }
            Ty::Closure(id, args) => self.types.closures.get(id).is_none_or(|c| {
                let map = c
                    .generics
                    .iter()
                    .copied()
                    .zip(args.iter().cloned())
                    .collect();
                c.captures
                    .iter()
                    .any(|cap| self.may_hold_reference(&cap.stored_ty().subst(&map)))
            }),
            Ty::Query(..) => true,
            Ty::Assoc(..) => match self.types.normalize(ty) {
                Ty::Assoc(..) => self.assoc_of_borrow_param(ty),
                t => self.may_hold_reference(&t),
            },
            _ => false,
        }
    }

    /// Whether `ty` has a shared owner in it (`Rc`, `Arc`, or a `Weak` of
    /// one): copies of it share their value.
    fn has_shared_owner(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Adt(d, ts) => {
                (matches!(self.res.def(*d).name.as_str(), "Rc" | "Arc" | "Weak")
                    && self.in_library(*d))
                    || ts.iter().any(|t| self.has_shared_owner(t))
            }
            Ty::Tuple(ts) => ts.iter().any(|t| self.has_shared_owner(t)),
            _ => false,
        }
    }

    /// Whether `ty` is an associated type of a type parameter a bound ties
    /// to a lifetime (`T::Out` for `T: Mk<'a>`): a value of it may hold a
    /// borrow with that lifetime, as one a bound makes may (see
    /// [`oxeon_types::TypeckResults::borrow_params`]).
    fn assoc_of_borrow_param(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Assoc(base, _) => match &**base {
                Ty::Param(d) => self.types.borrow_params.contains(d),
                inner => self.assoc_of_borrow_param(inner),
            },
            _ => false,
        }
    }

    /// Whether `place` is in a field, declared with a reference in it, of
    /// a type without a lifetime parameter: one that holds only `'static`
    /// references (`(*keep).0` for `struct Keep(Option<&'static Text>)`).
    fn static_field_in(&self, place: &Place) -> bool {
        let mut ty = self.body.local_ty(place.local).clone();
        let mut variant = None;
        for proj in &place.projection {
            match proj {
                Projection::Deref => match ty {
                    Ty::Ref(_, t) | Ty::Box(t) => ty = *t,
                    _ => return false,
                },
                Projection::Downcast(v) => variant = Some(*v),
                Projection::Field { name, ty: field_ty } => {
                    if let Ty::Adt(d, _) = &ty
                        && !self.types.adt_lifetimes.contains(d)
                        && self
                            .declared_fields(*d, variant)
                            .any(|(n, t)| n == name && mentions_reference(t))
                    {
                        return true;
                    }
                    ty = field_ty.clone();
                    variant = None;
                }
            }
        }
        false
    }

    /// The fields declared with a reference in them of the struct or
    /// variant `kind` builds, when its type has no lifetime parameter (so
    /// they hold only `'static` references).
    fn static_ref_fields(&self, kind: &crate::AggregateKind) -> Vec<&String> {
        let (def, variant) = match kind {
            crate::AggregateKind::Struct(d) => (*d, None),
            crate::AggregateKind::Variant(v, _) => match self.adts.variants.get(v) {
                Some((e, _)) => (*e, Some(*v)),
                None => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        if self.types.adt_lifetimes.contains(&def) {
            return Vec::new();
        }
        self.declared_fields(def, variant)
            .filter(|(_, t)| mentions_reference(t))
            .map(|(n, _)| n)
            .collect()
    }

    /// The fields of struct `def` as declared, or of its variant `variant`
    /// (all its variants' when not known) for an enum.
    fn declared_fields(
        &self,
        def: oxeon_types::DefId,
        variant: Option<oxeon_types::DefId>,
    ) -> impl Iterator<Item = (&String, &Ty)> {
        let structs = self.adts.structs.get(&def).into_iter().flatten();
        let enums = self
            .adts
            .enums
            .get(&def)
            .into_iter()
            .flatten()
            .filter(move |(v, _)| variant.is_none_or(|w| w == *v))
            .flat_map(|(_, fs)| fs.iter());
        structs.chain(enums).map(|(n, t)| (n, t))
    }

    /// Whether a struct's or enum's fields (not its type parameters, which
    /// [`Self::may_hold_reference`] checks as arguments) hold a reference.
    fn fields_hold_reference(
        &self,
        def: oxeon_types::DefId,
        seen: &mut HashSet<oxeon_types::DefId>,
    ) -> bool {
        if !seen.insert(def) {
            return false;
        }
        let mut fields: Vec<&Ty> = Vec::new();
        if let Some(list) = self.adts.structs.get(&def) {
            fields.extend(list.iter().map(|(_, t)| t));
        }
        if let Some(variants) = self.adts.enums.get(&def) {
            fields.extend(
                variants
                    .iter()
                    .flat_map(|(_, list)| list.iter().map(|(_, t)| t)),
            );
        }
        fields
            .into_iter()
            .any(|t| self.field_holds_reference(t, seen))
    }

    /// Whether a field of a type with no lifetime parameter holds a
    /// borrow. Its references and `dyn` values are `'static` (a reference
    /// in a field needs a lifetime, E0106), so they don't; a type of its
    /// own with a lifetime parameter may.
    fn field_holds_reference(&self, ty: &Ty, seen: &mut HashSet<oxeon_types::DefId>) -> bool {
        match ty {
            Ty::Ref(..) | Ty::Dyn(..) => false,
            Ty::Tuple(ts) => ts.iter().any(|t| self.field_holds_reference(t, seen)),
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Box(t) => self.field_holds_reference(t, seen),
            Ty::Adt(d, ts) => {
                self.types.adt_lifetimes.contains(d)
                    || ts.iter().any(|t| self.field_holds_reference(t, seen))
                    || self.fields_hold_reference(*d, seen)
            }
            _ => false,
        }
    }

    /// The uses of locals no access shows, by position: a value whose drop
    /// uses its borrows ([`Self::drop_uses_borrows`]) is used where it's
    /// dropped (its scope's end) or overwritten (its old value is dropped),
    /// if it may hold a value there; and what a reference parameter points
    /// to outlives the function, so what's stored through one
    /// ([`Self::stores_through`]) is used as it returns.
    fn hidden_uses(
        &self,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
    ) -> HashMap<Loc, Vec<Local>> {
        let mut out: HashMap<Loc, Vec<Local>> = HashMap::default();
        let params: Vec<Local> = (1..=self.body.arg_count)
            .map(|i| Local(i as u32))
            .filter(|l| {
                let ty = self.body.local_ty(*l);
                self.stores_through(ty)
                    && matches!(ty, Ty::Ref(_, inner) if self.may_hold_reference(inner))
            })
            .collect();
        let dropped: Vec<Local> = (0..self.body.locals.len())
            .map(|i| Local(i as u32))
            .filter(|l| *l != Local::RETURN && self.drop_uses_borrows(self.body.local_ty(*l)))
            .collect();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if reachable[b] && matches!(block.terminator, Terminator::Return) {
                out.entry((b, block.statements.len()))
                    .or_default()
                    .extend(params.iter().copied());
            }
        }
        if dropped.is_empty() {
            return out;
        }
        // Where each of `dropped` may hold a value: assigned, and not moved
        // out of in whole or dropped since.
        let n = self.body.blocks.len();
        let mut entry: Vec<Option<HashSet<Local>>> = vec![None; n];
        entry[0] = Some(
            dropped
                .iter()
                .copied()
                .filter(|l| l.index() <= self.body.arg_count)
                .collect(),
        );
        // Where a variable's scope ends: one lowering doesn't drop (`o:
        // T::Out`, whose type isn't known to need it) is used there all the
        // same, as rustc drops it.
        let mut ends: HashMap<Loc, Vec<Local>> = HashMap::default();
        for (local, block, at, _) in &self.body.dead {
            if dropped.contains(local) {
                ends.entry((block.index(), *at)).or_default().push(*local);
            }
        }
        let step = |b: usize,
                    i: usize,
                    init: &mut HashSet<Local>,
                    out: Option<&mut HashMap<Loc, Vec<Local>>>| {
            let block = &self.body.blocks[b];
            let mut uses = Vec::new();
            for l in ends.get(&(b, i)).into_iter().flatten() {
                if init.remove(l) {
                    uses.push(*l);
                }
            }
            for a in accesses.get(&(b, i)).into_iter().flatten() {
                if !dropped.contains(&a.place.local) {
                    continue;
                }
                match a.kind {
                    AccessKind::Write if a.place.projection.is_empty() => {
                        if init.contains(&a.place.local) {
                            uses.push(a.place.local);
                        }
                        init.insert(a.place.local);
                    }
                    AccessKind::Write => {
                        init.insert(a.place.local);
                    }
                    AccessKind::Borrow { .. }
                        if block.info.get(i).map(|info| info.kind) == Some(StatementKind::Fill) =>
                    {
                        init.insert(a.place.local);
                    }
                    // Only a move of the whole value: what's left after a
                    // part moves is still dropped, as rustc drops it (and
                    // rustc counts it as dropped even after every part
                    // moved out).
                    AccessKind::Move if a.place.projection.is_empty() => {
                        init.remove(&a.place.local);
                    }
                    _ => {}
                }
            }
            if i == block.statements.len()
                && let Terminator::Drop { place, .. } = &block.terminator
                && dropped.contains(&place.local)
                && init.remove(&place.local)
            {
                uses.push(place.local);
            }
            if let Some(out) = out
                && !uses.is_empty()
            {
                out.entry((b, i)).or_default().extend(uses);
            }
        };
        let mut todo = vec![0];
        while let Some(b) = todo.pop() {
            let mut init = entry[b].clone().unwrap_or_default();
            for i in 0..=self.body.blocks[b].statements.len() {
                step(b, i, &mut init, None);
            }
            for s in self.body.blocks[b].terminator.successors() {
                let s = s.index();
                let changed = match &mut entry[s] {
                    Some(old) => {
                        let before = old.len();
                        old.extend(init.iter().copied());
                        old.len() != before
                    }
                    none => {
                        *none = Some(init.clone());
                        true
                    }
                };
                if changed && !todo.contains(&s) {
                    todo.push(s);
                }
            }
        }
        for b in 0..n {
            let Some(mut init) = entry[b].clone().filter(|_| reachable[b]) else {
                continue;
            };
            for i in 0..=self.body.blocks[b].statements.len() {
                step(b, i, &mut init, Some(&mut out));
            }
        }
        out
    }

    /// The locals that may still be used after each position.
    fn liveness(
        &self,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
    ) -> HashMap<Loc, HashSet<Local>> {
        let n = self.body.blocks.len();
        let hidden = self.hidden_uses(reachable, accesses);
        let mut live_in: Vec<HashSet<Local>> = vec![HashSet::default(); n];
        let mut after: HashMap<Loc, HashSet<Local>> = HashMap::default();
        let mut changed = true;
        while changed {
            changed = false;
            for b in (0..n).rev() {
                if !reachable[b] {
                    continue;
                }
                let block = &self.body.blocks[b];
                let mut live: HashSet<Local> = HashSet::default();
                for s in block.terminator.successors() {
                    live.extend(live_in[s.index()].iter().copied());
                }
                for i in (0..=block.statements.len()).rev() {
                    after.insert((b, i), live.clone());
                    let fill = block.info.get(i).map(|info| info.kind) == Some(StatementKind::Fill);
                    for a in accesses.get(&(b, i)).into_iter().flatten().rev() {
                        match a.kind {
                            // Assigning a whole local ends its old value, as
                            // does borrowing it to fill it anew.
                            AccessKind::Write if a.place.projection.is_empty() => {
                                live.remove(&a.place.local);
                            }
                            AccessKind::Borrow { .. } if fill && a.place.projection.is_empty() => {
                                live.remove(&a.place.local);
                            }
                            _ => {
                                live.insert(a.place.local);
                            }
                        }
                    }
                    live.extend(hidden.get(&(b, i)).into_iter().flatten().copied());
                }
                if live != live_in[b] {
                    live_in[b] = live;
                    changed = true;
                }
            }
        }
        after
    }
}

/// Whether `a` is `b` or contains it (`p` and `p.x`).
fn is_prefix(a: &Place, b: &Place) -> bool {
    if a.local != b.local {
        return false;
    }
    let (a, b) = (fields(a), fields(b));
    a.len() <= b.len() && a.iter().zip(&b).all(|(x, y)| x == y)
}

/// Whether two places share memory: one contains the other. `p.x` and
/// `p.y` don't.
fn overlaps(a: &Place, b: &Place) -> bool {
    is_prefix(a, b) || is_prefix(b, a)
}

/// A place's projections, without downcasts (a variant's fields are where
/// the enum is).
fn fields(p: &Place) -> Vec<&Projection> {
    p.projection
        .iter()
        .filter(|p| !matches!(p, Projection::Downcast(_)))
        .collect()
}

/// Whether `ty`, as declared, has a reference in it (`Option<&'static T>`).
fn mentions_reference(ty: &Ty) -> bool {
    match ty {
        Ty::Ref(..) => true,
        Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().any(mentions_reference),
        Ty::Array(t, _) | Ty::Slice(t) | Ty::Box(t) => mentions_reference(t),
        _ => false,
    }
}

/// Whether a value of type `ty` may contain the closure `id` (`Map<I, F>`
/// keeps the `F` it's given).
fn mentions_closure(ty: &Ty, id: u32) -> bool {
    match ty {
        Ty::Closure(c, ts) => *c == id || ts.iter().any(|t| mentions_closure(t, id)),
        Ty::Tuple(ts) | Ty::Adt(_, ts) | Ty::Dyn(_, ts, _) => {
            ts.iter().any(|t| mentions_closure(t, id))
        }
        Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
            mentions_closure(t, id)
        }
        _ => false,
    }
}
