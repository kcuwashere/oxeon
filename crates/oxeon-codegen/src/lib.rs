//! WebAssembly code generation, first slice.
//!
//! Pipeline position: **typed AST → `.wasm`**. Wasmtime then compiles the
//! module to native code at load time.
//!
//! Supported so far: free functions whose parameters and results are
//! integers, floats, `bool` or `char`, with `let`, assignment, arithmetic,
//! comparisons, short-circuit `&&`/`||`, `as` casts, `if`/`else`, `while`,
//! `loop` with `break` values and labels, `for` over ranges, calls,
//! `return` and constants. Every compiled function is exported by name.
//!
//! A function that needs anything else (structs, references, methods, ...)
//! is skipped with a note saying why, and so are functions that call it;
//! the rest of the module is still produced. Code generation works from the
//! typed AST for now; the MIR (for borrow checking and optimization) comes
//! later and will sit in between.
//!
//! Integer arithmetic wraps on overflow, like Rust's release builds.

use std::collections::{HashMap, HashSet};

use oxeon_diagnostics::Diagnostic;
use oxeon_syntax::ast::{self, BinaryOp, ExprKind, LitKind, PatKind, StmtKind, UnaryOp};
use oxeon_types::{DefId, DefKind, FloatTy, IntTy, Resolution, Ty, TypeckResults};
use wasm_encoder::{
    BlockType, CodeSection, ExportKind, ExportSection, Function, FunctionSection, Instruction as I,
    Module, TypeSection, ValType,
};

/// Emits an empty but valid WebAssembly module.
pub fn emit_empty_module() -> Vec<u8> {
    Module::new().finish()
}

/// The generated module.
pub struct Output {
    pub wasm: Vec<u8>,
    /// Names of the exported (compiled) functions.
    pub exports: Vec<String>,
    /// The exported functions' signatures, in source terms.
    pub functions: Vec<FunctionInfo>,
    /// Notes about functions that couldn't be compiled yet.
    pub notes: Vec<Diagnostic>,
}

/// An exported function, described with Oxeon types (`u32`, `bool`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionInfo {
    pub name: String,
    pub params: Vec<String>,
    /// `None` for functions that return `()`.
    pub result: Option<String>,
}

/// How a value is represented in WebAssembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scalar {
    /// Integers up to 32 bits, `char` and `bool`; `bits` is the source width.
    I32 {
        signed: bool,
        bits: u8,
    },
    I64 {
        signed: bool,
    },
    F32,
    F64,
}

impl Scalar {
    fn val_type(self) -> ValType {
        match self {
            Scalar::I32 { .. } => ValType::I32,
            Scalar::I64 { .. } => ValType::I64,
            Scalar::F32 => ValType::F32,
            Scalar::F64 => ValType::F64,
        }
    }

    fn is_float(self) -> bool {
        matches!(self, Scalar::F32 | Scalar::F64)
    }

    fn signed(self) -> bool {
        match self {
            Scalar::I32 { signed, .. } | Scalar::I64 { signed } => signed,
            Scalar::F32 | Scalar::F64 => true,
        }
    }
}

/// `Ok(None)` for types without a runtime value (`()` and `!`).
fn scalar(ty: &Ty, res: &Resolution) -> Result<Option<Scalar>> {
    Ok(Some(match ty {
        Ty::Int(i) => match i {
            IntTy::I8 => Scalar::I32 {
                signed: true,
                bits: 8,
            },
            IntTy::I16 => Scalar::I32 {
                signed: true,
                bits: 16,
            },
            IntTy::I32 | IntTy::Isize => Scalar::I32 {
                signed: true,
                bits: 32,
            },
            IntTy::U8 => Scalar::I32 {
                signed: false,
                bits: 8,
            },
            IntTy::U16 => Scalar::I32 {
                signed: false,
                bits: 16,
            },
            IntTy::U32 | IntTy::Usize => Scalar::I32 {
                signed: false,
                bits: 32,
            },
            IntTy::I64 => Scalar::I64 { signed: true },
            IntTy::U64 => Scalar::I64 { signed: false },
            IntTy::I128 | IntTy::U128 => return Err("uses 128-bit integers".to_owned()),
        },
        Ty::Bool => Scalar::I32 {
            signed: false,
            bits: 1,
        },
        Ty::Char => Scalar::I32 {
            signed: false,
            bits: 32,
        },
        Ty::Float(FloatTy::F32) => Scalar::F32,
        Ty::Float(FloatTy::F64) => Scalar::F64,
        Ty::Unit | Ty::Never => return Ok(None),
        Ty::Unknown => return Err("uses a type that isn't known yet".to_owned()),
        other => return Err(format!("uses `{}`", other.display(res))),
    }))
}

/// Generates a module from a type-checked file.
pub fn generate(file: &ast::SourceFile, res: &Resolution, types: &TypeckResults) -> Output {
    let mut candidates = Vec::new();
    collect_fns(&file.items, "", res, types, &mut candidates);
    let consts = collect_consts(&file.items, res);

    // Compile everything that looks compilable; drop functions that fail
    // (and, on the next round, their callers) until nothing changes.
    let mut skipped: HashMap<DefId, String> = HashMap::new();
    let (bodies, compiled) = loop {
        let live: Vec<&Candidate> = candidates
            .iter()
            .filter(|c| !skipped.contains_key(&c.def))
            .collect();
        let index: HashMap<DefId, u32> = live
            .iter()
            .enumerate()
            .map(|(i, c)| (c.def, i as u32))
            .collect();
        let mut bodies = Vec::new();
        let mut failed = false;
        for c in &live {
            match compile_fn(c, res, types, &index, &consts) {
                Ok(f) => bodies.push(f),
                Err(reason) => {
                    skipped.insert(c.def, reason);
                    failed = true;
                }
            }
        }
        if !failed {
            break (bodies, live);
        }
    };

    let mut module = Module::new();
    let mut type_section = TypeSection::new();
    let mut func_section = FunctionSection::new();
    let mut export_section = ExportSection::new();
    let mut code_section = CodeSection::new();
    let mut signatures: Vec<(Vec<ValType>, Vec<ValType>)> = Vec::new();
    for (i, (c, body)) in compiled.iter().zip(&bodies).enumerate() {
        let params: Vec<ValType> = c.params.iter().map(|s| s.val_type()).collect();
        let results: Vec<ValType> = c.ret.iter().map(|s| s.val_type()).collect();
        let type_index = match signatures
            .iter()
            .position(|(p, r)| *p == params && *r == results)
        {
            Some(t) => t,
            None => {
                type_section.ty().function(params.clone(), results.clone());
                signatures.push((params, results));
                signatures.len() - 1
            }
        };
        func_section.function(type_index as u32);
        export_section.export(&c.export_name, ExportKind::Func, i as u32);
        code_section.function(body);
    }
    module.section(&type_section);
    module.section(&func_section);
    module.section(&export_section);
    module.section(&code_section);

    let mut notes: Vec<Diagnostic> = candidates
        .iter()
        .filter_map(|c| {
            let reason = skipped.get(&c.def)?;
            Some(Diagnostic::note(
                format!(
                    "`{}` isn't compiled to WebAssembly yet: it {reason}",
                    c.export_name
                ),
                res.def(c.def).name_span,
            ))
        })
        .collect();
    notes.extend(unsupported_signatures(&file.items, res, types, &candidates));
    notes.sort_by_key(|d| d.span.start);
    let functions = compiled
        .iter()
        .map(|c| FunctionInfo {
            name: c.export_name.clone(),
            params: c.param_tys.iter().map(|t| t.display(res)).collect(),
            result: c.ret.map(|_| c.ret_ty.display(res)),
        })
        .collect();
    Output {
        wasm: module.finish(),
        exports: compiled.iter().map(|c| c.export_name.clone()).collect(),
        functions,
        notes,
    }
}

struct Candidate<'a> {
    def: DefId,
    export_name: String,
    item: &'a ast::FnItem,
    params: Vec<Scalar>,
    param_defs: Vec<DefId>,
    param_tys: Vec<Ty>,
    ret: Option<Scalar>,
    ret_ty: Ty,
}

/// Free functions (including in inline modules) with number-like
/// parameters and results.
fn collect_fns<'a>(
    items: &'a [ast::Item],
    prefix: &str,
    res: &Resolution,
    types: &TypeckResults,
    out: &mut Vec<Candidate<'a>>,
) {
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(f) => {
                if let Ok(c) = candidate(f, prefix, res, types) {
                    out.push(c);
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_fns(
                        items,
                        &format!("{prefix}{}::", m.name.name),
                        res,
                        types,
                        out,
                    );
                }
            }
            _ => {}
        }
    }
}

fn def_named(res: &Resolution, ident: &ast::Ident) -> Option<DefId> {
    res.defs
        .iter()
        .position(|d| d.name_span == ident.span && d.name == ident.name)
        .map(|i| DefId(i as u32))
}

fn candidate<'a>(
    f: &'a ast::FnItem,
    prefix: &str,
    res: &Resolution,
    types: &TypeckResults,
) -> Result<Candidate<'a>> {
    let def = def_named(res, &f.sig.name).ok_or("isn't resolved")?;
    if f.body.is_none()
        || f.sig.is_async
        || f.sig.self_param.is_some()
        || !f.sig.generics.params.is_empty()
    {
        return Err("is generic, async or a method".to_owned());
    }
    let mut params = Vec::new();
    let mut param_defs = Vec::new();
    let mut param_tys = Vec::new();
    for p in &f.sig.params {
        let PatKind::Ident {
            name, sub: None, ..
        } = &p.pat.kind
        else {
            return Err("takes a parameter pattern".to_owned());
        };
        let pdef = def_named(res, name).ok_or("has an unresolved parameter")?;
        let ty = types
            .binding_types
            .get(&pdef)
            .ok_or("has an untyped parameter")?;
        params.push(scalar(ty, res)?.ok_or("takes a `()` parameter")?);
        param_defs.push(pdef);
        param_tys.push(ty.clone());
    }
    let ret_ty = f.sig.ret.as_ref().map_or(Ty::Unit, written_type);
    let ret = scalar(&ret_ty, res)?;
    Ok(Candidate {
        def,
        export_name: format!("{prefix}{}", f.sig.name.name),
        item: f,
        params,
        param_defs,
        param_tys,
        ret,
        ret_ty,
    })
}

/// A written primitive type (the return types code generation supports).
fn written_type(ty: &ast::Ty) -> Ty {
    match &ty.kind {
        ast::TyKind::Tuple(ts) if ts.is_empty() => Ty::Unit,
        ast::TyKind::Never => Ty::Never,
        ast::TyKind::Path(p) if p.segments.len() == 1 && p.segments[0].args.is_none() => {
            match p.segments[0].ident.name.as_str() {
                "i8" => Ty::Int(IntTy::I8),
                "i16" => Ty::Int(IntTy::I16),
                "i32" => Ty::Int(IntTy::I32),
                "i64" => Ty::Int(IntTy::I64),
                "i128" => Ty::Int(IntTy::I128),
                "isize" => Ty::Int(IntTy::Isize),
                "u8" => Ty::Int(IntTy::U8),
                "u16" => Ty::Int(IntTy::U16),
                "u32" => Ty::Int(IntTy::U32),
                "u64" => Ty::Int(IntTy::U64),
                "u128" => Ty::Int(IntTy::U128),
                "usize" => Ty::Int(IntTy::Usize),
                "f32" => Ty::Float(FloatTy::F32),
                "f64" => Ty::Float(FloatTy::F64),
                "bool" => Ty::Bool,
                "char" => Ty::Char,
                _ => Ty::Unknown,
            }
        }
        _ => Ty::Unknown,
    }
}

/// Notes for functions skipped before compiling (methods, generics, ...).
fn unsupported_signatures(
    items: &[ast::Item],
    res: &Resolution,
    types: &TypeckResults,
    candidates: &[Candidate],
) -> Vec<Diagnostic> {
    let mut notes = Vec::new();
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(f) if f.body.is_some() => {
                let Some(def) = def_named(res, &f.sig.name) else {
                    continue;
                };
                if candidates.iter().any(|c| c.def == def) {
                    continue;
                }
                if let Err(reason) = candidate(f, "", res, types) {
                    notes.push(Diagnostic::note(
                        format!(
                            "`{}` isn't compiled to WebAssembly yet: it {reason}",
                            f.sig.name.name
                        ),
                        f.sig.name.span,
                    ));
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    notes.extend(unsupported_signatures(items, res, types, candidates));
                }
            }
            _ => {}
        }
    }
    notes
}

fn collect_consts<'a>(items: &'a [ast::Item], res: &Resolution) -> HashMap<DefId, &'a ast::Expr> {
    let mut out = HashMap::new();
    for item in items {
        match &item.kind {
            ast::ItemKind::Const(c) => {
                if let (Some(name), Some(value)) = (&c.name, &c.value)
                    && let Some(def) = def_named(res, name)
                {
                    out.insert(def, value);
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    out.extend(collect_consts(items, res));
                }
            }
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Function bodies
// ---------------------------------------------------------------------------

type Result<T> = std::result::Result<T, String>;

struct LoopFrame {
    label: Option<String>,
    /// Control depth of the block a `break` jumps out of.
    break_depth: u32,
    /// Control depth of the label a `continue` jumps to.
    continue_depth: u32,
}

struct FnGen<'g> {
    res: &'g Resolution,
    types: &'g TypeckResults,
    index: &'g HashMap<DefId, u32>,
    consts: &'g HashMap<DefId, &'g ast::Expr>,
    locals: HashMap<DefId, (u32, Scalar)>,
    next_local: u32,
    local_types: Vec<ValType>,
    code: Vec<I<'static>>,
    /// Number of enclosing `block`/`loop`/`if`s.
    depth: u32,
    loops: Vec<LoopFrame>,
    /// Constants being inlined, to stop runaway recursion.
    inlining: HashSet<DefId>,
}

fn compile_fn(
    c: &Candidate,
    res: &Resolution,
    types: &TypeckResults,
    index: &HashMap<DefId, u32>,
    consts: &HashMap<DefId, &ast::Expr>,
) -> Result<Function> {
    let mut g = FnGen {
        res,
        types,
        index,
        consts,
        locals: HashMap::new(),
        next_local: c.params.len() as u32,
        local_types: Vec::new(),
        code: Vec::new(),
        depth: 0,
        loops: Vec::new(),
        inlining: HashSet::new(),
    };
    for (i, (def, s)) in c.param_defs.iter().zip(&c.params).enumerate() {
        g.locals.insert(*def, (i as u32, *s));
    }
    let body = c.item.body.as_ref().expect("candidates have bodies");
    g.block(body)?;
    let mut f = Function::new_with_locals_types(g.local_types.clone());
    for instruction in &g.code {
        f.instruction(instruction);
    }
    f.instruction(&I::End);
    Ok(f)
}

impl FnGen<'_> {
    fn emit(&mut self, i: I<'static>) {
        self.code.push(i);
    }

    fn ty(&self, e: &ast::Expr) -> Result<Ty> {
        self.types
            .expr_types
            .get(&e.span)
            .cloned()
            .ok_or_else(|| "has an expression without a type".to_owned())
    }

    fn scalar_of(&self, e: &ast::Expr) -> Result<Option<Scalar>> {
        scalar(&self.ty(e)?, self.res)
    }

    fn new_local(&mut self, s: Scalar) -> u32 {
        self.local_types.push(s.val_type());
        self.next_local += 1;
        self.next_local - 1
    }

    fn block_type(s: Option<Scalar>) -> BlockType {
        s.map_or(BlockType::Empty, |s| BlockType::Result(s.val_type()))
    }

    // ---- Blocks and statements ----------------------------------------------

    /// Leaves the block's value (if any) on the stack.
    fn block(&mut self, b: &ast::Block) -> Result<()> {
        let tail = b.tail().map(|e| e.span);
        for stmt in &b.stmts {
            match &stmt.kind {
                StmtKind::Let(l) => self.let_stmt(l)?,
                StmtKind::Expr { expr, .. } if Some(expr.span) == tail => self.expr(expr)?,
                StmtKind::Expr { expr, .. } => {
                    self.expr(expr)?;
                    if self.scalar_of(expr)?.is_some() {
                        self.emit(I::Drop);
                    }
                }
                StmtKind::Item(_) | StmtKind::Empty => {}
            }
        }
        Ok(())
    }

    fn let_stmt(&mut self, l: &ast::LetStmt) -> Result<()> {
        if l.else_block.is_some() {
            return Err("uses `let ... else`".to_owned());
        }
        match &l.pat.kind {
            PatKind::Ident {
                name, sub: None, ..
            } => {
                let def = def_named(self.res, name).ok_or("has an unresolved variable")?;
                let ty = self
                    .types
                    .binding_types
                    .get(&def)
                    .ok_or("has an untyped variable")?;
                let Some(s) = scalar(ty, self.res)? else {
                    if let Some(init) = &l.init {
                        self.expr(init)?;
                    }
                    return Ok(());
                };
                let local = self.new_local(s);
                self.locals.insert(def, (local, s));
                if let Some(init) = &l.init {
                    self.expr(init)?;
                    self.emit(I::LocalSet(local));
                }
                Ok(())
            }
            PatKind::Wild => {
                if let Some(init) = &l.init {
                    self.expr(init)?;
                    if self.scalar_of(init)?.is_some() {
                        self.emit(I::Drop);
                    }
                }
                Ok(())
            }
            _ => Err("uses a `let` pattern".to_owned()),
        }
    }

    // ---- Expressions ---------------------------------------------------------

    /// Emits code that leaves the expression's value on the stack (nothing
    /// for `()`), followed by `unreachable` if it never finishes.
    fn expr(&mut self, e: &ast::Expr) -> Result<()> {
        self.expr_inner(e)?;
        if matches!(self.ty(e)?, Ty::Never) {
            self.emit(I::Unreachable);
        }
        Ok(())
    }

    fn expr_inner(&mut self, e: &ast::Expr) -> Result<()> {
        match &e.kind {
            ExprKind::Lit(lit) => self.lit(lit, e),
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Path(path) => self.path(path),
            ExprKind::Unary { op, expr } => self.unary(*op, expr),
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs),
            ExprKind::Assign { lhs, rhs } => {
                let (local, _) = self.place(lhs)?;
                self.expr(rhs)?;
                self.emit(I::LocalSet(local));
                Ok(())
            }
            ExprKind::AssignOp { op, lhs, rhs } => {
                let (local, s) = self.place(lhs)?;
                self.emit(I::LocalGet(local));
                self.expr(rhs)?;
                self.arith(*op, s, self.scalar_of(rhs)?)?;
                self.emit(I::LocalSet(local));
                Ok(())
            }
            ExprKind::Cast { expr, .. } => {
                let from = self.scalar_of(expr)?.ok_or("casts `()`")?;
                let to = self.scalar_of(e)?.ok_or("casts to `()`")?;
                self.expr(expr)?;
                self.cast(from, to);
                Ok(())
            }
            ExprKind::Call { func, args } => {
                let ExprKind::Path(path) = &func.kind else {
                    return Err("calls something that isn't a function name".to_owned());
                };
                let def = self
                    .path_def(path)
                    .ok_or("calls a function that isn't defined in this file")?;
                let Some(&index) = self.index.get(&def) else {
                    return Err(format!(
                        "calls `{}`, which isn't compiled yet",
                        self.res.def(def).name
                    ));
                };
                for a in args {
                    self.expr(a)?;
                }
                self.emit(I::Call(index));
                Ok(())
            }
            ExprKind::Block { label: None, block }
            | ExprKind::Unsafe(block)
            | ExprKind::Const(block) => {
                let s = self.scalar_of(e)?;
                self.emit(I::Block(Self::block_type(s)));
                self.depth += 1;
                self.block(block)?;
                self.depth -= 1;
                self.emit(I::End);
                Ok(())
            }
            ExprKind::If { cond, then, else_ } => {
                if matches!(cond.kind, ExprKind::Let { .. }) {
                    return Err("uses `if let`".to_owned());
                }
                self.expr(cond)?;
                let s = self.scalar_of(e)?;
                self.emit(I::If(Self::block_type(s)));
                self.depth += 1;
                self.block(then)?;
                if let Some(else_) = else_ {
                    self.emit(I::Else);
                    self.expr(else_)?;
                }
                self.depth -= 1;
                self.emit(I::End);
                Ok(())
            }
            ExprKind::While { label, cond, body } => {
                if matches!(cond.kind, ExprKind::Let { .. }) {
                    return Err("uses `while let`".to_owned());
                }
                // block $break { loop $continue { if !cond { br $break } body; br $continue } }
                self.emit(I::Block(BlockType::Empty));
                self.depth += 1;
                let break_depth = self.depth;
                self.emit(I::Loop(BlockType::Empty));
                self.depth += 1;
                let continue_depth = self.depth;
                self.expr(cond)?;
                self.emit(I::I32Eqz);
                self.emit(I::BrIf(self.depth - break_depth));
                self.loops.push(LoopFrame {
                    label: label.as_ref().map(|l| l.name.clone()),
                    break_depth,
                    continue_depth,
                });
                self.block(body)?;
                self.loops.pop();
                self.emit(I::Br(self.depth - continue_depth));
                self.depth -= 2;
                self.emit(I::End);
                self.emit(I::End);
                Ok(())
            }
            ExprKind::Loop { label, body } => {
                // block $break (result) { loop $continue { body; br $continue } }
                let s = self.scalar_of(e)?;
                self.emit(I::Block(Self::block_type(s)));
                self.depth += 1;
                let break_depth = self.depth;
                self.emit(I::Loop(BlockType::Empty));
                self.depth += 1;
                let continue_depth = self.depth;
                self.loops.push(LoopFrame {
                    label: label.as_ref().map(|l| l.name.clone()),
                    break_depth,
                    continue_depth,
                });
                self.block(body)?;
                self.loops.pop();
                self.emit(I::Br(self.depth - continue_depth));
                self.depth -= 2;
                self.emit(I::End);
                // The `loop` never falls through (its body always branches
                // back), but the validator needs telling before the
                // enclosing block expects a `break` value.
                self.emit(I::Unreachable);
                self.emit(I::End);
                Ok(())
            }
            ExprKind::For {
                label,
                pat,
                iter,
                body,
            } => self.for_range(label.as_ref(), pat, iter, body),
            ExprKind::Break { label, value } => {
                let frame = self.frame(label.as_ref())?;
                let target = self.loops[frame].break_depth;
                if let Some(v) = value {
                    self.expr(v)?;
                }
                self.emit(I::Br(self.depth - target));
                Ok(())
            }
            ExprKind::Continue { label } => {
                let frame = self.frame(label.as_ref())?;
                let target = self.loops[frame].continue_depth;
                self.emit(I::Br(self.depth - target));
                Ok(())
            }
            ExprKind::Return(value) => {
                if let Some(v) = value {
                    self.expr(v)?;
                }
                self.emit(I::Return);
                Ok(())
            }
            ExprKind::Block { label: Some(_), .. } => Err("uses a labeled block".to_owned()),
            ExprKind::Struct { .. } => Err("builds a struct".to_owned()),
            ExprKind::Field { .. } => Err("reads a field".to_owned()),
            ExprKind::MethodCall { .. } => Err("calls a method".to_owned()),
            ExprKind::Index { .. } => Err("indexes an array or slice".to_owned()),
            ExprKind::Ref { .. } => Err("takes a reference".to_owned()),
            ExprKind::Match { .. } => Err("uses `match`".to_owned()),
            ExprKind::Closure(_) => Err("uses a closure".to_owned()),
            ExprKind::MacroCall(m) => Err(format!(
                "calls the macro `{}!`",
                m.path.segments.last().map_or("", |s| s.ident.name.as_str())
            )),
            ExprKind::Tuple(_) | ExprKind::Array(_) | ExprKind::ArrayRepeat { .. } => {
                Err("builds a tuple or array".to_owned())
            }
            ExprKind::Range { .. } => Err("uses a range outside a `for` loop".to_owned()),
            ExprKind::Let { .. } => Err("uses `let` in a condition".to_owned()),
            ExprKind::Try(_) => Err("uses `?`".to_owned()),
            ExprKind::Await(_) | ExprKind::Async { .. } => Err("uses `async`".to_owned()),
        }
    }

    fn frame(&self, label: Option<&ast::Lifetime>) -> Result<usize> {
        match label {
            Some(l) => self
                .loops
                .iter()
                .rposition(|f| f.label.as_deref() == Some(l.name.as_str())),
            None => self.loops.len().checked_sub(1),
        }
        .ok_or_else(|| "breaks out of something that isn't a loop".to_owned())
    }

    fn path_def(&self, path: &ast::Path) -> Option<DefId> {
        let last = path.segments.last()?;
        let def = self.res.def_at(last.ident.span.start)?;
        self.res
            .references
            .iter()
            .any(|r| r.span.start == last.ident.span.start && r.def == def)
            .then_some(def)
    }

    fn path(&mut self, path: &ast::Path) -> Result<()> {
        let def = self
            .path_def(path)
            .ok_or("uses a name from outside this file")?;
        match self.res.def(def).kind {
            DefKind::Local | DefKind::Param => {
                let (local, _) = *self
                    .locals
                    .get(&def)
                    .ok_or("uses a variable it can't store")?;
                self.emit(I::LocalGet(local));
                Ok(())
            }
            DefKind::Const => {
                let value = *self
                    .consts
                    .get(&def)
                    .ok_or("uses a constant without a value")?;
                if !self.inlining.insert(def) {
                    return Err("uses a constant that refers to itself".to_owned());
                }
                let result = self.expr(value);
                self.inlining.remove(&def);
                result
            }
            _ => Err(format!("uses `{}` as a value", self.res.def(def).name)),
        }
    }

    /// The local an assignment writes to.
    fn place(&self, e: &ast::Expr) -> Result<(u32, Scalar)> {
        if let ExprKind::Path(path) = &e.kind
            && let Some(def) = self.path_def(path)
            && let Some(&local) = self.locals.get(&def)
        {
            return Ok(local);
        }
        Err("assigns to something other than a variable".to_owned())
    }

    fn lit(&mut self, lit: &ast::Lit, e: &ast::Expr) -> Result<()> {
        let s = self.scalar_of(e)?.ok_or("has a `()` literal")?;
        match lit.kind {
            LitKind::Bool => self.emit(I::I32Const(i32::from(lit.text == "true"))),
            LitKind::Char => {
                let c = unescape_char(&lit.text).ok_or("uses a character literal it can't read")?;
                self.emit(I::I32Const(c as i32));
            }
            LitKind::Int | LitKind::Byte => {
                let v = if lit.kind == LitKind::Byte {
                    u128::from(
                        unescape_char(lit.text.trim_start_matches('b'))
                            .ok_or("uses a byte literal it can't read")?
                            as u32,
                    )
                } else {
                    parse_int(&lit.text).ok_or("uses an integer literal it can't read")?
                };
                match s {
                    Scalar::I32 { .. } => self.emit(I::I32Const(v as u32 as i32)),
                    Scalar::I64 { .. } => self.emit(I::I64Const(v as u64 as i64)),
                    Scalar::F32 => self.emit(I::F32Const((v as f32).into())),
                    Scalar::F64 => self.emit(I::F64Const((v as f64).into())),
                }
            }
            LitKind::Float => {
                let digits: String = lit
                    .text
                    .trim_end_matches("f32")
                    .trim_end_matches("f64")
                    .replace('_', "");
                let v: f64 = digits
                    .parse()
                    .map_err(|_| "uses a float literal it can't read")?;
                match s {
                    Scalar::F32 => self.emit(I::F32Const((v as f32).into())),
                    Scalar::F64 => self.emit(I::F64Const(v.into())),
                    _ => return Err("uses a float literal as an integer".to_owned()),
                }
            }
            LitKind::Str | LitKind::ByteStr => return Err("uses a string".to_owned()),
        }
        Ok(())
    }

    fn unary(&mut self, op: UnaryOp, operand: &ast::Expr) -> Result<()> {
        let s = self.scalar_of(operand)?.ok_or("negates `()`")?;
        match op {
            UnaryOp::Neg => match s {
                Scalar::F32 => {
                    self.expr(operand)?;
                    self.emit(I::F32Neg);
                }
                Scalar::F64 => {
                    self.expr(operand)?;
                    self.emit(I::F64Neg);
                }
                Scalar::I32 { .. } => {
                    self.emit(I::I32Const(0));
                    self.expr(operand)?;
                    self.emit(I::I32Sub);
                    self.normalize(s);
                }
                Scalar::I64 { .. } => {
                    self.emit(I::I64Const(0));
                    self.expr(operand)?;
                    self.emit(I::I64Sub);
                }
            },
            UnaryOp::Not => {
                self.expr(operand)?;
                match s {
                    Scalar::I32 { bits: 1, .. } => self.emit(I::I32Eqz),
                    Scalar::I32 { .. } => {
                        self.emit(I::I32Const(-1));
                        self.emit(I::I32Xor);
                        self.normalize(s);
                    }
                    Scalar::I64 { .. } => {
                        self.emit(I::I64Const(-1));
                        self.emit(I::I64Xor);
                    }
                    _ => return Err("uses `!` on a float".to_owned()),
                }
            }
            UnaryOp::Deref => return Err("dereferences a pointer".to_owned()),
        }
        Ok(())
    }

    fn binary(&mut self, op: BinaryOp, lhs: &ast::Expr, rhs: &ast::Expr) -> Result<()> {
        match op {
            // Short-circuit: the right side only runs when it matters.
            BinaryOp::And | BinaryOp::Or => {
                self.expr(lhs)?;
                self.emit(I::If(BlockType::Result(ValType::I32)));
                self.depth += 1;
                if op == BinaryOp::And {
                    self.expr(rhs)?;
                    self.emit(I::Else);
                    self.emit(I::I32Const(0));
                } else {
                    self.emit(I::I32Const(1));
                    self.emit(I::Else);
                    self.expr(rhs)?;
                }
                self.depth -= 1;
                self.emit(I::End);
                Ok(())
            }
            _ => {
                let s = self.scalar_of(lhs)?.ok_or("does arithmetic on `()`")?;
                self.expr(lhs)?;
                self.expr(rhs)?;
                self.arith(op, s, self.scalar_of(rhs)?)
            }
        }
    }

    /// The operator for two operands on the stack, both of type `s` (the
    /// right side of a shift may differ, as `rhs`).
    fn arith(&mut self, op: BinaryOp, s: Scalar, rhs: Option<Scalar>) -> Result<()> {
        use BinaryOp::*;
        if matches!(op, Shl | Shr)
            && let Some(r) = rhs
            && r.val_type() != s.val_type()
        {
            match (s.val_type(), r.val_type()) {
                (ValType::I64, ValType::I32) => self.emit(I::I64ExtendI32U),
                (ValType::I32, ValType::I64) => self.emit(I::I32WrapI64),
                _ => return Err("shifts by a float".to_owned()),
            }
        }
        let signed = s.signed();
        let i = match (s, op) {
            (Scalar::I32 { .. }, Add) => I::I32Add,
            (Scalar::I32 { .. }, Sub) => I::I32Sub,
            (Scalar::I32 { .. }, Mul) => I::I32Mul,
            (Scalar::I32 { .. }, Div) => {
                if signed {
                    I::I32DivS
                } else {
                    I::I32DivU
                }
            }
            (Scalar::I32 { .. }, Rem) => {
                if signed {
                    I::I32RemS
                } else {
                    I::I32RemU
                }
            }
            (Scalar::I32 { .. }, BitAnd) => I::I32And,
            (Scalar::I32 { .. }, BitOr) => I::I32Or,
            (Scalar::I32 { .. }, BitXor) => I::I32Xor,
            (Scalar::I32 { .. }, Shl) => I::I32Shl,
            (Scalar::I32 { .. }, Shr) => {
                if signed {
                    I::I32ShrS
                } else {
                    I::I32ShrU
                }
            }
            (Scalar::I32 { .. }, Eq) => I::I32Eq,
            (Scalar::I32 { .. }, Ne) => I::I32Ne,
            (Scalar::I32 { .. }, Lt) => {
                if signed {
                    I::I32LtS
                } else {
                    I::I32LtU
                }
            }
            (Scalar::I32 { .. }, Le) => {
                if signed {
                    I::I32LeS
                } else {
                    I::I32LeU
                }
            }
            (Scalar::I32 { .. }, Gt) => {
                if signed {
                    I::I32GtS
                } else {
                    I::I32GtU
                }
            }
            (Scalar::I32 { .. }, Ge) => {
                if signed {
                    I::I32GeS
                } else {
                    I::I32GeU
                }
            }
            (Scalar::I64 { .. }, Add) => I::I64Add,
            (Scalar::I64 { .. }, Sub) => I::I64Sub,
            (Scalar::I64 { .. }, Mul) => I::I64Mul,
            (Scalar::I64 { .. }, Div) => {
                if signed {
                    I::I64DivS
                } else {
                    I::I64DivU
                }
            }
            (Scalar::I64 { .. }, Rem) => {
                if signed {
                    I::I64RemS
                } else {
                    I::I64RemU
                }
            }
            (Scalar::I64 { .. }, BitAnd) => I::I64And,
            (Scalar::I64 { .. }, BitOr) => I::I64Or,
            (Scalar::I64 { .. }, BitXor) => I::I64Xor,
            (Scalar::I64 { .. }, Shl) => I::I64Shl,
            (Scalar::I64 { .. }, Shr) => {
                if signed {
                    I::I64ShrS
                } else {
                    I::I64ShrU
                }
            }
            (Scalar::I64 { .. }, Eq) => I::I64Eq,
            (Scalar::I64 { .. }, Ne) => I::I64Ne,
            (Scalar::I64 { .. }, Lt) => {
                if signed {
                    I::I64LtS
                } else {
                    I::I64LtU
                }
            }
            (Scalar::I64 { .. }, Le) => {
                if signed {
                    I::I64LeS
                } else {
                    I::I64LeU
                }
            }
            (Scalar::I64 { .. }, Gt) => {
                if signed {
                    I::I64GtS
                } else {
                    I::I64GtU
                }
            }
            (Scalar::I64 { .. }, Ge) => {
                if signed {
                    I::I64GeS
                } else {
                    I::I64GeU
                }
            }
            (Scalar::F32, Add) => I::F32Add,
            (Scalar::F32, Sub) => I::F32Sub,
            (Scalar::F32, Mul) => I::F32Mul,
            (Scalar::F32, Div) => I::F32Div,
            (Scalar::F32, Eq) => I::F32Eq,
            (Scalar::F32, Ne) => I::F32Ne,
            (Scalar::F32, Lt) => I::F32Lt,
            (Scalar::F32, Le) => I::F32Le,
            (Scalar::F32, Gt) => I::F32Gt,
            (Scalar::F32, Ge) => I::F32Ge,
            (Scalar::F64, Add) => I::F64Add,
            (Scalar::F64, Sub) => I::F64Sub,
            (Scalar::F64, Mul) => I::F64Mul,
            (Scalar::F64, Div) => I::F64Div,
            (Scalar::F64, Eq) => I::F64Eq,
            (Scalar::F64, Ne) => I::F64Ne,
            (Scalar::F64, Lt) => I::F64Lt,
            (Scalar::F64, Le) => I::F64Le,
            (Scalar::F64, Gt) => I::F64Gt,
            (Scalar::F64, Ge) => I::F64Ge,
            _ => {
                return Err(format!(
                    "uses an operator on `{}` it can't compile yet",
                    scalar_name(s)
                ));
            }
        };
        self.emit(i);
        if matches!(op, Add | Sub | Mul | Shl) {
            self.normalize(s);
        }
        Ok(())
    }

    /// Keeps 8- and 16-bit integers in range after arithmetic: they live in
    /// 32-bit WebAssembly values and wrap like Rust's release builds.
    fn normalize(&mut self, s: Scalar) {
        match s {
            Scalar::I32 {
                signed: true,
                bits: 8,
            } => self.emit(I::I32Extend8S),
            Scalar::I32 {
                signed: true,
                bits: 16,
            } => self.emit(I::I32Extend16S),
            Scalar::I32 {
                signed: false,
                bits: 8,
            } => {
                self.emit(I::I32Const(0xFF));
                self.emit(I::I32And);
            }
            Scalar::I32 {
                signed: false,
                bits: 16,
            } => {
                self.emit(I::I32Const(0xFFFF));
                self.emit(I::I32And);
            }
            _ => {}
        }
    }

    /// `as` conversions; floats to integers saturate, like Rust's.
    fn cast(&mut self, from: Scalar, to: Scalar) {
        use Scalar::*;
        match (from, to) {
            (I32 { .. }, I32 { .. }) => {}
            (I64 { .. }, I64 { .. }) | (F32, F32) | (F64, F64) => {}
            (I32 { signed, .. }, I64 { .. }) => self.emit(if signed {
                I::I64ExtendI32S
            } else {
                I::I64ExtendI32U
            }),
            (I64 { .. }, I32 { .. }) => self.emit(I::I32WrapI64),
            (I32 { signed, .. }, F32) => self.emit(if signed {
                I::F32ConvertI32S
            } else {
                I::F32ConvertI32U
            }),
            (I32 { signed, .. }, F64) => self.emit(if signed {
                I::F64ConvertI32S
            } else {
                I::F64ConvertI32U
            }),
            (I64 { signed }, F32) => self.emit(if signed {
                I::F32ConvertI64S
            } else {
                I::F32ConvertI64U
            }),
            (I64 { signed }, F64) => self.emit(if signed {
                I::F64ConvertI64S
            } else {
                I::F64ConvertI64U
            }),
            (F32, I32 { signed, .. }) => self.emit(if signed {
                I::I32TruncSatF32S
            } else {
                I::I32TruncSatF32U
            }),
            (F64, I32 { signed, .. }) => self.emit(if signed {
                I::I32TruncSatF64S
            } else {
                I::I32TruncSatF64U
            }),
            (F32, I64 { signed }) => self.emit(if signed {
                I::I64TruncSatF32S
            } else {
                I::I64TruncSatF32U
            }),
            (F64, I64 { signed }) => self.emit(if signed {
                I::I64TruncSatF64S
            } else {
                I::I64TruncSatF64U
            }),
            (F32, F64) => self.emit(I::F64PromoteF32),
            (F64, F32) => self.emit(I::F32DemoteF64),
        }
        if matches!(to, I32 { bits: 8 | 16, .. }) {
            self.normalize(to);
        }
    }

    /// `for i in a..b` and `for i in a..=b` over integers.
    fn for_range(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Result<()> {
        let ExprKind::Range {
            start: Some(start),
            end: Some(end),
            inclusive,
        } = &iter.kind
        else {
            return Err("uses a `for` loop over something other than a range".to_owned());
        };
        let PatKind::Ident {
            name, sub: None, ..
        } = &pat.kind
        else {
            return Err("uses a pattern in a `for` loop".to_owned());
        };
        let def = def_named(self.res, name).ok_or("has an unresolved loop variable")?;
        let s = scalar(
            self.types
                .binding_types
                .get(&def)
                .ok_or("has an untyped loop variable")?,
            self.res,
        )?
        .ok_or("loops over `()`")?;
        if s.is_float() {
            return Err("loops over floats".to_owned());
        }
        let i = self.new_local(s);
        let limit = self.new_local(s);
        self.locals.insert(def, (i, s));
        self.expr(start)?;
        self.emit(I::LocalSet(i));
        self.expr(end)?;
        self.emit(I::LocalSet(limit));
        // block $break { loop $top { if i >= limit { br $break }
        //   block $continue { body } i += 1; br $top } }
        self.emit(I::Block(BlockType::Empty));
        self.depth += 1;
        let break_depth = self.depth;
        self.emit(I::Loop(BlockType::Empty));
        self.depth += 1;
        let top = self.depth;
        self.emit(I::LocalGet(i));
        self.emit(I::LocalGet(limit));
        let past_end = if *inclusive {
            BinaryOp::Gt
        } else {
            BinaryOp::Ge
        };
        self.arith(past_end, s, None)?;
        self.emit(I::BrIf(self.depth - break_depth));
        self.emit(I::Block(BlockType::Empty));
        self.depth += 1;
        let continue_depth = self.depth;
        self.loops.push(LoopFrame {
            label: label.map(|l| l.name.clone()),
            break_depth,
            continue_depth,
        });
        self.block(body)?;
        self.loops.pop();
        self.depth -= 1;
        self.emit(I::End);
        // An inclusive range stops before stepping past its end, so
        // `0..=u32::MAX` doesn't wrap around forever.
        if *inclusive {
            self.emit(I::LocalGet(i));
            self.emit(I::LocalGet(limit));
            self.arith(BinaryOp::Eq, s, None)?;
            self.emit(I::BrIf(self.depth - break_depth));
        }
        self.emit(I::LocalGet(i));
        match s {
            Scalar::I64 { .. } => self.emit(I::I64Const(1)),
            _ => self.emit(I::I32Const(1)),
        }
        self.arith(BinaryOp::Add, s, None)?;
        self.emit(I::LocalSet(i));
        self.emit(I::Br(self.depth - top));
        self.depth -= 2;
        self.emit(I::End);
        self.emit(I::End);
        Ok(())
    }
}

fn scalar_name(s: Scalar) -> &'static str {
    match s {
        Scalar::I32 { bits: 1, .. } => "bool",
        Scalar::I32 { .. } | Scalar::I64 { .. } => "an integer",
        Scalar::F32 => "f32",
        Scalar::F64 => "f64",
    }
}

/// Parses an integer literal: underscores, `0x`/`0o`/`0b` prefixes and a
/// type suffix are allowed.
fn parse_int(text: &str) -> Option<u128> {
    let text = text.replace('_', "");
    let (digits, radix) = match text.get(..2) {
        Some("0x") => (&text[2..], 16),
        Some("0o") => (&text[2..], 8),
        Some("0b") => (&text[2..], 2),
        _ => (&text[..], 10),
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    u128::from_str_radix(&digits[..end], radix).ok()
}

/// The value of a character literal like `'a'`, `'\n'` or `'\u{1F600}'`.
fn unescape_char(text: &str) -> Option<char> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    let mut chars = inner.chars();
    match chars.next()? {
        '\\' => match chars.next()? {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            '0' => Some('\0'),
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '"' => Some('"'),
            'x' => u32::from_str_radix(chars.as_str(), 16)
                .ok()
                .and_then(char::from_u32),
            'u' => {
                let hex = chars.as_str().strip_prefix('{')?.strip_suffix('}')?;
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            }
            _ => None,
        },
        c => Some(c),
    }
}

#[cfg(test)]
mod tests;
