//! Rename: every occurrence of a definition in the file, with rust-analyzer's
//! care around shorthand fields (`Point { x }`) and aliases (`use a as b`).

use std::collections::HashMap;

use crate::navigation::Analysis;
use lsp_types::{Position, PrepareRenameResponse, TextEdit, Uri, WorkspaceEdit};
use oxeon_diagnostics::Span;
use oxeon_types::DefKind;

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name != "_"
        && !KEYWORDS.contains(&name)
}

impl Analysis<'_> {
    /// The name under the cursor, if it can be renamed here.
    pub fn prepare_rename(&self, position: Position) -> Option<PrepareRenameResponse> {
        let offset = self.index.offset(position);
        let id = self.resolution.def_at(offset)?;
        let def = self.resolution.def(id);
        // The occurrence under the cursor: a reference or the definition.
        let span = self
            .resolution
            .references
            .iter()
            .filter(|r| r.def == id && r.span.start <= offset && offset <= r.span.end)
            .map(|r| r.span)
            .next()
            .unwrap_or(def.name_span);
        // `Self`, `self` and aliases (`use a as b`) aren't the name itself.
        // Prelude names (`Option`, `Commands`, the game's types) can't be
        // renamed from a mod.
        if self.text[span.range()] != def.name
            || def.name == "self"
            || def.name_span.start >= self.own_len
        {
            return None;
        }
        Some(PrepareRenameResponse::RangeWithPlaceholder {
            range: self.index.range(span),
            placeholder: def.name.clone(),
        })
    }

    // `WorkspaceEdit::changes` is a map by `Uri`.
    #[allow(clippy::mutable_key_type)]
    pub fn rename(
        &self,
        uri: &Uri,
        position: Position,
        new_name: &str,
    ) -> Result<Option<WorkspaceEdit>, String> {
        if !is_identifier(new_name) {
            return Err(format!("`{new_name}` is not a valid identifier"));
        }
        let Some(id) = self.resolution.def_at(self.index.offset(position)) else {
            return Ok(None);
        };
        let def = self.resolution.def(id);
        if def.name == "self" {
            return Err("`self` can't be renamed".to_owned());
        }
        if def.name_span.start >= self.own_len {
            return Err(format!(
                "`{}` is built in or comes from the game, so it can't be renamed",
                def.name
            ));
        }
        let old = def.name.as_str();
        let is_variable = matches!(def.kind, DefKind::Local | DefKind::Param);

        let mut spans = vec![def.name_span];
        spans.extend(self.resolution.references_to(id));
        spans.sort_by_key(|s| s.start);
        spans.dedup();

        let shorthand_use = |span: Span| self.resolution.shorthand_fields.contains(&span);
        let shorthand_binding = |span: Span| {
            self.resolution
                .defs
                .iter()
                .any(|d| d.shorthand && d.name_span == span)
        };

        let mut edits: HashMap<Uri, Vec<TextEdit>> = HashMap::new();
        for span in spans {
            // Skip `Self` and aliases: their text isn't the old name.
            if &self.text[span.range()] != old {
                continue;
            }
            let text = if shorthand_use(span) || shorthand_binding(span) {
                // `Point { x }` names both a field and a variable; spell out
                // the one that isn't being renamed.
                if is_variable {
                    format!("{old}: {new_name}")
                } else {
                    format!("{new_name}: {old}")
                }
            } else {
                new_name.to_owned()
            };
            // In whichever of the program's files it is.
            let Some(at) = self.location(uri, span) else {
                continue;
            };
            edits.entry(at.uri).or_default().push(TextEdit {
                range: at.range,
                new_text: text,
            });
        }
        Ok(Some(WorkspaceEdit {
            changes: Some(edits),
            ..Default::default()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        assert!(is_identifier("health_2"));
        assert!(is_identifier("_unused"));
        assert!(!is_identifier("2fast"));
        assert!(!is_identifier("match"));
        assert!(!is_identifier("_"));
        assert!(!is_identifier("has space"));
    }
}
