//! Features over a whole program: symbol search, the call hierarchy, and
//! the import quick fix.

use std::collections::HashMap;

use lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyItem, CallHierarchyOutgoingCall, Location, Range,
    SymbolInformation, SymbolKind, Uri,
};
use oxeon_diagnostics::Span;
use oxeon_syntax::ast::{self, Item, ItemKind};
use oxeon_types::{DefId, DefKind};

use crate::navigation::Analysis;

/// A function with a body, and its whole item.
struct Body {
    def: DefId,
    span: Span,
}

impl Analysis<'_> {
    /// Every function and method with a body.
    fn bodies(&self) -> Vec<Body> {
        fn walk(items: &[Item], a: &Analysis, out: &mut Vec<Body>) {
            for item in items {
                match &item.kind {
                    ItemKind::Fn(f) if f.body.is_some() => {
                        if let Some(def) = a.resolution.def_at(f.sig.name.span.start) {
                            out.push(Body {
                                def,
                                span: item.span,
                            });
                        }
                    }
                    ItemKind::Mod(m) => {
                        if let Some(items) = &m.items {
                            walk(items, a, out);
                        }
                    }
                    ItemKind::Impl(ast::ImplItem { items, .. })
                    | ItemKind::Trait(ast::TraitItem { items, .. }) => {
                        for assoc in items {
                            if let ast::AssocItemKind::Fn(f) = &assoc.kind
                                && f.body.is_some()
                                && let Some(def) = a.resolution.def_at(f.sig.name.span.start)
                            {
                                out.push(Body {
                                    def,
                                    span: assoc.span,
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.parse.file.items, self, &mut out);
        out
    }

    /// The program's items whose names contain `query` (any case).
    #[allow(deprecated)] // `SymbolInformation::deprecated`
    pub fn symbols(&self, uri: &Uri, query: &str) -> Vec<SymbolInformation> {
        let query = query.to_lowercase();
        self.resolution
            .defs
            .iter()
            .filter_map(|d| {
                let kind = match d.kind {
                    DefKind::Function => SymbolKind::FUNCTION,
                    DefKind::Method => SymbolKind::METHOD,
                    DefKind::Struct => SymbolKind::STRUCT,
                    DefKind::Enum => SymbolKind::ENUM,
                    DefKind::Variant => SymbolKind::ENUM_MEMBER,
                    DefKind::Trait => SymbolKind::INTERFACE,
                    DefKind::TypeAlias | DefKind::AssocType => SymbolKind::TYPE_PARAMETER,
                    DefKind::Const | DefKind::AssocConst => SymbolKind::CONSTANT,
                    DefKind::Static => SymbolKind::VARIABLE,
                    DefKind::Module => SymbolKind::MODULE,
                    DefKind::Field => SymbolKind::FIELD,
                    _ => return None,
                };
                if d.name.starts_with("__oxeon") || !d.name.to_lowercase().contains(&query) {
                    return None;
                }
                Some(SymbolInformation {
                    name: d.name.clone(),
                    kind,
                    tags: None,
                    deprecated: None,
                    location: self.location(uri, d.name_span)?,
                    container_name: d
                        .parent
                        .map(|p| self.resolution.def(p).name.clone())
                        .filter(|n| !n.starts_with("__oxeon")),
                })
            })
            .collect()
    }

    /// The call hierarchy item for the function or method `def`.
    fn call_item(&self, uri: &Uri, def: DefId, bodies: &[Body]) -> Option<CallHierarchyItem> {
        let d = self.resolution.def(def);
        let selection = self.location(uri, d.name_span)?;
        let range = bodies
            .iter()
            .find(|b| b.def == def)
            .and_then(|b| self.location(uri, b.span))
            .map_or(selection.range, |l| l.range);
        Some(CallHierarchyItem {
            name: d.name.clone(),
            kind: if d.kind == DefKind::Method {
                SymbolKind::METHOD
            } else {
                SymbolKind::FUNCTION
            },
            tags: None,
            detail: Some(
                self.text[d.decl.range()]
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            uri: selection.uri,
            range,
            selection_range: selection.range,
            data: None,
        })
    }

    /// The function or method at `position`, for the call hierarchy.
    pub fn prepare_call_hierarchy(
        &self,
        uri: &Uri,
        position: lsp_types::Position,
    ) -> Option<Vec<CallHierarchyItem>> {
        let def = self.resolution.def_at(self.index.offset(position))?;
        if !matches!(
            self.resolution.def(def).kind,
            DefKind::Function | DefKind::Method
        ) {
            return None;
        }
        Some(vec![self.call_item(uri, def, &self.bodies())?])
    }

    /// The functions that call the one at `at` (an item's selection), and
    /// where.
    pub fn incoming_calls(
        &self,
        uri: &Uri,
        at: lsp_types::Position,
    ) -> Vec<CallHierarchyIncomingCall> {
        let Some(def) = self.resolution.def_at(self.index.offset(at)) else {
            return Vec::new();
        };
        let bodies = self.bodies();
        let mut by_caller: Vec<(DefId, Vec<Location>)> = Vec::new();
        for span in self.resolution.references_to(def) {
            // The innermost function the call is in.
            let Some(caller) = bodies
                .iter()
                .filter(|b| b.span.start <= span.start && span.end <= b.span.end)
                .min_by_key(|b| b.span.end - b.span.start)
            else {
                continue;
            };
            let Some(at) = self.location(uri, span) else {
                continue;
            };
            match by_caller.iter_mut().find(|(c, _)| *c == caller.def) {
                Some((_, ranges)) => ranges.push(at),
                None => by_caller.push((caller.def, vec![at])),
            }
        }
        by_caller
            .into_iter()
            .filter_map(|(caller, places)| {
                Some(CallHierarchyIncomingCall {
                    from: self.call_item(uri, caller, &bodies)?,
                    from_ranges: places.into_iter().map(|l| l.range).collect(),
                })
            })
            .collect()
    }

    /// The functions and methods the one at `at` calls, and where.
    pub fn outgoing_calls(
        &self,
        uri: &Uri,
        at: lsp_types::Position,
    ) -> Vec<CallHierarchyOutgoingCall> {
        let Some(def) = self.resolution.def_at(self.index.offset(at)) else {
            return Vec::new();
        };
        let bodies = self.bodies();
        let Some(body) = bodies.iter().find(|b| b.def == def) else {
            return Vec::new();
        };
        let mut by_callee: Vec<(DefId, Vec<Range>)> = Vec::new();
        for r in &self.resolution.references {
            if !(body.span.start <= r.span.start && r.span.end <= body.span.end) {
                continue;
            }
            if !matches!(
                self.resolution.def(r.def).kind,
                DefKind::Function | DefKind::Method
            ) {
                continue;
            }
            let Some(at) = self.location(uri, r.span) else {
                continue;
            };
            match by_callee.iter_mut().find(|(c, _)| *c == r.def) {
                Some((_, ranges)) => {
                    if !ranges.contains(&at.range) {
                        ranges.push(at.range);
                    }
                }
                None => by_callee.push((r.def, vec![at.range])),
            }
        }
        by_callee
            .into_iter()
            .filter_map(|(callee, from_ranges)| {
                Some(CallHierarchyOutgoingCall {
                    // Prelude functions have no file: left out.
                    to: self.call_item(uri, callee, &bodies)?,
                    from_ranges,
                })
            })
            .collect()
    }

    /// Paths `use` can bring `name` in by, from the document's module: an
    /// item of the program (its crate's, as `crate::..`, or a
    /// dependency's, by the dependency's name) that isn't in scope there.
    pub fn import_paths(&self, name: &str) -> Vec<String> {
        // Each item's module path, walking the program's modules.
        fn walk(
            items: &[Item],
            path: &[String],
            a: &Analysis,
            out: &mut HashMap<DefId, Vec<String>>,
        ) {
            for item in items {
                if let Some(ident) = item.name()
                    && let Some(def) = a.resolution.def_at(ident.span.start)
                {
                    out.insert(def, path.to_vec());
                }
                if let ItemKind::Mod(m) = &item.kind
                    && let Some(items) = &m.items
                {
                    let name = &m.name.name;
                    let inner: Vec<String> = if name == oxeon_compiler::sources::CRATES_MODULE {
                        Vec::new()
                    } else if let Some(dep) = name.strip_prefix("__oxeon_crate_") {
                        // `__oxeon_crate_1_physics`: the crate `physics`.
                        let dep = dep.split_once('_').map_or(dep, |(_, n)| n);
                        vec![dep.to_owned()]
                    } else {
                        let mut p = path.to_vec();
                        p.push(name.clone());
                        p
                    };
                    walk(items, &inner, a, out);
                }
            }
        }
        let mut paths = HashMap::new();
        walk(
            &self.parse.file.items,
            &["crate".to_owned()],
            self,
            &mut paths,
        );
        let mut out: Vec<String> = self
            .resolution
            .defs
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                d.name == name
                    && d.name_span.start < self.own_len
                    && !self.in_doc(d.name_span)
                    && matches!(
                        d.kind,
                        DefKind::Function
                            | DefKind::Struct
                            | DefKind::Enum
                            | DefKind::Trait
                            | DefKind::TypeAlias
                            | DefKind::Const
                            | DefKind::Static
                    )
            })
            .filter_map(|(i, d)| {
                let path = paths.get(&DefId(i as u32))?;
                Some(format!("{}::{}", path.join("::"), d.name))
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// The innermost `match` whose span contains `offset`: its span, the
/// scrutinee's span and its arms.
fn match_at(file: &ast::SourceFile, offset: u32) -> Option<(Span, Span, Vec<ast::MatchArm>)> {
    use oxeon_syntax::visit::{self, Visitor};
    struct Find {
        offset: u32,
        found: Option<(Span, Span, Vec<ast::MatchArm>)>,
    }
    impl Visitor for Find {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ast::ExprKind::Match { scrutinee, arms } = &e.kind
                && e.span.start <= self.offset
                && self.offset <= e.span.end
            {
                self.found = Some((e.span, scrutinee.span, arms.clone()));
            }
            visit::walk_expr(self, e);
        }
    }
    let mut find = Find {
        offset,
        found: None,
    };
    find.visit_file(file);
    find.found
}

impl Analysis<'_> {
    /// "Add missing match arms": for a `match` on an enum at `offset` with
    /// no catch-all arm, `Enum::Variant => todo!(),` for each variant no arm
    /// names, before the `match`'s closing brace. The insertion point and
    /// text.
    pub fn missing_arms(&self, offset: u32) -> Option<(u32, String)> {
        let (span, scrutinee, arms) = match_at(&self.parse.file, offset)?;
        let mut ty = self.types.expr_types.get(&scrutinee)?;
        while let oxeon_types::Ty::Ref(_, inner) = ty {
            ty = inner;
        }
        let oxeon_types::Ty::Adt(enum_def, _) = ty else {
            return None;
        };
        if self.resolution.def(*enum_def).kind != DefKind::Enum {
            return None;
        }
        // The variants arms name; a catch-all arm covers everything.
        let mut named = Vec::new();
        fn covers(p: &ast::Pat, a: &Analysis, named: &mut Vec<DefId>) -> bool {
            match &p.kind {
                ast::PatKind::Wild => true,
                ast::PatKind::Ident {
                    name, sub: None, ..
                } => {
                    match a.resolution.use_at(name.span.start) {
                        Some(d) if a.resolution.def(d).kind == DefKind::Variant => {
                            named.push(d);
                            false
                        }
                        // A binding: everything.
                        _ => a
                            .resolution
                            .def_at(name.span.start)
                            .is_some_and(|d| matches!(a.resolution.def(d).kind, DefKind::Local)),
                    }
                }
                ast::PatKind::Path(path)
                | ast::PatKind::TupleStruct { path, .. }
                | ast::PatKind::Struct { path, .. } => {
                    if let Some(last) = path.segments.last()
                        && let Some(d) = a.resolution.use_at(last.ident.span.start)
                    {
                        named.push(d);
                    }
                    false
                }
                ast::PatKind::Or(alts) => alts.iter().any(|alt| covers(alt, a, named)),
                ast::PatKind::Ref { pat, .. } => covers(pat, a, named),
                _ => false,
            }
        }
        for arm in &arms {
            if arm.guard.is_none() && covers(&arm.pat, self, &mut named) {
                return None;
            }
        }
        // The enum's variants, in order, with their shapes.
        let enum_name = &self.resolution.def(*enum_def).name;
        let mut variants = Vec::new();
        fn find_enum(items: &[Item], a: &Analysis, def: DefId, out: &mut Vec<(DefId, String)>) {
            for item in items {
                match &item.kind {
                    ItemKind::Enum(e) if a.resolution.def_at(e.name.span.start) == Some(def) => {
                        for v in &e.variants {
                            let Some(vd) = a.resolution.def_at(v.name.span.start) else {
                                continue;
                            };
                            let shape = match v.fields {
                                ast::VariantData::Named(_) => " { .. }",
                                ast::VariantData::Tuple(_) => "(..)",
                                ast::VariantData::Unit => "",
                            };
                            out.push((vd, format!("{}{shape}", v.name.name)));
                        }
                    }
                    ItemKind::Mod(m) => {
                        if let Some(items) = &m.items {
                            find_enum(items, a, def, out);
                        }
                    }
                    _ => {}
                }
            }
        }
        find_enum(&self.parse.file.items, self, *enum_def, &mut variants);
        let missing: Vec<&String> = variants
            .iter()
            .filter(|(d, _)| !named.contains(d))
            .map(|(_, v)| v)
            .collect();
        if missing.is_empty() {
            return None;
        }
        // On their own lines, indented like the arms (or a level in).
        let close = span.end.checked_sub(1)?;
        let line_start = self.text[..close as usize].rfind('\n').map_or(0, |i| i + 1);
        let close_indent: String = self.text[line_start..close as usize]
            .chars()
            .take_while(|c| *c == ' ')
            .collect();
        let indent = arms
            .first()
            .map(|arm| {
                let start = self.text[..arm.span.start as usize]
                    .rfind('\n')
                    .map_or(0, |i| i + 1);
                self.text[start..arm.span.start as usize].to_owned()
            })
            .filter(|s| s.chars().all(|c| c == ' '))
            .unwrap_or_else(|| format!("{close_indent}    "));
        let mut text = String::new();
        for v in missing {
            text.push_str(&format!("{indent}{enum_name}::{v} => todo!(),\n"));
        }
        Some((line_start as u32, text))
    }
}
