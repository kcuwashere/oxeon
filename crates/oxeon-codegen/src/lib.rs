//! WebAssembly code generation.
//!
//! Pipeline position: **MIR → `.wasm`**. Each function is lowered to MIR
//! (`oxeon-mir`), and the MIR's control-flow graph is turned back into
//! WebAssembly's structured control flow (see `emit`). Wasmtime then
//! compiles the module to native code at load time.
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
//! produced.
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

use std::collections::HashMap;

mod emit;

use oxeon_diagnostics::Diagnostic;
use oxeon_mir::build::{def_named, written_type};
use oxeon_syntax::ast::{self, ExprKind, PatKind};
use oxeon_types::{DefId, FloatTy, IntTy, Resolution, Ty, TypeckResults};
use wasm_encoder::{
    CodeSection, ExportKind, ExportSection, Function, FunctionSection, MemorySection, MemoryType,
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
    let consts = oxeon_mir::collect_consts(&file.items, res);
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
        let self_def = oxeon_mir::build::self_param(res, sp).ok_or("has an unresolved `self`")?;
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

type Result<T> = std::result::Result<T, String>;

/// Lowers a candidate to MIR and compiles that.
fn compile_fn(
    c: &Candidate,
    res: &Resolution,
    types: &TypeckResults,
    index: &HashMap<DefId, u32>,
    consts: &HashMap<DefId, &ast::Expr>,
    layouts: &Layouts,
) -> Result<Function> {
    let body = c.item.body.as_ref().expect("candidates have bodies");
    let params: Vec<(DefId, Ty)> = c
        .params
        .iter()
        .zip(&c.param_tys)
        .map(|((def, _), ty)| (*def, ty.clone()))
        .collect();
    let mir = oxeon_mir::build(body, &params, c.ret_ty.clone(), res, types, consts)?;
    let reprs: Vec<ParamRepr> = c.params.iter().map(|(_, r)| r.clone()).collect();
    emit::function(&mir, &reprs, res, layouts, index)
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

#[cfg(test)]
mod tests;
