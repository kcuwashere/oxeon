//! Item signatures: the tables of structs, enums, functions and impls, and the types they're written with.

use super::*;

impl<'a> Tables<'a> {
    pub(super) fn new(res: &'a Resolution) -> Self {
        let def_named = res
            .defs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.name_span.start, DefId(i as u32)))
            .collect();
        let mut methods_of: HashMap<DefId, Vec<DefId>> = HashMap::default();
        let mut primitives = HashMap::default();
        let mut self_params = std::collections::BTreeMap::new();
        let mut shorthands = HashMap::default();
        for (i, d) in res.defs.iter().enumerate() {
            let def = DefId(i as u32);
            match d.kind {
                DefKind::Method | DefKind::Function => {
                    if let Some(p) = d.parent {
                        methods_of.entry(p).or_default().push(def);
                    }
                }
                DefKind::Primitive => {
                    primitives.insert(d.name.clone(), def);
                }
                DefKind::Param if d.name == "self" => {
                    self_params.insert(d.name_span.start, def);
                }
                _ => {}
            }
            if d.shorthand {
                shorthands.insert(d.name_span.start, def);
            }
        }
        let mut traits_of: HashMap<DefId, Vec<DefId>> = HashMap::default();
        for imp in &res.impls {
            if let (Some(ty), Some(tr)) = (imp.self_ty, imp.trait_) {
                traits_of.entry(ty).or_default().push(tr);
            }
        }
        Self {
            opaque: Default::default(),
            res,
            def_named,
            methods_of,
            traits_of,
            primitives,
            self_params,
            shorthands,
            fns: HashMap::default(),
            adts: HashMap::default(),
            adt_generics: HashMap::default(),
            adt_defaults: HashMap::default(),
            fn_bounds: HashMap::default(),
            trait_bounds: HashMap::default(),
            supertraits: HashMap::default(),
            own_len: u32::MAX,
            library: false,
            library_span: None,
            adt_lifetimes: HashSet::default(),
            adt_field_lifetimes: HashMap::default(),
            adt_lifetime_params: HashMap::default(),
            adt_param_bounds: HashMap::default(),
            result_borrows: HashMap::default(),
            result_fields: HashMap::default(),
            result_via: HashMap::default(),
            store_via: HashMap::default(),
            stores_into: HashMap::default(),
            shared_params: HashMap::default(),
            borrow_params: HashSet::default(),
            proj_bounds: HashMap::default(),
            assoc_type_bounds: HashMap::default(),
            assoc_type_fixed: HashMap::default(),
            assoc_root: HashMap::default(),
            assoc_bounds_of: HashMap::default(),
            pending_proj: Vec::new(),
            method_where: HashMap::default(),
            own_bounds: HashSet::default(),
            self_bounds: HashMap::default(),
            self_assoc: HashMap::default(),
            consts: HashMap::default(),
            type_aliases: HashMap::default(),
            const_values: HashMap::default(),
            assoc_types: HashMap::default(),
            assoc_values: Vec::new(),
            assoc_bounds: HashMap::default(),
            assoc_bounds_super: HashMap::default(),
            trait_generics: HashMap::default(),
            discriminants: HashMap::default(),
            trait_impls: Vec::new(),
            copy_params: HashSet::default(),
            copy_clone_bounds: HashMap::default(),
            fn_once_params: HashSet::default(),
            fn_mut_params: HashSet::default(),
            bound_args: HashMap::default(),
            all_generics: res
                .defs
                .iter()
                .enumerate()
                .filter(|(_, d)| d.kind == DefKind::GenericParam)
                .map(|(i, _)| DefId(i as u32))
                .collect(),
            vec_def: res.lang(LangItem::Vec),
            string_def: res.lang(LangItem::String),
            box_def: res.lang(LangItem::Box),
            display_def: res.lang(LangItem::Display),
            debug_def: res.lang(LangItem::Debug),
            fmt_error_def: res.lang(LangItem::FmtError),
            ordering_def: res.lang(LangItem::Ordering),
        }
    }

    /// The library's `Option`.
    pub(super) fn option_def(&self) -> Option<DefId> {
        self.res.lang(LangItem::Option)
    }

    /// The library's `Result`.
    pub(super) fn result_def(&self) -> Option<DefId> {
        self.res.lang(LangItem::Result)
    }

    pub(super) fn named(&self, ident: &ast::Ident) -> Option<DefId> {
        self.def_named
            .get(&ident.span.start)
            .copied()
            .filter(|d| self.res.def(*d).name == ident.name)
    }

    /// The value of a whole-number constant expression: literals,
    /// constants, `+ - * / %` and casts. For array lengths.
    /// A whole number the compiler can work out, negative ones included
    /// (`-1`, `-(1 << 4)`), as an enum's discriminant.
    pub(super) fn const_i128(&self, e: &ast::Expr) -> Option<i128> {
        match &e.kind {
            ExprKind::Unary {
                op: ast::UnaryOp::Neg,
                expr,
            } => self.const_i128(expr).map(|n| -n),
            ExprKind::Paren(inner) => self.const_i128(inner),
            _ => self.const_int(e).map(i128::from),
        }
    }

    pub(super) fn const_int(&self, e: &ast::Expr) -> Option<u64> {
        match &e.kind {
            ExprKind::Lit(l) if l.kind == ast::LitKind::Int => {
                oxeon_syntax::lit::parse_int(&l.text).and_then(|v| u64::try_from(v).ok())
            }
            ExprKind::Paren(inner) | ExprKind::Cast { expr: inner, .. } => self.const_int(inner),
            ExprKind::Path(p) => self
                .path_def(p)
                .and_then(|d| self.const_values.get(&d).copied()),
            ExprKind::Binary { op, lhs, rhs } => {
                let (a, b) = (self.const_int(lhs)?, self.const_int(rhs)?);
                match op {
                    BinaryOp::Add => a.checked_add(b),
                    BinaryOp::Sub => a.checked_sub(b),
                    BinaryOp::Mul => a.checked_mul(b),
                    BinaryOp::Div => a.checked_div(b),
                    BinaryOp::Rem => a.checked_rem(b),
                    BinaryOp::Shl => u32::try_from(b).ok().and_then(|b| a.checked_shl(b)),
                    BinaryOp::Shr => u32::try_from(b).ok().and_then(|b| a.checked_shr(b)),
                    BinaryOp::BitAnd => Some(a & b),
                    BinaryOp::BitOr => Some(a | b),
                    BinaryOp::BitXor => Some(a ^ b),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What a path refers to, from the name resolver.
    pub(super) fn path_def(&self, path: &ast::Path) -> Option<DefId> {
        let last = path.segments.last()?;
        self.res.use_at(last.ident.span.start)
    }

    /// The prelude's `Range` (or `RangeInclusive`).
    pub(super) fn range_def(&self, inclusive: bool) -> Option<DefId> {
        self.res.lang(if inclusive {
            LangItem::RangeInclusive
        } else {
            LangItem::Range
        })
    }

    /// The prelude's range struct for a range written with or without a
    /// start and an end: `Range`, `RangeFrom`, `RangeTo`, ...
    pub(super) fn range_struct(&self, start: bool, end: bool, inclusive: bool) -> Option<DefId> {
        let item = match (start, end, inclusive) {
            (true, true, false) => LangItem::Range,
            (true, true, true) => LangItem::RangeInclusive,
            (true, false, _) => LangItem::RangeFrom,
            (false, true, false) => LangItem::RangeTo,
            (false, true, true) => LangItem::RangeToInclusive,
            (false, false, _) => LangItem::RangeFull,
        };
        self.res.lang(item)
    }

    /// Whether `d` is one of the prelude's range structs.
    pub(super) fn is_range_struct(&self, d: DefId) -> bool {
        [
            LangItem::Range,
            LangItem::RangeInclusive,
            LangItem::RangeFrom,
            LangItem::RangeTo,
            LangItem::RangeToInclusive,
            LangItem::RangeFull,
        ]
        .iter()
        .any(|l| self.res.lang(*l) == Some(d))
    }

    /// The prelude's `Iterator` trait.
    pub(super) fn iterator_trait(&self) -> Option<DefId> {
        self.res.lang(LangItem::Iterator)
    }

    /// `ty` with associated types resolved: by an impl, for a known type,
    /// or by a bound (`I: Iterator<Item = u32>`), for a parameter.
    pub(super) fn normalize(&self, ty: &Ty) -> Ty {
        let ty = normalize_with(&self.assoc_values, ty);
        self.normalize_bounds(&ty)
    }

    pub(super) fn generics(&self, generics: &ast::Generics) -> Vec<DefId> {
        generics
            .params
            .iter()
            .filter_map(|p| match p {
                ast::GenericParam::Type { name, .. } | ast::GenericParam::Const { name, .. } => {
                    self.named(name)
                }
                ast::GenericParam::Lifetime { .. } => None,
            })
            .collect()
    }

    /// A trait's associated types, in the order it declares them.
    pub(super) fn trait_assoc_types(&self, tr: DefId) -> Vec<DefId> {
        self.res
            .defs
            .iter()
            .enumerate()
            .filter(|(_, d)| d.kind == DefKind::AssocType && d.parent == Some(tr))
            .map(|(i, _)| DefId(i as u32))
            .collect()
    }

    /// The arguments of a `dyn` type's trait: for `dyn Fn(A, B) -> R`,
    /// `(A, B)` and `R`; for another trait, its type arguments, then what
    /// each of its associated types is (`dyn Iterator<Item = u32>`: `u32`).
    fn dyn_args(
        &self,
        bounds: &[ast::GenericBound],
        self_ty: &Ty,
        allowed: &HashSet<DefId>,
    ) -> Vec<Ty> {
        for b in bounds {
            if let ast::GenericBound::Trait { path, .. } = b
                && let Some(seg) = path.segments.last()
                && let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &seg.args
                && let Some(tr) = self.path_def(path)
                && self.res.def(tr).kind == DefKind::Trait
            {
                let mut out: Vec<Ty> = args
                    .iter()
                    .filter_map(|a| match a {
                        ast::GenericArg::Type(t) => Some(self.lower(t, self_ty, allowed)),
                        _ => None,
                    })
                    .collect();
                for decl in self.trait_assoc_types(tr) {
                    let name = &self.res.def(decl).name;
                    let bound = args.iter().find_map(|a| match a {
                        ast::GenericArg::Binding { name: n, ty } if n.name == *name => Some(ty),
                        _ => None,
                    });
                    out.push(bound.map_or(Ty::Unknown, |t| self.lower(t, self_ty, allowed)));
                }
                return out;
            }
        }
        for b in bounds {
            if let ast::GenericBound::Trait { path, .. } = b
                && let Some(seg) = path.segments.last()
                && let Some(ast::GenericArgs::Parenthesized { inputs, output, .. }) = &seg.args
            {
                let ps = inputs
                    .iter()
                    .map(|t| self.lower(t, self_ty, allowed))
                    .collect();
                let r = output
                    .as_ref()
                    .map_or(Ty::Unit, |t| self.lower(t, self_ty, allowed));
                return vec![Ty::Tuple(ps), r];
            }
        }
        Vec::new()
    }

    /// What type alias `d` stands for, with the arguments `given` (each
    /// parameter not given is its default, which may name the ones before
    /// it): `type Res<T> = Result<T, Error>;`.
    pub(super) fn expand_alias(&self, d: DefId, given: Vec<Ty>, self_ty: &Ty) -> Ty {
        let Some((ty, generics, _)) = self.type_aliases.get(&d) else {
            return Ty::Unknown;
        };
        let own: HashSet<DefId> = generics.iter().copied().collect();
        let target = self.lower(ty, self_ty, &own);
        target.subst(&self.alias_args(d, given, self_ty))
    }

    /// Type alias `d`'s parameters, each the argument `given` for it or its
    /// default (which may name the ones before it).
    fn alias_args(&self, d: DefId, given: Vec<Ty>, self_ty: &Ty) -> HashMap<DefId, Ty> {
        let mut map: HashMap<DefId, Ty> = HashMap::default();
        let Some((_, generics, defaults)) = self.type_aliases.get(&d) else {
            return map;
        };
        let own: HashSet<DefId> = generics.iter().copied().collect();
        for (i, g) in generics.iter().enumerate() {
            let t = match given.get(i) {
                Some(t) => t.clone(),
                None => match defaults.get(i).and_then(Option::as_ref) {
                    Some(d) => self.lower(d, self_ty, &own).subst(&map),
                    None => Ty::Unknown,
                },
            };
            map.insert(*g, t);
        }
        map
    }

    /// Struct or enum `d`'s arguments, `given` followed by the defaults
    /// of the parameters left out (which may name the ones before them:
    /// `LazyLock<T, F = fn() -> T>`), if each of those has one.
    fn with_defaults(&self, d: DefId, given: &[Ty], self_ty: &Ty) -> Option<Vec<Ty>> {
        let defaults = self.adt_defaults.get(&d)?;
        let generics = self.adt_generics.get(&d)?;
        if given.len() > generics.len() {
            return None;
        }
        let own: HashSet<DefId> = generics.iter().copied().collect();
        let mut map: HashMap<DefId, Ty> = HashMap::default();
        let mut args = Vec::with_capacity(generics.len());
        for (i, g) in generics.iter().enumerate() {
            let t = match given.get(i) {
                Some(t) => t.clone(),
                None => self
                    .lower(defaults.get(i)?.as_ref()?, self_ty, &own)
                    .subst(&map),
            };
            map.insert(*g, t.clone());
            args.push(t);
        }
        Some(args)
    }

    /// The type arguments written on `path`'s last segment.
    fn written_args(&self, path: &ast::Path, self_ty: &Ty, allowed: &HashSet<DefId>) -> Vec<Ty> {
        match path.segments.last().and_then(|s| s.args.as_ref()) {
            Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                .iter()
                .filter_map(|a| match a {
                    ast::GenericArg::Type(t) => Some(self.lower(t, self_ty, allowed)),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Converts a written type. Generic parameters outside `allowed` (seen
    /// from outside their function) become unknown.
    pub(super) fn lower(&self, ty: &ast::Ty, self_ty: &Ty, allowed: &HashSet<DefId>) -> Ty {
        match &ty.kind {
            TyKind::Path(path) => {
                if let [seg] = path.segments.as_slice()
                    && seg.ident.name == "Self"
                {
                    return self_ty.clone();
                }
                if let [seg] = path.segments.as_slice()
                    && seg.args.is_none()
                    && self.path_def(path).is_none()
                {
                    let name = seg.ident.name.as_str();
                    if let Some(i) = IntTy::from_name(name) {
                        return Ty::Int(i);
                    }
                    return match name {
                        "f32" => Ty::Float(FloatTy::F32),
                        "f64" => Ty::Float(FloatTy::F64),
                        "bool" => Ty::Bool,
                        "char" => Ty::Char,
                        "str" => Ty::Str,
                        "Self" => self_ty.clone(),
                        _ => Ty::Unknown,
                    };
                }
                // `Range<T>` (and `std::ops::Range<T>`, `RangeInclusive<T>`).
                if self.path_def(path).is_none()
                    && let Some(last) = path.segments.last()
                    && matches!(last.ident.name.as_str(), "Range" | "RangeInclusive")
                    && let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &last.args
                    && let [ast::GenericArg::Type(t)] = args.as_slice()
                {
                    let inclusive = last.ident.name == "RangeInclusive";
                    let elem = self.lower(t, self_ty, allowed);
                    return match self.range_def(inclusive) {
                        Some(d) => Ty::Adt(d, vec![elem]),
                        None => Ty::Range(Box::new(elem)),
                    };
                }
                if self.path_def(path).is_none()
                    && let Some(bevy) = self.lower_bevy(path, self_ty, allowed)
                {
                    return bevy;
                }
                // `Self::Target` in `trait DerefMut: Deref`: a supertrait's
                // associated type.
                if let [first, second] = path.segments.as_slice()
                    && first.ident.name == "Self"
                    && self.path_def(path).is_none()
                    && let Some(tr) = self.res.use_at(first.ident.span.start)
                    && self.res.def(tr).kind == DefKind::Trait
                    && let Some(decl) = self.assoc_in(tr, &second.ident.name)
                {
                    return self.normalize(&Ty::Assoc(Box::new(self_ty.clone()), decl));
                }
                // `I::Item` for a parameter bounded by a trait declaring `Item`.
                if let [first, second] = path.segments.as_slice()
                    && let Some(p) = self.res.use_at(first.ident.span.start)
                    && self.res.def(p).kind == DefKind::GenericParam
                    && allowed.contains(&p)
                    && let Some(decl) = self
                        .trait_bounds
                        .get(&p)
                        .into_iter()
                        .flatten()
                        .find_map(|tr| self.trait_assoc(*tr, &second.ident.name))
                {
                    return self.normalize(&Ty::Assoc(Box::new(Ty::Param(p)), decl));
                }
                match self.path_def(path) {
                    Some(d) => match self.res.def(d).kind {
                        DefKind::Struct | DefKind::Enum => {
                            let n = self.adt_generics.get(&d).map_or(0, Vec::len);
                            let given: Vec<Ty> =
                                match path.segments.last().and_then(|s| s.args.as_ref()) {
                                    Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                                        .iter()
                                        .filter_map(|a| match a {
                                            ast::GenericArg::Type(t) => {
                                                Some(self.lower(t, self_ty, allowed))
                                            }
                                            _ => None,
                                        })
                                        .collect(),
                                    _ => Vec::new(),
                                };
                            let args = if given.len() == n {
                                given
                            } else if let Some(args) = self.with_defaults(d, &given, self_ty) {
                                args
                            } else {
                                vec![Ty::Unknown; n]
                            };
                            match args.as_slice() {
                                [t] if Some(d) == self.box_def => Ty::Box(Box::new(t.clone())),
                                _ => Ty::Adt(d, args),
                            }
                        }
                        DefKind::GenericParam if allowed.contains(&d) => Ty::Param(d),
                        // `type Res<T> = Result<T, Error>;`: what it stands
                        // for, with the given arguments.
                        DefKind::TypeAlias => {
                            let given: Vec<Ty> =
                                match path.segments.last().and_then(|s| s.args.as_ref()) {
                                    Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                                        .iter()
                                        .filter_map(|a| match a {
                                            ast::GenericArg::Type(t) => {
                                                Some(self.lower(t, self_ty, allowed))
                                            }
                                            _ => None,
                                        })
                                        .collect(),
                                    _ => Vec::new(),
                                };
                            self.expand_alias(d, given, self_ty)
                        }
                        // `Self::Output` in an impl that says `type Output = Vec3;`.
                        DefKind::AssocType => match self.assoc_types.get(&d) {
                            Some((ty, self_ty, allowed)) => self.lower(ty, self_ty, allowed),
                            // `Self::Item` in a trait (or for a type the
                            // impl's `Self` stands for).
                            None if self
                                .res
                                .def(d)
                                .parent
                                .is_some_and(|p| self.res.def(p).kind == DefKind::Trait) =>
                            {
                                self.normalize(&Ty::Assoc(Box::new(self_ty.clone()), d))
                            }
                            None => Ty::Unknown,
                        },
                        _ => Ty::Unknown,
                    },
                    None if path.segments.len() == 1 && path.segments[0].ident.name == "Self" => {
                        self_ty.clone()
                    }
                    None => Ty::Unknown,
                }
            }
            TyKind::Ref { mutability, ty, .. } => Ty::Ref(
                *mutability == Mutability::Mut,
                Box::new(self.lower(ty, self_ty, allowed)),
            ),
            TyKind::Tuple(ts) if ts.is_empty() => Ty::Unit,
            TyKind::Tuple(ts) => {
                Ty::Tuple(ts.iter().map(|t| self.lower(t, self_ty, allowed)).collect())
            }
            TyKind::Array { elem, len } => Ty::Array(
                Box::new(self.lower(elem, self_ty, allowed)),
                self.const_int(len).unwrap_or(ARRAY_LEN_UNKNOWN),
            ),
            TyKind::Slice(t) => Ty::Slice(Box::new(self.lower(t, self_ty, allowed))),
            // `*const T` and `*mut T`: the library's structs for them, an
            // address (`core/types.ox`).
            TyKind::Ptr { mutability, ty } => {
                let lang = if *mutability == Mutability::Mut {
                    LangItem::MutPtr
                } else {
                    LangItem::ConstPtr
                };
                match self.res.lang(lang) {
                    Some(d) => Ty::Adt(d, vec![self.lower(ty, self_ty, allowed)]),
                    None => Ty::Unknown,
                }
            }
            TyKind::Never => Ty::Never,
            TyKind::FnPtr { inputs, output, .. } => Ty::FnPtr(
                inputs
                    .iter()
                    .map(|t| self.lower(t, self_ty, allowed))
                    .collect(),
                Box::new(
                    output
                        .as_ref()
                        .map_or(Ty::Unit, |t| self.lower(t, self_ty, allowed)),
                ),
            ),
            // `dyn Trait` for a trait in the file.
            TyKind::DynTrait(bounds) => {
                let traits: Vec<DefId> = bounds
                    .iter()
                    .filter_map(|b| match b {
                        ast::GenericBound::Trait { path, .. } => self
                            .path_def(path)
                            .filter(|d| self.res.def(*d).kind == DefKind::Trait),
                        _ => None,
                    })
                    .collect();
                // `+ Send` and `+ Sync`, around the trait itself.
                let mut auto = AutoTraits::default();
                for &t in &traits {
                    if self.res.lang(LangItem::Send) == Some(t) {
                        auto.0 |= AutoTraits::SEND;
                    } else if self.res.lang(LangItem::Sync) == Some(t) {
                        auto.0 |= AutoTraits::SYNC;
                    }
                }
                // `+ 'a`: may hold borrows (only borrowck reads it).
                if bounds
                    .iter()
                    .any(|b| matches!(b, ast::GenericBound::Lifetime(l) if l.name != "'static"))
                {
                    auto.0 |= AutoTraits::BORROWS;
                }
                traits
                    .into_iter()
                    .find(|d| !self.res.is_auto_trait(*d))
                    .map_or(Ty::Unknown, |d| {
                        Ty::Dyn(d, self.dyn_args(bounds, self_ty, allowed), auto)
                    })
            }
            // `<I as Iterator>::Item`: the trait's (or a supertrait's)
            // associated type, for the type.
            TyKind::QualifiedPath {
                self_ty: of,
                trait_ref: Some(tr),
                rest,
            } if rest.len() == 1 => {
                let Some(tr) = self
                    .path_def(tr)
                    .filter(|d| self.res.def(*d).kind == DefKind::Trait)
                else {
                    return Ty::Unknown;
                };
                let name = &rest[0].ident.name;
                let decl = std::iter::once(tr)
                    .chain(self.all_supertraits(tr))
                    .find_map(|t| self.trait_assoc(t, name));
                match decl {
                    Some(decl) => {
                        let of = self.lower(of, self_ty, allowed);
                        self.normalize(&Ty::Assoc(Box::new(of), decl))
                    }
                    None => Ty::Unknown,
                }
            }
            _ => Ty::Unknown,
        }
    }

    /// Bevy's system parameter types, which the language knows about:
    /// `Res<T>` and `ResMut<T>` are references to the resource (and
    /// `Local<T>` to the system's own value), and
    /// `Query<D, F>` lists the components each item borrows.
    pub(super) fn lower_bevy(
        &self,
        path: &ast::Path,
        self_ty: &Ty,
        allowed: &HashSet<DefId>,
    ) -> Option<Ty> {
        let last = path.segments.last()?;
        let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &last.args else {
            return None;
        };
        let first = args.iter().find_map(|a| match a {
            ast::GenericArg::Type(t) => Some(t),
            _ => None,
        })?;
        match last.ident.name.as_str() {
            "Res" => Some(Ty::Ref(
                false,
                Box::new(self.lower(first, self_ty, allowed)),
            )),
            "ResMut" => Some(Ty::Ref(true, Box::new(self.lower(first, self_ty, allowed)))),
            // A system's own value, kept by the host between its calls:
            // a reference to it, as `ResMut<T>` is.
            "Local" => Some(Ty::Ref(true, Box::new(self.lower(first, self_ty, allowed)))),
            // A reader is a read-only query over the messages sent since the
            // system last ran: `for hit in reader.read()`.
            "MessageReader" => Some(Ty::Query(
                vec![(false, self.lower(first, self_ty, allowed))],
                vec![(QueryFilter::Reader, Ty::Unit)],
            )),
            "Query" => {
                // `D`: one item or a tuple of them, written out or through
                // a type alias (`type Row<'a> = (&'a mut A, &'a B);`).
                let items = match self.lower(first, self_ty, allowed) {
                    Ty::Tuple(ts) => ts,
                    t => vec![t],
                };
                // `F`: one filter or a tuple of them (`()` for none), also
                // through type aliases.
                let mut filters = Vec::new();
                if let Some(f) = args
                    .iter()
                    .filter_map(|a| match a {
                        ast::GenericArg::Type(t) => Some(t),
                        _ => None,
                    })
                    .nth(1)
                {
                    self.lower_query_filters(f, self_ty, allowed, &mut filters, 0);
                }
                // An item not known to be read-only makes the query not
                // `Copy` (a top-level `&mut T` already says so).
                if items
                    .iter()
                    .any(|t| !matches!(t, Ty::Ref(true, _)) && !self.read_only_item(t))
                {
                    filters.push((QueryFilter::NotCopy, Ty::Unit));
                }
                Some(Ty::Query(
                    items
                        .into_iter()
                        .map(|t| match t {
                            Ty::Ref(m, t) => (m, *t),
                            // `Entity` and `Option<&T>` are yielded by value.
                            t => (false, t),
                        })
                        .collect(),
                    filters,
                ))
            }
            _ => None,
        }
    }

    /// Whether a query item is known to be read-only, as Bevy's
    /// `ReadOnlyQueryData`: `&T`, `Entity`, and `Option`s and tuples of
    /// those. Anything else (`&mut T` nested, `Mut<T>`, generics, ..)
    /// isn't.
    fn read_only_item(&self, t: &Ty) -> bool {
        let res = self.res;
        match t {
            Ty::Ref(false, inner) => !matches!(**inner, Ty::Ref(..) | Ty::Tuple(_)),
            Ty::Tuple(ts) => ts.iter().all(|t| self.read_only_item(t)),
            Ty::Adt(d, args) if res.lang(LangItem::Option) == Some(*d) => {
                args.iter().all(|t| self.read_only_item(t))
            }
            t => crate::check::is_entity(t, res),
        }
    }

    /// A query's filters `f`, added to `out`: `With<T>` and the like, a
    /// tuple of them, or a type alias for either (`type Plain = (With<A>,
    /// Without<B>);`, generic ones too). Anything else is kept as
    /// [`QueryFilter::Other`], so code generation refuses the system
    /// rather than run it unfiltered.
    fn lower_query_filters(
        &self,
        f: &ast::Ty,
        self_ty: &Ty,
        allowed: &HashSet<DefId>,
        out: &mut Vec<(QueryFilter, Ty)>,
        depth: u32,
    ) {
        match &f.kind {
            TyKind::Tuple(ts) => {
                for t in ts {
                    self.lower_query_filters(t, self_ty, allowed, out, depth);
                }
                return;
            }
            TyKind::Path(p) => {
                if let Some(d) = self.path_def(p)
                    && self.res.def(d).kind == DefKind::TypeAlias
                    && let Some((ty, generics, _)) = self.type_aliases.get(&d)
                {
                    if depth < 16 {
                        let own: HashSet<DefId> = generics.iter().copied().collect();
                        let mut inner = Vec::new();
                        self.lower_query_filters(ty, self_ty, &own, &mut inner, depth + 1);
                        let given = self.written_args(p, self_ty, allowed);
                        let map = self.alias_args(d, given, self_ty);
                        out.extend(inner.into_iter().map(|(f, t)| (f, t.subst(&map))));
                    } else {
                        out.push((QueryFilter::Other, Ty::Unknown));
                    }
                    return;
                }
                if let Some(filter) = self.query_filter(p)
                    && let [component] = self.written_args(p, self_ty, allowed).as_slice()
                {
                    out.push((filter, component.clone()));
                    return;
                }
            }
            _ => {}
        }
        out.push((QueryFilter::Other, self.lower(f, self_ty, allowed)));
    }

    /// The Bevy filter `p` names: the library's `With` and the others,
    /// by their lang items, so a mod's own `struct With<T>` (or a game's
    /// type of that name) is no filter. A name that resolves to nothing
    /// is taken by name: that's only without the library (the compiler's
    /// unit tests), as a program with it reports an unknown name.
    fn query_filter(&self, p: &ast::Path) -> Option<QueryFilter> {
        const FILTERS: [(LangItem, QueryFilter); 4] = [
            (LangItem::QueryWith, QueryFilter::With),
            (LangItem::QueryWithout, QueryFilter::Without),
            (LangItem::QueryChanged, QueryFilter::Changed),
            (LangItem::QueryAdded, QueryFilter::Added),
        ];
        match self.path_def(p) {
            Some(d) => FILTERS
                .into_iter()
                .find(|(item, _)| self.res.lang(*item) == Some(d))
                .map(|(_, filter)| filter),
            None => QueryFilter::from_name(&p.segments.last()?.ident.name),
        }
    }

    /// Parameter and return types of something callable. `None` when it
    /// isn't defined in the file.
    /// A function's or tuple constructor's parameter types, result type,
    /// whether it takes `self`, and the generic parameters its types use
    /// (to be instantiated at each use).
    pub(super) fn signature(&self, def: DefId) -> Option<(Vec<Ty>, Ty, bool, Vec<DefId>)> {
        if let Some(info) = self.fns.get(&def) {
            let allowed: HashSet<DefId> = info.generics.iter().copied().collect();
            let mut params = Vec::new();
            let has_self = info.sig.self_param.is_some();
            if let Some(sp) = &info.sig.self_param {
                params.push(match &sp.kind {
                    ast::SelfKind::Value(_) => info.self_ty.clone(),
                    ast::SelfKind::Ref(_, m) => {
                        Ty::Ref(*m == Mutability::Mut, Box::new(info.self_ty.clone()))
                    }
                    ast::SelfKind::Explicit(_, ty) => self.lower(ty, &info.self_ty, &allowed),
                });
            }
            params.extend(
                info.sig
                    .params
                    .iter()
                    .map(|p| self.lower(&p.ty, &info.self_ty, &allowed)),
            );
            let ret = if info.is_async {
                Ty::Unknown
            } else if let Some(t) = super::returns_impl_trait(&info.sig)
                .then(|| {
                    self.opaque
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .returns
                        .get(&def)
                        .cloned()
                })
                .flatten()
            {
                // `-> impl Trait`: the type its body returns.
                t
            } else {
                info.sig
                    .ret
                    .as_ref()
                    .map_or(Ty::Unit, |r| self.lower(r, &info.self_ty, &allowed))
            };
            return Some((params, ret, has_self, info.generics.clone()));
        }
        let adt = self.adts.get(&def)?;
        let allowed: HashSet<DefId> = adt.generics.iter().copied().collect();
        match &adt.fields {
            Fields::Tuple(tys) => Some((
                tys.iter()
                    .map(|t| self.lower(t, &adt.owner, &allowed))
                    .collect(),
                adt.owner.clone(),
                false,
                adt.generics.clone(),
            )),
            _ => None,
        }
    }

    /// A field's definition and type, in terms of the type's own generic
    /// parameters.
    pub(super) fn field(&self, owner: DefId, name: &str) -> Option<(Option<DefId>, Ty)> {
        let adt = self.adts.get(&owner)?;
        let none: HashSet<DefId> = adt.generics.iter().copied().collect();
        match &adt.fields {
            Fields::Named(fields) => fields
                .iter()
                .find(|(n, ..)| n == name)
                .map(|(_, def, ty)| (*def, self.lower(ty, &adt.owner, &none))),
            Fields::Tuple(tys) => {
                let i: usize = name.parse().ok()?;
                tys.get(i).map(|t| (None, self.lower(t, &adt.owner, &none)))
            }
            Fields::Unit => None,
        }
    }

    /// The types of a struct's fields, in order, with `args` for its
    /// generic parameters. `None` for enums.
    pub(crate) fn struct_fields(&self, def: DefId, args: &[Ty]) -> Option<Vec<Ty>> {
        if !matches!(self.res.def(def).kind, DefKind::Struct | DefKind::Variant) {
            return None;
        }
        let adt = self.adts.get(&def)?;
        let none: HashSet<DefId> = adt.generics.iter().copied().collect();
        let map: HashMap<DefId, Ty> = adt
            .generics
            .iter()
            .copied()
            .zip(args.iter().cloned())
            .collect();
        let lower = |t: &ast::Ty| self.lower(t, &adt.owner, &none).subst(&map);
        Some(match &adt.fields {
            Fields::Named(fields) => fields.iter().map(|(_, _, t)| lower(t)).collect(),
            Fields::Tuple(tys) => tys.iter().map(lower).collect(),
            Fields::Unit => Vec::new(),
        })
    }

    /// Whether a value of `ty` can change through a shared reference: it
    /// holds the library's `Cell`, `UnsafeCell` or an atomic (as `RefCell`,
    /// `OnceCell`, `LazyCell`, `Mutex`, `RwLock`, `OnceLock`, `LazyLock` and
    /// `Condvar` do), in its fields, an enum's
    /// variants' fields or its type arguments (`Option<AtomicU32>`,
    /// `[Cell<u8>; 2]`).
    pub(crate) fn changes_through_shared(&self, ty: &Ty, seen: &mut HashSet<Ty>) -> bool {
        if !seen.insert(ty.clone()) {
            return false;
        }
        match ty {
            Ty::Tuple(tys) => tys.iter().any(|t| self.changes_through_shared(t, seen)),
            Ty::Array(elem, _) | Ty::Slice(elem) | Ty::Ref(_, elem) | Ty::Box(elem) => {
                self.changes_through_shared(elem, seen)
            }
            Ty::Adt(d, args) => {
                let def = self.res.def(*d);
                let library = def.name_span.start >= self.own_len;
                let module = def.parent.map(|p| self.res.def(p).name.as_str());
                if library
                    && match module {
                        Some("cell") => def.name == "Cell" || def.name == "UnsafeCell",
                        Some("sync_atomic") => def.name.starts_with("Atomic"),
                        _ => false,
                    }
                {
                    return true;
                }
                if def.kind == DefKind::Enum {
                    // Each variant's fields, with the enum's arguments
                    // (`enum E { A(AtomicU32) }`), and the arguments.
                    let variants = (self.res.defs.iter().enumerate())
                        .filter(|(_, v)| v.kind == DefKind::Variant && v.parent == Some(*d))
                        .map(|(i, _)| DefId(i as u32));
                    for v in variants {
                        let fields = self.struct_fields(v, args).unwrap_or_default();
                        if fields.iter().any(|t| self.changes_through_shared(t, seen)) {
                            return true;
                        }
                    }
                }
                let inside = self.struct_fields(*d, args).unwrap_or_else(|| args.clone());
                inside.iter().any(|t| self.changes_through_shared(t, seen))
            }
            _ => false,
        }
    }

    /// Whether values of `ty` own memory (a `String`, `Vec` or `Box` in
    /// them), and whether a type in them has an `impl Drop`. Enums are
    /// followed through their type arguments (`Option<String>`).
    fn owns_memory_and_drops(&self, ty: &Ty, seen: &mut HashSet<Ty>) -> (bool, bool) {
        if !seen.insert(ty.clone()) {
            return (false, false);
        }
        let both = |a: (bool, bool), b: (bool, bool)| (a.0 || b.0, a.1 || b.1);
        match ty {
            Ty::Box(inner) => both((true, false), self.owns_memory_and_drops(inner, seen)),
            Ty::Tuple(tys) => tys.iter().fold((false, false), |acc, t| {
                both(acc, self.owns_memory_and_drops(t, seen))
            }),
            Ty::Array(elem, _) => self.owns_memory_and_drops(elem, seen),
            Ty::Adt(d, args) => {
                let is = |l| self.res.lang(l) == Some(*d);
                if is(LangItem::String) {
                    return (true, false);
                }
                // (`Vec`'s own `impl Drop` only frees its memory.)
                let mut out = (
                    is(LangItem::Vec),
                    !is(LangItem::Vec)
                        && self.res.lang(LangItem::Drop).is_some_and(|tr| {
                            self.trait_impls.iter().any(|i| {
                                i.trait_ == tr && matches!(&i.self_ty, Ty::Adt(s, _) if *s == *d)
                            })
                        }),
                );
                let inside = self.struct_fields(*d, args).unwrap_or_else(|| args.clone());
                for t in &inside {
                    out = both(out, self.owns_memory_and_drops(t, seen));
                }
                out
            }
            _ => (false, false),
        }
    }

    /// Why `ty` can't be added as a resource by a mod (with `init_resource`
    /// if `init`): it must be a struct that derives `Resource`, and
    /// `Default` for `init_resource`. The span is set by the caller.
    pub(super) fn resource_problem(&self, ty: &Ty, init: bool) -> Option<Diagnostic> {
        let at = Span::new(0, 0);
        let Ty::Adt(d, _) = ty else {
            return match ty {
                Ty::Unknown | Ty::Infer(_) => None,
                _ => Some(
                    Diagnostic::error(format!("`{}` isn't a resource", ty.display(self.res)), at)
                        .with_help("resources are structs with `#[derive(Resource)]`"),
                ),
            };
        };
        let name = &self.res.def(*d).name;
        if !self.res.resource_types.contains(d) {
            return Some(
                Diagnostic::error(format!("`{name}` isn't a resource"), at)
                    .with_help(format!("add `#[derive(Resource)]` to `{name}`"))
                    .with_note("a mod adds its own resources; the game adds the game's"),
            );
        }
        if let (true, true) = self.owns_memory_and_drops(ty, &mut HashSet::default()) {
            return Some(
                Diagnostic::error(
                    format!("`{name}` holds a `String` or a `Vec` and has an `impl Drop`"),
                    at,
                )
                .with_note("the host keeps a copy of a mod's resource owning memory between calls, and doesn't drop it in the mod yet")
                .with_help("keep the `impl Drop` on a type the resource doesn't hold, or hold plain data"),
            );
        }
        if init && !self.res.default_types.contains(d) {
            return Some(
                Diagnostic::error(format!("`{name}` doesn't implement `Default`"), at)
                    .with_help(format!(
                        "add `#[derive(Default)]` to `{name}`, or give it a starting value with `app.insert_resource({name} {{ .. }})`"
                    )),
            );
        }
        None
    }

    /// The mod's own components, messages and events (`#[derive(Component)]`,
    /// `Message`, `Event`, `EntityEvent`; defined in its first `own_len`
    /// bytes, all of them without) that own memory and have an `impl Drop`:
    /// the host keeps their values between calls, as a resource's, and
    /// doesn't drop them in the mod.
    /// E0107 for the program's own types naming a struct or enum with too
    /// many generic arguments (`LazyLock<i32, fn() -> i32, u8>`) or
    /// without one that has no default (`P` for `struct P<T, U = u8>`),
    /// worded as rustc's. Too many only for the program's types and the
    /// library's with defaults, whose parameters are std's: others may
    /// have fewer than std's (`HashMap`'s hasher), and lowering leaves an
    /// unexpected count unknown.
    pub(super) fn generic_count_problems(&self, file: &ast::SourceFile) -> Vec<Diagnostic> {
        struct Counts<'t, 'a> {
            t: &'t Tables<'a>,
            out: Vec<Diagnostic>,
        }
        impl visit::Visitor for Counts<'_, '_> {
            fn visit_ty(&mut self, ty: &ast::Ty) {
                visit::walk_ty(self, ty);
                let TyKind::Path(path) = &ty.kind else {
                    return;
                };
                let t = self.t;
                let Some(last) = path.segments.last() else {
                    return;
                };
                if path.span.start >= t.own_len || last.ident.name == "Self" {
                    return;
                }
                let Some(d) = t.path_def(path) else {
                    return;
                };
                let def = t.res.def(d);
                let kind = match def.kind {
                    DefKind::Struct => "struct",
                    DefKind::Enum => "enum",
                    _ => return,
                };
                let Some(total) = t.adt_generics.get(&d).map(Vec::len) else {
                    return;
                };
                let defaults = t.adt_defaults.get(&d);
                let required = defaults.map_or(total, |ds| {
                    ds.iter().rposition(Option::is_none).map_or(0, |i| i + 1)
                });
                let given = match &last.args {
                    Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                        .iter()
                        .filter(|a| {
                            matches!(a, ast::GenericArg::Type(_) | ast::GenericArg::Const(_))
                        })
                        .count(),
                    Some(_) => return,
                    None => 0,
                };
                let plural = |n: usize| if n == 1 { "" } else { "s" };
                let message = if given > total
                    && (def.name_span.start < t.own_len || defaults.is_some())
                {
                    let bound = if required < total { "at most " } else { "" };
                    format!(
                        "{kind} takes {bound}{total} generic argument{} but {given} generic argument{} {} supplied",
                        plural(total),
                        plural(given),
                        if given == 1 { "was" } else { "were" }
                    )
                } else if given < required && given == 0 {
                    format!("missing generics for {kind} `{}`", def.name)
                } else if given < required {
                    let bound = if required < total { "at least " } else { "" };
                    format!(
                        "{kind} takes {bound}{required} generic argument{} but {given} generic argument{} {} supplied",
                        plural(required),
                        plural(given),
                        if given == 1 { "was" } else { "were" }
                    )
                } else {
                    return;
                };
                self.out
                    .push(Diagnostic::error(message, path.span).with_code("E0107"));
            }
        }
        let mut counts = Counts {
            t: self,
            out: Vec::new(),
        };
        visit::Visitor::visit_file(&mut counts, file);
        counts.out
    }

    pub(super) fn component_problems(&self, own_len: Option<u32>) -> Vec<Diagnostic> {
        let mut defs: Vec<DefId> = self
            .res
            .component_types
            .union(&self.res.sent_types)
            .copied()
            .filter(|d| own_len.is_none_or(|l| self.res.def(*d).name_span.start < l))
            .collect();
        defs.sort_by_key(|d| d.0);
        defs.into_iter()
            .filter(|d| {
                self.owns_memory_and_drops(&Ty::Adt(*d, Vec::new()), &mut HashSet::default())
                    == (true, true)
            })
            .map(|d| {
                let def = self.res.def(d);
                let what = if self.res.component_types.contains(&d) {
                    "component"
                } else {
                    "message or event"
                };
                Diagnostic::error(
                    format!("`{}` holds a `String` or a `Vec` and has an `impl Drop`", def.name),
                    def.name_span,
                )
                .with_note(format!("the host keeps a copy of a mod's {what} owning memory between calls, and doesn't drop it in the mod yet"))
                .with_help(format!("keep the `impl Drop` on a type the {what} doesn't hold, or hold plain data"))
            })
            .collect()
    }

    /// The definition the prelude's `impl u32 { .. }` gives a primitive type.
    pub(super) fn primitive(&self, ty: &Ty) -> Option<DefId> {
        let name = match ty {
            Ty::Int(i) => i.name(),
            Ty::Float(FloatTy::F32) => "f32",
            Ty::Float(FloatTy::F64) => "f64",
            Ty::Bool => "bool",
            Ty::Char => "char",
            Ty::Str => "str",
            _ => return None,
        };
        self.primitives.get(name).copied()
    }

    /// A method on a type: from its impls, or from traits it implements.
    /// The names of the methods on `owner`, its own and its traits'.
    pub(super) fn method_names(&self, owner: DefId) -> Vec<&str> {
        std::iter::once(owner)
            .chain(self.traits_of.get(&owner).into_iter().flatten().copied())
            .flat_map(|p| self.methods_of.get(&p).into_iter().flatten())
            .map(|d| self.res.def(*d).name.as_str())
            .collect()
    }

    /// The traits among `bounds` (`Copy + Display + 'a`).
    pub(super) fn bound_traits(&self, bounds: &[ast::GenericBound]) -> Vec<DefId> {
        bounds
            .iter()
            .filter_map(|b| match b {
                ast::GenericBound::Trait { path, .. } => self.path_def(path),
                _ => None,
            })
            .filter(|d| self.res.def(*d).kind == DefKind::Trait)
            .collect()
    }

    /// A trait's supertraits, theirs, and so on (not the trait itself).
    pub(super) fn all_supertraits(&self, tr: DefId) -> Vec<DefId> {
        let mut out: Vec<DefId> = Vec::new();
        let mut todo = vec![tr];
        while let Some(t) = todo.pop() {
            for s in self.supertraits.get(&t).into_iter().flatten() {
                if *s != tr && !out.contains(s) {
                    out.push(*s);
                    todo.push(*s);
                }
            }
        }
        out
    }

    /// Adds to each generic parameter's bounds their supertraits: `T:
    /// Greeter` is `T: Named` too. Called once every trait is collected.
    pub(super) fn close_bounds(&mut self) {
        // `DoubleEndedIterator`'s `Item` is `Iterator`'s.
        for (i, d) in self.res.defs.iter().enumerate() {
            if d.kind == DefKind::AssocType
                && let Some(tr) = d.parent
                && self.supertraits.contains_key(&tr)
                && let Some(root) = self
                    .all_supertraits(tr)
                    .into_iter()
                    .find_map(|s| self.trait_assoc(s, &d.name))
            {
                self.assoc_root.insert(DefId(i as u32), root);
            }
        }
        // `I: DoubleEndedIterator<Item = u32>` fixes `Iterator`'s `Item`.
        let rooted: Vec<((DefId, DefId), ast::Ty)> = self
            .assoc_bounds
            .iter()
            .filter_map(|((p, d), t)| Some(((*p, *self.assoc_root.get(d)?), t.clone())))
            .collect();
        for (key, t) in rooted {
            self.assoc_bounds.entry(key).or_insert(t);
        }
        self.assoc_bounds_of.clear();
        let mut bounds: Vec<(&(DefId, DefId), &ast::Ty)> = self.assoc_bounds.iter().collect();
        bounds.sort_by_key(|(k, _)| **k);
        for ((p, decl), t) in bounds {
            if self.assoc_root.contains_key(decl) {
                continue;
            }
            self.assoc_bounds_of
                .entry(*p)
                .or_default()
                .push((*decl, t.clone()));
        }
        let params: Vec<DefId> = self.trait_bounds.keys().copied().collect();
        for g in params {
            let mut list = self.trait_bounds[&g].clone();
            for tr in list.clone() {
                for s in self.all_supertraits(tr) {
                    if !list.contains(&s) {
                        list.push(s);
                    }
                    if self.own_bounds.contains(&(g, tr)) {
                        self.own_bounds.insert((g, s));
                    }
                }
            }
            self.trait_bounds.insert(g, list);
        }
        // `where I::Item: Named`: `Item` is the associated type of one of
        // `I`'s traits (or of the one named, `<I as Iterator>::Item`).
        for (g, name, named, bounds) in std::mem::take(&mut self.pending_proj) {
            let traits = match named {
                Some(tr) => std::iter::once(tr)
                    .chain(self.all_supertraits(tr))
                    .collect(),
                None => self.trait_bounds.get(&g).cloned().unwrap_or_default(),
            };
            if let Some(decl) = traits.iter().find_map(|tr| self.trait_assoc(*tr, &name)) {
                let list = self.proj_bounds.entry((g, decl)).or_default();
                for b in bounds {
                    if !list.contains(&b) {
                        list.push(b);
                    }
                }
            }
        }
    }

    /// The traits a type is known to implement from bounds: a parameter's,
    /// and an associated type's (from its trait's declaration and `where`
    /// clauses), with their supertraits.
    pub(super) fn bounds_of(&self, ty: &Ty) -> Vec<DefId> {
        let mut out: Vec<DefId> = match ty {
            // `Self` in a trait's default method: the trait, and its
            // supertraits (`Display` for `Error`'s `Self`).
            Ty::Param(g) if self.res.def(*g).kind == DefKind::Trait => vec![*g],
            Ty::Param(g) => return self.trait_bounds.get(g).cloned().unwrap_or_default(),
            Ty::Assoc(base, decl) => {
                let mut v = self
                    .assoc_type_bounds
                    .get(decl)
                    .cloned()
                    .unwrap_or_default();
                if let Ty::Param(g) = &**base {
                    v.extend(self.proj_bounds.get(&(*g, *decl)).into_iter().flatten());
                }
                v
            }
            _ => return Vec::new(),
        };
        for tr in out.clone() {
            out.extend(self.all_supertraits(tr));
        }
        out.dedup();
        out
    }

    pub(super) fn method(&self, owner: DefId, name: &str) -> Option<DefId> {
        self.method_where(owner, name, |_| true)
    }

    /// [`Tables::method`] for a method call: an associated function
    /// without `self` (`impl A { fn get() }`) isn't one, so a trait's
    /// `get(&self)` for `A` is found past it, as rustc does.
    pub(super) fn method_with_self(&self, owner: DefId, name: &str) -> Option<DefId> {
        self.method_where(owner, name, |d| self.has_self(d))
    }

    /// Whether method `d` takes `self` (or isn't known yet: kept).
    pub(super) fn has_self(&self, d: DefId) -> bool {
        self.fns.get(&d).is_none_or(|i| i.sig.self_param.is_some())
    }

    fn method_where(
        &self,
        owner: DefId,
        name: &str,
        keep: impl Fn(DefId) -> bool,
    ) -> Option<DefId> {
        let find = |parent: DefId| {
            self.methods_of.get(&parent)?.iter().copied().find(|d| {
                let def = self.res.def(*d);
                def.kind == DefKind::Method && def.name == name && keep(*d)
            })
        };
        find(owner)
            .or_else(|| {
                self.traits_of
                    .get(&owner)
                    .into_iter()
                    .flatten()
                    .find_map(|tr| find(*tr))
            })
            // `self.name()` in a trait whose supertrait has `name`.
            .or_else(|| {
                (self.res.def(owner).kind == DefKind::Trait)
                    .then(|| self.all_supertraits(owner).into_iter().find_map(find))
                    .flatten()
            })
    }
}

impl Collect<'_, '_> {
    pub(super) fn self_ty(&self) -> Ty {
        self.ctx.last().map_or(Ty::Unknown, |c| c.self_ty.clone())
    }

    pub(super) fn fields(&self, data: &ast::VariantData, owner: DefId) -> Fields {
        match data {
            ast::VariantData::Named(fields) => Fields::Named(
                fields
                    .iter()
                    .filter_map(|f| {
                        let name = f.name.as_ref()?;
                        let def = self
                            .tables
                            .named(name)
                            .filter(|d| self.tables.res.def(*d).parent == Some(owner));
                        Some((name.name.clone(), def, f.ty.clone()))
                    })
                    .collect(),
            ),
            ast::VariantData::Tuple(fields) => {
                Fields::Tuple(fields.iter().map(|f| f.ty.clone()).collect())
            }
            ast::VariantData::Unit => Fields::Unit,
        }
    }

    pub(super) fn record_fn(&mut self, f: &ast::FnItem) {
        if let Some(def) = self.tables.named(&f.sig.name) {
            let mut generics = self
                .ctx
                .last()
                .map_or_else(Vec::new, |c| c.generics.clone());
            generics.extend(self.tables.generics(&f.sig.generics));
            self.tables.record_fn_bounds(&f.sig.generics, Some(def));
            self.tables.record_self_bounds(def, &f.sig.generics);
            // A trait's methods have no `Self` of their own (an impl's
            // around a trait is no longer in scope).
            let in_impl = self.ctx.len() == self.impl_self.len();
            let borrows = self
                .tables
                .result_borrows(&f.sig, self.impl_self.last().filter(|_| in_impl));
            if borrows.iter().any(|b| !b) {
                let impl_self = self.impl_self.last().filter(|_| in_impl);
                if let Some(fields) = self.tables.result_fields(&f.sig, impl_self, &borrows) {
                    self.tables.result_fields.insert(def, fields);
                }
                self.tables.result_borrows.insert(def, borrows);
            }
            let names: Vec<String> = generics
                .iter()
                .map(|g| self.tables.res.def(*g).name.clone())
                .collect();
            let via = self.tables.result_via(&f.sig, &names);
            if via.iter().any(Option::is_some) {
                self.tables.result_via.insert(def, via);
            }
            let via = self.tables.store_via(&f.sig, &names);
            if via.iter().any(Option::is_some) {
                self.tables.store_via.insert(def, via);
            }
            if let Some(stores) = self.tables.stores_into(&f.sig) {
                self.tables.stores_into.insert(def, stores);
            }
            let shared = super::lifetimes::shared_params(&f.sig);
            if shared.contains(&true) {
                self.tables.shared_params.insert(def, shared);
            }
            let info = FnInfo {
                sig: f.sig.clone(),
                self_ty: self.self_ty(),
                is_async: f.sig.is_async,
                generics,
            };
            self.tables.fns.insert(def, std::sync::Arc::new(info));
        }
    }
}

pub(super) fn impl_self(tables: &Tables, item: &ast::ImplItem) -> Ty {
    let allowed: HashSet<DefId> = tables.generics(&item.generics).into_iter().collect();
    match tables.lower(&item.self_ty, &Ty::Unknown, &allowed) {
        t @ (Ty::Adt(..)
        | Ty::Array(..)
        | Ty::Slice(_)
        | Ty::Box(_)
        | Ty::Int(_)
        | Ty::Float(_)
        | Ty::Bool
        | Ty::Char
        | Ty::Str) => t,
        // `impl Concat for &str`: a reference to one of those, or to a
        // slice (`impl Pattern for &[char]`) or array.
        Ty::Ref(m, inner)
            if matches!(
                *inner,
                Ty::Adt(..)
                    | Ty::Int(_)
                    | Ty::Float(_)
                    | Ty::Bool
                    | Ty::Char
                    | Ty::Str
                    | Ty::Slice(_)
                    | Ty::Array(..)
            ) =>
        {
            Ty::Ref(m, inner)
        }
        // `impl dyn Any { .. }`: a trait object's own methods.
        Ty::Dyn(tr, args, auto) if item.trait_ref.is_none() => Ty::Dyn(tr, args, auto),
        // `impl<T: Display> Shout for T`: a blanket impl.
        Ty::Param(g) if item.trait_ref.is_some() && allowed.contains(&g) => Ty::Param(g),
        // `impl<T: AsRef<str>> AsRef<str> for &T`: one for every reference
        // to a type that has the trait.
        Ty::Ref(m, inner)
            if item.trait_ref.is_some()
                && matches!(*inner, Ty::Param(g) if allowed.contains(&g)) =>
        {
            Ty::Ref(m, inner)
        }
        // `impl ToSocketAddrs for (&str, u16)`: a trait for a tuple.
        Ty::Tuple(ts) if item.trait_ref.is_some() && !ts.is_empty() => Ty::Tuple(ts),
        // `impl Params for ()`: a trait for the unit type.
        Ty::Unit if item.trait_ref.is_some() => Ty::Unit,
        _ => Ty::Unknown,
    }
}

impl Visitor for Collect<'_, '_> {
    /// A body: the items in it (`fn helper<K>()` in a method) don't take
    /// the enclosing impl's generics or `Self`, as in Rust.
    fn visit_block(&mut self, block: &ast::Block) {
        let ctx = std::mem::take(&mut self.ctx);
        let impl_self = std::mem::take(&mut self.impl_self);
        visit::walk_block(self, block);
        self.ctx = ctx;
        self.impl_self = impl_self;
    }

    fn visit_item(&mut self, item: &ast::Item) {
        match &item.kind {
            ast::ItemKind::Fn(f) => self.record_fn(f),
            ast::ItemKind::Struct(s) => {
                // `struct Peekable<I: Iterator>`: its fields may use `I::Item`.
                self.tables.record_fn_bounds(&s.generics, None);
                if let Some(def) = self.tables.named(&s.name) {
                    let fields = self.fields(&s.fields, def);
                    let generics = self.tables.generics(&s.generics);
                    self.tables.adts.insert(
                        def,
                        AdtInfo {
                            fields,
                            owner: Ty::Adt(def, generics.iter().map(|g| Ty::Param(*g)).collect()),
                            generics,
                            tail_maybe_unsized: s.generics.last_type_param_maybe_unsized(),
                        },
                    );
                }
            }
            ast::ItemKind::Enum(e) => {
                self.tables.record_fn_bounds(&e.generics, None);
                if let Some(def) = self.tables.named(&e.name) {
                    let generics = self.tables.generics(&e.generics);
                    // `A = 1`: it, and each variant after it, one more. A
                    // value the compiler can't work out leaves that variant
                    // and those after it out (casting them isn't compiled).
                    if e.variants.iter().any(|v| v.discriminant.is_some()) {
                        let mut next: Option<i128> = Some(0);
                        for v in &e.variants {
                            if let Some(d) = &v.discriminant {
                                next = self.tables.const_i128(d);
                            }
                            if let (Some(n), Some(vdef)) = (next, self.tables.named(&v.name)) {
                                self.tables.discriminants.insert(vdef, n);
                            }
                            next = next.and_then(|n| n.checked_add(1));
                        }
                    }
                    for v in &e.variants {
                        if let Some(vdef) = self.tables.named(&v.name) {
                            let fields = self.fields(&v.fields, vdef);
                            self.tables.adts.insert(
                                vdef,
                                AdtInfo {
                                    fields,
                                    owner: Ty::Adt(
                                        def,
                                        generics.iter().map(|g| Ty::Param(*g)).collect(),
                                    ),
                                    generics: generics.clone(),
                                    tail_maybe_unsized: false,
                                },
                            );
                        }
                    }
                }
            }
            ast::ItemKind::TypeAlias(t) => {
                if let (Some(def), Some(ty)) = (self.tables.named(&t.name), &t.ty) {
                    let generics = self.tables.generics(&t.generics);
                    // `type Result<T = (), E = BevyError>`: the defaults.
                    let defaults = t
                        .generics
                        .params
                        .iter()
                        .filter_map(|p| match p {
                            ast::GenericParam::Type { default, .. } => Some(default.clone()),
                            _ => None,
                        })
                        .collect();
                    self.tables
                        .type_aliases
                        .insert(def, (ty.clone(), generics, defaults));
                }
            }
            ast::ItemKind::Const(c) => {
                if let Some(def) = c.name.as_ref().and_then(|n| self.tables.named(n)) {
                    self.tables
                        .consts
                        .insert(def, (c.ty.clone(), self.self_ty()));
                    if let Some(v) = c.value.as_ref().and_then(|e| self.tables.const_int(e)) {
                        self.tables.const_values.insert(def, v);
                    }
                }
            }
            ast::ItemKind::Static(s) => {
                if let Some(def) = self.tables.named(&s.name) {
                    self.tables
                        .consts
                        .insert(def, (s.ty.clone(), self.self_ty()));
                }
            }
            ast::ItemKind::Impl(i) => {
                self.tables.record_fn_bounds(&i.generics, None);
                let ctx = Ctx {
                    self_ty: impl_self(self.tables, i),
                    generics: self.tables.generics(&i.generics),
                };
                // Bounds deciding parameters the type doesn't have (`T` in
                // `impl<'a, I: Iterator<Item = &'a T>, T> .. for Copied<I>`).
                let wheres: Vec<(DefId, DefId, Ty)> = {
                    let allowed: HashSet<DefId> = ctx.generics.iter().copied().collect();
                    let mut w: Vec<(DefId, DefId, Ty)> = self
                        .tables
                        .assoc_bounds
                        .iter()
                        .filter(|((p, _), _)| ctx.generics.contains(p))
                        .map(|((p, d), t)| (*p, *d, self.tables.lower(t, &ctx.self_ty, &allowed)))
                        .collect();
                    w.sort_by_key(|(p, d, _)| (*p, *d));
                    w
                };
                let trait_def = i
                    .trait_ref
                    .as_ref()
                    .and_then(|t| self.tables.path_def(t))
                    .filter(|d| self.tables.res.def(*d).kind == DefKind::Trait);
                if let (Some(tr), Some(tref)) = (trait_def, &i.trait_ref) {
                    let allowed: HashSet<DefId> = ctx.generics.iter().copied().collect();
                    let trait_args = match tref.segments.last().and_then(|s| s.args.as_ref()) {
                        Some(ast::GenericArgs::AngleBracketed { args, .. }) => args
                            .iter()
                            .filter_map(|a| match a {
                                ast::GenericArg::Type(t) => {
                                    Some(self.tables.lower(t, &ctx.self_ty, &allowed))
                                }
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    let methods = i
                        .items
                        .iter()
                        .filter_map(|a| match &a.kind {
                            ast::AssocItemKind::Fn(f) => {
                                Some((f.sig.name.name.clone(), self.tables.named(&f.sig.name)?))
                            }
                            _ => None,
                        })
                        .collect();
                    self.tables.trait_impls.push(TraitImpl {
                        trait_: tr,
                        trait_args,
                        self_ty: ctx.self_ty.clone(),
                        generics: ctx.generics.clone(),
                        methods,
                        negative: i.negative,
                        wheres: wheres.clone(),
                    });
                }
                for assoc in &i.items {
                    if let ast::AssocItemKind::Type {
                        name, ty: Some(ty), ..
                    } = &assoc.kind
                        && let Some(def) = self.tables.named(name)
                    {
                        let allowed: HashSet<DefId> = ctx.generics.iter().copied().collect();
                        if let Some(decl) =
                            trait_def.and_then(|tr| self.tables.trait_assoc(tr, &name.name))
                        {
                            let value = self.tables.lower(ty, &ctx.self_ty, &allowed);
                            self.tables.assoc_values.push(AssocValue {
                                decl,
                                self_ty: ctx.self_ty.clone(),
                                value,
                                wheres: wheres.clone(),
                            });
                        }
                        self.tables
                            .assoc_types
                            .insert(def, (ty.clone(), ctx.self_ty.clone(), allowed));
                    }
                }
                self.ctx.push(ctx);
                self.impl_self.push(i.self_ty.clone());
                visit::walk_item(self, item);
                self.impl_self.pop();
                self.ctx.pop();
                return;
            }
            ast::ItemKind::Trait(t) => {
                let trait_def = self.tables.named(&t.name);
                let self_ty = trait_def.map_or(Ty::Unknown, Ty::Param);
                // `Self` is a generic parameter of the trait's methods: each
                // call says which type it's for (`describe::<Circle>`).
                let mut generics: Vec<DefId> = trait_def.into_iter().collect();
                let own = self.tables.generics(&t.generics);
                if let Some(tr) = trait_def {
                    self.tables.trait_generics.insert(tr, own.len());
                    // `dyn Iterator<Item = u32>`'s `Item` is `u32`: the
                    // type's arguments (the trait's, then its associated
                    // types', in order) give each, as an impl
                    // `impl<T, A> Trait<T> for dyn Trait<T, Item = A>` would.
                    let assoc = self.tables.trait_assoc_types(tr);
                    if !assoc.is_empty() {
                        let mut pattern: Vec<Ty> = own.iter().map(|g| Ty::Param(*g)).collect();
                        pattern.extend(assoc.iter().map(|a| Ty::Param(*a)));
                        let self_ty = Ty::Dyn(tr, pattern, AutoTraits::default());
                        for a in assoc {
                            self.tables.assoc_values.push(AssocValue {
                                decl: a,
                                self_ty: self_ty.clone(),
                                value: Ty::Param(a),
                                wheres: Vec::new(),
                            });
                        }
                    }
                    // `trait Greeter: Named`.
                    let supers: Vec<DefId> = t
                        .supertraits
                        .iter()
                        .filter_map(|b| match b {
                            ast::GenericBound::Trait { path, .. } => self.tables.path_def(path),
                            _ => None,
                        })
                        .filter(|d| self.tables.res.def(*d).kind == DefKind::Trait)
                        .collect();
                    if !supers.is_empty() {
                        self.tables.supertraits.insert(tr, supers);
                    }
                }
                generics.extend(own);
                self.ctx.push(Ctx { self_ty, generics });
                visit::walk_item(self, item);
                self.ctx.pop();
                return;
            }
            _ => {}
        }
        visit::walk_item(self, item);
    }

    fn visit_assoc_item(&mut self, item: &ast::AssocItem) {
        match &item.kind {
            ast::AssocItemKind::Fn(f) => self.record_fn(f),
            ast::AssocItemKind::Const { name, ty, .. } => {
                if let Some(def) = self.tables.named(name) {
                    self.tables.consts.insert(def, (ty.clone(), self.self_ty()));
                }
            }
            // `type Unit: Copy + Display;` in a trait.
            ast::AssocItemKind::Type {
                name,
                bounds,
                ty: None,
                ..
            } => {
                if let Some(def) = self.tables.named(name)
                    && self.tables.res.def(def).kind == DefKind::AssocType
                {
                    let traits = self.tables.bound_traits(bounds);
                    if !traits.is_empty() {
                        self.tables.assoc_type_bounds.insert(def, traits);
                    }
                    // `Iterator<Item = Self::Item>`: what it fixes.
                    for b in bounds {
                        if let ast::GenericBound::Trait { path, .. } = b
                            && let Some(tr) = self.tables.path_def(path)
                            && let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
                                path.segments.last().and_then(|s| s.args.as_ref())
                        {
                            for a in args {
                                if let ast::GenericArg::Binding { name, ty } = a
                                    && let Some(inner) = self.tables.trait_assoc(tr, &name.name)
                                {
                                    self.tables
                                        .assoc_type_fixed
                                        .insert((def, inner), ty.clone());
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        visit::walk_assoc_item(self, item);
    }
}

/// The traits each type parameter in `generics` is bounded by, inline or
/// in `where`, in order.
pub(super) fn param_bounds(tables: &Tables, generics: &ast::Generics) -> Vec<Vec<DefId>> {
    generics
        .params
        .iter()
        .filter_map(|p| match p {
            ast::GenericParam::Type { name, bounds, .. } => Some((name, bounds)),
            _ => None,
        })
        .map(|(name, bounds)| {
            let mut traits = tables.bound_traits(bounds);
            for w in &generics.where_clause {
                if let ast::WherePredicate::Bound { ty, bounds, .. } = w
                    && let TyKind::Path(path) = &ty.kind
                    && let [seg] = path.segments.as_slice()
                    && seg.ident.name == name.name
                {
                    traits.extend(tables.bound_traits(bounds));
                }
            }
            traits
        })
        .collect()
}

pub(super) fn adt_generics(items: &[ast::Item], tables: &mut Tables) {
    for item in items {
        let (name, generics) = match &item.kind {
            ast::ItemKind::Struct(s) => (&s.name, &s.generics),
            ast::ItemKind::Enum(e) => (&e.name, &e.generics),
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    adt_generics(items, tables);
                }
                continue;
            }
            _ => continue,
        };
        if let Some(def) = tables.named(name) {
            let g = tables.generics(generics);
            let defaults: Vec<Option<ast::Ty>> = (generics.params.iter())
                .filter_map(|p| match p {
                    ast::GenericParam::Type { default, .. } => Some(default.clone()),
                    ast::GenericParam::Const { .. } => Some(None),
                    ast::GenericParam::Lifetime { .. } => None,
                })
                .collect();
            if defaults.iter().any(Option::is_some) {
                tables.adt_defaults.insert(def, defaults);
            }
            tables.adt_generics.insert(def, g);
            if generics
                .params
                .iter()
                .any(|p| matches!(p, ast::GenericParam::Lifetime { .. }))
            {
                tables.adt_lifetimes.insert(def);
                if let ast::ItemKind::Struct(s) = &item.kind
                    && let ast::VariantData::Named(fs) | ast::VariantData::Tuple(fs) = &s.fields
                {
                    let fields = (fs.iter().enumerate())
                        .map(|(i, f)| {
                            let mut names = Vec::new();
                            tables.lifetimes(&f.ty, &mut names);
                            let name = f.name.as_ref().map_or(i.to_string(), |n| n.name.clone());
                            (name, names.into_iter().flatten().collect())
                        })
                        .collect();
                    tables.adt_field_lifetimes.insert(def, fields);
                    if generics
                        .params
                        .iter()
                        .all(|p| matches!(p, ast::GenericParam::Lifetime { .. }))
                    {
                        let names = (generics.params.iter())
                            .filter_map(|p| match p {
                                ast::GenericParam::Lifetime { lifetime, .. } => {
                                    Some(lifetime.name.clone())
                                }
                                _ => None,
                            })
                            .collect();
                        tables.adt_lifetime_params.insert(def, names);
                    }
                }
            }
            let bounds = param_bounds(tables, generics);
            tables.adt_param_bounds.insert(def, bounds);
        }
    }
}
