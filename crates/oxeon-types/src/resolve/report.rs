//! Errors and warnings about names, completions, and names in macros.

use super::*;

impl<'a> Resolver<'a> {
    /// Whether every name at `span` must be known.
    pub(super) fn closed_at(&self, span: Span) -> bool {
        span.start < self.closed_until
    }

    /// In a program whose crates are all known, a name that isn't defined.
    pub(super) fn report_unknown_name(&mut self, name: &Ident, ns: Ns) {
        if !self.closed_at(name.span)
            || is_primitive(&name.name)
            || ns == Ns::Macro
            || RUST_PRELUDE.contains(&name.name.as_str())
            || (self.host.is_some() && BEVY_KNOWN.contains(&name.name.as_str()))
        {
            return;
        }
        if self.modules[self.innermost_module()].external_file {
            return;
        }
        // What's in scope, for a suggestion.
        let pick = |names: &Names| -> Vec<String> {
            match ns {
                Ns::Type => names.types.keys().cloned().collect(),
                _ => names.values.keys().cloned().collect(),
            }
        };
        let mut candidates: Vec<String> = Vec::new();
        for frame in &self.frames {
            candidates.extend(pick(&frame.names));
            if let Some(m) = frame.module {
                candidates.extend(pick(&self.modules[m].names));
            }
        }
        candidates.extend(pick(&self.modules[self.current_module].names));
        if self.current_module == 0
            && let Some(game) = self.game
        {
            candidates.extend(pick(&self.modules[game].names));
        }
        if let Some(library) = self.library {
            candidates.extend(pick(&self.modules[library].names));
        }
        candidates.extend(RUST_PRELUDE.iter().map(|n| n.to_string()));
        candidates.retain(|c| !c.starts_with("__oxeon"));
        let (what, code) = match ns {
            Ns::Type => ("type", "E0412"),
            _ => ("value", "E0425"),
        };
        let mut d = Diagnostic::error(
            format!("cannot find {what} `{}` in this scope", name.name),
            name.span,
        )
        .with_code(code);
        if let Some(similar) = similar_name(&name.name, &candidates) {
            d = d
                .with_help(format!("a similar name exists: `{similar}`"))
                .with_fix(format!("Replace with `{similar}`"), name.span, similar);
        }
        self.out.diagnostics.push(d);
    }

    /// In a program whose crates are all known, `name::..` naming none of
    /// them.
    pub(super) fn report_unknown_crate(&mut self, name: &Ident) {
        if !self.closed_at(name.span) || KNOWN_EXTERNAL.contains(&name.name.as_str()) {
            return;
        }
        let module = self.innermost_module();
        if self.modules[module].external_file {
            return;
        }
        self.out.diagnostics.push(
            Diagnostic::error(
                format!(
                    "failed to resolve: use of undeclared crate or module `{}`",
                    name.name
                ),
                name.span,
            )
            .with_code("E0433")
            .with_help(format!(
                "to use a crate named `{}`, add it to `[dependencies]` in Oxeon.toml",
                name.name
            )),
        );
    }

    pub(super) fn report_missing_member(&mut self, owner: Res, name: &Ident) {
        let candidates: Vec<String> = match owner {
            Res::Module(m) => {
                let n = &self.modules[m].names;
                n.types.keys().chain(n.values.keys()).cloned().collect()
            }
            Res::Def(def) => self.members.get(&def).map_or_else(Vec::new, |n| {
                n.types.keys().chain(n.values.keys()).cloned().collect()
            }),
            _ => Vec::new(),
        };
        let suggestion = similar_name(&name.name, &candidates);
        // The game's API (`bevy::prelude::Nope`): what its bindings expose.
        if let Res::Module(m) = owner
            && Some(m) == self.host
        {
            let mut d = Diagnostic::error(
                format!("cannot find `{}` in `bevy`: the game doesn't expose it", name.name),
                name.span,
            )
            .with_note("a mod sees the game's API: Bevy's types it uses, and its own (its `oxeon-bindings.ox`)");
            if let Some(similar) = suggestion {
                d = d
                    .with_help(format!("a similar name exists: `{similar}`"))
                    .with_fix(format!("Replace with `{similar}`"), name.span, similar);
            }
            self.out.diagnostics.push(d);
            return;
        }
        let message = match owner {
            Res::Module(m) => {
                if self.modules[m].external_file {
                    return;
                }
                let module_name = self.modules[m].def.map_or("crate".to_owned(), |d| {
                    format!("`{}`", self.out.defs[d.0 as usize].name)
                });
                format!(
                    "cannot find `{}` in {}",
                    name.name,
                    if self.modules[m].crate_root == m {
                        "the crate root".to_owned()
                    } else {
                        format!("module {module_name}")
                    }
                )
            }
            Res::Def(def) => {
                let d = &self.out.defs[def.0 as usize];
                format!(
                    "no variant or associated item named `{}` found for enum `{}`",
                    name.name, d.name
                )
            }
            _ => return,
        };
        let mut diagnostic = Diagnostic::error(message, name.span);
        if let Some(similar) = suggestion {
            diagnostic = diagnostic
                .with_help(format!("a similar name exists: `{similar}`"))
                .with_fix(format!("Replace with `{similar}`"), name.span, similar);
        }
        self.out.diagnostics.push(diagnostic);
    }

    // ---- Completion ------------------------------------------------------------

    pub(super) fn complete_path(&self, path: &Path, ns: Ns) -> Completion {
        let in_type_position = ns == Ns::Type;
        if path.segments.len() == 1 && !path.global {
            return Completion {
                qualified: false,
                in_type_position,
                candidates: self.visible_names(),
            };
        }
        let qualifier = Path {
            global: path.global,
            segments: path.segments[..path.segments.len() - 1].to_vec(),
            span: path.span,
            qself: None,
        };
        let owner = self.lookup_path(&qualifier, Ns::Type);
        let mut candidates = Vec::new();
        let mut seen = HashSet::default();
        self.member_names(owner, &mut seen, &mut candidates, 0);
        // Variants live in both namespaces; list each definition once.
        candidates.sort();
        candidates.dedup();
        Completion {
            qualified: true,
            in_type_position,
            candidates,
        }
    }

    /// Every name visible at the current point of the walk: locals and
    /// generic parameters (innermost first), block items, then module items.
    pub(super) fn visible_names(&self) -> Vec<(String, DefId)> {
        let mut seen = HashSet::default();
        let mut out = Vec::new();
        for frame in self.frames.iter().rev() {
            Self::names_into(&frame.names, &mut seen, &mut out);
            if let Some(m) = frame.module {
                self.module_names(m, &mut seen, &mut out, 0);
            }
        }
        self.module_names(self.current_module, &mut seen, &mut out, 0);
        // The library's, which every module sees.
        if let Some(library) = self.library {
            self.module_names(library, &mut seen, &mut out, 0);
        }
        out.retain(|(name, _)| !name.starts_with("__oxeon"));
        out.sort();
        out.dedup();
        out
    }

    pub(super) fn names_into(
        names: &Names,
        seen: &mut HashSet<(u8, String)>,
        out: &mut Vec<(String, DefId)>,
    ) {
        for (tag, map) in [(0u8, &names.types), (1, &names.values), (2, &names.macros)] {
            for (name, &def) in map {
                if seen.insert((tag, name.clone())) {
                    out.push((name.clone(), def));
                }
            }
        }
    }

    /// A module's items, imports and glob imports.
    pub(super) fn module_names(
        &self,
        m: ModId,
        seen: &mut HashSet<(u8, String)>,
        out: &mut Vec<(String, DefId)>,
        depth: u8,
    ) {
        if depth > 4 {
            return; // glob cycles
        }
        let module = &self.modules[m];
        Self::names_into(&module.names, seen, out);
        for import in &module.imports {
            for (tag, ns) in [(0u8, Ns::Type), (1, Ns::Value), (2, Ns::Macro)] {
                let res = self.resolve_segments(
                    m,
                    import.global,
                    &import.segments,
                    ns,
                    &mut HashSet::default(),
                );
                if let Some(def) = self.def_of(res)
                    && seen.insert((tag, import.name.clone()))
                {
                    out.push((import.name.clone(), def));
                }
            }
        }
        for glob in &module.globs {
            let res = self.resolve_segments(
                m,
                glob.global,
                &glob.segments,
                Ns::Type,
                &mut HashSet::default(),
            );
            self.member_names(res, seen, out, depth + 1);
        }
        // The game's items, after the root's own.
        if m == 0
            && let Some(game) = self.game
        {
            self.module_names(game, seen, out, depth + 1);
        }
    }

    /// What can follow `owner::`.
    pub(super) fn member_names(
        &self,
        owner: Res,
        seen: &mut HashSet<(u8, String)>,
        out: &mut Vec<(String, DefId)>,
        depth: u8,
    ) {
        match owner {
            Res::Module(m) => self.module_names(m, seen, out, depth),
            Res::Def(def) => {
                if let Some(members) = self.members.get(&def) {
                    let mut all = Vec::new();
                    Self::names_into(members, seen, &mut all);
                    // Fields are reached with `.`, not `::`.
                    out.extend(
                        all.into_iter()
                            .filter(|(_, d)| self.out.defs[d.0 as usize].kind != DefKind::Field),
                    );
                }
            }
            Res::External | Res::NotFound => {}
        }
    }

    // ---- Lints -------------------------------------------------------------------

    /// Warns about variables that are never used.
    pub(super) fn report_unused(&mut self) {
        let used: HashSet<DefId> = self.out.references.iter().map(|r| r.def).collect();
        let mut warnings = Vec::new();
        for (i, d) in self.out.defs.iter().enumerate().skip(self.first_def) {
            let id = DefId(i as u32);
            if !matches!(d.kind, DefKind::Local | DefKind::Param)
                || used.contains(&id)
                || self.ignore_unused.contains(&id)
                || d.name.starts_with('_')
                || d.name == "self"
                || self.macro_words.contains(&d.name)
            {
                continue;
            }
            // In `Point { x }` the name is both the field and the variable,
            // so the fix has to keep the field name.
            let replacement = if d.shorthand {
                format!("{0}: _{0}", d.name)
            } else {
                format!("_{}", d.name)
            };
            warnings.push(
                Diagnostic::warning(format!("unused variable: `{}`", d.name), d.name_span)
                    .with_code("unused_variables")
                    .with_help(format!(
                        "if this is intentional, prefix it with an underscore: `_{}`",
                        d.name
                    ))
                    .with_fix(format!("Rename to `_{}`", d.name), d.name_span, replacement),
            );
        }
        self.out.diagnostics.extend(warnings);
    }

    pub(super) fn resolve_macro(&mut self, mac: &'a MacroCall) {
        match &mac.args {
            Some(MacroArgs::List(es)) => es.iter().for_each(|e| self.walk_expr(e)),
            Some(MacroArgs::Format(f)) => f.args.iter().for_each(|e| self.walk_expr(e)),
            Some(MacroArgs::Repeat { value, count }) => {
                self.walk_expr(value);
                self.walk_expr(count);
            }
            // The pattern's variables are seen by its guard alone.
            Some(MacroArgs::Matches { value, pat, guard }) => {
                self.walk_expr(value);
                self.with_frame(Frame::default(), |r| {
                    r.bind_pat(pat, pat.span);
                    if let Some(g) = guard {
                        r.walk_expr(g);
                    }
                });
            }
            Some(MacroArgs::Expansion(e)) => self.walk_expr(e),
            None => self.remember_macro_words(mac),
        }
        let path = &mac.path;
        if let [seg] = path.segments.as_slice()
            && let Some(def) = self.lookup_local_or_item(&seg.ident.name, Ns::Macro)
        {
            self.refer(seg.ident.span, def);
        }
    }

    /// Macro bodies aren't parsed; remember the words in them so the
    /// variables they mention don't count as unused.
    pub(super) fn remember_macro_words(&mut self, mac: &MacroCall) {
        let body = &self.source[mac.body.span.range()];
        for word in body.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if !word.is_empty() {
                self.macro_words.insert(word.to_owned());
            }
        }
    }
}
