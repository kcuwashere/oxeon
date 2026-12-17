//! What closures capture: the places a body uses (`p.a`), as Rust does
//! since edition 2021 (RFC 2229).
//!
//! Runs once a function's types are known ([`FnCx::analyze_captures`]), on
//! its closures from the innermost out: [`PlaceUses`] walks a body for each
//! place it uses and how (rustc's `ExprUseVisitor`), and [`min_captures`]
//! makes the captures of them (rustc's `upvar.rs`, whose steps and names
//! this follows).
//!
//! The lowering checks each place it makes against the captures: one no
//! capture covers is refused, so what this gets wrong is an error, never a
//! wrong program.

use super::*;

/// How a place is used, weakest first: the strongest use decides how it's
/// captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Use {
    Ref,
    /// Changed through a `&mut` the capture stops before: a mutable borrow
    /// of the reference, which needn't be declared `mut`.
    Unique,
    Mut,
    Move,
}

impl Use {
    fn borrow(mutable: bool) -> Use {
        if mutable { Use::Mut } else { Use::Ref }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum StepKind {
    Deref,
    /// A field, with its position in the declaration.
    Field(String, usize),
    /// An enum with one variant, seen as that variant.
    Variant(DefId),
    /// An element (or a subslice): what it's in is captured whole.
    Index,
}

#[derive(Debug, Clone)]
struct Step {
    kind: StepKind,
    /// The type of the place after this step.
    ty: Ty,
}

/// A variable from outside the closure, and the way from it to what's used.
#[derive(Debug, Clone)]
struct Used {
    def: DefId,
    root: Ty,
    steps: Vec<Step>,
}

impl Used {
    fn ty(&self) -> &Ty {
        self.ty_before(self.steps.len())
    }

    /// The type of the place before step `i`.
    fn ty_before(&self, i: usize) -> &Ty {
        match i.checked_sub(1) {
            Some(i) => &self.steps[i].ty,
            None => &self.root,
        }
    }

    fn step(mut self, kind: StepKind, ty: Ty) -> Used {
        self.steps.push(Step { kind, ty });
        self
    }

    /// `*place` for a reference or a box.
    fn deref(self) -> Result<Used, Used> {
        match self.ty().clone() {
            Ty::Ref(_, inner) | Ty::Box(inner) => Ok(self.step(StepKind::Deref, *inner)),
            _ => Err(self),
        }
    }

    /// Cuts the place to `len` steps. A change through a `&mut` cut off is
    /// a unique borrow of what's left.
    fn truncate(&mut self, how: &mut Use, len: usize) {
        if *how == Use::Mut
            && (len..self.steps.len()).any(|i| {
                self.steps[i].kind == StepKind::Deref
                    && matches!(self.ty_before(i), Ty::Ref(true, _))
            })
        {
            *how = Use::Unique;
        }
        self.steps.truncate(len);
    }

    /// Whether this place is `other` or something `other` is in.
    fn holds(&self, other: &Used) -> bool {
        self.steps.len() <= other.steps.len()
            && self
                .steps
                .iter()
                .zip(&other.steps)
                .all(|(a, b)| a.kind == b.kind)
    }
}

/// Whether the type `def` has an `impl Drop`.
fn has_drop(t: &Tables, def: DefId) -> bool {
    t.res.lang(LangItem::Drop).is_some_and(|tr| {
        t.trait_impls
            .iter()
            .any(|i| i.trait_ == tr && matches!(&i.self_ty, Ty::Adt(d, _) if *d == def))
    })
}

/// Walks a closure's body for the uses of variables from outside it.
struct PlaceUses<'c, 't, 'a> {
    cx: &'c FnCx<'t, 'a>,
    out: &'c TypeckResults,
    /// What each field and method name in the function means.
    members: &'c HashMap<Span, DefId>,
    /// What calling each closure of the function does to it.
    calls: &'c HashMap<u32, Use>,
    /// The closure: variables declared in it aren't captured.
    span: Span,
    found: Vec<(Used, Use)>,
}

/// What a function's body is, for [`FnCx::finish`].
#[derive(Clone, Copy)]
pub(super) enum Code<'e> {
    Block(&'e ast::Block),
    Expr(&'e ast::Expr),
}

/// Works out each closure's captures, those inside it first: its own depend
/// on theirs.
struct Closures<'c, 't, 'a> {
    cx: &'c mut FnCx<'t, 'a>,
    out: &'c mut TypeckResults,
    members: HashMap<Span, DefId>,
    calls: HashMap<u32, Use>,
    /// What each closure that moves something out of what it captured moves.
    moves: HashMap<u32, String>,
}

impl Visitor for Closures<'_, '_, '_> {
    // (An item in the body is a body of its own.)
    fn visit_item(&mut self, _: &ast::Item) {}

    fn visit_expr(&mut self, e: &ast::Expr) {
        visit::walk_expr(self, e);
        if let ExprKind::Closure(c) = &e.kind {
            self.closure(c, e.span);
        }
    }
}

impl Closures<'_, '_, '_> {
    fn closure(&mut self, c: &ast::Closure, span: Span) {
        let mut uses = PlaceUses {
            cx: self.cx,
            out: self.out,
            members: &self.members,
            calls: &self.calls,
            span,
            found: Vec::new(),
        };
        uses.consume(&c.body, None);
        let moved = uses.found.iter().find(|(_, how)| *how == Use::Move);
        if let Some((place, _)) = moved {
            let name = capture_of(place.clone(), Use::Move).name(self.cx.t.res);
            self.moves.insert(span.start, name);
        }
        let (captures, call) = uses.min_captures(c.is_move);
        self.calls.insert(span.start, call);
        for closures in [&mut self.cx.closures, &mut self.out.closures] {
            if let Some(info) = closures.get_mut(&span.start) {
                info.captures = captures.clone();
                info.changes = matches!(call, Use::Mut | Use::Unique);
            }
        }
    }
}

impl FnCx<'_, '_> {
    /// Works out what the closures in `code` capture, then checks what
    /// depends on it: where one is made a `fn` pointer, or must be `Send`.
    pub(super) fn analyze_captures(&mut self, code: Code, out: &mut TypeckResults) {
        if !self.closures.is_empty() {
            let members = self.member_refs.iter().map(|r| (r.span, r.def)).collect();
            let mut closures = Closures {
                cx: self,
                out,
                members,
                calls: HashMap::default(),
                moves: HashMap::default(),
            };
            match code {
                Code::Block(b) => closures.visit_block(b),
                Code::Expr(e) => closures.visit_expr(e),
            }
            let moves = closures.moves;
            let mut reported = HashSet::default();
            for (id, changes, given) in std::mem::take(&mut self.repeated_closures) {
                let Some(what) = moves.get(&id) else {
                    continue;
                };
                // (Once per closure, however many places need it `Fn`.)
                if !reported.insert(id) {
                    continue;
                }
                let bound = if changes { "FnMut" } else { "Fn" };
                // A closure given by a variable already has its kind:
                // rustc's E0525, as for a closure moving a `String` out.
                if let Some(given) = given {
                    let closure = Span::new(id, id + 1);
                    self.diagnostics.push(
                        Diagnostic::error(
                            format!("expected a closure that implements the `{bound}` trait, but this closure only implements `FnOnce`"),
                            closure,
                        )
                        .with_code("E0525")
                        .with_label(closure, format!("this closure implements `FnOnce`, not `{bound}`"))
                        .with_label(given, format!("the requirement to implement `{bound}` derives from here"))
                        .with_note(format!("closure is `FnOnce` because it moves the variable `{what}` out of its environment")),
                    );
                    continue;
                }
                self.diagnostics.push(
                    Diagnostic::error(
                        format!("cannot move out of `{what}`, a captured variable in an `{bound}` closure"),
                        Span::new(id, id + 1),
                    )
                    .with_code("E0507")
                    .with_help("`Fn` and `FnMut` closures require captured values to be able to be consumed multiple times, but `FnOnce` closures may consume them only once")
                    .with_help("borrow the value in the closure, or clone it"),
                );
            }
        }
        for (id, span) in std::mem::take(&mut self.closure_pointers) {
            if self
                .closures
                .get(&id)
                .is_some_and(|c| !c.captures.is_empty())
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "closures can only be coerced to `fn` types if they do not capture any variables",
                        span,
                    )
                    .with_code("E0308"),
                );
            }
        }
        self.captures_known = true;
        for (ty, auto, span) in std::mem::take(&mut self.later_auto_traits) {
            self.report_auto_traits(&ty, auto, span);
        }
        for (ty, copy, span) in std::mem::take(&mut self.later_closure_traits) {
            self.report_closure_trait(&ty, copy, span);
        }
    }
}

/// The capture of `place`, for this use of it.
fn capture_of(place: Used, how: Use) -> Capture {
    Capture {
        def: place.def,
        ty: place.ty().clone(),
        path: place
            .steps
            .into_iter()
            .map_while(|s| match s.kind {
                StepKind::Deref => Some(CaptureStep::Deref),
                StepKind::Field(name, index) => Some(CaptureStep::Field {
                    name,
                    index,
                    ty: s.ty,
                }),
                StepKind::Variant(v) => Some(CaptureStep::Variant(v)),
                // (A capture has none: what it's in is captured.)
                StepKind::Index => None,
            })
            .collect(),
        mode: match how {
            Use::Ref => CaptureMode::Ref,
            Use::Unique | Use::Mut => CaptureMode::Mut,
            Use::Move => CaptureMode::Value,
        },
        unique: how == Use::Unique,
    }
}

/// Whether `e` is a place (`p`, `p.a`, `v[0]`, `*r`), not a new value.
fn is_place(e: &ast::Expr) -> bool {
    match &e.kind {
        ExprKind::Path(_)
        | ExprKind::Field { .. }
        | ExprKind::Index { .. }
        | ExprKind::Unary {
            op: UnaryOp::Deref, ..
        } => true,
        ExprKind::Paren(x) => is_place(x),
        _ => false,
    }
}

/// Whether a pattern has a `ref` in it (or `ref mut`) that `counts`.
fn binds_ref(pat: &ast::Pat, counts: fn(Mutability) -> bool) -> bool {
    struct Find(bool, fn(Mutability) -> bool);
    impl Visitor for Find {
        fn visit_pat(&mut self, p: &ast::Pat) {
            self.0 |= matches!(
                p.kind,
                PatKind::Ident { by_ref: true, mutability, .. } if self.1(mutability)
            );
            visit::walk_pat(self, p);
        }
    }
    let mut f = Find(false, counts);
    f.visit_pat(pat);
    f.0
}

/// How a parameter (a field, a variable) declared with type `ty` takes a
/// reference given to it: reborrowed (`Some`, whether mutably) if the type
/// is a reference as written, moved or copied if not (a `T`).
fn reborrows(ty: &Ty) -> Option<bool> {
    match ty {
        Ty::Ref(m, _) => Some(*m),
        _ => None,
    }
}

impl PlaceUses<'_, '_, '_> {
    fn norm(&self, ty: &Ty) -> Ty {
        if ty.mentions_assoc() {
            self.cx.t.normalize(ty)
        } else {
            ty.clone()
        }
    }

    fn ty_at(&self, span: Span) -> Ty {
        self.out
            .expr_types
            .get(&span)
            .map_or(Ty::Unknown, |t| self.norm(t))
    }

    /// The variable `def`, if it's one from outside the closure.
    fn var(&self, def: Option<DefId>) -> Option<Used> {
        let def = def?;
        let d = self.cx.t.res.def(def);
        let at = d.name_span.start;
        let outside = !(self.span.start <= at && at < self.span.end);
        (matches!(d.kind, DefKind::Local | DefKind::Param) && outside).then(|| Used {
            def,
            root: self
                .out
                .binding_types
                .get(&def)
                .map_or(Ty::Unknown, |t| self.norm(t)),
            steps: Vec::new(),
        })
    }

    fn add(&mut self, place: Used, how: Use) {
        self.found.push((place, how));
    }

    /// Whether using a value of type `ty` copies it.
    fn copies(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Closure(id, _) => self.cx.closures.get(id).is_some_and(|c| {
                c.captures.iter().all(|c| match c.mode {
                    CaptureMode::Ref => true,
                    CaptureMode::Mut => false,
                    CaptureMode::Value => self.copies(&c.ty),
                })
            }),
            Ty::Tuple(ts) => ts.iter().all(|t| self.copies(t)),
            Ty::Array(t, _) => self.copies(t),
            // A query that writes moves (Bevy's is `Copy` only when
            // read-only: two copies would both write its rows), so a
            // closure moving one it holds on, into an inner `move`
            // closure, is `FnOnce`.
            Ty::Query(items, _) if items.iter().any(|(m, _)| *m) => false,
            t => self.cx.is_copy(t),
        }
    }

    /// The value of `place` is used: copied (which only reads it) or moved.
    fn take(&mut self, place: Used) {
        let how = if self.copies(place.ty()) {
            Use::Ref
        } else {
            Use::Move
        };
        self.add(place, how);
    }

    /// The reference in `place` is reborrowed: `&mut *place`.
    fn reborrow(&mut self, place: Used, mutable: bool) {
        match place.deref() {
            Ok(inner) => self.add(inner, Use::borrow(mutable)),
            Err(place) => self.take(place),
        }
    }

    /// The types of a struct's or variant's fields, in a value of type `ty`.
    fn field_types(&self, def: DefId, ty: &Ty) -> Vec<Ty> {
        let map: HashMap<DefId, Ty> = match (self.cx.t.adts.get(&def), ty) {
            (Some(adt), Ty::Adt(_, args)) => adt
                .generics
                .iter()
                .copied()
                .zip(args.iter().cloned())
                .collect(),
            _ => HashMap::default(),
        };
        self.cx
            .field_names(def)
            .iter()
            .map(|n| {
                self.cx
                    .t
                    .field(def, n)
                    .map_or(Ty::Unknown, |(_, t)| self.norm(&t.subst(&map)))
            })
            .collect()
    }

    // ---- Places -----------------------------------------------------------

    /// Walks a place expression: the place, if it's in a variable from
    /// outside. A place behind an overloaded `*` or `[]` is in what that
    /// call returns: what it's called on is borrowed (mutably, if
    /// `mutable`), and that's the use.
    fn place(&mut self, e: &ast::Expr, mutable: bool) -> Option<Used> {
        match &e.kind {
            ExprKind::Paren(x) => self.place(x, mutable),
            ExprKind::Path(p) => self.var(self.cx.t.path_def(p)),
            ExprKind::Field { expr, name } => {
                let mut base = self.place(expr, mutable)?;
                if self.overloaded(&base, name.span, mutable) {
                    return None;
                }
                loop {
                    base = match base.deref() {
                        Ok(b) => b,
                        Err(b) => {
                            base = b;
                            break;
                        }
                    };
                }
                let at = match base.ty() {
                    Ty::Adt(d, _) => self.cx.field_names(*d).iter().position(|n| *n == name.name),
                    Ty::Tuple(_) => name.name.parse().ok(),
                    _ => None,
                };
                Some(match at {
                    Some(at) => {
                        base.step(StepKind::Field(name.name.clone(), at), self.ty_at(e.span))
                    }
                    // (Not known what it's in: all of it.)
                    None => base.step(StepKind::Index, self.ty_at(e.span)),
                })
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => {
                let base = self.place(expr, mutable)?;
                if self.overloaded(&base, e.span, mutable) {
                    return None;
                }
                Some(match base.deref() {
                    Ok(b) => b,
                    // A raw pointer: captured itself, as in Rust.
                    Err(b) => b.step(StepKind::Index, self.ty_at(e.span)),
                })
            }
            ExprKind::Index { expr, index } => {
                let base = self.place(expr, mutable);
                self.consume(index, None);
                let mut base = base?;
                let by_method = self.out.operator_methods.contains_key(&e.span);
                if self.overloaded(&base, e.span, mutable) {
                    return None;
                }
                loop {
                    if matches!(base.ty(), Ty::Array(..) | Ty::Slice(_)) {
                        break;
                    }
                    base = match base.deref() {
                        Ok(b) => b,
                        Err(b) => {
                            base = b;
                            break;
                        }
                    };
                }
                let element = matches!(base.ty(), Ty::Array(..) | Ty::Slice(_))
                    && !by_method
                    && !matches!(self.ty_at(index.span), Ty::Range(_))
                    && !matches!(index.kind, ExprKind::Range { .. });
                if element {
                    return Some(base.step(StepKind::Index, self.ty_at(e.span)));
                }
                self.add(base, Use::borrow(mutable));
                None
            }
            _ => {
                self.value(e);
                None
            }
        }
    }

    /// Whether what's at `span` goes through a `Deref` impl's method, from
    /// `base` or what it points at: which that call borrows, then.
    fn overloaded(&mut self, base: &Used, span: Span, mutable: bool) -> bool {
        let Some(from) = self
            .out
            .overloaded_derefs
            .get(&span)
            .and_then(|steps| steps.first())
        else {
            return false;
        };
        let from = self.norm(from);
        let mut at = base.clone();
        while *at.ty() != from {
            match at.deref() {
                Ok(inner) => at = inner,
                Err(_) => {
                    at = base.clone();
                    break;
                }
            }
        }
        self.add(at, Use::borrow(mutable));
        true
    }

    // ---- Expressions --------------------------------------------------------

    /// `e`'s value is used. `to`: it's given to something declared as a
    /// reference, so a reference is reborrowed ([`reborrows`]).
    fn consume(&mut self, e: &ast::Expr, to: Option<bool>) {
        if !is_place(e) {
            return self.value(e);
        }
        let Some(place) = self.place(e, to == Some(true)) else {
            return;
        };
        match (to, place.ty()) {
            (Some(m), Ty::Ref(..)) => self.reborrow(place, m),
            _ => self.take(place),
        }
    }

    /// `&e` or `&mut e`.
    fn borrow(&mut self, e: &ast::Expr, mutable: bool) {
        if let Some(place) = self.place(e, mutable) {
            self.add(place, Use::borrow(mutable));
        }
    }

    fn block(&mut self, b: &ast::Block) {
        for s in &b.stmts {
            match &s.kind {
                ast::StmtKind::Let(l) => {
                    if let Some(init) = &l.init {
                        let to = l
                            .ty
                            .as_ref()
                            .and_then(|t| match &t.kind {
                                ast::TyKind::Ref { mutability, .. } => {
                                    Some(*mutability == Mutability::Mut)
                                }
                                _ => None,
                            })
                            .filter(|_| {
                                !matches!(l.pat.kind, PatKind::Wild) && !binds_ref(&l.pat, |_| true)
                            });
                        match to {
                            Some(_) => self.consume(init, to),
                            None => self.matched(init, &[(&l.pat, false)]),
                        }
                    }
                    if let Some(b) = &l.else_block {
                        self.block(b);
                    }
                }
                ast::StmtKind::Expr { expr, .. } => self.consume(expr, None),
                ast::StmtKind::Item(_) | ast::StmtKind::Empty => {}
            }
        }
    }

    /// `e` is matched against each pattern (with whether it has a guard).
    fn matched(&mut self, e: &ast::Expr, pats: &[(&ast::Pat, bool)]) {
        let mutable = pats
            .iter()
            .any(|(p, _)| binds_ref(p, |m| m == Mutability::Mut));
        if let Some(place) = self.place(e, mutable) {
            for (p, guard) in pats {
                self.pat(place.clone(), p, None, *guard);
            }
        }
    }

    /// What's assigned to: a place, or (`(a, b) = ..`) several.
    fn assigned(&mut self, e: &ast::Expr) {
        match &e.kind {
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                es.iter().for_each(|e| self.assigned(e));
            }
            ExprKind::Call { args, .. } => args.iter().for_each(|e| self.assigned(e)),
            ExprKind::Struct { fields, .. } => {
                for f in fields {
                    match &f.value {
                        Some(v) => self.assigned(v),
                        None => self.shorthand(&f.name, Some(Use::Mut)),
                    }
                }
            }
            ExprKind::Paren(x) if !is_place(x) => self.assigned(x),
            _ => self.borrow(e, true),
        }
    }

    /// `Job { name }`: the variable `name`.
    fn shorthand(&mut self, name: &ast::Ident, how: Option<Use>) {
        if let Some(var) = self.var(self.cx.t.res.use_at(name.span.start)) {
            match how {
                Some(how) => self.add(var, how),
                None => self.take(var),
            }
        }
    }

    /// Walks an expression that makes a value.
    fn value(&mut self, e: &ast::Expr) {
        match &e.kind {
            ExprKind::Lit(_) | ExprKind::Const(_) | ExprKind::Continue { .. } => {}
            ExprKind::Path(_) | ExprKind::Field { .. } | ExprKind::Index { .. } => {
                self.consume(e, None);
            }
            ExprKind::Unary { expr, .. }
            | ExprKind::Paren(expr)
            | ExprKind::Cast { expr, .. }
            | ExprKind::Try(expr)
            | ExprKind::Await(expr) => self.consume(expr, None),
            ExprKind::Ref { mutability, expr } => {
                self.borrow(expr, *mutability == Mutability::Mut);
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let compares = matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                );
                for side in [lhs, rhs] {
                    if compares {
                        self.borrow(side, false);
                    } else {
                        self.consume(side, None);
                    }
                }
            }
            ExprKind::Assign { lhs, rhs } => {
                self.assigned(lhs);
                let to = reborrows(&self.ty_at(lhs.span));
                self.consume(rhs, to);
            }
            ExprKind::AssignOp { lhs, rhs, .. } => {
                self.borrow(lhs, true);
                self.consume(rhs, None);
            }
            ExprKind::Call { func, args } => self.call(func, args),
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } => self.method_call(e, receiver, method, args),
            ExprKind::Range { start, end, .. } => {
                for e in [start, end].into_iter().flatten() {
                    self.consume(e, None);
                }
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                es.iter().for_each(|e| self.consume(e, None));
            }
            ExprKind::ArrayRepeat { value, .. } => self.consume(value, None),
            ExprKind::Struct { path, fields, base } => {
                let def = self.cx.t.path_def(path);
                for f in fields {
                    let to = def
                        .and_then(|d| self.cx.t.field(d, &f.name.name))
                        .and_then(|(_, t)| reborrows(&t));
                    match &f.value {
                        Some(v) => self.consume(v, to),
                        None => self.shorthand(&f.name, None),
                    }
                }
                if let Some(base) = base {
                    self.base(base, fields);
                }
            }
            ExprKind::Block { block, .. } | ExprKind::Unsafe(block) => self.block(block),
            ExprKind::Async { block, .. } => self.block(block),
            ExprKind::If { cond, then, else_ } => {
                self.consume(cond, None);
                self.block(then);
                if let Some(e) = else_ {
                    self.consume(e, None);
                }
            }
            ExprKind::Let { pat, expr } => self.matched(expr, &[(pat, false)]),
            ExprKind::Match { scrutinee, arms } => {
                let pats: Vec<_> = arms.iter().map(|a| (&a.pat, a.guard.is_some())).collect();
                self.matched(scrutinee, &pats);
                for a in arms {
                    if let Some(g) = &a.guard {
                        self.consume(g, None);
                    }
                    self.consume(&a.body, None);
                }
            }
            ExprKind::While { cond, body, .. } => {
                self.consume(cond, None);
                self.block(body);
            }
            ExprKind::Loop { body, .. } => self.block(body),
            ExprKind::For { iter, body, .. } => {
                self.consume(iter, None);
                self.block(body);
            }
            ExprKind::Break { value, .. } => {
                if let Some(v) = value {
                    self.consume(v, None);
                }
            }
            ExprKind::Return(v) => {
                if let Some(v) = v {
                    self.consume(v, None);
                }
            }
            ExprKind::Closure(_) => self.inner_closure(e.span.start),
            ExprKind::MacroCall(m) => self.macro_call(m),
        }
    }

    /// `..base`: the fields not given, each taken from it.
    fn base(&mut self, base: &ast::Expr, given: &[ast::FieldInit]) {
        if !is_place(base) {
            return self.value(base);
        }
        let Some(place) = self.place(base, false) else {
            return;
        };
        let Ty::Adt(d, _) = *place.ty() else {
            return self.take(place);
        };
        let names = self.cx.field_names(d);
        let tys = self.field_types(d, place.ty());
        for (i, (name, ty)) in names.into_iter().zip(tys).enumerate() {
            if !given.iter().any(|f| f.name.name == name) {
                self.take(place.clone().step(StepKind::Field(name, i), ty));
            }
        }
    }

    fn macro_call(&mut self, m: &ast::MacroCall) {
        match &m.args {
            Some(ast::MacroArgs::List(es)) => es.iter().for_each(|e| self.consume(e, None)),
            Some(ast::MacroArgs::Repeat { value, count }) => {
                self.consume(value, None);
                self.consume(count, None);
            }
            Some(ast::MacroArgs::Format(f)) => {
                let last = f.args.len().saturating_sub(1);
                for (i, a) in f.args.iter().enumerate() {
                    match f.level {
                        // `w.write_fmt(..)`.
                        format::Level::Write if i == last => self.written(a),
                        format::Level::Assert if i == last => self.consume(a, None),
                        _ => self.borrow(a, false),
                    }
                }
            }
            Some(ast::MacroArgs::Matches { value, pat, guard }) => {
                self.matched(value, &[(pat, guard.is_some())]);
                if let Some(g) = guard {
                    self.consume(g, None);
                }
            }
            Some(ast::MacroArgs::Expansion(e)) => self.consume(e, None),
            None => {}
        }
    }

    /// What `write!` writes to: borrowed mutably, through a `&mut` it is.
    fn written(&mut self, e: &ast::Expr) {
        if let Some(place) = self.place(e, true) {
            match place.ty() {
                Ty::Ref(..) => self.reborrow(place, true),
                _ => self.add(place, Use::Mut),
            }
        }
    }

    /// The types of a called function's parameters, as declared.
    fn declared_params(&self, func: &ast::Expr) -> Vec<Ty> {
        let declared = |def: DefId| self.cx.t.signature(def).map(|s| s.0);
        if let ExprKind::Path(p) = &func.kind {
            let def = self.cx.t.path_def(p).or_else(|| {
                let last = p.segments.last()?;
                self.members.get(&last.ident.span).copied()
            });
            if let Some(params) = def.and_then(declared) {
                return params;
            }
        }
        match self.ty_at(func.span) {
            Ty::FnDef(d, _) => declared(d).unwrap_or_default(),
            Ty::FnPtr(ps, _) => ps,
            Ty::Closure(id, args) => self
                .cx
                .closure_signature(id, &args)
                .map_or_else(Vec::new, |s| s.0),
            t => self.cx.dyn_fn_signature(&t).map_or_else(Vec::new, |s| s.0),
        }
    }

    fn call(&mut self, func: &ast::Expr, args: &[ast::Expr]) {
        if is_place(func) {
            if let Some(f) = self.place(func, false) {
                self.called(f);
            }
        } else {
            self.value(func);
        }
        let params = self.declared_params(func);
        for (i, a) in args.iter().enumerate() {
            self.consume(a, params.get(i).and_then(reborrows));
        }
    }

    /// `f(..)` on a value in `place`: what its `Fn` trait does to it.
    fn called(&mut self, mut f: Used) {
        while matches!(f.ty(), Ty::Ref(..)) {
            f = f.deref().expect("it's a reference");
        }
        let mut inner = f.ty();
        while let Ty::Box(t) = inner {
            inner = t;
        }
        let res = self.cx.t.res;
        let how = match inner {
            Ty::Closure(id, _) => self
                .calls
                .get(id)
                .copied()
                .unwrap_or(Use::borrow(res.def(f.def).mutable)),
            Ty::Param(p) if self.cx.t.fn_once_params.contains(p) => Use::Move,
            Ty::Param(p) if self.cx.t.fn_mut_params.contains(p) => Use::Mut,
            Ty::Dyn(tr, ..) => match res.def(*tr).name.as_str() {
                "FnOnce" => Use::Move,
                "FnMut" => Use::Mut,
                _ => Use::Ref,
            },
            _ => Use::Ref,
        };
        match how {
            Use::Move => self.take(f),
            how => self.add(f, how),
        }
    }

    fn method_call(
        &mut self,
        e: &ast::Expr,
        receiver: &ast::Expr,
        method: &ast::Ident,
        args: &[ast::Expr],
    ) {
        let signature = self
            .members
            .get(&method.span)
            .and_then(|d| self.cx.t.signature(*d))
            .filter(|(params, _, has_self, _)| *has_self && !params.is_empty());
        let mut params = Vec::new();
        if let Some((all, _, _, generics)) = signature {
            let targs = self.out.call_type_args.get(&e.span);
            let map: HashMap<DefId, Ty> = generics
                .into_iter()
                .zip(targs.into_iter().flatten().cloned())
                .collect();
            let takes = self.norm(&all[0].subst(&map));
            self.receiver(receiver, method.span, &takes);
            params = all;
        } else if !is_place(receiver) {
            self.value(receiver);
        } else {
            self.builtin_receiver(e, receiver, method);
        }
        for (i, a) in args.iter().enumerate() {
            self.consume(a, params.get(i + 1).and_then(reborrows));
        }
    }

    /// The receiver of a method whose `self` has type `takes`.
    fn receiver(&mut self, e: &ast::Expr, method: Span, takes: &Ty) {
        if !is_place(e) {
            return self.value(e);
        }
        let mutable = matches!(takes, Ty::Ref(true, _));
        let Some(place) = self.place(e, mutable) else {
            return;
        };
        if self.overloaded(&place, method, mutable) {
            return;
        }
        // As Rust looks methods up: by value, then by reference, then
        // behind a dereference.
        let mut at = place.clone();
        loop {
            let ty = at.ty();
            if ty == takes {
                return match *ty {
                    Ty::Ref(m, _) => self.reborrow(at, m),
                    _ => self.take(at),
                };
            }
            if let Ty::Ref(m, inner) = takes
                && **inner == *ty
            {
                return self.add(at, Use::borrow(*m));
            }
            match at.deref() {
                Ok(inner) => at = inner,
                Err(_) => break,
            }
        }
        // (An array's `sort` is a slice's; a trait's `Self` isn't always
        // known.)
        match (takes, place.ty()) {
            (Ty::Ref(m, _), Ty::Ref(..)) => self.reborrow(place, *m),
            (Ty::Ref(m, _), _) => self.add(place, Use::borrow(*m)),
            (_, Ty::Ref(m, _)) => {
                let m = *m;
                self.reborrow(place, m);
            }
            _ => self.take(place),
        }
    }

    /// The receiver of a method the language gives a type, with no
    /// signature to go by (`n.clone()`, `a.iter()`).
    fn builtin_receiver(&mut self, e: &ast::Expr, receiver: &ast::Expr, method: &ast::Ident) {
        let reads = self.out.clones.contains(&e.span)
            || self.out.display_strings.contains(&e.span)
            || self.out.builtin_cmps.contains_key(&e.span)
            || self.out.builtin_ops.contains_key(&e.span)
            || matches!(
                method.name.as_str(),
                "clone" | "to_string" | "to_owned" | "len" | "is_empty" | "iter" | "eq" | "ne"
            );
        let takes = matches!(
            method.name.as_str(),
            "into" | "try_into" | "into_iter" | "map"
        );
        let Some(place) = self.place(receiver, false) else {
            return;
        };
        if self.overloaded(&place, method.span, !reads) {
            return;
        }
        if takes {
            return self.take(place);
        }
        // A query's `get`/`iter` take `&self`, `get_mut`/`iter_mut` `&mut
        // self` (Bevy's): a closure using it is captured so.
        let mut inner = place.ty();
        while let Ty::Ref(_, t) = inner {
            inner = t;
        }
        if let Ty::Query(..) = inner {
            let mutable = matches!(method.name.as_str(), "get_mut" | "iter_mut");
            return match place.ty() {
                Ty::Ref(..) => self.reborrow(place, mutable),
                _ => self.add(place, Use::borrow(mutable)),
            };
        }
        // Not known to only read it: changed, if it may be.
        let mutable = !reads
            && (self.cx.t.res.def(place.def).mutable || matches!(place.ty(), Ty::Ref(true, _)));
        match place.ty() {
            Ty::Ref(..) => self.reborrow(place, mutable),
            _ => self.add(place, Use::borrow(mutable)),
        }
    }

    /// A closure in this one: what it captures from outside both is used
    /// where it's made.
    fn inner_closure(&mut self, id: u32) {
        let captures = self
            .cx
            .closures
            .get(&id)
            .map(|c| c.captures.clone())
            .unwrap_or_default();
        for c in captures {
            let Some(mut place) = self.var(Some(c.def)) else {
                continue;
            };
            for step in &c.path {
                place = match step {
                    CaptureStep::Deref => match place.deref() {
                        Ok(p) | Err(p) => p,
                    },
                    CaptureStep::Field { name, index, ty } => {
                        place.step(StepKind::Field(name.clone(), *index), ty.clone())
                    }
                    CaptureStep::Variant(v) => {
                        let ty = place.ty().clone();
                        place.step(StepKind::Variant(*v), ty)
                    }
                };
            }
            match c.mode {
                CaptureMode::Value => self.take(place),
                CaptureMode::Ref => self.add(place, Use::Ref),
                CaptureMode::Mut if c.unique => self.add(place, Use::Unique),
                CaptureMode::Mut => self.add(place, Use::Mut),
            }
        }
    }

    // ---- Patterns -----------------------------------------------------------

    /// `place` is matched against `pat`: what that reads or binds of it.
    /// `by_ref` as in [`FnCx::pat`].
    fn pat(&mut self, mut place: Used, pat: &ast::Pat, mut by_ref: Option<bool>, guard: bool) {
        if !matches!(
            pat.kind,
            PatKind::Ident { .. } | PatKind::Wild | PatKind::Ref { .. } | PatKind::Rest
        ) {
            while let Ty::Ref(m, inner) = place.ty() {
                // (`"a"` is a `&str` itself.)
                if matches!(**inner, Ty::Str) {
                    break;
                }
                by_ref = Some(by_ref.map_or(*m, |b| b && *m));
                place = place.deref().expect("it's a reference");
            }
        }
        match &pat.kind {
            PatKind::Wild | PatKind::Rest | PatKind::MacroCall(_) => {}
            PatKind::Ident {
                name,
                sub,
                by_ref: explicit,
                mutability,
            } => {
                let binds = self.cx.t.named(name).is_some_and(|d| self.is_variable(d));
                if !binds {
                    return self.read(place);
                }
                let by_ref = match explicit {
                    true => Some(*mutability == Mutability::Mut),
                    false => by_ref,
                };
                self.bind(place.clone(), by_ref, guard);
                if let Some(sub) = sub {
                    self.pat(place, sub, by_ref, guard);
                }
            }
            PatKind::Ref { pat, .. } => {
                if let Ok(inner) = place.deref() {
                    self.pat(inner, pat, None, guard);
                }
            }
            PatKind::Paren(p) => self.pat(place, p, by_ref, guard),
            PatKind::Or(ps) => {
                for p in ps {
                    self.pat(place.clone(), p, by_ref, guard);
                }
            }
            PatKind::Tuple(ps) => {
                let tys = match place.ty() {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => return self.read(place),
                };
                let names = (0..tys.len()).map(|i| i.to_string()).collect();
                self.sequence(&place, ps, names, tys, by_ref, guard);
            }
            PatKind::Slice(ps) => {
                let elem = match place.ty() {
                    Ty::Array(t, _) => (**t).clone(),
                    Ty::Slice(t) => {
                        // Its length decides, unless it's `[..]`.
                        let any = matches!(ps.as_slice(), [p] if matches!(p.kind, PatKind::Rest));
                        let t = (**t).clone();
                        if !any {
                            self.add(place.clone(), Use::Ref);
                        }
                        t
                    }
                    _ => return self.read(place),
                };
                for p in ps {
                    let part = place.clone().step(StepKind::Index, elem.clone());
                    self.pat(part, p, by_ref, guard);
                }
            }
            PatKind::TupleStruct { path, elems } => {
                let Some((place, names, tys)) = self.enter(place, self.cx.t.path_def(path)) else {
                    return;
                };
                self.sequence(&place, elems, names, tys, by_ref, guard);
            }
            PatKind::Struct { path, fields, .. } => {
                let Some((place, names, tys)) = self.enter(place, self.cx.t.path_def(path)) else {
                    return;
                };
                for f in fields {
                    let Some(i) = names.iter().position(|n| *n == f.name.name) else {
                        continue;
                    };
                    let part = place
                        .clone()
                        .step(StepKind::Field(names[i].clone(), i), tys[i].clone());
                    match &f.pat {
                        Some(p) => self.pat(part, p, by_ref, guard),
                        None => self.bind(part, by_ref, guard),
                    }
                }
            }
            PatKind::Lit(_) | PatKind::Range { .. } | PatKind::Path(_) => self.read(place),
        }
    }

    fn is_variable(&self, def: DefId) -> bool {
        matches!(self.cx.t.res.def(def).kind, DefKind::Local | DefKind::Param)
    }

    /// A pattern compares what's in `place` (or which variant it is).
    fn read(&mut self, place: Used) {
        // (A unit struct says nothing.)
        if let Ty::Adt(d, _) = place.ty()
            && self.cx.t.res.def(*d).kind == DefKind::Struct
            && self.cx.field_names(*d).is_empty()
        {
            return;
        }
        self.add(place, Use::Ref);
    }

    /// A variable is bound to `place`, or to a reference to it.
    fn bind(&mut self, place: Used, by_ref: Option<bool>, guard: bool) {
        // The guard sees the variable through a shared reference.
        if guard {
            self.add(place.clone(), Use::Ref);
        }
        match by_ref {
            Some(m) => self.add(place, Use::borrow(m)),
            None => self.take(place),
        }
    }

    /// `place` seen as the struct or variant a pattern names, with its
    /// fields' names and types. Which variant it is is read, if there are
    /// several.
    fn enter(&mut self, place: Used, def: Option<DefId>) -> Option<(Used, Vec<String>, Vec<Ty>)> {
        let Some(def) = def else {
            self.read(place);
            return None;
        };
        let res = self.cx.t.res;
        let mut place = place;
        let mut def = def;
        match (res.def(def).kind, place.ty().clone()) {
            (DefKind::Variant, ty) => {
                if res.variant_count(def) > 1 {
                    self.add(place.clone(), Use::Ref);
                }
                place = place.step(StepKind::Variant(def), ty);
            }
            // `Self { .. }`, an alias: the struct it is.
            (_, Ty::Adt(d, _)) => def = d,
            _ => {
                self.read(place);
                return None;
            }
        }
        let names = self.cx.field_names(def);
        let tys = self.field_types(def, place.ty());
        Some((place, names, tys))
    }

    /// Patterns for a tuple's, struct's or variant's fields, in order; `..`
    /// skips the middle.
    fn sequence(
        &mut self,
        place: &Used,
        pats: &[ast::Pat],
        names: Vec<String>,
        tys: Vec<Ty>,
        by_ref: Option<bool>,
        guard: bool,
    ) {
        let rest = pats.iter().position(|p| matches!(p.kind, PatKind::Rest));
        for (i, p) in pats.iter().enumerate() {
            let at = match rest {
                Some(r) if i == r => continue,
                Some(r) if i > r => tys.len().checked_sub(pats.len() - i),
                _ => Some(i),
            };
            if let Some(at) = at
                && let (Some(name), Some(ty)) = (names.get(at), tys.get(at))
            {
                let part = place
                    .clone()
                    .step(StepKind::Field(name.clone(), at), self.norm(ty));
                self.pat(part, p, by_ref, guard);
            }
        }
    }

    // ---- Captures -----------------------------------------------------------

    /// The fewest places that cover the uses, each captured as its
    /// strongest use needs; and what calling the closure does to it.
    fn min_captures(self, is_move: bool) -> (Vec<Capture>, Use) {
        let mut call = Use::Ref;
        // By variable, in the order they're first used.
        let mut vars: Vec<(DefId, Vec<(Used, Use)>)> = Vec::new();
        for (mut place, mut how) in self.found.iter().cloned() {
            // An element, or what's behind a raw pointer: what it's in.
            if let Some(i) = place.steps.iter().position(|s| s.kind == StepKind::Index) {
                place.truncate(&mut how, i);
            }
            // Fields behind a `&T`: the reference is enough, and lives
            // longer than a borrow of the variable.
            if let Some(i) = place.steps.iter().rposition(|s| s.kind == StepKind::Deref)
                && matches!(place.ty_before(i), Ty::Ref(false, _))
            {
                place.truncate(&mut how, i + 1);
            }
            call = call.max(how);
            // By value: nothing behind a pointer is moved out of it.
            if (is_move || how == Use::Move)
                && let Some(i) = place.steps.iter().position(|s| s.kind == StepKind::Deref)
            {
                place.truncate(&mut how, i);
            }
            if is_move {
                how = Use::Move;
            }
            // Nor is anything out of a type with a `Drop` impl.
            if how == Use::Move && !self.copies(place.ty()) {
                let drops = (0..place.steps.len()).find(
                    |i| matches!(place.ty_before(*i), Ty::Adt(d, _) if has_drop(self.cx.t, *d)),
                );
                if let Some(i) = drops {
                    place.truncate(&mut how, i);
                }
            }
            if matches!(
                place.steps.last(),
                Some(Step {
                    kind: StepKind::Variant(_),
                    ..
                })
            ) {
                place.steps.pop();
            }
            let i = vars
                .iter()
                .position(|(d, _)| *d == place.def)
                .unwrap_or_else(|| {
                    vars.push((place.def, Vec::new()));
                    vars.len() - 1
                });
            let list = &mut vars[i].1;
            // What's in this place is captured with it.
            list.retain(|(inner, inner_how)| {
                let covered = place.holds(inner);
                if covered {
                    let (mut inner, mut inner_how) = (inner.clone(), *inner_how);
                    inner.truncate(&mut inner_how, place.steps.len());
                    how = how.max(inner_how);
                }
                !covered
            });
            match list.iter_mut().find(|(outer, _)| outer.holds(&place)) {
                Some((outer, outer_how)) => {
                    place.truncate(&mut how, outer.steps.len());
                    *outer_how = (*outer_how).max(how);
                }
                None => list.push((place, how)),
            }
        }
        let mut captures = Vec::new();
        for (_, mut list) in vars {
            // Fields in the order they're declared: the order they drop in.
            let order = |u: &Used| -> Vec<usize> {
                u.steps
                    .iter()
                    .map(|s| match s.kind {
                        StepKind::Field(_, i) => i,
                        _ => 0,
                    })
                    .collect()
            };
            list.sort_by_key(|(u, _)| order(u));
            captures.extend(list.into_iter().map(|(u, how)| capture_of(u, how)));
        }
        (captures, call)
    }
}
