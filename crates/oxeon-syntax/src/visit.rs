//! Read-only traversal of the syntax tree.
//!
//! Implement [`Visitor`] and override the `visit_*` methods for the nodes you
//! care about; call the matching `walk_*` function inside an override to keep
//! descending into children.
//!
//! ```
//! use oxeon_syntax::{ast::*, parse, visit::{self, Visitor}};
//!
//! struct CountCalls(usize);
//! impl Visitor for CountCalls {
//!     fn visit_expr(&mut self, expr: &Expr) {
//!         if matches!(expr.kind, ExprKind::Call { .. }) {
//!             self.0 += 1;
//!         }
//!         visit::walk_expr(self, expr);
//!     }
//! }
//!
//! let parsed = parse("fn f() { g(h(1)); }");
//! let mut counter = CountCalls(0);
//! counter.visit_file(&parsed.file);
//! assert_eq!(counter.0, 2);
//! ```

use crate::ast::*;

pub trait Visitor: Sized {
    fn visit_file(&mut self, file: &SourceFile) {
        walk_file(self, file);
    }
    fn visit_item(&mut self, item: &Item) {
        walk_item(self, item);
    }
    fn visit_assoc_item(&mut self, item: &AssocItem) {
        walk_assoc_item(self, item);
    }
    fn visit_fn(&mut self, f: &FnItem) {
        walk_fn(self, f);
    }
    fn visit_block(&mut self, block: &Block) {
        walk_block(self, block);
    }
    fn visit_stmt(&mut self, stmt: &Stmt) {
        walk_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &Expr) {
        walk_expr(self, expr);
    }
    fn visit_pat(&mut self, pat: &Pat) {
        walk_pat(self, pat);
    }
    fn visit_ty(&mut self, ty: &Ty) {
        walk_ty(self, ty);
    }
    fn visit_path(&mut self, path: &Path) {
        walk_path(self, path);
    }
    fn visit_generics(&mut self, generics: &Generics) {
        walk_generics(self, generics);
    }
    fn visit_macro_call(&mut self, mac: &MacroCall) {
        walk_macro_call(self, mac);
    }
}

/// Visits the arguments of a built-in macro (`vec![..]`); other macros'
/// bodies are tokens.
pub fn walk_macro_call<V: Visitor>(v: &mut V, mac: &MacroCall) {
    match &mac.args {
        Some(MacroArgs::List(es)) => {
            for e in es {
                v.visit_expr(e);
            }
        }
        Some(MacroArgs::Format(f)) => {
            for e in &f.args {
                v.visit_expr(e);
            }
        }
        Some(MacroArgs::Repeat { value, count }) => {
            v.visit_expr(value);
            v.visit_expr(count);
        }
        Some(MacroArgs::Matches { value, pat, guard }) => {
            v.visit_expr(value);
            v.visit_pat(pat);
            if let Some(g) = guard {
                v.visit_expr(g);
            }
        }
        Some(MacroArgs::Expansion(e)) => v.visit_expr(e),
        None => {}
    }
}

pub fn walk_file<V: Visitor>(v: &mut V, file: &SourceFile) {
    for item in &file.items {
        v.visit_item(item);
    }
}

pub fn walk_item<V: Visitor>(v: &mut V, item: &Item) {
    match &item.kind {
        ItemKind::Fn(f) => v.visit_fn(f),
        ItemKind::Struct(s) => {
            v.visit_generics(&s.generics);
            walk_variant_data(v, &s.fields);
        }
        ItemKind::Enum(e) => {
            v.visit_generics(&e.generics);
            for variant in &e.variants {
                walk_variant_data(v, &variant.fields);
                if let Some(d) = &variant.discriminant {
                    v.visit_expr(d);
                }
            }
        }
        ItemKind::Trait(t) => {
            v.visit_generics(&t.generics);
            walk_bounds(v, &t.supertraits);
            for assoc in &t.items {
                v.visit_assoc_item(assoc);
            }
        }
        ItemKind::Impl(i) => {
            v.visit_generics(&i.generics);
            if let Some(t) = &i.trait_ref {
                v.visit_path(t);
            }
            v.visit_ty(&i.self_ty);
            for assoc in &i.items {
                v.visit_assoc_item(assoc);
            }
        }
        ItemKind::Mod(m) => {
            for item in m.items.iter().flatten() {
                v.visit_item(item);
            }
        }
        ItemKind::Const(c) => {
            v.visit_ty(&c.ty);
            if let Some(e) = &c.value {
                v.visit_expr(e);
            }
        }
        ItemKind::Static(s) => {
            v.visit_ty(&s.ty);
            if let Some(e) = &s.value {
                v.visit_expr(e);
            }
        }
        ItemKind::TypeAlias(t) => {
            v.visit_generics(&t.generics);
            if let Some(ty) = &t.ty {
                v.visit_ty(ty);
            }
        }
        ItemKind::MacroCall(m) => v.visit_macro_call(m),
        ItemKind::Use(_) | ItemKind::MacroRules { .. } => {}
    }
}

fn walk_variant_data<V: Visitor>(v: &mut V, data: &VariantData) {
    if let VariantData::Named(fields) | VariantData::Tuple(fields) = data {
        for field in fields {
            v.visit_ty(&field.ty);
        }
    }
}

pub fn walk_assoc_item<V: Visitor>(v: &mut V, item: &AssocItem) {
    match &item.kind {
        AssocItemKind::Fn(f) => v.visit_fn(f),
        AssocItemKind::Const { ty, value, .. } => {
            v.visit_ty(ty);
            if let Some(e) = value {
                v.visit_expr(e);
            }
        }
        AssocItemKind::Type {
            generics,
            bounds,
            ty,
            ..
        } => {
            v.visit_generics(generics);
            walk_bounds(v, bounds);
            if let Some(ty) = ty {
                v.visit_ty(ty);
            }
        }
        AssocItemKind::MacroCall(m) => v.visit_macro_call(m),
    }
}

pub fn walk_fn<V: Visitor>(v: &mut V, f: &FnItem) {
    v.visit_generics(&f.sig.generics);
    if let Some(SelfParam {
        kind: SelfKind::Explicit(_, ty),
        ..
    }) = &f.sig.self_param
    {
        v.visit_ty(ty);
    }
    for param in &f.sig.params {
        v.visit_pat(&param.pat);
        v.visit_ty(&param.ty);
    }
    if let Some(ret) = &f.sig.ret {
        v.visit_ty(ret);
    }
    if let Some(body) = &f.body {
        v.visit_block(body);
    }
}

pub fn walk_generics<V: Visitor>(v: &mut V, generics: &Generics) {
    for param in &generics.params {
        match param {
            GenericParam::Type {
                bounds, default, ..
            } => {
                walk_bounds(v, bounds);
                if let Some(d) = default {
                    v.visit_ty(d);
                }
            }
            GenericParam::Const { ty, default, .. } => {
                v.visit_ty(ty);
                if let Some(d) = default {
                    v.visit_expr(d);
                }
            }
            GenericParam::Lifetime { .. } => {}
        }
    }
    for predicate in &generics.where_clause {
        if let WherePredicate::Bound { ty, bounds, .. } = predicate {
            v.visit_ty(ty);
            walk_bounds(v, bounds);
        }
    }
}

fn walk_bounds<V: Visitor>(v: &mut V, bounds: &[GenericBound]) {
    for bound in bounds {
        if let GenericBound::Trait { path, .. } = bound {
            v.visit_path(path);
        }
    }
}

pub fn walk_block<V: Visitor>(v: &mut V, block: &Block) {
    for stmt in &block.stmts {
        v.visit_stmt(stmt);
    }
}

pub fn walk_stmt<V: Visitor>(v: &mut V, stmt: &Stmt) {
    match &stmt.kind {
        StmtKind::Let(l) => {
            v.visit_pat(&l.pat);
            if let Some(ty) = &l.ty {
                v.visit_ty(ty);
            }
            if let Some(init) = &l.init {
                v.visit_expr(init);
            }
            if let Some(b) = &l.else_block {
                v.visit_block(b);
            }
        }
        StmtKind::Item(item) => v.visit_item(item),
        StmtKind::Expr { expr, .. } => v.visit_expr(expr),
        StmtKind::Empty => {}
    }
}

pub fn walk_expr<V: Visitor>(v: &mut V, expr: &Expr) {
    match &expr.kind {
        ExprKind::Lit(_) | ExprKind::Continue { .. } => {}
        ExprKind::Path(p) => v.visit_path(p),
        ExprKind::Unary { expr, .. }
        | ExprKind::Ref { expr, .. }
        | ExprKind::Try(expr)
        | ExprKind::Await(expr)
        | ExprKind::Paren(expr)
        | ExprKind::Field { expr, .. } => v.visit_expr(expr),
        ExprKind::Binary { lhs, rhs, .. }
        | ExprKind::Assign { lhs, rhs }
        | ExprKind::AssignOp { lhs, rhs, .. } => {
            v.visit_expr(lhs);
            v.visit_expr(rhs);
        }
        ExprKind::Cast { expr, ty } => {
            v.visit_expr(expr);
            v.visit_ty(ty);
        }
        ExprKind::Call { func, args } => {
            v.visit_expr(func);
            args.iter().for_each(|a| v.visit_expr(a));
        }
        ExprKind::MethodCall {
            receiver,
            turbofish,
            args,
            ..
        } => {
            v.visit_expr(receiver);
            walk_generic_args(v, turbofish.as_ref());
            args.iter().for_each(|a| v.visit_expr(a));
        }
        ExprKind::Index { expr, index } => {
            v.visit_expr(expr);
            v.visit_expr(index);
        }
        ExprKind::Range { start, end, .. } => {
            if let Some(s) = start {
                v.visit_expr(s);
            }
            if let Some(e) = end {
                v.visit_expr(e);
            }
        }
        ExprKind::Tuple(es) | ExprKind::Array(es) => es.iter().for_each(|e| v.visit_expr(e)),
        ExprKind::ArrayRepeat { value, count } => {
            v.visit_expr(value);
            v.visit_expr(count);
        }
        ExprKind::Struct { path, fields, base } => {
            v.visit_path(path);
            for f in fields {
                if let Some(value) = &f.value {
                    v.visit_expr(value);
                }
            }
            if let Some(b) = base {
                v.visit_expr(b);
            }
        }
        ExprKind::Block { block, .. }
        | ExprKind::Unsafe(block)
        | ExprKind::Const(block)
        | ExprKind::Async { block, .. }
        | ExprKind::Loop { body: block, .. } => v.visit_block(block),
        ExprKind::If { cond, then, else_ } => {
            v.visit_expr(cond);
            v.visit_block(then);
            if let Some(e) = else_ {
                v.visit_expr(e);
            }
        }
        ExprKind::Let { pat, expr } => {
            v.visit_pat(pat);
            v.visit_expr(expr);
        }
        ExprKind::Match { scrutinee, arms } => {
            v.visit_expr(scrutinee);
            for arm in arms {
                v.visit_pat(&arm.pat);
                if let Some(g) = &arm.guard {
                    v.visit_expr(g);
                }
                v.visit_expr(&arm.body);
            }
        }
        ExprKind::While { cond, body, .. } => {
            v.visit_expr(cond);
            v.visit_block(body);
        }
        ExprKind::For {
            pat, iter, body, ..
        } => {
            v.visit_pat(pat);
            v.visit_expr(iter);
            v.visit_block(body);
        }
        ExprKind::Break { value, .. } | ExprKind::Return(value) => {
            if let Some(val) = value {
                v.visit_expr(val);
            }
        }
        ExprKind::Closure(c) => {
            for p in &c.params {
                v.visit_pat(&p.pat);
                if let Some(t) = &p.ty {
                    v.visit_ty(t);
                }
            }
            if let Some(r) = &c.ret {
                v.visit_ty(r);
            }
            v.visit_expr(&c.body);
        }
        ExprKind::MacroCall(m) => v.visit_macro_call(m),
    }
}

pub fn walk_pat<V: Visitor>(v: &mut V, pat: &Pat) {
    match &pat.kind {
        PatKind::Wild | PatKind::Rest => {}
        PatKind::Ident { sub, .. } => {
            if let Some(s) = sub {
                v.visit_pat(s);
            }
        }
        PatKind::Path(p) => v.visit_path(p),
        PatKind::TupleStruct { path, elems } => {
            v.visit_path(path);
            elems.iter().for_each(|e| v.visit_pat(e));
        }
        PatKind::Struct { path, fields, .. } => {
            v.visit_path(path);
            for f in fields {
                if let Some(p) = &f.pat {
                    v.visit_pat(p);
                }
            }
        }
        PatKind::Tuple(ps) | PatKind::Slice(ps) | PatKind::Or(ps) => {
            ps.iter().for_each(|p| v.visit_pat(p))
        }
        PatKind::Ref { pat, .. } | PatKind::Paren(pat) => v.visit_pat(pat),
        PatKind::Lit(e) => v.visit_expr(e),
        PatKind::Range { start, end, .. } => {
            if let Some(s) = start {
                v.visit_expr(s);
            }
            if let Some(e) = end {
                v.visit_expr(e);
            }
        }
        PatKind::MacroCall(m) => v.visit_macro_call(m),
    }
}

pub fn walk_ty<V: Visitor>(v: &mut V, ty: &Ty) {
    match &ty.kind {
        TyKind::Path(p) => v.visit_path(p),
        TyKind::QualifiedPath {
            self_ty,
            trait_ref,
            rest,
        } => {
            v.visit_ty(self_ty);
            if let Some(t) = trait_ref {
                v.visit_path(t);
            }
            for seg in rest {
                walk_generic_args(v, seg.args.as_ref());
            }
        }
        TyKind::Ref { ty, .. } | TyKind::Ptr { ty, .. } | TyKind::Slice(ty) => v.visit_ty(ty),
        TyKind::Array { elem, len } => {
            v.visit_ty(elem);
            v.visit_expr(len);
        }
        TyKind::Tuple(ts) => ts.iter().for_each(|t| v.visit_ty(t)),
        TyKind::FnPtr { inputs, output, .. } => {
            inputs.iter().for_each(|t| v.visit_ty(t));
            if let Some(o) = output {
                v.visit_ty(o);
            }
        }
        TyKind::ImplTrait(bounds) | TyKind::DynTrait(bounds) => walk_bounds(v, bounds),
        TyKind::MacroCall(m) => v.visit_macro_call(m),
        TyKind::Never | TyKind::Infer => {}
    }
}

pub fn walk_path<V: Visitor>(v: &mut V, path: &Path) {
    for seg in &path.segments {
        walk_generic_args(v, seg.args.as_ref());
    }
}

fn walk_generic_args<V: Visitor>(v: &mut V, args: Option<&GenericArgs>) {
    match args {
        Some(GenericArgs::AngleBracketed { args, .. }) => {
            for arg in args {
                match arg {
                    GenericArg::Type(t) | GenericArg::Binding { ty: t, .. } => v.visit_ty(t),
                    GenericArg::Const(e) => v.visit_expr(e),
                    GenericArg::Lifetime(_) => {}
                }
            }
        }
        Some(GenericArgs::Parenthesized { inputs, output, .. }) => {
            inputs.iter().for_each(|t| v.visit_ty(t));
            if let Some(o) = output {
                v.visit_ty(o);
            }
        }
        None => {}
    }
}
