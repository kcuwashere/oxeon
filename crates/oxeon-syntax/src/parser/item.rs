//! Items: functions, structs, enums, traits, impls, modules and friends.

use super::{Parser, T};
use crate::ast::*;
use oxeon_diagnostics::Span;

impl Parser<'_> {
    pub(crate) fn item(&mut self) -> Option<Item> {
        let start = self.start();
        let attrs = self.outer_attrs()?;
        self.item_after_attrs(start, attrs)
    }

    pub(crate) fn item_after_attrs(&mut self, start: u32, attrs: Vec<Attribute>) -> Option<Item> {
        let vis = self.visibility()?;
        let kind = match self.peek() {
            Some(T::Use) => {
                self.bump();
                let tree = self.use_tree()?;
                self.expect(T::Semi)?;
                ItemKind::Use(tree)
            }
            Some(T::Struct) => ItemKind::Struct(self.struct_item()?),
            Some(T::Enum) => ItemKind::Enum(self.enum_item()?),
            Some(T::Trait) => ItemKind::Trait(self.trait_item(false)?),
            Some(T::Unsafe) if self.nth_at(1, T::Trait) => {
                self.bump();
                ItemKind::Trait(self.trait_item(true)?)
            }
            Some(T::Impl) => ItemKind::Impl(self.impl_item(false)?),
            Some(T::Unsafe) if self.nth_at(1, T::Impl) => {
                self.bump();
                ItemKind::Impl(self.impl_item(true)?)
            }
            Some(T::Mod) => ItemKind::Mod(self.mod_item()?),
            Some(T::Const) if matches!(self.nth(1), Some(T::Ident | T::Underscore)) => {
                self.bump();
                let name = if self.eat(T::Underscore) {
                    None
                } else {
                    Some(self.ident()?)
                };
                self.expect(T::Colon)?;
                let ty = self.ty()?;
                let value = if self.eat(T::Eq) {
                    Some(self.expr()?)
                } else {
                    None
                };
                self.expect(T::Semi)?;
                ItemKind::Const(ConstItem { name, ty, value })
            }
            Some(T::Static) => {
                self.bump();
                let mutability = self.mutability();
                let name = self.ident()?;
                self.expect(T::Colon)?;
                let ty = self.ty()?;
                let value = if self.eat(T::Eq) {
                    Some(self.expr()?)
                } else {
                    None
                };
                self.expect(T::Semi)?;
                ItemKind::Static(StaticItem {
                    mutability,
                    name,
                    ty,
                    value,
                })
            }
            Some(T::Type) => {
                let (name, generics, bounds, ty) = self.type_alias()?;
                if !bounds.is_empty() {
                    let span = self.span_from(start);
                    self.error("bounds on a type alias are not supported", span);
                }
                ItemKind::TypeAlias(TypeAliasItem { name, generics, ty })
            }
            Some(T::Fn | T::Const | T::Async | T::Unsafe | T::Extern) => {
                ItemKind::Fn(self.fn_item()?)
            }
            Some(T::Ident) if self.current_text() == "macro_rules" && self.nth_at(1, T::Not) => {
                self.bump();
                self.bump();
                let name = self.ident()?;
                let body = self.token_tree()?;
                if body.delimiter != Delimiter::Brace {
                    self.expect(T::Semi)?;
                }
                ItemKind::MacroRules { name, body }
            }
            _ if self.at_path_start() => ItemKind::MacroCall(self.item_macro_call(start)?),
            _ => {
                self.error_expected("item");
                return None;
            }
        };
        Some(Item {
            attrs,
            vis,
            kind,
            span: self.span_from(start),
        })
    }

    /// `name! (...);`, `name! [...];` or `name! { ... }` in item position.
    fn item_macro_call(&mut self, start: u32) -> Option<MacroCall> {
        let path = self.simple_path()?;
        if !self.at(T::Not) {
            self.error_expected("item");
            return None;
        }
        self.bump();
        let body = self.token_tree()?;
        if body.delimiter != Delimiter::Brace {
            self.expect(T::Semi)?;
        }
        Some(MacroCall {
            path,
            body,
            span: self.span_from(start),
            args: None,
        })
    }

    pub(crate) fn visibility(&mut self) -> Option<Visibility> {
        let start = self.start();
        if !self.eat(T::Pub) {
            return Some(Visibility::Inherited);
        }
        // `pub(crate)`, `pub(super)`, `pub(self)`, `pub(in path)`; but not the
        // tuple field type in `struct S(pub (A, B));`.
        if self.at(T::OpenParen) {
            let restricted = match self.nth(1) {
                Some(T::Crate | T::Super | T::SelfValue) => self.nth_at(2, T::CloseParen),
                Some(T::In) => true,
                _ => false,
            };
            if restricted {
                self.bump();
                self.eat(T::In);
                let path = self.simple_path()?;
                self.expect(T::CloseParen)?;
                return Some(Visibility::Restricted {
                    path,
                    span: self.span_from(start),
                });
            }
        }
        Some(Visibility::Public(self.span_from(start)))
    }

    // ---- use ---------------------------------------------------------------

    fn use_tree(&mut self) -> Option<UseTree> {
        let start = self.start();
        let global = self.eat(T::PathSep);
        let mut segments = Vec::new();
        let kind = loop {
            match self.peek() {
                Some(T::Star) => {
                    self.bump();
                    break UseTreeKind::Glob {
                        prefix: self.use_prefix(global, segments, start),
                    };
                }
                Some(T::OpenBrace) => {
                    let trees = self.comma_list(T::OpenBrace, T::CloseBrace, |p| p.use_tree())?;
                    break UseTreeKind::Nested {
                        prefix: self.use_prefix(global, segments, start),
                        trees,
                    };
                }
                Some(T::Ident | T::SelfValue | T::SelfType | T::Super | T::Crate) => {
                    segments.push(PathSegment {
                        ident: self.bump_as_ident(),
                        args: None,
                    });
                    if self.eat(T::PathSep) {
                        continue;
                    }
                    let rename = if self.eat(T::As) {
                        Some(if self.at(T::Underscore) {
                            self.bump_as_ident()
                        } else {
                            self.ident()?
                        })
                    } else {
                        None
                    };
                    break UseTreeKind::Simple {
                        path: self.use_prefix(global, segments, start),
                        rename,
                    };
                }
                _ => {
                    self.error_expected("identifier, `*` or `{`");
                    return None;
                }
            }
        };
        Some(UseTree {
            kind,
            span: self.span_from(start),
        })
    }

    fn use_prefix(&self, global: bool, segments: Vec<PathSegment>, start: u32) -> Path {
        let end = segments.last().map_or(start, |s| s.ident.span.end);
        Path {
            global,
            segments,
            span: Span::new(start, end),
            qself: None,
        }
    }

    // ---- Functions ---------------------------------------------------------

    fn fn_item(&mut self) -> Option<FnItem> {
        let sig = self.fn_sig()?;
        let body = if self.eat(T::Semi) {
            None
        } else {
            Some(self.block()?)
        };
        Some(FnItem { sig, body })
    }

    fn fn_sig(&mut self) -> Option<FnSig> {
        let start = self.start();
        let is_const = self.eat(T::Const);
        let is_async = self.eat(T::Async);
        let is_unsafe = self.eat(T::Unsafe);
        if self.eat(T::Extern) {
            self.eat(T::Str); // ABI string, e.g. `extern "C"`
        }
        self.expect(T::Fn)?;
        let name = self.ident()?;
        let mut generics = self.generic_params()?;
        self.expect(T::OpenParen)?;
        let self_param = self.self_param()?;
        let mut params = Vec::new();
        if self_param.is_none() || self.eat(T::Comma) {
            while !self.at(T::CloseParen) && !self.at_eof() {
                let param_start = self.start();
                let attrs = self.outer_attrs()?;
                let pat = self.pat_no_alt()?;
                self.expect(T::Colon)?;
                let ty = self.ty()?;
                params.push(Param {
                    attrs,
                    pat,
                    ty,
                    span: self.span_from(param_start),
                });
                if !self.eat(T::Comma) {
                    break;
                }
            }
        }
        self.expect(T::CloseParen)?;
        let ret = if self.eat(T::RArrow) {
            Some(self.ty()?)
        } else {
            None
        };
        self.where_clause(&mut generics)?;
        Some(FnSig {
            is_const,
            is_async,
            is_unsafe,
            name,
            generics,
            self_param,
            params,
            ret,
            span: self.span_from(start),
        })
    }

    /// `self`, `mut self`, `&self`, `&'a mut self`, `self: Ty`.
    fn self_param(&mut self) -> Option<Option<SelfParam>> {
        let start = self.start();
        let kind = match (self.nth(0), self.nth(1), self.nth(2), self.nth(3)) {
            (Some(T::SelfValue), ..) => {
                self.bump();
                self.explicit_self(Mutability::Not)?
            }
            (Some(T::Mut), Some(T::SelfValue), ..) => {
                self.bump();
                self.bump();
                self.explicit_self(Mutability::Mut)?
            }
            (Some(T::And), Some(T::SelfValue), ..) => {
                self.bump();
                self.bump();
                SelfKind::Ref(None, Mutability::Not)
            }
            (Some(T::And), Some(T::Mut), Some(T::SelfValue), _) => {
                self.bump();
                self.bump();
                self.bump();
                SelfKind::Ref(None, Mutability::Mut)
            }
            (Some(T::And), Some(T::Lifetime), Some(T::SelfValue), _) => {
                self.bump();
                let lifetime = self.lifetime();
                self.bump();
                SelfKind::Ref(lifetime, Mutability::Not)
            }
            (Some(T::And), Some(T::Lifetime), Some(T::Mut), Some(T::SelfValue)) => {
                self.bump();
                let lifetime = self.lifetime();
                self.bump();
                self.bump();
                SelfKind::Ref(lifetime, Mutability::Mut)
            }
            _ => return Some(None),
        };
        Some(Some(SelfParam {
            kind,
            span: self.span_from(start),
        }))
    }

    fn explicit_self(&mut self, mutability: Mutability) -> Option<SelfKind> {
        if self.eat(T::Colon) {
            return Some(SelfKind::Explicit(mutability, self.ty()?));
        }
        Some(SelfKind::Value(mutability))
    }

    // ---- Structs and enums -------------------------------------------------

    fn struct_item(&mut self) -> Option<StructItem> {
        self.expect(T::Struct)?;
        let name = self.ident()?;
        let mut generics = self.generic_params()?;
        self.where_clause(&mut generics)?;
        let fields = match self.peek() {
            Some(T::OpenBrace) => VariantData::Named(self.named_fields()?),
            Some(T::OpenParen) => {
                let fields = self.tuple_fields()?;
                self.where_clause(&mut generics)?;
                self.expect(T::Semi)?;
                VariantData::Tuple(fields)
            }
            Some(T::Semi) => {
                self.bump();
                VariantData::Unit
            }
            _ => {
                self.error_expected("`{`, `(` or `;`");
                return None;
            }
        };
        Some(StructItem {
            name,
            generics,
            fields,
        })
    }

    fn named_fields(&mut self) -> Option<Vec<FieldDef>> {
        self.comma_list(T::OpenBrace, T::CloseBrace, |p| {
            let start = p.start();
            let attrs = p.outer_attrs()?;
            let vis = p.visibility()?;
            let name = p.ident()?;
            p.expect(T::Colon)?;
            let ty = p.ty()?;
            Some(FieldDef {
                attrs,
                vis,
                name: Some(name),
                ty,
                span: p.span_from(start),
            })
        })
    }

    fn tuple_fields(&mut self) -> Option<Vec<FieldDef>> {
        self.comma_list(T::OpenParen, T::CloseParen, |p| {
            let start = p.start();
            let attrs = p.outer_attrs()?;
            let vis = p.visibility()?;
            let ty = p.ty()?;
            Some(FieldDef {
                attrs,
                vis,
                name: None,
                ty,
                span: p.span_from(start),
            })
        })
    }

    fn enum_item(&mut self) -> Option<EnumItem> {
        self.expect(T::Enum)?;
        let name = self.ident()?;
        let mut generics = self.generic_params()?;
        self.where_clause(&mut generics)?;
        let variants = self.comma_list(T::OpenBrace, T::CloseBrace, |p| {
            let start = p.start();
            let attrs = p.outer_attrs()?;
            let name = p.ident()?;
            let fields = match p.peek() {
                Some(T::OpenBrace) => VariantData::Named(p.named_fields()?),
                Some(T::OpenParen) => VariantData::Tuple(p.tuple_fields()?),
                _ => VariantData::Unit,
            };
            let discriminant = if p.eat(T::Eq) { Some(p.expr()?) } else { None };
            Some(Variant {
                attrs,
                name,
                fields,
                discriminant,
                span: p.span_from(start),
            })
        })?;
        Some(EnumItem {
            name,
            generics,
            variants,
        })
    }

    // ---- Traits and impls --------------------------------------------------

    fn trait_item(&mut self, is_unsafe: bool) -> Option<TraitItem> {
        self.expect(T::Trait)?;
        let name = self.ident()?;
        let mut generics = self.generic_params()?;
        let supertraits = if self.eat(T::Colon) {
            self.bounds()?
        } else {
            Vec::new()
        };
        self.where_clause(&mut generics)?;
        let items = self.assoc_items()?;
        Some(TraitItem {
            is_unsafe,
            name,
            generics,
            supertraits,
            items,
        })
    }

    fn impl_item(&mut self, is_unsafe: bool) -> Option<ImplItem> {
        self.expect(T::Impl)?;
        // `impl<T>` declares generics; `impl <T as Trait>::X` would not, but
        // that form is rare enough to not support.
        let mut generics = self.generic_params()?;
        let negative = self.at(T::Not) && !self.nth_at(1, T::OpenBrace);
        if negative {
            self.bump();
        }
        let first = self.ty_no_bounds()?;
        let (trait_ref, self_ty) = if self.eat(T::For) {
            let trait_ref = match first.kind {
                TyKind::Path(path) => path,
                _ => {
                    self.error("expected a trait path before `for`", first.span);
                    return None;
                }
            };
            (Some(trait_ref), self.ty_no_bounds()?)
        } else {
            (None, first)
        };
        self.where_clause(&mut generics)?;
        let items = self.assoc_items()?;
        Some(ImplItem {
            is_unsafe,
            generics,
            negative,
            trait_ref,
            self_ty,
            items,
        })
    }

    fn assoc_items(&mut self) -> Option<Vec<AssocItem>> {
        self.expect(T::OpenBrace)?;
        self.inner_attrs()?;
        let mut items = Vec::new();
        while !self.at(T::CloseBrace) && !self.at_eof() {
            let before = self.pos;
            match self.assoc_item() {
                Some(item) => items.push(item),
                None => {
                    self.recover_item();
                    if self.pos == before && !self.at(T::CloseBrace) {
                        self.bump();
                    }
                }
            }
        }
        self.expect(T::CloseBrace)?;
        Some(items)
    }

    fn assoc_item(&mut self) -> Option<AssocItem> {
        let start = self.start();
        let attrs = self.outer_attrs()?;
        let vis = self.visibility()?;
        let kind = match self.peek() {
            Some(T::Const) if self.nth_at(1, T::Ident) => {
                self.bump();
                let name = self.ident()?;
                self.expect(T::Colon)?;
                let ty = self.ty()?;
                let value = if self.eat(T::Eq) {
                    Some(self.expr()?)
                } else {
                    None
                };
                self.expect(T::Semi)?;
                AssocItemKind::Const { name, ty, value }
            }
            Some(T::Type) => {
                let (name, generics, bounds, ty) = self.type_alias()?;
                AssocItemKind::Type {
                    name,
                    generics,
                    bounds,
                    ty,
                }
            }
            Some(T::Fn | T::Const | T::Async | T::Unsafe | T::Extern) => {
                AssocItemKind::Fn(self.fn_item()?)
            }
            _ if self.at_path_start() => AssocItemKind::MacroCall(self.item_macro_call(start)?),
            _ => {
                self.error_expected("`fn`, `const` or `type`");
                return None;
            }
        };
        Some(AssocItem {
            attrs,
            vis,
            kind,
            span: self.span_from(start),
        })
    }

    /// `type Name<G>: Bounds where .. = Ty;`
    fn type_alias(&mut self) -> Option<(Ident, Generics, Vec<GenericBound>, Option<Ty>)> {
        self.expect(T::Type)?;
        let name = self.ident()?;
        let mut generics = self.generic_params()?;
        let bounds = if self.eat(T::Colon) {
            self.bounds()?
        } else {
            Vec::new()
        };
        self.where_clause(&mut generics)?;
        let ty = if self.eat(T::Eq) {
            Some(self.ty()?)
        } else {
            None
        };
        self.expect(T::Semi)?;
        Some((name, generics, bounds, ty))
    }

    // ---- Modules -----------------------------------------------------------

    fn mod_item(&mut self) -> Option<ModItem> {
        self.expect(T::Mod)?;
        let name = self.ident()?;
        if self.eat(T::Semi) {
            return Some(ModItem {
                name,
                items: None,
                inner_attrs: Vec::new(),
            });
        }
        self.expect(T::OpenBrace)?;
        let inner_attrs = self.inner_attrs()?;
        let items = self.items(true);
        self.expect(T::CloseBrace)?;
        Some(ModItem {
            name,
            items: Some(items),
            inner_attrs,
        })
    }
}
