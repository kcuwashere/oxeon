//! Types.

use super::path::PathMode;
use super::{Parser, T};
use crate::ast::*;

impl Parser<'_> {
    /// A type, including `impl A + B` and `dyn A + B`.
    pub(crate) fn ty(&mut self) -> Option<Ty> {
        self.ty_inner(true)
    }

    /// A type where a trailing `+` is not part of it (after `as`, `->` in `Fn`).
    pub(crate) fn ty_no_bounds(&mut self) -> Option<Ty> {
        self.ty_inner(false)
    }

    fn ty_inner(&mut self, allow_plus: bool) -> Option<Ty> {
        let start = self.start();
        let kind = match self.peek() {
            Some(T::OpenParen) => {
                self.bump();
                let mut elems = Vec::new();
                let mut trailing_comma = false;
                while !self.at(T::CloseParen) && !self.at_eof() {
                    elems.push(self.ty()?);
                    trailing_comma = self.eat(T::Comma);
                    if !trailing_comma {
                        break;
                    }
                }
                self.expect(T::CloseParen)?;
                if elems.len() == 1 && !trailing_comma {
                    // Parenthesized type: keep the inner type with the outer span.
                    elems.pop().expect("one element").kind
                } else {
                    TyKind::Tuple(elems)
                }
            }
            Some(T::OpenBracket) => {
                self.bump();
                let elem = Box::new(self.ty()?);
                let kind = if self.eat(T::Semi) {
                    // `[T; _]`: a length to infer, as the path `_`.
                    let len = if self.at(T::Underscore) {
                        let span = self.bump().span;
                        Expr {
                            attrs: Vec::new(),
                            kind: ExprKind::Path(Path {
                                global: false,
                                segments: vec![PathSegment {
                                    ident: Ident {
                                        name: "_".to_owned(),
                                        span,
                                    },
                                    args: None,
                                }],
                                span,
                                qself: None,
                            }),
                            span,
                        }
                    } else {
                        self.expr()?
                    };
                    TyKind::Array {
                        elem,
                        len: Box::new(len),
                    }
                } else {
                    TyKind::Slice(elem)
                };
                self.expect(T::CloseBracket)?;
                kind
            }
            Some(T::And | T::AndAnd) => {
                self.eat_split(T::And);
                let lifetime = self.opt_lifetime();
                let mutability = self.mutability();
                TyKind::Ref {
                    lifetime,
                    mutability,
                    ty: Box::new(self.ty_no_bounds()?),
                }
            }
            Some(T::Star) => {
                self.bump();
                let mutability = if self.eat(T::Mut) {
                    Mutability::Mut
                } else {
                    self.expect(T::Const)?;
                    Mutability::Not
                };
                TyKind::Ptr {
                    mutability,
                    ty: Box::new(self.ty_no_bounds()?),
                }
            }
            Some(T::Fn) => self.fn_ptr(false)?,
            Some(T::Unsafe) if self.nth_at(1, T::Fn) => {
                self.bump();
                self.fn_ptr(true)?
            }
            Some(T::Impl) => {
                self.bump();
                TyKind::ImplTrait(self.bounds_for_ty(allow_plus)?)
            }
            Some(T::Dyn) => {
                self.bump();
                TyKind::DynTrait(self.bounds_for_ty(allow_plus)?)
            }
            Some(T::Not) => {
                self.bump();
                TyKind::Never
            }
            Some(T::Underscore) => {
                self.bump();
                TyKind::Infer
            }
            Some(T::Lt | T::Shl) => self.qualified_path_ty()?,
            _ if self.at_path_start() => {
                let path = self.path(PathMode::Type)?;
                if self.at(T::Not)
                    && matches!(
                        self.nth(1),
                        Some(T::OpenParen | T::OpenBracket | T::OpenBrace)
                    )
                {
                    self.bump();
                    let body = self.token_tree()?;
                    TyKind::MacroCall(MacroCall {
                        path,
                        body,
                        span: self.span_from(start),
                        args: None,
                    })
                } else {
                    TyKind::Path(path)
                }
            }
            _ => {
                self.error_expected("type");
                return None;
            }
        };
        Some(Ty {
            kind,
            span: self.span_from(start),
        })
    }

    fn bounds_for_ty(&mut self, allow_plus: bool) -> Option<Vec<GenericBound>> {
        if allow_plus {
            return self.bounds();
        }
        let bound = self.bounds_single()?;
        Some(vec![bound])
    }

    fn bounds_single(&mut self) -> Option<GenericBound> {
        if self.at(T::Lifetime) {
            return Some(GenericBound::Lifetime(self.lifetime()?));
        }
        let start = self.start();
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

    fn fn_ptr(&mut self, is_unsafe: bool) -> Option<TyKind> {
        self.expect(T::Fn)?;
        let inputs = self.comma_list(T::OpenParen, T::CloseParen, |p| {
            // Allow named parameters: `fn(x: i32)`.
            if p.at(T::Ident) && p.nth_at(1, T::Colon) {
                p.bump();
                p.bump();
            }
            p.ty()
        })?;
        let output = if self.eat(T::RArrow) {
            Some(Box::new(self.ty_no_bounds()?))
        } else {
            None
        };
        Some(TyKind::FnPtr {
            is_unsafe,
            inputs,
            output,
        })
    }

    /// `<T as Trait>::Name`
    pub(crate) fn qualified_path_ty(&mut self) -> Option<TyKind> {
        self.expect_split(T::Lt)?;
        let self_ty = Box::new(self.ty()?);
        let trait_ref = if self.eat(T::As) {
            Some(self.path(PathMode::Type)?)
        } else {
            None
        };
        self.expect_split(T::Gt)?;
        let mut rest = Vec::new();
        while self.eat(T::PathSep) {
            let ident = self.ident()?;
            let args = if self.at(T::Lt) {
                Some(self.angle_args()?)
            } else {
                None
            };
            rest.push(PathSegment { ident, args });
        }
        if rest.is_empty() {
            self.error_expected("`::`");
            return None;
        }
        Some(TyKind::QualifiedPath {
            self_ty,
            trait_ref,
            rest,
        })
    }

    pub(crate) fn mutability(&mut self) -> Mutability {
        if self.eat(T::Mut) {
            Mutability::Mut
        } else {
            Mutability::Not
        }
    }
}
