//! Bevy: commands, host calls and queries.

use super::*;

impl Builder<'_> {
    /// `Commands::spawn`, `Commands::trigger`, `EntityCommands::insert`,
    /// `EntityCommands::despawn`, `EntityCommands::observe`, `MessageWriter::write` and `App`'s
    /// methods: done by the host, not compiled.
    pub(super) fn host_method(&self, def: DefId) -> Option<&'static str> {
        let d = self.res.def(def);
        let owner = self.res.def(d.parent?).name.as_str();
        match (owner, d.name.as_str()) {
            ("Commands", "spawn") => Some("spawn"),
            ("Commands", "trigger") => Some("trigger"),
            ("EntityCommands", "insert") => Some("insert"),
            ("EntityCommands", "despawn") => Some("despawn"),
            ("EntityCommands", "observe") => Some("observe"),
            ("MessageWriter", "write") => Some("write"),
            ("App", "add_systems" | "add_message") => Some("app"),
            ("App", "init_resource") => Some("init_resource"),
            ("App", "insert_resource") => Some("insert_resource"),
            ("AssetServer", "load_id") => Some("load_asset"),
            ("HostTable", "call") => Some("call_method"),
            _ => None,
        }
    }

    pub(super) fn host_call(&mut self, func: HostFn, args: Vec<Operand>, ty: Ty) -> Operand {
        let dest = self.temp(ty);
        let target = self.new_block();
        self.terminate(Terminator::HostCall {
            func,
            args,
            dest: Place::local(dest),
            target,
        });
        self.current = target;
        Operand::Copy(Place::local(dest))
    }

    /// Asks the host to add each component of `bundle` (one component, or a
    /// tuple of them) to the entity `bits`.
    pub(super) fn insert_bundle(&mut self, bits: &Operand, bundle: &ast::Expr) -> Result<()> {
        let bundle_ty = self.ty(bundle)?;
        let place = self.place_or_temp(bundle)?;
        let components: Vec<(Place, Ty)> = match &bundle_ty {
            Ty::Tuple(ts) => ts
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    (
                        Self::field_place(&place, &i.to_string(), t.clone()),
                        t.clone(),
                    )
                })
                .collect(),
            t @ Ty::Adt(..) => vec![(place, t.clone())],
            _ => {
                return Err("spawns something that isn't a component or a tuple of them".to_owned());
            }
        };
        // One bundle: each after the first joins the insert before it.
        for (i, (p, t)) in components.into_iter().enumerate() {
            self.host_call(
                HostFn::Insert(t, i > 0),
                vec![bits.clone(), Operand::Copy(p)],
                Ty::Unit,
            );
        }
        Ok(())
    }

    pub(super) fn host_command(
        &mut self,
        host: &str,
        receiver: &ast::Expr,
        args: &[ast::Expr],
        ty: Ty,
        span: oxeon_diagnostics::Span,
    ) -> Result<Operand> {
        let u64_ty = Ty::Int(IntTy::U64);
        match host {
            // `App`'s methods return the app, so calls chain.
            "app" => {
                // Systems are read from the source, not run here.
                self.expr(receiver)
            }
            "init_resource" => {
                let app = self.expr(receiver)?;
                let resource = self
                    .types
                    .call_type_args
                    .get(&span)
                    .and_then(|a| a.last())
                    .map(|t| self.types.normalize(&t.subst(&self.subst)))
                    .ok_or("adds a resource of an unknown type")?;
                self.host_call(HostFn::InitResource(resource), Vec::new(), Ty::Unit);
                Ok(app)
            }
            "load_asset" => {
                let asset = self
                    .types
                    .call_type_args
                    .get(&span)
                    .and_then(|a| a.last())
                    .map(|t| self.types.normalize(&t.subst(&self.subst)))
                    .ok_or("loads an asset of an unknown type")?;
                let [ptr, len] = args else {
                    return Err("loads an asset without a path".to_owned());
                };
                let ptr = self.expr(ptr)?;
                let len = self.expr(len)?;
                Ok(self.host_call(HostFn::LoadAsset(asset), vec![ptr, len], u64_ty))
            }
            "call_method" => {
                let types = self
                    .types
                    .call_type_args
                    .get(&span)
                    .map(|a| {
                        a.iter()
                            .map(|t| self.types.normalize(&t.subst(&self.subst)))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let [args_ty, ret] = &types[..] else {
                    return Err("calls one of the game's methods with unknown types".to_owned());
                };
                let [name, args] = args else {
                    return Err("calls one of the game's methods without its name".to_owned());
                };
                let ast::ExprKind::Lit(lit) = &name.kind else {
                    return Err(
                        "names one of the game's methods with other than a string literal"
                            .to_owned(),
                    );
                };
                let name = oxeon_syntax::lit::unescape_str(&lit.text)
                    .filter(|_| lit.kind == oxeon_syntax::ast::LitKind::Str)
                    .ok_or("names one of the game's methods with other than a string literal")?;
                let args = self.expr(args)?;
                Ok(self.host_call(
                    HostFn::Method {
                        name,
                        args: args_ty.clone(),
                        ret: ret.clone(),
                    },
                    vec![args],
                    ty,
                ))
            }
            "insert_resource" => {
                let app = self.expr(receiver)?;
                let value = args.first().ok_or("inserts no resource")?;
                let ty = self.ty(value)?;
                let place = self.place_or_temp(value)?;
                self.host_call(
                    HostFn::InsertResource(ty),
                    vec![Operand::Copy(place)],
                    Ty::Unit,
                );
                Ok(app)
            }
            "spawn" => {
                let bundle = args.first().ok_or("spawns nothing")?;
                let bits = self.host_call(HostFn::Spawn, Vec::new(), u64_ty);
                self.insert_bundle(&bits, bundle)?;
                // `EntityCommands { entity: Entity { bits } }`
                let Ty::Adt(ec_def, _) = ty else {
                    return Err("spawns with an unusual `EntityCommands`".to_owned());
                };
                let entity_ty = self
                    .adts
                    .fields_of(ec_def)
                    .and_then(|f| f.first())
                    .map(|(_, t)| t.clone())
                    .ok_or("spawns with an unusual `EntityCommands`")?;
                let Ty::Adt(entity_def, _) = entity_ty else {
                    return Err("spawns with an unusual `Entity`".to_owned());
                };
                let entity = self.rvalue_temp(
                    entity_ty,
                    Rvalue::Aggregate(
                        AggregateKind::Struct(entity_def),
                        vec![("bits".to_owned(), bits)],
                    ),
                );
                Ok(self.rvalue_temp(
                    ty,
                    Rvalue::Aggregate(
                        AggregateKind::Struct(ec_def),
                        vec![("entity".to_owned(), entity)],
                    ),
                ))
            }
            "insert" | "despawn" | "observe" => {
                let receiver_ty = self.ty(receiver)?;
                let ec = self.place_or_temp(receiver)?;
                let entity_ty = match &receiver_ty {
                    Ty::Adt(d, _) => self
                        .adts
                        .fields_of(*d)
                        .and_then(|f| f.first())
                        .map(|(_, t)| t.clone()),
                    _ => None,
                }
                .ok_or("uses an unusual `EntityCommands`")?;
                let entity = Self::field_place(&ec, "entity", entity_ty);
                let bits = Operand::Copy(Self::field_place(&entity, "bits", u64_ty));
                if host == "despawn" {
                    self.host_call(HostFn::Despawn, vec![bits], Ty::Unit);
                    Ok(Operand::unit())
                } else if host == "observe" {
                    // The observer is a function the module exports
                    // (`observe(on_hit)`), which the host runs as one.
                    let observer = match args.first().map(|a| &a.kind) {
                        Some(ExprKind::Path(p)) => self
                            .path_def(p)
                            .filter(|d| self.res.def(*d).kind == DefKind::Function),
                        _ => None,
                    }
                    .ok_or("observes with other than a function's name (`.observe(on_hit)`)")?;
                    self.host_call(HostFn::Observe(observer), vec![bits], Ty::Unit);
                    Ok(Operand::Copy(ec))
                } else {
                    let bundle = args.first().ok_or("inserts nothing")?;
                    self.insert_bundle(&bits, bundle)?;
                    Ok(Operand::Copy(ec))
                }
            }
            "write" | "trigger" => {
                let value = args.first().ok_or_else(|| format!("{host}s nothing"))?;
                let ty = self.ty(value)?;
                let place = self.place_or_temp(value)?;
                let func = if host == "write" {
                    HostFn::Write(ty)
                } else {
                    HostFn::Trigger(ty)
                };
                self.host_call(func, vec![Operand::Copy(place)], Ty::Unit);
                Ok(Operand::unit())
            }
            _ => unreachable!("host_method only returns these"),
        }
    }

    pub(super) fn frame(&self, label: Option<&ast::Lifetime>) -> Result<usize> {
        match label {
            Some(l) => self
                .loops
                .iter()
                .rposition(|f| f.label.as_deref() == Some(l.name.as_str())),
            None => self.loops.iter().rposition(|f| !f.block),
        }
        .ok_or_else(|| "breaks out of something that isn't a loop".to_owned())
    }

    /// The query a `for` loop iterates: `&q`, `&mut q`, `q.iter()`, `q.iter_mut()`.
    pub(super) fn query_of(&self, iter: &ast::Expr) -> Option<Local> {
        let path = match &iter.kind {
            ExprKind::Ref { expr, .. } => expr,
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } if args.is_empty()
                && matches!(method.name.as_str(), "iter" | "iter_mut" | "read") =>
            {
                receiver
            }
            ExprKind::Paren(inner) => return self.query_of(inner),
            _ => return None,
        };
        let ExprKind::Path(p) = &path.kind else {
            return None;
        };
        let local = *self.vars.get(&self.path_def(p)?)?;
        matches!(self.locals[local.index()].ty, Ty::Query(_)).then_some(local)
    }

    /// The query parameter `e` names (`q`, `(q)`).
    pub(super) fn query_local(&self, e: &ast::Expr) -> Option<Local> {
        match &e.kind {
            ExprKind::Paren(inner) => self.query_local(inner),
            ExprKind::Path(p) => {
                let local = *self.vars.get(&self.path_def(p)?)?;
                matches!(self.locals[local.index()].ty, Ty::Query(_)).then_some(local)
            }
            _ => None,
        }
    }

    /// Borrows the query `q` as Rust does for a `for` loop over it or a
    /// `get`/`get_mut` (`&q`, `&mut q`), at `span` (where rustc points):
    /// the reference its items hold, for the borrow checker only.
    pub(super) fn borrow_query(&mut self, q: Local, mutable: bool, span: Span) -> Local {
        let ty = Ty::Ref(mutable, Box::new(self.locals[q.index()].ty.clone()));
        let r = self.temp(ty);
        let outer = std::mem::replace(&mut self.span, span);
        self.assign_as(
            Place::local(r),
            Rvalue::Ref(mutable, Place::local(q)),
            StatementKind::QueryBorrow,
        );
        self.span = outer;
        r
    }

    /// `q.get(entity)` / `q.get_mut(entity)`: `Ok` of the row whose entity
    /// it is (its items as a `for` loop binds them), or
    /// `Err(QueryEntityError::QueryDoesNotMatch(entity))`. The rows' entities
    /// are the query's `Entity` item, or one after its items that code
    /// generation adds for a query `get` is called on
    /// (`oxeon_codegen`'s `calls_get`).
    /// `get_mut` borrows the query mutably, `get` shared (Bevy's `&mut
    /// self` and `&self`), at the `receiver`.
    pub(super) fn query_get(
        &mut self,
        q: Local,
        receiver: &ast::Expr,
        mutable: bool,
        arg: &ast::Expr,
        ty: Ty,
    ) -> Result<Operand> {
        let Ty::Query(items) = self.locals[q.index()].ty.clone() else {
            unreachable!("query_local checks the type");
        };
        let Ty::Adt(result, rargs) = &ty else {
            return Err("calls `get` on a query, which isn't typed as a `Result`".to_owned());
        };
        let (item_ty, error_ty) = match rargs.as_slice() {
            [item, error] => (item.clone(), error.clone()),
            _ => return Err("calls `get` on a query, which isn't typed as a `Result`".to_owned()),
        };
        let variant = |this: &Self, enum_def: DefId, which: Option<DefId>| {
            let variants = this.adts.enums.get(&enum_def)?;
            variants
                .iter()
                .enumerate()
                .find(|(_, (v, _))| which.is_none_or(|w| *v == w))
                .map(|(i, (v, _))| (*v, i))
        };
        let (ok_def, ok_index) = variant(self, *result, self.res.lang(LangItem::Ok))
            .ok_or("calls `get` on a query without `Result`'s `Ok`")?;
        let (err_def, err_index) = variant(self, *result, self.res.lang(LangItem::Err))
            .ok_or("calls `get` on a query without `Result`'s `Err`")?;
        let Ty::Adt(error_def, _) = error_ty else {
            return Err("calls `get` on a query without `QueryEntityError`".to_owned());
        };
        let (no_match_def, no_match_index) = variant(self, error_def, None)
            .ok_or("calls `get` on a query without `QueryEntityError`")?;
        let entity_def = self
            .res
            .lang(LangItem::Entity)
            .ok_or("calls `get` on a query without `Entity`")?;
        let entity_ty = Ty::Adt(entity_def, vec![]);
        let column = items
            .iter()
            .position(|(_, t)| oxeon_types::is_entity(t, self.res))
            .unwrap_or(items.len());
        let wanted = self.temp(entity_ty.clone());
        let arg = self.expr(arg)?;
        self.assign(Place::local(wanted), Rvalue::Use(arg));
        let borrow = Some(self.borrow_query(q, mutable, receiver.span));
        let bits = |mut place: Place| {
            place.projection.push(Projection::Field {
                name: "bits".to_owned(),
                ty: Ty::Int(IntTy::U64),
            });
            Operand::Copy(place)
        };
        let out = self.temp(ty.clone());
        let usize_ty = Ty::Int(IntTy::Usize);
        let len = self.rvalue_temp(usize_ty.clone(), Rvalue::QueryLen(q));
        let i = self.temp(usize_ty.clone());
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let test = self.new_block();
        let found = self.new_block();
        let latch = self.new_block();
        let missing = self.new_block();
        let join = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, Operand::Copy(Place::local(i)), len),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, missing)],
            otherwise: test,
        });
        // Is row `i` the entity's?
        self.current = test;
        let row_entity = self.temp(Ty::Ref(false, Box::new(entity_ty.clone())));
        self.assign(
            Place::local(row_entity),
            Rvalue::QueryItem {
                query: q,
                index: Operand::Copy(Place::local(i)),
                item: column,
                borrow: None,
            },
        );
        let mut row_place = Place::local(row_entity);
        row_place.projection.push(Projection::Deref);
        let same = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Eq, bits(row_place), bits(Place::local(wanted))),
        );
        self.terminate(Terminator::SwitchInt {
            discr: same,
            targets: vec![(0, latch)],
            otherwise: found,
        });
        self.current = latch;
        self.assign(
            Place::local(i),
            Rvalue::Binary(
                BinaryOp::Add,
                Operand::Copy(Place::local(i)),
                Self::int_const(usize_ty, 1),
            ),
        );
        self.goto(header);
        // `Ok` of its items.
        self.current = found;
        let item_tys: Vec<Ty> = match &item_ty {
            Ty::Tuple(ts) if items.len() > 1 => ts.clone(),
            t => vec![t.clone()],
        };
        let mut values = Vec::new();
        for (item, t) in item_tys.iter().enumerate() {
            let query_item = Rvalue::QueryItem {
                query: q,
                index: Operand::Copy(Place::local(i)),
                item,
                borrow,
            };
            if oxeon_types::is_entity(t, self.res) {
                let r = self.temp(Ty::Ref(false, Box::new(t.clone())));
                self.assign(Place::local(r), query_item);
                let mut p = Place::local(r);
                p.projection.push(Projection::Deref);
                values.push(Operand::Copy(p));
            } else {
                values.push(self.rvalue_temp(t.clone(), query_item));
            }
        }
        let value = if items.len() > 1 {
            let fields = values
                .into_iter()
                .enumerate()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            self.rvalue_temp(
                item_ty.clone(),
                Rvalue::Aggregate(AggregateKind::Tuple, fields),
            )
        } else {
            values.pop().ok_or("calls `get` on a query with no items")?
        };
        self.assign(
            Place::local(out),
            Rvalue::Aggregate(
                AggregateKind::Variant(ok_def, ok_index),
                vec![("0".to_owned(), value)],
            ),
        );
        self.goto(join);
        // `Err(QueryEntityError::QueryDoesNotMatch(entity))`.
        self.current = missing;
        let error = self.rvalue_temp(
            Ty::Adt(error_def, vec![]),
            Rvalue::Aggregate(
                AggregateKind::Variant(no_match_def, no_match_index),
                vec![("0".to_owned(), Operand::Copy(Place::local(wanted)))],
            ),
        );
        self.assign(
            Place::local(out),
            Rvalue::Aggregate(
                AggregateKind::Variant(err_def, err_index),
                vec![("0".to_owned(), error)],
            ),
        );
        self.goto(join);
        self.current = join;
        Ok(Operand::Copy(Place::local(out)))
    }

    /// `for (a, b) in &mut q`: visits each row; each binding is a reference
    /// to that row's component.
    pub(super) fn for_query(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        q: Local,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<Operand> {
        let Ty::Query(items) = self.locals[q.index()].ty.clone() else {
            unreachable!("query_of checks the type");
        };
        let names: Vec<Option<&ast::Ident>> = match (&pat.kind, items.len()) {
            (PatKind::Tuple(ps), n) if ps.len() == n && n > 1 => ps
                .iter()
                .map(|p| match &p.kind {
                    PatKind::Ident {
                        name, sub: None, ..
                    } => Ok(Some(name)),
                    PatKind::Wild => Ok(None),
                    _ => Err("uses a nested pattern in a query loop".to_owned()),
                })
                .collect::<Result<_>>()?,
            (
                PatKind::Ident {
                    name, sub: None, ..
                },
                1,
            ) => vec![Some(name)],
            (PatKind::Wild, n) => vec![None; n],
            _ => return Err("uses a pattern that doesn't match the query's items".to_owned()),
        };
        // `&q`/`q.iter()` borrows the query for the loop, `&mut
        // q`/`q.iter_mut()` mutably (a `MessageReader`'s `read` isn't one).
        let mut iter_expr = iter;
        while let ExprKind::Paren(inner) = &iter_expr.kind {
            iter_expr = inner;
        }
        let mutable = match &iter_expr.kind {
            ExprKind::Ref { mutability, .. } => Some(*mutability == ast::Mutability::Mut),
            ExprKind::MethodCall { method, .. } if method.name != "read" => {
                Some(method.name == "iter_mut")
            }
            _ => None,
        };
        let borrow = mutable.map(|m| self.borrow_query(q, m, iter.span));
        let usize_ty = Ty::Int(IntTy::Usize);
        let len = self.rvalue_temp(usize_ty.clone(), Rvalue::QueryLen(q));
        let i = self.new_local(usize_ty.clone(), None);
        self.assign(
            Place::local(i),
            Rvalue::Use(Self::int_const(usize_ty.clone(), 0)),
        );
        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let exit = self.new_block();
        self.goto(header);
        self.current = header;
        let more = self.rvalue_temp(
            Ty::Bool,
            Rvalue::Binary(BinaryOp::Lt, Operand::Copy(Place::local(i)), len),
        );
        self.terminate(Terminator::SwitchInt {
            discr: more,
            targets: vec![(0, exit)],
            otherwise: body_bb,
        });
        self.current = body_bb;
        for (item, name) in names.iter().enumerate() {
            if let Some(name) = name {
                let local = self.bind(name)?;
                let query_item = Rvalue::QueryItem {
                    query: q,
                    index: Operand::Copy(Place::local(i)),
                    item,
                    borrow,
                };
                if oxeon_types::is_entity(&items[item].1, self.res) {
                    // `Entity` items are copied out of the row.
                    let ty = items[item].1.clone();
                    let r = self.temp(Ty::Ref(false, Box::new(ty)));
                    self.assign(Place::local(r), query_item);
                    let mut row = Place::local(r);
                    row.projection.push(Projection::Deref);
                    self.assign_as(
                        Place::local(local),
                        Rvalue::Use(Operand::Copy(row)),
                        StatementKind::Binding,
                    );
                } else {
                    self.assign_as(Place::local(local), query_item, StatementKind::Binding);
                }
            }
        }
        self.loops.push(LoopScope {
            block: false,
            depth: self.drop_scopes.len(),
            label: label.map(|l| l.name.clone()),
            break_to: exit,
            continue_to: latch,
            result: None,
        });
        self.block(body)?;
        self.loops.pop();
        self.goto(latch);
        self.current = latch;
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
        Ok(Operand::unit())
    }
}
