//! Whether a `match` handles every value (E0004), and whether a `let`'s
//! pattern matches every value (E0005), as Rust checks them.
//!
//! The algorithm is the usual one (Maranget's "usefulness"): a value is
//! missed when a wildcard row is useful after the arms, and the search for
//! it builds the patterns that aren't covered. Arms with guards don't
//! count. References are seen through, as patterns see through them.
//! Integers and chars are split into the ranges the arms mention; floats,
//! strings and constants are never covered without a catch-all.

use super::*;
use oxeon_syntax::ast::{ExprKind, LitKind, UnaryOp};
use oxeon_syntax::lit::{parse_int, unescape_char};

/// A `match` or `let` to check once the function's types are known.
pub(super) struct PatCheck {
    /// The scrutinee, or the `let`'s pattern.
    pub span: Span,
    pub ty: Ty,
    /// Each arm's pattern, and whether it has a guard.
    pub arms: Vec<(ast::Pat, bool)>,
    pub is_let: bool,
    /// Where arms for what's missing go: after the last arm.
    pub insert_at: Option<u32>,
}

/// How a value is built.
#[derive(Clone, Debug, PartialEq)]
enum Ctor {
    /// A tuple, a struct or `()`: one way to build it.
    Single,
    Variant(DefId),
    Bool(bool),
    /// Integers (and chars, as their code) from the first to the second,
    /// inclusive.
    Range(i128, i128),
    /// A slice or array of exactly this length.
    Slice(usize),
    /// A slice of at least this length.
    SliceMin(usize),
    /// In a value no arm matches: an array of which the arms name only
    /// this many elements at the start and this many at the end (`_` in
    /// between, in every arm).
    Ends(usize, usize),
    /// A value that isn't enumerated (a float, a string, a constant): it
    /// covers only itself, so nothing else.
    Opaque,
}

impl Ctor {
    /// Whether every value `other` builds is one this pattern matches.
    fn covers(&self, other: &Ctor) -> bool {
        match (self, other) {
            (Ctor::Range(a, b), Ctor::Range(c, d)) => a <= c && d <= b,
            (Ctor::SliceMin(m), Ctor::Slice(n) | Ctor::SliceMin(n)) => n >= m,
            (Ctor::Opaque, _) | (_, Ctor::Opaque) => false,
            (a, b) => a == b,
        }
    }
}

#[derive(Clone, Debug)]
enum P {
    Wild,
    Ctor(Ctor, Vec<P>),
    Or(Vec<P>),
    /// `[a, .., z]`: what's before the `..`, and what's after it.
    VarSlice(Vec<P>, Vec<P>),
}

/// A value no arm matches, for the error.
#[derive(Clone, Debug)]
enum W {
    Wild,
    Ctor(Ctor, Ty, Vec<W>),
}

/// Witnesses collected before giving up looking for more.
const MAX_WITNESSES: usize = 4;

impl FnCx<'_, '_> {
    pub(super) fn check_patterns(&self, check: &PatCheck, out: &mut TypeckResults) {
        let ty = self.finalize(&check.ty);
        let mut rows = Vec::new();
        for (pat, guarded) in &check.arms {
            // An arm whose pattern names something unknown has its own
            // error; checking would only add a confusing one.
            let Some(p) = self.lower_pat(pat, &ty) else {
                return;
            };
            if !guarded {
                rows.push(vec![p]);
            }
        }
        let missing = self.missing(&rows, &[self.strip(&ty)]);
        if missing.is_empty() {
            return;
        }
        let mut shown: Vec<String> = missing
            .iter()
            .take(3)
            .map(|w| format!("`{}`", self.render(&w[0])))
            .collect();
        let list = if missing.len() > 3 {
            format!("{} and more", shown.join(", "))
        } else {
            let last = shown.pop().expect("one witness at least");
            if shown.is_empty() {
                last
            } else {
                format!("{} and {last}", shown.join(", "))
            }
        };
        let diagnostic = if check.is_let {
            Diagnostic::error(
                format!("refutable pattern in local binding: {list} not covered"),
                check.span,
            )
            .with_code("E0005")
            .with_help("`let` must match every value: use `let .. else { .. }` or `if let` to handle the others")
        } else {
            Diagnostic::error(
                format!("non-exhaustive patterns: {list} not covered"),
                check.span,
            )
            .with_code("E0004")
            .with_help("add an arm for each missing pattern, or a catch-all arm `_ => ..`")
        };
        // The arms, to fill in.
        let diagnostic = match check.insert_at {
            Some(at) if !check.is_let && missing.len() <= 8 => {
                let arms: String = missing
                    .iter()
                    .map(|w| format!(", {} => todo!()", self.render(&w[0])))
                    .collect();
                diagnostic.with_fix("Add the missing arms", Span::new(at, at), arms)
            }
            _ => diagnostic,
        };
        out.diagnostics.push(diagnostic);
    }

    /// `ty` without references (patterns see through them), normalized.
    fn strip(&self, ty: &Ty) -> Ty {
        let mut ty = self.t.normalize(ty);
        while let Ty::Ref(_, inner) = ty {
            ty = self.t.normalize(&inner);
        }
        ty
    }

    // ---- Lowering ---------------------------------------------------------

    /// A pattern, against a value of type `ty`. `None` if it names something
    /// that isn't known.
    fn lower_pat(&self, pat: &ast::Pat, ty: &Ty) -> Option<P> {
        let ty = self.strip(ty);
        Some(match &pat.kind {
            PatKind::Wild | PatKind::Rest => P::Wild,
            PatKind::Paren(p) => self.lower_pat(p, &ty)?,
            PatKind::Ref { pat, .. } => self.lower_pat(pat, &ty)?,
            PatKind::Or(ps) => P::Or(
                ps.iter()
                    .map(|p| self.lower_pat(p, &ty))
                    .collect::<Option<_>>()?,
            ),
            PatKind::Ident { name, sub, .. } => {
                match self
                    .t
                    .res
                    .use_at(name.span.start)
                    .map(|d| (d, self.t.res.def(d).kind))
                {
                    Some((d, DefKind::Variant)) => P::Ctor(Ctor::Variant(d), Vec::new()),
                    Some((_, DefKind::Struct)) => P::Ctor(Ctor::Single, Vec::new()),
                    Some((_, DefKind::Const | DefKind::AssocConst | DefKind::Static)) => {
                        P::Ctor(Ctor::Opaque, Vec::new())
                    }
                    _ => match sub {
                        Some(s) => self.lower_pat(s, &ty)?,
                        None => P::Wild,
                    },
                }
            }
            PatKind::Path(path) => {
                if let Some(v) = int_limit(path) {
                    return Some(P::Ctor(Ctor::Range(v, v), Vec::new()));
                }
                let d = self.t.path_def(path)?;
                match self.t.res.def(d).kind {
                    DefKind::Variant => P::Ctor(Ctor::Variant(d), Vec::new()),
                    DefKind::Struct => P::Ctor(Ctor::Single, Vec::new()),
                    _ => P::Ctor(Ctor::Opaque, Vec::new()),
                }
            }
            PatKind::Tuple(ps) => {
                let tys = match &ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => vec![Ty::Unknown; ps.iter().filter(|p| !is_rest(p)).count()],
                };
                P::Ctor(Ctor::Single, self.lower_sequence(ps, &tys)?)
            }
            PatKind::TupleStruct { path, elems } => {
                let d = self.t.path_def(path)?;
                let ctor = match self.t.res.def(d).kind {
                    DefKind::Variant => Ctor::Variant(d),
                    DefKind::Struct => Ctor::Single,
                    _ => return None,
                };
                let tys = self.field_tys(d, &ty).unwrap_or_else(|| {
                    vec![Ty::Unknown; elems.iter().filter(|p| !is_rest(p)).count()]
                });
                P::Ctor(ctor, self.lower_sequence(elems, &tys)?)
            }
            PatKind::Struct { path, fields, .. } => {
                let d = self.t.path_def(path)?;
                let ctor = match self.t.res.def(d).kind {
                    DefKind::Variant => Ctor::Variant(d),
                    DefKind::Struct => Ctor::Single,
                    _ => return None,
                };
                let names = self.field_names(d);
                let tys = self.field_tys(d, &ty).unwrap_or_default();
                let mut subs = Vec::new();
                for (i, name) in names.iter().enumerate() {
                    let fty = tys.get(i).cloned().unwrap_or(Ty::Unknown);
                    let sub = match fields.iter().find(|f| &f.name.name == name) {
                        Some(f) => match &f.pat {
                            Some(p) => self.lower_pat(p, &fty)?,
                            None => P::Wild,
                        },
                        None => P::Wild,
                    };
                    subs.push(sub);
                }
                P::Ctor(ctor, subs)
            }
            PatKind::Lit(e) => P::Ctor(lit_ctor(e), Vec::new()),
            PatKind::Range {
                start,
                end,
                inclusive,
            } => {
                let (min, max) = int_bounds(&ty).unwrap_or((i128::MIN, i128::MAX));
                let lo = match start {
                    Some(e) => scalar(e),
                    None => Some(min),
                };
                let hi = match end {
                    Some(e) => scalar(e).map(|v| if *inclusive { v } else { v - 1 }),
                    None => Some(max),
                };
                match (lo, hi) {
                    (Some(lo), Some(hi)) if lo <= hi => P::Ctor(Ctor::Range(lo, hi), Vec::new()),
                    _ => P::Ctor(Ctor::Opaque, Vec::new()),
                }
            }
            PatKind::Slice(ps) => {
                let elem = match &ty {
                    Ty::Array(t, _) | Ty::Slice(t) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                let lower = |ps: &[ast::Pat]| -> Option<Vec<P>> {
                    ps.iter().map(|p| self.lower_pat(p, &elem)).collect()
                };
                // `rest @ ..` binds the middle; it's a `..` all the same.
                let is_middle = |p: &ast::Pat| {
                    is_rest(p)
                        || matches!(&p.kind, PatKind::Ident { sub: Some(s), .. } if is_rest(s))
                };
                match ps.iter().position(is_middle) {
                    Some(r) => P::VarSlice(lower(&ps[..r])?, lower(&ps[r + 1..])?),
                    None => P::Ctor(Ctor::Slice(ps.len()), lower(ps)?),
                }
            }
            PatKind::MacroCall(_) => P::Ctor(Ctor::Opaque, Vec::new()),
        })
    }

    /// Element patterns against element types; `..` stands for wildcards.
    fn lower_sequence(&self, pats: &[ast::Pat], tys: &[Ty]) -> Option<Vec<P>> {
        let rest = pats.iter().position(is_rest);
        let mut out = Vec::with_capacity(tys.len());
        match rest {
            None => {
                for (i, p) in pats.iter().enumerate() {
                    out.push(self.lower_pat(p, tys.get(i).unwrap_or(&Ty::Unknown))?);
                }
                // A pattern of the wrong length has its own error.
                out.resize(tys.len().max(pats.len()), P::Wild);
            }
            Some(r) => {
                let after = pats.len() - r - 1;
                let gap = tys.len().saturating_sub(r + after);
                for (i, p) in pats[..r].iter().enumerate() {
                    out.push(self.lower_pat(p, tys.get(i).unwrap_or(&Ty::Unknown))?);
                }
                out.extend(std::iter::repeat_n(P::Wild, gap));
                for (j, p) in pats[r + 1..].iter().enumerate() {
                    let i = r + gap + j;
                    out.push(self.lower_pat(p, tys.get(i).unwrap_or(&Ty::Unknown))?);
                }
            }
        }
        Some(out)
    }

    /// The field names of a struct or variant, in order (`0`, `1`, .. for
    /// tuple ones).
    pub(super) fn field_names(&self, def: DefId) -> Vec<String> {
        match self.t.adts.get(&def).map(|a| &a.fields) {
            Some(Fields::Named(fs)) => fs.iter().map(|(n, ..)| n.clone()).collect(),
            Some(Fields::Tuple(ts)) => (0..ts.len()).map(|i| i.to_string()).collect(),
            _ => Vec::new(),
        }
    }

    /// The types of a struct's or variant's fields, in a value of type `ty`
    /// (which gives the generic arguments).
    fn field_tys(&self, def: DefId, ty: &Ty) -> Option<Vec<Ty>> {
        let adt = self.t.adts.get(&def)?;
        let map: HashMap<DefId, Ty> = match ty {
            Ty::Adt(_, args) => adt
                .generics
                .iter()
                .copied()
                .zip(args.iter().cloned())
                .collect(),
            _ => HashMap::default(),
        };
        let names = self.field_names(def);
        Some(
            names
                .iter()
                .map(|n| {
                    self.t
                        .field(def, n)
                        .map_or(Ty::Unknown, |(_, t)| self.strip(&t.subst(&map)))
                })
                .collect(),
        )
    }

    // ---- Usefulness -------------------------------------------------------

    /// The values (one pattern per column) that no row matches; empty if
    /// the rows cover everything.
    fn missing(&self, rows: &[Vec<P>], tys: &[Ty]) -> Vec<Vec<W>> {
        let Some(ty) = tys.first() else {
            return if rows.is_empty() {
                vec![Vec::new()]
            } else {
                Vec::new()
            };
        };
        // `a | b` heads become a row each.
        let mut expanded: Vec<Vec<P>> = Vec::new();
        for row in rows {
            expand(row, &mut expanded);
        }
        let rows = expanded;
        let heads: Vec<Ctor> = rows
            .iter()
            .filter_map(|r| match &r[0] {
                P::Ctor(c, _) if *c != Ctor::Opaque => Some(c.clone()),
                P::VarSlice(pre, suf) => Some(Ctor::SliceMin(pre.len() + suf.len())),
                _ => None,
            })
            .collect();
        let heads: Vec<&Ctor> = heads.iter().collect();
        let all = self.ctors(ty, &heads);
        let present = |c: &Ctor| heads.iter().any(|h| h.covers(c));
        let mut out = Vec::new();
        match &all {
            Some(all) if all.iter().all(present) => {
                for c in all {
                    // An array the arms match only at its ends (`[a, .., z]`):
                    // only the elements they name, however long it is.
                    let ends = array_ends(c, ty, &rows);
                    let (fields, specialized, shown): (Vec<Ty>, Vec<Vec<P>>, Ctor) = match ends {
                        Some((pre, suf)) => (
                            self.ctor_fields(&Ctor::SliceMin(pre + suf), ty, &rows),
                            rows.iter()
                                .filter_map(|r| specialize_ends(r, pre, suf))
                                .collect(),
                            Ctor::Ends(pre, suf),
                        ),
                        None => {
                            let fields = self.ctor_fields(c, ty, &rows);
                            let n = fields.len();
                            let rows = rows.iter().filter_map(|r| specialize(r, c, n)).collect();
                            (fields, rows, c.clone())
                        }
                    };
                    let n = fields.len();
                    let sub_tys: Vec<Ty> =
                        fields.into_iter().chain(tys[1..].iter().cloned()).collect();
                    for w in self.missing(&specialized, &sub_tys) {
                        let (args, rest) = w.split_at(n);
                        let mut v = vec![W::Ctor(shown.clone(), ty.clone(), args.to_vec())];
                        v.extend_from_slice(rest);
                        out.push(v);
                        if out.len() >= MAX_WITNESSES {
                            return out;
                        }
                    }
                }
            }
            _ => {
                let default: Vec<Vec<P>> = rows
                    .iter()
                    .filter(|r| matches!(r[0], P::Wild))
                    .map(|r| r[1..].to_vec())
                    .collect();
                let rest = self.missing(&default, &tys[1..]);
                if rest.is_empty() {
                    return out;
                }
                // Name the missing constructors when the arms name some;
                // otherwise `_` says it.
                let firsts: Vec<W> = match &all {
                    Some(all) if !heads.is_empty() => all
                        .iter()
                        .filter(|c| !present(c))
                        .map(|c| {
                            let n = self.ctor_fields(c, ty, &rows).len();
                            W::Ctor(c.clone(), ty.clone(), vec![W::Wild; n])
                        })
                        .collect(),
                    _ => vec![W::Wild],
                };
                for w in rest {
                    for f in &firsts {
                        let mut v = vec![f.clone()];
                        v.extend(w.iter().cloned());
                        out.push(v);
                        if out.len() >= MAX_WITNESSES {
                            return out;
                        }
                    }
                }
            }
        }
        out
    }

    /// Every way to build a value of `ty`, split where the arms' ranges
    /// start and end; `None` if there are too many to list (floats, or a
    /// type that isn't known and that the arms don't say).
    fn ctors(&self, ty: &Ty, heads: &[&Ctor]) -> Option<Vec<Ctor>> {
        let ranges = |full: &[(i128, i128)]| -> Vec<Ctor> {
            let mut cuts: Vec<i128> = heads
                .iter()
                .filter_map(|c| match c {
                    Ctor::Range(a, b) => Some([*a, b.saturating_add(1)]),
                    _ => None,
                })
                .flatten()
                .collect();
            cuts.sort_unstable();
            cuts.dedup();
            let mut out = Vec::new();
            for &(lo, hi) in full {
                let mut start = lo;
                for &c in cuts.iter().filter(|&&c| c > lo && c <= hi) {
                    out.push(Ctor::Range(start, c - 1));
                    start = c;
                }
                out.push(Ctor::Range(start, hi));
            }
            out
        };
        // Every length up to the longest the arms name, then the rest.
        let slices = || {
            let longest = heads
                .iter()
                .filter_map(|c| match c {
                    Ctor::Slice(n) | Ctor::SliceMin(n) => Some(*n),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            let mut out: Vec<Ctor> = (0..=longest).map(Ctor::Slice).collect();
            out.push(Ctor::SliceMin(longest + 1));
            out
        };
        match ty {
            // An array has one length: only its own.
            Ty::Array(_, n) if *n != super::ARRAY_LEN_UNKNOWN => {
                Some(vec![Ctor::Slice(*n as usize)])
            }
            Ty::Array(..) | Ty::Slice(_) => Some(slices()),
            Ty::Bool => Some(vec![Ctor::Bool(false), Ctor::Bool(true)]),
            Ty::Char => Some(ranges(&[(0, 0xD7FF), (0xE000, 0x10FFFF)])),
            Ty::Int(_) => int_bounds(ty).map(|b| ranges(&[b])),
            Ty::Tuple(_) | Ty::Unit => Some(vec![Ctor::Single]),
            Ty::Never => Some(Vec::new()),
            Ty::Adt(d, _) => match self.t.res.def(*d).kind {
                DefKind::Struct => Some(vec![Ctor::Single]),
                DefKind::Enum => Some(self.variants(*d)),
                _ => None,
            },
            // Not known here: what the arms build says what it is.
            Ty::Unknown | Ty::Param(_) | Ty::Infer(_) => heads.iter().find_map(|c| match c {
                Ctor::Variant(v) => self.t.res.def(*v).parent.map(|e| self.variants(e)),
                Ctor::Bool(_) => Some(vec![Ctor::Bool(false), Ctor::Bool(true)]),
                Ctor::Single => Some(vec![Ctor::Single]),
                Ctor::Slice(_) | Ctor::SliceMin(_) => Some(slices()),
                _ => None,
            }),
            _ => None,
        }
    }

    fn variants(&self, enum_def: DefId) -> Vec<Ctor> {
        self.t
            .res
            .defs
            .iter()
            .enumerate()
            .filter(|(_, d)| d.kind == DefKind::Variant && d.parent == Some(enum_def))
            .map(|(i, _)| Ctor::Variant(DefId(i as u32)))
            .collect()
    }

    /// The types of what `c` holds, in a value of type `ty`.
    fn ctor_fields(&self, c: &Ctor, ty: &Ty, rows: &[Vec<P>]) -> Vec<Ty> {
        let from_rows = || {
            let n = rows
                .iter()
                .find_map(|r| match &r[0] {
                    P::Ctor(h, subs) if h == c => Some(subs.len()),
                    _ => None,
                })
                .unwrap_or(0);
            vec![Ty::Unknown; n]
        };
        match (c, ty) {
            (Ctor::Single, Ty::Tuple(ts)) => ts.iter().map(|t| self.strip(t)).collect(),
            (Ctor::Single, Ty::Adt(d, _)) | (Ctor::Variant(d), _) => {
                self.field_tys(*d, ty).unwrap_or_else(from_rows)
            }
            (Ctor::Single, _) => from_rows(),
            (Ctor::Slice(n) | Ctor::SliceMin(n), _) => {
                let elem = match ty {
                    Ty::Array(t, _) | Ty::Slice(t) => self.strip(t),
                    _ => Ty::Unknown,
                };
                vec![elem; *n]
            }
            _ => Vec::new(),
        }
    }

    // ---- Showing ----------------------------------------------------------

    fn render(&self, w: &W) -> String {
        let W::Ctor(c, ty, args) = w else {
            return "_".to_owned();
        };
        let list = |args: &[W]| {
            args.iter()
                .map(|a| self.render(a))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match c {
            Ctor::Bool(b) => b.to_string(),
            Ctor::Range(a, b) => {
                let one = |v: i128| match ty {
                    Ty::Char => {
                        char::from_u32(v as u32).map_or(v.to_string(), |c| format!("{c:?}"))
                    }
                    _ => match int_bounds(ty) {
                        Some((min, _)) if v == min && min != 0 => {
                            format!("{}::MIN", ty.display(self.t.res))
                        }
                        Some((_, max)) if v == max => format!("{}::MAX", ty.display(self.t.res)),
                        _ => v.to_string(),
                    },
                };
                if a == b {
                    one(*a)
                } else {
                    format!("{}..={}", one(*a), one(*b))
                }
            }
            Ctor::Opaque => "_".to_owned(),
            Ctor::Slice(_) => format!("[{}]", list(args)),
            Ctor::SliceMin(0) => "[..]".to_owned(),
            Ctor::SliceMin(_) => format!("[{}, ..]", list(args)),
            Ctor::Ends(pre, _) => {
                let (mut first, mut last) = args.split_at((*pre).min(args.len()));
                // `_`s next to the `..` say nothing more.
                while let [rest @ .., W::Wild] = first {
                    first = rest;
                }
                while let [W::Wild, rest @ ..] = last {
                    last = rest;
                }
                let parts: Vec<String> = [list(first), "..".to_owned(), list(last)]
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .collect();
                format!("[{}]", parts.join(", "))
            }
            Ctor::Single => match ty {
                Ty::Adt(d, _) => self.render_fields(*d, self.t.res.def(*d).name.clone(), args),
                _ if args.len() == 1 => format!("({},)", list(args)),
                _ => format!("({})", list(args)),
            },
            Ctor::Variant(v) => {
                let def = self.t.res.def(*v);
                let name = match def.parent.map(|e| self.t.res.def(e).name.as_str()) {
                    // The prelude's, which are used without their enum.
                    Some("Option" | "Result") | None => def.name.clone(),
                    Some(e) => format!("{e}::{}", def.name),
                };
                self.render_fields(*v, name, args)
            }
        }
    }

    fn render_fields(&self, def: DefId, name: String, args: &[W]) -> String {
        match self.t.adts.get(&def).map(|a| &a.fields) {
            Some(Fields::Named(fs)) => {
                let shown: Vec<String> = fs
                    .iter()
                    .zip(args)
                    .filter(|(_, a)| !matches!(a, W::Wild))
                    .map(|((n, ..), a)| format!("{n}: {}", self.render(a)))
                    .collect();
                if shown.is_empty() {
                    format!("{name} {{ .. }}")
                } else if shown.len() < fs.len() {
                    format!("{name} {{ {}, .. }}", shown.join(", "))
                } else {
                    format!("{name} {{ {} }}", shown.join(", "))
                }
            }
            Some(Fields::Tuple(_)) => format!(
                "{name}({})",
                args.iter()
                    .map(|a| self.render(a))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            _ => name,
        }
    }
}

fn is_rest(p: &ast::Pat) -> bool {
    matches!(p.kind, PatKind::Rest)
}

/// `row` with its first pattern's alternatives each in a row of its own.
fn expand(row: &[P], out: &mut Vec<Vec<P>>) {
    match &row[0] {
        P::Or(ps) => {
            for p in ps {
                let mut r = vec![p.clone()];
                r.extend_from_slice(&row[1..]);
                expand(&r, out);
            }
        }
        _ => out.push(row.to_vec()),
    }
}

/// For an array of `n` elements (`c` is `Ctor::Slice(n)`) that the rows
/// match only with `_` and `[a, .., z]`, how many elements at its start and
/// at its end they name, when that's fewer than `n`: the others are `_` in
/// every row, so they needn't be looked at (as rustc does).
fn array_ends(c: &Ctor, ty: &Ty, rows: &[Vec<P>]) -> Option<(usize, usize)> {
    let (Ctor::Slice(n), Ty::Array(..)) = (c, ty) else {
        return None;
    };
    let (mut pre, mut suf) = (0, 0);
    for r in rows {
        match &r[0] {
            P::Wild => {}
            P::VarSlice(p, s) => {
                pre = pre.max(p.len());
                suf = suf.max(s.len());
            }
            _ => return None,
        }
    }
    (pre + suf < *n).then_some((pre, suf))
}

/// The row for an array matched only at its ends ([`array_ends`]): its
/// first `pre` and last `suf` elements.
fn specialize_ends(row: &[P], pre: usize, suf: usize) -> Option<Vec<P>> {
    let mut out = match &row[0] {
        P::Wild => vec![P::Wild; pre + suf],
        P::VarSlice(p, s) => {
            let mut subs = p.clone();
            subs.resize(pre + suf - s.len(), P::Wild);
            subs.extend(s.iter().cloned());
            subs
        }
        _ => return None,
    };
    out.extend_from_slice(&row[1..]);
    Some(out)
}

/// The row for values built with `c` (with `n` fields), if the row's first
/// pattern matches them.
fn specialize(row: &[P], c: &Ctor, n: usize) -> Option<Vec<P>> {
    let mut out = match &row[0] {
        P::Wild => vec![P::Wild; n],
        P::VarSlice(pre, suf) if Ctor::SliceMin(pre.len() + suf.len()).covers(c) => {
            let mut subs = pre.clone();
            subs.extend(std::iter::repeat_n(P::Wild, n - pre.len() - suf.len()));
            subs.extend(suf.iter().cloned());
            subs
        }
        P::Ctor(h, subs) if h.covers(c) => {
            let mut subs = subs.clone();
            subs.resize(n, P::Wild);
            subs
        }
        _ => return None,
    };
    out.extend_from_slice(&row[1..]);
    Some(out)
}

/// The smallest and largest value of an integer type that's matched
/// exhaustively. `usize` and `isize` need a catch-all, as in Rust, and
/// 128-bit types are too wide to list.
fn int_bounds(ty: &Ty) -> Option<(i128, i128)> {
    let Ty::Int(i) = ty else { return None };
    Some(match i {
        IntTy::I8 => (i8::MIN.into(), i8::MAX.into()),
        IntTy::I16 => (i16::MIN.into(), i16::MAX.into()),
        IntTy::I32 => (i32::MIN.into(), i32::MAX.into()),
        IntTy::I64 => (i64::MIN.into(), i64::MAX.into()),
        IntTy::U8 => (0, u8::MAX.into()),
        IntTy::U16 => (0, u16::MAX.into()),
        IntTy::U32 => (0, u32::MAX.into()),
        IntTy::U64 => (0, u64::MAX.into()),
        IntTy::I128 | IntTy::U128 | IntTy::Isize | IntTy::Usize => return None,
    })
}

/// `i32::MAX` and friends in a pattern.
fn int_limit(path: &ast::Path) -> Option<i128> {
    let [ty, name] = path.segments.as_slice() else {
        return None;
    };
    let bounds = int_bounds(&Ty::Int(IntTy::from_name(&ty.ident.name)?))?;
    match name.ident.name.as_str() {
        "MIN" => Some(bounds.0),
        "MAX" => Some(bounds.1),
        _ => None,
    }
}

/// The value of a literal (or `-literal`, or `i32::MAX`) in a pattern.
fn scalar(e: &ast::Expr) -> Option<i128> {
    match &e.kind {
        ExprKind::Paren(inner) => scalar(inner),
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => scalar(expr).map(|v| -v),
        ExprKind::Path(p) => int_limit(p),
        ExprKind::Lit(lit) => match lit.kind {
            LitKind::Int => parse_int(&lit.text).and_then(|v| i128::try_from(v).ok()),
            LitKind::Char => unescape_char(&lit.text).map(|c| c as i128),
            LitKind::Byte => unescape_char(lit.text.trim_start_matches('b')).map(|c| c as i128),
            _ => None,
        },
        _ => None,
    }
}

/// What a literal pattern matches.
fn lit_ctor(e: &ast::Expr) -> Ctor {
    if let ExprKind::Lit(lit) = &e.kind
        && lit.kind == LitKind::Bool
    {
        return Ctor::Bool(lit.text == "true");
    }
    match scalar(e) {
        Some(v) => Ctor::Range(v, v),
        None => Ctor::Opaque,
    }
}
