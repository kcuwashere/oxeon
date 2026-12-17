//! Format strings and macros: what can be printed, and how.

use super::*;

impl<'t, 'a> FnCx<'t, 'a> {
    /// `vec![a, b]` and `vec![x; n]` are a `Vec`, logging macros are `()`
    /// and `panic!` and friends `!`; other macros aren't typed.
    pub(super) fn macro_call(&mut self, m: &ast::MacroCall) -> Ty {
        if let Some(ast::MacroArgs::Format(f)) = &m.args {
            let (pieces, args) = (&f.pieces, &f.args);
            if matches!(
                f.level,
                format::Level::Format
                    | format::Level::Write
                    | format::Level::Print
                    | format::Level::EPrint
            ) {
                self.makes_text = true;
            }
            let tys: Vec<Ty> = args.iter().map(|e| self.expr(e)).collect();
            // `{:1$}`, `{:.*}`: a width or precision is a `usize`.
            for piece in pieces {
                if let ast::FormatPiece::Arg { spec, .. } = piece {
                    for i in [spec.width_arg, spec.precision_arg].into_iter().flatten() {
                        if let (Some(e), Some(t)) = (args.get(i), tys.get(i)) {
                            self.coerce(t, &Ty::Int(IntTy::Usize), e.span);
                        }
                    }
                }
            }
            for piece in pieces {
                if let ast::FormatPiece::Arg { index, spec, .. } = piece
                    && let (Some(e), Some(ty)) = (args.get(*index), tys.get(*index))
                {
                    self.format_checks.push((e.span, ty.clone(), spec.kind));
                }
            }
            // `assert!(cond)`: a `bool`. `assert_eq!(a, b)`: values that
            // compare, and print with `{:?}` when they differ.
            match f.level {
                format::Level::Assert => {
                    if let (Some(e), Some(t)) = (args.last(), tys.last()) {
                        self.coerce(t, &Ty::Bool, e.span);
                    }
                }
                format::Level::AssertEq | format::Level::AssertNe if args.len() >= 2 => {
                    let n = args.len();
                    let (a, b) = (&tys[n - 2], &tys[n - 1]);
                    let (l, r) = (
                        self.shallow(a).strip_refs().clone(),
                        self.shallow(b).strip_refs().clone(),
                    );
                    if !self.is_text_pair(&l, &r) && !self.unify(&l, &r) {
                        self.mismatch(&l, &r, args[n - 1].span);
                    }
                    self.compare_checks.push((
                        args[n - 2].span.to(args[n - 1].span),
                        l,
                        BinaryOp::Eq,
                    ));
                    self.format_checks
                        .push((args[n - 2].span, a.clone(), format::Kind::Debug));
                    self.format_checks
                        .push((args[n - 1].span, b.clone(), format::Kind::Debug));
                }
                _ => {}
            }
            // `panic!` and friends don't return; `format!` makes a `String`.
            return match f.level {
                format::Level::Panic => Ty::Never,
                // `write!(w, ..)` into an `io::Write`: `io::Result<()>`.
                format::Level::Write
                    if let (Some(dest), Some(t)) = (args.last(), tys.last())
                        && let Some(io_write) = self.t.res.lang(LangItem::IoWrite)
                        && let inner = self.deep(t).strip_refs().clone()
                        && !matches!(inner, Ty::Infer(_) | Ty::Unknown)
                        && self.implements(&inner, io_write, 0) =>
                {
                    self.io_writes.push((dest.span, inner));
                    match (self.t.result_def(), self.t.res.lang(LangItem::IoError)) {
                        (Some(result), Some(error)) => {
                            Ty::Adt(result, vec![Ty::Unit, Ty::Adt(error, Vec::new())])
                        }
                        _ => Ty::Unknown,
                    }
                }
                // `write!(f, ..)`: `fmt::Result`.
                format::Level::Write => match (self.t.result_def(), self.t.fmt_error_def) {
                    (Some(result), Some(error)) => {
                        Ty::Adt(result, vec![Ty::Unit, Ty::Adt(error, Vec::new())])
                    }
                    _ => Ty::Unknown,
                },
                format::Level::Format => self
                    .t
                    .string_def
                    .map_or(Ty::Unknown, |d| Ty::Adt(d, Vec::new())),
                _ => Ty::Unit,
            };
        }
        // `children![..]`: what it expands to.
        if let Some(ast::MacroArgs::Expansion(e)) = &m.args {
            return self.expr(e);
        }
        // `matches!(value, pattern if guard)`: whether it matches.
        if let Some(ast::MacroArgs::Matches { value, pat, guard }) = &m.args {
            let t = self.expr(value);
            self.pat(pat, &t, None);
            if let Some(g) = guard {
                let gt = self.expr(g);
                self.coerce(&gt, &Ty::Bool, g.span);
            }
            return Ty::Bool;
        }
        // `include_str!` and `include_bytes!` that the loader didn't expand
        // (in an editor's view of a file): what they'd be.
        match m.path.segments.last().map(|s| s.ident.name.as_str()) {
            Some("include_str") => return Ty::Ref(false, Box::new(Ty::Str)),
            Some("include_bytes") => {
                return Ty::Ref(false, Box::new(Ty::Slice(Box::new(Ty::Int(IntTy::U8)))));
            }
            _ => {}
        }
        let (Some(args), Some(vec)) = (&m.args, self.t.vec_def) else {
            return Ty::Unknown;
        };
        let expected_elem = self.vec_elements.take();
        let elem = self.fresh(VarKind::General);
        match args {
            ast::MacroArgs::List(es) => {
                if let Some(expected) = &expected_elem {
                    self.unify(&elem, expected);
                }
                for e in es {
                    let t = match &expected_elem {
                        Some(expected) => self.expr_expecting(e, expected),
                        None => self.expr(e),
                    };
                    self.coerce(&t, &elem, e.span);
                }
            }
            ast::MacroArgs::Repeat { value, count } => {
                if let Some(expected) = &expected_elem {
                    self.unify(&elem, expected);
                }
                let t = match &expected_elem {
                    Some(expected) => self.expr_expecting(value, expected),
                    None => self.expr(value),
                };
                self.coerce(&t, &elem, value.span);
                let c = self.expr(count);
                self.coerce(&c, &Ty::Int(IntTy::Usize), count.span);
                // `vec![value; n]` clones it (`[value; n]` copies).
                self.vec_clone_checks.push((value.span, elem.clone()));
            }
            ast::MacroArgs::Format(_)
            | ast::MacroArgs::Matches { .. }
            | ast::MacroArgs::Expansion(_) => {
                unreachable!("handled above")
            }
        }
        Ty::Adt(vec, vec![elem])
    }
}

impl<'a> Tables<'a> {
    /// Whether a logging macro can format a value of type `ty` with `kind`
    /// (`{}`, `{:?}`, `{:x}`, ..): numbers, `bool` and `char`, and for
    /// `{:?}` tuples and structs that derive `Debug` (and glam's vectors for
    /// `{}`), all through references.
    pub(super) fn printable(&self, ty: &Ty, kind: format::Kind) -> Result<(), NotPrintable> {
        self.printable_in(ty, kind, &mut Vec::new())
    }

    /// [`Self::printable`], with the structs and enums it's in already:
    /// a type that holds itself (`enum E { N(i64), Add(Box<E>, Box<E>) }`)
    /// is as printable as its other fields.
    fn printable_in(
        &self,
        ty: &Ty,
        kind: format::Kind,
        seen: &mut Vec<Ty>,
    ) -> Result<(), NotPrintable> {
        let scalar = |k: format::ArgKind| {
            if k.supports(kind) {
                Ok(())
            } else {
                Err(NotPrintable::Trait(ty.display(self.res), kind))
            }
        };
        match ty {
            Ty::Ref(_, t) | Ty::Box(t) => self.printable_in(t, kind, seen),
            // `dyn Error`: through the text methods its method table has.
            Ty::Dyn(tr, _, _) if self.method(*tr, dyn_text_method(kind)).is_some() => Ok(()),
            // Through the library's `impl Display` and `impl Debug`, and its
            // `__u128_fmt_radix` for the other bases.
            Ty::Int(IntTy::I128 | IntTy::U128)
                if matches!(
                    kind,
                    format::Kind::Display
                        | format::Kind::Debug
                        | format::Kind::LowerHex
                        | format::Kind::UpperHex
                        | format::Kind::Octal
                        | format::Kind::Binary
                ) =>
            {
                Ok(())
            }
            Ty::Int(IntTy::I128 | IntTy::U128) => Err(NotPrintable::Unsupported(
                "formatting 128-bit integers with `{:e}` isn't supported yet",
            )),
            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char => {
                scalar(arg_kind(ty).expect("a scalar"))
            }
            // (Not known yet, when a value is made a `dyn Debug`: what it
            // becomes is checked where it's printed.)
            Ty::Unknown | Ty::Never | Ty::Infer(_) => Ok(()),
            Ty::Str => scalar(format::ArgKind::Str),
            Ty::Unit | Ty::Tuple(_) if kind != format::Kind::Debug => {
                Err(NotPrintable::Trait(ty.display(self.res), kind))
            }
            Ty::Unit => Ok(()),
            Ty::Tuple(ts) => ts.iter().try_for_each(|t| self.printable_in(t, kind, seen)),
            Ty::Array(_, _) | Ty::Slice(_) if kind != format::Kind::Debug => {
                Err(NotPrintable::Trait(ty.display(self.res), kind))
            }
            Ty::Array(t, _) | Ty::Slice(t) => self.printable_in(t, format::Kind::Debug, seen),
            Ty::Adt(..) if is_entity(ty, self.res) => scalar(format::ArgKind::Entity),
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::String) => {
                scalar(format::ArgKind::Str)
            }
            // A list: its elements, `[1, 2, 3]`.
            Ty::Adt(d, args) if Some(*d) == self.res.lang(LangItem::Vec) => {
                if kind != format::Kind::Debug {
                    return Err(NotPrintable::Trait(ty.display(self.res), kind));
                }
                args.iter()
                    .try_for_each(|t| self.printable_in(t, format::Kind::Debug, seen))
            }
            // `T: fmt::Display` (or `fmt::Debug`).
            Ty::Param(_) | Ty::Assoc(..)
                if {
                    let want = if kind == format::Kind::Debug {
                        self.debug_def
                    } else {
                        self.display_def
                    };
                    want.is_some_and(|w| self.bounds_of(ty).contains(&w))
                } =>
            {
                Ok(())
            }
            // `impl fmt::Display` (or `fmt::Debug`): its `fmt` writes it.
            Ty::Adt(..)
                if fmt_method(
                    &self.trait_impls,
                    if kind == format::Kind::Debug {
                        self.debug_def
                    } else {
                        self.display_def
                    },
                    ty,
                )
                .is_some() =>
            {
                Ok(())
            }
            Ty::Adt(..) if seen.contains(ty) => Ok(()),
            Ty::Adt(d, args) => {
                seen.push(ty.clone());
                let glam = is_glam(self.res, *d);
                let traits_ok = match kind {
                    format::Kind::Debug => self.res.debug_types.contains(d),
                    format::Kind::Display => glam,
                    _ => false,
                };
                if !traits_ok {
                    return Err(NotPrintable::Trait(ty.display(self.res), kind));
                }
                // An enum: each variant's fields.
                if self.res.def(*d).kind == DefKind::Enum {
                    if kind != format::Kind::Debug {
                        return Err(NotPrintable::Trait(ty.display(self.res), kind));
                    }
                    let variants = self
                        .res
                        .defs
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| v.kind == DefKind::Variant && v.parent == Some(*d));
                    for (i, _) in variants {
                        let fields = self
                            .struct_fields(DefId(i as u32), args)
                            .unwrap_or_default();
                        fields
                            .iter()
                            .try_for_each(|t| self.printable_in(t, format::Kind::Debug, seen))?;
                    }
                    return Ok(());
                }
                let Some(fields) = self.struct_fields(*d, args) else {
                    return Err(NotPrintable::Trait(ty.display(self.res), kind));
                };
                let field_kind = if glam { kind } else { format::Kind::Debug };
                fields
                    .iter()
                    .try_for_each(|t| self.printable_in(t, field_kind, seen))
            }
            _ => Err(NotPrintable::Trait(ty.display(self.res), kind)),
        }
    }
}

/// The method of a trait's method table that gives a `dyn` value's text
/// for `{}` (or `{:?}`): `Error`'s `__display` (`__debug`).
pub fn dyn_text_method(kind: format::Kind) -> &'static str {
    if kind == format::Kind::Debug {
        "__debug"
    } else {
        "__display"
    }
}

/// Why a logging macro can't format a value.
pub(super) enum NotPrintable {
    /// The type doesn't implement the formatting trait.
    Trait(String, format::Kind),
    Unsupported(&'static str),
}

impl NotPrintable {
    pub(super) fn diagnostic(self, span: Span) -> Diagnostic {
        match self {
            NotPrintable::Trait(ty, kind) => {
                let d = Diagnostic::error(
                    format!("`{ty}` doesn't implement `{}`", kind.trait_name()),
                    span,
                )
                .with_code("E0277");
                match kind {
                    format::Kind::Display => d.with_help(format!(
                        "use `{{:?}}` to print it with `Debug`{}",
                        if ty.starts_with(['(', '&'])
                            || ty.chars().next().is_some_and(char::is_lowercase)
                        {
                            ""
                        } else {
                            ", after adding `#[derive(Debug)]` to it, or implement `fmt::Display` for it"
                        }
                    )),
                    format::Kind::Debug => {
                        d.with_help("add `#[derive(Debug)]` to it, or log its fields")
                    }
                    _ => d,
                }
            }
            NotPrintable::Unsupported(what) => Diagnostic::error(what, span).with_code("E0277"),
        }
    }
}

/// How a logging macro sends a value of this type to the host, if it's a
/// number (up to 64 bits), `bool` or `char`.
pub fn arg_kind(ty: &Ty) -> Option<format::ArgKind> {
    use format::ArgKind as K;
    Some(match ty {
        Ty::Int(IntTy::I8) => K::I8,
        Ty::Int(IntTy::I16) => K::I16,
        Ty::Int(IntTy::I32) => K::I32,
        Ty::Int(IntTy::I64) => K::I64,
        Ty::Int(IntTy::Isize) => K::Isize,
        Ty::Int(IntTy::U8) => K::U8,
        Ty::Int(IntTy::U16) => K::U16,
        Ty::Int(IntTy::U32) => K::U32,
        Ty::Int(IntTy::U64) => K::U64,
        Ty::Int(IntTy::Usize) => K::Usize,
        Ty::Float(FloatTy::F32) => K::F32,
        Ty::Float(FloatTy::F64) => K::F64,
        Ty::Bool => K::Bool,
        Ty::Char => K::Char,
        _ => return None,
    })
}

/// The `fmt` method of the type's `impl fmt::Display` (or `impl
/// fmt::Debug`), if it has one.
pub fn fmt_method(impls: &[TraitImpl], trait_: Option<DefId>, ty: &Ty) -> Option<DefId> {
    let trait_ = trait_?;
    // A primitive's (a 128-bit integer's, written in the library), or
    // `Box`'s (`impl<T: Debug> Debug for Box<T>`).
    let Ty::Adt(d, _) = ty else {
        return impls
            .iter()
            .filter(|i| {
                i.trait_ == trait_
                    && (i.self_ty == *ty
                        || matches!((&i.self_ty, ty), (Ty::Box(p), Ty::Box(_)) if matches!(**p, Ty::Param(_))))
            })
            .find_map(|i| i.methods.iter().find(|(n, _)| n == "fmt").map(|(_, m)| *m));
    };
    impls
        .iter()
        .filter(|i| i.trait_ == trait_ && matches!(&i.self_ty, Ty::Adt(o, _) if o == d))
        .find_map(|i| i.methods.iter().find(|(n, _)| n == "fmt").map(|(_, m)| *m))
}

/// Whether `def` is one of the prelude's glam types (`Vec2`, `Vec3`,
/// `Vec4`, `Quat`), which print like glam's: `[1, 2, 3]` with `{}`,
/// `Vec3(1.0, 2.0, 3.0)` with `{:?}`.
pub fn is_glam(res: &Resolution, def: DefId) -> bool {
    [
        LangItem::Vec2,
        LangItem::Vec3,
        LangItem::Vec4,
        LangItem::Quat,
    ]
    .iter()
    .any(|l| res.lang(*l) == Some(def))
}
