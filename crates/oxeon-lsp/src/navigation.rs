//! Go to definition, find references, document highlights and hover, from
//! the name resolver.

use crate::line_index::LineIndex;
use lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Hover, HoverContents, Location, MarkupContent,
    MarkupKind, Position, Uri,
};
use oxeon_syntax::Parse;
use oxeon_types::{DefId, Resolution};

/// A document's parse and name resolution, computed on demand.
pub struct Analysis<'a> {
    pub text: &'a str,
    pub parse: Parse,
    pub resolution: Resolution,
    pub index: LineIndex<'a>,
}

impl<'a> Analysis<'a> {
    pub fn new(text: &'a str) -> Self {
        let parse = oxeon_syntax::parse(text);
        let resolution = oxeon_types::resolve(&parse.file, text);
        Self {
            text,
            parse,
            resolution,
            index: LineIndex::new(text),
        }
    }

    /// Diagnostics to show. Name resolution errors are only reported once
    /// the file parses, so half-typed code doesn't produce follow-on noise.
    pub fn diagnostics(&self) -> impl Iterator<Item = &oxeon_diagnostics::Diagnostic> {
        let resolution = if self.parse.diagnostics.is_empty() {
            &self.resolution.diagnostics[..]
        } else {
            &[]
        };
        self.parse.diagnostics.iter().chain(resolution)
    }

    fn def_at(&self, position: Position) -> Option<DefId> {
        self.resolution.def_at(self.index.offset(position))
    }

    pub fn definition(&self, uri: &Uri, position: Position) -> Option<Location> {
        let def = self.resolution.def(self.def_at(position)?);
        Some(Location::new(uri.clone(), self.index.range(def.name_span)))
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
            .map(|s| Location::new(uri.clone(), self.index.range(s)))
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
        let decl = self.text[def.decl.range()]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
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
