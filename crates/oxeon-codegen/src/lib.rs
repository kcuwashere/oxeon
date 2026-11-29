//! WebAssembly code generation.
//!
//! Pipeline position: **typed AST → `.wasm`**. Wasmtime then compiles the
//! module to native code at load time.
//!
//! Supported so far:
//! - integers, floats, `bool` and `char`, with `let`, assignment,
//!   arithmetic (wrapping, like Rust's release builds), comparisons,
//!   short-circuit `&&`/`||`, `as` casts, `if`/`else`, `while`, `loop` with
//!   `break` values and labels, `for` over ranges, calls, `return` and
//!   constants;
//! - structs whose fields are all numbers: they get a fixed memory
//!   [`Layout`], references to them are pointers into the module's memory,
//!   and fields are read and written through them;
//! - `&self`/`&mut self` methods on such structs;
//! - Bevy systems: functions taking only `Res`, `ResMut` and `Query`
//!   parameters, described by [`SystemInfo`] so the host can call them.
//!
//! A function that needs anything else is skipped with a note saying why,
//! and so are functions that call it; the rest of the module is still
//! produced. Code generation works from the typed AST for now; the MIR (for
//! borrow checking and optimization) will sit in between later.
//!
//! # System calling convention
//!
//! The module exports its memory as `memory`. Before calling a system, the
//! host copies the data into that memory and passes, for each parameter in
//! order:
//! - `Res<T>` / `ResMut<T>`: one `i32`, a pointer to a `T`;
//! - `Query<..>`: two `i32`s, a pointer to the first row and the row
//!   count. Each row holds the query's components at the offsets in
//!   [`SystemParam::Query`].
//!
//! Afterwards the host copies back what the system may have changed
//! (`ResMut`, and `&mut` query components).

use std::collections::{HashMap, HashSet};

use oxeon_diagnostics::Diagnostic;
use oxeon_syntax::ast::{self, BinaryOp, ExprKind, LitKind, PatKind, StmtKind, UnaryOp};
use oxeon_types::{DefId, DefKind, FloatTy, IntTy, Resolution, Ty, TypeckResults};
use wasm_encoder::{
    BlockType, CodeSection, ExportKind, ExportSection, Function, FunctionSection, Instruction as I,
    MemArg, MemorySection, MemoryType, Module, TypeSection, ValType,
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
    /// The Bevy systems among the exported functions.
    pub systems: Vec<SystemInfo>,
    /// Memory layouts of the structs the module uses.
    pub layouts: Vec<Layout>,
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

/// How a struct is laid out in memory: fields in declaration order, each
/// aligned to its own size. Shared with the host, which copies components
/// in and out using it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub name: String,
    pub size: u32,
    pub align: u32,
    pub fields: Vec<FieldLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLayout {
    /// The field's name, or its index (`"0"`) in a tuple struct.
    pub name: String,
    /// `f32`, `u8`, `bool`, ...
    pub ty: String,
    pub offset: u32,
}

/// A Bevy system the module exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemInfo {
    /// The exported function.
    pub name: String,
    /// The schedule the mod's `plugin` function adds it to (`Update`,
    /// `Startup`, ...). `None` if `plugin` doesn't add it.
    pub schedule: Option<String>,
    pub params: Vec<SystemParam>,
}

/// One system parameter and how its data is passed (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemParam {
    Res {
        ty: String,
        mutable: bool,
    },
    Query {
        row_size: u32,
        components: Vec<QueryComponent>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryComponent {
    pub ty: String,
    pub mutable: bool,
    /// Where the component starts within a row.
    pub offset: u32,
}

/// How a value is represented in WebAssembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scalar {
    /// Integers up to 32 bits, `char`, `bool` and pointers; `bits` is the
    /// source width.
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

/// A pointer into the module's memory.
const POINTER: Scalar = Scalar::I32 {
    signed: false,
    bits: 32,
};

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

    /// Size in memory, in bytes.
    fn size(self) -> u32 {
        match self {
            Scalar::I32 { bits: 1 | 8, .. } => 1,
            Scalar::I32 { bits: 16, .. } => 2,
            Scalar::I32 { .. } | Scalar::F32 => 4,
            Scalar::I64 { .. } | Scalar::F64 => 8,
        }
    }
}

type Layouts = HashMap<DefId, Layout>;

/// `Ok(None)` for types without a runtime value (`()` and `!`).
fn scalar(ty: &Ty, res: &Resolution, layouts: &Layouts) -> Result<Option<Scalar>> {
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
        Ty::Ref(_, inner) if matches!(inner.as_ref(), Ty::Adt(d) if layouts.contains_key(d)) => {
            POINTER
        }
        Ty::Unit | Ty::Never => return Ok(None),
        Ty::Unknown => return Err("uses a type that isn't known yet".to_owned()),
        other => return Err(format!("uses `{}`", other.display(res))),
    }))
}

fn align_to(offset: u32, align: u32) -> u32 {
    offset.div_ceil(align.max(1)) * align.max(1)
}

/// Generates a module from a type-checked file.
pub fn generate(file: &ast::SourceFile, res: &Resolution, types: &TypeckResults) -> Output {
    let mut layouts = Layouts::new();
    collect_layouts(&file.items, res, &mut layouts);
    let mut candidates = Vec::new();
    collect_fns(&file.items, "", res, types, &layouts, &mut candidates);
    let consts = collect_consts(&file.items, res);
    let schedules = schedules(&file.items, res);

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
            match compile_fn(c, res, types, &index, &consts, &layouts) {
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
    let mut memory_section = MemorySection::new();
    let mut export_section = ExportSection::new();
    let mut code_section = CodeSection::new();
    let mut signatures: Vec<(Vec<ValType>, Vec<ValType>)> = Vec::new();
    for (i, (c, body)) in compiled.iter().zip(&bodies).enumerate() {
        let params = c.wasm_params();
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
    // One page to start with; the host grows it when it needs more room.
    memory_section.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    export_section.export("memory", ExportKind::Memory, 0);
    module.section(&type_section);
    module.section(&func_section);
    module.section(&memory_section);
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
    notes.extend(unsupported_signatures(
        &file.items,
        res,
        types,
        &layouts,
        &candidates,
    ));

    let mut systems = Vec::new();
    for c in &compiled {
        let Some(params) = &c.system else { continue };
        let schedule = match &schedules {
            Some(map) => map.get(&c.export_name).cloned(),
            None => Some("Update".to_owned()),
        };
        if schedule.is_none() {
            notes.push(Diagnostic::note(
                format!(
                    "`{}` is a system, but `plugin` doesn't add it to a schedule, so it won't run",
                    c.export_name
                ),
                res.def(c.def).name_span,
            ));
        }
        systems.push(SystemInfo {
            name: c.export_name.clone(),
            schedule,
            params: params.clone(),
        });
    }
    notes.sort_by_key(|d| d.span.start);

    let functions = compiled
        .iter()
        .map(|c| FunctionInfo {
            name: c.export_name.clone(),
            params: c.param_tys.iter().map(|t| t.display(res)).collect(),
            result: c.ret.map(|_| c.ret_ty.display(res)),
        })
        .collect();
    let mut layouts: Vec<Layout> = layouts.into_values().collect();
    layouts.sort_by(|a, b| a.name.cmp(&b.name));
    Output {
        wasm: module.finish(),
        exports: compiled.iter().map(|c| c.export_name.clone()).collect(),
        functions,
        systems,
        layouts,
        notes,
    }
}

/// Memory layouts for structs (including unit structs) whose fields are all
/// numbers, `bool` or `char`.
fn collect_layouts(items: &[ast::Item], res: &Resolution, out: &mut Layouts) {
    let none = Layouts::new();
    for item in items {
        match &item.kind {
            ast::ItemKind::Struct(s) => {
                let Some(def) = def_named(res, &s.name) else {
                    continue;
                };
                let fields: Vec<(String, &ast::Ty)> = match &s.fields {
                    ast::VariantData::Named(fs) => fs
                        .iter()
                        .filter_map(|f| Some((f.name.as_ref()?.name.clone(), &f.ty)))
                        .collect(),
                    ast::VariantData::Tuple(fs) => fs
                        .iter()
                        .enumerate()
                        .map(|(i, f)| (i.to_string(), &f.ty))
                        .collect(),
                    ast::VariantData::Unit => Vec::new(),
                };
                let mut layout = Layout {
                    name: s.name.name.clone(),
                    size: 0,
                    align: 1,
                    fields: Vec::new(),
                };
                let mut ok = true;
                for (name, ty) in fields {
                    let written = written_type(ty);
                    match scalar(&written, res, &none) {
                        Ok(Some(s)) => {
                            let offset = align_to(layout.size, s.size());
                            layout.fields.push(FieldLayout {
                                name,
                                ty: written.display(res),
                                offset,
                            });
                            layout.size = offset + s.size();
                            layout.align = layout.align.max(s.size());
                        }
                        _ => ok = false,
                    }
                }
                layout.size = align_to(layout.size, layout.align);
                if ok {
                    out.insert(def, layout);
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_layouts(items, res, out);
                }
            }
            _ => {}
        }
    }
}

/// How a parameter arrives.
#[derive(Clone)]
enum ParamRepr {
    Value(Scalar),
    /// Two `i32`s: rows pointer and row count.
    Query(QueryLocal),
}

#[derive(Clone)]
struct QueryLocal {
    /// Each item's struct and whether it's borrowed mutably.
    items: Vec<(bool, DefId)>,
    offsets: Vec<u32>,
    row_size: u32,
}

struct Candidate<'a> {
    def: DefId,
    export_name: String,
    item: &'a ast::FnItem,
    /// Including `self`.
    params: Vec<(DefId, ParamRepr)>,
    param_tys: Vec<Ty>,
    ret: Option<Scalar>,
    ret_ty: Ty,
    /// `Some` for Bevy systems.
    system: Option<Vec<SystemParam>>,
}

impl Candidate<'_> {
    fn wasm_params(&self) -> Vec<ValType> {
        self.params
            .iter()
            .flat_map(|(_, p)| match p {
                ParamRepr::Value(s) => vec![s.val_type()],
                ParamRepr::Query(_) => vec![ValType::I32, ValType::I32],
            })
            .collect()
    }
}

/// Free functions, and methods in `impl` blocks, including in inline
/// modules.
fn collect_fns<'a>(
    items: &'a [ast::Item],
    prefix: &str,
    res: &Resolution,
    types: &TypeckResults,
    layouts: &Layouts,
    out: &mut Vec<Candidate<'a>>,
) {
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(f) => {
                if let Ok(c) = candidate(f, prefix, res, types, layouts) {
                    out.push(c);
                }
            }
            ast::ItemKind::Impl(i) => {
                let ast::TyKind::Path(path) = &i.self_ty.kind else {
                    continue;
                };
                let Some(type_name) = path.segments.last().map(|s| s.ident.name.clone()) else {
                    continue;
                };
                for assoc in &i.items {
                    if let ast::AssocItemKind::Fn(f) = &assoc.kind
                        && let Ok(c) =
                            candidate(f, &format!("{prefix}{type_name}::"), res, types, layouts)
                    {
                        out.push(c);
                    }
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_fns(
                        items,
                        &format!("{prefix}{}::", m.name.name),
                        res,
                        types,
                        layouts,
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

/// `Res`, `ResMut` or `Query`, when that's how the parameter is written.
fn bevy_param_kind(ty: &ast::Ty) -> Option<&str> {
    let ast::TyKind::Path(path) = &ty.kind else {
        return None;
    };
    let name = path.segments.last()?.ident.name.as_str();
    matches!(name, "Res" | "ResMut" | "Query").then_some(name)
}

fn candidate<'a>(
    f: &'a ast::FnItem,
    prefix: &str,
    res: &Resolution,
    types: &TypeckResults,
    layouts: &Layouts,
) -> Result<Candidate<'a>> {
    let def = def_named(res, &f.sig.name).ok_or("isn't resolved")?;
    if f.body.is_none() || f.sig.is_async || !f.sig.generics.params.is_empty() {
        return Err("is generic or async".to_owned());
    }
    let mut params = Vec::new();
    let mut param_tys = Vec::new();
    if let Some(sp) = &f.sig.self_param {
        if !matches!(sp.kind, ast::SelfKind::Ref(..)) {
            return Err("takes `self` by value".to_owned());
        }
        let self_def = res
            .defs
            .iter()
            .position(|d| {
                d.kind == DefKind::Param
                    && d.name == "self"
                    && sp.span.start <= d.name_span.start
                    && d.name_span.end <= sp.span.end
            })
            .map(|i| DefId(i as u32))
            .ok_or("has an unresolved `self`")?;
        let ty = types
            .binding_types
            .get(&self_def)
            .ok_or("has an untyped `self`")?;
        let s = scalar(ty, res, layouts)?.ok_or("has a `()` self")?;
        params.push((self_def, ParamRepr::Value(s)));
        param_tys.push(ty.clone());
    }
    let mut system = Vec::new();
    let mut is_system = f.sig.self_param.is_none() && !f.sig.params.is_empty();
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
        let kind = bevy_param_kind(&p.ty);
        if let Ty::Query(items) = ty {
            let mut q = QueryLocal {
                items: Vec::new(),
                offsets: Vec::new(),
                row_size: 0,
            };
            let mut components = Vec::new();
            let mut row_align = 1;
            for (mutable, item) in items {
                let Ty::Adt(d) = item else {
                    return Err(format!(
                        "queries `{}`, which code generation can't handle yet",
                        item.display(res)
                    ));
                };
                let layout = layouts.get(d).ok_or_else(|| {
                    format!("queries `{}`, which has no memory layout", res.def(*d).name)
                })?;
                let offset = align_to(q.row_size, layout.align);
                q.items.push((*mutable, *d));
                q.offsets.push(offset);
                q.row_size = offset + layout.size;
                row_align = row_align.max(layout.align);
                components.push(QueryComponent {
                    ty: layout.name.clone(),
                    mutable: *mutable,
                    offset,
                });
            }
            q.row_size = align_to(q.row_size, row_align);
            system.push(SystemParam::Query {
                row_size: q.row_size,
                components,
            });
            params.push((pdef, ParamRepr::Query(q)));
        } else {
            let s = scalar(ty, res, layouts)?.ok_or("takes a `()` parameter")?;
            match (kind, ty) {
                (Some("Res" | "ResMut"), Ty::Ref(mutable, inner)) => {
                    system.push(SystemParam::Res {
                        ty: inner.display(res),
                        mutable: *mutable,
                    });
                }
                _ => is_system = false,
            }
            params.push((pdef, ParamRepr::Value(s)));
        }
        param_tys.push(ty.clone());
    }
    let ret_ty = f.sig.ret.as_ref().map_or(Ty::Unit, written_type);
    let ret = scalar(&ret_ty, res, layouts)?;
    if is_system && ret.is_some() {
        is_system = false;
    }
    Ok(Candidate {
        def,
        export_name: format!("{prefix}{}", f.sig.name.name),
        item: f,
        params,
        param_tys,
        ret,
        ret_ty,
        system: is_system.then_some(system),
    })
}

/// Which schedule the mod's `plugin` function adds each system to, from
/// calls like `app.add_systems(Update, (a, b).chain())`. `None` if there's
/// no `plugin` function.
fn schedules(items: &[ast::Item], _res: &Resolution) -> Option<HashMap<String, String>> {
    use oxeon_syntax::visit::{self, Visitor};
    let plugin = items.iter().find_map(|i| match &i.kind {
        ast::ItemKind::Fn(f) if f.sig.name.name == "plugin" => f.body.as_ref(),
        _ => None,
    })?;
    struct AddSystems(HashMap<String, String>);
    fn names(e: &ast::Expr, out: &mut Vec<String>) {
        match &e.kind {
            ExprKind::Path(p) => out.extend(p.segments.last().map(|s| s.ident.name.clone())),
            ExprKind::Tuple(es) => es.iter().for_each(|e| names(e, out)),
            // `(a, b).chain()`, `a.run_if(..)`: the systems are the receiver.
            ExprKind::MethodCall { receiver, .. } => names(receiver, out),
            ExprKind::Paren(e) => names(e, out),
            _ => {}
        }
    }
    impl Visitor for AddSystems {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "add_systems"
                && let [schedule, systems] = args.as_slice()
                && let ExprKind::Path(p) = &schedule.kind
                && let Some(schedule) = p.segments.last()
            {
                let mut found = Vec::new();
                names(systems, &mut found);
                for name in found {
                    self.0.insert(name, schedule.ident.name.clone());
                }
            }
            visit::walk_expr(self, e);
        }
    }
    let mut v = AddSystems(HashMap::new());
    v.visit_block(plugin);
    Some(v.0)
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
    layouts: &Layouts,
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
                if let Err(reason) = candidate(f, "", res, types, layouts) {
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
                    notes.extend(unsupported_signatures(
                        items, res, types, layouts, candidates,
                    ));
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

/// A query parameter inside a function body.
struct QueryParam {
    rows: u32,
    count: u32,
    query: QueryLocal,
}

struct FnGen<'g> {
    res: &'g Resolution,
    types: &'g TypeckResults,
    index: &'g HashMap<DefId, u32>,
    consts: &'g HashMap<DefId, &'g ast::Expr>,
    layouts: &'g Layouts,
    locals: HashMap<DefId, (u32, Scalar)>,
    queries: HashMap<DefId, QueryParam>,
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
    layouts: &Layouts,
) -> Result<Function> {
    let mut g = FnGen {
        res,
        types,
        index,
        consts,
        layouts,
        locals: HashMap::new(),
        queries: HashMap::new(),
        next_local: c.wasm_params().len() as u32,
        local_types: Vec::new(),
        code: Vec::new(),
        depth: 0,
        loops: Vec::new(),
        inlining: HashSet::new(),
    };
    let mut next = 0;
    for (def, repr) in &c.params {
        match repr {
            ParamRepr::Value(s) => {
                g.locals.insert(*def, (next, *s));
                next += 1;
            }
            ParamRepr::Query(q) => {
                g.queries.insert(
                    *def,
                    QueryParam {
                        rows: next,
                        count: next + 1,
                        query: q.clone(),
                    },
                );
                next += 2;
            }
        }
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

    fn scalar(&self, ty: &Ty) -> Result<Option<Scalar>> {
        scalar(ty, self.res, self.layouts)
    }

    fn scalar_of(&self, e: &ast::Expr) -> Result<Option<Scalar>> {
        self.scalar(&self.ty(e)?)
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
                let Some(s) = self.scalar(ty)? else {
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
                if let ExprKind::Field { expr, name } = &lhs.kind {
                    // `p.x = v`: pointer, value, store.
                    let (s, offset) = self.field_access(expr, name)?;
                    self.expr(expr)?;
                    self.expr(rhs)?;
                    self.store(s, offset);
                    return Ok(());
                }
                let (local, _) = self.place(lhs)?;
                self.expr(rhs)?;
                self.emit(I::LocalSet(local));
                Ok(())
            }
            ExprKind::AssignOp { op, lhs, rhs } => {
                if let ExprKind::Field { expr, name } = &lhs.kind {
                    // `p.x += v`: keep the pointer, load, combine, store.
                    let (s, offset) = self.field_access(expr, name)?;
                    let ptr = self.new_local(POINTER);
                    self.expr(expr)?;
                    self.emit(I::LocalTee(ptr));
                    self.emit(I::LocalGet(ptr));
                    self.load(s, offset);
                    self.expr(rhs)?;
                    self.arith(*op, s, self.scalar_of(rhs)?)?;
                    self.store(s, offset);
                    return Ok(());
                }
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
            } => match self.query_of(iter) {
                Some(q) => self.for_query(label.as_ref(), pat, q, body),
                None => self.for_range(label.as_ref(), pat, iter, body),
            },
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
            ExprKind::Field { expr, name } => {
                let (s, offset) = self.field_access(expr, name)?;
                self.expr(expr)?;
                self.load(s, offset);
                Ok(())
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                let def = self
                    .types
                    .member_refs
                    .iter()
                    .find(|r| r.span == method.span)
                    .map(|r| r.def)
                    .ok_or_else(|| {
                        format!(
                            "calls the method `{}`, which isn't defined in this file",
                            method.name
                        )
                    })?;
                let Some(&index) = self.index.get(&def) else {
                    return Err(format!("calls `{}`, which isn't compiled yet", method.name));
                };
                // The receiver is a pointer (`&self` / `&mut self`).
                if self.scalar_of(receiver)? != Some(POINTER) {
                    return Err("calls a method on a struct value".to_owned());
                }
                self.expr(receiver)?;
                for a in args {
                    self.expr(a)?;
                }
                self.emit(I::Call(index));
                Ok(())
            }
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

    /// The field's representation and offset, for `receiver.name` where the
    /// receiver is a pointer to a struct with a layout.
    fn field_access(&self, receiver: &ast::Expr, name: &ast::Ident) -> Result<(Scalar, u32)> {
        let Ty::Ref(_, inner) = self.ty(receiver)? else {
            return Err(
                "reads a field of a struct value (only through references so far)".to_owned(),
            );
        };
        let Ty::Adt(d) = *inner else {
            return Err("reads a field of something other than a struct".to_owned());
        };
        let layout = self
            .layouts
            .get(&d)
            .ok_or("reads a field of a struct without a memory layout")?;
        let field = layout
            .fields
            .iter()
            .find(|f| f.name == name.name)
            .ok_or("reads an unknown field")?;
        let s = primitive_scalar(&field.ty).ok_or("reads a field of an unsupported type")?;
        Ok((s, field.offset))
    }

    fn mem_arg(s: Scalar, offset: u32) -> MemArg {
        MemArg {
            offset: u64::from(offset),
            align: s.size().trailing_zeros(),
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        }
    }

    /// Replaces the pointer on the stack with the value at `pointer + offset`.
    fn load(&mut self, s: Scalar, offset: u32) {
        let m = Self::mem_arg(s, offset);
        self.emit(match s {
            Scalar::I32 { bits: 1, .. } => I::I32Load8U(m),
            Scalar::I32 {
                signed: true,
                bits: 8,
            } => I::I32Load8S(m),
            Scalar::I32 {
                signed: false,
                bits: 8,
            } => I::I32Load8U(m),
            Scalar::I32 {
                signed: true,
                bits: 16,
            } => I::I32Load16S(m),
            Scalar::I32 {
                signed: false,
                bits: 16,
            } => I::I32Load16U(m),
            Scalar::I32 { .. } => I::I32Load(m),
            Scalar::I64 { .. } => I::I64Load(m),
            Scalar::F32 => I::F32Load(m),
            Scalar::F64 => I::F64Load(m),
        });
    }

    /// Stores the value on the stack at `pointer + offset` (pointer below it).
    fn store(&mut self, s: Scalar, offset: u32) {
        let m = Self::mem_arg(s, offset);
        self.emit(match s {
            Scalar::I32 { bits: 1 | 8, .. } => I::I32Store8(m),
            Scalar::I32 { bits: 16, .. } => I::I32Store16(m),
            Scalar::I32 { .. } => I::I32Store(m),
            Scalar::I64 { .. } => I::I64Store(m),
            Scalar::F32 => I::F32Store(m),
            Scalar::F64 => I::F64Store(m),
        });
    }

    /// The query a `for` loop iterates: `&q`, `&mut q`, `q.iter()`, `q.iter_mut()`.
    fn query_of(&self, iter: &ast::Expr) -> Option<DefId> {
        let path = match &iter.kind {
            ExprKind::Ref { expr, .. } => expr,
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } if args.is_empty() && matches!(method.name.as_str(), "iter" | "iter_mut") => receiver,
            ExprKind::Paren(inner) => return self.query_of(inner),
            _ => return None,
        };
        let ExprKind::Path(p) = &path.kind else {
            return None;
        };
        self.path_def(p).filter(|d| self.queries.contains_key(d))
    }

    /// `for (a, b) in &mut q`: visits each row; each binding is a pointer to
    /// that row's component.
    fn for_query(
        &mut self,
        label: Option<&ast::Lifetime>,
        pat: &ast::Pat,
        q: DefId,
        body: &ast::Block,
    ) -> Result<()> {
        let QueryParam {
            rows,
            count,
            ref query,
        } = self.queries[&q];
        let (offsets, row_size) = (query.offsets.clone(), query.row_size);
        let names: Vec<Option<&ast::Ident>> = match (&pat.kind, offsets.len()) {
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
            (PatKind::Wild, _) => vec![None; offsets.len()],
            _ => return Err("uses a pattern that doesn't match the query's items".to_owned()),
        };
        let i = self.new_local(Scalar::I32 {
            signed: false,
            bits: 32,
        });
        let row = self.new_local(POINTER);
        let mut bindings = Vec::new();
        for (name, offset) in names.iter().zip(&offsets) {
            if let Some(name) = name {
                let def = def_named(self.res, name).ok_or("has an unresolved loop variable")?;
                let local = self.new_local(POINTER);
                self.locals.insert(def, (local, POINTER));
                bindings.push((local, *offset));
            }
        }
        self.emit(I::I32Const(0));
        self.emit(I::LocalSet(i));
        // block $break { loop $top { if i >= count { br $break }
        //   row = rows + i * row_size; bind items; block $continue { body } i += 1; br $top } }
        self.emit(I::Block(BlockType::Empty));
        self.depth += 1;
        let break_depth = self.depth;
        self.emit(I::Loop(BlockType::Empty));
        self.depth += 1;
        let top = self.depth;
        self.emit(I::LocalGet(i));
        self.emit(I::LocalGet(count));
        self.emit(I::I32GeU);
        self.emit(I::BrIf(self.depth - break_depth));
        self.emit(I::LocalGet(rows));
        self.emit(I::LocalGet(i));
        self.emit(I::I32Const(row_size as i32));
        self.emit(I::I32Mul);
        self.emit(I::I32Add);
        self.emit(I::LocalSet(row));
        for (local, offset) in bindings {
            self.emit(I::LocalGet(row));
            self.emit(I::I32Const(offset as i32));
            self.emit(I::I32Add);
            self.emit(I::LocalSet(local));
        }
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
        self.emit(I::LocalGet(i));
        self.emit(I::I32Const(1));
        self.emit(I::I32Add);
        self.emit(I::LocalSet(i));
        self.emit(I::Br(self.depth - top));
        self.depth -= 2;
        self.emit(I::End);
        self.emit(I::End);
        Ok(())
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
        let ty = self
            .types
            .binding_types
            .get(&def)
            .ok_or("has an untyped loop variable")?;
        let s = self.scalar(ty)?.ok_or("loops over `()`")?;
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

/// The representation of a primitive type named in a [`FieldLayout`].
fn primitive_scalar(name: &str) -> Option<Scalar> {
    let ty = written_type(&ast::Ty {
        kind: ast::TyKind::Path(ast::Path {
            global: false,
            segments: vec![ast::PathSegment {
                ident: ast::Ident {
                    name: name.to_owned(),
                    span: Default::default(),
                },
                args: None,
            }],
            span: Default::default(),
        }),
        span: Default::default(),
    });
    scalar(&ty, &Resolution::default(), &Layouts::new())
        .ok()
        .flatten()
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
