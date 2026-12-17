//! Checking the library on demand: only what a program uses, and what code generation calls.

use super::*;

/// What checked code uses: definitions it names or calls, and the types of
/// its values (their owners: structs, enums, traits and primitives).
#[derive(Default)]
pub(super) struct Uses {
    pub(super) defs: Vec<DefId>,
    pub(super) owners: Vec<DefId>,
}

/// A prelude function, checked if the program uses it.
pub(super) struct Pending<'f> {
    f: &'f ast::FnItem,
    ctx: Ctx,
    /// The type its `impl` is for (a struct, enum or primitive).
    owner: Option<DefId>,
    /// It's in an `impl Trait for Type`.
    in_trait_impl: bool,
}

/// The prelude's functions (from `own_len` on), and their consts, which
/// are checked anyway.
pub(super) fn collect_pending<'f>(
    items: &'f [ast::Item],
    tables: &Tables,
    own_len: u32,
    out: &mut Vec<Pending<'f>>,
) {
    let no_ctx = || Ctx {
        self_ty: Ty::Unknown,
        generics: Vec::new(),
    };
    for item in items {
        if item.span.end <= own_len {
            continue;
        }
        match &item.kind {
            ast::ItemKind::Fn(f) if f.body.is_some() => out.push(Pending {
                f,
                ctx: no_ctx(),
                owner: None,
                in_trait_impl: false,
            }),
            ast::ItemKind::Impl(i) => {
                let self_ty = impl_self(tables, i);
                // (`impl Concat for &str` belongs with `str`.)
                let owner = match &self_ty {
                    // (`impl<T: Clone> Clone for Box<T>` belongs with `Box`.)
                    Ty::Box(_) => tables.res.lang(LangItem::Box),
                    t => match t.strip_refs() {
                        Ty::Adt(d, _) => Some(*d),
                        t => tables.primitive(t),
                    },
                };
                let ctx = Ctx {
                    self_ty,
                    generics: tables.generics(&i.generics),
                };
                for a in &i.items {
                    if let ast::AssocItemKind::Fn(f) = &a.kind
                        && f.body.is_some()
                    {
                        out.push(Pending {
                            f,
                            ctx: ctx.clone(),
                            owner,
                            in_trait_impl: i.trait_ref.is_some(),
                        });
                    }
                }
            }
            ast::ItemKind::Trait(t) => {
                let ctx = Ctx {
                    self_ty: tables.named(&t.name).map_or(Ty::Unknown, Ty::Param),
                    generics: tables.generics(&t.generics),
                };
                for a in &t.items {
                    if let ast::AssocItemKind::Fn(f) = &a.kind
                        && f.body.is_some()
                    {
                        out.push(Pending {
                            f,
                            ctx: ctx.clone(),
                            owner: None,
                            in_trait_impl: false,
                        });
                    }
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_pending(items, tables, own_len, out);
                }
            }
            _ => {}
        }
    }
}

/// Checks the prelude functions the program uses, until nothing new is
/// used: a function or method it names or calls; every method of a
/// prelude struct or enum one of its values has (code generation calls
/// some without them being named: `next` in a `for` loop, `as_str` for a
/// `&String` passed as `&str`); and every impl's method of a trait method
/// it calls (`S::sum`, through a bound, is an impl's `sum`). Primitive
/// types' methods are checked one by one, as they're named, except
/// `str`'s.
/// Prelude methods code generation calls on the types a program has,
/// without the program naming them: `next` for `for` loops, `as_str` for a
/// `&String` passed as `&str`, `push_str`, `__push_host_text`,
/// `__push_formatted`, `__push_debug` and `__print_part` for `format!` and `print!`, comparisons,
/// clones, hashes, a `Formatter`'s for `impl Display`, a `HashMap`'s
/// `index` for `map[&key]`, and `str`'s `__slice_fail` for `&s[a..b]`.
pub(super) const CALLED_BY_CODEGEN: &[&str] = &[
    "next",
    "index",
    "as_str",
    "from_host_text",
    "push_str",
    "__push_host_text",
    "__push_formatted",
    "__push_debug",
    "__print_part",
    "clone",
    "to_vec",
    "elements_eq",
    "elements_cmp",
    "eq_str",
    "__slice_fail",
    "cmp_str",
    "hash_elements",
    "new",
    "with_spec",
    "write_str",
    "into_text",
    "fmt",
    // `==` and `<` on a type with its own `PartialEq`/`PartialOrd`/`Ord`
    // (`Reverse`).
    "eq",
    "partial_cmp",
    "cmp",
    // `*x` and methods through `Deref` (`String` to `str`).
    "deref",
    "deref_mut",
    // A value going out of scope (`RefMut` giving its borrow back).
    "drop",
    // `vec![value; n]` of a type that isn't `Copy`, and of one that is.
    "__from_elem",
    // A box in a type that's hashed, or printed with `{:#?}`.
    "__hash_boxed",
    "__indented",
    "__from_copy",
    "__from_moved",
    // `#[derive(Default)]`'s field defaults, on a type of the game's
    // (`Sprite`'s `Color`).
    "default",
];

/// A library function checked on its own, once ([`check_library_bodies`]):
/// what it adds to a program's results, and what it uses (for the
/// functions checked after it).
pub(super) struct CheckedBody {
    results: TypeckResults,
    defs: Vec<DefId>,
    owners: Vec<DefId>,
}

/// The library's function bodies checked so far, by function.
pub(super) type CheckedBodies = HashMap<DefId, std::sync::Arc<CheckedBody>>;

/// Checks one of the library's functions with the library's own `tables`
/// (never a program's: a library function only names the library's items,
/// and what's kept is reused by every program after).
fn check_library_body(
    p: &Pending,
    body: &ast::Block,
    tables: &Tables,
    refs: &[(u32, DefId)],
) -> CheckedBody {
    let mut allowed: HashSet<DefId> = p.ctx.generics.iter().copied().collect();
    allowed.extend(tables.generics(&p.f.sig.generics));
    let mut cx = FnCx::new(tables, p.ctx.self_ty.clone(), allowed);
    cx.check_fn(p.f, body);
    let used = cx.uses();
    let mut results = TypeckResults::default();
    cx.finish(Code::Block(body), &mut results);
    let mut defs = used.defs;
    defs.extend(body_refs(refs, body.span));
    CheckedBody {
        results,
        defs,
        owners: used.owners,
    }
}

/// What the resolver found a body names: `refs` sorted by where they start.
fn body_refs(refs: &[(u32, DefId)], span: Span) -> impl Iterator<Item = DefId> + '_ {
    let from = refs.partition_point(|r| r.0 < span.start);
    refs[from..]
        .iter()
        .take_while(move |r| r.0 < span.end)
        .map(|r| r.1)
}

/// Adds what one function's check found to a program's results.
fn merge(out: &mut TypeckResults, part: &TypeckResults) {
    out.expr_types
        .extend(part.expr_types.iter().map(|(k, v)| (*k, v.clone())));
    out.binding_types
        .extend(part.binding_types.iter().map(|(k, v)| (*k, v.clone())));
    out.member_refs.extend(part.member_refs.iter().copied());
    out.call_type_args
        .extend(part.call_type_args.iter().map(|(k, v)| (*k, v.clone())));
    out.closures
        .extend(part.closures.iter().map(|(k, v)| (*k, v.clone())));
    out.dyn_coercions
        .extend(part.dyn_coercions.iter().map(|(k, v)| (*k, v.clone())));
    out.deref_coercions
        .extend(part.deref_coercions.iter().map(|(k, v)| (*k, *v)));
    out.operator_methods
        .extend(part.operator_methods.iter().map(|(k, v)| (*k, *v)));
    out.overloaded_derefs
        .extend(part.overloaded_derefs.iter().map(|(k, v)| (*k, v.clone())));
    out.callee_derefs
        .extend(part.callee_derefs.iter().map(|(k, v)| (*k, v.clone())));
    out.io_writes
        .extend(part.io_writes.iter().map(|(k, v)| (*k, v.clone())));
    out.clones.extend(part.clones.iter().copied());
    out.display_strings
        .extend(part.display_strings.iter().copied());
    out.builtin_cmps
        .extend(part.builtin_cmps.iter().map(|(k, v)| (*k, *v)));
    out.builtin_ops
        .extend(part.builtin_ops.iter().map(|(k, v)| (*k, *v)));
    out.call_overrides
        .extend(part.call_overrides.iter().map(|(k, v)| (*k, *v)));
    out.for_iter_methods
        .extend(part.for_iter_methods.iter().map(|(k, v)| (*k, v.clone())));
    out.into_calls
        .extend(part.into_calls.iter().map(|(k, v)| (*k, v.clone())));
    out.generic_into
        .extend(part.generic_into.iter().map(|(k, v)| (*k, v.clone())));
    out.try_conversions
        .extend(part.try_conversions.iter().map(|(k, v)| (*k, v.clone())));
    out.array_methods.extend(part.array_methods.iter().copied());
    out.unsized_receivers
        .extend(part.unsized_receivers.iter().copied());
    out.array_fns
        .extend(part.array_fns.iter().map(|(k, v)| (*k, *v)));
    out.dyn_fn_calls.extend(part.dyn_fn_calls.iter().copied());
    out.static_types
        .extend(part.static_types.iter().map(|(k, v)| (*k, v.clone())));
    out.statics_changing
        .extend(part.statics_changing.iter().copied());
    out.array_into_vec
        .extend(part.array_into_vec.iter().copied());
    out.string_derefs.extend(part.string_derefs.iter().copied());
    out.deref_target_coercions.extend(
        part.deref_target_coercions
            .iter()
            .map(|(k, v)| (*k, v.clone())),
    );
    out.fn_pointers.extend(part.fn_pointers.iter().copied());
    out.string_methods
        .extend(part.string_methods.iter().copied());
    out.slice_coercions
        .extend(part.slice_coercions.iter().map(|(k, v)| (*k, *v)));
    out.fn_returns
        .extend(part.fn_returns.iter().map(|(k, v)| (*k, v.clone())));
    out.diagnostics.extend(part.diagnostics.iter().cloned());
}

pub(super) fn check_used_prelude(
    file: &ast::SourceFile,
    tables: &Tables,
    out: &mut TypeckResults,
    own_len: u32,
    uses: Uses,
    library: Option<&CheckedLibrary>,
) {
    // The library's own tables, for its functions not checked yet.
    let library_tables = std::cell::OnceCell::new();
    let mut pending = Vec::new();
    collect_pending(&file.items, tables, own_len, &mut pending);
    let res = tables.res;
    let mut by_def: HashMap<DefId, usize> = HashMap::default();
    let mut by_owner: HashMap<DefId, Vec<usize>> = HashMap::default();
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::default();
    for (i, p) in pending.iter().enumerate() {
        if let Some(d) = tables.named(&p.f.sig.name) {
            by_def.insert(d, i);
        }
        if let Some(o) = p.owner {
            by_owner.entry(o).or_default().push(i);
        }
        by_name
            .entry(p.f.sig.name.name.as_str())
            .or_default()
            .push(i);
    }
    let mut queue: Vec<usize> = Vec::new();
    // Comparisons with `Ordering`, which code generation calls for `cmp`,
    // `partial_cmp` and impls of `PartialOrd`, even in generic code.
    for item in [
        LangItem::OrderingFromSign,
        LangItem::PartialOrderingFromSign,
        LangItem::SignOfOrdering,
        LangItem::SignOfPartialOrdering,
        LangItem::PartialOrderingHolds,
        LangItem::HashMix,
        LangItem::HashStr,
        // What a value going out of scope calls, and a dropped box.
        LangItem::DropInPlace,
        LangItem::BoxFree,
        LangItem::DynBoxDrop,
        LangItem::DynDropInPlace,
        LangItem::DynSizeOf,
        LangItem::DynAlignOf,
        // What a mod's system's `Local<T>` starts from.
        LangItem::LocalDefault,
        // What the host puts things in a module's memory with, under the
        // free-list allocator.
        LangItem::HostAlloc,
        // What a `main` returning an `ExitCode` ends with.
        LangItem::ExitCodeReport,
    ] {
        if let Some(def) = res.lang(item) {
            queue.extend(by_def.get(&def).copied());
        }
    }
    // What calls a `fn` pointer or a boxed `dyn Fn` as a `dyn Fn*`.
    for arity in 0..=3 {
        for once in [false, true] {
            if let Some(def) = res.lang(LangItem::DynCall { once, arity }) {
                queue.extend(by_def.get(&def).copied());
            }
        }
    }
    // The resolver's references, by where they start: what each body names.
    let mut refs: Vec<(u32, DefId)> = res
        .references
        .iter()
        .map(|r| (r.span.start, r.def))
        .collect();
    refs.sort_unstable_by_key(|r| r.0);
    let mut done = vec![false; pending.len()];
    let mut seen_defs: HashSet<DefId> = HashSet::default();
    let mut seen_owners: HashSet<DefId> = HashSet::default();
    // Trait methods the program calls, whose impls are checked for each
    // type it has.
    let mut called: HashSet<&str> = HashSet::default();
    let mut defs = uses.defs;
    let mut owners = uses.owners;
    // Each enum's variants, when a derived impl's fields are looked at.
    let variants: std::cell::OnceCell<HashMap<DefId, Vec<DefId>>> = std::cell::OnceCell::new();
    loop {
        for d in defs.drain(..) {
            if !seen_defs.insert(d) {
                continue;
            }
            if let Some(&i) = by_def.get(&d) {
                queue.push(i);
            }
            let def = res.def(d);
            // `rand::random_range(..)` becomes a call of `rand::sample_between`.
            if res.lang(LangItem::RandomRange) == Some(d)
                && let Some(sample) = res.lang(LangItem::SampleBetween)
                && let Some(&i) = by_def.get(&sample)
            {
                queue.push(i);
            }
            match def.kind {
                DefKind::Struct | DefKind::Enum => owners.push(d),
                DefKind::Variant => owners.extend(def.parent),
                // A trait's method: its default, and the impls' for the
                // types the program has (and those it gets later).
                DefKind::Method
                    if def
                        .parent
                        .is_some_and(|p| res.def(p).kind == DefKind::Trait) =>
                {
                    called.insert(def.name.as_str());
                    queue.extend(
                        by_name
                            .get(def.name.as_str())
                            .into_iter()
                            .flatten()
                            .copied()
                            .filter(|&i| {
                                pending[i].owner.is_some_and(|o| seen_owners.contains(&o))
                                    // A blanket impl's (`impl<T> Any for T`),
                                    // for whatever type.
                                    || pending[i].in_trait_impl && pending[i].owner.is_none()
                                    || tables.named(&pending[i].f.sig.name) == Some(d)
                            }),
                    );
                }
                _ => {}
            }
        }
        let mut field_owners = Vec::new();
        for o in owners.drain(..) {
            if !seen_owners.insert(o) {
                continue;
            }
            // Derived impls (`#[derive(Default, Clone, ..)]`) call methods
            // of their fields' types without naming them: a game's `Sprite`
            // its `Color`'s `default`.
            let derives = [
                &res.default_types,
                &res.clone_types,
                &res.eq_types,
                &res.ord_types,
                &res.hash_types,
                &res.debug_types,
            ];
            if derives.iter().any(|set| set.contains(&o)) {
                let variants = variants.get_or_init(|| {
                    let mut map: HashMap<DefId, Vec<DefId>> = HashMap::default();
                    for (i, d) in res.defs.iter().enumerate() {
                        if d.kind == DefKind::Variant
                            && let Some(p) = d.parent
                        {
                            map.entry(p).or_default().push(DefId(i as u32));
                        }
                    }
                    map
                });
                let holders = match res.def(o).kind {
                    DefKind::Enum => variants.get(&o).cloned().unwrap_or_default(),
                    _ => vec![o],
                };
                for h in holders {
                    for t in tables.struct_fields(h, &[]).unwrap_or_default() {
                        type_owners(&t, tables, &mut field_owners);
                    }
                }
            }
            // The type's methods code generation calls without the program
            // naming them, and its impls of trait methods the program calls.
            queue.extend(
                by_owner
                    .get(&o)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&i| {
                        let name = pending[i].f.sig.name.name.as_str();
                        CALLED_BY_CODEGEN.contains(&name)
                            || (pending[i].in_trait_impl && called.contains(name))
                            // A 128-bit integer's operators (`a + b` is
                            // `a.__u128_add(b)`).
                            || name.starts_with("__u128_")
                            || name.starts_with("__i128_")
                            // A float's `%` (`a.__f64_rem(b)`).
                            || matches!(name, "__f64_rem" | "__f32_rem")
                    }),
            );
        }
        owners.extend(field_owners);
        let Some(i) = queue.pop() else {
            if owners.is_empty() {
                break;
            }
            continue;
        };
        if std::mem::replace(&mut done[i], true) {
            continue;
        }
        let p = &pending[i];
        let Some(body) = &p.f.body else { continue };
        let def = tables.named(&p.f.sig.name);
        if let Some(d) = def {
            out.checked_fns.insert(d);
        }
        // The library's, each checked once.
        if let (Some(d), Some(lib)) = (def, library)
            && (d.0 as usize) < lib.res.defs.len()
        {
            let cached = lib
                .bodies
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&d)
                .cloned();
            let checked = cached.unwrap_or_else(|| {
                let tables = library_tables.get_or_init(|| lib.tables());
                let checked = std::sync::Arc::new(check_library_body(p, body, tables, &lib.refs));
                lib.bodies
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(d, checked.clone());
                checked
            });
            merge(out, &checked.results);
            defs.extend(checked.defs.iter().copied());
            owners.extend(checked.owners.iter().copied());
            continue;
        }
        let mut allowed: HashSet<DefId> = p.ctx.generics.iter().copied().collect();
        allowed.extend(tables.generics(&p.f.sig.generics));
        let mut cx = FnCx::new(tables, p.ctx.self_ty.clone(), allowed);
        cx.check_fn(p.f, body);
        let used = cx.uses();
        defs.extend(used.defs);
        owners.extend(used.owners);
        cx.finish(Code::Block(body), out);
        // What its body names.
        defs.extend(body_refs(&refs, body.span));
    }
}

/// The structs, enums and primitives a field's type `t` is made of (`Option`
/// and `Color` for `Option<Color>`).
fn type_owners(t: &Ty, tables: &Tables, out: &mut Vec<DefId>) {
    match t {
        Ty::Adt(d, args) => {
            out.push(*d);
            for a in args {
                type_owners(a, tables, out);
            }
        }
        Ty::Box(t) => {
            out.extend(tables.res.lang(LangItem::Box));
            type_owners(t, tables, out);
        }
        Ty::Tuple(ts) => ts.iter().for_each(|t| type_owners(t, tables, out)),
        Ty::Ref(_, t) | Ty::Array(t, _) | Ty::Slice(t) => type_owners(t, tables, out),
        Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str => {
            out.extend(tables.primitive(t))
        }
        _ => {}
    }
}
