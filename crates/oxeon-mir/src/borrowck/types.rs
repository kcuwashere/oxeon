//! What a value's type says about the borrows it can hold: a call's result
//! holds only those its type can (`Vec<&str>` points at text, never into a
//! `[&str; 2]`).

use oxeon_types::Ty;
use oxeon_types::fast::{HashMap, HashSet};

use super::Checker;

impl Checker<'_> {
    /// Whether a value of type `holder` may hold a reference into memory a
    /// value of type `target` owns, from the types alone: `Vec<&str>` points
    /// only at text, never into a `[&str; 2]` or a struct of `&str`s (what
    /// those hold, it may). Rust's lifetimes say as much: `to_vec` on a
    /// `&'a [&'b str]` gives a `Vec<&'b str>`. When either type doesn't say
    /// (a type parameter, `dyn`, a type with a lifetime parameter, which
    /// holds an address), it may.
    /// `ty` with its type parameters as `()`, for what a function's result
    /// can borrow from a parameter whose lifetime it doesn't name: a value
    /// of a type parameter (`-> Option<K>`) was chosen by the caller before
    /// that borrow began, so it can't hold it, as in Rust.
    pub(super) fn erase_params(ty: &Ty) -> Ty {
        fn params(ty: &Ty, out: &mut HashMap<oxeon_types::resolve::DefId, Ty>) {
            match ty {
                Ty::Param(d) => {
                    out.insert(*d, Ty::Tuple(Vec::new()));
                }
                Ty::Adt(_, ts) | Ty::Tuple(ts) | Ty::Dyn(_, ts, _) => {
                    ts.iter().for_each(|t| params(t, out))
                }
                Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                    params(t, out)
                }
                Ty::FnPtr(ps, r) => {
                    ps.iter().for_each(|t| params(t, out));
                    params(r, out);
                }
                _ => {}
            }
        }
        let mut map = HashMap::default();
        params(ty, &mut map);
        ty.subst(&map)
    }

    pub(super) fn may_point_into(&self, holder: &Ty, target: &Ty) -> bool {
        let mut pointees = Vec::new();
        if !self.pointees(holder, &mut pointees) {
            return true;
        }
        // A value with no references (`Option<()>`) points at nothing.
        if pointees.is_empty() {
            return false;
        }
        let mut owned = HashSet::default();
        if !self.owned(target, &mut owned, &mut HashSet::default(), false) {
            return true;
        }
        pointees.iter().any(|u| {
            let mut inner = HashSet::default();
            !self.owned(u, &mut inner, &mut HashSet::default(), false) || !inner.is_disjoint(&owned)
        })
    }

    /// The types the references in a value of type `ty` point to (`&T`'s
    /// `T`, and what `T`'s references point to); `false` when the type
    /// doesn't say.
    fn pointees(&self, ty: &Ty, out: &mut Vec<Ty>) -> bool {
        match ty {
            Ty::Ref(_, u) => {
                out.push((**u).clone());
                self.pointees(u, out)
            }
            Ty::Tuple(ts) => ts.iter().all(|t| self.pointees(t, out)),
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) | Ty::Box(t) => self.pointees(t, out),
            Ty::Adt(d, ts) => {
                !self.types.adt_lifetimes.contains(d)
                    && !self.fields_hold_reference(*d, &mut HashSet::default())
                    && ts.iter().all(|t| self.pointees(t, out))
            }
            Ty::Closure(id, args) => self.types.closures.get(id).is_some_and(|c| {
                let map = c
                    .generics
                    .iter()
                    .copied()
                    .zip(args.iter().cloned())
                    .collect();
                c.captures
                    .iter()
                    .all(|cap| self.pointees(&cap.stored_ty().subst(&map), out))
            }),
            // `Box<dyn Trait>` holds no borrow (see `may_hold_reference`).
            Ty::Dyn(..) => true,
            Ty::Param(_) | Ty::Assoc(..) | Ty::Unknown | Ty::Infer(_) | Ty::Query(..) => false,
            _ => true,
        }
    }

    /// The types of the memory a value of type `ty` owns, itself included:
    /// its fields, elements, and what its collections and boxes hold, but
    /// not what its references point to. An array, a slice and a `Vec` are
    /// one shape (`[T]`), as are text and bytes (`[u8]`: `as_bytes`,
    /// `from_utf8`). `false` when the type doesn't say.
    fn owned(
        &self,
        ty: &Ty,
        out: &mut HashSet<Ty>,
        seen: &mut HashSet<oxeon_types::DefId>,
        in_field: bool,
    ) -> bool {
        let vec = self.res.lang(oxeon_types::LangItem::Vec);
        let shape = match ty {
            Ty::Array(t, _) => Ty::Slice(t.clone()),
            Ty::Adt(d, ts) if Some(*d) == vec && ts.len() == 1 => {
                Ty::Slice(Box::new(ts[0].clone()))
            }
            Ty::Str => Ty::Slice(Box::new(Ty::Int(oxeon_types::IntTy::U8))),
            _ => ty.clone(),
        };
        out.insert(shape);
        match ty {
            Ty::Ref(..) => true,
            Ty::Tuple(ts) => ts.iter().all(|t| self.owned(t, out, seen, in_field)),
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) | Ty::Box(t) => {
                self.owned(t, out, seen, in_field)
            }
            Ty::Str => self.owned(&Ty::Int(oxeon_types::IntTy::U8), out, seen, in_field),
            Ty::Adt(d, ts) => {
                // A type with a lifetime parameter and no field of its type
                // parameters' (`Iter<'a, T>`, an address and positions)
                // borrows its elements; others own them, through fields or
                // an address (`Vec<T>`).
                let borrows_args = self.types.adt_lifetimes.contains(d)
                    && !self.fields_own_param(*d, &mut HashSet::default());
                if !borrows_args && !ts.iter().all(|t| self.owned(t, out, seen, in_field)) {
                    return false;
                }
                if !seen.insert(*d) {
                    return true;
                }
                let mut fields: Vec<&Ty> = Vec::new();
                if let Some(list) = self.adts.structs.get(d) {
                    fields.extend(list.iter().map(|(_, t)| t));
                }
                if let Some(variants) = self.adts.enums.get(d) {
                    fields.extend(
                        variants
                            .iter()
                            .flat_map(|(_, list)| list.iter().map(|(_, t)| t)),
                    );
                }
                fields.into_iter().all(|t| self.owned(t, out, seen, true))
            }
            // A type parameter in a field is one of the type arguments,
            // done above.
            Ty::Param(_) => in_field,
            Ty::Dyn(..)
            | Ty::Closure(..)
            | Ty::Assoc(..)
            | Ty::Unknown
            | Ty::Infer(_)
            | Ty::Query(..) => false,
            _ => true,
        }
    }

    /// Whether a struct's or enum's fields hold a value of one of its type
    /// parameters' types, not behind a reference (`handle: JoinHandle<T>`).
    fn fields_own_param(
        &self,
        def: oxeon_types::DefId,
        seen: &mut HashSet<oxeon_types::DefId>,
    ) -> bool {
        fn owns(ty: &Ty) -> bool {
            match ty {
                Ty::Param(_) | Ty::Assoc(..) | Ty::Unknown => true,
                Ty::Ref(..) => false,
                Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().any(owns),
                Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) | Ty::Box(t) => owns(t),
                _ => false,
            }
        }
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
        fields.into_iter().any(owns)
    }
}
