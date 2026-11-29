//! The structs and enums of a file: their fields, and enum variants in
//! declaration order (a variant's index is its discriminant). Shared by
//! lowering and by code generation, which lays them out in memory.

use std::collections::HashMap;

use oxeon_syntax::ast;
use oxeon_types::{DefId, DefKind, FloatTy, IntTy, Resolution, Ty};

use crate::build::def_named;

/// A struct's or variant's fields: name (or tuple index) and type.
pub type FieldList = Vec<(String, Ty)>;

#[derive(Debug, Default)]
pub struct AdtTable {
    pub structs: HashMap<DefId, FieldList>,
    /// Each enum's variants, in order.
    pub enums: HashMap<DefId, Vec<(DefId, FieldList)>>,
    /// Each variant's enum and index.
    pub variants: HashMap<DefId, (DefId, usize)>,
}

impl AdtTable {
    /// Collects the non-generic structs and enums in `items` (and in
    /// inline modules).
    pub fn new(items: &[ast::Item], res: &Resolution) -> AdtTable {
        let mut table = AdtTable::default();
        table.collect(items, res);
        table
    }

    fn collect(&mut self, items: &[ast::Item], res: &Resolution) {
        for item in items {
            match &item.kind {
                ast::ItemKind::Struct(s) if s.generics.params.is_empty() => {
                    if let Some(def) = def_named(res, &s.name) {
                        self.structs.insert(def, fields(&s.fields, res));
                    }
                }
                ast::ItemKind::Enum(e) if e.generics.params.is_empty() => {
                    let Some(def) = def_named(res, &e.name) else {
                        continue;
                    };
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
                _ => {}
            }
        }
    }

    /// The fields of a struct or variant.
    pub fn fields_of(&self, def: DefId) -> Option<&FieldList> {
        if let Some(f) = self.structs.get(&def) {
            return Some(f);
        }
        let (enum_def, index) = self.variants.get(&def)?;
        Some(&self.enums[enum_def][*index].1)
    }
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
    let def = res.def_at(last.ident.span.start)?;
    res.references
        .iter()
        .any(|r| r.span.start == last.ident.span.start && r.def == def)
        .then_some(def)
}

/// A written type: primitives, the file's (non-generic) structs and enums,
/// references, tuples, `()` and `!`. [`Ty::Unknown`] for anything else.
pub fn lower_ty(ty: &ast::Ty, res: &Resolution) -> Ty {
    match &ty.kind {
        ast::TyKind::Tuple(ts) if ts.is_empty() => Ty::Unit,
        ast::TyKind::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| lower_ty(t, res)).collect()),
        ast::TyKind::Never => Ty::Never,
        ast::TyKind::Ref { mutability, ty, .. } => Ty::Ref(
            *mutability == ast::Mutability::Mut,
            Box::new(lower_ty(ty, res)),
        ),
        ast::TyKind::Path(p) => {
            if let Some(def) = path_def(res, p) {
                return match res.def(def).kind {
                    DefKind::Struct | DefKind::Enum
                        if p.segments.iter().all(|s| s.args.is_none()) =>
                    {
                        Ty::Adt(def)
                    }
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
                _ => IntTy::from_name(name).map_or(Ty::Unknown, Ty::Int),
            }
        }
        _ => Ty::Unknown,
    }
}
