//! The first pass: the module tree, every definition, imports and impls.

use super::*;

impl<'a> Resolver<'a> {
    pub(super) fn new(source: &'a str) -> Self {
        Self {
            source,
            out: Resolution::default(),
            modules: Vec::new(),
            module_of_def: HashMap::default(),
            primitives: HashMap::default(),
            members: HashMap::default(),
            impls: Vec::new(),
            alias_targets: HashMap::default(),
            exported_macros: HashSet::default(),
            pending_externs: Vec::new(),
            closed_until: 0,
            library: None,
            first_module: 0,
            first_def: 0,
            host: None,
            game: None,
            after_library: false,
            host_only: false,
            walking_host: false,
            frames: Vec::new(),
            current_module: 0,
            attached_impls: 0,
            binding_kind: DefKind::Local,
            ignore_unused: HashSet::default(),
            macro_words: HashSet::default(),
            std_modules: HashSet::default(),
            probe: None,
            completion: None,
        }
    }

    pub(super) fn new_module(
        &mut self,
        def: Option<DefId>,
        parent: Option<ModId>,
        external_file: bool,
    ) -> ModId {
        let id = self.modules.len();
        self.modules.push(Module {
            def,
            parent,
            names: Names::default(),
            imports: Vec::new(),
            globs: Vec::new(),
            external_file,
            crate_root: parent.map_or(id, |p| self.modules[p].crate_root),
            externs: Vec::new(),
        });
        if let Some(def) = def {
            self.module_of_def.insert(def, id);
        }
        id
    }

    pub(super) fn new_def(
        &mut self,
        kind: DefKind,
        name: &Ident,
        decl: Span,
        docs: Vec<String>,
        parent: Option<DefId>,
    ) -> DefId {
        self.out.defs.push(Def {
            kind,
            name: name.name.clone(),
            name_span: name.span,
            decl,
            docs,
            parent,
            mutable: false,
            shorthand: false,
            params: Vec::new(),
        });
        DefId(self.out.defs.len() as u32 - 1)
    }

    /// `res` for the first segment `name` of a path; when nothing in scope
    /// has that name and more segments follow (`f32::from_bits`), the
    /// primitive type's definition. A primitive on its own stays a built-in
    /// type.
    pub(super) fn or_primitive(&self, name: &str, more: bool, res: Res) -> Res {
        match self.primitives.get(name) {
            // A glob import from a crate that isn't known (`use
            // bevy::prelude::*;` in a mod) might hold anything: it doesn't
            // hide the primitive types, which the prelude's code names too.
            Some(&def) if more && matches!(res, Res::NotFound | Res::External) => Res::Def(def),
            _ => self.as_module(res),
        }
    }

    /// The definition standing for a primitive type, created by its first
    /// `impl`.
    pub(super) fn primitive(&mut self, name: &Ident, decl: Span) -> DefId {
        if let Some(&def) = self.primitives.get(&name.name) {
            return def;
        }
        let def = self.new_def(DefKind::Primitive, name, decl, Vec::new(), None);
        self.primitives.insert(name.name.clone(), def);
        def
    }

    /// The type or trait an impl's methods belong to, for its type
    /// `self_ty` written in `module` (not a reference or an alias).
    fn impl_owner(
        &mut self,
        self_ty: &oxeon_syntax::ast::Ty,
        module: ModId,
        header: Span,
    ) -> Option<DefId> {
        match &self_ty.kind {
            TyKind::Path(path) => {
                match self.resolve_path_in_module(module, path, Ns::Type, &mut HashSet::default()) {
                    Res::Def(d) => Some(d),
                    // `impl u32 { .. }` (only the prelude may write
                    // that), or `impl Mul<Vec3> for f32`.
                    _ => path
                        .as_ident()
                        .filter(|i| is_primitive(&i.name))
                        .map(|i| self.primitive(i, header)),
                }
            }
            // `impl dyn Any { .. }`: the trait object's own methods.
            TyKind::DynTrait(bounds) => bounds
                .iter()
                .find_map(|b| match b {
                    GenericBound::Trait {
                        path, maybe: false, ..
                    } => match self.resolve_path_in_module(
                        module,
                        path,
                        Ns::Type,
                        &mut HashSet::default(),
                    ) {
                        Res::Def(d) if self.out.defs[d.0 as usize].kind == DefKind::Trait => {
                            Some(d)
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .map(|tr| self.dyn_owner(tr, header)),
            _ => None,
        }
    }

    /// The definition holding `dyn Trait`'s own methods.
    pub(super) fn dyn_owner(&mut self, tr: DefId, decl: Span) -> DefId {
        if let Some(&def) = self.out.dyn_owners.get(&tr) {
            return def;
        }
        let name = Ident {
            name: format!("dyn {}", self.out.defs[tr.0 as usize].name),
            span: decl,
        };
        let def = self.new_def(DefKind::Primitive, &name, decl, Vec::new(), None);
        self.out.dyn_owners.insert(tr, def);
        def
    }

    pub(super) fn refer(&mut self, span: Span, def: DefId) {
        self.out.references.push(Reference { span, def });
    }

    /// Adds `def` to a namespace, reporting a clash with an earlier one.
    pub(super) fn declare(
        names: &mut Names,
        ns: Ns,
        def: DefId,
        defs: &[Def],
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let d = &defs[def.0 as usize];
        let map = match ns {
            Ns::Type => &mut names.types,
            Ns::Value => &mut names.values,
            Ns::Macro => &mut names.macros,
        };
        if let Some(&previous) = map.get(&d.name) {
            let p = &defs[previous.0 as usize];
            let what = if d.kind == DefKind::Field {
                "field"
            } else {
                "name"
            };
            diagnostics.push(
                Diagnostic::error(
                    format!("the {what} `{}` is defined multiple times", d.name),
                    d.name_span,
                )
                .with_label(
                    p.name_span,
                    format!("previous definition of `{}` here", d.name),
                ),
            );
            return;
        }
        map.insert(d.name.clone(), def);
    }

    pub(super) fn declare_in_module(&mut self, module: ModId, ns: Ns, def: DefId) {
        let game = Some(module) == self.game;
        if !(self.host_only && game) {
            let before = self.out.diagnostics.len();
            Self::declare(
                &mut self.modules[module].names,
                ns,
                def,
                &self.out.defs,
                &mut self.out.diagnostics,
            );
            // Two items of one name in one module: rustc's E0428.
            if self.out.diagnostics.len() > before
                && let Some(d) = self.out.diagnostics.last_mut()
            {
                let name = &self.out.defs[def.0 as usize].name;
                let previous = self.modules[module].names.get(ns, name);
                let what =
                    previous.map_or("type", |p| kind_word(self.out.defs[p.0 as usize].kind, ns));
                if let Some(label) = d.labels.last_mut() {
                    label.message = format!("previous definition of the {what} `{name}` here");
                }
                d.code = Some("E0428");
                d.notes.push(format!(
                    "`{name}` must be defined only once in the {} namespace of this module",
                    ns_word(ns)
                ));
            }
        }
        // The game's items are in `bevy` too.
        if game && let Some(host) = self.host {
            let names = &mut self.modules[host].names;
            let map = match ns {
                Ns::Type => &mut names.types,
                Ns::Value => &mut names.values,
                Ns::Macro => &mut names.macros,
            };
            map.entry(self.out.defs[def.0 as usize].name.clone())
                .or_insert(def);
        }
    }

    /// The module the game's items are collected and walked in
    /// ([`Resolver::game`]), and `bevy` (`host`), made on first use.
    pub(super) fn game_module(&mut self) -> ModId {
        if self.host.is_none() {
            self.host = Some(self.new_module(None, None, false));
        }
        match self.game {
            Some(g) => g,
            None => {
                let g = self.new_module(None, None, false);
                self.game = Some(g);
                g
            }
        }
    }

    pub(super) fn declare_member(&mut self, owner: DefId, ns: Ns, def: DefId) {
        let names = self.members.entry(owner).or_default();
        Self::declare(names, ns, def, &self.out.defs, &mut self.out.diagnostics);
    }

    /// The declaration header of an item: from its first keyword up to its
    /// body (`{`), terminator (`;`) or initializer (`=`).
    pub(super) fn header(
        &self,
        item_span: Span,
        attrs: &[Attribute],
        name_end: u32,
        stop_at_eq: bool,
    ) -> Span {
        let after_attrs = attrs
            .iter()
            .map(|a| a.span.end)
            .max()
            .unwrap_or(item_span.start);
        let text = &self.source[after_attrs as usize..item_span.end as usize];
        let start = after_attrs + (text.len() - text.trim_start().len()) as u32;
        let tail = &self.source[name_end as usize..item_span.end as usize];
        let mut depth = 0i32;
        let mut end = item_span.end;
        for (i, c) in tail.char_indices() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                '{' | ';' if depth <= 0 => {
                    end = name_end + i as u32;
                    break;
                }
                '=' if stop_at_eq && depth <= 0 && !tail[i..].starts_with("=>") => {
                    end = name_end + i as u32;
                    break;
                }
                _ => {}
            }
        }
        let header = &self.source[start as usize..end as usize];
        Span::new(start, start + header.trim_end().len() as u32)
    }

    // ---- Collection ----------------------------------------------------------

    pub(super) fn collect_items(&mut self, items: &'a [Item], module: ModId) {
        for item in items {
            // The root's items after the library are the game's.
            let target = if module == 0 && self.after_library {
                self.game_module()
            } else {
                module
            };
            self.host_only = target != module && has_attr(item, HOST_ONLY_ATTR);
            self.collect_item(item, target);
            self.host_only = false;
            if module == 0 && is_library(item) {
                self.after_library = true;
            }
        }
    }

    pub(super) fn collect_item(&mut self, item: &'a Item, module: ModId) {
        let parent = self.modules[module].def;
        let doc = docs(&item.attrs);
        match &item.kind {
            ItemKind::Fn(f) => {
                let decl = self.header(item.span, &item.attrs, f.sig.name.span.end, false);
                let def = self.new_def(DefKind::Function, &f.sig.name, decl, doc, parent);
                self.out.defs[def.0 as usize].params = params_of(&f.sig);
                self.declare_in_module(module, Ns::Value, def);
            }
            ItemKind::Struct(s) => {
                let decl = self.header(item.span, &item.attrs, s.name.span.end, false);
                let def = self.new_def(DefKind::Struct, &s.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                if !matches!(s.fields, VariantData::Named(_)) {
                    // Tuple and unit structs are also constructors. A clash
                    // there was already reported in the type namespace.
                    if !self.host_only {
                        self.modules[module]
                            .names
                            .values
                            .entry(s.name.name.clone())
                            .or_insert(def);
                    }
                    // A game's, in `bevy` too (`bevy::prelude::ChildOf(e)`).
                    if Some(module) == self.game
                        && let Some(host) = self.host
                    {
                        self.modules[host]
                            .names
                            .values
                            .entry(s.name.name.clone())
                            .or_insert(def);
                    }
                }
                self.out.defs[def.0 as usize].params = tuple_params(&s.fields);
                self.collect_fields(&s.fields, def);
                self.record_field_scopes(&s.fields, def, module);
            }
            ItemKind::Enum(e) => {
                let decl = self.header(item.span, &item.attrs, e.name.span.end, false);
                let def = self.new_def(DefKind::Enum, &e.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                for v in &e.variants {
                    let vdef =
                        self.new_def(DefKind::Variant, &v.name, v.span, docs(&v.attrs), Some(def));
                    self.declare_member(def, Ns::Type, vdef);
                    self.members
                        .entry(def)
                        .or_default()
                        .values
                        .insert(v.name.name.clone(), vdef);
                    self.out.defs[vdef.0 as usize].params = tuple_params(&v.fields);
                    self.collect_fields(&v.fields, vdef);
                }
            }
            ItemKind::Trait(t) => {
                let decl = self.header(item.span, &item.attrs, t.name.span.end, false);
                let def = self.new_def(DefKind::Trait, &t.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                for assoc in &t.items {
                    if let Some((ns, adef)) = self.collect_assoc(assoc, Some(def)) {
                        self.declare_member(def, ns, adef);
                    }
                }
            }
            ItemKind::Impl(i) => {
                // Members are attached to the type once all types are known.
                let mut defs = Vec::new();
                for assoc in &i.items {
                    if let Some((ns, adef)) = self.collect_assoc(assoc, None) {
                        defs.push((self.out.defs[adef.0 as usize].name.clone(), ns, adef));
                    }
                }
                let header = self.header(item.span, &item.attrs, i.self_ty.span.end, false);
                self.impls.push(PendingImpl {
                    module,
                    item: i,
                    defs,
                    header,
                });
            }
            ItemKind::Mod(m) => {
                let decl = self.header(item.span, &item.attrs, m.name.span.end, false);
                let def = self.new_def(DefKind::Module, &m.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                let in_std = (KNOWN_EXTERNAL.contains(&m.name.name.as_str())
                    && (self.modules[module].parent.is_none() || self.library == Some(module)))
                    || self.std_modules.contains(&module);
                let child = self.new_module(Some(def), Some(module), m.items.is_none());
                if in_std {
                    self.std_modules.insert(child);
                }
                if item.attrs.iter().any(|a| {
                    a.path
                        .segments
                        .last()
                        .is_some_and(|s| s.ident.name == LIBRARY_ATTR)
                }) {
                    self.modules[child].crate_root = child;
                    self.library = Some(child);
                }
                for attr in &item.attrs {
                    let name = attr.path.segments.last().map(|s| s.ident.name.as_str());
                    let crate_root = match name {
                        // The module holding the dependencies: its
                        // attribute lists the crate's own.
                        Some(EXTERN_ATTR) => {
                            self.closed_until = item.span.end;
                            self.modules[module].crate_root
                        }
                        // A dependency's root.
                        Some(CRATE_ATTR) => {
                            self.modules[child].crate_root = child;
                            child
                        }
                        _ => continue,
                    };
                    let text = self.source.get(attr.span.range()).unwrap_or("");
                    // Its dependencies are the root's own, or siblings.
                    let siblings = if name == Some(EXTERN_ATTR) {
                        child
                    } else {
                        module
                    };
                    for (alias, target) in attr_pairs(text) {
                        self.pending_externs
                            .push((crate_root, alias, target, siblings));
                    }
                }
                if let Some(items) = &m.items {
                    self.collect_items(items, child);
                }
            }
            ItemKind::Const(c) => {
                if let Some(name) = &c.name {
                    let decl = self.header(item.span, &item.attrs, name.span.end, true);
                    let def = self.new_def(DefKind::Const, name, decl, doc, parent);
                    self.declare_in_module(module, Ns::Value, def);
                }
            }
            ItemKind::Static(s) => {
                let decl = self.header(item.span, &item.attrs, s.name.span.end, true);
                let def = self.new_def(DefKind::Static, &s.name, decl, doc, parent);
                // `static mut`: used only in `unsafe` code.
                self.out.defs[def.0 as usize].mutable = s.mutability == Mutability::Mut;
                self.declare_in_module(module, Ns::Value, def);
            }
            ItemKind::TypeAlias(t) => {
                let decl = self.header(item.span, &item.attrs, t.name.span.end, false);
                let def = self.new_def(DefKind::TypeAlias, &t.name, decl, doc, parent);
                self.declare_in_module(module, Ns::Type, def);
                if let Some(ty) = &t.ty {
                    self.alias_targets.insert(def, (ty, module));
                }
            }
            ItemKind::MacroRules { name, .. } => {
                let after_attrs = item
                    .attrs
                    .iter()
                    .map(|a| a.span.end)
                    .max()
                    .unwrap_or(item.span.start);
                let decl = self.trimmed(Span::new(after_attrs, name.span.end));
                let def = self.new_def(DefKind::Macro, name, decl, doc, parent);
                if item.attrs.iter().any(|a| {
                    a.path
                        .segments
                        .last()
                        .is_some_and(|s| s.ident.name == "macro_export")
                }) {
                    self.exported_macros.insert(def);
                }
                // A macro defined again shadows the one before, as in Rust.
                match self.modules[module].names.macros.get_mut(&name.name) {
                    Some(before) => *before = def,
                    None => self.declare_in_module(module, Ns::Macro, def),
                }
            }
            ItemKind::Use(tree) => self.collect_use(tree, module, &[], false),
            ItemKind::MacroCall(_) => {}
        }
    }

    pub(super) fn trimmed(&self, span: Span) -> Span {
        let text = &self.source[span.range()];
        let start = span.start + (text.len() - text.trim_start().len()) as u32;
        Span::new(start, span.end)
    }

    /// Records where each private field of the struct `owner`, declared
    /// in `module`, is visible (`Resolution::field_scopes`).
    pub(super) fn record_field_scopes(
        &mut self,
        fields: &VariantData,
        owner: DefId,
        module: ModId,
    ) {
        let fields: Vec<(String, &Visibility)> = match fields {
            VariantData::Named(fs) => fs
                .iter()
                .filter_map(|f| Some((f.name.as_ref()?.name.clone(), &f.vis)))
                .collect(),
            VariantData::Tuple(fs) => (fs.iter().enumerate())
                .map(|(i, f)| (i.to_string(), &f.vis))
                .collect(),
            VariantData::Unit => return,
        };
        let host = self.after_library || self.walking_host;
        for (name, vis) in fields {
            if let Some(scope) = self.field_scope(vis, module, host) {
                self.out.field_scopes.insert((owner, name), scope as u32);
            }
        }
    }

    /// The module a field with `vis`, declared in `module`, is visible in
    /// (with its children); `None` for a public one. The library is one
    /// crate, and the game's items another: their private fields are
    /// visible all through them, and nowhere else.
    fn field_scope(&self, vis: &Visibility, module: ModId, host: bool) -> Option<ModId> {
        let m = self.privacy_module(module, host);
        if matches!(vis, Visibility::Public(_)) {
            return None;
        }
        if Some(m) == self.host {
            return Some(m);
        }
        if let Some(lib) = self.library
            && self.is_within(m, lib)
        {
            return Some(lib);
        }
        let Visibility::Restricted { path, .. } = vis else {
            return Some(m);
        };
        let first = path.segments.first().map(|s| s.ident.name.as_str());
        Some(match (first, path.segments.len()) {
            (Some("self"), 1) => m,
            (Some("super"), 1) => self.modules[m]
                .parent
                .map_or(m, |p| self.privacy_module(p, host)),
            // `pub(crate)`, and `pub(in path)` as if it were.
            _ => self.modules[m].crate_root,
        })
    }

    /// The module that counts for privacy: a block's items are its
    /// enclosing module's, and the root's items after the library are the
    /// game's (`host`).
    pub(super) fn privacy_module(&self, mut m: ModId, host: bool) -> ModId {
        while self.modules[m].def.is_none()
            && let Some(p) = self.modules[m].parent
            && Some(m) != self.library
        {
            m = p;
        }
        match self.host {
            Some(h) if (m == 0 && host) || Some(m) == self.game => h,
            _ => m,
        }
    }

    pub(super) fn is_within(&self, mut m: ModId, ancestor: ModId) -> bool {
        loop {
            if m == ancestor {
                return true;
            }
            match self.modules[m].parent {
                Some(p) => m = p,
                None => return false,
            }
        }
    }

    pub(super) fn collect_fields(&mut self, fields: &'a VariantData, owner: DefId) {
        if let VariantData::Named(fields) = fields {
            for field in fields {
                if let Some(name) = &field.name {
                    let def = self.new_def(
                        DefKind::Field,
                        name,
                        field.span,
                        docs(&field.attrs),
                        Some(owner),
                    );
                    self.declare_member(owner, Ns::Value, def);
                }
            }
        }
    }

    pub(super) fn collect_assoc(
        &mut self,
        assoc: &'a AssocItem,
        owner: Option<DefId>,
    ) -> Option<(Ns, DefId)> {
        let doc = docs(&assoc.attrs);
        Some(match &assoc.kind {
            AssocItemKind::Fn(f) => {
                let decl = self.header(assoc.span, &assoc.attrs, f.sig.name.span.end, false);
                let def = self.new_def(DefKind::Method, &f.sig.name, decl, doc, owner);
                self.out.defs[def.0 as usize].params = params_of(&f.sig);
                (Ns::Value, def)
            }
            AssocItemKind::Const { name, .. } => {
                let decl = self.header(assoc.span, &assoc.attrs, name.span.end, true);
                (
                    Ns::Value,
                    self.new_def(DefKind::AssocConst, name, decl, doc, owner),
                )
            }
            AssocItemKind::Type { name, .. } => {
                let decl = self.header(assoc.span, &assoc.attrs, name.span.end, true);
                (
                    Ns::Type,
                    self.new_def(DefKind::AssocType, name, decl, doc, owner),
                )
            }
            AssocItemKind::MacroCall(_) => return None,
        })
    }

    pub(super) fn collect_use(
        &mut self,
        tree: &'a UseTree,
        module: ModId,
        prefix: &[&'a Ident],
        prefix_global: bool,
    ) {
        let extend = |path: &'a Path| -> (Vec<&'a Ident>, bool) {
            let mut segments = prefix.to_vec();
            segments.extend(path.segments.iter().map(|s| &s.ident));
            (segments, prefix_global || path.global)
        };
        match &tree.kind {
            UseTreeKind::Simple { path, rename } => {
                let (mut segments, global) = extend(path);
                // `use a::b::{self}` imports `b` itself.
                if segments.len() > 1 && segments.last().is_some_and(|s| s.name == "self") {
                    segments.pop();
                }
                let Some(last) = segments.last() else { return };
                let name = rename
                    .as_ref()
                    .map_or(last.name.clone(), |r| r.name.clone());
                if name == "_" {
                    return;
                }
                self.modules[module].imports.push(Import {
                    name,
                    global,
                    segments: segments.into_iter().cloned().collect(),
                    span: tree.span,
                });
            }
            UseTreeKind::Glob { prefix: p } => {
                let (segments, global) = extend(p);
                self.modules[module].globs.push(GlobImport {
                    global,
                    segments: segments.into_iter().cloned().collect(),
                });
            }
            UseTreeKind::Nested { prefix: p, trees } => {
                let (segments, global) = extend(p);
                for t in trees {
                    self.collect_use(t, module, &segments, global);
                }
            }
        }
    }

    /// Attaches the items of each `impl` block to the type it implements.
    pub(super) fn attach_impls(&mut self) {
        let impls = std::mem::take(&mut self.impls);
        for imp in &impls[self.attached_impls..] {
            let trait_ = imp.item.trait_ref.as_ref().and_then(|t| {
                match self.resolve_path_in_module(imp.module, t, Ns::Type, &mut HashSet::default())
                {
                    Res::Def(d) => Some(d),
                    _ => None,
                }
            });
            // `impl Shout for &str`: its methods belong with `str`.
            let mut self_ty = &imp.item.self_ty;
            let mut in_module = imp.module;
            let owner = loop {
                while let TyKind::Ref { ty, .. } = &self_ty.kind {
                    self_ty = ty;
                }
                // An alias (`impl Ext for Result<T>`): the aliased type.
                if let TyKind::Path(path) = &self_ty.kind
                    && let Res::Def(d) = self.resolve_path_in_module(
                        in_module,
                        path,
                        Ns::Type,
                        &mut HashSet::default(),
                    )
                    && let Some(&(target, module)) = self.alias_targets.get(&d)
                    && !std::ptr::eq(target, self_ty)
                {
                    self_ty = target;
                    in_module = module;
                    continue;
                }
                break self.impl_owner(self_ty, in_module, imp.header);
            };

            if owner.is_some() || trait_.is_some() {
                self.out.impls.push(ImplInfo {
                    self_ty: owner,
                    trait_,
                    span: imp.header,
                });
            }
            let Some(owner) = owner else {
                continue;
            };
            // `impl<T> Copy for Id<T> {}`: as `#[derive(Copy)]` (the checker
            // knows `Copy` without a definition).
            if trait_.is_none()
                && imp
                    .item
                    .trait_ref
                    .as_ref()
                    .and_then(|t| t.segments.last())
                    .is_some_and(|s| s.ident.name == "Copy")
            {
                self.out.copy_types.insert(owner);
                let copy_bound = |bounds: &[oxeon_syntax::ast::GenericBound]| {
                    bounds.iter().any(|b| {
                        matches!(b, oxeon_syntax::ast::GenericBound::Trait { path, .. }
                            if path.segments.last().is_some_and(|s| s.ident.name == "Copy"))
                    })
                };
                let generics = &imp.item.generics;
                let bounded = generics.params.iter().any(|p| match p {
                    oxeon_syntax::ast::GenericParam::Type { bounds, .. } => copy_bound(bounds),
                    _ => false,
                }) || generics.where_clause.iter().any(|w| match w {
                    oxeon_syntax::ast::WherePredicate::Bound { bounds, .. } => copy_bound(bounds),
                    _ => false,
                });
                if !bounded {
                    self.out.copy_any_args.insert(owner);
                }
            }
            for (name, ns, def) in &imp.defs {
                self.out.defs[def.0 as usize].parent = Some(owner);
                let names = self.members.entry(owner).or_default();
                let map = if *ns == Ns::Type {
                    &mut names.types
                } else {
                    &mut names.values
                };
                // Inherent and trait impls may legitimately repeat names
                // (e.g. `new` in both); keep the first. A field of the same
                // name gives way: a path (`Vec::len`) names the method, as
                // fields aren't in paths' namespace.
                match map.get(name) {
                    Some(old) if self.out.defs[old.0 as usize].kind == DefKind::Field => {
                        map.insert(name.clone(), *def);
                    }
                    _ => {
                        map.entry(name.clone()).or_insert(*def);
                    }
                }
            }
        }
        self.attached_impls = impls.len();
        self.impls = impls;
    }

    // ---- Lookup ----------------------------------------------------------------
}

/// What rustc calls a definition of `kind` in `ns` in its "defined
/// multiple times" errors: "previous definition of the type `X` here".
pub(super) fn kind_word(kind: DefKind, ns: Ns) -> &'static str {
    match (ns, kind) {
        (Ns::Macro, _) => "macro",
        (Ns::Value, _) => "value",
        (_, DefKind::Module) => "module",
        (_, DefKind::Trait) => "trait",
        _ => "type",
    }
}

/// A namespace, as rustc names it ("the type namespace of this module").
pub(super) fn ns_word(ns: Ns) -> &'static str {
    match ns {
        Ns::Type => "type",
        Ns::Value => "value",
        Ns::Macro => "macro",
    }
}
