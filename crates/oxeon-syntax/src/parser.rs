//! Hand-written recursive-descent parser (Pratt parsing for expressions).
//!
//! Not implemented yet; see `docs/ROADMAP.md`, milestone M1. The cursor
//! below is the foundation the item, type, pattern and expression parsers
//! will share.

use crate::lexer::{Token, TokenKind};
use oxeon_diagnostics::{Diagnostic, Span};

pub struct Parser<'src> {
    source: &'src str,
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
}

impl<'src> Parser<'src> {
    pub fn new(source: &'src str, tokens: Vec<Token>) -> Self {
        Self {
            source,
            tokens,
            pos: 0,
            diagnostics: Vec::new(),
        }
    }

    pub fn peek(&self) -> Option<TokenKind> {
        self.tokens.get(self.pos).map(|t| t.kind)
    }

    pub fn at(&self, kind: TokenKind) -> bool {
        self.peek() == Some(kind)
    }

    pub fn bump(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).copied();
        self.pos += usize::from(token.is_some());
        token
    }

    pub fn eat(&mut self, kind: TokenKind) -> bool {
        let matched = self.at(kind);
        if matched {
            self.pos += 1;
        }
        matched
    }

    pub fn expect(&mut self, kind: TokenKind) -> Option<Token> {
        if self.at(kind) {
            return self.bump();
        }
        let found = match self.tokens.get(self.pos) {
            Some(t) => format!("`{}`", t.text(self.source)),
            None => "end of file".to_owned(),
        };
        let span = self.current_span();
        self.diagnostics.push(Diagnostic::error(
            format!("expected {kind:?}, found {found}"),
            span,
        ));
        None
    }

    /// Span of the current token, or an empty span at end of file.
    pub fn current_span(&self) -> Span {
        match self.tokens.get(self.pos) {
            Some(t) => t.span,
            None => {
                let end = self.tokens.last().map_or(0, |t| t.span.end);
                Span::new(end, end)
            }
        }
    }

    pub fn finish(self) -> Vec<Diagnostic> {
        self.diagnostics
    }
}
