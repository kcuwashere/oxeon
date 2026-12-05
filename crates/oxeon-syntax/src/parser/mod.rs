//! Hand-written recursive-descent parser, with precedence climbing for
//! binary operators.
//!
//! Parse functions return `Option<T>`: `None` means an error was already
//! reported. Errors propagate with `?` up to the nearest item or statement,
//! which skips ahead to a likely boundary (`recover_item`, `recover_stmt`)
//! and keeps going, so one mistake doesn't hide the rest of the file.

mod expr;
mod item;
mod macros;
mod pat;
mod path;
mod ty;

use crate::ast::{
    self, AttrArgs, Attribute, Delimiter, Ident, Lifetime, Path, SourceFile, TokenTree,
};
use crate::lexer::{Token, TokenKind, lex_detailed};
use oxeon_diagnostics::{Diagnostic, Span};

use TokenKind as T;

pub use macros::{Expansion, expand_macros};

/// The result of parsing one source file.
#[derive(Debug, Clone)]
pub struct Parse {
    pub file: SourceFile,
    /// The tokens [`TokenTree`] index ranges refer to.
    pub tokens: Vec<Token>,
    /// Lexer and parser diagnostics, in source order.
    pub diagnostics: Vec<Diagnostic>,
}

/// Lexes and parses a whole source file.
pub fn parse(source: &str) -> Parse {
    let mut parsed = parse_as_written(source);
    crate::desugar::impl_trait_params(&mut parsed.file, source);
    parsed
}

/// [`parse`], without the rewrites made for the file's meaning
/// ([`crate::desugar`]): the file as written, for the formatter.
pub fn parse_as_written(source: &str) -> Parse {
    let lexed = lex_detailed(source);
    let mut diagnostics = lexed.diagnostics;
    let mut parser = Parser::new(source, lexed.tokens);
    let file = parser.parse_file();
    if lexed.truncated {
        // The lexer already explained why the file ends early; errors about
        // the missing rest would only be noise.
        parser
            .diagnostics
            .retain(|d| !d.message.ends_with("found end of file"));
    }
    diagnostics.append(&mut parser.diagnostics);
    unclosed_delimiters(source, &parser.tokens, &mut diagnostics);
    diagnostics.sort_by_key(|d| d.span.start);
    Parse {
        file,
        tokens: parser.tokens,
        diagnostics,
    }
}

/// An error at the end of the file because a delimiter is never closed
/// (`expected `}`, found end of file`) becomes rustc's: it points at the
/// delimiter, and at a pair whose indentation suggests where the `}` went
/// missing.
fn unclosed_delimiters(source: &str, tokens: &[Token], diagnostics: &mut [Diagnostic]) {
    let Some(at) = diagnostics.iter().position(|d| {
        d.message.ends_with("found end of file") && d.message.starts_with("expected")
    }) else {
        return;
    };
    // Pair the delimiters; what's left open, and the brace pairs.
    let mut stack: Vec<(TokenKind, Span)> = Vec::new();
    let mut pairs: Vec<(Span, Span)> = Vec::new();
    for t in tokens {
        match t.kind {
            T::OpenParen | T::OpenBracket | T::OpenBrace => stack.push((t.kind, t.span)),
            T::CloseParen | T::CloseBracket | T::CloseBrace => {
                if let Some((open, span)) = stack.pop()
                    && open == T::OpenBrace
                    && t.kind == T::CloseBrace
                {
                    pairs.push((span, t.span));
                }
            }
            _ => {}
        }
    }
    if stack.is_empty() {
        return;
    }
    let end = diagnostics[at].span;
    let mut d = Diagnostic::error("this file contains an unclosed delimiter", end);
    for (_, span) in stack.iter().rev() {
        d = d.with_label(*span, "unclosed delimiter");
    }
    // The indentation of the line a position is on.
    let indent = |pos: u32| -> usize {
        let line_start = source[..pos as usize].rfind('\n').map_or(0, |i| i + 1);
        source[line_start..]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .count()
    };
    // A `}` indented less than its `{`'s line: the `}` meant for an outer
    // block closed this one, so this one's own `}` is what's missing.
    if let Some((open, close)) = pairs
        .iter()
        .find(|(open, close)| indent(close.start) < indent(open.start))
    {
        d = d
            .with_label(*open, "this delimiter might not be properly closed...")
            .with_label(
                *close,
                "...as it matches this, but it has different indentation",
            );
    }
    diagnostics[at] = d;
}

pub(crate) struct Parser<'src> {
    source: &'src str,
    tokens: Vec<Token>,
    pos: usize,
    /// End offset of the last consumed token.
    prev_end: u32,
    diagnostics: Vec<Diagnostic>,
    /// Position of the last reported error, to avoid cascades.
    last_error_pos: Option<usize>,
}

impl<'src> Parser<'src> {
    pub(crate) fn new(source: &'src str, tokens: Vec<Token>) -> Self {
        Self {
            source,
            tokens,
            pos: 0,
            prev_end: 0,
            diagnostics: Vec::new(),
            last_error_pos: None,
        }
    }

    // ---- Cursor ------------------------------------------------------------

    fn peek(&self) -> Option<TokenKind> {
        self.nth(0)
    }

    fn nth(&self, n: usize) -> Option<TokenKind> {
        self.tokens.get(self.pos + n).map(|t| t.kind)
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.peek() == Some(kind)
    }

    fn nth_at(&self, n: usize, kind: TokenKind) -> bool {
        self.nth(n) == Some(kind)
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn bump(&mut self) -> Token {
        let token = self.tokens[self.pos];
        self.pos += 1;
        self.prev_end = token.span.end;
        token
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        let matched = self.at(kind);
        if matched {
            self.bump();
        }
        matched
    }

    /// A missing `;`. When the next token starts a new line (`let a = 1`
    /// then `let b`), it's missing right after the previous token, with a
    /// fix to add it.
    fn missing_semi(&mut self) {
        if self.pos > 0
            && self.source[self.prev_end as usize..self.start() as usize].contains('\n')
            && self.last_error_pos != Some(self.pos)
        {
            let found = match self.peek() {
                Some(T::Ident) => format!("`{}`", self.current_text()),
                Some(k) => k.describe().to_owned(),
                None => "end of file".to_owned(),
            };
            let at = Span::new(self.prev_end, self.prev_end);
            let next = self.current_span();
            self.last_error_pos = Some(self.pos);
            self.diagnostics.push(
                Diagnostic::error(format!("expected `;`, found {found}"), at)
                    .with_label(next, "unexpected token")
                    .with_help("add `;` here")
                    .with_fix("Add `;`", at, ";".to_owned()),
            );
            return;
        }
        self.error_expected("`;`");
    }

    fn expect(&mut self, kind: TokenKind) -> Option<Span> {
        if self.at(kind) {
            return Some(self.bump().span);
        }
        if kind == T::Semi {
            self.missing_semi();
            return None;
        }
        self.error_expected(kind.describe());
        None
    }

    /// Text of the current token.
    fn current_text(&self) -> &'src str {
        match self.tokens.get(self.pos) {
            Some(t) => &self.source[t.span.range()],
            None => "",
        }
    }

    /// Start offset of the current token (or end of file).
    fn start(&self) -> u32 {
        self.current_span().start
    }

    fn current_span(&self) -> Span {
        match self.tokens.get(self.pos) {
            Some(t) => t.span,
            None => {
                let end = self.tokens.last().map_or(0, |t| t.span.end);
                Span::new(end, end)
            }
        }
    }

    /// Span from `start` to the end of the last consumed token.
    fn span_from(&self, start: u32) -> Span {
        Span::new(start, self.prev_end.max(start))
    }

    // ---- Compound token splitting ------------------------------------------

    /// What remains of a compound token after removing its first character,
    /// if it starts with `first`.
    fn split_rest(token: TokenKind, first: TokenKind) -> Option<TokenKind> {
        Some(match (token, first) {
            (T::Shr, T::Gt) => T::Gt,
            (T::Ge, T::Gt) => T::Eq,
            (T::ShrEq, T::Gt) => T::Ge,
            (T::Shl, T::Lt) => T::Lt,
            (T::Le, T::Lt) => T::Eq,
            (T::ShlEq, T::Lt) => T::Le,
            (T::AndAnd, T::And) => T::And,
            (T::AndEq, T::And) => T::Eq,
            (T::OrOr, T::Or) => T::Or,
            (T::OrEq, T::Or) => T::Eq,
            _ => return None,
        })
    }

    /// Whether the current token is `kind`, or a compound token starting with it.
    fn at_split(&self, kind: TokenKind) -> bool {
        match self.peek() {
            Some(k) => k == kind || Self::split_rest(k, kind).is_some(),
            None => false,
        }
    }

    /// Consumes `kind`, splitting a compound token such as `>>` if needed.
    fn eat_split(&mut self, kind: TokenKind) -> bool {
        let Some(current) = self.peek() else {
            return false;
        };
        if current == kind {
            self.bump();
            return true;
        }
        let Some(rest) = Self::split_rest(current, kind) else {
            return false;
        };
        let token = &mut self.tokens[self.pos];
        token.span.start += 1;
        token.kind = rest;
        self.prev_end = token.span.start;
        true
    }

    fn expect_split(&mut self, kind: TokenKind) -> Option<()> {
        if self.eat_split(kind) {
            return Some(());
        }
        self.error_expected(kind.describe());
        None
    }

    // ---- Diagnostics -------------------------------------------------------

    fn error(&mut self, message: impl Into<String>, span: Span) {
        if self.last_error_pos == Some(self.pos) {
            return;
        }
        self.last_error_pos = Some(self.pos);
        self.diagnostics.push(Diagnostic::error(message, span));
    }

    fn error_expected(&mut self, what: &str) {
        let found = match self.peek() {
            Some(T::Ident) => format!("`{}`", self.current_text()),
            Some(kind) => kind.describe().to_owned(),
            None => "end of file".to_owned(),
        };
        let span = self.current_span();
        self.error(format!("expected {what}, found {found}"), span);
    }

    // ---- Common pieces -----------------------------------------------------

    fn ident(&mut self) -> Option<Ident> {
        if self.at(T::Ident) {
            let token = self.bump();
            return Some(Ident {
                name: self.source[token.span.range()].to_owned(),
                span: token.span,
            });
        }
        self.error_expected("identifier");
        None
    }

    /// Turns the current token into an [`Ident`] regardless of its kind.
    fn bump_as_ident(&mut self) -> Ident {
        let token = self.bump();
        Ident {
            name: self.source[token.span.range()].to_owned(),
            span: token.span,
        }
    }

    fn lifetime(&mut self) -> Option<Lifetime> {
        if self.at(T::Lifetime) {
            let token = self.bump();
            return Some(Lifetime {
                name: self.source[token.span.range()].to_owned(),
                span: token.span,
            });
        }
        self.error_expected("lifetime");
        None
    }

    fn opt_lifetime(&mut self) -> Option<Lifetime> {
        if self.at(T::Lifetime) {
            self.lifetime()
        } else {
            None
        }
    }

    /// Parses `open item (, item)* ,? close`, calling `f` for each item.
    fn comma_list<R>(
        &mut self,
        open: TokenKind,
        close: TokenKind,
        mut f: impl FnMut(&mut Self) -> Option<R>,
    ) -> Option<Vec<R>> {
        self.expect(open)?;
        let mut items = Vec::new();
        while !self.at(close) && !self.at_eof() {
            items.push(f(self)?);
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(close)?;
        Some(items)
    }

    /// Parses a balanced delimited group without interpreting its contents.
    fn token_tree(&mut self) -> Option<TokenTree> {
        let start = self.start();
        let (delimiter, close) = match self.peek() {
            Some(T::OpenParen) => (Delimiter::Paren, T::CloseParen),
            Some(T::OpenBracket) => (Delimiter::Bracket, T::CloseBracket),
            Some(T::OpenBrace) => (Delimiter::Brace, T::CloseBrace),
            _ => {
                self.error_expected("`(`, `[` or `{`");
                return None;
            }
        };
        let opened = self.bump().span;
        let first = self.pos as u32;
        let mut stack = vec![(close, opened)];
        while let Some(kind) = self.peek() {
            let here = self.current_span();
            match kind {
                T::OpenParen => stack.push((T::CloseParen, here)),
                T::OpenBracket => stack.push((T::CloseBracket, here)),
                T::OpenBrace => stack.push((T::CloseBrace, here)),
                T::CloseParen | T::CloseBracket | T::CloseBrace => {
                    let (expected, open) = stack.pop().expect("stack is non-empty inside the loop");
                    if kind != expected {
                        if self.last_error_pos != Some(self.pos) {
                            self.last_error_pos = Some(self.pos);
                            self.diagnostics.push(
                                Diagnostic::error(
                                    format!(
                                        "mismatched closing delimiter: expected {}",
                                        expected.describe()
                                    ),
                                    here,
                                )
                                .with_label(open, "the delimiter opened here"),
                            );
                        }
                        return None;
                    }
                    if stack.is_empty() {
                        let last = self.pos as u32;
                        self.bump();
                        return Some(TokenTree {
                            delimiter,
                            span: self.span_from(start),
                            tokens: (first, last),
                        });
                    }
                }
                _ => {}
            }
            self.bump();
        }
        self.error(
            format!("unclosed delimiter: expected {}", close.describe()),
            Span::new(start, start + 1),
        );
        None
    }

    fn at_delimiter(&self) -> bool {
        matches!(
            self.peek(),
            Some(T::OpenParen | T::OpenBracket | T::OpenBrace)
        )
    }

    // ---- Attributes --------------------------------------------------------

    /// Parses consecutive inner (`#![...]`, `//!`) or outer (`#[...]`, `///`)
    /// attributes. Doc comments become `doc` attributes, as in Rust.
    fn attrs(&mut self, inner: bool) -> Option<Vec<Attribute>> {
        let mut attrs = Vec::new();
        loop {
            match self.peek() {
                Some(T::Pound) if self.nth_at(1, T::Not) == inner => attrs.push(self.attr()?),
                Some(T::OuterDocComment) if !inner => attrs.push(self.doc_attr(false)),
                Some(T::InnerDocComment) if inner => attrs.push(self.doc_attr(true)),
                // A `//!` among outer attributes: report it and keep going,
                // rather than failing on whatever follows.
                Some(T::InnerDocComment) => {
                    let span = self.current_span();
                    self.error(
                        "inner doc comments (`//!`) are only allowed at the start of a file, module or block",
                        span,
                    );
                    self.bump();
                }
                _ => break,
            }
        }
        Some(attrs)
    }

    fn doc_attr(&mut self, inner: bool) -> Attribute {
        let token = self.bump();
        let text = &self.source[token.span.range()][3..]; // after `///` or `//!`
        let ident = Ident {
            name: "doc".to_owned(),
            span: token.span,
        };
        let path = Path {
            global: false,
            segments: vec![ast::PathSegment { ident, args: None }],
            span: token.span,
            qself: None,
        };
        Attribute {
            inner,
            path,
            args: AttrArgs::Doc(text.to_owned()),
            span: token.span,
        }
    }

    fn outer_attrs(&mut self) -> Option<Vec<Attribute>> {
        self.attrs(false)
    }

    pub(crate) fn inner_attrs(&mut self) -> Option<Vec<Attribute>> {
        self.attrs(true)
    }

    fn attr(&mut self) -> Option<Attribute> {
        let start = self.start();
        self.expect(T::Pound)?;
        let inner = self.eat(T::Not);
        self.expect(T::OpenBracket)?;
        let path = self.simple_path()?;
        let args = if self.at_delimiter() {
            AttrArgs::Delimited(self.token_tree()?)
        } else if self.eat(T::Eq) {
            AttrArgs::Eq(Box::new(self.expr()?))
        } else {
            AttrArgs::Empty
        };
        self.expect(T::CloseBracket)?;
        Some(Attribute {
            inner,
            path,
            args,
            span: self.span_from(start),
        })
    }

    // ---- Recovery ----------------------------------------------------------

    fn at_item_keyword(&self) -> bool {
        matches!(
            self.peek(),
            Some(
                T::Fn
                    | T::Struct
                    | T::Enum
                    | T::Trait
                    | T::Impl
                    | T::Use
                    | T::Mod
                    | T::Static
                    | T::Pub
                    | T::OuterDocComment
                    | T::Pound
            )
        ) || (self.at(T::Const) && matches!(self.nth(1), Some(T::Ident | T::Fn | T::Underscore)))
    }

    /// Skips to the start of the next item, or to a `}` closing the
    /// enclosing block (which is left for the caller). Always makes progress
    /// unless already at such a `}`.
    fn recover_item(&mut self) {
        let start = self.pos;
        let mut depth = 0usize;
        while let Some(kind) = self.peek() {
            match kind {
                T::OpenParen | T::OpenBracket | T::OpenBrace => depth += 1,
                T::CloseParen | T::CloseBracket => depth = depth.saturating_sub(1),
                T::CloseBrace if depth == 0 => return,
                T::CloseBrace => {
                    depth -= 1;
                    if depth == 0 {
                        self.bump();
                        if self.at_item_keyword() {
                            return;
                        }
                        continue;
                    }
                }
                T::Semi if depth == 0 => {
                    self.bump();
                    return;
                }
                _ if depth == 0 && self.pos > start && self.at_item_keyword() => return,
                _ => {}
            }
            self.bump();
        }
    }

    /// Skips past the next `;` or to a `}` closing the enclosing block.
    fn recover_stmt(&mut self) {
        let mut depth = 0usize;
        while let Some(kind) = self.peek() {
            match kind {
                T::OpenParen | T::OpenBracket | T::OpenBrace => depth += 1,
                T::CloseParen | T::CloseBracket => depth = depth.saturating_sub(1),
                T::CloseBrace if depth == 0 => return,
                T::CloseBrace => {
                    depth -= 1;
                    if depth == 0 {
                        self.bump();
                        return;
                    }
                }
                T::Semi if depth == 0 => {
                    self.bump();
                    return;
                }
                _ => {}
            }
            self.bump();
        }
    }

    // ---- Entry point -------------------------------------------------------

    pub(crate) fn parse_file(&mut self) -> SourceFile {
        let attrs = self.inner_attrs().unwrap_or_default();
        let items = self.items(false);
        SourceFile { attrs, items }
    }

    /// Parses items until end of file, or until `}` if `in_braces`.
    fn items(&mut self, in_braces: bool) -> Vec<ast::Item> {
        let mut items = Vec::new();
        loop {
            match self.peek() {
                None => break,
                Some(T::CloseBrace) if in_braces => break,
                Some(T::CloseBrace) => {
                    let span = self.current_span();
                    self.error("unexpected closing delimiter `}`", span);
                    self.bump();
                    continue;
                }
                _ => {}
            }
            let before = self.pos;
            match self.item() {
                Some(item) => items.push(item),
                None => {
                    self.recover_item();
                    if self.pos == before {
                        self.bump();
                    }
                }
            }
        }
        items
    }
}

#[cfg(test)]
mod tests;
