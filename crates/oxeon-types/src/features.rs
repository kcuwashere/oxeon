//! Experimental features: parts of Oxeon, or of a game's API, that work but
//! may still change, and that code has to opt into.
//!
//! An item in a prelude (the core one, or the declarations a game gives its
//! mods) marked `#[unstable(feature = "name", reason = "..")]` can only be
//! used by code that enables `name`:
//!
//! - `#![feature(name)]` at the top of a crate's root file,
//! - `experimental = ["name"]` in `[package]` in `Oxeon.toml`,
//! - `--experimental name` on the command line.
//!
//! Using it otherwise is an error (E0658), and so is enabling a feature
//! nothing declares (E0635).

use crate::fast::{HashMap, HashSet};

use oxeon_diagnostics::{Diagnostic, Span};
use oxeon_syntax::ast::{Attribute, Item, ItemKind, SourceFile};

use crate::check::TypeckResults;
use crate::resolve::{DefId, Resolution};

/// An experimental feature of the core language and its prelude.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feature {
    pub name: &'static str,
    /// What it enables, in a sentence.
    pub summary: &'static str,
}

/// The core language's experimental features. A game's prelude can add
/// its own with `#[unstable(feature = "..")]`.
pub const FEATURES: &[Feature] = &[];

/// The attribute on a crate's root module (see `oxeon_compiler::sources`).
const CRATE_ATTR: &str = "oxeon_crate";

/// An item that needs a feature.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unstable {
    feature: String,
    reason: Option<String>,
}

/// Checks experimental features in `file`, whose first `own_len` bytes are
/// the program and the rest preludes: the features its crate roots enable
/// (and `extra`, from the command line or `Oxeon.toml`) must exist, and its
/// uses of unstable items must be enabled.
pub fn check(
    file: &SourceFile,
    source: &str,
    res: &Resolution,
    types: &TypeckResults,
    own_len: u32,
    extra: &[String],
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    // The unstable items, by where their names are.
    let mut marked: HashMap<Span, Unstable> = HashMap::default();
    collect_unstable(&file.items, source, own_len, &mut marked, &mut out);
    let unstable: HashMap<DefId, &Unstable> = res
        .defs
        .iter()
        .enumerate()
        .filter_map(|(i, d)| Some((DefId(i as u32), marked.get(&d.name_span)?)))
        .collect();
    let mut known: Vec<&str> = FEATURES.iter().map(|f| f.name).collect();
    for u in marked.values() {
        if !known.contains(&u.feature.as_str()) {
            known.push(&u.feature);
        }
    }

    // What's enabled.
    let mut enabled: HashSet<String> = HashSet::default();
    let unknown = |name: &str, span: Span, from: &str, out: &mut Vec<Diagnostic>| {
        let mut d =
            Diagnostic::error(format!("unknown feature `{name}`{from}"), span).with_code("E0635");
        let mut names = known.clone();
        names.sort();
        d.help.push(if names.is_empty() {
            "there are no experimental features to enable".to_owned()
        } else {
            format!("the experimental features are: {}", names.join(", "))
        });
        out.push(d);
    };
    for name in extra {
        if known.contains(&name.as_str()) {
            enabled.insert(name.clone());
        } else {
            unknown(
                name,
                Span::new(0, 0),
                " (enabled in Oxeon.toml or with --experimental)",
                &mut out,
            );
        }
    }
    let mut roots: Vec<&[Attribute]> = vec![&file.attrs];
    crate_roots(&file.items, &mut roots, &mut out, own_len);
    for attrs in roots {
        for attr in attrs.iter().filter(|a| a.inner && is(a, "feature")) {
            if attr.span.start >= own_len {
                continue;
            }
            for (name, span) in attr_words(source, attr.span) {
                if known.contains(&name.as_str()) {
                    enabled.insert(name);
                } else {
                    unknown(&name, span, "", &mut out);
                }
            }
        }
    }

    // Uses of unstable items.
    let uses = res
        .references
        .iter()
        .chain(&types.member_refs)
        .map(|r| (r.span, r.def))
        .chain(
            types
                .operator_methods
                .iter()
                .map(|(&span, &def)| (span, def)),
        );
    let mut seen = HashSet::default();
    for (span, def) in uses {
        if span.start >= own_len || !seen.insert(span) {
            continue;
        }
        let Some(u) = unstable.get(&def) else {
            continue;
        };
        if enabled.contains(&u.feature) {
            continue;
        }
        let name = &res.defs[def.0 as usize].name;
        let mut message = format!("use of unstable `{name}` (feature `{}`)", u.feature);
        if let Some(reason) = &u.reason {
            message.push_str(&format!(": {reason}"));
        }
        let mut d = Diagnostic::error(message, span).with_code("E0658");
        d.help.push(format!(
            "it's experimental: enable it with `#![feature({f})]` at the top of the crate's root file, `experimental = [\"{f}\"]` in `[package]` in Oxeon.toml, or `--experimental {f}`",
            f = u.feature
        ));
        out.push(d);
    }
    out.sort_by_key(|d| d.span.start);
    out
}

fn is(attr: &Attribute, name: &str) -> bool {
    attr.path.segments.len() == 1 && attr.path.segments[0].ident.name == name
}

/// The inner attributes of crate roots among `items` (dependencies). A
/// `#![feature]` in any other module is an error.
fn crate_roots<'a>(
    items: &'a [Item],
    roots: &mut Vec<&'a [Attribute]>,
    out: &mut Vec<Diagnostic>,
    own_len: u32,
) {
    for item in items {
        if let ItemKind::Mod(m) = &item.kind {
            if item.attrs.iter().any(|a| is(a, CRATE_ATTR)) {
                roots.push(&m.inner_attrs);
            } else {
                for attr in m.inner_attrs.iter().filter(|a| is(a, "feature")) {
                    if attr.span.start < own_len {
                        out.push(Diagnostic::error(
                            "`#![feature(..)]` belongs at the top of the crate's root file (`src/main.ox` or `src/lib.ox`), not in a module",
                            attr.span,
                        ));
                    }
                }
            }
            if let Some(items) = &m.items {
                crate_roots(items, roots, out, own_len);
            }
        }
    }
}

/// `#[unstable(..)]` items, in preludes; the attribute in a program is an
/// error.
fn collect_unstable(
    items: &[Item],
    source: &str,
    own_len: u32,
    marked: &mut HashMap<Span, Unstable>,
    out: &mut Vec<Diagnostic>,
) {
    fn mark(
        attrs: &[Attribute],
        name: Option<Span>,
        source: &str,
        own_len: u32,
        marked: &mut HashMap<Span, Unstable>,
        out: &mut Vec<Diagnostic>,
    ) {
        for attr in attrs.iter().filter(|a| is(a, "unstable")) {
            if attr.span.start < own_len {
                out.push(Diagnostic::error(
                    "`#[unstable]` is only for preludes: the core one, or the declarations a game gives its mods",
                    attr.span,
                ));
                continue;
            }
            let args = attr_args(source, attr.span);
            match (args.get("feature"), name) {
                (Some(feature), Some(name)) => {
                    marked.insert(
                        name,
                        Unstable {
                            feature: feature.clone(),
                            reason: args.get("reason").cloned(),
                        },
                    );
                }
                _ => out.push(Diagnostic::error(
                    "`#[unstable]` needs `feature = \"name\"`",
                    attr.span,
                )),
            }
        }
    }
    for item in items {
        mark(
            &item.attrs,
            item.name().map(|n| n.span),
            source,
            own_len,
            marked,
            out,
        );
        match &item.kind {
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_unstable(items, source, own_len, marked, out);
                }
            }
            ItemKind::Impl(i) => {
                for assoc in &i.items {
                    mark(
                        &assoc.attrs,
                        assoc.name().map(|n| n.span),
                        source,
                        own_len,
                        marked,
                        out,
                    );
                }
            }
            ItemKind::Trait(t) => {
                for assoc in &t.items {
                    mark(
                        &assoc.attrs,
                        assoc.name().map(|n| n.span),
                        source,
                        own_len,
                        marked,
                        out,
                    );
                }
            }
            ItemKind::Enum(e) => {
                for v in &e.variants {
                    mark(&v.attrs, Some(v.name.span), source, own_len, marked, out);
                }
            }
            _ => {}
        }
    }
}

/// The words in `#![feature(a, b)]`, with where each is.
fn attr_words(source: &str, span: Span) -> Vec<(String, Span)> {
    let text = source.get(span.range()).unwrap_or("");
    let Some(open) = text.find('(') else {
        return Vec::new();
    };
    let close = text.rfind(')').unwrap_or(text.len());
    let mut out = Vec::new();
    let mut at = open + 1;
    for part in text[open + 1..close.max(open + 1)].split(',') {
        let word = part.trim();
        if !word.is_empty() {
            let offset = at + part.find(word).unwrap_or(0);
            let start = span.start + offset as u32;
            out.push((word.to_owned(), Span::new(start, start + word.len() as u32)));
        }
        at += part.len() + 1;
    }
    out
}

/// The `key = "value"` pairs in `#[unstable(feature = "x", reason = "..")]`.
fn attr_args(source: &str, span: Span) -> HashMap<String, String> {
    let text = source.get(span.range()).unwrap_or("");
    let mut out = HashMap::default();
    let mut rest = text;
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq]
            .trim_end()
            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or("")
            .to_owned();
        let after = &rest[eq + 1..];
        let Some(q1) = after.find('"') else { break };
        let Some(q2) = after[q1 + 1..].find('"') else {
            break;
        };
        out.insert(key, after[q1 + 1..q1 + 1 + q2].to_owned());
        rest = &after[q1 + 2 + q2..];
    }
    out
}
