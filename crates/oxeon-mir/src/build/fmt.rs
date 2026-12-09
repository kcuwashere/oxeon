//! Formatting and logging: `format!`, `info!`, `panic!` and the values they print.

use super::*;

/// Where text made by `format!` or `print!` goes.
#[derive(Clone, Copy)]
enum Text {
    /// Into this `String` local.
    Into(Local),
    /// Printed, at this level.
    Print(format::Level),
}

/// How the host takes a value in a message (see `Builder::host_fit`).
#[derive(Clone, Copy, Default)]
struct Fit {
    args: usize,
    text: bool,
    choice: bool,
}

impl Fit {
    fn plus(self, args: usize) -> Fit {
        Fit {
            args: self.args + args,
            ..self
        }
    }
    fn and(self, other: Fit) -> Fit {
        Fit {
            args: self.args + other.args,
            text: self.text || other.text,
            choice: self.choice || other.choice,
        }
    }
}

/// The most arguments one run the host formats for text made in the module
/// has (fewer than the runtime's limit for a message).
const MODULE_RUN_ARGS: usize = 1024;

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
        if matches!(level, format::Level::Print | format::Level::EPrint) {
            return self.print_macro(level, pieces, args, newline);
        }
        let mut out = LogArgs::default();
        self.format_pieces(pieces, args, &mut out)?;
        if newline {
            out.text("\n");
        }
        self.host_log(level, None, out, Ty::Unit);
        Ok(Operand::unit())
    }

    /// Stops the program with the message in `out`: the host is told,
    /// then the call traps. What follows is unreachable.
    pub(super) fn panic(&mut self, out: LogArgs, span: oxeon_diagnostics::Span) {
        // In a `#[track_caller]` function: where it was called.
        let at = Some(self.caller.unwrap_or(span));
        // The frame is there too, in a backtrace (`v[3]` at `[`).
        let saved = std::mem::replace(&mut self.span, span);
        self.host_log(format::Level::Panic, at, out, Ty::Unit);
        self.terminate(Terminator::Unreachable);
        self.span = saved;
        self.unreachable_continuation();
    }

    /// A format string's pieces and arguments, added to `out`.
    pub(super) fn format_pieces(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        out: &mut LogArgs,
    ) -> Result<()> {
        let places = self.format_args(args)?;
        self.format_with(pieces, &places, out)
    }

    /// The arguments of a format string, each evaluated once, as places.
    /// For the borrow checker, each is borrowed, as Rust's formatting does
    /// (how it prints doesn't matter), at the argument itself: a moved
    /// value's error points at it, not at the whole macro.
    fn format_args(&mut self, args: &[ast::Expr]) -> Result<Vec<(Place, Ty)>> {
        let mut places = Vec::new();
        let mut borrows = Vec::new();
        for e in args {
            let saved = std::mem::replace(&mut self.span, e.span);
            let place = self.place_or_temp(e);
            let ty = self.ty(e);
            if let (true, Ok(place), Ok(ty)) = (self.checking, &place, &ty) {
                let r = Ty::Ref(false, Box::new(ty.clone()));
                let t = self.temp(r.clone());
                self.assign(Place::local(t), Rvalue::Ref(false, place.clone()));
                // A reference (or anything `Copy`) holds its loans itself:
                // its value is used, not the borrow of it.
                borrows.push(match crate::borrowck::is_copy(self.res, self.types, ty) {
                    true => (place.clone(), ty.clone()),
                    false => (Place::local(t), r),
                });
            }
            self.span = saved;
            places.push((place?, ty?));
        }
        // The borrows last until the text is made, after the last argument,
        // as Rust's `format_args!` holds them: `println!("{:?} {:?}",
        // v.first(), v.pop())` borrows `v` while it's borrowed (E0502).
        if borrows.len() > 1 {
            let fields = borrows
                .iter()
                .enumerate()
                .map(|(i, (p, _))| (i.to_string(), Operand::Copy(p.clone())))
                .collect();
            let tuple = Ty::Tuple(borrows.into_iter().map(|(_, r)| r).collect());
            self.rvalue_temp(tuple, Rvalue::Aggregate(AggregateKind::Tuple, fields));
        }
        Ok(places)
    }

    /// [`Self::format_pieces`] with the arguments evaluated.
    fn format_with(
        &mut self,
        pieces: &[ast::FormatPiece],
        places: &[(Place, Ty)],
        out: &mut LogArgs,
    ) -> Result<()> {
        // (For the borrow checker, `format_args` borrowed them.)
        if self.checking {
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
        let derived = matches!(ty, Ty::Adt(d, _)
            if (self.adts.enums.contains_key(d) || self.adts.structs.contains_key(d))
                && Some(*d) != self.res.lang(LangItem::Vec)
                && Some(*d) != self.res.lang(LangItem::String));
        if !derived || spec.kind != format::Kind::Debug {
            return self.log_value_here(place, ty, spec, indent, out);
        }
        // Inside itself: its text, from a call.
        if self.debug_stack.contains(ty) {
            return self.log_through_call(place, ty, spec, indent, out);
        }
        self.debug_stack.push(ty.clone());
        let result = self.log_value_here(place, ty, spec, indent, out);
        self.debug_stack.pop();
        result
    }

    /// `place` (of type `ty`) printed with `{:?}` by its `Debug::__debug`
    /// (`__debug_pretty` for `{:#?}`, its lines indented `indent` deep).
    fn log_through_call(
        &mut self,
        place: Place,
        ty: &Ty,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        let debug = self.lang(LangItem::Debug, "fmt::Debug")?;
        let name = if spec.alternate {
            "__debug_pretty"
        } else {
            "__debug"
        };
        let m = self.method_of(debug, name)?;
        let string = self.lang(LangItem::String, "String")?;
        let string_ty = Ty::Adt(string, Vec::new());
        let r = self.rvalue_temp(
            Ty::Ref(false, Box::new(ty.clone())),
            Rvalue::Ref(false, place),
        );
        let mut text = self.call_with(m, vec![ty.clone()], vec![r], string_ty.clone());
        if spec.alternate && indent > 0 {
            let indented = self.method_of(string, "__indented")?;
            let t = self.temp_of(string_ty.clone(), text);
            let r = self.rvalue_temp(
                Ty::Ref(false, Box::new(string_ty.clone())),
                Rvalue::Ref(false, Place::local(t)),
            );
            let n = Self::int_const(Ty::Int(IntTy::Usize), indent as u128);
            text = self.call_with(indented, Vec::new(), vec![r, n], string_ty.clone());
        }
        let t = self.temp_of(string_ty.clone(), text);
        self.log_value_here(
            Place::local(t),
            &string_ty,
            &format::Spec::default(),
            indent,
            out,
        )
    }

    fn log_value_here(
        &mut self,
        place: Place,
        ty: &Ty,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
    ) -> Result<()> {
        // `Rc`, `Arc`, `Ref`, a lock's guard: what it points to, with the
        // placeholder as it is (`{:>8}`, `{:.2}`, `{:#?}`), as Rust's impls
        // pass their formatter on.
        if let Some(inner) = self.fmt_through(ty) {
            let behind = self.deref_through(place, &[ty.clone(), inner.clone()], false)?;
            return self.log_value(behind, &inner, spec, indent, out);
        }
        // `impl fmt::Display` (or `fmt::Debug`): the text its `fmt` writes.
        // A box of a struct or enum prints through `Box`'s, a call, so a
        // type that holds itself is printed call by call.
        let boxed = matches!(ty, Ty::Box(inner) if matches!(**inner, Ty::Adt(..)));
        if (boxed || matches!(ty, Ty::Adt(..) | Ty::Int(IntTy::I128 | IntTy::U128)))
            && let Some(text) = self.fmt_text(&place, ty, spec.kind == format::Kind::Debug, spec)?
        {
            let Operand::Copy(mut text) = text else {
                unreachable!("temps are places")
            };
            let string_ty = self.locals[text.local.index()].ty.clone();
            // Inside a value printed with `{:#?}`: its lines indented.
            if spec.alternate && indent > 0 {
                let string = self.lang(LangItem::String, "String")?;
                let m = self.method_of(string, "__indented")?;
                let r = self.rvalue_temp(
                    Ty::Ref(false, Box::new(string_ty.clone())),
                    Rvalue::Ref(false, text),
                );
                let n = Self::int_const(Ty::Int(IntTy::Usize), indent as u128);
                let indented = self.call_with(m, Vec::new(), vec![r, n], string_ty.clone());
                let Operand::Copy(p) = indented else {
                    unreachable!("calls give temps")
                };
                text = p;
            }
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
            // As a `&str`; sent to the host as `address | length << 32`
            // (see `host_operands`).
            out.pieces.push(format::Piece::Arg(*spec));
            out.operands.push(Operand::Copy(s));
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
            // A `dyn Display` itself (what an `Rc<dyn Display>` points to):
            // through a reference to it.
            Ty::Dyn(..) => {
                let ref_ty = Ty::Ref(false, Box::new(ty.clone()));
                let r = self.rvalue_temp(ref_ty.clone(), Rvalue::Ref(false, place));
                let Operand::Copy(r) = r else {
                    unreachable!("temps are places")
                };
                return self.log_value(r, &ref_ty, spec, indent, out);
            }
            // `&dyn Error` or `Box<dyn Error>`: the text its method table's
            // `__display` (or `__debug`) gives.
            Ty::Ref(_, inner) | Ty::Box(inner) if matches!(**inner, Ty::Dyn(..)) => {
                let Ty::Dyn(trait_def, _, _) = **inner else {
                    unreachable!()
                };
                // `dyn Any` (a panic's payload) shows as Rust's does.
                let def = self.res.def(trait_def);
                let in_any = def.parent.is_some_and(|m| self.res.def(m).name == "any");
                if def.name == "Any" && in_any {
                    out.pieces
                        .push(format::Piece::Text("Any { .. }".to_owned()));
                    return Ok(());
                }
                let name = oxeon_types::dyn_text_method(spec.kind);
                let method = self
                    .traits
                    .get(&trait_def)
                    .and_then(|ms| ms.iter().position(|m| self.res.def(*m).name == name))
                    .ok_or("logs a `dyn` value whose trait has no text for it")?;
                let receiver = self.temp(Ty::Ref(false, inner.clone()));
                // A box is borrowed (`&*b`), not moved.
                let rv = if matches!(ty, Ty::Box(_)) {
                    let mut p = place;
                    p.projection.push(Projection::Deref);
                    Rvalue::Ref(false, p)
                } else {
                    Rvalue::Use(Operand::Copy(place))
                };
                self.assign(Place::local(receiver), rv);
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
                // A long one as the slice it is, in a loop.
                if n > Self::UNROLLED_ARRAY {
                    let slice = self.array_as_slice(place, elem, n);
                    let slice_ty = Ty::Ref(false, Box::new(Ty::Slice(elem.clone())));
                    return self.log_value(slice, &slice_ty, spec, indent, out);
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
        self.flush_log_args(out)?;
        let u32_ty = Ty::Int(IntTy::U32);
        let d = self.rvalue_temp(u32_ty.clone(), Rvalue::Discriminant(place.clone()));
        if out.module.is_none() {
            self.host_call(
                HostFn::LogArg(format::ArgKind::U32),
                vec![d.clone()],
                Ty::Unit,
            );
        }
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
            let mut branch = LogArgs {
                module: out.module,
                ..LogArgs::default()
            };
            let name = self.res.def(v).name.clone();
            self.log_fields(variant, &name, &fields, named, spec, indent, &mut branch)?;
            self.flush_log_args(&mut branch)?;
            choices.push(branch.pieces);
            self.goto(join);
        }
        self.current = join;
        if out.module.is_none() {
            out.pieces.push(format::Piece::Choice(choices));
        }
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
        if let Some(string) = out.module {
            return self.log_vec_in_module(place, elem, spec, indent, out, string);
        }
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
        let operands = self.host_operands(operands, &kinds);
        for (op, kind) in operands.into_iter().zip(kinds) {
            self.host_call(HostFn::LogArg(kind), vec![op], Ty::Unit);
        }
    }

    /// What `out` holds so far, made: sent to the host (for a message it
    /// formats), or added to the module's `String` (text made in the
    /// module). There, runs of text and numbers are formatted by the host
    /// (up to [`MODULE_RUN_ARGS`] arguments at a time) and text arguments
    /// are added by the library, so no text goes through the host.
    pub(super) fn flush_log_args(&mut self, out: &mut LogArgs) -> Result<()> {
        let Some(string) = out.module else {
            self.send_log_args(out);
            return Ok(());
        };
        let pieces = std::mem::take(&mut out.pieces);
        let mut args = std::mem::take(&mut out.operands)
            .into_iter()
            .zip(std::mem::take(&mut out.kinds));
        let mut run = LogArgs::default();
        for piece in pieces {
            match piece {
                format::Piece::Text(t) => run.text(&t),
                format::Piece::Arg(spec) => {
                    let n = 1
                        + usize::from(spec.width_arg.is_some())
                        + usize::from(spec.precision_arg.is_some());
                    let taken: Vec<(Operand, format::ArgKind)> = args.by_ref().take(n).collect();
                    if taken.len() != n {
                        return Err("formats an argument it wasn't given".to_owned());
                    }
                    if taken[n - 1].1 != format::ArgKind::Str {
                        run.pieces.push(format::Piece::Arg(spec));
                        for (op, kind) in taken {
                            run.operands.push(op);
                            run.kinds.push(kind);
                        }
                        if run.operands.len() >= MODULE_RUN_ARGS {
                            self.push_run(string, &mut run)?;
                        }
                        continue;
                    }
                    self.push_run(string, &mut run)?;
                    self.set_text(string, None)?;
                    let usize_ty = Ty::Int(IntTy::Usize);
                    let none = Self::int_const(usize_ty.clone(), u32::MAX as u128);
                    let mut from_args = taken.iter().map(|(op, _)| op.clone());
                    let width = match (spec.width_arg, spec.width) {
                        (Some(_), _) => from_args.next().unwrap_or(none.clone()),
                        (None, Some(w)) => Self::int_const(usize_ty.clone(), w as u128),
                        (None, None) => none.clone(),
                    };
                    let precision = match (spec.precision_arg, spec.precision) {
                        (Some(_), _) => from_args.next().unwrap_or(none.clone()),
                        (None, Some(p)) => Self::int_const(usize_ty, p as u128),
                        (None, None) => none,
                    };
                    let text = taken[n - 1].0.clone();
                    let debug = spec.kind == format::Kind::Debug;
                    // (Rust's `Debug` for `str` ignores the width and
                    // precision.)
                    if debug {
                        self.string_call(string, "__push_debug", vec![text])?;
                        continue;
                    }
                    if n == 1 && spec.width.is_none() && spec.precision.is_none() {
                        self.string_call(string, "push_str", vec![text])?;
                        continue;
                    }
                    let align = match spec.align {
                        None => 0,
                        Some(format::Align::Left) => 1,
                        Some(format::Align::Center) => 2,
                        Some(format::Align::Right) => 3,
                    };
                    let args = vec![
                        text,
                        width,
                        precision,
                        Self::int_const(Ty::Char, spec.fill as u128),
                        Self::int_const(Ty::Int(IntTy::U8), align),
                    ];
                    self.string_call(string, "__push_formatted", args)?;
                }
                format::Piece::Choice(_) | format::Piece::Each { .. } => {
                    return Err(
                        "formats a list or an enum in the host's way in the module".to_owned()
                    );
                }
            }
        }
        self.push_run(string, &mut run)?;
        // What comes next may be in a branch: the `String` is made here.
        self.set_text(string, None).map(drop)
    }

    /// Makes the `String` in `string`, if nothing has yet: from the host's
    /// text in `bits` (taken over as it is), or empty. Whether it did.
    fn set_text(&mut self, string: Local, bits: Option<Operand>) -> Result<bool> {
        if self.unset_text != Some(string) {
            return Ok(false);
        }
        self.unset_text = None;
        let string_def = self.lang(LangItem::String, "String")?;
        let string_ty = Ty::Adt(string_def, Vec::new());
        let value = match bits {
            Some(bits) => {
                let from = self.method_of(string_def, "from_host_text")?;
                self.call_with(from, Vec::new(), vec![bits], string_ty)
            }
            None => {
                let new = self.method_of(string_def, "new")?;
                self.call_with(new, Vec::new(), Vec::new(), string_ty)
            }
        };
        self.assign(Place::local(string), Rvalue::Use(value));
        Ok(true)
    }

    /// Adds a run of text and numbers to the `String` in `string`: the text
    /// itself, or what the host formats.
    fn push_run(&mut self, string: Local, run: &mut LogArgs) -> Result<()> {
        let run = std::mem::take(run);
        match &run.pieces[..] {
            [] => Ok(()),
            [format::Piece::Text(t)] => {
                self.set_text(string, None)?;
                let lit =
                    self.rvalue_temp(Ty::Ref(false, Box::new(Ty::Str)), Rvalue::StrLit(t.clone()));
                self.string_call(string, "push_str", vec![lit])
            }
            _ => {
                let bits = self.host_log(format::Level::Format, None, run, Ty::Int(IntTy::U64));
                if self.set_text(string, Some(bits.clone()))? {
                    return Ok(());
                }
                self.string_call(string, "__push_host_text", vec![bits])
            }
        }
    }

    /// Calls the `String` method `name` on `&mut string`, with `args`.
    fn string_call(&mut self, string: Local, name: &str, mut args: Vec<Operand>) -> Result<()> {
        let string_def = self.lang(LangItem::String, "String")?;
        let string_ty = Ty::Adt(string_def, Vec::new());
        let method = self.method_of(string_def, name)?;
        let r = self.rvalue_temp(
            Ty::Ref(true, Box::new(string_ty)),
            Rvalue::Ref(true, Place::local(string)),
        );
        args.insert(0, r);
        self.call_with(method, Vec::new(), args, Ty::Unit);
        Ok(())
    }

    /// `text`, added to the `String` in `string` if `cond` (a `bool`) is
    /// true.
    fn push_text_if(&mut self, string: Local, cond: Operand, text: &str) -> Result<()> {
        let yes = self.new_block();
        let done = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: cond,
            targets: vec![(0, done)],
            otherwise: yes,
        });
        self.current = yes;
        let mut run = LogArgs::default();
        run.text(text);
        self.push_run(string, &mut run)?;
        self.goto(done);
        self.current = done;
        Ok(())
    }

    /// A `Vec` or slice, with `{:?}`, into the module's `String`: a loop
    /// adding each element.
    fn log_vec_in_module(
        &mut self,
        place: Place,
        elem: &Ty,
        spec: &format::Spec,
        indent: usize,
        out: &mut LogArgs,
        string: Local,
    ) -> Result<()> {
        out.text("[");
        self.flush_log_args(out)?;
        let usize_ty = Ty::Int(IntTy::Usize);
        let len = Operand::Copy(Self::field_place(&place, "len", usize_ty.clone()));
        let n = self.temp(usize_ty.clone());
        self.assign(Place::local(n), Rvalue::Use(len));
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
        let spec = format::Spec {
            kind: format::Kind::Debug,
            ..*spec
        };
        let zero = Self::int_const(usize_ty.clone(), 0);
        if !spec.alternate {
            let not_first = self.rvalue_temp(
                Ty::Bool,
                Rvalue::Binary(BinaryOp::Ne, Operand::Copy(Place::local(i)), zero.clone()),
            );
            self.push_text_if(string, not_first, ", ")?;
        }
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
        let mut item = LogArgs::module(string);
        if spec.alternate {
            item.text(&format!("\n{}", "    ".repeat(indent + 1)));
        }
        self.log_value(e, elem, &spec, indent + 1, &mut item)?;
        if spec.alternate {
            item.text(",");
        }
        self.flush_log_args(&mut item)?;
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
        if spec.alternate {
            let any = self.rvalue_temp(
                Ty::Bool,
                Rvalue::Binary(BinaryOp::Ne, Operand::Copy(Place::local(n)), zero),
            );
            self.push_text_if(string, any, &format!("\n{}", "    ".repeat(indent)))?;
        }
        out.text("]");
        Ok(())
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

    /// Sends the message in `out` (of `level`, at `span` for a panic) to the
    /// host; what the call returns (`ty`).
    pub(super) fn host_log(
        &mut self,
        level: format::Level,
        span: Option<oxeon_diagnostics::Span>,
        out: LogArgs,
        ty: Ty,
    ) -> Operand {
        let operands = self.host_operands(out.operands, &out.kinds);
        let site = format::Site {
            level,
            pieces: out.pieces,
            span,
        };
        let kinds = out.kinds;
        self.host_call(HostFn::Log { site, kinds }, operands, ty)
    }

    /// Arguments as the host takes them: text (a `&str`) as its address
    /// and length (`address | length << 32`), which the runtime turns into
    /// the text itself.
    fn host_operands(&mut self, operands: Vec<Operand>, kinds: &[format::ArgKind]) -> Vec<Operand> {
        operands
            .into_iter()
            .zip(kinds)
            .map(|(op, kind)| {
                if *kind != format::ArgKind::Str {
                    return op;
                }
                let Operand::Copy(s) = op else { return op };
                let u64_ty = Ty::Int(IntTy::U64);
                let field =
                    |name: &str| Operand::Copy(Self::field_place(&s, name, Ty::Int(IntTy::Usize)));
                let ptr =
                    self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(field("ptr"), u64_ty.clone()));
                let len =
                    self.rvalue_temp(u64_ty.clone(), Rvalue::Cast(field("len"), u64_ty.clone()));
                let high = self.rvalue_temp(
                    u64_ty.clone(),
                    Rvalue::Binary(BinaryOp::Shl, len, Self::int_const(u64_ty.clone(), 32)),
                );
                self.rvalue_temp(u64_ty, Rvalue::Binary(BinaryOp::BitOr, ptr, high))
            })
            .collect()
    }

    /// How the host would take a value of type `ty` in a message, if it
    /// can take all of it in one: the most arguments it sends, whether it
    /// has text not inside an enum's variant, and whether it has an enum
    /// (whose variant's arguments are sent apart). `None` for a list (its
    /// elements are sent apart, however many), text inside an enum, or more
    /// than a few levels of nesting.
    /// For the library's pointers and guards, whose `Display` and `Debug`
    /// are those of what they point to (`Rc<T>`, `Arc<T>`, `Ref<T>`,
    /// `RefMut<T>`, `MutexGuard<T>`, `RwLockReadGuard<T>`,
    /// `RwLockWriteGuard<T>`): `T`.
    pub(super) fn fmt_through(&self, ty: &Ty) -> Option<Ty> {
        let Ty::Adt(d, args) = ty else { return None };
        let def = self.res.def(*d);
        let module = self.res.def(def.parent?).name.as_str();
        let through = matches!(
            (module, def.name.as_str()),
            ("rc", "Rc")
                | (
                    "sync",
                    "Arc" | "MutexGuard" | "RwLockReadGuard" | "RwLockWriteGuard"
                )
                | ("cell", "Ref" | "RefMut")
        );
        if !through || args.len() != 1 {
            return None;
        }
        Some(args[0].clone())
    }

    fn host_fit(&self, ty: &Ty, debug: bool, in_enum: bool, depth: usize) -> Option<Fit> {
        // Text: its length, then up to 8 KiB, 8 bytes to an argument.
        const TEXT: Fit = Fit {
            args: 1 + format::MAX_TEXT_BYTES / 8,
            text: true,
            choice: false,
        };
        let text = if in_enum { None } else { Some(TEXT) };
        if depth > 8 {
            return None;
        }
        if let Some(inner) = self.fmt_through(ty) {
            return self.host_fit(&inner, debug, in_enum, depth + 1);
        }
        if let Ty::Adt(..) = ty {
            let trait_ = self.res.lang(if debug {
                LangItem::Debug
            } else {
                LangItem::Display
            });
            if oxeon_types::fmt_method(&self.types.trait_impls, trait_, ty).is_some() {
                return text;
            }
        }
        if oxeon_types::arg_kind(ty).is_some() || oxeon_types::is_entity(ty, self.res) {
            return Some(Fit::default().plus(1));
        }
        let fields = |b: &Self, fields: &[(String, Ty)], in_enum: bool| {
            fields.iter().try_fold(Fit::default(), |fit, (_, t)| {
                Some(fit.and(b.host_fit(t, true, in_enum, depth + 1)?))
            })
        };
        match ty {
            Ty::Ref(_, inner) if matches!(**inner, Ty::Str) => text,
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::String) => text,
            Ty::Ref(_, inner) if matches!(**inner, Ty::Slice(_)) => None,
            Ty::Ref(_, inner) | Ty::Box(inner) if matches!(**inner, Ty::Dyn(..)) => text,
            Ty::Ref(_, inner) | Ty::Box(inner) => self.host_fit(inner, debug, in_enum, depth),
            Ty::Unit => Some(Fit::default()),
            Ty::Tuple(ts) => ts.iter().try_fold(Fit::default(), |fit, t| {
                Some(fit.and(self.host_fit(t, true, in_enum, depth + 1)?))
            }),
            Ty::Array(_, n) if *n > Self::UNROLLED_ARRAY => None,
            Ty::Array(elem, n) => {
                let n = Self::array_len(*n).ok()?;
                let one = self.host_fit(elem, true, in_enum, depth + 1)?;
                Some(Fit {
                    args: one.args.checked_mul(usize::try_from(n).ok()?)?,
                    ..one
                })
            }
            Ty::Adt(d, _) if Some(*d) == self.res.lang(LangItem::Vec) => None,
            Ty::Adt(d, targs) if self.adts.enums.contains_key(d) => {
                let mut most = Fit::default();
                for (v, _) in &self.adts.enums[d] {
                    let f = fields(self, &self.adts.fields_in(*v, targs)?, true)?;
                    most.args = most.args.max(f.args);
                }
                Some(Fit {
                    args: most.args + 1,
                    text: false,
                    choice: true,
                })
            }
            Ty::Adt(d, targs) => fields(self, &self.adts.fields_in(*d, targs)?, in_enum),
            _ => None,
        }
    }

    /// How the host would take the message with these pieces and
    /// arguments, if it can take all of it in one.
    fn message_fit(
        &self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
    ) -> Option<(Fit, Vec<(usize, usize)>)> {
        let mut fit = Fit::default();
        // The lists at arguments' tops: which argument, and the arguments
        // each of its elements takes.
        let mut lists = Vec::new();
        for piece in pieces {
            if let ast::FormatPiece::Arg { index, spec, .. } = piece {
                let ty = self.ty(args.get(*index)?).ok()?;
                let from_args = [spec.width_arg, spec.precision_arg]
                    .iter()
                    .flatten()
                    .count();
                let debug = spec.kind == format::Kind::Debug;
                let one = match Self::list_elem(&ty, self.res) {
                    // Its length first. (Text in an element can't be checked
                    // for its length beforehand.)
                    Some(elem) if !self.has_fmt_impl(&ty, debug) => {
                        let e = self.host_fit(&elem, true, true, 1)?;
                        lists.push((*index, e.args));
                        Fit {
                            args: 1,
                            choice: true,
                            ..e
                        }
                    }
                    _ => self.host_fit(&ty, debug, false, 0)?,
                };
                fit = fit.and(one.plus(from_args));
            }
        }
        // (Within what the runtime takes in one message.)
        (fit.args < 4000).then_some((fit, lists))
    }

    /// Whether `ty` has its own `fmt::Display` (or `fmt::Debug`).
    fn has_fmt_impl(&self, ty: &Ty, debug: bool) -> bool {
        let trait_ = self.res.lang(if debug {
            LangItem::Debug
        } else {
            LangItem::Display
        });
        let mut ty = ty;
        while let Ty::Ref(_, inner) = ty {
            ty = inner;
        }
        oxeon_types::fmt_method(&self.types.trait_impls, trait_, ty).is_some()
    }

    /// The element type of a list (`Vec<T>`, `&[T]`, through references).
    fn list_elem(ty: &Ty, res: &oxeon_types::resolve::Resolution) -> Option<Ty> {
        match ty {
            Ty::Ref(_, inner) => match &**inner {
                Ty::Slice(elem) => Some((**elem).clone()),
                inner => Self::list_elem(inner, res),
            },
            Ty::Adt(d, targs) if Some(*d) == res.lang(LangItem::Vec) && targs.len() == 1 => {
                Some(targs[0].clone())
            }
            _ => None,
        }
    }

    /// The length of the list in `place` (of type `ty`, see `list_elem`).
    fn list_len(place: &Place, ty: &Ty) -> Operand {
        let usize_ty = Ty::Int(IntTy::Usize);
        let mut place = place.clone();
        let mut ty = ty.clone();
        while let Ty::Ref(_, inner) = ty {
            if matches!(*inner, Ty::Slice(_)) {
                break;
            }
            place.projection.push(Projection::Deref);
            ty = *inner;
        }
        Operand::Copy(Self::field_place(&place, "len", usize_ty))
    }

    /// The text `format!(..)` with these pieces and arguments makes, as a
    /// `String` (in a temporary). Text that the host can't format in one
    /// message, or longer than it takes, is made in the module (see
    /// [`LogArgs::module`]); the rest, by the host, in one call.
    pub(super) fn format_string(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
    ) -> Result<Operand> {
        let string_def = self.lang(LangItem::String, "String")?;
        let string = self.temp(Ty::Adt(string_def, Vec::new()));
        self.make_text(pieces, args, false, Text::Into(string))?;
        Ok(Operand::Copy(Place::local(string)))
    }

    /// The text of `format!` (into the `String` local of `Text::Into`) or of
    /// `print!` (`Text::Print`, sent to the host); `newline` adds a `\n`.
    fn make_text(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        newline: bool,
        to: Text,
    ) -> Result<()> {
        let fit = self.message_fit(pieces, args).filter(|(f, lists)| {
            // Text, checked for its length once made, can't be with what's
            // sent apart before it (an enum's variant, a list's elements).
            !(f.text && (f.choice || !lists.is_empty()))
        });
        let Some((fit, lists)) = fit else {
            return self.text_in_module(pieces, args, newline, to);
        };
        let places = self.format_args(args)?;
        if !lists.is_empty() && !self.checking {
            // Short enough lists: the host formats it all, in one message.
            let usize_ty = Ty::Int(IntTy::Usize);
            let mut total = Self::int_const(usize_ty.clone(), fit.args as u128);
            for (i, each) in &lists {
                let (place, ty) = &places[*i];
                let len = Self::list_len(place, ty);
                let each = Self::int_const(usize_ty.clone(), *each as u128);
                let n =
                    self.rvalue_temp(usize_ty.clone(), Rvalue::Binary(BinaryOp::Mul, len, each));
                total = self.rvalue_temp(usize_ty.clone(), Rvalue::Binary(BinaryOp::Add, total, n));
            }
            let most = Self::int_const(usize_ty, 4000);
            let short = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Le, total, most));
            let host = self.new_block();
            let module = self.new_block();
            let join = self.new_block();
            self.terminate(Terminator::SwitchInt {
                discr: short,
                targets: vec![(0, module)],
                otherwise: host,
            });
            self.current = module;
            self.places_in_module(pieces, &places, newline, to)?;
            self.goto(join);
            self.current = host;
            let mut out = LogArgs::default();
            self.format_with(pieces, &places, &mut out)?;
            if newline {
                out.text("\n");
            }
            self.send_text(out, to)?;
            self.goto(join);
            self.current = join;
            return Ok(());
        }
        let mut out = LogArgs::default();
        self.format_with(pieces, &places, &mut out)?;
        if newline {
            out.text("\n");
        }
        if self.checking {
            if let Text::Into(string) = to {
                self.unset_text = Some(string);
                self.set_text(string, None)?;
            }
            return Ok(());
        }
        // Text the host would cut short is made in the module.
        let mut short = None;
        for (op, kind) in out.operands.iter().zip(&out.kinds) {
            let (Operand::Copy(s), format::ArgKind::Str) = (op, kind) else {
                continue;
            };
            let usize_ty = Ty::Int(IntTy::Usize);
            let len = Operand::Copy(Self::field_place(s, "len", usize_ty.clone()));
            let max = Self::int_const(usize_ty, format::MAX_TEXT_BYTES as u128);
            let ok = self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::Le, len, max));
            short = Some(match short {
                None => ok,
                Some(all) => self.rvalue_temp(Ty::Bool, Rvalue::Binary(BinaryOp::BitAnd, all, ok)),
            });
        }
        let Some(short) = short else {
            return self.send_text(out, to);
        };
        let host = self.new_block();
        let module = self.new_block();
        let join = self.new_block();
        self.terminate(Terminator::SwitchInt {
            discr: short,
            targets: vec![(0, module)],
            otherwise: host,
        });
        self.current = module;
        let in_module = LogArgs {
            pieces: out.pieces.clone(),
            operands: out.operands.clone(),
            kinds: out.kinds.clone(),
            module: None,
        };
        self.flat_text_in_module(in_module, to)?;
        self.goto(join);
        self.current = host;
        self.send_text(out, to)?;
        self.goto(join);
        self.current = join;
        Ok(())
    }

    /// The host formats all of `out`: into the `String`, or printed.
    fn send_text(&mut self, out: LogArgs, to: Text) -> Result<()> {
        match to {
            Text::Into(string) => {
                let bits = self.host_log(format::Level::Format, None, out, Ty::Int(IntTy::U64));
                self.unset_text = Some(string);
                self.set_text(string, Some(bits))?;
            }
            Text::Print(level) => {
                self.host_log(level, None, out, Ty::Unit);
            }
        }
        Ok(())
    }

    /// `out` (text, numbers and text arguments, no lists or enums) made in
    /// the module: into the `String`, or into one that's then printed.
    fn flat_text_in_module(&mut self, mut out: LogArgs, to: Text) -> Result<()> {
        let string = match to {
            Text::Into(string) => string,
            Text::Print(_) => {
                let string_def = self.lang(LangItem::String, "String")?;
                self.temp(Ty::Adt(string_def, Vec::new()))
            }
        };
        let outer = self.unset_text.replace(string);
        out.module = Some(string);
        let made = self.flush_log_args(&mut out);
        self.unset_text = outer;
        made?;
        if let Text::Print(level) = to {
            self.print_parts(level, Place::local(string))?;
        }
        Ok(())
    }

    /// The text made in the module, all of it.
    fn text_in_module(
        &mut self,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        newline: bool,
        to: Text,
    ) -> Result<()> {
        let places = self.format_args(args)?;
        self.places_in_module(pieces, &places, newline, to)
    }

    /// [`Self::text_in_module`] with the arguments evaluated.
    fn places_in_module(
        &mut self,
        pieces: &[ast::FormatPiece],
        places: &[(Place, Ty)],
        newline: bool,
        to: Text,
    ) -> Result<()> {
        let string = match to {
            Text::Into(string) => string,
            Text::Print(_) => {
                let string_def = self.lang(LangItem::String, "String")?;
                self.temp(Ty::Adt(string_def, Vec::new()))
            }
        };
        // (Made by the first text added to it, or empty.)
        let outer = self.unset_text.replace(string);
        let mut out = LogArgs::module(string);
        let made = self.format_with(pieces, places, &mut out).and_then(|()| {
            if newline {
                out.text("\n");
            }
            if self.checking {
                self.set_text(string, None).map(drop)
            } else {
                self.flush_log_args(&mut out)
            }
        });
        self.unset_text = outer;
        made?;
        if let Text::Print(level) = to
            && !self.checking
        {
            self.print_parts(level, Place::local(string))?;
        }
        Ok(())
    }

    /// `print!` and `eprint!` (`newline`: `println!`, `eprintln!`).
    fn print_macro(
        &mut self,
        level: format::Level,
        pieces: &[ast::FormatPiece],
        args: &[ast::Expr],
        newline: bool,
    ) -> Result<Operand> {
        self.make_text(pieces, args, newline, Text::Print(level))?;
        Ok(Operand::unit())
    }

    /// Prints the `String` in `text`, in parts of at most 8 KiB (what the
    /// host takes in one message).
    fn print_parts(&mut self, level: format::Level, text: Place) -> Result<()> {
        let string_def = self.lang(LangItem::String, "String")?;
        let string_ty = Ty::Adt(string_def, Vec::new());
        let part_of = self.method_of(string_def, "__print_part")?;
        let usize_ty = Ty::Int(IntTy::Usize);
        let u64_ty = Ty::Int(IntTy::U64);
        let start = self.temp(usize_ty.clone());
        self.assign(
            Place::local(start),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let r = self.rvalue_temp(
            Ty::Ref(false, Box::new(string_ty)),
            Rvalue::Ref(false, text),
        );
        let bits = self.call_with(
            part_of,
            Vec::new(),
            vec![r, Operand::Copy(Place::local(start))],
            u64_ty.clone(),
        );
        let len = self.rvalue_temp(
            u64_ty.clone(),
            Rvalue::Binary(
                BinaryOp::Shr,
                bits.clone(),
                Self::int_const(u64_ty.clone(), 32),
            ),
        );
        self.terminate(Terminator::SwitchInt {
            discr: len.clone(),
            targets: vec![(0, exit)],
            otherwise: body,
        });
        self.current = body;
        let site = format::Site {
            level,
            pieces: vec![format::Piece::Arg(format::Spec::default())],
            span: None,
        };
        self.host_call(
            HostFn::Log {
                site,
                kinds: vec![format::ArgKind::Str],
            },
            vec![bits],
            Ty::Unit,
        );
        let len = self.rvalue_temp(usize_ty.clone(), Rvalue::Cast(len, usize_ty.clone()));
        self.assign(
            Place::local(start),
            Rvalue::Binary(BinaryOp::Add, Operand::Copy(Place::local(start)), len),
        );
        self.goto(header);
        self.current = exit;
        Ok(())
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
        // `{:x}` (`{:X}`, `{:o}`, `{:b}`) on a 128-bit integer: the
        // library's `__u128_fmt_radix` (`__i128_`), with the base.
        let radix = match (ty, spec.kind) {
            (Ty::Int(IntTy::I128 | IntTy::U128), format::Kind::LowerHex) => Some((16, false)),
            (Ty::Int(IntTy::I128 | IntTy::U128), format::Kind::UpperHex) => Some((16, true)),
            (Ty::Int(IntTy::I128 | IntTy::U128), format::Kind::Octal) => Some((8, false)),
            (Ty::Int(IntTy::I128 | IntTy::U128), format::Kind::Binary) => Some((2, false)),
            _ => None,
        };
        let (fmt, type_args) = match radix {
            Some(_) => {
                let name = if matches!(ty, Ty::Int(IntTy::I128)) {
                    "__i128_fmt_radix"
                } else {
                    "__u128_fmt_radix"
                };
                let def = self
                    .res
                    .defs
                    .iter()
                    .position(|d| d.name == name && d.kind == DefKind::Method)
                    .map(|i| DefId(i as u32))
                    .ok_or_else(|| format!("formats with `{name}`, which is missing"))?;
                (def, Vec::new())
            }
            None => {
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
                (fmt, Self::impl_type_args(imp, ty))
            }
        };
        let formatter = self.lang(LangItem::Formatter, "fmt::Formatter")?;
        let f_ty = Ty::Adt(formatter, Vec::new());
        // The placeholder's spec, for `f.width()`, `f.pad(..)` and the like.
        let with_spec = self.method_of(formatter, "with_spec")?;
        let usize_ty = Ty::Int(IntTy::Usize);
        // `usize::MAX` (on wasm32), the library's "none".
        let none = u32::MAX as u128;
        let align = match spec.align {
            // `{:05}` on a 128-bit integer: zeros after the sign.
            None if spec.zero && matches!(ty, Ty::Int(IntTy::I128 | IntTy::U128)) => 4,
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
        let mut args = vec![v_ref, f_ref];
        if let Some((base, upper)) = radix {
            args.push(Self::int_const(Ty::Int(IntTy::U32), base));
            args.push(Self::int_const(Ty::Bool, u128::from(upper)));
        }
        self.call_with(fmt, type_args, args, result_ty);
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
    /// Text made in the module (`format!`, `print!`): the `String` local
    /// it goes into. Its text arguments are `&str`s, added there as they
    /// are; the host formats only runs of numbers (and `bool`s, `char`s),
    /// and lists and enums are taken apart by loops and branches here.
    pub(super) module: Option<Local>,
}

impl LogArgs {
    /// Pieces for text made in the module, into the `String` in `string`.
    pub(super) fn module(string: Local) -> Self {
        LogArgs {
            module: Some(string),
            ..LogArgs::default()
        }
    }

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
