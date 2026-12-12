//! The second pass: walking bodies, types and patterns, linking each name
//! used to its definition.

use super::*;

impl<'a> Resolver<'a> {
    pub(super) fn walk_items(&mut self, items: &'a [Item], module: ModId) {
        let saved = self.current_module;
        let saved_host = self.walking_host;
        for item in items {
            // The root's items after the library are the game's, walked
            // in its module: its code means its own types.
            self.current_module = match self.game {
                Some(game) if module == 0 && self.walking_host => game,
                _ => module,
            };
            self.walk_item(item);
            // The root's items after the library are the game's.
            if module == 0 && is_library(item) {
                self.walking_host = true;
            }
        }
        self.current_module = saved;
        self.walking_host = saved_host;
    }

    /// Copies the module tree into the resolution, for field privacy.
    pub(super) fn finish_privacy(&mut self) {
        self.out.module_parents = (self.modules.iter())
            .map(|m| m.parent.map(|p| p as u32))
            .collect();
    }

    /// The module the body being walked is in, for privacy.
    fn code_module(&self) -> u32 {
        self.privacy_module(self.innermost_module(), self.walking_host) as u32
    }

    /// Whether code in the module `from` sees the field `name` of `owner`
    /// (the module tree is still growing: blocks' modules are added while
    /// walking).
    fn field_visible(&self, owner: DefId, name: &str, from: u32) -> bool {
        match self.out.field_scopes.get(&(owner, name.to_string())) {
            Some(&scope) => self.is_within(from as ModId, scope as ModId),
            None => true,
        }
    }

    /// What a type alias names (`type C = Commands;`), through aliases of
    /// aliases; anything else as it is.
    fn unalias(&self, mut res: Res) -> Res {
        for _ in 0..8 {
            let Res::Def(d) = res else { break };
            let Some(&(target, module)) = self.alias_targets.get(&d) else {
                break;
            };
            let TyKind::Path(path) = &target.kind else {
                break;
            };
            res = self.resolve_path_in_module(module, path, Ns::Type, &mut HashSet::default());
        }
        res
    }

    /// E0451: a struct literal or pattern naming a field that's private
    /// here.
    fn check_field_privacy(&mut self, owner: Res, name: &Ident) {
        let Res::Def(owner) = self.unalias(owner) else {
            return;
        };
        if !self.field_visible(owner, &name.name, self.code_module()) {
            let d = Diagnostic::error(
                format!(
                    "field `{}` of struct `{}` is private",
                    name.name, self.out.defs[owner.0 as usize].name
                ),
                name.span,
            )
            .with_code("E0451")
            .with_label(name.span, "private field");
            self.out.diagnostics.push(d);
        }
    }

    /// A tuple struct's constructor, called or matched (`shapes::Wrap(1,
    /// 2)`, `Wrap(a, _)`), where one of its fields is private: E0603
    /// through a module's path, E0423 or E0532 through a `use`, as rustc
    /// says.
    fn check_ctor_privacy(&mut self, res: Res, path: &Path, pattern: bool) {
        let Res::Def(owner) = res else { return };
        let def = &self.out.defs[owner.0 as usize];
        if def.kind != DefKind::Struct {
            return;
        }
        let from = self.code_module();
        let fields = def.params.len();
        if (0..fields).all(|i| self.field_visible(owner, &i.to_string(), from)) {
            return;
        }
        let Some(last) = path.segments.last() else {
            return;
        };
        let span = last.ident.span;
        let d = if path.segments.len() > 1 {
            Diagnostic::error(
                format!("tuple struct constructor `{}` is private", last.ident.name),
                span,
            )
            .with_code("E0603")
            .with_label(span, "private tuple struct constructor")
        } else if pattern {
            Diagnostic::error(
                "cannot match against a tuple struct which contains private fields".to_owned(),
                span,
            )
            .with_code("E0532")
        } else {
            Diagnostic::error(
                "cannot initialize a tuple struct which contains private fields".to_owned(),
                span,
            )
            .with_code("E0423")
        };
        self.out.diagnostics.push(d);
    }

    /// E0451: a struct literal's `..base` filling fields that are private
    /// here.
    fn check_base_privacy(&mut self, owner: Res, given: &[FieldInit], base: &Expr) {
        let Res::Def(owner) = self.unalias(owner) else {
            return;
        };
        let from = self.code_module();
        let missing: Vec<String> = (self.out.defs.iter())
            .filter(|d| d.kind == DefKind::Field && d.parent == Some(owner))
            .map(|d| d.name.clone())
            .filter(|n| !given.iter().any(|g| g.name.name == *n))
            .collect();
        for name in missing {
            if !self.field_visible(owner, &name, from) {
                let d = Diagnostic::error(
                    format!(
                        "field `{name}` of struct `{}` is private",
                        self.out.defs[owner.0 as usize].name
                    ),
                    base.span,
                )
                .with_code("E0451")
                .with_label(base.span, format!("field `{name}` is private"));
                self.out.diagnostics.push(d);
            }
        }
    }

    /// The module an inline `mod` item opened during collection.
    pub(super) fn module_for(&self, name: &Ident) -> Option<ModId> {
        self.out
            .defs
            .iter()
            .position(|d| d.kind == DefKind::Module && d.name_span == name.span)
            .and_then(|i| self.module_of_def.get(&DefId(i as u32)).copied())
    }

    pub(super) fn def_named(&self, name: &Ident) -> Option<DefId> {
        self.out
            .defs
            .iter()
            .position(|d| d.name_span == name.span)
            .map(|i| DefId(i as u32))
    }

    pub(super) fn walk_item(&mut self, item: &'a Item) {
        match &item.kind {
            ItemKind::Fn(f) => self.walk_fn(f),
            ItemKind::Struct(s) => {
                let self_ty = self.def_named(&s.name).map(Res::Def);
                self.with_frame(
                    Frame {
                        self_ty,
                        ..Frame::default()
                    },
                    |r| {
                        r.bind_generics(&s.generics);
                        r.walk_variant_data(&s.fields);
                    },
                );
            }
            ItemKind::Enum(e) => {
                let self_ty = self.def_named(&e.name).map(Res::Def);
                self.with_frame(
                    Frame {
                        self_ty,
                        ..Frame::default()
                    },
                    |r| {
                        r.bind_generics(&e.generics);
                        for v in &e.variants {
                            r.walk_variant_data(&v.fields);
                            if let Some(d) = &v.discriminant {
                                r.walk_expr(d);
                            }
                        }
                    },
                );
            }
            ItemKind::Trait(t) => {
                let self_ty = self.def_named(&t.name).map(Res::Def);
                self.with_frame(
                    Frame {
                        self_ty,
                        ..Frame::default()
                    },
                    |r| {
                        r.bind_generics(&t.generics);
                        r.walk_bounds(&t.supertraits);
                        for assoc in &t.items {
                            r.walk_assoc(assoc);
                        }
                    },
                );
            }
            ItemKind::Impl(i) => {
                self.with_frame(Frame::default(), |r| {
                    r.bind_generics(&i.generics);
                    if let Some(trait_ref) = &i.trait_ref {
                        r.resolve_path(trait_ref, Ns::Type);
                    }
                    r.walk_ty(&i.self_ty);
                    // `Self` names the impl's type whatever it is: a type
                    // that isn't an item here (`i64`, a tuple, a reference)
                    // is still one, which the checker knows.
                    // (`Self::IntoIter` in an `impl IntoIterator for &S`
                    // names `S`'s, as the impl's items belong to `S`.)
                    let mut ty = &i.self_ty;
                    while let TyKind::Ref { ty: inner, .. } = &ty.kind {
                        ty = inner;
                    }
                    let self_ty = match &ty.kind {
                        TyKind::Path(p) => match r.lookup_path(p, Ns::Type) {
                            Res::NotFound => Res::External,
                            found => found,
                        },
                        _ => Res::External,
                    };
                    let self_ty = Some(self_ty);
                    r.frames.last_mut().expect("frame").self_ty = self_ty;
                    for assoc in &i.items {
                        r.walk_assoc(assoc);
                    }
                });
            }
            ItemKind::Mod(m) => {
                if let (Some(items), Some(module)) = (&m.items, self.module_for(&m.name)) {
                    // Items in a module don't see the enclosing body's locals.
                    let frames = std::mem::take(&mut self.frames);
                    self.walk_items(items, module);
                    self.frames = frames;
                }
            }
            ItemKind::Const(c) => {
                self.walk_ty(&c.ty);
                if let Some(v) = &c.value {
                    self.walk_expr(v);
                }
            }
            ItemKind::Static(s) => {
                self.walk_ty(&s.ty);
                if let Some(v) = &s.value {
                    self.walk_expr(v);
                }
            }
            ItemKind::TypeAlias(t) => {
                self.with_frame(Frame::default(), |r| {
                    r.bind_generics(&t.generics);
                    if let Some(ty) = &t.ty {
                        r.walk_ty(ty);
                    }
                });
            }
            ItemKind::MacroCall(m) => self.resolve_macro(m),
            ItemKind::Use(_) | ItemKind::MacroRules { .. } => {}
        }
    }

    pub(super) fn walk_assoc(&mut self, assoc: &'a AssocItem) {
        match &assoc.kind {
            AssocItemKind::Fn(f) => self.walk_fn(f),
            AssocItemKind::Const { ty, value, .. } => {
                self.walk_ty(ty);
                if let Some(v) = value {
                    self.walk_expr(v);
                }
            }
            AssocItemKind::Type {
                generics,
                bounds,
                ty,
                ..
            } => {
                self.with_frame(Frame::default(), |r| {
                    r.bind_generics(generics);
                    r.walk_bounds(bounds);
                    if let Some(ty) = ty {
                        r.walk_ty(ty);
                    }
                });
            }
            AssocItemKind::MacroCall(m) => self.resolve_macro(m),
        }
    }

    pub(super) fn walk_fn(&mut self, f: &'a FnItem) {
        self.with_frame(Frame::default(), |r| {
            r.bind_generics(&f.sig.generics);
            if let Some(sp) = &f.sig.self_param {
                if let SelfKind::Explicit(_, ty) = &sp.kind {
                    r.walk_ty(ty);
                }
                let ident = Ident {
                    name: "self".to_owned(),
                    span: sp.span,
                };
                let def = r.new_def(DefKind::Param, &ident, sp.span, Vec::new(), None);
                r.out.defs[def.0 as usize].name_span = self_keyword_span(r.source, sp.span);
                r.out.defs[def.0 as usize].mutable = matches!(
                    sp.kind,
                    SelfKind::Value(Mutability::Mut) | SelfKind::Explicit(Mutability::Mut, _)
                );
                r.frames
                    .last_mut()
                    .expect("frame")
                    .names
                    .values
                    .insert("self".to_owned(), def);
            }
            let first_param = r.out.defs.len();
            r.binding_kind = DefKind::Param;
            for param in &f.sig.params {
                r.walk_ty(&param.ty);
                r.bind_pat(&param.pat, param.span);
            }
            r.binding_kind = DefKind::Local;
            if f.body.is_none() {
                // `fn f(x: i32);` in a trait: nothing could use `x`.
                r.ignore_unused
                    .extend((first_param..r.out.defs.len()).map(|i| DefId(i as u32)));
            }
            if let Some(ret) = &f.sig.ret {
                r.walk_ty(ret);
            }
            if let Some(body) = &f.body {
                r.walk_block(body);
            }
        });
    }

    pub(super) fn walk_variant_data(&mut self, data: &'a VariantData) {
        match data {
            VariantData::Named(fields) | VariantData::Tuple(fields) => {
                for f in fields {
                    self.walk_ty(&f.ty);
                    self.elided_lifetimes(&f.ty);
                }
            }
            VariantData::Unit => {}
        }
    }

    /// A reference in a field's type needs a lifetime (`&'a str`, or
    /// `&'static str`), as in Rust (E0106). A `fn(&str)` or `Fn(&str)`
    /// type's own parameters don't.
    fn elided_lifetimes(&mut self, ty: &Ty) {
        match &ty.kind {
            TyKind::Ref {
                lifetime,
                ty: inner,
                ..
            } => {
                if lifetime.is_none() {
                    self.out.diagnostics.push(
                        Diagnostic::error("missing lifetime specifier", ty.span)
                            .with_code("E0106")
                            .with_note("a struct or enum that holds a reference says how long it lasts")
                            .with_help("name a lifetime: `struct Name<'a> { text: &'a str }`, or `&'static str` for text in the program"),
                    );
                }
                self.elided_lifetimes(inner);
            }
            TyKind::Tuple(ts) => ts.iter().for_each(|t| self.elided_lifetimes(t)),
            TyKind::Slice(t) | TyKind::Array { elem: t, .. } => self.elided_lifetimes(t),
            TyKind::Path(p) => {
                for seg in &p.segments {
                    if let Some(GenericArgs::AngleBracketed { args, .. }) = &seg.args {
                        for a in args {
                            match a {
                                GenericArg::Type(t) | GenericArg::Binding { ty: t, .. } => {
                                    self.elided_lifetimes(t)
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn with_frame<R>(&mut self, mut frame: Frame, f: impl FnOnce(&mut Self) -> R) -> R {
        if frame.self_ty.is_none() {
            frame.self_ty = self.frames.last().and_then(|f| f.self_ty);
        }
        self.frames.push(frame);
        let result = f(self);
        self.frames.pop();
        result
    }

    pub(super) fn bind_generics(&mut self, generics: &'a Generics) {
        // Every parameter first: a bound may name one declared after it
        // (`impl<F: Fn(i32) -> B, B>`), as in Rust.
        for param in &generics.params {
            match param {
                GenericParam::Type { name, .. } => {
                    let def =
                        self.new_def(DefKind::GenericParam, name, name.span, Vec::new(), None);
                    self.frames
                        .last_mut()
                        .expect("frame")
                        .names
                        .types
                        .insert(name.name.clone(), def);
                }
                GenericParam::Const { name, .. } => {
                    let def =
                        self.new_def(DefKind::GenericParam, name, name.span, Vec::new(), None);
                    let frame = self.frames.last_mut().expect("frame");
                    frame.names.values.insert(name.name.clone(), def);
                    frame.names.types.insert(name.name.clone(), def);
                }
                GenericParam::Lifetime { .. } => {}
            }
        }
        for param in &generics.params {
            match param {
                GenericParam::Type {
                    bounds, default, ..
                } => {
                    self.walk_bounds(bounds);
                    if let Some(d) = default {
                        self.walk_ty(d);
                    }
                }
                GenericParam::Const { ty, default, .. } => {
                    self.walk_ty(ty);
                    if let Some(d) = default {
                        self.walk_expr(d);
                    }
                }
                GenericParam::Lifetime { .. } => {}
            }
        }
        for predicate in &generics.where_clause {
            if let WherePredicate::Bound { ty, bounds, .. } = predicate {
                self.walk_ty(ty);
                self.walk_bounds(bounds);
            }
        }
    }

    pub(super) fn walk_bounds(&mut self, bounds: &'a [GenericBound]) {
        for b in bounds {
            if let GenericBound::Trait { path, .. } = b {
                self.resolve_path(path, Ns::Type);
            }
        }
    }

    pub(super) fn walk_ty(&mut self, ty: &'a Ty) {
        match &ty.kind {
            TyKind::Path(p) => self.resolve_path(p, Ns::Type),
            TyKind::QualifiedPath {
                self_ty,
                trait_ref,
                rest,
            } => {
                self.walk_ty(self_ty);
                if let Some(t) = trait_ref {
                    self.resolve_path(t, Ns::Type);
                }
                for seg in rest {
                    self.walk_generic_args(seg.args.as_ref());
                }
            }
            TyKind::Ref { ty, .. } | TyKind::Ptr { ty, .. } | TyKind::Slice(ty) => self.walk_ty(ty),
            TyKind::Array { elem, len } => {
                self.walk_ty(elem);
                if !len.is_inferred_len() {
                    self.walk_expr(len);
                }
            }
            TyKind::Tuple(tys) => tys.iter().for_each(|t| self.walk_ty(t)),
            TyKind::FnPtr { inputs, output, .. } => {
                inputs.iter().for_each(|t| self.walk_ty(t));
                if let Some(o) = output {
                    self.walk_ty(o);
                }
            }
            TyKind::ImplTrait(b) | TyKind::DynTrait(b) => self.walk_bounds(b),
            TyKind::MacroCall(m) => self.resolve_macro(m),
            TyKind::Never | TyKind::Infer => {}
        }
    }

    pub(super) fn walk_generic_args(&mut self, args: Option<&'a GenericArgs>) {
        match args {
            Some(GenericArgs::AngleBracketed { args, .. }) => {
                for arg in args {
                    match arg {
                        GenericArg::Type(t) => self.walk_ty(t),
                        GenericArg::Const(e) => self.walk_expr(e),
                        GenericArg::Binding { ty, .. } => self.walk_ty(ty),
                        GenericArg::Lifetime(_) => {}
                    }
                }
            }
            Some(GenericArgs::Parenthesized { inputs, output, .. }) => {
                inputs.iter().for_each(|t| self.walk_ty(t));
                if let Some(o) = output {
                    self.walk_ty(o);
                }
            }
            None => {}
        }
    }

    pub(super) fn walk_block(&mut self, block: &'a Block) {
        // Items declared in a block are visible throughout it.
        let has_items = block
            .stmts
            .iter()
            .any(|s| matches!(s.kind, StmtKind::Item(_)));
        let module = has_items.then(|| {
            let parent = self.innermost_module();
            let m = self.new_module(None, Some(parent), false);
            for stmt in &block.stmts {
                if let StmtKind::Item(item) = &stmt.kind {
                    self.collect_item(item, m);
                }
            }
            self.attach_impls();
            m
        });
        self.with_frame(
            Frame {
                module,
                ..Frame::default()
            },
            |r| {
                for stmt in &block.stmts {
                    r.walk_stmt(stmt);
                }
            },
        );
    }

    pub(super) fn innermost_module(&self) -> ModId {
        self.frames
            .iter()
            .rev()
            .find_map(|f| f.module)
            .unwrap_or(self.current_module)
    }

    pub(super) fn walk_stmt(&mut self, stmt: &'a Stmt) {
        match &stmt.kind {
            StmtKind::Let(l) => {
                if let Some(ty) = &l.ty {
                    self.walk_ty(ty);
                }
                if let Some(init) = &l.init {
                    self.walk_expr(init);
                }
                if let Some(else_block) = &l.else_block {
                    self.walk_block(else_block);
                }
                // The new bindings are visible after the statement, not in
                // its own initializer.
                let end = l.ty.as_ref().map_or(l.pat.span.end, |t| t.span.end);
                self.bind_pat(&l.pat, Span::new(stmt.span.start, end));
            }
            StmtKind::Item(item) => {
                // A struct or enum declared in a body: its derives.
                record_derives(item, self.source, &mut self.out);
                let module = self.innermost_module();
                let frames = std::mem::take(&mut self.frames);
                let saved = self.current_module;
                self.current_module = module;
                self.walk_item(item);
                self.current_module = saved;
                self.frames = frames;
            }
            StmtKind::Expr { expr, .. } => self.walk_expr(expr),
            StmtKind::Empty => {}
        }
    }

    pub(super) fn walk_expr(&mut self, expr: &'a Expr) {
        match &expr.kind {
            ExprKind::Lit(_) => {}
            ExprKind::Path(p) => {
                // `<&u8 as Show>::show`: the type too.
                if let Some(qself) = &p.qself {
                    self.walk_ty(qself);
                }
                let res = self.resolve_path_res(p, Ns::Value);
                self.check_ctor_privacy(res, p, false);
            }
            ExprKind::Unary { expr, .. }
            | ExprKind::Ref { expr, .. }
            | ExprKind::Try(expr)
            | ExprKind::Await(expr)
            | ExprKind::Paren(expr) => self.walk_expr(expr),
            ExprKind::Field { expr: base, name } => {
                let at = self.code_module();
                self.out.access_modules.insert(name.span.start, at);
                self.walk_expr(base)
            }
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Assign { lhs, rhs }
            | ExprKind::AssignOp { lhs, rhs, .. } => {
                self.walk_expr(lhs);
                self.walk_expr(rhs);
            }
            ExprKind::Cast { expr, ty } => {
                self.walk_expr(expr);
                self.walk_ty(ty);
            }
            ExprKind::Call { func, args } => {
                self.walk_expr(func);
                args.iter().for_each(|a| self.walk_expr(a));
            }
            ExprKind::MethodCall {
                receiver,
                turbofish,
                args,
                ..
            } => {
                self.walk_expr(receiver);
                self.walk_generic_args(turbofish.as_ref());
                args.iter().for_each(|a| self.walk_expr(a));
            }
            ExprKind::Index { expr, index } => {
                self.walk_expr(expr);
                self.walk_expr(index);
            }
            ExprKind::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.walk_expr(s);
                }
                if let Some(e) = end {
                    self.walk_expr(e);
                }
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => es.iter().for_each(|e| self.walk_expr(e)),
            ExprKind::ArrayRepeat { value, count } => {
                self.walk_expr(value);
                self.walk_expr(count);
            }
            ExprKind::Struct { path, fields, base } => {
                let owner = self.resolve_path_res(path, Ns::Type);
                for field in fields {
                    self.link_field(owner, &field.name);
                    self.check_field_privacy(owner, &field.name);
                    match &field.value {
                        Some(v) => self.walk_expr(v),
                        // Shorthand `Point { x }` also uses the local `x`.
                        None => {
                            self.out.shorthand_fields.push(field.name.span);
                            if let Some(def) =
                                self.lookup_local_or_item(&field.name.name, Ns::Value)
                            {
                                self.refer(field.name.span, def);
                            }
                        }
                    }
                }
                if let Some(b) = base {
                    self.check_base_privacy(owner, fields, b);
                    self.walk_expr(b);
                }
            }
            ExprKind::Block { block, .. }
            | ExprKind::Unsafe(block)
            | ExprKind::Const(block)
            | ExprKind::Async { block, .. }
            | ExprKind::Loop { body: block, .. } => self.walk_block(block),
            ExprKind::If { cond, then, else_ } => {
                // `if let` bindings are visible in the `then` block only.
                self.with_frame(Frame::default(), |r| {
                    r.walk_expr(cond);
                    r.walk_block(then);
                });
                if let Some(e) = else_ {
                    self.walk_expr(e);
                }
            }
            ExprKind::Let { pat, expr } => {
                self.walk_expr(expr);
                self.bind_pat(pat, pat.span);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee);
                for arm in arms {
                    self.with_frame(Frame::default(), |r| {
                        r.bind_pat(&arm.pat, arm.pat.span);
                        if let Some(g) = &arm.guard {
                            r.walk_expr(g);
                        }
                        r.walk_expr(&arm.body);
                    });
                }
            }
            ExprKind::While { cond, body, .. } => {
                self.with_frame(Frame::default(), |r| {
                    r.walk_expr(cond);
                    r.walk_block(body);
                });
            }
            ExprKind::For {
                pat, iter, body, ..
            } => {
                self.walk_expr(iter);
                self.with_frame(Frame::default(), |r| {
                    r.bind_pat(pat, pat.span);
                    r.walk_block(body);
                });
            }
            ExprKind::Break { value, .. } => {
                if let Some(v) = value {
                    self.walk_expr(v);
                }
            }
            ExprKind::Return(value) => {
                if let Some(v) = value {
                    self.walk_expr(v);
                }
            }
            ExprKind::Continue { .. } => {}
            ExprKind::Closure(c) => {
                self.with_frame(Frame::default(), |r| {
                    for p in &c.params {
                        if let Some(t) = &p.ty {
                            r.walk_ty(t);
                        }
                        r.binding_kind = DefKind::Param;
                        r.bind_pat(&p.pat, p.span);
                        r.binding_kind = DefKind::Local;
                    }
                    if let Some(ret) = &c.ret {
                        r.walk_ty(ret);
                    }
                    r.walk_expr(&c.body);
                });
            }
            ExprKind::MacroCall(m) => self.resolve_macro(m),
        }
    }

    pub(super) fn link_field(&mut self, owner: Res, name: &Ident) {
        let Res::Def(owner) = owner else {
            return;
        };
        let member = self
            .members
            .get(&owner)
            .and_then(|n| n.values.get(&name.name))
            .copied();
        let field = match member {
            Some(field) if self.out.defs[field.0 as usize].kind == DefKind::Field => Some(field),
            // A method of the same name took the path's name (`Vec::len`).
            Some(_) => self
                .out
                .defs
                .iter()
                .position(|d| {
                    d.kind == DefKind::Field && d.parent == Some(owner) && d.name == name.name
                })
                .map(|i| DefId(i as u32)),
            None => None,
        };
        if let Some(field) = field {
            self.refer(name.span, field);
        }
    }

    /// Declares the bindings a pattern introduces in the innermost frame.
    /// `decl` is the declaration shown for each new variable.
    pub(super) fn bind_pat(&mut self, pat: &'a Pat, decl: Span) {
        match &pat.kind {
            PatKind::Ident {
                name,
                sub,
                mutability,
                ..
            } => {
                // A lone name matching a constant, static, unit struct or
                // unit variant refers to it instead of binding a variable.
                if sub.is_none()
                    && let Some(def) = self.lookup_local_or_item(&name.name, Ns::Value)
                    && self.is_pattern_constant(def)
                {
                    self.refer(name.span, def);
                    return;
                }
                let def = self.new_def(self.binding_kind, name, decl, Vec::new(), None);
                self.out.defs[def.0 as usize].mutable = *mutability == Mutability::Mut;
                self.frames
                    .last_mut()
                    .expect("frame")
                    .names
                    .values
                    .insert(name.name.clone(), def);
                if let Some(sub) = sub {
                    self.bind_pat(sub, sub.span);
                }
            }
            PatKind::Path(p) => self.resolve_path(p, Ns::Value),
            PatKind::TupleStruct { path, elems } => {
                let res = self.resolve_path_res(path, Ns::Value);
                self.check_ctor_privacy(res, path, true);
                elems.iter().for_each(|e| self.bind_pat(e, e.span));
            }
            PatKind::Struct { path, fields, .. } => {
                let owner = self.resolve_path_res(path, Ns::Type);
                for field in fields {
                    self.link_field(owner, &field.name);
                    self.check_field_privacy(owner, &field.name);
                    match &field.pat {
                        Some(p) => self.bind_pat(p, p.span),
                        None => {
                            let def = self.new_def(
                                self.binding_kind,
                                &field.name,
                                field.span,
                                Vec::new(),
                                None,
                            );
                            self.out.defs[def.0 as usize].shorthand = true;
                            self.frames
                                .last_mut()
                                .expect("frame")
                                .names
                                .values
                                .insert(field.name.name.clone(), def);
                        }
                    }
                }
            }
            PatKind::Tuple(ps) | PatKind::Slice(ps) => {
                ps.iter().for_each(|p| self.bind_pat(p, p.span))
            }
            // Every alternative binds the same names (E0408); the first
            // defines them.
            PatKind::Or(ps) => {
                if let Some((first, rest)) = ps.split_first() {
                    let names = self.pattern_names(first);
                    for alt in rest {
                        let theirs = self.pattern_names(alt);
                        let missing = names
                            .iter()
                            .filter(|(n, _)| !theirs.iter().any(|(t, _)| t == n))
                            .map(|(n, _)| (n, alt.span));
                        let extra = theirs
                            .iter()
                            .filter(|(t, _)| !names.iter().any(|(n, _)| n == t))
                            .map(|(t, span)| (t, *span));
                        for (name, span) in missing.chain(extra) {
                            self.out.diagnostics.push(
                                Diagnostic::error(
                                    format!("variable `{name}` is not bound in all patterns"),
                                    span,
                                )
                                .with_code("E0408"),
                            );
                        }
                    }
                    self.bind_pat(first, first.span);
                    for p in rest {
                        self.link_or_alternative(p);
                    }
                }
            }
            PatKind::Ref { pat, .. } | PatKind::Paren(pat) => self.bind_pat(pat, decl),
            PatKind::Lit(e) => self.walk_expr(e),
            PatKind::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.walk_expr(s);
                }
                if let Some(e) = end {
                    self.walk_expr(e);
                }
            }
            PatKind::MacroCall(m) => self.resolve_macro(m),
            PatKind::Wild | PatKind::Rest => {}
        }
    }

    /// The variables a pattern binds, with where: names that aren't
    /// constants, unit structs or unit variants.
    fn pattern_names(&self, pat: &Pat) -> Vec<(String, Span)> {
        let mut out = Vec::new();
        let mut todo = vec![pat];
        while let Some(p) = todo.pop() {
            match &p.kind {
                PatKind::Ident { name, sub, .. } => {
                    let constant = sub.is_none()
                        && self
                            .lookup_local_or_item(&name.name, Ns::Value)
                            .is_some_and(|d| self.is_pattern_constant(d));
                    if !constant {
                        out.push((name.name.clone(), name.span));
                    }
                    todo.extend(sub.as_deref());
                }
                PatKind::TupleStruct { elems, .. }
                | PatKind::Tuple(elems)
                | PatKind::Slice(elems) => todo.extend(elems),
                PatKind::Struct { fields, .. } => {
                    for f in fields {
                        match &f.pat {
                            Some(p) => todo.push(p),
                            None => out.push((f.name.name.clone(), f.name.span)),
                        }
                    }
                }
                // An inner `|` binds what its first alternative does (the
                // others are checked against it where it's bound).
                PatKind::Or(alts) => todo.extend(alts.first()),
                PatKind::Ref { pat, .. } | PatKind::Paren(pat) => todo.push(pat),
                _ => {}
            }
        }
        out
    }

    /// In `A(x) | B(x)`, the later `x` refers to the variable the first
    /// alternative bound.
    pub(super) fn link_or_alternative(&mut self, pat: &'a Pat) {
        match &pat.kind {
            PatKind::Ident { name, sub, .. } => {
                if let Some(def) = self.lookup_local_or_item(&name.name, Ns::Value) {
                    self.refer(name.span, def);
                }
                if let Some(s) = sub {
                    self.link_or_alternative(s);
                }
            }
            PatKind::TupleStruct { path, elems } => {
                self.resolve_path(path, Ns::Value);
                elems.iter().for_each(|e| self.link_or_alternative(e));
            }
            PatKind::Tuple(ps) | PatKind::Slice(ps) | PatKind::Or(ps) => {
                ps.iter().for_each(|p| self.link_or_alternative(p))
            }
            PatKind::Ref { pat, .. } | PatKind::Paren(pat) => self.link_or_alternative(pat),
            PatKind::Path(p) => self.resolve_path(p, Ns::Value),
            _ => {}
        }
    }

    pub(super) fn is_pattern_constant(&self, def: DefId) -> bool {
        let d = &self.out.defs[def.0 as usize];
        match d.kind {
            DefKind::Const | DefKind::Static | DefKind::AssocConst => true,
            // Only unit-like structs and variants: a tuple struct's name
            // alone can't be a pattern.
            DefKind::Struct | DefKind::Variant => {
                !self.members.contains_key(&def) || self.is_unit(def)
            }
            _ => false,
        }
    }

    pub(super) fn is_unit(&self, def: DefId) -> bool {
        self.members
            .get(&def)
            .is_none_or(|n| n.values.is_empty() && n.types.is_empty())
    }
}
