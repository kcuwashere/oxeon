//! Which functions are compiled: candidates, their signatures, and the
//! instances generic functions need.

use super::*;

/// How a parameter arrives.
#[derive(Clone)]
pub(crate) enum ParamRepr {
    /// A value of a zero-sized type (`()`, a function item): nothing.
    None,
    Value(Scalar),
    /// A struct, enum or tuple: an `i32` pointer to a copy the callee owns.
    Memory,
    /// Two `i32`s: rows pointer and row count.
    Query(QueryLocal),
}

/// How a result is returned.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum RetRepr {
    None,
    Value(Scalar),
    /// Written through a hidden first parameter pointing at the caller's
    /// destination.
    Memory,
}

#[derive(Clone)]
pub(crate) struct QueryLocal {
    /// Each item's struct and whether it's borrowed mutably.
    pub(crate) items: Vec<(bool, DefId)>,
    pub(crate) offsets: Vec<u32>,
    pub(crate) row_size: u32,
}

#[derive(Clone)]
pub(crate) struct Candidate<'a> {
    pub(crate) def: DefId,
    /// Type arguments, for an instance of a generic function.
    pub(crate) type_args: Vec<Ty>,
    pub(crate) subst: HashMap<DefId, Ty>,
    pub(crate) export_name: String,
    /// The function, or `None` for a closure body.
    pub(crate) item: Option<&'a ast::FnItem>,
    /// For a closure body: the closure's id.
    pub(crate) closure: Option<u32>,
    /// A `static`'s initializer (`def`).
    pub(crate) static_init: bool,
    /// A closure's body as a `dyn FnOnce`, which drops its captures
    /// ([`oxeon_mir::Body::owns_env`]).
    pub(crate) owns_env: bool,
    /// Including `self` (and a closure's environment).
    pub(crate) params: Vec<(DefId, ParamRepr)>,
    pub(crate) param_tys: Vec<Ty>,
    pub(crate) ret: RetRepr,
    pub(crate) ret_ty: Ty,
    /// `Some` for Bevy systems.
    pub(crate) system: Option<Vec<SystemParam>>,
    /// A system that returns `Result<(), E>`: its parameters. The system
    /// the host calls is compiled again from it ([`Callee::System`]); this
    /// one, for Oxeon's own calls, isn't exported.
    pub(crate) fallible_system: Option<Vec<SystemParam>>,
    /// The system compiled from a [`fallible_system`](Self::fallible_system):
    /// it returns nothing, and reports an `Err` to the host.
    pub(crate) reports_err: bool,
    /// A function as a `dyn Fn` ([`Callee::FnAsDyn`](crate::instances::Callee::FnAsDyn)):
    /// `params` and `param_tys` start with the data pointer it doesn't read.
    pub(crate) data_param: bool,
    /// Exported for the host whatever its parameters and wherever it's
    /// from (a closure observer's captures' drop, an instance of the
    /// library's `__dyn_drop_in_place`).
    pub(crate) host_export: bool,
}

impl Candidate<'_> {
    pub(crate) fn wasm_params(&self) -> Vec<ValType> {
        let sret = (self.ret == RetRepr::Memory).then_some(ValType::I32);
        sret.into_iter()
            .chain(self.params.iter().flat_map(|(_, p)| match p {
                ParamRepr::None => Vec::new(),
                ParamRepr::Value(s) => vec![s.val_type()],
                ParamRepr::Memory => vec![ValType::I32],
                ParamRepr::Query(_) => vec![ValType::I32, ValType::I32],
            }))
            .collect()
    }

    /// Whether the host can call it: systems, and functions with only numbers
    /// in and out.
    pub(crate) fn exported(&self) -> bool {
        // Systems are called by the host however their parameters are
        // passed (`Commands` is a pointer).
        if self.system.is_some() || self.host_export {
            return true;
        }
        // Its system is exported under its name.
        if self.fallible_system.is_some() {
            return false;
        }
        self.type_args.is_empty()
            && self.ret != RetRepr::Memory
            && self
                .params
                .iter()
                .all(|(_, p)| !matches!(p, ParamRepr::Memory))
    }
}

/// Free functions, and methods in `impl` blocks, including in inline
/// modules.
pub(crate) fn collect_fns<'a>(
    items: &'a [ast::Item],
    prefix: &str,
    cx: &FnsCx,
    out: &mut Vec<Candidate<'a>>,
    generic: &mut HashMap<DefId, GenericFn<'a>>,
) {
    for item in items {
        // Functions (and impls) declared in a method's body.
        if let ast::ItemKind::Impl(i) = &item.kind {
            for assoc in &i.items {
                if let ast::AssocItemKind::Fn(f) = &assoc.kind
                    && let Some(body) = &f.body
                {
                    let inner = format!("{prefix}{}::", f.sig.name.name);
                    for stmt in &body.stmts {
                        if let ast::StmtKind::Item(nested) = &stmt.kind {
                            collect_fns(std::slice::from_ref(nested), &inner, cx, out, generic);
                        }
                    }
                }
            }
        }
        match &item.kind {
            ast::ItemKind::Fn(f) => {
                add_fn(f, prefix.to_owned(), &[], cx, out, generic);
                // Functions (and impls) declared in its body: `fn main() {
                // fn helper() {} }`, named after the function they're in.
                if let Some(body) = &f.body {
                    let inner = format!("{prefix}{}::", f.sig.name.name);
                    for stmt in &body.stmts {
                        if let ast::StmtKind::Item(nested) = &stmt.kind {
                            collect_fns(std::slice::from_ref(nested), &inner, cx, out, generic);
                        }
                    }
                }
            }
            ast::ItemKind::Impl(i) => {
                // `impl Concat for &str`: named after the type behind the
                // reference, marked so it's apart from `impl .. for str`.
                let (mut self_ty, mut refs) = (&i.self_ty, String::new());
                while let ast::TyKind::Ref { ty, .. } = &self_ty.kind {
                    self_ty = ty;
                    refs.push('&');
                }
                // `impl Pattern for &[char]`: named after the slice; `impl
                // ToSocketAddrs for (&str, u16)`, after the tuple.
                let shape = match &self_ty.kind {
                    ast::TyKind::Slice(_) | ast::TyKind::Array { .. } => Some("[_]"),
                    ast::TyKind::Tuple(_) => Some("(_)"),
                    _ => None,
                };
                if let Some(shape) = shape {
                    let impl_generics: Vec<DefId> = i
                        .generics
                        .params
                        .iter()
                        .filter_map(|p| match p {
                            ast::GenericParam::Type { name, .. }
                            | ast::GenericParam::Const { name, .. } => def_named(cx.res, name),
                            _ => None,
                        })
                        .collect();
                    for assoc in &i.items {
                        if let ast::AssocItemKind::Fn(f) = &assoc.kind {
                            add_fn(
                                f,
                                format!("{prefix}{refs}{shape}::"),
                                &impl_generics,
                                cx,
                                out,
                                generic,
                            );
                        }
                    }
                    continue;
                }
                let path = match &self_ty.kind {
                    ast::TyKind::Path(path) => path,
                    // `impl dyn Any { .. }`.
                    ast::TyKind::DynTrait(bounds) => match bounds.first() {
                        Some(ast::GenericBound::Trait { path, .. }) => path,
                        _ => continue,
                    },
                    _ => continue,
                };
                let dyn_ = if matches!(self_ty.kind, ast::TyKind::DynTrait(_)) {
                    "dyn "
                } else {
                    ""
                };
                let Some(type_name) = path
                    .segments
                    .last()
                    .map(|s| format!("{refs}{dyn_}{}", s.ident.name))
                else {
                    continue;
                };
                let impl_generics: Vec<DefId> = i
                    .generics
                    .params
                    .iter()
                    .filter_map(|p| match p {
                        ast::GenericParam::Type { name, .. } => def_named(cx.res, name),
                        _ => None,
                    })
                    .collect();
                for assoc in &i.items {
                    if let ast::AssocItemKind::Fn(f) = &assoc.kind {
                        add_fn(
                            f,
                            format!("{prefix}{type_name}::"),
                            &impl_generics,
                            cx,
                            out,
                            generic,
                        );
                    }
                }
            }
            // A trait's default methods are generic over `Self`: one instance
            // per type that uses the default.
            ast::ItemKind::Trait(t) => {
                let Some(trait_def) = def_named(cx.res, &t.name) else {
                    continue;
                };
                for assoc in &t.items {
                    if let ast::AssocItemKind::Fn(f) = &assoc.kind
                        && f.body.is_some()
                    {
                        add_fn(
                            f,
                            format!("{prefix}{}::", t.name.name),
                            &[trait_def],
                            cx,
                            out,
                            generic,
                        );
                    }
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_fns(
                        items,
                        &format!("{prefix}{}::", m.name.name),
                        cx,
                        out,
                        generic,
                    );
                }
            }
            _ => {}
        }
    }
}

/// A function is generic if it or its impl has type parameters; it's then
/// compiled once per set of type arguments it's called with.
pub(crate) fn add_fn<'a>(
    f: &'a ast::FnItem,
    prefix: String,
    impl_generics: &[DefId],
    cx: &FnsCx,
    out: &mut Vec<Candidate<'a>>,
    generic: &mut HashMap<DefId, GenericFn<'a>>,
) {
    // The library's intrinsics are code generation's own: they have no
    // body to compile.
    if f.body.is_none() {
        return;
    }
    // A prelude function the program doesn't use: it has no types to
    // compile with.
    if f.sig.name.span.start as usize >= cx.own_len
        && !cx.types.all_checked
        && def_named(cx.res, &f.sig.name).is_none_or(|d| !cx.types.checked_fns.contains(&d))
    {
        return;
    }
    let mut params = impl_generics.to_vec();
    params.extend(generic_params(cx.res, f));
    if params.is_empty() {
        let none = HashMap::default();
        if let Ok(c) = candidate(f, &prefix, cx.res, cx.types, cx.layouts, cx.lcx, &none) {
            out.push(c);
        }
    } else if let Some(def) = def_named(cx.res, &f.sig.name) {
        generic.insert(
            def,
            GenericFn {
                prefix,
                item: f,
                params,
            },
        );
    }
}

/// What finding functions needs.
pub(crate) struct FnsCx<'a> {
    pub(crate) res: &'a Resolution,
    pub(crate) types: &'a TypeckResults,
    /// Where the prelude starts: its functions are only candidates if the
    /// program uses them (the type checker checked them).
    pub(crate) own_len: usize,
    pub(crate) layouts: &'a Layouts,
    pub(crate) lcx: &'a LayoutCx<'a>,
}

/// A generic function, compiled per instance.
pub(crate) struct GenericFn<'a> {
    pub(crate) prefix: String,
    pub(crate) item: &'a ast::FnItem,
    /// Its impl's type parameters, then its own (the order of
    /// [`TypeckResults::call_type_args`]).
    pub(crate) params: Vec<DefId>,
}

/// `Res`, `ResMut` or `Query`, when that's how the parameter is written.
pub(crate) fn bevy_param_kind(ty: &ast::Ty) -> Option<&str> {
    let ast::TyKind::Path(path) = &ty.kind else {
        return None;
    };
    let name = path.segments.last()?.ident.name.as_str();
    matches!(
        name,
        "Res"
            | "ResMut"
            | "Local"
            | "Query"
            | "Commands"
            | "MessageReader"
            | "MessageWriter"
            | "On"
    )
    .then_some(name)
}

/// The filters of `Query<D, F>`, by component name.
#[derive(Default)]
pub(crate) struct Filters {
    pub(crate) with: Vec<String>,
    pub(crate) without: Vec<String>,
    pub(crate) changed: Vec<String>,
    pub(crate) added: Vec<String>,
}

/// Whether `d` is one of Bevy's query filters (`With`, `Or`, ..).
fn is_filter(d: DefId, res: &Resolution) -> bool {
    use oxeon_types::LangItem as L;
    [
        L::QueryWith,
        L::QueryWithout,
        L::QueryChanged,
        L::QueryAdded,
        L::QueryOr,
    ]
    .into_iter()
    .any(|item| res.lang(item) == Some(d))
}

/// The `With`, `Without`, `Changed` and `Added` filters of a query's
/// checked type (aliases expanded, tuples flattened), by component name.
/// A filter code generation can't express refuses the system: run
/// unfiltered, its queries could conflict (Bevy's B0001) or see rows
/// they shouldn't.
pub(crate) fn query_filters(
    filters: &[(oxeon_types::QueryFilter, Ty)],
    lcx: &LayoutCx,
) -> Result<Filters> {
    use oxeon_types::QueryFilter;
    let mut out = Filters::default();
    for (filter, component) in filters {
        let refused = |written: String| {
            format!(
                "filters its query by `{written}`, which mods can't use yet (they can use `With`, `Without`, `Changed` and `Added` of a component, or a tuple of them)"
            )
        };
        let list = match filter {
            QueryFilter::With => &mut out.with,
            QueryFilter::Without => &mut out.without,
            QueryFilter::Changed => &mut out.changed,
            QueryFilter::Added => &mut out.added,
            QueryFilter::Other => return Err(refused(component.display(lcx.res))),
        };
        if !matches!(component, Ty::Adt(..)) {
            return Err(refused(format!(
                "{}<{}>",
                filter.name(),
                component.display(lcx.res)
            )));
        }
        list.push(lcx.host_name(component));
    }
    Ok(out)
}

pub(crate) fn candidate<'a>(
    f: &'a ast::FnItem,
    prefix: &str,
    res: &Resolution,
    types: &TypeckResults,
    layouts: &Layouts,
    lcx: &LayoutCx,
    subst: &HashMap<DefId, Ty>,
) -> Result<Candidate<'a>> {
    let def = def_named(res, &f.sig.name).ok_or("isn't resolved")?;
    if f.body.is_none() || f.sig.is_async {
        return Err("is async".to_owned());
    }
    let mut params = Vec::new();
    let mut param_tys = Vec::new();
    if let Some(sp) = &f.sig.self_param {
        let self_def = oxeon_mir::build::self_param(res, sp).ok_or("has an unresolved `self`")?;
        let ty = &types.normalize(
            &types
                .binding_types
                .get(&self_def)
                .ok_or("has an untyped `self`")?
                .subst(subst),
        );
        params.push((self_def, param_repr(lcx, ty)?));
        param_tys.push(ty.clone());
    }
    let mut system = Vec::new();
    // Whether every parameter is a system parameter (with none, `plugin`
    // decides).
    let mut system_params = f.sig.self_param.is_none();
    for p in &f.sig.params {
        // (A pattern's parameter has no definition of its own: the
        // function's stands in, as only the MIR binds parameters.)
        let (param, ty) = oxeon_mir::fn_param(res, types, p)?;
        let pdef = match param {
            oxeon_mir::Param::Var(d) => d,
            oxeon_mir::Param::Pat(_) => def,
        };
        let ty = &types.normalize(&ty.subst(subst));
        let gets = |name: &str| f.body.as_ref().is_some_and(|b| calls_get(b, name));
        let (param, repr) = system_param(&p.ty, &p.pat, ty, &gets, types, layouts, lcx)?;
        match param {
            Some(param) => system.push(param),
            None => system_params = false,
        }
        params.push((pdef, repr));
        param_tys.push(ty.clone());
    }
    let ret_ty = types.normalize(&oxeon_mir::build::return_type(f, res, types).subst(subst));
    let ret = match lcx.class(&ret_ty)? {
        Class::None => RetRepr::None,
        Class::Scalar(s) => RetRepr::Value(s),
        Class::Memory(_) => RetRepr::Memory,
    };
    // Parameters Bevy refuses together (`Query<&mut T>` twice): a panic
    // when the game starts the system, so it's never compiled as one.
    if system_params {
        let names: Vec<String> = f.sig.params.iter().map(|p| pat_name(&p.pat)).collect();
        if let Some(why) = crate::schedule::param_conflict(&system, &names) {
            return Err(why);
        }
    }
    let is_system = system_params && !f.sig.params.is_empty() && ret == RetRepr::None;
    // `-> Result<(), E>`: compiled again as a system ([`Callee::System`]).
    let returns_result = matches!(&ret_ty, Ty::Adt(d, args)
        if res.lang(oxeon_types::LangItem::Result) == Some(*d) && args.first() == Some(&Ty::Unit));
    // `fn main() -> ExitCode`: compiled again too, to end with its status.
    let returns_exit_code = f.sig.params.is_empty()
        && matches!(&ret_ty, Ty::Adt(d, _) if res.lang(oxeon_types::LangItem::ExitCode) == Some(*d));
    let fallible_system =
        (system_params && (returns_result || returns_exit_code) && subst.is_empty())
            .then(|| system.clone());
    Ok(Candidate {
        def,
        // Set by the caller for instances of generic functions.
        type_args: Vec::new(),
        subst: subst.clone(),
        export_name: format!("{prefix}{}", f.sig.name.name),
        item: Some(f),
        closure: None,
        static_init: false,
        owns_env: false,
        params,
        param_tys,
        ret,
        ret_ty,
        system: (is_system && subst.is_empty()).then_some(system),
        fallible_system,
        reports_err: false,
        data_param: false,
        host_export: false,
    })
}

/// One parameter of a system or observer, written `pat: ast_ty`, of type
/// `ty`: what the host passes for it (`None` when it isn't a system
/// parameter), and how the body takes it. `gets` says whether the body
/// calls `get` on the parameter by this name (a query then gets its
/// entities).
fn system_param(
    ast_ty: &ast::Ty,
    pat: &ast::Pat,
    ty: &Ty,
    gets: &dyn Fn(&str) -> bool,
    types: &TypeckResults,
    layouts: &Layouts,
    lcx: &LayoutCx,
) -> Result<(Option<SystemParam>, ParamRepr)> {
    let res = lcx.res;
    let kind = bevy_param_kind(ast_ty);
    if let Ty::Query(items, filters) = ty {
        let mut q = QueryLocal {
            items: Vec::new(),
            offsets: Vec::new(),
            row_size: 0,
        };
        let mut components = Vec::new();
        let mut row_align = 1;
        for (mutable, item) in items {
            let Ty::Adt(d, _) = item else {
                return Err(format!(
                    "queries `{}`, which code generation can't handle yet",
                    item.display(res)
                ));
            };
            // A filter written as data (`Query<With<A>>`): rustc's E0277,
            // as Bevy's filters aren't `QueryData`.
            if is_filter(*d, res) {
                return Err(format!(
                    "queries `{}`, a filter: a query's filters come second (`Query<&T, With<A>>`)",
                    item.display(res)
                ));
            }
            let layout = layouts.get(d).ok_or_else(|| {
                format!("queries `{}`, which has no memory layout", res.def(*d).name)
            })?;
            let offset = align_to(q.row_size, layout.align);
            q.items.push((*mutable, *d));
            q.offsets.push(offset);
            q.row_size = offset + layout.size;
            row_align = row_align.max(layout.align);
            components.push(QueryComponent {
                ty: layout.name.clone(),
                mutable: *mutable,
                offset,
            });
        }
        // `q.get(entity)` finds the row by its entity: a query that
        // doesn't name `Entity` gets it after its items, and so does one
        // the system lends a function (`&q`), whose rows are laid out as
        // [`lent_query`] lays them out.
        let has_entity = items.iter().any(|(_, t)| oxeon_types::is_entity(t, res));
        if !has_entity
            && let ast::PatKind::Ident { name, .. } = &pat.kind
            && gets(&name.name)
            && let Some(entity) = res.lang(oxeon_types::LangItem::Entity)
            && let Some(layout) = layouts.get(&entity)
        {
            let offset = align_to(q.row_size, layout.align);
            q.items.push((false, entity));
            q.offsets.push(offset);
            q.row_size = offset + layout.size;
            row_align = row_align.max(layout.align);
            components.push(QueryComponent {
                ty: layout.name.clone(),
                mutable: false,
                offset,
            });
        }
        q.row_size = align_to(q.row_size, row_align);
        let filters = query_filters(filters, lcx)?;
        let param = if kind == Some("MessageReader") {
            SystemParam::Messages {
                ty: components[0].ty.clone(),
                row_size: q.row_size,
            }
        } else {
            SystemParam::Query {
                row_size: q.row_size,
                components,
                with: filters.with,
                without: filters.without,
                changed: filters.changed,
                added: filters.added,
            }
        };
        return Ok((Some(param), ParamRepr::Query(q)));
    }
    let repr = param_repr(lcx, ty)?;
    let param = match (kind, ty) {
        (Some("Res" | "ResMut"), Ty::Ref(mutable, inner)) => Some(SystemParam::Res {
            ty: lcx.host_name(inner),
            mutable: *mutable,
        }),
        (Some("Local"), Ty::Ref(true, inner)) => Some(local_param(inner, res, types, lcx)?),
        (Some("Commands"), Ty::Adt(..)) => Some(SystemParam::Commands),
        (Some("On"), Ty::Adt(_, args)) if args.len() == 1 => Some(SystemParam::On {
            ty: lcx.host_name(&args[0]),
            lifecycle: is_lifecycle(res, &args[0]),
        }),
        (Some("MessageWriter"), Ty::Adt(_, args)) => Some(SystemParam::MessageWriter {
            ty: args.first().map_or_else(String::new, |t| lcx.host_name(t)),
        }),
        _ => None,
    };
    Ok((param, repr))
}

/// `Local<T>`, `T` being `ty`: what the host keeps for the system
/// between calls, and the export writing its first value.
fn local_param(
    ty: &Ty,
    res: &Resolution,
    types: &TypeckResults,
    lcx: &LayoutCx,
) -> Result<SystemParam> {
    let mut heap = HeapShapes::new(res, types, lcx);
    if let Err(why) = heap.node(ty) {
        if let Some(refused) = heap.refused {
            return Err(format!("takes `Local<{}>`: {refused}", ty.display(res)));
        }
        return Err(format!(
            "takes `Local<{}>`: a `Local` holds numbers, `bool`, `char`, `Entity`, `String`, `Vec`, `Box`, `Option`, the collections (`HashMap`, `VecDeque`, `BTreeMap`, ..), `Cell`, `RefCell` and the mod's own structs and enums of them yet{why}",
            ty.display(res)
        ));
    }
    // (Bevy drops a `Local` with its system: the host calls the mod's
    // drop when the system goes, as for closures' captures.)
    let drop = heap
        .drops
        .then(|| crate::local_drop_name(&lcx.host_name(ty)));
    let shape = heap.finish(ty)?;
    let size = lcx.layout(ty)?.size;
    Ok(SystemParam::Local {
        size,
        heap: shape,
        default: crate::local_default_name(&lcx.host_name(ty)),
        drop,
    })
}

/// A closure observing an entity
/// (`commands.entity(e).observe(move |ev: On<E>, ..| ..)`) as the
/// observer the host calls ([`crate::instances::Callee::Observer`]): its
/// environment first ([`SystemParam::Captures`], the host's copy of the
/// closure value), then its parameters, each a system parameter written
/// with its type, `On<E>` first. Not an `observer`, the closure is one
/// `plugin` adds as a system ([`crate::instances::Callee::ClosureSystem`],
/// `app.add_systems(Update, move || ..)`): the same, without `On<E>`.
pub(crate) fn observer_candidate<'a>(
    id: u32,
    closure: &ast::Closure,
    observer: bool,
    types: &TypeckResults,
    layouts: &Layouts,
    lcx: &LayoutCx,
) -> Result<Candidate<'a>> {
    let res = lcx.res;
    let mut c = crate::instances::closure_candidate_with(id, &[], types, lcx, true)?;
    let env = Ty::Closure(id, Vec::new());
    let size = match lcx.class(&env)? {
        Class::Memory(layout) => layout.size,
        _ => 0,
    };
    let info = types.closures.get(&id).ok_or("has an untyped closure")?;
    let what = match observer {
        true => "a closure observing an entity",
        false => "a closure run as a system",
    };
    let mut heap = HeapShapes::new(res, types, lcx).sync();
    for capture in &info.captures {
        let ty = types.normalize(&capture.stored_ty());
        if let Err(why) = heap.node(&ty) {
            if let Some(refused) = heap.refused {
                return Err(format!(
                    "captures `{}`, a `{}`: {refused}",
                    capture.name(res),
                    ty.display(res)
                ));
            }
            return Err(format!(
                "captures `{}`, a `{}`: {what} captures numbers, `bool`, `char`, `Entity`, `String`, `Vec`, `Box`, `Option`, the collections (`HashMap`, `VecDeque`, `BTreeMap`, ..), `Cell`, `RefCell` and the mod's own structs and enums of them yet{why}",
                capture.name(res),
                ty.display(res)
            ));
        }
    }
    let drops = heap.drops;
    let heap = heap.finish(&env)?;
    let drop = drops.then(|| crate::capture_drop_name(id));
    let mut system = vec![SystemParam::Captures { size, heap, drop }];
    for (i, p) in closure.params.iter().enumerate() {
        let ast_ty = p.ty.as_ref().ok_or(match observer {
            true => "observes an entity with a closure whose parameters aren't all written with their types (`|ev: On<E>, q: Query<..>|`)",
            false => "is a closure whose parameters aren't all written with their types (`|q: Query<..>|`)",
        })?;
        let ty = &c.param_tys[i + 1];
        let gets = |name: &str| calls_get_in(&closure.body, name);
        let (param, repr) = system_param(ast_ty, &p.pat, ty, &gets, types, layouts, lcx)?;
        let param = param.ok_or_else(|| {
            format!(
                "is {what} taking `{}`, which isn't a system parameter",
                ty.display(res)
            )
        })?;
        system.push(param);
        c.params[i + 1].1 = repr;
    }
    let on = matches!(system.get(1), Some(SystemParam::On { .. }));
    if observer && !on {
        return Err("observes an entity with a closure that doesn't take `On<E>` first".to_owned());
    }
    if !observer && system.iter().any(|p| matches!(p, SystemParam::On { .. })) {
        return Err("takes `On<E>`, an observer's parameter, which no schedule gives".to_owned());
    }
    if c.ret != RetRepr::None {
        return Err(format!("is {what} returning something other than `()`"));
    }
    let names: Vec<String> = std::iter::once("_".to_owned())
        .chain(closure.params.iter().map(|p| pat_name(&p.pat)))
        .collect();
    if let Some(why) = crate::schedule::param_conflict(&system, &names) {
        return Err(why);
    }
    c.export_name = match observer {
        true => crate::instances::observer_name(id),
        false => crate::system_closure_name(id),
    };
    c.system = Some(system);
    Ok(c)
}

/// A parameter's name, for messages (`_` for any other pattern).
fn pat_name(p: &ast::Pat) -> String {
    match &p.kind {
        ast::PatKind::Ident { name, .. } => name.name.to_string(),
        _ => "_".to_owned(),
    }
}

/// The library's types kept by their fields, as the module's own are:
/// each holds only `Vec`s (and `HashMap`s, `Cell`s) of its parameters.
const KEPT_BY_FIELDS: [oxeon_types::LangItem; 11] = [
    oxeon_types::LangItem::Option,
    oxeon_types::LangItem::Result,
    oxeon_types::LangItem::HashSet,
    oxeon_types::LangItem::VecDeque,
    oxeon_types::LangItem::BinaryHeap,
    oxeon_types::LangItem::BTreeMap,
    oxeon_types::LangItem::BTreeSet,
    oxeon_types::LangItem::Cell,
    oxeon_types::LangItem::RefCell,
    oxeon_types::LangItem::Mutex,
    oxeon_types::LangItem::RwLock,
];

/// The [`HeapShape`](crate::HeapShape) of a closure observer's
/// captures, worked out type by type: what the host follows to copy
/// them whole between calls (each call's heap is freed after it).
/// Pointers are followed only in the types known to own what they point
/// to (`String`, `Vec`, `Box`, `HashMap`'s slots), through tuples, arrays,
/// the module's own structs and enums and the library's types made of
/// those ([`KEPT_BY_FIELDS`]: `Option`, `VecDeque`, `RefCell`, ..); any
/// other type of the library's or the game's must be plain data (`Copy`,
/// no references), as a pointer in it (an `Rc`'s) would dangle.
struct HeapShapes<'r, 'l> {
    res: &'r Resolution,
    types: &'r TypeckResults,
    lcx: &'l LayoutCx<'l>,
    /// Whether a type it holds has an `impl Drop` (of the module's: the
    /// library's own are `String`'s, `Vec`'s, which only free memory).
    drops: bool,
    nodes: Vec<Option<crate::HeapNode>>,
    /// Each type's node, `None` for plain data; apart inside a struct
    /// the mod vouches for ([`Self::vouched`]), where what isn't `Send`
    /// or `Sync` isn't refused for it.
    seen: HashMap<(Ty, bool, bool), Option<u32>>,
    /// How many `Arc`s the walk is inside: what they hold must be
    /// `Send + Sync` for the `Arc` to be `Send`.
    in_arc: u32,
    /// What the value must be, as Rust's Bevy asks: `Send + Sync` for a
    /// closure it runs (`true`), `Send` for a `Local<T>`.
    sync: bool,
    /// Why rustc refuses the value, when it does (a type that isn't
    /// `Send`, or `Sync` for a closure): the whole refusal.
    refused: Option<String>,
    /// How many structs the walk is inside that the mod says are `Send`
    /// (and `Sync`, for a closure) with an `unsafe impl`.
    vouched: u32,
}

impl<'r, 'l> HeapShapes<'r, 'l> {
    fn new(res: &'r Resolution, types: &'r TypeckResults, lcx: &'l LayoutCx<'l>) -> Self {
        HeapShapes {
            res,
            types,
            lcx,
            drops: false,
            nodes: Vec::new(),
            seen: HashMap::default(),
            sync: false,
            refused: None,
            vouched: 0,
            in_arc: 0,
        }
    }

    /// For a closure Bevy runs (a system or an observer): `Send + Sync`.
    fn sync(mut self) -> Self {
        self.sync = true;
        self
    }

    /// The closure value's shape, its node first (the root the host
    /// starts from); empty for plain data.
    fn finish(mut self, env: &Ty) -> Result<crate::HeapShape> {
        let Some(root) = self
            .node(env)
            .map_err(|why| format!("captures what it can't keep{why}"))?
        else {
            return Ok(crate::HeapShape::default());
        };
        // The root goes first: renumber by swapping it with node 0.
        let mut nodes: Vec<crate::HeapNode> = self
            .nodes
            .into_iter()
            .map(|n| n.expect("every node is filled in"))
            .collect();
        if root != 0 {
            let swap = |i: u32| match i {
                0 => root,
                i if i == root => 0,
                i => i,
            };
            nodes.swap(0, root as usize);
            for n in &mut nodes {
                match n {
                    crate::HeapNode::Fields(fs) => fs.iter_mut().for_each(|f| f.1 = swap(f.1)),
                    crate::HeapNode::Enum(vs) => {
                        vs.iter_mut().flatten().for_each(|f| f.1 = swap(f.1))
                    }
                    crate::HeapNode::Array { elem, .. } => *elem = swap(*elem),
                    crate::HeapNode::Vec { elem: Some(e), .. } => *e = swap(*e),
                    crate::HeapNode::Box { inner: Some(e), .. }
                    | crate::HeapNode::Arc { inner: Some(e), .. } => *e = swap(*e),
                    crate::HeapNode::Table { key, value } => {
                        for s in [key, value] {
                            if let Some(e) = &mut s.elem {
                                *e = swap(*e);
                            }
                        }
                    }
                    crate::HeapNode::Vec { .. }
                    | crate::HeapNode::Box { .. }
                    | crate::HeapNode::Arc { .. } => {}
                }
            }
        }
        Ok(crate::HeapShape { nodes })
    }

    /// The node of values of `ty`, `None` for plain data; `Err` (a
    /// sentence's end, saying why) for what can't be kept.
    fn node(&mut self, ty: &Ty) -> std::result::Result<Option<u32>, String> {
        let (res, lcx) = (self.res, self.lcx);
        let lang = |item| res.lang(item);
        // `std::rc::Weak`: `Rc`'s neighbour (`std::sync::Weak` is `Arc`'s).
        let is_rc_weak = |d: DefId| {
            res.def(d).name == "Weak"
                && lang(oxeon_types::LangItem::Rc).is_some_and(|rc| {
                    res.def(rc).parent.is_some() && res.def(rc).parent == res.def(d).parent
                })
        };
        // What isn't `Send` (or `Sync`, for a closure) is refused as
        // rustc does, unless inside a struct the mod vouches for; an `Rc`
        // there is refused all the same, for its sharing.
        if let Ty::Adt(d, _) = ty {
            let rc = Some(*d) == lang(oxeon_types::LangItem::Rc) || is_rc_weak(*d);
            let cell = self.sync
                && [oxeon_types::LangItem::Cell, oxeon_types::LangItem::RefCell]
                    .iter()
                    .any(|l| lang(*l) == Some(*d));
            if (rc || cell) && self.vouched == 0 {
                let (how, bound) = match self.sync {
                    _ if self.in_arc > 0 => (
                        if rc { "sent" } else { "shared" },
                        "an `Arc<T>` is `Send` only when `T` is `Send + Sync`",
                    ),
                    true if !rc => (
                        "shared",
                        "a closure Bevy runs as a system or observer must be `Send + Sync`",
                    ),
                    true => (
                        "sent",
                        "a closure Bevy runs as a system or observer must be `Send + Sync`",
                    ),
                    false => ("sent", "`Local<T>` needs `T: Send`"),
                };
                self.refused = Some(format!(
                    "`{}` cannot be {how} between threads safely (error[E0277] in rustc: {bound})",
                    ty.display(res)
                ));
                return Err(String::new());
            }
            if rc {
                return Err(format!(
                    " (an `{}` shares its value with its clones, which the host doesn't keep with it: each call would see a copy of its own)",
                    res.def(*d).name
                ));
            }
        }
        if let Some(n) = self.seen.get(&(ty.clone(), self.vouched > 0, self.sync)) {
            return Ok(*n);
        }
        let layout = |ty: &Ty| lcx.layout(ty).map_err(|e| format!(": it {e}"));
        let found =
            match ty {
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => None,
                Ty::Box(inner) => {
                    if matches!(inner.as_ref(), Ty::Dyn(..) | Ty::Str | Ty::Slice(_))
                        || lcx.layout(ty).is_ok_and(|l| l.size != 4)
                    {
                        return Err(format!(" (`{}` isn't sized)", inner.display(res)));
                    }
                    let l = layout(inner)?;
                    let me = self.reserve(ty);
                    let inner = self.node(inner)?;
                    self.fill(
                        ty,
                        me,
                        Some(crate::HeapNode::Box {
                            size: l.size,
                            align: l.align,
                            inner,
                        }),
                    )
                }
                Ty::Adt(d, _) if Some(*d) == lang(oxeon_types::LangItem::String) => {
                    let me = self.reserve(ty);
                    self.fill(
                        ty,
                        me,
                        Some(crate::HeapNode::Vec {
                            size: 1,
                            align: 1,
                            elem: None,
                        }),
                    )
                }
                Ty::Adt(d, args) if Some(*d) == lang(oxeon_types::LangItem::Vec) => {
                    let elem_ty = args.first().ok_or(": a `Vec` without its type")?;
                    let l = layout(elem_ty)?;
                    let me = self.reserve(ty);
                    let elem = self.node(elem_ty)?;
                    self.fill(
                        ty,
                        me,
                        Some(crate::HeapNode::Vec {
                            size: l.size,
                            align: l.align,
                            elem,
                        }),
                    )
                }
                Ty::Adt(d, args) if Some(*d) == lang(oxeon_types::LangItem::Arc) => {
                    let value = args.first().ok_or(": an `Arc` without its type")?;
                    if matches!(value, Ty::Dyn(..) | Ty::Str | Ty::Slice(_)) {
                        return Err(format!(" (`{}` isn't sized)", value.display(res)));
                    }
                    // Its block, the library's `ArcInner<T>` its one field
                    // points to: the counts at 0 and 4, as the host reads them.
                    let l = layout(ty)?;
                    let block = match &l.shape {
                        crate::layout::Shape::Struct(fs) if fs.len() == 1 && l.size == 4 => {
                            match &fs[0].ty {
                                Ty::Ref(_, b) => Some(b.as_ref().clone()),
                                _ => None,
                            }
                        }
                        _ => None,
                    }
                    .ok_or(": an `Arc` laid out as the host doesn't read it")?;
                    let bl = layout(&block)?;
                    let crate::layout::Shape::Struct(fields) = &bl.shape else {
                        return Err(": an `Arc` laid out as the host doesn't read it".to_owned());
                    };
                    let at = |name: &str| fields.iter().find(|f| f.name == name).map(|f| f.offset);
                    if at("strong") != Some(0) || at("weak") != Some(4) {
                        return Err(": an `Arc` laid out as the host doesn't read it".to_owned());
                    }
                    let me = self.reserve(ty);
                    // `Arc<T>` is `Send` (and `Sync`) only when `T` is both.
                    let sync = std::mem::replace(&mut self.sync, true);
                    self.in_arc += 1;
                    let inner = self.fields(fields);
                    self.in_arc -= 1;
                    self.sync = sync;
                    let inner = inner?;
                    let inner = (!inner.is_empty()).then(|| {
                        self.nodes.push(Some(crate::HeapNode::Fields(inner)));
                        self.nodes.len() as u32 - 1
                    });
                    self.fill(
                        ty,
                        me,
                        Some(crate::HeapNode::Arc {
                            size: bl.size,
                            align: bl.align,
                            inner,
                        }),
                    )
                }
                Ty::Adt(d, args) if Some(*d) == lang(oxeon_types::LangItem::HashMap) => {
                    let (Some(k), Some(v)) = (args.first(), args.get(1)) else {
                        return Err(": a `HashMap` without its types".to_owned());
                    };
                    // The host reads the map's fields where the library
                    // puts them ([`crate::HeapNode::Table`]).
                    let l = layout(ty)?;
                    let crate::layout::Shape::Struct(fields) = &l.shape else {
                        return Err(": a `HashMap` laid out as no struct".to_owned());
                    };
                    let at = |name: &str| fields.iter().find(|f| f.name == name).map(|f| f.offset);
                    if [
                        ("states", crate::HeapNode::TABLE_STATES),
                        ("keys", crate::HeapNode::TABLE_KEYS),
                        ("values", crate::HeapNode::TABLE_VALUES),
                        ("cap", crate::HeapNode::TABLE_CAP),
                    ]
                    .iter()
                    .any(|(name, offset)| at(name) != Some(*offset))
                    {
                        return Err(": a `HashMap` laid out as the host doesn't read it".to_owned());
                    }
                    let (kl, vl) = (layout(k)?, layout(v)?);
                    let me = self.reserve(ty);
                    let key = self.node(k)?;
                    let value = self.node(v)?;
                    self.fill(
                        ty,
                        me,
                        Some(crate::HeapNode::Table {
                            key: crate::Slots {
                                size: kl.size,
                                align: kl.align,
                                elem: key,
                            },
                            value: crate::Slots {
                                size: vl.size,
                                align: vl.align,
                                elem: value,
                            },
                        }),
                    )
                }
                Ty::Adt(d, _)
                    if !(lcx.names.is_own(*d, res)
                        || KEPT_BY_FIELDS.iter().any(|l| lang(*l) == Some(*d))) =>
                {
                    if !(res.copy_types.contains(d) && self.plain(ty) || self.atomic(*d)) {
                        return Err(if Some(*d) == lang(oxeon_types::LangItem::SyncWeak) {
                            " (a `std::sync::Weak` isn't kept between calls yet)".to_owned()
                        } else {
                            String::new()
                        });
                    }
                    None
                }
                Ty::Adt(..) | Ty::Tuple(_) | Ty::Array(..) | Ty::Closure(..) => {
                    if let Ty::Adt(d, _) = ty
                        && lcx.names.is_own(*d, res)
                        && let Some(drop) = res.lang(oxeon_types::LangItem::Drop)
                        && self.types.trait_impls.iter().any(|i| {
                            i.trait_ == drop && matches!(&i.self_ty, Ty::Adt(s, _) if s == d)
                        })
                    {
                        self.drops = true;
                    }
                    let l = layout(ty)?;
                    let me = self.reserve(ty);
                    let vouched = self.vouched(ty);
                    self.vouched += u32::from(vouched);
                    // `Mutex<T>` is `Sync` for any `T: Send`.
                    let sync = self.sync;
                    if let Ty::Adt(d, _) = ty
                        && Some(*d) == lang(oxeon_types::LangItem::Mutex)
                    {
                        self.sync = false;
                    }
                    let node = (|| -> std::result::Result<_, String> {
                        Ok(match &l.shape {
                            crate::layout::Shape::Struct(fields) => {
                                let fields = self.fields(fields)?;
                                (!fields.is_empty()).then_some(crate::HeapNode::Fields(fields))
                            }
                            crate::layout::Shape::Enum(variants) => {
                                let mut vs = Vec::new();
                                for (_, fields) in variants {
                                    vs.push(self.fields(fields)?);
                                }
                                vs.iter()
                                    .any(|v| !v.is_empty())
                                    .then_some(crate::HeapNode::Enum(vs))
                            }
                            crate::layout::Shape::Array { elem, stride, len } => {
                                let len = u32::try_from(*len).map_err(|_| ": an array too long")?;
                                self.node(elem)?.map(|elem| crate::HeapNode::Array {
                                    stride: *stride,
                                    len,
                                    elem,
                                })
                            }
                            crate::layout::Shape::Scalar => None,
                        })
                    })();
                    self.vouched -= u32::from(vouched);
                    self.sync = sync;
                    self.fill(ty, me, node?)
                }
                _ => return Err(String::new()),
            };
        Ok(found)
    }

    fn fields(
        &mut self,
        fields: &[crate::layout::FieldSlot],
    ) -> std::result::Result<Vec<(u32, u32)>, String> {
        let mut out = Vec::new();
        for f in fields {
            if let Some(n) = self.node(&f.ty)? {
                out.push((f.offset, n));
            }
        }
        Ok(out)
    }

    /// A node for `ty`, filled in by [`Self::fill`] once its parts are
    /// known (a type may hold itself, through a `Box` or a `Vec`).
    fn reserve(&mut self, ty: &Ty) -> u32 {
        self.nodes.push(None);
        let me = self.nodes.len() as u32 - 1;
        self.seen
            .insert((ty.clone(), self.vouched > 0, self.sync), Some(me));
        me
    }

    /// Whether the mod says its struct `ty` is `Send` (and `Sync`, for a
    /// closure) with an `unsafe impl`, as rustc then takes it to be
    /// whatever it holds. Only impls without parameters, for exactly
    /// `ty`: `unsafe impl Send for W<i32>` says nothing of `W<Cell<u8>>`,
    /// and a generic one's bounds (`unsafe impl<T: Send> Send for W<T>`)
    /// aren't weighed here.
    fn vouched(&self, ty: &Ty) -> bool {
        let Ty::Adt(d, _) = ty else {
            return false;
        };
        let (d, res) = (*d, self.res);
        if !self.lcx.names.is_own(d, res) {
            return false;
        }
        let says = |item| {
            res.lang(item).is_some_and(|tr| {
                self.types.trait_impls.iter().any(|i| {
                    i.trait_ == tr && !i.negative && i.generics.is_empty() && i.self_ty == *ty
                })
            })
        };
        says(oxeon_types::LangItem::Send) && (!self.sync || says(oxeon_types::LangItem::Sync))
    }

    /// Fills in `me` (reserved for `ty`); plain data needs none, so then
    /// `ty` has no node. (A node only the plain type used stays a
    /// placeholder for a plain value: harmless, as nothing names it.)
    fn fill(&mut self, ty: &Ty, me: u32, node: Option<crate::HeapNode>) -> Option<u32> {
        match node {
            Some(node) => {
                self.nodes[me as usize] = Some(node);
                Some(me)
            }
            None => {
                self.nodes[me as usize] = Some(crate::HeapNode::Fields(Vec::new()));
                self.seen
                    .insert((ty.clone(), self.vouched > 0, self.sync), None);
                None
            }
        }
    }

    /// Whether `d` is one of the library's atomics (`AtomicU32`, ..):
    /// plain data, though not `Copy`, and `Send + Sync`.
    fn atomic(&self, d: DefId) -> bool {
        // (Defined in the library's `sync_atomic`, `std/atomic.gen.ox`.)
        let (res, def) = (self.res, self.res.def(d));
        def.name.starts_with("Atomic")
            && !self.lcx.names.is_own(d, res)
            && def.parent.is_some_and(|p| res.def(p).name == "sync_atomic")
    }

    /// Whether values of `ty` are plain data: `Copy`, holding no
    /// reference or pointer into the mod's memory.
    fn plain(&self, ty: &Ty) -> bool {
        let (res, lcx) = (self.res, self.lcx);
        match ty {
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Unit | Ty::Never => true,
            Ty::Tuple(ts) => ts.iter().all(|t| self.plain(t)),
            Ty::Array(t, _) => self.plain(t),
            Ty::Adt(d, _) if res.copy_types.contains(d) => match lcx.layout(ty) {
                Ok(layout) => match &layout.shape {
                    crate::layout::Shape::Struct(fields) => {
                        fields.iter().all(|f| self.plain(&f.ty))
                    }
                    crate::layout::Shape::Enum(variants) => variants
                        .iter()
                        .all(|(_, fields)| fields.iter().all(|f| self.plain(&f.ty))),
                    crate::layout::Shape::Array { elem, .. } => self.plain(elem),
                    crate::layout::Shape::Scalar => false,
                },
                Err(_) => false,
            },
            _ => false,
        }
    }
}

/// A function's own generic type parameters.
pub(crate) fn generic_params(res: &Resolution, f: &ast::FnItem) -> Vec<DefId> {
    f.sig
        .generics
        .params
        .iter()
        .filter_map(|p| match p {
            ast::GenericParam::Type { name, .. } => def_named(res, name),
            _ => None,
        })
        .collect()
}

pub(crate) fn param_repr(lcx: &LayoutCx, ty: &Ty) -> Result<ParamRepr> {
    if let Some(q) = lent_query(lcx, ty) {
        return Ok(ParamRepr::Query(q?));
    }
    match lcx.class(ty)? {
        Class::None => Ok(ParamRepr::None),
        Class::Scalar(s) => Ok(ParamRepr::Value(s)),
        Class::Memory(_) => Ok(ParamRepr::Memory),
    }
}

/// Whether a value of `ty` holds a lent query (`&Query`/`&mut Query`, or
/// a query a `move` closure holds, laid out as one): is one, or has one in a field, variant or element (not behind another
/// reference or a box). A function returning one isn't compiled yet:
/// a lent query is its rows and count in locals, and nothing writes them
/// to the caller's memory.
pub(crate) fn holds_lent_query(lcx: &LayoutCx, ty: &Ty) -> Result<bool> {
    match ty {
        Ty::Ref(_, inner) => return Ok(matches!(**inner, Ty::Query(..))),
        // A query a `move` closure holds: as a `&Query`.
        Ty::Query(..) => return Ok(true),
        Ty::Box(_) | Ty::FnPtr(..) | Ty::FnDef(..) => return Ok(false),
        Ty::Tuple(_) | Ty::Adt(..) | Ty::Array(..) | Ty::Closure(..) | Ty::Range(_) => {}
        _ => return Ok(false),
    }
    let layout = lcx.layout(ty)?;
    let any = |fields: &[crate::layout::FieldSlot]| -> Result<bool> {
        for f in fields {
            if holds_lent_query(lcx, &f.ty)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    match &layout.shape {
        crate::layout::Shape::Scalar => Ok(false),
        crate::layout::Shape::Struct(fields) => any(fields),
        crate::layout::Shape::Enum(variants) => {
            for (_, fields) in variants {
                if any(fields)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        crate::layout::Shape::Array { elem, .. } => holds_lent_query(lcx, elem),
    }
}

/// A `&Query`/`&mut Query` a function is lent (`fn helper(q: &Query<..>)`):
/// passed as the system's query is, its rows pointer and count, so the
/// helper reads the system's rows. Its rows are laid out from its type
/// alone, with an `Entity` column after the items when they don't name
/// one (for `get`), so they're the same whichever system lends it: a
/// system lending a query gives it that column too (`system_param`), and
/// code generation checks the two agree where the query is lent.
pub(crate) fn lent_query(lcx: &LayoutCx, ty: &Ty) -> Option<Result<QueryLocal>> {
    let Ty::Ref(_, inner) = ty else {
        return None;
    };
    let Ty::Query(items, _) = &**inner else {
        return None;
    };
    let res = lcx.res;
    let mut items = items.clone();
    if !items.iter().any(|(_, t)| oxeon_types::is_entity(t, res))
        && let Some(entity) = res.lang(oxeon_types::LangItem::Entity)
    {
        items.push((false, Ty::Adt(entity, Vec::new())));
    }
    let mut q = QueryLocal {
        items: Vec::new(),
        offsets: Vec::new(),
        row_size: 0,
    };
    let mut row_align = 1;
    for (mutable, item) in &items {
        // A component or `Entity`, as in a system's query (not yet
        // `Option<&T>`, which no system's query compiles with either).
        let Ty::Adt(d, args) = item else {
            return Some(Err(format!(
                "queries `{}`, which code generation can't handle yet",
                item.display(res)
            )));
        };
        if !args.is_empty() {
            return Some(Err(format!(
                "queries `{}`, which code generation can't handle yet",
                item.display(res)
            )));
        }
        let layout = match lcx.layout(item) {
            Ok(l) => l,
            Err(e) => return Some(Err(e)),
        };
        let offset = align_to(q.row_size, layout.align);
        q.items.push((*mutable, *d));
        q.offsets.push(offset);
        q.row_size = offset + layout.size;
        row_align = row_align.max(layout.align);
    }
    q.row_size = align_to(q.row_size, row_align);
    Some(Ok(q))
}

/// Whether a query whose rows are laid out as `source` can be read as
/// `lent`: the same items, at the same offsets, in rows of the same size.
/// Anything else would read the wrong columns, or past a row.
pub(crate) fn same_rows(source: &QueryLocal, lent: &QueryLocal) -> bool {
    let items = |q: &QueryLocal| q.items.iter().map(|(_, d)| *d).collect::<Vec<_>>();
    source.row_size == lent.row_size
        && source.offsets == lent.offsets
        && items(source) == items(lent)
}

/// Whether `ty` is one of Bevy's lifecycle events (`Add<B>`, ..), the
/// library's: not a type of the mod's or the game's of the same name.
fn is_lifecycle(res: &Resolution, ty: &Ty) -> bool {
    use oxeon_types::LangItem as L;
    let Ty::Adt(def, _) = ty else {
        return false;
    };
    [
        L::LifecycleAdd,
        L::LifecycleInsert,
        L::LifecycleDiscard,
        L::LifecycleRemove,
        L::LifecycleDespawn,
    ]
    .into_iter()
    .any(|l| res.lang(l) == Some(*def))
}

/// Whether `body` calls `get` or `get_mut` on the variable `name` (a query
/// parameter: `q.get(entity)`), or lends it (`&q`, `&mut q`, other than
/// as what a `for` loop iterates). Shadowing can make it say yes for
/// another `q`, which only costs the rows a column.
fn calls_get(body: &ast::Block, name: &str) -> bool {
    calls_get_with(name, |f| oxeon_syntax::visit::Visitor::visit_block(f, body))
}

/// [`calls_get`], in a closure's body.
fn calls_get_in(body: &ast::Expr, name: &str) -> bool {
    calls_get_with(name, |f| oxeon_syntax::visit::Visitor::visit_expr(f, body))
}

fn calls_get_with(name: &str, visit: impl FnOnce(&mut GetFinder)) -> bool {
    let mut finder = GetFinder(name, false);
    visit(&mut finder);
    finder.1
}

/// Finds `name.get(..)`, `name.get_mut(..)`, and `&name`/`&mut name`
/// other than as a `for` loop's.
struct GetFinder<'n>(&'n str, bool);

impl GetFinder<'_> {
    fn names(&self, e: &ast::Expr) -> bool {
        matches!(&unparen(e).kind, ast::ExprKind::Path(p)
            if p.segments.len() == 1 && p.segments[0].ident.name == self.0)
    }
}

/// Whether `e` names the variable `name` anywhere.
fn mentions(e: &ast::Expr, name: &str) -> bool {
    struct Mentions<'n>(&'n str, bool);
    impl oxeon_syntax::visit::Visitor for Mentions<'_> {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ast::ExprKind::Path(p) = &e.kind
                && p.segments.len() == 1
                && p.segments[0].ident.name == self.0
            {
                self.1 = true;
            }
            oxeon_syntax::visit::walk_expr(self, e);
        }
    }
    let mut m = Mentions(name, false);
    oxeon_syntax::visit::Visitor::visit_expr(&mut m, e);
    m.1
}

fn unparen(e: &ast::Expr) -> &ast::Expr {
    match &e.kind {
        ast::ExprKind::Paren(inner) => unparen(inner),
        _ => e,
    }
}

impl oxeon_syntax::visit::Visitor for GetFinder<'_> {
    fn visit_expr(&mut self, e: &ast::Expr) {
        match &e.kind {
            ast::ExprKind::MethodCall {
                receiver, method, ..
            } if matches!(method.name.as_str(), "get" | "get_mut") && self.names(receiver) => {
                self.1 = true;
            }
            ast::ExprKind::Ref { expr, .. } if self.names(expr) => self.1 = true,
            // A closure naming it may capture it: lent, as `&q`.
            ast::ExprKind::Closure(c) if mentions(&c.body, self.0) => self.1 = true,
            // `for x in &q`: the loop's own borrow, not a lend.
            ast::ExprKind::For {
                pat, iter, body, ..
            } if matches!(&unparen(iter).kind, ast::ExprKind::Ref { expr, .. } if self.names(expr)) =>
            {
                self.visit_pat(pat);
                self.visit_block(body);
                return;
            }
            _ => {}
        }
        oxeon_syntax::visit::walk_expr(self, e);
    }
}
