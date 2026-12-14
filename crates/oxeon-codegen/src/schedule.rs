//! Systems' schedules and order, and conflicting access between them.

use super::*;
use oxeon_diagnostics::Span;

/// A system `plugin` adds: a function, or a closure (by id) written in
/// the `add_systems` call (`app.add_systems(Update, move || ..)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SystemKey {
    Fn(DefId),
    Closure(u32),
}

/// What a mod's `plugin` function adds, as Bevy's `App` would have it:
/// read from `plugin`, the functions it calls with the `App` (`setup(app)`,
/// `common::plugin(app)` from a dependency, `Self::setup(app)`), and the
/// plugins it adds (`app.add_plugins(MyPlugin)`, a struct's `impl Plugin`,
/// or a function), each system by its definition, so `s::tick` in a
/// module is the `tick` there.
pub(crate) struct Plan {
    /// The schedules each function is added to (`Update`, `Startup`, ...,
    /// or [`OBSERVER`]), in the order it's added to them: one added to two
    /// runs in both, and one added twice to one runs twice, as in Bevy.
    pub(crate) schedules: HashMap<SystemKey, Vec<String>>,
    /// The systems `add_systems` adds, in the order they're first added:
    /// each with the path written there (`s::tick`) and where.
    /// (A closure's path is `{closure}`.)
    pub(crate) added: Vec<(SystemKey, String, Span)>,
    /// (first, then), from `chain`, `before` and `after`.
    pub(crate) edges: Vec<(SystemKey, SystemKey)>,
    /// Functions added both as an observer and to a schedule: an observer
    /// takes `On<E>`, which no schedule gives. Each with the path and the
    /// span of the second `add_*` call.
    pub(crate) doubles: Vec<(String, Span)>,
    /// The systems `before(..)` and `after(..)` order against: each with
    /// its path, the schedule of the `add_systems` naming it, and where.
    /// One added to that schedule more than once is refused, as Bevy
    /// refuses ordering against a `SystemTypeSet` with several instances.
    pub(crate) ordered: Vec<(DefId, String, String, Span)>,
    /// Plugins `add_plugins` adds a second time (Bevy panics: "plugin was
    /// already added in application"), each with its type, the call, and
    /// whether its `is_unique` is declared but isn't a constant `false`
    /// (so it's taken as unique).
    pub(crate) twice: Vec<(String, Span, bool)>,
    /// Plugins and calls given the `App` that can't be followed before the
    /// mod runs (a `dyn Plugin`'s or a type parameter's `build`, a
    /// function pointer, a closure in a variable), each described, with
    /// where: what they add isn't known, so they're refused.
    pub(crate) not_followed: Vec<(String, Span)>,
    /// Registrations made once although Bevy could make them several
    /// times or none (under `if`, `match` or a loop; a helper called
    /// again): each message, with where.
    pub(crate) once: Vec<(String, Span)>,
    /// Closures added as systems where `plugin` can add them more than
    /// once (under a loop, in a helper called again): each message, with
    /// the closure. Refused, as one value is kept per closure while Bevy
    /// adds a system, with captures of its own, per call.
    pub(crate) repeated: Vec<(String, Span)>,
    /// The root's `plugin` function's name.
    pub(crate) plugin: Span,
}

impl Plan {
    /// The systems sorted as their order asks (the order they're added
    /// where nothing orders them), or `Err` with those in a cycle. Kahn's
    /// algorithm, taking the earliest added of those ready.
    pub(crate) fn order(&self) -> std::result::Result<Vec<SystemKey>, Vec<SystemKey>> {
        let mut left: Vec<SystemKey> = self.added.iter().map(|(d, ..)| *d).collect();
        let mut sorted = Vec::new();
        while !left.is_empty() {
            let ready = left.iter().position(|s| {
                !self
                    .edges
                    .iter()
                    .any(|(a, b)| b == s && a != s && left.contains(a))
            });
            match ready {
                Some(i) => sorted.push(left.remove(i)),
                None => return Err(left),
            }
        }
        Ok(sorted)
    }

    /// The path a system is added by (`s::tick`), for messages.
    pub(crate) fn path(&self, key: SystemKey) -> Option<&str> {
        self.added
            .iter()
            .find(|(d, ..)| *d == key)
            .map(|(_, p, _)| p.as_str())
    }
}

/// The plan of the root's `plugin` function (a function `plugin` among
/// `items`, not in a module); `None` without one.
///
/// Calls are followed in the order Rust evaluates them (a call's receiver
/// and arguments before the call), so `app.add_systems(Update, a)
/// .add_plugins(P)` adds `a` first, as Bevy does. What a call reaches is
/// the checker's: the callee's type (`Ty::FnDef`, for `setup(app)`,
/// `Self::setup(app)`, `common::plugin(app)`) or the method it resolved
/// (`self.setup(app)`); `add_plugins` follows its argument's type (a
/// struct's `impl Plugin`, a function, a tuple of these).
pub(crate) fn plan(items: &[ast::Item], res: &Resolution, types: &TypeckResults) -> Option<Plan> {
    use oxeon_syntax::visit::{self, Visitor};
    let plugin = items.iter().find_map(|i| match &i.kind {
        ast::ItemKind::Fn(f) if f.sig.name.name == "plugin" => Some(f),
        _ => None,
    })?;
    let plugin_trait = res.lang(oxeon_types::LangItem::Plugin);
    // Every function with a body, by its definition, to follow calls into
    // (methods and trait default methods too); and each type's
    // `impl Plugin`'s `build`.
    fn collect<'a>(
        items: &'a [ast::Item],
        res: &Resolution,
        plugin_trait: Option<DefId>,
        out: &mut HashMap<DefId, &'a ast::FnItem>,
        builds: &mut HashMap<DefId, DefId>,
        impls: &mut Impls,
    ) {
        let last_def = |p: &ast::Path| {
            p.segments
                .last()
                .and_then(|s| res.use_at(s.ident.span.start))
        };
        for item in items {
            let (assoc, of) = match &item.kind {
                ast::ItemKind::Fn(f) => {
                    if f.body.is_some()
                        && let Some(def) = res.def_named(&f.sig.name.name, f.sig.name.span)
                    {
                        out.insert(def, f);
                    }
                    continue;
                }
                ast::ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        collect(items, res, plugin_trait, out, builds, impls);
                    }
                    continue;
                }
                ast::ItemKind::Impl(imp) => {
                    let of = match (&imp.trait_ref, &imp.self_ty.kind) {
                        (Some(t), ast::TyKind::Path(ty)) => last_def(t).zip(last_def(ty)),
                        _ => None,
                    };
                    (&imp.items, of)
                }
                ast::ItemKind::Trait(t) => (&t.items, None),
                _ => continue,
            };
            // (trait, type) of a trait impl for a named type.
            let plugin_of = of.filter(|(t, _)| Some(*t) == plugin_trait);
            for a in assoc {
                if let ast::AssocItemKind::Fn(f) = &a.kind
                    && f.body.is_some()
                    && let Some(def) = res.def_named(&f.sig.name.name, f.sig.name.span)
                {
                    out.insert(def, f);
                    if let Some((tr, ty)) = of {
                        impls.methods.insert((tr, ty, f.sig.name.name.clone()), def);
                    }
                    if let Some((_, ty)) = plugin_of {
                        match f.sig.name.name.as_str() {
                            "build" => {
                                builds.insert(ty, def);
                            }
                            // `false` when the body is the constant
                            // `false`: Bevy lets such a plugin be added
                            // again.
                            "is_unique" => {
                                let constant_false = f.body.as_ref().is_some_and(|b| {
                                    b.stmts.len() == 1
                                        && b.tail().is_some_and(|e| {
                                            matches!(&e.kind, ExprKind::Lit(l) if l.text == "false")
                                        })
                                });
                                impls.unique.insert(ty, !constant_false);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    /// Trait impls' methods, and plugins' `is_unique`.
    #[derive(Default)]
    struct Impls {
        /// (trait, type, name): the impl's method, so a call the checker
        /// resolved to a trait's default method reaches the impl's own.
        methods: HashMap<(DefId, DefId, String), DefId>,
        /// The plugin types declaring `is_unique`: `false` where it's the
        /// constant `false` (can be added again), `true` otherwise (taken
        /// as unique).
        unique: HashMap<DefId, bool>,
    }
    let mut fns = HashMap::default();
    let mut builds = HashMap::default();
    let mut impls = Impls::default();
    collect(items, res, plugin_trait, &mut fns, &mut builds, &mut impls);

    struct Walk<'a> {
        res: &'a Resolution,
        types: &'a TypeckResults,
        fns: HashMap<DefId, &'a ast::FnItem>,
        /// Each plugin type's `build` (by the type's definition).
        builds: HashMap<DefId, DefId>,
        impls: Impls,
        /// The methods calls resolved to, by the method name's start.
        methods: HashMap<u32, DefId>,
        app: Option<DefId>,
        /// The functions followed so far (each once, so recursion ends).
        seen: std::collections::HashSet<DefId>,
        /// The plugins `add_plugins` added, by their whole type as Bevy
        /// names them (`Wrapper<u32>` and `Wrapper<bool>` are two): Bevy
        /// refuses a unique one added again.
        plugins: std::collections::HashSet<Ty>,
        /// The functions being followed, innermost last.
        stack: Vec<DefId>,
        /// The functions that register something (directly or through
        /// what they call): following one again would register it again.
        registers: std::collections::HashSet<DefId>,
        /// The `if`, `match` and loops the walk is in, innermost last.
        under: Vec<&'static str>,
        /// The closures each function adds as systems (directly or through
        /// what it calls): following one again would add them again.
        closures: HashMap<DefId, Vec<Span>>,
        /// The type `Self` is in the method being followed (`Mine` in
        /// `Mine.setup(app)`), for the calls on `self` in a trait's
        /// default method.
        self_ty: Option<DefId>,
        /// The systems `before(..)`/`after(..)` name in the `add_systems`
        /// call being read, with their paths and where: moved to
        /// [`Plan::ordered`] with its schedule.
        orders: Vec<(DefId, String, Span)>,
        plan: Plan,
    }
    impl Walk<'_> {
        /// What a path names, with the path as written.
        fn def(&self, p: &ast::Path) -> Option<(DefId, String)> {
            let last = p.segments.last()?;
            let def = self.res.use_at(last.ident.span.start)?;
            let text: Vec<&str> = p.segments.iter().map(|s| s.ident.name.as_str()).collect();
            Some((def, text.join("::")))
        }

        /// Whether `ty` is the `App` (`App`, `&mut App`).
        fn is_app(&self, ty: &Ty) -> bool {
            match ty {
                Ty::Ref(_, t) => self.is_app(t),
                Ty::Adt(def, _) => Some(*def) == self.app,
                _ => false,
            }
        }

        /// Whether `f` takes the `App` (`fn setup(app: &mut App)`,
        /// `fn f(n: u32, app: &mut App)`).
        fn takes_app(&self, f: &ast::FnItem) -> bool {
            f.sig.params.iter().any(|param| {
                let ast::TyKind::Ref {
                    mutability: ast::Mutability::Mut,
                    ty,
                    ..
                } = &param.ty.kind
                else {
                    return false;
                };
                let ast::TyKind::Path(p) = &ty.kind else {
                    return false;
                };
                p.segments.last().is_some_and(|s| {
                    let def = self.res.use_at(s.ident.span.start);
                    match (def, self.app) {
                        (Some(def), Some(app)) => def == app,
                        _ => s.ident.name == "App",
                    }
                })
            })
        }

        /// Follows `def` if it's a function with a body taking the `App`:
        /// what it adds is added. `false` when it isn't one. Each function
        /// is followed once (so recursion ends): one called again (`at`)
        /// that registers something gets a warning.
        fn follow(&mut self, def: DefId, at: Span) -> bool {
            self.follow_on(def, None, at)
        }

        /// [`Self::follow`], with `Self` as `self_ty` in a method.
        fn follow_on(&mut self, def: DefId, self_ty: Option<DefId>, at: Span) -> bool {
            let Some(&f) = self.fns.get(&def) else {
                return false;
            };
            if !self.takes_app(f) {
                return false;
            }
            if self.seen.insert(def) {
                if let Some(body) = &f.body {
                    self.stack.push(def);
                    let outer = std::mem::replace(&mut self.self_ty, self_ty);
                    self.visit_block(body);
                    self.self_ty = outer;
                    self.stack.pop();
                }
            } else if self.registers.contains(&def) {
                // Its registrations happen again: mark the callers.
                self.registers.extend(self.stack.iter().copied());
                let name = self.res.def(def).name.clone();
                let closures = self.closures.get(&def).cloned().unwrap_or_default();
                for span in closures {
                    self.repeated(format!("in `{name}`, which is called more than once"), span);
                }
                self.plan.once.push((
                    format!("`{name}` is called again, but what it adds is registered once"),
                    at,
                ));
            }
            true
        }

        /// `app.add_systems`, `add_observer` or `add_plugins` (`method`)
        /// at `at`: the functions being followed register something, and
        /// under `if`, `match` or a loop it's registered once anyway.
        fn registered(&mut self, method: &str, at: Span) {
            self.registers.extend(self.stack.iter().copied());
            if let Some(&under) = self.under.last() {
                let how = match under {
                    "if" | "match" => "whatever the condition",
                    _ => "however often the loop runs",
                };
                self.plan.once.push((
                    format!("`{method}` under `{under}` is registered once, {how}"),
                    at,
                ));
            }
        }

        /// The closure system at `span` can be added more than once
        /// (`where_`): refused, once per closure.
        fn repeated(&mut self, where_: String, span: Span) {
            if self.plan.repeated.iter().any(|(_, s)| *s == span) {
                return;
            }
            self.plan.repeated.push((
                format!("this closure is added as a system {where_}, but Oxeon reads `plugin`'s registrations once, before the mod runs, keeping one value of its captures, while Bevy adds one system per call, each with captures of its own"),
                span,
            ));
        }

        /// `app.add_plugins(..)`: each plugin `ty` holds, in order, by its
        /// type; `at` is the call.
        fn add_plugins(&mut self, ty: &Ty, at: Span) {
            match ty {
                Ty::Unit => {}
                Ty::Tuple(tys) => tys.iter().for_each(|t| self.add_plugins(t, at)),
                // Its body is walked as the call's argument.
                Ty::Closure(..) => {}
                Ty::FnDef(def, _) | Ty::Adt(def, _) => {
                    let build = match ty {
                        Ty::Adt(..) => self.builds.get(def).copied(),
                        _ => Some(*def),
                    };
                    // Bevy's `is_unique` is `true` unless the impl says
                    // `false`; a function plugin is unique.
                    let unique = match ty {
                        Ty::Adt(..) => self.impls.unique.get(def).copied(),
                        _ => None,
                    };
                    if !self.plugins.insert(ty.clone()) && unique != Some(false) {
                        self.plan
                            .twice
                            .push((ty.display(self.res), at, unique == Some(true)));
                    }
                    if !build.is_some_and(|b| self.follow(b, at)) {
                        self.not_followed(
                            format!("`add_plugins` with a `{}`", ty.display(self.res)),
                            at,
                        );
                    }
                }
                _ => self.not_followed(
                    format!("`add_plugins` with a `{}`", ty.display(self.res)),
                    at,
                ),
            }
        }

        fn not_followed(&mut self, what: String, at: Span) {
            self.plan.not_followed.push((what, at));
        }

        /// The systems in `e`, recording how its methods order them.
        fn group(&mut self, e: &ast::Expr) -> Vec<SystemKey> {
            match &e.kind {
                ExprKind::Path(p) => {
                    let Some((def, path)) = self.def(p) else {
                        return Vec::new();
                    };
                    let key = SystemKey::Fn(def);
                    if !self.plan.added.iter().any(|(d, ..)| *d == key) {
                        self.plan.added.push((key, path, e.span));
                    }
                    vec![key]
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
                        let parts: Vec<Vec<SystemKey>> = match &receiver.kind {
                            ExprKind::Tuple(es) => es.iter().map(|e| self.group(e)).collect(),
                            _ => vec![self.group(receiver)],
                        };
                        for pair in parts.windows(2) {
                            for a in &pair[0] {
                                for b in &pair[1] {
                                    self.plan.edges.push((*a, *b));
                                }
                            }
                        }
                        parts.concat()
                    }
                    "before" | "after" => {
                        let group = self.group(receiver);
                        let mut others = Vec::new();
                        for a in args {
                            self.names_in(a, &mut others);
                        }
                        self.orders.extend(others.iter().cloned());
                        let others: Vec<SystemKey> =
                            others.into_iter().map(|(d, ..)| SystemKey::Fn(d)).collect();
                        for g in &group {
                            for o in &others {
                                let edge = if method.name == "before" {
                                    (*g, *o)
                                } else {
                                    (*o, *g)
                                };
                                self.plan.edges.push(edge);
                            }
                        }
                        group
                    }
                    // `run_if`, `in_set`, ...: the systems are the receiver.
                    _ => self.group(receiver),
                },
                // Each closure its own system (its captures its own), as
                // in Bevy.
                ExprKind::Closure(_) => match self.types.expr_types.get(&e.span) {
                    Some(Ty::Closure(id, _)) => {
                        let key = SystemKey::Closure(*id);
                        if !self.plan.added.iter().any(|(d, ..)| *d == key) {
                            self.plan.added.push((key, "{closure}".to_owned(), e.span));
                        }
                        vec![key]
                    }
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            }
        }

        /// The systems named in `before(..)` and `after(..)`.
        fn names_in(&self, e: &ast::Expr, out: &mut Vec<(DefId, String, Span)>) {
            match &e.kind {
                ExprKind::Path(p) => out.extend(self.def(p).map(|(d, path)| (d, path, e.span))),
                ExprKind::Tuple(es) => es.iter().for_each(|e| self.names_in(e, out)),
                ExprKind::Paren(e) => self.names_in(e, out),
                _ => {}
            }
        }
    }
    impl Visitor for Walk<'_> {
        fn visit_expr(&mut self, e: &ast::Expr) {
            // What a call's receiver and arguments add comes first; what
            // an `if`, `match` or loop holds is registered once whatever
            // the condition.
            let under = match &e.kind {
                ExprKind::If { .. } => Some("if"),
                ExprKind::Match { .. } => Some("match"),
                ExprKind::While { .. } => Some("while"),
                ExprKind::For { .. } => Some("for"),
                ExprKind::Loop { .. } => Some("loop"),
                _ => None,
            };
            self.under.extend(under);
            visit::walk_expr(self, e);
            if under.is_some() {
                self.under.pop();
            }
            if let ExprKind::MethodCall {
                receiver, method, ..
            } = &e.kind
                && matches!(
                    method.name.as_str(),
                    "add_systems" | "add_observer" | "add_plugins"
                )
                && self
                    .types
                    .expr_types
                    .get(&receiver.span)
                    .is_some_and(|t| self.is_app(t))
            {
                self.registered(&method.name, e.span);
            }
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "add_systems"
                && let [schedule, systems] = args.as_slice()
                && let ExprKind::Path(p) = &schedule.kind
                && let Some(schedule) = p.segments.last()
            {
                let looped = self
                    .under
                    .iter()
                    .rev()
                    .find(|u| matches!(**u, "while" | "for" | "loop"))
                    .copied();
                for def in self.group(systems) {
                    // A closure: one value of its captures is kept, so it
                    // may be added once only.
                    if let SystemKey::Closure(_) = def
                        && let Some(&(.., span)) = self.plan.added.iter().find(|(d, ..)| *d == def)
                    {
                        for f in &self.stack {
                            self.closures.entry(*f).or_default().push(span);
                        }
                        if let Some(looped) = looped {
                            self.repeated(format!("under `{looped}`"), span);
                            // The error says it instead of the warning.
                            self.plan.once.retain(|(_, s)| *s != e.span);
                        }
                    }
                    let path = self.plan.path(def).unwrap_or_default().to_owned();
                    let added = self.plan.schedules.entry(def).or_default();
                    if added.iter().any(|s| s == OBSERVER) {
                        self.plan.doubles.push((path, e.span));
                    }
                    // Added again, it runs again, as another system (with
                    // `Local`s of its own), as in Bevy.
                    added.push(schedule.ident.name.clone());
                }
                for (def, path, span) in std::mem::take(&mut self.orders) {
                    self.plan
                        .ordered
                        .push((def, path, schedule.ident.name.clone(), span));
                }
            }
            // `app.add_observer(on_hit)`: run when its event is triggered.
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "add_observer"
                && let [observer] = args.as_slice()
                && let ExprKind::Path(p) = &observer.kind
                && let Some((def, path)) = self.def(p)
            {
                let added = self.plan.schedules.entry(SystemKey::Fn(def)).or_default();
                if added.iter().any(|s| s != OBSERVER) {
                    self.plan.doubles.push((path, e.span));
                }
                // Added again, it's another observer (with `Local`s of its
                // own), as in Bevy.
                added.push(OBSERVER.to_owned());
            }
            // `app.add_plugins(MyPlugin)`, `(A, common::plugin)`: each
            // built now, in order, as Bevy does.
            if let ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } = &e.kind
                && method.name == "add_plugins"
                && let [plugins] = args.as_slice()
                && self
                    .types
                    .expr_types
                    .get(&receiver.span)
                    .is_some_and(|t| self.is_app(t))
            {
                if let Some(ty) = self.types.expr_types.get(&plugins.span) {
                    let ty = ty.clone();
                    self.add_plugins(&ty, e.span);
                }
                return;
            }
            // `setup(app)`, `common::plugin(app)`, `Self::setup(app)`,
            // `f(n, app)`, `self.setup(app)`, `MyPlugin.build(app)`: what
            // it adds is added. Wherever the call is (under `if`, `match`
            // or in a loop: it's followed as if it always ran), and each
            // function once.
            let (callee, args, this): (Option<DefId>, Vec<&ast::Expr>, Option<&ast::Expr>) =
                match &e.kind {
                    ExprKind::Call { func, args } => {
                        let def = match self.types.expr_types.get(&func.span) {
                            Some(Ty::FnDef(def, _)) => Some(*def),
                            _ => match &func.kind {
                                ExprKind::Path(p) => self.def(p).map(|(d, _)| d),
                                _ => None,
                            },
                        };
                        (def, args.iter().collect(), args.first())
                    }
                    ExprKind::MethodCall {
                        receiver,
                        method,
                        args,
                        ..
                    } => (
                        self.methods.get(&method.span.start).copied(),
                        args.iter().collect(),
                        Some(&**receiver),
                    ),
                    _ => return,
                };
            // The receiver's type (or the first argument's), with `Self`
            // in a default method as the type it's followed for.
            let mut this_ty = this.and_then(|t| self.types.expr_types.get(&t.span));
            while let Some(Ty::Ref(_, t)) = this_ty {
                this_ty = Some(t);
            }
            let this_ty = match this_ty {
                Some(Ty::Adt(ty, _)) => Some(*ty),
                Some(Ty::Param(_)) => self.self_ty,
                _ => None,
            };
            // A trait's method the impl overrides (`self.more(app)` in a
            // default method, resolved to the trait's `more`): the impl's,
            // as Rust calls it.
            let callee = callee.map(|def| {
                let d = self.res.def(def);
                match (d.parent, this_ty) {
                    (Some(tr), Some(ty)) => self
                        .impls
                        .methods
                        .get(&(tr, ty, d.name.clone()))
                        .copied()
                        .unwrap_or(def),
                    _ => def,
                }
            });
            // `Self` is the receiver's type only in a trait's own (default)
            // method.
            let in_trait = |def: DefId| {
                self.res
                    .def(def)
                    .parent
                    .is_some_and(|p| self.res.def(p).kind == DefKind::Trait)
            };
            let self_ty = this_ty.filter(|_| callee.is_some_and(in_trait));
            if callee.is_some_and(|def| self.follow_on(def, self_ty, e.span)) {
                return;
            }
            // The `App`'s own methods called by path
            // (`App::insert_resource(app, ..)`) add none of the mod's
            // systems; those that would are refused below.
            if let Some(def) = callee
                && self.res.def(def).parent.is_some()
                && self.res.def(def).parent == self.app
                && !matches!(
                    self.res.def(def).name.as_str(),
                    "add_systems" | "add_observer" | "add_plugins"
                )
            {
                return;
            }
            // The `App` given to something not followed: a `dyn Plugin`'s
            // or a type parameter's `build`, a function pointer, a closure
            // held in a variable.
            let given_app = args.iter().any(|a| {
                self.types
                    .expr_types
                    .get(&a.span)
                    .is_some_and(|t| self.is_app(t))
            });
            if given_app {
                let what = match (&e.kind, callee) {
                    (
                        ExprKind::MethodCall {
                            receiver, method, ..
                        },
                        _,
                    ) => {
                        let on = self
                            .types
                            .expr_types
                            .get(&receiver.span)
                            .map(|t| t.display(self.res))
                            .unwrap_or_default();
                        format!("`{}` on a `{on}`", method.name)
                    }
                    (_, Some(def)) => format!("`{}`", self.res.def(def).name),
                    (ExprKind::Call { func, .. }, None) => {
                        let ty = self
                            .types
                            .expr_types
                            .get(&func.span)
                            .map(|t| t.display(self.res))
                            .unwrap_or_default();
                        format!("a call through a `{ty}`")
                    }
                    _ => return,
                };
                self.not_followed(format!("{what}, given the `App`,"), e.span);
            }
        }
    }
    let plugin_def = res.def_named(&plugin.sig.name.name, plugin.sig.name.span);
    let methods = types
        .member_refs
        .iter()
        .map(|r| (r.span.start, r.def))
        .collect();
    let mut walk = Walk {
        res,
        types,
        fns,
        builds,
        impls,
        methods,
        app: res.lang(oxeon_types::LangItem::App),
        seen: plugin_def.into_iter().collect(),
        plugins: Default::default(),
        stack: Vec::new(),
        registers: Default::default(),
        under: Vec::new(),
        closures: HashMap::default(),
        self_ty: None,
        orders: Vec::new(),
        plan: Plan {
            schedules: HashMap::default(),
            added: Vec::new(),
            edges: Vec::new(),
            doubles: Vec::new(),
            ordered: Vec::new(),
            twice: Vec::new(),
            not_followed: Vec::new(),
            once: Vec::new(),
            repeated: Vec::new(),
            plugin: plugin.sig.name.span,
        },
    };
    walk.visit_block(plugin.body.as_ref()?);
    Some(walk.plan)
}

/// The functions a system observes one entity with
/// (`commands.entity(e).observe(on_hit)`), anywhere in `items`: each runs
/// as an observer, [`ENTITY_OBSERVER`], when the host's `observe` asks.
/// Found by the method's name and a path to a function, as the plan reads
/// `add_observer`.
pub(crate) fn observed(items: &[ast::Item], res: &Resolution) -> HashSet<DefId> {
    use oxeon_syntax::visit::{self, Visitor};
    struct Walk<'a> {
        res: &'a Resolution,
        found: HashSet<DefId>,
    }
    impl Visitor for Walk<'_> {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "observe"
                && let [observer] = args.as_slice()
                && let ExprKind::Path(p) = &observer.kind
                && let Some(last) = p.segments.last()
                && let Some(def) = self.res.use_at(last.ident.span.start)
                && self.res.def(def).kind == DefKind::Function
            {
                self.found.insert(def);
            }
            visit::walk_expr(self, e);
        }
    }
    let mut walk = Walk {
        res,
        found: HashSet::default(),
    };
    for item in items {
        walk.visit_item(item);
    }
    walk.found
}

/// What the compiler refuses in what `plugin` adds: functions added both
/// as an observer and to a schedule (see [`Plan::doubles`]), ordering
/// against a function added to its schedule more than once
/// ([`Plan::ordered`]), plugins added
/// twice ([`Plan::twice`]), the `App` given to what can't be followed
/// ([`Plan::not_followed`]), and closures added as systems more than once
/// ([`Plan::repeated`]); and warnings for registrations made once
/// where Bevy could make them several times ([`Plan::once`]).
pub fn plan_errors(
    items: &[ast::Item],
    res: &Resolution,
    types: &TypeckResults,
) -> Vec<Diagnostic> {
    let Some(plan) = plan(items, res, types) else {
        return Vec::new();
    };
    let ambiguous = plan
        .ordered
        .iter()
        .filter(|(def, _, schedule, _)| {
            plan.schedules
                .get(&SystemKey::Fn(*def))
                .is_some_and(|s| s.iter().filter(|s| *s == schedule).count() > 1)
        })
        .map(|(_, name, schedule, span)| {
            Diagnostic::error(
                format!("`{name}` is added to `{schedule}` more than once, so it can't be ordered against, as Bevy refuses (\"Tried to order against `SystemTypeSet` in a schedule that has more than one instance\")"),
                *span,
            )
            .with_help(format!("add `{name}` to `{schedule}` once, or order each instance where it's added (`({name}, ..).chain()`)"))
        })
        .collect::<Vec<_>>();
    let doubles = plan.doubles.into_iter().map(|(name, span)| {
        Diagnostic::error(
            format!("`{name}` is added both as an observer and to a schedule"),
            span,
        )
        .with_help("an observer takes `On<E>` and runs when its event is triggered; a system runs in a schedule: write another function for one of them")
    });
    let twice = plan.twice.into_iter().map(|(name, span, unclear)| {
        let why = if unclear {
            " (its `is_unique` isn't a constant `false`, so it's taken as unique)"
        } else {
            ""
        };
        Diagnostic::error(
            format!("`{name}` is added twice: Bevy refuses a plugin already added (`plugin was already added in application`){why}"),
            span,
        )
        .with_help("add each plugin once, or return `false` from its `is_unique`")
    });
    let not_followed = plan.not_followed.into_iter().map(|(what, span)| {
        Diagnostic::error(
            format!("{what} can't be followed before the mod runs, so what it adds isn't known"),
            span,
        )
        .with_help("add the plugin by its name (`app.add_plugins(MyPlugin)`) or call the function that adds it (`setup(app)`)")
    });
    let repeated = plan.repeated.into_iter().map(|(message, span)| {
        Diagnostic::error(message, span)
            .with_help("add it where it runs once: outside loops, in a helper called once (making each call's registrations as Bevy does is planned: the roadmap's `plugin_registered_once` item)")
    });
    let once = plan.once.into_iter().map(|(message, span)| {
        Diagnostic::warning(message, span)
            .with_code("plugin_registered_once")
            .with_help("what `plugin` adds is read before the mod runs, so each registration is made once; Bevy would make it each time the call runs")
    });
    doubles
        .chain(ambiguous)
        .chain(twice)
        .chain(not_followed)
        .chain(repeated)
        .chain(once)
        .collect()
}

/// The functions in a dependency (in the module of the program's
/// dependencies, `#[oxeon_extern(..)]`): where that module is.
pub(crate) fn dependencies(items: &[ast::Item]) -> Option<Span> {
    items.iter().find_map(|i| {
        let extern_ = i.attrs.iter().any(|a| {
            a.path
                .segments
                .last()
                .is_some_and(|s| s.ident.name == "oxeon_extern")
        });
        (matches!(i.kind, ast::ItemKind::Mod(_)) && extern_).then_some(i.span)
    })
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
    s.params.iter().flat_map(param_uses).collect()
}

/// What one system parameter uses (see [`uses`]). A query's
/// `Changed<T>`/`Added<T>` read `T` (its change ticks), as Bevy counts
/// them.
fn param_uses(p: &SystemParam) -> Vec<Use<'_>> {
    let mut out = Vec::new();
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
            for ty in changed.iter().chain(added) {
                out.push(Use {
                    data: format!("`{ty}`"),
                    writes: false,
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
        SystemParam::Commands
        | SystemParam::On { .. }
        | SystemParam::Captures { .. }
        | SystemParam::Local { .. } => {}
    }
    out
}

/// Whether `x` and `y` may reach the same data at once, one of them
/// changing it, as Bevy judges it: queries one of which has a `With<A>`
/// (or `&A`, `Changed<A>`, ..) the other has `Without<A>` of never meet.
fn conflict(x: &Use, y: &Use) -> bool {
    let disjoint = x.with.iter().any(|w| y.without.contains(w))
        || y.with.iter().any(|w| x.without.contains(w));
    x.data == y.data && (x.writes || y.writes) && !disjoint
}

/// Why Bevy would refuse a system (or observer) taking `params`, named
/// `names` (one each): two of them reach the same data, one changing it,
/// or one query names a component twice, one of them `&mut`. rustc
/// accepts it, but Bevy panics when it starts the system (error[B0001]
/// for queries, B0002 for resources and messages), so it's refused
/// before it can reach the game.
pub(crate) fn param_conflict(params: &[SystemParam], names: &[String]) -> Option<String> {
    let name = |i: usize| names.get(i).map_or("_", String::as_str);
    for (i, p) in params.iter().enumerate() {
        let SystemParam::Query { components, .. } = p else {
            continue;
        };
        for (j, c) in components.iter().enumerate() {
            if c.ty != "Entity"
                && components[..j]
                    .iter()
                    .any(|d| d.ty == c.ty && (d.mutable || c.mutable))
            {
                let item = format!("&{}{}", if c.mutable { "mut " } else { "" }, c.ty);
                return Some(crate::names::shown(&format!(
                    "takes `{}`, a query whose `{item}` conflicts with a previous access in this query, which Bevy refuses (it panics when the system starts): query `{}` once",
                    name(i),
                    c.ty
                )));
            }
        }
    }
    let uses: Vec<Vec<Use>> = params.iter().map(param_uses).collect();
    for j in 0..params.len() {
        for i in 0..j {
            let Some(x) = uses[j]
                .iter()
                .find(|y| uses[i].iter().any(|x| conflict(x, y)))
            else {
                continue;
            };
            let queries = matches!(params[i], SystemParam::Query { .. })
                && matches!(params[j], SystemParam::Query { .. });
            let (code, help) = if queries {
                (
                    "B0001",
                    "add `Without<T>` to one so the queries are disjoint, or merge them into one query",
                )
            } else {
                ("B0002", "take it once")
            };
            return Some(crate::names::shown(&format!(
                "takes `{a}` and `{b}`, which Bevy refuses together (error[{code}], a panic when the system starts): `{b}` uses {data} in a way that conflicts with `{a}`; {help}",
                a = name(i),
                b = name(j),
                data = x.data,
            )));
        }
    }
    None
}

/// Warnings for two systems in the same schedule that use the same data,
/// one of them changing it, with no order between them: Bevy may run them
/// in either order (Bevy's "system order ambiguity"). `added` gives each
/// system (by its export name) as `plugin` adds it: the path written
/// there, and where.
pub(crate) fn ambiguities(
    systems: &[SystemInfo],
    added: &HashMap<String, (String, Span)>,
    chained: &std::collections::HashSet<&str>,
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
                || (a.name == b.name && chained.contains(a.name.as_str()))
            {
                continue;
            }
            let (ua, ub) = (uses(a), uses(b));
            let mut shared: Vec<(String, Option<&str>)> = Vec::new();
            for x in &ua {
                for y in &ub {
                    if !conflict(x, y) {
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
            let (Some((path_a, span_a)), Some((path_b, span_b))) =
                (added.get(&a.name), added.get(&b.name))
            else {
                continue;
            };
            let (first, second, span, other) = if span_a.start <= span_b.start {
                (path_a, path_b, *span_b, *span_a)
            } else {
                (path_b, path_a, *span_a, *span_b)
            };
            let what: Vec<String> = shared
                .iter()
                .map(|(data, changer)| match changer {
                    Some(c) => {
                        let c = added.get(*c).map_or(*c, |(p, _)| p.as_str());
                        format!("{data} (`{c}` changes it)")
                    }
                    None => format!("{data} (both change it)"),
                })
                .collect();
            let warning = Diagnostic::warning(
                crate::names::shown(&format!(
                    "`{first}` and `{second}` may run in either order: both use {}",
                    what.join(", ")
                )),
                span,
            )
            .with_note("as in Bevy, systems with no order between them may run in either order, or at the same time")
            .with_code("system_order_ambiguity");
            // A function added twice is two systems, which Bevy reports
            // too; only `chain` orders them.
            out.push(if a.name == b.name {
                warning.with_help(format!("order them: `({first}, {first}).chain()`, or add `{first}` once"))
            } else {
                warning
                    .with_label(other, format!("`{first}` is added here"))
                    .with_help(format!(
                        "order them: `({first}, {second}).chain()`, `{first}.before({second})` or `{second}.before({first})`"
                    ))
            });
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
