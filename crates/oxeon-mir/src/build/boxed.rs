//! `Box::new(value)` with the value built in the box, not on the stack and
//! then copied there: `Box::new([0u8; 2_000_000])` needs 2 MB of heap, not
//! also 2 MB of the 1 MiB stack.
//!
//! The value is lowered as any argument is, into a fresh temporary; then,
//! if that can't panic (nothing in it calls, so the block can't be left
//! allocated and unowned) and the value needs no drop, the block is
//! allocated where the value's lowering starts, and the temporary becomes
//! the block's contents (`*p`). So do the fresh temporaries a struct or a
//! tuple of it is built of, each its field of the block.

use super::*;

impl Builder<'_> {
    /// `Box::new(value)` built in its block, if `def` is `Box::new` and the
    /// value can be.
    #[inline(never)]
    pub(super) fn box_in_place(
        &mut self,
        def: DefId,
        args: &[ast::Expr],
        ty: &Ty,
        span: Span,
    ) -> Option<Result<Operand>> {
        let boxed = self.res.lang(LangItem::Box)?;
        let d = self.res.def(def);
        if d.parent != Some(boxed) || d.name != "new" || args.len() != 1 {
            return None;
        }
        let Ty::Box(inner) = ty else { return None };
        // A number is copied in one store: nothing to gain.
        if !matches!(**inner, Ty::Array(..) | Ty::Tuple(_) | Ty::Adt(..))
            || self.drop_cx().needs_drop(inner, true)
        {
            return None;
        }
        Some(self.box_built_in_place(def, &args[0], (**inner).clone(), ty.clone(), span))
    }

    fn box_built_in_place(
        &mut self,
        def: DefId,
        arg: &ast::Expr,
        inner: Ty,
        ty: Ty,
        span: Span,
    ) -> Result<Operand> {
        let (locals, blocks, first_block, first_stmt) = self.mark();
        let value = self.expr(arg)?;
        let fresh = match &value {
            Operand::Copy(p)
                if p.projection.is_empty()
                    && p.local.index() >= locals
                    && self.locals[p.local.index()].name.is_none()
                    && self.locals[p.local.index()].ty == inner =>
            {
                Some(p.local)
            }
            _ => None,
        };
        let region: Vec<usize> = std::iter::once(first_block)
            .chain(blocks..self.blocks.len())
            .collect();
        let Some(t) = fresh.filter(|_| self.cannot_panic(&region, blocks)) else {
            // The library's `Box::new`, given the value.
            return Ok(self.call(def, vec![value], ty, span));
        };
        // The value's statements, from where it started, move to a block
        // of their own; the block is allocated before it.
        let rest = self.new_block();
        let block = &mut self.blocks[first_block];
        let statements = block.statements.split_off(first_stmt);
        let info = block.info.split_off(first_stmt);
        let terminator = block.terminator.take();
        let terminator_span = block.terminator_span;
        let moved = &mut self.blocks[rest.index()];
        moved.statements = statements;
        moved.info = info;
        moved.terminator = terminator;
        moved.terminator_span = terminator_span;
        let end = if self.current.index() == first_block {
            rest
        } else {
            self.current
        };
        self.current = BasicBlock(first_block as u32);
        let usize_ty = Ty::Int(IntTy::Usize);
        let size = self.intrinsic_call(
            Intrinsic::SizeOf(inner.clone()),
            Vec::new(),
            usize_ty.clone(),
        );
        let align = self.intrinsic_call(
            Intrinsic::AlignOf(inner.clone()),
            Vec::new(),
            usize_ty.clone(),
        );
        let addr = self.intrinsic_call(Intrinsic::Alloc, vec![size, align], usize_ty);
        let place = self.intrinsic_call(
            Intrinsic::Ref(inner.clone()),
            vec![addr.clone()],
            Ty::Ref(true, Box::new(inner)),
        );
        self.goto(rest);
        self.current = end;
        let Operand::Copy(Place { local: q, .. }) = place else {
            return Err("allocates a box it can't address".to_owned());
        };
        // The temporary is the block's contents, and so are the fresh
        // temporaries it's built of.
        let mut redirect = vec![(t, Vec::new())];
        while let Some((local, fields)) = redirect.pop() {
            let mut to = vec![Projection::Deref];
            to.extend(fields.iter().cloned());
            self.rename_local(&region, rest, local, q, &to);
            // Nothing uses it now: it takes no room in the frame.
            self.locals[local.index()].ty = Ty::Unit;
            redirect.extend(self.parts_built_in(&region, rest, q, &to, locals));
        }
        let inner = match &ty {
            Ty::Box(inner) => (**inner).clone(),
            _ => Ty::Unknown,
        };
        Ok(self.intrinsic_call(Intrinsic::Ref(inner), vec![addr], ty))
    }

    /// Whether the code lowered in `region` (where lowering was, then the
    /// blocks from `blocks` on) can't panic or leave: it calls nothing
    /// that can, and its jumps stay in the blocks it made.
    fn cannot_panic(&self, region: &[usize], blocks: usize) -> bool {
        region.iter().all(|&b| {
            let Some(t) = &self.blocks[b].terminator else {
                // The block lowering ends in: the value's last.
                return b == self.current.index();
            };
            let safe = match t {
                Terminator::Goto(_) | Terminator::SwitchInt { .. } => true,
                Terminator::Intrinsic { kind, .. } => matches!(
                    kind,
                    Intrinsic::SizeOf(_)
                        | Intrinsic::AlignOf(_)
                        | Intrinsic::ArrayBytes(_)
                        | Intrinsic::ArrayLen(_)
                        | Intrinsic::ElementRef(_)
                        | Intrinsic::Copy
                        | Intrinsic::Fill
                        | Intrinsic::Ref(_)
                        | Intrinsic::Read(_)
                        | Intrinsic::Write(_)
                        | Intrinsic::Reinterpret(..)
                ),
                _ => false,
            };
            safe && t.successors().iter().all(|s| s.index() >= blocks)
        })
    }

    /// Every use of `local` in `region` (with `rest` for its first block's
    /// moved statements) becomes `(*q).to..`.
    fn rename_local(
        &mut self,
        region: &[usize],
        rest: BasicBlock,
        local: Local,
        q: Local,
        to: &[Projection],
    ) {
        let first = region[0];
        let rename = |p: &mut Place| {
            if p.local == local {
                let mut projection = to.to_vec();
                projection.append(&mut p.projection);
                *p = Place {
                    local: q,
                    projection,
                };
            }
        };
        for &b in region
            .iter()
            .filter(|&&b| b != first)
            .chain([&rest.index()])
        {
            let block = &mut self.blocks[b];
            for Statement::Assign(dest, rvalue) in &mut block.statements {
                rename(dest);
                rvalue_places_mut(rvalue, &mut |p| rename(p));
            }
            if let Some(t) = &mut block.terminator {
                terminator_places_mut(t, &mut |p| rename(p));
            }
        }
    }

    /// The fresh temporaries (`locals` and on) that the struct or tuple at
    /// `(*q).to` is built of, each copied whole into it once and used
    /// nowhere else but to build it: each with its field's path, the
    /// statement building the struct now writing the other fields alone.
    fn parts_built_in(
        &mut self,
        region: &[usize],
        rest: BasicBlock,
        q: Local,
        to: &[Projection],
        locals: usize,
    ) -> Vec<(Local, Vec<Projection>)> {
        let first = region[0];
        let blocks: Vec<usize> = region
            .iter()
            .copied()
            .filter(|&b| b != first)
            .chain([rest.index()])
            .collect();
        let here = Place {
            local: q,
            projection: to.to_vec(),
        };
        // Whole reads of each local, anywhere in the function.
        let mut whole_reads: HashMap<Local, usize> = HashMap::default();
        for block in &self.blocks {
            for Statement::Assign(_, rvalue) in &block.statements {
                rvalue_places(rvalue, &mut |p, whole| {
                    if whole && p.projection.is_empty() {
                        *whole_reads.entry(p.local).or_default() += 1;
                    }
                });
            }
            if let Some(t) = &block.terminator {
                for op in terminator_operands(t) {
                    if let Operand::Copy(p) = op
                        && p.projection.is_empty()
                    {
                        *whole_reads.entry(p.local).or_default() += 1;
                    }
                }
            }
        }
        // The statement building the struct there.
        let Some((b, k, fields)) = blocks.iter().find_map(|&b| {
            self.blocks[b].statements.iter().enumerate().find_map(
                |(k, Statement::Assign(dest, rvalue))| match rvalue {
                    Rvalue::Aggregate(AggregateKind::Struct(_) | AggregateKind::Tuple, fields)
                        if *dest == here =>
                    {
                        Some((b, k, fields.clone()))
                    }
                    _ => None,
                },
            )
        }) else {
            return Vec::new();
        };
        let ty = crate::place_ty_in(&self.locals, &here);
        let mut writes = Vec::new();
        let mut found = Vec::new();
        for (name, op) in fields {
            let Some(field_ty) = self.field_ty(&ty, &name) else {
                return Vec::new();
            };
            let field = Projection::Field { name, ty: field_ty };
            match op {
                Operand::Copy(p)
                    if p.projection.is_empty()
                        && p.local.index() >= locals
                        && p.local != q
                        && self.locals[p.local.index()].name.is_none()
                        && whole_reads.get(&p.local) == Some(&1) =>
                {
                    let mut path = to[1..].to_vec();
                    path.push(field);
                    found.push((p.local, path));
                }
                op => {
                    let mut place = here.clone();
                    place.projection.push(field);
                    writes.push(Statement::Assign(place, Rvalue::Use(op)));
                }
            }
        }
        if found.is_empty() {
            return Vec::new();
        }
        // The other fields, one by one.
        let block = &mut self.blocks[b];
        let info = block.info[k];
        let n = writes.len();
        block.statements.splice(k..=k, writes);
        block.info.splice(k..=k, std::iter::repeat_n(info, n));
        found
    }

    /// The type of field `name` of a struct or tuple `ty`.
    fn field_ty(&self, ty: &Ty, name: &str) -> Option<Ty> {
        match ty {
            Ty::Tuple(ts) => ts.get(name.parse::<usize>().ok()?).cloned(),
            Ty::Adt(d, args) => self
                .adts
                .fields_in(*d, args)?
                .into_iter()
                .find(|(n, _)| n == name)
                .map(|(_, t)| t),
            _ => None,
        }
    }
}

fn operand_places_mut(op: &mut Operand, f: &mut dyn FnMut(&mut Place)) {
    if let Operand::Copy(p) = op {
        f(p);
    }
}

/// Each place an rvalue reads or borrows.
pub(super) fn rvalue_places_mut(rvalue: &mut Rvalue, f: &mut dyn FnMut(&mut Place)) {
    match rvalue {
        Rvalue::Use(op) | Rvalue::Unary(_, op) | Rvalue::Cast(op, _) => operand_places_mut(op, f),
        Rvalue::MakeDyn { value, .. } => operand_places_mut(value, f),
        Rvalue::Binary(_, a, b) => {
            operand_places_mut(a, f);
            operand_places_mut(b, f);
        }
        Rvalue::Ref(_, p) | Rvalue::Discriminant(p) | Rvalue::Duplicate(p) => f(p),
        Rvalue::QueryItem { index, .. } => operand_places_mut(index, f),
        Rvalue::Aggregate(_, fields) => {
            for (_, op) in fields {
                operand_places_mut(op, f);
            }
        }
        Rvalue::QueryLen(_) | Rvalue::StrLit(_) | Rvalue::BytesLit(_) | Rvalue::FnPointer(_) => {}
    }
}

/// Each place an rvalue reads or borrows, and whether it reads it whole
/// (a copy of its value).
fn rvalue_places(rvalue: &Rvalue, f: &mut dyn FnMut(&Place, bool)) {
    let op = |o: &Operand, f: &mut dyn FnMut(&Place, bool)| {
        if let Operand::Copy(p) = o {
            f(p, true);
        }
    };
    match rvalue {
        Rvalue::Use(o) | Rvalue::Unary(_, o) | Rvalue::Cast(o, _) => op(o, f),
        Rvalue::MakeDyn { value, .. } => op(value, f),
        Rvalue::Binary(_, a, b) => {
            op(a, f);
            op(b, f);
        }
        Rvalue::Ref(_, p) | Rvalue::Discriminant(p) => f(p, false),
        Rvalue::Duplicate(p) => f(p, true),
        Rvalue::QueryItem { index, .. } => op(index, f),
        Rvalue::Aggregate(_, fields) => {
            for (_, o) in fields {
                op(o, f);
            }
        }
        Rvalue::QueryLen(_) | Rvalue::StrLit(_) | Rvalue::BytesLit(_) | Rvalue::FnPointer(_) => {}
    }
}

fn terminator_operands(t: &Terminator) -> Vec<&Operand> {
    match t {
        Terminator::Call { args, .. }
        | Terminator::CallDyn { args, .. }
        | Terminator::Intrinsic { args, .. }
        | Terminator::CallClosure { args, .. }
        | Terminator::HostCall { args, .. } => args.iter().collect(),
        Terminator::CallPointer { func, args, .. } => std::iter::once(func).chain(args).collect(),
        Terminator::SwitchInt { discr, .. } => vec![discr],
        Terminator::Goto(_)
        | Terminator::Drop { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Resume => Vec::new(),
    }
}

/// Each place a terminator reads, writes or drops.
pub(super) fn terminator_places_mut(t: &mut Terminator, f: &mut dyn FnMut(&mut Place)) {
    match t {
        Terminator::Call { args, dest, .. }
        | Terminator::CallDyn { args, dest, .. }
        | Terminator::Intrinsic { args, dest, .. }
        | Terminator::CallClosure { args, dest, .. }
        | Terminator::HostCall { args, dest, .. } => {
            for a in args {
                operand_places_mut(a, f);
            }
            f(dest);
        }
        Terminator::CallPointer {
            func, args, dest, ..
        } => {
            operand_places_mut(func, f);
            for a in args {
                operand_places_mut(a, f);
            }
            f(dest);
        }
        Terminator::SwitchInt { discr, .. } => operand_places_mut(discr, f),
        Terminator::Drop { place, .. } => f(place),
        Terminator::Goto(_) | Terminator::Return | Terminator::Unreachable | Terminator::Resume => {
        }
    }
}
