//! Paths, generic arguments, generic parameters and bounds.

use super::{Parser, T};
use crate::ast::*;
use oxeon_diagnostics::Span;

/// Where a path appears, which changes how `<` and `(` are read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathMode {
    /// `Vec<T>`, `Fn(A) -> B`: generic arguments follow directly.
    Type,
    /// `Vec::<T>::new`: generic arguments need a turbofish.
    Expr,
}

impl Parser<'_> {
    pub(crate) fn at_path_start(&self) -> bool {
        matches!(
            self.peek(),
            Some(T::Ident | T::SelfValue | T::SelfType | T::Super | T::Crate | T::PathSep)
        )
    }

    fn at_path_segment(&self, n: usize) -> bool {
        matches!(
            self.nth(n),
            Some(T::Ident | T::SelfValue | T::SelfType | T::Super | T::Crate)
        )
    }

    /// A path without generic arguments, as in attributes and `pub(in ...)`.
    pub(crate) fn simple_path(&mut self) -> Option<Path> {
        let start = self.start();
        let global = self.eat(T::PathSep);
        let mut segments = Vec::new();
        loop {
            if !self.at_path_segment(0) {
                self.error_expected("identifier");
                return None;
            }
            segments.push(PathSegment {
                ident: self.bump_as_ident(),
                args: None,
            });
            if self.at(T::PathSep) && self.at_path_segment(1) {
                self.bump();
            } else {
                break;
            }
        }
        Some(Path {
            global,
            segments,
            span: self.span_from(start),
            qself: None,
        })
    }

    pub(crate) fn path(&mut self, mode: PathMode) -> Option<Path> {
        let start = self.start();
        let global = self.eat(T::PathSep);
        let mut segments = Vec::new();
        loop {
            if !self.at_path_segment(0) {
                self.error_expected("identifier");
                return None;
            }
            let ident = self.bump_as_ident();
            let mut args = None;
            match mode {
                PathMode::Type => {
                    if self.at(T::PathSep) && self.nth_at(1, T::Lt) {
                        self.bump();
                    }
                    if self.at(T::Lt) || self.at(T::Shl) {
                        args = Some(self.angle_args()?);
                    } else if self.at(T::OpenParen) {
                        args = Some(self.paren_args()?);
                    }
                }
                PathMode::Expr => {
                    if self.at(T::PathSep) && self.nth_at(1, T::Lt) {
                        self.bump();
                        args = Some(self.angle_args()?);
                    }
                }
            }
            segments.push(PathSegment { ident, args });
            if self.at(T::PathSep) && self.at_path_segment(1) {
                self.bump();
            } else {
                break;
            }
        }
        Some(Path {
            global,
            segments,
            span: self.span_from(start),
            qself: None,
        })
    }

    /// `<T, 'a, Item = U, 3>`
    pub(crate) fn angle_args(&mut self) -> Option<GenericArgs> {
        let start = self.start();
        self.expect_split(T::Lt)?;
        let mut args = Vec::new();
        while !self.at_split(T::Gt) && !self.at_eof() {
            args.push(self.generic_arg()?);
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect_split(T::Gt)?;
        Some(GenericArgs::AngleBracketed {
            args,
            span: self.span_from(start),
        })
    }

    fn generic_arg(&mut self) -> Option<GenericArg> {
        match self.peek() {
            Some(T::Lifetime) => Some(GenericArg::Lifetime(self.lifetime()?)),
            Some(T::Ident) if self.nth_at(1, T::Eq) => {
                let name = self.ident()?;
                self.bump();
                Some(GenericArg::Binding {
                    name,
                    ty: self.ty()?,
                })
            }
            Some(T::Int | T::Float | T::Str | T::Char | T::True | T::False | T::Minus) => {
                Some(GenericArg::Const(self.lit_expr()?))
            }
            Some(T::OpenBrace) => {
                let start = self.start();
                let block = self.block()?;
                Some(GenericArg::Const(Expr {
                    attrs: Vec::new(),
                    kind: ExprKind::Block { label: None, block },
                    span: self.span_from(start),
                }))
            }
            _ => Some(GenericArg::Type(self.ty()?)),
        }
    }

    /// `(A, B) -> C` in `Fn(A, B) -> C`.
    fn paren_args(&mut self) -> Option<GenericArgs> {
        let start = self.start();
        let inputs = self.comma_list(T::OpenParen, T::CloseParen, |p| p.ty())?;
        let output = if self.eat(T::RArrow) {
            Some(Box::new(self.ty_no_bounds()?))
        } else {
            None
        };
        Some(GenericArgs::Parenthesized {
            inputs,
            output,
            span: self.span_from(start),
        })
    }

    /// Generic parameters on a declaration: `<'a, T: Bound = Default, const N: usize>`.
    pub(crate) fn generic_params(&mut self) -> Option<Generics> {
        let start = self.start();
        if !self.at(T::Lt) {
            return Some(Generics {
                span: Span::new(start, start),
                ..Default::default()
            });
        }
        self.bump();
        let mut params = Vec::new();
        while !self.at_split(T::Gt) && !self.at_eof() {
            self.outer_attrs()?;
            let param = match self.peek() {
                Some(T::Lifetime) => {
                    let lifetime = self.lifetime()?;
                    let bounds = if self.eat(T::Colon) {
                        self.lifetime_bounds()?
                    } else {
                        Vec::new()
                    };
                    GenericParam::Lifetime { lifetime, bounds }
                }
                Some(T::Const) => {
                    self.bump();
                    let name = self.ident()?;
                    self.expect(T::Colon)?;
                    let ty = self.ty()?;
                    let default = if self.eat(T::Eq) {
                        Some(self.const_arg_expr()?)
                    } else {
                        None
                    };
                    GenericParam::Const { name, ty, default }
                }
                _ => {
                    let name = self.ident()?;
                    let bounds = if self.eat(T::Colon) {
                        self.bounds()?
                    } else {
                        Vec::new()
                    };
                    let default = if self.eat(T::Eq) {
                        Some(self.ty()?)
                    } else {
                        None
                    };
                    GenericParam::Type {
                        name,
                        bounds,
                        default,
                    }
                }
            };
            params.push(param);
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect_split(T::Gt)?;
        Some(Generics {
            params,
            where_clause: Vec::new(),
            span: self.span_from(start),
        })
    }

    fn const_arg_expr(&mut self) -> Option<Expr> {
        if self.at(T::OpenBrace) {
            let start = self.start();
            let block = self.block()?;
            return Some(Expr {
                attrs: Vec::new(),
                kind: ExprKind::Block { label: None, block },
                span: self.span_from(start),
            });
        }
        self.lit_expr()
    }

    /// Parses an optional `where` clause into `generics`.
    pub(crate) fn where_clause(&mut self, generics: &mut Generics) -> Option<()> {
        if !self.eat(T::Where) {
            return Some(());
        }
        loop {
            if matches!(self.peek(), None | Some(T::OpenBrace | T::Semi | T::Eq)) {
                break;
            }
            let start = self.start();
            let predicate = if self.at(T::Lifetime) {
                let lifetime = self.lifetime()?;
                self.expect(T::Colon)?;
                let bounds = self.lifetime_bounds()?;
                WherePredicate::Lifetime {
                    lifetime,
                    bounds,
                    span: self.span_from(start),
                }
            } else {
                let ty = self.ty()?;
                self.expect(T::Colon)?;
                let bounds = self.bounds()?;
                WherePredicate::Bound {
                    ty,
                    bounds,
                    span: self.span_from(start),
                }
            };
            generics.where_clause.push(predicate);
            if !self.eat(T::Comma) {
                break;
            }
        }
        Some(())
    }

    fn lifetime_bounds(&mut self) -> Option<Vec<Lifetime>> {
        let mut bounds = vec![self.lifetime()?];
        while self.eat(T::Plus) {
            bounds.push(self.lifetime()?);
        }
        Some(bounds)
    }

    /// `Trait + 'a + ?Sized + for<'b> Fn(&'b T)`
    pub(crate) fn bounds(&mut self) -> Option<Vec<GenericBound>> {
        let mut bounds = Vec::new();
        loop {
            if self.at(T::Lifetime) {
                bounds.push(GenericBound::Lifetime(self.lifetime()?));
            } else if self.at(T::Question)
                || self.at(T::For)
                || self.at_path_start()
                || self.at(T::OpenParen)
            {
                bounds.push(self.trait_bound()?);
            } else {
                break;
            }
            if !self.eat(T::Plus) {
                break;
            }
        }
        Some(bounds)
    }

    fn trait_bound(&mut self) -> Option<GenericBound> {
        let start = self.start();
        if self.eat(T::OpenParen) {
            let bound = self.trait_bound()?;
            self.expect(T::CloseParen)?;
            return Some(bound);
        }
        let maybe = self.eat(T::Question);
        let for_lifetimes = self.for_lifetimes()?;
        let path = self.path(PathMode::Type)?;
        Some(GenericBound::Trait {
            path,
            maybe,
            for_lifetimes,
            span: self.span_from(start),
        })
    }

    /// `for<'a, 'b>`, or nothing.
    pub(crate) fn for_lifetimes(&mut self) -> Option<Vec<Lifetime>> {
        if !self.eat(T::For) {
            return Some(Vec::new());
        }
        self.expect(T::Lt)?;
        let mut lifetimes = Vec::new();
        while self.at(T::Lifetime) {
            lifetimes.push(self.lifetime()?);
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect_split(T::Gt)?;
        Some(lifetimes)
    }
}
