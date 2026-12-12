//! Looking names and paths up in modules, scopes and the prelude.

use super::*;

impl<'a> Resolver<'a> {
    /// Looks `name` up as an item of `module`, following imports and globs.
    pub(super) fn lookup_in_module(
        &self,
        module: ModId,
        name: &str,
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        let m = &self.modules[module];
        if let Some(def) = m.names.get(ns, name) {
            return Res::Def(def);
        }
        if !visiting.insert((module, name.to_owned())) {
            return Res::NotFound; // import cycle
        }
        let mut result = Res::NotFound;
        for import in m.imports.iter().filter(|i| i.name == name) {
            match self.resolve_segments(module, import.global, &import.segments, ns, visiting) {
                Res::NotFound => {}
                found => {
                    result = found;
                    break;
                }
            }
        }
        if result == Res::NotFound {
            for glob in &m.globs {
                match self.resolve_segments(module, glob.global, &glob.segments, Ns::Type, visiting)
                {
                    Res::Module(target) => {
                        let found = self.lookup_in_module(target, name, ns, visiting);
                        if found != Res::NotFound {
                            result = found;
                            break;
                        }
                    }
                    Res::Def(owner) => {
                        if let Some(def) = self.members.get(&owner).and_then(|n| n.get(ns, name)) {
                            result = Res::Def(def);
                            break;
                        }
                    }
                    Res::External => result = Res::External,
                    Res::NotFound => {}
                }
            }
        }
        // Last, at the root, the game's items: a mod's own items, imports
        // and globs shadow them. An import from a crate the file doesn't
        // have (`use bevy_ui::Node;`, which rustc builds against Bevy's
        // crates) is the game's type of that name, as before.
        if matches!(result, Res::NotFound | Res::External)
            && module == 0
            && let Some(game) = self.game
        {
            match self.lookup_in_module(game, name, ns, visiting) {
                Res::NotFound => {}
                found => result = found,
            }
        }
        if result == Res::NotFound && m.external_file {
            result = Res::External;
        }
        visiting.remove(&(module, name.to_owned()));
        match result {
            Res::Def(def)
                if self.out.defs[def.0 as usize].kind == DefKind::Module && ns == Ns::Type =>
            {
                Res::Module(self.module_of_def[&def])
            }
            other => other,
        }
    }

    pub(super) fn as_module(&self, res: Res) -> Res {
        match res {
            Res::Def(def) => self
                .module_of_def
                .get(&def)
                .map_or(res, |&m| Res::Module(m)),
            other => other,
        }
    }

    /// Resolves an item path (as in `use`) relative to `module`.
    pub(super) fn resolve_segments<S: Borrow<Ident>>(
        &self,
        module: ModId,
        global: bool,
        segments: &[S],
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        let Some((first, rest)) = segments.split_first() else {
            return Res::NotFound;
        };
        let first: &Ident = first.borrow();
        let mut current = if global {
            Res::External // `::name` is always another crate
        } else {
            match first.name.as_str() {
                "crate" => Res::Module(self.modules[module].crate_root),
                "self" => Res::Module(self.named_module(module)),
                "super" => self.modules[self.named_module(module)]
                    .parent
                    .map_or(Res::NotFound, Res::Module),
                name => {
                    let ns_here = if rest.is_empty() { ns } else { Ns::Type };
                    // In a block's `use` (`fn main() { use Shape::*; }`), the
                    // names of the scopes around it too, as in Rust: a block's
                    // module has no definition of its own.
                    let mut found = self.lookup_in_module(module, name, ns_here, visiting);
                    let mut at = module;
                    while found == Res::NotFound
                        && self.modules[at].def.is_none()
                        && let Some(parent) = self.modules[at].parent
                    {
                        at = parent;
                        found = self.lookup_in_module(at, name, ns_here, visiting);
                    }
                    match found {
                        Res::NotFound if let Some(c) = self.extern_crate(module, name, ns_here) => {
                            Res::Module(c)
                        }
                        // `std`, `core` and `alloc` (and Rust's prelude) from
                        // any module, a block's included, as Rust's extern
                        // prelude.
                        // With the library a crate of its own, any of its
                        // root items.
                        Res::NotFound
                            if (KNOWN_EXTERNAL.contains(&name) || self.library.is_some())
                                && self.lookup_prelude(name, ns_here) != Res::NotFound =>
                        {
                            self.lookup_prelude(name, ns_here)
                        }
                        // An unknown first segment names another crate.
                        Res::NotFound if !rest.is_empty() && self.primitives.contains_key(name) => {
                            Res::Def(self.primitives[name])
                        }
                        // (Unless every crate is known.)
                        Res::NotFound
                            if (!rest.is_empty() || ns == Ns::Type)
                                && (!self.closed_at(first.span)
                                    || KNOWN_EXTERNAL.contains(&name)) =>
                        {
                            Res::External
                        }
                        res => self.as_module(res),
                    }
                }
            }
        };
        for (i, seg) in rest.iter().enumerate() {
            let ns_here = if i + 1 == rest.len() { ns } else { Ns::Type };
            current = self.step(current, &seg.borrow().name, ns_here, visiting);
        }
        current
    }

    /// Goes from `current` to its member `name`.
    pub(super) fn step(
        &self,
        current: Res,
        name: &str,
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        match current {
            Res::Module(m) => match name {
                "super" => self.modules[m].parent.map_or(Res::NotFound, Res::Module),
                "self" => Res::Module(m),
                _ => match self.lookup_in_module(m, name, ns, visiting) {
                    // In `bevy`, a module's name (`prelude`, `math`) leads to
                    // the same items, and a function or macro the game doesn't
                    // declare may be one the compiler knows (`default`,
                    // `info!`). A type, struct or constant it doesn't have
                    // (`bevy::prelude::Nope`) isn't there for the mod.
                    Res::NotFound if Some(m) == self.host => {
                        let lower = name.starts_with(|c: char| c.is_ascii_lowercase());
                        match ns {
                            _ if BEVY_KNOWN.contains(&name) => Res::External,
                            Ns::Type if lower => Res::Module(m),
                            _ if lower => Res::External,
                            _ => Res::NotFound,
                        }
                    }
                    // In `std`, `core` and `alloc`, what the compiler knows by
                    // name (`std::cmp::PartialEq`, `std::marker::Copy`) isn't
                    // declared; anything else missing is an error, naming it.
                    Res::NotFound
                        if self.std_modules.contains(&m)
                            && (RUST_PRELUDE.contains(&name) || COMPILER_KNOWN.contains(&name)) =>
                    {
                        Res::External
                    }
                    res => self.as_module(res),
                },
            },
            Res::Def(owner) => match self.members.get(&owner).and_then(|n| n.get(ns, name)) {
                Some(def) => Res::Def(def),
                // Traits implemented elsewhere (derives, std) may add members.
                // (A function a trait gives it, `Mode::default`, may be
                // anything lowercase: the type checker looks.)
                None if self.out.defs[owner.0 as usize].kind == DefKind::Enum
                    && !name.starts_with(|c: char| c.is_ascii_lowercase()) =>
                {
                    Res::NotFound
                }
                None => Res::External,
            },
            Res::External | Res::NotFound => current,
        }
    }

    pub(super) fn resolve_path_in_module(
        &self,
        module: ModId,
        path: &Path,
        ns: Ns,
        visiting: &mut HashSet<(ModId, String)>,
    ) -> Res {
        let segments: Vec<&Ident> = path.segments.iter().map(|s| &s.ident).collect();
        self.resolve_segments(module, path.global, &segments, ns, visiting)
    }

    /// Reports `use` items that point into this file but name nothing.
    pub(super) fn check_imports(&mut self) {
        let mut problems = Vec::new();
        let mut refs = Vec::new();
        for module in (0..self.modules.len()).filter(|&m| m == 0 || m >= self.first_module) {
            for import in &self.modules[module].imports {
                let found = [Ns::Type, Ns::Value, Ns::Macro]
                    .into_iter()
                    .map(|ns| {
                        self.resolve_segments(
                            module,
                            import.global,
                            &import.segments,
                            ns,
                            &mut HashSet::default(),
                        )
                    })
                    .find(|r| *r != Res::NotFound);
                match found {
                    None if self.points_into_file(module, import.global, &import.segments) => {
                        problems.push((
                            import.span,
                            import
                                .segments
                                .iter()
                                .map(|s| s.name.as_str())
                                .collect::<Vec<_>>()
                                .join("::"),
                        ));
                    }
                    _ => {}
                }
                // Link each segment that names something in this file.
                self.link_segments(module, import.global, &import.segments, &mut refs);
            }
            for glob in &self.modules[module].globs {
                self.link_segments(module, glob.global, &glob.segments, &mut refs);
            }
        }
        for (span, path) in problems {
            self.out.diagnostics.push(
                Diagnostic::error(format!("unresolved import `{path}`"), span).with_code("E0432"),
            );
        }
        self.check_import_clashes();
        // Imports point at a whole `use` tree; a "did you mean" needs the
        // missing segment, which the path walk in bodies reports instead.
        for (span, def) in refs {
            self.refer(span, def);
        }
    }

    /// An import beside an item of its name, in a namespace both have
    /// (`use a::X; struct X;`, or `use crate::Health;` beside a mod's own
    /// `Health`): rustc's E0255. A glob import is shadowed instead, and so
    /// is any import by a `macro_rules!` macro, which is in textual scope,
    /// unless it's `#[macro_export]`ed into the crate root.
    fn check_import_clashes(&mut self) {
        let mut clashes = Vec::new();
        for module in (0..self.modules.len()).filter(|&m| m == 0 || m >= self.first_module) {
            let m = &self.modules[module];
            for import in m.imports.iter().filter(|i| i.name != "_") {
                let clash = [Ns::Type, Ns::Value, Ns::Macro].into_iter().find_map(|ns| {
                    let item = m.names.get(ns, &import.name)?;
                    if ns == Ns::Macro && !(module == 0 && self.exported_macros.contains(&item)) {
                        return None;
                    }
                    let res = self.resolve_segments(
                        module,
                        import.global,
                        &import.segments,
                        ns,
                        &mut HashSet::default(),
                    );
                    let imported = self.def_of(res)?;
                    Some((item, imported, ns))
                });
                if let Some(clash) = clash {
                    clashes.push((import.span, clash));
                }
            }
        }
        for (span, (item, imported, ns)) in clashes {
            let d = &self.out.defs[item.0 as usize];
            let what = collect::kind_word(self.out.defs[imported.0 as usize].kind, ns);
            self.out.diagnostics.push(
                Diagnostic::error(
                    format!("the name `{}` is defined multiple times", d.name),
                    d.name_span,
                )
                .with_code("E0255")
                .with_label(
                    span,
                    format!("previous import of the {what} `{}` here", d.name),
                )
                .with_note(format!(
                    "`{}` must be defined only once in the {} namespace of this module",
                    d.name,
                    collect::ns_word(ns)
                )),
            );
        }
    }

    /// Whether a path can only refer to items in this file.
    pub(super) fn points_into_file<S: Borrow<Ident>>(
        &self,
        module: ModId,
        global: bool,
        segments: &[S],
    ) -> bool {
        if global || segments.is_empty() {
            return false;
        }
        let first = segments[0].borrow().name.as_str();
        matches!(first, "crate" | "self" | "super")
            || matches!(
                self.lookup_in_module(module, first, Ns::Type, &mut HashSet::default()),
                Res::Def(_) | Res::Module(_)
            )
            || self.extern_crate(module, first, Ns::Type).is_some()
            // Into the library (`std::mem`), which is in the file too.
            || (self.library.is_some()
                && matches!(
                    self.lookup_prelude(first, Ns::Type),
                    Res::Def(_) | Res::Module(_)
                ))
            || (self.closed_at(segments[0].borrow().span) && !KNOWN_EXTERNAL.contains(&first))
    }

    pub(super) fn link_segments<S: Borrow<Ident>>(
        &self,
        module: ModId,
        global: bool,
        segments: &[S],
        refs: &mut Vec<(Span, DefId)>,
    ) {
        for i in 0..segments.len() {
            if matches!(
                segments[i].borrow().name.as_str(),
                "crate" | "self" | "super"
            ) {
                continue;
            }
            for ns in [Ns::Type, Ns::Value, Ns::Macro] {
                if let Some(def) = self.def_of(self.resolve_segments(
                    module,
                    global,
                    &segments[..=i],
                    ns,
                    &mut HashSet::default(),
                )) {
                    refs.push((segments[i].borrow().span, def));
                    break;
                }
            }
        }
    }

    pub(super) fn def_of(&self, res: Res) -> Option<DefId> {
        match res {
            Res::Def(def) => Some(def),
            Res::Module(m) => self.modules[m].def,
            _ => None,
        }
    }

    // ---- Bodies ----------------------------------------------------------------

    /// Looks a single name up through the local scopes, then the items
    /// visible from here.
    pub(super) fn lookup_local_or_item(&self, name: &str, ns: Ns) -> Option<DefId> {
        match self.lookup_name(name, ns) {
            Res::Def(d) => Some(d),
            Res::Module(m) => self.modules[m].def,
            _ => None,
        }
    }

    pub(super) fn lookup_name(&self, name: &str, ns: Ns) -> Res {
        if name == "Self" && ns == Ns::Type {
            return self
                .frames
                .iter()
                .rev()
                .find_map(|f| f.self_ty)
                .unwrap_or(Res::NotFound);
        }
        for frame in self.frames.iter().rev() {
            if let Some(def) = frame.names.get(ns, name) {
                return Res::Def(def);
            }
            if let Some(m) = frame.module {
                match self.lookup_in_module(m, name, ns, &mut HashSet::default()) {
                    Res::NotFound => {}
                    found => return found,
                }
            }
        }
        // An item declared in a block (`fn main() { impl fmt::Display for
        // Tag { .. } }`) sees the names around the block too.
        let mut at = self.current_module;
        let mut found = self.lookup_in_module(at, name, ns, &mut HashSet::default());
        while found == Res::NotFound
            && self.modules[at].def.is_none()
            && let Some(parent) = self.modules[at].parent
        {
            at = parent;
            found = self.lookup_in_module(at, name, ns, &mut HashSet::default());
        }
        match found {
            Res::NotFound => self
                .extern_crate(self.current_module, name, ns)
                .map(Res::Module)
                .unwrap_or_else(|| self.lookup_prelude(name, ns)),
            found => found,
        }
    }

    /// An item of the prelude (after the program, at the root), which
    /// every module of a package sees, as in Rust.
    pub(super) fn lookup_prelude(&self, name: &str, ns: Ns) -> Res {
        // The library's root items, from any module.
        if let Some(library) = self.library {
            let found = self.lookup_in_module(library, name, ns, &mut HashSet::default());
            if found != Res::NotFound {
                return self.as_module(found);
            }
        }
        let rust_prelude = KNOWN_EXTERNAL.contains(&name) || RUST_PRELUDE.contains(&name);
        let from_prelude = |found: Res| match found {
            Res::Def(def) if self.closed_until > 0 => {
                self.out.defs[def.0 as usize].name_span.start >= self.closed_until
            }
            // In a single file, where the prelude starts isn't known: Rust's
            // prelude (`Option`, `Some`, `Vec`, ..) and `std` are seen from
            // every module, as in Rust.
            Res::Def(_) => rust_prelude,
            _ => false,
        };
        let found = match self.modules[0].names.get(ns, name) {
            Some(def) => Res::Def(def),
            // `Some` and `Ok` are imported at the root.
            None if rust_prelude => self.lookup_in_module(0, name, ns, &mut HashSet::default()),
            None => Res::NotFound,
        };
        if from_prelude(found) {
            return self.as_module(found);
        }
        // The game's items, which the root's own may shadow there but not
        // here.
        let found = match self.game.and_then(|g| self.modules[g].names.get(ns, name)) {
            Some(def) => Res::Def(def),
            None => Res::NotFound,
        };
        if from_prelude(found) {
            self.as_module(found)
        } else {
            Res::NotFound
        }
    }

    /// The crate `name` names in `module`: one of its crate's
    /// dependencies, or a built-in one (`rand`, in the prelude).
    pub(super) fn extern_crate(&self, module: ModId, name: &str, ns: Ns) -> Option<ModId> {
        if ns != Ns::Type {
            return None;
        }
        let root = self.modules[module].crate_root;
        if let Some(&(_, m)) = self.modules[root].externs.iter().find(|(a, _)| a == name) {
            return Some(m);
        }
        // `bevy::..`: the game's items.
        if name == "bevy"
            && let Some(host) = self.host
        {
            return Some(host);
        }
        if BUILTIN_CRATES.contains(&name)
            && let Some(def) = self.modules[self.library.unwrap_or(0)]
                .names
                .get(Ns::Type, name)
        {
            return self.module_of_def.get(&def).copied();
        }
        None
    }

    /// Gives each crate root the crates its attribute lists.
    pub(super) fn link_externs(&mut self) {
        for (owner, alias, target, siblings) in std::mem::take(&mut self.pending_externs) {
            let found = self.modules[siblings]
                .names
                .get(Ns::Type, &target)
                .and_then(|def| self.module_of_def.get(&def).copied());
            if let Some(m) = found {
                self.modules[owner].externs.push((alias, m));
            }
        }
    }

    /// The module `self::` and `super::` start from in `module`: a
    /// block's module (`fn main() { use s::f; self::s::g() }`) has no name
    /// of its own, so as in Rust it's the named module around it.
    pub(super) fn named_module(&self, mut module: ModId) -> ModId {
        while self.modules[module].def.is_none()
            && let Some(parent) = self.modules[module].parent
        {
            module = parent;
        }
        module
    }

    pub(super) fn lookup_path(&self, path: &Path, ns: Ns) -> Res {
        let Some((first, rest)) = path.segments.split_first() else {
            return Res::NotFound;
        };
        if path.global {
            return Res::External;
        }
        let module = self.innermost_module();
        let first_ns = if rest.is_empty() { ns } else { Ns::Type };
        let mut current = match first.ident.name.as_str() {
            "crate" => Res::Module(self.modules[module].crate_root),
            "self" if !rest.is_empty() => Res::Module(self.named_module(module)),
            "super" => self.modules[self.named_module(module)]
                .parent
                .map_or(Res::NotFound, Res::Module),
            name => self.or_primitive(name, !rest.is_empty(), self.lookup_name(name, first_ns)),
        };
        for (i, seg) in rest.iter().enumerate() {
            let ns_here = if i + 1 == rest.len() { ns } else { Ns::Type };
            current = self.step(current, &seg.ident.name, ns_here, &mut HashSet::default());
        }
        current
    }

    pub(super) fn resolve_path(&mut self, path: &'a Path, ns: Ns) {
        self.resolve_path_res(path, ns);
    }

    /// Resolves a path used in a body or signature: links every segment it
    /// can, reports the errors it's sure about, and returns the result.
    pub(super) fn resolve_path_res(&mut self, path: &'a Path, ns: Ns) -> Res {
        if let (Some(probe), None, Some(last)) =
            (self.probe, &self.completion, path.segments.last())
            && last.ident.span.start <= probe
            && probe <= last.ident.span.end
        {
            self.completion = Some(self.complete_path(path, ns));
        }
        for seg in &path.segments {
            self.walk_generic_args(seg.args.as_ref());
        }
        if path.global {
            return Res::External;
        }
        let module = self.innermost_module();
        let mut current = Res::NotFound;
        let count = path.segments.len();
        for (i, seg) in path.segments.iter().enumerate() {
            let last = i + 1 == count;
            let ns_here = if last { ns } else { Ns::Type };
            let name = seg.ident.name.as_str();
            let next = if i == 0 {
                match name {
                    "crate" => Res::Module(self.modules[module].crate_root),
                    "self" if !last => Res::Module(self.named_module(module)),
                    "super" => self.modules[self.named_module(module)]
                        .parent
                        .map_or(Res::NotFound, Res::Module),
                    "Self" => {
                        let res = self.lookup_name("Self", Ns::Type);
                        if res == Res::NotFound {
                            self.out.diagnostics.push(Diagnostic::error(
                                "`Self` is only available in impls, traits, and type definitions",
                                seg.ident.span,
                            ));
                        }
                        res
                    }
                    _ => {
                        let mut res = self.lookup_name(name, ns_here);
                        // `Struct { .. }` may also name a variant through a
                        // glob or `Self`; a value path may name a tuple struct.
                        if res == Res::NotFound && last && ns == Ns::Type {
                            res = self.lookup_name(name, Ns::Value);
                        }
                        let res = self.or_primitive(name, !last, res);
                        if !last && matches!(res, Res::NotFound | Res::External) {
                            self.report_unknown_crate(&seg.ident);
                        } else if last && res == Res::NotFound {
                            self.report_unknown_name(&seg.ident, ns);
                        }
                        res
                    }
                }
            } else {
                let res = self.step(current, name, ns_here, &mut HashSet::default());
                let res = if res == Res::NotFound && last && ns == Ns::Type {
                    // `Enum::Variant { .. }` is a value-namespace member.
                    self.step(current, name, Ns::Value, &mut HashSet::default())
                } else {
                    res
                };
                if res == Res::NotFound {
                    self.report_missing_member(current, &seg.ident);
                }
                res
            };
            if let Some(def) = self.def_of(next) {
                // `Self` refers to the type, but the link belongs to the keyword.
                self.refer(seg.ident.span, def);
            }
            current = next;
            if matches!(current, Res::External | Res::NotFound) {
                break;
            }
        }
        current
    }
}
