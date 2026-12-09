//! The structs and enums of a file: their fields, and enum variants in
//! declaration order (a variant's index is its discriminant). Shared by
//! lowering and by code generation, which lays them out in memory.

use oxeon_types::fast::{HashMap, HashSet};

use oxeon_syntax::ast;
use oxeon_types::{AssocValue, DefId, DefKind, FloatTy, IntTy, Resolution, Ty, TypeckResults};

use crate::build::def_named;

/// A struct's or variant's fields: name (or tuple index) and type.
pub type FieldList = Vec<(String, Ty)>;

#[derive(Debug, Default, Clone)]
pub struct AdtTable {
    /// Each struct's fields; generic ones use [`Ty::Param`] for their
    /// parameters (see [`AdtTable::fields_in`]).
    pub structs: HashMap<DefId, FieldList>,
    /// The generic parameters of each struct and enum.
    pub generics: HashMap<DefId, Vec<DefId>>,
    /// Each enum's variants, in order.
    pub enums: HashMap<DefId, Vec<(DefId, FieldList)>>,
    /// Each variant's enum and index.
    pub variants: HashMap<DefId, (DefId, usize)>,
    /// Impls' associated types, to resolve fields that use them
    /// (`Option<I::Item>`) once the type arguments are known.
    pub assoc_values: Vec<AssocValue>,
    /// The structs with a `?Sized` parameter (`RcBox<T: ?Sized>`): their
    /// last field is laid out at a multiple of the largest alignment, so
    /// that it's at the same place whatever type it is, a `dyn Trait`'s
    /// value included.
    pub maybe_unsized: HashSet<DefId>,
}

impl AdtTable {
    /// Collects the structs and enums in `items` (and in inline modules).
    /// Adds another table's structs and enums (the library's).
    pub(crate) fn extend(&mut self, other: &AdtTable) {
        self.structs
            .extend(other.structs.iter().map(|(k, v)| (*k, v.clone())));
        self.generics
            .extend(other.generics.iter().map(|(k, v)| (*k, v.clone())));
        self.enums
            .extend(other.enums.iter().map(|(k, v)| (*k, v.clone())));
        self.variants
            .extend(other.variants.iter().map(|(k, v)| (*k, *v)));
        self.maybe_unsized
            .extend(other.maybe_unsized.iter().copied());
    }

    /// Takes the types of fields that use associated types (`I::Item`)
    /// from the type checker, which knows the traits that declare them.
    pub(crate) fn add_projections(&mut self, types: &TypeckResults) {
        for (def, tys) in &types.projected_fields {
            let fields = match self.variants.get(def) {
                Some((owner, i)) => self.enums.get_mut(owner).map(|v| &mut v[*i].1),
                None => self.structs.get_mut(def),
            };
            for ((_, field), ty) in fields.into_iter().flatten().zip(tys) {
                *field = ty.clone();
            }
        }
        self.assoc_values = types.assoc_values.clone();
    }

    pub fn new(items: &[ast::Item], res: &Resolution) -> AdtTable {
        let mut table = AdtTable::default();
        table.collect(items, res);
        table
    }

    pub(crate) fn collect(&mut self, items: &[ast::Item], res: &Resolution) {
        for item in items {
            match &item.kind {
                ast::ItemKind::Struct(s) => {
                    if let Some(def) = def_named(res, &s.name) {
                        self.structs.insert(def, fields(&s.fields, res));
                        self.generics.insert(def, type_params(&s.generics, res));
                        if maybe_unsized(&s.generics) {
                            self.maybe_unsized.insert(def);
                        }
                    }
                }
                ast::ItemKind::Enum(e) => {
                    let Some(def) = def_named(res, &e.name) else {
                        continue;
                    };
                    self.generics.insert(def, type_params(&e.generics, res));
                    let mut variants = Vec::new();
                    for v in &e.variants {
                        let Some(vdef) = def_named(res, &v.name) else {
                            continue;
                        };
                        self.variants.insert(vdef, (def, variants.len()));
                        variants.push((vdef, fields(&v.fields, res)));
                    }
                    self.enums.insert(def, variants);
                }
                ast::ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        self.collect(items, res);
                    }
                }
                // Types declared in function bodies.
                ast::ItemKind::Fn(_) | ast::ItemKind::Impl(_) | ast::ItemKind::Trait(_) => {
                    let mut bodies = InBodies { table: self, res };
                    oxeon_syntax::visit::Visitor::visit_item(&mut bodies, item);
                }
                _ => {}
            }
        }
    }

    /// The fields of a struct or variant of the type `Adt(_, args)`, with
    /// the type arguments substituted.
    pub fn fields_in(&self, def: DefId, args: &[Ty]) -> Option<FieldList> {
        let owner = match self.variants.get(&def) {
            Some((enum_def, _)) => *enum_def,
            None => def,
        };
        let map: HashMap<DefId, Ty> = self
            .generics
            .get(&owner)
            .into_iter()
            .flatten()
            .copied()
            .zip(args.iter().cloned())
            .collect();
        Some(
            self.fields_of(def)?
                .iter()
                .map(|(n, t)| {
                    let t = t.subst(&map);
                    match t.mentions_assoc() {
                        true => (
                            n.clone(),
                            oxeon_types::normalize_with(&self.assoc_values, &t),
                        ),
                        false => (n.clone(), t),
                    }
                })
                .collect(),
        )
    }

    /// The `dyn Trait` a type ends in: itself, or a struct's last field's
    /// (`RcBox<RefCell<dyn Shape>>`'s), which makes it unsized: a
    /// reference to it is a wide one, with the method table.
    pub fn dyn_tail(&self, ty: &Ty) -> Option<Ty> {
        let mut ty = ty.clone();
        // (A struct can't hold itself, but don't count on it.)
        for _ in 0..8 {
            match &ty {
                Ty::Dyn(..) => return Some(ty),
                Ty::Adt(d, args) if self.structs.contains_key(d) => {
                    let (_, last) = self.fields_in(*d, args)?.pop()?;
                    ty = last;
                }
                _ => return None,
            }
        }
        None
    }

    /// The fields of a struct or variant (generic ones in terms of its
    /// parameters).
    pub fn fields_of(&self, def: DefId) -> Option<&FieldList> {
        if let Some(f) = self.structs.get(&def) {
            return Some(f);
        }
        let (enum_def, index) = self.variants.get(&def)?;
        Some(&self.enums[enum_def][*index].1)
    }
}

/// Whether a type parameter is `?Sized`.
fn maybe_unsized(generics: &ast::Generics) -> bool {
    let maybe = |bounds: &[ast::GenericBound]| {
        bounds
            .iter()
            .any(|b| matches!(b, ast::GenericBound::Trait { maybe: true, .. }))
    };
    generics.params.iter().any(|p| match p {
        ast::GenericParam::Type { bounds, .. } => maybe(bounds),
        _ => false,
    }) || generics.where_clause.iter().any(|w| match w {
        ast::WherePredicate::Bound { bounds, .. } => maybe(bounds),
        _ => false,
    })
}

fn type_params(generics: &ast::Generics, res: &Resolution) -> Vec<DefId> {
    generics
        .params
        .iter()
        .filter_map(|p| match p {
            ast::GenericParam::Type { name, .. } => def_named(res, name),
            _ => None,
        })
        .collect()
}

fn fields(data: &ast::VariantData, res: &Resolution) -> FieldList {
    match data {
        ast::VariantData::Named(fs) => fs
            .iter()
            .filter_map(|f| Some((f.name.as_ref()?.name.clone(), lower_ty(&f.ty, res))))
            .collect(),
        ast::VariantData::Tuple(fs) => fs
            .iter()
            .enumerate()
            .map(|(i, f)| (i.to_string(), lower_ty(&f.ty, res)))
            .collect(),
        ast::VariantData::Unit => Vec::new(),
    }
}

/// The definition a path refers to, if it's defined in this file.
pub fn path_def(res: &Resolution, path: &ast::Path) -> Option<DefId> {
    let last = path.segments.last()?;
    res.use_at(last.ident.span.start)
}

/// A written type: primitives, the file's (non-generic) structs and enums,
/// references, slices, arrays of a written length, tuples, `fn` pointers,
/// `()` and `!`. [`Ty::Unknown`] for
/// anything else.
pub fn lower_ty(ty: &ast::Ty, res: &Resolution) -> Ty {
    match &ty.kind {
        ast::TyKind::Tuple(ts) if ts.is_empty() => Ty::Unit,
        ast::TyKind::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| lower_ty(t, res)).collect()),
        ast::TyKind::Never => Ty::Never,
        ast::TyKind::FnPtr { inputs, output, .. } => Ty::FnPtr(
            inputs.iter().map(|t| lower_ty(t, res)).collect(),
            Box::new(output.as_ref().map_or(Ty::Unit, |t| lower_ty(t, res))),
        ),
        ast::TyKind::Ref { mutability, ty, .. } => Ty::Ref(
            *mutability == ast::Mutability::Mut,
            Box::new(lower_ty(ty, res)),
        ),
        ast::TyKind::Slice(t) => Ty::Slice(Box::new(lower_ty(t, res))),
        // `[T; N]` with a written length.
        ast::TyKind::Array { elem, len } => match &len.kind {
            ast::ExprKind::Lit(l) if l.kind == ast::LitKind::Int => {
                let digits: String = l
                    .text
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '_')
                    .filter(|c| *c != '_')
                    .collect();
                digits
                    .parse()
                    .map_or(Ty::Unknown, |n| Ty::Array(Box::new(lower_ty(elem, res)), n))
            }
            _ => Ty::Unknown,
        },
        ast::TyKind::Path(p) => {
            if let Some(def) = path_def(res, p) {
                return match res.def(def).kind {
                    DefKind::Struct | DefKind::Enum => {
                        let args = match p.segments.last().and_then(|s| s.args.as_ref()) {
                            Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                                .iter()
                                .filter_map(|a| match a {
                                    ast::GenericArg::Type(t) => Some(lower_ty(t, res)),
                                    _ => None,
                                })
                                .collect(),
                            _ => Vec::new(),
                        };
                        match args.as_slice() {
                            [t] if Some(def) == res.lang(oxeon_types::LangItem::Box) => {
                                Ty::Box(Box::new(t.clone()))
                            }
                            _ => Ty::Adt(def, args),
                        }
                    }
                    DefKind::GenericParam => Ty::Param(def),
                    _ => Ty::Unknown,
                };
            }
            if p.segments.len() != 1 || p.segments[0].args.is_some() {
                return Ty::Unknown;
            }
            let name = p.segments[0].ident.name.as_str();
            match name {
                "f32" => Ty::Float(FloatTy::F32),
                "f64" => Ty::Float(FloatTy::F64),
                "bool" => Ty::Bool,
                "char" => Ty::Char,
                "str" => Ty::Str,
                _ => IntTy::from_name(name).map_or(Ty::Unknown, Ty::Int),
            }
        }
        // `dyn Trait` for a trait in the file.
        ast::TyKind::DynTrait(bounds) => bounds
            .iter()
            .find_map(|b| match b {
                ast::GenericBound::Trait { path, .. } => path_def(res, path)
                    .filter(|d| res.def(*d).kind == DefKind::Trait && !res.is_auto_trait(*d)),
                _ => None,
            })
            .map_or(Ty::Unknown, |d| {
                // `dyn Fn(A) -> R`: `(A,)` and `R`.
                let args = bounds
                    .iter()
                    .find_map(|b| match b {
                        ast::GenericBound::Trait { path, .. } => {
                            match &path.segments.last()?.args {
                                Some(ast::GenericArgs::Parenthesized {
                                    inputs, output, ..
                                }) => Some(vec![
                                    Ty::Tuple(inputs.iter().map(|t| lower_ty(t, res)).collect()),
                                    output.as_ref().map_or(Ty::Unit, |t| lower_ty(t, res)),
                                ]),
                                _ => None,
                            }
                        }
                        _ => None,
                    })
                    .unwrap_or_default();
                Ty::Dyn(d, args, Default::default())
            }),
        _ => Ty::Unknown,
    }
}

/// Collects the structs and enums declared in function bodies.
struct InBodies<'t, 'r> {
    table: &'t mut AdtTable,
    res: &'r Resolution,
}

impl oxeon_syntax::visit::Visitor for InBodies<'_, '_> {
    fn visit_stmt(&mut self, stmt: &ast::Stmt) {
        if let ast::StmtKind::Item(item) = &stmt.kind
            && matches!(item.kind, ast::ItemKind::Struct(_) | ast::ItemKind::Enum(_))
        {
            self.table.collect(std::slice::from_ref(&**item), self.res);
        }
        oxeon_syntax::visit::walk_stmt(self, stmt);
    }
}
