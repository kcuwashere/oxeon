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
                let owner = match self_ty.strip_refs() {
                    Ty::Adt(d, _) => Some(*d),
                    t => tables.primitive(t),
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
/// `&String` passed as `&str`, `from_host_text` for `format!`, comparisons,
/// clones, hashes, a `Formatter`'s for `impl Display`, and a `HashMap`'s
/// `index` for `map[&key]`.
pub(super) const CALLED_BY_CODEGEN: &[&str] = &[
    "next",
    "index",
    "as_str",
    "from_host_text",
    "clone",
    "to_vec",
    "elements_eq",
    "elements_cmp",
    "eq_str",
    "cmp_str",
    "hash_elements",
    "new",
    "with_spec",
    "write_str",
    "into_text",
    "fmt",
];

pub(super) fn check_used_prelude(
    file: &ast::SourceFile,
    tables: &Tables,
    out: &mut TypeckResults,
    own_len: u32,
    uses: Uses,
) {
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
        // What a value going out of scope calls.
        LangItem::DropInPlace,
    ] {
        if let Some(def) = res.lang(item) {
            queue.extend(by_def.get(&def).copied());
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
                                    || tables.named(&pending[i].f.sig.name) == Some(d)
                            }),
                    );
                }
                _ => {}
            }
        }
        for o in owners.drain(..) {
            if !seen_owners.insert(o) {
                continue;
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
                    }),
            );
        }
        let Some(i) = queue.pop() else { break };
        if std::mem::replace(&mut done[i], true) {
            continue;
        }
        let p = &pending[i];
        let Some(body) = &p.f.body else { continue };
        if let Some(d) = tables.named(&p.f.sig.name) {
            out.checked_fns.insert(d);
        }
        let mut allowed: HashSet<DefId> = p.ctx.generics.iter().copied().collect();
        allowed.extend(tables.generics(&p.f.sig.generics));
        let mut cx = FnCx::new(tables, p.ctx.self_ty.clone(), allowed);
        cx.check_fn(p.f, body);
        let used = cx.uses();
        defs.extend(used.defs);
        owners.extend(used.owners);
        cx.finish(out);
        // What its body names.
        let span = body.span;
        let from = refs.partition_point(|r| r.0 < span.start);
        defs.extend(
            refs[from..]
                .iter()
                .take_while(|r| r.0 < span.end)
                .map(|r| r.1),
        );
    }
}
