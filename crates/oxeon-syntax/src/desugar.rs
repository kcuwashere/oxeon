//! Rewrites made after parsing, for everything that reads the file's
//! meaning (name resolution, type checking, code generation); the
//! formatter reads the file as written ([`crate::parser::parse_as_written`]).

use crate::ast::*;

/// `fn f(x: impl Display)` is `fn f<impl Display>(x: impl Display)`, as in
/// Rust: each `impl Trait` in a function's parameters is a type parameter
/// of its own, with the trait as its bound. The parameter is named by its
/// text (`impl Display`), which a program can't write as a name, so it
/// shows as Rust shows it.
pub fn impl_trait_params(file: &mut SourceFile, source: &str) {
    items(&mut file.items, source);
}

fn items(items: &mut [Item], source: &str) {
    for item in items {
        match &mut item.kind {
            ItemKind::Fn(f) => sig(&mut f.sig, source),
            ItemKind::Mod(ModItem {
                items: Some(items), ..
            }) => self::items(items, source),
            ItemKind::Trait(TraitItem { items, .. }) | ItemKind::Impl(ImplItem { items, .. }) => {
                for a in items {
                    if let AssocItemKind::Fn(f) = &mut a.kind {
                        sig(&mut f.sig, source);
                    }
                }
            }
            _ => {}
        }
    }
}

fn sig(sig: &mut FnSig, source: &str) {
    let mut added = Vec::new();
    for p in &mut sig.params {
        ty(&mut p.ty, source, &mut added);
    }
    for (name, bounds) in added {
        sig.generics.params.push(GenericParam::Type {
            name,
            bounds,
            default: None,
        });
    }
}

/// Replaces each `impl Trait` in `t` with a path to a new parameter.
fn ty(t: &mut Ty, source: &str, added: &mut Vec<(Ident, Vec<GenericBound>)>) {
    match &mut t.kind {
        TyKind::ImplTrait(bounds) => {
            let text = source
                .get(t.span.start as usize..t.span.end as usize)
                .unwrap_or("impl Trait");
            let mut name: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            // Two the same (`a: impl Display, b: impl Display`) are two
            // parameters.
            let mut n = 1;
            while added.iter().any(|(i, _)| i.name == name) {
                n += 1;
                name = format!("{text} #{n}");
            }
            let ident = Ident { name, span: t.span };
            added.push((ident.clone(), std::mem::take(bounds)));
            t.kind = TyKind::Path(Path {
                global: false,
                segments: vec![PathSegment { ident, args: None }],
                span: t.span,
                qself: None,
            });
        }
        TyKind::Ref { ty: inner, .. } | TyKind::Ptr { ty: inner, .. } | TyKind::Slice(inner) => {
            ty(inner, source, added)
        }
        TyKind::Array { elem, .. } => ty(elem, source, added),
        TyKind::Tuple(ts) => {
            for t in ts {
                ty(t, source, added);
            }
        }
        TyKind::Path(path) => {
            for seg in &mut path.segments {
                if let Some(GenericArgs::AngleBracketed { args, .. }) = &mut seg.args {
                    for a in args {
                        if let GenericArg::Type(t) = a {
                            ty(t, source, added);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}
