//! What a closure's body may store through one of its captures from
//! another (`|| c.push(&a)` stores capture `a`'s borrow in what capture
//! `c`, a `&mut Vec<&i32>`, points to), so that a call of the closure is a
//! store as `c.push(&a)` would be where the closure is called.

use oxeon_types::Ty;
use oxeon_types::fast::{HashMap, HashSet};

use oxeon_diagnostics::{Diagnostic, Span};

use super::{Checker, Loan};
use crate::{
    AggregateKind, Context, Local, Operand, Place, Projection, Rvalue, Statement, StatementKind,
    Terminator,
};

/// In [`closure_stores`]' pairs, a `from` that is one of the closure's
/// parameters (`|w| out.push(w.as_str())`): what the closure's caller
/// passes it.
pub const PARAM: &str = "(param)";

/// A `from` that is a value read from behind one of the closure's
/// parameters (`|x: &&str| out.push(*x)`): what the values its caller
/// passes it point to hold, not their borrow.
pub const PARAM_TARGET: &str = "(behind a param)";

/// An `into` for what the closure stores where its parameter's type has
/// lifetimes of the closure's own (`|x: &mut Vec<&str>| x.push(&s)`,
/// [`ClosureInfo::own_lifetimes`]): from a capture, or from a parameter
/// whose type was left out (`(param j)`), it must be borrowed for
/// `'static`, as rustc's late-bound regions say.
///
/// [`ClosureInfo::own_lifetimes`]: oxeon_types::check::ClosureInfo::own_lifetimes
pub const STATIC: &str = "(static)";

/// Parameter `i` (not counting the closure itself), as an origin or a
/// place stored into, in [`closure_stores`]' pairs between two parameters
/// (`|x: &mut Vec<_>, y| x.push(y)`: `("(param 0)", "(param 1)")`) and in
/// [`STATIC`]'s; elsewhere a parameter is [`PARAM`].
pub fn param(i: usize) -> String {
    format!("(param {i})")
}

/// The index in [`param`]'s name.
pub fn param_index(name: &str) -> Option<usize> {
    name.strip_prefix("(param ")?
        .strip_suffix(')')?
        .parse()
        .ok()
}

/// An `into` that is the closure's result (`|| &a`): what it returns,
/// which the call it's passed to may store where it stores
/// (`m.entry(k).or_insert_with(|| &a)`).
pub const RETURN: &str = "(return)";

/// An origin in [`Checker::stores_from_env`]: a borrow, made at a block's
/// statement, that lasts only as long as a call of the closure.
const ESCAPE: &str = "(escape ";

fn escape(b: usize, i: usize) -> String {
    format!("{ESCAPE}{b} {i})")
}

/// For the closure `id` (with these generic arguments): the pairs of
/// capture fields `(into, from)` such that its body may store what `from`
/// holds (or a parameter, [`PARAM`]) through the reference `into`; and
/// stores from one parameter into another ([`param`]), and [`STATIC`]'s.
/// Worked out once per closure.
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
    let info = cx.types.closures.get(&id);
    let own = |i: usize| info.and_then(|c| c.own_lifetimes.get(i).copied()) == Some(true);
    let untyped = |j: usize| info.and_then(|c| c.untyped.get(j).copied()) == Some(true);
    let own_ref = |j: usize| info.and_then(|c| c.own_ref.get(j).copied()) == Some(true);
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |pair: (String, String)| {
        if !out.contains(&pair) {
            out.push(pair);
        }
    };
    for (into, from) in stores {
        let (i, j) = (param_index(&into), param_index(&from));
        if let Some(i) = i
            && own(i)
            && match j {
                Some(j) => j != i && untyped(j),
                None => from != PARAM_TARGET,
            }
        {
            push((STATIC.to_string(), from.clone()));
        }
        match (i, j) {
            // (A parameter whose reference is the closure's own: what it
            // stores is from behind it, `x.extend(k.iter().copied())` for
            // `k: &Vec<&'static str>`, not its argument's borrow.)
            (Some(i), Some(j)) if i != j && !own_ref(j) => push((into, from)),
            (Some(_), Some(_)) => {}
            _ => push((
                if i.is_some() { PARAM.to_string() } else { into },
                if j.is_some() { PARAM.to_string() } else { from },
            )),
        }
    }
    let stores = out;
    lock().insert(key, stores.clone());
    stores
}

/// What a value read from behind a reference that came from `origin`
/// comes from: [`PARAM_TARGET`] for a parameter, `*n` for capture `n`
/// (what the local captured holds).
fn target(origin: String) -> String {
    if param_index(&origin).is_some() {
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
        self.stores_from_env(None)
            .into_iter()
            .map(|(into, from, _)| (into, from))
            .collect()
    }

    /// [`Self::env_stores`], with the type each store goes into (what the
    /// reference stored through points to). Given which locals are
    /// constants, a borrow that lasts only as long as a call of the closure
    /// ([`Self::ends_with_call`]) is an origin of its own too, [`escape`]
    /// with its block and statement.
    fn stores_from_env(&self, constant: Option<&[bool]>) -> Vec<(String, String, Ty)> {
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
            .enumerate()
            .map(|(i, l)| (l, HashSet::from_iter([param(i)])))
            .collect();
        let escape = |b: usize, i: usize, rv: &Rvalue| -> Option<String> {
            let constant = constant?;
            match rv {
                Rvalue::Ref(_, p)
                    if self.body.blocks[b].info[i].kind != StatementKind::View
                        && self.ends_with_call(p, constant) =>
                {
                    Some(escape(b, i))
                }
                _ => None,
            }
        };
        let mut changed = true;
        while changed {
            changed = false;
            for (b, block) in self.body.blocks.iter().enumerate() {
                let mut flows: Vec<(Local, HashSet<String>)> = block
                    .statements
                    .iter()
                    .enumerate()
                    .map(|(i, Statement::Assign(dest, rv))| {
                        let mut o = value_origins(rv, &from);
                        o.extend(escape(b, i, rv));
                        (dest.local, o)
                    })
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
        let mut stores: Vec<(String, String, Ty)> = Vec::new();
        // What the closure returns, from its captures.
        let ret = self.body.local_ty(Local(0));
        if self.may_hold_reference(ret) {
            for w in from.get(&Local(0)).into_iter().flatten() {
                if param_index(w).is_none() && w != PARAM_TARGET && !w.starts_with(ESCAPE) {
                    stores.push((RETURN.to_string(), w.clone(), ret.clone()));
                }
            }
        }
        // (What's behind the reference stored through.)
        let behind = |r: &Place| match self.body.place_ty(r) {
            Ty::Ref(_, inner) => *inner,
            other => other,
        };
        let mut add = |into: HashSet<String>, what: HashSet<String>, ty: Ty| {
            for i in &into {
                for w in &what {
                    let store = (i.clone(), w.clone(), ty.clone());
                    if i != w && !stores.contains(&store) {
                        stores.push(store);
                    }
                }
            }
        };
        for (b, block) in self.body.blocks.iter().enumerate() {
            // `*r = x`, `r` from a capture.
            for (i, Statement::Assign(dest, rv)) in block.statements.iter().enumerate() {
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
                    let mut what = value_origins(rv, &from);
                    what.extend(escape(b, i, rv));
                    add(origins(&base, &from), what, behind(&base));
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
                    add(origins(r, &from), what, behind(r));
                }
            }
        }
        stores
    }

    /// Whether a borrow of `place` in a closure's body lasts only as long
    /// as a call of the closure: a borrow of one of the body's own values
    /// (a local, a parameter, a temporary not promoted to `'static`), of a
    /// capture moved into the closure, or of what a captured `&mut` points
    /// to (reborrowed through the closure, which a call lends only for the
    /// call), unless a shared reference on the way gives its own lifetime
    /// (`&*r` for a captured `r: &i32`, or `a` captured by reference).
    /// A closure that consumes itself owns what it captured: a `&mut` moved
    /// into it may be reborrowed for as long as it lives.
    fn ends_with_call(&self, place: &Place, constant: &[bool]) -> bool {
        if Some(place.local) != self.body.env {
            return self.through_reference(place).is_none()
                && !constant[place.local.index()]
                && place.local != Local::RETURN;
        }
        let consumes = self.body.owns_env
            || matches!(self.body.local_ty(place.local),
                Ty::Closure(id, generics) if (self.consumes)(*id, generics));
        let mut through_mut = false;
        for (j, p) in place.projection.iter().enumerate().rev() {
            if *p != Projection::Deref {
                continue;
            }
            let prefix = Place {
                local: place.local,
                projection: place.projection[..j].to_vec(),
            };
            match self.body.place_ty(&prefix) {
                Ty::Ref(true, _) => through_mut = true,
                Ty::Box(_) => {}
                _ => return false,
            }
        }
        !(through_mut && consumes)
    }

    /// In a closure's body, a borrow that lasts only as long as the call
    /// ([`Self::ends_with_call`]) stored where a capture points, which
    /// outlives the call (rustc's E0521; E0597 for the body's own values):
    /// `move || p.push(&a)` for a capture `p: &mut Vec<&i32>` and an `a`
    /// moved in, `|| r = &mut y`, `|| { let s = 5; p.push(&s); }`.
    pub(super) fn check_closure_escapes(&mut self) {
        let Some(env) = self.body.env else {
            return;
        };
        let constant = self.constants();
        let mut reported = HashSet::default();
        for (into, from, holder) in self.stores_from_env(Some(&constant)) {
            let Some(at) = from.strip_prefix(ESCAPE).and_then(|r| r.strip_suffix(')')) else {
                continue;
            };
            let capture = into.trim_start_matches('*');
            let Some((b, i)) = at
                .split_once(' ')
                .and_then(|(b, i)| Some((b.parse::<usize>().ok()?, i.parse::<usize>().ok()?)))
            else {
                continue;
            };
            let Some(Statement::Assign(_, Rvalue::Ref(_, place))) =
                self.body.blocks[b].statements.get(i)
            else {
                continue;
            };
            // (A capture, not a parameter or another such borrow; and only
            // where what's stored into can point into what's borrowed:
            // `p.extend(q.iter())` copies the references `q` holds.)
            if capture.starts_with('(')
                || !self.may_point_into(&holder, &self.body.place_ty(place))
                || !reported.insert((b, i))
            {
                continue;
            }
            let span = self.body.blocks[b].info[i].span;
            let name = match self.body.local_ty(env) {
                Ty::Closure(id, _) => capture
                    .parse::<usize>()
                    .ok()
                    .and_then(|c| self.types.closures.get(id)?.captures.get(c))
                    .map(|c| c.name(self.res)),
                _ => None,
            }
            .unwrap_or_else(|| capture.to_string());
            let own = place.local;
            let d = if own == env {
                Diagnostic::error("borrowed data escapes outside of closure", span)
                    .with_code("E0521")
                    .with_label(span, "a temporary borrow escapes the closure body here")
                    .with_note(format!(
                        "`{name}` is declared outside the closure, so any data borrowed \
                         inside the closure cannot be stored into it"
                    ))
            } else if self.body.locals[own.index()].name.is_none() {
                Diagnostic::error("temporary value dropped while borrowed", span)
                    .with_code("E0716")
                    .with_label(
                        span,
                        format!("creates a temporary value which is freed while still in use, but stored in `{name}`, declared outside the closure"),
                    )
            } else {
                let what = self.describe(place);
                let mut d = Diagnostic::error(format!("`{what}` does not live long enough"), span)
                    .with_code("E0597")
                    .with_label(
                        span,
                        format!("stored in `{name}`, declared outside the closure, which requires that `{what}` outlives the call"),
                    );
                if let Some((.., end)) = self.body.dead.iter().find(|(l, ..)| *l == own) {
                    d = d.with_label(*end, format!("`{what}` dropped here while still borrowed"));
                }
                d
            };
            self.error(d);
        }
    }

    /// What a closure stores where its parameter's type has lifetimes of
    /// its own ([`STATIC`]) must be borrowed for `'static` (rustc's E0597):
    /// a capture's loans where the closure is made (`let f = |x: &mut
    /// Vec<&str>| x.push(&s);`), and the loans of an argument for a
    /// parameter whose type was left out where it's called (`f(&mut out,
    /// &n)` for `|x: &mut Vec<&i32>, y| x.push(y)`).
    pub(super) fn check_own_lifetimes(
        &mut self,
        loans: &[Loan],
        carriers: &[HashSet<Local>],
        constant: &[bool],
        reachable: &[bool],
    ) {
        // (Each loan held by one of `holders`, with where it's required.)
        let mut found: Vec<(Vec<Local>, Span)> = Vec::new();
        for (b, block) in self.body.blocks.iter().enumerate() {
            if !reachable[b] {
                continue;
            }
            for (i, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate() {
                let Rvalue::Aggregate(AggregateKind::Closure(id), fields) = rvalue else {
                    continue;
                };
                let generics = match self.body.place_ty(dest) {
                    Ty::Closure(_, g) => g,
                    _ => continue,
                };
                for (into, from) in (self.env_stores)(*id, &generics) {
                    if into != STATIC {
                        continue;
                    }
                    // (`*n`: what capture `n`, a reference, points to holds.)
                    let (name, behind) = match from.strip_prefix('*') {
                        Some(n) => (n, true),
                        None => (from.as_str(), false),
                    };
                    let holders: Vec<Local> = fields
                        .iter()
                        .filter(|(n, _)| n == name)
                        .filter_map(|(_, op)| match op {
                            Operand::Copy(p) if p.projection.is_empty() => Some(p.local),
                            _ => None,
                        })
                        .flat_map(|l| {
                            if behind {
                                self.borrowed_from(l)
                            } else {
                                vec![l]
                            }
                        })
                        .collect();
                    found.push((holders, block.info[i].span));
                }
            }
            if let Terminator::CallClosure {
                closure,
                generics,
                args,
                ..
            } = &block.terminator
            {
                for (into, from) in (self.env_stores)(*closure, generics) {
                    if into != STATIC {
                        continue;
                    }
                    let Some(j) = param_index(&from) else {
                        continue;
                    };
                    if let Some(Operand::Copy(p)) = args.get(j + 1) {
                        found.push((vec![p.local], block.terminator_span));
                    }
                }
            }
        }
        for (holders, at) in found {
            for (l, loan) in loans.iter().enumerate() {
                if loan.place.projection.contains(&Projection::Deref)
                    || constant[loan.place.local.index()]
                    || !holders.iter().any(|h| carriers[l].contains(h))
                {
                    continue;
                }
                let what = self.describe(&loan.place);
                self.error(
                    Diagnostic::error(format!("`{what}` does not live long enough"), loan.span)
                        .with_code("E0597")
                        .with_label(
                            at,
                            format!("argument requires that `{what}` is borrowed for `'static`"),
                        )
                        .with_note(
                            "a closure parameter's type written with `&` inside a reference \
                             (`|x: &mut Vec<&str>|`) has lifetimes of the closure's own, \
                             which only `'static` outlives",
                        ),
                );
            }
        }
    }

    /// The parameter a loan of one of this body's own values reaches,
    /// where its type has a lifetime the caller chose (`x` in `fn g(x: &mut
    /// Vec<&i32>) { let s = 5; x.push(&s); }`, or `x = &mut l`): that
    /// lifetime outlives the call, so the loan would dangle once it returns
    /// (rustc's E0597). Only a parameter whose type can hold a reference
    /// carries one (`out` in `out.extend(v.iter().copied())`, a `&mut
    /// Vec<i32>`, holds no borrow of `v`), and only one whose references
    /// can point into what the local owns ([`Self::may_point_into`]): the
    /// `&'a i32`s copied out of a local `l: Vec<&'a i32>` into a `&mut
    /// Vec<&'a i32>` (`x.extend(l.iter().copied())`) borrow what `l` points
    /// to, not `l`, as rustc's regions say. What's behind a reference
    /// parameter is what it holds, unless the parameter itself is assigned
    /// (`x = &mut l`). A query holds none: what it reads is the world's
    /// (`exclaim(&mut texts, e)` with an `e` from a borrowed query's rows).
    pub(super) fn escapes_into_param(
        &self,
        loan: &Loan,
        carriers: &HashSet<Local>,
        constant: &[bool],
    ) -> Option<Local> {
        let own = loan.place.local;
        if loan.place.projection.contains(&Projection::Deref)
            || constant[own.index()]
            || own == Local::RETURN
            || Some(own) == self.body.env
        {
            return None;
        }
        let target = self.body.place_ty(&loan.place);
        self.body.args().find(|&p| {
            let ty = self.body.local_ty(p);
            let holder = match ty {
                Ty::Ref(_, inner) if !self.assigned_whole(p) => inner,
                _ => ty,
            };
            p != own
                && Some(p) != self.body.env
                && carriers.contains(&p)
                && self.may_hold_reference(ty)
                && !matches!(holder, Ty::Query(..))
                && self.may_point_into(holder, &target)
        })
    }

    /// Whether `local` is assigned anew in the body, not only through
    /// (`x = &mut l`, not `*x = ..` or `x.push(..)`), from something
    /// other than another parameter (`x = y`, `x = &mut *y`).
    fn assigned_whole(&self, local: Local) -> bool {
        let whole = |d: &Place| d.local == local && d.projection.is_empty();
        let param = |p: &Place| self.body.args().any(|a| a == p.local);
        self.body.blocks.iter().any(|b| {
            b.terminator.dest().is_some_and(whole)
                || b.statements.iter().any(|Statement::Assign(dest, rvalue)| {
                    whole(dest)
                        && !matches!(rvalue,
                            Rvalue::Use(Operand::Copy(p)) | Rvalue::Ref(_, p) if param(p))
                })
        })
    }

    /// A loan of a local (or a temporary) that reaches a parameter
    /// ([`Self::escapes_into_param`]) doesn't live long enough.
    pub(super) fn check_stores_into_params(
        &mut self,
        loans: &[Loan],
        carriers: &[HashSet<Local>],
        constant: &[bool],
    ) {
        for (l, loan) in loans.iter().enumerate() {
            let Some(param) = self.escapes_into_param(loan, &carriers[l], constant) else {
                continue;
            };
            let own = loan.place.local;
            let decl = &self.body.locals[param.index()];
            let name = decl.name.clone().unwrap_or_default();
            let lifetime = decl.span.map(|s| {
                (
                    s,
                    format!("`{name}`'s type has a lifetime its caller chose, `'1`"),
                )
            });
            let end = self
                .body
                .dead
                .iter()
                .find(|(local, ..)| *local == own)
                .map(|(.., end)| *end);
            let mut d = if self.body.locals[own.index()].name.is_none() {
                Diagnostic::error("temporary value dropped while borrowed", loan.span)
                    .with_code("E0716")
                    .with_label(
                        loan.span,
                        format!("creates a temporary value which is freed while still in use, but stored in `{name}`, which requires that borrow lasts for `'1`"),
                    )
            } else {
                let what = self.describe(&loan.place);
                let mut d = Diagnostic::error(
                    format!("`{what}` does not live long enough"),
                    loan.span,
                )
                .with_code("E0597")
                .with_label(
                    loan.span,
                    format!(
                        "stored in `{name}`, which requires that `{what}` is borrowed for `'1`"
                    ),
                );
                if let Some(end) = end {
                    d = d.with_label(end, format!("`{what}` dropped here while still borrowed"));
                }
                d
            };
            if let Some((span, label)) = lifetime {
                d = d.with_label(span, label);
            }
            self.error(d.with_note(
                "what a parameter holds outlives the function: store an owned value instead",
            ));
        }
    }

    /// The locals the reference in `l` was made from (`r` for `l = &r`).
    fn borrowed_from(&self, l: Local) -> Vec<Local> {
        self.body
            .blocks
            .iter()
            .flat_map(|b| &b.statements)
            .filter_map(|Statement::Assign(dest, rv)| match rv {
                Rvalue::Ref(_, p) if dest.local == l && dest.projection.is_empty() => Some(p.local),
                _ => None,
            })
            .collect()
    }
}
