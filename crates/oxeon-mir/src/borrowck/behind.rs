//! Borrows of places behind a `&mut` (`&mut self.x`, `&mut *r`, `r` passed
//! to a call), and what else is done with those places while they last.
//!
//! [`Checker::check_borrows`] follows the borrows of a function's own
//! variables; here are those of what its `&mut` references point to. What
//! holds each loan is followed forward through the body, position by
//! position, so a cursor (`cur = &mut n.next`) lets go of what it held when
//! it's assigned, and a loan of `*r` ends when `r` points elsewhere.
//!
//! A local holds a loan at a **level**: how many references are around the
//! one that borrows (`&mut self.it` holds its own borrow at level 0, and
//! what the iterator behind it borrows at level 1). Reading through a
//! reference takes one level off, which tells `self.it.next()`'s result
//! (`Option<&'a T>`, what the iterator borrows) from a borrow of `self.it`.
//!
//! Borrows made through a shared reference aren't loans here: nothing can
//! be changed through one but a cell's contents, and those are reached by
//! method calls (`c.set(x)`), whose arguments' loans a `&Cell<..>` argument
//! may store (see `stores_through`).

use std::cell::RefCell;

use oxeon_types::Ty;
use oxeon_types::fast::{HashMap, HashSet};

use oxeon_diagnostics::{Diagnostic, Span};

use super::{Access, AccessKind, Checker, Loc, fields, is_prefix};
use crate::{
    AggregateKind, Intrinsic, Local, Operand, Place, Projection, Rvalue, Statement, StatementKind,
    Terminator,
};

/// How many loans are followed at once: three levels of them in a `u128`.
const LANE: usize = 42;
const ONE: u128 = (1 << LANE) - 1;

/// The loans a value holds, a bit for each at each level (0, 1, and 2 for
/// any deeper).
type Held = u128;

fn level(v: Held, i: usize) -> Held {
    (v >> (LANE * i.min(2))) & ONE
}

/// What's read through a reference holding `v`.
fn down(v: Held) -> Held {
    (v >> LANE) | (level(v, 2) << (2 * LANE))
}

/// A reference to something holding `v` (its own borrow aside).
fn up(v: Held) -> Held {
    ((v << LANE) & ((ONE << LANE) | (ONE << (2 * LANE)))) | (level(v, 2) << (2 * LANE))
}

/// The loans in `v`, at any level.
fn any(v: Held) -> u128 {
    level(v, 0) | level(v, 1) | level(v, 2)
}

/// `loans` at every level.
fn lanes(loans: u128) -> Held {
    loans | (loans << LANE) | (loans << (2 * LANE))
}

struct Loan {
    place: Place,
    mutable: bool,
    /// The temporary of a method call's receiver: until it's used, only
    /// the borrow's place is reserved (Rust's two-phase borrows).
    reserved: Option<Local>,
    span: Span,
    at: Loc,
    /// The operand that reborrows (`r` in `f(r)`), or `None` for a `&` or
    /// `&mut` of a place.
    operand: Option<usize>,
    /// Of a variable that is (or holds) a `&mut`, not of what it points
    /// to: only uses through that reference are checked here.
    of_variable: bool,
    /// A closure's capture (`|| self.v.push(1)`).
    capture: bool,
}

/// A use of a place, as a loan of it sees it.
struct Use {
    at: Loc,
    place: Place,
    kind: AccessKind,
    span: Span,
    /// Which of a call's arguments it is.
    operand: Option<usize>,
    /// When what it borrows is taken by the call itself: every other
    /// argument still holds its loans then.
    at_call: bool,
    /// The receiver's temporary this use ends the reservation of.
    activates: Option<Local>,
    /// A closure's capture (`|| self.v.push(1)`).
    capture: bool,
}

/// A variable, or its first field: the parts of a tuple or a struct hold
/// their loans apart.
type Key = (Local, Option<String>);
type State = HashMap<Key, Held>;

/// The loans being followed, and what's known of them.
struct Flow<'a> {
    loans: &'a [Loan],
    targets: Vec<Ty>,
    /// By position (and operand): the loans made there.
    made: HashMap<(Loc, Option<usize>), Vec<usize>>,
    /// What each local was made from, for stores through it.
    sources: HashMap<Local, Vec<Local>>,
    /// Which loans a value of a type may hold.
    masks: RefCell<HashMap<Ty, Held>>,
}

impl Checker<'_> {
    pub(super) fn check_behind_mut(
        &mut self,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
        live: &mut Option<HashMap<Loc, HashSet<Local>>>,
    ) {
        let mut loans = self.loans_behind_mut(reachable);
        if loans.is_empty() {
            return;
        }
        let roots: HashSet<Local> = loans.iter().map(|l| l.place.local).collect();
        let uses = self.uses_behind_mut(reachable, accesses, &roots, &loans);
        // Most borrows are of something nothing else uses while they could
        // last: only the others are followed.
        let after_block = self.blocks_after();
        let reaches =
            |at: Loc, loc: Loc| (at.0 == loc.0 && loc.1 >= at.1) || after_block[at.0][loc.0];
        loans.retain(|loan| {
            uses.iter().any(|u| {
                u.place.local == loan.place.local
                    && reaches(loan.at, u.at)
                    && self.conflicts(loan, u)
                    && (u.at != loan.at || u.at_call || after_block[loan.at.0][loan.at.0])
            })
        });
        if loans.is_empty() {
            return;
        }
        let live = live.get_or_insert_with(|| self.liveness(reachable, accesses));
        let sources = self.sources(reachable);
        let mut errors = Vec::new();
        for chunk in loans.chunks(LANE) {
            self.follow(
                chunk,
                &uses,
                &sources,
                live,
                reachable,
                accesses,
                &mut errors,
            );
        }
        errors.sort_by_key(|(at, _)| *at);
        // (One error a span: `x += 1` reads and writes `x`.)
        let mut spans: HashSet<u32> = self.errors.iter().map(|e| e.span.start).collect();
        for (_, e) in errors {
            if spans.insert(e.span.start) {
                self.error(e);
            }
        }
    }

    /// The blocks reachable from each block's successors.
    pub(super) fn blocks_after(&self) -> Vec<Vec<bool>> {
        let n = self.body.blocks.len();
        let mut after = vec![vec![false; n]; n];
        for (b, seen) in after.iter_mut().enumerate() {
            let next = |b: usize| {
                let s = self.body.blocks[b].terminator.successors();
                s.iter().map(|s| s.index()).collect::<Vec<_>>()
            };
            let mut todo = next(b);
            while let Some(x) = todo.pop() {
                if !seen[x] {
                    seen[x] = true;
                    todo.extend(next(x));
                }
            }
        }
        after
    }

    /// Whether `local` is one a program names (or a closure's captures):
    /// lowering's temporaries are used only as it means to.
    fn named(&self, local: Local) -> bool {
        match &self.body.locals[local.index()].name {
            Some(n) => !n.starts_with("static "),
            None => self.body.env == Some(local),
        }
    }

    /// The type of each reference (not a `Box`) `place` goes through:
    /// whether it's `&mut`, and how much of the path is before it.
    fn derefs(&self, place: &Place) -> Vec<(bool, usize)> {
        if !place.projection.contains(&Projection::Deref) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, p) in place.projection.iter().enumerate() {
            if *p == Projection::Deref {
                let prefix = Place {
                    local: place.local,
                    projection: place.projection[..i].to_vec(),
                };
                match self.body.place_ty(&prefix) {
                    Ty::Ref(mutable, _) => out.push((mutable, i)),
                    Ty::Box(_) => {}
                    // Nothing to say about it: as a shared reference.
                    _ => out.push((false, i)),
                }
            }
        }
        out
    }

    /// The `&mut` an operand passes on, as what it points to: using `r` as
    /// a value reborrows (or moves) it.
    fn passed_on(&self, op: &Operand) -> Option<Place> {
        let Operand::Copy(p) = op else { return None };
        if !self.named(p.local) || !matches!(self.body.place_ty(p), Ty::Ref(true, _)) {
            return None;
        }
        let mut place = p.clone();
        place.projection.push(Projection::Deref);
        self.derefs(&place)
            .iter()
            .all(|(mutable, _)| *mutable)
            .then_some(place)
    }

    /// Whether argument `i` of a call is taken as a `&T`.
    fn taken_shared(&self, terminator: &Terminator, i: usize) -> bool {
        match terminator {
            Terminator::Call { func, .. } => self
                .types
                .shared_params
                .get(func)
                .is_some_and(|s| s.get(i).copied().unwrap_or(false)),
            _ => false,
        }
    }

    fn loans_behind_mut(&self, reachable: &[bool]) -> Vec<Loan> {
        let mut loans = Vec::new();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            let captured = captured(block);
            for (i, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate() {
                let info = block.info[i];
                let capture = captured.contains(&dest.local);
                let mut push =
                    |place: Place, mutable: bool, operand: Option<usize>, of_variable: bool| {
                        loans.push(Loan {
                            place,
                            mutable,
                            reserved: (info.kind == StatementKind::TwoPhaseBorrow
                                || (operand.is_some() && !self.named(dest.local)))
                            .then_some(dest.local)
                            .filter(|_| dest.projection.is_empty()),
                            span: info.span,
                            at: (b, i),
                            operand,
                            of_variable,
                            capture,
                        })
                    };
                if let Rvalue::Ref(mutable, place) = rvalue {
                    if info.kind == StatementKind::View || !self.named(place.local) {
                        continue;
                    }
                    let derefs = self.derefs(place);
                    if derefs.iter().any(|(m, _)| !m) {
                        continue;
                    }
                    let of_variable = derefs.is_empty();
                    if !of_variable || has_mut(&self.body.place_ty(place)) {
                        push(place.clone(), *mutable, None, of_variable);
                    }
                } else {
                    let shared = matches!(self.body.place_ty(dest), Ty::Ref(false, _));
                    for (k, op) in operands(rvalue).into_iter().enumerate() {
                        if let Some(place) = self.passed_on(op) {
                            push(place, !shared, Some(k), false);
                        }
                    }
                }
            }
            for (k, op) in call_args(&block.terminator).iter().enumerate() {
                if let Some(place) = self.passed_on(op) {
                    loans.push(Loan {
                        place,
                        mutable: !self.taken_shared(&block.terminator, k),
                        reserved: None,
                        span: block.terminator_span,
                        at: (b, block.statements.len()),
                        operand: Some(k),
                        of_variable: false,
                        capture: false,
                    });
                }
            }
        }
        loans
    }

    /// The uses of places in `roots`' variables, and where a reserved
    /// receiver's borrow begins.
    fn uses_behind_mut(
        &self,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
        roots: &HashSet<Local>,
        loans: &[Loan],
    ) -> Vec<Use> {
        let mut uses = Vec::new();
        let reserved: HashMap<Local, &Loan> = loans
            .iter()
            .filter(|l| l.operand.is_none())
            .filter_map(|l| Some((l.reserved?, l)))
            .collect();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            let captured = captured(block);
            let end = block.statements.len();
            for i in 0..=end {
                let at = (b, i);
                let statement = block.statements.get(i);
                let args = if i == end {
                    call_args(&block.terminator)
                } else {
                    &[]
                };
                for a in accesses.get(&at).into_iter().flatten() {
                    if !roots.contains(&a.place.local) {
                        continue;
                    }
                    let operand = args
                        .iter()
                        .position(|op| matches!(op, Operand::Copy(p) if *p == a.place))
                        .filter(|_| a.kind != AccessKind::Write);
                    let mut u = Use {
                        at,
                        place: a.place.clone(),
                        kind: a.kind,
                        span: a.span,
                        operand,
                        at_call: operand.is_some()
                            && matches!(a.kind, AccessKind::Borrow { mutable: true, .. }),
                        activates: None,
                        capture: matches!(statement, Some(Statement::Assign(d, Rvalue::Ref(..))) if captured.contains(&d.local)),
                    };
                    // `r` as a value: `&mut *r`, or a move of it.
                    let passed = matches!(a.kind, AccessKind::Read | AccessKind::Move)
                        && match statement {
                            Some(Statement::Assign(_, rvalue)) => !operands(rvalue).is_empty(),
                            None => operand.is_some(),
                        };
                    if passed && let Some(place) = self.passed_on(&Operand::Copy(a.place.clone())) {
                        let (shared, moved) = match statement {
                            Some(Statement::Assign(dest, _)) => (
                                matches!(self.body.place_ty(dest), Ty::Ref(false, _)),
                                block.info[i].kind == StatementKind::Binding,
                            ),
                            None => (
                                self.taken_shared(&block.terminator, operand.unwrap_or(0)),
                                false,
                            ),
                        };
                        u.place = place;
                        u.at_call = operand.is_some();
                        u.kind = if moved && !shared {
                            AccessKind::Move
                        } else {
                            AccessKind::Borrow {
                                mutable: !shared,
                                two_phase: false,
                            }
                        };
                    }
                    uses.push(u);
                }
                for (k, op) in args.iter().enumerate() {
                    if let Operand::Copy(p) = op
                        && p.projection.is_empty()
                        && let Some(loan) = reserved.get(&p.local)
                    {
                        uses.push(Use {
                            at,
                            place: loan.place.clone(),
                            kind: AccessKind::Borrow {
                                mutable: true,
                                two_phase: false,
                            },
                            span: loan.span,
                            operand: Some(k),
                            at_call: true,
                            activates: Some(p.local),
                            capture: false,
                        });
                    }
                }
            }
        }
        uses
    }

    /// Whether `u` can't happen while `loan` lasts.
    fn conflicts(&self, loan: &Loan, u: &Use) -> bool {
        let through = || !self.derefs(&u.place).is_empty();
        if loan.of_variable && (u.activates.is_some() || !through()) {
            return false;
        }
        // (The variable's own checks see `r` used as a value while it's
        // borrowed `&mut`.)
        if loan.of_variable
            && loan.mutable
            && u.operand.is_some()
            && u.place.projection.last() == Some(&Projection::Deref)
        {
            return false;
        }
        let changes = match u.kind {
            AccessKind::Read => false,
            // A receiver's borrow only reads until the call.
            AccessKind::Borrow {
                two_phase: true, ..
            } => false,
            AccessKind::Borrow { mutable, .. } => mutable,
            AccessKind::Move | AccessKind::Write => true,
        };
        if !loan.mutable && !changes {
            return false;
        }
        if is_prefix(&loan.place, &u.place) {
            return true;
        }
        // A part of `u.place` is borrowed: `r = ..` leaves what `*r` was as
        // it is.
        is_prefix(&u.place, &loan.place)
            && (u.kind != AccessKind::Write
                || self.derefs(&loan.place).len() == self.derefs(&u.place).len())
    }

    /// What each local's value was made from.
    fn sources(&self, reachable: &[bool]) -> HashMap<Local, Vec<Local>> {
        let mut out: HashMap<Local, Vec<Local>> = HashMap::default();
        let mut add = |dest: &Place, from: Local| {
            if dest.local != from {
                let list = out.entry(dest.local).or_default();
                if !list.contains(&from) {
                    list.push(from);
                }
            }
        };
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for Statement::Assign(dest, rvalue) in &block.statements {
                if !self.may_hold_reference(self.body.local_ty(dest.local)) {
                    continue;
                }
                if let Rvalue::Ref(_, place) = rvalue {
                    add(dest, place.local);
                }
                for op in operands(rvalue) {
                    if let Operand::Copy(p) = op {
                        add(dest, p.local);
                    }
                }
            }
            if let Some(dest) = block.terminator.dest()
                && self.may_hold_reference(self.body.local_ty(dest.local))
            {
                let args = match &block.terminator {
                    Terminator::Intrinsic { args, .. } => args.as_slice(),
                    t => call_args(t),
                };
                for op in args {
                    if let Operand::Copy(p) = op {
                        add(dest, p.local);
                    }
                }
            }
        }
        out
    }

    /// Follows `loans` (at most [`LANE`]) through the body, and reports the
    /// uses that conflict with them.
    #[allow(clippy::too_many_arguments)]
    fn follow(
        &self,
        loans: &[Loan],
        uses: &[Use],
        sources: &HashMap<Local, Vec<Local>>,
        live: &HashMap<Loc, HashSet<Local>>,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
        errors: &mut Vec<(Loc, Diagnostic)>,
    ) {
        let mut made: HashMap<(Loc, Option<usize>), Vec<usize>> = HashMap::default();
        for (l, loan) in loans.iter().enumerate() {
            made.entry((loan.at, loan.operand)).or_default().push(l);
        }
        let flow = Flow {
            loans,
            targets: loans
                .iter()
                .map(|l| self.erase_free_params(&self.body.place_ty(&l.place)))
                .collect(),
            made,
            sources: sources.clone(),
            masks: RefCell::default(),
        };
        let n = self.body.blocks.len();
        let mut entry: Vec<Option<State>> = vec![None; n];
        entry[0] = Some(State::default());
        let mut todo = vec![0];
        while let Some(b) = todo.pop() {
            let mut state = entry[b].clone().unwrap_or_default();
            let end = self.body.blocks[b].statements.len();
            for i in 0..=end {
                self.step(&flow, (b, i), &mut state);
            }
            let after = &live[&(b, end)];
            state.retain(|(l, _), v| *v != 0 && after.contains(l));
            for s in self.body.blocks[b].terminator.successors() {
                let s = s.index();
                let changed = match &mut entry[s] {
                    Some(old) => {
                        let mut changed = false;
                        for (k, v) in &state {
                            let e = old.entry(k.clone()).or_default();
                            changed |= *e | v != *e;
                            *e |= v;
                        }
                        changed
                    }
                    none => {
                        *none = Some(state.clone());
                        true
                    }
                };
                if changed && !todo.contains(&s) {
                    todo.push(s);
                }
            }
        }
        // The uses that may conflict, by where they are.
        let mut at: HashMap<Loc, Vec<(&Use, Vec<usize>)>> = HashMap::default();
        for u in uses {
            let with: Vec<usize> = (0..loans.len())
                .filter(|l| loans[*l].place.local == u.place.local && self.conflicts(&loans[*l], u))
                .collect();
            if !with.is_empty() {
                at.entry(u.at).or_default().push((u, with));
            }
        }
        for (b, state) in entry.into_iter().enumerate() {
            let Some(mut state) = state.filter(|_| reachable[b]) else {
                continue;
            };
            for i in 0..=self.body.blocks[b].statements.len() {
                // (One error a statement, as rustc's.)
                for (u, with) in at.get(&(b, i)).into_iter().flatten() {
                    if errors.iter().any(|(at, _)| *at == u.at) {
                        break;
                    }
                    for l in with {
                        let holders = self.holders(&flow, *l, u, &state, &live[&(b, i)]);
                        if let Some(holders) = holders {
                            errors.push((u.at, self.conflict(&loans[*l], u, &holders, accesses)));
                            break;
                        }
                    }
                }
                self.step(&flow, (b, i), &mut state);
            }
        }
    }

    /// The locals through which loan `l` is still held as `u` happens, if
    /// it is.
    fn holders(
        &self,
        flow: &Flow,
        l: usize,
        u: &Use,
        state: &State,
        after: &HashSet<Local>,
    ) -> Option<HashSet<Local>> {
        let loan = &flow.loans[l];
        let bit = 1 << l;
        let block = &self.body.blocks[u.at.0];
        let dest = match block.statements.get(u.at.1) {
            Some(Statement::Assign(dest, _)) => Some(dest),
            None => block.terminator.dest(),
        }
        // What's assigned here held what it did before.
        .filter(|d| d.projection.is_empty())
        .map(|d| d.local);
        let mut holders: HashSet<Local> = state
            .iter()
            .filter(|((h, _), v)| any(**v) & bit != 0 && after.contains(h) && Some(*h) != dest)
            .map(|((h, _), _)| *h)
            .collect();
        // A call's other arguments: those before it, or all of them when
        // the borrow is the call's.
        if let Some(k) = u.operand {
            for (j, op) in call_args(&block.terminator).iter().enumerate() {
                if j != k
                    && (j < k || u.at_call)
                    && any(self.value(flow, u.at, Some(j), op, state)) & bit != 0
                    && let Operand::Copy(p) = op
                {
                    holders.insert(p.local);
                }
            }
        }
        if let Some(tmp) = u.activates
            && loan.reserved == Some(tmp)
        {
            return None;
        }
        // A `&mut` passed to a call is reborrowed two-phase, as an argument's
        // coercion is: the later arguments may still read what it points to
        // (`Self::set(self, self.n)`).
        let reads_only = matches!(
            u.kind,
            AccessKind::Read | AccessKind::Borrow { mutable: false, .. }
        );
        if reads_only
            && loan.at == u.at
            && loan
                .operand
                .is_some_and(|k| u.operand.is_some_and(|j| j > k))
            && !u.at_call
        {
            return None;
        }
        // Only reserved: reads are fine until the call.
        let reads = matches!(
            u.kind,
            AccessKind::Read
                | AccessKind::Borrow { mutable: false, .. }
                | AccessKind::Borrow {
                    two_phase: true,
                    ..
                }
        );
        if let Some(tmp) = loan.reserved
            && reads
        {
            holders.remove(&tmp);
        }
        (!holders.is_empty()).then_some(holders)
    }

    fn conflict(
        &self,
        loan: &Loan,
        u: &Use,
        holders: &HashSet<Local>,
        accesses: &HashMap<Loc, Vec<Access>>,
    ) -> Diagnostic {
        // Named as rustc names it: the place used (a reference moved, not
        // what it points to).
        let mut used = u.place.clone();
        if u.kind == AccessKind::Move && used.projection.last() == Some(&Projection::Deref) {
            used.projection.pop();
        }
        let what = self.describe(&used);
        let borrowed = self.describe(&loan.place);
        let (code, message) = match u.kind {
            AccessKind::Write => (
                "E0506",
                format!("cannot assign to `{what}` because it is borrowed"),
            ),
            AccessKind::Move => (
                "E0505",
                format!("cannot move out of `{what}` because it is borrowed"),
            ),
            AccessKind::Borrow { mutable, .. } if loan.capture && loan.mutable => (
                "E0501",
                format!(
                    "cannot borrow `{what}` as {} because previous closure requires unique access",
                    if mutable { "mutable" } else { "immutable" }
                ),
            ),
            AccessKind::Borrow { mutable: true, .. } if u.capture => (
                "E0500",
                format!("closure requires unique access to `{what}` but it is already borrowed"),
            ),
            AccessKind::Borrow { mutable: true, .. } => (
                if loan.mutable { "E0499" } else { "E0502" },
                format!("cannot borrow `{what}` as mutable because it is also borrowed"),
            ),
            AccessKind::Read => (
                "E0503",
                format!("cannot use `{what}` because it was mutably borrowed"),
            ),
            AccessKind::Borrow { .. } => (
                "E0502",
                format!("cannot use `{what}` because it was mutably borrowed"),
            ),
        };
        let later = accesses
            .values()
            .flatten()
            .filter(|a| a.kind != AccessKind::Write && holders.contains(&a.place.local))
            .map(|a| a.span)
            .filter(|s| s.start >= u.span.end)
            .min_by_key(|s| s.start);
        let mut d = Diagnostic::error(message, u.span)
            .with_code(code)
            .with_label(loan.span, format!("`{borrowed}` is borrowed here"))
            .with_note("the borrow lasts until the reference's last use");
        if let Some(later) = later {
            d = d.with_label(later, "the borrow is used later here");
        }
        d
    }

    // ---- What holds each loan ---------------------------------------------------

    /// The loans a value of type `ty` may hold, at every level.
    fn mask(&self, flow: &Flow, ty: &Ty) -> Held {
        if let Some(m) = flow.masks.borrow().get(ty) {
            return *m;
        }
        let mut m = 0;
        // A value of a type parameter's type no bound can make from a
        // borrow was chosen by the caller before any borrow in the body
        // began: it holds none of them (a reference to one may point into
        // a target, erased the same way). One a bound can make from a
        // borrow (`T: From<&'a mut i32>`, `F: FnOnce(&'a mut i32) -> T`)
        // may hold any.
        let erased = self.erase_free_params(ty);
        if self.may_hold_reference(&erased) {
            for (l, t) in flow.targets.iter().enumerate() {
                // A reference variable's loan (`rr = &mut r` for `r: &mut
                // i32`) is kept by what's reborrowed through it (`&mut
                // **rr`, a `&mut i32`): rustc makes the reborrow's lifetime
                // outlive it. So a value that may point where the reference
                // points may hold it too.
                let mut t = t;
                loop {
                    if self.may_point_into(&erased, t) {
                        m |= 1 << l;
                        break;
                    }
                    let Ty::Ref(_, inner) = t else { break };
                    t = inner;
                }
            }
        }
        let m = lanes(m);
        flow.masks.borrow_mut().insert(ty.clone(), m);
        m
    }

    /// What `place`'s variable holds (the field it's in alone, if it's in
    /// one before any reference).
    fn base(&self, place: &Place, state: &State) -> Held {
        let whole = state.get(&(place.local, None)).copied().unwrap_or(0);
        match first_field(place) {
            Some(f) => {
                whole
                    | state
                        .get(&(place.local, Some(f.clone())))
                        .copied()
                        .unwrap_or(0)
            }
            None => state
                .iter()
                .filter(|((l, _), _)| *l == place.local)
                .fold(whole, |v, (_, w)| v | w),
        }
    }

    /// What the value in `place` holds.
    fn contents(&self, place: &Place, state: &State) -> Held {
        let mut v = self.base(place, state);
        for _ in self.derefs(place) {
            v = down(v);
        }
        v
    }

    /// What a reference to `place` holds, but for its own loan: the borrows
    /// it's made through (up to a shared reference, which can be copied
    /// out), and what's in `place`.
    fn reborrow(&self, place: &Place, state: &State) -> Held {
        let base = self.base(place, state);
        let mut v = up(self.contents(place, state));
        for (i, (mutable, _)) in self.derefs(place).iter().enumerate().rev() {
            v |= level(base, i);
            if !mutable {
                break;
            }
        }
        v
    }

    /// What an operand holds, with the loan passing it on makes.
    fn value(
        &self,
        flow: &Flow,
        at: Loc,
        operand: Option<usize>,
        op: &Operand,
        state: &State,
    ) -> Held {
        let Operand::Copy(place) = op else { return 0 };
        // `(*v).ptr`: the address of a `Vec`'s or a slice's elements.
        if let Some(Projection::Field { name, .. }) = place.projection.last()
            && name == "ptr"
        {
            let mut of = place.clone();
            of.projection.pop();
            return if self.derefs(&of).is_empty() {
                self.base(&of, state)
            } else {
                self.reborrow(&of, state)
            };
        }
        let mut v = self.contents(place, state) & self.mask(flow, &self.body.place_ty(place));
        for l in flow.made.get(&(at, operand)).into_iter().flatten() {
            v |= 1 << l;
        }
        v
    }

    fn step(&self, flow: &Flow, at: Loc, state: &mut State) {
        let block = &self.body.blocks[at.0];
        let Some(Statement::Assign(dest, rvalue)) = block.statements.get(at.1) else {
            self.step_call(flow, at, state);
            return;
        };
        let value = match rvalue {
            Rvalue::Ref(_, place) if block.info[at.1].kind == StatementKind::View => {
                self.base(&Place::local(place.local), state)
            }
            Rvalue::Ref(_, place) => {
                let mut v = self.reborrow(place, state);
                for l in flow.made.get(&(at, None)).into_iter().flatten() {
                    v |= 1 << l;
                }
                v
            }
            Rvalue::QueryItem {
                borrow: Some(r), ..
            } => self.base(&Place::local(*r), state),
            Rvalue::Duplicate(place) => {
                self.contents(place, state) & self.mask(flow, &self.body.place_ty(place))
            }
            Rvalue::Aggregate(kind, list) if dest.projection.is_empty() => {
                let parts: Vec<(Option<String>, Held)> = list
                    .iter()
                    .enumerate()
                    .map(|(k, (name, op))| {
                        // A closure's captures are read through it.
                        let key = (!matches!(kind, AggregateKind::Closure(_)) && name != "ptr")
                            .then(|| name.clone());
                        (key, self.value(flow, at, Some(k), op, state))
                    })
                    .collect();
                let keep = self.assigned(flow, dest, state);
                if self.may_hold_reference(self.body.local_ty(dest.local)) {
                    for (key, v) in parts {
                        if v & keep != 0 {
                            *state.entry((dest.local, key)).or_default() |= v & keep;
                        }
                    }
                }
                return;
            }
            // A copy of a whole variable keeps its parts apart.
            Rvalue::Use(Operand::Copy(from))
                if dest.projection.is_empty()
                    && from.projection.is_empty()
                    && !matches!(self.body.local_ty(from.local), Ty::Ref(..)) =>
            {
                let parts: Vec<_> = state
                    .iter()
                    .filter(|((l, _), _)| *l == from.local)
                    .map(|((_, f), v)| (f.clone(), *v))
                    .collect();
                let keep = self.assigned(flow, dest, state);
                for (f, v) in parts {
                    state.insert((dest.local, f), v & keep);
                }
                return;
            }
            _ => operands(rvalue)
                .into_iter()
                .enumerate()
                .fold(0, |v, (k, op)| v | self.value(flow, at, Some(k), op, state)),
        };
        self.assign(flow, dest, value, state);
    }

    fn step_call(&self, flow: &Flow, at: Loc, state: &mut State) {
        let terminator = &self.body.blocks[at.0].terminator;
        let Some(dest) = terminator.dest() else {
            return;
        };
        let args = match terminator {
            Terminator::Intrinsic { args, .. } => args.as_slice(),
            t => call_args(t),
        };
        let values: Vec<Held> = args
            .iter()
            .enumerate()
            .map(|(k, op)| self.value(flow, at, Some(k), op, state))
            .collect();
        let ty = self.body.place_ty(dest);
        let mut result = 0;
        if self.may_hold_reference(&ty) {
            match terminator {
                Terminator::Intrinsic {
                    kind: Intrinsic::ElementRef(_),
                    ..
                } => result = values.iter().fold(0, |a, b| a | b),
                Terminator::Call {
                    func, type_args, ..
                } => {
                    let value = matches!(
                        self.res.def(*func).kind,
                        oxeon_types::DefKind::Local | oxeon_types::DefKind::Param
                    );
                    let borrows = self.types.result_borrows.get(func);
                    if !value || self.may_hold_reference_besides_params(&ty) {
                        for (i, v) in values.iter().enumerate() {
                            if *v == 0 || !self.reaches_result(func, type_args, i) {
                                continue;
                            }
                            // An argument whose lifetime isn't in the
                            // result's type: what's behind it may be.
                            let tied = borrows.is_none_or(|b| b.get(i).copied().unwrap_or(true));
                            result |= if tied { *v } else { down(*v) };
                        }
                    }
                    result &= self.mask(flow, &ty);
                }
                _ => {
                    result = values.iter().fold(0, |a, b| a | b) & self.mask(flow, &ty);
                }
            }
            // No deeper than the result's type goes.
            let depth = self.depth(&ty);
            for i in depth + 1..=2 {
                let deeper = level(result, i);
                result &= !(ONE << (LANE * i));
                for j in 0..=depth {
                    result |= deeper << (LANE * j);
                }
            }
        }
        // What's passed may be stored behind a `&mut` argument.
        if let Terminator::Call {
            func, type_args, ..
        } = terminator
            && let Some(stores) = self.types.stores_into.get(func)
            && values.iter().any(|v| *v != 0)
        {
            let storable = |j: usize| {
                stores.get(j).copied().unwrap_or(true)
                    && match self.types.store_via.get(func).and_then(|v| v.get(j)) {
                        Some(Some(list)) => list
                            .iter()
                            .any(|&g| type_args.get(g).is_none_or(|t| self.may_hold_reference(t))),
                        _ => true,
                    }
            };
            for (i, a) in args.iter().enumerate() {
                let Operand::Copy(p) = a else { continue };
                let ty = self.body.place_ty(p);
                let Ty::Ref(_, inner) = &ty else { continue };
                if !self.stores_through(&ty) {
                    continue;
                }
                let stored = (0..args.len())
                    .filter(|j| *j != i && storable(*j))
                    .fold(0, |v, j| v | values[j])
                    & self.mask(flow, inner);
                if stored != 0 {
                    self.store(flow, p.local, up(stored), state);
                }
            }
        }
        self.assign(flow, dest, result, state);
    }

    /// `v` stored behind what `local` holds: in `local`, and in what it was
    /// made from.
    fn store(&self, flow: &Flow, local: Local, v: Held, state: &mut State) {
        *state.entry((local, None)).or_default() |= v;
        let mut seen: HashSet<Local> = HashSet::from_iter([local]);
        let mut todo = vec![local];
        while let Some(l) = todo.pop() {
            for from in flow.sources.get(&l).into_iter().flatten() {
                if !seen.insert(*from) {
                    continue;
                }
                todo.push(*from);
                let ty = self.body.local_ty(*from);
                let v = match ty {
                    Ty::Ref(_, inner) => up(lanes(any(v)) & self.mask(flow, inner)),
                    ty => down(v) & self.mask(flow, ty),
                };
                if v != 0 {
                    *state.entry((*from, None)).or_default() |= v;
                }
            }
        }
    }

    /// `dest = ..` of a value holding `value`.
    fn assign(&self, flow: &Flow, dest: &Place, value: Held, state: &mut State) {
        // (Loans of what `dest` pointed to end, even those its new value
        // holds: `cur = &mut cur.next`.)
        let value = value & self.assigned(flow, dest, state);
        if value == 0 || !self.may_hold_reference(self.body.local_ty(dest.local)) {
            return;
        }
        let through = self.derefs(dest).len();
        if through == 0 {
            let key = first_field(dest).cloned();
            *state.entry((dest.local, key)).or_default() |= value;
        } else {
            let v = (0..through).fold(value, |v, _| up(v));
            self.store(flow, dest.local, v, state);
        }
    }

    /// What `dest` held is gone, and loans of what it pointed to end.
    fn assigned(&self, flow: &Flow, dest: &Place, state: &mut State) -> Held {
        let mut ended = 0;
        for (l, loan) in flow.loans.iter().enumerate() {
            if loan.place.local == dest.local
                && self.derefs(&loan.place).iter().any(|(_, i)| {
                    is_prefix(
                        dest,
                        &Place {
                            local: dest.local,
                            projection: loan.place.projection[..*i].to_vec(),
                        },
                    )
                })
            {
                ended |= 1 << l;
            }
        }
        let ended = lanes(ended);
        if ended != 0 {
            for v in state.values_mut() {
                *v &= !ended;
            }
        }
        match fields(dest).as_slice() {
            [] => state.retain(|(l, _), _| *l != dest.local),
            [Projection::Field { name, .. }] => {
                state.remove(&(dest.local, Some(name.clone())));
            }
            _ => {}
        }
        !ended
    }

    /// How deep references go in a type: 0 for `&i32`, 1 for `&&i32` and
    /// `Iter<'a, &i32>`.
    fn depth(&self, ty: &Ty) -> usize {
        let deepest = |ts: &[Ty]| ts.iter().map(|t| self.depth(t)).max().unwrap_or(0);
        let around = |ts: &[Ty]| {
            if ts.iter().any(|t| self.may_hold_reference(t)) {
                (1 + deepest(ts)).min(2)
            } else {
                0
            }
        };
        match ty {
            Ty::Ref(_, t) => around(std::slice::from_ref(t)),
            Ty::Adt(d, ts) if self.types.adt_lifetimes.contains(d) => around(ts),
            Ty::Adt(_, ts) | Ty::Tuple(ts) => deepest(ts),
            Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => self.depth(t),
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Str => 0,
            _ => 2,
        }
    }
}

/// The references a block's closures capture.
fn captured(block: &crate::BlockData) -> HashSet<Local> {
    let mut out = HashSet::default();
    for Statement::Assign(_, rvalue) in &block.statements {
        if let Rvalue::Aggregate(AggregateKind::Closure(_), fields) = rvalue {
            out.extend(fields.iter().filter_map(|(_, op)| match op {
                Operand::Copy(p) if p.projection.is_empty() => Some(p.local),
                _ => None,
            }));
        }
    }
    out
}

/// The field of its variable `place` is in, before any dereference.
fn first_field(place: &Place) -> Option<&String> {
    place.projection.iter().find_map(|p| match p {
        Projection::Field { name, .. } => Some(Some(name)),
        Projection::Deref => Some(None),
        Projection::Downcast(_) => None,
    })?
}

/// The operands whose values a statement puts in its destination.
fn operands(rvalue: &Rvalue) -> Vec<&Operand> {
    match rvalue {
        Rvalue::Use(op) | Rvalue::Cast(op, _) | Rvalue::MakeDyn { value: op, .. } => vec![op],
        Rvalue::Aggregate(_, fields) => fields.iter().map(|(_, op)| op).collect(),
        _ => Vec::new(),
    }
}

/// The arguments of a call of a function or a closure.
fn call_args(terminator: &Terminator) -> &[Operand] {
    match terminator {
        Terminator::Call { args, .. }
        | Terminator::CallClosure { args, .. }
        | Terminator::CallDyn { args, .. }
        | Terminator::CallPointer { args, .. } => args,
        _ => &[],
    }
}

/// Whether a value of type `ty` has a `&mut` in it, as its type says.
fn has_mut(ty: &Ty) -> bool {
    match ty {
        Ty::Ref(mutable, _) => *mutable,
        Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().any(has_mut),
        Ty::Array(t, _) | Ty::Slice(t) | Ty::Box(t) => has_mut(t),
        _ => false,
    }
}
