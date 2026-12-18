//! Where a loan's carriers hold it, position by position.
//!
//! [`Checker::carriers`] says which locals may ever hold a loan, for the
//! whole body. A carrier assigned anew in whole from values that can't hold
//! the loan lets go of it (`h = None;`, `r = &w;` after `r = &v;`), until
//! something may give it the loan again: an assignment from a value that may
//! hold it, an assignment to a part of it, or a borrow through which it may
//! be changed (`&mut h`, or `&h` for a value with a cell in it) while
//! another carrier that may still be used holds the loan, or before the
//! loan is made again.

use oxeon_types::Ty;
use oxeon_types::fast::{HashMap, HashSet};

use super::{Access, AccessKind, Checker, Loan, Loc};
use crate::{Local, Operand, Rvalue, Statement};

impl Checker<'_> {
    /// The carriers of `loan` that may hold it before and after each
    /// position.
    pub(super) fn holding(
        &self,
        loan: &Loan,
        carriers: &HashSet<Local>,
        points_into: &HashMap<Local, Vec<Local>>,
        reachable: &[bool],
        accesses: &HashMap<Loc, Vec<Access>>,
        live: &HashMap<Loc, HashSet<Local>>,
    ) -> HashMap<Loc, [HashSet<Local>; 2]> {
        // Whether a value made of these locals may hold the loan: one of
        // them is a carrier, or points (perhaps through other references)
        // into one.
        let may_hold = |sources: &mut dyn Iterator<Item = Local>| -> bool {
            let mut seen: HashSet<Local> = HashSet::default();
            let mut todo: Vec<Local> = sources.collect();
            while let Some(s) = todo.pop() {
                if carriers.contains(&s) {
                    return true;
                }
                if seen.insert(s)
                    && let Some(into) = points_into.get(&s)
                {
                    todo.extend(into.iter().copied());
                }
            }
            false
        };
        // In the state once the borrow may have happened (before it, nothing
        // holds the loan); and, for each carrier, whether a reference
        // through which it may be changed was made (`&mut c`, `&c` for a
        // cell) since it was last assigned: what's stored through that
        // reference after the borrow is in it.
        let born = Local(u32::MAX);
        let exposed = |c: Local| Local(c.0 | 0x8000_0000);
        // A shared owner (`Rc`) may be changed through any of its copies:
        // it holds the loan from the borrow on.
        let shared: Vec<Local> = carriers
            .iter()
            .copied()
            .filter(|c| self.has_shared_owner(self.body.local_ty(*c)))
            .collect();
        // Whether a carrier other than `c` holding the loan may still be
        // used at `at` (itself, or through a reference into it): what a
        // reference to `c` made there can be given (a loan made again later
        // is given to it at its borrow). One that's never used again
        // (`v.push(&mut a)`'s argument, on a loop's next turn) can't be.
        let in_use = |at: Loc, c: Local, state: &HashSet<Local>, acc: &[Access]| -> bool {
            // (Not a local assigned anew here, whose old value is gone:
            // `r = &mut c;` on a loop's next turn.)
            let replaced = |s: Local| {
                acc.iter().any(|a| {
                    a.kind == AccessKind::Write
                        && a.place.local == s
                        && a.place.projection.is_empty()
                }) && !acc
                    .iter()
                    .any(|a| a.kind != AccessKind::Write && a.place.local == s)
            };
            let mut seen: HashSet<Local> = HashSet::default();
            let mut todo: Vec<Local> = live.get(&at).into_iter().flatten().copied().collect();
            todo.extend(
                acc.iter()
                    .filter(|a| a.kind != AccessKind::Write)
                    .map(|a| a.place.local),
            );
            while let Some(s) = todo.pop() {
                if !seen.insert(s) {
                    continue;
                }
                if s != c && carriers.contains(&s) && state.contains(&s) && !replaced(s) {
                    return true;
                }
                if let Some(into) = points_into.get(&s) {
                    todo.extend(into.iter().copied());
                }
            }
            false
        };
        let opens = |c: Local| {
            let ty = self.body.local_ty(c);
            matches!(ty, Ty::Ref(_, inner)
                if self.stores_through(ty) && self.may_hold_reference(inner))
        };
        // A `&mut` carrier assigned more than once points to one type
        // through all its values (`&mut T` is invariant in `T`): what's
        // stored through any of them is in each referent from the borrow
        // on (`p = &mut c; p.push(&a); p = &mut d;` puts `&a` in `d`'s
        // type too, E0506 on `a += 1` while `d` or `p` is used, as in
        // rustc).
        let rebound: Vec<Local> = {
            let mut whole_assigned: HashMap<Local, usize> = HashMap::default();
            let mut made: HashMap<Local, Local> = HashMap::default();
            let mut copied: Vec<(Local, Local)> = Vec::new();
            for block in &self.body.blocks {
                for Statement::Assign(dest, rvalue) in &block.statements {
                    if !dest.projection.is_empty() {
                        continue;
                    }
                    *whole_assigned.entry(dest.local).or_default() += 1;
                    match rvalue {
                        Rvalue::Ref(true, place) if place.projection.is_empty() => {
                            made.insert(dest.local, place.local);
                        }
                        Rvalue::Use(Operand::Copy(src)) if src.projection.is_empty() => {
                            copied.push((dest.local, src.local));
                        }
                        _ => {}
                    }
                }
            }
            // (`p = &mut d` is `_t = &mut d; p = copy _t`.)
            let into = made.iter().map(|(c, x)| (*c, *x)).chain(
                copied
                    .iter()
                    .filter_map(|(c, q)| made.get(q).map(|x| (*c, *x))),
            );
            into.filter(|(c, x)| {
                carriers.contains(c)
                    && opens(*c)
                    && whole_assigned.get(c) > Some(&1)
                    && carriers.contains(x)
            })
            .map(|(_, x)| x)
            .collect()
        };
        let put_together = |(b, i): Loc| {
            matches!(
                self.body.blocks[b].statements.get(i),
                Some(Statement::Assign(_, Rvalue::Aggregate(..)))
            )
        };
        let step = |at: Loc, state: &mut HashSet<Local>| {
            let acc = accesses.get(&at).map(Vec::as_slice).unwrap_or(&[]);
            let live = state.contains(&born);
            for a in acc {
                let c = a.place.local;
                if !carriers.contains(&c) {
                    continue;
                }
                match a.kind {
                    AccessKind::Write if a.place.projection.is_empty() => {
                        let mut from = acc
                            .iter()
                            .filter(|s| s.kind != AccessKind::Write)
                            .map(|s| s.place.local);
                        // (A reference made from a carrier holds the loan
                        // only if that carrier does now: not `&mut v` after
                        // `v = vec![]`, on a loop's next turn.)
                        let holds = if opens(c) {
                            from.any(|s| {
                                if carriers.contains(&s) {
                                    state.contains(&s)
                                } else {
                                    may_hold(&mut std::iter::once(s))
                                }
                            })
                        } else {
                            may_hold(&mut from)
                        };
                        if live && (shared.contains(&c) || holds) {
                            state.insert(c);
                        } else {
                            state.remove(&c);
                            state.remove(&exposed(c));
                        }
                        // What's stored through a reference after the borrow
                        // is in it (`p.push(&a)`, `p` being `&mut c`): its
                        // referent's type outlives it.
                        if opens(c) {
                            state.insert(exposed(c));
                        }
                        // So is what's stored through such a reference put
                        // in a struct, tuple, array or closure (`W { v: p }`).
                        if put_together(at)
                            && acc.iter().any(|s| {
                                s.kind != AccessKind::Write
                                    && opens(s.place.local)
                                    && state.contains(&exposed(s.place.local))
                            })
                        {
                            state.insert(exposed(c));
                        }
                    }
                    AccessKind::Write if live => {
                        state.insert(c);
                    }
                    AccessKind::Borrow { mutable: true, .. } => {
                        state.insert(exposed(c));
                        if live && in_use(at, c, state, acc) {
                            state.insert(c);
                        }
                    }
                    AccessKind::Borrow { mutable: false, .. }
                        if self.interior_mut(&self.body.place_ty(&a.place)) =>
                    {
                        state.insert(exposed(c));
                        if live && in_use(at, c, state, acc) {
                            state.insert(c);
                        }
                    }
                    _ => {}
                }
            }
            if at == loan.at {
                state.insert(born);
                state.insert(loan.dest);
                // (What's borrowed may hold its own borrow: `c` for `W { v:
                // &mut c }` with `v: &'a mut Vec<&'a i32>`.)
                if carriers.contains(&loan.place.local) && self.ties_own_borrow(loan.dest) {
                    state.insert(loan.place.local);
                }
                state.extend(shared.iter().copied());
                state.extend(rebound.iter().copied());
                let opened: Vec<Local> = carriers
                    .iter()
                    .copied()
                    .filter(|c| state.contains(&exposed(*c)))
                    .collect();
                state.extend(opened);
            }
        };
        let n = self.body.blocks.len();
        let mut entry: Vec<Option<HashSet<Local>>> = vec![None; n];
        entry[0] = Some(HashSet::default());
        let mut todo = vec![0];
        while let Some(b) = todo.pop() {
            let mut state = entry[b].clone().unwrap_or_default();
            for i in 0..=self.body.blocks[b].statements.len() {
                step((b, i), &mut state);
            }
            for s in self.body.blocks[b].terminator.successors() {
                let s = s.index();
                let changed = match &mut entry[s] {
                    Some(old) => {
                        let before = old.len();
                        old.extend(state.iter().copied());
                        old.len() != before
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
        let mut out = HashMap::default();
        for b in 0..n {
            let Some(mut state) = entry[b].clone().filter(|_| reachable[b]) else {
                continue;
            };
            for i in 0..=self.body.blocks[b].statements.len() {
                let before = state.clone();
                step((b, i), &mut state);
                out.insert((b, i), [before, state.clone()]);
            }
        }
        out
    }
}
