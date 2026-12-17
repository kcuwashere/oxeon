//! What a closure's body may store through one of its captures from
//! another (`|| c.push(&a)` stores capture `a`'s borrow in what capture
//! `c`, a `&mut Vec<&i32>`, points to), so that a call of the closure is a
//! store as `c.push(&a)` would be where the closure is called.

use oxeon_types::Ty;
use oxeon_types::fast::{HashMap, HashSet};

use super::Checker;
use crate::{Context, Local, Operand, Place, Projection, Rvalue, Statement, Terminator};

/// In [`closure_stores`]' pairs, a `from` that is one of the closure's
/// parameters (`|w| out.push(w.as_str())`): what the closure's caller
/// passes it.
pub const PARAM: &str = "(param)";

/// A `from` that is a value read from behind one of the closure's
/// parameters (`|x: &&str| out.push(*x)`): what the values its caller
/// passes it point to hold, not their borrow.
pub const PARAM_TARGET: &str = "(behind a param)";

/// An `into` that is the closure's result (`|| &a`): what it returns,
/// which the call it's passed to may store where it stores
/// (`m.entry(k).or_insert_with(|| &a)`).
pub const RETURN: &str = "(return)";

/// For the closure `id` (with these generic arguments): the pairs of
/// capture fields `(into, from)` such that its body may store what `from`
/// holds (or a parameter, [`PARAM`]) through the reference `into`. Worked
/// out once per closure.
pub fn closure_stores(cx: &Context, id: u32, generics: &[Ty]) -> Vec<(String, String)> {
    let key = (id, generics.to_vec());
    let lock = || cx.env_stores.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = lock().get(&key) {
        return known.clone();
    }
    // (Nothing while it's worked out, should it be asked again.)
    lock().insert(key.clone(), Vec::new());
    let stores = cx
        .types
        .closures
        .get(&id)
        .and_then(|info| {
            let subst: HashMap<_, Ty> = info
                .generics
                .iter()
                .copied()
                .zip(generics.iter().cloned())
                .collect();
            crate::build_closure(cx, id, &subst).ok()
        })
        .map(|body| {
            Checker {
                body: &body,
                res: cx.res,
                types: cx.types,
                adts: &cx.adts,
                consumes: &|id, generics| crate::drops::closure_moves_out(cx, id, generics),
                env_stores: &|id, generics| closure_stores(cx, id, generics),
                errors: Vec::new(),
                reported: HashSet::default(),
            }
            .env_stores()
        })
        .unwrap_or_default();
    lock().insert(key, stores.clone());
    stores
}

/// What a value read from behind a reference that came from `origin`
/// comes from: [`PARAM_TARGET`] for a parameter, `*n` for capture `n`
/// (what the local captured holds).
fn target(origin: String) -> String {
    if origin == PARAM {
        PARAM_TARGET.to_string()
    } else if origin == PARAM_TARGET || origin.starts_with('*') {
        origin
    } else {
        format!("*{origin}")
    }
}

impl Checker<'_> {
    /// For a closure's body, [`closure_stores`]: flow-insensitive, each
    /// local with the captures its value may come from.
    fn env_stores(&self) -> Vec<(String, String)> {
        let Some(env) = self.body.env else {
            return Vec::new();
        };
        // The capture a place is in (`env.0`, `(*env.0).x`).
        let capture = |p: &Place| -> Option<String> {
            if p.local != env {
                return None;
            }
            match p.projection.iter().find(|x| **x != Projection::Deref) {
                Some(Projection::Field { name, .. }) => Some(name.clone()),
                _ => None,
            }
        };
        let origins = |p: &Place, from: &HashMap<Local, HashSet<String>>| -> HashSet<String> {
            match capture(p) {
                Some(f) => HashSet::from_iter([f]),
                None => from.get(&p.local).cloned().unwrap_or_default(),
            }
        };
        // What a value read from a place comes from: read from behind a
        // reference (`*x`, `*env.n` for a capture by reference), what the
        // reference points to holds, not its borrow.
        let read = |p: &Place, from: &HashMap<Local, HashSet<String>>| -> HashSet<String> {
            let o = origins(p, from);
            let after = match capture(p) {
                Some(_) => p
                    .projection
                    .iter()
                    .position(|x| matches!(x, Projection::Field { .. }))
                    .map_or(0, |i| i + 1),
                None => 0,
            };
            if p.projection[after..].contains(&Projection::Deref) {
                o.into_iter().map(target).collect()
            } else {
                o
            }
        };
        let operand_places = |ops: &mut dyn Iterator<Item = &Operand>| -> Vec<Place> {
            ops.filter_map(|op| match op {
                Operand::Copy(p) => Some(p.clone()),
                Operand::Const(_) => None,
            })
            .collect()
        };
        let rvalue_places = |rv: &Rvalue| -> Vec<Place> {
            match rv {
                Rvalue::Ref(_, p) | Rvalue::Duplicate(p) => vec![p.clone()],
                Rvalue::Use(o) | Rvalue::Cast(o, _) => operand_places(&mut std::iter::once(o)),
                Rvalue::MakeDyn { value, .. } => operand_places(&mut std::iter::once(value)),
                Rvalue::Aggregate(_, fields) => operand_places(&mut fields.iter().map(|(_, o)| o)),
                _ => Vec::new(),
            }
        };
        // What an rvalue's value comes from (`&(*x).f` borrows through `x`;
        // `*x` reads behind it).
        let value_origins =
            |rv: &Rvalue, from: &HashMap<Local, HashSet<String>>| -> HashSet<String> {
                match rv {
                    Rvalue::Ref(_, p) => origins(p, from),
                    _ => rvalue_places(rv)
                        .iter()
                        .flat_map(|p| read(p, from))
                        .collect(),
                }
            };
        let call_args = |t: &Terminator| -> Vec<Place> {
            match t {
                Terminator::Call { args, .. }
                | Terminator::Intrinsic { args, .. }
                | Terminator::CallClosure { args, .. }
                | Terminator::CallDyn { args, .. } => operand_places(&mut args.iter()),
                _ => Vec::new(),
            }
        };
        let mut from: HashMap<Local, HashSet<String>> = (1..=self.body.arg_count as u32)
            .map(Local)
            .filter(|l| *l != env)
            .map(|l| (l, HashSet::from_iter([PARAM.to_string()])))
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for block in &self.body.blocks {
                let mut flows: Vec<(Local, HashSet<String>)> = block
                    .statements
                    .iter()
                    .map(|Statement::Assign(dest, rv)| (dest.local, value_origins(rv, &from)))
                    .collect();
                if let Some(dest) = block.terminator.dest() {
                    let o = match &block.terminator {
                        // (As `carriers` reads a call: only from the
                        // arguments that reach its result, and what's
                        // behind a reference where the result can't point
                        // into it: `given.take()`.)
                        Terminator::Call {
                            func,
                            type_args,
                            args,
                            ..
                        } => {
                            // (A type parameter's values were chosen outside: they
                            // point into none of the body's locals.)
                            let result = self.erase_free_params(&self.body.place_ty(dest));
                            args.iter()
                                .enumerate()
                                .filter(|(i, _)| self.reaches_result(func, type_args, *i))
                                .filter_map(|(_, a)| match a {
                                    Operand::Copy(p) => Some(p),
                                    Operand::Const(_) => None,
                                })
                                .flat_map(|p| {
                                    let o = read(p, &from);
                                    match self.body.place_ty(p) {
                                        Ty::Ref(_, inner)
                                            if !self.may_point_into(&result, &inner) =>
                                        {
                                            o.into_iter().map(target).collect()
                                        }
                                        _ => o,
                                    }
                                })
                                .collect()
                        }
                        t => call_args(t).iter().flat_map(|p| read(p, &from)).collect(),
                    };
                    flows.push((dest.local, o));
                }
                for (dest, add) in flows {
                    let into = from.entry(dest).or_default();
                    for f in add {
                        changed |= into.insert(f);
                    }
                }
            }
        }
        // A reference through which what's stored may be kept.
        let opens = |p: &Place| {
            let ty = self.body.place_ty(p);
            matches!(&ty, Ty::Ref(_, inner)
                if self.stores_through(&ty) && self.may_hold_reference(inner))
        };
        let mut stores: Vec<(String, String)> = Vec::new();
        // What the closure returns, from its captures.
        if self.may_hold_reference(self.body.local_ty(Local(0))) {
            for w in from.get(&Local(0)).into_iter().flatten() {
                if w != PARAM && w != PARAM_TARGET {
                    stores.push((RETURN.to_string(), w.clone()));
                }
            }
        }
        let mut add = |into: HashSet<String>, what: HashSet<String>| {
            for i in &into {
                for w in &what {
                    let pair = (i.clone(), w.clone());
                    if i != w && !stores.contains(&pair) {
                        stores.push(pair);
                    }
                }
            }
        };
        for block in &self.body.blocks {
            // `*r = x`, `r` from a capture.
            for Statement::Assign(dest, rv) in &block.statements {
                // (The reference the last `*` goes through.)
                let Some(last) = dest
                    .projection
                    .iter()
                    .rposition(|x| *x == Projection::Deref)
                else {
                    continue;
                };
                let base = Place {
                    local: dest.local,
                    projection: dest.projection[..last].to_vec(),
                };
                if opens(&base) {
                    let what = value_origins(rv, &from);
                    add(origins(&base, &from), what);
                }
            }
            // `r.push(x)`, as `carriers` reads such a call.
            if let Terminator::Call {
                func,
                type_args,
                args,
                ..
            } = &block.terminator
                && let Some(kept) = self.types.stores_into.get(func)
            {
                let storable = |j: usize| -> bool {
                    kept.get(j).copied().unwrap_or(true)
                        && match self.types.store_via.get(func).and_then(|v| v.get(j)) {
                            Some(Some(list)) => list.iter().any(|&g| {
                                type_args.get(g).is_none_or(|t| self.may_hold_reference(t))
                            }),
                            _ => true,
                        }
                };
                for (i, a) in args.iter().enumerate() {
                    let Operand::Copy(r) = a else { continue };
                    if !opens(r) {
                        continue;
                    }
                    let what = args
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i && storable(*j))
                        .flat_map(|(_, b)| operand_places(&mut std::iter::once(b)))
                        .flat_map(|p| read(&p, &from))
                        .collect();
                    add(origins(r, &from), what);
                }
            }
        }
        stores
    }
}
