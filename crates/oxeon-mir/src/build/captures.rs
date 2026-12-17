//! What a closure captured, in its body and where it's made.
//!
//! A captured variable is lowered as a field of the closure value with a
//! name of its own (`upvar 12`), as if all of it were there. Once the body
//! is built, [`Builder::resolve_captures`] turns each place in such a
//! field into the one in the capture that holds it: `p.a.x`, where the
//! closure captured `p.a` by reference as its capture 0, is `(*env.0).x`.

use oxeon_types::check::{Capture, CaptureMode, CaptureStep};

use super::boxed::{rvalue_places_mut, terminator_places_mut};
use super::*;

/// A capture, as places in the body name it.
pub(super) struct Captured {
    /// The variable's field and the way to the place, without types.
    upvar: String,
    path: Vec<CaptureStep>,
    /// Where the closure value has it.
    place: Place,
    by_ref: bool,
}

fn upvar_name(def: DefId) -> String {
    format!("upvar {}", def.0)
}

/// Whether a projection takes a capture's step.
fn same_step(p: &Projection, step: &CaptureStep) -> bool {
    match (p, step) {
        (Projection::Deref, CaptureStep::Deref) => true,
        (Projection::Field { name, .. }, CaptureStep::Field { name: n, .. }) => name == n,
        (Projection::Downcast(d), CaptureStep::Variant(v)) => d == v,
        _ => false,
    }
}

impl Builder<'_> {
    /// Declares what the closure whose body this is captured, in its value
    /// `env`.
    pub(super) fn declare_captures(&mut self, env: Local, captures: &[Capture]) -> Result<()> {
        for (i, c) in captures.iter().enumerate() {
            let mut place = Place::local(env);
            place.projection.push(Projection::Field {
                name: i.to_string(),
                ty: self.types.normalize(&c.stored_ty().subst(&self.subst)),
            });
            self.captures.push(Captured {
                upvar: upvar_name(c.def),
                path: c.path.clone(),
                place,
                by_ref: c.mode != CaptureMode::Value,
            });
        }
        Ok(())
    }

    /// The queries the closure holds a reference to (`&q`, `&mut q`, or a
    /// `&Query` it was lent, by value) or holds (`move`, the system's
    /// own, laid out as a `&Query`): each reborrowed into a local of
    /// its own at the body's start, which the variable then stands for,
    /// so the query is used through a local as a lent one is
    /// ([`Builder::query_local`]). Code generation loads its rows and
    /// count from the closure's value there. (After the parameters'
    /// locals, which come first.)
    pub(super) fn capture_queries(&mut self, env: Local, captures: &[Capture]) {
        for (i, c) in captures.iter().enumerate() {
            let mut field = Place::local(env);
            field.projection.push(Projection::Field {
                name: i.to_string(),
                ty: self.types.normalize(&c.stored_ty().subst(&self.subst)),
            });
            self.capture_query(c, &field);
        }
    }

    fn capture_query(&mut self, c: &Capture, field: &Place) {
        let stored = self.types.normalize(&c.stored_ty().subst(&self.subst));
        // A query moved in (`move |e| q.get(e)`, the system's own): held
        // as a lent one is, its rows and count, and reborrowed from the
        // closure's value, `&mut` if the variable is `mut` (a `move`
        // closure's copy is), as rustc lets `get_mut` through it.
        if let (Ty::Query(..), CaptureMode::Value, []) = (&stored, c.mode, c.path.as_slice()) {
            let mutable = self.res.def(c.def).mutable;
            let local = self.new_local(Ty::Ref(mutable, Box::new(stored.clone())), None);
            self.assign(Place::local(local), Rvalue::Ref(mutable, field.clone()));
            let mut place = Place::local(local);
            place.projection.push(Projection::Deref);
            self.query_captures.insert(c.def, place);
            self.held_queries.insert(c.def, field.clone());
            return;
        }
        let Ty::Ref(mutable, inner) = &stored else {
            return;
        };
        if !matches!(**inner, Ty::Query(..)) {
            return;
        }
        // The variable is the query (captured by reference), or a
        // `&Query` (its `*q` captured by reference, or itself moved in).
        let deref = match (c.mode, c.path.as_slice()) {
            (CaptureMode::Ref | CaptureMode::Mut, []) => true,
            (CaptureMode::Ref | CaptureMode::Mut, [CaptureStep::Deref])
            | (CaptureMode::Value, []) => false,
            _ => return,
        };
        let local = self.new_local(stored.clone(), None);
        let mut source = field.clone();
        source.projection.push(Projection::Deref);
        self.assign(Place::local(local), Rvalue::Ref(*mutable, source));
        let mut place = Place::local(local);
        if deref {
            place.projection.push(Projection::Deref);
        }
        self.query_captures.insert(c.def, place);
    }

    /// The place of a variable from outside the closure whose body this is
    /// (`None` elsewhere, and for the body's own variables).
    pub(super) fn captured(&self, def: DefId) -> Option<Place> {
        let env = self.env?;
        if self.vars.contains_key(&def)
            || !matches!(self.res.def(def).kind, DefKind::Local | DefKind::Param)
        {
            return None;
        }
        if let Some(place) = self.query_captures.get(&def) {
            return Some(place.clone());
        }
        let mut place = Place::local(env);
        place.projection.push(Projection::Field {
            name: upvar_name(def),
            ty: self.binding_ty(def).ok()?,
        });
        Some(place)
    }

    /// The place a closure made here captures.
    pub(super) fn capture_place(&self, c: &Capture) -> Result<Place> {
        let mut place = match self.vars.get(&c.def) {
            Some(&local) => Place::local(local),
            None => self
                .captured(c.def)
                .ok_or("captures a variable it can't find")?,
        };
        for step in &c.path {
            place.projection.push(match step {
                CaptureStep::Deref => Projection::Deref,
                CaptureStep::Field { name, ty, .. } => Projection::Field {
                    name: name.clone(),
                    ty: self.types.normalize(&ty.subst(&self.subst)),
                },
                CaptureStep::Variant(v) => Projection::Downcast(*v),
            });
        }
        Ok(place)
    }
}

/// Puts what the closure captured where `body`, its body, uses it.
pub(super) fn resolve_captures(body: &mut Body, env: Local, captures: &[Captured]) -> Result<()> {
    let mut missed = false;
    let mut resolve = |p: &mut Place| {
        if p.local != env {
            return;
        }
        let Some(Projection::Field { name, .. }) = p.projection.first() else {
            return;
        };
        if !name.starts_with("upvar ") {
            return;
        }
        let rest = &p.projection[1..];
        for c in captures.iter().filter(|c| c.upvar == *name) {
            let shared = rest
                .iter()
                .zip(&c.path)
                .take_while(|(p, s)| same_step(p, s))
                .count();
            if shared == c.path.len() {
                let mut place = c.place.clone();
                if c.by_ref {
                    place.projection.push(Projection::Deref);
                }
                place.projection.extend_from_slice(&rest[shared..]);
                *p = place;
                return;
            }
            // `r` itself (or a slice reference's length), where `*r` was
            // captured by reference: that reference.
            if c.by_ref && c.path[shared..] == [CaptureStep::Deref] {
                let mut place = c.place.clone();
                place.projection.extend_from_slice(&rest[shared..]);
                *p = place;
                return;
            }
        }
        missed = true;
    };
    for b in &mut body.blocks {
        for Statement::Assign(place, rvalue) in &mut b.statements {
            resolve(place);
            rvalue_places_mut(rvalue, &mut resolve);
        }
        terminator_places_mut(&mut b.terminator, &mut resolve);
    }
    if missed {
        return Err("has a closure using more of a variable than it's known to capture".to_owned());
    }
    Ok(())
}
