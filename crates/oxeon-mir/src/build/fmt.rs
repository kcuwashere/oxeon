//! Formatting and logging: `format!`, `info!`, `panic!` and the values they print.

use super::*;

impl Builder<'_> {
    /// `vec![a, b]` (a `Vec` with room for them, and a `push` of each) and
    /// `vec![x; n]` (`x` is `Copy`, which the type checker checks: `n`
    /// pushes of it).
    /// A logging macro: asks the host to fill in the format string. Each
    /// argument is evaluated once; structs and tuples are taken apart into
    /// the numbers in them, with their names and punctuation as text.
    pub(super) fn log_macro(
        &mut self,
        level: format::Level,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        newline: bool,
    ) -> Result<Operand> {
        let mut out = LogArgs::default();
        self.format_pieces(pieces, args, &mut out)?;
        if newline {
            out.text("\n");
        }
        let site = format::Site {
            level,
            pieces: out.pieces,
            span: None,
        };
        let kinds = out.kinds;
        self.host_call(HostFn::Log { site, kinds }, out.operands, Ty::Unit);
        Ok(Operand::unit())
    }

    /// Stops the program with the message in `out`: the host is told,
    /// then the call traps. What follows is unreachable.
    pub(super) fn panic(&mut self, out: LogArgs, span: oxeon_diagnostics::Span) {
        let site = format::Site {
            level: format::Level::Panic,
            pieces: out.pieces,
            // In a `#[track_caller]` function: where it was called.
            span: Some(self.caller.unwrap_or(span)),
        };
        let kinds = out.kinds;
        self.host_call(HostFn::Log { site, kinds }, out.operands, Ty::Unit);
        self.terminate(Terminator::Unreachable);
        self.unreachable_continuation();
    }

    /// A format string's pieces and arguments, added to `out`.
    pub(super) fn format_pieces(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        out: &mut LogArgs,
    ) -> Result<()> {
        let mut places = Vec::new();
        for e in args {
            places.push((self.place_or_temp(e)?, self.ty(e)?));
        }
        // For the borrow checker, the arguments are only borrowed (as Rust's
        // formatting does); how they print doesn't matter.
        if self.checking {
            for (place, ty) in places {
                let t = self.temp(Ty::Ref(false, Box::new(ty)));
                self.assign(Place::local(t), Rvalue::Ref(false, place));
            }
            return Ok(());
        }
        for piece in pieces {
            match piece {
                ast::FormatPiece::Text(t) => out.text(t),
                ast::FormatPiece::Arg { index, spec, .. } => {
                    let (place, ty) = places
                        .get(*index)
                        .ok_or("logs an argument it wasn't given")?;
                    // `{:1$}`, `{:.*}`: the width and precision, first.
                    let from_args: Vec<usize> = [spec.width_arg, spec.precision_arg]
                        .into_iter()
                        .flatten()
                        .collect();
                    for i in &from_args {
                        let (p, _) = places.get(*i).ok_or("logs an argument it wasn't given")?;
                        out.operands.push(Operand::Copy(p.clone()));
                        out.kinds.push(format::ArgKind::Usize);
                    }
                    let before = out.pieces.len();
                    self.log_value(place.clone(), ty, spec, 0, out)?;
                    // (They apply to a value printed as one piece: a number,
                    // text, a `char`, a `bool`.)
                    if !from_args.is_empty()
                        && (out.pieces.len() != before + 1
                            || !matches!(out.pieces.last(), Some(format::Piece::Arg(_))))
                    {
                        return Err(format!(
                            "formats a `{}` with a width or precision from an argument, which works for numbers, text, `char` and `bool` only yet",
                            ty.display(self.res)
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds `place` (of type `ty`) to a log message. `indent` is how deep
    /// in a pretty-printed (`{:#?}`) value it is.
    pub(super) fn log_value(
        &mut self,
        place: Place,
        ty: &Ty,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        // `impl fmt::Display` (or `fmt::Debug`): the text its `fmt` writes.
        if let Ty::Adt(..) = ty
            && let Some(text) = self.fmt_text(&place, ty, spec.kind == format::Kind::Debug, spec)?
        {
            let Operand::Copy(text) = text else {
                unreachable!("temps are places")
            };
            let string_ty = self.locals[text.local.index()].ty.clone();
            return self.log_value(text, &string_ty, &format::Spec::default(), indent, out);
        }
        if let Some(kind) = oxeon_types::arg_kind(ty) {
            out.pieces.push(format::Piece::Arg(*spec));
            out.operands.push(Operand::Copy(place));
            out.kinds.push(kind);
            return Ok(());
        }
        if oxeon_types::is_entity(ty, self.res) {
            // Its bits; the host prints it as Bevy does.
            out.pieces.push(format::Piece::Arg(*spec));
            out.operands.push(Operand::Copy(Self::field_place(
                &place,
                "bits",
                Ty::Int(IntTy::U64),
            )));
            out.kinds.push(format::ArgKind::Entity);
            return Ok(());
        }
        // Text: its address and length, which the runtime turns into the
        // text itself.
        let text = match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Str) => Some(place.clone()),
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::String) => {
                let string_ty = ty.clone();
                let r = self.rvalue_temp(
                    Ty::Ref(false, Box::new(string_ty)),
                    Rvalue::Ref(false, place.clone()),
                );
                let s = self.as_str(r)?;
                let t = self.temp(Ty::Ref(false, Box::new(Ty::Str)));
                self.assign(Place::local(t), Rvalue::Use(s));
                Some(Place::local(t))
            }
            _ => None,
        };
        if let Some(s) = text {
            let u64_ty = Ty::Int(IntTy::U64);
            let field =
                |name: &str| Operand::Copy(Self::field_place(&s, name, Ty::Int(IntTy::Usize)));
            let ptr = self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(field("ptr"), u64_ty.clone()));
            let len = self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(field("len"), u64_ty.clone()));
            let high = self.rvalue_temp(
                u64_ty.clone(),
                Rvalue::Binary(BinaryOp::Shl, len, Self::int_const(u64_ty.clone(), 32)),
            );
            let bits = self.rvalue_temp(u64_ty, Rvalue::Binary(BinaryOp::BitOr, ptr, high));
            out.pieces.push(format::Piece::Arg(*spec));
            out.operands.push(bits);
            out.kinds.push(format::ArgKind::Str);
            return Ok(());
        }
        let (name, fields, named) = match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Slice(_)) => {
                let Ty::Slice(elem) = &**inner else {
                    unreachable!()
                };
                let elem = (**elem).clone();
                return self.log_vec(place, &elem, spec, indent, out);
            }
            // `&dyn Error` or `Box<dyn Error>`: the text its method table's
            // `__display` (or `__debug`) gives.
            Ty::Ref(_, inner) | Ty::Box(inner) if matches!(**inner, Ty::Dyn(_)) => {
                let Ty::Dyn(trait_def) = **inner else {
                    unreachable!()
                };
                let name = oxeon_types::dyn_text_method(spec.kind);
                let method = self
                    .traits
                    .get(&trait_def)
                    .and_then(|ms| ms.iter().position(|m| self.res.def(*m).name == name))
                    .ok_or("logs a `dyn` value whose trait has no text for it")?;
                let receiver = self.temp(Ty::Ref(false, inner.clone()));
                self.assign(Place::local(receiver), Rvalue::Use(Operand::Copy(place)));
                let string_def = self
                    .res
                    .lang(LangItem::String)
                    .ok_or("uses `String`, which is missing")?;
                let string_ty = Ty::Adt(string_def, Vec::new());
                let text = self.temp(string_ty.clone());
                let target = self.new_block();
                self.terminate(Terminator::CallDyn {
                    trait_def,
                    method,
                    args: vec![Operand::Copy(Place::local(receiver))],
                    dest: Place::local(text),
                    target,
                });
                self.current = target;
                let spec = format::Spec {
                    kind: format::Kind::Display,
                    ..*spec
                };
                return self.log_value(Place::local(text), &string_ty, &spec, indent, out);
            }
            Ty::Ref(_, inner) | Ty::Box(inner) => {
                let mut p = place;
                p.projection.push(Projection::Deref);
                return self.log_value(p, inner, spec, indent, out);
            }
            Ty::Unit => {
                out.text("()");
                return Ok(());
            }
            Ty::Tuple(ts) => {
                let fields = ts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i.to_string(), t.clone()));
                (String::new(), fields.collect::<Vec<_>>(), false)
            }
            // `[1, 2, 3]`, as Rust's `Debug` writes arrays.
            Ty::Array(elem, n) => {
                let n = Self::array_len(*n)?;
                if n > 256 {
                    return Err("logs an array of more than 256 elements".to_owned());
                }
                let spec = format::Spec {
                    kind: format::Kind::Debug,
                    ..*spec
                };
                let inner = "    ".repeat(indent + 1);
                out.text("[");
                for i in 0..n {
                    if spec.alternate {
                        out.text(&format!("\n{inner}"));
                    } else if i > 0 {
                        out.text(", ");
                    }
                    let p = Self::field_place(&place, &i.to_string(), (**elem).clone());
                    self.log_value(p, elem, &spec, indent + 1, out)?;
                    if spec.alternate {
                        out.text(",");
                    }
                }
                if spec.alternate && n > 0 {
                    out.text(&format!("\n{}", "    ".repeat(indent)));
                }
                out.text("]");
                return Ok(());
            }
            Ty::Adt(d, targs) if Some(*d) == self.res.lang(LangItem::Vec) && targs.len() == 1 => {
                return self.log_vec(place, &targs[0], spec, indent, out);
            }
            Ty::Adt(d, targs) if self.adts.enums.contains_key(d) => {
                return self.log_enum(place, *d, targs, spec, indent, out);
            }
            Ty::Adt(d, targs) => {
                let fields = self
                    .adts
                    .fields_in(*d, targs)
                    .ok_or("logs a value it can't take apart")?;
                if oxeon_types::is_glam(self.res, *d) && spec.kind == format::Kind::Display {
                    // glam's `Display`: `[1, 2, 3]`.
                    out.text("[");
                    for (i, (field, t)) in fields.iter().enumerate() {
                        if i > 0 {
                            out.text(", ");
                        }
                        let p = Self::field_place(&place, field, t.clone());
                        self.log_value(p, t, spec, indent, out)?;
                    }
                    out.text("]");
                    return Ok(());
                }
                let named = fields
                    .first()
                    .is_some_and(|(n, _)| n.parse::<usize>().is_err())
                    && !oxeon_types::is_glam(self.res, *d);
                (self.res.def(*d).name.clone(), fields, named)
            }
            _ => {
                return Err(format!(
                    "logs a value of type `{}`, which it can't print",
                    ty.display(self.res)
                ));
            }
        };
        self.log_fields(place, &name, &fields, named, spec, indent, out)
    }

    /// An enum, with `{:?}`: its variant's name and fields. What follows
    /// depends on the variant, so the arguments so far are sent first, then
    /// the variant's index, then (in a branch for each variant) its fields.
    pub(super) fn log_enum(
        &mut self,
        place: Place,
        enum_def: DefId,
        targs: &[Ty],
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        self.send_log_args(out);
        let u32_ty = Ty::Int(IntTy::U32);
        let d = self.rvalue_temp(u32_ty.clone(), Rvalue::Discriminant(place.clone()));
        self.host_call(
            HostFn::LogArg(format::ArgKind::U32),
            vec![d.clone()],
            Ty::Unit,
        );
        let variants: Vec<DefId> = self.adts.enums[&enum_def].iter().map(|(v, _)| *v).collect();
        let join = self.new_block();
        let blocks: Vec<BasicBlock> = variants.iter().map(|_| self.new_block()).collect();
        self.terminate(Terminator::SwitchInt {
            discr: d,
            targets: blocks
                .iter()
                .enumerate()
                .map(|(i, bb)| (i as u128, *bb))
                .collect(),
            otherwise: join,
        });
        let mut choices = Vec::new();
        for (v, bb) in variants.into_iter().zip(blocks) {
            self.current = bb;
            let fields = self.adts.fields_in(v, targs).unwrap_or_default();
            let named = fields
                .first()
                .is_some_and(|(n, _)| n.parse::<usize>().is_err());
            let mut variant = place.clone();
            variant.projection.push(Projection::Downcast(v));
            let mut branch = LogArgs::default();
            let name = self.res.def(v).name.clone();
            self.log_fields(variant, &name, &fields, named, spec, indent, &mut branch)?;
            self.send_log_args(&mut branch);
            choices.push(branch.pieces);
            self.goto(join);
        }
        self.current = join;
        out.pieces.push(format::Piece::Choice(choices));
        Ok(())
    }

    /// A `Vec`, with `{:?}`: `[1, 2, 3]`. The arguments so far are sent
    /// first, then the length, then each element's, in a loop.
    pub(super) fn log_vec(
        &mut self,
        place: Place,
        elem: &Ty,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        self.send_log_args(out);
        let usize_ty = Ty::Int(IntTy::Usize);
        let len = Operand::Copy(Self::field_place(&place, "len", usize_ty.clone()));
        let n = self.temp(usize_ty.clone());
        self.assign(Place::local(n), Rvalue::Use(len));
        self.host_call(
            HostFn::LogArg(format::ArgKind::Usize),
            vec![Operand::Copy(Place::local(n))],
            Ty::Unit,
        );
        let ptr = Operand::Copy(Self::field_place(&place, "ptr", usize_ty.clone()));
        let i = self.temp(usize_ty.clone());
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(
                BinaryOp::Lt,
                Operand::Copy(Place::local(i)),
                Operand::Copy(Place::local(n)),
            ),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body,
        });
        self.current = body;
        let r_ty = Ty::Ref(false, Box::new(elem.clone()));
        let element = self.intrinsic_call(
            Intrinsic::ElementRef(elem.clone()),
            vec![ptr, Operand::Copy(Place::local(i))],
            r_ty.clone(),
        );
        let r = self.temp(r_ty);
        self.assign(Place::local(r), Rvalue::Use(element));
        let mut e = Place::local(r);
        e.projection.push(Projection::Deref);
        let spec = format::Spec {
            kind: format::Kind::Debug,
            ..*spec
        };
        let mut item = LogArgs::default();
        self.log_value(e, elem, &spec, indent + 1, &mut item)?;
        self.send_log_args(&mut item);
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty, 1),
            ),
        );
        self.goto(header);
        self.current = exit;
        let (before, after, between, end) = if spec.alternate {
            (
                format!("\n{}", "    ".repeat(indent + 1)),
                ",".to_owned(),
                String::new(),
                format!("\n{}", "    ".repeat(indent)),
            )
        } else {
            (String::new(), String::new(), ", ".to_owned(), String::new())
        };
        out.text("[");
        out.pieces.push(format::Piece::Each {
            item: item.pieces,
            before,
            after,
            between,
            end,
        });
        out.text("]");
        Ok(())
    }

    /// Sends the arguments collected so far to the host, in order.
    pub(super) fn send_log_args(&mut self, out: &mut LogArgs) {
        let operands = std::mem::take(&mut out.operands);
        let kinds = std::mem::take(&mut out.kinds);
        for (op, kind) in operands.into_iter().zip(kinds) {
            self.host_call(HostFn::LogArg(kind), vec![op], Ty::Unit);
        }
    }

    /// A struct, variant or tuple, as `#[derive(Debug)]` writes it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn log_fields(
        &mut self,
        place: Place,
        name: &str,
        fields: &[(String, Ty)],
        named: bool,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        // `Debug`, as `#[derive(Debug)]` writes it.
        let spec = format::Spec {
            kind: format::Kind::Debug,
            ..*spec
        };
        let pretty = spec.alternate;
        let inner = "    ".repeat(indent + 1);
        let (open, close) = if named { (" {", "}") } else { ("(", ")") };
        if fields.is_empty() {
            out.text(if name.is_empty() { "()" } else { name });
            return Ok(());
        }
        out.text(name);
        out.text(open);
        for (i, (field, t)) in fields.iter().enumerate() {
            match (pretty, i) {
                (true, _) => out.text(&format!("\n{inner}")),
                (false, 0) if named => out.text(" "),
                (false, 0) => {}
                (false, _) => out.text(", "),
            }
            if named {
                out.text(&format!("{field}: "));
            }
            let p = Self::field_place(&place, field, t.clone());
            self.log_value(p, t, &spec, indent + 1, out)?;
            if pretty {
                out.text(",");
            }
        }
        if pretty {
            out.text(&format!("\n{}", "    ".repeat(indent)));
        } else if named {
            out.text(" ");
        } else if fields.len() == 1 && name.is_empty() {
            // A one-element tuple: `(1,)`.
            out.text(",");
        }
        out.text(close);
        Ok(())
    }

    /// The text `format!(..)` with these pieces and arguments makes, as a
    /// `String` (in a temporary).
    pub(super) fn format_string(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
    ) -> Result<Operand> {
        let mut out = LogArgs::default();
        self.format_pieces(pieces, args, &mut out)?;
        let site = format::Site {
            level: format::Level::Format,
            pieces: out.pieces,
            span: None,
        };
        let kinds = out.kinds;
        let bits = self.host_call(
            HostFn::Log { site, kinds },
            out.operands,
            Ty::Int(IntTy::U64),
        );
        self.string_from_host(bits)
    }

    /// The `String` of text the host put on the heap (`ptr | len << 32`).
    pub(super) fn string_from_host(&mut self, bits: Operand) -> Result<Operand> {
        let string_def = self
            .res
            .lang(LangItem::String)
            .ok_or("uses `String`, which is missing")?;
        let ty = Ty::Adt(string_def, Vec::new());
        let from = self.method_of(string_def, "from_host_text")?;
        let s = self.call_with(from, Vec::new(), vec![bits], ty.clone());
        Ok(self.rvalue_temp(ty, Rvalue::Use(s)))
    }

    /// The text the type's `impl fmt::Display` (or `fmt::Debug`) writes for
    /// the value in `place`, as a `String`; `None` without such an impl.
    pub(super) fn fmt_text(
        &mut self,
        place: &Place,
        ty: &Ty,
        debug: bool,
        spec: &format::Spec,
    ) -> Result<Option<Operand>> {
        let trait_ = self.res.lang(if debug {
            LangItem::Debug
        } else {
            LangItem::Display
        });
        let Some(fmt) = oxeon_types::fmt_method(&self.types.trait_impls, trait_, ty) else {
            return Ok(None);
        };
        let imp = self
            .types
            .trait_impls
            .iter()
            .find(|i| i.methods.iter().any(|(_, m)| *m == fmt))
            .expect("the impl of its method");
        let type_args = Self::impl_type_args(imp, ty);
        let formatter = self.lang(LangItem::Formatter, "fmt::Formatter")?;
        let f_ty = Ty::Adt(formatter, Vec::new());
        // The placeholder's spec, for `f.width()`, `f.pad(..)` and the like.
        let with_spec = self.method_of(formatter, "with_spec")?;
        let usize_ty = Ty::Int(IntTy::Usize);
        // `usize::MAX` (on wasm32), the library's "none".
        let none = u32::MAX as u128;
        let align = match spec.align {
            None => 0,
            Some(format::Align::Left) => 1,
            Some(format::Align::Center) => 2,
            Some(format::Align::Right) => 3,
        };
        let spec_args = vec![
            Self::int_const(usize_ty.clone(), spec.width.map_or(none, |w| w as u128)),
            Self::int_const(usize_ty, spec.precision.map_or(none, |p| p as u128)),
            Self::int_const(Ty::Char, spec.fill as u128),
            Self::int_const(Ty::Int(IntTy::U8), align),
            Self::int_const(Ty::Bool, u128::from(spec.alternate)),
            Self::int_const(Ty::Bool, u128::from(spec.plus)),
        ];
        let f = self.call_with(with_spec, Vec::new(), spec_args, f_ty.clone());
        let f = self.temp_of(f_ty.clone(), f);
        let f_ref = self.rvalue_temp(
            Ty::Ref(true, Box::new(f_ty.clone())),
            Rvalue::Ref(true, Place::local(f)),
        );
        let v_ref = self.rvalue_temp(
            Ty::Ref(false, Box::new(ty.clone())),
            Rvalue::Ref(false, place.clone()),
        );
        let result_ty = self
            .types
            .fn_returns
            .get(&fmt)
            .cloned()
            .unwrap_or(Ty::Unknown);
        // Its own `write!`s are messages of their own: what the message being
        // formatted has sent so far waits meanwhile.
        self.host_call(HostFn::LogSave, Vec::new(), Ty::Unit);
        self.call_with(fmt, type_args, vec![v_ref, f_ref], result_ty);
        self.host_call(HostFn::LogRestore, Vec::new(), Ty::Unit);
        let into_text = self.method_of(formatter, "into_text")?;
        let string_def = self
            .res
            .lang(LangItem::String)
            .ok_or("uses `String`, which is missing")?;
        let string_ty = Ty::Adt(string_def, Vec::new());
        let text = self.call_with(
            into_text,
            Vec::new(),
            vec![Operand::Copy(Place::local(f))],
            string_ty.clone(),
        );
        Ok(Some(self.rvalue_temp(string_ty, Rvalue::Use(text))))
    }
}

/// A log message being built: its pieces, and the scalars that fill them.
#[derive(Default)]
pub(super) struct LogArgs {
    pub(super) pieces: Vec<format::Piece>,
    pub(super) operands: Vec<Operand>,
    pub(super) kinds: Vec<format::ArgKind>,
}

impl LogArgs {
    pub(super) fn text(&mut self, t: &str) {
        if t.is_empty() {
            return;
        }
        match self.pieces.last_mut() {
            Some(format::Piece::Text(last)) => last.push_str(t),
            _ => self.pieces.push(format::Piece::Text(t.to_owned())),
        }
    }
}
