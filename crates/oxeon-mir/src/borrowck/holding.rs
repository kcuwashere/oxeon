//! Where a loan's carriers hold it, position by position.
//!
//! [`Checker::carriers`] says which locals may ever hold a loan, for the
//! whole body. A carrier assigned anew in whole from values that can't hold
//! the loan lets go of it (`h = None;`, `r = &w;` after `r = &v;`), until
//! something may give it the loan again: an assignment from a value that may
//! hold it, an assignment to a part of it, or a borrow through which it may
//! be changed (`&mut h`, or `&h` for a value with a cell in it).

use oxeon_types::fast::{HashMap, HashSet};

use super::{Access, AccessKind, Checker, Loan, Loc};
use crate::Local;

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
                        if live && (shared.contains(&c) || may_hold(&mut from)) {
                            state.insert(c);
                        } else {
                            state.remove(&c);
                            state.remove(&exposed(c));
                        }
                    }
                    AccessKind::Write if live => {
                        state.insert(c);
                    }
                    AccessKind::Borrow { mutable: true, .. } => {
                        state.insert(exposed(c));
                        if live {
                            state.insert(c);
                        }
                    }
                    AccessKind::Borrow { mutable: false, .. }
                        if self.interior_mut(&self.body.place_ty(&a.place)) =>
                    {
                        state.insert(exposed(c));
                        if live {
                            state.insert(c);
                        }
                    }
                    _ => {}
                }
            }
            if at == loan.at {
                state.insert(born);
                state.insert(loan.dest);
                state.extend(shared.iter().copied());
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
