//! Expand selection: from the word under the cursor outwards through the
//! syntax tree (expression, statement, block, item, ...).

use crate::navigation::Analysis;
use lsp_types::{Position, SelectionRange};
use oxeon_diagnostics::Span;
use oxeon_syntax::ast::*;
use oxeon_syntax::visit::{self, Visitor};

struct Enclosing {
    offset: u32,
    spans: Vec<Span>,
}

impl Enclosing {
    fn note(&mut self, span: Span) {
        if span.start <= self.offset && self.offset <= span.end {
            self.spans.push(span);
        }
    }
}

impl Visitor for Enclosing {
    fn visit_item(&mut self, item: &Item) {
        self.note(item.span);
        visit::walk_item(self, item);
    }
    fn visit_assoc_item(&mut self, item: &AssocItem) {
        self.note(item.span);
        visit::walk_assoc_item(self, item);
    }
    fn visit_block(&mut self, block: &Block) {
        self.note(block.span);
        visit::walk_block(self, block);
    }
    fn visit_stmt(&mut self, stmt: &Stmt) {
        self.note(stmt.span);
        visit::walk_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &Expr) {
        self.note(expr.span);
        visit::walk_expr(self, expr);
    }
    fn visit_pat(&mut self, pat: &Pat) {
        self.note(pat.span);
        visit::walk_pat(self, pat);
    }
    fn visit_ty(&mut self, ty: &Ty) {
        self.note(ty.span);
        visit::walk_ty(self, ty);
    }
    fn visit_path(&mut self, path: &Path) {
        self.note(path.span);
        visit::walk_path(self, path);
    }
}

impl Analysis<'_> {
    pub fn selection_range(&self, position: Position) -> SelectionRange {
        let offset = self.index.offset(position);
        let mut v = Enclosing {
            offset,
            spans: Vec::new(),
        };
        // The token under the cursor is the starting point.
        if let Some(token) = self
            .parse
            .tokens
            .iter()
            .find(|t| t.span.start <= offset && offset <= t.span.end)
        {
            v.spans.push(token.span);
        }
        v.visit_file(&self.parse.file);
        v.spans.push(Span::new(0, self.text.len() as u32));

        v.spans
            .sort_by_key(|s| (s.len(), std::cmp::Reverse(s.start)));
        v.spans.dedup();
        // Innermost first; each range's parent must contain it.
        let mut chain: Option<Box<SelectionRange>> = None;
        for span in v.spans.into_iter().rev() {
            chain = Some(Box::new(SelectionRange {
                range: self.index.range(span),
                parent: chain,
            }));
        }
        chain.map(|b| *b).unwrap_or(SelectionRange {
            range: self.index.range(Span::new(offset, offset)),
            parent: None,
        })
    }
}
