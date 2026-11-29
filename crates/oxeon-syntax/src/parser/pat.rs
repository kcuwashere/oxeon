//! Patterns.

use super::path::PathMode;
use super::{Parser, T};
use crate::ast::*;

impl Parser<'_> {
    /// A pattern that may contain top-level alternatives: `A | B`.
    pub(crate) fn pat(&mut self) -> Option<Pat> {
        let start = self.start();
        self.eat(T::Or); // leading `|` is allowed
        let first = self.pat_no_alt()?;
        if !self.at(T::Or) {
            return Some(first);
        }
        let mut alts = vec![first];
        while self.eat(T::Or) {
            alts.push(self.pat_no_alt()?);
        }
        Some(Pat {
            kind: PatKind::Or(alts),
            span: self.span_from(start),
        })
    }

    /// A pattern without top-level `|`, as in closure parameters.
    pub(crate) fn pat_no_alt(&mut self) -> Option<Pat> {
        let start = self.start();
        let kind = match self.peek() {
            Some(T::Underscore) => {
                self.bump();
                PatKind::Wild
            }
            Some(T::DotDot) if self.at_pat_end(1) => {
                self.bump();
                PatKind::Rest
            }
            Some(T::DotDotEq | T::DotDot) => {
                let inclusive = self.bump().kind == T::DotDotEq;
                let end = Box::new(self.range_pat_bound()?);
                PatKind::Range {
                    start: None,
                    end: Some(end),
                    inclusive,
                }
            }
            Some(T::And | T::AndAnd) => {
                self.eat_split(T::And);
                let mutability = self.mutability();
                PatKind::Ref {
                    mutability,
                    pat: Box::new(self.pat_no_alt()?),
                }
            }
            Some(T::OpenParen) => {
                self.bump();
                let mut elems = Vec::new();
                let mut trailing_comma = false;
                while !self.at(T::CloseParen) && !self.at_eof() {
                    elems.push(self.pat()?);
                    trailing_comma = self.eat(T::Comma);
                    if !trailing_comma {
                        break;
                    }
                }
                self.expect(T::CloseParen)?;
                if elems.len() == 1 && !trailing_comma {
                    PatKind::Paren(Box::new(elems.pop().expect("one element")))
                } else {
                    PatKind::Tuple(elems)
                }
            }
            Some(T::OpenBracket) => {
                PatKind::Slice(self.comma_list(T::OpenBracket, T::CloseBracket, |p| p.pat())?)
            }
            Some(T::Ref | T::Mut) => {
                let by_ref = self.eat(T::Ref);
                let mutability = self.mutability();
                self.binding(by_ref, mutability)?
            }
            Some(
                T::Int
                | T::Float
                | T::Str
                | T::ByteStr
                | T::Char
                | T::Byte
                | T::True
                | T::False
                | T::Minus,
            ) => {
                let lit = self.lit_expr()?;
                self.maybe_range_pat(lit)?
            }
            _ if self.at_path_start() => {
                // A lone identifier is a binding (name resolution may later
                // decide it names a constant or unit variant).
                if self.at(T::Ident)
                    && !matches!(
                        self.nth(1),
                        Some(T::PathSep | T::OpenParen | T::OpenBrace | T::Not | T::DotDotEq)
                    )
                    && !(self.nth_at(1, T::DotDot) && !self.at_pat_end(2))
                {
                    self.binding(false, Mutability::Not)?
                } else {
                    let path = self.path(PathMode::Expr)?;
                    match self.peek() {
                        Some(T::Not) => {
                            self.bump();
                            let body = self.token_tree()?;
                            PatKind::MacroCall(MacroCall {
                                path,
                                body,
                                span: self.span_from(start),
                                args: None,
                            })
                        }
                        Some(T::OpenParen) => {
                            let elems =
                                self.comma_list(T::OpenParen, T::CloseParen, |p| p.pat())?;
                            PatKind::TupleStruct { path, elems }
                        }
                        Some(T::OpenBrace) => self.struct_pat(path)?,
                        _ => {
                            let span = path.span;
                            let expr = Expr {
                                attrs: Vec::new(),
                                kind: ExprKind::Path(path),
                                span,
                            };
                            self.maybe_range_pat(expr)?
                        }
                    }
                }
            }
            _ => {
                self.error_expected("pattern");
                return None;
            }
        };
        Some(Pat {
            kind,
            span: self.span_from(start),
        })
    }

    /// Whether the token `n` ahead ends a pattern (so `..` there is a rest pattern).
    fn at_pat_end(&self, n: usize) -> bool {
        matches!(
            self.nth(n),
            None | Some(
                T::Comma
                    | T::CloseParen
                    | T::CloseBracket
                    | T::CloseBrace
                    | T::Or
                    | T::FatArrow
                    | T::If
                    | T::Eq
                    | T::Colon
            )
        )
    }

    fn binding(&mut self, by_ref: bool, mutability: Mutability) -> Option<PatKind> {
        let name = if self.at(T::SelfValue) {
            self.bump_as_ident()
        } else {
            self.ident()?
        };
        let sub = if self.eat(T::At) {
            Some(Box::new(self.pat_no_alt()?))
        } else {
            None
        };
        Some(PatKind::Ident {
            by_ref,
            mutability,
            name,
            sub,
        })
    }

    fn struct_pat(&mut self, path: Path) -> Option<PatKind> {
        self.expect(T::OpenBrace)?;
        let mut fields = Vec::new();
        let mut rest = false;
        while !self.at(T::CloseBrace) && !self.at_eof() {
            self.outer_attrs()?;
            if self.eat(T::DotDot) {
                rest = true;
                break;
            }
            let start = self.start();
            // Shorthand bindings may be `ref`/`mut`: `{ ref x, mut y }`.
            if self.at(T::Ref) || self.at(T::Mut) {
                let by_ref = self.eat(T::Ref);
                let mutability = self.mutability();
                let name = self.ident()?;
                let span = self.span_from(start);
                let pat = Pat {
                    kind: PatKind::Ident {
                        by_ref,
                        mutability,
                        name: name.clone(),
                        sub: None,
                    },
                    span,
                };
                fields.push(FieldPat {
                    name,
                    pat: Some(pat),
                    span,
                });
            } else {
                let name = if self.at(T::Int) {
                    self.bump_as_ident()
                } else {
                    self.ident()?
                };
                let pat = if self.eat(T::Colon) {
                    Some(self.pat()?)
                } else {
                    None
                };
                fields.push(FieldPat {
                    name,
                    pat,
                    span: self.span_from(start),
                });
            }
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::CloseBrace)?;
        Some(PatKind::Struct { path, fields, rest })
    }

    fn maybe_range_pat(&mut self, start_expr: Expr) -> Option<PatKind> {
        let inclusive = match self.peek() {
            Some(T::DotDotEq) => true,
            Some(T::DotDot) => false,
            _ => {
                return Some(match start_expr.kind {
                    ExprKind::Path(path) => PatKind::Path(path),
                    _ => PatKind::Lit(Box::new(start_expr)),
                });
            }
        };
        self.bump();
        let end = if !inclusive && self.at_pat_end(0) {
            None
        } else {
            Some(Box::new(self.range_pat_bound()?))
        };
        Some(PatKind::Range {
            start: Some(Box::new(start_expr)),
            end,
            inclusive,
        })
    }

    fn range_pat_bound(&mut self) -> Option<Expr> {
        if self.at_path_start() {
            let path = self.path(PathMode::Expr)?;
            let span = path.span;
            return Some(Expr {
                attrs: Vec::new(),
                kind: ExprKind::Path(path),
                span,
            });
        }
        self.lit_expr()
    }
}
