//! What a value's type says about the borrows it can hold: a call's result
//! holds only those its type can (`Vec<&str>` points at text, never into a
//! `[&str; 2]`).

use oxeon_types::Ty;
use oxeon_types::fast::{HashMap, HashSet};

use super::Checker;

impl Checker<'_> {
    /// `ty` with its type parameters as `()`, for what a function's result
    /// can borrow from a parameter whose lifetime it doesn't name: a value
    /// of a type parameter (`-> Option<K>`) was chosen by the caller before
    /// that borrow began, so it can't hold it, as in Rust (a bound can make
    /// one from a borrow of what its own lifetime names only).
    pub(super) fn erase_params(ty: &Ty) -> Ty {
        Self::erase_params_but(ty, &HashSet::default())
    }

    /// `ty` with the type parameters no bound can make from a borrow a body
    /// makes as `()`: a value of one was chosen by the caller before any
    /// borrow in the body began, so it holds none of them. One a bound can
    /// make from such a borrow (`T` in `T: From<&'a mut i32>`, see
    /// [`oxeon_types::TypeckResults::borrow_params`]) stays: it may.
    pub(super) fn erase_free_params(&self, ty: &Ty) -> Ty {
        Self::erase_params_but(ty, &self.types.borrow_params)
    }

    fn erase_params_but(ty: &Ty, keep: &HashSet<oxeon_types::resolve::DefId>) -> Ty {
        fn params(
            ty: &Ty,
            keep: &HashSet<oxeon_types::resolve::DefId>,
            out: &mut HashMap<oxeon_types::resolve::DefId, Ty>,
        ) {
            match ty {
                Ty::Param(d) if !keep.contains(d) => {
                    out.insert(*d, Ty::Tuple(Vec::new()));
                }
                Ty::Adt(_, ts) | Ty::Tuple(ts) | Ty::Dyn(_, ts, _) => {
                    ts.iter().for_each(|t| params(t, keep, out))
                }
                Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => {
                    params(t, keep, out)
                }
                Ty::FnPtr(ps, r) => {
                    ps.iter().for_each(|t| params(t, keep, out));
                    params(r, keep, out);
                }
                _ => {}
            }
        }
        let mut map = HashMap::default();
        params(ty, keep, &mut map);
        ty.subst(&map)
    }

    /// Whether a value of type `holder` may hold a reference into memory a
    /// value of type `target` owns, from the types alone: `Vec<&str>` points
    /// only at text, never into a `[&str; 2]` or a struct of `&str`s (what
    /// those hold, it may). Rust's lifetimes say as much: `to_vec` on a
    /// `&'a [&'b str]` gives a `Vec<&'b str>`. When either type doesn't say
    /// (a type parameter, `dyn`, a type with a lifetime parameter, which
    /// holds an address), it may.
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
            // `Box<dyn Trait>` holds no borrow (see `may_hold_reference`);
            // one with a lifetime (`+ 'a`) doesn't say what.
            Ty::Dyn(_, _, auto) => !auto.borrows(),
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
    /// The fields of a struct or enum, every variant's.
    fn all_fields(&self, def: oxeon_types::DefId) -> Vec<&Ty> {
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
    }

    /// Whether a value of type `ty` can be changed through a shared
    /// reference to it: it holds a cell (`Cell`, `RefCell`, a lock, ...),
    /// or a shared reference to one. A `&Cell<Option<T>>` argument can
    /// store a `&mut` passed beside it.
    pub(super) fn interior_mut(&self, ty: &Ty) -> bool {
        self.interior_mut_in(ty, &mut HashSet::default())
    }

    fn interior_mut_in(&self, ty: &Ty, seen: &mut HashSet<oxeon_types::DefId>) -> bool {
        const CELLS: &[&str] = &[
            "Cell",
            "RefCell",
            "UnsafeCell",
            "OnceCell",
            "LazyCell",
            "Mutex",
            "RwLock",
            "OnceLock",
            "LazyLock",
        ];
        match ty {
            Ty::Adt(d, ts) => {
                if self.in_library(*d) {
                    CELLS.contains(&self.res.def(*d).name.as_str())
                        || ts.iter().any(|t| self.interior_mut_in(t, seen))
                } else {
                    ts.iter().any(|t| self.interior_mut_in(t, seen))
                        || (seen.insert(*d)
                            && self
                                .all_fields(*d)
                                .into_iter()
                                .any(|t| self.interior_mut_in(t, seen)))
                }
            }
            Ty::Tuple(ts) => ts.iter().any(|t| self.interior_mut_in(t, seen)),
            Ty::Ref(false, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) => {
                self.interior_mut_in(t, seen)
            }
            _ => false,
        }
    }

    /// Whether dropping a value of type `ty` may use the borrows it holds:
    /// it holds (by value, in a field, a box or a collection) a value of a
    /// type with an `impl Drop` that may hold a borrow. The library's
    /// collections and boxes don't use their elements' borrows themselves
    /// (Rust's `#[may_dangle]`), only through their elements' drops:
    /// `Vec<&T>` doesn't, `Vec<H<'a>>` does; its guards (`Ref<'b, T>`,
    /// `MutexGuard<'a, T>`) use their own.
    pub(super) fn drop_uses_borrows(&self, ty: &Ty) -> bool {
        self.drop_uses_in(ty, &mut HashSet::default())
    }

    fn drop_uses_in(&self, ty: &Ty, seen: &mut HashSet<Ty>) -> bool {
        if !seen.insert(ty.clone()) {
            return false;
        }
        match ty {
            Ty::Adt(d, ts) => {
                let library = self.in_library(*d);
                if crate::drops::has_drop_impl(self.res, self.types, *d)
                    && self.may_hold_reference(ty)
                    && (!library || self.types.adt_lifetimes.contains(d))
                {
                    return true;
                }
                if ts.iter().any(|t| self.drop_uses_in(t, seen)) {
                    return true;
                }
                if library {
                    return false;
                }
                let generics = self.adts.generics.get(d);
                let map: HashMap<oxeon_types::DefId, Ty> = generics
                    .into_iter()
                    .flatten()
                    .copied()
                    .zip(ts.iter().cloned())
                    .collect();
                self.all_fields(*d)
                    .into_iter()
                    .any(|f| self.drop_uses_in(&f.subst(&map), seen))
            }
            Ty::Tuple(ts) => ts.iter().any(|t| self.drop_uses_in(t, seen)),
            Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) => self.drop_uses_in(t, seen),
            Ty::Closure(id, args) => self.types.closures.get(id).is_some_and(|c| {
                let map = c
                    .generics
                    .iter()
                    .copied()
                    .zip(args.iter().cloned())
                    .collect();
                c.captures
                    .iter()
                    .any(|cap| self.drop_uses_in(&cap.stored_ty().subst(&map), seen))
            }),
            // `T::Out` for `T: Mk<'a>`: its drop may use what it borrows,
            // for all the body knows.
            Ty::Assoc(..) => match self.types.normalize(ty) {
                Ty::Assoc(..) => self.assoc_of_borrow_param(ty),
                t => self.drop_uses_in(&t, seen),
            },
            _ => false,
        }
    }

    /// Whether what's stored through field `a` of a value of type `ty` may
    /// be kept by field `b` too: a struct's fields whose referents name a
    /// lifetime parameter in common (`x: &'a mut Vec<&'b i32>` and `y:
    /// &'a mut Vec<&'b i32>` share `'b`), as rustc's lifetimes tie them.
    pub(super) fn fields_share(&self, ty: &Ty, a: &str, b: &str) -> bool {
        let Ty::Adt(d, _) = ty else {
            return false;
        };
        let Some(fields) = self.types.adt_field_lifetimes.get(d) else {
            return false;
        };
        // The lifetimes in what a field points to (not a `&'a mut`'s own).
        let inner = |f: &str| -> Vec<&String> {
            let outer = self
                .adts
                .structs
                .get(d)
                .is_some_and(|fs| fs.iter().any(|(n, t)| n == f && matches!(t, Ty::Ref(..))));
            fields
                .iter()
                .find(|(n, _)| n == f)
                .map(|(_, ls)| {
                    ls.iter()
                        .skip(usize::from(outer))
                        .filter(|l| *l != "'static")
                        .collect()
                })
                .unwrap_or_default()
        };
        let of_b = inner(b);
        inner(a).iter().any(|l| of_b.contains(l))
    }

    /// Whether field `f` of a value of type `ty` is a `&mut` whose own
    /// lifetime its referent's type names too (`&'a mut Vec<&'a i32>`).
    pub(super) fn field_ties_borrow(&self, ty: &Ty, f: &str) -> bool {
        let Ty::Adt(d, _) = ty else {
            return false;
        };
        let is_ref = self.adts.structs.get(d).is_some_and(|fs| {
            fs.iter()
                .any(|(n, t)| n == f && matches!(t, Ty::Ref(true, _)))
        });
        is_ref
            && (self.types.adt_field_lifetimes.get(d))
                .and_then(|fields| fields.iter().find(|(n, _)| n == f))
                .is_some_and(|(_, ls)| {
                    ls.len() > 1 && ls[0] != "'static" && ls[1..].contains(&ls[0])
                })
    }

    /// Whether the reference `r` is put in such a field
    /// ([`Self::field_ties_borrow`]): what it borrows then holds the borrow
    /// itself, as long as it's used.
    pub(super) fn ties_own_borrow(&self, r: crate::Local) -> bool {
        self.body.blocks.iter().any(|b| {
            b.statements.iter().any(|crate::Statement::Assign(dest, rv)| {
                matches!(rv, crate::Rvalue::Aggregate(_, fields) if fields.iter().any(|(name, op)| {
                    matches!(op, crate::Operand::Copy(p) if p.local == r && p.projection.is_empty())
                        && self.field_ties_borrow(&self.body.place_ty(dest), name)
                }))
            })
        })
    }
}
