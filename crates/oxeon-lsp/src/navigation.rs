//! Go to definition, find references, document highlights and hover, from
//! the name resolver.

use crate::line_index::LineIndex;
use lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Hover, HoverContents, Location, MarkupContent,
    MarkupKind, Position, Uri,
};
use std::rc::Rc;

use oxeon_syntax::Parse;
use oxeon_types::{DefId, DefKind, Resolution, TypeckResults};

/// A document's parse and name resolution, computed on demand.
///
/// The document is analyzed together with the preludes mods are compiled
/// with, appended after it (see [`crate::Document`]), so the editor knows
/// `Option`, `Commands` and the game's types. `text` is the whole text and
/// `doc_len` where the document ends: results that point past it (into the
/// prelude) are left out.
pub struct Analysis<'a> {
    pub text: &'a str,
    /// Where the document is in `text`: a mod's is at the start; a file of
    /// a package is somewhere in its program.
    pub doc_start: u32,
    pub doc_len: u32,
    /// The program's own text (its files), before the prelude.
    pub own_len: u32,
    /// The program's other files, for results in them.
    pub files: Vec<ProgramFile>,
    /// What analyzing `text` gave (shared by the requests on the same
    /// text: see [`crate::Analyses`]); its fields read as the analysis's.
    pub analyzed: Rc<Analyzed>,
    pub index: LineIndex<'a>,
}

impl std::ops::Deref for Analysis<'_> {
    type Target = Analyzed;
    fn deref(&self) -> &Analyzed {
        &self.analyzed
    }
}

/// What analyzing a text gives, for any document in it.
pub struct Analyzed {
    pub parse: Parse,
    /// Name resolution, plus the field and method uses (`.name`) the type
    /// checker linked, so navigation and rename cover those too.
    pub resolution: Resolution,
    pub types: TypeckResults,
    /// Borrow checker errors, once the file otherwise checks cleanly.
    pub borrow: Vec<oxeon_diagnostics::Diagnostic>,
    /// Unknown experimental features, and uses of ones it doesn't enable.
    pub features: Vec<oxeon_diagnostics::Diagnostic>,
    /// What its target refuses, as the compiler does: in a mod, its uses of
    /// the operating system; in a game's root module, a missing `plugin`.
    pub os: Vec<oxeon_diagnostics::Diagnostic>,
    /// For a program that calls its own macros (`macro_rules!`): every
    /// diagnostic, from analyzing its expansion as the compiler compiles
    /// it, placed in the text (at the call, for what's in one). Navigation
    /// and hover stay on the text as written.
    pub expanded: Option<Vec<oxeon_diagnostics::Diagnostic>>,
}

impl Analyzed {
    /// Parses, resolves and checks a program's `text`: its files
    /// (`own_len` bytes), then the prelude.
    pub fn new(
        text: &str,
        own_len: u32,
        experimental: &[String],
        target: oxeon_compiler::Target,
    ) -> Analyzed {
        ANALYSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let expanded = oxeon_syntax::expand_macros(&text[..own_len as usize]).map(|x| {
            let full = format!("{}{}", x.text, &text[own_len as usize..]);
            let own = x.text.len() as u32;
            let analyzed = Analyzed::new(&full, own, experimental, target);
            let mut all = x.diagnostics.clone();
            if all.is_empty() {
                all.extend(analyzed.own_diagnostics(own).cloned());
                all.extend(analyzed.codegen_diagnostics(own));
            }
            all.into_iter().map(|d| x.place(d)).collect()
        });
        let parse = oxeon_syntax::parse(text);
        let mut resolution = oxeon_types::resolve(&parse.file, text);
        let types = oxeon_types::check(&parse.file, &resolution);
        // Every function that type-checked is borrow-checked, whatever
        // errors the others have (not while the file doesn't parse).
        let borrow = if parse.diagnostics.is_empty() {
            let failed: Vec<oxeon_diagnostics::Span> = resolution
                .diagnostics
                .iter()
                .chain(&types.diagnostics)
                .filter(|d| d.severity == oxeon_diagnostics::Severity::Error)
                .map(|d| d.span)
                .collect();
            let cx = oxeon_mir::Context::new(&parse.file, &resolution, &types);
            oxeon_mir::borrowck_file_except(&cx, &parse.file, own_len as usize, &failed)
        } else {
            Vec::new()
        };
        let features = oxeon_types::features::check(
            &parse.file,
            text,
            &resolution,
            &types,
            own_len,
            experimental,
        );
        let os = if target.refuses_os() {
            oxeon_compiler::sandbox::os_uses(&resolution, &types, own_len as usize)
        } else if target == oxeon_compiler::Target::Game {
            oxeon_compiler::game_entry(&parse.file.items, own_len as usize)
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        resolution
            .references
            .extend(types.member_refs.iter().copied());
        Analyzed {
            parse,
            resolution,
            types,
            borrow,
            features,
            os,
            expanded,
        }
    }
}

impl Analyzed {
    /// What code generation says about a file that checks cleanly: functions
    /// it can't compile yet (notes) and systems that won't run (warnings).
    /// Without these, a mod would do less than it says with nothing shown.
    fn codegen_diagnostics(&self, own_len: u32) -> Vec<oxeon_diagnostics::Diagnostic> {
        let clean = self.parse.diagnostics.is_empty()
            && self.borrow.is_empty()
            && self
                .resolution
                .diagnostics
                .iter()
                .chain(&self.types.diagnostics)
                .all(|d| d.severity != oxeon_diagnostics::Severity::Error);
        if !clean {
            return Vec::new();
        }
        oxeon_codegen::generate(
            &self.parse.file,
            &self.resolution,
            &self.types,
            own_len as usize,
        )
        .notes
        .into_iter()
        // A closure's note has no source position (its caller's note
        // covers it). Types the editor doesn't know are usually the game's,
        // before its bindings are known: not the mod's problem.
        .filter(|d| {
            d.span.start < own_len
                && !d.message.starts_with("a closure ")
                && !d.message.contains("a type that isn't known yet")
                && !d.message.contains("a name from outside this file")
        })
        .collect()
    }

    /// [`Analysis::diagnostics`] for every file of the program, not only the
    /// document.
    fn own_diagnostics(
        &self,
        own_len: u32,
    ) -> impl Iterator<Item = &oxeon_diagnostics::Diagnostic> {
        let clean = self.parse.diagnostics.is_empty();
        let resolution = if clean {
            &self.resolution.diagnostics[..]
        } else {
            &[]
        };
        let types = if clean {
            &self.types.diagnostics[..]
        } else {
            &[]
        };
        let features = if clean { &self.features[..] } else { &[] };
        let os = if clean { &self.os[..] } else { &[] };
        self.parse
            .diagnostics
            .iter()
            .chain(resolution)
            .chain(types)
            .chain(features)
            .chain(os)
            .chain(self.borrow.iter())
            .filter(move |d| d.span.start < own_len)
    }
}

/// How many texts have been analyzed, in this process ([`crate::analyses_run`]).
pub(crate) static ANALYSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Another file of the program a document is in: where it is in the
/// program's text.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramFile {
    pub uri: Uri,
    pub start: u32,
    pub len: u32,
}

impl<'a> Analysis<'a> {
    /// The analysis of the document at `doc_start` in `text`, from what
    /// analyzing `text` gave.
    pub fn of(
        analyzed: Rc<Analyzed>,
        text: &'a str,
        doc_start: u32,
        doc_len: u32,
        own_len: u32,
        files: Vec<ProgramFile>,
    ) -> Self {
        Self {
            text,
            doc_start,
            doc_len,
            own_len,
            files,
            analyzed,
            index: LineIndex::window(text, doc_start, doc_len),
        }
    }

    /// Whether a span is in the document (not the prelude).
    pub fn in_doc(&self, span: oxeon_diagnostics::Span) -> bool {
        self.doc_start <= span.start && span.start < self.doc_start + self.doc_len
    }

    /// Where `span` is: in the document, or in another of the program's
    /// files. `None` in the prelude.
    pub fn location(&self, uri: &Uri, span: oxeon_diagnostics::Span) -> Option<Location> {
        if self.in_doc(span) {
            return Some(Location::new(uri.clone(), self.index.range(span)));
        }
        let f = self
            .files
            .iter()
            .find(|f| f.start <= span.start && span.start < f.start + f.len)?;
        let index = LineIndex::window(self.text, f.start, f.len);
        Some(Location::new(f.uri.clone(), index.range(span)))
    }

    /// What code generation says about a file that checks cleanly: functions
    /// it can't compile yet (notes) and systems that won't run (warnings).
    /// Without these, a mod would do less than it says with nothing shown.
    /// (A program with macros has them among [`Self::own_diagnostics`].)
    pub fn codegen_diagnostics(&self) -> Vec<oxeon_diagnostics::Diagnostic> {
        match self.expanded {
            Some(_) => Vec::new(),
            None => self.analyzed.codegen_diagnostics(self.own_len),
        }
    }

    /// Diagnostics to show. Name resolution and type errors are only
    /// reported once the file parses, so half-typed code doesn't produce
    /// follow-on noise.
    pub fn diagnostics(&self) -> impl Iterator<Item = &oxeon_diagnostics::Diagnostic> {
        self.own_diagnostics().filter(|d| self.in_doc(d.span))
    }

    /// [`Analysis::diagnostics`] for every file of the program, not only the
    /// document.
    pub fn own_diagnostics(&self) -> impl Iterator<Item = &oxeon_diagnostics::Diagnostic> {
        let expanded = self.expanded.as_deref();
        let own = match expanded {
            Some(_) => None,
            None => Some(self.analyzed.own_diagnostics(self.own_len)),
        };
        expanded
            .into_iter()
            .flatten()
            .chain(own.into_iter().flatten())
    }

    /// The type of a variable or parameter, when it's fully known.
    pub fn binding_type(&self, def: DefId) -> Option<String> {
        let ty = self.types.binding_types.get(&def)?;
        ty.is_known().then(|| ty.display(&self.resolution))
    }

    fn def_at(&self, position: Position) -> Option<DefId> {
        self.resolution.def_at(self.index.offset(position))
    }

    /// Where the type of what's under the cursor is declared: a variable's
    /// or parameter's, or else the innermost expression's there. For a type
    /// holding others (`Option<Player>`, `&[Enemy]`), each named type in it,
    /// the outer first, as rust-analyzer offers them; those without a file
    /// (the library's) are left out.
    pub fn type_definition(&self, uri: &Uri, position: Position) -> Vec<Location> {
        let offset = self.index.offset(position);
        let from_binding = self.def_at(position).and_then(|id| {
            matches!(
                self.resolution.def(id).kind,
                DefKind::Local | DefKind::Param
            )
            .then(|| self.types.binding_types.get(&id))
            .flatten()
        });
        let ty = from_binding.or_else(|| {
            self.types
                .expr_types
                .iter()
                .filter(|(span, _)| {
                    span.start <= offset && offset <= span.end && span.end <= self.own_len
                })
                .min_by_key(|(span, _)| span.end - span.start)
                .map(|(_, ty)| ty)
        });
        let Some(ty) = ty else {
            return Vec::new();
        };
        let mut defs = Vec::new();
        named_types(ty, &mut defs);
        defs.into_iter()
            .filter_map(|d| self.location(uri, self.resolution.def(d).name_span))
            .collect()
    }

    pub fn definition(&self, uri: &Uri, position: Position) -> Option<Location> {
        let def = self.resolution.def(self.def_at(position)?);
        // Prelude definitions have no file to go to; hover shows them.
        self.location(uri, def.name_span)
    }

    pub fn references(
        &self,
        uri: &Uri,
        position: Position,
        include_declaration: bool,
    ) -> Vec<Location> {
        let Some(id) = self.def_at(position) else {
            return Vec::new();
        };
        let mut spans = self.resolution.references_to(id);
        if include_declaration {
            spans.insert(0, self.resolution.def(id).name_span);
        }
        spans
            .into_iter()
            .filter_map(|s| self.location(uri, s))
            .collect()
    }

    pub fn highlights(&self, position: Position) -> Vec<DocumentHighlight> {
        let Some(id) = self.def_at(position) else {
            return Vec::new();
        };
        let declaration = std::iter::once((
            self.resolution.def(id).name_span,
            DocumentHighlightKind::WRITE,
        ));
        let uses = self
            .resolution
            .references_to(id)
            .into_iter()
            .map(|s| (s, DocumentHighlightKind::READ));
        declaration
            .chain(uses)
            .filter(|(span, _)| self.in_doc(*span))
            .map(|(span, kind)| DocumentHighlight {
                range: self.index.range(span),
                kind: Some(kind),
            })
            .collect()
    }

    /// The declaration in an `oxeon` code block, followed by its docs.
    pub fn hover(&self, position: Position) -> Option<Hover> {
        let offset = self.index.offset(position);
        let id = self.resolution.def_at(offset)?;
        let def = self.resolution.def(id);
        let mut decl = self.text[def.decl.range()]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        // `let total` becomes `let total: u64` when the type was inferred.
        if matches!(def.kind, DefKind::Local | DefKind::Param)
            && !decl.contains(':')
            && let Some(ty) = self.binding_type(id)
        {
            decl = format!("{decl}: {ty}");
        }
        let mut value = format!("```oxeon\n{decl}\n```");
        if !def.docs.is_empty() {
            let docs: Vec<&str> = def
                .docs
                .iter()
                .map(|line| line.strip_prefix(' ').unwrap_or(line))
                .collect();
            value.push_str("\n\n---\n\n");
            value.push_str(&docs.join("\n"));
        }
        // Highlight the word under the cursor: the reference or the name.
        let range = self
            .resolution
            .references
            .iter()
            .find(|r| r.def == id && r.span.start <= offset && offset <= r.span.end)
            .map_or(def.name_span, |r| r.span);
        Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            }),
            range: Some(self.index.range(range)),
        })
    }
}

impl Analysis<'_> {
    /// Locations of the `impl` blocks for the type or trait under the cursor.
    pub fn implementations(&self, uri: &Uri, position: Position) -> Vec<Location> {
        let Some(id) = self.def_at(position) else {
            return Vec::new();
        };
        self.resolution
            .implementations(id)
            .into_iter()
            .filter_map(|span| self.location(uri, span))
            .collect()
    }

    /// Quick fixes for the diagnostics that touch `range`.
    pub fn code_actions(
        &self,
        uri: &Uri,
        range: lsp_types::Range,
    ) -> Vec<lsp_types::CodeActionOrCommand> {
        let (start, end) = (self.index.offset(range.start), self.index.offset(range.end));
        let mut actions = Vec::new();
        for d in self.diagnostics() {
            if d.span.end < start || d.span.start > end {
                continue;
            }
            for fix in &d.fixes {
                let edits = fix
                    .edits
                    .iter()
                    .map(|e| lsp_types::TextEdit {
                        range: self.index.range(e.span),
                        new_text: e.text.clone(),
                    })
                    .collect();
                actions.push(lsp_types::CodeActionOrCommand::CodeAction(
                    lsp_types::CodeAction {
                        title: fix.title.clone(),
                        kind: Some(lsp_types::CodeActionKind::QUICKFIX),
                        diagnostics: Some(vec![crate::to_lsp_diagnostic(d, &self.index, uri)]),
                        edit: Some(lsp_types::WorkspaceEdit {
                            changes: Some(std::collections::HashMap::from([(uri.clone(), edits)])),
                            ..Default::default()
                        }),
                        is_preferred: Some(true),
                        ..Default::default()
                    },
                ));
            }
        }
        actions
    }
}

/// The named types (structs, enums) in `ty`, the outer first, each once.
fn named_types(ty: &oxeon_types::Ty, out: &mut Vec<DefId>) {
    use oxeon_types::Ty;
    match ty {
        Ty::Adt(d, args) => {
            if !out.contains(d) {
                out.push(*d);
            }
            for a in args {
                named_types(a, out);
            }
        }
        Ty::Ref(_, t) | Ty::Box(t) | Ty::Array(t, _) | Ty::Slice(t) => named_types(t, out),
        Ty::Tuple(ts) => {
            for t in ts {
                named_types(t, out);
            }
        }
        _ => {}
    }
}
