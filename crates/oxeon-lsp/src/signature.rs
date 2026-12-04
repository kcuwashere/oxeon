//! Signature help while typing arguments, and parameter-name inlay hints at
//! call sites. Both work for calls through paths (`f(..)`, `Type::new(..)`,
//! `Variant(..)`); method calls (`x.f(..)`) need types.

use crate::navigation::Analysis;
use lsp_types::{
    Documentation, InlayHint, InlayHintKind, InlayHintLabel, MarkupContent, MarkupKind,
    ParameterInformation, ParameterLabel, Position, Range, SignatureHelp, SignatureInformation,
};
use oxeon_diagnostics::Span;
use oxeon_syntax::ast::{Expr, ExprKind};
use oxeon_syntax::visit::{self, Visitor};
use oxeon_types::{Def, DefId};

/// Calls through a path, with their callee definitions: those that overlap
/// `start..=end` (looking a callee up isn't cheap, and the prelude has
/// thousands of calls).
struct Calls<'r> {
    analysis: &'r Analysis<'r>,
    start: u32,
    end: u32,
    found: Vec<(Span, Span, DefId, Vec<Span>)>, // (call, callee, def, arg spans)
}

impl Visitor for Calls<'_> {
    fn visit_expr(&mut self, expr: &Expr) {
        // What's inside an expression is inside its span.
        if expr.span.end < self.start || expr.span.start > self.end {
            return;
        }
        if let ExprKind::Call { func, args } = &expr.kind
            && let ExprKind::Path(path) = &func.kind
            && let Some(last) = path.segments.last()
            && let Some(def) = self.analysis.resolution.def_at(last.ident.span.start)
        {
            self.found.push((
                expr.span,
                func.span,
                def,
                args.iter().map(|a| a.span).collect(),
            ));
        }
        visit::walk_expr(self, expr);
    }
}

fn calls<'r>(
    analysis: &'r Analysis<'r>,
    start: u32,
    end: u32,
) -> Vec<(Span, Span, DefId, Vec<Span>)> {
    let mut v = Calls {
        analysis,
        start,
        end,
        found: Vec::new(),
    };
    v.visit_file(&analysis.parse.file);
    v.found
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Analysis<'_> {
    pub fn signature_help(&self, position: Position) -> Option<SignatureHelp> {
        let offset = self.index.offset(position);
        // The innermost call whose parentheses contain the cursor.
        let (_, callee, id, _) = calls(self, offset, offset)
            .into_iter()
            .filter(|(call, callee, _, _)| callee.end < offset && offset <= call.end)
            .min_by_key(|(call, ..)| call.len())?;
        let def = self.resolution.def(id);
        let label = collapse(&self.text[def.decl.range()]);

        // Parameter offsets within the label (UTF-16, as LSP expects).
        let mut search_from = label.find('(').unwrap_or(0);
        let parameters: Vec<ParameterInformation> = def
            .params
            .iter()
            .map(|p| {
                let text = collapse(&self.text[p.span.range()]);
                let start = label[search_from..]
                    .find(&text)
                    .map_or(search_from, |i| search_from + i);
                let end = start + text.len();
                search_from = end;
                let utf16 = |byte: usize| label[..byte].encode_utf16().count() as u32;
                ParameterInformation {
                    label: ParameterLabel::LabelOffsets([utf16(start), utf16(end)]),
                    documentation: None,
                }
            })
            .collect();

        let active = self.argument_index(callee.end, offset);
        let docs = doc_markdown(def);
        Some(SignatureHelp {
            signatures: vec![SignatureInformation {
                label,
                documentation: docs,
                parameters: Some(parameters),
                active_parameter: Some(active),
            }],
            active_signature: Some(0),
            active_parameter: Some(active),
        })
    }

    /// Which argument the cursor is in: commas at the top level of the
    /// argument list, ignoring commas inside nested brackets and strings.
    fn argument_index(&self, after_callee: u32, offset: u32) -> u32 {
        let text = &self.text[after_callee as usize..offset as usize];
        let (mut depth, mut commas, mut in_string, mut escaped) = (0i32, 0u32, false, false);
        for c in text.chars() {
            if in_string {
                match c {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '"' => in_string = false,
                    _ => {}
                }
                continue;
            }
            match c {
                '"' => in_string = true,
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 1 => commas += 1,
                _ => {}
            }
        }
        commas
    }

    /// `name:` hints before arguments, and `: Type` hints after variables
    /// whose type was inferred.
    pub fn inlay_hints(&self, range: Range) -> Vec<InlayHint> {
        let (start, end) = (self.index.offset(range.start), self.index.offset(range.end));
        // The prelude, analyzed after the document, gets no hints.
        let end = end.min(self.doc_start + self.doc_len);
        let mut hints = self.type_hints(start, end);
        for (_, _, id, args) in calls(self, start, end) {
            let def = self.resolution.def(id);
            for (param, arg) in def.params.iter().zip(&args) {
                let Some(name) = &param.name else { continue };
                if name.starts_with('_') || self.argument_names_itself(*arg, name) {
                    continue;
                }
                hints.push(InlayHint {
                    position: self.index.position(arg.start),
                    label: InlayHintLabel::String(format!("{name}:")),
                    kind: Some(InlayHintKind::PARAMETER),
                    text_edits: None,
                    tooltip: None,
                    padding_left: None,
                    padding_right: Some(true),
                    data: None,
                });
            }
        }
        hints
    }

    /// `f(rate)` or `f(&self.rate)` for a parameter `rate` needs no hint.
    fn argument_names_itself(&self, arg: Span, name: &str) -> bool {
        let text = self.text[arg.range()]
            .trim_start_matches('&')
            .trim_start_matches("mut ")
            .trim_start_matches('*');
        text == name || text.ends_with(&format!(".{name}")) || text.ends_with(&format!("::{name}"))
    }
}

fn doc_markdown(def: &Def) -> Option<Documentation> {
    if def.docs.is_empty() {
        return None;
    }
    let lines: Vec<&str> = def
        .docs
        .iter()
        .map(|l| l.strip_prefix(' ').unwrap_or(l))
        .collect();
    Some(Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value: lines.join("\n"),
    }))
}

/// Variables declared without a written type: `let x = ..`, `for x in ..`.
struct UntypedBindings {
    names: Vec<oxeon_syntax::ast::Ident>,
}

impl UntypedBindings {
    fn note(&mut self, pat: &oxeon_syntax::ast::Pat) {
        use oxeon_syntax::ast::PatKind;
        match &pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } => self.names.push(name.clone()),
            PatKind::Tuple(ps) => ps.iter().for_each(|p| self.note(p)),
            PatKind::Paren(p) => self.note(p),
            _ => {}
        }
    }
}

impl Visitor for UntypedBindings {
    fn visit_stmt(&mut self, stmt: &oxeon_syntax::ast::Stmt) {
        if let oxeon_syntax::ast::StmtKind::Let(l) = &stmt.kind
            && l.ty.is_none()
        {
            self.note(&l.pat);
        }
        visit::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &Expr) {
        if let ExprKind::For { pat, .. } = &expr.kind {
            self.note(pat);
        }
        visit::walk_expr(self, expr);
    }
}

impl Analysis<'_> {
    fn type_hints(&self, start: u32, end: u32) -> Vec<InlayHint> {
        let mut v = UntypedBindings { names: Vec::new() };
        v.visit_file(&self.parse.file);
        v.names
            .into_iter()
            .filter(|name| start <= name.span.start && name.span.end <= end)
            .filter_map(|name| {
                let def = self
                    .resolution
                    .defs
                    .iter()
                    .position(|d| d.name_span == name.span)?;
                let ty = self.binding_type(DefId(def as u32))?;
                Some(InlayHint {
                    position: self.index.position(name.span.end),
                    label: InlayHintLabel::String(format!(": {ty}")),
                    kind: Some(InlayHintKind::TYPE),
                    text_edits: None,
                    tooltip: None,
                    padding_left: None,
                    padding_right: None,
                    data: None,
                })
            })
            .collect()
    }
}
