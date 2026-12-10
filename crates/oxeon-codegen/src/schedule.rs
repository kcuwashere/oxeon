//! Systems' schedules and order, and conflicting access between them.

use super::*;

/// Which schedule the mod's `plugin` function adds each system to, from
/// calls like `app.add_systems(Update, (a, b).chain())`. `None` if there's
/// no `plugin` function.
pub(crate) fn schedules(items: &[ast::Item], _res: &Resolution) -> Option<HashMap<String, String>> {
    scan(items).map(|(map, _)| map)
}

/// Functions `plugin` adds both as an observer and to a schedule (or as an
/// observer twice over with a schedule): one registration would replace
/// the other, so the mod is refused. Each with the span of the second
/// `add_*` call.
pub fn double_registrations(items: &[ast::Item]) -> Vec<(String, oxeon_diagnostics::Span)> {
    scan(items).map(|(_, c)| c).unwrap_or_default()
}

type Scan = (
    HashMap<String, String>,
    Vec<(String, oxeon_diagnostics::Span)>,
);

fn scan(items: &[ast::Item]) -> Option<Scan> {
    use oxeon_syntax::visit::{self, Visitor};
    let plugin = items.iter().find_map(|i| match &i.kind {
        ast::ItemKind::Fn(f) if f.sig.name.name == "plugin" => f.body.as_ref(),
        _ => None,
    })?;
    struct AddSystems(
        HashMap<String, String>,
        Vec<(String, oxeon_diagnostics::Span)>,
    );
    fn names(e: &ast::Expr, out: &mut Vec<String>) {
        match &e.kind {
            ExprKind::Path(p) => out.extend(p.segments.last().map(|s| s.ident.name.clone())),
            ExprKind::Tuple(es) => es.iter().for_each(|e| names(e, out)),
            // `(a, b).chain()`, `a.run_if(..)`: the systems are the receiver.
            ExprKind::MethodCall { receiver, .. } => names(receiver, out),
            ExprKind::Paren(e) => names(e, out),
            _ => {}
        }
    }
    impl Visitor for AddSystems {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "add_systems"
                && let [schedule, systems] = args.as_slice()
                && let ExprKind::Path(p) = &schedule.kind
                && let Some(schedule) = p.segments.last()
            {
                let mut found = Vec::new();
                names(systems, &mut found);
                for name in found {
                    if self.0.get(&name).is_some_and(|s| s == OBSERVER) {
                        self.1.push((name.clone(), e.span));
                    }
                    self.0.insert(name, schedule.ident.name.clone());
                }
            }
            // `app.add_observer(on_hit)`: run when its event is triggered.
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "add_observer"
                && let [observer] = args.as_slice()
                && let ExprKind::Path(p) = &observer.kind
                && let Some(name) = p.segments.last()
            {
                if self.0.get(&name.ident.name).is_some_and(|s| s != OBSERVER) {
                    self.1.push((name.ident.name.clone(), e.span));
                }
                self.0.insert(name.ident.name.clone(), OBSERVER.to_owned());
            }
            visit::walk_expr(self, e);
        }
    }
    let mut v = AddSystems(HashMap::default(), Vec::new());
    v.visit_block(plugin);
    Some((v.0, v.1))
}

/// How a mod's `plugin` function orders its systems, as Bevy orders them:
/// `(a, b).chain()` runs `a` before `b`, `a.before(b)` and `a.after(b)`
/// likewise. The systems sorted to fit (the order they're added where
/// nothing orders them), and the (first, then) pairs. `Err` with the
/// systems in a cycle, and the `plugin` function's name; `None` without a
/// `plugin`.
#[allow(clippy::type_complexity)]
pub(crate) fn system_order(
    items: &[ast::Item],
) -> Option<
    std::result::Result<
        (
            Vec<String>,
            Vec<(String, String)>,
            HashMap<String, oxeon_diagnostics::Span>,
        ),
        (Vec<String>, oxeon_diagnostics::Span),
    >,
> {
    use oxeon_syntax::visit::{self, Visitor};
    let plugin = items.iter().find_map(|i| match &i.kind {
        ast::ItemKind::Fn(f) if f.sig.name.name == "plugin" => Some(f),
        _ => None,
    })?;
    #[derive(Default)]
    struct Order {
        /// Each system, in the order it's added.
        added: Vec<String>,
        /// (first, then).
        edges: Vec<(String, String)>,
        /// Where each is first added.
        spans: HashMap<String, oxeon_diagnostics::Span>,
    }
    impl Order {
        /// The systems in `e`, recording how its methods order them.
        fn group(&mut self, e: &ast::Expr) -> Vec<String> {
            match &e.kind {
                ExprKind::Path(p) => {
                    let name = p.segments.last().map(|s| s.ident.name.clone());
                    if let Some(name) = &name
                        && !self.added.contains(name)
                    {
                        self.added.push(name.clone());
                        self.spans.insert(name.clone(), e.span);
                    }
                    name.into_iter().collect()
                }
                ExprKind::Paren(e) => self.group(e),
                ExprKind::Tuple(es) => es.iter().flat_map(|e| self.group(e)).collect(),
                ExprKind::MethodCall {
                    receiver,
                    method,
                    args,
                    ..
                } => match method.name.as_str() {
                    "chain" => {
                        let parts: Vec<Vec<String>> = match &receiver.kind {
                            ExprKind::Tuple(es) => es.iter().map(|e| self.group(e)).collect(),
                            _ => vec![self.group(receiver)],
                        };
                        for pair in parts.windows(2) {
                            for a in &pair[0] {
                                for b in &pair[1] {
                                    self.edges.push((a.clone(), b.clone()));
                                }
                            }
                        }
                        parts.concat()
                    }
                    "before" | "after" => {
                        let group = self.group(receiver);
                        let mut others = Vec::new();
                        for a in args {
                            names_in(a, &mut others);
                        }
                        for g in &group {
                            for o in &others {
                                let edge = if method.name == "before" {
                                    (g.clone(), o.clone())
                                } else {
                                    (o.clone(), g.clone())
                                };
                                self.edges.push(edge);
                            }
                        }
                        group
                    }
                    // `run_if`, `in_set`, ...: the systems are the receiver.
                    _ => self.group(receiver),
                },
                _ => Vec::new(),
            }
        }
    }
    fn names_in(e: &ast::Expr, out: &mut Vec<String>) {
        match &e.kind {
            ExprKind::Path(p) => out.extend(p.segments.last().map(|s| s.ident.name.clone())),
            ExprKind::Tuple(es) => es.iter().for_each(|e| names_in(e, out)),
            ExprKind::Paren(e) => names_in(e, out),
            _ => {}
        }
    }
    impl Visitor for Order {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "add_systems"
                && let [_, systems] = args.as_slice()
            {
                self.group(systems);
            }
            visit::walk_expr(self, e);
        }
    }
    let mut order = Order::default();
    order.visit_block(plugin.body.as_ref()?);
    // Kahn's algorithm, taking the earliest added of those ready.
    let mut left = order.added.clone();
    let mut sorted = Vec::new();
    while !left.is_empty() {
        let ready = left.iter().position(|s| {
            !order
                .edges
                .iter()
                .any(|(a, b)| b == s && a != s && left.contains(a))
        });
        match ready {
            Some(i) => sorted.push(left.remove(i)),
            None => return Some(Err((left, plugin.sig.name.span))),
        }
    }
    Some(Ok((sorted, order.edges, order.spans)))
}

/// What a system parameter uses, to find systems that conflict as Bevy
/// does: the data, whether it's changed, and the query's filters.
pub(crate) struct Use<'a> {
    pub(crate) data: String,
    pub(crate) writes: bool,
    pub(crate) with: Vec<&'a str>,
    pub(crate) without: Vec<&'a str>,
}

pub(crate) fn uses(s: &SystemInfo) -> Vec<Use<'_>> {
    let mut out = Vec::new();
    for p in &s.params {
        match p {
            SystemParam::Query {
                components,
                with,
                without,
                changed,
                added,
                ..
            } => {
                let has: Vec<&str> = components
                    .iter()
                    .filter(|c| c.ty != "Entity")
                    .map(|c| c.ty.as_str())
                    .chain(with.iter().chain(changed).chain(added).map(String::as_str))
                    .collect();
                for c in components.iter().filter(|c| c.ty != "Entity") {
                    out.push(Use {
                        data: format!("`{}`", c.ty),
                        writes: c.mutable,
                        with: has.clone(),
                        without: without.iter().map(String::as_str).collect(),
                    });
                }
            }
            SystemParam::Res { ty, mutable } => out.push(Use {
                data: format!("the resource `{ty}`"),
                writes: *mutable,
                with: Vec::new(),
                without: Vec::new(),
            }),
            SystemParam::Messages { ty, .. } => out.push(Use {
                data: format!("`{ty}` messages"),
                writes: false,
                with: Vec::new(),
                without: Vec::new(),
            }),
            SystemParam::MessageWriter { ty } => out.push(Use {
                data: format!("`{ty}` messages"),
                writes: true,
                with: Vec::new(),
                without: Vec::new(),
            }),
            SystemParam::Commands | SystemParam::On { .. } => {}
        }
    }
    out
}

/// Warnings for two systems in the same schedule that use the same data,
/// one of them changing it, with no order between them: Bevy may run them
/// in either order (Bevy's "system order ambiguity").
pub(crate) fn ambiguities(
    systems: &[SystemInfo],
    spans: &HashMap<String, oxeon_diagnostics::Span>,
) -> Vec<Diagnostic> {
    // Whether `a` runs after `b`, through any chain of `after`.
    let after = |a: &str, b: &str| -> bool {
        let mut todo = vec![a];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = todo.pop() {
            let Some(s) = systems.iter().find(|s| s.name == n) else {
                continue;
            };
            for first in &s.after {
                if first == b {
                    return true;
                }
                if seen.insert(first.as_str()) {
                    todo.push(first);
                }
            }
        }
        false
    };
    let mut out = Vec::new();
    for (i, a) in systems.iter().enumerate() {
        for b in &systems[i + 1..] {
            // `Startup` systems run one at a time, in order, when the mod
            // loads.
            let (Some(sa), Some(sb)) = (&a.schedule, &b.schedule) else {
                continue;
            };
            if sa != sb
                || sa == "Startup"
                || sa == OBSERVER
                || after(&a.name, &b.name)
                || after(&b.name, &a.name)
            {
                continue;
            }
            let (ua, ub) = (uses(a), uses(b));
            let mut shared: Vec<(String, Option<&str>)> = Vec::new();
            for x in &ua {
                for y in &ub {
                    let disjoint = x.with.iter().any(|w| y.without.contains(w))
                        || y.with.iter().any(|w| x.without.contains(w));
                    if x.data != y.data || !(x.writes || y.writes) || disjoint {
                        continue;
                    }
                    let changer = match (x.writes, y.writes) {
                        (true, true) => None,
                        (true, false) => Some(a.name.as_str()),
                        _ => Some(b.name.as_str()),
                    };
                    if !shared.iter().any(|(d, _)| *d == x.data) {
                        shared.push((x.data.clone(), changer));
                    }
                }
            }
            if shared.is_empty() {
                continue;
            }
            let (Some(&span_a), Some(&span_b)) = (spans.get(&a.name), spans.get(&b.name)) else {
                continue;
            };
            let (first, second, span, other) = if span_a.start <= span_b.start {
                (&a.name, &b.name, span_b, span_a)
            } else {
                (&b.name, &a.name, span_a, span_b)
            };
            let what: Vec<String> = shared
                .iter()
                .map(|(data, changer)| match changer {
                    Some(c) => format!("{data} (`{c}` changes it)"),
                    None => format!("{data} (both change it)"),
                })
                .collect();
            out.push(
                Diagnostic::warning(
                    format!(
                        "`{first}` and `{second}` may run in either order: both use {}",
                        what.join(", ")
                    ),
                    span,
                )
                .with_label(other, format!("`{first}` is added here"))
                .with_note("as in Bevy, systems with no order between them may run in either order, or at the same time")
                .with_help(format!(
                    "order them: `({first}, {second}).chain()`, `{first}.before({second})` or `{second}.before({first})`"
                ))
                .with_code("system_order_ambiguity"),
            );
        }
    }
    out
}

/// Notes for functions skipped before compiling (methods, generics, ...).
pub(crate) fn unsupported_signatures(
    items: &[ast::Item],
    res: &Resolution,
    types: &TypeckResults,
    layouts: &Layouts,
    lcx: &LayoutCx,
    candidates: &[Candidate],
) -> Vec<Diagnostic> {
    let mut notes = Vec::new();
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(f) if f.body.is_some() => {
                let Some(def) = def_named(res, &f.sig.name) else {
                    continue;
                };
                if candidates.iter().any(|c| c.def == def) || !f.sig.generics.params.is_empty() {
                    continue;
                }
                if let Err(reason) = candidate(f, "", res, types, layouts, lcx, &HashMap::default())
                {
                    notes.push(Diagnostic::note(
                        format!(
                            "`{}` isn't compiled to WebAssembly yet: it {reason}",
                            f.sig.name.name
                        ),
                        f.sig.name.span,
                    ));
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    notes.extend(unsupported_signatures(
                        items, res, types, layouts, lcx, candidates,
                    ));
                }
            }
            _ => {}
        }
    }
    notes
}
